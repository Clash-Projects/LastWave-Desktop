/**
 * Canvas port of LastWave Desktop's Now Playing ambient (lib/ui/components/ambient.dart:
 * _AuraTextures, _AuraPainter._paintApple / tonal paint, _AmbientMeshPainter).
 *
 * The cover is blurred once into textures; each frame is a handful of rotated drawImage calls
 * at half resolution, with no per-frame filters.
 */

export interface AuraPalette {
  primary: string;
  vibrant: string;
  darkMuted: string;
  /** Light end of the cover (Flutter cream / lightVibrant). */
  light: string;
}

export const AURA_FALLBACK: AuraPalette = {
  primary: '#8A4A28',
  vibrant: '#C45A1A',
  darkMuted: '#3A2418',
  light: '#E0A060',
};

export interface AuraTextures {
  appleBase: HTMLCanvasElement;
  appleSprite: HTMLCanvasElement;
  tonalBase: HTMLCanvasElement;
  tonalSprite: HTMLCanvasElement;
}

/** apple: vivid dark stage. tonal: calm theme-following stage (dark themes). light: static orbs (light themes). */
export type AuraMode = 'apple' | 'tonal' | 'light';

const SIZE = 512;
const BLUR = 96; // heavier than Flutter's 64 so no cover detail survives the upscale
const PAD = BLUR * 2; // 2σ of margin, cropped away, so the blur never fades to transparent at the edges

function makeCanvas(w: number, h = w): HTMLCanvasElement {
  const c = document.createElement('canvas');
  c.width = w;
  c.height = h;
  return c;
}

function withSaturation(src: HTMLCanvasElement, saturation: number): HTMLCanvasElement {
  const out = makeCanvas(SIZE);
  const ctx = out.getContext('2d')!;
  ctx.filter = `saturate(${saturation})`;
  ctx.drawImage(src, 0, 0);
  return out;
}

/** Flutter auraTexturesProvider: saturated sigma-64 blur, plus a radially feathered sprite. */
export function bakeAuraTextures(img: CanvasImageSource): AuraTextures {
  const big = makeCanvas(SIZE + PAD * 2);
  const bctx = big.getContext('2d')!;
  bctx.filter = `saturate(1.5) blur(${BLUR}px)`;
  bctx.drawImage(img, 0, 0, big.width, big.height);

  const base = makeCanvas(SIZE);
  base.getContext('2d')!.drawImage(big, PAD, PAD, SIZE, SIZE, 0, 0, SIZE, SIZE);

  const sprite = makeCanvas(SIZE);
  const sctx = sprite.getContext('2d')!;
  sctx.drawImage(base, 0, 0);
  const g = sctx.createRadialGradient(SIZE / 2, SIZE / 2, 0, SIZE / 2, SIZE / 2, SIZE / 2);
  g.addColorStop(0, 'rgba(255,255,255,1)');
  g.addColorStop(0.42, 'rgba(255,255,255,0.88)');
  g.addColorStop(0.74, 'rgba(255,255,255,0.4)');
  g.addColorStop(1, 'rgba(255,255,255,0)');
  sctx.globalCompositeOperation = 'destination-in';
  sctx.fillStyle = g;
  sctx.fillRect(0, 0, SIZE, SIZE);

  // Flutter applies these saturations per draw; baking them keeps frames filter-free.
  return {
    appleBase: withSaturation(base, 1.15),
    appleSprite: withSaturation(sprite, 1.25),
    tonalBase: withSaturation(base, 0.72),
    tonalSprite: withSaturation(sprite, 0.8),
  };
}

function rgb(hex: string): [number, number, number] {
  const h = hex.replace('#', '');
  return [0, 2, 4].map((i) => parseInt(h.slice(i, i + 2), 16) || 0) as [number, number, number];
}

export function mixHex(a: string, b: string, t: number): string {
  const [ar, ag, ab] = rgb(a);
  const [br, bg, bb] = rgb(b);
  const c = (x: number, y: number) => Math.round(x + (y - x) * t).toString(16).padStart(2, '0');
  return `#${c(ar, br)}${c(ag, bg)}${c(ab, bb)}`;
}

function rgba(hex: string, alpha: number): string {
  const [r, g, b] = rgb(hex);
  return `rgba(${r},${g},${b},${Math.max(0, Math.min(1, alpha))})`;
}

/** Flutter _scrimBoost: 0..1 extra scrim for pale covers (by the light end's luminance). */
export function scrimBoost(lightLuminance: number): number {
  return Math.max(0, Math.min(1, (lightLuminance - 0.45) / 0.35));
}

function drawRotated(
  ctx: CanvasRenderingContext2D,
  img: HTMLCanvasElement,
  cx: number,
  cy: number,
  diameter: number,
  angle: number,
  alpha: number,
) {
  ctx.save();
  ctx.globalAlpha = alpha;
  ctx.translate(cx, cy);
  ctx.rotate(angle);
  ctx.drawImage(img, -diameter / 2, -diameter / 2, diameter, diameter);
  ctx.restore();
}

