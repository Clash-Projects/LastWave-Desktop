import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import { test } from 'node:test';

const source = stripTypeScriptTypes(
  readFileSync(new URL('./playlistActions.ts', import.meta.url), 'utf8'),
).replace(/^import .*from ['"][^'"]+['"];?\r?\n/gm, '').replace(/\bexport /g, '');

function harness({ downloaded = [] } = {}) {
  const calls = [];
  const saved = new Set(downloaded);
  const bindings = {
    router: { navigate: (path) => calls.push(['navigate', path]) },
    featuresStore: { showToast: (toast) => calls.push(['toast', toast]) },
    libraryStore: {
      enqueueDownload: (track, folder) => {
        calls.push(['enqueue', track.id, folder]);
        if (saved.has(track.id)) return false;
        saved.add(track.id);
        return true;
      },
    },
  };
  const exports = new Function(
    ...Object.keys(bindings),
    `${source}\nreturn { playlistDownloadFolder, enqueuePlaylistDownload };`,
  )(...Object.values(bindings));
  return { ...exports, calls, saved };
}

const rockTracks = [
  { id: 'a1', title: 'Track 1', artist: 'Artist A' },
  { id: 'a2', title: 'Track 2', artist: 'Artist B' },
];

test('playlist folder is opt-in and falls back to a safe default name', () => {
  const { playlistDownloadFolder, calls } = harness();
  assert.equal(playlistDownloadFolder('Rock Classics', false), undefined);
  assert.equal(playlistDownloadFolder('  Rock Classics  ', true), 'Rock Classics');
  assert.equal(playlistDownloadFolder('   ', true), 'Playlist');
  assert.equal(calls.length, 0);
});

test('declining the folder keeps the current per-track download layout', () => {
  const { enqueuePlaylistDownload, calls } = harness();
  const result = enqueuePlaylistDownload('Rock Classics', rockTracks, false);
  assert.deepEqual(result, { queued: 2, skipped: 0, folder: undefined });
  assert.deepEqual(
    calls.filter(([kind]) => kind === 'enqueue'),
    [
      ['enqueue', 'a1', undefined],
      ['enqueue', 'a2', undefined],
    ],
  );
  assert.equal(calls.at(-1)[0], 'toast');
  assert.match(calls.at(-1)[1].title, /Queued 2 tracks/);
});

test('opting in sends the playlist name for every track in the playlist', () => {
  const { enqueuePlaylistDownload, calls } = harness();
  const result = enqueuePlaylistDownload('Rock Classics', rockTracks, true);
  assert.deepEqual(result, { queued: 2, skipped: 0, folder: 'Rock Classics' });
  assert.deepEqual(
    calls.filter(([kind]) => kind === 'enqueue'),
    [
      ['enqueue', 'a1', 'Rock Classics'],
      ['enqueue', 'a2', 'Rock Classics'],
    ],
  );
  assert.equal(calls.at(-1)[1].title, 'Queued 2 tracks for offline playback');
  assert.match(calls.at(-1)[1].subtitle, /Rock Classics/);
});

test('equal playlist names pass the same folder to the backend', () => {
  const { enqueuePlaylistDownload, calls } = harness();
  enqueuePlaylistDownload('Rock Classics', [rockTracks[0]], true);
  enqueuePlaylistDownload('Rock Classics', [rockTracks[1]], true);
  assert.deepEqual(
    calls.filter(([kind]) => kind === 'enqueue'),
    [
      ['enqueue', 'a1', 'Rock Classics'],
      ['enqueue', 'a2', 'Rock Classics'],
    ],
  );
});

test('tracks already downloaded from another playlist are skipped, new tracks get the new folder', () => {
  const { enqueuePlaylistDownload, calls } = harness({ downloaded: ['a1'] });
  const result = enqueuePlaylistDownload('Jazz Essentials', [rockTracks[0], rockTracks[1]], true);
  assert.deepEqual(result, { queued: 1, skipped: 1, folder: 'Jazz Essentials' });
  assert.deepEqual(
    calls.filter(([kind]) => kind === 'enqueue'),
    [
      ['enqueue', 'a1', 'Jazz Essentials'],
      ['enqueue', 'a2', 'Jazz Essentials'],
    ],
  );
  assert.equal(calls.at(-1)[1].title, 'Queued 1 track for offline playback');
  assert.match(calls.at(-1)[1].subtitle, /1 already offline or in progress/);
  assert.equal(calls.at(-1)[1].actionLabel, 'View downloads');
  calls.at(-1)[1].onAction();
  assert.deepEqual(calls.at(-1), ['navigate', '/downloads']);
});

test('a playlist whose tracks are all downloaded reports that nothing new was queued', () => {
  const { enqueuePlaylistDownload, calls } = harness({ downloaded: ['a1', 'a2'] });
  const result = enqueuePlaylistDownload('Rock Classics', rockTracks, true);
  assert.deepEqual(result, { queued: 0, skipped: 2, folder: 'Rock Classics' });
  assert.equal(calls.filter(([kind]) => kind === 'toast').length, 1);
  assert.equal(calls.at(-1)[1].title, 'No new downloads queued');
  assert.match(calls.at(-1)[1].subtitle, /2 already offline or in progress/);
  assert.equal(calls.at(-1)[1].severity, 'info');
});

test('an empty playlist queues nothing and shows no toast', () => {
  const { enqueuePlaylistDownload, calls } = harness();
  const result = enqueuePlaylistDownload('Rock Classics', [], true);
  assert.deepEqual(result, { queued: 0, skipped: 0, folder: 'Rock Classics' });
  assert.equal(calls.length, 0);
});
