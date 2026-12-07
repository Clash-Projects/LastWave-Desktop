use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    canvas, deferred, div, fill, img, linear_color_stop, linear_gradient, prelude::*, px,
    relative, size, AnyElement, Bounds, Context, Entity, FontWeight, MouseButton, ObjectFit,
    Pixels, Point, Rgba, WeakEntity, Window,
};
use gpui_component::tooltip::Tooltip;
use lastwave_core::{
    audio::spectrum_stream::SPECTRUM_BANDS,
    plugins::ui_schema::NavPosition,
    storage::prefs::{LYRICS_ANIMATION_OPTIONS, LYRICS_TEXT_SCALES, LYRICS_TRANSLATION_OPTIONS},
    models::lyrics_models::LyricsResult,
    state::AppState,
};

use crate::{
    components::{
        ambient::ambient_backdrop,
        artwork::{artwork_tile, ArtworkCache},
        slider::WaveSliderState,
        video_surface::{resolve_motion, window_hwnd, VideoSurface},
    },
    state::{AppHandle, PlayerUiState, RightPanelKind, TrackSummary},
    theme::{icon_box, lerp_rgba, with_alpha, AppTheme, IconSize, WaveIcon},
    views::{karaoke::KaraokeView, navigation::Route},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NowPlayingStyle {
    FullBleed,
    Minimal,
    Standard,
}

impl NowPlayingStyle {
    fn from_pref(raw: &str) -> Self {
        match raw {
            "minimal" => Self::Minimal,
            "standard" => Self::Standard,
            _ => Self::FullBleed,
        }
    }

    fn pref_key(self) -> &'static str {
        match self {
            Self::FullBleed => "fullBleed",
            Self::Minimal => "minimal",
            Self::Standard => "standard",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::FullBleed => "Full Bleed",
            Self::Minimal => "Minimal",
            Self::Standard => "Standard",
        }
    }
}

/// Full-screen Now Playing view (1:1 port of `src/ui/now_playing`).
pub struct NowPlayingView {
    pub theme: AppTheme,
    pub app_state: Arc<AppState>,
    pub app_handle: AppHandle,
    pub artwork: Entity<ArtworkCache>,
    pub player: PlayerUiState,
    pub lyrics_track_id: Option<String>,
    pub lyrics: Option<LyricsResult>,

    karaoke: Entity<KaraokeView>,
    seek_slider: Entity<WaveSliderState>,
    seek_preview_ms: Option<u64>,
    display_position_ms: u64,
    last_synced_pos_ms: u64,
    last_synced_dur_ms: u64,
    last_synced_track_id: Option<String>,
    last_synced_lyrics_key: Option<(String, usize, bool)>,
    last_tick_at: Option<Instant>,
    interpolation_active: bool,
    seek_grace_until: Option<Instant>,

    style: NowPlayingStyle,
    lyrics_visible: bool,
    focus_mode: bool,
    ambient_enabled: bool,
    ambient_from: Rgba,
    ambient_to: Rgba,
    ambient_t: f32,
    visualizer_enabled: bool,
    overflow_open: bool,

    spectrum_bins: Vec<f32>,
    spectrum_rms: f32,
    spectrum_sub_id: Option<u64>,

    /// Muted canvas loop over the Full Bleed art stage. Shared with the
    /// prepaint closure that keeps the native child window on the art slot.
    motion_video: Rc<RefCell<Option<VideoSurface>>>,
    /// Track the canvas lookup ran for, and what it found.
    motion_track_id: Option<String>,
    motion_source: Option<(String, HashMap<String, String>)>,
    motion_seq: u64,
}

impl Drop for NowPlayingView {
    fn drop(&mut self) {
        if let Some(sub_id) = self.spectrum_sub_id.take() {
            self.app_state.spectrum.unsubscribe(Some(sub_id));
        }
    }
}

impl NowPlayingView {
    pub fn new(
        theme: AppTheme,
        app_state: Arc<AppState>,
        app_handle: AppHandle,
        artwork: Entity<ArtworkCache>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial = app_state.playback.snapshot();
        app_state.spectrum.update_playback(&initial);
        let player = PlayerUiState::from_snapshot(&initial);

        let style = NowPlayingStyle::from_pref(&app_state.prefs.now_playing_style());
        let lyrics_visible = app_state.prefs.now_playing_lyrics_visible();
        let visualizer_enabled = app_state.prefs.visualizer_enabled();

        let karaoke = cx.new(|cx| {
            KaraokeView::new(
                theme.clone(),
                Arc::clone(&app_state),
                app_handle.clone(),
                artwork.clone(),
                window,
                cx,
            )
        });
        // Now Playing embeds lyrics without the standalone toolbar.
        let _ = karaoke.update(cx, |karaoke, _| {
            karaoke.show_toolbar = false;
        });

        let max_secs = (player.duration_ms as f32 / 1000.0).max(1.0);
        let init_pos_secs = player.position_ms as f32 / 1000.0;
        let weak_preview = cx.entity().downgrade();
        let weak_commit = cx.entity().downgrade();
        let pb_seek = Arc::clone(&app_state.playback);

        let seek_slider = cx.new(|_| {
            WaveSliderState::new(0.0, max_secs, init_pos_secs)
                .disabled(player.current_track.is_none() || player.duration_ms == 0)
                .double_click_reset(false)
                .on_preview(move |secs, _window, cx| {
                    let ms = (secs.max(0.0) * 1000.0).round() as u64;
                    if let Some(ent) = weak_preview.upgrade() {
                        let _ = ent.update(cx, |v, cx| {
                            v.seek_preview_ms = Some(ms);
                            cx.notify();
                        });
                    }
                })
                .on_commit(move |secs, _window, cx| {
                    let ms = (secs.max(0.0) * 1000.0).round() as u64;
                    if let Some(ent) = weak_commit.upgrade() {
                        let _ = ent.update(cx, |v, cx| {
                            v.seek_preview_ms = None;
                            v.display_position_ms = ms;
                            v.last_tick_at = Some(Instant::now());
                            v.seek_grace_until = Some(Instant::now() + Duration::from_millis(800));
                            cx.notify();
                        });
                    }
                    let pb = Arc::clone(&pb_seek);
                    tokio::spawn(async move {
                        pb.seek(Duration::from_millis(ms)).await;
                    });
                })
        });

        let ambient_seed = theme.accent;
        let mut view = Self {
            theme,
            app_state,
            app_handle,
            artwork,
            display_position_ms: player.position_ms,
            last_synced_pos_ms: player.position_ms,
            last_synced_dur_ms: player.duration_ms,
            last_synced_track_id: player.current_track.as_ref().map(|t| t.id.clone()),
            last_synced_lyrics_key: None,
            player,
            lyrics_track_id: None,
            lyrics: None,
            karaoke,
            seek_slider,
            seek_preview_ms: None,
            last_tick_at: Some(Instant::now()),
            interpolation_active: false,
            seek_grace_until: None,
            style,
            lyrics_visible,
            focus_mode: false,
            ambient_enabled: true,
            ambient_from: ambient_seed,
            ambient_to: ambient_seed,
            ambient_t: 1.0,
            visualizer_enabled,
            overflow_open: false,
            spectrum_bins: vec![0.0; SPECTRUM_BANDS],
            spectrum_rms: 0.0,
            spectrum_sub_id: None,
            motion_video: Rc::new(RefCell::new(None)),
            motion_track_id: None,
            motion_source: None,
            motion_seq: 0,
        };

        if view.player.is_playing
            && !view.player.is_buffering
            && view.player.current_track.is_some()
        {
            view.ensure_interpolation_loop(cx);
        }
        view
    }

