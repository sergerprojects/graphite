'use client';

import { type ReactNode, useEffect, useRef, useState } from 'react';
import { ArrowUp, Maximize2, Minimize2, SquarePen, X } from 'lucide-react';
import ReactMarkdown from 'react-markdown';
import { createPortal } from 'react-dom';
import { askMeeting, type ChatTurn } from '@/lib/chat';
import { useLiveContent } from '@/lib/live-content';
import { SavedPrompt, promptDefaults, loadPrompts } from '@/lib/prompts';
import { ShareToSlack } from '@/components/Slack/ShareToSlack';
import { ChatProviderConnection } from '@/components/AI/ChatProviderConnection';
import { AIProviderSettings } from '@/components/AI/AIProviderSettings';
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle, DialogTrigger } from '@/components/ui/dialog';
import { useMeetingAi } from '@/hooks/useMeetingAi';

interface Props {
  /** Latest transcript as plain text, with speaker names. */
  getTranscript: () => string | Promise<string>;
  notes: string;
  title: string;
  attendees: string[];
  /** The meeting is over: answer about the whole call, and the placeholder says so. */
  finished?: boolean;
  snapshotFolder?: string | null;
  /** Live workspace owns which panel is visible so chat and transcript cannot overlap. */
  dock?: {
    open: boolean;
    onOpen: () => void;
    onClose: () => void;
    audioControls: ReactNode;
    askToggle: ReactNode;
  };
}

