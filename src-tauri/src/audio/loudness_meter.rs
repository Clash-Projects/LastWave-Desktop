//! Integrated loudness (ITU-R BS.1770-4 / EBU R128) and sample peak of
//! decoded PCM. K-weighting coefficients follow libebur128, so any sample
//! rate works.

use std::f64::consts::PI;

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LoudnessMeasurement {
    /// Integrated loudness in LUFS.
    pub lufs: f64,
    /// Largest absolute sample, 1.0 = full scale.
    pub peak: f64,
}

struct Biquad {
    b: [f64; 3],
    a: [f64; 3],
    z1: f64,
    z2: f64,
}

impl Biquad {
    fn process(&mut self, x: f64) -> f64 {
        // Transposed direct form II; a[0] is normalised to 1.
        let y = self.b[0] * x + self.z1;
        self.z1 = self.b[1] * x - self.a[1] * y + self.z2;
        self.z2 = self.b[2] * x - self.a[2] * y;
        y
    }
}

/// The two BS.1770 K-weighting stages (high shelf, then high pass) at `fs`.
fn k_weighting(fs: f64) -> [Biquad; 2] {
    let f0 = 1681.974450955533;
    let gain = 3.999843853973347;
    let q = 0.7071752369554196;
    let k = (PI * f0 / fs).tan();
    let vh = 10f64.powf(gain / 20.0);
    let vb = vh.powf(0.4996667741545416);
    let a0 = 1.0 + k / q + k * k;
    let shelf = Biquad {
        b: [
            (vh + vb * k / q + k * k) / a0,
            2.0 * (k * k - vh) / a0,
            (vh - vb * k / q + k * k) / a0,
        ],
        a: [1.0, 2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0],
        z1: 0.0,
        z2: 0.0,
    };
    let f0 = 38.13547087602444;
    let q = 0.5003270373238773;
    let k = (PI * f0 / fs).tan();
    let a0 = 1.0 + k / q + k * k;
    let highpass = Biquad {
        b: [1.0, -2.0, 1.0],
        a: [1.0, 2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0],
        z1: 0.0,
        z2: 0.0,
    };
    [shelf, highpass]
}

/// Measures interleaved 16-bit PCM. `None` when there's under one 400 ms
/// block or everything is below the -70 LUFS absolute gate (silence).
pub fn measure(pcm: &[i16], sample_rate: u32, channels: usize) -> Option<LoudnessMeasurement> {
    if channels == 0 || sample_rate == 0 {
        return None;
    }
    let fs = f64::from(sample_rate);
    let frames = pcm.len() / channels;
    let block = (fs * 0.4) as usize;
    let hop = (fs * 0.1) as usize;
    if block == 0 || hop == 0 || frames < block {
        return None;
    }

    // K-weighted squared samples, summed per 100 ms hop and channel.
    let hops = frames / hop;
    let mut hop_power = vec![0.0f64; hops];
    let mut peak = 0.0f64;
    for ch in 0..channels {
        let mut filters = k_weighting(fs);
        for frame in 0..hops * hop {
            let x = f64::from(pcm[frame * channels + ch]) / 32768.0;
            peak = peak.max(x.abs());
            let y = filters[0].process(x);
            let y = filters[1].process(y);
            hop_power[frame / hop] += y * y;
        }
    }

    // 400 ms blocks with 75 % overlap = 4 consecutive hops. L/R weight 1.0.
    let per_block = 4;
    let blocks: Vec<f64> = hop_power
        .windows(per_block)
        .map(|w| w.iter().sum::<f64>() / (hop * per_block) as f64)
        .collect();
    let lufs_of = |power: f64| -0.691 + 10.0 * power.log10();

    let above_abs: Vec<f64> = blocks
        .iter()
        .copied()
        .filter(|&p| lufs_of(p) > -70.0)
        .collect();
    if above_abs.is_empty() {
        return None;
    }
    let relative_gate = lufs_of(above_abs.iter().sum::<f64>() / above_abs.len() as f64) - 10.0;
    let gated: Vec<f64> = above_abs
        .into_iter()
        .filter(|&p| lufs_of(p) > relative_gate)
        .collect();
    if gated.is_empty() {
        return None;
    }
    let lufs = lufs_of(gated.iter().sum::<f64>() / gated.len() as f64);
    lufs.is_finite()
        .then_some(LoudnessMeasurement { lufs, peak })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(hz: f64, amplitude: f64, secs: f64, fs: u32, stereo: bool) -> Vec<i16> {
        let n = (secs * f64::from(fs)) as usize;
        let mut out = Vec::with_capacity(n * 2);
        for i in 0..n {
            let s = (amplitude * 32767.0 * (2.0 * PI * hz * i as f64 / f64::from(fs)).sin()) as i16;
            out.push(s);
            if stereo {
                out.push(s);
            }
        }
        out
    }

    #[test]
    fn full_scale_1k_sine_matches_the_bs1770_reference() {
        // BS.1770: a 0 dBFS 997 Hz sine in both channels reads 0 LUFS
        // (-3.01 LUFS in one channel).
        for fs in [44_100, 48_000] {
            let m = measure(&sine(997.0, 1.0, 5.0, fs, true), fs, 2).unwrap();
            assert!(m.lufs.abs() < 0.1, "{fs}: {}", m.lufs);
            assert!((m.peak - 1.0).abs() < 0.01);
            let mono = measure(&sine(997.0, 1.0, 5.0, fs, false), fs, 1).unwrap();
            assert!((mono.lufs + 3.01).abs() < 0.1, "{fs}: {}", mono.lufs);
        }
    }

    #[test]
    fn level_tracks_amplitude_and_silence_is_gated() {
        let m = measure(&sine(997.0, 0.1, 5.0, 48_000, true), 48_000, 2).unwrap();
        assert!((m.lufs + 20.0).abs() < 0.1, "{}", m.lufs);
        assert!(measure(&vec![0; 48_000 * 2 * 3], 48_000, 2).is_none());
        assert!(measure(&sine(997.0, 1.0, 0.2, 48_000, true), 48_000, 2).is_none());
    }

    #[test]
    fn quiet_passages_are_gated_out() {
        // 4 s loud + 4 s at -40 dB below: the quiet part falls under the
        // relative gate, so the result stays near the loud part's level.
        let mut pcm = sine(997.0, 0.5, 4.0, 48_000, true);
        pcm.extend(sine(997.0, 0.005, 4.0, 48_000, true));
        let m = measure(&pcm, 48_000, 2).unwrap();
        assert!((m.lufs + 6.02).abs() < 0.3, "{}", m.lufs);
    }
}
