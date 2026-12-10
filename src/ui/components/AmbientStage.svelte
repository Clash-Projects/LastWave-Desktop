<script module lang="ts">
  let bakedDitherUrl = '';
  function getDitherUrl(): string {
    if (bakedDitherUrl || typeof document === 'undefined') return bakedDitherUrl;
    const c = document.createElement('canvas');
    c.width = 64;
    c.height = 64;
    const ctx = c.getContext('2d');
    if (ctx) {
      const img = ctx.createImageData(64, 64);
      const d = img.data;
      let seed = 0x1234abcd;
      for (let i = 0; i < d.length; i += 4) {
        seed = (seed * 1664525 + 1013904223) >>> 0;
        const v = (seed >>> 24) & 0xff;
        d[i] = v;
        d[i + 1] = v;
        d[i + 2] = v;
        d[i + 3] = 255;
      }
      ctx.putImageData(img, 0, 0);
      bakedDitherUrl = c.toDataURL('image/png');
    }
    return bakedDitherUrl;
  }
</script>

<script lang="ts">
  import { prefersReducedMotion } from 'svelte/motion';
  import { artworkPalette } from '$src/features/settings/artworkPalette.svelte';
  import { sizedArtworkUrl } from '$src/lib/artworkUrl';
  import { pluginManager } from '$src/lib/plugins/pluginManager.svelte';
  import { renderGovernor } from '$src/app/renderGovernor.svelte';
  import { playerStore } from '$src/state/player.svelte';
  import { settingsStore } from '$src/state/settings.svelte';
  import { isLightBase, relativeLuminance } from '$src/ui/theme/tokens';
  import {
    AURA_FALLBACK,
    bakeAuraTextures,
    paintAura,
    scrimBoost,
    type AuraMode,
    type AuraTextures,
  } from './ambientAura';

  // Now Playing ambient, as LastWave Desktop's WaveAmbientMesh(cinematic: true):
  // "Apple Music" is a vivid dark stage that looks the same in every theme; "Soft" (Flutter WinUI)
  // is a calm tone that follows the theme. Independent of glassmorphism.

  interface Props {
    artworkUrl: string;
    class?: string;
  }

  let { artworkUrl, class: className = '' }: Props = $props();

  let canvasEl = $state<HTMLCanvasElement | undefined>();
  let textures = $state.raw<AuraTextures | null>(null);
  let phase = 0;

  // With glassmorphism the rail and title bar are clear, so the aura spans the whole window behind
  // them (Flutter paints the stage under the shell); otherwise it stays inside the page.
  let windowWide = $derived(
    (settingsStore.glassmorphism || settingsStore.liquidGlass) &&
      !settingsStore.performanceMode &&
      (pluginManager.safeMode || pluginManager.allDisabled || !pluginManager.activeThemeId)
  );

  /** Moves the stage to <body> so it sits behind the whole shell like the glass stage. */
  function toBody(node: HTMLElement) {
    document.body.appendChild(node);
    return { destroy: () => node.remove() };
  }

  let disabled = $derived(settingsStore.ambientStyle === 'off' || settingsStore.performanceMode);
  let apple = $derived(settingsStore.ambientStyle !== 'soft' && settingsStore.ambientStyle !== 'wash');
  let lightTheme = $derived(
    settingsStore.themeMode === 'light' ||
      (settingsStore.themeMode === 'custom' && isLightBase(settingsStore.customThemeBase))
  );
  let mode = $derived<AuraMode>(apple ? 'apple' : lightTheme ? 'light' : 'tonal');
  let palette = $derived(artworkPalette.palette ? { ...artworkPalette.palette } : AURA_FALLBACK);
  let boost = $derived(scrimBoost(relativeLuminance(palette.light)));
  let reducedMotion = $derived(settingsStore.reduceMotion || prefersReducedMotion.current);
  // Drifts only while music plays (Flutter: paused holds the stage still); light orbs are static.
  // Frozen while unfocused or scrolling: every drift frame also forces every glass panel above to re-blur.
  let animate = $derived(
    !disabled && mode !== 'light' && playerStore.isPlaying && !reducedMotion && renderGovernor.live
  );

  // Flutter _AppleScrim / _StageScrim: contrast over pale covers. The light stage bakes its own.
  let scrim = $derived(
    mode === 'apple'
      ? `linear-gradient(180deg, rgba(0,0,0,${0.06 + boost * 0.3}), rgba(0,0,0,${0.22 + boost * 0.32}))`
      : mode === 'tonal'
        ? `linear-gradient(180deg, rgba(0,0,0,${0.06 + boost * 0.28}), color-mix(in srgb, var(--lw-glass-veil) ${Math.round((0.34 + boost * 0.3) * 100)}%, transparent))`
        : 'none'
  );

  let cachedThemeBase = '#0e0e0e';

  $effect(() => {
    const el = canvasEl;
    void settingsStore.themeMode;
    void settingsStore.customThemeBase;
    if (!el) return;
    const readVeil = () => {
      const next = getComputedStyle(el).getPropertyValue('--lw-glass-veil').trim() || '#0e0e0e';
      if (next !== cachedThemeBase) {
        cachedThemeBase = next;
        paint();
      }
    };
    readVeil();
    queueMicrotask(() => {
      if (canvasEl === el) readVeil();
    });
  });

  function paint() {
    const el = canvasEl;
    const ctx = el?.getContext('2d');
    if (!el || !ctx) return;
    paintAura(ctx, el.width, el.height, phase, mode, palette, textures, cachedThemeBase);
  }

  // Bake the blurred cover once per artwork; the previous one keeps painting meanwhile.
  $effect(() => {
    const url = artworkUrl && !disabled ? sizedArtworkUrl(artworkUrl, 64) : '';
    if (!url) return;
    let cancelled = false;
    const img = new Image();
    img.crossOrigin = 'anonymous';
    img.decoding = 'async';
    img.onload = () => {
      if (!cancelled) textures = bakeAuraTextures(img);
    };
    img.onerror = () => {
      if (cancelled) return;
      // Retry without crossOrigin for hosts/schemes without CORS headers (uses drawImage blur fallback).
      const retry = new Image();
      retry.decoding = 'async';
      retry.onload = () => {
        if (!cancelled) textures = bakeAuraTextures(retry);
      };
      retry.src = url;
    };
    img.src = url;
    return () => {
      cancelled = true;
    };
  });

  // Repaint whenever what the frame depends on changes (reads below are tracked).
  $effect(() => {
    paint();
  });

  // Low-res backing store (max 320x200): the stage is pure blur, cutting GPU upload cost ~12x.
  $effect(() => {
    const el = canvasEl;
    if (!el) return;
    const ro = new ResizeObserver(() => {
      const w = Math.min(320, Math.max(1, Math.round(el.clientWidth / 4)));
      const h = Math.min(200, Math.max(1, Math.round(el.clientHeight / 4)));
      if (el.width === w && el.height === h) return;
      el.width = w;
      el.height = h;
      paint();
    });
    ro.observe(el);
    return () => ro.disconnect();
  });

  // ~6 fps slow ambient drift with zero SVG filter rasterization overhead.
  $effect(() => {
    if (!animate) return;
    let last = performance.now();
    const id = setInterval(() => {
      const now = performance.now();
      const dt = Math.min(250, Math.max(1, now - last));
      last = now;
      if (document.hidden) return;
      phase = (phase + (dt / 1000) * 0.14) % (Math.PI * 200);
      paint();
    }, 160);
    return () => clearInterval(id);
  });
