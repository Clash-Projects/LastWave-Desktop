import { isJoinedScript, isRtlText } from '$src/features/lyrics/lyricAdapter';
import { onAccentFor, withAlpha } from '$src/ui/theme/tokens';
import { cropRect, sungChars, type CardLine, type CardWord, type Crop } from './shareClip';

export const RATIOS = [
  { id: 'story', label: '9:16', w: 1080, h: 1920 },
  { id: 'portrait', label: '4:5', w: 1080, h: 1350 },
  { id: 'square', label: '1:1', w: 1080, h: 1080 },
  { id: 'wide', label: '16:9', w: 1920, h: 1080 },
] as const;

export const LAYOUTS = [
  { id: 'classic', label: 'Classic' },
  { id: 'spotlight', label: 'Spotlight' },
  { id: 'glass', label: 'Glass' },
  { id: 'player', label: 'Player' },
  { id: 'poster', label: 'Poster' },
  { id: 'vinyl', label: 'Vinyl' },
  { id: 'polaroid', label: 'Polaroid' },
  { id: 'quote', label: 'Quote' },
] as const;

/** The bars of the app icon (src-tauri/icons/icon.png), measured in its pixels: x, y, height. */
const LOGO = {
  w: 176,
  h: 193,
  bar: 34,
  bars: [
    [0, 51, 95],
    [48, 0, 193],
    [95, 19, 157],
    [142, 51, 95],
  ],
} as const;

export const BACKGROUNDS = [
  { id: 'canvas', label: 'Canvas' },
  { id: 'cover', label: 'Cover' },
  { id: 'aurora', label: 'Aurora' },
  { id: 'gradient', label: 'Gradient' },
  { id: 'image', label: 'Your image' },
] as const;

export const KARAOKE_STYLES = [
  { id: 'fill', label: 'Fill' },
  { id: 'glow', label: 'Glow' },
  { id: 'pop', label: 'Pop' },
  { id: 'box', label: 'Box' },
  { id: 'reveal', label: 'Reveal' },
] as const;

export const FONTS = [
  { id: 'app', label: 'LastWave', stack: '"Segoe UI Variable Display", "Segoe UI", system-ui, -apple-system, sans-serif', weight: 700 },
  { id: 'grotesk', label: 'Grotesk', stack: '"Space Grotesk", sans-serif', weight: 700 },
  { id: 'rounded', label: 'Rounded', stack: 'ui-rounded, "SF Pro Rounded", "Arial Rounded MT Bold", Nunito, "Trebuchet MS", sans-serif', weight: 700 },
  { id: 'serif', label: 'Serif', stack: '"New York", Georgia, "Noto Serif", serif', weight: 700 },
  { id: 'impact', label: 'Impact', stack: 'Impact, Haettenschweiler, "Arial Narrow Bold", sans-serif', weight: 400 },
  { id: 'mono', label: 'Mono', stack: '"Cascadia Code", Consolas, "SF Mono", Menlo, monospace', weight: 600 },
  { id: 'script', label: 'Handwritten', stack: '"Segoe Script", "Ink Free", "Bradley Hand", "Comic Sans MS", cursive', weight: 700 },
] as const;

type Id<T extends ReadonlyArray<{ id: string }>> = T[number]['id'];

export interface CardStyle {
  ratio: Id<typeof RATIOS>;
  layout: Id<typeof LAYOUTS>;
  background: Id<typeof BACKGROUNDS>;
  /** Gradient ends. */
  from: string;
  to: string;
  /** 0-100. */
  blur: number;
  dim: number;
  grain: boolean;
  font: Id<typeof FONTS>;
  /** Percent of the layout's own text size. */
  textScale: number;
  align: 'left' | 'center' | 'right';
  uppercase: boolean;
  textColor: string;
  highlight: string;
  karaoke: Id<typeof KARAOKE_STYLES>;
  sub: 'none' | 'romanized' | 'translation';
  showCover: boolean;
  showTitle: boolean;
  watermark: boolean;
}

export interface CardSong {
  title: string;
  artist: string;
  durationMs: number;
  cover: HTMLImageElement | null;
  /** The user's own picture and the part of it to show. */
  image: { source: HTMLCanvasElement; crop: Crop } | null;
  /** Four colours from the cover, most vivid first. */
  palette: string[];
}

interface Box {
  x: number;
  y: number;
  w: number;
  h: number;
}

interface Frame {
  lyric: Box;
  lyricSize: number;
  middle: boolean;
  cover?: { x: number; y: number; size: number; shape: 'round' | 'disc' | 'polaroid' };
  title?: { x: number; y: number; w: number; size: number; align: CanvasTextAlign };
  panel?: Box;
  progress?: Box;
  quote?: { x: number; y: number };
}

interface PlacedWord {
  word: CardWord;
  text: string;
  x: number;
  w: number;
}

