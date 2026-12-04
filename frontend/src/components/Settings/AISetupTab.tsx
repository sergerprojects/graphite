'use client';

import { useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { emit } from '@tauri-apps/api/event';
import { toast } from 'sonner';
import { ChatProviderConnection, useChatProviderConnection } from '@/components/AI/ChatProviderConnection';
import { ModelSettingsModal, type ModelConfig } from '@/components/ModelSettingsModal';
import { PracticeExample } from '@/components/onboarding/PracticeExample';
import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle, DialogTrigger } from '@/components/ui/dialog';
import { useConfig } from '@/contexts/ConfigContext';
import { getCalendarStatus, type CalendarStatus } from '@/lib/calendar';
import type { ChatProvider } from '@/lib/chat';
import { loadMeetingChatProvider, saveMeetingChatProvider } from '@/lib/meeting-chat-preference';
import { PromptSettings } from './PromptSettings';

const summaryProviderLabels: Record<ModelConfig['provider'], string> = {
  'claude-code': 'Claude account',
  chatgpt: 'ChatGPT account',
  'builtin-ai': 'Local model',
  ollama: 'Ollama',
  claude: 'Claude API',
  openai: 'OpenAI API',
  groq: 'Groq',
  openrouter: 'OpenRouter',
  'custom-openai': 'Custom OpenAI',
};

const calendarSourceLabels = {
  claude: 'Claude connector',
  chatgpt: 'ChatGPT Google Calendar',
  google: 'Google Calendar',
  ical: 'Private calendar link',
};

function SummarySettings() {
  const { modelConfig, setModelConfig, isModelConfigLoading } = useConfig();
  const [open, setOpen] = useState(false);
  const [draft, setDraft] = useState(modelConfig);

  const save = async (config: ModelConfig) => {
    try {
      await invoke('api_save_model_config', {
        provider: config.provider,
        model: config.model,
        whisperModel: config.whisperModel,
        apiKey: config.apiKey ?? null,
        ollamaEndpoint: config.ollamaEndpoint ?? null,
      });
    } catch (error) {
      toast.error('Could not save summary settings.');
      throw error;
    }

    setModelConfig(config);
    setOpen(false);
    toast.success('Summary settings saved.');
    void emit('model-config-updated', config).catch(console.error);
  };

  const providerLabel = summaryProviderLabels[modelConfig.provider];
  const modelLabel = modelConfig.model && modelConfig.model !== 'default' ? ` · ${modelConfig.model}` : '';

  return (
    <div className="flex flex-wrap items-center justify-between gap-3 rounded-lg border p-4">
      <div>
        <h3 className="font-medium">Summary model</h3>
        <p className="text-sm text-gray-600">
          {isModelConfigLoading ? 'Loading…' : providerLabel + modelLabel}
        </p>
      </div>
      <Dialog open={open} onOpenChange={nextOpen => {
        if (nextOpen) setDraft(modelConfig);
        setOpen(nextOpen);
      }}>
        <DialogTrigger asChild>
          <Button variant="outline" size="sm" disabled={isModelConfigLoading}>Change summary model</Button>
        </DialogTrigger>
        <DialogContent className="max-h-[calc(100dvh-2rem)] overflow-y-auto">
          <DialogTitle className="sr-only">Summary model</DialogTitle>
          <DialogDescription className="sr-only">Choose how Graphite generates meeting summaries.</DialogDescription>
          <ModelSettingsModal
            modelConfig={draft}
            setModelConfig={setDraft}
            onSave={save}
            skipInitialFetch
            layout="dialog"
          />
        </DialogContent>
      </Dialog>
    </div>
  );
}

export function AISetupTab({ onOpenCalendar }: { onOpenCalendar: () => void }) {
  const claude = useChatProviderConnection('claude');
  const chatgpt = useChatProviderConnection('chatgpt');
  const [calendar, setCalendar] = useState<CalendarStatus>();
  const [chatProvider, setChatProvider] = useState<ChatProvider>('claude');

  useEffect(() => {
    let active = true;
    setChatProvider(loadMeetingChatProvider());
    void getCalendarStatus().then(status => { if (active) setCalendar(status); });
    return () => { active = false; };
  }, []);

  let calendarLabel = 'Checking calendar…';
  if (calendar) {
    calendarLabel = calendar.enabled
      ? (calendar.source ? calendarSourceLabels[calendar.source] : 'Calendar connected')
      : calendar.reason === 'unavailable' ? 'Calendar status unavailable' : 'No calendar connected';
  }

  return (
    <div className="space-y-6">
      <section aria-labelledby="ai-accounts" className="space-y-3">
        <div>
          <h2 id="ai-accounts" className="text-lg font-semibold text-gray-900">AI accounts</h2>
          <p className="text-sm text-gray-600">Connect Claude or ChatGPT for meeting chat and summaries.</p>
        </div>
        <div className="grid gap-3 sm:grid-cols-2">
          {(['claude', 'chatgpt'] as const).map(provider => {
            const connection = provider === 'claude' ? claude : chatgpt;
            return (
              <div key={provider} className="rounded-lg border p-4">
                <h3 className="font-medium">
                  {provider === 'claude' ? 'Claude' : 'ChatGPT'}
                  {connection.status === 'ready' && <span className="ml-2 text-sm font-normal text-green-700">Ready</span>}
                </h3>
                <ChatProviderConnection provider={provider} connection={connection} />
              </div>
            );
          })}
        </div>
        <div className="flex flex-wrap items-center gap-3">
          <label className="flex items-center gap-2 text-sm font-medium">
            Meeting chat
            <select
              value={chatProvider}
              onChange={event => {
                const provider = event.target.value as ChatProvider;
                if (saveMeetingChatProvider(provider)) setChatProvider(provider);
                else toast.error('Could not save your meeting chat preference.');
              }}
              className="rounded-lg border bg-white px-3 py-2 text-sm font-normal"
            >
              <option value="claude">Claude</option>
              <option value="chatgpt">ChatGPT</option>
            </select>
          </label>
          <Dialog>
            <DialogTrigger asChild><Button variant="outline" size="sm">Try meeting chat</Button></DialogTrigger>
            <DialogContent className="max-h-[calc(100dvh-2rem)] overflow-y-auto">
              <DialogHeader>
                <DialogTitle>Try meeting chat</DialogTitle>
                <DialogDescription>Ask Claude or ChatGPT about a fictional meeting.</DialogDescription>
              </DialogHeader>
              <PracticeExample />
            </DialogContent>
          </Dialog>
        </div>
      </section>

      <SummarySettings />

      <section className="space-y-3 rounded-lg border p-4">
        <PromptSettings />
      </section>

      <section className="flex flex-wrap items-center justify-between gap-3 rounded-lg border p-4">
        <div>
          <h3 className="font-medium">Calendar source</h3>
          <p className="text-sm text-gray-600">{calendarLabel}</p>
        </div>
        <Button variant="outline" size="sm" onClick={onOpenCalendar}>Open Calendar settings</Button>
      </section>
    </div>
  );
}
