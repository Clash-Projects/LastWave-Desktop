use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    div, prelude::*, px, uniform_list, AnyElement, Context, Entity, FontWeight, MouseButton,
    SharedString, Subscription, UniformListScrollHandle, Window,
};
use gpui_component::{
    button::Button,
    input::{InputEvent, InputState, TextInput},
    tooltip::Tooltip,
};
use lastwave_core::{
    models::stream_models::PlayableTrack, state::AppState, storage::playlists::SavedPlaylist,
};

use crate::{
    components::artwork::{artwork_tile, ArtworkCache},
    state::{
        AppHandle, ContextMenuOrigin, ModalKind, PlaylistSource, RightPanelKind, ToastSeverity,
        TrackSummary,
    },
    theme::{icon_box, icon_box_px, with_alpha, AppTheme, IconSize, WaveIcon},
    views::navigation::Route,
};

/// Persistent confirmation shown after the queue is saved to a playlist.
#[derive(Clone, Debug)]
struct SavedQueueBanner {
    playlist_id: i64,
    title: String,
    track_count: usize,
    created_new: bool,
}

#[derive(Clone)]
struct UndoClearState {
    tracks: Vec<PlayableTrack>,
    expected_current_id: Option<String>,
    seconds_left: u8,
    generation: u64,
}

