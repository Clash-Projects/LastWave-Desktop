use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    div, prelude::*, px, AnyElement, Context, Entity, FontWeight, MouseButton, SharedString, Window,
};
use gpui_component::tooltip::Tooltip;
use lastwave_core::{
    models::{lyrics_models::LyricsResult, stream_models::RepeatMode},
    state::AppState,
};

use crate::{
    components::{
        artwork::{artwork_tile, ArtworkCache},
        slider::{WaveSlider, WaveSliderState},
    },
    state::{format_ms, AppHandle, PlayerUiState, ToastSeverity, TrackSummary},
    theme::{icon_box, AppTheme, IconSize, WaveIcon},
};

const MINI_STYLES: [(&str, &str); 5] = [
    ("classic", "Classic"),
    ("compact", "Compact"),
    ("card", "Card"),
    ("ambient", "Ambient"),
    ("lyrics", "Lyrics"),
];

/// Compact mini player view (1:1 port of `src/ui/mini_player`), supporting all 5 `MiniPlayerStyle` modes.
pub struct MiniPlayerView {
    pub theme: AppTheme,
    pub app_state: Arc<AppState>,
    pub app_handle: AppHandle,
    pub artwork: Entity<ArtworkCache>,
    pub player: PlayerUiState,
    pub lyrics: Option<LyricsResult>,
    seek_slider: Entity<WaveSliderState>,
    seek_preview_ms: Option<u64>,
    display_position_ms: u64,
    last_synced_pos_ms: u64,
    last_synced_dur_ms: u64,
    last_synced_track_id: Option<String>,
    last_tick_at: Option<Instant>,
    interpolation_active: bool,
    seek_grace_until: Option<Instant>,
}

impl MiniPlayerView {
    pub fn new(
        theme: AppTheme,
        app_state: Arc<AppState>,
        app_handle: AppHandle,
        artwork: Entity<ArtworkCache>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial = app_state.playback.snapshot();
        let player = PlayerUiState::from_snapshot(&initial);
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

        let mut view = Self {
            theme,
            app_state,
            app_handle,
            artwork,
            display_position_ms: player.position_ms,
            last_synced_pos_ms: player.position_ms,
            last_synced_dur_ms: player.duration_ms,
            last_synced_track_id: player.current_track.as_ref().map(|t| t.id.clone()),
            player,
            lyrics: None,
            seek_slider,
            seek_preview_ms: None,
            last_tick_at: Some(Instant::now()),
            interpolation_active: false,
            seek_grace_until: None,
        };
        if view.player.is_playing
            && !view.player.is_buffering
            && view.player.current_track.is_some()
        {
            view.ensure_interpolation_loop(cx);
        }
        view
    }

