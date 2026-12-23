<script lang="ts">
  import { dismissDialogOnBackdrop } from '$src/app/accessibility';
  import { router } from '$src/app/router.svelte';
  import { playTrackNow } from '$src/app/trackActions';
  import { ipcInvoke, isTauriRuntime } from '$src/lib/ipc';
  import { featuresStore } from '$src/state/features.svelte';
  import { libraryStore } from '$src/state/library.svelte';
  import { selectionScope } from '$src/state/trackClipboard.svelte';
  import type { Track } from '$src/state/types';
  import Buttons from '$src/ui/components/Buttons.svelte';
  import Artwork from '$src/ui/components/Artwork.svelte';
  import DesktopTable from '$src/ui/components/DesktopTable.svelte';
  import HeroHeader from '$src/ui/components/HeroHeader.svelte';
  import Input from '$src/ui/components/Input.svelte';
  import Select, { type SelectOption } from '$src/ui/components/Select.svelte';
  import States from '$src/ui/components/States.svelte';
  import { matchesTrackFilter } from '$src/ui/search/searchResults';
  import WaveIcon from '$src/ui/theme/WaveIcon.svelte';
  import {
    formatCsvFallback,
    formatM3uFallback,
    playlistTransferError,
    sortPlaylistTracks,
    toPlaylistFileRows,
    toSafePlaylistFilename,
    type PlaylistSortBy,
  } from './playlistTransfer';

  interface Props {
    playlistId: string;
  }

  const SORT_OPTIONS: ReadonlyArray<SelectOption<PlaylistSortBy>> = [
    { value: 'custom', label: 'Custom order' },
    { value: 'title', label: 'Title' },
    { value: 'artist', label: 'Artist' },
    { value: 'duration', label: 'Duration' },
  ];

  let { playlistId }: Props = $props();
  let pageEl = $state<HTMLDivElement | null>(null);
  let filter = $state('');
  let sortBy = $state<PlaylistSortBy>('custom');
  let sortAsc = $state(true);
  let exporting = $state<'m3u' | 'csv' | null>(null);

  let renameOpen = $state(false);
  let renameDraft = $state('');
  let coverDraft = $state('');
  let renameDialog = $state<HTMLDialogElement | null>(null);
  let coverInput = $state<HTMLInputElement | null>(null);

  let deleteOpen = $state(false);
  let deleteDialog = $state<HTMLDialogElement | null>(null);

  const renameId = $props.id();

  // No fallback: an unknown id used to show the first library playlist instead.
  let playlist = $derived(libraryStore.playlists.find((p) => p.id === playlistId));
  let canEdit = $derived(
    Boolean(
      playlist &&
      playlist.source === 'local' &&
      playlist.mode !== 'local' &&
      playlist.id !== 'pl-liked' &&
      playlist.id !== 'pl-local',
    ),
  );

  async function pasteTracksIntoPlaylist(copied: Track[]) {
    if (!playlist || !canEdit || copied.length === 0) return;
    const added = await libraryStore.addTracksToPlaylist(playlist.id, copied);
    if (added === null) {
      featuresStore.showToast({ title: `Could not paste into ${playlist.name}`, severity: 'warning' });
      return;
    }
    featuresStore.showToast({
      title:
        added > 0
          ? `Pasted ${added} ${added === 1 ? 'track' : 'tracks'} into ${playlist.name}`
          : `All copied tracks are already in ${playlist.name}`,
      severity: added > 0 ? 'success' : 'info',
    });
  }

  $effect(() => {
    const scopeId = `playlist-page-${playlistId}`;
    return selectionScope.register({
      id: scopeId,
      element: () => pageEl,
      priority: 10,
      canPaste: () => canEdit,
      onPaste: pasteTracksIntoPlaylist,
    });
  });
  let allTracks = $derived(playlist ? libraryStore.tracksByIds(playlist.trackIds) : []);
  let coverArt = $derived(playlist ? libraryStore.playlistCoverUrl(playlist) : '');
  let fallbackTrack = $derived(
    allTracks.find((t) => Boolean(t.artworkUrl)) ?? allTracks[0] ?? null,
  );
  let sortedTracks = $derived(sortPlaylistTracks(allTracks, sortBy, sortAsc));
  let tracks = $derived.by(() => {
    const q = filter.trim().toLowerCase();
    if (!q) return sortedTracks;
    return sortedTracks.filter((t) => matchesTrackFilter(t, q));
  });

  $effect(() => {
    if (!renameDialog) return;
    if (renameOpen && !renameDialog.open) {
      renameDraft = playlist?.name ?? '';
      coverDraft = playlist?.customCoverUrl ?? '';
      renameDialog.showModal();
    } else if (!renameOpen && renameDialog.open) {
      renameDialog.close();
    }
  });

  $effect(() => {
    if (!deleteDialog) return;
    if (deleteOpen && !deleteDialog.open) {
      deleteDialog.showModal();
    } else if (!deleteOpen && deleteDialog.open) {
      deleteDialog.close();
    }
  });

  function shufflePlaylist() {
    if (tracks.length === 0) return;
    const shuffled = [...tracks].sort(() => Math.random() - 0.5);
    playTrackNow(shuffled[0], shuffled);
  }

  async function exportPlaylist(format: 'm3u' | 'csv') {
    if (!playlist || sortedTracks.length === 0 || exporting) return;
    exporting = format;
    try {
      const rows = toPlaylistFileRows(sortedTracks);
      let content: string | null = null;
      if (isTauriRuntime()) {
        content = format === 'm3u'
          ? await ipcInvoke<string>('playlist_export_m3u', { title: playlist.name, rows })
          : await ipcInvoke<string>('playlist_export_csv', { rows });
      }
      if (!content) {
        content = format === 'm3u' ? formatM3uFallback(playlist.name, rows) : formatCsvFallback(rows);
      }

      const mime = format === 'csv' ? 'text/csv;charset=utf-8' : 'audio/x-mpegurl;charset=utf-8';
      const blob = new Blob([content], { type: mime });
      const url = URL.createObjectURL(blob);
      const anchor = document.createElement('a');
      anchor.href = url;
      anchor.download = toSafePlaylistFilename(playlist.name, format);
      anchor.click();
      URL.revokeObjectURL(url);

      featuresStore.showToast({
        title: `Exported ${format.toUpperCase()}`,
        subtitle: toSafePlaylistFilename(playlist.name, format),
        severity: 'success',
      });
    } catch (err) {
      featuresStore.showToast({
        title: `Could not export ${format.toUpperCase()}`,
        subtitle: playlistTransferError(err, 'Try again.'),
        severity: 'error',
      });
    } finally {
      exporting = null;
    }
  }

  async function onPickCoverFile(e: Event) {
    const input = e.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    input.value = '';
    if (!file) return;

    const dataUrl = await new Promise<string>((resolve) => {
      const img = new Image();
      const objUrl = URL.createObjectURL(file);
      img.onload = () => {
        const size = 512;
        const canvas = document.createElement('canvas');
        canvas.width = size;
        canvas.height = size;
        const ctx = canvas.getContext('2d');
        if (ctx) {
          const minDim = Math.min(img.width, img.height);
          const sx = (img.width - minDim) / 2;
          const sy = (img.height - minDim) / 2;
          ctx.drawImage(img, sx, sy, minDim, minDim, 0, 0, size, size);
          resolve(canvas.toDataURL('image/jpeg', 0.9));
        } else {
          resolve('');
        }
        URL.revokeObjectURL(objUrl);
      };
      img.onerror = () => {
        URL.revokeObjectURL(objUrl);
        resolve('');
      };
      img.src = objUrl;
    });

    if (dataUrl) {
      coverDraft = dataUrl;
    } else {
      featuresStore.showToast({
        title: 'Could not read image',
        subtitle: 'Please choose a valid image file.',
        severity: 'warning',
      });
    }
  }

  function submitRename(e: SubmitEvent) {
    e.preventDefault();
    const clean = renameDraft.trim();
    if (!playlist || !clean) return;
    const nameChanged = clean !== playlist.name;
    const coverChanged = coverDraft !== (playlist.customCoverUrl ?? '');
    if (nameChanged) libraryStore.renamePlaylist(playlist.id, clean);
    if (coverChanged) libraryStore.setPlaylistCustomCover(playlist.id, coverDraft);
    renameOpen = false;
    if (nameChanged || coverChanged) {
      featuresStore.showToast({
        title: 'Playlist updated',
        subtitle: clean,
        severity: 'success',
      });
    }
  }

  function confirmDelete() {
    if (!playlist) return;
    const name = playlist.name;
    const id = playlist.id;
    deleteOpen = false;
    router.navigate('/playlists');
    libraryStore.deletePlaylist(id);
    featuresStore.showToast({ title: 'Deleted playlist', subtitle: name, severity: 'info' });
  }
