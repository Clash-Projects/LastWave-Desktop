use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::{CStr, CString};
use std::future::Future;
use std::os::raw::{c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Utc;
use tokio::sync::{watch, Mutex as AsyncMutex};

use crate::audio::audio_analysis::{analyze_pcm_window, PcmWindow, TrackAnalysis};
use crate::audio::clarity_analysis::{self, ClarityProfile};
use crate::audio::loudness_meter::{self, LoudnessMeasurement};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnalysisSide {
    Head,
    Tail,
}

impl AnalysisSide {
    pub fn as_str(&self) -> &'static str {
        match self {
            AnalysisSide::Head => "head",
            AnalysisSide::Tail => "tail",
        }
    }
}

pub type DecoderHook = Arc<
    dyn Fn(
            AnalysisSide,
            String,
            HashMap<String, String>,
            Duration,
        ) -> Pin<Box<dyn Future<Output = Option<Vec<i16>>> + Send>>
        + Send
        + Sync,
>;

pub type WantedHook = Arc<dyn Fn(&str) -> bool + Send + Sync>;
pub type LogHook = Arc<dyn Fn(&str) + Send + Sync>;

/// Runs one native mpv call in the app-wide mpv order (Windows libmpv
/// heap safety — see PlaybackService's serialized mpv lock).
pub trait MpvSerializer: Send + Sync {
    fn serialize<'a>(
        &'a self,
        op: Pin<Box<dyn Future<Output = ()> + Send + 'a>>,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>>;
}

/// Default mutex-based serializer when no external app-wide serializer is supplied.
#[derive(Default)]
pub struct MutexMpvSerializer {
    lock: AsyncMutex<()>,
}

impl MpvSerializer for MutexMpvSerializer {
    fn serialize<'a>(
        &'a self,
        op: Pin<Box<dyn Future<Output = ()> + Send + 'a>>,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            let _guard = self.lock.lock().await;
            op.await;
        })
    }
}

const MAX_SESSION_SET_ENTRIES: usize = 512;
/// Hard ceiling for a single decoded PCM temp file (60s 48kHz stereo s16 is ~11.5 MiB).
const MAX_PCM_FILE_BYTES: u64 = 64 * 1024 * 1024;

fn insert_bounded(set: &mut HashSet<String>, key: String) -> bool {
    if set.len() >= MAX_SESSION_SET_ENTRIES && !set.contains(&key) {
        set.clear();
    }
    set.insert(key)
}

/// Streams raw little-endian s16 PCM from `path` directly into `Vec<i16>`,
/// avoiding the temporary full-file `Vec<u8>` copy and rejecting files above
/// `max_bytes`. Drops any trailing bytes that do not form a complete frame.
fn read_pcm_i16_capped(
    path: &Path,
    sample_rate: u32,
    channels: usize,
    min_secs: usize,
    max_bytes: u64,
) -> Option<Vec<i16>> {
    use std::io::Read;

    if channels == 0 {
        return None;
    }
    let meta = std::fs::metadata(path).ok()?;
    let file_len = meta.len();
    if file_len > max_bytes {
        return None;
    }
    let frame_bytes = 2usize.checked_mul(channels)?;
    let min_bytes = (sample_rate as usize)
        .checked_mul(frame_bytes)?
        .checked_mul(min_secs)?;
    let usable_bytes = (file_len as usize) / frame_bytes * frame_bytes;
    if usable_bytes < min_bytes {
        return None;
    }

    let mut file = std::fs::File::open(path).ok()?;
    let mut out = Vec::with_capacity(usable_bytes / 2);
    let mut buf = [0u8; 64 * 1024];
    let mut carry: Option<u8> = None;
    let mut total_read: u64 = 0;

    loop {
        let n = file.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        total_read = total_read.saturating_add(n as u64);
        if total_read > max_bytes {
            return None;
        }
        let mut slice = &buf[..n];
        if let Some(prev) = carry.take() {
            out.push(i16::from_le_bytes([prev, slice[0]]));
            slice = &slice[1..];
        }
        let mut chunks = slice.chunks_exact(2);
        for chunk in &mut chunks {
            out.push(i16::from_le_bytes([chunk[0], chunk[1]]));
        }
        carry = chunks.remainder().first().copied();
    }

    let usable_samples = (total_read as usize) / frame_bytes * channels;
    if usable_samples * 2 < min_bytes {
        return None;
    }
    out.truncate(usable_samples);
    Some(out)
}

struct TempPcmGuard(PathBuf);

impl Drop for TempPcmGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

struct MemCache {
    map: HashMap<String, TrackAnalysis>,
    order: VecDeque<String>,
}

impl MemCache {
    fn new() -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    fn get(&self, key: &str) -> Option<TrackAnalysis> {
        self.map.get(key).cloned()
    }

    fn insert(&mut self, key: String, val: TrackAnalysis) {
        if self.map.contains_key(&key) {
            self.map.insert(key, val);
            return;
        }
        self.order.push_back(key.clone());
        self.map.insert(key, val);
        if self.map.len() > 64 {
            if let Some(oldest) = self.order.pop_front() {
                self.map.remove(&oldest);
            }
        }
    }
}

/// Decodes the head / tail of a track to PCM on a hidden libmpv deck
/// and analyses it off the UI thread.
///
/// The deck uses mpv's built-in `pcm` audio output with `untimed`, so a
/// minute of audio decodes in well under a second from local or cached
/// sources — the same decoder, network stack and headers as playback,
/// whatever the source (addon, YouTube, local file). Nothing reaches the
/// sound card. One fresh mpv instance per job: disposing it is what
/// closes (and flushes) the PCM file.
pub struct AutomixAnalyzer {
    serialize: Arc<dyn MpvSerializer>,
    log: LogHook,
    cache_dir: PathBuf,
    wanted: Option<WantedHook>,
    decoder: Option<DecoderHook>,
    mem: Mutex<MemCache>,
    inflight: Mutex<HashMap<String, watch::Receiver<Option<Option<TrackAnalysis>>>>>,
    failed: Mutex<HashSet<String>>,
    queue_lock: Arc<AsyncMutex<()>>,
    consecutive_failures: Mutex<usize>,
    disabled: AtomicBool,
    job_seq: AtomicU64,
    loudness: Mutex<HashMap<String, LoudnessMeasurement>>,
    clarity: Mutex<HashMap<String, ClarityProfile>>,
    /// Loudness jobs started this session (running or failed): never re-run.
    loudness_tried: Mutex<HashSet<String>>,
}

