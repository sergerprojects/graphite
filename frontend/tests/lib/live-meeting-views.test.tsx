import { expect, mock, test } from 'bun:test';
import { act, create, type ReactTestRenderer } from 'react-test-renderer';

const transcripts = ['the first', 'question', 'Then another.'].map((text, i) => ({
  id: String(i), text, speaker: i === 2 ? 'Jordan' : 'Maya',
  audio_start_time: i, audio_end_time: i + 1,
}));
const copy = mock(() => {});
mock.module('../../src/contexts/TranscriptContext', () => ({ useTranscripts: () => ({ transcripts, meetingTitle: 'Fictional', copyTranscript: copy }) }));
mock.module('../../src/contexts/ConfigContext', () => ({ useConfig: () => ({}) }));
mock.module('../../src/contexts/RecordingStateContext', () => ({ useRecordingState: () => ({ isRecording: true }) }));
mock.module('../../src/hooks/usePermissionCheck', () => ({ usePermissionCheck: () => ({}) }));
mock.module('../../src/hooks/usePlatform', () => ({ useIsLinux: () => false }));
mock.module('../../src/components/AppShortcuts', () => ({ VIEW_EVENT: 'graphite-view' }));
mock.module('../../src/components/Calendar/UpcomingMeetings', () => ({ UpcomingMeetings: () => null }));
mock.module('../../src/components/PermissionWarning', () => ({ PermissionWarning: () => null }));
mock.module('../../src/components/Live/MeetingHeader', () => ({ MeetingHeader: () => null }));
mock.module('../../src/components/Live/CaptureNotice', () => ({ CaptureNotice: () => null }));
mock.module('../../src/components/Live/NotesBox', () => ({ NotesBox: (props: any) => <textarea {...props} /> }));
mock.module('../../src/components/Live/LiveChat', () => ({ LiveChat: ({dock}: any) => <footer>{dock.audioControls}{dock.askToggle}</footer> }));
mock.module('../../src/components/Images/ImageStrip', () => ({ ImageStrip: ({onJump}: any) => <button onClick={() => onJump(2)}>Jump</button> }));
mock.module('../../src/components/VirtualizedTranscriptView', () => ({ VirtualizedTranscriptView: ({segments}: any) => <output>{segments.length}</output> }));
mock.module('../../src/lib/calendar', () => ({
  getCurrentEvent: async () => null, getCurrentOtherName: async () => null, getCalendarWeek: async () => ({ events: [] }),
  saveLiveNotes: async () => {}, saveSpeakerNames: async () => {}, attachRecordingToEvent: async () => {},
}));
mock.module('../../src/lib/capture', () => ({ getLiveRoster: async () => [] }));
mock.module('../../src/lib/fresh-note', () => ({ freshStart: () => null, isPlaceholderTitle: () => false, linkChoices: () => [] }));
mock.module('../../src/lib/continue-meeting', () => ({ peekContinue: () => null }));
mock.module('@tauri-apps/api/core', () => ({ invoke: async () => null }));
mock.module('@tauri-apps/api/event', () => ({ listen: async () => () => {} }));
const { TranscriptPanel } = await import('../../src/app/_components/TranscriptPanel');

test('live views retain notes and transcript while Ask and Stop stay available', async () => {
  const original = Object.getOwnPropertyDescriptor(globalThis, 'window');
  Object.defineProperty(globalThis, 'window', { configurable: true, value: new EventTarget() });
  let r!: ReactTestRenderer;
  const click = (label: string) => act(() => {
    const button = r.root.findAllByType('button').find(b => b.children.includes(label) || b.props['aria-label'] === label);
    if (!button) throw Error(label);
    button.props.onClick();
  });
  const active = () => r.root.findByProps({'aria-pressed': true}).children.at(-1);
  try {
    await act(async () => { r = create(<TranscriptPanel isProcessingStop={false} isStopping={false} showModal={() => {}} recordingControls={<button>Stop</button>} />); });
    expect(active()).toBe('Transcript');
    const pane = r.root.findByType('output');
    const stop = r.root.findByType('footer').findAllByType('button')[0];
    click('Copy transcript');
    expect(copy).toHaveBeenCalledTimes(1);
    click('Search transcript');
    act(() => r.root.findByType('input').props.onChange({ target: { value: 'first question' } }));
    expect(pane.children).toEqual(['2']);
    click('Open Ask');
    click('My notes');
    expect(active()).toBe('My notes');
    click('Close Ask');
    expect(active()).toBe('My notes');
    act(() => r.root.findByType('textarea').props.onChange('Draft'));
    click('Jump');
    expect(active()).toBe('Transcript');
    expect(r.root.findByType('output')).toBe(pane);
    expect(pane.children).toEqual(['3']);
    act(() => { window.dispatchEvent(new CustomEvent('graphite-view', { detail: 'notes' })); });
    expect(r.root.findByType('textarea').props.value).toBe('Draft');
    expect(r.root.findByType('footer').findAllByType('button')[0]).toBe(stop);
  } finally {
    if (r) act(() => r.unmount());
    if (original) Object.defineProperty(globalThis, 'window', original);
    else Reflect.deleteProperty(globalThis, 'window');
  }
});
