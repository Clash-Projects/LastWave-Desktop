import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import { test } from 'node:test';
import { compile, compileModule } from 'svelte/compiler';
import * as client from 'svelte/internal/client';
import * as server from 'svelte/internal/server';
import { render } from 'svelte/server';
import { isExplicit } from '../../state/songFacts.ts';

// Render the production alert with the state a desktop player snapshot would supply.
const source = readFileSync(new URL('./InfobarHost.svelte', import.meta.url), 'utf8');
const { js } = compile(source, { filename: 'InfobarHost.svelte', generate: 'server', css: 'external' });
const createHost = new Function('$', 'playerStore', 'settingsStore', 'featuresStore', 'WaveIcon',
  js.code.replace(/^import .*;$/gm, '').replace('export default', 'return'),
);

const song = { id: 'track-0', videoId: '', title: 'Night / Day', artist: 'A & B' };
const error = 'No playable stream';
function alert({ track = song, message = error, spotify = true, saavn = false } = {}) {
  const host = createHost(server, { currentTrack: track, lastError: message },
    { spotifyConnected: spotify, jiosaavnEnabled: saavn, reduceMotion: true }, { toasts: [] }, () => {});
  return render(host).body;
}

test('a failed stream with Spotify connected and JioSaavn off offers another recording and source settings', () => {
  const html = alert();
  assert.match(html, /role="alert"/);
  assert.match(html, /No playable stream/);
  assert.match(html, /JioSaavn is off/);
  assert.match(html, /Spotify/);
  assert.match(html, /YouTube Music/);
  assert.match(html, /aria-label="Find another version of Night \/ Day A &amp; B"/);
  assert.match(html, /Open Sources/);
});

test('an online song with a video ID can still be searched by title without an unknown artist', () => {
  const html = alert({ track: { ...song, videoId: 'unavailable', title: '  星晴  ', artist: 'Unknown Artist' } });
  assert.match(html, /aria-label="Find another version of 星晴"/);
});

test('missing titles leave source settings available without a bogus search', () => {
  for (const title of ['  ', 'Unknown Title']) {
    const html = alert({ track: { ...song, title } });
    assert.match(html, /Open Sources/);
    assert.doesNotMatch(html, /Find another version/);
  }
});

test('unrelated errors retain their original message without Spotify recovery actions', () => {
  for (const options of [
    { spotify: false }, { saavn: true }, { track: null },
    ...[{ isLocal: true }, { localPath: '/music/song.flac' }, { isDownloaded: true }, { isPodcast: true }]
      .map((flags) => ({ track: { ...song, ...flags } })),
  ]) {
    const html = alert(options);
    assert.match(html, /No playable stream/);
    assert.doesNotMatch(html, /Spotify|Find another version|Open Sources/);
  }
});

test('audio engine failures keep the installation advice and diagnostic details', () => {
  const html = alert({ message: 'could not load libmpv: library missing' });
  assert.match(html, /Reinstall LastWave/);
  assert.match(html, /could not load libmpv: library missing/);
  assert.doesNotMatch(html, /Spotify|Find another version|Open Sources/);
});

test('a healthy player has no playback alert or recovery actions', () => {
  assert.doesNotMatch(alert({ message: null }), /role="alert"|Find another version|Open Sources/);
});

test('starting the chosen recording clears the previous error before the next snapshot', () => {
  const player = readFileSync(new URL('../../state/player.svelte.ts', import.meta.url), 'utf8');
  const { js } = compileModule(stripTypeScriptTypes(player), {
    filename: 'player.svelte.js', generate: 'client',
  });
  const store = new Function('$', 'ipcInvoke', 'isExplicit',
    js.code.replace(/^import .*;$/gm, '').replace(/\bexport /g, '') + '\nreturn playerStore;',
  )(client, async () => null, isExplicit);
  const alternative = { ...song, id: 'live', videoId: 'live', durationSec: 215 };
  store.lastError = error;
  store.playRadio(alternative);
  assert.equal(store.currentTrack.videoId, 'live');
  assert.equal(store.lastError, null);
  store.lastError = error;
  store.playTrack(song, [song, alternative]);
  assert.equal(store.currentTrack.id, song.id);
  assert.equal(store.lastError, null);
});
