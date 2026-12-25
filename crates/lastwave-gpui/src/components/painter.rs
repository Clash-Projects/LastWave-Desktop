//! Low-level painters for effects GPUI has no style primitive for:
//! tracked (letter-spaced) text (painted glyph by glyph) and tiled textures.
//! All of them draw in the paint phase through `canvas`, so there is no layout
//! thrash and no per-frame timer.

use std::{
    collections::HashMap,
    hash::{Hash, Hasher},
    sync::Arc,
};

use gpui::{
    canvas, div, point, prelude::*, px, Bounds, Corners, Font, RenderImage, Rgba, ShapedLine,
    SharedString, TextRun,
};

/// A [`Font`] with the theme family and an explicit weight (GPUI's `Font` has
/// no `Default`, so callers shouldn't build one field by field).
pub fn font_with(family: impl Into<SharedString>, weight: gpui::FontWeight) -> Font {
    let mut font = gpui::font(family);
    font.weight = weight;
    font
}

/// Text with explicit letter spacing, shaped and painted one glyph at a time
/// (GPUI 0.2 has no `letter-spacing` style). Fills the available width and
/// clips like `truncate`; intended for headings, eyebrows and labels.
pub fn tracked_text(
    text: impl Into<SharedString>,
    font: Font,
    font_size: f32,
    tracking: f32,
    color: Rgba,
    line_height: f32,
) -> impl IntoElement {
    let text: SharedString = text.into();
    div().w_full().child(
        canvas(
            move |bounds, window, _cx| -> Vec<(ShapedLine, f32)> {
                if f32::from(bounds.size.width) <= 0.0 {
                    return Vec::new();
                }
                let mut out = Vec::new();
                let mut x = 0.0f32;
                for ch in text.chars() {
                    let s = ch.to_string();
                    let run = TextRun {
                        len: s.len(),
                        font: font.clone(),
                        color: color.into(),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    let line = window.text_system().shape_line(
                        SharedString::from(s),
                        px(font_size),
                        &[run],
                        None,
                    );
                    x += f32::from(line.width) + tracking;
                    out.push((line, x));
                }
                out
            },
            move |bounds, lines, window, cx| {
                for (line, x) in lines {
                    let advance = f32::from(line.width);
                    let origin = point(
                        bounds.origin.x + px(x - advance - tracking),
                        bounds.origin.y,
                    );
                    let _ = line.paint(origin, px(line_height), window, cx);
                }
            },
        )
        .w_full()
        .h(px(line_height)),
    )
}

/// Paint a small image texture repeated across the bounds at native size.
/// Used for the glass-stage dither grain, which has to stay pixel-fine.
pub fn tiled_image(image: Arc<RenderImage>, tile_size: f32) -> gpui::Div {
    div().absolute().inset_0().child(
        canvas(
            move |_bounds, _window, _cx| {},
            move |bounds, _, window, _cx| {
                let w = f32::from(bounds.size.width);
                let h = f32::from(bounds.size.height);
                if w <= 0.0 || h <= 0.0 || tile_size <= 0.0 {
                    return;
                }
                let origin_x = f32::from(bounds.origin.x);
                let origin_y = f32::from(bounds.origin.y);
                let cols = (w / tile_size).ceil() as i32;
                let rows = (h / tile_size).ceil() as i32;
                for row in 0..rows {
                    for col in 0..cols {
                        let x = origin_x + col as f32 * tile_size;
                        let y = origin_y + row as f32 * tile_size;
                        let tw = (origin_x + w - x).min(tile_size);
                        let th = (origin_y + h - y).min(tile_size);
                        if tw <= 0.0 || th <= 0.0 {
                            continue;
                        }
                        let _ = window.paint_image(
                            Bounds::new(point(px(x), px(y)), gpui::size(px(tw), px(th))),
                            Corners::default(),
                            image.clone(),
                            0,
                            false,
                        );
                    }
                }
            },
        )
        .absolute()
        .inset_0(),
    )
}

/// Fixed-height shelf captions avoid intrinsic measurement of every text node
/// while scrolling. Font metrics and truncation still follow the active theme.
#[derive(IntoElement)]
pub struct RailCaption {
    title: SharedString,
    subtitle: Option<SharedString>,
    title_color: Rgba,
    subtitle_color: Rgba,
    centered: bool,
}

pub fn rail_caption(
    title: impl Into<SharedString>,
    subtitle: Option<SharedString>,
    title_color: Rgba,
    subtitle_color: Rgba,
    centered: bool,
) -> RailCaption {
    RailCaption {
        title: title.into(),
        subtitle,
        title_color,
        subtitle_color,
        centered,
    }
}

impl gpui::RenderOnce for RailCaption {
    fn render(self, window: &mut gpui::Window, _: &mut gpui::App) -> impl IntoElement {
        let mut title_style = window.text_style();
        title_style.font_size = px(13.0).into();
        title_style.font_weight = gpui::FontWeight::SEMIBOLD;
        title_style.color = self.title_color.into();
        let mut subtitle_style = window.text_style();
        subtitle_style.font_size = gpui::rems(0.75).into();
        subtitle_style.color = self.subtitle_color.into();
        let rem_size = window.rem_size();
        let title_height = if self.title.is_empty() {
            px(0.0)
        } else {
            title_style
                .line_height
                .to_pixels(title_style.font_size, rem_size)
        };
        let subtitle_height = if self.subtitle.as_ref().is_some_and(|text| !text.is_empty()) {
            subtitle_style
                .line_height
                .to_pixels(subtitle_style.font_size, rem_size)
        } else {
            px(0.0)
        };
        let height = title_height
            + if self.subtitle.is_some() {
                subtitle_height
            } else {
                px(0.0)
            };
        let mut labels = vec![(self.title, title_style, title_height)];
        if let Some(subtitle) = self.subtitle {
            labels.push((subtitle, subtitle_style, subtitle_height));
        }
        canvas(
            move |bounds, window, cx| {
                labels
                    .into_iter()
                    .map(|(text, style, height)| {
                        (
                            shape_caption(text, &style, bounds.size.width, rem_size, window, cx),
                            height,
                        )
                    })
                    .collect::<Vec<_>>()
            },
            move |bounds, lines, window, cx| {
                window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
                    let mut origin = bounds.origin;
                    for (line, height) in lines {
                        let x = if self.centered {
                            (bounds.size.width - line.width).max(px(0.0)) / 2.0
                        } else {
                            px(0.0)
                        };
                        let _ = line.paint(origin + point(x, px(0.0)), height, window, cx);
                        origin.y += height;
                    }
                });
            },
        )
        .w_full()
        .h(height)
        .mt_2()
    }
}

