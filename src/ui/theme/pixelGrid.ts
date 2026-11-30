// Snap Tailwind's spacing step to whole device pixels.
//
// The step is 0.25rem = 3.25px (13px root font). At fractional scaling (Windows 125%/150%/175%,
// or a non-1 UI scale) that puts nearly every edge between two device pixels, and the GPU
// rounds those edges differently from frame to frame, so panes shake 1-2px. Rounding the step
// to the device grid keeps the look (3.25px -> 3.333px at 150%) and puts edges on real pixels.
// At whole-number scaling the step is left alone.

export function snapSpacingStep(baseStepPx: number, deviceScale: number): number | null {
  if (Number.isInteger(deviceScale)) return null;
  const devicePx = Math.max(1, Math.round(baseStepPx * deviceScale));
  return devicePx / deviceScale;
}

export function startPixelGrid(root: HTMLElement = document.documentElement) {
  const apply = () => {
    const zoom = parseFloat(root.style.getPropertyValue('--lw-ui-scale')) || 1;
    const base = (parseFloat(getComputedStyle(root).fontSize) || 13) / 4;
    const step = snapSpacingStep(base, Math.round(window.devicePixelRatio * zoom * 1000) / 1000);
    const next = step === null ? '' : `${step}px`;
    // Only write on change: the style attribute is also what we observe.
    if (root.style.getPropertyValue('--spacing') !== next) {
      if (next) root.style.setProperty('--spacing', next);
      else root.style.removeProperty('--spacing');
    }
  };

  // Windows scaling changes (moving to another monitor) fire a resolution media query change.
  const watchDpr = () => {
    const mq = window.matchMedia(`(resolution: ${window.devicePixelRatio}dppx)`);
    mq.addEventListener('change', () => { apply(); watchDpr(); }, { once: true });
  };

  // UI scale is written as --lw-ui-scale on <html>'s style attribute.
  new MutationObserver(apply).observe(root, { attributes: true, attributeFilter: ['style'] });
  watchDpr();
  apply();
}
