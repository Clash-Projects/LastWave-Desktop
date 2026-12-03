function bucketPx(target: number): number {
  if (target <= 96) return 96;
  if (target <= 160) return 160;
  if (target <= 320) return 320;
  if (target <= 600) return 600;
  if (target <= 1024) return 1024;
  return target <= 1400 ? 1400 : 2000;
}

/**
 * Rewrites known artwork CDN URLs (Apple, Google/YouTube, ytimg) to a
 * resolution bucket appropriate for `displaySize` CSS pixels.
 */
export function sizedArtworkUrl(raw: string, displaySize?: number): string {
  const url = localArtworkUrl(raw.trim());
  if (!url) return '';
  const px = bucketPx((displaySize ?? 160) * 2);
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
    const id = px <= 96 ? 'ab67616d00004851' : px <= 320 ? 'ab67616d00001e02' : px <= 640 ? 'ab67616d0000b273' : 'ab67616d000082c1';
    return url.replace(/ab67616d0000(?:b273|1e02|4851)|ab67616d000082c1/, id);
  }
  if (url.includes('googleusercontent.com') || url.includes('ggpht.com')) {
    const qIdx = url.search(/[?#]/);
    const pathPart = qIdx >= 0 ? url.slice(0, qIdx) : url;
    const tail = qIdx >= 0 ? url.slice(qIdx) : '';
    const nextPath = pathPart.replace(/=w\d+-h\d+(?:-l\d+)?(?:-rj)?$/, `=w${px}-h${px}-l90-rj`);
    if (nextPath !== pathPart) return `${nextPath}${tail}`;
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
 * Covers extracted from local files are stored as `<app data>/local_art/<hash>.jpg` paths, which
 * the webview can't load; serve them through the app's `lwart` protocol instead.
 */
export function localArtworkUrl(url: string): string {
  const m = /[\\/]local_art[\\/]([0-9a-f]+\.(?:jpg|png))$/i.exec(url);
  if (!m) return url;
  const windows = typeof navigator !== 'undefined' && /Windows/.test(navigator.userAgent);
  return windows ? `http://lwart.localhost/${m[1]}` : `lwart://localhost/${m[1]}`;
}
