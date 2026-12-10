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
