use crate::components::ScrollSurface as _;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    canvas, div, prelude::*, px, AnyElement, Context, Entity, FontWeight, MouseButton, Window,
};
use gpui_component::{
    input::{InputEvent, InputState, TextInput},
};
use lastwave_core::{
    integrations::{
        importers::playlist_import::{
            import_preview_with, preview_playlist_link_with, PlaylistTrackSource,
            ResolvedPlaylist, ResolvedTrack,
        },
    },
    state::AppState,
    storage::playlists::StoredTrack,
    CoreEvent,
};

use crate::{
    components::{
        artwork::{artwork_tile, ArtworkCache},
        controls::LwButton,
        slider::{WaveSlider, WaveSliderState},
        video_surface::{resolve_motion, window_hwnd, VideoSurface},
        yt_login::YtLoginWebview,
    },
    state::{AppHandle, ModalKind, ToastSeverity, TrackSummary},
    theme::{icon_box, AppTheme, GlassElevation, IconSize, WaveIcon},
    views::navigation::Route,
};

pub struct ModalHost {
    pub theme: AppTheme,
    pub app_state: Arc<AppState>,
    pub app_handle: AppHandle,
    pub artwork: Entity<ArtworkCache>,
    pub active_modal: Option<ModalKind>,
    primary_input: Entity<InputState>,
    secondary_input: Entity<InputState>,
    pending_primary_value: Option<String>,
    pending_secondary_value: Option<String>,
    avatar_zoom_slider: Entity<WaveSliderState>,
    avatar_zoom: f32,
    track_props_genre: Option<String>,
    track_props_loading: bool,
    import_status: Option<String>,
    import_busy: bool,
    status_error: Option<String>,
    /// Native mpv surface for the Motion Art modal, shared with the
    /// prepaint closure that positions it.
    motion_video: Rc<RefCell<Option<VideoSurface>>>,
    motion_media_url: Option<String>,
    motion_media_label: Option<String>,
    motion_headers: HashMap<String, String>,
    motion_start_ms: u64,
    motion_looping: bool,
    motion_loading: bool,
    motion_error: Option<String>,
    motion_seq: u64,
    /// The main audio deck was playing and got paused for a music video;
    /// resume it on teardown.
    motion_paused_main: bool,
    /// No native surface on this platform (or creation failed): show artwork.
    motion_unavailable: bool,
    /// Track the surface was opened for; a track change re-runs the lookup.
    motion_track_id: Option<String>,
    /// WebView2/WKWebView sign-in child, alive only while the login modal runs.
    yt_login: Option<YtLoginWebview>,
    yt_login_error: Option<String>,
    yt_login_busy: bool,
}

impl ModalHost {
    pub fn new(
        theme: AppTheme,
        app_state: Arc<AppState>,
        app_handle: AppHandle,
        artwork: Entity<ArtworkCache>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let primary_input = cx.new(|cx| InputState::new(window, cx).placeholder("Enter value..."));
        let secondary_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Secondary value..."));

        // Keep the color-picker preview in sync with the hex draft and let
        // Enter apply it, like the reference dialog's form submit.
        let primary_sub = cx.subscribe_in(
            &primary_input,
            window,
            |this, _, event: &InputEvent, _window, cx| {
                if !matches!(this.active_modal, Some(ModalKind::ColorPicker { .. })) {
                    return;
                }
                match event {
                    InputEvent::Change => cx.notify(),
                    InputEvent::PressEnter { .. } => this.submit_color_picker(cx),
                    _ => {}
                }
            },
        );
        primary_sub.detach();
        let zoom_host = cx.entity().downgrade();
        let zoom_host_commit = zoom_host.clone();
        let avatar_zoom_slider = cx.new(|_| {
            WaveSliderState::new(1.0, 3.0, 1.0)
                .step(0.05)
                .default_value(1.0)
                .on_preview(move |zoom, _window, cx| {
                    if let Some(host) = zoom_host.upgrade() {
                        let _ = host.update(cx, |host, cx| {
                            host.avatar_zoom = zoom.clamp(1.0, 3.0);
                            cx.notify();
                        });
                    }
                })
                .on_commit(move |zoom, _window, cx| {
                    if let Some(host) = zoom_host_commit.upgrade() {
                        let _ = host.update(cx, |host, cx| {
                            host.avatar_zoom = zoom.clamp(1.0, 3.0);
                            cx.notify();
                        });
                    }
                })
        });

        Self {
            theme,
            app_state,
            app_handle,
            artwork,
            active_modal: None,
            primary_input,
            secondary_input,
            pending_primary_value: None,
            pending_secondary_value: None,
            avatar_zoom_slider,
            avatar_zoom: 1.0,
            track_props_genre: None,
            track_props_loading: false,
            import_status: None,
            import_busy: false,
            status_error: None,
            motion_video: Rc::new(RefCell::new(None)),
            motion_media_url: None,
            motion_media_label: None,
            motion_headers: HashMap::new(),
            motion_start_ms: 0,
            motion_looping: true,
            motion_loading: false,
            motion_error: None,
            motion_seq: 0,
            motion_paused_main: false,
            motion_unavailable: false,
            motion_track_id: None,
            yt_login: None,
            yt_login_error: None,
            yt_login_busy: false,
        }
    }

    pub fn open(&mut self, modal: ModalKind, cx: &mut Context<Self>) {
        self.teardown_motion();
        self.teardown_yt_login();
        self.status_error = None;
        self.import_status = None;
        self.import_busy = false;
        self.track_props_genre = None;
        self.track_props_loading = false;
        self.avatar_zoom = 1.0;

        match &modal {
            ModalKind::CreatePlaylist { .. } => {
                self.pending_primary_value = Some(String::new());
            }
            ModalKind::SaveQueue => {
                // Pre-fill a non-colliding name like the reference dialog does.
                let existing: Vec<String> = self
                    .app_state
                    .playlists
                    .all()
                    .into_iter()
                    .map(|p| p.title.trim().to_lowercase())
                    .filter(|t| !t.is_empty())
                    .collect();
                let mut title = "Queue Mix".to_string();
                let mut n = 1;
                while existing.contains(&title.to_lowercase()) {
                    n += 1;
                    title = format!("Queue Mix ({n})");
                }
                self.pending_primary_value = Some(title);
            }
            ModalKind::RenamePlaylist { current_title, .. } => {
                self.pending_primary_value = Some(current_title.clone());
            }
            ModalKind::ImportPlaylist => {
                self.pending_primary_value = Some(String::new());
            }
            ModalKind::CustomSleepTimer => {
                self.pending_primary_value = Some("45".to_string());
            }
            ModalKind::DisplayName { current_name } => {
                self.pending_primary_value = Some(current_name.clone());
            }
            ModalKind::ColorPicker { initial_hex } => {
                self.pending_primary_value = Some(initial_hex.clone());
            }
            ModalKind::LastfmKeyGuide => {
                self.pending_primary_value = Some(self.app_state.prefs.last_fm_api_key());
                self.pending_secondary_value = Some(self.app_state.prefs.last_fm_api_secret());
            }
            ModalKind::AddonUrl => {
                self.pending_primary_value = Some(String::new());
            }
            ModalKind::TrackProperties(track) => {
                self.track_props_loading = true;
                let artwork_svc = Arc::clone(&self.app_state.official_artwork);
                let title = track.title.clone();
                let artist = track.artist.clone();
                cx.spawn(async move |this, cx| {
                    let genre = match artwork_svc.peek_genre(&title, &artist).await {
                        Some(g) => Some(g),
                        None => artwork_svc.resolve_genre(&title, &artist).await,
                    };
                    let _ = this.update(cx, |host, cx| {
                        host.track_props_genre = genre;
                        host.track_props_loading = false;
                        cx.notify();
                    });
                })
                .detach();
            }
            ModalKind::AvatarCrop { .. } => {
                let _ = self
                    .avatar_zoom_slider
                    .update(cx, |s, cx| s.set_value_external(1.0, cx));
            }
            ModalKind::MotionArt => {
                self.start_motion_lookup(cx);
            }
            ModalKind::YtLogin => {
                self.start_yt_login_poll(cx);
            }
            ModalKind::CommandPalette | ModalKind::UpdateDialog => {}
        }

        self.active_modal = Some(modal);
        cx.notify();
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.teardown_motion();
        self.teardown_yt_login();
        if self.active_modal.is_some() {
            self.active_modal = None;
            self.status_error = None;
            cx.notify();
        }
    }

