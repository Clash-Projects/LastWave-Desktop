//! Low-level painters for effects GPUI has no style primitive for:
//! tracked (letter-spaced) text (painted glyph by glyph) and tiled textures.
//! All of them draw in the paint phase through `canvas`, so there is no layout
//! thrash and no per-frame timer.

use std::sync::Arc;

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

fn shape_caption(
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
    fn rail_caption_matches_text_geometry_and_preserves_scroll_clicks(
        cx: &mut gpui::TestAppContext,
    ) {
        struct Page {
            legacy: bool,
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
                        .child(div().w_full().truncate().text_xs().child("Artist name"))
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
                            .child(div().h(px(152.0)).flex_shrink_0())
                            .child(label),
                    )
                    .child(div().h(px(500.0)).flex_shrink_0())
            }
        }
        let cx = cx.add_empty_window();
        let clicked = Rc::new(Cell::new(false));
        let scroll = ScrollHandle::new();
        let page = cx.new(|_| Page {
            legacy: true,
            scroll: scroll.clone(),
            clicked: clicked.clone(),
        });
        for width in [160.0, 148.0, 96.0, 320.0] {
            scroll.set_offset(point(px(0.0), px(0.0)));
            page.update(cx, |p, _| p.legacy = true);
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