interface Block {
  line: CardLine;
  /** From the top of the first line; rows count from the top of their own block. */
  y: number;
  h: number;
  rtl: boolean;
  /** Fixed point of the line when it grows. */
  anchorX: number;
  rows: Array<{ y: number; words: PlacedWord[] }>;
  sub: Array<{ y: number; text: string }>;
}

const UNSUNG = 0.4;
const PAST = 0.6;

const clamp = (v: number, lo = 0, hi = 1) => Math.max(lo, Math.min(hi, v));
const ramp = (t: number, a: number, b: number) => {
  const p = clamp((t - a) / (b - a));
  return p * p * (3 - 2 * p);
};
const pick = <T extends { id: string }>(list: readonly T[], id: string): T => list.find((x) => x.id === id) ?? list[0];

// Draws are synchronous and overwrite these completely, so every renderer can share them.
const scratch: HTMLCanvasElement[] = [];
function scratchCanvas(i: number, w: number, h: number): CanvasRenderingContext2D {
  const c = (scratch[i] ??= document.createElement('canvas'));
  if (c.width !== w) c.width = w;
  if (c.height !== h) c.height = h;
  const ctx = c.getContext('2d')!;
  ctx.globalCompositeOperation = 'copy';
  return ctx;
}

let grainTile: HTMLCanvasElement | null = null;
function grain(): HTMLCanvasElement {
  if (grainTile) return grainTile;
  const c = document.createElement('canvas');
  c.width = c.height = 256;
  const ctx = c.getContext('2d')!;
  const img = ctx.createImageData(256, 256);
  for (let i = 0; i < img.data.length; i += 4) {
    img.data[i] = img.data[i + 1] = img.data[i + 2] = Math.random() * 255;
    img.data[i + 3] = 34;
  }
  ctx.putImageData(img, 0, 0);
  return (grainTile = c);
}

function sourceSize(src: CanvasImageSource): [number, number] {
  if (src instanceof HTMLVideoElement) return [src.videoWidth, src.videoHeight];
  if (src instanceof HTMLImageElement) return [src.naturalWidth, src.naturalHeight];
  const c = src as HTMLCanvasElement | OffscreenCanvas;
  return [c.width, c.height];
}

function drawFilling(ctx: CanvasRenderingContext2D, src: CanvasImageSource, w: number, h: number, zoom: number | Crop) {
  const [sw, sh] = sourceSize(src);
  if (!sw || !sh) return;
  if (typeof zoom !== 'number') {
    const r = cropRect(sw, sh, w / h, zoom);
    ctx.drawImage(src, r.x, r.y, r.w, r.h, 0, 0, w, h);
    return;
  }
  const k = Math.max(w / sw, h / sh) * zoom;
  ctx.drawImage(src, (w - sw * k) / 2, (h - sh * k) / 2, sw * k, sh * k);
}

/** Cuts `text` to `maxW`, ending in an ellipsis when something was lost. */
function fitText(ctx: CanvasRenderingContext2D, text: string, maxW: number): string {
  if (ctx.measureText(text).width <= maxW) return text;
  const chars = Array.from(text);
  while (chars.length > 1 && ctx.measureText(`${chars.join('').trimEnd()}…`).width > maxW) chars.pop();
  return `${chars.join('').trimEnd()}…`;
}

function wrapText(ctx: CanvasRenderingContext2D, text: string, maxW: number, maxRows: number): string[] {
  const rows: string[] = [];
  let rest = text.split(/\s+/).filter(Boolean);
  while (rest.length && rows.length < maxRows - 1) {
    let n = 1;
    while (n < rest.length && ctx.measureText(rest.slice(0, n + 1).join(' ')).width <= maxW) n++;
    rows.push(fitText(ctx, rest.slice(0, n).join(' '), maxW));
    rest = rest.slice(n);
  }
  if (rest.length) rows.push(fitText(ctx, rest.join(' '), maxW));
  return rows;
}

function clock(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
}

