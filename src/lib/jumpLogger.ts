import { ipcInvoke, isTauriRuntime } from '$src/lib/ipc';

/**
 * Records everything that can really move the page into the session log ("jump ..." lines):
 * layout shifts (with the element and how far it moved), window size / display-scaling changes,
 * and visual-viewport zoom or offset. When the user sees a 1-2px jump and nothing was logged at
 * that moment, the page never moved and the shift happened in compositing, not layout.
 * Capped at 60 lines a minute.
 */
export function startJumpLogger() {
  if (!isTauriRuntime() || typeof window === 'undefined') return;

  let budget = 60;
  setInterval(() => (budget = 60), 60_000);
  const log = (line: string) => {
    if (budget-- <= 0) return;
    void ipcInvoke('diagnostics_log_info', { line: `jump ${line}` }).catch(() => {});
  };
  const round = (v: number) => Math.round(v * 1000) / 1000;
  const describe = (node: Node | null | undefined): string => {
    if (!(node instanceof Element)) return node ? node.nodeName.toLowerCase() : '?';
    const lw = node.closest('[data-lw]')?.getAttribute('data-lw');
    const cls = typeof node.className === 'string' ? node.className.split(/\s+/).slice(0, 2).join('.') : '';
    return `${node.tagName.toLowerCase()}${cls ? `.${cls}` : ''}${lw ? `@${lw}` : ''}`;
  };

  interface ShiftSource {
    node?: Node | null;
    previousRect: DOMRectReadOnly;
    currentRect: DOMRectReadOnly;
  }
  interface LayoutShift extends PerformanceEntry {
    value: number;
    hadRecentInput: boolean;
    sources?: ShiftSource[];
  }

  try {
    new PerformanceObserver((list) => {
      for (const entry of list.getEntries() as LayoutShift[]) {
        if (entry.value < 0.0001) continue;
        const sources = (entry.sources ?? [])
          .slice(0, 3)
          .map(
            (s) =>
              `${describe(s.node)} (${round(s.previousRect.x)},${round(s.previousRect.y)})->(${round(s.currentRect.x)},${round(s.currentRect.y)})`
          )
          .join('; ');
        log(`layout-shift value=${entry.value.toFixed(4)} input=${entry.hadRecentInput} ${sources}`);
      }
    }).observe({ type: 'layout-shift', buffered: false });
  } catch {
    // layout-shift entries unsupported: the other signals still log.
  }

  let w = innerWidth;
  let h = innerHeight;
  let dpr = devicePixelRatio;
  addEventListener('resize', () => {
    if (innerWidth === w && innerHeight === h && devicePixelRatio === dpr) return;
    log(`window ${w}x${h}@${dpr} -> ${innerWidth}x${innerHeight}@${devicePixelRatio}`);
    w = innerWidth;
    h = innerHeight;
    dpr = devicePixelRatio;
  });

  const vv = window.visualViewport;
  if (vv) {
    let last = '';
    const onViewport = () => {
      const state = `offset=${round(vv.offsetLeft)},${round(vv.offsetTop)} scale=${round(vv.scale)}`;
      if (state === last) return;
      last = state;
      log(`visual-viewport ${state}`);
    };
    vv.addEventListener('resize', onViewport);
    vv.addEventListener('scroll', onViewport);
  }

  log(`logger started ${w}x${h}@${dpr}`);
}
