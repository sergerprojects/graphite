'use client';

import { useEffect, useRef } from 'react';
import { listen } from '@tauri-apps/api/event';
import { usePathname, useRouter } from 'next/navigation';
import { toast } from 'sonner';
import { useRecordingState } from '@/contexts/RecordingStateContext';
import {
  CALENDAR_ADHOC_CALL_EVENT,
  CALENDAR_HOP_EVENT,
  CALENDAR_MEETING_STARTING_EVENT,
  CALENDAR_RECORD_REQUEST_EVENT,
  CalendarEvent,
  dismissCalendarEvent,
  formatEventTime,
  hopToMeeting,
  startRecordingForEvent,
  startRecordingWithTitle,
} from '@/lib/calendar';

/**
 * Listens for Rust calendar/auto-record events:
 * - `calendar-meeting-starting`: non-blocking "Record" prompt (poller or join).
 * - `calendar-adhoc-call`: "Record this call?" prompt for unmatched calls.
 * - `calendar-record-request`: start now (tray event click or auto mode),
 *   through the same start flow as the Record button.
 * Renders nothing.
 */
export function CalendarMeetingPrompt() {
  const pathname = usePathname();
  const router = useRouter();
  const { isRecording } = useRecordingState();

  // Keep latest values for the long-lived listener.
  const pathnameRef = useRef(pathname);
  const isRecordingRef = useRef(isRecording);
  pathnameRef.current = pathname;
  isRecordingRef.current = isRecording;

  // "X is starting" toasts we have on screen. Once a recording is running (or the
  // user has joined the call) they are stale: nothing left to start.
  const shownRef = useRef<Set<string>>(new Set());
  const clearStartPrompts = () => {
    shownRef.current.forEach((id) => toast.dismiss(id));
    shownRef.current.clear();
    toast.dismiss('calendar-adhoc-call');
  };
  // A start request that arrives while the previous recording is still winding down (moving on to
  // the next meeting) waits here and starts the moment that recording is over.
  const queuedRef = useRef<{ event: CalendarEvent | null; title: string; at: number } | null>(null);
  useEffect(() => {
    if (isRecording) {
      clearStartPrompts();
      return;
    }
    const q = queuedRef.current;
    queuedRef.current = null;
    if (q && Date.now() - q.at < 90_000) {
      if (q.event) startRecordingForEvent(q.event, pathnameRef.current, () => router.push('/'));
      else startRecordingWithTitle(q.title, pathnameRef.current, () => router.push('/'));
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [isRecording]);

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let cancelled = false;

    (async () => {
      const goHome = () => router.push('/');

      const unlistenStarting = await listen<{ event: CalendarEvent }>(CALENDAR_MEETING_STARTING_EVENT, ({ payload }) => {
        const event = payload?.event;
        if (!event || isRecordingRef.current) return;

        const attendeeCount = event.attendees?.length ?? 0;
        shownRef.current.add(`calendar-${event.id}`);
        toast(`${event.summary} is starting`, {
          id: `calendar-${event.id}`,
          description: `${formatEventTime(event)}${attendeeCount > 0 ? ` · ${attendeeCount} attendee${attendeeCount === 1 ? '' : 's'}` : ''}`,
          duration: 10 * 60 * 1000,
          action: {
            label: 'Start',
            onClick: () => {
              startRecordingForEvent(event, pathnameRef.current, goHome);
            },
          },
          cancel: {
            label: 'Dismiss',
            onClick: () => {
              dismissCalendarEvent(event.id);
            },
          },
        });
      });

      const unlistenHop = await listen<{ event: CalendarEvent; from: string }>(CALENDAR_HOP_EVENT, ({ payload }) => {
        const event = payload?.event;
        if (!event) return;
        toast(`${event.summary} is starting`, {
          id: `calendar-hop-${event.id}`,
          description: `Switch your notes from ${payload.from}? ${payload.from} is saved first.`,
          duration: 10 * 60 * 1000,
          action: {
            label: 'Switch',
            onClick: () => {
              hopToMeeting(event).catch((e) => toast.error('Could not switch', { description: String(e) }));
            },
          },
          cancel: {
            label: 'Stay',
            onClick: () => {
              dismissCalendarEvent(event.id);
            },
          },
        });
      });

      const unlistenAdhoc = await listen<{ title: string }>(CALENDAR_ADHOC_CALL_EVENT, ({ payload }) => {
        const title = payload?.title;
        if (!title || isRecordingRef.current) return;
        toast('Take notes on this call?', {
          id: 'calendar-adhoc-call',
          description: title,
          duration: 2 * 60 * 1000,
          action: {
            label: 'Start',
            onClick: () => startRecordingWithTitle(title, pathnameRef.current, goHome),
          },
          cancel: { label: 'Dismiss', onClick: () => {} },
        });
      });

      const unlistenRequest = await listen<{ event: CalendarEvent | null; title: string }>(
        CALENDAR_RECORD_REQUEST_EVENT,
        ({ payload }) => {
          if (!payload) return;
          if (isRecordingRef.current) {
            queuedRef.current = { event: payload.event, title: payload.title, at: Date.now() };
            return;
          }
          if (payload.event) {
            toast.dismiss(`calendar-${payload.event.id}`);
            startRecordingForEvent(payload.event, pathnameRef.current, goHome);
          } else if (payload.title) {
            startRecordingWithTitle(payload.title, pathnameRef.current, goHome);
          }
        }
      );

      const unlistenJoined = await listen<{ id: string }>('calendar-meeting-joined', ({ payload }) => {
        if (payload?.id) {
          toast.dismiss(`calendar-${payload.id}`);
          shownRef.current.delete(`calendar-${payload.id}`);
        }
        toast.dismiss('calendar-adhoc-call');
      });

      const fns = [unlistenStarting, unlistenHop, unlistenAdhoc, unlistenRequest, unlistenJoined];
      if (cancelled) fns.forEach(fn => fn());
      else unlisten = () => fns.forEach(fn => fn());
    })();

    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, [router]);

  return null;
}
