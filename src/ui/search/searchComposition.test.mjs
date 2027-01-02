import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { flushSync, untrack } from 'svelte';
import { compile } from 'svelte/compiler';
import * as runtime from 'svelte/internal/client';

// Exercise the route effects without a DOM. The setters stand in for bind:value and composition events.
function searchBox(t, name, field, initialQuery) {
  const file = name === 'TitleBar' ? '../app_shell/TitleBar.svelte' : './SearchPage.svelte';
  const source = readFileSync(new URL(file, import.meta.url), 'utf8').split('</script>')[0];
  const script = source + `
    export function compose(active: boolean) { searchComposing = active; }
    export function input(text: string) { ${field} = text; }
    export function value() { return ${field}; }
  </script>`;
  const code = compile(script, { filename: file, generate: 'client' }).js.code
    .replace(/^import [\s\S]*?;$/gm, '').replace('export default ', '');
  const props = runtime.proxy({ initialQuery });
  const bindings = {
    untrack, isTauriRuntime: () => false, detectHostPlatform: () => 'macos',
    resolveUiLanguage: () => 'en', fetchMoodChips: async () => [],
    router: { matches: () => true, segment: () => encodeURIComponent(props.initialQuery) },
  };
  const create = new Function('$', ...Object.keys(bindings), code + '\nreturn ' + name)(
    runtime, ...Object.values(bindings),
  );
  let box;
  t.after(runtime.effect_root(() => { box = create(null, props); }));
  flushSync();
  return { ...box, navigate: (query) => { props.initialQuery = query; } };
}

for (const [name, field] of [['SearchPage', 'draft'], ['TitleBar', 'searchQuery']]) {
  test(name + ' keeps the committed song name on an unchanged route', (t) => {
    const box = searchBox(t, name, field, 'First');
    assert.equal(box.value(), 'First');
    flushSync(() => box.compose(true));
    flushSync(() => box.input('海の声'));
    flushSync(() => box.compose(false));
    assert.equal(box.value(), '海の声');
  });

  test(name + ' defers navigation during composition and then follows the new query', (t) => {
    const box = searchBox(t, name, field, 'First');
    flushSync(() => box.compose(true));
    flushSync(() => box.input('봄'));
    flushSync(() => box.navigate('New song'));
    assert.equal(box.value(), '봄');
    flushSync(() => box.compose(false));
    assert.equal(box.value(), 'New song');
    flushSync(() => box.navigate('First'));
    assert.equal(box.value(), 'First');
  });
}

test('the first composed query survives on an empty search page', (t) => {
  const box = searchBox(t, 'SearchPage', 'draft', '');
  flushSync(() => box.compose(true));
  flushSync(() => box.input('星晴'));
  flushSync(() => box.compose(false));
  assert.equal(box.value(), '星晴');
});
