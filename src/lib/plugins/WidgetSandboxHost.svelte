<script lang="ts">
  import { artworkPalette } from '$src/features/settings/artworkPalette.svelte';
  import { pluginManager } from '$src/lib/plugins/pluginManager.svelte';
  import type { PluginRecord, WidgetPlaybackSnapshot } from '$src/lib/plugins/types';
  import { playerStore } from '$src/state/player.svelte';

  import { settingsStore } from '$src/state/settings.svelte';

  let frames = $state<Record<string, HTMLIFrameElement | null>>({});

  // Floating widgets: each one is a card you drag by its grip bar, anywhere in the window.
  const POS_KEY = 'lw_widget_positions';
  const CARD_W = 280;
  const CARD_H = 74 + 18; // iframe + grip bar
  const MARGIN = 8;

  type Pos = { x: number; y: number };
  function loadPositions(): Record<string, Pos> {
    try {
      const raw = JSON.parse(localStorage.getItem(POS_KEY) || '{}');
      return raw && typeof raw === 'object' ? raw : {};
    } catch {
      return {};
    }
  }
  let positions = $state<Record<string, Pos>>(loadPositions());
  let draggingId = $state<string | null>(null);
  let viewport = $state({ w: window.innerWidth, h: window.innerHeight });

  // :root has CSS zoom = UI scale, so pointer deltas (screen px) are divided by it for layout px.
  let zoom = $derived(settingsStore.uiScale || 1);
  let bounds = $derived({ w: viewport.w / zoom, h: viewport.h / zoom });

  function clamp(p: Pos): Pos {
    return {
      x: Math.min(Math.max(MARGIN, p.x), Math.max(MARGIN, bounds.w - CARD_W - MARGIN)),
      y: Math.min(Math.max(MARGIN, p.y), Math.max(MARGIN, bounds.h - CARD_H - MARGIN)),
    };
  }

  /** Saved spot, else stacked up from the bottom-right corner above the dock. */
  function positionOf(id: string, index: number): Pos {
    return clamp(positions[id] ?? { x: bounds.w - CARD_W - 16, y: bounds.h - 96 - CARD_H - index * (CARD_H + 10) });
  }

  function startDrag(e: PointerEvent, id: string, index: number) {
    if (e.button !== 0) return;
    e.preventDefault();
    const handle = e.currentTarget as HTMLElement;
    handle.setPointerCapture(e.pointerId);
    const origin = positionOf(id, index);
    const sx = e.clientX;
    const sy = e.clientY;
    draggingId = id;
    const move = (ev: PointerEvent) => {
      positions[id] = clamp({ x: origin.x + (ev.clientX - sx) / zoom, y: origin.y + (ev.clientY - sy) / zoom });
    };
    const end = () => {
      handle.removeEventListener('pointermove', move);
      handle.removeEventListener('lostpointercapture', end);
      draggingId = null;
      localStorage.setItem(POS_KEY, JSON.stringify(positions));
    };
    handle.addEventListener('pointermove', move);
    // Fires on pointerup and on any lost capture, so a drag can never stay stuck.
    handle.addEventListener('lostpointercapture', end);
  }

  let snapshot = $derived<WidgetPlaybackSnapshot>({
    currentTrack: playerStore.currentTrack
      ? {
          id: playerStore.currentTrack.id,
          title: playerStore.currentTrack.title,
          artist: playerStore.currentTrack.artist,
          album: playerStore.currentTrack.album,
          artworkUrl: playerStore.currentTrack.artworkUrl,
          accentColor: artworkPalette.accent ?? playerStore.currentTrack.accentColor,
          codec: playerStore.currentTrack.codec,
          bitDepth: playerStore.currentTrack.bitDepth,
          sampleRateHz: playerStore.currentTrack.sampleRateHz,
          durationSec: playerStore.currentTrack.durationSec,
        }
      : null,
    isPlaying: playerStore.isPlaying,
    positionMs: Math.round(playerStore.positionSec * 1000),
    durationMs: Math.round(playerStore.durationSec * 1000),
  });

  function buildSrcDoc(widget: PluginRecord): string {
    const closeTag = '</' + 'script>';
    const openTag = '<' + 'script>';
    const safeCode = (widget.sourceCode || '').replace(new RegExp(closeTag, 'gi'), '<\\/' + 'script>');
    return `<!doctype html>
<html>
<head>
<meta charset="utf-8">
<style>
  html, body { margin: 0; padding: 0; background: transparent; overflow: hidden; user-select: none; }
</style>
</head>
<body>
<div id="lw-widget-root"></div>
${openTag}
(function () {
  var listeners = { trackChange: new Set(), progress: new Set() };
  var lastTrackId = null;
  var state = {
    currentTrack: null,
    isPlaying: false,
    positionMs: 0,
    durationMs: 0
  };
  Object.defineProperty(window, 'LastWave', {
    value: Object.freeze({
      get currentTrack() { return state.currentTrack; },
      get isPlaying() { return state.isPlaying; },
      get positionMs() { return state.positionMs; },
      get durationMs() { return state.durationMs; },
      on: function (ev, fn) {
        if (listeners[ev] && typeof fn === 'function') listeners[ev].add(fn);
        return function () { listeners[ev] && listeners[ev].delete(fn); };
      },
      off: function (ev, fn) {
        if (listeners[ev]) listeners[ev].delete(fn);
      }
    }),
    writable: false,
    configurable: false
  });
  window.addEventListener('message', function (e) {
    if (!e.data || e.data.type !== 'lw:snapshot' || !e.data.payload) return;
    var p = e.data.payload;
    var nextId = p.currentTrack ? p.currentTrack.id : null;
    var trackChanged = nextId !== lastTrackId;
    lastTrackId = nextId;
    state.currentTrack = p.currentTrack;
    state.isPlaying = Boolean(p.isPlaying);
    state.positionMs = Number(p.positionMs) || 0;
    state.durationMs = Number(p.durationMs) || 0;
    if (trackChanged) {
      listeners.trackChange.forEach(function (fn) { try { fn(state); } catch (_) {} });
    }
    listeners.progress.forEach(function (fn) { try { fn(state); } catch (_) {} });
  });
})();
${closeTag}
${openTag}
${safeCode}
${closeTag}
</body>
</html>`;
  }

  function pushSnapshot(el: HTMLIFrameElement | null) {
    el?.contentWindow?.postMessage({ type: 'lw:snapshot', payload: snapshot }, '*');
  }

  $effect(() => {
    void snapshot;
    for (const widget of pluginManager.activeWidgets) {
      pushSnapshot(frames[widget.manifest.id] ?? null);
    }
  });
