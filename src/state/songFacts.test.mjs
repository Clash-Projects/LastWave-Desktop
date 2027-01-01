import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import { test } from 'node:test';
import ts from 'typescript';
import { setBoundedMap } from '../lib/boundedCache.ts';
import { splitArtistNames } from '../lib/artistNames.ts';

const source = stripTypeScriptTypes(
  readFileSync(new URL('./songFacts.ts', import.meta.url), 'utf8'),
).replace(/^import[\s\S]*?from ['"][^'"]+['"];?\r?\n/gm, '').replace(/\bexport /g, '');

const librarySource = readFileSync(new URL('./library.svelte.ts', import.meta.url), 'utf8');
const libraryAst = ts.createSourceFile('library.svelte.ts', librarySource, ts.ScriptTarget.Latest, true);
const mapper = libraryAst.statements.find((node) => ts.isFunctionDeclaration(node) && node.name?.text === 'mapYtTrack');
assert.ok(mapper, 'the real library mapper must be exercised');
const mapperSource = stripTypeScriptTypes(mapper.getText(libraryAst)).replace(/^export /, '');

function createHarness(saved = []) {
  let facts;
  let timer;
  let persisted = saved;
  let saves = 0;
  const api = new Function('Map', 'localStorage', 'setTimeout', 'setBoundedMap', source + '\nreturn { rememberSongFacts, isExplicit, playCountText };')(
    class extends Map {
      constructor(entries) {
        super(entries);
        facts = this;
      }
    },
    {
      getItem: () => JSON.stringify(saved),
      setItem: (_key, value) => { persisted = JSON.parse(value); saves += 1; },
    },
    (callback) => { timer = callback; return 1; },
    setBoundedMap,
  );
  const mapYtTrack = new Function('rememberSongFacts', 'splitArtistNames', mapperSource + '\nreturn mapYtTrack;')(
    api.rememberSongFacts, splitArtistNames,
  );
  return {
    ...api, mapYtTrack,
    retained: () => facts.size,
    saved: () => persisted,
    saves: () => saves,
    flushSave() { const callback = timer; timer = null; callback?.(); },
  };
}

const LIMIT = 3000;
const track = (videoId) => ({ videoId });

test('browsing successive library batches keeps song facts bounded in RAM after saves', (t) => {
  const h = createHarness();
  const retained = [];
  for (let batch = 0; batch < 20; batch += 1) {
    for (let i = 0; i < 1000; i += 1) {
      h.mapYtTrack({ videoId: 'track-' + (batch * 1000 + i), title: 'Song', artist: 'Artist', isExplicit: true, playCount: '100 plays' });
    }
    h.flushSave();
    retained.push(h.retained());
  }
  t.diagnostic('retained facts after 1,000 / 10,000 / 20,000 tracks: ' + [retained[0], retained[9], retained[19]].join(' / '));
  assert.deepEqual(retained, Array.from({ length: 20 }, (_, i) => Math.min((i + 1) * 1000, LIMIT)));
  assert.equal(h.playCountText(track('track-0')), '');
  assert.equal(h.playCountText(track('track-19999')), '100 plays');
  assert.equal(h.saved().length, LIMIT);
  assert.equal(h.saves(), 20);
});

test('hydrating an oversized saved cache releases the oldest entries immediately', () => {
  const saved = Array.from({ length: LIMIT + 50 }, (_, i) => ['track-' + i, { explicit: true }]);
  const h = createHarness(saved);
  assert.equal(h.retained(), LIMIT);
  assert.equal(h.isExplicit(track('track-0')), false);
  assert.equal(h.isExplicit(track('track-50')), true);
  assert.equal(h.isExplicit(track('track-' + (LIMIT + 49))), true);
});

test('refreshing an existing song preserves its facts and its place in the cache', () => {
  const h = createHarness();
  for (let i = 0; i < LIMIT; i += 1) h.rememberSongFacts('track-' + i, true, '10 plays');
  h.rememberSongFacts('track-0', false, '20 plays');
  h.rememberSongFacts('new-track', true, '1 play');
  assert.equal(h.retained(), LIMIT);
  assert.equal(h.isExplicit(track('track-0')), true);
  assert.equal(h.playCountText(track('track-0')), '20 plays');
  assert.equal(h.playCountText(track('track-1')), '');
  h.flushSave();
  assert.deepEqual(h.saved().slice(-2).map(([key]) => key), ['track-0', 'new-track']);
});

test('unchanged facts do not schedule more writes or displace other entries', () => {
  const h = createHarness();
  h.rememberSongFacts('known', true, '10 plays');
  h.flushSave();
  h.rememberSongFacts('known', true, '10 plays');
  h.rememberSongFacts('', true, '10 plays');
  h.rememberSongFacts('empty');
  h.flushSave();
  assert.equal(h.retained(), 1);
  assert.equal(h.saves(), 1);
});

test('evicting supplemental facts preserves explicit labels and play counts held by tracks', () => {
  const h = createHarness();
  const mapped = h.mapYtTrack({ videoId: 'first', title: 'Song', artist: 'Artist', isExplicit: true, playCount: '100 plays' });
  for (let i = 0; i < LIMIT; i += 1) h.rememberSongFacts('other-' + i, true, '1 play');
  assert.equal(h.isExplicit(track('first')), false);
  assert.equal(h.isExplicit(mapped), true);
  assert.equal(h.playCountText(mapped), '100 plays');
});
