import assert from 'node:assert/strict';
import { test } from 'node:test';
import { originalAlbumYear } from './albumYears.ts';

const itunes = [
  { title: 'Kind of Blue', year: 1959 },
  { title: 'Kind of Blue (Legacy Edition)', year: 2009 },
  { title: 'Midnights (3am Edition)', year: 2022 },
];

test('a re-uploaded album shows its original year', () => {
  assert.equal(originalAlbumYear('Kind Of Blue', 2026, itunes), 1959);
  assert.equal(originalAlbumYear('Kind Of Blue (Remastered 2026)', 2026, itunes), 1959);
  assert.equal(originalAlbumYear('Copenhagen Live 1969', 2026, []), 1969);
  assert.equal(originalAlbumYear("Miles '56 (Remastered 2026)", 2026, []), 1956);
  assert.equal(originalAlbumYear('The Best Of Miles Davis & John Coltrane (1955-1961)', 2001, []), 1961);
});

test('years are left alone when nothing says otherwise', () => {
  assert.equal(originalAlbumYear("1989 (Taylor's Version)", 2023, []), 2023);
  assert.equal(originalAlbumYear('1989 (Live)', 2023, []), 2023);
  assert.equal(originalAlbumYear('Midnights', 2022, itunes), 2022);
  assert.equal(originalAlbumYear('Unknown Album', 2026, itunes), 2026);
  assert.equal(originalAlbumYear('Unknown Album', 0, []), 0);
  assert.equal(originalAlbumYear('Kind of Blue', 1958, itunes), 1958);
});
