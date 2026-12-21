import type { Album, Track } from '$src/state/types';

export interface TrackContextMenuOptions {
  removeLabel?: string;
  onRemove?: () => void;
  selectedTracks?: Track[];
  onRemoveMany?: () => void;
}

class ContextMenuState {
  open = $state(false);
  revision = $state(0);
  x = $state(0);
  y = $state(0);
  track = $state<Track | null>(null);
  selectedTracks = $state<Track[]>([]);
  album = $state<Album | null>(null);
  removeLabel = $state<string | undefined>(undefined);
  onRemove = $state<(() => void) | undefined>(undefined);
  onRemoveMany = $state<(() => void) | undefined>(undefined);
  propertiesTrack = $state<Track | null>(null);
  /** Top edge of the button that opened the menu, so it can flip above it. */
  private anchorTop: number | null = null;

  private getUiScale(): number {
    if (typeof document === 'undefined') return 1;
    const raw = getComputedStyle(document.documentElement).getPropertyValue('--lw-ui-scale');
    const parsed = parseFloat(raw);
    return Number.isFinite(parsed) && parsed > 0 ? parsed : 1;
  }

  showForTrack(e: MouseEvent, track: Track, options?: TrackContextMenuOptions) {
    this.album = null;
    this.track = track;
    this.selectedTracks = options?.selectedTracks && options.selectedTracks.length > 1 ? [...options.selectedTracks] : [];
    this.removeLabel = options?.removeLabel;
    this.onRemove = options?.onRemove;
    this.onRemoveMany = options?.onRemoveMany;
    this.show(e);
  }

  showForAlbum(e: MouseEvent, album: Album) {
    this.track = null;
    this.selectedTracks = [];
    this.album = album;
    this.removeLabel = undefined;
    this.onRemove = undefined;
    this.onRemoveMany = undefined;
    this.show(e);
  }

  private show(e: MouseEvent) {
    e.preventDefault();
    e.stopPropagation();
    const scale = this.getUiScale();
    const vw = window.innerWidth / scale;
    const vh = window.innerHeight / scale;
    // Button clicks anchor to the button, not the pointer, so the menu never shifts with
    // where on the button you clicked. Right-clicks keep opening at the pointer.
    const anchor =
      (e.type === 'click' || (e.clientX === 0 && e.clientY === 0)) && e.currentTarget instanceof HTMLElement
        ? e.currentTarget.getBoundingClientRect()
        : null;
    this.anchorTop = anchor ? anchor.top / scale : null;
    const rawX = anchor ? anchor.left / scale : e.clientX / scale;
    const rawY = anchor ? anchor.bottom / scale : e.clientY / scale;

    this.x = Math.max(8, Math.min(rawX, vw - 248));
    this.y = Math.max(8, Math.min(rawY, vh - 360));
    this.revision += 1;
    this.open = true;
  }

  clampToViewport(menuWidth: number, menuHeight: number) {
    if (!this.open || typeof window === 'undefined') return;
    const scale = this.getUiScale();
    const vw = window.innerWidth / scale;
    const vh = window.innerHeight / scale;
    const maxX = Math.max(8, vw - menuWidth - 8);
    const maxY = Math.max(8, vh - menuHeight - 8);
    if (this.x > maxX) this.x = maxX;
    if (this.y > maxY) {
      // No room below the button: open above it instead of sliding over it.
      this.y = this.anchorTop !== null ? Math.max(8, this.anchorTop - menuHeight - 4) : maxY;
    }
  }

  openProperties(track: Track) {
    this.propertiesTrack = track;
    this.open = false;
  }

  closeProperties() {
    this.propertiesTrack = null;
  }

  close() {
    this.open = false;
  }
}

export const contextMenu = new ContextMenuState();
