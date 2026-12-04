<script lang="ts">
  import { dismissDialogOnBackdrop, dismissFlyout } from '$src/app/accessibility';
  import { router } from '$src/app/router.svelte';
  import { t, tFmt } from '$src/core/l10n/appLocalizations.svelte';
  import { untrack } from 'svelte';
  import { windowState } from '$src/app/window.svelte';
  import { ipcInvoke, isTauriRuntime } from '$src/lib/ipc';
  import { libraryStore } from '$src/state/library.svelte';
  import { settingsStore } from '$src/state/settings.svelte';
  import type { SearchResult, Track } from '$src/state/types';
  import Artwork from '$src/ui/components/Artwork.svelte';
  import Buttons from '$src/ui/components/Buttons.svelte';
  import Input from '$src/ui/components/Input.svelte';
  import { contextMenu } from '$src/ui/components/contextMenuState.svelte';
  import { waveTooltip } from '$src/ui/components/tooltip';
  import { fetchSearchResults, openSearchResult, rememberSearchResults, searchMatches, searchResultDetails, type SearchResults } from '$src/ui/search/searchResults';
  import WaveHaze from '$src/ui/theme/WaveHaze.svelte';
  import BrandIcon from '$src/ui/theme/BrandIcon.svelte';
  import WaveIcon from '$src/ui/theme/WaveIcon.svelte';
  import { getCurrentWindow } from '@tauri-apps/api/window';
  import { openUrl } from '@tauri-apps/plugin-opener';
  import { detectHostPlatform } from '$src/features/audio_output/platformAudio';

  // macOS keeps native traffic lights (titleBarStyle Overlay, tauri.macos.conf.json):
  // clear their corner (they end around x=74) and skip our own trio.
  const isMac = detectHostPlatform() === 'macos';
  let shortcutMod = $derived(settingsStore.platform === 'macos' ? 'Cmd' : 'Ctrl');

  const appWindow = isTauriRuntime() ? getCurrentWindow() : null;

  // Windows 11 Snap Layouts: resting on maximize opens the flyout (the backend sends Win+Z),
  // after about the shell's own hover delay.
  let snapTimer: ReturnType<typeof setTimeout> | undefined;
  function armSnapLayouts() {
    clearTimeout(snapTimer);
    if (!appWindow || detectHostPlatform() !== 'windows') return;
    snapTimer = setTimeout(() => void ipcInvoke('window_show_snap_layouts').catch(() => {}), 450);
  }
  function disarmSnapLayouts() {
    clearTimeout(snapTimer);
  }
  const TELEGRAM_URL = 'https://t.me/clashprojects';
  const DISCORD_URL = 'https://discord.com/invite/TMCEPSUNk2';

  let searchQuery = $state('');
  let searchComposing = $state(false);
  let searchFocused = $state(false);
  let searchRoot = $state<HTMLDivElement>();
  let selectedKey = $state<string | null>(null);
  let menuOpen = $state(false);
  let profileMenuOpen = $state(false);
  let nameModalOpen = $state(false);
  let nameDraft = $state('');
  let nameDialogEl = $state<HTMLDialogElement | null>(null);
  let avatarFileInput: HTMLInputElement | undefined = $state();

  let remoteSearch = $state<{ query: string; results: SearchResults } | null>(null);
  const queryLru = new Map<string, SearchResults>();
  let pendingSearch: { query: string; promise: Promise<SearchResults> } | null = null;
  let submitRevision = 0;

  function requestSearch(query: string): Promise<SearchResults> {
    const cached = queryLru.get(query);
    if (cached) {
      queryLru.delete(query);
      queryLru.set(query, cached);
      remoteSearch = { query, results: cached };
      return Promise.resolve(cached);
    }
    if (pendingSearch?.query === query) return pendingSearch.promise;

    const promise = fetchSearchResults(query, { tracks: 6, albums: 4, artists: 5 }).then((results) => {
      if (queryLru.size >= 64) {
        const oldest = queryLru.keys().next().value;
        if (oldest !== undefined) queryLru.delete(oldest);
      }
      queryLru.set(query, results);
      if (pendingSearch?.promise === promise) {
        pendingSearch = null;
        if (searchQuery.trim() === query) {
          rememberSearchResults(results);
          remoteSearch = { query, results };
        }
      }
      return results;
    });
    pendingSearch = { query, promise };
    return promise;
  }

  // Keep the box showing the query of the results page (genre tiles and history open it too).
  $effect(() => {
    if (!router.matches('/search') || searchComposing) return;
    const routed = decodeURIComponent(router.segment(1));
    if (routed && routed !== untrack(() => searchQuery.trim())) searchQuery = routed;
  });

  $effect(() => {
    const query = searchQuery.trim();
    selectedKey = null;
    if (searchComposing || !query || !isTauriRuntime()) return;
    const timer = setTimeout(() => void requestSearch(query), 120);
    return () => clearTimeout(timer);
  });
  $effect(() => {
    if (!nameDialogEl) return;
    if (nameModalOpen && !nameDialogEl.open) nameDialogEl.showModal();
    else if (!nameModalOpen && nameDialogEl.open) nameDialogEl.close();
  });

  let displayName = $derived(
    settingsStore.displayName.trim() ||
      settingsStore.ytAccountName.trim() ||
      settingsStore.ytAccountEmail.trim()
  );
  let avatarSrc = $derived(
    settingsStore.profilePictureUrl.trim() || settingsStore.ytAccountAvatar.trim()
  );
  let initialLetter = $derived(displayName ? displayName[0].toUpperCase() : '');
  let showSearchSuggestions = $derived(
    searchFocused && Boolean(searchQuery.trim() || libraryStore.searchHistory.length)
  );

  interface SearchHit {
    key: string;
    kind: 'recent' | 'track' | 'album' | 'artist' | 'seeAll';
    label: string;
    sub: string;
    art?: string;
    track?: Track;
    onSelect: () => void;
  }

  let matches = $derived(searchMatches(
    searchQuery,
    remoteSearch?.query === searchQuery.trim() ? remoteSearch.results : undefined,
  ));

  function resultHit(result: SearchResult, query = ''): SearchHit {
    return {
      key: `${result.kind}:${result.item.id}`,
      kind: result.kind,
      ...searchResultDetails(result),
      track: result.kind === 'track' ? result.item : undefined,
      onSelect: () => {
        closeSearch();
        openSearchResult(result, query);
      },
    };
  }

  let searchHits = $derived.by<SearchHit[]>(() => {
    const query = searchQuery.trim();
    if (!query) {
      return libraryStore.searchHistory.slice(0, 4).map((item) => item.kind !== 'query' ? resultHit(item) : ({
        key: item.key,
        kind: 'recent',
        label: item.query,
        sub: t('searchRecentShort', 'Recent'),
        onSelect: () => {
          searchQuery = item.query;
          openSearch(item.query);
        },
      }));
    }

    const limits = { track: 2, album: 1, artist: 1 };
    const hits: SearchHit[] = [];
    for (const match of matches) {
      if (limits[match.kind] === 0) continue;
      limits[match.kind] -= 1;
      hits.push(resultHit(match, query));
    }
    hits.push({
      key: 'all',
      kind: 'seeAll',
      label: tFmt('searchSeeAllFor', { query }, `See all results for “${query}”`),
      sub: t('searchOpenPage', 'Open Search page'),
      onSelect: () => openSearch(query),
    });
    return hits;
  });

  function closeSearch() {
    submitRevision += 1;
    searchFocused = false;
    selectedKey = null;
  }

  function isInsideSearch(target: EventTarget | null): boolean {
    if (!(target instanceof Element)) return false;
    return Boolean(searchRoot?.contains(target) || (
      contextMenu.open && target.closest('[data-lw="context-menu"]')
    ));
  }

  function dismissSearchOutside(event: Event) {
    if (searchFocused && !isInsideSearch(event.target)) closeSearch();
  }

  function focusSearchButton(event: MouseEvent) {
    if (event.button !== 0) return;
    // WebKit on macOS doesn't focus clicked buttons. Keep focus inside search so
    // focusout doesn't make the dropdown inert before the click can select a result.
    event.preventDefault();
    (event.currentTarget as HTMLButtonElement).focus();
  }

  function openSearchTrackMenu(event: MouseEvent, track: Track) {
    submitRevision += 1;
    contextMenu.showForTrack(event, track);
  }

  function submitSearch(event: SubmitEvent) {
    event.preventDefault();
    if (searchComposing) return;
    const selected = searchFocused && searchHits.find((hit) => hit.key === selectedKey);
    if (selected) {
      selected.onSelect();
      return;
    }
    // Enter always shows the results page (like YouTube Music); it never jumps to an artist.
    const query = searchQuery.trim();
    if (query) void libraryStore.recordSearchQuery(query);
    openSearch(query);
  }

  function onSearchKeyDown(event: KeyboardEvent) {
    if (searchComposing || event.isComposing || event.keyCode === 229) return;
    if (event.key === 'Escape') {
      closeSearch();
      (event.currentTarget as HTMLInputElement).blur();
      return;
    }
    if (!['ArrowDown', 'ArrowUp'].includes(event.key) || searchHits.length === 0) return;
    event.preventDefault();
    searchFocused = true;
    const index = searchHits.findIndex((hit) => hit.key === selectedKey);
    const next = event.key === 'ArrowDown'
      ? Math.min(searchHits.length - 1, index + 1)
      : Math.max(-1, index - 1);
    selectedKey = searchHits[next]?.key ?? null;
  }

  function openSearch(query: string) {
    const trimmed = query.trim();
    closeSearch();
    router.navigate(trimmed ? `/search/${encodeURIComponent(trimmed)}` : '/search');
  }
  function openExternal(url: string) {
    openUrl(url);
  }

  function openNameEditor() {
    profileMenuOpen = false;
    nameDraft = settingsStore.displayName;
    nameModalOpen = true;
  }

  function saveDisplayName(value: string) {
    const clean = value.trim();
    settingsStore.displayName = clean;
    settingsStore.saveStringPref('lw_display_name', clean);
    nameModalOpen = false;
  }

  function removeProfilePicture() {
    profileMenuOpen = false;
    settingsStore.profilePicturePath = '';
    settingsStore.profilePictureUrl = '';
    settingsStore.saveStringPref('lw_profile_picture_path', '');
  }

  async function onPickAvatarFile(e: Event) {
    const input = e.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    input.value = '';
    profileMenuOpen = false;
    if (!file) return;

    const dataUrl = await new Promise<string>((resolve) => {
      const img = new Image();
      const objUrl = URL.createObjectURL(file);
      img.onload = () => {
        const size = 256;
        const canvas = document.createElement('canvas');
        canvas.width = size;
        canvas.height = size;
        const ctx = canvas.getContext('2d');
        if (ctx) {
          const minDim = Math.min(img.width, img.height);
          const sx = (img.width - minDim) / 2;
          const sy = (img.height - minDim) / 2;
          ctx.drawImage(img, sx, sy, minDim, minDim, 0, 0, size, size);
          resolve(canvas.toDataURL('image/jpeg', 0.88));
        } else {
          resolve('');
        }
        URL.revokeObjectURL(objUrl);
      };
      img.onerror = () => {
        URL.revokeObjectURL(objUrl);
        resolve('');
      };
      img.src = objUrl;
    });

    if (dataUrl) {
      settingsStore.profilePicturePath = dataUrl;
      settingsStore.profilePictureUrl = dataUrl;
      settingsStore.saveStringPref('lw_profile_picture_path', dataUrl);
    }
  }
