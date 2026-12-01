// Run with: node --test src/features/lyrics/lyricAdapter.test.mjs
import assert from 'node:assert/strict';
import { readFileSync, writeFileSync, mkdtempSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { pathToFileURL } from 'node:url';

const src = stripTypeScriptTypes(readFileSync(new URL('./lyricAdapter.ts', import.meta.url), 'utf8')).replace(
  /^import[\s\S]*?from ['"][^'"]+['"];?\r?\n/gm,
  '',
);
const file = join(mkdtempSync(join(tmpdir(), 'lw-lyrics-')), 'lyricAdapter.mjs');
writeFileSync(file, src);
const { withStanzaBreaks } = await import(pathToFileURL(file).href);

const L = (text, startMs = 0, endMs = startMs) => ({ text, startMs, endMs });

test('blank lines become a stanza break on the next line and are dropped', () => {
  const out = withStanzaBreaks([L('a'), L('b'), L(''), L('  '), L('c'), L('d')]);
  assert.deepEqual(out.map((l) => l.text), ['a', 'b', 'c', 'd']);
  assert.deepEqual(out.map((l) => Boolean(l.stanzaStart)), [false, false, true, false]);
});

test('leading blank lines never mark the first line', () => {
  const out = withStanzaBreaks([L(''), L('a')]);
  assert.equal(out[0].stanzaStart, undefined);
});

test('a sung pause of 2.5s or more starts a stanza (Flutter assembleStanzas)', () => {
  // a ends at 2000 → b at 4400 is a 2400ms gap; b ends at max(5000, 4400+1000)=5400 → c at 8100 is 2700ms
  const out = withStanzaBreaks([L('a', 1000, 2000), L('b', 4400, 5000), L('c', 8100, 9000)]);
  assert.deepEqual(out.map((l) => Boolean(l.stanzaStart)), [false, false, true]);
});
