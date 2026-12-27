//! Builds the libmpv `af` stages for the equalizer.
//!
//! The Windows libmpv we ship links an ffmpeg whose only EQ filter is
//! `equalizer` (an RBJ peaking biquad): no shelves, no `volume`. So every
//! stage here is an `equalizer`:
//! - AutoEq peaking filters map 1:1.
//! - AutoEq shelves are least-squares fitted with octave-wide stages.
//! - The graphic bands are fitted so the response follows the sliders
//!   instead of piling up where neighbouring bands overlap.
//! - Headroom is one 30-octave-wide stage (flat within 0.01 dB over
//!   20 Hz-20 kHz) set to the inverse of the chain's peak boost.

use std::f64::consts::{LN_2, PI};

use crate::audio::clarity_analysis::ClarityProfile;
use crate::models::equalizer_models::{
    ParametricEq, PeqFilterKind, EQ_BAND_FREQS_HZ, EQ_BAND_WIDTH_OCT,
};

/// Sample rate the fits are designed at. The result stays within ~1 dB
/// below 16 kHz at 44.1-96 kHz.
const DESIGN_FS: f64 = 48_000.0;
const FLAT_STAGE: Stage = Stage {
    hz: 2_000.0,
    width: Width::Octaves(30.0),
};
const SHELF_BANK_HZ: [f64; 11] = [
    20.0, 40.0, 80.0, 160.0, 320.0, 640.0, 1280.0, 2560.0, 5120.0, 10240.0, 16000.0,
];
const GRID_POINTS: usize = 121;
const FIT_ITERATIONS: usize = 4;
const MAX_STAGE_GAIN_DB: f64 = 24.0;
/// Graphic gains below this are treated as flat.
const FLAT_EPS_DB: f64 = 0.05;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Width {
    Octaves(f64),
    Q(f64),
}

/// One `equalizer` stage (gain is kept alongside, not in here).
#[derive(Debug, Clone, Copy, PartialEq)]
struct Stage {
    hz: f64,
    width: Width,
}

impl Stage {
    /// Magnitude in dB at `f`, matching ffmpeg's `equalizer` coefficients.
    fn db(&self, gain: f64, f: f64, fs: f64) -> f64 {
        if gain.abs() < 1e-9 {
            return 0.0;
        }
        let a = 10f64.powf(gain / 40.0);
        let w0 = 2.0 * PI * self.hz / fs;
        let alpha = match self.width {
            Width::Octaves(bw) => w0.sin() * (LN_2 / 2.0 * bw * w0 / w0.sin()).sinh(),
            Width::Q(q) => w0.sin() / (2.0 * q),
        };
        let c = w0.cos();
        biquad_db(
            [1.0 + alpha * a, -2.0 * c, 1.0 - alpha * a],
            [1.0 + alpha / a, -2.0 * c, 1.0 - alpha / a],
            f,
            fs,
        )
    }

    fn mpv(&self, gain: f64) -> String {
        let (t, w) = match self.width {
            Width::Octaves(bw) => ("o", bw),
            Width::Q(q) => ("q", q),
        };
        format!("equalizer=f={:.1}:t={t}:w={w:.3}:g={gain:.2}", self.hz)
    }
}

fn biquad_db(b: [f64; 3], a: [f64; 3], f: f64, fs: f64) -> f64 {
    let w = 2.0 * PI * f / fs;
    let (c1, s1, c2, s2) = (w.cos(), w.sin(), (2.0 * w).cos(), (2.0 * w).sin());
    let (nr, ni) = (b[0] + b[1] * c1 + b[2] * c2, -(b[1] * s1 + b[2] * s2));
    let (dr, di) = (a[0] + a[1] * c1 + a[2] * c2, -(a[1] * s1 + a[2] * s2));
    10.0 * ((nr * nr + ni * ni) / (dr * dr + di * di)).log10()
}

