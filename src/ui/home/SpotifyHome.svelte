<script module lang="ts">
  export interface SpotifyHomeItem {
    kind: string;
    id: string;
    name: string;
    subtitle: string;
    artworkUrl: string;
  }
  export interface SpotifyHomeSection {
    title: string;
    items: SpotifyHomeItem[];
  }
  // Spotify Home changes slowly: keep it for the session so returning to Home is instant.
  let cached: SpotifyHomeSection[] | null = null;
</script>

<script lang="ts">
  import { router } from '$src/app/router.svelte';
  import { ipcInvoke } from '$src/lib/ipc';
  import Artwork from '$src/ui/components/Artwork.svelte';
  import ShelfRail from '$src/ui/components/ShelfRail.svelte';
  import { goPlaylist } from '$src/ui/navigation/waveNav';
  import WaveEntrance from '$src/ui/theme/WaveEntrance.svelte';
  import WaveIcon from '$src/ui/theme/WaveIcon.svelte';
  import type { Snippet } from 'svelte';

  // Flutter `SpotifyHomeSlivers`: Spotify as the recommendation source replaces the YouTube Music
  // feed with Spotify's own Home sections (never blended), one row of cards per section.
  let { loading: loadingView, hero }: { loading: Snippet; hero?: Snippet } = $props();

  let sections = $state<SpotifyHomeSection[] | null>(cached);
  let failed = $state(false);

  async function load(force = false) {
    if (cached && !force) return;
    failed = false;
    sections = null;
    const res = await ipcInvoke<SpotifyHomeSection[]>('spotify_home').catch(() => null);
    if (res) {
      cached = res.filter((s) => s.items.length > 0);
      sections = cached;
    } else {
      failed = true;
    }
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

{#if failed || (sections && sections.length === 0)}
  <WaveEntrance index={2}>
    <section class="rounded-[14px] bg-[var(--lw-surface)] p-5">
      <h2 class="text-[16px] font-bold">Spotify Home didn't load</h2>
      <p class="mt-1 text-[13px] text-[var(--lw-text-secondary)]">
        Spotify sent nothing back. Retry, or sign in to Spotify again in Settings.
      </p>
      <button
        type="button"
        onclick={() => void load(true)}
        class="mt-3 inline-flex h-8 cursor-pointer items-center gap-1.5 rounded-[8px] bg-[var(--lw-accent)] px-3 text-[12px] font-bold text-[var(--lw-on-accent)]"
      >
        <WaveIcon name="refresh" size={13} /> Retry
      </button>
    </section>
  </WaveEntrance>
{:else if !sections}
  {@render loadingView()}
{:else}
  {@render hero?.()}
  {#each sections as section, i (`${section.title}-${i}`)}
    <WaveEntrance index={Math.min(i + 2, 6)}>
      <ShelfRail title={section.title}>
        {#each section.items as item (`${item.kind}-${item.id}`)}
          <button type="button" onclick={() => open(item)} class="group min-w-0 cursor-pointer text-left">
            <div
              class="relative aspect-square overflow-hidden transition-all duration-[110ms] ease-[var(--ease-wave)] group-hover:scale-[1.03] group-hover:shadow-[var(--lw-shadow-lift)] group-active:scale-[0.97] {item.kind ===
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