/** Flutter RadialGradient(center, radius r): r is a fraction of the shortest side. */
function vignette(ctx: CanvasRenderingContext2D, w: number, h: number, radius: number, inner: number, alpha: number) {
  const g = ctx.createRadialGradient(w / 2, h / 2, 0, w / 2, h / 2, radius * Math.min(w, h));
  g.addColorStop(0, 'rgba(0,0,0,0)');
  g.addColorStop(inner, 'rgba(0,0,0,0)');
  g.addColorStop(1, `rgba(0,0,0,${alpha})`);
  ctx.fillStyle = g;
  ctx.fillRect(0, 0, w, h);
}

/** Soft radial glow; Flutter's orbs fall to 48% at 0.46, the tonal bloom to 45% at 0.48. */
function orb(
  ctx: CanvasRenderingContext2D,
  w: number,
  h: number,
  x: number,
  y: number,
  r: number,
  color: string,
  alpha: number,
  mid = 0.46,
  midAlpha = 0.48,
) {
  const g = ctx.createRadialGradient(x, y, 0, x, y, r);
  g.addColorStop(0, rgba(color, alpha));
  g.addColorStop(mid, rgba(color, alpha * midAlpha));
  g.addColorStop(1, rgba(color, 0));
  ctx.fillStyle = g;
  ctx.fillRect(0, 0, w, h);
}

const APPLE_SPRITES: [number, number, number, number][] = [
  [0.18, 0.22, 0.3, 0.0],
  [0.84, 0.28, -0.24, 2.1],
  [0.62, 0.9, 0.18, 4.2],
  [0.3, 0.8, -0.16, 1.3],
];

export function paintAura(
  ctx: CanvasRenderingContext2D,
  w: number,
  h: number,
  phase: number,
  mode: AuraMode,
  palette: AuraPalette,
  textures: AuraTextures | null,
  themeBase: string,
) {
  const maxDim = Math.max(w, h);
  ctx.clearRect(0, 0, w, h);
  // The 512px textures are drawn ~6× up; default (low) smoothing leaves faint grid edges.
  ctx.imageSmoothingEnabled = true;
  ctx.imageSmoothingQuality = 'high';

  if (mode === 'light') {
    // _AmbientMeshPainter: fixed orbs, then a scrim toward the theme background.
    const a = 0.22;
    orb(ctx, w, h, w * 0.24, h * 0.22, maxDim * 0.65, palette.primary, a * 1.1);
    orb(ctx, w, h, w * 0.8, h * 0.32, maxDim * 0.6, palette.vibrant, a * 0.95);
    orb(ctx, w, h, w * 0.28, h * 0.8, maxDim * 0.58, palette.light, a * 0.85);
    orb(ctx, w, h, w * 0.76, h * 0.74, maxDim * 0.7, palette.darkMuted, a * 0.8);
    const s = ctx.createLinearGradient(0, 0, 0, h);
    s.addColorStop(0, 'rgba(255,255,255,0.4)');
    s.addColorStop(1, rgba(themeBase, 0.6));
    ctx.fillStyle = s;
    ctx.fillRect(0, 0, w, h);
    return;
  }

  if (mode === 'apple') {
    ctx.fillStyle = mixHex('#05070B', palette.darkMuted, 0.65);
    ctx.fillRect(0, 0, w, h);
    if (!textures) return;
    drawRotated(ctx, textures.appleBase, w * 0.5, h * 0.5, maxDim * 1.7, phase * 0.08, 0.92);
    for (const [x, y, spin, k] of APPLE_SPRITES) {
      drawRotated(
        ctx,
        textures.appleSprite,
        w * (x + 0.05 * Math.cos(phase * 0.5 + k)),
        h * (y + 0.05 * Math.sin(phase * 0.43 + k)),
        maxDim * 1.05,
        phase * spin + k,
        0.8,
      );
    }
    ctx.fillStyle = 'rgba(0,0,0,0.3)';
    ctx.fillRect(0, 0, w, h);
    vignette(ctx, w, h, 1.05, 0.55, 0.28);
    return;
  }

  // Tonal: one dominant hue, deep and low-contrast, light source upper left, fading down.
  const tint = mixHex(palette.darkMuted, palette.primary, 0.55);
  ctx.fillStyle = mixHex('#05070B', tint, 0.5);
  ctx.fillRect(0, 0, w, h);
  if (textures) {
    drawRotated(ctx, textures.tonalBase, w * 0.5, h * 0.42, maxDim * 2.3, phase * 0.1, 0.62);
    drawRotated(
      ctx,
      textures.tonalSprite,
      w * (0.32 + 0.04 * Math.cos(phase * 0.45)),
      h * (0.36 + 0.04 * Math.sin(phase * 0.4)),
      maxDim * 1.9,
      -phase * 0.2,
      0.38,
    );
  }
  orb(ctx, w, h, w * 0.3, h * 0.3, maxDim * 0.85, palette.primary, 0.22, 0.48, 0.45);
  const lin = ctx.createLinearGradient(0, 0, 0, h);
  lin.addColorStop(0, 'rgba(0,0,0,0)');
  lin.addColorStop(0.38, 'rgba(0,0,0,0)');
  lin.addColorStop(0.72, 'rgba(0,0,0,0.4)');
  lin.addColorStop(1, 'rgba(0,0,0,0.7)');
  ctx.fillStyle = lin;
  ctx.fillRect(0, 0, w, h);
  vignette(ctx, w, h, 1.1, 0.62, 0.3);
}
