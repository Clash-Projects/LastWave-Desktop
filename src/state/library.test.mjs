// Run with: node --conditions=browser --test src/state/library.test.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import { test } from 'node:test';
import { compileModule } from 'svelte/compiler';
import * as runtime from 'svelte/internal/client';
import { SvelteMap } from 'svelte/reactivity';
import { pruneExpiredAndCap } from '../lib/boundedCache.ts';
import { downloadEntryKey, mapBackendDownloadEntry } from '../ui/collections/downloadsHelper.ts';

const metadataSource = stripTypeScriptTypes(
  readFileSync(new URL('./trackMetadata.ts', import.meta.url), 'utf8'),
).replace(/^import .*$/gm, '').replace(/\bexport /g, '');

const createMetadata = new Function(
  'SvelteMap', 'pruneExpiredAndCap', 'isTauriRuntime', 'ipcInvoke', 'localStorage',
  metadataSource + '\nreturn { mergeTrackMetadata, prefetchTrackMetadata, loadTrackMetadata, trackMetadataCache };',
);

const librarySource = stripTypeScriptTypes(
  readFileSync(new URL('./library.svelte.ts', import.meta.url), 'utf8'),
).replace(/^import[\s\S]*?from ['"][^'"]+['"];?\r?\n/gm, '');

const compiledLibrary = compileModule(librarySource, {
  filename: 'library.svelte.js',
  generate: 'client',
}).js.code
  .replace(/^import .* from ['"]svelte\/internal\/client['"];?$/m, '')
  .replace(/\bexport /g, '');

function createHarness({ desktop = true, ytConnected = true, onInvoke } = {}) {
  const calls = [];
  const settingsStore = { ytConnected };
  const bindings = {
    isTauriRuntime: () => desktop,
    ipcInvoke: async (command, args) => {
      calls.push({ command, args });
      return onInvoke ? onInvoke(command, args) : null;
    },
    ipcInvokeOrThrow: async (command, args) => {
      calls.push({ command, args });
      return onInvoke ? onInvoke(command, args) : null;
    },
    settingsStore,
    rememberSongFacts: () => {},
    splitArtistNames: (credit) => credit.split(', '),
    downloadEntryKey,
    mapBackendDownloadEntry,
  };
  const metadata = createMetadata(SvelteMap, pruneExpiredAndCap, bindings.isTauriRuntime, bindings.ipcInvoke, {
    getItem: () => null,
    setItem: () => {},
  });
  Object.assign(bindings, metadata);
  const exports = new Function(
    '$',
    ...Object.keys(bindings),
    `${compiledLibrary}\nreturn { libraryStore, storedTrackKey, toBackendStoredTrack };`,
  )(runtime, ...Object.values(bindings));
  return { ...exports, ...metadata, calls, settingsStore };
}

function makeTrack(overrides = {}) {
  return {
    id: 'track-1',
    videoId: '',
    title: 'Night Drive',
    artist: 'The Midnight',
    artists: ['The Midnight'],
    album: 'Endless Summer',
    durationSec: 215.4,
    artworkUrl: 'https://art.test/cover.jpg',
    accentColor: '#7c9bff',
    qualityTier: 'cdFlac',
    sampleRateHz: 44100,
    bitDepth: 16,
    codec: 'FLAC',
    bitrateKbps: 1411,
    ...overrides,
  };
}

async function flushMetadata(t) {
  await new Promise(setImmediate);
  t.mock.timers.tick(250);
}

test('saved songs with an album still recover their missing duration by video ID', async (t) => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const saved = { name: 'Night Drive', artist: 'The Midnight', album: 'Endless Summer', videoId: 'original' };
  const { libraryStore, loadTrackMetadata, calls } = createHarness({
    onInvoke(command) {
      if (command === 'library_playlists_all') return [{ id: 1, title: 'Saved', tracks: [saved] }];
      if (command === 'yt_fetch_song_details') return { videoId: 'original', durationSeconds: 215 };
    },
  });
  await libraryStore.loadLocalStorage();
  const [track] = libraryStore.tracks;
  assert.equal(track.durationSec, 0);
  assert.equal(calls.some(({ command }) => command.startsWith('yt_')), false);
  loadTrackMetadata(libraryStore.trackWithMetadata(track));
  await flushMetadata(t);
  const resolved = libraryStore.trackWithMetadata(track);
  assert.equal(resolved.durationSec, 215);
  assert.equal(resolved.album, saved.album);
  assert.deepEqual(calls.filter(({ command }) => command.startsWith('yt_')), [
    { command: 'yt_fetch_song_details', args: { videoId: 'original' } },
  ]);
});

test('a duration lookup preserves the cached release and skips complete and local songs', async (t) => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const { libraryStore, loadTrackMetadata, trackMetadataCache, calls } = createHarness({
    onInvoke: () => ({ videoId: 'partial', durationSeconds: 186 }),
  });
  trackMetadataCache.set('partial', { album: 'Cached', albumId: 'release', durationSec: 0 });
  const track = makeTrack({ videoId: 'partial', album: '', durationSec: 0 });
  loadTrackMetadata(libraryStore.trackWithMetadata(track));
  loadTrackMetadata(makeTrack({ videoId: 'complete' }));
  loadTrackMetadata(makeTrack({ videoId: 'local', durationSec: 0, isLocal: true }));
  loadTrackMetadata(makeTrack({ videoId: '', durationSec: 0 }));
  await flushMetadata(t);
  assert.deepEqual(libraryStore.trackWithMetadata(track), {
    ...track, album: 'Cached', albumId: 'release', durationSec: 186,
  });
  assert.equal(calls.length, 1);
});

