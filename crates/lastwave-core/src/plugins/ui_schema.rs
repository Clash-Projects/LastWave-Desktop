use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use crate::{CoreEvent, EventBus};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UiThemeLayout {
    pub preset_name: String,
    pub theme: ThemeTokens,
    pub layout: LayoutConfig,
    pub icons: HashMap<String, IconOverride>,
    pub karaoke: KaraokeStyle,
}

impl Default for UiThemeLayout {
    fn default() -> Self {
        Self {
            preset_name: "Midnight".to_string(),
            theme: ThemeTokens::default(),
            layout: LayoutConfig::default(),
            icons: HashMap::new(),
            karaoke: KaraokeStyle::default(),
        }
    }
}

impl UiThemeLayout {
    pub fn from_json_str(raw: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(raw)
    }

    pub fn to_json_pretty(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeTokens {
    // Background layers (app.css :root / WaveColors in tokens.ts).
    pub bg_base: String,
    pub bg_deep: String,
    pub bg_elevated: String,
    pub surface_raised: String,
    pub surface_overlay: String,
    pub bg_glass: String,
    pub glass_opacity: f32,
    pub dock_tint: String,
    pub dock_opacity: f32,
    pub rail_tint: String,
    pub rail_opacity: f32,
    // Lines.
    pub border: String,
    pub border_soft: String,
    // Text.
    pub text_primary: String,
    pub text_secondary: String,
    pub text_tertiary: String,
    // Accent and interaction washes.
    pub accent: String,
    pub on_accent: String,
    pub accent_subtle_alpha: f32,
    pub hover_alpha: f32,
    pub pressed_alpha: f32,
    pub success: String,
    pub warn: String,
    pub danger: String,
    // Lyrics.
    pub karaoke_active_line: String,
    pub karaoke_active_word: String,
    // Typography.
    pub font_family: String,
    pub font_size_base: f32,
    pub font_weight: u16,
    pub line_height: f32,
    // Spacing and shape.
    pub spacing_unit: f32,
    pub corner_radius: f32,
    pub radius_tiny: f32,
    pub radius_artwork: f32,
    pub radius_menu: f32,
    pub radius_floating: f32,
    pub radius_hero: f32,
    // Effects.
    pub blur_intensity: f32,
    pub glow_intensity: f32,
}

impl Default for ThemeTokens {
    fn default() -> Self {
        Self {
            bg_base: "#0e0e0e".to_string(),
            bg_deep: "#0a0a0a".to_string(),
            bg_elevated: "#161616".to_string(),
            surface_raised: "#1e1e1e".to_string(),
            surface_overlay: "#262626".to_string(),
            bg_glass: "#161616".to_string(),
            glass_opacity: 0.88,
            dock_tint: "#141414".to_string(),
            dock_opacity: 0.94,
            rail_tint: "#0e0e0e".to_string(),
            rail_opacity: 0.90,
            border: "#2b2b2b".to_string(),
            border_soft: "#1f1f1f".to_string(),
            text_primary: "#f5f4f0".to_string(),
            text_secondary: "#a8a6a0".to_string(),
            text_tertiary: "#8a8880".to_string(),
            accent: "#f5f4f0".to_string(),
            on_accent: "#000000".to_string(),
            accent_subtle_alpha: 0.14,
            hover_alpha: 0.07,
            pressed_alpha: 0.12,
            success: "#7be3a8".to_string(),
            warn: "#e0a030".to_string(),
            danger: "#e0506a".to_string(),
            karaoke_active_line: "#f5f4f0".to_string(),
            karaoke_active_word: "#f5f4f0".to_string(),
            font_family: "Segoe UI".to_string(),
            font_size_base: 13.0,
            font_weight: 400,
            line_height: 20.0,
            spacing_unit: 4.0,
            corner_radius: 10.0,
            radius_tiny: 6.0,
            radius_artwork: 12.0,
            radius_menu: 14.0,
            radius_floating: 20.0,
            radius_hero: 24.0,
            blur_intensity: 12.0,
            glow_intensity: 0.6,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NavPosition {
    Left,
    Right,
    Top,
    Hidden,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DockPosition {
    Bottom,
    Top,
    Floating,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DockWidget {
    Artwork,
    TrackInfo,
    Transport,
    Seekbar,
    Volume,
    LyricsBtn,
    QueueBtn,
    EqBtn,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LayoutConfig {
    pub nav_position: NavPosition,
    pub nav_width: f32,
    pub nav_collapsed: bool,
    pub dock_position: DockPosition,
    pub dock_height: f32,
    pub dock_left: Vec<DockWidget>,
    pub dock_center: Vec<DockWidget>,
    pub dock_right: Vec<DockWidget>,
    pub frameless: bool,
    pub mica_acrylic: bool,
    pub titlebar_buttons_right: bool,
}

impl Default for LayoutConfig {
    fn default() -> Self {
        Self {
            nav_position: NavPosition::Left,
            nav_width: 200.0,
            nav_collapsed: false,
            dock_position: DockPosition::Bottom,
            dock_height: 68.0,
            dock_left: vec![DockWidget::Artwork, DockWidget::TrackInfo],
            dock_center: vec![DockWidget::Transport, DockWidget::Seekbar],
            // Matches the reference dock's right cluster order: Queue, EQ, Volume
            // (expand / mini / overflow are appended by the dock itself).
            dock_right: vec![DockWidget::QueueBtn, DockWidget::EqBtn, DockWidget::Volume],
            frameless: true,
            mica_acrylic: true,
            titlebar_buttons_right: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct IconOverride {
    pub icon: String,
    pub label: Option<String>,
    pub visible: bool,
}

impl Default for IconOverride {
    fn default() -> Self {
        Self {
            icon: String::new(),
            label: None,
            visible: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KaraokeAlign {
    Left,
    Center,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KaraokeHighlightMode {
    Fill,
    Glow,
    Scale,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct KaraokeStyle {
    pub align: KaraokeAlign,
    pub font_size: f32,
    pub line_spacing: f32,
    pub highlight_mode: KaraokeHighlightMode,
    pub inactive_opacity: f32,
    pub inactive_blur: f32,
    pub show_translation: bool,
    // Layout & typography
    /// Horizontal viewport inset of the lyrics column, in px.
    pub inset_px: f32,
    /// Multiplier applied to the font size to get the painted line height.
    pub line_height_factor: f32,
    /// Vertical breathing room above/below each line's text, in px.
    pub line_pad_y: f32,
    /// Gap between a line and its romanization / translation sublines, in px.
    pub subline_gap: f32,
    /// Extra gap inserted before a new stanza, in px.
    pub stanza_gap: f32,
    /// Romanization font size relative to the main lyric size.
    pub roman_scale: f32,
    /// Translation font size relative to the main lyric size.
    pub translation_scale: f32,
    // Depth & focus
    /// Font scale of lines far from the active line (active line is 1.0).
    pub near_scale: f32,
    /// Opacity one line away from the active line.
    pub opacity_near: f32,
    /// Opacity three or more lines away from the active line.
    pub opacity_far: f32,
    /// Height of the top/bottom viewport dissolve, in px.
    pub edge_fade_px: f32,
    /// Where the active line sits vertically (0.0 = top, 1.0 = bottom).
    pub focal_ratio: f32,
    // Motion
    /// Critically damped spring stiffness for follow scrolling (1/s^2).
    pub spring_stiffness: f32,
    /// Damping ratio; 1.0 is critically damped (no overshoot).
    pub spring_damping_ratio: f32,
    /// Width of the soft gradient feather at the karaoke sweep edge, in px.
    pub sweep_feather_px: f32,
    /// Exponent of the cubic-ish ease-out applied to word sweep progress.
    pub sweep_ease_power: f32,
    /// Upward float of the syllable currently being sung, in px.
    pub active_word_float_px: f32,
    /// Opacity of not-yet-sung text on the active line.
    pub unsung_opacity: f32,
    /// Background wash behind an active line in `glow` highlight mode.
    pub glow_alpha: f32,
    /// Opacity of romanization sublines.
    pub roman_opacity: f32,
    /// Opacity of translation sublines.
    pub translation_opacity: f32,
    // Timing
    /// Step of the manual sync offset buttons, in ms.
    pub sync_offset_step_ms: i64,
    /// How long manual scrolling suspends follow mode, in ms.
    pub manual_scroll_yield_ms: u64,
    /// Frame cadence for the instrumental breathing dots, in ms.
    pub instrumental_pulse_ms: u64,
    /// Period of one instrumental dot breath, in ms.
    pub instrumental_breath_ms: u64,
}

impl Default for KaraokeStyle {
    fn default() -> Self {
        Self {
            // Reference defaults: left-aligned lines at 36px, 6px apart,
            // with the distance fade baked into the view (multiplier 1.0).
            align: KaraokeAlign::Left,
            font_size: 36.0,
            line_spacing: 6.0,
            highlight_mode: KaraokeHighlightMode::Fill,
            inactive_opacity: 1.0,
            inactive_blur: 0.0,
            show_translation: true,
            inset_px: 32.0,
            line_height_factor: 1.30,
            line_pad_y: 4.0,
            subline_gap: 3.0,
            stanza_gap: 18.0,
            roman_scale: 0.44,
            translation_scale: 0.50,
            near_scale: 0.92,
            opacity_near: 0.55,
            opacity_far: 0.28,
            edge_fade_px: 48.0,
            focal_ratio: 0.40,
            // 200 stiffness at ratio 1.0 is a damping coefficient of ~28:
            // tracks the active line in ~150ms with no overshoot.
            spring_stiffness: 200.0,
            spring_damping_ratio: 1.0,
            sweep_feather_px: 8.0,
            sweep_ease_power: 3.0,
            active_word_float_px: 1.5,
            unsung_opacity: 0.40,
            glow_alpha: 0.10,
            roman_opacity: 0.72,
            translation_opacity: 0.92,
            sync_offset_step_ms: 50,
            manual_scroll_yield_ms: 2500,
            instrumental_pulse_ms: 120,
            instrumental_breath_ms: 900,
        }
    }
}

/// Polls `path` for changes and emits `CoreEvent::PluginEvent` with `"ui_theme_layout"`,
/// or `CoreEvent::Toast` when the file exists and contains invalid JSON.
pub fn spawn_preset_watcher(path: PathBuf, event_bus: EventBus) {
    tokio::spawn(async move {
        let mut last_modified = None;
        loop {
            match tokio::fs::metadata(&path).await {
                Ok(meta) => {
                    if let Ok(modified) = meta.modified() {
                        if last_modified != Some(modified) {
                            last_modified = Some(modified);
                            match tokio::fs::read_to_string(&path).await {
                                Ok(raw) => match UiThemeLayout::from_json_str(&raw) {
                                    Ok(layout) => {
                                        if let Ok(payload) = serde_json::to_value(&layout) {
                                            event_bus.emit(CoreEvent::PluginEvent {
                                                plugin_id: "ui_theme_layout".to_string(),
                                                payload,
                                            });
                                        }
                                    }
                                    Err(err) => {
                                        event_bus.emit(CoreEvent::Toast {
                                            level: "error".to_string(),
                                            message: format!("Invalid {}: {err}", path.display()),
                                        });
                                    }
                                },
                                Err(err) => {
                                    event_bus.emit(CoreEvent::Toast {
                                        level: "error".to_string(),
                                        message: format!(
                                            "Failed to read {}: {err}",
                                            path.display()
                                        ),
                                    });
                                }
                            }
                        }
                    }
                }
                Err(_) => {
                    // File does not exist yet (or was removed): reset mtime without spamming toasts.
                    last_modified = None;
                }
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    });
}
