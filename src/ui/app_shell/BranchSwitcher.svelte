<script lang="ts">
  import type { Snippet } from 'svelte';
  import { waveSmoothScroll } from '$src/ui/theme/smoothScroll';

  interface Props {
    routeKey: string;
    hasDockSpacer?: boolean;
    fillHeight?: boolean;
    enterAnimation?: 'route' | 'player';
    children: Snippet;
  }

  let {
    routeKey,
    hasDockSpacer = false,
    fillHeight = false,
    enterAnimation = fillHeight ? 'player' : 'route',
    children,
  }: Props = $props();

  let scroller = $state<HTMLDivElement | null>(null);
  const savedScroll = new Map<string, number>();
  let lastKey = '';

  $effect(() => {
    const el = scroller;
    const key = routeKey;
    if (!el) return;
    if (lastKey && lastKey !== key) {
      savedScroll.set(lastKey, el.scrollTop);
    }
    lastKey = key;
    const restoreY = savedScroll.get(key) ?? 0;
    const dpr = window.devicePixelRatio || 1;
    const zoom = parseFloat(document.documentElement.style.getPropertyValue('--lw-ui-scale')) || 1;
    const scale = dpr * zoom;
    const snappedY = Math.round(restoreY * scale) / scale;
    const frame = requestAnimationFrame(() => {
      el.scrollTop = snappedY;
    });
    return () => cancelAnimationFrame(frame);
  });

  function onScroll() {
    if (scroller && routeKey) {
      savedScroll.set(routeKey, scroller.scrollTop);
    }
  }
</script>

<div
  bind:this={scroller}
  onscroll={onScroll}
  use:waveSmoothScroll={{ axis: 'y', resetKey: routeKey }}
  class="{fillHeight ? 'overflow-hidden fill-height' : 'lw-scroll'} stage-scroll relative z-10 h-full w-full"
>
  {#key routeKey}
    <div
      class="w-full {enterAnimation === 'player' ? 'lw-player-enter' : 'lw-route-enter'} {fillHeight ? 'h-full overflow-hidden' : 'min-h-full'}"
      style:padding-bottom={hasDockSpacer ? 'var(--lw-dock-h, 68px)' : undefined}
    >
      {@render children()}
    </div>
  {/key}
</div>

<style>
  .stage-scroll {
    overscroll-behavior: contain;
    will-change: scroll-position;
  }

  .stage-scroll.fill-height {
    will-change: opacity;
  }
</style>