test('an exact search hit can supply a duration without an album', async (t) => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const track = makeTrack({ videoId: 'original', album: '', durationSec: 0 });
  const { libraryStore, loadTrackMetadata, calls } = createHarness({
    onInvoke: () => [{ ...track, durationSeconds: 180 }],
  });
  loadTrackMetadata(track);
  await flushMetadata(t);
  assert.equal(libraryStore.trackWithMetadata(track).durationSec, 180);
  assert.deepEqual(calls.map(({ command }) => command), ['yt_search_songs']);
});

test('a different upload can identify the album but cannot supply the runtime', async (t) => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const track = makeTrack({ videoId: 'original', album: '', durationSec: 0 });
  const other = { ...track, videoId: 'alternate', album: 'Live', durationSeconds: 321 };
  const { libraryStore, loadTrackMetadata, calls } = createHarness({
    onInvoke: (command) => command === 'yt_search_songs' ? [other] : other,
  });
  loadTrackMetadata(track);
  await flushMetadata(t);
  const resolved = libraryStore.trackWithMetadata(track);
  assert.equal(resolved.album, 'Live');
  assert.equal(resolved.durationSec, 0);
  loadTrackMetadata(resolved);
  assert.deepEqual(calls.map(({ command }) => command), ['yt_search_songs', 'yt_fetch_song_details']);
});

test('YouTube library failures preserve liked songs and expose retry guidance', async () => {
  for (const error of [
    'signedOut: Sign in to YouTube Music again',
    'throttled: Wait a moment, then retry',
    'transport: Check your connection and retry',
    'unexpectedResponse: Retry later',
  ]) {
    const { libraryStore } = createHarness({ onInvoke: async () => { throw new Error(error); } });
    libraryStore.ytLikedIds = ['saved-track'];
    await libraryStore.loadYtLikedSongs(true);
    assert.deepEqual(libraryStore.ytLikedIds, ['saved-track']);
    assert.match(libraryStore.ytLikedError, /Sign in|retry|Retry/);
    assert.equal(libraryStore.ytLikedLoading, false);
  }
});

