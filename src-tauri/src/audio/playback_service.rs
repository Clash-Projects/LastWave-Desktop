//! Desktop playback service built on deferred-loaded libmpv.
//!
//! - Dual-deck libmpv (`_player` + `_standbyPlayer`) with deferred initialization,
//!   pinned mpv cache dir, extended demuxer buffering, and ffmpeg reconnect.
//! - Resolution fast path: local download -> lossless backend -> YouTube race ->
//!   same-tier / YouTube retry -> unavailable skip.
//! - Gapless, Crossfade (3-12s), and beat-matched / phase-locked AutoMix with
//!   `MixGuard` watchdog and `MixFaultBudget` step-down.
//! - WASAPI exclusive overlap guard, hardware-to-software volume fallback,
//!   auto-pause/device-recovery on endpoint disconnect or monitor sleep.
//! - Full DSP filter chain (graphic EQ + Scaletempo +
//!   `@lwdj` live mix EQ + ReplayGain loudness).
//! - Queue, shuffle/repeat, speed/pitch, sleep timer, endless radio, session
//!   persistence, Last.fm scrobbling, YT watch history, and SMTC/MPRIS hooks.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::{CStr, CString};
use std::future::Future;
use std::os::raw::{c_char, c_int, c_void};
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use chrono::Utc;
use regex::Regex;
use serde_json::{Map, Value};
use tokio::sync::{mpsc, Mutex as AsyncMutex};
use tokio::task::JoinHandle;

use crate::audio::audio_graph::merge_af_chains;
use crate::audio::automix_analyzer::{AnalysisSide, AutomixAnalyzer, LogHook, MpvSerializer, WantedHook};
use crate::audio::clarity_analysis::ClarityProfile;
use crate::audio::eq_dsp::{
    clarity_lavfi, clarity_live_commands, reverb_af, uses_mid_side, vocal_af, MID_SIDE_MATRIX,
};

/// Turns the real-time clarity analysis (spectrum tap) on or off.
pub type LiveClarityHook = Arc<dyn Fn(bool) + Send + Sync>;
use crate::audio::dj_mix_planner::{DjBeatLock, DjEq, DjMixPlan, DjMixPlanner};
use crate::audio::loudness::LoudnessMath;
use crate::audio::mix_guard::{check_mix, DeckReading, MixFaultBudget, MixGuardInput, MixRepair};
use crate::audio::mix_planner::{is_filter_graph_error, MixPlan, MixPlanner, MixStyle, MixTrackInfo};
use crate::audio::mpris_service::{MprisAction, MprisControlHandler, MprisService};
use crate::audio::mpv_paths::{ensure_dir_exists_async, mpv_cache_dir_path};
use crate::audio::output_controller::PlaybackOutputSink;
use crate::audio::smtc_service::{MediaControlAction, SmtcService};
use crate::audio::wasapi_engine::wasapi_log;
use crate::extractor::innertube_api::{InnerTubeMusicApi, YouTubeMusicTrack};
use crate::integrations::artwork::official_artwork_service::OfficialArtworkService;
use crate::integrations::lastfm::scrobble_repository::ScrobbleRepository;
use crate::models::dac_device::DacDevice;
use crate::models::pcm_format::{mpv_format_is_float, mpv_sample_format, pcm_from_mpv_out_params, PcmFormat};
use crate::models::player_state::PlayerSnapshot;
use crate::models::stream_models::{
    AudioQualityTiers, PlayableTrack, RepeatMode, ResolvedStream, ResolvedStreamCache,
};
use crate::storage::app_database::AppDatabase;
use crate::storage::download_manager::DownloadManager;
use crate::storage::prefs::Prefs;
use crate::storage::trace_crumb::TraceCrumb;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

const PLAYBACK_FADE_DURATION: Duration = Duration::from_millis(200);

#[derive(Clone, Copy)]
pub(crate) enum TrackLoad {
    Wait,
    Background,
}

/// One row of a queue sent by the paired phone.
pub(crate) enum QueueEntry {
    /// Position in the queue version the phone last saw.
    Keep(usize),
    New(PlayableTrack),
}

// ---- Injection Traits & Adapters ------------------------------------------

#[derive(Debug, Clone)]
pub enum LosslessResolveError {
    Quota(String),
    Other(String),
}

/// Lossless addon / catalog resolver contract injected into [`PlaybackService`].
pub trait LosslessSourceBackend: Send + Sync {
    fn is_configured(&self) -> bool;

    fn resolve_stream<'a>(
        &'a self,
        title: &'a str,
        artist: &'a str,
        album: &'a str,
        expected_duration_seconds: i64,
        preferred_quality: i64,
    ) -> BoxFuture<'a, Result<Option<ResolvedStream>, LosslessResolveError>>;

    fn invalidate_stream(&self, title: &str, artist: &str);

    fn clear_stream_cache(&self);
}

#[derive(Debug, Default)]
pub struct NoopLosslessBackend;

impl LosslessSourceBackend for NoopLosslessBackend {
    fn is_configured(&self) -> bool {
        false
    }

    fn resolve_stream<'a>(
        &'a self,
        _title: &'a str,
        _artist: &'a str,
        _album: &'a str,
        _expected_duration_seconds: i64,
        _preferred_quality: i64,
    ) -> BoxFuture<'a, Result<Option<ResolvedStream>, LosslessResolveError>> {
        Box::pin(async { Ok(None) })
    }

    fn invalidate_stream(&self, _title: &str, _artist: &str) {}

    fn clear_stream_cache(&self) {}
}

pub type SpotifyRadioFn =
    Arc<dyn Fn(PlayableTrack) -> BoxFuture<'static, Option<Vec<PlayableTrack>>> + Send + Sync>;
pub type AddonQuotaNoticeFn = Arc<dyn Fn(&str) + Send + Sync>;
pub type SnapshotListenerFn = Arc<dyn Fn(&PlayerSnapshot) + Send + Sync>;

/// Thin prefs adapter mirroring `PrefsHandle` in Dart.
#[derive(Clone)]
pub struct PrefsHandle {
    prefs: Arc<Prefs>,
}

impl PrefsHandle {
    pub fn new(prefs: Arc<Prefs>) -> Self {
        Self { prefs }
    }

    pub fn prefer_lossless(&self) -> bool {
        self.prefs.prefer_lossless()
    }
    pub fn lossless_quality(&self) -> i64 {
        self.prefs.lossless_quality()
    }
    pub fn jiosaavn_enabled(&self) -> bool {
        self.prefs.jiosaavn_enabled()
    }
    pub fn scrobble_percent(&self) -> i64 {
        self.prefs.scrobble_percent()
    }
    pub fn scrobbler_enabled(&self) -> bool {
        self.prefs.scrobbler_enabled()
    }
    pub fn crossfade_enabled(&self) -> bool {
        self.prefs.crossfade_enabled()
    }
    pub fn crossfade_seconds(&self) -> i64 {
        self.prefs.crossfade_seconds()
    }
    pub fn wasapi_exclusive(&self) -> bool {
        self.prefs.wasapi_exclusive()
    }
    pub fn loudness_mode(&self) -> String {
        self.prefs.loudness_mode()
    }
    pub fn auto_mix_enabled(&self) -> bool {
        self.prefs.auto_mix_enabled()
    }
    pub fn auto_mix_bars(&self) -> i64 {
        self.prefs.auto_mix_bars()
    }
    pub fn auto_mix_spectral(&self) -> bool {
        self.prefs.auto_mix_spectral()
    }
    pub fn equalizer_enabled(&self) -> bool {
        self.prefs.equalizer_enabled()
    }
    pub fn recommendation_source(&self) -> String {
        self.prefs.recommendation_source()
    }
    pub fn recommendation_mode(&self) -> String {
        self.prefs.recommendation_mode()
    }
    pub fn raw_prefs(&self) -> &Arc<Prefs> {
        &self.prefs
    }
}

/// Thin session persistence adapter mirroring `SessionStore` in Dart.
#[derive(Clone)]
pub struct SessionStore {
    db: Arc<AppDatabase>,
}

impl SessionStore {
    pub fn new(db: Arc<AppDatabase>) -> Self {
        Self { db }
    }

    pub fn load(&self) -> Map<String, Value> {
        self.db.load_playback_session()
    }

    pub fn save(&self, payload: &Map<String, Value>) {
        self.db.save_playback_session(payload);
    }

    pub fn clear(&self) {
        self.db.clear_playback_session();
    }

    pub fn record_local_play(
        &self,
        title: &str,
        artist: &str,
        album: &str,
        duration_ms: i64,
        artwork_url: &str,
    ) {
        self.db
            .record_local_play(title, artist, album, duration_ms, artwork_url);
    }

    pub fn update_latest_local_play_duration(
        &self,
        title: &str,
        artist: &str,
        duration_ms: i64,
    ) {
        self.db
            .update_latest_local_play_duration(title, artist, duration_ms);
    }

    pub fn record_track_completion(&self, title: &str, artist: &str, is_replay: bool, now_ms: i64) {
        self.db
            .record_track_completion(title, artist, is_replay, now_ms);
    }

    pub fn record_track_early_skip(
        &self,
        title: &str,
        artist: &str,
        played_ms: i64,
        now_ms: i64,
    ) -> bool {
        self.db
            .record_track_early_skip(title, artist, played_ms, now_ms)
    }

    pub fn load_track_behavior_signals(
        &self,
        limit: usize,
    ) -> HashMap<String, crate::integrations::feed::hybrid_ranker::TrackBehaviorSignal> {
        self.db.load_track_behavior_signals(limit)
    }
}

// ---- MpvDeck Abstraction & Deferred libmpv C ABI --------------------------

#[derive(Debug, Clone)]
pub struct DeckLog {
    pub prefix: String,
    pub level: String,
    pub text: String,
}

#[derive(Debug, Clone)]
pub enum DeckEvent {
    Playing(bool),
    Buffering(bool),
    Position(Duration),
    Buffered(Duration),
    DurationChanged(Duration),
    Volume(f64),
    Rate(f64),
    AudioParams,
    Completed,
    Log(DeckLog),
    Error(String),
}

#[derive(Debug, Clone, Copy, Default)]
pub struct DeckState {
    pub playing: bool,
    pub buffering: bool,
    pub position: Duration,
    pub buffered: Duration,
    pub duration: Duration,
    pub volume: f64,
    pub rate: f64,
}

#[derive(Debug, Clone)]
pub struct DeckConfig {
    pub role: &'static str,
    pub title: &'static str,
    pub buffer_bytes: usize,
    pub demuxer_max_bytes: &'static str,
    pub demuxer_max_back_bytes: &'static str,
    pub timed_mix_enabled: bool,
    pub initial_af: String,
    pub initial_audio_device: String,
    pub debug_ao: Option<String>,
    pub log_file: Option<PathBuf>,
    pub cache_dir: String,
}

pub trait MpvDeck: Send + Sync {
    fn id(&self) -> u64;
    fn state(&self) -> DeckState;
    fn set_property(&self, name: &str, value: &str) -> Result<(), String>;
    fn get_property(&self, name: &str) -> Option<String>;
    fn command(&self, args: &[&str]) -> Result<(), String>;
    fn open(
        &self,
        url: &str,
        headers: &HashMap<String, String>,
        start: Option<Duration>,
        play: bool,
    ) -> Result<(), String>;
    fn play(&self) -> Result<(), String>;
    fn pause(&self) -> Result<(), String>;
    fn play_or_pause(&self) -> Result<(), String>;
    fn stop(&self) -> Result<(), String>;
    fn seek(&self, position: Duration) -> Result<(), String>;
    fn set_volume(&self, volume: f64) -> Result<(), String>;
    fn set_rate(&self, rate: f64) -> Result<(), String>;
    fn set_audio_device(&self, device: &str) -> Result<(), String>;
    fn subscribe_events(&self) -> Option<mpsc::UnboundedReceiver<DeckEvent>>;
    fn dispose(&self);
}

pub trait MpvDeckFactory: Send + Sync {
    fn create(&self, config: DeckConfig) -> Result<Arc<dyn MpvDeck>, String>;
}

#[derive(Default)]
pub struct LibmpvDeckFactory;

impl MpvDeckFactory for LibmpvDeckFactory {
    fn create(&self, config: DeckConfig) -> Result<Arc<dyn MpvDeck>, String> {
        let deck = LibmpvDeck::create(config)?;
        Ok(Arc::new(deck))
    }
}

static NEXT_DECK_ID: AtomicU64 = AtomicU64::new(1);

#[repr(C)]
struct RawMpvEvent {
    event_id: c_int,
    error: c_int,
    reply_userdata: u64,
    data: *mut c_void,
}

#[repr(C)]
struct RawMpvEventProperty {
    name: *const c_char,
    format: c_int,
    data: *mut c_void,
}

#[repr(C)]
struct RawMpvEventLogMessage {
    prefix: *const c_char,
    level: *const c_char,
    text: *const c_char,
    log_level: c_int,
}

#[repr(C)]
struct RawMpvEventEndFile {
    reason: c_int,
    error: c_int,
    playlist_entry_id: i64,
    playlist_insert_id: i64,
    playlist_insert_num_entries: c_int,
}

const MPV_EVENT_NONE: c_int = 0;
const MPV_EVENT_SHUTDOWN: c_int = 1;
const MPV_EVENT_LOG_MESSAGE: c_int = 2;
const MPV_EVENT_START_FILE: c_int = 6;
const MPV_EVENT_END_FILE: c_int = 7;
const MPV_EVENT_AUDIO_RECONFIG: c_int = 18;
const MPV_EVENT_PROPERTY_CHANGE: c_int = 22;

const MPV_FORMAT_STRING: c_int = 1;
const MPV_FORMAT_FLAG: c_int = 3;
const MPV_FORMAT_DOUBLE: c_int = 5;

const MPV_END_FILE_REASON_EOF: c_int = 0;
const MPV_END_FILE_REASON_ERROR: c_int = 4;

type FnMpvCreate = unsafe extern "C" fn() -> *mut c_void;
type FnMpvInitialize = unsafe extern "C" fn(*mut c_void) -> c_int;
type FnMpvTerminateDestroy = unsafe extern "C" fn(*mut c_void);
type FnMpvSetPropertyString =
    unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int;
type FnMpvGetPropertyString = unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_char;
type FnMpvFree = unsafe extern "C" fn(*mut c_void);
type FnMpvCommand = unsafe extern "C" fn(*mut c_void, *const *const c_char) -> c_int;
type FnMpvWaitEvent = unsafe extern "C" fn(*mut c_void, f64) -> *const RawMpvEvent;
type FnMpvObserveProperty =
    unsafe extern "C" fn(*mut c_void, u64, *const c_char, c_int) -> c_int;
type FnMpvRequestLogMessages = unsafe extern "C" fn(*mut c_void, *const c_char) -> c_int;
type FnMpvWakeup = unsafe extern "C" fn(*mut c_void);

struct LibmpvCtxPtr(*mut c_void);
unsafe impl Send for LibmpvCtxPtr {}
unsafe impl Sync for LibmpvCtxPtr {}

pub struct LibmpvDeck {
    id: u64,
    _lib: Arc<libloading::Library>,
    ctx: Mutex<Option<LibmpvCtxPtr>>,
    state: Arc<Mutex<DeckState>>,
    event_rx: Mutex<Option<mpsc::UnboundedReceiver<DeckEvent>>>,
    stop_flag: Arc<AtomicBool>,
    worker: Mutex<Option<std::thread::JoinHandle<()>>>,
    mpv_set_property_string: FnMpvSetPropertyString,
    mpv_get_property_string: FnMpvGetPropertyString,
    mpv_free: FnMpvFree,
    mpv_command: FnMpvCommand,
    mpv_terminate_destroy: FnMpvTerminateDestroy,
    mpv_wakeup: Option<FnMpvWakeup>,
}

static SHARED_LIBMPV: OnceLock<Result<Arc<libloading::Library>, String>> = OnceLock::new();

pub(crate) fn load_libmpv_once() -> Result<Arc<libloading::Library>, String> {
    let res = SHARED_LIBMPV.get_or_init(|| {
        #[cfg(target_os = "windows")]
        let names = ["libmpv-2.dll", "mpv-2.dll", "libmpv.dll"];
        #[cfg(target_os = "macos")]
        let names = ["@rpath/Mpv.framework/Mpv", "Mpv.framework/Mpv", "libmpv.2.dylib", "libmpv.dylib"];
        #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
        let names = ["libmpv.so.2", "libmpv.so.1", "libmpv.so"];

        let mut errors = Vec::new();
        // Prefer the version shipped with the app over an unrelated system install.
        for dir in crate::audio::mpv_paths::libmpv_search_dirs() {
            for name in names {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    match load_libmpv_path(&candidate) {
                        Ok(lib) => return Ok(Arc::new(lib)),
                        Err(err) => errors.push(format!("{}: {err}", candidate.display())),
                    }
                }
            }
        }

        for name in names {
            match unsafe { libloading::Library::new(name) } {
                Ok(lib) => return Ok(Arc::new(lib)),
                Err(err) => errors.push(format!("{name}: {err}")),
            }
        }

        Err(format!("could not load libmpv shared library\n{}", errors.join("\n")))
    });
    res.clone()
}

fn load_libmpv_path(path: &std::path::Path) -> Result<libloading::Library, String> {
    #[cfg(target_os = "windows")]
    {
        // Resolve dependent DLLs beside libmpv as well as in standard system locations.
        // LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR requires an absolute path.
        let path = path.canonicalize().map_err(|e| e.to_string())?;
        use libloading::os::windows::{LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR};
        unsafe {
            libloading::os::windows::Library::load_with_flags(
                path,
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
            )
                .map(Into::into)
                .map_err(|e| e.to_string())
        }
    }
    #[cfg(not(target_os = "windows"))]
    unsafe {
        libloading::Library::new(path).map_err(|e| e.to_string())
    }
}

impl LibmpvDeck {
    fn create(config: DeckConfig) -> Result<Self, String> {
        let lib = load_libmpv_once()?;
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
            let mpv_get_property_string: FnMpvGetPropertyString = *lib
                .get::<FnMpvGetPropertyString>(b"mpv_get_property_string\0")
                .map_err(|e| e.to_string())?;
            let mpv_free: FnMpvFree = *lib
                .get::<FnMpvFree>(b"mpv_free\0")
                .map_err(|e| e.to_string())?;
            let mpv_command: FnMpvCommand = *lib
                .get::<FnMpvCommand>(b"mpv_command\0")
                .map_err(|e| e.to_string())?;
            let mpv_wait_event: FnMpvWaitEvent = *lib
                .get::<FnMpvWaitEvent>(b"mpv_wait_event\0")
                .map_err(|e| e.to_string())?;
            let mpv_observe_property: FnMpvObserveProperty = *lib
                .get::<FnMpvObserveProperty>(b"mpv_observe_property\0")
                .map_err(|e| e.to_string())?;
            let mpv_request_log_messages: Option<FnMpvRequestLogMessages> = lib
                .get::<FnMpvRequestLogMessages>(b"mpv_request_log_messages\0")
                .ok()
                .map(|s| *s);
            let mpv_wakeup: Option<FnMpvWakeup> = lib
                .get::<FnMpvWakeup>(b"mpv_wakeup\0")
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

            // 1. Strip unused subsystems on audio deck
            set_prop("vid", "no");
            set_prop("vo", "null");
            set_prop("title", config.title);
            set_prop("audio-display", "no");
            set_prop("cover-art-auto", "no");
            set_prop("osc", "no");
            set_prop("osd-level", "0");
            set_prop("sub-auto", "no");
            set_prop("sid", "no");
            set_prop("load-scripts", "no");
            set_prop("ytdl", "no");
            set_prop("config", "no");
            set_prop("save-position-on-quit", "no");
            set_prop("terminal", "no");
            set_prop("input-default-bindings", "no");
            set_prop("input-vo-keyboard", "no");

            // 2. Demuxer ring-buffer caps, cache dir, reconnect & audio buffer
            set_prop("gapless-audio", "yes");
            set_prop("prefetch-playlist", "yes");
            set_prop("cache", "yes");
            set_prop("cache-on-disk", "yes");
            if !config.cache_dir.is_empty() {
                let _ = std::fs::create_dir_all(&config.cache_dir);
                set_prop("cache-dir", &config.cache_dir);
            }
            set_prop("demuxer-max-bytes", config.demuxer_max_bytes);
            set_prop("demuxer-max-back-bytes", config.demuxer_max_back_bytes);
            set_prop("demuxer-donate-buffer", "no");
            set_prop("cache-secs", "10");
            set_prop("demuxer-readahead-secs", "8");
            set_prop("cache-pause-wait", "1");
            set_prop("ad-lavc-threads", "1");
            set_prop(
                "audio-buffer",
                if config.timed_mix_enabled { "0.2" } else { "0.4" },
            );
            set_prop(
                "stream-lavf-o",
                "timeout=15000000,reconnect=1,reconnect_streamed=1,reconnect_delay_max=5",
            );
            if let Some(ref ao) = config.debug_ao {
                set_prop("ao", ao);
            }
            if !config.initial_audio_device.is_empty() && config.initial_audio_device != "auto" {
                set_prop("audio-device", &config.initial_audio_device);
            }
            if !config.initial_af.is_empty() {
                set_prop("af", &config.initial_af);
            }
            if let Some(ref lf) = config.log_file {
                if let Some(parent) = lf.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                set_prop("log-file", &lf.to_string_lossy());
            }
            if let Some(req_log) = mpv_request_log_messages {
                if let Ok(lvl) = CString::new("error") {
                    let _ = req_log(ctx, lvl.as_ptr());
                }
            }

            if mpv_initialize(ctx) < 0 {
                mpv_terminate_destroy(ctx);
                return Err("mpv_initialize failed".to_string());
            }

            let observe = |name: &str, fmt: c_int| {
                if let Ok(cname) = CString::new(name) {
                    let _ = mpv_observe_property(ctx, 0, cname.as_ptr(), fmt);
                }
            };
            observe("pause", MPV_FORMAT_FLAG);
            observe("paused-for-cache", MPV_FORMAT_FLAG);
            observe("time-pos", MPV_FORMAT_DOUBLE);
            observe("demuxer-cache-duration", MPV_FORMAT_DOUBLE);
            observe("duration", MPV_FORMAT_DOUBLE);
            observe("volume", MPV_FORMAT_DOUBLE);
            observe("speed", MPV_FORMAT_DOUBLE);
            observe("audio-params", MPV_FORMAT_STRING);

            let (tx, rx) = mpsc::unbounded_channel();
            let state = Arc::new(Mutex::new(DeckState {
                volume: 100.0,
                rate: 1.0,
                ..Default::default()
            }));
            let stop_flag = Arc::new(AtomicBool::new(false));
            let stop_clone = Arc::clone(&stop_flag);
            let state_clone = Arc::clone(&state);
            let ctx_addr = ctx as usize;

            let worker = std::thread::Builder::new()
                .name(format!("lw-mpv-{}", config.role))
                .spawn(move || {
                    let ctx_ptr = ctx_addr as *mut c_void;
                    // Last `pause` value: a queued (gapless) file starts without
                    // `pause` changing, so `playing` is restored from this.
                    let mut paused = false;
                    while !stop_clone.load(Ordering::Relaxed) {
                        let ev = mpv_wait_event(ctx_ptr, 0.25);
                        if ev.is_null() {
                            continue;
                        }
                        let ev_ref = &*ev;
                        match ev_ref.event_id {
                            MPV_EVENT_NONE => continue,
                            MPV_EVENT_SHUTDOWN => break,
                            MPV_EVENT_AUDIO_RECONFIG => {
                                let _ = tx.send(DeckEvent::AudioParams);
                            }
                            MPV_EVENT_START_FILE => {
                                if let Ok(mut st) = state_clone.lock() {
                                    st.playing = !paused;
                                }
                            }
                            MPV_EVENT_END_FILE => {
                                if !ev_ref.data.is_null() {
                                    let end = &*(ev_ref.data as *const RawMpvEventEndFile);
                                    if end.reason == MPV_END_FILE_REASON_EOF {
                                        if let Ok(mut st) = state_clone.lock() {
                                            st.playing = false;
                                        }
                                        let _ = tx.send(DeckEvent::Completed);
                                    } else if end.reason == MPV_END_FILE_REASON_ERROR {
                                        let _ = tx.send(DeckEvent::Error(format!(
                                            "mpv end_file error code {}",
                                            end.error
                                        )));
                                    }
                                }
                            }
                            MPV_EVENT_LOG_MESSAGE => {
                                if !ev_ref.data.is_null() {
                                    let msg = &*(ev_ref.data as *const RawMpvEventLogMessage);
                                    let prefix = if msg.prefix.is_null() {
                                        String::new()
                                    } else {
                                        CStr::from_ptr(msg.prefix).to_string_lossy().into_owned()
                                    };
                                    let level = if msg.level.is_null() {
                                        String::new()
                                    } else {
                                        CStr::from_ptr(msg.level).to_string_lossy().into_owned()
                                    };
                                    let text = if msg.text.is_null() {
                                        String::new()
                                    } else {
                                        CStr::from_ptr(msg.text)
                                            .to_string_lossy()
                                            .trim()
                                            .to_string()
                                    };
                                    let _ = tx.send(DeckEvent::Log(DeckLog {
                                        prefix,
                                        level: level.clone(),
                                        text: text.clone(),
                                    }));
                                    if level == "error" || level == "fatal" {
                                        let _ = tx.send(DeckEvent::Error(text));
                                    }
                                }
                            }
                            MPV_EVENT_PROPERTY_CHANGE => {
                                if ev_ref.data.is_null() {
                                    continue;
                                }
                                let prop = &*(ev_ref.data as *const RawMpvEventProperty);
                                if prop.name.is_null() || prop.data.is_null() {
                                    continue;
                                }
                                let name = CStr::from_ptr(prop.name).to_string_lossy();
                                match (name.as_ref(), prop.format) {
                                    ("pause", MPV_FORMAT_FLAG) => {
                                        paused = *(prop.data as *const c_int) != 0;
                                        let playing = !paused;
                                        if let Ok(mut st) = state_clone.lock() {
                                            st.playing = playing;
                                        }
                                        let _ = tx.send(DeckEvent::Playing(playing));
                                    }
                                    ("paused-for-cache", MPV_FORMAT_FLAG) => {
                                        let buf = *(prop.data as *const c_int) != 0;
                                        if let Ok(mut st) = state_clone.lock() {
                                            st.buffering = buf;
                                        }
                                        let _ = tx.send(DeckEvent::Buffering(buf));
                                    }
                                    ("time-pos", MPV_FORMAT_DOUBLE) => {
                                        let secs = *(prop.data as *const f64);
                                        if secs.is_finite() && secs >= 0.0 {
                                            let d = Duration::from_secs_f64(secs);
                                            if let Ok(mut st) = state_clone.lock() {
                                                st.position = d;
                                            }
                                            let _ = tx.send(DeckEvent::Position(d));
                                        }
                                    }
                                    ("demuxer-cache-duration", MPV_FORMAT_DOUBLE) => {
                                        let cache_s = *(prop.data as *const f64);
                                        if cache_s.is_finite() && cache_s >= 0.0 {
                                            let mut buf = Duration::from_secs_f64(cache_s);
                                            if let Ok(mut st) = state_clone.lock() {
                                                buf += st.position;
                                                st.buffered = buf;
                                            }
                                            let _ = tx.send(DeckEvent::Buffered(buf));
                                        }
                                    }
                                    ("duration", MPV_FORMAT_DOUBLE) => {
                                        let secs = *(prop.data as *const f64);
                                        if secs.is_finite() && secs >= 0.0 {
                                            let d = Duration::from_secs_f64(secs);
                                            if let Ok(mut st) = state_clone.lock() {
                                                st.duration = d;
                                            }
                                            let _ = tx.send(DeckEvent::DurationChanged(d));
                                        }
                                    }
                                    ("volume", MPV_FORMAT_DOUBLE) => {
                                        let v = *(prop.data as *const f64);
                                        if v.is_finite() {
                                            if let Ok(mut st) = state_clone.lock() {
                                                st.volume = v;
                                            }
                                            let _ = tx.send(DeckEvent::Volume(v));
                                        }
                                    }
                                    ("speed", MPV_FORMAT_DOUBLE) => {
                                        let r = *(prop.data as *const f64);
                                        if r.is_finite() {
                                            if let Ok(mut st) = state_clone.lock() {
                                                st.rate = r;
                                            }
                                            let _ = tx.send(DeckEvent::Rate(r));
                                        }
                                    }
                                    ("audio-params", _) => {
                                        let _ = tx.send(DeckEvent::AudioParams);
                                    }
                                    _ => {}
                                }
                            }
                            _ => {}
                        }
                    }
                })
                .map_err(|e| e.to_string())?;

            Ok(Self {
                id: NEXT_DECK_ID.fetch_add(1, Ordering::Relaxed),
                _lib: lib,
                ctx: Mutex::new(Some(LibmpvCtxPtr(ctx))),
                state,
                event_rx: Mutex::new(Some(rx)),
                stop_flag,
                worker: Mutex::new(Some(worker)),
                mpv_set_property_string,
                mpv_get_property_string,
                mpv_free,
                mpv_command,
                mpv_terminate_destroy,
                mpv_wakeup,
            })
        }
    }

    fn with_ctx<R, F: FnOnce(*mut c_void) -> R>(&self, f: F) -> Result<R, String> {
        let guard = self.ctx.lock().map_err(|_| "ctx lock poisoned".to_string())?;
        let Some(ref ptr) = *guard else {
            return Err("mpv context disposed".to_string());
        };
        Ok(f(ptr.0))
    }
}

impl MpvDeck for LibmpvDeck {
    fn id(&self) -> u64 {
        self.id
    }

    fn state(&self) -> DeckState {
        self.state.lock().map(|s| *s).unwrap_or_default()
    }

    fn set_property(&self, name: &str, value: &str) -> Result<(), String> {
        let cname = CString::new(name).map_err(|e| e.to_string())?;
        let cval = CString::new(value).map_err(|e| e.to_string())?;
        self.with_ctx(|ctx| unsafe {
            let rc = (self.mpv_set_property_string)(ctx, cname.as_ptr(), cval.as_ptr());
            if rc < 0 {
                Err(format!("mpv_set_property_string({name}) failed: {rc}"))
            } else {
                Ok(())
            }
        })?
    }

    fn get_property(&self, name: &str) -> Option<String> {
        let cname = CString::new(name).ok()?;
        self.with_ctx(|ctx| unsafe {
            let raw = (self.mpv_get_property_string)(ctx, cname.as_ptr());
            if raw.is_null() {
                return None;
            }
            let s = CStr::from_ptr(raw).to_string_lossy().into_owned();
            (self.mpv_free)(raw as *mut c_void);
            Some(s)
        })
        .ok()
        .flatten()
    }

    fn command(&self, args: &[&str]) -> Result<(), String> {
        let cstrings: Vec<CString> = args
            .iter()
            .map(|a| CString::new(*a).map_err(|e| e.to_string()))
            .collect::<Result<Vec<_>, _>>()?;
        let mut ptrs: Vec<*const c_char> = cstrings.iter().map(|s| s.as_ptr()).collect();
        ptrs.push(std::ptr::null());
        self.with_ctx(|ctx| unsafe {
            let rc = (self.mpv_command)(ctx, ptrs.as_ptr());
            if rc < 0 {
                Err(format!("mpv_command({args:?}) failed: {rc}"))
            } else {
                Ok(())
            }
        })?
    }

    fn open(
        &self,
        url: &str,
        headers: &HashMap<String, String>,
        start: Option<Duration>,
        play: bool,
    ) -> Result<(), String> {
        if !headers.is_empty() {
            let joined: String = headers
                .iter()
                .map(|(k, v)| format!("{k}: {v}"))
                .collect::<Vec<_>>()
                .join(",");
            let _ = self.set_property("http-header-fields", &joined);
        } else {
            let _ = self.set_property("http-header-fields", "");
        }
        if let Some(s) = start {
            let _ = self.set_property("start", &format!("{:.3}", s.as_secs_f64()));
        } else {
            let _ = self.set_property("start", "none");
        }
        let _ = self.set_property("pause", if play { "no" } else { "yes" });
        self.command(&["loadfile", url, "replace"])?;
        if play {
            let _ = self.set_property("pause", "no");
        }
        Ok(())
    }

    fn play(&self) -> Result<(), String> {
        self.set_property("pause", "no")
    }

    fn pause(&self) -> Result<(), String> {
        self.set_property("pause", "yes")
    }

    fn play_or_pause(&self) -> Result<(), String> {
        self.command(&["cycle", "pause"])
    }

    fn stop(&self) -> Result<(), String> {
        self.command(&["stop"])
    }

    fn seek(&self, position: Duration) -> Result<(), String> {
        let secs = format!("{:.3}", position.as_secs_f64());
        self.command(&["seek", &secs, "absolute"])
    }

    fn set_volume(&self, volume: f64) -> Result<(), String> {
        let clamped = volume.clamp(0.0, 100.0);
        if let Ok(mut st) = self.state.lock() {
            st.volume = clamped;
        }
        self.set_property("volume", &format!("{clamped:.2}"))
    }

    fn set_rate(&self, rate: f64) -> Result<(), String> {
        if let Ok(mut st) = self.state.lock() {
            st.rate = rate;
        }
        self.set_property("speed", &format!("{rate:.6}"))
    }

    fn set_audio_device(&self, device: &str) -> Result<(), String> {
        let target = if device.is_empty() { "auto" } else { device };
        self.set_property("audio-device", target)
    }

    fn subscribe_events(&self) -> Option<mpsc::UnboundedReceiver<DeckEvent>> {
        self.event_rx.lock().ok()?.take()
    }

    fn dispose(&self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        let ctx_opt = self.ctx.lock().ok().and_then(|mut g| g.take());
        if let Some(ptr) = ctx_opt {
            unsafe {
                if let Some(wakeup) = self.mpv_wakeup {
                    wakeup(ptr.0);
                }
            }
            if let Ok(mut w) = self.worker.lock() {
                if let Some(handle) = w.take() {
                    let _ = handle.join();
                }
            }
            unsafe {
                (self.mpv_terminate_destroy)(ptr.0);
            }
        }
    }
}

impl Drop for LibmpvDeck {
    fn drop(&mut self) {
        self.dispose();
    }
}

// ---- PlaybackService State & Implementation -------------------------------

const MPV_LOG_TAIL_MAX: usize = 50;
const ARM_LEAD: Duration = Duration::from_secs(14);
const DJ_EQ_BANDS: &str =
    "equalizer@lwlo=f=90:t=o:w=2:g=0,equalizer@lwhi=f=6000:t=o:w=2:g=0";

/// How long before the end the next track is handed to mpv for gapless playback.
const GAPLESS_QUEUE_LEAD: Duration = Duration::from_secs(20);
/// Closer to the end than this, a queued entry is left alone.
const GAPLESS_MIN_REQUEUE: Duration = Duration::from_secs(3);

#[derive(Debug, Clone)]
struct GaplessNext {
    deck_id: u64,
    index: usize,
    track: PlayableTrack,
    stream: ResolvedStream,
    gain_db: Option<f64>,
}

/// mpv's length-prefixed quoting, so commas / `=` in a value can't split
/// a `loadfile` option list.
fn mpv_quote(value: &str) -> String {
    format!("%{}%{}", value.len(), value)
}

/// Local paths become `file:` URIs, as in [`PlaybackService::open`].
fn mpv_play_url(raw: &str) -> String {
    let local = raw.starts_with('/') || raw.contains(":\\");
    if local && !raw.starts_with("file:") {
        if let Ok(u) = url::Url::from_file_path(raw) {
            return u.to_string();
        }
    }
    raw.to_string()
}

fn ms_epoch_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn bracket_strip_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\s*[(\[][^)\]]*[)\]]").expect("valid bracket regex"))
}

fn primary_artist_split_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\s*(?:,|&|feat\.?|ft\.?)\s*").expect("valid primary artist regex")
    })
}

fn album_gain_prop_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)replaygain_album_gain[^0-9\-]*(-?[0-9]+(?:\.[0-9]+)?)")
            .expect("valid album gain regex")
    })
}

fn out_rate_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"samplerate=(\d+)").expect("valid out rate regex"))
}

fn out_format_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"format=([^\s,}]+)").expect("valid out format regex"))
}