/// Queue view (1:1 port of `src/ui/queue`).
pub struct QueueView {
    pub theme: AppTheme,
    pub app_state: Arc<AppState>,
    pub app_handle: AppHandle,
    pub artwork: Entity<ArtworkCache>,
    pub items: Vec<TrackSummary>,
    pub current_index: i32,
    pub is_playing: bool,
    locked: bool,
    filter_input: Entity<InputState>,
    filter_query: String,
    undo_clear: Option<UndoClearState>,
    undo_gen: u64,
    saved_banner: Option<SavedQueueBanner>,
    save_pending: bool,
    playlist_snapshot: Vec<SavedPlaylist>,
    /// (offset in upcoming, queue index, track) rows the list renders.
    filtered_upcoming: Vec<(usize, usize, TrackSummary)>,
    upcoming_scroll: UniformListScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl QueueView {
    pub fn new(
        theme: AppTheme,
        app_state: Arc<AppState>,
        app_handle: AppHandle,
        artwork: Entity<ArtworkCache>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial = app_state.playback.snapshot();
        let items = initial.queue.iter().map(TrackSummary::from).collect();
        let playlist_snapshot = app_state.playlists.all();
        let filter_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filter up next..."));
        let sub = cx.subscribe_in(
            &filter_input,
            window,
            |this, inp, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.filter_query = inp.read(cx).value().to_string();
                    cx.notify();
                }
            },
        );
        Self {
            theme,
            app_state,
            app_handle,
            artwork,
            items,
            current_index: initial.current_index,
            is_playing: initial.is_playing,
            locked: false,
            filter_input,
            filter_query: String::new(),
            undo_clear: None,
            undo_gen: 0,
            saved_banner: None,
            save_pending: false,
            playlist_snapshot,
            filtered_upcoming: Vec::new(),
            upcoming_scroll: UniformListScrollHandle::new(),
            _subscriptions: vec![sub],
        }
    }

    pub fn set_queue(&mut self, tracks: &[PlayableTrack], cx: &mut Context<Self>) {
        self.items = tracks.iter().map(TrackSummary::from).collect();
        cx.notify();
    }

    fn current_track(&self) -> Option<&TrackSummary> {
        if self.current_index >= 0 {
            self.items.get(self.current_index as usize)
        } else {
            None
        }
    }

    fn upcoming_start_index(&self) -> usize {
        if self.current_index >= 0 {
            (self.current_index as usize + 1).min(self.items.len())
        } else {
            0
        }
    }

    /// Detects a queue save performed by the Save Queue modal (it writes through
    /// `PlaylistRepository::save_generated` and then notifies this view) and
    /// surfaces the reference QueuePanel's persistent "saved" banner with an
    /// Open action, in addition to the toast the modal already shows.
    fn sync_saved_queue_banner(&mut self) {
        let now = self.app_state.playlists.all();
        if self.save_pending {
            let queue_keys: HashSet<String> =
                self.items.iter().map(TrackSummary::queue_key).collect();
            if !queue_keys.is_empty() {
                let changed = now.iter().find(|p| {
                    if p.mode != "custom" || p.tracks.is_empty() {
                        return false;
                    }
                    let before = self.playlist_snapshot.iter().find(|b| b.id == p.id);
                    let changed = match before {
                        None => true,
                        Some(b) => b.tracks != p.tracks,
                    };
                    if !changed {
                        return false;
                    }
                    let saved_keys: HashSet<String> = p.tracks.iter().map(|t| t.key()).collect();
                    saved_keys == queue_keys
                });
                if let Some(p) = changed {
                    self.saved_banner = Some(SavedQueueBanner {
                        playlist_id: p.id,
                        title: p.title.clone(),
                        track_count: p.tracks.len(),
                        created_new: !self.playlist_snapshot.iter().any(|b| b.id == p.id),
                    });
                    self.save_pending = false;
                }
            }
        }
        self.playlist_snapshot = now;
    }

    fn clear_upcoming(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.locked {
            return;
        }
        let start = self.upcoming_start_index();
        if start >= self.items.len() {
            return;
        }
        let cleared_tracks: Vec<PlayableTrack> = self.items[start..]
            .iter()
            .map(TrackSummary::to_playable)
            .collect();
        if cleared_tracks.is_empty() {
            return;
        }

        let expected_current_id = self.current_track().map(|t| t.id.clone());
        self.undo_gen = self.undo_gen.wrapping_add(1);
        let gen = self.undo_gen;
        self.undo_clear = Some(UndoClearState {
            tracks: cleared_tracks,
            expected_current_id,
            seconds_left: 5,
            generation: gen,
        });

        if !self.filter_query.is_empty() {
            self.filter_query.clear();
            self.filter_input.update(cx, |inp, cx| {
                inp.set_value(String::new(), window, cx);
            });
        }

        let pb = Arc::clone(&self.app_state.playback);
        tokio::spawn(async move {
            pb.clear_upcoming().await;
        });

        cx.spawn(async move |this, cx| {
            for _ in 0..5 {
                tokio::time::sleep(Duration::from_secs(1)).await;
                let keep = this
                    .update(cx, |view, cx| {
                        let Some(ref mut undo) = view.undo_clear else {
                            return false;
                        };
                        if undo.generation != gen {
                            return false;
                        }
                        if undo.seconds_left <= 1 {
                            view.undo_clear = None;
                            cx.notify();
                            return false;
                        }
                        undo.seconds_left -= 1;
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        })
        .detach();

        cx.notify();
    }

    fn undo_clear_upcoming(&mut self, cx: &mut Context<Self>) {
        let Some(undo) = self.undo_clear.take() else {
            return;
        };
        let count = undo.tracks.len();
        let pb = Arc::clone(&self.app_state.playback);
        tokio::spawn(async move {
            pb.play_next_all(undo.tracks).await;
        });
        self.app_handle.show_toast(
            ToastSeverity::Info,
            format!(
                "Restored {count} upcoming track{}",
                if count == 1 { "" } else { "s" }
            ),
            None,
            cx,
        );
        cx.notify();
    }

    fn dismiss_undo(&mut self, cx: &mut Context<Self>) {
        if self.undo_clear.take().is_some() {
            cx.notify();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_upcoming_row(
        &self,
        offset: usize,
        queue_idx: usize,
        track: TrackSummary,
        upcoming_total: usize,
        reorder_disabled: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let hover_bg = theme.surface_hover;
        let art = artwork_tile(
            &self.artwork,
            track.artwork_url.as_deref(),
            &track.title,
            38.0,
            (theme.radius - 2.0).max(6.0),
            theme,
            cx,
        );
        let dur = if track.duration_ms > 0 {
            track.format_duration()
        } else {
            String::new()
        };
        let can_move_up = !reorder_disabled && offset > 0 && queue_idx > 0;
        let can_move_down = !reorder_disabled && offset + 1 < upcoming_total;
        let can_remove = !self.locked;

        let track_ctx = track.clone();
        let track_more = track.clone();

        let row = div()
            .id(SharedString::from(format!(
                "queue-row-{queue_idx}-{offset}"
            )))
            .h(px(52.0))
            .px_2()
            .rounded(px((theme.radius).clamp(6.0, 10.0)))
            .flex()
            .items_center()
            .gap_2()
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, _cx| {
                    let pb = Arc::clone(&this.app_state.playback);
                    tokio::spawn(async move {
                        pb.seek_to_queue_item(queue_idx).await;
                    });
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.app_handle.open_context_menu_with_origin(
                        track_ctx.clone(),
                        ev.position,
                        ContextMenuOrigin::Queue { index: queue_idx },
                        cx,
                    );
                }),
            )
            .child(
                div()
                    .w(px(20.0))
                    .flex_shrink_0()
                    .text_center()
                    .text_size(px(11.0))
                    .text_color(theme.text_tertiary)
                    .child(format!("{}", offset + 1)),
            )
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
                            .text_size(px(13.0))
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
            .when(!dur.is_empty(), |el| {
                el.child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(11.0))
                        .text_color(theme.text_tertiary)
                        .child(dur),
                )
            })
            .when(!reorder_disabled, |el| {
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_0p5()
                        .child(
                            div()
                                .id(("queue-up", queue_idx))
                                .w(px(22.0))
                                .h(px(22.0))
                                .rounded(px(5.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(11.0))
                                .text_color(if can_move_up {
                                    theme.text_secondary
                                } else {
                                    with_alpha(theme.text_tertiary, 0.3)
                                })
                                .when(can_move_up, |b| {
                                    b.cursor_pointer()
                                        .hover(move |s| {
                                            s.bg(hover_bg).text_color(theme.text_primary)
                                        })
                                        .tooltip(|w, cx| {
                                            Tooltip::new("Move up").build(w, cx)
                                        })
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                let pb =
                                                    Arc::clone(&this.app_state.playback);
                                                tokio::spawn(async move {
                                                    pb.move_in_queue(
                                                        queue_idx,
                                                        queue_idx - 1,
                                                    )
                                                    .await;
                                                });
                                            }),
                                        )
                                })
                                .child(icon_box(
                                    theme.icon(WaveIcon::SortUp),
                                    IconSize::Xs,
                                    if can_move_up {
                                        theme.text_secondary
                                    } else {
                                        with_alpha(theme.text_tertiary, 0.3)
                                    },
                                )),
                        )
                        .child(
                            div()
                                .id(("queue-down", queue_idx))
                                .w(px(22.0))
                                .h(px(22.0))
                                .rounded(px(5.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(11.0))
                                .text_color(if can_move_down {
                                    theme.text_secondary
                                } else {
                                    with_alpha(theme.text_tertiary, 0.3)
                                })
                                .when(can_move_down, |b| {
                                    b.cursor_pointer()
                                        .hover(move |s| {
                                            s.bg(hover_bg).text_color(theme.text_primary)
                                        })
                                        .tooltip(|w, cx| {
                                            Tooltip::new("Move down").build(w, cx)
                                        })
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                let pb =
                                                    Arc::clone(&this.app_state.playback);
                                                tokio::spawn(async move {
                                                    pb.move_in_queue(
                                                        queue_idx,
                                                        queue_idx + 2,
                                                    )
                                                    .await;
                                                });
                                            }),
                                        )
                                })
                                .child(icon_box(
                                    theme.icon(WaveIcon::SortDown),
                                    IconSize::Xs,
                                    if can_move_down {
                                        theme.text_secondary
                                    } else {
                                        with_alpha(theme.text_tertiary, 0.3)
                                    },
                                )),
                        ),
                )
            })
            .child(
                div()
                    .id(("queue-more", queue_idx))
                    .w(px(24.0))
                    .h(px(24.0))
                    .rounded(px(5.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_xs()
                    .text_color(theme.text_secondary)
                    .hover(move |s| s.bg(hover_bg).text_color(theme.text_primary))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.app_handle.open_context_menu_with_origin(
                                track_more.clone(),
                                ev.position,
                                ContextMenuOrigin::Queue { index: queue_idx },
                                cx,
                            );
                        }),
                    )
                    .child(icon_box(
                        theme.icon(WaveIcon::More),
                        IconSize::Xs,
                        theme.text_secondary,
                    )),
            )
            .when(can_remove, |el| {
                el.child(
                    div()
                        .id(("queue-remove", queue_idx))
                        .w(px(24.0))
                        .h(px(24.0))
                        .rounded(px(5.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .text_xs()
                        .text_color(theme.text_tertiary)
                        .hover(move |s| s.bg(hover_bg).text_color(theme.danger))
                        .tooltip(|w, cx| Tooltip::new("Remove from queue").build(w, cx))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                let pb = Arc::clone(&this.app_state.playback);
                                tokio::spawn(async move {
                                    pb.remove_at(queue_idx).await;
                                });
                            }),
                        )
                        .child(icon_box(
                            theme.icon(WaveIcon::Close),
                            IconSize::Xs,
                            theme.text_tertiary,
                        )),
                )
            });
        // Bottom pad keeps the old 2px row gap with a uniform item height.
        div().pb(px(2.0)).child(row).into_any_element()
    }

    fn render_now_playing_card(
        &self,
        current: &TrackSummary,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let art = artwork_tile(
            &self.artwork,
            current.artwork_url.as_deref(),
            &current.title,
            40.0,
            (theme.radius - 1.0).max(6.0),
            theme,
            cx,
        );
        let ctx_track = current.clone();
        let menu_track = current.clone();
        let hover_bg = theme.surface_hover;

        div()
            .px_4()
            .pt_1()
            .flex()
            .flex_col()
            .gap_1p5()
            .child(
                div()
                    .text_size(px(10.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.text_tertiary)
                    .child("NOW PLAYING"),
            )
            .child(
                div()
                    .id("queue-now-playing-card")
                    .px_2p5()
                    .py_2()
                    .rounded(px((theme.radius + 2.0).max(10.0)))
                    .bg(theme.accent_soft)
                    .border_1()
                    .border_color(with_alpha(theme.accent, 0.35))
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.app_handle
                                .open_context_menu(ctx_track.clone(), ev.position, cx);
                        }),
                    )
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
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.accent)
                                    .child(current.title.clone()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_xs()
                                    .text_color(theme.text_secondary)
                                    .child(current.artist.clone()),
                            ),
                    )
                    .child(
                        div()
                            .px_2()
                            .py_0p5()
                            .rounded_full()
                            .bg(with_alpha(theme.accent, 0.18))
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.accent)
                            .child(icon_box(
                                theme.icon(if self.is_playing {
                                    WaveIcon::Play
                                } else {
                                    WaveIcon::Pause
                                }),
                                IconSize::Xs,
                                theme.accent,
                            ))
                            .child(if self.is_playing { "Playing" } else { "Paused" }),
                    )
                    .child(
                        div()
                            .id("queue-current-more")
                            .w(px(26.0))
                            .h(px(26.0))
                            .rounded(px(6.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_xs()
                            .text_color(theme.text_secondary)
                            .hover(move |s| s.bg(hover_bg).text_color(theme.text_primary))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.app_handle.open_context_menu(
                                        menu_track.clone(),
                                        ev.position,
                                        cx,
                                    );
                                }),
                            )
                            .child(icon_box(
                                theme.icon(WaveIcon::More),
                                IconSize::Xs,
                                theme.text_secondary,
                            )),
                    ),
            )
            .child(div().h(px(1.0)).mt_1p5().bg(theme.border))
            .into_any_element()
    }
}

