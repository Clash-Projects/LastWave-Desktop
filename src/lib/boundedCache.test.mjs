import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  addBoundedSet,
  pruneExpiredAndCap,
  setBoundedKey,
  setBoundedMap,
  setBoundedRecord,
} from './boundedCache.ts';

test('setBoundedMap refreshes recency and evicts oldest entries beyond maxSize', () => {
  const m = new Map();
  setBoundedMap(m, 'a', 1, 2);
  setBoundedMap(m, 'b', 2, 2);
  setBoundedMap(m, 'a', 10, 2);
  setBoundedMap(m, 'c', 3, 2);
  assert.deepEqual([...m.entries()], [['a', 10], ['c', 3]]);

  setBoundedMap(m, 'd', 4, 0);
  assert.equal(m.size, 0);
});

test('addBoundedSet bounds unique values in insertion/recency order', () => {
  const s = new Set();
  addBoundedSet(s, 't1', 2);
  addBoundedSet(s, 't2', 2);
  addBoundedSet(s, 't1', 2);
  addBoundedSet(s, 't3', 2);
  assert.deepEqual([...s], ['t1', 't3']);
});

test('pruneExpiredAndCap evicts expired timestamps before enforcing maxSize', () => {
  const attempts = new Map([
    ['old', 1_000],
    ['fresh1', 5_000],
    ['fresh2', 5_200],
    ['fresh3', 5_400],
  ]);
  pruneExpiredAndCap(attempts, 6_000, 2_000, 2);
  assert.deepEqual([...attempts.keys()], ['fresh2', 'fresh3']);
});

test('setBoundedRecord and setBoundedKey trim oldest keys cleanly including numeric keys with recency set', () => {
  let rec = {};
  const recency = new Set();
  rec = setBoundedRecord(rec, '1', { v: 1 }, 2, recency);
  rec = setBoundedRecord(rec, '2', { v: 2 }, 2, recency);
  rec = setBoundedRecord(rec, '1', { v: 11 }, 2, recency);
  rec = setBoundedRecord(rec, '3', { v: 3 }, 2, recency);
  assert.deepEqual(rec, { '1': { v: 11 }, '3': { v: 3 } });

  const reqs = {};
  const reqOrder = new Set();
  setBoundedKey(reqs, '1', 'r1', 2, reqOrder);
  setBoundedKey(reqs, '2', 'r2', 2, reqOrder);
  setBoundedKey(reqs, '1', 'r1b', 2, reqOrder);
  setBoundedKey(reqs, '3', 'r3', 2, reqOrder);
  assert.deepEqual(reqs, { '1': 'r1b', '3': 'r3' });
});
