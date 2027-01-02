import assert from 'node:assert/strict';
import { test } from 'node:test';
import { spotifyPlaylistTracks } from './spotifyPlaylistTracks.ts';

const studio = {
  name: 'Northbound', artist: 'The Crossings', album: 'Night Lines',
  durationSeconds: 207, artworkUrl: 'studio.jpg',
};
const live = { ...studio, album: 'Live at Union Hall', durationSeconds: 326, artworkUrl: 'live.jpg' };

function saved(row, id) {
  return {
    id, videoId: id, title: row.name, artist: row.artist, artists: [row.artist],
    album: row.album, durationSec: row.durationSeconds, artworkUrl: row.artworkUrl,
  };
}

test('a Spotify playlist selects the matching recording regardless of library order', () => {
  const first = saved(studio, 'studio-video');
  const second = saved(live, 'live-video');
  for (const library of [[first, second], [second, first]]) {
    const tracks = spotifyPlaylistTracks([live, studio], library);
    assert.deepEqual(tracks.map((track) => track.videoId), ['live-video', 'studio-video']);
  }
});

test('a different album cannot supply a local playback path even at the same duration', () => {
  const file = { ...saved(studio, 'file'), videoId: '', localPath: '/music/studio.flac' };
  const [track] = spotifyPlaylistTracks([{ ...live, durationSeconds: 207 }], [file]);
  assert.equal(track.localPath, undefined);
  assert.equal(track.album, 'Live at Union Hall');
  assert.equal(track.artworkUrl, 'live.jpg');
});

test('a different edit on the same album keeps the Spotify duration for playback', () => {
  const [track] = spotifyPlaylistTracks([studio], [saved({ ...studio, durationSeconds: 342 }, 'extended')]);
  assert.equal(track.videoId, '');
  assert.equal(track.durationSec, 207);
});

test('unresolved versions have distinct queue IDs for both album and duration changes', () => {
  const rows = [studio, { ...studio, album: 'Sessions' }, { ...studio, durationSeconds: 342 }];
  const tracks = spotifyPlaylistTracks(rows, []);
  assert.equal(new Set(tracks.map((track) => track.id)).size, 3);
});

test('multiple playable sources for the same metadata leave resolution to the player', () => {
  const [track] = spotifyPlaylistTracks([studio], [saved(studio, 'first'), saved(studio, 'second')]);
  assert.equal(track.videoId, '');
  assert.equal(track.localPath, undefined);
});

test('missing durations do not establish a recording match', () => {
  const unknown = { ...studio, durationSeconds: 0 };
  const [track] = spotifyPlaylistTracks([unknown], [saved(unknown, 'unverified')]);
  assert.equal(track.videoId, '');
});

test('a podcast or a metadata-only entry cannot mask a playable song', () => {
  const podcast = { ...saved(studio, 'episode'), isPodcast: true };
  const metadata = { ...saved(studio, 'metadata'), videoId: '' };
  const [track] = spotifyPlaylistTracks([studio], [podcast, metadata, saved(studio, 'song')]);
  assert.equal(track.videoId, 'song');
});

test('a missing album or artist cannot confirm a match between same-length recordings', () => {
  for (const incomplete of [{ ...studio, album: '' }, { ...studio, artist: '' }]) {
    const [track] = spotifyPlaylistTracks([incomplete], [saved(incomplete, 'unverified')]);
    assert.equal(track.videoId, '');
  }
});

test('a separator in the title cannot collide with one in the artist credit', () => {
  const rows = [{ ...studio, name: 'A|B', artist: 'C' }, { ...studio, name: 'A', artist: 'B|C' }];
  const [first, second] = spotifyPlaylistTracks(rows, []);
  assert.notEqual(first.id, second.id);
});

test('a matching local file remains playable when capitalization differs', () => {
  const file = { ...saved(studio, 'file'), videoId: '', localPath: '/music/studio.flac' };
  const [track] = spotifyPlaylistTracks([{ ...studio, name: 'NORTHBOUND' }], [file]);
  assert.equal(track.localPath, '/music/studio.flac');
});
