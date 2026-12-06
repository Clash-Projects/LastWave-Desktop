<script lang="ts">
  import { untrack } from 'svelte';
  import { dismissDialogOnBackdrop } from '$src/app/accessibility';
  import { pluginManager } from '$src/lib/plugins/pluginManager.svelte';
  import { renderPluginReadme } from '$src/lib/plugins/readme';
  import {
    extractAuthorGithub,
    formatAuthorName,
    isOfficialPlugin,
    normalizePreviews,
    resolveGithubBrowseUrl,
    resolvePluginAssetUrl,
    type AssetSourceRef,
  } from '$src/lib/plugins/resolver';
  import { parsePaletteTokens } from '$src/lib/plugins/themeLoader';
  import type {
    HydratedPluginDetails,
    MarketplacePluginEntry,
    PluginRecord,
    PluginType,
  } from '$src/lib/plugins/types';
  import { featuresStore } from '$src/state/features.svelte';
  import Buttons from '$src/ui/components/Buttons.svelte';
  import { waveTooltip } from '$src/ui/components/tooltip';
  import { waveSmoothScroll } from '$src/ui/theme/smoothScroll';
  import WaveIcon from '$src/ui/theme/WaveIcon.svelte';

  export type StoreDetailSelection =
    | { kind: 'market'; entry: MarketplacePluginEntry }
    | { kind: 'installed'; record: PluginRecord };

  interface Props {
    selection: StoreDetailSelection | null;
    onClose: () => void;
    onSelectTag?: (tag: string) => void;
  }

  let { selection, onClose, onSelectTag }: Props = $props();

  let dialogEl = $state<HTMLDialogElement | null>(null);
  let activeSlide = $state(0);
  let busy = $state(false);
  let failedImgs = $state<Record<number, boolean>>({});
  let fallbackImgs = $state<Record<number, boolean>>({});

  let marketEntry = $derived(selection?.kind === 'market' ? selection.entry : null);
  let installedRecord = $derived.by(() => {
    if (!selection) return null;
    if (selection.kind === 'installed') return selection.record;
    return pluginManager.plugins.find((p) => p.manifest.id === selection.entry.id) ?? null;
  });

  let itemId = $derived(marketEntry?.id ?? installedRecord?.manifest.id ?? '');
  let detailCacheKey = $derived(
    marketEntry
      ? `${marketEntry.id}@${marketEntry.commit || marketEntry.version}`
      : installedRecord
        ? `${installedRecord.manifest.id}@${installedRecord.manifest.commit || installedRecord.manifest.version}`
        : ''
  );

  let hydrated = $derived<HydratedPluginDetails | undefined>(
    detailCacheKey ? pluginManager.detailsCache[detailCacheKey] : undefined
  );

  $effect(() => {
    if (!dialogEl) return;
    if (selection && !dialogEl.open) {
      dialogEl.showModal();
    } else if (!selection && dialogEl.open) {
      dialogEl.close();
    }
  });

  $effect(() => {
    if (!selection) return;
    activeSlide = 0;
    failedImgs = {};
    fallbackImgs = {};
    const item = selection.kind === 'market' ? selection.entry : selection.record;
    // Cache reads inside hydration must not become dependencies of this effect.
    untrack(() => void pluginManager.hydratePluginDetails(item));
  });

  let manifest = $derived(hydrated?.manifest ?? installedRecord?.manifest);
  let name = $derived(marketEntry?.name ?? manifest?.name ?? '');
  let type = $derived<PluginType>(marketEntry?.type ?? manifest?.type ?? 'theme');
  let version = $derived(marketEntry?.version ?? manifest?.version ?? '1.0.0');
  let updatedAt = $derived(marketEntry?.updatedAt ?? manifest?.updatedAt ?? '2026-11-27');
  let description = $derived(marketEntry?.description ?? manifest?.description ?? '');
  let authorRaw = $derived(marketEntry?.author ?? manifest?.author);
  let authorName = $derived(formatAuthorName(authorRaw));
  let authorGithub = $derived(extractAuthorGithub(authorRaw));
  let source = $derived(marketEntry?.source ?? manifest?.source);
  let official = $derived(isOfficialPlugin({ source, author: authorRaw }));
  let tags = $derived(
    (marketEntry?.tags?.length ? marketEntry.tags : manifest?.tags) ?? []
  );

  let assetRef = $derived<AssetSourceRef>({
    source: marketEntry?.source ?? manifest?.source,
    path: marketEntry?.path ?? manifest?.path,
    repo: marketEntry?.repo ?? manifest?.repo,
    commit: marketEntry?.commit ?? manifest?.commit,
    subpath: marketEntry?.subpath ?? manifest?.subpath,
  });

  let previewPaths = $derived(
    normalizePreviews({
      previews: marketEntry?.previews?.length ? marketEntry.previews : manifest?.previews,
      preview: manifest?.preview,
    })
  );

  let previewUrls = $derived(
    previewPaths.map((rel, idx) =>
      resolvePluginAssetUrl(assetRef, rel, Boolean(fallbackImgs[idx]))
    )
  );

  let hasUsableScreenshots = $derived(
    previewUrls.some((url, idx) => Boolean(url) && !failedImgs[idx])
  );

  let paletteTokens = $derived.by(() => {
    const tokens =
      hydrated?.paletteTokens ??
      (installedRecord?.cssCode && type === 'palette'
        ? parsePaletteTokens(installedRecord.cssCode)
        : {});
    return tokens;
  });

  let swatchChips = $derived.by(() => {
    const fallbackSwatch = marketEntry?.swatch ?? manifest?.swatch;
    const primary = paletteTokens['--lw-bg'] ?? paletteTokens['--lw-bg-base'] ?? fallbackSwatch?.[0];
    const surface =
      paletteTokens['--lw-surface-raised'] ??
      paletteTokens['--lw-bg-elevated'] ??
      paletteTokens['--lw-surface'] ??
      fallbackSwatch?.[1];
    const text = paletteTokens['--lw-text-primary'] ?? '#f5f4f0';
    const accent = paletteTokens['--lw-accent'] ?? fallbackSwatch?.[2];
    const chips: Array<{ label: string; token: string; value: string }> = [];
    if (primary) chips.push({ label: 'Primary', token: '--lw-bg', value: primary });
    if (surface) chips.push({ label: 'Surface', token: '--lw-bg-elevated', value: surface });
    if (text) chips.push({ label: 'Text', token: '--lw-text-primary', value: text });
    if (accent) chips.push({ label: 'Accent', token: '--lw-accent', value: accent });
    return chips;
  });

  let readmeHtml = $derived(renderPluginReadme(hydrated?.readme ?? ''));

  let provenanceLabel = $derived.by(() => {
    if (installedRecord?.builtin) return 'Built-in Preset';
    if (source === 'official') return 'Official Registry (Clash-Projects/lastwave-plugins)';
    if (assetRef.repo && assetRef.commit) {
      return `${assetRef.repo}@${assetRef.commit.slice(0, 7)}`;
    }
    return manifest?.sourceUrl || 'Local Install';
  });

  let entryFileName = $derived(
    marketEntry?.entry ??
      manifest?.entry ??
      (type === 'palette'
        ? 'colors.json'
        : type === 'theme'
          ? 'theme.css'
          : type === 'snippet'
            ? 'snippet.css'
            : 'widget.js')
  );

  let githubBrowseUrl = $derived(
    resolveGithubBrowseUrl({ ...assetRef, sourceUrl: manifest?.sourceUrl })
  );

  let hasUpdate = $derived(
    Boolean(marketEntry && installedRecord && installedRecord.manifest.version !== marketEntry.version)
  );

  function prevSlide() {
    if (previewUrls.length <= 1) return;
    activeSlide = (activeSlide - 1 + previewUrls.length) % previewUrls.length;
  }

  function nextSlide() {
    if (previewUrls.length <= 1) return;
    activeSlide = (activeSlide + 1) % previewUrls.length;
  }

  function handleDialogKeydown(e: KeyboardEvent) {
    if (!selection) return;
    if (e.key === 'ArrowLeft') {
      prevSlide();
    } else if (e.key === 'ArrowRight') {
      nextSlide();
    }
  }

  function handleImageError(idx: number) {
    if (source === 'official' && !fallbackImgs[idx]) {
      fallbackImgs = { ...fallbackImgs, [idx]: true };
    } else {
      failedImgs = { ...failedImgs, [idx]: true };
    }
  }

  async function handlePrimaryAction() {
    if (busy) return;
    busy = true;
    try {
      if (installedRecord && !hasUpdate) {
        await pluginManager.togglePlugin(itemId);
      } else if (marketEntry) {
        await pluginManager.installFromRegistry(marketEntry);
      }
    } catch (err) {
      featuresStore.showToast({
        title: `Action failed for ${name}`,
        subtitle: err instanceof Error ? err.message : 'Unexpected error',
        severity: 'error',
      });
    } finally {
      busy = false;
    }
  }

  async function handleUninstall() {
    if (!installedRecord || installedRecord.builtin || busy) return;
    busy = true;
    try {
      await pluginManager.uninstallPlugin(installedRecord.manifest.id);
      if (selection?.kind === 'installed') onClose();
    } finally {
      busy = false;
    }
  }

  function copyHex(value: string) {
    void navigator.clipboard?.writeText(value);
    featuresStore.showToast({ title: `Copied ${value}`, severity: 'info' });
  }
