use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::LazyLock;

use futures_util::stream::{self, StreamExt};
use regex::Regex;
use reqwest::header::{ACCEPT, USER_AGENT};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::Mutex;

use crate::extractor::http_client::HttpClientFactory;
use crate::storage::prefs::LYRICS_TRANSLATION_OPTIONS;

const TRANSLATE_ENDPOINT: &str = "https://translate.googleapis.com/translate_a/single";
const MAX_BATCH_CHARS: usize = 3200;
const FALLBACK_CONCURRENCY: usize = 6;

static MARKER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new("\u{E000}[^\u{E001}]*\u{E001}").expect("valid marker regex"));
static ROMAN_MARKER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\[\s*\d{4}\s*\]").expect("valid roman marker regex"));

/// One translate request for the lines of the track that is open.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricsTranslationKey {
    pub track_key: String,
    pub target: String,
    pub fingerprint: String,
}

/// Sub-lines aligned with `lines`. `None` when a line should not be drawn
/// (empty, or identical to the original).
pub struct LyricsTranslator {
    client: Client,
    memory: Mutex<HashMap<String, Vec<Option<String>>>>,
    roman_memory: Mutex<HashMap<String, Vec<Option<String>>>>,
}

impl Default for LyricsTranslator {
    fn default() -> Self {
        Self::new()
    }
}

impl LyricsTranslator {
    pub fn new() -> Self {
        let client = HttpClientFactory::create().unwrap_or_else(|_| Client::new());
        Self {
            client,
            memory: Mutex::new(HashMap::new()),
            roman_memory: Mutex::new(HashMap::new()),
        }
    }

    pub fn with_client(client: Client) -> Self {
        Self {
            client,
            memory: Mutex::new(HashMap::new()),
            roman_memory: Mutex::new(HashMap::new()),
        }
    }

    /// Phonetic romanisation (`dt=rm`) for lines containing non-Latin scripts
    /// (Devanagari/Indic, CJK, Japanese Kana/Kanji, Hangul, Cyrillic, Arabic, Thai, Greek).
    pub async fn romanize(&self, track_key: &str, lines: &[String]) -> Vec<Option<String>> {
        if lines.is_empty() {
            return Vec::new();
        }
        let cache_key = format!("rom|{track_key}|{}", lines_fingerprint_hash(lines));
        {
            let guard = self.roman_memory.lock().await;
            if let Some(cached) = guard.get(&cache_key) {
                if cached.len() == lines.len() {
                    return cached.clone();
                }
            }
        }

        let mut unique_texts: Vec<String> = Vec::new();
        let mut unique_index_by_text: HashMap<String, usize> = HashMap::new();
        let mut slot_to_unique: Vec<(usize, usize)> = Vec::new();
        for (i, l) in lines.iter().enumerate() {
            let t = l.trim();
            if t.is_empty() || !needs_romanization(t) {
                continue;
            }
            let uidx = *unique_index_by_text.entry(t.to_string()).or_insert_with(|| {
                let idx = unique_texts.len();
                unique_texts.push(t.to_string());
                idx
            });
            slot_to_unique.push((i, uidx));
        }

        let mut out = vec![None; lines.len()];
        if unique_texts.is_empty() {
            let mut guard = self.roman_memory.lock().await;
            guard.insert(cache_key, out.clone());
            return out;
        }

        let mut unique_resolved: Vec<Option<String>> = vec![None; unique_texts.len()];
        let mut start = 0;
        while start < unique_texts.len() {
            let mut end = start;
            let mut length = 0usize;
            while end < unique_texts.len() {
                let added = unique_texts[end].chars().count() + 10;
                if end > start && length + added > MAX_BATCH_CHARS {
                    break;
                }
                length += added;
                end += 1;
            }
            let batch_inputs: Vec<&str> = unique_texts[start..end]
                .iter()
                .map(String::as_str)
                .collect();

            let mut resolved = self.romanize_batch(&batch_inputs).await;
            if resolved
                .as_ref()
                .is_none_or(|v| v.len() != batch_inputs.len())
            {
                let owned_batch: Vec<(usize, String)> = batch_inputs
                    .iter()
                    .enumerate()
                    .map(|(offset, s)| (offset, (*s).to_string()))
                    .collect();
                let pairs: Vec<(usize, String)> = stream::iter(owned_batch)
                    .map(|(offset, text)| async move {
                        let single = self.romanize_single(&text).await.unwrap_or_default();
                        (offset, single)
                    })
                    .buffer_unordered(FALLBACK_CONCURRENCY)
                    .collect()
                    .await;
                let mut per_line = vec![String::new(); batch_inputs.len()];
                for (offset, val) in pairs {
                    per_line[offset] = val;
                }
                resolved = Some(per_line);
            }

            if let Some(romanized) = resolved {
                for (offset, raw) in romanized.into_iter().enumerate() {
                    let uidx = start + offset;
                    let text = raw.trim();
                    let original = unique_texts[uidx].as_str();
                    if !text.is_empty() && !text.eq_ignore_ascii_case(original) {
                        unique_resolved[uidx] = Some(text.to_string());
                    }
                }
            }
            start = end;
        }

        for (slot_idx, uidx) in slot_to_unique {
            out[slot_idx] = unique_resolved[uidx].clone();
        }

        if out.iter().any(Option::is_some) {
            let mut guard = self.roman_memory.lock().await;
            guard.insert(cache_key, out.clone());
        }
        out
    }

