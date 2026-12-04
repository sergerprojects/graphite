import { expect, mock, test } from 'bun:test';
import { useState, type ReactNode } from 'react';
import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import type { ModelConfig } from '../../src/components/ModelSettingsModal';

const originalModel = { ...await import('../../src/components/ModelSettingsModal') };
const originalConfig = { ...await import('../../src/contexts/ConfigContext') };
const originalDialog = { ...await import('../../src/components/ui/dialog') };

const startingModel: ModelConfig = { provider: 'claude-code', model: 'sonnet', whisperModel: 'base' };
const chatgptModel: ModelConfig = { ...startingModel, provider: 'chatgpt', model: 'default' };

test('AI Setup shows the active calendar and saves only an explicit summary-model choice', async () => {
  const openCalendar = mock(() => {});
  let failSave = true;
  const invoke = mock(async (command: string, _args?: Record<string, unknown>) => {
    if (command === 'calendar_status') return { enabled: true, source: 'chatgpt', reason: null };
    if (command === 'chat_provider_status') return 'ready';
    if (command === 'api_save_model_config' && failSave) throw new Error('Fictional store is read-only');
    return;
  });
  let changeOpen: ((open: boolean) => void) | undefined;
  function Dialog({ open, onOpenChange, children }: Readonly<{
    open?: boolean; onOpenChange?: (open: boolean) => void; children: ReactNode;
  }>) {
    if (onOpenChange) changeOpen = onOpenChange;
    return open ? <>{children}</> : null;
  }
  const FragmentComponent = ({ children }: { children: ReactNode }) => <>{children}</>;
  const ModelFixture = ({ modelConfig, onSave, setModelConfig }: Readonly<{
    modelConfig: ModelConfig;
    onSave: (config: ModelConfig) => Promise<void>;
    setModelConfig: (config: ModelConfig) => void;
  }>) => (
    <>
      <button onClick={() => setModelConfig(chatgptModel)}>Choose ChatGPT</button>
      <button onClick={() => onSave(modelConfig).catch(() => {})}>Save fixture model</button>
    </>
  );
  const originalWindow = Object.getOwnPropertyDescriptor(globalThis, 'window');
  const preferences = new Map<string, string>();
  Object.defineProperty(globalThis, 'window', {
    configurable: true,
    value: {
      __TAURI_INTERNALS__: { invoke },
      localStorage: {
        getItem: (key: string) => preferences.get(key) ?? null,
        setItem: (key: string, value: string) => preferences.set(key, value),
      },
    },
  });
  mock.module('../../src/components/ui/dialog', () => ({
    Dialog, DialogContent: FragmentComponent, DialogDescription: FragmentComponent,
    DialogHeader: FragmentComponent, DialogTitle: FragmentComponent, DialogTrigger: FragmentComponent,
  }));
  mock.module('../../src/components/ModelSettingsModal', () => ({ ...originalModel, ModelSettingsModal: ModelFixture }));
  mock.module('../../src/contexts/ConfigContext', () => ({
    ...originalConfig,
    useConfig: () => {
      const [modelConfig, setModelConfig] = useState(startingModel);
      return { modelConfig, setModelConfig, isModelConfigLoading: false };
    },
  }));

  let renderer: ReactTestRenderer | undefined;
  try {
    const { AISetupTab } = await import('../../src/components/Settings/AISetupTab');
    await act(async () => { renderer = create(<AISetupTab onOpenCalendar={openCalendar} />); });
    const tree = () => JSON.stringify(renderer!.toJSON());
    const click = async (label: string) => {
      const button = renderer!.root.findAllByType('button').find(node => node.children.includes(label));
      expect(button).toBeDefined();
      await act(async () => { await button!.props.onClick(); });
    };
    expect(tree()).toContain('ChatGPT Google Calendar');
    await act(async () => {
      renderer!.root.findByType('select').props.onChange({ target: { value: 'chatgpt' } });
    });
    expect(preferences.get('graphite.meetingChatProvider')).toBe('chatgpt');
    expect(invoke.mock.calls.some(([name]) => name === 'api_save_model_config')).toBe(false);
    await click('Open Calendar settings');
    expect(openCalendar).toHaveBeenCalledTimes(1);

    await act(async () => changeOpen?.(true));
    await click('Choose ChatGPT');
    expect(tree()).toContain('Claude account');
    await act(async () => changeOpen?.(false));
    expect(invoke.mock.calls.some(([name]) => name === 'api_save_model_config')).toBe(false);

    await act(async () => changeOpen?.(true));
    const editor = renderer!.root.findByType(ModelFixture);
    expect(editor.props.modelConfig.provider).toBe('claude-code');
    await click('Choose ChatGPT');
    await click('Save fixture model');
    expect(tree()).toContain('Claude account');
    expect(renderer!.root.findByType(ModelFixture).props.modelConfig.provider).toBe('chatgpt');

    failSave = false;
    await click('Save fixture model');
    expect(invoke.mock.calls).toContainEqual(['api_save_model_config', { ...chatgptModel, apiKey: null, ollamaEndpoint: null }]);
    expect(tree()).toContain('ChatGPT account');
    expect(renderer!.root.findAllByType(ModelFixture)).toHaveLength(0);
  } finally {
    await act(async () => renderer?.unmount());
    if (originalWindow) Object.defineProperty(globalThis, 'window', originalWindow);
    else Reflect.deleteProperty(globalThis, 'window');
    mock.module('../../src/components/ui/dialog', () => originalDialog);
    mock.module('../../src/components/ModelSettingsModal', () => originalModel);
    mock.module('../../src/contexts/ConfigContext', () => originalConfig);
  }
});
