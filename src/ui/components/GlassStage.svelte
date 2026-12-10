<script lang="ts">
  import { prefersReducedMotion } from 'svelte/motion';
  import { fade } from 'svelte/transition';
  import { router } from '$src/app/router.svelte';
  import { resolveAccent } from '$src/features/settings/accent.svelte';
  import { artworkPalette } from '$src/features/settings/artworkPalette.svelte';
  import { sizedArtworkUrl } from '$src/lib/artworkUrl';
  import { pluginManager } from '$src/lib/plugins/pluginManager.svelte';
  import { playerStore } from '$src/state/player.svelte';
  import { settingsStore } from '$src/state/settings.svelte';
  import { glassDim, glassTone, isLightBase } from '$src/ui/theme/tokens';

  // Mirrors lib/ui/components/glass_stage.dart + shaders/glass_stage.frag, one CSS layer per
  // shader step: cover (saturation, dim) → theme tint → dock shade → vignette → sheen → dither.

  /** Flutter GlassFlavor: [saturation, tint, extra dim]. */
  const FLAVORS = {
    midnight: [0.95, 0.22, 0.92],
    artwork: [1.5, 0.0, 1.0],
    custom: [0.6, 0.42, 1.0],
  } as const;

  let artwork = $derived(playerStore.currentTrack?.artworkUrl ?? '');
  // 64px source (160px bucket) + heavy blur keeps offscreen decode tiny while staying smooth.
  let cover = $derived(artwork ? sizedArtworkUrl(artwork, 64) : '');
  let pluginThemeActive = $derived(
    !pluginManager.safeMode && !pluginManager.allDisabled && Boolean(pluginManager.activeThemeId)
  );
  let glassActive = $derived(
    !pluginThemeActive &&
      !settingsStore.performanceMode &&
      (settingsStore.glassmorphism || settingsStore.liquidGlass) &&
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
</script>

{#if glassActive}
  <div
    data-lw="glass-stage"
    class="stage pointer-events-none fixed inset-0 -z-10 overflow-hidden"
    class:light
    style:--sheen={sheen}
    aria-hidden="true"
  >
    {#if cover}
      {#key cover}
        <div class="layer" transition:fade={{ duration: fadeDuration }}>
          <img
            src={cover}
            alt=""
            decoding="async"
            class="cover"
            style:filter="blur(26px) saturate({saturation}) brightness({dim})"
          />
          <div class="layer tint" style:opacity={tint}></div>
        </div>
      {/key}
    {:else}
      <div
        class="layer"
        transition:fade={{ duration: fadeDuration }}
        style:background="linear-gradient(180deg, color-mix(in srgb, {glow} 78%, var(--lw-glass-veil)) 0%, var(--lw-glass-veil) 100%)"
      ></div>
    {/if}
    {#if !light}
      <div class="layer shade"></div>
    {/if}
    <div class="layer sheen"></div>
    <div class="layer dither"></div>
  </div>
{/if}

<style>
  .stage {
    background: var(--lw-glass-veil);
    isolation: isolate;
    contain: strict;
    transform: translateZ(0);
    backface-visibility: hidden;
  }

  .layer {
    position: absolute;
    inset: 0;
  }

  /* Cover-fit, zoomed 1.6× so the blur's transparent fringe (≈2σ·scale) lands well off-screen;
     at 1.2× it showed as dark bands along the window edges. Blurred at 25% scale then scaled up,
     so the filter never runs over a full-window surface. */
  .cover {
    position: absolute;
    top: 50%;
    left: 50%;
    width: 25%;
    height: 25%;
    max-width: none;
    object-fit: cover;
    transform: translate(-50%, -50%) scale(6.4);
    will-change: transform;
    backface-visibility: hidden;
  }

  .tint {
    background: var(--lw-glass-veil);
  }

  /* c *= 1 - mix(0.06, 0.40, y), then a soft vignette (smoothstep 0.25→0.95 of uv radius, ×0.18). */
  .shade {
    background:
      radial-gradient(ellipse farthest-corner at 50% 50%, transparent 35%, rgba(0, 0, 0, 0.18) 134%),
      linear-gradient(180deg, rgba(0, 0, 0, 0.06) 0%, rgba(0, 0, 0, 0.4) 100%);
  }

  /* White at sheen·s², s = 1 - (x+y)/1.2: gone 60% along the diagonal. */
  .sheen {
    background: linear-gradient(
      to bottom right,
      rgb(255 255 255 / calc(var(--sheen) * 1)) 0%,
      rgb(255 255 255 / calc(var(--sheen) * 0.5625)) 15%,
      rgb(255 255 255 / calc(var(--sheen) * 0.25)) 30%,
      rgb(255 255 255 / calc(var(--sheen) * 0.0625)) 45%,
      transparent 60%
    );
  }

  /* Fine grain to break 8-bit gradient banding (0.012 was too faint to hide the steps). */
  .dither {
    opacity: 0.035;
    mix-blend-mode: overlay;
    will-change: transform;
    transform: translateZ(0);
    background-image: url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='128' height='128'%3E%3Cfilter id='n'%3E%3CfeTurbulence type='fractalNoise' baseFrequency='0.9' numOctaves='1' stitchTiles='stitch'/%3E%3CfeColorMatrix type='saturate' values='0'/%3E%3C/filter%3E%3Crect width='100%25' height='100%25' filter='url(%23n)'/%3E%3C/svg%3E");
  }
</style>
