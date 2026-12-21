import { featuresStore } from '$src/state/features.svelte';
import { libraryStore } from '$src/state/library.svelte';
import { extractDeletableLocalTargets, type LocalDeleteTarget } from '$src/state/localFiles';
import { playerStore } from '$src/state/player.svelte';
import type { Track } from '$src/state/types';

export interface DeleteHandler {
  id: string;
  element: () => HTMLElement | null;
  trigger: () => boolean;
}

class LocalDeleteDialogState {
  open = $state(false);
  targets = $state<LocalDeleteTarget[]>([]);
  skippedCount = $state(0);
  deleting = $state(false);
  private onDeletedCallback: ((deletedPaths: string[]) => void) | undefined;
  private handlers: DeleteHandler[] = [];

  registerHandler(handler: DeleteHandler): () => void {
    this.handlers = [...this.handlers.filter((h) => h.id !== handler.id), handler];
    return () => {
      this.handlers = this.handlers.filter((h) => h !== handler);
    };
  }

  triggerActiveDelete(): boolean {
    const visible = this.handlers.filter((h) => {
      const el = h.element();
      return Boolean(el && el.isConnected && el.offsetParent !== null && getComputedStyle(el).visibility !== 'hidden');
    });
    if (visible.length === 0) return false;
    const activeEl = typeof document !== 'undefined' ? document.activeElement : null;
    const focused =
      activeEl instanceof Node ? visible.find((h) => h.element()?.contains(activeEl)) : undefined;
    return (focused ?? visible[visible.length - 1]).trigger();
  }

  request(tracks: ReadonlyArray<Track>, onDeleted?: (deletedPaths: string[]) => void): boolean {
    const { targets, skippedCount } = extractDeletableLocalTargets(tracks, libraryStore.downloads);
    if (targets.length === 0) {
      featuresStore.showToast({
        title: 'No local files selected',
        subtitle: 'Only local or downloaded files can be permanently deleted from disk.',
        severity: 'info',
      });
      return false;
    }
    this.targets = targets;
    this.skippedCount = skippedCount;
    this.onDeletedCallback = onDeleted;
    this.open = true;
    return true;
  }

  close() {
    if (this.deleting) return;
    this.open = false;
    this.onDeletedCallback = undefined;
  }

  async confirm() {
    if (this.deleting || this.targets.length === 0) return;
    this.deleting = true;
    const currentTargets = [...this.targets];
    const paths = currentTargets.map((t) => t.path);
    const cb = this.onDeletedCallback;
    try {
      await playerStore.releaseLocalPathsBeforeDelete(paths, libraryStore.downloads);
      const res = await libraryStore.deleteLocalFiles(currentTargets);
      if (res.deletedPaths.length > 0) {
        cb?.(res.deletedPaths);
      }
      if (res.failed.length === 0) {
        featuresStore.showToast({
          title:
            res.deletedPaths.length === 1
              ? 'Permanently deleted local file'
              : `Permanently deleted ${res.deletedPaths.length} local files`,
          severity: 'success',
        });
      } else if (res.deletedPaths.length > 0) {
        featuresStore.showToast({
          title: `Deleted ${res.deletedPaths.length}, failed ${res.failed.length}`,
          subtitle: res.failed[0].error,
          severity: 'warning',
        });
      } else {
        featuresStore.showToast({
          title: 'Could not delete local files',
          subtitle: res.failed[0].error,
          severity: 'error',
        });
      }
      this.open = false;
      this.onDeletedCallback = undefined;
    } catch (err) {
      featuresStore.showToast({
        title: 'Could not delete local files',
        subtitle: err instanceof Error ? err.message : String(err),
        severity: 'error',
      });
    } finally {
      this.deleting = false;
    }
  }
}

export const localDeleteDialog = new LocalDeleteDialogState();
