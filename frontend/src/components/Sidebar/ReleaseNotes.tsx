'use client';

import { useState } from 'react';
import { RefreshCw } from 'lucide-react';
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle, DialogTrigger } from '@/components/ui/dialog';
import { refreshLiveContent, useLiveContent } from '@/lib/live-content';

const bundled = {
  version: '0.9.58',
  date: '2026-12-21',
  items: [
    'Use a meeting’s sidebar menu to add it to a folder or move it. You can also drag it onto a folder.',
    'On Mac, shared slides can still save when text recognition stalls. The snapshot status shows how many images were saved.',
  ],
};

export function ReleaseNotes({ version }: { version: string }) {
  const content = useLiveContent();
  const notes = content?.releaseNotes ?? [];
  const history = notes.some(note => note.version === bundled.version) ? notes : [...notes, bundled];
  const [state, setState] = useState<'idle' | 'checking' | 'done' | 'failed'>('idle');
  async function refresh() {
    setState('checking');
    try {
      await refreshLiveContent();
      setState('done');
    } catch {
      setState('failed');
    }
  }
  return (
    <Dialog onOpenChange={open => { if (open) void refresh(); }}>
      <DialogTrigger asChild>
        <button title="Release notes" className="ml-auto rounded px-1 py-1 text-xs text-muted-foreground hover:bg-muted hover:text-foreground">
          What’s new · v{version}
        </button>
      </DialogTrigger>
      <DialogContent className="max-h-[85vh] overflow-y-auto">
        <DialogHeader>
          <DialogTitle>What’s new in Graphite</DialogTitle>
          <DialogDescription>Installed version {version}</DialogDescription>
        </DialogHeader>
        <div className="flex flex-wrap items-center gap-2 text-xs">
          <button onClick={refresh} disabled={state === 'checking'} className="flex items-center gap-2 rounded-full border px-3 py-2 hover:bg-muted disabled:opacity-60">
            <RefreshCw size={13} /> Refresh content
          </button>
          <span role="status" className="text-muted-foreground">
            {state === 'checking' ? 'Checking for updates…' : state === 'failed' ? 'Couldn’t refresh. Showing saved content.' : state === 'done' ? 'Checked for updates.' : ''}
          </span>
        </div>
        {history.map(note => (
          <section key={note.version} className="border-t pt-4">
            <h3 className="flex items-baseline justify-between gap-2 font-semibold">
              Graphite {note.version}
              <time className="text-xs font-normal text-muted-foreground">{note.date}</time>
            </h3>
            <ul className="mt-2 list-disc space-y-1.5 pl-5 text-sm leading-relaxed">
              {note.items.map((item, index) => <li key={index}>{item}</li>)}
            </ul>
          </section>
        ))}
      </DialogContent>
    </Dialog>
  );
}
