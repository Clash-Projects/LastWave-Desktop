use crate::components::ScrollSurface as _;
use std::collections::HashSet;
use std::f32::consts::PI;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    canvas, deferred, div, font as gpui_font, point, prelude::*, px, quad, size, transparent_black,
    App, Bounds, ClipboardItem, ContentMask, Context, Edges, Entity, Font, FontStyle,
    FontWeight, Hsla, MouseButton, Pixels, Point, Rgba, ScrollHandle, ShapedLine, SharedString,
    TextAlign, TextRun, Window, WrappedLine,
};
use gpui_component::tooltip::Tooltip;
use lastwave_core::{
    integrations::lyrics::{
        local_lyrics,
        lyrics_providers::{lyrics_source_to_provider_id, LyricsProviderId},
        lyrics_translation::needs_romanization,
    },
    models::{
        lyrics_models::{
            is_joined_script, is_rtl_text, lyrics_are_untimed as core_lyrics_are_untimed,
            LyricsResult,
        },
        stream_models::PlayableTrack,
    },
    plugins::ui_schema::{KaraokeAlign, KaraokeHighlightMode, KaraokeStyle},
    state::AppState,
    storage::prefs::{LYRICS_ANIMATION_OPTIONS, LYRICS_TEXT_SCALES, LYRICS_TRANSLATION_OPTIONS},
    CoreEvent,
};

use crate::{
    components::artwork::ArtworkCache,
    state::{AppHandle, ToastSeverity},
    theme::{icon_box, lerp_rgba, with_alpha, AppTheme, IconSize, WaveIcon},
};

