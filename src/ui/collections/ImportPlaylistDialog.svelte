<script lang="ts">
  import { invoke } from '@tauri-apps/api/core';
  import { dismissDialogOnBackdrop } from '$src/app/accessibility';
  import { isTauriRuntime } from '$src/lib/ipc';
  import { featuresStore } from '$src/state/features.svelte';
  import { libraryStore } from '$src/state/library.svelte';
  import Buttons from '$src/ui/components/Buttons.svelte';
  import WaveIcon from '$src/ui/theme/WaveIcon.svelte';
  import {
    detectPlaylistLinkSource,
    isMixOrRadioPlaylistUrl,
    playlistLinkSourceLabel,
    playlistTransferError,
    type PlaylistImportPreview,
    type PlaylistLinkSource,
  } from './playlistTransfer';

  interface Props {
    open: boolean;
    onClose: () => void;
    onImported?: (id: string) => void;
  }

  let { open, onClose, onImported }: Props = $props();
  const id = $props.id();

  let dialogEl = $state<HTMLDialogElement | null>(null);
  let fileInput = $state<HTMLInputElement | null>(null);
  let rawLink = $state('');
  let preview = $state<PlaylistImportPreview | null>(null);
  let previewTitle = $state('');
  let busy = $state(false);
  let busyLabel = $state('Matching tracks…');
  let error = $state('');

  let detectedSource = $derived<PlaylistLinkSource | null>(detectPlaylistLinkSource(rawLink));
  let trimmedLink = $derived(rawLink.trim());
  let canFetchLink = $derived(Boolean(trimmedLink) && !busy);
  let canImport = $derived(Boolean(preview && preview.matchedTracks.length > 0 && !busy));

  $effect(() => {
    if (!dialogEl) return;
    if (open && !dialogEl.open) {
      resetState();
      dialogEl.showModal();
    } else if (!open && dialogEl.open) {
      dialogEl.close();
    }
  });

  function resetState() {
    rawLink = '';
    preview = null;
    previewTitle = '';
    busy = false;
    error = '';
  }

  function close() {
    if (!busy) onClose();
  }

  function formatDuration(sec: number): string {
    const safe = Math.max(0, Math.round(sec));
    const mins = Math.floor(safe / 60);
    const rem = safe % 60;
    return `${mins}:${String(rem).padStart(2, '0')}`;
  }

  async function previewLink(e?: Event) {
    e?.preventDefault();
    if (!trimmedLink || busy) return;
    error = '';

    if (isMixOrRadioPlaylistUrl(trimmedLink)) {
      error = 'Mixes and radio cannot be imported. Paste a playlist link instead.';
      return;
    }

    if (!isTauriRuntime()) {
      error = 'Playlist link matching requires the desktop app runtime.';
      return;
    }

    busy = true;
    busyLabel = `Loading ${playlistLinkSourceLabel(detectedSource)} playlist…`;
    try {
      const res = await invoke<PlaylistImportPreview>('playlist_preview_link', {
        rawLink: trimmedLink,
      });
      preview = res;
      previewTitle = res.title;
    } catch (err) {
      error = playlistTransferError(
        err,
        'Could not import that link. Check it is a public playlist and try again.',
      );
    } finally {
      busy = false;
    }
  }

  async function handleFileChange(e: Event) {
    const input = e.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    input.value = '';
    if (!file || busy) return;

    error = '';
    if (!isTauriRuntime()) {
      error = 'Playlist file matching requires the desktop app runtime.';
      return;
    }

    busy = true;
    busyLabel = `Matching tracks from ${file.name}…`;
    try {
      const buf = await file.arrayBuffer();
      const bytes = Array.from(new Uint8Array(buf));
      const res = await invoke<PlaylistImportPreview>('playlist_preview_file', {
        bytes,
        filename: file.name,
      });
      preview = res;
      previewTitle = res.title;
    } catch (err) {
      error = playlistTransferError(err, 'Could not read tracks from that file.');
    } finally {
      busy = false;
    }
  }

  async function confirmImport() {
    if (!preview || busy || preview.matchedTracks.length === 0) return;
    busy = true;
    busyLabel = 'Creating playlist…';
    error = '';
    try {
      const created = await libraryStore.importPlaylistPreview({
        ...preview,
        title: previewTitle.trim() || preview.title,
      });
      if (!created) {
        error = 'Could not save the imported playlist. Try again.';
        return;
      }
      featuresStore.showToast({
        title: `Imported ${created.name}`,
        subtitle: `${preview.matchedTracks.length} ${preview.matchedTracks.length === 1 ? 'track' : 'tracks'}`,
        severity: 'success',
      });
      onClose();
      onImported?.(created.id);
    } catch (err) {
      error = playlistTransferError(err, 'Could not save the imported playlist.');
    } finally {
      busy = false;
    }
  }
</script>

