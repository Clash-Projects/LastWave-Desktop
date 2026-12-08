//! Cover-derived colour palette (port of the reference
//! `src/ui/theme/artworkPalette.ts` + `artworkPalette.svelte.ts` sampling):
//! a 32px-scale histogram over hue buckets, used by the ambient stage so the
//! wash follows the artwork instead of the theme accent.

use gpui::{Hsla, Rgba};

use crate::theme::AppTheme;

/// Cover colours, as Flutter's `ArtworkPalette` (the subset the theme reads).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ArtworkPalette {
    /// Most common hue on the cover (or its overall average when it has none).
    pub primary: Rgba,
    /// The hue with the most vivid pixels.
    pub vibrant: Rgba,
    /// Average of the cover's dark pixels.
    pub dark_muted: Rgba,
    /// Average of the cover's light pixels (ambient scrim depth).
    pub light: Rgba,
}

const BUCKETS: usize = 12;
const CHROMA_MIN: f32 = 0.18;

fn rgb(r: f32, g: f32, b: f32) -> Rgba {
    Rgba {
        r: (r / 255.0).clamp(0.0, 1.0),
        g: (g / 255.0).clamp(0.0, 1.0),
        b: (b / 255.0).clamp(0.0, 1.0),
        a: 1.0,
    }
}

fn avg(sum: [f32; 3], n: f32) -> Rgba {
    if n <= 0.0 {
        return Rgba::default();
    }
    rgb(sum[0] / n, sum[1] / n, sum[2] / n)
}

fn hsl(color: Rgba) -> Hsla {
    Hsla::from(color)
}

impl ArtworkPalette {
    /// Theme-derived fallback while no cover is loaded: keeps the ambient
    /// stage in the same family as the rest of the shell.
    pub fn seeded(theme: &AppTheme) -> Self {
        Self {
            primary: theme.accent,
            vibrant: theme.accent,
            dark_muted: theme.bg_base,
            light: theme.karaoke_active_word,
        }
    }

    pub fn lerp(a: Self, b: Self, t: f32) -> Self {
        Self {
            primary: crate::theme::lerp_rgba(a.primary, b.primary, t),
            vibrant: crate::theme::lerp_rgba(a.vibrant, b.vibrant, t),
            dark_muted: crate::theme::lerp_rgba(a.dark_muted, b.dark_muted, t),
            light: crate::theme::lerp_rgba(a.light, b.light, t),
        }
    }
}

/// Palette from RGBA pixels (a small downscaled cover); `None` when nothing
/// opaque was sampled.
pub fn palette_from_pixels(data: &[u8]) -> Option<ArtworkPalette> {
    let mut count = [0u32; BUCKETS];
    let mut vivid = [0f32; BUCKETS];
    let mut sums = [[0f32; 3]; BUCKETS];
    let mut all = [0f32; 3];
    let mut dark = [0f32; 3];
    let mut bright = [0f32; 3];
    let mut total = 0u32;
    let mut dark_n = 0u32;
    let mut bright_n = 0u32;

    for chunk in data.chunks_exact(4) {
        if chunk[3] < 128 {
            continue;
        }
        let (r, g, b) = (f32::from(chunk[0]), f32::from(chunk[1]), f32::from(chunk[2]));
        total += 1;
        all[0] += r;
        all[1] += g;
        all[2] += b;
        let h = hsl(rgb(r, g, b));
        if h.l < 0.3 {
            dark_n += 1;
            dark[0] += r;
            dark[1] += g;
            dark[2] += b;
        } else if h.l > 0.6 {
            bright_n += 1;
            bright[0] += r;
            bright[1] += g;
            bright[2] += b;
        }
        if h.s < CHROMA_MIN || h.l < 0.08 || h.l > 0.92 {
            continue;
        }
        let k = ((h.h * BUCKETS as f32) as usize).min(BUCKETS - 1);
        count[k] += 1;
        vivid[k] += h.s * (1.0 - (h.l - 0.5).abs() * 2.0);
        sums[k][0] += r;
        sums[k][1] += g;
        sums[k][2] += b;
    }
    if total == 0 {
        return None;
    }

    let average = avg(all, total as f32);
    let mut top = 0usize;
    let mut best = 0usize;
    for i in 1..BUCKETS {
        if count[i] > count[top] {
            top = i;
        }
        if vivid[i] > vivid[best] {
            best = i;
        }
    }
    // A hue shared by under 5% of the cover is noise, not its colour.
    let chromatic = count[top] as f32 >= total as f32 * 0.05;
    Some(ArtworkPalette {
        primary: if chromatic {
            avg(sums[top], count[top] as f32)
        } else {
            average
        },
        vibrant: if chromatic && count[best] > 0 {
            avg(sums[best], count[best] as f32)
        } else {
            average
        },
        dark_muted: if dark_n > 0 {
            avg(dark, dark_n as f32)
        } else {
            average
        },
        light: if bright_n > 0 {
            avg(bright, bright_n as f32)
        } else {
            average
        },
    })
}

/// A readable accent from the cover, or `None` for a grey cover.
pub fn accent_from_palette(p: &ArtworkPalette) -> Option<Rgba> {
    for color in [p.vibrant, p.primary] {
        let h = hsl(color);
        if h.s < CHROMA_MIN || h.l < 0.12 || h.l > 0.9 {
            continue;
        }
        return Some(
            Hsla {
                h: h.h,
                s: h.s.clamp(0.45, 0.85),
                l: h.l.clamp(0.45, 0.62),
                a: 1.0,
            }
            .into(),
        );
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(r: u8, g: u8, b: u8, count: usize) -> Vec<u8> {
        let mut data = Vec::with_capacity(count * 4);
        for _ in 0..count {
            data.extend_from_slice(&[r, g, b, 255]);
        }
        data
    }

    #[test]
    fn a_red_cover_yields_a_red_palette() {
        let palette = palette_from_pixels(&solid(220, 30, 30, 64)).expect("opaque pixels");
        assert!(palette.primary.r > palette.primary.g);
        assert!(palette.primary.r > palette.primary.b);
        assert!(accent_from_palette(&palette).is_some());
    }

    #[test]
    fn fully_transparent_pixels_yield_none() {
        let data = vec![0u8; 4 * 16];
        assert!(palette_from_pixels(&data).is_none());
    }

    #[test]
    fn lerp_hits_both_endpoints() {
        let a = ArtworkPalette {
            primary: Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 },
            ..ArtworkPalette::default()
        };
        let b = ArtworkPalette {
            primary: Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 },
            ..ArtworkPalette::default()
        };
        assert_eq!(ArtworkPalette::lerp(a, b, 0.0).primary, a.primary);
        assert_eq!(ArtworkPalette::lerp(a, b, 1.0).primary, b.primary);
    }
}
