//! DASH MPD manifest planner, sliding-window segment downloader, and assembled
//! file cache pruner.
//!
//! Mirrors `LastWave Desktop`'s `lib/features/addons/dash_assembler.dart`.

use std::collections::HashSet;
use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use quick_xml::events::Event;
use quick_xml::Reader;
use regex::Regex;
use reqwest::header::RANGE;
use std::sync::LazyLock;
use tokio::sync::Mutex;

use super::hybrid_cenc::ByteRange;

pub const MAX_SEGMENTS: usize = 512;
pub const PARALLEL_DOWNLOADS: usize = 6;
pub const MAX_CACHED_FILES: usize = 16;
pub const MAX_CACHED_BYTES: u64 = 1024 * 1024 * 1024;
pub const MIN_CACHE_LIMIT_BYTES: u64 = 256 * 1024 * 1024;
pub const MAX_CACHE_LIMIT_BYTES: u64 = 32 * 1024 * 1024 * 1024;

static AUDIO_CACHE_MAX_BYTES: AtomicU64 = AtomicU64::new(MAX_CACHED_BYTES);

pub fn set_audio_cache_max_bytes(bytes: u64) {
    let clamped = bytes.clamp(MIN_CACHE_LIMIT_BYTES, MAX_CACHE_LIMIT_BYTES);
    AUDIO_CACHE_MAX_BYTES.store(clamped, Ordering::Release);
}