    fn sync_from_external_updates(&mut self, cx: &mut Context<Self>) {
        let cur_tid = self.player.current_track.as_ref().map(|t| t.id.clone());
        let track_changed = cur_tid != self.last_synced_track_id;
        let pos_changed = self.player.position_ms != self.last_synced_pos_ms;
        let dur_changed = self.player.duration_ms != self.last_synced_dur_ms;

        if track_changed {
            self.last_synced_track_id = cur_tid;
            self.seek_preview_ms = None;
            // Crossfade the ambient backdrop toward a palette derived from
            // the new track, so track changes feel continuous.
            let seed = self
                .player
                .current_track
                .as_ref()
                .map(|t| t.id.bytes().fold(0u32, |acc, b| acc.wrapping_add(b as u32)))
                .unwrap_or(0);
            let target = match seed % 3 {
                0 => self.theme.accent,
                1 => self.theme.karaoke_active_word,
                _ => lerp_rgba(self.theme.accent, self.theme.karaoke_active_word, 0.5),
            };
            if self.player.is_playing {
                self.ambient_from = self.ambient_tint();
                self.ambient_to = target;
                self.ambient_t = 0.0;
            } else {
                self.ambient_from = target;
                self.ambient_to = target;
                self.ambient_t = 1.0;
            }
        }
        if self.player.is_playing
            && !self.player.is_buffering
            && self.player.current_track.is_some()
        {
            self.ensure_interpolation_loop(cx);
        }
        if track_changed || pos_changed {
            let advancing = self.player.is_playing
                && !self.player.is_buffering
                && self.player.current_track.is_some();
            let drift_ms = (self.display_position_ms as i64 - self.player.position_ms as i64).abs();
            let seeking = self
                .seek_grace_until
                .is_some_and(|until| Instant::now() < until);
            // Snapshots land a few times a second; keep the interpolated clock unless it
            // drifted far, so the seekbar doesn't step backwards on every tick.
            if track_changed || (!seeking && (!advancing || drift_ms > 400)) {
                self.display_position_ms = self.player.position_ms;
                self.last_tick_at = Some(Instant::now());
            } else if !self.interpolation_active {
                self.last_tick_at = Some(Instant::now());
            }
            self.last_synced_pos_ms = self.player.position_ms;
        }
        if track_changed || pos_changed || dur_changed {
            self.last_synced_dur_ms = self.player.duration_ms;
            let dur_secs = (self.player.duration_ms as f32 / 1000.0).max(1.0);
            let pos_secs = (self.display_position_ms as f32 / 1000.0).clamp(0.0, dur_secs);
            let disabled = self.player.current_track.is_none() || self.player.duration_ms == 0;
            let _ = self.seek_slider.update(cx, |s, cx| {
                s.max = dur_secs;
                s.disabled = disabled;
                s.set_value_external(pos_secs, cx);
            });
        }

        let active_playing = self.player.is_playing
            && !self.player.is_buffering
            && self.player.current_track.is_some();
        if active_playing {
            self.ensure_interpolation_loop(cx);
        } else if self.spectrum_rms > 0.0 || self.spectrum_bins.iter().any(|&b| b > 0.001) {
            self.spectrum_bins.fill(0.0);
            self.spectrum_rms = 0.0;
        }

        // Keep embedded KaraokeView in sync with bridge-mutated theme, position, & lyrics.
        let lyrics_key = self.lyrics_track_id.as_ref().map(|tid| {
            let count = self.lyrics.as_ref().map(|l| l.lines.len()).unwrap_or(0);
            let inst = self.lyrics.as_ref().is_some_and(|l| l.is_instrumental);
            (tid.clone(), count, inst)
        });
        let lyrics_dirty = lyrics_key != self.last_synced_lyrics_key;
        if lyrics_dirty {
            self.last_synced_lyrics_key = lyrics_key;
        }

        let theme_clone = self.theme.clone();
        let lyrics_pair = if lyrics_dirty {
            self.lyrics_track_id.clone().zip(self.lyrics.clone())
        } else {
            None
        };

        let _ = self.karaoke.update(cx, |kv, cx| {
            // Transport comes from the lyrics view's own playback subscription;
            // pushing a coarser position here would fight its clock.
            kv.theme = theme_clone;
            if let Some((tid, res)) = lyrics_pair {
                kv.apply_lyrics(&tid, &res, cx);
            }
        });
    }

    /// Eased ambient tint between the previous and current track palettes.
    fn ambient_tint(&self) -> Rgba {
        let t = self.ambient_t.clamp(0.0, 1.0);
        let eased = 1.0 - (1.0 - t) * (1.0 - t);
        lerp_rgba(self.ambient_from, self.ambient_to, eased)
    }

