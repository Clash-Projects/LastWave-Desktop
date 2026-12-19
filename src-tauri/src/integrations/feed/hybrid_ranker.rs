//! Weighted Hybrid Recommendation Ranker.
//!
//! Fuses candidate tracks from Spotify (`song_radio` / home), YouTube Music
//! (related / home shelves), and Last.fm taste into a single ranked list with:
//! - normalized `(title, primary_artist)` cross-source deduplication
//! - local behavioral scoring (completions, replays, likes, early-skip cooldown)
//! - artist diversity cap (max N consecutive tracks by the same primary artist)
//! - graceful fallback when Spotify or Last.fm is disconnected

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::models::artist_parser::split_artist_credits;

use super::feed_repository::{normalize_artist_key, GeneratedTrack};

/// Default early-skip threshold: skipping before 30 seconds counts as an early skip.
pub const EARLY_SKIP_THRESHOLD_MS: i64 = 30_000;

/// Default cooldown window for strong early-skip downranking (24 hours).
pub const DEFAULT_EARLY_SKIP_COOLDOWN_MS: i64 = 24 * 60 * 60 * 1000;

/// Default maximum consecutive tracks by the same primary artist.
pub const DEFAULT_MAX_CONSECUTIVE_PER_ARTIST: usize = 2;

