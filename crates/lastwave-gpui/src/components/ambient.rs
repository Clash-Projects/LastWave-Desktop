//! Ambient theme backdrop made from layered gradients.

use gpui::{div, linear_color_stop, linear_gradient, prelude::*, AnyElement, Rgba};

use crate::{
    components::painter::radial_wash,
    theme::{with_alpha, AppTheme},
};

/// Full-bleed ambient wash: soft radial colour pools (painted, since GPUI has
/// no radial gradient primitive) over a pair of directional tints, plus a
/// bottom vignette that keeps foreground text legible. `intensity` is clamped
/// to `0..=1`; `phase` (radians) slowly drifts the pools so the stage breathes
/// with the music.
pub fn ambient_backdrop(
    theme: &AppTheme,
    primary: Rgba,
    counter: Rgba,
    deep: Rgba,
    intensity: f32,
    phase: f32,
) -> AnyElement {
    let i = intensity.clamp(0.0, 1.0);
    let clear = with_alpha(primary, 0.0);
    let vignette = with_alpha(theme.bg_base, (0.55 * i).clamp(0.0, 0.8));
    let vignette_clear = with_alpha(theme.bg_base, 0.0);
    let drift_a = phase.sin();
    let drift_b = phase.cos();

    div()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .bottom_0()
        .overflow_hidden()
        // Mesh-like colour pools, matching AmbientStage's aura blobs.
        .child(radial_wash(
            with_alpha(primary, 0.30 * i),
            (0.28 + 0.05 * drift_a, 0.18 + 0.04 * drift_b),
            0.9,
        ))
        .child(radial_wash(
            with_alpha(counter, 0.18 * i),
            (0.78 - 0.04 * drift_b, 0.82 + 0.03 * drift_a),
            0.8,
        ))
        .child(radial_wash(
            with_alpha(deep, 0.22 * i),
            (0.5 + 0.08 * drift_b, 0.55 + 0.06 * drift_a),
            0.7,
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
                    linear_color_stop(with_alpha(primary, 0.12 * i), 0.0),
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
                    linear_color_stop(with_alpha(counter, 0.07 * i), 0.0),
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