</script>

<div bind:this={pageEl} class="space-y-5 px-8 py-8 pb-10">
  {#if playlist}
    <HeroHeader
      overline="Playlist"
      title={playlist.name}
      subtitle={playlist.description}
      meta="{allTracks.length} {allTracks.length === 1 ? 'track' : 'tracks'} · {playlist.owner}{playlist.updatedAt ? ` · Updated ${playlist.updatedAt}` : ''}"
      artworkUrl={coverArt}
      fallbackKind={coverArt ? 'album' : 'track'}
      fallbackLabel={coverArt ? playlist.name : fallbackTrack?.title}
      fallbackArtist={coverArt ? playlist.owner : fallbackTrack?.artist}
      fallbackAlbum={coverArt ? '' : fallbackTrack?.album}
      onArtworkClick={canEdit ? () => (renameOpen = true) : undefined}
      artworkActionLabel="Edit playlist details"
    >
      {#snippet actions()}
        <Buttons variant="primary" disabled={tracks.length === 0} onclick={() => tracks[0] && playTrackNow(tracks[0], tracks)}>
          <WaveIcon name="play" size={15} filled /> Play All
        </Buttons>
        <Buttons variant="secondary" disabled={tracks.length === 0} onclick={shufflePlaylist}>
          <WaveIcon name="shuffle" size={14} /> Shuffle
        </Buttons>
        <Buttons variant="secondary" onclick={() => libraryStore.togglePinPlaylist(playlist.id)}>
          <WaveIcon name="pin" size={14} /> {playlist.pinned ? 'Pinned' : 'Pin'}
        </Buttons>
        <Buttons
          variant="secondary"
          disabled={sortedTracks.length === 0 || exporting !== null}
          tooltip="Export as M3U playlist"
          onclick={() => exportPlaylist('m3u')}
        >
          <WaveIcon name="download" size={14} /> {exporting === 'm3u' ? 'Exporting…' : 'M3U'}
        </Buttons>
        <Buttons
          variant="secondary"
          disabled={sortedTracks.length === 0 || exporting !== null}
          tooltip="Export as CSV spreadsheet"
          onclick={() => exportPlaylist('csv')}
        >
          <WaveIcon name="download" size={14} /> {exporting === 'csv' ? 'Exporting…' : 'CSV'}
        </Buttons>
        {#if canEdit}
          <Buttons variant="ghost" tooltip="Edit name or cover art" onclick={() => (renameOpen = true)}>
            <WaveIcon name="edit" size={14} /> Edit
          </Buttons>
          <Buttons variant="danger" tooltip="Delete playlist" onclick={() => (deleteOpen = true)}>
            <WaveIcon name="trash" size={14} /> Delete
          </Buttons>
        {/if}
      {/snippet}
    </HeroHeader>

    {#if allTracks.length > 0}
      <div class="flex flex-wrap items-center gap-2.5">
        <div class="min-w-[220px] flex-1 max-w-[340px]">
          <Input type="search" bind:value={filter} placeholder="Filter tracks…" />
        </div>
        <div class="flex items-center gap-1.5">
          <div class="w-[155px]">
            <Select bind:value={sortBy} options={SORT_OPTIONS} label="Sort tracks" />
          </div>
          <Buttons
            variant="secondary"
            size="icon"
            tooltip={sortAsc ? 'Sort ascending' : 'Sort descending'}
            onclick={() => (sortAsc = !sortAsc)}
          >
            <WaveIcon name={sortAsc ? 'sortUp' : 'sortDown'} size={15} />
          </Buttons>
        </div>
      </div>
      <DesktopTable
        {tracks}
        selectionLabel={playlist.name}
        onPaste={canEdit ? pasteTracksIntoPlaylist : undefined}
        removeLabel={playlist.source === 'local' && playlist.mode !== 'local' ? 'Remove from playlist' : undefined}
        onRemove={playlist.source === 'local' && playlist.mode !== 'local'
          ? (track) => libraryStore.removeTrackFromPlaylist(playlist.id, track.id, track)
          : undefined}
        onRemoveMany={playlist.source === 'local' && playlist.mode !== 'local'
          ? (entries) => libraryStore.removeTracksFromPlaylist(playlist.id, entries.map((e) => e.track))
          : undefined}
      />
    {:else}
      <States icon="queue" title="Playlist is empty" description="Right-click any track to add it to this playlist." />
    {/if}
  {:else}
    <States icon="playlists" title="Playlist not found" description="It may have been deleted. Open Playlists to pick another one." />
  {/if}
</div>

<dialog
  bind:this={renameDialog}
  closedby="any"
  use:dismissDialogOnBackdrop={() => (renameOpen = false)}
  onclose={() => { if (renameOpen && !renameDialog?.open) renameOpen = false; }}
  aria-labelledby={renameId + '-rename-title'}
  class="w-[min(440px,calc(100vw-32px))]"
>
  <input
    bind:this={coverInput}
    type="file"
    accept="image/*"
    class="hidden"
    onchange={onPickCoverFile}
  />
  <form onsubmit={submitRename} class="space-y-4 p-6">
    <h2 id={renameId + '-rename-title'} class="text-[20px] font-bold tracking-tight">Edit playlist</h2>
    <div class="flex items-center gap-4">
      <button
        type="button"
        onclick={() => coverInput?.click()}
        aria-label="Choose playlist cover image"
        class="group relative shrink-0 cursor-pointer rounded-[12px] focus-visible:outline-2"
      >
        <Artwork
          src={coverDraft || (playlist?.customCoverUrl ? (fallbackTrack ? libraryStore.trackWithMetadata(fallbackTrack).artworkUrl : '') : coverArt)}
          label={coverDraft ? renameDraft || playlist?.name || 'Playlist' : (fallbackTrack?.title ?? playlist?.name ?? 'Playlist')}
          artist={coverDraft ? '' : (fallbackTrack?.artist ?? '')}
          album={coverDraft ? '' : (fallbackTrack?.album ?? '')}
          kind={coverDraft ? 'album' : (fallbackTrack ? 'track' : 'album')}
          upgrade={!coverDraft && Boolean(fallbackTrack)}
          size={88}
          radius={12}
        />
        <span class="pointer-events-none absolute inset-0 flex items-center justify-center rounded-[12px] bg-black/50 opacity-0 transition-opacity duration-[140ms] group-hover:opacity-100">
          <WaveIcon name="edit" size={16} class="text-white" />
        </span>
      </button>
      <div class="min-w-0 flex-1 space-y-2">
        <div class="text-[12.5px] text-[var(--lw-text-secondary)]">
          {coverDraft ? 'Custom cover image selected' : 'Using song cover art by default'}
        </div>
        <div class="flex flex-wrap gap-2">
          <Buttons variant="secondary" size="sm" onclick={() => coverInput?.click()}>
            <WaveIcon name="upload" size={13} /> Choose cover
          </Buttons>
          {#if coverDraft}
            <Buttons variant="ghost" size="sm" onclick={() => (coverDraft = '')}>
              Reset to song cover
            </Buttons>
          {/if}
        </div>
      </div>
    </div>
    <div class="space-y-1.5">
      <label for={renameId + '-rename-input'} class="block text-[13px] font-semibold">Name</label>
      <!-- svelte-ignore a11y_autofocus -->
      <input
        id={renameId + '-rename-input'}
        class="lw-text-field h-[36px] w-full rounded-[10px] px-3 text-[14px]"
        bind:value={renameDraft}
        placeholder="Playlist name"
        autofocus
      />
    </div>
    <div class="flex justify-end gap-2 pt-2">
      <Buttons variant="ghost" onclick={() => (renameOpen = false)}>Cancel</Buttons>
      <Buttons type="submit" variant="primary" disabled={!renameDraft.trim()}>Save</Buttons>
    </div>
  </form>
</dialog>

<dialog
  bind:this={deleteDialog}
  closedby="any"
  use:dismissDialogOnBackdrop={() => (deleteOpen = false)}
  onclose={() => { if (deleteOpen && !deleteDialog?.open) deleteOpen = false; }}
  aria-labelledby={renameId + '-delete-title'}
  class="w-[min(420px,calc(100vw-32px))]"
>
  <div class="space-y-3 p-6">
    <h2 id={renameId + '-delete-title'} class="text-[20px] font-bold tracking-tight">Delete playlist?</h2>
    <p class="text-[13px] leading-relaxed text-[var(--lw-text-secondary)]">
      “{playlist?.name}” will be removed from your library, including any linked copy on YouTube Music.
    </p>
    <div class="flex justify-end gap-2 pt-2">
      <Buttons variant="ghost" onclick={() => (deleteOpen = false)}>Cancel</Buttons>
      <Buttons variant="danger" onclick={confirmDelete}>Delete</Buttons>
    </div>
  </div>
</dialog>
