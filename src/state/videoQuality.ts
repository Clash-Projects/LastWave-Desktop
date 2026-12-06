export interface MusicVideoStreamOption {
  label: string;
  height: number;
  bitrate: number;
  url: string;
  mimeType: string;
  requestHeaders?: Record<string, string>;
}

/**
 * Picks the stream matching `preferredHeight`, or steps down to the closest
 * lower resolution if the exact height is unavailable.
 *
 * When `preferredHeight <= 0` ("Auto"), returns the highest available stream.
 * If every available stream is taller than `preferredHeight`, falls back to the
 * lowest available stream so playback still succeeds.
 */
export function pickVideoStreamForQuality<T extends Pick<MusicVideoStreamOption, 'height' | 'bitrate' | 'url'>>(
  streams: readonly T[],
  preferredHeight: number,
  failedUrls?: ReadonlySet<string>
): T | null {
  const candidates = streams.filter((s) => s.url && !failedUrls?.has(s.url));
  if (candidates.length === 0) return null;

  const sorted = [...candidates].sort((a, b) => {
    if (b.height !== a.height) return b.height - a.height;
    return b.bitrate - a.bitrate;
  });

  if (preferredHeight <= 0) {
    // Auto: the largest stream the screen can show; 4K on a 1080p panel is 4x the decode for nothing.
    if (typeof window === 'undefined' || !window.screen?.height) return sorted[0];
    const screenH = Math.round(Math.min(window.screen.width, window.screen.height) * (window.devicePixelRatio || 1));
    return sorted.find((s) => s.height <= screenH + 16) ?? sorted[sorted.length - 1];
  }

  const exactOrLower = sorted.find((s) => s.height <= preferredHeight);
  return exactOrLower ?? sorted[sorted.length - 1];
}

export function formatVideoQualityLabel(height: number): string {
  if (height <= 0) return 'Auto';
  if (height >= 2160) return '2160p (4K)';
  return `${height}p`;
}
