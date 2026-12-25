use std::sync::Arc;

use gpui::{
    div, prelude::*, px, AnyElement, App, Entity, FontWeight, InteractiveElement, MouseButton,
    MouseDownEvent, SharedString, Window,
};
use gpui_component::tooltip::Tooltip;

use crate::{
    components::artwork::{artwork_tile, ArtworkCache},
    state::{AppHandle, TrackSummary},
    theme::{icon_box, AppTheme, IconSize, WaveIcon},
};

pub type TrackRowCallback = Arc<dyn Fn(&TrackSummary, &mut Window, &mut App) + 'static>;

/// Reusable 56px track row with index/playing indicator, 40px artwork, title/artist/album,
/// quality/downloaded pills, duration `M:SS`, like heart toggle, and `...` + right-click context menu.
#[derive(IntoElement)]
pub struct TrackRow {
    id_prefix: String,
    index: usize,
    track: TrackSummary,
    theme: AppTheme,
    artwork: Entity<ArtworkCache>,
    app_handle: AppHandle,
    is_playing: bool,
    is_current: bool,
    is_liked: bool,
    show_album: bool,
    show_artwork: bool,
    on_play: Option<TrackRowCallback>,
    on_toggle_like: Option<TrackRowCallback>,
}

impl TrackRow {
    pub fn new(
        id_prefix: impl Into<String>,
        index: usize,
        track: TrackSummary,
        theme: AppTheme,
        artwork: Entity<ArtworkCache>,
        app_handle: AppHandle,
    ) -> Self {
        Self {
            id_prefix: id_prefix.into(),
            index,
            track,
            theme,
            artwork,
            app_handle,
            is_playing: false,
            is_current: false,
            is_liked: false,
            show_album: true,
            show_artwork: true,
            on_play: None,
            on_toggle_like: None,
        }
    }

    pub fn is_playing(mut self, playing: bool) -> Self {
        self.is_playing = playing;
        self
    }

    pub fn is_current(mut self, current: bool) -> Self {
        self.is_current = current;
        self
    }

    pub fn is_liked(mut self, liked: bool) -> Self {
        self.is_liked = liked;
        self
    }

    pub fn show_album(mut self, show: bool) -> Self {
        self.show_album = show;
        self
    }

    pub fn on_play(mut self, cb: impl Fn(&TrackSummary, &mut Window, &mut App) + 'static) -> Self {
        self.on_play = Some(Arc::new(cb));
        self
    }

    pub fn on_toggle_like(
        mut self,
        cb: impl Fn(&TrackSummary, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_toggle_like = Some(Arc::new(cb));
        self
    }
}

impl RenderOnce for TrackRow {    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = &self.theme;
        // data-active only recolors the index/title; the row wash is reserved for
        // the selected state.
        let row_bg = gpui::rgba(0x00000000);
        let hover_bg = theme.surface_hover;
        let title_color = if self.is_current {
            theme.accent
        } else {
            theme.text_primary
        };
        let idle_icon = theme.text_secondary;
        let viewport_w = f32::from(window.viewport_size().width);
        let show_album_col = viewport_w >= 768.0;
        let show_quality_col = viewport_w >= 1024.0;

        let art_el: Option<AnyElement> = if self.show_artwork {
            Some(artwork_tile(
                &self.artwork,
                self.track.artwork_url.as_deref(),
                &self.track.title,
                40.0,
                theme.radius,
                theme,
                cx,
            ))
        } else {
            None
        };

        let track_for_play = self.track.clone();
        let on_play = self.on_play.clone();

        let track_for_ctx = self.track.clone();
        let handle_for_ctx = self.app_handle.clone();

        let track_for_menu = self.track.clone();
        let handle_for_menu = self.app_handle.clone();

        let track_for_like = self.track.clone();
        let on_like = self.on_toggle_like.clone();

        let duration_str = if self.track.duration_ms > 0 {
            self.track.format_duration()
        } else {
            "--:--".to_string()
        };

        let row_id = SharedString::from(format!("{}-row-{}", self.id_prefix, self.index));
        let like_id = SharedString::from(format!("{}-like-{}", self.id_prefix, self.index));
        let menu_id = SharedString::from(format!("{}-menu-{}", self.id_prefix, self.index));
        // Unique per row so hover-revealed actions never leak across rows.
        let group_id = SharedString::from(format!("{}-row-group-{}", self.id_prefix, self.index));

