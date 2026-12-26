import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  downloadEntryKey,
  downloadFallbackTrack,
  downloadStatusLabel,
  isActiveDownload,
  mapBackendDownloadEntry,
  mapDownloadStatus,
} from './downloadsHelper.ts';

test('downloadEntryKey matches Rust artist|title normalized format', () => {
  assert.equal(downloadEntryKey('  Starboy ', ' The Weeknd '), 'the weeknd|starboy');
});

test('mapDownloadStatus maps Rust done/error/downloading/queued values accurately', () => {
  assert.equal(mapDownloadStatus('done'), 'completed');
  assert.equal(mapDownloadStatus('completed'), 'completed');
  assert.equal(mapDownloadStatus('error'), 'failed');
  assert.equal(mapDownloadStatus('failed'), 'failed');
  assert.equal(mapDownloadStatus('downloading'), 'downloading');
  assert.equal(mapDownloadStatus('queued'), 'queued');
  assert.equal(mapDownloadStatus(undefined), 'queued');
});

test('mapBackendDownloadEntry maps Rust DownloadEntry fields including filePath, key, badge, and error', () => {
  const done = mapBackendDownloadEntry({
    key: 'daft punk|veridis quo',
    title: 'Veridis Quo',
    artist: 'Daft Punk',
    status: 'done',
    progress: 1.0,
    badge: 'FLAC 24-bit',
    filePath: 'C:/Music/Veridis Quo.flac',
    artworkUrl: 'https://example.com/art.jpg',
  });
  assert.equal(done.trackId, 'daft punk|veridis quo');
  assert.equal(done.key, 'daft punk|veridis quo');
  assert.equal(done.status, 'completed');
  assert.equal(done.format, 'FLAC 24-bit');
  assert.equal(done.localPath, 'C:/Music/Veridis Quo.flac');
  assert.equal(isActiveDownload(done), false);

  const failed = mapBackendDownloadEntry({
    key: 'm83|midnight city',
    title: 'Midnight City',
    artist: 'M83',
    status: 'error',
    progress: 0.25,
    error: 'Network timeout',
  });
  assert.equal(failed.status, 'failed');
  assert.equal(downloadStatusLabel(failed), 'Network timeout');
  assert.equal(isActiveDownload(failed), false);
  assert.equal(failed.playlistFolder, undefined);

  const failedInPlaylist = mapBackendDownloadEntry({
    key: 'm83|midnight city',
    title: 'Midnight City',
    artist: 'M83',
    status: 'error',
    error: 'Network timeout',
    playlistFolder: 'Synthwave',
  });
  assert.equal(failedInPlaylist.status, 'failed');
  assert.equal(failedInPlaylist.playlistFolder, 'Synthwave');
  assert.equal(mapBackendDownloadEntry({ key: 'x|y', playlistFolder: null }).playlistFolder, undefined);

  const active = mapBackendDownloadEntry({
    key: 'justice|genesis',
    status: 'downloading',
    progress: 0.42,
  });
  assert.equal(isActiveDownload(active), true);
  assert.equal(downloadStatusLabel(active), 'Downloading · 42%');

  const fallback = downloadFallbackTrack(done);
  assert.equal(fallback.title, 'Veridis Quo');
  assert.equal(fallback.isDownloaded, true);
  assert.equal(fallback.localPath, 'C:/Music/Veridis Quo.flac');
});
