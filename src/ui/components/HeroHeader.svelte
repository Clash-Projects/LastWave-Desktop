<script lang="ts">
  import type { Snippet } from 'svelte';
  import WaveIcon from '$src/ui/theme/WaveIcon.svelte';
  import Artwork from './Artwork.svelte';

  interface Props {
    overline?: string;
    title: string;
    subtitle?: string;
    meta?: string;
    artworkUrl?: string;
    fallbackKind?: 'track' | 'album' | 'artist';
    fallbackLabel?: string;
    fallbackArtist?: string;
    fallbackAlbum?: string;
    circleArt?: boolean;
    onArtworkClick?: () => void;
    artworkActionLabel?: string;
    actions?: Snippet;
  }

  let {
    overline,
    title,
    subtitle,
    meta,
    artworkUrl,
    fallbackKind,
    fallbackLabel,
    fallbackArtist,
    fallbackAlbum,
    circleArt = false,
    onArtworkClick,
    artworkActionLabel = 'Edit cover art',
    actions,
  }: Props = $props();

  let hasDirectArt = $derived(Boolean(artworkUrl));
  let artKind = $derived(hasDirectArt ? (circleArt ? 'artist' : 'album') : (fallbackKind ?? (circleArt ? 'artist' : 'album')));
  let artLabel = $derived(hasDirectArt ? title : (fallbackLabel || title));
  let artArtist = $derived(hasDirectArt ? (circleArt ? title : subtitle ?? '') : (fallbackArtist ?? (circleArt ? title : subtitle ?? '')));
  let artAlbum = $derived(hasDirectArt ? '' : (fallbackAlbum ?? ''));
</script>

<header data-lw="hero-header" class="flex flex-col items-start gap-3 pb-5 sm:flex-row sm:items-end sm:gap-5">
  {#if artworkUrl !== undefined}
    {#if onArtworkClick}
      <button
        type="button"
        onclick={onArtworkClick}
        aria-label={artworkActionLabel}
        class="hero-art group relative shrink-0 cursor-pointer rounded-[12px] text-left focus-visible:outline-2"
      >
        <Artwork
          src={artworkUrl}
          label={artLabel}
          kind={artKind}
          artist={artArtist}
          album={artAlbum}
          highResolution
          maxEdge={1024}
          preserveAspect={!circleArt}
          alt={title}
          size={168}
          radius={12}
          circle={circleArt}
          shadow="artwork"
          class={!circleArt ? 'max-w-[260px]' : ''}
        />
        <span
          class="pointer-events-none absolute inset-0 flex items-center justify-center rounded-[12px] bg-black/45 opacity-0 transition-opacity duration-[150ms] group-hover:opacity-100 group-focus-visible:opacity-100"
        >
          <span class="inline-flex items-center gap-1.5 rounded-full bg-black/70 px-3 py-1.5 text-[12px] font-semibold text-white">
            <WaveIcon name="edit" size={13} /> Edit
          </span>
        </span>
      </button>
    {:else}
      <div class="hero-art shrink-0">
        <Artwork
          src={artworkUrl}
          label={artLabel}
          kind={artKind}
          artist={artArtist}
          album={artAlbum}
          highResolution
          maxEdge={1024}
          preserveAspect={!circleArt}
          alt={title}
          size={168}
          radius={12}
          circle={circleArt}
          shadow="artwork"
          class={!circleArt ? 'max-w-[260px]' : ''}
        />
      </div>
    {/if}
  {/if}
  <div class="hero-copy min-w-0 flex-1">
    {#if overline}
      <div class="text-[10.5px] font-bold tracking-[1px] text-[var(--lw-accent-ink)] uppercase">
        {overline}
      </div>
    {/if}
    <h1 class="mt-1 line-clamp-2 text-[22px] font-bold tracking-[-0.4px] leading-[1.15] text-[var(--lw-text-primary)]">
      {title}
    </h1>
    {#if subtitle}
      <p class="mt-1 max-w-[680px] text-[13px] text-[var(--lw-text-secondary)]">{subtitle}</p>
    {/if}
    {#if meta}
      <div class="mt-1 text-[12px] text-[var(--lw-text-secondary)]">{meta}</div>
    {/if}
    {#if actions}
      <div class="hero-actions mt-3 flex flex-wrap items-center gap-2">
        {@render actions()}
      </div>
    {/if}
  </div>
</header>

<style>
  @keyframes hero-art-in {
    from {
      opacity: 0;
      transform: translate3d(0, calc(8px * var(--lw-motion-factor, 1)), 0) scale(calc(1 - 0.04 * var(--lw-motion-factor, 1)));
    }
    to {
      opacity: 1;
      transform: none;
    }
  }

  .hero-art {
    animation: hero-art-in var(--lw-motion-slow) var(--ease-wave) backwards;
  }

  .hero-copy {
    animation: lw-entrance var(--lw-motion-slow) var(--ease-wave) 35ms backwards;
    --lw-rise: 10px;
  }

  .hero-actions {
    animation: lw-entrance var(--lw-motion-normal) var(--ease-wave) 75ms backwards;
    --lw-rise: 6px;
  }

  @media (prefers-reduced-motion: reduce) {
    .hero-art,
    .hero-copy,
    .hero-actions {
      animation: none;
    }
  }

  :global(:root[data-reduced-motion]) .hero-art,
  :global(:root[data-reduced-motion]) .hero-copy,
  :global(:root[data-reduced-motion]) .hero-actions {
    animation: none;
  }
</style>
