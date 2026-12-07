// Temporary, bounded Linux CEF diagnostics. Never record keys or field contents.
(() => {
  if (window.__lastwaveInputTrace) return;
  window.__lastwaveInputTrace = true;
  const controller = new AbortController();
  let remaining = 40;
  const describe = (node) => {
    if (!(node instanceof HTMLElement)) return 'none';
    return `${node.tagName.toLowerCase()}:${node.isContentEditable ? 'editable' : 'plain'}`;
  };
  const record = (event) => {
    if (remaining-- <= 0) {
      controller.abort();
      return;
    }
    const target = describe(event.target);
    // Observe cancellation after the app's handlers have run.
    queueMicrotask(() => {
      const line = `cef-input ${JSON.stringify({
        event: event.type,
        target,
        active: describe(document.activeElement),
        focused: document.hasFocus(),
        prevented: event.defaultPrevented,
        composing: Boolean(event.isComposing),
        ctrl: Boolean(event.ctrlKey),
        alt: Boolean(event.altKey),
        meta: Boolean(event.metaKey),
      })}`;
      window.__TAURI_INTERNALS__?.invoke('diagnostics_log_info', { line }).catch(() => {});
    });
  };
  for (const type of ['focusin', 'keydown', 'keypress', 'beforeinput', 'input', 'paste']) {
    window.addEventListener(type, record, { capture: true, signal: controller.signal });
  }
  setTimeout(() => controller.abort(), 120_000);
})();
