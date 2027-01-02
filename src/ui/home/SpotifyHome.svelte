<script lang="ts">
  import { router } from '$src/app/router.svelte';
  import { mapYtTrack } from '$src/state/library.svelte';
  import type { Track } from '$src/state/types';
  import Artwork from '$src/ui/components/Artwork.svelte';
  import ShelfRail from '$src/ui/components/ShelfRail.svelte';
  import { goPlaylist } from '$src/ui/navigation/waveNav';
  import WaveEntrance from '$src/ui/theme/WaveEntrance.svelte';
  import WaveIcon from '$src/ui/theme/WaveIcon.svelte';
  import type { Snippet } from 'svelte';
  import HomeSpotlight from './HomeSpotlight.svelte';
  import { loadSpotifyHome, type SpotifyHomeFeed, type SpotifyHomeItem } from './spotifyHome';

  let { loading: loadingView }: { loading: Snippet } = $props();

  let home = $state.raw<SpotifyHomeFeed | null>();
  let queue = $state.raw<Track[]>();

  async function load() {
    home = undefined;
    const feed = await loadSpotifyHome();
    home = feed;
    if (!feed?.playlist) return;
    // Spotify supplies metadata only. Leave videoId empty for the normal playback resolver.
    const playlistId = feed.playlist.id;
    queue = (await feed.tracks).map((row, index) => ({
      ...mapYtTrack({ ...row, title: row.name, videoId: '' }),
      id: `sp:${playlistId}:${index}`,
    }));
  }

  $effect(() => {
    void load();
  });

  /** Playlists open in the app; albums and artists play through the app's own catalogue (search). */
  function open(item: SpotifyHomeItem) {
    if (item.kind === 'playlist') {
      goPlaylist(item.id, 'spotify');
      return;
    }
    const q = item.kind === 'album' && item.subtitle ? `${item.name} ${item.subtitle}` : item.name;
    router.navigate(`/search/${encodeURIComponent(q)}`);
  }
</script>

{#if home === null}
  <WaveEntrance index={2}>
    <section class="rounded-[14px] bg-[var(--lw-surface)] p-5">
      <h2 class="text-[16px] font-bold">Spotify Home didn't load</h2>
      <p class="mt-1 text-[13px] text-[var(--lw-text-secondary)]">
        Spotify sent nothing back. Retry, or sign in to Spotify again in Settings.
      </p>
      <button
        type="button"
        onclick={() => void load()}
        class="mt-3 inline-flex h-8 cursor-pointer items-center gap-1.5 rounded-[8px] bg-[var(--lw-accent)] px-3 text-[12px] font-bold text-[var(--lw-on-accent)]"
      >
        <WaveIcon name="refresh" size={13} /> Retry
      </button>
    </section>
  </WaveEntrance>
{:else if !home}
  {@render loadingView()}
{:else}
  {#if home.playlist && !queue}
    <div class="h-[188px] rounded-[12px] bg-[var(--lw-surface)] sm:h-[208px]" role="status" aria-label="Loading Spotify playlist"></div>
  {:else if queue?.length && home.playlist}
    <WaveEntrance index={1}>
      <HomeSpotlight track={queue[0]} {queue} kicker={`From ${home.playlist.name} on Spotify`} />
    </WaveEntrance>
  {/if}
  {#each home.sections as section, i (`${section.title}-${i}`)}
    <WaveEntrance index={Math.min(i + 2, 6)}>
      <ShelfRail title={section.title}>
        {#each section.items as item (`${item.kind}-${item.id}`)}
          <button type="button" onclick={() => open(item)} class="group min-w-0 cursor-pointer text-left">
            <div
              class="relative aspect-square overflow-hidden {item.kind ===
              'artist'
                ? 'rounded-full'
                : 'rounded-[12px]'}"
            >
              <Artwork
                src={item.artworkUrl}
                label={item.name}
                artist={item.subtitle}
                kind={item.kind === 'artist' ? 'artist' : 'album'}
                alt={item.name}
                class="h-full w-full"
                radius={item.kind === 'artist' ? 999 : 12}
              />
            </div>
            <div class="mt-2 truncate text-[13px] font-semibold {item.kind === 'artist' ? 'text-center' : ''}">{item.name}</div>
            <div class="truncate text-[11.5px] text-[var(--lw-text-secondary)] {item.kind === 'artist' ? 'text-center' : ''}">
              {item.subtitle}
            </div>
          </button>
        {/each}
      </ShelfRail>
    </WaveEntrance>
  {/each}
{/if}
