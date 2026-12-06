<script lang="ts">
  import { fade } from 'svelte/transition';
  import { translateBrowseCategory } from '$src/core/l10n/appLocalizations.svelte';
  import { renderGovernor } from '$src/app/renderGovernor.svelte';
  import { sizedArtworkUrl } from '$src/lib/artworkUrl';
  import { fetchMoodShelves, moodArtwork, moodTint, type MoodChip } from './moods';

  let { chip, index, onclick }: { chip: MoodChip; index: number; onclick: () => void } = $props();

  let pool = $state<string[]>([]);
  let step = $state(0);
  let url = $derived(pool.length ? sizedArtworkUrl(pool[(step * 3) % pool.length], 160) : '');

  $effect(() => {
    const target = { browseId: chip.browseId, params: chip.params };
    const i = index;
    let interval: ReturnType<typeof setInterval> | undefined;
    // Staggered so ten mood pages don't load at once, and tiles change one after another.
    const load = setTimeout(() => {
      void fetchMoodShelves(target).then((shelves) => (pool = moodArtwork(shelves)));
    }, 200 + i * 250);
    const rotate = setTimeout(() => {
      if (renderGovernor.focused && renderGovernor.visible) step += 1;
      interval = setInterval(() => {
        if (renderGovernor.focused && renderGovernor.visible) step += 1;
      }, 10_000);
    }, 4000 + i * 700);
    return () => {
      clearTimeout(load);
      clearTimeout(rotate);
      clearInterval(interval);
    };
  });
</script>

<button type="button" class="mood-tile" style:--mood-tint={moodTint(index)} {onclick}>
  {#if url}
    {#key url}
      <img src={url} alt="" loading="lazy" decoding="async" class="mood-art" transition:fade={{ duration: 1400 }} />
    {/key}
  {/if}
  <span class="mood-shade"></span>
  <span class="mood-gloss"></span>
  <span class="mood-name">{translateBrowseCategory(chip.title)}</span>
</button>

<style>
  .mood-tile {
    position: relative;
    overflow: hidden;
    width: 100%;
    aspect-ratio: 1.72;
    min-height: 96px;
    max-height: 128px;
    border-radius: 12px;
    background: var(--mood-tint);
    box-shadow: 0 1px 0 rgb(255 255 255 / 12%) inset, 0 6px 18px rgb(0 0 0 / 28%);
    cursor: pointer;
    text-align: left;
    transition: transform var(--lw-motion-fast) var(--ease-wave);
  }
  .mood-art {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    object-fit: cover;
    opacity: 0.5;
  }
  /* Tint melts the cover into the tile and deepens toward the label so it stays readable. */
  .mood-shade {
    position: absolute;
    inset: 0;
    background: linear-gradient(
      135deg,
      color-mix(in srgb, var(--mood-tint) 45%, transparent),
      color-mix(in srgb, color-mix(in srgb, var(--mood-tint) 45%, #000) 80%, transparent)
    );
  }
  .mood-gloss {
    position: absolute;
    inset: 0;
    background: linear-gradient(160deg, rgb(255 255 255 / 18%), rgb(255 255 255 / 0%) 45%);
    pointer-events: none;
  }
  .mood-name {
    position: absolute;
    right: 12px;
    bottom: 12px;
    left: 12px;
    display: -webkit-box;
    overflow: hidden;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    color: #fff;
    font-size: 16px;
    font-weight: 700;
    line-height: 1.15;
    text-shadow: 0 1px 4px rgb(0 0 0 / 35%);
  }
  .mood-tile:focus-visible {
    outline: 2px solid var(--lw-focus-ring, var(--lw-accent));
    outline-offset: 2px;
  }
  .mood-tile:active {
    transform: scale(calc(1 - 0.02 * var(--lw-motion-factor)));
  }
  @media (hover: hover) and (pointer: fine) {
    .mood-tile:hover {
      z-index: 1;
      transform: scale(calc(1 + 0.05 * var(--lw-motion-factor)));
      box-shadow: 0 1px 0 rgb(255 255 255 / 16%) inset, 0 10px 26px rgb(0 0 0 / 38%);
    }
  }
</style>
