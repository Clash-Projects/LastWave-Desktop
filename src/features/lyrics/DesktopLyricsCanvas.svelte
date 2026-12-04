<script lang="ts">
  import { featuresStore } from '$src/state/features.svelte';
  import { playerStore } from '$src/state/player.svelte';
  import WaveHaze from '$src/ui/theme/WaveHaze.svelte';
  import { activeLineIndex } from './lyricAdapter';

  let track = $derived(playerStore.currentTrack);
  let doc = $derived(track ? featuresStore.getLyrics(track.id) : null);
  let offsetMs = $derived(track ? featuresStore.getLyricsOffset(track.id) : 0);
  let posMs = $derived(playerStore.positionSec * 1000 - offsetMs);
  let lastHintIdx = -1;
  let activeIdx = $derived.by(() => {
    if (!doc) {
      lastHintIdx = -1;
      return -1;
    }
    const idx = activeLineIndex(doc.lines, posMs, doc.synced, lastHintIdx);
    lastHintIdx = idx;
    return idx;
  });
  let activeLine = $derived(doc && activeIdx >= 0 ? (doc.lines[activeIdx] ?? null) : null);
</script>

{#if activeLine}
  <WaveHaze
    level="l3"
    class="rounded-[12px] border border-[var(--lw-outline)] bg-[var(--lw-panel-translucent)] px-5 py-3 text-center shadow-[var(--lw-shadow-flyout)]"
  >
    {#key activeIdx}
      <div dir="auto" class="text-[18px] font-bold text-[var(--lw-text-primary)]">{activeLine.text}</div>
      {#if featuresStore.showRomanized && activeLine.romanized}
        <div dir="ltr" class="mt-0.5 text-[12px] italic tracking-[0.01em] text-[var(--lw-text-tertiary)]">{activeLine.romanized}</div>
      {/if}
      {#if featuresStore.showTranslation && activeLine.translation}
        <div
          dir="ltr"
          class="{featuresStore.showRomanized && activeLine.romanized ? 'mt-1' : 'mt-0.5'} text-[13px] font-medium"
          style:color="color-mix(in srgb, var(--lw-accent-ink) 30%, var(--lw-text-primary))"
        >
          {activeLine.translation}
        </div>
      {/if}
    {/key}
  </WaveHaze>
{/if}
