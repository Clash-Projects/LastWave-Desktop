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
const FALLBACK_SCALE = 4; // 4× downscale keeps WebKit CPU blur < 2 ms with identical low-frequency output

function makeCanvas(w: number, h = w): HTMLCanvasElement {
  const c = document.createElement('canvas');
  c.width = w;
  c.height = h;
  return c;
}

function supportsCtxFilter(ctx: CanvasRenderingContext2D): boolean {
  return typeof ctx.filter === 'string';
}

/** W3C CSS/SVG feColorMatrix saturate(s) in-place on RGBA bytes. */
function saturatePixels(data: Uint8ClampedArray, s: number) {
  const inv = 1 - s;
  const r0 = 0.213 + 0.787 * s, r1 = 0.715 * inv, r2 = 0.072 * inv;
  const g0 = 0.213 * inv, g1 = 0.715 + 0.285 * s, g2 = 0.072 * inv;
  const b0 = 0.213 * inv, b1 = 0.715 * inv, b2 = 0.072 + 0.928 * s;
  for (let i = 0; i < data.length; i += 4) {
    const r = data[i], g = data[i + 1], b = data[i + 2];
    data[i] = r0 * r + r1 * g + r2 * b;
    data[i + 1] = g0 * r + g1 * g + g2 * b;
    data[i + 2] = b0 * r + b1 * g + b2 * b;
  }
}

function boxBlurH(src: Uint8ClampedArray, dst: Uint8ClampedArray, w: number, h: number, r: number) {
  const inv = 1 / (r * 2 + 1);
  for (let y = 0; y < h; y++) {
    const row = y * w * 4;
    let sr = (r + 1) * src[row];
    let sg = (r + 1) * src[row + 1];
    let sb = (r + 1) * src[row + 2];
    let sa = (r + 1) * src[row + 3];
    for (let k = 1; k <= r; k++) {
      const idx = row + Math.min(k, w - 1) * 4;
      sr += src[idx];
      sg += src[idx + 1];
      sb += src[idx + 2];
      sa += src[idx + 3];
    }
    for (let x = 0; x < w; x++) {
      const out = row + x * 4;
      dst[out] = sr * inv;
      dst[out + 1] = sg * inv;
      dst[out + 2] = sb * inv;
      dst[out + 3] = sa * inv;
      const add = row + Math.min(x + r + 1, w - 1) * 4;
      const sub = row + Math.max(x - r, 0) * 4;
      sr += src[add] - src[sub];
      sg += src[add + 1] - src[sub + 1];
      sb += src[add + 2] - src[sub + 2];
      sa += src[add + 3] - src[sub + 3];
    }
  }
}

function boxBlurV(src: Uint8ClampedArray, dst: Uint8ClampedArray, w: number, h: number, r: number) {
  const inv = 1 / (r * 2 + 1);
  const stride = w * 4;
  for (let x = 0; x < w; x++) {
    const col = x * 4;
    let sr = (r + 1) * src[col];
    let sg = (r + 1) * src[col + 1];
    let sb = (r + 1) * src[col + 2];
    let sa = (r + 1) * src[col + 3];
    for (let k = 1; k <= r; k++) {
      const idx = col + Math.min(k, h - 1) * stride;
      sr += src[idx];
      sg += src[idx + 1];
      sb += src[idx + 2];
      sa += src[idx + 3];
    }
    for (let y = 0; y < h; y++) {
      const out = col + y * stride;
      dst[out] = sr * inv;
      dst[out + 1] = sg * inv;
      dst[out + 2] = sb * inv;
      dst[out + 3] = sa * inv;
      const add = col + Math.min(y + r + 1, h - 1) * stride;
      const sub = col + Math.max(y - r, 0) * stride;
      sr += src[add] - src[sub];
      sg += src[add + 1] - src[sub + 1];
      sb += src[add + 2] - src[sub + 2];
      sa += src[add + 3] - src[sub + 3];
    }
  }
}

/** 3-pass sliding-window box blur approximating a Gaussian of stdDev `sigma`. */
function gaussianBlurPixels(data: Uint8ClampedArray, w: number, h: number, sigma: number) {
  const n = 3;
  const wIdeal = Math.sqrt((12 * sigma * sigma) / n + 1);
  let wl = Math.floor(wIdeal);
  if (wl % 2 === 0) wl--;
  const wu = wl + 2;
  const m = Math.round((12 * sigma * sigma - n * wl * wl - 4 * n * wl - 3 * n) / (-4 * wl - 4));
  const tmp = new Uint8ClampedArray(data.length);
  for (let i = 0; i < n; i++) {
    const r = ((i < m ? wl : wu) - 1) >> 1;
    if (r <= 0) continue;
    boxBlurH(data, tmp, w, h, r);
    boxBlurV(tmp, data, w, h, r);
  }
}

