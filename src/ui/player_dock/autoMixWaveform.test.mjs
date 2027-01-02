import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { compile } from 'svelte/compiler';
import * as runtime from 'svelte/internal/server';
import { render } from 'svelte/server';

// Render the dock with its real seek and volume sliders. Leave unrelated icons,
// artwork and buttons out so these tests need neither a DOM nor a desktop host.
function component(file) {
  const source = readFileSync(new URL(file, import.meta.url), 'utf8');
  const children = new Map();
  for (const [, name, path] of source.matchAll(/import (WaveSlider|AutoMixWaveform) from '\$src\/ui\/([^']+)'/g)) {
    children.set(name, component('../' + path));
  }
  const js = compile(source, { filename: file, generate: 'server', css: 'external' }).js.code
    .replace(/^import .*;$/gm, '')
    .replace('export default function', 'return function');
  return (bindings) => {
    const scope = { ...bindings };
    for (const [name, build] of children) scope[name] = build(bindings);
    return new Function('$', ...Object.keys(scope), js)(runtime, ...Object.values(scope));
  };
}

const dock = component('../now_playing/ImmersivePlayerDock.svelte');
const noop = () => {};
const song = { id: 'a', title: 'First', artist: 'Artist', artists: ['Artist'], album: 'First album' };
const next = { ...song, id: 'b', title: 'Second', album: 'Another album' };

function seekbar({ player = {}, settings = {}, idle = false, live = true, reduced = false } = {}) {
  const bindings = {
    playerStore: {
      currentTrack: song, nextTrack: next, repeat: 'off', isPlaying: true, isBuffering: false,
      durationSec: 200, positionSec: 125, volume: 0.6, ...player,
    },
    settingsStore: { autoMixEnabled: true, ...settings },
    prefersReducedMotion: { current: reduced },
    renderGovernor: { live },
    immersiveState: { controlsIdle: idle },
    libraryStore: { isLiked: () => false },
    formatDuration: String,
    Artwork: noop, ArtistLine: noop, ExplicitBadge: noop, BestPartButton: noop, WaveIcon: noop,
  };
  const { body } = render(dock(bindings));
  assert.equal(body.match(/type="range"/g)?.length, 2);
  assert.match(body, /aria-label="Seek track position"/);
  assert.match(body, /aria-label="Volume"/);
  return body.match(/<svg[^>]*data-lw="automix-waveform"[^>]*>/g) ?? [];
}

test('AutoMix adds one decorative waveform to the played part of the seek bar', () => {
  const waves = seekbar();
  assert.equal(waves.length, 1);
  assert.match(waves[0], /aria-hidden="true"/);
  assert.match(waves[0], /--played:\s*62\.5%/);
});

test('the waveform follows a seek and stops at the end of the rail', () => {
  assert.match(seekbar({ player: { positionSec: 50 } })[0] ?? '', /--played:\s*25%/);
  assert.match(seekbar({ player: { positionSec: 205 } })[0] ?? '', /--played:\s*100%/);
  assert.deepEqual(seekbar({ player: { positionSec: 0 } }), []);
  assert.deepEqual(seekbar({ player: { durationSec: 0 } }), []);
  assert.deepEqual(seekbar({ player: { durationSec: Infinity } }), []);
  assert.deepEqual(seekbar({ player: { positionSec: NaN } }), []);
});

test('the ordinary seek bar stays in place without a music pair or with AutoMix off', () => {
  assert.deepEqual(seekbar({ settings: { autoMixEnabled: false, crossfadeEnabled: true } }), []);
  for (const player of [
    { nextTrack: null }, { repeat: 'one' }, { nextTrack: song },
    { currentTrack: { ...song, isPodcast: true } }, { nextTrack: { ...next, isPodcast: true } },
    { nextTrack: { ...next, album: song.album } },
  ]) assert.deepEqual(seekbar({ player }), []);
});

test('two unknown albums do not imply a gapless album transition', () => {
  const player = { currentTrack: { ...song, album: '' }, nextTrack: { ...next, album: '' } };
  assert.equal(seekbar({ player }).length, 1);
});

test('paused, buffering and hidden controls do not animate', () => {
  for (const state of [
    { player: { isPlaying: false } }, { player: { isBuffering: true } }, { idle: true }, { live: false },
  ]) assert.deepEqual(seekbar(state), []);
});

test('both motion preferences and performance mode suppress the waveform', () => {
  assert.deepEqual(seekbar({ settings: { reduceMotion: true } }), []);
  assert.deepEqual(seekbar({ reduced: true }), []);
  assert.deepEqual(seekbar({ settings: { performanceMode: true } }), []);
});
