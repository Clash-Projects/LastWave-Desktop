//! Studio Master Clarity: designs a corrective EQ for one track from its
//! long-term average spectrum (LTAS).
//!
//! The mid channel ((L+R)/2) of a 60 s excerpt is measured with a Welch
//! power spectrum (8192-point Hann, 50 % overlap) and read out in 1/3-octave
//! band power. From that:
//! - **Lossy cutoff**: a >12 dB drop between neighbouring thirds above
//!   6 kHz marks an encoder low-pass; nothing above it is boosted.
//! - **Local balance**: band deviation from the track's own regression
//!   line (63 Hz-10 kHz), smoothed over 3 thirds, is corrected by 40 %
//!   (60 % in the 120-600 Hz masking region and for 2-6 kHz excess). Cuts
//!   reach -3 dB anywhere from 25 Hz to 12 kHz; boosts (max +1.5 dB) are
//!   only allowed at 1-8 kHz, so low-mid dips are never filled.
//! - **Tilt**: the 1-10 kHz slope is pulled 35 % toward -1.5 dB/oct of band
//!   power (about -4.5 dB/oct as PSD density, the commercial-master
//!   average), at most +/-1 dB/oct, as a ramp from 1 kHz.
//! - **Resonances**: 1/12-octave density more than 8 dB above the 1-octave
//!   density (200 Hz-8 kHz) gets a Q 8 cut of 0.5 dB per dB over 4 dB,
//!   at most -2.5 dB, up to 3 cuts at least half an octave apart.
//!
//! The curve is clamped to +/-3 dB and sampled at the graphic EQ bands;
//! `eq_dsp` fits it with `equalizer` stages and adds headroom.
//!
//! [`LiveAnalyzer`] runs the same design on windows of the playing audio,
//! so a track that hasn't been analysed yet is corrected while it plays:
//! the estimate eases in over ~8 s and every band moves at most 0.5 dB per
//! update.

use std::f64::consts::PI;

use serde::{Deserialize, Serialize};

use crate::models::equalizer_models::{PeqFilter, PeqFilterKind, EQ_BAND_FREQS_HZ};

const FFT_SIZE: usize = 8192;
const HOP: usize = FFT_SIZE / 2;
const REF_HI_SLOPE_DB_OCT: f64 = -1.5;
const TILT_AMOUNT: f64 = 0.35;
const TILT_MAX_DB_OCT: f64 = 1.0;
const LOCAL_AMOUNT: f64 = 0.4;
const LOCAL_AMOUNT_MASKING: f64 = 0.6;
const CUT_MAX_DB: f64 = 3.0;
const BOOST_MAX_DB: f64 = 1.5;
const CURVE_MAX_DB: f64 = 3.0;
const CLIFF_DB: f64 = 12.0;
const RES_MIN_EXCESS_DB: f64 = 8.0;
const RES_MAX: usize = 3;
const RES_Q: f64 = 8.0;
const RES_CUT_MAX_DB: f64 = 2.5;
/// Mean density below this (dBFS^2 per bin) is silence.
const SILENCE_DB: f64 = -110.0;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClarityProfile {
    /// Correction at [`EQ_BAND_FREQS_HZ`], dB.
    pub gains_db: Vec<f64>,
    /// Narrow cuts on resonances.
    pub notches: Vec<PeqFilter>,
    /// The track's 1-10 kHz slope in dB/oct of band power.
    pub hi_slope_db_oct: f64,
    /// Detected encoder low-pass in Hz; 20 kHz when none.
    pub cutoff_hz: f64,
}

impl ClarityProfile {
    /// No correction: every band at 0 dB, no notches.
    pub fn flat() -> Self {
        Self {
            gains_db: vec![0.0; EQ_BAND_FREQS_HZ.len()],
            notches: Vec::new(),
            hi_slope_db_oct: 0.0,
            cutoff_hz: 20_000.0,
        }
    }

    /// Rejects profiles that don't fit the current band layout (e.g. an
    /// older disk cache entry).
    pub fn is_valid(&self) -> bool {
        self.gains_db.len() == EQ_BAND_FREQS_HZ.len()
            && self
                .gains_db
                .iter()
                .all(|g| g.is_finite() && g.abs() <= CURVE_MAX_DB + 1e-9)
            && self.notches.iter().all(|n| {
                n.kind == PeqFilterKind::Peaking
                    && n.freq_hz.is_finite()
                    && n.gain_db.is_finite()
                    && n.gain_db <= 0.0
                    && n.gain_db >= -RES_CUT_MAX_DB - 1e-9
                    && n.q > 0.0
            })
    }
}