        // Index / playing indicator (reference: current row shows eq bars,
        // frozen when paused, instead of a number).
        let index_el = div()
            .w(px(30.0))
            .h_full()
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .child(if self.is_current {
                // Reference: the current row always shows the eq meter,
                // frozen at its resting shape while paused.
                super::eq_bars(theme.accent, self.is_playing)
            } else {
                // Number swaps to a play glyph on row hover (reference
                // `group-hover:hidden` / `group-hover:inline-flex`).
                let num_group = group_id.clone();
                let num_group_play = group_id.clone();
                div()
                    .relative()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .group_hover(num_group, |s| s.opacity(0.0))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(theme.text_tertiary)
                                    .child(format!("{:02}", self.index + 1)),
                            ),
                    )
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .opacity(0.0)
                            .group_hover(num_group_play, |s| s.opacity(1.0))
                            .child(icon_box(
                                theme.icon(WaveIcon::Play),
                                IconSize::Sm,
                                theme.text_primary,
                            )),
                    )
                    .into_any_element()
            });

        let like_color = if self.is_liked {
            theme.danger
        } else {
            idle_icon
        };
        let like_tip: &'static str = if self.is_liked {
            "Unlike track"
        } else {
            "Like track"
        };
        let like_opacity = if self.is_liked { 1.0 } else { 0.0 };
        let like_group = group_id.clone();
        let menu_group = group_id.clone();

        let fade_key = SharedString::from(format!("hf:{row_id}"));
        div()
            .id(row_id)
            .group(group_id)
            .h(px(54.0))
            .w_full()
            .px_2()
            .rounded(px(theme.radius))
            .map(|el| crate::components::motion::hover_fade(el, fade_key, row_bg, hover_bg, window, cx))
            .flex()
            .items_center()
            .overflow_hidden()
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                cx.stop_propagation();
                if let Some(cb) = &on_play {
                    cb(&track_for_play, window, cx);
                }
            })
            .on_mouse_down(
                MouseButton::Right,
                move |e: &MouseDownEvent, _window, cx| {
                    cx.stop_propagation();
                    handle_for_ctx.open_context_menu(track_for_ctx.clone(), e.position, cx);
                },
            )
            .child(index_el)
            .when_some(art_el, |el, art| el.child(art))
            .child({
                // Title + artist: flex-[5], 12px from the artwork.
                let mut col = div().ml(px(12.0)).min_w_0().flex().flex_col();
                col.style().flex_grow = Some(5.0);
                col.style().flex_basis =
                    Some(gpui::Length::Definite(gpui::DefiniteLength::Fraction(0.0)));
                col.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .min_w_0()
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(13.5))
                                .line_height(gpui::DefiniteLength::Fraction(1.3))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(title_color)
                                .child(self.track.title.clone()),
                        ),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.0))
                        .text_color(theme.text_secondary)
                        .child(self.track.artist.clone()),
                )
            })
            .when(self.show_album && show_album_col, |el| {
                // Album column: flex-[3], 12px text, hidden below the md breakpoint.
                let mut col = div()
                    .ml(px(12.0))
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.0));
                col.style().flex_grow = Some(3.0);
                col.style().flex_basis =
                    Some(gpui::Length::Definite(gpui::DefiniteLength::Fraction(0.0)));
                if self.track.album.is_empty() {
                    el.child(col.text_color(theme.text_tertiary).child("—"))
                } else if let Some(album_id) = self.track.album_id.clone() {
                    // Reference opens the album from the album column.
                    let handle = self.app_handle.clone();
                    let album = self.track.album.clone();
                    let artist = self.track.artist.clone();
                    let art = self.track.artwork_url.clone();
                    let row = self.index;
                    el.child(
                        col.id(("track-album", row))
                            .text_color(theme.text_secondary)
                            .cursor_pointer()
                            .hover(move |s| s.text_color(theme.text_primary).underline())
                            .on_mouse_down(
                                MouseButton::Left,
                                move |_, _, cx| {
                                    cx.stop_propagation();
                                    handle.open_album(
                                        album_id.clone(),
                                        album.clone(),
                                        artist.clone(),
                                        art.clone(),
                                        cx,
                                    );
                                },
                            )
                            .child(self.track.album.clone()),
                    )
                } else {
                    el.child(col.text_color(theme.text_secondary).child(self.track.album.clone()))
                }
            })
            .when(show_quality_col, |el| {
                // The column stays when it is empty, or the ones before it would
                // drift away from their headers.
                // Codec pill: 64px column, 6px radius, outline hairline,
                // 10px semibold tertiary text.
                el.child(
                    div()
                        .ml(px(8.0))
                        .w(px(64.0))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .when(!self.track.codec.is_empty(), |cell| {
                            cell.child(
                                div()
                                    .rounded(px(6.0))
                                    .border_1()
                                    .border_color(theme.border)
                                    .px(px(6.0))
                                    .py(px(2.0))
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_tertiary)
                                    .child(self.track.codec.clone()),
                            )
                        }),
                )
            })
            .child(
                // Right actions: 118px wide, right-aligned, 2px gaps.
                div()
                    .ml(px(8.0))
                    .w(px(118.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(2.0))
                    .child(
                        // Like toggle (32px hit area, revealed on row hover)
                        div()
                            .id(like_id)
                            .size(px(32.0))
                            .rounded(px(8.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .opacity(like_opacity)
                            .group_hover(like_group, |s| s.opacity(1.0))
                            .hover(move |s| s.bg(hover_bg))
                            .tooltip(move |window, cx| Tooltip::new(like_tip).build(window, cx))
                            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                cx.stop_propagation();
                                if let Some(cb) = &on_like {
                                    cb(&track_for_like, window, cx);
                                }
                            })
                            .child(icon_box(
                                theme.icon(if self.is_liked {
                                    WaveIcon::HeartFilled
                                } else {
                                    WaveIcon::Heart
                                }),
                                IconSize::Sm,
                                like_color,
                            )),
                    )
                    .child(
                        // Overflow context menu trigger
                        div()
                            .id(menu_id)
                            .size(px(32.0))
                            .rounded(px(8.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .opacity(0.0)
                            .group_hover(menu_group, |s| s.opacity(1.0))
                            .hover(move |s| s.bg(hover_bg))
                            .tooltip(|window, cx| Tooltip::new("More options").build(window, cx))
                            .on_mouse_down(
                                MouseButton::Left,
                                move |e: &MouseDownEvent, _window, cx| {
                                    cx.stop_propagation();
                                    handle_for_menu
                                        .open_context_menu(track_for_menu.clone(), e.position, cx);
                                },
                            )
                            .child(icon_box(
                                theme.icon(WaveIcon::More),
                                IconSize::Sm,
                                idle_icon,
                            )),
                    )
                    .child(
                        // Duration
                        div()
                            .w(px(44.0))
                            .flex_shrink_0()
                            .text_right()
                            .text_size(px(12.0))
                            .text_color(theme.text_tertiary)
                            .child(duration_str),
                    ),
            )
    }
}

/// Column header for desktop track tables (reference `DesktopTable`):
/// `# · art · Title · Album · Format · Time`, 10px uppercase tertiary over a
/// divider. Mirrors `TrackRow`'s column widths so the labels line up.
pub fn track_list_header(
    theme: &AppTheme,
    show_album: bool,
    show_quality: bool,
) -> AnyElement {
    let grow = |g: f32| {
        let mut col = div().ml_3().min_w_0();
        col.style().flex_grow = Some(g);
        col.style().flex_basis = Some(gpui::Length::Definite(gpui::DefiniteLength::Fraction(0.0)));
        col
    };
    div()
        .flex()
        .items_center()
        .px_2()
        .pb_2()
        .border_b_1()
        .border_color(theme.divider)
        .text_size(px(10.0))
        .font_weight(FontWeight::BOLD)
        .text_color(theme.text_tertiary)
        .child(div().w(px(30.0)).flex_shrink_0().text_center().child("#"))
        .child(div().w(px(40.0)).flex_shrink_0())
        .child(grow(5.0).child("TITLE"))
        .when(show_album, |el| el.child(grow(3.0).child("ALBUM")))
        .when(show_quality, |el| {
            el.child(div().ml_2().w(px(64.0)).flex_shrink_0().child("FORMAT"))
        })
        .child(
            div()
                .ml_2()
                .w(px(118.0))
                .flex_shrink_0()
                .text_right()
                .child("TIME"),
        )
        .into_any_element()
}
