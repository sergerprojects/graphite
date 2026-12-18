import { listen } from '@tauri-apps/api/event';
import { VirtualizedTranscriptView } from '@/components/VirtualizedTranscriptView';
import { PermissionWarning } from '@/components/PermissionWarning';
import { UpcomingMeetings } from '@/components/Calendar/UpcomingMeetings';
import { Button } from '@/components/ui/button';
import { ButtonGroup } from '@/components/ui/button-group';
import { Search, Users, Copy, GlobeIcon, MessageSquare, X } from 'lucide-react';
import { MeetingViewToggle } from '@/components/MeetingViewToggle';
import { transcriptDisplayBlocks } from '@/lib/transcript-display-blocks';
import { MeetingHeader } from '@/components/Live/MeetingHeader';
import { CaptureNotice } from '@/components/Live/CaptureNotice';
import { getLiveRoster } from '@/lib/capture';
import { peekContinue } from '@/lib/continue-meeting';
import type { Transcript } from '@/types';
import '@/components/Live/live-dock.css';
import { LiveChat } from '@/components/Live/LiveChat';
import type { SnapshotJump } from '@/lib/snapshot-jump';
import { ImageStrip } from '@/components/Images/ImageStrip';
import { NotesBox } from '@/components/Live/NotesBox';
import { invoke } from '@tauri-apps/api/core';
import { VIEW_EVENT } from '@/components/AppShortcuts';
import { useTranscripts } from '@/contexts/TranscriptContext';
import { useConfig } from '@/contexts/ConfigContext';
import { useRecordingState } from '@/contexts/RecordingStateContext';
import { usePermissionCheck } from '@/hooks/usePermissionCheck';
import { ModalType } from '@/hooks/useModalState';
import { useIsLinux } from '@/hooks/usePlatform';
import { ReactNode, useEffect, useMemo, useRef, useState } from 'react';
import { freshStart, isPlaceholderTitle, linkChoices } from '@/lib/fresh-note';
import { getCurrentOtherName, getCurrentEvent, getCalendarWeek, attachRecordingToEvent, saveLiveNotes, saveSpeakerNames, CalendarEvent } from '@/lib/calendar';

/**
 * TranscriptPanel Component
 *
 * Displays transcript content with controls for copying and language settings.
 * Uses TranscriptContext, ConfigContext, and RecordingStateContext internally.
 */

interface TranscriptPanelProps {
  // indicates stop-processing state for transcripts; derived from backend statuses.
  isProcessingStop: boolean;
  isStopping: boolean;
  showModal: (name: ModalType, message?: string) => void;
  /** Pause and Stop for the live meeting dock. */
  recordingControls?: ReactNode;
}

