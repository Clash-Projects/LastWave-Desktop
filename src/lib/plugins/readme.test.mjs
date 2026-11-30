import assert from 'node:assert/strict';
import { test } from 'node:test';
import { renderPluginReadme } from './readme.ts';

test('renders headings, emphasis, inline code, lists and fenced code', () => {
  const html = renderPluginReadme([
    '# Theme README', '', '**Bold** and *italic* with `theme.css`.', '',
    '1. Install', '2. Enable', '', '- One', '  - Nested', '',
    '> A quote', '', '```js', 'const html = "<div>";', '```',
  ].join('\n'));
  for (const tag of ['h1', 'strong', 'em', 'code', 'ol', 'ul', 'blockquote', 'pre']) {
    assert.match(html, new RegExp(`<${tag}[ >]`));
  }
  assert.match(html, /&lt;div&gt;/);
});

test('renders README tables with header cells and alignment', () => {
  const html = renderPluginReadme('| Token | Value |\n| --- | ---: |\n| Accent | `#fff` |');
  assert.match(html, /<table>/);
  assert.match(html, /<th>Token<\/th>/);
  assert.match(html, /<td style="text-align:right"><code>#fff<\/code><\/td>/);
});

test('links open separately and images remain normal Markdown images', () => {
  const html = renderPluginReadme('[Docs](https://example.com)\n\n![Preview](https://example.com/image.png)');
  assert.match(html, /href="https:\/\/example.com" target="_blank" rel="noopener noreferrer"/);
  assert.match(html, /<img src="https:\/\/example.com\/image.png" alt="Preview">/);
});

test('escapes third-party HTML and blocks executable link and image URLs', () => {
  const html = renderPluginReadme([
    '<script>alert(1)</script>', '<img src=x onerror=alert(1)>',
    '[run](javascript:alert%281%29)', '[run](vbscript:msgbox%281%29)',
    '[file](file:///etc/passwd)', '![bad](data:image/svg+xml;base64,AAAA)',
  ].join('\n\n'));
  assert.doesNotMatch(html, /<script|<img|<a\s/i);
  assert.match(html, /&lt;script&gt;/);
  assert.match(html, /&lt;img/);
});

test('handles empty and incomplete Markdown', () => {
  assert.equal(renderPluginReadme(''), '');
  assert.match(renderPluginReadme('```\n**unfinished'), /<pre><code>\*\*unfinished/);
});
