'use client';

import { useEffect, useId, useRef, useState } from 'react';
import { Check, ChevronDown, ChevronRight, Folder as FolderIcon, Plus, X } from 'lucide-react';
import { Folder, FOLDERS_CHANGED, createFolder, listFolders } from '@/lib/folders';

interface Props {
  active: string | null;
  onChange: (id: string | null) => void;
  counts: ReadonlyMap<string, number>;
  total: number;
  folderTarget?: string | null;
  overFolders?: boolean;
}

const KEY = 'graphite.sidebar.foldersOpen';

export function FolderBar({ active, onChange, counts, total, folderTarget, overFolders = false }: Props) {
  const [folders, setFolders] = useState<Folder[]>([]);
  const [expanded, setExpanded] = useState(false);
  const visible = expanded || overFolders;
  const [adding, setAdding] = useState(false);
  const [saving, setSaving] = useState(false);
  const [name, setName] = useState('');
  const [error, setError] = useState('');
  const listId = useId();
  const selected = folders.find(f => f.id === active);
  const selectedRow = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    try { setExpanded(localStorage.getItem(KEY) !== 'false'); } catch { setExpanded(true); }
  }, []);

  const toggle = () => {
    setExpanded(!expanded);
    try { localStorage.setItem(KEY, String(!expanded)); } catch { /* Session only. */ }
  };

  useEffect(() => {
    let revision = 0;
    const load = async () => {
      const request = ++revision;
      try {
        const next = await listFolders();
        if (request !== revision) return;
        setFolders(next);
        if (active && !next.some(f => f.id === active)) onChange(null);
      } catch {
        // Keep the last good list and its selection during a failed refresh.
      }
    };
    void load();
    window.addEventListener(FOLDERS_CHANGED, load);
    return () => {
      ++revision;
      window.removeEventListener(FOLDERS_CHANGED, load);
    };
  }, [active, onChange]);

  useEffect(() => {
    if (expanded && selected) selectedRow.current?.scrollIntoView({ block: 'nearest' });
  }, [expanded, selected?.id]);

  const cancel = () => {
    setAdding(false);
    setName('');
    setError('');
  };

  const add = async () => {
    if (saving || !name.trim()) return;
    setError('');
    setSaving(true);
    try {
      const f = await createFolder(name.trim());
      cancel();
      onChange(f.id);
    } catch (e) {
      setError(typeof e === 'string' ? e : 'Could not create the folder.');
    } finally {
      setSaving(false);
    }
  };

  const icon = 'grid h-7 w-7 shrink-0 place-items-center rounded-md text-gray-500 hover:bg-gray-100 hover:text-gray-900';
  const row = (id: string | null, label: string, count: number) => (
    <button key={id ?? 'all'} type="button" ref={id === active ? selectedRow : undefined}
      data-folder-drop={id ?? undefined} data-folder-name={id ? label : undefined}
      aria-pressed={id === active} title={label} onClick={() => onChange(id)}
      className={`flex w-full items-center gap-2 rounded-lg px-2 py-1.5 text-left text-sm ${id && folderTarget === id ? 'ring-2 ring-inset ring-ring bg-ring/10' : id === active ? 'bg-[#86133a]/[0.07] font-medium text-[#86133a] dark:bg-[#e48fa6]/10 dark:text-[#e48fa6]' : 'text-gray-700 hover:bg-gray-50'}`}>
      <FolderIcon aria-hidden className="h-3.5 w-3.5 shrink-0 text-gray-500" />
      <span className="min-w-0 flex-1 truncate">{label}</span>
      <span className="shrink-0 text-xs tabular-nums text-gray-500">{count}</span>
    </button>
  );

  return (
    <section data-folder-area="" aria-label="Folders" className="mx-3 flex min-h-8 max-h-[40%] shrink-0 flex-col border-b border-stone-100">
      <div className="flex shrink-0 items-center gap-0.5 pb-1">
        <button type="button" aria-controls={listId} aria-expanded={visible}
          aria-label={expanded ? 'Collapse folders' : 'Expand folders'}
          title={selected?.name ?? 'Folders'} onClick={toggle}
          className="flex h-7 min-w-0 flex-1 items-center gap-1 rounded-md px-1.5 text-xs font-medium text-gray-600 hover:bg-gray-100">
          {expanded ? <ChevronDown aria-hidden className="h-4 w-4 shrink-0" /> : <ChevronRight aria-hidden className="h-4 w-4 shrink-0" />}
          <span className="truncate">{selected?.name ?? 'Folders'}</span>
          {selected && <span className="shrink-0 tabular-nums text-gray-500">{counts.get(selected.id) ?? 0}</span>}
        </button>
        {active && <button type="button" aria-label="Clear folder filter" title="Show all notes" onClick={() => onChange(null)} className={icon}><X className="h-3.5 w-3.5" /></button>}
        <button type="button" aria-label="New folder" title="New folder" onClick={() => setAdding(true)} className={icon}><Plus className="h-4 w-4" /></button>
      </div>
      {adding && (
        <form className="mb-1 shrink-0" onSubmit={e => { e.preventDefault(); void add(); }}>
          <div className="flex items-center">
            <input autoFocus aria-label="Folder name" value={name} disabled={saving}
              onChange={e => setName(e.target.value)}
              onKeyDown={e => { if (e.key === 'Escape') cancel(); }}
              placeholder="Folder name"
              className="min-w-0 flex-1 rounded-md border border-gray-300 bg-transparent px-2 py-1 text-xs" />
            <button aria-label="Create folder" disabled={saving || !name.trim()} type="submit" className={icon}><Check className="h-4 w-4" /></button>
            <button aria-label="Cancel new folder" disabled={saving} type="button" onClick={cancel} className={icon}><X className="h-4 w-4" /></button>
          </div>
          {error && <div role="alert" className="mt-1 break-words text-xs text-red-600">{error}</div>}
        </form>
      )}
      <div id={listId} hidden={!visible} className="custom-scrollbar min-h-0 max-h-48 overflow-y-auto overflow-x-hidden overscroll-contain">
        {visible && folders.length > 0 && (
          <>
            {row(null, 'All notes', total)}
            {folders.map(f => row(f.id, f.name, counts.get(f.id) ?? 0))}
          </>
        )}
        {visible && folders.length === 0 && !adding && (
          <button type="button" className="pb-2 pl-2 text-xs text-gray-500 hover:underline" onClick={() => setAdding(true)}>Create your first folder</button>
        )}
      </div>
    </section>
  );
}