impl AutomixAnalyzer {
    /// After this many decode failures in a row the analyzer turns itself
    /// off for the session (AutoMix then mixes without analysis).
    pub const MAX_CONSECUTIVE_FAILURES: usize = 4;
    pub const SAMPLE_RATE: u32 = 11025;
    pub const WINDOW: Duration = Duration::from_secs(60);
    const JOB_TIMEOUT: Duration = Duration::from_secs(45);
    /// Loudness is measured on 48 kHz stereo so K-weighting sees the full band.
    pub const LOUDNESS_RATE: u32 = 48_000;
    const LOUDNESS_WINDOW_SECS: f64 = 60.0;

    pub fn new(
        serialize: Arc<dyn MpvSerializer>,
        log: LogHook,
        cache_dir: Option<PathBuf>,
        wanted: Option<WantedHook>,
        decoder: Option<DecoderHook>,
    ) -> Self {
        let dir = cache_dir.unwrap_or_else(|| {
            std::env::temp_dir().join("lastwave").join("automix")
        });
        let this = Self {
            serialize,
            log,
            cache_dir: dir,
            wanted,
            decoder,
            mem: Mutex::new(MemCache::new()),
            inflight: Mutex::new(HashMap::new()),
            failed: Mutex::new(HashSet::new()),
            queue_lock: Arc::new(AsyncMutex::new(())),
            consecutive_failures: Mutex::new(0),
            disabled: AtomicBool::new(false),
            job_seq: AtomicU64::new(0),
            loudness: Mutex::new(HashMap::new()),
            clarity: Mutex::new(HashMap::new()),
            loudness_tried: Mutex::new(HashSet::new()),
        };
        this.check_crash_marker();
        this
    }

    pub fn cache_dir(&self) -> &Path {
        &self.cache_dir
    }

    /// Stable identity of a decoded source. The same song from a lossless
    /// addon and from YouTube has different offsets, so they never share.
    pub fn source_id(stream_cache_key: &str) -> String {
        if stream_cache_key.starts_with("youtube:") {
            return stream_cache_key
                .split(':')
                .take(2)
                .collect::<Vec<_>>()
                .join(":");
        }
        stream_cache_key.to_string()
    }

    pub fn key_for(queue_key: &str, source: &str, side: AnalysisSide) -> String {
        format!("{queue_key}|{source}|{}", side.as_str())
    }

    pub fn cached(&self, key: &str) -> Option<TrackAnalysis> {
        self.mem.lock().ok()?.get(key)
    }

    /// Turns the feature off for the session (e.g. the platform cannot
    /// create the analysis deck).
    pub fn disable(&self) {
        self.disabled.store(true, Ordering::SeqCst);
    }

    pub fn disabled(&self) -> bool {
        self.disabled.load(Ordering::SeqCst)
    }

    /// Starts (or joins) the analysis for `key`. Never panics or propagates errors.
    pub async fn request(
        self: &Arc<Self>,
        key: String,
        side: AnalysisSide,
        url: String,
        headers: HashMap<String, String>,
        duration: Duration,
    ) -> Option<TrackAnalysis> {
        if let Some(hit) = self.cached(&key) {
            return Some(hit);
        }
        if self.disabled() || self.failed.lock().ok().is_some_and(|f| f.contains(&key)) {
            return None;
        }
        if url.is_empty() {
            return None;
        }
        if side == AnalysisSide::Tail && duration.is_zero() {
            return None;
        }

        let mut rx = {
            let mut inflight = self.inflight.lock().expect("inflight lock poisoned");
            if let Some(existing) = inflight.get(&key) {
                existing.clone()
            } else {
                let (tx, rx) = watch::channel(None);
                inflight.insert(key.clone(), rx.clone());
                let this = Arc::clone(self);
                let job_key = key.clone();
                tokio::spawn(async move {
                    // One job at a time: analysis is background work and must never
                    // compete with the playing deck for bandwidth or CPU.
                    let _queue_guard = this.queue_lock.lock().await;
                    let mut result: Option<TrackAnalysis> = None;
                    let mut skipped = false;

                    if let Some(disk) = this.from_disk(&job_key).await {
                        result = Some(disk);
                    } else if this.disabled()
                        || !this
                            .wanted
                            .as_ref()
                            .is_none_or(|w| w(&job_key))
                    {
                        // Skipped ahead / turned off while queued: drop the job but do
                        // not mark it failed, so it can be asked for again later.
                        skipped = true;
                    } else {
                        result = this
                            .decode_and_analyse(&job_key, side, &url, &headers, duration)
                            .await;
                        if result.is_none() {
                            let failures = {
                                let mut cf = this
                                    .consecutive_failures
                                    .lock()
                                    .expect("consecutive_failures lock poisoned");
                                *cf += 1;
                                *cf
                            };
                            if failures >= Self::MAX_CONSECUTIVE_FAILURES {
                                this.disabled.store(true, Ordering::SeqCst);
                                (this.log)(&format!(
                                    "automix analysis off for this session after {} failed decodes",
                                    failures
                                ));
                            }
                        } else if let Ok(mut cf) = this.consecutive_failures.lock() {
                            *cf = 0;
                        }
                    }

                    if let Some(ref res) = result {
                        if let Ok(mut mem) = this.mem.lock() {
                            mem.insert(job_key.clone(), res.clone());
                        }
                    } else if !skipped {
                        if let Ok(mut failed) = this.failed.lock() {
                            insert_bounded(&mut failed, job_key.clone());
                        }
                    }
                    if let Ok(mut inflight) = this.inflight.lock() {
                        inflight.remove(&job_key);
                    }
                    let _ = tx.send(Some(result));
                });
                rx
            }
        };

        loop {
            if let Some(val) = rx.borrow().clone() {
                return val;
            }
            if rx.changed().await.is_err() {
                return rx.borrow().clone().flatten();
            }
        }
    }