</script>

<dialog
  bind:this={dialogEl}
  closedby="any"
  use:dismissDialogOnBackdrop={onClose}
  onclose={onClose}
  onkeydown={handleDialogKeydown}
  data-lw="plugin-detail-view"
  aria-label={name || 'Plugin details'}
  class="plugin-detail-dialog"
>
  {#if selection}
    <div class="flex shrink-0 items-center justify-between border-b border-[var(--lw-divider)] px-5 py-3.5">
      <div class="flex items-center gap-2 text-[12px] text-[var(--lw-text-secondary)]">
        <span class="rounded-[6px] bg-[var(--lw-wash)] px-2 py-0.5 text-[10.5px] font-semibold uppercase tracking-[0.5px] text-[var(--lw-text-primary)]">
          {type}
        </span>
        <span class="rounded-[6px] bg-[var(--lw-success)]/12 px-2 py-0.5 text-[10.5px] font-medium text-[var(--lw-success)]">
          Compatible · API v1
        </span>
      </div>

      <button
        type="button"
        onclick={onClose}
        use:waveTooltip={'Close (Esc)'}
        aria-label="Close"
        class="flex h-7 w-7 cursor-pointer items-center justify-center rounded-[6px] text-[var(--lw-text-tertiary)] transition-colors duration-[140ms] hover:bg-[var(--lw-wash-hover)] hover:text-[var(--lw-text-primary)]"
      >
        <WaveIcon name="close" size={15} />
      </button>
    </div>

    <!-- Content-based flex sizing avoids a collapsed auto-height dialog in WebKitGTK. -->
    <div use:waveSmoothScroll class="lw-scroll min-h-0 flex-auto space-y-5 overflow-y-auto p-5 md:p-6">
      <!-- Multi-Image Hero Gallery / Palette Swatch Stage -->
      <div class="space-y-2.5">
        {#if hasUsableScreenshots}
          {@const currentUrl = previewUrls[activeSlide]}
          <div class="group relative aspect-[16/10] w-full overflow-hidden rounded-[12px] border border-[var(--lw-outline-soft)] bg-[var(--lw-bg-deep)]">
            {#if currentUrl && !failedImgs[activeSlide]}
              <img
                src={currentUrl}
                alt="{name} preview {activeSlide + 1}"
                draggable="false"
                onerror={() => handleImageError(activeSlide)}
                class="h-full w-full select-none object-cover"
              />
            {/if}

            {#if previewUrls.length > 1}
              <button
                type="button"
                onclick={prevSlide}
                use:waveTooltip={'Previous image (Left Arrow)'}
                aria-label="Previous image"
                class="absolute left-3 top-1/2 flex h-9 w-9 -translate-y-1/2 cursor-pointer items-center justify-center rounded-full border border-white/15 bg-black/65 text-white opacity-0 transition-opacity duration-[160ms] group-hover:opacity-100 hover:bg-black/85"
              >
                <WaveIcon name="chevronLeft" size={18} />
              </button>
              <button
                type="button"
                onclick={nextSlide}
                use:waveTooltip={'Next image (Right Arrow)'}
                aria-label="Next image"
                class="absolute right-3 top-1/2 flex h-9 w-9 -translate-y-1/2 cursor-pointer items-center justify-center rounded-full border border-white/15 bg-black/65 text-white opacity-0 transition-opacity duration-[160ms] group-hover:opacity-100 hover:bg-black/85"
              >
                <WaveIcon name="chevronRight" size={18} />
              </button>
              <div class="absolute bottom-3 right-3 rounded-full bg-black/70 px-2.5 py-0.5 text-[11px] font-medium text-white/90">
                {activeSlide + 1} / {previewUrls.length}
              </div>
            {/if}
          </div>

          {#if previewUrls.length > 1}
            <div use:waveSmoothScroll={{ axis: 'x', drag: true }} class="lw-scroll-x flex gap-2 pb-1">
              {#each previewUrls as thumbUrl, idx (`${thumbUrl}-${idx}`)}
                {#if thumbUrl && !failedImgs[idx]}
                  <button
                    type="button"
                    onclick={() => (activeSlide = idx)}
                    class="aspect-[16/10] w-[96px] shrink-0 cursor-pointer overflow-hidden rounded-[8px] border transition-all duration-[160ms] {activeSlide === idx
                      ? 'border-[var(--lw-accent)] ring-2 ring-[var(--lw-accent)]'
                      : 'border-[var(--lw-outline-soft)] opacity-70 hover:opacity-100'}"
                  >
                    <img
                      src={thumbUrl}
                      alt="{name} thumbnail {idx + 1}"
                      loading="lazy"
                      draggable="false"
                      onerror={() => handleImageError(idx)}
                      class="h-full w-full select-none object-cover"
                    />
                  </button>
                {/if}
              {/each}
            </div>
          {/if}
        {:else if type === 'palette' && swatchChips.length > 0}
          <div class="rounded-[12px] border border-[var(--lw-outline-soft)] bg-[var(--lw-bg-deep)] p-4">
            <div class="mb-3 text-[11px] font-semibold uppercase tracking-[0.7px] text-[var(--lw-text-tertiary)]">
              Interactive Palette Tokens
            </div>
            <div class="grid grid-cols-2 gap-3 sm:grid-cols-4">
              {#each swatchChips as chip (chip.token)}
                <button
                  type="button"
                  onclick={() => copyHex(chip.value)}
                  use:waveTooltip={`Click to copy ${chip.value}`}
                  class="flex cursor-pointer flex-col overflow-hidden rounded-[10px] border border-[var(--lw-outline)] bg-[var(--lw-surface)] text-left transition-colors duration-[140ms] hover:border-[var(--lw-accent)]"
                >
                  <div class="h-16 w-full" style:background={chip.value}></div>
                  <div class="p-2.5">
                    <div class="text-[12px] font-semibold">{chip.label}</div>
                    <div class="font-mono text-[11px] text-[var(--lw-text-secondary)]">{chip.value}</div>
                  </div>
                </button>
              {/each}
            </div>
          </div>
        {/if}

        {#if hasUsableScreenshots && type === 'palette' && swatchChips.length > 0}
          <div class="grid grid-cols-2 gap-2.5 sm:grid-cols-4">
            {#each swatchChips as chip (chip.token)}
              <button
                type="button"
                onclick={() => copyHex(chip.value)}
                class="flex cursor-pointer items-center gap-2.5 rounded-[10px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface)] px-3 py-2 text-left transition-colors hover:bg-[var(--lw-wash-hover)]"
              >
                <span class="h-6 w-6 shrink-0 rounded-[6px] border border-[var(--lw-outline)]" style:background={chip.value}></span>
                <div class="min-w-0">
                  <div class="text-[11.5px] font-semibold">{chip.label}</div>
                  <div class="truncate font-mono text-[10.5px] text-[var(--lw-text-tertiary)]">{chip.value}</div>
                </div>
              </button>
            {/each}
          </div>
        {/if}
      </div>

      <!-- Header Block -->
      <div class="flex flex-wrap items-start justify-between gap-4 border-b border-[var(--lw-divider)] pb-4">
        <div class="min-w-0 flex-1">
          <h2 class="text-[20px] font-bold tracking-[-0.02em]">{name}</h2>
          <div class="mt-1 flex flex-wrap items-center gap-x-3 gap-y-1 text-[12.5px] text-[var(--lw-text-secondary)]">
            <span>
              By <strong class="font-semibold text-[var(--lw-text-primary)]">{authorName}</strong>
              (<a
                href="https://github.com/{authorGithub}"
                target="_blank"
                rel="noopener noreferrer"
                class="text-[var(--lw-accent-ink)] hover:underline"
              >@{authorGithub}</a>)
            </span>
            <span>·</span>
            <span>v{version}</span>
            <span>·</span>
            <span>Updated {updatedAt}</span>
          </div>
        </div>

        <div class="flex shrink-0 flex-col items-end gap-1.5">
        <div class="flex items-center gap-2">
          {#if installedRecord && !installedRecord.builtin}
            <Buttons variant="danger" size="md" disabled={busy} onclick={handleUninstall}>
              Uninstall
            </Buttons>
          {/if}
          <Buttons
            variant={installedRecord?.enabled && !hasUpdate ? 'secondary' : 'primary'}
            size="md"
            disabled={busy || pluginManager.safeMode || pluginManager.allDisabled}
            onclick={handlePrimaryAction}
          >
            {#if busy}
              Working...
            {:else if hasUpdate}
              Update to v{marketEntry?.version}
            {:else if installedRecord}
              {installedRecord.enabled ? 'Disable' : 'Enable'}
            {:else}
              Install
            {/if}
          </Buttons>
        </div>
        {#if pluginManager.safeMode}
          <span class="text-[11.5px] text-[var(--lw-text-tertiary)]">Locked: app started in safe mode</span>
        {:else if pluginManager.allDisabled}
          <button type="button" class="cursor-pointer text-[11.5px] text-[var(--lw-text-secondary)] hover:text-[var(--lw-text-primary)]" onclick={() => void pluginManager.setAllDisabled(false)}>
            All plugins are off · <span class="font-semibold text-[var(--lw-accent-ink)] underline-offset-2 hover:underline">Turn back on</span>
          </button>
        {/if}
        </div>
      </div>

      <!-- Full Description & Hydrated README Notes -->
      <div class="space-y-3">
        <p class="text-[13.5px] leading-relaxed text-[var(--lw-text-primary)]">{description}</p>

        {#if hydrated?.loading}
          <div class="text-[12px] text-[var(--lw-text-tertiary)]">Loading README & manifest details...</div>
        {:else if readmeHtml}
          <div class="plugin-readme rounded-[10px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface)] p-4 text-[12.5px] leading-relaxed text-[var(--lw-text-secondary)]">
            {@html readmeHtml}
          </div>
        {:else if hydrated}
          <p class="text-[12px] text-[var(--lw-text-tertiary)]">No README is available for this plugin.</p>
        {/if}

        {#if tags.length > 0}
          <div class="flex flex-wrap gap-1.5 pt-1">
            {#each tags as tag (tag)}
              <button
                type="button"
                onclick={() => {
                  onSelectTag?.(tag);
                  onClose();
                }}
                class="cursor-pointer rounded-full border border-[var(--lw-outline-soft)] bg-[var(--lw-wash)] px-2.5 py-0.5 text-[11px] font-medium text-[var(--lw-text-secondary)] transition-colors hover:border-[var(--lw-accent)]/50 hover:text-[var(--lw-text-primary)]"
              >
                #{tag}
              </button>
            {/each}
          </div>
        {/if}
      </div>

      <!-- Source & Provenance Footer -->
      <div class="flex flex-wrap items-center justify-between gap-3 rounded-[10px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface)] px-4 py-3 text-[12px] text-[var(--lw-text-secondary)]">
        <div class="space-y-0.5">
          <div>
            <span class="text-[var(--lw-text-tertiary)]">Source:</span>
            <span class="ml-1 font-mono text-[11.5px] text-[var(--lw-text-primary)]">{provenanceLabel}</span>
          </div>
          <div>
            <span class="text-[var(--lw-text-tertiary)]">Included files:</span>
            <span class="ml-1 font-mono text-[11.5px]">manifest.json + {entryFileName}</span>
          </div>
        </div>

        <a
          href={githubBrowseUrl}
          target="_blank"
          rel="noopener noreferrer"
          class="inline-flex items-center gap-1.5 rounded-[8px] border border-[var(--lw-outline)] bg-[var(--lw-surface)] px-3 py-1.5 text-[12px] font-medium text-[var(--lw-text-primary)] transition-colors hover:bg-[var(--lw-wash-hover)]"
        >
          View on GitHub
          <WaveIcon name="external" size={13} />
        </a>
      </div>
    </div>
  {/if}
</dialog>

<style>
  .plugin-detail-dialog {
    width: round(nearest, min(820px, calc(100vw - 32px)), var(--lw-px-step, 1px));
    max-width: round(nearest, min(820px, calc(100vw - 32px)), var(--lw-px-step, 1px));
    max-height: round(nearest, min(90vh, calc(100vh - 32px)), var(--lw-px-step, 1px));
    flex-direction: column;
    overflow: hidden;
  }

  .plugin-detail-dialog[open] {
    display: flex;
  }

  .plugin-readme { overflow-x: auto; overflow-wrap: anywhere; }
  .plugin-readme :global(> * + *) { margin-top: 0.75rem; }
  .plugin-readme :global(h1),
  .plugin-readme :global(h2),
  .plugin-readme :global(h3),
  .plugin-readme :global(h4),
  .plugin-readme :global(h5),
  .plugin-readme :global(h6) {
    color: var(--lw-text-primary);
    font-weight: 600;
    line-height: 1.4;
  }
  .plugin-readme :global(h1) { font-size: 1.25rem; }
  .plugin-readme :global(h2) { font-size: 1.1rem; }
  .plugin-readme :global(ul) { list-style: disc; padding-left: 1.5rem; }
  .plugin-readme :global(ol) { list-style: decimal; padding-left: 1.5rem; }
  .plugin-readme :global(li > ul),
  .plugin-readme :global(li > ol) { margin-top: 0.25rem; }
  .plugin-readme :global(a) { color: var(--lw-accent-ink); text-decoration: underline; }
  .plugin-readme :global(pre) {
    overflow-x: auto;
    padding: 0.75rem;
    background: var(--lw-bg);
    border-radius: 6px;
  }
  .plugin-readme :global(code) { font-family: monospace; font-size: 0.95em; }
  .plugin-readme :global(:not(pre) > code) { background: var(--lw-wash); padding: 0.1em 0.3em; }
  .plugin-readme :global(blockquote) {
    border-left: 3px solid var(--lw-outline);
    padding-left: 0.75rem;
  }
  .plugin-readme :global(table) { border-collapse: collapse; width: 100%; }
  .plugin-readme :global(th),
  .plugin-readme :global(td) { border: 1px solid var(--lw-outline-soft); padding: 0.4rem 0.6rem; }
  .plugin-readme :global(th) { color: var(--lw-text-primary); font-weight: 600; }
  .plugin-readme :global(img) { max-width: 100%; height: auto; }
  .plugin-readme :global(hr) { border-top: 1px solid var(--lw-outline-soft); }
</style>
