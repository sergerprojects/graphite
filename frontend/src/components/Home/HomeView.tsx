'use client';

import { useEffect, useMemo, useState } from 'react';
import { usePathname, useRouter } from 'next/navigation';
import { useRecordingState } from '@/contexts/RecordingStateContext';
import { ChevronDown, FileText, Mic, RefreshCw, Video } from 'lucide-react';
import { openExternal } from '@/lib/chat';
import { HomeAsk } from './HomeAsk';
import { AddCalendarInvite } from '@/components/Calendar/AddCalendarInvite';
import {
  CalendarEvent,
  CalendarWeek,
  HomeMeeting,
  getCalendarWeek,
  getHomeMeetings,
  refreshCalendar,
  startRecordingForEvent,
} from '@/lib/calendar';

const REFRESH_MS = 60 * 1000;

const timeOf = (iso: string) => new Date(iso).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' });

function dayKey(d: Date) {
  return `${d.getFullYear()}-${d.getMonth()}-${d.getDate()}`;
}

function dayLabel(d: Date, now: Date) {
  const offset = Math.round((new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime() - new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime()) / 86_400_000);
  if (offset === 0) return 'Today';
  if (offset === 1) return 'Tomorrow';
  if (offset === -1) return 'Yesterday';
  return d.toLocaleDateString([], { weekday: 'long', month: 'short', day: 'numeric' });
}

export function agendaGroups(events: CalendarEvent[], now: Date) {
  const earlier: CalendarEvent[] = [];
  const days = new Map<string, CalendarEvent[]>();
  for (const e of [...events].sort((a,b) => Date.parse(a.start) - Date.parse(b.start))) {
    if (Date.parse(e.end) <= +now) {
      earlier.push(e);
      continue;
    }
    const start = new Date(e.start);
    const day = dayKey(start);
    const group = days.get(day) ?? [];
    group.push(e);
    days.set(day, group);
  }
  return { earlier, days: Array.from(days, ([key, items]) => ({
    key, label: dayLabel(new Date(items[0].start), now), events: items,
  })) };
}

function whoLine(names: string[]) {
  if (names.length === 0) return 'Me';
  const shown = names.slice(0, 2).join(', ');
  const rest = names.length - 2;
  return rest > 0 ? `${shown} & ${rest} other${rest === 1 ? '' : 's'}` : names.join(' & ');
}

