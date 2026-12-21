<script lang="ts">
  import { router } from '$src/app/router.svelte';
  // Rarely visited pages load on first visit instead of at startup (smaller parse + heap).
  const once = <T,>(load: () => Promise<T>) => { let p: Promise<T> | undefined; return () => (p ??= load()); };
  const loadHistoryPage = once(() => import('$src/ui/collections/HistoryPage.svelte'));
  const loadJamPage = once(() => import('$src/ui/jam/JamPage.svelte'));
  const loadSupportPages = once(() => import('$src/ui/misc/SupportPages.svelte'));
  const loadPodcastsPage = once(() => import('$src/ui/podcasts/PodcastsPage.svelte'));
  const loadSettingsPage = once(() => import('$src/ui/settings/SettingsPage.svelte'));
  const loadStatsPage = once(() => import('$src/ui/stats/StatsPage.svelte'));
  const loadStorePage = once(() => import('$src/ui/store/StorePage.svelte'));
  import { windowState } from '$src/app/window.svelte';
  import OutputPathSheet from '$src/features/audio_output/OutputPathSheet.svelte';
  import EqualizerPanel from '$src/features/equalizer/EqualizerPanel.svelte';
  import { pluginManager } from '$src/lib/plugins/pluginManager.svelte';
  import { setThemeCssSuspended } from '$src/lib/plugins/themeLoader';
  import { uiSlots } from '$src/lib/plugins/uiSlots.svelte';
  import WidgetSandboxHost from '$src/lib/plugins/WidgetSandboxHost.svelte';
  import { playerStore } from '$src/state/player.svelte';
  import { settingsStore } from '$src/state/settings.svelte';
  import AlbumDetailPage from '$src/ui/collections/AlbumDetailPage.svelte';
  import AlbumsPage from '$src/ui/collections/AlbumsPage.svelte';
  import DownloadsPage from '$src/ui/collections/DownloadsPage.svelte';
  import ArtistDetailPage from '$src/ui/collections/ArtistDetailPage.svelte';
  import ArtistsPage from '$src/ui/collections/ArtistsPage.svelte';
  import GenreDetailPage from '$src/ui/collections/GenreDetailPage.svelte';
  import LikedPage from '$src/ui/collections/LikedPage.svelte';
  import PlaylistDetailPage from '$src/ui/collections/PlaylistDetailPage.svelte';
  import PlaylistsPage from '$src/ui/collections/PlaylistsPage.svelte';
  import SpotifyPlaylistDetailPage from '$src/ui/collections/SpotifyPlaylistDetailPage.svelte';
  import YtPlaylistDetailPage from '$src/ui/collections/YtPlaylistDetailPage.svelte';
  import YtShelfPage from '$src/ui/collections/YtShelfPage.svelte';
  import DeleteLocalFilesDialog from '$src/ui/components/DeleteLocalFilesDialog.svelte';
  import ContextMenu from '$src/ui/components/ContextMenu.svelte';
  import GlassStage from '$src/ui/components/GlassStage.svelte';
  import InfobarHost from '$src/ui/components/InfobarHost.svelte';
  import GenresPage from '$src/ui/genres/GenresPage.svelte';
  import HomePage from '$src/ui/home/HomePage.svelte';
  import LibraryPage from '$src/ui/library/LibraryPage.svelte';
  import MiniPlayer from '$src/ui/mini_player/MiniPlayer.svelte';
  import SideRail from '$src/ui/navigation/SideRail.svelte';
  import NowPlayingPage from '$src/ui/now_playing/NowPlayingPage.svelte';
  import { immersiveState } from '$src/ui/now_playing/immersive.svelte';
  import PlayerDock from '$src/ui/player_dock/PlayerDock.svelte';
  import QueuePanel from '$src/ui/queue/QueuePanel.svelte';
  import MoodPage from '$src/ui/moods/MoodPage.svelte';
  import SearchPage from '$src/ui/search/SearchPage.svelte';
  import UpdateDialog from '$src/ui/updates/UpdateDialog.svelte';
  import { waveSmoothScroll } from '$src/ui/theme/smoothScroll';
  import BranchSwitcher from './BranchSwitcher.svelte';
  import CommandPalette from './CommandPalette.svelte';
  import CustomAppHost from './CustomAppHost.svelte';
  import TitleBar from './TitleBar.svelte';
  import WaveResizeArea from './WaveResizeArea.svelte';
  import { WaveDensity, WaveMotion } from '$src/ui/theme/tokens';
  import { waveSlide } from '$src/ui/theme/motion';

  let customApp = $derived(uiSlots.customAppRoutes.find((a) => a.route === router.path) ?? null);
  let isNowPlaying = $derived(router.path === '/now-playing');
  let isSettings = $derived(router.matches('/settings'));
  let isImmersive = $derived(isNowPlaying && immersiveState.isImmersive);
  let pluginThemeActive = $derived(
    !pluginManager.safeMode && !pluginManager.allDisabled && Boolean(pluginManager.activeThemeId)
  );
  // Apple-style ambient is a dark stage; in glass mode it spans the window, so the clear rail,
  // title bar and dock take the dark ink too (light themes would put dark text on it).
  let darkStage = $derived(
    isNowPlaying &&
      settingsStore.glassmorphism &&
      !settingsStore.performanceMode &&
      Boolean(playerStore.currentTrack) &&
      ['apple', 'aurora', 'mesh'].includes(settingsStore.ambientStyle)
  );
  let floatDock = $derived(
    !pluginThemeActive && !settingsStore.performanceMode && settingsStore.glassmorphism && !isImmersive
  );
  let hasOpenedMiniPlayer = $state(false);
  let keepHome = $state(false);
  let keepLibrary = $state(false);
  let lastBranchRoute = $state('/home');
  let showPersistentNowPlaying = $derived(isNowPlaying && !uiSlots.nowPlayingOverride);
  let showWarmHome = $derived(
    !showPersistentNowPlaying &&
      !customApp &&
      (router.path === '/home' ||
        (!router.matches('/search') &&
          !router.matches('/mood') &&
          router.path !== '/genres' &&
          !router.matches('/genre') &&
          router.path !== '/podcasts' &&
          router.path !== '/library' &&
          router.path !== '/playlists' &&
          !router.matches('/playlist') &&
          !router.matches('/yt-playlist') &&
          !router.matches('/spotify-playlist') &&
          router.path !== '/yt-shelf' &&
          router.path !== '/liked' &&
          router.path !== '/yt-liked' &&
          router.path !== '/albums' &&
          !router.matches('/album') &&
          router.path !== '/artists' &&
          !router.matches('/artist') &&
          router.path !== '/downloads' &&
          router.path !== '/history' &&
          router.path !== '/jam' &&
          router.path !== '/store' &&
          router.path !== '/stats' &&
          !router.matches('/settings') &&
          router.path !== '/support' &&
          router.path !== '/now-playing'))
  );
  let showWarmLibrary = $derived(!showPersistentNowPlaying && !customApp && router.path === '/library');
  let branchRouteKey = $derived(
    showPersistentNowPlaying
      ? lastBranchRoute
      : isSettings
        ? '/settings'
        : router.matches('/search')
          ? '/search'
          : router.path
  );
  let openPanels = $derived(
    windowState.activeRightPanel === 'none' ? [] : [windowState.activeRightPanel]
  );

  $effect(() => {
    if (windowState.isMiniPlayer) hasOpenedMiniPlayer = true;
  });

  $effect.pre(() => {
    if (showWarmHome) keepHome = true;
    if (showWarmLibrary) keepLibrary = true;
    if (!isNowPlaying) {
      lastBranchRoute = router.path;
    }
  });

  // Auto-update (Flutter `_checkUpdatesOnLaunch`): a quiet check 3s after launch, once the first
  // screen has rendered; the dialog opens only for a release not marked "Don't show again".
  $effect(() => {
    const t = setTimeout(() => void windowState.checkForUpdate(true), 3000);
    return () => clearTimeout(t);
  });

  // Mini player keeps the app's own look unless the user lets the theme style it: the
  // theme's sizes/colours otherwise squeeze and recolour it. `data-lw-mini-themed` tells
  // theme code whether it may draw its own mini player.
  $effect(() => {
    const themed = settingsStore.miniPlayerThemed;
    setThemeCssSuspended(windowState.isMiniPlayer && !themed);
    document.documentElement.dataset.lwMiniThemed = String(themed);
  });

  function onShellContextMenu(e: MouseEvent) {
    if (e.defaultPrevented) return;
    const target = e.target as HTMLElement | null;
    if (
      target?.closest(
        'input, textarea, [contenteditable="true"], [data-allow-native-menu="true"]'
      )
    ) {
      return;
    }
    e.preventDefault();
  }
