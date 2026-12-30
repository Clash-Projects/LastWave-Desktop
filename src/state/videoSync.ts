/** Keep the signed time so a delayed video can wait at its first frame. */
export function videoClockSec(positionSec: number, offsetMs: number): number {
  return positionSec + offsetMs / 1000;
}

export function videoSyncTarget(clockSec: number, durationSec: number) {
  const hasDuration = Number.isFinite(durationSec) && durationSec > 0;
  // Stay just inside the media timeline so the last frame remains visible.
  const timeSec = Math.max(0, hasDuration ? Math.min(clockSec, durationSec - 0.1) : clockSec);
  const hold = clockSec < 0 || (hasDuration && clockSec >= durationSec - 0.15);
  return { timeSec, hold };
}
