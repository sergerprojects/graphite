'use client';

import { useRef, useState, type PointerEvent } from 'react';
import { useMeetingAi } from '@/hooks/useMeetingAi';
import { Dialog, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog';
import { mergeSavedMeetings } from '@/lib/merge-saved-meetings';
import type { CurrentMeeting } from './SidebarProvider';

// Use pointer capture so native file-drop handling in the desktop shell stays intact.
export function useMergeDrag(
  open: (ids: string[]) => void,
  file?: (id: string, folderId: string, name: string) => void,
) {
  const origin = useRef<{ id: string; x: number; y: number; moved: boolean } | null>(null);
  const skipClick = useRef(false);
  const [target, setTarget] = useState<string | null>(null);
  const [folderTarget, setFolderTarget] = useState<string | null>(null);
  const [overFolders, setOverFolders] = useState(false);
  function hit(event: PointerEvent, id: string, merge: boolean) {
    const data = document.elementFromPoint(event.clientX, event.clientY)
      ?.closest<HTMLElement>('[data-merge-note], [data-folder-drop], [data-folder-area]')?.dataset;
    return {
      note: merge && data?.mergeNote && data.mergeNote !== id ? data.mergeNote : null,
      folder: data?.folderDrop,
      label: data?.folderName,
      area: !!data?.folderDrop || data?.folderArea !== undefined,
    };
  }
  function clear() {
    setTarget(null);
    setFolderTarget(null);
    setOverFolders(false);
    origin.current = null;
  }
  return { target, folderTarget, overFolders, handlers: (id: string, enabled: boolean, merge = enabled) => ({
    'data-merge-note': merge ? id : undefined,
    onPointerDown(event: PointerEvent<HTMLButtonElement>) {
      skipClick.current = false;
      if (!enabled || event.button !== 0 || event.pointerType === 'touch') return;
      origin.current = { id, x: event.clientX, y: event.clientY, moved: false };
      event.currentTarget.setPointerCapture(event.pointerId);
    },
    onPointerMove(event: PointerEvent<HTMLButtonElement>) {
      const start = origin.current;
      if (!start || start.id !== id || !enabled) return;
      if (!start.moved && Math.hypot(event.clientX - start.x, event.clientY - start.y) < 6) return;
      start.moved = true;
      const hovered = hit(event, id, merge);
      setTarget(hovered.note);
      setFolderTarget(hovered.folder ?? null);
      setOverFolders(hovered.area);
    },
    onPointerUp(event: PointerEvent<HTMLButtonElement>) {
      const moved = origin.current?.id === id && origin.current.moved;
      clear();
      if (!moved) return;
      skipClick.current = true;
      if (!enabled) return;
      const other = hit(event, id, merge);
      if (other.folder) file?.(id, other.folder, other.label ?? 'folder');
      else if (other.note) open([id, other.note]);
    },
    onLostPointerCapture: clear,
    onPointerCancel: clear,
    onClickCapture(event: React.MouseEvent) {
      if (skipClick.current && event.detail) event.stopPropagation();
      skipClick.current = false;
    },
  }) };
}

function time(note: CurrentMeeting) {
  return Date.parse(note.createdAt ?? '') || 0;
}

type Props = {
  meetings: CurrentMeeting[];
  initial: string[];
  recording: boolean;
  close: () => void;
  onMerged: (note: CurrentMeeting) => void;
};

export function MergeMeetingsDialog({ meetings, initial, recording, close, onMerged }: Props) {
  const { provider, label, loading } = useMeetingAi();
  const [ids, setIds] = useState(initial);
  const [filter, setFilter] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const selected = meetings.filter(m => ids.includes(m.id)).sort((a,b) => time(a) - time(b));
  const [title, setTitle] = useState(() => selected[0]?.title ?? '');
  const remaining = meetings.filter(m => !ids.includes(m.id) && m.title.toLowerCase().includes(filter.trim().toLowerCase()))
    .sort((a,b) => time(b) - time(a));
  const disabled = loading || busy || recording || selected.length < 2 || !title.trim();
  async function submit() {
    if (disabled) return;
    setBusy(true);
    setError('');
    try {
      const id = await mergeSavedMeetings(selected.map(m => m.id), title.trim(), label);
      onMerged({ id, title: title.trim() });
    } catch {
      setBusy(false);
      setError('Couldn’t merge these meetings. Check that each recording has finished saving and try again.');
    }
  }
  const field = 'rounded-lg border bg-background px-3 py-2 text-sm w-full';
  return (
    <Dialog open onOpenChange={open => { if (!open && !busy) close(); }}>
      <DialogContent className="max-h-[90vh] overflow-y-auto">
        <DialogTitle className="font-display text-2xl">Merge meetings</DialogTitle>
        <DialogDescription>
          Create a new note in chronological order. Original notes and recordings stay intact. Audio stays with the originals.
        </DialogDescription>
        <label className="grid gap-1 text-sm font-medium">New note title
          <input className={field} value={title} disabled={busy} onChange={e => setTitle(e.target.value)} />
        </label>
        <input type="search" aria-label="Find meetings" placeholder="Find meetings to add…" className={field}
          value={filter} disabled={busy} onChange={e => setFilter(e.target.value)} />
        <div className="max-h-[36vh] overflow-y-auto rounded-xl border">
          {[...selected, ...remaining].map(m => {
            const index = selected.indexOf(m);
            return (
              <label key={m.id} className="flex cursor-pointer items-center gap-3 border-b px-3 py-2 text-sm last:border-0 hover:bg-muted has-[:checked]:bg-ring/5">
                <input type="checkbox" checked={index >= 0} disabled={busy} className="accent-[#86133a]"
                  onChange={() => setIds(index >= 0 ? ids.filter(id => id !== m.id) : [...ids, m.id])} />
                <span className="min-w-0 flex-1 break-words">{m.title}
                  {time(m) > 0 && <span className="block text-xs text-muted-foreground">{new Date(time(m)).toLocaleString([], {dateStyle:'medium',timeStyle:'short'})}</span>}
                </span>
                {index >= 0 && <span className="font-mono text-xs text-muted-foreground">{index+1}</span>}
              </label>
            );
          })}
          {!remaining.length && filter && <p className="p-3 text-sm text-muted-foreground">No other meetings match.</p>}
        </div>
        <p className="text-xs text-muted-foreground">
          {loading ? 'Checking summary settings…' : provider === 'local'
            ? 'Graphite summarizes the combined transcript and notes on this device.'
            : `Graphite sends the combined transcript and notes to ${label} for a new summary.`}
        </p>
        {(recording || error) && <p role="alert" className="text-sm text-red-700">{recording ? 'Wait until the recording has saved to merge meetings.' : error}</p>}
        <div className="flex items-center justify-between gap-3 text-sm">
          <button type="button" onClick={close} disabled={busy} className="rounded-lg px-3 py-2 hover:bg-muted">Cancel</button>
          <button type="button" onClick={submit} disabled={disabled} className="rounded-full bg-foreground px-4 py-2 font-medium text-background disabled:opacity-50">
            {busy ? 'Merging…' : selected.length < 2 ? 'Select at least two' : 'Merge and summarize'}
          </button>
        </div>
      </DialogContent>
    </Dialog>
  );
}
