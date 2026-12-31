/** Queue indices still to play after the current song, in the order the backend will play them. */
export function upcomingIndices(
  queueLength: number,
  currentIndex: number,
  shuffleOrder: readonly number[] | null,
): number[] {
  const position = shuffleOrder ? shuffleOrder.indexOf(currentIndex) : -1;
  if (shuffleOrder && position >= 0) {
    return shuffleOrder.slice(position + 1).filter((index) => index < queueLength);
  }
  const start = Math.max(0, currentIndex + 1);
  return Array.from({ length: Math.max(0, queueLength - start) }, (_, offset) => start + offset);
}
