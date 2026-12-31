export type SwipeDirection = 'back' | 'forward';
export type SwipeAction = SwipeDirection | 'previous' | 'next' | 'none';

export interface SwipeWheelEventLike {
  deltaX: number;
  deltaY: number;
  deltaMode: number;
  ctrlKey: boolean;
  metaKey: boolean;
  altKey: boolean;
  shiftKey: boolean;
  defaultPrevented: boolean;
}

export interface HorizontalScrollBox {
  scrollWidth: number;
  clientWidth: number;
  scrollLeft: number;
  overflowX: string;
  overscrollBehaviorX: string;
}

export const SWIPE_NAV_THRESHOLD_PX = 90;
export const SWIPE_IDLE_RESET_MS = 220;
export const SWIPE_LATCH_RESET_MS = 320;
const HORIZONTAL_DOMINANCE_RATIO = 1.5;
const SCROLL_EPSILON_PX = 1;

/**
 * Returns true if any ancestor along the wheel event path can still consume
 * horizontal scrolling in the direction of `deltaX`, or traps overscroll.
 */
export function canConsumeHorizontalScroll(
  ancestors: readonly HorizontalScrollBox[],
  deltaX: number,
): boolean {
  if (deltaX === 0) return false;
  for (const el of ancestors) {
    if (el.overflowX !== 'auto' && el.overflowX !== 'scroll' && el.overflowX !== 'overlay') {
      continue;
    }
    const maxScroll = el.scrollWidth - el.clientWidth;
    if (maxScroll <= SCROLL_EPSILON_PX) continue;
    if (el.overscrollBehaviorX === 'contain' || el.overscrollBehaviorX === 'none') {
      return true;
    }
    if (deltaX < 0 && el.scrollLeft > SCROLL_EPSILON_PX) return true;
    if (deltaX > 0 && el.scrollLeft < maxScroll - SCROLL_EPSILON_PX) return true;
  }
  return false;
}

/**
 * Accumulates pixel-mode horizontal trackpad wheel deltas into single-shot
 * back/forward navigation triggers, ignoring momentum tails after firing.
 */
export function createSwipeNavigator() {
  let accumX = 0;
  let lastEventMs = -Infinity;
  let latched = false;

  const reset = () => {
    accumX = 0;
    latched = false;
  };

  const feed = (e: SwipeWheelEventLike, nowMs: number): SwipeDirection | null => {
    if (e.defaultPrevented || e.ctrlKey || e.metaKey || e.altKey || e.shiftKey) {
      reset();
      return null;
    }
    if (e.deltaMode !== 0) {
      reset();
      return null;
    }

    const gap = nowMs - lastEventMs;
    lastEventMs = nowMs;

    if (latched) {
      if (gap > SWIPE_LATCH_RESET_MS) {
        reset();
      } else {
        return null;
      }
    } else if (gap > SWIPE_IDLE_RESET_MS) {
      accumX = 0;
    }

    const absX = Math.abs(e.deltaX);
    const absY = Math.abs(e.deltaY);
    if (absX === 0 || absX <= absY * HORIZONTAL_DOMINANCE_RATIO) {
      if (absY > absX) accumX = 0;
      return null;
    }

    if (accumX !== 0 && Math.sign(e.deltaX) !== Math.sign(accumX)) {
      accumX = 0;
    }
    accumX += e.deltaX;

    if (Math.abs(accumX) >= SWIPE_NAV_THRESHOLD_PX) {
      const direction: SwipeDirection = accumX < 0 ? 'back' : 'forward';
      accumX = 0;
      latched = true;
      return direction;
    }
    return null;
  };

  return { feed, reset };
}
