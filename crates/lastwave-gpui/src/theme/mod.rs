use gpui::{div, prelude::*, px, rems, App, Div, FontWeight, Hsla, Rgba, SharedString};
use gpui_component::theme::{Theme, ThemeMode};
use lastwave_core::plugins::ui_schema::{IconOverride, UiThemeLayout};
use std::{
    ops::{Deref, DerefMut},
    sync::Arc,
};

#[derive(Clone, Debug)]
pub struct AppTheme(Arc<ThemeData>);

// Every row, card, button and slider takes a theme snapshot. Share its strings,
// schema and icon map across those snapshots; theme edits copy on write.
impl Deref for AppTheme {
    type Target = ThemeData;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for AppTheme {
    fn deref_mut(&mut self) -> &mut Self::Target {
        Arc::make_mut(&mut self.0)
    }
}

#[derive(Clone, Debug)]
pub struct ThemeData {
    pub schema: UiThemeLayout,
    pub bg_base: Rgba,
    pub bg_deep: Rgba,
    pub bg_elevated: Rgba,
    pub surface_raised: Rgba,
    pub bg_glass: Rgba,
    pub surface_overlay: Rgba,
    pub surface_hover: Rgba,
    pub surface_pressed: Rgba,
    /// Settings group header fill (`--lw-card-fill`) and body fill
    /// (`--lw-card-fill-secondary`), edged with `card_stroke`.
    pub card_fill: Rgba,
    pub card_fill_secondary: Rgba,
    pub card_stroke: Rgba,
    pub dock_translucent: Rgba,
    /// Right-hand drawer (queue / equalizer / output) fill: `--lw-panel-translucent`.
    pub panel_translucent: Rgba,
    pub rail_translucent: Rgba,
    /// Glass is on (not Solid / Performance): draw the baked backdrop that
    /// the translucent chrome frosts over.
    pub glass_backdrop: bool,
    /// Page background: `bg_base`, or clear over the cover wash in glass mode
    /// (reference `--lw-bg: transparent`). The window root stays opaque.
    pub page_bg: Rgba,
    /// Menus/popovers use the acrylic tint + sheen instead of a solid fill.
    pub acrylic_menus: bool,
    pub border: Rgba,
    pub border_soft: Rgba,
    /// Hairline for cards (`--lw-outline-soft`), separate from the separator
    /// colour (`--lw-divider`) they are equal to in dark but not in light.
    pub outline_soft: Rgba,
    pub divider: Rgba,
    pub text_primary: Rgba,
    pub text_secondary: Rgba,
    pub text_tertiary: Rgba,
    pub accent: Rgba,
    /// Accent used as ink on the page (darkened in the light theme so pale
    /// accents stay readable) - `--lw-accent-ink`.
    pub accent_ink: Rgba,
    pub accent_soft: Rgba,
    pub on_accent: Rgba,
    /// Fluent control resources (`--lw-control-fill*` / `--lw-control-stroke`).
    pub control_fill: Rgba,
    pub control_fill_hover: Rgba,
    pub control_stroke: Rgba,
    pub success: Rgba,
    pub warn: Rgba,
    pub danger: Rgba,
    pub karaoke_active_line: Rgba,
    pub karaoke_active_word: Rgba,
    pub radius: f32,
    pub radius_tiny: f32,
    pub radius_artwork: f32,
    pub radius_menu: f32,
    pub radius_floating: f32,
    pub radius_hero: f32,
    pub spacing: f32,
    pub font_family: String,
    pub font_size_base: f32,
    pub font_weight: FontWeight,
    pub line_height: f32,
}

#[cfg(test)]
mod snapshot_tests {
    use super::*;

    #[test]
    fn graphite_shell_respects_saved_appearance() {
        let prefs = lastwave_core::storage::prefs::Prefs::in_memory();
        assert_eq!(AppTheme::ambient_intensity(&prefs), 0.0);
        assert_eq!(
            AppTheme::startup_default(&prefs).accent,
            AppTheme::dark().accent
        );
        prefs.set_accent_color(0xff6b9e6b);
        let theme = AppTheme::startup_default(&prefs);
        assert_eq!(theme.bg_base, gpui::rgb(0x0e0e0e));
        assert_eq!(theme.bg_elevated, gpui::rgb(0x161616));
        assert_eq!(theme.accent, gpui::rgb(0x6b9e6b));
        assert_eq!(theme.on_accent, gpui::rgb(0));
        prefs.set_accent_color(0xff000033);
        assert_eq!(
            AppTheme::startup_default(&prefs).on_accent,
            gpui::rgb(0xffffff)
        );
        prefs.set_ambient_style("soft");
        assert_eq!(AppTheme::ambient_intensity(&prefs), 0.32);
        prefs.set_ambient_style("apple");
        assert_eq!(AppTheme::ambient_intensity(&prefs), 0.55);
        prefs.set_bool("lw_performance_mode", true);
        assert_eq!(AppTheme::ambient_intensity(&prefs), 0.0);
    }

    #[gpui::test]
    fn window_frame_follows_app_background(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            cx.set_global(Theme::default());
            // A light system theme must not leave a pale frame on the dark app.
            for app_theme in [AppTheme::pearl(), AppTheme::midnight(), AppTheme::pearl()] {
                app_theme.sync_gpui_component_theme(cx);
                let theme = Theme::global(cx);
                assert_eq!(theme.window_border, Hsla::from(app_theme.bg_base));
                assert_eq!(theme.window_border, theme.background);
            }
        });
    }

    #[test]
    fn theme_edits_leave_existing_component_snapshots_unchanged() {
        let original = AppTheme::midnight();
        let mut edited = original.clone();
        assert!(Arc::ptr_eq(&original.0, &edited.0));
        let original_accent = original.accent;
        edited.accent = gpui::rgb(0x123456).into();
        edited.schema.preset_name = "Edited".to_string();
        assert!(!Arc::ptr_eq(&original.0, &edited.0));
        assert_eq!(original.accent, original_accent);
        assert_eq!(original.schema.preset_name, "Midnight");
        assert_eq!(edited.schema.preset_name, "Edited");
    }
}

/// Depth tier for glass surfaces, from background chrome to popovers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GlassElevation {
    /// Chrome pinned to a window edge (navigation rail, player dock).
    #[default]
    Base,
    /// Floating panels and side drawers.
    Raised,
    /// Dialog and modal surfaces.
    Overlay,
    /// Menus, popovers and tooltips.
    Popover,
}

/// Resolved glass material for one elevation tier.
#[derive(Clone, Copy, Debug)]
pub struct GlassMaterial {
    pub fill: Rgba,
    pub border: Rgba,
    pub highlight: Rgba,
    pub radius: f32,
}

fn rgb_a(r: u8, g: u8, b: u8, a: f32) -> Rgba {
    Rgba {
        r: f32::from(r) / 255.0,
        g: f32::from(g) / 255.0,
        b: f32::from(b) / 255.0,
        a,
    }
}

pub fn with_alpha(c: Rgba, alpha: f32) -> Rgba {
    Rgba {
        r: c.r,
        g: c.g,
        b: c.b,
        a: alpha.clamp(0.0, 1.0),
    }
}

pub fn lerp_rgba(a: Rgba, b: Rgba, t: f32) -> Rgba {
    let t = t.clamp(0.0, 1.0);
    Rgba {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: a.a + (b.a - a.a) * t,
    }
}

