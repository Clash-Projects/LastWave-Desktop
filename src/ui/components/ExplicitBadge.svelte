<script lang="ts">
  import { isExplicit } from '$src/state/songFacts';
  import type { Track } from '$src/state/types';

  let { track }: { track: Track } = $props();
</script>

{#if isExplicit(track)}
  <span
    role="img"
    aria-label="Explicit"
    class="ml-1 inline-flex h-[15px] w-[15px] shrink-0 items-center justify-center rounded-[3px] bg-current/20 align-[-2px] text-[9.5px] leading-none font-bold"
  >E</span>
{/if}