/// In-place iterative radix-2 FFT. `re.len()` must be a power of two.
fn fft(re: &mut [f64], im: &mut [f64]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = -2.0 * PI / len as f64;
        let (wr, wi) = (ang.cos(), ang.sin());
        for start in (0..n).step_by(len) {
            let (mut cr, mut ci) = (1.0, 0.0);
            for k in 0..len / 2 {
                let (a, b) = (start + k, start + k + len / 2);
                let tr = re[b] * cr - im[b] * ci;
                let ti = re[b] * ci + im[b] * cr;
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
                let next = cr * wr - ci * wi;
                ci = cr * wi + ci * wr;
                cr = next;
            }
        }
        len <<= 1;
    }
}

struct Spectrum {
    /// Mean power per bin, 0..=FFT_SIZE/2.
    power: Vec<f64>,
    bin_hz: f64,
}

impl Spectrum {
    /// Welch spectrum of the mid channel; `None` under two frames.
    fn of_mid(pcm: &[i16], rate: u32, channels: usize) -> Option<Self> {
        if channels == 0 || rate == 0 {
            return None;
        }
        let scale = channels as f64 * 32768.0;
        let mid: Vec<f64> = pcm
            .chunks_exact(channels)
            .map(|f| f.iter().map(|&s| f64::from(s)).sum::<f64>() / scale)
            .collect();
        if mid.len() < FFT_SIZE * 2 {
            return None;
        }
        let window: Vec<f64> = (0..FFT_SIZE)
            .map(|i| 0.5 - 0.5 * (2.0 * PI * i as f64 / FFT_SIZE as f64).cos())
            .collect();
        let frames = (mid.len() - FFT_SIZE) / HOP + 1;
        let mut power = vec![0.0; FFT_SIZE / 2 + 1];
        let (mut re, mut im) = (vec![0.0; FFT_SIZE], vec![0.0; FFT_SIZE]);
        for f in 0..frames {
            let chunk = &mid[f * HOP..f * HOP + FFT_SIZE];
            for i in 0..FFT_SIZE {
                re[i] = chunk[i] * window[i];
                im[i] = 0.0;
            }
            fft(&mut re, &mut im);
            for (k, p) in power.iter_mut().enumerate() {
                *p += re[k] * re[k] + im[k] * im[k];
            }
        }
        for p in &mut power {
            *p /= frames as f64;
        }
        Some(Self {
            power,
            bin_hz: f64::from(rate) / FFT_SIZE as f64,
        })
    }

    /// Mean power per bin over `lo..=hi` Hz; the nearest bin when none
    /// falls inside.
    fn density(&self, lo: f64, hi: f64) -> f64 {
        let last = self.power.len() - 1;
        let k0 = (lo / self.bin_hz).ceil() as usize;
        let k1 = ((hi / self.bin_hz).floor() as usize).min(last);
        if k1 < k0 {
            let k = (((lo * hi).sqrt() / self.bin_hz).round() as usize).min(last);
            return self.power[k];
        }
        self.power[k0..=k1].iter().sum::<f64>() / (k1 - k0 + 1) as f64
    }

    fn density_db(&self, lo: f64, hi: f64) -> f64 {
        10.0 * (self.density(lo, hi) + 1e-20).log10()
    }

    /// Band power (density times bandwidth in bins), dB.
    fn band_db(&self, lo: f64, hi: f64) -> f64 {
        10.0 * (self.density(lo, hi) * (hi - lo) / self.bin_hz + 1e-20).log10()
    }
}

/// Least-squares line through `(x, y)`: `(slope, intercept)`.
fn line_fit(pts: &[(f64, f64)]) -> (f64, f64) {
    let n = pts.len() as f64;
    let (sx, sy) = pts.iter().fold((0.0, 0.0), |(a, b), (x, y)| (a + x, b + y));
    let (mx, my) = (sx / n, sy / n);
    let (num, den) = pts.iter().fold((0.0, 0.0), |(a, b), (x, y)| {
        (a + (x - mx) * (y - my), b + (x - mx) * (x - mx))
    });
    let slope = if den > 0.0 { num / den } else { 0.0 };
    (slope, my - slope * mx)
}

