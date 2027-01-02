import { untrack } from 'svelte';
import { splitArtistNames } from '$src/lib/artistNames';
import { playerStore } from '$src/state/player.svelte';
import type {
  CustomAppRouteSlot,
  DisplayMetadata,
  DisplayTransform,
  OverrideViewSlot,
  PlayerBarControlSlot,
  SidebarSlotItem,
  TrackContextMenuItemSlot,
} from './types';

function sanitizeSvg(raw: string): string {
  return raw
    .replace(/<script[\s\S]*?>[\s\S]*?<\/script>/gi, '')
    .replace(/\son[a-z]+\s*=\s*("[^"]*"|'[^']*'|[^\s>]+)/gi, '');
}

function buildSvgMaskUrl(svg: string): string | null {
  if (!/fill\s*=\s*["']currentColor["']/i.test(svg)) return null;
  if (/stroke\s*=\s*["']#(?!000|fff)/i.test(svg)) return null;
  let normalized = svg.replace(/fill\s*=\s*["']currentColor["']/gi, 'fill="#000"');
  if (!/<svg\b[^>]*\bxmlns\s*=/i.test(normalized)) {
    normalized = normalized.replace(/<svg\b/i, '<svg xmlns="http://www.w3.org/2000/svg"');
  }
  const encoded = encodeURIComponent(normalized);
  return `url("data:image/svg+xml,${encoded}")`;
}

function displayText(value: unknown, fallback: string): string {
  return typeof value === 'string' && value.trim() ? value.trim() : fallback;
}

function transformLabels(metadata: DisplayMetadata, transform: DisplayTransform): DisplayMetadata {
  try {
    const patch = transform({ ...metadata });
    if (patch instanceof Promise) {
      // Display rules are synchronous. A rejected async rule must not escape into the player.
      void patch.catch(() => {});
      return metadata;
    }
    if (!patch || typeof patch !== 'object') return metadata;
    return {
      title: displayText(patch.title, metadata.title),
      artist: displayText(patch.artist, metadata.artist),
      album: displayText(patch.album, metadata.album),
    };
  } catch {
    return metadata;
  }
}

class UiSlotsRegistry {
  private displayRules = $state.raw<{ pluginId: string; transform: DisplayTransform }[]>([]);
  displayMetadata = $derived.by(() => {
    const track = playerStore.currentTrack;
    if (!track) return null;
    const { title, artist, album, artists } = track;
    const rules = this.displayRules;
    // Reads inside a plugin, such as the playback clock, must not invalidate every label.
    const labels = untrack(() => rules.reduce(
      (current, rule) => transformLabels(current, rule.transform), { title, artist, album }
    ));
    return { ...labels, artists: labels.artist === artist ? artists : splitArtistNames(labels.artist) };
  });

  registerDisplayTransform(transform: DisplayTransform, pluginId: string): () => void {
    if (typeof transform !== 'function' || typeof pluginId !== 'string' || !pluginId.trim()) {
      throw new TypeError('A display rule needs a function and a plugin ID');
    }
    const rule = { pluginId, transform };
    this.displayRules = [...this.displayRules.filter((r) => r.pluginId !== pluginId), rule];
    return () => {
      if (this.displayRules.includes(rule)) this.displayRules = this.displayRules.filter((r) => r !== rule);
    };
  }

  sidebarItems = $state<SidebarSlotItem[]>([]);
  playerBarControls = $state<PlayerBarControlSlot[]>([]);
  trackContextMenuItems = $state<TrackContextMenuItemSlot[]>([]);
  customAppRoutes = $state<CustomAppRouteSlot[]>([]);
  nowPlayingOverride = $state<OverrideViewSlot | null>(null);
  playerBarOverride = $state<OverrideViewSlot | null>(null);
  titleBarOverride = $state<OverrideViewSlot | null>(null);
  sideRailOverride = $state<OverrideViewSlot | null>(null);
  iconPackPluginId = $state<string | null>(null);
  iconOverrides = $state<Record<string, string>>({});
  iconMaskUrls = $state<Record<string, string>>({});

  registerSidebarItem(item: SidebarSlotItem): () => void {
    this.sidebarItems = [...this.sidebarItems.filter((x) => x.id !== item.id), item];
    return () => {
      this.sidebarItems = this.sidebarItems.filter((x) => x.id !== item.id);
    };
  }

  registerPlayerBarControl(item: PlayerBarControlSlot): () => void {
    this.playerBarControls = [...this.playerBarControls.filter((x) => x.id !== item.id), item];
    return () => {
      this.playerBarControls = this.playerBarControls.filter((x) => x.id !== item.id);
    };
  }

  registerTrackMenuItem(item: TrackContextMenuItemSlot): () => void {
    this.trackContextMenuItems = [...this.trackContextMenuItems.filter((x) => x.id !== item.id), item];
    return () => {
      this.trackContextMenuItems = this.trackContextMenuItems.filter((x) => x.id !== item.id);
    };
  }

  registerCustomApp(item: CustomAppRouteSlot): () => void {
    this.customAppRoutes = [...this.customAppRoutes.filter((x) => x.route !== item.route), item];
    return () => {
      this.customAppRoutes = this.customAppRoutes.filter((x) => x.route !== item.route);
    };
  }

  registerNowPlayingView(item: OverrideViewSlot): () => void {
    this.nowPlayingOverride = item;
    return () => {
      if (this.nowPlayingOverride?.id === item.id) {
        this.nowPlayingOverride = null;
      }
    };
  }

  registerPlayerBar(item: OverrideViewSlot): () => void {
    this.playerBarOverride = item;
    return () => {
      if (this.playerBarOverride?.id === item.id) {
        this.playerBarOverride = null;
      }
    };
  }

  registerTitleBar(item: OverrideViewSlot): () => void {
    this.titleBarOverride = item;
    return () => {
      if (this.titleBarOverride?.id === item.id) {
        this.titleBarOverride = null;
      }
    };
  }

  registerSideRail(item: OverrideViewSlot): () => void {
    this.sideRailOverride = item;
    return () => {
      if (this.sideRailOverride?.id === item.id) {
        this.sideRailOverride = null;
      }
    };
  }

  registerIconPack(icons: Record<string, string>, pluginId: string): () => void {
    const clean: Record<string, string> = {};
    const masks: Record<string, string> = {};
    for (const [k, v] of Object.entries(icons || {})) {
      if (typeof v === 'string' && v.trim()) {
        const sanitized = sanitizeSvg(v.trim());
        const maskUrl = buildSvgMaskUrl(sanitized);
        if (maskUrl) masks[k] = maskUrl;
        else clean[k] = sanitized;
      }
    }
    this.iconPackPluginId = pluginId;
    this.iconOverrides = clean;
    this.iconMaskUrls = masks;
    return () => {
      if (this.iconPackPluginId === pluginId) {
        this.iconPackPluginId = null;
        this.iconOverrides = {};
        this.iconMaskUrls = {};
      }
    };
  }

  clearForPlugin(pluginId: string) {
    if (this.displayRules.some((r) => r.pluginId === pluginId)) {
      this.displayRules = this.displayRules.filter((r) => r.pluginId !== pluginId);
    }
    this.sidebarItems = this.sidebarItems.filter((x) => x.pluginId !== pluginId);
    this.playerBarControls = this.playerBarControls.filter((x) => x.pluginId !== pluginId);
    this.trackContextMenuItems = this.trackContextMenuItems.filter((x) => x.pluginId !== pluginId);
    this.customAppRoutes = this.customAppRoutes.filter((x) => x.pluginId !== pluginId);
    if (this.nowPlayingOverride?.pluginId === pluginId) {
      this.nowPlayingOverride = null;
    }
    if (this.playerBarOverride?.pluginId === pluginId) {
      this.playerBarOverride = null;
    }
    if (this.titleBarOverride?.pluginId === pluginId) {
      this.titleBarOverride = null;
    }
    if (this.sideRailOverride?.pluginId === pluginId) {
      this.sideRailOverride = null;
    }
    if (this.iconPackPluginId === pluginId) {
      this.iconPackPluginId = null;
      this.iconOverrides = {};
      this.iconMaskUrls = {};
    }
  }
}

export const uiSlots = new UiSlotsRegistry();