/** Where everything goes, in design pixels (the short side is always 1080). */
function frameFor(style: CardStyle, W: number, H: number): Frame {
  const P = 84;
  const story = style.ratio === 'story';
  const wide = W > H;
  // Phones cover the ends of a story with their own buttons.
  const top = story ? 190 : P;
  const bottom = H - (story ? 230 : P + 16);
  const inner = W - 2 * P;
  const { showCover, showTitle } = style;
  const header = (x: number, y: number, w: number, size: number) => ({
    cover: showCover ? { x, y, size, shape: 'round' as const } : undefined,
    title: showTitle
      ? {
          x: showCover ? x + size + size * 0.18 : x,
          y: y + size * 0.16,
          w: showCover ? w - size * 1.18 : w,
          size: size * 0.24,
          align: 'left' as const,
        }
      : undefined,
    used: showCover ? size : showTitle ? size * 0.7 : 0,
  });

  switch (style.layout) {
    case 'spotlight': {
      const foot = showTitle ? 130 : 0;
      return {
        lyric: { x: P, y: top, w: inner, h: bottom - top - foot },
        lyricSize: 104,
        middle: true,
        title: showTitle ? { x: W / 2, y: bottom - 90, w: inner, size: 38, align: 'center' } : undefined,
      };
    }
    case 'glass': {
      const panel = { x: P - 24, y: top, w: inner + 48, h: bottom - top };
      const pad = 56;
      const head = header(panel.x + pad, panel.y + pad, panel.w - 2 * pad, 150);
      const y = panel.y + pad + (head.used ? head.used + 48 : 0);
      return {
        ...head,
        panel,
        lyric: { x: panel.x + pad, y, w: panel.w - 2 * pad, h: panel.y + panel.h - pad - y },
        lyricSize: 62,
        middle: true,
      };
    }
    case 'player': {
      const bar = 60;
      const head = header(P, bottom - bar - 170, inner, 150);
      const end = bottom - bar - (head.used ? 170 : 0) - 50;
      return {
        ...head,
        progress: { x: P, y: bottom - 34, w: inner, h: 10 },
        lyric: { x: P, y: top, w: inner, h: end - top },
        lyricSize: 78,
        middle: true,
      };
    }
    case 'poster':
    case 'vinyl':
    case 'polaroid': {
      const shape = style.layout === 'vinyl' ? 'disc' : style.layout === 'polaroid' ? 'polaroid' : 'round';
      const captioned = shape === 'polaroid' && showCover;
      if (wide) {
        const size = showCover ? 720 : 0;
        const x = showCover ? P + size + 110 : P;
        const titleH = showTitle && !captioned ? 150 : 0;
        return {
          cover: showCover ? { x: P + 10, y: (H - size) / 2, size, shape } : undefined,
          title: titleH ? { x, y: top + 20, w: W - P - x, size: 50, align: 'left' } : undefined,
          lyric: { x, y: top + 20 + titleH, w: W - P - x, h: bottom - top - 20 - titleH },
          lyricSize: 68,
          middle: true,
        };
      }
      const size = showCover ? Math.round(H * (story ? 0.36 : 0.34)) : 0;
      const titleY = top + size + (size ? 44 : 0);
      const titleH = showTitle && !captioned ? 150 : 0;
      const y = titleY + (captioned ? 34 : titleH);
      return {
        cover: showCover ? { x: (W - size) / 2, y: top, size, shape } : undefined,
        title: titleH ? { x: W / 2, y: titleY, w: inner, size: 48, align: 'center' } : undefined,
        lyric: { x: P, y, w: inner, h: bottom - y },
        lyricSize: 64,
        middle: story,
      };
    }
    case 'quote': {
      const foot = showTitle ? 150 : 0;
      return {
        quote: { x: P - 8, y: top },
        lyric: { x: P, y: top + 170, w: inner, h: bottom - top - 170 - foot },
        lyricSize: 84,
        middle: false,
        title: showTitle ? { x: P, y: bottom - 100, w: inner, size: 40, align: 'left' } : undefined,
      };
    }
    default: {
      const head = header(P, top, inner, 200);
      const y = top + (head.used ? head.used + 64 : 0);
      return { ...head, lyric: { x: P, y, w: inner, h: bottom - y }, lyricSize: 68, middle: story };
    }
  }
}

/** Draws one card. The preview, the image and every frame of a clip all go through `draw`. */
export class CardRenderer {
  readonly width: number;
  readonly height: number;
  private frame: Frame;
  private blocks: Block[] = [];
  private size = 0;
  private total = 0;
  private family: string;
  private weight: number;

  constructor(
    private song: CardSong,
    private style: CardStyle,
    lines: CardLine[],
    /** Karaoke clip: long selections scroll instead of shrinking until they fit. */
    private motion: boolean
  ) {
    const ratio = pick(RATIOS, style.ratio);
    this.width = ratio.w;
    this.height = ratio.h;
    this.frame = frameFor(style, ratio.w, ratio.h);
    const font = pick(FONTS, style.font);
    this.family = font.stack;
    this.weight = font.weight;

    const ctx = scratchCanvas(0, 16, 16);
    const wanted = (this.frame.lyricSize * style.textScale) / 100;
    const smallest = wanted * (motion ? 0.72 : 0.36);
    for (let size = wanted; ; size = Math.max(smallest, size * 0.94)) {
      this.place(ctx, lines, size);
      if (this.total <= this.frame.lyric.h || size <= smallest) break;
    }
  }

  private font(size: number, weight = this.weight) {
    return `${weight} ${size.toFixed(2)}px ${this.family}`;
  }