test('a successful empty YouTube library clears likes without issuing a fallback request', async () => {
  const { libraryStore, calls } = createHarness({ onInvoke: async () => [] });
  libraryStore.ytLikedIds = ['saved-track'];
  await libraryStore.loadYtLikedSongs();
  assert.deepEqual(libraryStore.ytLikedIds, []);
  assert.equal(libraryStore.ytLikedError, '');
  assert.deepEqual(calls.map(({ command }) => command), ['yt_swr_liked_songs']);
});

test('switching YouTube identity invalidates an in-flight liked-song response', async () => {
  let complete;
  const { libraryStore } = createHarness({ onInvoke: () => new Promise((resolve) => { complete = resolve; }) });
  libraryStore.setYtIdentity('account-one', '');
  const loading = libraryStore.loadYtLikedSongs(true);
  libraryStore.setYtIdentity('account-two', 'brand-two');
  complete([{ videoId: 'account-one-track', title: 'Old account', artist: 'Test' }]);
  await loading;
  assert.deepEqual(libraryStore.ytLikedIds, []);
});

test('removeTrackFromPlaylist persists trackKey to library_playlists_remove_track', () => {
  const track = makeTrack({
    id: 'local-1',
    title: 'Midnight City',
    artist: 'M83',
    localPath: '/music/midnight-city.flac',
  });
  const { libraryStore, calls } = createHarness();
  libraryStore.upsertTracks([track]);
  libraryStore.playlists = [
    {
      id: 'pl-42',
      name: 'Synth Favorites',
      description: '',
      artworkUrl: '',
      accentColor: '#7ca7db',
      trackIds: [track.id, 'other-track'],
      source: 'local',
      owner: 'You',
      updatedAt: '',
      pinned: false,
    },
  ];

  libraryStore.removeTrackFromPlaylist('pl-42', track.id);

  assert.deepEqual(libraryStore.playlists[0].trackIds, ['other-track']);
  assert.equal(libraryStore.playlists[0].updatedAt, 'Just now');
  assert.deepEqual(calls, [
    {
      command: 'library_playlists_remove_track',
      args: { id: 42, trackKey: 'midnight city|m83' },
    },
  ]);
});

test('removeTrackFromPlaylist uses trackHint fallback and skips non-numeric playlist IDs', () => {
  const missingFromStore = makeTrack({
    id: 'stored-0-Echoes',
    title: 'Echoes',
    artist: 'Pink Floyd',
  });
  const { libraryStore, calls } = createHarness();
  libraryStore.playlists = [
    {
      id: 'pl-99',
      name: 'Custom',
      description: '',
      artworkUrl: '',
      accentColor: '#7ca7db',
      trackIds: [missingFromStore.id],
      source: 'local',
      owner: 'You',
      updatedAt: '',
      pinned: false,
    },
    {
      id: 'pl-liked',
      name: 'Liked Songs',
      description: '',
      artworkUrl: '',
      accentColor: '#7ca7db',
      trackIds: [missingFromStore.id],
      source: 'local',
      owner: 'You',
      updatedAt: '',
      pinned: true,
    },
  ];

  libraryStore.removeTrackFromPlaylist('pl-liked', missingFromStore.id, missingFromStore);
  assert.equal(calls.length, 0);

  libraryStore.removeTrackFromPlaylist('pl-99', missingFromStore.id, missingFromStore);
  assert.deepEqual(calls, [
    {
      command: 'library_playlists_remove_track',
      args: { id: 99, trackKey: 'echoes|pink floyd' },
    },
  ]);
});

