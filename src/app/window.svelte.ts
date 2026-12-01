import { ipcInvoke, isTauriRuntime } from '$src/lib/ipc';
import { settingsStore, type MiniPlayerStyle } from '$src/state/settings.svelte';

/** A newer GitHub release (Rust `AppUpdateInfo`, camelCase). */
export interface AppUpdateInfo {
  tagName: string;
  version: string;
  title: string;
  changelog: string;
  htmlUrl: string;
  publishedAt: string | null;
  assets: { name: string; downloadUrl: string; size: number }[];
}

export function miniPlayerBounds(style: MiniPlayerStyle): {
  width: number; height: number; minWidth: number; minHeight: number;
} {
  switch (style) {
    case 'compact':
      return { width: 320, height: 56, minWidth: 260, minHeight: 48 };
    case 'card':
      return { width: 280, height: 280, minWidth: 220, minHeight: 220 };
    case 'ambient':
      return { width: 440, height: 120, minWidth: 360, minHeight: 108 };
    case 'lyrics':
      return { width: 480, height: 148, minWidth: 380, minHeight: 130 };
    case 'classic':
    default:
      return { width: 380, height: 78, minWidth: 300, minHeight: 64 };
  }
}

class WindowState {
  isMaximized = $state(false);
  isFullscreen = $state(false);
  isAlwaysOnTop = $state(false);
  isMiniPlayer = $state(false);
  railExpanded = $state(false);
  activeRightPanel = $state<'none' | 'queue' | 'eq' | 'output'>('none');
  commandPaletteOpen = $state(false);
  updateDialogOpen = $state(false);
  /** Result of the last update check: a release, `null` when up to date, `undefined` before any check. */
  availableUpdate = $state<AppUpdateInfo | null | undefined>(undefined);
  checkingUpdate = $state(false);
  welcomeOpen = $state(false);
  private miniWindowStyle: MiniPlayerStyle | null = null;

  /** Ask GitHub for a newer release. `auto` (the launch check, Flutter `_checkUpdatesOnLaunch`) only
      opens the dialog when the release isn't one the user chose "Don't show again" for. */
  async checkForUpdate(auto = false): Promise<void> {
    if (!isTauriRuntime() || this.checkingUpdate) return;
    this.checkingUpdate = true;
    try {
      const info = await ipcInvoke<AppUpdateInfo | null>('updates_check').catch(() => undefined);
      if (info === undefined) return; // offline: keep the previous result
      this.availableUpdate = info;
      if (info && (!auto || info.version !== settingsStore.ignoredUpdateVersion)) {
        this.updateDialogOpen = true;
      }
    } finally {
      this.checkingUpdate = false;
    }
  }

  toggleRail() {
    this.railExpanded = !this.railExpanded;
  }

  toggleRightPanel(panel: 'queue' | 'eq' | 'output') {
    this.activeRightPanel = this.activeRightPanel === panel ? 'none' : panel;
  }

  closeRightPanel() {
    this.activeRightPanel = 'none';
  }

  toggleMiniPlayer() {
    const next = !this.isMiniPlayer;
    this.isMiniPlayer = next;
    this.isAlwaysOnTop = next;
    this.updateMiniWindow(next ? settingsStore.miniPlayerStyle : null);
  }

  syncMiniPlayerBounds(style: MiniPlayerStyle) {
    if (this.isMiniPlayer) this.updateMiniWindow(style);
  }

  private updateMiniWindow(style: MiniPlayerStyle | null) {
    if (style === this.miniWindowStyle || !isTauriRuntime()) return;
    this.miniWindowStyle = style;
    void ipcInvoke('window_set_mini_mode', {
      enabled: style !== null,
      ...(style ? miniPlayerBounds(style) : {}),
    });
  }

  async toggleFullscreen() {
    const next = !this.isFullscreen;
    this.isFullscreen = next;
    if (isTauriRuntime()) {
      try {
        const { getCurrentWindow } = await import('@tauri-apps/api/window');
        await getCurrentWindow().setFullscreen(next);
      } catch {
        // Ignore if window fullscreen is unavailable
      }
    } else if (typeof document !== 'undefined') {
      if (next && !document.fullscreenElement) {
        document.documentElement.requestFullscreen?.().catch(() => {});
      } else if (!next && document.fullscreenElement) {
        document.exitFullscreen?.().catch(() => {});
      }
    }
  }
}

export const windowState = new WindowState();