  private place(ctx: CanvasRenderingContext2D, lines: CardLine[], wantedSize: number) {
    const box = this.frame.lyric;
    const { style } = this;
    const shown = (w: CardWord) => (style.uppercase ? w.text.toLocaleUpperCase() : w.text);
    ctx.font = this.font(wantedSize);
    const widest = Math.max(1, ...lines.flatMap((l) => l.words.map((w) => ctx.measureText(shown(w)).width)));
    const size = wantedSize * Math.min(1, box.w / widest);
    ctx.font = this.font(size);
    const space = ctx.measureText(' ').width;
    const subSize = size * 0.5;

    let y = 0;
    this.blocks = lines.map((line) => {
      const plain = line.words.map((w) => w.text).join(' ');
      const rtl = isRtlText(plain);
      const rowH = size * (isJoinedScript(plain) ? 1.5 : 1.26);
      const align = rtl && style.align !== 'center' ? (style.align === 'left' ? 'right' : 'left') : style.align;
      const at = align === 'center' ? 0.5 : align === 'right' ? 1 : 0;
      const top = y;

      const rows: Array<{ items: PlacedWord[]; w: number }> = [];
      let gap = 0;
      for (const word of line.words) {
        const text = shown(word);
        const w = ctx.measureText(text).width;
        const row = rows[rows.length - 1];
        if (row && row.w + gap + w <= box.w + 0.5) {
          row.items.push({ word, text, x: row.w + gap, w });
          row.w += gap + w;
        } else {
          rows.push({ items: [{ word, text, x: 0, w }], w });
        }
        gap = word.spaceAfter ? space : 0;
      }
      const placed = rows.map((row) => {
        const left = box.x + (box.w - row.w) * at;
        const words = row.items.map((it) => ({ ...it, x: left + (rtl ? row.w - it.x - it.w : it.x) }));
        const rowY = y - top;
        y += rowH;
        return { y: rowY, words };
      });

      const subText = style.sub === 'none' ? '' : (line[style.sub] ?? '');
      let sub: Block['sub'] = [];
      if (subText) {
        ctx.font = this.font(subSize, 500);
        sub = wrapText(ctx, subText, box.w, 3).map((text) => {
          const rowY = y - top;
          y += subSize * 1.35;
          return { y: rowY, text };
        });
        ctx.font = this.font(size);
      }
      const h = y - top;
      y += size * 0.5;
      return { line, y: top, h, rtl, anchorX: box.x + box.w * at, rows: placed, sub };
    });
    this.size = size;
    this.total = Math.max(0, y - size * 0.5);
  }

  /**
   * `tMs` is the lyric time; null draws the still image, every word lit. `backdrop` is the
   * current Canvas frame, if there is one.
   */
  draw(ctx: CanvasRenderingContext2D, tMs: number | null, backdrop: CanvasImageSource | null, songMs: number) {
    const k = ctx.canvas.width / this.width;
    ctx.setTransform(k, 0, 0, k, 0, 0);
    ctx.globalAlpha = 1;
    ctx.imageSmoothingQuality = 'high';
    this.drawBackground(ctx, k, songMs, backdrop);
    const { frame } = this;
    if (frame.panel) this.drawPanel(ctx, k, frame.panel);
    if (this.style.background !== 'aurora' && this.style.background !== 'gradient') {
      ctx.shadowColor = 'rgba(0,0,0,0.4)';
      ctx.shadowBlur = 22 * k; // shadows ignore the transform
    }
    if (frame.quote) {
      ctx.fillStyle = this.style.highlight;
      ctx.font = `700 320px Georgia, serif`;
      ctx.textAlign = 'left';
      ctx.textBaseline = 'alphabetic';
      ctx.fillText('“', frame.quote.x, frame.quote.y + 245);
    }
    this.drawTitle(ctx);
    if (frame.progress) this.drawProgress(ctx, frame.progress, songMs);
    this.drawLyrics(ctx, k, tMs);
    ctx.shadowColor = 'transparent';
    ctx.shadowBlur = 0;
    if (frame.cover) this.drawCover(ctx, k, frame.cover, tMs === null ? null : songMs);
    if (this.style.watermark) this.drawMark(ctx);
  }

  /** The four logo bars, then the name, centred together. */
  private drawMark(ctx: CanvasRenderingContext2D) {
    const size = 26;
    const barsH = 32;
    const gap = 11;
    ctx.font = this.font(size, 600);
    ctx.textAlign = 'left';
    ctx.textBaseline = 'alphabetic';
    ctx.fillStyle = withAlpha(this.style.textColor, 0.7);
    const s = barsH / LOGO.h;
    const barsW = LOGO.w * s;
    const left = (this.width - barsW - gap - ctx.measureText('LastWave').width) / 2;
    const baseline = this.height - (this.style.ratio === 'story' ? 150 : 40);
    const top = baseline - size * 0.35 - barsH / 2; // level with the middle of the capitals
    ctx.beginPath();
    for (const [x, y, h] of LOGO.bars) ctx.roundRect(left + x * s, top + y * s, LOGO.bar * s, h * s, (LOGO.bar * s) / 2);
    ctx.fill();
    ctx.fillText('LastWave', left + barsW + gap, baseline);
  }

