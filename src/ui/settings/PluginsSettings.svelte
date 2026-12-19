<script lang="ts">
  import { onMount } from 'svelte';
  import { computePluginRank, pluginManager } from '$src/lib/plugins/pluginManager.svelte';
  import {
    extractAuthorGithub,
    resolvePluginAssetUrl,
  } from '$src/lib/plugins/resolver';
  import type {
    MarketplacePluginEntry,
    PluginRecord,
    PluginVariant,
    PluginType,
  } from '$src/lib/plugins/types';
  import { featuresStore } from '$src/state/features.svelte';
  import Buttons from '$src/ui/components/Buttons.svelte';
  import Input from '$src/ui/components/Input.svelte';
  import Select from '$src/ui/components/Select.svelte';
  import Switch from '$src/ui/components/Switch.svelte';
  import { waveTooltip } from '$src/ui/components/tooltip';
  import WaveIcon, { type WaveIconName } from '$src/ui/theme/WaveIcon.svelte';
  import GithubInstallModal from './GithubInstallModal.svelte';
  import LocalInstallModal from './LocalInstallModal.svelte';
  import PluginDetailModal, { type StoreDetailSelection } from './PluginDetailModal.svelte';

  type CategoryTab = 'discover' | 'palette' | 'theme' | 'snippet' | 'widget' | 'installed' | 'active';
  type SortOrder = 'featured' | 'recent' | 'stars' | 'alpha';

  interface StoreCardModel {
    key: string;
    id: string;
    name: string;
    type: PluginType;
    version: string;
    description: string;
    authorGithub: string;
    source: 'official' | 'external';
    updatedAt: string;
    featured: boolean;
    staffPick: boolean;
    stars: number;
    rankScore: number;
    tags: string[];
    previews: string[];
    coverUrl: string | null;
    fallbackUrl: string | null;
    swatch?: [string, string, string];
    variants?: PluginVariant[];
    marketEntry?: MarketplacePluginEntry;
    installedRecord?: PluginRecord;
    hasUpdate: boolean;
  }

  let activeTab = $state<CategoryTab>('discover');
  let search = $state('');
  let sortOrder = $state<SortOrder>('featured');
  let githubModalOpen = $state(false);
  let localModalOpen = $state(false);
  let detailSelection = $state<StoreDetailSelection | null>(null);
  let busyId = $state<string | null>(null);
  let coverFallbackUsed = $state<Record<string, boolean>>({});
  let coverFailed = $state<Record<string, boolean>>({});

  onMount(() => {
    if (pluginManager.marketplace.length === 0) {
      void pluginManager.fetchMarketplace();
    }
  });

  let activeCount = $derived(
    pluginManager.safeMode || pluginManager.allDisabled
      ? 0
      : pluginManager.plugins.filter((p) => p.enabled).length
  );
  let activeThemeCount = $derived(pluginManager.activeThemeId ? 1 : 0);
  let activePaletteCount = $derived(pluginManager.activePaletteId ? 1 : 0);
  let activeSnippetCount = $derived(
    pluginManager.safeMode || pluginManager.allDisabled
      ? 0
      : pluginManager.plugins.filter((p) => p.manifest.type === 'snippet' && p.enabled).length
  );
  let activeWidgetCount = $derived(pluginManager.activeWidgets.length);
  let conflictedPluginIds = $derived(new Set(pluginManager.conflicts.flatMap((c) => c.pluginIds)));

  function installedFor(id: string): PluginRecord | undefined {
    return pluginManager.plugins.find((p) => p.manifest.id === id);
  }

  function typeLabel(t: PluginType): string {
    if (t === 'palette') return 'Palette';
    if (t === 'theme') return 'Theme';
    if (t === 'snippet') return 'Snippet';
    return 'Widget';
  }

  function typeIcon(t: PluginType): WaveIconName {
    if (t === 'palette') return 'palette';
    if (t === 'theme') return 'brush';
    if (t === 'snippet') return 'edit';
    return 'plugin';
  }

  function typeBadgeClass(t: PluginType): string {
    return `plugin-type-badge badge-${t}`;
  }

  function fromMarket(entry: MarketplacePluginEntry): StoreCardModel {
    const installed = installedFor(entry.id);
    const firstPreview = entry.previews[0];
    return {
      key: `market:${entry.id}`,
      id: entry.id,
      name: entry.name,
      type: entry.type,
      version: entry.version,
      description: entry.description,
      authorGithub: entry.author.github,
      source: entry.source,
      updatedAt: entry.updatedAt,
      featured: Boolean(entry.featured),
      staffPick: Boolean(entry.staffPick),
      stars: entry.stars ?? 0,
      rankScore: computePluginRank(entry),
      tags: entry.tags,
      previews: entry.previews,
      coverUrl: firstPreview ? resolvePluginAssetUrl(entry, firstPreview, false) : null,
      fallbackUrl: firstPreview ? resolvePluginAssetUrl(entry, firstPreview, true) : null,
      swatch: entry.swatch,
      variants: entry.variants ?? installed?.manifest.variants,
      marketEntry: entry,
      installedRecord: installed,
      hasUpdate: Boolean(installed && installed.manifest.version !== entry.version),
    };
  }

  function fromInstalled(rec: PluginRecord): StoreCardModel {
    const m = rec.manifest;
    const previews = m.previews ?? [];
    const firstPreview = previews[0];
    const source: 'official' | 'external' = m.source === 'external' || m.repo ? 'external' : 'official';
    const updatedAt = m.updatedAt || '2026-11-27';
    return {
      key: `installed:${m.id}`,
      id: m.id,
      name: m.name,
      type: m.type,
      version: m.version,
      description: m.description,
      authorGithub: extractAuthorGithub(m.author),
      source,
      updatedAt,
      featured: false,
      staffPick: false,
      stars: 0,
      rankScore: computePluginRank({ source, updatedAt, previews, staffPick: false, stars: 0 }),
      tags: m.tags ?? [],
      previews,
      coverUrl: firstPreview ? resolvePluginAssetUrl(m, firstPreview, false) : null,
      fallbackUrl: firstPreview ? resolvePluginAssetUrl(m, firstPreview, true) : null,
      swatch: m.swatch,
      variants: m.variants,
      installedRecord: rec,
      hasUpdate: false,
    };
  }

  let allMarketCards = $derived(pluginManager.marketplace.map(fromMarket));

  function sortCards(list: StoreCardModel[], order: SortOrder): StoreCardModel[] {
    if (order === 'alpha') {
      return [...list].sort((a, b) => a.name.localeCompare(b.name));
    }
    if (order === 'recent') {
      return [...list].sort((a, b) => b.updatedAt.localeCompare(a.updatedAt));
    }
    if (order === 'stars') {
      return [...list].sort((a, b) => b.stars - a.stars || b.rankScore - a.rankScore);
    }
    return [...list].sort((a, b) => b.rankScore - a.rankScore || b.updatedAt.localeCompare(a.updatedAt));
  }

  let visibleCards = $derived.by(() => {
    const base: StoreCardModel[] =
      activeTab === 'installed'
        ? pluginManager.plugins.map(fromInstalled)
        : activeTab === 'active'
          ? activeCount === 0
            ? []
            : pluginManager.plugins.filter((p) => p.enabled).map(fromInstalled)
          : allMarketCards;

    const q = search.trim().toLowerCase().replace(/^@/, '');
    const filtered = base.filter((card) => {
      if (activeTab !== 'discover' && activeTab !== 'installed' && activeTab !== 'active' && card.type !== activeTab) {
        return false;
      }
      if (!q) return true;
      return (
        card.name.toLowerCase().includes(q) ||
        card.description.toLowerCase().includes(q) ||
        card.authorGithub.toLowerCase().includes(q) ||
        card.tags.some((t) => t.toLowerCase().includes(q))
      );
    });

    return sortCards(filtered, sortOrder);
  });

  function openDetail(card: StoreCardModel) {
    if (card.marketEntry) {
      detailSelection = { kind: 'market', entry: card.marketEntry };
    } else if (card.installedRecord) {
      detailSelection = { kind: 'installed', record: card.installedRecord };
    }
  }

  async function handleCardAction(e: MouseEvent, card: StoreCardModel) {
    e.stopPropagation();
    if (busyId) return;
    busyId = card.id;
    try {
      if (card.installedRecord && !card.hasUpdate) {
        await pluginManager.togglePlugin(card.id);
      } else if (card.marketEntry) {
        await pluginManager.installFromRegistry(card.marketEntry);
      }
    } catch (err) {
      featuresStore.showToast({
        title: `Failed (${card.name})`,
        subtitle: err instanceof Error ? err.message : 'Network or manifest error',
        severity: 'error',
      });
    } finally {
      busyId = null;
    }
  }

  /** Variant chip: install the theme if needed, then make it active with that colour scheme. */
  async function pickVariant(e: MouseEvent, card: StoreCardModel, variantId: string) {
    e.stopPropagation();
    if (busyId) return;
    busyId = card.id;
    try {
      if (!card.installedRecord && card.marketEntry) {
        await pluginManager.installFromRegistry(card.marketEntry);
      }
      pluginManager.useThemeVariant(card.id, variantId);
    } catch (err) {
      featuresStore.showToast({
        title: `Failed (${card.name})`,
        subtitle: err instanceof Error ? err.message : String(err),
        severity: 'error',
      });
    } finally {
      busyId = null;
    }
  }

  function handleCoverError(card: StoreCardModel) {
    if (card.fallbackUrl && !coverFallbackUsed[card.id]) {
      coverFallbackUsed = { ...coverFallbackUsed, [card.id]: true };
    } else {
      coverFailed = { ...coverFailed, [card.id]: true };
    }
  }
