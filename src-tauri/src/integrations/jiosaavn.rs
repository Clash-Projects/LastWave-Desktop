//! Native JioSaavn playback source (port of LastWave-Native's `JioSaavnService`).
//!
//! A playback source, not a catalogue: the track's YouTube Music title/artist is matched
//! against JioSaavn's search, scored, and the encrypted CDN URL decrypted and pointed at the
//! 320 kbps rendition when the song has one. Remixes, covers and far-off durations are rejected.

use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::Duration;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use des::cipher::generic_array::GenericArray;
use des::cipher::{BlockDecrypt, KeyInit};
use serde_json::Value;
use unicode_normalization::UnicodeNormalization;

use crate::models::stream_models::ResolvedStream;
use crate::storage::trace_crumb::TraceCrumb;

const BASE_URL: &str = "https://www.jiosaavn.com/api.php";
const DES_KEY: &[u8] = b"38346591";
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/134.0.0.0 Safari/537.36";
const MIN_MATCH_SCORE: f64 = 36.0;
const CONFIDENT_MATCH_SCORE: f64 = 78.0;
pub const DATA_SAVER_MAX_KBPS: i32 = 96;

const VERSION_TERMS: &[&str] = &[
    "live",
    "remix",
    "cover",
    "karaoke",
    "instrumental",
    "slowed",
    "reverb",
    "sped",
    "nightcore",
    "8d",
    "lofi",
    "lo fi",
    "tribute",
    "version",
    "female",
    "male",
    "gender swap",
    "female version",
    "male version",
    "mashup",
    "acoustic",
    "remastered",
    "radio edit",
    "extended",
    "unplugged",
    "reprise",
    "recreated",
    "rendition",
    "bass boosted",
    "lyrical",
];

