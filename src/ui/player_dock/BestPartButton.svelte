<script lang="ts">
  import { untrack } from 'svelte';
  import { playerStore } from '$src/state/player.svelte';
  import { songMoments } from '$src/state/songMoments.svelte';
  import WaveIcon from '$src/ui/theme/WaveIcon.svelte';

  const SHOWN_FOR_SEC = 10;

  $effect(() => {
    void playerStore.currentTrack?.videoId;
    untrack(() => void songMoments.load(playerStore.currentTrack));
  });

  let bestPart = $derived(songMoments.bestPartSec);
  let shown = $derived(bestPart !== null && playerStore.isPlaying && playerStore.positionSec < SHOWN_FOR_SEC);
</script>

{#if shown && bestPart !== null}
  <button type="button" class="best-part" onclick={() => playerStore.seek(bestPart)}>
    <WaveIcon name="sparkles" size={13} /> Best part
  </button>
{/if}

<style>
  .best-part {
    position: absolute;
    z-index: 30;
    bottom: calc(100% + 10px);
    left: 50%;
    display: flex;
    width: 104px;
    height: 32px;
    align-items: center;
    justify-content: center;
    gap: 6px;
    margin-left: -52px;
    border-radius: 16px;
    background: var(--lw-accent);
    box-shadow: var(--lw-shadow-flyout);
    color: var(--lw-on-accent);
    cursor: pointer;
    font-size: 12.5px;
    font-weight: 700;
    pointer-events: auto;
  }
</style>