struct PlaybackData {
    snapshot: PlayerSnapshot,
    playback_fade_generation: u64,
    playback_gain: f64,
    fade_in_pending: bool,
    player: Option<Arc<dyn MpvDeck>>,
    standby_player: Option<Arc<dyn MpvDeck>>,
    deck_event_tasks: Vec<JoinHandle<()>>,
    mpv_log_tail: VecDeque<DeckLog>,
    unavailable: HashSet<String>,
    lossless_bypass: HashSet<String>,
    sleep_task: Option<JoinHandle<()>>,
    sleep_deadline: Option<Instant>,
    persist_task: Option<JoinHandle<()>>,
    last_persist: Option<Instant>,
    last_position_emit: Option<Instant>,
    last_buffered_emit: Option<Instant>,

    // Scrobble bookkeeping
    scrobble_start_epoch: i64,
    accumulated_seconds: f64,
    last_tick: Option<Instant>,
    now_playing_sent: bool,
    scrobble_track: Option<PlayableTrack>,
    last_completed_track_key: Option<String>,
    scrobble_duration_sec: i64,
    local_history_dur_ms: i64,
    scrobbled_this_window: bool,
    local_recorded_this_window: bool,
    yt_history_pushed: bool,

    endless_radio: bool,
    spotify_radio: Option<SpotifyRadioFn>,
    radio_seeds: HashSet<String>,
    resolving: bool,
    resolving_index: i32,
    resolve_generation: u64,
    playback_attempt: u32,
    failed_generation: Option<u64>,
    active_queue_key: String,
    lock_software_volume: bool,
    exclusive_applied: bool,
    wasapi_error: Option<String>,
    forced_ao_format: Option<String>,
    play_cache: ResolvedStreamCache,
    resolve_inflight: HashMap<String, tokio::sync::watch::Receiver<Option<Option<ResolvedStream>>>>,
    prefetch_inflight: HashSet<String>,
    prefetch_seed_key: String,

    // First-audio clock
    audio_clock_start: Option<Instant>,
    audio_clock_key: String,
    audio_clock_generation: Option<u64>,
    audio_open_done_at: Option<Instant>,

    last_was_dash: bool,
    eq_filter: String,
    processing_disabled: bool,
    current_audio_filter: String,
    current_audio_device: String,
    album_replay_gain_db: HashMap<String, f64>,
    /// Album mode with measured loudness: one gain per album, set by the
    /// first measured track of that album.
    album_measured_gain_db: HashMap<String, f64>,
    /// Next track already appended to the primary deck's mpv playlist, so
    /// mpv plays into it with no gap.
    gapless_next: Option<GaplessNext>,
    dj_eq_broken: bool,
    on_processing_changed: Option<Arc<dyn Fn() + Send + Sync>>,

    // Dual-engine Crossfade & Standby
    standby_armed: bool,
    standby_ready: bool,
    mix_gave_up_for: String,
    standby_track: Option<PlayableTrack>,
    standby_stream: Option<ResolvedStream>,
    standby_index: i32,
    crossfading: bool,
    crossfade_start_time: Option<Instant>,
    crossfade_duration: Option<Duration>,
    crossfade_task: Option<JoinHandle<()>>,
    crossfade_target_volume: f64,
    crossfade_resolved_key: String,
    last_crossfade_resolve_attempt: Option<Instant>,
    filter_error_logged: bool,
    mix_plan: Option<MixPlan>,
    mix_plan_key: String,

    // Beat-aware AutoMix
    dj_plan: Option<DjMixPlan>,
    dj_plan_key: String,
    armed_dj_plan: Option<DjMixPlan>,
    rate_ramp_task: Option<JoinHandle<()>>,
    beat_lock: Option<DjBeatLock>,
    dj_eq_live: Option<bool>,
    mix_faults: MixFaultBudget,
    mix_watchdog_task: Option<JoinHandle<()>>,
    mix_started_at: Option<Instant>,
    hardware_volume: bool,
    pending_repairs: HashSet<MixRepair>,
    dj_mix_wall_start: Option<Instant>,
    next_stream_memo_key: String,
    next_stream_memo: Option<ResolvedStream>,
    next_stream_memo_at: Option<Instant>,

    resume_at: Option<Duration>,
    resume_key: String,

    af_written: HashMap<u64, String>,
    /// Real-time clarity estimate for the playing stream: (url, profile).
    live_clarity: Option<(String, ClarityProfile)>,
    primary_af_changed_at: Option<Instant>,
    last_toggle_time: Option<Instant>,
    user_paused: bool,
    eq_debounce_task: Option<JoinHandle<()>>,
}

impl Default for PlaybackData {
    fn default() -> Self {
        Self {
            snapshot: PlayerSnapshot::default(),
            playback_fade_generation: 0,
            playback_gain: 1.0,
            fade_in_pending: false,
            player: None,
            standby_player: None,
            deck_event_tasks: Vec::new(),
            mpv_log_tail: VecDeque::new(),
            unavailable: HashSet::new(),
            lossless_bypass: HashSet::new(),
            sleep_task: None,
            sleep_deadline: None,
            persist_task: None,
            last_persist: None,
            last_position_emit: None,
            last_buffered_emit: None,
            scrobble_start_epoch: 0,
            accumulated_seconds: 0.0,
            last_tick: None,
            now_playing_sent: false,
            scrobble_track: None,
            last_completed_track_key: None,
            scrobble_duration_sec: 0,
            local_history_dur_ms: 0,
            scrobbled_this_window: false,
            local_recorded_this_window: false,
            yt_history_pushed: false,
            endless_radio: false,
            spotify_radio: None,
            radio_seeds: HashSet::new(),
            resolving: false,
            resolving_index: -1,
            resolve_generation: 0,
            playback_attempt: 0,
            failed_generation: None,
            active_queue_key: String::new(),
            lock_software_volume: false,
            exclusive_applied: false,
            wasapi_error: None,
            forced_ao_format: None,
            play_cache: ResolvedStreamCache::default(),
            resolve_inflight: HashMap::new(),
            prefetch_inflight: HashSet::new(),
            prefetch_seed_key: String::new(),
            audio_clock_start: None,
            audio_clock_key: String::new(),
            audio_clock_generation: None,
            audio_open_done_at: None,
            last_was_dash: false,
            eq_filter: String::new(),
            processing_disabled: false,
            current_audio_filter: String::new(),
            current_audio_device: "auto".to_string(),
            album_replay_gain_db: HashMap::new(),
            album_measured_gain_db: HashMap::new(),
            gapless_next: None,
            dj_eq_broken: false,
            on_processing_changed: None,
            standby_armed: false,
            standby_ready: false,
            mix_gave_up_for: String::new(),
            standby_track: None,
            standby_stream: None,
            standby_index: -1,
            crossfading: false,
            crossfade_start_time: None,
            crossfade_duration: None,
            crossfade_task: None,
            crossfade_target_volume: 1.0,
            crossfade_resolved_key: String::new(),
            last_crossfade_resolve_attempt: None,
            filter_error_logged: false,
            mix_plan: None,
            mix_plan_key: String::new(),
            dj_plan: None,
            dj_plan_key: String::new(),
            armed_dj_plan: None,
            rate_ramp_task: None,
            beat_lock: None,
            dj_eq_live: None,
            mix_faults: MixFaultBudget::default(),
            mix_watchdog_task: None,
            mix_started_at: None,
            hardware_volume: false,
            pending_repairs: HashSet::new(),
            dj_mix_wall_start: None,
            next_stream_memo_key: String::new(),
            next_stream_memo: None,
            next_stream_memo_at: None,
            resume_at: None,
            resume_key: String::new(),
            af_written: HashMap::new(),
            live_clarity: None,
            primary_af_changed_at: None,
            last_toggle_time: None,
            user_paused: false,
            eq_debounce_task: None,
        }
    }
}

pub struct PlaybackService {
    tube: Arc<InnerTubeMusicApi>,
    lossless: Arc<dyn LosslessSourceBackend>,
    on_addon_quota: Option<AddonQuotaNoticeFn>,
    scrobbler: Arc<ScrobbleRepository>,
    downloads: Arc<DownloadManager>,
    prefs: PrefsHandle,
    sessions: SessionStore,
    artwork_service: Arc<OfficialArtworkService>,
    deck_factory: Arc<dyn MpvDeckFactory>,
    data: Mutex<PlaybackData>,
    mpv_lock: Arc<AsyncMutex<()>>,
    prefetch_lock: Arc<AsyncMutex<()>>,
    analyzer: OnceLock<Arc<AutomixAnalyzer>>,
    live_clarity_hook: OnceLock<LiveClarityHook>,
    snapshot_listeners: Mutex<Vec<SnapshotListenerFn>>,
    smtc: Mutex<Option<Arc<SmtcService>>>,
    mpris: Mutex<Option<Arc<MprisService>>>,
    debug_audio_output: Mutex<Option<String>>,
}

struct ServiceMpvSerializer {
    mpv_lock: Arc<AsyncMutex<()>>,
}

impl MpvSerializer for ServiceMpvSerializer {
    fn serialize<'a>(
        &'a self,
        op: Pin<Box<dyn Future<Output = ()> + Send + 'a>>,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            let _guard = self.mpv_lock.lock().await;
            op.await;
        })
    }
}

impl PlaybackService {
    pub fn new(
        tube: Arc<InnerTubeMusicApi>,
        lossless: Arc<dyn LosslessSourceBackend>,
        scrobbler: Arc<ScrobbleRepository>,
        downloads: Arc<DownloadManager>,
        prefs: PrefsHandle,
        sessions: SessionStore,
        artwork_service: Arc<OfficialArtworkService>,
        on_addon_quota: Option<AddonQuotaNoticeFn>,
    ) -> Arc<Self> {
        Self::with_deck_factory(
            tube,
            lossless,
            scrobbler,
            downloads,
            prefs,
            sessions,
            artwork_service,
            on_addon_quota,
            Arc::new(LibmpvDeckFactory),
        )
    }

    pub fn with_deck_factory(
        tube: Arc<InnerTubeMusicApi>,
        lossless: Arc<dyn LosslessSourceBackend>,
        scrobbler: Arc<ScrobbleRepository>,
        downloads: Arc<DownloadManager>,
        prefs: PrefsHandle,
        sessions: SessionStore,
        artwork_service: Arc<OfficialArtworkService>,
        on_addon_quota: Option<AddonQuotaNoticeFn>,
        deck_factory: Arc<dyn MpvDeckFactory>,
    ) -> Arc<Self> {
        Arc::new(Self {
            tube,
            lossless,
            on_addon_quota,
            scrobbler,
            downloads,
            prefs,
            sessions,
            artwork_service,
            deck_factory,
            data: Mutex::new(PlaybackData::default()),
            mpv_lock: Arc::new(AsyncMutex::new(())),
            prefetch_lock: Arc::new(AsyncMutex::new(())),
            analyzer: OnceLock::new(),
            live_clarity_hook: OnceLock::new(),
            snapshot_listeners: Mutex::new(Vec::new()),
            smtc: Mutex::new(None),
            mpris: Mutex::new(None),
            debug_audio_output: Mutex::new(None),
        })
    }

    pub fn set_debug_audio_output(&self, ao: Option<String>) {
        if let Ok(mut g) = self.debug_audio_output.lock() {
            *g = ao;
        }
    }

    pub fn set_spotify_radio(&self, hook: Option<SpotifyRadioFn>) {
        if let Ok(mut d) = self.data.lock() {
            d.spotify_radio = hook;
        }
    }

    pub fn set_on_processing_changed(&self, cb: Option<Arc<dyn Fn() + Send + Sync>>) {
        if let Ok(mut d) = self.data.lock() {
            d.on_processing_changed = cb;
        }
    }

    pub fn add_snapshot_listener(&self, listener: SnapshotListenerFn) {
        if let Ok(mut list) = self.snapshot_listeners.lock() {
            list.push(listener);
        }
    }

    pub fn attach_smtc(&self, smtc: Arc<SmtcService>) {
        if let Ok(mut g) = self.smtc.lock() {
            *g = Some(smtc);
        }
    }

    pub fn attach_mpris(&self, mpris: Arc<MprisService>) {
        if let Ok(mut g) = self.mpris.lock() {
            *g = Some(mpris);
        }
    }