    /// Re-resolves motion art when the track changes under an open Motion Art
    /// modal, so the old track's video never keeps running.
    pub fn on_track_changed(&mut self, track_id: Option<&str>, cx: &mut Context<Self>) {
        if !matches!(self.active_modal, Some(ModalKind::MotionArt)) {
            return;
        }
        if self.motion_track_id.as_deref() != track_id {
            // The music video paused the old track; don't resume it.
            self.motion_paused_main = false;
            self.start_motion_lookup(cx);
            cx.notify();
        }
    }

    /// Destroys the native video surface (and its mpv deck) when the modal
    /// closes or another modal opens.
    fn teardown_motion(&mut self) {
        let resume_at = self.motion_video.borrow_mut().take().and_then(|mut surface| {
            let pos = surface.position();
            surface.dispose();
            pos
        });
        // Hand audio back to the main deck at the point the video reached.
        if std::mem::take(&mut self.motion_paused_main) {
            let pb = Arc::clone(&self.app_state.playback);
            tokio::spawn(async move {
                if let Some(pos) = resume_at {
                    pb.seek(pos).await;
                }
                pb.play_resume().await;
            });
        }
        self.motion_unavailable = false;
        self.motion_track_id = None;
        self.motion_media_url = None;
        self.motion_media_label = None;
        self.motion_headers.clear();
        self.motion_start_ms = 0;
        self.motion_looping = true;
        self.motion_loading = false;
        self.motion_error = None;
    }

