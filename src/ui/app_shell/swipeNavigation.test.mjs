import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  canConsumeHorizontalScroll,
  createSwipeNavigator,
  SWIPE_IDLE_RESET_MS,
  SWIPE_LATCH_RESET_MS,
  SWIPE_NAV_THRESHOLD_PX,
} from './swipeNavigation.ts';

function wheel(overrides = {}) {
  return {
    deltaX: 0,
    deltaY: 0,
    deltaMode: 0,
    ctrlKey: false,
    metaKey: false,
    altKey: false,
    shiftKey: false,
    defaultPrevented: false,
    ...overrides,
  };
}

test('two-finger swipe right (negative deltaX) triggers back once past threshold', () => {
  const nav = createSwipeNavigator();
  assert.equal(nav.feed(wheel({ deltaX: -40 }), 0), null);
  assert.equal(nav.feed(wheel({ deltaX: -35 }), 20), null);
  assert.equal(nav.feed(wheel({ deltaX: -(SWIPE_NAV_THRESHOLD_PX - 70) }), 40), 'back');
  // Momentum events in the same gesture must not fire a second back().
  assert.equal(nav.feed(wheel({ deltaX: -60 }), 80), null);
  assert.equal(nav.feed(wheel({ deltaX: -50 }), 140), null);
  // After a quiet gap longer than the latch window, a fresh swipe triggers again.
  assert.equal(nav.feed(wheel({ deltaX: -SWIPE_NAV_THRESHOLD_PX }), 140 + SWIPE_LATCH_RESET_MS + 10), 'back');
});

test('two-finger swipe left (positive deltaX) triggers forward once past threshold', () => {
  const nav = createSwipeNavigator();
  assert.equal(nav.feed(wheel({ deltaX: 50 }), 0), null);
  assert.equal(nav.feed(wheel({ deltaX: 50 }), 25), 'forward');
  assert.equal(nav.feed(wheel({ deltaX: 80 }), 60), null);
});

test('vertical, diagonal, modified, prevented, and coarse wheel events never trigger navigation', () => {
  const nav = createSwipeNavigator();
  assert.equal(nav.feed(wheel({ deltaX: -120, deltaY: 100 }), 0), null);
  assert.equal(nav.feed(wheel({ deltaX: -120, ctrlKey: true }), 20), null);
  assert.equal(nav.feed(wheel({ deltaX: -120, metaKey: true }), 40), null);
  assert.equal(nav.feed(wheel({ deltaX: -120, altKey: true }), 60), null);
  assert.equal(nav.feed(wheel({ deltaX: -120, shiftKey: true }), 80), null);
  assert.equal(nav.feed(wheel({ deltaX: -120, defaultPrevented: true }), 100), null);
  assert.equal(nav.feed(wheel({ deltaX: -120, deltaMode: 1 }), 120), null);
  assert.equal(nav.feed(wheel({ deltaY: 80 }), 140), null);
});

test('idle pause and direction reversal reset accumulated delta', () => {
  const nav = createSwipeNavigator();
  assert.equal(nav.feed(wheel({ deltaX: -70 }), 0), null);
  // Gap clears partial swipe so a small nudge later does not trigger back.
  assert.equal(nav.feed(wheel({ deltaX: -40 }), SWIPE_IDLE_RESET_MS + 50), null);
  // Reversing sign discards previous direction.
  assert.equal(nav.feed(wheel({ deltaX: 60 }), SWIPE_IDLE_RESET_MS + 70), null);
  assert.equal(nav.feed(wheel({ deltaX: 40 }), SWIPE_IDLE_RESET_MS + 90), 'forward');
});

test('dominant vertical event mid-gesture resets horizontal progress', () => {
  const nav = createSwipeNavigator();
  assert.equal(nav.feed(wheel({ deltaX: -70 }), 0), null);
  assert.equal(nav.feed(wheel({ deltaX: -5, deltaY: 40 }), 20), null);
  assert.equal(nav.feed(wheel({ deltaX: -40 }), 40), null);
});

test('canConsumeHorizontalScroll blocks swipes inside scrollable shelves that can move', () => {
  const shelf = {
    scrollWidth: 800,
    clientWidth: 400,
    scrollLeft: 120,
    overflowX: 'auto',
    overscrollBehaviorX: 'auto',
  };
  assert.equal(canConsumeHorizontalScroll([shelf], -20), true);
  assert.equal(canConsumeHorizontalScroll([shelf], 20), true);

  // At left edge: swiping right (deltaX < 0) cannot scroll further left, so back is allowed.
  const atStart = { ...shelf, scrollLeft: 0 };
  assert.equal(canConsumeHorizontalScroll([atStart], -20), false);
  assert.equal(canConsumeHorizontalScroll([atStart], 20), true);

  // At right edge: swiping left (deltaX > 0) cannot scroll further right, so forward is allowed.
  const atEnd = { ...shelf, scrollLeft: 400 };
  assert.equal(canConsumeHorizontalScroll([atEnd], 20), false);
  assert.equal(canConsumeHorizontalScroll([atEnd], -20), true);

  // Contained overscroll blocks swipe navigation even at the edge.
  const contained = { ...atStart, overscrollBehaviorX: 'contain' };
  assert.equal(canConsumeHorizontalScroll([contained], -20), true);

  // Non-scrollable container never consumes the swipe.
  const nonScrollable = { ...shelf, scrollWidth: 400, overflowX: 'hidden' };
  assert.equal(canConsumeHorizontalScroll([nonScrollable], -20), false);
});