/// Linear interpolation of `ys` over ascending `xs`, held at the ends.
fn interp(xs: &[f64], ys: &[f64], x: f64) -> f64 {
    if x <= xs[0] {
        return ys[0];
    }
    let last = xs.len() - 1;
    if x >= xs[last] {
        return ys[last];
    }
    let i = xs.windows(2).position(|w| x <= w[1]).unwrap_or(last - 1);
    let t = (x - xs[i]) / (xs[i + 1] - xs[i]);
    ys[i] + t * (ys[i + 1] - ys[i])
}

/// Analyses interleaved 16-bit PCM. `None` for silence or under ~0.35 s.
pub fn analyze(pcm: &[i16], rate: u32, channels: usize) -> Option<ClarityProfile> {
    design(&Spectrum::of_mid(pcm, rate, channels)?, rate)
}

/// The correction for a measured spectrum. `None` for silence.
fn design(spec: &Spectrum, rate: u32) -> Option<ClarityProfile> {
    if spec.density_db(100.0, 10_000.0) < SILENCE_DB {
        return None;
    }
    let nyquist = f64::from(rate) / 2.0;

    // 1/3-octave band power, ISO centres 19.7 Hz - 20.2 kHz (below Nyquist).
    let thirds: Vec<f64> = (-17..=13)
        .map(|n| 1000.0 * 2f64.powf(f64::from(n) / 3.0))
        .filter(|&f| f * 2f64.powf(1.0 / 6.0) < nyquist)
        .collect();
    let edge = 2f64.powf(1.0 / 6.0);
    let level: Vec<f64> = thirds
        .iter()
        .map(|&f| spec.band_db(f / edge, f * edge))
        .collect();
    let x: Vec<f64> = thirds.iter().map(|f| f.log2()).collect();

    let mut cutoff = 20_000f64.min(nyquist);
    for b in 1..thirds.len() {
        if thirds[b] > 6_000.0 && level[b] < level[b - 1] - CLIFF_DB {
            cutoff = thirds[b - 1];
            break;
        }
    }

    let fit_over = |lo: f64, hi: f64| {
        let pts: Vec<(f64, f64)> = thirds
            .iter()
            .enumerate()
            .filter(|&(_, &f)| f >= lo && f <= hi)
            .map(|(i, _)| (x[i], level[i]))
            .collect();
        line_fit(&pts)
    };
    let (slope, icpt) = fit_over(63.0, cutoff.min(10_000.0));
    let (hi_slope, _) = fit_over(1_000.0, cutoff.min(10_000.0));

    let dev: Vec<f64> = (0..thirds.len())
        .map(|i| level[i] - (slope * x[i] + icpt))
        .collect();
    let last = dev.len() - 1;
    let smooth: Vec<f64> = (0..dev.len())
        .map(|i| (dev[i.saturating_sub(1)] + dev[i] + dev[(i + 1).min(last)]) / 3.0)
        .collect();
    let tilt =
        (TILT_AMOUNT * (REF_HI_SLOPE_DB_OCT - hi_slope)).clamp(-TILT_MAX_DB_OCT, TILT_MAX_DB_OCT);

    let curve: Vec<f64> = thirds
        .iter()
        .zip(&smooth)
        .map(|(&f, &s)| {
            let mut c = 0.0;
            let in_range = (80.0..=12_000f64.min(cutoff)).contains(&f);
            if in_range || ((25.0..80.0).contains(&f) && s > 0.0) {
                let masking =
                    (120.0..=600.0).contains(&f) || ((2_000.0..=6_000.0).contains(&f) && s > 0.0);
                let amount = if masking {
                    LOCAL_AMOUNT_MASKING
                } else {
                    LOCAL_AMOUNT
                };
                let boost_cap = if (1_000.0..=8_000.0).contains(&f) {
                    BOOST_MAX_DB
                } else {
                    0.0
                };
                c = (-amount * s).clamp(-CUT_MAX_DB, boost_cap);
            }
            if f > 1_000.0 {
                c += tilt * (f.min(cutoff) / 1_000.0).log2();
            }
            if f >= cutoff {
                // Nothing to lift above an encoder low-pass.
                c = c.min(0.0);
            }
            c.clamp(-CURVE_MAX_DB, CURVE_MAX_DB)
        })
        .collect();
    let gains_db = EQ_BAND_FREQS_HZ
        .iter()
        .map(|&hz| (interp(&x, &curve, f64::from(hz).log2()) * 10.0).round() / 10.0)
        .collect();

    // Resonances: 1/12-oct density against 1-oct density on a 1/24-oct grid.
    let top = 8_000f64.min(cutoff);
    let steps = (24.0 * (top / 200.0).log2()).floor() as i32;
    let pts: Vec<f64> = (0..=steps)
        .map(|i| 200.0 * 2f64.powf(f64::from(i) / 24.0))
        .collect();
    let (n, w) = (2f64.powf(1.0 / 24.0), 2f64.powf(0.5));
    let excess: Vec<f64> = pts
        .iter()
        .map(|&f| spec.density_db(f / n, f * n) - spec.density_db(f / w, f * w))
        .collect();
    let mut peaks: Vec<(f64, f64)> = (1..pts.len().saturating_sub(1))
        .filter(|&i| {
            excess[i] >= RES_MIN_EXCESS_DB
                && excess[i] >= excess[i - 1]
                && excess[i] >= excess[i + 1]
        })
        .map(|i| (excess[i], pts[i]))
        .collect();
    peaks.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut notches: Vec<PeqFilter> = Vec::new();
    for (e, f) in peaks {
        if notches.len() == RES_MAX {
            break;
        }
        if notches.iter().all(|n| (f / n.freq_hz).log2().abs() >= 0.5) {
            notches.push(PeqFilter {
                kind: PeqFilterKind::Peaking,
                freq_hz: (f * 10.0).round() / 10.0,
                gain_db: -(0.5 * (e - 4.0)).min(RES_CUT_MAX_DB),
                q: RES_Q,
            });
        }
    }

    Some(ClarityProfile {
        gains_db,
        notches,
        hi_slope_db_oct: hi_slope,
        cutoff_hz: cutoff,
    })
}

