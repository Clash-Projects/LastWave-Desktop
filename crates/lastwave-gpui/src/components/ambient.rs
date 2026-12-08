//! Ambient theme backdrop made from layered gradients.

use gpui::{div, linear_color_stop, linear_gradient, prelude::*, AnyElement, Rgba};

use crate::{
    components::painter::radial_wash,
    theme::{with_alpha, AppTheme},
};

/// Full-bleed ambient wash: soft radial blobs (painted, since GPUI has no
/// radial gradient primitive) over a pair of directional tints, plus a bottom
/// vignette that keeps foreground text legible. `intensity` is clamped to
/// `0..=1`.
pub fn ambient_backdrop(theme: &AppTheme, tint: Rgba, intensity: f32) -> AnyElement {
    let i = intensity.clamp(0.0, 1.0);
    let primary = with_alpha(tint, 0.14 * i);
    let counter = with_alpha(theme.karaoke_active_word, 0.08 * i);
    let clear = with_alpha(tint, 0.0);
    let vignette = with_alpha(theme.bg_base, (0.55 * i).clamp(0.0, 0.8));
    let vignette_clear = with_alpha(theme.bg_base, 0.0);

    div()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .bottom_0()
        .overflow_hidden()
        // Mesh-like colour pools, matching AmbientStage's aura blobs.
        .child(radial_wash(
            with_alpha(tint, 0.26 * i),
            (0.28, 0.18),
            0.9,
        ))
        .child(radial_wash(
            with_alpha(theme.karaoke_active_word, 0.14 * i),
            (0.78, 0.82),
            0.8,
        ))
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .bottom_0()
                .bg(linear_gradient(
                    135.0,
                    linear_color_stop(primary, 0.0),
                    linear_color_stop(clear, 0.72),
                )),
        )
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .bottom_0()
                .bg(linear_gradient(
                    315.0,
                    linear_color_stop(counter, 0.0),
                    linear_color_stop(clear, 0.65),
                )),
        )
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .bottom_0()
                .bg(linear_gradient(
                    180.0,
                    linear_color_stop(vignette_clear, 0.35),
                    linear_color_stop(vignette, 1.0),
                )),
        )
        .into_any_element()
}
