import React, { useRef, useState } from 'react';
import ReactMarkdown from 'react-markdown';
import { ArrowRight, Loader2 } from 'lucide-react';
import { Button } from '@/components/ui/button';
import { askMeeting } from '@/lib/chat';
import { useMeetingAi } from '@/hooks/useMeetingAi';

const EXAMPLE_NOTES = 'Alex will send the mockup on Thursday. Morgan will collect feedback on Friday.';
const EXAMPLE_QUESTION = 'Who owns each next step, and when is it due?';

export function PracticeExample() {
  const [answer, setAnswer] = useState('');
  const [asking, setAsking] = useState(false);
  const [practiceFailed, setPracticeFailed] = useState(false);
  const inFlight = useRef(false);
  const { provider, label, connection } = useMeetingAi();
  const connected = connection.status === 'ready';

  async function practice() {
    if (inFlight.current || !connected || !provider) return;
    inFlight.current = true;
    setAsking(true);
    setPracticeFailed(false);
    try {
      const reply = await askMeeting({
        provider,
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
      <section aria-label="Fictional meeting practice" className="space-y-3 rounded-xl border border-gray-200 bg-white p-4">
        <div>
          <p className="text-sm font-medium text-gray-900">Sample notes</p>
          <p className="mt-1 text-sm text-gray-700">{EXAMPLE_NOTES}</p>
        </div>
        <div>
          <p className="text-sm font-medium text-gray-900">Practice question</p>
          <p className="mt-1 text-sm text-gray-700">{EXAMPLE_QUESTION}</p>
        </div>
        <p className="text-xs text-gray-600">
          {provider === 'local'
            ? 'The practice example runs on this device once the model is installed.'
            : provider ? `The practice button sends only this fictional example to ${label}.`
            : 'Choose an AI provider to try this fictional example.'}
        </p>
        {provider === 'local' && connection.status === 'missing' && (
          <p className="text-xs text-gray-600">Download the local model to try the example.</p>
        )}
        <Button onClick={practice} disabled={!provider || !connected || asking} variant="outline">
          {asking ? <><Loader2 className="animate-spin" /> Getting an answer…</> : <><ArrowRight /> Ask practice question</>}
        </Button>
        {practiceFailed && <p role="alert" className="text-sm text-red-700">Couldn’t get an answer. Check your AI setup and try again.</p>}
        {answer && (
          <div role="status" aria-label="Practice answer" className="space-y-2 break-words rounded-lg bg-gray-50 p-3 text-sm text-gray-800 [&_ol]:list-decimal [&_ol]:pl-4 [&_ul]:list-disc [&_ul]:pl-4">
            <ReactMarkdown>{answer}</ReactMarkdown>
          </div>
        )}
      </section>
    </>
  );
}