</script>

<svelte:window onpointerdown={dismissSearchOutside} onfocusin={dismissSearchOutside} />

<WaveHaze
  level="l1"
  enableBlur={false}
  dataLw="title-bar"
  class="relative z-30 flex-none"
>
  <div class="title-bar" data-tauri-drag-region>
    <div class="flex items-center gap-0.5 pl-1.5" style:padding-left={isMac ? '84px' : undefined}>
      <button
        type="button"
        onclick={() => windowState.toggleRail()}
        use:waveTooltip={'Toggle navigation'}
        aria-label="Toggle navigation"
        aria-expanded={windowState.railExpanded}
        class="bar-btn"
      >
        <WaveIcon name="panelLeft" size={15} />
      </button>
      <button
        type="button"
        disabled={!router.canGoBack}
        onclick={() => router.back()}
        use:waveTooltip={'Back'}
        aria-label="Back"
        class="bar-btn"
      >
        <WaveIcon name="chevronLeft" size={15} />
      </button>
      <button
        type="button"
        disabled={!router.canGoForward}
        onclick={() => router.forward()}
        use:waveTooltip={'Forward'}
        aria-label="Forward"
        class="bar-btn"
      >
        <WaveIcon name="chevronRight" size={15} />
      </button>
    </div>

    <div
      bind:this={searchRoot}
      class="relative ml-2"
      style:width="round(nearest, clamp(140px, 28vw, 300px), var(--lw-px-step, 1px))"
      role="search"
      onfocusin={() => (searchFocused = true)}
      onfocusout={(event) => {
        if (!isInsideSearch(event.relatedTarget)) {
          closeSearch();
        }
      }}
    >
      <form onsubmit={submitSearch} class="relative flex items-center">
        <WaveIcon name="search" size={15} class="pointer-events-none absolute left-2 text-[var(--lw-text-tertiary)]" />
        <input
          type="search"
          data-lw="title-search"
          bind:value={searchQuery}
          oncompositionstart={() => (searchComposing = true)}
          oncompositionend={() => (searchComposing = false)}
          oninput={() => {
            submitRevision += 1;
            searchFocused = true;
          }}
          onkeydown={onSearchKeyDown}
          aria-label={t('searchBoxAria', 'Search songs, albums and artists')}
          placeholder={t('searchShort', 'Search')}
          class="lw-text-field title-search-input"
        />
        {#if searchQuery}
          <button
            type="button"
            onclick={() => (searchQuery = '')}
            aria-label={t('searchClear', 'Clear search')}
            class="absolute right-1 flex h-5 w-5 cursor-pointer items-center justify-center rounded text-[var(--lw-text-tertiary)] hover:text-[var(--lw-text-primary)]"
          >
            <WaveIcon name="close" size={10} />
          </button>
        {:else if !searchFocused}
          <span
            aria-hidden="true"
            class="pointer-events-none absolute right-2 text-[10px] font-medium tracking-[0.2px] text-[var(--lw-text-tertiary)]/70"
          >
            {shortcutMod} F
          </span>
        {/if}
      </form>

      <div
        data-open={showSearchSuggestions}
        inert={!showSearchSuggestions}
        class="lw-popover lw-flyout-surface absolute inset-x-0 top-full z-50 mt-1"
        style:--lw-popover-origin="top left"
      >
        {#each searchHits as hit (hit.key)}
          {@const track = hit.track}
          <div class="title-search-result-row" class:highlighted={selectedKey === hit.key}>
            <button
              type="button"
              data-search-result={hit.kind}
              onmousedown={focusSearchButton}
              onclick={hit.onSelect}
              oncontextmenu={(e) => track && openSearchTrackMenu(e, track)}
              class="flex min-w-0 flex-1 cursor-pointer items-center gap-2 rounded-[4px] px-1.5 py-1.5 text-left"
            >
              <span class="flex h-7 w-7 shrink-0 items-center justify-center">
                {#if hit.kind === 'recent'}
                  <WaveIcon name="history" size={15} class="text-[var(--lw-text-secondary)]" />
                {:else if hit.kind === 'seeAll'}
                  <WaveIcon name="search" size={15} class="text-[var(--lw-text-secondary)]" />
                {:else}
                  <Artwork src={hit.art} label={hit.label} size={28} radius={8} circle={hit.kind === 'artist'} />
                {/if}
              </span>
              <span class="min-w-0 flex-1">
                <span class="block truncate text-[13px] leading-tight font-semibold text-[var(--lw-text-primary)]">{hit.label}</span>
                <span class="mt-0.5 block truncate text-[11.5px] leading-tight text-[var(--lw-text-secondary)]">{hit.sub}</span>
              </span>
            </button>
            {#if track}
              <button
                type="button"
                aria-label={`Options for ${track.title}`}
                aria-haspopup="menu"
                use:waveTooltip={'Track options'}
                onmousedown={focusSearchButton}
                onclick={(e) => openSearchTrackMenu(e, track)}
                oncontextmenu={(e) => openSearchTrackMenu(e, track)}
                class="bar-btn title-search-result-options"
              >
                <WaveIcon name="more" size={14} />
              </button>
            {/if}
          </div>
        {/each}
      </div>
    </div>

    <button
      type="button"
      onclick={() => (windowState.commandPaletteOpen = true)}
      use:waveTooltip={`Commands (${shortcutMod}+K)`}
      aria-label={`Commands (${shortcutMod}+K)`}
      class="bar-btn command-trigger ml-1 hidden sm:flex"
    >
      <WaveIcon name="command" size={15} />
    </button>

    <div
      class="h-full min-w-4 flex-1"
      role="presentation"
      data-tauri-drag-region
      ondblclick={() => void appWindow?.toggleMaximize()}
    ></div>

    <div class="flex items-center gap-1">
      <button
        type="button"
        onclick={() => openExternal(TELEGRAM_URL)}
        use:waveTooltip={'Telegram community'}
        aria-label="Telegram community"
        class="bar-btn"
      >
        <BrandIcon name="telegram" size={15} />
      </button>
      <button
        type="button"
        onclick={() => openExternal(DISCORD_URL)}
        use:waveTooltip={'Discord server'}
        aria-label="Discord server"
        class="bar-btn"
      >
        <BrandIcon name="discord" size={15} />
      </button>

      <input
        bind:this={avatarFileInput}
        type="file"
        accept="image/*"
        class="hidden"
        onchange={(e) => void onPickAvatarFile(e)}
      />

      <div class="relative mx-0.5" use:dismissFlyout={{ open: profileMenuOpen, close: () => (profileMenuOpen = false) }}>
        <button
          type="button"
          onclick={() => (profileMenuOpen = !profileMenuOpen)}
          use:waveTooltip={displayName || (settingsStore.ytConnected ? 'YouTube Music connected' : 'YouTube & profile')}
          aria-label={displayName ? `Profile, ${displayName}` : 'YouTube & profile'}
          aria-expanded={profileMenuOpen}
          class="lw-press flex h-[32px] w-[32px] cursor-pointer items-center justify-center rounded-full p-[2px] hover:bg-[var(--lw-wash-hover)]"
        >
          <span class="flex h-[26px] w-[26px] items-center justify-center overflow-hidden rounded-full border border-[var(--lw-divider)] bg-[var(--lw-surface-raised)] text-[11px] font-semibold text-[var(--lw-text-primary)]">
            {#if avatarSrc}
              <img src={avatarSrc} alt="" class="h-full w-full object-cover" />
            {:else if initialLetter}
              {initialLetter}
            {:else}
              <WaveIcon name="contact" size={13} class="text-[var(--lw-text-secondary)]" />
            {/if}
          </span>
        </button>

        <div
          data-open={profileMenuOpen}
          inert={!profileMenuOpen}
          class="lw-popover lw-flyout-surface absolute top-9 right-0 z-50 w-[248px]"
        >
          <button
            type="button"
            onclick={openNameEditor}
            class="lw-menu-row"
          >
            <WaveIcon name="edit" size={15} class="text-[var(--lw-text-secondary)]" />
            <span class="min-w-0 flex-1 truncate">{settingsStore.displayName.trim() ? `Name: ${settingsStore.displayName.trim()}` : 'Set your name…'}</span>
          </button>
          <button
            type="button"
            onclick={() => avatarFileInput?.click()}
            class="lw-menu-row"
          >
            <WaveIcon name="photo" size={15} class="text-[var(--lw-text-secondary)]" />
            <span class="min-w-0 flex-1 truncate">{settingsStore.profilePictureUrl ? 'Change local picture…' : 'Choose local picture…'}</span>
          </button>
          {#if settingsStore.profilePictureUrl}
            <button
              type="button"
              onclick={removeProfilePicture}
              class="lw-menu-row"
            >
              <WaveIcon name="trash" size={15} class="text-[var(--lw-text-secondary)]" />
              <span class="min-w-0 flex-1 truncate">Remove local picture</span>
            </button>
          {/if}
          <div class="lw-menu-sep"></div>
          <button
            type="button"
            onclick={() => {
              profileMenuOpen = false;
              router.navigate('/settings/integrations');
            }}
            class="lw-menu-row"
          >
            <WaveIcon name="video" size={15} class="text-[var(--lw-text-secondary)]" />
            <span class="min-w-0 flex-1 truncate">
              {settingsStore.ytConnected
                ? settingsStore.ytAccountName
                  ? `YouTube: ${settingsStore.ytAccountName}`
                  : 'YouTube Music connected'
                : 'Connect YouTube Music'}
            </span>
          </button>
        </div>
      </div>

      <div class="relative" use:dismissFlyout={{ open: menuOpen, close: () => (menuOpen = false) }}>
        <button
          type="button"
          onclick={() => (menuOpen = !menuOpen)}
          use:waveTooltip={'Menu'}
          aria-label="Menu"
          aria-expanded={menuOpen}
          aria-controls="lw-app-menu"
          class="bar-btn"
        >
          <WaveIcon name="more" size={15} />
        </button>
        <div
          id="lw-app-menu"
          data-open={menuOpen}
          inert={!menuOpen}
          class="lw-popover lw-flyout-surface absolute top-9 right-0 z-50 w-[216px]"
        >
          <button
            type="button"
            onclick={() => {
              menuOpen = false;
              router.navigate('/search');
            }}
            class="lw-menu-row"
          >
            <WaveIcon name="search" size={15} />
            <span class="min-w-0 flex-1 truncate">Search</span>
            <span class="lw-menu-hint">{shortcutMod}+K</span>
          </button>
          <div class="lw-menu-sep"></div>
          <button
            type="button"
            onclick={() => {
              menuOpen = false;
              router.navigate('/history');
            }}
            class="lw-menu-row"
          >
            <WaveIcon name="history" size={15} />
            <span class="min-w-0 flex-1 truncate">History</span>
          </button>
          <button
            type="button"
            onclick={() => {
              menuOpen = false;
              router.navigate('/store');
            }}
            class="lw-menu-row"
          >
            <WaveIcon name="plugin" size={15} />
            <span class="min-w-0 flex-1 truncate">Plugins &amp; Themes</span>
          </button>
          <div class="lw-menu-sep"></div>
          <button
            type="button"
            onclick={() => {
              menuOpen = false;
              router.navigate('/settings');
            }}
            class="lw-menu-row"
          >
            <WaveIcon name="settings" size={15} />
            <span class="min-w-0 flex-1 truncate">Settings</span>
          </button>
        </div>
      </div>

      {#if appWindow && !isMac}
        <div class="flex h-full items-center pl-0.5">
          <button
            type="button"
            onclick={() => appWindow.minimize()}
            use:waveTooltip={'Minimize'}
            aria-label="Minimize"
            class="win-btn"
          >
            <WaveIcon name="chromeMinimize" size={12} />
          </button>
          <button
            type="button"
            onclick={() => {
              disarmSnapLayouts();
              void appWindow.toggleMaximize();
            }}
            onpointerenter={armSnapLayouts}
            onpointerleave={disarmSnapLayouts}
            use:waveTooltip={windowState.isMaximized ? 'Restore' : 'Maximize'}
            aria-label={windowState.isMaximized ? 'Restore' : 'Maximize'}
            class="win-btn"
          >
            <WaveIcon name={windowState.isMaximized ? 'chromeRestore' : 'chromeMaximize'} size={12} />
          </button>
          <button
            type="button"
            onclick={() => appWindow.close()}
            use:waveTooltip={'Close'}
            aria-label="Close"
            class="win-btn danger"
          >
            <WaveIcon name="close" size={12} />
          </button>
        </div>
      {/if}
    </div>
  </div>
</WaveHaze>

<dialog
  bind:this={nameDialogEl}
  use:dismissDialogOnBackdrop={() => (nameModalOpen = false)}
  onclose={() => (nameModalOpen = false)}
  closedby="any"
  aria-labelledby="lw-name-dialog-title"
  class="w-full max-w-[380px]"
>
  <form
    onsubmit={(e) => {
      e.preventDefault();
      saveDisplayName(nameDraft);
    }}
    class="space-y-4 p-5"
  >
    <h1 id="lw-name-dialog-title" class="text-[16px] font-bold">Your name</h1>
    <Input
      bind:value={nameDraft}
      autofocus
      placeholder="e.g. Ajisth (leave empty to use YouTube)"
    />
    <div class="flex items-center justify-end gap-2">
      {#if settingsStore.displayName}
        <Buttons variant="ghost" size="sm" onclick={() => saveDisplayName('')}>Clear</Buttons>
      {/if}
      <Buttons variant="secondary" size="sm" onclick={() => (nameModalOpen = false)}>Cancel</Buttons>
      <Buttons variant="primary" size="sm" type="submit">Save</Buttons>
    </div>
  </form>
</dialog>

<style>
  .title-bar {
    display: flex;
    height: var(--lw-titlebar-h, 44px);
    align-items: center;
    box-shadow: inset 0 -1px 0 0 var(--lw-divider);
    background: var(--lw-rail-translucent);
  }

  .bar-btn {
    display: flex;
    width: 36px;
    height: 36px;
    flex: none;
    align-items: center;
    justify-content: center;
    border-radius: 10px;
    color: var(--lw-text-secondary);
    cursor: pointer;
    transition:
      background-color var(--lw-motion-fast) ease,
      color var(--lw-motion-fast) ease,
      opacity var(--lw-motion-fast) ease;
  }

  .bar-btn:disabled {
    cursor: default;
    opacity: 0.35;
  }

  .bar-btn:not(:disabled):hover {
    background: var(--lw-wash-hover);
    color: var(--lw-text-primary);
  }

  .bar-btn:not(:disabled):active {
    background: var(--lw-wash-pressed);
    opacity: 0.85;
  }

  .title-search-result-row {
    display: flex;
    align-items: center;
    gap: 2px;
    border-radius: 8px;
    transition: background-color var(--lw-motion-fast) var(--ease-wave);
  }

  .title-search-result-row:hover {
    background: var(--lw-wash-hover);
  }

  .title-search-result-row.highlighted {
    background: var(--lw-wash-pressed);
  }

  .bar-btn.title-search-result-options {
    width: 28px;
    height: 28px;
    margin-inline-end: 2px;
    border-radius: 6px;
  }

  /* Look comes from the shared .lw-text-field (app.css); only size lives here. */
  .title-search-input {
    width: 100%;
    height: 30px;
    padding: 0 28px 0 32px;
    border-radius: 8px;
    font-size: 13px;
  }

  .win-btn {
    display: flex;
    width: 44px;
    height: var(--lw-titlebar-h, 44px);
    align-items: center;
    justify-content: center;
    color: var(--lw-text-secondary);
    cursor: pointer;
    transition: background-color 110ms ease, color 110ms ease;
  }

  .win-btn:hover {
    background: var(--lw-wash-hover);
    color: var(--lw-text-primary);
  }

  .win-btn.danger:hover {
    background: var(--lw-danger);
    color: #fff;
  }
</style>
