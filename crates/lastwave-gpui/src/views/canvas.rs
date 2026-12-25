use crate::components::ScrollSurface as _;
use std::sync::Arc;

use gpui::{
    div, prelude::*, px, AnyElement, ClipboardItem, Context, Entity, FontWeight, MouseButton,
    Window,
};
use gpui_component::tooltip::Tooltip;
use lastwave_core::{
    integrations::{
        artwork::{animated_artwork_service::AnimatedArtworkQuery, AnimatedArtwork, CanvasSource},
        spotify::spotify_api::SpotifyCanvasResult,
    },
    state::AppState,
};

use crate::{
    components::artwork::{artwork_tile_sized, ArtworkCache},
    state::{AppHandle, ToastSeverity, TrackSummary},
    theme::{icon_box, icon_box_px, with_alpha, AppTheme, IconSize, WaveIcon},
    views::navigation::Route,
};

#[derive(Clone, Debug, Default)]
struct CanvasResolution {
    animated: Option<AnimatedArtwork>,
    spotify: Option<SpotifyCanvasResult>,
    loading: bool,
}

/// Animated canvas / artwork backdrop view (1:1 port of `src/ui/canvas/CanvasPanel.svelte`).
pub struct CanvasView {
    pub theme: AppTheme,
    pub app_state: Arc<AppState>,
    pub app_handle: AppHandle,
    pub artwork: Entity<ArtworkCache>,
    pub current_track: Option<TrackSummary>,

    last_track_key: Option<String>,
    lookup_seq: u64,
    resolution: CanvasResolution,
}

impl CanvasView {
    pub fn new(
        theme: AppTheme,
        app_state: Arc<AppState>,
        app_handle: AppHandle,
        artwork: Entity<ArtworkCache>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial = app_state.playback.snapshot();
        let current_track = initial.current.as_ref().map(TrackSummary::from);
        let mut view = Self {
            theme,
            app_state,
            app_handle,
            artwork,
            current_track,
            last_track_key: None,
            lookup_seq: 0,
            resolution: CanvasResolution::default(),
        };
        view.sync_track_lookup(false, cx);
        view
    }

    fn track_lookup_key(track: &TrackSummary) -> String {
        format!(
            "{}|{}|{}",
            track.id,
            track.title.to_lowercase(),
            track.artist.to_lowercase()
        )
    }

