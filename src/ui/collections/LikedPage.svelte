<script lang="ts">
  import { playTrackNow } from '$src/app/trackActions';
  import { featuresStore } from '$src/state/features.svelte';
  import { libraryStore } from '$src/state/library.svelte';
  import { settingsStore } from '$src/state/settings.svelte';
  import { selectionScope } from '$src/state/trackClipboard.svelte';
  import type { Track } from '$src/state/types';
  import Buttons from '$src/ui/components/Buttons.svelte';
  import DesktopTable from '$src/ui/components/DesktopTable.svelte';
  import HeroHeader from '$src/ui/components/HeroHeader.svelte';
  import Input from '$src/ui/components/Input.svelte';
  import States from '$src/ui/components/States.svelte';
  import { matchesTrackFilter } from '$src/ui/search/searchResults';
  import WaveIcon from '$src/ui/theme/WaveIcon.svelte';

  interface Props {
    source?: 'local' | 'youtube';
  }

  let { source = 'local' }: Props = $props();
  let pageEl = $state<HTMLDivElement | null>(null);
  let filter = $state('');
  let isYoutube = $derived(source === 'youtube');
  let targetIds = $derived(isYoutube ? libraryStore.ytLikedIds : libraryStore.likedIds);
  let allTracks = $derived(libraryStore.tracksByIds(targetIds));
  let tracks = $derived.by(() => {
    const q = filter.trim().toLowerCase();
    if (!q) return allTracks;
    return allTracks.filter((t) => matchesTrackFilter(t, q));
  });
  let localLikedPlaylist = $derived(libraryStore.playlists.find((p) => p.id === 'pl-liked'));
  let fallbackTrack = $derived(
    allTracks.find((t) => Boolean(t.artworkUrl)) ?? allTracks[0] ?? null,
  );
  let likedArt = $derived.by(() => {
    if (!isYoutube && localLikedPlaylist) {
      const url = libraryStore.playlistCoverUrl(localLikedPlaylist);
      if (url) return url;
    }
    return fallbackTrack ? libraryStore.trackWithMetadata(fallbackTrack).artworkUrl : '';
  });

  function shuffleLiked() {
    if (tracks.length === 0) return;
    const shuffled = [...tracks].sort(() => Math.random() - 0.5);
    playTrackNow(shuffled[0], shuffled);
  }

  function pasteTracksIntoLiked(copied: Track[]) {
    if (copied.length === 0) return;
    if (!isYoutube) {
      const added = libraryStore.likeTracksLocalOnly(copied);
      featuresStore.showToast({
        title:
          added > 0
            ? `Added ${added} ${added === 1 ? 'track' : 'tracks'} to Liked Songs`
            : 'All copied tracks are already liked',
        severity: added > 0 ? 'success' : 'info',
      });
      return;
    }
    if (!settingsStore.ytConnected) {
      featuresStore.showToast({ title: 'Connect YouTube Music to paste here', severity: 'info' });
      return;
    }
    let added = 0;
    let skipped = 0;
    for (const t of copied) {
      if (!t.videoId) {
        skipped += 1;
        continue;
      }
      if (!libraryStore.isLiked(t.id, t)) {
        libraryStore.toggleLike(t.id, t);
        added += 1;
      }
    }
    featuresStore.showToast({
      title: added > 0 ? `Liked ${added} ${added === 1 ? 'track' : 'tracks'}` : 'No new YouTube tracks to like',
      subtitle: skipped > 0 ? `Skipped ${skipped} local-only ${skipped === 1 ? 'track' : 'tracks'}` : undefined,
      severity: added > 0 ? 'success' : 'info',
    });
  }

  $effect(() => {
    return selectionScope.register({
      id: `liked-page-${source}`,
      element: () => pageEl,
      priority: 10,
      canPaste: () => !isYoutube || settingsStore.ytConnected,
      onPaste: pasteTracksIntoLiked,
    });
  });
</script>

<div bind:this={pageEl} class="space-y-5 px-8 py-8 pb-10">
  <HeroHeader
    overline={isYoutube ? 'YouTube Music' : 'Local Collection'}
    title="Liked Songs"
    subtitle={isYoutube
      ? (settingsStore.ytConnected
          ? 'Synced with your YouTube Music account'
          : 'Connect YouTube Music in Settings to sync')
      : 'Saved locally on this device'}
    meta="{allTracks.length} {allTracks.length === 1 ? 'track' : 'tracks'}"
    artworkUrl={likedArt}
    fallbackKind={likedArt ? 'album' : 'track'}
    fallbackLabel={likedArt ? 'Liked Songs' : fallbackTrack?.title}
    fallbackArtist={likedArt ? '' : fallbackTrack?.artist}
    fallbackAlbum={likedArt ? '' : fallbackTrack?.album}
  >
    {#snippet actions()}
      <Buttons variant="primary" disabled={tracks.length === 0} onclick={() => tracks[0] && playTrackNow(tracks[0], tracks)}>
        <WaveIcon name="play" size={15} filled /> Play Liked
      </Buttons>
      <Buttons variant="secondary" disabled={tracks.length === 0} onclick={shuffleLiked}>
        <WaveIcon name="shuffle" size={14} /> Shuffle
      </Buttons>
      {#if isYoutube && settingsStore.ytConnected}
        <Buttons
          variant="secondary"
          disabled={libraryStore.ytLikedLoading}
          onclick={() => void libraryStore.loadYtLikedSongs(true)}
        >
          <WaveIcon name="refresh" size={14} class={libraryStore.ytLikedLoading ? 'animate-spin' : ''} />
          {libraryStore.ytLikedLoading ? 'Syncing…' : 'Sync'}
        </Buttons>
      {/if}
    {/snippet}
  </HeroHeader>

  {#if isYoutube && libraryStore.ytLikedError}
    <div role="alert" class="text-[13px] text-[var(--lw-warn)]">{libraryStore.ytLikedError}</div>
  {/if}
  {#if allTracks.length > 0}
    <div class="max-w-[340px]">
      <Input type="search" bind:value={filter} placeholder="Filter liked songs…" />
    </div>
    <DesktopTable
      {tracks}
      selectionLabel="Liked Songs"
      onPaste={!isYoutube || settingsStore.ytConnected ? pasteTracksIntoLiked : undefined}
      removeLabel={isYoutube ? 'Unlike on YouTube Music' : 'Remove from local Liked Songs'}
      onRemove={(track) =>
        isYoutube
          ? libraryStore.unlikeYtOnly(track.id, track)
          : libraryStore.unlikeLocalOnly(track.id, track)}
      onRemoveMany={(entries) => {
        for (const entry of entries) {
          if (isYoutube) libraryStore.unlikeYtOnly(entry.track.id, entry.track);
          else libraryStore.unlikeLocalOnly(entry.track.id, entry.track);
        }
      }}
    />
  {:else if isYoutube && libraryStore.ytLikedError}
    <States icon="heart" title="Could not load YouTube Music likes" description="Retry using Sync, or reconnect in Settings if your session expired." />
  {:else if isYoutube && libraryStore.ytLikedLoading}
    <States icon="heart" title="Syncing YouTube Music likes…" description="Fetching your liked songs from YouTube Music." />
  {:else}
    <States
      icon="heart"
      title={isYoutube ? 'No YouTube Music liked songs' : 'No local liked songs yet'}
      description={isYoutube
        ? (settingsStore.ytConnected
            ? 'Songs you like on YouTube Music or in LastWave while connected will appear here.'
            : 'Connect your YouTube Music account in Settings to view and sync YT liked songs.')
        : 'Tap the heart icon on any track to save it here.'}
    />
  {/if}
</div>