  private drawBackground(ctx: CanvasRenderingContext2D, k: number, songMs: number, backdrop: CanvasImageSource | null) {
    const { width: W, height: H, style, song } = this;
    const own = style.background === 'image' ? song.image : null;
    const pictured = style.background !== 'aurora' && style.background !== 'gradient';
    const src = pictured ? (own?.source ?? (style.background === 'canvas' ? backdrop : null) ?? song.cover) : null;
    const [srcW] = src ? sourceSize(src) : [0];
    if (src && srcW) {
      ctx.fillStyle = '#000';
      ctx.fillRect(0, 0, W, H);
      // A still cover drifts slowly so a clip is never frozen behind the words.
      const zoom = src === backdrop ? 1 : 1.08 + 0.06 * Math.sin(songMs / 7000);
      this.drawBlurred(ctx, k, src, own?.crop ?? zoom);
    } else if (style.background === 'gradient') {
      const g = ctx.createLinearGradient(0, 0, W, H);
      g.addColorStop(0, style.from);
      g.addColorStop(1, style.to);
      ctx.fillStyle = g;
      ctx.fillRect(0, 0, W, H);
    } else {
      this.drawAurora(ctx, songMs);
    }
    if (style.dim > 0) {
      ctx.fillStyle = `rgba(0,0,0,${(style.dim / 100) * 0.9})`;
      ctx.fillRect(0, 0, W, H);
    }
    if (style.grain) {
      const pattern = ctx.createPattern(grain(), 'repeat');
      if (pattern) {
        const step = Math.floor(songMs / 80);
        ctx.save();
        ctx.translate(-((step * 97) % 256), -((step * 57) % 256));
        ctx.fillStyle = pattern;
        ctx.fillRect(0, 0, W + 256, H + 256);
        ctx.restore();
      }
    }
  }

  /** Blur by shrinking and growing in small steps: unlike `ctx.filter`, every webview has it. */
  private drawBlurred(ctx: CanvasRenderingContext2D, k: number, src: CanvasImageSource, zoom: number | Crop, amount = this.style.blur) {
    const { width: W, height: H } = this;
    const depth = 6 * Math.pow(amount / 100, 0.8);
    const steps = Math.ceil(depth);
    if (steps === 0) {
      drawFilling(ctx, src, W, H, zoom);
      return;
    }
    const factor = Math.pow(2, depth / steps);
    const dims = Array.from({ length: steps }, (_, i) => {
      const s = k / Math.pow(factor, i + 1);
      return [Math.max(2, Math.round(W * s)), Math.max(2, Math.round(H * s))] as const;
    });
    drawFilling(scratchCanvas(0, ...dims[0]), src, dims[0][0], dims[0][1], zoom);
    for (let i = 1; i < steps; i++) scratchCanvas(i, ...dims[i]).drawImage(scratch[i - 1], 0, 0, ...dims[i]);
    for (let i = steps - 1; i > 0; i--) scratchCanvas(i - 1, ...dims[i - 1]).drawImage(scratch[i], 0, 0, ...dims[i - 1]);
    ctx.drawImage(scratch[0], 0, 0, W, H);
  }

  private drawAurora(ctx: CanvasRenderingContext2D, songMs: number) {
    const { width: W, height: H } = this;
    const colors = this.song.palette;
    ctx.fillStyle = '#0b0b10';
    ctx.fillRect(0, 0, W, H);
    const t = songMs / 1000;
    const r = Math.max(W, H) * 0.62;
    colors.forEach((color, i) => {
      const x = W * (0.5 + 0.42 * Math.sin(t * (0.21 + i * 0.05) + i * 1.9));
      const y = H * (0.5 + 0.42 * Math.cos(t * (0.17 + i * 0.04) + i * 2.3));
      const g = ctx.createRadialGradient(x, y, 0, x, y, r);
      g.addColorStop(0, withAlpha(color, 0.75));
      g.addColorStop(1, withAlpha(color, 0));
      ctx.fillStyle = g;
      ctx.fillRect(0, 0, W, H);
    });
  }

