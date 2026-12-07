'use client';

import { useId, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { emit } from '@tauri-apps/api/event';
import { toast } from 'sonner';
import { BuiltInModelManager } from '@/components/BuiltInModelManager';
import { Button } from '@/components/ui/button';
import { useConfig } from '@/contexts/ConfigContext';
import { DEFAULT_LOCAL_AI_MODEL, AI_PROVIDER_CHOICES, configForAiProvider, meetingAiLabel, meetingAiProvider } from '@/lib/ai-provider';
import type { MeetingAiProvider } from '@/lib/chat';
import { getSummaryModelSizeLabel } from '@/lib/onboarding-summary-model';
import type { ModelConfig } from '@/services/configService';
import { ChatProviderConnection, useChatProviderConnection } from './ChatProviderConnection';

export function useSaveAiModel() {
  const { setModelConfig } = useConfig();
  return async (config: ModelConfig) => {
    await invoke('api_save_model_config', {
      provider: config.provider,
      model: config.model,
      whisperModel: config.whisperModel,
      apiKey: config.apiKey ?? null,
      ollamaEndpoint: config.ollamaEndpoint ?? null,
    });
    setModelConfig(config);
    void emit('model-config-updated', config).catch(() => {});
  };
}

/** The same app-wide choice in Settings, onboarding and meeting chat. */
export function AIProviderSettings() {
  const { modelConfig, isModelConfigLoading } = useConfig();
  const active = isModelConfigLoading ? null : meetingAiProvider(modelConfig);
  const [draft, setDraft] = useState<MeetingAiProvider | null>(null);
  const [showDownload, setShowDownload] = useState(false);
  const [saving, setSaving] = useState(false);
  const savingRef = useRef(false);
  const [error, setError] = useState(false);
  const fieldId = useId();
  const selected = draft ?? active;
  const localModel = configForAiProvider(modelConfig, 'local').model;
  const localModelLabel = localModel === DEFAULT_LOCAL_AI_MODEL ? 'Qwen 3.5 4B' : localModel;
  const localModelSize = getSummaryModelSizeLabel(localModel);
  const account = selected === 'claude' || selected === 'chatgpt' ? selected : null;
  const connection = useChatProviderConnection(account);
  const save = useSaveAiModel();

  async function apply() {
    if (!selected || selected === active || savingRef.current || (account && connection.status !== 'ready')) return;
    savingRef.current = true;
    setSaving(true);
    setError(false);
    try {
      await save(configForAiProvider(modelConfig, selected));
      setDraft(null);
      toast.success('AI provider saved.');
    } catch {
      setError(true);
    } finally {
      savingRef.current = false;
      setSaving(false);
    }
  }

  return (
    <div className="space-y-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <label htmlFor={fieldId} className="text-sm font-medium">AI provider</label>
        <select
          id={fieldId}
          value={selected ?? ''}
          disabled={isModelConfigLoading || saving || connection.signingIn}
          onChange={event => {
            setDraft(event.target.value as MeetingAiProvider);
            setShowDownload(false);
            setError(false);
          }}
          className="rounded-lg border bg-white px-3 py-2 text-sm"
        >
          {selected === null && <option value="" disabled>{isModelConfigLoading ? 'Loading…' : meetingAiLabel(modelConfig)}</option>}
          {AI_PROVIDER_CHOICES.map(choice => <option key={choice.id} value={choice.id}>{choice.label}</option>)}
        </select>
      </div>
      <p className="text-sm text-gray-600">One provider for meeting chat, reports, and AI-generated Slack drafts.</p>
      {selected === 'local' && (
        <>
          <p className="text-sm text-gray-600">Graphite processes these requests on this device using {localModelLabel}{localModelSize ? ` (${localModelSize})` : ''}. Download it when you’re ready.</p>
          <Button size="sm" variant="outline" onClick={() => setShowDownload(current => !current)} aria-expanded={showDownload}>
            {showDownload ? 'Hide model download' : 'Manage local model'}
          </Button>
          {showDownload && <BuiltInModelManager selectedModel={localModel} onlyModel={localModel} />}
        </>
      )}
      {account && (
        <>
          <p className="text-sm text-gray-600">
            AI requests send the relevant meeting text and details to {selected === 'claude' ? 'Claude' : 'ChatGPT'} using your signed-in account.
          </p>
          {connection.status === 'ready'
            ? <p className="text-sm text-green-700">Account connected.</p>
            : <ChatProviderConnection provider={account} connection={connection} />}
        </>
      )}
      {selected !== active && (
        <div className="flex flex-wrap items-center gap-3">
          <Button size="sm" onClick={apply} disabled={saving || isModelConfigLoading || (account !== null && connection.status !== 'ready')}>
            {saving ? 'Saving…' : 'Use for Graphite AI'}
          </Button>
          <p className="text-sm text-gray-600">Currently using {meetingAiLabel(modelConfig)}.</p>
        </div>
      )}
      {error && <p role="alert" className="text-sm text-red-700">Couldn’t save the AI provider. Try again.</p>}
    </div>
  );
}
