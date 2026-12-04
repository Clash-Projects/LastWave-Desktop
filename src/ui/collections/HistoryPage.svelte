<script module lang="ts">
  import type { Track as HistoryTrack } from '$src/state/types';
  let historyCache: { tracks: HistoryTrack[]; at: number } | null = null;
  const HISTORY_CACHE_TTL_MS = 45_000;
</script>

<script lang="ts">
  import { onMount } from 'svelte';
  import type { PlayLog } from '$src/features/stats/statsEngine';
  import { ipcInvoke, isTauriRuntime } from '$src/lib/ipc';
  import { libraryStore, mapYtTrack } from '$src/state/library.svelte';
  import { settingsStore } from '$src/state/settings.svelte';
  import type { Track } from '$src/state/types';
  import Buttons from '$src/ui/components/Buttons.svelte';
  import CommandBar from '$src/ui/components/CommandBar.svelte';
  import DesktopTable from '$src/ui/components/DesktopTable.svelte';
  import States from '$src/ui/components/States.svelte';
  import WaveIcon from '$src/ui/theme/WaveIcon.svelte';
  import {
    mergeUnifiedHistory,
    type LocalRecentArtwork,
    type ScrobblerRecentTrack,
  } from './historyMerger';

  let mergedTracks = $state<Track[]>(historyCache?.tracks ?? []);
  let loading = $state(false);

  let hasScrobbler = $derived(
    settingsStore.lastfmConnected ||
      settingsStore.listenBrainzConnected ||
      settingsStore.libreFmConnected
  );

  let sourceLabel = $derived.by(() => {
    const sources = ['Local'];
    if (settingsStore.ytConnected) sources.push('YouTube Music');
    if (settingsStore.lastfmConnected) sources.push('Last.fm');
    else if (settingsStore.listenBrainzConnected) sources.push('ListenBrainz');
    else if (settingsStore.libreFmConnected) sources.push('Libre.fm');
    return `Recently played across ${sources.join(' · ')}`;
  });

  async function loadHistory(forceFresh = false) {
    if (!isTauriRuntime() || loading) return;
    loading = true;
    try {
      const [logRes, artRes, ytRes, scrobblerRes] = await Promise.allSettled([
        ipcInvoke<PlayLog>('stats_play_log'),
        ipcInvoke<{ recentPlays?: LocalRecentArtwork[] }>('stats_compute_listening', {
          period: 'allTime',
        }),
        settingsStore.ytConnected
          ? ipcInvoke<Parameters<typeof mapYtTrack>[0][]>('yt_swr_history', { forceFresh })
          : Promise.resolve(null),
        hasScrobbler
          ? ipcInvoke<ScrobblerRecentTrack[]>('scrobbler_swr_recent_tracks', {
              limit: 100,
              forceFresh,
            })
          : Promise.resolve(null),
      ]);

      const playLog = logRes.status === 'fulfilled' ? logRes.value : null;
      const cachedArtworks =
        artRes.status === 'fulfilled' ? (artRes.value?.recentPlays ?? []) : [];
      const ytTracks =
        ytRes.status === 'fulfilled' && Array.isArray(ytRes.value)
          ? ytRes.value.map(mapYtTrack)
          : [];
      const scrobblerTracks =
        scrobblerRes.status === 'fulfilled' && Array.isArray(scrobblerRes.value)
          ? scrobblerRes.value
          : [];

      const merged = mergeUnifiedHistory({
        ytTracks,
        scrobblerTracks,
        playLog,
        knownTracks: libraryStore.tracks,
        cachedArtworks,
      });

      const playable = merged.filter((t) => Boolean(t.videoId || t.localPath));
      if (playable.length > 0) {
        libraryStore.upsertTracks(playable);
      }
      libraryStore.historyIds = merged.map((t) => t.id);
      mergedTracks = merged;
      historyCache = { tracks: merged, at: Date.now() };
    } finally {
      loading = false;
    }
  }

  onMount(() => {
    if (!historyCache || Date.now() - historyCache.at > HISTORY_CACHE_TTL_MS) {
      void loadHistory(false);
    }
  });

  let tracks = $derived(
    mergedTracks.length > 0 ? mergedTracks : libraryStore.tracksByIds(libraryStore.historyIds)
  );
</script>

<div class="w-full space-y-5 px-6 py-4 pb-10 md:px-8">
  <CommandBar title="Listening History" subtitle={sourceLabel}>
    {#snippet actions()}
      {#if settingsStore.ytConnected || hasScrobbler}
        <Buttons
          variant="secondary"
          size="sm"
          disabled={loading}
          onclick={() => void loadHistory(true)}
        >
          <WaveIcon name="refresh" size={14} class={loading ? 'animate-spin' : ''} />
          <span>{loading ? 'Refreshing...' : 'Refresh'}</span>
        </Buttons>
      {/if}
    {/snippet}
  </CommandBar>
  {#if tracks.length === 0 && !loading}
    <States
      icon="history"
      title="No listening history yet"
      description="Tracks you play locally or sync from YouTube Music and connected scrobblers will appear here."
    />
  {:else}
    <DesktopTable {tracks} />
  {/if}
</div>