fn headers() -> HashMap<String, String> {
    [
        ("User-Agent", USER_AGENT),
        ("Accept", "application/json"),
        ("Accept-Language", "en-IN,en;q=0.9"),
        ("X-Requested-With", "XMLHttpRequest"),
        ("Referer", "https://www.jiosaavn.com/"),
        ("Origin", "https://www.jiosaavn.com"),
        ("Cookie", "explicit_content=1"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect()
}

fn norm(raw: &str) -> String {
    let s: String = raw
        .nfkd()
        .filter(|c| !('\u{300}'..='\u{36f}').contains(c))
        .collect::<String>()
        .to_lowercase()
        .replace('&', " and ")
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect();
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn words(normed: &str) -> Vec<&str> {
    normed
        .split(' ')
        .filter(|w| w.chars().count() > 1)
        .collect()
}

/// Word-bounded term match on already-normalized (single-spaced) text.
fn has_term(text: &str, term: &str) -> bool {
    format!(" {text} ").contains(&format!(" {} ", norm(term)))
}

/// Mirrors Native's `core()`: strips bracketed context, " - From ..." suffixes and
/// `feat.`/`ft.` credits so the same recording can still compare equal.
///
/// Only recognized metadata suffixes are removed. Any other " - ..." text is part of
/// the title ("Song - Part 1" must not collapse to "Song" and match "Song - Part 2").
fn core(raw: &str) -> String {
    static BRACKETS: OnceLock<regex::Regex> = OnceLock::new();
    let brackets =
        BRACKETS.get_or_init(|| regex::Regex::new(r"\([^)]*\)|\[[^\]]*\]").expect("title regex"));
    static FROM: OnceLock<regex::Regex> = OnceLock::new();
    let from = FROM
        .get_or_init(|| regex::Regex::new(r"(?i)\s+-\s+from\b.*$").expect("from suffix regex"));
    static FEAT: OnceLock<regex::Regex> = OnceLock::new();
    let feat = FEAT.get_or_init(|| {
        regex::Regex::new(r"(?i)\s(?:feat|ft)\.?\s.*$").expect("feat regex")
    });
    let stripped = brackets.replace_all(raw, " ");
    let without_from = from.replace(stripped.as_ref(), "");
    norm(feat.replace(without_from.as_ref(), "").as_ref())
}

/// Same scoring as Native's `scoreJioSaavnMatch`; `None` = reject.
#[allow(clippy::too_many_arguments)]
pub(crate) fn score_match(
    wanted_title: &str,
    wanted_artist: &str,
    cand_title: &str,
    cand_artist: &str,
    cand_album: &str,
    expected_album: &str,
    expected_secs: Option<i64>,
    cand_secs: Option<i64>,
) -> Option<f64> {
    let query = norm(&format!("{wanted_title} {wanted_artist}"));
    let title = norm(cand_title);
    let artist = norm(cand_artist);
    let album = norm(cand_album);
    if query.is_empty() || title.is_empty() || artist.is_empty() {
        return None;
    }
    let mut qwords = words(&query);
    let mut seen = std::collections::HashSet::new();
    qwords.retain(|w| seen.insert(*w));
    if qwords.is_empty() {
        return None;
    }
    let title_words: std::collections::HashSet<_> = words(&title).into_iter().collect();
    let artist_words: std::collections::HashSet<_> = words(&artist).into_iter().collect();
    let searchable = [title.as_str(), artist.as_str(), album.as_str()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let n = qwords.len() as f64;
    let coverage = qwords.iter().filter(|w| searchable.contains(**w)).count() as f64 / n;
    let title_cov = qwords.iter().filter(|w| title_words.contains(*w)).count() as f64 / n;
    let artist_cov = qwords.iter().filter(|w| artist_words.contains(*w)).count() as f64 / n;

    let mut score = coverage * 45.0 + title_cov * 28.0 + artist_cov * 22.0;
    if title == norm(wanted_title) {
        score += 45.0;
    }
    if searchable.contains(&query) {
        score += 28.0;
    }
    if query.contains(&title) && title.chars().count() >= 4 {
        score += 16.0;
    }
    if query.contains(&artist) {
        score += 20.0;
    }

    let requested = norm(&format!("{wanted_title} {expected_album}"));
    let candidate = norm(&format!("{cand_title} {cand_album}"));
    if VERSION_TERMS
        .iter()
        .any(|t| has_term(&candidate, t) && !has_term(&requested, t))
    {
        return None;
    }
    // The reverse too: a requested "(Live)" must not fall back to the studio cut.
    let wanted_title_norm = norm(wanted_title);
    if VERSION_TERMS
        .iter()
        .any(|t| has_term(&wanted_title_norm, t) && !has_term(&candidate, t))
    {
        return None;
    }
    // Correct song or nothing: a miss only means YouTube plays instead, while word
    // coverage alone let "Tum Ho" stand in for "Tum Hi Ho" by the same artist.
    let wanted_core = core(wanted_title);
    let same_title = (!wanted_core.is_empty() && wanted_core == core(cand_title))
        || (!wanted_title_norm.is_empty() && wanted_title_norm == norm(cand_title));
    static ARTIST_SPLIT: OnceLock<regex::Regex> = OnceLock::new();
    let artist_split = ARTIST_SPLIT.get_or_init(|| {
        regex::Regex::new(r"(?i)\s*(?:,|&|/|\bx\b|\band\b|\bfeat\.?|\bft\.?|\bwith\b)\s*")
            .expect("artist separator regex")
    });
    let same_artist = artist_split.split(wanted_artist).any(|name| {
        let normalized = norm(name);
        let name_words = words(&normalized);
        !name_words.is_empty() && name_words.iter().all(|w| artist_words.contains(*w))
    });
    if !same_title || !same_artist {
        return None;
    }

    if !expected_album.trim().is_empty() && !album.is_empty() {
        let expected = norm(expected_album);
        let album_tokens: std::collections::HashSet<_> = words(&album).into_iter().collect();
        let expected_tokens: std::collections::HashSet<_> = words(&expected).into_iter().collect();
        if album == expected {
            score += 12.0;
        } else if album.contains(&expected) || expected.contains(&album) {
            score += 7.0;
        } else if expected_tokens.intersection(&album_tokens).count() >= 2 {
            score += 3.0;
        } else if expected_tokens.len() >= 2 {
            score -= 8.0;
        }
    }

    if let (Some(e), Some(c)) = (expected_secs, cand_secs) {
        if e > 0 && c > 0 {
            match (e - c).abs() {
                d if d <= 5 => score += 10.0,
                d if d <= 12 => score += 4.0,
                d if d > 15 => return None, // a different edit or recording, not this song
                _ => score -= 5.0,
            }
        }
    }
    (score >= MIN_MATCH_SCORE).then_some(score)
}

fn client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(4))
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap_or_default()
    })
}