    /// Routes an SMTC / macOS Now Playing action into this `PlaybackService`.
    pub fn handle_media_control_action(self: &Arc<Self>, action: MediaControlAction) {
        let this = Arc::clone(self);
        let fut = async move {
            match action {
                MediaControlAction::Play => this.play_resume().await,
                MediaControlAction::Pause | MediaControlAction::Stop => this.pause().await,
                MediaControlAction::Toggle => this.toggle().await,
                MediaControlAction::Next => this.next().await,
                MediaControlAction::Previous => this.previous().await,
                MediaControlAction::Seek(pos) => this.seek(pos).await,
            }
        };
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(fut);
        } else {
            tauri::async_runtime::spawn(fut);
        }
    }

    pub fn snapshot(&self) -> PlayerSnapshot {
        self.data
            .lock()
            .map(|d| d.snapshot.clone())
            .unwrap_or_default()
    }

    pub(crate) fn companion_snapshot(&self) -> PlayerSnapshot {
        let Ok(d) = self.data.lock() else {
            return PlayerSnapshot::default();
        };
        let mut snapshot = d.snapshot.clone();
        if Self::current_track_is_loading(&d) {
            // The remote uses this field for its play/pause button even before audio starts.
            snapshot.is_playing = !d.user_paused;
        }
        snapshot
    }

    fn current_track_is_loading(d: &PlaybackData) -> bool {
        d.resolving_index >= 0
            && d.resolving_index == d.snapshot.current_index
            && d.audio_open_done_at.is_none()
    }

    pub fn debug_mix_state(&self) -> (usize, f64, Option<f64>, bool) {
        let Ok(d) = self.data.lock() else {
            return (0, -1.0, None, false);
        };
        (
            d.mix_faults.faults(),
            d.player.as_ref().map(|p| p.state().volume).unwrap_or(-1.0),
            d.standby_player.as_ref().map(|p| p.state().volume),
            d.crossfading,
        )
    }

    fn emit_snapshot(&self, snap: PlayerSnapshot) {
        self.emit_snapshot_ref(&snap);
    }

    fn emit_snapshot_ref(&self, snap: &PlayerSnapshot) {
        if let Some(ref smtc) = self.smtc.lock().ok().and_then(|g| g.clone()) {
            smtc.on_snapshot(snap);
        }
        #[cfg(target_os = "linux")]
        if let Some(ref mpris) = self.mpris.lock().ok().and_then(|g| g.clone()) {
            mpris.on_snapshot(snap.clone());
        }
        if let Ok(listeners) = self.snapshot_listeners.lock() {
            for cb in listeners.iter() {
                cb(snap);
            }
        }
    }

    fn update_snapshot<F: FnOnce(&mut PlayerSnapshot)>(&self, f: F) -> PlayerSnapshot {
        let snap = {
            let mut d = self.data.lock().expect("playback lock poisoned");
            f(&mut d.snapshot);
            d.snapshot.clone()
        };
        self.emit_snapshot_ref(&snap);
        snap
    }

    fn analyzer(self: &Arc<Self>) -> &Arc<AutomixAnalyzer> {
        self.analyzer.get_or_init(|| {
            let serializer: Arc<dyn MpvSerializer> = Arc::new(ServiceMpvSerializer {
                mpv_lock: Arc::clone(&self.mpv_lock),
            });
            let log: LogHook = Arc::new(|line| TraceCrumb::write(line));
            let weak = Arc::downgrade(self);
            let wanted: WantedHook = Arc::new(move |key| {
                weak.upgrade()
                    .is_some_and(|svc| svc.analysis_wanted(key))
            });
            Arc::new(AutomixAnalyzer::new(
                serializer,
                log,
                None,
                Some(wanted),
                None,
            ))
        })
    }

    fn crumb(&self, line: &str) {
        TraceCrumb::write(line);
    }

    fn log_timing(&self, line: &str) {
        TraceCrumb::write(&format!("timing {line}"));
    }

    fn notify_processing(&self) {
        let cb = self
            .data
            .lock()
            .ok()
            .and_then(|d| d.on_processing_changed.clone());
        if let Some(cb) = cb {
            cb();
        }
    }

    /// True while bit-perfect / WASAPI exclusive must stay off.
    pub fn processing_blocks_exclusive(&self) -> bool {
        if self.prefs.crossfade_enabled() || self.prefs.auto_mix_enabled() {
            return true;
        }
        if self.prefs.loudness_mode() != "off" {
            return true;
        }
        if self.prefs.equalizer_enabled()
            || self.prefs.raw_prefs().vocals() != 0
            || self.prefs.raw_prefs().reverb() != 0
        {
            return true;
        }
        let snap = self.snapshot();
        if (snap.speed - 1.0).abs() > 0.001 {
            return true;
        }
        if (snap.pitch - 1.0).abs() > 0.005 {
            return true;
        }
        false
    }

    fn timed_mix_enabled(&self) -> bool {
        self.prefs.auto_mix_enabled()
    }

    fn prefer_smallest_youtube(&self) -> bool {
        self.prefs.lossless_quality() == AudioQualityTiers::DATA_SAVER as i64
    }

    fn overlap_enabled(&self) -> bool {
        let overlap_allowed = self
            .data
            .lock()
            .map(|d| d.mix_faults.overlap_allowed())
            .unwrap_or(true);
        (self.timed_mix_enabled() || self.prefs.crossfade_enabled()) && overlap_allowed
    }

    fn overlap_length(&self) -> Duration {
        if self.timed_mix_enabled() {
            Duration::from_secs(if self.prefs.auto_mix_bars() >= 16 {
                12
            } else {
                8
            })
        } else {
            Duration::from_secs(self.prefs.crossfade_seconds().clamp(3, 12) as u64)
        }
    }

    fn maybe_log_first_audio(self: &Arc<Self>, position: Duration) {
        if position.is_zero() {
            return;
        }
        let trigger = {
            let mut d = match self.data.lock() {
                Ok(g) => g,
                Err(_) => return,
            };
            if d.audio_clock_generation != Some(d.resolve_generation) {
                return;
            }
            if d.audio_open_done_at.is_none() {
                return;
            }
            let Some(start) = d.audio_clock_start else {
                return;
            };
            if d.audio_clock_key.is_empty() {
                return;
            }
            if d.snapshot
                .current
                .as_ref()
                .map(|c| c.queue_key())
                .as_deref()
                != Some(d.audio_clock_key.as_str())
            {
                return;
            }
            d.audio_clock_generation = None;
            let now = Instant::now();
            let total_ms = now.duration_since(start).as_millis();
            let post_open_ms = d
                .audio_open_done_at
                .map(|o| now.duration_since(o).as_millis() as i128)
                .unwrap_or(-1);
            let key = d.audio_clock_key.clone();
            (key, total_ms, post_open_ms)
        };
        self.prefetch_neighbors(false);
        self.log_timing(&format!(
            "audio key={} time_to_audio_ms={} post_open_ms={}",
            trigger.0, trigger.1, trigger.2
        ));
    }

    // ---- Player Lifecycle & Event Stream Binding --------------------------

    pub async fn ensure_player(self: &Arc<Self>) -> bool {
        if self.data.lock().is_ok_and(|d| d.player.is_some()) {
            return true;
        }
        let cache_dir = mpv_cache_dir_path();
        ensure_dir_exists_async(&cache_dir).await;
        let trail_dir = TraceCrumb::directory();
        let _ = tokio::fs::create_dir_all(&trail_dir).await;
        TraceCrumb::reset(&format!(
            "--- player created {} ---",
            Utc::now().to_rfc3339()
        ));

        let debug_ao = self.debug_audio_output.lock().ok().and_then(|g| g.clone());
        let (initial_af, initial_device) = {
            let d = self.data.lock().expect("playback lock poisoned");
            (
                d.current_audio_filter.clone(),
                d.current_audio_device.clone(),
            )
        };

        let config = DeckConfig {
            role: "primary",
            title: "LastWave",
            buffer_bytes: 4 * 1024 * 1024,
            demuxer_max_bytes: "6MiB",
            demuxer_max_back_bytes: "2MiB",
            timed_mix_enabled: self.timed_mix_enabled(),
            initial_af: initial_af.clone(),
            initial_audio_device: initial_device,
            debug_ao,
            log_file: Some(trail_dir.join("mpv.log")),
            cache_dir,
        };

        let deck = match self.deck_factory.create(config) {
            Ok(d) => d,
            Err(err) => {
                self.crumb(&format!("ensure_player create failed: {err}"));
                crate::audio::play_diag::PlayDiag::log(&format!("ensure_player failed: {err}"));
                if let Ok(mut d) = self.data.lock() {
                    d.snapshot.is_buffering = false;
                    d.snapshot.is_playing = false;
                    d.snapshot.error = Some(err);
                }
                self.emit_snapshot(self.snapshot());
                return false;
            }
        };
        let deck_id = deck.id();
        {
            let mut d = self.data.lock().expect("playback lock poisoned");
            if d.player.is_some() {
                deck.dispose();
                return true;
            }
            if !initial_af.is_empty() {
                d.af_written.insert(deck_id, initial_af);
            }
            d.player = Some(Arc::clone(&deck));
        }

        self.bind_player_events(&deck);
        self.start_mix_watchdog();
        // open() can create the player mid-play; never clobber a live queue with the saved one.
        if self.data.lock().is_ok_and(|d| d.snapshot.queue.is_empty()) {
            self.restore_session().await;
        }
        let initial_vol = self
            .data
            .lock()
            .map(|d| Self::full_deck_volume_from(&d))
            .unwrap_or(100.0);
        let _ = deck.set_volume(initial_vol);
        if initial_vol > 0.0 {
            let _ = deck.set_property("mute", "no");
        }
        self.rebuild_processing_filter();
        if !self.data.lock().is_ok_and(|d| d.exclusive_applied) {
            let album = self
                .snapshot()
                .current
                .map(|c| c.album)
                .unwrap_or_default();
            self.apply_loudness(&album);
            self.apply_rate_and_pitch();
        }
        true
    }

    fn bind_player_events(self: &Arc<Self>, deck: &Arc<dyn MpvDeck>) {
        let Some(mut rx) = deck.subscribe_events() else {
            return;
        };
        let deck_id = deck.id();
        // Weak: a strong ref here would keep the deck (and this channel) alive forever.
        let deck_weak = Arc::downgrade(deck);
        let this = Arc::clone(self);
        let handle = tokio::spawn(async move {
            while let Some(ev) = rx.recv().await {
                let is_primary = this
                    .data
                    .lock()
                    .ok()
                    .and_then(|d| d.player.as_ref().map(|p| p.id() == deck_id))
                    .unwrap_or(false);
                if !is_primary {
                    continue;
                }
                match ev {
                    DeckEvent::Playing(v) => {
                        this.update_snapshot(|s| s.is_playing = v);
                        this.on_playing_changed(v);
                    }
                    DeckEvent::Buffering(v) => {
                        let resolving = this.data.lock().map(|d| d.resolving).unwrap_or(false);
                        this.update_snapshot(|s| {
                            if s.error.is_none() {
                                s.is_buffering = resolving || v;
                            }
                        });
                    }
                    DeckEvent::Position(v) => {
                        let fade_in = {
                            let mut d = this.data.lock().expect("playback lock poisoned");
                            if !v.is_zero() && !d.user_paused && d.fade_in_pending {
                                d.fade_in_pending = false;
                                true
                            } else {
                                false
                            }
                        };
                        if fade_in {
                            this.fade_playback(true).await;
                        }
                        this.maybe_log_first_audio(v);
                        let should_emit = {
                            let mut d = this.data.lock().expect("playback lock poisoned");
                            if d.resolving || d.snapshot.error.is_some() {
                                false
                            } else if d.snapshot.position() == v {
                                false
                            } else {
                                let now = Instant::now();
                                if d.last_position_emit.is_some_and(|last| {
                                    now.duration_since(last) < Duration::from_millis(250)
                                }) {
                                    false
                                } else {
                                    d.last_position_emit = Some(now);
                                    if d.playback_attempt > 0
                                        && d.audio_open_done_at.is_some_and(|o| {
                                            now.duration_since(o) >= Duration::from_secs(5)
                                        })
                                    {
                                        d.playback_attempt = 0;
                                    }
                                    true
                                }
                            }
                        };
                        if should_emit {
                            this.tick_scrobble(v);
                            this.maybe_prefetch_from_position(v);
                            this.update_crossfade_schedule(v);
                            this.maybe_queue_gapless(v);
                            // Re-sync play state each tick: a dropped/raced "pause" event (e.g. across a
                            // crossfade deck swap) otherwise leaves the UI icon stuck until the next toggle.
                            let playing = deck_weak.upgrade().map(|d| d.state().playing);
                            this.update_snapshot(|s| {
                                s.position_ms = v.as_millis() as u64;
                                if let Some(p) = playing {
                                    s.is_playing = p;
                                }
                            });
                        }
                    }
                    DeckEvent::Buffered(v) => {
                        let mut d = this.data.lock().expect("playback lock poisoned");
                        if !d.resolving && d.snapshot.error.is_none() && d.snapshot.buffered() != v {
                            let dur = d.snapshot.duration();
                            let complete = !dur.is_zero() && v >= dur;
                            let now = Instant::now();
                            if complete
                                || d.last_buffered_emit.is_none_or(|last| {
                                    now.duration_since(last) >= Duration::from_millis(200)
                                })
                            {
                                d.last_buffered_emit = Some(now);
                                d.snapshot.buffered_ms = v.as_millis() as u64;
                            }
                        }
                    }
                    DeckEvent::DurationChanged(v) => {
                        let (should_emit, update_local) = {
                            let mut d = this.data.lock().expect("playback lock poisoned");
                            if d.resolving || d.snapshot.error.is_some() {
                                (false, None)
                            } else {
                                d.snapshot.duration_ms = v.as_millis() as u64;
                                let cur_key =
                                    d.snapshot.current.as_ref().map(|t| t.queue_key());
                                let st_info = d.scrobble_track.as_ref().map(|st| {
                                    (st.queue_key(), st.title.clone(), st.artist.clone())
                                });
                                let local = if let Some((st_key, title, artist)) = st_info {
                                    if Some(st_key) == cur_key {
                                        let had = d.scrobble_duration_sec > 0;
                                        d.scrobble_duration_sec = v.as_secs() as i64;
                                        if !had && v.as_millis() > 0 {
                                            Some((title, artist, v.as_millis() as i64))
                                        } else {
                                            None
                                        }
                                    } else {
                                        None
                                    }
                                } else {
                                    None
                                };
                                (true, local)
                            }
                        };
                        if should_emit {
                            let snap = this.snapshot();
                            this.emit_snapshot(snap);
                        }
                        if let Some((title, artist, dur_ms)) = update_local {
                            this.sessions
                                .update_latest_local_play_duration(&title, &artist, dur_ms);
                        }
                    }
                    DeckEvent::Volume(_) | DeckEvent::Rate(_) => {
                        // Deliberately NOT copied into snapshot.volume.
                    }
                    DeckEvent::Completed => {
                        this.on_track_completed();
                    }
                    DeckEvent::Log(l) => {
                        if let Ok(mut d) = this.data.lock() {
                            d.mpv_log_tail.push_back(l);
                            while d.mpv_log_tail.len() > MPV_LOG_TAIL_MAX {
                                d.mpv_log_tail.pop_front();
                            }
                        }
                    }
                    DeckEvent::Error(e) => {
                        if is_filter_graph_error(&e) {
                            this.on_filter_graph_error(&e);
                            continue;
                        }
                        this.crumb(&format!("player error: {e}"));
                        let lower = e.to_lowercase();
                        if lower.contains("audio device") || lower.contains("audio driver") {
                            let this_rec = Arc::clone(&this);
                            tokio::spawn(async move {
                                this_rec.recover_audio_device().await;
                            });
                        }
                        let this_err = Arc::clone(&this);
                        tokio::spawn(async move {
                            this_err.on_player_error(false).await;
                        });
                    }
                    DeckEvent::AudioParams => {
                        this.refresh_ao_format();
                    }
                }
            }
        });
        if let Ok(mut d) = self.data.lock() {
            d.deck_event_tasks.push(handle);
        }
    }

    // ---- Crossfade & Standby Engine ---------------------------------------

    async fn ensure_standby_player(self: &Arc<Self>) -> Option<Arc<dyn MpvDeck>> {
        if let Some(sb) = self
            .data
            .lock()
            .ok()
            .and_then(|d| d.standby_player.clone())
        {
            return Some(sb);
        }
        let cache_dir = mpv_cache_dir_path();
        ensure_dir_exists_async(&cache_dir).await;
        let debug_ao = self.debug_audio_output.lock().ok().and_then(|g| g.clone());
        let (initial_af, initial_device, album) = {
            let d = self.data.lock().expect("playback lock poisoned");
            (
                d.current_audio_filter.clone(),
                d.current_audio_device.clone(),
                d.standby_track
                    .as_ref()
                    .map(|t| t.album.clone())
                    .unwrap_or_default(),
            )
        };
        let config = DeckConfig {
            role: "standby",
            title: "LastWave Standby",
            buffer_bytes: 2 * 1024 * 1024,
            demuxer_max_bytes: "2MiB",
            demuxer_max_back_bytes: "0",
            timed_mix_enabled: self.timed_mix_enabled(),
            initial_af: initial_af.clone(),
            initial_audio_device: initial_device,
            debug_ao,
            log_file: None,
            cache_dir,
        };
        let sb = self.deck_factory.create(config).ok()?;
        let sb_id = sb.id();
        {
            let mut d = self.data.lock().expect("playback lock poisoned");
            if let Some(ref existing) = d.standby_player {
                sb.dispose();
                return Some(Arc::clone(existing));
            }
            if !initial_af.is_empty() {
                d.af_written.insert(sb_id, initial_af);
            }
            d.standby_player = Some(Arc::clone(&sb));
        }
        self.bind_player_events(&sb);
        if !self.data.lock().is_ok_and(|d| d.exclusive_applied) {
            self.apply_loudness_to(Some(&sb), &album);
            self.apply_rate_and_pitch_to(&sb);
        }
        Some(sb)
    }

    pub fn cancel_crossfade(&self) {
        let (sb, primary, restore_chain, dj_eq_live, full_vol) = {
            let mut d = self.data.lock().expect("playback lock poisoned");
            if let Some(t) = d.crossfade_task.take() {
                t.abort();
            }
            let ramping = d.rate_ramp_task.is_some();
            if let Some(t) = d.rate_ramp_task.take() {
                t.abort();
            }
            d.armed_dj_plan = None;
            d.beat_lock = None;
            let restore_chain = d.crossfading || d.standby_armed || ramping;
            let sb = if d.crossfading || d.standby_armed {
                d.standby_player.take()
            } else {
                None
            };
            let primary = d.player.clone();
            let dj_eq_live = d.dj_eq_live == Some(true);
            let full_vol = Self::full_deck_volume_from(&d);
            d.mix_started_at = None;
            d.crossfading = false;
            d.standby_armed = false;
            d.standby_ready = false;
            d.standby_track = None;
            d.standby_stream = None;
            d.standby_index = -1;
            (sb, primary, restore_chain, dj_eq_live, full_vol)
        };

        if dj_eq_live {
            self.set_deck_eq(primary.as_deref(), 0.0, 0.0);
        }
        let sb_was_some = sb.is_some();
        if let Some(sb_deck) = sb {
            let _ = sb_deck.stop();
            sb_deck.dispose();
        }
        if (sb_was_some || restore_chain) && primary.is_some() {
            if let Some(ref p) = primary {
                let _ = p.set_volume(full_vol);
                if full_vol > 0.0 {
                    let _ = p.set_property("mute", "no");
                }
            }
        }
        if restore_chain && !self.data.lock().is_ok_and(|d| d.exclusive_applied) {
            self.apply_rate_and_pitch();
        }
    }

    pub async fn apply_audio_prefs(self: &Arc<Self>) {
        let (current, standby, duration) = {
            let d = self.data.lock().expect("playback lock poisoned");
            (d.snapshot.stream.clone(), d.standby_stream.clone(), d.snapshot.duration())
        };
        if let Some(s) = current {
            self.request_loudness(&s, Some(duration));
        }
        if let Some(s) = standby {
            self.request_loudness(&s, None);
        }
        self.rebuild_processing_filter();
        if !self.data.lock().is_ok_and(|d| d.exclusive_applied) {
            let album = self
                .snapshot()
                .current
                .map(|c| c.album)
                .unwrap_or_default();
            self.apply_loudness(&album);
            self.apply_rate_and_pitch();
        }
        self.refresh_overlap_prefs();
        self.notify_processing();
    }

    pub fn refresh_overlap_prefs(&self) {
        let exclusive = self
            .data
            .lock()
            .map(|d| d.exclusive_applied)
            .unwrap_or(false);
        if !self.overlap_enabled() || exclusive {
            self.cancel_crossfade();
        }
    }

    fn plan_for(&self, next: &PlayableTrack) -> MixPlan {
        let requested = self.overlap_length();
        if !self.timed_mix_enabled() {
            return MixPlan {
                style: MixStyle::Blend,
                overlap: requested,
                reason: String::new(),
            };
        }
        let mut d = self.data.lock().expect("playback lock poisoned");
        let cur = d.snapshot.current.clone();
        let incoming_dur = if d
            .standby_track
            .as_ref()
            .map(|t| t.queue_key())
            .as_deref()
            == Some(next.queue_key().as_str())
        {
            d.standby_player
                .as_ref()
                .map(|sb| sb.state().duration)
                .unwrap_or(Duration::ZERO)
        } else {
            Duration::ZERO
        };
        let in_dur = if !incoming_dur.is_zero() {
            incoming_dur
        } else {
            next.duration()
        };
        let key = format!(
            "{}>{next_key}|{}|{}|{}|{:?}|{}",
            cur.as_ref().map(|c| c.queue_key()).unwrap_or_default(),
            d.snapshot.duration().as_secs(),
            in_dur.as_secs(),
            requested.as_secs(),
            d.dj_eq_live,
            self.prefs.auto_mix_spectral(),
            next_key = next.queue_key()
        );
        if let Some(ref cached) = d.mix_plan {
            if key == d.mix_plan_key {
                return cached.clone();
            }
        }
        let plan = MixPlanner::plan(
            &MixTrackInfo::new(
                cur.as_ref().map(|c| c.title.as_str()).unwrap_or(""),
                cur.as_ref().map(|c| c.artist.as_str()).unwrap_or(""),
                cur.as_ref().map(|c| c.album.as_str()).unwrap_or(""),
                d.snapshot.duration(),
            ),
            &MixTrackInfo::new(&next.title, &next.artist, &next.album, in_dur),
            requested,
            d.dj_eq_live != Some(false),
            self.prefs.auto_mix_spectral(),
        );
        let prev_pair = d.mix_plan_key.split('|').next().unwrap_or("");
        let next_pair = key.split('|').next().unwrap_or("");
        if prev_pair != next_pair {
            TraceCrumb::write(&format!(
                "automix plan {} -> {} style={:?} overlap={}s reason={}",
                cur.as_ref().map(|c| c.queue_key()).unwrap_or_default(),
                next.queue_key(),
                plan.style,
                plan.overlap.as_secs(),
                plan.reason
            ));
        }
        d.mix_plan = Some(plan.clone());
        d.mix_plan_key = key;
        plan
    }

    fn current_overlap(&self) -> Duration {
        let next_track = {
            let d = self.data.lock().expect("playback lock poisoned");
            let ni = Self::next_index_from(&d, false);
            ni.and_then(|idx| d.snapshot.queue.get(idx).cloned())
        };
        let Some(next) = next_track else {
            return self.overlap_length();
        };
        let plan = self.plan_for(&next);
        if plan.mixes() {
            plan.overlap
        } else {
            Duration::ZERO
        }
    }

    fn update_crossfade_schedule(self: &Arc<Self>, position: Duration) {
        if !self.overlap_enabled() {
            let active = self
                .data
                .lock()
                .is_ok_and(|d| d.standby_armed || d.crossfading);
            if active {
                self.cancel_crossfade();
            }
            return;
        }
        let (exclusive, repeat_one, playing, resolving, has_error, crossfading, duration) = {
            let d = self.data.lock().expect("playback lock poisoned");
            (
                d.exclusive_applied,
                d.snapshot.repeat_mode == RepeatMode::One,
                d.snapshot.is_playing,
                d.resolving,
                d.snapshot.error.is_some(),
                d.crossfading,
                d.snapshot.duration(),
            )
        };
        if exclusive || repeat_one {
            let active = self
                .data
                .lock()
                .is_ok_and(|d| d.standby_armed || d.crossfading);
            if active {
                self.cancel_crossfade();
            }
            return;
        }
        if !playing || resolving || has_error || crossfading || duration.as_secs() < 10 {
            return;
        }

        let (next_opt, standby_mismatch, armed) = {
            let d = self.data.lock().expect("playback lock poisoned");
            let ni = Self::next_index_from(&d, false);
            let nt = ni.and_then(|idx| d.snapshot.queue.get(idx).cloned().map(|t| (idx, t)));
            let mismatch = d.standby_armed
                && nt
                    .as_ref()
                    .is_some_and(|(_, t)| {
                        d.standby_track.as_ref().map(|st| st.queue_key())
                            != Some(t.queue_key())
                    });
            (nt, mismatch, d.standby_armed)
        };

        let Some((next_index, next_track)) = next_opt else {
            if armed {
                self.cancel_crossfade();
            }
            return;
        };
        if standby_mismatch {
            self.cancel_crossfade();
        }

        let plan = self.plan_for(&next_track);
        if !plan.mixes() {
            if self.data.lock().is_ok_and(|d| d.standby_armed) {
                self.cancel_crossfade();
            }
            return;
        }

        if self.timed_mix_enabled() {
            self.request_analyses(position, &next_track);
            if self.run_dj_schedule(position, &next_track, next_index, &plan) {
                return;
            }
        }

        let fade_duration = plan.overlap;
        if duration < fade_duration + Duration::from_secs(8) {
            if self.data.lock().is_ok_and(|d| d.standby_armed) {
                self.cancel_crossfade();
            }
            return;
        }
        let remaining = duration.saturating_sub(position);
        let resolve_lead = fade_duration + Duration::from_secs(12);
        let lead = resolve_lead.max(Duration::from_secs(30));
        if remaining <= lead && !remaining.is_zero() {
            self.maybe_early_resolve_next_track(next_track.clone(), next_index);
        }

        let (standby_armed, standby_ready, has_sb, gave_up_same) = {
            let d = self.data.lock().expect("playback lock poisoned");
            (
                d.standby_armed,
                d.standby_ready,
                d.standby_player.is_some(),
                d.mix_gave_up_for == next_track.queue_key(),
            )
        };

        if remaining <= fade_duration + ARM_LEAD && !standby_armed && !gave_up_same {
            let this = Arc::clone(self);
            let track_clone = next_track.clone();
            tokio::spawn(async move {
                this.arm_standby_for_next(track_clone, next_index, None, None)
                    .await;
            });
        }

        if remaining <= fade_duration && standby_armed && standby_ready && has_sb {
            self.start_crossfade(fade_duration, plan.style == MixStyle::FilterSweep);
        }

        if standby_armed
            && !standby_ready
            && remaining <= fade_duration.saturating_sub(Duration::from_secs(3))
        {
            if let Ok(mut d) = self.data.lock() {
                d.mix_gave_up_for = next_track.queue_key();
            }
            self.crumb(&format!(
                "automix gave up key={} (deck not ready)",
                next_track.queue_key()
            ));
            self.cancel_crossfade();
        }
    }

    fn maybe_early_resolve_next_track(
        self: &Arc<Self>,
        next_track: PlayableTrack,
        _next_index: usize,
    ) {
        let cache_key = self.play_cache_key(&next_track, false);
        {
            let mut d = self.data.lock().expect("playback lock poisoned");
            if d.play_cache.get(&cache_key).is_some() {
                return;
            }
            if d.resolve_inflight.contains_key(&cache_key) {
                return;
            }
            let now = Instant::now();
            if next_track.queue_key() == d.crossfade_resolved_key
                && d.last_crossfade_resolve_attempt
                    .is_some_and(|t| now.duration_since(t) < Duration::from_secs(10))
            {
                return;
            }
            d.crossfade_resolved_key = next_track.queue_key();
            d.last_crossfade_resolve_attempt = Some(now);
        }
        let this = Arc::clone(self);
        tokio::spawn(async move {
            if let Some(_stream) = this.resolve_remote(&next_track, false, false).await {
                let maybe_arm = {
                    let d = this.data.lock().expect("playback lock poisoned");
                    let ni = Self::next_index_from(&d, false);
                    let valid = ni.and_then(|idx| {
                        let qt = d.snapshot.queue.get(idx)?;
                        (qt.queue_key() == next_track.queue_key()).then_some(idx)
                    });
                    valid.and_then(|idx| {
                        if d.exclusive_applied
                            || d.snapshot.repeat_mode == RepeatMode::One
                            || d.crossfading
                            || d.standby_armed
                            || d.mix_gave_up_for == next_track.queue_key()
                            || !d.snapshot.is_playing
                        {
                            return None;
                        }
                        let rem = d.snapshot.duration().saturating_sub(d.snapshot.position());
                        Some((idx, rem))
                    })
                };
                if let Some((current_next, rem)) = maybe_arm {
                    let fade = this.current_overlap();
                    if !fade.is_zero() && rem <= fade + ARM_LEAD {
                        this.arm_standby_for_next(next_track, current_next, None, None)
                            .await;
                    }
                }
            }
        });
    }

    async fn arm_standby_for_next(
        self: &Arc<Self>,
        next_track: PlayableTrack,
        next_index: usize,
        dj_plan: Option<DjMixPlan>,
        with_stream: Option<ResolvedStream>,
    ) {
        let stream = {
            let mut d = self.data.lock().expect("playback lock poisoned");
            if d.standby_armed
                || d.crossfading
                || d.exclusive_applied
                || d.snapshot.repeat_mode == RepeatMode::One
            {
                return;
            }
            let cache_key = self.play_cache_key(&next_track, false);
            let s = with_stream
                .or_else(|| self.local_stream(&next_track))
                .or_else(|| d.play_cache.get(&cache_key));
            let Some(stream) = s else {
                return;
            };
            d.standby_armed = true;
            d.standby_ready = false;
            d.standby_track = Some(next_track.clone());
            d.standby_index = next_index as i32;
            d.standby_stream = Some(stream.clone());
            d.armed_dj_plan = dj_plan.clone();
            stream
        };

        let start_at = dj_plan
            .as_ref()
            .filter(|p| p.incoming_start_at > 0.05)
            .map(|p| Duration::from_secs_f64(p.incoming_start_at));

        let Some(sb) = self.ensure_standby_player().await else {
            self.clear_standby_flags();
            return;
        };

        let _ = sb.set_volume(0.0);
        let mut play_url = stream.url.clone();
        if !play_url.starts_with("http") && !play_url.starts_with("file:") {
            if let Ok(u) = url::Url::from_file_path(&play_url) {
                play_url = u.to_string();
            }
        }

        let open_res = {
            let _guard = self.mpv_lock.lock().await;
            if stream.is_lossless {
                let _ = sb.set_property("demuxer-max-bytes", "4MiB");
                let _ = sb.set_property("demuxer-max-back-bytes", "1MiB");
            } else {
                let _ = sb.set_property("demuxer-max-bytes", "2MiB");
                let _ = sb.set_property("demuxer-max-back-bytes", "0");
            }
            self.apply_loudness_to(Some(&sb), &next_track.album);
            sb.open(&play_url, &stream.request_headers, start_at, false)
        };
        if open_res.is_err() {
            self.clear_standby_flags();
            return;
        }

        self.apply_loudness_to(Some(&sb), &next_track.album);
        self.apply_rate_and_pitch_to(&sb);
        if self.dj_eq_wanted() {
            let eq = dj_plan
                .as_ref()
                .map(|dp| DjMixPlanner::eq_at(dp, 0.0))
                .unwrap_or_else(|| DjMixPlanner::eq_for(false, 8, 0.0));
            self.set_deck_eq(Some(sb.as_ref()), eq.in_low, eq.in_high);
        }

        let still_valid = self.data.lock().is_ok_and(|d| {
            d.standby_armed
                && d.standby_track.as_ref().map(|t| t.queue_key()).as_deref()
                    == Some(next_track.queue_key().as_str())
                && d.snapshot.is_playing
                && !d.exclusive_applied
        });
        if !still_valid {
            let _ = sb.stop();
            self.clear_standby_flags();
            return;
        }

        let wait_start = Instant::now();
        while sb.state().duration.is_zero() && wait_start.elapsed() < Duration::from_secs(8) {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let keep = self.data.lock().is_ok_and(|d| {
                d.standby_armed
                    && d.standby_track.as_ref().map(|t| t.queue_key()).as_deref()
                        == Some(next_track.queue_key().as_str())
                    && !d.exclusive_applied
            });
            if !keep {
                return;
            }
        }
        if sb.state().duration.is_zero() {
            return;
        }
        if let Ok(mut d) = self.data.lock() {
            d.standby_ready = true;
        }
    }

    fn clear_standby_flags(&self) {
        if let Ok(mut d) = self.data.lock() {
            d.standby_armed = false;
            d.standby_ready = false;
            d.standby_track = None;
            d.standby_stream = None;
            d.standby_index = -1;
        }
    }

    // ---- Beat-Aware AutoMix -----------------------------------------------

    fn analysis_wanted(&self, key: &str) -> bool {
        let d = match self.data.lock() {
            Ok(g) => g,
            Err(_) => return false,
        };
        if let (Some(cur), Some(cs)) = (&d.snapshot.current, &d.snapshot.stream) {
            if key == Self::tail_key(cur, cs, d.snapshot.duration()) {
                return true;
            }
        }
        if let Some(ni) = Self::next_index_from(&d, false) {
            if let Some(next) = d.snapshot.queue.get(ni) {
                let cache_key = self.play_cache_key_with(&d, next, false);
                let mut pc = d.play_cache.clone();
                if let Some(ns) = self.local_stream(next).or_else(|| pc.get(&cache_key)) {
                    return key == Self::head_key(next, &ns);
                }
            }
        }
        false
    }

    fn next_stream_for(&self, next: &PlayableTrack) -> Option<ResolvedStream> {
        let mut d = self.data.lock().ok()?;
        let now = Instant::now();
        if d.next_stream_memo_key == next.queue_key()
            && d.next_stream_memo_at
                .is_some_and(|t| now.duration_since(t) < Duration::from_secs(1))
        {
            return d.next_stream_memo.clone();
        }
        let cache_key = self.play_cache_key_with(&d, next, false);
        let stream = self
            .local_stream(next)
            .or_else(|| d.play_cache.get(&cache_key));
        d.next_stream_memo_key = next.queue_key();
        d.next_stream_memo_at = Some(now);
        d.next_stream_memo = stream.clone();
        stream
    }

    fn tail_key(t: &PlayableTrack, s: &ResolvedStream, dur: Duration) -> String {
        AutomixAnalyzer::key_for(
            &format!("{}@{}", t.queue_key(), dur.as_secs()),
            &AutomixAnalyzer::source_id(&s.cache_key),
            AnalysisSide::Tail,
        )
    }

    fn head_key(t: &PlayableTrack, s: &ResolvedStream) -> String {
        AutomixAnalyzer::key_for(
            &t.queue_key(),
            &AutomixAnalyzer::source_id(&s.cache_key),
            AnalysisSide::Head,
        )
    }

    fn request_analyses(self: &Arc<Self>, position: Duration, next: &PlayableTrack) {
        let (exclusive, cur, cs, dur) = {
            let d = self.data.lock().expect("playback lock poisoned");
            (
                d.exclusive_applied,
                d.snapshot.current.clone(),
                d.snapshot.stream.clone(),
                d.snapshot.duration(),
            )
        };
        if exclusive {
            return;
        }
        let analyzer = Arc::clone(self.analyzer());
        if let (Some(c), Some(s)) = (cur, cs) {
            if position >= Duration::from_secs(8) && dur > Duration::from_secs(40) {
                let key = Self::tail_key(&c, &s, dur);
                let url = s.url.clone();
                let headers = s.request_headers.clone();
                let an = Arc::clone(&analyzer);
                tokio::spawn(async move {
                    let _ = an
                        .request(key, AnalysisSide::Tail, url, headers, dur)
                        .await;
                });
            }
        }
        if let Some(ns) = self.next_stream_for(next) {
            let key = Self::head_key(next, &ns);
            let url = ns.url.clone();
            let headers = ns.request_headers.clone();
            let an = Arc::clone(&analyzer);
            tokio::spawn(async move {
                let _ = an
                    .request(key, AnalysisSide::Head, url, headers, Duration::ZERO)
                    .await;
            });
        } else {
            let rem = dur.saturating_sub(position);
            if rem <= Duration::from_secs(90) && !rem.is_zero() {
                let ni = self
                    .data
                    .lock()
                    .ok()
                    .and_then(|d| Self::next_index_from(&d, false));
                if let Some(idx) = ni {
                    self.maybe_early_resolve_next_track(next.clone(), idx);
                }
            }
        }
    }

    fn dj_plan_for(
        self: &Arc<Self>,
        next: &PlayableTrack,
        earliest: Option<f64>,
    ) -> Option<DjMixPlan> {
        let ns = self.next_stream_for(next)?;
        let (cur, cs, dur, bars, allow_tempo, key, cached_plan) = {
            let d = self.data.lock().expect("playback lock poisoned");
            let cur = d.snapshot.current.clone()?;
            let cs = d.snapshot.stream.clone()?;
            let tk = Self::tail_key(&cur, &cs, d.snapshot.duration());
            let hk = Self::head_key(next, &ns);
            let bars = self.prefs.auto_mix_bars().max(1) as u32;
            let allow_tempo =
                (d.snapshot.pitch - 1.0).abs() <= 0.005 && d.mix_faults.beat_mix_allowed();
            let late = earliest
                .map(|e| format!("|late{}", (e / 4.0).floor() as i64))
                .unwrap_or_default();
            let key = format!("{tk}>{hk}|{bars}|{allow_tempo}{late}");
            let cached = if key == d.dj_plan_key {
                Some(d.dj_plan.clone())
            } else {
                None
            };
            (
                cur,
                cs,
                d.snapshot.duration(),
                bars,
                allow_tempo,
                key,
                cached,
            )
        };
        if let Some(plan) = cached_plan {
            return plan;
        }
        let tk = Self::tail_key(&cur, &cs, dur);
        let hk = Self::head_key(next, &ns);
        let analyzer = self.analyzer();
        let tail = analyzer.cached(&tk)?;
        let head = analyzer.cached(&hk)?;
        let in_dur = if !next.duration().is_zero() {
            next.duration().as_secs_f64()
        } else if head.window_end < 59.5 {
            head.window_end
        } else {
            1e6
        };
        let plan = DjMixPlanner::plan(
            &tail,
            &head,
            dur.as_secs_f64(),
            in_dur,
            bars,
            allow_tempo,
            earliest,
        );
        if let Ok(mut d) = self.data.lock() {
            d.dj_plan_key = key;
            d.dj_plan = plan.clone();
        }
        if let Some(ref p) = plan {
            self.crumb(&format!(
                "automix djplan {} -> {} {} bars={} out={:.2}s end={:.2}s in={:.2}s rate={:.4}",
                cur.queue_key(),
                next.queue_key(),
                p.reason,
                p.bars,
                p.mix_out_start,
                p.mix_out_end(),
                p.incoming_cue,
                p.rate
            ));
        } else {
            self.crumb(&format!(
                "automix djplan {} -> {} none",
                cur.queue_key(),
                next.queue_key()
            ));
        }
        plan
    }

    fn run_dj_schedule(
        self: &Arc<Self>,
        position: Duration,
        next: &PlayableTrack,
        next_index: usize,
        _mix_plan: &MixPlan,
    ) -> bool {
        let (standby_armed, armed_dj_plan, standby_ready, has_sb, gave_up_same) = {
            let d = self.data.lock().expect("playback lock poisoned");
            (
                d.standby_armed,
                d.armed_dj_plan.clone(),
                d.standby_ready,
                d.standby_player.is_some(),
                d.mix_gave_up_for == next.queue_key(),
            )
        };
        if standby_armed && armed_dj_plan.is_none() {
            return false;
        }
        let mut dp = match armed_dj_plan.clone().or_else(|| self.dj_plan_for(next, None)) {
            Some(p) => p,
            None => return false,
        };
        let pos = position.as_secs_f64();
        if !standby_armed && pos >= dp.trigger_at() - 0.5 {
            let Some(late) = self.dj_plan_for(next, Some(pos + 8.0)) else {
                return false;
            };
            dp = late;
        }
        if !standby_armed && pos >= dp.trigger_at() - ARM_LEAD.as_secs_f64() && !gave_up_same {
            let this = Arc::clone(self);
            let next_owned = next.clone();
            let ns = self.next_stream_for(next);
            tokio::spawn(async move {
                this.arm_standby_for_next(next_owned, next_index, Some(dp), ns)
                    .await;
            });
            return true;
        }
        if standby_armed && standby_ready && has_sb {
            if let Some(armed_plan) = armed_dj_plan {
                if pos >= armed_plan.trigger_at() - 0.1 {
                    self.start_dj_mix(armed_plan);
                    return true;
                }
            }
        }
        if standby_armed && !standby_ready && pos >= dp.mix_out_start + 2.0 {
            if let Ok(mut d) = self.data.lock() {
                d.mix_gave_up_for = next.queue_key();
            }
            self.mix_fault(&format!("gave up key={} (deck not ready)", next.queue_key()));
            self.cancel_crossfade();
        }
        true
    }

    fn start_dj_mix(self: &Arc<Self>, plan: DjMixPlan) {
        let (sb, full_vol, speed, track_key) = {
            let mut d = self.data.lock().expect("playback lock poisoned");
            if d.crossfading || !d.standby_armed {
                return;
            }
            let Some(sb) = d.standby_player.clone() else {
                return;
            };
            d.crossfading = true;
            let now = Instant::now();
            d.mix_started_at = Some(now);
            d.dj_mix_wall_start = Some(now);
            let full = Self::full_deck_volume_from(&d);
            d.crossfade_target_volume = full / 100.0;
            let spd = if d.snapshot.speed <= 0.0 {
                1.0
            } else {
                d.snapshot.speed
            };
            d.beat_lock = Some(DjBeatLock::new(plan.clone(), spd));
            let tk = d
                .standby_track
                .as_ref()
                .map(|t| t.queue_key())
                .unwrap_or_default();
            (sb, full, spd, tk)
        };
        let _ = full_vol;
        self.crumb(&format!(
            "automix start key={track_key} {} bars={} blend={:.1}s",
            plan.reason, plan.bars, plan.blend_sec
        ));
        if sb.set_volume(0.0).is_err()
            || (plan.beatmatched() && sb.set_rate(speed * plan.rate).is_err())
            || sb.play().is_err()
        {
            self.cancel_crossfade();
            return;
        }

        let max_wall = Duration::from_secs_f64(
            ((plan.mix_out_end() - plan.trigger_at()) / speed + 6.0).max(1.0),
        );
        let this = Arc::clone(self);
        let handle = tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_millis(25));
            let mut last_eq = DjEq::new(f64::NAN, f64::NAN, f64::NAN, f64::NAN);
            let mut last_out_pos = -1.0_f64;
            let mut last_in_pos = -1.0_f64;
            let mut out_moved_at = Instant::now();
            let mut in_moved_at = Instant::now();

            loop {
                interval.tick().await;
                let (crossfading, out_opt, master_target, wall_start, sb_key) = {
                    let d = this.data.lock().expect("playback lock poisoned");
                    (
                        d.crossfading,
                        d.player.clone(),
                        d.crossfade_target_volume,
                        d.dj_mix_wall_start,
                        d.standby_track
                            .as_ref()
                            .map(|t| t.queue_key())
                            .unwrap_or_default(),
                    )
                };
                if !crossfading {
                    break;
                }
                let Some(out) = out_opt else {
                    continue;
                };
                let out_pos = out.state().position.as_secs_f64();
                let progress = ((out_pos - plan.mix_out_start) / plan.blend_sec).clamp(0.0, 1.0);
                let now = Instant::now();
                let in_pos_now = sb.state().position.as_secs_f64();
                if (out_pos - last_out_pos).abs() > f64::EPSILON {
                    last_out_pos = out_pos;
                    out_moved_at = now;
                }
                if (in_pos_now - last_in_pos).abs() > f64::EPSILON {
                    last_in_pos = in_pos_now;
                    in_moved_at = now;
                }
                let stall = Duration::from_secs(3);
                if now.duration_since(in_moved_at) > stall {
                    this.mix_fault(&format!("incoming deck stalled at {in_pos_now:.1}s"));
                    if let Ok(mut d) = this.data.lock() {
                        d.mix_gave_up_for = sb_key;
                    }
                    this.cancel_crossfade();
                    break;
                }
                if now.duration_since(out_moved_at) > stall {
                    this.mix_fault(&format!("outgoing deck stalled at {out_pos:.1}s"));
                    this.complete_crossfade();
                    break;
                }

                let master = (master_target * 100.0).clamp(0.0, 100.0);
                let (og, ig) = DjMixPlanner::gains(plan.beatmatched(), progress);
                let _ = out.set_volume((og * master).clamp(0.0, 100.0));
                let _ = sb.set_volume((ig * master).clamp(0.0, 100.0));

                let eq = DjMixPlanner::eq_at(
                    &plan,
                    if out_pos < plan.mix_out_start {
                        0.0
                    } else {
                        progress
                    },
                );
                if this.dj_eq_wanted() && Self::eq_moved(last_eq, eq) {
                    last_eq = eq;
                    this.set_deck_eq(Some(out.as_ref()), eq.out_low, eq.out_high);
                    this.set_deck_eq(Some(sb.as_ref()), eq.in_low, eq.in_high);
                }

                if plan.beatmatched() {
                    let o = Self::deck_clock(out.as_ref());
                    let i = Self::deck_clock(sb.as_ref());
                    let action = {
                        let mut d = this.data.lock().expect("playback lock poisoned");
                        if !d.crossfading {
                            None
                        } else if let Some(ref mut lock) = d.beat_lock {
                            lock.sample(o, i);
                            Some(lock.step(SystemTime::now()))
                        } else {
                            None
                        }
                    };
                    if let Some(act) = action {
                        if let Some(seek_to) = act.seek_to {
                            let _ = sb.seek(Duration::from_secs_f64(seek_to.max(0.0)));
                        } else if let Some(rate) = act.rate {
                            let _ = sb.set_rate(rate);
                        }
                    }
                }

                if progress >= 1.0
                    || wall_start.is_some_and(|w| now.duration_since(w) > max_wall)
                {
                    this.complete_crossfade();
                    break;
                }
            }
        });
        if let Ok(mut d) = self.data.lock() {
            if let Some(prev) = d.crossfade_task.replace(handle) {
                prev.abort();
            }
        }
    }

    fn dj_eq_wanted(&self) -> bool {
        let (broken, live) = self
            .data
            .lock()
            .map(|d| (d.dj_eq_broken, d.dj_eq_live))
            .unwrap_or((false, None));
        self.prefs.auto_mix_spectral() && !broken && live != Some(false)
    }

    fn eq_moved(a: DjEq, b: DjEq) -> bool {
        !((a.out_low - b.out_low).abs() < 0.4
            && (a.out_high - b.out_high).abs() < 0.4
            && (a.in_low - b.in_low).abs() < 0.4
            && (a.in_high - b.in_high).abs() < 0.4)
    }

    fn set_deck_eq(&self, deck: Option<&dyn MpvDeck>, low_db: f64, high_db: f64) {
        let Some(deck) = deck else {
            return;
        };
        if self
            .data
            .lock()
            .is_ok_and(|d| d.dj_eq_live == Some(false))
        {
            return;
        }
        let lo = format!("{low_db:.1}");
        let hi = format!("{high_db:.1}");
        let r1 = deck.command(&["af-command", "lwdj", "g", &lo, "equalizer@lwlo"]);
        let r2 = deck.command(&["af-command", "lwdj", "g", &hi, "equalizer@lwhi"]);
        if r1.is_ok() && r2.is_ok() {
            let became_live = {
                let mut d = self.data.lock().expect("playback lock poisoned");
                if d.dj_eq_live.is_none() {
                    d.dj_eq_live = Some(true);
                    true
                } else {
                    false
                }
            };
            if became_live {
                self.crumb("automix eq live");
            }
        } else {
            let became_unavail = {
                let mut d = self.data.lock().expect("playback lock poisoned");
                if d.dj_eq_live.is_none() {
                    d.dj_eq_live = Some(false);
                    true
                } else {
                    false
                }
            };
            if became_unavail {
                self.crumb("automix eq unavailable");
            }
        }
    }

    fn deck_clock(p: &dyn MpvDeck) -> f64 {
        if let Some(raw) = p.get_property("time-pos") {
            if let Ok(v) = raw.trim().parse::<f64>() {
                if v.is_finite() {
                    return v;
                }
            }
        }
        p.state().position.as_secs_f64()
    }

    fn ramp_rate_back(self: &Arc<Self>, deck: Arc<dyn MpvDeck>, from: f64) {
        let to = {
            let mut d = self.data.lock().expect("playback lock poisoned");
            if let Some(t) = d.rate_ramp_task.take() {
                t.abort();
            }
            if d.snapshot.speed <= 0.0 {
                1.0
            } else {
                d.snapshot.speed
            }
        };
        if (from - to).abs() < 0.001 {
            self.apply_rate_and_pitch_to(&deck);
            return;
        }
        let this = Arc::clone(self);
        let handle = tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_millis(100));
            const STEPS: usize = 80;
            for i in 1..=STEPS {
                interval.tick().await;
                let still_primary = this
                    .data
                    .lock()
                    .ok()
                    .and_then(|d| d.player.as_ref().map(|p| p.id() == deck.id()))
                    .unwrap_or(false);
                if !still_primary {
                    break;
                }
                let p = i as f64 / STEPS as f64;
                let s = p * p * (3.0 - 2.0 * p);
                let _ = deck.set_rate(from + (to - from) * s);
            }
            this.apply_rate_and_pitch_to(&deck);
            if let Ok(mut d) = this.data.lock() {
                d.rate_ramp_task = None;
            }
        });
        if let Ok(mut d) = self.data.lock() {
            d.rate_ramp_task = Some(handle);
        }
    }

    fn full_deck_volume_from(d: &PlaybackData) -> f64 {
        let v = if d.lock_software_volume || d.hardware_volume {
            1.0
        } else {
            d.snapshot.volume
        };
        v.clamp(0.0, 1.0) * 100.0
    }

    fn expected_deck_rate_from(d: &PlaybackData) -> f64 {
        let pitch = d.snapshot.pitch.clamp(0.5, 1.5);
        if (pitch - 1.0).abs() > 0.005 {
            return pitch;
        }
        if d.snapshot.speed <= 0.0 {
            1.0
        } else {
            d.snapshot.speed
        }
    }

    fn mix_fault(&self, why: &str) {
        let msg = {
            let mut d = self.data.lock().expect("playback lock poisoned");
            let num = d.mix_faults.faults() + 1;
            self.crumb(&format!("automix fault #{num}: {why}"));
            d.mix_faults.record()
        };
        if let Some(change) = msg {
            self.crumb(&format!("automix safety: {change}"));
        }
    }

    fn abort_mix_safely(&self) {
        self.cancel_crossfade();
        let (sb, p, full_vol) = {
            let mut d = self.data.lock().expect("playback lock poisoned");
            if let Some(t) = d.crossfade_task.take() {
                t.abort();
            }
            d.crossfading = false;
            d.standby_armed = false;
            d.standby_ready = false;
            d.armed_dj_plan = None;
            d.mix_started_at = None;
            (
                d.standby_player.clone(),
                d.player.clone(),
                Self::full_deck_volume_from(&d),
            )
        };
        if let Some(sb_deck) = sb {
            let _ = sb_deck.set_volume(0.0);
        }
        if let Some(p_deck) = p {
            let _ = p_deck.set_volume(full_vol);
        }
    }

    fn start_mix_watchdog(self: &Arc<Self>) {
        let this = Arc::clone(self);
        let handle = tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(1));
            loop {
                interval.tick().await;
                this.run_mix_watchdog();
            }
        });
        if let Ok(mut d) = self.data.lock() {
            if let Some(prev) = d.mix_watchdog_task.replace(handle) {
                prev.abort();
            }
        }
    }

    pub fn run_mix_watchdog(self: &Arc<Self>) {
        let (repairs, sb, p, full_vol, exclusive, standby_ready, has_sb_track, standby_armed) = {
            let mut d = self.data.lock().expect("playback lock poisoned");
            let Some(p) = d.player.clone() else {
                return;
            };
            let sb = d.standby_player.clone();
            let ps = p.state();
            let sb_reading = sb.as_ref().map(|s| {
                let ss = s.state();
                DeckReading {
                    volume: ss.volume,
                    playing: ss.playing,
                    rate: ss.rate,
                    position: ss.position,
                }
            });
            let mix_age = d
                .mix_started_at
                .map(|t| t.elapsed())
                .unwrap_or(Duration::ZERO);
            let repairs = check_mix(&MixGuardInput {
                mixing: d.crossfading,
                armed: d.standby_armed,
                ramping: d.rate_ramp_task.is_some(),
                full_volume: Self::full_deck_volume_from(&d) * d.playback_gain,
                expected_rate: Self::expected_deck_rate_from(&d),
                primary: DeckReading {
                    volume: ps.volume,
                    playing: ps.playing,
                    rate: ps.rate,
                    position: ps.position,
                },
                standby: sb_reading,
                mix_age,
                max_mix_age: Duration::from_secs(60),
                resolving: d.resolving,
            });
            let confirmed: Vec<MixRepair> = repairs
                .iter()
                .copied()
                .filter(|r| {
                    *r == MixRepair::AbortStuckMix || d.pending_repairs.contains(r)
                })
                .collect();
            d.pending_repairs = repairs.into_iter().collect();
            for r in &confirmed {
                d.pending_repairs.remove(r);
            }
            (
                confirmed,
                sb,
                p,
                Self::full_deck_volume_from(&d) * d.playback_gain,
                d.exclusive_applied,
                d.standby_ready,
                d.standby_track.is_some(),
                d.standby_armed,
            )
        };

        for r in repairs {
            self.mix_fault(&format!("watchdog {r:?}"));
            match r {
                MixRepair::AbortStuckMix => {
                    if standby_ready && has_sb_track {
                        self.complete_crossfade();
                    } else {
                        self.abort_mix_safely();
                    }
                }
                MixRepair::SilenceStandby => {
                    if let Some(ref sb_deck) = sb {
                        let _ = sb_deck.set_volume(0.0);
                        if !standby_armed {
                            let _ = sb_deck.stop();
                        }
                    }
                }
                MixRepair::RestorePrimaryVolume => {
                    let _ = p.set_volume(full_vol);
                }
                MixRepair::RestoreRate => {
                    if !exclusive {
                        self.apply_rate_and_pitch_to(&p);
                    }
                }
            }
        }
    }

    fn on_filter_graph_error(self: &Arc<Self>, text: &str) {
        let extra_on = self.clarity_on()
            || self.prefs.raw_prefs().vocals() != 0
            || self.prefs.raw_prefs().reverb() != 0;
        let action_needed = {
            let mut d = self.data.lock().expect("playback lock poisoned");
            if !d.filter_error_logged {
                d.filter_error_logged = true;
                let clipped: String = text.chars().take(120).collect();
                self.crumb(&format!("filter rejected (not a stream error): {clipped}"));
            }
            if !d.processing_disabled && (!d.eq_filter.is_empty() || extra_on) {
                d.processing_disabled = true;
                self.crumb("processing filter rejected -> disabled, reopening");
                true
            } else if !d.dj_eq_broken && d.current_audio_filter.contains("@lwdj") {
                d.dj_eq_broken = true;
                d.dj_eq_live = Some(false);
                self.crumb("automix eq stage rejected -> removed for this session");
                true
            } else {
                false
            }
        };
        if !action_needed {
            return;
        }
        self.rebuild_processing_filter();
        self.recover_from_filter_error();
        self.notify_processing();
    }

    fn recover_from_filter_error(self: &Arc<Self>) {
        let (in_mix, idx, pos, key) = {
            let d = self.data.lock().expect("playback lock poisoned");
            (
                d.crossfading || d.standby_armed,
                d.snapshot.current_index,
                d.snapshot.position(),
                d.snapshot.current.as_ref().map(|t| t.queue_key()),
            )
        };
        if in_mix {
            self.apply_rate_and_pitch();
            return;
        }
        let this = Arc::clone(self);
        tokio::spawn(async move {
            this.apply_rate_and_pitch();
            if let Some(k) = key {
                if pos > Duration::from_secs(3) {
                    if let Ok(mut d) = this.data.lock() {
                        d.resume_key = k;
                        d.resume_at = Some(pos);
                    }
                }
            }
            if idx >= 0 {
                this.resolve_and_open(idx as usize, false, false, 0).await;
            }
        });
    }

    fn start_crossfade(self: &Arc<Self>, fade_duration: Duration, sweep: bool) {
        let (sb, timed_mix, eq_wanted) = {
            let mut d = self.data.lock().expect("playback lock poisoned");
            if d.crossfading || !d.standby_armed {
                return;
            }
            let Some(sb) = d.standby_player.clone() else {
                return;
            };
            d.crossfading = true;
            d.crossfade_duration = Some(fade_duration);
            let now = Instant::now();
            d.crossfade_start_time = Some(now);
            d.mix_started_at = Some(now);
            d.crossfade_target_volume = Self::full_deck_volume_from(&d) / 100.0;
            let track_key = d
                .standby_track
                .as_ref()
                .map(|t| t.queue_key())
                .unwrap_or_default();
            let tm = self.timed_mix_enabled();
            let eq_w = sweep && tm && self.prefs.auto_mix_spectral() && !d.dj_eq_broken && d.dj_eq_live != Some(false);
            self.crumb(&format!(
                "automix start key={track_key} overlap={}s eq={eq_w}",
                fade_duration.as_secs()
            ));
            (sb, tm, eq_w)
        };
        if sb.play().is_err() {
            self.cancel_crossfade();
            return;
        }

        let this = Arc::clone(self);
        let handle = tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_millis(25));
            let mut last_eq = DjEq::new(f64::NAN, f64::NAN, f64::NAN, f64::NAN);
            loop {
                interval.tick().await;
                let (crossfading, start_opt, dur_opt, target_vol, out_opt) = {
                    let d = this.data.lock().expect("playback lock poisoned");
                    (
                        d.crossfading,
                        d.crossfade_start_time,
                        d.crossfade_duration,
                        d.crossfade_target_volume,
                        d.player.clone(),
                    )
                };
                if !crossfading {
                    break;
                }
                let (Some(start), Some(dur)) = (start_opt, dur_opt) else {
                    break;
                };
                let denom = dur.as_secs_f64().max(0.001);
                let progress = (start.elapsed().as_secs_f64() / denom).clamp(0.0, 1.0);
                let master = (target_vol * 100.0).clamp(0.0, 100.0);
                let (out_gain, in_gain) = if timed_mix {
                    MixPlanner::gains(progress)
                } else {
                    let ang = progress * std::f64::consts::FRAC_PI_2;
                    (ang.cos(), ang.sin())
                };
                if let Some(ref out) = out_opt {
                    let _ = out.set_volume((out_gain * master).clamp(0.0, 100.0));
                }
                let _ = sb.set_volume((in_gain * master).clamp(0.0, 100.0));

                if eq_wanted {
                    let eq = DjMixPlanner::eq_for(false, 8, progress);
                    if Self::eq_moved(last_eq, eq) {
                        last_eq = eq;
                        this.set_deck_eq(out_opt.as_deref(), eq.out_low, eq.out_high);
                        this.set_deck_eq(Some(sb.as_ref()), eq.in_low, eq.in_high);
                    }
                }
                if progress >= 1.0 {
                    this.complete_crossfade();
                    break;
                }
            }
        });
        if let Ok(mut d) = self.data.lock() {
            if let Some(prev) = d.crossfade_task.replace(handle) {
                prev.abort();
            }
        }
    }

    fn write_af(&self, player: &Arc<dyn MpvDeck>, af: &str) {
        let written = {
            let d = self.data.lock().expect("playback lock poisoned");
            d.af_written.get(&player.id()).cloned()
        };
        if written.as_deref() == Some(af) {
            return;
        }
        // Same clarity graph, new values: change them in place (no rebuild,
        // no dropout). Falls through to a full write if any command fails.
        if let Some(cmds) = written.as_deref().and_then(|w| clarity_live_commands(w, af)) {
            let label = if af.contains("@lwdj:") { "lwdj" } else { "lwcl" };
            let ok = cmds.iter().all(|(target, key, value)| {
                player
                    .command(&["af-command", label, key, value, target])
                    .is_ok()
            });
            if ok {
                let mut d = self.data.lock().expect("playback lock poisoned");
                d.af_written.insert(player.id(), af.to_string());
                return;
            }
        }
        let mid_side = uses_mid_side(af);
        if mid_side != written.as_deref().is_some_and(uses_mid_side) {
            let matrix = if mid_side { MID_SIDE_MATRIX } else { "" };
            let _ = player.set_property("audio-swresample-o", matrix);
        }
        if player.set_property("af", af).is_ok() {
            let mut d = self.data.lock().expect("playback lock poisoned");
            d.af_written.insert(player.id(), af.to_string());
            if d.player.as_ref().is_some_and(|p| p.id() == player.id()) {
                d.primary_af_changed_at = Some(Instant::now());
            }
        }
    }

    fn complete_crossfade(self: &Arc<Self>) {
        let (
            incoming_track,
            incoming_index,
            incoming_stream,
            sb,
            old_primary,
            dj_plan,
            full_vol,
            mean_err,
            playback_af,
        ) = {
            let mut d = self.data.lock().expect("playback lock poisoned");
            if !d.crossfading {
                return;
            }
            d.mix_started_at = None;
            if let Some(t) = d.crossfade_task.take() {
                t.abort();
            }
            let Some(incoming_track) = d.standby_track.take() else {
                drop(d);
                self.cancel_crossfade();
                return;
            };
            let Some(sb) = d.standby_player.clone() else {
                drop(d);
                self.cancel_crossfade();
                return;
            };
            let incoming_index = d.standby_index;
            let incoming_stream = d.standby_stream.take();
            let old_primary = d.player.replace(Arc::clone(&sb));
            d.standby_player = old_primary.clone();
            let dj_plan = d.armed_dj_plan.take();
            let mean_err = d
                .beat_lock
                .as_ref()
                .map(|l| l.mean_audible_error())
                .unwrap_or(0.0);
            d.beat_lock = None;
            let full_vol = Self::full_deck_volume_from(&d);
            let playback_af = self.playback_af_from(&d);

            let sb_state = sb.state();
            d.active_queue_key = incoming_track.queue_key();
            d.audio_clock_key = incoming_track.queue_key();
            d.audio_clock_start = Some(Instant::now());
            d.audio_open_done_at = Some(Instant::now());

            d.snapshot.current_index = incoming_index;
            d.snapshot.current = Some(incoming_track.clone());
            d.snapshot.stream = incoming_stream.clone();
            if let Some(ref st) = incoming_stream {
                d.snapshot.bitrate_kbps = st.bitrate_kbps;
            }
            d.snapshot.is_playing = true;
            d.snapshot.is_buffering = false;
            d.snapshot.position_ms = sb_state.position.as_millis() as u64;
            d.snapshot.duration_ms = sb_state.duration.as_millis() as u64;
            d.snapshot.error = None;

            d.crossfading = false;
            d.standby_armed = false;
            d.standby_ready = false;
            d.standby_index = -1;

            (
                incoming_track,
                incoming_index,
                incoming_stream,
                sb,
                old_primary,
                dj_plan,
                full_vol,
                mean_err,
                playback_af,
            )
        };
        let _ = (incoming_index, incoming_stream);

        self.flush_scrobble(true);
        if let Some(ref old) = old_primary {
            let _ = old.stop();
            let _ = old.set_volume(0.0);
            self.write_af(old, &playback_af);

            let this = Arc::clone(self);
            let old_clone = Arc::clone(old);
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(2)).await;
                let take_old = {
                    let mut d = this.data.lock().expect("playback lock poisoned");
                    if d.standby_player
                        .as_ref()
                        .is_some_and(|p| p.id() == old_clone.id())
                    {
                        d.standby_player.take()
                    } else {
                        None
                    }
                };
                if let Some(old_deck) = take_old {
                    let _ = old_deck.stop();
                    old_deck.dispose();
                }
            });
        }

        if let Some(ref dp) = dj_plan {
            self.crumb(&format!(
                "automix handoff key={} {} phase_err_ms={}",
                incoming_track.queue_key(),
                dp.reason,
                (mean_err * 1000.0).round() as i64
            ));
        }

        let _ = sb.set_volume(full_vol);
        self.set_deck_eq(Some(sb.as_ref()), 0.0, 0.0);
        if dj_plan.as_ref().is_none_or(|dp| !dp.beatmatched()) {
            self.apply_rate_and_pitch_to(&sb);
        }
        self.apply_loudness_to(Some(&sb), &incoming_track.album);
        if dj_plan.as_ref().is_some_and(|dp| dp.beatmatched()) {
            let cur_rate = sb.state().rate;
            self.ramp_rate_back(Arc::clone(&sb), cur_rate);
        }
        if !sb.state().playing {
            let _ = sb.play();
        }

        self.emit_snapshot(self.snapshot());
        self.begin_scrobble_window(&incoming_track);
        self.refresh_ao_format();
        self.prefetch_neighbors(false);
        self.maybe_refill_radio();
        self.schedule_persist();
    }

    /// Ordered teardown for app quit.
    pub async fn dispose_player(self: &Arc<Self>) {
        self.cancel_crossfade();
        self.flush_scrobble(false);
        let (standby, player, tasks) = {
            let mut d = self.data.lock().expect("playback lock poisoned");
            if let Some(t) = d.mix_watchdog_task.take() {
                t.abort();
            }
            if let Some(t) = d.sleep_task.take() {
                t.abort();
            }
            if let Some(t) = d.persist_task.take() {
                t.abort();
            }
            if let Some(t) = d.eq_debounce_task.take() {
                t.abort();
            }
            d.resolve_generation += 1;
            d.resolving = false;
            d.resolving_index = -1;
            d.active_queue_key.clear();
            let tasks: Vec<JoinHandle<()>> = d.deck_event_tasks.drain(..).collect();
            (d.standby_player.take(), d.player.take(), tasks)
        };
        for t in tasks {
            t.abort();
        }
        if let Some(sb) = standby {
            let _ = sb.stop();
            sb.dispose();
        }
        if let Some(p) = player {
            let _ = tokio::time::timeout(Duration::from_secs(2), async {
                let _guard = self.mpv_lock.lock().await;
                let _ = p.stop();
                p.dispose();
            })
            .await;
        }
    }

    // ---- Queue API --------------------------------------------------------

    pub async fn play(
        self: &Arc<Self>,
        track: PlayableTrack,
        source_label: &str,
        start_radio: bool,
    ) {
        self.play_queue(vec![track], 0, source_label, false, start_radio)
            .await;
    }

    pub async fn play_queue(
        self: &Arc<Self>,
        tracks: Vec<PlayableTrack>,
        start_index: usize,
        source_label: &str,
        start_shuffled: bool,
        endless_radio: bool,
    ) {
        self.cancel_crossfade();
        if !self.ensure_player().await {
            return;
        }
        if tracks.is_empty() {
            return;
        }
        let mut index = start_index.min(tracks.len() - 1);
        let mut queue = tracks.clone();
        let mut shuffle = self.snapshot().shuffle_enabled;
        if start_shuffled {
            shuffle = true;
            let start_id = tracks[index].media_id();
            Self::shuffle_slice(&mut queue);
            index = queue
                .iter()
                .position(|t| t.media_id() == start_id)
                .unwrap_or(0);
        }
        {
            let mut d = self.data.lock().expect("playback lock poisoned");
            d.endless_radio = endless_radio;
            d.radio_seeds.clear();
            d.unavailable.clear();
            d.lossless_bypass.clear();
            d.prefetch_seed_key.clear();
            Self::rebuild_shuffle_order_in(&mut d, queue.len(), index as i32);
            d.snapshot.set_queue(queue.clone());
            d.snapshot.current_index = index as i32;
            d.snapshot.current = Some(queue[index].clone());
            d.snapshot.source_label = source_label.to_string();
            d.snapshot.shuffle_enabled = shuffle;
            d.snapshot.is_buffering = true;
            d.snapshot.error = None;
            d.snapshot.position_ms = 0;
            d.snapshot.duration_ms = 0;
        }
        self.emit_snapshot(self.snapshot());
        self.resolve_and_open(index, false, false, 0).await;
    }

    pub async fn play_next(self: &Arc<Self>, track: PlayableTrack) {
        {
            let mut d = self.data.lock().expect("playback lock poisoned");
            let at = if d.snapshot.current_index >= 0 {
                (d.snapshot.current_index as usize + 1).min(d.snapshot.queue.len())
            } else {
                d.snapshot.queue.len()
            };
            d.snapshot.queue_mut().insert(at, track);
            Self::insert_into_shuffle_order(&mut d, at, 1, true);
        }
        self.emit_snapshot(self.snapshot());
        self.schedule_persist();
        self.prefetch_neighbors(false);
    }

    pub async fn play_next_all(self: &Arc<Self>, tracks: Vec<PlayableTrack>) {
        if tracks.is_empty() {
            return;
        }
        {
            let mut d = self.data.lock().expect("playback lock poisoned");
            let at = if d.snapshot.current_index >= 0 {
                (d.snapshot.current_index as usize + 1).min(d.snapshot.queue.len())
            } else {
                d.snapshot.queue.len()
            };
            let count = tracks.len();
            d.snapshot.queue_mut().splice(at..at, tracks);
            Self::insert_into_shuffle_order(&mut d, at, count, true);
        }
        self.emit_snapshot(self.snapshot());
        self.schedule_persist();
        self.prefetch_neighbors(false);
    }

    pub async fn add_to_queue(self: &Arc<Self>, track: PlayableTrack) {
        {
            let mut d = self.data.lock().expect("playback lock poisoned");
            let at = d.snapshot.queue.len();
            d.snapshot.queue_mut().push(track);
            Self::insert_into_shuffle_order(&mut d, at, 1, false);
        }
        self.emit_snapshot(self.snapshot());
        self.schedule_persist();
        self.prefetch_neighbors(false);
    }

    pub async fn add_to_queue_all(self: &Arc<Self>, tracks: Vec<PlayableTrack>) {
        if tracks.is_empty() {
            return;
        }
        {
            let mut d = self.data.lock().expect("playback lock poisoned");
            let (at, count) = (d.snapshot.queue.len(), tracks.len());
            d.snapshot.queue_mut().extend(tracks);
            Self::insert_into_shuffle_order(&mut d, at, count, false);
        }
        self.emit_snapshot(self.snapshot());
        self.schedule_persist();
        self.prefetch_neighbors(false);
    }

    pub async fn remove_at(self: &Arc<Self>, index: usize) {
        enum Action {
            StopAndClear,
            ResolveCurrent(usize),
            Done,
        }
        let action = {
            let mut d = self.data.lock().expect("playback lock poisoned");
            if index >= d.snapshot.queue.len() {
                return;
            }
            let after = d
                .snapshot
                .shuffle_enabled
                .then(|| Self::neighbor_index_from(&d, 1))
                .flatten()
                .filter(|&next| next != index)
                .unwrap_or(index);
            d.snapshot.queue_mut().remove(index);
            let shift = |i: usize| if i > index { i - 1 } else { i };
            let order: Vec<usize> = d
                .snapshot
                .shuffle_order
                .iter()
                .filter(|&&i| i != index)
                .map(|&i| shift(i))
                .collect();
            d.snapshot.shuffle_order = Arc::new(order);
            let cur_idx = d.snapshot.current_index;
            if (index as i32) < cur_idx {
                d.snapshot.current_index -= 1;
                Action::Done
            } else if (index as i32) == cur_idx {
                if d.snapshot.queue.is_empty() {
                    Action::StopAndClear
                } else {
                    let clamped = shift(after).min(d.snapshot.queue.len() - 1);
                    d.snapshot.current_index = clamped as i32;
                    d.snapshot.current = Some(d.snapshot.queue[clamped].clone());
                    Action::ResolveCurrent(clamped)
                }
            } else {
                Action::Done
            }
        };
        match action {
            Action::StopAndClear => self.stop_and_clear().await,
            Action::ResolveCurrent(idx) => {
                self.emit_snapshot(self.snapshot());
                self.resolve_and_open(idx, false, false, 0).await;
            }
            Action::Done => {
                self.emit_snapshot(self.snapshot());
                self.schedule_persist();
            }
        }
    }

    pub async fn clear_upcoming(&self) {
        {
            let mut d = self.data.lock().expect("playback lock poisoned");
            if d.snapshot.current_index < 0 {
                return;
            }
            let cur = d.snapshot.current_index as usize;
            let order = Arc::clone(&d.snapshot.shuffle_order);
            let played = order.iter().position(|&i| i == cur).map(|pos| &order[..=pos]);
            if let Some(played) = played.filter(|_| d.snapshot.shuffle_enabled) {
                // Up next is the rest of the shuffled order, wherever those songs sit in the queue.
                let mut kept = played.to_vec();
                kept.sort_unstable();
                let new_index = |old: usize| kept.partition_point(|&i| i < old);
                let queue = kept
                    .iter()
                    .filter_map(|&i| d.snapshot.queue.get(i).cloned())
                    .collect();
                let order = played.iter().map(|&i| new_index(i)).collect();
                d.snapshot.set_queue(queue);
                d.snapshot.current_index = new_index(cur) as i32;
                d.snapshot.shuffle_order = Arc::new(order);
            } else {
                let keep = (cur + 1).min(d.snapshot.queue.len());
                d.snapshot.queue_mut().truncate(keep);
            }
        }
        self.emit_snapshot(self.snapshot());
        self.schedule_persist();
    }

    pub async fn move_in_queue(&self, old_index: usize, new_index: usize) {
        {
            let mut d = self.data.lock().expect("playback lock poisoned");
            let len = d.snapshot.queue.len();
            if old_index >= len || new_index > len {
                return;
            }
            if old_index == new_index || old_index + 1 == new_index {
                return;
            }
            let cur_key = d.snapshot.current.as_ref().map(|c| c.queue_key());
            let pos = {
                let q = d.snapshot.queue_mut();
                let item = q.remove(old_index);
                let mut adjusted = new_index;
                if new_index > old_index {
                    adjusted -= 1;
                }
                let pos = adjusted.min(q.len());
                q.insert(pos, item);
                pos
            };
            let moved = |i: usize| {
                if i == old_index {
                    return pos;
                }
                let gap_closed = if i > old_index { i - 1 } else { i };
                if gap_closed >= pos { gap_closed + 1 } else { gap_closed }
            };
            let order: Vec<usize> = d.snapshot.shuffle_order.iter().map(|&i| moved(i)).collect();
            d.snapshot.shuffle_order = Arc::new(order);
            let mut current_index = cur_key
                .as_deref()
                .and_then(|k| d.snapshot.queue.iter().position(|t| t.queue_key() == k))
                .map(|i| i as i32)
                .unwrap_or_else(|| {
                    d.snapshot
                        .current_index
                        .clamp(0, d.snapshot.queue.len().saturating_sub(1) as i32)
                });
            if d.snapshot.queue.is_empty() {
                current_index = -1;
            }
            d.snapshot.current_index = current_index;
            d.snapshot.current = if current_index >= 0 {
                d.snapshot.queue.get(current_index as usize).cloned()
            } else {
                None
            };
        }
        self.emit_snapshot(self.snapshot());
        self.schedule_persist();
    }

    /// Moves a song within Up next while shuffle is on; both are offsets after the current song.
    pub async fn move_in_shuffle_order(&self, from: usize, to: usize) {
        {
            let mut d = self.data.lock().expect("playback lock poisoned");
            let cur = d.snapshot.current_index;
            let order = Arc::make_mut(&mut d.snapshot.shuffle_order);
            let Some(base) = order.iter().position(|&i| i as i32 == cur).map(|pos| pos + 1) else {
                return;
            };
            if base + from >= order.len() || base + to >= order.len() {
                return;
            }
            let item = order.remove(base + from);
            order.insert(base + to, item);
        }
        self.emit_snapshot(self.snapshot());
    }

    // ---- Transport --------------------------------------------------------

    pub async fn toggle(self: &Arc<Self>) {
        let debounced = {
            let mut d = self.data.lock().expect("playback lock poisoned");
            let now = Instant::now();
            if d.last_toggle_time
                .is_some_and(|t| now.duration_since(t) < Duration::from_millis(150))
            {
                true
            } else {
                d.last_toggle_time = Some(now);
                false
            }
        };
        if debounced {
            return;
        }
        if !self.ensure_player().await {
            return;
        }
        let snap = self.snapshot();
        if snap.error.is_some() {
            self.retry().await;
            return;
        }
        if snap.current.is_some() && snap.stream.is_none() && snap.current_index >= 0 {
            let resume_at = snap.position();
            self.resolve_and_open(snap.current_index as usize, false, false, 0)
                .await;
            if !resume_at.is_zero() {
                self.seek(resume_at).await;
            }
            return;
        }
        if snap.is_playing
            && self
                .data
                .lock()
                .is_ok_and(|d| d.crossfading || d.standby_armed)
        {
            self.cancel_crossfade();
        }
        let paused = self
            .data
            .lock()
            .expect("playback lock poisoned")
            .user_paused;
        if snap.is_playing && !paused {
            self.pause().await;
        } else {
            self.play_resume().await;
        }
    }

    pub async fn play_resume(self: &Arc<Self>) {
        if let Ok(mut d) = self.data.lock() {
            d.user_paused = false;
        }
        if !self.ensure_player().await {
            return;
        }
        let snap = self.snapshot();
        if snap.current.is_some() && snap.stream.is_none() && snap.current_index >= 0 {
            let resume_at = snap.position();
            self.resolve_and_open(snap.current_index as usize, false, false, 0)
                .await;
            if !resume_at.is_zero() {
                self.seek(resume_at).await;
            }
            return;
        }
        self.fade_playback(true).await;
    }

    pub(crate) async fn resume_from_companion(self: &Arc<Self>) {
        let snapshot = {
            let mut d = self.data.lock().expect("playback lock poisoned");
            d.user_paused = false;
            if Self::current_track_is_loading(&d) {
                // The pending load reads the latest pause intent when it opens.
                return;
            }
            d.snapshot.clone()
        };
        if snapshot.stream.is_none() && snapshot.current_index >= 0 {
            tokio::spawn(self.resolve_and_open_at(
                snapshot.current_index as usize,
                false,
                false,
                0,
                Some(snapshot.position()),
            ));
        } else {
            self.fade_playback(true).await;
        }
    }

    pub async fn pause(&self) {
        if let Ok(mut d) = self.data.lock() {
            d.user_paused = true;
        }
        self.cancel_crossfade();
        self.fade_playback(false).await;
        self.schedule_persist();
    }

    async fn fade_playback(&self, playing: bool) -> bool {
        let (player, generation, from) = {
            let mut d = self.data.lock().expect("playback lock poisoned");
            let Some(player) = d.player.clone() else {
                return true;
            };
            d.playback_fade_generation = d.playback_fade_generation.wrapping_add(1);
            d.fade_in_pending = false;
            d.user_paused = !playing;
            if playing && !player.state().playing {
                d.playback_gain = 0.0;
                let _ = player.set_volume(0.0);
                let _ = player.play();
            }
            (player, d.playback_fade_generation, d.playback_gain)
        };
        let target = if playing { 1.0 } else { 0.0 };
        let started = Instant::now();
        loop {
            {
                let mut d = self.data.lock().expect("playback lock poisoned");
                if d.playback_fade_generation != generation
                    || d.player.as_ref().is_none_or(|p| p.id() != player.id())
                {
                    return false;
                }
                let progress = (started.elapsed().as_secs_f64()
                    / PLAYBACK_FADE_DURATION.as_secs_f64())
                    .min(1.0);
                d.playback_gain = from + (target - from) * progress;
                let _ = player.set_volume(Self::full_deck_volume_from(&d) * d.playback_gain);
                if progress >= 1.0 || (!playing && !player.state().playing) {
                    if !playing {
                        let _ = player.pause();
                    }
                    return true;
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    pub async fn seek(&self, position: Duration) {
        self.cancel_crossfade();
        let p = self.data.lock().ok().and_then(|d| d.player.clone());
        if let Some(player) = p {
            let _ = player.seek(position);
        }
        self.update_snapshot(|s| s.position_ms = position.as_millis() as u64);
    }

    pub async fn unlock_software_volume(&self) {
        if let Ok(mut d) = self.data.lock() {
            d.lock_software_volume = false;
            d.hardware_volume = false;
        }
    }

    pub async fn set_volume(&self, volume: f64, software: bool) {
        let v = volume.clamp(0.0, 1.0);
        {
            let mut d = self.data.lock().expect("playback lock poisoned");
            d.snapshot.volume = v;
            d.hardware_volume = !software;
            let set_100 = !software || d.lock_software_volume;
            let full = Self::full_deck_volume_from(&d);
            if !set_100 && d.crossfading {
                d.crossfade_target_volume = full / 100.0;
                drop(d);
                self.emit_snapshot(self.snapshot());
                self.schedule_persist();
                return;
            }
            if let Some(p) = &d.player {
                let _ = p.set_volume(full * d.playback_gain);
            }
        }
        self.emit_snapshot(self.snapshot());
        self.schedule_persist();
    }

    async fn recover_audio_device(&self) {
        let prev_dev = {
            let mut d = self.data.lock().expect("playback lock poisoned");
            let prev = d.current_audio_device.clone();
            d.current_audio_device = "auto".to_string();
            d.exclusive_applied = false;
            d.lock_software_volume = false;
            d.hardware_volume = false;
            d.forced_ao_format = None;
            prev
        };
        self.crumb(&format!("recoverAudioDevice -> auto (was={prev_dev})"));
        let _guard = self.mpv_lock.lock().await;
        let (p, full_vol) = {
            let d = self.data.lock().expect("playback lock poisoned");
            (d.player.clone(), Self::full_deck_volume_from(&d))
        };
        if let Some(player) = p {
            #[cfg(target_os = "macos")]
            {
                let _ = player.set_property("ao", "coreaudio");
                let _ = player.set_property("coreaudio-change-physical-format", "no");
            }
            #[cfg(target_os = "linux")]
            {
                let _ = player.set_property("ao", "pipewire,pulse,alsa");
            }
            let _ = player.set_property("audio-exclusive", "no");
            // libmpv rejects "no" ("unknown format name"), which left the exclusive format forced on the
            // next device; float is what every shared output mixes in.
            let _ = player.set_property("audio-format", "float");
            let _ = player.set_audio_device("auto");
            let _ = player.set_volume(full_vol);
        }
    }

    pub async fn configure_wasapi(
        self: &Arc<Self>,
        exclusive: bool,
        mpv_device: &str,
        lock_software_volume: bool,
        output_format: Option<PcmFormat>,
    ) {
        if !self.ensure_player().await {
            return;
        }
        if exclusive {
            self.cancel_crossfade();
            let sb = self
                .data
                .lock()
                .ok()
                .and_then(|mut d| d.standby_player.take());
            if let Some(sb_deck) = sb {
                let _ = sb_deck.stop();
                sb_deck.dispose();
            }
        }
        let forced = if exclusive {
            output_format.map(|f| mpv_sample_format(f.bit_depth).to_string())
        } else {
            None
        };
        let player_opt = {
            let mut d = self.data.lock().expect("playback lock poisoned");
            d.lock_software_volume = lock_software_volume;
            if !lock_software_volume {
                d.hardware_volume = false;
            }
            d.current_audio_device = mpv_device.to_string();
            d.exclusive_applied = false;
            d.wasapi_error = None;
            d.forced_ao_format = forced.clone();
            d.player.clone()
        };
        let Some(player) = player_opt else {
            if let Ok(mut d) = self.data.lock() {
                d.exclusive_applied = false;
                d.wasapi_error = Some("Player unavailable".to_string());
            }
            return;
        };
        self.crumb(&format!(
            "configureOutput exclusive={exclusive} device={mpv_device}"
        ));

        let full_vol = {
            let _guard = self.mpv_lock.lock().await;
            let mut err: Option<String> = None;

            if exclusive {
                self.write_af(&player, "");
                let _ = player.set_property("audio-samplerate", "0");
                let _ = player.set_property("replaygain", "no");
                let _ = player.set_property("replaygain-fallback", "0");
                let _ = player.set_property("audio-normalize-downmix", "no");
            }
            let _ = player.set_property("gapless-audio", if exclusive { "weak" } else { "yes" });

            if let Some(ref fmt) = forced {
                if let Err(e) = player.set_property("audio-format", fmt) {
                    if exclusive && err.is_none() {
                        err = Some(format!("audio-format failed: {e}"));
                    }
                }
            } else {
                let _ = player.set_property("audio-format", "float");
            }

            #[cfg(windows)]
            {
                let _ = player.set_property("ao", "wasapi");
                if let Err(e) =
                    player.set_property("audio-exclusive", if exclusive { "yes" } else { "no" })
                {
                    if exclusive && err.is_none() {
                        err = Some(format!("WASAPI Exclusive denied: {e}"));
                    }
                }
                if let Err(e) = player.set_audio_device(mpv_device) {
                    if exclusive && err.is_none() {
                        err = Some(format!("Audio device error: {e}"));
                    }
                }
            }

            #[cfg(target_os = "macos")]
            {
                let shared_dev = super::platform_devices::coreaudio_shared_device_id(mpv_device);
                if exclusive {
                    let excl_dev =
                        super::platform_devices::coreaudio_exclusive_device_id(mpv_device);
                    let _ = player.set_property("coreaudio-change-physical-format", "yes");
                    let _ = player.set_property("audio-exclusive", "yes");

                    // Prefer true CoreAudio Hog Mode (`coreaudio_exclusive`) and fall
                    // back to physical-format HAL switching on `coreaudio` if rejected
                    // (e.g., virtual/wireless endpoints).
                    let hog_ok = player.set_property("ao", "coreaudio_exclusive").is_ok()
                        && player.set_audio_device(&excl_dev).is_ok();
                    if !hog_ok {
                        let ao_res = player.set_property("ao", "coreaudio");
                        let dev_res = player.set_audio_device(&shared_dev);
                        if let Err(e) = ao_res {
                            if err.is_none() {
                                err = Some(format!("CoreAudio exclusive unavailable: {e}"));
                            }
                        } else if let Err(e) = dev_res {
                            if err.is_none() {
                                err = Some(format!("CoreAudio device error: {e}"));
                            }
                        }
                    }
                } else {
                    let _ = player.set_property("ao", "coreaudio");
                    let _ = player.set_property("coreaudio-change-physical-format", "no");
                    let _ = player.set_property("audio-exclusive", "no");
                    let _ = player.set_audio_device(&shared_dev);
                }
            }

            #[cfg(target_os = "linux")]
            {
                let is_alsa = mpv_device.starts_with("alsa/");
                let is_pipewire = mpv_device.starts_with("pipewire/");
                let ao_driver = if is_alsa {
                    "alsa"
                } else if is_pipewire {
                    "pipewire"
                } else {
                    "pipewire,pulse,alsa"
                };

                if let Err(e) = player.set_property("ao", ao_driver) {
                    if exclusive && err.is_none() {
                        err = Some(format!("Linux audio driver {ao_driver} failed: {e}"));
                    }
                }
                if exclusive {
                    if let Err(e) = player.set_property("audio-exclusive", "yes") {
                        // PipeWire streams do not always expose mpv `audio-exclusive`,
                        // whereas direct ALSA hardware (`alsa/hw:...`) should fail fast
                        // if exclusive lock cannot be acquired.
                        if is_alsa && err.is_none() {
                            err = Some(format!("ALSA Exclusive denied: {e}"));
                        }
                    }
                    if let Err(e) = player.set_audio_device(mpv_device) {
                        if err.is_none() {
                            err = Some(format!("Audio device open failed: {e}"));
                        }
                    }
                } else {
                    let _ = player.set_property("audio-exclusive", "no");
                    let _ = player.set_audio_device(mpv_device);
                }
            }

            #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
            {
                let _ = player.set_property("ao", "auto");
                let _ = player.set_property("audio-exclusive", if exclusive { "yes" } else { "no" });
                let _ = player.set_audio_device(mpv_device);
            }

            let full = self
                .data
                .lock()
                .map(|d| Self::full_deck_volume_from(&d))
                .unwrap_or(100.0);
            let _ = player.set_volume(if lock_software_volume { 100.0 } else { full });
            if let Ok(mut d) = self.data.lock() {
                d.wasapi_error = err.clone();
                d.exclusive_applied = exclusive && err.is_none();
            }
            full
        };
        let _ = full_vol;

        if exclusive {
            if let Some(fmt) = output_format {
                self.update_snapshot(|s| {
                    s.output_format = Some(fmt);
                    s.output_is_float = false;
                });
            }
        }
        let applied = self
            .data
            .lock()
            .map(|d| d.exclusive_applied)
            .unwrap_or(false);
        if !applied {
            let album = self
                .snapshot()
                .current
                .map(|c| c.album)
                .unwrap_or_default();
            self.apply_loudness(&album);
            self.apply_rate_and_pitch();
        }
        self.refresh_ao_format();
    }

    pub async fn set_audio_filter(self: &Arc<Self>, af: String) {
        let this = Arc::clone(self);
        let handle = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            this.rebuild_processing_filter();
            if !this.data.lock().is_ok_and(|d| d.exclusive_applied) {
                this.apply_rate_and_pitch();
            }
            this.notify_processing();
        });
        if let Ok(mut d) = self.data.lock() {
            d.eq_filter = af;
            if let Some(prev) = d.eq_debounce_task.replace(handle) {
                prev.abort();
            }
        }
    }

    fn rebuild_processing_filter(&self) {
        let timed_mix = self.timed_mix_enabled();
        let mut d = self.data.lock().expect("playback lock poisoned");
        let chain = if d.processing_disabled {
            String::new()
        } else {
            d.eq_filter.clone()
        };
        d.current_audio_filter = Self::with_dj(&chain, timed_mix && !d.dj_eq_broken);
    }

    /// `chain` with the AutoMix DJ EQ stage merged in when `dj` is set.
    fn with_dj(chain: &str, dj: bool) -> String {
        if !dj {
            return chain.to_string();
        }
        let merged = merge_af_chains(chain, &format!("lavfi=[{DJ_EQ_BANDS}]"));
        merged.replacen("format=floatp,lavfi=[", "format=floatp,@lwdj:lavfi=[", 1)
    }

    fn clarity_on(&self) -> bool {
        self.prefs.raw_prefs().studio_clarity_enabled()
    }

    /// Studio Master Clarity chain for the stream on `deck_id` while it's on
    /// and the EQ is idle. The profile is the track's full analysis, else
    /// the real-time estimate, else flat; all three build the same filter
    /// graph, so moving between them is a live update, not a rebuild.
    fn clarity_chain(&self, d: &PlaybackData, deck_id: u64) -> Option<String> {
        if d.processing_disabled || !d.eq_filter.is_empty() || !self.clarity_on() {
            return None;
        }
        let profile = self
            .deck_stream(d, deck_id)
            .and_then(|s| {
                let analysed = self
                    .analyzer
                    .get()
                    .and_then(|a| a.cached_clarity(&Self::loudness_key(s)));
                analysed.or_else(|| {
                    d.live_clarity
                        .as_ref()
                        .filter(|(url, _)| *url == s.url)
                        .map(|(_, p)| p.clone())
                })
            })
            .unwrap_or_else(ClarityProfile::flat);
        Some(format!("format=floatp,lavfi=[{}]", clarity_lavfi(&profile)))
    }

    fn deck_stream<'a>(&self, d: &'a PlaybackData, deck_id: u64) -> Option<&'a ResolvedStream> {
        if d.player.as_ref().is_some_and(|p| p.id() == deck_id) {
            d.snapshot.stream.as_ref()
        } else if d.standby_player.as_ref().is_some_and(|p| p.id() == deck_id) {
            d.standby_stream.as_ref()
        } else {
            None
        }
    }

    /// mpv device for the player when it's created (the saved output
    /// choice). Ignored once a player exists; it then follows
    /// `configure_wasapi`.
    pub fn set_initial_audio_device(&self, mpv_device: &str) {
        if let Ok(mut d) = self.data.lock() {
            if d.player.is_none() {
                d.current_audio_device = mpv_device.to_string();
            }
        }
    }

    pub fn set_live_clarity_hook(&self, hook: LiveClarityHook) {
        let _ = self.live_clarity_hook.set(hook);
    }

    /// Real-time clarity estimate from the spectrum tap for the stream at
    /// `url`. Ignored once that stream's full analysis is in.
    pub fn on_live_clarity(&self, url: &str, profile: ClarityProfile) {
        let player = {
            let mut d = self.data.lock().expect("playback lock poisoned");
            let Some(stream) = d.snapshot.stream.as_ref().filter(|s| s.url == url) else {
                return;
            };
            let key = Self::loudness_key(stream);
            if d.exclusive_applied
                || self
                    .analyzer
                    .get()
                    .is_some_and(|a| a.cached_clarity(&key).is_some())
            {
                return;
            }
            d.live_clarity = Some((url.to_string(), profile));
            d.player.clone()
        };
        if let Some(p) = player {
            self.apply_rate_and_pitch_to(&p);
        }
    }

    /// Live analysis is needed while clarity would play on the current
    /// stream and its full analysis isn't in yet.
    fn sync_live_clarity(&self) {
        let Some(hook) = self.live_clarity_hook.get() else {
            return;
        };
        let wanted = self.clarity_on()
            && self.data.lock().is_ok_and(|d| {
                !d.exclusive_applied
                    && !d.processing_disabled
                    && d.eq_filter.is_empty()
                    && d.snapshot.stream.as_ref().is_some_and(|s| {
                        !self
                            .analyzer
                            .get()
                            .is_some_and(|a| a.cached_clarity(&Self::loudness_key(s)).is_some())
                    })
            });
        hook(wanted);
    }

    /// The `af` for one deck: its clarity chain when that applies,
    /// otherwise the shared EQ / DJ chain; pitch handling on top.
    fn deck_af(&self, d: &PlaybackData, deck_id: u64) -> String {
        match self.clarity_chain(d, deck_id) {
            Some(chain) => {
                let chain = if self.timed_mix_enabled() && !d.dj_eq_broken {
                    Self::with_dj(&chain, true)
                } else {
                    chain.replacen("format=floatp,lavfi=[", "format=floatp,@lwcl:lavfi=[", 1)
                };
                Self::with_tempo(d, self.with_reverb(d, self.with_vocals(d, chain)))
            }
            None => self.playback_af_from(d),
        }
    }

    fn playback_af_from(&self, d: &PlaybackData) -> String {
        Self::with_tempo(
            d,
            self.with_reverb(d, self.with_vocals(d, d.current_audio_filter.clone())),
        )
    }

    /// `base` after the vocal control, which has to see the untouched stereo mix.
    fn with_vocals(&self, d: &PlaybackData, base: String) -> String {
        let vocals = vocal_af(self.prefs.raw_prefs().vocals());
        if d.processing_disabled || vocals.is_empty() {
            return base;
        }
        if base.is_empty() {
            vocals
        } else {
            format!("{vocals},{base}")
        }
    }

    fn with_reverb(&self, d: &PlaybackData, base: String) -> String {
        let reverb = reverb_af(self.prefs.raw_prefs().reverb());
        if d.processing_disabled || reverb.is_empty() {
            return base;
        }
        if base.is_empty() {
            reverb
        } else {
            format!("{base},{reverb}")
        }
    }

    fn with_tempo(d: &PlaybackData, base: String) -> String {
        let pitch = d.snapshot.pitch.clamp(0.5, 1.5);
        if (pitch - 1.0).abs() <= 0.005 {
            return base;
        }
        let rate = if d.snapshot.speed <= 0.0 {
            1.0
        } else {
            d.snapshot.speed
        };
        let scale = rate / pitch;
        let tempo = format!("scaletempo:scale={scale:.8}");
        if base.is_empty() {
            tempo
        } else {
            format!("{tempo},{base}")
        }
    }

    fn apply_rate_and_pitch(&self) {
        let (primary, standby) = {
            let d = self.data.lock().expect("playback lock poisoned");
            (
                d.player.clone(),
                if d.standby_armed {
                    d.standby_player.clone()
                } else {
                    None
                },
            )
        };
        if let Some(p) = primary {
            self.apply_rate_and_pitch_to(&p);
        }
        if let Some(sb) = standby {
            self.apply_rate_and_pitch_to(&sb);
        }
    }

    fn apply_rate_and_pitch_to(&self, player: &Arc<dyn MpvDeck>) {
        self.sync_live_clarity();
        let (rate, pitch, exclusive, af) = {
            let d = self.data.lock().expect("playback lock poisoned");
            let r = if d.snapshot.speed <= 0.0 {
                1.0
            } else {
                d.snapshot.speed
            };
            let p = d.snapshot.pitch.clamp(0.5, 1.5);
            let af = if d.exclusive_applied {
                String::new()
            } else {
                self.deck_af(&d, player.id())
            };
            (r, p, d.exclusive_applied, af)
        };
        let _ = exclusive;
        if (pitch - 1.0).abs() <= 0.005 {
            let _ = player.set_property("audio-pitch-correction", "yes");
            let _ = player.set_rate(rate);
            self.write_af(player, &af);
            return;
        }
        let _ = player.set_property("audio-pitch-correction", "no");
        let _ = player.set_property("speed", &format!("{pitch:.4}"));
        self.write_af(player, &af);
    }

    fn apply_loudness(&self, album: &str) {
        let (primary, standby, sb_album) = {
            let d = self.data.lock().expect("playback lock poisoned");
            (
                d.player.clone(),
                d.standby_player.clone(),
                d.standby_track
                    .as_ref()
                    .map(|t| t.album.clone())
                    .unwrap_or_else(|| album.to_string()),
            )
        };
        self.apply_loudness_to(primary.as_ref(), album);
        if standby.is_some() {
            self.apply_loudness_to(standby.as_ref(), &sb_album);
        }
    }

    fn apply_loudness_to(&self, player: Option<&Arc<dyn MpvDeck>>, album: &str) {
        let Some(player) = player else {
            return;
        };
        let mode = LoudnessMath::normalize_mode(Some(&self.prefs.loudness_mode()));
        let exclusive = self
            .data
            .lock()
            .is_ok_and(|d| d.exclusive_applied);
        if exclusive || mode == "off" {
            let _ = player.set_property("replaygain", "no");
            let _ = player.set_property("replaygain-fallback", "0");
            return;
        }
        let stream_key = self.data.lock().ok().and_then(|d| {
            let id = player.id();
            if d.player.as_ref().is_some_and(|p| p.id() == id) {
                d.snapshot.stream.as_ref().map(Self::loudness_key)
            } else if d.standby_player.as_ref().is_some_and(|p| p.id() == id) {
                d.standby_stream.as_ref().map(Self::loudness_key)
            } else {
                None
            }
        });
        let fallback = self.loudness_fallback_db(album, stream_key.as_deref());
        let _ = player.set_property("replaygain", mode);
        let _ = player.set_property(
            "replaygain-preamp",
            &format!("{:.1}", LoudnessMath::PREAMP_DB),
        );
        let _ = player.set_property("replaygain-clip", "yes");
        let _ = player.set_property("replaygain-fallback", &format!("{fallback:.2}"));
    }

    /// `start`..`end` seconds of `track` as 48 kHz stereo s16, for lyric clips. Reads the stream
    /// that is playing when it's the same song, so the clip matches the lyrics' timing.
    pub async fn clip_pcm(
        self: &Arc<Self>,
        track: &PlayableTrack,
        start: f64,
        end: f64,
    ) -> Option<Vec<i16>> {
        let playing = self.data.lock().ok().and_then(|d| {
            d.snapshot
                .current
                .as_ref()
                .filter(|c| c.queue_key() == track.queue_key())
                .and(d.snapshot.stream.clone())
        });
        let stream = match playing.or_else(|| self.local_stream(track)) {
            Some(stream) => stream,
            None => self.resolve_remote(track, false, false).await?,
        };
        self.analyzer()
            .decode_clip(&stream.url, &stream.request_headers, start, end)
            .await
    }

    /// Loudness key for a stream: the same source shares one measurement.
    fn loudness_key(s: &ResolvedStream) -> String {
        AutomixAnalyzer::source_id(if s.cache_key.is_empty() { &s.url } else { &s.cache_key })
    }

    /// Measures `stream` in the background (unless already known) and
    /// re-applies the gain to the decks once the result is in.
    fn request_loudness(self: &Arc<Self>, stream: &ResolvedStream, duration: Option<Duration>) {
        let loudness_on = LoudnessMath::normalize_mode(Some(&self.prefs.loudness_mode())) != "off";
        if !(loudness_on || self.clarity_on())
            || self.data.lock().is_ok_and(|d| d.exclusive_applied)
        {
            return;
        }
        let analyzer = Arc::clone(self.analyzer());
        let key = Self::loudness_key(stream);
        if analyzer.cached_loudness(&key).is_some() && analyzer.cached_clarity(&key).is_some() {
            return;
        }
        let (url, headers) = (stream.url.clone(), stream.request_headers.clone());
        let this = Arc::clone(self);
        tokio::spawn(async move {
            if analyzer.analyze_track(&key, &url, &headers, duration).await {
                let album = this.snapshot().current.map(|c| c.album).unwrap_or_default();
                this.apply_loudness(&album);
                // Picks up the track's clarity chain on whichever deck has it.
                if !this.data.lock().is_ok_and(|d| d.exclusive_applied) {
                    this.apply_rate_and_pitch();
                }
            }
        });
    }

    /// Gain for streams without ReplayGain tags (mpv's
    /// `replaygain-fallback`). Uses the measured loudness when it's in,
    /// otherwise a shared album tag gain or the fixed fallback.
    fn loudness_fallback_db(&self, album: &str, stream_key: Option<&str>) -> f64 {
        let measured = stream_key
            .and_then(|k| self.analyzer.get().and_then(|a| a.cached_loudness(k)));
        if let Some(m) = measured {
            let own = LoudnessMath::measured_gain_db(m.lufs, m.peak);
            let album_key = album.trim().to_lowercase();
            if self.prefs.loudness_mode() != "album" || album_key.is_empty() {
                return own;
            }
            let album_gain = self.data.lock().ok().map(|mut d| {
                *d.album_measured_gain_db
                    .entry(album_key)
                    .or_insert_with(|| LoudnessMath::target_gain_db(m.lufs))
            });
            // One gain for the whole album, but never past this track's peak.
            return album_gain.map_or(own, |g| g.min(LoudnessMath::peak_ceiling_db(m.peak)));
        }
        if self.prefs.loudness_mode() != "album" {
            return LoudnessMath::FALLBACK_DB;
        }
        let key = album.trim().to_lowercase();
        if key.is_empty() {
            return LoudnessMath::FALLBACK_DB;
        }
        let shared = self
            .data
            .lock()
            .ok()
            .and_then(|d| d.album_replay_gain_db.get(&key).copied());
        let Some(val) = shared else {
            return LoudnessMath::FALLBACK_DB;
        };
        if !val.is_finite() {
            return LoudnessMath::FALLBACK_DB;
        }
        (val + LoudnessMath::PREAMP_DB).clamp(-LoudnessMath::CLAMP_DB, LoudnessMath::CLAMP_DB)
    }

    fn remember_album_gain(&self, album: &str, gain_db: Option<f64>) {
        if self.prefs.loudness_mode() != "album" {
            return;
        }
        let key = album.trim().to_lowercase();
        let Some(gain) = gain_db else {
            return;
        };
        if key.is_empty() || !gain.is_finite() {
            return;
        }
        if let Ok(mut d) = self.data.lock() {
            match d.album_replay_gain_db.get(&key).copied() {
                None => {
                    d.album_replay_gain_db.insert(key, gain);
                }
                Some(prev) => {
                    if !prev.is_finite() {
                        return;
                    }
                    if !LoudnessMath::same_album_gain(Some(prev), Some(gain)) {
                        d.album_replay_gain_db.insert(key, f64::NAN);
                    }
                }
            }
        }
    }

    fn capture_album_gain(&self, track: &PlayableTrack) {
        if self.prefs.loudness_mode() == "off" {
            return;
        }
        let player = self.data.lock().ok().and_then(|d| d.player.clone());
        let Some(p) = player else {
            return;
        };
        let gain = Self::read_album_gain_property(p.as_ref());
        self.remember_album_gain(&track.album, gain);
    }

    fn read_album_gain_property(p: &dyn MpvDeck) -> Option<f64> {
        for key in ["metadata/REPLAYGAIN_ALBUM_GAIN", "metadata/replaygain_album_gain"] {
            if let Some(raw) = p.get_property(key) {
                if let Some(parsed) = LoudnessMath::parse_db(Some(&raw)) {
                    return Some(parsed);
                }
            }
        }
        if let Some(raw) = p.get_property("metadata") {
            if let Some(cap) = album_gain_prop_regex().captures(&raw) {
                if let Some(m) = cap.get(1) {
                    return LoudnessMath::parse_db(Some(m.as_str()));
                }
            }
        }
        None
    }

    fn refresh_ao_format(&self) {
        let (player, forced) = {
            let d = self.data.lock().expect("playback lock poisoned");
            (d.player.clone(), d.forced_ao_format.clone())
        };
        let Some(p) = player else {
            return;
        };
        let Some(raw) = p.get_property("audio-out-params") else {
            return;
        };
        if raw.is_empty() {
            return;
        }
        let fmt_cap = out_format_regex()
            .captures(&raw)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str());
        if mpv_format_is_float(fmt_cap) {
            let rate = out_rate_regex()
                .captures(&raw)
                .and_then(|c| c.get(1))
                .and_then(|m| m.as_str().parse::<i32>().ok())
                .unwrap_or(0);
            self.update_snapshot(|s| {
                s.output_is_float = true;
                if rate > 0 {
                    s.output_format = Some(PcmFormat::new(rate, 32, 2));
                }
            });
            wasapi_log("AO is float — not bit-perfect");
            return;
        }
        if let Some(parsed) = pcm_from_mpv_out_params(&raw, forced.as_deref(), 2) {
            self.update_snapshot(|s| {
                s.output_format = Some(parsed);
                s.output_is_float = false;
            });
        }
    }

    pub async fn next(self: &Arc<Self>) {
        self.next_with_load(TrackLoad::Wait).await;
    }

    pub(crate) async fn next_with_load(self: &Arc<Self>, load: TrackLoad) {
        self.cancel_crossfade();
        let next_idx = {
            let mut d = self.data.lock().expect("playback lock poisoned");
            let Some(ni) = Self::next_index_from(&d, false) else {
                return;
            };
            d.snapshot.current_index = ni as i32;
            d.snapshot.current = Some(d.snapshot.queue[ni].clone());
            d.snapshot.is_buffering = true;
            d.snapshot.error = None;
            d.snapshot.position_ms = 0;
            d.snapshot.duration_ms = 0;
            ni
        };
        self.emit_snapshot(self.snapshot());
        self.load_queue_selection(next_idx, load).await;
    }

    pub async fn previous(self: &Arc<Self>) {
        self.previous_with_load(TrackLoad::Wait).await;
    }

    pub(crate) async fn previous_with_load(self: &Arc<Self>, load: TrackLoad) {
        self.cancel_crossfade();
        if self.snapshot().position() > Duration::from_secs(5) {
            self.seek(Duration::ZERO).await;
            return;
        }
        let prev_idx = {
            let mut d = self.data.lock().expect("playback lock poisoned");
            if let Some(pi) = Self::prev_index_from(&d) {
                let qkey = d.snapshot.queue[pi].queue_key();
                d.unavailable.remove(&qkey);
                d.snapshot.current_index = pi as i32;
                d.snapshot.current = Some(d.snapshot.queue[pi].clone());
                d.snapshot.is_buffering = true;
                d.snapshot.error = None;
                d.snapshot.position_ms = 0;
                d.snapshot.duration_ms = 0;
                Some(pi)
            } else {
                None
            }
        };
        let Some(prev_idx) = prev_idx else {
            self.seek(Duration::ZERO).await;
            return;
        };
        self.emit_snapshot(self.snapshot());
        self.load_queue_selection(prev_idx, load).await;
    }

    pub async fn seek_to_queue_item(self: &Arc<Self>, index: usize) {
        self.seek_to_queue_version(index, None, TrackLoad::Wait).await;
    }

    pub(crate) async fn seek_to_queue_version(
        self: &Arc<Self>,
        index: usize,
        queue_version: Option<u64>,
        load: TrackLoad,
    ) -> bool {
        if queue_version.is_some_and(|version| version != self.snapshot().queue_version) {
            return false;
        }
        self.cancel_crossfade();
        {
            let mut d = self.data.lock().expect("playback lock poisoned");
            if index >= d.snapshot.queue.len()
                || queue_version.is_some_and(|version| version != d.snapshot.queue_version)
            {
                return false;
            }
            let qkey = d.snapshot.queue[index].queue_key();
            d.unavailable.remove(&qkey);
            d.snapshot.current_index = index as i32;
            d.snapshot.current = Some(d.snapshot.queue[index].clone());
            d.snapshot.is_buffering = true;
            d.snapshot.error = None;
            d.snapshot.position_ms = 0;
            d.snapshot.duration_ms = 0;
        }
        self.emit_snapshot(self.snapshot());
        self.load_queue_selection(index, load).await;
        true
    }

    /// Replaces the queue with the one edited on the paired phone and returns its version.
    /// `play` loads that entry; otherwise the current song carries on if it is still queued.
    /// `None` means the edit was based on another version of the queue.
    pub(crate) async fn replace_queue(
        self: &Arc<Self>,
        queue_version: u64,
        entries: Vec<QueueEntry>,
        play: Option<(usize, Duration)>,
        endless_radio: bool,
    ) -> Option<u64> {
        if entries.is_empty() {
            if self.snapshot().queue_version != queue_version {
                return None;
            }
            self.stop_and_clear().await;
            return Some(self.snapshot().queue_version);
        }
        if play.is_some() {
            self.cancel_crossfade();
        }
        let (load, version) = {
            let mut d = self.data.lock().expect("playback lock poisoned");
            let all_new = entries.iter().all(|e| matches!(e, QueueEntry::New(_)));
            // A whole new queue replaces whatever is there, so only edits can conflict.
            if !(all_new && play.is_some()) && d.snapshot.queue_version != queue_version {
                return None;
            }
            let current = usize::try_from(d.snapshot.current_index).ok();
            let kept_current = entries
                .iter()
                .position(|e| matches!(e, QueueEntry::Keep(i) if Some(*i) == current));
            let queue = entries
                .into_iter()
                .map(|entry| match entry {
                    QueueEntry::Keep(i) => d.snapshot.queue.get(i).cloned(),
                    QueueEntry::New(track) => Some(track),
                })
                .collect::<Option<Vec<_>>>()?;
            let load = match (play, kept_current, current) {
                (Some((index, _)), _, _) if index >= queue.len() => return None,
                (Some(play), _, _) => Some(play),
                (None, None, Some(removed)) => Some((removed.min(queue.len() - 1), Duration::ZERO)),
                (None, _, _) => None,
            };
            if all_new && play.is_some() {
                d.endless_radio = endless_radio;
                d.radio_seeds.clear();
                d.unavailable.clear();
                d.lossless_bypass.clear();
                d.prefetch_seed_key.clear();
                d.snapshot.source_label = "LastWave".to_string();
            }
            let len = queue.len();
            d.snapshot.set_queue(queue);
            if let Some((index, _)) = load {
                let track = d.snapshot.queue[index].clone();
                d.unavailable.remove(&track.queue_key());
                d.snapshot.current_index = index as i32;
                d.snapshot.current = Some(track);
                d.snapshot.is_buffering = true;
                d.snapshot.error = None;
                d.snapshot.position_ms = 0;
                d.snapshot.duration_ms = 0;
            } else if let Some(index) = kept_current {
                d.snapshot.current_index = index as i32;
            }
            let current_index = d.snapshot.current_index;
            Self::rebuild_shuffle_order_in(&mut d, len, current_index);
            (load, d.snapshot.queue_version)
        };
        self.emit_snapshot(self.snapshot());
        self.schedule_persist();
        if let Some((index, position)) = load {
            tokio::spawn(self.resolve_and_open_at(index, false, false, 0, Some(position)));
        } else {
            self.prefetch_neighbors(false);
        }
        Some(version)
    }

    async fn load_queue_selection(self: &Arc<Self>, index: usize, load: TrackLoad) {
        let resolution = self.resolve_and_open(index, false, false, 0);
        match load {
            TrackLoad::Wait => resolution.await,
            TrackLoad::Background => {
                tokio::spawn(resolution);
            }
        }
    }

    pub async fn toggle_shuffle(&self) {
        self.cancel_crossfade();
        {
            let mut d = self.data.lock().expect("playback lock poisoned");
            let enabled = !d.snapshot.shuffle_enabled;
            let len = d.snapshot.queue.len();
            let cur = d.snapshot.current_index;
            Self::rebuild_shuffle_order_in(&mut d, len, cur);
            d.snapshot.shuffle_enabled = enabled;
        }
        self.emit_snapshot(self.snapshot());
        self.schedule_persist();
    }

    pub async fn cycle_repeat(&self) {
        self.set_repeat(match self.snapshot().repeat_mode {
            RepeatMode::Off => RepeatMode::All,
            RepeatMode::All => RepeatMode::One,
            RepeatMode::One => RepeatMode::Off,
        })
        .await;
    }

    pub(crate) async fn set_repeat(&self, mode: RepeatMode) {
        self.cancel_crossfade();
        let (clear_player, is_repeat_one) = {
            let mut d = self.data.lock().expect("playback lock poisoned");
            d.snapshot.repeat_mode = mode;
            let one = d.snapshot.repeat_mode == RepeatMode::One;
            let cleared = if one && d.gapless_next.take().is_some() {
                d.player.clone()
            } else {
                None
            };
            (cleared, one)
        };
        if is_repeat_one {
            if let Some(p) = clear_player {
                let _ = p.command(&["playlist-clear"]);
            }
        }
        self.emit_snapshot(self.snapshot());
        self.schedule_persist();
    }

    pub async fn set_speed(&self, speed: f64) {
        let clamped = speed.clamp(0.5, 2.0);
        {
            let mut d = self.data.lock().expect("playback lock poisoned");
            if let Some(t) = d.rate_ramp_task.take() {
                t.abort();
            }
            d.snapshot.speed = clamped;
        }
        self.emit_snapshot(self.snapshot());
        self.apply_rate_and_pitch();
        self.schedule_persist();
        self.notify_processing();
    }

    pub async fn set_pitch(&self, pitch: f64) {
        let clamped = pitch.clamp(0.5, 1.5);
        {
            let mut d = self.data.lock().expect("playback lock poisoned");
            if let Some(t) = d.rate_ramp_task.take() {
                t.abort();
            }
            d.snapshot.pitch = clamped;
        }
        self.emit_snapshot(self.snapshot());
        self.apply_rate_and_pitch();
        self.schedule_persist();
        self.notify_processing();
    }

    pub async fn cycle_speed(&self) {
        const STEPS: [f64; 5] = [0.75, 1.0, 1.25, 1.5, 2.0];
        let speed = self.snapshot().speed;
        let idx = STEPS
            .iter()
            .position(|&s| s >= speed)
            .unwrap_or(STEPS.len() - 1);
        let next = (idx + 1) % STEPS.len();
        self.set_speed(STEPS[next]).await;
    }

    pub fn set_sleep_timer(self: &Arc<Self>, duration: Option<Duration>) {
        let had = {
            let mut d = self.data.lock().expect("playback lock poisoned");
            let had = d.sleep_deadline.is_some();
            if let Some(t) = d.sleep_task.take() {
                t.abort();
            }
            if duration.is_none_or(|dur| dur.is_zero()) {
                d.sleep_deadline = None;
                d.snapshot.sleep_remaining_ms = None;
                d.snapshot.sleep_minutes = None;
                had
            } else {
                let dur = duration.unwrap();
                d.sleep_deadline = Some(Instant::now() + dur);
                let mins = (dur.as_secs() / 60).max(1) as i32;
                d.snapshot.sleep_remaining_ms = Some(dur.as_millis() as u64);
                d.snapshot.sleep_minutes = Some(mins);
                false
            }
        };
        self.emit_snapshot(self.snapshot());
        if duration.is_none_or(|dur| dur.is_zero()) {
            if had {
                let this = Arc::clone(self);
                tokio::spawn(async move {
                    this.pause().await;
                });
            }
            return;
        }

        let this = Arc::clone(self);
        let handle = tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(1));
            loop {
                interval.tick().await;
                let rem = {
                    let mut d = this.data.lock().expect("playback lock poisoned");
                    let rem = d
                        .sleep_deadline
                        .and_then(|dl| dl.checked_duration_since(Instant::now()));
                    if let Some(r) = rem.filter(|r| !r.is_zero()) {
                        d.snapshot.sleep_remaining_ms = Some(r.as_millis() as u64);
                        Some(r)
                    } else {
                        d.sleep_deadline = None;
                        d.sleep_task = None;
                        d.snapshot.sleep_remaining_ms = None;
                        d.snapshot.sleep_minutes = None;
                        None
                    }
                };
                this.emit_snapshot(this.snapshot());
                if rem.is_none() {
                    this.pause().await;
                    break;
                }
            }
        });
        if let Ok(mut d) = self.data.lock() {
            d.sleep_task = Some(handle);
        }
    }

    pub async fn retry(self: &Arc<Self>) {
        let (idx, cur) = {
            let mut d = self.data.lock().expect("playback lock poisoned");
            if d.snapshot.current_index < 0 {
                return;
            }
            let cur = d.snapshot.current.clone();
            if let Some(ref c) = cur {
                let qk = c.queue_key();
                d.unavailable.remove(&qk);
                d.lossless_bypass.remove(&qk);
            }
            d.snapshot.error = None;
            d.snapshot.is_buffering = true;
            (d.snapshot.current_index as usize, cur)
        };
        if let Some(ref c) = cur {
            self.invalidate_play_cache(c);
        }
        self.emit_snapshot(self.snapshot());
        self.resolve_and_open(idx, false, true, 0).await;
    }

    pub async fn stop_and_clear(self: &Arc<Self>) {
        self.cancel_crossfade();
        {
            let mut d = self.data.lock().expect("playback lock poisoned");
            d.resolve_generation += 1;
            d.resolving = false;
            d.resolving_index = -1;
            d.active_queue_key.clear();
        }
        if !self.fade_playback(false).await {
            return;
        }
        self.flush_scrobble(false);
        let (player, standby) = {
            let d = self.data.lock().expect("playback lock poisoned");
            (d.player.clone(), d.standby_player.clone())
        };
        self.crumb("stop requested (stopAndClear)");
        {
            let _guard = self.mpv_lock.lock().await;
            if let Some(ref p) = player {
                if let Ok(mut d) = self.data.lock() {
                    d.playback_fade_generation = d.playback_fade_generation.wrapping_add(1);
                    d.fade_in_pending = false;
                }
                let _ = p.stop();
            }
            if let Some(ref sb) = standby {
                let _ = sb.stop();
            }
        }
        self.sessions.clear();
        self.lossless.clear_stream_cache();
        let reset_player = {
            let mut d = self.data.lock().expect("playback lock poisoned");
            d.last_was_dash = false;
            d.endless_radio = false;
            d.play_cache.clear();
            d.resolve_inflight.clear();
            d.prefetch_inflight.clear();
            d.prefetch_seed_key.clear();
            let mut fresh = PlayerSnapshot::default();
            fresh.volume = d.snapshot.volume;
            // Never reuse a version: the phone remote takes an equal one to mean the same queue.
            fresh.queue_version = d.snapshot.queue_version.wrapping_add(1);
            d.snapshot = fresh;
            d.player.clone()
        };
        self.emit_snapshot(self.snapshot());
        if let Some(p) = reset_player {
            self.apply_rate_and_pitch_to(&p);
        }
    }

    /// Synchronously stops and drops both audio decks during application exit
    /// so audio cuts off immediately without leaving background threads alive.
    pub fn shutdown_sync(&self) {
        self.cancel_crossfade();
        let (player, standby) = {
            let Ok(mut d) = self.data.lock() else {
                return;
            };
            d.resolve_generation += 1;
            d.resolving = false;
            d.snapshot.is_playing = false;
            (d.player.take(), d.standby_player.take())
        };
        if let Some(p) = player {
            let _ = p.pause();
            let _ = p.stop();
            drop(p);
        }
        if let Some(sb) = standby {
            let _ = sb.pause();
            let _ = sb.stop();
            drop(sb);
        }
    }

    // ---- Resolution Fast Path & Prefetch ----------------------------------

    fn resolve_and_open(
        self: &Arc<Self>,
        index: usize,
        force_youtube: bool,
        force_refresh: bool,
        attempt: u32,
    ) -> BoxFuture<'static, ()> {
        self.resolve_and_open_at(index, force_youtube, force_refresh, attempt, None)
    }

    fn resolve_and_open_at(
        self: &Arc<Self>,
        index: usize,
        force_youtube: bool,
        force_refresh: bool,
        attempt: u32,
        resume_at: Option<Duration>,
    ) -> BoxFuture<'static, ()> {
        let (track, wanted_key, generation, cached, unavail) = {
            let mut d = self.data.lock().expect("playback lock poisoned");
            if index >= d.snapshot.queue.len() {
                return Box::pin(async {});
            }
            let track = d.snapshot.queue[index].clone();
            let wanted_key = track.queue_key();
            if d.resolving
                && d.resolving_index == index as i32
                && d.active_queue_key == wanted_key
                && attempt == 0
                && !force_refresh
                && !force_youtube
            {
                return Box::pin(async {});
            }
            if attempt == 0 && !force_refresh && !force_youtube {
                if let Some(position) = resume_at.filter(|position| !position.is_zero()) {
                    d.resume_key = wanted_key.clone();
                    d.resume_at = Some(position);
                } else {
                    d.resume_key.clear();
                    d.resume_at = None;
                }
            }
            d.resolve_generation += 1;
            d.playback_fade_generation = d.playback_fade_generation.wrapping_add(1);
            d.fade_in_pending = false;
            let generation = d.resolve_generation;
            d.resolving = true;
            d.resolving_index = index as i32;
            d.playback_attempt = attempt;
            d.active_queue_key = wanted_key.clone();
            if attempt == 0 {
                d.user_paused = false;
            }
            d.audio_clock_start = Some(Instant::now());
            d.audio_clock_key = wanted_key.clone();
            d.audio_clock_generation = Some(generation);
            d.audio_open_done_at = None;

            let cache_key = self.play_cache_key_with(&d, &track, force_youtube);
            let cached = if !force_refresh {
                d.play_cache.get(&cache_key)
            } else {
                None
            };
            d.snapshot.is_buffering = true;
            d.snapshot.error = None;
            d.snapshot.stream = cached.clone();
            d.snapshot.position_ms = 0;
            d.snapshot.buffered_ms = 0;
            d.snapshot.duration_ms = 0;
            d.snapshot.bitrate_kbps = cached.as_ref().map(|s| s.bitrate_kbps).unwrap_or(0);
            let unavail = d.unavailable.contains(&wanted_key);
            (track, wanted_key, generation, cached, unavail)
        };

        // Reserve the generation before background loading so later controls can supersede it.
        self.emit_snapshot(self.snapshot());
        let service = Arc::clone(self);
        Box::pin(async move {
            let total_sw = Instant::now();
            if service.is_stale(generation, &wanted_key) {
                service.release_resolving(generation);
                return;
            }
            if unavail && attempt == 0 {
                service.skip_unavailable(generation).await;
                service.release_resolving(generation);
                return;
            }
            service.begin_scrobble_window(&track);

            if let Some(local) = service.local_stream(&track) {
                if let Ok(mut d) = service.data.lock() {
                    if d.resolve_generation == generation {
                        d.resolving = false;
                    }
                }
                let local_sw = Instant::now();
                service.open(&track, &local, generation, &wanted_key).await;
                service.log_timing(&format!(
                    "play key={wanted_key} path=local mpv_open_ms={} total_ms={}",
                    local_sw.elapsed().as_millis(),
                    total_sw.elapsed().as_millis()
                ));
                service.maybe_refill_radio();
                service.release_resolving(generation);
                return;
            }

            if cached.is_none() {
                service.crumb(&format!(
                    "stop requested resolve={index} key={wanted_key}"
                ));
                let stop_sw = Instant::now();
                let p = service.data.lock().ok().and_then(|d| d.player.clone());
                {
                    let _guard = service.mpv_lock.lock().await;
                    if service.is_stale(generation, &wanted_key) {
                        return;
                    }
                    if let Some(player) = p {
                        let _ = player.stop();
                    }
                }
                service.crumb(&format!(
                    "stop done key={wanted_key} ms={}",
                    stop_sw.elapsed().as_millis()
                ));
            }

            let resolve_sw = Instant::now();
            let stream = match cached.clone() {
                Some(s) => Some(s),
                None => service.resolve_remote(&track, force_youtube, force_refresh).await,
            };
            let resolve_ms = if cached.is_some() {
                0
            } else {
                resolve_sw.elapsed().as_millis()
            };

            let queue_matches = {
                let d = service.data.lock().expect("playback lock poisoned");
                d.resolve_generation == generation
                    && d.snapshot
                        .queue
                        .get(index)
                        .is_some_and(|t| t.queue_key() == wanted_key)
            };
            if !queue_matches {
                service.release_resolving(generation);
                return;
            }

            let Some(stream) = stream else {
                if service.is_stale(generation, &wanted_key) {
                    service.release_resolving(generation);
                    return;
                }
                if attempt == 0
                    && !force_youtube
                    && (service.would_try_lossless(&track, false) || service.would_try_jiosaavn(&track, false))
                {
                    service.resolve_and_open(index, true, false, 1).await;
                    service.release_resolving(generation);
                    return;
                }
                if let Ok(mut d) = service.data.lock() {
                    d.unavailable.insert(wanted_key.clone());
                }
                if !service.is_stale(generation, &wanted_key) {
                    service.skip_unavailable(generation).await;
                }
                service.release_resolving(generation);
                return;
            };

            if let Ok(mut d) = service.data.lock() {
                if d.resolve_generation == generation {
                    d.resolving = false;
                }
            }
            let open_sw = Instant::now();
            service.open(&track, &stream, generation, &wanted_key).await;
            if service.is_stale(generation, &wanted_key) {
                service.release_resolving(generation);
                return;
            }
            service.log_timing(&format!(
                "play key={wanted_key} path=remote playcache_hit={} resolve_ms={resolve_ms} mpv_open_ms={} total_ms={}",
                cached.is_some(),
                open_sw.elapsed().as_millis(),
                total_sw.elapsed().as_millis()
            ));
            service.maybe_refill_radio();
            service.release_resolving(generation);
        })
    }

    fn is_stale(&self, generation: u64, wanted_key: &str) -> bool {
        let d = self.data.lock().expect("playback lock poisoned");
        d.resolve_generation != generation || d.active_queue_key != wanted_key
    }

    fn release_resolving(&self, generation: u64) {
        if let Ok(mut d) = self.data.lock() {
            if d.resolve_generation == generation {
                d.resolving = false;
                d.resolving_index = -1;
            }
        }
    }

    fn local_stream(&self, track: &PlayableTrack) -> Option<ResolvedStream> {
        let path = if !track.playback_url.is_empty() && std::path::Path::new(&track.playback_url).exists()
        {
            Some(track.playback_url.clone())
        } else {
            self.downloads.local_path_for(&track.title, &track.artist)
        }?;
        let ext = path.rsplit('.').next().unwrap_or("").to_lowercase();
        let is_lossless = ext == "flac" || ext == "wav";
        let uri = url::Url::from_file_path(&path)
            .map(|u| u.to_string())
            .unwrap_or(path);
        let mime = match ext.as_str() {
            "flac" => "audio/flac",
            "mp3" => "audio/mpeg",
            _ => "audio/mp4",
        };
        Some(ResolvedStream {
            url: uri,
            mime_type: mime.to_string(),
            bitrate_kbps: if is_lossless { 1411 } else { 256 },
            audio_codec: if is_lossless {
                "FLAC".to_string()
            } else {
                ext.to_uppercase()
            },
            cache_key: format!("local:{}", track.queue_key()),
            is_lossless,
            ..Default::default()
        })
    }

    fn play_cache_key(&self, track: &PlayableTrack, force_youtube: bool) -> String {
        if track.is_podcast {
            return format!("{}|pod|{}", track.queue_key(), track.video_id);
        }
        if force_youtube {
            format!("{}|yt|{}", track.queue_key(), self.prefs.prefer_lossless())
        } else {
            format!(
                "{}|{}|{}|{}",
                track.queue_key(),
                self.prefs.lossless_quality(),
                self.prefs.prefer_lossless(),
                self.prefs.jiosaavn_enabled()
            )
        }
    }

    fn play_cache_key_with(
        &self,
        _d: &PlaybackData,
        track: &PlayableTrack,
        force_youtube: bool,
    ) -> String {
        self.play_cache_key(track, force_youtube)
    }

    fn invalidate_play_cache(&self, track: &PlayableTrack) {
        let prefix = format!("{}|", track.queue_key());
        if let Ok(mut d) = self.data.lock() {
            d.play_cache.invalidate_where(|k| k.starts_with(&prefix));
        }
        self.lossless.invalidate_stream(&track.title, &track.artist);
    }

    async fn resolve_remote(
        self: &Arc<Self>,
        track: &PlayableTrack,
        force_youtube: bool,
        force_refresh: bool,
    ) -> Option<ResolvedStream> {
        let cache_key = self.play_cache_key(track, force_youtube);
        let (pending_rx, tx_opt) = {
            let mut d = self.data.lock().expect("playback lock poisoned");
            if !force_refresh {
                if let Some(hit) = d.play_cache.get(&cache_key) {
                    return Some(hit);
                }
                if let Some(pending) = d.resolve_inflight.get(&cache_key) {
                    (Some(pending.clone()), None)
                } else {
                    let (tx, rx) = tokio::sync::watch::channel(None);
                    d.resolve_inflight.insert(cache_key.clone(), rx);
                    (None, Some(tx))
                }
            } else {
                let (tx, rx) = tokio::sync::watch::channel(None);
                d.resolve_inflight.insert(cache_key.clone(), rx);
                (None, Some(tx))
            }
        };
        if let Some(mut rx) = pending_rx {
            loop {
                if let Some(val) = rx.borrow().clone() {
                    return val;
                }
                if rx.changed().await.is_err() {
                    return rx.borrow().clone().flatten();
                }
            }
        }

        let stream = self
            .resolve_remote_uncached(track, force_youtube, force_refresh)
            .await;
        {
            let mut d = self.data.lock().expect("playback lock poisoned");
            if let Some(ref s) = stream {
                d.play_cache.put(cache_key.clone(), s.clone());
            }
            d.resolve_inflight.remove(&cache_key);
        }
        if let Some(tx) = tx_opt {
            let _ = tx.send(Some(stream.clone()));
        }
        stream
    }

    fn would_try_lossless(&self, track: &PlayableTrack, force_youtube: bool) -> bool {
        if track.is_podcast {
            return false;
        }
        let q = self.prefs.lossless_quality();
        let bypassed = self
            .data
            .lock()
            .is_ok_and(|d| d.lossless_bypass.contains(&track.queue_key()));
        !force_youtube
            && !bypassed
            && self.prefs.prefer_lossless()
            && q != AudioQualityTiers::YOUTUBE_ONLY as i64
            && q != AudioQualityTiers::DATA_SAVER as i64
            && self.lossless.is_configured()
            && !track.artist.is_empty()
            && track.artist.to_lowercase() != "unknown artist"
    }

    /// JioSaavn plays for every preset except YouTube-only, independent of addons.
    fn would_try_jiosaavn(&self, track: &PlayableTrack, force_youtube: bool) -> bool {
        let bypassed = self
            .data
            .lock()
            .is_ok_and(|d| d.lossless_bypass.contains(&track.queue_key()));
        !force_youtube
            && !bypassed
            && !track.is_podcast
            && self.prefs.jiosaavn_enabled()
            && self.prefs.lossless_quality() != AudioQualityTiers::YOUTUBE_ONLY as i64
            && !track.artist.is_empty()
            && track.artist.to_lowercase() != "unknown artist"
    }

    async fn resolve_jiosaavn(&self, track: &PlayableTrack) -> Option<ResolvedStream> {
        let q = self.prefs.lossless_quality();
        let max_kbps = if q == AudioQualityTiers::DATA_SAVER as i64 {
            Some(crate::integrations::jiosaavn::DATA_SAVER_MAX_KBPS)
        } else if q == AudioQualityTiers::MP3_320 as i64 {
            Some(320)
        } else {
            None
        };
        let secs = track.duration().as_secs() as i64;
        let sw = Instant::now();
        let res = crate::integrations::jiosaavn::resolve_stream(
            &track.title,
            &track.artist,
            &track.album,
            (secs > 0).then_some(secs),
            max_kbps,
        )
        .await;
        self.log_timing(&format!(
            "resolve key={} path=jiosaavn ms={} hit={}",
            track.queue_key(),
            sw.elapsed().as_millis(),
            res.is_some()
        ));
        res
    }

    async fn resolve_remote_uncached(
        self: &Arc<Self>,
        track: &PlayableTrack,
        force_youtube: bool,
        force_refresh: bool,
    ) -> Option<ResolvedStream> {
        let allow_lossless = self.would_try_lossless(track, force_youtube);
        let allow_saavn = self.would_try_jiosaavn(track, force_youtube);
        let q = self.prefs.lossless_quality();
        // Lossy presets go to JioSaavn first; lossless presets keep addons first and use it as fallback.
        let saavn_first = allow_saavn
            && (q == AudioQualityTiers::DATA_SAVER as i64 || q == AudioQualityTiers::MP3_320 as i64);
        if saavn_first {
            if let Some(s) = self.resolve_jiosaavn(track).await {
                return Some(s);
            }
        }
        let key = track.queue_key();
        if !allow_lossless {
            if allow_saavn && !saavn_first {
                if let Some(s) = self.resolve_jiosaavn(track).await {
                    return Some(s);
                }
            }
            let yt_sw = Instant::now();
            let yt = self
                .resolve_youtube(track, &HashSet::new(), force_refresh)
                .await;
            self.log_timing(&format!(
                "resolve key={key} path=youtube-only youtube_ms={} hit={}",
                yt_sw.elapsed().as_millis(),
                yt.is_some()
            ));
            return yt;
        }
        let lossless_sw = Instant::now();
        let res = self
            .lossless
            .resolve_stream(
                &track.title,
                &track.artist,
                &track.album,
                track.duration().as_secs() as i64,
                self.prefs.lossless_quality(),
            )
            .await;
        let lossless_ms = lossless_sw.elapsed().as_millis();
        match res {
            Ok(Some(stream)) => {
                self.log_timing(&format!(
                    "resolve key={key} path=lossless-hit lossless_ms={lossless_ms}"
                ));
                return Some(stream);
            }
            Err(LosslessResolveError::Quota(msg)) => {
                if let Some(ref cb) = self.on_addon_quota {
                    cb(&msg);
                }
            }
            Ok(None) | Err(LosslessResolveError::Other(_)) => {}
        }
        if allow_saavn && !saavn_first {
            if let Some(s) = self.resolve_jiosaavn(track).await {
                return Some(s);
            }
        }
        let yt_sw = Instant::now();
        let yt = self
            .resolve_youtube(track, &HashSet::new(), force_refresh)
            .await;
        self.log_timing(&format!(
            "resolve key={key} path=lossless-miss+youtube lossless_ms={lossless_ms} youtube_ms={} hit={}",
            yt_sw.elapsed().as_millis(),
            yt.is_some()
        ));
        yt
    }

    async fn resolve_youtube(
        self: &Arc<Self>,
        track: &PlayableTrack,
        initial_excluded: &HashSet<String>,
        force_refresh: bool,
    ) -> Option<ResolvedStream> {
        let mut excluded = initial_excluded.clone();
        if !track.video_id.is_empty() && !excluded.contains(&track.video_id) {
            let direct_sw = Instant::now();
            let stream = self
                .tube
                .resolve_audio_stream(&track.video_id, force_refresh, self.prefer_smallest_youtube())
                .await;
            self.log_timing(&format!(
                "youtube key={} path=direct-videoId stream_ms={} hit={}",
                track.queue_key(),
                direct_sw.elapsed().as_millis(),
                stream.is_some()
            ));
            if let Some(s) = stream {
                return Some(s);
            }
            self.tube.report_playback_failure(&track.video_id);
            excluded.insert(track.video_id.clone());
        }
        if track.is_podcast {
            return None;
        }

        for attempt in 0..2 {
            let match_sw = Instant::now();
            let matched = tokio::time::timeout(
                Duration::from_secs(20),
                self.tube.find_best_effort_match_with_album_or_null(
                    &track.title,
                    &track.artist,
                    &track.album,
                    &excluded,
                ),
            )
            .await
            .ok()
            .flatten();
            let match_ms = match_sw.elapsed().as_millis();
            let Some(m) = matched else {
                self.log_timing(&format!(
                    "youtube key={} attempt={attempt} match_ms={match_ms} result=no-match",
                    track.queue_key()
                ));
                return None;
            };
            if m.video_id.is_empty() {
                return None;
            }
            if excluded.contains(&m.video_id) {
                continue;
            }
            let vid = m.video_id.clone();
            self.adopt_video_id(track, &vid, &m);
            let stream_sw = Instant::now();
            let stream = self
                .tube
                .resolve_audio_stream(
                    &vid,
                    force_refresh && attempt == 0,
                    self.prefer_smallest_youtube(),
                )
                .await;
            self.log_timing(&format!(
                "youtube key={} attempt={attempt} match_ms={match_ms} stream_ms={} hit={}",
                track.queue_key(),
                stream_sw.elapsed().as_millis(),
                stream.is_some()
            ));
            if let Some(s) = stream {
                return Some(s);
            }
            self.tube.report_playback_failure(&vid);
            excluded.insert(vid);
        }
        None
    }

    fn adopt_video_id(&self, track: &PlayableTrack, video_id: &str, matched: &YouTubeMusicTrack) {
        let updated_snap = {
            let mut d = self.data.lock().expect("playback lock poisoned");
            let idx = d
                .snapshot
                .queue
                .iter()
                .position(|t| t.media_id() == track.media_id());
            let Some(i) = idx else {
                return;
            };
            if !d.snapshot.queue[i].video_id.is_empty() {
                return;
            }
            let mut updated = d.snapshot.queue[i].clone();
            updated.video_id = video_id.to_string();
            if !OfficialArtworkService::is_official_artwork(&updated.artwork_url)
                && !matched.artwork_url.is_empty()
            {
                updated.artwork_url = matched.artwork_url.clone();
            }
            d.snapshot.queue_mut()[i] = updated.clone();
            if i as i32 == d.snapshot.current_index {
                d.snapshot.current = Some(updated);
            }
            d.snapshot.clone()
        };
        self.emit_snapshot(updated_snap);
    }

    fn prefetch_neighbors(self: &Arc<Self>, lookahead: bool) {
        let indices = {
            let d = self.data.lock().expect("playback lock poisoned");
            let mut list = Vec::new();
            let mut add = |delta: i32| {
                if let Some(i) = Self::neighbor_index_from(&d, delta) {
                    if i as i32 != d.snapshot.current_index && !list.contains(&i) {
                        list.push(i);
                    }
                }
            };
            add(1);
            add(-1);
            if lookahead {
                add(2);
            }
            list
        };
        if indices.is_empty() {
            return;
        }
        let this = Arc::clone(self);
        tokio::spawn(async move {
            let _chain_guard = this.prefetch_lock.lock().await;
            for idx in indices {
                this.prefetch_index(idx).await;
            }
        });
    }

    fn neighbor_index_from(d: &PlaybackData, delta: i32) -> Option<usize> {
        let queue = &d.snapshot.queue;
        if queue.is_empty() || d.snapshot.current_index < 0 || delta == 0 {
            return None;
        }
        if d.snapshot.shuffle_enabled && !d.snapshot.shuffle_order.is_empty() {
            let cur = d.snapshot.current_index as usize;
            let pos = d.snapshot.shuffle_order.iter().position(|&x| x == cur)? as isize;
            let next = pos + delta as isize;
            if next >= 0 && (next as usize) < d.snapshot.shuffle_order.len() {
                return Some(d.snapshot.shuffle_order[next as usize]);
            }
            if d.snapshot.repeat_mode == RepeatMode::All && !queue.is_empty() {
                return if delta > 0 {
                    d.snapshot.shuffle_order.first().copied()
                } else {
                    d.snapshot.shuffle_order.last().copied()
                };
            }
            return None;
        }
        let i = d.snapshot.current_index as isize + delta as isize;
        if i >= 0 && (i as usize) < queue.len() {
            return Some(i as usize);
        }
        if d.snapshot.repeat_mode == RepeatMode::All && !queue.is_empty() {
            return Some(if delta > 0 { 0 } else { queue.len() - 1 });
        }
        None
    }

    async fn prefetch_index(self: &Arc<Self>, index: usize) {
        let track = {
            let d = self.data.lock().expect("playback lock poisoned");
            d.snapshot.queue.get(index).cloned()
        };
        let Some(track) = track else {
            return;
        };
        let qk = track.queue_key();
        if self.data.lock().is_ok_and(|d| d.unavailable.contains(&qk)) {
            return;
        }
        let duration = Some(track.duration()).filter(|d| !d.is_zero());
        if let Some(local) = self.local_stream(&track) {
            self.request_loudness(&local, duration);
            if !track.is_podcast {
                self.prefetch_artwork(&track);
            }
            return;
        }
        let cache_key = self.play_cache_key(&track, false);
        let cached = self
            .data
            .lock()
            .ok()
            .and_then(|mut d| d.play_cache.get(&cache_key));
        if let Some(ref s) = cached {
            self.request_loudness(s, duration);
        }
        if cached.is_some() {
            if !track.is_podcast {
                self.prefetch_artwork(&track);
            }
            if !track.video_id.is_empty() {
                self.tube.prefetch_next_track(&track.video_id);
            }
            return;
        }
        {
            let mut d = self.data.lock().expect("playback lock poisoned");
            if !d.prefetch_inflight.insert(qk.clone()) {
                return;
            }
        }
        let sw = Instant::now();
        self.crumb(&format!("prefetch start key={qk} index={index}"));
        let stream = self.resolve_remote(&track, false, false).await;
        self.crumb(&format!(
            "prefetch done key={qk} ms={} hit={}",
            sw.elapsed().as_millis(),
            stream.is_some()
        ));
        if let Some(ref s) = stream {
            self.request_loudness(s, duration);
            if !s.artwork_url.is_empty()
                && !( !track.album.trim().is_empty()
                    && !s.album_title.trim().is_empty()
                    && !Self::same_album(&track.album, &s.album_title))
            {
                let alb = if !s.album_title.is_empty() {
                    s.album_title.as_str()
                } else {
                    track.album.as_str()
                };
                self.artwork_service
                    .remember_track(&track.title, &track.artist, &s.artwork_url, alb)
                    .await;
            }
        }
        self.prefetch_artwork(&track);
        if let Ok(mut d) = self.data.lock() {
            d.prefetch_inflight.remove(&qk);
        }
    }

    fn prefetch_artwork(&self, track: &PlayableTrack) {
        if OfficialArtworkService::is_official_artwork(&track.artwork_url) {
            return;
        }
        let art = Arc::clone(&self.artwork_service);
        let title = track.title.clone();
        let artist = track.artist.clone();
        let album = track.album.clone();
        tokio::spawn(async move {
            let _ = art.resolve_official_artwork(&title, &artist, &album).await;
        });
    }

    fn maybe_prefetch_from_position(self: &Arc<Self>, position: Duration) {
        let should_fire = {
            let mut d = self.data.lock().expect("playback lock poisoned");
            let dur = d.snapshot.duration();
            if dur.as_secs() < 8 {
                return;
            }
            let rem = dur.saturating_sub(position);
            if (position.as_millis() as f64) < dur.as_millis() as f64 * 0.55
                && rem > Duration::from_secs(28)
            {
                return;
            }
            let key = d
                .snapshot
                .current
                .as_ref()
                .map(|c| c.queue_key())
                .unwrap_or_default();
            if key.is_empty() || key == d.prefetch_seed_key {
                false
            } else {
                d.prefetch_seed_key = key;
                true
            }
        };
        if should_fire {
            self.prefetch_neighbors(true);
        }
    }

    pub fn same_album(a: &str, b: &str) -> bool {
        let clean_a = bracket_strip_regex().replace_all(a, "");
        let clean_b = bracket_strip_regex().replace_all(b, "");
        let na = OfficialArtworkService::normalize_for_search(&clean_a);
        let nb = OfficialArtworkService::normalize_for_search(&clean_b);
        if na.is_empty() || nb.is_empty() {
            return true;
        }
        na == nb || na.contains(&nb) || nb.contains(&na)
    }

    async fn open(
        self: &Arc<Self>,
        track: &PlayableTrack,
        stream: &ResolvedStream,
        generation: u64,
        wanted_key: &str,
    ) {
        let valid_target = {
            let d = self.data.lock().expect("playback lock poisoned");
            if d.resolve_generation != generation || d.active_queue_key != wanted_key {
                false
            } else {
                d.snapshot
                    .current
                    .as_ref()
                    .is_some_and(|c| c.queue_key() == wanted_key)
                    || (d.snapshot.current_index >= 0
                        && d.snapshot
                            .queue
                            .get(d.snapshot.current_index as usize)
                            .is_some_and(|t| t.queue_key() == wanted_key))
            }
        };
        if !valid_target {
            return;
        }
        self.cancel_crossfade();

        let mut effective_track = track.clone();
        let album_disagrees = !track.album.trim().is_empty()
            && !stream.album_title.trim().is_empty()
            && !Self::same_album(&track.album, &stream.album_title);
        if !album_disagrees
            && !stream.artwork_url.is_empty()
            && stream.artwork_url != track.artwork_url
        {
            effective_track.artwork_url = stream.artwork_url.clone();
            if !stream.album_title.is_empty() && effective_track.album.is_empty() {
                effective_track.album = stream.album_title.clone();
            }
            let updated_snap = {
                let mut d = self.data.lock().expect("playback lock poisoned");
                if d.resolve_generation != generation || d.active_queue_key != wanted_key {
                    return;
                }
                if let Some(i) = d
                    .snapshot
                    .queue
                    .iter()
                    .position(|t| t.queue_key() == wanted_key)
                {
                    d.snapshot.queue_mut()[i] = effective_track.clone();
                    if i as i32 == d.snapshot.current_index {
                        d.snapshot.current = Some(effective_track.clone());
                    }
                }
                d.snapshot.clone()
            };
            self.emit_snapshot(updated_snap);
        }

        if !effective_track.is_podcast
            && OfficialArtworkService::is_official_artwork(&effective_track.artwork_url)
        {
            self.artwork_service
                .remember_track(
                    &effective_track.title,
                    &effective_track.artist,
                    &effective_track.artwork_url,
                    &effective_track.album,
                )
                .await;
        }

        {
            let mut d = self.data.lock().expect("playback lock poisoned");
            if d.resolve_generation != generation || d.active_queue_key != wanted_key {
                return;
            }
            if d.snapshot.current_index >= 0
                && d.snapshot
                    .queue
                    .get(d.snapshot.current_index as usize)
                    .is_some_and(|t| t.queue_key() == wanted_key)
            {
                d.snapshot.current = Some(effective_track.clone());
            }
            d.snapshot.stream = Some(stream.clone());
            d.snapshot.bitrate_kbps = stream.bitrate_kbps;
            d.snapshot.is_buffering = true;
            d.snapshot.error = None;
            d.gapless_next = None;
        }
        self.emit_snapshot(self.snapshot());

        if !effective_track.is_podcast
            && !OfficialArtworkService::is_official_artwork(&effective_track.artwork_url)
        {
            self.resolve_official_artwork_in_background(
                effective_track.clone(),
                wanted_key.to_string(),
                generation,
            );
        }

        let raw_url = &stream.url;
        let kind = if raw_url.starts_with("http") {
            "remote"
        } else if raw_url.starts_with("file:")
            || raw_url.contains(":\\")
            || raw_url.starts_with('/')
        {
            "local-file"
        } else {
            "other"
        };
        let ext = raw_url
            .split('?')
            .next()
            .unwrap_or("")
            .rsplit('.')
            .next()
            .unwrap_or("");
        self.crumb(&format!(
            "open key={wanted_key} kind={kind} ext={ext} mime={} lossless={} cache={}",
            stream.mime_type, stream.is_lossless, stream.cache_key
        ));
        let mut play_url = raw_url.clone();
        if kind == "local-file" && !raw_url.starts_with("file:") {
            if let Ok(u) = url::Url::from_file_path(raw_url) {
                play_url = u.to_string();
                self.crumb(&format!("open key={wanted_key} file-uri=yes"));
            }
        }
        // play_at/next/prev etc. reach here without ensure_player; with no deck the open was a silent no-op.
        if !self.ensure_player().await {
            return;
        }
        let was_dash = self.data.lock().is_ok_and(|d| d.last_was_dash);
        let is_dash = stream.mime_type.contains("dash");
        let stop_ms;
        let mut load_ms = 0u128;
        let mut open_err: Option<String> = None;

        {
            let _guard = self.mpv_lock.lock().await;
            if self.is_stale(generation, wanted_key) {
                return;
            }
            let player = self.data.lock().ok().and_then(|d| d.player.clone());
            let stop_sw = Instant::now();
            if let Some(ref p) = player {
                let _ = p.stop();
            }
            stop_ms = stop_sw.elapsed().as_millis();
            if self.is_stale(generation, wanted_key) {
                return;
            }
            if was_dash {
                self.crumb(&format!("open key={wanted_key} dash-grace"));
                tokio::time::sleep(Duration::from_millis(500)).await;
                if self.is_stale(generation, wanted_key) {
                    return;
                }
            }
            if self.is_stale(generation, wanted_key) {
                return;
            }
            if let Some(ref p) = player {
                if stream.is_lossless {
                    let _ = p.set_property("demuxer-max-bytes", "4MiB");
                    let _ = p.set_property("demuxer-max-back-bytes", "1MiB");
                } else {
                    let _ = p.set_property("demuxer-max-bytes", "2MiB");
                    let _ = p.set_property("demuxer-max-back-bytes", "0");
                }
                self.apply_loudness_to(Some(p), &track.album);
                let resume_at = {
                    let mut d = self.data.lock().expect("playback lock poisoned");
                    if d.resume_key == wanted_key {
                        d.resume_key.clear();
                        d.resume_at.take()
                    } else {
                        None
                    }
                };
                let (full_vol, exclusive) = {
                    let d = self.data.lock().expect("playback lock poisoned");
                    (Self::full_deck_volume_from(&d), d.exclusive_applied)
                };
                if full_vol > 0.0 {
                    let _ = p.set_property("mute", "no");
                }
                if !exclusive && self.dj_eq_wanted() {
                    self.set_deck_eq(Some(p.as_ref()), 0.0, 0.0);
                }
                if let Some(ra) = resume_at {
                    self.crumb(&format!("open key={wanted_key} resume={}s", ra.as_secs()));
                }
                let load_sw = Instant::now();
                let mut d = self.data.lock().expect("playback lock poisoned");
                if d.resolve_generation != generation || d.active_queue_key != wanted_key {
                    return;
                }
                let play = !d.user_paused;
                d.audio_open_done_at = Some(Instant::now());
                d.playback_fade_generation = d.playback_fade_generation.wrapping_add(1);
                d.playback_gain = 0.0;
                d.fade_in_pending = play;
                let _ = p.set_volume(0.0);
                if let Err(e) = p.open(&play_url, &stream.request_headers, resume_at, play) {
                    open_err = Some(e);
                } else {
                    d.last_was_dash = is_dash;
                }
                load_ms = load_sw.elapsed().as_millis();
            }
        }

        if let Some(err) = open_err {
            self.crumb(&format!(
                "open failed key={wanted_key} cache={} err={err}",
                stream.cache_key
            ));
            self.dump_mpv_log("_open.exception");
            if !self.is_stale(generation, wanted_key) {
                self.on_player_error(false).await;
            }
            return;
        }

        self.log_timing(&format!(
            "mpv key={wanted_key} kind={kind} stop_ms={stop_ms} load_ms={load_ms} dash_grace={}",
            if was_dash { 500 } else { 0 }
        ));
        if self.is_stale(generation, wanted_key) {
            return;
        }
        let (opened, exclusive) = {
            let d = self.data.lock().expect("playback lock poisoned");
            (d.player.clone(), d.exclusive_applied)
        };
        if let Some(p) = opened {
            if !exclusive {
                self.apply_loudness_to(Some(&p), &track.album);
                self.apply_rate_and_pitch_to(&p);
                self.capture_album_gain(track);
                let duration = Some(track.duration()).filter(|d| !d.is_zero());
                self.request_loudness(stream, duration);
            }
        }
    }

    fn dump_mpv_log(&self, trigger: &str) {
        if let Ok(mut d) = self.data.lock() {
            for l in &d.mpv_log_tail {
                TraceCrumb::write(&format!(
                    "mpv({trigger}) [{}/{}] {}",
                    l.prefix, l.level, l.text
                ));
            }
            d.mpv_log_tail.clear();
        }
    }

    fn resolve_official_artwork_in_background(
        self: &Arc<Self>,
        track: PlayableTrack,
        wanted_key: String,
        generation: u64,
    ) {
        let this = Arc::clone(self);
        tokio::spawn(async move {
            let Some(res) = this
                .artwork_service
                .resolve_official_artwork(&track.title, &track.artist, &track.album)
                .await
            else {
                return;
            };
            if res.artwork_url.is_empty() {
                return;
            }
            let updated_snap = {
                let mut d = this.data.lock().expect("playback lock poisoned");
                if d.resolve_generation != generation || d.active_queue_key != wanted_key {
                    return;
                }
                let Some(idx) = d
                    .snapshot
                    .queue
                    .iter()
                    .position(|t| t.queue_key() == wanted_key)
                else {
                    return;
                };
                let mut updated = d.snapshot.queue[idx].clone();
                updated.artwork_url = res.artwork_url;
                if updated.album.is_empty() && !res.album_title.is_empty() {
                    updated.album = res.album_title;
                }
                d.snapshot.queue_mut()[idx] = updated.clone();
                if idx as i32 == d.snapshot.current_index {
                    d.snapshot.current = Some(updated);
                }
                d.snapshot.clone()
            };
            this.emit_snapshot(updated_snap);
            this.schedule_persist();
        });
    }

    // ---- Error & Completion Recovery --------------------------------------

    fn on_player_error<'a>(self: &'a Arc<Self>, recheck: bool) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            let (user_paused, crossfade_handoff) = {
                let d = self.data.lock().expect("playback lock poisoned");
                (
                    d.user_paused,
                    d.crossfading && d.standby_ready && d.standby_track.is_some(),
                )
            };
            if user_paused {
                self.crumb("player error while user paused -> ignoring auto-resume");
                return;
            }
            if crossfade_handoff {
                self.crumb("automix outgoing error -> early handoff");
                self.complete_crossfade();
                return;
            }
            if !recheck && self.defer_if_just_opened("error") {
                return;
            }

            let action = {
                let mut d = self.data.lock().expect("playback lock poisoned");
                let Some(track) = d.snapshot.current.clone() else {
                    return;
                };
                let generation = d.resolve_generation;
                if d.resolving
                    || d.snapshot.error.is_some()
                    || d.active_queue_key != track.queue_key()
                    || d.failed_generation == Some(generation)
                {
                    return;
                }
                if !recheck && d.snapshot.is_playing {
                    Some((track, generation, true))
                } else {
                    d.failed_generation = Some(generation);
                    let pos = d.snapshot.position();
                    let dur = d.snapshot.duration();
                    if pos > Duration::from_secs(3)
                        && (dur.is_zero() || dur.saturating_sub(pos) > Duration::from_secs(5))
                    {
                        d.resume_key = track.queue_key();
                        d.resume_at = Some(pos);
                    }
                    Some((track, generation, false))
                }
            };
            let Some((track, generation, defer_moving)) = action else {
                return;
            };
            if defer_moving {
                let before = self.snapshot().position();
                let key = track.queue_key();
                let this = Arc::clone(self);
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(1500)).await;
                    let valid = this.data.lock().is_ok_and(|d| {
                        d.resolve_generation == generation
                            && !d.resolving
                            && !d.user_paused
                            && d.snapshot.current.as_ref().map(|t| t.queue_key()).as_deref()
                                == Some(key.as_str())
                    });
                    if !valid {
                        return;
                    }
                    if this.snapshot().position() > before {
                        this.crumb(&format!(
                            "transient player error ignored (stream moving) key={key}"
                        ));
                        return;
                    }
                    this.crumb(&format!(
                        "stream stalled after player error -> proceeding with recovery key={key}"
                    ));
                    this.on_player_error(true).await;
                });
                return;
            }

            self.invalidate_play_cache(&track);
            let (cur_idx, stream_key, attempt) = {
                let d = self.data.lock().expect("playback lock poisoned");
                (
                    d.snapshot.current_index,
                    d.snapshot
                        .stream
                        .as_ref()
                        .map(|s| s.cache_key.clone())
                        .unwrap_or_default(),
                    d.playback_attempt,
                )
            };
            if cur_idx < 0 {
                return;
            }
            let idx = cur_idx as usize;
            if stream_key.starts_with("lossless:") || stream_key.starts_with("tidal:") {
                self.resolve_and_open(idx, true, false, 0).await;
                return;
            }
            if !track.video_id.is_empty() {
                self.tube.report_playback_failure(&track.video_id);
            }
            if stream_key.starts_with("addon:") && attempt == 0 {
                self.crumb(&format!("retry same-tier key={}", track.queue_key()));
                self.resolve_and_open(idx, false, true, 1).await;
                return;
            }
            if attempt <= 1 {
                self.crumb(&format!("retry youtube key={}", track.queue_key()));
                self.resolve_and_open(idx, true, true, 2).await;
                return;
            }
            if let Ok(mut d) = self.data.lock() {
                d.unavailable.insert(track.queue_key());
            }
            self.crumb(&format!(
                "unavailable after retries -> skip key={}",
                track.queue_key()
            ));
            self.skip_unavailable(generation).await;
        })
    }

    async fn skip_unavailable(self: &Arc<Self>, generation: u64) {
        let next_idx = {
            let mut d = self.data.lock().expect("playback lock poisoned");
            if d.resolve_generation != generation {
                return;
            }
            if d.user_paused {
                d.snapshot.is_buffering = false;
                d.snapshot.is_playing = false;
                d.snapshot.error = Some("Track unavailable.".to_string());
                drop(d);
                self.emit_snapshot(self.snapshot());
                return;
            }
            let Some(ni) = Self::next_index_from(&d, true) else {
                d.snapshot.is_buffering = false;
                d.snapshot.is_playing = false;
                d.snapshot.error =
                    Some("Track unavailable — end of playable queue.".to_string());
                drop(d);
                self.emit_snapshot(self.snapshot());
                return;
            };
            d.snapshot.current_index = ni as i32;
            d.snapshot.current = Some(d.snapshot.queue[ni].clone());
            d.snapshot.is_buffering = true;
            d.snapshot.error = None;
            d.snapshot.position_ms = 0;
            d.snapshot.duration_ms = 0;
            ni
        };
        self.emit_snapshot(self.snapshot());
        self.resolve_and_open(next_idx, false, false, 0).await;
    }

    fn defer_if_just_opened(self: &Arc<Self>, what: &str) -> bool {
        let (opened_recently, key, gen, lossless_addon) = {
            let d = self.data.lock().expect("playback lock poisoned");
            let recent = d
                .audio_open_done_at
                .is_some_and(|o| o.elapsed() < Duration::from_secs(3));
            (
                recent,
                d.snapshot
                    .current
                    .as_ref()
                    .map(|c| c.queue_key())
                    .unwrap_or_default(),
                d.resolve_generation,
                d.snapshot.stream.as_ref().is_some_and(|stream| {
                    stream.is_lossless && stream.cache_key.starts_with("addon:")
                }),
            )
        };
        if !opened_recently {
            return false;
        }
        self.crumb(&format!("stale {what} ignored key={key}"));
        let this = Arc::clone(self);
        let what_owned = what.to_string();
        tokio::spawn(async move {
            // Lossless addon DASH streams need time to download and assemble
            // their first playable media before mpv advances the position. A
            // six-second generic stale check can evict the completed file
            // while mpv is still opening it, then incorrectly fall back to
            // YouTube.
            tokio::time::sleep(Duration::from_secs(if lossless_addon { 14 } else { 4 })).await;
            let valid = this.data.lock().is_ok_and(|d| {
                d.resolve_generation == gen
                    && !d.resolving
                    && d.snapshot.current.as_ref().map(|t| t.queue_key()).as_deref()
                        == Some(key.as_str())
            });
            if !valid {
                return;
            }
            let before = this.snapshot().position();
            tokio::time::sleep(Duration::from_secs(2)).await;
            let still_stuck = this.data.lock().is_ok_and(|d| {
                d.resolve_generation == gen
                    && !d.resolving
                    && !d.user_paused
                    && d.snapshot.current.as_ref().map(|t| t.queue_key()).as_deref()
                        == Some(key.as_str())
                    && d.snapshot.position() <= before
            });
            if still_stuck {
                this.crumb(&format!(
                    "stale {what_owned} recheck: stream not moving key={key}"
                ));
                this.on_player_error(true).await;
            }
        });
        true
    }

    /// Appends the next track to the primary deck's mpv playlist in the last
    /// [`GAPLESS_QUEUE_LEAD`] of the current one, so mpv decodes straight
    /// into it with the audio output left open (sample-accurate, no gap).
    /// Only when the next stream is already resolved and no crossfade /
    /// AutoMix overlap is planned. Re-queues if the queue or the next
    /// track's loudness gain changes while there is still time.
    fn maybe_queue_gapless(self: &Arc<Self>, position: Duration) {
        if self.overlap_enabled() {
            return;
        }
        let (player, next_index, next, remaining, queued) = {
            let d = self.data.lock().expect("playback lock poisoned");
            let duration = d.snapshot.duration();
            if d.resolving
                || d.crossfading
                || d.exclusive_applied
                || d.snapshot.error.is_some()
                || duration.is_zero()
                || d.snapshot.repeat_mode == RepeatMode::One
            {
                return;
            }
            let remaining = duration.saturating_sub(position);
            if remaining > GAPLESS_QUEUE_LEAD {
                return;
            }
            let Some(player) = d.player.clone() else {
                return;
            };
            let Some(ni) = Self::next_index_from(&d, false) else {
                return;
            };
            let Some(next) = d.snapshot.queue.get(ni).cloned() else {
                return;
            };
            (player, ni, next, remaining, d.gapless_next.clone())
        };
        let Some(stream) = self.next_stream_for(&next) else {
            return;
        };
        let gain = self.gapless_gain_db(&next, &stream);

        if let Some(q) = queued {
            let still_queued = q.deck_id == player.id()
                && player
                    .get_property("playlist-count")
                    .and_then(|c| c.trim().parse::<i64>().ok())
                    .is_some_and(|c| c >= 2);
            let same_gain = match (q.gain_db, gain) {
                (Some(a), Some(b)) => (a - b).abs() < 0.1,
                (None, None) => true,
                _ => false,
            };
            if still_queued
                && q.index == next_index
                && q.track.queue_key() == next.queue_key()
                && q.stream.url == stream.url
                && same_gain
            {
                return;
            }
            // Swapping the entry right at the boundary could cut the new file.
            if still_queued && remaining < GAPLESS_MIN_REQUEUE {
                return;
            }
        }

        // Only one mpv command sequence at a time; an open in flight wins.
        let Ok(_guard) = self.mpv_lock.try_lock() else {
            return;
        };
        let headers: String = stream
            .request_headers
            .iter()
            .map(|(k, v)| format!("{k}: {v}"))
            .collect::<Vec<_>>()
            .join(",");
        // File-local options switch exactly when mpv reaches this entry.
        let mut options = vec![
            "start=none".to_string(),
            format!("http-header-fields={}", mpv_quote(&headers)),
        ];
        if let Some(g) = gain {
            options.push(format!("replaygain-fallback={g:.2}"));
        }
        let url = mpv_play_url(&stream.url);
        // Leaves only the playing file, then queues the next one after it.
        let _ = player.command(&["playlist-clear"]);
        match player.command(&["loadfile", &url, "append", &options.join(",")]) {
            Ok(()) => {
                self.crumb(&format!(
                    "gapless queued key={} remaining_ms={} gain={}",
                    next.queue_key(),
                    remaining.as_millis(),
                    gain.map_or("none".to_string(), |g| format!("{g:.2}"))
                ));
                if let Ok(mut d) = self.data.lock() {
                    d.gapless_next = Some(GaplessNext {
                        deck_id: player.id(),
                        index: next_index,
                        track: next,
                        stream,
                        gain_db: gain,
                    });
                }
            }
            Err(e) => {
                self.crumb(&format!("gapless queue failed: {e}"));
                if let Ok(mut d) = self.data.lock() {
                    d.gapless_next = None;
                }
            }
        }
    }

    /// The `replaygain-fallback` the queued track should start with.
    fn gapless_gain_db(&self, track: &PlayableTrack, stream: &ResolvedStream) -> Option<f64> {
        if LoudnessMath::normalize_mode(Some(&self.prefs.loudness_mode())) == "off" {
            return None;
        }
        Some(self.loudness_fallback_db(&track.album, Some(&Self::loudness_key(stream))))
    }

    /// At end of file: if mpv is already playing the queued next track,
    /// switch the app's state over to it without reloading anything.
    /// `false` when nothing valid is queued (the caller opens normally).
    fn advance_gapless(self: &Arc<Self>) -> bool {
        let (q, player) = {
            let mut d = self.data.lock().expect("playback lock poisoned");
            let queued = d.gapless_next.take();
            let Some(player) = d.player.clone() else {
                return false;
            };
            let Some(q) = queued else {
                return false;
            };
            // The queue may have changed after the entry was appended.
            let still_next = q.deck_id == player.id()
                && Self::next_index_from(&d, false) == Some(q.index)
                && d.snapshot
                    .queue
                    .get(q.index)
                    .is_some_and(|t| t.queue_key() == q.track.queue_key());
            if !still_next {
                return false;
            }
            (q, player)
        };
        // A normal open since queueing would have replaced mpv's playlist.
        let entries = player
            .get_property("playlist-count")
            .and_then(|c| c.trim().parse::<i64>().ok())
            .unwrap_or(0);
        if entries < 2 {
            return false;
        }

        let key = q.track.queue_key();
        // on_track_completed already flushed the finished track's scrobble.
        self.crumb(&format!("gapless advance key={key}"));

        let mut track = {
            let d = self.data.lock().expect("playback lock poisoned");
            d.snapshot.queue.get(q.index).cloned().unwrap_or_else(|| q.track.clone())
        };
        let album_disagrees = !track.album.trim().is_empty()
            && !q.stream.album_title.trim().is_empty()
            && !Self::same_album(&track.album, &q.stream.album_title);
        if !album_disagrees && !q.stream.artwork_url.is_empty() {
            track.artwork_url = q.stream.artwork_url.clone();
            if track.album.is_empty() {
                track.album = q.stream.album_title.clone();
            }
        }

        let generation = {
            let mut d = self.data.lock().expect("playback lock poisoned");
            d.resolve_generation += 1;
            d.active_queue_key = key.clone();
            d.audio_clock_key = key.clone();
            d.audio_clock_start = Some(Instant::now());
            d.audio_open_done_at = Some(Instant::now());
            d.playback_attempt = 0;
            d.last_was_dash = q.stream.mime_type.contains("dash");
            if let Some(slot) = d.snapshot.queue_mut().get_mut(q.index) {
                *slot = track.clone();
            }
            d.snapshot.current_index = q.index as i32;
            d.snapshot.current = Some(track.clone());
            d.snapshot.stream = Some(q.stream.clone());
            d.snapshot.bitrate_kbps = q.stream.bitrate_kbps;
            d.snapshot.is_playing = true;
            d.snapshot.is_buffering = false;
            d.snapshot.position_ms = 0;
            d.snapshot.duration_ms = track.duration_ms.max(0) as u64;
            d.snapshot.error = None;
            d.resolve_generation
        };

        let (full_vol, exclusive) = {
            let d = self.data.lock().expect("playback lock poisoned");
            (Self::full_deck_volume_from(&d), d.exclusive_applied)
        };
        let _ = player.set_volume(full_vol);
        if full_vol > 0.0 {
            let _ = player.set_property("mute", "no");
        }
        if !exclusive && self.dj_eq_wanted() {
            self.set_deck_eq(Some(player.as_ref()), 0.0, 0.0);
        }
        // The file-local gain is live; set the deck-wide value too so later
        // property writes start from the right number.
        self.apply_loudness_to(Some(&player), &track.album);
        // The new file's own clarity chain; filters run before the AO
        // buffer, so the change lands on its first decoded frames.
        self.apply_rate_and_pitch_to(&player);
        self.emit_snapshot(self.snapshot());
        self.begin_scrobble_window(&track);
        self.refresh_ao_format();
        self.request_loudness(&q.stream, Some(track.duration()).filter(|d| !d.is_zero()));
        if !OfficialArtworkService::is_official_artwork(&track.artwork_url) {
            self.resolve_official_artwork_in_background(track.clone(), key.clone(), generation);
        }
        // Album ReplayGain tags are only readable once mpv has loaded the file.
        let this = Arc::clone(self);
        let tag_track = track.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(1500)).await;
            if this.data.lock().is_ok_and(|d| d.active_queue_key == tag_track.queue_key()) {
                this.capture_album_gain(&tag_track);
            }
        });
        self.prefetch_neighbors(true);
        self.maybe_refill_radio();
        self.schedule_persist();
        true
    }

    fn on_track_completed(self: &Arc<Self>) {
        let (user_paused, crossfading) = {
            let d = self.data.lock().expect("playback lock poisoned");
            (d.user_paused, d.crossfading)
        };
        if user_paused {
            self.crumb("track completed while user paused -> ignoring premature eof");
            return;
        }
        if crossfading {
            self.complete_crossfade();
            return;
        }
        self.cancel_crossfade();
        if self
            .data
            .lock()
            .is_ok_and(|d| d.resolving || d.snapshot.error.is_some())
        {
            return;
        }
        if self.defer_if_just_opened("eof") {
            return;
        }

        let af_resume = {
            let mut d = self.data.lock().expect("playback lock poisoned");
            let af_recent = d
                .primary_af_changed_at
                .is_some_and(|t| t.elapsed() < Duration::from_secs(3));
            let rem = d.snapshot.duration().saturating_sub(d.snapshot.position());
            if af_recent && rem > Duration::from_secs(3) {
                if let Some(track) = d.snapshot.current.clone() {
                    d.primary_af_changed_at = None;
                    d.resume_key = track.queue_key();
                    d.resume_at = Some(d.snapshot.position());
                    Some((d.snapshot.current_index, d.snapshot.position(), track.queue_key()))
                } else {
                    None
                }
            } else {
                None
            }
        };
        if let Some((idx, pos, key)) = af_resume {
            self.crumb(&format!(
                "eof after filter change -> resume pos={}s key={key}",
                pos.as_secs()
            ));
            if idx >= 0 {
                let this = Arc::clone(self);
                tokio::spawn(async move {
                    this.resolve_and_open(idx as usize, false, false, 0).await;
                });
            }
            return;
        }

        self.flush_scrobble(true);
        let snap = self.snapshot();
        if snap.duration().saturating_sub(snap.position()) > Duration::from_secs(10) {
            self.crumb(&format!(
                "premature eof pos={}s dur={}s key={}",
                snap.position().as_secs(),
                snap.duration().as_secs(),
                snap.current.as_ref().map(|c| c.queue_key()).unwrap_or_default()
            ));
            let this = Arc::clone(self);
            tokio::spawn(async move {
                this.on_player_error(false).await;
            });
            return;
        }

        if snap.repeat_mode == RepeatMode::One {
            if let Ok(mut d) = self.data.lock() {
                d.gapless_next = None;
            }
            let cur_idx = snap.current_index;
            let loop_track = snap.current.clone();
            let this = Arc::clone(self);
            tokio::spawn(async move {
                if cur_idx >= 0 {
                    // After MPV_END_FILE_REASON_EOF the deck has closed the ended stream,
                    // so seeking to 0 alone leaves mpv idle/silent; reopen cleanly from cache.
                    this.resolve_and_open(cur_idx as usize, false, false, 0).await;
                } else {
                    this.seek(Duration::ZERO).await;
                    this.play_resume().await;
                    if let Some(t) = loop_track {
                        this.begin_scrobble_window(&t);
                    }
                }
            });
            return;
        }

        if self.advance_gapless() {
            return;
        }

        let next_idx = {
            let mut d = self.data.lock().expect("playback lock poisoned");
            let Some(ni) = Self::next_index_from(&d, false) else {
                d.snapshot.is_playing = false;
                drop(d);
                self.emit_snapshot(self.snapshot());
                self.schedule_persist();
                return;
            };
            d.snapshot.current_index = ni as i32;
            d.snapshot.current = Some(d.snapshot.queue[ni].clone());
            d.snapshot.is_buffering = true;
            d.snapshot.position_ms = 0;
            d.snapshot.duration_ms = 0;
            ni
        };
        self.emit_snapshot(self.snapshot());
        let this = Arc::clone(self);
        tokio::spawn(async move {
            this.resolve_and_open(next_idx, false, false, 0).await;
        });
    }

    fn next_index_from(d: &PlaybackData, skip_unavailable: bool) -> Option<usize> {
        let queue = &d.snapshot.queue;
        if queue.is_empty() || d.snapshot.current_index < 0 {
            return None;
        }
        let cur = d.snapshot.current_index as usize;
        if d.snapshot.shuffle_enabled && !d.snapshot.shuffle_order.is_empty() {
            if let Some(pos) = d.snapshot.shuffle_order.iter().position(|&x| x == cur) {
                if pos + 1 < d.snapshot.shuffle_order.len() {
                    let cand = d.snapshot.shuffle_order[pos + 1];
                    if cand >= queue.len() {
                        return Self::wrap_index_from(d, skip_unavailable);
                    }
                    if skip_unavailable && d.unavailable.contains(&queue[cand].queue_key()) {
                        for &idx in &d.snapshot.shuffle_order[(pos + 1)..] {
                            if idx < queue.len() && !d.unavailable.contains(&queue[idx].queue_key()) {
                                return Some(idx);
                            }
                        }
                        return Self::wrap_index_from(d, skip_unavailable);
                    }
                    return Some(cand);
                }
            }
            return Self::wrap_index_from(d, skip_unavailable);
        }
        let next = cur + 1;
        if next < queue.len() {
            if skip_unavailable && d.unavailable.contains(&queue[next].queue_key()) {
                for (i, t) in queue.iter().enumerate().skip(next) {
                    if !d.unavailable.contains(&t.queue_key()) {
                        return Some(i);
                    }
                }
                return Self::wrap_index_from(d, skip_unavailable);
            }
            return Some(next);
        }
        Self::wrap_index_from(d, skip_unavailable)
    }

    fn wrap_index_from(d: &PlaybackData, skip_unavailable: bool) -> Option<usize> {
        if d.snapshot.repeat_mode != RepeatMode::All {
            return None;
        }
        let queue = &d.snapshot.queue;
        if d.snapshot.shuffle_enabled && !d.snapshot.shuffle_order.is_empty() {
            for &idx in d.snapshot.shuffle_order.iter() {
                if idx < queue.len()
                    && (!skip_unavailable || !d.unavailable.contains(&queue[idx].queue_key()))
                {
                    return Some(idx);
                }
            }
            None
        } else {
            for (idx, t) in queue.iter().enumerate() {
                if !skip_unavailable || !d.unavailable.contains(&t.queue_key()) {
                    return Some(idx);
                }
            }
            None
        }
    }

    fn prev_index_from(d: &PlaybackData) -> Option<usize> {
        let cur = d.snapshot.current_index;
        if cur < 0 {
            return None;
        }
        if d.snapshot.shuffle_enabled && !d.snapshot.shuffle_order.is_empty() {
            let cur_u = cur as usize;
            if let Some(pos) = d.snapshot.shuffle_order.iter().position(|&x| x == cur_u) {
                if pos > 0 {
                    let prev = d.snapshot.shuffle_order[pos - 1];
                    return (prev < d.snapshot.queue.len()).then_some(prev);
                }
            }
            return None;
        }
        if cur > 0 {
            Some((cur - 1) as usize)
        } else {
            None
        }
    }

    fn shuffle_slice<T>(items: &mut [T]) {
        use rand::seq::SliceRandom;
        let mut rng = rand::thread_rng();
        items.shuffle(&mut rng);
    }

    /// Keeps the shuffled order across an insertion of `count` songs at queue index `at`:
    /// right after the current song for Play next, otherwise at the end.
    fn insert_into_shuffle_order(d: &mut PlaybackData, at: usize, count: usize, play_next: bool) {
        let len = d.snapshot.queue.len();
        let cur = d.snapshot.current_index;
        if d.snapshot.shuffle_order.len() + count != len {
            Self::rebuild_shuffle_order_in(d, len, cur);
            return;
        }
        let order = Arc::make_mut(&mut d.snapshot.shuffle_order);
        for index in order.iter_mut() {
            if *index >= at {
                *index += count;
            }
        }
        let slot = match order.iter().position(|&i| i as i32 == cur) {
            Some(pos) if play_next => pos + 1,
            _ => order.len(),
        };
        order.splice(slot..slot, at..at + count);
    }

    fn rebuild_shuffle_order_in(d: &mut PlaybackData, len: usize, current_index: i32) {
        let mut order: Vec<usize> = (0..len).collect();
        Self::shuffle_slice(&mut order);
        if current_index >= 0 && (current_index as usize) < len {
            let cur = current_index as usize;
            order.retain(|&x| x != cur);
            order.insert(0, cur);
        }
        d.snapshot.shuffle_order = Arc::new(order);
    }

    // ---- Endless Radio ----------------------------------------------------

    fn maybe_refill_radio(self: &Arc<Self>) {
        let seed = {
            let mut d = self.data.lock().expect("playback lock poisoned");
            if !d.endless_radio {
                return;
            }
            let remaining = d.snapshot.queue.len() as i32 - d.snapshot.current_index - 1;
            if remaining > 6 {
                return;
            }
            let Some(seed) = d.snapshot.current.clone() else {
                return;
            };
            if seed.is_podcast {
                return;
            }
            if !d.radio_seeds.insert(seed.media_id()) {
                return;
            }
            (seed, d.spotify_radio.clone())
        };
        let (seed, spotify_hook) = seed;
        let this = Arc::clone(self);
        tokio::spawn(async move {
            use crate::integrations::feed::hybrid_ranker::RecommendationMode;
            let mode = RecommendationMode::from_pref(&this.prefs.recommendation_mode());

            let spotify_picks: Vec<PlayableTrack> =
                if matches!(mode, RecommendationMode::Spotify | RecommendationMode::Hybrid) {
                    if let Some(hook) = spotify_hook {
                        hook(seed.clone()).await.unwrap_or_default()
                    } else {
                        Vec::new()
                    }
                } else {
                    Vec::new()
                };

            if mode == RecommendationMode::Spotify && !spotify_picks.is_empty() {
                let cur_queue = this.snapshot().queue;
                let to_add: Vec<PlayableTrack> = spotify_picks
                    .iter()
                    .filter(|t| {
                        !Self::is_disallowed_radio_title(&t.title)
                            && !Self::is_queued(t, &cur_queue)
                    })
                    .take(10)
                    .cloned()
                    .collect();
                if !to_add.is_empty() {
                    this.append_radio(to_add);
                    return;
                }
            }

            let video_id = if !seed.video_id.is_empty() {
                Some(seed.video_id.clone())
            } else {
                this.tube
                    .find_best_match_with_album_or_null(
                        &seed.title,
                        &seed.artist,
                        &seed.album,
                        &HashSet::new(),
                    )
                    .await
                    .map(|m| m.video_id)
            };
            let related = match video_id {
                Some(vid) => this.tube.fetch_related_songs(&vid, 25).await.unwrap_or_default(),
                None => Vec::new(),
            };
            let (cur_queue, seeds) = {
                let d = this.data.lock().expect("playback lock poisoned");
                (d.snapshot.queue.clone(), d.radio_seeds.clone())
            };
            let yt_tracks: Vec<PlayableTrack> = related
                .into_iter()
                .filter(|t| {
                    !Self::is_disallowed_radio_title(&t.title)
                        && !Self::is_radio_duplicate(t, &cur_queue)
                        && !seeds.contains(&t.video_id)
                })
                .map(|t| PlayableTrack {
                    title: t.title,
                    artist: t.artist,
                    album: t.album,
                    artwork_url: t.artwork_url,
                    video_id: t.video_id,
                    is_explicit: t.is_explicit,
                    ..Default::default()
                })
                .collect();

            let fresh = if matches!(mode, RecommendationMode::Hybrid | RecommendationMode::Lastfm) {
                let filtered_spotify: Vec<PlayableTrack> = spotify_picks
                    .into_iter()
                    .filter(|t| {
                        !Self::is_disallowed_radio_title(&t.title)
                            && !Self::is_queued(t, &cur_queue)
                            && !seeds.contains(&t.video_id)
                    })
                    .collect();
                let signals = this.sessions.load_track_behavior_signals(500);
                Self::rank_radio_candidates(
                    mode,
                    filtered_spotify,
                    yt_tracks,
                    &signals,
                    ms_epoch_now() * 1000,
                    10,
                )
            } else {
                yt_tracks.into_iter().take(10).collect()
            };
            this.append_radio(fresh);
        });
    }

    pub(crate) fn rank_radio_candidates(
        mode: crate::integrations::feed::hybrid_ranker::RecommendationMode,
        spotify_picks: Vec<PlayableTrack>,
        yt_tracks: Vec<PlayableTrack>,
        signals: &HashMap<String, crate::integrations::feed::hybrid_ranker::TrackBehaviorSignal>,
        now_ms: i64,
        limit: usize,
    ) -> Vec<PlayableTrack> {
        use crate::integrations::feed::feed_repository::GeneratedTrack;
        use crate::integrations::feed::hybrid_ranker::{
            CandidateTrack, HybridRanker, HybridRankerConfig, RecommendationSource,
        };

        let spotify_connected = !spotify_picks.is_empty();
        let mut by_key: HashMap<String, PlayableTrack> = HashMap::new();
        let mut candidates: Vec<CandidateTrack> = Vec::new();

        for (idx, t) in spotify_picks.into_iter().enumerate() {
            let key = crate::integrations::feed::hybrid_ranker::normalized_track_key(
                &t.title, &t.artist,
            );
            by_key.entry(key).or_insert_with(|| t.clone());
            candidates.push(CandidateTrack::new(
                GeneratedTrack {
                    name: t.title,
                    artist: t.artist,
                    album: t.album,
                    artwork_url: t.artwork_url,
                    video_id: t.video_id,
                    ..Default::default()
                },
                RecommendationSource::Spotify,
                idx,
            ));
        }

        for (idx, t) in yt_tracks.into_iter().enumerate() {
            let key = crate::integrations::feed::hybrid_ranker::normalized_track_key(
                &t.title, &t.artist,
            );
            by_key
                .entry(key)
                .and_modify(|existing| {
                    if existing.video_id.is_empty() && !t.video_id.is_empty() {
                        existing.video_id = t.video_id.clone();
                    }
                    if existing.artwork_url.is_empty() && !t.artwork_url.is_empty() {
                        existing.artwork_url = t.artwork_url.clone();
                    }
                })
                .or_insert_with(|| t.clone());
            candidates.push(CandidateTrack::new(
                GeneratedTrack {
                    name: t.title,
                    artist: t.artist,
                    album: t.album,
                    artwork_url: t.artwork_url,
                    video_id: t.video_id,
                    ..Default::default()
                },
                RecommendationSource::YouTubeMusic,
                idx,
            ));
        }

        let ranker = HybridRanker::new(HybridRankerConfig {
            mode,
            spotify_connected,
            lastfm_connected: false,
            now_ms,
            ..Default::default()
        });

        ranker
            .rank(&candidates, signals, limit)
            .into_iter()
            .filter_map(|r| by_key.remove(&r.normalized_key))
            .collect()
    }

    fn append_radio(&self, fresh: Vec<PlayableTrack>) {
        if fresh.is_empty() {
            return;
        }
        {
            let mut d = self.data.lock().expect("playback lock poisoned");
            let (at, count) = (d.snapshot.queue.len(), fresh.len());
            d.snapshot.queue_mut().extend(fresh);
            Self::insert_into_shuffle_order(&mut d, at, count, false);
        }
        self.emit_snapshot(self.snapshot());
        self.schedule_persist();
    }

    pub fn is_queued(t: &PlayableTrack, queue: &[PlayableTrack]) -> bool {
        let primary = |a: &str| {
            primary_artist_split_regex()
                .split(a)
                .next()
                .unwrap_or("")
                .to_lowercase()
        };
        let title = InnerTubeMusicApi::base_title(&t.title);
        let artist = primary(&t.artist);
        queue.iter().any(|q| {
            primary(&q.artist) == artist && InnerTubeMusicApi::base_title(&q.title) == title
        })
    }

    pub fn is_disallowed_radio_title(title: &str) -> bool {
        let t = title.to_lowercase();
        t.contains("mashup")
            || t.contains("jukebox")
            || t.contains("megamix")
            || t.contains("nonstop")
            || t.contains("all songs")
            || t.contains("compilation")
    }

    pub fn is_radio_duplicate(t: &YouTubeMusicTrack, queue: &[PlayableTrack]) -> bool {
        let key = format!("{}|{}", t.title.to_lowercase(), t.artist.to_lowercase());
        let base = InnerTubeMusicApi::base_title(&t.title);
        for q in queue {
            if q.queue_key() == key {
                return true;
            }
            if InnerTubeMusicApi::similarity(&InnerTubeMusicApi::base_title(&q.title), &base) < 85
            {
                continue;
            }
            let qa = q.artist.to_lowercase();
            let ta = t.artist.to_lowercase();
            if !qa.is_empty()
                && !ta.is_empty()
                && (qa.contains(&ta)
                    || ta.contains(&qa)
                    || InnerTubeMusicApi::similarity(&qa, &ta) >= 50)
            {
                return true;
            }
        }
        false
    }

    // ---- Scrobbling & YT Watch History ------------------------------------

    fn on_playing_changed(&self, playing: bool) {
        let send_np = {
            let mut d = self.data.lock().expect("playback lock poisoned");
            d.last_tick = if playing { Some(Instant::now()) } else { None };
            if playing && !d.now_playing_sent {
                d.snapshot.current.clone()
            } else {
                None
            }
        };
        if !playing {
            self.schedule_persist();
        } else if let Some(track) = send_np {
            self.send_now_playing(&track);
        }
    }

    fn scrobble_threshold_secs(duration_sec: i64, percent: i64) -> f64 {
        let p = percent.clamp(0, 90);
        if p == 0 {
            return 0.0;
        }
        if duration_sec > 0 {
            let min_floor = if p < 25 { 1 } else { 30 };
            ((duration_sec as f64 * p as f64 / 100.0).round() as i64).clamp(min_floor, 240) as f64
        } else if p < 25 {
            ((30.0 * p as f64 / 25.0).round() as i64).clamp(1, 29) as f64
        } else {
            30.0
        }
    }

    fn begin_scrobble_window(self: &Arc<Self>, track: &PlayableTrack) {
        let known_dur_ms = {
            let d = self.data.lock().expect("playback lock poisoned");
            if !track.duration().is_zero() {
                track.duration().as_millis() as i64
            } else if d
                .snapshot
                .current
                .as_ref()
                .is_some_and(|c| c.queue_key() == track.queue_key())
            {
                d.snapshot.duration_ms as i64
            } else {
                0
            }
        };
        let instant = self.prefs.scrobble_percent().clamp(0, 90) == 0;
        if instant {
            self.sessions.record_local_play(
                &track.title,
                &track.artist,
                &track.album,
                known_dur_ms,
                &track.artwork_url,
            );
        }
        self.flush_scrobble(false);
        {
            let mut d = self.data.lock().expect("playback lock poisoned");
            d.scrobble_track = Some(track.clone());
            d.scrobble_duration_sec = known_dur_ms / 1000;
            d.local_history_dur_ms = known_dur_ms;
            d.scrobble_start_epoch = ms_epoch_now();
            d.accumulated_seconds = 0.0;
            d.scrobbled_this_window = false;
            d.local_recorded_this_window = instant;
            d.yt_history_pushed = false;
            d.now_playing_sent = false;
            d.last_tick = Some(Instant::now());
        }
        self.send_now_playing(track);
    }

    fn send_now_playing(&self, track: &PlayableTrack) {
        if let Ok(mut d) = self.data.lock() {
            d.now_playing_sent = true;
        }
        let scrobbler = Arc::clone(&self.scrobbler);
        let artist = track.artist.clone();
        let title = track.title.clone();
        let album = track.album.clone();
        tokio::spawn(async move {
            let _ = scrobbler.update_now_playing(&artist, &title, &album).await;
        });
    }

    pub fn tick_scrobble(self: &Arc<Self>, _position: Duration) {
        let percent = self.prefs.scrobble_percent().clamp(0, 90);
        let (history_ping, local_ping, scrobble_ping) = {
            let mut d = self.data.lock().expect("playback lock poisoned");
            let now = Instant::now();
            if let Some(last) = d.last_tick {
                if d.snapshot.is_playing {
                    d.accumulated_seconds += now.duration_since(last).as_secs_f64();
                }
            }
            d.last_tick = Some(now);

            let duration_sec = if d.scrobble_duration_sec > 0 {
                d.scrobble_duration_sec
            } else {
                d.snapshot.duration().as_secs() as i64
            };
            let threshold = Self::scrobble_threshold_secs(duration_sec, percent);

            // YouTube Music watch history uses `0s` when threshold is `0%`, else caps at 30s so
            // short listens still sync when threshold is higher.
            let mut history_ping = None;
            let yt_threshold = if percent == 0 { 0.0 } else { threshold.min(30.0) };
            if d.scrobble_start_epoch != 0
                && !d.yt_history_pushed
                && d.snapshot.is_playing
                && d.accumulated_seconds >= yt_threshold
            {
                let vid = d.scrobble_track.as_ref().map(|t| t.video_id.clone()).unwrap_or_default();
                if !vid.is_empty() {
                    d.yt_history_pushed = true;
                    let dur = if d.scrobble_duration_sec > 0 {
                        d.scrobble_duration_sec as u64
                    } else {
                        d.snapshot.duration().as_secs()
                    };
                    history_ping = Some((vid, d.accumulated_seconds as u64, dur));
                }
            }

            let mut local_ping = None;
            let mut scrobble_ping = None;
            if d.scrobble_start_epoch != 0 && d.snapshot.is_playing && d.accumulated_seconds >= threshold {
                if let Some(t) = d.scrobble_track.clone() {
                    if !d.local_recorded_this_window {
                        d.local_recorded_this_window = true;
                        let dur_ms = if d.local_history_dur_ms > 0 {
                            d.local_history_dur_ms
                        } else if !t.duration().is_zero() {
                            t.duration().as_millis() as i64
                        } else {
                            d.snapshot.duration_ms as i64
                        };
                        local_ping = Some((t.clone(), dur_ms));
                    }
                    if !d.scrobbled_this_window {
                        d.scrobbled_this_window = true;
                        scrobble_ping = Some((t, d.scrobble_start_epoch));
                    }
                }
            }
            (history_ping, local_ping, scrobble_ping)
        };

        if let Some((t, dur_ms)) = local_ping {
            self.sessions.record_local_play(
                &t.title,
                &t.artist,
                &t.album,
                dur_ms,
                &t.artwork_url,
            );
        }

        // shortcut: one attempt per play, no retry (Desktop retried once at flush); tracks without a YouTube id are skipped.
        if let Some((vid, watched, dur)) = history_ping {
            if self.prefs.raw_prefs().get_bool("lw_sync_yt_history").unwrap_or(true) {
                let tube = Arc::clone(&self.tube);
                tokio::spawn(async move {
                    let ok = tube.record_watch_history(&vid, watched, dur).await;
                    crate::audio::play_diag::PlayDiag::log(&format!("yt history {vid}: {}", if ok { "filed" } else { "failed" }));
                });
            }
        }

        if let Some((t, epoch)) = scrobble_ping {
            let scrobbler = Arc::clone(&self.scrobbler);
            let artist = t.artist.clone();
            let title = t.title.clone();
            let album = t.album.clone();
            tokio::spawn(async move {
                let _ = scrobbler.scrobble(&artist, &title, &album, epoch).await;
            });
        }
    }

    pub fn flush_scrobble(self: &Arc<Self>, completed: bool) {
        let percent = self.prefs.scrobble_percent().clamp(0, 90);
        let (local_ping, scrobble_ping, behavior_signal) = {
            let mut d = self.data.lock().expect("playback lock poisoned");
            let Some(track) = d.scrobble_track.clone().or_else(|| d.snapshot.current.clone())
            else {
                return;
            };
            if d.scrobble_start_epoch == 0 {
                return;
            }
            let duration_sec = if d.scrobble_duration_sec > 0 {
                d.scrobble_duration_sec
            } else {
                d.snapshot.duration().as_secs() as i64
            };
            let threshold = Self::scrobble_threshold_secs(duration_sec, percent);
            let has_started_playback =
                d.accumulated_seconds > 0.0 || d.snapshot.position_ms > 0 || completed;
            let played_ms = ((d.accumulated_seconds * 1000.0) as i64)
                .max(d.snapshot.position_ms as i64);
            let played_enough = if threshold == 0.0 {
                has_started_playback
            } else {
                d.accumulated_seconds >= threshold
            };

            let behavior_signal = if completed || played_enough {
                let norm_key = crate::integrations::feed::hybrid_ranker::normalized_track_key(
                    &track.title,
                    &track.artist,
                );
                let is_replay = d.last_completed_track_key.as_deref() == Some(norm_key.as_str());
                d.last_completed_track_key = Some(norm_key);
                Some((track.title.clone(), track.artist.clone(), Some(is_replay), played_ms))
            } else if has_started_playback {
                Some((track.title.clone(), track.artist.clone(), None, played_ms))
            } else {
                None
            };

            let local_ping = if played_enough && !d.local_recorded_this_window {
                let dur_ms = if d.local_history_dur_ms > 0 {
                    d.local_history_dur_ms
                } else if !track.duration().is_zero() {
                    track.duration().as_millis() as i64
                } else {
                    d.snapshot.duration_ms as i64
                };
                Some((track.clone(), dur_ms))
            } else {
                None
            };
            let scrobble_ping = if played_enough && !d.scrobbled_this_window {
                Some((track, d.scrobble_start_epoch))
            } else {
                None
            };

            d.scrobble_start_epoch = 0;
            d.accumulated_seconds = 0.0;
            d.scrobble_track = None;
            d.scrobble_duration_sec = 0;
            d.local_history_dur_ms = 0;
            d.scrobbled_this_window = false;
            d.local_recorded_this_window = false;
            (local_ping, scrobble_ping, behavior_signal)
        };

        if let Some((title, artist, completion_replay, played_ms)) = behavior_signal {
            match completion_replay {
                Some(is_replay) => {
                    self.sessions
                        .record_track_completion(&title, &artist, is_replay, 0);
                }
                None => {
                    self.sessions
                        .record_track_early_skip(&title, &artist, played_ms, 0);
                }
            }
        }

        if let Some((track, dur_ms)) = local_ping {
            self.sessions.record_local_play(
                &track.title,
                &track.artist,
                &track.album,
                dur_ms,
                &track.artwork_url,
            );
        }

        if let Some((track, epoch)) = scrobble_ping {
            let scrobbler = Arc::clone(&self.scrobbler);
            let artist = track.artist.clone();
            let title = track.title.clone();
            let album = track.album.clone();
            tokio::spawn(async move {
                let _ = scrobbler.scrobble(&artist, &title, &album, epoch).await;
            });
        }
    }

    // ---- Session Persistence ----------------------------------------------

    fn schedule_persist(&self) {
        let should_throttle = {
            let mut d = self.data.lock().expect("playback lock poisoned");
            let now = Instant::now();
            if d.last_persist
                .is_some_and(|t| now.duration_since(t) < Duration::from_secs(2))
            {
                true
            } else {
                d.last_persist = Some(now);
                false
            }
        };
        if !should_throttle {
            self.persist_now();
            return;
        }
        let weak = self.data.lock().ok().and_then(|d| {
            let _ = &d.snapshot;
            Some(())
        });
        let _ = weak;
        // Best-effort deferred flush is skipped if called outside an active service handle,
        // otherwise persist_now runs immediately on the next non-throttled mutation.
    }

    pub fn persist_now(&self) {
        let payload = {
            let d = self.data.lock().expect("playback lock poisoned");
            if d.snapshot.queue.is_empty() || d.snapshot.current_index < 0 {
                return;
            }
            let len = d.snapshot.queue.len();
            let cur = d.snapshot.current_index as usize;
            let start = cur.saturating_sub(50).min(len);
            let end = (start + 200).min(len);
            let slice: Vec<Value> = d.snapshot.queue[start..end]
                .iter()
                .filter_map(|t| serde_json::to_value(t).ok())
                .collect();
            let mut map = Map::new();
            map.insert("version".into(), Value::from(2));
            map.insert("queue".into(), Value::Array(slice));
            map.insert("currentIndex".into(), Value::from((cur - start) as i64));
            map.insert(
                "positionMs".into(),
                Value::from(d.snapshot.position_ms as i64),
            );
            map.insert(
                "sourceLabel".into(),
                Value::from(d.snapshot.source_label.as_str()),
            );
            map.insert("endless".into(), Value::from(d.endless_radio));
            map.insert("shuffle".into(), Value::from(d.snapshot.shuffle_enabled));
            let repeat_idx = match d.snapshot.repeat_mode {
                RepeatMode::Off => 0,
                RepeatMode::All => 1,
                RepeatMode::One => 2,
            };
            map.insert("repeat".into(), Value::from(repeat_idx));
            map.insert("volume".into(), Value::from(d.snapshot.volume));
            map.insert("speed".into(), Value::from(d.snapshot.speed));
            map.insert("pitch".into(), Value::from(d.snapshot.pitch));
            map
        };
        self.sessions.save(&payload);
    }

    pub async fn restore_session(&self) {
        let data = self.sessions.load();
        let Some(queue_arr) = data.get("queue").and_then(|v| v.as_array()) else {
            return;
        };
        if queue_arr.is_empty() {
            return;
        }
        let queue: Vec<PlayableTrack> = queue_arr
            .iter()
            .filter_map(|v| serde_json::from_value::<PlayableTrack>(v.clone()).ok())
            .filter(|t| !t.title.is_empty())
            .collect();
        if queue.is_empty() {
            return;
        }
        let index = (data
            .get("currentIndex")
            .and_then(|v| v.as_i64())
            .unwrap_or(0)
            .max(0) as usize)
            .min(queue.len() - 1);
        let endless = data.get("endless").and_then(|v| v.as_bool()) == Some(true);
        let shuffle = data.get("shuffle").and_then(|v| v.as_bool()) == Some(true);
        let repeat_idx = data.get("repeat").and_then(|v| v.as_i64()).unwrap_or(0);
        let repeat_mode = match repeat_idx {
            1 => RepeatMode::All,
            2 => RepeatMode::One,
            _ => RepeatMode::Off,
        };
        let volume = data
            .get("volume")
            .and_then(|v| v.as_f64())
            .unwrap_or(1.0)
            .clamp(0.0, 1.0);
        let speed = data
            .get("speed")
            .and_then(|v| v.as_f64())
            .unwrap_or(1.0)
            .clamp(0.5, 2.0);
        let pitch = data
            .get("pitch")
            .and_then(|v| v.as_f64())
            .unwrap_or(1.0)
            .clamp(0.5, 1.5);
        let pos_ms = data
            .get("positionMs")
            .and_then(|v| v.as_i64())
            .unwrap_or(0)
            .clamp(0, i32::MAX as i64) as u64;
        let source_label = data
            .get("sourceLabel")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        {
            let mut d = self.data.lock().expect("playback lock poisoned");
            d.endless_radio = endless;
            let len = queue.len();
            Self::rebuild_shuffle_order_in(&mut d, len, index as i32);
            d.snapshot.set_queue(queue.clone());
            d.snapshot.current_index = index as i32;
            d.snapshot.current = Some(queue[index].clone());
            d.snapshot.source_label = source_label;
            d.snapshot.shuffle_enabled = shuffle;
            d.snapshot.repeat_mode = repeat_mode;
            d.snapshot.volume = volume;
            d.snapshot.speed = speed;
            d.snapshot.pitch = pitch;
            d.snapshot.position_ms = pos_ms;
        }
        self.emit_snapshot(self.snapshot());
    }
}