static TITLE_PAREN_SUFFIX_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\s*[\(\[]\s*(feat\.?|ft\.?|featuring|official\s+(music\s+)?video|official\s+audio|audio|lyric\s+video|lyrics|remaster(ed)?(\s+\d{4})?|radio\s+edit|explicit|clean|hd|4k)\b[^\)\]]*[\)\]]",
    )
    .unwrap()
});
static TITLE_MULTI_WS_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RecommendationSource {
    Spotify,
    YouTubeMusic,
    LastFm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RecommendationMode {
    #[default]
    Hybrid,
    Youtube,
    Spotify,
    Lastfm,
}

impl RecommendationMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hybrid => "hybrid",
            Self::Youtube => "youtube",
            Self::Spotify => "spotify",
            Self::Lastfm => "lastfm",
        }
    }

    pub fn from_pref(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "youtube" => Self::Youtube,
            "spotify" => Self::Spotify,
            "lastfm" => Self::Lastfm,
            _ => Self::Hybrid,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CandidateTrack {
    pub track: GeneratedTrack,
    pub source: RecommendationSource,
    /// 0-indexed rank within the source's candidate list.
    pub source_rank: usize,
    /// Optional source-provided relevance score in `[0.0, 1.0]`.
    pub source_score: Option<f64>,
}

impl CandidateTrack {
    pub fn new(track: GeneratedTrack, source: RecommendationSource, source_rank: usize) -> Self {
        Self {
            track,
            source,
            source_rank,
            source_score: None,
        }
    }

    pub fn with_score(mut self, score: f64) -> Self {
        self.source_score = Some(score.clamp(0.0, 1.0));
        self
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackBehaviorSignal {
    pub completions: i64,
    pub replays: i64,
    pub early_skips: i64,
    pub liked: bool,
    pub last_early_skip_at_ms: i64,
    pub last_completed_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HybridRankerConfig {
    pub mode: RecommendationMode,
    pub spotify_connected: bool,
    pub lastfm_connected: bool,
    pub spotify_weight: f64,
    pub youtube_weight: f64,
    pub lastfm_weight: f64,
    pub multi_source_bonus: f64,
    pub early_skip_cooldown_ms: i64,
    pub max_consecutive_per_artist: usize,
    pub now_ms: i64,
}

impl Default for HybridRankerConfig {
    fn default() -> Self {
        Self {
            mode: RecommendationMode::Hybrid,
            spotify_connected: false,
            lastfm_connected: false,
            spotify_weight: 0.42,
            youtube_weight: 0.38,
            lastfm_weight: 0.20,
            multi_source_bonus: 0.18,
            early_skip_cooldown_ms: DEFAULT_EARLY_SKIP_COOLDOWN_MS,
            max_consecutive_per_artist: DEFAULT_MAX_CONSECUTIVE_PER_ARTIST,
            now_ms: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RankedTrack {
    pub track: GeneratedTrack,
    pub score: f64,
    pub sources: Vec<RecommendationSource>,
    pub normalized_key: String,
    pub primary_artist: String,
}

/// Extracts a normalized primary artist key suitable for cross-source matching
/// and artist diversity enforcement.
pub fn normalize_primary_artist(artist: &str) -> String {
    let credits = split_artist_credits(artist);
    let primary = credits.first().map(String::as_str).unwrap_or(artist);
    let key = normalize_artist_key(primary);
    if !key.is_empty() {
        return key;
    }
    normalize_artist_key(artist)
}

/// Normalizes a track title for cross-source deduplication by stripping common
/// parenthetical/bracketed qualifiers and collapsing whitespace.
pub fn normalize_track_title(title: &str) -> String {
    let lower = title.to_lowercase();
    let stripped = TITLE_PAREN_SUFFIX_RE.replace_all(&lower, "");
    TITLE_MULTI_WS_RE
        .replace_all(stripped.trim(), " ")
        .trim()
        .to_string()
}

/// Canonical `(normalized_title, normalized_primary_artist)` deduplication key.
pub fn normalized_track_key(title: &str, artist: &str) -> String {
    format!(
        "{}|{}",
        normalize_track_title(title),
        normalize_primary_artist(artist)
    )
}

pub struct HybridRanker {
    config: HybridRankerConfig,
}

impl HybridRanker {
    pub fn new(config: HybridRankerConfig) -> Self {
        Self { config }
    }

    /// Resolves effective per-source weights given the configured mode and
    /// which external services are currently connected.
    pub fn effective_weights(&self) -> HashMap<RecommendationSource, f64> {
        let mut raw: HashMap<RecommendationSource, f64> = HashMap::new();

        match self.config.mode {
            RecommendationMode::Youtube => {
                raw.insert(RecommendationSource::YouTubeMusic, 1.0);
            }
            RecommendationMode::Spotify => {
                if self.config.spotify_connected {
                    raw.insert(RecommendationSource::Spotify, 1.0);
                } else {
                    // Graceful fallback when Spotify is disconnected.
                    raw.insert(RecommendationSource::YouTubeMusic, 1.0);
                }
            }
            RecommendationMode::Lastfm => {
                if self.config.lastfm_connected {
                    raw.insert(RecommendationSource::LastFm, 1.0);
                } else {
                    // Graceful fallback when Last.fm is disconnected.
                    raw.insert(RecommendationSource::YouTubeMusic, 1.0);
                }
            }
            RecommendationMode::Hybrid => {
                raw.insert(
                    RecommendationSource::YouTubeMusic,
                    self.config.youtube_weight.max(0.0),
                );
                if self.config.spotify_connected {
                    raw.insert(
                        RecommendationSource::Spotify,
                        self.config.spotify_weight.max(0.0),
                    );
                }
                if self.config.lastfm_connected {
                    raw.insert(
                        RecommendationSource::LastFm,
                        self.config.lastfm_weight.max(0.0),
                    );
                }
            }
        }

        let total: f64 = raw.values().sum();
        if total > 0.0 {
            for weight in raw.values_mut() {
                *weight /= total;
            }
        } else {
            raw.insert(RecommendationSource::YouTubeMusic, 1.0);
        }
        raw
    }

    /// Ranks and fuses candidate tracks from all available sources.
    pub fn rank(
        &self,
        candidates: &[CandidateTrack],
        signals: &HashMap<String, TrackBehaviorSignal>,
        limit: usize,
    ) -> Vec<RankedTrack> {
        if candidates.is_empty() || limit == 0 {
            return Vec::new();
        }

        let weights = self.effective_weights();

        struct FusedEntry {
            track: GeneratedTrack,
            primary_artist: String,
            sources: Vec<RecommendationSource>,
            source_contributions: HashMap<RecommendationSource, f64>,
            first_seen_idx: usize,
        }

        let mut fused: HashMap<String, FusedEntry> = HashMap::new();

        for (idx, candidate) in candidates.iter().enumerate() {
            let Some(&source_weight) = weights.get(&candidate.source) else {
                continue;
            };
            if source_weight <= 0.0 {
                continue;
            }
            if candidate.track.name.trim().is_empty() {
                continue;
            }

            let key = normalized_track_key(&candidate.track.name, &candidate.track.artist);
            let primary_artist = normalize_primary_artist(&candidate.track.artist);
            let rank_score = candidate
                .source_score
                .unwrap_or_else(|| 1.0 / (1.0 + (candidate.source_rank as f64) * 0.15));
            let contribution = source_weight * rank_score;

            match fused.get_mut(&key) {
                Some(entry) => {
                    match entry.source_contributions.get_mut(&candidate.source) {
                        Some(best) => {
                            if contribution > *best {
                                *best = contribution;
                            }
                        }
                        None => {
                            entry.sources.push(candidate.source);
                            entry.source_contributions.insert(candidate.source, contribution);
                        }
                    }
                    merge_track_metadata(&mut entry.track, &candidate.track);
                }
                None => {
                    let mut source_contributions = HashMap::new();
                    source_contributions.insert(candidate.source, contribution);
                    fused.insert(
                        key,
                        FusedEntry {
                            track: candidate.track.clone(),
                            primary_artist,
                            sources: vec![candidate.source],
                            source_contributions,
                            first_seen_idx: idx,
                        },
                    );
                }
            }
        }

        let mut scored: Vec<(usize, RankedTrack)> = fused
            .into_iter()
            .map(|(key, entry)| {
                let sum_contributions: f64 = entry.source_contributions.values().sum();
                let multi_source_bonus = if entry.sources.len() > 1 {
                    (entry.sources.len() - 1) as f64 * self.config.multi_source_bonus
                } else {
                    0.0
                };
                let base_score = sum_contributions + multi_source_bonus;
                let behavior_delta = signals
                    .get(&key)
                    .map(|sig| self.behavioral_adjustment(sig))
                    .unwrap_or(0.0);
                let final_score = base_score + behavior_delta;
                (
                    entry.first_seen_idx,
                    RankedTrack {
                        track: entry.track,
                        score: final_score,
                        sources: entry.sources,
                        normalized_key: key,
                        primary_artist: entry.primary_artist,
                    },
                )
            })
            .collect();

        scored.sort_by(|a, b| {
            b.1.score
                .partial_cmp(&a.1.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.0.cmp(&b.0))
        });

        let ordered: Vec<RankedTrack> = scored.into_iter().map(|(_, item)| item).collect();
        enforce_artist_diversity(ordered, self.config.max_consecutive_per_artist, limit)
    }

    /// Computes local behavioral score delta:
    /// - Rewards completions, replays, and likes.
    /// - Penalizes early skips (`< 30s`), with a stronger penalty inside the cooldown window.
    pub fn behavioral_adjustment(&self, sig: &TrackBehaviorSignal) -> f64 {
        let mut delta = 0.0_f64;

        if sig.completions > 0 {
            delta += (sig.completions.min(10) as f64) * 0.08;
        }
        if sig.replays > 0 {
            delta += (sig.replays.min(8) as f64) * 0.12;
        }
        if sig.liked {
            delta += 0.25;
        }

        if sig.early_skips > 0 {
            let in_cooldown = self.config.early_skip_cooldown_ms > 0
                && sig.last_early_skip_at_ms > 0
                && self.config.now_ms >= sig.last_early_skip_at_ms
                && (self.config.now_ms - sig.last_early_skip_at_ms)
                    <= self.config.early_skip_cooldown_ms;

            if in_cooldown {
                delta -= 0.75 + (sig.early_skips.min(5) as f64) * 0.15;
            } else {
                delta -= (sig.early_skips.min(5) as f64) * 0.08;
            }
        }

        delta
    }
}

fn merge_track_metadata(dst: &mut GeneratedTrack, src: &GeneratedTrack) {
    if dst.video_id.is_empty() && !src.video_id.is_empty() {
        dst.video_id = src.video_id.clone();
    }
    if dst.artwork_url.is_empty() && !src.artwork_url.is_empty() {
        dst.artwork_url = src.artwork_url.clone();
    }
    if dst.album.is_empty() && !src.album.is_empty() {
        dst.album = src.album.clone();
    }
    if dst.duration_seconds == 0 && src.duration_seconds > 0 {
        dst.duration_seconds = src.duration_seconds;
    }
    if dst.playback_url.is_empty() && !src.playback_url.is_empty() {
        dst.playback_url = src.playback_url.clone();
    }
}

/// Enforces at most `max_consecutive` adjacent tracks by the same primary artist
/// while preserving highest-score order as closely as possible.
fn enforce_artist_diversity(
    mut pool: Vec<RankedTrack>,
    max_consecutive: usize,
    limit: usize,
) -> Vec<RankedTrack> {
    if max_consecutive == 0 {
        pool.truncate(limit);
        return pool;
    }

    let mut out: Vec<RankedTrack> = Vec::with_capacity(limit.min(pool.len()));

    while out.len() < limit && !pool.is_empty() {
        let pick_idx = pool.iter().position(|candidate| {
            if candidate.primary_artist.is_empty() {
                return true;
            }
            let consecutive = out
                .iter()
                .rev()
                .take(max_consecutive)
                .take_while(|prev| prev.primary_artist == candidate.primary_artist)
                .count();
            consecutive < max_consecutive
        });

        let Some(idx) = pick_idx else {
            break;
        };
        let chosen = pool.remove(idx);
        out.push(chosen);
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(name: &str, artist: &str, video_id: &str) -> GeneratedTrack {
        GeneratedTrack {
            name: name.to_string(),
            artist: artist.to_string(),
            video_id: video_id.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn deduplicates_cross_source_tracks_and_fuses_scores() {
        let ranker = HybridRanker::new(HybridRankerConfig {
            mode: RecommendationMode::Hybrid,
            spotify_connected: true,
            lastfm_connected: true,
            now_ms: 1_000_000,
            ..Default::default()
        });

        let candidates = vec![
            CandidateTrack::new(track("Blinding Lights", "The Weeknd", ""), RecommendationSource::Spotify, 0),
            CandidateTrack::new(
                track("Blinding Lights (Official Video)", "The Weeknd - Topic", "yt_blinding"),
                RecommendationSource::YouTubeMusic,
                2,
            ),
            CandidateTrack::new(track("Save Your Tears", "The Weeknd", "yt_save"), RecommendationSource::Spotify, 1),
        ];

        let ranked = ranker.rank(&candidates, &HashMap::new(), 10);
        assert_eq!(ranked.len(), 2);
        assert_eq!(ranked[0].normalized_key, normalized_track_key("Blinding Lights", "The Weeknd"));
        assert_eq!(ranked[0].track.video_id, "yt_blinding");
        assert_eq!(ranked[0].sources.len(), 2);
        assert!(ranked[0].score > ranked[1].score);
    }

    #[test]
    fn early_skip_downranks_inside_cooldown_window() {
        let now_ms = 10_000_000;
        let ranker = HybridRanker::new(HybridRankerConfig {
            mode: RecommendationMode::Youtube,
            now_ms,
            early_skip_cooldown_ms: DEFAULT_EARLY_SKIP_COOLDOWN_MS,
            ..Default::default()
        });

        let t1 = track("Skipped Track", "Artist A", "v1");
        let t2 = track("Fresh Track", "Artist B", "v2");
        let candidates = vec![
            CandidateTrack::new(t1.clone(), RecommendationSource::YouTubeMusic, 0),
            CandidateTrack::new(t2.clone(), RecommendationSource::YouTubeMusic, 1),
        ];

        let mut signals = HashMap::new();
        signals.insert(
            normalized_track_key(&t1.name, &t1.artist),
            TrackBehaviorSignal {
                early_skips: 1,
                last_early_skip_at_ms: now_ms - 60_000, // 1 minute ago (within 24h cooldown)
                ..Default::default()
            },
        );

        let ranked = ranker.rank(&candidates, &signals, 10);
        assert_eq!(ranked.len(), 2);
        assert_eq!(ranked[0].track.name, "Fresh Track");
        assert_eq!(ranked[1].track.name, "Skipped Track");
        assert!(ranked[1].score < ranked[0].score);
    }

    #[test]
    fn completion_replays_and_likes_boost_ranking() {
        let now_ms = 10_000_000;
        let ranker = HybridRanker::new(HybridRankerConfig {
            mode: RecommendationMode::Youtube,
            now_ms,
            ..Default::default()
        });

        let t1 = track("Unheard Track", "Artist A", "v1");
        let t2 = track("Favorite Track", "Artist B", "v2");
        let candidates = vec![
            CandidateTrack::new(t1.clone(), RecommendationSource::YouTubeMusic, 0),
            CandidateTrack::new(t2.clone(), RecommendationSource::YouTubeMusic, 5),
        ];

        let mut signals = HashMap::new();
        signals.insert(
            normalized_track_key(&t2.name, &t2.artist),
            TrackBehaviorSignal {
                completions: 4,
                replays: 2,
                liked: true,
                last_completed_at_ms: now_ms - 300_000,
                ..Default::default()
            },
        );

        let ranked = ranker.rank(&candidates, &signals, 10);
        assert_eq!(ranked.len(), 2);
        assert_eq!(ranked[0].track.name, "Favorite Track");
        assert!(ranked[0].score > ranked[1].score);
    }

    #[test]
    fn enforces_max_two_consecutive_tracks_per_artist() {
        let ranker = HybridRanker::new(HybridRankerConfig {
            mode: RecommendationMode::Youtube,
            max_consecutive_per_artist: 2,
            ..Default::default()
        });

        let candidates = vec![
            CandidateTrack::new(track("Song 1", "Daft Punk", "v1"), RecommendationSource::YouTubeMusic, 0),
            CandidateTrack::new(track("Song 2", "Daft Punk", "v2"), RecommendationSource::YouTubeMusic, 1),
            CandidateTrack::new(track("Song 3", "Daft Punk", "v3"), RecommendationSource::YouTubeMusic, 2),
            CandidateTrack::new(track("Song 4", "Daft Punk", "v4"), RecommendationSource::YouTubeMusic, 3),
            CandidateTrack::new(track("Other 1", "Justice", "v5"), RecommendationSource::YouTubeMusic, 4),
            CandidateTrack::new(track("Other 2", "Kavinsky", "v6"), RecommendationSource::YouTubeMusic, 5),
        ];

        let ranked = ranker.rank(&candidates, &HashMap::new(), 6);
        assert_eq!(ranked.len(), 6);

        let mut streak = 0usize;
        let mut prev = String::new();
        for item in &ranked {
            if item.primary_artist == prev {
                streak += 1;
            } else {
                prev = item.primary_artist.clone();
                streak = 1;
            }
            assert!(
                streak <= 2,
                "artist {} appeared {} times consecutively in {:?}",
                item.primary_artist,
                streak,
                ranked.iter().map(|r| &r.primary_artist).collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn falls_back_gracefully_when_spotify_or_lastfm_disconnected() {
        let yt_candidate = CandidateTrack::new(
            track("YT Track", "YT Artist", "yt1"),
            RecommendationSource::YouTubeMusic,
            0,
        );
        let sp_candidate = CandidateTrack::new(
            track("SP Track", "SP Artist", ""),
            RecommendationSource::Spotify,
            0,
        );
        let lfm_candidate = CandidateTrack::new(
            track("LFM Track", "LFM Artist", ""),
            RecommendationSource::LastFm,
            0,
        );
        let candidates = vec![yt_candidate, sp_candidate, lfm_candidate];

        // Spotify mode with Spotify disconnected -> falls back to YouTube Music.
        let sp_disconnected = HybridRanker::new(HybridRankerConfig {
            mode: RecommendationMode::Spotify,
            spotify_connected: false,
            lastfm_connected: false,
            ..Default::default()
        });
        let sp_ranked = sp_disconnected.rank(&candidates, &HashMap::new(), 10);
        assert_eq!(sp_ranked.len(), 1);
        assert_eq!(sp_ranked[0].track.name, "YT Track");

        // Last.fm mode with Last.fm disconnected -> falls back to YouTube Music.
        let lfm_disconnected = HybridRanker::new(HybridRankerConfig {
            mode: RecommendationMode::Lastfm,
            spotify_connected: false,
            lastfm_connected: false,
            ..Default::default()
        });
        let lfm_ranked = lfm_disconnected.rank(&candidates, &HashMap::new(), 10);
        assert_eq!(lfm_ranked.len(), 1);
        assert_eq!(lfm_ranked[0].track.name, "YT Track");

        // Hybrid mode with both disconnected -> only YouTube Music is used, weight = 1.0.
        let hybrid_disconnected = HybridRanker::new(HybridRankerConfig {
            mode: RecommendationMode::Hybrid,
            spotify_connected: false,
            lastfm_connected: false,
            ..Default::default()
        });
        let weights = hybrid_disconnected.effective_weights();
        assert_eq!(weights.len(), 1);
        assert!((weights[&RecommendationSource::YouTubeMusic] - 1.0).abs() < 1e-9);
    }

    #[test]
    fn per_source_best_score_is_independent_of_candidate_order() {
        let ranker = HybridRanker::new(HybridRankerConfig {
            mode: RecommendationMode::Hybrid,
            spotify_connected: true,
            lastfm_connected: false,
            spotify_weight: 0.42,
            youtube_weight: 0.38,
            multi_source_bonus: 0.18,
            ..Default::default()
        });

        let sp_low = CandidateTrack::new(
            track("Same Song", "Artist A", ""),
            RecommendationSource::Spotify,
            5,
        )
        .with_score(0.10 / 0.525);
        let yt = CandidateTrack::new(
            track("Same Song", "Artist A", "yt1"),
            RecommendationSource::YouTubeMusic,
            0,
        )
        .with_score(1.0);
        let sp_high = CandidateTrack::new(
            track("Same Song", "Artist A", ""),
            RecommendationSource::Spotify,
            0,
        )
        .with_score(1.0);

        let order_a = ranker.rank(&[sp_low.clone(), yt.clone(), sp_high.clone()], &HashMap::new(), 5);
        let order_b = ranker.rank(&[sp_high, yt, sp_low], &HashMap::new(), 5);

        assert_eq!(order_a.len(), 1);
        assert_eq!(order_b.len(), 1);
        assert!(
            (order_a[0].score - order_b[0].score).abs() < 1e-9,
            "score should not depend on candidate order: {} vs {}",
            order_a[0].score,
            order_b[0].score
        );
        // Normalized weights sum to 1.0 (0.525 Spotify + 0.475 YouTube), plus 0.18 multi-source bonus = 1.18.
        assert!((order_a[0].score - 1.18).abs() < 1e-9);
    }

    #[test]
    fn artist_diversity_cap_stops_instead_of_exceeding_max_consecutive() {
        let ranker = HybridRanker::new(HybridRankerConfig {
            mode: RecommendationMode::Youtube,
            max_consecutive_per_artist: 2,
            ..Default::default()
        });

        let candidates = vec![
            CandidateTrack::new(track("A1", "Artist A", "a1"), RecommendationSource::YouTubeMusic, 0),
            CandidateTrack::new(track("A2", "Artist A", "a2"), RecommendationSource::YouTubeMusic, 1),
            CandidateTrack::new(track("A3", "Artist A", "a3"), RecommendationSource::YouTubeMusic, 2),
            CandidateTrack::new(track("A4", "Artist A", "a4"), RecommendationSource::YouTubeMusic, 3),
            CandidateTrack::new(track("A5", "Artist A", "a5"), RecommendationSource::YouTubeMusic, 4),
            CandidateTrack::new(track("B1", "Artist B", "b1"), RecommendationSource::YouTubeMusic, 5),
        ];

        let ranked = ranker.rank(&candidates, &HashMap::new(), 10);
        let artists: Vec<&str> = ranked.iter().map(|r| r.track.artist.as_str()).collect();
        // Should emit A, A, B, A, A and stop rather than emitting a 3rd consecutive A.
        assert_eq!(artists, vec!["Artist A", "Artist A", "Artist B", "Artist A", "Artist A"]);
    }

    #[test]
    fn radio_and_home_mode_routing_uses_hybrid_ranker() {
        use crate::audio::playback_service::PlaybackService;
        use crate::commands::extractor::rerank_home_shelves_for_mode;
        use crate::extractor::innertube_api::{YouTubeMusicTrack, YtHomeShelf};
        use firebird_models::stream_models::PlayableTrack;

        let now_ms = 5_000_000;
        let mut signals = HashMap::new();
        signals.insert(
            normalized_track_key("Skipped Song", "Artist 1"),
            TrackBehaviorSignal {
                early_skips: 2,
                last_early_skip_at_ms: now_ms - 10_000,
                ..Default::default()
            },
        );
        signals.insert(
            normalized_track_key("Liked Song", "Artist 2"),
            TrackBehaviorSignal {
                liked: true,
                completions: 3,
                ..Default::default()
            },
        );

        let radio = PlaybackService::rank_radio_candidates(
            RecommendationMode::Hybrid,
            vec![PlayableTrack {
                title: "Skipped Song".to_string(),
                artist: "Artist 1".to_string(),
                video_id: "v1".to_string(),
                ..Default::default()
            }],
            vec![PlayableTrack {
                title: "Liked Song".to_string(),
                artist: "Artist 2".to_string(),
                video_id: "v2".to_string(),
                ..Default::default()
            }],
            &signals,
            now_ms,
            10,
        );
        assert_eq!(radio.len(), 2);
        assert_eq!(radio[0].title, "Liked Song");

        let shelves = vec![YtHomeShelf {
            title: "Quick picks".to_string(),
            subtitle: String::new(),
            tracks: vec![
                YouTubeMusicTrack {
                    title: "Skipped Song".to_string(),
                    artist: "Artist 1".to_string(),
                    video_id: "v1".to_string(),
                    ..Default::default()
                },
                YouTubeMusicTrack {
                    title: "Liked Song".to_string(),
                    artist: "Artist 2".to_string(),
                    video_id: "v2".to_string(),
                    ..Default::default()
                },
            ],
            track_cards: vec![],
            entities: vec![],
        }];

        let yt_only = rerank_home_shelves_for_mode(shelves.clone(), RecommendationMode::Youtube, &signals, now_ms);
        assert_eq!(yt_only[0].tracks[0].title, "Skipped Song");

        let hybrid = rerank_home_shelves_for_mode(shelves, RecommendationMode::Hybrid, &signals, now_ms);
        assert_eq!(hybrid[0].tracks[0].title, "Liked Song");
    }
}