/// sRGB-linearized relative luminance, matching `relativeLuminance` in the
/// Tauri reference (`src/ui/theme/tokens.ts`).
fn relative_luminance(c: Rgba) -> f32 {
    fn channel(v: f32) -> f32 {
        if v <= 0.03928 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * channel(c.r) + 0.7152 * channel(c.g) + 0.0722 * channel(c.b)
}

fn finite_or(value: f32, fallback: f32) -> f32 {
    if value.is_finite() {
        value
    } else {
        fallback
    }
}

impl AppTheme {
    pub fn into_schema(self) -> UiThemeLayout {
        Arc::unwrap_or_clone(self.0).schema
    }

    pub fn from_schema(schema: UiThemeLayout) -> Self {
        let t = &schema.theme;
        let bg_base = parse_hex(&t.bg_base, 0x0e0e0e);
        let bg_deep = parse_hex(&t.bg_deep, 0x0a0a0a);
        let bg_elevated = parse_hex(&t.bg_elevated, 0x161616);
        let surface_raised = parse_hex(&t.surface_raised, 0x1e1e1e);
        let surface_overlay = parse_hex(&t.surface_overlay, 0x262626);
        let bg_glass_raw = parse_hex(&t.bg_glass, 0x161616);
        let bg_glass = with_alpha(bg_glass_raw, t.glass_opacity.clamp(0.0, 1.0));
        let dock_translucent = with_alpha(
            parse_hex(&t.dock_tint, 0x141414),
            t.dock_opacity.clamp(0.0, 1.0),
        );
        let rail_translucent = with_alpha(
            parse_hex(&t.rail_tint, 0x0e0e0e),
            t.rail_opacity.clamp(0.0, 1.0),
        );
        let border = parse_hex(&t.border, 0x2b2b2b);
        let border_soft = parse_hex(&t.border_soft, 0x1f1f1f);
        let text_primary = parse_hex(&t.text_primary, 0xf5f4f0);
        let text_secondary = parse_hex(&t.text_secondary, 0xa8a6a0);
        let text_tertiary = parse_hex(&t.text_tertiary, 0x8a8880);
        let accent = parse_hex(&t.accent, 0xf5f4f0);
        let on_accent = parse_hex(&t.on_accent, 0x000000);
        let karaoke_active_line = parse_hex(&t.karaoke_active_line, 0xf5f4f0);
        let karaoke_active_word = parse_hex(&t.karaoke_active_word, 0xf5f4f0);

        // The reference flips to the light palette above 0.35 relative luminance.
        let is_light = relative_luminance(bg_base) > 0.35;
        let wash_base: Rgba = if is_light {
            gpui::rgb(0x000000).into()
        } else {
            gpui::rgb(0xffffff).into()
        };
        let surface_hover = with_alpha(wash_base, t.hover_alpha.clamp(0.0, 1.0));
        let surface_pressed = with_alpha(wash_base, t.pressed_alpha.clamp(0.0, 1.0));
        let accent_soft = with_alpha(accent, t.accent_subtle_alpha.clamp(0.0, 1.0));

        let radius = finite_or(t.corner_radius, 10.0).max(0.0);
        let radius_tiny = finite_or(t.radius_tiny, 6.0).max(0.0);
        let radius_artwork = finite_or(t.radius_artwork, 12.0).max(0.0);
        let radius_menu = finite_or(t.radius_menu, 14.0).max(0.0);
        let radius_floating = finite_or(t.radius_floating, 20.0).max(0.0);
        let radius_hero = finite_or(t.radius_hero, 24.0).max(0.0);
        let spacing = if t.spacing_unit.is_finite() && t.spacing_unit > 0.0 {
            t.spacing_unit
        } else {
            4.0
        };
        let font_family = if t.font_family.trim().is_empty() {
            "Segoe UI".to_string()
        } else {
            t.font_family.clone()
        };
        let font_size_base = if t.font_size_base.is_finite() && t.font_size_base >= 1.0 {
            t.font_size_base
        } else {
            13.0
        };
        let line_height = if t.line_height.is_finite() && t.line_height > 0.0 {
            t.line_height
        } else {
            20.0
        };
        let font_weight = FontWeight(if t.font_weight > 0 {
            t.font_weight as f32
        } else {
            400.0
        });

        Self(Arc::new(ThemeData {
            glass_backdrop: false,
            page_bg: bg_base,
            acrylic_menus: false,
            bg_base,
            bg_deep,
            bg_elevated,
            surface_raised,
            bg_glass,
            surface_overlay,
            surface_hover,
            surface_pressed,
            card_fill: Rgba { r: 1.0, g: 1.0, b: 1.0, a: 0.05 },
            card_fill_secondary: Rgba { r: 1.0, g: 1.0, b: 1.0, a: 0.03 },
            card_stroke: Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.10 },
            dock_translucent,
            panel_translucent: with_alpha(parse_hex("#161616", 0x161616), 0.88),
            rail_translucent,
            border,
            border_soft,
            outline_soft: border_soft,
            divider: border_soft,
            text_primary,
            text_secondary,
            text_tertiary,
            accent,
            accent_ink: accent,
            accent_soft,
            on_accent,
            control_fill: Rgba { r: 1.0, g: 1.0, b: 1.0, a: 0.06 },
            control_fill_hover: Rgba { r: 1.0, g: 1.0, b: 1.0, a: 0.084 },
            control_stroke: Rgba { r: 1.0, g: 1.0, b: 1.0, a: 0.07 },
            success: parse_hex(&t.success, 0x7be3a8),
            warn: parse_hex(&t.warn, 0xe0a030),
            danger: parse_hex(&t.danger, 0xe0506a),
            karaoke_active_line,
            karaoke_active_word,
            radius,
            radius_tiny,
            radius_artwork,
            radius_menu,
            radius_floating,
            radius_hero,
            spacing,
            font_family,
            font_size_base,
            font_weight,
            line_height,
            schema,
        }))
    }

    /// Builds a theme and then applies the user's Appearance preferences
    /// (glassmorphism / haze / performance mode), matching the Tauri
    /// `data-glass` / `data-haze-*` document attributes.
    pub fn from_schema_with_prefs(
        schema: UiThemeLayout,
        prefs: &lastwave_core::storage::prefs::Prefs,
    ) -> Self {
        let mut theme = Self::from_schema(schema);
        theme.apply_appearance_prefs(prefs);
        theme
    }

    /// Re-derives the translucent surface tokens from the Appearance settings.
    ///
    /// GPUI has no backdrop blur, so haze intensity is approximated with the
    /// film opacity: a stronger blur means a thinner film (more cover shows
    /// through). Glass off, `Haze: Solid`, or Performance Mode make the
    /// surfaces opaque, exactly like the reference CSS does.
    pub fn apply_appearance_prefs(
        &mut self,
        prefs: &lastwave_core::storage::prefs::Prefs,
    ) {
        let performance = prefs.get_bool("lw_performance_mode").unwrap_or(false);
        let glass = prefs.glassmorphism() && !performance;
        let solid = !glass || prefs.haze_material() == "solid";
        let haze_scale = if solid {
            1.0
        } else {
            match prefs.haze_intensity().as_str() {
                // blur(22px): thicker film, less cover bleeds through
                "low" => 1.15,
                // blur(48px): thinner film
                "high" => 0.78,
                _ => 1.0,
            }
        };
        let glass_on = glass;
        self.glass_backdrop = glass_on;
        // Reference: flyouts are acrylic unless Performance, or Solid haze
        // without glass.
        self.acrylic_menus =
            !performance && (glass || prefs.haze_material() != "solid");
        let tokens = self.schema.theme.clone();
        let t = &tokens;
        let scale_alpha = |opacity: f32| {
            if solid {
                1.0
            } else {
                // The JSON opacities are near-opaque by design (they target the
                // Flutter/solid look). Glass mode needs a genuinely thin film,
                // otherwise the toggle is invisible.
                (opacity.clamp(0.0, 1.0) * 0.5 * haze_scale).clamp(0.18, 0.72)
            }
        };

        self.bg_glass = with_alpha(
            parse_hex(&t.bg_glass, 0x161616),
            scale_alpha(t.glass_opacity),
        );
        self.dock_translucent = with_alpha(
            parse_hex(&t.dock_tint, 0x141414),
            scale_alpha(t.dock_opacity),
        );
        self.rail_translucent = with_alpha(
            parse_hex(&t.rail_tint, 0x0e0e0e),
            scale_alpha(t.rail_opacity),
        );

        self.page_bg = self.bg_base;
        // --lw-card-fill / -secondary / -stroke (Fluent card resources). The
        // light theme swaps them for near-white fills and a 6% black edge.
        if self.is_light() {
            self.card_fill = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 0.70 };
            self.card_fill_secondary = Rgba { r: 246.0 / 255.0, g: 246.0 / 255.0, b: 246.0 / 255.0, a: 0.50 };
            self.card_stroke = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.06 };
        } else {
            self.card_fill = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 0.05 };
            self.card_fill_secondary = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 0.03 };
            self.card_stroke = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.10 };
        }
        if self.is_light() {
            self.outline_soft = parse_hex("#edebe9", 0xedebe9);
            self.divider = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.10 };
            // --lw-accent-ink: color-mix(in oklab, accent 56%, #000)
            self.accent_ink = lerp_rgba(self.accent, Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }, 0.44);
            self.control_fill = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 0.70 };
            self.control_fill_hover = Rgba { r: 249.0 / 255.0, g: 249.0 / 255.0, b: 249.0 / 255.0, a: 0.50 };
            self.control_stroke = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.06 };
        } else {
            self.outline_soft = self.border_soft;
            self.divider = self.border_soft;
            self.accent_ink = self.accent;
            self.control_fill = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 0.06 };
            self.control_fill_hover = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 0.084 };
            self.control_stroke = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 0.07 };
        }
        self.panel_translucent = if solid {
            self.surface_raised
        } else if self.is_light() {
            if glass_on {
                // :root[data-theme="light"][data-glass="true"] --lw-panel-translucent
                Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.04 }
            } else {
                Rgba { r: 1.0, g: 1.0, b: 1.0, a: 0.90 }
            }
        } else if glass_on {
            Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.22 }
        } else {
            with_alpha(parse_hex(&t.bg_elevated, 0x161616), 0.88)
        };
        if glass_on {
            // `:root[data-glass="true"]` token set from the reference app.css.
            let light = self.is_light();
            let white = |a: f32| Rgba { r: 1.0, g: 1.0, b: 1.0, a };
            let black = |a: f32| Rgba { r: 0.0, g: 0.0, b: 0.0, a };
            self.page_bg = with_alpha(self.bg_base, 0.0);
            self.rail_translucent = with_alpha(self.bg_base, 0.0);
            if light {
                self.surface_overlay = black(0.06);
                self.dock_translucent = white(0.36);
                self.border = black(0.12);
                self.border_soft = black(0.07);
                self.outline_soft = black(0.07);
                self.divider = black(0.07);
            } else {
                self.surface_overlay = white(0.07);
                self.dock_translucent = black(0.36);
                self.border = white(0.10);
                // Card hairlines vanish in the reference, but this token also
                // draws dividers (--lw-divider: 6%), so keep it at that.
                self.border_soft = white(0.06);
                self.outline_soft = gpui::rgba(0x00000000).into();
                self.divider = white(0.06);
            }
        }
    }

    /// Ambient backdrop strength for the current Appearance settings.
    /// 0 disables the backdrop entirely (`Ambient: Off` / Performance Mode).
    pub fn ambient_intensity(prefs: &lastwave_core::storage::prefs::Prefs) -> f32 {
        if prefs.get_bool("lw_performance_mode").unwrap_or(false) {
            return 0.0;
        }
        match prefs.ambient_style().as_str() {
            "off" => 0.0,
            "soft" | "wash" => 0.32,
            _ => 0.55,
        }
    }

    /// Import the legacy accent only when no GPUI layout has been saved.
    pub fn startup_default(prefs: &lastwave_core::storage::prefs::Prefs) -> Self {
        let Some(argb) = prefs
            .get_int("lw_accent")
            .filter(|_| prefs.accent_source() == "custom")
        else {
            return Self::dark();
        };
        let mut schema = UiThemeLayout::default();
        let hex = format!("#{:06x}", argb & 0xffffff);
        // Choose the higher contrast of black and white for button labels.
        schema.theme.on_accent = if relative_luminance(parse_hex(&hex, 0xf5f4f0)) > 0.179 {
            "#000000"
        } else {
            "#ffffff"
        }
        .to_string();
        schema.theme.karaoke_active_word = hex.clone();
        schema.theme.accent = hex;
        Self::from_schema(schema)
    }

    pub fn dark() -> Self {
        Self::from_schema(UiThemeLayout::default())
    }

    pub fn midnight() -> Self {
        let mut s = UiThemeLayout::default();
        s.preset_name = "Midnight".to_string();
        Self::from_schema(s)
    }

    pub fn pearl() -> Self {
        let mut s = UiThemeLayout::default();
        s.preset_name = "Pearl".to_string();
        s.theme.bg_base = "#f3f3f3".to_string();
        s.theme.bg_deep = "#ececec".to_string();
        s.theme.bg_elevated = "#ffffff".to_string();
        s.theme.surface_raised = "#ffffff".to_string();
        s.theme.surface_overlay = "#edebe9".to_string();
        s.theme.bg_glass = "#ffffff".to_string();
        s.theme.glass_opacity = 0.90;
        s.theme.dock_tint = "#ffffff".to_string();
        s.theme.dock_opacity = 0.94;
        s.theme.rail_tint = "#ececec".to_string();
        s.theme.rail_opacity = 0.92;
        s.theme.border = "#e1dfdd".to_string();
        s.theme.border_soft = "#edebe9".to_string();
        s.theme.text_primary = "#1b1a19".to_string();
        s.theme.text_secondary = "#605e5c".to_string();
        s.theme.text_tertiary = "#74726f".to_string();
        s.theme.accent = "#1b1a19".to_string();
        s.theme.on_accent = "#ffffff".to_string();
        s.theme.accent_subtle_alpha = 0.10;
        s.theme.karaoke_active_line = "#1b1a19".to_string();
        s.theme.karaoke_active_word = "#1b1a19".to_string();
        Self::from_schema(s)
    }

    pub fn oled() -> Self {
        let mut s = UiThemeLayout::default();
        s.preset_name = "AMOLED".to_string();
        s.theme.bg_base = "#000000".to_string();
        s.theme.bg_deep = "#000000".to_string();
        s.theme.bg_elevated = "#0a0a0a".to_string();
        s.theme.surface_raised = "#111111".to_string();
        s.theme.surface_overlay = "#1a1a1a".to_string();
        s.theme.bg_glass = "#000000".to_string();
        s.theme.glass_opacity = 0.90;
        s.theme.dock_tint = "#000000".to_string();
        s.theme.dock_opacity = 0.95;
        s.theme.rail_tint = "#000000".to_string();
        s.theme.rail_opacity = 0.90;
        s.theme.border = "#333333".to_string();
        s.theme.border_soft = "#242424".to_string();
        s.theme.text_primary = "#f5f5f5".to_string();
        s.theme.text_secondary = "#b8b8b8".to_string();
        s.theme.text_tertiary = "#969696".to_string();
        s.theme.accent = "#ffffff".to_string();
        s.theme.on_accent = "#000000".to_string();
        Self::from_schema(s)
    }

    pub fn amoled() -> Self {
        Self::oled()
    }

    pub fn volt() -> Self {
        let mut s = UiThemeLayout::default();
        s.preset_name = "LastWave Volt".to_string();
        s.theme.bg_base = "#111410".to_string();
        s.theme.bg_deep = "#0d100d".to_string();
        s.theme.bg_elevated = "#191e17".to_string();
        s.theme.surface_raised = "#222820".to_string();
        s.theme.surface_overlay = "#2b3328".to_string();
        s.theme.bg_glass = "#111410".to_string();
        s.theme.glass_opacity = 0.90;
        s.theme.dock_tint = "#141913".to_string();
        s.theme.dock_opacity = 0.94;
        s.theme.rail_tint = "#111410".to_string();
        s.theme.rail_opacity = 0.92;
        s.theme.border = "#3b4536".to_string();
        s.theme.border_soft = "#2a3226".to_string();
        s.theme.accent = "#bff30c".to_string();
        s.theme.on_accent = "#000000".to_string();
        s.theme.accent_subtle_alpha = 0.15;
        s.theme.karaoke_active_line = "#f5f4f0".to_string();
        s.theme.karaoke_active_word = "#bff30c".to_string();
        Self::from_schema(s)
    }

    pub fn is_light(&self) -> bool {
        relative_luminance(self.bg_base) > 0.35
    }

    pub fn with_alpha(c: Rgba, alpha: f32) -> Rgba {
        with_alpha(c, alpha)
    }

    /// `--lw-shadow-artwork`: a deep drop under hero covers.
    pub fn shadow_artwork(&self) -> Vec<gpui::BoxShadow> {
        let alpha = if self.is_light() { 0.16 } else { 0.45 };
        vec![gpui::BoxShadow {
            color: Hsla::from(Rgba {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: alpha,
            }),
            offset: gpui::point(px(0.0), px(10.0)),
            blur_radius: px(24.0),
            spread_radius: px(0.0),
        }]
    }

    /// `--lw-shadow-lift`: the smaller card shadow.
    pub fn shadow_lift(&self) -> Vec<gpui::BoxShadow> {
        let alpha = if self.is_light() { 0.18 } else { 0.45 };
        vec![gpui::BoxShadow {
            color: Hsla::from(Rgba {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: alpha,
            }),
            offset: gpui::point(px(0.0), px(6.0)),
            blur_radius: px(16.0),
            spread_radius: px(0.0),
        }]
    }

    pub fn lerp_rgba(a: Rgba, b: Rgba, t: f32) -> Rgba {
        lerp_rgba(a, b, t)
    }

    /// Resolves `icon` to its display glyph, honoring the JSON override map
    /// (`ui_theme_layout.json` → `icons`).
    pub fn icon(&self, icon: WaveIcon) -> String {
        self.icon_for_key(icon.name(), icon)
    }

    /// Filled-weight variant for active/selected contexts (sidebar tab, liked
    /// heart), honoring the same JSON overrides as [`Self::icon`].
    pub fn icon_active(&self, icon: WaveIcon) -> String {
        self.icon_for_key_active(icon.name(), icon)
    }

    /// Resolves the glyph for an arbitrary override key (for example a route key
    /// such as `now_playing`), falling back to `fallback` and then to the
    /// unified default family.
    pub fn icon_for_key(&self, key: &str, fallback: WaveIcon) -> String {
        self.resolve_icon(key, fallback, false)
    }

    /// Like [`Self::icon_for_key`], but prefers the solid weight.
    pub fn icon_for_key_active(&self, key: &str, fallback: WaveIcon) -> String {
        self.resolve_icon(key, fallback, true)
    }

    fn resolve_icon(&self, key: &str, fallback: WaveIcon, active: bool) -> String {
        let fallback_source = if active {
            icon_source_active(fallback)
        } else {
            icon_source(fallback)
        };
        if self.schema.icons.is_empty() {
            return fallback_source;
        }
        if let Some(ov) = self.icon_override(key) {
            return resolve_override_glyph(&ov.icon)
                .unwrap_or_else(|| fallback_source.clone());
        }
        if let Some(ov) = self.icon_override(fallback.name()) {
            return resolve_override_glyph(&ov.icon)
                .unwrap_or_else(|| fallback_source.clone());
        }
        for &alias in fallback.spec().aliases {
            if let Some(ov) = self.icon_override(alias) {
                return resolve_override_glyph(&ov.icon)
                    .unwrap_or_else(|| fallback_source.clone());
            }
        }
        fallback_source
    }

    /// Looks up an override entry by key. Keys are matched case/format
    /// insensitively (`now_playing`, `nowPlaying` and `Now Playing` are equal).
    pub fn icon_override(&self, key: &str) -> Option<&IconOverride> {
        let trimmed = key.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Some(ov) = self.schema.icons.get(trimmed) {
            return Some(ov);
        }
        let needle = normalize_icon_key(trimmed);
        if needle.is_empty() {
            return None;
        }
        self.schema
            .icons
            .iter()
            .find(|(k, _)| normalize_icon_key(k) == needle)
            .map(|(_, v)| v)
    }

    /// Whether an icon may be shown. Users can hide any icon by setting
    /// `"visible": false` in the JSON override map.
    pub fn icon_visible(&self, key: &str) -> bool {
        self.icon_override(key).map(|o| o.visible).unwrap_or(true)
    }

    /// Label for an icon/route, honoring `label` overrides in the JSON map.
    pub fn icon_label(&self, key: &str, fallback: &str) -> String {
        self.icon_override(key)
            .and_then(|o| o.label.clone())
            .filter(|label| !label.trim().is_empty())
            .unwrap_or_else(|| fallback.to_string())
    }

    /// Glass material for an elevation tier. Tint, translucency and edge light
    /// come from the JSON customization tokens (`bg_glass`, `glass_opacity`,
    /// `glow_intensity`), so one theme preset restyles every surface.
    pub fn glass(&self, elevation: GlassElevation) -> GlassMaterial {
        let glow = if self.schema.theme.glow_intensity.is_finite() {
            self.schema.theme.glow_intensity.clamp(0.0, 2.0)
        } else {
            0.6
        };
        let light = self.is_light();
        // Acrylic edge: 14% white on dark, 10% black on light (app.css).
        let acrylic_edge = with_alpha(self.text_primary, if light { 0.10 } else { 0.14 });
        let (fill, border, radius) = match elevation {
            GlassElevation::Base => (self.bg_glass, self.border, 0.0),
            GlassElevation::Raised => (self.bg_glass, self.border, self.radius_floating),
            GlassElevation::Overlay => (self.surface_raised, self.border, self.radius_floating),
            GlassElevation::Popover if self.acrylic_menus => {
                // --lw-acrylic-tint / --lw-acrylic-edge (glass variants).
                let (tint, edge) = match (light, self.glass_backdrop) {
                    // No live backdrop blur here, so the tints run denser than
                    // the web's (58-76%): blurred content behind is near-uniform.
                    (false, true) => (rgb_a(16, 16, 22, 0.93), with_alpha(self.text_primary, 0.16)),
                    (false, false) => (rgb_a(22, 22, 28, 0.95), acrylic_edge),
                    (true, true) => (rgb_a(248, 248, 252, 0.94), rgb_a(0, 0, 0, 0.11)),
                    (true, false) => (rgb_a(248, 248, 252, 0.96), acrylic_edge),
                };
                (tint, edge, self.radius_menu)
            }
            GlassElevation::Popover => (self.surface_raised, acrylic_edge, self.radius_menu),
        };
        // The sheen scales with `glow_intensity`; at the 0.6 default it is the
        // reference 8% top highlight.
        let highlight_alpha = (0.08 * (glow / 0.6)).clamp(0.0, 0.24);
        GlassMaterial {
            fill,
            border,
            highlight: with_alpha(self.text_primary, highlight_alpha),
            radius,
        }
    }

    /// Ready-to-use glass container with elevation shadow, hairline border and
    /// theme radius. Callers add layout and children.
    pub fn glass_surface(&self, elevation: GlassElevation) -> Div {
        let material = self.glass(elevation);
        let surface = div()
            .rounded(px(material.radius))
            .bg(material.fill)
            .border_1()
            .border_color(material.border);
        match elevation {
            GlassElevation::Base => surface.shadow_sm(),
            GlassElevation::Raised => surface.shadow_lg(),
            GlassElevation::Overlay | GlassElevation::Popover => surface.shadow_xl(),
        }
    }

    /// 1px lit edge that sells the specular highlight of a glass pane.
    pub fn glass_highlight(&self) -> Div {
        div()
            .h(px(1.0))
            .w_full()
            .flex_shrink_0()
            .bg(self.glass(GlassElevation::Raised).highlight)
    }

    /// Picks the most legible ink for text drawn on `background`, keeping the
    /// theme's own primary text whenever it has enough contrast.
    pub fn readable_ink(&self, background: Rgba) -> Rgba {
        let bg = relative_luminance(background);
        if (relative_luminance(self.text_primary) - bg).abs() > 0.45 {
            self.text_primary
        } else {
            self.on_accent
        }
    }

    /// Synchronizes `gpui_component::Theme::global_mut(cx)` tokens with this `AppTheme`.
    pub fn sync_gpui_component_theme(&self, cx: &mut App) {
        let light = self.is_light();
        let primary_hsla: Hsla = self.accent.into();
        let primary_hover: Hsla = lerp_rgba(self.accent, self.text_primary, 0.14).into();
        let primary_active: Hsla = lerp_rgba(self.accent, self.bg_base, 0.18).into();
        let primary_fg: Hsla = self.on_accent.into();

        let bg: Hsla = self.bg_base.into();
        let fg: Hsla = self.text_primary.into();
        let elevated: Hsla = self.bg_elevated.into();
        let overlay: Hsla = self.surface_overlay.into();
        let hover: Hsla = self.surface_hover.into();
        let border: Hsla = self.border.into();
        let muted_fg: Hsla = self.text_secondary.into();
        let accent_soft: Hsla = self.accent_soft.into();
        let danger: Hsla = self.danger.into();
        let success: Hsla = self.success.into();
        let warn: Hsla = self.warn.into();

        let theme = Theme::global_mut(cx);
        theme.mode = if light {
            ThemeMode::Light
        } else {
            ThemeMode::Dark
        };
        theme.font_family = self.font_family.clone().into();
        theme.font_size = px(self.font_size_base);
        theme.radius = px(self.radius);
        theme.radius_lg = px(self.radius_menu);

        let c = &mut theme.colors;
        c.primary = primary_hsla;
        c.primary_hover = primary_hover;
        c.primary_active = primary_active;
        c.primary_foreground = primary_fg;
        c.accent = accent_soft;
        c.accent_foreground = fg;
        c.background = bg;
        // Blend the client-side window frame into the app background.
        c.window_border = bg;
        c.foreground = fg;
        c.border = border;
        c.input = border;
        c.popover = elevated;
        c.popover_foreground = fg;
        c.switch = border;
        c.muted = overlay;
        c.muted_foreground = muted_fg;
        c.list = bg;
        c.list_even = bg;
        c.list_head = elevated;
        c.list_hover = hover;
        c.list_active = accent_soft;
        c.list_active_border = primary_hsla;
        c.secondary = overlay;
        c.secondary_hover = hover;
        c.secondary_active = border;
        c.secondary_foreground = fg;
        c.danger = danger;
        c.danger_hover = lerp_rgba(self.danger, self.text_primary, 0.12).into();
        c.danger_active = lerp_rgba(self.danger, self.bg_base, 0.16).into();
        c.danger_foreground = parse_hex("#ffffff", 0xffffff).into();
        c.success = success;
        c.success_hover = lerp_rgba(self.success, self.text_primary, 0.12).into();
        c.success_active = lerp_rgba(self.success, self.bg_base, 0.16).into();
        c.success_foreground = parse_hex("#0b0b0f", 0x0b0b0f).into();
        c.warning = warn;
        c.warning_hover = lerp_rgba(self.warn, self.text_primary, 0.12).into();
        c.warning_active = lerp_rgba(self.warn, self.bg_base, 0.16).into();
        c.warning_foreground = parse_hex("#0b0b0f", 0x0b0b0f).into();
        c.info = primary_hsla;
        c.info_foreground = primary_fg;
        c.slider_bar = primary_hsla;
        c.slider_thumb = fg;
        // dialog::backdrop in app.css is rgba(0, 0, 0, 0.56).
        c.overlay = with_alpha(gpui::rgb(0x000000).into(), 0.56).into();
        c.ring = primary_hsla;
        c.selection = accent_soft;
        c.caret = primary_hsla;
        c.title_bar = elevated;
        c.title_bar_border = border;
        c.sidebar = elevated;
        c.sidebar_border = border;
        c.sidebar_foreground = fg;
        c.sidebar_accent = accent_soft;
        c.sidebar_accent_foreground = fg;
        c.sidebar_primary = primary_hsla;
        c.sidebar_primary_foreground = primary_fg;
        c.scrollbar = with_alpha(self.bg_elevated, 0.2).into();
        // --lw-scrollbar-thumb: rgba(255, 255, 255, 0.22) on dark.
        c.scrollbar_thumb = with_alpha(self.text_primary, 0.22).into();
        c.scrollbar_thumb_hover = with_alpha(self.text_primary, 0.42).into();
    }
}