// ---- OutputController & MPRIS Trait Implementations -----------------------

impl PlaybackOutputSink for PlaybackService {
    fn processing_blocks_exclusive(&self) -> bool {
        PlaybackService::processing_blocks_exclusive(self)
    }

    fn exclusive_applied(&self) -> bool {
        self.data
            .lock()
            .map(|d| d.exclusive_applied)
            .unwrap_or(false)
    }

    fn wasapi_error(&self) -> Option<String> {
        self.data
            .lock()
            .ok()
            .and_then(|d| d.wasapi_error.clone())
    }

    fn snapshot(&self) -> PlayerSnapshot {
        PlaybackService::snapshot(self)
    }

    fn configure_wasapi<'a>(
        &'a self,
        _exclusive: bool,
        _mpv_device: &'a str,
        _lock_software_volume: bool,
        _output_format: Option<PcmFormat>,
    ) -> crate::audio::wasapi_engine::BoxFuture<'a, ()> {
        // Callers holding Arc<PlaybackService> can invoke PlaybackService::configure_wasapi directly;
        // see wrapper impl below for Arc<PlaybackService>.
        Box::pin(async {})
    }

    fn set_volume<'a>(
        &'a self,
        volume: f64,
        software: bool,
    ) -> crate::audio::wasapi_engine::BoxFuture<'a, ()> {
        Box::pin(async move {
            PlaybackService::set_volume(self, volume, software).await;
        })
    }

    fn unlock_software_volume(&self) -> crate::audio::wasapi_engine::BoxFuture<'_, ()> {
        Box::pin(async move {
            PlaybackService::unlock_software_volume(self).await;
        })
    }

    fn pause(&self) -> crate::audio::wasapi_engine::BoxFuture<'_, ()> {
        Box::pin(async move {
            PlaybackService::pause(self).await;
        })
    }
}

