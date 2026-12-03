export interface ArtworkCacheStats {
  objectCount: number;
  totalBytes: number;
}

export function formatStorageSize(bytes: number): string {
  const safe = Math.max(0, Number.isFinite(bytes) ? bytes : 0);
  if (safe < 1024) return `${Math.round(safe)} B`;
  if (safe < 1024 * 1024) return `${Math.round(safe / 1024)} KB`;
  if (safe < 1024 * 1024 * 1024) return `${(safe / (1024 * 1024)).toFixed(1)} MB`;
  return `${(safe / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

export function formatArtworkCacheSummary(stats: ArtworkCacheStats): string {
  const count = Math.max(0, Math.round(stats.objectCount));
  const bytes = Math.max(0, stats.totalBytes);
  if (count === 0 && bytes === 0) return 'No artwork cached yet.';
  const noun = count === 1 ? 'image' : 'images';
  return `${count} cached ${noun} · ${formatStorageSize(bytes)}`;
}
