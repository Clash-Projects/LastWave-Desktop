// Run with: node --test src/ui/lyrics/shareClip.test.mjs
import assert from 'node:assert/strict';
import { readFileSync, writeFileSync, mkdtempSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { pathToFileURL } from 'node:url';

const dir = mkdtempSync(join(tmpdir(), 'lw-clip-'));
function load(from, to) {
  const js = stripTypeScriptTypes(readFileSync(new URL(from, import.meta.url), 'utf8')).replace(
    '$src/features/lyrics/lyricAdapter',
    './lyricAdapter.mjs',
  );
  writeFileSync(join(dir, to), js);
}
load('../../features/lyrics/lyricAdapter.ts', 'lyricAdapter.mjs');
load('./shareClip.ts', 'shareClip.mjs');
const { cardLine, clipFor, cropRect, lineEndMs, sungChars } = await import(pathToFileURL(join(dir, 'shareClip.mjs')).href);

const L = (text, startMs, endMs, words) => ({ text, startMs, endMs, words });
const every = (n, step, length) => Array.from({ length: n }, (_, i) => L(`line ${i}`, i * step, i * step + length));

test('a short selection plays whole, with a little air around it', () => {
  const clip = clipFor([L('a', 10_000, 12_000), L('b', 12_000, 14_000), L('c', 20_000, 22_000)], 0, 1);
  assert.deepEqual(clip, { first: 0, last: 1, startMs: 9_600, endMs: 14_700 });
});

test('the tail stops where the next line starts', () => {
  assert.equal(clipFor([L('a', 1_000, 3_000), L('b', 3_200, 5_000)], 0, 0).endMs, 3_200);
});

test('a line that would cross the minute is left out whole', () => {
  const lines = every(10, 9_000, 8_000);
  const clip = clipFor(lines, 0, 9);
  // line 5 ends at 53 s, line 6 at 62 s
  assert.equal(clip.last, 5);
  assert.ok(clip.endMs - clip.startMs <= 60_000);
});

test('one line longer than a minute is cut at the minute', () => {
  const clip = clipFor([L('a', 5_000, 90_000, [{ text: 'a', startMs: 5_000, endMs: 90_000 }])], 0, 0);
  assert.equal(clip.endMs - clip.startMs, 60_000);
});

test('word times win over a line end that covers a solo', () => {
  const words = [{ text: 'hi', startMs: 1_000, endMs: 1_500 }];
  assert.equal(lineEndMs([L('hi', 1_000, 30_000, words)], 0), 1_500);
  assert.equal(lineEndMs([L('hi', 1_000, 30_000)], 0), 11_000);
});

test('syllables fill a word piece by piece', () => {
  const words = [
    { text: 'hel', startMs: 0, endMs: 300 },
    { text: 'lo ', startMs: 400, endMs: 600 },
    { text: 'you', startMs: 700, endMs: 900 },
  ];
  const line = cardLine([L('hello you', 0, 900, words)], 0);
  assert.deepEqual(line.words.map((w) => [w.text, w.spaceAfter]), [['hello', true], ['you', false]]);
  assert.equal(sungChars(line.words[0], -1), 0);
  assert.equal(sungChars(line.words[0], 100), 1);
  assert.equal(sungChars(line.words[0], 350), 3);
  assert.equal(sungChars(line.words[0], 500), 4);
  assert.equal(sungChars(line.words[0], 9_999), 5);
});

test('a line without word times lights up at once', () => {
  const line = cardLine([L('all of it', 1_000, 3_000)], 0);
  assert.equal(line.wordTimed, false);
  assert.ok(line.words.every((w) => sungChars(w, 1_260) === w.text.length));
});

test('text without spaces can wrap at every character', () => {
  const line = cardLine([L('君の名は', 0, 400, [{ text: '君の名は', startMs: 0, endMs: 400 }])], 0);
  assert.deepEqual(line.words.map((w) => w.text), ['君', 'の', '名', 'は']);
  assert.equal(line.words[3].parts[0].endMs, 400);
});

test('the chosen part of a picture keeps the card shape and stays inside it', () => {
  assert.deepEqual(cropRect(1000, 1000, 0.5, { x: 0.5, y: 0.5, zoom: 1 }), { x: 250, y: 0, w: 500, h: 1000 });
  assert.deepEqual(cropRect(1000, 1000, 2, { x: 1, y: 0, zoom: 2 }), { x: 500, y: 0, w: 500, h: 250 });
});
