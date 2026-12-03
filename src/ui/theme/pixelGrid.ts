// Snap Tailwind's spacing step to whole device pixels when custom scaling creates a fractional step.
//
// app.css pins --spacing to 4px, which already lands on exact device pixels at 100%, 125% (5px),
// 150% (6px), and 175% (7px). Only adjust --spacing when a fractional zoom * DPR combination
// leaves the step off the device grid, reading the stylesheet baseline without overwriting it
// with the old 3.25px (0.25rem) fallback.

export function snapSpacingStep(baseStepPx: number, deviceScale: number): number | null {
  if (
    !Number.isFinite(baseStepPx) ||
    baseStepPx <= 0 ||
    !Number.isFinite(deviceScale) ||
    deviceScale <= 0 ||
    Number.isInteger(deviceScale)
  ) {
    return null;
  }
  const exactDevicePx = baseStepPx * deviceScale;
  const devicePx = Math.max(1, Math.round(exactDevicePx));
  if (Math.abs(exactDevicePx - devicePx) < 1e-6) return null;
  return devicePx / deviceScale;
}

/**
 * Smallest whole number of CSS px that is also a whole number of device px (2 at 150%, 4 at 125%).
 * Percentage sizes rounded to it with CSS round() stop landing on half device pixels.
 */
export function wholePixelStep(deviceScale: number): number {
  for (let n = 1; n <= 8; n++) {
    if (Math.abs(n * deviceScale - Math.round(n * deviceScale)) < 0.01) return n;
  }
  return 1;
}

export function startPixelGrid(root: HTMLElement = document.documentElement) {
  let baseSpacing: number | null = null;
  let ownsOverride = false;

  const apply = () => {
    const zoom = parseFloat(root.style.getPropertyValue('--lw-ui-scale')) || 1;
    if (!ownsOverride || baseSpacing === null) {
      baseSpacing = parseFloat(getComputedStyle(root).getPropertyValue('--spacing')) || 4;
    }
    const scale = Math.round(window.devicePixelRatio * zoom * 1000) / 1000;
    const step = snapSpacingStep(baseSpacing, scale);
    const pxStep = `${wholePixelStep(scale)}px`;
    if (root.style.getPropertyValue('--lw-px-step') !== pxStep) root.style.setProperty('--lw-px-step', pxStep);
    const next = step === null ? '' : `${step}px`;
    // Only write on change: the style attribute is also what we observe.
    if (root.style.getPropertyValue('--spacing') !== next) {
      ownsOverride = Boolean(next);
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
