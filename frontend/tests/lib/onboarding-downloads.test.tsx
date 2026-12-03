import { afterEach, beforeEach, expect, mock, test } from 'bun:test';
import { act, create, type ReactTestRenderer } from 'react-test-renderer';

const originalCore = { ...await import('@tauri-apps/api/core') };
const originalEvent = { ...await import('@tauri-apps/api/event') };
const originalWindow = Object.getOwnPropertyDescriptor(globalThis, 'window');
const invoke = mock(async (command: string, _args?: Record<string, unknown>) => {
  if (command === 'get_onboarding_status') return null;
  if (command === 'check_first_launch') return false;
  if (command === 'parakeet_download_model' || command === 'complete_onboarding' || command === 'builtin_ai_download_model') return;
  if (command === 'builtin_ai_list_models') return [{
    name: 'qwen3.5:2b', display_name: 'Local summary model',
    status: { type: 'not_downloaded' }, size_mb: 1280,
    context_size: 16384, description: 'Local test model', gguf_file: 'model.gguf',
  }];
  throw new Error(`Unexpected command: ${command}`);
});
const listen = mock(async (_name: string, _receive: (event: unknown) => void) => () => {});
const fakeCore = { ...originalCore, invoke };
const fakeEvents = { ...originalEvent, listen };
mock.module('@tauri-apps/api/core', () => fakeCore);
mock.module('@tauri-apps/api/event', () => fakeEvents);
const { OnboardingProvider, useOnboarding } = await import('../../src/contexts/OnboardingContext');
const { BuiltInModelManager } = await import('../../src/components/BuiltInModelManager');

let actions: Pick<ReturnType<typeof useOnboarding>, 'completeOnboarding' | 'startParakeetDownload'>;
let renderer: ReactTestRenderer | undefined;

function CaptureActions() {
  actions = useOnboarding();
  return null;
}

beforeEach(() => {
  invoke.mockClear();
  listen.mockClear();
  Object.defineProperty(globalThis, 'window', {
    configurable: true,
    value: { __TAURI_INTERNALS__: { invoke } },
  });
  mock.module('@tauri-apps/api/core', () => fakeCore);
  mock.module('@tauri-apps/api/event', () => fakeEvents);
});

afterEach(async () => {
  if (renderer) await act(async () => renderer?.unmount());
  renderer = undefined;
  if (originalWindow) Object.defineProperty(globalThis, 'window', originalWindow);
  else Reflect.deleteProperty(globalThis, 'window');
  mock.module('@tauri-apps/api/core', () => originalCore);
  mock.module('@tauri-apps/api/event', () => originalEvent);
});

test('first-run setup downloads the speech model and completes without touching local summaries', async () => {
  await act(async () => { renderer = create(<OnboardingProvider><CaptureActions /></OnboardingProvider>); });
  await act(async () => actions.startParakeetDownload());
  await act(async () => actions.completeOnboarding());

  const commands = invoke.mock.calls
    .filter(([name]) => name.includes('model') || name === 'complete_onboarding')
    .map(([name, args]) => [name, args ?? {}]);
  expect(commands).toEqual([
    ['parakeet_download_model', { modelName: 'parakeet-tdt-0.6b-v3-int8' }],
    ['complete_onboarding', {}],
  ]);
  expect(listen.mock.calls).toHaveLength(3);
  expect(listen.mock.calls.every(([name]) => name.startsWith('parakeet-'))).toBe(true);
});

test('local summary settings download a model only after an explicit click', async () => {
  await act(async () => {
    renderer = create(<BuiltInModelManager selectedModel="" onModelSelect={() => {}} />);
  });

  expect(invoke.mock.calls.map(([name]) => name)).toEqual(['builtin_ai_list_models']);
  const button = renderer!.root.findAllByType('button').find(node => node.children.includes('Download'));
  expect(button).toBeDefined();
  await act(async () => button!.props.onClick({ stopPropagation() {} }));
  expect(invoke.mock.calls).toContainEqual(['builtin_ai_download_model', { modelName: 'qwen3.5:2b' }]);
});
