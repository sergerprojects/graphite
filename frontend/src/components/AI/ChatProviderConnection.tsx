'use client';

import { useEffect, useState } from 'react';
import { usePlatform } from '@/hooks/usePlatform';
import { chatProviderStatus, openExternal, signInChatProvider, type ChatProvider, type ChatProviderStatus } from '@/lib/chat';

const PROVIDERS = {
  claude: { name: 'Claude', app: 'the Claude desktop app', install: 'Get Claude', url: 'https://claude.com/download' },
  chatgpt: { name: 'ChatGPT', app: 'the ChatGPT desktop app', install: 'Get ChatGPT', url: 'https://chatgpt.com/download' },
};

export function useChatProviderConnection(provider: ChatProvider | null) {
  const [check, setCheck] = useState(0);
  const [result, setResult] = useState<{ provider: ChatProvider; check: number; status: ChatProviderStatus }>();
  const [signingIn, setSigningIn] = useState(false);
  const [signInError, setSignInError] = useState<ChatProvider | null>(null);
  const status = result?.provider === provider && result.check === check ? result.status : 'checking';

  useEffect(() => {
    if (!provider) return;
    let active = true;
    const record = (status: ChatProviderStatus) => {
      if (active) setResult({ provider, check, status });
    };
    chatProviderStatus(provider).then(record, () => record('unavailable'));
    return () => { active = false; };
  }, [provider, check]);

  function recheck() {
    setSignInError(null);
    setCheck(previous => previous + 1);
  }

  async function signIn() {
    if (!provider || signingIn) return;
    setSigningIn(true);
    setSignInError(null);
    try {
      await signInChatProvider(provider);
      recheck();
    } catch {
      setSignInError(provider);
    } finally {
      setSigningIn(false);
    }
  }

  return { status, signingIn, signInError: provider !== null && signInError === provider, recheck, signIn };
}

export function ChatProviderConnection({
  provider, connection,
}: {
  provider: ChatProvider;
  connection: ReturnType<typeof useChatProviderConnection>;
}) {
  const { name, app, install, url } = PROVIDERS[provider];
  const { status, signingIn, signInError, recheck, signIn } = connection;
  const platform = usePlatform();
  if (status === 'ready') return null;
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
      {status === 'signed_out' && <button type="button" className="font-medium underline" onClick={() => void signIn()}>
        Sign in to {name}
      </button>}
      {status === 'missing' && <button type="button" className="font-medium underline" onClick={() => void openExternal(url)}>{install}</button>}
      <button type="button" className="underline" onClick={recheck}>Check again</button>
      {status === 'missing' && provider === 'claude' && platform === 'macos' && (
        <p className="w-full">Open the Code tab in Claude to finish setup.</p>
      )}
      {signInError && <p role="alert" className="w-full text-red-700">Couldn’t finish signing in. Try again.</p>}
    </div>
  );
}
