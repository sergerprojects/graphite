import { invoke } from '@tauri-apps/api/core';
import { FRESH_START_KEY as START, LINK_DISMISSED_KEY as DISMISSED, startRecordingWithTitle, type CalendarEvent } from './calendar';
import { clearContinue } from './continue-meeting';
import { PENDING_FOLDER_KEY } from './folders';

const savedKey = (id: string) => 'graphiteLinkDismissed:' + id;

// A failed calendar start or Continue can leave intent behind. Clear it before
// dispatching the same start request used by the home and detail screens.
export async function startFreshNote(path: string | null, goHome: () => void) {
  await invoke('calendar_set_pending_event', { event: null });
  clearContinue();
  localStorage.removeItem(PENDING_FOLDER_KEY);
  startRecordingWithTitle('', path, goHome);
}

export function freshStart() {
  return Number(sessionStorage.getItem(START)) || null;
}

export function linkDismissed(id?: string) {
  return id ? localStorage.getItem(savedKey(id)) === '1' : sessionStorage.getItem(DISMISSED) === '1';
}

export function dismissLink(id?: string) {
  if (id) localStorage.setItem(savedKey(id), '1');
  else sessionStorage.setItem(DISMISSED, '1');
}

export function finishFreshNote(id: string) {
  try {
    if (freshStart() && linkDismissed()) dismissLink(id);
  } catch {
    // Storage limits must never interrupt saving or summary generation.
  } finally {
    sessionStorage.removeItem(START);
    sessionStorage.removeItem(DISMISSED);
  }
}

export function linkChoices(events: CalendarEvent[], start: number) {
  return events.filter(e => Date.parse(e.start) <= start && start < Date.parse(e.end));
}

export function isPlaceholderTitle(title: string) {
  return !title.trim() || title === '+ New Call' || /^Meeting (?:\d{2}(?:_\d{2}){5}|\d{4}-\d{2}-\d{2}_\d{2}-\d{2}-\d{2})$/.test(title.trim());
}
