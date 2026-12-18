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
    /** Show which parts have a name without applying it to the entire paragraph. */
    partialSpeaker?: string;
}

const MAX_GAP_SECONDS = 2.5;
const MAX_CONTINUATION_GAP_SECONDS = 0.7;
const MAX_DROPOUT_GAP = 0.75;
const MAX_BLOCK_SECONDS = 20;
const MAX_BLOCK_CHARACTERS = 360;
const UNKNOWN_LABEL = /^(others|unknown(?: speaker)?|unidentified(?: speaker)?|speaker uncertain)$/i;
const NUMBERED_SPEAKER = /^speaker \d+$/i;
const SENTENCE_END = /[.!?…。！？]["”’')\]]*$/u;
const SEPARATE_REPLY = /^(?:yes|no|yeah|yep|nope|right|okay|ok|sure|agreed|exactly|thanks|uh-huh|mm-hmm)[.!?,…]?$/i;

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

// Only "Others" proves remote audio. "Unknown speaker" can be mixed audio.
// Infer a display label only for a brief remote gap bracketed by the same speaker.
function displayAnchor(rows: readonly TranscriptDisplaySegment[], i: number) {
    const row = rows[i];
    const key = speakerKey(row);
    if (key) return row;
    const left = rows[i - 1], right = rows[i + 1];
    if (!left || !right || !/^others$/i.test(row.originalSpeaker ?? row.speaker ?? '')
        || !hasTiming(left) || !hasTiming(row) || !hasTiming(right)
        || row.startsNewBlock || right.startsNewBlock || left.isPartial || row.isPartial || right.isPartial
        || row.timestamp < left.endTime || right.timestamp < row.endTime
        || right.timestamp - left.endTime > 1.2
        || !continuesSentence(left.text, row.text) || !continuesSentence(row.text, right.text)) return;
    const before = speakerKey(left);
    if (before && before !== 'you' && before === speakerKey(right)) return left;
}

// Older recordings can flip to "You" for a single recognition frame
// inside an otherwise continuous phrase. Keep the original row for playback,
// and render the whole phrase neutrally rather than invent a speaker.
function isBriefBridge(rows: readonly TranscriptDisplaySegment[], i: number): boolean {
    const left = rows[i - 1], row = rows[i], right = rows[i + 1];
    // A single timing frame between remote fragments is weak evidence of
    // a handoff. Require continuity on both sides and keep replies distinct.
    if (left && right && speakerKey(row) === 'you' && hasTiming(row)
        && row.endTime - row.timestamp <= 0.081 && hasTiming(left) && hasTiming(right)
        && !row.startsNewBlock && !right.startsNewBlock && !left.isPartial && !row.isPartial && !right.isPartial
        && row.timestamp >= left.endTime && row.timestamp - left.endTime <= MAX_DROPOUT_GAP
        && right.timestamp >= row.endTime && right.timestamp - row.endTime <= MAX_DROPOUT_GAP
        && speakerKey(left) !== 'you' && speakerKey(right) !== 'you'
        && (!speakerKey(left) || !speakerKey(right) || speakerKey(left) === speakerKey(right))
        && continuesSentence(left.text, row.text) && continuesSentence(row.text, right.text)
        && !/^(uh|um|hmm|wait|stop|hey|sorry|please|what|why)$/i.test(row.text.trim())) return true;
    if (!left || speakerKey(row) !== 'you' || speakerKey(left) === 'you'
        || !hasTiming(left) || !hasTiming(row) || left.isPartial || row.isPartial || row.startsNewBlock
        || row.endTime - row.timestamp > 0.181 || row.timestamp < left.endTime
        || row.timestamp - left.endTime > 0.25 || !continuesSentence(left.text, row.text)
        || !/^(?:a|an|the|it|are|is|was|were|have|has|had|and|of|for|to|in|on|that|they|with|or|be|if|my|your|their|our|like|very|do|does|did|by|at|from|as|we|but|this|because|so|then)[.,!?]?$/u.test(row.text.trim())) return false;
    if (SENTENCE_END.test(row.text.trim())) return !speakerKey(left) && (!right || speakerKey(right) !== 'you');
    return Boolean(right && !right.startsNewBlock && !right.isPartial && hasTiming(right)
        && right.timestamp >= row.endTime && right.timestamp - row.endTime <= 0.25
        && speakerKey(right) !== 'you' && continuesSentence(row.text, right.text)
        && (!speakerKey(left) || !speakerKey(right) || speakerKey(left) === speakerKey(right)));
}

function canJoin(
    block: TranscriptDisplayBlock,
    row: TranscriptDisplaySegment,
    anchor: string | undefined,
    current: string | undefined,
    last: boolean,
): boolean {
    const first = block.segments[0];
    const previous = block.segments[block.segments.length - 1];
    // The final interim fragment can grow in place. Never merge across an
    // unfinished fragment or assume missing timestamps imply continuous speech.
    if (previous.isPartial || (row.isPartial && !last) || row.startsNewBlock
        || !previous.text.trim() || !row.text.trim()
        || !hasTiming(previous) || !hasTiming(row)) return false;

    const gap = row.timestamp - previous.endTime;
    if (gap < 0 || gap > MAX_GAP_SECONDS
        || row.endTime - first.timestamp > MAX_BLOCK_SECONDS
        || block.textLength + row.text.length + 1 > MAX_BLOCK_CHARACTERS) return false;

    if (anchor && current && anchor !== current) return false;
    if (anchor && anchor === current && (!block.mixedAttribution
        || (gap <= MAX_DROPOUT_GAP && speakerKey(previous) === current))) return true;
    if (current === 'you' || anchor === 'you') return false;
    if (!continuesSentence(previous.text, row.text)) return false;
    if (!anchor && !current) return gap <= MAX_CONTINUATION_GAP_SECONDS;

    // A neutral paragraph can contain at most one identified remote speaker.
    return gap <= MAX_DROPOUT_GAP &&
        (previous.text.trim().split(/\s+/).length <= 3 || row.text.trim().split(/\s+/).length <= 3);
}

/** Display-only grouping. Keep each original row, id, timestamp and attribution. */
export function transcriptDisplayBlocks(
    segments: readonly TranscriptDisplaySegment[],
    groupSpeakerRows: boolean,
): TranscriptDisplayBlock[] {
    const blocks: TranscriptDisplayBlock[] = [];
    let anchor: string | undefined;
    let previousConflict = false;
    for (let i = 0; i < segments.length; i++) {
        const segment = segments[i];
        const block = blocks[blocks.length - 1];
        const bridge = groupSpeakerRows && isBriefBridge(segments, i);
        const label = groupSpeakerRows && !bridge ? displayAnchor(segments, i) : undefined;
        const current = label && speakerKey(label);
        // Isolate an ambiguous bridge between two different known speakers.
        // If it ends the sentence the next row already starts a fresh turn.
        const next = segments[i + 1];
        const nextKey = next && !isBriefBridge(segments, i + 1) ? speakerKey(next) : undefined;
        const conflict = Boolean(!current && anchor && nextKey && nextKey !== anchor
            && !segment.startsNewBlock && !next.startsNewBlock && hasTiming(segment)
            && hasTiming(next) && next.timestamp - segment.endTime <= MAX_DROPOUT_GAP
            && continuesSentence(segment.text, next.text));
        if (groupSpeakerRows && block && !previousConflict && !conflict
            && canJoin(block, segment, anchor, current, !next)) {
            if (bridge || anchor !== current || (!anchor && block.speaker !== segment.speaker)) {
                block.mixedAttribution = true;
                block.speaker = 'Speaker uncertain';
            } else if (!block.speaker && !anchor) {
                block.speaker = 'Unknown speaker';
            }
            anchor ??= current;
            block.segments.push(segment);
            block.textLength += segment.text.length + 1;
        } else {
            anchor = current;
            blocks.push({ segments: [segment], textLength: segment.text.length, speaker: bridge ? 'Speaker uncertain' : label?.speaker ?? segment.speaker, mixedAttribution: bridge || undefined });
        }
        previousConflict = conflict;
    }
    for (const block of blocks) {
        if (!block.mixedAttribution) continue;
        const names = new Set<string>();
        for (const row of block.segments) {
            const label = row.speaker?.trim();
            if (!label || UNKNOWN_LABEL.test(label) || NUMBERED_SPEAKER.test(label)) continue;
            if (speakerKey(row) === 'you' || row.isPartial) {
                names.clear();
                break;
            }
            names.add(label);
        }
        if (names.size === 1) block.partialSpeaker = [...names][0];
    }
    return blocks;
}
