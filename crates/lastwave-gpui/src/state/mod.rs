//! Shared UI state models & cross-view navigation/modal/toast handle.
//! 1:1 port of `src/state/{player,library,settings,features,types}.svelte.ts`.

use std::path::PathBuf;

use gpui::{App, Pixels, Point, WeakEntity, Window};
use lastwave_core::{
    extractor::innertube_api::YouTubeMusicTrack,
    integrations::feed::feed_repository::GeneratedTrack,
    models::{
        player_state::PlayerSnapshot,
        stream_models::{AudioQualityTiers, PlayableTrack, RepeatMode},
    },
    storage::playlists::StoredTrack,
};

use crate::{views::navigation::Route, LastWaveApp};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrackSummary {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: u64,
    pub artwork_url: Option<String>,
    pub video_id: String,
    pub playback_url: String,
    pub album_id: Option<String>,
    pub codec: String,
    pub bitrate_kbps: i32,
    pub bit_depth: i32,
    pub sample_rate_hz: u32,
    pub is_lossless: bool,
    pub is_local: bool,
    pub is_downloaded: bool,
    pub is_podcast: bool,
}

impl TrackSummary {
    pub fn queue_key(&self) -> String {
        format!(
            "{}|{}",
            self.title.to_lowercase(),
            self.artist.to_lowercase()
        )
    }

    pub fn format_duration(&self) -> String {
        format_ms(self.duration_ms)
    }

    pub fn quality_badge(&self) -> Option<String> {
        if self.codec.is_empty() && !self.is_lossless {
            return None;
        }
        let badge = AudioQualityTiers::short_badge(
            self.is_lossless,
            self.bit_depth.max(16),
            if self.sample_rate_hz > 0 {
                self.sample_rate_hz as f64 / 1000.0
            } else {
                44.1
            },
            &self.codec,
        );
        if badge.is_empty() {
            None
        } else {
            Some(badge)
        }
    }

    pub fn to_playable(&self) -> PlayableTrack {
        PlayableTrack {
            title: self.title.clone(),
            artist: self.artist.clone(),
            album: self.album.clone(),
            artwork_url: self.artwork_url.clone().unwrap_or_default(),
            video_id: self.video_id.clone(),
            playback_url: self.playback_url.clone(),
            playback_mime_type: String::new(),
            duration_ms: self.duration_ms as i64,
            is_podcast: self.is_podcast,
        }
    }

    pub fn to_stored(&self) -> StoredTrack {
        StoredTrack {
            name: self.title.clone(),
            artist: self.artist.clone(),
            artwork_url: self.artwork_url.clone().unwrap_or_default(),
            video_id: self.video_id.clone(),
            album: self.album.clone(),
            duration_seconds: (self.duration_ms / 1000) as i64,
            playback_url: self.playback_url.clone(),
            added_at_millis: 0,
        }
    }
}

impl From<&PlayableTrack> for TrackSummary {
    fn from(t: &PlayableTrack) -> Self {
        Self {
            id: t.media_id(),
            title: t.title.clone(),
            artist: t.artist.clone(),
            album: t.album.clone(),
            duration_ms: t.duration_ms.max(0) as u64,
            artwork_url: non_empty_opt(&t.artwork_url),
            video_id: t.video_id.clone(),
            playback_url: t.playback_url.clone(),
            album_id: None,
            codec: String::new(),
            bitrate_kbps: 0,
            bit_depth: 0,
            sample_rate_hz: 0,
            is_lossless: false,
            is_local: !t.playback_url.is_empty(),
            is_downloaded: false,
            is_podcast: t.is_podcast,
        }
    }
}

impl From<&YouTubeMusicTrack> for TrackSummary {
    fn from(t: &YouTubeMusicTrack) -> Self {
        Self {
            id: if t.video_id.is_empty() {
                format!("{}|{}", t.title.to_lowercase(), t.artist.to_lowercase())
            } else {
                t.video_id.clone()
            },
            title: t.title.clone(),
            artist: t.artist.clone(),
            album: t.album.clone(),
            duration_ms: (t.duration_seconds.max(0) as u64) * 1000,
            artwork_url: non_empty_opt(&t.artwork_url),
            video_id: t.video_id.clone(),
            playback_url: String::new(),
            album_id: non_empty_opt(&t.album_browse_id),
            codec: String::new(),
            bitrate_kbps: 0,
            bit_depth: 0,
            sample_rate_hz: 0,
            is_lossless: false,
            is_local: false,
            is_downloaded: false,
            is_podcast: false,
        }
    }
}