    async fn romanize_batch(&self, texts: &[&str]) -> Option<Vec<String>> {
        if texts.is_empty() {
            return Some(Vec::new());
        }
        if texts.len() == 1 {
            return self.romanize_single(texts[0]).await.map(|s| vec![s]);
        }
        let payload = build_roman_batch_payload(texts);
        let raw = self.fetch_dt_rm(&payload).await?;
        let parts: Vec<String> = ROMAN_MARKER_RE
            .split(&raw)
            .map(|s| {
                s.lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect();
        if parts.len() == texts.len() {
            Some(parts)
        } else {
            None
        }
    }

    async fn romanize_single(&self, text: &str) -> Option<String> {
        if text.is_empty() {
            return None;
        }
        let raw = self.fetch_dt_rm(text).await?;
        let clean = raw
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if clean.is_empty() {
            None
        } else {
            Some(clean)
        }
    }

    async fn fetch_dt_rm(&self, query: &str) -> Option<String> {
        let resp = self
            .client
            .post(TRANSLATE_ENDPOINT)
            .query(&[
                ("client", "gtx"),
                ("sl", "auto"),
                ("tl", "en"),
                ("dt", "t"),
                ("dt", "rm"),
            ])
            .header(USER_AGENT, "LastWave/1.0")
            .header(ACCEPT, "application/json")
            .form(&[("q", query)])
            .send()
            .await
            .ok()?;

        let body = resp.text().await.ok()?;
        parse_romanize_response(&body)
    }

    pub async fn translate(
        &self,
        track_key: &str,
        target: &str,
        lines: &[String],
    ) -> Vec<Option<String>> {
        if target == "off" || target.is_empty() || lines.is_empty() {
            return vec![None; lines.len()];
        }

        let cache_key = format!("{track_key}|{target}|{}", lines_fingerprint_hash(lines));
        {
            let guard = self.memory.lock().await;
            if let Some(cached) = guard.get(&cache_key) {
                if cached.len() == lines.len() {
                    return cached.clone();
                }
            }
        }

        let mut unique_texts: Vec<String> = Vec::new();
        let mut unique_index_by_text: HashMap<String, usize> = HashMap::new();
        let mut slot_to_unique: Vec<(usize, usize)> = Vec::new();
        for (i, l) in lines.iter().enumerate() {
            let t = l.trim();
            if t.is_empty() || !has_translatable_letters(t) {
                continue;
            }
            let uidx = *unique_index_by_text.entry(t.to_string()).or_insert_with(|| {
                let idx = unique_texts.len();
                unique_texts.push(t.to_string());
                idx
            });
            slot_to_unique.push((i, uidx));
        }

        let mut out = vec![None; lines.len()];
        if unique_texts.is_empty() {
            return out;
        }

        let mut unique_resolved: Vec<Option<String>> = vec![None; unique_texts.len()];
        let mut start = 0;
        while start < unique_texts.len() {
            let mut end = start;
            let mut length = 0usize;
            while end < unique_texts.len() {
                let added = unique_texts[end].chars().count() + 8;
                if end > start && length + added > MAX_BATCH_CHARS {
                    break;
                }
                length += added;
                end += 1;
            }
            let batch_inputs: Vec<&str> = unique_texts[start..end]
                .iter()
                .map(String::as_str)
                .collect();

            let mut translated = self.batch(&batch_inputs, target).await;
            if translated
                .as_ref()
                .is_none_or(|v| v.len() != batch_inputs.len())
            {
                let owned_batch: Vec<(usize, String, String)> = batch_inputs
                    .iter()
                    .enumerate()
                    .map(|(offset, s)| (offset, (*s).to_string(), target.to_string()))
                    .collect();
                let pairs: Vec<(usize, String)> = stream::iter(owned_batch)
                    .map(|(offset, text, tgt)| async move {
                        let single = self.translate_single(&text, &tgt).await.unwrap_or_default();
                        (offset, single)
                    })
                    .buffer_unordered(FALLBACK_CONCURRENCY)
                    .collect()
                    .await;
                let mut per_line = vec![String::new(); batch_inputs.len()];
                for (offset, val) in pairs {
                    per_line[offset] = val;
                }
                translated = Some(per_line);
            }

            if let Some(items) = translated {
                for (offset, raw) in items.into_iter().enumerate() {
                    let uidx = start + offset;
                    let text = raw.trim();
                    let original = unique_texts[uidx].as_str();
                    if !text.is_empty() && !text.eq_ignore_ascii_case(original) {
                        unique_resolved[uidx] = Some(text.to_string());
                    }
                }
            }
            start = end;
        }

        for (slot_idx, uidx) in slot_to_unique {
            out[slot_idx] = unique_resolved[uidx].clone();
        }

        if out.iter().any(Option::is_some) {
            let mut guard = self.memory.lock().await;
            guard.insert(cache_key, out.clone());
        }
        out
    }

    async fn batch(&self, texts: &[&str], target: &str) -> Option<Vec<String>> {
        if texts.is_empty() {
            return Some(Vec::new());
        }
        if texts.len() == 1 {
            return self.translate_single(texts[0], target).await.map(|s| vec![s]);
        }
        let payload = build_batch_payload(texts);
        for client_id in ["gtx", "dict-chrome-ex"] {
            let Ok(resp) = self
                .client
                .post(TRANSLATE_ENDPOINT)
                .query(&[
                    ("client", client_id),
                    ("sl", "auto"),
                    ("tl", target),
                    ("dt", "t"),
                ])
                .header(USER_AGENT, "LastWave/1.0")
                .header(ACCEPT, "application/json")
                .form(&[("q", payload.as_str())])
                .send()
                .await
            else {
                continue;
            };
            let Ok(body) = resp.text().await else {
                continue;
            };
            if let Some(parsed) = parse_translate_response(&body, texts.len()) {
                return Some(parsed);
            }
        }
        None
    }

    async fn translate_single(&self, text: &str, target: &str) -> Option<String> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return None;
        }
        let resp = self
            .client
            .post(TRANSLATE_ENDPOINT)
            .query(&[
                ("client", "gtx"),
                ("sl", "auto"),
                ("tl", target),
                ("dt", "t"),
            ])
            .header(USER_AGENT, "LastWave/1.0")
            .header(ACCEPT, "application/json")
            .form(&[("q", trimmed)])
            .send()
            .await
            .ok()?;
        let body = resp.text().await.ok()?;
        let root: Value = serde_json::from_str(&body).ok()?;
        let segments = root.as_array()?.first()?.as_array()?;
        let mut joined = String::new();
        for seg in segments {
            if let Some(part) = seg.as_array().and_then(|a| a.first()).and_then(Value::as_str) {
                joined.push_str(part);
            }
        }
        let clean = joined
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if clean.is_empty() {
            None
        } else {
            Some(clean)
        }
    }
}

