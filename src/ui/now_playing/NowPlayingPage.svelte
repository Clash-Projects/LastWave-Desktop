<script lang="ts">
  import { onMount } from 'svelte';
  import { router } from '$src/app/router.svelte';
  import KaraokeLyricsView from '$src/features/lyrics/KaraokeLyricsView.svelte';
  import { ipcInvoke } from '$src/lib/ipc';
  import { uiSlots } from '$src/lib/plugins/uiSlots.svelte';
  import { featuresStore } from '$src/state/features.svelte';
  import { musicVideoStore } from '$src/state/musicVideo.svelte';
  import { playerStore } from '$src/state/player.svelte';
  import { settingsStore } from '$src/state/settings.svelte';
  import AmbientStage from '$src/ui/components/AmbientStage.svelte';
  import { playCountText } from '$src/state/songFacts';
  import { songMoments } from '$src/state/songMoments.svelte';
  import AnimatedArtworkVideo from '$src/ui/components/AnimatedArtworkVideo.svelte';
  import ArtistLine from '$src/ui/components/ArtistLine.svelte';
  import ExplicitBadge from '$src/ui/components/ExplicitBadge.svelte';
  import { waveTooltip } from '$src/ui/components/tooltip';
  import { waveModeTransition } from '$src/ui/theme/motion';
  import WaveIcon from '$src/ui/theme/WaveIcon.svelte';
  import { immersiveState } from './immersive.svelte';
  import ImmersivePlayerDock from './ImmersivePlayerDock.svelte';
  import NowPlayingFullBleedView from './NowPlayingFullBleedView.svelte';
  import NowPlayingMinimalView from './NowPlayingMinimalView.svelte';
  import NowPlayingOverflowMenu from './NowPlayingOverflowMenu.svelte';

  let { active = true }: { active?: boolean } = $props();

  let track = $derived(playerStore.currentTrack);
  let display = $derived(uiSlots.displayMetadata);
  let nextTrack = $derived(playerStore.nextTrack);
  let plays = $derived((track && playCountText(track)) || songMoments.plays);
  let doc = $derived(track ? featuresStore.getLyrics(track.id) : null);
  let lyricsMissing = $derived(
    !featuresStore.lyricsLoading &&
      Boolean(doc) &&
      (Boolean(doc?.isInstrumental) || doc!.lines.length === 0)
  );

  let lyricsVisible = $derived(settingsStore.nowPlayingLyricsVisible);
  let focusMode = $state(false);
  let ambientEnabled = $state(true);
  let loadedCover = $state<{ trackId: string; url: string } | null>(null);
  let ambientArtworkUrl = $derived(
    track && loadedCover?.trackId === track.id ? loadedCover.url : track?.artworkUrl ?? ''
  );
  let albumMotion = $state<{ trackId: string; urls: string[] } | null>(null);
  let spotifyMotion = $state<{ trackId: string; url?: string } | null>(null);
  let albumVideoUrls = $derived(albumMotion && albumMotion.trackId === track?.id ? albumMotion.urls : []);
  let fullBleedVideoUrls = $derived(
    spotifyMotion?.url && spotifyMotion.trackId === track?.id
      ? [spotifyMotion.url, ...albumVideoUrls]
      : albumVideoUrls,
  );

  let effectiveLyricsVisible = $derived(lyricsVisible && !lyricsMissing);
  let effectiveFocusMode = $derived(effectiveLyricsVisible && focusMode);

  let animatedArtworkAllowed = $derived(settingsStore.canvasEnabled && !settingsStore.performanceMode);
  let musicVideoUrl = $derived(musicVideoStore.activeStream?.url ?? null);

  $effect(() => {
    const currentTrack = track;
    const mvEnabled = settingsStore.musicVideoEnabled;
    musicVideoStore.resolveForTrack(mvEnabled && !currentTrack?.isPodcast ? currentTrack : null);
  });

  $effect(() => {
    if (!track || track.isPodcast || !animatedArtworkAllowed) {
      albumMotion = null;
      return;
    }
    const { id, title, artist, album } = track;
    let current = true;
    void ipcInvoke<{ url: string; fallbackUrl?: string | null }>('artwork_lookup_animated', {
      artist, album: album || '', title,
    }).then((artwork) => {
      if (!current) return;
      const urls = [artwork?.url, artwork?.fallbackUrl].filter((url): url is string => Boolean(url));
      albumMotion = { trackId: id, urls };
    });
    return () => { current = false; };
  });

  $effect(() => {
    if (
      !track ||
      track.isPodcast ||
      !animatedArtworkAllowed ||
      !settingsStore.spotifyCanvasEnabled ||
      settingsStore.nowPlayingStyle !== 'fullBleed'
    ) {
      spotifyMotion = null;
      return;
    }
    const { id, title, artist, album, durationSec } = track;
    let current = true;
    void ipcInvoke<{ clip?: { url: string } | null }>('spotify_canvas', {
      title, artist, album: album || null, durationMs: Math.round((durationSec || 0) * 1000),
    }).then((canvas) => {
      if (current) spotifyMotion = { trackId: id, url: canvas?.clip?.url };
    });
    return () => { current = false; };
  });

  function close() {
    if (immersiveState.isImmersive) {
      void immersiveState.setImmersive(false);
      return;
    }
    if (router.canGoBack) router.back();
    else router.navigate('/home');
  }

  function toggleLyrics() {
    immersiveState.ping();
    const next = !settingsStore.nowPlayingLyricsVisible;
    settingsStore.nowPlayingLyricsVisible = next;
    settingsStore.saveBoolPref('lw_now_playing_lyrics_visible', next);
    if (!next) focusMode = false;
  }

  function toggleFocus() {
    immersiveState.ping();
    focusMode = !focusMode;
  }

  function rememberCover(url: string) {
    if (track) loadedCover = { trackId: track.id, url };
  }

  $effect(() => {
    if (active) {
      immersiveState.ping();
      return;
    }
    if (immersiveState.isImmersive) {
      void immersiveState.setImmersive(false);
    }
    immersiveState.reset();
  });

  onMount(() => {
    immersiveState.ping();
    return () => {
      if (immersiveState.isImmersive) {
        void immersiveState.setImmersive(false);
      }
      immersiveState.reset();
    };
  });
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div
  data-lw="now-playing"
  class="now-playing"
  class:lw-dark-stage={track && !settingsStore.performanceMode && ['apple', 'aurora', 'mesh'].includes(settingsStore.ambientStyle)}
  use:waveModeTransition={settingsStore.nowPlayingStyle}
  style:cursor={immersiveState.controlsIdle ? 'none' : 'default'}
  onpointermove={(e) => immersiveState.pingPointerMove(e)}
  onpointerdown={() => immersiveState.ping()}
