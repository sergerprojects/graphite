import { invoke } from '@tauri-apps/api/core';

export interface CalendarAttendee {
  name: string;
  email: string;
  response_status: string | null;
  organizer: boolean;
  is_self?: boolean;
}

export interface CalendarEvent {
  id: string;
  summary: string;
  start: string;
  end: string;
  attendees: CalendarAttendee[];
  organizer: string | null;
  html_link: string | null;
  location: string | null;
  description: string | null;
  video_url: string | null;
}

export interface CalendarStatus {
  enabled: boolean;
  reason: string | null;
  source?: 'ical' | 'google' | 'claude' | 'chatgpt' | 'apple' | null;
}

export const CALENDAR_MEETING_STARTING_EVENT = 'calendar-meeting-starting';
/** Rust (tray click / auto-record) asks to start a recording. */
export const CALENDAR_RECORD_REQUEST_EVENT = 'calendar-record-request';
/** Rust: you moved on to the next meeting while one is recording ("Switch notes to B?"). */
export const CALENDAR_HOP_EVENT = 'calendar-meeting-hop';
/** Save the recording in progress, then start notes for this meeting. */
export async function hopToMeeting(event: CalendarEvent): Promise<void> {
  await invoke('calendar_hop', { event });
}
/** Rust detected an unmatched call (mic in use) — ask "Record this call?". */
export const CALENDAR_ADHOC_CALL_EVENT = 'calendar-adhoc-call';

export type CalendarRecordMode = 'off' | 'prompt' | 'auto';

// sessionStorage key read by useRecordingStart to name the next recording.
const CALENDAR_TITLE_KEY = 'calendarMeetingTitle';
const CALENDAR_TITLE_MAX_AGE_MS = 2 * 60 * 1000;

export async function getCalendarStatus(): Promise<CalendarStatus> {
  try {
    return await invoke<CalendarStatus>('calendar_status');
  } catch {
    return { enabled: false, reason: 'unavailable' };
  }
}

/** Connect a private iCal link (string) or disconnect it (null). Rejects with a readable message. */
export async function setCalendarIcalUrl(url: string | null): Promise<CalendarStatus> {
  return invoke<CalendarStatus>('calendar_set_ical_url', { url });
}

export async function getUpcomingCalendarEvents(): Promise<CalendarEvent[]> {
  try {
    return await invoke<CalendarEvent[]>('calendar_upcoming');
  } catch {
    return [];
  }
}

export async function getCalendarRecordMode(): Promise<CalendarRecordMode> {
  try {
    return await invoke<CalendarRecordMode>('get_calendar_record_mode');
  } catch {
    return 'prompt';
  }
}

export async function setCalendarRecordMode(mode: CalendarRecordMode): Promise<void> {
  await invoke('set_calendar_record_mode', { mode });
}

/** Don't auto-record or re-prompt this event on join for the rest of the session. */
export async function dismissCalendarEvent(eventId: string): Promise<void> {
  try {
    await invoke('calendar_dismiss_event', { eventId });
  } catch {
    // ignore
  }
}

export function formatEventTime(event: CalendarEvent): string {
  const start = new Date(event.start);
  const end = new Date(event.end);
  const fmt = (d: Date) => d.toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' });
  return `${fmt(start)} – ${fmt(end)}`;
}

/** Title for the next recording if a calendar Record click just happened; consumed once. */
export function consumeCalendarMeetingTitle(): string | null {
  if (typeof window === 'undefined') return null;
  const raw = sessionStorage.getItem(CALENDAR_TITLE_KEY);
  if (!raw) return null;
  sessionStorage.removeItem(CALENDAR_TITLE_KEY);
  try {
    const { title, at } = JSON.parse(raw) as { title?: string; at?: number };
    if (title && at && Date.now() - at < CALENDAR_TITLE_MAX_AGE_MS) return title;
  } catch {
    // ignore malformed value
  }
  return null;
}

/**
 * Start a recording for a calendar event using the app's existing start flow
 * (same path as the sidebar record button), named after the event.
 */
export async function startRecordingForEvent(
  event: CalendarEvent,
  pathname: string | null,
  navigateHome: () => void
): Promise<void> {
  try {
    await invoke('calendar_set_pending_event', { event });
  } catch (error) {
    console.warn('Failed to remember calendar event for recording:', error);
  }
  startRecordingWithTitle(event.summary, pathname, navigateHome);
}

/** Start a recording named `title` (no calendar event), same start flow. */
export function startRecordingWithTitle(
  title: string,
  pathname: string | null,
  navigateHome: () => void
): void {
  sessionStorage.setItem(CALENDAR_TITLE_KEY, JSON.stringify({ title, at: Date.now() }));

  if (pathname === '/') {
    window.dispatchEvent(new CustomEvent('start-recording-from-sidebar'));
  } else {
    sessionStorage.setItem('autoStartRecording', 'true');
    navigateHome();
  }
}

export interface HomeMeeting {
  id: string;
  title: string;
  /** Event start (calendar match) or save time, RFC3339. */
  when: string;
  /** Other attendees' names; empty without a calendar match. */
  attendees: string[];
  /** Calendar event this recording belongs to. Several recordings can share one. */
  event_id?: string | null;
}

