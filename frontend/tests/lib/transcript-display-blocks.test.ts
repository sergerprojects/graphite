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

    test('joins an unfinished phrase through a brief speaker-label change without reassigning any row', () => {
        const rows = [
            row('a', 20, 20.32, 'Unknown speaker', 'that might'),
            row('b', 20.35, 20.54, 'Ada Park', 'be'),
            row('c', 20.6, 21.4, 'Unknown speaker', 'worth a look.'),
        ];
        const blocks = transcriptDisplayBlocks(rows, true);
        expect(blocks).toHaveLength(1);
        expect(blocks[0].speaker).toBe('Speaker uncertain');
        expect(blocks[0].mixedAttribution).toBe(true);
        expect(blocks[0].segments.map(segment => segment.text).join(' ')).toBe('that might be worth a look.');
        expect(blocks[0].segments.map(segment => segment.speaker)).toEqual(['Unknown speaker', 'Ada Park', 'Unknown speaker']);
        expect(blocks[0].segments[1]).toBe(rows[1]);
        expect(ids(rows, false)).toEqual([['a'], ['b'], ['c']]);
    });

    test('joins tightly timed unidentified fragments and stable numbered labels', () => {
        const rows = [
            row('a', 0, 0.3, 'Unknown speaker', 'the first'),
            row('b', 0.35, 0.7, 'Unknown speaker', 'option.'),
            row('c', 0.8, 1.2, 'Speaker 1', 'Here is another.'),
            row('d', 1.3, 1.6, 'Speaker 1', 'We can use that.'),
            row('e', 1.7, 2, 'Speaker 2', 'or we could wait.'),
        ];
        expect(ids(rows)).toEqual([['a', 'b'], ['c', 'd'], ['e']]);
        expect(transcriptDisplayBlocks(rows, true).map(block => block.speaker))
            .toEqual(['Unknown speaker', 'Speaker 1', 'Speaker 2']);
        expect(ids([
            { ...row('a', 0, 1, 'Ada', 'the example'), originalSpeaker: 'Speaker 1' },
            { ...row('b', 1.1, 2, 'Ada', 'could work.'), originalSpeaker: 'Speaker 2' },
        ])).toEqual([['a'], ['b']]);
    });

    test('keeps a local turn, clear replies, and different named speakers apart', () => {
        const rows = [
            row('a', 0, 0.6, 'Ada', 'the example'),
            row('b', 0.65, 0.9, 'Unknown speaker', 'from the'),
            row('c', 0.95, 1.25, 'Grace', 'other file'),
            row('d', 1.3, 1.45, 'You', 'could'),
            row('e', 1.5, 1.9, 'Others', 'work'),
            row('f', 1.95, 2.3, 'Unknown speaker', 'yes'),
            row('g', 2.35, 2.7, 'Unknown speaker', 'we can.'),
            row('h', 2.75, 3, 'Unknown speaker', 'try another.'),
        ];
        expect(ids(rows)).toEqual([['a', 'b'], ['c'], ['d'], ['e'], ['f'], ['g'], ['h']]);
        expect(ids([row('a', 0, 1, 'Others', 'could'), row('b', 2, 3, 'Others', 'work')]))
            .toEqual([['a'], ['b']]);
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

test('the live transcript renders uncertain fragments inside one bubble', async () => {
    const { createElement } = await import('react');
    const { renderToStaticMarkup } = await import('react-dom/server');
    const { TooltipProvider } = await import('@/components/ui/tooltip');
    const { VirtualizedTranscriptView } = await import('@/components/VirtualizedTranscriptView');
    const segments = [
        row('a', 0, 0.3, 'Unknown speaker', 'that might'),
        row('b', 0.35, 0.5, 'Ada', 'be'),
        row('c', 0.6, 1.4, 'Unknown speaker', 'worth a look.'),
        row('d', 1.5, 2, 'Grace', 'Agreed.'),
    ];
    const html = renderToStaticMarkup(createElement(
        TooltipProvider,
        null,
        createElement(VirtualizedTranscriptView, { segments, groupSpeakerRows: true }),
    ));
    const paragraphs = [...html.matchAll(/<p\b[^>]*>([\s\S]*?)<\/p>/g)].map(match => match[1]);
    const joined = paragraphs.filter(paragraph => paragraph.includes('id="segment-a"'));
    expect(joined).toHaveLength(1);
    expect(joined[0]).toContain('id="segment-b"');
    expect(joined[0]).toContain('id="segment-c"');
    expect(html).toContain('Speaker uncertain');
    expect(paragraphs.some(paragraph => paragraph === 'Agreed.')).toBe(true);
});