<dialog
  bind:this={dialogEl}
  closedby={busy ? 'none' : 'any'}
  use:dismissDialogOnBackdrop={close}
  oncancel={(event) => { if (busy) event.preventDefault(); }}
  onclose={() => { if (open && !dialogEl?.open) onClose(); }}
  aria-labelledby={id + '-title'}
  class="import-playlist-dialog"
>
  <input
    bind:this={fileInput}
    type="file"
    accept=".m3u,.m3u8,.csv,.tsv,.txt,text/csv,text/plain,audio/x-mpegurl"
    class="hidden"
    onchange={handleFileChange}
  />

  <div class="import-dialog-body" aria-busy={busy}>
    <header class="import-dialog-heading">
      <span class="import-dialog-icon" aria-hidden="true">
        <WaveIcon name="download" size={22} />
      </span>
      <div class="min-w-0 flex-1">
        <h2 id={id + '-title'}>Import playlist</h2>
        <p class="import-dialog-subtitle">
          Paste a public YouTube, Spotify, or Apple Music link, or import an M3U / CSV file.
        </p>
      </div>
    </header>

    {#if !preview}
      <form onsubmit={previewLink} class="import-form">
        <div class="import-field">
          <div class="import-label-row">
            <label for={id + '-link'}>Playlist link</label>
            {#if detectedSource}
              <span class="source-pill">{playlistLinkSourceLabel(detectedSource)}</span>
            {/if}
          </div>
          <div class="import-link-row">
            <!-- svelte-ignore a11y_autofocus -->
            <input
              id={id + '-link'}
              class="lw-text-field import-input"
              bind:value={rawLink}
              placeholder="https://open.spotify.com/playlist/… or YouTube / Apple Music link"
              disabled={busy}
              autofocus
            />
            <Buttons type="submit" variant="secondary" disabled={!canFetchLink}>
              {busy ? 'Loading…' : 'Preview'}
            </Buttons>
          </div>
        </div>

        <div class="import-or" aria-hidden="true">
          <span></span>
          <small>or</small>
          <span></span>
        </div>

        <div class="import-file-box">
          <div>
            <strong>Import from file</strong>
            <p>Supports `.m3u`, `.m3u8`, `.csv`, `.tsv`, and plain track lists.</p>
          </div>
          <Buttons variant="secondary" disabled={busy} onclick={() => fileInput?.click()}>
            <WaveIcon name="upload" size={14} /> Choose file
          </Buttons>
        </div>
      </form>
    {:else}
      <div class="import-preview">
        <div class="import-field">
          <label for={id + '-name'}>Playlist name</label>
          <input
            id={id + '-name'}
            class="lw-text-field import-input"
            bind:value={previewTitle}
            placeholder="Imported playlist"
            disabled={busy}
          />
        </div>

        <div class="preview-summary">
          <span>
            Matched <strong>{preview.matchedTracks.length}</strong> of {preview.totalRows}
            {preview.totalRows === 1 ? 'track' : 'tracks'}
          </span>
          <button
            type="button"
            class="preview-reset-btn"
            disabled={busy}
            onclick={() => { preview = null; error = ''; }}
          >
            Try another source
          </button>
        </div>

        <ul class="preview-list" aria-label="Matched tracks">
          {#each preview.matchedTracks as track, idx (track.videoId || `${track.name}-${idx}`)}
            <li class="preview-row">
              <span class="preview-index">{idx + 1}</span>
              <div class="preview-track-info">
                <strong title={track.name}>{track.name}</strong>
                <span title={track.artist}>{track.artist || 'Unknown Artist'}</span>
              </div>
              {#if track.durationSeconds > 0}
                <span class="preview-dur">{formatDuration(track.durationSeconds)}</span>
              {/if}
            </li>
          {/each}
        </ul>
      </div>
    {/if}

    {#if busy}
      <p class="import-status" role="status">{busyLabel}</p>
    {/if}
    {#if error}
      <p class="import-error" role="alert">{error}</p>
    {/if}
  </div>

  <div class="import-dialog-actions">
    <Buttons variant="ghost" onclick={close} disabled={busy}>Cancel</Buttons>
    {#if preview}
      <Buttons variant="primary" disabled={!canImport} onclick={confirmImport}>
        {busy
          ? 'Importing…'
          : `Import ${preview.matchedTracks.length} ${preview.matchedTracks.length === 1 ? 'track' : 'tracks'}`}
      </Buttons>
    {/if}
  </div>
</dialog>

<style>
  .import-playlist-dialog {
    width: round(nearest, min(500px, calc(100vw - 32px)), var(--lw-px-step, 1px));
  }

  .import-dialog-body {
    padding: 24px round(nearest, clamp(18px, 5vw, 26px), var(--lw-px-step, 1px)) 20px;
  }

  .import-dialog-heading {
    display: flex;
    align-items: center;
    gap: 14px;
    margin-bottom: 18px;
  }

  .import-dialog-icon {
    display: grid;
    flex: none;
    width: 44px;
    height: 44px;
    place-items: center;
    border: 1px solid var(--lw-outline-soft);
    border-radius: 10px;
    background: color-mix(in srgb, var(--lw-accent) 16%, var(--lw-surface-raised));
    color: var(--lw-text-primary);
  }

  .import-dialog-heading h2 {
    font-size: 22px;
    font-weight: 750;
    line-height: 1.15;
    letter-spacing: -0.035em;
  }

  .import-dialog-subtitle {
    margin-top: 4px;
    color: var(--lw-text-secondary);
    font-size: 12.5px;
    line-height: 1.45;
  }

  .import-form,
  .import-preview {
    display: grid;
    gap: 14px;
  }

  .import-field {
    display: grid;
    gap: 6px;
  }

  .import-label-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }

  .import-field label {
    font-size: 13px;
    font-weight: 650;
  }

  .source-pill {
    padding: 2px 8px;
    border-radius: 999px;
    background: color-mix(in srgb, var(--lw-accent) 16%, transparent);
    color: var(--lw-accent-ink);
    font-size: 11px;
    font-weight: 650;
  }

  .import-link-row {
    display: flex;
    gap: 8px;
    align-items: center;
  }

  .import-input {
    min-width: 0;
    width: 100%;
    height: 36px;
    padding-inline: 12px;
    border-radius: 10px;
    font-size: 13.5px;
  }

  .import-or {
    display: grid;
    grid-template-columns: 1fr auto 1fr;
    align-items: center;
    gap: 10px;
    color: var(--lw-text-tertiary);
    font-size: 11px;
    text-transform: uppercase;
    letter-spacing: 0.08em;
  }

  .import-or span {
    height: 1px;
    background: var(--lw-divider);
  }

  .import-file-box {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 12px 14px;
    border: 1px dashed var(--lw-outline);
    border-radius: 12px;
    background: color-mix(in srgb, var(--lw-surface) 60%, transparent);
  }

  .import-file-box strong {
    display: block;
    font-size: 13px;
    font-weight: 650;
  }

  .import-file-box p {
    margin-top: 2px;
    color: var(--lw-text-secondary);
    font-size: 11.5px;
  }

  .preview-summary {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    font-size: 12.5px;
    color: var(--lw-text-secondary);
  }

  .preview-summary strong {
    color: var(--lw-text-primary);
  }

  .preview-reset-btn {
    border: 0;
    background: transparent;
    color: var(--lw-accent-ink);
    font-size: 12px;
    font-weight: 600;
    cursor: pointer;
  }

  .preview-reset-btn:hover {
    text-decoration: underline;
  }

  .preview-list {
    max-height: 190px;
    overflow-y: auto;
    border: 1px solid var(--lw-outline-soft);
    border-radius: 10px;
    background: var(--lw-surface);
  }

  .preview-list::-webkit-scrollbar {
    width: 4px;
    height: 4px;
  }

  .preview-list::-webkit-scrollbar-button {
    display: none;
    width: 0;
    height: 0;
  }

  .preview-list::-webkit-scrollbar-track {
    background: transparent;
  }

  .preview-list::-webkit-scrollbar-thumb {
    border-radius: 999px;
    background: transparent;
  }

  .preview-list:hover::-webkit-scrollbar-thumb {
    background: var(--lw-scrollbar-thumb);
  }

  .preview-row {
    display: grid;
    grid-template-columns: 24px minmax(0, 1fr) auto;
    align-items: center;
    gap: 10px;
    padding: 7px 11px;
    border-bottom: 1px solid var(--lw-divider);
  }

  .preview-row:last-child {
    border-bottom: 0;
  }

  .preview-index,
  .preview-dur {
    color: var(--lw-text-tertiary);
    font-size: 11.5px;
    font-variant-numeric: tabular-nums;
  }

  .preview-track-info {
    min-width: 0;
  }

  .preview-track-info strong,
  .preview-track-info span {
    display: block;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .preview-track-info strong {
    font-size: 12.5px;
    font-weight: 600;
    color: var(--lw-text-primary);
  }

  .preview-track-info span {
    font-size: 11px;
    color: var(--lw-text-secondary);
  }

  .import-status {
    margin-top: 12px;
    color: var(--lw-text-secondary);
    font-size: 12px;
  }

  .import-error {
    margin-top: 12px;
    color: var(--lw-danger);
    font-size: 12px;
    line-height: 1.45;
  }

  .import-dialog-actions {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: 8px;
    padding: 14px round(nearest, clamp(18px, 5vw, 26px), var(--lw-px-step, 1px));
    border-top: 1px solid var(--lw-divider);
    background: color-mix(in srgb, var(--lw-surface) 40%, var(--lw-surface-raised));
  }
</style>
