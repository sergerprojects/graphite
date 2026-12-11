import { expect, mock, test } from 'bun:test';
import { createContext, useContext, useState, type ReactNode } from 'react';
import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import type { ModelConfig } from '../../src/services/configService';

const originalConfig = { ...await import('../../src/contexts/ConfigContext') };
const originalChat = { ...await import('../../src/lib/chat') };
const initial: ModelConfig = { provider: 'ollama', model: 'existing-legacy-model', whisperModel: 'base' };
const testConfig = createContext({
  modelConfig: initial,
  setModelConfig: (_config: ModelConfig) => {},
  isModelConfigLoading: false,
  isAutoSummary: false,
  toggleIsAutoSummary: (_enabled: boolean) => {},
});

function FixtureProvider({ children }: { children: ReactNode }) {
  const [modelConfig, setModelConfig] = useState(initial);
  const [isAutoSummary, toggleIsAutoSummary] = useState(false);
  return <testConfig.Provider value={{ modelConfig, setModelConfig, isAutoSummary, toggleIsAutoSummary, isModelConfigLoading: false }}>
    {children}
  </testConfig.Provider>;
}

test('AI Setup uses the existing model config until explicitly saved and downloads only by opt-in', async () => {
  const openCalendar = mock(() => {});
  const originalWindow = Object.getOwnPropertyDescriptor(globalThis, 'window');
  const originalNavigator = Object.getOwnPropertyDescriptor(globalThis, 'navigator');
  const setupPrompt = 'Test the fictional Graphite meeting before asking to read saved meetings.';
  let failCopy = true;
  let failSave = true;
  const writeText = mock(async (_text: string) => {
    if (failCopy) throw new Error('Fictional clipboard rejection');
  });
  const invoke = mock(async (command: string, _args?: Record<string, unknown>) => {
    if (command === 'calendar_status') return { enabled: true, source: 'chatgpt', reason: null };
    if (command === 'chat_provider_status') return 'ready';
    if (command === 'graphite_mcp_setup_prompt') return setupPrompt;
    if (command === 'builtin_ai_list_models') return [
      { name: 'qwen3.5:2b', display_name: 'Alternate model', status: { type: 'not_downloaded' } },
      { name: 'qwen3.5:4b', display_name: 'Qwen 3.5 4B', status: { type: 'not_downloaded' } },
    ];
    if (command === 'api_save_model_config' && failSave) throw new Error('Fictional database failure');
    return;
  });
  Object.defineProperty(globalThis, 'window', {
    configurable: true,
    value: {
      __TAURI_INTERNALS__: { invoke, transformCallback: () => 1 },
      __TAURI_OS_PLUGIN_INTERNALS__: { platform: 'macos' },
      __TAURI_EVENT_PLUGIN_INTERNALS__: { unregisterListener: () => {} },
    },
  });
  Object.defineProperty(globalThis, 'navigator', {
    configurable: true,
    value: { userAgent: 'Macintosh', clipboard: { writeText } },
  });
  mock.module('../../src/contexts/ConfigContext', () => ({ ...originalConfig, useConfig: () => useContext(testConfig) }));
  mock.module('../../src/lib/chat', () => ({ ...originalChat, chatProviderStatus: async () => 'ready' }));

  let renderer: ReactTestRenderer | undefined;
  try {
    const { AISetupTab } = await import('../../src/components/Settings/AISetupTab');
    await act(async () => { renderer = create(<FixtureProvider><AISetupTab onOpenCalendar={openCalendar} /></FixtureProvider>); });
    const tree = () => renderer!.root
      .findAll(node => typeof node.type === 'string')
      .map(node => node.children.filter(typeofChild => typeof typeofChild === 'string').join(''))
      .join(' ');
    const select = async (provider: string) => {
      await act(async () => renderer!.root.findByType('select').props.onChange({ target: { value: provider } }));
    };
    const click = async (label: string) => {
      const button = renderer!.root.findAllByType('button').find(node => node.children.includes(label));
      expect(button).toBeDefined();
      await act(async () => { await button!.props.onClick({ stopPropagation() {} }); });
    };
    const commands = () => invoke.mock.calls.map(([name]) => name);

    expect(tree()).toContain('Ollama');
    expect(tree()).toContain('ChatGPT Google Calendar');
    expect(tree()).toContain('Connect an assistant');
    expect(tree()).toContain('test with a fictional meeting');
    expect(tree()).toContain('Read-only access to saved meetings requires your approval');
    expect(commands()).not.toContain('graphite_mcp_setup_prompt');

    await click('Copy setup prompt');
    expect(tree()).toContain('Couldn’t copy the setup prompt.');
    failCopy = false;
    await click('Copy setup prompt');
    expect(writeText).toHaveBeenLastCalledWith(setupPrompt);
    expect(tree()).toContain('Copied. Paste it into your assistant.');
    expect(tree()).not.toContain('Couldn’t copy the setup prompt.');

    await click('Open Calendar settings');
    expect(openCalendar).toHaveBeenCalledTimes(1);

    await select('chatgpt');
    expect(tree()).toContain('Currently using Ollama.');
    expect(commands()).not.toContain('api_save_model_config');
    expect(commands()).not.toContain('meeting_chat');
    await click('Use for Graphite AI');
    expect(tree()).toContain('Couldn’t save the AI provider.');
    expect(tree()).toContain('Currently using Ollama.');

    failSave = false;
    await click('Use for Graphite AI');
    expect(invoke.mock.calls).toContainEqual(['api_save_model_config', {
      provider: 'chatgpt', model: 'default', whisperModel: 'base', apiKey: null, ollamaEndpoint: null,
    }]);
    expect(tree()).not.toContain('Currently using Ollama.');

    await select('local');
    expect(tree()).toContain('Qwen 3.5 4B');
    expect(commands()).not.toContain('builtin_ai_list_models');
    expect(commands()).not.toContain('builtin_ai_download_model');
    await click('Manage local model');
    expect(commands()).toContain('builtin_ai_list_models');
    expect(tree()).not.toContain('Alternate model');
    expect(commands()).not.toContain('builtin_ai_download_model');
    await click('Download');
    expect(invoke.mock.calls).toContainEqual(['builtin_ai_download_model', { modelName: 'qwen3.5:4b' }]);

    await act(async () => renderer?.unmount());
    const internals = (window as unknown as { __TAURI_OS_PLUGIN_INTERNALS__: { platform: string } }).__TAURI_OS_PLUGIN_INTERNALS__;
    internals.platform = 'windows';
    await act(async () => { renderer = create(<FixtureProvider><AISetupTab onOpenCalendar={openCalendar} /></FixtureProvider>); });
    expect(tree()).not.toContain('Connect an assistant');
  } finally {
    await act(async () => renderer?.unmount());
    if (originalWindow) Object.defineProperty(globalThis, 'window', originalWindow);
    else Reflect.deleteProperty(globalThis, 'window');
    if (originalNavigator) Object.defineProperty(globalThis, 'navigator', originalNavigator);
    else Reflect.deleteProperty(globalThis, 'navigator');
    mock.module('../../src/contexts/ConfigContext', () => originalConfig);
    mock.module('../../src/lib/chat', () => originalChat);
  }
});
