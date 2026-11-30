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
        &[0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
    );

    /// Tight sub-bass, low-mid dip, presence lift and an air shelf.
    pub const STUDIO_MASTER: EqPreset = EqPreset::new(
        "Studio Master",
        &[2.7, 2.5, 2.2, 1.1, -0.5, -2.6, -1.2, 0.0, 1.2, 2.4, 3.3, 4.0, 4.2, 4.5, 4.8],
    );

    pub const VOCAL_CLARITY: EqPreset = EqPreset::new(
        "Vocal Clarity",
        &[-1.2, -0.9, -0.5, -0.2, 0.4, 1.0, 2.0, 2.8, 3.5, 3.0, 2.5, 2.0, 1.7, 1.3, 1.0],
    );

    pub const DEEP_BASS_CLEAN: EqPreset = EqPreset::new(
        "Deep Bass Clean",
        &[4.8, 4.3, 3.5, 2.8, 1.6, 0.0, -0.3, -0.3, 0.0, 0.0, 0.0, 0.0, 0.3, 0.5, 0.5],
    );

    pub const ROCK: EqPreset = EqPreset::new(
        "Rock",
        &[3.8, 3.5, 3.0, 2.0, 0.6, -1.0, -0.9, -0.4, 0.5, 1.5, 2.3, 3.0, 3.5, 3.9, 4.0],
    );

    pub const POP: EqPreset = EqPreset::new(
        "Pop",
        &[-0.8, -0.5, 0.0, 0.7, 1.4, 2.0, 1.9, 1.5, 1.0, 0.7, 0.7, 1.0, 1.5, 2.0, 2.5],
    );

    pub const ELECTRONIC: EqPreset = EqPreset::new(
        "Electronic",
        &[4.2, 3.8, 3.0, 2.3, 1.1, -0.5, 0.2, 1.0, 2.0, 2.3, 2.5, 2.5, 3.0, 3.5, 4.0],
    );

    pub const RNB: EqPreset = EqPreset::new(
        "R&B",
        &[4.8, 4.3, 3.5, 2.5, 1.1, -0.5, -0.7, -0.4, 0.5, 1.4, 2.0, 2.5, 2.8, 3.0, 3.0],
    );

    pub const ACOUSTIC: EqPreset = EqPreset::new(
        "Acoustic",
        &[2.8, 2.5, 2.0, 1.7, 1.3, 1.0, 1.5, 1.9, 2.0, 1.5, 1.1, 1.0, 1.1, 1.3, 1.5],
    );

    pub const CLASSICAL: EqPreset = EqPreset::new(
        "Classical",
        &[2.8, 2.5, 2.0, 1.7, 1.0, 0.0, 0.0, 0.2, 0.5, 1.4, 1.9, 2.0, 2.5, 2.9, 3.0],
    );

    pub const JAZZ: EqPreset = EqPreset::new(
        "Jazz",
        &[2.2, 1.9, 1.5, 1.2, 0.5, -0.5, 0.0, 0.5, 1.0, 1.5, 1.9, 2.0, 2.3, 2.5, 2.5],
    );

    pub const TREBLE_AIR: EqPreset = EqPreset::new(
        "Treble Air",
        &[0.0, 0.0, 0.0, -0.3, -0.5, -0.5, 0.0, 0.5, 1.0, 1.5, 2.2, 3.0, 3.7, 4.3, 5.0],
    );

    pub const BASS_BOOST: EqPreset = EqPreset::new(
        "Bass Boost",
        &[6.0, 5.6, 5.0, 4.0, 2.8, 1.5, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
    );

    pub const WARM: EqPreset = EqPreset::new(
        "Warm",
        &[2.0, 2.0, 2.0, 1.7, 1.3, 1.0, 0.7, 0.3, 0.0, -0.3, -0.7, -1.2, -1.7, -2.3, -2.8],
    );

    pub const BRIGHT: EqPreset = EqPreset::new(
        "Bright",
        &[-1.0, -0.8, -0.5, -0.2, 0.0, 0.0, 0.0, 0.2, 0.5, 1.2, 2.0, 3.0, 3.7, 4.2, 4.5],
    );

    pub const LATE_NIGHT: EqPreset = EqPreset::new(
        "Late Night",
        &[1.5, 1.3, 1.0, 0.7, 0.3, 0.0, 0.0, 0.2, 0.5, 0.8, 1.0, 1.0, 0.7, 0.3, 0.0],
    );

    pub const SPEECH: EqPreset = EqPreset::new(
        "Speech / Podcast",
        &[-4.0, -3.6, -3.0, -2.0, -1.0, 0.0, 1.0, 2.0, 3.0, 3.3, 3.2, 2.5, 1.2, 0.0, -1.0],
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EqualizerState {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_preset_name")]
    pub preset_name: String,
    #[serde(default = "default_gains_db")]
    pub gains_db: Vec<f64>,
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
}
