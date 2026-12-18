import { afterEach, beforeEach, describe, expect, mock, test } from 'bun:test';
import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import type { ChatProvider, ChatProviderStatus, MeetingAiProvider } from '../../src/lib/chat';
import type { ModelConfig } from '../../src/services/configService';
import type { Platform } from '../../src/hooks/usePlatform';

const originalConfig = { ...await import('../../src/contexts/ConfigContext') };
const localModel: ModelConfig = { provider: 'builtin-ai', model: 'qwen3.5:4b', whisperModel: 'base' };
let savedConfig: ModelConfig;
const config = { ...originalConfig, useConfig: () => ({
  modelConfig: savedConfig, isModelConfigLoading: false, setModelConfig: (next: ModelConfig) => { savedConfig = next; },
}) };
const originalChat = { ...await import('../../src/lib/chat') };
const originalOnboarding = { ...await import('../../src/contexts/OnboardingContext') };
const originalPlatform = { ...await import('../../src/hooks/usePlatform') };
const originalCalendar = { ...await import('../../src/components/Calendar/CalendarSettings') };
const calendar = {
  ...originalCalendar,
  CalendarSettings: ({ section }: { section: string }) => (
    <div data-calendar-section={section}>Calendar unavailable offline</div>
  ),
};
let platform: Platform;
let accountStatuses: Record<MeetingAiProvider, ChatProviderStatus>;
const ask = mock(async (_request: Parameters<typeof originalChat.askMeeting>[0]) => 'Alex owns Thursday. Morgan owns Friday.');
const complete = mock(async () => {});
const setPermissionsSkipped = mock((_skipped: boolean) => {});
const finishLayout = mock(() => {});
const chat = {
  ...originalChat,
  askMeeting: ask,
  chatProviderStatus: async (provider: MeetingAiProvider) => accountStatuses[provider],
  signInChatProvider: async (provider: ChatProvider) => { accountStatuses[provider] = 'ready'; },
};
const onboarding = {
  ...originalOnboarding,
  useOnboarding: () => ({
    currentStep: 3,
    permissions: { microphone: 'not_determined', systemAudio: 'not_determined' },
    completeOnboarding: complete,
    setPermissionsSkipped,
  }),
};
const host = { ...originalPlatform, usePlatform: () => platform };

mock.module('../../src/contexts/ConfigContext', () => config);
mock.module('../../src/lib/chat', () => chat);
mock.module('../../src/contexts/OnboardingContext', () => onboarding);
mock.module('../../src/hooks/usePlatform', () => host);
mock.module('../../src/components/Calendar/CalendarSettings', () => calendar);
const { OnboardingFlow } = await import('../../src/components/onboarding/OnboardingFlow');
const { PracticeExample } = await import('../../src/components/onboarding/PracticeExample');
let renderer: ReactTestRenderer | undefined;
const originalWindow = Object.getOwnPropertyDescriptor(globalThis, 'window');

function useCalendarFixture(respond: (command: string, args?: Record<string, unknown>) => unknown) {
  const invoke = mock(async (command: string, args?: Record<string, unknown>) => respond(command, args));
  Object.defineProperty(globalThis, 'window', {
    configurable: true,
    value: { __TAURI_INTERNALS__: { invoke } },
  });
  mock.module('../../src/components/Calendar/CalendarSettings', () => originalCalendar);
  return invoke;
}

beforeEach(() => {
  platform = 'windows';
  savedConfig = localModel;
  accountStatuses = { local: 'missing', claude: 'ready', chatgpt: 'ready' };
  [ask, complete, setPermissionsSkipped, finishLayout].forEach(fn => fn.mockClear());
  mock.module('../../src/contexts/ConfigContext', () => config);
  mock.module('../../src/lib/chat', () => chat);
  mock.module('../../src/contexts/OnboardingContext', () => onboarding);
  mock.module('../../src/hooks/usePlatform', () => host);
  mock.module('../../src/components/Calendar/CalendarSettings', () => calendar);
});

