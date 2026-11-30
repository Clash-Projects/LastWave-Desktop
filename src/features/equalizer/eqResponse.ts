// Frequency response for the EQ graph. Mirrors src-tauri/src/audio/eq_dsp.rs:
// AutoEq filters use the exact RBJ curves, the graphic EQ is the slider
// curve the backend fits its bands to.
import type { ParametricEq, PeqFilter } from '$src/state/features.svelte';

const FS = 48_000;

function biquadDb(b: number[], a: number[], f: number): number {
  const w = (2 * Math.PI * f) / FS;
  const [c1, s1, c2, s2] = [Math.cos(w), Math.sin(w), Math.cos(2 * w), Math.sin(2 * w)];
  const nr = b[0] + b[1] * c1 + b[2] * c2;
  const ni = -(b[1] * s1 + b[2] * s2);
  const dr = a[0] + a[1] * c1 + a[2] * c2;
  const di = -(a[1] * s1 + a[2] * s2);
  return 10 * Math.log10((nr * nr + ni * ni) / (dr * dr + di * di));
}

function filterDb(p: PeqFilter, f: number): number {
  if (Math.abs(p.gainDb) < 1e-9) return 0;
  const A = 10 ** (p.gainDb / 40);
  const w0 = (2 * Math.PI * p.freqHz) / FS;
  const c = Math.cos(w0);
  const alpha = Math.sin(w0) / (2 * p.q);
  if (p.kind === 'peaking') {
    return biquadDb([1 + alpha * A, -2 * c, 1 - alpha * A], [1 + alpha / A, -2 * c, 1 - alpha / A], f);
  }
  const s = 2 * Math.sqrt(A) * alpha;
  const [ap, am] = [A + 1, A - 1];
  return p.kind === 'lowShelf'
    ? biquadDb(
        [A * (ap - am * c + s), 2 * A * (am - ap * c), A * (ap - am * c - s)],
        [ap + am * c + s, -2 * (am + ap * c), ap + am * c - s],
        f
      )
    : biquadDb(
        [A * (ap + am * c + s), -2 * A * (am + ap * c), A * (ap + am * c - s)],
        [ap - am * c + s, 2 * (am - ap * c), ap - am * c - s],
        f
      );
}

/** Slider curve: linear in dB between band centres on a log-frequency axis. */
export function sliderDb(gains: number[], freqs: readonly number[], f: number): number {
  const n = Math.min(gains.length, freqs.length);
  if (n === 0) return 0;
  if (f <= freqs[0]) return gains[0];
  if (f >= freqs[n - 1]) return gains[n - 1];
  let i = 0;
  while (i < n - 2 && f > freqs[i + 1]) i++;
  const t = (Math.log2(f) - Math.log2(freqs[i])) / (Math.log2(freqs[i + 1]) - Math.log2(freqs[i]));
  return gains[i] + t * (gains[i + 1] - gains[i]);
}

export function autoEqDb(peq: ParametricEq | null, f: number): number {
  if (!peq) return 0;
  return peq.filters.reduce((sum, p) => sum + filterDb(p, f), 0);
}

/** Log-spaced frequencies from 20 Hz to 20 kHz. */
export function logFrequencies(points: number): number[] {
  return Array.from({ length: points }, (_, i) => 20 * 1000 ** (i / (points - 1)));
}

/** Position 0..1 of `f` on the 20 Hz - 20 kHz log axis. */
export function logX(f: number): number {
  return Math.log10(f / 20) / 3;
}
