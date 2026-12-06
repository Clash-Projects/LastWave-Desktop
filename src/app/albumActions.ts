import { ipcInvoke, isTauriRuntime } from '$src/lib/ipc';
import { featuresStore } from '$src/state/features.svelte';
import { libraryStore, mapYtTrack } from '$src/state/library.svelte';
import { playerStore } from '$src/state/player.svelte';
import type { Album, Track } from '$src/state/types';

export type AlbumAction = 'play' | 'shuffle' | 'next' | 'queue' | 'download';

async function albumTracks(album: Album): Promise<Track[]> {
  const cached = libraryStore.tracksByIds(album.trackIds);
  if (cached.length > 0 && cached.length === album.trackIds.length) return cached;
  if (!isTauriRuntime()) return cached;
  const result = await ipcInvoke<{
    browseId: string;
    title: string;
    tracks: Parameters<typeof mapYtTrack>[0][];
  } | null>('yt_browse_album', { browseId: album.id, limit: 100 });
  if (!result?.tracks?.length) return cached;
  const tracks = result.tracks.map((song) => mapYtTrack({
    ...song,
    album: song.album || result.title || album.title,
    albumBrowseId: song.albumBrowseId || (!song.album || song.album === (result.title || album.title) ? result.browseId || album.id : undefined),
  }));
  libraryStore.upsertTracks(tracks);
  libraryStore.upsertAlbums([{ ...album, trackIds: tracks.map((track) => track.id) }]);
  return tracks;
}

export async function runAlbumAction(album: Album, action: AlbumAction) {
  try {
    const tracks = await albumTracks(album);
    if (tracks.length === 0) {
      featuresStore.showToast({ title: 'No tracks available', subtitle: album.title, severity: 'warning' });
      return;
    }
    if (action === 'play' || action === 'shuffle') {
      const ordered = [...tracks];
      if (action === 'shuffle') {
        for (let index = ordered.length - 1; index > 0; index -= 1) {
          const randomIndex = Math.floor(Math.random() * (index + 1));
          [ordered[index], ordered[randomIndex]] = [ordered[randomIndex], ordered[index]];
        }
      }
      playerStore.playTrack(ordered[0], ordered);
      return;
    }
    if (action === 'next') playerStore.playNextAll(tracks);
    else if (action === 'queue') playerStore.addToQueueAll(tracks);
    else tracks.forEach((track) => libraryStore.enqueueDownload(track));
    featuresStore.showToast({
      title: action === 'next' ? 'Playing next' : action === 'queue' ? 'Added to queue' : `Queued ${tracks.length} tracks for offline playback`,
      subtitle: album.title,
      severity: 'success',
    });
  } catch {
    featuresStore.showToast({ title: "Couldn't load this album", subtitle: album.title, severity: 'warning' });
  }
}