// Unified icon system
//
// The Tauri reference (`src/ui/theme/WaveIcon.svelte`) renders one icon family
// (SegoeIcons / FluentIcons) through a single `WaveIcon` component. This GPUI
// crate has no icon font or SVG asset source wired up (main.rs registers no
// `AssetSource`), so the equivalent single family here is a curated set of
// monochrome Unicode symbols: geometric shapes, arrows, musical notes and a
// few technical symbols. Every entry is text-presentation (no emoji), so the
// whole app shares one visual family and every icon can be tinted with theme
// tokens and overridden from `ui_theme_layout.json`:
//
//   "icons": {
//     "home": { "icon": "⌂", "label": "Home", "visible": true },
//     "play": { "icon": "★" }
//   }

/// Normalizes an icon key so `add_to_queue`, `addToQueue` and `Add To Queue`
/// all address the same entry.
pub fn normalize_icon_key(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// Resolves the user-supplied `icon` field of an [`IconOverride`]: a known icon
/// name maps to the unified family, any other non-empty value is used verbatim
/// (users may intentionally paste a custom glyph or emoji).
pub fn resolve_override_glyph(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(path) = pack_asset_ref(trimmed) {
        return Some(format!("{SVG_ICON_PREFIX}{path}"));
    }
    if let Some(icon) = WaveIcon::from_name(trimmed) {
        return Some(icon_source(icon));
    }
    Some(trimmed.to_string())
}

/// Prefix marking an icon string as an SVG asset path instead of a glyph.
pub const SVG_ICON_PREFIX: &str = "svg:";

/// Resolves an icon to its Phosphor SVG asset reference (Regular weight),
/// falling back to the unified text glyph when the pack has no asset for it.
pub fn icon_source(icon: WaveIcon) -> String {
    match icon.asset() {
        Some(path) => format!("{SVG_ICON_PREFIX}{path}"),
        None => icon.glyph().to_string(),
    }
}

/// Solid-weight variant of [`icon_source`] for active/selected contexts.
pub fn icon_source_active(icon: WaveIcon) -> String {
    match icon.asset_active() {
        Some(path) => format!("{SVG_ICON_PREFIX}{path}"),
        None => icon_source(icon),
    }
}

/// Accepts `phosphor:<icon>`, `solar:<name>` (optional pack) or a direct
/// `*.svg` asset path from the JSON icon map.
fn pack_asset_ref(raw: &str) -> Option<String> {
    let lower = raw.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("phosphor:") {
        return WaveIcon::from_name(rest)
            .and_then(WaveIcon::asset)
            .map(str::to_string);
    }
    if let Some(rest) = lower.strip_prefix("solar:") {
        let name = rest
            .trim()
            .trim_start_matches("icons/solar/")
            .trim_end_matches(".svg");
        if name.is_empty() {
            return None;
        }
        return Some(format!("icons/solar/{name}.svg"));
    }
    if lower.ends_with(".svg") {
        return Some(raw.to_string());
    }
    None
}

/// Standard icon box sizes. Every icon in the app should be rendered through
/// [`icon_box`] with one of these so glyph size, centering and line height stay
/// uniform.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum IconSize {
    /// 12px - inline chips / badges.
    Xs,
    /// 14px - dense rows and small buttons.
    Sm,
    /// 16px - default control icon.
    #[default]
    Md,
    /// 18px - navigation rail (matches the reference rail's 18px icons).
    Lg,
    /// 22px - dock transport / hero controls.
    Xl,
    /// 28px - empty states and large affordances.
    Xxl,
}

