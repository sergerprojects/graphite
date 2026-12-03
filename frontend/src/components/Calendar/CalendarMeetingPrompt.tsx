'use client';

import { useEffect, useRef } from 'react';
import { listen } from '@tauri-apps/api/event';
import { invoke } from '@tauri-apps/api/core';
import { usePathname, useRouter } from 'next/navigation';
import { toast } from 'sonner';
import { CALENDAR_TOASTER_ID } from '@/components/Calendar/CalendarAlertLayer';
import { RecordingStatus, useRecordingState } from '@/contexts/RecordingStateContext';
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

type RecordRequest = {
  event: CalendarEvent | null;
  title: string;
  resume?: boolean;
};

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
  const { isRecording, status } = useRecordingState();
  const canResume = !isRecording && status === RecordingStatus.IDLE;

  // Keep latest values for the long-lived listener.
  const pathnameRef = useRef(pathname);
  const isRecordingRef = useRef(isRecording);
  const canResumeRef = useRef(canResume);
  pathnameRef.current = pathname;
  isRecordingRef.current = isRecording;
  canResumeRef.current = canResume;

  // "X is starting" toasts we have on screen. Once a recording is running (or the
  // user has joined the call) they are stale: nothing left to start.
  const shownRef = useRef<Set<string>>(new Set());
  const clearStartPrompts = () => {
    shownRef.current.forEach((id) => toast.dismiss(id));
    shownRef.current.clear();
    toast.dismiss('calendar-adhoc-call');
  };
  // Calendar switching keeps the old queue behavior. A reconnect separately
  // waits until the first part is saved and the old transcript is cleared.
  const queuedRef = useRef<(RecordRequest & { at: number }) | null>(null);
  const startRequest = async (request: RecordRequest) => {
    const goHome = () => router.push('/');
    if (request.resume) {
      if (!request.event || !canResumeRef.current) return;
      const claimed = await invoke<boolean>('calendar_claim_resume', { eventId: request.event.id }).catch(() => false);
      if (!claimed || !canResumeRef.current) return;
    }
    if (request.event) {
      toast.dismiss(`calendar-${request.event.id}`);
      startRecordingForEvent(request.event, pathnameRef.current, goHome);
    } else if (request.title) {
      startRecordingWithTitle(request.title, pathnameRef.current, goHome);
    }
  };
  useEffect(() => {
    if (isRecording) {
      clearStartPrompts();
      // A new recording took precedence over a queued reconnect.
      if (queuedRef.current?.resume && status === RecordingStatus.RECORDING) {
        queuedRef.current = null;
      }
      return;
    }
    const request = queuedRef.current;
    if (!request) return;
    if (Date.now() - request.at >= 90_000 || (request.resume && status === RecordingStatus.ERROR)) {
      queuedRef.current = null;
      return;
    }
    if (request.resume && !canResume) return;
    queuedRef.current = null;
    void startRequest(request);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [isRecording, status, canResume]);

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
          toasterId: CALENDAR_TOASTER_ID,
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
          toasterId: CALENDAR_TOASTER_ID,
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
          toasterId: CALENDAR_TOASTER_ID,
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

      const unlistenRequest = await listen<RecordRequest>(
        CALENDAR_RECORD_REQUEST_EVENT,
        ({ payload }) => {
          if (!payload) return;
          if (isRecordingRef.current || (payload.resume && !canResumeRef.current)) {
            queuedRef.current = { ...payload, at: Date.now() };
            return;
          }
          void startRequest(payload);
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
