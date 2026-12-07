import type { TranscriptSegmentData } from '@/types';

export interface TranscriptDisplaySegment extends TranscriptSegmentData {
    isPartial?: boolean;
    /** A recording was resumed here, even if its relative timestamps are close. */
    startsNewBlock?: boolean;
    originalSpeaker?: string;
}

export interface TranscriptDisplayBlock {
    segments: TranscriptDisplaySegment[];
    textLength: number;
    speaker?: string;
    mixedAttribution?: boolean;
}

const MAX_GAP_SECONDS = 2.5;
const MAX_CONTINUATION_GAP_SECONDS = 0.7;
const MAX_OVERLAP_SECONDS = 0.4;
const MAX_BLOCK_SECONDS = 20;
const MAX_BLOCK_CHARACTERS = 360;
const UNKNOWN_LABEL = /^(others|unknown(?: speaker)?|unidentified(?: speaker)?)$/i;
const NUMBERED_SPEAKER = /^speaker \d+$/i;
const SENTENCE_END = /[.!?…。！？]["”’')\]]*$/u;
const SEPARATE_REPLY = /^(?:yes|no|yeah|yep|nope|right|okay|ok)[.!?,…]?$/i;

function speakerKey(row: TranscriptDisplaySegment): string | undefined {
    const raw = row.originalSpeaker?.trim();
    if (raw && (raw.toLowerCase() === 'you' || NUMBERED_SPEAKER.test(raw))) return raw.toLowerCase();
    const label = row.speaker?.trim();
    return label && !UNKNOWN_LABEL.test(label) ? label.toLowerCase() : undefined;
}

function hasTiming(row: TranscriptDisplaySegment): row is TranscriptDisplaySegment & { endTime: number } {
    return row.endTime !== undefined && Number.isFinite(row.timestamp) && Number.isFinite(row.endTime) && row.endTime > row.timestamp;
}

function continuesSentence(previous: string, next: string): boolean {
    if (SENTENCE_END.test(previous.trimEnd()) || SEPARATE_REPLY.test(previous.trim()) || SEPARATE_REPLY.test(next.trim())) {
        return false;
    }
    const letter = next.trimStart().match(/^["“‘'([]*([\p{L}])/u)?.[1];
    return letter !== undefined && letter === letter.toLowerCase();
}

function canJoin(block: TranscriptDisplayBlock, row: TranscriptDisplaySegment): boolean {
    const first = block.segments[0];
    const previous = block.segments[block.segments.length - 1];
    if (previous.isPartial || row.isPartial || row.startsNewBlock
        || !previous.text.trim() || !row.text.trim()
        || !hasTiming(previous) || !hasTiming(row)) return false;

    const gap = row.timestamp - previous.endTime;
    if (row.timestamp < previous.timestamp || row.endTime < previous.endTime
        || gap < -MAX_OVERLAP_SECONDS || gap > MAX_GAP_SECONDS
        || row.endTime - first.timestamp > MAX_BLOCK_SECONDS
        || block.textLength + row.text.length + 1 > MAX_BLOCK_CHARACTERS) return false;

    const currentKey = speakerKey(row);
    const previousKey = speakerKey(previous);
    if (currentKey && currentKey === previousKey && !block.mixedAttribution) return true;
    if (currentKey === 'you' || previousKey === 'you') return false;

    // An unknown span must not bridge two distinct attributed speakers.
    if (currentKey && block.segments.some(fragment => {
        const key = speakerKey(fragment);
        return key !== undefined && key !== currentKey;
    })) return false;

    return gap <= MAX_CONTINUATION_GAP_SECONDS && continuesSentence(previous.text, row.text);
}

/** Display-only grouping. Keep each original row, id, timestamp and attribution. */
export function transcriptDisplayBlocks(
    segments: readonly TranscriptDisplaySegment[],
    groupSpeakerRows: boolean,
): TranscriptDisplayBlock[] {
    const blocks: TranscriptDisplayBlock[] = [];
    for (const segment of segments) {
        const block = blocks[blocks.length - 1];
        if (groupSpeakerRows && block && canJoin(block, segment)) {
            const first = block.segments[0];
            const firstKey = speakerKey(first);
            if (firstKey !== speakerKey(segment) || (!firstKey && first.speaker !== segment.speaker)) {
                block.mixedAttribution = true;
                block.speaker = 'Speaker uncertain';
            } else if (!block.speaker && !firstKey) {
                block.speaker = 'Unknown speaker';
            }
            block.segments.push(segment);
            block.textLength += segment.text.length + 1;
        } else {
            blocks.push({ segments: [segment], textLength: segment.text.length, speaker: segment.speaker });
        }
    }
    return blocks;
}
