//! Pure-Rust Ear Calibration engine.
//!
//! Synthesizes -18 dBFS stereo 48 kHz PCM16 warble tones in Rust, plays cue
//! audio through an isolated `libmpv` deck (`LibmpvDeckFactory`, bypassing any
//! active user EQ filter), runs an adaptive 2-down / 1-up staircase session,
//! computes a 15-band ISO-226-inspired compensation curve, and persists saved
//! calibration profiles under `app_support_dir/ear_profiles.json`.

use std::collections::{BTreeMap, HashMap};
use std::f64::consts::PI;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::audio::equalizer_controller::EqualizerController;
use crate::audio::playback_service::{DeckConfig, LibmpvDeckFactory, MpvDeck, MpvDeckFactory};
use crate::models::equalizer_models::{EQ_BAND_FREQS_HZ, EQ_MAX_GAIN_DB};

const SAMPLE_RATE: u32 = 48_000;
const CHANNELS: u16 = 2;
const REFERENCE_DBFS: f64 = -18.0;
const MIN_LEVEL_DB: f64 = -60.0;
const MAX_LEVEL_DB: f64 = 0.0;
const MAX_SAVED_PROFILES: usize = 20;

const QUICK_FREQS_HZ: &[i32] = &[1000, 500, 125, 3000, 6000, 10000];
const DETAILED_FREQS_HZ: &[i32] = &[
    1000, 500, 250, 125, 63, 2000, 3000, 4000, 6000, 8000, 10000, 12500,
];

static WAV_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EarTestMode {
    Quick,
    Detailed,
}