    /// Drives the ambient colour cross-fade after a track change, then stops.
    /// Lyrics keep their own clock and the dock owns the seekbar, so nothing
    /// here ticks while a song simply plays.
    fn ensure_interpolation_loop(&mut self, cx: &mut Context<Self>) {
        if self.interpolation_active || self.ambient_t >= 1.0 {
            return;
        }
        self.interpolation_active = true;
        cx.spawn(async move |this, cx| loop {
            tokio::time::sleep(Duration::from_millis(33)).await;
            let keep = this
                .update(cx, |v, cx| {
                    v.ambient_t = (v.ambient_t + 0.04).min(1.0);
                    cx.notify();
                    if v.ambient_t >= 1.0 {
                        v.interpolation_active = false;
                        return false;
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

    /// The spectrum worker decodes audio a second time, so it only runs while
    /// the visualizer is on and this page is on screen.
    fn sync_spectrum(&mut self, want: bool, cx: &mut Context<Self>) {
        match (want, self.spectrum_sub_id) {
            (true, None) => {
                let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
                self.spectrum_sub_id = Some(self.app_state.spectrum.subscribe(tx));
                cx.spawn(async move |this, cx| {
                    while let Some(frame) = rx.recv().await {
                        let keep = this
                            .update(cx, |view, cx| {
                                let active = view.player.is_playing
                                    && !view.player.is_buffering
                                    && view.player.current_track.is_some()
                                    && view.visualizer_enabled;
                                if active {
                                    view.spectrum_bins = frame.bins;
                                    view.spectrum_rms = frame.rms;
                                    cx.notify();
                                } else if view.spectrum_rms > 0.0
                                    || view.spectrum_bins.iter().any(|&b| b > 0.001)
                                {
                                    view.spectrum_bins.fill(0.0);
                                    view.spectrum_rms = 0.0;
                                    cx.notify();
                                }
                            })
                            .is_ok();
                        if !keep {
                            break;
                        }
                    }
                })
                .detach();
            }
            (false, Some(id)) => {
                // Dropping the sender ends the receive loop above.
                self.app_state.spectrum.unsubscribe(Some(id));
                self.spectrum_sub_id = None;
                self.spectrum_bins.fill(0.0);
                self.spectrum_rms = 0.0;
            }
            _ => {}
        }
    }

    /// The page left the screen (route change, mini player, tray).
    pub fn on_hidden(&mut self, cx: &mut Context<Self>) {
        self.suspend_motion();
        self.sync_spectrum(false, cx);
    }

    /// Destroys the native canvas surface. Called whenever the Full Bleed
    /// stage stops being painted (route change, mini player, tray, style
    /// switch) so no hidden child window keeps decoding.
    pub fn suspend_motion(&mut self) {
        if let Some(mut surface) = self.motion_video.borrow_mut().take() {
            surface.dispose();
        }
    }

    /// Stage width: the window minus a side nav rail (the drawer overlays).
    fn stage_width(&self, window: &Window) -> f32 {
        let vw = f32::from(window.viewport_size().width);
        let layout = &self.theme.schema.layout;
        let rail_w = match layout.nav_position {
            NavPosition::Left | NavPosition::Right if layout.nav_collapsed => 60.0,
            NavPosition::Left | NavPosition::Right => layout.nav_width.max(60.0),
            _ => 0.0,
        };
        (vw - rail_w).max(1.0)
    }

    fn motion_allowed(&self) -> bool {
        self.app_state.prefs.canvas_enabled()
            && !self
                .app_state
                .prefs
                .get_bool("lw_performance_mode")
                .unwrap_or(false)
    }

    /// Resolves the canvas loop once per track; artwork shows meanwhile.
    fn ensure_motion_lookup(&mut self, cx: &mut Context<Self>) {
        let snap = self.app_state.playback.snapshot();
        let Some(track) = snap.current.filter(|t| !t.is_podcast) else {
            self.suspend_motion();
            self.motion_track_id = None;
            self.motion_source = None;
            return;
        };
        let id = track.media_id();
        if self.motion_track_id.as_deref() == Some(id.as_str()) {
            return;
        }
        self.suspend_motion();
        self.motion_track_id = Some(id);
        self.motion_source = None;
        self.motion_seq = self.motion_seq.wrapping_add(1);
        let seq = self.motion_seq;
        let state = Arc::clone(&self.app_state);
        cx.spawn(async move |this, cx| {
            let found = resolve_motion(state, track, false).await;
            let _ = this.update(cx, |view, cx| {
                if view.motion_seq == seq {
                    view.motion_source = found.map(|m| (m.url, m.headers));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Reference Full Bleed: cover-fit art filling the left of the stage with
    /// a feathered right edge, lyrics overlaid on the right.
    fn render_full_bleed(
        &mut self,
        track: &TrackSummary,
        show_lyrics: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let motion_on = self.motion_allowed();
        if motion_on {
            self.ensure_motion_lookup(cx);
        } else {
            self.suspend_motion();
        }
        let slot = Rc::clone(&self.motion_video);
        if let (true, Some((url, headers))) = (motion_on, self.motion_source.clone()) {
            let mut video = slot.borrow_mut();
            if video.is_none() {
                *video = window_hwnd(window).and_then(|hwnd| VideoSurface::new(hwnd, false));
            }
            if let Some(surface) = video.as_mut() {
                surface.play(&url, &headers, None, true);
            }
        }

        let theme = &self.theme;
        let vh = f32::from(window.viewport_size().height);
        let stage_w = self.stage_width(window);
        // Reference CSS: cover = clamp(240px, max(44%, 96vh), 52%),
        // lyrics left = min(44%, cover * 0.90).
        let cover_w = (stage_w * 0.44).max(vh * 0.96).min(stage_w * 0.52).max(240.0);
        let lyrics_left = (stage_w * 0.44).min(cover_w * 0.9);
        let image = track
            .artwork_url
            .as_deref()
            .map(str::trim)
            .filter(|u| !u.is_empty())
            .and_then(|u| self.artwork.update(cx, |c, cx| c.get_or_load(u, 1024, cx)));

        // Fade the art into the stage instead of a hard edge (no mask support).
        let fade_to = with_alpha(theme.bg_base, 1.0);
        let fade_from = with_alpha(theme.bg_base, 0.0);
        let app_weak = self.app_handle.0.clone();
        let art_layer = div()
            .absolute()
            .top_0()
            .bottom_0()
            .left_0()
            .w(px(cover_w))
            .overflow_hidden()
            .child(match image {
                Some(image) => img(image)
                    .size_full()
                    .object_fit(ObjectFit::Cover)
                    .into_any_element(),
                None => div().size_full().bg(theme.bg_elevated).into_any_element(),
            })
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(relative(0.4))
                    .right_0()
                    .bg(linear_gradient(
                        90.0,
                        linear_color_stop(fade_from, 0.0),
                        linear_color_stop(fade_to, 0.92),
                    )),
            )
            .child(
                // shortcut: the native video cannot be feathered, so it stops where the lyrics begin; a GPU-composited video path would allow the fade.
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .w(px(lyrics_left.min(cover_w)))
                    .child(
                        canvas(
                            move |bounds, window, cx| {
                                // Native child windows paint above GPUI, so hide
                                // the video while any overlay could sit on top.
                                let covered = app_weak
                                    .as_ref()
                                    .and_then(|w| w.upgrade())
                                    .is_some_and(|app| app.read(cx).overlay_open(cx));
                                if let Some(surface) = slot.borrow_mut().as_mut() {
                                    if covered {
                                        surface.set_visible(false);
                                    } else {
                                        surface.set_bounds(bounds, window.scale_factor(), 0.0);
                                    }
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .size_full(),
                    ),
            );

        let mut stage = div().relative().size_full().overflow_hidden().child(art_layer);
        if show_lyrics {
            stage = stage.child(
                div()
                    .absolute()
                    .top_0()
                    .right_0()
                    .bottom_0()
                    .left(px(lyrics_left))
                    .pt(px(56.0))
                    .pr(px(36.0))
                    .pb(px(24.0))
                    .pl(px(20.0))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .overflow_hidden()
                            .child(self.karaoke.clone()),
                    ),
            );
        }
        stage.into_any_element()
    }

    fn set_style(&mut self, style: NowPlayingStyle, cx: &mut Context<Self>) {
        self.style = style;
        self.app_state.prefs.set_now_playing_style(style.pref_key());
        if style != NowPlayingStyle::Standard {
            self.focus_mode = false;
        }
        cx.notify();
    }

    fn toggle_lyrics(&mut self, cx: &mut Context<Self>) {
        self.lyrics_visible = !self.lyrics_visible;
        self.app_state
            .prefs
            .set_bool("lw_now_playing_lyrics_visible", self.lyrics_visible);
        if !self.lyrics_visible {
            self.focus_mode = false;
        }
        cx.notify();
    }

    fn toggle_focus_mode(&mut self, cx: &mut Context<Self>) {
        self.focus_mode = !self.focus_mode;
        if self.focus_mode && !self.lyrics_visible {
            self.lyrics_visible = true;
            self.app_state
                .prefs
                .set_bool("lw_now_playing_lyrics_visible", true);
        }
        cx.notify();
    }

    fn toggle_visualizer(&mut self, cx: &mut Context<Self>) {
        self.visualizer_enabled = !self.visualizer_enabled;
        self.app_state
            .prefs
            .set_visualizer_enabled(self.visualizer_enabled);
        if !self.visualizer_enabled {
            self.spectrum_bins.fill(0.0);
            self.spectrum_rms = 0.0;
        }
        cx.notify();
    }

    fn effective_lyrics_available(&self) -> bool {
        let Some(ref l) = self.lyrics else {
            return false;
        };
        !l.is_instrumental && (!l.lines.is_empty() || !l.plain_lyrics.trim().is_empty())
    }

    fn current_right_panel(&self, cx: &gpui::App) -> RightPanelKind {
        self.app_handle
            .0
            .as_ref()
            .and_then(WeakEntity::upgrade)
            .map(|app| app.read(cx).right_panel)
            .unwrap_or(RightPanelKind::None)
    }

    fn format_offset(ms: i64) -> String {
        if ms == 0 {
            "0.0s".to_string()
        } else {
            let sign = if ms > 0 { "+" } else { "-" };
            format!("{sign}{:.1}s", (ms.abs() as f64) / 1000.0)
        }
    }

    /// `floating`: Full Bleed / Minimal show only the action cluster, pinned
    /// 18px / 20px from the top-right over the stage (reference layout).
    fn render_header(
        &self,
        track: &TrackSummary,
        floating: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let hover_bg = theme.surface_hover;
        let text_primary = theme.text_primary;

        // The reference header exposes these through the overflow menu only.
        let _style_switcher = div()
            .flex()
            .items_center()
            .gap_0p5()
            .p_0p5()
            .rounded(px(9.0))
            .bg(with_alpha(theme.bg_elevated, 0.72))
            .border_1()
            .border_color(theme.border)
            .children(
                [
                    NowPlayingStyle::FullBleed,
                    NowPlayingStyle::Minimal,
                    NowPlayingStyle::Standard,
                ]
                .into_iter()
                .enumerate()
                .map(|(idx, st)| {
                    let active = self.style == st;
                    div()
                        .id(("np-style-tab", idx))
                        .px_2p5()
                        .py_1()
                        .rounded(px(7.0))
                        .cursor_pointer()
                        .text_xs()
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .bg(if active {
                            theme.accent_soft
                        } else {
                            Rgba::default()
                        })
                        .text_color(if active {
                            theme.accent
                        } else {
                            theme.text_secondary
                        })
                        .when(!active, |el| {
                            el.hover(move |s| s.bg(hover_bg).text_color(text_primary))
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.set_style(st, cx);
                            }),
                        )
                        .child(st.label())
                }),
            );

        let quick_btn =
            |id: &'static str,
             icon: String,
             tip: &'static str,
             active: bool,
             on_click: Box<dyn Fn(&mut Self, &mut Window, &mut Context<Self>)>| {
                div()
                    .id(id)
                    .w(px(32.0))
                    .h(px(32.0))
                    .rounded(px(9.0))
                    .border_1()
                    .border_color(if active {
                        with_alpha(theme.accent, 0.45)
                    } else {
                        theme.border
                    })
                    .bg(if active {
                        theme.accent_soft
                    } else {
                        with_alpha(theme.bg_elevated, 0.72)
                    })
                    .text_color(if active {
                        theme.accent
                    } else {
                        theme.text_secondary
                    })
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_xs()
                    .hover(move |s| s.bg(hover_bg).text_color(text_primary))
                    .tooltip(move |w, cx| Tooltip::new(tip).build(w, cx))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, w, cx| {
                            cx.stop_propagation();
                            on_click(this, w, cx);
                        }),
                    )
                    .child(icon_box(
                        icon,
                        IconSize::Xs,
                        if active {
                            theme.accent
                        } else {
                            theme.text_secondary
                        },
                    ))
            };

        // .now-header: 17px top, clamp(18px, 3vw, 39px) sides, 14px gap.
        let header_pad = (f32::from(window.viewport_size().width) * 0.03).clamp(18.0, 39.0);
        let header = if floating {
            div().absolute().top(px(18.0)).right(px(20.0))
        } else {
            div()
                .relative()
                .w_full()
                .px(px(header_pad))
                .pt(px(17.0))
                .justify_between()
        };
        header
            .flex()
            .items_center()
            .gap(px(14.0))
            .when(!floating, |el| el.child(
                // .now-label: 12px bold secondary, 8px from a 17px headphone glyph.
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.text_secondary)
                    .child(icon_box(
                        theme.icon(WaveIcon::Headphones),
                        IconSize::Md,
                        theme.text_secondary,
                    ))
                    .child("Now playing"),
            ))
            .child(
                // .now-actions: 6px gap.
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .relative()
                            .child(quick_btn(
                                "np-overflow-btn",
                                theme.icon(WaveIcon::More),
                                "More options",
                                self.overflow_open,
                                Box::new(|this, _, cx| {
                                    this.overflow_open = !this.overflow_open;
                                    cx.notify();
                                }),
                            ))
                            .when(self.overflow_open, |el| {
                                el.child(deferred(self.render_overflow_menu(track, cx)))
                            }),
                    ),
            )
            .into_any_element()
    }

    fn render_overflow_menu(&self, _track: &TrackSummary, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let hover_bg = theme.surface_hover;
        let text_primary = theme.text_primary;
        // Same key the lyrics clock uses, so the readout matches what +/- change.
        let offset_ms = self.karaoke.read(cx).current_offset_ms();
        // Fine-tuning step shared with the karaoke toolbar (JSON token).
        let offset_step = theme.schema.karaoke.sync_offset_step_ms.max(1);
        let right_panel = self.current_right_panel(cx);
        let prefs = &self.app_state.prefs;
        let (provider_label, romanized) = {
            let k = self.karaoke.read(cx);
            (k.effective_provider_id().title().to_string(), k.show_romanized())
        };
        let word_by_word = prefs.word_by_word();
        let translation = prefs.lyrics_translation_lang();
        let translation_on = translation != "off";
        let translation_label = LYRICS_TRANSLATION_OPTIONS
            .iter()
            .find(|(id, _)| *id == translation)
            .map_or("Off", |(_, l)| *l)
            .to_string();
        let scale = prefs.lyrics_text_scale();
        let scale_label = LYRICS_TEXT_SCALES
            .iter()
            .min_by(|a, b| (a.0 - scale).abs().total_cmp(&(b.0 - scale).abs()))
            .map_or("Medium", |(_, l)| *l)
            .to_string();
        let animation = prefs.lyrics_animation();
        let animation_label = LYRICS_ANIMATION_OPTIONS
            .iter()
            .find(|(id, _)| *id == animation)
            .map_or("Default", |(_, l)| *l)
            .to_string();

        let menu_row =
            |id: &'static str,
             icon: String,
             label: &'static str,
             badge: Option<String>,
             active: bool,
             on_click: Box<dyn Fn(&mut Self, &mut Window, &mut Context<Self>)>| {
                div()
                    .id(id)
                    .w_full()
                    .px_2p5()
                    .py_1p5()
                    .rounded(px(7.0))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .bg(if active {
                        theme.accent_soft
                    } else {
                        Rgba::default()
                    })
                    .text_color(if active {
                        theme.accent
                    } else {
                        theme.text_primary
                    })
                    .hover(move |s| s.bg(hover_bg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, w, cx| {
                            cx.stop_propagation();
                            on_click(this, w, cx);
                        }),
                    )
                    .child(div().w(px(16.0)).text_center().child(icon_box(
                        icon,
                        IconSize::Xs,
                        if active {
                            theme.accent
                        } else {
                            theme.text_primary
                        },
                    )))
                    .child(div().flex_1().font_weight(FontWeight::MEDIUM).child(label))
                    .when_some(badge, |el, b| {
                        el.child(
                            div()
                                .text_size(px(10.5))
                                .text_color(if active {
                                    theme.accent
                                } else {
                                    theme.text_tertiary
                                })
                                .child(b),
                        )
                    })
            };


        div()
            .id("np-overflow-popover")
            .absolute()
            .top(px(38.0))
            .right_0()
            .w(px(280.0))
            // Fits a 600x330 window: the menu scrolls instead of clipping.
            .max_h(px(420.0))
            .overflow_y_scroll()
            .p_2()
            .rounded(px((theme.radius + 4.0).max(12.0)))
            .bg(theme.bg_elevated)
            .border_1()
            .border_color(theme.border)
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_1()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                // Lyrics offset row
                div()
                    .px_2p5()
                    .py_1()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child("Lyrics offset"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .rounded(px(8.0))
                            .bg(theme.surface_overlay)
                            .border_1()
                            .border_color(theme.border)
                            .p_0p5()
                            .child(
                                div()
                                    .id("np-offset-minus")
                                    .w(px(22.0))
                                    .h(px(22.0))
                                    .rounded(px(5.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_xs()
                                    .text_color(theme.text_secondary)
                                    .hover(move |s| s.bg(hover_bg).text_color(text_primary))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            let _ = this.karaoke.update(cx, |k, cx| {
                                                k.adjust_offset(-offset_step, cx)
                                            });
                                            cx.notify();
                                        }),
                                    )
                                    .child("−"),
                            )
                            .child(
                                div()
                                    .min_w(px(40.0))
                                    .text_center()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(if offset_ms != 0 {
                                        theme.accent
                                    } else {
                                        theme.text_primary
                                    })
                                    .child(Self::format_offset(offset_ms)),
                            )
                            .child(
                                div()
                                    .id("np-offset-plus")
                                    .w(px(22.0))
                                    .h(px(22.0))
                                    .rounded(px(5.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_xs()
                                    .text_color(theme.text_secondary)
                                    .hover(move |s| s.bg(hover_bg).text_color(text_primary))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            let _ = this.karaoke.update(cx, |k, cx| {
                                                k.adjust_offset(offset_step, cx)
                                            });
                                            cx.notify();
                                        }),
                                    )
                                    .child("+"),
                            )
                            .when(offset_ms != 0, |el| {
                                el.child(
                                    div()
                                        .id("np-offset-reset")
                                        .w(px(22.0))
                                        .h(px(22.0))
                                        .rounded(px(5.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .text_xs()
                                        .text_color(theme.text_secondary)
                                        .hover(move |s| {
                                            s.bg(hover_bg).text_color(theme.text_primary)
                                        })
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                let _ = this
                                                    .karaoke
                                                    .update(cx, |k, cx| k.reset_offset(cx));
                                                cx.notify();
                                            }),
                                        )
                                        .child(icon_box(
                                            theme.icon(WaveIcon::Reset),
                                            IconSize::Xs,
                                            theme.text_secondary,
                                        )),
                                )
                            }),
                    ),
            )
            .child(menu_row(
                "np-menu-source",
                theme.icon(WaveIcon::Lyrics),
                "Lyrics source",
                Some(provider_label),
                false,
                Box::new(|this, _, cx| {
                    let _ = this.karaoke.update(cx, |k, cx| k.cycle_provider(cx));
                    cx.notify();
                }),
            ))
            .child(menu_row(
                "np-menu-romanized",
                theme.icon(WaveIcon::Lyrics),
                "Romanized",
                Some(if romanized { "On" } else { "Off" }.to_string()),
                romanized,
                Box::new(|this, _, cx| {
                    let _ = this.karaoke.update(cx, |k, cx| k.toggle_romanized(cx));
                    cx.notify();
                }),
            ))
            .child(menu_row(
                "np-menu-translation",
                theme.icon(WaveIcon::Lyrics),
                "Translation",
                Some(translation_label),
                translation_on,
                Box::new(|this, _, cx| {
                    let _ = this.karaoke.update(cx, |k, cx| k.cycle_translation(cx));
                    cx.notify();
                }),
            ))
            .child(menu_row(
                "np-menu-wbw",
                theme.icon(WaveIcon::Lyrics),
                "Word-by-word",
                Some(if word_by_word { "On" } else { "Off" }.to_string()),
                word_by_word,
                Box::new(|this, _, cx| {
                    let _ = this.karaoke.update(cx, |k, cx| k.toggle_word_by_word(cx));
                    cx.notify();
                }),
            ))
            .child(menu_row(
                "np-menu-size",
                theme.icon(WaveIcon::Lyrics),
                "Text size",
                Some(scale_label),
                false,
                Box::new(|this, _, cx| {
                    // Steps up and wraps back to the smallest size.
                    let at_max = (this.app_state.prefs.lyrics_text_scale()
                        - LYRICS_TEXT_SCALES[LYRICS_TEXT_SCALES.len() - 1].0)
                        .abs()
                        < 0.01;
                    let delta = if at_max {
                        -(LYRICS_TEXT_SCALES.len() as isize)
                    } else {
                        1
                    };
                    let _ = this.karaoke.update(cx, |k, cx| k.step_text_scale(delta, cx));
                    cx.notify();
                }),
            ))
            .child(menu_row(
                "np-menu-animation",
                theme.icon(WaveIcon::Sparkles),
                "Animation",
                Some(animation_label),
                false,
                Box::new(|this, _, cx| {
                    let _ = this.karaoke.update(cx, |k, cx| k.cycle_animation(cx));
                    cx.notify();
                }),
            ))
            .child(div().h(px(1.0)).w_full().bg(theme.border))
            .child(menu_row(
                "np-menu-lyrics",
                theme.icon(WaveIcon::Lyrics),
                "Lyrics panel",
                Some(if self.lyrics_visible { "On" } else { "Off" }.to_string()),
                self.lyrics_visible,
                Box::new(|this, _, cx| {
                    this.toggle_lyrics(cx);
                    this.overflow_open = false;
                }),
            ))
            .child(menu_row(
                "np-menu-focus",
                theme.icon(WaveIcon::Compass),
                "Focus mode (lyrics only)",
                Some(if self.focus_mode { "On" } else { "Off" }.to_string()),
                self.focus_mode,
                Box::new(|this, _, cx| {
                    this.toggle_focus_mode(cx);
                    this.overflow_open = false;
                }),
            ))
            .child(menu_row(
                "np-menu-ambient",
                theme.icon(WaveIcon::Sparkles),
                "Ambient backdrop",
                Some(if self.ambient_enabled { "On" } else { "Off" }.to_string()),
                self.ambient_enabled,
                Box::new(|this, _, cx| {
                    this.ambient_enabled = !this.ambient_enabled;
                    this.overflow_open = false;
                    cx.notify();
                }),
            ))
            .child(menu_row(
                "np-menu-viz",
                theme.icon(WaveIcon::Visualizer),
                "Spectrum visualizer",
                Some(if self.visualizer_enabled { "On" } else { "Off" }.to_string()),
                self.visualizer_enabled,
                Box::new(|this, _, cx| {
                    this.toggle_visualizer(cx);
                    this.overflow_open = false;
                }),
            ))
            .child(div().h(px(1.0)).w_full().bg(theme.border))
            .child(menu_row(
                "np-menu-queue",
                theme.icon(WaveIcon::Queue),
                "Open Queue",
                None,
                right_panel == RightPanelKind::Queue,
                Box::new(|this, _, cx| {
                    this.overflow_open = false;
                    this.app_handle
                        .toggle_right_panel(RightPanelKind::Queue, cx);
                }),
            ))
            .child(menu_row(
                "np-menu-eq",
                theme.icon(WaveIcon::Eq),
                "Open Equalizer",
                None,
                right_panel == RightPanelKind::Equalizer,
                Box::new(|this, _, cx| {
                    this.overflow_open = false;
                    this.app_handle
                        .toggle_right_panel(RightPanelKind::Equalizer, cx);
                }),
            ))
            .child(menu_row(
                "np-menu-output",
                theme.icon(WaveIcon::StreamPath),
                "Open Output Path",
                None,
                right_panel == RightPanelKind::OutputPath,
                Box::new(|this, _, cx| {
                    this.overflow_open = false;
                    this.app_handle
                        .toggle_right_panel(RightPanelKind::OutputPath, cx);
                }),
            ))
            .child(menu_row(
                "np-menu-motion",
                theme.icon(WaveIcon::Video),
                "Motion Art & Canvas",
                None,
                false,
                Box::new(|this, _, cx| {
                    this.overflow_open = false;
                    this.app_handle
                        .open_modal(crate::state::ModalKind::MotionArt, cx);
                }),
            ))
            .child(menu_row(
                "np-menu-karaoke",
                theme.icon(WaveIcon::Lyrics),
                "Open Full Karaoke View",
                None,
                false,
                Box::new(|this, _, cx| {
                    this.overflow_open = false;
                    this.app_handle.navigate(Route::Karaoke, cx);
                }),
            ))
            .child(menu_row(
                "np-menu-fullscreen",
                theme.icon(WaveIcon::Expand),
                "Fullscreen",
                Some("F11".to_string()),
                false,
                Box::new(|this, window, cx| {
                    this.overflow_open = false;
                    window.toggle_fullscreen();
                    cx.notify();
                }),
            ))
            .into_any_element()
    }

    fn render_spectrum(&self) -> AnyElement {
        if !self.visualizer_enabled {
            return div().into_any_element();
        }
        let bins = self.spectrum_bins.clone();
        let active = self.player.is_playing && !self.player.is_buffering;
        let accent = self.theme.accent;
        let base_bar = with_alpha(self.theme.text_tertiary, 0.25);
        let peak_bar = lerp_rgba(accent, self.theme.karaoke_active_word, 0.4);

        div()
            .w_full()
            .h(px(44.0))
            .rounded(px(8.0))
            .bg(with_alpha(self.theme.bg_elevated, 0.45))
            .border_1()
            .border_color(with_alpha(self.theme.border, 0.6))
            .px_2()
            .py_1()
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds: Bounds<Pixels>, _, window, _cx| {
                        let count = bins.len().max(1);
                        let w = f32::from(bounds.size.width).max(1.0);
                        let h = f32::from(bounds.size.height).max(1.0);
                        let step = w / count as f32;
                        let bar_w = (step * 0.68).max(2.0);
                        let gap_x = (step - bar_w) * 0.5;

                        for (i, &val) in bins.iter().enumerate() {
                            let mag = if active { val.clamp(0.0, 1.0) } else { 0.0 };
                            let bar_h = (mag * (h - 2.0)).max(2.0);
                            let x = bounds.left() + px(i as f32 * step + gap_x);
                            let y = bounds.bottom() - px(bar_h);
                            let color = if mag > 0.02 {
                                lerp_rgba(accent, peak_bar, mag)
                            } else {
                                base_bar
                            };
                            window.paint_quad(fill(
                                Bounds::new(Point::new(x, y), size(px(bar_w), px(bar_h))),
                                color,
                            ));
                        }
                    },
                )
                .size_full(),
            )
            .into_any_element()
    }

    fn render_track_meta(
        &self,
        track: &TrackSummary,
        title_px: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let _ = cx;

        div()
            .w_full()
            .flex()
            .flex_col()
            .child(
                // .now-meta h1: clamp(24px, 3.2vw, 38px), 1.08 leading, 2-line clamp.
                div()
                    .w_full()
                    .text_size(px(title_px))
                    .line_height(gpui::DefiniteLength::Fraction(1.08))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.text_primary)
                    .line_clamp(2)
                    .child(track.title.clone()),
            )
            .child(
                // .now-meta p: 14px secondary, 4px above.
                div()
                    .mt(px(4.0))
                    .w_full()
                    .truncate()
                    .text_size(px(14.0))
                    .text_color(theme.text_secondary)
                    .child(if track.artist.trim().is_empty() {
                        "Unknown artist".to_string()
                    } else {
                        track.artist.clone()
                    }),
            )
            .when_some(self.player.next_track.as_ref(), |el, next| {
                // .now-next: 10px above, 11.5px, baseline-aligned bold label.
                el.child(
                    div()
                        .mt(px(10.0))
                        .flex()
                        .items_baseline()
                        .gap(px(7.0))
                        .text_size(px(11.5))
                        .child(
                            div()
                                .flex_shrink_0()
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme.text_primary)
                                .child("Up next"),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .truncate()
                                .text_color(theme.text_secondary)
                                .child(format!("{} · {}", next.title, next.artist)),
                        ),
                )
            })
            .into_any_element()
    }