fn has_translatable_letters(text: &str) -> bool {
    text.chars().any(char::is_alphabetic)
}

pub fn build_roman_batch_payload(texts: &[&str]) -> String {
    let mut payload = String::new();
    for (i, text) in texts.iter().enumerate() {
        if i > 0 {
            payload.push_str(&format!("\n[{i:04}]\n"));
        }
        payload.push_str(&text.replace('\n', " "));
    }
    payload
}

fn lines_fingerprint_hash(lines: &[String]) -> u64 {
    let mut hasher = DefaultHasher::new();
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            "\n".hash(&mut hasher);
        }
        line.hash(&mut hasher);
    }
    hasher.finish()
}

pub fn build_batch_payload(texts: &[&str]) -> String {
    let mut payload = String::new();
    for (i, text) in texts.iter().enumerate() {
        if i > 0 {
            payload.push('\n');
            payload.push_str(&format!("\u{E000}{i:04}\u{E001}"));
            payload.push('\n');
        }
        payload.push_str(text);
    }
    payload
}

pub fn parse_translate_response(body: &str, expected_count: usize) -> Option<Vec<String>> {
    if body.is_empty() {
        return None;
    }
    let root: Value = serde_json::from_str(body).ok()?;
    let segments = root.as_array()?.first()?.as_array()?;
    let mut joined = String::new();
    for seg in segments {
        if let Some(text) = seg.as_array().and_then(|a| a.first()).and_then(Value::as_str) {
            joined.push_str(text);
        }
    }
    let parts: Vec<String> = MARKER_RE
        .split(&joined)
        .map(|s| s.trim().to_string())
        .collect();
    if parts.len() != expected_count || parts.iter().all(|s| s.is_empty()) {
        return None;
    }
    Some(parts)
}

