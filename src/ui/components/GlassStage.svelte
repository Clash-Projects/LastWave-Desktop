<script lang="ts">
  import { prefersReducedMotion } from 'svelte/motion';
  import { router } from '$src/app/router.svelte';
  import { resolveAccent } from '$src/features/settings/accent.svelte';
  import { artworkPalette } from '$src/features/settings/artworkPalette.svelte';
  import { sizedArtworkUrl } from '$src/lib/artworkUrl';
  import { pluginManager } from '$src/lib/plugins/pluginManager.svelte';
  import { playerStore } from '$src/state/player.svelte';
  import { settingsStore } from '$src/state/settings.svelte';
  import { glassDim, glassTone, isLightBase } from '$src/ui/theme/tokens';
  import { bakeGlassCover, paintGlassStage } from './ambientAura';

  // Baked half-res GlassStage: single canvas layer (cover wash, veil, shade, sheen, dither)
  // replacing stacked CSS blur/scale/mix-blend-mode DOM layers that caused 1.5x compositor snaps.

  /** Flutter GlassFlavor: [saturation, tint, extra dim]. */
  const FLAVORS = {
    midnight: [0.95, 0.22, 0.92],
    artwork: [1.5, 0.0, 1.0],
    custom: [0.6, 0.42, 1.0],
  } as const;

  let canvasEl = $state<HTMLCanvasElement | undefined>();
  let coverTex = $state.raw<HTMLCanvasElement | null>(null);
  let loadedCoverUrl = '';
  let cachedVeil = '#0e0e0e';
  let fadeRaf = 0;

  let artwork = $derived(playerStore.currentTrack?.artworkUrl ?? '');
  let cover = $derived(artwork ? sizedArtworkUrl(artwork, 128) : '');
  let pluginThemeActive = $derived(
    !pluginManager.safeMode && !pluginManager.allDisabled && Boolean(pluginManager.activeThemeId)
  );
  let glassActive = $derived(
    !pluginThemeActive &&
      !settingsStore.performanceMode &&
      settingsStore.glassmorphism &&
      router.path !== '/now-playing'
  );

  let mode = $derived(settingsStore.themeMode);
  let light = $derived(mode === 'light' || (mode === 'custom' && isLightBase(settingsStore.customThemeBase)));
  let flavor = $derived(FLAVORS[mode === 'artwork' ? 'artwork' : mode === 'custom' ? 'custom' : 'midnight']);
  let saturation = $derived(light ? 1.2 : flavor[0]);
  let dim = $derived(light ? 1 : glassDim(artworkPalette.primary) * flavor[2]);
  let tint = $derived(light ? 0.74 : flavor[1]);
  let sheen = $derived(light ? 0.35 : 0.03);
  let glow = $derived(glassTone(resolveAccent().color, light));
  let fadeDuration = $derived(settingsStore.reduceMotion || prefersReducedMotion.current ? 0 : 450);

  let paintOpts = $derived({
    coverTex,
    light,
    saturation,
    dim,
    tint,
    sheen,
    veil: cachedVeil,
    glow,
  });

  function renderFrame(crossfade = false) {
    const el = canvasEl;
    const ctx = el?.getContext('2d');
    if (!el || !ctx || el.width <= 0 || el.height <= 0) return;

    cancelAnimationFrame(fadeRaf);
    fadeRaf = 0;

    if (!crossfade || fadeDuration <= 0) {
      paintGlassStage(ctx, el.width, el.height, paintOpts);
      return;
    }

    const prevCanvas = document.createElement('canvas');
    prevCanvas.width = el.width;
    prevCanvas.height = el.height;
    prevCanvas.getContext('2d')?.drawImage(el, 0, 0);

    const nextCanvas = document.createElement('canvas');
    nextCanvas.width = el.width;
    nextCanvas.height = el.height;
    const nextCtx = nextCanvas.getContext('2d');
    if (!nextCtx) return;
    paintGlassStage(nextCtx, el.width, el.height, paintOpts);

    const start = performance.now();
    const tick = (now: number) => {
      if (canvasEl !== el) return;
      const t = Math.min(1, (now - start) / fadeDuration);
      ctx.clearRect(0, 0, el.width, el.height);
      ctx.drawImage(prevCanvas, 0, 0);
      ctx.save();
      ctx.globalAlpha = t;
      ctx.drawImage(nextCanvas, 0, 0);
      ctx.restore();
      if (t < 1) {
        fadeRaf = requestAnimationFrame(tick);
      } else {
        fadeRaf = 0;
      }
    };
    fadeRaf = requestAnimationFrame(tick);
  }

  $effect(() => {
    const url = cover;
    if (!url) {
      loadedCoverUrl = '';
      coverTex = null;
      return;
    }
    let cancelled = false;
    const img = new Image();
    img.crossOrigin = 'anonymous';
    img.decoding = 'async';
    img.onload = () => {
      if (cancelled) return;
      loadedCoverUrl = url;
      coverTex = bakeGlassCover(img);
    };
    img.onerror = () => {
      if (cancelled) return;
      const retry = new Image();
      retry.decoding = 'async';
      retry.onload = () => {
        if (cancelled) return;
        loadedCoverUrl = url;
        coverTex = bakeGlassCover(retry);
      };
      retry.src = url;
    };
    img.src = url;
    return () => {
      cancelled = true;
    };
  });

  $effect(() => {
    const el = canvasEl;
    void mode;
    void settingsStore.customThemeBase;
    void glassActive;
    if (!el) return;
    const readVeil = () => {
      const next = getComputedStyle(el).getPropertyValue('--lw-glass-veil').trim() || '#0e0e0e';
      if (next !== cachedVeil) {
        cachedVeil = next;
        renderFrame(false);
      }
    };
    readVeil();
    queueMicrotask(() => {
      if (canvasEl === el) readVeil();
    });
  });

  let prevFadeSig = '';
  $effect(() => {
    const el = canvasEl;
    const opts = paintOpts;
    if (!el) return;
    const fadeSig = `${loadedCoverUrl}:${Boolean(opts.coverTex)}`;
    const shouldFade = prevFadeSig !== '' && prevFadeSig !== fadeSig && el.width > 0;
    prevFadeSig = fadeSig;
    renderFrame(shouldFade);
    return () => {
      cancelAnimationFrame(fadeRaf);
      fadeRaf = 0;
    };
  });

  $effect(() => {
    const el = canvasEl;
    if (!el) return;
    const ro = new ResizeObserver(() => {
      const w = Math.max(1, Math.round(el.clientWidth / 2));
      const h = Math.max(1, Math.round(el.clientHeight / 2));
      if (el.width === w && el.height === h) return;
      el.width = w;
      el.height = h;
      renderFrame(false);
    });
    ro.observe(el);
    return () => ro.disconnect();
  });
</script>

{#if glassActive}
  <div
    data-lw="glass-stage"
    class="stage pointer-events-none fixed inset-0 -z-10 overflow-hidden"
    class:light
    aria-hidden="true"
  >
    <canvas bind:this={canvasEl} class="absolute inset-0 h-full w-full"></canvas>
  </div>
{/if}

<style>
  .stage {
    background: var(--lw-glass-veil);
    contain: strict;
  }
</style>
