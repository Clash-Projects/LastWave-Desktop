<script lang="ts">
  import type { Snippet } from 'svelte';
  import { settingsStore } from '$src/state/settings.svelte';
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

  let baseBlur = $derived(resolveHazeBlur(level, enableBlur));
  // Glass mode: Apple-style material — a deeper blur with rich saturation reads as smooth frosted
  // glass; the light 1.15 saturation looked grey and gritty over the cover.
  let liquid = $derived(settingsStore.liquidGlass && baseBlur > 0);
  let glass = $derived((settingsStore.glassmorphism || settingsStore.liquidGlass) && baseBlur > 0);
  let blurPx = $derived(
    liquid
      ? settingsStore.platform === 'linux'
        ? baseBlur
        : Math.round(baseBlur * 1.65)
      : glass
        ? Math.round(baseBlur * 1.5)
        : baseBlur
  );
  let filter = $derived(
    blurPx > 0
      ? liquid
        ? `blur(${blurPx}px) saturate(1.9) brightness(1.03)`
        : `blur(${blurPx}px) saturate(${glass ? 1.8 : 1.15})`
      : undefined
  );
  // A translucent panel only reads as glass when the page behind it is blurred. With blur
  // off (plugin themes, performance mode, solid material) an opaque backing goes under the
  // panel's own colour, so text behind can't ghost through.
  let solid = $derived(panel && level !== 'l0' && blurPx === 0);
</script>

<div
  data-lw={dataLw}
  data-haze-level={level}
  data-haze-solid={solid || undefined}
  data-liquid-glass-surface={liquid || undefined}
  class={className}
  style:backdrop-filter={filter}
  style:-webkit-backdrop-filter={filter}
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
