import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  addQueueToExistingPlaylist,
  countNewTracksForPlaylist,
  dedupeQueueTracks,
  editableQueuePlaylists,
  filterUpcomingTracks,
  saveQueueToNewPlaylist,
  uniqueQueuePlaylistTitle,
} from './queueActions.ts';
import { upcomingIndices } from '../../state/upNext.ts';

function track(id, title, artist, album = 'Album') {
  return {
    id,
    videoId: id,
    title,
    artist,
    artists: [artist],
    album,
    durationSec: 180,
    artworkUrl: '',
    accentColor: '#7c9bff',
    qualityTier: 'high',
    sampleRateHz: 48000,
    bitDepth: 16,
    codec: 'OPUS',
    bitrateKbps: 256,
  };
}

test('upcomingIndices follows the queue, or the shuffled order when there is one', () => {
  assert.deepEqual(upcomingIndices(4, 1, null), [2, 3]);
  assert.deepEqual(upcomingIndices(0, 0, null), []);
  assert.deepEqual(upcomingIndices(3, -1, null), [0, 1, 2]);
  assert.deepEqual(upcomingIndices(4, 1, [3, 1, 0, 2]), [0, 2]);
  // Just before the backend's new order lands, a shortened queue never yields a missing song.
  assert.deepEqual(upcomingIndices(2, 1, [3, 1, 0, 2]), [0]);
  assert.deepEqual(upcomingIndices(3, 0, []), [1, 2]);
});

test('filterUpcomingTracks matches title, artist, and album while keeping real queue indices', () => {
  const list = [
    track('0', 'Current Song', 'Artist 0', 'Now'),
    track('1', 'Starboy', 'The Weeknd', 'Starboy'),
    track('2', 'Midnight City', 'M83', 'Hurry Up'),
    track('3', 'Blinding Lights', 'The Weeknd', 'After Hours'),
  ];
  const upcoming = list.slice(1).map((track, i) => ({ queueIndex: i + 1, track }));
  assert.deepEqual(
    filterUpcomingTracks(upcoming, 'weeknd').map((x) => [x.queueIndex, x.track.id]),
    [[1, '1'], [3, '3']]
  );
  assert.deepEqual(
    filterUpcomingTracks(upcoming, 'hurry').map((x) => x.queueIndex),
    [2]
  );
  assert.equal(filterUpcomingTracks(upcoming, 'missing').length, 0);
});

test('dedupeQueueTracks and countNewTracksForPlaylist deduplicate case-insensitively by title|artist', () => {
  const t1 = track('1', 'Genesis', 'Justice');
  const t1Dup = track('9', 'genesis', 'justice');
  const t2 = track('2', 'Veridis Quo', 'Daft Punk');
  const deduped = dedupeQueueTracks([t1, t1Dup, t2]);
  assert.deepEqual(deduped.map((t) => t.id), ['1', '2']);

  const pl = {
    id: 'pl-1',
    name: 'Mix',
    description: '',
    artworkUrl: '',
    accentColor: '#7ca7db',
    trackIds: ['1'],
    source: 'local',
    owner: 'You',
    updatedAt: 'Now',
  };
  const lookup = new Map([['1', t1]]);
  assert.equal(countNewTracksForPlaylist(pl, [t1Dup, t2], (id) => lookup.get(id)), 1);
});

test('editableQueuePlaylists excludes system and streamed playlists, and uniqueQueuePlaylistTitle avoids collisions', () => {
  const playlists = [
    { id: 'pl-liked', name: 'Liked Songs', description: '', artworkUrl: '', accentColor: '', trackIds: [], source: 'local', owner: 'You', updatedAt: '' },
    { id: 'pl-local', name: 'Local Music', description: '', artworkUrl: '', accentColor: '', trackIds: [], source: 'local', owner: 'You', updatedAt: '' },
    { id: 'pl-yt', name: 'YT Mix', description: '', artworkUrl: '', accentColor: '', trackIds: [], source: 'youtube', owner: 'YT', updatedAt: '' },
    { id: 'pl-10', name: 'Queue Mix', description: '', artworkUrl: '', accentColor: '', trackIds: [], source: 'local', owner: 'You', updatedAt: '' },
  ];
  assert.deepEqual(editableQueuePlaylists(playlists).map((p) => p.id), ['pl-10']);
  assert.equal(uniqueQueuePlaylistTitle('Queue Mix', playlists), 'Queue Mix (2)');
  assert.equal(uniqueQueuePlaylistTitle('Liked Songs', playlists), 'Liked Songs (2)');
  assert.equal(uniqueQueuePlaylistTitle('   ', []), 'Queue Mix');
});

test('saveQueueToNewPlaylist and addQueueToExistingPlaylist preserve non-colliding titles and atomic adds', async () => {
  const store = {
    playlists: [
      { id: 'pl-1', name: 'Queue Mix', description: '', artworkUrl: '', accentColor: '', trackIds: ['1'], source: 'local', owner: 'You', updatedAt: '' },
    ],
    async createPlaylist(name) {
      const pl = { id: 'pl-2', name, description: '', artworkUrl: '', accentColor: '', trackIds: [], source: 'local', owner: 'You', updatedAt: '' };
      store.playlists = [pl, ...store.playlists];
      return pl;
    },
    async addTracksToPlaylist(id, tracks) {
      const pl = store.playlists.find((p) => p.id === id);
      if (!pl) return null;
      const before = pl.trackIds.length;
      for (const t of tracks) {
        if (!pl.trackIds.includes(t.id)) pl.trackIds = [...pl.trackIds, t.id];
      }
      return pl.trackIds.length - before;
    },
  };

  const t1 = track('1', 'One', 'A');
  const t2 = track('2', 'Two', 'B');
  const createdRes = await saveQueueToNewPlaylist(store, [t1, t2], 'Queue Mix');
  assert.equal(createdRes.createdNew, true);
  assert.equal(createdRes.playlist.name, 'Queue Mix (2)');
  assert.equal(createdRes.addedCount, 2);

  const existing = store.playlists.find((p) => p.id === 'pl-1');
  const addedRes = await addQueueToExistingPlaylist(store, existing, [t1, t2]);
  assert.equal(addedRes.createdNew, false);
  assert.equal(addedRes.addedCount, 1);
  assert.deepEqual(addedRes.playlist.trackIds, ['1', '2']);
});
