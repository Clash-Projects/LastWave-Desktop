function bucketPx(target: number): number {
  if (target <= 96) return 96;
  if (target <= 160) return 160;
  if (target <= 320) return 320;
  if (target <= 480) return 480;
  if (target <= 600) return 600;
  if (target <= 1024) return 1024;
  return target <= 1400 ? 1400 : 2000;
}

/** Device pixels per CSS pixel (screen scale x UI zoom); 2 outside a browser. */
function deviceScale(): number {
  if (typeof window === 'undefined' || !window.devicePixelRatio) return 2;
  const zoom = parseFloat(document.documentElement.style.getPropertyValue('--lw-ui-scale')) || 1;
  // Decoded size grows with the square of the edge: fetch what the screen shows, not a fixed 2x.
  return Math.max(1, window.devicePixelRatio * zoom);
}

/**
 * Rewrites known artwork CDN URLs (Apple, Google/YouTube, ytimg) to a
 * resolution bucket appropriate for `displaySize` CSS pixels.
 */
export function sizedArtworkUrl(raw: string, displaySize?: number): string {
  const url = localArtworkUrl(raw.trim());
  if (!url) return '';
  const px = bucketPx((displaySize ?? 240) * deviceScale());
  if (url.includes('mzstatic.com') || url.includes('apple.com')) {
    return url
      .replace(/\d+x\d+bb/, `${px}x${px}bb`)
      .replace('{w}', String(px))
      .replace('{h}', String(px))
      .replace('{f}', 'jpg');
  }
  // Catalog covers are stored at their largest (Deezer 1900, Spotify 2000): request only what fits.
  if (url.includes('dzcdn.net') || url.includes('deezer.com')) {
    return url.replace(/(\/images\/(?:cover|artist)\/[0-9a-f]+\/)\d+x\d+-/, `$1${Math.min(px, 1900)}x${Math.min(px, 1900)}-`); // 2000 → 403
  }
  if (url.includes('scdn.co') || url.includes('spotifycdn.com')) {
    const id = px <= 96 ? 'ab67616d00004851' : px <= 300 ? 'ab67616d00001e02' : px <= 640 ? 'ab67616d0000b273' : 'ab67616d000082c1';
    return url.replace(/ab67616d0000(?:b273|1e02|4851)|ab67616d000082c1/, id);
  }
  if (url.includes('googleusercontent.com') || url.includes('ggpht.com')) {
    const qIdx = url.search(/[?#]/);
    const pathPart = qIdx >= 0 ? url.slice(0, qIdx) : url;
    const tail = qIdx >= 0 ? url.slice(qIdx) : '';
    const nextPath = pathPart.replace(/=w\d+-h\d+([^?#]*)$/, (_m, flags: string) => {
      const crop = flags.includes('-c') ? '-c' : '';
      return `=w${px}-h${px}${crop}-l95-rj`;
    });
    if (nextPath !== pathPart) return `${nextPath}${tail}`;
    const sPath = pathPart.replace(/=s\d+([^?#]*)$/, (_m, flags: string) => {
      const crop = flags.includes('-c') ? '-c' : '';
      return `=s${px}${crop}`;
    });
    if (sPath !== pathPart) return `${sPath}${tail}`;
    const slashPath = pathPart.replace(/\/w\d+-h\d+\//, `/w${px}-h${px}/`);
    if (slashPath !== pathPart) return `${slashPath}${tail}`;
    return url;
  }
  if (url.includes('ytimg.com') && px < 300 && url.includes('hqdefault')) {
    return url.replace('hqdefault', 'mqdefault');
  }
  return url;
}

/**
 * Normalizes known artwork CDN URLs to a crisp HD target edge (`maxEdge`, e.g. 1024 for
 * Spotlight/Hero or 1600 for Full Bleed) so tiny thumbnails upscale and 3000px masters don't
 * decode 36 MB RGBA bitmaps unnecessarily. Returns `''` if no rewrite is needed.
 */
export function largerArtworkUrl(raw: string, maxEdge = 1600): string {
  const trimmed = raw.trim();
  if (!trimmed) return '';
  const normalized = trimmed.startsWith('//') ? `https:${trimmed}` : trimmed;
  let url: URL;
  try {
    url = new URL(normalized);
  } catch {
    return '';
  }
  if (url.protocol !== 'https:') return '';
  const host = url.hostname.toLowerCase();
  const originalPath = url.pathname;
  const target = Math.max(600, Math.min(2000, Math.round(maxEdge)));

  if (host.endsWith('googleusercontent.com') || host.endsWith('ggpht.com')) {
    url.pathname = originalPath.replace(
      /=w(\d+)-h(\d+)([^?#]*)$/,
      (sz, width, height, flags: string) => {
        const crop = flags.includes('-c') ? '-c' : '';
        return Math.min(Number(width), Number(height)) !== target || !flags.includes('-l95')
          ? `=w${target}-h${target}${crop}-l95-rj`
          : sz;
      }
    );
    if (url.pathname === originalPath) {
      url.pathname = originalPath
        .replace(/=s(\d+)([^?#]*)$/, (sz, dimension, flags: string) => {
          const crop = flags.includes('-c') ? '-c' : '';
          return Number(dimension) !== target ? `=s${target}${crop}` : sz;
        })
        .replace(/\/w(\d+)-h(\d+)\//, (sz, width, height) =>
          Math.min(Number(width), Number(height)) !== target ? `/w${target}-h${target}/` : sz
        );
    }
  } else if (host.endsWith('.mzstatic.com') || host === 'mzstatic.com' || host.endsWith('.apple.com')) {
    url.pathname = originalPath
      .replace(/\/(\d+)x(\d+)([a-z]*)(?=\.)/i, (sz, width, height, format) =>
        Math.min(Number(width), Number(height)) !== target ? `/${target}x${target}${format}` : sz
      )
      .replace('{w}', String(target))
      .replace('{h}', String(target))
      .replace('{f}', 'jpg');
  } else if (host.endsWith('.dzcdn.net') || host === 'dzcdn.net' || host.endsWith('.deezer.com')) {
    const dzTarget = Math.min(target, 1900); // Deezer caps covers at 1900; 2000 returns 403.
    url.pathname = originalPath.replace(
      /(\/images\/(?:cover|artist)\/[0-9a-f]+\/)(\d+)x(\d+)-/i,
      (sz, prefix, width, height) =>
        Math.min(Number(width), Number(height)) !== dzTarget ? `${prefix}${dzTarget}x${dzTarget}-` : sz
    );
  } else if (host.endsWith('.scdn.co') || host === 'scdn.co' || host.endsWith('.spotifycdn.com')) {
    url.pathname = originalPath.replace(/ab67616d0000(?:b273|1e02|4851)/, 'ab67616d000082c1');
  } else if (host.endsWith('.qobuz.com') || host === 'qobuz.com') {
    url.pathname = originalPath.replace(/_(\d+)\.jpg$/i, (sz, dim) => (Number(dim) < target ? '_max.jpg' : sz));
  } else if (host.endsWith('.ytimg.com') || host === 'ytimg.com') {
    url.pathname = originalPath.replace(/\/(?:default|mqdefault|hqdefault|sddefault)(?=\.)/, '/maxresdefault');
  }

  return url.pathname === originalPath ? '' : url.href;
}

/** 640x480 YouTube video thumbnail fallback when `maxresdefault.jpg` is missing. */
export function ytimgSdUrl(raw: string): string {
  const trimmed = raw.trim();
  if (!trimmed) return '';
  try {
    const parsed = new URL(trimmed);
    if (!parsed.hostname.endsWith('ytimg.com')) return '';
    const m = parsed.pathname.match(/^\/vi(?:_webp)?\/([\w-]{11})\/([^/]+)$/);
    if (!m) return '';
    const sd = `https://i.ytimg.com/vi/${m[1]}/sddefault.jpg`;
    return trimmed === sd ? '' : sd;
  } catch {
    return '';
  }
}

/**
 * Covers extracted from local files are stored as `<app data>/local_art/<hash>.jpg` paths, which
 * the webview can't load; serve them through the app's `lwart` protocol instead.
 */
export function localArtworkUrl(url: string): string {
  const m = /[\\/]local_art[\\/]([0-9a-f]+\.(?:jpg|png))$/i.exec(url);
  if (!m) return url;
  const windows = typeof navigator !== 'undefined' && /Windows/.test(navigator.userAgent);
  return windows ? `http://lwart.localhost/${m[1]}` : `lwart://localhost/${m[1]}`;
}
