import assert from 'node:assert/strict';
import { test } from 'node:test';
import { resolveSpotifyTrack } from './spotifyPlayback.ts';

const track = {
  id: 'sp:Без тебя я не я|JONY', videoId: '', title: 'Без тебя я не я', artist: 'JONY',
  album: 'Studio', durationSec: 180, artworkUrl: 'spotify.jpg',
};
const result = { title: 'Bez tebja ja ne ja', artist: 'Jony', videoId: 'correctV123', durationSeconds: 181 };
const noSearch = () => assert.fail('This selection should not need a search');

test('a fresh Spotify row can use a Latin YouTube result without losing its display metadata', async () => {
  const queries = [];
  const selected = await resolveSpotifyTrack(track, [], async (query) => {
    queries.push(query);
    return [{ ...result, artist: 'Cover Band', videoId: 'cover' }, result];
  });
  assert.deepEqual(selected, { ...track, id: 'correctV123', videoId: 'correctV123' });
  assert.deepEqual(queries, ['bez tebja ja ne ja jony']);
  assert.equal(track.videoId, '');
});

test('a matching song already in the library skips the network, including the ya spelling', async () => {
  const known = { ...track, title: 'Bez tebya ya ne ya', id: 'known', videoId: 'known', durationSec: 179 };
  const selected = await resolveSpotifyTrack(track, [known], noSearch);
  assert.equal(selected.videoId, 'known');
  assert.equal(selected.title, track.title);
});

test('Cyrillic artist credits can also match their Latin spelling', async () => {
  const selected = await resolveSpotifyTrack({ ...track, artist: 'Луна' }, [], async () => [
    { ...result, artist: 'Luna' },
  ]);
  assert.equal(selected.videoId, 'correctV123');
});

test('two spellings of one song keep distinct playlist IDs when they share a video', async () => {
  const known = { ...track, title: result.title, id: result.videoId, videoId: result.videoId };
  const selected = await resolveSpotifyTrack(track, [known], noSearch, [known, track]);
  assert.equal(selected.videoId, known.videoId);
  assert.equal(selected.id, track.id);
});

test('a stalled lookup lets playback continue with the original song', async (t) => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const pending = resolveSpotifyTrack(track, [], () => new Promise(() => {}));
  t.mock.timers.tick(2500);
  assert.equal(await pending, track);
});

test('wrong artists, other versions, missing durations and ambiguous IDs keep normal playback', async () => {
  for (const candidates of [
    [{ ...result, artist: 'Other' }],
    [{ ...result, title: 'Bez tebja ja ne ja (Live)' }],
    [{ ...result, durationSeconds: 210 }],
    [{ ...result, durationSeconds: 0 }],
    [{ ...result, videoId: '' }],
    [result, { ...result, videoId: 'other' }],
    [], null,
  ]) {
    assert.equal(await resolveSpotifyTrack(track, [], async () => candidates), track);
  }
});

test('resolved, local, Latin and incomplete tracks do not trigger an alternate search', async () => {
  for (const change of [
    { videoId: 'original' }, { localPath: '/music/song.flac' }, { title: 'Home' },
    { artist: '' }, { durationSec: 0 },
  ]) {
    const original = { ...track, ...change };
    assert.equal(await resolveSpotifyTrack(original, [], noSearch), original);
  }
});
