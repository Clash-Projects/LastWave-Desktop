use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use futures_util::future::join_all;
use futures_util::stream::{self, StreamExt};
use regex::Regex;
use reqwest::header::{ACCEPT, ORIGIN, REFERER, USER_AGENT};
use reqwest::{Client, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::Mutex;

use crate::extractor::http_client::{HttpClientConfig, HttpClientFactory};
use crate::storage::diagnostics_log::DiagnosticsLog;
use crate::storage::prefs::LYRICS_TRANSLATION_OPTIONS;

const TRANSLATE_ENDPOINT: &str = "https://translate.googleapis.com/translate_a/single";
const CLIENTS5_TRANSLATE_ENDPOINT: &str = "https://clients5.google.com/translate_a/t";
const BING_ORIGIN: &str = "https://www.bing.com";
const BING_TRANSLATOR_URL: &str = "https://www.bing.com/translator";
const BING_TRANSLATE_ENDPOINT: &str = "https://www.bing.com/ttranslatev3";
const BING_TRANSLITERATE_ENDPOINT: &str = "https://www.bing.com/ttransliteratev3";
const MYMEMORY_ENDPOINT: &str = "https://api.mymemory.translated.net/get";
const BROWSER_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

const MAX_BATCH_CHARS: usize = 1600;
const MAX_BATCH_LINES: usize = 25;
// Bing `ttransliteratev3` enforces a tight ~500 char cap per call (`statusCode: 400`).
const MAX_ROMAN_BATCH_CHARS: usize = 400;
const MAX_ROMAN_BATCH_LINES: usize = 10;
const MAX_BING_TRANSLATE_CHARS: usize = 850;
const MAX_BING_TRANSLATE_LINES: usize = 12;
const BATCH_CONCURRENCY: usize = 5;
const FALLBACK_CONCURRENCY: usize = 6;
const BING_SESSION_TTL: Duration = Duration::from_secs(480);
const GOOGLE_COOLDOWN: Duration = Duration::from_secs(300);

static MARKER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new("\u{E000}[^\u{E001}]*\u{E001}").expect("valid marker regex"));
static ROMAN_MARKER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\[\s*\d{4}\s*\]").expect("valid roman marker regex"));
static BING_IG_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"IG:"([A-F0-9]+)""#).expect("valid bing IG regex"));
static BING_IID_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"data-iid="([^"]+)""#).expect("valid bing IID regex"));
static BING_HELPER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"var params_AbusePreventionHelper\s*=\s*\[(\d+),"([^"]+)""#)
        .expect("valid bing helper regex")
});

#[derive(Debug, Clone)]
struct BingSession {
    ig: String,
    iid: String,
    key: String,
    token: String,
    counter: u64,
    gen: u64,
    fetched_at: Instant,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum BingOutcome {
    Ok(Vec<String>),
    LineMismatch,
    Failed,
}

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
    bing_session: Mutex<Option<BingSession>>,
    bing_gen: Mutex<u64>,
    google_blocked_until: Mutex<Option<Instant>>,
    google_c5_blocked_until: Mutex<Option<Instant>>,
}

impl Default for LyricsTranslator {
    fn default() -> Self {
        Self::new()
    }
}

impl LyricsTranslator {
    pub fn new() -> Self {
        let config = HttpClientConfig {
            cookie_store: true,
            connect_timeout: Duration::from_secs(5),
            request_timeout: Duration::from_secs(8),
            ..Default::default()
        };
        let client = HttpClientFactory::create_with(&config)
            .or_else(|_| Client::builder().cookie_store(true).build())
            .unwrap_or_else(|_| Client::new());
        Self::with_client(client)
    }

    pub fn with_client(client: Client) -> Self {
        Self {
            client,
            memory: Mutex::new(HashMap::new()),
            roman_memory: Mutex::new(HashMap::new()),
            bing_session: Mutex::new(None),
            bing_gen: Mutex::new(0),
            google_blocked_until: Mutex::new(None),
            google_c5_blocked_until: Mutex::new(None),
        }
    }

    async fn google_is_blocked(&self) -> bool {
        let guard = self.google_blocked_until.lock().await;
        guard.is_some_and(|until| Instant::now() < until)
    }

    async fn mark_google_blocked(&self, status: StatusCode) {
        if status == StatusCode::TOO_MANY_REQUESTS || status == StatusCode::FORBIDDEN {
            let mut guard = self.google_blocked_until.lock().await;
            let already = guard.is_some_and(|until| Instant::now() < until);
            *guard = Some(Instant::now() + GOOGLE_COOLDOWN);
            if !already {
                DiagnosticsLog::info(&format!(
                    "lyrics translator: Google returned HTTP {}; cooling down for {}s",
                    status.as_u16(),
                    GOOGLE_COOLDOWN.as_secs()
                ));
            }
        }
    }

    async fn google_c5_is_blocked(&self) -> bool {
        let guard = self.google_c5_blocked_until.lock().await;
        guard.is_some_and(|until| Instant::now() < until)
    }

    async fn mark_google_c5_blocked(&self, status: StatusCode) {
        if status == StatusCode::TOO_MANY_REQUESTS || status == StatusCode::FORBIDDEN {
            let mut guard = self.google_c5_blocked_until.lock().await;
            *guard = Some(Instant::now() + GOOGLE_COOLDOWN);
        }
    }

    async fn next_bing_session(
        &self,
        refresh_if_gen: Option<u64>,
    ) -> Option<(String, String, String, String, u64, u64)> {
        let mut guard = self.bing_session.lock().await;
        if let Some(sess) = guard.as_mut() {
            let stale = refresh_if_gen == Some(sess.gen);
            if !stale && sess.fetched_at.elapsed() < BING_SESSION_TTL {
                sess.counter = sess.counter.saturating_add(1);
                return Some((
                    sess.ig.clone(),
                    sess.iid.clone(),
                    sess.key.clone(),
                    sess.token.clone(),
                    sess.counter,
                    sess.gen,
                ));
            }
        }

        let resp = self
            .client
            .get(BING_TRANSLATOR_URL)
            .header(USER_AGENT, BROWSER_UA)
            .header(ACCEPT, "text/html,application/xhtml+xml,*/*")
            .send()
            .await;

        let resp = match resp {
            Ok(r) if r.status().is_success() => r,
            Ok(r) => {
                DiagnosticsLog::info(&format!(
                    "lyrics translator: Bing auth page HTTP {}",
                    r.status().as_u16()
                ));
                return None;
            }
            Err(err) => {
                DiagnosticsLog::info(&format!("lyrics translator: Bing auth error: {err}"));
                return None;
            }
        };

        let html = resp.text().await.ok()?;
        let ig = BING_IG_RE.captures(&html)?.get(1)?.as_str().to_string();
        let iid = BING_IID_RE.captures(&html)?.get(1)?.as_str().to_string();
        let helper = BING_HELPER_RE.captures(&html)?;
        let key = helper.get(1)?.as_str().to_string();
        let token = helper.get(2)?.as_str().to_string();

        let next_gen = {
            let mut g = self.bing_gen.lock().await;
            *g = g.saturating_add(1);
            *g
        };

        let sess = BingSession {
            ig: ig.clone(),
            iid: iid.clone(),
            key: key.clone(),
            token: token.clone(),
            counter: 1,
            gen: next_gen,
            fetched_at: Instant::now(),
        };
        *guard = Some(sess);
        Some((ig, iid, key, token, 1, next_gen))
    }

    async fn invalidate_bing_session(&self, failed_gen: u64) {
        let mut guard = self.bing_session.lock().await;
        if guard.as_ref().is_some_and(|s| s.gen == failed_gen) {
            *guard = None;
        }
    }

    /// Phonetic romanisation for lines containing non-Latin scripts
    /// (Devanagari/Indic, CJK, Japanese Kana/Kanji, Hangul, Cyrillic, Arabic, Thai, Greek, Hebrew).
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

        let track_has_kana = lines.iter().any(|l| has_japanese_kana(l));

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
            cap_memory(&mut guard);
            guard.insert(cache_key, out.clone());
            return out;
        }

        let mut unique_resolved: Vec<Option<String>> = vec![None; unique_texts.len()];

        // 1. Offline pure-Rust Hangul romanisation immediately resolves Korean lines (0ms, no network).
        let mut remaining_indices: Vec<usize> = Vec::new();
        for (uidx, text) in unique_texts.iter().enumerate() {
            if is_hangul_dominant(text) {
                let rom = romanize_hangul(text);
                if !rom.is_empty() && !rom.eq_ignore_ascii_case(text) {
                    unique_resolved[uidx] = Some(rom);
                    continue;
                }
            }
            remaining_indices.push(uidx);
        }

        // 2. Group remaining lines by script for concurrent Bing `ttransliteratev3` batches.
        let mut by_script: HashMap<(&'static str, &'static str), Vec<usize>> = HashMap::new();
        let mut unmapped_indices: Vec<usize> = Vec::new();
        for uidx in remaining_indices {
            if let Some(pair) = detect_bing_script(&unique_texts[uidx], track_has_kana) {
                by_script.entry(pair).or_default().push(uidx);
            } else {
                unmapped_indices.push(uidx);
            }
        }

        if !by_script.is_empty() {
            // Warm Bing cookie/token session once before fanning out concurrent batches.
            let _ = self.next_bing_session(None).await;

            let mut jobs: Vec<(&'static str, &'static str, Vec<usize>, Vec<String>)> = Vec::new();
            for ((lang, script), indices) in by_script {
                let mut start = 0;
                while start < indices.len() {
                    let mut end = start;
                    let mut length = 0usize;
                    while end < indices.len() && (end - start) < MAX_ROMAN_BATCH_LINES {
                        let added = unique_texts[indices[end]].chars().count() + 1;
                        if end > start && length + added > MAX_ROMAN_BATCH_CHARS {
                            break;
                        }
                        length += added;
                        end += 1;
                    }
                    let batch_indices = indices[start..end].to_vec();
                    let batch_texts = batch_indices
                        .iter()
                        .map(|&uidx| unique_texts[uidx].clone())
                        .collect();
                    jobs.push((lang, script, batch_indices, batch_texts));
                    start = end;
                }
            }

            for group in jobs.chunks(BATCH_CONCURRENCY) {
                let futs = group
                    .iter()
                    .map(|(lang, script, batch_indices, batch_texts)| async move {
                        let refs: Vec<&str> = batch_texts.iter().map(String::as_str).collect();
                        let resolved = self.romanize_bing_or_fallback(lang, script, &refs).await;
                        (batch_indices.as_slice(), resolved)
                    });
                for (batch_indices, resolved) in join_all(futs).await {
                    for (offset, val) in resolved.into_iter().enumerate() {
                        if let Some(raw) = val {
                            let uidx = batch_indices[offset];
                            let clean = raw.trim();
                            if !clean.is_empty() && !clean.eq_ignore_ascii_case(&unique_texts[uidx]) {
                                unique_resolved[uidx] = Some(clean.to_string());
                            }
                        }
                    }
                }
            }
        }

        // 3. Fallback concurrently for any unmapped/unresolved lines (Google dt=rm -> offline script map).
        let fallback_needed: Vec<usize> = unique_resolved
            .iter()
            .enumerate()
            .filter_map(|(uidx, val)| {
                if val.is_none() && (unmapped_indices.contains(&uidx) || needs_romanization(&unique_texts[uidx])) {
                    Some(uidx)
                } else {
                    None
                }
            })
            .collect();

        if !fallback_needed.is_empty() {
            let fallback_inputs: Vec<(usize, String)> = fallback_needed
                .into_iter()
                .map(|uidx| (uidx, unique_texts[uidx].clone()))
                .collect();
            let resolved_fb: Vec<(usize, Option<String>)> = stream::iter(fallback_inputs)
                .map(|(uidx, text)| async move {
                    let rom = self.romanize_fallback_single(&text).await;
                    (uidx, rom)
                })
                .buffer_unordered(FALLBACK_CONCURRENCY)
                .collect()
                .await;
            for (uidx, rom_opt) in resolved_fb {
                if let Some(rom) = rom_opt {
                    if !rom.eq_ignore_ascii_case(&unique_texts[uidx]) {
                        unique_resolved[uidx] = Some(rom);
                    }
                }
            }
        }

        for (slot_idx, uidx) in slot_to_unique {
            out[slot_idx] = unique_resolved[uidx].clone();
        }

        if out.iter().any(Option::is_some) {
            let mut guard = self.roman_memory.lock().await;
            cap_memory(&mut guard);
            guard.insert(cache_key, out.clone());
        }
        out
    }

    async fn romanize_bing_or_fallback(
        &self,
        lang: &str,
        script: &str,
        texts: &[&str],
    ) -> Vec<Option<String>> {
        match self.bing_transliterate_batch(lang, script, texts).await {
            BingOutcome::Ok(parts) => {
                return parts
                    .into_iter()
                    .map(|s| {
                        let t = s.trim();
                        if t.is_empty() {
                            None
                        } else {
                            Some(t.to_string())
                        }
                    })
                    .collect();
            }
            BingOutcome::LineMismatch if texts.len() > 1 => {
                let mid = texts.len() / 2;
                let (left, right) = tokio::join!(
                    Box::pin(self.romanize_bing_or_fallback(lang, script, &texts[..mid])),
                    Box::pin(self.romanize_bing_or_fallback(lang, script, &texts[mid..])),
                );
                return left.into_iter().chain(right).collect();
            }
            BingOutcome::LineMismatch | BingOutcome::Failed => {}
        }

        // Batch transport/auth failed or single line couldn't use Bing: resolve concurrently cleanly.
        let owned: Vec<(usize, String)> = texts
            .iter()
            .enumerate()
            .map(|(i, s)| (i, (*s).to_string()))
            .collect();
        let pairs: Vec<(usize, Option<String>)> = stream::iter(owned)
            .map(|(i, text)| async move {
                let rom = self.romanize_fallback_single(&text).await;
                (i, rom)
            })
            .buffer_unordered(FALLBACK_CONCURRENCY)
            .collect()
            .await;
        let mut out = vec![None; texts.len()];
        for (i, val) in pairs {
            out[i] = val;
        }
        out
    }

    async fn bing_transliterate_batch(
        &self,
        lang: &str,
        script: &str,
        texts: &[&str],
    ) -> BingOutcome {
        if texts.is_empty() {
            return BingOutcome::Ok(Vec::new());
        }
        let joined = texts
            .iter()
            .map(|t| t.replace(['\r', '\n'], " ").trim().to_string())
            .collect::<Vec<_>>()
            .join("\n");

        let mut failed_gen: Option<u64> = None;
        for _attempt in 0..2 {
            let Some((ig, iid, key, token, counter, gen)) =
                self.next_bing_session(failed_gen).await
            else {
                return BingOutcome::Failed;
            };
            let url = format!("{BING_TRANSLITERATE_ENDPOINT}?isVertical=1&&IG={ig}&IID={iid}.{counter}");
            let resp = self
                .client
                .post(&url)
                .header(USER_AGENT, BROWSER_UA)
                .header(ORIGIN, BING_ORIGIN)
                .header(REFERER, BING_TRANSLATOR_URL)
                .header(ACCEPT, "application/json, */*")
                .form(&[
                    ("fromLang", lang),
                    ("fromScript", script),
                    ("toScript", "Latn"),
                    ("text", joined.as_str()),
                    ("token", token.as_str()),
                    ("key", key.as_str()),
                ])
                .send()
                .await;

            let Ok(resp) = resp else {
                self.invalidate_bing_session(gen).await;
                failed_gen = Some(gen);
                continue;
            };
            if !resp.status().is_success() {
                self.invalidate_bing_session(gen).await;
                failed_gen = Some(gen);
                continue;
            }
            let Ok(body) = resp.text().await else {
                return BingOutcome::Failed;
            };
            if let Some(parts) = parse_bing_transliterate_response(&body, texts.len()) {
                return BingOutcome::Ok(parts);
            }
            // Retry with fresh token if Bing returned an expired-session payload;
            // otherwise treat as newline mismatch rather than hammering Bing auth.
            if body.contains("\"statusCode\":401") || body.contains("ShowDetailedMessage") {
                self.invalidate_bing_session(gen).await;
                failed_gen = Some(gen);
                continue;
            }
            if body.contains("\"statusCode\"") {
                return BingOutcome::Failed;
            }
            return BingOutcome::LineMismatch;
        }
        BingOutcome::Failed
    }

    async fn romanize_fallback_single(&self, text: &str) -> Option<String> {
        if let Some(google) = self.romanize_single(text).await {
            return Some(google);
        }
        romanize_offline_fallback(text)
    }

    async fn romanize_single(&self, text: &str) -> Option<String> {
        if text.is_empty() || self.google_is_blocked().await {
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
        if self.google_is_blocked().await {
            return None;
        }
        let resp = self
            .client
            .get(TRANSLATE_ENDPOINT)
            .query(&[
                ("client", "gtx"),
                ("sl", "auto"),
                ("tl", "en"),
                ("dt", "t"),
                ("dt", "rm"),
                ("q", query),
            ])
            .header(USER_AGENT, BROWSER_UA)
            .header(ACCEPT, "application/json")
            .send()
            .await
            .ok()?;

        if !resp.status().is_success() {
            self.mark_google_blocked(resp.status()).await;
            return None;
        }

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
        let mut jobs: Vec<(usize, Vec<String>)> = Vec::new();
        let mut start = 0;
        while start < unique_texts.len() {
            let mut end = start;
            let mut length = 0usize;
            while end < unique_texts.len() && (end - start) < MAX_BATCH_LINES {
                let added = unique_texts[end].chars().count() + 8;
                if end > start && length + added > MAX_BATCH_CHARS {
                    break;
                }
                length += added;
                end += 1;
            }
            jobs.push((start, unique_texts[start..end].to_vec()));
            start = end;
        }

        let batch_results: Vec<(usize, Vec<Option<String>>)> = stream::iter(jobs)
            .map(|(batch_start, chunk)| async move {
                let refs: Vec<&str> = chunk.iter().map(String::as_str).collect();
                let resolved = self.translate_chunk_fast(&refs, target).await;
                (batch_start, resolved)
            })
            .buffer_unordered(BATCH_CONCURRENCY)
            .collect()
            .await;

        for (batch_start, items) in batch_results {
            for (offset, opt_raw) in items.into_iter().enumerate() {
                if let Some(raw) = opt_raw {
                    let uidx = batch_start + offset;
                    let text = raw.trim();
                    let original = unique_texts[uidx].as_str();
                    if !text.is_empty() && !text.eq_ignore_ascii_case(original) {
                        unique_resolved[uidx] = Some(text.to_string());
                    }
                }
            }
        }

        for (slot_idx, uidx) in slot_to_unique {
            out[slot_idx] = unique_resolved[uidx].clone();
        }

        if out.iter().any(Option::is_some) {
            let mut guard = self.memory.lock().await;
            cap_memory(&mut guard);
            guard.insert(cache_key, out.clone());
        } else {
            DiagnosticsLog::info(&format!(
                "lyrics translator: translate returned 0 lines for track={track_key} target={target}"
            ));
        }
        out
    }

    async fn translate_chunk_fast(&self, batch_inputs: &[&str], target: &str) -> Vec<Option<String>> {
        if let Some(parts) = self.clients5_google_batch(batch_inputs, target).await {
            return parts.into_iter().map(Some).collect();
        }
        if let Some(parts) = self.google_batch(batch_inputs, target).await {
            return parts.into_iter().map(Some).collect();
        }

        // Fallback to Bing `ttranslatev3` in bounded sub-chunks (`MAX_BING_TRANSLATE_LINES`),
        // preserving partial successes so one line failure never discards 24 good lines.
        let mut results: Vec<Option<String>> = vec![None; batch_inputs.len()];
        let mut sub_start = 0;
        while sub_start < batch_inputs.len() {
            let mut sub_end = sub_start;
            let mut sub_chars = 0usize;
            while sub_end < batch_inputs.len() && (sub_end - sub_start) < MAX_BING_TRANSLATE_LINES {
                let added = batch_inputs[sub_end].chars().count() + 2;
                if sub_end > sub_start && sub_chars + added > MAX_BING_TRANSLATE_CHARS {
                    break;
                }
                sub_chars += added;
                sub_end += 1;
            }
            let partial = self
                .bing_translate_batch_partial(&batch_inputs[sub_start..sub_end], target)
                .await;
            for (offset, val) in partial.into_iter().enumerate() {
                results[sub_start + offset] = val;
            }
            sub_start = sub_end;
        }

        let missing: Vec<(usize, String, String)> = results
            .iter()
            .enumerate()
            .filter_map(|(i, val)| {
                if val.is_none() {
                    Some((i, batch_inputs[i].to_string(), target.to_string()))
                } else {
                    None
                }
            })
            .collect();

        if !missing.is_empty() {
            let pairs: Vec<(usize, Option<String>)> = stream::iter(missing)
                .map(|(offset, text, tgt)| async move {
                    (offset, self.translate_fallback_single(&text, &tgt).await)
                })
                .buffer_unordered(FALLBACK_CONCURRENCY)
                .collect()
                .await;
            for (offset, val) in pairs {
                if val.is_some() {
                    results[offset] = val;
                }
            }
        }
        results
    }

    async fn bing_translate_batch_partial(
        &self,
        texts: &[&str],
        target: &str,
    ) -> Vec<Option<String>> {
        match self.bing_translate_batch(texts, target).await {
            BingOutcome::Ok(parts) => parts.into_iter().map(Some).collect(),
            BingOutcome::LineMismatch if texts.len() > 1 => {
                let mid = texts.len() / 2;
                let (left, right) = tokio::join!(
                    Box::pin(self.bing_translate_batch_partial(&texts[..mid], target)),
                    Box::pin(self.bing_translate_batch_partial(&texts[mid..], target)),
                );
                left.into_iter().chain(right).collect()
            }
            BingOutcome::LineMismatch | BingOutcome::Failed => vec![None; texts.len()],
        }
    }

    async fn bing_translate_batch(&self, texts: &[&str], target: &str) -> BingOutcome {
        if texts.is_empty() {
            return BingOutcome::Ok(Vec::new());
        }
        let joined = texts
            .iter()
            .map(|t| t.replace(['\r', '\n'], " ").trim().to_string())
            .collect::<Vec<_>>()
            .join("\n");

        let mut failed_gen: Option<u64> = None;
        for _attempt in 0..2 {
            let Some((ig, iid, key, token, counter, gen)) =
                self.next_bing_session(failed_gen).await
            else {
                return BingOutcome::Failed;
            };
            let url = format!("{BING_TRANSLATE_ENDPOINT}?isVertical=1&&IG={ig}&IID={iid}.{counter}");
            let resp = self
                .client
                .post(&url)
                .header(USER_AGENT, BROWSER_UA)
                .header(ORIGIN, BING_ORIGIN)
                .header(REFERER, BING_TRANSLATOR_URL)
                .header(ACCEPT, "application/json, */*")
                .form(&[
                    ("fromLang", "auto-detect"),
                    ("text", joined.as_str()),
                    ("to", target),
                    ("token", token.as_str()),
                    ("key", key.as_str()),
                ])
                .send()
                .await;

            let Ok(resp) = resp else {
                self.invalidate_bing_session(gen).await;
                failed_gen = Some(gen);
                continue;
            };
            if !resp.status().is_success() {
                self.invalidate_bing_session(gen).await;
                failed_gen = Some(gen);
                continue;
            }
            let Ok(body) = resp.text().await else {
                return BingOutcome::Failed;
            };
            if let Some(parts) = parse_bing_translate_response(&body, texts.len()) {
                return BingOutcome::Ok(parts);
            }
            if body.contains("\"statusCode\":401") || body.contains("ShowDetailedMessage") {
                self.invalidate_bing_session(gen).await;
                failed_gen = Some(gen);
                continue;
            }
            if body.contains("\"statusCode\"") {
                return BingOutcome::Failed;
            }
            return BingOutcome::LineMismatch;
        }
        BingOutcome::Failed
    }

    async fn clients5_google_batch(&self, texts: &[&str], target: &str) -> Option<Vec<String>> {
        if texts.is_empty() {
            return Some(Vec::new());
        }
        if self.google_c5_is_blocked().await {
            return None;
        }
        let payload = build_batch_payload(texts);
        let Ok(resp) = self
            .client
            .post(CLIENTS5_TRANSLATE_ENDPOINT)
            .query(&[
                ("client", "dict-chrome-ex"),
                ("sl", "auto"),
                ("tl", target),
            ])
            .header(USER_AGENT, BROWSER_UA)
            .header(ACCEPT, "application/json")
            .form(&[("q", payload.as_str())])
            .send()
            .await
        else {
            return None;
        };
        if !resp.status().is_success() {
            self.mark_google_c5_blocked(resp.status()).await;
            return None;
        }
        let body = resp.text().await.ok()?;
        parse_clients5_translate_response(&body, texts.len())
    }

    async fn google_batch(&self, texts: &[&str], target: &str) -> Option<Vec<String>> {
        if texts.is_empty() {
            return Some(Vec::new());
        }
        if self.google_is_blocked().await {
            return None;
        }
        if texts.len() == 1 {
            return self.translate_single_google(texts[0], target).await.map(|s| vec![s]);
        }
        let payload = build_batch_payload(texts);
        for client_id in ["gtx", "dict-chrome-ex"] {
            if self.google_is_blocked().await {
                return None;
            }
            let Ok(resp) = self
                .client
                .post(TRANSLATE_ENDPOINT)
                .query(&[
                    ("client", client_id),
                    ("sl", "auto"),
                    ("tl", target),
                    ("dt", "t"),
                ])
                .header(USER_AGENT, BROWSER_UA)
                .header(ACCEPT, "application/json")
                .form(&[("q", payload.as_str())])
                .send()
                .await
            else {
                continue;
            };
            if !resp.status().is_success() {
                self.mark_google_blocked(resp.status()).await;
                continue;
            }
            let Ok(body) = resp.text().await else {
                continue;
            };
            if let Some(parsed) = parse_translate_response(&body, texts.len()) {
                return Some(parsed);
            }
        }
        None
    }

    async fn translate_fallback_single(&self, text: &str, target: &str) -> Option<String> {
        if let Some(s) = self.translate_single_google(text, target).await {
            return Some(s);
        }
        self.translate_single_mymemory(text, target).await
    }

    async fn translate_single_google(&self, text: &str, target: &str) -> Option<String> {
        let trimmed = text.trim();
        if trimmed.is_empty() || self.google_is_blocked().await {
            return None;
        }
        let resp = self
            .client
            .get(TRANSLATE_ENDPOINT)
            .query(&[
                ("client", "gtx"),
                ("sl", "auto"),
                ("tl", target),
                ("dt", "t"),
                ("q", trimmed),
            ])
            .header(USER_AGENT, BROWSER_UA)
            .header(ACCEPT, "application/json")
            .send()
            .await
            .ok()?;
        if !resp.status().is_success() {
            self.mark_google_blocked(resp.status()).await;
            return None;
        }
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

    async fn translate_single_mymemory(&self, text: &str, target: &str) -> Option<String> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return None;
        }
        let langpair = format!("Autodetect|{target}");
        let resp = self
            .client
            .get(MYMEMORY_ENDPOINT)
            .query(&[("q", trimmed), ("langpair", langpair.as_str())])
            .header(USER_AGENT, BROWSER_UA)
            .header(ACCEPT, "application/json")
            .send()
            .await
            .ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let body = resp.text().await.ok()?;
        let root: Value = serde_json::from_str(&body).ok()?;
        if root.get("quotaFinished").and_then(Value::as_bool) == Some(true) {
            return None;
        }
        if root.get("responseStatus").and_then(Value::as_i64) != Some(200) {
            return None;
        }
        let translated = root
            .get("responseData")
            .and_then(|d| d.get("translatedText"))
            .and_then(Value::as_str)?
            .trim()
            .to_string();
        if translated.is_empty() {
            None
        } else {
            Some(translated)
        }
    }
}

