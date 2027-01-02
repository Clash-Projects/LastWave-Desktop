<script lang="ts">
  import { getVersion } from '@tauri-apps/api/app';
  import { dismissDialogOnBackdrop } from '$src/app/accessibility';
  import { windowState } from '$src/app/window.svelte';
  import { ipcInvoke, ipcInvokeOrThrow, ipcListen, isTauriRuntime } from '$src/lib/ipc';
  import { settingsStore } from '$src/state/settings.svelte';
  import { openUrl } from '@tauri-apps/plugin-opener';
  import Buttons from '$src/ui/components/Buttons.svelte';
  import Select from '$src/ui/components/Select.svelte';
  import WaveIcon from '$src/ui/theme/WaveIcon.svelte';

  // LastWave Desktop `UpdateDialog` parity: changelog, package picker, "Don't show again for this
  // version", download with progress + cancel, then the installer launches and the app quits.

  let dialogEl = $state<HTMLDialogElement | null>(null);
  let currentVersion = $state('');
  let update = $derived(windowState.availableUpdate ?? null);
  let assetName = $state('');
  let dontShowAgain = $state(false);
  let downloading = $state(false);
  let cancelling = $state(false);
  let received = $state(0);
  let total = $state(0);
  let errorMsg = $state('');

  $effect(() => {
    if (isTauriRuntime()) void getVersion().then((v) => (currentVersion = v)).catch(() => {});
  });

  $effect(() => {
    if (!dialogEl) return;
    if (windowState.updateDialogOpen && !dialogEl.open) {
      dialogEl.showModal();
      errorMsg = '';
      dontShowAgain = Boolean(update && settingsStore.ignoredUpdateVersion === update.version);
      assetName = '';
      if (windowState.availableUpdate === undefined) void windowState.checkForUpdate();
    } else if (!windowState.updateDialogOpen && dialogEl.open) {
      dialogEl.close();
    }
  });

  $effect(() => {
    if (!downloading) return;
    let active = true;
    let unlisten: (() => void) | undefined;
    void ipcListen<{ received: number; total: number }>('updates:progress', (p) => {
      if (!active || !downloading) return;
      // The updater resets its cancel flag after checking the release, before the first chunk.
      if (cancelling && received === 0) void ipcInvoke('updates_cancel');
      received = p.received;
      total = p.total;
    }).then((u) => {
      if (!active) {
        u?.();
        return;
      }
      unlisten = u ?? undefined;
    });
    return () => {
      active = false;
      unlisten?.();
    };
  });

  let assetOptions = $derived(
    (update?.assets ?? []).map((a) => ({ value: a.name, label: `${a.name} (${formatBytes(a.size)})` }))
  );
  let chosen = $derived(assetName || '');
  let actionLabel = $derived.by(() => {
    const n = (chosen || update?.assets.find((a) => /setup.*\.exe$|\.exe$/i.test(a.name))?.name || '').toLowerCase();
    if (n.endsWith('.exe')) return 'Install update';
    if (n.endsWith('.appimage')) return 'Update AppImage';
    if (n.endsWith('.deb') || n.endsWith('.rpm')) return 'Download package';
    if ((n.includes('macos') && n.endsWith('.zip')) || n.endsWith('.dmg')) return 'Install & relaunch';
    if (n.endsWith('.zip')) return 'Download';
    return 'Update now';
  });
  let releaseDate = $derived(
    update?.publishedAt
      ? new Date(update.publishedAt).toLocaleDateString(undefined, { year: 'numeric', month: 'long', day: 'numeric' })
      : ''
  );
  let progress = $derived(total > 0 ? Math.min(1, received / total) : 0);

  function formatBytes(bytes: number): string {
    if (bytes <= 0) return '0 B';
    const units = ['B', 'KB', 'MB', 'GB'];
    let i = 0;
    let v = bytes;
    while (v >= 1024 && i < units.length - 1) {
      v /= 1024;
      i++;
    }
    return `${v.toFixed(1)} ${units[i]}`;
  }

  /** Flutter `_ChangelogRenderer`: headings, bullets and paragraphs from the release notes. */
  let changelog = $derived(
    (update?.changelog || 'No detailed release notes provided.').split(/\r?\n/).map((raw) => {
      const line = raw.trim();
      const plain = (s: string) => s.replace(/\*\*/g, '');
      if (!line) return { kind: 'gap' as const, text: '' };
      if (/^#{1,3} /.test(line)) return { kind: 'heading' as const, text: plain(line.replace(/^#{1,3} /, '')) };
      if (/^[*-] /.test(line)) return { kind: 'bullet' as const, text: plain(line.slice(2).trim()) };
      return { kind: 'text' as const, text: plain(line) };
    })
  );

  async function install() {
    if (downloading) return;
    downloading = true;
    errorMsg = '';
    received = 0;
    total = 0;
    try {
      // Installers (.exe / AppImage) quit the app once launched; other packages are revealed.
      await ipcInvokeOrThrow('updates_install', { assetName: chosen || null });
    } catch (e) {
      const msg = String(e ?? '').trim();
      if (cancelling || msg === 'update download cancelled') return;
      const percent = Math.round(progress * 100);
      const at = percent > 0 && percent < 100 ? ` at ${percent}%` : '';
      // HTTP errors may include a signed asset URL.
      const retry = update?.htmlUrl ? 'Try again or download the package from GitHub.' : 'Try again.';
      const detail = !msg || /^http error:/i.test(msg) ? retry : msg;
      errorMsg = `Download failed${at}. ${detail}`;
    } finally {
      downloading = false;
      cancelling = false;
    }
  }

  function cancelDownload() {
    // Progress events and the cancel flag are shared. Wait for this install to settle before retrying.
    if (!downloading || cancelling) return;
    cancelling = true;
    void ipcInvoke('updates_cancel');
  }

  function remindLater() {
    if (update) {
      const next = dontShowAgain ? update.version : settingsStore.ignoredUpdateVersion === update.version ? '' : settingsStore.ignoredUpdateVersion;
      if (next !== settingsStore.ignoredUpdateVersion) {
        settingsStore.ignoredUpdateVersion = next;
        settingsStore.saveStringPref('lw_ignored_update_version', next);
      }
    }
    close();
  }

  function close() {
    if (downloading) cancelDownload();
    windowState.updateDialogOpen = false;
  }
</script>

<dialog
  bind:this={dialogEl}
  closedby="any"
  use:dismissDialogOnBackdrop={close}
  onclose={close}
  aria-labelledby="update-title"
  class="w-full max-w-[540px]"
>
  <div class="p-6">
    {#if windowState.checkingUpdate && !update}
      <h1 id="update-title" class="text-[18px] font-bold">Checking for updates…</h1>
      <p class="mt-2 text-[13px] text-[var(--lw-text-secondary)]">Looking for a newer release on GitHub.</p>
      <div class="mt-5 flex justify-end"><Buttons variant="secondary" onclick={close}>Close</Buttons></div>
    {:else if update}
      <div class="flex items-start gap-3">
        <span class="grid h-9 w-9 shrink-0 place-items-center rounded-[8px] bg-[var(--lw-accent-subtle)] text-[var(--lw-accent-ink)]">
          <WaveIcon name="download" size={18} />
        </span>
        <div class="min-w-0 flex-1">
          <div class="flex flex-wrap items-center gap-2">
            <h1 id="update-title" class="text-[18px] font-bold">Update arrived</h1>
            <span class="rounded-[5px] bg-[color-mix(in_srgb,var(--lw-success)_18%,transparent)] px-2 py-0.5 text-[11px] font-semibold text-[var(--lw-success)]">
              v{update.version}
            </span>
          </div>
          <p class="mt-0.5 text-[12px] text-[var(--lw-text-secondary)]">
            Current version: v{currentVersion}{releaseDate ? ` · ${releaseDate}` : ''}
          </p>
        </div>
      </div>

      <p class="mt-4 text-[13px] font-semibold">
        {update.title && update.title !== update.tagName ? update.title : 'Changelog'}
      </p>
      <div class="mt-2 max-h-[240px] overflow-y-auto rounded-[8px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface)] p-3 text-[12.5px] leading-[1.4]">
        {#each changelog as row, i (i)}
          {#if row.kind === 'gap'}
            <div class="h-1.5"></div>
          {:else if row.kind === 'heading'}
            <div class="pt-2 pb-1 font-bold text-[var(--lw-text-primary)]">{row.text}</div>
          {:else if row.kind === 'bullet'}
            <div class="flex gap-1.5 py-0.5"><span class="font-bold text-[var(--lw-accent-ink)]">•</span><span>{row.text}</span></div>
          {:else}
            <div class="py-0.5 text-[var(--lw-text-secondary)]">{row.text}</div>
          {/if}
        {/each}
      </div>

      {#if errorMsg}
        <div role="alert" class="mt-3 flex items-center gap-2 rounded-[6px] bg-[color-mix(in_srgb,var(--lw-danger)_15%,transparent)] px-2.5 py-2 text-[12px] text-[var(--lw-danger)]">
          <WaveIcon name="error" size={14} />
          <span class="min-w-0 flex-1">{errorMsg}</span>
        </div>
      {/if}

      {#if downloading}
        <div class="mt-4">
          <div class="h-1.5 overflow-hidden rounded-full bg-[var(--lw-surface-overlay)]">
            <div
              class="h-full rounded-full bg-[var(--lw-accent)] transition-[width] duration-150"
              style:width={total > 0 ? `${(progress * 100).toFixed(1)}%` : '8%'}
            ></div>
          </div>
          <div class="mt-1.5 flex justify-between text-[11.5px] tabular-nums text-[var(--lw-text-secondary)]">
            <span>{total > 0 ? `Downloading: ${Math.round(progress * 100)}%` : 'Starting download…'}</span>
            {#if total > 0}<span>{formatBytes(received)} / {formatBytes(total)}</span>{/if}
          </div>
        </div>
        <div class="mt-5 flex justify-end">
          <Buttons variant="secondary" disabled={cancelling} onclick={cancelDownload}>
            {cancelling ? 'Cancelling…' : 'Cancel download'}
          </Buttons>
        </div>
      {:else}
        {#if assetOptions.length > 1}
          <div class="mt-3 flex items-center gap-2">
            <span class="shrink-0 text-[12px] font-semibold text-[var(--lw-text-secondary)]">Package</span>
            <Select
              expanded
              class="min-w-0 flex-1"
              label="Package"
              placeholder="Best match for this PC"
              value={assetName}
              options={assetOptions}
              onchange={(v) => (assetName = v)}
            />
          </div>
        {/if}
        <label class="mt-3 flex cursor-pointer items-center gap-2 text-[12.5px]">
          <input type="checkbox" bind:checked={dontShowAgain} class="accent-[var(--lw-accent)]" />
          Don't show again for this version
        </label>
        <div class="mt-5 flex flex-wrap justify-end gap-2">
          {#if update.htmlUrl}
            <Buttons variant="ghost" onclick={() => openUrl(update.htmlUrl)}>
              <WaveIcon name="external" size={13} />
              {errorMsg ? 'View on GitHub' : 'GitHub'}
            </Buttons>
          {/if}
          <Buttons variant="secondary" onclick={remindLater}>Remind me later</Buttons>
          <Buttons variant="primary" onclick={() => void install()}>
            <WaveIcon name="download" size={14} />
            {errorMsg ? 'Retry download' : actionLabel}
          </Buttons>
        </div>
      {/if}
    {:else}
      <h1 id="update-title" class="text-[18px] font-bold">LastWave is up to date</h1>
      <p class="mt-2 text-[13px] text-[var(--lw-text-secondary)]">
        You're on the latest version{currentVersion ? `, v${currentVersion}` : ''}.
      </p>
      <div class="mt-5 flex justify-end"><Buttons variant="secondary" onclick={close}>Close</Buttons></div>
    {/if}
  </div>
</dialog>