/// A fixed-geometry shelf card body. Its artwork, title and subtitle share one
/// canvas, leaving the containing card responsible only for interaction.
#[derive(IntoElement)]
pub struct RailArtworkCaption {
    image: Arc<RenderImage>,
    image_opacity: f32,
    art_width: f32,
    art_height: f32,
    radius: f32,
    title: SharedString,
    subtitle: Option<SharedString>,
    title_color: Rgba,
    subtitle_color: Rgba,
    surface: Rgba,
    centered: bool,
}

#[allow(clippy::too_many_arguments)]
pub fn rail_artwork_caption(
    image: Arc<RenderImage>,
    image_opacity: f32,
    art_width: f32,
    art_height: f32,
    radius: f32,
    title: impl Into<SharedString>,
    subtitle: Option<SharedString>,
    title_color: Rgba,
    subtitle_color: Rgba,
    surface: Rgba,
    centered: bool,
) -> RailArtworkCaption {
    RailArtworkCaption {
        image,
        image_opacity,
        art_width,
        art_height,
        radius,
        title: title.into(),
        subtitle,
        title_color,
        subtitle_color,
        surface,
        centered,
    }
}

impl gpui::RenderOnce for RailArtworkCaption {
    fn render(self, window: &mut gpui::Window, _: &mut gpui::App) -> impl IntoElement {
        let mut title_style = window.text_style();
        title_style.font_size = px(13.0).into();
        title_style.font_weight = gpui::FontWeight::SEMIBOLD;
        title_style.color = self.title_color.into();
        let mut subtitle_style = window.text_style();
        subtitle_style.font_size = gpui::rems(0.75).into();
        subtitle_style.color = self.subtitle_color.into();
        let rem_size = window.rem_size();
        let title_height = title_style
            .line_height
            .to_pixels(title_style.font_size, rem_size);
        let subtitle_height = if self.subtitle.as_ref().is_some_and(|text| !text.is_empty()) {
            subtitle_style
                .line_height
                .to_pixels(subtitle_style.font_size, rem_size)
        } else {
            px(0.0)
        };
        let caption_height = title_height
            + if self.subtitle.is_some() {
                subtitle_height
            } else {
                px(0.0)
            };
        let total_height = px(self.art_height) + px(8.0) + caption_height;
        let title = self.title;
        let subtitle = self.subtitle;
        let image = self.image;
        let image_opacity = self.image_opacity.clamp(0.0, 1.0);
        let art_width = self.art_width;
        let art_height = self.art_height;
        let radius = self.radius.max(0.0).min(art_width.min(art_height) / 2.0);
        let surface = self.surface;
        let centered = self.centered;

        canvas(
            move |bounds, window, cx| {
                let title_line =
                    shape_caption(title, &title_style, bounds.size.width, rem_size, window, cx);
                let subtitle_line = subtitle.map(|subtitle| {
                    shape_caption(
                        subtitle,
                        &subtitle_style,
                        bounds.size.width,
                        rem_size,
                        window,
                        cx,
                    )
                });
                (title_line, subtitle_line)
            },
            move |bounds, (title_line, subtitle_line), window, cx| {
                window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
                    let width = f32::from(bounds.size.width).min(art_width);
                    let origin_x =
                        bounds.origin.x + px((f32::from(bounds.size.width) - width).max(0.0) / 2.0);
                    let art_bounds = Bounds::new(
                        point(origin_x, bounds.origin.y),
                        gpui::size(px(width), px(art_height)),
                    );
                    let corners = Corners::all(px(radius));
                    window.paint_quad(gpui::fill(art_bounds, surface).corner_radii(corners));
                    let _ = window.paint_image(art_bounds, corners, image, 0, false);
                    if image_opacity < 1.0 {
                        let fade = Rgba {
                            a: surface.a * (1.0 - image_opacity),
                            ..surface
                        };
                        window.paint_quad(gpui::fill(art_bounds, fade).corner_radii(corners));
                    }

                    let mut origin = bounds.origin + point(px(0.0), px(art_height + 8.0));
                    let title_x = if centered {
                        (bounds.size.width - title_line.width).max(px(0.0)) / 2.0
                    } else {
                        px(0.0)
                    };
                    let _ = title_line.paint(
                        origin + point(title_x, px(0.0)),
                        title_height,
                        window,
                        cx,
                    );
                    origin.y += title_height;
                    if let Some(line) = subtitle_line.filter(|_| subtitle_height > px(0.0)) {
                        let subtitle_x = if centered {
                            (bounds.size.width - line.width).max(px(0.0)) / 2.0
                        } else {
                            px(0.0)
                        };
                        let _ = line.paint(
                            origin + point(subtitle_x, px(0.0)),
                            subtitle_height,
                            window,
                            cx,
                        );
                    }
                });
            },
        )
        .w_full()
        .h(total_height)
    }
}

