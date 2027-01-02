<script lang="ts">
  import { prefersReducedMotion } from 'svelte/motion';
  import { renderGovernor } from '$src/app/renderGovernor.svelte';
  import { subscribeSpectrum } from '$src/lib/plugins/api';
  import { playerStore } from '$src/state/player.svelte';
  import { settingsStore } from '$src/state/settings.svelte';

  let { scrubbing }: { scrubbing: boolean } = $props();

  let mixPair = $derived.by(() => {
    const current = playerStore.currentTrack;
    const next = playerStore.nextTrack;
    if (!current || !next || current.isPodcast || next.isPodcast || current.id === next.id) return false;
    // Consecutive album tracks stay gapless.
    return !current.album || current.album !== next.album || current.artist !== next.artist;
  });

  // Follow playback progress. The desktop spectrum reports the combined output level.
  let progress = $derived(playerStore.durationSec > 0 ? playerStore.positionSec / playerStore.durationSec : 0);
  let active = $derived(
    settingsStore.autoMixEnabled && mixPair && playerStore.repeat !== 'one' &&
    playerStore.isPlaying && !playerStore.isBuffering && !scrubbing &&
    !settingsStore.performanceMode && !settingsStore.reduceMotion && !prefersReducedMotion.current &&
    renderGovernor.live && Number.isFinite(progress) && progress > 0
  );
  let level = $state(0);

  $effect(() => {
    if (!active) return;
    level = 0;
    return subscribeSpectrum(({ rms }) => {
      if (Number.isFinite(rms)) level = Math.min(1, Math.max(0, rms * 4));
    });
  });
</script>

{#if active}
  <svg
    data-lw="automix-waveform"
    aria-hidden="true"
    viewBox="0 0 360 16"
    preserveAspectRatio="none"
    style:--played="{Math.min(progress, 1) * 100}%"
    style:--level={level}
  >
    <!-- One extra period keeps both layers continuous as they move in opposite directions. -->
    <g class="back">
      {#each [0, 120, 240, 360] as x}
        <path transform="translate({x} 0)" d="M0 8 Q10 14 20 8 T40 8 Q54 -5 68 8 T96 8 Q102 4 108 8 T120 8Z" />
      {/each}
    </g>
    <g class="front">
      {#each [0, 120, 240, 360] as x}
        <path transform="translate({x} 0)" d="M0 8 Q8 -6 16 8 T32 8 Q38 0 44 8 T56 8 Q65 -3 74 8 T92 8 Q99 3 106 8 T120 8Z" />
      {/each}
    </g>
  </svg>
{/if}

<style>
  svg {
    position: absolute;
    top: 50%;
    left: 0;
    width: 100%;
    height: 16px;
    pointer-events: none;
    clip-path: inset(0 calc(100% - var(--played)) 0 0);
    transform: translateY(-50%) scaleY(calc(0.72 + 0.28 * var(--level)));
    transition: transform 100ms linear;
  }
  .back {
    fill: var(--lw-text-primary);
    opacity: 0.45;
    animation: flow 5s linear infinite reverse;
  }
  .front {
    fill: var(--lw-accent);
    animation: flow 3.5s linear infinite;
  }
  @keyframes flow {
    to { transform: translateX(-120px); }
  }
</style>
