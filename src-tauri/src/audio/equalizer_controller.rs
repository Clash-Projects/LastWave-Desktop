use std::borrow::Cow;
use std::sync::{Arc, RwLock};

use crate::audio::eq_dsp::equalizer_stages;
use crate::models::equalizer_models::{
    EqPreset, EqualizerPresets, EqualizerState, ParametricEq, EQ_BAND_FREQS_HZ, EQ_MAX_GAIN_DB,
    MAX_PRESET_NAME_CHARS, MAX_USER_PRESETS,
};
use crate::storage::prefs::Prefs;

pub type AudioFilterSink = Arc<dyn Fn(&str) + Send + Sync>;

/// Controller for the 15-band graphic equalizer and AutoEq correction.
pub struct EqualizerController {
    prefs: Arc<Prefs>,
    state: RwLock<EqualizerState>,
    filter_sink: RwLock<Option<AudioFilterSink>>,
}

impl EqualizerController {
    pub fn new(prefs: Arc<Prefs>) -> Self {
        Self::with_filter_sink(prefs, None)
    }

    pub fn with_filter_sink(prefs: Arc<Prefs>, filter_sink: Option<AudioFilterSink>) -> Self {
        let controller = Self {
            prefs,
            state: RwLock::new(EqualizerState::default()),
            filter_sink: RwLock::new(filter_sink),
        };
        controller.load_from_prefs();
        controller
    }

    pub fn set_filter_sink(&self, filter_sink: Option<AudioFilterSink>) {
        if let Ok(mut guard) = self.filter_sink.write() {
            *guard = filter_sink;
        }
        self.apply_to_player();
    }

    pub fn state(&self) -> EqualizerState {
        self.state
            .read()
            .map(|s| s.clone())
            .unwrap_or_default()
    }

    fn load_from_prefs(&self) {
        let enabled = self.prefs.equalizer_enabled();
        let preset_name = self.prefs.equalizer_preset();
        let user_presets = Self::load_user_presets(&self.prefs.equalizer_user_presets());

        let parsed: Vec<f64> = self
            .prefs
            .equalizer_gains()
            .split(',')
            .filter_map(|s| s.trim().parse::<f64>().ok())
            .filter(|g| g.is_finite())
            .collect();
        // Gains saved by the old 10-band EQ don't fit; fall back to the named preset.
        let gains = if parsed.len() == EQ_BAND_FREQS_HZ.len() {
            parsed
                .into_iter()
                .map(|g| g.clamp(-EQ_MAX_GAIN_DB, EQ_MAX_GAIN_DB))
                .collect()
        } else if let Some(found) = Self::find_preset(&user_presets, &preset_name) {
            found.gains_db.to_vec()
        } else {
            EqualizerPresets::FLAT.gains_db.to_vec()
        };

        let autoeq = serde_json::from_str::<ParametricEq>(&self.prefs.equalizer_autoeq()).ok();

        if let Ok(mut guard) = self.state.write() {
            *guard = EqualizerState {
                enabled,
                preset_name,
                gains_db: gains,
                autoeq,
                user_presets,
                clarity: self.prefs.studio_clarity_enabled(),
                vocals: self.prefs.vocals(),
                reverb: self.prefs.reverb(),
            };
        }

        self.apply_to_player();
    }

    pub fn set_enabled(&self, enabled: bool) {
        if let Ok(mut guard) = self.state.write() {
            guard.enabled = enabled;
        }
        self.prefs.set_equalizer_enabled(enabled);
        self.apply_to_player();
    }

    pub fn toggle_enabled(&self) {
        let next = !self.state().enabled;
        self.set_enabled(next);
    }

    pub fn apply_preset(&self, preset: &EqPreset) {
        let gains = preset.gains_db.to_vec();
        let serialized = Self::serialize_gains(&gains);
        if let Ok(mut guard) = self.state.write() {
            guard.enabled = true;
            guard.preset_name = preset.name.to_string();
            guard.gains_db = gains;
        }
        self.prefs.set_equalizer_enabled(true);
        self.prefs.set_equalizer_preset(&preset.name);
        self.prefs.set_equalizer_gains(&serialized);
        self.apply_to_player();
    }