/// Lay out the two labels against the width left by the right-aligned time.
/// All three lines share the rail caption cache and inherit the theme font.
pub fn quick_pick_caption(
    title: SharedString,
    artist: SharedString,
    duration: SharedString,
    title_color: Rgba,
    artist_color: Rgba,
    time_color: Rgba,
) -> impl IntoElement {
    canvas(
        move |bounds, w, cx| {
            let rem = w.rem_size();
            let mut style = w.text_style();
            let weight = style.font_weight;
            let mut line =
                |text: SharedString, size: f32, color: Rgba, bold: bool, width: gpui::Pixels| {
                    style.font_size = px(size).into();
                    style.color = color.into();
                    style.font_weight = if bold {
                        gpui::FontWeight::SEMIBOLD
                    } else {
                        weight
                    };
                    let height = if text.is_empty() {
                        px(0.)
                    } else {
                        style.line_height.to_pixels(style.font_size, rem)
                    };
                    (
                        shape_caption(text, &style, width.max(px(0.)), rem, w, cx),
                        height,
                    )
                };
            let right = (bounds.size.width - px(8.)).max(px(0.));
            let time =
                (!duration.is_empty()).then(|| line(duration, 11., time_color, false, right));
            let width = time.as_ref().map_or(bounds.size.width, |(t, _)| {
                (right - t.width - rem * 0.625).max(px(0.))
            });
            let title = line(title, 13., title_color, true, width);
            let artist = line(artist, 11.5, artist_color, false, width);
            (title, artist, time, width, right)
        },
        |bounds, ((title, h1), (artist, h2), time, width, right), w, cx| {
            let labels = Bounds::new(bounds.origin, gpui::size(width, bounds.size.height));
            w.with_content_mask(Some(gpui::ContentMask { bounds: labels }), |w| {
                let origin = bounds.origin + point(px(0.), (bounds.size.height - h1 - h2) / 2.);
                let _ = title.paint(origin, h1, w, cx);
                let _ = artist.paint(origin + point(px(0.), h1), h2, w, cx);
            });
            if let Some((time, h)) = time {
                w.with_content_mask(Some(gpui::ContentMask { bounds }), |w| {
                    let _ = time.paint(
                        bounds.origin + point(right - time.width, (bounds.size.height - h) / 2.),
                        h,
                        w,
                        cx,
                    );
                });
            }
        },
    )
    .flex_1()
    .min_w_0()
    .h_full()
}

