<script lang="ts">
  import { onDestroy } from 'svelte';
  import { dismissDialogOnBackdrop } from '$src/app/accessibility';
  import { ipcInvoke, isTauriRuntime } from '$src/lib/ipc';
  import { featuresStore } from '$src/state/features.svelte';
  import { libraryStore } from '$src/state/library.svelte';
  import Buttons from '$src/ui/components/Buttons.svelte';
  import WaveIcon from '$src/ui/theme/WaveIcon.svelte';

  interface Props {
    refreshKey?: number;
  }

  let { refreshKey = 0 }: Props = $props();

  const WAIT_SECONDS = 10;
  const nf = new Intl.NumberFormat();

  let playCount = $state<number | null>(null);
  let busy = $state(false);
  let status = $state('');
  let confirmDialog = $state<HTMLDialogElement | null>(null);
  let countdown = $state(WAIT_SECONDS);
  let timerId: ReturnType<typeof setInterval> | null = null;

  function stopTimer() {
    if (timerId !== null) {
      clearInterval(timerId);
      timerId = null;
    }
  }

  async function refreshCount() {
    if (!isTauriRuntime()) {
      playCount = libraryStore.historyIds.length;
      return;
    }
    const count = await ipcInvoke<number>('library_stats_count').catch(() => null);
    if (typeof count === 'number') {
      playCount = count;
    }
  }

  onDestroy(() => {
    stopTimer();
  });

  $effect(() => {
    void refreshKey;
    void refreshCount();
  });

  function openConfirmDialog() {
    if (busy || (playCount ?? 0) <= 0) return;
    status = '';
    stopTimer();
    countdown = WAIT_SECONDS;
    confirmDialog?.showModal();
    timerId = setInterval(() => {
      if (countdown <= 1) {
        countdown = 0;
        stopTimer();
      } else {
        countdown -= 1;
      }
    }, 1000);
  }

  function closeConfirmDialog() {
    stopTimer();
    countdown = WAIT_SECONDS;
    confirmDialog?.close();
  }

  async function confirmDeleteStats() {
    if (busy || countdown > 0) return;
    busy = true;
    stopTimer();
    try {
      const deleted = isTauriRuntime()
        ? (await ipcInvoke<number>('library_stats_clear')) ?? 0
        : libraryStore.historyIds.length;
      libraryStore.historyIds = [];
      playCount = 0;
      confirmDialog?.close();
      status =
        deleted > 0
          ? `Deleted ${nf.format(deleted)} recorded plays and local listening stats.`
          : 'Listening stats cleared.';
      featuresStore.showToast({ title: 'Deleted local listening stats.', severity: 'info' });
    } catch (err) {
      status = err instanceof Error ? err.message : 'Could not delete listening stats.';
    } finally {
      busy = false;
      countdown = WAIT_SECONDS;
    }
  }
</script>

<div>
  <div class="text-[13px] text-[var(--lw-text-primary)] tabular-nums">
    {#if playCount === null}
      Checking local listening stats…
    {:else if playCount === 0}
      No local listening stats recorded yet.
    {:else}
      {nf.format(playCount)} {playCount === 1 ? 'play' : 'plays'} recorded on this device.
    {/if}
  </div>

  <p class="mt-1 text-[12px] leading-relaxed text-[var(--lw-text-secondary)]">
    Includes your local play log, listening time, streaks, charts, and cached stats genres. Export a backup above first if you might want them later.
  </p>

  <div class="mt-2.5 flex items-center">
    <Buttons
      variant="danger"
      size="sm"
      disabled={busy || playCount === null || playCount === 0}
      onclick={openConfirmDialog}
    >
      Delete stats
    </Buttons>
  </div>

  {#if status}
    <p class="mt-2 text-[12px] text-[var(--lw-text-secondary)]">{status}</p>
  {/if}
</div>

<dialog
  bind:this={confirmDialog}
  closedby="any"
  use:dismissDialogOnBackdrop={closeConfirmDialog}
  onclose={stopTimer}
  aria-label="Delete listening stats"
  class="w-[min(460px,calc(100vw-32px))] p-6 text-[var(--lw-text-primary)]"
>
  <div class="flex items-start gap-3">
    <span class="mt-0.5 flex h-9 w-9 shrink-0 items-center justify-center rounded-full bg-[var(--lw-danger)]/16 text-[var(--lw-danger)]">
      <WaveIcon name="error" size={18} />
    </span>
    <div class="min-w-0 flex-1">
      <h2 class="text-[18px] font-semibold leading-snug">Delete all listening stats?</h2>
      <p class="mt-2 text-[13px] leading-relaxed text-[var(--lw-text-secondary)]">
        This permanently erases all {nf.format(playCount ?? 0)} locally recorded plays, listening minutes, streaks, top charts, stats genres, and local listening history from this device.
      </p>
      <div class="mt-3 rounded-[10px] border border-[var(--lw-danger)]/28 bg-[var(--lw-danger)]/10 px-3 py-2 text-[12px] leading-relaxed text-[var(--lw-danger)]">
        Warning: This cannot be undone unless you have a backup. Your playlists, downloads, and connected Last.fm, ListenBrainz, or YouTube Music accounts will not be deleted.
      </div>
    </div>
  </div>

  <div class="mt-5 flex justify-end gap-2">
    <Buttons variant="secondary" size="sm" disabled={busy} onclick={closeConfirmDialog}>
      Cancel
    </Buttons>
    <Buttons
      variant="danger"
      size="sm"
      disabled={busy || countdown > 0}
      class="tabular-nums"
      onclick={() => void confirmDeleteStats()}
    >
      {#if countdown > 0}
        Wait {countdown}s to delete
      {:else if busy}
        Deleting…
      {:else}
        Delete stats permanently
      {/if}
    </Buttons>
  </div>
</dialog>
