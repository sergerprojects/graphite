import { expect, test } from 'bun:test';
import {
  CALENDAR_SETUP_PROMPT,
  calendarCheckAsText,
  describeCalendarCheck,
} from '../../src/lib/calendar';

test('the calendar assistant handoff shares Graphite status and counts without provider payloads', () => {
  const providerResult = {
    source: 'claude' as const,
    verification: {
      state: 'filtered' as const,
      fetched_count: 2,
      visible_count: 0,
      message: 'Fictional private calendar title and token',
    },
  };
  const copied = calendarCheckAsText(providerResult);
  expect(copied).toContain('No events in Coming up');
  expect(copied).toContain('Events returned: 2');
  expect(copied).toContain('Fresh events in Coming up: 0');
  expect(copied).not.toContain('Fictional private calendar');
  expect(CALENDAR_SETUP_PROMPT).toContain('Graphite’s Settings › Connections');
  expect(CALENDAR_SETUP_PROMPT).toContain('I handle sign-in, approval, and any permission prompts');
});

test('a provider-ready or inconsistent verified response cannot certify Coming up', () => {
  expect(describeCalendarCheck({ source: 'claude', diagnosis: 'ready' }).verified).toBe(false);
  expect(describeCalendarCheck({
    source: 'chatgpt',
    verification: { state: 'verified', fetched_count: 4, visible_count: 0 },
  }).verified).toBe(false);
});