const STANZA_PAUSE_MS: i64 = 2500;
const INTRO_BREAK_MS: i64 = 2500;
const INTER_LINE_BREAK_MS: i64 = 3000;
const CLOCK_DRIFT_SNAP_MS: f64 = 160.0;
const BACKWARD_HYSTERESIS_MS: f64 = 350.0;
/// Number of feathered slices painted past the solid part of the sweep edge.
const SWEEP_FEATHER_STEPS: u32 = 4;
const SPRING_SNAP_PX: f32 = 0.1;
const SPRING_SNAP_VELOCITY: f32 = 1.0;
/// Longest frame step fed to the follow spring; a stalled frame must not
/// overshoot or teleport the lyrics.
const MAX_FRAME_DT: f32 = 0.05;
/// Width changes below this are not worth a full re-shape pass.
const LAYOUT_WIDTH_HYSTERESIS_PX: f32 = 6.0;
/// Only gaps at least this long get the breathing-dot interlude.
const BREAK_INDICATOR_MIN_MS: i64 = 3000;
/// Dots collapse over this window as the next line approaches.
const BREAK_COLLAPSE_MS: f32 = 900.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VocalRole {
    LeadLeft,
    DuetRight,
    UnisonCenter,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KaraokeSyllable {
    pub text: String,
    pub display: SharedString,
    pub start_ms: i64,
    pub end_ms: i64,
    pub is_background: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KaraokeWordGroup {
    /// Immutable once the timeline is built: shared, never rebuilt per frame.
    pub syllables: Arc<[KaraokeSyllable]>,
    pub has_trailing_space: bool,
    pub can_wrap: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InstrumentalBreak {
    pub start_ms: i64,
    pub end_ms: i64,
}

#[derive(Clone, Debug)]
pub struct TimelineLine {
    /// Kept beside `raw_text` for callers that render the original string.
    #[allow(dead_code)]
    pub text: SharedString,
    pub raw_text: String,
    pub start_ms: i64,
    pub end_ms: i64,
    pub timed_word_end_ms: i64,
    pub word_groups: Arc<[KaraokeWordGroup]>,
    pub stanza_start: bool,
    pub instrumental_break: Option<InstrumentalBreak>,
    pub is_rtl: bool,
    /// Retained for shaping decisions that may move into the layout phase.
    #[allow(dead_code)]
    pub is_joined_script: bool,
    pub is_background: bool,
    pub vocal_role: VocalRole,
    pub romanized: Option<SharedString>,
    pub romanized_words: Vec<KaraokeSyllable>,
    pub translation: Option<SharedString>,
}

#[derive(Clone, Debug)]
pub struct LyricsTimeline {
    pub track_id: String,
    pub source: String,
    pub is_synced: bool,
    pub is_word_synced: bool,
    pub untimed: bool,
    pub is_instrumental: bool,
    pub has_duet: bool,
    /// True when at least one line carries real per-word/syllable timing.
    pub has_word_timing: bool,
    /// Sorted line start times, kept beside `lines` for `partition_point` lookup.
    pub starts_ms: Arc<[i64]>,
    pub lines: Vec<TimelineLine>,
}

impl Default for LyricsTimeline {
    fn default() -> Self {
        Self {
            track_id: String::new(),
            source: String::new(),
            is_synced: false,
            is_word_synced: false,
            untimed: false,
            is_instrumental: false,
            has_duet: false,
            has_word_timing: false,
            starts_ms: Arc::from(Vec::<i64>::new()),
            lines: Vec::new(),
        }
    }
}

/// True when `text` contains RTL (Arabic/Hebrew/Syriac) or joined Indic/SE-Asian scripts.
#[allow(dead_code)]
pub fn is_rtl_or_joined(text: &str) -> bool {
    is_rtl_text(text) || is_joined_script(text)
}

pub fn lyrics_are_untimed(lines: &[TimelineLine]) -> bool {
    if lines.len() < 2 {
        return false;
    }
    lines.first().map(|l| l.start_ms) == lines.last().map(|l| l.start_ms)
}

pub fn word_progress(start_ms: i64, end_ms: i64, pos_ms: i64) -> f32 {
    let dur = (end_ms - start_ms).max(1);
    if pos_ms <= start_ms {
        return 0.0;
    }
    if pos_ms >= start_ms + dur {
        return 1.0;
    }
    ((pos_ms - start_ms) as f32 / dur as f32).clamp(0.0, 1.0)
}

fn is_cjk_or_thai_wrappable(word: &str) -> bool {
    word.chars().any(|c| {
        let u = c as u32;
        (0x4E00..=0x9FFF).contains(&u)
            || (0x3400..=0x4DBF).contains(&u)
            || (0x3040..=0x30FF).contains(&u)
            || (0xAC00..=0xD7AF).contains(&u)
            || (0x1100..=0x11FF).contains(&u)
            || (0x0E00..=0x0EFF).contains(&u)
            || (0x1000..=0x109F).contains(&u)
            || (0x1780..=0x17FF).contains(&u)
    })
}

fn is_punct_or_symbol_only(s: &str) -> bool {
    s.chars().all(|c| {
        c.is_ascii_punctuation()
            || matches!(
                c,
                '‘' | '’'
                    | '“'
                    | '”'
                    | '–'
                    | '—'
                    | '…'
                    | '¡'
                    | '¿'
                    | '、'
                    | '。'
                    | '，'
                    | '！'
                    | '？'
                    | '・'
                    | '「'
                    | '」'
                    | '『'
                    | '』'
                    | '（'
                    | '）'
                    | '〜'
                    | '♪'
                    | '♫'
            )
    })
}

fn normalize_curly_apostrophes(s: &str) -> String {
    s.chars()
        .map(|c| if c == '‘' || c == '’' { '\'' } else { c })
        .collect()
}

/// Synthesize proportional word syllables across a line's duration.
pub fn interpolate_line_words(
    text: &str,
    start_time_ms: i64,
    duration_ms: i64,
) -> Vec<KaraokeSyllable> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let raw_words: Vec<&str> = trimmed.split_whitespace().collect();
    if raw_words.is_empty() {
        return Vec::new();
    }
    let total_chars: usize = raw_words.iter().map(|w| w.chars().count()).sum();
    if total_chars == 0 {
        return Vec::new();
    }

    let safe_duration = if duration_ms > 0 {
        duration_ms
    } else {
        1500.max((raw_words.len() as i64) * 350)
    };
    let mut out = Vec::with_capacity(raw_words.len());
    let mut current_ms = start_time_ms;
    for (i, w) in raw_words.iter().enumerate() {
        let is_last = i + 1 == raw_words.len();
        let w_chars = w.chars().count() as f64;
        let dur = 120.max(((w_chars / total_chars as f64) * safe_duration as f64).round() as i64);
        let token = if is_last {
            (*w).to_string()
        } else {
            format!("{w} ")
        };
        out.push(KaraokeSyllable {
            display: SharedString::from((*w).to_string()),
            text: token,
            start_ms: current_ms,
            end_ms: current_ms + dur,
            is_background: false,
        });
        current_ms += dur;
    }
    out
}

/// Group timing tokens against the displayed lyric words, preserving punctuation omitted by providers.
pub fn group_syllables_into_words(
    syllables: &[KaraokeSyllable],
    line_text: &str,
) -> Vec<KaraokeWordGroup> {
    let display_words: Vec<&str> = line_text.trim().split_whitespace().collect();
    if display_words.is_empty() {
        return Vec::new();
    }

    let fallback = |syls: &[KaraokeSyllable]| -> Vec<KaraokeWordGroup> {
        let start = syls.first().map(|s| s.start_ms).unwrap_or(0);
        let end = syls.iter().fold(start, |latest, s| latest.max(s.end_ms));
        let interpolated = interpolate_line_words(line_text, start, end - start);
        let len = interpolated.len();
        interpolated
            .into_iter()
            .enumerate()
            .map(|(index, seg)| {
                let clean = seg.text.trim().to_string();
                let can_wrap = is_cjk_or_thai_wrappable(&clean);
                KaraokeWordGroup {
                    syllables: vec![KaraokeSyllable {
                        display: SharedString::from(clean.clone()),
                        text: clean,
                        start_ms: seg.start_ms,
                        end_ms: seg.end_ms,
                        is_background: seg.is_background,
                    }]
                    .into(),
                    has_trailing_space: index + 1 < len,
                    can_wrap,
                }
            })
            .collect()
    };

    if syllables.is_empty() {
        return fallback(syllables);
    }

    let joined_text: String = display_words.concat();
    let search_text = normalize_curly_apostrophes(&joined_text);

    struct MatchedRange<'a> {
        start: usize,
        end: usize,
        syllable: &'a KaraokeSyllable,
    }

    let mut ranges: Vec<MatchedRange<'_>> = Vec::with_capacity(syllables.len());
    let mut cursor = 0usize;

    for syllable in syllables {
        let compact: String = syllable
            .text
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        let token = normalize_curly_apostrophes(&compact);
        if token.is_empty() {
            continue;
        }
        let Some(rel_match) = search_text[cursor..].find(&token) else {
            return fallback(syllables);
        };
        let match_byte = cursor + rel_match;
        if !is_punct_or_symbol_only(&joined_text[cursor..match_byte]) {
            return fallback(syllables);
        }
        let end_byte = match_byte + token.len();
        if !joined_text.is_char_boundary(cursor) || !joined_text.is_char_boundary(end_byte) {
            return fallback(syllables);
        }
        ranges.push(MatchedRange {
            start: cursor,
            end: end_byte,
            syllable,
        });
        cursor = end_byte;
    }

    let Some(last) = ranges.last_mut() else {
        return fallback(syllables);
    };
    if !is_punct_or_symbol_only(&joined_text[cursor..]) {
        return fallback(syllables);
    }
    last.end = joined_text.len();

    let mut range_index = 0usize;
    let mut word_start = 0usize;
    let mut out = Vec::with_capacity(display_words.len());

    for (index, word) in display_words.iter().enumerate() {
        let word_end = word_start + word.len();
        let mut segments = Vec::new();
        while range_index < ranges.len() && ranges[range_index].start < word_end {
            let range = &ranges[range_index];
            let syl = range.syllable;
            let start = word_start.max(range.start);
            let end = word_end.min(range.end);
            let duration = (syl.end_ms - syl.start_ms) as f64;
            let size = (range.end - range.start).max(1) as f64;
            let seg_text = joined_text[start..end].to_string();
            let seg_start =
                syl.start_ms + ((duration * (start - range.start) as f64) / size).round() as i64;
            let seg_end =
                syl.start_ms + ((duration * (end - range.start) as f64) / size).round() as i64;
            segments.push(KaraokeSyllable {
                display: SharedString::from(seg_text.clone()),
                text: seg_text,
                start_ms: seg_start,
                end_ms: seg_end.max(seg_start + 1),
                is_background: syl.is_background,
            });
            if range.end > word_end {
                break;
            }
            range_index += 1;
        }
        word_start = word_end;
        out.push(KaraokeWordGroup {
            syllables: segments.into(),
            has_trailing_space: index + 1 < display_words.len(),
            can_wrap: is_cjk_or_thai_wrappable(word),
        });
    }

    out
}

/// Align romanised words to the line's word-by-word syllable timings.
pub fn romanized_words_for_karaoke(
    romanized: &str,
    word_groups: &[KaraokeWordGroup],
    line_start_ms: i64,
    line_end_ms: i64,
) -> Vec<KaraokeSyllable> {
    let words: Vec<&str> = romanized.split_whitespace().collect();
    if words.is_empty() {
        return Vec::new();
    }

    if !word_groups.is_empty() && words.len() == word_groups.len() {
        return words
            .into_iter()
            .enumerate()
            .map(|(i, word)| {
                let syls = &word_groups[i].syllables;
                let start_ms = syls.first().map(|s| s.start_ms).unwrap_or(line_start_ms);
                let latest = syls.iter().fold(start_ms, |acc, s| acc.max(s.end_ms));
                let end_ms = latest.max(start_ms + 80);
                KaraokeSyllable {
                    display: SharedString::from(word.to_string()),
                    text: word.to_string(),
                    start_ms,
                    end_ms,
                    is_background: false,
                }
            })
            .collect();
    }

    struct TimeSeg {
        f0: f64,
        f1: f64,
        t0: f64,
        t1: f64,
    }

    let mut timeline: Vec<TimeSeg> = Vec::new();
    let all_syls: Vec<&KaraokeSyllable> = word_groups
        .iter()
        .flat_map(|g| g.syllables.iter())
        .filter(|s| !s.text.trim().is_empty())
        .collect();
    let total_src_chars: usize = all_syls.iter().map(|s| s.text.trim().chars().count()).sum();
    if !all_syls.is_empty() && total_src_chars > 0 {
        let mut acc = 0usize;
        for s in all_syls {
            let len = s.text.trim().chars().count();
            let f0 = acc as f64 / total_src_chars as f64;
            acc += len;
            let f1 = acc as f64 / total_src_chars as f64;
            timeline.push(TimeSeg {
                f0,
                f1,
                t0: s.start_ms as f64,
                t1: s.end_ms.max(s.start_ms + 40) as f64,
            });
        }
    } else {
        let safe_end = line_end_ms.max(line_start_ms + (words.len() as i64 * 250).max(400));
        timeline.push(TimeSeg {
            f0: 0.0,
            f1: 1.0,
            t0: line_start_ms as f64,
            t1: safe_end as f64,
        });
    }

    let time_at = |fraction: f64| -> f64 {
        let f = fraction.clamp(0.0, 1.0);
        for (idx, seg) in timeline.iter().enumerate() {
            if f <= seg.f1 || idx + 1 == timeline.len() {
                let span = (seg.f1 - seg.f0).max(1e-6);
                let local = ((f - seg.f0) / span).clamp(0.0, 1.0);
                return seg.t0 + (seg.t1 - seg.t0) * local;
            }
        }
        timeline.last().map(|s| s.t1).unwrap_or(line_end_ms as f64)
    };

    let total_rom_chars: usize = words.iter().map(|w| w.chars().count()).sum();
    if total_rom_chars == 0 {
        return Vec::new();
    }
    let mut cursor = 0usize;
    words
        .into_iter()
        .map(|word| {
            let f0 = cursor as f64 / total_rom_chars as f64;
            cursor += word.chars().count();
            let f1 = cursor as f64 / total_rom_chars as f64;
            let start_ms = time_at(f0).round() as i64;
            let end_ms = (time_at(f1).round() as i64).max(start_ms + 80);
            KaraokeSyllable {
                display: SharedString::from(word.to_string()),
                text: word.to_string(),
                start_ms,
                end_ms,
                is_background: false,
            }
        })
        .collect()
}

fn split_artist_credits(artist: &str) -> Vec<String> {
    let mut out = Vec::new();
    let lower = artist.to_lowercase();
    let bytes = lower.as_str();
    let mut cur = String::new();
    let tokens: Vec<&str> = bytes
        .split(|c: char| matches!(c, ',' | '&' | '/' | ';' | '+'))
        .collect();
    for part in tokens {
        for sub in split_feat_tokens(part) {
            let trimmed = sub.trim();
            if !trimmed.is_empty() {
                cur.clear();
                cur.push_str(trimmed);
                out.push(cur.clone());
            }
        }
    }
    out
}

fn split_feat_tokens(segment: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = segment;
    loop {
        let mut best: Option<(usize, usize)> = None;
        for marker in [
            " featuring ",
            " feat. ",
            " feat ",
            " ft. ",
            " ft ",
            " with ",
            " x ",
        ] {
            if let Some(pos) = rest.find(marker) {
                if best.is_none_or(|(b, _)| pos < b) {
                    best = Some((pos, marker.len()));
                }
            }
        }
        if let Some((pos, mlen)) = best {
            out.push(&rest[..pos]);
            rest = &rest[pos + mlen..];
        } else {
            out.push(rest);
            break;
        }
    }
    out
}

/// Spatial duet role detection matching `computeVocalRoles` in `lyricAdapter.ts`.
pub fn compute_vocal_roles(lines: &[(String, Option<String>)], artist: &str) -> Vec<VocalRole> {
    let mut roles = vec![VocalRole::LeadLeft; lines.len()];
    if lines.is_empty() {
        return roles;
    }

    let credits = split_artist_credits(artist);
    let artist1 = credits.first().cloned().unwrap_or_default();
    let artist2 = credits.get(1).cloned().unwrap_or_default();

    let mut current_role = VocalRole::LeadLeft;
    for (i, (raw_text, agent_opt)) in lines.iter().enumerate() {
        let text = raw_text.trim();
        let lower = text.to_lowercase();
        let agent = agent_opt.as_deref().unwrap_or("").trim().to_lowercase();

        if matches!(agent.as_str(), "v2" | "agent2" | "singer2")
            || text.starts_with("Vocalist 2:")
            || text.starts_with("Singer 2:")
            || text.starts_with("Artist 2:")
            || text.contains("[v2]")
            || text.contains("(v2)")
        {
            current_role = VocalRole::DuetRight;
        } else if matches!(agent.as_str(), "v1" | "agent1" | "singer1")
            || text.starts_with("Vocalist 1:")
            || text.starts_with("Singer 1:")
            || text.starts_with("Artist 1:")
            || text.contains("[v1]")
            || text.contains("(v1)")
        {
            current_role = VocalRole::LeadLeft;
        } else if agent.contains("both")
            || text.starts_with("Both:")
            || text.starts_with("Chorus:")
            || text.contains("[all]")
            || text.contains("[both]")
            || text.contains("(both)")
        {
            current_role = VocalRole::UnisonCenter;
        } else if !artist2.is_empty()
            && (lower.starts_with(&format!("[{artist2}"))
                || lower.starts_with(&format!("({artist2}"))
                || lower.starts_with(&format!("{artist2}:"))
                || (lower.contains("verse 2") && lower.contains(&artist2)))
        {
            current_role = VocalRole::DuetRight;
        } else if !artist1.is_empty()
            && (lower.starts_with(&format!("[{artist1}"))
                || lower.starts_with(&format!("({artist1}"))
                || lower.starts_with(&format!("{artist1}:"))
                || (lower.contains("verse 1") && lower.contains(&artist1)))
        {
            current_role = VocalRole::LeadLeft;
        }

        roles[i] = current_role;
    }
    roles
}

impl LyricsTimeline {
    pub fn from_result(
        track_id: &str,
        artist: &str,
        res: &LyricsResult,
        word_by_word: bool,
    ) -> Self {
        let mut raw_lines = res.lines.clone();
        let mut is_synced = res.is_synced;
        if raw_lines.is_empty() && !res.plain_lyrics.trim().is_empty() {
            is_synced = false;
            raw_lines = res
                .plain_lyrics
                .lines()
                .map(|l| lastwave_core::models::lyrics_models::LyricLine {
                    time_ms: 0,
                    duration_ms: 0,
                    text: l.to_string(),
                    syllables: Vec::new(),
                    transliteration: String::new(),
                    agent: None,
                })
                .collect();
        }

        let untimed = !is_synced || core_lyrics_are_untimed(&raw_lines);

        // Stanza breaks: drop blank lines and mark the following line, or pause >= 2500ms.
        struct StanzaDraft {
            line: lastwave_core::models::lyrics_models::LyricLine,
            start_ms: i64,
            end_ms: i64,
            stanza_start: bool,
        }

        let mut non_blank = Vec::with_capacity(raw_lines.len());
        for line in raw_lines {
            non_blank.push(line);
        }

        let mut drafts: Vec<StanzaDraft> = Vec::with_capacity(non_blank.len());
        let mut blank_before = false;
        for (idx, line) in non_blank.iter().enumerate() {
            if line.text.trim().is_empty() && line.syllables.is_empty() {
                blank_before = !drafts.is_empty();
                continue;
            }
            let start_ms = line.time_ms.max(0);
            let next_non_blank_start = non_blank[idx + 1..]
                .iter()
                .find(|l| !l.text.trim().is_empty() || !l.syllables.is_empty())
                .map(|l| l.time_ms.max(0))
                .unwrap_or(start_ms + 4000);
            let end_ms = if line.duration_ms > 0 {
                start_ms + line.duration_ms
            } else {
                next_non_blank_start.max(start_ms + 500)
            };

            let pause = drafts.last().is_some_and(|prev| {
                start_ms > 0
                    && start_ms - (prev.start_ms + (prev.end_ms - prev.start_ms).max(1000))
                        >= STANZA_PAUSE_MS
            });

            drafts.push(StanzaDraft {
                line: line.clone(),
                start_ms,
                end_ms,
                stanza_start: blank_before || pause,
            });
            blank_before = false;
        }

        let role_inputs: Vec<(String, Option<String>)> = drafts
            .iter()
            .map(|d| (d.line.text.clone(), d.line.agent.clone()))
            .collect();
        let roles = compute_vocal_roles(&role_inputs, artist);
        let has_duet = roles.iter().any(|r| *r == VocalRole::DuetRight);

        let mut lines = Vec::with_capacity(drafts.len());
        let mut prev_end_for_break = 0i64;

        for (i, draft) in drafts.into_iter().enumerate() {
            let line = draft.line;
            let start_ms = draft.start_ms;
            let end_ms = draft.end_ms;
            let trimmed = line.text.trim();

            let raw_syls: Vec<KaraokeSyllable> = line
                .syllables
                .iter()
                .map(|s| {
                    let ws = s.time_ms.max(0);
                    let we = if s.duration_ms > 0 {
                        ws + s.duration_ms
                    } else {
                        end_ms
                    };
                    KaraokeSyllable {
                        display: SharedString::from(s.text.trim_end().to_string()),
                        text: s.text.clone(),
                        start_ms: ws,
                        end_ms: we.max(ws + 1),
                        is_background: s.is_background,
                    }
                })
                .collect();

            let timed_word_end_ms = raw_syls.iter().fold(start_ms, |acc, s| acc.max(s.end_ms));

            // Word groups drive wrapping and the sweep. Interpolated groups are
            // kept for line-synced tracks (nice wrapping, full-line highlight),
            // but `has_word_timing` below only turns on the per-frame sweep
            // when the provider really delivered word timing.
            let word_groups: Arc<[KaraokeWordGroup]> = if !untimed && is_synced && word_by_word {
                if !raw_syls.is_empty() {
                    group_syllables_into_words(&raw_syls, &line.text).into()
                } else {
                    let interpolated =
                        interpolate_line_words(&line.text, start_ms, (end_ms - start_ms).max(80));
                    group_syllables_into_words(&interpolated, &line.text).into()
                }
            } else {
                Vec::new().into()
            };

            let instrumental_break = if !untimed && is_synced {
                let gap_start = if i == 0 { 0 } else { prev_end_for_break };
                let threshold = if i == 0 {
                    INTRO_BREAK_MS
                } else {
                    INTER_LINE_BREAK_MS
                };
                if start_ms - gap_start >= threshold {
                    Some(InstrumentalBreak {
                        start_ms: gap_start,
                        end_ms: start_ms,
                    })
                } else {
                    None
                }
            } else {
                None
            };
            prev_end_for_break = timed_word_end_ms.max(end_ms);

            let is_background = (!line.syllables.is_empty()
                && line.syllables.iter().all(|s| s.is_background))
                || (trimmed.starts_with('(') && trimmed.ends_with(')') && trimmed.len() > 2);
            let is_rtl = is_rtl_text(trimmed);
            let is_joined = is_joined_script(trimmed);

            let romanized_str = if line.transliteration.trim().is_empty() {
                None
            } else {
                Some(line.transliteration.trim().to_string())
            };
            let romanized_words = match romanized_str.as_deref() {
                Some(rom) if !untimed && word_by_word => {
                    romanized_words_for_karaoke(rom, &word_groups, start_ms, end_ms)
                }
                _ => Vec::new(),
            };

            lines.push(TimelineLine {
                text: SharedString::from(line.text.clone()),
                raw_text: line.text,
                start_ms,
                end_ms,
                timed_word_end_ms,
                word_groups,
                stanza_start: draft.stanza_start,
                instrumental_break,
                is_rtl,
                is_joined_script: is_joined,
                is_background,
                vocal_role: roles.get(i).copied().unwrap_or(VocalRole::LeadLeft),
                romanized: romanized_str.map(SharedString::from),
                romanized_words,
                translation: None,
            });
        }

        let untimed = untimed || lyrics_are_untimed(&lines);
        let starts_ms: Arc<[i64]> = lines.iter().map(|l| l.start_ms).collect::<Vec<_>>().into();
        // Real word timing only: interpolated line-synced groups do not count,
        // so pacing can sleep until the next line instead of sweeping at 60fps.
        let has_word_timing =
            res.is_word_synced && lines.iter().any(|l| !l.word_groups.is_empty());

        Self {
            track_id: track_id.to_string(),
            source: res.source.clone(),
            is_synced,
            is_word_synced: res.is_word_synced,
            untimed,
            is_instrumental: res.is_instrumental,
            has_duet,
            has_word_timing,
            starts_ms,
            lines,
        }
    }

    pub fn active_line_index(&self, pos_ms: i64, _hint_idx: isize) -> isize {
        if !self.is_synced || self.untimed || self.lines.is_empty() {
            return -1;
        }
        if self.starts_ms.len() != self.lines.len() {
            // Defensive: a timeline is always built with a parallel start index.
            return -1;
        }
        if pos_ms < self.starts_ms[0] {
            return -1;
        }

        // O(log N) on the immutable, sorted start index.
        let upper = self.starts_ms.partition_point(|&start| start <= pos_ms);
        if upper == 0 {
            return -1;
        }
        let mut idx = upper - 1;
        // Lines sharing a start time are one cue: settle on the first of the run.
        while idx > 0 && self.starts_ms[idx - 1] == self.starts_ms[idx] {
            idx -= 1;
        }
        idx as isize
    }

    pub fn active_break(&self, active_idx: isize, pos_ms: i64) -> Option<(usize, f32)> {
        if self.untimed || !self.is_synced {
            return None;
        }
        let next_idx = (active_idx + 1).max(0) as usize;
        let line = self.lines.get(next_idx)?;
        let brk = line.instrumental_break?;
        if pos_ms >= brk.start_ms && pos_ms < brk.end_ms {
            let span = (brk.end_ms - brk.start_ms).max(1) as f32;
            let progress = ((pos_ms - brk.start_ms) as f32 / span).clamp(0.0, 1.0);
            Some((next_idx, progress))
        } else {
            None
        }
    }

    pub fn in_active_singing_window(&self, active_idx: isize, pos_ms: i64) -> bool {
        if !self.is_synced || self.untimed || self.lines.is_empty() {
            return false;
        }
        if pos_ms < self.lines[0].start_ms - 100 {
            return false;
        }
        let last_idx = self.lines.len() - 1;
        let last_line = &self.lines[last_idx];
        let last_end = last_line
            .timed_word_end_ms
            .max(last_line.end_ms)
            .max(last_line.start_ms + 3000);
        if pos_ms > last_end + 500 {
            return false;
        }

        if active_idx >= 0 && (active_idx as usize) < last_idx {
            let cur = &self.lines[active_idx as usize];
            let sing_end = if !cur.word_groups.is_empty() {
                cur.timed_word_end_ms.max(cur.start_ms + 200)
            } else {
                cur.end_ms.max(cur.start_ms + 800)
            };
            let cur_end = sing_end.max(cur.start_ms + 600);
            let next_start = self.lines[active_idx as usize + 1].start_ms;
            if next_start - cur_end > 400 && pos_ms > cur_end + 150 && pos_ms < next_start - 100 {
                return false;
            }
        }
        true
    }

    pub fn next_boundary_ms(
        &self,
        active_idx: isize,
        pos_ms: i64,
        word_karaoke: bool,
        with_roman_words: bool,
    ) -> Option<i64> {
        if !self.is_synced || self.untimed || self.lines.is_empty() {
            return None;
        }
        let mut best: Option<i64> = None;
        let mut pick = |candidate: i64| {
            if candidate > pos_ms && best.is_none_or(|b| candidate < b) {
                best = Some(candidate);
            }
        };

        if word_karaoke && active_idx >= 0 {
            if let Some(line) = self.lines.get(active_idx as usize) {
                for wg in line.word_groups.iter() {
                    for syl in wg.syllables.iter() {
                        pick(syl.start_ms);
                        pick(syl.end_ms);
                    }
                }
                if with_roman_words {
                    for rw in &line.romanized_words {
                        pick(rw.start_ms);
                        pick(rw.end_ms);
                    }
                }
            }
        }

        let next_idx = (active_idx + 1).max(0) as usize;
        if let Some(next_line) = self.lines.get(next_idx) {
            if word_karaoke {
                pick(next_line.start_ms - 80);
            }
            pick(next_line.start_ms);

            if let Some(brk) = next_line.instrumental_break {
                if pos_ms < brk.start_ms {
                    pick(brk.start_ms);
                } else if pos_ms < brk.end_ms {
                    let span = (brk.end_ms - brk.start_ms).max(1) as f64;
                    for threshold in [0.25, 0.5, 0.75] {
                        pick(brk.start_ms + (threshold * span).ceil() as i64);
                    }
                }
            }
        }

        best
    }
}

/// Lock-free playback clock.
///
/// The audio backend reports its audio-clock position (mpv derives it from
/// played samples). We anchor that position once per event and extrapolate on
/// demand from a monotonic `Instant`, so lyric sync never depends on timer
/// jitter and reading the time never takes a lock.
struct SyncClock {
    epoch: Instant,
    anchor_nanos: AtomicU64,
    anchor_track_ms: AtomicI64,
    playing: AtomicBool,
    buffering: AtomicBool,
    rate_bits: AtomicU64,
    offset_ms: AtomicI64,
}

impl Default for SyncClock {
    fn default() -> Self {
        Self::new()
    }
}

impl SyncClock {
    fn new() -> Self {
        Self {
            epoch: Instant::now(),
            anchor_nanos: AtomicU64::new(0),
            anchor_track_ms: AtomicI64::new(0),
            playing: AtomicBool::new(false),
            buffering: AtomicBool::new(false),
            rate_bits: AtomicU64::new(1.0f64.to_bits()),
            offset_ms: AtomicI64::new(0),
        }
    }

    fn elapsed_nanos(&self) -> u64 {
        self.epoch.elapsed().as_nanos().min(u64::MAX as u128) as u64
    }

    fn anchor(&self, track_ms: i64, playing: bool, buffering: bool, rate: f64, offset_ms: i64) {
        let rate = if rate.is_finite() && rate > 0.0 {
            rate.clamp(0.25, 4.0)
        } else {
            1.0
        };
        self.anchor_nanos
            .store(self.elapsed_nanos(), Ordering::Relaxed);
        self.anchor_track_ms.store(track_ms, Ordering::Relaxed);
        self.rate_bits.store(rate.to_bits(), Ordering::Relaxed);
        self.playing.store(playing, Ordering::Release);
        self.buffering.store(buffering, Ordering::Release);
        self.offset_ms.store(offset_ms, Ordering::Relaxed);
    }

    fn set_transport(&self, playing: bool, buffering: bool) {
        // Freeze at the extrapolated position when leaving the advancing
        // state; otherwise a pause would snap lyrics back to the last anchor.
        if self.advancing() && !(playing && !buffering) {
            let frozen = self.audio_ms();
            self.anchor_track_ms.store(frozen, Ordering::Relaxed);
            self.anchor_nanos
                .store(self.elapsed_nanos(), Ordering::Relaxed);
        }
        self.playing.store(playing, Ordering::Release);
        self.buffering.store(buffering, Ordering::Release);
    }

    fn set_offset(&self, offset_ms: i64) {
        self.offset_ms.store(offset_ms, Ordering::Relaxed);
    }

    fn rate(&self) -> f64 {
        f64::from_bits(self.rate_bits.load(Ordering::Relaxed))
    }

    fn is_playing(&self) -> bool {
        self.playing.load(Ordering::Acquire)
    }

    fn is_buffering(&self) -> bool {
        self.buffering.load(Ordering::Acquire)
    }

    fn advancing(&self) -> bool {
        self.is_playing() && !self.is_buffering()
    }

    /// Backend audio position, extrapolated while playing, frozen otherwise.
    fn audio_ms(&self) -> i64 {
        let base = self.anchor_track_ms.load(Ordering::Relaxed);
        if !self.advancing() {
            return base;
        }
        let elapsed_ms =
            self.elapsed_nanos()
                .saturating_sub(self.anchor_nanos.load(Ordering::Relaxed)) as f64
                / 1_000_000.0;
        base + (elapsed_ms * self.rate()).round() as i64
    }

    /// Lyric position: audio position minus the user's perceptual offset.
    fn lyric_ms(&self) -> i64 {
        self.audio_ms() - self.offset_ms.load(Ordering::Relaxed)
    }
}

/// One armed wakeup for the boundary timer.
#[derive(Clone, Copy, Debug)]
struct ScheduledWake {
    due_at: Instant,
    delay_ms: u64,
}

/// Critically damped spring for follow scrolling.
#[derive(Clone, Copy, Debug, Default)]
struct SpringScroll {
    y: f32,
    velocity: f32,
    initialized: bool,
}

impl SpringScroll {
    fn snap(&mut self, target: f32) {
        self.y = target;
        self.velocity = 0.0;
        self.initialized = true;
    }

    /// Steps the spring with a clamped `dt` (tab switches never jump).
    /// Returns true while the motion is still visible.
    fn step(&mut self, target: f32, dt: f32, stiffness: f32, damping_ratio: f32) -> bool {
        if !self.initialized {
            self.snap(target);
            return false;
        }
        let dt = dt.clamp(0.0, MAX_FRAME_DT);
        if dt <= 0.0 {
            return (target - self.y).abs() > SPRING_SNAP_PX;
        }
        let stiffness = stiffness.max(1.0);
        let omega = stiffness.sqrt();
        let ratio = damping_ratio.max(0.05);
        if (ratio - 1.0).abs() < 0.05 {
            // Exact critically damped solution: unconditionally stable and
            // cannot overshoot when starting from rest.
            let x0 = self.y - target;
            let v0 = self.velocity;
            let decay = (-omega * dt).exp();
            let x = (x0 + (v0 + omega * x0) * dt) * decay;
            let v = (v0 - omega * (v0 + omega * x0) * dt) * decay;
            self.y = target + x;
            self.velocity = v;
        } else {
            // Semi-implicit Euler is only conditionally stable at high
            // stiffness, so integrate in small fixed substeps: the trajectory
            // is then identical at 60Hz, 120Hz and 144Hz.
            let damping = 2.0 * omega * ratio;
            let mut remaining = dt;
            while remaining > 0.0 {
                let h = remaining.min(1.0 / 240.0);
                let accel = -stiffness * (self.y - target) - damping * self.velocity;
                self.velocity += accel * h;
                self.y += self.velocity * h;
                remaining -= h;
            }
        }
        if (target - self.y).abs() < SPRING_SNAP_PX
            && self.velocity.abs() < SPRING_SNAP_VELOCITY
        {
            self.snap(target);
            return false;
        }
        true
    }
}

/// Cached identity of everything a shaped layout depends on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LayoutKey {
    timeline_epoch: u64,
    width_bits: u32,
    font_size_bits: u32,
    style_hash: u64,
    content_hash: u64,
}

