use crate::components::ScrollSurface as _;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    deferred, div, prelude::*, px, AnyElement, Context, Entity, FontWeight, MouseButton,
    PathPromptOptions, SharedString, Subscription, Window,
};
use gpui_component::{
    input::{InputEvent, InputState, TextInput},
};
use lastwave_core::{
    audio::{
        output_controller::AudioOutputState, play_diag::PlayDiag,
        playback_service::LosslessSourceBackend as _,
    },
    commands::extractor::{load_yt_profiles, YtProfile},
    extractor::innertube_api::{YtChannel, YtConnection},
    integrations::{
        addons::{
            addon_api::{AddonApi, AddonManifest, AddonQuota},
            dash_assembler::{
                assembled_dir, audio_cache_max_bytes, audio_cache_used_bytes, prune_cache,
                set_audio_cache_max_bytes,
            },
        },
        lastfm::auth_repository::{AuthStatus, WebAuthHandshake},
        lyrics::lyrics_providers::LyricsProviderId,
        spotify::spotify_auth::SpotifySessionCheck,
        updates::update_service::AppUpdateInfo,
    },
    models::{app_env::AppEnv, app_info::APP_VERSION, app_language::AppLanguage},
    plugins::ui_schema::{DockPosition, NavPosition, UiThemeLayout},
    state::AppState,
    storage::{
        app_database::{ExclusionEntry, SnapshotCacheStats},
        artwork_cache::ArtworkCache as DiskArtworkCache,
        backup_repository::{BackupRead, BackupRepository},
        diagnostics_log::DiagnosticsLog,
        local_music_library::LocalMusicLibrary,
        log_bundle::LogBundle,
        prefs::{
            LYRICS_ANIMATION_OPTIONS, LYRICS_AUTO_HIDE_OPTIONS, LYRICS_TEXT_SCALES,
            LYRICS_TRANSLATION_OPTIONS, MINI_PLAYER_STYLES, NOW_PLAYING_AUTO_HIDE_OPTIONS,
            NOW_PLAYING_STYLES,
        },
    },
    CoreEvent, EventBus,
};

use crate::{
    components::{
        artwork::{artwork_tile, ArtworkCache},
        controls::{LwButton, LwSwitch},
        slider::{WaveSlider, WaveSliderEvent, WaveSliderState},
    },
    state::{AppHandle, ModalKind, RightPanelKind, ToastSeverity},
    theme::{icon_box, icon_box_px, parse_hex, with_alpha, AppTheme, GlassElevation, IconSize, WaveIcon},
    views::navigation::Route,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SettingsSection {
    General,
    Integrations,
    Playback,
    Audio,
    Downloads,
    Library,
    Lyrics,
    Appearance,
    Scrobbler,
    Sources,
    About,
}

impl SettingsSection {
    pub const ALL: [Self; 11] = [
        Self::General,
        Self::Integrations,
        Self::Playback,
        Self::Audio,
        Self::Downloads,
        Self::Library,
        Self::Lyrics,
        Self::Appearance,
        Self::Scrobbler,
        Self::Sources,
        Self::About,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Integrations => "Integrations",
            Self::Playback => "Playback",
            Self::Audio => "Audio",
            Self::Downloads => "Downloads",
            Self::Library => "Library",
            Self::Lyrics => "Lyrics",
            Self::Appearance => "Appearance",
            Self::Scrobbler => "Scrobbler",
            Self::Sources => "Sources",
            Self::About => "About",
        }
    }

    pub const fn icon(self) -> WaveIcon {
        match self {
            Self::General => WaveIcon::Settings,
            Self::Integrations => WaveIcon::Link,
            Self::Playback => WaveIcon::Play,
            Self::Audio => WaveIcon::Speaker,
            Self::Downloads => WaveIcon::Download,
            Self::Library => WaveIcon::Library,
            Self::Lyrics => WaveIcon::Lyrics,
            Self::Appearance => WaveIcon::Palette,
            Self::Scrobbler => WaveIcon::Heart,
            Self::Sources => WaveIcon::Cloud,
            Self::About => WaveIcon::Info,
        }
    }
}

#[derive(Clone)]
struct SettingsSearchItem {
    id: &'static str,
    section: SettingsSection,
    title: &'static str,
    subtitle: &'static str,
    keywords: &'static str,
}

const SEARCH_INDEX: &[SettingsSearchItem] = &[
    SettingsSearchItem {
        id: "general.behaviour",
        section: SettingsSection::General,
        title: "Behaviour & Display Name",
        subtitle: "Display name, close to tray, UI scale, reduce motion",
        keywords: "display name profile close tray minimize startup ui scale zoom reduce motion",
    },
    SettingsSearchItem {
        id: "general.performance",
        section: SettingsSection::General,
        title: "Performance Mode",
        subtitle: "Optimizes graphics, blurs, and background tasks for smooth playback",
        keywords: "performance mode lag stutter gpu blur video canvas lyrics visualizer cpu ram",
    },
    SettingsSearchItem {
        id: "general.language",
        section: SettingsSection::General,
        title: "Language",
        subtitle: "Select the interface and InnerTube language",
        keywords: "language locale english hindi spanish french german russian turkish chinese japanese korean arabic vietnamese",
    },
    SettingsSearchItem {
        id: "integrations.remote",
        section: SettingsSection::Integrations,
        title: "Phone Remote",
        subtitle: "Control this computer from LastWave on your phone",
        keywords: "phone remote companion lan wifi qr pair pairing android control sync library",
    },
    SettingsSearchItem {
        id: "integrations.ytm",
        section: SettingsSection::Integrations,
        title: "YouTube Music",
        subtitle: "Personal library, channels, profiles and cookies",
        keywords: "youtube music ytm google account sign in cookies brand channel profile",
    },
    SettingsSearchItem {
        id: "integrations.spotify",
        section: SettingsSection::Integrations,
        title: "Spotify Connect",
        subtitle: "sp_dc cookie, Spotify Canvas and recommendation source",
        keywords: "spotify sp_dc cookie sign in canvas playlists recommendations radio",
    },
    SettingsSearchItem {
        id: "integrations.discord",
        section: SettingsSection::Integrations,
        title: "Discord, Media Controls & Podcasts",
        subtitle: "Discord Rich Presence, SMTC/MPRIS and podcasts visibility",
        keywords: "discord rich presence rpc smtc mpris media controls lock screen podcasts",
    },
    SettingsSearchItem {
        id: "playback.main",
        section: SettingsSection::Playback,
        title: "Playback & Streaming Quality",
        subtitle: "Streaming tier, lossless preference, JioSaavn, autoplay, crossfade, automix, sleep timer",
        keywords: "streaming quality atmos hi-res flac opus mp3 prefer lossless jiosaavn autoplay crossfade automix gapless sleep timer canvas music video",
    },
    SettingsSearchItem {
        id: "audio.output",
        section: SettingsSection::Audio,
        title: "Audio Output & Signal Path",
        subtitle: "Output device, WASAPI Exclusive, Bit-Perfect, Loudness, Equalizer",
        keywords: "wasapi coreaudio alsa pipewire exclusive bit-perfect device dac loudness replaygain studio master clarity equalizer signal path",
    },
    SettingsSearchItem {
        id: "downloads.offline",
        section: SettingsSection::Downloads,
        title: "Downloads & Folder Layout",
        subtitle: "Download folder, quality, folder template, embed lyrics & artwork, reorganize",
        keywords: "download directory folder template flat artist album quality embed lyrics artwork reorganize",
    },
    SettingsSearchItem {
        id: "library.folders",
        section: SettingsSection::Library,
        title: "Local Music Folders",
        subtitle: "Music folders scanned on this computer",
        keywords: "local music folders scan rescan forget flac mp3",
    },
    SettingsSearchItem {
        id: "library.sync",
        section: SettingsSection::Library,
        title: "Library Sync & Exclusions",
        subtitle: "Sync YT library & history, hidden tracks exclusions",
        keywords: "sync youtube music library history exclusions hidden tracks restore",
    },
    SettingsSearchItem {
        id: "library.backup",
        section: SettingsSection::Library,
        title: "Backup, Caches & Local Stats",
        subtitle: "Export/import backup JSON, snapshot & artwork caches, clear local stats",
        keywords: "backup export import restore json cache snapshot artwork clear stats",
    },
    SettingsSearchItem {
        id: "lyrics.main",
        section: SettingsSection::Lyrics,
        title: "Lyrics & Karaoke",
        subtitle: "Provider, word-by-word, animation style, scale, translation, romanisation",
        keywords: "lyrics provider word by word karaoke animation scale translation romanisation transliteration auto-hide contribute",
    },
    SettingsSearchItem {
        id: "appearance.theme",
        section: SettingsSection::Appearance,
        title: "Appearance & Theme Mode",
        subtitle: "Theme mode, accent swatches, glassmorphism, ambient, Now Playing & Mini Player styles",
        keywords: "theme dark light amoled custom volt accent color glassmorphism ambient now playing mini player",
    },
    SettingsSearchItem {
        id: "appearance.shelves",
        section: SettingsSection::Appearance,
        title: "Home Shelves & JSON Theme Layout",
        subtitle: "Reorder Home shelves and edit ui_theme_layout.json live",
        keywords: "home shelves order visibility json customization ui_theme_layout preset reload export",
    },
    SettingsSearchItem {
        id: "scrobbler.main",
        section: SettingsSection::Scrobbler,
        title: "Scrobbler (Last.fm, ListenBrainz, Libre.fm)",
        subtitle: "API keys, web auth, scrobble threshold, primary scrobbler",
        keywords: "scrobble scrobbler lastfm last.fm listenbrainz librefm api key token web auth threshold now playing",
    },
    SettingsSearchItem {
        id: "sources.addons",
        section: SettingsSection::Sources,
        title: "Lossless Addon Sources & Audio Cache",
        subtitle: "Addon URLs, manifest check, quota status, audio cache limit",
        keywords: "addon url lossless catalog quota manifest audio cache limit clear",
    },
    SettingsSearchItem {
        id: "about.main",
        section: SettingsSection::About,
        title: "About & Diagnostics",
        subtitle: "Version, check updates, verbose logging, export diagnostics bundle",
        keywords: "about version updates verbose logging diagnostics bundle logs folder shortcuts help",
    },
];

const ACCENT_PRESETS: [&str; 8] = [
    "#F5F4F0", "#4CC2FF", "#E03030", "#7C4DFF", "#2196C6", "#6B9E6B", "#E0A030", "#E0507A",
];

const QUALITY_OPTIONS: [(i64, &str, &str); 7] = [
    (28, "Dolby Atmos", "Spatial Audio · E-AC-3 JOC"),
    (27, "Hi-Res · 24/192", "FLAC up to 24-bit / 192 kHz"),
    (7, "Hi-Res · 24/96", "FLAC up to 24-bit / 96 kHz"),
    (6, "Lossless · 16/44.1", "CD-quality 16-bit / 44.1 kHz FLAC"),
    (5, "320k MP3", "High bitrate lossy stream"),
    (-1, "Opus · YouTube", "YouTube Music Opus (~160–256 kbps)"),
    (4, "Data saver", "Low bitrate stream for metered networks"),
];

const VIDEO_OFFSETS_MS: [i64; 9] = [-1000, -500, -250, -100, 0, 100, 250, 500, 1000];
const UI_SCALE_OPTIONS: [f64; 7] = [0.85, 0.9, 1.0, 1.1, 1.2, 1.35, 1.5];

const FOLDER_LAYOUT_OPTIONS: [(&str, &str, &str); 5] = [
    ("flat", "Flat", "01 - Track.flac"),
    ("artist", "Artist", "Artist/01 - Track.flac"),
    (
        "artist_album",
        "Artist / Album",
        "Artist/Album/01 - Track.flac",
    ),
    (
        "artist_year_album",
        "Artist / (Year) Album",
        "Artist/(2024) Album/01 - Track.flac",
    ),
    ("album_only", "Album", "Album/01 - Track.flac"),
];

const AUDIO_CACHE_LIMIT_OPTIONS: [(i64, &str); 6] = [
    (512, "512 MB"),
    (1024, "1 GB (Default)"),
    (2048, "2 GB"),
    (4096, "4 GB"),
    (8192, "8 GB"),
    (16384, "16 GB"),
];

const DEFAULT_HOME_SHELVES: [(&str, &str, bool); 6] = [
    ("quick_picks", "Quick Picks", true),
    ("recent_plays", "Recent Plays", true),
    ("albums", "New & Saved Albums", true),
    ("personal_mix", "Personal Mix", true),
    ("spotify_home", "Spotify Home", true),
    ("genres", "Genres & Moods", true),
];

#[derive(Clone, Debug)]
struct HomeShelfItem {
    id: String,
    label: String,
    visible: bool,
}

#[derive(Clone, Debug)]
struct AddonStatusRow {
    url: String,
    root: String,
    has_token: bool,
    reachable: bool,
    manifest: Option<AddonManifest>,
    quota: Option<AddonQuota>,
}

/// Settings & Ultra Customization View (1:1 port of `src/ui/settings/*.svelte`).
pub struct SettingsView {
    pub theme: AppTheme,
    pub app_state: Arc<AppState>,
    pub app_handle: AppHandle,
    pub artwork: Entity<ArtworkCache>,
    event_bus: EventBus,

    active_section: SettingsSection,
    search_input: Entity<InputState>,
    search_query: String,
    spotlight_id: Option<&'static str>,

    // General
    display_name_input: Entity<InputState>,
    perf_details_open: bool,

    // Integrations
    yt_conn: YtConnection,
    yt_profiles: Vec<YtProfile>,
    yt_channels: Vec<YtChannel>,
    yt_stale: bool,
    yt_cookie_input: Entity<InputState>,
    yt_busy: bool,
    yt_error: Option<String>,
    spotify_connected: bool,
    spotify_spdc_input: Entity<InputState>,
    spotify_busy: bool,
    spotify_error: Option<String>,

    // Playback sliders
    crossfade_slider: Entity<WaveSliderState>,

    // Audio
    audio_state: AudioOutputState,
    audio_busy: bool,

    // Downloads
    download_dir_input: Entity<InputState>,
    reorganize_status: Option<String>,
    reorganizing: bool,

    // Library
    local_folders: Vec<String>,
    local_folder_input: Entity<InputState>,
    scanning_local: bool,
    syncing_yt: bool,
    exclusions: Vec<ExclusionEntry>,
    excl_name_input: Entity<InputState>,
    excl_artist_input: Entity<InputState>,
    backup_status: Option<String>,
    backup_busy: bool,
    pending_restore_content: Option<String>,
    pending_restore_newer: Vec<String>,
    snapshot_cache_stats: HashMap<String, SnapshotCacheStats>,
    artwork_cache_count: usize,
    artwork_cache_bytes: u64,
    local_plays_count: i64,
    clear_stats_confirm: bool,

    // Appearance & JSON Customization
    home_shelves: Vec<HomeShelfItem>,
    json_editor_input: Entity<InputState>,
    json_status: Option<(bool, String)>,

    // Scrobbler
    scrobble_pct_slider: Entity<WaveSliderState>,
    lfm_status: AuthStatus,
    lfm_username: String,
    lfm_key_input: Entity<InputState>,
    lfm_secret_input: Entity<InputState>,
    lfm_handshake: Option<WebAuthHandshake>,
    lfm_editing_keys: bool,
    lfm_error: Option<String>,
    lb_token_input: Entity<InputState>,
    lb_server_input: Entity<InputState>,
    lb_error: Option<String>,
    libre_user_input: Entity<InputState>,
    libre_pass_input: Entity<InputState>,
    libre_server_input: Entity<InputState>,
    libre_error: Option<String>,
    scrobbler_busy: bool,

    // Sources & Audio Cache
    addon_url_input: Entity<InputState>,
    addon_statuses: Vec<AddonStatusRow>,
    addon_checking: bool,
    addon_error: Option<String>,
    audio_cache_used: u64,
    audio_cache_max: u64,

    // About & Updates
    checking_update: bool,
    update_info: Option<AppUpdateInfo>,
    update_checked_none: bool,
    exporting_logs: bool,

    remote: Entity<crate::features::RemoteCard>,

    _subscriptions: Vec<Subscription>,
}