/// Exact RBJ shelf response, the curve AutoEq designed its profile with.
fn shelf_db(low: bool, f0: f64, gain: f64, q: f64, f: f64, fs: f64) -> f64 {
    let a = 10f64.powf(gain / 40.0);
    let w0 = 2.0 * PI * f0 / fs;
    let c = w0.cos();
    let s = 2.0 * a.sqrt() * w0.sin() / (2.0 * q);
    let (ap, am) = (a + 1.0, a - 1.0);
    if low {
        biquad_db(
            [
                a * (ap - am * c + s),
                2.0 * a * (am - ap * c),
                a * (ap - am * c - s),
            ],
            [ap + am * c + s, -2.0 * (am + ap * c), ap + am * c - s],
            f,
            fs,
        )
    } else {
        biquad_db(
            [
                a * (ap + am * c + s),
                -2.0 * a * (am + ap * c),
                a * (ap + am * c - s),
            ],
            [ap - am * c + s, 2.0 * (am - ap * c), ap - am * c - s],
            f,
            fs,
        )
    }
}

/// Log-spaced points from `lo` to `hi` Hz.
fn log_grid(lo: f64, hi: f64) -> Vec<f64> {
    (0..GRID_POINTS)
        .map(|i| lo * (hi / lo).powf(i as f64 / (GRID_POINTS - 1) as f64))
        .collect()
}

/// The audible band, 20 Hz - 20 kHz.
fn grid() -> Vec<f64> {
    log_grid(20.0, 20_000.0)
}

fn total_db(stages: &[(Stage, f64)], f: f64, fs: f64) -> f64 {
    stages.iter().map(|(s, g)| s.db(*g, f, fs)).sum()
}

/// Gauss-Newton least squares: gains for `stages` whose summed dB response
/// matches `target` on `grid`.
fn fit(stages: &[Stage], target: &[f64], grid: &[f64]) -> Vec<f64> {
    let n = stages.len();
    let mut g = vec![0.0; n];
    for _ in 0..FIT_ITERATIONS {
        let mut m = vec![vec![0.0; n]; n];
        let mut v = vec![0.0; n];
        for (&f, &t) in grid.iter().zip(target) {
            let current: f64 = stages
                .iter()
                .zip(&g)
                .map(|(s, &gk)| s.db(gk, f, DESIGN_FS))
                .sum();
            let row: Vec<f64> = stages
                .iter()
                .zip(&g)
                .map(|(s, &gk)| s.db(gk + 0.5, f, DESIGN_FS) - s.db(gk - 0.5, f, DESIGN_FS))
                .collect();
            for i in 0..n {
                v[i] += row[i] * (t - current);
                for j in 0..n {
                    m[i][j] += row[i] * row[j];
                }
            }
        }
        for (i, row) in m.iter_mut().enumerate() {
            row[i] += 1e-6;
        }
        let Some(step) = solve(m, v) else {
            break;
        };
        for (gk, dk) in g.iter_mut().zip(step) {
            *gk = (*gk + dk).clamp(-MAX_STAGE_GAIN_DB, MAX_STAGE_GAIN_DB);
        }
    }
    g
}

/// Gaussian elimination with partial pivoting.
fn solve(mut m: Vec<Vec<f64>>, mut v: Vec<f64>) -> Option<Vec<f64>> {
    let n = v.len();
    for col in 0..n {
        let pivot = (col..n).max_by(|&a, &b| m[a][col].abs().total_cmp(&m[b][col].abs()))?;
        if m[pivot][col].abs() < 1e-12 {
            return None;
        }
        m.swap(col, pivot);
        v.swap(col, pivot);
        for r in 0..n {
            if r == col {
                continue;
            }
            let factor = m[r][col] / m[col][col];
            if factor == 0.0 {
                continue;
            }
            for c in col..n {
                m[r][c] -= factor * m[col][c];
            }
            v[r] -= factor * v[col];
        }
    }
    Some((0..n).map(|i| v[i] / m[i][i]).collect())
}

