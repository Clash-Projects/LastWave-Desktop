import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import { test } from 'node:test';
import { runInNewContext } from 'node:vm';

const source = stripTypeScriptTypes(readFileSync(new URL('./smoothScroll.ts', import.meta.url), 'utf8'))
  .replace('export function waveSmoothScroll', 'function waveSmoothScroll');

function scroller(options = {}, dpr = 1) {
  const frames = new Map();
  const events = new Map();
  const attributes = new Set();
  let frameId = 0;
  let now = 0;
  let offset = 0;
  const node = {
    scrollLeft: 0, scrollHeight: 2000, clientHeight: 400, scrollWidth: 2000, clientWidth: 400,
    get scrollTop() { return offset; },
    set scrollTop(value) { offset = Math.round(Math.max(0, Math.min(1600, value)) * dpr) / dpr; },
    classList: { contains: () => false },
    toggleAttribute(name, value) { if (value) attributes.add(name); else attributes.delete(name); },
    removeAttribute(name) { attributes.delete(name); },
    addEventListener(name, callback) { events.set(name, callback); },
    removeEventListener(name) { events.delete(name); },
    scrollBy({ top = 0, left = 0 }) { this.scrollTop += top; this.scrollLeft += left; },
  };
  const action = runInNewContext(source + '\nwaveSmoothScroll', {
    document: { documentElement: { hasAttribute: () => false } },
    window: { devicePixelRatio: dpr, matchMedia: () => ({ matches: false }),
      addEventListener() {}, removeEventListener() {}, clearTimeout() {} },
    requestAnimationFrame(callback) { frames.set(++frameId, callback); return frameId; },
    cancelAnimationFrame(id) { frames.delete(id); },
  })(node, options);
  return {
    node, action, frames,
    wheel(deltaY) {
      events.get('wheel')({ cancelable: true, defaultPrevented: false, deltaX: 0, deltaY,
        deltaMode: 0, preventDefault() {} });
    },
    frame() {
      const callbacks = [...frames.values()];
      frames.clear();
      now += 16;
      callbacks.forEach((callback) => callback(now));
    },
  };
}

test('external scroll changes cancel the old glide instead of pulling back', () => {
  for (const position of [1, 600]) {
    const scroll = scroller();
    scroll.wheel(120);
    scroll.node.scrollTop = position;
    scroll.frame();
    assert.equal(scroll.node.scrollTop, position);
    assert.equal(scroll.frames.size, 0);
    scroll.action.destroy();
  }
});

test('fine native wheel input cancels a running notched-wheel glide', () => {
  const scroll = scroller();
  scroll.wheel(120);
  scroll.frame();
  scroll.wheel(1.25);
  assert.equal(scroll.frames.size, 0);
  scroll.action.destroy();
});

test('a new wheel gesture starts from an externally changed position', () => {
  const scroll = scroller();
  scroll.wheel(120);
  scroll.node.scrollTop = 600;
  scroll.wheel(120);
  for (let i = 0; i < 100 && scroll.frames.size; i++) scroll.frame();
  assert.equal(scroll.node.scrollTop, 720);
  scroll.action.destroy();
});

test('route changes cancel a glide even before its first frame', () => {
  const scroll = scroller({ resetKey: '/home' });
  scroll.wheel(120);
  scroll.action.update({ resetKey: '/now-playing' });
  scroll.frame();
  assert.equal(scroll.node.scrollTop, 0);
  assert.equal(scroll.frames.size, 0);
  scroll.action.destroy();
});

test('uninterrupted glides accumulate wheel steps and settle at fractional DPI', () => {
  for (const dpr of [1, 1.25, 1.5, 2]) {
    const scroll = scroller({}, dpr);
    scroll.wheel(120);
    scroll.frame();
    scroll.wheel(120);
    for (let i = 0; i < 100 && scroll.frames.size; i++) scroll.frame();
    assert.equal(scroll.node.scrollTop, 240);
    assert.equal(scroll.frames.size, 0);
    scroll.action.destroy();
  }
});

test('destroy cancels pending animation frames', () => {
  const scroll = scroller();
  scroll.wheel(120);
  scroll.action.destroy();
  assert.equal(scroll.frames.size, 0);
});

test('nested scrollable element with overscroll-behavior contain prevents outer glide', () => {
  const frames = new Map();
  const events = new Map();
  let frameId = 0;
  let prevented = false;
  const node = {
    scrollLeft: 0, scrollHeight: 2000, clientHeight: 400, scrollWidth: 2000, clientWidth: 400,
    scrollTop: 0,
    classList: { contains: () => false },
    toggleAttribute() {},
    removeAttribute() {},
    addEventListener(name, callback) { events.set(name, callback); },
    removeEventListener(name) { events.delete(name); },
    scrollBy() {},
  };
  const nestedMenu = {
    scrollTop: 0, scrollHeight: 520, clientHeight: 380, scrollLeft: 0, scrollWidth: 220, clientWidth: 220,
  };
  const action = runInNewContext(source + '\nwaveSmoothScroll', {
    Element: Object,
    document: { documentElement: { hasAttribute: () => false } },
    window: { devicePixelRatio: 1, matchMedia: () => ({ matches: false }),
      addEventListener() {}, removeEventListener() {}, clearTimeout() {} },
    getComputedStyle: (el) => el === nestedMenu
      ? { overflowY: 'auto', overflowX: 'visible', overscrollBehaviorY: 'contain', overscrollBehaviorX: 'auto' }
      : { overflowY: 'visible', overflowX: 'visible', overscrollBehaviorY: 'auto', overscrollBehaviorX: 'auto' },
    requestAnimationFrame(callback) { frames.set(++frameId, callback); return frameId; },
    cancelAnimationFrame(id) { frames.delete(id); },
  })(node, {});
  events.get('wheel')({
    cancelable: true, defaultPrevented: false, deltaX: 0, deltaY: 120, deltaMode: 0,
    composedPath: () => [nestedMenu, node],
    preventDefault() { prevented = true; },
  });
  assert.equal(prevented, false);
  assert.equal(frames.size, 0);
  action.destroy();
});
