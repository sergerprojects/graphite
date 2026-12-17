'use client';

import { useEffect, useRef, useState } from 'react';
import { ArrowUp, ChevronDown, Clock3, Copy, Sparkles, X } from 'lucide-react';
import { RecipeLibrary, type Recipe } from './RecipeLibrary';
import { EmailComposer, emailFormat } from './EmailComposer';
import { useRouter } from 'next/navigation';
import { invoke } from '@tauri-apps/api/core';
import ReactMarkdown from 'react-markdown';
import { toast } from 'sonner';
import { type CalendarEvent } from '@/lib/calendar';
import { FOLDERS_CHANGED, listFolders, type Folder } from '@/lib/folders';
import { useMeetingAi } from '@/hooks/useMeetingAi';
import { ChatProviderConnection } from '@/components/AI/ChatProviderConnection';
import type { ChatTurn, MeetingAiProvider } from '@/lib/chat';

const ranges = { today: 'Today', week: 'This week', seven: 'Last 7 days', month: 'Last 30 days', all: 'All time' };
type Range = keyof typeof ranges;
type Source = { id: string; title: string; date: string; excerpt: string; snapshot_context?: boolean };
type Selection = { sources: Source[]; searched: number };
type Request = Selection & { question: string; email: boolean; provider: MeetingAiProvider };
type Reply = Request & { answer: string };
type Recent = { question: string; email?: boolean; range: Range; folder: string };
const historyKey = 'graphite.home.questions.v1';

export function bounds(range: Range, now: Date) {
  const start = new Date(now);
  start.setHours(0, 0, 0, 0);
  if (range === 'week') start.setDate(start.getDate() - (start.getDay() + 6) % 7);
  if (range === 'month' || range === 'seven') start.setDate(start.getDate() - (range === 'month' ? 29 : 6));
  return { since: range === 'all' ? null : start.toISOString(), until: now.toISOString() };
}

function recentQuestions(): Recent[] {
  try {
    return JSON.parse(localStorage.getItem(historyKey) ?? '[]').filter((r: Recent) =>
      typeof r?.question === 'string' && typeof r.folder === 'string' && Object.hasOwn(ranges, r.range)).slice(0, 10);
  } catch { return []; }
}

const chip = 'max-w-full rounded-full border border-gray-200 px-2.5 py-1 text-xs text-gray-700 hover:bg-gray-100 disabled:opacity-50';
const field = 'min-w-0 max-w-[45%] rounded-lg bg-transparent px-1 py-1 text-xs text-gray-700 hover:bg-gray-100';

export function HomeAsk({ events }: { events: CalendarEvent[] }) {
  const [mode, setMode] = useState<'idle' | 'open' | 'collapsed'>('idle');
  const [hint, setHint] = useState('Ask across saved meetings');
  const trigger = useRef<HTMLButtonElement>(null);
  const expanded = mode === 'open';
  const close = () => setMode('collapsed');
  useEffect(() => {
    if (mode === 'collapsed') trigger.current?.focus();
  }, [mode]);
  return (
    <div className="mb-6" onKeyDown={e => {
      if (expanded && e.key === 'Escape' && !e.defaultPrevented && !(e.target instanceof HTMLSelectElement)) {
        e.stopPropagation();
        close();
      }
    }}>
      {!expanded && (
        <button ref={trigger} onClick={() => setMode('open')} aria-expanded={false}
          className="flex w-full items-center gap-2.5 rounded-full border bg-card px-4 py-3 text-left text-sm text-muted-foreground hover:border-ring/50 motion-safe:transition-colors">
          <Sparkles size={16} className="text-ring" />{hint}<ChevronDown className="ml-auto" size={15} />
        </button>
      )}
      {mode !== 'idle' && <div hidden={!expanded} className={expanded ? 'agenda-reveal' : ''}>
        <Conversation events={events} expanded={expanded} close={close} onHint={setHint} />
      </div>}
    </div>
  );
}

