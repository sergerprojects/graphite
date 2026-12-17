import { listen } from '@tauri-apps/api/event';
import { VirtualizedTranscriptView } from '@/components/VirtualizedTranscriptView';
import { PermissionWarning } from '@/components/PermissionWarning';
import { UpcomingMeetings } from '@/components/Calendar/UpcomingMeetings';
import { Button } from '@/components/ui/button';
import { ButtonGroup } from '@/components/ui/button-group';
import { AudioLines, ChevronUp, Copy, GlobeIcon, MessageSquare, X } from 'lucide-react';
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
  const [activePanel, setActivePanel] = useState<'transcript' | 'chat' | null>(null);
  const showTranscript = activePanel === 'transcript';
  const showChat = activePanel === 'chat';
  const transcriptToggleRef = useRef<HTMLButtonElement>(null);
  const chatToggleRef = useRef<HTMLButtonElement>(null);
  const [speakerNames, setSpeakerNames] = useState<Record<string, string>>({});
  const [automaticSpeakerNames, setAutomaticSpeakerNames] = useState<Record<string, string>>({});
  const [wasRecording, setWasRecording] = useState(false);
  const closeChat = () => {
    setActivePanel(null);
    chatToggleRef.current?.focus();
  };

  // ⌘1 returns to notes, ⌘2 shows the transcript, and Escape closes the open panel.
  useEffect(() => {
    if (!isRecording) return;
    const onView = (e: Event) => {
      setActivePanel((e as CustomEvent<string>).detail === 'transcript' ? 'transcript' : null);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape' || e.defaultPrevented || !activePanel) return;
      if ((e.target as HTMLElement | null)?.closest?.('[role="dialog"]')) return;
      setActivePanel(null);
      (activePanel === 'transcript' ? transcriptToggleRef : chatToggleRef).current?.focus();
    };
    window.addEventListener(VIEW_EVENT, onView);
    window.addEventListener('keydown', onKey);
    return () => {
      window.removeEventListener(VIEW_EVENT, onView);
      window.removeEventListener('keydown', onKey);
    };
  }, [activePanel, isRecording]);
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
      setActivePanel(null);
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

  return (
    <div className={`flex min-h-0 w-full flex-col border-r border-gray-200 ${showLiveView ? 'live-workspace bg-[#f7f6f1]' : 'bg-white'}`}>
      <div ref={showLiveView ? undefined : transcriptContainerRef} className="min-h-0 flex-1 overflow-y-auto">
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

        {/* Live meeting: title + chips, then notes (the transcript runs in the background) */}
        {showLiveView && (
          <>
            <div className="flex justify-center px-4 pt-8">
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
            <div className="flex justify-center px-4 pb-6 pt-4">
              <div className="w-full max-w-[750px]">
                <ImageStrip folder={liveFolder} live={isRecording} paused={isPaused} onJump={at => {
                  const shift = earlier.length ? Math.max(0, ...earlier.map(t => t.audio_end_time ?? t.audio_start_time ?? 0)) + 1 : 0;
                  setActivePanel('transcript');
                  setSnapshotJump({ at: at + shift, done: () => setSnapshotJump(undefined) });
                }} />
                <NotesBox value={notes} onChange={setNotes} />
              </div>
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

      {/* One panel above the dock, outside the scrollable notes area. */}
      {isRecording && (
        <div className="shrink-0 bg-[#f7f6f1] px-2 pb-3 pt-1 sm:px-4">
          <div className="mx-auto grid min-w-0 max-w-[750px] grid-cols-1 gap-2">
            {showTranscript && (
              <section id="live-transcript-panel" aria-label="Live transcript" className="live-drawer flex min-w-0 flex-col overflow-hidden rounded-2xl border border-stone-200 bg-white shadow-sm">
                <div className="flex shrink-0 items-center justify-between border-b border-gray-100 px-4 py-1.5">
                  <span className="text-sm font-medium text-gray-700">Transcript</span>
                  <div className="flex items-center gap-1">
                    <button
                      onClick={copyTranscript}
                      className="rounded-md p-1.5 text-gray-500 hover:bg-gray-100"
                      title="Copy transcript"
                      aria-label="Copy transcript"
                    >
                      <Copy className="h-4 w-4" />
                    </button>
                    <button
                      onClick={() => {
                        setActivePanel(null);
                        transcriptToggleRef.current?.focus();
                      }}
                      className="rounded-md p-1.5 text-gray-500 hover:bg-gray-100"
                      title="Hide transcript"
                      aria-label="Hide transcript"
                    >
                      <X className="h-4 w-4" />
                    </button>
                  </div>
                </div>
                {speakerLabels.length > 0 && (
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
                <div className="min-h-0 flex-1 px-5 py-3">
                  <VirtualizedTranscriptView
                    snapshotJump={snapshotJump}
                    segments={segments}
                    isRecording={isRecording}
                    isPaused={isPaused}
                    isProcessing={isProcessingStop}
                    isStopping={isStopping}
                    enableStreaming={isRecording}
                    groupSpeakerRows
                    showConfidence={true}
                  />
                </div>
              </section>
            )}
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
                onOpen: () => setActivePanel('chat'),
                onClose: closeChat,
                audioControls: (
                  <div className="live-audio flex shrink-0 items-center rounded-full border border-stone-200 bg-white px-1 shadow-sm">
                    <button
                      ref={transcriptToggleRef}
                      type="button"
                      onClick={() => setActivePanel(showTranscript ? null : 'transcript')}
                      className={`flex h-9 items-center gap-1 rounded-full px-2 text-xs font-medium hover:bg-stone-100 focus-visible:outline focus-visible:outline-2 focus-visible:outline-stone-500 ${showTranscript ? 'bg-stone-100 text-gray-900' : 'text-gray-600'}`}
                      aria-label={showTranscript ? 'Hide transcript' : 'Show transcript'}
                      aria-expanded={showTranscript}
                      aria-controls={showTranscript ? 'live-transcript-panel' : undefined}
                      title={showTranscript ? 'Hide transcript' : 'Show transcript'}
                    >
                      <AudioLines className="h-4 w-4" aria-hidden />
                      <span className="live-transcript-label">Transcript</span>
                      <ChevronUp className={`h-3 w-3 motion-safe:transition-transform ${showTranscript ? 'rotate-180' : ''}`} aria-hidden />
                    </button>
                    {recordingControls}
                  </div>
                ),
                askToggle: (
                  <button
                    ref={chatToggleRef}
                    type="button"
                    onClick={showChat ? closeChat : () => setActivePanel('chat')}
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
