import type { ThemeMode } from '$src/state/settings.svelte';
import { detectHostPlatform, type HostPlatform } from '$src/features/audio_output/platformAudio';
import { isLightBase, onAccentFor, surfacesFromCustomBase, WaveColors, withAlpha } from './tokens';

export interface WaveThemeOptions {
  mode: ThemeMode;
  customBase: string;
  accent: string;
  glass: boolean;
  liquidGlass?: boolean;
  fontFamily: string;
  uiScale: number;
  artworkColor?: string | null;
  hazeMaterial?: 'automatic' | 'haze' | 'solid';
  hazeIntensity?: 'low' | 'medium' | 'high';
  performanceMode?: boolean;
  pluginOverride?: boolean;
  pluginTheme?: boolean;
  platform?: HostPlatform;
}

const CUSTOM_SURFACE_PROPS = [
  '--lw-bg',
  '--lw-surface',
  '--lw-surface-raised',
  '--lw-surface-overlay',
  '--lw-panel-translucent',
  '--lw-dock-translucent',
  '--lw-rail-translucent',
  '--lw-outline',
  '--lw-outline-soft',
  '--lw-divider',
  '--lw-glass-veil',
] as const;

const ARTWORK_FADE_MS = 1400;
const HEX6 = /^#[0-9a-fA-F]{6}$/;
/** Artwork base currently painted (mid-fade value while blending). */
let shownArtworkBase: string | null = null;
let fadeFrame = 0;

function mixHex(a: string, b: string, t: number): string {
  const pa = parseInt(a.slice(1, 7), 16);
  const pb = parseInt(b.slice(1, 7), 16);
  const ch = (shift: number) =>
    Math.round(((pa >> shift) & 255) + (((pb >> shift) & 255) - ((pa >> shift) & 255)) * t);
  return '#' + ((1 << 24) | (ch(16) << 16) | (ch(8) << 8) | ch(0)).toString(16).slice(1);
}

/** Custom/artwork surface ladder from [base]; null clears back to the stylesheet theme. */
function applySurfaces(
  root: HTMLElement,
  base: string | null,
  glass: boolean,
  hazeMaterial: WaveThemeOptions['hazeMaterial'],
  forceSolid = false
) {
  for (const prop of CUSTOM_SURFACE_PROPS) {
    root.style.removeProperty(prop);
  }
  if (!base) return;
  const s = surfacesFromCustomBase(base);
  if (glass) {
    // Glass films come from app.css (WaveSurfaces.glass); only the page colour under the
    // cover wash and the opaque floating layer follow the custom/artwork base.
    root.style.setProperty('--lw-glass-veil', s.background);
    root.style.setProperty('--lw-surface-raised', s.surfaceRaised);
    return;
  }
  const solid = forceSolid || hazeMaterial === 'solid';
  root.style.setProperty('--lw-bg', s.background);
  root.style.setProperty('--lw-surface', s.surface);
  root.style.setProperty('--lw-surface-raised', s.surfaceRaised);
  root.style.setProperty('--lw-surface-overlay', s.surfaceOverlay);
  root.style.setProperty('--lw-panel-translucent', solid ? s.surface : s.panelTranslucent);
  root.style.setProperty('--lw-dock-translucent', solid ? s.background : s.dockTranslucent);
  root.style.setProperty('--lw-rail-translucent', solid ? s.background : s.railTranslucent);
  root.style.setProperty('--lw-outline', s.outline);
  root.style.setProperty('--lw-outline-soft', s.outlineSoft);
  root.style.setProperty('--lw-divider', s.outlineSoft);
}