    pub fn set_band_gain(&self, band_index: usize, gain_db: f64) {
        if band_index >= EQ_BAND_FREQS_HZ.len() || !gain_db.is_finite() {
            return;
        }
        let clamped = gain_db.clamp(-EQ_MAX_GAIN_DB, EQ_MAX_GAIN_DB);
        let rounded = format!("{clamped:.1}")
            .parse::<f64>()
            .unwrap_or(clamped);

        let serialized = {
            let Ok(mut guard) = self.state.write() else {
                return;
            };
            if guard.gains_db.len() != EQ_BAND_FREQS_HZ.len() {
                guard.gains_db = vec![0.0; EQ_BAND_FREQS_HZ.len()];
            }
            guard.gains_db[band_index] = rounded;
            guard.enabled = true;
            guard.preset_name = EqualizerPresets::CUSTOM_NAME.to_string();
            Self::serialize_gains(&guard.gains_db)
        };

        self.prefs.set_equalizer_enabled(true);
        self.prefs.set_equalizer_preset(EqualizerPresets::CUSTOM_NAME);
        self.prefs.set_equalizer_gains(&serialized);
        self.apply_to_player();
    }

    pub fn set_preset(&self, preset_name: &str) {
        let found = Self::find_preset(&self.state().user_presets, preset_name);
        if let Some(preset) = found {
            self.apply_preset(&preset);
        }
    }

    /// Built-in presets first, then the user's.
    fn find_preset(user_presets: &[EqPreset], name: &str) -> Option<EqPreset> {
        EqualizerPresets::by_name(name).or_else(|| {
            user_presets
                .iter()
                .find(|p| p.name.eq_ignore_ascii_case(name))
                .cloned()
        })
    }

    /// Saved presets from prefs; malformed entries are dropped.
    fn load_user_presets(json: &str) -> Vec<EqPreset> {
        let mut presets: Vec<EqPreset> = serde_json::from_str(json).unwrap_or_default();
        presets.retain(|p| {
            !p.name.trim().is_empty()
                && p.gains_db.len() == EQ_BAND_FREQS_HZ.len()
                && p.gains_db.iter().all(|g| g.is_finite())
        });
        for p in &mut presets {
            p.gains_db = Cow::Owned(
                p.gains_db
                    .iter()
                    .map(|g| g.clamp(-EQ_MAX_GAIN_DB, EQ_MAX_GAIN_DB))
                    .collect(),
            );
        }
        presets.truncate(MAX_USER_PRESETS);
        presets
    }

