// Read-only local replay. Print only aggregate counts, never meeting content.
import { transcriptDisplayBlocks } from '../src/lib/transcript-display-blocks';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { strict as assert } from 'node:assert';

const dir = process.env.GRAPHITE_REPLAY_DIR;
if (!dir) throw new Error('Set GRAPHITE_REPLAY_DIR to a recording folder');
type Entry = {id:string, text:string, speaker?:string, audio_start_time:number, audio_end_time:number};
const input: Entry[] = JSON.parse(readFileSync(join(dir, 'transcripts.json'), 'utf8')).segments;
const rows = input.map(r => Object.freeze({
    id:r.id, text:r.text, speaker:r.speaker, timestamp:r.audio_start_time, endTime:r.audio_end_time,
}));
const blocks = transcriptDisplayBlocks(rows, true);
assert.deepEqual(blocks.flatMap(b => b.segments.map(s => s.id)), rows.map(r=>r.id));
console.log(JSON.stringify({
    fragments: rows.length,
    paragraphs: blocks.length,
    singleWords: blocks.filter(b=>b.segments.length === 1 && !/\s/.test(b.segments[0].text.trim())).length,
}));