pub fn audio_cache_max_bytes() -> u64 {
    AUDIO_CACHE_MAX_BYTES.load(Ordering::Acquire)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DashPlan {
    pub init_url: String,
    pub media_template: String,
    pub start_number: u64,
    pub segment_count: usize,
    pub timescale: u64,
    pub durations: Vec<u64>,
}

static NUMBER_TEMPLATE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\$Number(?:%0(\d+)d)?\$").expect("number template regex"));

#[derive(Default, Clone)]
struct TemplateAttrs {
    init: String,
    media: String,
    start_number: Option<u64>,
    timescale: Option<u64>,
}

#[derive(Default)]
struct AdaptationState {
    is_audio: bool,
    base_template: TemplateAttrs,
    reps: Vec<RepState>,
}

#[derive(Default)]
struct RepState {
    bandwidth: u64,
    template: Option<TemplateAttrs>,
    durations: Vec<u64>,
    invalid_timeline: bool,
}

fn attr_val(e: &quick_xml::events::BytesStart<'_>, name: &str) -> Option<String> {
    for attr in e.attributes().flatten() {
        let key = std::str::from_utf8(attr.key.as_ref()).unwrap_or("");
        if key == name {
            if let Ok(v) = attr.unescape_value() {
                return Some(v.into_owned());
            }
        }
    }
    None
}

fn parse_template_attrs(e: &quick_xml::events::BytesStart<'_>) -> TemplateAttrs {
    TemplateAttrs {
        init: attr_val(e, "initialization").unwrap_or_default(),
        media: attr_val(e, "media").unwrap_or_default(),
        start_number: attr_val(e, "startNumber").and_then(|s| s.parse::<u64>().ok()),
        timescale: attr_val(e, "timescale").and_then(|s| s.parse::<u64>().ok()),
    }
}

/// Pure manifest plan: init URL, media template, start number, segment count,
/// plus the manifest timescale and segment durations.
pub fn plan_for_manifest(manifest_xml: &str) -> Option<DashPlan> {
    let mut reader = Reader::from_str(manifest_xml);
    reader.config_mut().trim_text(true);

    let mut buf = Vec::new();
    let mut cur_adaptation: Option<AdaptationState> = None;
    let mut cur_rep: Option<RepState> = None;
    let mut in_seg_timeline = false;
    let mut last_duration: u64 = 0;
    let mut audio_sets: Vec<AdaptationState> = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let qn = e.name();
                let name = std::str::from_utf8(qn.as_ref()).unwrap_or("");
                match name {
                    "AdaptationSet" => {
                        let ctype = attr_val(&e, "contentType").unwrap_or_default();
                        let mime = attr_val(&e, "mimeType").unwrap_or_default();
                        cur_adaptation = Some(AdaptationState {
                            is_audio: ctype == "audio" || mime.starts_with("audio/"),
                            ..Default::default()
                        });
                    }
                    "Representation" => {
                        if cur_adaptation.as_ref().is_some_and(|a| a.is_audio) {
                            let bw = attr_val(&e, "bandwidth")
                                .and_then(|s| s.parse::<u64>().ok())
                                .unwrap_or(0);
                            cur_rep = Some(RepState {
                                bandwidth: bw,
                                ..Default::default()
                            });
                        }
                    }
                    "SegmentTemplate" => {
                        let t = parse_template_attrs(&e);
                        if let Some(ref mut rep) = cur_rep {
                            rep.template = Some(t);
                        } else if let Some(ref mut adap) = cur_adaptation {
                            adap.base_template = t;
                        }
                    }
                    "SegmentTimeline" => {
                        in_seg_timeline = true;
                        last_duration = 0;
                    }
                    "S" => {
                        if in_seg_timeline {
                            let d = attr_val(&e, "d")
                                .and_then(|s| s.parse::<u64>().ok())
                                .unwrap_or(last_duration);
                            let r = attr_val(&e, "r")
                                .and_then(|s| s.parse::<i64>().ok())
                                .unwrap_or(0);
                            if d > 0 {
                                last_duration = d;
                                let push_target = if let Some(ref mut rep) = cur_rep {
                                    Some((&mut rep.durations, &mut rep.invalid_timeline))
                                } else {
                                    None
                                };
                                if let Some((durations, invalid)) = push_target {
                                    if r < 0 {
                                        *invalid = true;
                                    } else {
                                        let reps = (r as usize).saturating_add(1);
                                        if durations.len().saturating_add(reps) > MAX_SEGMENTS {
                                            *invalid = true;
                                        } else {
                                            for _ in 0..reps {
                                                durations.push(d);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Empty(e)) => {
                let qn = e.name();
                let name = std::str::from_utf8(qn.as_ref()).unwrap_or("");
                match name {
                    "SegmentTemplate" => {
                        let t = parse_template_attrs(&e);
                        if let Some(ref mut rep) = cur_rep {
                            rep.template = Some(t);
                        } else if let Some(ref mut adap) = cur_adaptation {
                            adap.base_template = t;
                        }
                    }
                    "S" => {
                        if in_seg_timeline {
                            let d = attr_val(&e, "d")
                                .and_then(|s| s.parse::<u64>().ok())
                                .unwrap_or(last_duration);
                            let r = attr_val(&e, "r")
                                .and_then(|s| s.parse::<i64>().ok())
                                .unwrap_or(0);
                            if d > 0 {
                                last_duration = d;
                                if let Some(ref mut rep) = cur_rep {
                                    if r < 0 {
                                        rep.invalid_timeline = true;
                                    } else {
                                        let reps = (r as usize).saturating_add(1);
                                        if rep.durations.len().saturating_add(reps) > MAX_SEGMENTS {
                                            rep.invalid_timeline = true;
                                        } else {
                                            for _ in 0..reps {
                                                rep.durations.push(d);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::End(e)) => {
                let qn = e.name();
                let name = std::str::from_utf8(qn.as_ref()).unwrap_or("");
                match name {
                    "SegmentTimeline" => in_seg_timeline = false,
                    "Representation" => {
                        if let Some(rep) = cur_rep.take() {
                            if let Some(ref mut adap) = cur_adaptation {
                                adap.reps.push(rep);
                            }
                        }
                    }
                    "AdaptationSet" => {
                        if let Some(adap) = cur_adaptation.take() {
                            if adap.is_audio {
                                audio_sets.push(adap);
                            }
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => return None,
            _ => {}
        }
        buf.clear();
    }

    let first_set = audio_sets.into_iter().next()?;
    let mut reps = first_set.reps;
    if reps.is_empty() {
        return None;
    }
    reps.sort_by(|a, b| b.bandwidth.cmp(&a.bandwidth));
    let best = reps.into_iter().next()?;
    if best.invalid_timeline || best.durations.is_empty() || best.durations.len() > MAX_SEGMENTS {
        return None;
    }
    let tmpl = best.template.unwrap_or(first_set.base_template.clone());
    let init = if tmpl.init.is_empty() {
        first_set.base_template.init
    } else {
        tmpl.init
    };
    let media = if tmpl.media.is_empty() {
        first_set.base_template.media
    } else {
        tmpl.media
    };
    if init.is_empty() || media.is_empty() || !media.contains("$Number") {
        return None;
    }
    let start_number = tmpl
        .start_number
        .or(first_set.base_template.start_number)
        .unwrap_or(1);
    let timescale = tmpl
        .timescale
        .or(first_set.base_template.timescale)
        .unwrap_or(1)
        .max(1);

    Some(DashPlan {
        init_url: init,
        media_template: media,
        start_number,
        segment_count: best.durations.len(),
        timescale,
        durations: best.durations,
    })
}

/// Fill a `$Number$` or `$Number%0Nd$` template.
pub fn segment_url_for(template: &str, number: u64) -> String {
    NUMBER_TEMPLATE_RE
        .replace_all(template, |caps: &regex::Captures<'_>| {
            if let Some(w) = caps.get(1).and_then(|m| m.as_str().parse::<usize>().ok()) {
                format!("{number:0width$}", width = w)
            } else {
                number.to_string()
            }
        })
        .into_owned()
}

pub async fn fetch_bytes(
    client: &reqwest::Client,
    url: &str,
    timeout_secs: u64,
    retries: usize,
) -> Option<Vec<u8>> {
    for attempt in 0..=retries {
        let req = client
            .get(url)
            .timeout(Duration::from_secs(timeout_secs))
            .send()
            .await;
        if let Ok(resp) = req {
            if resp.status().is_success() {
                if let Ok(bytes) =
                    tokio::time::timeout(Duration::from_secs(timeout_secs), resp.bytes()).await
                {
                    if let Ok(b) = bytes {
                        if !b.is_empty() {
                            return Some(b.to_vec());
                        }
                    }
                }
            }
        }
        if attempt < retries {
            tokio::time::sleep(Duration::from_millis(150 * (attempt as u64 + 1))).await;
        }
    }
    None
}

pub async fn fetch_range_bytes(
    client: &reqwest::Client,
    url: &str,
    start: u64,
    end: u64,
    timeout_secs: u64,
    retries: usize,
) -> Option<Vec<u8>> {
    let range_val = format!("bytes={start}-{end}");
    for attempt in 0..=retries {
        let req = client
            .get(url)
            .header(RANGE, &range_val)
            .timeout(Duration::from_secs(timeout_secs))
            .send()
            .await;
        if let Ok(resp) = req {
            if resp.status().is_success() {
                if let Ok(bytes) =
                    tokio::time::timeout(Duration::from_secs(timeout_secs), resp.bytes()).await
                {
                    if let Ok(b) = bytes {
                        if !b.is_empty() {
                            return Some(b.to_vec());
                        }
                    }
                }
            }
        }
        if attempt < retries {
            tokio::time::sleep(Duration::from_millis(100 * (attempt as u64 + 1))).await;
        }
    }
    None
}

pub async fn fetch_init_range(
    client: &reqwest::Client,
    url: &str,
    start: u64,
    end: u64,
) -> Option<Vec<u8>> {
    for secs in [3u64, 3, 20] {
        if let Some(bytes) = fetch_range_bytes(client, url, start, end, secs, 2).await {
            return Some(bytes);
        }
    }
    None
}

pub async fn fetch_init(client: &reqwest::Client, url: &str) -> Option<Vec<u8>> {
    for secs in [3u64, 3, 20] {
        if let Some(bytes) = fetch_bytes(client, url, secs, 0).await {
            return Some(bytes);
        }
    }
    None
}

/// Sliding-window parallel segment download with progressive contiguous prefix
/// callbacks. Returns `false` if any fetch fails, callback errors, or
/// `total_timeout` expires.
pub async fn fetch_windowed<F, Fut, B, BFut>(
    count: usize,
    from: usize,
    total_timeout: Option<Duration>,
    fetch_one: F,
    mut on_batch: B,
) -> bool
where
    F: Fn(usize) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Option<Vec<u8>>> + Send,
    B: FnMut(usize, Vec<u8>) -> BFut + Send,
    BFut: Future<Output = Result<(), ()>> + Send,
{
    if from >= count {
        return true;
    }

    let run_fut = async move {
        let max_window = PARALLEL_DOWNLOADS * 2;
        let next_to_fetch = Arc::new(std::sync::atomic::AtomicUsize::new(from));
        let next_to_flush = Arc::new(std::sync::atomic::AtomicUsize::new(from));
        let aborted = Arc::new(AtomicBool::new(false));
        let slots: Arc<Mutex<Vec<Option<Vec<u8>>>>> = Arc::new(Mutex::new(vec![None; count]));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<()>();
        let fetch_fn = Arc::new(fetch_one);

        let workers = (count - from).min(PARALLEL_DOWNLOADS);
        let mut handles = Vec::with_capacity(workers);
        for _ in 0..workers {
            let next_to_fetch = Arc::clone(&next_to_fetch);
            let next_to_flush = Arc::clone(&next_to_flush);
            let aborted = Arc::clone(&aborted);
            let slots = Arc::clone(&slots);
            let tx = tx.clone();
            let fetch_fn = Arc::clone(&fetch_fn);
            handles.push(tokio::spawn(async move {
                loop {
                    if aborted.load(Ordering::Acquire) {
                        break;
                    }
                    let cur_fetch = next_to_fetch.load(Ordering::Acquire);
                    let cur_flush = next_to_flush.load(Ordering::Acquire);
                    if cur_fetch.saturating_sub(cur_flush) >= max_window {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        continue;
                    }
                    let index = next_to_fetch.fetch_add(1, Ordering::AcqRel);
                    if index >= count {
                        break;
                    }
                    let bytes = fetch_fn(index).await;
                    if aborted.load(Ordering::Acquire) {
                        break;
                    }
                    let Some(data) = bytes else {
                        aborted.store(true, Ordering::Release);
                        let _ = tx.send(());
                        break;
                    };
                    {
                        let mut guard = slots.lock().await;
                        guard[index] = Some(data);
                    }
                    let _ = tx.send(());
                }
            }));
        }
        drop(tx);

        while !aborted.load(Ordering::Acquire) && next_to_flush.load(Ordering::Acquire) < count {
            if rx.recv().await.is_none() && next_to_flush.load(Ordering::Acquire) < count {
                // Drain any remaining ready prefix before exiting
                let mut drained_any = false;
                loop {
                    let idx = next_to_flush.load(Ordering::Acquire);
                    if idx >= count {
                        break;
                    }
                    let chunk = {
                        let mut guard = slots.lock().await;
                        guard[idx].take()
                    };
                    let Some(bytes) = chunk else {
                        break;
                    };
                    drained_any = true;
                    next_to_flush.store(idx + 1, Ordering::Release);
                    if on_batch(idx, bytes).await.is_err() {
                        aborted.store(true, Ordering::Release);
                        break;
                    }
                }
                if !drained_any && next_to_flush.load(Ordering::Acquire) < count {
                    aborted.store(true, Ordering::Release);
                }
                break;
            }
            loop {
                let idx = next_to_flush.load(Ordering::Acquire);
                if idx >= count {
                    break;
                }
                let chunk = {
                    let mut guard = slots.lock().await;
                    guard[idx].take()
                };
                let Some(bytes) = chunk else {
                    break;
                };
                next_to_flush.store(idx + 1, Ordering::Release);
                if on_batch(idx, bytes).await.is_err() {
                    aborted.store(true, Ordering::Release);
                    break;
                }
            }
        }

        for h in handles {
            let _ = h.await;
        }
        !aborted.load(Ordering::Acquire) && next_to_flush.load(Ordering::Acquire) >= count
    };

    match total_timeout {
        Some(dur) => tokio::time::timeout(dur, run_fut).await.unwrap_or(false),
        None => run_fut.await,
    }
}

pub fn assembled_dir() -> PathBuf {
    std::env::temp_dir()
        .join("lastwave_addon")
        .join("assembled")
}

pub fn layout_dir() -> PathBuf {
    std::env::temp_dir().join("lastwave_addon").join("layout")
}

/// Enforce the assembled-file cache cap (`audio_cache_max_bytes()`).
pub async fn prune_cache(active_names: HashSet<String>) {
    let dir = assembled_dir();
    if !dir.exists() {
        return;
    }
    let Ok(mut entries) = tokio::fs::read_dir(&dir).await else {
        return;
    };
    let mut finished: Vec<(PathBuf, SystemTime, u64)> = Vec::new();
    let now = SystemTime::now();
    while let Ok(Some(entry)) = entries.next_entry().await {
        let path = entry.path();
        let Ok(meta) = entry.metadata().await else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let Some(name_str) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if let Some(base) = name_str.strip_suffix(".part") {
            if !active_names.contains(base) {
                if let Ok(mod_time) = meta.modified() {
                    if now.duration_since(mod_time).unwrap_or_default() > Duration::from_secs(3600)
                    {
                        let _ = tokio::fs::remove_file(&path).await;
                    }
                }
            }
            continue;
        }
        if name_str.ends_with(".m4a") || name_str.ends_with(".flac") {
            let mod_time = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            finished.push((path, mod_time, meta.len()));
        }
    }

    let max_bytes = audio_cache_max_bytes();
    finished.sort_by_key(|(_, mod_time, _)| *mod_time);
    let mut total: u64 = finished.iter().map(|(_, _, sz)| *sz).sum();
    for (path, _, sz) in finished {
        if total <= max_bytes {
            break;
        }
        if tokio::fs::remove_file(&path).await.is_ok() {
            total = total.saturating_sub(sz);
        }
    }
}

/// Total bytes currently used by finalized lossless audio cache files on disk.
pub async fn audio_cache_used_bytes() -> u64 {
    let dir = assembled_dir();
    let Ok(mut entries) = tokio::fs::read_dir(&dir).await else {
        return 0;
    };
    let mut total = 0u64;
    while let Ok(Some(entry)) = entries.next_entry().await {
        let Ok(meta) = entry.metadata().await else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if name_str.ends_with(".m4a") || name_str.ends_with(".flac") {
            total = total.saturating_add(meta.len());
        }
    }
    total
}

pub fn _assert_byte_range_used(_r: ByteRange) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_static_audio_dash_manifest() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<MPD type="static">
  <Period>
    <AdaptationSet contentType="audio" mimeType="audio/mp4">
      <Representation bandwidth="320000">
        <SegmentTemplate initialization="https://cdn.example/init_low.mp4" media="https://cdn.example/seg_low_$Number$.m4s" startNumber="1" timescale="44100">
          <SegmentTimeline><S d="44100" r="1"/></SegmentTimeline>
        </SegmentTemplate>
      </Representation>
      <Representation bandwidth="1411000">
        <SegmentTemplate initialization="https://cdn.example/init_hi.mp4" media="https://cdn.example/seg_hi_$Number%03d$.m4s" startNumber="1" timescale="48000">
          <SegmentTimeline><S d="96000" r="2"/><S d="48000"/></SegmentTimeline>
        </SegmentTemplate>
      </Representation>
    </AdaptationSet>
  </Period>
</MPD>"#;
        let plan = plan_for_manifest(xml).unwrap();
        assert_eq!(plan.init_url, "https://cdn.example/init_hi.mp4");
        assert_eq!(plan.segment_count, 4);
        assert_eq!(plan.timescale, 48000);
        assert_eq!(plan.durations, vec![96000, 96000, 96000, 48000]);
        assert_eq!(
            segment_url_for(&plan.media_template, 5),
            "https://cdn.example/seg_hi_005.m4s"
        );
    }

    #[test]
    fn segment_url_replaces_plain_and_padded_number() {
        assert_eq!(
            segment_url_for("https://x.test/s/$Number$.m4s", 12),
            "https://x.test/s/12.m4s"
        );
        assert_eq!(
            segment_url_for("https://x.test/s/$Number%05d$.m4s", 7),
            "https://x.test/s/00007.m4s"
        );
    }
}
