import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { flushSync, untrack } from 'svelte';
import { compile } from 'svelte/compiler';
import * as runtime from 'svelte/internal/client';

// Run the component's effects and media handlers without a browser or a decoder.
const source = readFileSync(new URL('./AnimatedArtworkVideo.svelte', import.meta.url), 'utf8');
const script = source.slice(0, source.indexOf('</script>') + '</script>'.length);
const video = source.match(/<video\s[\s\S]*?<\/video>/)[0];
const code = compile(script + video, { filename: 'AnimatedArtworkVideo.svelte', generate: 'client' })
  .js.code.replace(/^import [^;]+;$/gm, '').replace('export default function', 'return function');

// Use the actual TypeScript helpers while supplying controlled Svelte stores below.
const helpers = {};
for (const [, path] of script.matchAll(/from ['"]\$src\/([^'"]+)['"]/g)) {
  if (!path.endsWith('.svelte')) Object.assign(helpers, await import('../../' + path + '.ts'));
}

function setup(t, props = { musicVideoUrl: 'clip.mp4' }) {
  const player = runtime.proxy({
    isPlaying: true, isBuffering: false, speed: 1, positionSec: 5, seekRevision: 0, durationSec: 180,
  });
  const governor = runtime.proxy({ focused: true, visible: true });
  const store = {
    playingUrl: '', markDimensions() {},
    markPlaying(url) { this.playingUrl = url; },
    clearPlaybackVisual() { this.playingUrl = ''; },
  };
  const seeks = [];
  const handlers = {};
  const media = {
    time: 5, duration: 120, playbackRate: 1, readyState: 4, paused: true, ended: false,
    get currentTime() { return this.time; },
    set currentTime(value) { seeks.push(value); this.time = value; this.ended = false; },
    getAttribute(key) { return this[key]; },
    removeAttribute(key) { delete this[key]; },
    pause() { this.paused = true; },
    async play() { this.paused = false; },
    load() {},
  };
  const bindings = {
    ...helpers, untrack, onMount() {}, document: { hidden: false, createElement: () => ({}) },
    playerStore: player, renderGovernor: governor, musicVideoStore: store,
    settingsStore: { canvasEnabled: true, performanceMode: false, videoSyncOffsetMs: 0 },
  };
  const component = new Function('$', ...Object.keys(bindings), code)({
    ...runtime, from_html: () => () => media, append() {}, set_class() {}, set_style() {},
    set_attribute(node, key, value) { node[key] = value; },
    event(name, node, handler) { handlers[name] = () => handler({ currentTarget: node }); },
  }, ...Object.values(bindings));
  const destroy = runtime.effect_root(() => component(null, props));
  t.after(destroy);
  flushSync();
  const fire = name => flushSync(() => handlers[name]?.());
  fire('playing');
  assert.equal(media.paused, false);
  seeks.length = 0;
  return { player, governor, media, store, seeks, fire };
}

test('switching apps holds the frame without seeking on background ticks or media events', (t) => {
  const { governor, media, player, seeks, fire } = setup(t);
  flushSync(() => { governor.focused = false; });
  assert.equal(media.paused, true);
  for (const second of [6, 7, 8]) flushSync(() => { player.positionSec = second; });
  fire('loadedmetadata');
  fire('canplay');
  assert.deepEqual(seeks, []);
  flushSync(() => { governor.focused = true; });
  assert.deepEqual(seeks, [8]);
  assert.equal(media.paused, false);
});

test('even a brief switch resyncs once on return while respecting buffering', (t) => {
  const { governor, media, player, seeks } = setup(t);
  flushSync(() => { governor.focused = false; });
  flushSync(() => { player.positionSec = 5.3; player.isBuffering = true; });
  flushSync(() => { governor.focused = true; });
  assert.deepEqual(seeks, [5.3]);
  assert.equal(media.paused, true);
  flushSync(() => { player.isBuffering = false; });
  assert.equal(media.paused, false);
  assert.deepEqual(seeks, [5.3]);
});

test('a shorter video yields to artwork at its natural end even between audio ticks', (t) => {
  const { media, player, store, fire } = setup(t);
  assert.equal(store.playingUrl, 'clip.mp4');
  media.time = 119.8;
  flushSync(() => { player.positionSec = 119.8; });
  assert.equal(media.paused, false);
  media.time = media.duration;
  media.paused = media.ended = true;
  fire('ended');
  fire('seeked');
  assert.equal(store.playingUrl, '');
  assert.equal(player.isPlaying, true);
  assert.equal(player.positionSec, 119.8);
  flushSync(() => { player.positionSec = 0; });
  fire('playing');
  assert.equal(store.playingUrl, 'clip.mp4');
  assert.equal(media.currentTime, 0);
});

test('a clip ending within the drift tolerance of the song keeps the final frame', (t) => {
  const { media, player, store, fire } = setup(t);
  player.durationSec = 120.3;
  media.time = 120;
  media.ended = media.paused = true;
  fire('ended');
  flushSync(() => { player.positionSec = 120.1; });
  assert.equal(store.playingUrl, 'clip.mp4');
  assert.equal(media.paused, true);
});

test('seeking beyond the video never shows its last frame and seeking back restores it', (t) => {
  const { player, media, store, seeks, fire } = setup(t);
  flushSync(() => { player.positionSec = 145; player.seekRevision++; });
  fire('canplay');
  assert.equal(store.playingUrl, '');
  assert.equal(media.paused, true);
  assert.deepEqual(seeks, []);
  flushSync(() => { player.positionSec = 8.25; player.seekRevision++; });
  fire('seeked');
  assert.deepEqual(seeks, [8.25]);
  assert.equal(media.paused, false);
  assert.equal(store.playingUrl, 'clip.mp4');
});

test('ordinary drift stays within tolerance and explicit seeks still apply immediately', (t) => {
  const { player, media, seeks } = setup(t);
  media.time = 5.8;
  flushSync(() => { player.positionSec = 6; player.speed = 1.5; });
  assert.deepEqual(seeks, []);
  assert.equal(media.playbackRate, 1.5);
  flushSync(() => { player.positionSec = 6.1; player.seekRevision++; });
  assert.deepEqual(seeks, [6.1]);
});

test('looping artwork follows focus independently of the song clock', (t) => {
  const { player, media, seeks, governor, store } = setup(t, { videoUrls: ['canvas.mp4'] });
  assert.equal(media.loop, true);
  flushSync(() => { governor.focused = false; });
  assert.equal(media.paused, true);
  flushSync(() => { player.positionSec = 150; });
  flushSync(() => { governor.focused = true; });
  assert.equal(media.paused, false);
  assert.deepEqual(seeks, []);
  assert.equal(store.playingUrl, '');
});
