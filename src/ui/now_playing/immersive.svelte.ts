import { windowState } from '$src/app/window.svelte';
import { isTauriRuntime } from "$src/lib/ipc";
import { settingsStore } from '$src/state/settings.svelte';

class ImmersiveState {
  controlsIdle = $state(false);
  menuOpen = $state(false);
  isImmersive = $state(false);
  private timer: ReturnType<typeof setTimeout> | null = null;
  private transitionSeq = 0;
  private defaultIdleDurationMs = 3500;
  private lastPointerX = Number.NaN;
  private lastPointerY = Number.NaN;

  private get idleDurationMs(): number {
    const sec = settingsStore.nowPlayingAutoHideSec;
    if (sec > 0) return sec * 1000;
    return this.isImmersive ? this.defaultIdleDurationMs : 0;
  }

  pingPointerMove(e: PointerEvent) {
    if (e.clientX === this.lastPointerX && e.clientY === this.lastPointerY) return;
    this.lastPointerX = e.clientX;
    this.lastPointerY = e.clientY;
    this.ping();
  }

  ping() {
    this.controlsIdle = false;
    if (this.timer) clearTimeout(this.timer);
    const delay = this.idleDurationMs;
    if (this.menuOpen || delay <= 0) return;
    this.timer = setTimeout(() => {
      if (!this.menuOpen) {
        this.controlsIdle = true;
      }
    }, delay);
  }

    setMenuOpen(open: boolean) {
        this.menuOpen = open;
        if (open) {
            this.controlsIdle = false;
            if (this.timer) clearTimeout(this.timer);
        } else {
            this.ping();
        }
    }

  async setImmersive(next: boolean) {
    const seq = ++this.transitionSeq;
    if (isTauriRuntime()) {
      try {
        const { getCurrentWindow } = await import('@tauri-apps/api/window');
        await getCurrentWindow().setFullscreen(next);
      } catch {
        // Ignore if window fullscreen is unavailable
      }
      if (seq !== this.transitionSeq) return;
      this.isImmersive = next;
      windowState.isFullscreen = next;
      this.ping();
      return;
    }

    this.isImmersive = next;
    windowState.isFullscreen = next;
    this.ping();
    if (typeof document !== 'undefined') {
      try {
        if (next && !document.fullscreenElement) {
          await document.documentElement.requestFullscreen();
        } else if (!next && document.fullscreenElement) {
          await document.exitFullscreen();
        }
      } catch {
        // Ignore
      }
    }
  }

    toggleImmersive() {
        void this.setImmersive(!this.isImmersive);
    }

    reset() {
        if (this.timer) clearTimeout(this.timer);
        this.controlsIdle = false;
        this.menuOpen = false;
    }
}

export const immersiveState = new ImmersiveState();
