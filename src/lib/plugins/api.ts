import { router } from '$src/app/router.svelte';
import { toggleTrackLike } from '$src/app/trackActions';
import { windowState } from '$src/app/window.svelte';
import { ipcInvoke, isTauriRuntime } from '$src/lib/ipc';
import { featuresStore } from '$src/state/features.svelte';
import { libraryStore } from '$src/state/library.svelte';
import { playerStore, type PlayerEventType } from '$src/state/player.svelte';
import { settingsStore } from '$src/state/settings.svelte';
import { createPluginStorage } from './storage';
import { getThemeVariant, onThemeVariantChange } from './themeVariant';
import type {
  CustomAppRouteSlot,
  DisplayTransform,
  LastWaveAPI,
  OverrideViewSlot,
  PlayerBarControlSlot,
  SidebarSlotItem,
  SpectrumFrame,
  TrackContextMenuItemSlot,
} from './types';
import { uiSlots } from './uiSlots.svelte';
import { APP_VERSION } from './version';

let cachedApi: LastWaveAPI | null = null;
// Frames are pulled with `spectrum_latest` (raw bytes over invoke), not pushed over a Channel:
// every Channel message under 8 KiB is a `webview.eval`, ~30 freshly compiled scripts a second,
// which is what made WebView2 memory climb with spectrum themes. The backend stops decoding
// ~1.5 s after the last pull, so pausing the loop (hidden page, Performance Mode) stops it too.
const spectrumListeners = new Set<(frame: SpectrumFrame) => void>();
let spectrumLoopId: number | null = null;
let spectrumInflight = false;
let spectrumSeq = -1;
let spectrumLastPollAt = 0;
let spectrumSamePolls = 0;

function dispatchSpectrum(buf: ArrayBuffer | null) {
  if (!buf || buf.byteLength < 8 || spectrumListeners.size === 0) return;
  const view = new DataView(buf);
  const seq = view.getUint32(0, true);
  if (seq === spectrumSeq) {
    spectrumSamePolls++;
    return;
  }
  spectrumSeq = seq;
  spectrumSamePolls = 0;
  const bins = new Array<number>((buf.byteLength - 8) >> 2);
  for (let i = 0; i < bins.length; i++) bins[i] = view.getFloat32(8 + i * 4, true);
  const frame: SpectrumFrame = { bins, rms: view.getFloat32(4, true) };
  for (const listener of spectrumListeners) {
    try {
      listener(frame);
    } catch {
      // Isolate plugin visualizer errors.
    }
  }
}

function spectrumTick(now: number) {
  spectrumLoopId = requestAnimationFrame(spectrumTick);
  if (spectrumInflight || settingsStore.performanceMode || document.hidden) return;
  // ~30 Hz while frames change; 4 Hz once they stop (paused), still inside the backend's
  // 1.5 s keep-alive so a resume picks up at once.
  if (now - spectrumLastPollAt < (spectrumSamePolls > 8 ? 250 : 30)) return;
  spectrumLastPollAt = now;
  spectrumInflight = true;
  void ipcInvoke<ArrayBuffer>('spectrum_latest').then((buf) => {
    spectrumInflight = false;
    dispatchSpectrum(buf);
  });
}

function subscribeSpectrum(fn: (frame: SpectrumFrame) => void): () => void {
  spectrumListeners.add(fn);
  if (isTauriRuntime() && spectrumLoopId === null) {
    spectrumLoopId = requestAnimationFrame(spectrumTick);
  }
  return () => {
    spectrumListeners.delete(fn);
    if (spectrumListeners.size === 0 && spectrumLoopId !== null) {
      cancelAnimationFrame(spectrumLoopId);
      spectrumLoopId = null;
    }
  };
}

