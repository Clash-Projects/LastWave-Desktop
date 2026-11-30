// Native Linux layout regression: requires Python GI, GTK 3, WebKit2 4.1,
// and a graphical display (or run under xvfb-run).
import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { createServer } from 'vite';

const root = fileURLToPath(new URL('../', import.meta.url));
const fixture = `<!doctype html><html><head><title>Loading layout test</title></head>
<body><script type="module">
import { mount, tick } from 'svelte';
import Modal from '/src/ui/settings/PluginDetailModal.svelte';
import { pluginManager } from '/src/lib/plugins/pluginManager.svelte.ts';
import '/src/app.css';
try {
  const params = new URLSearchParams(location.search);
  const long = params.get('content') === 'long';
  const type = params.get('type') || 'theme';
  document.documentElement.style.zoom = params.get('zoom') || '1';
  if (params.has('sharp')) {
    // Monolith's top-layer dialog overrides, isolated from remote assets.
    const style = document.createElement('style');
    style.textContent = 'body > dialog { border-radius: 0 !important; background: #080808 !important; border: 1px solid #262626 !important; font-family: monospace !important; box-shadow: none !important; backdrop-filter: none !important; } body > dialog * { border-radius: 0 !important; font-family: monospace; }';
    document.head.append(style);
  }
  const manifest = {
    id: 'layout-test', name: 'Layout test', type, version: '1.0.0', apiVersion: 1,
    description: 'Plugin details must retain a readable content area.',
    author: 'Test', entry: type === 'widget' ? 'widget.js' : 'theme.css',
    ...(params.has('gallery') ? { source: 'official', path: 'test', previews: ['preview.png'] } : {}),
  };
  const record = { manifest, enabled: false, builtin: false };
  const readme = '# Plugin README\\n\\n**Formatted** text and \\u0060inline code\\u0060.\\n\\n' +
    (long ? Array.from({length: 60}, (_, i) => '## Section ' + i + '\\n\\n| Token | Value |\\n| --- | --- |\\n| Accent | Blue |\\n\\n').join('') : 'A short README.');
  pluginManager.detailsCache = { 'layout-test@1.0.0': { manifest, readme, loading: false } };
  mount(Modal, { target: document.body, props: { selection: { kind: 'installed', record }, onClose() {} } });
  await tick();
  await new Promise(requestAnimationFrame);
  await new Promise(requestAnimationFrame);
  const dialog = document.querySelector('dialog[open]');
  const header = dialog?.firstElementChild;
  const body = dialog?.querySelector('.lw-scroll');
  if (!dialog || !header || !body) throw new Error('Detail dialog did not open');
  const before = header.getBoundingClientRect();
  body.scrollTop = body.scrollHeight;
  const after = header.getBoundingClientRect();
  const result = {
    open: dialog.open, viewport: innerHeight,
    height: dialog.getBoundingClientRect().height,
    bodyHeight: body.getBoundingClientRect().height,
    clientHeight: body.clientHeight, scrollHeight: body.scrollHeight,
    scrollTop: body.scrollTop, headerHeight: after.height,
    headerMoved: Math.abs(after.top - before.top),
    readme: !!body.querySelector('.plugin-readme h1'),
    flexBasis: getComputedStyle(body).flexBasis,
  };
  document.title = 'layout-result:' + JSON.stringify(result);
} catch (error) {
  document.title = 'layout-result:' + JSON.stringify({error: String(error)});
}
</script></body></html>`;

const server = await createServer({
  root,
  server: { host: '127.0.0.1', port: 0, open: false },
  plugins: [{
    name: 'plugin-dialog-layout-fixture',
    configureServer(server) {
      server.middlewares.use('/__plugin-dialog-layout', async (req, res, next) => {
        try {
          res.setHeader('Content-Type', 'text/html');
          res.end(await server.transformIndexHtml(req.originalUrl, fixture));
        } catch (error) { next(error); }
      });
    },
  }],
});
try {
  await server.listen();
  const { port } = server.httpServer.address();
  const child = spawn('python3', [fileURLToPath(new URL('./test-plugin-dialog-layout.py', import.meta.url)),
    'http://127.0.0.1:' + port + '/__plugin-dialog-layout'], { stdio: 'inherit' });
  process.exitCode = await new Promise((resolve) => {
    child.on('error', (error) => { console.error(error); resolve(1); });
    child.on('exit', (code) => resolve(code ?? 1));
  });
} finally {
  await server.close();
}
