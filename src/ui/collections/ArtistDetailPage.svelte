<script lang="ts">
  import { onMount, untrack } from 'svelte';
  import { playTrackNow } from '$src/app/trackActions';
  import { sizedArtworkUrl } from '$src/lib/artworkUrl';
  import { ipcInvoke, isTauriRuntime } from '$src/lib/ipc';
  import { featuresStore } from '$src/state/features.svelte';
  import { libraryStore, mapYtArtist, mapYtShelf, mapYtTrack } from '$src/state/library.svelte';
  import { settingsStore } from '$src/state/settings.svelte';
  import type { Album, Track } from '$src/state/types';
  import AnimatedArtworkVideo from '$src/ui/components/AnimatedArtworkVideo.svelte';
  import Artwork from '$src/ui/components/Artwork.svelte';
  import Buttons from '$src/ui/components/Buttons.svelte';
  import { contextMenu } from '$src/ui/components/contextMenuState.svelte';
  import ShelfRail from '$src/ui/components/ShelfRail.svelte';
  import Skeletons from '$src/ui/components/Skeletons.svelte';
  import States from '$src/ui/components/States.svelte';
  import TrackRow from '$src/ui/components/TrackRow.svelte';
  import YtShelfCards from '$src/ui/components/YtShelfCards.svelte';
  import { goAlbum, goArtistPopularTracks } from '$src/ui/navigation/waveNav';
  import WaveIcon from '$src/ui/theme/WaveIcon.svelte';
  import { loadAlbumYears, originalAlbumYear, type AlbumYear } from './albumYears';
  import ArtistPopularTracksPage from './ArtistPopularTracksPage.svelte';
  import { loadArtistBannerMotion, resolveArtistBrowseId, setArtistSubscribed, subscribeToArtistPage, type ArtistPageResponse } from './artistPageLoader';
  import { readArtistReleases, selectEssentialAlbums, selectLatestAlbum } from './artistReleases';

  const TRACKS_PER_COLUMN = 3;
  const TRACK_PREVIEW_COUNT = 18;

  let { artistId, showPopularTracks = false }: { artistId: string; showPopularTracks?: boolean } = $props();
  const id = $props.id();
  let loading = $state(true);
  let remoteSongs = $state<Track[]>([]);
  let remoteCatalog = $state<ReturnType<typeof readArtistReleases> | null>(null);
  let bannerUrl = $state('');
  let remoteDescription = $state('');
  let remoteListeners = $state('');
  let stillArtwork = $state<{ artistId: string; url: string } | null>(null);
  let systemReduceMotion = $state(true);
  let artistMotion = $state<{ artistId: string; url: string | null } | null>(null);
  let preferStaticArtwork = $state(false);
  let resolvedBrowseId = $state('');
  let remoteShelves = $state<NonNullable<ArtistPageResponse['shelves']>>([]);
  let channelId = $state('');
  let subscribed = $state(false);
  let followBusy = $state(false);
  let descriptionExpanded = $state(false);
  let accountScope = $derived(settingsStore.ytConnected
    ? JSON.stringify([settingsStore.ytAccountEmail, settingsStore.ytAccountName])
    : '');

  let effectiveArtistId = $derived(artistId.startsWith('name:') ? resolvedBrowseId : artistId);
  let artist = $derived(effectiveArtistId ? libraryStore.artists.find((entry) => entry.id === effectiveArtistId) : undefined);
  let artistDescription = $derived(remoteDescription || artist?.bio || '');
  let artistListeners = $derived(remoteListeners || artist?.monthlyListeners || '');
  let profileArtwork = $derived(artist?.bannerUrl || artist?.artworkUrl);
  let stillUrl = $derived(effectiveArtistId && stillArtwork?.artistId === effectiveArtistId ? stillArtwork.url : '');
  let motionEnabled = $derived(
    settingsStore.canvasEnabled && !settingsStore.reduceMotion && !settingsStore.performanceMode && !systemReduceMotion,
  );
  let motionUrl = $derived(motionEnabled && effectiveArtistId && artistMotion?.artistId === effectiveArtistId ? artistMotion.url : null);
  let topTracks = $derived(
    remoteSongs.length ? remoteSongs : libraryStore.tracksByIds(artist?.topTrackIds ?? [])
  );
  let albumYears = $state.raw<{ artistId: string; years: AlbumYear[] } | null>(null);
  let discography = $derived.by(() => {
    const releases = remoteCatalog?.albums.length
      ? remoteCatalog.albums
      : libraryStore.albums.filter((album) => artist?.albumIds.includes(album.id));
    const years = albumYears?.artistId === effectiveArtistId ? albumYears.years : [];
    return releases.map((album) => ({ ...album, year: originalAlbumYear(album.title, album.year, years) }));
  });
  let trackColumns = $derived.by(() => {
    const preview = topTracks.slice(0, TRACK_PREVIEW_COUNT).map((track) => libraryStore.trackWithMetadata(track));
    return Array.from({ length: Math.ceil(preview.length / TRACKS_PER_COLUMN) }, (_, index) => {
      const start = index * TRACKS_PER_COLUMN;
      return preview.slice(start, start + TRACKS_PER_COLUMN);
    });
  });
  let albums = $derived(discography.filter((release) => release.type === 'Album'));
  let singles = $derived(discography.filter((release) => release.type !== 'Album'));
  let essentialAlbums = $derived(selectEssentialAlbums(albums, topTracks, remoteCatalog?.essentialIds ?? []));
  let featuredTrack = $derived(remoteCatalog?.featuredTrack);
  let latestAlbum = $derived(
    discography.find((release) => release.id === remoteCatalog?.featuredAlbumId)
    ?? (featuredTrack ? undefined : selectLatestAlbum(discography))
  );
  let latestRelease = $derived(latestAlbum ?? featuredTrack);
  let releasesLoading = $derived(loading && !remoteCatalog && !latestRelease);
  // Everything else YouTube Music shows on an artist (Videos, Featured on, Fans might also like,
  // Playlists, …): album-only shelves are already the Albums / Singles rails above.
  let extraShelves = $derived(
    remoteShelves
      .map((shelf) => mapYtShelf(shelf as Parameters<typeof mapYtShelf>[0]))
      .filter(
        (shelf) =>
          shelf.trackCards.length > 0 ||
          shelf.entities.some((entity) => entity.kind !== 'album') ||
          /^(featured on|appears on)$/i.test(shelf.title.trim())
      )
  );
  let following = $derived(channelId && settingsStore.ytConnected ? subscribed : Boolean(artist?.isFollowing));

  onMount(() => {
    const preference = window.matchMedia('(prefers-reduced-motion: reduce)');
    const sync = () => { systemReduceMotion = preference.matches; };
    sync();
    preference.addEventListener('change', sync);
    return () => preference.removeEventListener('change', sync);
  });

  function artistImageAtSize(src: string, size: number) {
    try {
      const url = new URL(src);
      if (url.protocol === 'https:' && /\.(?:googleusercontent|ggpht)\.com$/.test(url.hostname)) {
        url.pathname = url.pathname.replace(/=(?:s\d+|w\d+(?:-h\d+)?|h\d+)(?:-[\w-]+)?$/, `=s${size}`);
        return url.href;
      }
    } catch {
      return src;
    }
    return src;
  }

  $effect(() => {
    const browseId = effectiveArtistId;
    const name = artist?.name;
    if (!browseId || !name || loading || !remoteCatalog || albumYears?.artistId === browseId) return;
    const titles = untrack(() => topTracks.slice(0, 4).map((track) => track.title));
    void loadAlbumYears(name, titles, ipcInvoke).then((years) => {
      albumYears = { artistId: browseId, years };
    });
  });

  $effect(() => {
    const browseId = effectiveArtistId;
    const sources = [bannerUrl, profileArtwork].filter((src): src is string => Boolean(src));
    const urls = [...new Set([
      ...sources.map((src) => artistImageAtSize(src, 0)),
      ...sources.map((src) => artistImageAtSize(src, 1600)),
      ...sources,
    ])];
    if (!browseId || !urls.length) return;

    const image = new Image();
    image.referrerPolicy = 'no-referrer';
    let index = 0;

    function loadNext() {
      const url = urls[index++];
      if (!url || untrack(() => stillUrl) === url) return;
      image.onload = () => { stillArtwork = { artistId: browseId, url }; };
      image.onerror = loadNext;
      image.src = url;
    }

    loadNext();
    return () => {
      image.onload = null;
      image.onerror = null;
    };
  });

  $effect(() => {
    const name = artist?.name;
    const browseId = effectiveArtistId;
    if (!name || !browseId || !motionEnabled || showPopularTracks || !isTauriRuntime()) return;
    if (loading && !remoteSongs.length) return;

    const trackTitles = topTracks
      .filter((track) => track.artists.includes(name) || track.artist === name)
      .slice(0, 4)
      .map((track) => track.title);

    let current = true;
    void loadArtistBannerMotion(browseId, name, trackTitles).then((url) => {
      if (current) artistMotion = { artistId: browseId, url };
    });
    return () => { current = false; };
  });

  $effect(() => {
    const rawId = artistId;
    const allTracksPage = showPopularTracks;
    const scope = accountScope;
    remoteSongs = [];
    remoteCatalog = null;
    bannerUrl = '';
    remoteDescription = '';
    remoteListeners = '';
    preferStaticArtwork = false;
    resolvedBrowseId = '';
    remoteShelves = [];
    channelId = '';
    subscribed = false;
    descriptionExpanded = false;

    if (!rawId || !isTauriRuntime()) {
      loading = false;
      return;
    }

    loading = true;
    let cancelled = false;
    let unsubscribe: (() => void) | undefined;

    const startFetch = (browseId: string) => {
      if (cancelled) return;
      let previousSongs: ArtistPageResponse['songs'];
      let previousShelves: ArtistPageResponse['shelves'];
      unsubscribe = untrack(() => subscribeToArtistPage(browseId, scope, (page, complete) => {
        if (cancelled) return;
        loading = !complete;
        if (!page) return;

        const existingArtist = libraryStore.artists.find((entry) => entry.id === browseId);
        const entry = existingArtist ?? (page.name ? mapYtArtist({ kind: 'artist', name: page.name, browseId }) : undefined);
        if (page.description) {
          remoteDescription = page.description;
          if (entry && !entry.bio) entry.bio = page.description;
        }
        if (page.monthlyListeners) {
          remoteListeners = page.monthlyListeners;
          if (entry && !entry.monthlyListeners) entry.monthlyListeners = page.monthlyListeners;
        }
        if (page.channelId && page.channelId !== channelId) {
          // Only on first sight: the 5-minute page cache must not undo a Follow made since.
          channelId = page.channelId;
          subscribed = Boolean(page.subscribed);
        }
        if (page.songs !== previousSongs) {
          previousSongs = page.songs;
          const songs = (page.songs ?? []).map(mapYtTrack);
          libraryStore.upsertTracks(songs);
          remoteSongs = songs;
        }
        if (complete && entry && remoteSongs.length) entry.topTrackIds = remoteSongs.map((song) => song.id);
        if (entry && !existingArtist) libraryStore.upsertArtists([entry]);

        if (!allTracksPage) {
          if (page.shelves !== previousShelves || !remoteCatalog) {
            previousShelves = page.shelves;
            const catalog = readArtistReleases(page.shelves ?? [], page.name || entry?.name || '');
            libraryStore.upsertAlbums(catalog.albums);
            remoteCatalog = catalog;
            remoteShelves = page.shelves ?? [];
          }
          bannerUrl = page.bannerUrl ?? '';
        }
      }));
    };

    if (rawId.startsWith('name:')) {
      let queryName = rawId.slice(5);
      try { queryName = decodeURIComponent(queryName); } catch { /* keep raw */ }
      void resolveArtistBrowseId(queryName).then((browseId) => {
        if (cancelled) return;
        if (!browseId) {
          loading = false;
          return;
        }
        resolvedBrowseId = browseId;
        startFetch(browseId);
      });
    } else {
      startFetch(rawId);
    }

    return () => {
      cancelled = true;
      unsubscribe?.();
    };
  });

  function playPopular(shuffle = false) {
    if (topTracks.length === 0) return;
    const tracks = shuffle ? [...topTracks] : topTracks;
    if (shuffle) {
      for (let i = tracks.length - 1; i > 0; i--) {
        const j = Math.floor(Math.random() * (i + 1));
        [tracks[i], tracks[j]] = [tracks[j], tracks[i]];
      }
    }
    playTrackNow(tracks[0], tracks);
  }

  async function toggleFollow() {
    if (!channelId || !settingsStore.ytConnected) {
      libraryStore.toggleFollowArtist(effectiveArtistId);
      return;
    }
    if (followBusy) return;
    const next = !subscribed;
    followBusy = true;
    subscribed = next;
    const ok = await setArtistSubscribed(effectiveArtistId, accountScope, channelId, next);
    followBusy = false;
    if (!ok) {
      subscribed = !next;
      featuresStore.showToast({ title: next ? "Couldn't follow artist" : "Couldn't unfollow artist", subtitle: 'YouTube Music did not accept the change.', severity: 'warning' });
    }
  }

  function openLatestRelease() {
    if (latestAlbum) goAlbum(latestAlbum.id);
    else if (featuredTrack) playTrackNow(featuredTrack, [featuredTrack]);
  }