</script>

{#snippet pluginCard(card: StoreCardModel, highlightStaff: boolean)}
  {@const imgSrc = coverFallbackUsed[card.id] ? card.fallbackUrl : card.coverUrl}
  <div
    data-lw="plugin-store-card"
    onclick={() => openDetail(card)}
    onkeydown={(e) => {
      if (e.key === 'Enter' || e.key === ' ') {
        e.preventDefault();
        openDetail(card);
      }
    }}
    tabindex="0"
    role="button"
    class="group flex cursor-pointer flex-col overflow-hidden rounded-[12px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface)] text-left transition-colors duration-[140ms] ease-[var(--ease-native)] hover:border-[var(--lw-outline)] hover:bg-[var(--lw-surface-raised)]"
  >
    <div class="relative aspect-[16/10] w-full overflow-hidden bg-[var(--lw-bg-deep)]">
      {#if imgSrc && !coverFailed[card.id]}
        <img
          src={imgSrc}
          alt="{card.name} preview"
          loading="lazy"
          draggable="false"
          onerror={() => handleCoverError(card)}
          class="h-full w-full select-none object-cover"
        />
      {:else if card.swatch}
        <div class="flex h-full w-full">
          {#each card.swatch as hex (hex)}
            <div class="h-full flex-1" style:background={hex}></div>
          {/each}
        </div>
      {:else}
        <div class="flex h-full w-full items-center justify-center bg-gradient-to-br from-[var(--lw-wash)] to-transparent text-[var(--lw-text-tertiary)]">
          <WaveIcon name={typeIcon(card.type)} size={32} />
        </div>
      {/if}

      <div class="absolute right-2.5 top-2.5 flex items-center gap-1.5">
        {#if card.installedRecord?.enabled && conflictedPluginIds.has(card.id)}
          <span class="rounded-[6px] border border-[var(--lw-warn)]/45 bg-[var(--lw-warn)]/25 px-2 py-0.5 text-[10px] font-bold uppercase tracking-[0.4px] text-[var(--lw-warn)]">
            Conflict
          </span>
        {/if}
        <span class="rounded-[6px] border px-2 py-0.5 text-[10px] font-semibold uppercase tracking-[0.4px] {typeBadgeClass(card.type)}">
          {typeLabel(card.type)}
        </span>
      </div>

      {#if highlightStaff || card.staffPick}
        <span class="absolute left-2.5 top-2.5 inline-flex items-center gap-1 rounded-[6px] bg-black/75 px-2 py-0.5 text-[10px] font-semibold text-[var(--lw-accent-ink)]">
          <WaveIcon name="sparkles" size={10} />
          Staff Pick
        </span>
      {/if}

      {#if card.previews.length > 1}
        <span class="absolute bottom-2 right-2 rounded-full bg-black/72 px-2 py-0.5 text-[10.5px] font-medium text-white/90">
          1 / {card.previews.length}
        </span>
      {/if}
    </div>

    <div class="flex flex-1 flex-col p-3.5">
      <div class="flex items-center justify-between gap-2">
        <h3 class="truncate text-[14px] font-bold tracking-[-0.015em] text-[var(--lw-text-primary)]">
          {card.name}
        </h3>
        {#if card.stars > 0}
          <span class="shrink-0 text-[11px] font-semibold text-[var(--lw-text-secondary)]">
            ★ {card.stars}
          </span>
        {/if}
      </div>

      <div class="mt-0.5 truncate text-[11.5px] text-[var(--lw-text-tertiary)]">
        by @{card.authorGithub}
      </div>

      <p class="mt-2 line-clamp-2 flex-1 text-[12px] leading-relaxed text-[var(--lw-text-secondary)]">
        {card.description}
      </p>

      {#if card.variants}
        <div class="mt-2 flex flex-wrap gap-1.5" role="group" aria-label="{card.name} variants">
          {#each card.variants as v (v.id)}
            {@const on = pluginManager.activeThemeId === card.id && pluginManager.activeThemeVariant === v.id}
            <button
              type="button"
              aria-pressed={on}
              disabled={busyId === card.id || pluginManager.safeMode || pluginManager.allDisabled}
              onclick={(e) => void pickVariant(e, card, v.id)}
              use:waveTooltip={card.installedRecord ? `Use ${v.name}` : `Install with ${v.name}`}
              class="variant-chip flex h-6 cursor-pointer items-center gap-1.5 rounded-full border px-2 text-[10.5px] font-semibold transition-colors disabled:cursor-default disabled:opacity-50 {on
                ? 'border-[var(--lw-accent)] text-[var(--lw-text-primary)]'
                : 'border-[var(--lw-divider)] text-[var(--lw-text-secondary)] hover:border-[var(--lw-outline)] hover:text-[var(--lw-text-primary)]'}"
            >
              {#if v.swatch}
                <span class="flex h-2.5 w-5 overflow-hidden rounded-full" aria-hidden="true">
                  {#each v.swatch as hex, i (i)}<span class="flex-1" style:background={hex}></span>{/each}
                </span>
              {/if}
              {v.name}
            </button>
          {/each}
        </div>
      {/if}

      {#if card.installedRecord?.error}
        <div class="mt-2 truncate text-[11px] text-[var(--lw-danger)]">
          {card.installedRecord.error}
        </div>
      {/if}

      <div class="mt-3 flex items-center justify-between gap-2 border-t border-[var(--lw-divider)] pt-2.5">
        <span class="rounded-[6px] bg-[var(--lw-wash)] px-2 py-0.5 font-mono text-[11px] text-[var(--lw-text-tertiary)]">
          v{card.version}
        </span>

        <div class="flex items-center gap-1.5">
          {#if card.installedRecord && !card.installedRecord.builtin && activeTab === 'installed'}
            <button
              type="button"
              onclick={(e) => {
                e.stopPropagation();
                void pluginManager.uninstallPlugin(card.id);
              }}
              use:waveTooltip={'Uninstall'}
              aria-label="Uninstall plugin"
              class="flex h-8 w-8 cursor-pointer items-center justify-center rounded-[8px] text-[var(--lw-text-tertiary)] transition-colors hover:bg-[var(--lw-wash-hover)] hover:text-[var(--lw-danger)]"
            >
              <WaveIcon name="trash" size={14} />
            </button>
          {/if}
          <Buttons
            variant={card.installedRecord?.enabled && !card.hasUpdate ? 'secondary' : 'primary'}
            size="sm"
            disabled={busyId === card.id || pluginManager.safeMode || pluginManager.allDisabled}
            onclick={(e) => void handleCardAction(e, card)}
          >
            {#if busyId === card.id}
              Working...
            {:else if card.hasUpdate}
              Update
            {:else if card.installedRecord}
              {card.installedRecord.enabled ? 'Disable' : 'Enable'}
            {:else}
              Install
            {/if}
          </Buttons>
        </div>
      </div>
    </div>
  </div>
{/snippet}

<div class="space-y-5">
  {#if pluginManager.safeMode}
    <div class="rounded-[12px] border border-[var(--lw-warn)]/40 bg-[var(--lw-warn)]/12 px-4 py-3 text-[12.5px] text-[var(--lw-warn)]">
      Started in <strong>--safe-mode</strong>. All plugins are temporarily suspended.
    </div>
  {:else if pluginManager.allDisabled}
    <!-- Without this, every Enable/Install button just looks greyed out for no visible reason. -->
    <div class="flex flex-wrap items-center justify-between gap-3 rounded-[12px] border border-[var(--lw-danger)]/35 bg-[var(--lw-danger)]/10 px-4 py-3">
      <div class="text-[12.5px] text-[var(--lw-text-primary)]">
        <strong>All plugins are turned off.</strong>
        <span class="text-[var(--lw-text-secondary)]">They stay installed, but nothing runs and Enable/Install are locked until you turn them back on.</span>
      </div>
      <Buttons variant="primary" size="sm" onclick={() => void pluginManager.setAllDisabled(false)}>Turn plugins back on</Buttons>
    </div>
  {/if}

  {#if pluginManager.conflicts.length > 0}
    <div class="space-y-2 rounded-[14px] border border-[var(--lw-warn)]/45 bg-[var(--lw-warn)]/12 px-4 py-3 text-[12.5px]">
      <div class="font-semibold text-[var(--lw-warn)]">
        Plugin conflicts auto-detected ({pluginManager.conflicts.length})
      </div>
      {#each pluginManager.conflicts as conflict (conflict.id)}
        <div class="flex flex-wrap items-center justify-between gap-2 text-[12px] text-[var(--lw-text-primary)]">
          <span>
            <strong>{conflict.pluginNames[0]}</strong> &amp; <strong>{conflict.pluginNames[1]}</strong> both override
            <code class="rounded bg-[var(--lw-wash)] px-1.5 py-0.5 text-[11px]">{conflict.detail}</code>
          </span>
          <div class="flex items-center gap-1.5">
            <Buttons variant="secondary" size="sm" onclick={() => void pluginManager.togglePlugin(conflict.pluginIds[1])}>
              Disable {conflict.pluginNames[1]}
            </Buttons>
          </div>
        </div>
      {/each}
    </div>
  {/if}

  <div class="flex flex-wrap items-center justify-between gap-3 rounded-[10px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface)] px-4 py-3">
    <div>
      <div class="text-[13.5px] font-semibold">
        Plugin Storefront ({activeCount} active)
      </div>
      <div class="text-[11.5px] text-[var(--lw-text-secondary)]">
        Active Stack: Theme {activeThemeCount}/1 · Palette {activePaletteCount}/1 · Snippets {activeSnippetCount} · Widgets {activeWidgetCount}
      </div>
    </div>

    <div class="flex flex-wrap items-center gap-4">
      {#if pluginManager.availableUpdates.length > 0}
        <Buttons
          variant="primary"
          size="sm"
          disabled={pluginManager.updatingAll}
          onclick={() => void pluginManager.updateAllPlugins(false)}
        >
          {pluginManager.updatingAll
            ? 'Updating...'
            : `Update All (${pluginManager.availableUpdates.length})`}
        </Buttons>
      {/if}

      <div class="flex items-center gap-2 text-[12px] text-[var(--lw-text-secondary)]">
        <span>Auto-update</span>
        <Switch
          checked={pluginManager.autoUpdatePlugins}
          label="Auto-update plugins"
          onchange={(checked) => pluginManager.setAutoUpdate(checked)}
        />
      </div>

      <div class="flex items-center gap-2 text-[12px] font-semibold text-[var(--lw-danger)]">
        <span>Disable All</span>
        <Switch
          checked={pluginManager.allDisabled}
          label="Disable all plugins"
          onchange={(checked) => void pluginManager.setAllDisabled(checked)}
        />
      </div>
    </div>
  </div>

  <div
    data-lw="plugin-store-header"
    class="space-y-3 rounded-[10px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface)] p-3.5"
  >
    <div class="flex flex-wrap items-center justify-between gap-2">
      <div class="flex flex-wrap items-center gap-1.5">
        <Buttons variant="chip" size="sm" active={activeTab === 'discover'} onclick={() => (activeTab = 'discover')}>
          Discover
        </Buttons>
        <Buttons variant="chip" size="sm" active={activeTab === 'palette'} onclick={() => (activeTab = 'palette')}>
          Palettes
        </Buttons>
        <Buttons variant="chip" size="sm" active={activeTab === 'theme'} onclick={() => (activeTab = 'theme')}>
          Themes
        </Buttons>
        <Buttons variant="chip" size="sm" active={activeTab === 'snippet'} onclick={() => (activeTab = 'snippet')}>
          Snippets
        </Buttons>
        <Buttons variant="chip" size="sm" active={activeTab === 'widget'} onclick={() => (activeTab = 'widget')}>
          Widgets
        </Buttons>
        <Buttons variant="chip" size="sm" active={activeTab === 'installed'} onclick={() => (activeTab = 'installed')}>
          Installed ({pluginManager.plugins.length})
        </Buttons>
        <Buttons variant="chip" size="sm" active={activeTab === 'active'} onclick={() => (activeTab = 'active')}>
          Active ({activeCount})
        </Buttons>
      </div>

      <div class="flex flex-wrap items-center gap-2">
        <Buttons
          variant="ghost"
          size="sm"
          disabled={pluginManager.marketplaceLoading}
          onclick={() => {
            // Give previews that failed earlier (e.g. a just-published file the CDN hadn't seen yet) another try.
            coverFallbackUsed = {};
            coverFailed = {};
            void pluginManager.fetchMarketplace();
          }}
          tooltip="Refresh registry"
        >
          <WaveIcon name="refresh" size={14} class={pluginManager.marketplaceLoading ? 'animate-spin' : ''} />
          Refresh
        </Buttons>
        <Buttons variant="secondary" size="sm" onclick={() => (localModalOpen = true)}>
          <WaveIcon name="folderOpen" size={14} />
          Install Local
        </Buttons>
        <Buttons variant="secondary" size="sm" onclick={() => (githubModalOpen = true)}>
          <WaveIcon name="plus" size={14} />
          Install from GitHub
        </Buttons>
      </div>
    </div>

    <div class="flex flex-wrap items-center justify-between gap-2.5">
      <div class="min-w-[220px] flex-1">
        <Input type="search" bind:value={search} placeholder="Search name, tags, or @github..." />
      </div>

      <Select
        label="Sort plugins"
        bind:value={sortOrder}
        options={[
          { value: 'featured', label: 'Sort: Top Ranked' },
          { value: 'recent', label: 'Recently Updated' },
          { value: 'stars', label: 'Most Starred' },
          { value: 'alpha', label: 'A–Z' },
        ]}
      />
    </div>
  </div>

  {#if pluginManager.marketplaceError}
    <div class="rounded-[12px] border border-[var(--lw-danger)]/35 bg-[var(--lw-danger)]/12 px-4 py-2.5 text-[12px] text-[var(--lw-danger)]">
      {pluginManager.marketplaceError}
    </div>
  {/if}

  {#if pluginManager.marketplaceLoading && visibleCards.length === 0}
    <div class="rounded-[10px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface)] py-12 text-center text-[13px] text-[var(--lw-text-secondary)]">
      Loading Clash-Projects/lastwave-plugins...
    </div>
  {:else if visibleCards.length === 0}
    <div class="rounded-[10px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface)] py-12 text-center text-[13px] text-[var(--lw-text-secondary)]">
      {#if activeTab === 'active' && !search.trim()}
        Nothing is active. Turn on a palette, theme, snippet or widget and it shows up here.
      {:else if activeTab !== 'installed' && activeTab !== 'active' && pluginManager.marketplace.length === 0 && !search.trim()}
        No plugins published in the registry yet. Install one from local disk or via GitHub URL above.
      {:else if activeTab === 'installed' && pluginManager.plugins.length === 0 && !search.trim()}
        No plugins installed yet.
      {:else}
        No matching plugins found.
      {/if}
    </div>
  {:else}
    <div class="grid gap-4" style="grid-template-columns: repeat(auto-fill, minmax(280px, 1fr));">
      {#each visibleCards as card (card.key)}
        {@render pluginCard(card, false)}
      {/each}
    </div>
  {/if}
</div>

<LocalInstallModal
  open={localModalOpen}
  onClose={() => (localModalOpen = false)}
  onInstalled={() => (activeTab = 'installed')}
/>

<GithubInstallModal
  open={githubModalOpen}
  onClose={() => (githubModalOpen = false)}
  onInstalled={() => (activeTab = 'installed')}
/>

<PluginDetailModal
  selection={detailSelection}
  onClose={() => (detailSelection = null)}
  onSelectTag={(tag) => {
    search = tag;
    if (activeTab === 'installed' || activeTab === 'active') activeTab = 'discover';
  }}
/>

<style>
  .plugin-type-badge {
    border-radius: 999px;
    border: 1px solid var(--lw-outline-soft);
    background: color-mix(in srgb, var(--lw-surface-raised) 85%, transparent);
    padding: 2px 8px;
    font-size: 10px;
    font-weight: 700;
    letter-spacing: 0.04em;
    text-transform: uppercase;
    color: var(--lw-text-secondary);
  }

  .badge-palette {
    border-color: color-mix(in srgb, #ec4899 36%, transparent);
    background: color-mix(in srgb, #ec4899 14%, var(--lw-surface-raised));
    color: color-mix(in srgb, #ec4899 72%, var(--lw-text-primary));
  }

  .badge-theme {
    border-color: color-mix(in srgb, #8b5cf6 36%, transparent);
    background: color-mix(in srgb, #8b5cf6 14%, var(--lw-surface-raised));
    color: color-mix(in srgb, #8b5cf6 72%, var(--lw-text-primary));
  }

  .badge-snippet {
    border-color: color-mix(in srgb, #06b6d4 36%, transparent);
    background: color-mix(in srgb, #06b6d4 14%, var(--lw-surface-raised));
    color: color-mix(in srgb, #06b6d4 72%, var(--lw-text-primary));
  }

  .badge-widget {
    border-color: color-mix(in srgb, #f59e0b 36%, transparent);
    background: color-mix(in srgb, #f59e0b 14%, var(--lw-surface-raised));
    color: color-mix(in srgb, #f59e0b 72%, var(--lw-text-primary));
  }
</style>
