//! Ambient theme backdrop with the radial pools baked into one cached sprite.

use std::sync::Arc;

use gpui::{
    canvas, div, linear_color_stop, linear_gradient, prelude::*, AnyElement, Corners, RenderImage,
    Rgba,
};

use crate::theme::{with_alpha, AppTheme};

// These are low-frequency washes, so bilinear upscaling needs very few texels.
// A 256px edge also bounds rebaking during the Now Playing palette cross-fade.
const TEXTURE_EDGE: u32 = 256;

#[derive(Clone, Copy, PartialEq)]
struct PoolStyle {
    colors: [Rgba; 3],
    phase: f32,
}

#[derive(Default)]
struct PoolTexture {
    key: Option<(PoolStyle, (u32, u32))>,
    image: Option<Arc<RenderImage>>,
}

#[derive(Clone, Copy)]
struct RadialPool {
    color: Rgba,
    center: (f32, f32),
    radius: f32,
}

fn texture_size(width: f32, height: f32) -> (u32, u32) {
    let scale = TEXTURE_EDGE as f32 / width.max(height).max(1.0);
    (
        (width * scale).round().clamp(1.0, TEXTURE_EDGE as f32) as u32,
        (height * scale).round().clamp(1.0, TEXTURE_EDGE as f32) as u32,
    )
}

fn radial_pools(style: PoolStyle, size: (u32, u32)) -> [RadialPool; 3] {
    let w = size.0 as f32;
    let h = size.1 as f32;
    let a = style.phase.sin();
    let b = style.phase.cos();
    [
        (style.colors[0], (0.28 + 0.05 * a, 0.18 + 0.04 * b), 0.9),
        (style.colors[1], (0.78 - 0.04 * b, 0.82 + 0.03 * a), 0.8),
        (style.colors[2], (0.5 + 0.08 * b, 0.55 + 0.06 * a), 0.7),
    ]
    .map(|(color, center, radius_frac)| {
        let center = (w * center.0, h * center.1);
        let far_x = center.0.max(w - center.0);
        let far_y = center.1.max(h - center.1);
        RadialPool {
            color,
            center,
            radius: far_x.hypot(far_y) * radius_frac,
        }
    })
}

fn pool_pixel(pools: &[RadialPool; 3], x: f32, y: f32) -> [u8; 4] {
    // Composite in premultiplied form, then store straight BGRA as expected by
    // GPUI's image atlas. The order matches the original three radial layers.
    let mut rgb = [0.0; 3];
    let mut alpha = 0.0;
    for pool in pools {
        let distance = (x - pool.center.0).hypot(y - pool.center.1);
        let a = pool.color.a * (1.0 - distance / pool.radius).clamp(0.0, 1.0);
        for (dst, src) in rgb
            .iter_mut()
            .zip([pool.color.r, pool.color.g, pool.color.b])
        {
            *dst = src * a + *dst * (1.0 - a);
        }
        alpha = a + alpha * (1.0 - a);
    }
    if alpha <= 0.0 {
        return [0; 4];
    }
    let byte = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
    [
        byte(rgb[2] / alpha),
        byte(rgb[1] / alpha),
        byte(rgb[0] / alpha),
        byte(alpha),
    ]
}

fn bake_pools(style: PoolStyle, size: (u32, u32)) -> image::RgbaImage {
    let pools = radial_pools(style, size);
    image::RgbaImage::from_fn(size.0, size.1, |x, y| {
        image::Rgba(pool_pixel(&pools, x as f32 + 0.5, y as f32 + 0.5))
    })
}