function Conversation({ events, expanded, close, onHint }: {
  events: CalendarEvent[]; expanded: boolean; close: () => void; onHint: (hint: string) => void;
}) {
  const router = useRouter();
  const { provider, connection, label, loading } = useMeetingAi();
  const [folders, setFolders] = useState<Folder[]>([]);
  const [folder, setFolder] = useState('');
  const [range, setRange] = useState<Range>('month');
  const [recent, setRecent] = useState(recentQuestions);
  const [showRecent, setShowRecent] = useState(false);
  const [input, setInput] = useState('');
  const [emailMode, setEmailMode] = useState(false);
  const [busy, setBusy] = useState(false);
  const [review, setReview] = useState<Request | null>(null);
  const [answers, setAnswers] = useState<Reply[]>([]);
  const [error, setError] = useState('');
  const scroller = useRef<HTMLDivElement>(null);
  const editor = useRef<HTMLInputElement>(null);
  const generation = useRef(0);
  const selected = folders.find(f => f.id === folder);
  const ready = !busy && !review && !!provider && connection.status === 'ready';
  const next = events.find(e => Date.parse(e.start) > Date.now());
  const last = answers.at(-1);
  useEffect(() => {
    onHint(busy ? 'Working on your question…' : review ? 'Review before sending' :
      error ? 'Review Ask' : input ? 'Resume draft' : last ? 'Continue chat' : 'Ask across saved meetings');
  }, [busy, review, error, input, last, onHint]);
  const panel = useRef<HTMLElement>(null);
  useEffect(() => {
    if (expanded) {
      if (editor.current?.disabled) panel.current?.querySelector<HTMLButtonElement>('button')?.focus();
      else editor.current?.focus();
    }
  }, [expanded]);
  const reset = () => {
    generation.current++;
    setBusy(false); setEmailMode(false); setReview(null); setAnswers([]); setInput(''); setError(''); setShowRecent(false);
  };
  useEffect(() => {
    let live = true;
    const load = () => listFolders().then(list => { if (live) setFolders(list); }).catch(() => {
      if (live) setError('Couldn’t load folders. Refresh Home and try again.');
    });
    void load();
    window.addEventListener(FOLDERS_CHANGED, load);
    return () => { live = false; generation.current++; window.removeEventListener(FOLDERS_CHANGED, load); };
  }, []);
  useEffect(() => { reset(); }, [provider]);
  useEffect(() => {
    if (scroller.current) {
      const box = scroller.current;
      const item = box.lastElementChild;
      if (answers.at(-1)?.email && item && !busy) {
        box.scrollTop += item.getBoundingClientRect().top - box.getBoundingClientRect().top;
      } else box.scrollTop = box.scrollHeight;
    }
  }, [answers, busy]);
  const saveRecent = (items: Recent[]) => {
    setRecent(items);
    try { localStorage.setItem(historyKey, JSON.stringify(items)); }
    catch { toast.error('Couldn’t save recent questions on this device.'); }
  };
  const answer = async (request: Request, scope: Range, fresh = false) => {
    const mine = generation.current;
    if (provider !== request.provider || !request.sources.length) return;
    setBusy(true); setReview(null); setError('');
    const history: ChatTurn[] = (fresh ? [] : answers.slice(-2))
      .filter(a => a.provider === provider && (provider === 'local' || !a.sources.some(s => s.snapshot_context)))
      .flatMap(a => [
      { role: 'user', text: a.question }, { role: 'assistant', text: a.answer },
    ]);
    try {
      const question = request.email ? request.question + '\n' + emailFormat : request.question;
      const text = await invoke<string>('home_answer', { provider, question, sources: request.sources, history });
      if (mine !== generation.current) return;
      if (!text.trim()) throw new Error();
      setAnswers([...(fresh ? [] : answers), { ...request, answer: text }]);
      setInput(''); setEmailMode(false);
      saveRecent([{ question: request.question, email: request.email, range: scope, folder }, ...recent.filter(q => q.question !== request.question)].slice(0, 10));
    } catch (e) {
      if (mine === generation.current) setError(typeof e === 'string' ? e : 'No answer returned. Try again or check Settings → AI Setup.');
    } finally {
      if (mine === generation.current) setBusy(false);
    }
  };
  const ask = async (value: string, scope = range, query = value, reuse = false, email = false) => {
    const question = value.trim();
    if (!ready || !provider || !question) return;
    if (new TextEncoder().encode(question + (email ? '\n' + emailFormat : '')).length > 2000) {
      setError('Please shorten the question before running it.'); return;
    }
    if (folder && !selected) { setError('Choose an available folder first.'); return; }
    if (scope !== range) { reset(); setRange(scope); }
    const mine = generation.current;
    setBusy(true); setShowRecent(false); setInput(question); setEmailMode(email); setError('');
    try {
      const result = reuse && last ? last : await invoke<Selection>('home_sources', {
        query: query.trim(), folder: folder || null, ...bounds(scope, new Date()),
      });
      if (mine !== generation.current) return;
      if (!result.sources.length) { setError('No saved meeting text here. Try a different folder or date range.'); return; }
      const request = { question, email, provider, sources: result.sources, searched: result.searched };
      if (provider === 'local') await answer(request, scope, scope !== range);
      else setReview(request);
    } catch {
      if (mine === generation.current) setError('Couldn’t search saved meetings. Try a shorter date range.');
    } finally {
      if (mine === generation.current) setBusy(false);
    }
  };
  const prep = () => {
    if (!next) return;
    const people = next.attendees.filter(a => !a.is_self).map(a => a.name).join(', ');
    void ask('Prepare a brief for ' + next.summary + (people ? ' with ' + people : '') +
      '. Include relevant decisions, open items and questions. Say if there is no prior context.', range, next.summary + ' ' + people);
  };
  const runRecipe = (recipe: Recipe) => {
    switch (recipe.action) {
      case 'todos': return void ask(recipe.prompt, 'week', 'action items next steps due owner follow up');
      case 'summary': return void ask(recipe.prompt, range, '');
      case 'prep': return prep();
      case 'email':
      case 'slack':
        return void ask(recipe.prompt + (last ? ' Base it on the last answer.' : ''), range, '', !!last, recipe.action === 'email');
      default: return void ask(recipe.prompt, range, recipe.prompt, false, recipe.output === 'email');
    }
  };
  return (
    <section ref={panel} aria-label="Ask saved meetings" className="min-w-0 rounded-[14px] border bg-card p-3">
      <div className="flex flex-wrap items-center gap-2 px-1 text-sm font-medium text-gray-900">
        <Sparkles size={15} className="text-ring" /> Ask your meetings
        <button className="ml-auto rounded-lg p-1 hover:bg-gray-100" title="Recent questions" aria-label="Recent questions" aria-expanded={showRecent} onClick={() => setShowRecent(!showRecent)}><Clock3 size={16} /></button>
        {answers.length > 0 && <button className={chip} onClick={reset}>New chat</button>}
        <button aria-label="Close Ask" className="rounded-lg p-1 hover:bg-gray-100" onClick={close}><X size={16} /></button>
      </div>
      {showRecent && <div className="my-2 max-h-44 overflow-auto rounded-xl bg-gray-50 p-2 text-xs text-gray-700">
        {recent.length === 0 ? 'No recent questions.' : <>
          <button className="mb-1 underline" onClick={() => saveRecent([])}>Clear history</button>
          {recent.map(q => <button key={q.question} disabled={busy} className="block w-full truncate rounded-md p-1 text-left hover:bg-gray-100" onClick={() => {
            reset(); setRange(q.range); setFolder(q.folder); setInput(q.question); setEmailMode(q.email === true); editor.current?.focus();
          }}>{q.question}</button>)}
        </>}
      </div>}
      <div className="my-2 flex items-center gap-1">
        <select disabled={busy || !!review} className={field} aria-label="Folder" value={folder} onChange={e => { reset(); setFolder(e.target.value); }}>
          <option value="">All folders</option>
          {folder && !selected && <option value={folder}>Folder unavailable</option>}
          {folders.map(f => <option key={f.id} value={f.id}>{f.name}</option>)}
        </select>
        <select disabled={busy || !!review} className={field} aria-label="Date range" value={range} onChange={e => { reset(); setRange(e.target.value as Range); }}>
          {Object.entries(ranges).map(([key, title]) => <option key={key} value={key}>{title}</option>)}
        </select>
      </div>
      <div ref={scroller} className={`space-y-4 overflow-y-auto text-sm text-gray-900 [overflow-wrap:anywhere] ${last?.email ? "max-h-[max(30rem,62vh)]" : "max-h-[42vh]"}`}>
        {answers.map((a,i) => <article key={i} className="space-y-2 px-1 pb-2">
          <p className="ml-auto w-fit max-w-[90%] rounded-xl bg-gray-100 px-3 py-2">{a.question}</p>
          {a.email ? <EmailComposer answer={a.answer} meetingIds={a.sources.map(s => s.id)} /> :
          <div className="leading-relaxed [&_ul]:ml-4 [&_ul]:list-disc [&_ol]:ml-4 [&_ol]:list-decimal [&_p]:mb-2">
            <ReactMarkdown skipHtml components={{ img: () => null, a: ({children}) => <span>{children}</span> }}>{a.answer}</ReactMarkdown>
          </div>}
          <details className="text-xs text-gray-600">
            <summary className="cursor-pointer">{a.searched === 1 ? '1 meeting used' : a.sources.length + ' of ' + a.searched + ' meetings used'}</summary>
            {a.sources.map((s,index) => <button key={s.id} className="block py-1 text-left underline" onClick={() => router.push('/meeting-details?id=' + encodeURIComponent(s.id))}>[{index+1}] {s.title} · {new Date(s.date).toLocaleDateString()}</button>)}
          </details>
          {!a.email && <button className={chip} onClick={() => navigator.clipboard.writeText(a.answer).then(() => toast.success('Copied'), () => toast.error('Couldn’t copy. Select the text instead.'))}><Copy size={12} className="mr-1 inline" />Copy</button>}
        </article>)}
      </div>
      {review && <div className="my-2 rounded-xl bg-gray-50 p-3 text-xs text-gray-700">
        <p>Send your question, recent chat and these excerpts to {label}? Review the {review.sources.length} selected meetings below.</p>
        <div className="my-2 max-h-44 overflow-auto">{review.sources.map(s => <details key={s.id}>
          <summary className="cursor-pointer py-1">{s.title} · {new Date(s.date).toLocaleDateString()}</summary>
          <p className="whitespace-pre-wrap [overflow-wrap:anywhere]">{s.excerpt}</p>
        </details>)}</div>
        <button className={chip} onClick={() => void answer(review, range)}>Send to {label}</button>{' '}
        <button className={chip} onClick={() => setReview(null)}>Cancel</button>
      </div>}
      {!review && <div className="mb-3 flex flex-wrap gap-1.5">
        {input.trim() && !emailMode && <button className={chip} disabled={!ready}
          onClick={() => void ask(input, range, input, !!last, true)}>Use prompt for email</button>}
        {!last ? <>
          <button className={chip} disabled={!ready} onClick={() => void ask('List my to-dos this week with owners and due dates. Separate other people’s tasks.', 'week', 'action items next steps due owner follow up')}>This week’s to-dos</button>
          <button className={chip} disabled={!ready} onClick={() => void ask('Summarize recent conversations, key decisions and open items.', range, '')}>{selected ? 'Summarize folder' : 'Summarize recent meetings'}</button>
          <button className={chip} disabled={!ready || !next} title={next?.summary ?? 'No upcoming meeting'} onClick={prep}>Prep next meeting</button>
        </> : (['Slack message','email'] as const).map(kind => <button key={kind} className={chip} disabled={!ready} onClick={() => void ask('Draft a concise follow-up ' + kind + ' based on the last answer. Include next steps.', range, '', true, kind === 'email')}>Draft {kind}</button>)}
        <RecipeLibrary disabled={!ready} hasNext={!!next} folderName={selected?.name} seed={input || last?.question || ''} onRun={runRecipe} />
      </div>}
      <form onSubmit={e => { e.preventDefault(); void ask(input,range,last ? last.question + ' ' + input : input, false, emailMode); }} className="flex items-center gap-2 rounded-xl border border-gray-200 px-3 py-1.5 focus-within:border-ring">
        {emailMode && <button type="button" className={chip} disabled={busy || !!review} onClick={() => setEmailMode(false)} aria-label="Switch to regular answer">Email ×</button>}
        <input ref={editor} maxLength={1500} className="min-w-0 flex-1 bg-transparent text-sm text-gray-900 outline-none" placeholder={last ? 'Ask a follow-up…' : 'Ask across saved meetings…'} value={input} onChange={e => setInput(e.target.value)} disabled={busy || !!review} />
        <button type="submit" aria-label="Ask" className="rounded-full bg-gray-900 p-2 text-white disabled:opacity-40" disabled={!ready || !input.trim()}><ArrowUp size={15} /></button>
      </form>
      <div className="mt-2 px-1 text-xs text-gray-500" role="status">
        {busy ? 'Working on your question…' : loading || connection.status === 'checking' ? 'Checking AI…' :
          !provider || (provider === 'local' && !ready && !review) ? <button className="underline" onClick={() => router.push('/settings#ai-setup')}>Choose or download a model in Settings → AI Setup</button> :
          provider !== 'local' && connection.status !== 'ready' ? <ChatProviderConnection provider={provider} connection={connection} /> :
          label + ' · Up to 16 meetings per answer · Recent questions stay on this device'}
      </div>
      {error && <p role="alert" className="mt-2 text-xs text-red-700">{error}</p>}
    </section>
  );
}
