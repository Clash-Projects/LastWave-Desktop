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
    theme::{icon_box, with_alpha, AppTheme, IconSize, WaveIcon},
};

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
    /// Style the window bounds were last synced to.
    last_style: Option<String>,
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
            last_style: None,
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

    fn render_window_controls(
        &self,
        id_prefix: &str,
        include_minimize: bool,
        on_dark: bool,
        base_opacity: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut row = div()
            .flex()
            .items_center()
            .gap_0p5()
            .opacity(base_opacity)
            .group_hover("mini-player", |s| s.opacity(1.0))
            .hover(|s| s.opacity(1.0));

        if include_minimize {
            row = row.child(self.render_control_glyph(
                format!("{id_prefix}-min"),
                WaveIcon::ChromeMinimize,
                "Minimize",
                on_dark,
                false,
                cx,
                |_, window, _| window.minimize_window(),
            ));
        }
        row = row
            .child(self.render_control_glyph(
                format!("{id_prefix}-expand"),
                WaveIcon::Expand,
                "Expand to window",
                on_dark,
                false,
                cx,
                |this, window, cx| this.app_handle.toggle_mini_player(window, cx),
            ))
            .child(self.render_control_glyph(
                format!("{id_prefix}-close"),
                WaveIcon::Close,
                "Close mini player",
                on_dark,
                true,
                cx,
                |this, window, cx| this.app_handle.toggle_mini_player(window, cx),
            ));
        row.into_any_element()
    }

    /// 24px window-control glyph (reference `.mini-glyph`).
    fn render_control_glyph(
        &self,
        id: String,
        icon: WaveIcon,
        tooltip: &'static str,
        on_dark: bool,
        danger: bool,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        let theme = &self.theme;
        let white = gpui::rgb(0xffffff);
        let fg = if on_dark {
            with_alpha(white, 0.85)
        } else {
            theme.text_secondary
        };
        let hover_bg = if danger {
            theme.danger
        } else if on_dark {
            with_alpha(white, 0.14)
        } else {
            theme.surface_hover
        };
        let hover_fg = if danger {
            theme.on_accent
        } else if on_dark {
            white
        } else {
            theme.text_primary
        };
        div()
            .id(SharedString::from(id))
            .size(px(24.0))
            .flex_shrink_0()
            .rounded(px(6.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .text_color(fg)
            .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
            .tooltip(move |w, cx| Tooltip::new(tooltip).build(w, cx))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    on_click(this, window, cx);
                }),
            )
            .child(icon_box(theme.icon(icon), IconSize::Xs, fg))
            .into_any_element()
    }

    /// 24px transport glyph (reference `.mini-glyph`).
    fn render_glyph(
        &self,
        id: impl Into<SharedString>,
        icon: String,
        tooltip: &'static str,
        active: bool,
        on_dark: bool,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let white = gpui::rgb(0xffffff);
        let fg = if active {
            theme.accent
        } else if on_dark {
            with_alpha(white, 0.85)
        } else {
            theme.text_secondary
        };
        let hover_bg = if on_dark {
            with_alpha(white, 0.14)
        } else {
            theme.surface_hover
        };

        div()
            .id(id.into())
            .size(px(24.0))
            .flex_shrink_0()
            .rounded(px(6.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .text_size(px(11.5))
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
        on_dark: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let white = gpui::rgb(0xffffff);
        let bg = if on_dark { white } else { theme.accent };
        let fg = if on_dark {
            gpui::rgb(0x000000)
        } else {
            theme.on_accent
        };
        let hover_bg = if on_dark {
            with_alpha(white, 0.9)
        } else {
            AppTheme::lerp_rgba(theme.accent, theme.text_primary, 0.12)
        };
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
            .text_size(px(11.5))
            .font_weight(FontWeight::BOLD)
            .text_color(fg)
            .hover(move |s| s.bg(hover_bg))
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

    fn render_seekbar(&self, on_dark: bool) -> AnyElement {
        let theme = &self.theme;
        let effective_pos = self.seek_preview_ms.unwrap_or(self.display_position_ms);
        let dur_ms = self.player.duration_ms;
        let white = gpui::rgb(0xffffff);
        let text_col = if on_dark {
            with_alpha(white, 0.75)
        } else {
            theme.text_secondary
        };
        let active_col = if on_dark {
            white
        } else {
            theme.text_primary
        };

        let slider = WaveSlider::horizontal(&self.seek_slider, theme.clone())
            .track_thickness(3.0)
            .thumb_size(10.0)
            .show_thumb_always(true)
            .active_color(active_col)
            .tooltip(|secs| format_ms((secs.max(0.0) * 1000.0).round() as u64));

        div()
            .w_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap_1p5()
            .text_size(px(10.0))
            .child(
                div()
                    .flex_shrink_0()
                    .text_color(text_col)
                    .child(format_ms(effective_pos)),
            )
            .child(div().flex_1().min_w_0().child(slider))
            .child(
                div()
                    .flex_shrink_0()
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
            .bg(self.theme.surface_hover)
            .child(div().h_full().w(gpui::relative(pct)).bg(self.theme.accent))
            .into_any_element()
    }

    /// Track artwork that expands the window when clicked (reference behavior).
    fn render_art(
        &self,
        track: &TrackSummary,
        size: f32,
        radius: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .flex_shrink_0()
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.app_handle.toggle_mini_player(window, cx);
                }),
            )
            .child(artwork_tile(
                &self.artwork,
                track.artwork_url.as_deref(),
                &track.title,
                size,
                radius,
                &self.theme,
                cx,
            ))
            .into_any_element()
    }

    /// Title/artist block that expands the window when clicked.
    fn render_track_text(
        &self,
        track: &TrackSummary,
        title_px: f32,
        artist_px: f32,
        on_dark: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let white = gpui::rgb(0xffffff);
        let title_col = if on_dark {
            white
        } else {
            theme.text_primary
        };
        let artist_col = if on_dark {
            with_alpha(white, 0.75)
        } else {
            theme.text_secondary
        };
        div()
            .min_w_0()
            .flex_1()
            .flex()
            .flex_col()
            .gap_0p5()
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.app_handle.toggle_mini_player(window, cx);
                }),
            )
            .child(
                div()
                    .truncate()
                    .text_size(px(title_px))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(title_col)
                    .child(track.title.clone()),
            )
            .child(
                div()
                    .truncate()
                    .text_size(px(artist_px))
                    .text_color(artist_col)
                    .child(track.artist.clone()),
            )
            .into_any_element()
    }

    /// Pre-blurred cover backdrop plus the reference shade layers.
    fn render_cover_backdrop(&self, track: &TrackSummary, cx: &mut Context<Self>) -> AnyElement {
        let fill = || div().absolute().top_0().left_0().right_0().bottom_0();
        let image = track
            .artwork_url
            .as_deref()
            .filter(|u| !u.trim().is_empty())
            .and_then(|url| {
                self.artwork.update(cx, |cache, cx| {
                    cache.get_or_load(url, crate::components::artwork::BACKDROP_EDGE, cx)
                })
            });
        let mut stage = fill().overflow_hidden().bg(gpui::rgb(0x101010));
        if let Some(image) = image {
            stage = stage
                .child(gpui::img(image).size_full().object_fit(gpui::ObjectFit::Cover))
                .child(fill().bg(gpui::linear_gradient(
                    110.0,
                    gpui::linear_color_stop(gpui::rgba(0x0000007a), 0.0),
                    gpui::linear_color_stop(gpui::rgba(0x00000042), 1.0),
                )))
                .child(fill().bg(gpui::linear_gradient(
                    180.0,
                    gpui::linear_color_stop(gpui::rgba(0x00000000), 0.25),
                    gpui::linear_color_stop(gpui::rgba(0x0000004d), 1.0),
                )));
        }
        stage.into_any_element()
    }

    /// Single active lyric line pill (reference `MiniPlayerLyrics.svelte`).
    fn render_lyric_pill(&self, track: &TrackSummary) -> AnyElement {
        let effective_pos = self.seek_preview_ms.unwrap_or(self.display_position_ms);
        let (cur, _) = self.resolve_active_and_next_lyric(&track.id, effective_pos);
        div()
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .rounded(px(6.0))
            .bg(with_alpha(gpui::rgb(0xffffff), 0.10))
            .px_2()
            .py_1()
            .text_size(px(11.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(with_alpha(gpui::rgb(0xffffff), 0.95))
            .child(div().truncate().child(cur))
            .into_any_element()
    }
}

/// Reference `miniPlayerBounds` from `src/app/window.svelte.ts`.
pub fn mini_player_bounds(style: &str) -> (f32, f32) {
    match style {
        "compact" => (320.0, 56.0),
        "card" => (280.0, 280.0),
        "ambient" => (440.0, 120.0),
        "lyrics" => (480.0, 148.0),
        _ => (380.0, 78.0),
    }
}

impl Render for MiniPlayerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_from_player_state(cx);

        let style = self.app_state.prefs.mini_player_style();
        // The reference mini window resizes per style.
        if self.last_style.as_deref() != Some(style.as_str()) {
            self.last_style = Some(style.clone());
            let (w, h) = mini_player_bounds(&style);
            window.defer(cx, move |window, _cx| {
                window.resize(gpui::size(px(w), px(h)));
            });
        }

        let theme = &self.theme;
        let white = gpui::rgb(0xffffff);
        let on_dark = matches!(style.as_str(), "card" | "ambient" | "lyrics");
        let track = self.player.current_track.clone();

        let content: AnyElement = match track {
            None => div()
                .flex_1()
                .flex()
                .items_center()
                .gap_2()
                .px_2p5()
                .child(icon_box(
                    theme.icon(WaveIcon::Music),
                    IconSize::Xs,
                    theme.text_secondary,
                ))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .cursor_pointer()
                        .text_size(px(12.0))
                        .text_color(theme.text_secondary)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                cx.stop_propagation();
                                this.app_handle.toggle_mini_player(window, cx);
                            }),
                        )
                        .child("No track playing"),
                )
                .child(self.render_window_controls("empty", true, false, 1.0, cx))
                .into_any_element(),
            Some(track) => match style.as_str() {
                "compact" => div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .items_center()
                            .gap_2p5()
                            .px_2()
                            .child(self.render_art(&track, 36.0, 8.0, cx))
                            .child(self.render_track_text(&track, 12.0, 11.0, false, cx))
                            .child(self.render_play_button(28.0, false, cx))
                            .child(self.render_glyph(
                                "mini-next",
                                theme.icon(WaveIcon::Next),
                                "Next",
                                false,
                                false,
                                |this, _, _| {
                                    let pb = Arc::clone(&this.app_state.playback);
                                    tokio::spawn(async move {
                                        pb.next().await;
                                    });
                                },
                                cx,
                            ))
                            .child(self.render_window_controls("compact", false, false, 0.55, cx)),
                    )
                    .child(self.render_slim_progress(2.0))
                    .into_any_element(),
                "card" => {
                    let fill = || div().absolute().top_0().left_0().right_0().bottom_0();
                    let image = track
                        .artwork_url
                        .as_deref()
                        .filter(|u| !u.trim().is_empty())
                        .and_then(|url| {
                            self.artwork.update(cx, |cache, cx| cache.get_or_load(url, 560, cx))
                        });
                    let mut surface = div()
                        .relative()
                        .size_full()
                        .overflow_hidden()
                        .bg(gpui::rgb(0x101010))
                        .on_mouse_down(MouseButton::Left, |_, window, _| {
                            window.start_window_move()
                        });
                    if let Some(image) = image {
                        surface = surface.child(
                            gpui::img(image)
                                .size_full()
                                .object_fit(gpui::ObjectFit::Cover),
                        );
                    }
                    surface = surface
                        .child(fill().bg(gpui::linear_gradient(
                            180.0,
                            gpui::linear_color_stop(gpui::rgba(0x00000000), 0.42),
                            gpui::linear_color_stop(gpui::rgba(0x000000e0), 1.0),
                        )))
                        .child(
                            fill()
                                .opacity(0.0)
                                .group_hover("mini-player", |s| s.opacity(1.0))
                                .bg(gpui::linear_gradient(
                                    180.0,
                                    gpui::linear_color_stop(gpui::rgba(0x0000008c), 0.0),
                                    gpui::linear_color_stop(gpui::rgba(0x00000000), 0.3),
                                )),
                        )
                        .child(
                            div()
                                .absolute()
                                .top(px(6.0))
                                .right(px(6.0))
                                .child(self.render_window_controls("card", true, true, 0.0, cx)),
                        )
                        .child(
                            div()
                                .absolute()
                                .left(px(12.0))
                                .right(px(12.0))
                                .bottom(px(10.0))
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .child(self.render_track_text(&track, 14.0, 11.5, true, cx))
                                .child(self.render_seekbar(true))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .gap_2()
                                        .child(self.render_transport_cluster(
                                            &track, 36.0, true, false, cx,
                                        )),
                                ),
                        );
                    surface.into_any_element()
                }
                "ambient" | "lyrics" => {
                    let is_lyrics = style.as_str() == "lyrics";
                    let art_size = if is_lyrics { 96.0 } else { 86.0 };
                    div()
                        .relative()
                        .size_full()
                        .overflow_hidden()
                        .on_mouse_down(MouseButton::Left, |_, window, _| {
                            window.start_window_move()
                        })
                        .child(self.render_cover_backdrop(&track, cx))
                        .child(
                            div()
                                .relative()
                                .size_full()
                                .flex()
                                .items_center()
                                .gap_3()
                                .px_3()
                                .py_2p5()
                                .child(self.render_art(&track, art_size, 10.0, cx))
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .h_full()
                                        .flex()
                                        .flex_col()
                                        .justify_between()
                                        .child(
                                            div()
                                                .flex()
                                                .items_start()
                                                .justify_between()
                                                .gap_2()
                                                .child(self.render_track_text(
                                                    &track, 13.5, 11.5, true, cx,
                                                ))
                                                .child(self.render_window_controls(
                                                    "ambient", true, true, 0.65, cx,
                                                )),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_2()
                                                .child(self.render_transport_cluster(
                                                    &track, 32.0, true, false, cx,
                                                ))
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .child(self.render_seekbar(true)),
                                                ),
                                        )
                                        .when(is_lyrics, |el| {
                                            el.child(self.render_lyric_pill(&track))
                                        }),
                                ),
                        )
                        .into_any_element()
                }
                _ => div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_2()
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .opacity(0.55)
                                    .text_color(theme.text_tertiary)
                                    .child("⋮"),
                            )
                            .child(self.render_art(&track, 46.0, 8.0, cx))
                            .child(self.render_track_text(&track, 12.0, 11.0, false, cx))
                            .child(self.render_transport_cluster(
                                &track, 32.0, false, false, cx,
                            ))
                            .child(div().mx_0p5().h(px(16.0)).w(px(1.0)).bg(theme.divider))
                            .child(self.render_window_controls("classic", true, false, 0.65, cx)),
                    )
                    .child(self.render_slim_progress(3.0))
                    .into_any_element(),
            },
        };

        let mut root = div()
            .size_full()
            .relative()
            .group("mini-player")
            .flex()
            .flex_col()
            .overflow_hidden()
            .border_1()
            .on_mouse_down(MouseButton::Left, |_, window, _| {
                window.start_window_move()
            });
        root = if on_dark {
            root.bg(gpui::rgb(0x000000))
                .border_color(with_alpha(white, 0.10))
                .text_color(white)
        } else {
            root.bg(theme.bg_elevated)
                .border_color(theme.divider)
                .text_color(theme.text_primary)
        };
        root.child(content).into_any_element()
    }
}
