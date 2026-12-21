import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  applyMarqueeSelection,
  computeMarqueeRect,
  computeVirtualRowBounds,
  DRAG_THRESHOLD_PX,
  findIntersectingIndices,
  selectAllKeys,
} from './tableSelection.ts';

test('DRAG_THRESHOLD_PX is positive', () => {
  assert.ok(DRAG_THRESHOLD_PX > 0);
});

test('computeMarqueeRect normalizes reverse drags', () => {
  const rect = computeMarqueeRect(120, 200, 40, 80);
  assert.deepEqual(rect, {
    left: 40,
    top: 80,
    right: 120,
    bottom: 200,
    width: 80,
    height: 120,
  });
});

test('findIntersectingIndices matches strictly overlapping rows', () => {
  const bounds = computeVirtualRowBounds(5, 50);
  assert.deepEqual(findIntersectingIndices(bounds, 50, 100), [1]);
  assert.deepEqual(findIntersectingIndices(bounds, 40, 110), [0, 1, 2]);
  assert.deepEqual(findIntersectingIndices(bounds, 250, 300), []);
});

test('applyMarqueeSelection supports replace, add, and toggle modes', () => {
  const key = (i) => `row-${i}`;
  const base = new Set(['row-0', 'row-1']);

  assert.deepEqual(
    [...applyMarqueeSelection(base, [2, 3], key, 'replace')],
    ['row-2', 'row-3'],
  );
  assert.deepEqual(
    [...applyMarqueeSelection(base, [1, 2], key, 'add')],
    ['row-0', 'row-1', 'row-2'],
  );
  assert.deepEqual(
    [...applyMarqueeSelection(base, [1, 2], key, 'toggle')],
    ['row-0', 'row-2'],
  );
});

test('selectAllKeys selects every index', () => {
  const all = selectAllKeys(4, (i) => `k${i}`);
  assert.deepEqual([...all], ['k0', 'k1', 'k2', 'k3']);
});