    fn render_empty_state(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        // .now-empty: max-width 90%, 22/28/50 padding, centred.
        div()
            .size_full()
            .px(px(28.0))
            .pt(px(22.0))
            .pb(px(50.0))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .child(
                div()
                    .w(px(62.0))
                    .h(px(62.0))
                    .mb(px(13.0))
                    .rounded(px(16.0))
                    .bg(theme.surface_raised)
                    .border_1()
                    .border_color(theme.border)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(theme.accent)
                    .child(icon_box(
                        theme.icon(WaveIcon::Music),
                        IconSize::Xl,
                        theme.accent,
                    )),
            )
            .child(
                div()
                    .text_size(px(46.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.text_primary)
                    .child("Nothing playing"),
            )
            .child(
                div()
                    .max_w(px(420.0))
                    .text_center()
                    .text_size(px(14.0))
                    .text_color(theme.text_secondary)
                    .child("Pick something from Home, Discover or Search and it will take centre stage here."),
            )
            .child(
                div()
                    .id("np-browse-music-btn")
                    .mt(px(17.0))
                    .h(px(38.0))
                    .px(px(13.0))
                    .rounded(px(9.0))
                    .bg(theme.accent)
                    .text_color(theme.on_accent)
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .text_size(px(13.0))
                    .font_weight(FontWeight::BOLD)
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.9))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.app_handle.navigate(Route::Home, cx);
                        }),
                    )
                    .child(icon_box(
                        theme.icon(WaveIcon::Search),
                        IconSize::Sm,
                        theme.on_accent,
                    ))
                    .child("Browse music"),
            )
            .into_any_element()
    }
}