afterEach(async () => {
  if (renderer) await act(async () => renderer?.unmount());
  renderer = undefined;
  if (originalWindow) Object.defineProperty(globalThis, 'window', originalWindow);
  else Reflect.deleteProperty(globalThis, 'window');
  mock.module('../../src/contexts/ConfigContext', () => originalConfig);
  mock.module('../../src/lib/chat', () => originalChat);
  mock.module('../../src/contexts/OnboardingContext', () => originalOnboarding);
  mock.module('../../src/hooks/usePlatform', () => originalPlatform);
  mock.module('../../src/components/Calendar/CalendarSettings', () => originalCalendar);
});

function button(label: string) {
  const match = renderer!.root.findAllByType('button').find(node => node.children.join('').includes(label));
  if (!match) throw new Error(`Missing button ${label}`);
  return match;
}

async function click(label: string) {
  await act(async () => button(label).props.onClick());
}

const visible = () => JSON.stringify(renderer!.toJSON());

describe('optional meeting chat onboarding', () => {
  test('practice sends only the fictional notes after an explicit ask to the saved provider', async () => {
    savedConfig = { ...localModel, provider: 'chatgpt', model: 'default' };
    await act(async () => { renderer = create(<PracticeExample />); });
    expect(ask).not.toHaveBeenCalled();

    await click('Ask practice question');
    expect(ask).toHaveBeenCalledTimes(1);
    expect(ask).toHaveBeenLastCalledWith({
      provider: 'chatgpt', title: 'Fictional planning meeting',
      question: 'Who owns each next step, and when is it due?',
      notes: 'Alex will send the mockup on Thursday. Morgan will collect feedback on Friday.',
      transcript: '', attendees: [], history: [], finished: true,
    });
    expect(visible()).toContain('Alex owns Thursday.');
    expect(complete).not.toHaveBeenCalled();
  });

  test('Windows can return from Calendar and finish offline without trying chat', async () => {
    await act(async () => { renderer = create(<OnboardingFlow onComplete={finishLayout} />); });
    expect(button('Ask practice question').props.disabled).toBe(true);
    expect(visible()).not.toContain('data-calendar-section');
    await click('Continue to Connections');
    expect(visible()).toContain('Connect your work apps');
    expect(visible()).toContain('Calendar unavailable offline');
    expect(renderer!.root.findAllByType('div').find(node => node.props['data-calendar-section'])?.props['data-calendar-section']).toBe('calendar');
    expect(visible()).toContain('Settings → Connections');
    expect(visible()).toContain('Settings → AI Setup');
    expect(button('Skip for now').props.disabled).toBe(false);
    expect(complete).not.toHaveBeenCalled();

    await click('Back to practice');
    expect(visible()).toContain('Fictional meeting practice');
    expect(visible()).not.toContain('data-calendar-section');
    await click('Continue to Connections');
    await click('Skip for now');
    expect(complete).toHaveBeenCalledTimes(1);
    expect(finishLayout).toHaveBeenCalledTimes(1);
    expect(ask).not.toHaveBeenCalled();
  });

  test('macOS keeps permissions before practice and Calendar and allows returning', async () => {
    platform = 'macos';
    await act(async () => { renderer = create(<OnboardingFlow onComplete={finishLayout} />); });
    expect(visible()).toContain('Allow access');
    expect(button('Continue').props.disabled).toBe(true);
    await click('Skip permissions for now');
    expect(setPermissionsSkipped).toHaveBeenCalledWith(true);
    expect(visible()).toContain('Fictional meeting practice');
    expect(complete).not.toHaveBeenCalled();
    await click('Continue to Connections');
    expect(visible()).toContain('Connect your work apps');
    await click('Back to practice');
    expect(visible()).toContain('Fictional meeting practice');
    await click('Back to permissions');
    expect(visible()).toContain('Allow access');
    expect(ask).not.toHaveBeenCalled();
  });

  test('Calendar finish can be retried if local onboarding save fails', async () => {
    complete.mockImplementationOnce(async () => { throw new Error('Fictional local save failure'); });
    await act(async () => { renderer = create(<OnboardingFlow onComplete={finishLayout} />); });
    await click('Continue to Connections');
    await click('Skip for now');
    expect(visible()).toContain('Couldn’t finish setup. Try again.');
    expect(finishLayout).not.toHaveBeenCalled();

    await click('Skip for now');
    expect(complete).toHaveBeenCalledTimes(2);
    expect(finishLayout).toHaveBeenCalledTimes(1);
  });
});

