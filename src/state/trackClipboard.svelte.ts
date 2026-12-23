import { featuresStore } from './features.svelte';
import type { Track } from './types';

export type SelectionScopeCapability = 'selectAll' | 'copy' | 'paste';

export interface SelectionScopeHandler {
  id: string;
  element: () => HTMLElement | null;
  priority?: number;
  selectAll?: () => boolean | void;
  getSelectedTracks?: () => Track[];
  clearSelection?: () => void;
  canPaste?: () => boolean;
  onPaste?: (tracks: Track[]) => Promise<void> | void;
}

class TrackClipboardState {
  tracks = $state<Track[]>([]);
  sourceLabel = $state('');
  hasTracks = $derived(this.tracks.length > 0);

  copy(tracks: ReadonlyArray<Track>, sourceLabel = '') {
    if (tracks.length === 0) return;
    this.tracks = tracks.map((t) => ({ ...t, artists: [...t.artists] }));
    this.sourceLabel = sourceLabel;
    const count = this.tracks.length;
    featuresStore.showToast({
      title: count === 1 ? `Copied "${this.tracks[0].title}"` : `Copied ${count} tracks`,
      subtitle: 'Press Ctrl+V in a playlist, Liked Songs, or Queue to paste',
      severity: 'info',
    });
  }

  clear() {
    this.tracks = [];
    this.sourceLabel = '';
  }
}

class SelectionScopeRegistry {
  private scopes: SelectionScopeHandler[] = [];

  register(handler: SelectionScopeHandler): () => void {
    this.scopes = [...this.scopes.filter((s) => s.id !== handler.id), handler];
    return () => {
      this.scopes = this.scopes.filter((s) => s !== handler);
    };
  }

  private isVisible(el: HTMLElement | null): el is HTMLElement {
    if (!el || !el.isConnected) return false;
    if (el.offsetParent === null && getComputedStyle(el).position !== 'fixed') return false;
    return getComputedStyle(el).visibility !== 'hidden';
  }

  private supports(scope: SelectionScopeHandler, capability?: SelectionScopeCapability): boolean {
    if (!capability) return true;
    switch (capability) {
      case 'selectAll':
        return Boolean(scope.selectAll);
      case 'copy':
        return Boolean(scope.getSelectedTracks);
      case 'paste':
        return Boolean(scope.onPaste && (scope.canPaste ? scope.canPaste() : true));
    }
  }

  resolveActiveScope(capability?: SelectionScopeCapability): SelectionScopeHandler | null {
    const visible = this.scopes.filter((s) => this.isVisible(s.element()));
    if (visible.length === 0) return null;

    const activeEl = typeof document !== 'undefined' ? document.activeElement : null;
    if (activeEl instanceof Node) {
      const containing = visible.filter((s) => s.element()?.contains(activeEl));
      if (containing.length > 0) {
        const capable = containing.filter((s) => this.supports(s, capability));
        if (capable.length > 0) {
          return capable.reduce((best, cur) =>
            (cur.priority ?? 0) >= (best.priority ?? 0) ? cur : best,
          );
        }
        if (capability === 'paste') return null;
        // Let non-paste shortcuts (Ctrl+A, Ctrl+C) target a capable table nested
        // inside the focused page when a header button holds focus.
        const descendants = visible.filter((s) => {
          const childEl = s.element();
          return (
            childEl &&
            !containing.includes(s) &&
            this.supports(s, capability) &&
            containing.some((parent) => parent.element()?.contains(childEl))
          );
        });
        if (descendants.length > 0) {
          return descendants.reduce((best, cur) =>
            (cur.priority ?? 0) >= (best.priority ?? 0) ? cur : best,
          );
        }
        return null;
      }
    }

    const capable = visible.filter((s) => this.supports(s, capability));
    if (capable.length === 0) return null;
    return capable.reduce((best, cur) =>
      (cur.priority ?? 0) >= (best.priority ?? 0) ? cur : best,
    );
  }
}

export const trackClipboard = new TrackClipboardState();
export const selectionScope = new SelectionScopeRegistry();
