import type { MeetingAiProvider } from '@/lib/chat';
import type { ModelConfig } from '@/services/configService';

export const DEFAULT_LOCAL_AI_MODEL = 'qwen3.5:4b';

export const AI_PROVIDER_CHOICES = [
  { id: 'local', label: 'On this device', provider: 'builtin-ai', model: DEFAULT_LOCAL_AI_MODEL },
  { id: 'claude', label: 'Claude', provider: 'claude-code', model: 'sonnet' },
  { id: 'chatgpt', label: 'ChatGPT', provider: 'chatgpt', model: 'default' },
] as const satisfies ReadonlyArray<{ id: MeetingAiProvider; label: string; provider: ModelConfig['provider']; model: string }>;

const legacyLabels: Partial<Record<ModelConfig['provider'], string>> = {
  ollama: 'Ollama',
  claude: 'Claude API',
  openai: 'OpenAI API',
  groq: 'Groq',
  openrouter: 'OpenRouter',
  'custom-openai': 'Custom OpenAI',
};

export function meetingAiProvider(config: ModelConfig): MeetingAiProvider | null {
  return AI_PROVIDER_CHOICES.find(choice => choice.provider === config.provider)?.id ?? null;
}

export function meetingAiLabel(config: ModelConfig): string {
  return AI_PROVIDER_CHOICES.find(choice => choice.provider === config.provider)?.label
    ?? legacyLabels[config.provider] ?? 'Custom AI model';
}

export function configForAiProvider(config: ModelConfig, provider: MeetingAiProvider): ModelConfig {
  const choice = AI_PROVIDER_CHOICES.find(option => option.id === provider)!;
  if (config.provider === choice.provider && config.model) return config;
  return {
    provider: choice.provider,
    model: choice.model,
    whisperModel: config.whisperModel,
    ollamaEndpoint: config.ollamaEndpoint,
  };
}
