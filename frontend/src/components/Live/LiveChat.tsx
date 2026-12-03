'use client';

import { type RefObject, useEffect, useRef, useState } from 'react';
import { ArrowUp, Maximize2, MessageSquare, Minimize2, SquarePen, X } from 'lucide-react';
import ReactMarkdown from 'react-markdown';
import { createPortal } from 'react-dom';
import { askMeeting, type ChatModel, type ChatProvider, type ChatTurn } from '@/lib/chat';
import { SavedPrompt, loadPrompts } from '@/lib/prompts';
import { ShareToSlack } from '@/components/Slack/ShareToSlack';
import { ChatProviderConnection, useChatProviderConnection } from '@/components/AI/ChatProviderConnection';

const MODELS: { value: ChatModel; label: string }[] = [
  { value: 'haiku', label: 'Fast' },
  { value: 'sonnet', label: 'Balanced' },
  { value: 'opus', label: 'Deep' },
];
const PROVIDER_PREFERENCE = 'graphite.meetingChatProvider';

interface Props {
  /** Latest transcript as plain text, with speaker names. */
  getTranscript: () => string | Promise<string>;
  notes: string;
  title: string;
  attendees: string[];
  /** The meeting is over: answer about the whole call, and the placeholder says so. */
  finished?: boolean;
  /** Live workspace owns which panel is visible so chat and transcript cannot overlap. */
  dock?: {
    open: boolean;
    onOpenChange: (open: boolean) => void;
    toggleRef: RefObject<HTMLButtonElement>;
  };
}

