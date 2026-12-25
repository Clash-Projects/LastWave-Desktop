use crate::components::ScrollSurface as _;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    deferred, div, prelude::*, px, AnyElement, Context, Entity, FontWeight, MouseButton,
    SharedString, WeakEntity, Window,
};
use gpui_component::tooltip::Tooltip;
use lastwave_core::{
    models::{
        output_path_status::{BitPerfectReason, WasapiShareMode},
        player_state::PlayerSnapshot,
        stream_models::RepeatMode,
    },
    plugins::ui_schema::{DockPosition, DockWidget},
    state::AppState,
    storage::download_manager::DownloadTrackRequest,
};

use crate::{
    bridge::AppDownloadStreamResolver,
    components::{
        artwork::{artwork_tile, ArtworkCache},
        slider::{WaveSlider, WaveSliderState},
    },
    state::{
        format_ms, AppHandle, ModalKind, PlayerUiState, RightPanelKind, ToastSeverity, TrackSummary,
    },
    theme::{
        icon_box, icon_box_px, with_alpha, AppTheme, GlassElevation, IconSize, WaveIcon,
        SVG_ICON_PREFIX,
    },
    views::navigation::Route,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DockSubmenu {
    Output,
    Sleep,
}

const SPEED_OPTIONS: [f64; 6] = [0.5, 0.75, 1.0, 1.25, 1.5, 2.0];
const SLEEP_PRESETS: [u64; 3] = [15, 30, 60];

/// Persistent player dock (1:1 port of `src/ui/player_dock`), driven by `UiThemeLayout` & `AppState`.
pub struct PlayerDock {
    pub theme: AppTheme,
    #[cfg(test)]
    render_count: usize,
    pub app_state: Arc<AppState>,
    pub app_handle: AppHandle,
    pub artwork: Entity<ArtworkCache>,
    pub player: PlayerUiState,
    structural_snapshot: PlayerSnapshot,
    pub title: String,
    pub artist: String,
    pub is_playing: bool,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub volume: f32,
    seek_slider: Entity<WaveSliderState>,
    seekbar: Entity<Seekbar>,
    volume_slider: Entity<WaveSliderState>,
    seek_preview_ms: Option<u64>,
    display_position_ms: u64,
    last_tick_at: Option<Instant>,
    interpolation_active: bool,
    progress_visible: bool,
    seek_grace_until: Option<Instant>,
    quality_popover_open: bool,
    overflow_open: bool,
    overflow_submenu: Option<DockSubmenu>,
    volume_flyout_open: bool,
    /// Glyph under the pointer: icons scale 1.2x on hover like `.dock-glyph:hover`.
    hovered_glyph: Option<SharedString>,
    /// Stable focus handles per glyph so Tab reaches the transport controls.
    focus_handles: std::cell::RefCell<std::collections::HashMap<SharedString, gpui::FocusHandle>>,
}

/// Splits a leading `svg:` icon marker off a label (for example
/// `"svg:icons/solar/check.svg System default"`), so the marker can be rendered
/// through [`icon_box`] instead of reaching a text node.
fn split_glyph(raw: &str) -> (Option<String>, SharedString) {
    let Some(rest) = raw.strip_prefix(SVG_ICON_PREFIX) else {
        return (None, raw.to_string().into());
    };
    let (path, text) = match rest.find(' ') {
        Some(idx) => (&rest[..idx], rest[idx + 1..].trim_start()),
        None => (rest, ""),
    };
    (
        Some(format!("{SVG_ICON_PREFIX}{path}")),
        text.to_string().into(),
    )
}

// Position and buffering progress belong to the progress surface. Everything
// else (including duration, quality, queue and sleep countdown) can affect dock widgets.
fn structural_snapshot(snapshot: &PlayerSnapshot) -> PlayerSnapshot {
    let mut snapshot = snapshot.clone();
    snapshot.position_ms = 0;
    snapshot.buffered_ms = 0;
    snapshot
}

struct Seekbar {
    theme: AppTheme,
    slider: Entity<WaveSliderState>,
    position_ms: u64,
    duration_label: String,
    bounds: Option<gpui::Bounds<gpui::Pixels>>,
}

struct ElapsedLabel {
    seconds: u64,
    color: gpui::Rgba,
}
impl Render for ElapsedLabel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_end()
            .text_size(px(11.0))
            .text_color(self.color)
            .child(format_ms(self.seconds * 1000))
    }
}

impl Render for Seekbar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = &self.theme;
        let effective_pos = self.position_ms;
        let slider = WaveSlider::horizontal(&self.slider, theme.clone())
            .track_thickness(3.0)
            .thumb_size(9.0)
            .show_thumb_always(true)
            .active_color(theme.text_primary)
            .tooltip(|secs| format_ms((secs.max(0.0) * 1000.0).round() as u64));

        // .dock-time { width:38px; font-size:11px; color: 72% primary ink }
        let time_color = with_alpha(theme.text_primary, 0.72);
        let seconds = effective_pos / 1000;
        let elapsed = window.use_keyed_state("dock-elapsed", cx, |_, _| ElapsedLabel {
            seconds,
            color: time_color,
        });
        elapsed.update(cx, |label, cx| {
            if label.seconds != seconds || label.color != time_color {
                label.seconds = seconds;
                label.color = time_color;
                cx.notify();
            }
        });

        let bar = div()
            .absolute()
            .left(self.bounds.map_or(px(0.0), |bounds| bounds.left()))
            .top(self.bounds.map_or(px(0.0), |bounds| bounds.top()))
            .w(self.bounds.map_or(px(0.0), |bounds| bounds.size.width))
            .h(self.bounds.map_or(px(0.0), |bounds| bounds.size.height))
            .max_w(px(560.0))
            .flex()
            .items_center()
            .gap_2()
            .child(
                gpui::AnyView::from(elapsed)
                    .cached(
                        // A cached view has no intrinsic height to center by.
                        gpui::StyleRefinement::default()
                            .w(px(38.0))
                            .h_full()
                            .flex_shrink_0(),
                    ),
            )
            .child(div().flex_1().min_w_0().child(slider))
            .child(
                div()
                    .w(px(38.0))
                    .flex_shrink_0()
                    .text_left()
                    .text_size(px(11.0))
                    .text_color(time_color)
                    .child(self.duration_label.clone()),
            )
            .into_any_element();
        div()
            .absolute()
            .inset_0()
            .when(self.bounds.is_some(), |el| el.child(bar))
    }
}