impl SettingsView {
    pub fn new(
        theme: AppTheme,
        app_state: Arc<AppState>,
        app_handle: AppHandle,
        artwork: Entity<ArtworkCache>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let event_bus = app_state.event_bus.clone();
        let remote = cx.new(|cx| {
            crate::features::RemoteCard::new(theme.clone(), Arc::clone(&app_state), cx)
        });

        let search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Search settings (e.g. exclusive, lyrics, theme, backup)...")
        });
        let display_name_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Your display name")
                .default_value(app_state.prefs.display_name())
        });
        let yt_cookie_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Paste music.youtube.com Cookie header (SID=...; SAPISID=...)")
        });
        let spotify_spdc_input = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("Paste sp_dc cookie value (AQB...)")
        });
        let download_dir_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Default Downloads folder")
                .default_value(app_state.prefs.download_dir())
        });
        let local_folder_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Paste folder path (e.g. C:\\Music)...")
        });
        let excl_name_input = cx.new(|cx| InputState::new(window, cx).placeholder("Track title"));
        let excl_artist_input = cx.new(|cx| InputState::new(window, cx).placeholder("Artist name"));

        let initial_json = theme
            .schema
            .to_json_pretty()
            .unwrap_or_else(|_| "{}".to_string());
        let json_editor_input = cx.new(|cx| {
            InputState::new(window, cx)
                .multi_line()
                .rows(12)
                .placeholder("Paste ui_theme_layout.json...")
                .default_value(initial_json)
        });

        let lfm_key_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Last.fm API key")
                .default_value(app_state.prefs.last_fm_api_key())
        });
        let lfm_secret_input = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("Last.fm Shared secret")
                .default_value(app_state.prefs.last_fm_api_secret())
        });
        let lb_token_input = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("ListenBrainz user token")
        });
        let lb_server_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Server URL (optional)")
                .default_value(app_state.prefs.listen_brainz_server())
        });
        let libre_user_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Libre.fm username"));
        let libre_pass_input = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("Password")
        });
        let libre_server_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Server URL (optional)")
                .default_value(app_state.prefs.libre_fm_server())
        });
        let addon_url_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("https://host/a/<token>/ or https://host/")
        });

        let cf_sec = app_state.prefs.crossfade_seconds() as f32;
        let crossfade_slider = cx.new(|_| {
            WaveSliderState::new(3.0, 12.0, cf_sec)
                .step(1.0)
                .default_value(5.0)
        });

        let scrobble_pct = app_state.prefs.scrobble_percent() as f32;
        let scrobble_pct_slider = cx.new(|_| {
            WaveSliderState::new(0.0, 90.0, scrobble_pct)
                .step(1.0)
                .default_value(50.0)
        });

        let mut subs = Vec::new();
        subs.push(cx.subscribe_in(
            &search_input,
            window,
            |this, inp, ev: &InputEvent, _, cx| match ev {
                InputEvent::Change => {
                    this.search_query = inp.read(cx).value().to_string();
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    if let Some(hit) = this.filtered_search_hits().into_iter().next() {
                        this.jump_to_hit(hit, cx);
                    }
                }
                _ => {}
            },
        ));
        subs.push(cx.subscribe_in(
            &display_name_input,
            window,
            |this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.save_display_name(cx);
                }
            },
        ));
        subs.push(cx.subscribe_in(
            &addon_url_input,
            window,
            |this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.add_addon_from_input(cx);
                }
            },
        ));
        subs.push(
            cx.subscribe(&crossfade_slider, |this, _, ev: &WaveSliderEvent, cx| {
                if let WaveSliderEvent::Commit(val) = ev {
                    let sec = val.round().clamp(3.0, 12.0) as i64;
                    let enabled = this.app_state.prefs.crossfade_enabled();
                    this.app_state.prefs.set_crossfade(enabled, Some(sec));
                    this.app_state.playback.refresh_overlap_prefs();
                    cx.notify();
                }
            }),
        );
        subs.push(
            cx.subscribe(&scrobble_pct_slider, |this, _, ev: &WaveSliderEvent, cx| {
                if let WaveSliderEvent::Commit(val) = ev {
                    let pct = val.round().clamp(0.0, 90.0) as i64;
                    this.app_state.prefs.set_scrobbler(None, None, Some(pct));
                    cx.notify();
                }
            }),
        );

        let yt_conn = app_state.tube.connection();
        let yt_stale = app_state.tube.auth_stale();
        let audio_state = app_state.audio_output.state();
        let home_shelves = load_home_shelves(&app_state);

        let mut view = Self {
            theme,
            app_state,
            app_handle,
            artwork,
            event_bus,
            active_section: SettingsSection::General,
            search_input,
            search_query: String::new(),
            spotlight_id: None,
            display_name_input,
            perf_details_open: false,
            yt_conn,
            yt_profiles: Vec::new(),
            yt_channels: Vec::new(),
            yt_stale,
            yt_cookie_input,
            yt_busy: false,
            yt_error: None,
            spotify_connected: false,
            spotify_spdc_input,
            spotify_busy: false,
            spotify_error: None,
            crossfade_slider,
            audio_state,
            audio_busy: false,
            download_dir_input,
            reorganize_status: None,
            reorganizing: false,
            local_folders: Vec::new(),
            local_folder_input,
            scanning_local: false,
            syncing_yt: false,
            exclusions: Vec::new(),
            excl_name_input,
            excl_artist_input,
            backup_status: None,
            backup_busy: false,
            pending_restore_content: None,
            pending_restore_newer: Vec::new(),
            snapshot_cache_stats: HashMap::new(),
            artwork_cache_count: 0,
            artwork_cache_bytes: 0,
            local_plays_count: 0,
            clear_stats_confirm: false,
            home_shelves,
            json_editor_input,
            json_status: None,
            scrobble_pct_slider,
            lfm_status: AuthStatus::Unknown,
            lfm_username: String::new(),
            lfm_key_input,
            lfm_secret_input,
            lfm_handshake: None,
            lfm_editing_keys: false,
            lfm_error: None,
            lb_token_input,
            lb_server_input,
            lb_error: None,
            libre_user_input,
            libre_pass_input,
            libre_server_input,
            libre_error: None,
            scrobbler_busy: false,
            addon_url_input,
            addon_statuses: Vec::new(),
            addon_checking: false,
            addon_error: None,
            audio_cache_used: 0,
            audio_cache_max: audio_cache_max_bytes(),
            checking_update: false,
            update_info: None,
            update_checked_none: false,
            exporting_logs: false,
            remote,
            _subscriptions: subs,
        };
        view.refresh_async_state(cx);
        view
    }

    fn refresh_async_state(&mut self, cx: &mut Context<Self>) {
        let state = Arc::clone(&self.app_state);
        cx.spawn(async move |this, cx| {
            let spotify_connected = state.spotify_auth.connected().await;
            let lfm = state.auth_repo.state().await;
            let yt_conn = state.tube.connection();
            let yt_stale = state.tube.auth_stale();
            let yt_channels = if yt_conn.connected {
                state.tube.fetch_available_channels().await
            } else {
                Vec::new()
            };
            let audio_used = audio_cache_used_bytes().await;
            let audio_max = audio_cache_max_bytes();

            let state_db = Arc::clone(&state);
            let disk_info = tokio::task::spawn_blocking(move || {
                let profiles = load_yt_profiles(&state_db.secure);
                let folders = state_db.db.local_folders();
                let exclusions = state_db.db.list_exclusions();
                let cache_stats = state_db.db.cache_stats();
                let plays_count = state_db.db.local_plays_count();
                let art_cache = DiskArtworkCache::new(&state_db.app_support_dir);
                let art_count = art_cache.object_count();
                let art_bytes = art_cache.total_bytes();
                (
                    profiles,
                    folders,
                    exclusions,
                    cache_stats,
                    plays_count,
                    art_count,
                    art_bytes,
                )
            })
            .await;

            let _ = this.update(cx, |view, cx| {
                view.spotify_connected = spotify_connected;
                view.lfm_status = lfm.status;
                view.lfm_username = lfm.username;
                view.yt_conn = yt_conn;
                view.yt_stale = yt_stale;
                view.yt_channels = yt_channels;
                view.audio_state = state.audio_output.state();
                view.audio_cache_used = audio_used;
                view.audio_cache_max = audio_max;
                if let Ok((
                    profiles,
                    folders,
                    exclusions,
                    cache_stats,
                    plays_count,
                    art_count,
                    art_bytes,
                )) = disk_info
                {
                    view.yt_profiles = profiles;
                    view.local_folders = folders;
                    view.exclusions = exclusions;
                    view.snapshot_cache_stats = cache_stats;
                    view.local_plays_count = plays_count;
                    view.artwork_cache_count = art_count;
                    view.artwork_cache_bytes = art_bytes;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_preset(&self, layout: UiThemeLayout) {
        if let Ok(payload) = serde_json::to_value(&layout) {
            self.event_bus.emit(CoreEvent::PluginEvent {
                plugin_id: "ui_theme_layout".to_string(),
                payload,
            });
        }
    }

    fn apply_theme_mode(&mut self, mode: &str, cx: &mut Context<Self>) {
        self.app_state.prefs.set_theme_mode(mode);
        let next_theme = match mode {
            "light" => {
                self.app_state.prefs.set_amoled(false);
                AppTheme::pearl()
            }
            "amoled" => {
                self.app_state.prefs.set_amoled(true);
                AppTheme::amoled()
            }
            "volt" => {
                self.app_state.prefs.set_amoled(false);
                AppTheme::volt()
            }
            "custom" => {
                self.app_state.prefs.set_amoled(false);
                let mut schema = self.theme.schema.clone();
                schema.preset_name = "Custom".to_string();
                AppTheme::from_schema(schema)
            }
            _ => {
                self.app_state.prefs.set_amoled(false);
                AppTheme::midnight()
            }
        };
        self.apply_preset(next_theme.into_schema());
        cx.notify();
    }

    fn apply_accent_hex(&mut self, hex: &str, cx: &mut Context<Self>) {
        let mut schema = self.theme.schema.clone();
        schema.preset_name = "Custom".to_string();
        schema.theme.accent = hex.to_string();
        schema.theme.karaoke_active_word = hex.to_string();
        if let Ok(raw_int) = i64::from_str_radix(hex.trim_start_matches('#'), 16) {
            self.app_state.prefs.set_accent_color(0xFF00_0000 | raw_int);
        }
        self.apply_preset(schema);
        cx.notify();
    }

    fn save_display_name(&mut self, cx: &mut Context<Self>) {
        let name = self.display_name_input.read(cx).value().trim().to_string();
        self.app_state.prefs.set_display_name(&name);
        self.app_handle.refresh_account_chrome(cx);
        self.app_handle.show_toast(
            ToastSeverity::Success,
            if name.is_empty() {
                "Cleared display name".to_string()
            } else {
                format!("Display name saved: {name}")
            },
            None,
            cx,
        );
        cx.notify();
    }

    fn set_language(&mut self, tag: &str, cx: &mut Context<Self>) {
        self.app_state.prefs.set_app_language_tag(tag);
        let lang = AppLanguage::from_tag(if tag.is_empty() { None } else { Some(tag) });
        let env_locale = std::env::var("LC_ALL")
            .ok()
            .filter(|v| !v.is_empty())
            .or_else(|| std::env::var("LANG").ok().filter(|v| !v.is_empty()));
        self.app_state
            .tube
            .set_hl(lang.innertube_hl_for_locale(env_locale.as_deref()));
        self.app_state
            .tube
            .set_gl(&lang.innertube_gl_for_locale(env_locale.as_deref()));
        let repo = Arc::clone(&self.app_state.search_repo);
        tokio::spawn(async move {
            repo.clear_memo().await;
        });
        self.app_handle.show_toast(
            ToastSeverity::Success,
            format!("Language set to {}", lang.english_name()),
            None,
            cx,
        );
        cx.notify();
    }

    fn filtered_search_hits(&self) -> Vec<&'static SettingsSearchItem> {
        let words: Vec<String> = self
            .search_query
            .to_lowercase()
            .split_whitespace()
            .map(ToString::to_string)
            .collect();
        if words.is_empty() {
            return Vec::new();
        }
        let mut hits: Vec<(u8, &'static SettingsSearchItem)> = Vec::new();
        for item in SEARCH_INDEX {
            let title = item.title.to_lowercase();
            let sub = item.subtitle.to_lowercase();
            let hay = format!(
                "{} {} {} {}",
                title,
                sub,
                item.keywords,
                item.section.label().to_lowercase()
            );
            if words.iter().all(|w| hay.contains(w)) {
                let score = if words.iter().all(|w| title.contains(w)) {
                    0
                } else if words.iter().all(|w| sub.contains(w)) {
                    1
                } else {
                    2
                };
                hits.push((score, item));
            }
        }
        hits.sort_by_key(|(s, _)| *s);
        hits.into_iter().take(8).map(|(_, i)| i).collect()
    }

    fn jump_to_hit(&mut self, item: &SettingsSearchItem, cx: &mut Context<Self>) {
        self.active_section = item.section;
        self.spotlight_id = Some(item.id);
        self.search_query.clear();
        if item.section == SettingsSection::Sources {
            self.refresh_addon_statuses(cx);
        }
        cx.notify();
    }

    fn connect_yt_cookies(&mut self, cx: &mut Context<Self>) {
        let raw = self.yt_cookie_input.read(cx).value().trim().to_string();
        if raw.is_empty() || self.yt_busy {
            return;
        }
        self.yt_busy = true;
        self.yt_error = None;
        cx.notify();
        let state = Arc::clone(&self.app_state);
        let handle = self.app_handle.clone();
        cx.spawn(async move |this, cx| {
            let res = state.tube.connect_as(&raw, "", "").await;
            match res {
                Ok(()) => {
                    let conn = state.tube.connection();
                    let _ = state
                        .tube
                        .fetch_account_info(true, &conn.active_page_id)
                        .await;
                    let channels = state.tube.fetch_available_channels().await;
                    let profiles = tokio::task::spawn_blocking({
                        let sec = Arc::clone(&state.secure);
                        move || load_yt_profiles(&sec)
                    })
                    .await
                    .unwrap_or_default();
                    state.event_bus.emit(CoreEvent::AuthStateChanged(
                        state.tube.connection().connected,
                    ));
                    let _ = cx.update(|cx| {
                        handle.show_toast(
                            ToastSeverity::Success,
                            "YouTube Music connected".to_string(),
                            None,
                            cx,
                        );
                    });
                    let _ = this.update(cx, |v, cx| {
                        v.yt_busy = false;
                        v.yt_conn = state.tube.connection();
                        v.yt_stale = state.tube.auth_stale();
                        v.yt_channels = channels;
                        v.yt_profiles = profiles;
                        cx.notify();
                    });
                }
                Err(e) => {
                    let _ = this.update(cx, |v, cx| {
                        v.yt_busy = false;
                        v.yt_error = Some(e.to_string());
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    fn switch_yt_identity(&mut self, account_id: String, page_id: String, cx: &mut Context<Self>) {
        if self.yt_busy {
            return;
        }
        self.yt_busy = true;
        self.yt_error = None;
        cx.notify();
        let state = Arc::clone(&self.app_state);
        let handle = self.app_handle.clone();
        cx.spawn(async move |this, cx| {
            let current = state.tube.connection();
            let res: Result<(), String> = if current.connected && current.account_id == account_id {
                state
                    .tube
                    .switch_channel(&page_id)
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            } else {
                let profiles = tokio::task::spawn_blocking({
                    let sec = Arc::clone(&state.secure);
                    move || load_yt_profiles(&sec)
                })
                .await
                .unwrap_or_default();
                if let Some(p) = profiles.into_iter().find(|p| p.account_id == account_id) {
                    if current.connected {
                        state.tube.sign_out().await;
                    }
                    state
                        .tube
                        .activate_saved_account(&p)
                        .await
                        .map_err(|e| e.to_string())
                } else {
                    Err("Saved profile not found".to_string())
                }
            };
            let channels = if res.is_ok() {
                state.tube.fetch_available_channels().await
            } else {
                Vec::new()
            };
            if res.is_ok() {
                state.event_bus.emit(CoreEvent::AuthStateChanged(
                    state.tube.connection().connected,
                ));
            }
            let _ = this.update(cx, |v, cx| {
                v.yt_busy = false;
                v.yt_conn = state.tube.connection();
                v.yt_stale = state.tube.auth_stale();
                if res.is_ok() {
                    v.yt_channels = channels;
                    handle.show_toast(
                        ToastSeverity::Success,
                        "Switched YouTube Music identity".to_string(),
                        None,
                        cx,
                    );
                } else if let Err(err) = res {
                    v.yt_error = Some(err);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn sign_out_yt(&mut self, remove_account_id: Option<String>, cx: &mut Context<Self>) {
        if self.yt_busy {
            return;
        }
        self.yt_busy = true;
        cx.notify();
        let state = Arc::clone(&self.app_state);
        cx.spawn(async move |this, cx| {
            if let Some(id) = remove_account_id {
                let _ = state.tube.remove_account(&id).await;
            } else {
                state.tube.sign_out().await;
            }
            let profiles = tokio::task::spawn_blocking({
                let sec = Arc::clone(&state.secure);
                move || load_yt_profiles(&sec)
            })
            .await
            .unwrap_or_default();
            state.event_bus.emit(CoreEvent::AuthStateChanged(
                state.tube.connection().connected,
            ));
            let _ = this.update(cx, |v, cx| {
                v.yt_busy = false;
                v.yt_conn = state.tube.connection();
                v.yt_stale = state.tube.auth_stale();
                v.yt_channels.clear();
                v.yt_profiles = profiles;
                cx.notify();
            });
        })
        .detach();
    }

    fn connect_spotify(&mut self, cx: &mut Context<Self>) {
        let raw = self.spotify_spdc_input.read(cx).value().trim().to_string();
        if raw.is_empty() || self.spotify_busy {
            return;
        }
        self.spotify_busy = true;
        self.spotify_error = None;
        cx.notify();
        let state = Arc::clone(&self.app_state);
        let handle = self.app_handle.clone();
        cx.spawn(async move |this, cx| {
            let check = state.spotify_auth.connect_with_sp_dc(&raw).await;
            let _ = this.update(cx, |v, cx| {
                v.spotify_busy = false;
                match check {
                    SpotifySessionCheck::Ok => {
                        v.spotify_connected = true;
                        v.spotify_error = None;
                        handle.show_toast(
                            ToastSeverity::Success,
                            "Spotify connected".to_string(),
                            None,
                            cx,
                        );
                    }
                    SpotifySessionCheck::Refused => {
                        v.spotify_error = Some(
                            "Cookie rejected or expired. Copy a fresh sp_dc value from open.spotify.com."
                                .to_string(),
                        );
                    }
                    SpotifySessionCheck::Missing => {
                        v.spotify_error = Some("Paste a valid sp_dc cookie value.".to_string());
                    }
                    SpotifySessionCheck::Unreachable => {
                        v.spotify_error = Some("Could not reach Spotify to verify sp_dc.".to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn disconnect_spotify(&mut self, cx: &mut Context<Self>) {
        if self.spotify_busy {
            return;
        }
        self.spotify_busy = true;
        cx.notify();
        let state = Arc::clone(&self.app_state);
        cx.spawn(async move |this, cx| {
            state.spotify_auth.disconnect().await;
            let _ = this.update(cx, |v, cx| {
                v.spotify_busy = false;
                v.spotify_connected = false;
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_audio_devices(&mut self, cx: &mut Context<Self>) {
        if self.audio_busy {
            return;
        }
        self.audio_busy = true;
        cx.notify();
        let audio = Arc::clone(&self.app_state.audio_output);
        cx.spawn(async move |this, cx| {
            audio.refresh_devices().await;
            let st = audio.state();
            let _ = this.update(cx, |v, cx| {
                v.audio_busy = false;
                v.audio_state = st;
                cx.notify();
            });
        })
        .detach();
    }

    fn select_audio_device(&mut self, id: String, cx: &mut Context<Self>) {
        let audio = Arc::clone(&self.app_state.audio_output);
        cx.spawn(async move |this, cx| {
            audio.select_device(&id).await;
            let st = audio.state();
            let _ = this.update(cx, |v, cx| {
                v.audio_state = st;
                cx.notify();
            });
        })
        .detach();
    }

    fn set_audio_exclusive(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let audio = Arc::clone(&self.app_state.audio_output);
        cx.spawn(async move |this, cx| {
            audio.set_exclusive(enabled).await;
            let st = audio.state();
            let _ = this.update(cx, |v, cx| {
                v.audio_state = st;
                cx.notify();
            });
        })
        .detach();
    }

    fn set_audio_bit_perfect(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.app_state.prefs.set_bit_perfect(enabled);
        let audio = Arc::clone(&self.app_state.audio_output);
        cx.spawn(async move |this, cx| {
            audio.set_bit_perfect(enabled).await;
            let st = audio.state();
            let _ = this.update(cx, |v, cx| {
                v.audio_state = st;
                cx.notify();
            });
        })
        .detach();
    }

    fn pick_download_dir(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose download folder".into()),
        });
        let prefs = Arc::clone(&self.app_state.prefs);
        let input = self.download_dir_input.clone();
        let win_handle = window.window_handle();
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let dir_str = path.to_string_lossy().into_owned();
            prefs.set_download_dir(&dir_str);
            let _ = cx.update_window(win_handle, |_, win, cx| {
                let _ = input.update(cx, |inp, cx| {
                    inp.set_value(dir_str.clone(), win, cx);
                });
            });
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    fn reorganize_downloads(&mut self, cx: &mut Context<Self>) {
        if self.reorganizing {
            return;
        }
        self.reorganizing = true;
        self.reorganize_status = Some("Reorganizing downloads...".to_string());
        cx.notify();
        let dl = Arc::clone(&self.app_state.downloads);
        let handle = self.app_handle.clone();
        cx.spawn(async move |this, cx| {
            let res = tokio::task::spawn_blocking(move || dl.reorganize()).await;
            let _ = this.update(cx, |v, cx| {
                v.reorganizing = false;
                if let Ok((moved, skipped)) = res {
                    let msg = format!("Moved {moved} files, skipped {skipped}.");
                    v.reorganize_status = Some(msg.clone());
                    handle.show_toast(
                        ToastSeverity::Success,
                        "Downloads reorganized",
                        Some(msg),
                        cx,
                    );
                } else {
                    v.reorganize_status = Some("Reorganize failed.".to_string());
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn pick_local_folder(&mut self, cx: &mut Context<Self>) {
        if self.scanning_local {
            return;
        }
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose music folder".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |v, cx| v.add_local_folder_path(path, cx));
        })
        .detach();
    }

    fn add_local_folder_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.scanning_local {
            return;
        }
        self.scanning_local = true;
        cx.notify();
        let state = Arc::clone(&self.app_state);
        let handle = self.app_handle.clone();
        cx.spawn(async move |this, cx| {
            let res = tokio::task::spawn_blocking(move || {
                if !path.is_dir() {
                    return Err(format!("Folder does not exist: {}", path.display()));
                }
                let lib = LocalMusicLibrary::new(&state.db, &state.app_support_dir);
                let count = lib.add_folder(&path, &state.playlists, |_| {});
                let folders = state.db.local_folders();
                Ok((count, folders))
            })
            .await;
            let _ = this.update(cx, |v, cx| {
                v.scanning_local = false;
                match res {
                    Ok(Ok((count, folders))) => {
                        v.local_folders = folders;
                        handle.show_toast(
                            ToastSeverity::Success,
                            format!("Indexed {count} local tracks"),
                            None,
                            cx,
                        );
                    }
                    Ok(Err(e)) => {
                        handle.show_toast(ToastSeverity::Error, "Folder error", Some(e), cx);
                    }
                    Err(e) => {
                        handle.show_toast(
                            ToastSeverity::Error,
                            "Scan failed",
                            Some(e.to_string()),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn rescan_local_folders(&mut self, cx: &mut Context<Self>) {
        if self.scanning_local {
            return;
        }
        self.scanning_local = true;
        cx.notify();
        let state = Arc::clone(&self.app_state);
        let handle = self.app_handle.clone();
        cx.spawn(async move |this, cx| {
            let count = tokio::task::spawn_blocking(move || {
                let lib = LocalMusicLibrary::new(&state.db, &state.app_support_dir);
                lib.rescan(&state.playlists, |_| {})
            })
            .await
            .unwrap_or(0);
            let _ = this.update(cx, |v, cx| {
                v.scanning_local = false;
                handle.show_toast(
                    ToastSeverity::Success,
                    format!("Rescanned {count} local tracks"),
                    None,
                    cx,
                );
                cx.notify();
            });
        })
        .detach();
    }

    fn forget_local_folder(&mut self, folder: String, cx: &mut Context<Self>) {
        if self.scanning_local {
            return;
        }
        self.scanning_local = true;
        cx.notify();
        let state = Arc::clone(&self.app_state);
        cx.spawn(async move |this, cx| {
            let folders = tokio::task::spawn_blocking(move || {
                let lib = LocalMusicLibrary::new(&state.db, &state.app_support_dir);
                lib.forget_folder(&folder, &state.playlists, |_| {});
                state.db.local_folders()
            })
            .await
            .unwrap_or_default();
            let _ = this.update(cx, |v, cx| {
                v.scanning_local = false;
                v.local_folders = folders;
                cx.notify();
            });
        })
        .detach();
    }

    fn export_backup(&mut self, cx: &mut Context<Self>) {
        if self.backup_busy {
            return;
        }
        self.backup_busy = true;
        self.backup_status = Some("Building backup...".to_string());
        cx.notify();
        let state = Arc::clone(&self.app_state);
        let handle = self.app_handle.clone();
        cx.spawn(async move |this, cx| {
            let res = tokio::task::spawn_blocking(move || {
                let repo = BackupRepository::new();
                let json = repo.build(&state.prefs, &state.db, &state.playlists.all());
                let dest_dir = dirs::download_dir()
                    .or_else(dirs::desktop_dir)
                    .unwrap_or_else(|| state.app_support_dir.clone());
                let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
                let dest = dest_dir.join(format!("lastwave-backup-{stamp}.json"));
                repo.write_file(&dest, &json).map(|()| dest)
            })
            .await;

            let _ = this.update(cx, |v, cx| {
                v.backup_busy = false;
                match res {
                    Ok(Ok(path)) => {
                        let p = path.to_string_lossy().into_owned();
                        LogBundle::reveal_file(&path);
                        v.backup_status = Some(format!("Saved backup to {p}"));
                        handle.show_toast(ToastSeverity::Success, "Backup exported", Some(p), cx);
                    }
                    Ok(Err(e)) => {
                        v.backup_status = Some(format!("Export failed: {e}"));
                    }
                    Err(e) => {
                        v.backup_status = Some(format!("Export failed: {e}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn pick_and_import_backup(&mut self, cx: &mut Context<Self>) {
        if self.backup_busy {
            return;
        }
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Select LastWave backup (.json)".into()),
        });
        let state = Arc::clone(&self.app_state);
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let Ok(content) = tokio::fs::read_to_string(&path).await else {
                let _ = this.update(cx, |v, cx| {
                    v.backup_status = Some("Could not read selected backup file.".to_string());
                    cx.notify();
                });
                return;
            };
            let preview_res = tokio::task::spawn_blocking({
                let state = Arc::clone(&state);
                let content = content.clone();
                move || {
                    let repo = BackupRepository::new();
                    repo.read(&content, &state.playlists.all())
                }
            })
            .await;

            match preview_res {
                Ok(BackupRead::Ok(preview)) => {
                    if !preview.newer_local.is_empty() {
                        let titles: Vec<String> = preview
                            .newer_local
                            .iter()
                            .map(|p| p.title.clone())
                            .collect();
                        let _ = this.update(cx, |v, cx| {
                            v.pending_restore_content = Some(content);
                            v.pending_restore_newer = titles;
                            cx.notify();
                        });
                    } else {
                        let _ = this.update(cx, |v, cx| {
                            v.apply_backup_restore(content, false, cx);
                        });
                    }
                }
                Ok(BackupRead::Unsupported) => {
                    let _ = this.update(cx, |v, cx| {
                        v.backup_status =
                            Some("Backup schema is newer than this app version.".to_string());
                        cx.notify();
                    });
                }
                _ => {
                    let _ = this.update(cx, |v, cx| {
                        v.backup_status =
                            Some("That file is not a valid LastWave backup.".to_string());
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    fn apply_backup_restore(
        &mut self,
        content: String,
        overwrite_newer: bool,
        cx: &mut Context<Self>,
    ) {
        self.pending_restore_content = None;
        self.pending_restore_newer.clear();
        self.backup_busy = true;
        cx.notify();
        let state = Arc::clone(&self.app_state);
        let handle = self.app_handle.clone();
        cx.spawn(async move |this, cx| {
            let res = tokio::task::spawn_blocking(move || {
                let repo = BackupRepository::new();
                repo.restore_file(
                    &content,
                    &state.prefs,
                    &state.db,
                    &state.playlists,
                    overwrite_newer,
                )
            })
            .await;
            let _ = this.update(cx, |v, cx| {
                v.backup_busy = false;
                match res {
                    Ok(Ok(count)) => {
                        let msg = format!("Restored backup ({count} playlists).");
                        v.backup_status = Some(msg.clone());
                        handle.show_toast(ToastSeverity::Success, "Backup restored", Some(msg), cx);
                        v.refresh_async_state(cx);
                    }
                    Ok(Err(e)) => {
                        v.backup_status = Some(e);
                    }
                    Err(e) => {
                        v.backup_status = Some(e.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn clear_snapshot_caches(&mut self, cx: &mut Context<Self>) {
        let db = Arc::clone(&self.app_state.db);
        cx.spawn(async move |this, cx| {
            let stats = tokio::task::spawn_blocking(move || {
                db.cache_clear(None);
                db.cache_stats()
            })
            .await
            .unwrap_or_default();
            let _ = this.update(cx, |v, cx| {
                v.snapshot_cache_stats = stats;
                cx.notify();
            });
        })
        .detach();
    }

    fn clear_artwork_disk_cache(&mut self, cx: &mut Context<Self>) {
        let dir = self.app_state.app_support_dir.clone();
        cx.spawn(async move |this, cx| {
            let (cnt, bytes) = tokio::task::spawn_blocking(move || {
                let cache = DiskArtworkCache::new(&dir);
                cache.clear();
                (cache.object_count(), cache.total_bytes())
            })
            .await
            .unwrap_or((0, 0));
            let _ = this.update(cx, |v, cx| {
                v.artwork_cache_count = cnt;
                v.artwork_cache_bytes = bytes;
                cx.notify();
            });
        })
        .detach();
    }

    fn clear_local_stats_now(&mut self, cx: &mut Context<Self>) {
        self.clear_stats_confirm = false;
        let db = Arc::clone(&self.app_state.db);
        let handle = self.app_handle.clone();
        cx.spawn(async move |this, cx| {
            let deleted = tokio::task::spawn_blocking(move || db.clear_local_stats())
                .await
                .unwrap_or(0);
            let _ = this.update(cx, |v, cx| {
                v.local_plays_count = 0;
                handle.show_toast(
                    ToastSeverity::Info,
                    format!("Cleared {deleted} local play records"),
                    None,
                    cx,
                );
                cx.notify();
            });
        })
        .detach();
    }

    fn move_shelf(&mut self, idx: usize, delta: isize, cx: &mut Context<Self>) {
        let target = idx as isize + delta;
        if target < 0 || target >= self.home_shelves.len() as isize {
            return;
        }
        self.home_shelves.swap(idx, target as usize);
        save_home_shelves(&self.app_state, &self.home_shelves);
        cx.notify();
    }

    fn toggle_shelf(&mut self, idx: usize, cx: &mut Context<Self>) {
        if let Some(item) = self.home_shelves.get_mut(idx) {
            item.visible = !item.visible;
            save_home_shelves(&self.app_state, &self.home_shelves);
            cx.notify();
        }
    }

    fn sync_json_editor_from_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Ok(pretty) = self.theme.schema.to_json_pretty() {
            self.json_editor_input.update(cx, |inp, cx| {
                inp.set_value(pretty, window, cx);
            });
            self.json_status = Some((true, "Synced JSON editor from active theme.".to_string()));
            cx.notify();
        }
    }

    fn apply_json_from_editor(&mut self, cx: &mut Context<Self>) {
        let raw = self.json_editor_input.read(cx).value().to_string();
        match UiThemeLayout::from_json_str(&raw) {
            Ok(layout) => {
                self.json_status = Some((true, format!("Applied \"{}\"", layout.preset_name)));
                self.apply_preset(layout);
                self.app_handle.show_toast(
                    ToastSeverity::Success,
                    "Applied custom theme JSON".to_string(),
                    None,
                    cx,
                );
            }
            Err(err) => {
                let msg = format!("Invalid JSON: {err}");
                self.json_status = Some((false, msg.clone()));
                self.app_handle
                    .show_toast(ToastSeverity::Error, "Theme JSON error", Some(msg), cx);
            }
        }
        cx.notify();
    }

    fn reload_theme_json_from_disk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.app_state.app_support_dir.join("ui_theme_layout.json");
        let win_handle = window.window_handle();
        let editor = self.json_editor_input.clone();
        let bus = self.event_bus.clone();
        let handle = self.app_handle.clone();
        cx.spawn(
            async move |this, cx| match tokio::fs::read_to_string(&path).await {
                Ok(raw) => match UiThemeLayout::from_json_str(&raw) {
                    Ok(layout) => {
                        let pretty = layout.to_json_pretty().unwrap_or(raw);
                        if let Ok(payload) = serde_json::to_value(&layout) {
                            bus.emit(CoreEvent::PluginEvent {
                                plugin_id: "ui_theme_layout".to_string(),
                                payload,
                            });
                        }
                        let _ = cx.update_window(win_handle, |_, win, cx| {
                            let _ = editor.update(cx, |inp, cx| inp.set_value(pretty, win, cx));
                        });
                        let _ = this.update(cx, |v, cx| {
                            v.json_status = Some((true, format!("Reloaded {}", path.display())));
                            handle.show_toast(
                                ToastSeverity::Success,
                                "Reloaded ui_theme_layout.json",
                                None,
                                cx,
                            );
                            cx.notify();
                        });
                    }
                    Err(err) => {
                        let msg = format!("Invalid JSON in {}: {err}", path.display());
                        let _ = this.update(cx, |v, cx| {
                            v.json_status = Some((false, msg.clone()));
                            handle.show_toast(
                                ToastSeverity::Error,
                                "Theme JSON error",
                                Some(msg),
                                cx,
                            );
                            cx.notify();
                        });
                    }
                },
                Err(err) => {
                    let msg = format!("Could not read {}: {err}", path.display());
                    let _ = this.update(cx, |v, cx| {
                        v.json_status = Some((false, msg.clone()));
                        handle.show_toast(ToastSeverity::Warning, "File not found", Some(msg), cx);
                        cx.notify();
                    });
                }
            },
        )
        .detach();
    }

    fn export_theme_json_to_disk(&mut self, cx: &mut Context<Self>) {
        let raw = self.json_editor_input.read(cx).value().to_string();
        let layout = match UiThemeLayout::from_json_str(&raw) {
            Ok(l) => l,
            Err(err) => {
                let msg = format!("Fix JSON before exporting: {err}");
                self.json_status = Some((false, msg.clone()));
                self.app_handle.show_toast(
                    ToastSeverity::Error,
                    "Invalid Theme JSON",
                    Some(msg),
                    cx,
                );
                cx.notify();
                return;
            }
        };
        let path = self.app_state.app_support_dir.join("ui_theme_layout.json");
        let json = layout.to_json_pretty().unwrap_or(raw);
        let handle = self.app_handle.clone();
        cx.spawn(async move |this, cx| {
            let res = tokio::fs::write(&path, json).await;
            let _ = this.update(cx, |v, cx| {
                match res {
                    Ok(()) => {
                        let msg = format!("Exported to {}", path.display());
                        v.json_status = Some((true, msg.clone()));
                        handle.show_toast(
                            ToastSeverity::Success,
                            "Saved ui_theme_layout.json",
                            Some(msg),
                            cx,
                        );
                    }
                    Err(e) => {
                        let msg = format!("Write failed: {e}");
                        v.json_status = Some((false, msg.clone()));
                        handle.show_toast(ToastSeverity::Error, "Export failed", Some(msg), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save_lastfm_keys(&mut self, cx: &mut Context<Self>) {
        if self.scrobbler_busy {
            return;
        }
        let key = self.lfm_key_input.read(cx).value().trim().to_string();
        let secret = self.lfm_secret_input.read(cx).value().trim().to_string();
        self.scrobbler_busy = true;
        self.lfm_error = None;
        cx.notify();
        let repo = Arc::clone(&self.app_state.auth_repo);
        cx.spawn(async move |this, cx| {
            let res = repo.save_custom_keys(&key, &secret).await;
            let st = repo.state().await;
            let _ = this.update(cx, |v, cx| {
                v.scrobbler_busy = false;
                v.lfm_status = st.status;
                v.lfm_username = st.username;
                match res {
                    Ok(()) => {
                        v.lfm_editing_keys = false;
                    }
                    Err(e) => {
                        v.lfm_error = Some(e.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn begin_lastfm_web_auth(&mut self, cx: &mut Context<Self>) {
        if self.scrobbler_busy {
            return;
        }
        self.scrobbler_busy = true;
        self.lfm_error = None;
        cx.notify();
        let repo = Arc::clone(&self.app_state.auth_repo);
        cx.spawn(async move |this, cx| {
            let res = repo.begin_web_auth().await;
            let _ = this.update(cx, |v, cx| {
                v.scrobbler_busy = false;
                match res {
                    Ok(hs) => {
                        cx.open_url(&hs.url);
                        v.lfm_handshake = Some(hs);
                    }
                    Err(e) => {
                        v.lfm_error = Some(e.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn finish_lastfm_web_auth(&mut self, cx: &mut Context<Self>) {
        let Some(hs) = self.lfm_handshake.clone() else {
            return;
        };
        if self.scrobbler_busy {
            return;
        }
        self.scrobbler_busy = true;
        self.lfm_error = None;
        cx.notify();
        let repo = Arc::clone(&self.app_state.auth_repo);
        cx.spawn(async move |this, cx| {
            let res = repo.complete_web_auth(&hs.token).await;
            let st = repo.state().await;
            let _ = this.update(cx, |v, cx| {
                v.scrobbler_busy = false;
                v.lfm_status = st.status;
                v.lfm_username = st.username;
                if res.is_ok() && v.lfm_status == AuthStatus::SignedIn {
                    v.lfm_handshake = None;
                } else {
                    v.lfm_error = Some(
                        "Not approved yet — approve LastWave in your browser, then click Finish."
                            .to_string(),
                    );
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn connect_listenbrainz(&mut self, cx: &mut Context<Self>) {
        let token = self.lb_token_input.read(cx).value().trim().to_string();
        let server = self.lb_server_input.read(cx).value().trim().to_string();
        if token.is_empty() || self.scrobbler_busy {
            return;
        }
        self.scrobbler_busy = true;
        self.lb_error = None;
        cx.notify();
        let lb = Arc::clone(&self.app_state.listen_brainz);
        cx.spawn(async move |this, cx| {
            let err = lb.connect(&token, &server).await;
            let _ = this.update(cx, |v, cx| {
                v.scrobbler_busy = false;
                v.lb_error = err;
                cx.notify();
            });
        })
        .detach();
    }

    fn connect_librefm(&mut self, cx: &mut Context<Self>) {
        let user = self.libre_user_input.read(cx).value().trim().to_string();
        let pass = self.libre_pass_input.read(cx).value().to_string();
        let server = self.libre_server_input.read(cx).value().trim().to_string();
        if user.is_empty() || pass.is_empty() || self.scrobbler_busy {
            return;
        }
        self.scrobbler_busy = true;
        self.libre_error = None;
        cx.notify();
        let lf = Arc::clone(&self.app_state.libre_fm);
        cx.spawn(async move |this, cx| {
            let err = lf.connect(&user, &pass, &server).await;
            let _ = this.update(cx, |v, cx| {
                v.scrobbler_busy = false;
                v.libre_error = err;
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_addon_statuses(&mut self, cx: &mut Context<Self>) {
        let state = Arc::clone(&self.app_state);
        cx.spawn(async move |this, cx| {
            let urls = state.prefs.addon_urls();
            let quotas = state.addons.quota_snapshot();
            let mut rows = Vec::with_capacity(urls.len());
            for raw in urls {
                let parsed = AddonApi::parse_addon_url(&raw);
                let root = parsed
                    .as_ref()
                    .map(|p| p.root.clone())
                    .unwrap_or_else(|| raw.clone());
                let has_token = !AddonApi::token_of_root(&root).is_empty();
                let manifest = if parsed.is_some() {
                    state.addons.manifest_for(&root).await.ok()
                } else {
                    None
                };
                let quota = quotas.get(&root).copied();
                rows.push(AddonStatusRow {
                    url: raw,
                    root,
                    has_token,
                    reachable: manifest.is_some(),
                    manifest,
                    quota,
                });
            }
            let used = audio_cache_used_bytes().await;
            let max = audio_cache_max_bytes();
            let _ = this.update(cx, |v, cx| {
                v.addon_statuses = rows;
                v.audio_cache_used = used;
                v.audio_cache_max = max;
                cx.notify();
            });
        })
        .detach();
    }

    fn add_addon_from_input(&mut self, cx: &mut Context<Self>) {
        let raw = self.addon_url_input.read(cx).value().trim().to_string();
        if raw.is_empty() || self.addon_checking {
            return;
        }
        let Some(parsed) = AddonApi::parse_addon_url(&raw) else {
            self.addon_error =
                Some("Expected https://host/a/<token>/ or https://host/.".to_string());
            cx.notify();
            return;
        };
        self.addon_checking = true;
        self.addon_error = None;
        cx.notify();
        let state = Arc::clone(&self.app_state);
        let handle = self.app_handle.clone();
        cx.spawn(
            async move |this, cx| match state.addons.manifest_for(&parsed.root).await {
                Ok(manifest) => {
                    let mut urls = state.prefs.addon_urls();
                    if !urls.iter().any(|u| u.eq_ignore_ascii_case(&parsed.root)) {
                        urls.push(parsed.root.clone());
                        state.prefs.set_addon_urls(&urls);
                    }
                    state.prefs.set_addon_enabled(&parsed.root, true);
                    state.prefs.set_addons_enabled(true);
                    state.addons.clear_stream_cache();
                    let _ = this.update(cx, |v, cx| {
                        v.addon_checking = false;
                        v.addon_error = None;
                        handle.show_toast(
                            ToastSeverity::Success,
                            format!("Added addon \"{}\"", manifest.name),
                            None,
                            cx,
                        );
                        v.refresh_addon_statuses(cx);
                        cx.notify();
                    });
                }
                Err(err) => {
                    let _ = this.update(cx, |v, cx| {
                        v.addon_checking = false;
                        v.addon_error = Some(format!("Manifest check failed: {err}"));
                        cx.notify();
                    });
                }
            },
        )
        .detach();
    }

    fn clear_audio_cache(&mut self, cx: &mut Context<Self>) {
        let state = Arc::clone(&self.app_state);
        cx.spawn(async move |this, cx| {
            let dir = assembled_dir();
            if dir.exists() {
                if let Ok(mut entries) = tokio::fs::read_dir(&dir).await {
                    while let Ok(Some(entry)) = entries.next_entry().await {
                        let p = entry.path();
                        let _ = tokio::fs::remove_file(&p).await;
                    }
                }
            }
            state.addons.clear_stream_cache();
            let used = audio_cache_used_bytes().await;
            let _ = this.update(cx, |v, cx| {
                v.audio_cache_used = used;
                cx.notify();
            });
        })
        .detach();
    }

    fn check_updates(&mut self, cx: &mut Context<Self>) {
        if self.checking_update {
            return;
        }
        self.checking_update = true;
        self.update_checked_none = false;
        cx.notify();
        let svc = Arc::clone(&self.app_state.update_service);
        cx.spawn(async move |this, cx| {
            let info = svc.check_for_update().await;
            let _ = this.update(cx, |v, cx| {
                v.checking_update = false;
                v.update_checked_none = info.is_none();
                v.update_info = info;
                cx.notify();
            });
        })
        .detach();
    }

    fn export_diagnostics_logs(&mut self, cx: &mut Context<Self>) {
        if self.exporting_logs {
            return;
        }
        self.exporting_logs = true;
        cx.notify();
        let state = Arc::clone(&self.app_state);
        let handle = self.app_handle.clone();
        cx.spawn(async move |this, cx| {
            let res = tokio::task::spawn_blocking(move || {
                let snap = state.playback.snapshot();
                let audio = state.audio_output.state();
                let stats = state.db.get_local_stats_summary(None, None);
                let plays = stats.map(|s| s.total_plays).unwrap_or(0);
                let cache_entries: i64 = state.db.cache_stats().values().map(|s| s.entries).sum();
                let report = format!(
                    "LastWave Desktop Diagnostics\n\
                     Version: {APP_VERSION}\n\
                     OS: {} ({})\n\
                     App Support Dir: {}\n\
                     Previous Exit Clean: {}\n\
                     Quality: lossless_quality={} prefer_lossless={}\n\
                     Audio Output: selected={} exclusive={} bit_perfect={} devices={}\n\
                     Stats & Cache: local_plays={plays} cache_entries={cache_entries}\n\
                     Player: playing={} buffering={} pos_ms={} dur_ms={} queue_len={}\n\n\
                     --- PlayDiag ---\n{}\n",
                    std::env::consts::OS,
                    std::env::consts::ARCH,
                    state.app_support_dir.display(),
                    DiagnosticsLog::previous_exit_clean(),
                    state.prefs.lossless_quality(),
                    state.prefs.prefer_lossless(),
                    audio.selected_id,
                    audio.exclusive_requested,
                    audio.bit_perfect_requested,
                    audio.devices.len(),
                    snap.is_playing,
                    snap.is_buffering,
                    snap.position_ms,
                    snap.duration_ms,
                    snap.queue.len(),
                    PlayDiag::dump(),
                );
                let dest_dir = dirs::download_dir()
                    .or_else(dirs::desktop_dir)
                    .unwrap_or_else(|| state.app_support_dir.clone());
                let dest = dest_dir.join(LogBundle::suggested_name(None));
                let saved = LogBundle::export_to_path(&report, &dest)?;
                LogBundle::reveal_file(&saved);
                Ok::<String, std::io::Error>(saved.to_string_lossy().into_owned())
            })
            .await;
            let _ = this.update(cx, |v, cx| {
                v.exporting_logs = false;
                match res {
                    Ok(Ok(path)) => {
                        handle.show_toast(
                            ToastSeverity::Success,
                            "Diagnostic logs exported",
                            Some(path),
                            cx,
                        );
                    }
                    Ok(Err(e)) => {
                        handle.show_toast(
                            ToastSeverity::Error,
                            "Log export failed",
                            Some(e.to_string()),
                            cx,
                        );
                    }
                    Err(e) => {
                        handle.show_toast(
                            ToastSeverity::Error,
                            "Log export failed",
                            Some(e.to_string()),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_logs_folder(&self) {
        let dir = DiagnosticsLog::session_files()
            .into_iter()
            .next()
            .and_then(|p| p.parent().map(PathBuf::from))
            .unwrap_or_else(|| self.app_state.app_support_dir.join("logs"));
        let _ = std::fs::create_dir_all(&dir);
        LogBundle::open_folder(&dir);
    }

    // Rendering helpers

    fn card_group(
        &self,
        id: &'static str,
        title: &str,
        subtitle: &str,
        children: Vec<AnyElement>,
    ) -> AnyElement {
        let theme = &self.theme;
        let highlighted = self.spotlight_id == Some(id);
        div()
            .id(id)
            .w_full()
            .rounded(px(theme.radius_floating.max(14.0)))
            .bg(theme.card_fill)
            .border_1()
            .border_color(if highlighted { theme.accent } else { theme.border_soft })
            .px(px(20.0))
            .pt(px(16.0))
            .pb(px(18.0))
            .flex()
            .flex_col()
            .child(
                div()
                    .text_size(px(crate::components::typography::SUBTITLE))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.text_primary)
                    .child(title.to_string()),
            )
            .child(
                div()
                    .mt(px(1.0))
                    .text_size(px(12.0))
                    .text_color(theme.text_secondary)
                    .child(subtitle.to_string()),
            )
            .child(
                div()
                    .mt(px(12.0))
                    .pt(px(12.0))
                    .border_t_1()
                    .border_color(theme.border_soft)
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .children(children),
            )
            .into_any_element()
    }

    fn toggle_row(
        &self,
        id: &'static str,
        title: &str,
        subtitle: &str,
        checked: bool,
        disabled: bool,
        on_toggle: impl Fn(&mut Self, bool, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .py_1()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(
                        div()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child(title.to_string()),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.text_secondary)
                            .child(subtitle.to_string()),
                    ),
            )
            .child(
                crate::components::controls::LwSwitch::new(id, theme)
                    .checked(checked)
                    .disabled(disabled)
                    .on_toggle(cx.listener(move |this, next: &bool, window, cx| {
                        on_toggle(this, *next, window, cx);
                    })),
            )
            .into_any_element()
    }

    fn chip_btn(
        &self,
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        active: bool,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        crate::components::controls::LwButton::new(id, &self.theme)
            .chip()
            .small()
            .active(active)
            .label(label)
            .on_click(cx.listener(move |this, _, window, cx| on_click(this, window, cx)))
            .into_any_element()
    }

    fn section_nav_chip(
        &self,
        i: usize,
        sec: SettingsSection,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        crate::components::controls::LwButton::new(
            format!("settings-chip-{i}"),
            &self.theme,
        )
        .chip()
        .small()
        .active(self.active_section == sec)
        .label(sec.label())
        .on_click(cx.listener(move |this, _, _, cx| {
            this.active_section = sec;
            this.spotlight_id = None;
            if sec == SettingsSection::Sources {
                this.refresh_addon_statuses(cx);
            }
            cx.notify();
        }))
        .into_any_element()
    }

    // Section renderers

    fn render_general(&self, cx: &mut Context<Self>) -> AnyElement {
        let prefs = &self.app_state.prefs;
        let theme = &self.theme;
        let current_lang = prefs.app_language_tag();
        let current_scale = prefs.ui_scale();
        let perf_mode = prefs.get_bool("lw_performance_mode").unwrap_or(false);
        let reduce_motion = prefs.get_bool("lw_reduce_motion").unwrap_or(false);

        let behaviour = self.card_group(
            "general.behaviour",
            "Behaviour & Profile",
            "Display name, startup and window defaults",
            {
                let mut rows = vec![
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(TextInput::new(&self.display_name_input)),
                    )
                    .child(
                        LwButton::new("save-display-name", theme)
                            .primary()
                            .label("Save Name")
                            .on_click(cx.listener(|this, _, _, cx| this.save_display_name(cx))),
                    )
                    .into_any_element(),
                self.toggle_row(
                    "sw-close-to-tray",
                    "Close button minimizes to tray",
                    "Keep playback running in the background when closed",
                    prefs.close_to_tray(),
                    false,
                    |this, v, _, cx| {
                        this.app_state.prefs.set_close_to_tray(v);
                        cx.notify();
                    },
                    cx,
                ),
                self.toggle_row(
                    "sw-reduce-motion",
                    "Reduce motion",
                    "Minimize entrances, spring physics and animated transitions",
                    reduce_motion,
                    false,
                    |this, v, _, cx| {
                        this.app_state.prefs.set_bool("lw_reduce_motion", v);
                        crate::components::motion::apply_prefs(&this.app_state.prefs);
                        cx.notify();
                    },
                    cx,
                ),
                self.toggle_row(
                    "sw-modern-titlebar",
                    "Modern top bar",
                    "Custom title bar and window controls; off uses the legacy native title bar (restart to apply)",
                    prefs.get_bool("lw_modern_titlebar").unwrap_or(true),
                    false,
                    |this, v, _, cx| {
                        this.app_state.prefs.set_bool("lw_modern_titlebar", v);
                        cx.notify();
                    },
                    cx,
                ),
                ];
                // Other platforms scale windows themselves; see `gpui::set_ui_zoom`.
                if cfg!(windows) {
                    rows.push(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .child("Interface scale (restart to apply)"),
                        )
                        .child(div().flex().flex_wrap().gap_1p5().children(
                            UI_SCALE_OPTIONS.into_iter().enumerate().map(|(i, scale)| {
                                let active = (current_scale - scale).abs() < 0.02;
                                self.chip_btn(
                                    format!("ui-scale-{i}"),
                                    format!("{}%", (scale * 100.0).round() as i32),
                                    active,
                                    move |this, _, cx| {
                                        this.app_state.prefs.set_ui_scale(scale);
                                        cx.notify();
                                    },
                                    cx,
                                )
                            }),
                        ))
                        .into_any_element()
                    );
                }
                rows
            },
        );

        let mut perf_children = vec![
            self.toggle_row(
                "sw-perf-mode",
                "Performance Mode",
                "Optimizes blurs, video covers and background animations for smooth playback",
                perf_mode,
                false,
                |this, v, _, cx| {
                    this.app_state.prefs.set_bool("lw_performance_mode", v);
                    // Performance mode forces solid surfaces and kills ambient.
                    this.apply_preset(this.theme.schema.clone());
                    cx.notify();
                },
                cx,
            ),
            div().flex().child(LwButton::new("toggle-perf-details", theme)
                .ghost()
                .label(if self.perf_details_open {
                    "Hide optimization details"
                } else {
                    "Show optimization details"
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.perf_details_open = !this.perf_details_open;
                    cx.notify();
                })))
                .into_any_element(),
        ];
        if self.perf_details_open {
            perf_children.push(
                div()
                    .rounded(px(8.0))
                    .bg(theme.surface_overlay)
                    .border_1()
                    .border_color(theme.border)
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child("Optimizes 5 visual-heavy tasks without affecting audio quality:"),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.text_secondary)
                            .child("• Glass Blur & Shaders\n• Background Video Artwork (Canvas)\n• Background Mesh & Glow\n• Animated Syllable Lyrics\n• Audio Visualizer Bars"),
                    )
                    .into_any_element(),
            );
        }
        let perf_card = self.card_group(
            "general.performance",
            "Performance Mode",
            "Smooth 60fps UI on integrated GPUs",
            perf_children,
        );

        let lang_card = self.card_group(
            "general.language",
            "Language",
            "Language and region of YouTube Music results; the app itself is English for now",
            vec![div()
                .flex()
                .flex_wrap()
                .gap_1p5()
                .children(AppLanguage::ALL.iter().enumerate().map(|(i, lang)| {
                    let tag = lang.tag();
                    let active = current_lang.eq_ignore_ascii_case(tag);
                    self.chip_btn(
                        format!("lang-{i}"),
                        lang.native_display_name(),
                        active,
                        move |this, _, cx| this.set_language(tag, cx),
                        cx,
                    )
                }))
                .into_any_element()],
        );

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(behaviour)
            .child(perf_card)
            .child(lang_card)
            .into_any_element()
    }

    fn render_integrations(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let prefs = &self.app_state.prefs;

        // YouTube Music card
        let mut ytm_children = Vec::new();
        if self.yt_conn.connected {
            let display_name = if !self.yt_conn.account_name.is_empty() {
                self.yt_conn.account_name.clone()
            } else if !self.yt_conn.profile_email.is_empty() {
                self.yt_conn.profile_email.clone()
            } else {
                "YouTube Music Account".to_string()
            };
            ytm_children.push(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(artwork_tile(
                        &self.artwork,
                        (!self.yt_conn.photo_url.is_empty())
                            .then_some(self.yt_conn.photo_url.as_str()),
                        &display_name,
                        44.0,
                        22.0,
                        theme,
                        cx,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child(display_name),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(if self.yt_stale {
                                        theme.warn
                                    } else {
                                        theme.success
                                    })
                                    .child(if self.yt_stale {
                                        "Session expired — reconnect cookies".to_string()
                                    } else if !self.yt_conn.profile_email.is_empty() {
                                        self.yt_conn.profile_email.clone()
                                    } else {
                                        "Connected".to_string()
                                    }),
                            ),
                    )
                    .child(
                        LwButton::new("yt-open-auth", theme)
                            .ghost()
                            .label("Manage")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.app_handle.navigate(Route::Auth, cx);
                            })),
                    )
                    .child(
                        LwButton::new("yt-signout-all", theme)
                            .ghost()
                            .label("Sign Out")
                            .disabled(self.yt_busy)
                            .on_click(cx.listener(|this, _, _, cx| this.sign_out_yt(None, cx))),
                    )
                    .into_any_element(),
            );

            if !self.yt_channels.is_empty() {
                let acc_id = self.yt_conn.account_id.clone();
                let active_page = self.yt_conn.active_page_id.clone();
                ytm_children.push(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_secondary)
                                .child("Active Channel"),
                        )
                        .child(div().flex().flex_wrap().gap_1p5().children(
                            self.yt_channels.iter().enumerate().map(|(i, ch)| {
                                let pid = ch.page_id.clone();
                                let aid = acc_id.clone();
                                let active = pid == active_page;
                                let lbl = if ch.name.is_empty() {
                                    "Primary account".to_string()
                                } else {
                                    ch.name.clone()
                                };
                                self.chip_btn(
                                    format!("yt-ch-{i}"),
                                    lbl,
                                    active,
                                    move |this, _, cx| {
                                        this.switch_yt_identity(aid.clone(), pid.clone(), cx);
                                    },
                                    cx,
                                )
                            }),
                        ))
                        .into_any_element(),
                );
            }
        } else {
            ytm_children.push(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(13.0))
                            .text_color(theme.text_secondary)
                            .child("Not connected — paste browser cookies or open Auth page"),
                    )
                    .child(
                        LwButton::new("yt-go-auth", theme)
                            .ghost()
                            .label("Open Auth")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.app_handle.navigate(Route::Auth, cx);
                            })),
                    )
                    .into_any_element(),
            );
        }

        if !self.yt_profiles.is_empty() {
            ytm_children.push(
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_secondary)
                            .child("Saved Profiles"),
                    )
                    .child(div().flex().flex_wrap().gap_1p5().children(
                        self.yt_profiles.iter().enumerate().map(|(i, prof)| {
                            let aid = prof.account_id.clone();
                            let pid = prof.active_page_id.clone();
                            let active = self.yt_conn.connected
                                && self.yt_conn.account_id == prof.account_id;
                            let label = if !prof.email.is_empty() {
                                prof.email.clone()
                            } else if !prof.account_name.is_empty() {
                                prof.account_name.clone()
                            } else {
                                prof.account_id.clone()
                            };
                            self.chip_btn(
                                format!("yt-prof-{i}"),
                                label,
                                active,
                                move |this, _, cx| {
                                    this.switch_yt_identity(aid.clone(), pid.clone(), cx);
                                },
                                cx,
                            )
                        }),
                    ))
                    .into_any_element(),
            );
        }

        ytm_children.push(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    LwButton::new("yt-web-signin", theme)
                        .primary()
                        .label("Sign in with Google")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.app_handle.open_modal(ModalKind::YtLogin, cx);
                        })),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(theme.text_secondary)
                        .child("or paste cookies below"),
                )
                .into_any_element(),
        );

        ytm_children.push(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(TextInput::new(&self.yt_cookie_input)),
                )
                .child(
                    LwButton::new("yt-connect-cookies", theme)
                        .primary()
                        .label(if self.yt_busy {
                            "Connecting..."
                        } else {
                            "Connect Cookies"
                        })
                        .disabled(self.yt_busy)
                        .on_click(cx.listener(|this, _, _, cx| this.connect_yt_cookies(cx))),
                )
                .into_any_element(),
        );
        if let Some(ref err) = self.yt_error {
            ytm_children.push(
                div()
                    .text_size(px(11.5))
                    .text_color(theme.danger)
                    .child(err.clone())
                    .into_any_element(),
            );
        }
        let ytm_card = self.card_group(
            "integrations.ytm",
            "YouTube Music",
            "Personal library, history and brand channels",
            ytm_children,
        );

        // Spotify Connect card
        let mut sp_children = vec![div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if self.spotify_connected {
                        theme.success
                    } else {
                        theme.text_secondary
                    })
                    .child(if self.spotify_connected {
                        "Spotify Connected"
                    } else {
                        "Not connected"
                    }),
            )
            .when(self.spotify_connected, |el| {
                el.child(
                    LwButton::new("sp-disconnect", theme)
                        .ghost()
                        .label("Disconnect")
                        .disabled(self.spotify_busy)
                        .on_click(cx.listener(|this, _, _, cx| this.disconnect_spotify(cx))),
                )
            })
            .into_any_element()];

        if !self.spotify_connected {
            sp_children.push(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(TextInput::new(&self.spotify_spdc_input)),
                    )
                    .child(
                        LwButton::new("sp-verify", theme)
                            .primary()
                            .label(if self.spotify_busy {
                                "Verifying..."
                            } else {
                                "Verify & Connect"
                            })
                            .disabled(self.spotify_busy)
                            .on_click(cx.listener(|this, _, _, cx| this.connect_spotify(cx))),
                    )
                    .into_any_element(),
            );
        }
        if let Some(ref err) = self.spotify_error {
            sp_children.push(
                div()
                    .text_size(px(11.5))
                    .text_color(theme.danger)
                    .child(err.clone())
                    .into_any_element(),
            );
        }
        sp_children.push(self.toggle_row(
            "sw-sp-canvas",
            "Spotify Canvas",
            "Use Spotify's looping vertical video in Full Bleed",
            prefs.spotify_canvas_enabled(),
            false,
            |this, v, _, cx| {
                this.app_state.prefs.set_spotify_canvas_enabled(v);
                cx.notify();
            },
            cx,
        ));
        sp_children.push(self.toggle_row(
            "sw-sp-prefer-canvas",
            "Prefer Spotify Canvas",
            "Prefer Spotify Canvas over Apple Music & Tidal",
            prefs.prefer_spotify_canvas(),
            !prefs.spotify_canvas_enabled(),
            |this, v, _, cx| {
                this.app_state.prefs.set_prefer_spotify_canvas(v);
                cx.notify();
            },
            cx,
        ));
        let reco = prefs.recommendation_source();
        sp_children.push(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .flex_1()
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .child("Recommendation source"),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(theme.text_secondary)
                                .child("Home feed & autoplay radio source"),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .gap_1p5()
                        .child(self.chip_btn(
                            "reco-yt",
                            "YouTube Music",
                            reco != "spotify",
                            |this, _, cx| {
                                this.app_state.prefs.set_recommendation_source("youtube");
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(self.chip_btn(
                            "reco-sp",
                            "Spotify",
                            reco == "spotify",
                            |this, _, cx| {
                                this.app_state.prefs.set_recommendation_source("spotify");
                                cx.notify();
                            },
                            cx,
                        )),
                )
                .into_any_element(),
        );
        let sp_card = self.card_group(
            "integrations.spotify",
            "Spotify",
            "Playlists, Liked Songs, Canvas & Radio",
            sp_children,
        );

        let sys_card = self.card_group(
            "integrations.discord",
            "Discord, OS Media Controls & Podcasts",
            "Rich Presence, lock screen controls and podcast shelves",
            vec![
                self.toggle_row(
                    "sw-discord-rpc",
                    "Discord Rich Presence",
                    "Show listening activity on your Discord profile",
                    prefs.discord_rich_presence(),
                    false,
                    |this, v, _, cx| {
                        this.app_state.prefs.set_discord_rich_presence(v);
                        if !v {
                            let dp = Arc::clone(&this.app_state.discord_presence);
                            tokio::spawn(async move {
                                dp.shutdown().await;
                            });
                        }
                        cx.notify();
                    },
                    cx,
                ),
                self.toggle_row(
                    "sw-smtc",
                    "System Media Controls (SMTC / MPRIS)",
                    "Show LastWave in OS media overlay and respond to hardware media keys",
                    prefs.macos_now_playing(),
                    false,
                    |this, v, _, cx| {
                        this.app_state.prefs.set_macos_now_playing(v);
                        cx.notify();
                    },
                    cx,
                ),
                self.toggle_row(
                    "sw-podcasts",
                    "Podcasts",
                    "Show YouTube Music podcasts on Home, Search and Podcasts tab",
                    prefs.podcasts_enabled(),
                    false,
                    |this, v, _, cx| {
                        this.app_state.prefs.set_podcasts_enabled(v);
                        cx.notify();
                    },
                    cx,
                ),
            ],
        );

        let _ = self.remote.update(cx, |v, _| v.theme = theme.clone());
        let remote_card = self.card_group(
            "integrations.remote",
            "Phone Remote",
            "Control this computer from LastWave on your phone, over your own network",
            vec![self.remote.clone().into_any_element()],
        );

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(ytm_card)
            .child(sp_card)
            .child(remote_card)
            .child(sys_card)
            .into_any_element()
    }

    fn render_playback(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let prefs = &self.app_state.prefs;
        let quality = prefs.lossless_quality();
        let jiosaavn = prefs.jiosaavn_enabled();
        let cf_enabled = prefs.crossfade_enabled();
        let cf_secs = prefs.crossfade_seconds();
        let am_enabled = prefs.auto_mix_enabled();
        let am_bars = prefs.auto_mix_bars();
        let am_spectral = prefs.auto_mix_spectral();
        let snap = self.app_state.playback.snapshot();

        let quality_card =
            self.card_group(
                "playback.main",
                "Streaming Quality & Sources",
                "Preferred lossless tier with automatic fallback",
                vec![
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1p5()
                        .children(QUALITY_OPTIONS.iter().enumerate().map(
                            |(i, (code, label, _))| {
                                let code_val = *code;
                                self.chip_btn(
                                    format!("stream-q-{i}"),
                                    *label,
                                    quality == code_val,
                                    move |this, _, cx| {
                                        this.app_state.prefs.set_lossless_quality(code_val);
                                        this.app_state.addons.clear_stream_cache();
                                        let pb = Arc::clone(&this.app_state.playback);
                                        tokio::spawn(async move {
                                            pb.apply_audio_prefs().await;
                                        });
                                        cx.notify();
                                    },
                                    cx,
                                )
                            },
                        ))
                        .into_any_element(),
                    self.toggle_row(
                        "sw-prefer-lossless",
                        "Prefer Lossless",
                        "Try lossless addon/sources first before falling back to YouTube Opus",
                        prefs.prefer_lossless(),
                        false,
                        |this, v, _, cx| {
                            this.app_state.prefs.set_prefer_lossless(v);
                            this.app_state.addons.clear_stream_cache();
                            let pb = Arc::clone(&this.app_state.playback);
                            tokio::spawn(async move {
                                pb.apply_audio_prefs().await;
                            });
                            cx.notify();
                        },
                        cx,
                    ),
                    self.toggle_row(
                        "sw-jiosaavn",
                        "JioSaavn 320 kbps fallback",
                        "Try JioSaavn 320 kbps before falling back to YouTube",
                        jiosaavn,
                        false,
                        |this, v, _, cx| {
                            this.app_state.prefs.set_bool("lw_jiosaavn_enabled", v);
                            this.app_state.addons.clear_stream_cache();
                            cx.notify();
                        },
                        cx,
                    ),
                    self.toggle_row(
                        "sw-autoplay",
                        "Autoplay similar tracks",
                        "Continue with related songs when the queue ends",
                        prefs.autoplay_similar(),
                        false,
                        |this, v, _, cx| {
                            this.app_state.prefs.set_autoplay_similar(v);
                            cx.notify();
                        },
                        cx,
                    ),
                    self.toggle_row(
                        "sw-canvas",
                        "Canvas & animated artwork",
                        "Play looping motion artwork and artist banners",
                        prefs.canvas_enabled(),
                        false,
                        |this, v, _, cx| {
                            this.app_state.prefs.set_canvas_enabled(v);
                            cx.notify();
                        },
                        cx,
                    ),
                    self.toggle_row(
                        "sw-mv",
                        "Music videos",
                        "Show synced music videos in Now Playing when available",
                        prefs.music_video_enabled(),
                        false,
                        |this, v, _, cx| {
                            this.app_state.prefs.set_music_video_enabled(v);
                            cx.notify();
                        },
                        cx,
                    ),
                    div()
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .child("Music video sync (ms, + shows the video earlier)"),
                        )
                        .child(div().flex().flex_wrap().gap_1p5().children(
                            VIDEO_OFFSETS_MS.into_iter().enumerate().map(|(i, ms)| {
                                self.chip_btn(
                                    format!("video-offset-{i}"),
                                    if ms == 0 { "0".into() } else { format!("{ms:+}") },
                                    prefs.video_offset_ms() == ms,
                                    move |this, _, cx| {
                                        this.app_state.prefs.set_video_offset_ms(ms);
                                        cx.notify();
                                    },
                                    cx,
                                )
                            }),
                        ))
                        .into_any_element(),
                ],
            );

        let transitions_card = self.card_group(
            "playback.transitions",
            "Transitions, Crossfade, AutoMix & Sleep Timer",
            if am_enabled {
                "Beat-matched DJ AutoMix is active (Gapless on album tracks)"
            } else if cf_enabled {
                "Smooth Crossfade active"
            } else {
                "Gapless direct transitions active"
            },
            vec![
                self.toggle_row(
                    "sw-crossfade",
                    "Crossfade",
                    &format!("Blend track endings ({cf_secs}s); disables AutoMix"),
                    cf_enabled,
                    false,
                    |this, v, _, cx| {
                        let secs = this.app_state.prefs.crossfade_seconds();
                        this.app_state.prefs.set_crossfade(v, Some(secs));
                        this.app_state.playback.refresh_overlap_prefs();
                        cx.notify();
                    },
                    cx,
                ),
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .w(px(140.0))
                            .text_size(px(11.5))
                            .text_color(theme.text_secondary)
                            .child(format!("Crossfade duration: {cf_secs}s")),
                    )
                    .child(
                        div().flex_1().child(
                            WaveSlider::horizontal(&self.crossfade_slider, theme.clone())
                                .show_thumb_always(true)
                                .tooltip(|v| format!("{}s", v.round() as i32)),
                        ),
                    )
                    .into_any_element(),
                self.toggle_row(
                    "sw-automix",
                    "Timed AutoMix",
                    "Beat-synced DJ transition between songs (keeps albums gapless)",
                    am_enabled,
                    false,
                    |this, v, _, cx| {
                        this.app_state.prefs.set_auto_mix_enabled(v);
                        this.app_state.playback.refresh_overlap_prefs();
                        cx.notify();
                    },
                    cx,
                ),
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.text_secondary)
                            .child("AutoMix blend length"),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_1p5()
                            .child(self.chip_btn(
                                "am-8bars",
                                "8 bars",
                                am_bars == 8,
                                |this, _, cx| {
                                    this.app_state.prefs.set_auto_mix_bars(8);
                                    this.app_state.playback.refresh_overlap_prefs();
                                    cx.notify();
                                },
                                cx,
                            ))
                            .child(self.chip_btn(
                                "am-16bars",
                                "16 bars",
                                am_bars >= 16,
                                |this, _, cx| {
                                    this.app_state.prefs.set_auto_mix_bars(16);
                                    this.app_state.playback.refresh_overlap_prefs();
                                    cx.notify();
                                },
                                cx,
                            )),
                    )
                    .into_any_element(),
                self.toggle_row(
                    "sw-automix-spectral",
                    "AutoMix bass swap & filters",
                    "Hand bass over on the beat and cross-filter highs",
                    am_spectral,
                    !am_enabled,
                    |this, v, _, cx| {
                        this.app_state.prefs.set_auto_mix_spectral(v);
                        let pb = Arc::clone(&this.app_state.playback);
                        tokio::spawn(async move {
                            pb.apply_audio_prefs().await;
                        });
                        cx.notify();
                    },
                    cx,
                ),
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .pt_1()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child(match snap.sleep_minutes {
                                Some(m) => format!("Sleep Timer ({m} min active)"),
                                None => "Sleep Timer".to_string(),
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_1p5()
                            .child(self.chip_btn(
                                "sleep-off",
                                "Off",
                                snap.sleep_minutes.is_none(),
                                |this, _, cx| {
                                    this.app_state.playback.set_sleep_timer(None);
                                    cx.notify();
                                },
                                cx,
                            ))
                            .child(self.chip_btn(
                                "sleep-15",
                                "15m",
                                snap.sleep_minutes == Some(15),
                                |this, _, cx| {
                                    this.app_state
                                        .playback
                                        .set_sleep_timer(Some(Duration::from_secs(15 * 60)));
                                    cx.notify();
                                },
                                cx,
                            ))
                            .child(self.chip_btn(
                                "sleep-30",
                                "30m",
                                snap.sleep_minutes == Some(30),
                                |this, _, cx| {
                                    this.app_state
                                        .playback
                                        .set_sleep_timer(Some(Duration::from_secs(30 * 60)));
                                    cx.notify();
                                },
                                cx,
                            ))
                            .child(self.chip_btn(
                                "sleep-60",
                                "60m",
                                snap.sleep_minutes == Some(60),
                                |this, _, cx| {
                                    this.app_state
                                        .playback
                                        .set_sleep_timer(Some(Duration::from_secs(60 * 60)));
                                    cx.notify();
                                },
                                cx,
                            ))
                            .child(
                                LwButton::new("sleep-custom-modal", theme)
                                    .ghost()
                                    .label("Custom...")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.app_handle.open_modal(ModalKind::CustomSleepTimer, cx);
                                    })),
                            ),
                    )
                    .into_any_element(),
            ],
        );

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(quality_card)
            .child(transitions_card)
            .into_any_element()
    }

    fn render_audio(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let prefs = &self.app_state.prefs;
        let eq_state = self.app_state.equalizer.state();
        let loudness = prefs.loudness_mode();
        let selected_id = self.audio_state.selected_id.clone();
        let path = &self.audio_state.path;
        let bit_perfect_active = path.bit_perfect();

        let mut device_chips = vec![self.chip_btn(
            "dev-system-default",
            "System Default",
            selected_id.is_empty(),
            |this, _, cx| this.select_audio_device(String::new(), cx),
            cx,
        )];
        for (i, dev) in self.audio_state.devices.iter().enumerate() {
            let dev_id = dev.id.clone();
            let active = selected_id == dev_id;
            device_chips.push(self.chip_btn(
                format!("dev-item-{i}"),
                dev.display_name(),
                active,
                move |this, _, cx| this.select_audio_device(dev_id.clone(), cx),
                cx,
            ));
        }

        let output_card = self.card_group(
            "audio.output",
            "Audio Output & Exclusive Mode",
            "Select DAC/output device and bypass OS mixer when supported",
            vec![
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_secondary)
                            .child("Output Device"),
                    )
                    .child(
                        LwButton::new("refresh-audio-devs", theme)
                            .ghost()
                            .label(if self.audio_busy {
                                "Refreshing..."
                            } else {
                                "Refresh Devices"
                            })
                            .disabled(self.audio_busy)
                            .on_click(cx.listener(|this, _, _, cx| this.refresh_audio_devices(cx))),
                    )
                    .into_any_element(),
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1p5()
                    .children(device_chips)
                    .into_any_element(),
                self.toggle_row(
                    "sw-wasapi-exclusive",
                    "WASAPI / Direct Exclusive Mode",
                    "Bypass OS mixer and lock device to source sample rate",
                    self.audio_state.exclusive_requested,
                    false,
                    |this, v, _, cx| this.set_audio_exclusive(v, cx),
                    cx,
                ),
                self.toggle_row(
                    "sw-bit-perfect",
                    "Bit-Perfect Output",
                    "Requires Exclusive mode, unity volume, no EQ/DSP/crossfade",
                    prefs.bit_perfect(),
                    false,
                    |this, v, _, cx| this.set_audio_bit_perfect(v, cx),
                    cx,
                ),
                div()
                    .rounded(px(8.0))
                    .bg(theme.surface_overlay)
                    .border_1()
                    .border_color(if bit_perfect_active {
                        theme.success
                    } else {
                        theme.border
                    })
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.text_primary)
                                    .child("Signal Path"),
                            )
                            .child(
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_full()
                                    .bg(if bit_perfect_active {
                                        with_alpha(theme.success, 0.16)
                                    } else {
                                        theme.bg_elevated
                                    })
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(if bit_perfect_active {
                                        theme.success
                                    } else {
                                        theme.text_secondary
                                    })
                                    .child(path.reason.label()),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.text_secondary)
                            .child(format!(
                                "Source: {} → {} → {} → {}",
                                path.source_label(),
                                if path.peq_active {
                                    "15-Band EQ"
                                } else {
                                    "Direct PCM"
                                },
                                if path.hardware_volume {
                                    "HW Vol"
                                } else {
                                    "SW Vol"
                                },
                                path.device_name
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .pt_1()
                            .child(
                                LwButton::new("open-eq-panel", theme)
                                    .primary()
                                    .label("Open 15-Band Equalizer")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.app_handle
                                            .toggle_right_panel(RightPanelKind::Equalizer, cx);
                                    })),
                            )
                            .child(
                                LwButton::new("open-output-path-panel", theme)
                                    .ghost()
                                    .label("Inspect Output Path")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.app_handle
                                            .toggle_right_panel(RightPanelKind::OutputPath, cx);
                                    })),
                            ),
                    )
                    .into_any_element(),
            ],
        );

        let dsp_card = self.card_group(
            "audio.dsp",
            "Loudness Normalization & Studio Master Clarity",
            "Per-track or per-album ReplayGain and real-time clarity correction",
            vec![
                self.toggle_row(
                    "sw-clarity",
                    "Studio Master Clarity",
                    "Real-time spectral balance and resonance cleanup",
                    eq_state.clarity,
                    false,
                    |this, v, _, cx| {
                        this.app_state.equalizer.set_clarity(v);
                        cx.notify();
                    },
                    cx,
                ),
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child("Loudness Normalization"),
                    )
                    .child(
                        div().flex().gap_1p5().children(
                            [
                                ("off", "Off"),
                                ("track", "Track (-14 LUFS)"),
                                ("album", "Album"),
                            ]
                            .into_iter()
                            .enumerate()
                            .map(|(i, (val, lbl))| {
                                self.chip_btn(
                                    format!("loudness-{i}"),
                                    lbl,
                                    loudness == val,
                                    move |this, _, cx| {
                                        this.app_state.prefs.set_loudness_mode(val);
                                        let pb = Arc::clone(&this.app_state.playback);
                                        tokio::spawn(async move {
                                            pb.apply_audio_prefs().await;
                                        });
                                        cx.notify();
                                    },
                                    cx,
                                )
                            }),
                        ),
                    )
                    .into_any_element(),
            ],
        );

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(output_card)
            .child(dsp_card)
            .into_any_element()
    }

    fn render_downloads(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let prefs = &self.app_state.prefs;
        let dl_quality = prefs.download_quality();
        let structure = prefs.download_structure();
        let embed_art = prefs.get_bool("lw_embed_artwork").unwrap_or(true);

        let mut children = vec![
            div()
                .flex()
                .flex_col()
                .gap_1p5()
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_primary)
                        .child("Download Folder"),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(TextInput::new(&self.download_dir_input)),
                        )
                        .child(LwButton::new("dl-save-dir", theme).ghost().label("Save").on_click(
                            cx.listener(|this, _, _, cx| {
                                let val =
                                    this.download_dir_input.read(cx).value().trim().to_string();
                                if val.is_empty() {
                                    this.app_state.prefs.reset_download_dir();
                                } else {
                                    this.app_state.prefs.set_download_dir(&val);
                                }
                                this.app_handle.show_toast(
                                    ToastSeverity::Success,
                                    "Download folder updated".to_string(),
                                    None,
                                    cx,
                                );
                                cx.notify();
                            }),
                        ))
                        .child(
                            LwButton::new("dl-pick-dir", theme)
                                .primary()
                                .label("Browse...")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.pick_download_dir(window, cx);
                                })),
                        )
                        .child(LwButton::new("dl-reset-dir", theme).ghost().label("Reset").on_click(
                            cx.listener(|this, _, window, cx| {
                                this.app_state.prefs.reset_download_dir();
                                this.download_dir_input.update(cx, |inp, cx| {
                                    inp.set_value(String::new(), window, cx);
                                });
                                cx.notify();
                            }),
                        )),
                )
                .into_any_element(),
            div()
                .flex()
                .flex_col()
                .gap_1p5()
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_primary)
                        .child("Download Quality"),
                )
                .child(
                    div().flex().flex_wrap().gap_1p5().children(
                        QUALITY_OPTIONS
                            .iter()
                            .enumerate()
                            .map(|(i, (code, label, _))| {
                                let code_val = *code;
                                self.chip_btn(
                                    format!("dl-q-{i}"),
                                    *label,
                                    dl_quality == code_val,
                                    move |this, _, cx| {
                                        this.app_state.prefs.set_download_quality(code_val);
                                        cx.notify();
                                    },
                                    cx,
                                )
                            }),
                    ),
                )
                .into_any_element(),
            div()
                .flex()
                .flex_col()
                .gap_1p5()
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_primary)
                        .child("Folder Template"),
                )
                .child(
                    div().flex().flex_wrap().gap_1p5().children(
                        FOLDER_LAYOUT_OPTIONS
                            .iter()
                            .enumerate()
                            .map(|(i, (id, lbl, _))| {
                                let id_str = *id;
                                self.chip_btn(
                                    format!("dl-tpl-{i}"),
                                    *lbl,
                                    structure == id_str,
                                    move |this, _, cx| {
                                        this.app_state.prefs.set_download_structure(id_str);
                                        cx.notify();
                                    },
                                    cx,
                                )
                            }),
                    ),
                )
                .into_any_element(),
            self.toggle_row(
                "sw-dl-lyrics",
                "Embed / Download Lyrics",
                "Save synced .lrc sidecar files with offline downloads",
                prefs.download_lyrics(),
                false,
                |this, v, _, cx| {
                    this.app_state.prefs.set_download_lyrics(v);
                    cx.notify();
                },
                cx,
            ),
            self.toggle_row(
                "sw-dl-artwork",
                "Embed Artwork",
                "Embed official cover art into downloaded audio files",
                embed_art,
                false,
                |this, v, _, cx| {
                    this.app_state.prefs.set_bool("lw_embed_artwork", v);
                    cx.notify();
                },
                cx,
            ),
            div()
                .flex()
                .items_center()
                .gap_3()
                .pt_1()
                .child(
                    LwButton::new("dl-reorganize", theme)
                        .ghost()
                        .label(if self.reorganizing {
                            "Reorganizing..."
                        } else {
                            "Reorganize Existing Downloads"
                        })
                        .disabled(self.reorganizing)
                        .on_click(cx.listener(|this, _, _, cx| this.reorganize_downloads(cx))),
                )
                .into_any_element(),
        ];

        if let Some(ref st) = self.reorganize_status {
            children.push(
                div()
                    .text_size(px(11.5))
                    .text_color(theme.text_secondary)
                    .child(st.clone())
                    .into_any_element(),
            );
        }

        self.card_group(
            "downloads.offline",
            "Offline Downloads",
            "Save location, audio quality, folder layout and tags",
            children,
        )
    }

    fn render_library(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let prefs = &self.app_state.prefs;

        // 1. Local Folders
        let mut folder_children = vec![div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(TextInput::new(&self.local_folder_input)),
            )
            .child(
                LwButton::new("lib-add-path", theme)
                    .ghost()
                    .label("Add Path")
                    .disabled(self.scanning_local)
                    .on_click(cx.listener(|this, _, window, cx| {
                        let raw = this.local_folder_input.read(cx).value().trim().to_string();
                        if !raw.is_empty() {
                            this.local_folder_input.update(cx, |inp, cx| {
                                inp.set_value(String::new(), window, cx);
                            });
                            this.add_local_folder_path(PathBuf::from(raw), cx);
                        }
                    })),
            )
            .child(
                LwButton::new("lib-browse-folder", theme)
                    .primary()
                    .label("Add Folder...")
                    .disabled(self.scanning_local)
                    .on_click(cx.listener(|this, _, _, cx| this.pick_local_folder(cx))),
            )
            .child(
                LwButton::new("lib-rescan", theme)
                    .ghost()
                    .label(if self.scanning_local {
                        "Scanning..."
                    } else {
                        "Rescan All"
                    })
                    .disabled(self.scanning_local)
                    .on_click(cx.listener(|this, _, _, cx| this.rescan_local_folders(cx))),
            )
            .into_any_element()];

        if self.local_folders.is_empty() {
            folder_children.push(
                div()
                    .text_size(px(11.5))
                    .text_color(theme.text_tertiary)
                    .child("No local music folders added yet.")
                    .into_any_element(),
            );
        } else {
            for (i, folder) in self.local_folders.iter().enumerate() {
                let f = folder.clone();
                folder_children.push(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .py_1()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(11.5))
                                .text_color(theme.text_primary)
                                .child(folder.clone()),
                        )
                        .child(
                            LwButton::new(format!("forget-folder-{i}"), theme)
                                .ghost()
                                .label("Forget")
                                .disabled(self.scanning_local)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.forget_local_folder(f.clone(), cx);
                                })),
                        )
                        .into_any_element(),
                );
            }
        }
        let folders_card = self.card_group(
            "library.folders",
            "Local Music Folders",
            "Folders scanned recursively for MP3, FLAC, M4A, OGG, Opus, WAV, AAC",
            folder_children,
        );

        // 2. Sync & Exclusions
        let mut sync_children = vec![
            self.toggle_row(
                "sw-sync-yt-lib",
                "Sync YouTube Music Library",
                "Keep Liked Songs and playlists synchronized with YouTube Music",
                prefs.sync_yt_library(),
                false,
                |this, v, _, cx| {
                    this.app_state.prefs.set_sync_yt_library(v);
                    if v {
                        this.app_state.yt_library_sync.kick();
                    }
                    cx.notify();
                },
                cx,
            ),
            self.toggle_row(
                "sw-sync-yt-hist",
                "Sync YouTube Music History",
                "Report played tracks to YouTube Music listening history",
                prefs.get_bool("lw_sync_yt_history").unwrap_or(true),
                false,
                |this, v, _, cx| {
                    this.app_state.prefs.set_bool("lw_sync_yt_history", v);
                    cx.notify();
                },
                cx,
            ),
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    LwButton::new("lib-kick-sync", theme)
                        .ghost()
                        .label(if self.syncing_yt {
                            "Syncing..."
                        } else {
                            "Sync YT Library Now"
                        })
                        .disabled(self.syncing_yt)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.syncing_yt = true;
                            this.app_state.yt_library_sync.kick();
                            this.app_handle.show_toast(
                                ToastSeverity::Info,
                                "YouTube Music library sync started".to_string(),
                                None,
                                cx,
                            );
                            cx.spawn(async move |this, cx| {
                                tokio::time::sleep(Duration::from_millis(900)).await;
                                let _ = this.update(cx, |v, cx| {
                                    v.syncing_yt = false;
                                    cx.notify();
                                });
                            })
                            .detach();
                            cx.notify();
                        })),
                )
                .into_any_element(),
            div()
                .pt_2()
                .border_t_1()
                .border_color(theme.border)
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_primary)
                        .child("Content Exclusions (Hidden from Home & Mixes)"),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(TextInput::new(&self.excl_name_input)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(TextInput::new(&self.excl_artist_input)),
                        )
                        .child(
                            LwButton::new("excl-add", theme)
                                .ghost()
                                .label("Hide Track")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let name =
                                        this.excl_name_input.read(cx).value().trim().to_string();
                                    let artist =
                                        this.excl_artist_input.read(cx).value().trim().to_string();
                                    if name.is_empty() {
                                        return;
                                    }
                                    this.app_state.db.add_exclusion(&name, &artist);
                                    this.exclusions = this.app_state.db.list_exclusions();
                                    this.excl_name_input
                                        .update(cx, |i, cx| i.set_value(String::new(), window, cx));
                                    this.excl_artist_input
                                        .update(cx, |i, cx| i.set_value(String::new(), window, cx));
                                    cx.notify();
                                })),
                        ),
                )
                .into_any_element(),
        ];

        if self.exclusions.is_empty() {
            sync_children.push(
                div()
                    .text_size(px(11.5))
                    .text_color(theme.text_tertiary)
                    .child("No tracks hidden.")
                    .into_any_element(),
            );
        } else {
            for (i, ex) in self.exclusions.iter().enumerate() {
                let key = ex.key.clone();
                sync_children.push(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(div().text_size(px(11.5)).text_color(theme.text_primary).child(
                            if ex.artist.is_empty() {
                                ex.name.clone()
                            } else {
                                format!("{} — {}", ex.name, ex.artist)
                            },
                        ))
                        .child(
                            LwButton::new(format!("excl-rm-{i}"), theme)
                                .ghost()
                                .label("Restore")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.app_state.db.remove_exclusion(&key);
                                    this.exclusions = this.app_state.db.list_exclusions();
                                    cx.notify();
                                })),
                        )
                        .into_any_element(),
                );
            }
        }
        let sync_card = self.card_group(
            "library.sync",
            "YouTube Sync & Content Exclusions",
            "Cloud sync and hidden recommendation filters",
            sync_children,
        );

        // 3. Backup, Caches & Local Stats
        let total_cache_entries: i64 = self.snapshot_cache_stats.values().map(|s| s.entries).sum();
        let total_cache_chars: i64 = self.snapshot_cache_stats.values().map(|s| s.chars).sum();

        let mut backup_children = vec![div()
            .flex()
            .flex_wrap()
            .gap_2()
            .child(
                LwButton::new("backup-export", theme)
                    .primary()
                    .label(if self.backup_busy {
                        "Working..."
                    } else {
                        "Export Backup JSON"
                    })
                    .disabled(self.backup_busy)
                    .on_click(cx.listener(|this, _, _, cx| this.export_backup(cx))),
            )
            .child(
                LwButton::new("backup-import", theme)
                    .ghost()
                    .label("Import / Restore Backup...")
                    .disabled(self.backup_busy)
                    .on_click(cx.listener(|this, _, _, cx| this.pick_and_import_backup(cx))),
            )
            .into_any_element()];
        if let Some(ref content) = self.pending_restore_content {
            let c1 = content.clone();
            let c2 = content.clone();
            backup_children.push(
                div()
                    .rounded(px(8.0))
                    .bg(with_alpha(theme.warn, 0.12))
                    .border_1()
                    .border_color(theme.warn)
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.text_primary)
                            .child(format!(
                                "Newer local playlists exist: {}. Overwrite them or keep newer?",
                                self.pending_restore_newer.join(", ")
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                LwButton::new("restore-keep", theme)
                                    .ghost()
                                    .label("Keep Newer")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.apply_backup_restore(c1.clone(), false, cx);
                                    })),
                            )
                            .child(
                                LwButton::new("restore-overwrite", theme)
                                    .primary()
                                    .label("Overwrite All")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.apply_backup_restore(c2.clone(), true, cx);
                                    })),
                            ),
                    )
                    .into_any_element(),
            );
        }
        if let Some(ref st) = self.backup_status {
            backup_children.push(
                div()
                    .text_size(px(11.5))
                    .text_color(theme.text_secondary)
                    .child(st.clone())
                    .into_any_element(),
            );
        }
        backup_children.push(
            div()
                .pt_2()
                .border_t_1()
                .border_color(theme.border)
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(theme.text_primary)
                                .child(format!(
                                    "Snapshot Cache: {total_cache_entries} entries · {}",
                                    format_bytes(total_cache_chars.max(0) as u64)
                                )),
                        )
                        .child(
                            LwButton::new("clear-snap-cache", theme)
                                .ghost()
                                .label("Clear Snapshot Cache")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.clear_snapshot_caches(cx);
                                })),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(theme.text_primary)
                                .child(format!(
                                    "Artwork Cache: {} files · {}",
                                    self.artwork_cache_count,
                                    format_bytes(self.artwork_cache_bytes)
                                )),
                        )
                        .child(
                            LwButton::new("clear-art-cache", theme)
                                .ghost()
                                .label("Clear Artwork Cache")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.clear_artwork_disk_cache(cx);
                                })),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(theme.text_primary)
                                .child(format!(
                                    "Local Listening Stats: {} plays recorded",
                                    self.local_plays_count
                                )),
                        )
                        .child(if self.clear_stats_confirm {
                            div()
                                .flex()
                                .gap_1p5()
                                .child(
                                    LwButton::new("stats-cancel-clear", theme)
                                        .ghost()
                                        .label("Cancel")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.clear_stats_confirm = false;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    LwButton::new("stats-confirm-clear", theme)
                                        .primary()
                                        .label("Confirm Delete")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.clear_local_stats_now(cx);
                                        })),
                                )
                                .into_any_element()
                        } else {
                            LwButton::new("stats-clear-btn", theme)
                                .ghost()
                                .label("Clear Local Stats")
                                .disabled(self.local_plays_count <= 0)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.clear_stats_confirm = true;
                                    cx.notify();
                                }))
                                .into_any_element()
                        }),
                )
                .into_any_element(),
        );

        let backup_card = self.card_group(
            "library.backup",
            "Backup, Caches & Listening Data",
            "Portable backups (excludes secrets), disk caches and local play log",
            backup_children,
        );

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(folders_card)
            .child(sync_card)
            .child(backup_card)
            .into_any_element()
    }

    fn render_lyrics(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let prefs = &self.app_state.prefs;
        let provider_id = prefs.lyrics_provider_id();
        let anim = prefs.lyrics_animation();
        let scale = prefs.lyrics_text_scale();
        let trans = prefs.lyrics_translation_lang();
        let auto_hide = prefs.lyrics_auto_hide_seconds();
        let contrib = prefs.contribute_lyrics();

        self.card_group(
            "lyrics.main",
            "Lyrics & Karaoke Engine",
            "Providers, syllable timing, animations, translation and display scale",
            vec![
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child("Default Provider"),
                    )
                    .child(div().flex().flex_wrap().gap_1p5().children(
                        LyricsProviderId::ALL.iter().enumerate().map(|(i, p)| {
                            let pid = p.id();
                            self.chip_btn(
                                format!("lyr-prov-{i}"),
                                p.title(),
                                provider_id == pid,
                                move |this, _, cx| {
                                    this.app_state.prefs.set_lyrics_provider_id(pid);
                                    cx.notify();
                                },
                                cx,
                            )
                        }),
                    ))
                    .child(
                        div().text_size(px(11.5)).text_color(theme.text_secondary).child(
                            LyricsProviderId::from_id(Some(provider_id.as_str())).subtitle(),
                        ),
                    )
                    .into_any_element(),
                self.toggle_row(
                    "sw-lyr-wbw",
                    "Word-by-word karaoke",
                    "Syllable highlight when supported by provider",
                    prefs.word_by_word(),
                    false,
                    |this, v, _, cx| {
                        this.app_state.prefs.set_word_by_word(v);
                        cx.notify();
                    },
                    cx,
                ),
                self.toggle_row(
                    "sw-lyr-roman",
                    "Transliteration / Romanisation",
                    "Show phonetic reading below non-Latin lyrics",
                    prefs.lyrics_transliteration(),
                    false,
                    |this, v, _, cx| {
                        this.app_state.prefs.set_lyrics_transliteration(v);
                        cx.notify();
                    },
                    cx,
                ),
                self.toggle_row(
                    "sw-lyr-contrib",
                    "Contribute synced lyrics",
                    "Share synced lyrics discovered from providers with LastWave catalogue",
                    contrib,
                    false,
                    |this, v, _, cx| {
                        this.app_state.prefs.set_bool("lw_contribute_lyrics", v);
                        cx.notify();
                    },
                    cx,
                ),
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child("Animation Style"),
                    )
                    .child(
                        div().flex().flex_wrap().gap_1p5().children(
                            LYRICS_ANIMATION_OPTIONS
                                .iter()
                                .enumerate()
                                .map(|(i, (id, lbl))| {
                                    let aid = *id;
                                    self.chip_btn(
                                        format!("lyr-anim-{i}"),
                                        *lbl,
                                        anim == aid,
                                        move |this, _, cx| {
                                            this.app_state.prefs.set_lyrics_animation(aid);
                                            cx.notify();
                                        },
                                        cx,
                                    )
                                }),
                        ),
                    )
                    .into_any_element(),
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child("Text Scale"),
                    )
                    .child(div().flex().flex_wrap().gap_1p5().children(
                        LYRICS_TEXT_SCALES.iter().enumerate().map(|(i, (sc, lbl))| {
                            let s_val = *sc;
                            self.chip_btn(
                                format!("lyr-scale-{i}"),
                                *lbl,
                                (scale - s_val).abs() < 0.05,
                                move |this, _, cx| {
                                    this.app_state.prefs.set_lyrics_text_scale(s_val);
                                    cx.notify();
                                },
                                cx,
                            )
                        }),
                    ))
                    .into_any_element(),
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child("Translation Language"),
                    )
                    .child(
                        div().flex().flex_wrap().gap_1p5().children(
                            LYRICS_TRANSLATION_OPTIONS.iter().enumerate().map(
                                |(i, (code, lbl))| {
                                    let c = *code;
                                    self.chip_btn(
                                        format!("lyr-trans-{i}"),
                                        *lbl,
                                        trans == c,
                                        move |this, _, cx| {
                                            this.app_state.prefs.set_lyrics_translation_lang(c);
                                            cx.notify();
                                        },
                                        cx,
                                    )
                                },
                            ),
                        ),
                    )
                    .into_any_element(),
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child("Auto-hide Idle Lyrics"),
                    )
                    .child(
                        div().flex().flex_wrap().gap_1p5().children(
                            LYRICS_AUTO_HIDE_OPTIONS
                                .iter()
                                .enumerate()
                                .map(|(i, (sec, lbl))| {
                                    let sec_val = *sec;
                                    self.chip_btn(
                                        format!("lyr-ah-{i}"),
                                        *lbl,
                                        auto_hide == sec_val,
                                        move |this, _, cx| {
                                            this.app_state
                                                .prefs
                                                .set_lyrics_auto_hide_seconds(sec_val);
                                            cx.notify();
                                        },
                                        cx,
                                    )
                                }),
                        ),
                    )
                    .into_any_element(),
            ],
        )
    }

    fn render_appearance(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let prefs = &self.app_state.prefs;
        let theme_mode = prefs.theme_mode();
        let np_style = prefs.now_playing_style();
        let mini_style = prefs.mini_player_style();
        let ambient = prefs.ambient_style();
        let haze_mat = prefs.haze_material();
        let haze_int = prefs.haze_intensity();

        let anim_speed = self
            .app_state
            .prefs
            .get_string("lw_animation_speed")
            .unwrap_or_else(|| "normal".to_string());
        let theme_card =
            self.card_group(
                "appearance.theme",
                "Theme Mode, Accent & Surfaces",
                "Dark, Light, AMOLED, Custom, Volt, Glassmorphism & Player Styles",
                vec![
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1p5()
                        .children(
                            [
                                ("dark", "Dark (Midnight)"),
                                ("light", "Light (Pearl)"),
                                ("amoled", "AMOLED Black"),
                                ("volt", "LastWave Volt"),
                                ("custom", "Custom"),
                            ]
                            .into_iter()
                            .enumerate()
                            .map(|(i, (id, lbl))| {
                                self.chip_btn(
                                    format!("theme-mode-{i}"),
                                    lbl,
                                    theme_mode == id,
                                    move |this, _, cx| this.apply_theme_mode(id, cx),
                                    cx,
                                )
                            }),
                        )
                        .into_any_element(),
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .children(ACCENT_PRESETS.iter().enumerate().map(|(i, hex)| {
                            let c = parse_hex(hex, 0x7c3aed);
                            let selected = theme.schema.theme.accent.eq_ignore_ascii_case(hex);
                            let hex_str = *hex;
                            div()
                                .id(("accent-swatch", i))
                                .size(px(26.0))
                                .rounded_full()
                                .bg(c)
                                .border_2()
                                .border_color(if selected {
                                    theme.text_primary
                                } else {
                                    theme.border
                                })
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        this.apply_accent_hex(hex_str, cx);
                                    }),
                                )
                        }))
                        .child(
                            LwButton::new("open-color-picker", theme)
                                .ghost()
                                .label("Custom Hex...")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.app_handle.open_modal(
                                        ModalKind::ColorPicker {
                                            initial_hex: this.theme.schema.theme.accent.clone(),
                                        },
                                        cx,
                                    );
                                })),
                        )
                        .into_any_element(),
                    self.toggle_row(
                        "sw-glassmorphism",
                        "Glassmorphism & Frosted Haze",
                        "Translucent glass surfaces over active artwork",
                        prefs.glassmorphism(),
                        false,
                        |this, v, _, cx| {
                            this.app_state.prefs.set_glassmorphism(v);
                            // Re-propagate so the theme rebuilds with the new
                            // glass/haze prefs (the schema itself is unchanged).
                            this.apply_preset(this.theme.schema.clone());
                            cx.notify();
                        },
                        cx,
                    ),
                    self.toggle_row(
                        "sw-visualizer",
                        "Spectrum visualizer",
                        "Frequency bars under the track in Now Playing (Standard and Minimal)",
                        prefs.visualizer_enabled(),
                        false,
                        |this, v, _, cx| {
                            this.app_state.prefs.set_visualizer_enabled(v);
                            cx.notify();
                        },
                        cx,
                    ),
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(theme.text_secondary)
                                .child("Haze:"),
                        )
                        .children(
                            [("automatic", "Auto"), ("haze", "Haze"), ("solid", "Solid")]
                                .into_iter()
                                .enumerate()
                                .map(|(i, (m, lbl))| {
                                    self.chip_btn(
                                        format!("haze-mat-{i}"),
                                        lbl,
                                        haze_mat == m,
                                        move |this, _, cx| {
                                            this.app_state.prefs.set_haze_material(m);
                                            this.apply_preset(this.theme.schema.clone());
                                            cx.notify();
                                        },
                                        cx,
                                    )
                                }),
                        )
                        .child(
                            div()
                                .ml_2()
                                .text_size(px(11.5))
                                .text_color(theme.text_secondary)
                                .child("Intensity:"),
                        )
                        .children(
                            [("low", "Low"), ("medium", "Medium"), ("high", "High")]
                                .into_iter()
                                .enumerate()
                                .map(|(i, (int, lbl))| {
                                    self.chip_btn(
                                        format!("haze-int-{i}"),
                                        lbl,
                                        haze_int == int,
                                        move |this, _, cx| {
                                            this.app_state.prefs.set_haze_intensity(int);
                                            this.apply_preset(this.theme.schema.clone());
                                            cx.notify();
                                        },
                                        cx,
                                    )
                                }),
                        )
                        .into_any_element(),
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(theme.text_secondary)
                                .child("Animations:"),
                        )
                        .children(crate::components::motion::SPEEDS.into_iter().map(
                            |(key, lbl, _)| {
                                self.chip_btn(
                                    format!("anim-speed-{key}"),
                                    lbl,
                                    anim_speed == key,
                                    move |this, _, cx| {
                                        this.app_state.prefs.set_string("lw_animation_speed", key);
                                        crate::components::motion::apply_prefs(&this.app_state.prefs);
                                        cx.notify();
                                    },
                                    cx,
                                )
                            },
                        ))
                        .into_any_element(),
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(theme.text_secondary)
                                .child("Ambient:"),
                        )
                        .children(
                            [("apple", "Apple Music"), ("soft", "Soft"), ("off", "Off")]
                                .into_iter()
                                .enumerate()
                                .map(|(i, (a, lbl))| {
                                    self.chip_btn(
                                        format!("amb-{i}"),
                                        lbl,
                                        ambient == a,
                                        move |this, _, cx| {
                                            this.app_state.prefs.set_ambient_style(a);
                                            // Root re-render is what adds/removes the backdrop.
                                            this.apply_preset(this.theme.schema.clone());
                                            cx.notify();
                                        },
                                        cx,
                                    )
                                }),
                        )
                        .into_any_element(),
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(theme.text_secondary)
                                .child("Now Playing Style:"),
                        )
                        .children(NOW_PLAYING_STYLES.iter().enumerate().map(|(i, st)| {
                            let s = *st;
                            let lbl = match s {
                                "fullBleed" => "Full Bleed",
                                "minimal" => "Minimal",
                                _ => "Standard",
                            };
                            self.chip_btn(
                                format!("np-style-{i}"),
                                lbl,
                                np_style == s,
                                move |this, _, cx| {
                                    this.app_state.prefs.set_now_playing_style(s);
                                    cx.notify();
                                },
                                cx,
                            )
                        }))
                        .into_any_element(),
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(theme.text_secondary)
                                .child("Mini Player Style:"),
                        )
                        .children(MINI_PLAYER_STYLES.iter().enumerate().map(|(i, st)| {
                            let s = *st;
                            self.chip_btn(
                                format!("mini-style-{i}"),
                                s,
                                mini_style == s,
                                move |this, _, cx| {
                                    this.app_state.prefs.set_mini_player_style(s);
                                    cx.notify();
                                },
                                cx,
                            )
                        }))
                        .into_any_element(),
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(theme.text_secondary)
                                .child("Now Playing Auto-hide:"),
                        )
                        .children(NOW_PLAYING_AUTO_HIDE_OPTIONS.iter().enumerate().map(
                            |(i, sec)| {
                                let sec_val = *sec;
                                self.chip_btn(
                                    format!("np-ah-{i}"),
                                    if sec_val == 0 {
                                        "Off".to_string()
                                    } else {
                                        format!("{sec_val}s")
                                    },
                                    prefs.now_playing_auto_hide_seconds() == sec_val,
                                    move |this, _, cx| {
                                        this.app_state
                                            .prefs
                                            .set_now_playing_auto_hide_seconds(sec_val);
                                        cx.notify();
                                    },
                                    cx,
                                )
                            },
                        ))
                        .into_any_element(),
                ],
            );

        let shelf_len = self.home_shelves.len();
        let shelves_card = self.card_group(
            "appearance.shelves",
            "Home Shelves Order & Visibility",
            "Reorder or hide shelves on the Home screen",
            self.home_shelves
                .iter()
                .enumerate()
                .map(|(i, shelf)| {
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .py_1()
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if shelf.visible {
                                    theme.text_primary
                                } else {
                                    theme.text_tertiary
                                })
                                .child(shelf.label.clone()),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    LwButton::new(format!("shelf-up-{i}"), theme)
                                        .ghost()
                                        .child(icon_box(
                                            theme.icon(WaveIcon::SortUp),
                                            IconSize::Xs,
                                            theme.text_primary,
                                        ))
                                        .disabled(i == 0)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.move_shelf(i, -1, cx);
                                        })),
                                )
                                .child(
                                    LwButton::new(format!("shelf-down-{i}"), theme)
                                        .ghost()
                                        .child(icon_box(
                                            theme.icon(WaveIcon::SortDown),
                                            IconSize::Xs,
                                            theme.text_primary,
                                        ))
                                        .disabled(i + 1 >= shelf_len)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.move_shelf(i, 1, cx);
                                        })),
                                )
                                .child(
                                    LwSwitch::new(format!("shelf-vis-{i}"), theme)
                                        .checked(shelf.visible)
                                        .on_toggle(cx.listener(move |this, _, _, cx| {
                                            this.toggle_shelf(i, cx);
                                        })),
                                ),
                        )
                        .into_any_element()
                })
                .collect(),
        );

        let mut json_children = vec![
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(
                    LwButton::new("preset-dark", theme)
                        .primary()
                        .label("Default Dark")
                        .on_click(cx.listener(|this, _, window, cx| {
                            let s = UiThemeLayout::default();
                            if let Ok(pretty) = s.to_json_pretty() {
                                this.json_editor_input
                                    .update(cx, |inp, cx| inp.set_value(pretty, window, cx));
                            }
                            this.apply_preset(s);
                        })),
                )
                .child(
                    LwButton::new("preset-oled", theme)
                        .ghost()
                        .label("OLED Black")
                        .on_click(cx.listener(|this, _, window, cx| {
                            let s = AppTheme::oled().into_schema();
                            if let Ok(pretty) = s.to_json_pretty() {
                                this.json_editor_input
                                    .update(cx, |inp, cx| inp.set_value(pretty, window, cx));
                            }
                            this.apply_preset(s);
                        })),
                )
                .child(
                    LwButton::new("preset-top-floating", theme)
                        .ghost()
                        .label("Top Nav + Floating Dock")
                        .on_click(cx.listener(|this, _, window, cx| {
                            let mut s = UiThemeLayout::default();
                            s.preset_name = "Top Nav + Floating".to_string();
                            s.layout.nav_position = NavPosition::Top;
                            s.layout.dock_position = DockPosition::Floating;
                            if let Ok(pretty) = s.to_json_pretty() {
                                this.json_editor_input
                                    .update(cx, |inp, cx| inp.set_value(pretty, window, cx));
                            }
                            this.apply_preset(s);
                        })),
                )
                .into_any_element(),
            div()
                .h(px(240.0))
                .w_full()
                .child(TextInput::new(&self.json_editor_input))
                .into_any_element(),
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(
                    LwButton::new("json-apply", theme)
                        .primary()
                        .label("Apply & Validate JSON")
                        .on_click(cx.listener(|this, _, _, cx| this.apply_json_from_editor(cx))),
                )
                .child(
                    LwButton::new("json-sync", theme)
                        .ghost()
                        .label("Sync from Active")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.sync_json_editor_from_active(window, cx);
                        })),
                )
                .child(
                    LwButton::new("json-reload-disk", theme)
                        .ghost()
                        .label("Reload from Disk")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.reload_theme_json_from_disk(window, cx);
                        })),
                )
                .child(
                    LwButton::new("json-export-disk", theme)
                        .ghost()
                        .label("Export to ui_theme_layout.json")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.export_theme_json_to_disk(cx);
                        })),
                )
                .into_any_element(),
        ];
        if let Some((ok, ref msg)) = self.json_status {
            json_children.push(
                div()
                    .text_size(px(11.5))
                    .text_color(if ok { theme.success } else { theme.danger })
                    .child(msg.clone())
                    .into_any_element(),
            );
        }
        let json_card = self.card_group(
            "appearance.json",
            "JSON Customization (ui_theme_layout.json)",
            "Live edit, validate, reload or export complete theme, layout, icon and karaoke schema",
            json_children,
        );

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(theme_card)
            .child(shelves_card)
            .child(json_card)
            .into_any_element()
    }

    fn render_scrobbler(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let prefs = &self.app_state.prefs;
        let pct = prefs.scrobble_percent();
        let primary = prefs.primary_scrobbler();

        let rules_card = self.card_group(
            "scrobbler.rules",
            "Scrobbler Rules",
            "Thresholds apply to local play log and all connected scrobblers",
            vec![
                self.toggle_row(
                    "sw-scrobble-enable",
                    "Enable scrobbling",
                    "Send played tracks to connected scrobbler accounts",
                    prefs.scrobbler_enabled(),
                    false,
                    |this, v, _, cx| {
                        this.app_state.prefs.set_scrobbler(Some(v), None, None);
                        cx.notify();
                    },
                    cx,
                ),
                self.toggle_row(
                    "sw-scrobble-np",
                    "Now playing updates",
                    "Broadcast currently playing track to Last.fm / ListenBrainz / Libre.fm",
                    prefs.scrobble_now_playing(),
                    false,
                    |this, v, _, cx| {
                        this.app_state.prefs.set_scrobbler(None, Some(v), None);
                        cx.notify();
                    },
                    cx,
                ),
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .w(px(160.0))
                            .text_size(px(11.5))
                            .text_color(theme.text_primary)
                            .child(if pct == 0 {
                                "Scrobble at 0% (instant)".to_string()
                            } else {
                                format!("Scrobble at {pct}% of track")
                            }),
                    )
                    .child(
                        div().flex_1().child(
                            WaveSlider::horizontal(&self.scrobble_pct_slider, theme.clone())
                                .show_thumb_always(true)
                                .tooltip(|v| format!("{}%", v.round() as i32)),
                        ),
                    )
                    .into_any_element(),
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child("Primary Scrobbler"),
                    )
                    .child(
                        div().flex().flex_wrap().gap_1p5().children(
                            [
                                ("", "Auto"),
                                ("lastfm", "Last.fm"),
                                ("listenbrainz", "ListenBrainz"),
                                ("librefm", "Libre.fm"),
                            ]
                            .into_iter()
                            .enumerate()
                            .map(|(i, (id, lbl))| {
                                self.chip_btn(
                                    format!("prim-scr-{i}"),
                                    lbl,
                                    primary == id,
                                    move |this, _, cx| {
                                        this.app_state.prefs.set_primary_scrobbler(id);
                                        cx.notify();
                                    },
                                    cx,
                                )
                            }),
                        ),
                    )
                    .into_any_element(),
            ],
        );

        let mut acc_children = Vec::new();
        // Last.fm
        let lfm_signed_in = self.lfm_status == AuthStatus::SignedIn;
        let lfm_configured = prefs.is_last_fm_configured();
        acc_children.push(
            div()
                .text_size(px(13.0))
                .font_weight(FontWeight::BOLD)
                .text_color(theme.text_primary)
                .child("Last.fm")
                .into_any_element(),
        );
        if lfm_signed_in {
            acc_children.push(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.success)
                            .child(format!("Connected as @{}", self.lfm_username)),
                    )
                    .child(
                        LwButton::new("lfm-signout", theme)
                            .ghost()
                            .label("Disconnect")
                            .disabled(self.scrobbler_busy)
                            .on_click(cx.listener(|this, _, _, cx| {
                                let repo = Arc::clone(&this.app_state.auth_repo);
                                cx.spawn(async move |this, cx| {
                                    repo.sign_out().await;
                                    let st = repo.state().await;
                                    let _ = this.update(cx, |v, cx| {
                                        v.lfm_status = st.status;
                                        v.lfm_username = st.username;
                                        v.lfm_handshake = None;
                                        cx.notify();
                                    });
                                })
                                .detach();
                            })),
                    )
                    .into_any_element(),
            );
        } else {
            if !lfm_configured || self.lfm_editing_keys {
                acc_children.push(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(TextInput::new(&self.lfm_key_input)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(TextInput::new(&self.lfm_secret_input)),
                        )
                        .child(
                            LwButton::new("lfm-save-keys", theme)
                                .primary()
                                .label("Save Keys")
                                .disabled(self.scrobbler_busy)
                                .on_click(cx.listener(|this, _, _, cx| this.save_lastfm_keys(cx))),
                        )
                        .child(
                            LwButton::new("lfm-key-guide", theme)
                                .ghost()
                                .label("Key Guide")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.app_handle.open_modal(ModalKind::LastfmKeyGuide, cx);
                                })),
                        )
                        .into_any_element(),
                );
            } else {
                let mut row = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(11.5))
                            .text_color(theme.text_secondary)
                            .child(if self.lfm_handshake.is_some() {
                                "Approve LastWave in browser, then click Finish"
                            } else {
                                "API keys saved — authorize in browser"
                            }),
                    )
                    .child(
                        LwButton::new("lfm-edit-keys", theme)
                            .ghost()
                            .label("Edit Keys")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.lfm_editing_keys = true;
                                cx.notify();
                            })),
                    )
                    .child(
                        LwButton::new("lfm-clear-keys", theme)
                            .ghost()
                            .label("Clear Keys")
                            .on_click(cx.listener(|this, _, _, cx| {
                                let repo = Arc::clone(&this.app_state.auth_repo);
                                cx.spawn(async move |this, cx| {
                                    repo.clear_custom_keys().await;
                                    let _ = this.update(cx, |v, cx| {
                                        v.lfm_handshake = None;
                                        cx.notify();
                                    });
                                })
                                .detach();
                            })),
                    );
                if self.lfm_handshake.is_some() {
                    row = row.child(
                        LwButton::new("lfm-finish-auth", theme)
                            .primary()
                            .label("Finish Auth")
                            .disabled(self.scrobbler_busy)
                            .on_click(
                                cx.listener(|this, _, _, cx| this.finish_lastfm_web_auth(cx)),
                            ),
                    );
                } else {
                    row = row.child(
                        LwButton::new("lfm-begin-auth", theme)
                            .primary()
                            .label("Connect Last.fm")
                            .disabled(self.scrobbler_busy)
                            .on_click(cx.listener(|this, _, _, cx| this.begin_lastfm_web_auth(cx))),
                    );
                }
                acc_children.push(row.into_any_element());
            }
            if self.lfm_status != AuthStatus::Guest {
                acc_children.push(
                    LwButton::new("lfm-guest", theme)
                        .ghost()
                        .label("Use Guest Mode (No Last.fm)")
                        .on_click(cx.listener(|this, _, _, cx| {
                            let repo = Arc::clone(&this.app_state.auth_repo);
                            cx.spawn(async move |this, cx| {
                                repo.enter_guest_mode().await;
                                let st = repo.state().await;
                                let _ = this.update(cx, |v, cx| {
                                    v.lfm_status = st.status;
                                    cx.notify();
                                });
                            })
                            .detach();
                        }))
                        .into_any_element(),
                );
            }
        }
        if let Some(ref err) = self.lfm_error {
            acc_children.push(
                div()
                    .text_size(px(11.5))
                    .text_color(theme.danger)
                    .child(err.clone())
                    .into_any_element(),
            );
        }

        // ListenBrainz
        acc_children.push(
            div()
                .pt_2()
                .border_t_1()
                .border_color(theme.border)
                .text_size(px(13.0))
                .font_weight(FontWeight::BOLD)
                .text_color(theme.text_primary)
                .child("ListenBrainz")
                .into_any_element(),
        );
        if !prefs.listen_brainz_token().is_empty() {
            acc_children.push(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.success)
                            .child(format!("Connected as @{}", prefs.listen_brainz_user())),
                    )
                    .child(
                        LwButton::new("lb-disconnect", theme)
                            .ghost()
                            .label("Disconnect")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.app_state.listen_brainz.disconnect();
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
            );
        } else {
            acc_children.push(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(TextInput::new(&self.lb_token_input)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(TextInput::new(&self.lb_server_input)),
                    )
                    .child(
                        LwButton::new("lb-connect", theme)
                            .primary()
                            .label("Connect")
                            .disabled(self.scrobbler_busy)
                            .on_click(cx.listener(|this, _, _, cx| this.connect_listenbrainz(cx))),
                    )
                    .into_any_element(),
            );
        }
        if let Some(ref err) = self.lb_error {
            acc_children.push(
                div()
                    .text_size(px(11.5))
                    .text_color(theme.danger)
                    .child(err.clone())
                    .into_any_element(),
            );
        }

        // Libre.fm
        acc_children.push(
            div()
                .pt_2()
                .border_t_1()
                .border_color(theme.border)
                .text_size(px(13.0))
                .font_weight(FontWeight::BOLD)
                .text_color(theme.text_primary)
                .child("Libre.fm")
                .into_any_element(),
        );
        if !prefs.libre_fm_session().is_empty() {
            acc_children.push(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.success)
                            .child(format!("Connected as @{}", prefs.libre_fm_user())),
                    )
                    .child(
                        LwButton::new("libre-disconnect", theme)
                            .ghost()
                            .label("Disconnect")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.app_state.libre_fm.disconnect();
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
            );
        } else {
            acc_children.push(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(TextInput::new(&self.libre_user_input)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(TextInput::new(&self.libre_pass_input)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(TextInput::new(&self.libre_server_input)),
                    )
                    .child(
                        LwButton::new("libre-connect", theme)
                            .primary()
                            .label("Connect")
                            .disabled(self.scrobbler_busy)
                            .on_click(cx.listener(|this, _, _, cx| this.connect_librefm(cx))),
                    )
                    .into_any_element(),
            );
        }
        if let Some(ref err) = self.libre_error {
            acc_children.push(
                div()
                    .text_size(px(11.5))
                    .text_color(theme.danger)
                    .child(err.clone())
                    .into_any_element(),
            );
        }

        let accounts_card = self.card_group(
            "scrobbler.accounts",
            "Scrobbler Accounts",
            "Connect Last.fm, ListenBrainz (Maloja/Koito), and Libre.fm",
            acc_children,
        );

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(rules_card)
            .child(accounts_card)
            .into_any_element()
    }

    fn render_sources(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let prefs = &self.app_state.prefs;
        let urls = prefs.addon_urls();
        let disabled_set: BTreeSet<String> = prefs.disabled_addon_urls();
        let addons_enabled = prefs.addons_enabled();
        let has_secret = !AppEnv::addon_client_secret().is_empty();
        let limit_mb = prefs.audio_cache_limit_mb();

        let mut addon_children = vec![
            self.toggle_row(
                "sw-addons-enable",
                "Enable Lossless Addons",
                "Use configured addon servers for Hi-Res / Lossless / Atmos streams",
                addons_enabled,
                false,
                |this, v, _, cx| {
                    this.app_state.prefs.set_addons_enabled(v);
                    this.app_state.addons.clear_stream_cache();
                    cx.notify();
                },
                cx,
            ),
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(TextInput::new(&self.addon_url_input)),
                )
                .child(
                    LwButton::new("addon-add", theme)
                        .primary()
                        .label(if self.addon_checking {
                            "Checking..."
                        } else {
                            "Add & Verify"
                        })
                        .disabled(self.addon_checking)
                        .on_click(cx.listener(|this, _, _, cx| this.add_addon_from_input(cx))),
                )
                .child(
                    LwButton::new("addon-modal", theme)
                        .ghost()
                        .label("Modal...")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.app_handle.open_modal(ModalKind::AddonUrl, cx);
                        })),
                )
                .child(
                    LwButton::new("addon-refresh", theme)
                        .ghost()
                        .label("Refresh Status")
                        .on_click(cx.listener(|this, _, _, cx| this.refresh_addon_statuses(cx))),
                )
                .into_any_element(),
        ];

        if !has_secret {
            addon_children.push(
                div()
                    .text_size(px(11.5))
                    .text_color(theme.warn)
                    .child("Build has no ADDON_CLIENT_SECRET; tokenized addons may fail authentication.")
                    .into_any_element(),
            );
        }
        if let Some(ref err) = self.addon_error {
            addon_children.push(
                div()
                    .text_size(px(11.5))
                    .text_color(theme.danger)
                    .child(err.clone())
                    .into_any_element(),
            );
        }

        for (i, url) in urls.iter().enumerate() {
            let status = self.addon_statuses.iter().find(|s| &s.url == url);
            let enabled = !disabled_set.contains(url);
            let name = status
                .and_then(|s| s.manifest.as_ref().map(|m| m.name.clone()))
                .unwrap_or_else(|| url.clone());
            let sub = match status {
                Some(s) if !s.reachable => format!("{} · unreachable", s.root),
                Some(s) => {
                    let q = s
                        .quota
                        .map(|q| format!(" · {}/{} remaining", q.remaining, q.limit))
                        .unwrap_or_default();
                    format!(
                        "{}{}{}",
                        s.root,
                        if s.has_token { " · signed" } else { "" },
                        q
                    )
                }
                None => url.clone(),
            };
            let url_toggle = url.clone();
            let url_rm = url.clone();
            addon_children.push(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .py_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child(name),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(11.5))
                                    .text_color(theme.text_secondary)
                                    .child(sub),
                            ),
                    )
                    .child(
                        LwSwitch::new(format!("addon-en-{i}"), theme)
                            .checked(enabled)
                            .disabled(!addons_enabled)
                            .on_toggle(cx.listener(move |this, next: &bool, _, cx| {
                                this.app_state.prefs.set_addon_enabled(&url_toggle, *next);
                                this.app_state.addons.clear_stream_cache();
                                cx.notify();
                            })),
                    )
                    .child(
                        LwButton::new(format!("addon-rm-{i}"), theme)
                            .ghost()
                            .label("Remove")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let mut next_urls = this.app_state.prefs.addon_urls();
                                next_urls.retain(|u| u != &url_rm);
                                this.app_state.prefs.set_addon_urls(&next_urls);
                                this.app_state.addons.clear_stream_cache();
                                this.refresh_addon_statuses(cx);
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
            );
        }

        let addons_card = self.card_group(
            "sources.addons",
            "Lossless Addon Sources",
            "Verify addon manifests, check daily quotas and toggle sources",
            addon_children,
        );

        let cache_card =
            self.card_group(
                "sources.cache",
                "Lossless Audio Stream Cache",
                "Temporarily assembled FLAC/M4A cache for instant replay and AutoMix",
                vec![
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(theme.text_primary)
                                .child(format!(
                                    "Used: {} / Limit: {} ({})",
                                    format_bytes(self.audio_cache_used),
                                    format_bytes(self.audio_cache_max),
                                    if limit_mb >= 1024 {
                                        format!("{} GB", limit_mb / 1024)
                                    } else {
                                        format!("{limit_mb} MB")
                                    }
                                )),
                        )
                        .child(
                            LwButton::new("clear-audio-cache", theme)
                                .ghost()
                                .label("Clear Audio Cache")
                                .on_click(cx.listener(|this, _, _, cx| this.clear_audio_cache(cx))),
                        )
                        .into_any_element(),
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1p5()
                        .children(AUDIO_CACHE_LIMIT_OPTIONS.iter().enumerate().map(
                            |(i, (mb, lbl))| {
                                let mb_val = *mb;
                                self.chip_btn(
                                    format!("cache-lim-{i}"),
                                    *lbl,
                                    limit_mb == mb_val,
                                    move |this, _, cx| {
                                        this.app_state.prefs.set_audio_cache_limit_mb(mb_val);
                                        let bytes = (mb_val.clamp(256, 32768) as u64) * 1024 * 1024;
                                        set_audio_cache_max_bytes(bytes);
                                        this.audio_cache_max = bytes;
                                        cx.spawn(async move |this, cx| {
                                            prune_cache(HashSet::new()).await;
                                            let used = audio_cache_used_bytes().await;
                                            let _ = this.update(cx, |v, cx| {
                                                v.audio_cache_used = used;
                                                cx.notify();
                                            });
                                        })
                                        .detach();
                                        cx.notify();
                                    },
                                    cx,
                                )
                            },
                        ))
                        .into_any_element(),
                ],
            );

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(addons_card)
            .child(cache_card)
            .into_any_element()
    }

    fn render_about(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let prefs = &self.app_state.prefs;

        let mut about_children = vec![
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(
                            div()
                                .text_size(px(15.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme.text_primary)
                                .child("LastWave Desktop (Native GPUI)"),
                        )
                        .child(div().text_size(px(11.5)).text_color(theme.text_secondary).child(
                            if let Some(ref info) = self.update_info {
                                format!(
                                    "Version {APP_VERSION} · Update v{} available",
                                    info.version
                                )
                            } else if self.update_checked_none {
                                format!("Version {APP_VERSION} · Up to date")
                            } else {
                                format!("Version {APP_VERSION}")
                            },
                        )),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            LwButton::new("about-check-updates", theme)
                                .primary()
                                .label(if self.checking_update {
                                    "Checking..."
                                } else {
                                    "Check for Updates"
                                })
                                .disabled(self.checking_update)
                                .on_click(cx.listener(|this, _, _, cx| this.check_updates(cx))),
                        )
                        .child(
                            LwButton::new("about-open-updates", theme)
                                .ghost()
                                .label("Updates Page")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.app_handle.open_update_dialog(cx);
                                })),
                        ),
                )
                .into_any_element(),
            self.toggle_row(
                "sw-verbose-logs",
                "Verbose Diagnostics Logging",
                "Record per-request stream client & audio probe detail locally",
                prefs.verbose_logs(),
                false,
                |this, v, _, cx| {
                    this.app_state.prefs.set_verbose_logs(v);
                    DiagnosticsLog::set_verbose(v);
                    cx.notify();
                },
                cx,
            ),
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(
                    LwButton::new("about-export-logs", theme)
                        .primary()
                        .label(if self.exporting_logs {
                            "Exporting..."
                        } else {
                            "Export Diagnostics Log Bundle"
                        })
                        .disabled(self.exporting_logs)
                        .on_click(cx.listener(|this, _, _, cx| this.export_diagnostics_logs(cx))),
                )
                .child(
                    LwButton::new("about-open-logs", theme)
                        .ghost()
                        .label("Open Logs Folder")
                        .on_click(cx.listener(|this, _, _, _| this.open_logs_folder())),
                )
                .child(
                    LwButton::new("about-shortcuts", theme)
                        .ghost()
                        .label("Help & Keyboard Shortcuts")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.app_handle.navigate(Route::Misc, cx);
                        })),
                )
                .into_any_element(),
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .pt_2()
                .border_t_1()
                .border_color(theme.border)
                .child(
                    LwButton::new("link-github", theme)
                        .ghost()
                        .label("GitHub")
                        .on_click(cx.listener(|_, _, _, cx| {
                            cx.open_url("https://github.com/Clash-Projects/LastWave-Desktop");
                        })),
                )
                .child(
                    LwButton::new("link-telegram", theme)
                        .ghost()
                        .label("Telegram")
                        .on_click(cx.listener(|_, _, _, cx| {
                            cx.open_url("https://t.me/clashprojects");
                        })),
                )
                .child(
                    LwButton::new("link-discord", theme)
                        .ghost()
                        .label("Discord")
                        .on_click(cx.listener(|_, _, _, cx| {
                            cx.open_url("https://discord.com/invite/TMCEPSUNk2");
                        })),
                )
                .into_any_element(),
        ];

        if !DiagnosticsLog::previous_exit_clean() {
            about_children.push(
                div()
                    .text_size(px(11.5))
                    .text_color(theme.warn)
                    .child("Previous session did not exit cleanly — consider exporting diagnostics logs.")
                    .into_any_element(),
            );
        }

        self.card_group(
            "about.main",
            "About LastWave & Diagnostics",
            "Release updates, redacted diagnostics log bundles and community links",
            about_children,
        )
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = &self.theme;
        let hits = self.filtered_search_hits();
        let narrow = f32::from(window.viewport_size().width) < 900.0;

        let body = match self.active_section {
            SettingsSection::General => self.render_general(cx),
            SettingsSection::Integrations => self.render_integrations(cx),
            SettingsSection::Playback => self.render_playback(cx),
            SettingsSection::Audio => self.render_audio(cx),
            SettingsSection::Downloads => self.render_downloads(cx),
            SettingsSection::Library => self.render_library(cx),
            SettingsSection::Lyrics => self.render_lyrics(cx),
            SettingsSection::Appearance => self.render_appearance(cx),
            SettingsSection::Scrobbler => self.render_scrobbler(cx),
            SettingsSection::Sources => self.render_sources(cx),
            SettingsSection::About => self.render_about(cx),
        };

        let mut search_box = div()
            .relative()
            .w_full()
            .max_w(px(640.0))
            .child(TextInput::new(&self.search_input));

        if !self.search_query.trim().is_empty() {
            let mut dropdown = div()
                .id("settings-search-dropdown")
                .occlude()
                .absolute()
                .top(px(40.0))
                .left_0()
                .right_0()
                .rounded(px(theme.radius_menu))
                .bg(theme.glass(GlassElevation::Popover).fill)
                .border_1()
                .border_color(theme.glass(GlassElevation::Popover).border)
                .shadow_lg()
                .p(px(4.0))
                .flex()
                .flex_col()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
            if hits.is_empty() {
                dropdown = dropdown.child(
                    div()
                        .px_2p5()
                        .py_1p5()
                        .text_size(px(11.5))
                        .text_color(theme.text_secondary)
                        .child(format!(
                            "No settings match \"{}\".",
                            self.search_query.trim()
                        )),
                );
            } else {
                for (idx, hit) in hits.into_iter().enumerate() {
                    let hover_bg = theme.surface_hover;
                    dropdown = dropdown.child(
                        div()
                            .id(("settings-hit", idx))
                            .min_h(px(32.0))
                            .px(px(10.0))
                            .py(px(6.0))
                            .pl(px(12.0))
                            .rounded(px(10.0))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| this.jump_to_hit(hit, cx)),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(14.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child(hit.title),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(11.5))
                                    .text_color(theme.text_secondary)
                                    .child(format!("{} · {}", hit.section.label(), hit.subtitle)),
                            ),
                    );
                }
            }
            search_box = search_box.child(deferred(dropdown).with_priority(10));
        }

        let sidebar = div()
            .id("settings-sidebar")
            .w(px(212.0))
            .h_full()
            .flex_shrink_0()
            .border_r_1()
            .border_color(theme.border_soft)
            .px(px(12.0))
            .py(px(20.0))
            .min_h_0().scroll_y("scroll:views/settings.rs:5730")
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                div()
                    .mb(px(12.0))
                    .px(px(10.0))
                    .text_size(px(22.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.text_primary)
                    .child("Settings"),
            )
            .children(
                SettingsSection::ALL
                    .into_iter()
                    .enumerate()
                    .map(|(i, sec)| {
                        let active = self.active_section == sec;
                        let hover_bg = theme.surface_hover;
                        let ink = if active { theme.text_primary } else { theme.text_secondary };
                        div()
                            .id(("settings-sec", i))
                            .relative()
                            .h(px(36.0))
                            .flex_shrink_0()
                            .px(px(12.0))
                            .rounded(px(8.0))
                            .flex()
                            .items_center()
                            .gap(px(12.0))
                            .text_size(px(13.5))
                            .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                            .text_color(ink)
                            .cursor_pointer()
                            .when(active, |el| {
                                el.bg(hover_bg).child(
                                    div()
                                        .absolute()
                                        .left(px(2.0))
                                        .top(px(10.0))
                                        .w(px(3.0))
                                        .h(px(16.0))
                                        .rounded_full()
                                        .bg(theme.accent),
                                )
                            })
                            .when(!active, |el| {
                                let bright = theme.text_primary;
                                el.hover(move |s| s.bg(hover_bg).text_color(bright))
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.active_section = sec;
                                    this.spotlight_id = None;
                                    if sec == SettingsSection::Sources {
                                        this.refresh_addon_statuses(cx);
                                    }
                                    cx.notify();
                                }),
                            )
                            .child(icon_box_px(theme.icon(sec.icon()), 16.0, ink))
                            .child(div().flex_1().min_w_0().truncate().child(sec.label()))
                    }),
            );

        let nav_chips = div().flex().flex_wrap().gap_1p5().children(
            SettingsSection::ALL
                .into_iter()
                .enumerate()
                .map(|(i, sec)| self.section_nav_chip(i, sec, cx)),
        );

        let mut root = div().size_full().flex().flex_col().bg(theme.page_bg);

        if narrow {
            root = root.child(
                div()
                    .id("settings-content-scroll")
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .min_h_0().scroll_y("scroll:views/settings.rs:5832")
                    .px_4()
                    .py_4()
                    .child(
                        div()
                            .text_size(px(22.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text_primary)
                            .child("Settings"),
                    )
                    .child(div().mt_2p5().child(search_box))
                    .child(div().mt_2p5().child(nav_chips))
                    .child(div().mt_4().max_w(px(640.0)).pb_10().child(body)),
            );
        } else {
            root = root.child(
                div().flex_1().min_h_0().flex().child(sidebar).child(
                    div()
                        .id("settings-content-scroll")
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        .min_h_0().scroll_y("scroll:views/settings.rs:5860")
                        .px(px(28.0))
                        .py(px(20.0))
                        .child(
                            div()
                                .max_w(px(760.0))
                                .mx_auto()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .mb(px(16.0))
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(16.0))
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .text_size(px(crate::components::typography::TITLE))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(theme.text_primary)
                                                .child(self.active_section.label()),
                                        )
                                        .child(div().w(px(340.0)).child(search_box)),
                                )
                                .child(body),
                        ),
                ),
            );
        }

        root
    }
}

