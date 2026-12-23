export const DRAG_THRESHOLD_PX = 6;

export interface MarqueeRect {
  left: number;
  top: number;
  right: number;
  bottom: number;
  width: number;
  height: number;
}

export interface RowVerticalBound {
  index: number;
  top: number;
  bottom: number;
}

export type MarqueeSelectionMode = 'replace' | 'add' | 'toggle';

export function computeMarqueeRect(
  anchorX: number,
  anchorY: number,
  currentX: number,
  currentY: number,
): MarqueeRect {
  const left = Math.min(anchorX, currentX);
  const right = Math.max(anchorX, currentX);
  const top = Math.min(anchorY, currentY);
  const bottom = Math.max(anchorY, currentY);
  return {
    left,
    top,
    right,
    bottom,
    width: right - left,
    height: bottom - top,
  };
}

export function findIntersectingIndices(
  bounds: ReadonlyArray<RowVerticalBound>,
  selTop: number,
  selBottom: number,
): number[] {
  const hits: number[] = [];
  for (const row of bounds) {
    if (row.bottom > selTop && row.top < selBottom) {
      hits.push(row.index);
    }
  }
  return hits;
}

export function computeVirtualRowBounds(count: number, rowHeight = 54): RowVerticalBound[] {
  const bounds: RowVerticalBound[] = [];
  for (let i = 0; i < count; i++) {
    bounds.push({
      index: i,
      top: i * rowHeight,
      bottom: (i + 1) * rowHeight,
    });
  }
  return bounds;
}

export function applyMarqueeSelection(
  baseKeys: ReadonlySet<string>,
  hitIndices: ReadonlyArray<number>,
  keyForIndex: (index: number) => string,
  mode: MarqueeSelectionMode,
): Set<string> {
  if (mode === 'replace') {
    const next = new Set<string>();
    for (const idx of hitIndices) next.add(keyForIndex(idx));
    return next;
  }

  const next = new Set<string>(baseKeys);
  if (mode === 'add') {
    for (const idx of hitIndices) next.add(keyForIndex(idx));
    return next;
  }

  for (const idx of hitIndices) {
    const key = keyForIndex(idx);
    if (baseKeys.has(key)) next.delete(key);
    else next.add(key);
  }
  return next;
}

export function selectAllKeys(
  count: number,
  keyForIndex: (index: number) => string,
): Set<string> {
  const next = new Set<string>();
  for (let i = 0; i < count; i++) {
    next.add(keyForIndex(i));
  }
  return next;
}