impl From<&StoredTrack> for TrackSummary {
    fn from(t: &StoredTrack) -> Self {
        let id = if !t.video_id.is_empty() {
            t.video_id.clone()
        } else if !t.playback_url.is_empty() {
            format!("local:{}", t.playback_url)
        } else {
            t.key()
        };
        Self {
            id,
            title: t.name.clone(),
            artist: t.artist.clone(),
            album: t.album.clone(),
            duration_ms: (t.duration_seconds.max(0) as u64) * 1000,
            artwork_url: non_empty_opt(&t.artwork_url),
            video_id: t.video_id.clone(),
            playback_url: t.playback_url.clone(),
            album_id: None,
            codec: String::new(),
            bitrate_kbps: 0,
            bit_depth: 0,
            sample_rate_hz: 0,
            is_lossless: false,
            is_local: !t.playback_url.is_empty(),
            is_downloaded: false,
            is_podcast: false,
        }
    }
}

impl From<&GeneratedTrack> for TrackSummary {
    fn from(t: &GeneratedTrack) -> Self {
        let id = if !t.video_id.is_empty() {
            t.video_id.clone()
        } else if !t.playback_url.is_empty() {
            format!("local:{}", t.playback_url)
        } else {
            t.key()
        };
        Self {
            id,
            title: t.name.clone(),
            artist: t.artist.clone(),
            album: t.album.clone(),
            duration_ms: (t.duration_seconds.max(0) as u64) * 1000,
            artwork_url: non_empty_opt(&t.artwork_url),
            video_id: t.video_id.clone(),
            playback_url: t.playback_url.clone(),
            album_id: None,
            codec: String::new(),
            bitrate_kbps: 0,
            bit_depth: 0,
            sample_rate_hz: 0,
            is_lossless: false,
            is_local: !t.playback_url.is_empty(),
            is_downloaded: false,
            is_podcast: false,
        }
    }
}

pub fn non_empty_opt(s: &str) -> Option<String> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

pub fn format_ms(ms: u64) -> String {
    let total_secs = ms / 1000;
    let hours = total_secs / 3600;
    let mins = (total_secs % 3600) / 60;
    let secs = total_secs % 60;
    if hours > 0 {
        format!("{hours}:{mins:02}:{secs:02}")
    } else {
        format!("{mins}:{secs:02}")
    }
}

#[derive(Clone, Debug)]
pub struct PlayerUiState {
    pub current_track: Option<TrackSummary>,
    pub next_track: Option<TrackSummary>,
    pub queue: Vec<TrackSummary>,
    pub current_index: i32,
    pub is_playing: bool,
    pub is_buffering: bool,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub volume: f32,
    pub muted: bool,
    /// Last audible volume, remembered while muted. `PlayerSnapshot` has no
    /// separate mute flag: the audio backend models mute as `volume == 0` and
    /// keeps the pre-mute level internally (`AudioOutputController`), so the UI
    /// mirrors that to avoid losing the level the user will unmute back to.
    pub pre_mute_volume: f32,
    pub shuffle: bool,
    pub repeat_mode: RepeatMode,
    pub speed: f64,
    pub pitch: f64,
    pub sleep_minutes: Option<i32>,
    pub sleep_remaining_ms: Option<u64>,
    pub error: Option<String>,
    pub quality_badge: String,
    pub codec: String,
    pub bitrate_kbps: i32,
    pub bit_depth: i32,
    pub sample_rate_khz: f64,
    pub is_lossless: bool,
}

impl Default for PlayerUiState {
    fn default() -> Self {
        Self {
            current_track: None,
            next_track: None,
            queue: Vec::new(),
            current_index: -1,
            is_playing: false,
            is_buffering: false,
            position_ms: 0,
            duration_ms: 0,
            volume: 1.0,
            muted: false,
            pre_mute_volume: 1.0,
            shuffle: false,
            repeat_mode: RepeatMode::Off,
            speed: 1.0,
            pitch: 1.0,
            sleep_minutes: None,
            sleep_remaining_ms: None,
            error: None,
            quality_badge: String::new(),
            codec: String::new(),
            bitrate_kbps: 0,
            bit_depth: 0,
            sample_rate_khz: 0.0,
            is_lossless: false,
        }
    }
}

impl PlayerUiState {
    pub fn from_snapshot(snap: &PlayerSnapshot) -> Self {
        let mut state = Self::default();
        state.apply_snapshot(snap, true);
        state
    }