/** Tainted-canvas fallback: multi-step downscale/upscale via drawImage when CORS blocks getImageData. */
function drawDownscaleBlur(img: CanvasImageSource, dst: HTMLCanvasElement) {
  const steps = [64, 16, 8, 32, 128];
  let cur: CanvasImageSource = img;
  for (const s of steps) {
    const c = makeCanvas(s);
    const ctx = c.getContext('2d')!;
    ctx.imageSmoothingEnabled = true;
    ctx.drawImage(cur, 0, 0, s, s);
    cur = c;
  }
  const dctx = dst.getContext('2d')!;
  dctx.imageSmoothingEnabled = true;
  dctx.drawImage(cur, 0, 0, dst.width, dst.height);
}

function withSaturation(src: HTMLCanvasElement, saturation: number): HTMLCanvasElement {
  const out = makeCanvas(SIZE);
  const ctx = out.getContext('2d')!;
  if (supportsCtxFilter(ctx)) {
    ctx.filter = `saturate(${saturation})`;
    ctx.drawImage(src, 0, 0);
    return out;
  }
  ctx.drawImage(src, 0, 0);
  try {
    const imgData = ctx.getImageData(0, 0, SIZE, SIZE);
    saturatePixels(imgData.data, saturation);
    ctx.putImageData(imgData, 0, 0);
  } catch {
    // Tainted canvas: keep unsaturated blurred texture.
  }
  return out;
}

/** Crops `pad = 2 * blur` around `img` so blur fringes never darken canvas edges. */
function bakeBlurredCanvas(
  img: CanvasImageSource,
  size: number,
  blur: number,
  fallbackScale: number,
  preSaturation = 1,
): HTMLCanvasElement {
  const base = makeCanvas(size);
  const baseCtx = base.getContext('2d')!;
  const pad = blur * 2;

  if (supportsCtxFilter(baseCtx)) {
    const big = makeCanvas(size + pad * 2);
    const bctx = big.getContext('2d')!;
    bctx.filter = preSaturation === 1 ? `blur(${blur}px)` : `saturate(${preSaturation}) blur(${blur}px)`;
    bctx.drawImage(img, 0, 0, big.width, big.height);
    baseCtx.drawImage(big, pad, pad, size, size, 0, 0, size, size);
    return base;
  }

  // WebKit (WKWebView / WebKitGTK) ignores ctx.filter; bake via downscaled ImageData blur.
  const smallSize = Math.max(16, Math.round((size + pad * 2) / fallbackScale));
  const smallPad = Math.round(pad / fallbackScale);
  const smallCrop = Math.max(1, smallSize - smallPad * 2);
  const small = makeCanvas(smallSize);
  const sctx = small.getContext('2d')!;
  sctx.imageSmoothingEnabled = true;
  sctx.drawImage(img, 0, 0, smallSize, smallSize);
  try {
    const imgData = sctx.getImageData(0, 0, smallSize, smallSize);
    if (preSaturation !== 1) saturatePixels(imgData.data, preSaturation);
    gaussianBlurPixels(imgData.data, smallSize, smallSize, blur / fallbackScale);
    sctx.putImageData(imgData, 0, 0);
    baseCtx.imageSmoothingEnabled = true;
    baseCtx.drawImage(small, smallPad, smallPad, smallCrop, smallCrop, 0, 0, size, size);
  } catch {
    drawDownscaleBlur(img, base);
  }
  return base;
}