describe('calendar onboarding', () => {
  test('connected Claude reports an empty or failed Coming up refresh and verifies only fresh visible events', async () => {
    let verification = { state: 'empty', fetched_count: 0, visible_count: 0 };
    const active = { enabled: true, source: 'claude', reason: null };
    const calls = useCalendarFixture(command => {
      if (command === 'calendar_status') return active;
      if (command === 'calendar_connect') return {
        // Lisa’s account is already connected. The actual Home refresh decides the outcome.
        ok: verification.state !== 'refresh_failed',
        state: 'ready',
        message: 'Calendar connected',
        steps: [],
        verification,
      };
      throw new Error(`Unexpected command: ${command}`);
    });

    await act(async () => { renderer = create(<OnboardingFlow onComplete={finishLayout} />); });
    await click('Continue to Connections');
    expect(visible()).toContain('Using Google Calendar through Claude');
    expect(visible()).not.toContain('Verified in Coming up');

    await click('Check Claude');
    expect(visible()).toContain('No events returned');
    expect(visible()).toContain('whether the expected event is on its primary calendar');
    expect(visible()).not.toContain('Verified in Coming up');
    expect(button('Finish without calendar verification').props.disabled).toBe(false);
    expect(button('Copy calendar check for my assistant').props.disabled).toBeFalsy();

    verification = { state: 'refresh_failed', fetched_count: 0, visible_count: 0 };
    await click('Check Claude');
    expect(visible()).toContain('Couldn’t refresh Coming up');
    expect(visible()).not.toContain('Verified in Coming up');
    expect(visible()).toContain('Using Google Calendar through Claude');

    verification = { state: 'filtered', fetched_count: 2, visible_count: 0 };
    await click('Check Claude');
    expect(visible()).toContain('No events in Coming up');
    expect(visible()).not.toContain('Verified in Coming up');

    verification = { state: 'verified', fetched_count: 3, visible_count: 2 };
    await click('Check Claude');
    expect(visible()).toContain('Verified in Coming up');
    expect(visible()).toContain('with 2 calendar events');
    expect(button('Finish setup').props.disabled).toBe(false);
    expect(calls.mock.calls.filter(([command]) => command === 'calendar_connect')).toHaveLength(4);

    active.source = 'chatgpt';
    await click('Check Claude');
    expect(visible()).toContain('Calendar selection changed');
    expect(visible()).not.toContain('Verified in Coming up');
  });

  test('Windows can choose either Google connector and a failed switch keeps the existing connection', async () => {
    const existing = { enabled: true, source: 'chatgpt', reason: null };
    const calls = useCalendarFixture(command => {
      if (command === 'calendar_status') return existing;
      if (command === 'calendar_connect_chatgpt') return {
        ...existing, verification: { state: 'verified', fetched_count: 1, visible_count: 1 },
      };
      if (command === 'calendar_connect') return { ok: false, message: 'Connect Google Calendar to Claude', steps: [] };
      throw new Error(`Unexpected command: ${command}`);
    });

    await act(async () => { renderer = create(<OnboardingFlow onComplete={finishLayout} />); });
    await click('Continue to Connections');
    expect(visible()).not.toContain('Calendar on this Mac');
    expect(visible()).not.toContain('Private calendar link');
    expect(visible()).toContain('Reads calendar events without model calls.');
    expect(visible()).toContain('Uses Haiku and counts toward your Claude usage.');
    expect(visible()).toContain('Using Google Calendar through ChatGPT');
    expect(calls.mock.calls.map(([command]) => command)).toEqual(['calendar_status']);

    await click('Check ChatGPT');
    await click('Use Claude');
    expect(visible()).toContain('Connect Google Calendar to Claude');
    expect(visible()).toContain('Using Google Calendar through ChatGPT');
    expect(calls.mock.calls.map(([command]) => command)).toEqual([
      'calendar_status', 'calendar_connect_chatgpt', 'calendar_connect', 'calendar_status',
    ]);
    await click('Finish setup');
    expect(complete).toHaveBeenCalledTimes(1);
    expect(savedConfig).toEqual(localModel);
  });

  test('macOS waits for explicit permission and keeps setup open until the selected calendar connects', async () => {
    platform = 'macos';
    let finishConnection!: (status: unknown) => void;
    const pending = new Promise(resolve => { finishConnection = resolve; });
    const calls = useCalendarFixture(command => {
      if (command === 'capture_status') return { recording: false };
      if (command === 'calendar_status') return { enabled: false, source: null, reason: null };
      if (command === 'calendar_list_apple') return [{ id: 'work', name: 'Work', account: 'Google' }];
      if (command === 'calendar_connect_apple') return pending;
      throw new Error(`Unexpected command: ${command}`);
    });

    await act(async () => { renderer = create(<OnboardingFlow onComplete={finishLayout} />); });
    await click('Skip permissions for now');
    await click('Continue to Connections');
    expect(button('Google Calendar').props['aria-pressed']).toBe(true);
    expect(button('Calendar on this Mac').props['aria-pressed']).toBe(false);
    await click('Calendar on this Mac');
    expect(visible()).toContain('Internet Accounts');
    expect(calls.mock.calls.map(([command]) => command)).toEqual(['capture_status', 'calendar_status']);

    await click('Choose a calendar');
    await act(async () => renderer!.root.findByProps({ 'aria-label': 'Apple calendar to read' }).props.onChange({ target: { value: 'work' } }));
    await click('Use this calendar');
    expect(calls).toHaveBeenLastCalledWith('calendar_connect_apple', { id: 'work' }, undefined);
    expect(button('Skip for now').props.disabled).toBe(true);

    await act(async () => finishConnection({
      enabled: true, source: 'apple', reason: null,
      verification: { state: 'verified', fetched_count: 1, visible_count: 1 },
    }));
    expect(visible()).toContain('Using Apple Calendar');
    expect(visible()).toContain('Verified in Coming up');
    await click('Check this calendar');
    expect(calls).toHaveBeenLastCalledWith('calendar_connect_apple', {}, undefined);
    await click('Finish setup');
    expect(complete).toHaveBeenCalledTimes(1);
    expect(savedConfig).toEqual(localModel);
  });

  test('an existing calendar link can be removed and the Google connector choices then appear', async () => {
    const calls = useCalendarFixture(command => {
      if (command === 'calendar_status') return { enabled: true, source: 'ical', reason: null };
      if (command === 'calendar_set_ical_url') return { enabled: false, source: null, reason: null };
      throw new Error(`Unexpected command: ${command}`);
    });

    await act(async () => { renderer = create(<OnboardingFlow onComplete={finishLayout} />); });
    await click('Continue to Connections');
    expect(visible()).toContain('Using a private calendar link');
    expect(visible()).not.toContain('Secret address');
    expect(calls).toHaveBeenCalledTimes(1);

    await click('Remove existing calendar link');
    expect(calls).toHaveBeenLastCalledWith('calendar_set_ical_url', { url: null }, undefined);
    expect(visible()).toContain('Use ChatGPT');
    expect(visible()).toContain('Use Claude');
    expect(visible()).not.toContain('Secret address');
  });
});
