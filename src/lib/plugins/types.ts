import type { PlayerEventType } from '$src/state/player.svelte';
import type { Track } from '$src/state/types';

export type PluginType = 'palette' | 'theme' | 'snippet' | 'widget';
export type PluginSource = 'official' | 'external';

export interface PluginAuthorObject {
  name: string;
  github: string;
}

export type PluginAuthor = PluginAuthorObject | string;

/** One colour scheme of a theme, picked in the Store (like Spicetify color schemes). */
export interface PluginVariant {
  id: string;
  name: string;
  swatch?: [string, string, string];
}

export interface PluginManifest {
  id: string;
  name: string;
  version: string;
  apiVersion: number;
  minAppVersion?: string;
  author: PluginAuthor;
  description: string;
  type: PluginType;
  entry: string;
  script?: string;
  tags?: string[];
  previews?: string[];
  preview?: string;
  updatedAt?: string;
  source?: PluginSource;
  path?: string;
  repo?: string;
  commit?: string;
  subpath?: string;
  css?: string;
  icon?: string;
  route?: string;
  swatch?: [string, string, string];
  variants?: PluginVariant[];
  sourceUrl?: string;
}

export interface PluginRecord {
  manifest: PluginManifest;
  enabled: boolean;
  builtin?: boolean;
  sourceCode?: string;
  cssCode?: string;
  scriptCode?: string;
  error?: string | null;
}

export interface MarketplacePluginEntry {
  id: string;
  name: string;
  type: PluginType;
  source: PluginSource;
  version: string;
  apiVersion: number;
  minAppVersion?: string;
  author: PluginAuthorObject;
  description: string;
  tags: string[];
  previews: string[];
  updatedAt: string;
  featured?: boolean;
  staffPick?: boolean;
  /** Registry-set Discover order: 1 is shown first, ahead of every unpinned plugin. */
  pin?: number;
  stars?: number;
  path?: string;
  entry?: string;
  repo?: string;
  commit?: string;
  subpath?: string;
  swatch?: [string, string, string];
  variants?: PluginVariant[];
}

export interface HydratedPluginDetails {
  manifest?: PluginManifest;
  readme?: string;
  paletteTokens?: Record<string, string>;
  loading?: boolean;
  error?: string;
}

export interface WidgetPlaybackSnapshot {
  currentTrack: {
    id: string;
    title: string;
    artist: string;
    album: string;
    artworkUrl: string;
    accentColor: string;
    codec: string;
    bitDepth: number;
    sampleRateHz: number;
    durationSec: number;
  } | null;
  isPlaying: boolean;
  positionMs: number;
  durationMs: number;
}

export interface SidebarSlotItem {
  id: string;
  pluginId: string;
  label: string;
  route: string;
  icon?: string;
}

export interface PlayerBarControlSlot {
  id: string;
  pluginId: string;
  label: string;
  icon?: string;
  onClick: () => void;
}

export interface TrackContextMenuItemSlot {
  id: string;
  pluginId: string;
  label: string;
  onClick: (track: Track) => void;
}

export interface CustomAppRouteSlot {
  id: string;
  pluginId: string;
  route: string;
  title: string;
  mount: (container: HTMLElement) => void | (() => void);
}

export interface OverrideViewSlot {
  id: string;
  pluginId: string;
  mount: (container: HTMLElement) => void | (() => void);
}

export interface ScopedPluginStorage {
  get<T = unknown>(key: string, fallback?: T): T | undefined;
  set(key: string, value: unknown): void;
  remove(key: string): void;
}

export interface SpectrumFrame {
  readonly bins: readonly number[];
  readonly rms: number;
}

