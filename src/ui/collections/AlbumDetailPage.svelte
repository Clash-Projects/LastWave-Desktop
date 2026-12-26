<script lang="ts">
  import { playTrackNow } from '$src/app/trackActions';
  import { ipcInvoke, isTauriRuntime } from '$src/lib/ipc';
  import { featuresStore } from '$src/state/features.svelte';
  import { libraryStore, mapYtTrack } from '$src/state/library.svelte';
  import type { Album, Track } from '$src/state/types';
  import Buttons from '$src/ui/components/Buttons.svelte';
  import { contextMenu } from '$src/ui/components/contextMenuState.svelte';
  import DesktopTable from '$src/ui/components/DesktopTable.svelte';
  import HeroHeader from '$src/ui/components/HeroHeader.svelte';
  import Skeletons from '$src/ui/components/Skeletons.svelte';
  import States from '$src/ui/components/States.svelte';
  import WaveIcon from '$src/ui/theme/WaveIcon.svelte';

  import { splitArtistNames } from '$src/lib/artistNames';
  import { loadAlbumYears, originalAlbumYear, type AlbumYear } from './albumYears';

  interface Props {
    albumId: string;
  }

  let { albumId }: Props = $props();
  let loading = $state(isTauriRuntime());
  let fetchedAlbum = $state<Album | null>(null);
  let fetchedTracks = $state<Track[]>([]);

  $effect(() => {
    const id = albumId;
    if (!id || !isTauriRuntime()) {
      loading = false;
      return;
    }
    let cancelled = false;
    loading = true;
    void ipcInvoke<{
      browseId: string;
      title: string;
      artist: string;
      artworkUrl: string;
      year: string;
      tracks: Parameters<typeof mapYtTrack>[0][];
    } | null>('yt_browse_album', { browseId: id, limit: 100 })
      .then((res) => {
        if (cancelled || !res) return;
        const mapped = (res.tracks ?? []).map((song) => mapYtTrack({
          ...song,
          album: song.album || res.title,
          albumBrowseId: song.albumBrowseId || (!song.album || song.album === res.title ? res.browseId || id : undefined),
        }));
        libraryStore.upsertTracks(mapped);
        const alb: Album = {
          id: res.browseId || id,
          title: res.title || 'Album',
          artist: res.artist || '',
          year: Number(res.year) || 0,
          type: 'Album',
          artworkUrl: res.artworkUrl || mapped[0]?.artworkUrl || '',
          accentColor: '#7c9bff',
          trackIds: mapped.map((t) => t.id),
        };
        libraryStore.upsertAlbums([alb]);
        fetchedAlbum = alb;
        fetchedTracks = mapped;
      })
      .finally(() => {
        if (!cancelled) loading = false;
      });
    return () => {
      cancelled = true;
    };
  });

  let album = $derived(
    fetchedAlbum?.id === albumId
      ? fetchedAlbum
      : libraryStore.albums.find((a) => a.id === albumId)
  );
  let tracks = $derived(
    fetchedAlbum?.id === albumId && fetchedTracks.length > 0
      ? fetchedTracks
      : album
        ? libraryStore.tracksByIds(album.trackIds)
        : []
  );

  let albumYears = $state.raw<{ albumId: string; years: AlbumYear[] } | null>(null);
  let year = $derived(
    album ? originalAlbumYear(album.title, album.year, albumYears?.albumId === album.id ? albumYears.years : []) : 0
  );
  $effect(() => {
    if (!fetchedAlbum?.artist) return;
    const { id, artist } = fetchedAlbum;
    const titles = fetchedTracks.slice(0, 4).map((track) => track.title);
    void loadAlbumYears(artist, titles, ipcInvoke).then((years) => {
      albumYears = { albumId: id, years };
    });
  });

  function shuffleAlbum() {
    if (tracks.length === 0) return;
    const shuffled = [...tracks].sort(() => Math.random() - 0.5);
    playTrackNow(shuffled[0], shuffled);
  }

  function downloadAlbum() {
    if (tracks.length === 0) return;
    tracks.forEach((t) => libraryStore.enqueueDownload(t));
    featuresStore.showToast({
      title: `Queued ${tracks.length} tracks for offline playback`,
      subtitle: album?.title,
      severity: 'success',
    });
  }
</script>

<div class="px-8 py-8 pb-10">
  {#key albumId}
    {#if album}
      <HeroHeader
        overline={album.type}
        title={album.title}
        subtitle={album.artist}
        artists={splitArtistNames(album.artist)}
        meta="{year ? `${year} · ` : ''}{tracks.length} tracks"
        artworkUrl={album.artworkUrl}
      >
        {#snippet actions()}
          <Buttons variant="primary" disabled={tracks.length === 0} onclick={() => tracks[0] && playTrackNow(tracks[0], tracks)}>
            <WaveIcon name="play" size={15} filled /> Play Album
          </Buttons>
          <Buttons variant="secondary" disabled={tracks.length === 0} onclick={shuffleAlbum}>
            <WaveIcon name="shuffle" size={14} /> Shuffle
          </Buttons>
          <Buttons variant="ghost" disabled={tracks.length === 0} onclick={downloadAlbum}>
            <WaveIcon name="download" size={14} /> Save offline
          </Buttons>
          <Buttons variant="ghost" size="icon" tooltip="Album actions" onclick={(e) => album && contextMenu.showForAlbum(e, album)}>
            <WaveIcon name="more" size={18} />
            <span class="sr-only">Album actions</span>
          </Buttons>
        {/snippet}
      </HeroHeader>
      {#if loading && tracks.length === 0}
        <Skeletons variant="rows" rows={8} />
      {:else}
        <div class="lw-enter" style:--lw-rise="8px">
          <DesktopTable {tracks} showAlbum={false} />
        </div>
      {/if}
    {:else if loading}
      <Skeletons variant="feature" featureSize={168} />
      <div class="mt-5">
        <Skeletons variant="rows" rows={8} />
      </div>
    {:else}
      <States icon="album" title="Couldn't load this album" description="Check your connection and try again." />
    {/if}
  {/key}
</div>
