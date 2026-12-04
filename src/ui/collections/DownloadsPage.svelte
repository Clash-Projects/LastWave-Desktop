<script lang="ts">
  import { playTrackNow } from '$src/app/trackActions';
  import { isTauriRuntime } from '$src/lib/ipc';
  import { libraryStore } from '$src/state/library.svelte';
  import Artwork from '$src/ui/components/Artwork.svelte';
  import Buttons from '$src/ui/components/Buttons.svelte';
  import CommandBar from '$src/ui/components/CommandBar.svelte';
  import States from '$src/ui/components/States.svelte';
  import { waveTooltip } from '$src/ui/components/tooltip';
  import WaveIcon from '$src/ui/theme/WaveIcon.svelte';
  import {
    downloadFallbackTrack,
    downloadStatusLabel,
    isActiveDownload,
  } from './downloadsHelper';

  let hasActive = $derived(libraryStore.downloads.some(isActiveDownload));

  $effect(() => {
    if (!hasActive || !isTauriRuntime()) return;
    const poll = () => {
      if (typeof document === 'undefined' || !document.hidden) {
        void libraryStore.refreshDownloads();
      }
    };
    const timer = setInterval(poll, 1000);
    const onVisibility = () => {
      if (!document.hidden) void libraryStore.refreshDownloads();
    };
    document.addEventListener('visibilitychange', onVisibility);
    return () => {
      clearInterval(timer);
      document.removeEventListener('visibilitychange', onVisibility);
    };
  });
</script>

<div class="w-full space-y-5 px-6 py-4 pb-10 md:px-8">
  <CommandBar title="Offline Downloads" subtitle="Lossless tracks with embedded cover art & .lrc lyrics">
    {#snippet actions()}
      {#if hasActive}
        <Buttons variant="secondary" size="sm" onclick={() => libraryStore.cancelAllDownloads()}>
          <WaveIcon name="close" size={12} /> Cancel all
        </Buttons>
      {/if}
    {/snippet}
  </CommandBar>

  {#if libraryStore.downloads.length === 0}
    <States icon="download" title="No downloads yet" description="Save any track offline from its context menu." />
  {:else}
    <div class="space-y-2">
      {#each libraryStore.downloads as dl (dl.key || dl.trackId)}
        {@const track = libraryStore.trackById(dl.trackId) ?? downloadFallbackTrack(dl)}
        {@const active = isActiveDownload(dl)}
        <div class="flex items-center gap-3.5 rounded-[12px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface)] p-3 transition-colors hover:bg-[var(--lw-wash-hover)]">
          <Artwork src={track.artworkUrl} label={track.title} artist={track.artist} kind="track" size={46} radius={10} />
          <div class="min-w-0 flex-1">
            <div class="truncate text-[13.5px] font-semibold">{track.title}</div>
            <div class="truncate text-[12px] text-[var(--lw-text-secondary)]">
              {track.artist}{dl.format ? ` · ${dl.format}` : ''}{dl.sizeMb > 0 ? ` · ${dl.sizeMb.toFixed(1)} MB` : ''}
            </div>
            {#if dl.status === 'downloading'}
              <div class="mt-1.5 flex items-center gap-2">
                <div class="h-1.5 w-48 overflow-hidden rounded-full bg-[var(--lw-surface-overlay)]">
                  <div class="h-full bg-[var(--lw-accent)] transition-all" style:width="{dl.progress * 100}%"></div>
                </div>
                <span class="text-[11px] text-[var(--lw-text-secondary)] tabular-nums">
                  {Math.round(dl.progress * 100)}%
                </span>
              </div>
            {:else if dl.status === 'queued'}
              <div class="mt-0.5 text-[11px] text-[var(--lw-text-secondary)]">{downloadStatusLabel(dl)}</div>
            {:else if dl.status === 'failed'}
              <div class="mt-0.5 truncate text-[11px] text-[var(--lw-danger)]">{downloadStatusLabel(dl)}</div>
            {:else if dl.localPath}
              <div class="mt-0.5 truncate text-[11px] text-[var(--lw-text-tertiary)]">{dl.localPath}</div>
            {/if}
          </div>

          {#if dl.status === 'completed'}
            <button
              type="button"
              onclick={() => playTrackNow(track)}
              class="flex h-8 w-8 cursor-pointer items-center justify-center rounded-[8px] hover:bg-[var(--lw-wash-hover)]"
              use:waveTooltip={'Play'}
              aria-label="Play"
            >
              <WaveIcon name="play" size={15} filled />
            </button>
          {/if}

          {#if dl.status === 'failed'}
            <button
              type="button"
              onclick={() => libraryStore.retryDownload(dl)}
              class="flex h-8 w-8 cursor-pointer items-center justify-center rounded-[8px] text-[var(--lw-text-secondary)] hover:bg-[var(--lw-wash-hover)] hover:text-[var(--lw-text-primary)]"
              use:waveTooltip={'Retry download'}
              aria-label="Retry download"
            >
              <WaveIcon name="refresh" size={14} />
            </button>
          {/if}

          {#if active}
            <button
              type="button"
              onclick={() => libraryStore.cancelDownload(dl)}
              class="flex h-8 w-8 cursor-pointer items-center justify-center rounded-[8px] text-[var(--lw-text-tertiary)] hover:bg-[var(--lw-wash-hover)] hover:text-[var(--lw-danger)]"
              use:waveTooltip={'Cancel download'}
              aria-label="Cancel download"
            >
              <WaveIcon name="close" size={13} />
            </button>
          {:else}
            <button
              type="button"
              onclick={() => libraryStore.removeDownload(dl.key || dl.trackId)}
              class="flex h-8 w-8 cursor-pointer items-center justify-center rounded-[8px] text-[var(--lw-text-tertiary)] hover:bg-[var(--lw-wash-hover)] hover:text-[var(--lw-danger)]"
              use:waveTooltip={'Delete offline copy'}
              aria-label="Delete offline copy"
            >
              <WaveIcon name="trash" size={15} />
            </button>
          {/if}
        </div>
      {/each}
    </div>
  {/if}
</div>