export function applyWaveThemeToDocument(opts: WaveThemeOptions) {
  const root = document.documentElement;
  const platform = opts.platform ?? detectHostPlatform();
  root.dataset.platform = platform;
  const effectiveBase =
    opts.mode === 'artwork' && opts.artworkColor ? opts.artworkColor : opts.customBase;
  const isCustomOrArtwork = opts.mode === 'custom' || (opts.mode === 'artwork' && Boolean(opts.artworkColor));
  // Flutter `effectiveGlass`: performance mode drops glass entirely.
  // Yield to active plugin themes and community palettes (`pluginOverride`).
  const liquidGlass = Boolean(opts.liquidGlass && !opts.performanceMode && !opts.pluginTheme && !opts.pluginOverride);
  const glass = (opts.glass || liquidGlass) && !opts.performanceMode;
  const forceSolidSurfaces = Boolean(opts.performanceMode || (platform === 'linux' && !liquidGlass));
  const effectiveLight =
    opts.mode === 'light' || (opts.mode === 'custom' && isLightBase(opts.customBase));

  if (opts.pluginOverride) {
    root.dataset.theme = 'dark';
    root.dataset.pluginOverride = 'true';
  } else {
    delete root.dataset.pluginOverride;
    if (effectiveLight) {
      root.dataset.theme = 'light';
    } else if (opts.mode === 'amoled' || opts.mode === 'volt') {
      root.dataset.theme = opts.mode;
    } else {
      root.dataset.theme = 'dark';
    }
  }

  if (opts.pluginTheme) {
    root.dataset.pluginTheme = 'true';
    delete root.dataset.glass;
    delete root.dataset.liquidGlass;
  } else {
    delete root.dataset.pluginTheme;
    if (glass) {
      root.dataset.glass = 'true';
    } else {
      delete root.dataset.glass;
    }
    if (liquidGlass) {
      root.dataset.liquidGlass = 'true';
    } else {
      delete root.dataset.liquidGlass;
    }
  }

  if (opts.hazeMaterial) {
    root.dataset.hazeMaterial = opts.hazeMaterial;
  } else {
    delete root.dataset.hazeMaterial;
  }

  if (opts.hazeIntensity) {
    root.dataset.hazeIntensity = opts.hazeIntensity;
  } else {
    delete root.dataset.hazeIntensity;
  }

  if (opts.performanceMode) {
    root.dataset.performance = 'true';
  } else {
    delete root.dataset.performance;
  }

  if (opts.pluginOverride) {
    // Let active plugin theme/palette CSS win cleanly without inline Appearance tokens bleeding over.
    cancelAnimationFrame(fadeFrame);
    shownArtworkBase = null;
    for (const prop of CUSTOM_SURFACE_PROPS) {
      root.style.removeProperty(prop);
    }
    root.style.removeProperty('--lw-accent');
    root.style.removeProperty('--lw-on-accent');
    root.style.removeProperty('--lw-accent-subtle');
    root.style.removeProperty('--lw-font-family');
    root.style.removeProperty('--lw-font-display');
  } else {
    const artworkBase = opts.mode === 'artwork' && isCustomOrArtwork && HEX6.test(effectiveBase) ? effectiveBase : null;
    cancelAnimationFrame(fadeFrame);
    if (
      artworkBase &&
      shownArtworkBase &&
      shownArtworkBase.toLowerCase() !== artworkBase.toLowerCase() &&
      !root.hasAttribute('data-reduced-motion')
    ) {
      // Artwork theme only: the page colours blend into the new cover's over 1.4s (the glass
      // cover cross-fades for the same time). Theme switches stay instant. A call mid-fade
      // restarts from the colour on screen, so it never snaps.
      const from = shownArtworkBase;
      const start = performance.now();
      const step = (now: number) => {
        const t = Math.min(1, (now - start) / ARTWORK_FADE_MS);
        const eased = t < 0.5 ? 2 * t * t : 1 - (-2 * t + 2) ** 2 / 2; // easeInOut
        shownArtworkBase = mixHex(from, artworkBase, eased);
        applySurfaces(root, shownArtworkBase, glass, opts.hazeMaterial, forceSolidSurfaces);
        if (t < 1) fadeFrame = requestAnimationFrame(step);
      };
      step(start);
    } else {
      applySurfaces(root, isCustomOrArtwork ? effectiveBase : null, glass, opts.hazeMaterial, forceSolidSurfaces);
      shownArtworkBase = artworkBase;
    }

    const safeAccent = opts.accent || WaveColors.defaultAccent;
    root.style.setProperty('--lw-accent', safeAccent);
    root.style.setProperty('--lw-on-accent', onAccentFor(safeAccent));
    if (/^#[0-9a-fA-F]{3,8}$/.test(safeAccent)) {
      root.style.setProperty('--lw-accent-subtle', withAlpha(safeAccent, effectiveLight ? 0.1 : 0.14));
    } else {
      root.style.setProperty('--lw-accent-subtle', 'color-mix(in srgb, var(--lw-accent) 14%, transparent)');
    }

    if (opts.fontFamily) {
      root.style.setProperty(
        '--lw-font-family',
        `"${opts.fontFamily}", "Segoe UI Variable", system-ui, sans-serif`
      );
      root.style.setProperty('--lw-font-display', 'var(--lw-font-family)');
    } else {
      root.style.removeProperty('--lw-font-family');
      root.style.removeProperty('--lw-font-display');
    }
  }

  root.style.setProperty('--lw-ui-scale', String(opts.uiScale || 1));
}
