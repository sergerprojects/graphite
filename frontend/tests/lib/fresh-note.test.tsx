import { afterEach, beforeEach, expect, mock, test } from 'bun:test';
import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { CalendarLink, SavedCalendarLink } from '../../src/components/Calendar/CalendarLink';
import { startFreshNote, freshStart, finishFreshNote, linkChoices, linkDismissed } from '../../src/lib/fresh-note';
import { rememberContinue, peekContinue } from '../../src/lib/continue-meeting';
import { consumeCalendarMeetingTitle, startRecordingForEvent, attachRecordingToEvent, type CalendarEvent } from '../../src/lib/calendar';

const invite: CalendarEvent = {
  id: 'one', summary: 'Sample check-in', start: '2026-12-15T10:00:00Z', end: '2026-12-15T11:00:00Z',
  attendees: [], location: null, organizer: null, description: null, video_url: null, html_link: null,
};
const second = { ...invite, id: 'two', summary: 'Sample team meeting' };
let renderer: ReactTestRenderer | undefined;
const globals = ['sessionStorage', 'localStorage', 'document', 'window'];
const previous = globals.map(k => Object.getOwnPropertyDescriptor(globalThis, k));
const invoke = mock(async (command: string, args: any): Promise<unknown> => {
  if (command === 'calendar_link_choices') return [invite];
  if (command === 'calendar_attach_to_saved') return 'Custom title';
  return undefined;
});
const dispatchEvent = mock(() => true);
beforeEach(() => {
  invoke.mockClear();
  dispatchEvent.mockClear();
  for (const key of globals.slice(0, 2)) {
    const data = new Map<string, string>();
    Object.defineProperty(globalThis, key, { configurable: true, value: {
      setItem: (k: string, v: string) => data.set(k, v),
      getItem: (k: string) => data.get(k) ?? null, removeItem: (k: string) => data.delete(k),
    }});
  }
  Object.defineProperty(globalThis, 'window', { configurable: true, value: { dispatchEvent, __TAURI_INTERNALS__: { invoke } } });
  Object.defineProperty(globalThis, 'document', { configurable: true, value: { addEventListener() {}, removeEventListener() {} } });
});
afterEach(async () => {
  await act(async () => renderer?.unmount());
  renderer = undefined;
  globals.forEach((key, i) => {
    if (previous[i]) Object.defineProperty(globalThis, key, previous[i]!);
    else Reflect.deleteProperty(globalThis, key);
  });
});

test('manual start discards stale calendar and Continue intent, from Home or a saved note', async () => {
  const navigate = mock(() => {});
  await startRecordingForEvent(invite, '/', navigate);
  rememberContinue('older');
  dispatchEvent.mockClear();
  await startFreshNote('/', navigate);
  expect(invoke.mock.calls.at(-1)?.slice(0, 2)).toEqual(['calendar_set_pending_event', { event: null }]);
  expect(consumeCalendarMeetingTitle()).toBeNull();
  expect(peekContinue()).toBeNull();
  expect(dispatchEvent).toHaveBeenCalledTimes(1);
  expect(navigate).not.toHaveBeenCalled();
  await startFreshNote('/meeting-details', navigate);
  expect(navigate).toHaveBeenCalledTimes(1);
  expect(sessionStorage.getItem('autoStartRecording')).toBe('true');
  expect(freshStart()).toBeGreaterThan(0);
  await startRecordingForEvent(second, '/', navigate);
  expect(freshStart()).toBeNull();
  expect(consumeCalendarMeetingTitle()).toBe(second.summary);
  expect(invoke.mock.calls.at(-1)?.[1]).toEqual({ event: second });
});

test('only events in progress at recording start are offered', () => {
  expect(linkChoices([invite, second], Date.parse(invite.start))).toEqual([invite, second]);
  expect(linkChoices([invite], Date.parse(invite.start) - 1)).toEqual([]);
  expect(linkChoices([invite], Date.parse(invite.end))).toEqual([]);
});

test('ignoring or dismissing never attaches, and dismissal follows only this note through save', async () => {
  await startFreshNote('/', () => {});
  invoke.mockClear();
  await act(async () => { renderer = create(<CalendarLink choices={[invite]} onLink={attachRecordingToEvent} />); });
  expect(invoke).not.toHaveBeenCalled();
  await act(async () => renderer!.root.findByProps({ 'aria-label': 'Keep as a separate note' }).props.onClick());
  finishFreshNote('saved');
  expect(linkDismissed('saved')).toBe(true);
  expect(linkDismissed('different')).toBe(false);
  expect(linkDismissed()).toBe(false);
  expect(invoke).not.toHaveBeenCalled();
});

test('overlapping invites need an explicit choice and only the selected invite is linked', async () => {
  await act(async () => { renderer = create(<CalendarLink choices={[invite, second]} onLink={attachRecordingToEvent} />); });
  await act(async () => { renderer!.root.findAllByType('button')[0].props.onClick(); });
  expect(invoke).not.toHaveBeenCalled();
  await act(async () => renderer!.root.findAllByType('button').at(-1)!.props.onClick());
  expect(invoke.mock.calls[0].slice(0, 2)).toEqual(['calendar_attach_to_running', { event: second }]);
  expect(renderer!.toJSON()).toBeNull();
});

test('saved note is linked only after click and keeps the returned custom title', async () => {
  const linked = mock(() => {});
  await act(async () => { renderer = create(<SavedCalendarLink meetingId="saved" onLinked={linked} />); });
  expect(invoke.mock.calls.map(([name]) => name)).toEqual(['calendar_event_for_meeting', 'calendar_link_choices']);
  expect(linked).not.toHaveBeenCalled();
  await act(async () => renderer!.root.findAllByType('button')[0].props.onClick());
  expect(invoke.mock.calls[2].slice(0, 2)).toEqual(['calendar_attach_to_saved', { meetingId: 'saved', event: invite }]);
  expect(linked).toHaveBeenCalledWith('Custom title');
});