impl PlayerDock {
    pub fn new(
        theme: AppTheme,
        app_state: Arc<AppState>,
        app_handle: AppHandle,
        artwork: Entity<ArtworkCache>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial = app_state.playback.snapshot();
        let initial_player = PlayerUiState::from_snapshot(&initial);
        let max_secs = (initial_player.duration_ms as f32 / 1000.0).max(1.0);
        let init_pos_secs = initial_player.position_ms as f32 / 1000.0;
        let init_vol = if initial_player.muted {
            0.0
        } else {
            initial_player.volume
        };

        let dock_weak_preview = cx.entity().downgrade();
        let dock_weak_commit = cx.entity().downgrade();
        let pb_seek = Arc::clone(&app_state.playback);

        let seek_slider = cx.new(|_| {
            WaveSliderState::new(0.0, max_secs, init_pos_secs)
                .disabled(initial_player.current_track.is_none() || initial_player.duration_ms == 0)
                .double_click_reset(false)
                .on_preview(move |secs, _window, cx| {
                    let ms = (secs.max(0.0) * 1000.0).round() as u64;
                    if let Some(ent) = dock_weak_preview.upgrade() {
                        let _ = ent.update(cx, |dock, cx| {
                            dock.seek_preview_ms = Some(ms);
                            dock.seekbar.update(cx, |bar, cx| {
                                bar.position_ms = ms;
                                cx.notify();
                            });
                        });
                    }
                })
                .on_commit(move |secs, _window, cx| {
                    let ms = (secs.max(0.0) * 1000.0).round() as u64;
                    if let Some(ent) = dock_weak_commit.upgrade() {
                        let _ = ent.update(cx, |dock, cx| {
                            dock.seek_preview_ms = None;
                            dock.position_ms = ms;
                            dock.display_position_ms = ms;
                            dock.last_tick_at = Some(Instant::now());
                            dock.seek_grace_until =
                                Some(Instant::now() + Duration::from_millis(800));
                            dock.seekbar.update(cx, |bar, cx| {
                                bar.position_ms = ms;
                                cx.notify();
                            });
                        });
                    }
                    let pb = Arc::clone(&pb_seek);
                    tokio::spawn(async move {
                        pb.seek(Duration::from_millis(ms)).await;
                    });
                })
        });

        let audio_for_vol = Arc::clone(&app_state.audio_output);
        let dock_weak_vol = cx.entity().downgrade();
        let volume_slider = cx.new(|_| {
            WaveSliderState::new(0.0, 1.0, init_vol)
                .step(0.01)
                .default_value(1.0)
                .on_preview(move |vol, _window, cx| {
                    let v = vol.clamp(0.0, 1.0);
                    if let Some(ent) = dock_weak_vol.upgrade() {
                        let _ = ent.update(cx, |dock, cx| {
                            dock.volume = v;
                            dock.player.volume = v;
                            dock.player.muted = v <= 0.0001;
                            cx.notify();
                        });
                    }
                    let audio = Arc::clone(&audio_for_vol);
                    tokio::spawn(async move {
                        audio.set_volume(f64::from(v)).await;
                    });
                })
                .on_commit({
                    let audio_commit = Arc::clone(&app_state.audio_output);
                    move |vol, _window, _cx| {
                        let v = vol.clamp(0.0, 1.0);
                        let audio = Arc::clone(&audio_commit);
                        tokio::spawn(async move {
                            audio.set_volume(f64::from(v)).await;
                        });
                    }
                })
        });

        let seekbar = cx.new(|_| Seekbar {
            theme: theme.clone(),
            slider: seek_slider.clone(),
            position_ms: initial_player.position_ms,
            duration_label: format_ms(initial_player.duration_ms),
            bounds: None,
        });

        let mut dock = Self {
            #[cfg(test)]
            render_count: 0,
            theme,
            app_state,
            app_handle,
            artwork,
            player: initial_player,
            structural_snapshot: structural_snapshot(&initial),
            title: "Nothing playing".to_string(),
            artist: "Pick something to start".to_string(),
            is_playing: false,
            position_ms: 0,
            duration_ms: 0,
            volume: init_vol,
            seek_slider,
            seekbar,
            volume_slider,
            seek_preview_ms: None,
            display_position_ms: 0,
            last_tick_at: None,
            interpolation_active: false,
            progress_visible: false,
            seek_grace_until: None,
            quality_popover_open: false,
            overflow_open: false,
            overflow_submenu: None,
            volume_flyout_open: false,
            hovered_glyph: None,
            focus_handles: std::cell::RefCell::new(std::collections::HashMap::new()),
        };
        dock.sync_fields_from_player(cx);
        if dock.player.is_playing
            && !dock.player.is_buffering
            && dock.player.current_track.is_some()
        {
            dock.ensure_interpolation_loop(cx);
        }
        dock
    }

    pub fn apply_snapshot(
        &mut self,
        snap: &PlayerSnapshot,
        include_queue: bool,
        cx: &mut Context<Self>,
    ) {
        let structural = structural_snapshot(snap);
        let dock_changed = structural != self.structural_snapshot;
        self.structural_snapshot = structural;
        self.player.apply_snapshot(snap, include_queue);
        self.sync_fields_from_player(cx);
        self.seekbar.update(cx, |bar, cx| {
            let position = self.seek_preview_ms.unwrap_or(self.display_position_ms);
            if bar.position_ms != position {
                bar.position_ms = position;
                cx.notify();
            }
        });
        if self.player.is_playing
            && !self.player.is_buffering
            && self.player.current_track.is_some()
        {
            self.ensure_interpolation_loop(cx);
        }
        if dock_changed {
            cx.notify();
        }
    }

    fn sync_fields_from_player(&mut self, cx: &mut Context<Self>) {
        if let Some(t) = &self.player.current_track {
            self.title = t.title.clone();
            self.artist = if t.artist.trim().is_empty() {
                "Unknown artist".to_string()
            } else {
                t.artist.clone()
            };
        } else {
            self.title = "Nothing playing".to_string();
            self.artist = "Pick something to start".to_string();
            self.seek_preview_ms = None;
        }

        self.is_playing = self.player.is_playing;
        self.position_ms = self.player.position_ms;
        // A restored session has no loaded stream yet, but the track knows its length.
        self.duration_ms = match (self.player.duration_ms, &self.player.current_track) {
            (0, Some(track)) => track.duration_ms,
            (loaded, _) => loaded,
        };
        let advancing = self.player.is_playing
            && !self.player.is_buffering
            && self.player.current_track.is_some();
        let drift_ms = (self.display_position_ms as i64 - self.position_ms as i64).abs();
        let seeking = self
            .seek_grace_until
            .is_some_and(|until| Instant::now() < until);
        // Snapshots land a few times a second; keep the interpolated clock unless it drifted
        // far, so the seekbar doesn't step backwards on every tick.
        if !seeking && (!advancing || drift_ms > 400) {
            self.display_position_ms = self.position_ms;
            self.last_tick_at = Some(Instant::now());
        } else if !self.interpolation_active {
            self.last_tick_at = Some(Instant::now());
        }
        self.volume = if self.player.muted {
            0.0
        } else {
            self.player.volume
        };

        let has_track = self.player.current_track.is_some();
        let dur_secs = (self.duration_ms as f32 / 1000.0).max(1.0);
        let pos_secs = (self.display_position_ms as f32 / 1000.0).clamp(0.0, dur_secs);
        let seek_disabled = !has_track || self.duration_ms == 0;
        let vol = self.volume;

        let _ = self.seek_slider.update(cx, |s, cx| {
            s.max = dur_secs;
            s.disabled = seek_disabled;
            s.set_value_external(pos_secs, cx);
        });
        let _ = self.volume_slider.update(cx, |s, cx| {
            s.set_value_external(vol, cx);
        });
    }

