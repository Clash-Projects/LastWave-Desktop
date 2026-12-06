import { mount } from 'svelte';
import { ipcInvoke, isTauriRuntime } from '$src/lib/ipc';
import './app.css';
import App from './App.svelte';
import { startPixelGrid } from '$src/ui/theme/pixelGrid';
import { startJumpLogger } from '$src/lib/jumpLogger';
import { renderGovernor } from '$src/app/renderGovernor.svelte';

renderGovernor.start();

function installFrontendCrashReporting() {
  if (!isTauriRuntime() || typeof window === 'undefined') return;
  let reporting = false;
  let lastLine = '';
  let lastAt = 0;

  const sendLine = (line: string) => {
    if (reporting) return;
    const now = Date.now();
    const compact = line.slice(0, 1200).replace(/\r?\n/g, ' | ');
    if (compact === lastLine && now - lastAt < 2000) return;
    lastLine = compact;
    lastAt = now;
    reporting = true;
    void ipcInvoke('diagnostics_log_info', { line: compact }).finally(() => {
      reporting = false;
    });
  };

  window.addEventListener('error', (event) => {
    const err = event.error as Error | undefined;
    const stack = err?.stack || `${event.filename || '?'}:${event.lineno || 0}:${event.colno || 0}`;
    sendLine(`ERROR FRONTEND_CRASH: ${event.message || err?.message || 'Uncaught error'} :: ${stack}`);
  });

  window.addEventListener('unhandledrejection', (event) => {
    const reason = event.reason;
    const msg =
      reason instanceof Error
        ? `${reason.message} :: ${reason.stack || ''}`
        : typeof reason === 'string'
          ? reason
          : JSON.stringify(reason);
    sendLine(`ERROR FRONTEND_REJECTION: ${msg || 'Unhandled rejection'}`);
  });

  const origError = console.error.bind(console);
  console.error = (...args: unknown[]) => {
    origError(...args);
    try {
      const text = args
        .map((a) => (a instanceof Error ? `${a.message} :: ${a.stack || ''}` : String(a)))
        .join(' ');
      if (text) sendLine(`ERROR FRONTEND_CONSOLE: ${text}`);
    } catch {
      // Never break caller console.error
    }
  };
}

installFrontendCrashReporting();
startJumpLogger();
startPixelGrid();

mount(App, {
  target: document.getElementById('app')!,
});
