'use client';

import { useCallback, useEffect, useState } from 'react';
import { usePlatform } from '@/hooks/usePlatform';
import { chatProviderStatus, openExternal, signInChatProvider, verifyChatProvider, type ChatProvider, type MeetingAiProvider, type ChatProviderStatus } from '@/lib/chat';

const PROVIDERS = {
  claude: { name: 'Claude', app: 'the Claude desktop app', install: 'Get Claude', url: 'https://claude.com/download' },
  chatgpt: { name: 'ChatGPT', app: 'the ChatGPT desktop app', install: 'Get ChatGPT', url: 'https://chatgpt.com/download' },
};

export function useChatProviderConnection(provider: MeetingAiProvider | null, model?: string) {
  const [check, setCheck] = useState(0);
  const [result, setResult] = useState<{ provider: MeetingAiProvider; model?: string; check: number; status: ChatProviderStatus }>();
  const [signingIn, setSigningIn] = useState(false);
  const [signInError, setSignInError] = useState<ChatProvider | null>(null);
  const status = result?.provider === provider && result.model === model && result.check === check ? result.status : 'checking';

  useEffect(() => {
    if (!provider) return;
    let active = true;
    const record = (status: ChatProviderStatus) => {
      if (active) setResult({ provider, model, check, status });
    };
    chatProviderStatus(provider).then(record, () => record('unavailable'));
    return () => { active = false; };
  }, [provider, model, check]);

  const recheck = useCallback(() => {
    setSignInError(null);
    setCheck(previous => previous + 1);
  }, []);

  async function signIn() {
    if (!provider || provider === 'local' || signingIn) return;
    setSigningIn(true);
    setSignInError(null);
    try {
      await signInChatProvider(provider);
      recheck();
      return true;
    } catch {
      setSignInError(provider);
    } finally {
      setSigningIn(false);
    }
  }

  return { status, signingIn, signInError: provider !== null && signInError === provider, recheck, signIn };
}

type ConnectionProps = {
  provider: ChatProvider;
  connection?: ReturnType<typeof useChatProviderConnection>;
  showVerification?: boolean;
};

export function ChatProviderConnection({ provider, connection, showVerification = !connection }: ConnectionProps) {
  const own = useChatProviderConnection(connection ? null : provider);
  return <ConnectionActions key={provider} provider={provider} connection={connection ?? own} showVerification={showVerification} />;
}

function ConnectionActions({ provider, connection, showVerification }: {
  showVerification: boolean;
  provider: ChatProvider;
  connection: ReturnType<typeof useChatProviderConnection>;
}) {
  const { name, app, install, url } = PROVIDERS[provider];
  const { status, signingIn, signInError, recheck, signIn } = connection;
  const platform = usePlatform();
  const [verification, setVerification] = useState<'idle' | 'pending' | 'verified' | 'failed'>('idle');

  async function verify() {
    setVerification('pending');
    try {
      await verifyChatProvider(provider);
      setVerification('verified');
    } catch {
      setVerification('failed');
      recheck();
    }
  }

  async function connect() {
    setVerification('idle');
    if (await signIn() && showVerification) await verify();
  }

  if (status === 'ready' && !showVerification) return null;
  if (verification === 'pending') return <p role="status" className="px-2 py-1 text-xs text-gray-600">
    Waiting for {name} to answer a fictional question…
  </p>;
  if (status === 'ready') return (
    <div className="flex flex-wrap items-center gap-x-3 gap-y-1 px-2 py-1 text-xs text-gray-700">
      {verification === 'verified'
        ? <span role="status" className="font-medium text-green-700">Verified · {name} answered</span>
        : verification === 'failed'
          ? <span role="alert">{name} didn’t return the expected answer. Check your work account and network.</span>
          : <span>Signed in. Verify with one fictional question.</span>}
      <button type="button" className="font-medium underline" onClick={() => void verify()}>
        {verification === 'verified' ? 'Verify again' : verification === 'failed' ? 'Retry verification' : 'Verify'}
      </button>
    </div>
  );
  if (status === 'checking' || signingIn) {
    return <p role="status" className="px-2 py-1 text-xs text-gray-600">
      {signingIn ? `Finish signing in to ${name} in your browser. Choose your work account if you use Graphite for work.` : `Checking your ${name} connection…`}
    </p>;
  }
  return (
    <div className="flex flex-wrap items-center gap-x-2 gap-y-1 px-2 py-1 text-xs text-gray-700">
      <span>{status === 'signed_out'
        ? `Sign in to use ${name} in Graphite. Choose your work account if you use Graphite for work.`
        : status === 'missing'
          ? `Install ${app} to connect your account.`
          : `Couldn’t check your ${name} connection.`}</span>
      {status === 'signed_out' && <button type="button" className="font-medium underline" onClick={() => void connect()}>
        Sign in to {name}
      </button>}
      {status === 'missing' && <button type="button" className="font-medium underline" onClick={() => void openExternal(url)}>{install}</button>}
      <button type="button" className="underline" onClick={recheck}>Check again</button>
      {status === 'missing' && provider === 'claude' && platform === 'macos' && (
        <p className="w-full">Open the Code tab in Claude to finish setup.</p>
      )}
      {showVerification && status === 'signed_out' && <p className="w-full">After browser sign-in, Graphite asks one fictional question to verify access.</p>}
      {signInError && <p role="alert" className="w-full text-red-700">Couldn’t finish signing in. Try again.</p>}
    </div>
  );
}
