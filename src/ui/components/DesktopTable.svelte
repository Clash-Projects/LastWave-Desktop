<script lang="ts">
  import { createVirtualizer } from '@tanstack/svelte-virtual';
  import { untrack } from 'svelte';
  import { get } from 'svelte/store';
  import { playTrackNow, toggleTracksLike } from '$src/app/trackActions';
  import { featuresStore } from '$src/state/features.svelte';
  import { libraryStore } from '$src/state/library.svelte';
  import { playerStore } from '$src/state/player.svelte';
  import { selectionScope, trackClipboard } from '$src/state/trackClipboard.svelte';
  import type { Track } from '$src/state/types';
  import { waveSmoothScroll } from '$src/ui/theme/smoothScroll';
  import WaveIcon from '$src/ui/theme/WaveIcon.svelte';
  import {
    applyMarqueeSelection,
    computeMarqueeRect,
    computeVirtualRowBounds,
    DRAG_THRESHOLD_PX,
    findIntersectingIndices,
    selectAllKeys,
    type MarqueeSelectionMode,
    type RowVerticalBound,
  } from './tableSelection';
  import TrackRow from './TrackRow.svelte';

  type SortCol = 'none' | 'title' | 'album' | 'duration';
  type SortDir = 'asc' | 'desc';

  interface Props {
    tracks: Track[];
    showAlbum?: boolean;
    showQuality?: boolean;
    maxHeight?: string;
    selectionLabel?: string;
    removeLabel?: string;
    onRemove?: (track: Track, index: number) => void;
    onRemoveMany?: (entries: Array<{ track: Track; originalIndex: number }>) => void;
    onPaste?: (tracks: Track[]) => Promise<void> | void;
    onPlay?: (track: Track, list: Track[]) => void;
  }

  let {
    tracks,
    showAlbum = true,
    showQuality = false,
    maxHeight,
    selectionLabel = '',
    removeLabel,
    onRemove,
    onRemoveMany,
    onPaste,
    onPlay = playTrackNow,
  }: Props = $props();

  const scopeId = `desktop-table-${Math.random().toString(36).slice(2, 10)}`;

  let tableEl = $state<HTMLDivElement | null>(null);
  let scrollEl = $state<HTMLDivElement | null>(null);
  let listEl = $state<HTMLDivElement | null>(null);
  let listContentEl = $state<HTMLDivElement | null>(null);
  let scrollMargin = $state(0);
  let sortCol = $state<SortCol>('none');
  let sortDir = $state<SortDir>('asc');
  let animateRows = $state(true);
  let focusedIndex = $state(-1);
  let anchorIndex = $state(-1);
  let selectedKeys = $state<Set<string>>(new Set());
  let marquee = $state<{ left: number; top: number; width: number; height: number } | null>(null);
  let isMarqueeDragging = $state(false);
  let frozenToolbarVisible = $state<boolean | null>(null);
  let suppressNextClick = false;

  interface DragSession {
    pointerId: number;
    startClientX: number;
    startClientY: number;
    lastClientX: number;
    lastClientY: number;
    anchorContentX: number;
    anchorContentY: number;
    mode: MarqueeSelectionMode;
    baseKeys: Set<string>;
    rowBounds: RowVerticalBound[];
    active: boolean;
    autoScrollRaf: number;
  }

  let dragSession: DragSession | null = null;

  function trackKey(t: Track, idx: number): string {
    return `${t.id}::${idx}`;
  }

  let sortedEntries = $derived.by(() => {
    const resolveAll = showAlbum && (sortCol === 'album' || sortCol === 'duration');
    const mapped = tracks.map((track, originalIndex) => ({
      track: resolveAll ? libraryStore.trackWithMetadata(track) : track,
      originalIndex,
    }));
    if (sortCol === 'none') return mapped;
    const mul = sortDir === 'asc' ? 1 : -1;
    return [...mapped].sort((a, b) => {
      if (sortCol === 'title') {
        return mul * a.track.title.localeCompare(b.track.title);
      }
      if (sortCol === 'album') {
        return mul * (a.track.album || '').localeCompare(b.track.album || '');
      }
      return mul * (a.track.durationSec - b.track.durationSec);
    });
  });

  let sortedTracks = $derived(sortCol === 'none' ? tracks : sortedEntries.map((e) => e.track));
  let selectedEntries = $derived(
    selectedKeys.size === 0
      ? []
      : sortedEntries.filter((e, i) => selectedKeys.has(trackKey(e.track, i))),
  );
  let selectedTracks = $derived(selectedEntries.length === 0 ? [] : selectedEntries.map((e) => e.track));
  let showSelectionToolbar = $derived(
    frozenToolbarVisible !== null ? frozenToolbarVisible : selectedTracks.length >= 1,
  );
  let allSelectedLiked = $derived(
    selectedTracks.length > 0 && selectedTracks.every((t) => libraryStore.isLiked(t.id, t)),
  );
  let canRemove = $derived(Boolean(onRemove || onRemoveMany));

  function resolveTracksForAction(list: readonly Track[]): Track[] {
    if (!showAlbum || sortCol === 'album' || sortCol === 'duration') return [...list];
    return list.map((t) => libraryStore.trackWithMetadata(t));
  }

  function getActiveOrFocusedTracks(): Track[] {
    if (selectedTracks.length > 0) return selectedTracks;
    if (focusedIndex >= 0 && focusedIndex < sortedEntries.length) {
      return [sortedEntries[focusedIndex].track];
    }
    return [];
  }

  function removeSelectedEntries() {
    if (!canRemove) return;
    if (selectedEntries.length > 0) {
      const entries = [...selectedEntries];
      selectedKeys = new Set();
      if (onRemoveMany) {
        onRemoveMany(entries);
      } else if (onRemove) {
        entries
          .sort((a, b) => b.originalIndex - a.originalIndex)
          .forEach((entry) => onRemove(entry.track, entry.originalIndex));
      }
      return;
    }
    if (focusedIndex >= 0 && focusedIndex < sortedEntries.length) {
      const entry = sortedEntries[focusedIndex];
      if (onRemoveMany) onRemoveMany([entry]);
      else onRemove?.(entry.track, entry.originalIndex);
    }
  }

  function cycleSort(col: Exclude<SortCol, 'none'>) {
    animateRows = false;
    if (sortCol !== col) {
      sortCol = col;
      sortDir = 'asc';
    } else if (sortDir === 'asc') {
      sortDir = 'desc';
    } else {
      sortCol = 'none';
    }
    selectedKeys = new Set();
    focusedIndex = -1;
  }

  function handleRowClick(index: number, e: MouseEvent) {
    if (suppressNextClick) {
      e.preventDefault();
      e.stopPropagation();
      return;
    }
    const key = trackKey(sortedEntries[index].track, index);
    if (e.shiftKey && anchorIndex >= 0) {
      const next = new Set(selectedKeys);
      const lo = Math.min(anchorIndex, index);
      const hi = Math.max(anchorIndex, index);
      for (let i = lo; i <= hi; i++) {
        next.add(trackKey(sortedEntries[i].track, i));
      }
      selectedKeys = next;
      focusedIndex = index;
      return;
    }
    if (e.ctrlKey || e.metaKey) {
      const next = new Set(selectedKeys);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      selectedKeys = next;
      anchorIndex = index;
      focusedIndex = index;
      return;
    }
    selectedKeys = new Set();
    anchorIndex = index;
    focusedIndex = index;
    const rowTrack = showAlbum && sortCol !== 'album' && sortCol !== 'duration'
      ? libraryStore.trackWithMetadata(sortedEntries[index].track)
      : sortedEntries[index].track;
    onPlay(rowTrack, resolveTracksForAction(sortedTracks));
  }

  function handleTableKeydown(e: KeyboardEvent) {
    if (sortedEntries.length === 0) return;
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      const delta = e.key === 'ArrowDown' ? 1 : -1;
      const next =
        focusedIndex < 0
          ? 0
          : Math.max(0, Math.min(sortedEntries.length - 1, focusedIndex + delta));
      focusedIndex = next;
      if (virtualizer && useVirtual) {
        $virtualizer?.scrollToIndex(next, { align: 'auto' });
      } else {
        tableEl?.querySelector<HTMLElement>(`[data-row-index="${next}"]`)?.scrollIntoView({
          block: 'nearest',
        });
      }
    } else if (e.key === 'Enter' && focusedIndex >= 0 && focusedIndex < sortedEntries.length) {
      if (document.activeElement === tableEl) {
        e.preventDefault();
        const rowTrack = showAlbum && sortCol !== 'album' && sortCol !== 'duration'
          ? libraryStore.trackWithMetadata(sortedEntries[focusedIndex].track)
          : sortedEntries[focusedIndex].track;
        onPlay(rowTrack, resolveTracksForAction(sortedTracks));
      }
    } else if (e.key === 'Delete' && !e.shiftKey && canRemove && (selectedEntries.length > 0 || (focusedIndex >= 0 && focusedIndex < sortedEntries.length))) {
      e.preventDefault();
      removeSelectedEntries();
    } else if (e.key === 'Escape' && selectedKeys.size > 0) {
      selectedKeys = new Set();
    }
  }

  function getContentCoords(clientX: number, clientY: number): { x: number; y: number } | null {
    if (!listContentEl) return null;
    const rect = listContentEl.getBoundingClientRect();
    const scale = listContentEl.offsetWidth > 0 && rect.width > 0 ? rect.width / listContentEl.offsetWidth : 1;
    const maxW = Math.max(0, listContentEl.offsetWidth);
    const maxH = Math.max(0, listContentEl.offsetHeight);
    return {
      x: Math.max(0, Math.min(maxW, (clientX - rect.left) / scale)),
      y: Math.max(0, Math.min(maxH, (clientY - rect.top) / scale)),
    };
  }

  function snapshotRowBounds(): RowVerticalBound[] {
    if (useVirtual) {
      return computeVirtualRowBounds(sortedEntries.length, 54);
    }
    if (!listContentEl) return [];
    const bounds: RowVerticalBound[] = [];
    const rows = listContentEl.querySelectorAll<HTMLElement>('[data-row-index]');
    for (const row of rows) {
      const idx = Number(row.dataset.rowIndex);
      if (!Number.isFinite(idx)) continue;
      bounds.push({
        index: idx,
        top: row.offsetTop,
        bottom: row.offsetTop + row.offsetHeight,
      });
    }
    return bounds;
  }

  function updateMarqueeSelection(session: DragSession) {
    const cur = getContentCoords(session.lastClientX, session.lastClientY);
    if (!cur) return;
    const rect = computeMarqueeRect(session.anchorContentX, session.anchorContentY, cur.x, cur.y);
    marquee = {
      left: rect.left,
      top: rect.top,
      width: rect.width,
      height: rect.height,
    };
    const hits = findIntersectingIndices(session.rowBounds, rect.top, rect.bottom);
    selectedKeys = applyMarqueeSelection(
      session.baseKeys,
      hits,
      (idx) => trackKey(sortedEntries[idx].track, idx),
      session.mode,
    );
    if (hits.length > 0) {
      anchorIndex = hits[0];
      focusedIndex = hits[hits.length - 1];
    }
  }

  function stopAutoScroll(session: DragSession) {
    if (session.autoScrollRaf) {
      cancelAnimationFrame(session.autoScrollRaf);
      session.autoScrollRaf = 0;
    }
  }

  function tickAutoScroll(session: DragSession) {
    if (!dragSession || dragSession !== session || !session.active) return;
    const scroller = effectiveScrollEl;
    if (!scroller) return;
    const box = scroller.getBoundingClientRect();
    const edge = 44;
    let delta = 0;
    if (session.lastClientY < box.top + edge) {
      const ratio = Math.min(1, (box.top + edge - session.lastClientY) / edge);
      delta = -Math.ceil(4 + ratio * 14);
    } else if (session.lastClientY > box.bottom - edge) {
      const ratio = Math.min(1, (session.lastClientY - (box.bottom - edge)) / edge);
      delta = Math.ceil(4 + ratio * 14);
    }
    if (delta !== 0) {
      const prevTop = scroller.scrollTop;
      scroller.scrollTop += delta;
      if (scroller.scrollTop !== prevTop) {
        updateMarqueeSelection(session);
      }
      session.autoScrollRaf = requestAnimationFrame(() => tickAutoScroll(session));
    } else {
      session.autoScrollRaf = 0;
    }
  }

  function onListPointerDown(e: PointerEvent) {
    if (e.button !== 0 || sortedEntries.length === 0) return;
    const target = e.target instanceof Element ? e.target : null;
    if (target?.closest('button, a, input, textarea, select, [role="menuitem"]')) return;
    const start = getContentCoords(e.clientX, e.clientY);
    if (!start) return;

    const mode: MarqueeSelectionMode = e.shiftKey
      ? 'add'
      : e.ctrlKey || e.metaKey
        ? 'toggle'
        : 'replace';

    dragSession = {
      pointerId: e.pointerId,
      startClientX: e.clientX,
      startClientY: e.clientY,
      lastClientX: e.clientX,
      lastClientY: e.clientY,
      anchorContentX: start.x,
      anchorContentY: start.y,
      mode,
      baseKeys: new Set(selectedKeys),
      rowBounds: snapshotRowBounds(),
      active: false,
      autoScrollRaf: 0,
    };

    window.addEventListener('pointermove', onWindowPointerMove);
    window.addEventListener('pointerup', onWindowPointerUp);
    window.addEventListener('pointercancel', onWindowPointerUp);
  }

  function onWindowPointerMove(e: PointerEvent) {
    const session = dragSession;
    if (!session || e.pointerId !== session.pointerId) return;
    session.lastClientX = e.clientX;
    session.lastClientY = e.clientY;

    if (!session.active) {
      const dist = Math.hypot(e.clientX - session.startClientX, e.clientY - session.startClientY);
      if (dist < DRAG_THRESHOLD_PX) return;
      session.active = true;
      isMarqueeDragging = true;
      frozenToolbarVisible = selectedTracks.length >= 1;
      suppressNextClick = true;
      window.getSelection()?.removeAllRanges();
      tableEl?.focus({ preventScroll: true });
    }

    e.preventDefault();
    updateMarqueeSelection(session);
    if (!session.autoScrollRaf) {
      session.autoScrollRaf = requestAnimationFrame(() => tickAutoScroll(session));
    }
  }

  function cleanupDrag() {
    const session = dragSession;
    if (!session) return;
    stopAutoScroll(session);
    const wasActive = session.active;
    dragSession = null;
    marquee = null;
    isMarqueeDragging = false;
    frozenToolbarVisible = null;
    window.removeEventListener('pointermove', onWindowPointerMove);
    window.removeEventListener('pointerup', onWindowPointerUp);
    window.removeEventListener('pointercancel', onWindowPointerUp);
    if (wasActive) {
      requestAnimationFrame(() => {
        suppressNextClick = false;
      });
    } else {
      suppressNextClick = false;
    }
  }

  function onWindowPointerUp(e: PointerEvent) {
    if (!dragSession || e.pointerId !== dragSession.pointerId) return;
    cleanupDrag();
  }

  $effect(() => () => cleanupDrag());

  $effect(() => {
    return selectionScope.register({
      id: scopeId,
      element: () => tableEl,
      priority: 20,
      selectAll: () => {
        if (sortedEntries.length === 0) return false;
        selectedKeys = selectAllKeys(sortedEntries.length, (i) => trackKey(sortedEntries[i].track, i));
        anchorIndex = 0;
        focusedIndex = 0;
        tableEl?.focus({ preventScroll: true });
        return true;
      },
      getSelectedTracks: () => getActiveOrFocusedTracks(),
      clearSelection: () => {
        selectedKeys = new Set();
      },
      canPaste: () => Boolean(onPaste),
      onPaste: onPaste ? (copied) => onPaste(copied) : undefined,
    });
  });

  let useVirtual = $derived(sortedEntries.length > 40);
  let effectiveScrollEl = $derived(
    maxHeight ? scrollEl : ((tableEl?.closest('.lw-scroll') as HTMLDivElement | null) ?? null),
  );

  $effect(() => {
    if (!useVirtual || maxHeight || !listEl || !effectiveScrollEl) {
      scrollMargin = 0;
      return;
    }
    const scroller = effectiveScrollEl;
    const container = listEl;
    const measure = () => {
      const next = Math.max(
        0,
        Math.round(container.getBoundingClientRect().top - scroller.getBoundingClientRect().top + scroller.scrollTop),
      );
      if (next !== scrollMargin) scrollMargin = next;
    };
    measure();
    const ro = typeof ResizeObserver !== 'undefined' ? new ResizeObserver(measure) : null;
    ro?.observe(scroller);
    return () => ro?.disconnect();
  });

  // Created once per scroll element. Rebuilding it whenever the rows changed
  // (every album lookup that landed) re-rendered and re-measured the whole
  // table, which froze large playlists.
  let virtualizer = $derived(
    useVirtual && effectiveScrollEl
      ? untrack(() =>
          createVirtualizer<HTMLDivElement, HTMLDivElement>({
            count: sortedEntries.length,
            getScrollElement: () => effectiveScrollEl,
            estimateSize: () => 54,
            overscan: 8,
            scrollMargin: maxHeight ? 0 : scrollMargin,
          }),
        )
      : null,
  );

  $effect(() => {
    const v = virtualizer;
    const count = sortedEntries.length;
    const margin = maxHeight ? 0 : scrollMargin;
    if (!v) return;
    untrack(() => {
      const inst = get(v);
      if (inst.options.count !== count || inst.options.scrollMargin !== margin) {
        inst.setOptions({ count, scrollMargin: margin });
      }
    });
  });
