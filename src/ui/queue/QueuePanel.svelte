<script lang="ts">
  import { windowState } from '$src/app/window.svelte';
  import { formatDuration, playerStore } from '$src/state/player.svelte';
  import Artwork from '$src/ui/components/Artwork.svelte';
  import { contextMenu } from '$src/ui/components/contextMenuState.svelte';
  import { waveTooltip } from '$src/ui/components/tooltip';
  import { waveSmoothScroll } from '$src/ui/theme/smoothScroll';
  import WaveHaze from '$src/ui/theme/WaveHaze.svelte';
  import WaveIcon from '$src/ui/theme/WaveIcon.svelte';

  let locked = $state(false);
  let listEl = $state<HTMLDivElement | null>(null);

  let current = $derived(playerStore.currentTrack);
  let upcoming = $derived(playerStore.queue.slice(playerStore.currentIndex + 1));
  let base = $derived(playerStore.currentIndex + 1);

  // Pointer-driven reorder. HTML5 drag-and-drop is swallowed on Windows while Tauri's native
  // file-drop handler is on, which is why dragging rows used to do nothing.
  interface Drag {
    from: number; // offset in `upcoming`
    pointerId: number;
    startY: number;
    dy: number;
    to: number; // offset the dragged row will land on
    rowH: number;
  }
  let drag = $state<Drag | null>(null);
  let autoScroll = 0;

  function startDrag(offset: number, e: PointerEvent) {
    if (locked || e.button !== 0) return;
    e.preventDefault();
    const row = (e.currentTarget as HTMLElement).closest<HTMLElement>('[data-queue-row]');
    const next = row?.nextElementSibling as HTMLElement | null;
    // Row pitch includes the gap between rows.
    const rowH = row ? (next ? next.getBoundingClientRect().top - row.getBoundingClientRect().top : row.offsetHeight) : 50;
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    drag = { from: offset, pointerId: e.pointerId, startY: e.clientY, dy: 0, to: offset, rowH };
  }

  function moveDrag(e: PointerEvent) {
    if (!drag || e.pointerId !== drag.pointerId) return;
    drag.dy = e.clientY - drag.startY;
    drag.to = Math.max(0, Math.min(upcoming.length - 1, Math.round(drag.from + drag.dy / drag.rowH)));
    // Auto-scroll when the pointer nears the list edges.
    const box = listEl?.getBoundingClientRect();
    cancelAnimationFrame(autoScroll);
    if (box && listEl) {
      const edge = 40;
      const speed = e.clientY < box.top + edge ? -8 : e.clientY > box.bottom - edge ? 8 : 0;
      if (speed) {
        const el = listEl;
        const tick = () => {
          if (!drag) return;
          el.scrollTop += speed;
          autoScroll = requestAnimationFrame(tick);
        };
        autoScroll = requestAnimationFrame(tick);
      }
    }
  }

  function endDrag(e: PointerEvent) {
    if (!drag || e.pointerId !== drag.pointerId) return;
    cancelAnimationFrame(autoScroll);
    const { from, to } = drag;
    drag = null;
    if (to !== from) playerStore.moveQueueItem(base + from, base + to);
  }

  function keyMove(offset: number, e: KeyboardEvent) {
    if (locked) return;
    const delta = e.key === 'ArrowUp' ? -1 : e.key === 'ArrowDown' ? 1 : 0;
    if (!delta) return;
    e.preventDefault();
    const to = offset + delta;
    if (to < 0 || to >= upcoming.length) return;
    playerStore.moveQueueItem(base + offset, base + to);
    // Keep focus on the moved row's handle.
    requestAnimationFrame(() => listEl?.querySelectorAll<HTMLElement>('[data-queue-grip]')[to]?.focus());
  }

  /** Visual offset for each row while dragging: the dragged row follows the pointer,
      the rows it passes slide out of its way. */
  function shift(offset: number): number {
    if (!drag) return 0;
    if (offset === drag.from) return drag.dy;
    const { from, to, rowH } = drag;
    if (from < offset && offset <= to) return -rowH;
    if (to <= offset && offset < from) return rowH;
    return 0;
  }
</script>

<WaveHaze
  level="l2"
  panel
  dataLw="queue-panel"
  class="flex h-full w-[min(360px,100vw)] shrink-0 flex-col border-l border-[var(--lw-divider)] bg-[var(--lw-panel-translucent)] shadow-[var(--lw-shadow-panel)]"
