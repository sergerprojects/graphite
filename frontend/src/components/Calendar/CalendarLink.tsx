'use client';

import { useEffect, useRef, useState } from 'react';
import { CalendarPlus, Check, ChevronDown, X } from 'lucide-react';
import { invoke } from '@tauri-apps/api/core';
import { formatEventTime, type CalendarEvent } from '@/lib/calendar';
import { dismissLink, linkDismissed } from '@/lib/fresh-note';

interface Props {
  choices: CalendarEvent[];
  onLink: (event: CalendarEvent) => Promise<void>;
  meetingId?: string;
}

export function CalendarLink({ choices, onLink, meetingId }: Props) {
  const [hidden, setHidden] = useState(() => linkDismissed(meetingId));
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState(false);
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!open) return;
    const close = (e: MouseEvent) => {
      if (!ref.current?.contains(e.target as Node)) setOpen(false);
    };
    document.addEventListener('mousedown', close);
    return () => document.removeEventListener('mousedown', close);
  }, [open]);

  if (hidden || !choices.length) return null;
  const single = choices.length === 1 ? choices[0] : null;
  const link = async (event: CalendarEvent) => {
    if (busy) return;
    setBusy(true);
    setFailed(false);
    try {
      await onLink(event);
      setHidden(true);
    } catch {
      setFailed(true);
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="relative max-w-full" ref={ref} onKeyDown={e => {
      if (e.key === 'Escape' && open) { e.stopPropagation(); setOpen(false); }
    }}>
      <div className="inline-flex max-w-full items-center rounded-full border border-dashed border-lime-600 bg-lime-50 text-xs text-lime-900">
        <button type="button" disabled={busy} aria-expanded={single ? undefined : open}
          title={single ? formatEventTime(single) : undefined}
          className="flex min-w-0 items-center gap-1.5 rounded-full py-1.5 pl-3 pr-2 hover:bg-lime-100"
          onClick={() => single ? link(single) : setOpen(!open)}>
          <CalendarPlus className="h-3.5 w-3.5 shrink-0" />
          <span className="max-w-[320px] truncate">{busy ? 'Linking…' : single ? `Link to ${single.summary}?` : 'Link to a scheduled meeting'}</span>
          {single ? <Check className="h-4 w-4 shrink-0" /> : <ChevronDown className="h-4 w-4 shrink-0" />}
        </button>
        <button type="button" aria-label="Keep as a separate note" title="Keep as a separate note"
          className="shrink-0 rounded-full p-1.5 hover:bg-lime-100" disabled={busy}
          onClick={() => { setHidden(true); dismissLink(meetingId); }}>
          <X className="h-4 w-4" />
        </button>
      </div>
      {open && !single && (
        <div className="absolute left-0 top-full z-30 mt-1 max-h-56 w-80 max-w-[65vw] overflow-auto rounded-xl border bg-white p-1 shadow-lg">
          {choices.map(event => (
            <button type="button" key={event.id} disabled={busy} onClick={() => link(event)}
              className="block w-full rounded-lg px-3 py-2 text-left text-sm hover:bg-gray-50">
              {event.summary}<span className="block text-xs text-gray-500">{formatEventTime(event)}</span>
            </button>
          ))}
        </div>
      )}
      {failed && <span role="alert" className="ml-2 text-xs text-red-700">Couldn’t link. Try again.</span>}
    </div>
  );
}

export function SavedCalendarLink({ meetingId, onLinked }: { meetingId: string; onLinked: (title: string) => void }) {
  const [choices, setChoices] = useState<CalendarEvent[]>([]);
  useEffect(() => {
    let active = true;
    if (!linkDismissed(meetingId)) {
      invoke<CalendarEvent[]>('calendar_link_choices', { meetingId })
        .then(events => { if (active) setChoices(events); })
        .catch(() => {}); // Calendar suggestions must never block a saved note.
    }
    return () => { active = false; };
  }, [meetingId]);
  if (!choices.length) return null;
  return (
    <div className="shrink-0 self-start px-5 pt-3">
      <CalendarLink meetingId={meetingId} choices={choices} onLink={async event => {
        const title = await invoke<string>('calendar_attach_to_saved', { meetingId, event });
        setChoices([]);
        onLinked(title);
      }} />
    </div>
  );
}
