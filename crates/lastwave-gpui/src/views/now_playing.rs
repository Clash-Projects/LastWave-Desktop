use crate::components::ScrollSurface as _;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    canvas, deferred, div, fill, img, linear_color_stop, linear_gradient, prelude::*, px,
    relative, size, AnyElement, Bounds, Context, Entity, FontWeight, MouseButton, ObjectFit,
    Div, Pixels, Point, SharedString, Stateful, Subscription, Window,
};
use gpui_component::tooltip::Tooltip;
use lastwave_core::{
    audio::spectrum_stream::SPECTRUM_BANDS,
    models::stream_models::RepeatMode,
    plugins::ui_schema::NavPosition,
    storage::prefs::{LYRICS_ANIMATION_OPTIONS, LYRICS_TEXT_SCALES, LYRICS_TRANSLATION_OPTIONS},
    models::lyrics_models::LyricsResult,
    state::AppState,
};

use crate::{
    components::{
        ambient::ambient_backdrop,
        artwork::{artwork_tile, ArtworkCache},
        palette::ArtworkPalette,
        slider::{WaveSlider, WaveSliderState},
        video_surface::{resolve_motion, window_hwnd, VideoSurface},
    },
    state::{format_ms, AppHandle, PlayerUiState, TrackSummary},
    theme::{icon_box, icon_box_px, lerp_rgba, with_alpha, AppTheme, GlassElevation, IconSize, WaveIcon},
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
    volume_slider: Entity<WaveSliderState>,
    /// Immersive controls faded out after the idle delay.
    controls_idle: bool,
    /// Generation counter so only the latest idle timer hides the controls.
    idle_seq: u64,
    /// When the idle timer was last (re)started, to coalesce mouse-move pings.
    last_ping_at: Option<Instant>,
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
    ambient_from: ArtworkPalette,
    ambient_to: ArtworkPalette,
    ambient_t: f32,
    /// Slow drift of the ambient colour pools, in radians.
    ambient_phase: f32,
    ambient_motion_active: bool,
    /// Artwork URL whose palette is already applied.
    palette_key: Option<String>,
    artwork_observer: Option<Subscription>,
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
    /// The source is a music video (synced to the song), not a canvas loop.
    motion_is_music_video: bool,
    /// The video has shown a frame; the poster artwork can step aside.
    motion_has_frames: bool,
    motion_sync_running: bool,
    /// Offset the video last started or seeked with.
    video_offset_ms: i64,
    /// Window-space rect of the playing video. GPUI composites above child
    /// windows, so the shell leaves this rect clear for the video to show.
    video_hole: Rc<RefCell<Option<Bounds<Pixels>>>>,
    /// Cascading submenu open beside the overflow menu.
    np_submenu: Option<NpSubmenu>,
    menu_seq: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NpSubmenu {
    Source,
    Romanisation,
    Translation,
    TextSize,
    Animation,
    VideoQuality,
}

/// Reference video quality choices (0 = Auto).
const VIDEO_QUALITIES: [i64; 7] = [0, 2160, 1440, 1080, 720, 480, 360];

fn video_quality_label(height: i64) -> String {
    match height {
        h if h <= 0 => "Auto".to_string(),
        h if h >= 2160 => "2160p (4K)".to_string(),
        h => format!("{h}p"),
    }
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

        // Immersive dock volume slider (same behavior as the player dock).
        let init_vol = if player.muted {
            0.0
        } else {
            player.volume.clamp(0.0, 1.0)
        };
        let audio_for_vol = Arc::clone(&app_state.audio_output);
        let weak_vol = cx.entity().downgrade();
        let volume_slider = cx.new(|_| {
            WaveSliderState::new(0.0, 1.0, init_vol)
                .step(0.01)
                .default_value(1.0)
                .on_preview(move |vol, _window, cx| {
                    let v = vol.clamp(0.0, 1.0);
                    if let Some(ent) = weak_vol.upgrade() {
                        let _ = ent.update(cx, |view, cx| {
                            view.player.volume = v;
                            view.player.muted = v <= 0.0001;
                            cx.notify();
                        });
                    }
                    let audio = Arc::clone(&audio_for_vol);
                    tokio::spawn(async move {
                        audio.set_volume(f64::from(v)).await;
                    });
                })
        });

        let ambient_seed = ArtworkPalette::seeded(&theme);        let mut view = Self {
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
            volume_slider,
            controls_idle: false,
            idle_seq: 0,
            last_ping_at: None,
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
            ambient_phase: 0.0,
            ambient_motion_active: false,
            palette_key: None,
            artwork_observer: None,
            visualizer_enabled,
            overflow_open: false,
            spectrum_bins: vec![0.0; SPECTRUM_BANDS],
            spectrum_rms: 0.0,
            spectrum_sub_id: None,
            motion_video: Rc::new(RefCell::new(None)),
            motion_track_id: None,
            motion_source: None,
            motion_seq: 0,
            motion_is_music_video: false,
            motion_has_frames: false,
            motion_sync_running: false,
            video_offset_ms: 0,
            video_hole: Rc::new(RefCell::new(None)),
            np_submenu: None,
            menu_seq: 0,
        };

        if view.player.is_playing
            && !view.player.is_buffering
            && view.player.current_track.is_some()
        {
            view.ensure_interpolation_loop(cx);
        }
        // Cover palettes arrive asynchronously: re-read the ambient colours
        // whenever the artwork cache changes.
        view.artwork_observer = Some(cx.observe(&view.artwork, |this, _, cx| {
            this.sync_ambient_palette(true, cx);
        }));
        view.sync_ambient_palette(false, cx);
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
            // Crossfade the ambient backdrop toward the new cover's palette,
            // so track changes feel continuous.
            self.palette_key = None;
            self.sync_ambient_palette(true, cx);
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

    /// Eased ambient palette between the previous and current track palettes.
    fn ambient_tint(&self) -> ArtworkPalette {
        let t = self.ambient_t.clamp(0.0, 1.0);
        let eased = 1.0 - (1.0 - t) * (1.0 - t);
        ArtworkPalette::lerp(self.ambient_from, self.ambient_to, eased)
    }

    /// Pulls the cover palette once the artwork is decoded and cross-fades the
    /// ambient stage to it. The artwork cache notifies when a cover lands, so
    /// this re-runs until the current track's palette is available.
    fn sync_ambient_palette(&mut self, animate: bool, cx: &mut Context<Self>) {
        let Some(url) = self
            .player
            .current_track
            .as_ref()
            .and_then(|t| t.artwork_url.clone())
            .filter(|u| !u.trim().is_empty())
        else {
            return;
        };
        if self.palette_key.as_deref() == Some(url.as_str()) {
            return;
        }
        let Some(target) = self
            .artwork
            .update(cx, |cache, _| cache.palette_for(&url))
        else {
            return;
        };
        self.palette_key = Some(url);
        if animate && self.player.is_playing {
            self.ambient_from = self.ambient_tint();
            self.ambient_to = target;
            self.ambient_t = 0.0;
            self.ensure_interpolation_loop(cx);
        } else {
            self.ambient_from = target;
            self.ambient_to = target;
            self.ambient_t = 1.0;
        }
    }

    /// Slow drift of the ambient pools while music plays. Runs at ~6 fps,
    /// stops on pause/hide, and restarts from `render` when playback resumes.
    fn ensure_ambient_motion(&mut self, cx: &mut Context<Self>) {
        if self.ambient_motion_active {
            return;
        }
        self.ambient_motion_active = true;
        cx.spawn(async move |this, cx| loop {
            tokio::time::sleep(Duration::from_millis(160)).await;
            let keep = this
                .update(cx, |v, cx| {
                    if !v.player.is_playing || !v.ambient_enabled {
                        v.ambient_motion_active = false;
                        return false;
                    }
                    v.ambient_phase = (v.ambient_phase + 0.07) % std::f32::consts::TAU;
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if !keep {
                break;
            }
        })
        .detach();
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

    /// Fullscreen state changed: invalidate the pending idle timer and bring
    /// the controls back, so leaving immersive never leaves them hidden.
    pub fn on_fullscreen_changed(&mut self, cx: &mut Context<Self>) {
        self.idle_seq = self.idle_seq.wrapping_add(1);
        self.last_ping_at = None;
        if self.controls_idle {
            self.controls_idle = false;
            cx.notify();
        }
    }

    /// Pointer/keyboard activity: show the immersive controls and restart the
    /// idle timer (reference `immersiveState.ping`).
    fn ping_controls(&mut self, window: &Window, cx: &mut Context<Self>) {
        let was_idle = self.controls_idle;
        if was_idle {
            self.controls_idle = false;
            cx.notify();
        }
        // Coalesce the burst of mouse-move events into one timer restart per
        // 300ms; an idle timer that fires just after a skip only hides the
        // controls until the next move.
        let now = Instant::now();
        let recent = self
            .last_ping_at
            .is_some_and(|t| now.duration_since(t) < Duration::from_millis(300));
        self.last_ping_at = Some(now);
        if recent && !was_idle {
            return;
        }
        let secs = self.app_state.prefs.now_playing_auto_hide_seconds();
        let delay_ms = if secs > 0 {
            secs.max(0) as u64 * 1000
        } else if window.is_fullscreen() {
            3500
        } else {
            return;
        };
        self.idle_seq = self.idle_seq.wrapping_add(1);
        let seq = self.idle_seq;
        cx.spawn(async move |this, cx| {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            let _ = this.update(cx, |view, cx| {
                if view.idle_seq == seq {
                    view.controls_idle = true;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 28px immersive transport glyph.
    fn immersive_glyph(
        &self,
        id: &'static str,
        icon: WaveIcon,
        active: bool,
        on_click: Box<dyn Fn(&mut Self, &mut Context<Self>)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let fg = if active {
            theme.accent_ink
        } else {
            theme.text_secondary
        };
        let wash = theme.surface_hover;
        div()
            .id(id)
            .size(px(28.0))
            .flex_shrink_0()
            .rounded(px(8.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .text_color(fg)
            .hover(move |s| s.bg(wash))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    on_click(this, cx);
                }),
            )
            .child(icon_box(theme.icon(icon), IconSize::Xs, fg))
            .into_any_element()
    }

    /// Floating immersive player dock (reference `ImmersivePlayerDock.svelte`):
    /// identity + like, transport + seek, mute + volume, in one glass pill.
    fn render_immersive_dock(
        &self,
        track: &TrackSummary,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let glass = theme.glass(GlassElevation::Popover);
        let light = theme.is_light();
        let stage_ink = if light {
            theme.text_primary
        } else {
            gpui::rgb(0xffffff)
        };

        let is_liked = self
            .app_state
            .playlists
            .liked_key_set()
            .contains(&track.queue_key());
        let like_track = track.clone();

        let play_bg = if light {
            gpui::rgb(0x141418)
        } else {
            gpui::rgb(0xffffff)
        };
        let play_fg = if light {
            gpui::rgb(0xffffff)
        } else {
            gpui::rgb(0x141418)
        };
        let play_icon = if self.player.is_buffering {
            "◌".to_string()
        } else if self.player.is_playing {
            theme.icon(WaveIcon::Pause)
        } else {
            theme.icon(WaveIcon::Play)
        };

        let narrow = f32::from(window.viewport_size().width) < 680.0;
        let pos = self.seek_preview_ms.unwrap_or(self.display_position_ms);
        let dur = self.player.duration_ms;

        let transport = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(self.immersive_glyph(
                "imm-shuffle",
                WaveIcon::Shuffle,
                self.player.shuffle,
                Box::new(|this, cx| {
                    this.player.shuffle = !this.player.shuffle;
                    let pb = Arc::clone(&this.app_state.playback);
                    tokio::spawn(async move {
                        pb.toggle_shuffle().await;
                    });
                    cx.notify();
                }),
                cx,
            ))
            .child(self.immersive_glyph(
                "imm-prev",
                WaveIcon::Prev,
                false,
                Box::new(|this, _| {
                    let pb = Arc::clone(&this.app_state.playback);
                    tokio::spawn(async move {
                        pb.previous().await;
                    });
                }),
                cx,
            ))
            .child(
                div()
                    .id("imm-play")
                    .size(px(32.0))
                    .flex_shrink_0()
                    .rounded_full()
                    .bg(play_bg)
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.92))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.player.is_playing = !this.player.is_playing;
                            let pb = Arc::clone(&this.app_state.playback);
                            tokio::spawn(async move {
                                pb.toggle().await;
                            });
                            cx.notify();
                        }),
                    )
                    .child(icon_box(play_icon, IconSize::Xs, play_fg)),
            )
            .child(self.immersive_glyph(
                "imm-next",
                WaveIcon::Next,
                false,
                Box::new(|this, _| {
                    let pb = Arc::clone(&this.app_state.playback);
                    tokio::spawn(async move {
                        pb.next().await;
                    });
                }),
                cx,
            ))
            .child(self.immersive_glyph(
                "imm-repeat",
                match self.player.repeat_mode {
                    RepeatMode::One => WaveIcon::RepeatOne,
                    _ => WaveIcon::Repeat,
                },
                self.player.repeat_mode != RepeatMode::Off,
                Box::new(|this, cx| {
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
                }),
                cx,
            ));

        let slider = WaveSlider::horizontal(&self.seek_slider, theme.clone())
            .track_thickness(3.0)
            .thumb_size(10.0)
            .show_thumb_always(false)
            .tooltip(|secs| format_ms((secs.max(0.0) * 1000.0).round() as u64));
        let time_style = |secs: u64| {
            div()
                .min_w(px(34.0))
                .text_size(px(11.0))
                .text_color(theme.text_secondary)
                .child(format_ms(secs))
        };

        let volume = WaveSlider::horizontal(&self.volume_slider, theme.clone())
            .track_thickness(3.0)
            .thumb_size(10.0)
            .show_thumb_always(false);

        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom(px(20.0))
            .px(px(20.0))
            .flex()
            .justify_center()
            .child(
                div()
                    .id("np-immersive-dock")
                    .occlude()
                    .w_full()
                    .max_w(px(760.0))
                    .flex()
                    .items_center()
                    .gap(px(16.0))
                    .px(px(14.0))
                    .py(px(8.0))
                    .rounded(px(16.0))
                    .bg(glass.fill)
                    .border_1()
                    .border_color(glass.border)
                    .shadow_xl()
                    .text_color(stage_ink)
                    .on_mouse_move(cx.listener(|this, _, window, cx| {
                        this.ping_controls(window, cx);
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            this.ping_controls(window, cx);
                            if this.overflow_open {
                                this.overflow_open = false;
                                cx.notify();
                            }
                        }),
                    )
                    .when(!narrow, |el| {
                        el.child(
                            div()
                                .w(px(196.0))
                                .flex_shrink_0()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(10.0))
                                .child(artwork_tile(
                                    &self.artwork,
                                    track.artwork_url.as_deref(),
                                    &track.title,
                                    36.0,
                                    8.0,
                                    theme,
                                    cx,
                                ))
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .flex()
                                        .flex_col()
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(px(12.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.text_primary)
                                                .child(track.title.clone()),
                                        )
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(px(11.0))
                                                .text_color(theme.text_secondary)
                                                .child(track.artist.clone()),
                                        ),
                                )
                                .child(self.immersive_glyph(
                                    "imm-like",
                                    if is_liked {
                                        WaveIcon::HeartFilled
                                    } else {
                                        WaveIcon::Heart
                                    },
                                    is_liked,
                                    Box::new(move |this, cx| this.toggle_like(like_track.clone(), cx)),
                                    cx,
                                )),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(2.0))
                            .child(transport)
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(time_style(pos))
                                    .child(div().flex_1().min_w_0().child(slider))
                                    .child(time_style(dur)),
                            ),
                    )
                    .when(!narrow, |el| {
                        el.child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(self.immersive_glyph(
                                    "imm-mute",
                                    if self.player.muted || self.player.volume <= 0.0001 {
                                        WaveIcon::VolumeMute
                                    } else {
                                        WaveIcon::Volume
                                    },
                                    false,
                                    Box::new(|this, cx| {
                                        let muted = !this.player.muted;
                                        this.player.muted = muted;
                                        let vol = if muted { 0.0 } else { this.player.volume };
                                        let audio = Arc::clone(&this.app_state.audio_output);
                                        tokio::spawn(async move {
                                            audio.set_volume(f64::from(vol)).await;
                                        });
                                        cx.notify();
                                    }),
                                    cx,
                                ))
                                .child(div().w(px(74.0)).child(volume)),
                        )
                    }),
            )
            .into_any_element()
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
        let handle = self.app_handle.clone();
        cx.defer(move |cx| handle.refresh_playlist_views(cx));
        cx.notify();
    }

    /// Destroys the native canvas surface. Called whenever the Full Bleed
    /// stage stops being painted (route change, mini player, tray, style
    /// switch) so no hidden child window keeps decoding.
    pub fn suspend_motion(&mut self) {
        if let Some(mut surface) = self.motion_video.borrow_mut().take() {
            surface.dispose();
        }
        *self.video_hole.borrow_mut() = None;
        self.motion_has_frames = false;
    }

    /// The rect the shell must leave unpainted so the video shows through.
    pub fn video_hole(&self) -> Option<Bounds<Pixels>> {
        if self.style != NowPlayingStyle::FullBleed || self.motion_video.borrow().is_none() {
            return None;
        }
        *self.video_hole.borrow()
    }

    /// Keeps a music video locked to the song (seek past 0.55s drift, pause
    /// with it) and drops the poster once frames arrive. 2.5 Hz, and only
    /// while a surface exists; a canvas loop stops it after the first frame.
    fn ensure_motion_sync(&mut self, cx: &mut Context<Self>) {
        if self.motion_sync_running {
            return;
        }
        self.motion_sync_running = true;
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(400)).await;
            let keep = this
                .update(cx, |view, cx| {
                    let offset = view.app_state.prefs.video_offset_ms();
                    // A new offset can be smaller than the drift tolerance below.
                    let moved = offset != view.video_offset_ms;
                    let keep = {
                        let slot = view.motion_video.borrow();
                        match slot.as_ref() {
                            None => false,
                            Some(surface) => {
                                let pos = surface.position();
                                if pos.is_some() && !view.motion_has_frames {
                                    view.motion_has_frames = true;
                                    cx.notify();
                                }
                                if view.motion_is_music_video {
                                    let snap = view.app_state.playback.snapshot();
                                    surface.set_paused(!snap.is_playing);
                                    let target = Duration::from_millis(
                                        snap.position_ms.saturating_add_signed(offset),
                                    );
                                    if let Some(p) = pos {
                                        let drift = (p.as_secs_f64() - target.as_secs_f64()).abs();
                                        if snap.is_playing && (moved || drift > 0.55)
                                        {
                                            surface.seek(target);
                                            view.video_offset_ms = offset;
                                        }
                                    }
                                    true
                                } else {
                                    !view.motion_has_frames
                                }
                            }
                        }
                    };
                    if !keep {
                        view.motion_sync_running = false;
                    }
                    keep
                })
                .unwrap_or(false);
            if !keep {
                break;
            }
        })
        .detach();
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
        (self.app_state.prefs.canvas_enabled() || self.app_state.prefs.music_video_enabled())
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
        let want_video = self.app_state.prefs.music_video_enabled();
        let want_canvas = self.app_state.prefs.canvas_enabled();
        // Toggling Motion/Video re-runs the lookup for the same track.
        let id = format!("{}|{want_video}|{want_canvas}", track.media_id());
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
            let found = resolve_motion(state, track, want_video)
                .await
                .filter(|m| !m.looping || want_canvas);
            let _ = this.update(cx, |view, cx| {
                if view.motion_seq == seq {
                    view.motion_is_music_video = found.as_ref().is_some_and(|m| !m.looping);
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
        let music_video = self.motion_is_music_video;
        if let (true, Some((url, headers))) = (motion_on, self.motion_source.clone()) {
            {
                let mut video = slot.borrow_mut();
                if video.is_none() {
                    *video = window_hwnd(window).and_then(|hwnd| VideoSurface::new(hwnd, false));
                    if let Some(surface) = video.as_ref() {
                        surface.set_cover(true);
                    }
                }
                if let Some(surface) = video.as_mut() {
                    // A music video opens at the song's position; the sync
                    // loop keeps it there.
                    let start = music_video.then(|| {
                        let offset = self.app_state.prefs.video_offset_ms();
                        self.video_offset_ms = offset;
                        let position = self.app_state.playback.snapshot().position_ms;
                        Duration::from_millis(position.saturating_add_signed(offset))
                    });
                    surface.play(&url, &headers, start, !music_video);
                }
            }
            self.ensure_motion_sync(cx);
        }
        let video_live = slot.borrow().is_some() && self.motion_has_frames;
        let hole = Rc::clone(&self.video_hole);
        // Keeps the native video on its slot and publishes the clear rect.
        let video_slot = move |slot: Rc<RefCell<Option<VideoSurface>>>| {
            let hole = Rc::clone(&hole);
            canvas(
                move |bounds, window, _cx| {
                    if let Some(surface) = slot.borrow_mut().as_mut() {
                        surface.set_bounds(bounds, window.scale_factor(), 0.0);
                        if *hole.borrow() != Some(bounds) {
                            *hole.borrow_mut() = Some(bounds);
                            // The shell painted this frame already: redraw it
                            // next frame with the hole left clear.
                            window.on_next_frame(|window, _| window.refresh());
                        }
                    }
                },
                |_, _, _, _| {},
            )
            .size_full()
        };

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

        let wide = image.as_ref().is_some_and(|image| {
            let size = image.size(0);
            size.width.0 as f32 > size.height.0 as f32 * 1.2
        });

        // Fade the art into the stage instead of a hard edge (no mask support).
        // The stage takes the cover's own tone, so the fade has no visible edge.
        let tint = self.ambient_tint();
        let stage_bg = if theme.is_light() {
            lerp_rgba(theme.bg_base, tint.light, 0.45)
        } else {
            lerp_rgba(theme.bg_base, tint.dark_muted, 0.55)
        };
        let fade_to = with_alpha(stage_bg, 1.0);
        let fade_from = with_alpha(stage_bg, 0.0);
        let art_layer = div()
            .absolute()
            .top_0()
            .bottom_0()
            .left_0()
            .w(px(cover_w))
            .overflow_hidden()
            .when(!music_video, |el| el.child(video_slot(Rc::clone(&slot))))
            .when(!video_live, |el| {
                el.child(match image {
                    Some(image) if wide => {
                        // A 16:9 video frame filling a tall stage would lose
                        // half its picture, so it is shown whole, as a tile.
                        let edge = (cover_w * 0.72).min(vh * 0.62);
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                div()
                                    .size(px(edge))
                                    .rounded(px(18.0))
                                    .shadow(theme.shadow_artwork())
                                    .child(
                                        img(image)
                                            .size_full()
                                            .rounded(px(18.0))
                                            .object_fit(ObjectFit::Fill),
                                    ),
                            )
                            .into_any_element()
                    }
                    Some(image) => img(image)
                        .absolute()
                        .inset_0()
                        .size_full()
                        .object_fit(ObjectFit::Cover)
                        .into_any_element(),
                    None => div()
                        .absolute()
                        .inset_0()
                        .bg(theme.bg_elevated)
                        .into_any_element(),
                })
            })
            .when(video_live || !wide, |el| {
                el.child(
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
            });

        // A live video sits behind the window, so nothing may cover its hole.
        let mut stage = div()
            .relative()
            .size_full()
            .overflow_hidden()
            .when(!video_live, |el| el.bg(fade_to));
        stage = if music_video {
            // Reference: the music video fills the stage, cover-fit, with a
            // left-to-right scrim so the lyrics stay legible over it.
            stage
                .child(div().absolute().inset_0().child(video_slot(Rc::clone(&slot))))
                .when(!video_live, |el| el.child(art_layer))
                .when(video_live && show_lyrics, |el| {
                    el.child(div().absolute().inset_0().bg(linear_gradient(
                        90.0,
                        linear_color_stop(gpui::rgba(0x00000000), 0.36),
                        linear_color_stop(gpui::rgba(0x0000008f), 1.0),
                    )))
                })
        } else {
            stage.child(art_layer)
        };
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

    fn effective_lyrics_available(&self) -> bool {
        let Some(ref l) = self.lyrics else {
            return false;
        };
        !l.is_instrumental && (!l.lines.is_empty() || !l.plain_lyrics.trim().is_empty())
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

        // .np-quick-btn: 32px, 10px radius, 12% edge, 6% fill; accent when on.
        // .np-more-btn is the same, round, 14%/8%.
        let ink = theme.text_primary;
        let quick_btn =
            |id: &'static str,
             icon: WaveIcon,
             tip: &'static str,
             active: bool,
             round: bool,
             on_click: Box<dyn Fn(&mut Self, &mut Window, &mut Context<Self>)>| {
                let fg = if active { theme.accent } else { theme.text_secondary };
                div()
                    .id(id)
                    .size(px(32.0))
                    .rounded(px(if round { 16.0 } else { 10.0 }))
                    .border_1()
                    .border_color(if active {
                        with_alpha(theme.accent, 0.45)
                    } else {
                        with_alpha(ink, if round { 0.14 } else { 0.12 })
                    })
                    .bg(if active {
                        with_alpha(theme.accent, 0.16)
                    } else {
                        with_alpha(ink, if round { 0.08 } else { 0.06 })
                    })
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(with_alpha(ink, if round { 0.16 } else { 0.12 })))
                    .tooltip(move |w, cx| Tooltip::new(tip).build(w, cx))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, w, cx| {
                            cx.stop_propagation();
                            on_click(this, w, cx);
                        }),
                    )
                    .child(icon_box(theme.icon(icon), IconSize::Sm, fg))
            };
        let video_found = self.motion_is_music_video && self.motion_source.is_some();
        let video_on = self.app_state.prefs.music_video_enabled();
        let fullscreen = window.is_fullscreen();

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
                    .child(icon_box_px(
                        theme.icon(WaveIcon::Headphones),
                        17.0,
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
                    .when(video_found, |el| {
                        el.child(quick_btn(
                            "np-video-btn",
                            WaveIcon::Video,
                            if video_on { "Switch to cover art" } else { "Watch music video" },
                            video_on,
                            false,
                            Box::new(|this, _, cx| {
                                let next = !this.app_state.prefs.music_video_enabled();
                                this.app_state.prefs.set_music_video_enabled(next);
                                cx.notify();
                            }),
                        ))
                    })
                    .child(quick_btn(
                        "np-fullscreen-btn",
                        if fullscreen { WaveIcon::MiniContract } else { WaveIcon::Expand },
                        if fullscreen { "Exit fullscreen (F11)" } else { "Fullscreen (F11)" },
                        fullscreen,
                        false,
                        Box::new(|this, window, cx| {
                            window.toggle_fullscreen();
                            this.on_fullscreen_changed(cx);
                            cx.notify();
                        }),
                    ))
                    .child(
                        div()
                            .relative()
                            .child(quick_btn(
                                "np-overflow-btn",
                                WaveIcon::More,
                                "More options",
                                false,
                                true,
                                Box::new(|this, _, cx| {
                                    this.overflow_open = !this.overflow_open;
                                    this.np_submenu = None;
                                    this.menu_seq = this.menu_seq.wrapping_add(1);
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

    /// Reference overflow menu: offset stepper, rows that open a cascading
    /// submenu to the left, Lyrics/Motion/Video tiles, video quality, and the
    /// style switcher.
    fn render_overflow_menu(&self, _track: &TrackSummary, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let prefs = &self.app_state.prefs;
        let ink = theme.text_primary;
        let wash = |a: f32| with_alpha(ink, a);
        let accent = theme.accent;
        let glass = theme.glass(GlassElevation::Popover);

        let offset_ms = self.karaoke.read(cx).current_offset_ms();
        let offset_step = theme.schema.karaoke.sync_offset_step_ms.max(1);
        let (source_label, provider, romanized) = {
            let k = self.karaoke.read(cx);
            (k.source_label(), k.effective_provider_id(), k.show_romanized())
        };
        let provider_custom = provider.id() != "auto";
        let translation = prefs.lyrics_translation_lang();
        let translation_label = LYRICS_TRANSLATION_OPTIONS
            .iter()
            .find(|(id, _)| *id == translation)
            .map_or("Off", |(_, l)| *l);
        let scale = prefs.lyrics_text_scale();
        let scale_idx = LYRICS_TEXT_SCALES
            .iter()
            .enumerate()
            .min_by(|a, b| (a.1 .0 - scale).abs().total_cmp(&(b.1 .0 - scale).abs()))
            .map_or(0, |(i, _)| i);
        let animation = prefs.lyrics_animation();
        let animation_label = LYRICS_ANIMATION_OPTIONS
            .iter()
            .find(|(id, _)| *id == animation)
            .map_or("Default", |(_, l)| *l);
        let quality = prefs.video_quality();
        let canvas_on = prefs.canvas_enabled();
        let video_on = prefs.music_video_enabled();
        let video_found = self.motion_is_music_video && self.motion_source.is_some();
        let sub = self.np_submenu;

        // .lw-menu-sep: 1px, 5px margins, 10% ink.
        let sep = || div().h(px(1.0)).my(px(5.0)).bg(wash(0.10));
        let close_sub = cx.listener(|this, hovered: &bool, _, cx| {
            if *hovered && this.np_submenu.is_some() {
                this.np_submenu = None;
                cx.notify();
            }
        });

        // .lw-menu-row: 32px min, 6/10/6/12 padding, 10px gap, 10px radius, 14px.
        let row = |id: &'static str,
                   icon: WaveIcon,
                   label: &'static str,
                   value: String,
                   on: bool,
                   key: NpSubmenu,
                   cx: &mut Context<Self>| {
            let open = sub == Some(key);
            div()
                .id(id)
                .min_h(px(32.0))
                .pt(px(6.0))
                .pr(px(10.0))
                .pb(px(6.0))
                .pl(px(12.0))
                .rounded(px(10.0))
                .flex()
                .items_center()
                .gap(px(10.0))
                .text_size(px(14.0))
                .text_color(ink)
                .cursor_pointer()
                .when(open, |el| el.bg(theme.surface_hover))
                .hover(|s| s.bg(theme.surface_hover))
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    if *hovered && this.np_submenu != Some(key) {
                        this.np_submenu = Some(key);
                        cx.notify();
                    }
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.np_submenu = if this.np_submenu == Some(key) { None } else { Some(key) };
                        cx.notify();
                    }),
                )
                .child(icon_box(
                    theme.icon(icon),
                    IconSize::Sm,
                    if on { accent } else { theme.text_secondary },
                ))
                .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(label))
                .child(
                    div()
                        .max_w(px(116.0))
                        .truncate()
                        .text_size(px(12.0))
                        .when(on, |el| el.font_weight(FontWeight::SEMIBOLD))
                        .text_color(if on { accent } else { theme.text_tertiary })
                        .child(value),
                )
                .child(icon_box(theme.icon(WaveIcon::ChevronRight), IconSize::Xs, theme.text_tertiary))
        };

        // Submenu option: check column + label; applies and closes the menu.
        let option = |id: SharedString,
                      label: String,
                      checked: bool,
                      on_pick: Rc<dyn Fn(&mut Self, &mut Context<Self>)>,
                      cx: &mut Context<Self>| {
            div()
                .id(id)
                .min_h(px(32.0))
                .py(px(6.0))
                .pr(px(10.0))
                .pl(px(12.0))
                .rounded(px(10.0))
                .flex()
                .items_center()
                .gap(px(10.0))
                .text_size(px(14.0))
                .text_color(ink)
                .cursor_pointer()
                .hover(|s| s.bg(theme.surface_hover))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        on_pick(this, cx);
                        this.np_submenu = None;
                        this.overflow_open = false;
                        cx.notify();
                    }),
                )
                .child(div().w(px(13.0)).flex_shrink_0().flex().justify_center().when(checked, |el| {
                    el.child(icon_box(theme.icon(WaveIcon::Check), IconSize::Xs, accent))
                }))
                .child(div().flex_1().min_w_0().truncate().child(label))
                .into_any_element()
        };
        // Cascading panel: hangs off the left edge of its row, 10px gap.
        let panel = |width: f32, items: Vec<AnyElement>| {
            div()
                .absolute()
                .top(px(-4.0))
                .right(relative(1.0))
                .pr(px(10.0))
                .w(px(width + 10.0))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .id("np-submenu")
                        .occlude()
                        .max_h(px(352.0))
                        .scroll_y("np-submenu")
                        .p(px(4.0))
                        .rounded(px(glass.radius))
                        .bg(glass.fill)
                        .border_1()
                        .border_color(glass.border)
                        .shadow_xl()
                        .children(items),
                )
        };
        let with_sub = |row: Stateful<Div>, key: NpSubmenu, width: f32, items: &dyn Fn(&mut Context<Self>) -> Vec<AnyElement>, cx: &mut Context<Self>| {
            let open = sub == Some(key);
            div()
                .relative()
                .child(row)
                .when(open, |el| el.child(panel(width, items(cx))))
        };

        // Rows
        let source_row = row("np-row-source", WaveIcon::Lyrics, "Lyrics source", source_label, provider_custom, NpSubmenu::Source, cx);
        let source = with_sub(source_row, NpSubmenu::Source, 240.0, &|cx| {
            let mut items: Vec<AnyElement> = lastwave_core::integrations::lyrics::lyrics_providers::LyricsProviderId::ALL
                .iter()
                .map(|p| {
                    let p = *p;
                    option(
                        SharedString::from(format!("np-src-{}", p.id())),
                        p.title().to_string(),
                        p == provider,
                        Rc::new(move |this: &mut Self, cx| {
                            let _ = this.karaoke.update(cx, |k, cx| k.refetch_with_provider(p, cx));
                        }),
                        cx,
                    )
                })
                .collect();
            items.push(sep().into_any_element());
            items.push(
                div()
                    .id("np-src-next")
                    .min_h(px(32.0))
                    .py(px(6.0))
                    .px(px(12.0))
                    .rounded(px(10.0))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .text_size(px(14.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.surface_hover))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            let _ = this.karaoke.update(cx, |k, cx| k.cycle_provider(cx));
                            this.np_submenu = None;
                            this.overflow_open = false;
                            cx.notify();
                        }),
                    )
                    .child(icon_box(theme.icon(WaveIcon::Refresh), IconSize::Xs, theme.text_secondary))
                    .child("Try another source")
                    .into_any_element(),
            );
            items
        }, cx);

        let roman_row = row("np-row-roman", WaveIcon::ReadingMode, "Romanisation", if romanized { "On" } else { "Off" }.to_string(), romanized, NpSubmenu::Romanisation, cx);
        let roman = with_sub(roman_row, NpSubmenu::Romanisation, 184.0, &|cx| {
            [(false, "Off"), (true, "On")]
                .into_iter()
                .map(|(v, l)| {
                    option(
                        SharedString::from(format!("np-roman-{l}")),
                        l.to_string(),
                        romanized == v,
                        Rc::new(move |this: &mut Self, cx| {
                            let _ = this.karaoke.update(cx, |k, cx| k.set_romanized(v, cx));
                        }),
                        cx,
                    )
                })
                .collect()
        }, cx);

        let trans_row = row("np-row-trans", WaveIcon::LocaleLanguage, "Translation", translation_label.to_string(), translation != "off", NpSubmenu::Translation, cx);
        let trans = with_sub(trans_row, NpSubmenu::Translation, 200.0, &|cx| {
            LYRICS_TRANSLATION_OPTIONS
                .iter()
                .map(|(id, l)| {
                    let id = *id;
                    option(
                        SharedString::from(format!("np-trans-{id}")),
                        l.to_string(),
                        translation == id,
                        Rc::new(move |this: &mut Self, cx| {
                            let _ = this.karaoke.update(cx, |k, cx| k.set_translation_lang(id, cx));
                        }),
                        cx,
                    )
                })
                .collect()
        }, cx);

        let size_row = row("np-row-size", WaveIcon::FontSize, "Text size", LYRICS_TEXT_SCALES[scale_idx].1.to_string(), false, NpSubmenu::TextSize, cx);
        let size = with_sub(size_row, NpSubmenu::TextSize, 184.0, &|cx| {
            LYRICS_TEXT_SCALES
                .iter()
                .enumerate()
                .map(|(i, (_, l))| {
                    option(
                        SharedString::from(format!("np-size-{i}")),
                        l.to_string(),
                        i == scale_idx,
                        Rc::new(move |this: &mut Self, cx| {
                            let _ = this.karaoke.update(cx, |k, cx| k.set_text_scale_index(i, cx));
                        }),
                        cx,
                    )
                })
                .collect()
        }, cx);

        let anim_row = row("np-row-anim", WaveIcon::Brush, "Animation style", animation_label.to_string(), false, NpSubmenu::Animation, cx);
        let anim = with_sub(anim_row, NpSubmenu::Animation, 220.0, &|cx| {
            LYRICS_ANIMATION_OPTIONS
                .iter()
                .map(|(id, l)| {
                    let id = *id;
                    option(
                        SharedString::from(format!("np-anim-{id}")),
                        l.to_string(),
                        animation == id,
                        Rc::new(move |this: &mut Self, cx| {
                            let _ = this.karaoke.update(cx, |k, cx| k.set_animation(id, cx));
                        }),
                        cx,
                    )
                })
                .collect()
        }, cx);

        let vq_row = row("np-row-vq", WaveIcon::Gauge, "Video quality", video_quality_label(quality), quality != 0, NpSubmenu::VideoQuality, cx);
        let vq = with_sub(vq_row, NpSubmenu::VideoQuality, 224.0, &|cx| {
            VIDEO_QUALITIES
                .iter()
                .map(|q| {
                    let q = *q;
                    option(
                        SharedString::from(format!("np-vq-{q}")),
                        video_quality_label(q),
                        quality == q,
                        Rc::new(move |this: &mut Self, cx| {
                            this.app_state.prefs.set_video_quality(q);
                            // Re-resolve so the new cap picks its stream.
                            this.suspend_motion();
                            this.motion_track_id = None;
                            this.motion_source = None;
                            cx.notify();
                        }),
                        cx,
                    )
                })
                .collect()
        }, cx);

        // .np-tile: 48px, 10px radius, icon over a 10.5px label; accent when on.
        let tile = |id: &'static str,
                    icon: WaveIcon,
                    label: &'static str,
                    on: bool,
                    disabled: bool,
                    tip: &'static str,
                    on_click: Rc<dyn Fn(&mut Self, &mut Context<Self>)>,
                    cx: &mut Context<Self>| {
            let fg = if on { accent } else { theme.text_secondary };
            div()
                .id(id)
                .flex_1()
                .min_w_0()
                .h(px(48.0))
                .rounded(px(10.0))
                .border_1()
                .border_color(if on { with_alpha(accent, 0.45) } else { with_alpha(ink, 0.0) })
                .bg(if on { with_alpha(accent, 0.16) } else { wash(0.05) })
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(3.0))
                .text_size(px(10.5))
                .font_weight(if on { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                .text_color(fg)
                .when(disabled, |el| el.opacity(0.45))
                .when(!disabled, |el| {
                    el.cursor_pointer()
                        .hover(|s| s.bg(wash(0.10)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                on_click(this, cx);
                                cx.notify();
                            }),
                        )
                })
                .tooltip(move |w, cx| Tooltip::new(tip).build(w, cx))
                .child(icon_box(theme.icon(icon), IconSize::Sm, fg))
                .child(div().max_w_full().truncate().child(label))
        };
        let video_missing = video_on
            && self.motion_track_id.is_some()
            && self.motion_source.is_some()
            && !self.motion_is_music_video;
        let tiles = div()
            .id("np-tiles")
            .flex()
            .gap(px(4.0))
            .pt(px(2.0))
            .px(px(6.0))
            .pb(px(4.0))
            .on_hover(close_sub)
            .child(tile(
                "np-tile-lyrics",
                WaveIcon::Lyrics,
                "Lyrics",
                self.lyrics_visible,
                false,
                if self.lyrics_visible { "Hide lyrics" } else { "Show lyrics" },
                Rc::new(|this: &mut Self, cx| this.toggle_lyrics(cx)),
                cx,
            ))
            .child(tile(
                "np-tile-motion",
                WaveIcon::Star,
                "Motion",
                canvas_on,
                false,
                if canvas_on { "Animated artwork: on" } else { "Animated artwork: off" },
                Rc::new(|this: &mut Self, _| {
                    let next = !this.app_state.prefs.canvas_enabled();
                    this.app_state.prefs.set_canvas_enabled(next);
                }),
                cx,
            ))
            .child(tile(
                "np-tile-video",
                WaveIcon::Video,
                "Video",
                video_on && (video_found || !video_missing),
                video_missing,
                if video_missing { "Music video: not found" } else if video_on { "Music video: on" } else { "Music video: off" },
                Rc::new(|this: &mut Self, _| {
                    let next = !this.app_state.prefs.music_video_enabled();
                    this.app_state.prefs.set_music_video_enabled(next);
                }),
                cx,
            ));

        // Style switcher: 3 segments in an 8px track; selected gets an accent edge.
        let styles = div()
            .id("np-styles")
            .px(px(10.0))
            .pt(px(2.0))
            .pb(px(6.0))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if *hovered && this.np_submenu.is_some() {
                    this.np_submenu = None;
                    cx.notify();
                }
            }))
            .child(
                div()
                    .flex()
                    .gap(px(2.0))
                    .p(px(3.0))
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(wash(0.10))
                    .bg(wash(0.08))
                    .children(
                        [
                            (NowPlayingStyle::FullBleed, "Full Bleed"),
                            (NowPlayingStyle::Minimal, "Minimal"),
                            (NowPlayingStyle::Standard, "Old"),
                        ]
                        .into_iter()
                        .map(|(st, label)| {
                            let selected = self.style == st;
                            div()
                                .id(SharedString::from(format!("np-style-{label}")))
                                .flex_1()
                                .py(px(6.0))
                                .rounded(px(6.0))
                                .border_1()
                                .border_color(if selected { with_alpha(accent, 0.5) } else { with_alpha(ink, 0.0) })
                                .when(selected, |el| el.bg(wash(0.16)))
                                .text_center()
                                .text_size(px(11.5))
                                .font_weight(if selected { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                                .text_color(if selected { ink } else { theme.text_secondary })
                                .cursor_pointer()
                                .when(!selected, |el| el.hover(|s| s.text_color(ink)))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.set_style(st, cx);
                                    }),
                                )
                                .child(label)
                        }),
                    ),
            );

        // Offset stepper: 24px buttons in a 10px-radius pill.
        let step_btn = |id: &'static str, icon: WaveIcon, tip: &'static str, cx: &mut Context<Self>, f: Rc<dyn Fn(&mut Self, &mut Context<Self>)>| {
            div()
                .id(id)
                .size(px(24.0))
                .rounded(px(7.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|s| s.bg(theme.surface_hover))
                .tooltip(move |w, cx| Tooltip::new(tip).build(w, cx))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        f(this, cx);
                        cx.notify();
                    }),
                )
                .child(icon_box(theme.icon(icon), IconSize::Xs, theme.text_secondary))
        };
        let offset = div()
            .id("np-offset")
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .px(px(12.0))
            .pt(px(4.0))
            .pb(px(4.0))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if *hovered && this.np_submenu.is_some() {
                    this.np_submenu = None;
                    cx.notify();
                }
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(ink)
                    .child("Lyrics offset"),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .p(px(3.0))
                    .rounded(px(10.0))
                    .border_1()
                    .border_color(wash(0.12))
                    .bg(wash(0.08))
                    .child(step_btn("np-offset-minus", WaveIcon::Remove, "Earlier", cx, Rc::new(move |this: &mut Self, cx| {
                        let _ = this.karaoke.update(cx, |k, cx| k.adjust_offset(-offset_step, cx));
                    })))
                    .child(
                        div()
                            .min_w(px(42.0))
                            .text_center()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if offset_ms != 0 { accent } else { ink })
                            .child(Self::format_offset(offset_ms)),
                    )
                    .child(step_btn("np-offset-plus", WaveIcon::Plus, "Later", cx, Rc::new(move |this: &mut Self, cx| {
                        let _ = this.karaoke.update(cx, |k, cx| k.adjust_offset(offset_step, cx));
                    })))
                    .when(offset_ms != 0, |el| {
                        el.child(step_btn("np-offset-reset", WaveIcon::Clear, "Reset to 0.0s", cx, Rc::new(|this: &mut Self, cx| {
                            let _ = this.karaoke.update(cx, |k, cx| k.reset_offset(cx));
                        })))
                    }),
            );

        let menu = div()
            .id("np-overflow-popover")
            .occlude()
            .absolute()
            .top(px(40.0))
            .right_0()
            .w(px(300.0))
            .p(px(4.0))
            .rounded(px(glass.radius))
            .bg(glass.fill)
            .border_1()
            .border_color(glass.border)
            .shadow_xl()
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(offset)
            .child(sep())
            .child(source)
            .child(roman)
            .child(trans)
            .child(size)
            .child(anim)
            .child(sep())
            .child(tiles)
            .child(vq)
            .child(sep())
            .child(styles);
        crate::components::context_menu::menu_enter(menu, ("np-menu-open", self.menu_seq as usize), px(40.0))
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

    fn render_empty_state(&self, viewport_w: f32, cx: &mut Context<Self>) -> AnyElement {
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
                    .child(icon_box_px(
                        theme.icon(WaveIcon::Music),
                        32.0,
                        theme.accent,
                    )),
            )
            .child(
                div()
                    // clamp(29px, 4vw, 46px)
                    .text_size(px((viewport_w * 0.04).clamp(29.0, 46.0)))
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
                    .child(icon_box_px(
                        theme.icon(WaveIcon::Search),
                        16.0,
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
        if self.ambient_enabled && self.player.is_playing {
            // Slow ambient drift; it stops itself on pause.
            self.ensure_ambient_motion(cx);
        }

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
                .child(self.render_empty_state(
                    f32::from(window.viewport_size().width),
                    cx,
                ))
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
            let palette = self.ambient_tint();
            // Dark stages use a readable vivid accent; light stages stay airy
            // (the reference lightens the aura instead of deepening it).
            let accent = if theme.is_light() {
                palette.light
            } else {
                crate::components::palette::accent_from_palette(&palette)
                    .unwrap_or(palette.vibrant)
            };
            // The cover itself, blurred at decode time, is the base of the
            // stage; the painted colour pools then drift over it.
            let cover = track
                .artwork_url
                .as_deref()
                .map(str::trim)
                .filter(|u| !u.is_empty())
                .and_then(|url| {
                    self.artwork.update(cx, |cache, cx| {
                        cache.get_or_load(url, crate::components::artwork::BACKDROP_EDGE, cx)
                    })
                });
            let noise = self.artwork.update(cx, |cache, _| cache.noise_texture());
            let mut stage = div().absolute().inset_0().overflow_hidden();
            if let Some(image) = cover {
                stage = stage
                    .child(
                        img(image)
                            .absolute()
                            .inset_0()
                            .size_full()
                            .object_fit(ObjectFit::Cover),
                    )
                    .child(div().absolute().inset_0().bg(if theme.is_light() {
                        with_alpha(theme.bg_base, 0.55)
                    } else {
                        with_alpha(gpui::rgb(0x000000).into(), 0.30)
                    }));
            }
            stage = stage
                .child(ambient_backdrop(
                    theme,
                    accent,
                    palette.light,
                    palette.dark_muted,
                    1.0,
                    self.ambient_phase,
                ))
                // Glass-style diagonal sheen, so the stage reads lit rather
                // than as a flat fill.
                .child(div().absolute().inset_0().bg(gpui::linear_gradient(
                    135.0,
                    gpui::linear_color_stop(with_alpha(gpui::rgb(0xffffff).into(), 0.04), 0.0),
                    gpui::linear_color_stop(with_alpha(gpui::rgb(0xffffff).into(), 0.0), 0.55),
                )))
                // Fine grain against banding in the slow gradients.
                .child(crate::components::painter::tiled_image(noise, 128.0).opacity(0.03));
            Some(stage.into_any_element())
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
                        .child(
                            div()
                                .rounded(px(18.0))
                                .shadow(theme.shadow_artwork())
                                .child(art),
                        )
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

        let hole_open = self.video_hole().is_some();
        let immersive_dock = if window.is_fullscreen() && !self.controls_idle {
            Some(self.render_immersive_dock(&track, window, cx))
        } else {
            None
        };
        div()
            .id("now-playing-root")
            .relative()
            .size_full()
            .overflow_hidden()
            .when(!hole_open, |el| el.bg(theme.bg_base))
            .flex()
            .flex_col()
            .on_mouse_move(cx.listener(|this, _, window, cx| {
                this.ping_controls(window, cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.ping_controls(window, cx);
                    if this.overflow_open {
                        this.overflow_open = false;
                        cx.notify();
                    }
                }),
            )
            .when(!hole_open, |el| el.when_some(ambient_layer, |el, layer| el.child(layer)))
            .when(self.style == NowPlayingStyle::Standard && !self.controls_idle, |el| {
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
            .when(self.style != NowPlayingStyle::Standard && !self.controls_idle, |el| {
                el.child(self.render_header(&track, true, window, cx))
            })
            .when_some(immersive_dock, |el, dock| el.child(dock))
            .into_any_element()
    }
}