/// Samples per live window (mono).
pub const LIVE_WINDOW: usize = FFT_SIZE;
/// Windows (~1 s at an 85 ms hop) before the first estimate.
const LIVE_MIN_WINDOWS: usize = 12;
/// Windows (~8 s) until the estimate applies in full.
const LIVE_FULL_WINDOWS: usize = 96;
/// The running spectrum averages over about the last 30 s.
const LIVE_MEMORY_WINDOWS: usize = 360;
/// Largest change per band per update, dB.
const LIVE_SLEW_DB: f64 = 0.5;

/// Real-time clarity: a running Welch spectrum of the playing audio and a
/// correction that follows it smoothly.
pub struct LiveAnalyzer {
    power: Vec<f64>,
    windows: usize,
    rate: u32,
    hann: Vec<f64>,
    re: Vec<f64>,
    im: Vec<f64>,
    applied: Option<ClarityProfile>,
    /// Resonance cuts chosen once the estimate is in full; only their
    /// gains ease in after that, so the frequencies never jump.
    notch_targets: Option<Vec<PeqFilter>>,
}

impl Default for LiveAnalyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl LiveAnalyzer {
    pub fn new() -> Self {
        Self {
            power: vec![0.0; FFT_SIZE / 2 + 1],
            windows: 0,
            rate: 0,
            hann: (0..FFT_SIZE)
                .map(|i| 0.5 - 0.5 * (2.0 * PI * i as f64 / FFT_SIZE as f64).cos())
                .collect(),
            re: vec![0.0; FFT_SIZE],
            im: vec![0.0; FFT_SIZE],
            applied: None,
            notch_targets: None,
        }
    }

    /// Starts over (new track).
    pub fn reset(&mut self) {
        self.power.fill(0.0);
        self.windows = 0;
        self.applied = None;
        self.notch_targets = None;
    }

    /// Adds one [`LIVE_WINDOW`]-sample mono window at `rate`.
    pub fn push(&mut self, mono: &[f32], rate: u32) {
        if mono.len() != FFT_SIZE || rate == 0 {
            return;
        }
        if rate != self.rate {
            self.reset();
            self.rate = rate;
        }
        for i in 0..FFT_SIZE {
            self.re[i] = f64::from(mono[i]) * self.hann[i];
            self.im[i] = 0.0;
        }
        fft(&mut self.re, &mut self.im);
        self.windows += 1;
        // Plain mean until the memory is full, then an exponential average.
        let weight = 1.0 / self.windows.min(LIVE_MEMORY_WINDOWS) as f64;
        for (k, p) in self.power.iter_mut().enumerate() {
            let now = self.re[k] * self.re[k] + self.im[k] * self.im[k];
            *p += (now - *p) * weight;
        }
    }