    /// Saves the current bands as a user preset, replacing one with the
    /// same name. At most [`MAX_USER_PRESETS`].
    pub fn save_user_preset(&self, name: &str) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("Give the preset a name".to_string());
        }
        if name.chars().count() > MAX_PRESET_NAME_CHARS {
            return Err(format!("Keep the name under {MAX_PRESET_NAME_CHARS} characters"));
        }
        if EqualizerPresets::by_name(name).is_some()
            || name.eq_ignore_ascii_case(EqualizerPresets::CUSTOM_NAME)
        {
            return Err("A built-in preset already uses that name".to_string());
        }
        let json = {
            let mut guard = self
                .state
                .write()
                .map_err(|_| "Equalizer is unavailable".to_string())?;
            let preset = EqPreset {
                name: Cow::Owned(name.to_string()),
                gains_db: Cow::Owned(guard.gains_db.clone()),
            };
            let existing = guard
                .user_presets
                .iter()
                .position(|p| p.name.eq_ignore_ascii_case(name));
            match existing {
                Some(i) => guard.user_presets[i] = preset,
                None if guard.user_presets.len() >= MAX_USER_PRESETS => {
                    return Err(format!(
                        "You can save up to {MAX_USER_PRESETS} presets. Delete one to save another."
                    ));
                }
                None => guard.user_presets.push(preset),
            }
            guard.preset_name = name.to_string();
            serde_json::to_string(&guard.user_presets).unwrap_or_default()
        };
        self.prefs.set_equalizer_user_presets(&json);
        self.prefs.set_equalizer_preset(name);
        Ok(())
    }

    pub fn delete_user_preset(&self, name: &str) {
        let json = {
            let Ok(mut guard) = self.state.write() else {
                return;
            };
            guard.user_presets.retain(|p| !p.name.eq_ignore_ascii_case(name));
            serde_json::to_string(&guard.user_presets).unwrap_or_default()
        };
        self.prefs.set_equalizer_user_presets(&json);
    }

    /// Sets or clears the AutoEq headphone correction. Setting one turns the
    /// equalizer on so the correction is heard.
    pub fn set_autoeq(&self, autoeq: Option<ParametricEq>) {
        let json = autoeq
            .as_ref()
            .and_then(|p| serde_json::to_string(p).ok())
            .unwrap_or_default();
        let enable = autoeq.is_some();
        if let Ok(mut guard) = self.state.write() {
            guard.autoeq = autoeq;
            if enable {
                guard.enabled = true;
            }
        }
        self.prefs.set_equalizer_autoeq(&json);
        if enable {
            self.prefs.set_equalizer_enabled(true);
        }
        self.apply_to_player();
    }

    /// Studio Master Clarity on/off. The per-track curve is applied by
    /// playback (it needs the track's analysis); this re-emits the EQ
    /// filter so playback rebuilds the chain.
    pub fn set_clarity(&self, on: bool) {
        if let Ok(mut guard) = self.state.write() {
            guard.clarity = on;
        }
        self.prefs.set_studio_clarity_enabled(on);
        self.apply_to_player();
    }

    /// Vocal control, -100..=100. Like clarity, playback builds the chain itself.
    pub fn set_vocals(&self, level: i64) {
        let level = level.clamp(-100, 100);
        if let Ok(mut guard) = self.state.write() {
            guard.vocals = level;
        }
        self.prefs.set_int("lw_vocals", level);
        self.apply_to_player();
    }

    /// Reverb mix, 0..=100. Like vocals, playback builds the chain itself.
    pub fn set_reverb(&self, level: i64) {
        let level = level.clamp(0, 100);
        if let Ok(mut guard) = self.state.write() {
            guard.reverb = level;
        }
        self.prefs.set_int("lw_reverb", level);
        self.apply_to_player();
    }

    pub fn reset(&self) {
        self.apply_preset(&EqualizerPresets::FLAT);
    }

    pub fn current_mpv_filter(&self) -> String {
        Self::format_mpv_filter(&self.state())
    }

    fn apply_to_player(&self) {
        let af = self.current_mpv_filter();
        if let Ok(guard) = self.filter_sink.read() {
            if let Some(sink) = guard.as_ref() {
                sink(&af);
            }
        }
    }

    fn serialize_gains(gains: &[f64]) -> String {
        gains
            .iter()
            .map(|g| g.to_string())
            .collect::<Vec<_>>()
            .join(",")
    }

    /// The libmpv `af` value; empty when the EQ is off or flat (playback
    /// then uses Studio Master Clarity when that's on).
    pub fn format_mpv_filter(s: &EqualizerState) -> String {
        if !s.enabled {
            return String::new();
        }
        let stages = equalizer_stages(&s.gains_db, s.autoeq.as_ref());
        if stages.is_empty() {
            return String::new();
        }
        format!("format=floatp,lavfi=[{}]", stages.join(","))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::EqualizerController;
    use crate::models::equalizer_models::{EqualizerPresets, EqualizerState, ParametricEq};
    use crate::storage::prefs::Prefs;

    #[test]
    fn loads_and_persists_preset_and_band_changes() {
        let prefs = Arc::new(Prefs::in_memory());
        let emitted: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let sink_log = Arc::clone(&emitted);

        let ctrl = EqualizerController::with_filter_sink(
            Arc::clone(&prefs),
            Some(Arc::new(move |af| {
                sink_log.lock().unwrap().push(af.to_string());
            })),
        );

        assert!(!ctrl.state().enabled);
        assert_eq!(ctrl.current_mpv_filter(), "");

        ctrl.set_preset("Rock");
        let rock = ctrl.state();
        assert!(rock.enabled);
        assert_eq!(rock.preset_name, "Rock");
        assert!(prefs.equalizer_enabled());
        assert_eq!(prefs.equalizer_preset(), "Rock");
        assert!(ctrl.current_mpv_filter().starts_with("format=floatp,lavfi=["));

        ctrl.set_band_gain(0, 12.34); // clamped to 8.0
        let custom = ctrl.state();
        assert_eq!(custom.preset_name, EqualizerPresets::CUSTOM_NAME);
        assert!((custom.gains_db[0] - 8.0).abs() < 1e-9);

        // Reloading from same prefs restores custom gains and state.
        let reloaded = EqualizerController::new(Arc::clone(&prefs));
        assert!(reloaded.state().enabled);
        assert_eq!(reloaded.state().preset_name, EqualizerPresets::CUSTOM_NAME);
        assert!((reloaded.state().gains_db[0] - 8.0).abs() < 1e-9);

        ctrl.reset();
        assert_eq!(ctrl.state().preset_name, "Default");
        assert_eq!(ctrl.current_mpv_filter(), "");
        assert!(!emitted.lock().unwrap().is_empty());
    }

    #[test]
    fn autoeq_profile_persists_and_enables_the_eq() {
        let prefs = Arc::new(Prefs::in_memory());
        let ctrl = EqualizerController::new(Arc::clone(&prefs));
        let peq = ParametricEq::parse(
            "HD 600",
            "oratory1990",
            "Preamp: -3 dB\nFilter 1: ON PK Fc 1000 Hz Gain -3.0 dB Q 1.00\n",
        )
        .unwrap();
        ctrl.set_autoeq(Some(peq.clone()));
        assert!(ctrl.state().enabled);
        assert!(ctrl.current_mpv_filter().contains("equalizer=f=1000.0:t=q:w=1.000:g=-3.00"));

        let reloaded = EqualizerController::new(Arc::clone(&prefs));
        assert_eq!(reloaded.state().autoeq, Some(peq));

        ctrl.set_autoeq(None);
        assert_eq!(EqualizerController::new(prefs).state().autoeq, None);
    }

    #[test]
    fn clarity_switch_persists_and_reemits_the_eq_filter() {
        let prefs = Arc::new(Prefs::in_memory());
        let emitted: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let sink_log = Arc::clone(&emitted);
        let ctrl = EqualizerController::with_filter_sink(
            Arc::clone(&prefs),
            Some(Arc::new(move |af| sink_log.lock().unwrap().push(af.to_string()))),
        );
        let before = emitted.lock().unwrap().len();
        ctrl.set_clarity(true);
        assert!(prefs.studio_clarity_enabled());
        assert!(EqualizerController::new(Arc::clone(&prefs)).state().clarity);
        assert_eq!(emitted.lock().unwrap().len(), before + 1);
        // The controller's own filter stays the EQ's: empty while it's off.
        assert_eq!(ctrl.current_mpv_filter(), "");
        ctrl.set_clarity(false);
        assert!(!prefs.studio_clarity_enabled());
    }

    #[test]
    fn user_presets_save_overwrite_cap_and_delete() {
        let prefs = Arc::new(Prefs::in_memory());
        let ctrl = EqualizerController::new(Arc::clone(&prefs));
        ctrl.set_band_gain(3, 4.0);
        ctrl.save_user_preset("  My Cans ").unwrap();
        assert_eq!(ctrl.state().preset_name, "My Cans");
        assert!(ctrl.save_user_preset("rock").is_err());
        assert!(ctrl.save_user_preset("   ").is_err());

        for i in 1..20 {
            ctrl.save_user_preset(&format!("P{i}")).unwrap();
        }
        assert_eq!(ctrl.state().user_presets.len(), 20);
        assert!(ctrl.save_user_preset("One too many").is_err());
        // Overwriting an existing name is fine at the cap.
        ctrl.set_band_gain(3, -2.0);
        ctrl.save_user_preset("my cans").unwrap();
        assert_eq!(ctrl.state().user_presets.len(), 20);

        let reloaded = EqualizerController::new(Arc::clone(&prefs));
        assert_eq!(reloaded.state().user_presets.len(), 20);
        reloaded.reset();
        reloaded.set_preset("MY CANS");
        assert!((reloaded.state().gains_db[3] + 2.0).abs() < 1e-9);

        reloaded.delete_user_preset("my cans");
        assert_eq!(EqualizerController::new(prefs).state().user_presets.len(), 19);
    }

    #[test]
    fn old_ten_band_gains_fall_back_to_named_preset() {
        let prefs = Arc::new(Prefs::in_memory());
        prefs.set_equalizer_enabled(true);
        prefs.set_equalizer_preset("Rock");
        prefs.set_equalizer_gains("3.8,3,1.5,-1,-0.8,0.5,2,3,3.8,4");
        let ctrl = EqualizerController::new(Arc::clone(&prefs));
        assert_eq!(
            ctrl.state().gains_db,
            EqualizerPresets::by_name("Rock").unwrap().gains_db.to_vec()
        );
        assert_eq!(ctrl.state().gains_db.len(), 15);
    }

    #[test]
    fn format_mpv_filter_applies_headroom_shift() {
        let state = EqualizerState {
            enabled: true,
            preset_name: "Custom".to_string(),
            gains_db: {
                let mut g = vec![0.0; 15];
                g[0] = 4.0;
                g
            },
            ..Default::default()
        };
        let eq_only = EqualizerController::format_mpv_filter(&state);
        assert!(eq_only.starts_with("format=floatp,lavfi=[equalizer=f=25.0:t=o:w=0.667:g="));
        // A boost gets a flat headroom stage pulling the chain back down.
        assert!(eq_only.contains("equalizer=f=2000.0:t=o:w=30.000:g=-"));

        let mut off = state.clone();
        off.enabled = false;
        assert_eq!(EqualizerController::format_mpv_filter(&off), "");
    }
}