test('toggleLike persists local-only tracks via library_playlists_toggle_liked', async () => {
  const localTrack = makeTrack({
    id: 'C:/Music/local.flac',
    videoId: '',
    title: 'Sunset',
    artist: 'Lorn',
    localPath: 'C:/Music/local.flac',
  });
  const { libraryStore, calls } = createHarness({
    onInvoke: async (cmd) => (cmd === 'library_playlists_toggle_liked' ? true : null),
  });
  libraryStore.playlists = [
    {
      id: 'pl-liked',
      name: 'Liked Songs',
      description: '',
      artworkUrl: '',
      accentColor: '#7ca7db',
      trackIds: [],
      source: 'local',
      owner: 'You',
      updatedAt: '',
      pinned: true,
    },
  ];

  // Passed via trackHint (e.g. from PlayerDock / Radio) even before upsertTracks ran.
  libraryStore.toggleLike(localTrack.id, localTrack);
  await new Promise((r) => setTimeout(r, 0));

  assert.equal(libraryStore.isLiked(localTrack.id), true);
  assert.equal(libraryStore.trackById(localTrack.id)?.title, 'Sunset');
  assert.deepEqual(libraryStore.playlists[0].trackIds, [localTrack.id]);
  assert.deepEqual(calls, [
    {
      command: 'library_playlists_toggle_liked',
      args: {
        track: {
          name: 'Sunset',
          artist: 'Lorn',
          album: 'Endless Summer',
          videoId: '',
          artworkUrl: 'https://art.test/cover.jpg',
          durationSeconds: 215,
          playbackUrl: 'C:/Music/local.flac',
        },
      },
    },
  ]);
});

test('toggleLike syncs both local SQLite and YouTube for streamed tracks and reconciles drift', async () => {
  const ytTrack = makeTrack({
    id: 'dQw4w9WgXcQ',
    videoId: 'dQw4w9WgXcQ',
    title: 'Never Gonna Give You Up',
    artist: 'Rick Astley',
  });
  let dbLiked = true; // Simulate SQLite already having the track while UI thought it was unliked.
  const { libraryStore, calls } = createHarness({
    onInvoke: async (cmd) => {
      if (cmd === 'library_playlists_toggle_liked') {
        dbLiked = !dbLiked;
        return dbLiked;
      }
      return true;
    },
  });
  libraryStore.upsertTracks([ytTrack]);

  libraryStore.toggleLike(ytTrack.id);
  await new Promise((r) => setTimeout(r, 10));

  assert.equal(dbLiked, true);
  assert.equal(
    calls.filter((c) => c.command === 'library_playlists_toggle_liked').length,
    2,
  );
  assert.deepEqual(
    calls.filter((c) => c.command === 'yt_like_video'),
    [{ command: 'yt_like_video', args: { videoId: 'dQw4w9WgXcQ' } }],
  );

  // Unliking should remove from SQLite and notify YouTube.
  calls.length = 0;
  libraryStore.toggleLike(ytTrack.id);
  await new Promise((r) => setTimeout(r, 10));

  assert.equal(libraryStore.isLiked(ytTrack.id), false);
  assert.equal(dbLiked, false);
  assert.equal(
    calls.filter((c) => c.command === 'library_playlists_toggle_liked').length,
    1,
  );
  assert.deepEqual(
    calls.filter((c) => c.command === 'yt_remove_video_like'),
    [{ command: 'yt_remove_video_like', args: { videoId: 'dQw4w9WgXcQ' } }],
  );
});

test('storedTrackKey matches Rust StoredTrack::key casing', () => {
  const { storedTrackKey } = createHarness();
  assert.equal(
    storedTrackKey({ title: 'Strobe (Radio Edit)', artist: 'Deadmau5' }),
    'strobe (radio edit)|deadmau5',
  );
});