    fn sync_from_player_state(&mut self, cx: &mut Context<Self>) {
        let cur_tid = self.player.current_track.as_ref().map(|t| t.id.clone());
        let track_changed = cur_tid != self.last_synced_track_id;
        let pos_changed = self.player.position_ms != self.last_synced_pos_ms;
        let dur_changed = self.player.duration_ms != self.last_synced_dur_ms;

        if track_changed {
            self.last_synced_track_id = cur_tid;
            self.seek_preview_ms = None;
            // Lyrics belong to the previous track until the bridge resolves new ones.
            self.lyrics = None;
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
        if self.player.is_playing
            && !self.player.is_buffering
            && self.player.current_track.is_some()
        {
            self.ensure_interpolation_loop(cx);
        }
    }

    fn ensure_interpolation_loop(&mut self, cx: &mut Context<Self>) {
        if self.interpolation_active {
            return;
        }
        self.interpolation_active = true;
        cx.spawn(async move |this, cx| loop {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let keep = this
                .update(cx, |v, cx| {
                    let active = v.player.is_playing
                        && !v.player.is_buffering
                        && v.player.current_track.is_some();
                    if !active {
                        v.interpolation_active = false;
                        return false;
                    }
                    if v.seek_preview_ms.is_some() {
                        v.last_tick_at = Some(Instant::now());
                        return true;
                    }
                    let now = Instant::now();
                    let elapsed_ms = v
                        .last_tick_at
                        .map(|t| now.duration_since(t).as_millis() as u64)
                        .unwrap_or(0);
                    v.last_tick_at = Some(now);
                    let rate = if v.player.speed > 0.0 {
                        v.player.speed
                    } else {
                        1.0
                    };
                    let delta = ((elapsed_ms as f64) * rate).round() as u64;
                    let dur = v.player.duration_ms;
                    let next_ms = if dur > 0 {
                        v.display_position_ms.saturating_add(delta).min(dur)
                    } else {
                        v.display_position_ms.saturating_add(delta)
                    };
                    if next_ms != v.display_position_ms {
                        v.display_position_ms = next_ms;
                        let _ = v.seek_slider.update(cx, |s, cx| {
                            s.set_value_external(next_ms as f32 / 1000.0, cx);
                        });
                        cx.notify();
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

    fn resolve_active_and_next_lyric(
        &self,
        track_id: &str,
        pos_ms: u64,
    ) -> (String, Option<String>) {
        let Some(ref lyrics) = self.lyrics else {
            return ("♪".to_string(), None);
        };
        if lyrics.is_instrumental {
            return ("♪ Instrumental".to_string(), None);
        }
        if !lyrics.is_synced || lyrics.lines.is_empty() {
            let first = lyrics
                .plain_lyrics
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .unwrap_or("♪")
                .to_string();
            return (first, None);
        }
        let offset_ms = self.app_state.prefs.get_lyrics_offset(track_id);
        let adjusted = (pos_ms as i64 - offset_ms).max(0);
        let mut active_idx: Option<usize> = None;
        for (idx, line) in lyrics.lines.iter().enumerate() {
            if line.time_ms <= adjusted {
                active_idx = Some(idx);
            } else {
                break;
            }
        }
        let Some(idx) = active_idx else {
            let first_upcoming = lyrics
                .lines
                .first()
                .map(|l| l.text.trim().to_string())
                .filter(|t| !t.is_empty());
            return ("♪".to_string(), first_upcoming);
        };
        let cur_text = lyrics.lines[idx].text.trim();
        let cur = if cur_text.is_empty() {
            "♪".to_string()
        } else {
            cur_text.to_string()
        };
        let next = lyrics
            .lines
            .get(idx + 1)
            .map(|l| l.text.trim().to_string())
            .filter(|t| !t.is_empty());
        (cur, next)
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
        let handle = self.app_handle.clone();
        cx.defer(move |cx| handle.refresh_playlist_views(cx));
        cx.notify();
    }

    fn render_style_pills(&self, active_style: &str, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let hover_bg = theme.surface_hover;
        div()
            .flex()
            .items_center()
            .gap_1()
            .children(
                MINI_STYLES
                    .into_iter()
                    .enumerate()
                    .map(|(idx, (key, label))| {
                        let is_active = active_style == key;
                        div()
                            .id(("mini-style-pill", idx))
                            .px_2()
                            .py_0p5()
                            .rounded_full()
                            .cursor_pointer()
                            .bg(if is_active {
                                theme.accent_soft
                            } else {
                                theme.surface_overlay
                            })
                            .border_1()
                            .border_color(if is_active {
                                theme.accent
                            } else {
                                theme.border
                            })
                            .text_size(px(10.5))
                            .font_weight(if is_active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(if is_active {
                                theme.accent
                            } else {
                                theme.text_secondary
                            })
                            .hover(move |s| s.bg(hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.app_state.prefs.set_mini_player_style(key);
                                    cx.notify();
                                }),
                            )
                            .child(label)
                    }),
            )
            .into_any_element()
    }

    fn render_window_controls(&self, _on_dark: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let fg = theme.text_secondary;
        let hover_bg = theme.surface_hover;

        div()
            .flex()
            .items_center()
            .gap_0p5()
            .child(
                div()
                    .id("mini-win-min")
                    .size(px(26.0))
                    .rounded(px(6.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_xs()
                    .text_color(fg)
                    .hover(move |s| s.bg(hover_bg))
                    .tooltip(|w, cx| Tooltip::new("Minimize").build(w, cx))
                    .on_mouse_down(MouseButton::Left, |_, window, cx| {
                        cx.stop_propagation();
                        window.minimize_window();
                    })
                    .child(icon_box(theme.icon(WaveIcon::ChromeMinimize), IconSize::Xs, fg)),
            )
            .child(
                div()
                    .id("mini-win-expand")
                    .size(px(26.0))
                    .rounded(px(6.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_xs()
                    .text_color(fg)
                    .hover(move |s| s.bg(hover_bg))
                    .tooltip(|w, cx| Tooltip::new("Expand to full window").build(w, cx))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            this.app_handle.toggle_mini_player(window, cx);
                        }),
                    )
                    .child(icon_box(theme.icon(WaveIcon::Expand), IconSize::Xs, fg)),
            )
            .child(
                div()
                    .id("mini-win-close")
                    .size(px(26.0))
                    .rounded(px(6.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_xs()
                    .text_color(fg)
                    .hover(move |s| s.bg(theme.danger).text_color(theme.on_accent))
                    .tooltip(|w, cx| Tooltip::new("Close mini player").build(w, cx))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            this.app_handle.toggle_mini_player(window, cx);
                        }),
                    )
                    .child(icon_box(theme.icon(WaveIcon::Close), IconSize::Xs, fg)),
            )
            .into_any_element()
    }

    fn render_glyph(
        &self,
        id: impl Into<SharedString>,
        icon: String,
        tooltip: &'static str,
        active: bool,
        _on_dark: bool,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let fg = if active {
            theme.accent
        } else {
            theme.text_secondary
        };
        let hover_bg = theme.surface_hover;

        div()
            .id(id.into())
            .size(px(28.0))
            .flex_shrink_0()
            .rounded(px(6.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .text_xs()
            .text_color(fg)
            .when(active, |el| el.bg(theme.accent_soft))
            .hover(move |s| s.bg(hover_bg))
            .tooltip(move |w, cx| Tooltip::new(tooltip).build(w, cx))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    on_click(this, window, cx);
                }),
            )
            .child(icon_box(icon, IconSize::Xs, fg))
            .into_any_element()
    }

    fn render_play_button(
        &self,
        size_px: f32,
        _on_dark: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let bg = theme.accent;
        let fg = theme.on_accent;
        let icon = if self.player.is_buffering {
            "◌".to_string()
        } else if self.player.is_playing {
            theme.icon(WaveIcon::Pause)
        } else {
            theme.icon(WaveIcon::Play)
        };

        div()
            .id("mini-play-pause")
            .size(px(size_px))
            .flex_shrink_0()
            .rounded_full()
            .bg(bg)
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .text_xs()
            .font_weight(FontWeight::BOLD)
            .text_color(fg)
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
            .child(icon_box(icon, IconSize::Xs, fg))
            .into_any_element()
    }

    fn render_transport_cluster(
        &self,
        track: &TrackSummary,
        play_size: f32,
        on_dark: bool,
        include_extras: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_liked = self
            .app_state
            .playlists
            .liked_key_set()
            .contains(&track.queue_key());
        let track_like = track.clone();
        let repeat_icon = self.theme.icon(match self.player.repeat_mode {
            RepeatMode::Off | RepeatMode::All => WaveIcon::Repeat,
            RepeatMode::One => WaveIcon::RepeatOne,
        });
        let repeat_active = self.player.repeat_mode != RepeatMode::Off;

        div()
            .flex()
            .items_center()
            .gap_1()
            .when(include_extras, |el| {
                el.child(self.render_glyph(
                    "mini-shuffle",
                    self.theme.icon(WaveIcon::Shuffle),
                    "Shuffle",
                    self.player.shuffle,
                    on_dark,
                    |this, _, cx| {
                        this.player.shuffle = !this.player.shuffle;
                        let pb = Arc::clone(&this.app_state.playback);
                        tokio::spawn(async move {
                            pb.toggle_shuffle().await;
                        });
                        cx.notify();
                    },
                    cx,
                ))
            })
            .child(self.render_glyph(
                "mini-prev",
                self.theme.icon(WaveIcon::Prev),
                "Previous",
                false,
                on_dark,
                |this, _, _| {
                    let pb = Arc::clone(&this.app_state.playback);
                    tokio::spawn(async move {
                        pb.previous().await;
                    });
                },
                cx,
            ))
            .child(self.render_play_button(play_size, on_dark, cx))
            .child(self.render_glyph(
                "mini-next",
                self.theme.icon(WaveIcon::Next),
                "Next",
                false,
                on_dark,
                |this, _, _| {
                    let pb = Arc::clone(&this.app_state.playback);
                    tokio::spawn(async move {
                        pb.next().await;
                    });
                },
                cx,
            ))
            .when(include_extras, |el| {
                el.child(self.render_glyph(
                    "mini-repeat",
                    repeat_icon,
                    "Cycle repeat",
                    repeat_active,
                    on_dark,
                    |this, _, cx| {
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
                .child(self.render_glyph(
                    "mini-like",
                    self.theme.icon(if is_liked {
                        WaveIcon::HeartFilled
                    } else {
                        WaveIcon::Heart
                    }),
                    if is_liked { "Unlike" } else { "Like" },
                    is_liked,
                    on_dark,
                    move |this, _, cx| this.toggle_like(track_like.clone(), cx),
                    cx,
                ))
            })
            .into_any_element()
    }

    fn render_seekbar(&self, _on_dark: bool) -> AnyElement {
        let theme = &self.theme;
        let effective_pos = self.seek_preview_ms.unwrap_or(self.display_position_ms);
        let dur_ms = self.player.duration_ms;
        let text_col = theme.text_secondary;

        let slider = WaveSlider::horizontal(&self.seek_slider, theme.clone())
            .track_thickness(3.0)
            .thumb_size(10.0)
            .show_thumb_always(true)
            .active_color(theme.text_primary)
            .tooltip(|secs| format_ms((secs.max(0.0) * 1000.0).round() as u64));

        div()
            .w_full()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .w(px(34.0))
                    .text_right()
                    .text_size(px(10.5))
                    .text_color(text_col)
                    .child(format_ms(effective_pos)),
            )
            .child(div().flex_1().min_w_0().child(slider))
            .child(
                div()
                    .w(px(34.0))
                    .text_left()
                    .text_size(px(10.5))
                    .text_color(text_col)
                    .child(if dur_ms > 0 {
                        format_ms(dur_ms)
                    } else {
                        "--:--".to_string()
                    }),
            )
            .into_any_element()
    }

    fn render_slim_progress(&self, height_px: f32) -> AnyElement {
        let effective_pos = self.seek_preview_ms.unwrap_or(self.display_position_ms);
        let pct = if self.player.duration_ms > 0 {
            (effective_pos as f32 / self.player.duration_ms as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        div()
            .w_full()
            .h(px(height_px))
            .bg(self.theme.border)
            .child(div().h_full().w(gpui::relative(pct)).bg(self.theme.accent))
            .into_any_element()
    }
}

impl Render for MiniPlayerView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_from_player_state(cx);

        let style = self.app_state.prefs.mini_player_style();
        let theme = &self.theme;
        let top_bar = div()
            .w_full()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(theme.border)
            .bg(theme.bg_elevated)
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text_primary)
                            .child("Mini Player"),
                    )
                    .child(self.render_style_pills(&style, cx)),
            )
            .child(self.render_window_controls(false, cx));

        let Some(track) = self.player.current_track.clone() else {
            return div()
                .size_full()
                .flex()
                .flex_col()
                .bg(theme.bg_base)
                .child(top_bar)
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap_3()
                        .child(
                            div()
                                .size(px(56.0))
                                .rounded(px(14.0))
                                .bg(theme.surface_overlay)
                                .border_1()
                                .border_color(theme.border)
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_xl()
                                .text_color(theme.text_secondary)
                                .child(icon_box(
                                    theme.icon(WaveIcon::Music),
                                    IconSize::Xl,
                                    theme.text_secondary,
                                )),
                        )
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .child("No track playing"),
                        )
                        .child(
                            div()
                                .id("mini-expand-empty")
                                .px_3()
                                .py_1p5()
                                .rounded(px(8.0))
                                .bg(theme.accent)
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.on_accent)
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, window, cx| {
                                        this.app_handle.toggle_mini_player(window, cx);
                                    }),
                                )
                                .child("Return to Full Player"),
                        ),
                )
                .into_any_element();
        };

        let body: AnyElement = match style.as_str() {
            "compact" => {
                let art = artwork_tile(
                    &self.artwork,
                    track.artwork_url.as_deref(),
                    &track.title,
                    48.0,
                    8.0,
                    theme,
                    cx,
                );
                div()
                    .w(px(380.0))
                    .rounded(px(12.0))
                    .overflow_hidden()
                    .bg(theme.bg_elevated)
                    .border_1()
                    .border_color(theme.border)
                    .shadow_xl()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .px_3()
                            .py_2p5()
                            .flex()
                            .items_center()
                            .gap_2p5()
                            .child(art)
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .truncate()
                                            .text_xs()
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
                            .child(self.render_transport_cluster(&track, 30.0, false, false, cx)),
                    )
                    .child(self.render_slim_progress(2.5))
                    .into_any_element()
            }
            "classic" => {
                let art = artwork_tile(
                    &self.artwork,
                    track.artwork_url.as_deref(),
                    &track.title,
                    56.0,
                    10.0,
                    theme,
                    cx,
                );
                div()
                    .w(px(460.0))
                    .rounded(px(12.0))
                    .overflow_hidden()
                    .bg(theme.bg_elevated)
                    .border_1()
                    .border_color(theme.border)
                    .shadow_xl()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .px_3p5()
                            .py_3()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(art)
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .truncate()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_primary)
                                            .child(track.title.clone()),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_xs()
                                            .text_color(theme.text_secondary)
                                            .child(track.artist.clone()),
                                    ),
                            )
                            .child(self.render_transport_cluster(&track, 34.0, false, true, cx)),
                    )
                    .child(self.render_slim_progress(3.0))
                    .into_any_element()
            }
            "card" => {
                let art = artwork_tile(
                    &self.artwork,
                    track.artwork_url.as_deref(),
                    &track.title,
                    260.0,
                    14.0,
                    theme,
                    cx,
                );
                div()
                    .w(px(300.0))
                    .p_4()
                    .rounded(px(16.0))
                    .bg(theme.bg_elevated)
                    .border_1()
                    .border_color(theme.border)
                    .shadow_xl()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_3()
                    .child(art)
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .truncate()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.text_primary)
                                    .child(track.title.clone()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_xs()
                                    .text_color(theme.text_secondary)
                                    .child(track.artist.clone()),
                            ),
                    )
                    .child(self.render_seekbar(true))
                    .child(self.render_transport_cluster(&track, 36.0, true, true, cx))
                    .into_any_element()
            }
            "ambient" => {
                let art = artwork_tile(
                    &self.artwork,
                    track.artwork_url.as_deref(),
                    &track.title,
                    108.0,
                    12.0,
                    theme,
                    cx,
                );
                div()
                    .w(px(480.0))
                    .p_4()
                    .rounded(px(16.0))
                    .bg(AppTheme::lerp_rgba(theme.bg_elevated, theme.accent, 0.18))
                    .border_1()
                    .border_color(theme.border)
                    .shadow_xl()
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(art)
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .truncate()
                                            .text_base()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(theme.text_primary)
                                            .child(track.title.clone()),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_xs()
                                            .text_color(theme.text_secondary)
                                            .child(track.artist.clone()),
                                    ),
                            )
                            .child(self.render_seekbar(true))
                            .child(self.render_transport_cluster(&track, 34.0, true, true, cx)),
                    )
                    .into_any_element()
            }
            _ => {
                // "lyrics" mode (default)
                let effective_pos = self.seek_preview_ms.unwrap_or(self.display_position_ms);
                let (cur_lyric, next_lyric) =
                    self.resolve_active_and_next_lyric(&track.id, effective_pos);
                let art = artwork_tile(
                    &self.artwork,
                    track.artwork_url.as_deref(),
                    &track.title,
                    112.0,
                    12.0,
                    theme,
                    cx,
                );

                div()
                    .w(px(520.0))
                    .p_4()
                    .rounded(px(16.0))
                    .bg(AppTheme::lerp_rgba(theme.bg_elevated, theme.accent, 0.22))
                    .border_1()
                    .border_color(theme.border)
                    .shadow_xl()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div().flex().items_center().gap_4().child(art).child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap_0p5()
                                        .child(
                                            div()
                                                .truncate()
                                                .text_base()
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(theme.text_primary)
                                                .child(track.title.clone()),
                                        )
                                        .child(
                                            div()
                                                .truncate()
                                                .text_xs()
                                                .text_color(theme.text_secondary)
                                                .child(track.artist.clone()),
                                        ),
                                )
                                .child(self.render_seekbar(true))
                                .child(self.render_transport_cluster(&track, 34.0, true, true, cx)),
                        ),
                    )
                    .child(
                        div()
                            .w_full()
                            .px_3()
                            .py_2()
                            .rounded(px(10.0))
                            .bg(theme.surface_overlay)
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .truncate()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child(cur_lyric),
                            )
                            .when_some(next_lyric, |el, next| {
                                el.child(
                                    div()
                                        .truncate()
                                        .text_xs()
                                        .text_color(theme.text_secondary)
                                        .child(next),
                                )
                            }),
                    )
                    .into_any_element()
            }
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.bg_base)
            .child(top_bar)
            .child(
                div()
                    .flex_1()
                    .p_6()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(body),
            )
            .into_any_element()
    }
}
