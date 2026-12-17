'use client';

import { useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { ChevronDown, ChevronUp, Copy, ExternalLink, Mail, Trash2 } from 'lucide-react';
import { getEventForMeeting } from '@/lib/calendar';

export const emailFormat = 'Write a plain-text email. Begin with Subject: and a short subject, then a blank line and the message. No recipient headers, invented details, quotes around the draft or commentary.';

export function splitEmail(answer: string) {
  const text = answer.trim().replace(/\r\n?/g, '\n');
  const match = text.match(/^(?:\*\*)?Subject\s*:\s*(?:\*\*)?([^\n]+)\n+([\s\S]+)$/i);
  return {
    to: '', cc: '', bcc: '',
    subject: match ? match[1].trim().replace(/\*\*$/, '').trim() : 'Meeting follow-up',
    body: (match?.[2] ?? text).trim(),
  };
}

const secondary = 'inline-flex items-center gap-1.5 rounded-full border px-3 py-1.5 text-xs hover:bg-muted disabled:opacity-50';
const row = 'flex min-w-0 items-center gap-3 border-b px-3 py-2 text-sm focus-within:border-ring';
const input = 'min-w-0 flex-1 bg-transparent text-foreground outline-none';

export function EmailComposer({ answer, meetingIds }: { answer: string; meetingIds: string[] }) {
  const [draft, setDraft] = useState(() => splitEmail(answer));
  const [more, setMore] = useState(false);
  const [collapsed, setCollapsed] = useState(false);
  const [confirm, setConfirm] = useState(false);
  const [discarded, setDiscarded] = useState(false);
  const [busy, setBusy] = useState(false);
  const [status, setStatus] = useState('');
  const [suggestions, setSuggestions] = useState<string[] | null>(null);
  const [loading, setLoading] = useState(false);
  const edit = (key: keyof typeof draft, value: string) => {
    setStatus('');
    setDraft(prev => ({ ...prev, [key]: value }));
  };
  const open = async () => {
    if (busy || !draft.body.trim()) return;
    setBusy(true);
    try {
      await invoke('open_email_draft', { ...draft });
      setStatus('Requested a draft in your mail app. Review it there before sending.');
    } catch (e) {
      setStatus(typeof e === 'string' ? e : 'Couldn’t open your mail app. Copy the draft instead.');
    } finally { setBusy(false); }
  };
  const suggest = async () => {
    setLoading(true);
    try {
      const events = await Promise.all(meetingIds.map(id => getEventForMeeting(id)));
      const emails = events.flatMap(e => e?.attendees ?? [])
        .filter(a => !a.is_self && a.response_status !== 'declined' && /^[^@\s,;]+@[^@\s,;]+$/.test(a.email))
        .map(a => a.email.toLowerCase());
      setSuggestions([...new Set(emails)]);
    } finally { setLoading(false); }
  };
  if (discarded) return <button className={secondary} onClick={() => setDiscarded(false)}>Recreate draft</button>;
  const addressed = [draft.to, draft.cc, draft.bcc].join(',').toLowerCase().split(',').map(s => s.trim());
  const available = suggestions?.filter(email => !addressed.includes(email));
  return <section aria-label="Email draft" className="rounded-xl border bg-card text-foreground">
    <div className="flex items-center gap-2 px-3 py-2">
      <Mail size={15} className="shrink-0 text-ring" />
      <button className="flex min-w-0 flex-1 items-center gap-2 text-left text-sm font-medium"
        aria-expanded={!collapsed} onClick={() => setCollapsed(!collapsed)}>
        <span className="truncate">{collapsed ? draft.subject || 'Email draft' : 'Email draft'}</span>
        {collapsed ? <ChevronDown size={14}/> : <ChevronUp size={14}/>}
      </button>
      {!collapsed && <button disabled={busy} aria-label="Discard draft" className="rounded p-1 hover:bg-muted" onClick={() => setConfirm(true)}><Trash2 size={15}/></button>}
    </div>
    {!collapsed && <>
      {confirm && <div className="flex flex-wrap items-center gap-2 bg-muted p-2 text-xs">
        Discard your edits?
        <button className={secondary} onClick={() => setConfirm(false)}>Keep editing</button>
        <button className={secondary} onClick={() => {
          setDraft(splitEmail(answer)); setStatus(''); setConfirm(false); setDiscarded(true); setSuggestions(null); setMore(false);
        }}>Discard edits</button>
      </div>}
      <div className={row}>
        <label className="flex min-w-0 flex-1 gap-3 text-muted-foreground">To
          <input className={input} aria-label="To" value={draft.to} onChange={e => edit('to', e.target.value)} placeholder="Email addresses, separated by commas" />
        </label>
        <button className="shrink-0 text-xs text-muted-foreground hover:underline" aria-expanded={more} onClick={() => setMore(!more)}>Cc / Bcc</button>
      </div>
      {(more || draft.cc || draft.bcc) && (['cc','bcc'] as const).map(k => <label className={row} key={k}>
        <span className="text-muted-foreground">{k === 'cc' ? 'Cc' : 'Bcc'}</span>
        <input className={input} value={draft[k]} onChange={e => edit(k, e.target.value)} />
      </label>)}
      {meetingIds.length > 0 && <div className="flex max-h-24 flex-wrap gap-1.5 overflow-y-auto px-3 pt-2 text-xs text-muted-foreground">
        {available === undefined ? <button className="hover:underline" disabled={loading} onClick={suggest}>{loading ? 'Checking invitees…' : 'Choose from meeting invitees'}</button>
          : available.length === 0 ? 'No more invitees available.' : available.map(email =>
            <button key={email} className="max-w-full truncate rounded-full border px-2 py-1 hover:bg-muted" onClick={() => edit('to', [draft.to.trim().replace(/,+$/, ''), email].filter(Boolean).join(', '))}>+ {email}</button>)}
      </div>}
      <label className={row}><span className="text-muted-foreground">Subject</span>
        <input className={input} value={draft.subject} onChange={e => edit('subject', e.target.value)} />
      </label>
      <textarea aria-label="Email body" value={draft.body} onChange={e => edit('body', e.target.value)}
        className="block min-h-32 w-full resize-y bg-transparent p-3 text-sm leading-relaxed focus-visible:outline-ring" rows={7}/>
      <div className="flex flex-wrap items-center gap-2 border-t p-3">
        <button className="inline-flex items-center gap-2 rounded-full bg-foreground px-3 py-2 text-xs font-medium text-background disabled:opacity-50"
          disabled={busy || !draft.body.trim()} onClick={open}><ExternalLink size={14}/>Open in Mail</button>
        <button className={secondary} onClick={async () => {
          try { await navigator.clipboard.writeText(draft.body); setStatus('Message copied.'); }
          catch { setStatus('Select the message and copy it manually.'); }
        }}><Copy size={13}/>Copy message</button>
        <span role="status" className="text-xs text-muted-foreground">{status || 'Review and send in your mail app.'}</span>
      </div>
    </>}
  </section>;
}
