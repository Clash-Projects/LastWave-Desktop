// Frame budget, game-engine style: the UI draws once and holds still.
// Continuous decoration (ambient drift, artwork video, looping pulses) only
// runs while someone is looking at the window and not scrolling. Everything
// else repaints on a real change (a click, a new track, a scroll).

class RenderGovernor {
  /** The window has keyboard focus. */
  focused = $state(true);
  /** The window is on screen (not minimized or hidden to tray). */
  visible = $state(true);
  /** A scroll gesture is in progress anywhere in the app. */
  scrolling = $state(false);

  /** Decoration may animate. */
  get live() {
    return this.focused && this.visible && !this.scrolling;
  }

  private started = false;

  start() {
    if (this.started || typeof window === 'undefined') return;
    this.started = true;
    const root = document.documentElement;
    const sync = () => {
      this.focused = document.hasFocus();
      this.visible = !document.hidden;
      // Paused CSS animations cost nothing per frame; see app.css `[data-lw-render='frozen']`.
      root.dataset.lwRender = this.focused && this.visible ? 'live' : 'frozen';
    };
    sync();
    window.addEventListener('focus', sync);
    window.addEventListener('blur', sync);
    document.addEventListener('visibilitychange', sync);

    let scrollTimer: ReturnType<typeof setTimeout> | null = null;
    window.addEventListener(
      'scroll',
      () => {
        if (!this.scrolling) this.scrolling = true;
        if (scrollTimer) clearTimeout(scrollTimer);
        scrollTimer = setTimeout(() => {
          scrollTimer = null;
          this.scrolling = false;
        }, 180);
      },
      { capture: true, passive: true }
    );
  }
}

export const renderGovernor = new RenderGovernor();
