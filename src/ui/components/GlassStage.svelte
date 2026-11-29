<script lang="ts">
  import { router } from '$src/app/router.svelte';
  import { sizedArtworkUrl } from '$src/lib/artworkUrl';
  import { pluginManager } from '$src/lib/plugins/pluginManager.svelte';
  import { playerStore } from '$src/state/player.svelte';
  import { settingsStore } from '$src/state/settings.svelte';

  let artwork = $derived(playerStore.currentTrack?.artworkUrl ?? '');
  let thumbnailArtwork = $derived(artwork ? sizedArtworkUrl(artwork, 48) : '');
  let accent = $derived(playerStore.currentTrack?.accentColor || 'var(--lw-accent)');
  let pluginThemeActive = $derived(
    !pluginManager.safeMode && !pluginManager.allDisabled && Boolean(pluginManager.activeThemeId)
  );
  let isNowPlaying = $derived(router.path === '/now-playing');
  let glassActive = $derived(
    !pluginThemeActive && !settingsStore.performanceMode && settingsStore.glassmorphism && !isNowPlaying
  );
</script>

{#if glassActive}
  <div data-lw="glass-stage" class="pointer-events-none fixed inset-0 -z-10 overflow-hidden bg-[var(--lw-bg-deep)]" aria-hidden="true">
    {#if thumbnailArtwork}
      {#key thumbnailArtwork}
        <img
          src={thumbnailArtwork}
          alt=""
          decoding="async"
          class="glass-image transition-opacity duration-1000"
        />
      {/key}
      <!-- Luminance clamp + dock vignette + subtle film dither (mirrors shaders/glass_stage.frag) -->
      <div
        class="glass-scrim absolute inset-0"
      ></div>
    {:else}
      <!-- _AccentWash fallback when nothing is playing -->
      <div
        class="absolute inset-0 transition-colors duration-700"
        style:background="linear-gradient(180deg, color-mix(in srgb, {accent} 22%, var(--lw-bg)) 0%, var(--lw-bg) 100%)"
      ></div>
    {/if}
  </div>
{/if}

<style>
  .glass-image {
    position: absolute;
    top: 50%;
    left: 50%;
    width: 25%;
    height: 25%;
    max-width: none;
    object-fit: cover;
    opacity: 0.5;
    /* Blur a 25%-scale layer before scaling up to avoid full-viewport blur FBOs. */
    filter: blur(18px) saturate(1.25);
    transform: translate(-50%, -50%) scale(5.2);
  }

  .glass-scrim {
    background:
      linear-gradient(180deg, rgba(10, 10, 10, 0.42) 0%, rgba(10, 10, 10, 0.62) 60%, rgba(10, 10, 10, 0.84) 100%),
      radial-gradient(ellipse at 50% 35%, transparent 25%, rgba(10, 10, 10, 0.45) 100%);
  }

  :global(:root[data-theme="light"]) .glass-scrim {
    background:
      linear-gradient(180deg, rgba(243, 243, 243, 0.72) 0%, rgba(243, 243, 243, 0.82) 65%, rgba(243, 243, 243, 0.92) 100%),
      radial-gradient(ellipse at 50% 35%, transparent 30%, rgba(236, 236, 236, 0.45) 100%);
  }
</style>