</script>

{#snippet layers()}
  <canvas bind:this={canvasEl} class="absolute inset-0 h-full w-full"></canvas>
  {#if scrim !== 'none'}
    <div class="absolute inset-0" style:background={scrim}></div>
  {/if}
  <div class="dither absolute inset-0" style:background-image={getDitherUrl() ? `url(${getDitherUrl()})` : undefined}></div>
{/snippet}

{#if artworkUrl && !disabled}
  {#if windowWide}
    <div
      use:toBody
      data-lw="ambient-stage"
      class="pointer-events-none fixed inset-0 -z-10 overflow-hidden {className}"
      class:apple={mode === 'apple'}
      aria-hidden="true"
    >
      {@render layers()}
    </div>
  {:else}
    <div
      data-lw="ambient-stage"
      class="pointer-events-none absolute inset-0 overflow-hidden {className}"
      class:apple={mode === 'apple'}
      aria-hidden="true"
    >
      {@render layers()}
    </div>
  {/if}
{/if}

<style>
  /* Flutter shows a dark box while the first cover bakes. */
  .apple {
    background: #0b0d11;
  }

  /* Fine grain so the dark gradients don't band into visible steps. */
  .dither {
    opacity: 0.035;
    mix-blend-mode: overlay;
    background-repeat: repeat;
    background-size: 64px 64px;
  }
</style>