    pub fn set_progress_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.progress_visible == visible {
            return;
        }
        self.progress_visible = visible;
        if visible {
            self.display_position_ms = self.player.position_ms;
            self.last_tick_at = Some(Instant::now());
            if self.player.is_playing
                && !self.player.is_buffering
                && self.player.current_track.is_some()
            {
                self.ensure_interpolation_loop(cx);
            }
        }
    }

    fn ensure_interpolation_loop(&mut self, cx: &mut Context<Self>) {
        if self.interpolation_active || !self.progress_visible {
            return;
        }
        self.interpolation_active = true;
        cx.spawn(async move |this, cx| loop {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let keep_running = this
                .update(cx, |dock, cx| {
                    let active = dock.progress_visible
                        && dock.player.is_playing
                        && !dock.player.is_buffering
                        && dock.player.current_track.is_some();
                    if !active {
                        dock.interpolation_active = false;
                        return false;
                    }
                    if dock.seek_preview_ms.is_some() {
                        dock.last_tick_at = Some(Instant::now());
                        return true;
                    }
                    let now = Instant::now();
                    let elapsed_ms = dock
                        .last_tick_at
                        .map(|t| now.duration_since(t).as_millis() as u64)
                        .unwrap_or(0);
                    dock.last_tick_at = Some(now);
                    let rate = if dock.player.speed > 0.0 {
                        dock.player.speed
                    } else {
                        1.0
                    };
                    let delta = ((elapsed_ms as f64) * rate).round() as u64;
                    let next_ms = if dock.duration_ms > 0 {
                        dock.display_position_ms
                            .saturating_add(delta)
                            .min(dock.duration_ms)
                    } else {
                        dock.display_position_ms.saturating_add(delta)
                    };
                    if next_ms != dock.display_position_ms {
                        dock.display_position_ms = next_ms;
                        let _ = dock.seek_slider.update(cx, |s, cx| {
                            s.set_value_external(next_ms as f32 / 1000.0, cx);
                        });
                        dock.seekbar.update(cx, |bar, cx| {
                            bar.position_ms = next_ms;
                            cx.notify();
                        });
                    }
                    true
                })
                .unwrap_or(false);
            if !keep_running {
                break;
            }
        })
        .detach();
    }

    fn current_route(&self, cx: &gpui::App) -> Option<Route> {
        self.app_handle
            .0
            .as_ref()
            .and_then(WeakEntity::upgrade)
            .map(|app| app.read(cx).route)
    }

    fn current_right_panel(&self, cx: &gpui::App) -> RightPanelKind {
        self.app_handle
            .0
            .as_ref()
            .and_then(WeakEntity::upgrade)
            .map(|app| app.read(cx).right_panel)
            .unwrap_or(RightPanelKind::None)
    }

    fn toggle_now_playing(&self, cx: &mut gpui::App) {
        if self.current_route(cx) == Some(Route::NowPlaying) {
            self.app_handle.go_back(cx);
        } else {
            self.app_handle.navigate(Route::NowPlaying, cx);
        }
    }

    fn toggle_lyrics(&self, cx: &mut gpui::App) {
        if self.current_route(cx) == Some(Route::Karaoke) {
            self.app_handle.go_back(cx);
        } else {
            self.app_handle.navigate(Route::Karaoke, cx);
        }
    }

    fn toggle_like(&mut self, track: TrackSummary, cx: &mut Context<Self>) {
        let now_liked = self.app_state.playlists.toggle_liked(track.to_stored());
        if !track.video_id.is_empty() && self.app_state.tube.connection().connected {
            let tube = Arc::clone(&self.app_state.tube);
            let vid = track.video_id.clone();
            tokio::spawn(async move {
                if now_liked {
                    let _ = tube.like_video(&vid).await;
                } else {
                    let _ = tube.remove_video_like(&vid).await;
                }
            });
        }
        self.app_handle.show_toast(
            ToastSeverity::Success,
            if now_liked {
                format!("Added \"{}\" to Liked Songs", track.title)
            } else {
                format!("Removed \"{}\" from Liked Songs", track.title)
            },
            None,
            cx,
        );
        // Fan the new liked state out to every playlist-backed view. Deferred because
        // those updates lease other entities (and this one) after the current update ends.
        let handle = self.app_handle.clone();
        cx.defer(move |cx| handle.refresh_playlist_views(cx));
        cx.notify();
    }

    fn download_current_track(&mut self, cx: &mut Context<Self>) {
        let Some(track) = self.player.current_track.clone() else {
            return;
        };
        let resolver = AppDownloadStreamResolver::from_state(&self.app_state);
        let downloads = Arc::clone(&self.app_state.downloads);
        let req = DownloadTrackRequest {
            title: track.title.clone(),
            artist: track.artist.clone(),
            album: track.album.clone(),
            artwork_url: track.artwork_url.clone().unwrap_or_default(),
            year: String::new(),
            video_id: track.video_id.clone(),
            folder: None,
        };
        tokio::spawn(async move {
            downloads.download_track(&resolver, req).await;
        });
        self.app_handle.show_toast(
            ToastSeverity::Info,
            format!("Downloading \"{}\"", track.title),
            None,
            cx,
        );
        self.overflow_open = false;
        self.overflow_submenu = None;
        cx.notify();
    }

    fn format_speed(speed: f64) -> String {
        if (speed - speed.round()).abs() < 0.01 {
            format!("{:.0}x", speed.round())
        } else {
            let formatted = format!("{speed:.2}");
            let trimmed = formatted.trim_end_matches('0').trim_end_matches('.');
            format!("{trimmed}x")
        }
    }

    fn render_glyph_button(
        &self,
        id: impl Into<SharedString>,
        icon: impl Into<SharedString>,
        tooltip: String,
        active: bool,
        disabled: bool,
        on_click: impl Fn(&mut Self, &gpui::MouseDownEvent, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let fg = if disabled {
            // color-mix(in srgb, text-tertiary 50%, transparent)
            with_alpha(theme.text_tertiary, 0.5)
        } else if active {
            // [aria-pressed="true"] { color: var(--lw-accent-ink) }
            theme.accent
        } else {
            theme.text_secondary
        };
        let hover_fg = if active {
            theme.accent
        } else {
            theme.text_primary
        };
        let id: SharedString = id.into();
        let hovered = self.hovered_glyph.as_ref() == Some(&id);
        let hover_id = id.clone();
        let icon_color = if hovered { hover_fg } else { fg };
        // The overflow trigger and the volume flyout manage their own flyouts; every
        // other glyph dismisses open ones.
        let dismiss_flyouts =
            !matches!(id.as_str(), "dock-overflow-btn" | "dock-volume-flyout-btn");
        let ring: gpui::Hsla = with_alpha(theme.accent, 0.6).into();
        let focus = {
            let mut handles = self.focus_handles.borrow_mut();
            handles
                .entry(id.clone())
                .or_insert_with(|| cx.focus_handle())
                .clone()
        };
        let on_click: Rc<
            dyn Fn(&mut Self, &gpui::MouseDownEvent, &mut Window, &mut Context<Self>),
        > = Rc::new(on_click);
        let click_mouse = on_click.clone();
        let click_key = on_click;

        let mut btn = div()
            .id(id)
            .w(px(34.0))
            .h(px(34.0))
            .flex_shrink_0()
            .rounded(px(theme.radius))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(13.0))
            .text_color(fg)
            .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            // .dock-glyph:hover > .lw-glyph { scale: 1.2 }
            .child(icon_box_px(
                icon,
                if hovered { 18.0 } else { 15.0 },
                icon_color,
            ));

        if !disabled {
            btn = btn
                .cursor_pointer()
                .track_focus(&focus)
                .tab_index(0)
                .focus(move |s| {
                    s.shadow(vec![gpui::BoxShadow {
                        color: ring,
                        offset: gpui::Point {
                            x: px(0.0),
                            y: px(0.0),
                        },
                        blur_radius: px(0.0),
                        spread_radius: px(2.0),
                    }])
                })
                .on_key_down(
                    cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
                        if !matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            return;
                        }
                        cx.stop_propagation();
                        if dismiss_flyouts {
                            this.quality_popover_open = false;
                            this.overflow_open = false;
                            this.overflow_submenu = None;
                            this.volume_flyout_open = false;
                        }
                        let event = gpui::MouseDownEvent {
                            button: MouseButton::Left,
                            position: gpui::Point {
                                x: px(0.0),
                                y: px(0.0),
                            },
                            modifiers: Default::default(),
                            click_count: 1,
                            first_mouse: false,
                        };
                        click_key(this, &event, window, cx);
                    }),
                )
                .hover(move |s| s.text_color(hover_fg))
                .on_hover(cx.listener(move |this, is_hovered, _, cx| {
                    if *is_hovered {
                        this.hovered_glyph = Some(hover_id.clone());
                    } else if this.hovered_glyph.as_ref() == Some(&hover_id) {
                        this.hovered_glyph = None;
                    }
                    cx.notify();
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev, window, cx| {
                        cx.stop_propagation();
                        if dismiss_flyouts {
                            this.quality_popover_open = false;
                            this.overflow_open = false;
                            this.overflow_submenu = None;
                            this.volume_flyout_open = false;
                        }
                        click_mouse(this, ev, window, cx);
                    }),
                );
        }

        btn.into_any_element()
    }

    fn render_artwork_widget(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        if let Some(track) = &self.player.current_track {
            let art = artwork_tile(
                &self.artwork,
                track.artwork_url.as_deref(),
                &track.title,
                48.0,
                theme.radius_artwork,
                theme,
                cx,
            );
            div()
                .id("dock-artwork-btn")
                .flex_shrink_0()
                .cursor_pointer()
                .rounded(px(theme.radius_artwork))
                .tooltip(|window, cx| Tooltip::new("Open Now Playing").build(window, cx))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.quality_popover_open = false;
                        this.overflow_open = false;
                        this.overflow_submenu = None;
                        this.volume_flyout_open = false;
                        this.toggle_now_playing(cx);
                    }),
                )
                .child(art)
                .into_any_element()
        } else {
            // .dock-idle-art { 48px, radius 12, surface-overlay, no border }
            div()
                .size(px(48.0))
                .flex_shrink_0()
                .rounded(px(theme.radius_artwork))
                .bg(theme.surface_overlay)
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(15.0))
                .text_color(theme.text_tertiary)
                .child(icon_box(
                    theme.icon(WaveIcon::Music),
                    IconSize::Md,
                    theme.text_tertiary,
                ))
                .into_any_element()
        }
    }

    fn render_track_info_widget(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        if let Some(track) = self.player.current_track.clone() {
            let is_liked = self
                .app_state
                .playlists
                .liked_key_set()
                .contains(&track.queue_key());
            let track_for_like = track.clone();
            let track_for_menu = track.clone();
            let artist_query = track.artist.clone();
            let has_artist = !artist_query.trim().is_empty();

            div()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .id("dock-title-link")
                                .truncate()
                                .text_size(px(crate::components::typography::LABEL))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .cursor_pointer()
                                .hover(|s| s.underline())
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.quality_popover_open = false;
                                        this.overflow_open = false;
                                        this.overflow_submenu = None;
                                        this.volume_flyout_open = false;
                                        this.toggle_now_playing(cx);
                                    }),
                                )
                                .child(self.title.clone()),
                        )
                        .child(
                            div()
                                .id("dock-artist-link")
                                .truncate()
                                .text_size(px(crate::components::typography::SMALL))
                                .text_color(theme.text_secondary)
                                .when(has_artist, |el| {
                                    let q = artist_query.clone();
                                    el.cursor_pointer()
                                        .hover(|s| s.text_color(theme.text_primary).underline())
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.app_handle.open_search(q.clone(), cx);
                                            }),
                                        )
                                })
                                .child(self.artist.clone()),
                        ),
                )
                .child(self.render_glyph_button(
                    "dock-like-btn",
                    theme.icon(if is_liked {
                        WaveIcon::HeartFilled
                    } else {
                        WaveIcon::Heart
                    }),
                    if is_liked {
                        "Unlike".to_string()
                    } else {
                        "Like".to_string()
                    },
                    is_liked,
                    false,
                    move |this, _, _, cx| this.toggle_like(track_for_like.clone(), cx),
                    cx,
                ))
                .child(self.render_glyph_button(
                    "dock-track-more-btn",
                    theme.icon(WaveIcon::More),
                    "More track options".to_string(),
                    false,
                    false,
                    move |this, ev, _, cx| {
                        this.quality_popover_open = false;
                        this.overflow_open = false;
                        this.overflow_submenu = None;
                        this.volume_flyout_open = false;
                        this.app_handle
                            .open_context_menu(track_for_menu.clone(), ev.position, cx);
                    },
                    cx,
                ))
                .into_any_element()
        } else {
            div()
                .min_w_0()
                .flex_1()
                .flex()
                .flex_col()
                .child(
                    div()
                        .truncate()
                        .text_size(px(13.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .line_height(gpui::DefiniteLength::Fraction(1.3))
                        .text_color(theme.text_primary)
                        .child("Nothing playing"),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(px(12.0))
                        .text_color(theme.text_tertiary)
                        .child("Pick something to start"),
                )
                .into_any_element()
        }
    }

    fn render_transport_widget(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let has_track = self.player.current_track.is_some();
        let shuffle_on = self.player.shuffle;
        let repeat_mode = self.player.repeat_mode;
        let repeat_active = repeat_mode != RepeatMode::Off;
        let repeat_icon = theme.icon(match repeat_mode {
            RepeatMode::Off | RepeatMode::All => WaveIcon::Repeat,
            RepeatMode::One => WaveIcon::RepeatOne,
        });
        let repeat_tip = match repeat_mode {
            RepeatMode::Off => "Repeat: Off",
            RepeatMode::All => "Repeat: All",
            RepeatMode::One => "Repeat: One",
        };
        let mod_key = if cfg!(target_os = "macos") {
            "Cmd"
        } else {
            "Ctrl"
        };

        let play_icon = if self.player.is_buffering {
            theme.icon(WaveIcon::Sync)
        } else if self.player.is_playing {
            theme.icon(WaveIcon::Pause)
        } else {
            theme.icon(WaveIcon::Play)
        };
        let play_tip = if self.player.is_buffering {
            "Buffering..."
        } else if self.player.is_playing {
            "Pause (Space)"
        } else {
            "Play (Space)"
        };

        let play_bg = if has_track {
            theme.accent
        } else {
            with_alpha(theme.accent, 0.35)
        };
        let play_hover = AppTheme::lerp_rgba(theme.accent, theme.text_primary, 0.14);

        let mut play_btn = div()
            .id("dock-play-pause")
            .size(px(36.0))
            .flex_shrink_0()
            .mx(px(2.0))
            .rounded_full()
            .bg(play_bg)
            .border_1()
            .border_color(with_alpha(theme.text_primary, 0.14))
            .shadow_md()
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(13.0))
            .font_weight(FontWeight::BOLD)
            .text_color(theme.on_accent)
            .tooltip(move |window, cx| Tooltip::new(play_tip).build(window, cx))
            .child(icon_box_px(play_icon, 17.0, theme.on_accent));

        if has_track {
            play_btn = play_btn
                .cursor_pointer()
                .hover(move |s| s.bg(play_hover))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.is_playing = !this.is_playing;
                        this.player.is_playing = this.is_playing;
                        let pb = Arc::clone(&this.app_state.playback);
                        tokio::spawn(async move {
                            pb.toggle().await;
                        });
                        cx.notify();
                    }),
                );
        }

        div()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(2.0))
            .child(self.render_glyph_button(
                "dock-shuffle",
                theme.icon(WaveIcon::Shuffle),
                if shuffle_on {
                    "Shuffle: On".to_string()
                } else {
                    "Shuffle: Off".to_string()
                },
                shuffle_on,
                false,
                |this, _, _, cx| {
                    this.player.shuffle = !this.player.shuffle;
                    let pb = Arc::clone(&this.app_state.playback);
                    tokio::spawn(async move {
                        pb.toggle_shuffle().await;
                    });
                    cx.notify();
                },
                cx,
            ))
            .child(self.render_glyph_button(
                "dock-prev",
                theme.icon(WaveIcon::Prev),
                format!("Previous ({mod_key}+←)"),
                false,
                !has_track,
                |this, _, _, _cx| {
                    let pb = Arc::clone(&this.app_state.playback);
                    tokio::spawn(async move {
                        pb.previous().await;
                    });
                },
                cx,
            ))
            .child(play_btn)
            .child(self.render_glyph_button(
                "dock-next",
                theme.icon(WaveIcon::Next),
                format!("Next ({mod_key}+→)"),
                false,
                !has_track,
                |this, _, _, _cx| {
                    let pb = Arc::clone(&this.app_state.playback);
                    tokio::spawn(async move {
                        pb.next().await;
                    });
                },
                cx,
            ))
            .child(self.render_glyph_button(
                "dock-repeat",
                repeat_icon,
                repeat_tip.to_string(),
                repeat_active,
                false,
                |this, _, _, cx| {
                    this.player.repeat_mode = match this.player.repeat_mode {
                        RepeatMode::Off => RepeatMode::All,
                        RepeatMode::All => RepeatMode::One,
                        RepeatMode::One => RepeatMode::Off,
                    };
                    let pb = Arc::clone(&this.app_state.playback);
                    tokio::spawn(async move {
                        pb.cycle_repeat().await;
                    });
                    cx.notify();
                },
                cx,
            ))
            .into_any_element()
    }

    fn render_seekbar_widget(&self) -> AnyElement {
        let seekbar = self.seekbar.clone();
        // Keep the progress view beside the dock in the shell: GPUI also
        // invalidates ancestors when a nested view requests a frame.
        gpui::canvas(
            move |bounds, _, cx| {
                seekbar.update(cx, |bar, cx| {
                    if bar.bounds != Some(bounds) {
                        bar.bounds = Some(bounds);
                        cx.notify();
                    }
                });
            },
            |_, _, _, _| {},
        )
        .w_full()
        .max_w(px(560.0))
        .h(px(20.0))
        .into_any_element()
    }

    pub fn progress_overlay(&self) -> gpui::AnyView {
        // The host is cheap and deliberately uncached, allowing the elapsed
        // label's cache to survive slider-only frames.
        gpui::AnyView::from(self.seekbar.clone())
    }

    fn render_volume_widget(&self, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let vol_ratio = if self.player.muted {
            0.0
        } else {
            self.volume.clamp(0.0, 1.0)
        };
        let vol_pct = (vol_ratio * 100.0).round() as u32;
        let vol_icon = if vol_pct == 0 {
            theme.icon(WaveIcon::VolumeMute)
        } else if vol_pct < 50 {
            theme.icon(WaveIcon::VolumeLow)
        } else if vol_pct < 85 {
            theme.icon(WaveIcon::Volume)
        } else {
            theme.icon(WaveIcon::VolumeHigh)
        };

        // Compact dock (<820px): the inline slider collapses into a flyout anchored
        // to the volume button, matching PlayerDock.svelte's `.dock-volume-compact`.
        if compact {
            let is_top = theme.schema.layout.dock_position == DockPosition::Top;
            let flyout_slider = WaveSlider::horizontal(&self.volume_slider, theme.clone())
                .track_thickness(4.0)
                .thumb_size(10.0)
                .show_thumb_always(true)
                .active_color(theme.text_primary)
                .tooltip(|v| format!("{}%", (v.clamp(0.0, 1.0) * 100.0).round() as u32));

            let flyout = div()
                .id("dock-volume-flyout")
                .occlude()
                .absolute()
                .right_0()
                .when(is_top, |el| el.top(px(38.0)))
                .when(!is_top, |el| el.bottom(px(40.0)))
                .w(px(224.0))
                .p_3()
                .rounded(px((theme.radius + 2.0).max(8.0)))
                .bg(theme.glass(GlassElevation::Popover).fill)
                .border_1()
                .border_color(theme.glass(GlassElevation::Popover).border)
                .shadow_xl()
                .flex()
                .flex_col()
                .gap_2()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_primary)
                        .child(format!("Volume {vol_pct}%")),
                )
                .child(flyout_slider)
                .child(
                    div()
                        .id("dock-volume-flyout-mute")
                        .cursor_pointer()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.accent)
                        .hover(|s| s.underline())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                let audio = Arc::clone(&this.app_state.audio_output);
                                tokio::spawn(async move {
                                    audio.toggle_mute().await;
                                });
                                this.player.muted = !this.player.muted;
                                this.volume_flyout_open = false;
                                cx.notify();
                            }),
                        )
                        .child(if vol_pct == 0 { "Unmute" } else { "Mute" }),
                );

            return div()
                .relative()
                .flex_shrink_0()
                .child(self.render_glyph_button(
                    "dock-volume-flyout-btn",
                    vol_icon,
                    format!("Volume ({vol_pct}%)"),
                    self.volume_flyout_open,
                    false,
                    |this, _, _, cx| {
                        this.volume_flyout_open = !this.volume_flyout_open;
                        this.quality_popover_open = false;
                        this.overflow_open = false;
                        this.overflow_submenu = None;
                        cx.notify();
                    },
                    cx,
                ))
                .when(self.volume_flyout_open, |el| {
                    el.child(deferred(flyout).with_priority(10))
                })
                .into_any_element();
        }

        let vol_slider = WaveSlider::horizontal(&self.volume_slider, theme.clone())
            .track_thickness(3.0)
            .thumb_size(9.0)
            .show_thumb_always(vol_ratio > 0.0)
            .active_color(theme.text_primary)
            .tooltip(|v| format!("{}%", (v.clamp(0.0, 1.0) * 100.0).round() as u32));

        div()
            .flex()
            .items_center()
            .gap(px(2.0))
            .mr(px(12.0))
            .child(self.render_glyph_button(
                "dock-mute-btn",
                vol_icon,
                if vol_pct == 0 {
                    "Unmute (M)".to_string()
                } else {
                    format!("Mute ({vol_pct}%)")
                },
                self.player.muted,
                false,
                |this, _, _, cx| {
                    let audio = Arc::clone(&this.app_state.audio_output);
                    tokio::spawn(async move {
                        audio.toggle_mute().await;
                    });
                    this.player.muted = !this.player.muted;
                    cx.notify();
                },
                cx,
            ))
            .child(div().w(px(84.0)).flex_shrink_0().child(vol_slider))
            .into_any_element()
    }

    fn render_quality_control(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let track = self.player.current_track.as_ref()?;
        let badge = if !self.player.quality_badge.is_empty() {
            self.player.quality_badge.clone()
        } else if let Some(b) = track.quality_badge() {
            b
        } else {
            return None;
        };

        let theme = &self.theme;
        let hover_bg = theme.surface_hover;
        let is_top = theme.schema.layout.dock_position == DockPosition::Top;
        let out_state = self.app_state.audio_output.state();
        let active_device = out_state
            .selected()
            .map(|d| d.name.clone())
            .unwrap_or_else(|| "System default".to_string());
        let path_summary = if out_state.path.reason == BitPerfectReason::BitPerfect {
            ("Bit-Perfect", theme.success)
        } else if out_state.path.mode == WasapiShareMode::Exclusive || out_state.exclusive_requested
        {
            ("Direct", theme.accent)
        } else {
            ("Shared", theme.text_secondary)
        };

        let codec_label = if !self.player.codec.is_empty() {
            self.player.codec.clone()
        } else if !track.codec.is_empty() {
            track.codec.clone()
        } else {
            badge.clone()
        };
        let sr_khz = if self.player.sample_rate_khz > 0.0 {
            self.player.sample_rate_khz
        } else {
            track.sample_rate_hz as f64 / 1000.0
        };
        let bit_depth = if self.player.bit_depth > 0 {
            self.player.bit_depth
        } else {
            track.bit_depth
        };
        let bitrate = if self.player.bitrate_kbps > 0 {
            self.player.bitrate_kbps
        } else {
            track.bitrate_kbps
        };

        let mut popover = div()
            .id("dock-quality-popover")
            .occlude()
            .absolute()
            .right_0()
            .when(is_top, |el| el.top(px(38.0)))
            .when(!is_top, |el| el.bottom(px(40.0)))
            .w(px(268.0))
            .p_2()
            .rounded(px((theme.radius + 2.0).max(8.0)))
            .bg(theme.glass(GlassElevation::Popover).fill)
            .border_1()
            .border_color(theme.glass(GlassElevation::Popover).border)
            .shadow_xl()
            .flex()
            .flex_col()
            .gap_1()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .px_2()
                    .py_1()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child(format!("{badge} · {codec_label}")),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(path_summary.1)
                            .child(path_summary.0),
                    ),
            )
            .child(div().h(px(1.0)).bg(theme.border));

        if sr_khz > 0.0 {
            popover =
                popover.child(self.render_info_row("Sample rate", format!("{sr_khz:.1} kHz")));
        }
        if bit_depth > 0 {
            popover = popover.child(self.render_info_row("Bit depth", format!("{bit_depth}-bit")));
        }
        if bitrate > 0 {
            popover = popover.child(self.render_info_row("Bitrate", format!("{bitrate} kbps")));
        }
        popover = popover
            .child(self.render_info_row("Output", active_device))
            .child(self.render_info_row("Signal path", out_state.path.reason.label().to_string()))
            .child(div().h(px(1.0)).my_0p5().bg(theme.border))
            .child(self.render_popover_action(
                "quality-open-output",
                "Signal & Output Path",
                Some(path_summary.0.to_string()),
                |this, _, cx| {
                    this.quality_popover_open = false;
                    this.app_handle
                        .toggle_right_panel(RightPanelKind::OutputPath, cx);
                    cx.notify();
                },
                cx,
            ))
            .child(self.render_popover_action(
                "quality-open-settings",
                "Audio & Quality Settings",
                None,
                |this, _, cx| {
                    this.quality_popover_open = false;
                    this.app_handle.navigate(Route::Settings, cx);
                    cx.notify();
                },
                cx,
            ));

        let tip = if bitrate > 0 {
            format!("{codec_label} · {bitrate} kbps — Audio path details")
        } else {
            format!("{codec_label} — Audio path details")
        };

        Some(
            // .dock-quality-wrap { width:64px; flex:none; display:flex; justify-content:end }
            div()
                .relative()
                .flex_shrink_0()
                .w(px(64.0))
                .flex()
                .justify_end()
                .child(
                    // .dock-quality-badge { padding:4px 7px; margin-right:4px;
                    //   border:1px 12% ink; radius:666px; 9px/700; letter-spacing:.8px }
                    div()
                        .id("dock-quality-badge")
                        .px(px(7.0))
                        .py(px(4.0))
                        .mr(px(4.0))
                        .rounded_full()
                        .border_1()
                        .border_color(with_alpha(theme.text_primary, 0.12))
                        .cursor_pointer()
                        .line_height(gpui::DefiniteLength::Fraction(1.0))
                        .text_size(px(9.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme.text_secondary)
                        .hover(move |s| s.bg(hover_bg).text_color(theme.text_primary))
                        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.quality_popover_open = !this.quality_popover_open;
                                this.overflow_open = false;
                                this.overflow_submenu = None;
                                this.volume_flyout_open = false;
                                if this.quality_popover_open {
                                    let audio = Arc::clone(&this.app_state.audio_output);
                                    cx.spawn(async move |this, cx| {
                                        audio.refresh_devices().await;
                                        let _ = this.update(cx, |_, cx| cx.notify());
                                    })
                                    .detach();
                                }
                                cx.notify();
                            }),
                        )
                        .child(badge),
                )
                .when(self.quality_popover_open, |el| {
                    el.child(deferred(popover).with_priority(10))
                })
                .into_any_element(),
        )
    }

    fn render_info_row(&self, label: &str, value: String) -> AnyElement {
        let theme = &self.theme;
        div()
            .px_2()
            .py_0p5()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(theme.text_secondary)
                    .child(label.to_string()),
            )
            .child(
                div()
                    .max_w(px(155.0))
                    .truncate()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text_primary)
                    .child(value),
            )
            .into_any_element()
    }

    fn render_popover_action(
        &self,
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        hint: Option<String>,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let hover_bg = theme.surface_hover;
        let label: SharedString = label.into();
        let (label_icon, label_text) = split_glyph(&label);
        div()
            .id(id.into())
            .w_full()
            .px_2()
            .py_1p5()
            .rounded(px((theme.radius - 2.0).max(4.0)))
            .cursor_pointer()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .text_size(px(11.5))
            .text_color(theme.text_primary)
            .hover(move |s| s.bg(hover_bg))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    on_click(this, window, cx);
                }),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .when_some(label_icon, |el, icon| {
                        el.flex().items_center().gap_1().child(icon_box(
                            icon,
                            IconSize::Xs,
                            theme.text_primary,
                        ))
                    })
                    .child(label_text),
            )
            .when_some(hint, |el, h| {
                let (hint_icon, hint_text) = split_glyph(&h);
                el.child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme.text_secondary)
                        .when_some(hint_icon, |el, icon| {
                            el.child(icon_box(icon, IconSize::Xs, theme.text_secondary))
                        })
                        .child(hint_text),
                )
            })
            .into_any_element()
    }

    fn render_overflow_control(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let is_top = theme.schema.layout.dock_position == DockPosition::Top;
        let out_state = self.app_state.audio_output.state();
        let selected_device_id = out_state.selected_id.clone();
        let selected_device_name = out_state
            .selected()
            .map(|d| d.name.clone())
            .unwrap_or_else(|| "System default".to_string());
        let speed_label = Self::format_speed(self.player.speed);
        let sleep_label = match (self.player.sleep_minutes, self.player.sleep_remaining_ms) {
            (_, Some(rem_ms)) if rem_ms > 0 => {
                let mins = (rem_ms / 60_000).max(1);
                format!("Sleep · {mins}m")
            }
            (Some(m), _) => format!("Sleep · {m}m"),
            _ => "Sleep timer".to_string(),
        };
        let has_track = self.player.current_track.is_some();
        let hover_bg = theme.surface_hover;

        let mut menu = div()
            .id("dock-overflow-popover")
            .occlude()
            .absolute()
            .right_0()
            .when(is_top, |el| el.top(px(38.0)))
            .when(!is_top, |el| el.bottom(px(40.0)))
            .w(px(276.0))
            .p_1p5()
            .rounded(px((theme.radius + 2.0).max(8.0)))
            .bg(theme.glass(GlassElevation::Popover).fill)
            .border_1()
            .border_color(theme.glass(GlassElevation::Popover).border)
            .shadow_xl()
            .flex()
            .flex_col()
            .gap_1()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

        // Output device section toggle
        menu = menu.child(self.render_popover_action(
            "overflow-output-toggle",
            format!("Output · {selected_device_name}"),
            Some(if self.overflow_submenu == Some(DockSubmenu::Output) {
                theme.icon(WaveIcon::ChevronUp)
            } else {
                theme.icon(WaveIcon::ChevronDown)
            }),
            |this, _, cx| {
                if this.overflow_submenu == Some(DockSubmenu::Output) {
                    this.overflow_submenu = None;
                } else {
                    this.overflow_submenu = Some(DockSubmenu::Output);
                    let audio = Arc::clone(&this.app_state.audio_output);
                    cx.spawn(async move |this, cx| {
                        audio.refresh_devices().await;
                        let _ = this.update(cx, |_, cx| cx.notify());
                    })
                    .detach();
                }
                cx.notify();
            },
            cx,
        ));

        if self.overflow_submenu == Some(DockSubmenu::Output) {
            let mut list = div()
                .max_h(px(180.0))
                .id("overflow-device-list")
                .min_h_0()
                .scroll_y("scroll:dock/player_dock.rs:1376")
                .p_1()
                .rounded(px(6.0))
                .bg(theme.bg_base)
                .border_1()
                .border_color(theme.border)
                .flex()
                .flex_col()
                .gap_0p5();

            let is_default_sel = selected_device_id.is_empty();
            list = list.child(self.render_popover_action(
                "overflow-dev-default",
                if is_default_sel {
                    format!("{} System default", theme.icon(WaveIcon::Check))
                } else {
                    "   System default".to_string()
                },
                None,
                |this, _, cx| {
                    let audio = Arc::clone(&this.app_state.audio_output);
                    tokio::spawn(async move {
                        audio.select_device("").await;
                    });
                    this.overflow_open = false;
                    this.overflow_submenu = None;
                    cx.notify();
                },
                cx,
            ));

            for (idx, dev) in out_state.devices.iter().take(10).enumerate() {
                let is_sel = selected_device_id == dev.id;
                let dev_id = dev.id.clone();
                let label = if is_sel {
                    format!("{} {}", theme.icon(WaveIcon::Check), dev.name)
                } else {
                    format!("   {}", dev.name)
                };
                list = list.child(self.render_popover_action(
                    SharedString::from(format!("overflow-dev-{idx}")),
                    label,
                    None,
                    move |this, _, cx| {
                        let audio = Arc::clone(&this.app_state.audio_output);
                        let id = dev_id.clone();
                        tokio::spawn(async move {
                            audio.select_device(&id).await;
                        });
                        this.overflow_open = false;
                        this.overflow_submenu = None;
                        cx.notify();
                    },
                    cx,
                ));
            }

            list = list.child(div().h(px(1.0)).my_0p5().bg(theme.border));
            list = list.child(self.render_popover_action(
                "overflow-output-path",
                "Signal path",
                Some(out_state.path.reason.label().to_string()),
                |this, _, cx| {
                    this.overflow_open = false;
                    this.overflow_submenu = None;
                    this.app_handle
                        .toggle_right_panel(RightPanelKind::OutputPath, cx);
                    cx.notify();
                },
                cx,
            ));
            list = list.child(self.render_popover_action(
                "overflow-output-settings",
                "Output settings",
                None,
                |this, _, cx| {
                    this.overflow_open = false;
                    this.overflow_submenu = None;
                    this.app_handle.navigate(Route::Settings, cx);
                    cx.notify();
                },
                cx,
            ));
            menu = menu.child(list);
        }

        menu = menu.child(div().h(px(1.0)).bg(theme.border));

        // Playback speed pills + cycle
        menu = menu
            .child(self.render_popover_action(
                "overflow-speed-cycle",
                "Playback Speed",
                Some(speed_label),
                |this, _, cx| {
                    let pb = Arc::clone(&this.app_state.playback);
                    tokio::spawn(async move {
                        pb.cycle_speed().await;
                    });
                    cx.notify();
                },
                cx,
            ))
            .child(div().px_1().pb_1().flex().flex_wrap().gap_1().children(
                SPEED_OPTIONS.into_iter().enumerate().map(|(i, s)| {
                    let active = (self.player.speed - s).abs() < 0.02;
                    let label = Self::format_speed(s);
                    div()
                        .id(("overflow-speed-pill", i))
                        .px_2()
                        .py_0p5()
                        .rounded(px(5.0))
                        .cursor_pointer()
                        .bg(if active {
                            theme.accent_soft
                        } else {
                            theme.surface_overlay
                        })
                        .border_1()
                        .border_color(if active { theme.accent } else { theme.border })
                        .text_size(px(11.0))
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if active {
                            theme.accent
                        } else {
                            theme.text_secondary
                        })
                        .hover(move |st| st.bg(hover_bg))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.player.speed = s;
                                let pb = Arc::clone(&this.app_state.playback);
                                tokio::spawn(async move {
                                    pb.set_speed(s).await;
                                });
                                cx.notify();
                            }),
                        )
                        .child(label)
                }),
            ))
            .child(div().h(px(1.0)).bg(theme.border));

        // Sleep timer submenu
        menu = menu.child(self.render_popover_action(
            "overflow-sleep-toggle",
            sleep_label,
            Some(if self.overflow_submenu == Some(DockSubmenu::Sleep) {
                theme.icon(WaveIcon::ChevronUp)
            } else {
                theme.icon(WaveIcon::ChevronDown)
            }),
            |this, _, cx| {
                this.overflow_submenu = if this.overflow_submenu == Some(DockSubmenu::Sleep) {
                    None
                } else {
                    Some(DockSubmenu::Sleep)
                };
                cx.notify();
            },
            cx,
        ));

        if self.overflow_submenu == Some(DockSubmenu::Sleep) {
            let cur_sleep = self.player.sleep_minutes;
            let mut sleep_list = div()
                .p_1()
                .rounded(px(6.0))
                .bg(theme.bg_base)
                .border_1()
                .border_color(theme.border)
                .flex()
                .flex_col()
                .gap_0p5();

            sleep_list = sleep_list.child(self.render_popover_action(
                "overflow-sleep-off",
                if cur_sleep.is_none() {
                    format!("{} Off", theme.icon(WaveIcon::Check))
                } else {
                    "   Off".to_string()
                },
                None,
                |this, _, cx| {
                    this.app_state.playback.set_sleep_timer(None);
                    this.overflow_open = false;
                    this.overflow_submenu = None;
                    cx.notify();
                },
                cx,
            ));

            for mins in SLEEP_PRESETS {
                let active = cur_sleep == Some(mins as i32);
                let label = if active {
                    format!("{} {mins} minutes", theme.icon(WaveIcon::Check))
                } else {
                    format!("   {mins} minutes")
                };
                sleep_list = sleep_list.child(self.render_popover_action(
                    SharedString::from(format!("overflow-sleep-{mins}")),
                    label,
                    None,
                    move |this, _, cx| {
                        this.app_state
                            .playback
                            .set_sleep_timer(Some(Duration::from_secs(mins * 60)));
                        this.app_handle.show_toast(
                            ToastSeverity::Info,
                            format!("Sleep timer set for {mins} min"),
                            None,
                            cx,
                        );
                        this.overflow_open = false;
                        this.overflow_submenu = None;
                        cx.notify();
                    },
                    cx,
                ));
            }

            sleep_list = sleep_list.child(self.render_popover_action(
                "overflow-sleep-custom",
                "   Custom…",
                None,
                |this, _, cx| {
                    this.overflow_open = false;
                    this.overflow_submenu = None;
                    this.app_handle.open_modal(ModalKind::CustomSleepTimer, cx);
                    cx.notify();
                },
                cx,
            ));
            menu = menu.child(sleep_list);
        }

        menu = menu.child(div().h(px(1.0)).bg(theme.border));

        if has_track {
            menu = menu.child(self.render_popover_action(
                "overflow-download",
                "Download current track",
                None,
                |this, _, cx| {
                    this.download_current_track(cx);
                },
                cx,
            ));
        } else {
            menu = menu.child(
                div()
                    .px_2()
                    .py_1()
                    .text_size(px(11.5))
                    .text_color(theme.text_tertiary)
                    .child("Download current track (none)"),
            );
        }

        div()
            .relative()
            .flex_shrink_0()
            .child(self.render_glyph_button(
                "dock-overflow-btn",
                theme.icon(WaveIcon::More),
                "Output, Speed, Sleep & Download".to_string(),
                self.overflow_open,
                false,
                |this, _, _, cx| {
                    this.overflow_open = !this.overflow_open;
                    this.quality_popover_open = false;
                    this.volume_flyout_open = false;
                    if !this.overflow_open {
                        this.overflow_submenu = None;
                    }
                    cx.notify();
                },
                cx,
            ))
            .when(self.overflow_open, |el| {
                el.child(deferred(menu).with_priority(10))
            })
            .into_any_element()
    }

    fn render_widget(
        &self,
        widget: DockWidget,
        compact_volume: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match widget {
            DockWidget::Artwork => self.render_artwork_widget(cx),
            DockWidget::TrackInfo => self.render_track_info_widget(cx),
            DockWidget::Transport => self.render_transport_widget(cx),
            DockWidget::Seekbar => self.render_seekbar_widget(),
            DockWidget::Volume => self.render_volume_widget(compact_volume, cx),
            DockWidget::LyricsBtn => {
                let active = self.current_route(cx) == Some(Route::Karaoke);
                self.render_glyph_button(
                    "dock-lyrics-btn",
                    self.theme.icon(WaveIcon::Lyrics),
                    "Lyrics (L)".to_string(),
                    active,
                    false,
                    |this, _, _, cx| this.toggle_lyrics(cx),
                    cx,
                )
            }
            DockWidget::QueueBtn => {
                let active = self.current_right_panel(cx) == RightPanelKind::Queue;
                self.render_glyph_button(
                    "dock-queue-btn",
                    self.theme.icon(WaveIcon::Queue),
                    "Queue (Q)".to_string(),
                    active,
                    false,
                    |this, _, _, cx| {
                        this.app_handle
                            .toggle_right_panel(RightPanelKind::Queue, cx);
                    },
                    cx,
                )
            }
            DockWidget::EqBtn => {
                let active = self.current_right_panel(cx) == RightPanelKind::Equalizer;
                self.render_glyph_button(
                    "dock-eq-btn",
                    "EQ",
                    "Equalizer".to_string(),
                    active,
                    false,
                    |this, _, _, cx| {
                        this.app_handle
                            .toggle_right_panel(RightPanelKind::Equalizer, cx);
                    },
                    cx,
                )
            }
        }
    }
}

