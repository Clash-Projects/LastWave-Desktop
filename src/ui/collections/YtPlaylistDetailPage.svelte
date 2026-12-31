<script lang="ts">
  import { playTrackNow } from '$src/app/trackActions';
  import { ipcInvoke, isTauriRuntime } from '$src/lib/ipc';
  import { libraryStore, mapYtTrack } from '$src/state/library.svelte';
  import type { Track } from '$src/state/types';
  import Buttons from '$src/ui/components/Buttons.svelte';
  import DesktopTable from '$src/ui/components/DesktopTable.svelte';
  import HeroHeader from '$src/ui/components/HeroHeader.svelte';
  import Skeletons from '$src/ui/components/Skeletons.svelte';
  import States from '$src/ui/components/States.svelte';
  import WaveIcon from '$src/ui/theme/WaveIcon.svelte';
  import PlaylistDownloadDialog from './PlaylistDownloadDialog.svelte';
  import PlaylistExportButtons from './PlaylistExportButtons.svelte';

  interface Props {
    playlistId: string;
  }

  let { playlistId }: Props = $props();
  let loading = $state(isTauriRuntime());
  let title = $state('');
  let author = $state('');
  let artworkUrl = $state('');
  let tracks = $state<Track[]>([]);
  let downloadOpen = $state(false);
  // Bumped when a song is added to this playlist from anywhere in the app: reload it fresh.
  let revision = $state(0);

  $effect(() => {
    const onChanged = (e: Event) => {
      const changed = String((e as CustomEvent).detail ?? '').replace(/^VL/, '');
      if (changed && changed === playlistId.replace(/^VL/, '')) revision += 1;
    };
    window.addEventListener('lw:yt-playlist-changed', onChanged);
    return () => window.removeEventListener('lw:yt-playlist-changed', onChanged);
  });

  $effect(() => {
    const id = playlistId;
    const forceFresh = revision > 0;
    if (!id || !isTauriRuntime()) {
      loading = false;
      return;
    }
    let cancelled = false;
    loading = true;
    if (!forceFresh) {
      title = '';
      author = '';
      artworkUrl = '';
      tracks = [];
    }
    void ipcInvoke<{
      id: string;
      title: string;
      author: string;
      artworkUrl: string;
      tracks: any[];
      // Cached (stale-while-revalidate) and complete: every song, not the first 200.
    } | null>('yt_swr_playlist_detail', { id, forceFresh })
      .then((res) => {
        if (cancelled || !res) return;
        const mapped = (res.tracks ?? []).map(mapYtTrack);
        libraryStore.upsertTracks(mapped);
        title = res.title || 'Playlist';
        author = res.author || 'YouTube Music';
        artworkUrl = res.artworkUrl || mapped[0]?.artworkUrl || '';
        tracks = mapped;
      })
      .finally(() => {
        if (!cancelled) loading = false;
      });
    return () => {
      cancelled = true;
    };
  });
</script>

<div class="px-8 py-8 pb-10">
  {#key playlistId}
    {#if loading && tracks.length === 0}
      <Skeletons variant="feature" featureSize={168} />
      <div class="mt-5">
        <Skeletons variant="rows" rows={8} />
      </div>
    {:else if tracks.length === 0 && !title}
      <States icon="playlists" title="Couldn't load this playlist" description="Check your connection and try again." />
    {:else}
      <HeroHeader
        overline="YouTube Music Playlist"
        title={title || 'Playlist'}
        subtitle={author}
        meta="{tracks.length} tracks"
        {artworkUrl}
      >
        {#snippet actions()}
          <Buttons variant="primary" disabled={tracks.length === 0} onclick={() => tracks[0] && playTrackNow(tracks[0], tracks)}>
            <WaveIcon name="play" size={15} filled /> Play
          </Buttons>
          <Buttons
            variant="secondary"
            disabled={tracks.length === 0}
            onclick={() => {
              const shuffled = [...tracks].sort(() => Math.random() - 0.5);
              playTrackNow(shuffled[0], shuffled);
            }}
          >
            <WaveIcon name="shuffle" size={14} /> Shuffle
          </Buttons>
          <Buttons variant="secondary" disabled={tracks.length === 0} onclick={() => (downloadOpen = true)}>
            <WaveIcon name="download" size={14} /> Save offline
          </Buttons>
          <PlaylistExportButtons {title} {tracks} />
        {/snippet}
      </HeroHeader>
      <div class="lw-enter" style:--lw-rise="8px">
        <DesktopTable {tracks} />
      </div>
    {/if}
  {/key}
</div>

<PlaylistDownloadDialog
  open={downloadOpen}
  playlistName={title}
  tracks={tracks}
  onClose={() => (downloadOpen = false)}
/>
