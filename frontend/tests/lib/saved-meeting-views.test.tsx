import { expect, test, mock } from 'bun:test';
import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { useState } from 'react';
import { MeetingDetailsView, type MeetingDetailsTab } from '../../src/components/MeetingDetails/MeetingDetailsView';

test('saved views keep both panes mounted and show actions for the selected view', () => {
  function Example() {
    const [activeTab, onTabChange] = useState<MeetingDetailsTab>('notes');
    return <MeetingDetailsView activeTab={activeTab} onTabChange={onTabChange}
      transcript={<div id="scroll" />} summary={<textarea id="draft"/>}
      transcriptActions="Copy" notesActions="Summary instructions" />;
  }
  const root = create(<Example />);
  const [notes, transcript] = root.root.findAllByType('button');
  const draft = root.root.findByProps({id:'draft'});
  const scroll = root.root.findByProps({id:'scroll'});
  const visibility = () => root.root.findAllByType('section').map(s => !s.props['aria-hidden']);
  expect(visibility()).toEqual([false, true]);
  expect(notes.props['aria-pressed']).toBe(true);
  act(() => transcript.props.onClick());
  expect(visibility()).toEqual([true, false]);
  expect(transcript.props['aria-pressed']).toBe(true);
  expect(JSON.stringify(root.toJSON())).toContain('Copy');
  act(() => notes.props.onClick());
  expect(visibility()).toEqual([false, true]);
  expect(root.root.findByProps({id:'draft'})).toBe(draft);
  expect(root.root.findByProps({id:'scroll'})).toBe(scroll);
  expect(JSON.stringify(root.toJSON())).not.toContain('Copy');
  root.unmount();
});

test('saved transcript passes timed segments, grouping, edits and snapshot jumps to the reader', async () => {
  const path = '../../src/components/VirtualizedTranscriptView';
  const original = { ...await import('../../src/components/VirtualizedTranscriptView') };
  const reader = mock(() => null);
  mock.module(path, () => ({ ...original, VirtualizedTranscriptView: reader }));
  let root: ReactTestRenderer | undefined;
  try {
    const { TranscriptPanel } = await import('../../src/components/MeetingDetails/TranscriptPanel');
    const jump = { at: 10.2, done: () => {} };
    const rows = [{ id: 'abc', timestamp: 10, endTime: 10.5, text: 'So', speaker: 'Jamie', confidence: 1 }];
    root = create(<TranscriptPanel meetingId="fixture" transcripts={[]} isRecording={false}
      usePagination segments={rows} onRefetchTranscripts={async () => {}} snapshotJump={jump} />);
    const props = root.root.findByType(reader).props;
    expect(props.groupSpeakerRows).toBe(true);
    expect(props.segments).toBe(rows);
    expect(props.snapshotJump).toBe(jump);
    expect(typeof props.onDeleteSegment).toBe('function');
    expect(typeof props.onRenameSpeaker).toBe('function');
  } finally {
    root?.unmount();
    mock.module(path, () => original);
  }
});