// Cache the completed, decorated line, including truncation. GPUI's shaping
// cache alone still requires walking/measuring the original text on every draw.
const CAPTION_CACHE_ENTRIES: usize = 512;
const CAPTION_CACHE_TEXT_BYTES: usize = 256 * 1024;
const CAPTION_CACHE_GLYPHS: usize = 64 * 1024;

#[derive(Clone, PartialEq, Eq)]
struct CaptionKey {
    window: gpui::WindowId,
    text: SharedString,
    run: TextRun,
    font_size: u32,
    width: u32,
    scale: u32,
}

impl Hash for CaptionKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.window.hash(state);
        self.text.hash(state);
        self.run.font.hash(state);
        self.font_size.hash(state);
        self.width.hash(state);
        self.scale.hash(state);
        // Decorations participate in equality; no lossy hash-only lookup.
    }
}

struct CachedCaption {
    line: Arc<ShapedLine>,
    last_used: u64,
    text_bytes: usize,
    glyphs: usize,
}

#[derive(Default)]
struct CaptionCache {
    entries: HashMap<CaptionKey, CachedCaption>,
    clock: u64,
    text_bytes: usize,
    glyphs: usize,
}

impl gpui::Global for CaptionCache {}

impl CaptionCache {
    fn get(&mut self, key: &CaptionKey) -> Option<Arc<ShapedLine>> {
        let entry = self.entries.get_mut(key)?;
        self.clock += 1;
        entry.last_used = self.clock;
        Some(entry.line.clone())
    }

    fn insert(&mut self, key: CaptionKey, line: Arc<ShapedLine>) {
        let text_bytes = key.text.len() + line.text.len();
        let glyphs = line.runs.iter().map(|run| run.glyphs.len()).sum::<usize>();
        // A single pathological label must not flush the working set.
        if text_bytes > CAPTION_CACHE_TEXT_BYTES / 8 || glyphs > CAPTION_CACHE_GLYPHS / 8 {
            return;
        }
        while self.entries.len() >= CAPTION_CACHE_ENTRIES
            || self.text_bytes + text_bytes > CAPTION_CACHE_TEXT_BYTES
            || self.glyphs + glyphs > CAPTION_CACHE_GLYPHS
        {
            let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, e)| e.last_used)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            let old = self.entries.remove(&oldest).unwrap();
            self.text_bytes -= old.text_bytes;
            self.glyphs -= old.glyphs;
        }
        self.clock += 1;
        self.text_bytes += text_bytes;
        self.glyphs += glyphs;
        self.entries.insert(
            key,
            CachedCaption {
                line,
                last_used: self.clock,
                text_bytes,
                glyphs,
            },
        );
    }
}

fn shape_caption(
    text: SharedString,
    style: &gpui::TextStyle,
    width: gpui::Pixels,
    rem_size: gpui::Pixels,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) -> Arc<ShapedLine> {
    // Keep the exact layout width: rounding upward can change truncation at a
    // glyph boundary. Scroll translation is deliberately absent from the key.
    let key = CaptionKey {
        window: window.window_handle().window_id(),
        text: text.clone(),
        run: style.to_run(text.len()),
        font_size: f32::from(style.font_size.to_pixels(rem_size)).to_bits(),
        width: f32::from(width).to_bits(),
        scale: window.scale_factor().to_bits(),
    };
    if let Some(line) = cx.default_global::<CaptionCache>().get(&key) {
        return line;
    }
    let line = Arc::new(shape_caption_uncached(
        text, style, width, rem_size, window, cx,
    ));
    cx.default_global::<CaptionCache>()
        .insert(key, line.clone());
    line
}