    /// The correction to apply now; `None` until ~1 s of non-silent audio.
    pub fn profile(&mut self) -> Option<ClarityProfile> {
        if self.windows < LIVE_MIN_WINDOWS {
            return None;
        }
        let spec = Spectrum {
            power: self.power.clone(),
            bin_hz: f64::from(self.rate) / FFT_SIZE as f64,
        };
        let target = design(&spec, self.rate)?;
        let confidence = (self.windows as f64 / LIVE_FULL_WINDOWS as f64).min(1.0);
        if confidence >= 1.0 && self.notch_targets.is_none() {
            self.notch_targets = Some(target.notches.clone());
        }
        let step = |from: f64, to: f64| {
            let moved = from + (to - from).clamp(-LIVE_SLEW_DB, LIVE_SLEW_DB);
            (moved * 10.0).round() / 10.0
        };
        let prev = self.applied.take().unwrap_or_else(ClarityProfile::flat);
        let gains_db = target
            .gains_db
            .iter()
            .zip(&prev.gains_db)
            .map(|(&to, &from)| step(from, to * confidence))
            .collect();
        let notches = self
            .notch_targets
            .iter()
            .flatten()
            .enumerate()
            .map(|(i, n)| {
                let from = prev.notches.get(i).map_or(0.0, |p| p.gain_db);
                PeqFilter {
                    gain_db: step(from, n.gain_db),
                    ..n.clone()
                }
            })
            .collect();
        let out = ClarityProfile {
            gains_db,
            notches,
            hi_slope_db_oct: target.hi_slope_db_oct,
            cutoff_hz: target.cutoff_hz,
        };
        self.applied = Some(out.clone());
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    fn band(hz: i32) -> usize {
        EQ_BAND_FREQS_HZ.iter().position(|&f| f == hz).unwrap()
    }

    /// Stereo PCM of log-spaced sines (24 per octave, 30 Hz-`top`), equal
    /// amplitude, i.e. flat 1/3-octave band power. `gain(f)` scales each.
    fn tones(top: f64, gain: impl Fn(f64) -> f64, extra: Option<(f64, f64)>) -> Vec<i16> {
        let mut seed = 0x2545_f491u64;
        let mut tones: Vec<(f64, f64, f64)> = Vec::new();
        let mut f = 30.0;
        while f < top {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let phase = (seed >> 11) as f64 / (1u64 << 53) as f64 * 2.0 * PI;
            tones.push((f, gain(f), phase));
            f *= 2f64.powf(1.0 / 24.0);
        }
        if let Some((hz, amp)) = extra {
            tones.push((hz, amp, 0.0));
        }
        let frames = RATE as usize * 4;
        let norm = 0.25 / (tones.len() as f64).sqrt();
        let mut out = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let t = i as f64 / f64::from(RATE);
            let v: f64 = tones
                .iter()
                .map(|&(f, a, p)| a * (2.0 * PI * f * t + p).sin())
                .sum();
            let s = (v * norm * 32767.0).clamp(-32768.0, 32767.0) as i16;
            out.push(s);
            out.push(s);
        }
        out
    }

    #[test]
    fn fft_finds_a_bin_centred_sine() {
        let n = 64;
        let mut re: Vec<f64> = (0..n)
            .map(|i| (2.0 * PI * 5.0 * i as f64 / n as f64).cos())
            .collect();
        let mut im = vec![0.0; n];
        fft(&mut re, &mut im);
        let mag: Vec<f64> = (0..n / 2).map(|k| re[k].hypot(im[k])).collect();
        let peak = (0..n / 2)
            .max_by(|&a, &b| mag[a].total_cmp(&mag[b]))
            .unwrap();
        assert_eq!(peak, 5);
        assert!((mag[5] - n as f64 / 2.0).abs() < 1e-9);
    }

    #[test]
    fn silence_and_short_input_give_nothing() {
        assert!(analyze(&vec![0i16; RATE as usize * 8], RATE, 2).is_none());
        assert!(analyze(&[1000i16; 100], RATE, 2).is_none());
    }

    #[test]
    fn low_mid_buildup_is_cut_and_never_boosted() {
        // +4 dB around 250 Hz on an otherwise flat spectrum.
        let pcm = tones(
            18_000.0,
            |f| {
                if (180.0..350.0).contains(&f) {
                    1.6
                } else {
                    1.0
                }
            },
            None,
        );
        let p = analyze(&pcm, RATE, 2).unwrap();
        assert!(p.is_valid());
        assert!(p.gains_db[band(250)] <= -1.0, "{:?}", p.gains_db);
        for hz in [100, 160, 250, 400, 630] {
            assert!(p.gains_db[band(hz)] <= 0.05, "{hz}: {:?}", p.gains_db);
        }
        assert!(p.notches.is_empty(), "{:?}", p.notches);
    }