    /// Updates transport, metadata, and stream quality from `snap`.
    /// Only updates `self.queue` when `include_queue` is true (never on `clone_without_queue()` ticks).
    pub fn apply_snapshot(&mut self, snap: &PlayerSnapshot, include_queue: bool) {
        if include_queue {
            self.queue = snap.queue.iter().map(TrackSummary::from).collect();
        }
        self.current_index = snap.current_index;
        self.is_playing = snap.is_playing;
        self.is_buffering = snap.is_buffering;
        self.position_ms = snap.position_ms;
        self.duration_ms = snap.duration_ms;
        // `PlayerSnapshot` carries no mute flag: the backend's muted truth is
        // `volume == 0` (the output controller remembers the level before
        // muting and restores it on unmute). Mirror that here: while muted,
        // keep the last audible level so views that gate on `muted` still have
        // a meaningful level to display/restore instead of a hard zero.
        let backend_volume = (snap.volume as f32).clamp(0.0, 1.0);
        self.muted = backend_volume <= 0.0001;
        if self.muted {
            self.volume = self.pre_mute_volume;
        } else {
            self.pre_mute_volume = backend_volume;
            self.volume = backend_volume;
        }
        self.shuffle = snap.shuffle_enabled;
        self.repeat_mode = snap.repeat_mode;
        self.speed = snap.speed;
        self.pitch = snap.pitch;
        self.sleep_minutes = snap.sleep_minutes;
        self.sleep_remaining_ms = snap.sleep_remaining_ms;
        self.error = snap.error.clone();

        if let Some(stream) = &snap.stream {
            self.codec = stream.audio_codec.clone();
            self.bitrate_kbps = if snap.bitrate_kbps > 0 {
                snap.bitrate_kbps
            } else {
                stream.bitrate_kbps
            };
            self.bit_depth = stream.bit_depth;
            self.sample_rate_khz = stream.sampling_rate_khz;
            self.is_lossless = stream.is_lossless;
            self.quality_badge = stream.quality_badge();
        } else {
            self.codec.clear();
            self.bitrate_kbps = snap.bitrate_kbps;
            self.bit_depth = 0;
            self.sample_rate_khz = 0.0;
            self.is_lossless = false;
            self.quality_badge.clear();
        }

        self.current_track = snap.current.as_ref().map(|t| {
            let mut summary = TrackSummary::from(t);
            if !self.codec.is_empty() {
                summary.codec = self.codec.clone();
                summary.bitrate_kbps = self.bitrate_kbps;
                summary.bit_depth = self.bit_depth;
                summary.sample_rate_hz = (self.sample_rate_khz * 1000.0).round() as u32;
                summary.is_lossless = self.is_lossless;
            }
            if summary.duration_ms == 0 && snap.duration_ms > 0 {
                summary.duration_ms = snap.duration_ms;
            }
            summary
        });
        self.refresh_next_track();
    }

    pub fn update_queue(&mut self, tracks: &[PlayableTrack]) {
        self.queue = tracks.iter().map(TrackSummary::from).collect();
        self.refresh_next_track();
    }

