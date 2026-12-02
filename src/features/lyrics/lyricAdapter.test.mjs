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
const { withStanzaBreaks, romanizedWordsForKaraoke } = await import(pathToFileURL(file).href);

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

test('romanizedWordsForKaraoke aligns 1:1 when word counts match and interpolates across syllables otherwise', () => {
  const groups = [
    { syllables: [{ text: 'तुम', startMs: 1000, endMs: 1400 }], hasTrailingSpace: true, canWrap: false },
    { syllables: [{ text: 'ही', startMs: 1400, endMs: 1900 }], hasTrailingSpace: true, canWrap: false },
    { syllables: [{ text: 'हो', startMs: 1900, endMs: 2600 }], hasTrailingSpace: false, canWrap: false },
  ];
  assert.deepEqual(romanizedWordsForKaraoke('Tum hi ho', groups, 1000, 2600), [
    { text: 'Tum', startMs: 1000, endMs: 1400 },
    { text: 'hi', startMs: 1400, endMs: 1900 },
    { text: 'ho', startMs: 1900, endMs: 2600 },
  ]);

  const cjkGroups = [
    {
      syllables: [
        { text: 'こん', startMs: 1000, endMs: 1500 },
        { text: 'にちは', startMs: 1500, endMs: 2000 },
        { text: '世界', startMs: 2000, endMs: 3000 },
      ],
      hasTrailingSpace: false,
      canWrap: true,
    },
  ];
  const mapped = romanizedWordsForKaraoke('Konnichiwa sekai', cjkGroups, 1000, 3000);
  assert.equal(mapped.length, 2);
  assert.equal(mapped[0].startMs, 1000);
  assert.ok(mapped[0].endMs > mapped[0].startMs);
  assert.equal(mapped[1].endMs, 3000);
});
