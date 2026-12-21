'use client';

import { useLiveContent } from '@/lib/live-content';
import { useRef, useState } from 'react';
import { ArrowUpRight, LayoutGrid, Mail, Pencil, Plus, Trash2 } from 'lucide-react';
import { Dialog, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog';

export type Recipe = {
  id: string;
  name: string;
  prompt: string;
  action?: 'todos' | 'summary' | 'prep' | 'email' | 'slack';
  output?: 'email';
};

type Props = {
  disabled: boolean;
  hasNext: boolean;
  folderName?: string;
  onRun: (recipe: Recipe) => void;
  seed: string;
};

const key = 'graphite.home.recipes.v1';
const blank: Recipe = { id: '', name: '', prompt: '' };
const primary = 'inline-flex items-center justify-center gap-1 rounded-full bg-foreground px-3 py-2 text-xs font-medium text-background disabled:opacity-50';
const subtle = 'rounded-lg p-2 text-muted-foreground hover:bg-muted hover:text-foreground';
const field = 'w-full min-w-0 rounded-lg border bg-card px-3 py-2 text-sm font-normal focus-visible:outline-ring';

export function useRecipes(folder?: string): Recipe[] {
  const updates = useLiveContent()?.recipes;
  const originals: Recipe[] = [
    { id: 'todos', action: 'todos', name: 'This week’s to-dos', prompt: 'List my to-dos this week with owners and due dates. Separate other people’s tasks.' },
    { id: 'summary', action: 'summary', name: folder ? 'Summarize folder' : 'Summarize recent meetings', prompt: 'Summarize recent conversations, key decisions and open items.' },
    { id: 'prep', action: 'prep', name: 'Prep next meeting', prompt: 'Prepare a brief with relevant decisions, open items and questions for the next event on my calendar.' },
    { id: 'email', action: 'email', name: 'Draft email', prompt: 'Draft a concise follow-up email covering decisions and next steps.' },
    { id: 'slack', action: 'slack', name: 'Draft Slack message', prompt: 'Draft a short Slack update with decisions, next steps and owners.' },
    { id: 'decisions', name: 'Decision log', prompt: 'List confirmed decisions by date and explain what changed. Keep proposals separate and cite the meetings.' },
    { id: 'risks', name: 'What’s blocked?', prompt: 'Find unresolved blockers and dependencies. For each, identify who can help, the next step and any deadline. Flag missing details.' },
  ];
  if (!updates?.length) return originals;
  const recipes = new Map(originals.map(r => [r.id, r]));
  for (const { id, name, prompt, output } of updates) {
    if (id.startsWith('mine-') || !valid({ id, name, prompt, output })) continue;
    // Only a shipped action can select a calendar event or change meeting scope.
    const action = recipes.get(id)?.action;
    recipes.set(id, { id, name, prompt, action, output: action ? undefined : output });
  }
  return Array.from(recipes.values());
}

const byteLimit = (r: Recipe) => r.output === 'email' ? 1760 : 2000;
const bytes = (value: string) => new TextEncoder().encode(value).length;

function valid(r: Recipe) {
  return typeof r?.name === 'string' && r.name.trim() && r.name.length <= 80 &&
    typeof r.prompt === 'string' && r.prompt.trim() && r.prompt.length <= 1500 &&
    (r.output === undefined || r.output === "email") && bytes(r.prompt) <= byteLimit(r);
}

function load(): Recipe[] {
  const items = JSON.parse(localStorage.getItem(key) ?? '[]');
  const ids = new Set<string>();
  if (!Array.isArray(items)) throw Error();
  return items.map((r: Recipe) => {
    if (!valid(r) || typeof r.id !== 'string' || !r.id.startsWith('mine-') || ids.has(r.id)) throw Error();
    ids.add(r.id);
    // Personal recipes must never inherit privileged built-in actions from storage.
    return { id: r.id, name: r.name, prompt: r.prompt, output: r.output };
  });
}

export function RecipeLibrary({ disabled, hasNext, folderName, onRun, seed }: Props) {
  const trigger = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState('');
  const [mine, setMine] = useState<Recipe[]>([]);
  const [draft, setDraft] = useState<Recipe | null>(null);
  const [deleting, setDeleting] = useState(false);
  const [error, setError] = useState('');
  const [unavailable, setUnavailable] = useState(false);
  const defaults = useRecipes(folderName);
  function edit(item: Recipe | null) {
    setDraft(item);
    setDeleting(false);
    setError('');
  }
  function show() {
    edit(null);
    setQuery('');
    try { setMine(load()); setUnavailable(false); }
    catch { setMine([]); setUnavailable(true); }
    setOpen(true);
  }
  function persist() {
    if (!draft || unavailable) return;
    const others = mine.filter(r => r.id !== draft.id);
    let items = others;
    if (!deleting) {
      if (!valid(draft)) return;
      const name = draft.name.trim();
      if ([...others, ...defaults].some(r => r.name.toLowerCase() === name.toLowerCase())) {
        setError('Choose a different recipe name.');
        return;
      }
      items = [{ ...draft, id: draft.id || 'mine-' + crypto.randomUUID(), name, prompt: draft.prompt.trim() }, ...others];
    }
    try { localStorage.setItem(key, JSON.stringify(items)); }
    catch { setError('Couldn’t save changes on this device. Copy your prompt before closing.'); return; }
    setMine(items);
    setQuery('');
    edit(null);
  }
  const matches = (r: Recipe) => (r.name + ' ' + r.prompt).toLowerCase().includes(query.trim().toLowerCase());
  function list(title: string, items: Recipe[], custom: boolean) {
    const filtered = items.filter(matches);
    if (!filtered.length) return null;
    return <section>
      <h3 className="mb-1 px-2 text-xs font-semibold text-muted-foreground">{title}</h3>
      {filtered.map(r => {
        const blocked = r.action === 'prep' && !hasNext;
        return <div key={r.id} className="flex items-center gap-1 rounded-xl hover:bg-muted">
          <button type="button" className="flex min-w-0 flex-1 items-center gap-2 rounded-xl p-2 text-left disabled:opacity-60"
            aria-label={'Run ' + r.name} disabled={disabled || blocked}
            onClick={() => { setOpen(false); onRun(r); }}>
            <span className="min-w-0 flex-1 [overflow-wrap:anywhere]">
              <span className="block text-sm font-medium">{r.name}</span>
              <span className="line-clamp-2 text-xs leading-relaxed text-muted-foreground">{blocked ? 'No upcoming meeting on your calendar.' : r.prompt}</span>
            </span>
            {(r.output === 'email' || r.action === 'email') && <Mail aria-label="Email draft" size={15} className="shrink-0 text-ring" />}
            <ArrowUpRight size={15} aria-hidden className="shrink-0 text-muted-foreground" />
          </button>
          {custom && <button type="button" aria-label={'Edit ' + r.name} className={subtle} onClick={() => edit(r)}><Pencil size={15}/></button>}
        </div>;
      })}
    </section>;
  }
  return <>
    <button ref={trigger} type="button" aria-label="All recipes" aria-haspopup="dialog" aria-expanded={open} onClick={show}
      className="inline-flex items-center gap-1 rounded-full border px-2.5 py-1 text-xs text-foreground hover:bg-muted">
      <LayoutGrid size={13}/> All recipes
    </button>
    {open && <Dialog open onOpenChange={setOpen}>
      <DialogContent className="max-h-[90vh] w-[calc(100%-1.5rem)] gap-3 overflow-y-auto rounded-2xl bg-card p-4 text-foreground sm:p-5"
        onCloseAutoFocus={e => { e.preventDefault(); trigger.current?.focus(); }}
        onKeyDown={e => { if (e.key === 'Escape') e.stopPropagation(); }}
        onEscapeKeyDown={e => { if (draft) { e.preventDefault(); edit(null); } }}>
        <DialogTitle className="pr-6 text-lg font-semibold">{deleting ? 'Delete recipe?' : draft ? draft.id ? 'Edit recipe' : 'New recipe' : 'All recipes'}</DialogTitle>
        <DialogDescription className="[overflow-wrap:anywhere]">
          {deleting ? '“' + draft?.name + '” will be removed from this device.' : draft ? 'Save a reusable question on this device. Choose the folder and date range in Ask before running it.' :
            'Run a saved question across ' + (folderName || 'all folders') + '. Weekly to-dos always use this week.'}
        </DialogDescription>
        {unavailable && <p role="alert" className="text-xs text-red-700">Couldn’t load your recipes. Built-in recipes are still available.</p>}
        {error && <p role="alert" className="text-sm text-red-700">{error}</p>}
        {draft ? <form className="grid min-w-0 gap-3 text-sm" onSubmit={e => { e.preventDefault(); persist(); }}>
          {!deleting && <>
            <label className="grid gap-1 font-medium">Name<input autoFocus className={field} required maxLength={80} value={draft.name}
              onChange={e => setDraft({...draft, name: e.target.value})} placeholder="Weekly customer recap" /></label>
            <label className="grid gap-1 font-medium">Prompt<textarea className={field} required maxLength={1500} rows={5}
              placeholder="Summarize customer priorities and list open questions." value={draft.prompt} onChange={e => setDraft({...draft, prompt:e.target.value})}/></label>
            <span className="text-right text-xs text-muted-foreground">{draft.prompt.length} / 1500</span>
            <label className="grid gap-1 font-medium">Output<select className={field} value={draft.output ?? 'answer'}
              onChange={e => setDraft({...draft, output:e.target.value === 'email' ? 'email' : undefined})}>
              <option value="answer">Answer</option><option value="email">Email draft</option>
            </select></label>
            {bytes(draft.prompt) > byteLimit(draft) && <p role="alert" className="text-xs text-red-700">Shorten your prompt. Some characters use more space.</p>}
          </>}
          <div className="flex flex-wrap items-center gap-2">
            {draft.id && !deleting && <button type="button" className="inline-flex items-center gap-1 text-red-700" onClick={() => setDeleting(true)}><Trash2 size={14}/> Delete</button>}
            <button type="button" className={'ml-auto ' + subtle} onClick={() => deleting ? setDeleting(false) : edit(null)}>Cancel</button>
            <button className={primary} type="submit" disabled={!deleting && !valid(draft)}>{deleting ? 'Delete recipe' : 'Save recipe'}</button>
          </div>
        </form> : <>
          <div className="flex flex-wrap items-center gap-2">
            <input type="search" aria-label="Search recipes" className={field + ' flex-1 basis-44'} value={query} onChange={e => setQuery(e.target.value)} placeholder="Search recipes" />
            <button type="button" disabled={unavailable} className={primary} onClick={() => edit({...blank, prompt:seed})}><Plus size={14}/>New recipe</button>
          </div>
          {disabled && <p role="status" className="text-xs text-muted-foreground">Recipes can run when Ask is ready.</p>}
          <div className="min-w-0 space-y-3">
            {list('My recipes', mine, true)}
            {list('Built in', defaults, false)}
            {![...mine,...defaults].some(matches) && <p role="status" className="p-3 text-center text-sm text-muted-foreground">No matching recipes.</p>}
          </div>
        </>}
      </DialogContent>
    </Dialog>}
  </>;
}
