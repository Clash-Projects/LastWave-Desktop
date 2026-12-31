//! Equalizer models and presets ported from LastWave-Native.
//!
//! 15 bands on ISO 2/3-octave centres. Gain range is
//! ±8 dB to guarantee clean, unclipped, audiophile-grade output.

use std::borrow::Cow;

use serde::{Deserialize, Serialize};

/// ISO 1/3-octave series taken every other step: 15 bands, 2/3 octave apart.
pub const EQ_BAND_FREQS_HZ: [i32; 15] = [
    25, 40, 63, 100, 160, 250, 400, 630, 1000, 1600, 2500, 4000, 6300, 10000, 16000,
];

/// Filter width in octaves, matching the band spacing.
pub const EQ_BAND_WIDTH_OCT: f64 = 2.0 / 3.0;

pub const EQ_MAX_GAIN_DB: f64 = 8.0;

/// Compact frequency label under each band slider ("25", "630", "1.6k", "16k"...).
pub fn eq_band_label(hz: i32) -> String {
    if hz >= 1000 && hz % 1000 == 0 {
        format!("{}k", hz / 1000)
    } else if hz >= 1000 {
        format!("{:.1}k", f64::from(hz) / 1000.0)
    } else {
        hz.to_string()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EqPreset {
    pub name: Cow<'static, str>,
    pub gains_db: Cow<'static, [f64]>,
}

impl EqPreset {
    pub const fn new(name: &'static str, gains_db: &'static [f64; 15]) -> Self {
        Self {
            name: Cow::Borrowed(name),
            gains_db: Cow::Borrowed(gains_db),
        }
    }
}

/// Listening-tested curves from LastWave-Native.
pub struct EqualizerPresets;

impl EqualizerPresets {
    pub const CUSTOM_NAME: &'static str = "Custom";

    pub const FLAT: EqPreset = EqPreset::new(
        "Default",
        &[
            0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
        ],
    );

    /// Tight sub-bass, low-mid dip, presence lift and an air shelf.
    pub const STUDIO_MASTER: EqPreset = EqPreset::new(
        "Studio Master",
        &[
            2.7, 2.5, 2.2, 1.1, -0.5, -2.6, -1.2, 0.0, 1.2, 2.4, 3.3, 4.0, 4.2, 4.5, 4.8,
        ],
    );

    pub const VOCAL_CLARITY: EqPreset = EqPreset::new(
        "Vocal Clarity",
        &[
            -1.2, -0.9, -0.5, -0.2, 0.4, 1.0, 2.0, 2.8, 3.5, 3.0, 2.5, 2.0, 1.7, 1.3, 1.0,
        ],
    );

    pub const DEEP_BASS_CLEAN: EqPreset = EqPreset::new(
        "Deep Bass Clean",
        &[
            4.8, 4.3, 3.5, 2.8, 1.6, 0.0, -0.3, -0.3, 0.0, 0.0, 0.0, 0.0, 0.3, 0.5, 0.5,
        ],
    );

    pub const ROCK: EqPreset = EqPreset::new(
        "Rock",
        &[
            3.8, 3.5, 3.0, 2.0, 0.6, -1.0, -0.9, -0.4, 0.5, 1.5, 2.3, 3.0, 3.5, 3.9, 4.0,
        ],
    );

    pub const POP: EqPreset = EqPreset::new(
        "Pop",
        &[
            -0.8, -0.5, 0.0, 0.7, 1.4, 2.0, 1.9, 1.5, 1.0, 0.7, 0.7, 1.0, 1.5, 2.0, 2.5,
        ],
    );

    pub const ELECTRONIC: EqPreset = EqPreset::new(
        "Electronic",
        &[
            4.2, 3.8, 3.0, 2.3, 1.1, -0.5, 0.2, 1.0, 2.0, 2.3, 2.5, 2.5, 3.0, 3.5, 4.0,
        ],
    );

    pub const RNB: EqPreset = EqPreset::new(
        "R&B",
        &[
            4.8, 4.3, 3.5, 2.5, 1.1, -0.5, -0.7, -0.4, 0.5, 1.4, 2.0, 2.5, 2.8, 3.0, 3.0,
        ],
    );

    pub const ACOUSTIC: EqPreset = EqPreset::new(
        "Acoustic",
        &[
            2.8, 2.5, 2.0, 1.7, 1.3, 1.0, 1.5, 1.9, 2.0, 1.5, 1.1, 1.0, 1.1, 1.3, 1.5,
        ],
    );

    pub const CLASSICAL: EqPreset = EqPreset::new(
        "Classical",
        &[
            2.8, 2.5, 2.0, 1.7, 1.0, 0.0, 0.0, 0.2, 0.5, 1.4, 1.9, 2.0, 2.5, 2.9, 3.0,
        ],
    );

    pub const JAZZ: EqPreset = EqPreset::new(
        "Jazz",
        &[
            2.2, 1.9, 1.5, 1.2, 0.5, -0.5, 0.0, 0.5, 1.0, 1.5, 1.9, 2.0, 2.3, 2.5, 2.5,
        ],
    );

    pub const TREBLE_AIR: EqPreset = EqPreset::new(
        "Treble Air",
        &[
            0.0, 0.0, 0.0, -0.3, -0.5, -0.5, 0.0, 0.5, 1.0, 1.5, 2.2, 3.0, 3.7, 4.3, 5.0,
        ],
    );

    pub const BASS_BOOST: EqPreset = EqPreset::new(
        "Bass Boost",
        &[
            6.0, 5.6, 5.0, 4.0, 2.8, 1.5, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
        ],
    );

    pub const WARM: EqPreset = EqPreset::new(
        "Warm",
        &[
            2.0, 2.0, 2.0, 1.7, 1.3, 1.0, 0.7, 0.3, 0.0, -0.3, -0.7, -1.2, -1.7, -2.3, -2.8,
        ],
    );

    pub const BRIGHT: EqPreset = EqPreset::new(
        "Bright",
        &[
            -1.0, -0.8, -0.5, -0.2, 0.0, 0.0, 0.0, 0.2, 0.5, 1.2, 2.0, 3.0, 3.7, 4.2, 4.5,
        ],
    );

    pub const LATE_NIGHT: EqPreset = EqPreset::new(
        "Late Night",
        &[
            1.5, 1.3, 1.0, 0.7, 0.3, 0.0, 0.0, 0.2, 0.5, 0.8, 1.0, 1.0, 0.7, 0.3, 0.0,
        ],
    );

    pub const SPEECH: EqPreset = EqPreset::new(
        "Speech / Podcast",
        &[
            -4.0, -3.6, -3.0, -2.0, -1.0, 0.0, 1.0, 2.0, 3.0, 3.3, 3.2, 2.5, 1.2, 0.0, -1.0,
        ],
    );

    pub const ALL: [EqPreset; 17] = [
        Self::FLAT,
        Self::STUDIO_MASTER,
        Self::VOCAL_CLARITY,
        Self::DEEP_BASS_CLEAN,
        Self::BASS_BOOST,
        Self::WARM,
        Self::BRIGHT,
        Self::LATE_NIGHT,
        Self::ROCK,
        Self::POP,
        Self::ELECTRONIC,
        Self::RNB,
        Self::ACOUSTIC,
        Self::CLASSICAL,
        Self::JAZZ,
        Self::TREBLE_AIR,
        Self::SPEECH,
    ];

    pub fn by_name(name: &str) -> Option<EqPreset> {
        let target = name.to_lowercase();
        Self::ALL
            .iter()
            .find(|preset| preset.name.to_lowercase() == target)
            .cloned()
    }
}

/// Most user presets that can be saved.
pub const MAX_USER_PRESETS: usize = 20;

/// Longest preset name accepted.
pub const MAX_PRESET_NAME_CHARS: usize = 40;

/// Most filters read from one parametric EQ file.
pub const PEQ_MAX_FILTERS: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PeqFilterKind {
    Peaking,
    LowShelf,
    HighShelf,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeqFilter {
    pub kind: PeqFilterKind,
    pub freq_hz: f64,
    pub gain_db: f64,
    pub q: f64,
}

/// A parametric EQ profile, e.g. an AutoEq headphone correction.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParametricEq {
    pub name: String,
    #[serde(default)]
    pub source: String,
    pub preamp_db: f64,
    pub filters: Vec<PeqFilter>,
}

impl ParametricEq {
    /// Parses AutoEq / Equalizer APO `ParametricEQ.txt` text:
    ///
    /// ```text
    /// Preamp: -6.3 dB
    /// Filter 1: ON LSC Fc 105 Hz Gain 6.5 dB Q 0.70
    /// Filter 2: ON PK Fc 125 Hz Gain -2.7 dB Q 0.55
    /// ```
    ///
    /// The text is untrusted: values are clamped, OFF / unknown filters are
    /// skipped, and at most [`PEQ_MAX_FILTERS`] are kept. `None` when no
    /// usable filter is found.
    pub fn parse(name: &str, source: &str, text: &str) -> Option<Self> {
        let mut preamp_db = 0.0;
        let mut filters = Vec::new();
        for line in text.lines() {
            let line = line.trim();
            if let Some(rest) = line.strip_prefix("Preamp:") {
                if let Some(v) = rest.split_whitespace().next().and_then(parse_finite) {
                    preamp_db = v.clamp(-30.0, 0.0);
                }
                continue;
            }
            if !line.starts_with("Filter") || filters.len() >= PEQ_MAX_FILTERS {
                continue;
            }
            let tokens: Vec<&str> = line.split_whitespace().collect();
            let Some(on_idx) = tokens.iter().position(|t| *t == "ON") else {
                continue;
            };
            let kind = match tokens.get(on_idx + 1).copied() {
                Some("PK") | Some("PEQ") => PeqFilterKind::Peaking,
                Some("LSC") | Some("LS") => PeqFilterKind::LowShelf,
                Some("HSC") | Some("HS") => PeqFilterKind::HighShelf,
                _ => continue,
            };
            let value_after = |key: &str| {
                tokens
                    .iter()
                    .position(|t| *t == key)
                    .and_then(|i| tokens.get(i + 1).copied())
                    .and_then(parse_finite)
            };
            let (Some(freq), Some(gain)) = (value_after("Fc"), value_after("Gain")) else {
                continue;
            };
            filters.push(PeqFilter {
                kind,
                freq_hz: freq.clamp(20.0, 20_000.0),
                gain_db: gain.clamp(-20.0, 20.0),
                q: value_after("Q").unwrap_or(0.7).clamp(0.1, 10.0),
            });
        }
        if filters.is_empty() {
            return None;
        }
        Some(Self {
            name: name.to_string(),
            source: source.to_string(),
            preamp_db,
            filters,
        })
    }
}

fn parse_finite(s: &str) -> Option<f64> {
    s.parse::<f64>().ok().filter(|v| v.is_finite())
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EqualizerState {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_preset_name")]
    pub preset_name: String,
    #[serde(default = "default_gains_db")]
    pub gains_db: Vec<f64>,
    /// Headphone correction (AutoEq) applied before the graphic EQ.
    #[serde(default)]
    pub autoeq: Option<ParametricEq>,
    /// User-saved presets, at most [`MAX_USER_PRESETS`].
    #[serde(default)]
    pub user_presets: Vec<EqPreset>,
    /// Studio Master Clarity curve; used only while the EQ is off or flat.
    #[serde(default)]
    pub clarity: bool,
    /// Vocal control: -100 instrumental only, 0 off, 100 vocals only.
    #[serde(default)]
    pub vocals: i64,
    /// Reverb mix: 0 off, 100 full.
    #[serde(default)]
    pub reverb: i64,
}

fn default_preset_name() -> String {
    "Default".to_string()
}

fn default_gains_db() -> Vec<f64> {
    vec![0.0; EQ_BAND_FREQS_HZ.len()]
}

impl Default for EqualizerState {
    fn default() -> Self {
        Self {
            enabled: false,
            preset_name: default_preset_name(),
            gains_db: default_gains_db(),
            autoeq: None,
            user_presets: Vec::new(),
            clarity: false,
            vocals: 0,
            reverb: 0,
        }
    }
}

impl EqualizerState {
    /// Gains actually sent to the filter: the user curve when enabled, flat otherwise.
    pub fn combined_gains_db(&self) -> Vec<f64> {
        (0..EQ_BAND_FREQS_HZ.len())
            .map(|i| {
                if !self.enabled {
                    return 0.0;
                }
                self.gains_db
                    .get(i)
                    .copied()
                    .unwrap_or(0.0)
                    .clamp(-EQ_MAX_GAIN_DB, EQ_MAX_GAIN_DB)
            })
            .collect()
    }

    pub fn is_processing_active(&self) -> bool {
        self.enabled
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn band_labels_and_preset_lookups() {
        assert_eq!(eq_band_label(25), "25");
        assert_eq!(eq_band_label(1000), "1k");
        assert_eq!(eq_band_label(1600), "1.6k");
        assert_eq!(eq_band_label(16000), "16k");

        assert_eq!(
            EqualizerPresets::by_name("studio master").unwrap().name,
            "Studio Master"
        );
        assert!(EqualizerPresets::by_name("nonexistent").is_none());
    }

    #[test]
    fn combined_gains_clamps_and_respects_enabled() {
        let mut state = EqualizerState {
            enabled: true,
            preset_name: "Custom".to_string(),
            gains_db: {
                let mut g = vec![0.0; EQ_BAND_FREQS_HZ.len()];
                g[0] = 9.0;
                g[1] = -2.0;
                g
            },
            ..Default::default()
        };
        let combined = state.combined_gains_db();
        assert_eq!(combined.len(), EQ_BAND_FREQS_HZ.len());
        assert!((combined[0] - EQ_MAX_GAIN_DB).abs() < 1e-9);
        assert!((combined[1] + 2.0).abs() < 1e-9);
        assert!(state.is_processing_active());

        state.enabled = false;
        assert!(state.combined_gains_db().iter().all(|g| *g == 0.0));
        assert!(!state.is_processing_active());
    }

    #[test]
    fn parses_autoeq_parametric_text_and_clamps() {
        let text = "Preamp: -6.3 dB\n\
                    Filter 1: ON LSC Fc 105 Hz Gain 6.5 dB Q 0.70\n\
                    Filter 2: ON PK Fc 125 Hz Gain -2.7 dB Q 0.55\n\
                    Filter 3: OFF PK Fc 900 Hz Gain 2 dB Q 1\n\
                    Filter 4: ON HSC Fc 10000 Hz Gain -3.1 dB Q 0.70\n\
                    Filter 5: ON PK Fc 99999 Hz Gain 99 dB Q 0\n\
                    Filter 6: ON XYZ Fc 100 Hz Gain 1 dB Q 1\n";
        let peq = ParametricEq::parse("HD 600", "oratory1990", text).unwrap();
        assert!((peq.preamp_db + 6.3).abs() < 1e-9);
        assert_eq!(peq.filters.len(), 4);
        assert_eq!(peq.filters[0].kind, PeqFilterKind::LowShelf);
        assert_eq!(peq.filters[1].kind, PeqFilterKind::Peaking);
        assert_eq!(peq.filters[2].kind, PeqFilterKind::HighShelf);
        let wild = &peq.filters[3];
        assert_eq!((wild.freq_hz, wild.gain_db, wild.q), (20_000.0, 20.0, 0.1));

        assert!(ParametricEq::parse("x", "", "Preamp: -3 dB\n").is_none());
        assert!(ParametricEq::parse("x", "", "<html>not found</html>").is_none());
    }
}
