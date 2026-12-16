'use client';

import { type FormEvent, useEffect, useRef, useState } from 'react';
import { usePlatform } from '@/hooks/usePlatform';
import { File, Search, X } from 'lucide-react';
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover';
import { type CurrentMeeting, type TranscriptSearchResult, useSidebar } from './SidebarProvider';

export function findSidebarMeetingMatches(
  meetings: CurrentMeeting[],
  query: string,
  transcriptResults: TranscriptSearchResult[],
) {
  const needle = query.trim().toLowerCase();
  if (!needle) return [];
  const transcriptById = new Map(transcriptResults.map(result => [result.id, result]));
  return meetings
    .filter(meeting => meeting.title.toLowerCase().includes(needle) || transcriptById.has(meeting.id))
    .sort((a, b) => (b.createdAt ?? '').localeCompare(a.createdAt ?? ''))
    .map(meeting => ({ ...meeting, snippet: transcriptById.get(meeting.id)?.matchContext }));
}

export function SidebarMeetingSearch({ onSelect }: { onSelect: (meeting: CurrentMeeting) => void }) {
  const { meetings, searchTranscripts, isCollapsed } = useSidebar();
  const shortcut = usePlatform() === 'macos' ? '⌘F' : 'Ctrl F';
  const [open, setOpen] = useState(false);
  const [input, setInput] = useState('');
  const [answer, setAnswer] = useState<{ query: string; results: TranscriptSearchResult[] } | null>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const query = input.trim();
  const currentAnswer = answer?.query === query ? answer : null;
  const matches = findSidebarMeetingMatches(meetings, query, currentAnswer?.results ?? []);
  const busy = query.length > 0 && currentAnswer === null;

  useEffect(() => {
    if (!open || !query) return;
    let current = true;
    const timer = setTimeout(() => {
      void searchTranscripts(query).then(results => {
        if (current) setAnswer({ query, results });
      });
    }, 150);
    return () => {
      current = false;
      clearTimeout(timer);
    };
  }, [open, query, searchTranscripts]);

  useEffect(() => {
    const find = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.altKey || e.shiftKey || !(e.metaKey || e.ctrlKey) || e.key.toLowerCase() !== 'f') return;
      if ((e.target as HTMLElement | null)?.closest?.('[role="dialog"]') && !open) return;
      e.preventDefault();
      if (open) inputRef.current?.select();
      else setOpen(true);
    };
    window.addEventListener('keydown', find);
    return () => window.removeEventListener('keydown', find);
  }, [open]);

  function changeInput(value: string) {
    if (value.trim() !== query) setAnswer(null);
    setInput(value);
  }

  function changeOpen(value: boolean) {
    setOpen(value);
    if (!value) {
      setInput('');
      setAnswer(null);
    }
  }

  function select(meeting: CurrentMeeting) {
    changeOpen(false);
    onSelect(meeting);
  }

  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (matches[0]) select(matches[0]);
  }

  return (
    <Popover open={open} onOpenChange={changeOpen}>
      <PopoverTrigger asChild>
        <button
          type="button"
          aria-label="Search meetings"
          title={`Search meetings (${shortcut})`}
          aria-keyshortcuts="Meta+F Control+F"
          className={`flex h-8 items-center gap-2 ${isCollapsed ? 'w-7 justify-center' : 'mx-1 min-w-0 flex-1 px-2'} rounded-md text-gray-600 hover:bg-stone-100 hover:text-gray-900 focus-visible:outline focus-visible:outline-2 focus-visible:outline-stone-500 data-[state=open]:bg-stone-100`}
        >
          <Search className="h-4 w-4 shrink-0" aria-hidden />
          {!isCollapsed && <>
            <span className="truncate text-sm">Search</span>
            <kbd className="ml-auto shrink-0 rounded border border-stone-200 px-1 font-mono text-[11px]">{shortcut}</kbd>
          </>}
        </button>
      </PopoverTrigger>
      <PopoverContent
        aria-label="Search meetings"
        side="bottom"
        align="start"
        alignOffset={-30}
        sideOffset={8}
        className="w-[min(22rem,calc(100vw-1rem))] overflow-hidden rounded-xl border-stone-200 bg-white p-0 shadow-lg"
        onOpenAutoFocus={event => {
          event.preventDefault();
          inputRef.current?.focus();
        }}
      >
        <form role="search" aria-label="Search meeting content" onSubmit={submit}>
          <div className="flex items-center gap-2 border-b border-stone-200 px-3 py-2">
            <Search className="h-4 w-4 shrink-0 text-gray-400" aria-hidden />
            <input
              ref={inputRef}
              type="text"
              aria-label="Search meeting content"
              placeholder="Search meeting content…"
              value={input}
              onChange={event => changeInput(event.target.value)}
              className="min-w-0 flex-1 bg-transparent py-1 text-sm text-gray-900 outline-none placeholder:text-gray-500"
              autoComplete="off"
            />
            {input && (
              <button
                type="button"
                aria-label="Clear search"
                title="Clear search"
                className="grid h-7 w-7 shrink-0 place-items-center rounded-md text-gray-500 hover:bg-stone-100 hover:text-gray-900 focus-visible:outline focus-visible:outline-2 focus-visible:outline-stone-500"
                onClick={() => {
                  changeInput('');
                  inputRef.current?.focus();
                }}
              >
                <X className="h-4 w-4" aria-hidden />
              </button>
            )}
          </div>
          {matches.length > 0 && (
            <ul className="max-h-[min(45dvh,20rem)] overflow-y-auto overscroll-contain p-1">
              {matches.map(meeting => (
                <li key={meeting.id}>
                  <button
                    type="button"
                    className="flex w-full items-start gap-2 rounded-lg px-2.5 py-2 text-left hover:bg-stone-100 focus-visible:bg-stone-100 focus-visible:outline-none"
                    onClick={() => select(meeting)}
                  >
                    <File className="mt-0.5 h-4 w-4 shrink-0 text-gray-500" aria-hidden />
                    <span className="min-w-0">
                      <span className="block break-words text-sm font-medium text-gray-800">{meeting.title}</span>
                      {meeting.snippet && <span className="line-clamp-2 text-xs text-gray-600">{meeting.snippet}</span>}
                    </span>
                  </button>
                </li>
              ))}
            </ul>
          )}
          {(!query || busy || matches.length === 0) && (
            <p role="status" className="px-3 py-2 text-xs text-gray-500">
              {!query ? 'Search meeting titles and transcripts.' : busy ? 'Searching transcripts…' : 'No meetings found.'}
            </p>
          )}
        </form>
      </PopoverContent>
    </Popover>
  );
}