    #[test]
    fn dull_master_gets_air_and_a_bright_one_is_tamed() {
        // -12 dB/oct falloff above 2 kHz: very dull.
        let dull = tones(
            18_000.0,
            |f| {
                if f > 2_000.0 {
                    (2_000.0 / f).powi(2)
                } else {
                    1.0
                }
            },
            None,
        );
        let p = analyze(&dull, RATE, 2).unwrap();
        assert!(p.hi_slope_db_oct < -3.0);
        assert!(p.gains_db[band(10000)] > 1.0, "{:?}", p.gains_db);

        // Rising highs: bright.
        let bright = tones(
            18_000.0,
            |f| {
                if f > 2_000.0 {
                    (f / 2_000.0).sqrt()
                } else {
                    1.0
                }
            },
            None,
        );
        let p = analyze(&bright, RATE, 2).unwrap();
        assert!(p.gains_db[band(10000)] < -0.5, "{:?}", p.gains_db);
        assert!(p.gains_db.iter().all(|g| g.abs() <= CURVE_MAX_DB));
    }

    #[test]
    fn lossy_lowpass_is_detected_and_not_boosted_above() {
        let dull = tones(
            15_500.0,
            |f| {
                if f > 2_000.0 {
                    (2_000.0 / f).powi(2)
                } else {
                    1.0
                }
            },
            None,
        );
        let p = analyze(&dull, RATE, 2).unwrap();
        assert!(
            (10_000.0..16_500.0).contains(&p.cutoff_hz),
            "{}",
            p.cutoff_hz
        );
        assert!(p.gains_db[band(16000)] <= 0.0, "{:?}", p.gains_db);
    }

    #[test]
    fn live_estimate_eases_in_slews_and_converges_on_the_offline_design() {
        let pcm = tones(
            18_000.0,
            |f| {
                if (180.0..350.0).contains(&f) {
                    1.6
                } else {
                    1.0
                }
            },
            None,
        );
        let offline = analyze(&pcm, RATE, 2).unwrap();
        let mono: Vec<f32> = pcm
            .chunks_exact(2)
            .map(|f| f32::from(f[0]) / 32768.0)
            .collect();

        let mut live = LiveAnalyzer::new();
        let mut last: Option<ClarityProfile> = None;
        let mut first_seen = None;
        // Cycle the 4 s signal for ~20 s of 85 ms hops.
        for n in 0..240 {
            let start = (n * 4_096) % (mono.len() - LIVE_WINDOW);
            live.push(&mono[start..start + LIVE_WINDOW], RATE);
            let Some(p) = live.profile() else {
                assert!(n + 1 < LIVE_MIN_WINDOWS);
                continue;
            };
            assert!(p.is_valid());
            first_seen.get_or_insert(n);
            let prev = last
                .as_ref()
                .map_or_else(ClarityProfile::flat, Clone::clone);
            for (a, b) in p.gains_db.iter().zip(&prev.gains_db) {
                assert!((a - b).abs() <= LIVE_SLEW_DB + 0.051, "jump {b} -> {a}");
            }
            last = Some(p);
        }
        assert_eq!(first_seen, Some(LIVE_MIN_WINDOWS - 1));
        let last = last.unwrap();
        for (i, (a, b)) in last.gains_db.iter().zip(&offline.gains_db).enumerate() {
            assert!((a - b).abs() <= 0.6, "band {i}: live {a} vs offline {b}");
        }
        assert!(last.gains_db[band(250)] <= -1.0);

        live.reset();
        assert!(live.profile().is_none());
    }

    #[test]
    fn a_ringing_resonance_gets_a_narrow_cut() {
        let pcm = tones(18_000.0, |_| 1.0, Some((1_000.0, 5.6)));
        let p = analyze(&pcm, RATE, 2).unwrap();
        let n = p.notches.first().expect("resonance found");
        assert!((n.freq_hz / 1_000.0).log2().abs() < 1.0 / 12.0, "{n:?}");
        assert!(n.gain_db < -1.0 && n.gain_db >= -RES_CUT_MAX_DB);
        assert_eq!(n.q, RES_Q);
    }
}
