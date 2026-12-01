import { hexToRgb, hslToHex, rgbToHsl } from './tokens.ts';

/** Cover colours, as Flutter's ArtworkPalette (the subset the theme reads). */
export interface ArtworkPalette {
  /** Most common hue on the cover (or its overall average when it has none). */
  primary: string;
  /** The hue with the most vivid pixels. */
  vibrant: string;
  /** Average of the cover's dark pixels. */
  darkMuted: string;
  /** Average of the cover's light pixels (Flutter cream / lightVibrant): ambient scrim depth. */
  light: string;
}

const BUCKETS = 12;
const CHROMA_MIN = 0.18;

function avgHex(sum: [number, number, number], n: number): string {
  return hslToHex(...rgbToHsl(sum[0] / n, sum[1] / n, sum[2] / n));
}

/** Palette from RGBA pixels (a small downscaled cover); null when nothing opaque. */
export function paletteFromPixels(data: ArrayLike<number>): ArtworkPalette | null {
  const count = new Array<number>(BUCKETS).fill(0);
  const vivid = new Array<number>(BUCKETS).fill(0);
  const sums = Array.from({ length: BUCKETS }, () => [0, 0, 0] as [number, number, number]);
  const all: [number, number, number] = [0, 0, 0];
  const dark: [number, number, number] = [0, 0, 0];
  const bright: [number, number, number] = [0, 0, 0];
  let total = 0;
  let darkN = 0;
  let brightN = 0;
  for (let i = 0; i + 3 < data.length; i += 4) {
    if (data[i + 3] < 128) continue;
    const r = data[i], g = data[i + 1], b = data[i + 2];
    total++;
    all[0] += r; all[1] += g; all[2] += b;
    const [h, s, l] = rgbToHsl(r, g, b);
    if (l < 0.3) {
      darkN++;
      dark[0] += r; dark[1] += g; dark[2] += b;
    } else if (l > 0.6) {
      brightN++;
      bright[0] += r; bright[1] += g; bright[2] += b;
    }
    if (s < CHROMA_MIN || l < 0.08 || l > 0.92) continue;
    const k = Math.min(BUCKETS - 1, Math.floor(h / (360 / BUCKETS)));
    count[k]++;
    vivid[k] += s * (1 - Math.abs(l - 0.5) * 2);
    sums[k][0] += r; sums[k][1] += g; sums[k][2] += b;
  }
  if (!total) return null;
  const average = avgHex(all, total);
  const top = count.indexOf(Math.max(...count));
  const best = vivid.indexOf(Math.max(...vivid));
  // A hue shared by under 5% of the cover is noise, not its colour.
  const chromatic = count[top] >= total * 0.05;
  return {
    primary: chromatic ? avgHex(sums[top], count[top]) : average,
    vibrant: chromatic && count[best] ? avgHex(sums[best], count[best]) : average,
    darkMuted: darkN ? avgHex(dark, darkN) : average,
    light: brightN ? avgHex(bright, brightN) : average,
  };
}

/** Flutter accentFromPalette: a readable accent from the cover, or null for a grey cover. */
export function accentFromPalette(p: ArtworkPalette): string | null {
  for (const c of [p.vibrant, p.primary]) {
    const [h, s, l] = rgbToHsl(...hexToRgb(c));
    if (s < CHROMA_MIN || l < 0.12 || l > 0.9) continue;
    return hslToHex(h, Math.min(0.85, Math.max(0.45, s)), Math.min(0.62, Math.max(0.45, l)));
  }
  return null;
}

/** Flutter themeBaseFromPalette: always a dark base; a grey cover gives graphite, not mud. */
export function themeBaseFromPalette(p: ArtworkPalette): string {
  const pick =
    [p.primary, p.darkMuted, p.vibrant].find((c) => rgbToHsl(...hexToRgb(c))[1] >= CHROMA_MIN) ?? p.primary;
  const [h, s] = rgbToHsl(...hexToRgb(pick));
  return hslToHex(h, Math.min(0.5, s), 0.13);
}