    async fn decode_and_analyse(
        &self,
        key: &str,
        side: AnalysisSide,
        url: &str,
        headers: &HashMap<String, String>,
        duration: Duration,
    ) -> Option<TrackAnalysis> {
        let sw = Instant::now();
        let pcm: Option<Vec<i16>> = if let Some(ref hook) = self.decoder {
            hook(side, url.to_string(), headers.clone(), duration).await
        } else {
            // Crash marker around the native decode: if the process dies in
            // here, the next launch finds it and skips analysis instead of
            // crashing the same way again.
            self.set_crash_marker(true).await;
            let res = self.decode(side, url, headers, duration).await;
            self.set_crash_marker(false).await;
            res
        };
        let pcm = pcm?;
        let decode_ms = sw.elapsed().as_millis();
        let offset = if side == AnalysisSide::Tail {
            Self::tail_start(duration).as_secs_f64()
        } else {
            0.0
        };
        let raw_analysis = tokio::task::spawn_blocking(move || {
            analyze_pcm_window(&PcmWindow::new(pcm, Self::SAMPLE_RATE, offset))
        })
        .await
        .ok()?;
        let analysis = sanitize_analysis(Some(raw_analysis));
        let Some(analysis) = analysis else {
            (self.log)(&format!(
                "automix analysis rejected key={key} (implausible values)"
            ));
            return None;
        };
        (self.log)(&format!(
            "automix analysed key={key} side={} bpm={:.1} conf={:.2} audible={:.1}-{:.1} decode_ms={} total_ms={}",
            side.as_str(),
            analysis.bpm,
            analysis.confidence,
            analysis.audible_start,
            analysis.content_end,
            decode_ms,
            sw.elapsed().as_millis()
        ));
        let key_owned = key.to_string();
        let analysis_clone = analysis.clone();
        let cache_dir = self.cache_dir.clone();
        tokio::spawn(async move {
            write_to_disk(&cache_dir, &key_owned, &analysis_clone).await;
        });
        Some(analysis)
    }

    fn tail_start(duration: Duration) -> Duration {
        duration.saturating_sub(Self::WINDOW)
    }

    async fn decode(
        &self,
        side: AnalysisSide,
        url: &str,
        headers: &HashMap<String, String>,
        duration: Duration,
    ) -> Option<Vec<i16>> {
        let start = if side == AnalysisSide::Tail {
            Some(format!("{:.3}", Self::tail_start(duration).as_secs_f64()))
        } else {
            None
        };
        let end = if side == AnalysisSide::Head {
            Some(format!("{:.3}", Self::WINDOW.as_secs_f64()))
        } else {
            None
        };
        // Under 8 s of audio cannot carry a tempo; the deck likely failed.
        self.decode_pcm(url, headers, start, end, Self::SAMPLE_RATE, 1, 8)
            .await
    }

    /// Decodes `start`..`end` (seconds, `None` = file start / end) to
    /// interleaved s16 PCM. `None` when the deck fails or yields under
    /// `min_secs` of audio.
    #[allow(clippy::too_many_arguments)]
    async fn decode_pcm(
        &self,
        url: &str,
        headers: &HashMap<String, String>,
        start_opt: Option<String>,
        end_opt: Option<String>,
        sample_rate: u32,
        channels: usize,
        min_secs: usize,
    ) -> Option<Vec<i16>> {
        let _ = tokio::fs::create_dir_all(&self.cache_dir).await;
        let seq = self.job_seq.fetch_add(1, Ordering::Relaxed);
        let pcm_path = self
            .cache_dir
            .join(format!("job-{}-{}.pcm", std::process::id(), seq));
        let _pcm_guard = TempPcmGuard(pcm_path.clone());
        let pcm_path_str = pcm_path.to_string_lossy().into_owned();

        let mut play_url = url.to_string();
        if !play_url.starts_with("http") && !play_url.starts_with("file:") {
            if let Ok(parsed) = url::Url::from_file_path(&play_url) {
                play_url = parsed.to_string();
            }
        }

        let header_list: Vec<String> = headers
            .iter()
            .map(|(k, v)| format!("{k}: {v}"))
            .collect();

        (self.log)("analysis deck create");
        let handle_holder: Arc<Mutex<Option<MpvDeckHandle>>> = Arc::new(Mutex::new(None));
        let holder_create = Arc::clone(&handle_holder);
        let pcm_for_create = pcm_path_str.clone();
        let log_for_create = Arc::clone(&self.log);

        self.serialize
            .serialize(Box::pin(async move {
                match MpvDeckHandle::create(&pcm_for_create, sample_rate, channels) {
                    Ok(deck) => {
                        if let Ok(mut guard) = holder_create.lock() {
                            *guard = Some(deck);
                        }
                    }
                    Err(e) => {
                        (log_for_create)(&format!("analysis deck create failed: {e}"));
                    }
                }
            }))
            .await;

        let deck = handle_holder.lock().ok().and_then(|mut g| g.take());
        let Some(deck) = deck else {
            return None;
        };
        let deck = Arc::new(deck);

        (self.log)(&format!("analysis deck open rate={sample_rate} ch={channels}"));
        let deck_open = Arc::clone(&deck);
        let play_url_clone = play_url.clone();
        let headers_joined = header_list.join(",");
        let open_flag = Arc::new(AtomicBool::new(false));
        let open_flag_inner = Arc::clone(&open_flag);

        self.serialize
            .serialize(Box::pin(async move {
                let ok = deck_open.open_media(
                    &play_url_clone,
                    if headers_joined.is_empty() {
                        None
                    } else {
                        Some(&headers_joined)
                    },
                    start_opt.as_deref(),
                    end_opt.as_deref(),
                );
                open_flag_inner.store(ok, Ordering::SeqCst);
            }))
            .await;
        let open_ok = open_flag.load(Ordering::SeqCst);

        let completed = if open_ok {
            let deck_wait = Arc::clone(&deck);
            let wait_fut = tokio::task::spawn_blocking(move || deck_wait.wait_until_done(Self::JOB_TIMEOUT));
            match tokio::time::timeout(Self::JOB_TIMEOUT + Duration::from_secs(2), wait_fut).await {
                Ok(Ok(ok)) => ok,
                _ => false,
            }
        } else {
            false
        };

        (self.log)("analysis deck dispose");
        let deck_dispose = Arc::clone(&deck);
        let dispose_fut = self.serialize.serialize(Box::pin(async move {
            deck_dispose.stop_and_destroy();
        }));
        let _ = tokio::time::timeout(Duration::from_secs(5), dispose_fut).await;

        if !completed {
            return None;
        }

        let read_path = pcm_path.clone();
        let res = tokio::task::spawn_blocking(move || {
            read_pcm_i16_capped(
                &read_path,
                sample_rate,
                channels,
                min_secs,
                MAX_PCM_FILE_BYTES,
            )
        })
        .await
        .ok()
        .flatten();
        if res.is_none() {
            let oversize = std::fs::metadata(&pcm_path)
                .map(|m| m.len() > MAX_PCM_FILE_BYTES)
                .unwrap_or(false);
            if oversize {
                (self.log)("automix analysis rejected oversized pcm file");
            }
        }
        res
    }