/// Slider curve: linear in dB between band centres on a log-frequency axis.
fn graphic_target_db(gains: &[f64], f: f64) -> f64 {
    let x = f.log2();
    let xs: Vec<f64> = EQ_BAND_FREQS_HZ
        .iter()
        .map(|&hz| f64::from(hz).log2())
        .collect();
    let last = xs.len() - 1;
    if x <= xs[0] {
        return gains[0];
    }
    if x >= xs[last] {
        return gains[last];
    }
    let i = xs.windows(2).position(|w| x <= w[1]).unwrap_or(last - 1);
    let t = (x - xs[i]) / (xs[i + 1] - xs[i]);
    gains[i] + t * (gains[i + 1] - gains[i])
}

/// Every stage with its gain, headroom included.
fn realize(graphic_gains: &[f64], autoeq: Option<&ParametricEq>) -> Vec<(Stage, f64)> {
    let grid = grid();
    let mut out: Vec<(Stage, f64)> = Vec::new();

    if let Some(peq) = autoeq {
        for f in peq
            .filters
            .iter()
            .filter(|f| f.kind == PeqFilterKind::Peaking)
        {
            out.push((
                Stage {
                    hz: f.freq_hz,
                    width: Width::Q(f.q),
                },
                f.gain_db,
            ));
        }
        let shelves: Vec<_> = peq
            .filters
            .iter()
            .filter(|f| f.kind != PeqFilterKind::Peaking)
            .collect();
        if !shelves.is_empty() {
            let target: Vec<f64> = grid
                .iter()
                .map(|&hz| {
                    shelves
                        .iter()
                        .map(|s| {
                            let low = s.kind == PeqFilterKind::LowShelf;
                            shelf_db(low, s.freq_hz, s.gain_db, s.q, hz, DESIGN_FS)
                        })
                        .sum()
                })
                .collect();
            let bank: Vec<Stage> = std::iter::once(FLAT_STAGE)
                .chain(SHELF_BANK_HZ.iter().map(|&hz| Stage {
                    hz,
                    width: Width::Octaves(1.0),
                }))
                .collect();
            let gains = fit(&bank, &target, &grid);
            out.extend(bank.into_iter().zip(gains));
        }
    }

    let graphic_on = graphic_gains.len() == EQ_BAND_FREQS_HZ.len()
        && graphic_gains.iter().any(|g| g.abs() >= FLAT_EPS_DB);
    if graphic_on {
        out.extend(graphic_bank(graphic_gains));
    }

    with_headroom(out)
}

/// The 15 graphic stages fitted to `gains` (all 0 dB for flat input).
fn graphic_bank(gains: &[f64]) -> Vec<(Stage, f64)> {
    let bank: Vec<Stage> = EQ_BAND_FREQS_HZ
        .iter()
        .map(|&hz| Stage {
            hz: f64::from(hz),
            width: Width::Octaves(EQ_BAND_WIDTH_OCT),
        })
        .collect();
    if gains.len() != bank.len() || gains.iter().all(|g| g.abs() < FLAT_EPS_DB) {
        return bank.into_iter().map(|s| (s, 0.0)).collect();
    }
    // Fit only where the sliders are defined; outside it a 2/3-octave
    // bank can't hold the end values and would drag the fit off.
    let lo = f64::from(EQ_BAND_FREQS_HZ[0]);
    let hi = f64::from(EQ_BAND_FREQS_HZ[EQ_BAND_FREQS_HZ.len() - 1]);
    let band_grid = log_grid(lo, hi);
    let target: Vec<f64> = band_grid
        .iter()
        .map(|&f| graphic_target_db(gains, f))
        .collect();
    let fitted = fit(&bank, &target, &band_grid);
    bank.into_iter().zip(fitted).collect()
}

