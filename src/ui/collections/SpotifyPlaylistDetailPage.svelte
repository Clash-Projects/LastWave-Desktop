<script lang="ts">
  import { splitArtistNames } from '$src/lib/artistNames';
  import { playTrackNow } from '$src/app/trackActions';
  import { ipcInvoke, isTauriRuntime } from '$src/lib/ipc';
  import { libraryStore } from '$src/state/library.svelte';
  import { playerStore } from '$src/state/player.svelte';
  import type { Track } from '$src/state/types';
  import Buttons from '$src/ui/components/Buttons.svelte';
  import DesktopTable from '$src/ui/components/DesktopTable.svelte';
  import HeroHeader from '$src/ui/components/HeroHeader.svelte';
  import Skeletons from '$src/ui/components/Skeletons.svelte';
  import States from '$src/ui/components/States.svelte';
  import WaveIcon from '$src/ui/theme/WaveIcon.svelte';
  import PlaylistDetailPage from './PlaylistDetailPage.svelte';
  import PlaylistDownloadDialog from './PlaylistDownloadDialog.svelte';
  import { resolveSpotifyTrack } from './spotifyPlayback';

  interface Props {
    playlistId: string;
  }

  interface SpotifyTrackRow {
    name: string;
    artist: string;
    album: string;
    artworkUrl: string;
    durationSeconds: number;
  }

  let { playlistId }: Props = $props();

  // Spotify playlists already synced into the library keep their library page.
  let synced = $derived(libraryStore.playlists.some((p) => p.id === playlistId));

  let loading = $state(false);
  let failed = $state(false);
  let title = $state('');
  let owner = $state('');
  let artworkUrl = $state('');
  let tracks = $state<Track[]>([]);
  let downloadOpen = $state(false);
  let pendingPlay = $state.raw<Promise<Track> | null>(null);

  function cancelPendingPlay() {
    pendingPlay = null;
  }

  async function play(track: Track, list: Track[]) {
    cancelPendingPlay();
    let selected = resolveSpotifyTrack(
      track,
      libraryStore.tracks,
      (query) => ipcInvoke('yt_search_songs', { query, limit: 10 }),
      list,
    );
    if (selected instanceof Promise) {
      pendingPlay = selected;
      const resolved = await selected;
      if (pendingPlay !== selected) return;
      pendingPlay = null;
      selected = resolved;
    }
    if (selected !== track) {
      // The table can pass a sorted queue. Keep both orders and the active row in sync.
      const replace = (item: Track) => item.id === track.id && item.durationSec === track.durationSec
        && item.album === track.album ? selected : item;
      tracks = tracks.map(replace);
      list = list.map(replace);
    }
    playTrackNow(selected, list);
  }

  /** Spotify rows carry no YouTube id: the player finds each song by title and artist, as Flutter did. */
  function toTrack(row: SpotifyTrackRow): Track {
    const existing = libraryStore.tracks.find(
      (t) => t.title.toLowerCase() === row.name.toLowerCase() && t.artist.toLowerCase() === row.artist.toLowerCase()
    );
    if (existing) return existing;
    return {
      id: `sp:${row.name}|${row.artist}`,
      videoId: '',
      title: row.name,
      artist: row.artist,
      artists: splitArtistNames(row.artist),
      album: row.album,
      durationSec: row.durationSeconds,
      artworkUrl: row.artworkUrl,
      accentColor: '#1db954',
      qualityTier: 'high',
      sampleRateHz: 48000,
      bitDepth: 16,
      codec: 'OPUS',
      bitrateKbps: 256,
    };
  }

  $effect(() => {
    const id = playlistId;
    if (!id || synced || !isTauriRuntime()) return;
    let cancelled = false;
    const offTrack = playerStore.on('trackChange', cancelPendingPlay);
    const offState = playerStore.on('playState', cancelPendingPlay);
    const offQueue = playerStore.on('queueUpdate', cancelPendingPlay);
    loading = true;
    failed = false;
    tracks = [];
    void ipcInvoke<{ title: string; owner: string; artworkUrl: string; tracks: SpotifyTrackRow[] } | null>('spotify_playlist', { id })
      .then((res) => {
        if (cancelled) return;
        if (!res) {
          failed = true;
          return;
        }
        title = res.title || (id === 'liked' ? 'Liked Songs' : 'Playlist');
        owner = res.owner || 'Spotify';
        artworkUrl = res.artworkUrl || res.tracks[0]?.artworkUrl || '';
        tracks = res.tracks.map(toTrack);
      })
      .catch(() => {
        if (!cancelled) failed = true;
      })
      .finally(() => {
        if (!cancelled) loading = false;
      });
    return () => {
      cancelled = true;
      cancelPendingPlay();
      offTrack();
      offState();
      offQueue();
    };
  });
</script>

{#if synced}
  <PlaylistDetailPage {playlistId} />
{:else}
  <div class="space-y-5 px-8 py-8 pb-10">
    {#if loading && tracks.length === 0}
      <Skeletons variant="feature" featureSize={168} />
      <div class="mt-5">
        <Skeletons variant="rows" rows={8} />
      </div>
    {:else if failed}
      <States icon="playlists" title="Couldn't load this Spotify playlist" description="Check your connection, or sign in to Spotify again in Settings." />
    {:else}
      <HeroHeader overline="Spotify Playlist" {title} subtitle={owner} meta="{tracks.length} {tracks.length === 1 ? 'track' : 'tracks'}" {artworkUrl}>
        {#snippet actions()}
          <Buttons variant="primary" disabled={tracks.length === 0} onclick={() => tracks[0] && play(tracks[0], tracks)}>
            <WaveIcon name="play" size={15} filled /> Play
          </Buttons>
          <Buttons
            variant="secondary"
            disabled={tracks.length === 0}
            onclick={() => {
              const shuffled = [...tracks].sort(() => Math.random() - 0.5);
              void play(shuffled[0], shuffled);
            }}
          >
            <WaveIcon name="shuffle" size={14} /> Shuffle
          </Buttons>
          <Buttons variant="secondary" disabled={tracks.length === 0} onclick={() => (downloadOpen = true)}>
            <WaveIcon name="download" size={14} /> Save offline
          </Buttons>
          {#if pendingPlay}
            <span role="status" class="text-[13px] text-[var(--lw-text-secondary)]">Looking for a YouTube Music match...</span>
          {/if}
        {/snippet}
      </HeroHeader>
      {#if tracks.length}
        <DesktopTable {tracks} onPlay={play} />
      {:else}
        <States icon="playlists" title="This playlist is empty" />
      {/if}
      <PlaylistDownloadDialog
        open={downloadOpen}
        playlistName={title}
        tracks={tracks}
        onClose={() => (downloadOpen = false)}
      />
    {/if}
  </div>
{/if}
