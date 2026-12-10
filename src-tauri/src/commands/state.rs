//! Shared Tauri application state holding backend service & store handles
//! plus `AppHandle` event emission helpers.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde::Serialize;
use tauri::{AppHandle, Emitter};

use crate::audio::autoeq::AutoEqClient;
use crate::audio::ear_calibration::EarCalibrationService;
use crate::audio::equalizer_controller::EqualizerController;
use crate::audio::output_controller::AudioOutputController;
use crate::audio::playback_service::PlaybackServiceOutputSink;
use crate::audio::playback_service::{
    AddonQuotaNoticeFn, PlaybackService, PrefsHandle, SessionStore,
};
use crate::audio::spectrum_stream::SpectrumStreamController;
use crate::audio::wasapi_engine::WasapiEngine;
use crate::extractor::http_client::HttpClientFactory;
use crate::extractor::innertube_api::InnerTubeMusicApi;
use crate::extractor::potoken_engine::PoTokenEngine;
use crate::extractor::yt_library_sync::YtLibrarySync;
use crate::extractor::yt_session_keeper::YtSessionKeeper;
use crate::integrations::addons::addon_api::AddonApi;
use crate::integrations::artwork::animated_artwork_service::AnimatedArtworkService;
use crate::integrations::artwork::official_artwork_service::OfficialArtworkService;
use crate::integrations::feed::feed_repository::{FeedHooks, FeedRepository};
use crate::integrations::jam::jam_client::JamController;
use crate::integrations::jam::jam_sync::JamSyncBridge;
use crate::integrations::lastfm::auth_repository::AuthRepository;
use crate::integrations::lastfm::home_repository::HomeRepository;
use crate::integrations::lastfm::lastfm_api::LastFmApiService;
use crate::integrations::lastfm::rate_guard::LastFmRateGuard;
use crate::integrations::lastfm::scrobble_repository::ScrobbleRepository;
use crate::integrations::lyrics::lyrics_repository::LyricsRepository;
use crate::integrations::lyrics::lyrics_translation::LyricsTranslator;
use crate::integrations::presence::discord_presence_service::DiscordPresenceService;
use crate::integrations::scrobblers::extra_scrobblers::{
    ExtraScrobbler, ExtraScrobblers, LibreFmScrobbler, ListenBrainzScrobbler,
};
use crate::integrations::scrobblers::scrobbler_session::ScrobblerKind;
use crate::integrations::search::search_repository::SearchRepository;
use crate::integrations::spotify::spotify_api::SpotifyApi;
use crate::integrations::spotify::spotify_auth::SpotifyAuth;
use crate::integrations::updates::update_service::UpdateService;
use crate::storage::app_database::AppDatabase;
use crate::storage::download_manager::DownloadManager;
use crate::storage::playlists::PlaylistRepository;
use crate::storage::prefs::Prefs;
use crate::storage::secure_store::SecureStore;

/// Flutter → Rust migration on Linux/macOS: path_provider kept LastWave Desktop's data under the
/// app id (`~/.local/share/com.lastwave.lastwave_desktop`, `~/Library/Application Support/
/// com.lastwave.lastwaveDesktop`), not `Clash-Projects/LastWave`. While the new folder holds no
/// library yet, keep using the Flutter one in place, so an upgrade keeps library, stats and prefs.
/// Windows already shares `%APPDATA%\Clash-Projects\LastWave` with Flutter, so this never applies.
fn legacy_flutter_support_dir(
    data: &std::path::Path,
    current: &std::path::Path,
) -> Option<PathBuf> {
    let has_data = |d: &std::path::Path| {
        d.join("lastwave.db").exists() || d.join("shared_preferences.json").exists()
    };
    if has_data(current) {
        return None;
    }
    [
        "com.lastwave.lastwave_desktop",
        "lastwave_desktop",
        "com.lastwave.lastwaveDesktop",
    ]
    .iter()
    .map(|id| data.join(id))
    .find(|d| has_data(d))
}