/** Ask about a meeting while it happens or after. */
export function LiveChat({ getTranscript, notes, title, attendees, finished = false, dock }: Props) {
  const [turns, setTurns] = useState<ChatTurn[]>([]);
  const [input, setInput] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [model, setModel] = useState<ChatModel>('sonnet');
  const [provider, setProvider] = useState<ChatProvider>('claude');
  const [loadedProvider, setLoadedProvider] = useState(false);
  const [open, setOpen] = useState(false);
  // Pop the chat out to the whole window, like a full chat page.
  const [expanded, setExpanded] = useState(false);
  const messagesRef = useRef<HTMLDivElement>(null);
  const visible = dock?.open ?? open;
  const [prompts, setPrompts] = useState<SavedPrompt[]>([]);
  const usingChatGPT = provider === 'chatgpt';
  const connection = useChatProviderConnection(loadedProvider ? provider : null);
  const canAsk = !busy && connection.status === 'ready';

  useEffect(() => {
    try {
      const saved = window.localStorage.getItem(PROVIDER_PREFERENCE);
      if (saved === 'chatgpt' || saved === 'claude') setProvider(saved);
    } catch {
      // The current chat still works when browser storage is unavailable.
    }
    setLoadedProvider(true);
  }, []);

  function changeProvider(next: ChatProvider) {
    setProvider(next);
    setError(null);
    try {
      window.localStorage.setItem(PROVIDER_PREFERENCE, next);
    } catch {
      // Keep the selection for this chat.
    }
  }

  useEffect(() => {
    const load = () => setPrompts(loadPrompts());
    load();
    window.addEventListener('graphite-prompts-changed', load);
    return () => window.removeEventListener('graphite-prompts-changed', load);
  }, []);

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
    if (dock) dock.onOpenChange(true);
    else setOpen(true);
  };

  const ask = async (question: string) => {
    const q = question.trim();
    if (!q || !canAsk) return;
    showConversation();
    setError(null);
    setInput('');
    const history = turns;
    setTurns([...history, { role: 'user', text: q }]);
    setBusy(true);
    try {
      const answer = await askMeeting({ question: q, transcript: await getTranscript(), notes, title, attendees, history, model, provider, finished });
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

  const promptActions = (
    <>
      {prompts.map(q => (
        <button
          key={q.id}
          onClick={() => ask(q.question)}
          disabled={!canAsk}
          className="rounded-full border border-gray-200 px-2.5 py-1 text-xs text-gray-700 hover:bg-gray-50 disabled:opacity-50"
        >
          {q.label}
        </button>
      ))}
      <ShareToSlack
        title={title}
        attendees={attendees}
        kinds={['followup', 'short']}
        getBody={async () => `${notes.trim() ? `My notes:\n${notes.trim()}\n\n` : ''}Transcript:\n${await getTranscript()}`}
        trigger={open => (
          <button
            onClick={open}
            className="rounded-full border border-gray-200 px-2.5 py-1 text-xs text-gray-700 hover:bg-gray-50"
          >
            Slack follow-up
          </button>
        )}
      />
    </>
  );

  const placeholder = !visible && turns.length > 0 ? 'Continue chat…' : 'Ask about this meeting…';

  const composer = (big: boolean) => (
    <div className={dock
      ? 'rounded-xl border border-stone-200 bg-white p-1 focus-within:border-stone-400'
      : `rounded-2xl border border-gray-200 bg-white/95 p-2 shadow-lg backdrop-blur ${big ? 'p-3' : ''}`}>
      {!dock && <div className="mb-1.5 flex flex-wrap gap-1.5">{promptActions}</div>}
      <div className={`flex items-center ${dock ? 'gap-1' : 'gap-2'}`}>
        {dock && (
          <button
            ref={dock.toggleRef}
            onClick={() => dock.onOpenChange(!dock.open)}
            className={`grid h-9 w-9 shrink-0 place-items-center rounded-lg hover:bg-stone-100 focus-visible:outline focus-visible:outline-2 focus-visible:outline-stone-500 ${dock.open ? 'bg-stone-100 text-gray-900' : 'text-gray-600'}`}
            title={dock.open ? 'Collapse AI chat' : 'Open AI chat'}
            aria-label={dock.open ? 'Collapse AI chat' : 'Open AI chat'}
            aria-expanded={dock.open}
            aria-controls={dock.open ? 'live-chat-panel' : undefined}
          >
            <MessageSquare className="h-4 w-4" />
          </button>
        )}
        <input
          value={input}
          onChange={e => setInput(e.target.value)}
          onClick={() => {
            if (turns.length > 0 && !visible) showConversation();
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
        <select
          value={provider}
          onChange={e => changeProvider(e.target.value as ChatProvider)}
          disabled={!loadedProvider || busy || connection.signingIn}
          className="rounded-md bg-transparent px-1 py-1 text-xs font-medium text-gray-700 hover:bg-gray-100 disabled:opacity-60"
          aria-label="AI provider"
        >
          <option value="claude">Claude</option>
          <option value="chatgpt">ChatGPT</option>
        </select>
        {!usingChatGPT && (
          <select
            value={model}
            onChange={e => setModel(e.target.value as ChatModel)}
            className="rounded-md bg-transparent px-1 py-1 text-xs text-gray-500 hover:bg-gray-100"
            aria-label="Answer speed"
          >
            {MODELS.map(m => (
              <option key={m.value} value={m.value}>
                {m.label}
              </option>
            ))}
          </select>
        )}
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
      {loadedProvider && <ChatProviderConnection provider={provider} connection={connection} />}
      {(visible || expanded || usingChatGPT) && (
        <p className="px-2 pb-1 pt-0.5 text-xs text-gray-600">
          Sending shares your question, transcript, notes, meeting details and this chat history with {usingChatGPT ? 'ChatGPT via your signed-in account' : 'Claude via Claude Code'}.
        </p>
      )}
    </div>
  );

  if (dock) {
    return (
      <>
        {dock.open && (
          <section id="live-chat-panel" aria-label="Meeting chat" className="col-span-2 row-start-1 flex h-[min(42dvh,24rem)] flex-col overflow-hidden rounded-xl border border-stone-200 bg-white">
            <div className="flex shrink-0 items-center justify-between border-b border-gray-100 px-4 py-1.5">
              <span className="text-sm font-medium text-gray-700">Meeting chat</span>
              <button
                onClick={() => {
                  dock.onOpenChange(false);
                  dock.toggleRef.current?.focus();
                }}
                className="flex items-center gap-1.5 rounded-md px-2 py-1.5 text-xs font-medium text-gray-700 hover:bg-gray-100"
                aria-label="Close AI chat"
              >
                <X className="h-4 w-4" /> Close
              </button>
            </div>
            <div ref={messagesRef} className="min-h-0 flex-1 overflow-y-auto overscroll-contain break-words px-4 py-3" role="log" aria-label="Chat messages">
              {turns.length > 0 || busy || error ? messages(false) : (
                <p className="text-sm text-gray-500">Ask about the meeting or choose a prompt.</p>
              )}
            </div>
            <div className="flex shrink-0 gap-1.5 overflow-x-auto whitespace-nowrap border-t border-gray-100 px-3 py-2">
              {promptActions}
            </div>
          </section>
        )}
        <div className="col-span-2 row-start-2 min-w-0 self-end @sm:col-span-1 @sm:col-start-2">
          {composer(false)}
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
