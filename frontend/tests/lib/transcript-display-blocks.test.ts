import { describe, expect, test } from 'bun:test';
import { transcriptDisplayBlocks, type TranscriptDisplaySegment } from '@/lib/transcript-display-blocks';

const row = (
    id: string,
    timestamp: number,
    endTime: number,
    speaker: string | undefined,
    text = id,
): TranscriptDisplaySegment => ({ id, timestamp, endTime, text, speaker });

const ids = (rows: TranscriptDisplaySegment[], grouped = true) =>
    transcriptDisplayBlocks(rows, grouped).map(block => block.segments.map(segment => segment.id));

describe('live transcript display blocks', () => {
    test('displays short final fragments from the same speaker as one paragraph without modifying them', () => {
        const rows = Object.freeze([
            Object.freeze({ ...row('a', 0, 0.8, 'You', 'The fixture is ready.'), confidence: 0.93 }),
            Object.freeze(row('b', 1.1, 1.6, 'You', 'Let me show it.')),
            Object.freeze(row('c', 1.8, 2.3, 'Ana Park', 'Thanks.')),
            Object.freeze(row('d', 2.4, 3.5, 'Ana Park', 'I can review it tomorrow.')),
            Object.freeze(row('e', 3.6, 4.1, 'You', 'Okay.')),
        ]);
        const blocks = transcriptDisplayBlocks(rows, true);
        expect(blocks.map(block => block.segments.map(segment => segment.id))).toEqual([['a', 'b'], ['c', 'd'], ['e']]);
        expect(blocks.flatMap(block => block.segments)).toEqual([...rows]);
        expect(blocks[0].segments[0]).toBe(rows[0]);
        expect(blocks[0].segments[0].confidence).toBe(0.93);
        expect(transcriptDisplayBlocks(rows, false).every(block => block.segments.length === 1)).toBe(true);
    });

    test('never groups unidentified speakers or bridges a different speaker', () => {
        const rows = [
            row('a', 0, 1, 'Others'), row('b', 1, 2, 'Others'),
            row('c', 2, 3, 'Unknown speaker'), row('d', 3, 4, 'Unknown speaker'),
            row('e', 4, 5, 'Speaker 1'), row('f', 5, 6, 'Speaker 1'),
            row('g', 6, 7, 'Ana'), row('h', 7, 8, undefined), row('i', 8, 9, 'Ana'),
        ];
        expect(ids(rows)).toEqual(rows.map(segment => [segment.id]));
    });

    test('keeps partials, unavailable timing, and resumed recordings separate', () => {
        expect(ids([
            row('a', 0, 1, 'Ana'), { ...row('partial', 1, 2, 'Ana'), isPartial: true },
            row('b', 2, 3, 'Ana'), { ...row('no-time', 3, 4, 'Ana'), endTime: undefined },
            row('c', 4, 5, 'Ana'), { ...row('resumed', 6, 7, 'Ana'), startsNewBlock: true },
            row('d', 7, 8, 'Ana'),
        ])).toEqual([['a'], ['partial'], ['b'], ['no-time'], ['c'], ['resumed', 'd']]);
    });

    test('bounds pauses, text and total reading length', () => {
        expect(ids([row('a', 0, 1, 'Ana'), row('b', 4, 5, 'Ana')])).toEqual([['a'], ['b']]);
        expect(ids([row('a', 0, 11, 'Ana'), row('b', 11, 21, 'Ana')])).toEqual([['a'], ['b']]);
        expect(ids([row('a', 0, 1, 'Ana', 'a'.repeat(360)), row('b', 1, 2, 'Ana')])).toEqual([['a'], ['b']]);
        expect(ids([row('a', 0, 2, 'Ana'), row('b', 1, 3, 'Ana')])).toEqual([['a'], ['b']]);
    });
});
