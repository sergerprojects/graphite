'use client';

import React, { useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { ChevronDown, ExternalLink, Users, Sparkles, MessageCircle } from 'lucide-react';
import { CalendarSettings, type CalendarConnectionState } from '@/components/Calendar/CalendarSettings';
import { ChatProviderConnection, useChatProviderConnection } from '@/components/AI/ChatProviderConnection';
import { Button } from '@/components/ui/button';
import { directory, saveDirectory } from '@/lib/directory';
import type { ChatProvider } from '@/lib/chat';

const names = { claude: 'Claude', chatgpt: 'ChatGPT' };
const links = { claude: 'https://claude.ai/settings/connectors', chatgpt: 'https://chatgpt.com/plugins/slack' };

function SlackDirectory({ onVerified }: { onVerified?: (ok: boolean) => void }) {
  const [saved, setSaved] = useState(directory);
  const [provider, setProvider] = useState<ChatProvider>(saved?.provider ?? 'chatgpt');
  const account = useChatProviderConnection(provider);
  const [state, setState] = useState<'idle'|'opening'|'waiting'|'checking'|'verified'|'failed'>('idle');
  const [error, setError] = useState('');
  const run = useRef(0);
  const waiting = useRef(false);
  const current = saved?.provider === provider;
  const busy = state === 'checking' || state === 'opening';

  useEffect(() => () => { run.current++; waiting.current = false; }, []);
  async function check() {
    waiting.current = false;
    const id = ++run.current;
    setState('checking');
    setError('');
    try {
      await invoke('slack_check_connection', { provider });
      if (id !== run.current) return;
      const next = { provider, enabled: current && saved.enabled };
      saveDirectory(next);
      setSaved(next);
      setState('verified');
      onVerified?.(true);
    } catch (e) {
      if (id !== run.current) return;
      setState('failed');
      onVerified?.(false);
      setError(typeof e === 'string' ? e : 'Couldn’t verify Slack. Check the work account and try again.');
    }
  }
  useEffect(() => {
    const resume = () => {
      if (waiting.current) { account.recheck(); void check(); }
    };
    window.addEventListener('focus', resume);
    return () => window.removeEventListener('focus', resume);
  });

  async function connect() {
    const id = ++run.current;
    setError('');
    setState('opening');
    waiting.current = true;
    try {
      await invoke('open_external', { url: links[provider] });
      if (run.current === id) setState('waiting');
    } catch {
      if (run.current !== id) return;
      waiting.current = false;
      setState('failed');
      setError('Couldn’t open your browser. Try again or check an existing connection.');
    }
  }

  function toggle(enabled: boolean) {
    try {
      const next = { provider, enabled };
      saveDirectory(next);
      setSaved(next);
    } catch { setError('Couldn’t save your preference on this device.'); }
  }

  return <div className="space-y-3 text-sm">
    <p className="text-muted-foreground">Choose which work account can read Slack profiles. Your meeting AI stays unchanged.</p>
    <div className="flex flex-wrap gap-2">
      {(['chatgpt','claude'] as const).map(p =>
        <Button key={p} size="sm" disabled={busy} variant={p === provider ? 'default' : 'outline'}
          aria-pressed={p === provider} onClick={() => {
            if (p === provider) return;
            run.current++; waiting.current = false;
            setProvider(p); setState('idle'); setError('');
          }}>Via {names[p]}</Button>)}
    </div>
    <ChatProviderConnection provider={provider} connection={account} />
    {saved && !current && <p className="text-xs">Slack still uses {names[saved.provider]} until you verify {names[provider]}. Switching turns off automatic lookups.</p>}
    {account.status === 'ready' && <>
      <p className="text-xs text-muted-foreground">In {names[provider]}, choose Slack and authorize your work account. Return here for an automatic directory check.{provider === 'claude' && ' Checks and lookups use Claude tokens.'}</p>
      <div className="flex flex-wrap gap-2">
        <Button variant="outline" size="sm" disabled={busy} onClick={connect}>Connect Slack <ExternalLink className="ml-1 h-3.5 w-3.5" /></Button>
        <Button size="sm" disabled={busy} onClick={check}>{state === 'checking' ? 'Checking Slack…' : 'Verify Slack'}</Button>
      </div>
    </>}
    <div role="status" className="text-xs">
      {state === 'waiting' && 'Finish in your browser, then return to Graphite.'}
      {state === 'verified' && account.status === 'ready' && 'Verified · Slack directory search works.'}
      {state === 'idle' && current && 'Saved on this device. Verify again to check access.'}
    </div>
    {error && <p role="alert" className="text-sm text-red-700">{error}</p>}
    {current && <label className="flex items-start gap-2 border-t pt-3">
      <input type="checkbox" aria-label="Show Slack job titles in meeting invitees" className="mt-1" checked={saved.enabled} disabled={busy || (!saved.enabled && state !== 'verified')}
        onChange={e => toggle(e.target.checked)} />
      <span>Show Slack job titles in meeting invitees
        <span className="mt-1 block text-xs text-muted-foreground">Opening the list sends Salesforce work email addresses to Slack through {names[provider]}. Graphite shows exact matches only. Notes and transcripts stay out of the lookup.</span>
      </span>
    </label>}
  </div>;
}

function Panel({ title, hint, icon: Icon, children }: {title: string; hint: string; icon: typeof Users; children: React.ReactNode}) {
  const [open, setOpen] = useState(false);
  const [visited, setVisited] = useState(false);
  return <section className="rounded-xl border bg-card">
    <button type="button" aria-expanded={open} onClick={() => { setVisited(true); setOpen(!open); }}
      className="flex w-full items-center gap-3 rounded-xl p-4 text-left hover:bg-muted/50">
      <Icon className="h-4 w-4 shrink-0" />
      <span className="flex-1"><span className="block text-sm font-medium">{title}</span>
        <span className="block text-xs text-muted-foreground">{hint}</span></span>
      <ChevronDown className={open ? 'h-4 w-4 rotate-180' : 'h-4 w-4'} />
    </button>
    {visited && <div hidden={!open} className="border-t p-4">{children}</div>}
  </section>;
}

export function ConnectionsTab({ onboarding, onConnectionChange, onSlackVerified }: {
  onboarding?: boolean; onConnectionChange?: (value: CalendarConnectionState) => void; onSlackVerified?: (ok: boolean) => void;
}) {
  return <div className="space-y-3">
    {!onboarding && <div><h2 className="text-lg font-semibold">Connections</h2>
      <p className="text-sm text-muted-foreground">Use your work accounts without API keys. Choose how Graphite processes meetings separately in AI Setup.</p></div>}
    <CalendarSettings section="calendar" onConnectionChange={onConnectionChange} />
    <Panel title="Slack" icon={Users} hint="Look up job titles in live and saved meetings">
      <SlackDirectory onVerified={onSlackVerified} />
    </Panel>
    {(['claude','chatgpt'] as const).map(p =>
      <Panel key={p} title={names[p]} icon={p === 'claude' ? Sparkles : MessageCircle} hint="Sign in and test a sample question">
        <ChatProviderConnection provider={p} />
      </Panel>)}
  </div>;
}