>
  {#if !track || !display}
    <div class="now-empty">
      <span class="now-empty-icon"><WaveIcon name="music" size={32} /></span>
      <h1>Nothing playing</h1>
      <p>Pick something from Home, Discover or Search and it will take centre stage here.</p>
      <button type="button" onclick={() => router.navigate('/home')}>
        <WaveIcon name="search" size={16} /> Browse music
      </button>
    </div>
  {:else if settingsStore.nowPlayingStyle === 'fullBleed'}
    <NowPlayingFullBleedView
      {active}
      {lyricsVisible}
      videoUrls={fullBleedVideoUrls}
      {ambientArtworkUrl}
      onArtworkLoad={rememberCover}
      onToggleLyrics={toggleLyrics}
    />
  {:else if settingsStore.nowPlayingStyle === 'minimal'}
    <NowPlayingMinimalView
      {active}
      {lyricsVisible}
      videoUrls={albumVideoUrls}
      {ambientArtworkUrl}
      onArtworkLoad={rememberCover}
      onToggleLyrics={toggleLyrics}
      onClose={close}
    />
  {:else}
    {#if ambientEnabled && active}
      <AmbientStage artworkUrl={ambientArtworkUrl} />
    {/if}

    <header
      class="now-header lw-player-controls"
      data-idle={immersiveState.controlsIdle}
    >
      <div class="now-label"><WaveIcon name="headphones" size={17} /> Now playing</div>
      <div class="now-actions">
        <NowPlayingOverflowMenu
          showAmbientToggle={true}
          {ambientEnabled}
          onToggleAmbient={() => (ambientEnabled = !ambientEnabled)}
          {lyricsVisible}
          onToggleLyrics={toggleLyrics}
          {focusMode}
          onToggleFocus={toggleFocus}
        />
      </div>
    </header>

    <div class="now-body">
      <div class="now-stage" class:with-lyrics={effectiveLyricsVisible && !effectiveFocusMode}>
        {#if !effectiveFocusMode}
          {#key track.id}
            <div
              class="now-track lw-enter"
              class:with-video={musicVideoStore.isLandscape}
              class:with-video-solo={musicVideoStore.isLandscape && !effectiveLyricsVisible}
              style:--lw-rise="9px"
            >
              <div class="now-cover">
                <AnimatedArtworkVideo
                  {active}
                  posterUrl={track.artworkUrl}
                  title={track.title}
                  artist={track.artist}
                  album={track.album}
                  onArtworkLoad={rememberCover}
                  videoUrls={albumVideoUrls}
                  {musicVideoUrl}
                  aspectRatio={(musicVideoStore.isVideoVisible ? musicVideoStore.aspectRatio : null) ?? '1 / 1'}
                  fit="cover"
                  maxEdge={1400}
                  radius={18}
                  class="w-full"
                />
              </div>
              <div class="now-meta">
                <h1>{display.title}<ExplicitBadge {track} /></h1>
                <p><ArtistLine artists={display.artists} class="" />{#if plays} · {plays}{/if}</p>
                {#if nextTrack}
                  <p class="now-next">
                    <strong>Up next</strong> <span>{nextTrack.title} · {nextTrack.artist}</span>
                  </p>
                {/if}
              </div>
            </div>
          {/key}
        {/if}

        {#if effectiveLyricsVisible}
          <div class="now-lyrics lw-route-enter">
            <KaraokeLyricsView fontSize={36} showHeaderControls={false} {active} />
          </div>
        {/if}
      </div>
    </div>
  {/if}

  {#if track && immersiveState.isImmersive}
    <ImmersivePlayerDock />
  {/if}
</div>

<style>
  .now-playing {
    position: relative;
    display: flex;
    height: 100%;
    flex-direction: column;
    overflow: hidden;
    background: var(--lw-bg);
  }

  .now-header { position: relative; z-index: 20; display: flex; align-items: center; justify-content: space-between; gap: 14px; padding: 17px clamp(18px, 3vw, 39px) 0; }
  .now-label { display: flex; align-items: center; gap: 8px; color: var(--lw-text-secondary); font-size: 12px; font-weight: 700; }
  .now-actions { display: flex; align-items: center; gap: 6px; }
  .now-body { position: relative; z-index: 10; display: grid; min-height: 0; flex: 1; }
  .now-stage {
    display: grid;
    width: min(100%, 1250px);
    min-height: 0;
    grid-template-columns: minmax(0, 1fr);
    place-items: center;
    gap: clamp(24px, 5.6vw, 88px);
    margin-inline: auto;
    padding: 13px clamp(24px, 5vw, 82px) 24px;
  }
  .now-stage.with-lyrics { grid-template-columns: minmax(0, 0.82fr) minmax(0, 1.18fr); }
  .now-track { width: min(100%, clamp(152px, 45vh, 490px)); min-width: 0; transition: width 420ms cubic-bezier(0.4, 0, 0.2, 1); }
  .now-track.with-video { width: min(100%, clamp(260px, 56vh, 620px)); }
  .now-track.with-video-solo { width: min(100%, clamp(320px, 72vh, 780px)); }
  .now-cover { overflow: hidden; border-radius: 18px; box-shadow: var(--lw-shadow-artwork); }
  .now-meta { margin-top: 13px; }
  .now-meta h1 {
    display: -webkit-box;
    overflow: hidden;
    font-size: clamp(24px, 3.2vw, 38px);
    font-weight: 700;
    letter-spacing: -0.02em;
    line-height: 1.08;
    overflow-wrap: anywhere;
    text-wrap: balance;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 2;
    line-clamp: 2;
  }
  .now-meta p { overflow: hidden; margin-top: 4px; color: var(--lw-text-secondary); font-size: 14px; text-overflow: ellipsis; white-space: nowrap; }
  .now-meta .now-next { display: flex; align-items: baseline; gap: 7px; margin-top: 10px; font-size: 11.5px; }
  .now-next strong { flex: none; color: var(--lw-text-primary); }
  .now-next span { overflow: hidden; text-overflow: ellipsis; }
  .now-lyrics { width: min(100%, 860px); height: 100%; min-height: 0; }
  .now-empty { position: relative; align-self: center; justify-self: center; max-width: 90%; padding: 22px 28px 50px; text-align: center; margin: auto; }
  .now-empty-icon { display: grid; width: 62px; height: 62px; place-items: center; margin: 0 auto 13px; border: 1px solid var(--lw-outline); border-radius: 16px; background: var(--lw-surface-raised); color: var(--lw-accent-ink); }
  .now-empty h1 { font-size: clamp(29px, 4vw, 46px); font-weight: 700; }
  .now-empty p { color: var(--lw-text-secondary); font-size: 14px; }
  .now-empty button { display: inline-flex; min-height: 38px; align-items: center; gap: 7px; margin-top: 17px; padding-inline: 13px; border-radius: 9px; background: var(--lw-accent); color: var(--lw-on-accent); cursor: pointer; font-weight: 700; }

  @media (max-height: 650px) {
    .now-track { width: min(100%, 38vh); }
    .now-meta { margin-top: 9px; }
  }
</style>