</script>

{#snippet releaseTile(album: Album)}
  <button type="button" onclick={() => goAlbum(album.id)} oncontextmenu={(e) => contextMenu.showForAlbum(e, album)} class="release">
    <Artwork src={album.artworkUrl} label={album.title} artist={album.artist} kind="album" upgrade={false} radius={10} class="aspect-square w-full" />
    <span class="release-title" title={album.title}>{album.title}</span>
    <span class="release-details">{album.year ? album.year + ' · ' : ''}{album.type}</span>
  </button>
{/snippet}

{#snippet artistOverview()}
<div class="artist-page" aria-busy={loading}>
  {#if artist}
    <header class="artist-hero">
      {#if stillUrl}
        <img class="still-backdrop" src={sizedArtworkUrl(stillUrl, 64)} alt="" decoding="async" referrerpolicy="no-referrer" />
        <div class="still-banner">
          <img src={stillUrl} alt="" decoding="async" referrerpolicy="no-referrer" />
        </div>
      {/if}
      {#if motionUrl && !preferStaticArtwork}
        {#key motionUrl}
          <div class="motion-banner" aria-hidden="true">
            <AnimatedArtworkVideo videoUrls={[motionUrl]} radius={0} class="h-full w-full" />
          </div>
        {/key}
      {/if}

      {#if motionUrl}
        <button
          type="button"
          class="artwork-mode-toggle"
          aria-pressed={!preferStaticArtwork}
          aria-label={preferStaticArtwork ? 'Switch to animated artwork' : 'Switch to static artwork'}
          title={preferStaticArtwork ? 'Switch to animated artwork' : 'Switch to static artwork'}
          onclick={() => { preferStaticArtwork = !preferStaticArtwork; }}
        >
          <WaveIcon name={preferStaticArtwork ? 'photo' : 'video'} size={13} />
        </button>
      {/if}

      <div class="artist-identity">
        <h1>{artist.name}</h1>
        {#if artistListeners}
          <p class="artist-listeners">{artistListeners}</p>
        {/if}
        {#if artistDescription}
          <p class="artist-description" class:expanded={descriptionExpanded}>{artistDescription}</p>
          {#if artistDescription.length > 160}
            <button type="button" class="artist-more" aria-expanded={descriptionExpanded} onclick={() => (descriptionExpanded = !descriptionExpanded)}>
              {descriptionExpanded ? 'Less' : 'More'}
            </button>
          {/if}
        {/if}
        <div class="artist-actions">
          <Buttons variant="primary" class="artist-play" disabled={topTracks.length === 0} onclick={() => playPopular()}>
            <WaveIcon name="play" size={15} filled /> Play top tracks
          </Buttons>
          <Buttons class="artist-action" disabled={topTracks.length === 0} onclick={() => playPopular(true)}>
            <WaveIcon name="shuffle" size={14} /> Shuffle
          </Buttons>
          <Buttons variant="toggle" active={following} disabled={followBusy} class="artist-action" onclick={() => void toggleFollow()}>
            {#if following}<WaveIcon name="check" size={14} />{/if}
            {following ? 'Following' : 'Follow'}
          </Buttons>
        </div>
      </div>
    </header>
  {:else if loading}
    <div class="artist-hero artist-loading" role="status" aria-label="Loading artist">
      <div class="lw-skeleton h-12 w-60 max-w-full rounded-[8px]"></div>
      <div class="lw-skeleton mt-7 h-9 w-36 rounded-[10px]"></div>
    </div>
  {/if}

  {#if artist || topTracks.length || latestRelease || loading}
    <div class="artist-content">
      <div class="artist-overview" class:artist-split={Boolean((latestRelease || releasesLoading) && (topTracks.length || loading))}>
        {#if latestRelease}
          <section aria-labelledby={id + '-latest-title'}>
            <div class="section-header"><h2 id={id + '-latest-title'}>Latest release</h2></div>
            <button type="button" class="latest-release" onclick={openLatestRelease} oncontextmenu={(e) => latestAlbum && contextMenu.showForAlbum(e, latestAlbum)}>
              <Artwork
                src={latestRelease.artworkUrl}
                label={latestRelease.title}
                artist={latestRelease.artist}
                kind={latestAlbum ? 'album' : 'track'}
                upgrade={false}
                radius={10}
                class="aspect-square w-full"
              />
              <span class="latest-copy">
                <span class="release-details">{latestAlbum?.year ? latestAlbum.year + ' · ' : ''}{latestAlbum?.type ?? 'Song'}</span>
                <span class="latest-name">{latestRelease.title}</span>
                <span class="latest-action">
                  <WaveIcon name={latestAlbum ? 'chevronRight' : 'play'} size={15} filled={!latestAlbum} />
                  {latestAlbum ? 'View release' : 'Play song'}
                </span>
              </span>
            </button>
          </section>
        {:else if releasesLoading}
          <section aria-labelledby={id + '-latest-title'}>
            <div class="section-header"><h2 id={id + '-latest-title'}>Latest release</h2></div>
            <div class="latest-layout" aria-hidden="true">
              <div class="lw-skeleton aspect-square w-full rounded-[10px]"></div>
              <div class="latest-copy">
                <div class="lw-skeleton h-3 w-16 rounded"></div>
                <div class="lw-skeleton h-5 w-full max-w-48 rounded"></div>
              </div>
            </div>
          </section>
        {/if}
        {#if topTracks.length || loading}
          <div class="popular-shelf">
            {#if topTracks.length}
              <ShelfRail
                title="Popular tracks"
                seeAllLabel="Show all"
                onSeeAll={() => goArtistPopularTracks(effectiveArtistId || artistId)}
                preferredCardWidth={394}
                maxVisibleCards={2}
              >
                {#each trackColumns as column (column[0].id)}
                  <div class="artist-tracks">
                    {#each column as track (track.id)}
                      <TrackRow {track} list={topTracks} presentation="artist" showAlbum={false} showQuality={false} />
                    {/each}
                  </div>
                {/each}
              </ShelfRail>
            {:else}
              <ShelfRail title="Popular tracks">
                {#snippet beforeCards()}
                  <Skeletons variant="rows" rows={TRACKS_PER_COLUMN} />
                {/snippet}
              </ShelfRail>
            {/if}
          </div>
        {/if}
      </div>

      {#if essentialAlbums.length}
        <section aria-labelledby={id + '-essentials-title'}>
          <div class="section-header"><h2 id={id + '-essentials-title'}>Essential albums</h2></div>
          <div class="essential-albums">
            {#each essentialAlbums as album (album.id)}
              {@render releaseTile(album)}
            {/each}
          </div>
        </section>
      {/if}

      {#if albums.length}
        <div class="release-shelf">
          <ShelfRail title="Albums">
            {#each albums as album (album.id)}
              {@render releaseTile(album)}
            {/each}
          </ShelfRail>
        </div>
      {/if}

      {#if singles.length}
        <div class="release-shelf">
          <ShelfRail title="Singles & EPs">
            {#each singles as single (single.id)}
              {@render releaseTile(single)}
            {/each}
          </ShelfRail>
        </div>
      {/if}

      {#each extraShelves as shelf, i (`${shelf.title}-${i}`)}
        <div class="release-shelf">
          <ShelfRail title={shelf.title} eyebrow={shelf.subtitle}>
            <YtShelfCards {shelf} />
          </ShelfRail>
        </div>
      {/each}

      {#if !loading && topTracks.length === 0 && !latestRelease}
        <States title="No tracks or releases available" />
      {/if}
    </div>
  {:else}
    <States title="Artist unavailable" description="Open an artist from Search to try again." />
  {/if}
</div>
{/snippet}

{#if showPopularTracks}
  <ArtistPopularTracksPage artistId={effectiveArtistId || artistId} {artist} tracks={topTracks} {loading} />
{:else}
  {@render artistOverview()}
{/if}

<style>
  .artist-page {
    container: artist-page / inline-size;
  }

  .artist-hero {
    position: relative;
    isolation: isolate;
    display: flex;
    flex-direction: column;
    justify-content: flex-end;
    min-height: round(nearest, clamp(230px, 22cqw, 330px), var(--lw-px-step, 1px));
    overflow: hidden;
    padding: round(nearest, clamp(24px, 4cqw, 60px), var(--lw-px-step, 1px));
    background: #101719;
    color: #fff;
  }

  .artist-hero::after {
    position: absolute;
    z-index: -1;
    inset: 0;
    content: '';
    background: linear-gradient(90deg, rgb(8 14 16 / 94%), rgb(8 14 16 / 72%) 34%, transparent 78%),
      linear-gradient(0deg, rgb(8 14 16 / 54%), transparent 54%);
  }

  .still-backdrop,
  .still-banner {
    position: absolute;
    z-index: -2;
    height: 100%;
    pointer-events: none;
  }

  .still-backdrop {
    inset: 0;
    width: 100%;
    filter: blur(36px) brightness(0.65);
    object-fit: cover;
    transform: scale(1.08);
  }

  .still-banner {
    inset: 0 round(nearest, clamp(12px, 5cqw, 100px), var(--lw-px-step, 1px)) 0 auto;
    width: round(nearest, min(58%, 780px), var(--lw-px-step, 1px));
    display: grid;
    grid-template: minmax(0, 1fr) / minmax(0, 1fr);
    place-items: center;
  }

  .still-banner img {
    display: block;
    max-width: 100%;
    max-height: 100%;
    mask-image: linear-gradient(90deg, transparent, #000 18% 86%, transparent);
  }

  .motion-banner {
    position: absolute;
    z-index: -2;
    inset: 0;
    pointer-events: none;
  }

  .motion-banner :global(video) {
    object-position: center 28%;
    transition: opacity 200ms var(--ease-wave);
  }

  .artwork-mode-toggle {
    position: absolute;
    top: round(nearest, clamp(14px, 2cqw, 22px), var(--lw-px-step, 1px));
    right: round(nearest, clamp(14px, 2.6cqw, 32px), var(--lw-px-step, 1px));
    z-index: 1;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 32px;
    height: 32px;
    padding: 0;
    border: 1px solid rgb(255 255 255 / 26%);
    border-radius: 50%;
    background: rgb(8 14 16 / 58%);
    backdrop-filter: blur(12px);
    color: rgb(255 255 255 / 92%);
    font-size: 12px;
    font-weight: 550;
    cursor: pointer;
    transition: background-color var(--lw-motion-fast) var(--ease-native),
      border-color var(--lw-motion-fast) var(--ease-native);
  }

  .artwork-mode-toggle:hover {
    background: rgb(255 255 255 / 18%);
    border-color: rgb(255 255 255 / 45%);
  }

  .artwork-mode-toggle:focus-visible {
    outline: 2px solid #fff;
    outline-offset: 2px;
  }

  .artist-identity {
    max-width: round(nearest, min(760px, 66%), var(--lw-px-step, 1px));
  }

  .artist-identity h1 {
    margin: 0;
    font-size: round(nearest, clamp(36px, 5cqw, 82px), var(--lw-px-step, 1px));
    font-weight: 750;
    line-height: 1.03;
    letter-spacing: -0.035em;
    overflow-wrap: anywhere;
    text-wrap: balance;
  }

  .artist-identity .artist-listeners {
    margin: 8px 0 0;
    color: #e1e8e9;
    font-size: round(nearest, clamp(14px, 1.25cqw, 19px), var(--lw-px-step, 1px));
  }

  .artist-identity .artist-description {
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
    max-width: 60ch;
    margin: 8px 0 0;
    color: rgb(225 232 233 / 82%);
    font-size: round(nearest, clamp(13px, 1.05cqw, 15px), var(--lw-px-step, 1px));
    line-height: 1.45;
  }

  /* Full bio: unclamped, scrolling inside the hero so a long one never pushes the buttons out. */
  .artist-identity .artist-description.expanded {
    display: block;
    -webkit-line-clamp: unset;
    line-clamp: unset;
    max-height: 9.5em;
    overflow-y: auto;
    scrollbar-width: none;
    -ms-overflow-style: none;
  }

  .artist-identity .artist-description.expanded::-webkit-scrollbar {
    display: none;
    width: 0;
    height: 0;
  }

  .artist-more {
    margin-top: 4px;
    padding: 0;
    border: 0;
    background: none;
    color: #fff;
    font-size: 13px;
    font-weight: 650;
    cursor: pointer;
  }

  .artist-more:hover {
    text-decoration: underline;
  }

  .artist-actions {
    display: flex;
    flex-wrap: wrap;
    gap: 8px 12px;
    margin-top: round(nearest, clamp(16px, 2.1cqw, 26px), var(--lw-px-step, 1px));
  }

  .artist-actions :global(.artist-play) {
    background: #fff;
    color: #101416;
  }

  .artist-actions :global(button) {
    height: 38px;
    padding-inline: 16px;
    font-size: 14px;
  }

  .artist-actions :global(.artist-action) {
    border-color: rgb(255 255 255 / 52%);
    background: rgb(8 14 16 / 58%);
    color: #fff;
  }

  .artist-actions :global(.artist-action:hover:not(:disabled)) {
    background: rgb(255 255 255 / 18%);
  }

  .artist-actions :global(button:focus-visible) {
    outline: 2px solid #fff;
    outline-offset: 2px;
  }

  .artist-loading {
    align-items: flex-start;
  }

  .artist-loading::after {
    content: none;
  }

  .artist-content {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: round(nearest, clamp(32px, 3.5cqw, 48px), var(--lw-px-step, 1px));
    padding: 24px round(nearest, clamp(18px, 2.6cqw, 42px), var(--lw-px-step, 1px)) 36px;
  }

  .artist-overview {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    align-items: start;
    gap: 28px;
  }

  .artist-overview:empty {
    display: none;
  }

  .section-header {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: 10px;
    min-height: 32px;
    margin-bottom: 12px;
  }

  .section-header h2,
  .popular-shelf :global(h2),
  .release-shelf :global(h2) {
    margin: 0;
    font-size: round(nearest, clamp(19px, 1.7cqw, 26px), var(--lw-px-step, 1px));
    font-weight: 700;
    line-height: 1.2;
    letter-spacing: -0.024em;
  }

  .popular-shelf {
    min-width: 0;
  }

  .popular-shelf :global(.shelf-all) {
    color: var(--lw-text-secondary);
  }

  .artist-tracks :global(.track-row) {
    --artist-track-height: round(nearest, clamp(52px, 4.6cqw, 64px), var(--lw-px-step, 1px));
    position: relative;
  }

  .artist-tracks :global(.track-row + .track-row)::before {
    position: absolute;
    inset: 0 8px auto 60px;
    height: 1px;
    content: '';
    background: var(--lw-outline-soft);
    pointer-events: none;
  }

  .latest-release,
  .latest-layout {
    display: grid;
    grid-template-columns: round(nearest, clamp(100px, 12cqw, 176px), var(--lw-px-step, 1px)) minmax(0, 1fr);
    align-items: center;
    gap: round(nearest, clamp(12px, 1.6cqw, 22px), var(--lw-px-step, 1px));
    width: 100%;
    max-width: 530px;
    border-radius: 12px;
    padding: 8px;
    background: var(--lw-surface);
  }

  .latest-release {
    text-align: left;
    cursor: pointer;
    transition: background-color var(--lw-motion-fast) var(--ease-native);
  }

  .latest-release:hover {
    background: var(--lw-wash-hover);
  }

  .latest-copy {
    display: flex;
    min-width: 0;
    flex-direction: column;
    align-items: flex-start;
    gap: 6px;
    padding-inline-end: 8px;
  }

  .latest-name {
    color: var(--lw-text-primary);
    font-size: round(nearest, clamp(16px, 1.6cqw, 22px), var(--lw-px-step, 1px));
    font-weight: 700;
    line-height: 1.22;
    letter-spacing: -0.02em;
    overflow-wrap: anywhere;
  }

  .latest-action {
    display: inline-flex;
    align-items: center;
    gap: 7px;
    margin-top: 7px;
    color: var(--lw-text-secondary);
    font-size: 13px;
  }

  .latest-release:hover .latest-action {
    color: var(--lw-text-primary);
  }

  .essential-albums {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(min(100%, round(nearest, clamp(130px, 15cqw, 200px), var(--lw-px-step, 1px))), 1fr));
    gap: 12px;
  }

  .essential-albums .release {
    max-width: 216px;
  }

  .release {
    display: flex;
    min-width: 0;
    flex-direction: column;
    border-radius: 9px;
    text-align: left;
    cursor: pointer;
  }

  .release-title,
  .release-details {
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .release-title {
    margin-top: 7px;
    color: var(--lw-text-primary);
    font-size: 15px;
    font-weight: 650;
  }

  .release:hover .release-title {
    text-decoration: underline;
    text-underline-offset: 3px;
  }

  .release-details {
    color: var(--lw-text-secondary);
    font-size: 13px;
  }

  @container artist-page (max-width: 849px) {
    .artist-identity {
      max-width: round(nearest, min(540px, 92%), var(--lw-px-step, 1px));
    }
  }

  @container artist-page (min-width: 850px) {
    .artist-split {
      grid-template-columns: minmax(0, 2fr) minmax(0, 3fr);
      column-gap: round(nearest, clamp(28px, 3.3cqw, 56px), var(--lw-px-step, 1px));
    }
  }

</style>
