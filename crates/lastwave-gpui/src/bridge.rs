use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use gpui::Context;
use lastwave_core::{
    audio::playback_service::{LosslessResolveError, LosslessSourceBackend},
    integrations::{
        addons::addon_api::AddonApi,
        artwork::official_artwork_service::OfficialArtworkService,
        jam::jam_client::JamSnapshot,
        lyrics::{local_lyrics, lyrics_repository::LyricsRepository},
    },
    models::{
        lyrics_models::LyricsResult,
        player_state::PlayerSnapshot,
        stream_models::{PlayableTrack, ResolvedStream},
    },
    plugins::ui_schema::UiThemeLayout,
    state::AppState,
    storage::download_manager::{BoxFuture, DownloadEntry, DownloadStatus, DownloadStreamResolver},
    CoreEvent, EventBus,
};

use crate::{
    state::{AppHandle, ToastSeverity},
    theme::AppTheme,
    LastWaveApp,
};

/// Bridges `lastwave-core` services (`DownloadManager`) to stream/metadata/lyrics resolution.
pub struct AppDownloadStreamResolver {
    pub addons: Arc<AddonApi>,
    pub tube: Arc<lastwave_core::extractor::innertube_api::InnerTubeMusicApi>,
    pub lyrics: Arc<LyricsRepository>,
    pub artwork: Arc<OfficialArtworkService>,
    pub event_bus: EventBus,
}

impl AppDownloadStreamResolver {
    pub fn from_state(state: &Arc<AppState>) -> Self {
        Self {
            addons: Arc::clone(&state.addons),
            tube: Arc::clone(&state.tube),
            lyrics: Arc::clone(&state.lyrics_repo),
            artwork: Arc::clone(&state.official_artwork),
            event_bus: state.event_bus.clone(),
        }
    }
}

impl DownloadStreamResolver for AppDownloadStreamResolver {
    fn is_lossless_configured(&self) -> bool {
        self.addons.is_configured()
    }

    fn resolve_lossless_stream<'a>(
        &'a self,
        title: &'a str,
        artist: &'a str,
        album: &'a str,
        preferred_quality: i32,
    ) -> BoxFuture<'a, Option<ResolvedStream>> {
        Box::pin(async move {
            match self
                .addons
                .resolve_stream(title, artist, album, 0, preferred_quality as i64)
                .await
            {
                Ok(stream) => stream,
                Err(LosslessResolveError::Quota(msg)) => {
                    self.event_bus.emit(CoreEvent::Toast {
                        level: "warn".to_string(),
                        message: msg,
                    });
                    None
                }
                Err(LosslessResolveError::Other(_)) => None,
            }
        })
    }

    fn match_best_video_id<'a>(
        &'a self,
        title: &'a str,
        artist: &'a str,
    ) -> BoxFuture<'a, Option<String>> {
        Box::pin(async move {
            self.tube
                .find_best_match_or_null(title, artist, &HashSet::new())
                .await
                .map(|m| m.video_id)
                .filter(|id| !id.is_empty())
        })
    }

    fn match_best_effort_video_id<'a>(
        &'a self,
        title: &'a str,
        artist: &'a str,
    ) -> BoxFuture<'a, Option<String>> {
        Box::pin(async move {
            self.tube
                .find_best_effort_match_or_null(title, artist, &HashSet::new())
                .await
                .map(|m| m.video_id)
                .filter(|id| !id.is_empty())
        })
    }

    fn resolve_youtube_download_stream<'a>(
        &'a self,
        video_id: &'a str,
    ) -> BoxFuture<'a, Option<ResolvedStream>> {
        Box::pin(async move { self.tube.resolve_download_stream(video_id).await })
    }

    fn resolve_lyrics<'a>(
        &'a self,
        title: &'a str,
        artist: &'a str,
        album: &'a str,
    ) -> BoxFuture<'a, LyricsResult> {
        Box::pin(async move {
            let exclude = HashSet::new();
            self.lyrics
                .get_lyrics(
                    title, artist, album, None, false, true, None, "auto", &exclude,
                )
                .await
        })
    }

    fn resolve_artwork_url<'a>(
        &'a self,
        title: &'a str,
        artist: &'a str,
    ) -> BoxFuture<'a, Option<String>> {
        Box::pin(async move {
            self.artwork
                .resolve_official_artwork(title, artist, "")
                .await
                .map(|r| r.artwork_url)
                .filter(|u| !u.is_empty())
        })
    }
}

