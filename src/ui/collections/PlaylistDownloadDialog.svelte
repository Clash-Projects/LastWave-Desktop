<script lang="ts">
  import { dismissDialogOnBackdrop } from '$src/app/accessibility';
  import { enqueuePlaylistDownload } from '$src/app/playlistActions';
  import { libraryStore } from '$src/state/library.svelte';
  import { settingsStore } from '$src/state/settings.svelte';
  import type { Track } from '$src/state/types';
  import Buttons from '$src/ui/components/Buttons.svelte';
  import WaveIcon from '$src/ui/theme/WaveIcon.svelte';

  interface Props {
    open: boolean;
    playlistName: string;
    tracks: readonly Track[];
    onClose: () => void;
  }

  let { open, playlistName, tracks, onClose }: Props = $props();
  const id = $props.id();
  let dialogEl = $state<HTMLDialogElement | null>(null);
  let createFolder = $state(false);
  let checking = $state(false);

  let count = $derived(tracks.length);
  let label = $derived(playlistName.trim() || 'Playlist');

  $effect(() => {
    if (!dialogEl) return;
    if (open && !dialogEl.open) {
      createFolder = false;
      dialogEl.showModal();
      // A queued track can fail while the Downloads page is closed.
      let cancelled = false;
      checking = true;
      void libraryStore.refreshDownloads().finally(() => {
        if (!cancelled) checking = false;
      });
      return () => { cancelled = true; };
    } else if (!open && dialogEl.open) {
      dialogEl.close();
    }
  });

  function close() {
    if (open) onClose();
  }

  function submit(e: SubmitEvent) {
    e.preventDefault();
    if (checking || count === 0) return;
    enqueuePlaylistDownload(playlistName, tracks, createFolder);
    onClose();
  }
</script>

<dialog
  bind:this={dialogEl}
  closedby="any"
  use:dismissDialogOnBackdrop={close}
  onclose={() => { if (open && !dialogEl?.open) onClose(); }}
  aria-labelledby={id + '-title'}
  class="playlist-download-dialog"
>
  <form onsubmit={submit}>
    <div class="download-dialog-body">
      <header class="download-dialog-heading">
        <span class="download-dialog-icon" aria-hidden="true"><WaveIcon name="download" size={21} /></span>
        <h2 id={id + '-title'}>Save playlist offline</h2>
      </header>
      <p class="download-dialog-summary">
        {count} {count === 1 ? 'track' : 'tracks'} from <strong>{label}</strong>.
        {#if settingsStore.downloadDir}
          <br />Download folder <strong class="select-text">{settingsStore.downloadDir}</strong>
        {/if}
      </p>
      <label class="download-folder-option">
        <input type="checkbox" bind:checked={createFolder} />
        <span>
          <strong>Create a folder for this playlist</strong>
          <small>
            New downloads go into a folder named after the playlist. Existing files stay where they are.
          </small>
        </span>
      </label>
    </div>
    <div class="download-dialog-actions">
      <Buttons variant="ghost" onclick={close}>Cancel</Buttons>
      <Buttons type="submit" variant="primary" disabled={checking || count === 0}>Save offline</Buttons>
    </div>
  </form>
</dialog>

<style>
  .playlist-download-dialog {
    width: round(nearest, min(440px, calc(100vw - 32px)), var(--lw-px-step, 1px));
  }
  .download-dialog-body {
    padding: 22px round(nearest, clamp(18px, 5vw, 24px), var(--lw-px-step, 1px)) 20px;
  }
  .download-dialog-heading {
    display: flex;
    align-items: center;
    gap: 12px;
    margin-bottom: 14px;
  }
  .download-dialog-icon {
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
  .download-dialog-heading h2 {
    font-size: 20px;
    font-weight: 700;
    line-height: 1.15;
    letter-spacing: -0.03em;
  }
  .download-dialog-summary {
    margin: 0 0 16px;
    color: var(--lw-text-secondary);
    font-size: 13px;
    line-height: 1.5;
  }
  .download-dialog-summary strong {
    overflow-wrap: anywhere;
    color: var(--lw-text-primary);
    font-weight: 600;
  }
  .download-folder-option {
    display: flex;
    align-items: flex-start;
    gap: 10px;
    padding: 12px;
    border: 1px solid var(--lw-outline-soft);
    border-radius: 10px;
    background: var(--lw-surface);
    cursor: pointer;
  }
  .download-folder-option input {
    width: 16px;
    height: 16px;
    margin-top: 1px;
    accent-color: var(--lw-accent);
    flex: none;
  }
  .download-folder-option span {
    display: grid;
    gap: 3px;
  }
  .download-folder-option strong {
    color: var(--lw-text-primary);
    font-size: 13px;
    font-weight: 600;
  }
  .download-folder-option small {
    color: var(--lw-text-secondary);
    font-size: 12px;
    line-height: 1.45;
  }
  .download-dialog-actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    padding: 12px round(nearest, clamp(18px, 5vw, 24px), var(--lw-px-step, 1px));
    border-top: 1px solid var(--lw-divider);
    background: color-mix(in srgb, var(--lw-surface) 40%, var(--lw-surface-raised));
  }
</style>