</script>

<div
  bind:this={tableEl}
  data-lw="track-table"
  role="grid"
  tabindex="0"
  onkeydown={handleTableKeydown}
  class="w-full focus:outline-none {isMarqueeDragging ? 'select-none' : ''}"
>
  {#if showSelectionToolbar}
    <div class="mb-2 flex flex-wrap items-center justify-between gap-2 rounded-[8px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface-overlay)] px-3 py-1.5 text-[12px]">
      <span class="font-medium text-[var(--lw-text-primary)]">
        {selectedTracks.length} {selectedTracks.length === 1 ? 'track' : 'tracks'} selected
      </span>
      <div class="flex flex-wrap items-center gap-1.5">
        <button
          type="button"
          disabled={selectedTracks.length === 0}
          onclick={() => {
            const resolved = resolveTracksForAction(selectedTracks);
            onPlay(resolved[0], resolved);
          }}
          class="cursor-pointer rounded-[6px] px-2 py-0.5 font-medium text-[var(--lw-accent-ink)] hover:bg-[var(--lw-wash-hover)] disabled:opacity-45"
        >
          Play
        </button>
        <button
          type="button"
          disabled={selectedTracks.length === 0}
          onclick={() => {
            const resolved = resolveTracksForAction(selectedTracks);
            playerStore.addToQueueAll(resolved);
            featuresStore.showToast({
              title: resolved.length === 1 ? 'Added to queue' : `Added ${resolved.length} tracks to queue`,
              severity: 'info',
            });
            selectedKeys = new Set();
          }}
          class="cursor-pointer rounded-[6px] px-2 py-0.5 text-[var(--lw-text-secondary)] hover:bg-[var(--lw-wash-hover)] hover:text-[var(--lw-text-primary)] disabled:opacity-45"
        >
          Add to queue
        </button>
        <button
          type="button"
          disabled={selectedTracks.length === 0}
          onclick={() => toggleTracksLike(resolveTracksForAction(selectedTracks))}
          class="inline-flex cursor-pointer items-center gap-1 rounded-[6px] px-2 py-0.5 text-[var(--lw-text-secondary)] hover:bg-[var(--lw-wash-hover)] hover:text-[var(--lw-text-primary)] disabled:opacity-45"
        >
          <WaveIcon name="heart" size={12} filled={allSelectedLiked} class={allSelectedLiked ? 'text-[var(--lw-danger)]' : ''} />
          {allSelectedLiked ? 'Unlike' : 'Like'}
        </button>
        <button
          type="button"
          disabled={selectedTracks.length === 0}
          onclick={() => trackClipboard.copy(resolveTracksForAction(selectedTracks), selectionLabel)}
          class="cursor-pointer rounded-[6px] px-2 py-0.5 text-[var(--lw-text-secondary)] hover:bg-[var(--lw-wash-hover)] hover:text-[var(--lw-text-primary)] disabled:opacity-45"
        >
          Copy
        </button>
        {#if canRemove}
          <button
            type="button"
            onclick={removeSelectedEntries}
            class="cursor-pointer rounded-[6px] px-2 py-0.5 text-[var(--lw-text-secondary)] hover:bg-[var(--lw-wash-hover)] hover:text-[var(--lw-text-primary)]"
          >
            Remove
          </button>
        {/if}
        <button
          type="button"
          onclick={() => (selectedKeys = new Set())}
          class="cursor-pointer rounded-[6px] px-2 py-0.5 text-[var(--lw-text-tertiary)] hover:bg-[var(--lw-wash-hover)]"
        >
          Clear
        </button>
      </div>
    </div>
  {/if}

  <div class="flex items-center border-b border-[var(--lw-divider)] px-2 pb-2 text-[10px] font-bold tracking-[0.9px] text-[var(--lw-text-tertiary)] uppercase">
    <span class="w-[30px] shrink-0 text-center">#</span>
    <span class="w-[40px] shrink-0"></span>
    <button
      type="button"
      onclick={() => cycleSort('title')}
      class="ml-3 flex min-w-0 flex-[5] cursor-pointer items-center gap-1 text-left transition-colors hover:text-[var(--lw-text-primary)] {sortCol === 'title' ? 'text-[var(--lw-accent-ink)]' : ''}"
    >
      <span>Title</span>
      {#if sortCol === 'title'}
        <WaveIcon name={sortDir === 'asc' ? 'sortUp' : 'sortDown'} size={10} />
      {/if}
    </button>
    {#if showAlbum}
      <button
        type="button"
        onclick={() => cycleSort('album')}
        class="ml-3 hidden flex-[3] cursor-pointer items-center gap-1 text-left transition-colors hover:text-[var(--lw-text-primary)] md:flex {sortCol === 'album' ? 'text-[var(--lw-accent-ink)]' : ''}"
      >
        <span>Album</span>
        {#if sortCol === 'album'}
          <WaveIcon name={sortDir === 'asc' ? 'sortUp' : 'sortDown'} size={10} />
        {/if}
      </button>
    {/if}
    {#if showQuality}
      <span class="ml-2 hidden w-16 shrink-0 lg:block">Format</span>
    {/if}
    <button
      type="button"
      onclick={() => cycleSort('duration')}
      class="ml-2 flex w-[118px] shrink-0 cursor-pointer items-center justify-end gap-1 text-right transition-colors hover:text-[var(--lw-text-primary)] {sortCol === 'duration' ? 'text-[var(--lw-accent-ink)]' : ''}"
    >
      {#if sortCol === 'duration'}
        <WaveIcon name={sortDir === 'asc' ? 'sortUp' : 'sortDown'} size={10} />
      {/if}
      <span>Time</span>
    </button>
  </div>

  {#if useVirtual}
    {#if maxHeight}
      <div
        bind:this={scrollEl}
        use:waveSmoothScroll
        onpointerdown={onListPointerDown}
        class="lw-scroll relative mt-1"
        style:max-height={maxHeight}
      >
        {#if virtualizer}
          {@const items = $virtualizer?.getVirtualItems() ?? []}
          {@const totalHeight = $virtualizer?.getTotalSize() ?? 0}
          <div bind:this={listContentEl} class="relative w-full" style:height="{totalHeight}px" style="contain: layout style;">
            {#each items as row (row.key)}
              {@const entry = sortedEntries[row.index]}
              {@const rowTrack = showAlbum && sortCol !== 'album' && sortCol !== 'duration' ? libraryStore.trackWithMetadata(entry.track) : entry.track}
              {@const rowSelected = selectedKeys.size > 0 && selectedKeys.has(trackKey(entry.track, row.index))}
              <div
                data-row-index={row.index}
                class="absolute top-0 left-0 w-full"
                style:transform="translateY({row.start}px)"
              >
                <TrackRow
                  track={rowTrack}
                  index={row.index}
                  list={sortedTracks}
                  {showAlbum}
                  {showQuality}
                  selected={rowSelected}
                  focused={focusedIndex === row.index}
                  selectedTracks={rowSelected && selectedTracks.length > 1 ? selectedTracks : undefined}
                  {removeLabel}
                  onRemove={onRemove ? () => onRemove(rowTrack, entry.originalIndex) : undefined}
                  onRemoveMany={rowSelected && selectedTracks.length > 1 && canRemove ? removeSelectedEntries : undefined}
                  onRowClick={(e) => handleRowClick(row.index, e)}
                  onPlay={() => onPlay(rowTrack, resolveTracksForAction(sortedTracks))}
                />
              </div>
            {/each}
            {#if marquee}
              <div
                aria-hidden="true"
                data-lw="marquee-box"
                class="pointer-events-none absolute z-20 rounded-[6px] border border-[var(--lw-accent)] bg-[var(--lw-accent)]/16"
                style:left="{marquee.left}px"
                style:top="{marquee.top}px"
                style:width="{marquee.width}px"
                style:height="{marquee.height}px"
              ></div>
            {/if}
          </div>
        {:else}
          <div class="w-full" style:height="{sortedEntries.length * 54}px"></div>
        {/if}
      </div>
    {:else}
      <div bind:this={listEl} onpointerdown={onListPointerDown} class="mt-1">
        {#if virtualizer}
          {@const items = $virtualizer?.getVirtualItems() ?? []}
          {@const totalHeight = $virtualizer?.getTotalSize() ?? 0}
          {@const margin = scrollMargin}
          <div bind:this={listContentEl} class="relative w-full" style:height="{totalHeight}px" style="contain: layout style;">
            {#each items as row (row.key)}
              {@const entry = sortedEntries[row.index]}
              {@const rowTrack = showAlbum && sortCol !== 'album' && sortCol !== 'duration' ? libraryStore.trackWithMetadata(entry.track) : entry.track}
              {@const rowSelected = selectedKeys.size > 0 && selectedKeys.has(trackKey(entry.track, row.index))}
              <div
                data-row-index={row.index}
                class="absolute top-0 left-0 w-full"
                style:transform="translateY({row.start - margin}px)"
              >
                <TrackRow
                  track={rowTrack}
                  index={row.index}
                  list={sortedTracks}
                  {showAlbum}
                  {showQuality}
                  selected={rowSelected}
                  focused={focusedIndex === row.index}
                  selectedTracks={rowSelected && selectedTracks.length > 1 ? selectedTracks : undefined}
                  {removeLabel}
                  onRemove={onRemove ? () => onRemove(rowTrack, entry.originalIndex) : undefined}
                  onRemoveMany={rowSelected && selectedTracks.length > 1 && canRemove ? removeSelectedEntries : undefined}
                  onRowClick={(e) => handleRowClick(row.index, e)}
                  onPlay={() => onPlay(rowTrack, resolveTracksForAction(sortedTracks))}
                />
              </div>
            {/each}
            {#if marquee}
              <div
                aria-hidden="true"
                data-lw="marquee-box"
                class="pointer-events-none absolute z-20 rounded-[6px] border border-[var(--lw-accent)] bg-[var(--lw-accent)]/16"
                style:left="{marquee.left}px"
                style:top="{marquee.top}px"
                style:width="{marquee.width}px"
                style:height="{marquee.height}px"
              ></div>
            {/if}
          </div>
        {:else}
          <div class="w-full" style:height="{sortedEntries.length * 54}px"></div>
        {/if}
      </div>
    {/if}
  {:else}
    <div bind:this={listEl} onpointerdown={onListPointerDown} class="mt-1">
      <div bind:this={listContentEl} class="relative space-y-0.5">
        {#each sortedEntries as entry, i (`${entry.track.id}-${i}`)}
          {@const rowTrack = showAlbum && sortCol !== 'album' && sortCol !== 'duration' ? libraryStore.trackWithMetadata(entry.track) : entry.track}
          {@const rowSelected = selectedKeys.size > 0 && selectedKeys.has(trackKey(entry.track, i))}
          <div
            data-row-index={i}
            class:lw-row-enter={animateRows && i < 14}
            style:--lw-rise="6px"
            style:--lw-delay={animateRows && i < 14 ? `${Math.min(i, 12) * 18}ms` : undefined}
          >
            <TrackRow
              track={rowTrack}
              index={i}
              list={sortedTracks}
              {showAlbum}
              {showQuality}
              selected={rowSelected}
              focused={focusedIndex === i}
              selectedTracks={rowSelected && selectedTracks.length > 1 ? selectedTracks : undefined}
              {removeLabel}
              onRemove={onRemove ? () => onRemove(rowTrack, entry.originalIndex) : undefined}
              onRemoveMany={rowSelected && selectedTracks.length > 1 && canRemove ? removeSelectedEntries : undefined}
              onRowClick={(e) => handleRowClick(i, e)}
              onPlay={() => onPlay(rowTrack, resolveTracksForAction(sortedTracks))}
            />
          </div>
        {/each}
        {#if marquee}
          <div
            aria-hidden="true"
            data-lw="marquee-box"
            class="pointer-events-none absolute z-20 rounded-[6px] border border-[var(--lw-accent)] bg-[var(--lw-accent)]/16"
            style:left="{marquee.left}px"
            style:top="{marquee.top}px"
            style:width="{marquee.width}px"
            style:height="{marquee.height}px"
          ></div>
        {/if}
      </div>
    </div>
  {/if}
</div>