>
  <div class="flex items-center justify-between px-4 pt-3.5 pb-1">
    <h2 class="text-[18px] font-bold tracking-[-0.2px] text-[var(--lw-text-primary)]">Queue</h2>
    <button
      type="button"
      use:waveTooltip={'Close queue'}
      onclick={() => windowState.closeRightPanel()}
      aria-label="Close queue"
      class="flex h-7 w-7 cursor-pointer items-center justify-center rounded-[6px] text-[var(--lw-text-secondary)] hover:bg-[var(--lw-wash-hover)] hover:text-[var(--lw-text-primary)]"
    >
      <WaveIcon name="close" size={12} />
    </button>
  </div>

  {#if current}
    <div class="mt-2 px-4">
      <div class="text-[9.5px] font-bold tracking-[1px] text-[var(--lw-text-tertiary)] uppercase">Now playing</div>
      <div
        role="button"
        tabindex="0"
        oncontextmenu={(e) => contextMenu.showForTrack(e, current)}
        class="mt-1.5 flex h-[52px] items-center gap-2.5 rounded-[12px] bg-[var(--lw-accent-subtle)] px-2"
      >
        <Artwork src={current.artworkUrl} label={current.title} artist={current.artist} kind="track" size={38} radius={8} />
        <div class="min-w-0 flex-1">
          <div class="truncate text-[13px] font-semibold text-[var(--lw-accent-ink)]">{current.title}</div>
          <div class="truncate text-[11.5px] text-[var(--lw-text-secondary)]">{current.artist}</div>
        </div>
        <!-- Same indicator as track rows: bars, frozen while paused (Flutter WaveEqDots). -->
        <span class="lw-eq-bars mr-1.5" class:paused={!playerStore.isPlaying} role="img" aria-label={playerStore.isPlaying ? 'Playing' : 'Paused'}>
          <span></span><span></span><span></span>
        </span>
      </div>
    </div>
    <div class="mx-4 my-2.5 h-px bg-[var(--lw-divider)]"></div>
  {/if}

  <div class="flex items-center px-4 pb-1">
    <span class="text-[9.5px] font-bold tracking-[1px] text-[var(--lw-text-tertiary)] uppercase tabular-nums">
      Up next · {upcoming.length}
    </span>
    <div class="flex-1"></div>
    <button
      type="button"
      use:waveTooltip={locked ? 'Allow reordering and removing' : 'Lock the order (no drag or remove)'}
      onclick={() => (locked = !locked)}
      class="flex cursor-pointer items-center gap-1 rounded-[6px] px-2 py-0.5 text-[11px] font-semibold text-[var(--lw-text-secondary)] hover:bg-[var(--lw-wash-hover)] hover:text-[var(--lw-text-primary)]"
    >
      <WaveIcon name={locked ? 'unlock' : 'lock'} size={11} />
      {locked ? 'Unlock' : 'Lock'}
    </button>
    <button
      type="button"
      use:waveTooltip={'Clear upcoming tracks'}
      disabled={locked || upcoming.length === 0}
      onclick={() => playerStore.clearUpcoming()}
      class="ml-1.5 cursor-pointer rounded-[6px] px-2 py-0.5 text-[11px] font-semibold text-[var(--lw-accent-ink)] hover:bg-[var(--lw-wash-hover)] disabled:cursor-default disabled:opacity-35"
    >
      Clear
    </button>
  </div>

  <div bind:this={listEl} use:waveSmoothScroll class="lw-scroll flex-1 px-2 pb-3" class:dragging={drag !== null} role="list" aria-label="Up next">
    {#if upcoming.length === 0}
      <div class="grid justify-items-center gap-2 px-5 py-12 text-center">
        <span class="grid h-10 w-10 place-items-center rounded-[10px] border border-[var(--lw-outline)] bg-[var(--lw-surface-raised)] text-[var(--lw-accent-ink)]">
          <WaveIcon name="queue" size={18} />
        </span>
        <p class="text-[14px] font-semibold text-[var(--lw-text-primary)]">
          {current ? 'Queue ends here' : 'Your queue is empty'}
        </p>
        <p class="text-[12px] text-[var(--lw-text-secondary)]">Add a track to listen to it next.</p>
      </div>
    {:else}
      {#each upcoming as track, offset (track.id + '-' + offset)}
        {@const lifted = drag?.from === offset}
        <div
          data-queue-row
          role="listitem"
          oncontextmenu={(e) =>
            contextMenu.showForTrack(e, track, {
              removeLabel: 'Remove from queue',
              onRemove: () => playerStore.removeFromQueue(base + offset),
            })}
          class="queue-row group mb-0.5 flex h-[50px] items-center gap-1.5 rounded-[10px] pr-1 pl-0.5"
          class:lifted
          style:transform={drag ? `translateY(${shift(offset)}px)` : undefined}
        >
          {#if !locked}
            <button
              type="button"
              data-queue-grip
              aria-label={`Reorder ${track.title}. Use arrow keys to move.`}
              use:waveTooltip={'Drag to reorder'}
              onpointerdown={(e) => startDrag(offset, e)}
              onpointermove={moveDrag}
              onpointerup={endDrag}
              onpointercancel={endDrag}
              onkeydown={(e) => keyMove(offset, e)}
              class="queue-grip flex h-9 w-5 shrink-0 cursor-grab touch-none items-center justify-center rounded-[6px] text-[var(--lw-text-tertiary)] active:cursor-grabbing"
            >
              <WaveIcon name="gripper" size={12} />
            </button>
          {:else}
            <span class="w-1.5 shrink-0"></span>
          {/if}

          <button
            type="button"
            onclick={() => playerStore.playTrack(track)}
            class="flex min-w-0 flex-1 cursor-pointer items-center gap-2.5 text-left"
          >
            <Artwork src={track.artworkUrl} label={track.title} artist={track.artist} kind="track" size={38} radius={8} />
            <span class="min-w-0 flex-1">
              <span class="block truncate text-[13px] font-semibold text-[var(--lw-text-primary)]">{track.title}</span>
              <span class="block truncate text-[11.5px] text-[var(--lw-text-secondary)]">{track.artist}</span>
            </span>
          </button>

          <span class="relative flex h-7 w-11 shrink-0 items-center justify-end">
            {#if track.durationSec > 0}
              <span class="queue-duration text-[11px] text-[var(--lw-text-tertiary)] tabular-nums">{formatDuration(track.durationSec)}</span>
            {/if}
            {#if !locked}
              <button
                type="button"
                use:waveTooltip={'Remove from queue'}
                onclick={() => playerStore.removeFromQueue(base + offset)}
                aria-label="Remove from queue"
                class="queue-remove absolute right-0 flex h-7 w-7 cursor-pointer items-center justify-center rounded-[6px] text-[var(--lw-text-tertiary)] hover:bg-[var(--lw-wash-pressed)] hover:text-[var(--lw-danger)]"
              >
                <WaveIcon name="close" size={12} />
              </button>
            {/if}
          </span>
        </div>
      {/each}
    {/if}
  </div>
</WaveHaze>

<style>
  .queue-row {
    transition:
      background-color var(--lw-motion-fast) var(--ease-wave),
      transform var(--lw-motion-fast) var(--ease-wave);
  }
  .queue-row:hover,
  .queue-row:focus-within {
    background: var(--lw-wash-hover);
  }
  /* Rows glide out of the way; the lifted row tracks the pointer without lag. */
  .queue-row.lifted {
    position: relative;
    z-index: 2;
    background: var(--lw-surface-raised);
    box-shadow: var(--lw-shadow-lift, 0 6px 20px rgb(0 0 0 / 35%));
    transition: background-color var(--lw-motion-fast) var(--ease-wave);
  }
  .dragging .queue-row:not(.lifted):hover {
    background: transparent;
  }

  /* Grip and remove only show on hover/focus: no permanent bars down the list. */
  .queue-grip,
  .queue-remove {
    opacity: 0;
    transition: opacity var(--lw-motion-fast) ease;
  }
  .queue-row:hover .queue-grip,
  .queue-row:focus-within .queue-grip,
  .queue-row.lifted .queue-grip,
  .queue-row:hover .queue-remove,
  .queue-remove:focus-visible {
    opacity: 1;
  }
  .queue-row:hover .queue-duration {
    opacity: 0;
  }
  .queue-grip:hover {
    background: var(--lw-wash-hover);
    color: var(--lw-text-primary);
  }

  @media (prefers-reduced-motion: reduce) {
    .queue-row {
      transition: background-color var(--lw-motion-fast) ease;
    }
  }
</style>