/// Appends a flat stage that pulls the chain down by its loudest boost so
/// peaks can't clip.
fn with_headroom(mut out: Vec<(Stage, f64)>) -> Vec<(Stage, f64)> {
    if out.is_empty() {
        return out;
    }
    let peak = grid()
        .iter()
        .map(|&f| total_db(&out, f, DESIGN_FS))
        .fold(f64::MIN, f64::max);
    if peak > FLAT_EPS_DB {
        out.push((FLAT_STAGE, -peak));
    }
    out
}

fn to_mpv(stages: Vec<(Stage, f64)>) -> Vec<String> {
    stages
        .into_iter()
        .filter(|(_, g)| g.abs() >= 0.01)
        .map(|(s, g)| s.mpv(g))
        .collect()
}

/// `equalizer` filter strings for the graphic gains plus an optional AutoEq
/// profile. Empty when nothing needs processing.
pub fn equalizer_stages(graphic_gains: &[f64], autoeq: Option<&ParametricEq>) -> Vec<String> {
    to_mpv(realize(graphic_gains, autoeq))
}

/// Resonance cut slots in the clarity layout; unused ones sit at 0 dB.
const CLARITY_NOTCH_SLOTS: usize = 3;

/// Studio Master Clarity in a fixed layout: 15 bank stages `lwc0`-`lwc14`,
/// notch slots `lwn0`-`lwn2` and the headroom stage `lwhr`. Every profile
/// gives the same filter graph, so updates are `af-command`s (see
/// [`clarity_live_commands`]) instead of a graph rebuild.
fn clarity(profile: &ClarityProfile) -> Vec<(String, Stage, f64)> {
    let mut out: Vec<(String, Stage, f64)> = graphic_bank(&profile.gains_db)
        .into_iter()
        .enumerate()
        .map(|(i, (s, g))| (format!("lwc{i}"), s, g))
        .collect();
    for i in 0..CLARITY_NOTCH_SLOTS {
        let (hz, q, g) = profile
            .notches
            .get(i)
            .map_or((1_000.0, 8.0, 0.0), |n| (n.freq_hz, n.q, n.gain_db));
        out.push((
            format!("lwn{i}"),
            Stage {
                hz,
                width: Width::Q(q),
            },
            g,
        ));
    }
    let peak = grid()
        .iter()
        .map(|&f| {
            out.iter()
                .map(|(_, s, g)| s.db(*g, f, DESIGN_FS))
                .sum::<f64>()
        })
        .fold(f64::MIN, f64::max);
    out.push(("lwhr".to_string(), FLAT_STAGE, 0.0 - peak.max(0.0)));
    out
}

