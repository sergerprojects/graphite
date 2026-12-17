import type { TranscriptDisplayBlock } from './transcript-display-blocks';

export type SnapshotJump = { at: number; done: () => void };

/** Resolve against rendered paragraphs, preserving the specific fragment within a live paragraph. */
export function snapshotTarget(blocks: TranscriptDisplayBlock[], at: number, hasMore: boolean) {
  let best: { index: number; id: string; distance: number } | undefined;
  let latest = -Infinity;
  blocks.forEach(({ segments }, index) => {
    for (const s of segments) {
      const end = s.endTime ?? s.timestamp;
      latest = Math.max(latest, end);
      const distance = Math.max(s.timestamp - at, at - end, 0);
      if (!best || distance < best.distance) best = { index, id: s.id, distance };
    }
  });
  if (hasMore && latest < at) return 'load';
  return best;
}