/// Central Tauri managed state holding all backend services and stores.
pub struct AppState {
    pub app_support_dir: PathBuf,
    pub http: reqwest::Client,
    pub prefs: Arc<Prefs>,
    pub db: Arc<AppDatabase>,
    pub secure: Arc<SecureStore>,
    pub po_tokens: Arc<PoTokenEngine>,
    pub tube: Arc<InnerTubeMusicApi>,
    pub addons: Arc<AddonApi>,
    pub session_keeper: Arc<YtSessionKeeper>,
    pub rate_guard: Arc<LastFmRateGuard>,
    pub lastfm_api: Arc<LastFmApiService>,
    pub auth_repo: Arc<AuthRepository>,
    pub listen_brainz: Arc<ListenBrainzScrobbler>,
    pub libre_fm: Arc<LibreFmScrobbler>,
    pub extra_scrobblers: Arc<ExtraScrobblers>,
    pub scrobbler: Arc<ScrobbleRepository>,
    pub lastfm_home: Arc<HomeRepository>,
    pub official_artwork: Arc<OfficialArtworkService>,
    pub animated_artwork: Arc<AnimatedArtworkService>,
    pub lyrics_repo: Arc<LyricsRepository>,
    pub lyrics_translator: Arc<LyricsTranslator>,
    pub search_repo: Arc<SearchRepository>,
    pub feed_repo: Arc<FeedRepository>,
    pub spotify_auth: Arc<SpotifyAuth>,
    pub spotify_api: Arc<SpotifyApi>,
    pub jam: Arc<JamController>,
    pub playlists: Arc<PlaylistRepository>,
    pub downloads: Arc<DownloadManager>,
    pub yt_library_sync: Arc<YtLibrarySync>,
    pub discord_presence: Arc<DiscordPresenceService>,
    pub update_service: Arc<UpdateService>,
    pub equalizer: Arc<EqualizerController>,
    pub ear_calibration: Arc<EarCalibrationService>,
    pub autoeq: Arc<AutoEqClient>,
    pub audio_output: Arc<AudioOutputController>,
    pub playback: Arc<PlaybackService>,
    pub(crate) companion: Arc<crate::companion::CompanionHost>,
    pub spectrum: Arc<SpectrumStreamController>,
    pub jam_sync: Arc<JamSyncBridge>,
    app_handle: Arc<Mutex<Option<AppHandle>>>,
}

impl AppState {
    /// Resolves the application support directory:
    /// 1) Portable mode: `<exe_dir>/data` when `--portable`, `<exe_dir>/.portable`,
    ///    or an existing `<exe_dir>/data` folder is present.
    /// 2) Desktop mode: `%APPDATA%/Clash-Projects/LastWave` (matching official
    ///    LastWave Desktop builds so existing library, stats, and prefs persist).
    pub fn default_app_support_dir() -> PathBuf {
        if let Ok(exe) = std::env::current_exe() {
            if let Some(exe_dir) = exe.parent() {
                let portable_data = exe_dir.join("data");
                let has_flag = std::env::args().any(|a| a == "--portable");
                // A Flutter build's `data/` holds its engine assets, not user data: never treat it
                // as portable mode, or a Flutter → Rust upgrade in place would start from nothing.
                let flutter_assets = portable_data.join("flutter_assets").exists();
                if has_flag
                    || (portable_data.is_dir() && !flutter_assets)
                    || exe_dir.join(".portable").exists()
                    || exe_dir.join("lastwave.db").exists()
                {
                    return portable_data;
                }
            }
        }
        let data = dirs::data_dir().unwrap_or_else(|| PathBuf::from("."));
        let dir = data.join("Clash-Projects").join("LastWave");
        legacy_flutter_support_dir(&data, &dir).unwrap_or(dir)
    }