/// One shaped syllable/word span inside a wrapped row.
#[derive(Clone)]
struct CachedSpan {
    shaped: ShapedLine,
    width: f32,
    gap_after: f32,
    start_ms: i64,
    end_ms: i64,
}

/// A wrapped visual row of spans.
#[derive(Clone, Default)]
struct CachedRow {
    spans: Vec<CachedSpan>,
    width: f32,
}

/// Everything pre-shaped for one lyric line: rows, sublines and exact height.
#[derive(Clone, Default)]
#[allow(dead_code)]
struct CachedLine {
    rows: Vec<CachedRow>,
    row_line_height: f32,
    main_height: f32,
    roman: Vec<WrappedLine>,
    roman_line_height: f32,
    roman_height: f32,
    translation: Vec<WrappedLine>,
    translation_line_height: f32,
    translation_height: f32,
    top_extra: f32,
    indicator_h: f32,
    height: f32,
    align: TextAlign,
    rtl: bool,
}

/// Per-track, per-width shaped text cache with prefix-sum heights.
#[derive(Default)]
struct KaraokeLayoutCache {
    key: Option<LayoutKey>,
    lines: Vec<Arc<CachedLine>>,
    active_lines: Vec<Arc<CachedLine>>,
    prefix: Vec<f32>,
    width: f32,
}

impl KaraokeLayoutCache {
    fn invalidate(&mut self) {
        // Drop the shaped lines too: they belong to the previous timeline and
        // indexing a newer, shorter timeline with them would panic.
        self.key = None;
        self.lines.clear();
        self.active_lines.clear();
        self.prefix.clear();
    }

    fn total_height(&self) -> f32 {
        *self.prefix.last().unwrap_or(&0.0)
    }

    fn line_top(&self, idx: usize) -> f32 {
        self.prefix.get(idx).copied().unwrap_or(0.0)
    }

    fn line_height(&self, idx: usize) -> f32 {
        self.prefix
            .get(idx + 1)
            .copied()
            .unwrap_or(0.0)
            .max(0.0)
            - self.line_top(idx)
    }

    fn should_rebuild(&self, key: LayoutKey, width: f32) -> bool {
        match self.key {
            None => true,
            Some(old) => {
                if old == key {
                    return false;
                }
                let only_width = LayoutKey {
                    width_bits: old.width_bits,
                    ..key
                } == old;
                !(only_width && (self.width - width).abs() < LAYOUT_WIDTH_HYSTERESIS_PX)
            }
        }
    }

    /// Lines touching the viewport plus a small margin, found by binary search
    /// over the prefix heights.
    fn visible_range(&self, top: f32, viewport: f32) -> std::ops::Range<usize> {
        let n = self.lines.len();
        if n == 0 {
            return 0..0;
        }
        let top = top.max(0.0);
        let bottom = top + viewport.max(1.0);
        let first = self
            .prefix
            .partition_point(|&p| p <= top)
            .saturating_sub(1)
            .min(n - 1);
        let end = self.prefix.partition_point(|&p| p < bottom).min(n);
        first.saturating_sub(2)..(end + 2).min(n)
    }

    #[allow(clippy::too_many_arguments)]
    fn rebuild(
        &mut self,
        window: &mut Window,
        key: LayoutKey,
        lines: &[TimelineLine],
        base_font_size: f32,
        style: &KaraokeStyle,
        font_family: &str,
        theme: &AppTheme,
        show_roman: bool,
        show_translation: bool,
        has_duet: bool,
        weight: FontWeight,
        italic: bool,
        width: f32,
    ) {
        self.key = Some(key);
        self.width = width;

        let text_font = lyric_font(font_family, weight, italic);
        let near_scale = style.near_scale.clamp(0.5, 1.0);
        let active_size = if style.highlight_mode == KaraokeHighlightMode::Scale {
            (base_font_size * 1.05).max(8.0)
        } else {
            base_font_size.max(8.0)
        };
        let normal_size = (base_font_size * near_scale).max(8.0);
        let roman_size = (base_font_size * style.roman_scale).max(10.0);
        let translation_size = (base_font_size * style.translation_scale).max(10.0);
        let roman_color: Hsla =
            with_alpha(theme.karaoke_active_line, style.roman_opacity.clamp(0.0, 1.0)).into();
        let translation_color: Hsla = with_alpha(
            lerp_rgba(theme.karaoke_active_line, theme.accent, 0.28),
            style.translation_opacity.clamp(0.0, 1.0),
        )
        .into();

        let space_active = f32::from(
            shape_span(window, SharedString::from(" "), &text_font, active_size).width,
        );
        let space_normal = if (normal_size - active_size).abs() < 0.01 {
            space_active
        } else {
            f32::from(shape_span(window, SharedString::from(" "), &text_font, normal_size).width)
        };

        self.lines.clear();
        self.active_lines.clear();
        self.prefix.clear();
        self.prefix.push(0.0);
        self.lines.reserve(lines.len());
        self.active_lines.reserve(lines.len());
        self.prefix.reserve(lines.len() + 1);

        for line in lines.iter() {
            let align = line_align_for(line, style, has_duet);
            let active_cfg = ShapeConfig {
                font: &text_font,
                font_size: active_size,
                style,
                align,
                show_roman,
                show_translation,
                roman_size,
                translation_size,
                roman_color,
                translation_color,
                avail_width: width,
                space_width: space_active,
            };
            let active = build_cached_line(window, line, &active_cfg);
            let normal = if (normal_size - active_size).abs() < 0.01 {
                active.clone()
            } else {
                let normal_cfg = ShapeConfig {
                    font: &text_font,
                    font_size: normal_size,
                    space_width: space_normal,
                    ..active_cfg
                };
                build_cached_line(window, line, &normal_cfg)
            };
            let height = active.height.max(normal.height).max(0.0);
            let top = *self.prefix.last().unwrap_or(&0.0);
            self.prefix.push(top + height);
            self.lines.push(Arc::new(normal));
            self.active_lines.push(Arc::new(active));
        }
    }
}

/// Everything needed to shape one line at one scale.
struct ShapeConfig<'a> {
    font: &'a Font,
    font_size: f32,
    style: &'a KaraokeStyle,
    align: TextAlign,
    show_roman: bool,
    show_translation: bool,
    roman_size: f32,
    translation_size: f32,
    roman_color: Hsla,
    translation_color: Hsla,
    avail_width: f32,
    space_width: f32,
}

struct SpanDraft {
    shaped: ShapedLine,
    width: f32,
    gap_after: f32,
    start_ms: i64,
    end_ms: i64,
    can_break_before: bool,
}

fn finish_row(spans: Vec<CachedSpan>) -> CachedRow {
    let mut width = 0.0;
    for (i, span) in spans.iter().enumerate() {
        width += span.width;
        if i + 1 < spans.len() {
            width += span.gap_after;
        }
    }
    CachedRow { spans, width }
}

fn lyric_font(family: &str, weight: FontWeight, italic: bool) -> Font {
    let mut text_font = gpui_font(family.to_string());
    text_font.weight = weight;
    if italic {
        text_font.style = FontStyle::Italic;
    }
    text_font
}

fn lyric_weight_and_italic(anim_style: &str) -> (FontWeight, bool) {
    let weight = match anim_style {
        "hyper_warp" | "chaos_vortex" => FontWeight::BLACK,
        "kinetic_pop" | "glitch_snap" | "elastic_tilt" => FontWeight::EXTRA_BOLD,
        _ => FontWeight::BOLD,
    };
    let italic = matches!(anim_style, "italic_wave" | "chaos_vortex");
    (weight, italic)
}

fn sanitize_span_text(text: &SharedString) -> SharedString {
    if text.contains('\n') || text.contains('\r') {
        SharedString::from(
            text.chars()
                .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
                .collect::<String>(),
        )
    } else {
        text.clone()
    }
}

