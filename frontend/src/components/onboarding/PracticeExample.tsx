import React, { useEffect, useId, useRef, useState } from 'react';
import ReactMarkdown from 'react-markdown';
import { ArrowRight, Loader2 } from 'lucide-react';
import { ChatProviderConnection, useChatProviderConnection } from '@/components/AI/ChatProviderConnection';
import { Button } from '@/components/ui/button';
import { askMeeting, type ChatProvider } from '@/lib/chat';
import { loadMeetingChatProvider, saveMeetingChatProvider } from '@/lib/meeting-chat-preference';

const EXAMPLE_NOTES = 'Alex will send the mockup on Thursday. Morgan will collect feedback on Friday.';
const EXAMPLE_QUESTION = 'Who owns each next step, and when is it due?';

export function PracticeExample({ disabled = false, configureChat = false }: { disabled?: boolean; configureChat?: boolean }) {
  const [provider, setProvider] = useState<ChatProvider>('claude');
  const [preferredProvider, setPreferredProvider] = useState<ChatProvider>('claude');
  const [saveFailed, setSaveFailed] = useState(false);
  const [answer, setAnswer] = useState('');
  const [asking, setAsking] = useState(false);
  const [practiceFailed, setPracticeFailed] = useState(false);
  const providerId = useId();
  const inFlight = useRef(false);
  const connection = useChatProviderConnection(provider);
  const connected = connection.status === 'ready';
  const providerName = provider === 'claude' ? 'Claude' : 'ChatGPT';

  useEffect(() => {
    const preferred = loadMeetingChatProvider();
    setProvider(preferred);
    setPreferredProvider(preferred);
  }, []);

  function makePreferred() {
    const saved = saveMeetingChatProvider(provider);
    setSaveFailed(!saved);
    if (saved) setPreferredProvider(provider);
  }

  async function practice() {
    if (inFlight.current || !connected || disabled) return;
    inFlight.current = true;
    setAsking(true);
    setPracticeFailed(false);
    try {
      const reply = await askMeeting({
        provider,
        model: 'sonnet',
        title: 'Fictional planning meeting',
        question: EXAMPLE_QUESTION,
        notes: EXAMPLE_NOTES,
        transcript: '',
        attendees: [],
        history: [],
        finished: true,
      });
      setAnswer(reply);
    } catch {
      setPracticeFailed(true);
    } finally {
      inFlight.current = false;
      setAsking(false);
    }
  }

  return (
    <>
      <section className="space-y-2 rounded-xl border border-gray-200 bg-white p-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <label htmlFor={providerId} className="text-sm font-medium text-gray-900">AI provider</label>
          <select
            id={providerId}
            value={provider}
            disabled={asking || disabled || connection.signingIn}
            onChange={event => {
              setProvider(event.target.value as ChatProvider);
              setAnswer('');
              setPracticeFailed(false);
              setSaveFailed(false);
            }}
            className="rounded-lg border border-gray-200 bg-white px-3 py-2 text-sm text-gray-900"
          >
            <option value="claude">Claude</option>
            <option value="chatgpt">ChatGPT</option>
          </select>
        </div>
        {connected ? <p role="status" className="text-sm text-green-700">{providerName} is connected.</p> : (
          <ChatProviderConnection provider={provider} connection={connection} />
        )}
        {configureChat && connected && preferredProvider !== provider && (
          <Button variant="outline" size="sm" onClick={makePreferred} disabled={asking || disabled}>
            Use {providerName} for meeting chat
          </Button>
        )}
        {saveFailed && <p role="alert" className="text-sm text-red-700">Couldn’t save your meeting chat preference.</p>}
      </section>

      <section aria-label="Fictional meeting practice" className="space-y-3 rounded-xl border border-gray-200 bg-white p-4">
        <div>
          <p className="text-sm font-medium text-gray-900">Sample notes</p>
          <p className="mt-1 text-sm text-gray-700">{EXAMPLE_NOTES}</p>
        </div>
        <div>
          <p className="text-sm font-medium text-gray-900">Practice question</p>
          <p className="mt-1 text-sm text-gray-700">{EXAMPLE_QUESTION}</p>
        </div>
        <p className="text-xs text-gray-600">The practice button sends this example to {providerName}. It uses no real meeting data.</p>
        <Button onClick={practice} disabled={!connected || asking || disabled} variant="outline">
          {asking ? <><Loader2 className="animate-spin" /> Asking {providerName}…</> : <><ArrowRight /> Ask practice question</>}
        </Button>
        {practiceFailed && <p role="alert" className="text-sm text-red-700">Couldn’t get an answer. Check your connection and try again.</p>}
        {answer && (
          <div role="status" aria-label="Practice answer" className="space-y-2 break-words rounded-lg bg-gray-50 p-3 text-sm text-gray-800 [&_ol]:list-decimal [&_ol]:pl-4 [&_ul]:list-disc [&_ul]:pl-4">
            <ReactMarkdown>{answer}</ReactMarkdown>
          </div>
        )}
      </section>
    </>
  );
}