export interface LastWaveAPI {
  readonly version: string;
  readonly player: {
    readonly play: () => void;
    readonly pause: () => void;
    readonly togglePlay: () => void;
    readonly playAt: (index: number) => void;
    readonly next: () => void;
    readonly previous: () => void;
    readonly seek: (sec: number) => void;
    readonly setVolume: (val: number) => void;
    readonly toggleMute: () => void;
    readonly isMuted: () => boolean;
    readonly getVolume: () => number;
    readonly toggleShuffle: () => void;
    readonly getShuffle: () => boolean;
    readonly cycleRepeat: () => void;
    readonly getRepeat: () => 'off' | 'all' | 'one';
    readonly getCurrentTrack: () => Track | null;
    readonly isPlaying: () => boolean;
    readonly isBuffering: () => boolean;
    readonly getQueue: () => Track[];
    readonly getPosition: () => number;
    readonly getDuration: () => number;
    readonly onSpectrum: (fn: (frame: SpectrumFrame) => void) => () => void;
  };
  readonly library: {
    readonly isLiked: (trackId: string) => boolean;
    readonly toggleLike: (track?: Track | null) => void;
  };
  readonly nav: {
    readonly navigate: (path: string) => void;
    readonly back: () => void;
    readonly getPath: () => string;
  };
  readonly window: {
    readonly toggleRail: () => void;
    readonly toggleMiniPlayer: () => void;
    readonly isMiniPlayer: () => boolean;
    /** 'classic' | 'compact' | 'card' | 'ambient' | 'lyrics' (also `data-mini-style` on the mini player). */
    readonly getMiniPlayerStyle: () => string;
    /** True when the user lets the theme restyle the mini player; when false the theme's
     *  stylesheet is switched off in mini player mode and the app's own mini player shows. */
    readonly isMiniPlayerThemed: () => boolean;
    readonly toggleRightPanel: (panel: 'queue' | 'eq' | 'output') => void;
    readonly getRightPanel: () => 'none' | 'queue' | 'eq' | 'output';
  };
  readonly events: {
    readonly on: (event: PlayerEventType, fn: (payload: unknown) => void) => () => void;
    readonly off: (event: PlayerEventType, fn: (payload: unknown) => void) => void;
  };
  readonly ui: {
    readonly registerSidebarItem: (item: Omit<SidebarSlotItem, 'pluginId'>, pluginId: string) => () => void;
    readonly registerPlayerBarControl: (item: Omit<PlayerBarControlSlot, 'pluginId'>, pluginId: string) => () => void;
    readonly registerTrackMenuItem: (item: Omit<TrackContextMenuItemSlot, 'pluginId'>, pluginId: string) => () => void;
    readonly registerCustomApp: (item: Omit<CustomAppRouteSlot, 'pluginId'>, pluginId: string) => () => void;
    readonly registerNowPlayingView: (item: Omit<OverrideViewSlot, 'pluginId'>, pluginId: string) => () => void;
    readonly registerPlayerBar: (item: Omit<OverrideViewSlot, 'pluginId'>, pluginId: string) => () => void;
    readonly registerTitleBar: (item: Omit<OverrideViewSlot, 'pluginId'>, pluginId: string) => () => void;
    readonly registerSideRail: (item: Omit<OverrideViewSlot, 'pluginId'>, pluginId: string) => () => void;
    readonly registerIconPack: (icons: Record<string, string>, pluginId: string) => () => void;
    readonly showToast: (title: string, subtitle?: string, severity?: 'info' | 'success' | 'warning' | 'error') => void;
  };
  readonly storage: (pluginId: string) => ScopedPluginStorage;
  /** Active theme variant chosen in the Store; themes switch their look on change. */
  readonly theme: {
    readonly getVariant: () => string | null;
    readonly onVariantChange: (fn: (variant: string | null) => void) => () => void;
  };
}

export interface ExternalTrack {
  /** Absolute HTTP or HTTPS audio URL. Kept in memory for this queue only. */
  url: string;
  mimeType?: string;
  title?: string;
  artist?: string;
  album?: string;
  artworkUrl?: string;
  durationMs?: number;
}

/** Only the LastWave argument of a running script can start external playback. */
export interface PluginScriptAPI extends LastWaveAPI {
  readonly player: LastWaveAPI['player'] & {
    /** Replace the queue with one stream. Resolves when playback starts. */
    readonly playExternal: (track: ExternalTrack) => Promise<void>;
    /** Validate the entire list before replacing the queue. The first index is zero. */
    readonly playQueue: (tracks: readonly ExternalTrack[], startIndex?: number) => Promise<void>;
  };
}

declare global {
  interface Window {
    LastWave?: LastWaveAPI;
  }
}