fn shape_caption_uncached(
    text: SharedString,
    style: &gpui::TextStyle,
    width: gpui::Pixels,
    rem_size: gpui::Pixels,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) -> ShapedLine {
    let font_size = style.font_size.to_pixels(rem_size);
    let text = if text.contains(['\n', '\r']) {
        text.replace(['\n', '\r'], " ").into()
    } else {
        text
    };
    let mut runs = vec![style.to_run(text.len())];
    let text = cx
        .text_system()
        .line_wrapper(style.font(), font_size)
        .truncate_line(text, width, "…", &mut runs);
    window
        .text_system()
        .shape_line(text, font_size, &runs, None)
}

#[cfg(test)]
mod caption_tests {
    use super::*;
    use gpui::{size, MouseButton, MouseDownEvent, ScrollDelta, ScrollHandle, ScrollWheelEvent};
    use std::{cell::Cell, rc::Rc};

    #[gpui::test]
    fn caption_cache_reuses_lines_and_invalidates_layout_inputs(cx: &mut gpui::TestAppContext) {
        let cx = cx.add_empty_window();
        cx.update(|window, cx| {
            let style = window.text_style();
            let text: SharedString = "A multilingual 日本語 संगीत caption".into();
            let rem = window.rem_size();
            let first = shape_caption(text.clone(), &style, px(80.0), rem, window, cx);
            let again = shape_caption(text.clone(), &style, px(80.0), rem, window, cx);
            assert!(Arc::ptr_eq(&first, &again));
            let key = cx
                .global::<CaptionCache>()
                .entries
                .keys()
                .next()
                .unwrap()
                .clone();
            for changed in [
                CaptionKey {
                    scale: (f32::from_bits(key.scale) + 1.0).to_bits(),
                    ..key.clone()
                },
                CaptionKey {
                    window: (key.window.as_u64() + 1).into(),
                    ..key.clone()
                },
                CaptionKey {
                    width: 80.25f32.to_bits(),
                    ..key.clone()
                },
            ] {
                assert!(cx.default_global::<CaptionCache>().get(&changed).is_none());
            }
            let wide = shape_caption(text.clone(), &style, px(800.0), rem, window, cx);
            assert_eq!(wide.text, text);
            assert!(!Arc::ptr_eq(&first, &wide));
            let mut changed = style.clone();
            changed.color = gpui::rgb(0xff0000).into();
            assert!(!Arc::ptr_eq(
                &first,
                &shape_caption(text.clone(), &changed, px(80.0), rem, window, cx)
            ));
            changed = style.clone();
            changed.font_weight = gpui::FontWeight::BOLD;
            assert!(!Arc::ptr_eq(
                &first,
                &shape_caption(text.clone(), &changed, px(80.0), rem, window, cx)
            ));
            changed = style.clone();
            changed.font_size = px(22.0).into();
            assert!(!Arc::ptr_eq(
                &first,
                &shape_caption(text.clone(), &changed, px(80.0), rem, window, cx)
            ));
            // Exercise real eviction, then return to the original caption.
            for i in 0..CAPTION_CACHE_ENTRIES + 20 {
                shape_caption(
                    format!("Caption {i}").into(),
                    &style,
                    px(80.0),
                    rem,
                    window,
                    cx,
                );
            }
            let cache = cx.global::<CaptionCache>();
            assert!(cache.entries.len() <= CAPTION_CACHE_ENTRIES);
            assert!(cache.text_bytes <= CAPTION_CACHE_TEXT_BYTES);
            assert!(cache.glyphs <= CAPTION_CACHE_GLYPHS);
            // Oversized source labels are rendered but never retained, even
            // when truncation makes their shaped result small.
            let before = cache.entries.len();
            shape_caption(
                "X".repeat(CAPTION_CACHE_TEXT_BYTES).into(),
                &style,
                px(80.0),
                rem,
                window,
                cx,
            );
            assert_eq!(cx.global::<CaptionCache>().entries.len(), before);
            let returned = shape_caption(text, &style, px(80.0), rem, window, cx);
            assert_eq!(returned.text, first.text);
            assert!(!Arc::ptr_eq(&first, &returned));
        });
    }

