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

    test('keeps mixed fragments together without reassigning any row', () => {
        const rows = [
            row('a', 20, 20.32, 'Unknown speaker', 'that might'),
            row('b', 20.35, 20.54, 'Ada Park', 'be'),
            row('c', 20.6, 21.4, 'Unknown speaker', 'worth a look.'),
        ];
        const blocks = transcriptDisplayBlocks(rows, true);
        expect(blocks.map(block => block.speaker)).toEqual(['Speaker uncertain']);
        expect(blocks[0].mixedAttribution).toBe(true);
        expect(blocks.map(block => block.segments)).toEqual([rows]);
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
        expect(ids(rows)).toEqual([['a'], ['b'], ['c'], ['d'], ['e'], ['f'], ['g'], ['h']]);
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

test('the live transcript renders one neutral paragraph for ambiguous fragments', async () => {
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
    expect(html).toContain('Ada');
    expect(html).toContain('Speaker unclear for underlined words');
    expect(html.match(/decoration-dotted/g)).toHaveLength(2);
    expect(paragraphs.map(text => text.replace(/<[^>]*>/g, ''))).toEqual(['that might be worth a look.', 'Agreed.']);
});

test('a trailing interim grows in place while a short reply stays separate', () => {
    const first = row('a', 0, 0.4, 'Ana', 'We can');
    for (const text of ['take', 'take it offline.']) {
        expect(ids([first, { ...row('b', 0.45, 1, 'Ana', text), isPartial: true }])).toEqual([['a','b']]);
    }
    expect(ids([first, row('b', 0.41, 0.6, 'Unknown speaker', 'Yeah.')])).toEqual([['a'], ['b']]);
    expect(ids([first, row('b', 0.39, 0.6, 'Ana', 'take')])).toEqual([['a'], ['b']]);
});

test('only a confirmed remote gap earns a display name, original labels survive', () => {
    const left = row('a', 0, 0.4, 'Ana', 'We can');
    const right = row('c', 0.8, 1.4, 'Ana', 'it offline.');
    for (const speaker of ['Others', 'Unknown speaker', 'You']) {
        const middle = row('b', 0.5, 0.7, speaker, 'take');
        const blocks = transcriptDisplayBlocks([left, middle, right], true);
        expect(blocks.map(b => b.speaker)).toEqual(speaker === 'You' ? ['Ana','You','Ana']
            : [speaker === 'Others' ? 'Ana' : 'Speaker uncertain']);
        expect(middle.speaker).toBe(speaker);
    }
});

test('isolated mic frames inside a phrase render neutrally without swallowing replies', () => {
    const rows = [
        row('a', 0, 0.6, 'Unknown speaker', 'The files'),
        row('b', 0.68, 0.76, 'You', 'are'),
        row('c', 0.92, 1.6, 'Others', 'ready.'),
        row('d', 1.7, 1.78, 'You', 'Yeah.'),
        row('e', 2, 2.6, 'Others', 'We did'),
        row('f', 2.6, 2.76, 'You', 'it.'),
    ];
    expect(ids(rows)).toEqual([['a','b','c'], ['d'], ['e','f']]);
    expect(transcriptDisplayBlocks(rows,true).map(b => b.speaker)).toEqual(['Speaker uncertain','You','Speaker uncertain']);
    expect(rows[1].speaker).toBe('You');
    expect(ids([rows[0], {...rows[1], startsNewBlock:true}, rows[2]])).toEqual([['a'],['b'],['c']]);
});

test('mixed paragraphs retain only an identified remote name and keep raw attribution', () => {
    const left = row('a', 0, 0.56, 'Ana Park', 'The project');
    const middle = row('b', 0.56, 1.36, 'Unknown speaker', 'is on');
    const right = row('c', 1.36, 1.60, 'Ana Park', 'schedule.');
    const [block] = transcriptDisplayBlocks([left, middle, right], true);
    expect(block.partialSpeaker).toBe('Ana Park');
    expect(block.segments.map(s => s.speaker)).toEqual(['Ana Park','Unknown speaker','Ana Park']);
    for (const speaker of ['Others','Speaker 1','You']) {
        const rows = [{ ...left, speaker }, middle, { ...right, speaker }];
        expect(transcriptDisplayBlocks(rows,true).every(b => !b.partialSpeaker)).toBe(true);
    }
});

test('a sustained name, frame-sized interruption and weak edges stay readable', () => {
    const rows = [
        row('a', 0, 0.08, 'Unknown speaker', 'product'),
        row('b', 0.72, 1.04, 'Sam', 'research'),
        row('c', 1.44, 1.52, 'You', 'to'),
        row('d', 1.68, 2.56, 'Sam', 'guide our'),
        row('e', 2.64, 3.12, 'Unknown speaker', 'work.'),
    ];
    expect(ids(rows)).toEqual([['a','b','c','d','e']]);
    expect(rows[2].speaker).toBe('You');
    for (const text of ['Yep.', 'No', 'uh', 'Wait']) {
        const changed = rows.map(r => r.id === 'c' ? {...r,text} : r);
        expect(ids(changed)).toContainEqual(['c']);
    }
});
