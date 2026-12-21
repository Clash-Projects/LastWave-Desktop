import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  extractDeletableLocalTargets,
  normalizeLocalPath,
  resolveTrackLocalPath,
} from './localFiles.ts';

function makeTrack(overrides = {}) {
  return {
    id: 't1',
    videoId: '',
    title: 'Song A',
    artist: 'Artist A',
    artists: ['Artist A'],
    album: '',
    durationSec: 180,
    artworkUrl: '',
    accentColor: '#7c9bff',
    qualityTier: 'high',
    sampleRateHz: 48000,
    bitDepth: 16,
    codec: 'FLAC',
    bitrateKbps: 1000,
    ...overrides,
  };
}

test('normalizeLocalPath handles file:// URIs, backslashes, and OS-appropriate casing', () => {
  assert.equal(normalizeLocalPath('  C:\\Music\\Song.FLAC '), 'c:/music/song.flac');
  assert.equal(normalizeLocalPath('file:///home/user/Music/My%20Song.mp3'), '/home/user/Music/My Song.mp3');
  assert.equal(normalizeLocalPath(''), '');
});

test('resolveTrackLocalPath returns direct path or completed download path', () => {
  const local = makeTrack({ localPath: '/music/a.flac' });
  assert.equal(resolveTrackLocalPath(local, []), '/music/a.flac');

  const httpOnly = makeTrack({ localPath: 'https://example.com/stream.mp3' });
  assert.equal(resolveTrackLocalPath(httpOnly, []), null);

  const yt = makeTrack({ id: 'vid123', title: 'Track', artist: 'Band' });
  const downloads = [
    { trackId: 'vid123', key: 'band|track', status: 'completed', localPath: '/dl/track.flac' },
  ];
  assert.equal(resolveTrackLocalPath(yt, downloads), '/dl/track.flac');

  const pendingDl = [
    { trackId: 'vid123', key: 'band|track', status: 'downloading', localPath: '/dl/track.part' },
  ];
  assert.equal(resolveTrackLocalPath(yt, pendingDl), null);
});

test('extractDeletableLocalTargets deduplicates paths and counts skipped streaming tracks', () => {
  const t1 = makeTrack({ id: '1', localPath: 'C:\\Music\\a.flac' });
  const t2 = makeTrack({ id: '2', localPath: 'c:/music/a.flac' });
  const t3 = makeTrack({ id: '3', videoId: 'stream1' });
  const t4 = makeTrack({ id: '4', videoId: 'dl1', title: 'Saved', artist: 'Singer' });
  const downloads = [
    { trackId: '4', key: 'singer|saved', status: 'completed', localPath: '/downloads/saved.mp3' },
  ];

  const { targets, skippedCount } = extractDeletableLocalTargets([t1, t2, t3, t4], downloads);
  assert.equal(skippedCount, 1);
  assert.deepEqual(targets.map((t) => t.path), ['C:\\Music\\a.flac', '/downloads/saved.mp3']);
});