pub fn parse_bing_translate_response(body: &str, expected_count: usize) -> Option<Vec<String>> {
    let root: Value = serde_json::from_str(body).ok()?;
    let text = root
        .as_array()?
        .first()?
        .get("translations")?
        .as_array()?
        .first()?
        .get("text")?
        .as_str()?;
    if expected_count == 1 {
        let single = text
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        return if single.is_empty() { None } else { Some(vec![single]) };
    }
    let parts: Vec<String> = text.split('\n').map(|s| s.trim().to_string()).collect();
    if parts.len() != expected_count || parts.iter().all(|s| s.is_empty()) {
        return None;
    }
    Some(parts)
}

pub fn parse_bing_transliterate_response(body: &str, expected_count: usize) -> Option<Vec<String>> {
    let root: Value = serde_json::from_str(body).ok()?;
    let text = root
        .as_array()
        .and_then(|arr| arr.first())
        .and_then(|v| v.get("text"))
        .or_else(|| root.get("text"))
        .and_then(Value::as_str)?;
    if expected_count == 1 {
        let single = text
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        return if single.is_empty() { None } else { Some(vec![single]) };
    }
    let parts: Vec<String> = text.split('\n').map(|s| s.trim().to_string()).collect();
    if parts.len() != expected_count || parts.iter().all(|s| s.is_empty()) {
        return None;
    }
    Some(parts)
}