async fn request_json(url: &str) -> Option<Value> {
    for attempt in 0..2 {
        let mut req = client().get(url);
        for (k, v) in headers() {
            req = req.header(k, v);
        }
        match req.send().await {
            Ok(resp) if resp.status().is_success() => return resp.json::<Value>().await.ok(),
            Ok(resp) => {
                let code = resp.status().as_u16();
                if attempt == 0 && (code == 408 || code == 429 || code >= 500) {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                    continue;
                }
                return None;
            }
            Err(_) if attempt == 0 => tokio::time::sleep(Duration::from_millis(250)).await,
            Err(_) => return None,
        }
    }
    None
}

fn enc(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

async fn search_songs(query: &str) -> Vec<Value> {
    let url = format!(
        "{BASE_URL}?__call=search.getResults&_format=json&_marker=0&api_version=4&ctx=wap6dot0&q={}&p=1&n=40",
        enc(query)
    );
    let Some(root) = request_json(&url).await else {
        return Vec::new();
    };
    root.get("results")
        .and_then(|r| {
            r.as_array()
                .or_else(|| r.get("results").and_then(Value::as_array))
        })
        .or_else(|| root.get("songs").and_then(Value::as_array))
        .map(|a| a.iter().filter(|v| v.is_object()).cloned().collect())
        .unwrap_or_default()
}

async fn song_details(song_id: &str) -> Option<Value> {
    let url = format!(
        "{BASE_URL}?__call=song.getDetails&_format=json&_marker=0&api_version=4&ctx=android&pids={}",
        enc(song_id)
    );
    let root = request_json(&url).await?;
    if let Some(s) = root
        .get("songs")
        .and_then(|s| s.get(0))
        .filter(|v| v.is_object())
    {
        return Some(s.clone());
    }
    if let Some(songs) = root.get("songs").and_then(Value::as_object) {
        if let Some(s) = songs.get(song_id) {
            return Some(s.clone());
        }
        if songs.len() == 1 {
            return songs.values().next().cloned();
        }
    }
    if let Some(s) = root.get(song_id).filter(|v| v.is_object()) {
        return Some(s.clone());
    }
    if let Some(obj) = root.as_object() {
        if let Some(v) = obj
            .values()
            .find(|v| v.get("more_info").is_some() || v.get("encrypted_media_url").is_some())
        {
            return Some(v.clone());
        }
    }
    root.get("more_info").is_some().then_some(root)
}

fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

/// `more_info.key`, falling back to the top-level `key`.
fn info<'a>(song: &'a Value, key: &str) -> &'a str {
    let m = song.get("more_info").map(|m| s(m, key)).unwrap_or("");
    if m.is_empty() {
        s(song, key)
    } else {
        m
    }
}

