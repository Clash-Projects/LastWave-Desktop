/** Keep a song's ID across playlist reorders and queue snapshots when it has no video ID or path. */
export function metadataTrackId(title: string, artist: string, album?: string, durationSec = 0): string {
  return 'metadata:' + JSON.stringify([
    title || 'Unknown Title',
    artist || 'Unknown Artist',
    album?.trim() || '',
    Math.max(0, Math.round(durationSec)),
  ]);
}