    /// Initializes all backend stores and services rooted at `app_support_dir`.
    pub fn new(app_support_dir: PathBuf) -> Self {
        let _ = std::fs::create_dir_all(&app_support_dir);

        let http = HttpClientFactory::create().unwrap_or_else(|_| reqwest::Client::new());
        let prefs = Arc::new(Prefs::load(&app_support_dir));
        crate::storage::diagnostics_log::DiagnosticsLog::init(&app_support_dir.join("logs"), false);
        let db = Arc::new(AppDatabase::open(&app_support_dir));
        let secure = Arc::new(SecureStore::from_app_support_dir(&app_support_dir));

        let auth_store = Arc::new(crate::extractor::yt_auth_store::YtAuthStore::new(
            Arc::clone(&secure),
        ));
        let po_tokens = Arc::new(PoTokenEngine::new(http.clone(), Some(auth_store), None));
        let tube = Arc::new(InnerTubeMusicApi::new(
            http.clone(),
            Arc::clone(&secure),
            Some(Arc::clone(&po_tokens)),
        ));
        {
            let rotation_secure = Arc::clone(&secure);
            tube.set_on_cookies_rotated(Some(
                move |previous: &crate::extractor::innertube_api::YtConnection, next: &str| {
                    let _profiles = crate::commands::extractor::YT_PROFILE_LOCK
                        .lock()
                        .unwrap_or_else(|error| error.into_inner());
                    let mut profiles =
                        crate::commands::extractor::load_yt_profiles(&rotation_secure);
                    if !crate::extractor::innertube_api::YtProfile::update_rotated_cookies(
                        &mut profiles,
                        previous,
                        next,
                    ) {
                        return;
                    }
                    crate::commands::extractor::save_yt_profiles(&rotation_secure, &mut profiles);
                },
            ));
        }
        tube.attach_disk_cache(Arc::clone(&db));
        let lang_tag = prefs.app_language_tag();
        let app_lang = crate::models::app_language::AppLanguage::from_tag(if lang_tag.is_empty() {
            None
        } else {
            Some(lang_tag.as_str())
        });
        let env_locale = std::env::var("LC_ALL")
            .ok()
            .filter(|v| !v.is_empty())
            .or_else(|| std::env::var("LANG").ok().filter(|v| !v.is_empty()));
        tube.set_hl(app_lang.innertube_hl_for_locale(env_locale.as_deref()));
        tube.set_gl(&app_lang.innertube_gl_for_locale(env_locale.as_deref()));
        let session_keeper = Arc::new(YtSessionKeeper::new());

        let rate_guard = Arc::new(LastFmRateGuard::new());
        let lastfm_api = Arc::new(LastFmApiService::new(Arc::clone(&rate_guard)));
        let auth_repo = Arc::new(AuthRepository::new(
            Arc::clone(&lastfm_api),
            Arc::clone(&prefs),
            Arc::clone(&secure),
        ));

        let listen_brainz = Arc::new(ListenBrainzScrobbler::new(Arc::clone(&prefs)));
        let libre_fm = Arc::new(LibreFmScrobbler::new(Arc::clone(&prefs)));
        let extra_services: Vec<Arc<dyn ExtraScrobbler>> = vec![
            Arc::clone(&listen_brainz) as Arc<dyn ExtraScrobbler>,
            Arc::clone(&libre_fm) as Arc<dyn ExtraScrobbler>,
        ];
        let extra_scrobblers = Arc::new(ExtraScrobblers::new(extra_services));
        let scrobbler = Arc::new(ScrobbleRepository::new(
            Arc::clone(&lastfm_api),
            Arc::clone(&prefs),
            Some(Arc::clone(&extra_scrobblers)),
        ));

        let active_scrobbler_kind = match prefs.primary_scrobbler().as_str() {
            "listenbrainz" => Some(ScrobblerKind::Listenbrainz),
            "librefm" => Some(ScrobblerKind::Librefm),
            _ => Some(ScrobblerKind::Lastfm),
        };
        let lastfm_home = Arc::new(HomeRepository::new(
            Arc::clone(&lastfm_api),
            Arc::clone(&prefs),
            active_scrobbler_kind,
            Some(Arc::clone(&listen_brainz)),
            Some(Arc::clone(&libre_fm)),
        ));

        let official_artwork = Arc::new(OfficialArtworkService::new(
            Some(http.clone()),
            Some(Arc::clone(&db)),
        ));
        let animated_artwork = Arc::new(AnimatedArtworkService::new(
            http.clone(),
            Some(Arc::clone(&db)),
            Some(Arc::clone(&official_artwork)),
            None,
        ));

        let lyrics_repo = Arc::new(LyricsRepository::new(
            Some(http.clone()),
            Some(Arc::clone(&tube)),
            Some(Arc::clone(&db)),
        ));
        let lyrics_translator = Arc::new(LyricsTranslator::with_client(http.clone()));
        let search_repo = Arc::new(SearchRepository::new(Arc::clone(&tube), Arc::clone(&db)));
        let feed_repo = Arc::new(FeedRepository::new(
            Arc::clone(&lastfm_api),
            Arc::clone(&tube),
            Arc::clone(&lastfm_home),
            {
                let p = Arc::clone(&prefs);
                Arc::new(move || p.last_fm_api_key())
            },
            Some(Arc::clone(&db)),
            Some(Arc::clone(&official_artwork)),
            FeedHooks::default(),
        ));

        let spotify_auth = Arc::new(SpotifyAuth::new(
            Arc::clone(&secure),
            Arc::clone(&prefs),
            http.clone(),
        ));
        let spotify_api = Arc::new(SpotifyApi::new(Arc::clone(&spotify_auth)));
        official_artwork.set_spotify_auth(Arc::clone(&spotify_auth));
        let jam = Arc::new(JamController::new(Arc::clone(&prefs), http.clone()));

        let playlists = Arc::new(PlaylistRepository::new(Arc::clone(&db)));
        let downloads = Arc::new(DownloadManager::new(
            Arc::clone(&db),
            Arc::clone(&prefs),
            &app_support_dir,
        ));
        let yt_library_sync = Arc::new(YtLibrarySync::new(
            Arc::clone(&db),
            Arc::clone(&tube),
            Arc::clone(&playlists),
            {
                let p = Arc::clone(&prefs);
                Arc::new(move || p.sync_yt_library())
            },
            None,
            None,
        ));

        let discord_presence = DiscordPresenceService::new(Arc::clone(&prefs));
        let update_service = Arc::new(UpdateService::new());

        let addons = Arc::new(AddonApi::new(http.clone(), Arc::clone(&prefs)));
        let app_handle_slot: Arc<Mutex<Option<AppHandle>>> = Arc::new(Mutex::new(None));
        let quota_handle = Arc::clone(&app_handle_slot);
        let on_addon_quota: AddonQuotaNoticeFn = Arc::new(move |msg: &str| {
            if let Ok(guard) = quota_handle.lock() {
                if let Some(ref handle) = *guard {
                    let _ = handle.emit("addon:quota", msg.to_string());
                }
            }
        });

        let equalizer = Arc::new(EqualizerController::new(Arc::clone(&prefs)));
        let ear_calibration = Arc::new(crate::audio::ear_calibration::EarCalibrationService::new(
            &app_support_dir,
            Arc::clone(&equalizer),
        ));
        let autoeq = Arc::new(AutoEqClient::new(http.clone()));
        let playback = PlaybackService::new(
            Arc::clone(&tube),
            Arc::clone(&addons) as Arc<dyn crate::audio::playback_service::LosslessSourceBackend>,
            Arc::clone(&scrobbler),
            Arc::clone(&downloads),
            PrefsHandle::new(Arc::clone(&prefs)),
            SessionStore::new(Arc::clone(&db)),
            Arc::clone(&official_artwork),
            Some(on_addon_quota),
        );
        let audio_output = Arc::new(AudioOutputController::with_backends(
            Arc::clone(&prefs),
            Arc::new(WasapiEngine::new()),
            Arc::new(PlaybackServiceOutputSink::new(Arc::clone(&playback))),
        ));
        let spectrum = Arc::new(SpectrumStreamController::new());
        {
            let spectrum_cb = Arc::clone(&spectrum);
            playback.add_snapshot_listener(Arc::new(move |snap| {
                spectrum_cb.update_playback(snap);
            }));
            // Real-time Studio Master Clarity: playback says when it needs
            // live analysis, the spectrum tap sends estimates back.
            let spectrum_live = Arc::clone(&spectrum);
            playback.set_live_clarity_hook(Arc::new(move |on| spectrum_live.set_clarity_live(on)));
            let pb = Arc::downgrade(&playback);
            spectrum.set_clarity_sink(Arc::new(move |url, profile| {
                if let Some(pb) = pb.upgrade() {
                    pb.on_live_clarity(url, profile);
                }
            }));
        }
        let jam_sync = Arc::new(JamSyncBridge::new(Arc::clone(&jam), Arc::clone(&playback)));
        let companion = Arc::new(crate::companion::CompanionHost::new(
            Arc::clone(&prefs),
            Arc::clone(&secure),
            Arc::new(crate::companion_library::LibrarySync {
                db: Arc::clone(&db),
                playlists: Arc::clone(&playlists),
                app_handle: Arc::clone(&app_handle_slot),
            }),
        ));

        Self {
            app_support_dir,
            http,
            prefs,
            db,
            secure,
            po_tokens,
            tube,
            addons,
            session_keeper,
            rate_guard,
            lastfm_api,
            auth_repo,
            listen_brainz,
            libre_fm,
            extra_scrobblers,
            scrobbler,
            lastfm_home,
            official_artwork,
            animated_artwork,
            lyrics_repo,
            lyrics_translator,
            search_repo,
            feed_repo,
            spotify_auth,
            spotify_api,
            jam,
            playlists,
            downloads,
            yt_library_sync,
            discord_presence,
            update_service,
            equalizer,
            ear_calibration,
            autoeq,
            audio_output,
            playback,
            spectrum,
            jam_sync,
            companion,
            app_handle: app_handle_slot,
        }
    }

