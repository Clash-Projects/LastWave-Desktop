import { sizedArtworkUrl } from '$src/lib/artworkUrl';
import {
  accentFromPalette,
  paletteFromPixels,
  themeBaseFromPalette,
  type ArtworkPalette,
} from '$src/ui/theme/artworkPalette';

const SAMPLE = 32;
const CACHE_MAX = 300;

/** Palette of the playing cover; theme accent, Artwork theme and glass read it (Flutter artworkPaletteProvider). */
class ArtworkPaletteStore {
  /** Last good palette: kept while the next cover loads, so the theme never flashes back to blue. */
  palette = $state<ArtworkPalette | null>(null);
  accent = $derived(this.palette ? accentFromPalette(this.palette) : null);
  base = $derived(this.palette ? themeBaseFromPalette(this.palette) : null);
  primary = $derived(this.palette?.primary ?? null);

  private cache = new Map<string, ArtworkPalette | null>();
  private current = '';
  private pendingImage: HTMLImageElement | null = null;

  load(url: string) {
    if (url === this.current && this.pendingImage) return;
    this.current = url;
    this.releaseImage();
    if (!url) {
      this.palette = null;
      return;
    }
    if (this.cache.has(url)) {
      const hit = this.cache.get(url) ?? null;
      this.cache.delete(url); // LRU: re-insert as most recent
      this.cache.set(url, hit);
      if (hit) this.palette = hit;
      return;
    }
    const img = new Image();
    img.crossOrigin = 'anonymous'; // YouTube/Google CDNs send ACAO: *, so the canvas stays readable
    img.decoding = 'async';
    img.onload = () => {
      if (this.pendingImage !== img) return;
      const palette = this.extract(img);
      this.releaseImage();
      this.finish(url, palette);
    };
    img.onerror = () => {
      if (this.pendingImage !== img) return;
      this.releaseImage();
      this.finish(url, null);
    };
    this.pendingImage = img;
    img.src = sizedArtworkUrl(url, SAMPLE);
  }

  private releaseImage() {
    const img = this.pendingImage;
    this.pendingImage = null;
    if (!img) return;
    img.onload = null;
    img.onerror = null;
    img.removeAttribute('src');
  }

  private extract(img: HTMLImageElement): ArtworkPalette | null {
    try {
      const canvas = document.createElement('canvas');
      canvas.width = SAMPLE;
      canvas.height = SAMPLE;
      const ctx = canvas.getContext('2d', { willReadFrequently: true });
      if (!ctx) return null;
      ctx.drawImage(img, 0, 0, SAMPLE, SAMPLE);
      return paletteFromPixels(ctx.getImageData(0, 0, SAMPLE, SAMPLE).data);
    } catch {
      return null; // tainted canvas (host without CORS): keep the custom accent
    }
  }

  private finish(url: string, palette: ArtworkPalette | null) {
    if (this.cache.size >= CACHE_MAX) this.cache.delete(this.cache.keys().next().value!);
    this.cache.set(url, palette);
    if (url === this.current && palette) this.palette = palette;
  }
}

export const artworkPalette = new ArtworkPaletteStore();