</script>

<svelte:window oncontextmenu={onShellContextMenu} />

<GlassStage />

{#if windowState.isMiniPlayer}
  <MiniPlayer />
{:else}
  <WaveResizeArea>
    <div
      data-lw="app-shell"
      class="flex h-full w-full flex-col bg-[var(--lw-bg)] text-[var(--lw-text-primary)]"
      class:lw-route-enter={hasOpenedMiniPlayer}
      class:lw-dark-stage={darkStage}
      style:--lw-shell-rail-width="{windowState.railExpanded ? WaveDensity.railExpanded : WaveDensity.railCollapsed}px"
    >
      {#if !isImmersive}
        {#if uiSlots.titleBarOverride}
          <div data-lw="title-bar" class="h-[var(--lw-titlebar-h,44px)] w-full flex-none">
            <CustomAppHost app={uiSlots.titleBarOverride} />
          </div>
        {:else}
          <TitleBar />
        {/if}
      {/if}

      <div
        class="relative flex min-h-0 flex-1 overflow-hidden"
        style:--lw-rail-dock-gap={floatDock ? 'var(--lw-dock-h, 68px)' : '0px'}
      >
        <!-- SideRail stays visible on Now Playing unless full-screen immersive (matches app_shell.dart) -->
        {#if !isImmersive}
          {#if uiSlots.sideRailOverride}
            <div data-lw="sidebar" class="h-full flex-none">
              <CustomAppHost app={uiSlots.sideRailOverride} />
            </div>
          {:else}
            <SideRail />
          {/if}
        {/if}

        <main data-lw="main-stage" class="relative min-w-0 flex-1 overflow-hidden">
          {#if keepHome}
            <div
              use:waveSmoothScroll={{ axis: 'y' }}
              class="lw-scroll h-full w-full"
              class:hidden={!showWarmHome}
              hidden={!showWarmHome}
              inert={!showWarmHome}
              style:padding-bottom={floatDock ? 'var(--lw-dock-h, 68px)' : undefined}
            >
              <HomePage />
            </div>
          {/if}

          {#if keepLibrary}
            <div
              class="h-full w-full overflow-hidden"
              class:hidden={!showWarmLibrary}
              hidden={!showWarmLibrary}
              inert={!showWarmLibrary}
              style:padding-bottom={floatDock ? 'var(--lw-dock-h, 68px)' : undefined}
            >
              <LibraryPage />
            </div>
          {/if}

          <div
            class="h-full w-full"
            class:hidden={showPersistentNowPlaying || showWarmHome || showWarmLibrary}
            hidden={showPersistentNowPlaying || showWarmHome || showWarmLibrary}
            inert={showPersistentNowPlaying || showWarmHome || showWarmLibrary}
          >
            <BranchSwitcher
              routeKey={branchRouteKey}
              hasDockSpacer={floatDock}
              fillHeight={isSettings || (isNowPlaying && Boolean(uiSlots.nowPlayingOverride))}
              enterAnimation={isNowPlaying ? 'player' : 'route'}
            >
              {#if customApp}
                <CustomAppHost app={customApp} />
              {:else if router.path === '/now-playing'}
                {#if uiSlots.nowPlayingOverride}
                  <CustomAppHost app={uiSlots.nowPlayingOverride} />
                {/if}
              {:else if router.matches('/search')}
              <SearchPage initialQuery={decodeURIComponent(router.segment(1))} />
            {:else if router.matches('/mood')}
              <MoodPage
                index={Number(router.segment(1)) || 0}
                browseId={decodeURIComponent(router.segment(2))}
                params={decodeURIComponent(router.segment(3))}
                title={decodeURIComponent(router.segment(4))}
              />
            {:else if router.path === '/genres'}
              <GenresPage />
            {:else if router.matches('/genre')}
              <GenreDetailPage genreId={router.segment(1)} />
            {:else if router.path === '/podcasts'}
              {#await loadPodcastsPage() then { default: PodcastsPage }}<PodcastsPage />{/await}
            {:else if router.path === '/library'}
              <!-- Warm-cached above -->
            {:else if router.path === '/playlists'}
              <PlaylistsPage />
            {:else if router.matches('/playlist')}
              <PlaylistDetailPage playlistId={router.segment(1)} />
            {:else if router.matches('/yt-playlist')}
              <YtPlaylistDetailPage playlistId={router.segment(1)} />
            {:else if router.matches('/spotify-playlist')}
              <SpotifyPlaylistDetailPage playlistId={router.segment(1)} />
            {:else if router.path === '/yt-shelf'}
              <YtShelfPage />
            {:else if router.path === '/liked'}
              <LikedPage source="local" />
            {:else if router.path === '/yt-liked'}
              <LikedPage source="youtube" />
            {:else if router.path === '/albums'}
              <AlbumsPage />
            {:else if router.matches('/album')}
              <AlbumDetailPage albumId={router.segment(1)} />
            {:else if router.path === '/artists'}
              <ArtistsPage />
            {:else if router.matches('/artist')}
              <ArtistDetailPage artistId={router.segment(1)} showPopularTracks={router.segment(2) === 'popular-tracks'} />
            {:else if router.path === '/downloads'}
              <DownloadsPage />
            {:else if router.path === '/history'}
              {#await loadHistoryPage() then { default: HistoryPage }}<HistoryPage />{/await}
            {:else if router.path === '/jam'}
              {#await loadJamPage() then { default: JamPage }}<JamPage />{/await}
            {:else if router.path === '/store'}
              {#await loadStorePage() then { default: StorePage }}<StorePage />{/await}
            {:else if router.path === '/stats'}
              {#await loadStatsPage() then { default: StatsPage }}<StatsPage />{/await}
            {:else if router.matches('/settings')}
              {#await loadSettingsPage() then { default: SettingsPage }}<SettingsPage initialSection={router.segment(1) || 'general'} />{/await}
            {:else if router.path === '/support'}
              {#await loadSupportPages() then { default: SupportPages }}<SupportPages />{/await}
            {/if}
          </BranchSwitcher>
          </div>

          {#if showPersistentNowPlaying}
            <div
              class="absolute inset-0 z-10 overflow-hidden"
              style:padding-bottom={floatDock ? 'var(--lw-dock-h, 68px)' : undefined}
            >
              <NowPlayingPage active={showPersistentNowPlaying} />
            </div>
          {/if}

          <!-- Overlay drawers slide over content without squeezing main-stage width -->
          <div class="shell-panels" style:bottom={floatDock ? 'var(--lw-dock-h, 68px)' : '0'}>
            {#each openPanels as panel (panel)}
              <div class="shell-panel" transition:waveSlide={{ x: 360, opacity: 1, duration: WaveMotion.slowMs }}>
                {#if panel === 'queue'}
                  <QueuePanel />
                {:else if panel === 'eq'}
                  <EqualizerPanel />
                {:else if panel === 'output'}
                  <OutputPathSheet />
                {/if}
              </div>
            {/each}
          </div>

        </main>

        <!-- Glass: the dock spans the whole window over the page and rail (Flutter left:0/right:0);
             the rail stops above it. -->
        {#if floatDock}
          <div class="pointer-events-auto absolute inset-x-0 bottom-0 z-20">
            {#if uiSlots.playerBarOverride}
              <div data-lw="player-bar" class="relative z-20 h-[var(--lw-dock-h,68px)] w-full flex-none">
                <CustomAppHost app={uiSlots.playerBarOverride} />
              </div>
            {:else}
              <PlayerDock />
            {/if}
          </div>
        {/if}
      </div>

      {#if !floatDock && !isImmersive}
        {#if uiSlots.playerBarOverride}
          <div data-lw="player-bar" class="relative z-20 h-[var(--lw-dock-h,68px)] w-full flex-none">
            <CustomAppHost app={uiSlots.playerBarOverride} />
          </div>
        {:else}
          <PlayerDock />
        {/if}
      {/if}
    </div>
  </WaveResizeArea>
  <!-- Floating widgets sit outside the shell so its route transforms never re-anchor them. -->
  <WidgetSandboxHost />
{/if}

<CommandPalette />
<ContextMenu />
<DeleteLocalFilesDialog />
<InfobarHost />
<UpdateDialog />

<style>
  .shell-panels {
    position: absolute;
    top: 0;
    right: 0;
    z-index: 25;
    display: grid;
    grid-template-rows: minmax(0, 1fr);
    max-width: 100%;
    pointer-events: none;
  }

  .shell-panel {
    grid-area: 1 / 1;
    min-height: 0;
    height: 100%;
    pointer-events: auto;
  }

  .shell-panel :global(.lw-scroll) {
    overscroll-behavior: contain;
  }
</style>