    pub fn refresh_next_track(&mut self) {
        self.next_track = if self.current_index >= 0 {
            self.queue.get((self.current_index + 1) as usize).cloned()
        } else {
            None
        };
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastSeverity {
    Info,
    Success,
    Warning,
    Error,
}

impl ToastSeverity {
    pub fn from_level(level: &str) -> Self {
        match level.trim().to_ascii_lowercase().as_str() {
            "success" | "ok" => Self::Success,
            "warn" | "warning" => Self::Warning,
            "error" | "err" | "danger" => Self::Error,
            _ => Self::Info,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Info => "Info",
            Self::Success => "Done",
            Self::Warning => "Notice",
            Self::Error => "Error",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToastItem {
    pub id: u64,
    pub title: String,
    pub subtitle: Option<String>,
    pub severity: ToastSeverity,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RightPanelKind {
    #[default]
    None,
    Queue,
    Equalizer,
    OutputPath,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaylistSource {
    Local,
    YouTube,
    Spotify,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum RouteTarget {
    #[default]
    None,
    AlbumDetail {
        id: String,
        title: String,
        artist: String,
        artwork_url: Option<String>,
    },
    ArtistDetail {
        id: String,
        name: String,
        artwork_url: Option<String>,
    },
    PlaylistDetail {
        id: String,
        title: String,
        source: PlaylistSource,
    },
    MoodDetail {
        index: usize,
        browse_id: String,
        params: String,
        title: String,
    },
    GenreDetail {
        id: String,
        title: String,
    },
    SearchQuery(String),
}

#[derive(Clone, Debug)]
pub enum ModalKind {
    CreatePlaylist {
        initial_track: Option<TrackSummary>,
    },
    RenamePlaylist {
        id: i64,
        current_title: String,
        remote_id: Option<String>,
    },
    ImportPlaylist,
    SaveQueue,
    CustomSleepTimer,
    TrackProperties(TrackSummary),
    DisplayName {
        current_name: String,
    },
    AvatarCrop {
        image_path: String,
    },
    ColorPicker {
        initial_hex: String,
    },
    /// Native canvas / motion-art video overlay for the current track.
    MotionArt,
    /// WebView2/WKWebView sign-in that captures YouTube Music cookies.
    YtLogin,
    LastfmKeyGuide,
    AddonUrl,
    CommandPalette,
    UpdateDialog,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ContextMenuOrigin {
    #[default]
    General,
    Queue {
        index: usize,
    },
    Playlist {
        playlist_id: i64,
        remote_id: Option<String>,
        index: usize,
    },
}

#[derive(Clone, Debug)]
pub struct ContextMenuState {
    pub track: TrackSummary,
    pub position: Point<Pixels>,
    pub origin: ContextMenuOrigin,
}

/// Non-circular UI action handle passed to views, dock, and overlays.
#[derive(Clone, Default)]
pub struct AppHandle(pub Option<WeakEntity<LastWaveApp>>);

impl AppHandle {
    pub fn new(weak: WeakEntity<LastWaveApp>) -> Self {
        Self(Some(weak))
    }

    pub fn empty() -> Self {
        Self(None)
    }

    /// Runs `f` on the app after the current listener returns. Views call this
    /// from their own listeners, and the app then updates those same views
    /// (title bar, modal host, context menu...); doing it synchronously would
    /// double-lease the view and panic.
    fn with_app(
        &self,
        cx: &mut App,
        f: impl FnOnce(&mut LastWaveApp, &mut gpui::Context<LastWaveApp>) + 'static,
    ) {
        if let Some(app) = self.0.as_ref().and_then(WeakEntity::upgrade) {
            cx.defer(move |cx| {
                let _ = app.update(cx, f);
            });
        }
    }

    pub fn navigate(&self, route: Route, cx: &mut App) {
        self.with_app(cx, move |app, cx| app.navigate_to(route, cx));
    }

    pub fn go_back(&self, cx: &mut App) {
        self.with_app(cx, move |app, cx| app.go_back(cx));
    }

    pub fn go_forward(&self, cx: &mut App) {
        self.with_app(cx, move |app, cx| app.go_forward(cx));
    }

    pub fn open_search(&self, query: impl Into<String>, cx: &mut App) {
        let query = query.into();
        self.with_app(cx, move |app, cx| app.open_search(query, cx));
    }

    pub fn open_album(
        &self,
        id: impl Into<String>,
        title: impl Into<String>,
        artist: impl Into<String>,
        artwork_url: Option<String>,
        cx: &mut App,
    ) {
        let target = RouteTarget::AlbumDetail {
            id: id.into(),
            title: title.into(),
            artist: artist.into(),
            artwork_url,
        };
        self.with_app(cx, move |app, cx| {
            app.open_route_target(Route::Collections, target, cx)
        });
    }

    pub fn open_artist(
        &self,
        id: impl Into<String>,
        name: impl Into<String>,
        artwork_url: Option<String>,
        cx: &mut App,
    ) {
        let target = RouteTarget::ArtistDetail {
            id: id.into(),
            name: name.into(),
            artwork_url,
        };
        self.with_app(cx, move |app, cx| {
            app.open_route_target(Route::Collections, target, cx)
        });
    }

    pub fn open_playlist(
        &self,
        id: impl Into<String>,
        title: impl Into<String>,
        source: PlaylistSource,
        cx: &mut App,
    ) {
        let target = RouteTarget::PlaylistDetail {
            id: id.into(),
            title: title.into(),
            source,
        };
        self.with_app(cx, move |app, cx| {
            app.open_route_target(Route::Collections, target, cx)
        });
    }

    pub fn open_mood(
        &self,
        index: usize,
        browse_id: impl Into<String>,
        params: impl Into<String>,
        title: impl Into<String>,
        cx: &mut App,
    ) {
        let target = RouteTarget::MoodDetail {
            index,
            browse_id: browse_id.into(),
            params: params.into(),
            title: title.into(),
        };
        self.with_app(cx, move |app, cx| {
            app.open_route_target(Route::Moods, target, cx)
        });
    }

    pub fn open_genre(&self, id: impl Into<String>, title: impl Into<String>, cx: &mut App) {
        let target = RouteTarget::GenreDetail {
            id: id.into(),
            title: title.into(),
        };
        self.with_app(cx, move |app, cx| {
            app.open_route_target(Route::Genres, target, cx)
        });
    }

    pub fn toggle_right_panel(&self, panel: RightPanelKind, cx: &mut App) {
        self.with_app(cx, move |app, cx| app.toggle_right_panel(panel, cx));
    }

    pub fn toggle_mini_player(&self, window: &mut Window, cx: &mut App) {
        // Needs the live window, so it cannot be deferred; it only touches the app itself.
        if let Some(app) = self.0.as_ref().and_then(WeakEntity::upgrade) {
            let _ = app.update(cx, |app, cx| app.toggle_mini_player(window, cx));
        }
    }

    /// Import files dropped onto the window into the local library.
    pub fn import_files(&self, paths: Vec<PathBuf>, cx: &mut App) {
        self.with_app(cx, move |app, cx| app.import_dropped_files(paths, cx));
    }

    pub fn toggle_nav_collapsed(&self, cx: &mut App) {
        self.with_app(cx, move |app, cx| app.toggle_nav_collapsed(cx));
    }

    pub fn open_context_menu(&self, track: TrackSummary, position: Point<Pixels>, cx: &mut App) {
        self.open_context_menu_with_origin(track, position, ContextMenuOrigin::General, cx);
    }

    pub fn open_context_menu_with_origin(
        &self,
        track: TrackSummary,
        position: Point<Pixels>,
        origin: ContextMenuOrigin,
        cx: &mut App,
    ) {
        self.with_app(cx, move |app, cx| {
            app.open_context_menu(track, position, origin, cx)
        });
    }

    pub fn close_context_menu(&self, cx: &mut App) {
        self.with_app(cx, move |app, cx| app.close_context_menu(cx));
    }

    pub fn show_toast(
        &self,
        severity: ToastSeverity,
        title: impl Into<String>,
        subtitle: Option<String>,
        cx: &mut App,
    ) {
        let title = title.into();
        self.with_app(cx, move |app, cx| app.push_toast(severity, title, subtitle, cx));
    }

    pub fn open_modal(&self, modal: ModalKind, cx: &mut App) {
        self.with_app(cx, move |app, cx| app.open_modal(modal, cx));
    }

    pub fn close_modal(&self, cx: &mut App) {
        self.with_app(cx, move |app, cx| app.close_modal(cx));
    }

    pub fn open_command_palette(&self, cx: &mut App) {
        self.with_app(cx, move |app, cx| app.open_command_palette(cx));
    }

    pub fn open_update_dialog(&self, cx: &mut App) {
        self.with_app(cx, move |app, cx| app.open_modal(ModalKind::UpdateDialog, cx));
    }

    pub fn dismiss_playback_error(&self, cx: &mut App) {
        self.with_app(cx, move |app, cx| app.dismiss_playback_error(cx));
    }

    /// Re-syncs the title bar account block after display-name / avatar / auth changes.
    pub fn refresh_account_chrome(&self, cx: &mut App) {
        self.with_app(cx, move |app, cx| {
            let state = std::sync::Arc::clone(&app.app_state);
            let _ = app.title_bar.update(cx, |tb, cx| {
                tb.sync_account(&state);
                cx.notify();
            });
            cx.notify();
        });
    }

    /// Notifies playlist-backed views after create/rename/import/add/remove mutations.
    pub fn refresh_playlist_views(&self, cx: &mut App) {
        self.with_app(cx, move |app, cx| {
            let _ = app.collections_view.update(cx, |_, cx| cx.notify());
            let _ = app.home_view.update(cx, |_, cx| cx.notify());
            let _ = app.search_view.update(cx, |_, cx| cx.notify());
            let _ = app.library_view.update(cx, |_, cx| cx.notify());
            let _ = app.player_dock.update(cx, |_, cx| cx.notify());
            let _ = app.now_playing_view.update(cx, |_, cx| cx.notify());
            let _ = app.mini_player_view.update(cx, |_, cx| cx.notify());
            let _ = app.queue_view.update(cx, |_, cx| cx.notify());
            cx.notify();
        });
    }
}