fn decode_html(v: &str) -> String {
    v.replace("&amp;", "&")
        .replace("&#039;", "'")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

fn decrypt_media_url(encrypted: &str) -> Option<String> {
    let cleaned: String = encrypted.chars().filter(|c| !c.is_whitespace()).collect();
    let mut data = STANDARD.decode(cleaned).ok()?;
    if data.is_empty() || data.len() % 8 != 0 {
        return None;
    }
    let cipher = des::Des::new_from_slice(DES_KEY).ok()?;
    for block in data.chunks_mut(8) {
        cipher.decrypt_block(GenericArray::from_mut_slice(block));
    }
    let pad = *data.last()? as usize;
    if pad == 0 || pad > 8 || pad > data.len() {
        return None;
    }
    data.truncate(data.len() - pad);
    Some(
        String::from_utf8(data)
            .ok()?
            .trim()
            .replacen("http://", "https://", 1),
    )
}

/// Picks the 320 kbps rendition when available, or caps at Data Saver; only saavncdn.com https.
fn select_rendition(
    url: &str,
    supports_320: bool,
    max_kbps: Option<i32>,
) -> Option<(String, Option<i32>)> {
    let parsed = url::Url::parse(url).ok()?;
    if parsed.scheme() != "https" || !parsed.host_str()?.to_lowercase().ends_with(".saavncdn.com") {
        return None;
    }
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE
        .get_or_init(|| regex::Regex::new(r"(?i)_(48|96|160|320)\.(mp4|aac|mp3)([?#]|$)").unwrap());
    let Some(c) = re.captures(url) else {
        // An unknown rendition can't honour a Data Saver cap.
        return max_kbps.is_none().then(|| (url.to_string(), None));
    };
    let orig: i32 = c[1].parse().ok()?;
    let target = match max_kbps {
        Some(m) if m <= DATA_SAVER_MAX_KBPS => orig.min(DATA_SAVER_MAX_KBPS),
        _ if supports_320 => 320,
        _ => orig,
    };
    let whole = c.get(0)?;
    let rewritten = format!(
        "{}_{target}.{}{}{}",
        &url[..whole.start()],
        &c[2],
        &c[3],
        &url[whole.end()..]
    );
    Some((rewritten, Some(target)))
}

struct Candidate {
    id: String,
    song: Value,
    score: f64,
}

fn score_candidate(
    song: &Value,
    title: &str,
    artist: &str,
    album: &str,
    secs: Option<i64>,
) -> Option<Candidate> {
    let id = s(song, "id");
    if id.is_empty() {
        return None;
    }
    let mut names: Vec<String> = Vec::new();
    if let Some(map) = song.get("more_info").and_then(|m| m.get("artistMap")) {
        for key in ["primary_artists", "featured_artists"] {
            for a in map.get(key).and_then(Value::as_array).into_iter().flatten() {
                let n = s(a, "name");
                if !n.is_empty() {
                    names.push(decode_html(n));
                }
            }
        }
    }
    // Subtitles are "artists - album". An album like "Babies Go Radiohead"
    // must not count as a Radiohead credit when matching a cover.
    let subtitle = s(song, "subtitle");
    let subtitle_artists = subtitle
        .split_once(" - ")
        .map_or(subtitle, |(artists, _)| artists);
    for v in [
        info(song, "singers"),
        info(song, "primary_artists"),
        subtitle_artists,
        s(song, "artist"),
    ] {
        if !v.is_empty() {
            names.push(decode_html(v));
        }
    }
    let mut seen = std::collections::HashSet::new();
    names.retain(|n| seen.insert(n.clone()));
    let cand_secs = info(song, "duration").parse::<i64>().ok();
    let score = score_match(
        title,
        artist,
        &decode_html(s(song, "title")),
        &names.join(", "),
        &decode_html(info(song, "album")),
        album,
        secs,
        cand_secs,
    )?;
    Some(Candidate {
        id: id.to_string(),
        song: song.clone(),
        score,
    })
}

fn best(
    cands: &[Value],
    title: &str,
    artist: &str,
    album: &str,
    secs: Option<i64>,
) -> Option<Candidate> {
    let mut seen = std::collections::HashSet::new();
    cands
        .iter()
        .filter(|c| seen.insert(s(c, "id").to_string()))
        .filter_map(|c| score_candidate(c, title, artist, album, secs))
        .max_by(|a, b| a.score.total_cmp(&b.score))
}

/// Resolves a direct JioSaavn CDN stream for the track, or `None` on any miss or failure.
pub async fn resolve_stream(
    title: &str,
    artist: &str,
    album: &str,
    expected_secs: Option<i64>,
    max_kbps: Option<i32>,
) -> Option<ResolvedStream> {
    if title.trim().is_empty() || artist.trim().is_empty() {
        return None;
    }
    let res = tokio::time::timeout(
        Duration::from_millis(10_500),
        resolve_inner(title, artist, album, expected_secs, max_kbps),
    )
    .await
    .ok()
    .flatten();
    TraceCrumb::write(&format!(
        "jiosaavn key={}|{} hit={} kbps={}",
        title.to_lowercase(),
        artist.to_lowercase(),
        res.is_some(),
        res.as_ref().map_or(0, |r| r.bitrate_kbps)
    ));
    res
}

async fn resolve_inner(
    title: &str,
    artist: &str,
    album: &str,
    expected_secs: Option<i64>,
    max_kbps: Option<i32>,
) -> Option<ResolvedStream> {
    let primary = search_songs(&format!("{title} {artist}")).await;
    // Skip the title-only round-trip when the artist query is already confident.
    let m = match best(&primary, title, artist, album, expected_secs) {
        Some(m) if m.score >= CONFIDENT_MATCH_SCORE => m,
        _ => {
            let mut all = primary;
            all.extend(search_songs(title).await);
            best(&all, title, artist, album, expected_secs)?
        }
    };
    let details = song_details(&m.id).await.unwrap_or(m.song);
    let encrypted = info(&details, "encrypted_media_url");
    let direct = info(&details, "media_url");
    let url = if encrypted.starts_with("http") {
        encrypted.replacen("http://", "https://", 1)
    } else if !encrypted.is_empty() {
        decrypt_media_url(encrypted)?
    } else if direct.starts_with("http") {
        direct.replacen("http://", "https://", 1)
    } else {
        return None;
    };
    let supports_320 = info(&details, "320kbps").eq_ignore_ascii_case("true");
    let (url, kbps) = select_rendition(&url, supports_320, max_kbps)?;
    let ext = url
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_lowercase();
    let (mime, codec) = match ext.as_str() {
        "mp3" => ("audio/mpeg", "MP3"),
        _ => ("audio/mp4", "AAC"),
    };
    Some(ResolvedStream {
        url,
        mime_type: mime.to_string(),
        bitrate_kbps: kbps.unwrap_or(160),
        audio_codec: codec.to_string(),
        cache_key: format!("jiosaavn:{}:{}", m.id, kbps.unwrap_or(0)),
        request_headers: headers(),
        is_lossless: false,
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn album_in_subtitle_cannot_credit_the_original_artist() {
        let results = [serde_json::json!({
            "id": "jCquDv3X",
            "title": "Creep",
            "subtitle": "Sweet Little Band - Babies Go Radiohead",
            "more_info": {
                "album": "Babies Go Radiohead",
                "duration": "236",
                "artistMap": { "primary_artists": [{ "name": "Sweet Little Band" }] }
            }
        })];

        let selected = best(&results, "Creep", "Radiohead", "Pablo Honey", Some(238));
        assert_eq!(selected.map(|song| song.id), None);
        let cover = best(&results, "Creep", "Sweet Little Band", "", Some(236));
        assert_eq!(cover.unwrap().id, "jCquDv3X");
    }

    #[test]
    fn subtitle_fallback_only_matches_the_artist_before_the_album() {
        let results = [serde_json::json!({
            "id": "piano",
            "title": "Hello",
            "subtitle": "Molotov Cocktail Piano - MCP Performs Adele: 25"
        })];

        assert!(best(&results, "Hello", "Adele", "25", None).is_none());
        let piano = best(&results, "Hello", "Molotov Cocktail Piano", "", None);
        assert_eq!(piano.unwrap().id, "piano");
    }

    #[test]
    fn scoring_matches_native() {
        assert!(score_match(
            "Kesariya",
            "Arijit Singh",
            "Kesariya",
            "Pritam, Arijit Singh",
            "Brahmastra",
            "",
            Some(268),
            Some(268)
        )
        .is_some());
        // Unrequested version terms are rejected.
        assert!(score_match(
            "Kesariya",
            "Arijit Singh",
            "Kesariya (Remix)",
            "Arijit Singh",
            "",
            "",
            None,
            None
        )
        .is_none());
        assert!(score_match(
            "Kesariya Remix",
            "Arijit Singh",
            "Kesariya (Remix)",
            "Arijit Singh",
            "",
            "",
            None,
            None
        )
        .is_some());
        // Big duration collisions are rejected.
        assert!(score_match(
            "Kesariya",
            "Arijit Singh",
            "Kesariya",
            "Arijit Singh",
            "",
            "",
            Some(268),
            Some(400)
        )
        .is_none());
    }

    #[test]
    fn strict_matching_mirrors_native() {
        // Same title but a different artist is not this song.
        assert!(score_match(
            "Blinding Lights",
            "The Weeknd",
            "Blinding Lights",
            "A Different Artist",
            "After Hours",
            "After Hours",
            Some(200),
            Some(201)
        )
        .is_none());
        // A shared surname alone is not the artist.
        assert!(score_match(
            "Kesariya",
            "Arijit Singh",
            "Kesariya",
            "Sukhwinder Singh",
            "",
            "",
            Some(262),
            Some(262)
        )
        .is_none());
        // A different song that shares words and artist is rejected ("Tum Ho" != "Tum Hi Ho").
        assert!(score_match(
            "Tum Hi Ho",
            "Arijit Singh",
            "Tum Ho",
            "Arijit Singh",
            "",
            "",
            Some(262),
            Some(262)
        )
        .is_none());
        // A duration gap over 15 s is a different edit, not this song.
        assert!(score_match(
            "Kesariya",
            "Arijit Singh",
            "Kesariya",
            "Arijit Singh",
            "",
            "",
            Some(262),
            Some(280)
        )
        .is_none());
        // A requested version never falls back to the studio cut.
        assert!(score_match(
            "Kesariya (Live)",
            "Arijit Singh",
            "Kesariya",
            "Arijit Singh",
            "",
            "",
            None,
            None
        )
        .is_none());
        // Bracketed/" - From"/feat. context and artist lists still match.
        assert!(score_match(
            "Tere Ishq Mein",
            "Arijit Singh",
            "Tere Ishq Mein (From the Original Motion Picture)",
            "Arijit Singh",
            "Tere Ishq Mein (Original Motion Picture Soundtrack)",
            "Tere Ishq Mein",
            Some(204),
            Some(205)
        )
        .is_some());
        assert!(score_match(
            "Kesariya - From \"Brahmastra\"",
            "Arijit Singh",
            "Kesariya",
            "Arijit Singh",
            "",
            "",
            None,
            None
        )
        .is_some());
        assert!(score_match(
            "Kesariya feat. Amitabh Bhattacharya",
            "Arijit Singh",
            "Kesariya",
            "Arijit Singh",
            "",
            "",
            None,
            None
        )
        .is_some());
        // A non-metadata " - ..." suffix is title text: different parts are not the same song.
        assert!(score_match(
            "Song - Part 1",
            "Some Artist",
            "Song - Part 2",
            "Some Artist",
            "",
            "",
            Some(200),
            Some(202)
        )
        .is_none());
        assert!(score_match(
            "Kesariya",
            "Pritam, Arijit Singh",
            "Kesariya",
            "Arijit Singh, Amitabh Bhattacharya",
            "",
            "",
            None,
            None
        )
        .is_some());
        // Small metadata and duration drift is tolerated.
        assert!(score_match(
            "Unforgettable",
            "French Montana Swae Lee",
            "Unforgettable",
            "French Montana, Swae Lee",
            "Jungle Rules (Deluxe)",
            "Jungle Rules",
            Some(233),
            Some(240)
        )
        .is_some());
        // Artist separators respect word boundaries: "x" inside "Alex" does not split.
        assert!(score_match(
            "Song",
            "Alex Warren",
            "Song",
            "Alex Warren",
            "",
            "",
            None,
            None
        )
        .is_some());
        // One-letter titles are not interchangeable.
        assert!(score_match(
            "i",
            "Kendrick Lamar",
            "u",
            "Kendrick Lamar",
            "",
            "",
            None,
            None
        )
        .is_none());
    }

    #[test]
    fn rendition_upgrade_and_cap() {
        let u = "https://aac.saavncdn.com/123/abc_160.mp4";
        assert_eq!(
            select_rendition(u, true, None),
            Some((
                "https://aac.saavncdn.com/123/abc_320.mp4".to_string(),
                Some(320)
            ))
        );
        assert_eq!(
            select_rendition(u, true, Some(96)),
            Some((
                "https://aac.saavncdn.com/123/abc_96.mp4".to_string(),
                Some(96)
            ))
        );
        assert_eq!(
            select_rendition("https://evil.com/abc_160.mp4", true, None),
            None
        );
        assert_eq!(
            select_rendition("https://aac.saavncdn.com/x.mp4", true, Some(96)),
            None
        );
    }
}
