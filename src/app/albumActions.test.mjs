import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import { test } from 'node:test';

const source = stripTypeScriptTypes(
  readFileSync(new URL('./albumActions.ts', import.meta.url), 'utf8'),
).replace(/^import .*from ['"][^'"]+['"];?\r?\n/gm, '').replace(/\bexport /g, '');

const album = { id: 'album-1', title: 'An Album', artist: 'An Artist', trackIds: ['one', 'two'] };
const tracks = [{ id: 'one' }, { id: 'two' }];

function harness({ cached = tracks, response = null, desktop = true, error = false } = {}) {
  const calls = [];
  const record = (name) => (...args) => calls.push([name, ...args]);
  const bindings = {
    ipcInvoke: async (...args) => {
      calls.push(['invoke', ...args]);
      if (error) throw new Error('Unavailable');
      return response;
    },
    isTauriRuntime: () => desktop,
    featuresStore: { showToast: record('toast') },
    libraryStore: {
      tracksByIds: () => cached,
      upsertTracks: record('tracks'),
      upsertAlbums: record('albums'),
      enqueueDownload: record('download'),
    },
    playerStore: {
      playTrack: record('play'),
      playNextAll: record('next'),
      addToQueueAll: record('queue'),
    },
    mapYtTrack: (track) => ({ ...track, id: track.videoId }),
  };
  const run = new Function(...Object.keys(bindings), `${source}\nreturn runAlbumAction;`)(...Object.values(bindings));
  return { run: (action) => run(album, action), calls };
}

test('plays a cached album in order without fetching', async () => {
  const { run, calls } = harness();
  await run('play');
  assert.deepEqual(calls, [['play', tracks[0], tracks]]);
});

test('queues the whole album in one ordered operation', async () => {
  for (const action of ['next', 'queue']) {
    const { run, calls } = harness();
    await run(action);
    assert.deepEqual(calls[0], [action, tracks]);
    assert.equal(calls[1][0], 'toast');
  }
});

test('loads and caches tracks for an uncached album before playing', async () => {
  const { run, calls } = harness({ cached: [], response: {
    browseId: album.id,
    title: album.title,
    tracks: [{ videoId: 'one', title: 'First' }, { videoId: 'two', title: 'Second' }],
  } });
  await run('play');
  assert.deepEqual(calls[0], ['invoke', 'yt_browse_album', { browseId: album.id, limit: 100 }]);
  assert.equal(calls[1][0], 'tracks');
  assert.equal(calls[1][1][0].albumBrowseId, album.id);
  assert.equal(calls[1][1][0].album, album.title);
  assert.deepEqual(calls[2], ['albums', [album]]);
  assert.deepEqual(calls[3][2].map((track) => track.id), ['one', 'two']);
});

test('shuffle includes every track without mutating the cached order', async () => {
  const { run, calls } = harness();
  await run('shuffle');
  assert.deepEqual(calls[0][2].map((track) => track.id).sort(), ['one', 'two']);
  assert.deepEqual(tracks.map((track) => track.id), ['one', 'two']);
});

test('downloads each track and reports one album notification', async () => {
  const { run, calls } = harness();
  await run('download');
  assert.deepEqual(calls.slice(0, 2), tracks.map((track) => ['download', track]));
  assert.equal(calls.filter(([name]) => name === 'toast').length, 1);
});

test('unavailable and failed album loads report a warning without playback', async () => {
  for (const options of [{ cached: [], desktop: false }, { cached: [], error: true }, { cached: [] }]) {
    const { run, calls } = harness(options);
    await run('play');
    assert.equal(calls.some(([name]) => name === 'play'), false);
    assert.equal(calls.at(-1)[1].severity, 'warning');
  }
});
