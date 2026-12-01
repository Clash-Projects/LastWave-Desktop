import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  detectPlaylistLinkSource,
  formatCsvFallback,
  formatM3uFallback,
  isMixOrRadioPlaylistUrl,
  playlistLinkSourceLabel,
  playlistTransferError,
  sortPlaylistTracks,
  toPlaylistFileRows,
  toSafePlaylistFilename,
} from './playlistTransfer.ts';

function track(id, title, artist, durationSec = 180, album = '') {
  return {
    id,
    videoId: id,
    title,
    artist,
    artists: [artist],
    album,
    durationSec,
    artworkUrl: '',
    accentColor: '#7c9bff',
    qualityTier: 'high',
    sampleRateHz: 48000,
    bitDepth: 16,
    codec: 'OPUS',
    bitrateKbps: 256,
  };
}

test('detectPlaylistLinkSource recognizes YouTube, Spotify, Apple Music, and labels', () => {
  assert.equal(detectPlaylistLinkSource('https://music.youtube.com/playlist?list=PL123'), 'youtube');
  assert.equal(detectPlaylistLinkSource('https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M'), 'spotify');
  assert.equal(detectPlaylistLinkSource('spotify:playlist:abc123'), 'spotify');
  assert.equal(detectPlaylistLinkSource('https://music.apple.com/us/playlist/today/pl.u-123'), 'appleMusic');
  assert.equal(detectPlaylistLinkSource('not a url'), null);
  assert.equal(playlistLinkSourceLabel('appleMusic'), 'Apple Music');
  assert.equal(playlistLinkSourceLabel(null), 'Playlist link');
});

test('isMixOrRadioPlaylistUrl flags RD radio/mix URLs only', () => {
  assert.equal(isMixOrRadioPlaylistUrl('https://music.youtube.com/playlist?list=RDCLAK5uy_abc'), true);
  assert.equal(isMixOrRadioPlaylistUrl('https://www.youtube.com/watch?v=abc&list=RD123'), true);
  assert.equal(isMixOrRadioPlaylistUrl('https://music.youtube.com/playlist?list=PL12345'), false);
});

test('toSafePlaylistFilename strips reserved path characters and preserves fallback', () => {
  assert.equal(toSafePlaylistFilename('My: Best/Mix*?', 'm3u'), 'My_ Best_Mix__.m3u');
  assert.equal(toSafePlaylistFilename('   ', 'csv'), 'playlist.csv');
});

test('toPlaylistFileRows and format fallbacks produce valid CSV and M3U output', () => {
  const rows = toPlaylistFileRows([
    track('v1', 'Hello, World', 'Artist "One"', 200, 'Album A'),
    track('', 'Local Track', 'Indie', 140, ''),
  ]);
  assert.deepEqual(rows, [
    { title: 'Hello, World', artist: 'Artist "One"', album: 'Album A', videoId: 'v1' },
    { title: 'Local Track', artist: 'Indie', album: null, videoId: null },
  ]);

  const m3u = formatM3uFallback('Night Drive', rows);
  assert.match(m3u, /^#EXTM3U\n#PLAYLIST:Night Drive\n/);
  assert.match(m3u, /https:\/\/music\.youtube\.com\/watch\?v=v1/);

  const csv = formatCsvFallback(rows);
  assert.equal(
    csv,
    'Title,Artist,Album,Video ID\n"Hello, World","Artist ""One""",Album A,v1\nLocal Track,Indie,,\n',
  );
});

test('sortPlaylistTracks handles custom, title, artist, and duration ascending/descending without mutating input', () => {
  const a = track('1', 'Zebra', 'Beta', 240);
  const b = track('2', 'Alpha', 'Alpha', 120);
  const c = track('3', 'Middle', 'Gamma', 180);
  const input = [a, b, c];

  assert.deepEqual(sortPlaylistTracks(input, 'custom', true).map((t) => t.id), ['1', '2', '3']);
  assert.deepEqual(sortPlaylistTracks(input, 'custom', false).map((t) => t.id), ['3', '2', '1']);
  assert.deepEqual(sortPlaylistTracks(input, 'title', true).map((t) => t.id), ['2', '3', '1']);
  assert.deepEqual(sortPlaylistTracks(input, 'title', false).map((t) => t.id), ['1', '3', '2']);
  assert.deepEqual(sortPlaylistTracks(input, 'artist', true).map((t) => t.id), ['2', '1', '3']);
  assert.deepEqual(sortPlaylistTracks(input, 'duration', true).map((t) => t.id), ['2', '3', '1']);
  assert.deepEqual(input.map((t) => t.id), ['1', '2', '3']);
});

test('playlistTransferError extracts string, Error message, or fallback', () => {
  assert.equal(playlistTransferError('Bad link', 'Fallback'), 'Bad link');
  assert.equal(playlistTransferError(new Error('Network timeout'), 'Fallback'), 'Network timeout');
  assert.equal(playlistTransferError(null, 'Fallback'), 'Fallback');
});