    #[gpui::test]
    fn scrolling_artwork_keeps_its_first_pixel_row(cx: &mut gpui::TestAppContext) {
        struct Page {
            scroll: ScrollHandle,
            image: Arc<RenderImage>,
        }
        impl gpui::Render for Page {
            fn render(
                &mut self,
                _: &mut gpui::Window,
                _: &mut gpui::Context<Self>,
            ) -> impl IntoElement {
                div()
                    .id("artwork-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(div().h(px(480.)))
                    .child(div().w(px(152.)).debug_selector(|| "cover".into()).child(
                        rail_artwork_caption(
                            self.image.clone(),
                            0.8,
                            152.,
                            152.,
                            12.,
                            "Title",
                            Some("Artist".into()),
                            gpui::rgb(0xffffff),
                            gpui::rgb(0xaaaaaa),
                            gpui::rgb(0x303030),
                            false,
                        ),
                    ))
                    .child(div().h(px(900.)))
            }
        }
        let scroll = ScrollHandle::new();
        let (_, cx) = cx.add_window_view(|_, _| Page {
            scroll: scroll.clone(),
            image: Arc::new(RenderImage::new(vec![image::Frame::new(
                image::RgbaImage::new(2, 2),
            )])),
        });
        for (scale, height) in [(1.25, 800.), (1.5, 720.), (2., 640.)] {
            cx.simulate_resize(size(px(600.), px(height)));
            cx.update(|window, _| window.set_test_scale_factor(scale));
            let draw = |cx: &mut gpui::VisualTestContext| {
                cx.update(|window, cx| {
                    let _ = window.draw(cx);
                    window.debug_image_bounds().next().unwrap()
                })
            };
            scroll.set_offset(point(px(0.), px(0.)));
            draw(cx);
            cx.simulate_event(ScrollWheelEvent {
                position: point(px(40.), px(300.)),
                delta: ScrollDelta::Pixels(point(px(0.), px(-160.))),
                ..Default::default()
            });
            assert_eq!(scroll.offset().y, px(-160.));
            // Fractional easing steps and a repeated draw at rest, with the
            // cover near the middle of the viewport and no ancestor clipping.
            for offset in [160., 160.2, 160.8, 161.6, 162.4, 163.2, 163.2] {
                scroll.set_offset(point(px(0.), px(-offset)));
                let (image, clip) = draw(cx);
                let top = cx.debug_bounds("cover").unwrap().top().scale(scale);
                assert!(
                    image.top() + gpui::ScaledPixels::from(0.5) >= clip.top(),
                    "first pixel center clipped at {scale}×, offset {offset}: {image:?} {clip:?}"
                );
                assert_eq!(image.top(), top.round());
                assert_eq!(image.size.height, px(152.).scale(scale));
            }
            scroll.set_offset(point(px(0.), px(-510.)));
            let (image, clip) = draw(cx);
            assert!(image.top() < clip.top());
            assert_eq!(clip.top(), gpui::ScaledPixels::default());
        }
    }

    #[gpui::test]
    fn rail_caption_matches_text_geometry_and_preserves_scroll_clicks(
        cx: &mut gpui::TestAppContext,
    ) {
        struct Page {
            legacy: bool,
            direct_art: bool,
            image: Arc<RenderImage>,
            scroll: ScrollHandle,
            clicked: Rc<Cell<bool>>,
        }
        impl gpui::Render for Page {
            fn render(
                &mut self,
                _: &mut gpui::Window,
                _: &mut gpui::Context<Self>,
            ) -> impl IntoElement {
                let clicked = self.clicked.clone();
                let image = self.image.clone();
                let label = if self.legacy {
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .mt_2()
                                .w_full()
                                .truncate()
                                .text_size(px(13.0))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child("A long title with 日本語 and संगीत"),
                        )
                        .child(div().w_full().truncate().text_size(px(11.5)).child("Artist name"))
                        .into_any_element()
                } else {
                    rail_caption(
                        "A long title with 日本語 and संगीत",
                        Some("Artist name".into()),
                        gpui::rgb(0xffffff),
                        gpui::rgb(0xaaaaaa),
                        true,
                    )
                    .into_any_element()
                };
                let body = if self.direct_art {
                    rail_artwork_caption(
                        image,
                        0.8,
                        152.0,
                        152.0,
                        12.0,
                        "A long title with 日本語 and संगीत",
                        Some("Artist name".into()),
                        gpui::rgb(0xffffff),
                        gpui::rgb(0xaaaaaa),
                        gpui::rgb(0x303030),
                        true,
                    )
                    .into_any_element()
                } else {
                    div().h(px(152.0)).flex_shrink_0().into_any_element()
                };
                let body = if self.direct_art {
                    body
                } else {
                    div()
                        .flex()
                        .flex_col()
                        .child(body)
                        .child(label)
                        .into_any_element()
                };
                div()
                    .id("caption-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .line_height(gpui::DefiniteLength::Fraction(1.5))
                    .child(
                        div()
                            .id("caption-card")
                            .debug_selector(|| "caption-card".into())
                            .w_full()
                            .flex()
                            .flex_col()
                            .on_mouse_down(MouseButton::Left, move |_, _, _| clicked.set(true))
                            .child(body),
                    )
                    .child(div().h(px(500.0)).flex_shrink_0())
            }
        }
        let cx = cx.add_empty_window();
        let clicked = Rc::new(Cell::new(false));
        let scroll = ScrollHandle::new();
        let image = Arc::new(RenderImage::new(vec![image::Frame::new(
            image::RgbaImage::from_pixel(2, 2, image::Rgba([90, 120, 180, 255])),
        )]));
        let page = cx.new(|_| Page {
            legacy: true,
            direct_art: false,
            image,
            scroll: scroll.clone(),
            clicked: clicked.clone(),
        });
        for width in [160.0, 148.0, 96.0, 320.0] {
            scroll.set_offset(point(px(0.0), px(0.0)));
            page.update(cx, |p, _| {
                p.legacy = true;
                p.direct_art = false;
            });
            cx.draw(
                point(px(0.0), px(0.0)),
                size(px(width), px(250.0)),
                |_, _| page.clone(),
            );
            let legacy = cx.debug_bounds("caption-card").unwrap();
            let max_scroll = scroll.max_offset();
            page.update(cx, |p, _| p.legacy = false);
            cx.draw(
                point(px(0.0), px(0.0)),
                size(px(width), px(250.0)),
                |_, _| page.clone(),
            );
            assert_eq!(cx.debug_bounds("caption-card").unwrap(), legacy);
            assert_eq!(scroll.max_offset(), max_scroll);
            page.update(cx, |p, _| p.direct_art = true);
            cx.draw(
                point(px(0.0), px(0.0)),
                size(px(width), px(250.0)),
                |_, _| page.clone(),
            );
            assert_eq!(cx.debug_bounds("caption-card").unwrap(), legacy);
            assert_eq!(scroll.max_offset(), max_scroll);
            cx.simulate_event(ScrollWheelEvent {
                position: point(px(20.0), px(20.0)),
                delta: ScrollDelta::Pixels(point(px(0.0), px(-80.0))),
                ..Default::default()
            });
            cx.draw(
                point(px(0.0), px(0.0)),
                size(px(width), px(250.0)),
                |_, _| page.clone(),
            );
            assert_eq!(scroll.offset().y, px(-80.0));
            assert_eq!(cx.debug_bounds("caption-card").unwrap().origin.y, px(-80.0));
            clicked.set(false);
            cx.simulate_event(MouseDownEvent {
                position: point(px(20.0), px(100.0)),
                button: MouseButton::Left,
                ..Default::default()
            });
            assert!(clicked.get());
            clicked.set(false);
            cx.simulate_event(MouseDownEvent {
                position: point(px(20.0), px(230.0)),
                button: MouseButton::Left,
                ..Default::default()
            });
            assert!(
                !clicked.get(),
                "card must not receive clicks outside its scrolled bounds"
            );
        }
        cx.update(|window, cx| {
            let mut style = window.text_style();
            style.font_size = px(13.0).into();
            for text in ["Long Unicode 日本語 संगीत title", "", "New\nline\rtitle"] {
                let narrow =
                    shape_caption(text.into(), &style, px(80.0), window.rem_size(), window, cx);
                let wide = shape_caption(
                    text.into(),
                    &style,
                    px(800.0),
                    window.rem_size(),
                    window,
                    cx,
                );
                assert!(!narrow.text.contains(['\n', '\r']));
                if !text.is_empty() {
                    assert!(narrow.text.ends_with('…'));
                }
                assert_eq!(wide.text.as_ref(), text.replace(['\n', '\r'], " "));
            }
        });
    }
}