test('isLiked matches tracks with a different videoId via storedTrackKey and toggleLike unlikes both', async () => {
  const historyTrack = makeTrack({
    id: 'vid-history',
    videoId: 'vid-history',
    title: 'Midnight City',
    artist: 'M83',
  });
  const albumTrack = makeTrack({
    id: 'vid-album',
    videoId: 'vid-album',
    title: 'Midnight City',
    artist: 'M83',
  });
  const { libraryStore, calls } = createHarness({
    onInvoke: async (cmd) => (cmd === 'library_playlists_toggle_liked' ? false : true),
  });
  libraryStore.upsertTracks([historyTrack]);
  libraryStore.likedIds = [historyTrack.id];
  libraryStore.playlists = [
    {
      id: 'pl-liked',
      name: 'Liked Songs',
      description: '',
      artworkUrl: '',
      accentColor: '#7ca7db',
      trackIds: [historyTrack.id],
      source: 'local',
      owner: 'You',
      updatedAt: '',
      pinned: true,
    },
  ];

  // Even before albumTrack is upserted, passing trackHint resolves liked state.
  assert.equal(libraryStore.isLiked(albumTrack.id, albumTrack), true);

  // Once upserted (as AlbumDetailPage does), id-only lookup also resolves liked state.
  libraryStore.upsertTracks([albumTrack]);
  assert.equal(libraryStore.isLiked(albumTrack.id), true);

  // Unliking from the album removes the original liked ID and unlikes both videoIds on YouTube.
  libraryStore.toggleLike(albumTrack.id, albumTrack);
  await new Promise((r) => setTimeout(r, 10));

  assert.equal(libraryStore.isLiked(albumTrack.id, albumTrack), false);
  assert.equal(libraryStore.isLiked(historyTrack.id, historyTrack), false);
  assert.deepEqual(libraryStore.likedIds, []);
  assert.deepEqual(libraryStore.playlists[0].trackIds, []);
  assert.deepEqual(
    calls.filter((c) => c.command === 'yt_remove_video_like').map((c) => c.args.videoId).sort(),
    ['vid-album', 'vid-history'],
  );
});

test('local liked songs works independently when YouTube Music is disconnected', async () => {
  const ytTrack = makeTrack({
    id: 'vid-independent',
    videoId: 'vid-independent',
    title: 'Offline Track',
    artist: 'Local Artist',
  });
  const { libraryStore, calls } = createHarness({
    ytConnected: false,
    onInvoke: async (cmd) => (cmd === 'library_playlists_toggle_liked' ? true : null),
  });
  libraryStore.playlists = [
    {
      id: 'pl-liked',
      name: 'Liked Songs',
      description: '',
      artworkUrl: '',
      accentColor: '#7ca7db',
      trackIds: [],
      source: 'local',
      owner: 'You',
      updatedAt: '',
      pinned: true,
    },
  ];

  libraryStore.toggleLike(ytTrack.id, ytTrack);
  await new Promise((r) => setTimeout(r, 10));

  assert.equal(libraryStore.isLiked(ytTrack.id), true);
  assert.deepEqual(libraryStore.likedIds, [ytTrack.id]);
  assert.deepEqual(libraryStore.ytLikedIds, []);
  assert.equal(calls.some((c) => c.command.startsWith('yt_')), false);
});

test('enqueueDownload sends playlistFolder only for opted-in playlist downloads', async () => {
  const { libraryStore, calls } = createHarness();
  const first = makeTrack({ id: 'playlist-1', title: 'Track 1', artist: 'Artist A' });
  const second = makeTrack({ id: 'playlist-2', title: 'Track 2', artist: 'Artist B' });
  const third = makeTrack({ id: 'single-3', title: 'Track 3', artist: 'Artist C' });

  assert.equal(libraryStore.enqueueDownload(first, 'Rock Classics'), true);
  assert.equal(libraryStore.enqueueDownload(second, undefined), true);
  assert.equal(libraryStore.enqueueDownload(third, '   '), true);
  assert.equal(libraryStore.enqueueDownload(first, 'Jazz Essentials'), false);
  await new Promise((r) => setTimeout(r, 0));

  const enqueued = calls
    .filter((c) => c.command === 'library_downloads_enqueue')
    .map((c) => c.args.args);
  assert.equal(enqueued.length, 3);
  assert.equal(enqueued[0].playlistFolder, 'Rock Classics');
  assert.equal('playlistFolder' in enqueued[1], false);
  assert.equal('playlistFolder' in enqueued[2], false);
  const optimistic = libraryStore.downloads.find((d) => d.trackId === 'playlist-1');
  assert.equal(optimistic.playlistFolder, 'Rock Classics');
  const single = libraryStore.downloads.find((d) => d.trackId === 'single-3');
  assert.equal('playlistFolder' in single, false);
});

