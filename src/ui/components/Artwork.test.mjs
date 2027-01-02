import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { flushSync } from 'svelte';
import { compile, parse } from 'svelte/compiler';
import * as runtime from 'svelte/internal/client';
import * as urls from '../../lib/artworkUrl.ts';

// Run the component's effects and root binding without a browser or Tauri.
const source = readFileSync(new URL('./Artwork.svelte', import.meta.url), 'utf8');
const { instance, fragment } = parse(source, { modern: true });
const root = fragment.nodes.find((node) => node.type === 'RegularElement');
const binding = root.attributes.find((attr) => attr.type === 'BindDirective' && attr.name === 'this');
const scripts = source.slice(0, instance.end);
const div = binding ? '<div ' + source.slice(binding.start, binding.end) + '></div>' : '<div></div>';
const js = compile(scripts + div, { filename: 'Artwork.svelte', generate: 'client' }).js.code
  .replace(/^import [^;]+;$/gm, '')
  .replace('export default function', 'return function');

function setup({ observer = true } = {}) {
  const requests = [];
  const images = [];
  const observed = new Map();
  class Observer {
    constructor(callback) { this.callback = callback; }
    observe(node) { observed.set(node, this.callback); }
    unobserve(node) { observed.delete(node); }
  }
  class Image {
    constructor() { images.push(this); }
    removeAttribute(name) { delete this[name]; }
  }
  const bindings = {
    ...urls, Image, IntersectionObserver: observer ? Observer : undefined,
    isTauriRuntime: () => true,
    ipcInvoke: (command, args) => new Promise((resolve) => requests.push({ command, args, resolve })),
  };
  const Artwork = new Function('$', ...Object.keys(bindings), js)(
    { ...runtime, from_html: () => () => ({}), append() {} }, ...Object.values(bindings),
  );
  function mount(props) {
    const destroy = runtime.effect_root(() => Artwork(null, props));
    flushSync();
    return destroy;
  }
  function intersect(target, isIntersecting) {
    observed.get(target)?.([{ target, isIntersecting }]);
    flushSync();
  }
  return { mount, intersect, observed, requests, images };
}

test('only visible tiles request upgraded artwork, including tiles without a base image', (t) => {
  const { mount, observed, intersect, requests } = setup();
  t.after(mount({ label: 'First', src: 'https://i.ytimg.com/vi/abcdefghijk/hqdefault.jpg' }));
  t.after(mount({ label: 'Second', kind: 'album', artist: 'Artist' }));
  assert.equal(requests.length, 0);
  const [first, second] = observed.keys();
  intersect(first, false);
  intersect(second, true);
  assert.deepEqual(requests.map(({ command, args }) => [command, args]), [
    ['artwork_resolve_album', { album: 'Second', artist: 'Artist' }],
  ]);
  intersect(second, true);
  intersect(first, true);
  assert.equal(requests.length, 2);
  assert.equal(requests[1].args.title, 'First');
  assert.equal(observed.size, 0);
});

test('removing an offscreen tile cancels its pending lookup', () => {
  const { mount, observed, intersect, requests } = setup();
  const destroy = mount({ label: 'Gone' });
  const [tile] = observed.keys();
  destroy();
  intersect(tile, true);
  assert.equal(observed.size, 0);
  assert.equal(requests.length, 0);
});

test('a late lookup cannot start an image download after unmount', async () => {
  const { mount, requests, images } = setup();
  const destroy = mount({ label: 'Cover', highResolution: true });
  assert.equal(requests.length, 1);
  destroy();
  requests[0].resolve({ artworkUrl: 'https://example.org/cover.jpg' });
  await Promise.resolve();
  assert.equal(images.length, 0);
});

test('unmount stops the active preload and prevents a full-size fallback download', async () => {
  const { mount, requests, images } = setup({ observer: false });
  const destroy = mount({ label: 'Cover', size: 38 });
  assert.equal(requests.length, 1);
  requests[0].resolve({ artworkUrl: 'https://a.mzstatic.com/1000x1000bb.jpg' });
  await Promise.resolve();
  assert.equal(images[0].src, 'https://a.mzstatic.com/96x96bb.jpg');
  destroy();
  images[0].onerror?.();
  assert.equal(images[0].src, undefined);
  assert.equal(images.length, 1);
});

test('reusing a tile discards late results and still retries the new cover at its original size', async (t) => {
  const { mount, observed, intersect, requests, images } = setup();
  const props = runtime.proxy({ label: 'Old', size: 38 });
  t.after(mount(props));
  const [tile] = observed.keys();
  intersect(tile, true);
  flushSync(() => { props.label = 'New'; });
  requests[0].resolve({ artworkUrl: 'https://example.org/old.jpg' });
  await Promise.resolve();
  assert.equal(images.length, 0);
  assert.equal(requests.length, 1);
  intersect(tile, true);
  assert.equal(requests[1].args.title, 'New');
  requests[1].resolve({ artworkUrl: 'https://a.mzstatic.com/600x600bb.jpg' });
  await Promise.resolve();
  assert.equal(images[0].src, 'https://a.mzstatic.com/96x96bb.jpg');
  images[0].onerror();
  assert.equal(images.at(-1).src, 'https://a.mzstatic.com/600x600bb.jpg');
});