impl IconSize {
    pub const fn px(self) -> f32 {
        match self {
            Self::Xs => 12.0,
            Self::Sm => 14.0,
            Self::Md => 16.0,
            Self::Lg => 18.0,
            Self::Xl => 22.0,
            Self::Xxl => 28.0,
        }
    }

    /// Font size used for the glyph inside the box. Symbols carry less ink than
    /// letters, so the glyph is slightly smaller than the box to avoid clipping
    /// descenders / tall arrows.
    pub fn font_px(self) -> f32 {
        (self.px() * 0.9).max(9.0)
    }
}

/// Renders a glyph in a fixed square box so every icon has identical size,
/// centering and baseline regardless of the glyph's intrinsic metrics.
/// Like [`icon_box`], but with an explicit pixel size for contexts that scale
/// with the layout (e.g. artwork fallbacks) instead of the fixed size scale.
pub fn icon_box_px(glyph: impl Into<SharedString>, box_px: f32, color: Rgba) -> Div {
    let raw: SharedString = glyph.into();
    let container = div()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .w(px(box_px))
        .h(px(box_px))
        .text_color(color);
    if let Some(path) = raw.strip_prefix(SVG_ICON_PREFIX) {
        return container.child(
            gpui::svg()
                .path(SharedString::from(path.to_string()))
                .size(px(box_px))
                .text_color(color),
        );
    }
    container
        .line_height(rems(1.0))
        .text_size(px(box_px))
        .whitespace_nowrap()
        .child(raw)
}

