import assert from 'node:assert/strict';
import { afterEach, test } from 'node:test';
import { clearSpotifyHome, loadSpotifyHome } from './spotifyHome.ts';

const mix = { kind: 'playlist', id: 'mix', name: 'Daily Mix' };
const album = { kind: 'album', id: 'album', name: 'Other music' };
const song = { name: 'Low Tide', artist: 'North Coast', album: 'Drift', durationSeconds: 180 };
const feed = [{ title: 'Made for you', items: [album, mix] }];

function desktop(invoke) {
  globalThis.window = { __TAURI_INTERNALS__: { invoke } };
}

afterEach(() => {
  clearSpotifyHome();
  delete globalThis.window;
});

test('the first usable playlist supplies the spotlight in Spotify order, with no extra fetch on return', async () => {
  const calls = [];
  const next = { ...song, name: 'Next song' };
  desktop((cmd, args) => {
    calls.push([cmd, args]);
    if (cmd === 'spotify_home') return [
      { title: 'Empty', items: [] },
      { title: 'Albums', items: [album, { ...mix, id: '' }] },
      { title: 'Mixes', items: [mix, { ...mix, id: 'other' }] },
    ];
    return { tracks: [song, { ...song, name: ' ' }, { ...song, artist: '' }, next] };
  });
  const home = await loadSpotifyHome();
  assert.deepEqual(home.sections.map((s) => s.title), ['Albums', 'Mixes']);
  assert.equal(home.playlist.name, 'Daily Mix');
  assert.deepEqual(await home.tracks, [song, next]);
  assert.deepEqual(await (await loadSpotifyHome()).tracks, [song, next]);
  assert.deepEqual(calls, [['spotify_home', {}], ['spotify_playlist', { id: 'mix' }]]);
});

test('an album-only feed does not request a playlist', async () => {
  const calls = [];
  desktop((cmd) => { calls.push(cmd); return [{ title: 'Albums', items: [album] }]; });
  const home = await loadSpotifyHome();
  assert.deepEqual(home.sections[0].items, [album]);
  assert.deepEqual(await home.tracks, []);
  assert.deepEqual(calls, ['spotify_home']);
});

test('an unavailable playlist leaves the recommendation shelves intact', async () => {
  desktop((cmd) => cmd === 'spotify_home' ? feed : null);
  const home = await loadSpotifyHome();
  assert.deepEqual(home.sections, feed);
  assert.deepEqual(await home.tracks, []);
});

test('a failed or empty Home response can be retried', async () => {
  const responses = [null, []];
  desktop(() => responses.shift());
  assert.equal(await loadSpotifyHome(), null);
  assert.equal(await loadSpotifyHome(), null);
  desktop((cmd) => cmd === 'spotify_home' ? feed : { tracks: [song] });
  assert.deepEqual(await (await loadSpotifyHome()).tracks, [song]);
});

test('a late response after disconnect cannot seed the next account or request its old playlist', async () => {
  const previous = Promise.withResolvers();
  const playlistIds = [];
  const current = [{ title: 'New picks', items: [{ ...mix, id: 'new' }] }];
  let count = 0;
  desktop((cmd, args) => {
    if (cmd === 'spotify_home') return count++ === 0 ? previous.promise : current;
    playlistIds.push(args.id);
    return { tracks: [song] };
  });
  const old = loadSpotifyHome();
  clearSpotifyHome();
  const fresh = await loadSpotifyHome();
  previous.resolve(feed);
  await old;
  assert.deepEqual(fresh.sections, current);
  assert.deepEqual((await loadSpotifyHome()).sections, current);
  assert.deepEqual(playlistIds, ['new']);
});