  private drawPanel(ctx: CanvasRenderingContext2D, k: number, box: Box) {
    ctx.save();
    ctx.beginPath();
    ctx.roundRect(box.x, box.y, box.w, box.h, 56);
    ctx.clip();
    // Frosted glass: what is behind the panel, blurred again.
    const [w, h] = [Math.max(2, Math.round((this.width * k) / 4)), Math.max(2, Math.round((this.height * k) / 4))];
    const behind = scratchCanvas(6, w, h); // drawBlurred uses 0-5
    behind.drawImage(ctx.canvas, 0, 0, w, h);
    this.drawBlurred(ctx, k, behind.canvas, 1, 55);
    const dark = onAccentFor(this.style.textColor) === '#000000';
    ctx.fillStyle = dark ? 'rgba(20,20,28,0.32)' : 'rgba(255,255,255,0.5)';
    ctx.fillRect(box.x, box.y, box.w, box.h);
    ctx.restore();
    ctx.strokeStyle = 'rgba(255,255,255,0.28)';
    ctx.lineWidth = 2;
    ctx.beginPath();
    ctx.roundRect(box.x, box.y, box.w, box.h, 56);
    ctx.stroke();
  }

  private drawTitle(ctx: CanvasRenderingContext2D) {
    const t = this.frame.title;
    if (!t) return;
    ctx.textAlign = t.align;
    ctx.textBaseline = 'alphabetic';
    ctx.font = this.font(t.size);
    // A long title gets a little smaller before it is cut.
    ctx.font = this.font(t.size * clamp((t.w * 0.98) / ctx.measureText(this.song.title).width, 0.72, 1));
    ctx.fillStyle = this.style.textColor;
    ctx.fillText(fitText(ctx, this.song.title, t.w), t.x, t.y + t.size);
    ctx.font = this.font(t.size * 0.72, 500);
    ctx.fillStyle = withAlpha(this.style.textColor, 0.76);
    ctx.fillText(fitText(ctx, this.song.artist, t.w), t.x, t.y + t.size * 2.05);
  }

  private drawProgress(ctx: CanvasRenderingContext2D, box: Box, songMs: number) {
    const { textColor, highlight } = this.style;
    const total = Math.max(1, this.song.durationMs, songMs);
    const done = box.w * clamp(songMs / total);
    ctx.fillStyle = withAlpha(textColor, 0.28);
    ctx.beginPath();
    ctx.roundRect(box.x, box.y, box.w, box.h, box.h / 2);
    ctx.fill();
    ctx.fillStyle = highlight;
    ctx.beginPath();
    ctx.roundRect(box.x, box.y, Math.max(box.h, done), box.h, box.h / 2);
    ctx.fill();
    ctx.beginPath();
    ctx.arc(box.x + done, box.y + box.h / 2, 13, 0, Math.PI * 2);
    ctx.fill();
    ctx.font = this.font(24, 500);
    ctx.textBaseline = 'alphabetic';
    ctx.fillStyle = withAlpha(textColor, 0.72);
    ctx.textAlign = 'left';
    ctx.fillText(clock(songMs), box.x, box.y + 48);
    ctx.textAlign = 'right';
    ctx.fillText(clock(total), box.x + box.w, box.y + 48);
  }