impl Render for PlayerDock {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        {
            self.render_count += 1;
        }
        let duration_ms = if self.duration_ms > 0 {
            self.duration_ms
        } else {
            self.player
                .current_track
                .as_ref()
                .map_or(0, |t| t.duration_ms)
        };
        self.seekbar.update(cx, |bar, cx| {
            // A theme may remove the seekbar. A placeholder that is present
            // restores its current bounds during prepaint before the overlay.
            bar.bounds = None;
            bar.theme = self.theme.clone();
            bar.position_ms = self.seek_preview_ms.unwrap_or(self.display_position_ms);
            bar.duration_label = if duration_ms > 0 {
                format_ms(duration_ms)
            } else {
                "--:--".into()
            };
            cx.notify();
        });

        let layout = self.theme.schema.layout.clone();
        // Match PlayerDock.svelte's 960px breakpoint: the identity column narrows and the
        // quality flyout is dropped before the transport starts to squeeze.
        let viewport_w = f32::from(window.viewport_size().width);
        let compact = viewport_w < 960.0;
        // Below 820px the inline volume slider collapses into a flyout.
        let compact_volume = viewport_w < 820.0;

        let left_widgets: Vec<AnyElement> = layout
            .dock_left
            .iter()
            .copied()
            .map(|w| self.render_widget(w, compact_volume, cx))
            .collect();