/** Flutter auraTexturesProvider: saturated sigma-64 blur, plus a radially feathered sprite. */
export function bakeAuraTextures(img: CanvasImageSource): AuraTextures {
  const base = bakeBlurredCanvas(img, SIZE, BLUR, FALLBACK_SCALE, 1.5);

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

let cachedNoiseTile: HTMLCanvasElement | null = null;
function getNoiseTile(): HTMLCanvasElement {
  if (cachedNoiseTile) return cachedNoiseTile;
  const tile = makeCanvas(128);
  const tctx = tile.getContext('2d')!;
  const imgData = tctx.createImageData(128, 128);
  const d = imgData.data;
  let seed = 0x9e3779b9;
  for (let i = 0; i < d.length; i += 4) {
    seed ^= seed << 13;
    seed ^= seed >>> 17;
    seed ^= seed << 5;
    const v = seed & 255;
    d[i] = v;
    d[i + 1] = v;
    d[i + 2] = v;
    d[i + 3] = 255;
  }
  tctx.putImageData(imgData, 0, 0);
  cachedNoiseTile = tile;
  return tile;
}

export interface GlassPaintOptions {
  coverTex: HTMLCanvasElement | null;
  light: boolean;
  saturation: number;
  dim: number;
  tint: number;
  sheen: number;
  veil: string;
  glow: string;
}

/** Bakes a padded blurred square cover texture once per track for GlassStage. */
export function bakeGlassCover(img: CanvasImageSource): HTMLCanvasElement {
  return bakeBlurredCanvas(img, 256, 40, 2, 1);
}

/** Paints the full GlassStage backdrop (cover wash, veil, shade, sheen, dither) into one 2D canvas. */
export function paintGlassStage(
  ctx: CanvasRenderingContext2D,
  w: number,
  h: number,
  opts: GlassPaintOptions,
) {
  ctx.clearRect(0, 0, w, h);
  ctx.imageSmoothingEnabled = true;
  ctx.imageSmoothingQuality = 'high';
  ctx.fillStyle = opts.veil;
  ctx.fillRect(0, 0, w, h);

  if (opts.coverTex) {
    const scale = Math.max(w / opts.coverTex.width, h / opts.coverTex.height) * 1.6;
    const dw = opts.coverTex.width * scale;
    const dh = opts.coverTex.height * scale;
    const dx = (w - dw) / 2;
    const dy = (h - dh) / 2;
    ctx.save();
    const hasFilter = supportsCtxFilter(ctx);
    if (hasFilter) {
      ctx.filter = `saturate(${opts.saturation}) brightness(${opts.dim})`;
    }
    ctx.drawImage(opts.coverTex, dx, dy, dw, dh);
    ctx.restore();
    if (!hasFilter && opts.dim < 1) {
      ctx.fillStyle = `rgba(0,0,0,${Math.max(0, Math.min(1, 1 - opts.dim))})`;
      ctx.fillRect(0, 0, w, h);
    }

    if (opts.tint > 0) {
      ctx.save();
      ctx.globalAlpha = opts.tint;
      ctx.fillStyle = opts.veil;
      ctx.fillRect(0, 0, w, h);
      ctx.restore();
    }
  } else {
    const g = ctx.createLinearGradient(0, 0, 0, h);
    g.addColorStop(0, opts.veil.startsWith('#') && opts.glow.startsWith('#') ? mixHex(opts.veil, opts.glow, 0.78) : opts.glow);
    g.addColorStop(1, opts.veil);
    ctx.fillStyle = g;
    ctx.fillRect(0, 0, w, h);
  }

  if (!opts.light) {
    const lin = ctx.createLinearGradient(0, 0, 0, h);
    lin.addColorStop(0, 'rgba(0,0,0,0.06)');
    lin.addColorStop(1, 'rgba(0,0,0,0.4)');
    ctx.fillStyle = lin;
    ctx.fillRect(0, 0, w, h);

    const rad = ctx.createRadialGradient(w / 2, h / 2, 0, w / 2, h / 2, Math.hypot(w / 2, h / 2) * 1.34);
    rad.addColorStop(0, 'rgba(0,0,0,0)');
    rad.addColorStop(0.35, 'rgba(0,0,0,0)');
    rad.addColorStop(1, 'rgba(0,0,0,0.18)');
    ctx.fillStyle = rad;
    ctx.fillRect(0, 0, w, h);
  }

  if (opts.sheen > 0) {
    const sheenG = ctx.createLinearGradient(0, 0, w, h);
    sheenG.addColorStop(0, `rgba(255,255,255,${opts.sheen})`);
    sheenG.addColorStop(0.15, `rgba(255,255,255,${opts.sheen * 0.5625})`);
    sheenG.addColorStop(0.3, `rgba(255,255,255,${opts.sheen * 0.25})`);
    sheenG.addColorStop(0.45, `rgba(255,255,255,${opts.sheen * 0.0625})`);
    sheenG.addColorStop(0.6, 'rgba(255,255,255,0)');
    ctx.fillStyle = sheenG;
    ctx.fillRect(0, 0, w, h);
  }

  const pat = ctx.createPattern(getNoiseTile(), 'repeat');
  if (pat) {
    ctx.save();
    ctx.globalAlpha = 0.035;
    ctx.globalCompositeOperation = 'overlay';
    ctx.fillStyle = pat;
    ctx.fillRect(0, 0, w, h);
    ctx.restore();
  }
}