/** Events not yet ended through the end of tomorrow. */
export async function getCalendarAgenda(): Promise<CalendarEvent[]> {
  try {
    return await invoke<CalendarEvent[]>('calendar_agenda');
  } catch {
    return [];
  }
}

export async function getHomeMeetings(limit = 60): Promise<HomeMeeting[]> {
  try {
    return await invoke<HomeMeeting[]>('calendar_home_meetings', { limit });
  } catch {
    return [];
  }
}

/** Name to show instead of "Others" while recording a 1:1; null when unsure or a group meeting. */
export async function getCurrentOtherName(): Promise<string | null> {
  try {
    return await invoke<string | null>('calendar_current_other_name');
  } catch {
    return null;
  }
}

export async function getIgnoredApps(): Promise<string[]> {
  try {
    return await invoke<string[]>('get_ignored_apps');
  } catch {
    return [];
  }
}

export async function setIgnoredApps(apps: string[]): Promise<void> {
  await invoke('set_ignored_apps', { apps });
}

/** Minutes without speech before a recording stops itself; 0 = never. */
export async function getSilenceStopMinutes(): Promise<number> {
  try {
    return await invoke<number>('get_silence_stop_minutes');
  } catch {
    return 10;
  }
}

export async function setSilenceStopMinutes(minutes: number): Promise<void> {
  await invoke('set_silence_stop_minutes', { minutes });
}

/** Calendar event for the recording in progress (names resolved), or null. */
export async function getCurrentEvent(): Promise<CalendarEvent | null> {
  try {
    return await invoke<CalendarEvent | null>('calendar_current_event');
  } catch {
    return null;
  }
}

/** Write notes next to the live recording (notes.md). */
export async function saveLiveNotes(text: string): Promise<void> {
  await invoke('save_live_notes', { text });
}

/** "claude" = read the calendar through your Claude Google connector; "google" = gcloud sign-in. */
export async function setCalendarSource(source: 'claude' | 'google'): Promise<CalendarStatus> {
  return invoke<CalendarStatus>('calendar_set_source', { source });
}

/** What the calendar setup check found. `steps` is what to do, in order; empty when ready. */
export interface CalendarCheck {
  ok: boolean;
  state: 'ready' | 'no_claude' | 'no_calendar_connector' | 'needs_auth' | 'claude_error' | 'fetch_failed';
  message: string;
  steps: string[];
  tool: string | null;
  server: string | null;
  events: number | null;
  api_key_source: string | null;
}

/** Look at Claude Code and say what is missing for the calendar. Changes nothing. */
export async function diagnoseCalendar(): Promise<CalendarCheck> {
  return invoke<CalendarCheck>('calendar_diagnose');
}

/** One-button setup: check, prove a real read works, then switch to it. Saves nothing unless it worked. */
export async function connectCalendar(): Promise<CalendarCheck> {
  return invoke<CalendarCheck>('calendar_connect');
}

/** Checks the ChatGPT connected app and switches only after the first calendar read. */
export interface AppleCalendarChoice {
  id: string;
  name: string;
  account: string;
}

export async function listAppleCalendars(): Promise<AppleCalendarChoice[]> {
  return invoke('calendar_list_apple');
}

export async function connectAppleCalendar(id: string): Promise<CalendarStatus> {
  return invoke('calendar_connect_apple', { id });
}

export async function connectChatGptCalendar(): Promise<CalendarStatus> {
  return invoke<CalendarStatus>('calendar_connect_chatgpt');
}

/** The check as plain text a person can paste to an AI assistant to get unstuck. */
export function checkAsText(c: CalendarCheck): string {
  const steps = c.steps.map((s, i) => `${i + 1}. ${s}`).join('\n');
  return [
    `Graphite calendar setup: ${c.state}`,
    c.message,
    steps && `What to do:\n${steps}`,
  ]
    .filter(Boolean)
    .join('\n\n');
}

/** "This is the meeting": attach the recording already in progress to this calendar event. */
export async function attachRecordingToEvent(event: CalendarEvent): Promise<void> {
  await invoke('calendar_attach_to_running', { event });
}

/** Remember which person each "Speaker N" is (saved with the recording). */
export async function saveSpeakerNames(names: Record<string, string>): Promise<void> {
  await invoke('save_speaker_names', { names });
}

export interface CalendarWeek {
  events: CalendarEvent[];
  updated_at: string | null;
  error: string | null;
  enabled: boolean;
  can_add_by_link?: boolean;
}

/** Open an approved Google Calendar invite by its event link. */
export async function addCalendarInvite(link: string): Promise<CalendarEvent> {
  return invoke<CalendarEvent>('calendar_add_by_link', { link });
}

/** Today (past events included) through the next 7 days, oldest first. */
export async function getCalendarWeek(): Promise<CalendarWeek> {
  try {
    return await invoke<CalendarWeek>('calendar_week');
  } catch {
    return { events: [], updated_at: null, error: 'Calendar unavailable', enabled: false };
  }
}

/** Ask the calendar source again right now. */
export async function refreshCalendar(): Promise<CalendarWeek> {
  return invoke<CalendarWeek>('calendar_refresh');
}

/** The calendar event a saved meeting belongs to, if any. */
export async function getEventForMeeting(meetingId: string): Promise<CalendarEvent | null> {
  try {
    return await invoke<CalendarEvent | null>('calendar_event_for_meeting', { meetingId });
  } catch {
    return null;
  }
}