/// True when `text` contains non-Latin script characters (Devanagari/Indic, CJK,
/// Japanese Hiragana/Katakana, Korean Hangul, Cyrillic, Arabic/Hebrew, Thai, Greek, etc.).
pub fn needs_romanization(text: &str) -> bool {
    text.chars().any(|ch| {
        let u = ch as u32;
        (0x0370..=0x03FF).contains(&u) // Greek
            || (0x0400..=0x052F).contains(&u) // Cyrillic
            || (0x0530..=0x08FF).contains(&u) // Armenian, Hebrew, Arabic, Syriac
            || (0x0900..=0x0DFF).contains(&u) // Devanagari, Bengali, Gurmukhi, Gujarati, Tamil, Telugu, Kannada, Malayalam
            || (0x0E00..=0x109F).contains(&u) // Thai, Lao, Tibetan, Myanmar
            || (0x10A0..=0x10FF).contains(&u) // Georgian
            || (0x1100..=0x11FF).contains(&u) // Hangul Jamo
            || (0x1780..=0x17FF).contains(&u) // Khmer
            || (0x3040..=0x30FF).contains(&u) // Hiragana & Katakana
            || (0x3400..=0x9FFF).contains(&u) // CJK Unified Ideographs
            || (0xAC00..=0xD7AF).contains(&u) // Korean Hangul Syllables
            || (0xF900..=0xFAFF).contains(&u) // CJK Compatibility Ideographs
    })
}

/// Extracts source phonetic transliteration (`dt=rm`) from Google `translate_a/single`.
pub fn parse_romanize_response(body: &str) -> Option<String> {
    if body.is_empty() {
        return None;
    }
    let root: Value = serde_json::from_str(body).ok()?;
    let segments = root.as_array()?.first()?.as_array()?;
    let mut romaji = String::new();
    for seg in segments {
        let Some(arr) = seg.as_array() else {
            continue;
        };
        // Source-text transliteration lives at index 3 (or index 2 on compact responses)
        // in the trailing metadata tuple where `arr[0]` is null.
        if arr.first().is_some_and(Value::is_null) {
            if let Some(src_rm) = arr
                .get(3)
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .or_else(|| {
                    arr.get(2)
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                })
            {
                romaji.push_str(src_rm);
            }
        }
    }
    if romaji.trim().is_empty() {
        None
    } else {
        Some(romaji)
    }
}

/// Builds the provider key from the open track. `None` when translation is off.
pub fn lyrics_translation_key(
    track_key: &str,
    target: &str,
    lines: &[String],
) -> Option<LyricsTranslationKey> {
    if target == "off"
        || !LYRICS_TRANSLATION_OPTIONS
            .iter()
            .any(|(code, _)| *code == target)
    {
        return None;
    }
    Some(LyricsTranslationKey {
        track_key: track_key.to_string(),
        target: target.to_string(),
        fingerprint: lines.join("\n"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_payload_and_response_parsing() {
        let payload = build_batch_payload(&["Hello world", "Good night"]);
        assert!(payload.contains("\u{E000}0001\u{E001}"));

        let fake_json = format!(
            r#"[[["Hola mundo\n\uE0000001\uE001\nBuenas noches", "src", null, null, 1]]]"#
        );
        let parts = parse_translate_response(&fake_json, 2).unwrap();
        assert_eq!(parts, vec!["Hola mundo", "Buenas noches"]);

        assert!(parse_translate_response(&fake_json, 3).is_none());
        assert!(parse_translate_response("", 1).is_none());
    }

    #[test]
    fn translation_key_validates_target_option() {
        let lines = vec!["Line 1".to_string()];
        assert!(lyrics_translation_key("k", "off", &lines).is_none());
        assert!(lyrics_translation_key("k", "xx", &lines).is_none());
        let key = lyrics_translation_key("k", "es", &lines).unwrap();
        assert_eq!(key.target, "es");
        assert_eq!(key.fingerprint, "Line 1");
    }

    #[test]
    fn roman_batch_marker_split_preserves_lines() {
        let payload = build_roman_batch_payload(&["こんにちは世界", "ありがとう"]);
        assert!(payload.contains("[0001]"));
        let fake_rm = r#"[[["hello\n","こんにちは世界\n"],["[0001]\n","[0001]\n"],["thanks","ありがとう"],[null,null,null,"Kon'nichiwa sekai [0001] arigatō"]]]"#;
        let raw = parse_romanize_response(fake_rm).unwrap();
        let parts: Vec<String> = ROMAN_MARKER_RE
            .split(&raw)
            .map(|s| s.trim().to_string())
            .collect();
        assert_eq!(parts, vec!["Kon'nichiwa sekai", "arigatō"]);
    }
}