/// Parses mpv's `audio-device-list` (JSON array of `{name, description}`),
/// leaving out `auto`.
fn parse_mpv_audio_devices(json: &str) -> Vec<DacDevice> {
    super::platform_devices::parse_mpv_audio_devices(json)
}

/// Wrapper providing full `Arc<PlaybackService>` capability (including `ensure_player`
/// inside `configure_wasapi`) as a `PlaybackOutputSink` for [`AudioOutputController`].
pub struct PlaybackServiceOutputSink {
    pub service: Arc<PlaybackService>,
}

impl PlaybackServiceOutputSink {
    pub fn new(service: Arc<PlaybackService>) -> Self {
        Self { service }
    }
}

impl PlaybackOutputSink for PlaybackServiceOutputSink {
    fn processing_blocks_exclusive(&self) -> bool {
        self.service.processing_blocks_exclusive()
    }

    fn exclusive_applied(&self) -> bool {
        self.service
            .data
            .lock()
            .map(|d| d.exclusive_applied)
            .unwrap_or(false)
    }

    fn wasapi_error(&self) -> Option<String> {
        self.service
            .data
            .lock()
            .ok()
            .and_then(|d| d.wasapi_error.clone())
    }

    fn snapshot(&self) -> PlayerSnapshot {
        self.service.snapshot()
    }