  private drawCover(ctx: CanvasRenderingContext2D, k: number, c: NonNullable<Frame['cover']>, songMs: number | null) {
    const img = this.song.cover;
    // Covers are squeezed into the square, never cropped.
    const art = (x: number, y: number, s: number) => {
      ctx.fillStyle = 'rgba(128,128,128,0.4)';
      ctx.fillRect(x, y, s, s);
      if (img) ctx.drawImage(img, x, y, s, s);
    };
    const shadow = () => {
      ctx.shadowColor = 'rgba(0,0,0,0.45)';
      ctx.shadowBlur = c.size * 0.12 * k;
      ctx.shadowOffsetY = c.size * 0.04 * k;
    };
    const mid = c.size / 2;
    ctx.save();
    ctx.translate(c.x + mid, c.y + mid);
    if (c.shape === 'disc') {
      shadow();
      ctx.fillStyle = '#0d0d0f';
      ctx.beginPath();
      ctx.arc(0, 0, mid, 0, Math.PI * 2);
      ctx.fill();
      ctx.shadowColor = 'transparent';
      ctx.lineWidth = 1.5;
      for (let r = mid * 0.52; r < mid * 0.98; r += mid * 0.035) {
        ctx.strokeStyle = `rgba(255,255,255,${r % (mid * 0.14) < mid * 0.035 ? 0.13 : 0.055})`;
        ctx.beginPath();
        ctx.arc(0, 0, r, 0, Math.PI * 2);
        ctx.stroke();
      }
      const shine = ctx.createConicGradient(-0.6, 0, 0);
      for (const [at, alpha] of [[0, 0.2], [0.09, 0], [0.41, 0], [0.5, 0.2], [0.59, 0], [0.91, 0], [1, 0.2]]) {
        shine.addColorStop(at, `rgba(255,255,255,${alpha})`);
      }
      ctx.fillStyle = shine;
      ctx.beginPath();
      ctx.arc(0, 0, mid, 0, Math.PI * 2);
      ctx.fill();
      ctx.rotate(songMs === null ? 0 : (songMs / 1000) * 0.9);
      ctx.beginPath();
      ctx.arc(0, 0, mid * 0.48, 0, Math.PI * 2);
      ctx.clip();
      art(-mid * 0.48, -mid * 0.48, mid * 0.96);
      ctx.fillStyle = '#0d0d0f';
      ctx.beginPath();
      ctx.arc(0, 0, mid * 0.045, 0, Math.PI * 2);
      ctx.fill();
    } else if (c.shape === 'polaroid') {
      const w = c.size * 0.86;
      const pad = w * 0.06;
      ctx.rotate(-0.045);
      shadow();
      ctx.fillStyle = '#fbfaf6';
      ctx.fillRect(-w / 2, -mid, w, c.size);
      ctx.shadowColor = 'transparent';
      art(-w / 2 + pad, -mid + pad, w - 2 * pad);
      if (this.style.showTitle) {
        const at = -mid + w - pad * 0.2;
        const script = pick(FONTS, 'script').stack;
        const room = mid - at;
        ctx.textAlign = 'center';
        ctx.textBaseline = 'middle';
        ctx.fillStyle = '#26241f';
        ctx.font = `700 ${(room * 0.32).toFixed(1)}px ${script}`;
        ctx.fillText(fitText(ctx, this.song.title, w - 2 * pad), 0, at + room * 0.33);
        ctx.font = `400 ${(room * 0.23).toFixed(1)}px ${script}`;
        ctx.fillText(fitText(ctx, this.song.artist, w - 2 * pad), 0, at + room * 0.68);
      }
    } else {
      shadow();
      ctx.fillStyle = '#111';
      ctx.beginPath();
      ctx.roundRect(-mid, -mid, c.size, c.size, c.size * 0.09);
      ctx.fill();
      ctx.shadowColor = 'transparent';
      ctx.clip();
      art(-mid, -mid, c.size);
    }
    ctx.restore();
  }

  /** Scroll position that keeps the sung line in the middle, easing from line to line. */
  private scrollAt(tMs: number | null): number {
    const room = this.total - this.frame.lyric.h;
    if (room <= 0) return this.frame.middle ? room / 2 : 0;
    if (tMs === null) return 0;
    const target = (i: number) => clamp(this.blocks[i].y + this.blocks[i].h / 2 - this.frame.lyric.h / 2, 0, room);
    let i = 0;
    while (i + 1 < this.blocks.length && this.blocks[i + 1].line.startMs - 150 <= tMs) i++;
    if (i === 0) return target(0);
    const start = this.blocks[i].line.startMs;
    const span = clamp(start - this.blocks[i - 1].line.startMs, 120, 550);
    const from = target(i - 1);
    return from + (target(i) - from) * ramp(tMs, start - 150, start - 150 + span);
  }

  private drawLyrics(ctx: CanvasRenderingContext2D, k: number, tMs: number | null) {
    const { size, style } = this;
    const box = this.frame.lyric;
    const scroll = this.scrollAt(tMs);
    const room = this.total - box.h;
    /** Rows melt away at an edge that hides more lyrics. */
    const edge = (mid: number) => {
      if (room <= 0) return 1;
      const soft = size * 1.3;
      const above = 1 - Math.min(1, scroll / size) * (1 - clamp((mid - box.y) / soft));
      const below = 1 - Math.min(1, (room - scroll) / size) * (1 - clamp((box.y + box.h - mid) / soft));
      return above * below;
    };

    ctx.textBaseline = 'alphabetic';
    this.blocks.forEach((block, i) => {
      const start = block.line.startMs;
      const next = this.blocks[i + 1]?.line.startMs ?? Infinity;
      const on = tMs === null ? 1 : ramp(tMs, start - 120, start + 130);
      const past = tMs === null || next === Infinity ? 0 : ramp(tMs, next - 120, next + 180);
      const top = box.y + block.y - scroll;
      if (room > 0 && (top + block.h < box.y || top > box.y + box.h)) return;
      const lit = 1 - (1 - PAST) * past;
      const grow = tMs === null ? 1 : 0.95 + 0.05 * on * (1 - past);
      const pivotY = top + block.h / 2;

      ctx.save();
      ctx.translate(block.anchorX, pivotY);
      ctx.scale(grow, grow);
      ctx.translate(-block.anchorX, -pivotY);
      ctx.font = this.font(size);
      ctx.textAlign = 'left';
      ctx.direction = block.rtl ? 'rtl' : 'ltr';
      if (block.rtl) ctx.textAlign = 'right';
      for (const row of block.rows) {
        const y = top + row.y;
        const alpha = edge(y + size * 0.63);
        if (alpha <= 0.01) continue;
        ctx.globalAlpha = alpha;
        for (const w of row.words) this.drawWord(ctx, k, w, y + size * 0.96, tMs, lit, block);
      }
      if (block.sub.length) {
        ctx.font = this.font(size * 0.5, 500);
        ctx.direction = 'inherit';
        ctx.textAlign = block.anchorX === box.x ? 'left' : block.anchorX === box.x + box.w ? 'right' : 'center';
        ctx.fillStyle = withAlpha(style.textColor, 0.8 * (UNSUNG + (lit - UNSUNG) * on));
        for (const s of block.sub) {
          ctx.globalAlpha = edge(top + s.y + size * 0.3);
          ctx.fillText(s.text, block.anchorX, top + s.y + size * 0.48);
        }
      }
      ctx.restore();
    });
    ctx.globalAlpha = 1;
  }