pub fn icon_box(glyph: impl Into<SharedString>, size: IconSize, color: Rgba) -> Div {
    let raw: SharedString = glyph.into();
    let box_px = size.px();
    let container = div()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .w(px(box_px))
        .h(px(box_px))
        .text_color(color);
    if let Some(path) = raw.strip_prefix(SVG_ICON_PREFIX) {
        return container.child(
            gpui::svg()
                .path(SharedString::from(path.to_string()))
                .size(px(box_px))
                .text_color(color),
        );
    }
    container
        .line_height(rems(1.0))
        .text_size(px(size.font_px()))
        .whitespace_nowrap()
        .child(raw)
}

macro_rules! define_wave_icons {
    ($( $variant:ident => $name:literal, $glyph:literal, [ $($alias:literal),* ] ; )*) => {
        /// Canonical icon identifiers, mirroring the names exported by the
        /// Tauri reference `WaveIcon.svelte` (plus filled variants).
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum WaveIcon {
            $($variant),*
        }

        /// Static metadata for a single icon.
        #[derive(Clone, Copy, Debug)]
        pub struct WaveIconSpec {
            /// Canonical override key (snake_case).
            pub name: &'static str,
            /// Default glyph in the unified monochrome family.
            pub glyph: &'static str,
            /// Alternative override keys accepted for this icon.
            pub aliases: &'static [&'static str],
        }

        impl WaveIcon {
            /// Every known icon, in declaration order.
            pub const ALL: &'static [WaveIcon] = &[$(WaveIcon::$variant),*];

            pub fn spec(self) -> WaveIconSpec {
                match self {
                    $(Self::$variant => WaveIconSpec {
                        name: $name,
                        glyph: $glyph,
                        aliases: &[$($alias),*],
                    }),*
                }
            }
        }
    };
}

