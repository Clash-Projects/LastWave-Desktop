<script lang="ts">
  import { dismissDialogOnBackdrop } from '$src/app/accessibility';
  import { libraryStore } from '$src/state/library.svelte';
  import type { Playlist, Track } from '$src/state/types';
  import Buttons from '$src/ui/components/Buttons.svelte';
  import { waveSmoothScroll } from '$src/ui/theme/smoothScroll';
  import WaveIcon from '$src/ui/theme/WaveIcon.svelte';
  import {
    addQueueToExistingPlaylist,
    countNewTracksForPlaylist,
    dedupeQueueTracks,
    editableQueuePlaylists,
    saveQueueToNewPlaylist,
    uniqueQueuePlaylistTitle,
    type QueueSaveResult,
  } from './queueActions';

  interface Props {
    open: boolean;
    tracks: Track[];
    onClose: () => void;
    onSaved: (result: QueueSaveResult) => void;
  }

  let { open, tracks, onClose, onSaved }: Props = $props();
  const id = $props.id();
  let dialogEl = $state<HTMLDialogElement | null>(null);
  let title = $state('');
  let saving = $state(false);
  let error = $state('');

  let dedupedTracks = $derived(dedupeQueueTracks(tracks));
  let editableTargets = $derived(editableQueuePlaylists(libraryStore.playlists));

  $effect(() => {
    if (!dialogEl) return;
    if (open && !dialogEl.open) {
      title = uniqueQueuePlaylistTitle('Queue Mix', libraryStore.playlists);
      error = '';
      dialogEl.showModal();
    } else if (!open && dialogEl.open) {
      dialogEl.close();
    }
  });

  function close() {
    if (!saving) onClose();
  }

  async function submitNew(e: SubmitEvent) {
    e.preventDefault();
    if (saving || !title.trim() || dedupedTracks.length === 0) return;
    saving = true;
    error = '';
    try {
      const res = await saveQueueToNewPlaylist(libraryStore, dedupedTracks, title);
      if (!res) {
        error = 'Could not save the queue to a new playlist. Try again.';
        return;
      }
      onClose();
      onSaved(res);
    } catch {
      error = 'Could not save the queue to a new playlist. Try again.';
    } finally {
      saving = false;
    }
  }

  async function pickExisting(playlist: Playlist) {
    if (saving || dedupedTracks.length === 0) return;
    saving = true;
    error = '';
    try {
      const res = await addQueueToExistingPlaylist(libraryStore, playlist, dedupedTracks);
      if (!res) {
        error = `Could not add tracks to "${playlist.name}". Try again.`;
        return;
      }
      onClose();
      onSaved(res);
    } catch {
      error = `Could not add tracks to "${playlist.name}". Try again.`;
    } finally {
      saving = false;
    }
  }
</script>

<dialog
  bind:this={dialogEl}
  closedby={saving ? 'none' : 'any'}
  use:dismissDialogOnBackdrop={close}
  oncancel={(event) => { if (saving) event.preventDefault(); }}
  onclose={() => { if (open && !dialogEl?.open) onClose(); }}
  aria-labelledby={id + '-title'}
  class="save-queue-dialog"
>
  <form onsubmit={submitNew} aria-busy={saving}>
    <div class="save-dialog-body">
      <header class="save-dialog-heading">
        <span class="save-dialog-icon" aria-hidden="true"><WaveIcon name="playlists" size={22} /></span>
        <div>
          <h2 id={id + '-title'}>Add queue to playlist</h2>
          <p class="mt-1 text-[12.5px] text-[var(--lw-text-secondary)]">
            Save {dedupedTracks.length} track{dedupedTracks.length === 1 ? '' : 's'} into a new playlist or add to an existing one.
          </p>
        </div>
      </header>

      <div class="mb-2 text-[10px] font-bold tracking-[0.9px] text-[var(--lw-text-tertiary)] uppercase">
        New playlist
      </div>
      <div class="flex items-center gap-2">
        <!-- svelte-ignore a11y_autofocus -->
        <input
          id={id + '-title-input'}
          class="lw-text-field h-[34px] min-w-0 flex-1 rounded-[10px] px-3 text-[13.5px]"
          bind:value={title}
          placeholder="Playlist name"
          disabled={saving}
          autofocus
        />
        <Buttons type="submit" variant="primary" size="sm" disabled={saving || !title.trim() || dedupedTracks.length === 0}>
          {saving ? 'Saving…' : 'Create'}
        </Buttons>
      </div>

      {#if editableTargets.length > 0}
        <div class="mt-4 mb-2 text-[10px] font-bold tracking-[0.9px] text-[var(--lw-text-tertiary)] uppercase">
          Add to existing ({editableTargets.length})
        </div>
        <div
          use:waveSmoothScroll
          class="lw-scroll max-h-[210px] overflow-y-auto rounded-[10px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface)]/55 p-1"
        >
          {#each editableTargets as playlist (playlist.id)}
            {@const newCount = countNewTracksForPlaylist(playlist, dedupedTracks, (tid) => libraryStore.trackById(tid))}
            {@const trackWord = playlist.trackIds.length === 1 ? 'track' : 'tracks'}
            <button
              type="button"
              disabled={saving}
              onclick={() => pickExisting(playlist)}
              class="flex w-full cursor-pointer items-center gap-2.5 rounded-[8px] px-2.5 py-2 text-left transition-colors hover:bg-[var(--lw-wash-hover)] disabled:cursor-default disabled:opacity-50"
            >
              <span class="shrink-0 text-[var(--lw-text-secondary)]"><WaveIcon name="playlists" size={15} /></span>
              <span class="min-w-0 flex-1">
                <span class="block truncate text-[13px] font-semibold text-[var(--lw-text-primary)]">{playlist.name}</span>
                <span class="block truncate text-[11.5px] text-[var(--lw-text-secondary)]">
                  {playlist.trackIds.length} {trackWord} · {newCount === 0 ? 'already added' : `+${newCount} new`}
                </span>
              </span>
            </button>
          {/each}
        </div>
      {/if}

      {#if error}<p class="mt-3 text-[12px] text-[var(--lw-danger)]" role="alert">{error}</p>{/if}
    </div>

    <div class="save-dialog-actions">
      <Buttons variant="ghost" onclick={close} disabled={saving}>Cancel</Buttons>
    </div>
  </form>
</dialog>

<style>
  .save-queue-dialog {
    width: round(nearest, min(440px, calc(100vw - 32px)), var(--lw-px-step, 1px));
  }
  .save-dialog-body {
    padding: 22px round(nearest, clamp(18px, 5vw, 24px), var(--lw-px-step, 1px)) 18px;
  }
  .save-dialog-heading {
    display: flex;
    align-items: center;
    gap: 12px;
    margin-bottom: 18px;
  }
  .save-dialog-icon {
    display: grid;
    flex: none;
    width: 42px;
    height: 42px;
    place-items: center;
    border: 1px solid var(--lw-outline-soft);
    border-radius: 10px;
    background: color-mix(in srgb, var(--lw-accent) 16%, var(--lw-surface-raised));
    color: var(--lw-text-primary);
  }
  .save-dialog-heading h2 {
    font-size: 20px;
    font-weight: 700;
    line-height: 1.15;
    letter-spacing: -0.03em;
  }
  .save-dialog-actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    padding: 12px round(nearest, clamp(18px, 5vw, 24px), var(--lw-px-step, 1px));
    border-top: 1px solid var(--lw-divider);
    background: color-mix(in srgb, var(--lw-surface) 40%, var(--lw-surface-raised));
  }
</style>
