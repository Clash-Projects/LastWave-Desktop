import assert from 'node:assert/strict';
import { test } from 'node:test';
import { snapSpacingStep, wholePixelStep } from './pixelGrid.ts';

test('whole-number scaling keeps the stock step', () => {
  assert.equal(snapSpacingStep(3.25, 1), null);
  assert.equal(snapSpacingStep(3.25, 2), null);
});

test('fractional scaling lands every whole step on device pixels', () => {
  for (const s of [1.25, 1.5, 1.75, 1.5 * 1.1, 0.9 * 1.5]) {
    const step = snapSpacingStep(3.25, s);
    for (let n = 1; n <= 40; n++) {
      const device = step * n * s;
      assert.ok(Math.abs(device - Math.round(device)) < 1e-6, `scale ${s} x${n} -> ${device}`);
    }
    assert.ok(Math.abs(step - 3.25) <= 0.5 / s + 1e-9, `scale ${s} step ${step} stays close to 3.25`);
  }
});

test('wholePixelStep is the smallest CSS px step on whole device pixels', () => {
  assert.equal(wholePixelStep(1), 1);
  assert.equal(wholePixelStep(1.5), 2);
  assert.equal(wholePixelStep(1.25), 4);
  assert.equal(wholePixelStep(1.75), 4);
  assert.equal(wholePixelStep(2), 1);
});

test('standard Windows DPI factors leave the 4px Tailwind spacing baseline intact', () => {
  for (const s of [1, 1.25, 1.5, 1.75, 2]) {
    assert.equal(snapSpacingStep(4, s), null);
  }
  for (const s of [1.5 * 1.1, 0.9 * 1.5, 1.25 * 1.1]) {
    const step = snapSpacingStep(4, s);
    assert.ok(step !== null);
    for (let n = 1; n <= 40; n++) {
      const device = step * n * s;
      assert.ok(Math.abs(device - Math.round(device)) < 1e-6, `scale ${s} x${n} -> ${device}`);
    }
  }
});