define_wave_icons! {
    // Navigation
    Home => "home", "⌂", ["start", "dashboard"];
    Globe => "globe", "⊕", ["world", "web"];
    Stats => "stats", "◔", ["statistics", "chart", "analytics"];
    Search => "search", "⌕", ["find", "magnifier"];
    Library => "library", "♫", ["songs", "local"];
    Heart => "heart", "♡", ["like", "favorite"];
    HeartFilled => "heart_filled", "♥", ["liked"];
    Album => "album", "◉", ["disc", "record"];
    Artist => "artist", "☺", ["performer", "singer"];
    Contact => "contact", "☺", ["user", "person", "account", "profile", "auth"];
    Playlists => "playlists", "≣", ["playlist", "collections", "collection"];
    Download => "download", "↓", ["updates", "update"];
    Jam => "jam", "◎", ["party", "session", "together"];
    Settings => "settings", "⚙", ["cog", "preferences", "config"];
    History => "history", "↺", ["recent", "recents"];
    Mixes => "mixes", "♬", ["mix"];
    Podcast => "podcast", "◉", ["podcasts", "episodes"];
    Headphones => "headphones", "◠", ["headset"];
    Genres => "genres", "◈", ["genre", "tag"];
    Store => "store", "❖", ["shop", "marketplace"];
    Plugin => "plugin", "⚒", ["plugins", "extension", "addon"];

    // Transport
    Play => "play", "▶", ["resume", "now_playing"];
    Pause => "pause", "❚❚", [];
    Prev => "prev", "⏮", ["previous", "skip_back"];
    Next => "next", "⏭", ["skip_forward"];
    Shuffle => "shuffle", "⇄", [];
    Repeat => "repeat", "↻", ["repeat_all"];
    RepeatOne => "repeat_one", "↻¹", ["repeat1"];

    // Content & audio
    Music => "music", "♪", ["song", "note", "track"];
    Lyrics => "lyrics", "♪", ["karaoke"];
    Queue => "queue", "☰", ["up_next"];
    List => "list", "≡", ["rows"];
    AddToQueue => "add_to_queue", "⊞", ["enqueue"];
    Radio => "radio", "◎", ["station", "live"];
    Speaker => "speaker", "◖", ["output"];
    Volume => "volume", "◖", ["volume_medium"];
    VolumeHigh => "volume_high", "◖))", ["volume_up"];
    VolumeLow => "volume_low", "◖)", ["volume_down"];
    VolumeMute => "volume_mute", "◖✕", ["muted", "mute"];
    Eq => "eq", "▥", ["equalizer"];
    Visualizer => "visualizer", "≋", ["waveform", "spectrum"];
    Video => "video", "▣", ["canvas", "movie", "film"];
    StreamPath => "stream_path", "⇝", ["flow"];
    Gauge => "gauge", "◔", ["speed"];
    Activity => "activity", "∿", ["pulse"];

    // Window chrome & sizing
    PanelLeft => "panel_left", "◧", ["sidebar"];
    Command => "command", "⌘", ["cmd", "command_palette"];
    Terminal => "terminal", ">_", ["console", "devtools"];
    Close => "close", "✕", ["dismiss"];
    Clear => "clear", "⌫", ["clear_input"];
    Reset => "reset", "↺", ["restore"];
    ChromeMinimize => "chrome_minimize", "–", ["window_minimize"];
    ChromeMaximize => "chrome_maximize", "□", ["window_maximize"];
    ChromeRestore => "chrome_restore", "❐", ["window_restore"];
    Expand => "expand", "⤢", ["fullscreen"];
    Maximize => "maximize", "⤢", ["maximise"];
    ExitFullscreen => "exit_fullscreen", "⤡", ["restore_window"];
    MiniPlayer => "mini_player", "⤡", ["pip"];
    Minimize => "minimize", "⤡", ["minimise"];
    MiniContract => "mini_contract", "⤢", [];

    // Directional & sorting
    ChevronLeft => "chevron_left", "◂", [];
    ChevronRight => "chevron_right", "▸", [];
    ChevronUp => "chevron_up", "▴", [];
    ChevronDown => "chevron_down", "▾", [];
    ArrowLeft => "arrow_left", "←", ["back"];
    ArrowRight => "arrow_right", "→", ["forward"];
    Down => "down", "↓", [];
    Sort => "sort", "⇅", ["sortable"];
    SortUp => "sort_up", "↑", ["sort_ascending", "ascending"];
    SortDown => "sort_down", "↓", ["sort_descending", "descending"];

    // Actions, lists & settings
    More => "more", "⋯", ["ellipsis", "overflow", "menu_dots"];
    Plus => "plus", "+", ["add", "new"];
    Remove => "remove", "−", ["minus", "subtract"];
    Check => "check", "✓", ["done", "tick"];
    CheckList => "check_list", "☑", ["select_all"];
    Pin => "pin", "⌖", [];
    Pinned => "pinned", "⚲", [];
    Unpin => "unpin", "⌖", [];
    Edit => "edit", "✎", ["pencil", "rename"];
    Trash => "trash", "⌦", ["delete"];
    Clock => "clock", "◷", ["time"];
    Refresh => "refresh", "↻", ["reload", "retry"];
    Sync => "sync", "⟳", ["synchronize"];
    Info => "info", "ⓘ", ["help", "misc", "about", "diagnostics"];
    Alert => "alert", "⚠", ["warning", "attention"];
    Error => "error", "⊗", ["failure", "danger"];
    Blocked => "blocked", "⊘", ["block", "denied"];
    Bookmark => "bookmark", "⚑", ["saved"];
    ReadingMode => "reading_mode", "▤", ["reader"];
    FontSize => "font_size", "Aa", ["typography"];
    LocaleLanguage => "locale_language", "⊕", ["locale", "language"];
    Brush => "brush", "✐", ["paint"];
    Palette => "palette", "◐", ["theme", "color", "colors"];
    Link => "link", "⛓", ["chain", "url"];
    Share => "share", "⇗", ["send"];
    Copy => "copy", "⧉", ["duplicate", "clipboard"];
    External => "external", "↗", ["open_external", "new_window"];
    Folder => "folder", "▤", ["directory"];
    FolderOpen => "folder_open", "▥", ["open_folder"];
    Drive => "drive", "▭", ["disk", "storage"];
    Layers => "layers", "❐", ["stack"];
    Cloud => "cloud", "☁", ["remote", "sources"];
    Bug => "bug", "✸", ["debug", "issue"];
    Photo => "photo", "▦", ["image", "cover", "artwork"];
    Star => "star", "☆", ["rating"];
    StarFilled => "star_filled", "★", ["favorite_star"];
    Sparkles => "sparkles", "✦", ["moods", "mood", "magic", "ai"];
    Wand => "wand", "✎", ["magic_wand"];
    Compass => "compass", "⌖", ["discover", "explore"];
    Moon => "moon", "☾", ["dark", "night"];
    Sun => "sun", "☀", ["light", "day"];
    Upload => "upload", "↑", ["import"];
    Lock => "lock", "⚿", ["locked", "private"];
    Unlock => "unlock", "◇", ["unlocked", "public"];
    Gripper => "gripper", "⠿", ["drag", "handle"];
    GripperBar => "gripper_bar", "⋮", [];
}

