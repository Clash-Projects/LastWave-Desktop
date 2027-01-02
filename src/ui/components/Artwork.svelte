<script module lang="ts">
  // Native lazy loading covers the <img>, but not our IPC lookup or detached preloader.
  const pending = new WeakMap<Element, () => void>();
  let observer: IntersectionObserver | undefined;

  function whenVisible(node: Element, start: () => void) {
    observer ??= new IntersectionObserver((entries) => {
      for (const { target, isIntersecting } of entries) {
        if (isIntersecting) pending.get(target)?.();
      }
    });
    const stop = () => {
      observer?.unobserve(node);
      pending.delete(node);
    };
    pending.set(node, () => {
      stop();
      start();
    });
    observer.observe(node);
    return stop;
  }
</script>

<script lang="ts">
  import { largerArtworkUrl, localArtworkUrl, sizedArtworkUrl, ytimgSdUrl } from '$src/lib/artworkUrl';
  import { ipcInvoke, isTauriRuntime } from '$src/lib/ipc';
  import WaveIcon from '$src/ui/theme/WaveIcon.svelte';

  interface Props {
    src?: string;
    alt?: string;
    label?: string;
    kind?: 'track' | 'album' | 'artist';
    artist?: string;
    album?: string;
    upgrade?: boolean;
    preserveAspect?: boolean;
    /** Fill and crop instead of squeezing; for large non-square panes. */
    cover?: boolean;
    highResolution?: boolean;
    maxEdge?: number;
    size?: number;
    radius?: number;
    circle?: boolean;
    shadow?: 'none' | 'lift' | 'artwork';
    class?: string;
    onArtworkLoad?: (url: string) => void;
  }

  // Session cache of studio-upgraded URLs & seen URLs so tiles swap instantaneously.
  const upgradedCache = new Map<string, string>();
  // A failed lookup (often a network blip) is retried after this, instead of leaving the
  // cover on initials for the rest of the session.
  const MISS_RETRY_MS = 120_000;
  const missedAt = new Map<string, number>();
  const shownUrls = new Set<string>();
  const UPGRADED_CAP = 500;

  function ytimgFallbackUrl(raw: string): string {
    const trimmed = raw.trim();
    if (!trimmed) return '';
    try {
      const parsed = new URL(trimmed);
      if (!parsed.hostname.endsWith('ytimg.com')) return '';
      const m = parsed.pathname.match(/^\/vi(?:_webp)?\/([\w-]{11})\/([^/]+)$/);
      if (!m) return '';
      const fallback = `https://i.ytimg.com/vi/${m[1]}/hqdefault.jpg`;
      return trimmed === fallback ? '' : fallback;
    } catch {
      return '';
    }
  }

  let {
    src = '',
    alt = '',
    label = '',
    kind = 'track',
    artist = '',
    album = '',
    upgrade = true,
    preserveAspect = false,
    cover = false,
    highResolution = false,
    maxEdge = 1024,
    size,
    radius = 12,
    circle = false,
    shadow = 'none',
    class: className = '',
    onArtworkLoad,
  }: Props = $props();

  let failedSizedPrimary = $state(false);
  let failedPrimary = $state(false);
  let failedLarger = $state(false);
  let failedResolved = $state(false);
  let failedYtSd = $state(false);
  let failedYtFallback = $state(false);
  let loaded = $state(false);
  let resolvedUrl = $state('');
  let baseSrc = $derived(localArtworkUrl(src.trim()));
  let largerUrl = $derived(highResolution ? largerArtworkUrl(baseSrc, maxEdge) : '');
  let sizedPrimaryUrl = $derived(!highResolution && baseSrc ? sizedArtworkUrl(baseSrc, size) : '');
  let ytSdUrl = $derived(highResolution && baseSrc ? ytimgSdUrl(baseSrc) : '');
  let ytFallbackUrl = $derived(baseSrc ? ytimgFallbackUrl(baseSrc) : '');
  let imgEl = $state<HTMLImageElement | null>(null);
  let tile = $state<HTMLDivElement | null>(null);
  let lastActiveUrl = '';

  let displayLabel = $derived((label || album || alt || artist || '').trim());

  let initials = $derived.by(() => {
    const parts = displayLabel.split(/\s+/).filter(Boolean);
    if (parts.length === 0) return '';
    if (parts.length === 1) {
      return parts[0].slice(0, 2).toUpperCase();
    }
    return `${parts[0][0] ?? ''}${parts[1][0] ?? ''}`.toUpperCase();
  });

  // Deterministic low-saturation duo-tone hue matching OG Artwork (_fallback).
  let fallbackHue = $derived.by(() => {
    if (!displayLabel) return 215;
    let hash = 0;
    for (let i = 0; i < displayLabel.length; i++) {
      hash = (hash * 31 + displayLabel.charCodeAt(i)) | 0;
    }
    return Math.abs(hash) % 360;
  });

  function isOfficialUrl(url: string): boolean {
    const lower = url.toLowerCase();
    return (
      lower.includes('mzstatic.com') ||
      lower.includes('dzcdn.net') ||
      lower.includes('scdn.co') ||
      lower.includes('qobuz.com') ||
      lower.includes('resources.tidal.com') ||
      lower.includes('lastfm.freetls.fastly.net') ||
      lower.includes('lh3.googleusercontent.com') ||
      lower.includes('yt3.googleusercontent.com') ||
      lower.includes('yt3.ggpht.com') ||
      lower.startsWith('asset:') ||
      lower.startsWith('data:')
    );
  }

  $effect(() => {
    const currentSrc = src;
    const currentKind = kind;
    const currentLabel = label || alt;
    const currentArtist = artist;
    const currentAlbum = album;
    const isHighRes = highResolution;
    const heroMaxEdge = maxEdge;
    const targetSize = size;
    const verifiedCover = isHighRes && ((currentKind === 'track' && Boolean(currentArtist)) || currentKind === 'album');
    const formatResolved = (url: string) =>
      isHighRes ? (largerArtworkUrl(url, heroMaxEdge) || localArtworkUrl(url)) : sizedArtworkUrl(url, targetSize);

    failedSizedPrimary = false;
    failedPrimary = false;
    failedLarger = false;
    failedResolved = false;
    failedYtSd = false;
    failedYtFallback = false;
    resolvedUrl = '';

    if (!upgrade || !isTauriRuntime() || !currentLabel || (!verifiedCover && isOfficialUrl(currentSrc))) {
      return;
    }

    const cacheKey = `${verifiedCover ? 'verified-track' : currentKind}|${currentLabel.toLowerCase()}|${currentArtist.toLowerCase()}|${currentAlbum.toLowerCase()}`;
    const cached = upgradedCache.get(cacheKey);
    if (cached !== undefined) {
      resolvedUrl = formatResolved(cached);
      return;
    }
    const missed = missedAt.get(cacheKey);
    if (missed !== undefined && Date.now() - missed < MISS_RETRY_MS) return;

    const lookup = () =>
      currentKind === 'artist'
        ? ipcInvoke<{ artworkUrl?: string } | null>('artwork_resolve_artist', { artist: currentLabel })
        : currentKind === 'album'
          ? ipcInvoke<{ artworkUrl?: string } | null>('artwork_resolve_album', {
              album: currentAlbum || currentLabel,
              artist: currentArtist,
            })
          : ipcInvoke<{ artworkUrl?: string } | null>('artwork_resolve_track', {
              title: currentLabel,
              artist: currentArtist,
              album: currentAlbum || null,
              verified: verifiedCover || undefined,
            });

    let cancelled = false;
    let preloader: HTMLImageElement | undefined;
    const resolveCover = () => lookup()
      .then((res) => {
        if (cancelled) return;
        const url = res?.artworkUrl?.trim() ?? '';
        if (!url) {
          if (missedAt.size >= UPGRADED_CAP) missedAt.clear();
          missedAt.set(cacheKey, Date.now());
          return;
        }
        missedAt.delete(cacheKey);
        if (upgradedCache.size >= UPGRADED_CAP) {
          const oldest = upgradedCache.keys().next().value;
          if (oldest !== undefined) upgradedCache.delete(oldest);
        }
        upgradedCache.set(cacheKey, url);
        const rawUrl = localArtworkUrl(url);
        let targetUrl = formatResolved(url);
        const image = new Image();
        preloader = image;
        image.referrerPolicy = 'no-referrer';
        image.onload = () => {
          preloader = undefined;
          if (!cancelled && !failedResolved) resolvedUrl = targetUrl;
        };
        image.onerror = () => {
          if (cancelled || failedResolved || !rawUrl || rawUrl === targetUrl) {
            preloader = undefined;
            return;
          }
          targetUrl = rawUrl;
          image.src = rawUrl;
        };
        image.src = targetUrl;
      })
      .catch(() => {});

    let stop: (() => void) | undefined;
    if (isHighRes || typeof IntersectionObserver === 'undefined') void resolveCover();
    else if (tile) stop = whenVisible(tile, resolveCover);

    return () => {
      cancelled = true;
      stop?.();
      if (preloader) {
        preloader.onload = preloader.onerror = null;
        preloader.removeAttribute('src');
      }
    };
  });

  let activeUrl = $derived.by(() => {
    if (resolvedUrl && !failedResolved) return resolvedUrl;
    if (largerUrl && !failedLarger) return largerUrl;
    if (ytSdUrl && ytSdUrl !== baseSrc && ytSdUrl !== largerUrl && !failedYtSd && failedLarger) return ytSdUrl;
    if (sizedPrimaryUrl && sizedPrimaryUrl !== baseSrc && !failedSizedPrimary) return sizedPrimaryUrl;
    if (baseSrc && !failedPrimary) return baseSrc;
    if (ytFallbackUrl && ytFallbackUrl !== baseSrc && !failedYtFallback) return ytFallbackUrl;
    return '';
  });

  $effect(() => {
    const url = activeUrl;
    if (url !== lastActiveUrl) {
      lastActiveUrl = url;
      loaded = Boolean(url && (shownUrls.has(url) || (imgEl?.complete && imgEl.naturalWidth > 0)));
    } else if (url && imgEl?.complete && imgEl.naturalWidth > 0) {
      loaded = true;
    }
  });

  let skipFade = $derived((size ?? 64) <= 56 || Boolean(resolvedUrl) || (activeUrl ? shownUrls.has(activeUrl) : false));

  let shadowStyle = $derived(
    shadow === 'artwork'
      ? 'var(--lw-shadow-artwork)'
      : shadow === 'lift'
        ? 'var(--lw-shadow-lift)'
        : undefined
  );

  function handleError() {
    if (resolvedUrl && !failedResolved && activeUrl === resolvedUrl) {
      failedResolved = true;
    } else if (largerUrl && !failedLarger && activeUrl === largerUrl) {
      failedLarger = true;
    } else if (ytSdUrl && !failedYtSd && activeUrl === ytSdUrl) {
      failedYtSd = true;
    } else if (sizedPrimaryUrl && sizedPrimaryUrl !== baseSrc && !failedSizedPrimary && activeUrl === sizedPrimaryUrl) {
      failedSizedPrimary = true;
    } else if (baseSrc && !failedPrimary && activeUrl === baseSrc) {
      failedPrimary = true;
    } else {
      failedYtFallback = true;
    }
  }