    /// `start`..`end` seconds of a source as 48 kHz stereo s16, for lyric clips.
    pub async fn decode_clip(
        &self,
        url: &str,
        headers: &HashMap<String, String>,
        start: f64,
        end: f64,
    ) -> Option<Vec<i16>> {
        // Same queue as the background decodes: one deck at a time.
        let _queue_guard = self.queue_lock.lock().await;
        self.decode_pcm(
            url,
            headers,
            Some(format!("{start:.3}")),
            Some(format!("{end:.3}")),
            Self::LOUDNESS_RATE,
            2,
            0,
        )
        .await
        .filter(|pcm| !pcm.is_empty())
    }

    // ---- loudness ---------------------------------------------------------------

    pub fn cached_loudness(&self, key: &str) -> Option<LoudnessMeasurement> {
        self.loudness.lock().ok()?.get(key).copied()
    }

    pub fn cached_clarity(&self, key: &str) -> Option<ClarityProfile> {
        self.clarity.lock().ok()?.get(key).cloned()
    }

    /// Measures integrated loudness and the Studio Master Clarity profile
    /// from one decode of a 60 s window (the middle of the track when its
    /// length is known). Cached in memory and on disk; a key already
    /// running or failed this session is skipped. `true` when anything is
    /// known afterwards.
    pub async fn analyze_track(
        &self,
        key: &str,
        url: &str,
        headers: &HashMap<String, String>,
        duration: Option<Duration>,
    ) -> bool {
        if self.cached_loudness(key).is_some() && self.cached_clarity(key).is_some() {
            return true;
        }
        if url.is_empty() || self.disabled() {
            return false;
        }
        if !self
            .loudness_tried
            .lock()
            .is_ok_and(|mut tried| insert_bounded(&mut tried, key.to_string()))
        {
            return false;
        }
        let loudness_disk = Self::disk_path(&self.cache_dir, &format!("loudness|{key}"));
        let clarity_disk = Self::disk_path(&self.cache_dir, &format!("clarity|{key}"));
        let mut loudness = tokio::fs::read(&loudness_disk)
            .await
            .ok()
            .and_then(|b| serde_json::from_slice::<LoudnessMeasurement>(&b).ok());
        let mut clarity = tokio::fs::read(&clarity_disk)
            .await
            .ok()
            .and_then(|b| serde_json::from_slice::<ClarityProfile>(&b).ok())
            .filter(ClarityProfile::is_valid);
        if loudness.is_none() || clarity.is_none() {
            let (start, end) = Self::loudness_window(duration);
            // Same queue as tempo analysis: one background decode at a time.
            let _queue_guard = self.queue_lock.lock().await;
            let pcm = self
                .decode_pcm(url, headers, start, end, Self::LOUDNESS_RATE, 2, 3)
                .await;
            if let Some(pcm) = pcm {
                if loudness.is_none() {
                    loudness = loudness_meter::measure(&pcm, Self::LOUDNESS_RATE, 2);
                    if let Some(json) = loudness.and_then(|m| serde_json::to_vec(&m).ok()) {
                        let _ = tokio::fs::write(&loudness_disk, json).await;
                    }
                }
                if clarity.is_none() {
                    clarity = clarity_analysis::analyze(&pcm, Self::LOUDNESS_RATE, 2);
                    if let Some(json) = clarity.as_ref().and_then(|c| serde_json::to_vec(c).ok()) {
                        let _ = tokio::fs::write(&clarity_disk, json).await;
                    }
                }
            }
        }
        if let Some(m) = loudness {
            if let Ok(mut map) = self.loudness.lock() {
                if map.len() >= 512 {
                    map.clear(); // per-track session cache; a cleared entry is just re-measured
                }
                map.insert(key.to_string(), m);
            }
            (self.log)(&format!("loudness key={key} lufs={:.1} peak={:.3}", m.lufs, m.peak));
        }
        if let Some(ref c) = clarity {
            (self.log)(&format!(
                "clarity key={key} slope={:.2} cutoff={:.0} gains={:?} notches={}",
                c.hi_slope_db_oct,
                c.cutoff_hz,
                c.gains_db,
                c.notches.len()
            ));
            if let Ok(mut map) = self.clarity.lock() {
                if map.len() >= 512 {
                    map.clear(); // per-track session cache; a cleared entry is just re-measured
                }
                map.insert(key.to_string(), c.clone());
            }
        }
        if loudness.is_none() && clarity.is_none() {
            (self.log)(&format!("track analysis key={key} failed"));
        }
        loudness.is_some() || clarity.is_some()
    }

    /// The whole track when it's short or of unknown length beyond 30 s,
    /// otherwise 60 s around the middle.
    fn loudness_window(duration: Option<Duration>) -> (Option<String>, Option<String>) {
        let window = Self::LOUDNESS_WINDOW_SECS;
        match duration.map(|d| d.as_secs_f64()).filter(|&d| d > 0.0) {
            Some(d) if d <= window + 15.0 => (None, None),
            Some(d) => {
                let start = d / 2.0 - window / 2.0;
                (Some(format!("{start:.3}")), Some(format!("{:.3}", start + window)))
            }
            None => (Some("30.000".to_string()), Some(format!("{:.3}", 30.0 + window))),
        }
    }

