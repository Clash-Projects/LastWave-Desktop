<script lang="ts">
  import { untrack } from 'svelte';
  import { onRowKey } from '$src/app/accessibility';
  import { router } from '$src/app/router.svelte';
  import { resolveUiLanguage, t, tFmt } from '$src/core/l10n/appLocalizations.svelte';
  import { isTauriRuntime } from '$src/lib/ipc';
  import { libraryStore } from '$src/state/library.svelte';
  import { playCountText } from '$src/state/songFacts';
  import type { Track } from '$src/state/types';
  import ArtistLine from '$src/ui/components/ArtistLine.svelte';
  import Artwork from '$src/ui/components/Artwork.svelte';
  import Buttons from '$src/ui/components/Buttons.svelte';
  import { contextMenu } from '$src/ui/components/contextMenuState.svelte';
  import DesktopTable from '$src/ui/components/DesktopTable.svelte';
  import ExplicitBadge from '$src/ui/components/ExplicitBadge.svelte';
  import Shelf from '$src/ui/components/Shelf.svelte';
  import States from '$src/ui/components/States.svelte';
  import { goArtist, goPlaylist } from '$src/ui/navigation/waveNav';
  import WaveIcon from '$src/ui/theme/WaveIcon.svelte';
  import MoodTile from '$src/ui/moods/MoodTile.svelte';
  import { clearMoodChipsCache, fetchMoodChips, moodPath, MOOD_TILE_COUNT, type MoodChip } from '$src/ui/moods/moods';
  import {
    fetchPlaylistResults,
    fetchSearchResults,
    fetchTopResult,
    fetchVideoResults,
    openSearchResult,
    peekPlaylistResults,
    peekSearchResults,
    peekTopResult,
    rememberSearchResults,
    searchMatches,
    searchResultDetails,
    topResultEntity,
    type PlaylistResult,
    type SearchResults,
    type TopResult,
  } from './searchResults';

  type Filter = 'all' | 'songs' | 'videos' | 'albums' | 'artists' | 'playlists';
  let filters = $derived<ReadonlyArray<{ id: Filter; label: string }>>([
    { id: 'all', label: t('searchFilterAll', 'All') },
    { id: 'songs', label: t('searchFilterSongs', 'Songs') },
    { id: 'videos', label: t('searchFilterVideos', 'Videos') },
    { id: 'albums', label: t('searchFilterAlbums', 'Albums') },
    { id: 'artists', label: t('searchFilterArtists', 'Artists') },
    { id: 'playlists', label: t('searchFilterPlaylists', 'Playlists') },
  ]);

  // The title-bar search box drives this page through the route (/search/<query>), like YT Music.
  let { initialQuery = '' }: { initialQuery?: string } = $props();
  let query = $derived(initialQuery);

  // The page's own search box; it follows the route so the title bar and recent searches stay in sync.
  let draft = $state('');
  let searchComposing = $state(false);
  let searchInput = $state<HTMLInputElement>();
  $effect(() => {
    if (!searchComposing) draft = query;
  });
  $effect(() => {
    searchInput?.focus();
  });

  function searchFor(text: string) {
    const t = text.trim();
    if (t) void libraryStore.recordSearchQuery(t);
    router.navigate(t ? `/search/${encodeURIComponent(t)}` : '/search');
  }
  let filter = $state<Filter>('all');
  let searchingVideos = $derived(filter === 'videos');

  // YT Music's own mood chips, each opening the page YT Music itself opens.
  let moods = $state<MoodChip[] | null>(null);
  let moodsLang = $state('');
  $effect(() => {
    const lang = resolveUiLanguage();
    if (moodsLang && moodsLang !== lang) {
      clearMoodChipsCache();
      moods = null;
    }
    moodsLang = lang;
    if (q || moods) return;
    void fetchMoodChips().then((chips) => (moods = chips));
  });

  interface RemoteResults {
    query: string;
    results: SearchResults;
    top: TopResult | null;
    playlists: PlaylistResult[];
  }
  // The last finished search stays on screen while a new one loads, so results never flash away.
  let remote = $state<RemoteResults | null>(null);
  let searching = $state(false);
  let failedQuery = $state('');
  let attempt = $state(0);

  let q = $derived(query.trim());

  $effect(() => {
    const trimmed = q;
    void attempt;
    if (!trimmed || searchingVideos || !isTauriRuntime()) {
      searching = false;
      return;
    }
    const limits = { tracks: 40, albums: 20, artists: 20 };
    const cached = peekSearchResults(trimmed, limits);
    let current = true;
    if (cached) {
      // Untracked: this reads the library it writes, which would re-run the effect.
      untrack(() => rememberSearchResults(cached));
      const cachedTop = peekTopResult(trimmed);
      const cachedPlaylists = peekPlaylistResults(trimmed, 20);
      remote = {
        query: trimmed,
        results: cached,
        top: cachedTop ?? null,
        playlists: cachedPlaylists ?? [],
      };
      searching = false;
      if (cachedTop === undefined || cachedPlaylists === undefined) {
        void Promise.all([
          cachedTop !== undefined ? Promise.resolve(cachedTop) : fetchTopResult(trimmed).catch(() => null),
          cachedPlaylists !== undefined ? Promise.resolve(cachedPlaylists) : fetchPlaylistResults(trimmed, 20).catch(() => []),
        ]).then(([top, playlists]) => {
          if (!current) return;
          remote = { query: trimmed, results: cached, top, playlists };
        });
      }
      return () => {
        current = false;
      };
    }
    searching = true;
    failedQuery = '';
    const timer = setTimeout(async () => {
      const next: RemoteResults = {
        query: trimmed,
        results: { tracks: [], albums: [], artists: [] },
        top: null,
        playlists: [],
      };
      // Each group shows as soon as it lands; the last search stays up until then.
      const show = (part: Partial<RemoteResults>) => {
        Object.assign(next, part);
        if (current) remote = { ...next };
      };
      const [main] = await Promise.allSettled([
        fetchSearchResults(trimmed, limits, (results) => show({ results })),
        fetchTopResult(trimmed).then((top) => top && show({ top })),
        fetchPlaylistResults(trimmed, 20).then((playlists) => playlists.length && show({ playlists })),
      ]);
      if (!current) return;
      if (main.status === 'fulfilled') {
        rememberSearchResults(main.value);
        show({ results: main.value });
      } else if (!next.top && !next.playlists.length) {
        remote = null;
        failedQuery = trimmed;
      }
      searching = false;
    }, 140);
    return () => {
      current = false;
      clearTimeout(timer);
    };
  });

  // Online results first; the local library fills in when offline or before the first response.
  let shown = $derived.by<RemoteResults>(() => {
    if (remote && (remote.query === q || searching)) return remote;
    const local = searchMatches(q);
    return {
      query: q,
      results: {
        tracks: local.flatMap((m) => (m.kind === 'track' ? [m.item] : [])),
        albums: local.flatMap((m) => (m.kind === 'album' ? [m.item] : [])),
        artists: local.flatMap((m) => (m.kind === 'artist' ? [m.item] : [])),
      },
      top: null,
      playlists: [],
    };
  });

  let tracks = $derived(shown.results.tracks);
  let albums = $derived(shown.results.albums);
  let artists = $derived(shown.results.artists);
  let playlists = $derived(shown.playlists);
  let top = $derived(shown.top);
  let topEntity = $derived(top ? topResultEntity(top, shown.results) : null);
  let stale = $derived(searching && shown.query !== q);
  let sectionEmpty = $derived(
    filter !== 'all' && filter !== 'videos' && { songs: tracks, albums, artists, playlists }[filter].length === 0
  );
  let empty = $derived(!top && tracks.length + albums.length + artists.length + playlists.length === 0);

  /** Songs beside the top result: skip the top song itself so nothing repeats. */
  let sideSongs = $derived(tracks.filter((t) => !(top?.videoId && t.videoId === top.videoId)).slice(0, 4));

  function openTop() {
    if (!top) return;
    if (top.kind === 'playlist') {
      goPlaylist(top.playlistId || top.browseId, 'youtube');
      return;
    }
    if (topEntity) openSearchResult(topEntity, q);
  }

  function playSong(track: Track, list?: Track[]) {
    openSearchResult({ kind: 'track', item: track }, q, list);
  }

  function formatDuration(sec: number) {
    if (!sec) return '';
    const m = Math.floor(sec / 60);
    return `${m}:${String(Math.floor(sec % 60)).padStart(2, '0')}`;
  }

  let topPrimaryLabel = $derived<Record<TopResult['kind'], string>>({
    artist: t('searchActionViewArtist', 'View artist'),
    album: t('searchActionOpenAlbum', 'Open album'),
    playlist: t('searchActionOpenPlaylist', 'Open playlist'),
    song: t('searchActionPlay', 'Play'),
    video: t('searchActionPlay', 'Play'),
  });