</script>

<div
  bind:this={tile}
  data-lw="artwork"
  class="relative shrink-0 overflow-hidden bg-[var(--lw-surface-overlay)] {className}"
  style:width={preserveAspect ? (activeUrl && loaded ? 'auto' : size ? `${size}px` : undefined) : size ? `${size}px` : undefined}
  style:height={size ? `${size}px` : undefined}
  style:border-radius={circle ? '999px' : `${radius}px`}
  style:box-shadow={shadowStyle}
>
  {#if activeUrl}
    <img
      bind:this={imgEl}
      src={activeUrl}
      {alt}
      referrerpolicy="no-referrer"
      loading={highResolution ? 'eager' : 'lazy'}
      decoding="async"
      onload={(event) => {
        const img = event.currentTarget as HTMLImageElement;
        // ytimg answers a missing hq720/maxres with a 120x90 grey placeholder, not an error.
        if (img.naturalWidth === 120 && img.naturalHeight === 90 && activeUrl?.includes('ytimg.com')) {
          handleError();
          return;
        }
        loaded = true;
        if (activeUrl) {
          if (shownUrls.size >= UPGRADED_CAP) {
            const first = shownUrls.values().next().value;
            if (first !== undefined) shownUrls.delete(first);
          }
          shownUrls.add(activeUrl);
        }
        onArtworkLoad?.((event.currentTarget as HTMLImageElement).currentSrc);
      }}
      onerror={handleError}
      class={preserveAspect ? 'block h-full w-auto max-w-none' : `h-full w-full ${cover ? 'object-cover' : 'object-fill'}`}
      style:opacity={skipFade || loaded ? 1 : 0}
      style:transition={skipFade ? 'none' : 'opacity var(--lw-motion-normal) var(--ease-wave)'}
    />
  {:else}
    <div
      class="art-fallback flex h-full w-full flex-col items-center justify-center select-none"
      style:--art-hue={fallbackHue}
    >
      {#if initials}
        <span
          class="font-bold leading-none tracking-[-0.02em]"
          style:font-size="{size ? Math.max(10, Math.round(size * 0.24)) : 16}px"
        >
          {initials}
        </span>
      {:else}
        <WaveIcon name="music" size={size ? Math.max(14, Math.round(size * 0.3)) : 24} />
      {/if}
      <span
        class="art-fallback-bar rounded-[2px]"
        style:margin-top="{size ? Math.max(2, Math.round(size * 0.06)) : 4}px"
        style:width="{size ? Math.max(10, Math.round(size * 0.22)) : 16}px"
      ></span>
    </div>
  {/if}
</div>

<style>
  .art-fallback {
    background: linear-gradient(
      135deg,
      hsl(var(--art-hue) 22% 22%),
      hsl(calc(var(--art-hue) + 28) 26% 14%)
    );
    color: rgba(255, 255, 255, 0.82);
  }

  .art-fallback-bar {
    height: 2px;
    background: currentColor;
    opacity: 0.42;
  }

  :global(:root[data-theme='light']) .art-fallback {
    background: linear-gradient(
      135deg,
      hsl(var(--art-hue) 28% 82%),
      hsl(calc(var(--art-hue) + 28) 30% 72%)
    );
    color: rgba(0, 0, 0, 0.62);
  }
</style>