/** Ask about a meeting while it happens or after. */
export function LiveChat({ getTranscript, notes, title, attendees, finished = false, snapshotFolder, dock }: Props) {
  const [turns, setTurns] = useState<ChatTurn[]>([]);
  const [input, setInput] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [open, setOpen] = useState(false);
  // Pop the chat out to the whole window, like a full chat page.
  const [expanded, setExpanded] = useState(false);
  const inputRef = useRef<HTMLInputElement>(null);
  const messagesRef = useRef<HTMLDivElement>(null);
  const visible = dock?.open ?? open;
  useEffect(() => {
    if (dock?.open) inputRef.current?.focus({ preventScroll: true });
  }, [dock?.open]);
  const updates = useLiveContent()?.prompts;
  const [prompts, setPrompts] = useState<SavedPrompt[]>([]);
  const { provider, label, loading, connection } = useMeetingAi();
  const canAsk = !busy && provider !== null && connection.status === 'ready';

  useEffect(() => {
    const load = () => setPrompts(loadPrompts(promptDefaults(updates)));
    load();
    window.addEventListener('graphite-prompts-changed', load);
    return () => window.removeEventListener('graphite-prompts-changed', load);
  }, [updates]);

  useEffect(() => {
    const scroller = messagesRef.current;
    if (scroller) scroller.scrollTop = scroller.scrollHeight;
  }, [turns, busy, visible, expanded]);

  useEffect(() => {
    if (!expanded) return;
    const onKey = (e: KeyboardEvent) => e.key === 'Escape' && setExpanded(false);
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [expanded]);

  const showConversation = () => {
    if (dock) dock.onOpen();
    else setOpen(true);
  };

  const ask = async (question: string) => {
    const q = question.trim();
    if (!q || !canAsk || !provider) return;
    showConversation();
    setError(null);
    setInput('');
    const history = turns;
    setTurns([...history, { role: 'user', text: q }]);
    setBusy(true);
    try {
      const answer = await askMeeting({ question: q, transcript: await getTranscript(), notes, title, attendees, history, provider, finished, snapshotFolder });
      setTurns(t => [...t, { role: 'assistant', text: answer }]);
    } catch (e) {
      setTurns(history);
      setInput(draft => draft || q);
      setError(typeof e === 'string' ? e : 'Something went wrong. Try again.');
    } finally {
      setBusy(false);
    }
  };

  const md =
    'text-gray-900 [&_p]:mb-3 [&_ul]:mb-3 [&_ul]:ml-5 [&_ul]:list-disc [&_ol]:mb-3 [&_ol]:ml-5 [&_ol]:list-decimal [&_li]:mb-1 [&_strong]:font-semibold [&_h1]:mb-2 [&_h1]:text-lg [&_h1]:font-semibold [&_h2]:mb-2 [&_h2]:font-semibold [&_h3]:mb-1 [&_h3]:font-semibold';

  const messages = (big: boolean) => (
    <div className={big ? 'space-y-6 text-[16px] leading-7' : 'space-y-3 text-[15px] leading-6'}>
      {turns.map((t, i) =>
        t.role === 'user' ? (
          big ? (
            <div key={i} className="flex justify-end">
              <div className="max-w-[80%] rounded-2xl bg-gray-200/70 px-4 py-2 text-gray-900">{t.text}</div>
            </div>
          ) : (
            <div key={i} className="text-gray-500">{t.text}</div>
          )
        ) : (
          <div key={i} className={md}>
            <ReactMarkdown>{t.text}</ReactMarkdown>
          </div>
        )
      )}
      {busy && <div className="animate-pulse text-gray-400">Thinking…</div>}
      {error && <div className="text-sm text-red-600">{error}</div>}
    </div>
  );

  const closeAskOnEscape = dock?.open ? (event: KeyboardEvent) => {
    event.preventDefault();
    dock.onClose();
  } : undefined;

  // Wrap complete pills. Bound the prompt list independently of the messages
  // and dock so a long custom list cannot push the controls off screen.
  const promptClass = 'min-h-7 max-w-full shrink-0 snap-start whitespace-normal rounded-full border border-gray-200 px-2.5 py-1 text-xs leading-4 text-gray-700 [overflow-wrap:anywhere] hover:bg-gray-50 disabled:opacity-50';
  const promptActions = (
    <div role="group" aria-label="Quick questions"
      className={`flex min-w-0 snap-y flex-wrap items-start gap-1.5 overflow-x-hidden overflow-y-auto overscroll-contain custom-scrollbar ${dock ? 'max-h-[3.875rem] [@media(max-height:460px)]:max-h-7' : 'max-h-24 [@media(max-height:460px)]:max-h-[3.875rem]'}`}>
      {prompts.map(q => (
        <button
          key={q.id}
          onClick={() => ask(q.question)}
          disabled={!canAsk}
          className={promptClass}
        >
          {q.label}
        </button>
      ))}
      <ShareToSlack
        snapshotFolder={snapshotFolder}
        title={title}
        attendees={attendees}
        kinds={['followup', 'short']}
        nonModal={Boolean(dock)}
        onEscapeKeyDown={closeAskOnEscape}
        getBody={async () => `${notes.trim() ? `My notes:\n${notes.trim()}\n\n` : ''}Transcript:\n${await getTranscript()}`}
        trigger={open => (
          <button
            onClick={open}
            className={promptClass}
          >
            Slack follow-up
          </button>
        )}
      />
    </div>
  );

  const placeholder = !visible && turns.length > 0 ? 'Continue chat…' : 'Ask about this meeting…';

  const composer = (big: boolean) => (
    <div className={dock
      ? 'live-question min-w-0 rounded-[23px] border border-stone-200 bg-white p-1.5 shadow-sm'
      : `rounded-2xl border border-gray-200 bg-white/95 p-2 shadow-lg backdrop-blur ${big ? 'p-3' : ''}`}>
      {!dock && <div className="mb-1.5 min-w-0">{promptActions}</div>}
      <div className={`flex items-center ${dock ? 'gap-1' : 'gap-2'}`}>
        <input
          ref={dock ? inputRef : undefined}
          value={input}
          onChange={e => setInput(e.target.value)}
          onClick={() => {
            if ((dock || turns.length > 0) && !visible) showConversation();
          }}
          onKeyDown={e => {
            if (e.key !== 'Enter' || e.shiftKey || e.nativeEvent.isComposing) return;
            e.preventDefault();
            void ask(input);
          }}
          placeholder={big ? 'Ask anything about this meeting' : placeholder}
          className="min-w-0 flex-1 bg-transparent px-2 py-1.5 text-[15px] text-gray-900 outline-none placeholder:text-gray-400"
          aria-label="Ask about this meeting"
          autoFocus={big}
        />
        {/* The live provider belongs to the scope it opened in and closes with Ask. */}
        <Dialog key={dock?.open ? 'ask-provider' : 'composer-provider'} modal={!dock}>
          <DialogTrigger asChild>
            <button
              type="button"
              disabled={loading || busy}
              className="shrink-0 rounded-md px-1.5 py-1 text-xs font-medium text-gray-700 hover:bg-gray-100 disabled:opacity-60"
              aria-label={loading ? 'Loading AI provider' : `Change Graphite AI provider (currently ${label})`}
            >
              {loading ? 'Loading AI…' : label}
            </button>
          </DialogTrigger>
          <DialogContent
            className={dock ? 'top-[calc(50%-2rem)] max-h-[calc(100dvh-8rem)] overflow-y-auto' : 'max-h-[calc(100dvh-2rem)] overflow-y-auto'}
            onEscapeKeyDown={closeAskOnEscape}
          >
            <DialogHeader>
              <DialogTitle>Graphite AI provider</DialogTitle>
              <DialogDescription>Changes apply across Graphite.</DialogDescription>
            </DialogHeader>
            <AIProviderSettings />
          </DialogContent>
        </Dialog>
        {!big && !dock && (
          <button
            onClick={() => {
              setExpanded(true);
              setOpen(true);
            }}
            className="rounded p-1.5 text-gray-400 hover:bg-gray-100 hover:text-gray-700"
            aria-label="Open chat in full window"
            title="Open chat in full window"
          >
            <Maximize2 className="h-4 w-4" />
          </button>
        )}
        <button
          onClick={() => ask(input)}
          disabled={!canAsk || !input.trim()}
          className="flex h-8 w-8 shrink-0 items-center justify-center rounded-full bg-gray-900 text-white disabled:opacity-30"
          aria-label="Send"
        >
          <ArrowUp className="h-4 w-4" />
        </button>
      </div>
      <div className={dock ? 'live-question-info' : undefined}>
      {provider === 'local' && connection.status === 'missing' && (
        <p className="px-2 pb-1 pt-0.5 text-xs text-gray-600">Open the provider settings above to download the local model.</p>
      )}
      {!loading && !provider && (
        <p className="px-2 pb-1 pt-0.5 text-xs text-gray-600">Choose an AI provider above to use meeting chat with this setup.</p>
      )}
      {(provider === 'claude' || provider === 'chatgpt') && (
        <>
          <ChatProviderConnection provider={provider} connection={connection} />
          <p className="px-2 pb-1 pt-0.5 text-xs text-gray-600">
            Sending shares your question, transcript, notes, meeting details and this chat history with {label}. Screen text is included only if enabled in Settings.
          </p>
        </>
      )}
      </div>
    </div>
  );

  if (dock) {
    return (
      <>
        {dock.open && (
          <section id="live-chat-panel" aria-label="Meeting chat" className="live-drawer flex min-w-0 flex-col overflow-hidden rounded-2xl border border-stone-200 bg-white shadow-sm">
            <div className="live-chat-heading flex shrink-0 items-center justify-between border-b border-gray-100 px-4 py-2 text-sm font-medium text-gray-700">
              Ask this meeting
              <span className="text-xs font-normal text-gray-500">Esc to close</span>
            </div>
            <div ref={messagesRef} className="min-h-0 flex-1 overflow-y-auto overscroll-contain break-words px-4 py-3" role="log" aria-label="Chat messages">
              {turns.length > 0 || busy || error ? messages(false) : (
                <p className="text-sm text-gray-500">Ask about the meeting or choose a prompt.</p>
              )}
            </div>
            <div className="min-w-0 shrink-0 border-t border-gray-100 px-3 py-2">
              {promptActions}
            </div>
          </section>
        )}
        <div role="group" aria-label="Live meeting controls" className="live-dock relative z-[60] min-w-0">
          {dock.audioControls}
          {composer(false)}
          {dock.askToggle}
        </div>
      </>
    );
  }

  if (expanded && typeof document !== 'undefined') {
    // Portal: a transformed ancestor would otherwise pin "fixed" to its own box.
    return createPortal(
      <div className="fixed inset-0 z-50 flex flex-col bg-gray-50" role="dialog" aria-label="Chat">
        <div className="flex items-center justify-between border-b border-gray-200 px-4 py-2.5">
          <div className="flex min-w-0 items-center gap-3">
            <button
              onClick={() => setExpanded(false)}
              className="flex items-center gap-1.5 rounded-lg px-2 py-1.5 text-sm text-gray-700 hover:bg-gray-100"
              aria-label="Back to the meeting"
            >
              <Minimize2 className="h-4 w-4" /> Back to meeting
            </button>
            <span className="truncate rounded-full border border-gray-200 bg-white px-3 py-1 text-xs text-gray-700">
              {title?.trim() || 'This meeting'}
            </span>
          </div>
          <button
            onClick={() => {
              setTurns([]);
              setError(null);
            }}
            disabled={turns.length === 0 && !error}
            className="flex items-center gap-1.5 rounded-lg border border-gray-200 bg-white px-3 py-1.5 text-sm text-gray-700 hover:bg-gray-50 disabled:opacity-40"
          >
            <SquarePen className="h-4 w-4" /> New chat
          </button>
        </div>
        <div ref={messagesRef} className="min-h-0 flex-1 overflow-y-auto px-6 py-8">
          <div className="mx-auto max-w-3xl">
            {turns.length === 0 && !busy && !error ? (
              <div className="pt-24 text-center text-gray-400">Ask anything about this meeting.</div>
            ) : (
              messages(true)
            )}
          </div>
        </div>
        <div className="px-6 pb-6">
          <div className="mx-auto max-w-3xl">{composer(true)}</div>
        </div>
      </div>,
      document.body
    );
  }

  return (
    <div className="relative min-w-0 flex-1">
      <div>
        {open && (turns.length > 0 || busy || error) && (
          <div className="absolute bottom-full left-0 right-0 mb-2 flex max-h-[45vh] flex-col overflow-hidden rounded-2xl border border-gray-200 bg-white shadow-lg">
            <div className="flex shrink-0 justify-end gap-1 border-b border-gray-100 px-3 py-2">
              <button
                className="rounded p-1 text-gray-400 hover:bg-gray-100 hover:text-gray-700"
                onClick={() => setExpanded(true)}
                aria-label="Open chat in full window"
                title="Open chat in full window"
              >
                <Maximize2 className="h-4 w-4" />
              </button>
              <button
                className="rounded p-1 text-gray-400 hover:bg-gray-100 hover:text-gray-700"
                onClick={() => setOpen(false)}
                aria-label="Hide chat"
              >
                <X className="h-4 w-4" />
              </button>
            </div>
            <div ref={messagesRef} className="min-h-0 overflow-y-auto overscroll-contain break-words p-4">
              {messages(false)}
            </div>
          </div>
        )}
        {composer(false)}
      </div>
    </div>
  );
}