    /// Resolves the current track's canvas/motion loop for the video surface.
    fn start_motion_lookup(&mut self, cx: &mut Context<Self>) {
        self.teardown_motion();
        self.motion_media_url = None;
        self.motion_media_label = None;
        self.motion_error = None;
        self.motion_loading = true;
        self.motion_seq = self.motion_seq.wrapping_add(1);
        let seq = self.motion_seq;

        if !self.app_state.prefs.canvas_enabled() {
            self.motion_loading = false;
            self.motion_error =
                Some("Canvas & animated artwork is turned off in Settings.".to_string());
            return;
        }
        let snap = self.app_state.playback.snapshot();
        let Some(track) = snap.current else {
            self.motion_loading = false;
            self.motion_error = Some("Start playing a song to see its motion art.".to_string());
            return;
        };
        self.motion_track_id = Some(track.media_id());

        let state = Arc::clone(&self.app_state);
        let start_ms = snap.position_ms;

        cx.spawn(async move |this, cx| {
            // Prefer the real music video; fall back to the short canvas loop.
            let (url, label, headers, looping) = match resolve_motion(state, track, true).await {
                Some(m) => (Some(m.url), m.label, m.headers, m.looping),
                None => (None, "", HashMap::new(), true),
            };

            let _ = this.update(cx, |host, cx| {
                if host.motion_seq != seq {
                    return;
                }
                host.motion_loading = false;
                match url {
                    Some(url) => {
                        host.motion_media_url = Some(url);
                        host.motion_media_label = Some(label.to_string());
                        host.motion_headers = headers;
                        host.motion_start_ms = start_ms;
                        host.motion_looping = looping;
                    }
                    None => {
                        host.motion_error = Some(
                            "No music video or animated canvas found for this track. Try another track."
                                .to_string(),
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Destroys the sign-in webview (and its browser child window).
    fn teardown_yt_login(&mut self) {
        self.yt_login = None;
        self.yt_login_error = None;
        self.yt_login_busy = false;
    }

    /// Watches the sign-in webview: closes on cancel, finishes once the
    /// session cookies are available.
    fn start_yt_login_poll(&mut self, cx: &mut Context<Self>) {
        self.yt_login_busy = false;
        self.yt_login_error = None;
        // WebKitGTK still needs its event loop, but only while sign-in is open.
        #[cfg(target_os = "linux")]
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(16))
                .await;
            let active = this
                .update(cx, |host, _| host.yt_login.is_some())
                .unwrap_or(false);
            if !active {
                break;
            }
            let context = gtk::glib::MainContext::default();
            while context.pending() {
                context.iteration(false);
            }
        })
        .detach();

        cx.spawn(async move |this, cx| loop {
            tokio::time::sleep(Duration::from_millis(250)).await;
            let keep = this
                .update(cx, |host, cx| {
                    if !matches!(host.active_modal.as_ref(), Some(ModalKind::YtLogin)) {
                        return false;
                    }
                    let cancelled = host
                        .yt_login
                        .as_ref()
                        .map(YtLoginWebview::is_cancelled)
                        .unwrap_or(false);
                    if cancelled {
                        host.close(cx);
                        return false;
                    }
                    let ready = host
                        .yt_login
                        .as_ref()
                        .map(YtLoginWebview::is_ready)
                        .unwrap_or(false);
                    if ready {
                        if let Some(cookie) = host
                            .yt_login
                            .as_ref()
                            .and_then(YtLoginWebview::cookie_header)
                        {
                            host.yt_login = None;
                            host.finish_yt_login(cookie, cx);
                            return false;
                        }
                    }
                    true
                })
                .unwrap_or(false);
            if !keep {
                break;
            }
        })
        .detach();
    }

    /// Hands the captured Cookie header to the real YouTube backend.
    fn finish_yt_login(&mut self, cookie: String, cx: &mut Context<Self>) {
        self.yt_login_busy = true;
        self.yt_login_error = None;
        let state = Arc::clone(&self.app_state);
        let handle = self.app_handle.clone();
        cx.spawn(async move |this, cx| {
            match state.tube.connect_as(&cookie, "", "").await {
                Ok(()) => {
                    let conn = state.tube.connection();
                    state
                        .event_bus
                        .emit(CoreEvent::AuthStateChanged(conn.connected));
                    state.emit_event("yt-connection-changed", conn.clone());
                    state.yt_library_sync.kick();
                    let name = if conn.account_name.is_empty() {
                        "YouTube Music".to_string()
                    } else {
                        conn.account_name.clone()
                    };
                    let _ = cx.update(|cx| {
                        handle.show_toast(
                            ToastSeverity::Success,
                            format!("Connected to {name}"),
                            None,
                            cx,
                        );
                    });
                    let _ = this.update(cx, |host, cx| {
                        host.yt_login_busy = false;
                        host.active_modal = None;
                        cx.notify();
                    });
                }
                Err(e) => {
                    let _ = this.update(cx, |host, cx| {
                        host.yt_login_busy = false;
                        host.yt_login_error = Some(e.to_string());
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    fn apply_pending_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(val) = self.pending_primary_value.take() {
            self.primary_input.update(cx, |inp, cx| {
                inp.set_value(val, window, cx);
            });
        }
        if let Some(val) = self.pending_secondary_value.take() {
            self.secondary_input.update(cx, |inp, cx| {
                inp.set_value(val, window, cx);
            });
        }
    }

    fn render_dialog_card(
        &self,
        title: &str,
        body: AnyElement,
        footer: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let glass = theme.glass(GlassElevation::Overlay);
        div()
            .w(px(440.0))
            .max_w(px(560.0))
            .p_5()
            .rounded(px(glass.radius.max((theme.radius + 4.0).max(10.0))))
            .bg(glass.fill)
            .border_1()
            .border_color(glass.border)
            .shadow_xl()
            .flex()
            .flex_col()
            .gap_4()
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(16.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text_primary)
                            .child(title.to_string()),
                    )
                    .child(
                        div()
                            .id("modal-close-x")
                            .cursor_pointer()
                            .px_1p5()
                            .py_0p5()
                            .rounded(px(4.0))
                            .text_size(px(13.0))
                            .text_color(theme.text_secondary)
                            .hover(|s| s.text_color(theme.text_primary))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| this.close(cx)),
                            )
                            .child(icon_box(
                                theme.icon(WaveIcon::Close),
                                IconSize::Sm,
                                theme.text_secondary,
                            )),
                    ),
            )
            .child(body)
            .when_some(self.status_error.clone(), |el, err| {
                el.child(
                    div()
                        .px_3()
                        .py_2()
                        .rounded(px(6.0))
                        .bg(crate::theme::with_alpha(theme.danger, 0.14))
                        .text_size(px(11.5))
                        .text_color(theme.danger)
                        .child(err),
                )
            })
            .child(footer)
            .into_any_element()
    }

    fn submit_create_playlist(
        &mut self,
        initial_track: Option<TrackSummary>,
        cx: &mut Context<Self>,
    ) {
        let title = self.primary_input.read(cx).value().trim().to_string();
        if title.is_empty() {
            self.status_error = Some("Please enter a playlist name.".to_string());
            cx.notify();
            return;
        }
        let pl = self.app_state.playlists.create_custom(&title);
        if let Some(track) = initial_track {
            self.app_state.playlists.add_track(pl.id, track.to_stored());
        }
        self.app_handle.refresh_playlist_views(cx);
        self.app_handle.show_toast(
            ToastSeverity::Success,
            format!("Created \"{title}\""),
            None,
            cx,
        );
        self.close(cx);
    }

    fn submit_rename_playlist(
        &mut self,
        id: i64,
        remote_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let title = self.primary_input.read(cx).value().trim().to_string();
        if title.is_empty() {
            self.status_error = Some("Playlist name cannot be empty.".to_string());
            cx.notify();
            return;
        }
        if let Some(rid) = remote_id {
            let tube = Arc::clone(&self.app_state.tube);
            let title_clone = title.clone();
            let handle = self.app_handle.clone();
            cx.spawn(async move |this, cx| {
                if tube.rename_remote_playlist(&rid, &title_clone).await {
                    let _ = cx.update(|cx| {
                        handle.show_toast(
                            ToastSeverity::Success,
                            format!("Renamed playlist to \"{title_clone}\""),
                            None,
                            cx,
                        );
                    });
                    let _ = this.update(cx, |host, cx| host.close(cx));
                } else {
                    let _ = this.update(cx, |host, cx| {
                        host.status_error = Some("Rename failed".to_string());
                        cx.notify();
                    });
                }
            })
            .detach();
            return;
        }
        self.app_state.playlists.rename(id, &title);
        self.app_handle.refresh_playlist_views(cx);
        self.app_handle.show_toast(
            ToastSeverity::Success,
            format!("Renamed playlist to \"{title}\""),
            None,
            cx,
        );
        self.close(cx);
    }

    fn submit_import_playlist(&mut self, cx: &mut Context<Self>) {
        let url = self.primary_input.read(cx).value().trim().to_string();
        if url.is_empty() {
            self.status_error =
                Some("Paste a YouTube, Spotify, or Apple Music playlist URL.".to_string());
            cx.notify();
            return;
        }
        self.import_busy = true;
        self.status_error = None;
        self.import_status = Some("Resolving playlist tracks...".to_string());
        cx.notify();

        let state = Arc::clone(&self.app_state);
        let handle = self.app_handle.clone();
        cx.spawn(async move |this, cx| {
            let source = CorePlaylistTrackSource {
                tube: Arc::clone(&state.tube),
            };
            let res =
                preview_playlist_link_with(&source, &state.http, &url, Duration::from_secs(20))
                    .await;
            match res {
                Ok(preview) => match import_preview_with(state.playlists.as_ref(), &preview) {
                    Ok(saved) => {
                        let msg = format!(
                            "Imported \"{}\" ({} tracks)",
                            saved.title,
                            saved.tracks.len()
                        );
                        let _ = cx.update(|cx| {
                            handle.show_toast(ToastSeverity::Success, msg, None, cx);
                            handle.refresh_playlist_views(cx);
                        });
                        let _ = this.update(cx, |host, cx| {
                            host.import_busy = false;
                            host.close(cx);
                        });
                    }
                    Err(err) => {
                        let _ = this.update(cx, |host, cx| {
                            host.import_busy = false;
                            host.import_status = None;
                            host.status_error = Some(err.to_string());
                            cx.notify();
                        });
                    }
                },
                Err(err) => {
                    let _ = this.update(cx, |host, cx| {
                        host.import_busy = false;
                        host.import_status = None;
                        host.status_error = Some(err.to_string());
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    /// Queue tracks converted to stored rows, deduped by `name|artist` while
    /// keeping queue order (mirrors the reference `dedupeQueueTracks`).
    fn deduped_queue_tracks(&self) -> Vec<StoredTrack> {
        let snap = self.app_state.playback.snapshot();
        let mut seen = HashSet::new();
        snap.queue
            .iter()
            .map(|t| TrackSummary::from(t).to_stored())
            .filter(|t| seen.insert(t.key()))
            .collect()
    }

    fn submit_save_queue(&mut self, cx: &mut Context<Self>) {
        let title = self.primary_input.read(cx).value().trim().to_string();
        if title.is_empty() {
            self.status_error = Some("Enter a playlist name.".to_string());
            cx.notify();
            return;
        }
        let stored = self.deduped_queue_tracks();
        if stored.is_empty() {
            self.status_error = Some("The queue is empty.".to_string());
            cx.notify();
            return;
        }
        self.app_state.playlists.save_generated(&title, &stored);
        self.app_handle.refresh_playlist_views(cx);
        self.app_handle.show_toast(
            ToastSeverity::Success,
            format!("Saved {} tracks to \"{title}\"", stored.len()),
            None,
            cx,
        );
        self.close(cx);
    }

    /// Appends the current queue to an existing playlist, skipping tracks the
    /// playlist already contains (`PlaylistRepository::apply_batch` dedupes by
    /// `name|artist`).
    fn append_queue_to_playlist(&mut self, id: i64, title: String, cx: &mut Context<Self>) {
        let tracks = self.deduped_queue_tracks();
        if tracks.is_empty() {
            self.status_error = Some("The queue is empty.".to_string());
            cx.notify();
            return;
        }
        let existing: HashSet<String> = self
            .app_state
            .playlists
            .all()
            .into_iter()
            .find(|p| p.id == id)
            .map(|p| p.tracks.into_iter().map(|t| t.key()).collect())
            .unwrap_or_default();
        let new_tracks: Vec<StoredTrack> = tracks
            .into_iter()
            .filter(|t| !existing.contains(&t.key()))
            .collect();
        if new_tracks.is_empty() {
            self.app_handle.show_toast(
                ToastSeverity::Info,
                format!("All queue tracks are already in \"{title}\""),
                None,
                cx,
            );
            self.close(cx);
            return;
        }
        let added = new_tracks.len();
        self.app_state
            .playlists
            .apply_batch(id, &new_tracks, &HashSet::new());
        self.app_handle.refresh_playlist_views(cx);
        self.app_handle.show_toast(
            ToastSeverity::Success,
            format!(
                "Added {added} track{} to \"{title}\"",
                if added == 1 { "" } else { "s" }
            ),
            None,
            cx,
        );
        self.close(cx);
    }

    fn submit_sleep_timer(&mut self, cx: &mut Context<Self>) {
        let raw = self.primary_input.read(cx).value().trim().to_string();
        match raw.parse::<u64>() {
            Ok(mins) if mins > 0 && mins <= 720 => {
                self.app_state
                    .playback
                    .set_sleep_timer(Some(Duration::from_secs(mins * 60)));
                self.app_handle.show_toast(
                    ToastSeverity::Info,
                    format!("Sleep timer set for {mins} min"),
                    None,
                    cx,
                );
                self.close(cx);
            }
            _ => {
                self.status_error = Some("Enter a duration between 1 and 720 minutes.".to_string());
                cx.notify();
            }
        }
    }

    fn submit_display_name(&mut self, cx: &mut Context<Self>) {
        let name = self.primary_input.read(cx).value().trim().to_string();
        self.app_state.prefs.set_display_name(&name);
        self.app_handle.refresh_account_chrome(cx);
        self.app_handle.show_toast(
            ToastSeverity::Success,
            if name.is_empty() {
                "Cleared display name".to_string()
            } else {
                format!("Display name set to \"{name}\"")
            },
            None,
            cx,
        );
        self.close(cx);
    }

    fn submit_color_picker(&mut self, cx: &mut Context<Self>) {
        let hex = self.primary_input.read(cx).value().trim().to_string();
        let Some(normalized) = normalize_hex_input(&hex) else {
            self.status_error = Some("Enter a valid hex color (e.g. #7c3aed).".to_string());
            cx.notify();
            return;
        };
        let clean = normalized.trim_start_matches('#').to_string();
        let mut layout = self.theme.schema.clone();
        layout.preset_name = "Custom".to_string();
        layout.theme.accent = format!("#{clean}");
        layout.theme.karaoke_active_word = format!("#{clean}");
        if let Ok(rgb) = u32::from_str_radix(&clean, 16) {
            let argb: i64 = if clean.len() == 8 {
                rgb as i64
            } else {
                (0xFF00_0000u32 | rgb) as i64
            };
            self.app_state.prefs.set_accent_color(argb);
        }
        if let Ok(payload) = serde_json::to_value(&layout) {
            self.app_state.event_bus.emit(CoreEvent::PluginEvent {
                plugin_id: "ui_theme_layout".to_string(),
                payload,
            });
        }
        self.close(cx);
    }

    fn submit_lastfm_keys(&mut self, cx: &mut Context<Self>) {
        let key = self.primary_input.read(cx).value().trim().to_string();
        let secret = self.secondary_input.read(cx).value().trim().to_string();
        let auth_repo = Arc::clone(&self.app_state.auth_repo);
        let handle = self.app_handle.clone();
        cx.spawn(
            async move |this, cx| match auth_repo.save_custom_keys(&key, &secret).await {
                Ok(()) => {
                    let _ = cx.update(|cx| {
                        handle.show_toast(
                            ToastSeverity::Success,
                            "Last.fm API keys saved",
                            None,
                            cx,
                        );
                    });
                    let _ = this.update(cx, |host, cx| host.close(cx));
                }
                Err(e) => {
                    let _ = this.update(cx, |host, cx| {
                        host.status_error = Some(e.to_string());
                        cx.notify();
                    });
                }
            },
        )
        .detach();
    }

    fn submit_addon_url(&mut self, cx: &mut Context<Self>) {
        let url = self
            .primary_input
            .read(cx)
            .value()
            .trim()
            .trim_end_matches('/')
            .to_string();
        if !url.starts_with("http://") && !url.starts_with("https://") {
            self.status_error = Some("Enter a valid http:// or https:// addon URL.".to_string());
            cx.notify();
            return;
        }
        let state = Arc::clone(&self.app_state);
        let handle = self.app_handle.clone();
        cx.spawn(
            async move |this, cx| match state.addons.manifest_for(&url).await {
                Ok(manifest) => {
                    let mut urls = state.prefs.addon_urls();
                    if !urls.iter().any(|u| u.eq_ignore_ascii_case(&url)) {
                        urls.push(url.clone());
                        state.prefs.set_addon_urls(&urls);
                    }
                    state.prefs.set_addon_enabled(&url, true);
                    state.prefs.set_addons_enabled(true);
                    let name = manifest.name;
                    let _ = cx.update(|cx| {
                        handle.show_toast(
                            ToastSeverity::Success,
                            format!("Added lossless addon \"{name}\""),
                            None,
                            cx,
                        );
                    });
                    let _ = this.update(cx, |host, cx| host.close(cx));
                }
                Err(e) => {
                    let _ = this.update(cx, |host, cx| {
                        host.status_error = Some(format!("Manifest check failed: {e}"));
                        cx.notify();
                    });
                }
            },
        )
        .detach();
    }
}

struct CorePlaylistTrackSource {
    tube: Arc<lastwave_core::extractor::innertube_api::InnerTubeMusicApi>,
}

impl PlaylistTrackSource for CorePlaylistTrackSource {
    fn fetch_playlist<'a>(
        &'a self,
        id_or_url: &'a str,
    ) -> lastwave_core::integrations::importers::playlist_import::BoxFuture<
        'a,
        Option<ResolvedPlaylist>,
    > {
        Box::pin(async move {
            let res = self.tube.fetch_playlist(id_or_url, Some(250)).await?;
            Some(ResolvedPlaylist {
                title: res.title,
                tracks: res
                    .tracks
                    .into_iter()
                    .map(|t| ResolvedTrack {
                        title: t.title,
                        artist: t.artist,
                        artwork_url: t.artwork_url,
                        video_id: t.video_id,
                        album: t.album,
                        duration_seconds: t.duration_seconds,
                    })
                    .collect(),
            })
        })
    }

    fn find_match<'a>(
        &'a self,
        title: &'a str,
        artist: &'a str,
    ) -> lastwave_core::integrations::importers::playlist_import::BoxFuture<'a, Option<ResolvedTrack>>
    {
        Box::pin(async move {
            let empty = std::collections::HashSet::new();
            let t = self
                .tube
                .find_best_match_or_null(title, artist, &empty)
                .await?;
            Some(ResolvedTrack {
                title: t.title,
                artist: t.artist,
                artwork_url: t.artwork_url,
                video_id: t.video_id,
                album: t.album,
                duration_seconds: t.duration_seconds,
            })
        })
    }

    fn fetch_song<'a>(
        &'a self,
        video_id: &'a str,
    ) -> lastwave_core::integrations::importers::playlist_import::BoxFuture<'a, Option<ResolvedTrack>>
    {
        Box::pin(async move {
            let t = self.tube.fetch_song_details(video_id).await?;
            Some(ResolvedTrack {
                title: t.title,
                artist: t.artist,
                artwork_url: t.artwork_url,
                video_id: t.video_id,
                album: t.album,
                duration_seconds: t.duration_seconds,
            })
        })
    }
}

impl Render for ModalHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.apply_pending_inputs(window, cx);

        let Some(modal) = self.active_modal.clone() else {
            return div().into_any_element();
        };

        let theme = &self.theme;
        let card: AnyElement = match modal {
            ModalKind::CreatePlaylist { initial_track } => {
                let body = div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.text_secondary)
                            .child("Playlist name"),
                    )
                    .child(TextInput::new(&self.primary_input))
                    .into_any_element();
                let footer = div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        LwButton::new("modal-cancel", theme)
                            .ghost()
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                    )
                    .child(
                        LwButton::new("modal-confirm", theme)
                            .primary()
                            .label("Create")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.submit_create_playlist(initial_track.clone(), cx);
                            })),
                    )
                    .into_any_element();
                self.render_dialog_card("Create Playlist", body, footer, cx)
            }
            ModalKind::RenamePlaylist {
                id,
                current_title: _,
                remote_id,
            } => {
                let body = div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.text_secondary)
                            .child("New playlist name"),
                    )
                    .child(TextInput::new(&self.primary_input))
                    .into_any_element();
                let footer = div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        LwButton::new("modal-cancel", theme)
                            .ghost()
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                    )
                    .child(
                        LwButton::new("modal-confirm", theme)
                            .primary()
                            .label("Rename")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.submit_rename_playlist(id, remote_id.clone(), cx);
                            })),
                    )
                    .into_any_element();
                self.render_dialog_card("Rename Playlist", body, footer, cx)
            }
            ModalKind::ImportPlaylist => {
                let body = div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.text_secondary)
                            .child("Paste a YouTube Music, Spotify, or Apple Music playlist URL"),
                    )
                    .child(TextInput::new(&self.primary_input))
                    .when_some(self.import_status.clone(), |el, st| {
                        el.child(div().text_size(px(11.5)).text_color(theme.accent).child(st))
                    })
                    .into_any_element();
                let busy = self.import_busy;
                let footer = div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        LwButton::new("modal-cancel", theme)
                            .ghost()
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                    )
                    .child(
                        LwButton::new("modal-confirm", theme)
                            .primary()
                            .label(if busy { "Importing..." } else { "Import" })
                            .on_click(cx.listener(|this, _, _, cx| {
                                if !this.import_busy {
                                    this.submit_import_playlist(cx);
                                }
                            })),
                    )
                    .into_any_element();
                self.render_dialog_card("Import Playlist", body, footer, cx)
            }
            ModalKind::SaveQueue => {
                let queue = self.deduped_queue_tracks();
                let count = queue.len();
                let editable: Vec<_> = self
                    .app_state
                    .playlists
                    .all()
                    .into_iter()
                    .filter(|p| !p.is_liked_songs() && !p.is_local())
                    .collect();

                let mut body = div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div().text_size(px(11.5)).text_color(theme.text_secondary).child(
                            if count == 0 {
                                "The queue is empty.".to_string()
                            } else {
                                format!(
                                    "Save {count} track{} into a new playlist or add them to an existing one",
                                    if count == 1 { "" } else { "s" }
                                )
                            },
                        ),
                    )
                    .child(
                        div()
                            .text_size(px(10.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text_tertiary)
                            .child("NEW PLAYLIST"),
                    )
                    .child(TextInput::new(&self.primary_input));

                if !editable.is_empty() && count > 0 {
                    body = body
                        .child(
                            div()
                                .mt_2()
                                .text_size(px(10.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme.text_tertiary)
                                .child(format!("ADD TO EXISTING ({})", editable.len())),
                        )
                        .child(
                            div()
                                .id("save-queue-existing-list")
                                .max_h(px(210.0))
                                .min_h_0().scroll_y("scroll:components/modal_host.rs:893")
                                .rounded(px(10.0))
                                .border_1()
                                .border_color(theme.border)
                                .bg(theme.bg_base)
                                .p_1()
                                .flex()
                                .flex_col()
                                .gap_0p5()
                                .children(editable.into_iter().map(|pl| {
                                    let existing: HashSet<String> =
                                        pl.tracks.iter().map(StoredTrack::key).collect();
                                    let new_count = queue
                                        .iter()
                                        .filter(|t| !existing.contains(&t.key()))
                                        .count();
                                    let track_word = if pl.tracks.len() == 1 {
                                        "track"
                                    } else {
                                        "tracks"
                                    };
                                    let summary = if new_count == 0 {
                                        format!("{} {track_word} · already added", pl.tracks.len())
                                    } else {
                                        format!(
                                            "{} {track_word} · +{new_count} new",
                                            pl.tracks.len()
                                        )
                                    };
                                    let pl_id = pl.id;
                                    let pl_title = pl.title.clone();
                                    div()
                                        .id(("save-queue-pl", pl_id as usize))
                                        .w_full()
                                        .flex()
                                        .items_center()
                                        .gap_2p5()
                                        .px_2()
                                        .py_1p5()
                                        .rounded(px(8.0))
                                        .cursor_pointer()
                                        .hover(|s| s.bg(theme.surface_hover))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                this.append_queue_to_playlist(
                                                    pl_id,
                                                    pl_title.clone(),
                                                    cx,
                                                );
                                            }),
                                        )
                                        .child(icon_box(
                                            theme.icon(WaveIcon::Playlists),
                                            IconSize::Xs,
                                            theme.text_secondary,
                                        ))
                                        .child(
                                            div()
                                                .min_w_0()
                                                .flex_1()
                                                .child(
                                                    div()
                                                        .truncate()
                                                        .text_size(px(13.0))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(theme.text_primary)
                                                        .child(pl.title.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .truncate()
                                                        .text_size(px(11.5))
                                                        .text_color(theme.text_secondary)
                                                        .child(summary),
                                                ),
                                        )
                                })),
                        );
                }

                let footer = div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        LwButton::new("modal-cancel", theme)
                            .ghost()
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                    )
                    .child(
                        LwButton::new("modal-confirm", theme)
                            .primary()
                            .label("Create")
                            .disabled(count == 0)
                            .on_click(cx.listener(|this, _, _, cx| this.submit_save_queue(cx))),
                    )
                    .into_any_element();
                self.render_dialog_card(
                    "Save Queue to Playlist",
                    body.into_any_element(),
                    footer,
                    cx,
                )
            }
            ModalKind::CustomSleepTimer => {
                let body = div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.text_secondary)
                            .child("Minutes until playback pauses (1 - 720)"),
                    )
                    .child(TextInput::new(&self.primary_input))
                    .into_any_element();
                let footer = div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(LwButton::new("sleep-off", theme).ghost().label("Turn Off").on_click(
                        cx.listener(|this, _, _, cx| {
                            this.app_state.playback.set_sleep_timer(None);
                            this.close(cx);
                        }),
                    ))
                    .child(
                        LwButton::new("modal-confirm", theme)
                            .primary()
                            .label("Set Timer")
                            .on_click(cx.listener(|this, _, _, cx| this.submit_sleep_timer(cx))),
                    )
                    .into_any_element();
                self.render_dialog_card("Custom Sleep Timer", body, footer, cx)
            }
            ModalKind::TrackProperties(track) => {
                let art = artwork_tile(
                    &self.artwork,
                    track.artwork_url.as_deref(),
                    &track.title,
                    72.0,
                    theme.radius,
                    theme,
                    cx,
                );
                let genre_label = if self.track_props_loading {
                    "Resolving...".to_string()
                } else {
                    self.track_props_genre
                        .clone()
                        .unwrap_or_else(|| "Unknown".to_string())
                };
                let rows = vec![
                    ("Title", track.title.clone()),
                    ("Artist", track.artist.clone()),
                    (
                        "Album",
                        if track.album.is_empty() {
                            "—".to_string()
                        } else {
                            track.album.clone()
                        },
                    ),
                    ("Genre", genre_label),
                    ("Duration", track.format_duration()),
                    (
                        "Codec",
                        if track.codec.is_empty() {
                            "Auto / Stream".to_string()
                        } else {
                            track.codec.clone()
                        },
                    ),
                    (
                        "Bitrate",
                        if track.bitrate_kbps > 0 {
                            format!("{} kbps", track.bitrate_kbps)
                        } else {
                            "—".to_string()
                        },
                    ),
                    (
                        "Sample Rate",
                        if track.sample_rate_hz > 0 {
                            format!(
                                "{:.1} kHz / {}-bit",
                                track.sample_rate_hz as f64 / 1000.0,
                                track.bit_depth.max(16)
                            )
                        } else {
                            "—".to_string()
                        },
                    ),
                    (
                        "Source / Path",
                        if !track.playback_url.is_empty() {
                            track.playback_url.clone()
                        } else if !track.video_id.is_empty() {
                            format!("YouTube Music ({})", track.video_id)
                        } else {
                            track.id.clone()
                        },
                    ),
                ];

                let body = div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div().flex().items_center().gap_3().child(art).child(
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
                                        .child(track.title.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(theme.text_secondary)
                                        .child(track.artist.clone()),
                                ),
                        ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .children(rows.into_iter().map(|(k, v)| {
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_3()
                                    .child(
                                        div().text_size(px(11.5)).text_color(theme.text_secondary).child(k),
                                    )
                                    .child(
                                        div()
                                            .max_w(px(260.0))
                                            .truncate()
                                            .text_size(px(11.5))
                                            .text_color(theme.text_primary)
                                            .child(v),
                                    )
                            })),
                    )
                    .into_any_element();

                let footer = div()
                    .flex()
                    .justify_end()
                    .child(
                        LwButton::new("modal-ok", theme)
                            .primary()
                            .label("Close")
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                    )
                    .into_any_element();
                self.render_dialog_card("Track Properties", body, footer, cx)
            }
            ModalKind::DisplayName { .. } => {
                let body = div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.text_secondary)
                            .child("Shown in Home greeting and Jam rooms"),
                    )
                    .child(TextInput::new(&self.primary_input))
                    .into_any_element();
                let footer = div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        LwButton::new("modal-cancel", theme)
                            .ghost()
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                    )
                    .child(
                        LwButton::new("modal-confirm", theme)
                            .primary()
                            .label("Save")
                            .on_click(cx.listener(|this, _, _, cx| this.submit_display_name(cx))),
                    )
                    .into_any_element();
                self.render_dialog_card("Display Name", body, footer, cx)
            }
            ModalKind::AvatarCrop { image_path } => {
                let zoom = self.avatar_zoom.clamp(1.0, 3.0);
                let inner = 128.0 * zoom;
                let preview = div()
                    .size(px(128.0))
                    .flex_shrink_0()
                    .overflow_hidden()
                    .rounded_full()
                    .border_1()
                    .border_color(theme.border)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(artwork_tile(
                        &self.artwork,
                        Some(image_path.as_str()),
                        "Avatar",
                        inner,
                        inner / 2.0,
                        theme,
                        cx,
                    ));
                let slider_el = WaveSlider::horizontal(&self.avatar_zoom_slider, theme.clone())
                    .show_thumb_always(true)
                    .tooltip(|v| format!("{v:.2}x"));
                let save_path = image_path.clone();
                let body = div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_3()
                    .child(preview)
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(theme.text_secondary)
                                    .child("Zoom"),
                            )
                            .child(div().flex_1().child(slider_el)),
                    )
                    .into_any_element();
                let footer = div()
                    .flex()
                    .justify_between()
                    .child(
                        LwButton::new("avatar-clear", theme)
                            .ghost()
                            .label("Remove")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.app_state.prefs.set_profile_picture_path("");
                                this.app_handle.refresh_account_chrome(cx);
                                this.close(cx);
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                LwButton::new("modal-cancel", theme)
                                    .ghost()
                                    .label("Cancel")
                                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                            )
                            .child(
                                LwButton::new("modal-confirm", theme)
                                    .primary()
                                    .label("Use Avatar")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.app_state.prefs.set_profile_picture_path(&save_path);
                                        this.app_handle.refresh_account_chrome(cx);
                                        this.app_handle.show_toast(
                                            ToastSeverity::Success,
                                            "Profile picture updated",
                                            None,
                                            cx,
                                        );
                                        this.close(cx);
                                    })),
                            ),
                    )
                    .into_any_element();
                self.render_dialog_card("Crop Profile Avatar", body, footer, cx)
            }
            ModalKind::ColorPicker { .. } => {
                // Same shape as the reference ColorPickerDialog: saturation /
                // value field, hue bar, live preview + hex input.
                let draft = self.primary_input.read(cx).value().trim().to_string();
                let normalized = normalize_hex_input(&draft);
                let (hue, sat, val) = normalized
                    .as_deref()
                    .and_then(hex_rgb)
                    .map(|(r, g, b)| rgb_to_hsv(r, g, b))
                    .unwrap_or((0.0, 0.0, 0.96));
                let preview = crate::theme::parse_hex(&hsv_to_hex(hue, sat, val), 0x7c3aed);

                const SV_COLS: usize = 12;
                const SV_ROWS: usize = 6;
                let mut sv_grid = div()
                    .w_full()
                    .rounded(px(10.0))
                    .overflow_hidden()
                    .border_1()
                    .border_color(theme.border)
                    .grid()
                    .grid_cols(SV_COLS as u16);
                for row in 0..SV_ROWS {
                    for col in 0..SV_COLS {
                        let s = col as f32 / (SV_COLS - 1) as f32;
                        let v = 1.0 - row as f32 / (SV_ROWS - 1) as f32;
                        let cell_hex = hsv_to_hex(hue, s, v);
                        let cell_color = crate::theme::parse_hex(&cell_hex, 0x000000);
                        sv_grid = sv_grid.child(
                            div()
                                .id(gpui::SharedString::from(format!("sv-{row}-{col}")))
                                .h(px(22.0))
                                .bg(cell_color)
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, window, cx| {
                                        this.primary_input.update(cx, |inp, cx| {
                                            inp.set_value(cell_hex.clone(), window, cx);
                                        });
                                        cx.notify();
                                    }),
                                ),
                        );
                    }
                }

                let hue_strip = div()
                    .w_full()
                    .h(px(12.0))
                    .flex()
                    .rounded_full()
                    .overflow_hidden()
                    .border_1()
                    .border_color(theme.border)
                    .children((0..36).map(|i| {
                        let h = i as f32 * 10.0;
                        let hue_color = crate::theme::parse_hex(&hsv_to_hex(h, 1.0, 1.0), 0xff0000);
                        div()
                            .id(gpui::SharedString::from(format!("hue-{i}")))
                            .flex_1()
                            .h_full()
                            .bg(hue_color)
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, window, cx| {
                                    // Keep the current shade, change only hue.
                                    let next = hsv_to_hex(h, sat.max(0.65), val.max(0.65));
                                    this.primary_input.update(cx, |inp, cx| {
                                        inp.set_value(next.clone(), window, cx);
                                    });
                                    cx.notify();
                                }),
                            )
                    }));

                let body = div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(sv_grid)
                    .child(hue_strip)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2p5()
                            .child(
                                div()
                                    .w(px(44.0))
                                    .h(px(36.0))
                                    .flex_shrink_0()
                                    .rounded(px(10.0))
                                    .bg(preview)
                                    .border_1()
                                    .border_color(theme.border),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(TextInput::new(&self.primary_input)),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme.text_secondary)
                            .child("Type #RGB / #RRGGBB / #AARRGGBB, or click a hue and shade."),
                    )
                    .into_any_element();
                let footer = div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        LwButton::new("modal-cancel", theme)
                            .ghost()
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                    )
                    .child(
                        LwButton::new("modal-confirm", theme)
                            .primary()
                            .label("Apply Color")
                            .on_click(cx.listener(|this, _, _, cx| this.submit_color_picker(cx))),
                    )
                    .into_any_element();
                self.render_dialog_card("Custom Accent Color", body, footer, cx)
            }
            ModalKind::MotionArt => {
                let caption = self.motion_media_label.clone().unwrap_or_default();
                let track_title = self
                    .app_state
                    .playback
                    .snapshot()
                    .current
                    .as_ref()
                    .map(|t| format!("{} · {}", t.title, t.artist))
                    .unwrap_or_default();

                let body = if let Some(url) = self.motion_media_url.clone() {
                    let slot = Rc::clone(&self.motion_video);
                    let headers = self.motion_headers.clone();
                    let start = (self.motion_start_ms > 0).then(|| {
                        std::time::Duration::from_millis(self.motion_start_ms)
                    });
                    let looping = self.motion_looping;
                    // A music video plays its own soundtrack; a canvas loop stays muted.
                    let with_audio = !looping;
                    if !self.motion_unavailable {
                        let mut video = slot.borrow_mut();
                        match video.as_mut() {
                            Some(surface) => surface.play(&url, &headers, start, looping),
                            None => {
                                match window_hwnd(window)
                                    .and_then(|hwnd| VideoSurface::new(hwnd, with_audio))
                                {
                                    Some(mut surface) => {
                                        if with_audio {
                                            let snap = self.app_state.playback.snapshot();
                                            surface.set_volume(snap.volume.clamp(0.0, 1.0) * 100.0);
                                            if snap.is_playing {
                                                self.motion_paused_main = true;
                                                let pb = Arc::clone(&self.app_state.playback);
                                                tokio::spawn(async move { pb.pause().await });
                                            }
                                        }
                                        surface.play(&url, &headers, start, looping);
                                        *video = Some(surface);
                                    }
                                    None => self.motion_unavailable = true,
                                }
                            }
                        }
                    }
                    let slot_for_canvas = Rc::clone(&slot);
                    if self.motion_unavailable {
                        let art_url = self
                            .app_state
                            .playback
                            .snapshot()
                            .current
                            .and_then(|t| (!t.artwork_url.is_empty()).then_some(t.artwork_url));
                        let art = artwork_tile(
                            &self.artwork,
                            art_url.as_deref(),
                            &track_title,
                            200.0,
                            12.0,
                            theme,
                            cx,
                        );
                        div()
                            .h(px(248.0))
                            .w_full()
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .gap_2()
                            .child(art)
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(theme.text_secondary)
                                    .child("Video is unavailable on this platform."),
                            )
                            .into_any_element()
                    } else {
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .w_full()
                                .h(px(248.0))
                                .rounded(px(12.0))
                                .overflow_hidden()
                                .border_1()
                                .border_color(theme.border)
                                .bg(theme.bg_base)
                                .child(canvas(
                                    move |bounds, window, _cx| {
                                        if let Some(surface) =
                                            slot_for_canvas.borrow_mut().as_mut()
                                        {
                                            surface.set_bounds(
                                                bounds,
                                                window.scale_factor(),
                                                12.0,
                                            );
                                        }
                                    },
                                    |_, _, _, _| {},
                                )),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(11.5))
                                .text_color(theme.text_secondary)
                                .child(if track_title.is_empty() {
                                    caption
                                } else {
                                    format!("{caption} · {track_title}")
                                }),
                        )
                        .into_any_element()
                    }
                } else if self.motion_loading {
                    div()
                        .h(px(248.0))
                        .w_full()
                        .rounded(px(12.0))
                        .bg(theme.surface_overlay)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(11.5))
                        .text_color(theme.text_secondary)
                        .child("Looking up canvas / motion art…")
                        .into_any_element()
                } else {
                    div()
                        .h(px(248.0))
                        .w_full()
                        .rounded(px(12.0))
                        .bg(theme.surface_overlay)
                        .flex()
                        .items_center()
                        .justify_center()
                        .p_6()
                        .text_center()
                        .text_size(px(11.5))
                        .text_color(theme.text_secondary)
                        .child(
                            self.motion_error
                                .clone()
                                .unwrap_or_else(|| "No motion art available.".to_string()),
                        )
                        .into_any_element()
                };

                let retry = self.motion_media_url.is_none() && !self.motion_loading;
                let footer = div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        LwButton::new("modal-cancel", theme)
                            .ghost()
                            .label("Close")
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                    )
                    .when(retry, |el| {
                        el.child(
                            LwButton::new("motion-retry", theme)
                                .primary()
                                .label("Retry")
                                .on_click(cx.listener(|this, _, _, cx| this.start_motion_lookup(cx))),
                        )
                    })
                    .into_any_element();
                self.render_dialog_card("Motion Art & Canvas", body, footer, cx)
            }
            ModalKind::YtLogin => {
                if self.yt_login.is_none() && self.yt_login_error.is_none() && !self.yt_login_busy {
                    match YtLoginWebview::open(window, &self.app_state.app_support_dir) {
                        Ok(webview) => self.yt_login = Some(webview),
                        Err(err) => {
                            self.yt_login_error = Some(format!("Could not open sign-in: {err}. You can also use cookie import."));
                        }
                    }
                }
                let status = if self.yt_login_busy {
                    "Connecting your account…".to_string()
                } else if let Some(err) = self.yt_login_error.clone() {
                    err
                } else if self.yt_login.is_some() {
                    "Complete the sign-in in the sign-in window. Press Escape or Cancel to stop."
                        .to_string()
                } else {
                    "Preparing the sign-in window…".to_string()
                };
                let body = div()
                    .text_size(px(13.0))
                    .text_color(theme.text_secondary)
                    .child(status)
                    .into_any_element();
                let footer = div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        LwButton::new("yt-login-fallback", theme)
                            .ghost()
                            .label("Use Cookie Import")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.app_handle.navigate(Route::Auth, cx);
                                this.close(cx);
                            })),
                    )
                    .child(
                        LwButton::new("yt-login-cancel", theme)
                            .primary()
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                    )
                    .into_any_element();
                self.render_dialog_card("Sign in to YouTube Music", body, footer, cx)
            }
            ModalKind::LastfmKeyGuide => {
                let body = div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.text_secondary)
                            .child("1. Create an API account at last.fm/api/account/create\n2. Paste your API Key and Shared Secret below:"),
                    )
                    .child(div().text_size(px(11.5)).text_color(theme.text_secondary).child("API Key"))
                    .child(TextInput::new(&self.primary_input))
                    .child(div().text_size(px(11.5)).text_color(theme.text_secondary).child("Shared Secret"))
                    .child(TextInput::new(&self.secondary_input))
                    .into_any_element();
                let footer = div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        LwButton::new("modal-cancel", theme)
                            .ghost()
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                    )
                    .child(
                        LwButton::new("modal-confirm", theme)
                            .primary()
                            .label("Verify & Save")
                            .on_click(cx.listener(|this, _, _, cx| this.submit_lastfm_keys(cx))),
                    )
                    .into_any_element();
                self.render_dialog_card("Last.fm API Keys", body, footer, cx)
            }
            ModalKind::AddonUrl => {
                let body = div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.text_secondary)
                            .child("Lossless Addon Base URL (must serve /manifest.json)"),
                    )
                    .child(TextInput::new(&self.primary_input))
                    .into_any_element();
                let footer = div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        LwButton::new("modal-cancel", theme)
                            .ghost()
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                    )
                    .child(
                        LwButton::new("modal-confirm", theme)
                            .primary()
                            .label("Verify & Add")
                            .on_click(cx.listener(|this, _, _, cx| this.submit_addon_url(cx))),
                    )
                    .into_any_element();
                self.render_dialog_card("Add Lossless Addon", body, footer, cx)
            }
            ModalKind::CommandPalette => {
                // CommandPalette has its own dedicated overlay on LastWaveApp,
                // keep this branch functional if invoked via ModalKind::CommandPalette.
                let body = div()
                    .text_size(px(11.5))
                    .text_color(theme.text_secondary)
                    .child("Press Ctrl/Cmd+K to toggle Command Palette.")
                    .into_any_element();
                let footer = div()
                    .flex()
                    .justify_end()
                    .child(
                        LwButton::new("modal-ok", theme)
                            .primary()
                            .label("Close")
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                    )
                    .into_any_element();
                self.render_dialog_card("Command Palette", body, footer, cx)
            }
            ModalKind::UpdateDialog => {
                let body = div()
                    .text_size(px(11.5))
                    .text_color(theme.text_secondary)
                    .child("Open Updates to check for the latest LastWave Desktop release and changelog.")
                    .into_any_element();
                let footer = div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        LwButton::new("modal-cancel", theme)
                            .ghost()
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                    )
                    .child(
                        LwButton::new("modal-go-updates", theme)
                            .primary()
                            .label("Go to Updates")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.app_handle.navigate(Route::Updates, cx);
                                this.close(cx);
                            })),
                    )
                    .into_any_element();
                self.render_dialog_card("Software Update", body, footer, cx)
            }
        };

        div()
            // dialog::backdrop { background: rgba(0, 0, 0, 0.56) }
            .id("modal-backdrop")
            .occlude()
            .absolute()
            .inset_0()
            .bg(crate::theme::with_alpha(
                gpui::rgb(0x000000).into(),
                0.56,
            ))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close(cx)),
            )
            .child(card)
            .into_any_element()
    }
}

