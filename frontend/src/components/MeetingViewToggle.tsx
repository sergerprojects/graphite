'use client';

import { NotebookPen, Quote } from 'lucide-react';

const views = [
  { id: 'notes', label: 'My notes', Icon: NotebookPen },
  { id: 'transcript', label: 'Transcript', Icon: Quote },
] as const;

type View = typeof views[number]['id'];

export function MeetingViewToggle({ value, onChange }: {
  value: View;
  onChange: (value: View) => void;
}) {
  return (
    <div role="group" aria-label="Meeting view"
      className="inline-flex max-w-full items-center rounded-full border bg-muted/60 p-1">
      {views.map(({ id, label, Icon }) => (
        <button type="button" key={id} aria-pressed={value === id}
          onClick={() => onChange(id)}
          className="inline-flex min-h-8 items-center gap-1.5 whitespace-nowrap rounded-full px-3 text-sm font-medium text-muted-foreground hover:text-foreground focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-blue-500 aria-pressed:bg-background aria-pressed:text-foreground aria-pressed:shadow-sm dark:aria-pressed:bg-slate-700">
          <Icon aria-hidden className="h-4 w-4 shrink-0" />{label}
        </button>
      ))}
    </div>
  );
}
