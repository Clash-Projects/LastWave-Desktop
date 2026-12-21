<script lang="ts">
  import { dismissDialogOnBackdrop } from '$src/app/accessibility';
  import Buttons from '$src/ui/components/Buttons.svelte';
  import WaveIcon from '$src/ui/theme/WaveIcon.svelte';
  import { localDeleteDialog } from './localDeleteState.svelte';

  const id = $props.id();
  let dialogEl = $state<HTMLDialogElement | null>(null);
  let count = $derived(localDeleteDialog.targets.length);

  $effect(() => {
    if (!dialogEl) return;
    if (localDeleteDialog.open && !dialogEl.open) {
      dialogEl.showModal();
    } else if (!localDeleteDialog.open && dialogEl.open) {
      dialogEl.close();
    }
  });
</script>

<dialog
  bind:this={dialogEl}
  closedby={localDeleteDialog.deleting ? 'none' : 'any'}
  use:dismissDialogOnBackdrop={() => localDeleteDialog.close()}
  oncancel={(e) => {
    if (localDeleteDialog.deleting) e.preventDefault();
  }}
  onclose={() => {
    if (localDeleteDialog.open && !dialogEl?.open) localDeleteDialog.close();
  }}
  aria-labelledby="{id}-title"
  class="w-[min(500px,calc(100vw-32px))] p-6 text-[var(--lw-text-primary)]"
>
  <div class="space-y-4">
    <div class="flex items-start gap-3">
      <span class="mt-0.5 flex h-9 w-9 shrink-0 items-center justify-center rounded-[10px] bg-[var(--lw-danger)]/14 text-[var(--lw-danger)]">
        <WaveIcon name="trash" size={18} />
      </span>
      <div class="min-w-0 flex-1">
        <h2 id="{id}-title" class="text-[19px] font-bold tracking-tight">
          {count === 1 ? 'Permanently delete local file?' : `Permanently delete ${count} local files?`}
        </h2>
        <p class="mt-1 text-[13px] leading-relaxed text-[var(--lw-text-secondary)]">
          This permanently removes {count === 1 ? 'this file' : 'these files'} from your computer and cannot be undone.
          {count === 1 ? 'It' : 'They'} will also be removed from your library, playlists, and queue.
        </p>
      </div>
    </div>

    {#if localDeleteDialog.skippedCount > 0}
      <div class="rounded-[8px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface-overlay)] px-3 py-2 text-[12px] text-[var(--lw-text-secondary)]">
        {localDeleteDialog.skippedCount} streaming {localDeleteDialog.skippedCount === 1 ? 'track' : 'tracks'} in your selection will be skipped.
      </div>
    {/if}

    <div class="max-h-[220px] space-y-1.5 overflow-y-auto rounded-[10px] border border-[var(--lw-divider)] bg-[var(--lw-surface)] p-2.5">
      {#each localDeleteDialog.targets as target (target.path)}
        <div class="rounded-[6px] px-2 py-1.5">
          <div class="truncate text-[13px] font-semibold text-[var(--lw-text-primary)]">
            {target.track.title}
            {#if target.track.artist}
              <span class="font-normal text-[var(--lw-text-secondary)]"> · {target.track.artist}</span>
            {/if}
          </div>
          <div class="break-all text-[11px] text-[var(--lw-text-tertiary)] select-text">{target.path}</div>
        </div>
      {/each}
    </div>

    <div class="flex justify-end gap-2 pt-1">
      <!-- svelte-ignore a11y_autofocus -->
      <Buttons variant="ghost" disabled={localDeleteDialog.deleting} autofocus onclick={() => localDeleteDialog.close()}>
        Cancel
      </Buttons>
      <Buttons variant="danger" disabled={localDeleteDialog.deleting || count === 0} onclick={() => void localDeleteDialog.confirm()}>
        {localDeleteDialog.deleting ? 'Deleting…' : 'Delete permanently'}
      </Buttons>
    </div>
  </div>
</dialog>
