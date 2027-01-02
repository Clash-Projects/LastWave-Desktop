import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import { test } from 'node:test';
import { flushSync, untrack } from 'svelte';
import { compileModule } from 'svelte/compiler';
import * as runtime from 'svelte/internal/client';
import { activeLineIndex } from '../../features/lyrics/lyricAdapter.ts';

// Run the component's actual reactive sync effect without a DOM or a network video.
const component = readFileSync(new URL('./AnimatedArtworkVideo.svelte', import.meta.url), 'utf8');
const script = stripTypeScriptTypes(component.match(/<script lang="ts">([\s\S]*?)<\/script>/)[1])
  .replace(/^\s*import[\s\S]*?from ['"][^'"]+['"];?\r?\n/gm, '')
  .replace('$props()', 'props');
const compiled = compileModule(`${script}
  export function attachVideo(el) { videoEl = el; }
`, { filename: 'AnimatedArtworkVideo.svelte.js', generate: 'client' }).js.code
  .replace(/^import .* from ['"]svelte\/internal\/client['"];?$/m, '')
  .replace(/\bexport /g, '');

function createHarness(t, { synced = true, speed = 1, duration = 300 } = {}) {
  const player = runtime.proxy({ positionSec: 10, speed, isPlaying: true, isBuffering: false, seekRevision: 0 });
  const governor = runtime.proxy({ focused: true, visible: true });
  let time = 10;
  let seeks = 0;
  // Like an HTMLVideoElement, a class instance must not become a Svelte state proxy.
  const video = new (class {
    duration = duration;
    readyState = 4;
    playbackRate = 1;
    paused = true;
    get currentTime() { return time; }
    set currentTime(value) { time = value; seeks += 1; }
    play() { this.paused = false; return Promise.resolve(); }
    pause() { this.paused = true; }
  })();
  const bindings = {
    props: synced ? { musicVideoUrl: 'fixture://video' } : { videoUrls: ['fixture://artwork'] },
    onMount: () => {}, untrack, playerStore: player, renderGovernor: governor,
    settingsStore: { canvasEnabled: true, performanceMode: false },
    musicVideoStore: {}, releaseWebviewMemory: () => {},
  };
  let instance;
  const dispose = runtime.effect_root(() => {
    instance = new Function('$', ...Object.keys(bindings), `${compiled}\nreturn { attachVideo };`)(
      runtime, ...Object.values(bindings),
    );
    instance.attachVideo(video);
  });
  t.after(dispose);
  flushSync();
  return {
    player, governor, video, get seeks() { return seeks; },
    setTime(value) { time = value; },
    update(values) { Object.assign(player, values); flushSync(); },
    advance(seconds, { stalled = false } = {}) {
      for (let remaining = seconds; remaining > 0.000001; remaining -= 0.1) {
        const step = Math.min(0.1, remaining);
        if (player.isPlaying && !player.isBuffering) player.positionSec += step * player.speed;
        if (!video.paused && !stalled) time += step * video.playbackRate;
        flushSync();
      }
    },
  };
}

test('a short video stall recovers alignment with the audio and lyrics clock', (t) => {
  const h = createHarness(t);
  const initialSeeks = h.seeks;
  assert.equal(h.video.paused, false);
  h.advance(0.3, { stalled: true });
  h.advance(12);
  const lag = h.player.positionSec - h.video.currentTime;
  t.diagnostic(`audio ${h.player.positionSec.toFixed(3)} s, video ${h.video.currentTime.toFixed(3)} s, lag ${lag.toFixed(3)} s`);
  assert.ok(Math.abs(lag) <= 0.08, `video remains ${lag.toFixed(3)} s behind audio and lyrics`);
  assert.equal(h.seeks, initialSeeks, 'small drift should recover without repeated seeks');
  assert.ok(Math.abs(h.player.positionSec - 22.3) < 1e-9, 'video correction must not move the audio clock');
  const cues = [
    { text: 'previous cue', startMs: 0, endMs: 22100 },
    { text: 'current cue', startMs: 22100, endMs: 30000 },
  ];
  assert.equal(activeLineIndex(cues, h.player.positionSec * 1000), 1);
  assert.equal(activeLineIndex(cues, h.video.currentTime * 1000), 1);
});

test('resume after audio buffering reanchors even inside the old drift tolerance', (t) => {
  const h = createHarness(t);
  h.update({ isBuffering: true });
  assert.equal(h.video.paused, true);
  h.setTime(h.player.positionSec - 0.3);
  h.update({ isBuffering: false });
  assert.equal(h.video.paused, false);
  assert.equal(h.video.currentTime, h.player.positionSec);
});

for (const speed of [0.5, 1, 2.5]) {
  for (const drift of [-0.3, 0.3]) {
    test(`small drift ${drift} s converges at playback speed ${speed}`, (t) => {
      const h = createHarness(t, { speed });
      const initialSeeks = h.seeks;
      h.setTime(h.player.positionSec - drift);
      h.advance(20);
      assert.ok(Math.abs(h.player.positionSec - h.video.currentTime) <= 0.08);
      assert.equal(h.seeks, initialSeeks);
      assert.equal(h.player.speed, speed);
      assert.equal(h.video.playbackRate, speed);
    });
  }
}

test('small drift uses bounded rate correction in each direction', (t) => {
  const h = createHarness(t, { speed: 2 });
  h.setTime(10.7);
  h.update({ positionSec: 11 });
  assert.equal(h.video.playbackRate, 2.1);
  h.setTime(11.3);
  h.update({ speed: 1 });
  assert.equal(h.video.playbackRate, 0.95);
  h.setTime(10.96);
  h.update({ speed: 1.5 });
  assert.equal(h.video.playbackRate, 1.5, 'timing noise inside 80 ms should not change the selected rate');
});

test('a quick pause and resume reanchors the held frame', (t) => {
  const h = createHarness(t);
  h.update({ isPlaying: false });
  assert.equal(h.video.paused, true);
  h.setTime(9.7);
  h.update({ isPlaying: true });
  assert.equal(h.video.currentTime, 10);
  assert.equal(h.video.paused, false);
});

test('regaining focus reanchors a video paused to save decoding work', (t) => {
  const h = createHarness(t);
  h.governor.focused = false;
  flushSync();
  assert.equal(h.video.paused, true);
  h.advance(0.3);
  h.governor.focused = true;
  flushSync();
  assert.equal(h.video.currentTime, h.player.positionSec);
  assert.equal(h.video.paused, false);
});

test('a large drift and an explicit small seek still seek to the audio clock', (t) => {
  const h = createHarness(t);
  h.setTime(8);
  h.update({ positionSec: 11 });
  assert.equal(h.video.currentTime, 11);
  h.update({ positionSec: 11.05, seekRevision: 1 });
  assert.equal(h.video.currentTime, 11.05);
  assert.equal(h.video.playbackRate, h.player.speed);
  h.update({ positionSec: 0, seekRevision: 2 });
  assert.equal(h.video.currentTime, 0);
});

test('a seek clears rate correction and the last frame still pauses at the video boundary', (t) => {
  const h = createHarness(t, { duration: 12 });
  h.setTime(10.7);
  h.update({ positionSec: 11 });
  assert.ok(h.video.playbackRate > 1);
  h.update({ positionSec: 11.2, seekRevision: 1 });
  assert.equal(h.video.currentTime, 11.2);
  assert.equal(h.video.playbackRate, 1);
  h.update({ positionSec: 12, seekRevision: 2 });
  assert.equal(h.video.currentTime, 11.9);
  assert.equal(h.video.paused, true);
  assert.equal(h.video.playbackRate, 1);
});

test('looping artwork keeps its own timeline and playback rate', (t) => {
  const h = createHarness(t, { synced: false });
  h.video.playbackRate = 0.8;
  h.setTime(2);
  h.update({ positionSec: 50, speed: 2, seekRevision: 1 });
  assert.equal(h.video.currentTime, 2);
  assert.equal(h.video.playbackRate, 0.8);
  assert.equal(h.seeks, 0);
});