/// The clarity `lavfi` graph body (stages joined by commas).
pub fn clarity_lavfi(profile: &ClarityProfile) -> String {
    clarity(profile)
        .into_iter()
        .map(|(name, s, g)| {
            s.mpv(g)
                .replacen("equalizer=", &format!("equalizer@{name}="), 1)
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// Turns left/right into middle (left) and sides (right), and back when applied twice.
/// The libmpv we ship has no `pan`, but with the pair relabelled as front and back centre, mpv's
/// own downmix does the same sum and difference while [`MID_SIDE_MATRIX`] is set.
const MID_SIDE: &str = "format=out-channels=fc-bc,format=channels=stereo";

/// mpv's `audio-swresample-o` while an `af` uses [`MID_SIDE`].
pub const MID_SIDE_MATRIX: &str = "matrix_encoding=dolby,surround_mix_level=-0.70711";

pub fn uses_mid_side(af: &str) -> bool {
    af.contains(MID_SIDE)
}

/// The `af` for the vocal control: -100 is instrumental only, 100 is vocals only, 0 is off.
/// Lead vocals sit in the middle of most mixes, so their range is cut there, or everything else is.
/// shortcut: a stereo trick, not separation: mono songs and centred instruments lose sound too.
pub fn vocal_af(level: i64) -> String {
    // (frequency, width in octaves, cut in dB at full strength, channel)
    const INSTRUMENTAL: [(u32, f64, f64, &str); 4] = [
        (260, 1.2, -16.0, "FL"),
        (700, 1.8, -18.0, "FL"),
        (2000, 2.0, -20.0, "FL"),
        (5500, 1.6, -14.0, "FL"),
    ];
    const VOCALS: [(u32, f64, f64, &str); 6] = [
        (60, 3.0, -20.0, "FR"),
        (500, 4.0, -24.0, "FR"),
        (4000, 4.0, -24.0, "FR"),
        (14000, 2.0, -15.0, "FR"),
        (45, 2.2, -30.0, "FL"),
        (14500, 1.0, -12.0, "FL"),
    ];
    let level = level.clamp(-100, 100);
    let cuts: &[_] = match level {
        0 => return String::new(),
        ..=-1 => &INSTRUMENTAL,
        _ => &VOCALS,
    };
    let strength = level.unsigned_abs() as f64 / 100.0;
    let stages = cuts
        .iter()
        .map(|(f, w, g, c)| format!("equalizer=f={f}:t=o:w={w}:g={:.2}:c={c}", g * strength))
        .collect::<Vec<_>>()
        .join(",");
    format!("format=format=floatp:channels=stereo,{MID_SIDE},lavfi=[{stages}],{MID_SIDE}")
}

/// The `af` for the reverb slider: 0 is off, 100 is full room/hall tail.
pub fn reverb_af(level: i64) -> String {
    let level = level.clamp(0, 100);
    if level == 0 {
        return String::new();
    }
    let s = level as f64 / 100.0;
    let in_gain = 1.0 - 0.25 * s;
    let d1 = (0.35 * s).max(0.01);
    let d2 = (0.28 * s).max(0.01);
    let d3 = (0.20 * s).max(0.01);
    let d4 = (0.12 * s).max(0.01);
    format!(
        "format=format=floatp,lavfi=[aecho={in_gain:.2}:0.88:60|120|220|360:{d1:.2}|{d2:.2}|{d3:.2}|{d4:.2}]"
    )
}

/// The clarity stage values in an `af` string, and the string with those
/// values blanked (its shape).
fn clarity_values(af: &str) -> (String, Vec<(String, String, String)>) {
    let mut shape = String::with_capacity(af.len());
    let mut values = Vec::new();
    for (i, token) in af.split(',').enumerate() {
        if i > 0 {
            shape.push(',');
        }
        let parsed = token.find("equalizer@lw").and_then(|pos| {
            let (head, rest) = token.split_at(pos);
            let (inst, body) = rest.split_once('=')?;
            let name = &inst["equalizer@".len()..];
            let notch = name.starts_with("lwn");
            (name.starts_with("lwc") || notch || name == "lwhr")
                .then_some((head, inst, body, notch))
        });
        let Some((head, inst, body, notch)) = parsed else {
            shape.push_str(token);
            continue;
        };
        let (params, tail) = body.find(']').map_or((body, ""), |e| body.split_at(e));
        shape.push_str(head);
        shape.push_str(inst);
        shape.push('=');
        for (j, kv) in params.split(':').enumerate() {
            if j > 0 {
                shape.push(':');
            }
            match kv.split_once('=') {
                Some((k, v)) if k == "g" || (k == "f" && notch) => {
                    shape.push_str(k);
                    shape.push_str("=*");
                    values.push((inst.to_string(), k.to_string(), v.to_string()));
                }
                _ => shape.push_str(kv),
            }
        }
        shape.push_str(tail);
    }
    (shape, values)
}

/// When `next` is a clarity `af` that differs from `prev` only in clarity
/// gains and notch frequencies: the `(target, command, value)` triples for
/// mpv's `af-command` that turn the live graph into `next`.
pub fn clarity_live_commands(prev: &str, next: &str) -> Option<Vec<(String, String, String)>> {
    if !next.contains("equalizer@lwc0=") {
        return None;
    }
    let (prev_shape, prev_values) = clarity_values(prev);
    let (next_shape, next_values) = clarity_values(next);
    if prev_shape != next_shape || prev_values.len() != next_values.len() {
        return None;
    }
    Some(
        next_values
            .into_iter()
            .zip(prev_values)
            .filter(|(n, p)| n != p)
            .map(|(n, _)| n)
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::equalizer_models::EqualizerPresets;

    fn hd600() -> ParametricEq {
        ParametricEq::parse(
            "Sennheiser HD 600",
            "oratory1990",
            "Preamp: -6.3 dB\n\
             Filter 1: ON LSC Fc 105 Hz Gain 6.5 dB Q 0.70\n\
             Filter 2: ON PK Fc 125 Hz Gain -2.7 dB Q 0.55\n\
             Filter 3: ON PK Fc 8445 Hz Gain 3.3 dB Q 1.61\n\
             Filter 6: ON HSC Fc 10000 Hz Gain -3.1 dB Q 0.70\n",
        )
        .unwrap()
    }

    #[test]
    fn flat_stage_is_flat_across_the_audible_band() {
        for fs in [44_100.0, 48_000.0, 96_000.0] {
            for f in [20.0, 100.0, 1000.0, 10_000.0, 20_000.0] {
                assert!((FLAT_STAGE.db(-6.0, f, fs) + 6.0).abs() < 0.05, "{fs} {f}");
            }
        }
    }

    #[test]
    fn flat_input_needs_no_stages() {
        assert!(equalizer_stages(&[0.0; 15], None).is_empty());
    }

    #[test]
    fn graphic_fit_follows_sliders_and_never_boosts() {
        let rock = EqualizerPresets::by_name("Rock").unwrap().gains_db.to_vec();
        let stages = realize(&rock, None);
        let peak_db = stages.last().unwrap().1;
        for (i, &hz) in EQ_BAND_FREQS_HZ.iter().enumerate() {
            // Compare the shape: undo the headroom stage.
            let got = total_db(&stages, f64::from(hz), DESIGN_FS) - peak_db;
            assert!((got - rock[i]).abs() < 0.5, "{hz} Hz: {got} vs {}", rock[i]);
        }
        let loudest = grid()
            .iter()
            .map(|&f| total_db(&stages, f, DESIGN_FS))
            .fold(f64::MIN, f64::max);
        assert!(loudest <= 0.06, "chain still boosts by {loudest} dB");
    }

    #[test]
    fn autoeq_shelves_are_fitted_within_a_db() {
        let peq = hd600();
        let stages = realize(&[0.0; 15], Some(&peq));
        let headroom = stages.last().unwrap().1;
        for fs in [44_100.0, 48_000.0] {
            for f in grid().into_iter().filter(|&f| f <= 16_000.0) {
                let want: f64 = peq
                    .filters
                    .iter()
                    .map(|p| match p.kind {
                        PeqFilterKind::Peaking => Stage {
                            hz: p.freq_hz,
                            width: Width::Q(p.q),
                        }
                        .db(p.gain_db, f, fs),
                        k => shelf_db(
                            k == PeqFilterKind::LowShelf,
                            p.freq_hz,
                            p.gain_db,
                            p.q,
                            f,
                            fs,
                        ),
                    })
                    .sum();
                let got = total_db(&stages, f, fs) - headroom;
                assert!(
                    (got - want).abs() < 1.0,
                    "{fs} Hz rate, {f:.0} Hz: {got} vs {want}"
                );
            }
        }
    }

    #[test]
    fn clarity_profile_renders_curve_notches_and_headroom() {
        use crate::models::equalizer_models::PeqFilter;
        let mut gains = vec![0.0; 15];
        gains[5] = -1.8; // 250 Hz
        gains[13] = 2.5; // 10 kHz
        let profile = ClarityProfile {
            gains_db: gains,
            notches: vec![PeqFilter {
                kind: PeqFilterKind::Peaking,
                freq_hz: 1000.0,
                gain_db: -2.0,
                q: 8.0,
            }],
            hi_slope_db_oct: -4.0,
            cutoff_hz: 20_000.0,
        };
        let named = clarity(&profile);
        assert_eq!(named.len(), 15 + CLARITY_NOTCH_SLOTS + 1);
        let stages: Vec<(Stage, f64)> = named.iter().map(|(_, s, g)| (*s, *g)).collect();
        let headroom = stages.last().unwrap().1;
        assert!(headroom < -2.0, "headroom {headroom}");
        let shape = |f: f64| total_db(&stages, f, DESIGN_FS) - headroom;
        assert!((shape(250.0) + 1.8).abs() < 0.6);
        assert!((shape(10_000.0) - 2.5).abs() < 0.6);
        assert!(shape(1_000.0) < -1.5, "notch {}", shape(1_000.0));
        for fs in [44_100.0, 48_000.0, 96_000.0] {
            let loudest = grid()
                .iter()
                .map(|&f| total_db(&stages, f, fs))
                .fold(f64::MIN, f64::max);
            assert!(loudest <= 0.1, "{fs}: clarity boosts by {loudest} dB");
        }
        let rendered = clarity_lavfi(&profile);
        assert!(rendered.contains("equalizer@lwn0=f=1000.0:t=q:w=8.000:g=-2.00"));
        assert!(rendered.contains("equalizer@lwn2=f=1000.0:t=q:w=8.000:g=0.00"));
        assert!(rendered.starts_with("equalizer@lwc0=f=25.0:"));
        assert!(rendered.contains("equalizer@lwhr=f=2000.0:t=o:w=30.000:g=-"));
    }

    #[test]
    fn clarity_updates_are_live_commands_not_rebuilds() {
        let wrap = |p: &ClarityProfile| {
            format!(
                "scaletempo:scale=1.0,format=floatp,@lwcl:lavfi=[{}]",
                clarity_lavfi(p)
            )
        };
        let flat = wrap(&ClarityProfile::flat());
        let mut moved = ClarityProfile::flat();
        moved.gains_db[5] = -1.5;
        moved
            .notches
            .push(crate::models::equalizer_models::PeqFilter {
                kind: PeqFilterKind::Peaking,
                freq_hz: 3_150.0,
                gain_db: -1.0,
                q: 8.0,
            });
        let next = wrap(&moved);
        let cmds = clarity_live_commands(&flat, &next).expect("same graph");
        assert!(cmds.contains(&("equalizer@lwn0".into(), "f".into(), "3150.0".into())));
        assert!(cmds.contains(&("equalizer@lwn0".into(), "g".into(), "-1.00".into())));
        assert!(cmds
            .iter()
            .any(|(t, k, _)| t == "equalizer@lwhr" && k == "g"));
        assert!(cmds.iter().all(|(t, _, _)| t.starts_with("equalizer@lw")));
        assert_eq!(clarity_live_commands(&next, &next), Some(Vec::new()));

        // A different graph (EQ chain, other tempo) needs a real rebuild.
        assert!(clarity_live_commands("", &next).is_none());
        let other_tempo = next.replace("scale=1.0", "scale=1.1");
        assert!(clarity_live_commands(&flat, &other_tempo).is_none());
        assert!(clarity_live_commands(
            &flat,
            "format=floatp,lavfi=[equalizer=f=25.0:t=o:w=0.667:g=1.00]"
        )
        .is_none());
    }

    #[test]
    fn peaking_filters_map_one_to_one() {
        let stages = equalizer_stages(&[0.0; 15], Some(&hd600()));
        assert!(stages.contains(&"equalizer=f=125.0:t=q:w=0.550:g=-2.70".to_string()));
        assert!(stages.contains(&"equalizer=f=8445.0:t=q:w=1.610:g=3.30".to_string()));
        assert!(stages.iter().all(|s| s.starts_with("equalizer=")));
    }
}