export function TranscriptPanel({
  isProcessingStop,
  isStopping,
  showModal,
  recordingControls,
}: TranscriptPanelProps) {
  // Contexts
  const { transcripts, transcriptContainerRef, copyTranscript, meetingTitle, setMeetingTitle } = useTranscripts();
  const { transcriptModelConfig } = useConfig();
  const { isRecording, isPaused } = useRecordingState();
  const { checkPermissions, isChecking, hasSystemAudio, hasMicrophone } = usePermissionCheck();
  const isLinux = useIsLinux();

  // 1:1 on the calendar: show the other person by name instead of "Others".
  const [otherName, setOtherName] = useState<string | null>(null);
  useEffect(() => {
    if (!isRecording) {
      setOtherName(null);
      return;
    }
    let active = true;
    const refresh = async () => {
      const name = await getCurrentOtherName();
      if (active) setOtherName(name);
    };
    refresh();
    const timer = setInterval(refresh, 30_000);
    return () => {
      active = false;
      clearInterval(timer);
    };
  }, [isRecording]);

  // Header context (title, who is invited) + free-form notes for the live recording.
  const [event, setEvent] = useState<CalendarEvent | null>(null);
  const [choices, setChoices] = useState<CalendarEvent[]>([]);
  // Everyone the call app shows (their real display names): the best choices for "who is who".
  const [callRoster, setCallRoster] = useState<string[]>([]);
  useEffect(() => {
    if (!isRecording) return;
    let alive = true;
    const poll = () => getLiveRoster().then(r => alive && setCallRoster(r)).catch(() => {});
    poll();
    const t = setInterval(poll, 5000);
    return () => {
      alive = false;
      clearInterval(t);
    };
  }, [isRecording]);
  const [notes, setNotes] = useState('');
  const [snapshotJump, setSnapshotJump] = useState<SnapshotJump>();
  const [view, setView] = useState<'transcript' | 'notes'>('transcript');
  const showTranscript = isRecording && view === 'transcript';
  const [showChat, setShowChat] = useState(false);
  const [search, setSearch] = useState<string | null>(null);
  const [editingNames, setEditingNames] = useState(false);
  const searchButton = useRef<HTMLButtonElement>(null);
  const namesButton = useRef<HTMLButtonElement>(null);
  const chatToggleRef = useRef<HTMLButtonElement>(null);
  const [speakerNames, setSpeakerNames] = useState<Record<string, string>>({});
  const [automaticSpeakerNames, setAutomaticSpeakerNames] = useState<Record<string, string>>({});
  const [wasRecording, setWasRecording] = useState(false);
  const closeChat = () => {
    setShowChat(false);
    chatToggleRef.current?.focus();
  };

  // Ask overlays either view. Escape closes only the active tool.
  useEffect(() => {
    if (!isRecording) return;
    const onView = (e: Event) => {
      setView((e as CustomEvent<string>).detail === 'transcript' ? 'transcript' : 'notes');
      setShowChat(false);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape' || e.defaultPrevented) return;
      if ((e.target as HTMLElement | null)?.closest?.('[role="dialog"]')) return;
      if (showChat) closeChat();
      else if (showTranscript && search !== null) {
        setSearch(null);
        searchButton.current?.focus();
      } else if (showTranscript && editingNames) {
        setEditingNames(false);
        namesButton.current?.focus();
      }
    };
    window.addEventListener(VIEW_EVENT, onView);
    window.addEventListener('keydown', onKey);
    return () => {
      window.removeEventListener(VIEW_EVENT, onView);
      window.removeEventListener('keydown', onKey);
    };
  }, [showChat, showTranscript, search, editingNames, isRecording]);
  // Folder of the recording in progress (snapshots are saved there).
  const [liveFolder, setLiveFolder] = useState<string | null>(null);
  useEffect(() => {
    if (!isRecording) {
      setSnapshotJump(undefined);
      setLiveFolder(null);
      return;
    }
    let active = true;
    const find = async () => {
      const f = await invoke<string | null>('get_meeting_folder_path').catch(() => null);
      if (active && f) setLiveFolder(f);
    };
    find();
    const t = setInterval(() => !liveFolder && find(), 3000);
    return () => {
      active = false;
      clearInterval(t);
    };
  }, [isRecording, liveFolder]);

  useEffect(() => {
    if (isRecording && !wasRecording) {
      setNotes('');
      setCallRoster([]);
      setEvent(null);
      setChoices([]);
      setView('transcript');
      setShowChat(false);
      setSearch(null);
      setEditingNames(false);
      setSpeakerNames({});
      setAutomaticSpeakerNames({});
    }
    setWasRecording(isRecording);
  }, [isRecording, wasRecording]);

  useEffect(() => {
    if (!isRecording) return;
    let active = true;
    const refresh = async () => {
      const [e, week] = await Promise.all([getCurrentEvent(), getCalendarWeek()]);
      if (!active) return;
      setEvent(e);
      const start = freshStart();
      setChoices(e
        ? linkChoices(week.events, Date.now()).filter(a => a.id !== e.id)
        : start ? linkChoices(week.events, start) : []);
    };
    refresh();
    const timer = setInterval(refresh, 30_000);
    return () => {
      active = false;
      clearInterval(timer);
    };
  }, [isRecording]);

  // Autosave notes next to the recording (notes.md) shortly after typing stops.
  useEffect(() => {
    if (!isRecording || notes === '') return;
    const t = setTimeout(() => {
      saveLiveNotes(notes).catch(() => {});
    }, 700);
    return () => clearTimeout(t);
  }, [notes, isRecording]);

  // The call app named a voice: fill in "Speaker N = person" (earlier lines are renamed too),
  // unless you already chose a name for it.
  useEffect(() => {
    let un: (() => void) | undefined;
    let gone = false;
    listen<{ label: string; name: string | null }>('speaker-auto-named', ({ payload }) => {
      setAutomaticSpeakerNames(m => ({ ...m, [payload.label]: payload.name ?? '' }));
    }).then(f => (gone ? f() : (un = f)));
    return () => {
      gone = true;
      un?.();
    };
  }, []);

  // Keep the "Speaker N = person" choices with the recording.
  useEffect(() => {
    if (!isRecording || Object.keys(speakerNames).length === 0) return;
    saveSpeakerNames(speakerNames).catch(() => {});
  }, [speakerNames, isRecording]);

  const isDefaultTitle = isPlaceholderTitle(meetingTitle);
  const displayTitle = event && isDefaultTitle ? event.summary : meetingTitle;
  const others = (event?.attendees ?? []).filter(a => !a.is_self);
  const rosterNames = [...new Set([...callRoster, ...others.map(a => a.name)])];
  // Voices the live labeler has told apart so far ("Speaker 1", "Speaker 2", ...).
  const speakerLabels = useMemo(
    () => Array.from(new Set(transcripts.map(t => t.speaker || '').filter(s => /^Speaker \d+$/.test(s)))).sort((a, b) => Number(a.slice(8)) - Number(b.slice(8))),
    [transcripts]
  );
  const showLiveView = isRecording || notes.trim().length > 0;

  // "Continue recording": show the earlier part of the call above the new lines, so the whole
  // call reads as one. Display only: the earlier lines already belong to the meeting.
  const [earlier, setEarlier] = useState<Transcript[]>([]);
  useEffect(() => {
    if (!isRecording) {
      setEarlier([]);
      return;
    }
    const id = peekContinue();
    if (!id) return;
    let alive = true;
    (async () => {
      try {
        const first = await invoke<{ total_count: number }>('api_get_meeting_transcripts', { meetingId: id, limit: 1, offset: 0 });
        const all = await invoke<{ transcripts: Transcript[] }>('api_get_meeting_transcripts', { meetingId: id, limit: Math.max(first.total_count, 1), offset: 0 });
        if (alive) setEarlier([...all.transcripts].sort((a, b) => (a.audio_start_time ?? 0) - (b.audio_start_time ?? 0)));
      } catch (e) {
        console.warn('Could not load the earlier part of the call:', e);
      }
    })();
    return () => {
      alive = false;
    };
  }, [isRecording]);

  // Convert transcripts to segments for virtualized view. New lines are shifted to follow the
  // earlier part, the same way they are when the two recordings are joined.
  const segments = useMemo(() => {
    const shift = earlier.length ? Math.max(0, ...earlier.map(t => t.audio_end_time ?? t.audio_start_time ?? 0)) + 1 : 0;
    const toSegment = (t: Transcript, prefix: string, by: number, startsNewBlock = false) => ({
      id: `${prefix}${t.id}`,
      timestamp: (t.audio_start_time ?? 0) + by,
      endTime: t.audio_end_time === undefined ? undefined : t.audio_end_time + by,
      text: t.text,
      confidence: t.confidence,
      isPartial: t.is_partial,
      startsNewBlock,
      originalSpeaker: t.speaker,
      speaker: prefix || !t.speaker ? t.speaker
        : otherName && t.speaker === 'Others' ? otherName
        : (speakerNames[t.speaker] ?? automaticSpeakerNames[t.speaker]) || t.speaker,
    });
    return [...earlier.map(t => toSegment(t, 'earlier-', 0)), ...transcripts.map((t, index) => toSegment(t, '', shift, earlier.length > 0 && index === 0))];
  }, [earlier, transcripts, otherName, speakerNames, automaticSpeakerNames]);

  const query = search?.trim().toLowerCase();
  const matches = useMemo(() => {
    if (!query) return segments;
    return transcriptDisplayBlocks(segments, true)
      .filter(block => [block.speaker, block.partialSpeaker, ...block.segments.map(row => row.text.trim())].join(' ').toLowerCase().includes(query))
      .flatMap(block => block.segments.map((row, i) => i ? row : { ...row, startsNewBlock: true }));
  }, [segments, query]);

  return (
    <div className={`flex min-h-0 w-full flex-col border-r border-gray-200 ${showLiveView ? 'live-workspace bg-[#f7f6f1]' : 'bg-white'}`}>
      <div ref={showLiveView ? undefined : transcriptContainerRef} className={`min-h-0 flex-1 overflow-y-auto ${showLiveView ? 'flex flex-col' : ''}`}>
        {/* Title area - Sticky header */}
        {!showLiveView && <div className="sticky top-0 z-10 bg-white p-4 border-gray-200">
          <div className="flex flex-col space-y-3">
            <div className="flex  flex-col space-y-2">
              <div className="flex justify-center  items-center space-x-2">
                <ButtonGroup>
                  {transcripts?.length > 0 && (
                    <Button
                      variant="outline"
                      size="sm"
                      onClick={copyTranscript}
                      title="Copy Transcript"
                    >
                      <Copy />
                      <span className='hidden md:inline'>
                        Copy
                      </span>
                    </Button>
                  )}
                  {transcriptModelConfig.provider === "localWhisper" &&
                    <Button
                      variant="outline"
                      size="sm"
                      onClick={() => showModal('languageSettings')}
                      title="Language"
                    >
                      <GlobeIcon />
                      <span className='hidden md:inline'>
                        Language
                      </span>
                    </Button>
                  }
                </ButtonGroup>
              </div>
            </div>
          </div>
        </div>}

        {/* Permission Warning - Not needed on Linux */}
        {!isRecording && !isChecking && !isLinux && (
          <div className="flex justify-center px-4 pt-4">
            <PermissionWarning
              hasMicrophone={hasMicrophone}
              hasSystemAudio={hasSystemAudio}
              onRecheck={checkPermissions}
              isRechecking={isChecking}
            />
          </div>
        )}

        {/* Upcoming calendar meetings - only before a recording starts */}
        {!isRecording && transcripts.length === 0 && (
          <div className="flex justify-center px-4 pt-4">
            <UpcomingMeetings />
          </div>
        )}

        {/* Keep both panes mounted so scroll positions and editor selection survive switching. */}
        {showLiveView && (
          <>
            <div className="flex shrink-0 justify-center px-4 pt-5">
              <div className="w-full max-w-[750px]">
                <CaptureNotice />
                <MeetingHeader
                  title={displayTitle}
                  onTitleChange={setMeetingTitle}
                  event={event}
                  choices={choices}
                  onPick={async (picked) => {
                    await attachRecordingToEvent(picked);
                    setEvent(picked);
                    setChoices(choices.filter(c => c.id !== picked.id));
                    if (isDefaultTitle || event?.summary === meetingTitle) setMeetingTitle(picked.summary);
                  }}
                />
              </div>
            </div>
            {isRecording && (
              <div className="mx-auto w-full max-w-[782px] shrink-0 px-4">
                <div className="flex flex-wrap items-center justify-between gap-1 border-b border-stone-200 py-3">
                  <MeetingViewToggle value={view} onChange={setView} />
                  {showTranscript && (
                    <div className="flex items-center gap-1 text-gray-600">
                      {speakerLabels.length > 0 && (
                        <button ref={namesButton} type="button" onClick={() => setEditingNames(v => !v)}
                          aria-expanded={editingNames} aria-label="Identify speakers" title="Identify speakers"
                          className="rounded-full p-2 hover:bg-stone-100 aria-expanded:bg-stone-200">
                          <Users className="h-4 w-4" />
                        </button>
                      )}
                      <button type="button" onClick={copyTranscript} aria-label="Copy transcript" title="Copy transcript"
                        className="rounded-full p-2 hover:bg-stone-100">
                        <Copy className="h-4 w-4" />
                      </button>
                      <button ref={searchButton} type="button" onClick={() => setSearch(v => v === null ? '' : null)}
                        aria-expanded={search !== null} aria-label="Search transcript" title="Search transcript"
                        className="rounded-full p-2 hover:bg-stone-100 aria-expanded:bg-stone-200">
                        <Search className="h-4 w-4" />
                      </button>
                    </div>
                  )}
                </div>
              </div>
            )}
            <div className="relative mx-auto min-h-[12rem] w-full max-w-[782px] flex-1">
              <section aria-label="My notes" aria-hidden={showTranscript}
                className={`absolute inset-0 overflow-y-auto px-4 pb-6 pt-4 ${showTranscript ? 'invisible' : ''}`}>
                <ImageStrip folder={liveFolder} live={isRecording} paused={isPaused} onJump={at => {
                  const shift = earlier.length ? Math.max(0, ...earlier.map(t => t.audio_end_time ?? t.audio_start_time ?? 0)) + 1 : 0;
                  setView('transcript');
                  setSearch(null);
                  setShowChat(false);
                  setSnapshotJump({ at: at + shift, done: () => setSnapshotJump(undefined) });
                }} />
                <NotesBox value={notes} onChange={setNotes} />
              </section>
              {isRecording && (
                <section id="live-transcript-panel" aria-label="Live transcript" aria-hidden={!showTranscript}
                  className={`absolute inset-0 flex flex-col overflow-hidden ${showTranscript ? '' : 'invisible'}`}>
                  {search !== null && (
                    <div className="mx-4 mt-2 flex items-center gap-2 rounded-lg border bg-white px-3 text-sm">
                      <Search className="h-4 w-4 text-gray-500" />
                      <input autoFocus type="text" aria-label="Find a word or speaker" placeholder="Find a word or speaker"
                        value={search} onChange={e => setSearch(e.target.value)} className="min-w-0 flex-1 bg-transparent py-2" />
                      <button type="button" aria-label="Close search" onClick={() => { setSearch(null); searchButton.current?.focus(); }}>
                        <X className="h-4 w-4" />
                      </button>
                    </div>
                  )}
                  {editingNames && speakerLabels.length > 0 && (
                    <div className="flex max-h-[30%] shrink-0 flex-wrap items-center gap-2 overflow-y-auto border-b border-gray-100 px-4 py-2 text-xs text-gray-500">
                      <span className="font-medium text-gray-600">Who's who</span>
                      {speakerLabels.map(label => {
                        const selected = speakerNames[label] ?? automaticSpeakerNames[label] ?? '';
                        const options = selected && !rosterNames.includes(selected) ? [...rosterNames, selected] : rosterNames;
                        return (
                          <label key={label} className="inline-flex max-w-full items-center gap-1.5">
                            <span>{label}</span>
                            {rosterNames.length > 0 ? (
                              <select
                                value={selected}
                                onChange={e => setSpeakerNames(m => ({ ...m, [label]: e.target.value }))}
                                className="max-w-[160px] rounded-md border border-gray-200 bg-white px-1.5 py-0.5 text-xs text-gray-800"
                                aria-label={`Who is ${label}`}
                              >
                                <option value="">Not sure</option>
                                {options.map(name => (
                                  <option key={name} value={name}>
                                    {name}
                                  </option>
                                ))}
                              </select>
                            ) : (
                              <input
                                value={selected}
                                onChange={e => setSpeakerNames(m => ({ ...m, [label]: e.target.value }))}
                                placeholder="Name"
                                className="w-28 rounded-md border border-gray-200 bg-white px-1.5 py-0.5 text-xs text-gray-800"
                                aria-label={`Who is ${label}`}
                              />
                            )}
                          </label>
                        );
                      })}
                    </div>
                  )}
                  <div className="min-h-0 flex-1 py-2">
                    {query && !matches.length ? <p role="status" className="p-4 text-sm text-gray-500">No matching speech yet.</p> : (
                      <VirtualizedTranscriptView
                        snapshotJump={snapshotJump}
                        segments={matches}
                        isRecording={isRecording}
                        isPaused={isPaused}
                        isProcessing={isProcessingStop}
                        isStopping={isStopping}
                        enableStreaming={!query}
                        disableAutoScroll={!!query}
                        groupSpeakerRows
                        showConfidence={true}
                      />
                    )}
                  </div>
                </section>
              )}
            </div>
          </>
        )}

        {/* Transcript content outside the live meeting. */}
        {!showLiveView && (
          <div className="pb-20">
            <div className="flex justify-center">
              <div className="w-2/3 max-w-[750px]">
                <VirtualizedTranscriptView
                  segments={segments}
                  isRecording={isRecording}
                  isPaused={isPaused}
                  isProcessing={isProcessingStop}
                  isStopping={isStopping}
                  enableStreaming={isRecording}
                  showConfidence={true}
                />
              </div>
            </div>
          </div>
        )}
      </div>

      {/* Recording controls and Ask stay pinned in either view. */}
      {isRecording && (
        <div className="shrink-0 bg-[#f7f6f1] px-2 pb-3 pt-1 sm:px-4">
          <div className="mx-auto grid min-w-0 max-w-[750px] grid-cols-1 gap-2">
            <LiveChat
              snapshotFolder={liveFolder}
              getTranscript={() =>
                segments
                  .map(seg => {
                    const t = Math.max(0, Math.floor(seg.timestamp));
                    const mm = String(Math.floor(t / 60)).padStart(2, '0');
                    const ss = String(t % 60).padStart(2, '0');
                    return `[${mm}:${ss}] ${seg.speaker ? seg.speaker + ': ' : ''}${seg.text}`;
                  })
                  .join('\n')
              }
              notes={notes}
              title={displayTitle}
              attendees={others.map(a => a.name)}
              dock={{
                open: showChat,
                onOpen: () => setShowChat(true),
                onClose: closeChat,
                audioControls: (
                  <div className="live-audio flex shrink-0 items-center rounded-full border border-stone-200 bg-white px-1 shadow-sm">
                    {recordingControls}
                  </div>
                ),
                askToggle: (
                  <button
                    ref={chatToggleRef}
                    type="button"
                    onClick={showChat ? closeChat : () => setShowChat(true)}
                    className={`live-ask-toggle flex h-[46px] shrink-0 items-center justify-center gap-1.5 rounded-full border border-stone-200 bg-white px-3 shadow-sm text-sm font-medium text-gray-700 hover:bg-stone-100 focus-visible:outline focus-visible:outline-2 focus-visible:outline-stone-500 ${showChat ? 'border-stone-300' : ''}`}
                    aria-label={showChat ? 'Close Ask' : 'Open Ask'}
                    aria-expanded={showChat}
                    aria-controls={showChat ? 'live-chat-panel' : undefined}
                  >
                    {showChat ? <X className="h-4 w-4" aria-hidden /> : <MessageSquare className="h-4 w-4" aria-hidden />}
                    {showChat ? 'Close Ask' : 'Ask'}
                  </button>
                ),
              }}
            />
          </div>
        </div>
      )}
    </div>
  );
}