</script>

<svelte:window onresize={() => (viewport = { w: window.innerWidth, h: window.innerHeight })} />

{#if pluginManager.activeWidgets.length > 0}
  <div data-lw-slot="widgets" class="pointer-events-none fixed inset-0 z-30">
    {#each pluginManager.activeWidgets as widget, i (widget.manifest.id)}
      {@const pos = positionOf(widget.manifest.id, i)}
      <div
        class="widget-card pointer-events-auto absolute flex flex-col overflow-hidden rounded-[14px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface-raised)] shadow-[var(--lw-shadow-flyout)]"
        class:dragging={draggingId === widget.manifest.id}
        style:left="{pos.x}px"
        style:top="{pos.y}px"
        style:width="{CARD_W}px"
      >
        <div
          class="grip flex h-[18px] flex-none cursor-grab items-center justify-center gap-1.5 text-[10px] text-[var(--lw-text-tertiary)]"
          role="button"
          tabindex="-1"
          aria-label="Move {widget.manifest.name}"
          title="Drag to move · double-click to reset"
          onpointerdown={(e) => startDrag(e, widget.manifest.id, i)}
          ondblclick={() => {
            delete positions[widget.manifest.id];
            localStorage.setItem(POS_KEY, JSON.stringify(positions));
          }}
        >
          <span class="grip-dots" aria-hidden="true"></span>
          <span class="truncate">{widget.manifest.name}</span>
        </div>
        <iframe
          bind:this={frames[widget.manifest.id]}
          title={widget.manifest.name}
          sandbox="allow-scripts"
          srcdoc={buildSrcDoc(widget)}
          onload={() => pushSnapshot(frames[widget.manifest.id] ?? null)}
          class="h-[74px] w-full border-0 bg-transparent"
          class:pointer-events-none={draggingId !== null}
        ></iframe>
      </div>
    {/each}
  </div>
{/if}

<style>
  .grip {
    touch-action: none;
    user-select: none;
  }
  .dragging .grip {
    cursor: grabbing;
  }
  .dragging {
    box-shadow: var(--lw-shadow-modal);
  }
  .grip-dots {
    width: 14px;
    height: 6px;
    background: radial-gradient(circle, currentColor 1px, transparent 1.5px) 0 0 / 4px 3px;
    opacity: 0.8;
  }
</style>