    // ---- disk cache -----------------------------------------------------------

    fn disk_path(cache_dir: &Path, key: &str) -> PathBuf {
        cache_dir.join(format!("{}.json", Self::fnv(key)))
    }

    async fn from_disk(&self, key: &str) -> Option<TrackAnalysis> {
        let path = Self::disk_path(&self.cache_dir, key);
        let text = tokio::fs::read_to_string(&path).await.ok()?;
        let val: serde_json::Value = serde_json::from_str(&text).ok()?;
        let obj = val.as_object()?;
        if obj.get("key")?.as_str()? != key {
            return None;
        }
        let a_val = obj.get("a")?;
        let parsed = TrackAnalysis::from_json(a_val);
        let clean = sanitize_analysis(parsed);
        if clean.is_none() {
            // Corrupt / older file: drop it so it is rebuilt.
            let _ = tokio::fs::remove_file(&path).await;
        }
        clean
    }

    fn marker_path(&self) -> PathBuf {
        self.cache_dir.join("decode-in-progress")
    }

    fn check_crash_marker(&self) {
        if self.decoder.is_some() {
            return;
        }
        let marker = self.marker_path();
        if marker.exists() {
            self.disabled.store(true, Ordering::SeqCst);
            let _ = std::fs::remove_file(&marker);
            (self.log)(
                "automix analysis off for this session: the previous run ended during an analysis decode",
            );
        }
    }

    async fn set_crash_marker(&self, on: bool) {
        let marker = self.marker_path();
        if on {
            let _ = tokio::fs::create_dir_all(&self.cache_dir).await;
            let content = format!("{} pid={}", Utc::now().to_rfc3339(), std::process::id());
            let _ = tokio::fs::write(&marker, content).await;
        } else if marker.exists() {
            let _ = tokio::fs::remove_file(&marker).await;
        }
    }

    /// FNV-1a 32 over the key plus its length; the JSON also stores the
    /// full key, so a collision just reads as a miss.
    pub fn fnv(s: &str) -> String {
        let mut h: u32 = 0x811c9dc5;
        for &b in s.as_bytes() {
            h ^= b as u32;
            h = h.wrapping_mul(0x01000193);
        }
        format!("{h:x}-{}", s.len())
    }
}

async fn write_to_disk(cache_dir: &Path, key: &str, a: &TrackAnalysis) {
    let _ = tokio::fs::create_dir_all(cache_dir).await;
    let path = AutomixAnalyzer::disk_path(cache_dir, key);
    let payload = serde_json::json!({
        "key": key,
        "a": a.to_json(),
    });
    if let Ok(s) = serde_json::to_string(&payload) {
        let _ = tokio::fs::write(path, s).await;
    }
}

/// Rejects analyses with values no real track produces (NaN, a negative
/// window, an absurd tempo, an unsorted grid) — from a bad decode or a
/// corrupt cache file — and returns the rest unchanged.
pub fn sanitize_analysis(a: Option<TrackAnalysis>) -> Option<TrackAnalysis> {
    let a = a?;
    let ok = |v: f64| v.is_finite();
    if !ok(a.window_start) || !ok(a.window_end) || a.window_end <= a.window_start {
        return None;
    }
    if !ok(a.audible_start) || !ok(a.content_end) {
        return None;
    }
    if a.audible_start < a.window_start - 0.5
        || a.content_end > a.window_end + 0.5
        || a.content_end < a.audible_start
    {
        return None;
    }
    if !ok(a.confidence) || a.confidence < 0.0 || a.confidence > 1.0 {
        return None;
    }
    if !ok(a.bpm) || a.bpm < 0.0 || a.bpm > 260.0 {
        return None;
    }
    if a.bpm > 0.0 && a.bpm < 40.0 {
        return None;
    }
    for i in 1..a.beats.len() {
        if !ok(a.beats[i]) || a.beats[i] <= a.beats[i - 1] {
            return None;
        }
    }
    for i in 1..a.downbeats.len() {
        if !ok(a.downbeats[i]) || a.downbeats[i] <= a.downbeats[i - 1] {
            return None;
        }
    }
    Some(a)
}

// ---- Deferred libmpv C ABI deck for headless PCM decode --------------------

#[repr(C)]
struct MpvEvent {
    event_id: c_int,
    error: c_int,
    reply_userdata: u64,
    data: *mut c_void,
}

#[repr(C)]
struct MpvEventLogMessage {
    prefix: *const c_char,
    level: *const c_char,
    text: *const c_char,
    log_level: c_int,
}

const MPV_EVENT_NONE: c_int = 0;
const MPV_EVENT_LOG_MESSAGE: c_int = 2;
const MPV_EVENT_END_FILE: c_int = 7;

type FnMpvCreate = unsafe extern "C" fn() -> *mut c_void;
type FnMpvInitialize = unsafe extern "C" fn(*mut c_void) -> c_int;
type FnMpvTerminateDestroy = unsafe extern "C" fn(*mut c_void);
type FnMpvSetPropertyString =
    unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int;
type FnMpvCommand = unsafe extern "C" fn(*mut c_void, *const *const c_char) -> c_int;
type FnMpvWaitEvent = unsafe extern "C" fn(*mut c_void, f64) -> *const MpvEvent;
type FnMpvRequestLogMessages = unsafe extern "C" fn(*mut c_void, *const c_char) -> c_int;

struct MpvDeckHandle {
    _lib: Arc<libloading::Library>,
    ctx: Mutex<*mut c_void>,
    mpv_set_property_string: FnMpvSetPropertyString,
    mpv_command: FnMpvCommand,
    mpv_wait_event: FnMpvWaitEvent,
    mpv_terminate_destroy: FnMpvTerminateDestroy,
}

// Safety: libmpv handle calls are externally serialized by MpvSerializer + ctx Mutex.
unsafe impl Send for MpvDeckHandle {}
unsafe impl Sync for MpvDeckHandle {}

impl MpvDeckHandle {
    fn load_library() -> Result<Arc<libloading::Library>, String> {
        super::playback_service::load_libmpv_once()
    }

