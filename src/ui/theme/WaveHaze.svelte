<script lang="ts">
  import type { Snippet } from 'svelte';
  import { resolveHazeBlur, type LwHazeLevel } from './haze.svelte';

  interface Props {
    level?: LwHazeLevel;
    enableBlur?: boolean;
    class?: string;
    dataLw?: string;
    /** Side panels painted with --lw-panel-translucent: go opaque when blur is off. */
    panel?: boolean;
    children?: Snippet;
  }

  let {
    level = 'l1',
    enableBlur = true,
    class: className = '',
    dataLw,
    panel = false,
    children,
  }: Props = $props();

  let blurPx = $derived(resolveHazeBlur(level, enableBlur));
  // A translucent panel only reads as glass when the page behind it is blurred. With blur
  // off (plugin themes, performance mode, solid material) an opaque backing goes under the
  // panel's own colour, so text behind can't ghost through.
  let solid = $derived(panel && level !== 'l0' && blurPx === 0);
</script>

<div
  data-lw={dataLw}
  data-haze-level={level}
  data-haze-solid={solid || undefined}
  class={className}
  style:backdrop-filter={blurPx > 0 ? `blur(${blurPx}px) saturate(1.15)` : undefined}
  style:-webkit-backdrop-filter={blurPx > 0 ? `blur(${blurPx}px) saturate(1.15)` : undefined}
>
  {#if solid}<span class="haze-backing" aria-hidden="true"></span>{/if}
  {@render children?.()}
</div>

<style>
  [data-haze-solid] {
    position: relative;
    isolation: isolate;
  }

  /* Sits above the element's own (translucent) background but below its content. */
  .haze-backing {
    position: absolute;
    inset: 0;
    z-index: -1;
    border-radius: inherit;
    background:
      linear-gradient(var(--lw-panel-translucent), var(--lw-panel-translucent)),
      var(--lw-bg-deep, #0b0b0f);
    pointer-events: none;
  }
</style>