    /// Attaches the Tauri `AppHandle` once the application setup hook runs.
    pub fn set_app_handle(&self, handle: AppHandle) {
        self.po_tokens.set_host(Arc::new(
            crate::extractor::ephemeral_webview_broker::TauriBotGuardHost::new(handle.clone()),
        ));
        let emit_handle = handle.clone();
        self.yt_library_sync
            .set_on_synced(Some(Arc::new(move |playlists_changed| {
                let _ = emit_handle.emit("yt-library-synced", playlists_changed);
            })));
        if let Ok(mut guard) = self.app_handle.lock() {
            *guard = Some(handle);
        }
    }

    /// Returns a cloned `AppHandle` if attached.
    pub fn app_handle(&self) -> Option<AppHandle> {
        self.app_handle.lock().ok().and_then(|g| g.clone())
    }

    /// Emits a Tauri event to all windows if `AppHandle` is attached.
    pub fn emit_event<S: Serialize + Clone>(&self, event: &str, payload: S) {
        if let Some(handle) = self.app_handle() {
            let _ = handle.emit(event, payload);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::legacy_flutter_support_dir;

    #[test]
    fn flutter_data_dir_is_kept_until_the_new_one_has_data() {
        let root = std::env::temp_dir().join(format!("lw_legacy_{}", std::process::id()));
        let current = root.join("Clash-Projects").join("LastWave");
        let flutter = root.join("com.lastwave.lastwave_desktop");
        std::fs::create_dir_all(&flutter).unwrap();
        assert_eq!(
            legacy_flutter_support_dir(&root, &current),
            None,
            "no Flutter data yet"
        );

        std::fs::write(flutter.join("lastwave.db"), b"").unwrap();
        assert_eq!(
            legacy_flutter_support_dir(&root, &current),
            Some(flutter.clone())
        );

        std::fs::create_dir_all(&current).unwrap();
        std::fs::write(current.join("shared_preferences.json"), b"{}").unwrap();
        assert_eq!(
            legacy_flutter_support_dir(&root, &current),
            None,
            "new folder wins once used"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