    fn create(pcm_path: &str, sample_rate: u32, channels: usize) -> Result<Self, String> {
        let lib = Self::load_library()?;
        unsafe {
            let mpv_create: FnMpvCreate = *lib
                .get::<FnMpvCreate>(b"mpv_create\0")
                .map_err(|e| e.to_string())?;
            let mpv_initialize: FnMpvInitialize = *lib
                .get::<FnMpvInitialize>(b"mpv_initialize\0")
                .map_err(|e| e.to_string())?;
            let mpv_terminate_destroy: FnMpvTerminateDestroy = *lib
                .get::<FnMpvTerminateDestroy>(b"mpv_terminate_destroy\0")
                .map_err(|e| e.to_string())?;
            let mpv_set_property_string: FnMpvSetPropertyString = *lib
                .get::<FnMpvSetPropertyString>(b"mpv_set_property_string\0")
                .map_err(|e| e.to_string())?;
            let mpv_command: FnMpvCommand = *lib
                .get::<FnMpvCommand>(b"mpv_command\0")
                .map_err(|e| e.to_string())?;
            let mpv_wait_event: FnMpvWaitEvent = *lib
                .get::<FnMpvWaitEvent>(b"mpv_wait_event\0")
                .map_err(|e| e.to_string())?;
            let mpv_request_log_messages: Option<FnMpvRequestLogMessages> = lib
                .get::<FnMpvRequestLogMessages>(b"mpv_request_log_messages\0")
                .ok()
                .map(|s| *s);

            let ctx = mpv_create();
            if ctx.is_null() {
                return Err("mpv_create returned null".to_string());
            }

            let set_prop = |k: &str, v: &str| {
                if let (Ok(ck), Ok(cv)) = (CString::new(k), CString::new(v)) {
                    let _ = mpv_set_property_string(ctx, ck.as_ptr(), cv.as_ptr());
                }
            };

            set_prop("vo", "null");
            set_prop("title", "LastWave Analysis");
            set_prop("cache", "no");
            set_prop("demuxer-max-bytes", &(4 * 1024 * 1024).to_string());

            // Order matters: the output is chosen when audio first starts.
            set_prop("ao", "pcm");
            set_prop("ao-pcm-file", pcm_path);
            set_prop("ao-pcm-waveheader", "no");
            set_prop("untimed", "yes");
            set_prop("audio-samplerate", &sample_rate.to_string());
            set_prop("audio-channels", if channels == 2 { "stereo" } else { "mono" });
            set_prop("audio-format", "s16");
            set_prop("vid", "no");
            set_prop("replaygain", "no");
            set_prop("af", "");
            set_prop("volume", "100");
            set_prop("stream-lavf-o", "timeout=15000000");

            if let Some(req_log) = mpv_request_log_messages {
                if let Ok(lvl) = CString::new("error") {
                    let _ = req_log(ctx, lvl.as_ptr());
                }
            }

            if mpv_initialize(ctx) < 0 {
                mpv_terminate_destroy(ctx);
                return Err("mpv_initialize failed".to_string());
            }

            Ok(Self {
                _lib: lib,
                ctx: Mutex::new(ctx),
                mpv_set_property_string,
                mpv_command,
                mpv_wait_event,
                mpv_terminate_destroy,
            })
        }
    }

    fn open_media(
        &self,
        url: &str,
        headers_joined: Option<&str>,
        start: Option<&str>,
        end: Option<&str>,
    ) -> bool {
        let Ok(guard) = self.ctx.lock() else {
            return false;
        };
        let ctx = *guard;
        if ctx.is_null() {
            return false;
        }
        unsafe {
            if let Some(hdrs) = headers_joined {
                if let (Ok(ck), Ok(cv)) =
                    (CString::new("http-header-fields"), CString::new(hdrs))
                {
                    let _ = (self.mpv_set_property_string)(ctx, ck.as_ptr(), cv.as_ptr());
                }
            }
            if let Some(s) = start {
                if let (Ok(ck), Ok(cv)) = (CString::new("start"), CString::new(s)) {
                    let _ = (self.mpv_set_property_string)(ctx, ck.as_ptr(), cv.as_ptr());
                }
            }
            if let Some(e) = end {
                if let (Ok(ck), Ok(cv)) = (CString::new("end"), CString::new(e)) {
                    let _ = (self.mpv_set_property_string)(ctx, ck.as_ptr(), cv.as_ptr());
                }
            }
            let Ok(c_cmd) = CString::new("loadfile") else {
                return false;
            };
            let Ok(c_url) = CString::new(url) else {
                return false;
            };
            let args = [c_cmd.as_ptr(), c_url.as_ptr(), std::ptr::null()];
            (self.mpv_command)(ctx, args.as_ptr()) >= 0
        }
    }

