import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import { test } from 'node:test';
import { untrack } from 'svelte';
import { compileModule } from 'svelte/compiler';
import * as runtime from 'svelte/internal/client';
import { splitArtistNames } from '../artistNames.ts';
import { upcomingIndices } from '../../state/upNext.ts';

// Run the production script loader, API and player against the Svelte client runtime.
function compile(file, result) {
  const source = stripTypeScriptTypes(readFileSync(new URL(file, import.meta.url), 'utf8'))
    .replace(/^import[\s\S]*?from ['"][^'"]+['"];?\r?\n/gm, '');
  const js = compileModule(source, { filename: file.replace(/\.ts$/, '.js'), generate: 'client' }).js.code
    .replace(/^import .* from ['"]svelte\/internal\/client['"];?$/m, '')
    .replace(/\bexport /g, '');
  return bindings => new Function('$', 'untrack', ...Object.keys(bindings), js + '\nreturn ' + result)(
    runtime, untrack, ...Object.values(bindings)
  );
}

const makePlayer = compile('../../state/player.svelte.ts', 'playerStore');
const makeSlots = compile('./uiSlots.svelte.ts', 'uiSlots');
const makeApi = compile('./api.ts', '{ installLastWaveApi, playExternalQueue: typeof playExternalQueue === "function" && playExternalQueue }');
const makeManager = compile('./pluginManager.svelte.ts', 'pluginManager');
const first = { url: 'https://music.test/live?token=private', title: 'First' };
const second = { url: 'http://localhost:8000/2', title: 'Second' };
const native = { title: 'Native', artist: 'Band', videoId: 'normal', durationMs: 9000, playbackUrl: '' };

function setup({ safeMode = false, enabled = true, pause, play, diskEnabled, savedEnabled } = {}) {
  const calls = [];
  const media = [];
  class Audio {
    currentTime = 0;
    duration = NaN;
    paused = true;
    constructor() { media.push(this); }
    canPlayType(type) { return type === 'audio/unsupported' ? '' : 'probably'; }
    async play() {
      if (play) await play();
      this.paused = false;
      this.onplaying?.();
    }
    pause() { this.paused = true; this.onpause?.(); }
    removeAttribute(name) { delete this[name]; }
    load() {}
  }
  let snapshot;
  const invoke = async (cmd, args) => {
    calls.push([cmd, args]);
    if (cmd === 'player_snapshot') return { queue: [native], currentIndex: 0, isPlaying: true };
    if (cmd === 'player_pause') return pause?.();
    if (cmd === 'plugins_state') return {
      plugins: [{ manifest, enabled: diskEnabled, scriptContent: scriptCode }],
    };
  };
  const window = new EventTarget();
  const bindings = {
    window, Audio, splitArtistNames, upcomingIndices, isExplicit: () => false, APP_VERSION: 'test',
    ipcInvoke: invoke, ipcInvokeOrThrow: invoke, isTauriRuntime: () => true,
    ipcListen: async (_, fn) => { snapshot = fn; },
    featuresStore: { showToast() {} }, applyPaletteCss() {}, applyThemeCss() {}, applySnippetsCss() {},
    setActiveThemeVariant() {}, savePluginRecords() {}, normalizePreviews: () => [], normalizeAuthorObject: () => ({}),
    BUILTIN_PLUGINS: [], loadSavedPluginRecords: () => [{ manifest, enabled: savedEnabled }],
  };
  const player = bindings.playerStore = makePlayer(bindings);
  const slots = bindings.uiSlots = makeSlots(bindings);
  Object.assign(bindings, makeApi(bindings));
  bindings.installLastWaveApi();
  const manager = makeManager(bindings);
  manager.checkAndAutoUpdate = async () => {};
  const manifest = { id: 'one', name: 'Test source', type: 'snippet', apiVersion: 1 };
  const scriptCode = 'LastWave.ui.registerCustomApp({id: pluginId, route: pluginId, mount: () => LastWave.player}, pluginId)';
  manager.safeMode = safeMode;
  if (diskEnabled === undefined) {
    manager.plugins = ['one', 'two'].map(id => ({ manifest: { ...manifest, id }, enabled, scriptCode }));
    manager.syncPluginScripts();
  }
  const source = (id = 'one') => slots.customAppRoutes.find(slot => slot.id === id)?.mount();
  return { player, source, manager, media, calls, global: window.LastWave.player, snapshot: value => snapshot(value) };
}

test('a single stream uses the main queue with private URLs and ordinary metadata defaults', async () => {
  const { player, source, global, media, calls } = setup();
  const events = [];
  for (const event of ['queueUpdate', 'trackChange', 'playState']) player.on(event, () => events.push(event));
  await source().playExternal({ url: '  HTTPS://MUSIC.test/live?token=private  ', videoId: 'bad', localPath: '/bad' });
  assert.equal(media.at(-1).src, first.url);
  const track = global.getCurrentTrack();
  assert.deepEqual([track.title, track.artist, track.artists, track.album, track.artworkUrl, track.durationSec],
    ['Unknown Title', 'Unknown Artist', ['Unknown Artist'], '', '', 0]);
  assert.equal(track.videoId, '');
  assert.ok(!track.localPath && !track.isLocal);
  assert.equal(global.getQueue().length, 1);
  assert.doesNotMatch(JSON.stringify([global.getQueue(), calls]), /private|music\.test/);
  assert.deepEqual(events, ['queueUpdate', 'trackChange', 'playState']);
  assert.equal(global.isPlaying(), true);
  assert.equal(global.isBuffering(), false);
});

test('selected index, duplicate URLs, artist credits and fractional seconds survive the handoff', async () => {
  const { player, source, media } = setup();
  const entry = { ...first, title: '  Encore ', artist: 'A, B', album: ' Live ', durationMs: 1567,
    artworkUrl: 'https://music.test/front.jpg', mimeType: 'audio/mpeg' };
  await source().playQueue([first, entry, second], 1);
  entry.title = 'changed';
  assert.equal(player.currentIndex, 1);
  assert.equal(new Set(player.queue.map(t => t.id)).size, 3);
  assert.deepEqual(player.queue.map(t => t.title), ['First', 'Encore', 'Second']);
  assert.deepEqual([...player.currentTrack.artists], ['A', 'B']);
  assert.equal(player.currentTrack.album, 'Live');
  assert.equal(player.currentTrack.artworkUrl, entry.artworkUrl);
  assert.equal(player.durationSec, 1.567);
  assert.equal(player.nextTrack.title, 'Second');
  player.next();
  assert.equal(media.at(-1).src, second.url);
  assert.equal(player.currentIndex, 2);
  player.previous();
  assert.equal(player.currentIndex, 1);
  source().playAt(0);
  assert.equal(player.currentIndex, 0);
});

test('unsafe or malformed stream and cover URLs fail before interrupting playback', async () => {
  const { source, media, calls, player } = setup();
  await source().playExternal(first);
  const count = calls.length;
  for (const url of ['file:///tmp/a', 'javascript:alert(1)', 'data:audio/wav,a', 'blob:https://x/y', 'ftp://x/a',
    '//x/a', '/a', 'http:x', 'https:///path', 'https://', 'https://a b', 'https://x:99999', 'https://a\\b',
    'http://user:secret@host', 'https://ho\nst/a', 123, {}]) {
    await assert.rejects(source().playQueue([first, { url }]), /url/i);
    await assert.rejects(source().playExternal({ ...second, artworkUrl: url }), /url/i);
  }
  assert.equal(player.currentTrack.title, 'First');
  assert.equal(media.filter(a => !a.paused).length, 1);
  assert.equal(calls.length, count);
});

test('invalid queues, indices and metadata fail atomically', async () => {
  const { source, calls, media } = setup();
  const api = source();
  for (const queue of [null, {}, [], [null], Array(1), [{ url: '' }], [{ ...first, artist: {} }],
    [{ ...first, durationMs: -1 }], [{ ...first, durationMs: Infinity }], [{ ...first, mimeType: 'text/html' }]]) {
    await assert.rejects(api.playQueue(queue));
  }
  for (const index of [-1, 1, 0.1, NaN, '0']) await assert.rejects(api.playQueue([first], index));
  assert.deepEqual(calls, []);
  assert.equal(media.length, 0);
});

test('dock controls follow the media clock, advance on end and ignore stale events', async () => {
  const { source, player, media, calls } = setup();
  await source().playQueue([first, second]);
  const audio = media.at(-1);
  audio.duration = 45;
  audio.ondurationchange();
  audio.currentTime = 1.25;
  audio.ontimeupdate();
  assert.equal(player.positionSec, 1.25);
  assert.equal(player.durationSec, 45);
  player.seek(8);
  assert.equal(audio.currentTime, 8);
  player.setVolume(0.3);
  assert.equal(audio.volume, 0.3);
  player.setSpeed(1.5);
  assert.equal(audio.playbackRate, 1.5);
  player.togglePlay();
  assert.equal(audio.paused, true);
  assert.equal(player.isPlaying, false);
  player.play();
  assert.equal(audio.paused, false);
  const stale = audio.onended;
  audio.onended();
  assert.equal(player.currentTrack.title, 'Second');
  assert.equal(media.at(-1).src, second.url);
  assert.ok(audio.paused && !audio.src);
  stale();
  assert.equal(player.isPlaying, true);
  media.at(-1).onended();
  assert.equal(player.isPlaying, false);
  assert.ok(!calls.some(([cmd]) => ['player_play', 'player_play_queue', 'player_seek', 'player_next'].includes(cmd)));
});

test('edits to the external queue stay in the dock and preserve the active entry', async () => {
  const { player, source, media, calls } = setup();
  await source().playQueue([first, second, { ...first, title: 'Third' }]);
  player.moveUpcoming(0, 1);
  assert.equal(player.nextTrack.title, 'Third');
  player.removeFromQueue(1);
  assert.equal(player.nextTrack.title, 'Second');
  const upcoming = player.upcoming.map(item => item.track);
  player.clearUpcoming();
  assert.equal(player.nextTrack, null);
  assert.equal(player.restoreClearedUpcoming(upcoming, player.currentTrack.id), true);
  player.next();
  assert.equal(media.at(-1).src, second.url);
  assert.ok(!calls.some(([cmd]) => /queue|remove|clear/.test(cmd)));
});

test('paused native ticks cannot replace an external queue, and a native selection releases it', async () => {
  const { source, player, media, snapshot, calls } = setup();
  const disconnect = await player.connectBackend();
  try {
    const original = player.currentTrack;
    await source().playExternal(first);
    assert.ok(calls.some(([cmd]) => cmd === 'player_pause'));
    snapshot({ queue: [native], currentIndex: 0, positionMs: 1000, isPlaying: false });
    assert.equal(player.currentTrack.title, 'First');
    assert.equal(player.isPlaying, true);
    player.playTrack(original, [original]);
    assert.equal(player.currentTrack.title, 'Native');
    assert.ok(media.at(-1).paused && !media.at(-1).src);
    assert.equal(calls.at(-1)[0], 'player_play_queue');
    assert.equal(calls.at(-1)[1].tracks[0].videoId, 'normal');
  } finally { disconnect(); }
});

test('native resume takes over even when its tick omits unchanged queue data', async () => {
  const { source, player, media, snapshot } = setup();
  const disconnect = await player.connectBackend();
  try {
    await source().playExternal(first);
    snapshot({ currentIndex: 0, positionMs: 1500, isPlaying: true });
    assert.equal(player.currentTrack.title, 'Native');
    assert.equal(player.positionSec, 1.5);
    assert.equal(media.at(-1).paused, true);
  } finally { disconnect(); }
});

test('failed native pause preserves the prior queue and never starts a competing stream', async () => {
  const { player, source, media } = setup({ pause: () => { throw Error('pause failed'); } });
  player.queue = [{ id: 'existing', title: 'Original' }];
  player.isPlaying = true;
  await assert.rejects(source().playExternal(first), /pause failed/);
  assert.equal(player.currentTrack.title, 'Original');
  assert.ok(media.every(item => item.paused));
});

test('failed playback rejects, clears buffering and reports a safe error', async () => {
  const { source, player } = setup({ play: () => { throw Error(first.url); } });
  await assert.rejects(source().playExternal(first), /stream/i);
  assert.equal(player.isPlaying, false);
  assert.equal(player.isBuffering, false);
  assert.match(player.lastError, /stream/i);
  assert.doesNotMatch(player.lastError, /private/);
});

test('safe mode and disabled scripts have no unscoped entry point or reusable handles', async () => {
  assert.equal(setup({ safeMode: true }).source(), undefined);
  assert.equal(setup({ enabled: false }).source(), undefined);
  const { source, manager, media, global } = setup();
  assert.equal(global.playExternal, undefined);
  const old = source();
  await old.playExternal(first);
  await manager.togglePlugin('one');
  assert.ok(media.at(-1).paused && !media.at(-1).src);
  await assert.rejects(old.playExternal(second), { name: 'AbortError' });
  await manager.togglePlugin('one');
  await assert.rejects(old.playQueue([second]), { name: 'AbortError' });
  await source().playExternal(second);
  const current = source();
  await manager.setAllDisabled(true);
  assert.ok(media.at(-1).paused);
  await assert.rejects(current.playExternal(first), { name: 'AbortError' });
});

test('only the owner can tear down a replacement, even when the first script is uninstalled', async () => {
  const { source, manager, media, player } = setup();
  const old = source();
  await old.playExternal(first);
  await source('two').playExternal(second);
  await manager.uninstallPlugin('one');
  assert.equal(player.currentTrack.title, 'Second');
  assert.equal(media.at(-1).paused, false);
  await assert.rejects(old.playExternal(first), { name: 'AbortError' });
  manager.safeMode = true;
  manager.syncPluginScripts();
  assert.ok(media.at(-1).paused && !media.at(-1).src);
});

test('disabling a plugin while the native player pauses cancels the pending handoff', async () => {
  const gate = Promise.withResolvers();
  const { source, player, manager, media, calls } = setup({ pause: () => gate.promise });
  player.isPlaying = true;
  const pending = source().playExternal(first);
  await Promise.resolve();
  assert.equal(calls.at(-1)[0], 'player_pause');
  await manager.togglePlugin('one');
  gate.resolve();
  await assert.rejects(pending, { name: 'AbortError' });
  assert.ok(media.every(a => a.paused && !a.src));
  assert.equal(player.currentTrack, null);
});

test('a stale enabled flag cannot run a source disabled on disk or in the saved registry', async () => {
  for (const [diskEnabled, savedEnabled] of [[false, true], [true, false], [true, true]]) {
    const { manager, source } = setup({ diskEnabled, savedEnabled });
    await manager.init();
    assert.equal(Boolean(source()), diskEnabled && savedEnabled);
  }
});

test('unsupported audio types reject before pausing the native player', async () => {
  const { source, player, calls } = setup();
  player.isPlaying = true;
  await assert.rejects(source().playQueue([first, { ...second, mimeType: 'audio/unsupported' }]), /mime/i);
  assert.equal(player.isPlaying, true);
  assert.deepEqual(calls, []);
});

test('repeat, shuffle and queue edits keep the requested stream paired with its own URL', async () => {
  const { player, media, source } = setup();
  player.toggleShuffle();
  await source().playQueue([first, second, { ...first, title: 'Third' }], 1);
  assert.equal(media.at(-1).src, second.url);
  const remaining = player.upcoming.map(item => item.track);
  assert.equal(remaining.length, 2);
  player.clearUpcoming();
  assert.equal(player.currentTrack.title, 'Second');
  assert.equal(player.restoreClearedUpcoming(remaining, player.currentTrack.id), true);
  player.moveUpcoming(0, 1);
  player.next();
  assert.equal(player.currentTrack.title, remaining[1].title);
  assert.equal(media.at(-1).src, first.url);
  player.cycleRepeat();
  player.cycleRepeat();
  media.at(-1).onended();
  assert.equal(player.currentTrack.title, remaining[1].title);
  assert.equal(media.at(-1).src, first.url);
});

test('a native selection supersedes a delayed stream request', async () => {
  const gate = Promise.withResolvers();
  const { source, player, media } = setup({ pause: () => gate.promise });
  const song = { ...native, id: 'original', durationSec: 9 };
  player.isPlaying = true;
  const pending = source().playExternal(first);
  await Promise.resolve();
  player.playTrack(song, [song]);
  gate.resolve();
  await assert.rejects(pending, { name: 'AbortError' });
  assert.equal(player.currentTrack.title, 'Native');
  assert.ok(media.every(audio => audio.paused));
});

test('adding a library song plays it through the native queue without forwarding external entries', async () => {
  const { source, player, calls, media } = setup();
  await source().playExternal(first);
  const song = { ...native, id: 'original', durationSec: 9 };
  player.addToQueue(song);
  player.next();
  assert.deepEqual(player.queue.map(row => row.title), ['Native']);
  assert.equal(calls.at(-1)[0], 'player_play_queue');
  assert.deepEqual(calls.at(-1)[1].tracks.map(row => row.videoId), ['normal']);
  assert.ok(media.at(-1).paused);
});
