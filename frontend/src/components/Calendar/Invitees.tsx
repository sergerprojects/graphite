'use client';

import { useEffect, useState } from 'react';
import type { CalendarAttendee } from '@/lib/calendar';
import { directory, lookupTitles, workEmails } from '@/lib/directory';

function initials(name: string) {
  const p = name.trim().split(/\s+/).filter(Boolean);
  return ((p[0]?.[0] ?? '?') + (p.length > 1 ? p[p.length - 1][0] : '')).toUpperCase();
}

/** "Acme" for @acme.com; public mail domains become "Guests". */
function orgOf(email: string) {
  const domain = email.split('@')[1]?.toLowerCase() ?? '';
  if (!domain || /^(gmail|yahoo|outlook|hotmail|icloud|proton)\./.test(domain)) return 'Guests';
  const sld = domain.split('.').slice(-2)[0];
  return sld.charAt(0).toUpperCase() + sld.slice(1);
}

export function Invitees({ attendees }: { attendees: CalendarAttendee[] }) {
  const key = workEmails(attendees.map(a => a.email)).join(',');
  return <InviteeList key={key} attendees={attendees} emails={key} />;
}

function InviteeList({ attendees, emails }: { attendees: CalendarAttendee[]; emails: string }) {
  const [titles, setTitles] = useState<Record<string, string>>({});
  const [status, setStatus] = useState<'idle'|'loading'|'empty'|'failed'|'large'>('idle');
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    let run = 0;
    const refresh = () => {
      const id = ++run;
      setTitles({});
      if (!emails || !directory()?.enabled) return setStatus('idle');
      const list = emails.split(',');
      if (list.length > 25 && !attempt) return setStatus('large');
      setStatus('loading');
      lookupTitles(list).then(result => {
        if (id !== run) return;
        setTitles(result);
        setStatus(Object.keys(result).length ? 'idle' : 'empty');
      }).catch(() => { if (id === run) setStatus('failed'); });
    };
    const changed = (e: StorageEvent) => {
      if (!e.key || e.key === 'graphite.directory.v1') refresh();
    };
    refresh();
    window.addEventListener('graphite-directory-change', refresh);
    window.addEventListener('storage', changed);
    return () => {
      run++;
      window.removeEventListener('graphite-directory-change', refresh);
      window.removeEventListener('storage', changed);
    };
  }, [emails, attempt]);

  const groups: Record<string, CalendarAttendee[]> = Object.create(null);
  for (const a of attendees) (groups[orgOf(a.email)] ||= []).push(a);
  return (
    <div className="mt-3 max-h-64 overflow-y-auto border-t border-gray-100 pt-2">
      {status !== 'idle' && <div role="status" className="mb-2 text-xs text-muted-foreground">
        {status === 'loading' && 'Checking Slack profiles…'}
        {status === 'empty' && 'No matching Slack titles found.'}
        {status === 'failed' && 'Check Slack in Settings → Connections. '}
        {(status === 'large' || status === 'failed') &&
          <button type="button" className="underline" onClick={() => setAttempt(n => n + 1)}>
            {status === 'large' ? 'Look up ' + emails.split(',').length + ' Slack profiles' : 'Retry'}
          </button>}
      </div>}
      {Object.entries(groups).map(([org, people]) => (
        <div key={org} className="mb-2">
          <div className="px-1 pb-1 text-xs font-medium text-gray-400">{org}</div>
          {people.map(a => (
            <div key={a.email} className="flex items-center gap-3 rounded-lg px-1 py-1.5">
              <span className="flex h-7 w-7 shrink-0 items-center justify-center rounded-full bg-gray-200 text-[11px] font-medium text-gray-600">
                {initials(a.name)}
              </span>
              <span className="min-w-0 break-words text-sm text-foreground">
                {a.name || a.email}
                {a.is_self && <span className="ml-1 text-gray-400">(you)</span>}
                {titles[a.email.trim().toLowerCase()] && <span className="block text-xs text-muted-foreground">
                  {titles[a.email.trim().toLowerCase()]}
                </span>}
              </span>
            </div>
          ))}
        </div>
      ))}
    </div>
  );
}