static CORE_LISTENERS_ATTACHED: OnceLock<()> = OnceLock::new();

/// Attaches `PlaybackService`, `EqualizerController`, `AudioOutputController`, `Tube`,
/// `DiscordPresenceService`, `JamController`, `SMTC`/`MPRIS`, lyrics auto-resolution,
/// and `DownloadManager` progress polling to `AppState.event_bus`.
pub fn attach_core_listeners(app_state: &Arc<AppState>) {
    if CORE_LISTENERS_ATTACHED.set(()).is_err() {
        return;
    }

    let event_bus = app_state.event_bus.clone();

    // 1. Audio output device watch & initial audio device selection
    {
        let audio_output = Arc::clone(&app_state.audio_output);
        let playback = Arc::clone(&app_state.playback);
        tokio::spawn(async move {
            audio_output.start_device_watch().await;
            let st = audio_output.state();
            if !st.selected_id.is_empty() {
                if let Some(dev) = st.selected() {
                    playback.set_initial_audio_device(&dev.mpv_device_name());
                }
            }
        });
    }

    // 2. Persisted auth loading (YouTube Music & Spotify) + auth stale listener + session restore
    {
        let state = Arc::clone(app_state);
        let bus = event_bus.clone();
        tokio::spawn(async move {
            state.tube.load_persisted_connection().await;
            state.spotify_auth.load().await;
            let connected = state.tube.connection().connected;
            bus.emit(CoreEvent::AuthStateChanged(connected));

            let stale_bus = bus.clone();
            state
                .tube
                .set_on_auth_stale_changed(Some(move |stale: bool| {
                    stale_bus.emit(CoreEvent::PluginEvent {
                        plugin_id: "yt-auth-stale".to_string(),
                        payload: serde_json::json!(stale),
                    });
                }));

            let initial = state.playback.snapshot();
            if initial.current.is_none() && initial.queue.is_empty() {
                state.playback.restore_session().await;
                let restored = state.playback.snapshot();
                if !restored.queue.is_empty() {
                    if let Ok(q_val) = serde_json::to_value(restored.queue.as_slice()) {
                        bus.emit(CoreEvent::QueueUpdated(q_val));
                    }
                }
                if let Ok(s_val) = serde_json::to_value(restored.clone_without_queue()) {
                    bus.emit(CoreEvent::PlayerStateChanged(s_val));
                }
            }
        });
    }

    // 3. Equalizer filter sink -> PlaybackService (latest-curve wins)
    {
        let playback_for_eq = Arc::clone(&app_state.playback);
        let eq_weak = Arc::downgrade(&app_state.equalizer);
        app_state
            .equalizer
            .set_filter_sink(Some(Arc::new(move |_af: &str| {
                let pb = Arc::clone(&playback_for_eq);
                let eq = eq_weak.clone();
                tokio::spawn(async move {
                    if let Some(eq) = eq.upgrade() {
                        pb.set_audio_filter(eq.current_mpv_filter()).await;
                    }
                });
            })));
    }

    // Phone remote: listen again whenever its network comes (back) up.
    {
        let state = Arc::clone(app_state);
        tokio::spawn(async move {
            let mut last_error = String::new();
            loop {
                let error = state
                    .companion
                    .resume(
                        Arc::clone(&state.playback),
                        Arc::clone(&state.audio_output),
                        Arc::clone(&state.search_repo),
                    )
                    .await
                    .err()
                    .unwrap_or_default();
                if !error.is_empty() && error != last_error {
                    lastwave_core::storage::diagnostics_log::DiagnosticsLog::info(&format!(
                        "phone remote unavailable: {error}"
                    ));
                }
                last_error = error;
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        });
    }

    // 4. YouTube library sync & Discord Rich Presence heartbeat
    app_state.yt_library_sync.start();
    {
        let discord_hb = Arc::clone(&app_state.discord_presence);
        let pb_hb = Arc::clone(&app_state.playback);
        tokio::spawn(async move {
            discord_hb
                .start_heartbeat(move || Some(pb_hb.snapshot()))
                .await;
        });
    }

    // 5. Jam remote & snapshot bridges (with prev_jam state tracking)
    {
        let mut remote_rx = app_state.jam.subscribe_remote();
        let jam_sync_remote = Arc::clone(&app_state.jam_sync);
        tokio::spawn(async move {
            loop {
                match remote_rx.recv().await {
                    Ok(event) => jam_sync_remote.apply_remote(event).await,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        });
    }
    {
        let mut snap_rx = app_state.jam.subscribe_snapshot();
        let jam_sync_sess = Arc::clone(&app_state.jam_sync);
        let jam_bus = event_bus.clone();
        tokio::spawn(async move {
            let mut prev_jam: Option<JamSnapshot> = None;
            loop {
                match snap_rx.recv().await {
                    Ok(next) => {
                        jam_sync_sess
                            .on_session_changed(prev_jam.as_ref(), &next)
                            .await;
                        if let Ok(payload) = serde_json::to_value(&next) {
                            jam_bus.emit(CoreEvent::PluginEvent {
                                plugin_id: "jam:snapshot".to_string(),
                                payload,
                            });
                        }
                        prev_jam = Some(next);
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        });
    }

    // 6. Desktop OS media controls (SMTC / MPRIS)
    #[cfg(any(windows, target_os = "macos"))]
    {
        let smtc = Arc::new(lastwave_core::audio::smtc_service::SmtcService::new());
        smtc.set_macos_now_playing(app_state.prefs.macos_now_playing());
        let pb_smtc = Arc::clone(&app_state.playback);
        smtc.set_action_handler(Arc::new(move |action| {
            pb_smtc.handle_media_control_action(action);
        }));
        app_state.playback.attach_smtc(Arc::clone(&smtc));
        smtc.startup(0, None);
    }
    #[cfg(target_os = "linux")]
    {
        let mpris = Arc::new(lastwave_core::audio::mpris_service::MprisService::new());
        mpris.set_handler(Arc::new(
            lastwave_core::audio::playback_service::PlaybackServiceMprisHandler {
                service: Arc::clone(&app_state.playback),
                on_raise: None,
            },
        ));
        app_state.playback.attach_mpris(Arc::clone(&mpris));
        let initial = app_state.playback.snapshot();
        tokio::spawn(async move {
            mpris.startup(Some(initial)).await;
        });
    }

    // 7. Playback snapshot listener -> Spectrum, Discord, Jam, QueueUpdated, PlayerStateChanged, Lyrics
    {
        let prev_player_snap: Arc<Mutex<Option<PlayerSnapshot>>> = Arc::new(Mutex::new(None));
        let last_lyrics_track_id: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let spectrum = Arc::clone(&app_state.spectrum);
        let discord = Arc::clone(&app_state.discord_presence);
        let jam_sync = Arc::clone(&app_state.jam_sync);
        let pb_bus = event_bus.clone();
        let lyrics_repo = Arc::clone(&app_state.lyrics_repo);
        let prefs = Arc::clone(&app_state.prefs);
        let playback_ref = Arc::clone(&app_state.playback);

        app_state
            .playback
            .add_snapshot_listener(Arc::new(move |snap| {
                spectrum.update_playback(snap);

                if discord.should_dispatch() {
                    let discord_snap = Arc::clone(&discord);
                    let snap_clone = snap.clone_without_queue();
                    tokio::spawn(async move {
                        discord_snap.on_snapshot(snap_clone).await;
                    });
                }

                let jam_active = jam_sync.is_active();
                let (prev_for_jam, queue_changed, track_changed) = match prev_player_snap.lock() {
                    Ok(mut guard) => {
                        let q_changed = guard.as_ref().is_none_or(|p| {
                            p.queue_version != snap.queue_version
                                || p.queue.len() != snap.queue.len()
                                || p.current_index != snap.current_index
                                || !Arc::ptr_eq(&p.queue, &snap.queue)
                        });
                        let prev_id = guard
                            .as_ref()
                            .and_then(|p| p.current.as_ref())
                            .map(PlayableTrack::media_id);
                        let next_id = snap.current.as_ref().map(PlayableTrack::media_id);
                        let t_changed = prev_id != next_id;

                        let prev_jam = if jam_active {
                            guard.as_ref().map(PlayerSnapshot::clone_without_queue)
                        } else {
                            None
                        };

                        match guard.as_mut() {
                            Some(cached) => {
                                if q_changed {
                                    cached.queue = Arc::clone(&snap.queue);
                                    cached.queue_version = snap.queue_version;
                                    cached.current_index = snap.current_index;
                                }
                                if t_changed || cached.current != snap.current {
                                    cached.current = snap.current.clone();
                                }
                                cached.position_ms = snap.position_ms;
                            }
                            None => {
                                *guard = Some(snap.clone());
                            }
                        }
                        (prev_jam, q_changed, t_changed)
                    }
                    Err(_) => (None, true, true),
                };

                if jam_active {
                    let jam_sync_pb = Arc::clone(&jam_sync);
                    let next_clone = snap.clone_without_queue();
                    tokio::spawn(async move {
                        jam_sync_pb
                            .on_player_snapshot(prev_for_jam.as_ref(), &next_clone)
                            .await;
                    });
                }

                if queue_changed {
                    if let Ok(q_val) = serde_json::to_value(snap.queue.as_slice()) {
                        pb_bus.emit(CoreEvent::QueueUpdated(q_val));
                    }
                }

                if let Ok(snap_val) = serde_json::to_value(snap.clone_without_queue()) {
                    pb_bus.emit(CoreEvent::PlayerStateChanged(snap_val));
                }

                if track_changed {
                    if let Some(track) = snap.current.clone() {
                        let track_id = track.media_id();
                        let should_fetch = last_lyrics_track_id
                            .lock()
                            .map(|mut g| {
                                if g.as_deref() == Some(track_id.as_str()) {
                                    false
                                } else {
                                    *g = Some(track_id.clone());
                                    true
                                }
                            })
                            .unwrap_or(true);

                        if should_fetch {
                            let repo = Arc::clone(&lyrics_repo);
                            let bus = pb_bus.clone();
                            let pb = Arc::clone(&playback_ref);
                            let word_by_word = prefs.word_by_word();
                            let preferred = prefs.lyrics_provider_id();
                            tokio::spawn(async move {
                                let local_res = if !track.playback_url.is_empty() {
                                    let url = track.playback_url.clone();
                                    tokio::task::spawn_blocking(move || {
                                        local_lyrics::read_local_lyrics(&url)
                                    })
                                    .await
                                    .ok()
                                    .flatten()
                                } else {
                                    None
                                };

                                let res = if let Some(local) = local_res.filter(|r| !r.is_empty()) {
                                    local
                                } else {
                                    let dur_secs = if track.duration_ms > 0 {
                                        Some(track.duration_ms / 1000)
                                    } else {
                                        None
                                    };
                                    let vid = if track.video_id.is_empty() {
                                        None
                                    } else {
                                        Some(track.video_id.as_str())
                                    };
                                    let excludes = HashSet::new();
                                    let partial_bus = bus.clone();
                                    let partial_pb = Arc::clone(&pb);
                                    let partial_tid = track_id.clone();
                                    let fetched = repo
                                        .get_lyrics_with_partials(
                                            &track.title,
                                            &track.artist,
                                            &track.album,
                                            dur_secs,
                                            false,
                                            word_by_word,
                                            vid,
                                            &preferred,
                                            &excludes,
                                            move |partial| {
                                                let still_current = partial_pb
                                                    .snapshot()
                                                    .current
                                                    .as_ref()
                                                    .map(PlayableTrack::media_id)
                                                    .as_deref()
                                                    == Some(partial_tid.as_str());
                                                if still_current {
                                                    if let Ok(payload) =
                                                        serde_json::to_value(&partial)
                                                    {
                                                        partial_bus.emit(
                                                            CoreEvent::LyricsResolved {
                                                                track_id: partial_tid.clone(),
                                                                payload,
                                                            },
                                                        );
                                                    }
                                                }
                                            },
                                        )
                                        .await;
                                    if fetched.is_empty() && !track.playback_url.is_empty() {
                                        let url = track.playback_url.clone();
                                        tokio::task::spawn_blocking(move || {
                                            local_lyrics::read_local_lyrics(&url)
                                        })
                                        .await
                                        .ok()
                                        .flatten()
                                        .unwrap_or(fetched)
                                    } else {
                                        fetched
                                    }
                                };

                                let still_current = pb
                                    .snapshot()
                                    .current
                                    .as_ref()
                                    .map(PlayableTrack::media_id)
                                    .as_deref()
                                    == Some(track_id.as_str());
                                if still_current {
                                    if let Ok(payload) = serde_json::to_value(&res) {
                                        bus.emit(CoreEvent::LyricsResolved { track_id, payload });
                                    }
                                }
                            });
                        }
                    }
                }
            }));
    }

    // Skip historical completions at startup. Coalesce network chunks and
    // sleep until a real mutation, even during a stalled transfer.
    let downloads = Arc::clone(&app_state.downloads);
    let mut previous = downloads.snapshot();
    tokio::spawn(async move {
        loop {
            downloads.changed().await;
            let current = downloads.snapshot();
            if Arc::ptr_eq(&previous, &current) {
                continue;
            }
            publish_download_changes(&previous.entries, &current.entries, &event_bus);
            previous = current;
            if previous.has_active() {
                tokio::time::sleep(Duration::from_millis(350)).await;
            }
        }
    });
}

fn publish_download_changes(previous: &[DownloadEntry], current: &[DownloadEntry], bus: &EventBus) {
    let mut old: HashMap<_, _> = previous.iter().map(|e| (e.key.as_str(), e)).collect();
    for entry in current {
        if old.remove(entry.key.as_str()) == Some(entry) {
            continue;
        }
        let status = match entry.status {
            DownloadStatus::Queued => "queued",
            DownloadStatus::Downloading => "downloading",
            DownloadStatus::Done => "done",
            DownloadStatus::Error => "error",
        };
        bus.emit(CoreEvent::DownloadProgress {
            id: entry.key.clone(),
            progress: entry.progress as f32,
            status: status.into(),
        });
    }
    // Cancellation and deletion can leave no active rows to trigger another event.
    for key in old.into_keys() {
        bus.emit(CoreEvent::DownloadProgress {
            id: key.to_owned(),
            progress: 0.,
            status: "removed".into(),
        });
    }
}

/// Bridges `lastwave-core` `EventBus` broadcasts into GPUI's foreground executor.
pub fn spawn_event_bridge(event_bus: EventBus, cx: &mut Context<LastWaveApp>) {
    let mut rx = event_bus.subscribe();
    cx.spawn(async move |this, cx| {
        let mut last_track_id: Option<String> = None;
        let mut last_connected: Option<bool> = None;
        // Position ticks arrive several times per second. Only the surfaces that
        // actually render progress may re-render for them; everything else waits
        // for a track/play-state/error change.
        let mut last_is_playing = false;
        let mut last_playback_error: Option<String> = None;
        loop {
            let event = match rx.recv().await {
                Ok(ev) => ev,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            };

            let updated = this.update(cx, |app, cx| match event {
                CoreEvent::PluginEvent { plugin_id, payload } => {
                    match plugin_id.as_str() {
                        "ui_theme_layout" => {
                            match serde_json::from_value::<UiThemeLayout>(payload) {
                                Ok(schema) => {
                                    let theme = AppTheme::from_schema_with_prefs(
                                        schema,
                                        &app.app_state.prefs,
                                    );
                                    app.propagate_theme(theme, cx);
                                }
                                Err(err) => {
                                    app.push_toast(
                                        ToastSeverity::Error,
                                        "Theme JSON error".to_string(),
                                        Some(err.to_string()),
                                        cx,
                                    );
                                }
                            }
                        }
                        "yt-connection-changed" | "yt-auth-stale" => {
                            let connected = app.app_state.tube.connection().connected;
                            let stale = app.app_state.tube.auth_stale();
                            let _ = app.title_bar.update(cx, |tb, cx| {
                                tb.sync_account(&app.app_state);
                                cx.notify();
                            });
                            let _ = app.auth_view.update(cx, |v, cx| {
                                v.signed_in = connected;
                                v.auth_stale = stale;
                                cx.notify();
                            });
                            let _ = app.settings_view.update(cx, |_, cx| cx.notify());
                            let _ = app.home_view.update(cx, |_, cx| cx.notify());
                            let _ = app.collections_view.update(cx, |_, cx| cx.notify());
                            let _ = app.jam_view.update(cx, |_, cx| cx.notify());
                            // Same shell-wide invalidation as AuthStateChanged.
                            let handle = AppHandle::new(cx.weak_entity());
                            cx.defer(move |cx| handle.refresh_playlist_views(cx));
                            cx.notify();
                        }
                        "jam:snapshot" => {
                            if let Ok(jam_snap) = serde_json::from_value::<JamSnapshot>(payload) {
                                let _ = app.jam_view.update(cx, |v, cx| {
                                    v.apply_jam_snapshot(jam_snap, cx);
                                });
                            }
                        }
                        // The phone merged playlists, likes or history.
                        "companion-library-synced" => {
                            let _ = app.stats_view.update(cx, |v, cx| v.mark_dirty(cx));
                            let handle = AppHandle::new(cx.weak_entity());
                            cx.defer(move |cx| handle.refresh_playlist_views(cx));
                        }
                        "stats:genres" => {
                            let _ = app.stats_view.update(cx, |_, cx| cx.notify());
                        }
                        "updates:progress" => {
                            let received = payload
                                .get("received")
                                .and_then(serde_json::Value::as_u64)
                                .unwrap_or(0);
                            let total = payload
                                .get("total")
                                .and_then(serde_json::Value::as_u64)
                                .unwrap_or(0);
                            let _ = app.updates_view.update(cx, |v, cx| {
                                v.download_received = received;
                                v.download_total = total;
                                cx.notify();
                            });
                        }
                        _ => {
                            cx.notify();
                        }
                    }
                }
                CoreEvent::Toast { level, message } => {
                    let severity = ToastSeverity::from_level(&level);
                    let title = severity.label().to_string();
                    app.push_toast(severity, title, Some(message), cx);
                }
                CoreEvent::PlayerStateChanged(val) => {
                    if let Ok(snap) = serde_json::from_value::<PlayerSnapshot>(val) {
                        // CRITICAL: PlayerStateChanged carries clone_without_queue(), so NEVER overwrite queue.
                        app.player_state.apply_snapshot(&snap, false);

                        let next_tid = snap.current.as_ref().map(PlayableTrack::media_id);
                        let track_changed_now = next_tid != last_track_id;
                        let play_state_changed = snap.is_playing != last_is_playing;
                        let error_changed = snap.error != last_playback_error;
                        last_is_playing = snap.is_playing;
                        last_playback_error = snap.error.clone();
                        if track_changed_now {
                            last_track_id = next_tid;
                            let title =
                                lastwave_core::audio::taskbar_controls::format_window_title(&snap);
                            app.pending_window_title = Some(title);
                            // A new play is written to the local play log at track start; let the
                            // stats view reload lazily the next time it is rendered.
                            let _ = app.stats_view.update(cx, |v, cx| {
                                v.mark_dirty(cx);
                            });
                            // The current track drives the liked hearts and playlist-backed
                            // caches in these views; refresh them once per track change (not on
                            // every position tick).
                            let handle = AppHandle::new(cx.weak_entity());
                            cx.defer(move |cx| handle.refresh_playlist_views(cx));
                            let tid = last_track_id.clone();
                            let _ = app.modal_host.update(cx, |mh, cx| {
                                mh.on_track_changed(tid.as_deref(), cx);
                            });
                        }

                        let pb_err = snap.error.clone();
                        // Always cheap: the error banner and the two surfaces
                        // that render playback progress (dock seekbar, lyrics).
                        let _ = app.toast_host.update(cx, |th, cx| {
                            th.set_playback_error(pb_err, cx);
                        });
                        let _ = app.player_dock.update(cx, |v, cx| {
                            v.apply_snapshot(&snap, false, cx);
                        });
                        // The karaoke view subscribes to PlayerStateChanged itself and
                        // re-anchors its clock there; updating it here too doubled the
                        // per-tick notify and raced its buffering/speed state.

                        // Pure position tick: do NOT relayout the shell, feed,
                        // queue, canvas, mini player or the full Now Playing page.
                        if !track_changed_now && !play_state_changed && !error_changed {
                            return;
                        }

                        let _ = app.now_playing_view.update(cx, |v, cx| {
                            v.player.apply_snapshot(&snap, false);
                            cx.notify();
                        });
                        let _ = app.mini_player_view.update(cx, |v, cx| {
                            v.player.apply_snapshot(&snap, false);
                            cx.notify();
                        });
                        let _ = app.queue_view.update(cx, |v, cx| {
                            v.current_index = snap.current_index;
                            v.is_playing = snap.is_playing;
                            cx.notify();
                        });
                        let _ = app.output_path_panel.update(cx, |v, cx| {
                            v.player.apply_snapshot(&snap, false);
                            cx.notify();
                        });
                        // Pages are cached views and read play state straight from
                        // the playback service: redraw the visible one (playing row,
                        // play/pause glyphs) on these rare changes.
                        let page = app.active_page().entity_id();
                        gpui::App::notify(cx, page);
                        cx.notify();
                    }
                }
                CoreEvent::QueueUpdated(val) => {
                    if let Ok(tracks) = serde_json::from_value::<Vec<PlayableTrack>>(val) {
                        app.player_state.update_queue(&tracks);
                        let _ = app.queue_view.update(cx, |v, cx| {
                            v.set_queue(&tracks, cx);
                        });
                        let _ = app.player_dock.update(cx, |v, cx| {
                            v.player.update_queue(&tracks);
                            cx.notify();
                        });
                        let _ = app.now_playing_view.update(cx, |v, cx| {
                            v.player.update_queue(&tracks);
                            cx.notify();
                        });
                        let _ = app.mini_player_view.update(cx, |v, cx| {
                            v.player.update_queue(&tracks);
                            cx.notify();
                        });
                        // A queue swap also invalidates playlist/library caches that render
                        // from the queue (collections, home, search, library).
                        let handle = AppHandle::new(cx.weak_entity());
                        cx.defer(move |cx| handle.refresh_playlist_views(cx));
                        cx.notify();
                    }
                }
                CoreEvent::LyricsResolved { track_id, payload } => {
                    if let Ok(res) = serde_json::from_value::<LyricsResult>(payload) {
                        let _ = app.karaoke_view.update(cx, |v, cx| {
                            v.apply_lyrics(&track_id, &res, cx);
                        });
                        let _ = app.now_playing_view.update(cx, |v, cx| {
                            v.lyrics_track_id = Some(track_id.clone());
                            v.lyrics = Some(res.clone());
                            cx.notify();
                        });
                        let _ = app.mini_player_view.update(cx, |v, cx| {
                            v.lyrics = Some(res.clone());
                            cx.notify();
                        });
                        cx.notify();
                    }
                }
                CoreEvent::AuthStateChanged(connected) => {
                    let changed = last_connected != Some(connected);
                    last_connected = Some(connected);
                    let _ = app.title_bar.update(cx, |tb, cx| {
                        tb.sync_account(&app.app_state);
                        cx.notify();
                    });
                    let _ = app.auth_view.update(cx, |v, cx| {
                        v.signed_in = connected;
                        cx.notify();
                    });
                    let _ = app.settings_view.update(cx, |_, cx| cx.notify());
                    let _ = app.collections_view.update(cx, |_, cx| cx.notify());
                    if changed {
                        let _ = app.home_view.update(cx, |v, cx| {
                            v.refresh(cx);
                        });
                    }
                    // Account changes invalidate playlist/library caches shell-wide.
                    let handle = AppHandle::new(cx.weak_entity());
                    cx.defer(move |cx| handle.refresh_playlist_views(cx));
                    cx.notify();
                }
                CoreEvent::DownloadProgress { .. } => {
                    let snapshot = app.app_state.downloads.snapshot();
                    app.library_view
                        .update(cx, |v, cx| v.on_download_progress(snapshot.clone(), cx));
                    app.collections_view
                        .update(cx, |v, cx| v.on_download_progress(snapshot, cx));
                }
            });

            if updated.is_err() {
                break;
            }
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn download_events_skip_unchanged_rows_and_report_progress_and_removal() {
        let bus = EventBus::default();
        let mut events = bus.subscribe();
        let entry = |key: &str, progress| DownloadEntry {
            key: key.to_owned(),
            status: DownloadStatus::Downloading,
            progress,
            ..Default::default()
        };
        let before = [entry("moving", 0.25), entry("same", 0.5), entry("gone", 0.)];
        let after = [entry("same", 0.5), entry("moving", 0.75)];
        publish_download_changes(&before, &after, &bus);
        assert!(
            matches!(events.try_recv(), Ok(CoreEvent::DownloadProgress { id, progress, status })
            if id == "moving" && progress == 0.75 && status == "downloading")
        );
        assert!(
            matches!(events.try_recv(), Ok(CoreEvent::DownloadProgress { id, status, .. })
            if id == "gone" && status == "removed")
        );
        publish_download_changes(&after, &after, &bus);
        assert!(events.try_recv().is_err());
    }
}
