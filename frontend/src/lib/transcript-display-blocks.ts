import type { TranscriptSegmentData } from '@/types';

export interface TranscriptDisplaySegment extends TranscriptSegmentData {
    isPartial?: boolean;
    /** A recording was resumed here, even if its relative timestamps are close. */
    startsNewBlock?: boolean;
}

export interface TranscriptDisplayBlock {
    segments: TranscriptDisplaySegment[];
    textLength: number;
}

const MAX_GAP_SECONDS = 2.5;
const MAX_OVERLAP_SECONDS = 0.4;
const MAX_BLOCK_SECONDS = 20;
const MAX_BLOCK_CHARACTERS = 360;

function hasSpeakerIdentity(speaker: string | undefined): boolean {
    const label = speaker?.trim();
    return Boolean(label && !/^(others|unknown(?: speaker)?|unidentified(?: speaker)?|speaker \d+)$/i.test(label));
}

function hasTiming(row: TranscriptDisplaySegment): row is TranscriptDisplaySegment & { endTime: number } {
    return row.endTime !== undefined && Number.isFinite(row.timestamp) && Number.isFinite(row.endTime) && row.endTime > row.timestamp;
}

function canJoin(block: TranscriptDisplayBlock, row: TranscriptDisplaySegment): boolean {
    const first = block.segments[0];
    const previous = block.segments[block.segments.length - 1];
    if (!hasSpeakerIdentity(row.speaker) || previous.speaker !== row.speaker
        || previous.isPartial || row.isPartial || row.startsNewBlock
        || !previous.text.trim() || !row.text.trim()
        || !hasTiming(previous) || !hasTiming(row)) return false;

    const gap = row.timestamp - previous.endTime;
    return row.timestamp >= previous.timestamp && row.endTime >= previous.endTime
        && gap >= -MAX_OVERLAP_SECONDS && gap <= MAX_GAP_SECONDS
        && row.endTime - first.timestamp <= MAX_BLOCK_SECONDS
        && block.textLength + row.text.length + 1 <= MAX_BLOCK_CHARACTERS;
}

/** Display-only grouping. Keep each original row, id, timestamp and confidence. */
export function transcriptDisplayBlocks(
    segments: readonly TranscriptDisplaySegment[],
    groupSpeakerRows: boolean,
): TranscriptDisplayBlock[] {
    const blocks: TranscriptDisplayBlock[] = [];
    for (const segment of segments) {
        const block = blocks[blocks.length - 1];
        if (groupSpeakerRows && block && canJoin(block, segment)) {
            block.segments.push(segment);
            block.textLength += segment.text.length + 1;
        } else {
            blocks.push({ segments: [segment], textLength: segment.text.length });
        }
    }
    return blocks;
}