</script>

{#snippet searchFailure()}
  <States icon="search" title={t('searchFailed', "Couldn't search")} description={t('searchFailedDesc', 'YouTube Music did not answer. Check your connection and try again.')}>
    {#snippet action()}
      <Buttons variant="secondary" onclick={() => (attempt += 1)}>{t('searchRetry', 'Try again')}</Buttons>
    {/snippet}
  </States>
{/snippet}

{#snippet seeAll(target: Filter, count: number)}
  {#if count > 0}
    <button type="button" class="cursor-pointer text-[12px] font-semibold text-[var(--lw-text-secondary)] hover:text-[var(--lw-text-primary)]" onclick={() => (filter = target)}>
      {t('searchShowAll', 'Show all')}
    </button>
  {/if}
{/snippet}

{#snippet albumGrid(limit: number)}
  <div class="result-grid">
    {#each albums.slice(0, limit) as album (album.id)}
      <button type="button" onclick={() => openSearchResult({ kind: 'album', item: album }, q)} oncontextmenu={(e) => contextMenu.showForAlbum(e, album)} class="cursor-pointer rounded-[12px] p-1.5 text-left transition-colors hover:bg-[var(--lw-wash-hover)]">
        <Artwork src={album.artworkUrl} label={album.title} artist={album.artist} kind="album" radius={10} class="aspect-square w-full" />
        <div class="mt-2 truncate text-[13px] font-semibold">{album.title}</div>
        <div class="truncate text-[11.5px] text-[var(--lw-text-secondary)]">{album.artist || t('searchBadgeAlbum', 'Album')}</div>
      </button>
    {/each}
  </div>
{/snippet}

{#snippet artistGrid(limit: number)}
  <div class="result-grid">
    {#each artists.slice(0, limit) as artist (artist.id)}
      <button type="button" onclick={() => openSearchResult({ kind: 'artist', item: artist }, q)} class="cursor-pointer rounded-[12px] p-2 text-center transition-colors hover:bg-[var(--lw-wash-hover)]">
        <Artwork src={artist.artworkUrl} label={artist.name} kind="artist" circle class="mx-auto aspect-square w-full max-w-[150px]" />
        <div class="mt-2 truncate text-[13px] font-semibold">{artist.name}</div>
        <div class="truncate text-[11.5px] text-[var(--lw-text-secondary)]">{artist.monthlyListeners || t('searchBadgeArtist', 'Artist')}</div>
      </button>
    {/each}
  </div>
{/snippet}

{#snippet playlistGrid(limit: number)}
  <div class="result-grid">
    {#each playlists.slice(0, limit) as pl (pl.id)}
      <button type="button" onclick={() => goPlaylist(pl.id, 'youtube')} class="cursor-pointer rounded-[12px] p-1.5 text-left transition-colors hover:bg-[var(--lw-wash-hover)]">
        <Artwork src={pl.artworkUrl} label={pl.title} kind="album" radius={10} class="aspect-square w-full" />
        <div class="mt-2 truncate text-[13px] font-semibold">{pl.title}</div>
        <div class="truncate text-[11.5px] text-[var(--lw-text-secondary)]">{[pl.author, pl.trackCountText].filter(Boolean).join(' • ') || t('searchBadgePlaylist', 'Playlist')}</div>
      </button>
    {/each}
  </div>
{/snippet}

<div class="w-full space-y-6 px-6 py-6 pb-12 md:px-8">
  {#if !q}
    <h1 class="text-[22px] font-bold tracking-[-0.4px] leading-tight">{t('searchTitle', 'Search')}</h1>
  {/if}
  <form class="page-search" role="search" onsubmit={(e) => { e.preventDefault(); if (!searchComposing) searchFor(draft); }}>
    <WaveIcon name="search" size={18} />
    <input
      bind:this={searchInput}
      bind:value={draft}
      type="search"
      placeholder={t('searchPlaceholder', 'Search songs, videos, albums, artists, playlists')}
      aria-label={t('searchShort', 'Search')}
      enterkeyhint="search"
      oncompositionstart={() => (searchComposing = true)}
      oncompositionend={() => (searchComposing = false)}
    />
    {#if draft}
      <button type="button" class="page-search-clear" aria-label={t('searchClear', 'Clear search')} onclick={() => ((draft = ''), searchFor(''), searchInput?.focus())}>
        <WaveIcon name="close" size={13} />
      </button>
    {/if}
  </form>
  {#if q}
    <div class="flex flex-wrap items-center gap-1.5" role="tablist" aria-label={t('searchResultTypeLabel', 'Result type')}>
      {#each filters as f (f.id)}
        <Buttons variant="chip" size="sm" active={filter === f.id} onclick={() => (filter = f.id)}>{f.label}</Buttons>
      {/each}
      {#if searching}
        <span class="ml-2 flex items-center gap-1.5 text-[12px] text-[var(--lw-text-tertiary)]" role="status">
          <WaveIcon name="refresh" size={13} class="animate-spin" /> {t('searchSearching', 'Searching')}
        </span>
      {/if}
    </div>
  {/if}

  {#if !q}
    {#if libraryStore.searchHistory.length > 0}
      <Shelf title={t('searchRecent', 'Recent searches')} actionLabel={t('searchClearHistory', 'Clear')} onAction={() => libraryStore.clearSearchHistory()}>
        <ul aria-label={t('searchRecent', 'Recent searches')} class="recent-search-grid">
          {#each libraryStore.searchHistory as entry (entry.key)}
            {@const detail = entry.kind === 'query' ? { label: entry.query, sub: t('searchShort', 'Search'), art: '' } : searchResultDetails(entry)}
            <li class="recent-search-row">
              <button
                type="button"
                class="recent-search-open"
                title={detail.label}
                onclick={() => (entry.kind === 'query' ? searchFor(entry.query) : openSearchResult(entry))}
              >
                {#if entry.kind === 'query'}
                  <span class="recent-search-query-icon"><WaveIcon name="history" size={17} /></span>
                {:else}
                  <Artwork src={detail.art} label={detail.label} kind={entry.kind} size={36} radius={6} circle={entry.kind === 'artist'} upgrade={false} />
                {/if}
                <span class="min-w-0">
                  <span class="block truncate text-[13px] font-semibold text-[var(--lw-text-primary)]">{detail.label}</span>
                  <span class="block truncate text-[11.5px] text-[var(--lw-text-secondary)]">{detail.sub}</span>
                </span>
              </button>
              <button
                type="button"
                aria-label={tFmt('searchRemoveRecent', { label: detail.label }, `Remove ${detail.label} from recent searches`)}
                onclick={() => libraryStore.removeSearchHistory(entry)}
                class="recent-search-remove"
              >
                <WaveIcon name="close" size={12} />
              </button>
            </li>
          {/each}
        </ul>
      </Shelf>
    {/if}

    {#if moods === null || moods.length}
      <Shelf title={t('searchMoodsMoments', 'Moods & moments')}>
        <div class="mood-grid">
          {#if moods === null}
            {#each Array(MOOD_TILE_COUNT) as _, i (i)}<div class="lw-skeleton mood-skeleton"></div>{/each}
          {:else}
            {#each moods as chip, i (chip.params)}
              <MoodTile {chip} index={i} onclick={() => router.navigate(moodPath(chip, i))} />
            {/each}
          {/if}
        </div>
      </Shelf>
    {/if}
  {:else if searchingVideos}
    {#key attempt}
      {#await fetchVideoResults(q, 40)}
        <div class="space-y-2" role="status" aria-label={tFmt('searchSearchingFor', { query: q }, `Searching for ${q}`)}>
          {#each Array(4) as _, i (i)}<div class="lw-skeleton h-[52px] rounded-[10px]"></div>{/each}
        </div>
      {:then videos}
        {#if videos.length}
          <DesktopTable tracks={videos} showAlbum={false} onPlay={playSong} />
        {:else}
          <States icon="search" title={t('searchNoVideos', 'No videos')} description={tFmt('searchNoVideosDesc', { query: q }, `No videos match “${q}”.`)} />
        {/if}
      {:catch}
        {@render searchFailure()}
      {/await}
    {/key}
  {:else if searching && (empty || sectionEmpty)}
    <div class="grid gap-5 lg:grid-cols-[minmax(0,420px)_1fr]" role="status" aria-label={tFmt('searchSearchingFor', { query: q }, `Searching for ${q}`)}>
      <div class="lw-skeleton h-[200px] rounded-[16px]"></div>
      <div class="space-y-2">
        {#each Array(4) as _, i (i)}<div class="lw-skeleton h-[52px] rounded-[10px]"></div>{/each}
      </div>
    </div>
  {:else if empty && failedQuery === q}
    {@render searchFailure()}
  {:else if empty}
    <States icon="search" title={t('searchNoResults', 'No results')} description={tFmt('searchNoResultsDesc', { query: q }, `Nothing found for “${q}”. Check the spelling or try fewer words.`)} />
  {:else}
    <div class="space-y-7 transition-opacity" class:opacity-60={stale}>
      {#if filter === 'all'}
        {#if top || sideSongs.length}
          <div class="grid gap-5 lg:grid-cols-[minmax(0,440px)_1fr]">
            {#if top}
              <section aria-label={t('searchTopResult', 'Top result')}>
                <h2 class="mb-2.5 text-[15px] font-bold">{t('searchTopResult', 'Top result')}</h2>
                <div
                  role="button"
                  tabindex="0"
                  class="top-card group"
                  onclick={openTop}
                  onkeydown={(e) => (e.key === 'Enter' || e.key === ' ') && (e.preventDefault(), openTop())}
                  oncontextmenu={(e) => {
                    if (topEntity?.kind === 'track') contextMenu.showForTrack(e, topEntity.item);
                    else if (topEntity?.kind === 'album') contextMenu.showForAlbum(e, topEntity.item);
                  }}
                >
                  <Artwork
                    src={top.artworkUrl}
                    label={top.name}
                    artist={top.artist}
                    kind={top.kind === 'artist' ? 'artist' : top.kind === 'album' || top.kind === 'playlist' ? 'album' : 'track'}
                    circle={top.kind === 'artist'}
                    radius={12}
                    size={top.kind === 'video' ? 112 : 104}
                    shadow="artwork"
                  />
                  <div class="min-w-0 flex-1">
                    <div class="line-clamp-2 text-[22px] leading-[1.15] font-bold tracking-[-0.3px]">{top.name}</div>
                    <div class="mt-1 truncate text-[12.5px] text-[var(--lw-text-secondary)]">
                      {[top.typeLabel, top.subtitle].filter(Boolean).join(' • ')}
                    </div>
                    <div class="mt-3.5 flex flex-wrap gap-2">
                      <Buttons variant="primary" size="sm" onclick={(e) => { e.stopPropagation(); openTop(); }}>
                        <WaveIcon name={top.kind === 'song' || top.kind === 'video' ? 'play' : top.kind === 'artist' ? 'artist' : 'album'} size={13} />
                        {topPrimaryLabel[top.kind]}
                      </Buttons>
                      {#if (top.kind === 'song' || top.kind === 'video' || top.kind === 'album') && top.artistBrowseId}
                        <Buttons variant="secondary" size="sm" onclick={(e) => { e.stopPropagation(); goArtist(top.artistBrowseId); }}>
                          <WaveIcon name="artist" size={13} />
                          {top.artist}
                        </Buttons>
                      {/if}
                    </div>
                  </div>
                </div>
              </section>
            {/if}

            {#if sideSongs.length}
              <section aria-label={t('searchFilterSongs', 'Songs')} class:lg:col-span-2={!top}>
                <div class="mb-2.5 flex items-center justify-between">
                  <h2 class="text-[15px] font-bold">{t('searchFilterSongs', 'Songs')}</h2>
                  {@render seeAll('songs', tracks.length)}
                </div>
                <div class="space-y-0.5">
                  {#each sideSongs as track (track.id)}
                    <div
                      role="button"
                      tabindex="0"
                      class="song-row group"
                      onclick={() => playSong(track, tracks)}
                      onkeydown={onRowKey(() => playSong(track, tracks))}
                      oncontextmenu={(e) => (e.preventDefault(), contextMenu.showForTrack(e, track))}
                    >
                      <span class="relative shrink-0">
                        <Artwork src={track.artworkUrl} label={track.title} artist={track.artist} kind="track" size={44} radius={8} />
                        <span class="song-play"><WaveIcon name="play" size={16} filled /></span>
                      </span>
                      <span class="min-w-0 flex-1">
                        <span class="block truncate text-[13.5px] font-semibold">{track.title}<ExplicitBadge {track} /></span>
                        <span class="block truncate text-[12px] text-[var(--lw-text-secondary)]">
                          <ArtistLine artists={track.artists} />{[track.album, playCountText(track)].filter(Boolean).map((part) => ` • ${part}`).join('')}
                        </span>
                      </span>
                      <span class="shrink-0 text-[12px] text-[var(--lw-text-tertiary)] tabular-nums">{formatDuration(track.durationSec)}</span>
                    </div>
                  {/each}
                </div>
              </section>
            {/if}
          </div>
        {/if}

        {#if tracks.length > sideSongs.length + 1}
          <Shelf title={t('searchMoreSongs', 'More songs')} actionLabel={t('searchShowAll', 'Show all')} onAction={() => (filter = 'songs')}>
            <DesktopTable tracks={tracks.slice(4, 12)} showQuality={false} onPlay={(track) => playSong(track, tracks)} />
          </Shelf>
        {/if}
        {#if albums.length}
          <Shelf title={t('searchFilterAlbums', 'Albums')} actionLabel={t('searchShowAll', 'Show all')} onAction={() => (filter = 'albums')}>
            {@render albumGrid(6)}
          </Shelf>
        {/if}
        {#if artists.length}
          <Shelf title={t('searchFilterArtists', 'Artists')} actionLabel={t('searchShowAll', 'Show all')} onAction={() => (filter = 'artists')}>
            {@render artistGrid(6)}
          </Shelf>
        {/if}
        {#if playlists.length}
          <Shelf title={t('searchFilterPlaylists', 'Playlists')} actionLabel={t('searchShowAll', 'Show all')} onAction={() => (filter = 'playlists')}>
            {@render playlistGrid(6)}
          </Shelf>
        {/if}
      {:else if filter === 'songs'}
        {#if tracks.length}
          <DesktopTable {tracks} showQuality={false} onPlay={(track) => playSong(track, tracks)} />
        {:else}
          <States icon="search" title={t('searchNoSongs', 'No songs')} description={tFmt('searchNoSongsDesc', { query: q }, `No songs match “${q}”.`)} />
        {/if}
      {:else if filter === 'albums'}
        {#if albums.length}{@render albumGrid(albums.length)}{:else}<States icon="search" title={t('searchNoAlbums', 'No albums')} description={tFmt('searchNoAlbumsDesc', { query: q }, `No albums match “${q}”.`)} />{/if}
      {:else if filter === 'artists'}
        {#if artists.length}{@render artistGrid(artists.length)}{:else}<States icon="search" title={t('searchNoArtists', 'No artists')} description={tFmt('searchNoArtistsDesc', { query: q }, `No artists match “${q}”.`)} />{/if}
      {:else if playlists.length}
        {@render playlistGrid(playlists.length)}
      {:else}
        <States icon="search" title={t('searchNoPlaylists', 'No playlists')} description={tFmt('searchNoPlaylistsDesc', { query: q }, `No playlists match “${q}”.`)} />
      {/if}
    </div>
  {/if}
</div>

<style>
  .page-search {
    display: flex;
    max-width: 640px;
    height: 46px;
    align-items: center;
    gap: 10px;
    padding: 0 8px 0 16px;
    border: 1px solid var(--lw-outline);
    border-radius: 12px;
    background: var(--lw-surface);
    color: var(--lw-text-secondary);
    transition: border-color var(--lw-motion-fast) ease, background-color var(--lw-motion-fast) ease;
  }
  .page-search:focus-within {
    border-color: var(--lw-focus-ring, var(--lw-accent));
    background: var(--lw-surface-raised);
  }
  .page-search input {
    min-width: 0;
    flex: 1;
    background: transparent;
    color: var(--lw-text-primary);
    font-size: 15px;
    outline: none;
  }
  .page-search input::-webkit-search-cancel-button { display: none; }
  .page-search-clear {
    display: grid;
    width: 30px;
    height: 30px;
    flex: none;
    place-items: center;
    border-radius: 8px;
    cursor: pointer;
  }
  .page-search-clear:hover { background: var(--lw-wash-hover); color: var(--lw-text-primary); }

  .result-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(150px, 1fr));
    gap: 14px;
    contain: layout style paint;
    content-visibility: auto;
    contain-intrinsic-size: auto 240px;
  }

  .top-card {
    display: flex;
    align-items: center;
    gap: 18px;
    padding: 18px;
    border: 1px solid var(--lw-outline-soft);
    border-radius: 16px;
    background: linear-gradient(135deg, color-mix(in srgb, var(--lw-accent) 9%, var(--lw-surface)), var(--lw-surface));
    cursor: pointer;
    transition: background-color var(--lw-motion-fast) ease, border-color var(--lw-motion-fast) ease;
  }
  .top-card:hover {
    border-color: var(--lw-outline);
    background: color-mix(in srgb, var(--lw-accent) 12%, var(--lw-surface));
  }
  .top-card:focus-visible {
    outline: 2px solid var(--lw-focus-ring, var(--lw-accent));
    outline-offset: 2px;
  }

  .song-row {
    display: flex;
    width: 100%;
    align-items: center;
    gap: 12px;
    padding: 6px 8px;
    border-radius: 10px;
    cursor: pointer;
    text-align: left;
    contain: layout style paint;
    content-visibility: auto;
    contain-intrinsic-size: auto 56px;
  }
  .song-row:hover {
    background: var(--lw-wash-hover);
  }
  .song-play {
    position: absolute;
    inset: 0;
    display: grid;
    place-items: center;
    border-radius: 8px;
    background: rgb(0 0 0 / 45%);
    color: #fff;
    opacity: 0;
    transition: opacity var(--lw-motion-fast) ease;
  }
  .song-row:hover .song-play,
  .song-row:focus-visible .song-play {
    opacity: 1;
  }

  .recent-search-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(min(100%, 220px), 1fr));
    gap: 8px;
  }
  .recent-search-row {
    display: flex;
    min-width: 0;
    align-items: center;
    padding-inline-end: 5px;
    border: 1px solid var(--lw-outline);
    border-radius: 9px;
    background: var(--lw-surface);
  }
  .recent-search-row:hover, .recent-search-row:focus-within { background: var(--lw-surface-raised); }
  .recent-search-open {
    display: flex;
    min-width: 0;
    flex: 1;
    align-items: center;
    gap: 9px;
    padding: 6px 7px;
    border-radius: 8px;
    cursor: pointer;
    text-align: start;
  }
  .recent-search-query-icon {
    display: grid;
    width: 36px;
    height: 36px;
    flex: none;
    place-items: center;
    color: var(--lw-text-secondary);
  }
  .recent-search-remove {
    display: grid;
    width: 28px;
    height: 28px;
    flex: none;
    place-items: center;
    border-radius: 5px;
    color: var(--lw-text-secondary);
    cursor: pointer;
  }
  .recent-search-remove:hover { background: var(--lw-wash-hover); color: var(--lw-text-primary); }

  /* 5 x 2 like YT Music's ten mood chips; fewer columns when the page is narrow. */
  .mood-grid {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 10px;
  }
  /* 10 tiles: 5×2 on desktop widths (incl. 150% scaling), 2×5 when narrow; never a ragged row. */
  @media (min-width: 900px) { .mood-grid { grid-template-columns: repeat(5, minmax(0, 1fr)); } }
  .mood-skeleton { aspect-ratio: 1.72; min-height: 96px; max-height: 128px; border-radius: 12px; }
</style>