impl Render for NowPlayingView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_from_external_updates(cx);

        // Settings can change these while the view stays mounted; keep the local mirror fresh.
        let pref_style = NowPlayingStyle::from_pref(&self.app_state.prefs.now_playing_style());
        if pref_style != self.style {
            self.style = pref_style;
            if self.style != NowPlayingStyle::Standard {
                self.focus_mode = false;
            }
        }
        let pref_lyrics = self.app_state.prefs.now_playing_lyrics_visible();
        if pref_lyrics != self.lyrics_visible {
            self.lyrics_visible = pref_lyrics;
            if !pref_lyrics {
                self.focus_mode = false;
            }
        }

        self.visualizer_enabled = self.app_state.prefs.visualizer_enabled();
        let want_spectrum = self.visualizer_enabled && self.player.current_track.is_some();
        self.sync_spectrum(want_spectrum, cx);
        let Some(track) = self.player.current_track.clone() else {
            self.suspend_motion();
            return div()
                .size_full()
                .bg(self.theme.bg_base)
                .child(self.render_empty_state(cx))
                .into_any_element();
        };

        let show_lyrics =
            self.lyrics_visible && (self.effective_lyrics_available() || self.lyrics.is_none());
        let full_bleed = if self.style == NowPlayingStyle::FullBleed {
            Some(self.render_full_bleed(&track, show_lyrics, window, cx))
        } else {
            self.suspend_motion();
            None
        };
        let theme = &self.theme;
        let focus_lyrics_only =
            self.style == NowPlayingStyle::Standard && show_lyrics && self.focus_mode;

        let ambient_layer = if self.ambient_enabled {
            Some(ambient_backdrop(theme, self.ambient_tint(), 1.0))
        } else {
            None
        };

        let body = match self.style {
            NowPlayingStyle::FullBleed => full_bleed.unwrap_or_else(|| div().into_any_element()),
            NowPlayingStyle::Minimal => {
                // Reference minimal: 56/40 padding, 48px gap with lyrics, cover
                // column min(42%, 440) beside a 54% lyric column, else centred.
                let stage_w = (self.stage_width(window) - 112.0).max(1.0);
                let col_w = if show_lyrics {
                    (stage_w * 0.42).min(440.0)
                } else {
                    stage_w.min(440.0)
                };
                let art_w = col_w.min(if show_lyrics { 420.0 } else { 440.0 });
                let art = artwork_tile(
                    &self.artwork,
                    track.artwork_url.as_deref(),
                    &track.title,
                    art_w,
                    2.0,
                    theme,
                    cx,
                );
                let left_col = div()
                    .w(px(col_w))
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(art)
                    .child(
                        div()
                            .mt(px(18.0))
                            .w_full()
                            .text_center()
                            .text_size(px(18.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text_primary)
                            .line_clamp(2)
                            .child(track.title.clone()),
                    )
                    .child(
                        div()
                            .mt_1()
                            .w_full()
                            .text_center()
                            .text_size(px(13.5))
                            .text_color(theme.text_secondary)
                            .truncate()
                            .child(track.artist.clone()),
                    )
                    .child(div().mt_3().w_full().child(self.render_spectrum()));

                let mut stage = div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .px(px(56.0))
                    .py(px(40.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(if show_lyrics { 48.0 } else { 0.0 }))
                    .child(left_col);

                if show_lyrics {
                    stage = stage.child(
                        div()
                            .w(relative(0.54))
                            .min_w(px(320.0))
                            .h_full()
                            .min_h_0()
                            .overflow_hidden()
                            .child(self.karaoke.clone()),
                    );
                }
                stage.into_any_element()
            }
            NowPlayingStyle::Standard => {
                // .now-stage: max 1250px, padding 13 / clamp(24,5vw,82) / 24,
                // gap clamp(24,5.6vw,88), 0.82fr track against 1.18fr lyrics.
                let vw = f32::from(window.viewport_size().width);
                let vh = f32::from(window.viewport_size().height);
                let stage_gap = (vw * 0.056).clamp(24.0, 88.0);
                let stage_pad_x = (vw * 0.05).clamp(24.0, 82.0);
                // @media (max-height: 650px) { .now-track { width: min(100%, 38vh) } }
                let track_w = if vh <= 650.0 {
                    vh * 0.38
                } else {
                    (vh * 0.45).clamp(152.0, 490.0)
                };
                let title_px = (vw * 0.032).clamp(24.0, 38.0);
                let art = artwork_tile(
                    &self.artwork,
                    track.artwork_url.as_deref(),
                    &track.title,
                    track_w,
                    18.0,
                    theme,
                    cx,
                );
                let mut stage = div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .max_w(px(1250.0))
                    .mx_auto()
                    .px(px(stage_pad_x))
                    .pt(px(13.0))
                    .pb(px(24.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(stage_gap));

                if !focus_lyrics_only {
                    let mut track_col = div()
                        .max_w(px(track_w))
                        .mx_auto()
                        .flex()
                        .flex_col()
                        .child(art)
                        .child(
                            div()
                                .mt(px(if vh <= 650.0 { 9.0 } else { 13.0 }))
                                .child(self.render_track_meta(&track, title_px, cx)),
                        )
                        // Opt-in visualizer (overflow menu); empty when off.
                        .child(div().mt_3().child(self.render_spectrum()));
                    track_col.style().flex_grow = Some(82.0);
                    track_col.style().flex_basis =
                        Some(gpui::Length::Definite(gpui::DefiniteLength::Fraction(0.0)));
                    stage = stage.child(track_col);
                }

                if show_lyrics {
                    let mut lyric_col = div()
                        .mx_auto()
                        .min_w_0()
                        .h_full()
                        .max_w(px(860.0))
                        .overflow_hidden();
                    lyric_col.style().flex_grow = Some(118.0);
                    lyric_col.style().flex_basis =
                        Some(gpui::Length::Definite(gpui::DefiniteLength::Fraction(0.0)));
                    stage = stage.child(lyric_col.child(self.karaoke.clone()));
                }

                stage.into_any_element()
            }
        };

        div()
            .id("now-playing-root")
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(theme.bg_base)
            .flex()
            .flex_col()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.overflow_open {
                        this.overflow_open = false;
                        cx.notify();
                    }
                }),
            )
            .when_some(ambient_layer, |el, layer| el.child(layer))
            .when(self.style == NowPlayingStyle::Standard, |el| {
                el.child(self.render_header(&track, false, window, cx))
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .child(body),
            )
            .when(self.style != NowPlayingStyle::Standard, |el| {
                el.child(self.render_header(&track, true, window, cx))
            })
            .into_any_element()
    }
}
