<script lang="ts">
  import { onMount } from 'svelte';
  import { ipcInvoke, isTauriRuntime } from '$src/lib/ipc';
  import { settingsStore } from '$src/state/settings.svelte';
  import Buttons from '$src/ui/components/Buttons.svelte';
  import Select from '$src/ui/components/Select.svelte';
  import { formatArtworkCacheSummary, formatStorageSize, type ArtworkCacheStats } from './cacheStats';

  interface GroupStat {
    entries: number;
    chars: number;
  }

  interface AudioCacheStats {
    usedBytes: number;
    limitBytes: number;
  }

  const GROUP_LABELS: Record<string, string> = {
    home: 'Home',
    artist: 'Artist pages',
    album: 'Albums',
    playlist: 'Playlists',
    library: 'Library',
    lyrics: 'Lyrics',
    lastfm: 'Scrobbler',
    genre: 'Genres',
  };

  const CACHE_LIMIT_OPTIONS = [
    { value: 512, label: '512 MB' },
    { value: 1024, label: '1 GB (Default)' },
    { value: 2048, label: '2 GB' },
    { value: 4096, label: '4 GB' },
    { value: 8192, label: '8 GB' },
    { value: 16384, label: '16 GB' },
  ];

  let stats = $state<Record<string, GroupStat>>({});
  let audioStats = $state<AudioCacheStats>({ usedBytes: 0, limitBytes: 1024 * 1024 * 1024 });
  let artworkStats = $state<ArtworkCacheStats>({ objectCount: 0, totalBytes: 0 });

  const formatSize = formatStorageSize;

  function formatLimit(mb: number): string {
    return mb >= 1024 ? `${mb / 1024} GB` : `${mb} MB`;
  }

  async function refresh() {
    if (!isTauriRuntime()) return;
    const [raw, rawAudio, rawArtwork] = await Promise.all([
      ipcInvoke<Record<string, GroupStat>>('library_snapshot_cache_stats').catch(() => null),
      ipcInvoke<AudioCacheStats>('audio_cache_stats').catch(() => null),
      ipcInvoke<ArtworkCacheStats>('library_artwork_cache_stats').catch(() => null),
    ]);
    stats = raw && typeof raw === 'object' ? raw : {};
    if (rawAudio && typeof rawAudio.usedBytes === 'number') {
      audioStats = rawAudio;
    }
    if (rawArtwork && typeof rawArtwork.objectCount === 'number') {
      artworkStats = rawArtwork;
    }
  }

  onMount(() => {
    void refresh();
  });

  async function clearCache() {
    if (!isTauriRuntime()) return;
    await ipcInvoke('library_snapshot_cache_clear', { group: null }).catch(() => null);
    await refresh();
  }

  async function clearAudioCache() {
    if (!isTauriRuntime()) return;
    await ipcInvoke('audio_cache_clear').catch(() => null);
    await refresh();
  }

  async function clearArtworkCache() {
    if (!isTauriRuntime()) return;
    await ipcInvoke('library_artwork_cache_clear').catch(() => null);
    await refresh();
  }

  async function updateAudioCacheLimit(mb: number) {
    settingsStore.audioCacheLimitMb = mb;
    settingsStore.saveIntPref('lw_audio_cache_limit_mb', mb);
    // Give the backend prune task a moment if the limit was lowered.
    setTimeout(() => void refresh(), 250);
  }

  let groupKeys = $derived(Object.keys(stats).sort());
  let totalEntries = $derived(groupKeys.reduce((acc, k) => acc + (stats[k]?.entries ?? 0), 0));
  let totalChars = $derived(groupKeys.reduce((acc, k) => acc + (stats[k]?.chars ?? 0), 0));
</script>

<div>
  <div class="text-[13px] text-[var(--lw-text-primary)] tabular-nums">
    {totalEntries === 0 ? 'Nothing cached yet.' : `${totalEntries} saved items · ${formatSize(totalChars)}`}
  </div>

  {#if groupKeys.length > 0}
    <div class="mt-1.5 space-y-0.5">
      {#each groupKeys as g (g)}
        <div class="text-[12px] text-[var(--lw-text-secondary)] tabular-nums">
          {GROUP_LABELS[g] ?? g}: {stats[g].entries} ({formatSize(stats[g].chars)})
        </div>
      {/each}
    </div>
  {/if}

  <div class="mt-2.5 flex items-center">
    <Buttons variant="secondary" size="sm" disabled={totalEntries === 0} onclick={() => void clearCache()}>
      Clear cached data
    </Buttons>
  </div>

  <p class="mt-2 text-[12px] leading-relaxed text-[var(--lw-text-secondary)]">
    Saved copies of pages so they open instantly and refresh in the background. Clearing them only makes the next open slower once. Downloads, artwork and your library are not affected.
  </p>

  <div class="mt-4 border-t border-[var(--lw-border-subtle)] pt-3.5">
    <div class="flex items-center justify-between gap-3">
      <div class="min-w-0 flex-1">
        <div class="text-[13.5px] font-semibold">Lossless audio cache</div>
        <div class="text-[12px] text-[var(--lw-text-secondary)] tabular-nums">
          {audioStats.usedBytes === 0
            ? `No audio cached yet · ${formatLimit(settingsStore.audioCacheLimitMb)} limit`
            : `${formatSize(audioStats.usedBytes)} used · ${formatLimit(settingsStore.audioCacheLimitMb)} limit`}
        </div>
      </div>
      <div class="w-[170px] shrink-0">
        <Select
          expanded
          label="Audio cache limit"
          value={CACHE_LIMIT_OPTIONS.some((o) => o.value === settingsStore.audioCacheLimitMb)
            ? settingsStore.audioCacheLimitMb
            : 1024}
          options={CACHE_LIMIT_OPTIONS}
          onchange={(v) => void updateAudioCacheLimit(Number(v))}
        />
      </div>
    </div>

    <div class="mt-2.5 flex items-center">
      <Buttons
        variant="secondary"
        size="sm"
        disabled={audioStats.usedBytes === 0}
        onclick={() => void clearAudioCache()}
      >
        Clear audio cache
      </Buttons>
    </div>

    <p class="mt-2 text-[12px] leading-relaxed text-[var(--lw-text-secondary)]">
      Temporarily stores streamed lossless tracks on disk for instant replays and faster Automix analysis. Oldest tracks are removed automatically when the limit is reached.
    </p>
  </div>

  <div class="mt-4 border-t border-[var(--lw-border-subtle)] pt-3.5">
    <div class="text-[13.5px] font-semibold">Artwork cache</div>
    <div class="text-[12px] text-[var(--lw-text-secondary)] tabular-nums">
      {formatArtworkCacheSummary(artworkStats)}
    </div>

    <div class="mt-2.5 flex items-center">
      <Buttons
        variant="secondary"
        size="sm"
        disabled={artworkStats.objectCount === 0 && artworkStats.totalBytes === 0}
        onclick={() => void clearArtworkCache()}
      >
        Clear artwork cache
      </Buttons>
    </div>

    <p class="mt-2 text-[12px] leading-relaxed text-[var(--lw-text-secondary)]">
      Cached album, artist, and playlist artwork on disk for faster browsing. Clearing forces covers to be fetched again next time they appear.
    </p>
  </div>
</div>
