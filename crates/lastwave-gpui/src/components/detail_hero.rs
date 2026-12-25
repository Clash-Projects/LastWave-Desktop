//! Tinted surfaces shared by the detail pages (album, artist, playlist, podcast)
//! and by the mood and genre tiles.

use gpui::{
    div, linear_color_stop, linear_gradient, prelude::*, px, App, Background, Div, ElementId,
    Entity, FontWeight, Rgba, SharedString, Stateful,
};

use super::{palette::accent_from_palette, ArtworkCache};
use crate::theme::{lerp_rgba, with_alpha, AppTheme};

/// The cover's own colour, or `None` until its artwork has loaded.
pub fn artwork_tint(cache: &Entity<ArtworkCache>, url: Option<&str>, cx: &mut App) -> Option<Rgba> {
    let palette = cache.update(cx, |cache, _| cache.palette_for(url?))?;
    Some(accent_from_palette(&palette).unwrap_or(palette.primary))
}

/// Start and end of the wash. It is mixed into the page colour so the theme's
/// text stays readable on any cover.
fn wash(theme: &AppTheme, tint: Rgba) -> (Rgba, Rgba) {
    let strength = if theme.is_light() { 0.22 } else { 0.34 };
    let top = lerp_rgba(with_alpha(theme.bg_base, 1.0), tint, strength);
    (with_alpha(top, 0.95), with_alpha(top, 0.12))
}

/// The page wash for a header that keeps its own layout.
pub fn hero_background(theme: &AppTheme, tint: Option<Rgba>) -> Background {
    let (from, to) = wash(theme, tint.unwrap_or(theme.surface_raised));
    linear_gradient(160.0, linear_color_stop(from, 0.0), linear_color_stop(to, 1.0))
}

/// Solid colour that deepens towards one corner; carries white text.
pub fn color_gradient(tint: Rgba) -> Background {
    let deep = lerp_rgba(tint, gpui::rgb(0x0b0b0f).into(), 0.62);
    linear_gradient(135.0, linear_color_stop(tint, 0.0), linear_color_stop(deep, 1.0))
}

/// Mood and genre tile, with its title at the bottom.
pub fn color_tile(
    id: impl Into<ElementId>,
    tint: Rgba,
    title: impl Into<SharedString>,
) -> Stateful<Div> {
    let white: Rgba = gpui::rgb(0xffffff).into();
    div()
        .id(id)
        .w_full()
        .h(px(112.0))
        .p(px(16.0))
        .rounded(px(14.0))
        .bg(color_gradient(tint))
        .border_1()
        .border_color(with_alpha(white, 0.10))
        .hover(move |s| s.border_color(with_alpha(white, 0.45)))
        .cursor_pointer()
        .flex()
        .flex_col()
        .justify_end()
        .child(
            div()
                .line_clamp(2)
        .text_ellipsis()
                .text_size(px(16.0))
                .line_height(gpui::DefiniteLength::Fraction(1.2))
                .font_weight(FontWeight::BOLD)
                .text_color(white)
                .child(title.into()),
        )
}

/// Tile columns that fill `width`, each about 200px wide.
pub fn tile_columns(width: f32) -> u16 {
    (width / 200.0).floor().clamp(1.0, 6.0) as u16
}

/// Header row: cover first, then a `flex_1` text column. Wraps when narrow.
pub fn hero_panel(theme: &AppTheme, tint: Option<Rgba>) -> Div {
    div()
        .w_full()
        .p(px(24.0))
        .rounded(px(theme.radius_floating))
        .bg(hero_background(theme, tint))
        .flex()
        .flex_wrap()
        .items_end()
        .gap(px(24.0))
}

pub fn hero_overline(theme: &AppTheme, text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(11.0))
        .font_weight(FontWeight::BOLD)
        .text_color(theme.text_secondary)
        .child(text.into())
}

pub fn hero_title(theme: &AppTheme, text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(super::typography::HERO + 4.0))
        .line_height(gpui::DefiniteLength::Fraction(1.12))
        .font_weight(FontWeight::BOLD)
        .text_color(theme.text_primary)
        .line_clamp(2)
        .text_ellipsis()
        .child(text.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(c: Rgba) -> f32 {
        let lin = |v: f32| {
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b)
    }

    #[test]
    fn text_stays_readable_on_extreme_covers() {
        for theme in [AppTheme::midnight(), AppTheme::oled(), AppTheme::pearl()] {
            for tint in [0xffffff, 0x000000, 0xffff00, 0xff0000, 0x0000ff] {
                let (top, _) = wash(&theme, gpui::rgb(tint).into());
                let (a, b) = (luminance(theme.text_primary), luminance(top));
                let contrast = (a.max(b) + 0.05) / (a.min(b) + 0.05);
                assert!(contrast >= 4.5, "tint {tint:06x}: contrast {contrast}");
            }
        }
    }
}