impl WaveIcon {
    pub fn name(self) -> &'static str {
        self.spec().name
    }

    pub fn glyph(self) -> &'static str {
        self.spec().glyph
    }

    /// Phosphor SVG asset for this icon (Regular weight), when the pack has
    /// one. The JSON icon engine can override this per key.
    pub fn asset(self) -> Option<&'static str> {
        match self {
            WaveIcon::Home => Some("icons/phosphor/home.svg"),
            WaveIcon::Globe => Some("icons/phosphor/globe.svg"),
            WaveIcon::Stats => Some("icons/phosphor/stats.svg"),
            WaveIcon::Search => Some("icons/phosphor/search.svg"),
            WaveIcon::Library => Some("icons/phosphor/library.svg"),
            WaveIcon::Heart => Some("icons/phosphor/heart.svg"),
            WaveIcon::HeartFilled => Some("icons/phosphor/heart_filled.svg"),
            WaveIcon::Album => Some("icons/phosphor/album.svg"),
            WaveIcon::Artist => Some("icons/phosphor/artist.svg"),
            WaveIcon::Contact => Some("icons/phosphor/contact.svg"),
            WaveIcon::Playlists => Some("icons/phosphor/playlists.svg"),
            WaveIcon::Download => Some("icons/phosphor/download.svg"),
            WaveIcon::Jam => Some("icons/phosphor/jam.svg"),
            WaveIcon::Settings => Some("icons/phosphor/settings.svg"),
            WaveIcon::History => Some("icons/phosphor/history.svg"),
            WaveIcon::Mixes => Some("icons/phosphor/mixes.svg"),
            WaveIcon::Podcast => Some("icons/phosphor/podcast.svg"),
            WaveIcon::Headphones => Some("icons/phosphor/headphones.svg"),
            WaveIcon::Genres => Some("icons/phosphor/genres.svg"),
            WaveIcon::Store => Some("icons/phosphor/store.svg"),
            WaveIcon::Plugin => Some("icons/phosphor/plugin.svg"),
            WaveIcon::Play => Some("icons/phosphor/play.svg"),
            WaveIcon::Pause => Some("icons/phosphor/pause.svg"),
            WaveIcon::Prev => Some("icons/phosphor/prev.svg"),
            WaveIcon::Next => Some("icons/phosphor/next.svg"),
            WaveIcon::Shuffle => Some("icons/phosphor/shuffle.svg"),
            WaveIcon::Repeat => Some("icons/phosphor/repeat.svg"),
            WaveIcon::RepeatOne => Some("icons/phosphor/repeat_one.svg"),
            WaveIcon::Music => Some("icons/phosphor/music.svg"),
            WaveIcon::Lyrics => Some("icons/phosphor/lyrics.svg"),
            WaveIcon::Queue => Some("icons/phosphor/queue.svg"),
            WaveIcon::List => Some("icons/phosphor/list.svg"),
            WaveIcon::AddToQueue => Some("icons/phosphor/add_to_queue.svg"),
            WaveIcon::Radio => Some("icons/phosphor/radio.svg"),
            WaveIcon::Speaker => Some("icons/phosphor/speaker.svg"),
            WaveIcon::Volume => Some("icons/phosphor/volume.svg"),
            WaveIcon::VolumeHigh => Some("icons/phosphor/volume_high.svg"),
            WaveIcon::VolumeLow => Some("icons/phosphor/volume_low.svg"),
            WaveIcon::VolumeMute => Some("icons/phosphor/volume_mute.svg"),
            WaveIcon::Eq => Some("icons/phosphor/eq.svg"),
            WaveIcon::Visualizer => Some("icons/phosphor/visualizer.svg"),
            WaveIcon::Video => Some("icons/phosphor/video.svg"),
            WaveIcon::StreamPath => Some("icons/phosphor/stream_path.svg"),
            WaveIcon::Gauge => Some("icons/phosphor/gauge.svg"),
            WaveIcon::Activity => Some("icons/phosphor/activity.svg"),
            WaveIcon::PanelLeft => Some("icons/phosphor/panel_left.svg"),
            WaveIcon::Command => Some("icons/phosphor/command.svg"),
            WaveIcon::Terminal => Some("icons/phosphor/terminal.svg"),
            WaveIcon::Close => Some("icons/phosphor/close.svg"),
            WaveIcon::Clear => Some("icons/phosphor/clear.svg"),
            WaveIcon::Reset => Some("icons/phosphor/reset.svg"),
            WaveIcon::ChromeMinimize => Some("icons/phosphor/chrome_minimize.svg"),
            WaveIcon::ChromeMaximize => Some("icons/phosphor/chrome_maximize.svg"),
            WaveIcon::ChromeRestore => Some("icons/phosphor/chrome_restore.svg"),
            WaveIcon::Expand => Some("icons/phosphor/expand.svg"),
            WaveIcon::Maximize => Some("icons/phosphor/maximize.svg"),
            WaveIcon::ExitFullscreen => Some("icons/phosphor/exit_fullscreen.svg"),
            WaveIcon::MiniPlayer => Some("icons/phosphor/mini_player.svg"),
            WaveIcon::Minimize => Some("icons/phosphor/minimize.svg"),
            WaveIcon::MiniContract => Some("icons/phosphor/mini_contract.svg"),
            WaveIcon::ChevronLeft => Some("icons/phosphor/chevron_left.svg"),
            WaveIcon::ChevronRight => Some("icons/phosphor/chevron_right.svg"),
            WaveIcon::ChevronUp => Some("icons/phosphor/chevron_up.svg"),
            WaveIcon::ChevronDown => Some("icons/phosphor/chevron_down.svg"),
            WaveIcon::ArrowLeft => Some("icons/phosphor/arrow_left.svg"),
            WaveIcon::ArrowRight => Some("icons/phosphor/arrow_right.svg"),
            WaveIcon::Down => Some("icons/phosphor/down.svg"),
            WaveIcon::Sort => Some("icons/phosphor/sort.svg"),
            WaveIcon::SortUp => Some("icons/phosphor/sort_up.svg"),
            WaveIcon::SortDown => Some("icons/phosphor/sort_down.svg"),
            WaveIcon::More => Some("icons/phosphor/more.svg"),
            WaveIcon::Plus => Some("icons/phosphor/plus.svg"),
            WaveIcon::Remove => Some("icons/phosphor/remove.svg"),
            WaveIcon::Check => Some("icons/phosphor/check.svg"),
            WaveIcon::CheckList => Some("icons/phosphor/check_list.svg"),
            WaveIcon::Pin => Some("icons/phosphor/pin.svg"),
            WaveIcon::Pinned => Some("icons/phosphor/pinned.svg"),
            WaveIcon::Unpin => Some("icons/phosphor/unpin.svg"),
            WaveIcon::Edit => Some("icons/phosphor/edit.svg"),
            WaveIcon::Trash => Some("icons/phosphor/trash.svg"),
            WaveIcon::Clock => Some("icons/phosphor/clock.svg"),
            WaveIcon::Refresh => Some("icons/phosphor/refresh.svg"),
            WaveIcon::Sync => Some("icons/phosphor/sync.svg"),
            WaveIcon::Info => Some("icons/phosphor/info.svg"),
            WaveIcon::Alert => Some("icons/phosphor/alert.svg"),
            WaveIcon::Error => Some("icons/phosphor/error.svg"),
            WaveIcon::Blocked => Some("icons/phosphor/blocked.svg"),
            WaveIcon::Bookmark => Some("icons/phosphor/bookmark.svg"),
            WaveIcon::ReadingMode => Some("icons/phosphor/reading_mode.svg"),
            WaveIcon::FontSize => Some("icons/phosphor/font_size.svg"),
            WaveIcon::LocaleLanguage => Some("icons/phosphor/locale_language.svg"),
            WaveIcon::Brush => Some("icons/phosphor/brush.svg"),
            WaveIcon::Palette => Some("icons/phosphor/palette.svg"),
            WaveIcon::Link => Some("icons/phosphor/link.svg"),
            WaveIcon::Share => Some("icons/phosphor/share.svg"),
            WaveIcon::Copy => Some("icons/phosphor/copy.svg"),
            WaveIcon::External => Some("icons/phosphor/external.svg"),
            WaveIcon::Folder => Some("icons/phosphor/folder.svg"),
            WaveIcon::FolderOpen => Some("icons/phosphor/folder_open.svg"),
            WaveIcon::Drive => Some("icons/phosphor/drive.svg"),
            WaveIcon::Layers => Some("icons/phosphor/layers.svg"),
            WaveIcon::Cloud => Some("icons/phosphor/cloud.svg"),
            WaveIcon::Bug => Some("icons/phosphor/bug.svg"),
            WaveIcon::Photo => Some("icons/phosphor/photo.svg"),
            WaveIcon::Star => Some("icons/phosphor/star.svg"),
            WaveIcon::StarFilled => Some("icons/phosphor/star_filled.svg"),
            WaveIcon::Sparkles => Some("icons/phosphor/sparkles.svg"),
            WaveIcon::Wand => Some("icons/phosphor/wand.svg"),
            WaveIcon::Compass => Some("icons/phosphor/compass.svg"),
            WaveIcon::Moon => Some("icons/phosphor/moon.svg"),
            WaveIcon::Sun => Some("icons/phosphor/sun.svg"),
            WaveIcon::Upload => Some("icons/phosphor/upload.svg"),
            WaveIcon::Lock => Some("icons/phosphor/lock.svg"),
            WaveIcon::Unlock => Some("icons/phosphor/unlock.svg"),
            WaveIcon::Gripper => Some("icons/phosphor/gripper.svg"),
            WaveIcon::GripperBar => Some("icons/phosphor/gripper_bar.svg"),
        }
    }

    /// Solid (Fill) asset for active/selected contexts. Falls back to the
    /// Regular weight when the pack has no filled variant.
    pub fn asset_active(self) -> Option<&'static str> {
        match self {
            WaveIcon::Home => Some("icons/phosphor/home_fill.svg"),
            WaveIcon::Globe => Some("icons/phosphor/globe_fill.svg"),
            WaveIcon::Stats => Some("icons/phosphor/stats_fill.svg"),
            WaveIcon::Search => Some("icons/phosphor/search_fill.svg"),
            WaveIcon::Library => Some("icons/phosphor/library_fill.svg"),
            WaveIcon::Heart => Some("icons/phosphor/heart_fill.svg"),
            WaveIcon::Album => Some("icons/phosphor/album_fill.svg"),
            WaveIcon::Artist => Some("icons/phosphor/artist_fill.svg"),
            WaveIcon::Contact => Some("icons/phosphor/contact_fill.svg"),
            WaveIcon::Playlists => Some("icons/phosphor/playlists_fill.svg"),
            WaveIcon::Download => Some("icons/phosphor/download_fill.svg"),
            WaveIcon::Jam => Some("icons/phosphor/jam_fill.svg"),
            WaveIcon::Settings => Some("icons/phosphor/settings_fill.svg"),
            WaveIcon::History => Some("icons/phosphor/history_fill.svg"),
            WaveIcon::Mixes => Some("icons/phosphor/mixes_fill.svg"),
            WaveIcon::Podcast => Some("icons/phosphor/podcast_fill.svg"),
            WaveIcon::Headphones => Some("icons/phosphor/headphones_fill.svg"),
            WaveIcon::Genres => Some("icons/phosphor/genres_fill.svg"),
            WaveIcon::Store => Some("icons/phosphor/store_fill.svg"),
            WaveIcon::Plugin => Some("icons/phosphor/plugin_fill.svg"),
            WaveIcon::Star => Some("icons/phosphor/star_fill.svg"),
            _ => self.asset(),
        }
    }

    /// Looks up an icon by name, accepting any casing/separator style as well
    /// as registered aliases (`heart_filled`, `nowPlaying`, `now-playing`, …).
    pub fn from_name(name: &str) -> Option<Self> {
        let needle = normalize_icon_key(name);
        if needle.is_empty() {
            return None;
        }
        Self::ALL.iter().copied().find(|icon| {
            let spec = icon.spec();
            normalize_icon_key(spec.name) == needle
                || spec
                    .aliases
                    .iter()
                    .any(|alias| normalize_icon_key(alias) == needle)
        })
    }
}

impl Default for WaveIcon {
    fn default() -> Self {
        Self::Music
    }
}

pub fn parse_hex(hex: &str, fallback: u32) -> Rgba {
    let clean = hex.trim().trim_start_matches('#');
    let val = u32::from_str_radix(clean, 16).unwrap_or(fallback);
    if clean.len() == 8 {
        gpui::rgba(val)
    } else {
        gpui::rgb(val).into()
    }
}