fn shape_span(
    window: &mut Window,
    text: SharedString,
    text_font: &Font,
    font_size: f32,
) -> ShapedLine {
    let run = TextRun {
        len: text.len(),
        font: text_font.clone(),
        color: Hsla::default(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(text, px(font_size), &[run], None)
}

fn shape_wrapped(
    window: &mut Window,
    text: SharedString,
    text_font: &Font,
    font_size: f32,
    color: Hsla,
    wrap_width: f32,
) -> Vec<WrappedLine> {
    let run = TextRun {
        len: text.len(),
        font: text_font.clone(),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_text(text, px(font_size), &[run], Some(px(wrap_width.max(20.0))), None)
        .map(|lines| lines.into_iter().collect())
        .unwrap_or_default()
}

fn line_align_for(line: &TimelineLine, style: &KaraokeStyle, has_duet: bool) -> TextAlign {
    if has_duet {
        match line.vocal_role {
            VocalRole::LeadLeft => TextAlign::Left,
            VocalRole::DuetRight => TextAlign::Right,
            VocalRole::UnisonCenter => TextAlign::Center,
        }
    } else if line.is_rtl {
        TextAlign::Right
    } else if style.align == KaraokeAlign::Center {
        TextAlign::Center
    } else {
        TextAlign::Left
    }
}

fn build_cached_line(
    window: &mut Window,
    line: &TimelineLine,
    cfg: &ShapeConfig<'_>,
) -> CachedLine {
    let font_size = if line.is_background {
        cfg.font_size * 0.65
    } else {
        cfg.font_size
    };
    let line_height = (font_size * cfg.style.line_height_factor.max(0.8)).max(1.0);

    let mut drafts: Vec<SpanDraft> = Vec::new();
    if !line.word_groups.is_empty() {
        for group in line.word_groups.iter() {
            let count = group.syllables.len();
            for (si, syllable) in group.syllables.iter().enumerate() {
                let text = sanitize_span_text(&syllable.display);
                if text.trim().is_empty() {
                    continue;
                }
                let shaped = shape_span(window, text, cfg.font, font_size);
                let width = f32::from(shaped.width);
                drafts.push(SpanDraft {
                    shaped,
                    width,
                    gap_after: if si + 1 == count && group.has_trailing_space {
                        cfg.space_width
                    } else {
                        0.0
                    },
                    start_ms: syllable.start_ms,
                    end_ms: syllable.end_ms,
                    can_break_before: group.can_wrap && si > 0,
                });
            }
        }
    } else {
        for word in line.raw_text.split_whitespace() {
            let text = SharedString::from(word.to_string());
            let shaped = shape_span(window, text, cfg.font, font_size);
            let width = f32::from(shaped.width);
            drafts.push(SpanDraft {
                shaped,
                width,
                gap_after: cfg.space_width,
                start_ms: line.start_ms,
                end_ms: line.end_ms,
                can_break_before: false,
            });
        }
    }
    if line.is_rtl {
        drafts.reverse();
    }

    let avail = cfg.avail_width.max(40.0);
    let mut rows: Vec<CachedRow> = Vec::new();
    let mut current: Vec<CachedSpan> = Vec::new();
    let mut x = 0.0f32;
    let mut break_allowed = true;
    for draft in drafts {
        if !current.is_empty() && break_allowed && x + draft.width > avail {
            rows.push(finish_row(std::mem::take(&mut current)));
            x = 0.0;
        }
        x += draft.width + draft.gap_after;
        break_allowed = draft.gap_after > 0.0 || draft.can_break_before;
        current.push(CachedSpan {
            shaped: draft.shaped,
            width: draft.width,
            gap_after: draft.gap_after,
            start_ms: draft.start_ms,
            end_ms: draft.end_ms,
        });
    }
    if !current.is_empty() {
        rows.push(finish_row(current));
    }
    let main_height = rows.len() as f32 * line_height;

    // Background vocals keep their sublines proportional to the shrunken lead.
    let sub_scale = (font_size / cfg.font_size.max(1.0)).clamp(0.5, 1.0);
    let roman_size = cfg.roman_size * sub_scale;
    let translation_size = cfg.translation_size * sub_scale;

    let roman = if cfg.show_roman {
        line.romanized
            .as_ref()
            .map(|text| shape_wrapped(window, text.clone(), cfg.font, roman_size, cfg.roman_color, avail))
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let roman_line_height = roman_size * 1.3;
    let roman_height = roman.len() as f32 * roman_line_height;

    let translation = if cfg.show_translation {
        line.translation
            .as_ref()
            .map(|text| {
                shape_wrapped(
                    window,
                    text.clone(),
                    cfg.font,
                    translation_size,
                    cfg.translation_color,
                    avail,
                )
            })
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let translation_line_height = translation_size * 1.3;
    let translation_height = translation.len() as f32 * translation_line_height;

    let top_extra = if line.stanza_start && line.instrumental_break.is_none() {
        cfg.style.stanza_gap.max(0.0)
    } else {
        0.0
    };
    let indicator_h = if line
        .instrumental_break
        .is_some_and(|b| b.end_ms - b.start_ms >= BREAK_INDICATOR_MIN_MS)
    {
        font_size * 0.55
    } else {
        0.0
    };

    let mut height = top_extra
        + indicator_h
        + cfg.style.line_pad_y.max(0.0) * 2.0
        + main_height
        + cfg.style.line_spacing.max(0.0);
    if !roman.is_empty() {
        height += cfg.style.subline_gap.max(0.0) + roman_height;
    }
    if !translation.is_empty() {
        height += cfg.style.subline_gap.max(0.0) + translation_height;
    }

    CachedLine {
        rows,
        row_line_height: line_height,
        main_height,
        roman,
        roman_line_height,
        roman_height,
        translation,
        translation_line_height,
        translation_height,
        top_extra,
        indicator_h,
        height,
        align: cfg.align,
        rtl: line.is_rtl,
    }
}

fn karaoke_style_hash(style: &KaraokeStyle) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for value in [
        style.font_size,
        style.line_spacing,
        style.line_height_factor,
        style.line_pad_y,
        style.subline_gap,
        style.stanza_gap,
        style.roman_scale,
        style.translation_scale,
        style.near_scale,
        style.roman_opacity,
        style.translation_opacity,
    ] {
        value.to_bits().hash(&mut hasher);
    }
    (style.align == KaraokeAlign::Center).hash(&mut hasher);
    (style.highlight_mode == KaraokeHighlightMode::Scale).hash(&mut hasher);
    hasher.finish()
}

fn ease_out(t: f32, power: f32) -> f32 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv.powf(power.max(1.0))
}

/// Fades a line out before its outer edge (`half_h` from its center) reaches
/// the viewport's, so no line is ever seen cut in half.
fn edge_fade(center_y: f32, half_h: f32, viewport_h: f32, fade_px: f32) -> f32 {
    if viewport_h <= 0.0 {
        return 1.0;
    }
    let fade = (fade_px - half_h).max(12.0);
    let top = ((center_y - half_h) / fade).clamp(0.0, 1.0);
    let bottom = ((viewport_h - center_y - half_h) / fade).clamp(0.0, 1.0);
    let t = top.min(bottom).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[derive(Clone, Debug, Default)]
struct TrackMeta {
    id: String,
    title: String,
    artist: String,
    album: String,
    duration_ms: u64,
    video_id: String,
    playback_url: String,
}

impl From<&PlayableTrack> for TrackMeta {
    fn from(t: &PlayableTrack) -> Self {
        Self {
            id: t.media_id(),
            title: t.title.clone(),
            artist: t.artist.clone(),
            album: t.album.clone(),
            duration_ms: t.duration_ms.max(0) as u64,
            video_id: t.video_id.clone(),
            playback_url: t.playback_url.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ActiveMenu {
    None,
    Provider,
    Animation,
    Translation,
}

/// Synced karaoke lyrics view with immutable `LyricsTimeline`, active-only pacing (~0% idle CPU),
/// smooth follow-scroll, `AppTheme.schema.karaoke` styling, and translation/romanization support.
pub struct KaraokeView {
    pub theme: AppTheme,
    pub app_state: Arc<AppState>,
    pub app_handle: AppHandle,
    pub artwork: Entity<ArtworkCache>,
    pub track_id: Option<String>,
    pub current_ms: u64,
    pub is_playing: bool,
    /// Embedded views (Now Playing) hide the karaoke toolbar, matching the
    /// reference's `showHeaderControls={false}`.
    pub show_toolbar: bool,

    raw_result: Option<LyricsResult>,
    timeline: LyricsTimeline,
    timeline_epoch: u64,
    track_meta: Option<TrackMeta>,

    clock: SyncClock,
    clock_track: Option<String>,
    last_ext_ms: u64,
    last_ext_playing: bool,

    layout: KaraokeLayoutCache,
    spring: SpringScroll,
    scroll_handle: ScrollHandle,
    following: bool,
    scroll_yield_until: Option<Instant>,
    last_frame_at: Option<Instant>,
    layout_retries: u8,

    wake_generation: u64,
    scheduled_wake: Option<ScheduledWake>,

    select_mode: bool,
    selected_indices: HashSet<usize>,
    active_menu: ActiveMenu,
    show_romanized: bool,
    roman_loading: bool,
    translation_loading: bool,
    lyrics_loading: bool,
    last_roman_sig: Option<String>,
    last_trans_sig: Option<String>,
    last_word_by_word: bool,
}

impl KaraokeView {
    pub fn new(
        theme: AppTheme,
        app_state: Arc<AppState>,
        app_handle: AppHandle,
        artwork: Entity<ArtworkCache>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial = app_state.playback.snapshot();
        let track_meta = initial.current.as_ref().map(TrackMeta::from);
        let init_tid = track_meta.as_ref().map(|t| t.id.clone());
        let show_romanized = app_state.prefs.lyrics_transliteration();
        let word_by_word = app_state.prefs.word_by_word();
        let speed = if initial.speed > 0.0 {
            initial.speed
        } else {
            1.0
        };

        let mut rx = app_state.event_bus.subscribe();
        cx.spawn(async move |this, cx| loop {
            let event = match rx.recv().await {
                Ok(ev) => ev,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            };
            match event {
                CoreEvent::PlayerStateChanged(state) => {
                    let pos_ms = state.get("positionMs").and_then(|v| v.as_u64());
                    let playing = state.get("isPlaying").and_then(|v| v.as_bool());
                    let buffering = state.get("isBuffering").and_then(|v| v.as_bool());
                    let ev_speed = state.get("speed").and_then(|v| v.as_f64());
                    let current_track = state
                        .get("current")
                        .and_then(|v| {
                            serde_json::from_value::<Option<PlayableTrack>>(v.clone()).ok()
                        })
                        .flatten();
                    let keep = this
                        .update(cx, |view, cx| {
                            if let Some(track) = current_track {
                                let meta = TrackMeta::from(&track);
                                let changed =
                                    view.track_meta.as_ref().map(|m| &m.id) != Some(&meta.id);
                                view.track_meta = Some(meta.clone());
                                if changed {
                                    view.on_track_changed(meta, cx);
                                }
                            }
                            if let Some(ms) = pos_ms {
                                view.current_ms = ms;
                            }
                            if let Some(p) = playing {
                                view.is_playing = p;
                            }
                            let next_playing = playing.unwrap_or_else(|| view.clock.is_playing());
                            let next_buffering =
                                buffering.unwrap_or_else(|| view.clock.is_buffering());
                            let next_speed = ev_speed.unwrap_or_else(|| view.clock.rate());
                            let next_ms = pos_ms.unwrap_or(view.current_ms);
                            view.last_ext_ms = view.current_ms;
                            view.last_ext_playing = view.is_playing;
                            view.anchor_from_backend(
                                next_ms,
                                next_playing,
                                next_buffering,
                                next_speed,
                                false,
                            );
                            cx.notify();
                        })
                        .is_ok();
                    if !keep {
                        break;
                    }
                }
                CoreEvent::LyricsResolved { track_id, payload } => {
                    if let Ok(res) = serde_json::from_value::<LyricsResult>(payload) {
                        let keep = this
                            .update(cx, |view, cx| {
                                view.apply_lyrics(&track_id, &res, cx);
                            })
                            .is_ok();
                        if !keep {
                            break;
                        }
                    }
                }
                _ => {}
            }
        })
        .detach();

        let initial_offset = app_state
            .prefs
            .get_lyrics_offset(init_tid.as_deref().unwrap_or(""));
        let clock = SyncClock::new();
        clock.anchor(
            initial.position_ms as i64,
            initial.is_playing,
            initial.is_buffering,
            speed,
            initial_offset,
        );

        let mut view = Self {
            theme,
            app_state: Arc::clone(&app_state),
            app_handle,
            artwork,
            track_id: init_tid.clone(),
            current_ms: initial.position_ms,
            is_playing: initial.is_playing,
            show_toolbar: true,
            raw_result: None,
            timeline: LyricsTimeline::default(),
            timeline_epoch: 0,
            track_meta: track_meta.clone(),
            clock,
            clock_track: init_tid.clone(),
            last_ext_ms: initial.position_ms,
            last_ext_playing: initial.is_playing,
            layout: KaraokeLayoutCache::default(),
            spring: SpringScroll::default(),
            scroll_handle: ScrollHandle::new(),
            following: true,
            scroll_yield_until: None,
            last_frame_at: None,
            layout_retries: 0,
            wake_generation: 0,
            scheduled_wake: None,
            select_mode: false,
            selected_indices: HashSet::new(),
            active_menu: ActiveMenu::None,
            show_romanized,
            roman_loading: false,
            translation_loading: false,
            lyrics_loading: false,
            last_roman_sig: None,
            last_trans_sig: None,
            last_word_by_word: word_by_word,
        };

        // Startup hydration when a track is already loaded in playback at construction time.
        if let Some(meta) = track_meta {
            view.trigger_initial_hydration(meta, cx);
        }

        view
    }

    pub fn apply_lyrics(&mut self, track_id: &str, res: &LyricsResult, cx: &mut Context<Self>) {
        let same_track = self.track_id.as_deref() == Some(track_id);
        if !same_track {
            self.selected_indices.clear();
            self.select_mode = false;
            self.following = true;
            self.scroll_yield_until = None;
            self.last_roman_sig = None;
            self.last_trans_sig = None;
        }
        self.track_id = Some(track_id.to_string());
        self.lyrics_loading = false;
        self.raw_result = Some(res.clone());
        let artist = self
            .track_meta
            .as_ref()
            .filter(|m| m.id == track_id)
            .map(|m| m.artist.as_str())
            .unwrap_or("");
        let wbw = self.app_state.prefs.word_by_word();
        self.last_word_by_word = wbw;
        self.timeline = LyricsTimeline::from_result(track_id, artist, res, wbw);
        self.timeline_epoch = self.timeline_epoch.wrapping_add(1);
        self.layout.invalidate();
        self.spring.initialized = false;
        self.invalidate_wake();
        self.last_roman_sig = None;
        self.last_trans_sig = None;

        self.maybe_fetch_enrichment(cx);
        cx.notify();
    }

    fn on_track_changed(&mut self, meta: TrackMeta, cx: &mut Context<Self>) {
        let new_tid = meta.id.clone();
        if self.track_id.as_deref() == Some(new_tid.as_str()) {
            return;
        }
        self.track_id = Some(new_tid);
        self.raw_result = None;
        self.timeline = LyricsTimeline::default();
        // Do not let the previous track's position flash against new lyrics.
        self.current_ms = 0;
        self.last_ext_ms = 0;
        self.clock.anchor(
            0,
            self.clock.is_playing(),
            self.clock.is_buffering(),
            self.clock.rate(),
            self.current_offset_ms(),
        );
        self.clock_track = self.track_id.clone();
        self.timeline_epoch = self.timeline_epoch.wrapping_add(1);
        self.layout.invalidate();
        self.spring.initialized = false;
        self.following = true;
        self.scroll_yield_until = None;
        self.select_mode = false;
        self.selected_indices.clear();
        self.invalidate_wake();
        self.last_roman_sig = None;
        self.last_trans_sig = None;
        self.trigger_initial_hydration(meta, cx);
    }

    fn trigger_initial_hydration(&mut self, meta: TrackMeta, cx: &mut Context<Self>) {
        let expected_tid = meta.id.clone();
        let state = Arc::clone(&self.app_state);
        let word_by_word = state.prefs.word_by_word();
        let preferred = state.prefs.lyrics_provider_id();
        self.lyrics_loading = true;

        cx.spawn(async move |this, cx| {
            // Provider payload parsing and local reads must not occupy GPUI's
            // foreground executor, including when Karaoke is not visible.
            let res = tokio::spawn(async move {
                let local_res = if !meta.playback_url.is_empty() {
                    let url = meta.playback_url.clone();
                    tokio::task::spawn_blocking(move || local_lyrics::read_local_lyrics(&url))
                        .await
                        .ok()
                        .flatten()
                } else {
                    None
                };
                if let Some(local) = local_res.filter(|r| !r.is_empty()) {
                    local
                } else {
                    let dur_secs = if meta.duration_ms > 0 {
                        Some((meta.duration_ms / 1000) as i64)
                    } else {
                        None
                    };
                    let vid = if meta.video_id.is_empty() {
                        None
                    } else {
                        Some(meta.video_id.as_str())
                    };
                    let excludes = HashSet::new();
                    state
                        .lyrics_repo
                        .get_lyrics_with_partials(
                            &meta.title,
                            &meta.artist,
                            &meta.album,
                            dur_secs,
                            false,
                            word_by_word,
                            vid,
                            &preferred,
                            &excludes,
                            |_| {},
                        )
                        .await
                }
            })
            .await
            .unwrap_or_else(|_| LyricsResult::empty());

            let _ = this.update(cx, |view, cx| {
                let still_same = view.track_id.as_deref() == Some(expected_tid.as_str());
                if still_same {
                    view.lyrics_loading = false;
                    // Only apply if lyrics haven't already arrived via EventBus or if new result is richer
                    if view.timeline.lines.is_empty() && !res.is_empty() {
                        view.apply_lyrics(&expected_tid, &res, cx);
                    } else {
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// Reconciles the lock-free clock with a position reported by the audio
    /// backend (mpv's audio clock, which advances with played samples). Small
    /// forward drift keeps the extrapolated clock; a seek, stall, rate change
    /// or large drift re-anchors it.
    fn anchor_from_backend(
        &mut self,
        audio_ms: u64,
        playing: bool,
        buffering: bool,
        speed: f64,
        force_snap: bool,
    ) {
        let speed = if speed.is_finite() && speed > 0.0 {
            speed
        } else {
            1.0
        };
        let predicted = self.clock.audio_ms();
        let hard_change = force_snap
            || self.clock_track != self.track_id
            || playing != self.clock.is_playing()
            || buffering != self.clock.is_buffering()
            || (speed - self.clock.rate()).abs() > 0.001;
        let drifted = ((audio_ms as i64 - predicted) as f64).abs() > CLOCK_DRIFT_SNAP_MS;

        if hard_change || !playing || buffering || drifted {
            let mut anchored_ms = audio_ms as i64;
            if !hard_change && playing && !buffering && anchored_ms < predicted {
                let back_diff = predicted - anchored_ms;
                if (back_diff as f64) <= BACKWARD_HYSTERESIS_MS {
                    anchored_ms = predicted;
                }
            }
            self.clock.anchor(
                anchored_ms,
                playing,
                buffering,
                speed,
                self.current_offset_ms(),
            );
        } else {
            self.clock.set_transport(playing, buffering);
        }
        self.clock_track = self.track_id.clone();
    }

    /// Picks up externally-assigned `current_ms` / `is_playing` (the bridge and
    /// Now Playing both write those fields directly).
    fn sync_external_transport(&mut self) {
        if self.current_ms == self.last_ext_ms && self.is_playing == self.last_ext_playing {
            return;
        }
        self.last_ext_ms = self.current_ms;
        self.last_ext_playing = self.is_playing;
        let buffering = self.clock.is_buffering();
        let rate = self.clock.rate();
        self.anchor_from_backend(self.current_ms, self.is_playing, buffering, rate, false);
    }

    fn effective_pos_ms(&self) -> i64 {
        let offset = self.current_offset_ms();
        self.clock.set_offset(offset);
        self.clock.lyric_ms()
    }

    pub(crate) fn current_offset_ms(&self) -> i64 {
        self.track_id
            .as_deref()
            .map(|id| self.app_state.prefs.get_lyrics_offset(id))
            .unwrap_or(0)
    }

    fn is_word_karaoke_active(&self) -> bool {
        self.timeline.is_synced
            && !self.timeline.untimed
            && self.timeline.has_word_timing
            && self.app_state.prefs.word_by_word()
    }

    fn invalidate_wake(&mut self) {
        self.wake_generation = self.wake_generation.wrapping_add(1);
        self.scheduled_wake = None;
    }

    /// Arms a single one-shot wakeup for the next lyric boundary. Nothing
    /// polls: the timer exists only while audio advances, and seeks, track
    /// changes and pauses invalidate it by generation.
    fn schedule_wake(&mut self, cx: &mut Context<Self>, delay_ms: i64) {
        if !self.clock.advancing() {
            return;
        }
        let delay_ms = delay_ms.clamp(4, 180_000) as u64;
        let now = Instant::now();
        if let Some(wake) = self.scheduled_wake {
            if wake.due_at > now && wake.delay_ms.abs_diff(delay_ms) < 15 {
                return;
            }
        }
        self.wake_generation = self.wake_generation.wrapping_add(1);
        let generation = self.wake_generation;
        self.scheduled_wake = Some(ScheduledWake {
            due_at: now + Duration::from_millis(delay_ms),
            delay_ms,
        });
        cx.spawn(async move |this, cx| {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            let _ = this.update(cx, |view, cx| {
                view.scheduled_wake = None;
                if view.wake_generation != generation || !view.clock.advancing() {
                    return;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn resume_following(&mut self, cx: &mut Context<Self>) {
        self.following = true;
        self.scroll_yield_until = None;
        self.spring.velocity = 0.0;
        cx.notify();
    }

    fn viewport_height(&self) -> f32 {
        f32::from(self.scroll_handle.bounds().size.height).max(0.0)
    }

    fn content_width(&self, inset: f32) -> f32 {
        (f32::from(self.scroll_handle.bounds().size.width) - inset * 2.0).max(0.0)
    }

    fn scroll_offset(&self) -> f32 {
        (-f32::from(self.scroll_handle.offset().y)).max(0.0)
    }

    /// While follow mode is yielded, the real scroll offset is the source of
    /// truth; mirror it into the spring so resuming starts without a jump.
    fn sync_spring_from_scroll(&mut self) {
        self.spring.y = self.scroll_offset();
        self.spring.velocity = 0.0;
        self.spring.initialized = true;
    }

    /// Offset that places the active line at the focal ratio of the viewport.
    /// The top spacer is `focal * viewport`, so the target reduces to the
    /// line's own top plus half its height.
    fn spring_target(&self, active_idx: isize) -> f32 {
        let n = self.layout.lines.len();
        if n == 0 {
            return 0.0;
        }
        let idx = active_idx.clamp(0, n.saturating_sub(1) as isize) as usize;
        let line_h = self.layout.line_height(idx);
        let target = self.layout.line_top(idx) + line_h * 0.5;
        target.clamp(0.0, self.layout.total_height().max(0.0))
    }

    fn layout_key(
        &self,
        width: f32,
        font_size: f32,
        style: &KaraokeStyle,
        weight: FontWeight,
        italic: bool,
    ) -> LayoutKey {
        let mut content = std::collections::hash_map::DefaultHasher::new();
        self.show_romanized.hash(&mut content);
        (style.show_translation
            && self.app_state.prefs.lyrics_translation_lang() != "off")
            .hash(&mut content);
        self.timeline.has_duet.hash(&mut content);
        self.is_word_karaoke_active().hash(&mut content);
        weight.0.to_bits().hash(&mut content);
        italic.hash(&mut content);
        self.theme.font_family.hash(&mut content);
        for color in [
            self.theme.karaoke_active_line,
            self.theme.karaoke_active_word,
            self.theme.accent,
        ] {
            color.r.to_bits().hash(&mut content);
            color.g.to_bits().hash(&mut content);
            color.b.to_bits().hash(&mut content);
            color.a.to_bits().hash(&mut content);
        }
        LayoutKey {
            timeline_epoch: self.timeline_epoch,
            width_bits: width.round().to_bits(),
            font_size_bits: font_size.to_bits(),
            style_hash: karaoke_style_hash(style),
            content_hash: content.finish(),
        }
    }

    fn ensure_layout(
        &mut self,
        window: &mut Window,
        width: f32,
        font_size: f32,
        weight: FontWeight,
        italic: bool,
    ) {
        if width <= 1.0 {
            return;
        }
        let style = self.theme.schema.karaoke.clone();
        let key = self.layout_key(width, font_size, &style, weight, italic);
        if !self.layout.should_rebuild(key, width) {
            return;
        }
        let show_translation =
            style.show_translation && self.app_state.prefs.lyrics_translation_lang() != "off";
        let font_family = self.theme.font_family.clone();
        self.layout.rebuild(
            window,
            key,
            &self.timeline.lines,
            font_size,
            &style,
            &font_family,
            &self.theme,
            self.show_romanized,
            show_translation,
            self.timeline.has_duet,
            weight,
            italic,
            width,
        );
    }

    /// The per-frame brain: reconciles the clock, steps the scroll spring,
    /// and requests exactly one frame only when something can still move.
    fn prepare_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = Instant::now();
        let dt = self
            .last_frame_at
            .map(|t| now.duration_since(t).as_secs_f32().min(MAX_FRAME_DT))
            .unwrap_or(0.0);
        self.last_frame_at = Some(now);

        let style = self.theme.schema.karaoke.clone();
        let text_scale = self.app_state.prefs.lyrics_text_scale() as f32;
        let font_size = (style.font_size * text_scale).clamp(16.0, 56.0);
        let anim_style = self.app_state.prefs.lyrics_animation();
        let (weight, italic) = lyric_weight_and_italic(&anim_style);

        let viewport = self.viewport_height();
        let width = self.content_width(style.inset_px.max(0.0));
        if width > 1.0 {
            self.ensure_layout(window, width, font_size, weight, italic);
        }

        let pos_ms = self.effective_pos_ms();
        let active_idx = self.timeline.active_line_index(pos_ms, -1);

        if !self.following {
            if let Some(until) = self.scroll_yield_until {
                if now >= until
                    && !self.select_mode
                    && self.timeline.is_synced
                    && !self.timeline.untimed
                {
                    self.following = true;
                    self.scroll_yield_until = None;
                    self.spring.velocity = 0.0;
                }
            }
        }

        let mut wants_frame = false;
        if self.following {
            if viewport > 0.0 && !self.layout.lines.is_empty() {
                let target = self.spring_target(active_idx);
                if self.clock.advancing() {
                    wants_frame |= self.spring.step(
                        target,
                        dt,
                        style.spring_stiffness,
                        style.spring_damping_ratio,
                    );
                } else {
                    self.spring.snap(target);
                }
                self.scroll_handle
                    .set_offset(Point::new(px(0.0), px(-self.spring.y)));
            }
        } else {
            self.sync_spring_from_scroll();
        }

        let word_karaoke = self.is_word_karaoke_active();
        if self.clock.advancing()
            && word_karaoke
            && self.timeline.in_active_singing_window(active_idx, pos_ms)
        {
            wants_frame = true;
        }

        // The first render(s) happen before layout has measured the scroll
        // viewport. Ask for at most a few frames to pick up its bounds; this
        // can never become an idle repaint loop.
        if viewport <= 0.0 || self.layout.lines.is_empty() {
            if self.layout_retries < 4 && !self.timeline.lines.is_empty() {
                self.layout_retries += 1;
                wants_frame = true;
            }
        } else {
            self.layout_retries = 0;
        }

        let break_active = self.timeline.active_break(active_idx, pos_ms).is_some();

        if wants_frame {
            request_capped_frame(now, window, cx);
        } else if self.clock.advancing() {
            if break_active {
                // Breathing dots only need a slow tick, not 60fps.
                self.schedule_wake(cx, style.instrumental_pulse_ms as i64);
            } else if self.timeline.is_synced && !self.timeline.untimed {
                let offset_ms = self.current_offset_ms();
                let with_roman_words = self.show_romanized && word_karaoke;
                if let Some(next_pos_ms) = self.timeline.next_boundary_ms(
                    active_idx,
                    pos_ms,
                    word_karaoke,
                    with_roman_words,
                ) {
                    let target_audio = (next_pos_ms + offset_ms) as f64;
                    let now_audio = self.clock.audio_ms() as f64;
                    let rate = self.clock.rate().max(0.1);
                    let delay = (((target_audio - now_audio) / rate).round() as i64)
                        .clamp(4, 180_000);
                    self.schedule_wake(cx, delay);
                }
            }
        }
    }

    fn seek_to_line(&mut self, start_ms: i64, cx: &mut Context<Self>) {
        if !self.timeline.is_synced || self.timeline.untimed {
            return;
        }
        let offset = self.current_offset_ms();
        let target_ms = (start_ms + offset).max(0) as u64;
        self.current_ms = target_ms;
        self.last_ext_ms = target_ms;
        self.anchor_from_backend(
            target_ms,
            self.clock.is_playing(),
            self.clock.is_buffering(),
            self.clock.rate(),
            true,
        );
        self.invalidate_wake();
        self.spring.initialized = false;

        let pb = Arc::clone(&self.app_state.playback);
        tokio::spawn(async move {
            pb.seek(Duration::from_millis(target_ms)).await;
        });
        cx.notify();
    }

    fn resolve_track_meta(&self) -> Option<TrackMeta> {
        if let Some(ref m) = self.track_meta {
            return Some(m.clone());
        }
        self.app_state
            .playback
            .snapshot()
            .current
            .as_ref()
            .map(TrackMeta::from)
    }

    pub(crate) fn refetch_with_provider(&mut self, provider: LyricsProviderId, cx: &mut Context<Self>) {
        let Some(meta) = self.resolve_track_meta() else {
            return;
        };
        self.active_menu = ActiveMenu::None;
        self.app_state.prefs.set_lyrics_provider_id(provider.id());
        self.lyrics_loading = true;
        let expected_tid = meta.id.clone();
        let state = Arc::clone(&self.app_state);
        let word_by_word = state.prefs.word_by_word();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = tokio::spawn(async move {
                let dur_secs = if meta.duration_ms > 0 {
                    Some((meta.duration_ms / 1000) as i64)
                } else {
                    None
                };
                let vid = if meta.video_id.is_empty() {
                    None
                } else {
                    Some(meta.video_id.as_str())
                };
                if provider == LyricsProviderId::Auto {
                    let excludes = HashSet::new();
                    state
                        .lyrics_repo
                        .get_lyrics_with_partials(
                            &meta.title,
                            &meta.artist,
                            &meta.album,
                            dur_secs,
                            true,
                            word_by_word,
                            vid,
                            provider.id(),
                            &excludes,
                            |_| {},
                        )
                        .await
                } else {
                    state
                        .lyrics_repo
                        .fetch_from_provider(
                            provider.id(),
                            &meta.title,
                            &meta.artist,
                            &meta.album,
                            dur_secs,
                            vid,
                        )
                        .await
                        .unwrap_or_else(LyricsResult::empty)
                }
            })
            .await
            .unwrap_or_else(|_| LyricsResult::empty());

            let _ = this.update(cx, |view, cx| {
                if view.track_id.as_deref() == Some(expected_tid.as_str()) {
                    view.lyrics_loading = false;
                    if !res.is_empty() {
                        view.apply_lyrics(&expected_tid, &res, cx);
                    } else {
                        view.app_handle.show_toast(
                            ToastSeverity::Info,
                            format!("No lyrics from {}", provider.title()),
                            None,
                            cx,
                        );
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn maybe_fetch_enrichment(&mut self, cx: &mut Context<Self>) {
        if self.timeline.lines.is_empty() || self.timeline.is_instrumental {
            return;
        }
        let track_key = self.timeline.track_id.clone();
        let line_texts: Vec<String> = self
            .timeline
            .lines
            .iter()
            .map(|l| l.raw_text.clone())
            .collect();

        // Romanization
        if self.show_romanized {
            let needs_rom = self
                .timeline
                .lines
                .iter()
                .any(|l| l.romanized.is_none() && needs_romanization(&l.raw_text));
            let sig = format!("{track_key}|{}", line_texts.len());
            if needs_rom && self.last_roman_sig.as_deref() != Some(sig.as_str()) {
                self.last_roman_sig = Some(sig);
                self.roman_loading = true;
                let translator = Arc::clone(&self.app_state.lyrics_translator);
                let texts = line_texts.clone();
                let expected_tid = track_key.clone();
                cx.spawn(async move |this, cx| {
                    let results = translator.romanize(&expected_tid, &texts).await;
                    let _ = this.update(cx, |view, cx| {
                        view.roman_loading = false;
                        if view.timeline.track_id == expected_tid
                            && view.timeline.lines.len() == results.len()
                        {
                            let wbw = view.is_word_karaoke_active();
                            for (line, rom_opt) in view.timeline.lines.iter_mut().zip(results) {
                                if line.romanized.is_none() {
                                    if let Some(rom) = rom_opt {
                                        if wbw && !view.timeline.untimed {
                                            line.romanized_words = romanized_words_for_karaoke(
                                                &rom,
                                                &line.word_groups,
                                                line.start_ms,
                                                line.end_ms,
                                            );
                                        }
                                        line.romanized = Some(SharedString::from(rom));
                                    }
                                }
                            }
                            view.timeline_epoch = view.timeline_epoch.wrapping_add(1);
                            view.layout.invalidate();
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
        }

        // Translation
        let target_lang = self.app_state.prefs.lyrics_translation_lang();
        if self.theme.schema.karaoke.show_translation && target_lang != "off" {
            let sig = format!("{track_key}|{target_lang}|{}", line_texts.len());
            if self.last_trans_sig.as_deref() != Some(sig.as_str()) {
                self.last_trans_sig = Some(sig);
                self.translation_loading = true;
                let translator = Arc::clone(&self.app_state.lyrics_translator);
                let texts = line_texts;
                let expected_tid = track_key;
                cx.spawn(async move |this, cx| {
                    let results = translator
                        .translate(&expected_tid, &target_lang, &texts)
                        .await;
                    let _ = this.update(cx, |view, cx| {
                        view.translation_loading = false;
                        if view.timeline.track_id == expected_tid
                            && view.timeline.lines.len() == results.len()
                        {
                            for (line, tr_opt) in view.timeline.lines.iter_mut().zip(results) {
                                line.translation = tr_opt.map(SharedString::from);
                            }
                            view.timeline_epoch = view.timeline_epoch.wrapping_add(1);
                            view.layout.invalidate();
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
        }
    }

    fn rebuild_timeline_preserving_enrichment(&mut self, cx: &mut Context<Self>) {
        let Some(res) = self.raw_result.clone() else {
            return;
        };
        let prev_translations: Vec<Option<SharedString>> = self
            .timeline
            .lines
            .iter()
            .map(|l| l.translation.clone())
            .collect();
        let prev_roman: Vec<Option<SharedString>> = self
            .timeline
            .lines
            .iter()
            .map(|l| l.romanized.clone())
            .collect();
        let tid = self.timeline.track_id.clone();
        let artist = self
            .track_meta
            .as_ref()
            .map(|m| m.artist.as_str())
            .unwrap_or("");
        let wbw = self.app_state.prefs.word_by_word();
        self.last_word_by_word = wbw;
        self.timeline = LyricsTimeline::from_result(&tid, artist, &res, wbw);

        if self.timeline.lines.len() == prev_translations.len() {
            for ((line, tr), rom) in self
                .timeline
                .lines
                .iter_mut()
                .zip(prev_translations)
                .zip(prev_roman)
            {
                line.translation = tr;
                if line.romanized.is_none() {
                    if let Some(r) = rom {
                        if wbw && !self.timeline.untimed {
                            line.romanized_words = romanized_words_for_karaoke(
                                r.as_ref(),
                                &line.word_groups,
                                line.start_ms,
                                line.end_ms,
                            );
                        }
                        line.romanized = Some(r);
                    }
                }
            }
        }
        self.timeline_epoch = self.timeline_epoch.wrapping_add(1);
        self.layout.invalidate();
        self.spring.initialized = false;
        self.invalidate_wake();
        cx.notify();
    }

    /// What the menu shows for the source: the resolved source name
    /// ("LastWave (Word-Sync)") when lyrics loaded, else the picked provider.
    pub(crate) fn source_label(&self) -> String {
        if self.timeline.source.trim().is_empty() {
            self.effective_provider_id().title().to_string()
        } else {
            self.timeline.source.clone()
        }
    }

    pub(crate) fn set_romanized(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.show_romanized != on {
            self.toggle_romanized(cx);
        }
    }

    pub(crate) fn set_animation(&mut self, id: &str, cx: &mut Context<Self>) {
        self.app_state.prefs.set_lyrics_animation(id);
        cx.notify();
    }

    pub(crate) fn set_text_scale_index(&mut self, index: usize, cx: &mut Context<Self>) {
        let cur = self.app_state.prefs.lyrics_text_scale();
        let at = LYRICS_TEXT_SCALES
            .iter()
            .enumerate()
            .min_by(|a, b| (a.1 .0 - cur).abs().total_cmp(&(b.1 .0 - cur).abs()))
            .map_or(0, |(i, _)| i);
        self.step_text_scale(index as isize - at as isize, cx);
    }

    pub(crate) fn show_romanized(&self) -> bool {
        self.show_romanized
    }

    /// Next lyrics provider in the picker order (wraps).
    pub(crate) fn cycle_provider(&mut self, cx: &mut Context<Self>) {
        let all = LyricsProviderId::ALL;
        let cur = self.effective_provider_id();
        let idx = all.iter().position(|p| *p == cur).unwrap_or(0);
        self.refetch_with_provider(all[(idx + 1) % all.len()], cx);
    }

    pub(crate) fn step_text_scale(&mut self, delta: isize, cx: &mut Context<Self>) {
        let cur = self.app_state.prefs.lyrics_text_scale();
        let mut best_idx = 1usize;
        let mut best_diff = f64::MAX;
        for (i, (sc, _)) in LYRICS_TEXT_SCALES.iter().enumerate() {
            let diff = (*sc - cur).abs();
            if diff < best_diff {
                best_diff = diff;
                best_idx = i;
            }
        }
        let next_idx =
            (best_idx as isize + delta).clamp(0, (LYRICS_TEXT_SCALES.len() - 1) as isize) as usize;
        self.app_state
            .prefs
            .set_lyrics_text_scale(LYRICS_TEXT_SCALES[next_idx].0);
        cx.notify();
    }

    pub(crate) fn adjust_offset(&mut self, delta_ms: i64, cx: &mut Context<Self>) {
        let Some(ref tid) = self.track_id else {
            return;
        };
        let next = self.app_state.prefs.get_lyrics_offset(tid) + delta_ms;
        self.app_state.prefs.set_lyrics_offset(tid, next);
        self.clock.set_offset(next);
        self.invalidate_wake();
        cx.notify();
    }

    pub(crate) fn reset_offset(&mut self, cx: &mut Context<Self>) {
        let Some(ref tid) = self.track_id else {
            return;
        };
        self.app_state.prefs.reset_lyrics_offset(tid);
        self.clock.set_offset(0);
        self.invalidate_wake();
        cx.notify();
    }

    pub(crate) fn toggle_word_by_word(&mut self, cx: &mut Context<Self>) {
        let next = !self.app_state.prefs.word_by_word();
        self.app_state.prefs.set_word_by_word(next);
        self.rebuild_timeline_preserving_enrichment(cx);
    }

    pub(crate) fn toggle_romanized(&mut self, cx: &mut Context<Self>) {
        self.show_romanized = !self.show_romanized;
        self.app_state
            .prefs
            .set_lyrics_transliteration(self.show_romanized);
        if self.show_romanized {
            self.maybe_fetch_enrichment(cx);
        }
        cx.notify();
    }

    pub(crate) fn set_translation_lang(&mut self, lang: &str, cx: &mut Context<Self>) {
        self.app_state.prefs.set_lyrics_translation_lang(lang);
        self.active_menu = ActiveMenu::None;
        if lang == "off" {
            for line in &mut self.timeline.lines {
                line.translation = None;
            }
            self.last_trans_sig = None;
        } else {
            self.last_trans_sig = None;
            self.maybe_fetch_enrichment(cx);
        }
        self.timeline_epoch = self.timeline_epoch.wrapping_add(1);
        self.layout.invalidate();
        cx.notify();
    }

    fn toggle_select_mode(&mut self, cx: &mut Context<Self>) {
        self.select_mode = !self.select_mode;
        if self.select_mode {
            self.following = false;
        } else {
            self.selected_indices.clear();
        }
        self.active_menu = ActiveMenu::None;
        cx.notify();
    }

    fn toggle_line_selection(&mut self, idx: usize, cx: &mut Context<Self>) {
        if !self.selected_indices.remove(&idx) {
            self.selected_indices.insert(idx);
        }
        cx.notify();
    }

    fn copy_selected_lines(&mut self, cx: &mut Context<Self>) {
        let mut indices: Vec<usize> = self.selected_indices.iter().copied().collect();
        indices.sort_unstable();
        let text: String = indices
            .into_iter()
            .filter_map(|i| self.timeline.lines.get(i).map(|l| l.raw_text.as_str()))
            .filter(|t| !t.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        if text.is_empty() {
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.app_handle
            .show_toast(ToastSeverity::Success, "Copied selected lyrics", None, cx);
        self.select_mode = false;
        self.selected_indices.clear();
        cx.notify();
    }

    fn share_lyrics(&mut self, cx: &mut Context<Self>) {
        // Native adaptation of the reference's 1080x1080 PNG share card: GPUI has no
        // offscreen rasterizer or image encoder here, so copy the formatted lyrics
        // (title - artist, then every lyric line) to the clipboard instead.
        let mut text = String::new();
        if let Some(meta) = self.track_meta.as_ref() {
            let title = meta.title.trim();
            let artist = meta.artist.trim();
            if !title.is_empty() {
                text.push_str(title);
                if !artist.is_empty() {
                    text.push_str(" - ");
                    text.push_str(artist);
                }
            } else if !artist.is_empty() {
                text.push_str(artist);
            }
        }
        for line in &self.timeline.lines {
            let lyric = line.raw_text.trim();
            if lyric.is_empty() {
                continue;
            }
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(lyric);
        }
        if text.trim().is_empty() {
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.app_handle.show_toast(
            ToastSeverity::Success,
            "Lyrics copied to clipboard",
            None,
            cx,
        );
        self.active_menu = ActiveMenu::None;
        cx.notify();
    }

    fn format_offset(ms: i64) -> String {
        if ms == 0 {
            "0.00s".to_string()
        } else {
            let sign = if ms > 0 { "+" } else { "-" };
            format!("{sign}{:.2}s", (ms.abs() as f64) / 1000.0)
        }
    }

    fn toolbar_status_title(&self) -> String {
        if self.lyrics_loading && self.timeline.lines.is_empty() {
            return "Finding lyrics…".to_string();
        }
        if self.timeline.is_instrumental {
            return "Instrumental".to_string();
        }
        if self.timeline.lines.is_empty() {
            return "Lyrics".to_string();
        }
        let wbw = self.app_state.prefs.word_by_word();
        if wbw && self.timeline.is_word_synced {
            "Karaoke · Syllable Synced".to_string()
        } else if self.timeline.is_synced && !self.timeline.untimed {
            if wbw {
                "Karaoke · Synced".to_string()
            } else {
                "Line Synced".to_string()
            }
        } else if !self.timeline.source.trim().is_empty() {
            self.timeline.source.clone()
        } else {
            "Lyrics".to_string()
        }
    }

    pub(crate) fn effective_provider_id(&self) -> LyricsProviderId {
        if !self.timeline.source.is_empty() {
            if let Some(pid) = lyrics_source_to_provider_id(&self.timeline.source) {
                return LyricsProviderId::from_id(Some(pid));
            }
        }
        let provider_id = self.app_state.prefs.lyrics_provider_id();
        LyricsProviderId::from_id(Some(provider_id.as_str()))
    }

    /// Continuous depth falloff: 1.0 on the active line, tapering to
    /// `opacity_near` one line away and `opacity_far` from three lines out.
    fn distance_opacity(&self, idx: usize, active_idx: isize) -> f32 {
        let k = &self.theme.schema.karaoke;
        if self.select_mode {
            return 1.0;
        }
        let blur_attenuation = if k.inactive_blur > 0.0 {
            1.0 - (k.inactive_blur * 0.03).clamp(0.0, 0.35)
        } else {
            1.0
        };
        if self.timeline.untimed {
            return (0.90 * blur_attenuation).clamp(0.0, 1.0);
        }
        if active_idx >= 0 && idx == active_idx as usize {
            return 1.0;
        }
        let base_inactive = k.inactive_opacity.clamp(0.15, 1.0);
        let near = k.opacity_near.clamp(0.0, 1.0);
        let far = k.opacity_far.clamp(0.0, 1.0);
        if !self.following {
            // Browsing away from the current line: keep the text readable.
            return (0.78 * base_inactive * blur_attenuation).clamp(0.0, 1.0);
        }
        if active_idx < 0 {
            return (far * base_inactive * blur_attenuation).clamp(0.0, 1.0);
        }
        let d = (idx as f32 - active_idx as f32).abs();
        let o = if d <= 1.0 {
            1.0 + (near - 1.0) * d
        } else {
            near + (far - near) * ((d - 1.0) / 2.0).min(1.0)
        };
        (o * base_inactive * blur_attenuation).clamp(0.0, 1.0)
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = &self.theme;
        let hover_bg = theme.surface_hover;
        let text_primary = theme.text_primary;
        let has_lyrics = !self.timeline.is_instrumental && !self.timeline.lines.is_empty();
        let synced = has_lyrics && self.timeline.is_synced && !self.timeline.untimed;
        let offset_ms = self.current_offset_ms();
        let offset_step = self.theme.schema.karaoke.sync_offset_step_ms.max(1);
        let wbw = self.app_state.prefs.word_by_word();
        let cur_scale = self.app_state.prefs.lyrics_text_scale();
        let cur_anim = self.app_state.prefs.lyrics_animation();
        let cur_trans = self.app_state.prefs.lyrics_translation_lang();
        let cur_provider = self.effective_provider_id();

        let pill_btn =
            |id: &'static str,
             icon: Option<WaveIcon>,
             label: String,
             tip: &'static str,
             active: bool,
             cx: &mut Context<Self>,
             on_click: Box<dyn Fn(&mut Self, &mut Context<Self>)>| {
                let fg = if active {
                    theme.accent
                } else {
                    theme.text_secondary
                };
                div()
                    .id(id)
                    .px_2()
                    .py_1()
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(if active {
                        with_alpha(theme.accent, 0.45)
                    } else {
                        theme.border
                    })
                    .bg(if active {
                        theme.accent_soft
                    } else {
                        with_alpha(theme.bg_elevated, 0.7)
                    })
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_size(px(11.5))
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(fg)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg).text_color(text_primary))
                    .tooltip(move |w, cx| Tooltip::new(tip).build(w, cx))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            on_click(this, cx);
                        }),
                    )
                    .when_some(icon, |el, icon| {
                        el.child(icon_box(theme.icon(icon), IconSize::Xs, fg))
                    })
                    .child(label)
            };

        let mut bar = div()
            .w_full()
            .px_4()
            .pt_3()
            .pb_2()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .truncate()
                            .child(self.toolbar_status_title()),
                    )
                    .when(!self.timeline.source.is_empty(), |el| {
                        el.child(
                            div()
                                .px_1p5()
                                .py_0p5()
                                .rounded(px(6.0))
                                .bg(with_alpha(theme.surface_overlay, 0.8))
                                .text_size(px(10.5))
                                .text_color(theme.text_tertiary)
                                .truncate()
                                .child(self.timeline.source.clone()),
                        )
                    }),
            );

        let mut controls = div().flex().items_center().gap_1p5().flex_wrap();

        // Provider dropdown
        controls = controls.child(
            div()
                .relative()
                .child(pill_btn(
                    "karaoke-provider-btn",
                    None,
                    format!("Source: {}", cur_provider.title()),
                    "Switch lyrics provider",
                    self.active_menu == ActiveMenu::Provider,
                    cx,
                    Box::new(|this, cx| {
                        this.active_menu = if this.active_menu == ActiveMenu::Provider {
                            ActiveMenu::None
                        } else {
                            ActiveMenu::Provider
                        };
                        cx.notify();
                    }),
                ))
                .when(self.active_menu == ActiveMenu::Provider, |el| {
                    el.child(
                        deferred(self.render_provider_menu(cur_provider, cx)).with_priority(10),
                    )
                }),
        );

        if synced {
            controls = controls.child(
                div()
                    .flex()
                    .items_center()
                    .gap_0p5()
                    .px_1()
                    .py_0p5()
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(theme.border)
                    .bg(with_alpha(theme.bg_elevated, 0.7))
                    .child(
                        div()
                            .id("karaoke-offset-minus")
                            .w(px(22.0))
                            .h(px(22.0))
                            .rounded(px(6.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_size(px(11.5))
                            .text_color(theme.text_secondary)
                            .hover(move |s| s.bg(hover_bg).text_color(text_primary))
                            .tooltip(|w, cx| Tooltip::new("Shift lyrics earlier").build(w, cx))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.adjust_offset(-offset_step, cx);
                                }),
                            )
                            .child("−"),
                    )
                    .child(
                        div()
                            .px_1()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if offset_ms != 0 {
                                theme.accent
                            } else {
                                theme.text_primary
                            })
                            .child(Self::format_offset(offset_ms)),
                    )
                    .child(
                        div()
                            .id("karaoke-offset-plus")
                            .w(px(22.0))
                            .h(px(22.0))
                            .rounded(px(6.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_size(px(11.5))
                            .text_color(theme.text_secondary)
                            .hover(move |s| s.bg(hover_bg).text_color(text_primary))
                            .tooltip(|w, cx| Tooltip::new("Shift lyrics later").build(w, cx))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.adjust_offset(offset_step, cx);
                                }),
                            )
                            .child("+"),
                    )
                    .when(offset_ms != 0, |el| {
                        el.child(
                            div()
                                .id("karaoke-offset-reset")
                                .w(px(22.0))
                                .h(px(22.0))
                                .rounded(px(6.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .text_size(px(11.5))
                                .text_color(theme.text_secondary)
                                .hover(move |s| s.bg(hover_bg).text_color(text_primary))
                                .tooltip(|w, cx| Tooltip::new("Reset offset to 0.0s").build(w, cx))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.reset_offset(cx);
                                    }),
                                )
                                .child(icon_box(
                                    theme.icon(WaveIcon::Reset),
                                    IconSize::Xs,
                                    theme.text_secondary,
                                )),
                        )
                    }),
            );
        }

        if has_lyrics {
            controls = controls
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_0p5()
                        .px_1()
                        .py_0p5()
                        .rounded(px(8.0))
                        .border_1()
                        .border_color(theme.border)
                        .bg(with_alpha(theme.bg_elevated, 0.7))
                        .child(
                            div()
                                .id("karaoke-scale-down")
                                .px_1p5()
                                .py_0p5()
                                .rounded(px(5.0))
                                .cursor_pointer()
                                .text_size(px(11.5))
                                .text_color(theme.text_secondary)
                                .hover(move |s| s.bg(hover_bg).text_color(text_primary))
                                .tooltip(|w, cx| Tooltip::new("Smaller lyrics").build(w, cx))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.step_text_scale(-1, cx);
                                    }),
                                )
                                .child("A−"),
                        )
                        .child(
                            div()
                                .px_1()
                                .text_size(px(10.5))
                                .text_color(theme.text_tertiary)
                                .child(format!("{:.0}%", cur_scale * 100.0)),
                        )
                        .child(
                            div()
                                .id("karaoke-scale-up")
                                .px_1p5()
                                .py_0p5()
                                .rounded(px(5.0))
                                .cursor_pointer()
                                .text_size(px(11.5))
                                .text_color(theme.text_secondary)
                                .hover(move |s| s.bg(hover_bg).text_color(text_primary))
                                .tooltip(|w, cx| Tooltip::new("Larger lyrics").build(w, cx))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.step_text_scale(1, cx);
                                    }),
                                )
                                .child("A+"),
                        ),
                )
                .child(pill_btn(
                    "karaoke-wbw-btn",
                    None,
                    "Word".to_string(),
                    "Toggle word-by-word karaoke sweep",
                    wbw,
                    cx,
                    Box::new(|this, cx| this.toggle_word_by_word(cx)),
                ))
                .child(
                    div()
                        .relative()
                        .child(pill_btn(
                            "karaoke-anim-btn",
                            None,
                            LYRICS_ANIMATION_OPTIONS
                                .iter()
                                .find(|(id, _)| *id == cur_anim)
                                .map(|(_, lbl)| (*lbl).to_string())
                                .unwrap_or_else(|| "Style".to_string()),
                            "Lyrics animation style",
                            self.active_menu == ActiveMenu::Animation,
                            cx,
                            Box::new(|this, cx| {
                                this.active_menu = if this.active_menu == ActiveMenu::Animation {
                                    ActiveMenu::None
                                } else {
                                    ActiveMenu::Animation
                                };
                                cx.notify();
                            }),
                        ))
                        .when(self.active_menu == ActiveMenu::Animation, |el| {
                            el.child(
                                deferred(self.render_animation_menu(&cur_anim, cx))
                                    .with_priority(10),
                            )
                        }),
                )
                .child(pill_btn(
                    "karaoke-rom-btn",
                    None,
                    if self.roman_loading {
                        "Rom…".to_string()
                    } else {
                        "Rom".to_string()
                    },
                    "Toggle phonetic romanization",
                    self.show_romanized,
                    cx,
                    Box::new(|this, cx| this.toggle_romanized(cx)),
                ))
                .child(
                    div()
                        .relative()
                        .child(pill_btn(
                            "karaoke-trans-btn",
                            None,
                            if self.translation_loading {
                                "Tr…".to_string()
                            } else if cur_trans == "off" {
                                "Translate".to_string()
                            } else {
                                format!("Tr: {}", cur_trans.to_uppercase())
                            },
                            "Translate lyrics",
                            cur_trans != "off",
                            cx,
                            Box::new(|this, cx| {
                                this.active_menu = if this.active_menu == ActiveMenu::Translation {
                                    ActiveMenu::None
                                } else {
                                    ActiveMenu::Translation
                                };
                                cx.notify();
                            }),
                        ))
                        .when(self.active_menu == ActiveMenu::Translation, |el| {
                            el.child(
                                deferred(self.render_translation_menu(&cur_trans, cx))
                                    .with_priority(10),
                            )
                        }),
                )
                .child(pill_btn(
                    "karaoke-share-btn",
                    Some(WaveIcon::Share),
                    "Share".to_string(),
                    "Copy lyrics to clipboard",
                    false,
                    cx,
                    Box::new(|this, cx| this.share_lyrics(cx)),
                ))
                .child(pill_btn(
                    "karaoke-select-btn",
                    None,
                    if self.select_mode {
                        "Done".to_string()
                    } else {
                        "Select".to_string()
                    },
                    "Select lyric lines to copy",
                    self.select_mode,
                    cx,
                    Box::new(|this, cx| this.toggle_select_mode(cx)),
                ));
        }

        if synced {
            controls = controls.child(pill_btn(
                "karaoke-follow-btn",
                None,
                if self.following {
                    "Pinned".to_string()
                } else {
                    "Follow".to_string()
                },
                if self.following {
                    "Pause auto-scroll"
                } else {
                    "Resume auto-scroll"
                },
                self.following,
                cx,
                Box::new(|this, cx| {
                    if this.following {
                        this.following = false;
                        cx.notify();
                    } else {
                        this.resume_following(cx);
                    }
                }),
            ));
        }

        bar = bar.child(controls);
        bar.into_any_element()
    }

    fn render_provider_menu(
        &self,
        current: LyricsProviderId,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = &self.theme;
        let hover_bg = theme.surface_hover;
        div()
            .id("karaoke-provider-menu")
            .occlude()
            .absolute()
            .top(px(32.0))
            .right_0()
            .w(px(220.0))
            .max_h(px(320.0))
            .min_h_0().scroll_y("scroll:views/karaoke.rs:2465")
            .p_1p5()
            .rounded(px(10.0))
            .bg(theme.bg_elevated)
            .border_1()
            .border_color(theme.border)
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_0p5()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .children(LyricsProviderId::ALL.iter().enumerate().map(|(i, &pid)| {
                let checked = pid == current;
                div()
                    .id(("karaoke-prov-item", i))
                    .px_2p5()
                    .py_1p5()
                    .rounded(px(7.0))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_size(px(11.5))
                    .bg(if checked {
                        theme.accent_soft
                    } else {
                        Rgba::default()
                    })
                    .text_color(if checked {
                        theme.accent
                    } else {
                        theme.text_primary
                    })
                    .hover(move |s| s.bg(hover_bg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.refetch_with_provider(pid, cx);
                        }),
                    )
                    .child(div().w(px(14.0)).when(checked, |el| {
                        el.child(icon_box(
                            theme.icon(WaveIcon::Check),
                            IconSize::Xs,
                            theme.accent,
                        ))
                    }))
                    .child(div().flex_1().truncate().child(pid.title()))
            }))
            .into_any_element()
    }

    fn render_animation_menu(&self, current: &str, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = &self.theme;
        let hover_bg = theme.surface_hover;
        div()
            .id("karaoke-anim-menu")
            .occlude()
            .absolute()
            .top(px(32.0))
            .right_0()
            .w(px(196.0))
            .max_h(px(300.0))
            .min_h_0().scroll_y("scroll:views/karaoke.rs:2529")
            .p_1p5()
            .rounded(px(10.0))
            .bg(theme.bg_elevated)
            .border_1()
            .border_color(theme.border)
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_0p5()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .children(
                LYRICS_ANIMATION_OPTIONS
                    .iter()
                    .enumerate()
                    .map(|(i, &(id, label))| {
                        let checked = id == current;
                        div()
                            .id(("karaoke-anim-item", i))
                            .px_2p5()
                            .py_1p5()
                            .rounded(px(7.0))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_size(px(11.5))
                            .bg(if checked {
                                theme.accent_soft
                            } else {
                                Rgba::default()
                            })
                            .text_color(if checked {
                                theme.accent
                            } else {
                                theme.text_primary
                            })
                            .hover(move |s| s.bg(hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.app_state.prefs.set_lyrics_animation(id);
                                    this.active_menu = ActiveMenu::None;
                                    cx.notify();
                                }),
                            )
                            .child(div().w(px(14.0)).when(checked, |el| {
                                el.child(icon_box(
                                    theme.icon(WaveIcon::Check),
                                    IconSize::Xs,
                                    theme.accent,
                                ))
                            }))
                            .child(div().flex_1().truncate().child(label))
                    }),
            )
            .into_any_element()
    }

    fn render_translation_menu(&self, current: &str, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = &self.theme;
        let hover_bg = theme.surface_hover;
        div()
            .id("karaoke-trans-menu")
            .occlude()
            .absolute()
            .top(px(32.0))
            .right_0()
            .w(px(184.0))
            .max_h(px(300.0))
            .min_h_0().scroll_y("scroll:views/karaoke.rs:2600")
            .p_1p5()
            .rounded(px(10.0))
            .bg(theme.bg_elevated)
            .border_1()
            .border_color(theme.border)
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_0p5()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .children(
                LYRICS_TRANSLATION_OPTIONS
                    .iter()
                    .enumerate()
                    .map(|(i, &(id, label))| {
                        let checked = id == current;
                        div()
                            .id(("karaoke-trans-item", i))
                            .px_2p5()
                            .py_1p5()
                            .rounded(px(7.0))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_size(px(11.5))
                            .bg(if checked {
                                theme.accent_soft
                            } else {
                                Rgba::default()
                            })
                            .text_color(if checked {
                                theme.accent
                            } else {
                                theme.text_primary
                            })
                            .hover(move |s| s.bg(hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.set_translation_lang(id, cx);
                                }),
                            )
                            .child(div().w(px(14.0)).when(checked, |el| {
                                el.child(icon_box(
                                    theme.icon(WaveIcon::Check),
                                    IconSize::Xs,
                                    theme.accent,
                                ))
                            }))
                            .child(div().flex_1().truncate().child(label))
                    }),
            )
            .into_any_element()
    }

    fn render_select_banner(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = &self.theme;
        let count = self.selected_indices.len();
        let label = match count {
            0 => "Click lyric lines to select them".to_string(),
            1 => "1 line selected".to_string(),
            n => format!("{n} lines selected"),
        };
        div()
            .mx_4()
            .mb_2()
            .px_3()
            .py_1p5()
            .rounded(px(10.0))
            .border_1()
            .border_color(with_alpha(theme.accent, 0.45))
            .bg(theme.accent_soft)
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .text_size(px(11.5))
                    .text_color(theme.text_primary)
                    .child(label),
            )
            .when(count > 0, |el| {
                el.child(
                    div()
                        .id("karaoke-copy-selected")
                        .px_2p5()
                        .py_1()
                        .rounded(px(7.0))
                        .bg(theme.accent)
                        .text_color(theme.on_accent)
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.copy_selected_lines(cx);
                            }),
                        )
                        .child("Copy"),
                )
            })
            .child(
                div()
                    .id("karaoke-cancel-select")
                    .px_2p5()
                    .py_1()
                    .rounded(px(7.0))
                    .bg(theme.surface_overlay)
                    .text_color(theme.text_secondary)
                    .text_size(px(11.5))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.toggle_select_mode(cx);
                        }),
                    )
                    .child("Cancel"),
            )
            .into_any_element()
    }

    fn render_empty_state(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = &self.theme;
        let has_track = self.track_id.is_some();
        let (title, subtitle) = if !has_track {
            ("Nothing playing", "Play a track to view synced lyrics.")
        } else if self.lyrics_loading {
            (
                "Finding lyrics…",
                "Checking word-synced & line-synced providers.",
            )
        } else if self.timeline.is_instrumental {
            ("Instrumental", "No lyrics for this track.")
        } else {
            ("No lyrics found", "Pick another source or try refreshing.")
        };

        div()
            .flex_1()
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .p_8()
            .child(
                div()
                    .text_size(px(22.0))
                    .text_color(theme.accent)
                    .child(icon_box(
                        theme.icon(if self.timeline.is_instrumental {
                            WaveIcon::Music
                        } else {
                            WaveIcon::Lyrics
                        }),
                        IconSize::Xl,
                        theme.accent,
                    )),
            )
            .child(
                div()
                    .text_size(px(15.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_primary)
                    .child(title),
            )
            .child(
                div()
                    .text_size(px(13.0))
                    .text_color(theme.text_secondary)
                    .child(subtitle),
            )
            .when(
                has_track && !self.lyrics_loading && !self.timeline.is_instrumental,
                |el| {
                    el.child(
                        div()
                            .id("karaoke-retry-btn")
                            .mt_2()
                            .px_3()
                            .py_1p5()
                            .rounded(px(8.0))
                            .bg(theme.surface_overlay)
                            .border_1()
                            .border_color(theme.border)
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_primary)
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.refetch_with_provider(LyricsProviderId::Auto, cx);
                                }),
                            )
                            .child("Try Auto source"),
                    )
                },
            )
            .into_any_element()
    }
}
/// Everything the canvas needs to paint one lyric line, captured by value so
/// the paint closure is `'static` and never borrows the view.
struct LinePaint {
    line: Arc<CachedLine>,
    align: TextAlign,
    active: bool,
    word_karaoke: bool,
    pos_ms: i64,
    base_color: Hsla,
    sung_color: Hsla,
    feather: f32,
    ease_power: f32,
    float_px: f32,
    line_height: f32,
    subline_gap: f32,
    break_collapse: Option<f32>,
    pulse_phase: f32,
    dot_color: Hsla,
}

/// Paints an already-shaped line glyph by glyph so the colour can vary per
/// frame without re-shaping (the shaped layout stays immutable).
fn paint_shaped_colored(
    shaped: &ShapedLine,
    origin: Point<Pixels>,
    line_height: Pixels,
    color: Hsla,
    window: &mut Window,
) {
    let padding_top = (line_height - shaped.ascent - shaped.descent) / 2.0;
    let baseline = point(px(0.0), padding_top + shaped.ascent);
    for run in shaped.runs.iter() {
        for glyph in run.glyphs.iter() {
            let glyph_origin = origin + glyph.position + baseline;
            if glyph.is_emoji {
                let _ = window.paint_emoji(glyph_origin, run.font_id, glyph.id, shaped.font_size);
            } else {
                let _ = window.paint_glyph(
                    glyph_origin,
                    run.font_id,
                    glyph.id,
                    shaped.font_size,
                    color,
                );
            }
        }
    }
}

fn paint_masked(
    mask: Bounds<Pixels>,
    shaped: &ShapedLine,
    origin: Point<Pixels>,
    line_height: Pixels,
    color: Hsla,
    window: &mut Window,
) {
    if mask.size.width <= px(0.0) {
        return;
    }
    window.with_content_mask(Some(ContentMask { bounds: mask }), |window| {
        paint_shaped_colored(shaped, origin, line_height, color, window);
    });
}

fn paint_subline(
    wrapped: &WrappedLine,
    origin: Point<Pixels>,
    line_height: Pixels,
    align: TextAlign,
    width: f32,
    window: &mut Window,
    cx: &mut App,
) {
    let bounds = Bounds::new(origin, size(px(width), line_height));
    let _ = wrapped.paint(origin, line_height, align, Some(bounds), window, cx);
}

fn paint_break_dots(
    bounds: Bounds<Pixels>,
    spec: &LinePaint,
    collapse: f32,
    y: f32,
    window: &mut Window,
) {
    let radius = (spec.line_height * 0.10).clamp(2.0, 6.0);
    let gap = radius * 3.2;
    let total = gap * 2.0;
    let start_x = match spec.align {
        TextAlign::Center => (f32::from(bounds.size.width) - total) * 0.5,
        TextAlign::Right => f32::from(bounds.size.width) - total - 6.0,
        _ => 6.0,
    };
    let center_y = y + radius + 4.0;
    for i in 0..3 {
        let phase = spec.pulse_phase - i as f32 * 0.8;
        let breath = 0.5 + 0.5 * phase.sin();
        let dot_radius = radius * (0.55 + 0.45 * breath) * (0.35 + 0.65 * collapse);
        let alpha = ((0.25 + 0.75 * breath) * collapse).clamp(0.0, 1.0);
        let dot = Bounds::new(
            point(
                bounds.left() + px(start_x + gap * i as f32 + radius - dot_radius),
                bounds.top() + px(center_y - dot_radius),
            ),
            size(px(dot_radius * 2.0), px(dot_radius * 2.0)),
        );
        window.paint_quad(quad(
            dot,
            px(dot_radius),
            spec.dot_color.opacity(alpha),
            Edges::<Pixels>::default(),
            transparent_black(),
            Default::default(),
        ));
    }
}

fn paint_cached_line(bounds: Bounds<Pixels>, spec: &LinePaint, window: &mut Window, cx: &mut App) {
    let avail = f32::from(bounds.size.width);
    let mut y = spec.line.top_extra;

    if let Some(collapse) = spec.break_collapse {
        paint_break_dots(bounds, spec, collapse, y, window);
    }
    y += spec.line.indicator_h;

    for row in spec.line.rows.iter() {
        let x0 = match spec.align {
            TextAlign::Center => ((avail - row.width) * 0.5).max(0.0),
            TextAlign::Right => (avail - row.width).max(0.0),
            _ => 0.0,
        };
        let mut x = x0;

        // O(log n) within the row: which span is being sung right now.
        // RTL rows are stored in visual (right-to-left) order, so their
        // start times descend; search from the other side.
        let active_span = if spec.active && spec.word_karaoke {
            if spec.line.rtl {
                let count = row.spans.partition_point(|s| s.start_ms > spec.pos_ms);
                if count < row.spans.len() {
                    Some(count)
                } else {
                    None
                }
            } else {
                let upper = row.spans.partition_point(|s| s.start_ms <= spec.pos_ms);
                upper.checked_sub(1)
            }
        } else {
            None
        };

        for (span_idx, span) in row.spans.iter().enumerate() {
            let origin = point(bounds.left() + px(x), bounds.top() + px(y));
            let raw = if spec.active && spec.word_karaoke {
                word_progress(span.start_ms, span.end_ms, spec.pos_ms)
            } else if spec.active {
                1.0
            } else {
                0.0
            };
            let eased = ease_out(raw, spec.ease_power);
            let float = if active_span == Some(span_idx) && raw > 0.0 && raw < 1.0 {
                -spec.float_px * (PI * raw).sin()
            } else {
                0.0
            };
            let glyph_origin = point(origin.x, origin.y + px(float));

            paint_shaped_colored(
                &span.shaped,
                glyph_origin,
                px(spec.line_height),
                spec.base_color,
                window,
            );

            if spec.active && eased > 0.0 {
                let sweep = span.width * eased;
                let feather = spec.feather.clamp(0.0, span.width.max(0.0));
                let solid = (sweep - feather).max(0.0);
                if solid > 0.0 {
                    let mask = Bounds::new(glyph_origin, size(px(solid), px(spec.line_height)));
                    paint_masked(
                        mask,
                        &span.shaped,
                        glyph_origin,
                        px(spec.line_height),
                        spec.sung_color,
                        window,
                    );
                }
                if sweep > solid {
                    // Soft gradient edge: disjoint slices, each painted at a
                    // lower alpha, so the highlight glides across letters
                    // instead of a razor cut.
                    let slice = (sweep - solid) / SWEEP_FEATHER_STEPS as f32;
                    for step in 0..SWEEP_FEATHER_STEPS {
                        let alpha =
                            1.0 - (step as f32 + 0.5) / SWEEP_FEATHER_STEPS as f32;
                        if alpha <= 0.0 {
                            continue;
                        }
                        let slice_x = solid + slice * step as f32;
                        let mask = Bounds::new(
                            point(glyph_origin.x + px(slice_x), glyph_origin.y),
                            size(px(slice), px(spec.line_height)),
                        );
                        let mut color = spec.sung_color;
                        color.a = (color.a * alpha).clamp(0.0, 1.0);
                        paint_masked(
                            mask,
                            &span.shaped,
                            glyph_origin,
                            px(spec.line_height),
                            color,
                            window,
                        );
                    }
                }
            }
            x += span.width + span.gap_after;
        }
        y += spec.line_height;
    }

    if !spec.line.roman.is_empty() {
        y += spec.subline_gap;
        for wrapped in spec.line.roman.iter() {
            let origin = point(bounds.left(), bounds.top() + px(y));
            paint_subline(
                wrapped,
                origin,
                px(spec.line.roman_line_height),
                spec.align,
                avail,
                window,
                cx,
            );
            y += spec.line.roman_line_height;
        }
    }
    if !spec.line.translation.is_empty() {
        y += spec.subline_gap;
        for wrapped in spec.line.translation.iter() {
            let origin = point(bounds.left(), bounds.top() + px(y));
            paint_subline(
                wrapped,
                origin,
                px(spec.line.translation_line_height),
                spec.align,
                avail,
                window,
                cx,
            );
            y += spec.line.translation_line_height;
        }
    }
}

impl Render for KaraokeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_external_transport();

        // Rebuild the timeline if word-by-word was toggled from Settings.
        let cur_wbw = self.app_state.prefs.word_by_word();
        if cur_wbw != self.last_word_by_word && self.raw_result.is_some() {
            self.rebuild_timeline_preserving_enrichment(cx);
        }

        self.prepare_frame(window, cx);

        let theme = &self.theme;
        let k = &theme.schema.karaoke;
        let word_karaoke = self.is_word_karaoke_active();
        let pos_ms = self.effective_pos_ms();
        let active_idx = self.timeline.active_line_index(pos_ms, -1);
        let active_break = self.timeline.active_break(active_idx, pos_ms);

        let mut root = div()
            .id("karaoke-root")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.active_menu != ActiveMenu::None {
                        this.active_menu = ActiveMenu::None;
                        cx.notify();
                    }
                }),
            )
            .when(self.show_toolbar, |el| el.child(self.render_toolbar(cx)));

        if self.select_mode {
            root = root.child(self.render_select_banner(cx));
        }

        if self.timeline.is_instrumental || self.timeline.lines.is_empty() {
            return root.child(self.render_empty_state(cx)).into_any_element();
        }

        let viewport_h = self.viewport_height();
        let scroll_y = self.scroll_offset();

        let mut scroll_container = div()
            .id("karaoke-scroll")
            .track_scroll(&self.scroll_handle)
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .px(px(k.inset_px.max(0.0)))
            .flex()
            .flex_col()
            .on_scroll_wheel(cx.listener(|this, _ev, _w, cx| {
                // Any manual scroll (wheel or trackpad) hands control to the
                // user immediately: the spring stops driving the offset and
                // mirrors the real scroll position instead. Every event pushes
                // the deadline out, so a long continuous scroll never has the
                // follow spring yank the lyrics back mid-gesture.
                if !this.timeline.is_synced || this.timeline.untimed {
                    return;
                }
                let yield_ms = this.theme.schema.karaoke.manual_scroll_yield_ms.max(100);
                this.following = false;
                this.scroll_yield_until = Some(Instant::now() + Duration::from_millis(yield_ms));
                this.sync_spring_from_scroll();
                // One-shot expiry: re-follow even if playback is paused and no
                // boundary timer would ever fire again.
                this.invalidate_wake();
                let generation = this.wake_generation;
                cx.spawn(async move |this, cx| {
                    tokio::time::sleep(Duration::from_millis(yield_ms + 20)).await;
                    let _ = this.update(cx, |view, cx| {
                        if view.wake_generation == generation && !view.following {
                            cx.notify();
                        }
                    });
                })
                .detach();
                cx.notify();
            }));

        if !self.layout.lines.is_empty() && viewport_h > 0.0 {
            let focal = k.focal_ratio.clamp(0.0, 1.0);
            // Prefix space excludes the focal spacer at the top of the content.
            let range = self
                .layout
                .visible_range((scroll_y - viewport_h * focal).max(0.0), viewport_h);
            let top_spacer = viewport_h * focal + self.layout.line_top(range.start);
            let bottom_spacer = (self.layout.total_height() - self.layout.line_top(range.end))
                + viewport_h * (1.0 - focal);

            scroll_container = scroll_container
                .child(div().w_full().flex_shrink_0().h(px(top_spacer.max(0.0))));

            let breath_ms = k.instrumental_breath_ms.max(1) as f32;
            let pulse_phase = (pos_ms.max(0) as f32 / breath_ms) * 2.0 * PI;

            for idx in range {
                let Some(line) = self.timeline.lines.get(idx) else {
                    continue;
                };
                let is_active =
                    !self.timeline.untimed && active_idx >= 0 && idx == active_idx as usize;
                let cached = if is_active {
                    self.layout.active_lines.get(idx)
                } else {
                    self.layout.lines.get(idx)
                };
                let Some(cached) = cached.cloned() else {
                    continue;
                };

                // The row always occupies the reserved prefix height so the
                // scroll mapping stays exact even when a variant shapes
                // slightly shorter.
                let reserved_height = self.layout.line_height(idx);
                let center_y =
                    viewport_h * focal + self.layout.line_top(idx) + reserved_height * 0.5 - scroll_y;
                // The active line stays readable even in a very short viewport.
                let half_h = if is_active { 0.0 } else { reserved_height * 0.5 };
                let edge = edge_fade(center_y, half_h, viewport_h, k.edge_fade_px);
                let depth = self.distance_opacity(idx, active_idx);
                let opacity = (depth * edge).clamp(0.0, 1.0);

                let break_collapse = active_break.and_then(|(brk_idx, _)| {
                    if brk_idx != idx {
                        return None;
                    }
                    let brk = self.timeline.lines.get(idx)?.instrumental_break?;
                    Some(
                        ((brk.end_ms - pos_ms) as f32 / BREAK_COLLAPSE_MS).clamp(0.0, 1.0),
                    )
                });

                let row_height = cached.row_line_height;
                let cached_height = reserved_height;
                let align = cached.align;
                let paint = LinePaint {
                    line: cached,
                    align,
                    active: is_active,
                    word_karaoke,
                    pos_ms,
                    base_color: if is_active {
                        Hsla::from(with_alpha(
                            theme.karaoke_active_line,
                            k.unsung_opacity.clamp(0.0, 1.0),
                        ))
                    } else {
                        Hsla::from(theme.text_secondary)
                    },
                    sung_color: Hsla::from(theme.karaoke_active_word),
                    feather: k.sweep_feather_px.max(0.0),
                    ease_power: k.sweep_ease_power,
                    float_px: k.active_word_float_px,
                    line_height: row_height,
                    subline_gap: k.subline_gap.max(0.0),
                    break_collapse,
                    pulse_phase,
                    dot_color: Hsla::from(theme.accent),
                };

                let line_start = line.start_ms;
                let can_tap =
                    self.select_mode || (self.timeline.is_synced && !self.timeline.untimed);
                let selected = self.selected_indices.contains(&idx);
                let mut row = div()
                    .id(("karaoke-line", idx))
                    .relative()
                    .w_full()
                    .h(px(cached_height))
                    .flex_shrink_0()
                    .opacity(opacity)
                    .rounded(px(12.0));

                if selected {
                    row = row.bg(with_alpha(theme.accent, 0.18));
                } else if is_active && k.highlight_mode == KaraokeHighlightMode::Glow {
                    row = row.bg(with_alpha(
                        theme.karaoke_active_word,
                        k.glow_alpha.clamp(0.0, 1.0),
                    ));
                }

                if can_tap {
                    let hover_bg = theme.surface_hover;
                    row = row
                        .cursor_pointer()
                        .when(!is_active, move |el| el.hover(move |s| s.bg(hover_bg)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if this.select_mode {
                                    this.toggle_line_selection(idx, cx);
                                } else {
                                    this.seek_to_line(line_start, cx);
                                }
                            }),
                        );
                }

                row = row.child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, window, cx| {
                            paint_cached_line(bounds, &paint, window, cx)
                        },
                    )
                    .size_full(),
                );
                scroll_container = scroll_container.child(row);
            }

            scroll_container = scroll_container.child(
                div()
                    .w_full()
                    .flex_shrink_0()
                    .h(px(bottom_spacer.max(0.0))),
            );
        }

        let mut stage = div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .child(scroll_container);

        if !self.following && self.timeline.is_synced && !self.timeline.untimed {
            let hover_bg = theme.surface_hover;
            stage = stage.child(
                div()
                    .id("karaoke-return-pill")
                    .occlude()
                    .absolute()
                    .right_4()
                    .bottom_4()
                    .px_3p5()
                    .py_2()
                    .rounded_full()
                    .bg(theme.bg_elevated)
                    .border_1()
                    .border_color(theme.border)
                    .shadow_md()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .cursor_pointer()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_primary)
                    .hover(move |s| s.bg(hover_bg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.resume_following(cx);
                        }),
                    )
                    .child(icon_box(
                        theme.icon(WaveIcon::Down),
                        IconSize::Xs,
                        theme.accent,
                    ))
                    .child("Sync"),
            );
        }

        root.child(stage).into_any_element()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use lastwave_core::models::lyrics_models::{LyricLine, LyricSyllable, LyricsResult};

    fn make_line(text: &str, time_ms: i64, duration_ms: i64) -> LyricLine {
        LyricLine {
            time_ms,
            duration_ms,
            text: text.to_string(),
            syllables: Vec::new(),
            transliteration: String::new(),
            agent: None,
        }
    }

    #[test]
    fn timeline_parses_stanzas_and_instrumental_breaks() {
        // Intro gap = 3000ms (>= 2500ms -> intro break)
        // Line 0 -> Line 1 gap = 500ms (no stanza/break)
        // Line 1 -> Line 2 gap = 3500ms (>= 2500ms stanza, >= 3000ms instrumental break)
        let res = LyricsResult {
            lines: vec![
                make_line("First line", 3000, 1500),
                make_line("Second line", 5000, 1000),
                make_line("", 0, 0),
                make_line("Third line", 9500, 2000),
            ],
            is_synced: true,
            is_word_synced: false,
            plain_lyrics: String::new(),
            is_instrumental: false,
            source: "Test".to_string(),
        };

        let tl = LyricsTimeline::from_result("t1", "Artist", &res, true);
        assert_eq!(tl.lines.len(), 3);
        assert!(!tl.untimed);
        assert!(!tl.lines[0].stanza_start);
        assert!(tl.lines[0].instrumental_break.is_some());
        assert!(!tl.lines[1].stanza_start);
        assert!(tl.lines[1].instrumental_break.is_none());
        assert!(tl.lines[2].stanza_start);
        assert!(tl.lines[2].instrumental_break.is_some());
        assert!(!tl.lines[0].word_groups.is_empty());
    }

    #[test]
    fn active_line_index_handles_before_cue_o1_hint_binary_search_and_untimed() {
        let res = LyricsResult {
            lines: vec![
                make_line("Line A", 1000, 1000),
                make_line("Line B", 2500, 1000),
                make_line("Line C", 4000, 1000),
                make_line("Line D", 6000, 1000),
            ],
            is_synced: true,
            is_word_synced: false,
            plain_lyrics: String::new(),
            is_instrumental: false,
            source: "Test".to_string(),
        };
        let tl = LyricsTimeline::from_result("t1", "Artist", &res, false);

        assert_eq!(tl.active_line_index(500, -1), -1);
        assert_eq!(tl.active_line_index(1000, -1), 0);
        // O(1) fast-path stays at hint or advances +1
        assert_eq!(tl.active_line_index(1800, 0), 0);
        assert_eq!(tl.active_line_index(2600, 0), 1);
        // Binary search fallback on jump forward / backward
        assert_eq!(tl.active_line_index(6500, 0), 3);
        assert_eq!(tl.active_line_index(1500, 3), 0);

        let untimed_res = LyricsResult {
            lines: vec![make_line("Line 1", 0, 0), make_line("Line 2", 0, 0)],
            is_synced: true,
            is_word_synced: false,
            plain_lyrics: String::new(),
            is_instrumental: false,
            source: "Test".to_string(),
        };
        let untimed_tl = LyricsTimeline::from_result("t2", "Artist", &untimed_res, false);
        assert!(untimed_tl.untimed);
        assert_eq!(untimed_tl.active_line_index(5000, -1), -1);
    }

    #[test]
    fn word_progress_clamps_and_interpolates() {
        assert_eq!(word_progress(1000, 2000, 500), 0.0);
        assert_eq!(word_progress(1000, 2000, 1000), 0.0);
        assert!((word_progress(1000, 2000, 1500) - 0.5).abs() < 1e-6);
        assert_eq!(word_progress(1000, 2000, 2500), 1.0);
        assert_eq!(word_progress(1000, 1000, 1001), 1.0);
    }

    #[test]
    fn group_syllables_keeps_punctuation_and_merges_words() {
        let syls = vec![
            KaraokeSyllable {
                text: "Hel".to_string(),
                display: SharedString::from("Hel"),
                start_ms: 1000,
                end_ms: 1300,
                is_background: false,
            },
            KaraokeSyllable {
                text: "lo".to_string(),
                display: SharedString::from("lo"),
                start_ms: 1300,
                end_ms: 1600,
                is_background: false,
            },
            KaraokeSyllable {
                text: "world".to_string(),
                display: SharedString::from("world"),
                start_ms: 1600,
                end_ms: 2100,
                is_background: false,
            },
        ];
        let groups = group_syllables_into_words(&syls, "Hello, world!");
        assert_eq!(groups.len(), 2);
        assert!(groups[0].has_trailing_space);
        assert!(!groups[1].has_trailing_space);
        let first_word: String = groups[0]
            .syllables
            .iter()
            .map(|s| s.text.as_str())
            .collect();
        let second_word: String = groups[1]
            .syllables
            .iter()
            .map(|s| s.text.as_str())
            .collect();
        assert_eq!(first_word, "Hello,");
        assert_eq!(second_word, "world!");
        assert!(is_rtl_or_joined("مرحبا"));
        assert!(is_rtl_or_joined("नमस्ते"));
        assert!(!is_rtl_or_joined("Hello world"));
    }

    #[test]
    fn duet_vocal_roles_and_background_lines_detected() {
        let mut l1 = make_line("First verse", 1000, 1000);
        l1.agent = Some("v1".to_string());
        let mut l2 = make_line("Second verse", 2500, 1000);
        l2.agent = Some("v2".to_string());
        let l3 = make_line("Both: Together now", 4000, 1000);
        let l4 = make_line("(ooh yeah)", 5200, 800);
        let mut l5 = make_line("Alice: Solo part", 6200, 1000);
        l5.syllables = vec![LyricSyllable {
            time_ms: 6200,
            duration_ms: 1000,
            text: "Alice: Solo part".to_string(),
            is_background: true,
        }];

        let res = LyricsResult {
            lines: vec![l1, l2, l3, l4, l5],
            is_synced: true,
            is_word_synced: true,
            plain_lyrics: String::new(),
            is_instrumental: false,
            source: "Test".to_string(),
        };
        let tl = LyricsTimeline::from_result("t1", "Bob & Alice", &res, true);
        assert!(tl.has_duet);
        assert_eq!(tl.lines[0].vocal_role, VocalRole::LeadLeft);
        assert_eq!(tl.lines[1].vocal_role, VocalRole::DuetRight);
        assert_eq!(tl.lines[2].vocal_role, VocalRole::UnisonCenter);
        assert!(tl.lines[3].is_background);
        assert!(tl.lines[4].is_background);
        assert_eq!(tl.lines[4].vocal_role, VocalRole::DuetRight);
    }

    #[test]
    fn offset_adjusts_effective_position_and_seek_target() {
        let audio_ms: i64 = 10_000;
        let offset_ms: i64 = -500; // lyrics earlier by 0.5s
        let effective_pos = audio_ms - offset_ms;
        assert_eq!(effective_pos, 10_500);

        let line_start_ms: i64 = 10_500;
        let seek_target_ms = (line_start_ms + offset_ms).max(0);
        assert_eq!(seek_target_ms, 10_000);
    }

    #[test]
    fn spring_is_critically_damped_and_settles_without_overshoot() {
        let mut spring = SpringScroll::default();
        spring.snap(0.0);
        let mut max_y = f32::MIN;
        let mut frames = 0;
        while spring.step(240.0, 1.0 / 60.0, 170.0, 1.0) {
            max_y = max_y.max(spring.y);
            frames += 1;
            assert!(frames < 600, "spring never settled");
        }
        assert!((spring.y - 240.0).abs() < 0.2);
        assert!(max_y <= 240.001, "critically damped spring overshot: {max_y}");
        assert!(frames > 1);
    }

    #[test]
    fn spring_is_frame_rate_independent() {
        // 15 frames at 60Hz and 36 at 144Hz cover the same 250ms.
        let mut at_60 = SpringScroll::default();
        at_60.snap(0.0);
        let mut at_144 = SpringScroll::default();
        at_144.snap(0.0);
        for _ in 0..15 {
            at_60.step(240.0, 1.0 / 60.0, 200.0, 1.0);
        }
        for _ in 0..36 {
            at_144.step(240.0, 1.0 / 144.0, 200.0, 1.0);
        }
        assert!(
            (at_60.y - at_144.y).abs() < 0.1,
            "{} vs {}",
            at_60.y,
            at_144.y
        );
    }

    #[test]
    fn sync_clock_freezes_when_paused_and_applies_offset() {
        let clock = SyncClock::new();
        clock.anchor(5_000, true, false, 1.0, 0);
        assert!(clock.audio_ms() >= 5_000);
        clock.set_transport(false, false);
        let frozen = clock.audio_ms();
        std::thread::sleep(Duration::from_millis(5));
        assert_eq!(clock.audio_ms(), frozen);
        clock.set_offset(-500);
        assert_eq!(clock.lyric_ms(), frozen + 500);
    }

    #[test]
    fn sweep_ease_is_monotonic_and_hits_endpoints() {
        assert_eq!(ease_out(0.0, 3.0), 0.0);
        assert!((ease_out(1.0, 3.0) - 1.0).abs() < 1e-6);
        assert!(ease_out(0.5, 3.0) > 0.5);
        let mut prev = 0.0;
        for i in 0..=20 {
            let value = ease_out(i as f32 / 20.0, 3.0);
            assert!(value >= prev);
            prev = value;
        }
    }

    #[test]
    fn visible_range_binary_searches_prefix_heights() {
        let mut cache = KaraokeLayoutCache::default();
        cache.prefix = vec![0.0, 100.0, 200.0, 300.0, 400.0];
        cache.lines = (0..4)
            .map(|_| Arc::new(CachedLine::default()))
            .collect();
        let range = cache.visible_range(150.0, 120.0);
        assert!(range.start <= 1, "range must cover line 1: {range:?}");
        assert!(range.end >= 3, "range must cover line 2: {range:?}");
        assert_eq!(cache.line_height(2), 100.0);
        assert_eq!(cache.total_height(), 400.0);
    }

    #[test]
    fn active_line_settles_on_first_of_duplicate_starts() {
        let res = LyricsResult {
            lines: vec![
                make_line("A", 1000, 500),
                make_line("B", 1000, 500),
                make_line("C", 2000, 500),
            ],
            is_synced: true,
            is_word_synced: false,
            plain_lyrics: String::new(),
            is_instrumental: false,
            source: "Test".to_string(),
        };
        let tl = LyricsTimeline::from_result("t1", "Artist", &res, false);
        assert_eq!(tl.active_line_index(1500, -1), 0);
        assert_eq!(tl.active_line_index(2500, -1), 2);
    }
}

/// Next frame, capped near 60 Hz like the reference Ticker: on 120/144 Hz panels
/// early vsyncs only re-arm (no render), so the wipe costs the same as at 60 Hz.
fn request_capped_frame(frame_start: Instant, window: &mut Window, cx: &mut Context<KaraokeView>) {
    cx.on_next_frame(window, move |_, window, cx| {
        if frame_start.elapsed() < Duration::from_millis(15) {
            request_capped_frame(frame_start, window, cx);
        } else {
            cx.notify();
        }
    });
}