export function installLastWaveApi(): LastWaveAPI {
  if (cachedApi) return cachedApi;

  const api: LastWaveAPI = Object.freeze({
    version: APP_VERSION,
    metadata: Object.freeze({
      onBeforeDisplay: (transform: DisplayTransform, pluginId: string) =>
        uiSlots.registerDisplayTransform(transform, pluginId),
    }),
    player: Object.freeze({
      play: () => {
        if (!playerStore.currentTrack && playerStore.queue.length > 0) {
          playerStore.playTrack(playerStore.queue[0]);
          return;
        }
        playerStore.play();
      },
      pause: () => playerStore.pause(),
      togglePlay: () => playerStore.togglePlay(),
      playAt: (index: number) => {
        const q = playerStore.queue;
        if (index >= 0 && index < q.length) {
          playerStore.playTrack(q[index]);
        }
      },
      next: () => playerStore.next(),
      previous: () => playerStore.previous(),
      seek: (sec: number) => playerStore.seek(sec),
      setVolume: (val: number) => playerStore.setVolume(val),
      toggleMute: () => playerStore.toggleMute(),
      isMuted: () => playerStore.muted,
      getVolume: () => playerStore.volume,
      toggleShuffle: () => playerStore.toggleShuffle(),
      getShuffle: () => playerStore.shuffle,
      cycleRepeat: () => playerStore.cycleRepeat(),
      getRepeat: () => playerStore.repeat,
      getCurrentTrack: () => playerStore.currentTrack,
      isPlaying: () => playerStore.isPlaying,
      isBuffering: () => playerStore.isBuffering,
      getQueue: () => [...playerStore.queue],
      getPosition: () => playerStore.positionSec,
      getDuration: () => playerStore.durationSec,
      onSpectrum: (fn: (frame: SpectrumFrame) => void) => subscribeSpectrum(fn),
    }),
    library: Object.freeze({
      isLiked: (trackId: string) => libraryStore.isLiked(trackId),
      toggleLike: (track = playerStore.currentTrack) => {
        if (track) toggleTrackLike(track);
      },
    }),
    nav: Object.freeze({
      navigate: (path: string) => router.navigate(path),
      back: () => router.back(),
      getPath: () => router.path,
    }),
    window: Object.freeze({
      toggleRail: () => windowState.toggleRail(),
      toggleMiniPlayer: () => windowState.toggleMiniPlayer(),
      isMiniPlayer: () => windowState.isMiniPlayer,
      getMiniPlayerStyle: () => settingsStore.miniPlayerStyle,
      isMiniPlayerThemed: () => settingsStore.miniPlayerThemed,
      toggleRightPanel: (panel: 'queue' | 'eq' | 'output' | string) => {
        if (panel === 'lyrics') {
          router.navigate('/now-playing');
          return;
        }
        if (panel === 'queue' || panel === 'eq' || panel === 'output') {
          windowState.toggleRightPanel(panel);
        }
      },
      getRightPanel: () => windowState.activeRightPanel,
    }),
    events: Object.freeze({
      on: (event: PlayerEventType, fn: (payload: unknown) => void) => playerStore.on(event, fn),
      off: (event: PlayerEventType, fn: (payload: unknown) => void) => playerStore.off(event, fn),
    }),
    ui: Object.freeze({
      registerSidebarItem: (item: Omit<SidebarSlotItem, 'pluginId'>, pluginId: string) =>
        uiSlots.registerSidebarItem({ ...item, pluginId }),
      registerPlayerBarControl: (item: Omit<PlayerBarControlSlot, 'pluginId'>, pluginId: string) =>
        uiSlots.registerPlayerBarControl({ ...item, pluginId }),
      registerTrackMenuItem: (item: Omit<TrackContextMenuItemSlot, 'pluginId'>, pluginId: string) =>
        uiSlots.registerTrackMenuItem({ ...item, pluginId }),
      registerCustomApp: (item: Omit<CustomAppRouteSlot, 'pluginId'>, pluginId: string) =>
        uiSlots.registerCustomApp({ ...item, pluginId }),
      registerNowPlayingView: (item: Omit<OverrideViewSlot, 'pluginId'>, pluginId: string) =>
        uiSlots.registerNowPlayingView({ ...item, pluginId }),
      registerPlayerBar: (item: Omit<OverrideViewSlot, 'pluginId'>, pluginId: string) =>
        uiSlots.registerPlayerBar({ ...item, pluginId }),
      registerTitleBar: (item: Omit<OverrideViewSlot, 'pluginId'>, pluginId: string) =>
        uiSlots.registerTitleBar({ ...item, pluginId }),
      registerSideRail: (item: Omit<OverrideViewSlot, 'pluginId'>, pluginId: string) =>
        uiSlots.registerSideRail({ ...item, pluginId }),
      registerIconPack: (icons: Record<string, string>, pluginId: string) =>
        uiSlots.registerIconPack(icons, pluginId),
      showToast: (
        title: string,
        subtitle?: string,
        severity: 'info' | 'success' | 'warning' | 'error' = 'info'
      ) => featuresStore.showToast({ title, subtitle, severity }),
    }),
    storage: (pluginId: string) => createPluginStorage(pluginId),
    theme: Object.freeze({
      getVariant: () => getThemeVariant(),
      onVariantChange: (fn: (variant: string | null) => void) => onThemeVariantChange(fn),
    }),
  });

  window.LastWave = api;
  cachedApi = api;
  return api;
}