    fn wait_until_done(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return false;
            }
            let wait_s = remaining.as_secs_f64().min(0.25);
            let ctx = {
                let Ok(guard) = self.ctx.lock() else {
                    return false;
                };
                *guard
            };
            if ctx.is_null() {
                return false;
            }
            unsafe {
                let ev = (self.mpv_wait_event)(ctx, wait_s);
                if ev.is_null() {
                    continue;
                }
                let ev_ref = &*ev;
                match ev_ref.event_id {
                    MPV_EVENT_NONE => continue,
                    MPV_EVENT_END_FILE => return ev_ref.error >= 0,
                    MPV_EVENT_LOG_MESSAGE => {
                        if !ev_ref.data.is_null() {
                            let msg = &*(ev_ref.data as *const MpvEventLogMessage);
                            if !msg.text.is_null() {
                                let t = CStr::from_ptr(msg.text).to_string_lossy().to_lowercase();
                                if !t.contains("filter")
                                    && (t.contains("failed to open") || t.contains("tcp:"))
                                {
                                    return false;
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn stop_and_destroy(&self) {
        let Ok(mut guard) = self.ctx.lock() else {
            return;
        };
        let ctx = *guard;
        if ctx.is_null() {
            return;
        }
        *guard = std::ptr::null_mut();
        unsafe {
            if let Ok(c_stop) = CString::new("stop") {
                let args = [c_stop.as_ptr(), std::ptr::null()];
                let _ = (self.mpv_command)(ctx, args.as_ptr());
            }
            (self.mpv_terminate_destroy)(ctx);
        }
    }
}

impl Drop for MpvDeckHandle {
    fn drop(&mut self) {
        self.stop_and_destroy();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;
    use std::sync::atomic::AtomicUsize;

    /// Plays a stereo tone pair through the vocal control in the libmpv this platform ships, and
    /// returns the (middle, sides) levels of `hz` in dB against the untouched signal.
    fn vocal_control_gain(level: i64, hz: f64) -> (f64, f64) {
        const SR: usize = 48_000;
        let dir = std::env::temp_dir().join(format!("lw-vocals-{}-{level}-{hz}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let tone = |f: f64, i: usize| (2.0 * PI * f * i as f64 / SR as f64).sin() * 6000.0;
        let mut pcm = Vec::with_capacity(SR * 4);
        for i in 0..SR {
            // 1.5x apart so the middle and the sides can be told from one another.
            let (mid, side) = (tone(hz, i), tone(hz * 1.5, i));
            pcm.extend(((mid + side) as i16).to_le_bytes());
            pcm.extend(((mid - side) as i16).to_le_bytes());
        }
        let mut wav = Vec::new();
        wav.extend(b"RIFF");
        wav.extend((36 + pcm.len() as u32).to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16u32.to_le_bytes());
        wav.extend(1u16.to_le_bytes());
        wav.extend(2u16.to_le_bytes());
        wav.extend((SR as u32).to_le_bytes());
        wav.extend((SR as u32 * 4).to_le_bytes());
        wav.extend(4u16.to_le_bytes());
        wav.extend(16u16.to_le_bytes());
        wav.extend(b"data");
        wav.extend((pcm.len() as u32).to_le_bytes());
        wav.extend(&pcm);
        let (input, output) = (dir.join("in.wav"), dir.join("out.pcm"));
        std::fs::write(&input, wav).unwrap();

        let deck = MpvDeckHandle::create(&output.to_string_lossy(), SR as u32, 2).expect("libmpv loads");
        let af = CString::new(crate::audio::eq_dsp::vocal_af(level)).unwrap();
        let matrix = CString::new(crate::audio::eq_dsp::MID_SIDE_MATRIX).unwrap();
        for (name, value) in [(c"audio-swresample-o", &matrix), (c"af", &af)] {
            let ctx = *deck.ctx.lock().unwrap();
            let set = unsafe { (deck.mpv_set_property_string)(ctx, name.as_ptr(), value.as_ptr()) };
            assert!(set >= 0, "libmpv refused {value:?}");
        }
        assert!(deck.open_media(&input.to_string_lossy(), None, None, None));
        assert!(deck.wait_until_done(Duration::from_secs(20)));
        deck.stop_and_destroy();

        let out = std::fs::read(&output).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let frames: Vec<(f64, f64)> = out
            .chunks_exact(4)
            .map(|c| {
                let l = i16::from_le_bytes([c[0], c[1]]) as f64;
                let r = i16::from_le_bytes([c[2], c[3]]) as f64;
                ((l + r) / 2.0, (l - r) / 2.0)
            })
            .collect();
        assert!(frames.len() > SR * 3 / 4, "played {} frames", frames.len());
        // The middle half, away from the filters settling at the edges.
        let window = &frames[SR / 4..SR * 3 / 4];
        let level_of = |f: f64, pick: fn(&(f64, f64)) -> f64| {
            let (mut re, mut im) = (0.0, 0.0);
            for (i, frame) in window.iter().enumerate() {
                let phase = 2.0 * PI * f * i as f64 / SR as f64;
                re += pick(frame) * phase.cos();
                im += pick(frame) * phase.sin();
            }
            let amplitude = 2.0 * re.hypot(im) / window.len() as f64;
            20.0 * (amplitude.max(0.01) / 6000.0).log10()
        };
        (level_of(hz, |f| f.0), level_of(hz * 1.5, |f| f.1))
    }

    #[test]
    fn vocal_control_works_in_the_shipped_libmpv() {
        let (vocals, sides) = vocal_control_gain(-100, 1000.0);
        assert!(vocals < -18.0 && sides.abs() < 1.0, "instrumental: {vocals:.1} / {sides:.1} dB");
        let (bass, _) = vocal_control_gain(-100, 60.0);
        assert!(bass.abs() < 3.0, "instrumental bass: {bass:.1} dB");
        let (vocals, sides) = vocal_control_gain(100, 1000.0);
        assert!(vocals.abs() < 2.0 && sides < -18.0, "vocals: {vocals:.1} / {sides:.1} dB");
        let (vocals, _) = vocal_control_gain(-50, 1000.0);
        assert!((-18.0..-8.0).contains(&vocals), "half: {vocals:.1} dB");
    }

    fn make_sine_clicks(sr: u32, seconds: f64) -> Vec<i16> {
        let len = (sr as f64 * seconds) as usize;
        let mut pcm = vec![0_i16; len];
        let mut t = 0.2_f64;
        while t < seconds {
            let start = (t * sr as f64) as usize;
            let dur = (0.04 * sr as f64) as usize;
            for i in 0..dur {
                if start + i >= len {
                    break;
                }
                let env = (-8.0 * i as f64 / dur as f64).exp();
                let s = (2.0 * PI * 85.0 * i as f64 / sr as f64).sin() * 0.8;
                pcm[start + i] = (s * env * 28000.0).clamp(-32767.0, 32767.0) as i16;
            }
            t += 0.5;
        }
        pcm
    }

    #[test]
    fn source_id_and_sanitize_checks() {
        assert_eq!(
            AutomixAnalyzer::source_id("youtube:abc123:high"),
            "youtube:abc123"
        );
        assert_eq!(AutomixAnalyzer::source_id("addon:xyz"), "addon:xyz");

        let valid = TrackAnalysis {
            window_start: 0.0,
            window_end: 30.0,
            bpm: 120.0,
            confidence: 0.8,
            beats: vec![0.5, 1.0],
            downbeats: vec![0.5],
            audible_start: 0.1,
            content_end: 29.8,
            energy_db: vec![-12.0],
            energy_hop: 0.5,
        };
        assert!(sanitize_analysis(Some(valid.clone())).is_some());

        let mut bad_bpm = valid.clone();
        bad_bpm.bpm = 30.0;
        assert!(sanitize_analysis(Some(bad_bpm)).is_none());

        let mut unsorted_beats = valid;
        unsorted_beats.beats = vec![2.0, 1.0];
        assert!(sanitize_analysis(Some(unsorted_beats)).is_none());
    }

    #[tokio::test]
    async fn analyzer_caches_in_memory_and_on_disk_and_disables_after_failures() {
        let dir = std::env::temp_dir().join(format!("lw_automix_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_hook = Arc::clone(&calls);

        let hook: DecoderHook = Arc::new(move |_side, _url, _hdrs, _dur| {
            let calls_inner = Arc::clone(&calls_hook);
            Box::pin(async move {
                let n = calls_inner.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    Some(make_sine_clicks(AutomixAnalyzer::SAMPLE_RATE, 24.0))
                } else {
                    None
                }
            })
        });

        let serializer = Arc::new(MutexMpvSerializer::default());
        let log: LogHook = Arc::new(|_| {});
        let analyzer = Arc::new(AutomixAnalyzer::new(
            serializer,
            log,
            Some(dir.clone()),
            None,
            Some(hook),
        ));

        let k1 = AutomixAnalyzer::key_for("q1", "addon:1", AnalysisSide::Head);
        let res1 = analyzer
            .request(
                k1.clone(),
                AnalysisSide::Head,
                "http://example.com/a.flac".into(),
                HashMap::new(),
                Duration::from_secs(120),
            )
            .await;
        assert!(res1.is_some());
        assert!(analyzer.cached(&k1).is_some());
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // Give spawned disk write a moment, then verify cached hit doesn't re-decode
        let res2 = analyzer
            .request(
                k1.clone(),
                AnalysisSide::Head,
                "http://example.com/a.flac".into(),
                HashMap::new(),
                Duration::from_secs(120),
            )
            .await;
        assert!(res2.is_some());
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // Trigger 4 consecutive failures to trip auto-disable
        for i in 0..4 {
            let kf = format!("fail|{i}");
            let r = analyzer
                .request(
                    kf,
                    AnalysisSide::Head,
                    "http://example.com/fail.flac".into(),
                    HashMap::new(),
                    Duration::from_secs(60),
                )
                .await;
            assert!(r.is_none());
        }
        assert!(analyzer.disabled());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_pcm_i16_capped_decodes_valid_pcm_and_drops_trailing_odd_frame_bytes() {
        let dir = std::env::temp_dir().join(format!("lw_pcm_cap_ok_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sample.pcm");

        // 2 stereo frames (8 bytes) + 3 trailing incomplete bytes
        let mut raw = Vec::new();
        for s in [1_i16, -2, 300, -400] {
            raw.extend_from_slice(&s.to_le_bytes());
        }
        raw.extend_from_slice(&[0xAA, 0xBB, 0xCC]);
        std::fs::write(&path, &raw).unwrap();

        let decoded = read_pcm_i16_capped(&path, 1, 2, 1, 1024).expect("valid pcm");
        assert_eq!(decoded, vec![1, -2, 300, -400]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_pcm_i16_capped_rejects_oversized_file() {
        let dir = std::env::temp_dir().join(format!("lw_pcm_cap_big_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("oversized.pcm");
        std::fs::write(&path, vec![0u8; 64]).unwrap();

        assert!(read_pcm_i16_capped(&path, 1, 1, 0, 32).is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_pcm_i16_capped_handles_chunk_boundary_carry() {
        let dir = std::env::temp_dir().join(format!("lw_pcm_cap_chunk_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("chunk.pcm");
        // Larger than the 64 KiB read buffer to exercise multi-read streaming
        let sample_count = 40_000usize;
        let expected: Vec<i16> = (0..sample_count).map(|i| (i as i16).wrapping_mul(3)).collect();
        let mut bytes = Vec::with_capacity(sample_count * 2);
        for &s in &expected {
            bytes.extend_from_slice(&s.to_le_bytes());
        }
        std::fs::write(&path, &bytes).unwrap();

        let decoded =
            read_pcm_i16_capped(&path, 1, 1, 1, (bytes.len() as u64) + 16).expect("valid pcm");
        assert_eq!(decoded, expected);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn insert_bounded_clears_at_cap_and_preserves_existing_membership() {
        let mut set = HashSet::new();
        for i in 0..MAX_SESSION_SET_ENTRIES {
            assert!(insert_bounded(&mut set, format!("k{i}")));
        }
        assert_eq!(set.len(), MAX_SESSION_SET_ENTRIES);
        // Existing member returns false and does not clear the set
        assert!(!insert_bounded(&mut set, "k0".to_string()));
        assert_eq!(set.len(), MAX_SESSION_SET_ENTRIES);
        // New member beyond cap clears and inserts only itself
        assert!(insert_bounded(&mut set, "overflow".to_string()));
        assert_eq!(set.len(), 1);
        assert!(set.contains("overflow"));
    }

    #[test]
    fn temp_pcm_guard_removes_file_on_drop() {
        let dir = std::env::temp_dir().join(format!("lw_pcm_guard_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("temp.pcm");
        std::fs::write(&path, [1u8, 2, 3, 4]).unwrap();
        assert!(path.exists());

        {
            let _guard = TempPcmGuard(path.clone());
        }
        assert!(!path.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mpv_deck_handle_drop_is_idempotent_and_cleans_up_without_explicit_stop() {
        let dir = std::env::temp_dir().join(format!("lw_mpv_drop_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // Explicit stop_and_destroy() followed by Drop must be a safe no-op (no double-free).
        let out1 = dir.join("drop1.pcm");
        {
            let deck = MpvDeckHandle::create(&out1.to_string_lossy(), 48_000, 2)
                .expect("libmpv loads");
            deck.stop_and_destroy();
            assert!(deck.ctx.lock().unwrap().is_null());
        }

        // Dropping directly without calling stop_and_destroy() must run Drop cleanly.
        let out2 = dir.join("drop2.pcm");
        {
            let deck = MpvDeckHandle::create(&out2.to_string_lossy(), 48_000, 2)
                .expect("libmpv loads");
            assert!(!deck.ctx.lock().unwrap().is_null());
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}