impl Render for QueueView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_saved_queue_banner();

        // Invalidate undo banner if the current track changed externally.
        let current_id = self.current_track().map(|t| t.id.clone());
        if let Some(ref undo) = self.undo_clear {
            if undo.expected_current_id != current_id {
                self.undo_clear = None;
            }
        }

        let theme = &self.theme;
        let hover_bg = theme.surface_hover;
        let current = self.current_track().cloned();
        let upcoming_start = self.upcoming_start_index();
        let upcoming_total = self.items.len().saturating_sub(upcoming_start);
        let q = self.filter_query.trim().to_lowercase();
        let is_filtering = !q.is_empty();
        let reorder_disabled = self.locked || is_filtering;
        let has_any_visible = current.is_some() || upcoming_total > 0;
        let save_fg = if has_any_visible {
            theme.accent
        } else {
            with_alpha(theme.text_tertiary, 0.5)
        };

        let filtered_upcoming: Vec<(usize, usize, TrackSummary)> = self
            .items
            .iter()
            .enumerate()
            .skip(upcoming_start)
            .enumerate()
            .filter_map(|(offset, (queue_idx, track))| {
                let matches = q.is_empty()
                    || track.title.to_lowercase().contains(&q)
                    || track.artist.to_lowercase().contains(&q)
                    || track.album.to_lowercase().contains(&q);
                if matches {
                    Some((offset, queue_idx, track.clone()))
                } else {
                    None
                }
            })
            .collect();

        // Top header bar
        let header = div()
            .px(px(16.0))
            .pt(px(14.0))
            .pb(px(4.0))
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .text_size(px(18.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.text_primary)
                    .child("Queue"),
            )
            .child(
                div()
                    .id("queue-save-btn")
                    .ml_auto()
                    .flex_shrink_0()
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(px(6.0))
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(save_fg)
                    .when(has_any_visible, |el| {
                        el.cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .tooltip(|window, cx| {
                                Tooltip::new("Save queue to a playlist").build(window, cx)
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.save_pending = true;
                                    this.saved_banner = None;
                                    this.app_handle.open_modal(ModalKind::SaveQueue, cx);
                                }),
                            )
                    })
                    .child(icon_box_px(
                        theme.icon(WaveIcon::Plus),
                        11.0,
                        save_fg,
                    ))
                    .child("Add to playlist"),
            )
            .child(
                // Close queue: 28px, radius 6, 12px glyph.
                div()
                    .id("queue-close-btn")
                    .w(px(28.0))
                    .h(px(28.0))
                    .flex_shrink_0()
                    .rounded(px(6.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.app_handle
                                .toggle_right_panel(RightPanelKind::Queue, cx);
                            cx.notify();
                        }),
                    )
                    .child(icon_box_px(
                        theme.icon(WaveIcon::Close),
                        12.0,
                        theme.text_secondary,
                    )),
            );

        // Persistent "saved" banner after saving the queue (reference QueuePanel).
        let saved_banner = self.saved_banner.clone().map(|saved| {
            let open_id = saved.playlist_id.to_string();
            let open_title = saved.title.clone();
            let message = if saved.created_new {
                format!(
                    "Saved \"{}\" · {} track{}",
                    saved.title,
                    saved.track_count,
                    if saved.track_count == 1 { "" } else { "s" }
                )
            } else {
                format!(
                    "Added {} track{} to \"{}\"",
                    saved.track_count,
                    if saved.track_count == 1 { "" } else { "s" },
                    saved.title
                )
            };
            div()
                .mx_4()
                .mt_1p5()
                .px_2p5()
                .py_2()
                .rounded(px((theme.radius + 2.0).max(10.0)))
                .border_1()
                .border_color(with_alpha(theme.success, 0.35))
                .bg(with_alpha(theme.success, 0.12))
                .flex()
                .items_center()
                .gap_2()
                .text_size(px(11.5))
                .child(icon_box(
                    theme.icon(WaveIcon::Check),
                    IconSize::Xs,
                    theme.success,
                ))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_primary)
                        .child(message),
                )
                .child(
                    div()
                        .id("queue-saved-open")
                        .flex_shrink_0()
                        .cursor_pointer()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.accent)
                        .hover(|s| s.underline())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.app_handle.open_playlist(
                                    open_id.clone(),
                                    open_title.clone(),
                                    PlaylistSource::Local,
                                    cx,
                                );
                            }),
                        )
                        .child("Open"),
                )
                .child(
                    div()
                        .id("queue-saved-dismiss")
                        .w(px(20.0))
                        .h(px(20.0))
                        .flex_shrink_0()
                        .rounded(px(4.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .text_color(theme.text_tertiary)
                        .hover(move |s| s.bg(hover_bg).text_color(theme.text_primary))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.saved_banner = None;
                                cx.notify();
                            }),
                        )
                        .child(icon_box(
                            theme.icon(WaveIcon::Close),
                            IconSize::Xs,
                            theme.text_tertiary,
                        )),
                )
        });

        // Up-next section controls (count, Lock/Unlock, Clear)
        let up_next_label = if is_filtering {
            format!(
                "UP NEXT · {} OF {}",
                filtered_upcoming.len(),
                upcoming_total
            )
        } else {
            format!("UP NEXT · {upcoming_total}")
        };
        let can_clear = !self.locked && upcoming_total > 0;

        let controls_row = div()
            .px_4()
            .pt_2()
            .pb_1()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(10.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.text_tertiary)
                    .child(up_next_label),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .id("queue-lock-toggle")
                            .px_2()
                            .py_0p5()
                            .rounded(px(6.0))
                            .flex()
                            .items_center()
                            .gap_1()
                            .cursor_pointer()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .bg(if self.locked {
                                theme.accent_soft
                            } else {
                                gpui::rgba(0x00000000)
                            })
                            .text_color(if self.locked {
                                theme.accent
                            } else {
                                theme.text_secondary
                            })
                            .hover(move |s| s.bg(hover_bg).text_color(theme.text_primary))
                            .tooltip({
                                let locked = self.locked;
                                move |window, cx| {
                                    Tooltip::new(if locked {
                                        "Unlock queue (allow reorder & remove)"
                                    } else {
                                        "Lock queue order"
                                    })
                                    .build(window, cx)
                                }
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.locked = !this.locked;
                                    cx.notify();
                                }),
                            )
                            .child(icon_box(
                                theme.icon(if self.locked {
                                    WaveIcon::Unlock
                                } else {
                                    WaveIcon::Lock
                                }),
                                IconSize::Xs,
                                if self.locked {
                                    theme.accent
                                } else {
                                    theme.text_secondary
                                },
                            ))
                            .child(if self.locked { "Unlock" } else { "Lock" }),
                    )
                    .child(
                        div()
                            .id("queue-clear-upcoming")
                            .px_2()
                            .py_0p5()
                            .rounded(px(6.0))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if can_clear {
                                theme.accent
                            } else {
                                with_alpha(theme.text_tertiary, 0.45)
                            })
                            .when(can_clear, |el| {
                                el.cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .tooltip(|window, cx| {
                                        Tooltip::new("Clear upcoming tracks").build(window, cx)
                                    })
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, window, cx| {
                                            cx.stop_propagation();
                                            this.clear_upcoming(window, cx);
                                        }),
                                    )
                            })
                            .child("Clear"),
                    ),
            );

        // Undo banner
        let undo_banner = self.undo_clear.as_ref().map(|undo| {
            let count = undo.tracks.len();
            let secs = undo.seconds_left;
            div()
                .mx_4()
                .mt_1()
                .px_2p5()
                .py_1p5()
                .rounded(px((theme.radius + 1.0).max(8.0)))
                .bg(theme.surface_overlay)
                .border_1()
                .border_color(theme.border)
                .flex()
                .items_center()
                .gap_2()
                .text_xs()
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .text_color(theme.text_primary)
                        .child(format!(
                            "Cleared {count} track{}",
                            if count == 1 { "" } else { "s" }
                        )),
                )
                .child(
                    div()
                        .id("queue-undo-clear")
                        .cursor_pointer()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.accent)
                        .hover(|s| s.underline())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.undo_clear_upcoming(cx);
                            }),
                        )
                        .child(format!("Undo ({secs}s)")),
                )
                .child(
                    div()
                        .id("queue-undo-dismiss")
                        .w(px(20.0))
                        .h(px(20.0))
                        .rounded(px(4.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .text_size(px(10.0))
                        .text_color(theme.text_tertiary)
                        .hover(move |s| s.bg(hover_bg).text_color(theme.text_primary))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.dismiss_undo(cx);
                            }),
                        )
                        .child(icon_box(
                            theme.icon(WaveIcon::Close),
                            IconSize::Xs,
                            theme.text_tertiary,
                        )),
                )
        });

        // Live filter input
        let show_filter = upcoming_total > 0 || is_filtering;
        let filter_row = if show_filter {
            Some(
                div()
                    .px_4()
                    .pt_1p5()
                    .pb_1()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(TextInput::new(&self.filter_input)),
                    )
                    .when(is_filtering, |el| {
                        el.child(
                            div()
                                .id("queue-filter-clear")
                                .w(px(26.0))
                                .h(px(26.0))
                                .rounded(px(6.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .text_xs()
                                .text_color(theme.text_secondary)
                                .hover(move |s| s.bg(hover_bg).text_color(theme.text_primary))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.filter_query.clear();
                                        this.filter_input.update(cx, |inp, cx| {
                                            inp.set_value(String::new(), window, cx);
                                        });
                                        cx.notify();
                                    }),
                                )
                                .child(icon_box(
                                    theme.icon(WaveIcon::Close),
                                    IconSize::Xs,
                                    theme.text_secondary,
                                )),
                        )
                    }),
            )
        } else {
            None
        };

        // List body
        let list_body: AnyElement = if upcoming_total == 0 {
            div()
                .flex_1()
                .px_5()
                .py_10()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_2()
                .child(
                    div()
                        .size(px(40.0))
                        .rounded(px(10.0))
                        .bg(theme.surface_overlay)
                        .border_1()
                        .border_color(theme.border)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon_box(
                            theme.icon(WaveIcon::Queue),
                            IconSize::Lg,
                            theme.accent,
                        )),
                )
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_primary)
                        .child(if current.is_some() {
                            "Queue ends here"
                        } else {
                            "Your queue is empty"
                        }),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.text_secondary)
                        .child("Add a track to listen to it next."),
                )
                .when(current.is_none(), |el| {
                    el.child(
                        Button::new("queue-browse-home")
                            .outline()
                            .label("Browse home")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.app_handle.navigate(Route::Home, cx);
                            })),
                    )
                })
                .into_any_element()
        } else if filtered_upcoming.is_empty() {
            div()
                .flex_1()
                .px_5()
                .py_10()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_2p5()
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.text_secondary)
                        .child(format!(
                            "No upcoming tracks match \"{}\".",
                            self.filter_query.trim()
                        )),
                )
                .child(
                    Button::new("queue-clear-filter-cta")
                        .outline()
                        .label("Clear filter")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.filter_query.clear();
                            this.filter_input.update(cx, |inp, cx| {
                                inp.set_value(String::new(), window, cx);
                            });
                            cx.notify();
                        })),
                )
                .into_any_element()
        } else {
            // Virtualized: only the visible rows are built, so a 500-track
            // queue costs the same per frame as a 10-track one.
            let rows = filtered_upcoming.len();
            self.filtered_upcoming = filtered_upcoming;
            uniform_list(
                "queue-upcoming-list",
                rows,
                cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                    range
                        .filter_map(|i| this.filtered_upcoming.get(i).cloned())
                        .map(|(offset, queue_idx, track)| {
                            this.render_upcoming_row(
                                offset,
                                queue_idx,
                                track,
                                upcoming_total,
                                reorder_disabled,
                                cx,
                            )
                        })
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(self.upcoming_scroll.clone())
            .flex_1()
            .min_h_0()
            .px_2()
            .py_1()
            .into_any_element()
        };

        let _ = window;

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.bg_base)
            .child(header)
            .when_some(saved_banner, |el, banner| el.child(banner))
            .when_some(current.as_ref(), |el, cur| {
                el.child(self.render_now_playing_card(cur, cx))
            })
            .child(controls_row)
            .when_some(undo_banner, |el, banner| el.child(banner))
            .when_some(filter_row, |el, row| el.child(row))
            .child(list_body)
    }
}
