/**
 * Small bounded-capacity collection helpers for session caches.
 * Maintains insertion/recency order and evicts the oldest entries once full.
 */

export function setBoundedMap<K, V>(
  map: Map<K, V>,
  key: K,
  value: V,
  maxSize: number,
): void {
  if (maxSize <= 0) {
    map.clear();
    return;
  }
  map.delete(key);
  map.set(key, value);
  while (map.size > maxSize) {
    const oldest = map.keys().next().value;
    if (oldest === undefined) break;
    map.delete(oldest);
  }
}

export function addBoundedSet<T>(
  set: Set<T>,
  value: T,
  maxSize: number,
): void {
  if (maxSize <= 0) {
    set.clear();
    return;
  }
  set.delete(value);
  set.add(value);
  while (set.size > maxSize) {
    const oldest = set.values().next().value;
    if (oldest === undefined) break;
    set.delete(oldest);
  }
}

/**
 * Drops entries whose timestamp is older than `ttlMs`, then trims oldest entries
 * down to `maxSize` (preserving `maxSize >= 0`).
 */
export function pruneExpiredAndCap<K>(
  map: Map<K, number>,
  now: number,
  ttlMs: number,
  maxSize: number,
): void {
  for (const [key, ts] of map) {
    if (now - ts >= ttlMs) {
      map.delete(key);
    }
  }
  const limit = Math.max(0, maxSize);
  while (map.size > limit) {
    const oldest = map.keys().next().value;
    if (oldest === undefined) break;
    map.delete(oldest);
  }
}

/**
 * Updates a plain Record immutably while keeping at most `maxSize` keys (LRU order).
 * Pass `recency` when keys can be numeric strings so ES object key sorting cannot distort LRU order.
 */
export function setBoundedRecord<V>(
  record: Record<string, V>,
  key: string,
  value: V,
  maxSize: number,
  recency?: Set<string>,
): Record<string, V> {
  if (maxSize <= 0) {
    recency?.clear();
    return {};
  }
  if (recency) {
    for (const k of Object.keys(record)) {
      if (!recency.has(k)) recency.add(k);
    }
    recency.delete(key);
    recency.add(key);
    while (recency.size > maxSize) {
      const oldest = recency.values().next().value;
      if (oldest === undefined) break;
      recency.delete(oldest);
    }
    const next: Record<string, V> = {};
    for (const k of recency) {
      if (k === key) next[k] = value;
      else if (Object.prototype.hasOwnProperty.call(record, k)) next[k] = record[k];
    }
    return next;
  }

  const next: Record<string, V> = {};
  const keys = Object.keys(record).filter((k) => k !== key);
  const keepFrom = Math.max(0, keys.length - (maxSize - 1));
  for (let i = keepFrom; i < keys.length; i++) {
    const k = keys[i];
    next[k] = record[k];
  }
  next[key] = value;
  return next;
}

export function setBoundedKey(
  record: Record<string, string>,
  key: string,
  value: string,
  maxSize: number,
  recency?: Set<string>,
): void {
  if (maxSize <= 0) {
    recency?.clear();
    for (const k of Object.keys(record)) delete record[k];
    return;
  }
  if (recency) {
    recency.delete(key);
    recency.add(key);
    record[key] = value;
    while (recency.size > maxSize) {
      const oldest = recency.values().next().value;
      if (oldest === undefined) break;
      recency.delete(oldest);
      delete record[oldest];
    }
    return;
  }
  delete record[key];
  record[key] = value;
  const keys = Object.keys(record);
  const excess = keys.length - maxSize;
  for (let i = 0; i < excess; i++) {
    delete record[keys[i]];
  }
}
