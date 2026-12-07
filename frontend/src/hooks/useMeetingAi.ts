import { useEffect } from 'react';
import { listen } from '@tauri-apps/api/event';
import { useChatProviderConnection } from '@/components/AI/ChatProviderConnection';
import { useConfig } from '@/contexts/ConfigContext';
import { meetingAiLabel, meetingAiProvider } from '@/lib/ai-provider';

export function useMeetingAi() {
  const { modelConfig, isModelConfigLoading } = useConfig();
  const provider = isModelConfigLoading ? null : meetingAiProvider(modelConfig);
  const connection = useChatProviderConnection(provider, modelConfig.model);
  const { recheck } = connection;

  useEffect(() => {
    if (provider !== 'local') return;
    let active = true;
    const unsubscribe = listen<{ model: string; status: string }>('builtin-ai-download-progress', ({ payload }) => {
      if (active && payload.model === modelConfig.model && payload.status === 'completed') recheck();
    }).catch(() => undefined);
    return () => {
      active = false;
      void unsubscribe.then(remove => remove?.());
    };
  }, [provider, modelConfig.model, recheck]);

  return { provider, connection, loading: isModelConfigLoading, label: meetingAiLabel(modelConfig) };
}