fn has_japanese_kana(text: &str) -> bool {
    text.chars()
        .any(|c| (0x3040..=0x30FF).contains(&(c as u32)))
}

fn is_hangul_dominant(text: &str) -> bool {
    let mut hangul = 0usize;
    let mut other_non_latin = 0usize;
    for c in text.chars() {
        let u = c as u32;
        if (0xAC00..=0xD7AF).contains(&u) || (0x1100..=0x11FF).contains(&u) {
            hangul += 1;
        } else if needs_romanization_char(c) {
            other_non_latin += 1;
        }
    }
    hangul > 0 && hangul >= other_non_latin
}

fn detect_bing_script(text: &str, track_has_kana: bool) -> Option<(&'static str, &'static str)> {
    let mut has_cjk = false;
    for ch in text.chars() {
        let u = ch as u32;
        if (0x0900..=0x097F).contains(&u) {
            return Some(("hi", "Deva"));
        }
        if (0x0A00..=0x0A7F).contains(&u) {
            return Some(("pa", "Guru"));
        }
        if (0x0980..=0x09FF).contains(&u) {
            return Some(("bn", "Beng"));
        }
        if (0x0A80..=0x0AFF).contains(&u) {
            return Some(("gu", "Gujr"));
        }
        if (0x0B80..=0x0BFF).contains(&u) {
            return Some(("ta", "Taml"));
        }
        if (0x0C00..=0x0C7F).contains(&u) {
            return Some(("te", "Telu"));
        }
        if (0x0C80..=0x0CFF).contains(&u) {
            return Some(("kn", "Knda"));
        }
        if (0x0D00..=0x0D7F).contains(&u) {
            return Some(("ml", "Mlym"));
        }
        if (0x3040..=0x30FF).contains(&u) {
            return Some(("ja", "Jpan"));
        }
        if (0x0600..=0x06FF).contains(&u) {
            return Some(("ar", "Arab"));
        }
        if (0x0400..=0x052F).contains(&u) {
            return Some(("ru", "Cyrl"));
        }
        if (0x0E00..=0x0E7F).contains(&u) {
            return Some(("th", "Thai"));
        }
        if (0x0370..=0x03FF).contains(&u) {
            return Some(("el", "Grek"));
        }
        if (0x0590..=0x05FF).contains(&u) {
            return Some(("he", "Hebr"));
        }
        if (0x3400..=0x9FFF).contains(&u) || (0xF900..=0xFAFF).contains(&u) {
            has_cjk = true;
        }
    }
    if has_cjk {
        if track_has_kana {
            Some(("ja", "Jpan"))
        } else {
            Some(("zh-Hans", "Hans"))
        }
    } else {
        None
    }
}