        // Transport + Seekbar: stack vertically when both are in center, matching PlayerDock.svelte
        let center_has_both = layout.dock_center.contains(&DockWidget::Transport)
            && layout.dock_center.contains(&DockWidget::Seekbar);
        let center_el: AnyElement = if center_has_both {
            let extras: Vec<AnyElement> = layout
                .dock_center
                .iter()
                .copied()
                .filter(|w| !matches!(w, DockWidget::Transport | DockWidget::Seekbar))
                .map(|w| self.render_widget(w, compact_volume, cx))
                .collect();
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(1.0))
                .child(self.render_transport_widget(cx))
                .child(self.render_seekbar_widget())
                .children(extras)
                .into_any_element()
        } else {
            let center_widgets: Vec<AnyElement> = layout
                .dock_center
                .iter()
                .copied()
                .map(|w| self.render_widget(w, compact_volume, cx))
                .collect();
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .justify_center()
                .gap_3()
                .children(center_widgets)
                .into_any_element()
        };

        let mut right_widgets: Vec<AnyElement> = Vec::new();
        if !compact {
            if let Some(q_badge) = self.render_quality_control(cx) {
                right_widgets.push(q_badge);
            }
        }
        for w in &layout.dock_right {
            right_widgets.push(self.render_widget(*w, compact_volume, cx));
        }

        let is_now_playing = self.current_route(cx) == Some(Route::NowPlaying);
        right_widgets.push(self.render_glyph_button(
            "dock-expand-btn",
            self.theme.icon(WaveIcon::Expand),
            if is_now_playing {
                "Fullscreen (F11)".to_string()
            } else {
                "Now Playing".to_string()
            },
            is_now_playing,
            false,
            |this, _, window, cx| {
                if this.current_route(cx) == Some(Route::NowPlaying) {
                    window.toggle_fullscreen();
                } else {
                    this.app_handle.navigate(Route::NowPlaying, cx);
                }
            },
            cx,
        ));
        right_widgets.push(self.render_glyph_button(
            "dock-mini-btn",
            self.theme.icon(WaveIcon::MiniPlayer),
            "Mini player".to_string(),
            false,
            false,
            |this, _, window, cx| {
                this.quality_popover_open = false;
                this.overflow_open = false;
                this.app_handle.toggle_mini_player(window, cx);
            },
            cx,
        ));
        right_widgets.push(self.render_overflow_control(cx));

        // .player-dock: 68px tall, 12px inline padding, 10px gaps,
        // dock-translucent fill with a 1px divider on the window edge.
        let divider = self.theme.divider;
        let mut dock = div()
            .id("player-dock-bar")
            .relative()
            .h(px(layout.dock_height))
            .flex_shrink_0()
            .w_full()
            .px(px(12.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .bg(self.theme.dock_translucent)
            .border_color(divider)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.quality_popover_open || this.overflow_open || this.volume_flyout_open {
                        this.quality_popover_open = false;
                        this.overflow_open = false;
                        this.overflow_submenu = None;
                        this.volume_flyout_open = false;
                        cx.notify();
                    }
                }),
            );

        dock = match layout.dock_position {
            DockPosition::Bottom => {
                if self.theme.glass_backdrop {
                    // Glass dock: a soft top highlight instead of the drawn divider.
                    dock.border_t_1().border_color(with_alpha(
                        self.theme.text_primary,
                        if self.theme.is_light() { 0.06 } else { 0.07 },
                    ))
                } else {
                    dock.border_t_1()
                }
            }
            DockPosition::Top => dock.border_b_1(),
            DockPosition::Floating => dock
                .rounded(px(self.theme.radius.max(8.0)))
                .border_1()
                .shadow_lg(),
        };

        if self.theme.glass_backdrop {
            // .glass-sheen backdrop: linear-gradient(180deg, white 8%, transparent 70%)
            dock = dock.child(div().absolute().inset_0().bg(gpui::linear_gradient(
                180.0,
                gpui::linear_color_stop(
                    with_alpha(
                        gpui::rgb(0xffffff).into(),
                        if self.theme.is_light() { 0.30 } else { 0.08 },
                    ),
                    0.0,
                ),
                gpui::linear_color_stop(with_alpha(gpui::rgb(0xffffff).into(), 0.0), 0.70),
            )));
        }

        dock.child(
            div()
                .w(px(if compact { 200.0 } else { 290.0 }))
                .min_w_0()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(10.0))
                .children(left_widgets),
        )
        .child(center_el)
        .child(
            div()
                .min_w(px(if compact_volume { 150.0 } else { 260.0 }))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_end()
                .gap(px(1.0))
                .children(right_widgets),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[gpui::test]
    fn progress_frames_keep_the_cached_dock_and_seek_geometry(cx: &mut gpui::TestAppContext) {
        struct Shell {
            dock: Entity<PlayerDock>,
        }
        impl Render for Shell {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                div()
                    .relative()
                    .size_full()
                    .child(
                        gpui::AnyView::from(self.dock.clone())
                            .cached(gpui::StyleRefinement::default().w_full().h(px(68.0))),
                    )
                    .child(self.dock.read(cx).progress_overlay())
            }
        }
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _guard = runtime.enter();
        let root = std::env::temp_dir().join(format!(
            "lw_dock_progress_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let (shell, cx) = cx.add_window_view(|window, cx| {
            gpui_component::init(cx);
            let state = Arc::new(AppState::new(root.clone()));
            let artwork = cx.new(|_| ArtworkCache::new(reqwest::Client::new(), root.clone()));
            Shell {
                dock: cx.new(|cx| {
                    PlayerDock::new(
                        AppTheme::midnight(),
                        state,
                        AppHandle::default(),
                        artwork,
                        window,
                        cx,
                    )
                }),
            }
        });
        let dock = shell.read_with(cx, |shell, _| shell.dock.clone());
        for _ in 0..2 {
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
        }
        let (renders, seekbar) =
            dock.read_with(cx, |dock, _| (dock.render_count, dock.seekbar.clone()));
        let bounds = seekbar.read_with(cx, |bar, _| bar.bounds.unwrap());
        assert!(bounds.size.width > px(0.0));
        seekbar.update(cx, |bar, cx| {
            bar.position_ms = 100;
            cx.notify();
        });
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        assert_eq!(dock.read_with(cx, |dock, _| dock.render_count), renders);
        assert_eq!(seekbar.read_with(cx, |bar, _| bar.bounds), Some(bounds));
        seekbar.update(cx, |bar, cx| {
            bar.position_ms = 1100;
            cx.notify();
        });
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        assert_eq!(dock.read_with(cx, |dock, _| dock.render_count), renders);
        // The sibling overlay must receive real pointer input at the dock's
        // measured seekbar location, rather than blocking it behind the dock.
        let slider = seekbar.read_with(cx, |bar, _| bar.slider.clone());
        slider.update(cx, |slider, cx| {
            slider.disabled = false;
            slider.max = 120.0;
            cx.notify();
        });
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.simulate_event(gpui::MouseDownEvent {
            position: bounds.center(),
            button: MouseButton::Left,
            ..Default::default()
        });
        assert!(slider.read_with(cx, |slider, _| slider.value > 0.0));
        assert!(dock.read_with(cx, |dock, _| dock.seek_preview_ms.is_some()));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn position_snapshots_do_not_invalidate_static_dock_widgets() {
        let initial = PlayerSnapshot::default();
        let mut tick = initial.clone();
        tick.position_ms = 1234;
        tick.buffered_ms = 6000;
        assert_eq!(structural_snapshot(&initial), structural_snapshot(&tick));
        tick.duration_ms = 120_000;
        assert_ne!(structural_snapshot(&initial), structural_snapshot(&tick));
        tick = initial.clone();
        tick.volume = 0.5;
        assert_ne!(structural_snapshot(&initial), structural_snapshot(&tick));
    }
}
