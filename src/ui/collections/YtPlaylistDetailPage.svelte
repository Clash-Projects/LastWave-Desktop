<script lang="ts">
  import { playTrackNow } from '$src/app/trackActions';
  import { ipcInvoke, isTauriRuntime } from '$src/lib/ipc';
  import { featuresStore } from '$src/state/features.svelte';
  import { libraryStore, mapYtTrack } from '$src/state/library.svelte';
  import { settingsStore } from '$src/state/settings.svelte';
  import { selectionScope } from '$src/state/trackClipboard.svelte';
  import type { Track } from '$src/state/types';
  import Buttons from '$src/ui/components/Buttons.svelte';
  import DesktopTable from '$src/ui/components/DesktopTable.svelte';
  import HeroHeader from '$src/ui/components/HeroHeader.svelte';
  import Skeletons from '$src/ui/components/Skeletons.svelte';
  import States from '$src/ui/components/States.svelte';
  import WaveIcon from '$src/ui/theme/WaveIcon.svelte';

  interface Props {
    playlistId: string;
  }

  let { playlistId }: Props = $props();
  let pageEl = $state<HTMLDivElement | null>(null);
  let loading = $state(isTauriRuntime());
  let title = $state('');
  let author = $state('');
  let artworkUrl = $state('');
  let tracks = $state<Track[]>([]);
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
  let canPaste = $derived(Boolean(settingsStore.ytConnected && playlistId && !/^(VL)?LM$/.test(playlistId)));

  async function pasteTracksIntoYtPlaylist(copied: Track[]) {
    if (!canPaste || copied.length === 0) return;
    const targetId = playlistId;
    const targetTitle = title || 'playlist';
    const videoIds = copied.map((t) => t.videoId).filter(Boolean);
    const skipped = copied.length - videoIds.length;
    if (videoIds.length === 0) {
      featuresStore.showToast({
        title: "Copied tracks aren't on YouTube Music",
        severity: 'warning',
      });
      return;
    }
    const ok = await ipcInvoke<boolean>('yt_add_videos_to_remote_playlist', {
      playlistId: targetId,
      videoIds,
    }).catch(() => false);
    if (!ok) {
      featuresStore.showToast({
        title: `Could not paste into ${targetTitle}`,
        subtitle: 'YouTube Music refused the change (is it your playlist?)',
        severity: 'warning',
      });
      return;
    }
    featuresStore.showToast({
      title: `Added ${videoIds.length} ${videoIds.length === 1 ? 'track' : 'tracks'} to ${targetTitle}`,
      subtitle: skipped > 0 ? `Skipped ${skipped} local-only ${skipped === 1 ? 'track' : 'tracks'}` : 'on YouTube Music',
      severity: 'success',
    });
    window.dispatchEvent(new CustomEvent('lw:yt-playlist-changed', { detail: targetId }));
  }

  $effect(() => {
    return selectionScope.register({
      id: `yt-playlist-page-${playlistId}`,
      element: () => pageEl,
      priority: 10,
      canPaste: () => canPaste,
      onPaste: pasteTracksIntoYtPlaylist,
    });
  });
</script>

<div bind:this={pageEl} class="px-8 py-8 pb-10">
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
        {/snippet}
      </HeroHeader>
      <div class="lw-enter" style:--lw-rise="8px">
        <DesktopTable {tracks} selectionLabel={title} onPaste={canPaste ? pasteTracksIntoYtPlaylist : undefined} />
      </div>
    {/if}
  {/key}
</div>