    fn sync_track_lookup(&mut self, force: bool, cx: &mut Context<Self>) {
        let next_key = self.current_track.as_ref().map(Self::track_lookup_key);
        if !force && next_key == self.last_track_key {
            return;
        }
        self.last_track_key = next_key;
        self.lookup_seq = self.lookup_seq.wrapping_add(1);
        let seq = self.lookup_seq;

        let Some(track) = self.current_track.clone() else {
            self.resolution = CanvasResolution::default();
            return;
        };

        if track.is_podcast || !self.app_state.prefs.canvas_enabled() {
            self.resolution = CanvasResolution::default();
            return;
        }

        self.resolution = CanvasResolution {
            animated: None,
            spotify: None,
            loading: true,
        };

        let animated_svc = Arc::clone(&self.app_state.animated_artwork);
        let spotify_api = Arc::clone(&self.app_state.spotify_api);
        let spotify_enabled = self.app_state.prefs.spotify_canvas_enabled();
        let query = AnimatedArtworkQuery::new(&track.artist, &track.album, &track.title);
        let title = track.title.clone();
        let artist = track.artist.clone();
        let album_opt = (!track.album.trim().is_empty()).then(|| track.album.clone());
        let duration_ms = track.duration_ms as i64;

        cx.spawn(async move |this, cx| {
            let (animated, spotify) = if spotify_enabled {
                let anim_fut = animated_svc.lookup(&query);
                let sp_fut = spotify_api.canvas(&title, &artist, duration_ms, album_opt.as_deref());
                let (a, s) = tokio::join!(anim_fut, sp_fut);
                (a, Some(s))
            } else {
                (animated_svc.lookup(&query).await, None)
            };

            let _ = this.update(cx, |view, cx| {
                if view.lookup_seq != seq {
                    return;
                }
                view.resolution = CanvasResolution {
                    animated,
                    spotify,
                    loading: false,
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn primary_media_url(&self) -> Option<(String, &'static str)> {
        let prefer_spotify = self.app_state.prefs.prefer_spotify_canvas();
        let sp_clip = self
            .resolution
            .spotify
            .as_ref()
            .and_then(|r| r.clip.as_ref())
            .filter(|c| !c.url.trim().is_empty());
        let anim = self
            .resolution
            .animated
            .as_ref()
            .filter(|a| !a.url.trim().is_empty());

        if prefer_spotify {
            if let Some(clip) = sp_clip {
                return Some((clip.url.clone(), "Spotify Canvas"));
            }
        }
        if let Some(art) = anim {
            let label = match art.source {
                CanvasSource::Apple => "Apple Music Motion",
                CanvasSource::Tidal => "Tidal Video Cover",
                CanvasSource::Community => "Community Canvas",
            };
            return Some((art.url.clone(), label));
        }
        if let Some(clip) = sp_clip {
            return Some((clip.url.clone(), "Spotify Canvas"));
        }
        None
    }

    fn render_empty(&self) -> AnyElement {
        let theme = &self.theme;
        div()
            .flex_1()
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .p_6()
            .child(
                div()
                    .w(px(52.0))
                    .h(px(52.0))
                    .rounded(px(14.0))
                    .bg(theme.surface_overlay)
                    .border_1()
                    .border_color(theme.border)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon_box(
                        theme.icon(WaveIcon::Video),
                        IconSize::Xl,
                        theme.text_secondary,
                    )),
            )
            .child(
                div()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_primary)
                    .child("No active track"),
            )
            .child(
                div()
                    .text_size(px(11.5))
                    .text_center()
                    .text_color(theme.text_secondary)
                    .child("Start playing a song to view its Apple, Tidal, Spotify, or Community canvas."),
            )
            .into_any_element()
    }
}

impl Render for CanvasView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_track_lookup(false, cx);

        let theme = &self.theme;
        let hover_bg = theme.surface_hover;
        let canvas_enabled = self.app_state.prefs.canvas_enabled();

        let header = div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .pb_3()
            .child(
                div()
                    .text_size(px(14.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_primary)
                    .child("Canvas & Motion Art"),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .id("canvas-refresh-btn")
                            .w(px(28.0))
                            .h(px(28.0))
                            .rounded(px(6.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .tooltip(|w, cx| Tooltip::new("Refresh canvas lookup").build(w, cx))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.sync_track_lookup(true, cx);
                                    cx.notify();
                                }),
                            )
                            .child(icon_box_px(
                                theme.icon(WaveIcon::Refresh),
                                15.0,
                                theme.text_secondary,
                            )),
                    )
                    .child(
                        // Close canvas panel: 28px, radius 6, 15px glyph.
                        div()
                            .id("canvas-close-btn")
                            .w(px(28.0))
                            .h(px(28.0))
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
                                    this.app_handle.navigate(Route::Home, cx);
                                    cx.notify();
                                }),
                            )
                            .child(icon_box_px(
                                theme.icon(WaveIcon::Close),
                                15.0,
                                theme.text_secondary,
                            )),
                    ),
            );

        let Some(track) = self.current_track.clone() else {
            return div()
                .size_full()
                .p_4()
                .flex()
                .flex_col()
                .gap_3()
                .child(header)
                .child(self.render_empty())
                .into_any_element();
        };

        let media = self.primary_media_url();
        let (status_badge, status_color, status_detail) = if !canvas_enabled {
            (
                "Disabled",
                theme.text_tertiary,
                "Canvas & Motion Art is turned off in Settings.".to_string(),
            )
        } else if track.is_podcast {
            (
                "Poster Only",
                theme.text_secondary,
                "Podcast episodes use static episode artwork.".to_string(),
            )
        } else if self.resolution.loading {
            (
                "Searching…",
                theme.accent,
                "Looking up Apple, Tidal, Community & Spotify canvas…".to_string(),
            )
        } else if let Some((_, source_label)) = &media {
            (
                *source_label,
                theme.success,
                format!("Motion loop verified for \"{}\"", track.title),
            )
        } else {
            let sp_reason = self
                .resolution
                .spotify
                .as_ref()
                .map(|r| r.reason.as_str())
                .filter(|r| !r.is_empty())
                .unwrap_or("No animated canvas found; showing static cover artwork.");
            ("Static Poster", theme.text_secondary, sp_reason.to_string())
        };

        // Motion covers are 16:9; keep that ratio instead of forcing a square.
        let poster = artwork_tile_sized(
            &self.artwork,
            track.artwork_url.as_deref(),
            &track.title,
            290.0,
            290.0 * 9.0 / 16.0,
            12.0,
            theme,
            cx,
        );

        let preview_card = div()
            .relative()
            .w_full()
            .rounded(px(12.0))
            .overflow_hidden()
            .bg(theme.bg_base)
            .border_1()
            .border_color(theme.border)
            .flex()
            .flex_col()
            .items_center()
            .child(
                div()
                    .relative()
                    .w_full()
                    .p_3()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(poster)
                    .child(
                        div()
                            .absolute()
                            .top(px(18.0))
                            .right(px(18.0))
                            .px_2()
                            .py_0p5()
                            .rounded_full()
                            .bg(with_alpha(theme.bg_base, 0.82))
                            .border_1()
                            .border_color(with_alpha(status_color, 0.5))
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(status_color)
                            .child(status_badge),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .px_4()
                    .pb_3p5()
                    .pt_2()
                    .border_t_1()
                    .border_color(theme.border)
                    .bg(with_alpha(theme.bg_elevated, 0.9))
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(
                        div()
                            .truncate()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text_primary)
                            .child(track.title.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(11.5))
                            .text_color(theme.text_secondary)
                            .child(if track.album.trim().is_empty() {
                                track.artist.clone()
                            } else {
                                format!("{} · {}", track.artist, track.album)
                            }),
                    ),
            );

        let media_card = if let Some((url, source_label)) = media {
            let open_url = url.clone();
            let copy_url = url.clone();
            let fallback_url = self
                .resolution
                .animated
                .as_ref()
                .and_then(|a| a.fallback_url.clone())
                .filter(|u| !u.is_empty());
            let tall_url = self
                .resolution
                .animated
                .as_ref()
                .map(|a| a.url_tall.clone())
                .filter(|u| !u.is_empty());

            div()
                .w_full()
                .p_3p5()
                .rounded(px(12.0))
                .bg(theme.surface_overlay)
                .border_1()
                .border_color(theme.border)
                .flex()
                .flex_col()
                .gap_2p5()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .child(format!("{source_label} Stream")),
                        )
                        .child(
                            div()
                                .px_2()
                                .py_0p5()
                                .rounded_full()
                                .bg(with_alpha(theme.success, 0.14))
                                .text_size(px(10.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.success)
                                .child("Ready"),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .p_2()
                        .rounded(px(8.0))
                        .bg(theme.bg_base)
                        .border_1()
                        .border_color(theme.border)
                        .text_size(px(10.5))
                        .text_color(theme.text_secondary)
                        .truncate()
                        .child(url),
                )
                .when_some(tall_url, |el, tall| {
                    el.child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme.text_tertiary)
                            .truncate()
                            .child(format!("Portrait variant: {tall}")),
                    )
                })
                .when_some(fallback_url, |el, fb| {
                    el.child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme.text_tertiary)
                            .truncate()
                            .child(format!("Fallback MP4: {fb}")),
                    )
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .id("canvas-open-media-btn")
                                .flex_1()
                                .py_1p5()
                                .px_3()
                                .rounded(px(8.0))
                                .bg(theme.accent)
                                .text_color(theme.on_accent)
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_center()
                                .cursor_pointer()
                                .hover(|s| s.opacity(0.9))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |_, _, _, cx| {
                                        cx.stop_propagation();
                                        cx.open_url(&open_url);
                                    }),
                                )
                                .child("Open Canvas Media"),
                        )
                        .child(
                            div()
                                .id("canvas-copy-url-btn")
                                .py_1p5()
                                .px_3()
                                .rounded(px(8.0))
                                .border_1()
                                .border_color(theme.border)
                                .bg(theme.bg_elevated)
                                .text_color(theme.text_primary)
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            copy_url.clone(),
                                        ));
                                        this.app_handle.show_toast(
                                            ToastSeverity::Success,
                                            "Canvas URL copied".to_string(),
                                            None,
                                            cx,
                                        );
                                    }),
                                )
                                .child("Copy URL"),
                        ),
                )
        } else {
            div()
                .w_full()
                .p_3p5()
                .rounded(px(12.0))
                .bg(theme.surface_overlay)
                .border_1()
                .border_color(theme.border)
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_primary)
                        .child("Canvas Status"),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(theme.text_secondary)
                        .child(status_detail),
                )
        };

        div()
            .id("canvas-scroll-body")
            .size_full()
            .p_4()
            .flex()
            .flex_col()
            .gap_3p5()
            .min_h_0().scroll_y("scroll:views/canvas.rs:584")
            .child(header)
            .child(preview_card)
            .child(media_card)
            .into_any_element()
    }
}