/// Offline Revised Romanization for Korean Hangul syllables (`0xAC00..=0xD7A3`).
pub fn romanize_hangul(text: &str) -> String {
    const INITIALS: [&str; 19] = [
        "g", "kk", "n", "d", "tt", "r", "m", "b", "pp", "s", "ss", "", "j", "jj", "ch", "k", "t",
        "p", "h",
    ];
    const MEDIALS: [&str; 21] = [
        "a", "ae", "ya", "yae", "eo", "e", "yeo", "ye", "o", "wa", "wae", "oe", "yo", "u", "wo",
        "we", "wi", "yu", "eu", "ui", "i",
    ];
    const FINALS: [&str; 28] = [
        "", "k", "k", "k", "n", "n", "n", "t", "l", "k", "m", "l", "l", "l", "p", "l", "m", "p",
        "p", "t", "t", "ng", "t", "t", "k", "t", "p", "t",
    ];

    let mut out = String::with_capacity(text.len() * 2);
    for ch in text.chars() {
        let u = ch as u32;
        if (0xAC00..=0xD7A3).contains(&u) {
            let s_idx = (u - 0xAC00) as usize;
            let init = s_idx / (21 * 28);
            let med = (s_idx % (21 * 28)) / 28;
            let fin = s_idx % 28;
            out.push_str(INITIALS[init]);
            out.push_str(MEDIALS[med]);
            out.push_str(FINALS[fin]);
        } else {
            out.push(ch);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn romanize_offline_fallback(text: &str) -> Option<String> {
    if is_hangul_dominant(text) {
        let r = romanize_hangul(text);
        if !r.is_empty() {
            return Some(r);
        }
    }
    let mut out = String::with_capacity(text.len() * 2);
    let mut converted = false;
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        let u = ch as u32;
        if (0x0400..=0x04FF).contains(&u) {
            if let Some(lat) = cyrillic_char_to_latin(ch) {
                out.push_str(lat);
                converted = true;
                i += 1;
                continue;
            }
        } else if (0x3040..=0x30FF).contains(&u) {
            let next = chars.get(i + 1).copied();
            if let Some((rom, consumed)) = kana_to_romaji(ch, next) {
                out.push_str(rom);
                converted = true;
                i += consumed;
                continue;
            }
        } else if (0x0900..=0x097F).contains(&u) {
            let next = chars.get(i + 1).copied();
            if let Some((rom, consumed)) = devanagari_to_latin(ch, next) {
                out.push_str(rom);
                converted = true;
                i += consumed;
                continue;
            }
        }
        out.push(ch);
        i += 1;
    }
    if converted {
        let clean = out.split_whitespace().collect::<Vec<_>>().join(" ");
        if !clean.is_empty() {
            return Some(clean);
        }
    }
    None
}

pub(crate) fn cyrillic_char_to_latin(ch: char) -> Option<&'static str> {
    Some(match ch {
        'А' => "A", 'а' => "a", 'Б' => "B", 'б' => "b", 'В' => "V", 'в' => "v",
        'Г' => "G", 'г' => "g", 'Д' => "D", 'д' => "d", 'Е' => "E", 'е' => "e",
        'Ё' => "Yo", 'ё' => "yo", 'Ж' => "Zh", 'ж' => "zh", 'З' => "Z", 'з' => "z",
        'И' => "I", 'и' => "i", 'Й' => "Y", 'й' => "y", 'К' => "K", 'к' => "k",
        'Л' => "L", 'л' => "l", 'М' => "M", 'м' => "m", 'Н' => "N", 'н' => "n",
        'О' => "O", 'о' => "o", 'П' => "P", 'п' => "p", 'Р' => "R", 'р' => "r",
        'С' => "S", 'с' => "s", 'Т' => "T", 'т' => "t", 'У' => "U", 'у' => "u",
        'Ф' => "F", 'ф' => "f", 'Х' => "Kh", 'х' => "kh", 'Ц' => "Ts", 'ц' => "ts",
        'Ч' => "Ch", 'ч' => "ch", 'Ш' => "Sh", 'ш' => "sh", 'Щ' => "Shch", 'щ' => "shch",
        'Ъ' | 'ъ' | 'Ь' | 'ь' => "", 'Ы' => "Y", 'ы' => "y", 'Э' => "E", 'э' => "e",
        'Ю' => "Yu", 'ю' => "yu", 'Я' => "Ya", 'я' => "ya",
        _ => return None,
    })
}

fn kana_to_romaji(ch: char, next: Option<char>) -> Option<(&'static str, usize)> {
    // Normalize Katakana to Hiragana range (0x30A1..=0x30F6 -> 0x3041..=0x3096)
    let norm = |c: char| -> char {
        let u = c as u32;
        if (0x30A1..=0x30F6).contains(&u) {
            char::from_u32(u - 0x60).unwrap_or(c)
        } else {
            c
        }
    };
    let c = norm(ch);
    if let Some(n) = next.map(norm) {
        let combo = match (c, n) {
            ('き', 'ゃ') => Some("kya"), ('き', 'ゅ') => Some("kyu"), ('き', 'ょ') => Some("kyo"),
            ('し', 'ゃ') => Some("sha"), ('し', 'ゅ') => Some("shu"), ('し', 'ょ') => Some("sho"),
            ('ち', 'ゃ') => Some("cha"), ('ち', 'ゅ') => Some("chu"), ('ち', 'ょ') => Some("cho"),
            ('に', 'ゃ') => Some("nya"), ('に', 'ゅ') => Some("nyu"), ('に', 'ょ') => Some("nyo"),
            ('ひ', 'ゃ') => Some("hya"), ('ひ', 'ゅ') => Some("hyu"), ('ひ', 'ょ') => Some("hyo"),
            ('み', 'ゃ') => Some("mya"), ('み', 'ゅ') => Some("myu"), ('み', 'ょ') => Some("myo"),
            ('り', 'ゃ') => Some("rya"), ('り', 'ゅ') => Some("ryu"), ('り', 'ょ') => Some("ryo"),
            ('ぎ', 'ゃ') => Some("gya"), ('ぎ', 'ゅ') => Some("gyu"), ('ぎ', 'ょ') => Some("gyo"),
            ('じ', 'ゃ') => Some("ja"),  ('じ', 'ゅ') => Some("ju"),  ('じ', 'ょ') => Some("jo"),
            ('び', 'ゃ') => Some("bya"), ('び', 'ゅ') => Some("byu"), ('び', 'ょ') => Some("byo"),
            ('ぴ', 'ゃ') => Some("pya"), ('ぴ', 'ゅ') => Some("pyu"), ('ぴ', 'ょ') => Some("pyo"),
            _ => None,
        };
        if let Some(r) = combo {
            return Some((r, 2));
        }
    }
    let single = match c {
        'あ' | 'ぁ' => "a", 'い' | 'ぃ' => "i", 'う' | 'ぅ' => "u", 'え' | 'ぇ' => "e", 'お' | 'ぉ' => "o",
        'か' => "ka", 'き' => "ki", 'く' => "ku", 'け' => "ke", 'こ' => "ko",
        'さ' => "sa", 'し' => "shi", 'す' => "su", 'せ' => "se", 'そ' => "so",
        'た' => "ta", 'ち' => "chi", 'つ' => "tsu", 'て' => "te", 'と' => "to",
        'な' => "na", 'に' => "ni", 'ぬ' => "nu", 'ね' => "ne", 'の' => "no",
        'は' => "ha", 'ひ' => "hi", 'ふ' => "fu", 'へ' => "he", 'ほ' => "ho",
        'ま' => "ma", 'み' => "mi", 'む' => "mu", 'め' => "me", 'も' => "mo",
        'や' | 'ゃ' => "ya", 'ゆ' | 'ゅ' => "yu", 'よ' | 'ょ' => "yo",
        'ら' => "ra", 'り' => "ri", 'る' => "ru", 'れ' => "re", 'ろ' => "ro",
        'わ' | 'ゎ' => "wa", 'を' => "wo", 'ん' => "n",
        'が' => "ga", 'ぎ' => "gi", 'ぐ' => "gu", 'げ' => "ge", 'ご' => "go",
        'ざ' => "za", 'じ' => "ji", 'ず' => "zu", 'ぜ' => "ze", 'ぞ' => "zo",
        'だ' => "da", 'ぢ' => "ji", 'づ' => "zu", 'で' => "de", 'ど' => "do",
        'ば' => "ba", 'び' => "bi", 'ぶ' => "bu", 'べ' => "be", 'ぼ' => "bo",
        'ぱ' => "pa", 'ぴ' => "pi", 'ぷ' => "pu", 'ぺ' => "pe", 'ぽ' => "po",
        'ー' => "", 'っ' => "",
        _ => return None,
    };
    Some((single, 1))
}

fn devanagari_to_latin(ch: char, next: Option<char>) -> Option<(&'static str, usize)> {
    let consonant = match ch {
        'क' => Some("k"), 'ख' => Some("kh"), 'ग' => Some("g"), 'घ' => Some("gh"), 'ङ' => Some("ng"),
        'च' => Some("ch"), 'छ' => Some("chh"), 'ज' => Some("j"), 'झ' => Some("jh"), 'ञ' => Some("ny"),
        'ट' => Some("t"), 'ठ' => Some("th"), 'ड' => Some("d"), 'ढ' => Some("dh"), 'ण' => Some("n"),
        'त' => Some("t"), 'थ' => Some("th"), 'द' => Some("d"), 'ध' => Some("dh"), 'न' => Some("n"),
        'प' => Some("p"), 'फ' => Some("ph"), 'ब' => Some("b"), 'भ' => Some("bh"), 'म' => Some("m"),
        'य' => Some("y"), 'र' => Some("r"), 'ल' => Some("l"), 'व' => Some("v"),
        'श' => Some("sh"), 'ष' => Some("sh"), 'स' => Some("s"), 'ह' => Some("h"),
        'क़' => Some("q"), 'ख़' => Some("kh"), 'ग़' => Some("gh"), 'ज़' => Some("z"),
        'ड़' => Some("r"), 'ढ़' => Some("rh"), 'फ़' => Some("f"),
        _ => None,
    };
    if let Some(c) = consonant {
        if next == Some('्') {
            return Some((c, 2));
        }
        let has_matra = next.is_some_and(|n| {
            let nu = n as u32;
            (0x093E..=0x094C).contains(&nu) || nu == 0x093C || nu == 0x094E
        });
        if has_matra {
            return Some((c, 1));
        }
        return Some((match ch {
            'क' => "ka", 'ख' => "kha", 'ग' => "ga", 'घ' => "gha", 'ङ' => "nga",
            'च' => "cha", 'छ' => "chha", 'ज' => "ja", 'झ' => "jha", 'ञ' => "nya",
            'ट' => "ta", 'ठ' => "tha", 'ड' => "da", 'ढ' => "dha", 'ण' => "na",
            'त' => "ta", 'थ' => "tha", 'द' => "da", 'ध' => "dha", 'न' => "na",
            'प' => "pa", 'फ' => "pha", 'ब' => "ba", 'भ' => "bha", 'म' => "ma",
            'य' => "ya", 'र' => "ra", 'ल' => "la", 'व' => "va",
            'श' => "sha", 'ष' => "sha", 'स' => "sa", 'ह' => "ha",
            'क़' => "qa", 'ख़' => "kha", 'ग़' => "gha", 'ज़' => "za",
            'ड़' => "ra", 'ढ़' => "rha", 'फ़' => "fa",
            _ => c,
        }, 1));
    }
    let vowel = match ch {
        'अ' => "a", 'आ' | 'ा' => "aa", 'इ' | 'ि' => "i", 'ई' | 'ी' => "ee",
        'उ' | 'ु' => "u", 'ऊ' | 'ू' => "oo", 'ऋ' | 'ृ' => "ri",
        'ए' | 'े' => "e", 'ऐ' | 'ै' => "ai", 'ओ' | 'ो' => "o", 'औ' | 'ौ' => "au",
        'ं' | 'ँ' => "n", 'ः' => "h", '्' | '़' => "",
        '।' => ".", '॥' => ".",
        _ => return None,
    };
    Some((vowel, 1))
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

pub fn parse_clients5_translate_response(body: &str, expected_count: usize) -> Option<Vec<String>> {
    if body.is_empty() {
        return None;
    }
    let root: Value = serde_json::from_str(body).ok()?;
    let joined = root
        .get("value")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(Value::as_str)
        .or_else(|| {
            root.as_array()
                .and_then(|arr| arr.first())
                .and_then(|first| first.as_str().or_else(|| first.as_array()?.first()?.as_str()))
        })?;
    let parts: Vec<String> = MARKER_RE
        .split(joined)
        .map(|s| s.trim().to_string())
        .collect();
    if parts.len() != expected_count || parts.iter().all(|s| s.is_empty()) {
        return None;
    }
    Some(parts)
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

fn needs_romanization_char(ch: char) -> bool {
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
}

/// True when `text` contains non-Latin script characters (Devanagari/Indic, CJK,
/// Japanese Hiragana/Katakana, Korean Hangul, Cyrillic, Arabic/Hebrew, Thai, Greek, etc.).
pub fn needs_romanization(text: &str) -> bool {
    text.chars().any(needs_romanization_char)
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
    fn bing_translate_and_transliterate_parsing() {
        let t_json = r#"[{"translations":[{"text":"You are the one\nHello, World","to":"en"}],"detectedLanguage":{"language":"hi"}}]"#;
        let parts = parse_bing_translate_response(t_json, 2).unwrap();
        assert_eq!(parts, vec!["You are the one", "Hello, World"]);
        assert!(parse_bing_translate_response(t_json, 3).is_none());

        let r_json = r#"[{"text":"Tum hi ho\nAb tum hi ho","script":"Latn"}]"#;
        let rparts = parse_bing_transliterate_response(r_json, 2).unwrap();
        assert_eq!(rparts, vec!["Tum hi ho", "Ab tum hi ho"]);

        let c5_json = format!(
            r#"{{"value":["Need two double R\n\uE0000001\uE001\nClimbed a big mountain","hi"],"Count":2}}"#
        );
        let c5_parts = parse_clients5_translate_response(&c5_json, 2).unwrap();
        assert_eq!(c5_parts, vec!["Need two double R", "Climbed a big mountain"]);
        assert!(parse_clients5_translate_response(&c5_json, 3).is_none());
    }

    #[test]
    fn hangul_and_offline_romanization() {
        assert_eq!(romanize_hangul("사랑해"), "saranghae");
        assert_eq!(
            romanize_offline_fallback("こんにちは").as_deref(),
            Some("konnichiha")
        );
        assert_eq!(
            detect_bing_script("夢", true),
            Some(("ja", "Jpan"))
        );
        assert_eq!(
            detect_bing_script("你好", false),
            Some(("zh-Hans", "Hans"))
        );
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

/// Session caches hold one entry per track played; past this many the oldest are not worth keeping.
const MEMORY_CAP: usize = 256;

fn cap_memory<V>(map: &mut HashMap<String, V>) {
    // shortcut: drops everything rather than the oldest entry; a HashMap keeps no order.
    if map.len() >= MEMORY_CAP {
        map.clear();
    }
}