impl EarTestMode {
    pub fn freqs_hz(self) -> &'static [i32] {
        match self {
            Self::Quick => QUICK_FREQS_HZ,
            Self::Detailed => DETAILED_FREQS_HZ,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EarChannel {
    Both,
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CalibrationStrength {
    Gentle,
    Balanced,
    Full,
}

impl CalibrationStrength {
    pub fn factor(self) -> f64 {
        match self {
            Self::Gentle => 0.55,
            Self::Balanced => 0.78,
            Self::Full => 1.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ListenerResponse {
    HearIt,
    Barely,
    CantHear,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EarProbeStep {
    pub index: usize,
    pub total: usize,
    pub freq_hz: i32,
    pub level_db: f64,
    pub min_db: f64,
    pub max_db: f64,
    pub trial: usize,
    pub reversals: usize,
    pub channel: EarChannel,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EarCalibrationResult {
    pub id: String,
    pub name: String,
    pub mode: EarTestMode,
    pub tested_at_ms: u64,
    pub thresholds_db: BTreeMap<i32, f64>,
    pub eq_gains_15: Vec<f64>,
    pub strength: CalibrationStrength,
    pub per_ear: bool,
    pub left_thresholds_db: Option<BTreeMap<i32, f64>>,
    pub right_thresholds_db: Option<BTreeMap<i32, f64>>,
    pub left_gains_15: Option<Vec<f64>>,
    pub right_gains_15: Option<Vec<f64>>,
    pub overall_confidence: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EarCalibrationState {
    pub active: bool,
    pub finished: bool,
    pub cue_playing: bool,
    pub mode: EarTestMode,
    pub per_ear: bool,
    pub strength: CalibrationStrength,
    pub current_step: Option<EarProbeStep>,
    pub result: Option<EarCalibrationResult>,
    pub last_error: Option<String>,
}

impl Default for EarCalibrationState {
    fn default() -> Self {
        Self {
            active: false,
            finished: false,
            cue_playing: false,
            mode: EarTestMode::Quick,
            per_ear: false,
            strength: CalibrationStrength::Balanced,
            current_step: None,
            result: None,
            last_error: None,
        }
    }
}

/// Synthesizes a 48 kHz stereo PCM16 WAV buffer with dual raised-cosine
/// bursts and subtle +/-2% FM warble at 4.5 Hz to avoid standing waves.
pub fn synthesize_warble_wav(
    freq_hz: f64,
    gain_db: f64,
    channel: EarChannel,
    duration_ms: u32,
) -> Vec<u8> {
    let clamped_db = gain_db.clamp(MIN_LEVEL_DB, MAX_LEVEL_DB);
    // Relative to -18 dBFS comfort reference, capped at -6 dBFS digital peak.
    let target_dbfs = (REFERENCE_DBFS + clamped_db).min(-6.0);
    let amplitude = 10f64.powf(target_dbfs / 20.0);

    let total_frames = ((SAMPLE_RATE as u64 * duration_ms.max(400) as u64) / 1000) as usize;
    let fade_frames = ((SAMPLE_RATE as f64 * 0.025).round() as usize).max(1);

    let b1_start = (total_frames as f64 * 0.02) as usize;
    let b1_end = (total_frames as f64 * 0.44) as usize;
    let b2_start = (total_frames as f64 * 0.54) as usize;
    let b2_end = (total_frames as f64 * 0.96) as usize;

    let data_bytes = total_frames * CHANNELS as usize * 2;
    let riff_size = 36 + data_bytes;
    let byte_rate = SAMPLE_RATE * CHANNELS as u32 * 2;
    let block_align = CHANNELS * 2;

    let mut out = Vec::with_capacity(44 + data_bytes);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(riff_size as u32).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&CHANNELS.to_le_bytes());
    out.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(data_bytes as u32).to_le_bytes());

    let safe_freq = freq_hz.clamp(20.0, 20_000.0);
    let mut phase = 0.0f64;

    for i in 0..total_frames {
        let t = i as f64 / SAMPLE_RATE as f64;
        let inst_freq = safe_freq * (1.0 + 0.02 * (2.0 * PI * 4.5 * t).sin());
        phase += 2.0 * PI * inst_freq / SAMPLE_RATE as f64;
        if phase > 2.0 * PI {
            phase -= 2.0 * PI;
        }

        let env = burst_envelope(i, b1_start, b1_end, fade_frames)
            .max(burst_envelope(i, b2_start, b2_end, fade_frames));
        let sample_f = (phase.sin() * amplitude * env).clamp(-0.98, 0.98);
        let sample_i16 = (sample_f * 32_767.0).round() as i16;

        let (left, right) = match channel {
            EarChannel::Both => (sample_i16, sample_i16),
            EarChannel::Left => (sample_i16, 0),
            EarChannel::Right => (0, sample_i16),
        };
        out.extend_from_slice(&left.to_le_bytes());
        out.extend_from_slice(&right.to_le_bytes());
    }

    out
}

fn burst_envelope(idx: usize, start: usize, end: usize, fade: usize) -> f64 {
    if idx < start || idx >= end {
        return 0.0;
    }
    let rel = idx - start;
    let rem = end - idx;
    if rel < fade {
        0.5 * (1.0 - (PI * rel as f64 / fade as f64).cos())
    } else if rem < fade {
        0.5 * (1.0 - (PI * rem as f64 / fade as f64).cos())
    } else {
        1.0
    }
}

#[derive(Debug, Clone)]
struct ProbeSpec {
    freq_hz: i32,
    channel: EarChannel,
}

#[derive(Debug, Clone)]
struct StaircaseTracker {
    spec: ProbeSpec,
    level_db: f64,
    trial: usize,
    reversals: usize,
    consecutive_hear: usize,
    last_dir: i8, // -1 down, +1 up, 0 none
    reversal_levels: Vec<f64>,
}

impl StaircaseTracker {
    fn new(spec: ProbeSpec, start_level_db: f64) -> Self {
        Self {
            spec,
            level_db: start_level_db.clamp(MIN_LEVEL_DB, MAX_LEVEL_DB),
            trial: 0,
            reversals: 0,
            consecutive_hear: 0,
            last_dir: 0,
            reversal_levels: Vec::new(),
        }
    }

    fn step_size(&self) -> f64 {
        match self.reversals {
            0 => 8.0,
            1 => 4.0,
            _ => 2.0,
        }
    }

    /// Applies one listener response and returns `true` when this probe is complete.
    fn record(&mut self, response: ListenerResponse) -> bool {
        self.trial += 1;
        let step = self.step_size();
        let mut dir: i8 = 0;

        match response {
            ListenerResponse::HearIt => {
                self.consecutive_hear += 1;
                if self.consecutive_hear >= 2 {
                    self.consecutive_hear = 0;
                    self.level_db = (self.level_db - step).clamp(MIN_LEVEL_DB, MAX_LEVEL_DB);
                    dir = -1;
                }
            }
            ListenerResponse::Barely => {
                self.consecutive_hear = 0;
                self.level_db = (self.level_db - step * 0.5).clamp(MIN_LEVEL_DB, MAX_LEVEL_DB);
                dir = -1;
            }
            ListenerResponse::CantHear => {
                self.consecutive_hear = 0;
                self.level_db = (self.level_db + step).clamp(MIN_LEVEL_DB, MAX_LEVEL_DB);
                dir = 1;
            }
        }

        if dir != 0 && self.last_dir != 0 && dir != self.last_dir {
            self.reversals += 1;
            self.reversal_levels.push(self.level_db);
        }
        if dir != 0 {
            self.last_dir = dir;
        }

        self.reversals >= 4 || self.trial >= 8
    }

    fn estimated_threshold_db(&self) -> f64 {
        if self.reversal_levels.len() >= 2 {
            let take = self.reversal_levels.len().min(4);
            let slice = &self.reversal_levels[self.reversal_levels.len() - take..];
            let sum: f64 = slice.iter().sum();
            (sum / slice.len() as f64 * 10.0).round() / 10.0
        } else {
            (self.level_db * 10.0).round() / 10.0
        }
    }

    fn confidence(&self) -> f64 {
        if self.reversal_levels.len() >= 3 {
            0.95
        } else if !self.reversal_levels.is_empty() {
            0.78
        } else {
            0.60
        }
    }
}

pub fn synthesize_eq_gains_15(
    thresholds_db: &BTreeMap<i32, f64>,
    strength: CalibrationStrength,
) -> Vec<f64> {
    if thresholds_db.is_empty() {
        return vec![0.0; EQ_BAND_FREQS_HZ.len()];
    }

    let anchor_db = thresholds_db
        .get(&1000)
        .copied()
        .unwrap_or_else(|| {
            let sum: f64 = thresholds_db.values().sum();
            sum / thresholds_db.len() as f64
        });

    let mut points: Vec<(f64, f64)> = thresholds_db
        .iter()
        .map(|(&hz, &db)| ((hz as f64).log10(), db - anchor_db))
        .collect();
    points.sort_by(|a, b| a.0.total_cmp(&b.0));

    let factor = strength.factor();
    EQ_BAND_FREQS_HZ
        .iter()
        .map(|&band_hz| {
            let lx = (band_hz as f64).log10();
            let raw = interpolate_log(&points, lx);
            let scaled = (raw * factor).clamp(-EQ_MAX_GAIN_DB, EQ_MAX_GAIN_DB);
            (scaled * 10.0).round() / 10.0
        })
        .collect()
}

fn interpolate_log(points: &[(f64, f64)], lx: f64) -> f64 {
    if points.is_empty() {
        return 0.0;
    }
    if lx <= points[0].0 {
        return points[0].1;
    }
    if lx >= points[points.len() - 1].0 {
        return points[points.len() - 1].1;
    }
    for win in points.windows(2) {
        let (x0, y0) = win[0];
        let (x1, y1) = win[1];
        if lx >= x0 && lx <= x1 {
            let span = (x1 - x0).max(1e-6);
            let t = (lx - x0) / span;
            return y0 + (y1 - y0) * t;
        }
    }
    0.0
}

struct EarCalibrationSession {
    mode: EarTestMode,
    per_ear: bool,
    strength: CalibrationStrength,
    probes: Vec<ProbeSpec>,
    cursor: usize,
    tracker: StaircaseTracker,
    left_thresholds: BTreeMap<i32, f64>,
    right_thresholds: BTreeMap<i32, f64>,
    both_thresholds: BTreeMap<i32, f64>,
    confidences: Vec<f64>,
    result: Option<EarCalibrationResult>,
}

impl EarCalibrationSession {
    fn new(mode: EarTestMode, per_ear: bool, strength: CalibrationStrength) -> Self {
        let freqs = mode.freqs_hz();
        let mut probes = Vec::new();
        if per_ear {
            for &f in freqs {
                probes.push(ProbeSpec {
                    freq_hz: f,
                    channel: EarChannel::Left,
                });
                probes.push(ProbeSpec {
                    freq_hz: f,
                    channel: EarChannel::Right,
                });
            }
        } else {
            for &f in freqs {
                probes.push(ProbeSpec {
                    freq_hz: f,
                    channel: EarChannel::Both,
                });
            }
        }

        let first = probes[0].clone();
        Self {
            mode,
            per_ear,
            strength,
            probes,
            cursor: 0,
            tracker: StaircaseTracker::new(first, -12.0),
            left_thresholds: BTreeMap::new(),
            right_thresholds: BTreeMap::new(),
            both_thresholds: BTreeMap::new(),
            confidences: Vec::new(),
            result: None,
        }
    }

    fn current_step(&self) -> Option<EarProbeStep> {
        if self.result.is_some() || self.cursor >= self.probes.len() {
            return None;
        }
        Some(EarProbeStep {
            index: self.cursor,
            total: self.probes.len(),
            freq_hz: self.tracker.spec.freq_hz,
            level_db: (self.tracker.level_db * 10.0).round() / 10.0,
            min_db: MIN_LEVEL_DB,
            max_db: MAX_LEVEL_DB,
            trial: self.tracker.trial,
            reversals: self.tracker.reversals,
            channel: self.tracker.spec.channel,
        })
    }

    fn respond(&mut self, response: ListenerResponse) -> bool {
        if self.result.is_some() {
            return true;
        }
        let step_done = self.tracker.record(response);
        if !step_done {
            return false;
        }

        let thresh = self.tracker.estimated_threshold_db();
        self.confidences.push(self.tracker.confidence());
        match self.tracker.spec.channel {
            EarChannel::Left => {
                self.left_thresholds.insert(self.tracker.spec.freq_hz, thresh);
            }
            EarChannel::Right => {
                self.right_thresholds.insert(self.tracker.spec.freq_hz, thresh);
            }
            EarChannel::Both => {
                self.both_thresholds.insert(self.tracker.spec.freq_hz, thresh);
            }
        }

        self.cursor += 1;
        if self.cursor >= self.probes.len() {
            self.finish();
            return true;
        }

        let next_spec = self.probes[self.cursor].clone();
        let start_level = thresh.clamp(-42.0, -6.0);
        self.tracker = StaircaseTracker::new(next_spec, start_level);
        false
    }

    fn set_strength(&mut self, strength: CalibrationStrength) {
        self.strength = strength;
        if let Some(ref mut res) = self.result {
            res.strength = strength;
            res.eq_gains_15 = synthesize_eq_gains_15(&res.thresholds_db, strength);
            res.left_gains_15 = res
                .left_thresholds_db
                .as_ref()
                .map(|m| synthesize_eq_gains_15(m, strength));
            res.right_gains_15 = res
                .right_thresholds_db
                .as_ref()
                .map(|m| synthesize_eq_gains_15(m, strength));
        }
    }

    fn finish(&mut self) {
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);

        let (thresholds_db, left_thresholds_db, right_thresholds_db) = if self.per_ear {
            let mut merged = BTreeMap::new();
            for (&f, &l) in &self.left_thresholds {
                let r = self.right_thresholds.get(&f).copied().unwrap_or(l);
                merged.insert(f, ((l + r) * 0.5 * 10.0).round() / 10.0);
            }
            (
                merged,
                Some(self.left_thresholds.clone()),
                Some(self.right_thresholds.clone()),
            )
        } else {
            (self.both_thresholds.clone(), None, None)
        };

        let eq_gains_15 = synthesize_eq_gains_15(&thresholds_db, self.strength);
        let left_gains_15 = left_thresholds_db
            .as_ref()
            .map(|m| synthesize_eq_gains_15(m, self.strength));
        let right_gains_15 = right_thresholds_db
            .as_ref()
            .map(|m| synthesize_eq_gains_15(m, self.strength));

        let overall_confidence = if self.confidences.is_empty() {
            0.0
        } else {
            let mean = self.confidences.iter().sum::<f64>() / self.confidences.len() as f64;
            (mean * 100.0).round() / 100.0
        };

        self.result = Some(EarCalibrationResult {
            id: format!("ear-{}", now_ms),
            name: format!("Ear Profile ({})", match self.mode {
                EarTestMode::Quick => "Quick",
                EarTestMode::Detailed => "Detailed",
            }),
            mode: self.mode,
            tested_at_ms: now_ms,
            thresholds_db,
            eq_gains_15,
            strength: self.strength,
            per_ear: self.per_ear,
            left_thresholds_db,
            right_thresholds_db,
            left_gains_15,
            right_gains_15,
            overall_confidence,
        });
    }
}

struct Inner {
    session: Option<EarCalibrationSession>,
    deck: Option<Arc<dyn MpvDeck>>,
    cue_playing: bool,
    temp_wav_path: Option<PathBuf>,
    profiles: Vec<EarCalibrationResult>,
    last_error: Option<String>,
}

pub struct EarCalibrationService {
    tmp_dir: PathBuf,
    profiles_path: PathBuf,
    equalizer: Arc<EqualizerController>,
    deck_factory: Arc<dyn MpvDeckFactory>,
    inner: Mutex<Inner>,
}

impl EarCalibrationService {
    pub fn new(app_support_dir: &Path, equalizer: Arc<EqualizerController>) -> Self {
        Self::with_factory(
            app_support_dir,
            equalizer,
            Arc::new(LibmpvDeckFactory::default()),
        )
    }

    pub fn with_factory(
        app_support_dir: &Path,
        equalizer: Arc<EqualizerController>,
        deck_factory: Arc<dyn MpvDeckFactory>,
    ) -> Self {
        let tmp_dir = app_support_dir.join("ear_calibration_tmp");
        let profiles_path = app_support_dir.join("ear_profiles.json");
        let profiles = load_profiles(&profiles_path);
        Self {
            tmp_dir,
            profiles_path,
            equalizer,
            deck_factory,
            inner: Mutex::new(Inner {
                session: None,
                deck: None,
                cue_playing: false,
                temp_wav_path: None,
                profiles,
                last_error: None,
            }),
        }
    }

    pub fn state(&self) -> EarCalibrationState {
        let g = self.inner.lock().expect("ear calibration lock poisoned");
        snapshot_from_inner(&g)
    }

    pub fn play_comfort_tone(&self) -> EarCalibrationState {
        self.play_wav_cue(1000.0, -10.0, EarChannel::Both)
    }

    pub fn start(
        &self,
        mode: EarTestMode,
        per_ear: bool,
        strength: CalibrationStrength,
    ) -> EarCalibrationState {
        let step = {
            let mut g = self.inner.lock().expect("ear calibration lock poisoned");
            g.last_error = None;
            let session = EarCalibrationSession::new(mode, per_ear, strength);
            let step = session.current_step();
            g.session = Some(session);
            step
        };
        if let Some(s) = step {
            return self.play_wav_cue(s.freq_hz as f64, s.level_db, s.channel);
        }
        self.state()
    }

    pub fn respond(&self, response: ListenerResponse) -> EarCalibrationState {
        let (finished, next_step, finished_result) = {
            let mut g = self.inner.lock().expect("ear calibration lock poisoned");
            g.last_error = None;
            let Some(ref mut session) = g.session else {
                return snapshot_from_inner(&g);
            };
            let finished = session.respond(response);
            let next_step = session.current_step();
            let res = if finished { session.result.clone() } else { None };
            (finished, next_step, res)
        };

        if finished {
            self.stop_cue_only();
            if let Some(res) = finished_result {
                let mut g = self.inner.lock().expect("ear calibration lock poisoned");
                upsert_profile(&mut g.profiles, res);
                let _ = save_profiles(&self.profiles_path, &g.profiles);
            }
            return self.state();
        }

        if let Some(s) = next_step {
            return self.play_wav_cue(s.freq_hz as f64, s.level_db, s.channel);
        }
        self.state()
    }

    pub fn toggle_cue(&self) -> EarCalibrationState {
        let (was_playing, step) = {
            let g = self.inner.lock().expect("ear calibration lock poisoned");
            (
                g.cue_playing,
                g.session.as_ref().and_then(|s| s.current_step()),
            )
        };
        if was_playing {
            self.stop_cue_only();
            return self.state();
        }
        if let Some(s) = step {
            return self.play_wav_cue(s.freq_hz as f64, s.level_db, s.channel);
        }
        self.play_comfort_tone()
    }

    pub fn set_strength(&self, strength: CalibrationStrength) -> EarCalibrationState {
        let mut g = self.inner.lock().expect("ear calibration lock poisoned");
        if let Some(ref mut session) = g.session {
            session.set_strength(strength);
            if let Some(res) = session.result.clone() {
                upsert_profile(&mut g.profiles, res);
                let _ = save_profiles(&self.profiles_path, &g.profiles);
            }
        }
        snapshot_from_inner(&g)
    }

    pub fn stop(&self) -> EarCalibrationState {
        self.stop_cue_only();
        let mut g = self.inner.lock().expect("ear calibration lock poisoned");
        g.session = None;
        g.last_error = None;
        snapshot_from_inner(&g)
    }

    pub fn apply_current(&self, name: Option<String>) -> Result<EarCalibrationState, String> {
        let result = {
            let mut g = self.inner.lock().expect("ear calibration lock poisoned");
            let mut res = g
                .session
                .as_ref()
                .and_then(|s| s.result.clone())
                .ok_or_else(|| "No finished calibration result to apply".to_string())?;
            if let Some(custom_name) = name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                res.name = custom_name.to_string();
            }
            if let Some(ref mut session) = g.session {
                session.result = Some(res.clone());
            }
            upsert_profile(&mut g.profiles, res.clone());
            save_profiles(&self.profiles_path, &g.profiles)?;
            res
        };
        self.apply_gains_to_eq(&result.name, &result.eq_gains_15)?;
        Ok(self.state())
    }

    pub fn saved_profiles(&self) -> Vec<EarCalibrationResult> {
        self.inner
            .lock()
            .expect("ear calibration lock poisoned")
            .profiles
            .clone()
    }

    pub fn apply_saved(&self, id: &str) -> Result<Vec<EarCalibrationResult>, String> {
        let profile = {
            let g = self.inner.lock().expect("ear calibration lock poisoned");
            g.profiles
                .iter()
                .find(|p| p.id == id)
                .cloned()
                .ok_or_else(|| format!("Saved ear profile `{id}` not found"))?
        };
        self.apply_gains_to_eq(&profile.name, &profile.eq_gains_15)?;
        Ok(self.saved_profiles())
    }

    pub fn delete_saved(&self, id: &str) -> Vec<EarCalibrationResult> {
        let mut g = self.inner.lock().expect("ear calibration lock poisoned");
        g.profiles.retain(|p| p.id != id);
        let _ = save_profiles(&self.profiles_path, &g.profiles);
        g.profiles.clone()
    }

    fn apply_gains_to_eq(&self, name: &str, gains_15: &[f64]) -> Result<(), String> {
        self.equalizer.set_enabled(true);
        for (idx, gain) in gains_15.iter().take(EQ_BAND_FREQS_HZ.len()).enumerate() {
            self.equalizer.set_band_gain(idx, *gain);
        }
        let preset_name = if name.trim().is_empty() {
            "Ear Profile"
        } else {
            name.trim()
        };
        self.equalizer.save_user_preset(preset_name)
    }

    fn play_wav_cue(&self, freq_hz: f64, gain_db: f64, channel: EarChannel) -> EarCalibrationState {
        if let Err(err) = fs::create_dir_all(&self.tmp_dir) {
            let mut g = self.inner.lock().expect("ear calibration lock poisoned");
            g.last_error = Some(format!("Failed to prepare cue dir: {err}"));
            return snapshot_from_inner(&g);
        }

        let seq = WAV_SEQ.fetch_add(1, Ordering::Relaxed);
        let wav_path = self.tmp_dir.join(format!("ear_cue_{seq}.wav"));
        let wav_bytes = synthesize_warble_wav(freq_hz, gain_db, channel, 1400);
        if let Err(err) = fs::write(&wav_path, &wav_bytes) {
            let mut g = self.inner.lock().expect("ear calibration lock poisoned");
            g.last_error = Some(format!("Failed to write cue WAV: {err}"));
            return snapshot_from_inner(&g);
        }

        let deck = match self.ensure_deck() {
            Ok(d) => d,
            Err(err) => {
                let _ = fs::remove_file(&wav_path);
                let mut g = self.inner.lock().expect("ear calibration lock poisoned");
                g.cue_playing = false;
                g.last_error = Some(err);
                return snapshot_from_inner(&g);
            }
        };

        let _ = deck.set_property("loop-file", "inf");
        let _ = deck.set_volume(100.0);
        let path_str = wav_path.to_string_lossy().into_owned();
        if let Err(err) = deck.open(&path_str, &HashMap::new(), None, true) {
            let _ = fs::remove_file(&wav_path);
            let mut g = self.inner.lock().expect("ear calibration lock poisoned");
            g.cue_playing = false;
            g.last_error = Some(format!("Cue playback failed: {err}"));
            return snapshot_from_inner(&g);
        }

        let prev_wav = {
            let mut g = self.inner.lock().expect("ear calibration lock poisoned");
            g.cue_playing = true;
            g.last_error = None;
            g.temp_wav_path.replace(wav_path)
        };
        if let Some(old) = prev_wav {
            let _ = fs::remove_file(old);
        }
        self.state()
    }

    fn ensure_deck(&self) -> Result<Arc<dyn MpvDeck>, String> {
        {
            let g = self.inner.lock().expect("ear calibration lock poisoned");
            if let Some(ref d) = g.deck {
                return Ok(Arc::clone(d));
            }
        }
        let deck = self.deck_factory.create(DeckConfig {
            role: "ear_calibration",
            title: "LastWave Ear Calibration",
            buffer_bytes: 512 * 1024,
            demuxer_max_bytes: "2MiB",
            demuxer_max_back_bytes: "0",
            timed_mix_enabled: false,
            initial_af: String::new(),
            initial_audio_device: String::new(),
            debug_ao: None,
            log_file: None,
            cache_dir: String::new(),
            video_window: None,
        })?;
        let mut g = self.inner.lock().expect("ear calibration lock poisoned");
        if let Some(ref existing) = g.deck {
            deck.dispose();
            return Ok(Arc::clone(existing));
        }
        g.deck = Some(Arc::clone(&deck));
        Ok(deck)
    }

    fn stop_cue_only(&self) {
        let (deck, prev_wav) = {
            let mut g = self.inner.lock().expect("ear calibration lock poisoned");
            g.cue_playing = false;
            (g.deck.clone(), g.temp_wav_path.take())
        };
        if let Some(d) = deck {
            let _ = d.stop();
        }
        if let Some(old) = prev_wav {
            let _ = fs::remove_file(old);
        }
    }
}

impl Drop for EarCalibrationService {
    fn drop(&mut self) {
        if let Ok(mut g) = self.inner.lock() {
            if let Some(d) = g.deck.take() {
                let _ = d.stop();
                d.dispose();
            }
            if let Some(old) = g.temp_wav_path.take() {
                let _ = fs::remove_file(old);
            }
        }
    }
}

fn snapshot_from_inner(g: &Inner) -> EarCalibrationState {
    match g.session {
        Some(ref s) => EarCalibrationState {
            active: true,
            finished: s.result.is_some(),
            cue_playing: g.cue_playing,
            mode: s.mode,
            per_ear: s.per_ear,
            strength: s.strength,
            current_step: s.current_step(),
            result: s.result.clone(),
            last_error: g.last_error.clone(),
        },
        None => EarCalibrationState {
            cue_playing: g.cue_playing,
            last_error: g.last_error.clone(),
            ..EarCalibrationState::default()
        },
    }
}

fn upsert_profile(profiles: &mut Vec<EarCalibrationResult>, profile: EarCalibrationResult) {
    profiles.retain(|p| p.id != profile.id);
    profiles.insert(0, profile);
    profiles.truncate(MAX_SAVED_PROFILES);
}

fn load_profiles(path: &Path) -> Vec<EarCalibrationResult> {
    let Ok(bytes) = fs::read(path) else {
        return Vec::new();
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

fn save_profiles(path: &Path, profiles: &[EarCalibrationResult]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Failed to create profiles dir: {e}"))?;
    }
    let tmp = path.with_extension("json.tmp");
    let json = serde_json::to_vec_pretty(profiles)
        .map_err(|e| format!("Failed to serialize ear profiles: {e}"))?;
    fs::write(&tmp, json).map_err(|e| format!("Failed to write ear profiles: {e}"))?;
    fs::rename(&tmp, path).map_err(|e| format!("Failed to commit ear profiles: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::playback_service::{DeckEvent, DeckState};
    use std::time::Duration;

    struct FakeDeck;

    impl MpvDeck for FakeDeck {
        fn id(&self) -> u64 {
            1
        }
        fn state(&self) -> DeckState {
            DeckState {
                playing: true,
                ..DeckState::default()
            }
        }
        fn set_property(&self, _name: &str, _value: &str) -> Result<(), String> {
            Ok(())
        }
        fn get_property(&self, _name: &str) -> Option<String> {
            None
        }
        fn command(&self, _args: &[&str]) -> Result<(), String> {
            Ok(())
        }
        fn open(
            &self,
            _url: &str,
            _headers: &HashMap<String, String>,
            _start: Option<Duration>,
            _play: bool,
        ) -> Result<(), String> {
            Ok(())
        }
        fn play(&self) -> Result<(), String> {
            Ok(())
        }
        fn pause(&self) -> Result<(), String> {
            Ok(())
        }
        fn play_or_pause(&self) -> Result<(), String> {
            Ok(())
        }
        fn stop(&self) -> Result<(), String> {
            Ok(())
        }
        fn seek(&self, _pos: Duration) -> Result<(), String> {
            Ok(())
        }
        fn set_volume(&self, _volume: f64) -> Result<(), String> {
            Ok(())
        }
        fn set_rate(&self, _rate: f64) -> Result<(), String> {
            Ok(())
        }
        fn set_audio_device(&self, _device: &str) -> Result<(), String> {
            Ok(())
        }
        fn subscribe_events(&self) -> Option<tokio::sync::mpsc::UnboundedReceiver<DeckEvent>> {
            None
        }
        fn dispose(&self) {}
    }

    struct FakeDeckFactory;

    impl MpvDeckFactory for FakeDeckFactory {
        fn create(&self, _config: DeckConfig) -> Result<Arc<dyn MpvDeck>, String> {
            Ok(Arc::new(FakeDeck))
        }
    }

    #[test]
    fn warble_wav_has_valid_riff_header_and_channel_isolation() {
        let wav = synthesize_warble_wav(1000.0, -12.0, EarChannel::Left, 600);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[12..16], b"fmt ");
        assert_eq!(&wav[36..40], b"data");
        // Verify right channel stays silent when EarChannel::Left is requested.
        let mut non_zero_left = 0usize;
        for chunk in wav[44..].chunks_exact(4) {
            let l = i16::from_le_bytes([chunk[0], chunk[1]]);
            let r = i16::from_le_bytes([chunk[2], chunk[3]]);
            assert_eq!(r, 0);
            if l != 0 {
                non_zero_left += 1;
            }
        }
        assert!(non_zero_left > 1000);
    }

    #[test]
    fn eq_synthesis_anchors_1khz_at_zero_and_clamps_to_max() {
        let mut thresholds = BTreeMap::new();
        thresholds.insert(125, -20.0);
        thresholds.insert(1000, -30.0);
        thresholds.insert(6000, -10.0);

        let gains = synthesize_eq_gains_15(&thresholds, CalibrationStrength::Full);
        assert_eq!(gains.len(), 15);
        // 1000 Hz is index 8 in EQ_BAND_FREQS_HZ
        assert_eq!(gains[8], 0.0);
        // 6000 Hz is +20 dB above anchor -> clamped to +8.0 dB
        assert!(gains[12] <= EQ_MAX_GAIN_DB);
        assert!(gains[12] > 0.0);
    }

    #[test]
    fn staircase_completes_quick_session_and_saves_profile() {
        let tmp = std::env::temp_dir().join(format!(
            "firebird_ear_test_{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let prefs = Arc::new(crate::storage::prefs::Prefs::in_memory());
        let eq = Arc::new(EqualizerController::new(prefs));
        let svc = EarCalibrationService::with_factory(&tmp, eq, Arc::new(FakeDeckFactory));

        let mut st = svc.start(EarTestMode::Quick, false, CalibrationStrength::Balanced);
        assert!(st.active);
        assert!(!st.finished);
        assert!(st.cue_playing);

        for _ in 0..64 {
            if st.finished {
                break;
            }
            st = svc.respond(ListenerResponse::Barely);
        }
        assert!(st.finished);
        assert!(!st.cue_playing);
        assert!(st.result.is_some());
        assert_eq!(svc.saved_profiles().len(), 1);
        let _ = fs::remove_dir_all(&tmp);
    }
}