    fn configure_wasapi<'a>(
        &'a self,
        exclusive: bool,
        mpv_device: &'a str,
        lock_software_volume: bool,
        output_format: Option<PcmFormat>,
    ) -> crate::audio::wasapi_engine::BoxFuture<'a, ()> {
        Box::pin(async move {
            self.service
                .configure_wasapi(exclusive, mpv_device, lock_software_volume, output_format)
                .await;
        })
    }

    fn set_volume<'a>(
        &'a self,
        volume: f64,
        software: bool,
    ) -> crate::audio::wasapi_engine::BoxFuture<'a, ()> {
        Box::pin(async move {
            self.service.set_volume(volume, software).await;
        })
    }

    fn unlock_software_volume(&self) -> crate::audio::wasapi_engine::BoxFuture<'_, ()> {
        Box::pin(async move {
            self.service.unlock_software_volume().await;
        })
    }

    fn pause(&self) -> crate::audio::wasapi_engine::BoxFuture<'_, ()> {
        Box::pin(async move {
            self.service.pause().await;
        })
    }

    fn mpv_audio_devices(&self) -> Vec<DacDevice> {
        let player = self.service.data.lock().ok().and_then(|d| d.player.clone());
        let json = player.and_then(|p| p.get_property("audio-device-list"));
        super::platform_devices::probe_platform_devices(json.as_deref())
    }
}

