<script lang="ts">
  import { cubicOut } from 'svelte/easing';
  import { prefersReducedMotion } from 'svelte/motion';
  import { fade } from 'svelte/transition';
  import { sizedArtworkUrl } from '$src/lib/artworkUrl';
  import { settingsStore } from '$src/state/settings.svelte';

  interface Props {
    artworkUrl: string;
    intensity?: number;
    class?: string;
  }

  let { artworkUrl, intensity = 0.28, class: className = '' }: Props = $props();
  let disabled = $derived(settingsStore.ambientStyle === 'off' || settingsStore.performanceMode);
  let isSoftWash = $derived(settingsStore.ambientStyle === 'soft' || settingsStore.ambientStyle === 'wash');
  let reducedMotion = $derived(settingsStore.reduceMotion || prefersReducedMotion.current);
  let thumbnailUrl = $derived(artworkUrl ? sizedArtworkUrl(artworkUrl, 48) : '');
</script>

{#if thumbnailUrl && !disabled}
  <div
    data-lw="ambient-stage"
    class="pointer-events-none absolute inset-0 overflow-hidden {className}"
    aria-hidden="true"
    style:--ambient-intensity={intensity}
  >
    {#key thumbnailUrl}
      <div
        class="ambient-art absolute inset-0"
        class:wash={isSoftWash}
        transition:fade={{ duration: reducedMotion ? 0 : 480, easing: cubicOut }}
      >
        <img
          src={thumbnailUrl}
          alt=""
          decoding="async"
          class="ambient-image"
          onerror={(event) => event.currentTarget.setAttribute('hidden', '')}
        />
      </div>
    {/key}
  </div>
{/if}

<style>
  .ambient-art {
    opacity: var(--ambient-intensity);
    mask-image:
      radial-gradient(ellipse 80% 80% at 18% 24%, black 8%, transparent 90%),
      radial-gradient(ellipse 65% 70% at 86% 70%, rgb(0 0 0 / 62%) 8%, transparent 86%);
  }

  .ambient-art.wash {
    mask-image: radial-gradient(ellipse 85% 75% at 35% 25%, black, transparent 78%);
  }

  .ambient-image {
    position: absolute;
    top: 50%;
    left: 50%;
    width: 25%;
    height: 25%;
    max-width: none;
    /* Blur a smaller layer before scaling it into the backdrop. */
    filter: blur(24px) brightness(0.84);
    transform: translate(-50%, -50%) scale(4.8);
    /* Own permanent layer: otherwise this blurred, masked, scaled cover is repainted with the
       lyrics on every animation frame in one shared layer, and the layer churn makes the page
       snap 1-2px at fractional scaling (125%/150%). The transform is static, so the layer
       never flips. */
    will-change: transform;
  }

  :global(:root[data-theme='light']) .ambient-art {
    opacity: calc(var(--ambient-intensity) * 0.55);
  }
</style>