  private drawWord(
    ctx: CanvasRenderingContext2D,
    k: number,
    w: PlacedWord,
    y: number,
    tMs: number | null,
    lit: number,
    block: Block
  ) {
    const { size, style } = this;
    const { word } = w;
    const x = block.rtl ? w.x + w.w : w.x;
    if (tMs === null) {
      ctx.fillStyle = style.textColor;
      ctx.fillText(w.text, x, y);
      return;
    }
    // A box around every word at once says nothing; line-timed lyrics fill instead.
    const kind = style.karaoke === 'box' && !block.line.wordTimed ? 'fill' : style.karaoke;
    const start = word.parts[0]?.startMs ?? block.line.startMs;
    const end = word.parts[word.parts.length - 1]?.endMs ?? start;
    const singing = tMs >= start && tMs < end;
    const swell = singing ? Math.sin((Math.PI * (tMs - start)) / (end - start)) : 0;
    const base = withAlpha(style.textColor, UNSUNG);

    if (kind === 'reveal') {
      const seen = ramp(tMs, start - 40, start + 180);
      if (seen <= 0) return;
      ctx.fillStyle = withAlpha(style.highlight, lit * seen);
      ctx.fillText(w.text, x, y + (1 - seen) * size * 0.25);
      return;
    }
    if (kind === 'box') {
      if (!singing) {
        ctx.fillStyle = tMs >= end ? withAlpha(style.textColor, lit) : base;
        ctx.fillText(w.text, x, y);
        return;
      }
      ctx.fillStyle = style.highlight;
      ctx.beginPath();
      ctx.roundRect(w.x - size * 0.13, y - size * 0.93, w.w + size * 0.26, size * 1.2, size * 0.2);
      ctx.fill();
      ctx.save();
      ctx.shadowColor = 'transparent';
      ctx.fillStyle = onAccentFor(style.highlight);
      ctx.fillText(w.text, x, y);
      ctx.restore();
      return;
    }

    const color = withAlpha(style.highlight, lit);
    const chars = word.parts.reduce((n, p) => n + p.chars, 0);
    const sung = sungChars(word, tMs);
    if (sung <= 0) ctx.fillStyle = base;
    else if (sung >= chars) ctx.fillStyle = color;
    else {
      // Part-sung: one gradient across the word, so the wipe has a soft edge in any script.
      const at = (sung / chars) * w.text.length;
      const whole = Math.floor(at);
      const before = ctx.measureText(w.text.slice(0, whole)).width;
      const after = ctx.measureText(w.text.slice(0, whole + 1)).width;
      const soft = Math.min(size * 0.4, w.w * 0.5);
      const edge = ((before + (after - before) * (at - whole)) / w.w) * (w.w + soft) - soft / 2;
      const g = block.rtl
        ? ctx.createLinearGradient(w.x + w.w, 0, w.x, 0)
        : ctx.createLinearGradient(w.x, 0, w.x + w.w, 0);
      g.addColorStop(clamp((edge - soft / 2) / w.w), color);
      g.addColorStop(clamp((edge + soft / 2) / w.w), base);
      ctx.fillStyle = g;
    }
    if (swell > 0 && (kind === 'pop' || kind === 'glow')) {
      ctx.save();
      if (kind === 'glow') {
        ctx.shadowColor = style.highlight;
        ctx.shadowBlur = size * 0.7 * swell * k;
        ctx.fillText(w.text, x, y);
      } else {
        const cx = w.x + w.w / 2;
        ctx.translate(cx, y);
        // Long words grow less, so they don't run into their neighbours.
        const grow = 1 + Math.min(0.12, (0.18 * size) / w.w) * swell;
        ctx.scale(grow, grow);
        ctx.translate(-cx, -y - size * 0.07 * swell);
      }
      ctx.fillText(w.text, x, y);
      ctx.restore();
      return;
    }
    ctx.fillText(w.text, x, y);
  }
}