/// Wrapper connecting [`MprisService`] to an `Arc<PlaybackService>`.
pub struct PlaybackServiceMprisHandler {
    pub service: Arc<PlaybackService>,
    pub on_raise: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl MprisControlHandler for PlaybackServiceMprisHandler {
    fn handle(&self, action: MprisAction) {
        if matches!(action, MprisAction::Raise) {
            if let Some(ref cb) = self.on_raise {
                cb();
            }
            return;
        }
        let svc = Arc::clone(&self.service);
        tokio::spawn(async move {
            match action {
                MprisAction::Next => svc.next().await,
                MprisAction::Previous => svc.previous().await,
                MprisAction::Pause | MprisAction::Stop => svc.pause().await,
                MprisAction::PlayPause => svc.toggle().await,
                MprisAction::Play => svc.play_resume().await,
                MprisAction::SeekTo(pos) => svc.seek(pos).await,
                MprisAction::SetVolume(vol) => svc.set_volume(vol, true).await,
                MprisAction::ToggleShuffle => svc.toggle_shuffle().await,
                MprisAction::CycleRepeat => svc.cycle_repeat().await,
                MprisAction::SetSpeed(rate) => svc.set_speed(rate).await,
                MprisAction::Raise => {}
            }
        });
    }

    fn live_repeat_mode(&self) -> RepeatMode {
        self.service.snapshot().repeat_mode
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::integrations::lastfm::lastfm_api::LastFmApiService;
    use crate::integrations::lastfm::rate_guard::LastFmRateGuard;

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    #[cfg_attr(target_os = "linux", ignore = "requires staged portable libmpv; run after prepare-libmpv-linux.sh")]
    #[test]
    fn bundled_libmpv_loads_with_its_dependencies() {
        #[cfg(target_os = "windows")]
        let filename = "libmpv-2.dll";
        #[cfg(target_os = "linux")]
        let filename = "libmpv.so";
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("resources/libmpv").join(filename);
        let library = load_libmpv_path(&path).expect("load bundled libmpv library");
        unsafe {
            library.get::<FnMpvCreate>(b"mpv_create\0").expect("mpv_create export");
            library.get::<FnMpvInitialize>(b"mpv_initialize\0").expect("mpv_initialize export");
            library.get::<FnMpvCommand>(b"mpv_command\0").expect("mpv_command export");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn system_libmpv_loads_with_its_dependencies() {
        let library = load_libmpv_once().expect("install system libmpv to run Linux audio tests");
        unsafe {
            library.get::<FnMpvCreate>(b"mpv_create\0").expect("mpv_create export");
            library.get::<FnMpvInitialize>(b"mpv_initialize\0").expect("mpv_initialize export");
            library.get::<FnMpvCommand>(b"mpv_command\0").expect("mpv_command export");
        }
    }

    #[derive(Default)]
    struct FakeDeckState {
        props: HashMap<String, String>,
        commands: Vec<Vec<String>>,
        opened_urls: Vec<String>,
        stopped_count: usize,
        disposed: bool,
    }

    struct FakeMpvDeck {
        id: u64,
        state: Mutex<DeckState>,
        inner: Mutex<FakeDeckState>,
        tx: mpsc::UnboundedSender<DeckEvent>,
        rx: Mutex<Option<mpsc::UnboundedReceiver<DeckEvent>>>,
    }

    impl FakeMpvDeck {
        fn new(initial_af: String) -> Arc<Self> {
            let (tx, rx) = mpsc::unbounded_channel();
            let mut props = HashMap::new();
            if !initial_af.is_empty() {
                props.insert("af".into(), initial_af);
            }
            Arc::new(Self {
                id: NEXT_DECK_ID.fetch_add(1, Ordering::Relaxed),
                state: Mutex::new(DeckState {
                    volume: 100.0,
                    rate: 1.0,
                    ..Default::default()
                }),
                inner: Mutex::new(FakeDeckState {
                    props,
                    ..Default::default()
                }),
                tx,
                rx: Mutex::new(Some(rx)),
            })
        }

        fn emit(&self, ev: DeckEvent) {
            let _ = self.tx.send(ev);
        }
    }

    impl MpvDeck for FakeMpvDeck {
        fn id(&self) -> u64 {
            self.id
        }
        fn state(&self) -> DeckState {
            *self.state.lock().unwrap()
        }
        fn set_property(&self, name: &str, value: &str) -> Result<(), String> {
            self.inner
                .lock()
                .unwrap()
                .props
                .insert(name.into(), value.into());
            Ok(())
        }
        fn get_property(&self, name: &str) -> Option<String> {
            self.inner.lock().unwrap().props.get(name).cloned()
        }
        fn command(&self, args: &[&str]) -> Result<(), String> {
            self.inner
                .lock()
                .unwrap()
                .commands
                .push(args.iter().map(|s| s.to_string()).collect());
            Ok(())
        }
        fn open(
            &self,
            url: &str,
            _headers: &HashMap<String, String>,
            _start: Option<Duration>,
            play: bool,
        ) -> Result<(), String> {
            self.inner.lock().unwrap().opened_urls.push(url.into());
            {
                let mut st = self.state.lock().unwrap();
                st.playing = play;
                st.duration = Duration::from_secs(180);
            }
            self.emit(DeckEvent::Playing(play));
            self.emit(DeckEvent::DurationChanged(Duration::from_secs(180)));
            Ok(())
        }
        fn play(&self) -> Result<(), String> {
            self.state.lock().unwrap().playing = true;
            self.emit(DeckEvent::Playing(true));
            Ok(())
        }
        fn pause(&self) -> Result<(), String> {
            self.state.lock().unwrap().playing = false;
            self.emit(DeckEvent::Playing(false));
            Ok(())
        }
        fn play_or_pause(&self) -> Result<(), String> {
            let now = {
                let mut st = self.state.lock().unwrap();
                st.playing = !st.playing;
                st.playing
            };
            self.emit(DeckEvent::Playing(now));
            Ok(())
        }
        fn stop(&self) -> Result<(), String> {
            self.inner.lock().unwrap().stopped_count += 1;
            self.state.lock().unwrap().playing = false;
            Ok(())
        }
        fn seek(&self, position: Duration) -> Result<(), String> {
            self.state.lock().unwrap().position = position;
            Ok(())
        }
        fn set_volume(&self, volume: f64) -> Result<(), String> {
            self.state.lock().unwrap().volume = volume.clamp(0.0, 100.0);
            Ok(())
        }
        fn set_rate(&self, rate: f64) -> Result<(), String> {
            self.state.lock().unwrap().rate = rate;
            Ok(())
        }
        fn set_audio_device(&self, device: &str) -> Result<(), String> {
            self.set_property("audio-device", device)
        }
        fn subscribe_events(&self) -> Option<mpsc::UnboundedReceiver<DeckEvent>> {
            self.rx.lock().unwrap().take()
        }
        fn dispose(&self) {
            self.inner.lock().unwrap().disposed = true;
        }
    }

    struct FakeFactory {
        decks: Mutex<Vec<Arc<FakeMpvDeck>>>,
        error: Mutex<Option<String>>,
    }

    impl FakeFactory {
        fn new() -> Self {
            Self {
                decks: Mutex::new(Vec::new()),
                error: Mutex::new(None),
            }
        }
    }

    impl MpvDeckFactory for FakeFactory {
        fn create(&self, config: DeckConfig) -> Result<Arc<dyn MpvDeck>, String> {
            if let Some(error) = self.error.lock().unwrap().clone() {
                return Err(error);
            }
            let d = FakeMpvDeck::new(config.initial_af);
            self.decks.lock().unwrap().push(Arc::clone(&d));
            Ok(d)
        }
    }

    fn test_service() -> (Arc<PlaybackService>, Arc<FakeFactory>, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "lw_playback_test_{}_{}",
            std::process::id(),
            NEXT_DECK_ID.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::create_dir_all(&dir);
        let db = Arc::new(AppDatabase::open(&dir));
        let prefs = Arc::new(Prefs::load(&dir));
        let tube = Arc::new(InnerTubeMusicApi::with_defaults().expect("tube"));
        let lastfm_api = Arc::new(LastFmApiService::new(Arc::new(LastFmRateGuard::new())));
        let scrobbler = Arc::new(ScrobbleRepository::new(lastfm_api, Arc::clone(&prefs), None));
        let downloads = Arc::new(DownloadManager::new(
            Arc::clone(&db),
            Arc::clone(&prefs),
            dir.clone(),
        ));
        let artwork = Arc::new(OfficialArtworkService::new(None, Some(Arc::clone(&db))));
        let factory = Arc::new(FakeFactory::new());
        let svc = PlaybackService::with_deck_factory(
            tube,
            Arc::new(NoopLosslessBackend),
            scrobbler,
            downloads,
            PrefsHandle::new(prefs),
            SessionStore::new(db),
            artwork,
            None,
            factory.clone(),
        );
        (svc, factory, dir)
    }

    #[tokio::test]
    async fn player_initialization_failure_remains_visible_after_playback_requests() {
        let (svc, factory, _) = test_service();
        let error = "could not load libmpv shared library";
        *factory.error.lock().unwrap() = Some(error.into());

        svc.play_queue(
            vec![PlayableTrack::new("Track", "Artist")],
            0,
            "Test",
            false,
            false,
        )
        .await;

        let snap = svc.snapshot();
        assert_eq!(snap.error.as_deref(), Some(error));
        assert!(!snap.is_buffering);
        assert!(!snap.is_playing);
        assert!(snap.queue.is_empty(), "failed initialization must stop queue resolution");

        svc.play_resume().await;
        svc.toggle().await;
        assert_eq!(svc.snapshot().error.as_deref(), Some(error));
        assert!(factory.decks.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn gapless_queues_next_track_and_takes_over_without_reloading() {
        let (svc, factory, dir) = test_service();
        svc.prefs.raw_prefs().set_crossfade(false, None);
        svc.prefs.raw_prefs().set_auto_mix_enabled(false);
        svc.prefs.raw_prefs().set_loudness_mode("off");
        let file1 = dir.join("gap1.flac");
        let file2 = dir.join("gap2.flac");
        std::fs::write(&file1, b"fLaCmock").unwrap();
        std::fs::write(&file2, b"fLaCmock").unwrap();
        let mut t1 = PlayableTrack::new("Gap One", "Artist");
        t1.playback_url = file1.to_string_lossy().into_owned();
        let mut t2 = PlayableTrack::new("Gap Two", "Artist");
        t2.playback_url = file2.to_string_lossy().into_owned();
        svc.play_queue(vec![t1, t2], 0, "Gapless Test", false, false)
            .await;
        let deck = factory.decks.lock().unwrap().last().cloned().unwrap();
        {
            let mut d = svc.data.lock().unwrap();
            d.resolving = false;
            d.snapshot.duration_ms = 180_000;
        }

        // Too early: nothing queued.
        svc.maybe_queue_gapless(Duration::from_secs(60));
        assert!(svc.data.lock().unwrap().gapless_next.is_none());

        svc.maybe_queue_gapless(Duration::from_secs(170));
        let appended = deck.inner.lock().unwrap().commands.iter().any(|c| {
            c.first().map(String::as_str) == Some("loadfile")
                && c.get(2).map(String::as_str) == Some("append")
                && c.get(3).is_some_and(|o| o.contains("start=none"))
        });
        assert!(appended, "next track appended to mpv's playlist");
        assert!(svc.data.lock().unwrap().gapless_next.is_some());

        // mpv has rolled into the queued file.
        deck.inner
            .lock()
            .unwrap()
            .props
            .insert("playlist-count".into(), "2".into());
        let opens_before = deck.inner.lock().unwrap().opened_urls.len();
        assert!(svc.advance_gapless());
        let snap = svc.snapshot();
        assert_eq!(snap.current_index, 1);
        assert_eq!(snap.current.as_ref().map(|t| t.title.as_str()), Some("Gap Two"));
        assert!(snap.is_playing);
        assert_eq!(deck.inner.lock().unwrap().opened_urls.len(), opens_before, "no reload");
        assert!(svc.data.lock().unwrap().gapless_next.is_none());

        // Nothing queued any more: the normal open path takes over.
        assert!(!svc.advance_gapless());

        svc.dispose_player().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mpv_audio_device_list_becomes_devices() {
        let json = r#"[{"name":"auto","description":"Autoselect device"},
            {"name":"coreaudio/AppleUSBAudioEngine:DAC","description":"USB DAC"},
            {"name":"pipewire/alsa_output.hdmi","description":""}]"#;
        let devices = parse_mpv_audio_devices(json);
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0].id, "coreaudio/AppleUSBAudioEngine:DAC");
        assert_eq!(devices[0].name, "USB DAC");
        assert_eq!(devices[0].mpv_device_name(), "coreaudio/AppleUSBAudioEngine:DAC");
        assert_eq!(devices[1].name, "pipewire/alsa_output.hdmi");
        assert!(parse_mpv_audio_devices("not json").is_empty());
    }

    #[test]
    fn mpv_option_quoting_and_local_urls() {
        assert_eq!(mpv_quote("a: 1,b: 2"), "%9%a: 1,b: 2");
        assert_eq!(mpv_quote(""), "%0%");
        assert_eq!(mpv_play_url("https://x/y.m4a?a=1"), "https://x/y.m4a?a=1");
        assert!(mpv_play_url(&std::env::temp_dir().join("a b.flac").to_string_lossy())
            .starts_with("file:"));
    }

    #[tokio::test]
    async fn plays_local_queue_persists_and_restores_session() {
        let (svc, factory, dir) = test_service();
        let file1 = dir.join("song1.flac");
        let file2 = dir.join("song2.mp3");
        std::fs::write(&file1, b"fLaCmock").unwrap();
        std::fs::write(&file2, b"ID3mock").unwrap();

        let mut t1 = PlayableTrack::new("Track One", "Artist A");
        t1.playback_url = file1.to_string_lossy().into_owned();
        t1.album = "Album 1".into();
        let mut t2 = PlayableTrack::new("Track Two", "Artist B");
        t2.playback_url = file2.to_string_lossy().into_owned();
        t2.album = "Album 2".into();

        svc.play_queue(vec![t1, t2], 0, "Local Test", false, false)
            .await;

        let snap = svc.snapshot();
        assert_eq!(snap.current_index, 0);
        assert_eq!(snap.queue.len(), 2);
        assert_eq!(
            snap.stream.as_ref().map(|s| s.is_lossless),
            Some(true),
            "expected local flac stream"
        );
        assert!(!factory.decks.lock().unwrap().is_empty());

        svc.set_volume(0.3, true).await;
        svc.set_speed(1.25).await;
        svc.seek(Duration::from_secs(42)).await;
        svc.persist_now();

        let (svc2, _, _) = {
            let db2 = Arc::new(AppDatabase::open(&dir));
            let prefs2 = Arc::new(Prefs::load(&dir));
            let tube2 = Arc::new(InnerTubeMusicApi::with_defaults().expect("tube"));
            let lastfm_api2 = Arc::new(LastFmApiService::new(Arc::new(LastFmRateGuard::new())));
            let scrobbler2 =
                Arc::new(ScrobbleRepository::new(lastfm_api2, Arc::clone(&prefs2), None));
            let downloads2 = Arc::new(DownloadManager::new(
                Arc::clone(&db2),
                Arc::clone(&prefs2),
                dir.clone(),
            ));
            let artwork2 = Arc::new(OfficialArtworkService::new(None, Some(Arc::clone(&db2))));
            let factory2 = Arc::new(FakeFactory::new());
            (
                PlaybackService::with_deck_factory(
                    tube2,
                    Arc::new(NoopLosslessBackend),
                    scrobbler2,
                    downloads2,
                    PrefsHandle::new(prefs2),
                    SessionStore::new(db2),
                    artwork2,
                    None,
                    factory2.clone(),
                ),
                factory2,
                dir.clone(),
            )
        };
        svc2.restore_session().await;
        let restored = svc2.snapshot();
        assert_eq!(restored.queue.len(), 2);
        assert_eq!(restored.source_label, "Local Test");
        assert!((restored.volume - 0.3).abs() < 1e-6);
        assert!((restored.speed - 1.25).abs() < 1e-6);
        assert_eq!(restored.position_ms, 42_000);

        svc.dispose_player().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn filter_graph_degradation_and_exclusive_processing_checks() {
        let (svc, _factory, dir) = test_service();
        svc.prefs.raw_prefs().set_auto_mix_enabled(true);
        svc.prefs.raw_prefs().set_auto_mix_spectral(true);
        svc.prefs.raw_prefs().set_equalizer_enabled(true);
        assert!(svc.processing_blocks_exclusive());

        svc.set_audio_filter("format=floatp,lavfi=[equalizer=f=100:g=3]".into())
            .await;
        tokio::time::sleep(Duration::from_millis(80)).await;
        {
            let d = svc.data.lock().unwrap();
            assert!(d.current_audio_filter.contains("equalizer=f=100"));
            assert!(d.current_audio_filter.contains("@lwdj"));
        }

        // First rejection disables user chain while keeping @lwdj
        svc.on_filter_graph_error("avfiltergraph: equalizer failed");
        {
            let d = svc.data.lock().unwrap();
            assert!(d.processing_disabled);
            assert!(d.current_audio_filter.contains("@lwdj"));
        }
        // Second rejection disables @lwdj
        svc.on_filter_graph_error("avfiltergraph: lwdj failed");
        {
            let d = svc.data.lock().unwrap();
            assert!(d.dj_eq_broken);
            assert!(d.current_audio_filter.is_empty());
        }

        svc.dispose_player().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn queue_reorder_remove_radio_dedupe_and_shuffle_repeat() {
        let (svc, _, dir) = test_service();
        let tracks = vec![
            PlayableTrack::new("Alpha", "Artist 1"),
            PlayableTrack::new("Beta", "Artist 2"),
            PlayableTrack::new("Gamma", "Artist 3"),
        ];
        {
            let mut d = svc.data.lock().unwrap();
            d.snapshot.set_queue(tracks.clone());
            d.snapshot.current_index = 0;
            d.snapshot.current = Some(tracks[0].clone());
        }

        // Move Beta (1) after Gamma (3) -> [Alpha, Gamma, Beta]
        svc.move_in_queue(1, 3).await;
        let q = svc.snapshot().queue;
        assert_eq!(q[1].title, "Gamma");
        assert_eq!(q[2].title, "Beta");

        svc.cycle_repeat().await;
        assert_eq!(svc.snapshot().repeat_mode, RepeatMode::All);
        svc.cycle_repeat().await;
        assert_eq!(svc.snapshot().repeat_mode, RepeatMode::One);

        assert!(PlaybackService::is_disallowed_radio_title("Best 90s Megamix"));
        assert!(!PlaybackService::is_disallowed_radio_title("Normal Song"));
        let candidate = YouTubeMusicTrack {
            title: "Alpha (Remastered)".into(),
            artist: "Artist 1".into(),
            ..Default::default()
        };
        assert!(PlaybackService::is_radio_duplicate(&candidate, &q));

        svc.dispose_player().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn shuffled_order_survives_queue_edits() {
        let (svc, _, dir) = test_service();
        {
            let mut d = svc.data.lock().unwrap();
            let queue = ["A", "B", "C", "D", "E"].map(|t| PlayableTrack::new(t, "Artist"));
            d.snapshot.current = Some(queue[1].clone());
            d.snapshot.set_queue(queue.to_vec());
            d.snapshot.current_index = 1;
            d.snapshot.shuffle_enabled = true;
            d.snapshot.shuffle_order = Arc::new(vec![3, 1, 4, 0, 2]);
        }
        let played = || {
            let s = svc.snapshot();
            s.shuffle_order.iter().map(|&i| s.queue[i].title.clone()).collect::<String>()
        };
        assert_eq!(played(), "DBEAC");
        svc.play_next(PlayableTrack::new("N", "Artist")).await;
        assert_eq!(played(), "DBNEAC");
        svc.add_to_queue(PlayableTrack::new("Z", "Artist")).await;
        assert_eq!(played(), "DBNEACZ");
        svc.move_in_queue(0, 3).await;
        assert_eq!(played(), "DBNEACZ");
        svc.move_in_shuffle_order(0, 2).await;
        assert_eq!(played(), "DBEANCZ");
        let index = svc.snapshot().queue.iter().position(|t| t.title == "A").unwrap();
        svc.remove_at(index).await;
        assert_eq!(played(), "DBENCZ");
        svc.clear_upcoming().await;
        let s = svc.snapshot();
        assert_eq!(played(), "DB");
        assert_eq!(s.queue.len(), 2);
        assert_eq!(s.queue[s.current_index as usize].title, "B");

        svc.dispose_player().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn zero_scrobble_threshold_records_local_and_fires_immediately_even_on_quick_skip() {
        assert_eq!(PlaybackService::scrobble_threshold_secs(200, 0), 0.0);
        assert_eq!(PlaybackService::scrobble_threshold_secs(0, 0), 0.0);
        assert_eq!(PlaybackService::scrobble_threshold_secs(200, 10), 20.0);
        assert_eq!(PlaybackService::scrobble_threshold_secs(200, 50), 100.0);

        let (svc, _, dir) = test_service();
        // Default scrobble_percent is now 0 (instant).
        assert_eq!(svc.prefs.scrobble_percent(), 0);
        let t1 = PlayableTrack::new("Instant Track", "Artist X");
        svc.begin_scrobble_window(&t1);
        assert_eq!(svc.sessions.db.load_play_log().tracks.len(), 1);

        // Simulate switching to a non-zero threshold (50%): local history waits just like scrobbler.
        svc.prefs.raw_prefs().set_scrobbler(None, None, Some(50));
        let t2 = PlayableTrack::new("Gated Track", "Artist Y");
        svc.begin_scrobble_window(&t2);
        assert_eq!(svc.sessions.db.load_play_log().tracks.len(), 1);
        // Quick skip at 2s should NOT record t2 at 50%.
        {
            let mut d = svc.data.lock().unwrap();
            d.accumulated_seconds = 2.0;
        }
        svc.flush_scrobble(false);
        assert_eq!(svc.sessions.db.load_play_log().tracks.len(), 1);

        svc.dispose_player().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn local_scrobble_threshold_uses_known_track_duration_and_records_once() {
        let (svc, _, dir) = test_service();
        svc.prefs.raw_prefs().set_scrobbler(Some(false), None, Some(50));
        let mut track = PlayableTrack::new("Gated Track", "Artist");
        track.duration_ms = 200_000;
        {
            let mut data = svc.data.lock().unwrap();
            data.snapshot.current = Some(track.clone());
            data.snapshot.is_playing = true;
            data.snapshot.duration_ms = 0;
        }
        svc.begin_scrobble_window(&track);
        assert!(svc.sessions.db.load_play_log().track.is_empty());

        for (seconds, expected_plays) in [(30.0, 0), (99.0, 0), (100.0, 1), (110.0, 1)] {
            {
                let mut data = svc.data.lock().unwrap();
                data.accumulated_seconds = seconds;
                data.last_tick = None;
            }
            svc.tick_scrobble(Duration::from_secs(seconds as u64));
            assert_eq!(svc.sessions.db.load_play_log().track.len(), expected_plays);
        }
        svc.flush_scrobble(false);
        assert_eq!(svc.sessions.db.load_play_log().track.len(), 1);

        svc.dispose_player().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn local_scrobble_threshold_is_respected_on_skip_and_completion() {
        let (svc, _, dir) = test_service();
        svc.prefs.raw_prefs().set_scrobbler(Some(false), None, Some(50));
        let mut track = PlayableTrack::new("Gated Track", "Artist");
        track.duration_ms = 200_000;

        for completed in [false, true] {
            for seconds in [2.0, 30.0, 99.0] {
                svc.begin_scrobble_window(&track);
                svc.data.lock().unwrap().accumulated_seconds = seconds;
                svc.flush_scrobble(completed);
                assert!(svc.sessions.db.load_play_log().track.is_empty());
            }
        }
        svc.begin_scrobble_window(&track);
        svc.data.lock().unwrap().accumulated_seconds = 100.0;
        svc.flush_scrobble(true);
        assert_eq!(svc.sessions.db.load_play_log().track.len(), 1);

        svc.dispose_player().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn phone_queue_edits_keep_the_current_song_and_reject_stale_versions() {
        let (svc, _factory, dir) = test_service();
        let tracks: Vec<_> = ["a", "b", "c"]
            .map(|name| {
                let path = dir.join(format!("{name}.flac"));
                std::fs::write(&path, b"fLaCmock").unwrap();
                let mut track = PlayableTrack::new(name, "Artist");
                track.playback_url = path.to_string_lossy().into_owned();
                track
            })
            .into();
        {
            let mut d = svc.data.lock().unwrap();
            d.snapshot.set_queue(tracks.clone());
            d.snapshot.current_index = 1;
            d.snapshot.current = Some(tracks[1].clone());
        }
        let titles = |svc: &PlaybackService| {
            svc.snapshot().queue.iter().map(|t| t.title.clone()).collect::<Vec<_>>()
        };
        let old = svc.snapshot().queue_version;

        // Reorder and insert: "b" keeps playing at its new place, desktop-only file paths survive.
        let edit = || {
            vec![
                QueueEntry::Keep(2),
                QueueEntry::New(PlayableTrack::new("new", "Artist")),
                QueueEntry::Keep(1),
            ]
        };
        let version = svc.replace_queue(old, edit(), None, false).await.unwrap();
        assert_eq!(titles(&svc), ["c", "new", "b"]);
        assert_eq!(svc.snapshot().current_index, 2);
        assert_eq!(svc.snapshot().queue[2].playback_url, tracks[1].playback_url);
        assert!(!svc.companion_snapshot().is_playing);

        assert!(svc.replace_queue(old, edit(), None, false).await.is_none());
        let bad_index = vec![QueueEntry::Keep(9)];
        assert!(svc.replace_queue(version, bad_index, None, false).await.is_none());
        assert_eq!(titles(&svc), ["c", "new", "b"]);

        // Removing the current song moves on to what took its place.
        let removed = vec![QueueEntry::Keep(0), QueueEntry::Keep(1)];
        svc.replace_queue(version, removed, None, false).await.unwrap();
        assert_eq!(svc.snapshot().current.unwrap().title, "new");

        // A whole new queue wins even when the phone's version is stale.
        let fresh = vec![
            QueueEntry::New(tracks[0].clone()),
            QueueEntry::New(tracks[2].clone()),
        ];
        svc.replace_queue(old, fresh, Some((1, Duration::ZERO)), true).await.unwrap();
        assert_eq!(svc.snapshot().current.unwrap().title, "c");
        assert!(svc.data.lock().unwrap().endless_radio);

        let last = svc.snapshot().queue_version;
        let cleared = svc.replace_queue(last, vec![], None, false).await.unwrap();
        assert!(svc.snapshot().queue.is_empty());
        assert_ne!(cleared, last);

        svc.dispose_player().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn background_selection_can_be_superseded_and_paused_before_opening() {
        let (svc, factory, dir) = test_service();
        assert!(svc.ensure_player().await);
        let deck = factory.decks.lock().unwrap()[0].clone();
        let tracks = ["first.flac", "second.flac"].map(|name| {
            let path = dir.join(name);
            std::fs::write(&path, b"fLaCmock").unwrap();
            let mut track = PlayableTrack::new(name, "Artist");
            track.playback_url = path.to_string_lossy().into_owned();
            track
        });
        svc.data.lock().unwrap().snapshot.set_queue(tracks.to_vec());
        let version = svc.snapshot().queue_version;
        let blocker = svc.mpv_lock.lock().await;

        tokio::time::timeout(Duration::from_secs(1), async {
            assert!(svc
                .seek_to_queue_version(0, Some(version), TrackLoad::Background)
                .await);
            svc.next_with_load(TrackLoad::Background).await;
            assert!(svc.companion_snapshot().is_playing);
            svc.pause().await;
            svc.set_volume(0.4, true).await;
        })
        .await
        .expect("controls should return while the deck is blocked");

        assert_eq!(svc.snapshot().current_index, 1);
        assert_eq!(svc.snapshot().volume, 0.4);
        assert!(!svc.companion_snapshot().is_playing);
        assert!(deck.inner.lock().unwrap().opened_urls.is_empty());
        drop(blocker);

        tokio::time::timeout(Duration::from_secs(2), async {
            while deck.inner.lock().unwrap().opened_urls.is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the latest selection should open");
        let urls = deck.inner.lock().unwrap().opened_urls.clone();
        assert_eq!(urls.len(), 1);
        assert!(urls[0].ends_with("second.flac"));
        assert!(!deck.state().playing);

        svc.dispose_player().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn playback_fades_follow_volume_and_pause_only_at_silence() {
        let (svc, factory, dir) = test_service();
        assert!(svc.ensure_player().await);
        let deck = factory.decks.lock().unwrap()[0].clone();
        svc.set_volume(0.8, true).await;
        deck.play().unwrap();

        let pause_service = Arc::clone(&svc);
        let pause = tokio::spawn(async move { pause_service.pause().await });
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert!(deck.state().playing);
        assert!(deck.state().volume > 0.0 && deck.state().volume < 80.0);
        pause.await.unwrap();
        assert!(!deck.state().playing);
        assert_eq!(deck.state().volume, 0.0);
        assert_eq!(svc.snapshot().volume, 0.8);

        let resume_service = Arc::clone(&svc);
        let resume = tokio::spawn(async move { resume_service.play_resume().await });
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert!(deck.state().playing);
        assert!(deck.state().volume > 0.0 && deck.state().volume < 80.0);
        svc.set_volume(0.4, true).await;
        resume.await.unwrap();
        assert_eq!(deck.state().volume, 40.0);

        svc.dispose_player().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn resuming_during_pause_fade_cancels_the_pending_pause() {
        let (svc, factory, dir) = test_service();
        assert!(svc.ensure_player().await);
        let deck = factory.decks.lock().unwrap()[0].clone();
        deck.play().unwrap();
        let pause_service = Arc::clone(&svc);
        let pause = tokio::spawn(async move { pause_service.pause().await });
        tokio::time::sleep(Duration::from_millis(80)).await;
        svc.play_resume().await;
        pause.await.unwrap();
        assert!(deck.state().playing);
        assert_eq!(deck.state().volume, svc.snapshot().volume * 100.0);
        assert!(!svc.data.lock().unwrap().user_paused);

        svc.stop_and_clear().await;
        assert!(!deck.state().playing);
        assert_eq!(deck.state().volume, 0.0);
        assert!(svc.snapshot().queue.is_empty());
        svc.dispose_player().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn open_and_cancel_crossfade_restore_primary_volume_after_fade_zero() {
        let (svc, factory, dir) = test_service();
        let file_path = dir.join("challa.mp3");
        std::fs::write(&file_path, b"ID3test").unwrap();

        let mut track = PlayableTrack::new("Challa", "Artist");
        track.playback_url = file_path.to_string_lossy().into_owned();
        {
            let mut d = svc.data.lock().unwrap();
            d.snapshot.volume = 0.8;
            d.snapshot.set_queue(vec![track.clone()]);
            d.snapshot.current_index = 0;
            d.snapshot.current = Some(track.clone());
        }

        assert!(svc.ensure_player().await);
        let deck = svc.data.lock().unwrap().player.clone().unwrap();
        assert!((deck.state().volume - 80.0).abs() < 1e-6);

        // Simulate crossfade fade-out + accidental mute before reopening a track.
        let _ = deck.set_volume(0.0);
        let _ = deck.set_property("mute", "yes");
        {
            let mut d = svc.data.lock().unwrap();
            d.crossfading = true;
        }
        svc.cancel_crossfade();
        assert!((deck.state().volume - 80.0).abs() < 1e-6);
        assert_eq!(deck.get_property("mute").as_deref(), Some("no"));

        // Opening another track must also restore deck volume even without crossfading flag set.
        let _ = deck.set_volume(0.0);
        let _ = deck.set_property("mute", "yes");
        svc.resolve_and_open(0, false, false, 0).await;
        assert_eq!(deck.state().volume, 0.0);
        tokio::time::sleep(Duration::from_millis(250)).await;
        assert_eq!(deck.state().volume, 0.0);
        factory.decks.lock().unwrap()[0]
            .emit(DeckEvent::Position(Duration::from_millis(100)));
        tokio::time::sleep(Duration::from_millis(250)).await;
        assert!((deck.state().volume - 80.0).abs() < 1e-6);
        assert_eq!(deck.get_property("mute").as_deref(), Some("no"));

        svc.dispose_player().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn repeat_one_at_eof_reopens_current_track_and_clears_gapless_queue() {
        let (svc, factory, dir) = test_service();
        let f1 = dir.join("challa.mp3");
        let f2 = dir.join("next.mp3");
        std::fs::write(&f1, b"ID3a").unwrap();
        std::fs::write(&f2, b"ID3b").unwrap();

        let mut t1 = PlayableTrack::new("Challa", "Artist 1");
        t1.playback_url = f1.to_string_lossy().into_owned();
        let mut t2 = PlayableTrack::new("Next Song", "Artist 2");
        t2.playback_url = f2.to_string_lossy().into_owned();

        let stream1 = ResolvedStream {
            url: f1.to_string_lossy().into_owned(),
            mime_type: "audio/mpeg".to_string(),
            audio_codec: "local".to_string(),
            cache_key: "local:t1".to_string(),
            ..Default::default()
        };
        let stream2 = ResolvedStream {
            url: f2.to_string_lossy().into_owned(),
            mime_type: "audio/mpeg".to_string(),
            audio_codec: "local".to_string(),
            cache_key: "local:t2".to_string(),
            ..Default::default()
        };

        assert!(svc.ensure_player().await);
        {
            let mut d = svc.data.lock().unwrap();
            d.snapshot.set_queue(vec![t1.clone(), t2.clone()]);
            d.snapshot.current_index = 0;
            d.snapshot.current = Some(t1.clone());
            d.snapshot.stream = Some(stream1);
            d.snapshot.repeat_mode = RepeatMode::All;
            d.snapshot.duration_ms = 180_000;
            d.snapshot.position_ms = 180_000;
            d.gapless_next = Some(GaplessNext {
                deck_id: d.player.as_ref().unwrap().id(),
                index: 1,
                track: t2.clone(),
                stream: stream2,
                gain_db: None,
            });
        }

        // Switching All -> One clears any queued gapless entry.
        svc.cycle_repeat().await;
        assert_eq!(svc.snapshot().repeat_mode, RepeatMode::One);
        assert!(svc.data.lock().unwrap().gapless_next.is_none());

        // Simulating EOF reopens Challa cleanly (not idle seek, not Next Song).
        let deck = factory.decks.lock().unwrap()[0].clone();
        let opened_before = deck.inner.lock().unwrap().opened_urls.len();
        deck.emit(DeckEvent::Completed);
        tokio::time::sleep(Duration::from_millis(120)).await;

        let opened_after = deck.inner.lock().unwrap().opened_urls.clone();
        assert_eq!(svc.snapshot().current_index, 0);
        assert_eq!(svc.snapshot().current.as_ref().unwrap().title, "Challa");
        assert!(opened_after.len() > opened_before);
        assert!(opened_after.last().unwrap().contains("challa.mp3"));

        svc.dispose_player().await;
        let _ = std::fs::remove_dir_all(&dir);
    }
}