/** Home: your whole calendar (today through next week) with notes status, then notes with no calendar event. */
export function HomeView() {
  const router = useRouter();
  const { isRecording } = useRecordingState();
  const pathname = usePathname();
  const [week, setWeek] = useState<CalendarWeek | null>(null);
  const [meetings, setMeetings] = useState<HomeMeeting[]>([]);
  const [now, setNow] = useState(() => new Date());
  const [refreshing, setRefreshing] = useState(false);
  const [refreshFailed, setRefreshFailed] = useState(false);

  useEffect(() => {
    let active = true;
    const refresh = async () => {
      const [w, saved] = await Promise.all([getCalendarWeek(), getHomeMeetings(200)]);
      if (!active) return;
      setWeek(w);
      setMeetings(saved);
      setNow(new Date());
    };
    refresh();
    const timer = setInterval(refresh, REFRESH_MS);
    return () => {
      active = false;
      clearInterval(timer);
    };
  }, []);

  const handleRefresh = async () => {
    setRefreshing(true);
    setRefreshFailed(false);
    try {
      setWeek(await refreshCalendar());
      setMeetings(await getHomeMeetings(200));
      setNow(new Date());
    } catch {
      setRefreshFailed(true);
    } finally {
      setRefreshing(false);
    }
  };

  const showAddedInvite = async () => {
    setWeek(await getCalendarWeek());
    setNow(new Date());
  };

  // Recordings per calendar event, newest first.
  const byEvent = useMemo(() => {
    const m = new Map<string, HomeMeeting[]>();
    for (const x of meetings) {
      if (!x.event_id) continue;
      m.set(x.event_id, [...(m.get(x.event_id) ?? []), x]);
    }
    return m;
  }, [meetings]);

  const { days, earlier } = useMemo(() => agendaGroups(week?.events ?? [], now), [week, now]);

  const orphanDays = useMemo(() => {
    const groups: { label: string; items: HomeMeeting[] }[] = [];
    const sorted = meetings.filter(m => !m.event_id).sort((a, b) => +new Date(b.when) - +new Date(a.when));
    for (const m of sorted) {
      const label = dayLabel(new Date(m.when), now);
      const last = groups[groups.length - 1];
      if (last && last.label === label) last.items.push(m);
      else groups.push({ label, items: [m] });
    }
    return groups;
  }, [meetings, now]);

  const isNow = (e: CalendarEvent) => +new Date(e.start) <= +now && +new Date(e.end) > +now;
  const next = days.flatMap(day => day.events).find(e => Date.parse(e.start) > +now);

  const open = (e: CalendarEvent) => {
    const linked = byEvent.get(e.id);
    if (linked && linked.length > 0) router.push(`/meeting-details?id=${linked[0].id}`);
    else router.push(`/event?id=${encodeURIComponent(e.id)}`);
  };

  const updated = week?.updated_at ? new Date(week.updated_at) : null;

  const rows = (events: CalendarEvent[]) => (
    <ul className="agenda-sheet">
      {events.map(e => {
        const linked = byEvent.get(e.id) ?? [];
        const people = e.attendees.filter(a => !a.is_self).map(a => a.name);
        const current = isNow(e);
        const soon = next?.id === e.id && Date.parse(e.start) - +now <= 30 * 60_000;
        const startLabel = linked.length ? 'Continue' : current ? 'Start now' : 'Transcribe';
        return (
          <li key={e.id} className="agenda-row" data-current={current}>
            <button className="agenda-info" onClick={() => open(e)} title={e.summary}>
              <span className="agenda-time">
                <time dateTime={e.start}>{timeOf(e.start)}</time>
                <time dateTime={e.end}>{timeOf(e.end)}</time>
              </span>
              <span className="min-w-0">
                <span className="agenda-title">{e.summary}</span>
                <span className="agenda-caption">
                  {current && <span className="mr-2 inline-flex items-center gap-1 font-medium text-emerald-700"><span className="h-1.5 w-1.5 rounded-full bg-emerald-600" />Now</span>}
                  {soon && <span className="mr-2 font-medium text-ring">In {Math.ceil((Date.parse(e.start) - +now)/60000)} min</span>}
                  {linked.length > 0 && <span className="mr-2 inline-flex items-center gap-1 font-medium text-ring"><FileText size={12} />{linked.length === 1 ? 'Notes' : linked.length + ' notes'}</span>}
                  {people.length > 0 && whoLine(people)}
                </span>
              </span>
            </button>
            <div className="agenda-actions">
              {(current || soon) && e.video_url && (
                <button className="agenda-action" title="Join without starting transcription" aria-label={`Join ${e.summary}`} onClick={() => void openExternal(e.video_url!)}>
                  <Video aria-hidden size={15} /><span>Join</span>
                </button>
              )}
              <button className="agenda-action" data-primary={current} disabled={isRecording}
                aria-label={`${startLabel} · ${e.summary}`}
                title={isRecording ? 'A meeting is already being transcribed' : startLabel + ' · ' + e.summary}
                onClick={() => void startRecordingForEvent(e, pathname, () => router.push('/'))}>
                <Mic aria-hidden size={15} /><span>{startLabel}</span>
              </button>
            </div>
          </li>
        );
      })}
    </ul>
  );

  return (
    <div className="agenda min-w-0 flex-1 overflow-y-auto bg-background">
      <div className="mx-auto max-w-[808px] px-[clamp(16px,5%,40px)] pb-28 pt-[clamp(24px,5vh,56px)]">
        <header className="mb-5 flex flex-wrap items-center justify-between gap-3">
          <h1 className="font-display text-[32px] font-semibold leading-tight tracking-tight">Coming up</h1>
          <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
            {updated && <span className="agenda-updated">Updated {updated.toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' })}</span>}
            {week?.can_add_by_link && <AddCalendarInvite onAdded={showAddedInvite} />}
            <button onClick={handleRefresh} disabled={refreshing} className="agenda-action"
              aria-label="Refresh calendar" title="Refresh calendar">
              <RefreshCw className={refreshing ? 'motion-safe:animate-spin' : ''} size={14} />
              <span>{refreshing ? 'Refreshing…' : 'Refresh'}</span>
            </button>
          </div>
        </header>
        <HomeAsk events={week?.events ?? []} />
        {week && !week.enabled && (
          <p className="mb-4 rounded-xl border border-amber-200 bg-amber-50 p-3 text-sm text-amber-900">
            Your calendar isn’t connected. <button className="underline" onClick={() => router.push('/settings#calendar')}>Open Calendar settings</button>
          </p>
        )}
        {(refreshFailed || (week?.enabled && week.error)) && (
          <p role="alert" className="mb-4 rounded-xl border border-amber-200 bg-amber-50 p-3 text-sm text-amber-900">
            Couldn’t refresh your calendar. {week?.error} {updated && 'Showing the last saved list.'}
          </p>
        )}
        {!week && <p role="status" className="text-sm text-muted-foreground">Loading your calendar…</p>}
        {week?.enabled && !days.length && !week.error && (
          <p className="py-4 text-sm text-muted-foreground">{updated || earlier.length ? 'No more meetings scheduled this week.' : 'Loading your calendar…'}</p>
        )}
        {earlier.length > 0 && days[0]?.label !== 'Today' && <Earlier events={earlier} rows={rows} />}
        {days.map((group,i) => (
          <section key={group.key} className="mb-6">
            <div className="agenda-section">
              <h2>{group.label}</h2>
              {(group.label === 'Today' || group.label === 'Tomorrow') && <span>{new Date(group.events[0].start).toLocaleDateString([], { month:'short', day:'numeric' })}</span>}
            </div>
            {rows(group.events)}
            {i === 0 && earlier.length > 0 && group.label === 'Today' && <Earlier events={earlier} rows={rows} />}
          </section>
        ))}
        {orphanDays.length > 0 && <h2 className="mb-3 mt-9 font-display text-2xl font-semibold">Unscheduled notes</h2>}
        {orphanDays.map(group => (
          <section key={group.label} className="mb-6">
            <div className="mb-2 text-sm text-gray-500">{group.label}</div>
            <ul>
              {group.items.map(m => (
                <li key={m.id}>
                  <button
                    className="flex w-full items-center gap-3 rounded-lg px-2 py-2.5 text-left hover:bg-white"
                    onClick={() => router.push(`/meeting-details?id=${m.id}`)}
                  >
                    <FileText size={16} className="shrink-0 text-muted-foreground" />
                    <div className="min-w-0 flex-1">
                      <div className="truncate text-[15px] text-gray-900">{m.title}</div>
                      {m.attendees.length > 0 && <div className="truncate text-xs text-gray-500">{whoLine(m.attendees)}</div>}
                    </div>
                    <div className="shrink-0 text-xs text-gray-500">{timeOf(m.when)}</div>
                  </button>
                </li>
              ))}
            </ul>
          </section>
        ))}
      </div>
    </div>
  );
}

function Earlier({ events, rows }: {events: CalendarEvent[]; rows: (events: CalendarEvent[]) => React.ReactNode}) {
  return (
    <details className="group my-3">
      <summary className="flex w-fit cursor-pointer list-none items-center gap-1 rounded-md py-1 text-xs font-medium text-muted-foreground hover:text-foreground">
        <ChevronDown size={14} className="-rotate-90 group-open:rotate-0 motion-safe:transition-transform" />
        Earlier today · {events.length}
      </summary>
      <div className="agenda-reveal mt-2">{rows(events)}</div>
    </details>
  );
}