test('saving a playlist again retries a failed backend entry using the current track and folder', async () => {
  const { libraryStore, calls } = createHarness({
    onInvoke: (cmd) => cmd === 'library_downloads_all' ? [{
      key: 'the midnight|night drive', title: 'Night Drive', artist: 'The Midnight',
      status: 'error', error: 'No stream', playlistFolder: 'Old playlist',
    }] : null,
  });
  await libraryStore.refreshDownloads();
  const track = makeTrack({ id: 'video-1', videoId: 'video-1' });
  assert.equal(libraryStore.enqueueDownload(track, 'New playlist'), true);
  assert.equal(libraryStore.enqueueDownload(track, 'Other playlist'), false);
  assert.deepEqual(libraryStore.downloads.map(d => [d.trackId, d.status, d.playlistFolder, d.error]), [
    ['video-1', 'queued', 'New playlist', undefined],
  ]);
  assert.deepEqual(calls.filter(c => c.command === 'library_downloads_enqueue').map(c => c.args.args), [{
    title: track.title, artist: track.artist, album: track.album, artworkUrl: track.artworkUrl,
    videoId: 'video-1', playlistFolder: 'New playlist',
  }]);
});

test('retrying by id without a playlist folder leaves unrelated failures alone', () => {
  const { libraryStore, calls } = createHarness();
  const track = makeTrack();
  libraryStore.downloads = [
    { trackId: track.id, status: 'failed', playlistFolder: 'Old playlist' },
    { trackId: 'other', status: 'failed', error: 'Offline' },
  ];
  assert.equal(libraryStore.enqueueDownload(track), true);
  assert.equal('playlistFolder' in calls[0].args.args, false);
  assert.deepEqual(libraryStore.downloads.map(d => [d.trackId, d.status]), [
    [track.id, 'queued'], ['other', 'failed'],
  ]);
});

test('a playlist never queues a second copy of a pending or completed download', () => {
  for (const status of ['queued', 'downloading', 'completed']) {
    const { libraryStore, calls } = createHarness();
    const entry = { trackId: 'other-id', key: 'the midnight|night drive', status, playlistFolder: 'First' };
    libraryStore.downloads = [entry];
    assert.equal(libraryStore.enqueueDownload(makeTrack(), 'Second'), false);
    assert.deepEqual(libraryStore.downloads, [entry]);
    assert.equal(calls.length, 0);
  }
});

test('retryDownload keeps the playlist folder', async () => {
  const { libraryStore, calls } = createHarness();
  const track = makeTrack({ id: 'retry-1', title: 'Retry Me', artist: 'Artist R' });
  libraryStore.enqueueDownload(track, 'Rock Classics');
  await new Promise((r) => setTimeout(r, 0));
  const queued = libraryStore.downloads.find((d) => d.trackId === 'retry-1');
  assert.equal(queued.playlistFolder, 'Rock Classics');
  calls.length = 0;

  libraryStore.retryDownload({ ...queued, status: 'failed', error: 'Network timeout' });
  await new Promise((r) => setTimeout(r, 0));
  const retried = calls
    .filter((c) => c.command === 'library_downloads_enqueue')
    .map((c) => c.args.args);
  assert.equal(retried.length, 1);
  assert.equal(retried[0].playlistFolder, 'Rock Classics');
  const requeued = libraryStore.downloads.find((d) => d.trackId === 'retry-1');
  assert.equal(requeued.playlistFolder, 'Rock Classics');
});
