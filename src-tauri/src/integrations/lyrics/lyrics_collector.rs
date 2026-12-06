//! Shares what other providers found with the LastWave lyrics catalogue (clashgram.org): the
//! recording's ISRC and the synced lyrics. The server only fills gaps (an ISRC where a track has
//! none, lyrics where a song is missing) and counts this against the same per-IP limit as lookups,
//! so each song is sent at most once per run and never retried.

use std::collections::{HashSet, VecDeque};
use std::sync::{Mutex, OnceLock};

use serde_json::{json, Value};

use crate::models::lyrics_models::LyricsResult;

const COLLECT_URL: &str = "https://clashgram.org/v1/collect";
const UA: &str = concat!("LastWave-Desktop/", env!("CARGO_PKG_VERSION"));
const REMEMBER: usize = 2000;

/// Recently seen (song key → ISRC) from lrc.red / Bini matches, and song keys already sent.
struct Memory {
    isrc: VecDeque<(String, String)>,
    sent: HashSet<String>,
    sent_order: VecDeque<String>,
}

fn memory() -> &'static Mutex<Memory> {
    static M: OnceLock<Mutex<Memory>> = OnceLock::new();
    M.get_or_init(|| {
        Mutex::new(Memory { isrc: VecDeque::new(), sent: HashSet::new(), sent_order: VecDeque::new() })
    })
}

fn song_key(title: &str, artist: &str) -> String {
    format!("{}|{}", title.trim().to_lowercase(), artist.trim().to_lowercase())
}

fn valid_isrc(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 12
        && b[..2].iter().all(u8::is_ascii_uppercase)
        && b[2..5].iter().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        && b[5..].iter().all(u8::is_ascii_digit)
}

/// Called by providers whose match carries an ISRC.
pub fn remember_isrc(title: &str, artist: &str, isrc: Option<&str>) {
    let Some(code) = isrc.map(|s| s.trim().to_ascii_uppercase()).filter(|s| valid_isrc(s)) else { return };
    let Ok(mut m) = memory().lock() else { return };
    let key = song_key(title, artist);
    m.isrc.retain(|(k, _)| *k != key);
    m.isrc.push_back((key, code));
    if m.isrc.len() > REMEMBER {
        m.isrc.pop_front();
    }
}

/// Synced lyrics from an online provider; LastWave's own answers stay out.
fn shareable(r: &LyricsResult) -> bool {
    r.is_synced && !r.is_instrumental && !r.lines.is_empty() && !r.source.to_lowercase().contains("lastwave")
}

fn payload(title: &str, artist: &str, album: &str, duration_ms: i64, isrc: Option<&str>, lyrics: Option<&LyricsResult>) -> Value {
    let mut body = json!({ "title": title, "artist": artist, "durationMs": duration_ms });
    if !album.trim().is_empty() {
        body["album"] = json!(album);
    }
    if let Some(code) = isrc {
        body["isrc"] = json!(code);
    }
    if let Some(r) = lyrics {
        let lines: Vec<Value> = r
            .lines
            .iter()
            .filter(|l| !l.text.trim().is_empty())
            .map(|l| {
                let mut line = json!({
                    "start": l.time_ms.max(0),
                    "text": l.text,
                    "isBg": !l.syllables.is_empty() && l.syllables.iter().all(|s| s.is_background),
                });
                if l.duration_ms > 0 {
                    line["end"] = json!(l.time_ms.max(0) + l.duration_ms);
                }
                if r.is_word_synced && !l.syllables.is_empty() {
                    line["words"] = l
                        .syllables
                        .iter()
                        .map(|s| {
                            let mut w = json!({ "text": s.text, "start": s.time_ms.max(0) });
                            if s.duration_ms > 0 {
                                w["end"] = json!(s.time_ms.max(0) + s.duration_ms);
                            }
                            w
                        })
                        .collect();
                }
                line
            })
            .collect();
        body["lines"] = Value::Array(lines);
    }
    body
}

/// Sends this lookup's ISRC and/or synced lyrics in the background; a failure is dropped.
pub fn offer(title: &str, artist: &str, album: &str, duration_seconds: Option<i64>, result: &LyricsResult) {
    let duration_ms = duration_seconds.unwrap_or(0) * 1000;
    if title.trim().is_empty() || artist.trim().is_empty() || duration_ms <= 0 {
        return;
    }
    let key = song_key(title, artist);
    let lyrics = shareable(result).then_some(result);
    let isrc = {
        let Ok(mut m) = memory().lock() else { return };
        let isrc = m.isrc.iter().rev().find(|(k, _)| *k == key).map(|(_, v)| v.clone());
        if (lyrics.is_none() && isrc.is_none()) || m.sent.contains(&key) {
            return;
        }
        m.sent.insert(key.clone());
        m.sent_order.push_back(key);
        if m.sent_order.len() > REMEMBER {
            if let Some(old) = m.sent_order.pop_front() {
                m.sent.remove(&old);
            }
        }
        isrc
    };
    let body = payload(title, artist, album, duration_ms, isrc.as_deref(), lyrics);
    tauri::async_runtime::spawn(async move {
        static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
        let client = CLIENT.get_or_init(|| {
            reqwest::Client::builder().user_agent(UA).timeout(std::time::Duration::from_secs(15)).build().unwrap_or_default()
        });
        let _ = client.post(COLLECT_URL).json(&body).send().await;
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::lyrics_models::{LyricLine, LyricSyllable};

    #[test]
    fn isrc_shape_and_payload() {
        assert!(valid_isrc("USUM71813192"));
        assert!(!valid_isrc("usum71813192"));
        let r = LyricsResult {
            lines: vec![LyricLine {
                time_ms: 1000,
                duration_ms: 2000,
                text: "hello world".into(),
                syllables: vec![LyricSyllable { time_ms: 1000, duration_ms: 500, text: "hello".into(), is_background: false }],
                ..Default::default()
            }],
            is_synced: true,
            is_word_synced: true,
            source: "lrc.red".into(),
            ..Default::default()
        };
        let p = payload("T", "A", "", 200_000, Some("USUM71813192"), Some(&r));
        assert_eq!(p["lines"][0]["end"], 3000);
        assert_eq!(p["lines"][0]["words"][0]["text"], "hello");
        assert_eq!(p["isrc"], "USUM71813192");
        assert!(p.get("album").is_none());
    }
}
