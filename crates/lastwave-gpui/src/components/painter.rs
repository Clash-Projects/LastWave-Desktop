//! Low-level painters for effects GPUI has no style primitive for:
//! radial gradients (painted as stacked circles), tracked (letter-spaced)
//! text (painted glyph by glyph) and tiled textures. All of them draw in the
//! paint phase through `canvas`, so there is no layout thrash and no
//! per-frame timer.

use std::sync::Arc;

use gpui::{
    canvas, div, point, prelude::*, px, Bounds, Corners, Font, RenderImage, Rgba, ShapedLine,
    SharedString, TextRun,
};

use crate::theme::with_alpha;

/// Enough rings that the alpha steps read as a continuous falloff at 30% ink.
const RADIAL_RINGS: usize = 48;

/// A soft radial wash of `color`, centred at `(cx, cy)` (fractions of the
/// bounds) and fading to transparent at `radius_frac` of the shorter side.
///
/// GPUI only exposes linear gradients, so this paints concentric circles from
/// the outside in, each ring's alpha solved so the accumulated result equals a
/// linear falloff (`a_i = (T_i - T_{i+1}) / (1 - T_{i+1})`).
pub fn radial_wash(color: Rgba, center: (f32, f32), radius_frac: f32) -> impl IntoElement {
    let max_alpha = color.a.clamp(0.0, 1.0);
    div().absolute().inset_0().child(
        canvas(
            move |_bounds, _window, _cx| {},
            move |bounds, _, window, _cx| {
                let w = f32::from(bounds.size.width);
                let h = f32::from(bounds.size.height);
                if w <= 0.0 || h <= 0.0 || max_alpha <= 0.0 {
                    return;
                }
                let origin_x = f32::from(bounds.origin.x);
                let origin_y = f32::from(bounds.origin.y);
                let centre_x = origin_x + w * center.0;
                let centre_y = origin_y + h * center.1;
                // Cover the farthest corner so the wash never ends in a hard disc.
                let far_x = centre_x.max(origin_x + w - centre_x);
                let far_y = centre_y.max(origin_y + h - centre_y);
                let max_r =
                    (far_x * far_x + far_y * far_y).sqrt() * radius_frac.clamp(0.05, 2.0);

                for i in (0..RADIAL_RINGS).rev() {
                    let t_next = (i + 1) as f32 / RADIAL_RINGS as f32;
                    let t = i as f32 / RADIAL_RINGS as f32;
                    // Target alpha at this ring (linear falloff to 0 at the edge).
                    let target_next = max_alpha * (1.0 - t_next);
                    let target = max_alpha * (1.0 - t);
                    let ring_alpha = ring_alpha(target, target_next);
                    if ring_alpha <= 0.0 {
                        continue;
                    }
                    let r = max_r * ((i + 1) as f32 / RADIAL_RINGS as f32);
                    let ring = gpui::fill(
                        Bounds::new(
                            point(px(centre_x - r), px(centre_y - r)),
                            gpui::size(px(r * 2.0), px(r * 2.0)),
                        ),
                        with_alpha(color, ring_alpha),
                    )
                    .corner_radii(Corners::all(px(r)));
                    window.paint_quad(ring);
                }
            },
        )
        .absolute()
        .inset_0(),
    )
}

/// A [`Font`] with the theme family and an explicit weight (GPUI's `Font` has
/// no `Default`, so callers shouldn't build one field by field).
pub fn font_with(family: impl Into<SharedString>, weight: gpui::FontWeight) -> Font {
    let mut font = gpui::font(family);
    font.weight = weight;
    font
}

/// Alpha for one ring of a radial falloff: painting it over an accumulated
/// `target_next` yields exactly `target`
/// (`a = (T - T_next) / (1 - T_next)`).
fn ring_alpha(target: f32, target_next: f32) -> f32 {
    if target_next >= 1.0 {
        0.0
    } else {
        ((target - target_next) / (1.0 - target_next)).clamp(0.0, 1.0)
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rings_compose_back_to_the_target_falloff() {
        let max_alpha = 0.26f32;
        let rings = RADIAL_RINGS;
        let mut accumulated = 0.0f32;
        for i in (0..rings).rev() {
            let t_next = (i + 1) as f32 / rings as f32;
            let t = i as f32 / rings as f32;
            let a = ring_alpha(max_alpha * (1.0 - t), max_alpha * (1.0 - t_next));
            accumulated = a + accumulated * (1.0 - a);
        }
        assert!(
            (accumulated - max_alpha).abs() < 1e-4,
            "centre alpha {accumulated} should equal {max_alpha}"
        );
    }

    #[test]
    fn ring_alpha_is_zero_at_the_edge() {
        assert_eq!(ring_alpha(0.0, 0.0), 0.0);
        // Fully opaque inner target: the ring must not divide by zero.
        assert_eq!(ring_alpha(1.0, 1.0), 0.0);
    }
}