fn cached_pools(style: PoolStyle) -> impl IntoElement {
    canvas(
        move |bounds, window, cx| {
            let width = f32::from(bounds.size.width);
            let height = f32::from(bounds.size.height);
            if width <= 0.0 || height <= 0.0 {
                return None;
            }
            let size = texture_size(width, height);
            let cache = window.use_keyed_state("ambient-pool-texture", cx, |window, cx| {
                cx.on_release_in(window, |cache: &mut PoolTexture, window, cx| {
                    if let Some(image) = cache.image.take() {
                        cx.drop_image(image, Some(window));
                    }
                })
                .detach();
                PoolTexture::default()
            });
            cache.update(cx, |cache, cx| {
                let key = (style, size);
                if cache.key != Some(key) {
                    // Drift and palette changes replace the old atlas entry;
                    // retaining every phase would grow GPU memory indefinitely.
                    if let Some(old) = cache.image.take() {
                        cx.drop_image(old, Some(window));
                    }
                    cache.image = Some(Arc::new(RenderImage::new(vec![image::Frame::new(
                        bake_pools(style, size),
                    )])));
                    cache.key = Some(key);
                }
                cache.image.clone()
            })
        },
        |bounds, image, window, _| {
            if let Some(image) = image {
                let _ = window.paint_image(bounds, Corners::default(), image, 0, false);
            }
        },
    )
    .absolute()
    .inset_0()
}

/// Full-bleed ambient wash: soft radial colour pools over directional tints, plus a
/// bottom vignette that keeps foreground text legible. `intensity` is clamped
/// to `0..=1`; `phase` (radians) slowly drifts the pools so the stage breathes
/// with the music.
///
/// GPUI's view cache replays drawing primitives; it does not cache a rendered
/// framebuffer. Drawing each pool as 48 translucent circles therefore shaded
/// the window up to 144 times on *every* hover/scroll/lyric frame. Baking all
/// three pools together leaves one sprite, reused until its inputs change.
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

    div()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .bottom_0()
        .overflow_hidden()
        .child(cached_pools(PoolStyle {
            colors: [
                with_alpha(primary, 0.30 * i),
                with_alpha(counter, 0.18 * i),
                with_alpha(deep, 0.22 * i),
            ],
            phase,
        }))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pool_texture_stays_within_the_edge_budget() {
        assert_eq!(texture_size(1920.0, 1080.0), (256, 144));
        assert_eq!(texture_size(320.0, 720.0), (114, 256));
        assert_eq!(texture_size(0.0, 0.0), (1, 1));
    }

    #[test]
    fn baked_texture_falls_off_toward_the_corner() {
        let style = PoolStyle {
            colors: [gpui::rgb(0xffffff).into(); 3],
            phase: 0.0,
        };
        let image = bake_pools(style, (32, 24));
        assert_eq!(image.dimensions(), (32, 24));
        assert!(image.get_pixel(16, 12).0[3] > image.get_pixel(31, 23).0[3]);
    }

    #[test]
    fn pool_pixels_keep_alpha_and_bgra_channel_order() {
        let style = PoolStyle {
            colors: [
                Rgba {
                    r: 1.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.4,
                },
                Rgba {
                    r: 0.0,
                    g: 1.0,
                    b: 0.0,
                    a: 0.0,
                },
                Rgba {
                    r: 0.0,
                    g: 0.0,
                    b: 1.0,
                    a: 0.0,
                },
            ],
            phase: 0.0,
        };
        let pools = radial_pools(style, (100, 100));
        let pixel = pool_pixel(&pools, pools[0].center.0, pools[0].center.1);
        assert_eq!(pixel, [0, 0, 255, 102]);
    }

    #[test]
    fn overlapping_pools_preserve_source_over_blending() {
        let pool = |color| RadialPool {
            color,
            center: (0.0, 0.0),
            radius: 1.0,
        };
        let pools = [
            pool(with_alpha(gpui::rgb(0xff0000).into(), 0.5)),
            pool(with_alpha(gpui::rgb(0x0000ff).into(), 0.5)),
            pool(Rgba::default()),
        ];
        // Half blue over half red has alpha .75, with twice as much blue as red.
        assert_eq!(pool_pixel(&pools, 0.0, 0.0), [170, 0, 85, 191]);
    }
}