fn load_home_shelves(state: &Arc<AppState>) -> Vec<HomeShelfItem> {
    let label_for = |id: &str| -> String {
        DEFAULT_HOME_SHELVES
            .iter()
            .find(|(k, _, _)| *k == id)
            .map(|(_, l, _)| (*l).to_string())
            .unwrap_or_else(|| id.to_string())
    };
    let Some(raw) = state.prefs.get_string("lw_home_shelves") else {
        return DEFAULT_HOME_SHELVES
            .iter()
            .map(|(id, lbl, vis)| HomeShelfItem {
                id: (*id).to_string(),
                label: (*lbl).to_string(),
                visible: *vis,
            })
            .collect();
    };
    let Ok(serde_json::Value::Array(arr)) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return DEFAULT_HOME_SHELVES
            .iter()
            .map(|(id, lbl, vis)| HomeShelfItem {
                id: (*id).to_string(),
                label: (*lbl).to_string(),
                visible: *vis,
            })
            .collect();
    };
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for entry in arr {
        let Some(id) = entry.get("id").and_then(serde_json::Value::as_str) else {
            continue;
        };
        if !seen.insert(id.to_string()) {
            continue;
        }
        let visible = entry
            .get("visible")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(true);
        out.push(HomeShelfItem {
            id: id.to_string(),
            label: label_for(id),
            visible,
        });
    }
    for (id, lbl, vis) in DEFAULT_HOME_SHELVES {
        if seen.insert(id.to_string()) {
            out.push(HomeShelfItem {
                id: id.to_string(),
                label: lbl.to_string(),
                visible: vis,
            });
        }
    }
    out
}

fn save_home_shelves(state: &Arc<AppState>, items: &[HomeShelfItem]) {
    let payload: Vec<serde_json::Value> = items
        .iter()
        .map(|s| {
            serde_json::json!({
                "id": s.id,
                "visible": s.visible,
            })
        })
        .collect();
    if let Ok(encoded) = serde_json::to_string(&payload) {
        state.prefs.set_string("lw_home_shelves", &encoded);
    }
}

fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}