/// Expands `#RGB` and validates `#RRGGBB` / `#AARRGGBB`, returning an
/// upper-case `#`-prefixed string.
fn normalize_hex_input(raw: &str) -> Option<String> {
    let clean = raw.trim().trim_start_matches('#');
    let expanded: String = match clean.len() {
        3 => clean.chars().flat_map(|c| [c, c]).collect(),
        6 | 8 => clean.to_string(),
        _ => return None,
    };
    if expanded.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(format!("#{}", expanded.to_ascii_uppercase()))
    } else {
        None
    }
}

fn hex_rgb(hex: &str) -> Option<(u8, u8, u8)> {
    let clean = hex.trim().trim_start_matches('#');
    let rgb = match clean.len() {
        8 => clean.get(2..)?, // AARRGGBB
        6 => clean,
        _ => return None,
    };
    let n = u32::from_str_radix(rgb, 16).ok()?;
    Some(((n >> 16) as u8, (n >> 8) as u8, n as u8))
}

fn rgb_to_hsv(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let (rf, gf, bf) = (r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let d = max - min;
    let mut h = if d == 0.0 {
        0.0
    } else if max == rf {
        60.0 * (((gf - bf) / d) % 6.0)
    } else if max == gf {
        60.0 * ((bf - rf) / d + 2.0)
    } else {
        60.0 * ((rf - gf) / d + 4.0)
    };
    if h < 0.0 {
        h += 360.0;
    }
    let s = if max == 0.0 { 0.0 } else { d / max };
    (h, s, max)
}

fn hsv_to_hex(h: f32, s: f32, v: f32) -> String {
    let h = ((h % 360.0) + 360.0) % 360.0;
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = v - c;
    let (r, g, b) = if h < 60.0 {
        (c, x, 0.0)
    } else if h < 120.0 {
        (x, c, 0.0)
    } else if h < 180.0 {
        (0.0, c, x)
    } else if h < 240.0 {
        (0.0, x, c)
    } else if h < 300.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    let to_byte = |n: f32| ((n + m).clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02X}{:02X}{:02X}", to_byte(r), to_byte(g), to_byte(b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    #[gpui::test]
    fn open_modal_blocks_hover_and_clicks_behind_it(cx: &mut gpui::TestAppContext) {
        struct Shell {
            modal_host: Entity<ModalHost>,
            behind_hovered: Rc<Cell<bool>>,
            behind_clicks: Rc<Cell<usize>>,
        }

        impl Render for Shell {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let behind_hovered = self.behind_hovered.clone();
                let behind_clicks = self.behind_clicks.clone();
                div()
                    .relative()
                    .size_full()
                    .child(
                        div()
                            .id("behind-modal-target")
                            .size_full()
                            .on_hover(move |hovered, _, _| behind_hovered.set(*hovered))
                            .on_mouse_down(MouseButton::Left, move |_, _, _| {
                                behind_clicks.set(behind_clicks.get() + 1);
                            }),
                    )
                    .child(self.modal_host.clone())
            }
        }

        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _guard = runtime.enter();
        let root = std::env::temp_dir().join(format!(
            "lw_modal_occlude_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let behind_hovered = Rc::new(Cell::new(false));
        let behind_clicks = Rc::new(Cell::new(0));
        let (shell, cx) = cx.add_window_view(|window, cx| {
            gpui_component::init(cx);
            let state = Arc::new(AppState::new(root.clone()));
            let artwork = cx.new(|_| ArtworkCache::new(reqwest::Client::new(), root.clone()));
            let modal_host = cx.new(|cx| {
                ModalHost::new(
                    AppTheme::midnight(),
                    state,
                    AppHandle::default(),
                    artwork,
                    window,
                    cx,
                )
            });
            let shell = cx.new(|_| Shell {
                modal_host,
                behind_hovered: behind_hovered.clone(),
                behind_clicks: behind_clicks.clone(),
            });
            gpui_component::Root::new(shell.into(), window, cx)
        });
        let shell = shell.read_with(cx, |root, _| {
            root.view().clone().downcast::<Shell>().unwrap()
        });
        cx.simulate_resize(gpui::size(px(900.0), px(600.0)));
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });

        let center = gpui::point(px(450.0), px(300.0));
        cx.simulate_mouse_move(center, None, Default::default());
        assert!(behind_hovered.get());
        cx.simulate_click(center, Default::default());
        assert_eq!(behind_clicks.get(), 1);

        let modal_host = shell.read_with(cx, |s, _| s.modal_host.clone());
        modal_host.update(cx, |mh, cx| {
            mh.open(ModalKind::CustomSleepTimer, cx);
        });
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });

        // Hovering over the modal card or backdrop must not hover or click behind.
        cx.simulate_mouse_move(gpui::point(px(452.0), px(300.0)), None, Default::default());
        assert!(!behind_hovered.get());
        cx.simulate_click(center, Default::default());
        assert_eq!(behind_clicks.get(), 1);
        assert!(modal_host.read_with(cx, |mh, _| mh.active_modal.is_some()));

        // Clicking the backdrop closes the modal without clicking the background.
        cx.simulate_click(gpui::point(px(20.0), px(20.0)), Default::default());
        assert_eq!(behind_clicks.get(), 1);
        assert!(modal_host.read_with(cx, |mh, _| mh.active_modal.is_none()));

        let _ = std::fs::remove_dir_all(root);
    }
}
