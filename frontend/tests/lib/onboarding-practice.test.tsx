import { afterEach, beforeEach, describe, expect, mock, test } from 'bun:test';
import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import type { ChatProvider, ChatProviderStatus } from '../../src/lib/chat';
import type { Platform } from '../../src/hooks/usePlatform';

const originalChat = { ...await import('../../src/lib/chat') };
const originalOnboarding = { ...await import('../../src/contexts/OnboardingContext') };
const originalPlatform = { ...await import('../../src/hooks/usePlatform') };
let platform: Platform;
let accountStatuses: Record<ChatProvider, ChatProviderStatus>;
const ask = mock(async (_request: Parameters<typeof originalChat.askMeeting>[0]) => 'Alex owns Thursday. Morgan owns Friday.');
const complete = mock(async () => {});
const setPermissionsSkipped = mock((_skipped: boolean) => {});
const finishLayout = mock(() => {});
const chat = {
  ...originalChat,
  askMeeting: ask,
  chatProviderStatus: async (provider: ChatProvider) => accountStatuses[provider],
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

mock.module('../../src/lib/chat', () => chat);
mock.module('../../src/contexts/OnboardingContext', () => onboarding);
mock.module('../../src/hooks/usePlatform', () => host);
const { OnboardingFlow } = await import('../../src/components/onboarding/OnboardingFlow');
const { PracticeExample } = await import('../../src/components/onboarding/PracticeExample');
let renderer: ReactTestRenderer | undefined;

beforeEach(() => {
  platform = 'windows';
  accountStatuses = { claude: 'ready', chatgpt: 'ready' };
  [ask, complete, setPermissionsSkipped, finishLayout].forEach(fn => fn.mockClear());
  mock.module('../../src/lib/chat', () => chat);
  mock.module('../../src/contexts/OnboardingContext', () => onboarding);
  mock.module('../../src/hooks/usePlatform', () => host);
});

afterEach(async () => {
  if (renderer) await act(async () => renderer?.unmount());
  renderer = undefined;
  mock.module('../../src/lib/chat', () => originalChat);
  mock.module('../../src/contexts/OnboardingContext', () => originalOnboarding);
  mock.module('../../src/hooks/usePlatform', () => originalPlatform);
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
  test('practice sends only the fictional notes after an explicit ask', async () => {
    await act(async () => { renderer = create(<PracticeExample />); });
    expect(ask).not.toHaveBeenCalled();
    await act(async () => renderer!.root.findByType('select').props.onChange({ target: { value: 'chatgpt' } }));
    expect(ask).not.toHaveBeenCalled();

    await click('Ask practice question');
    expect(ask).toHaveBeenCalledTimes(1);
    expect(ask).toHaveBeenLastCalledWith({
      provider: 'chatgpt', model: 'sonnet', title: 'Fictional planning meeting',
      question: 'Who owns each next step, and when is it due?',
      notes: 'Alex will send the mockup on Thursday. Morgan will collect feedback on Friday.',
      transcript: '', attendees: [], history: [], finished: true,
    });
    expect(visible()).toContain('Alex owns Thursday.');
    expect(complete).not.toHaveBeenCalled();
  });

  test('finishes without requesting sign-in or sending any content on Windows', async () => {
    accountStatuses.claude = 'signed_out';
    await act(async () => { renderer = create(<OnboardingFlow onComplete={finishLayout} />); });
    expect(button('Ask practice question').props.disabled).toBe(true);
    await click('Finish setup');
    expect(complete).toHaveBeenCalledTimes(1);
    expect(finishLayout).toHaveBeenCalledTimes(1);
    expect(ask).not.toHaveBeenCalled();
  });

  test('macOS keeps recording permissions before optional chat and allows returning', async () => {
    platform = 'macos';
    await act(async () => { renderer = create(<OnboardingFlow onComplete={finishLayout} />); });
    expect(visible()).toContain('Allow access');
    expect(button('Continue').props.disabled).toBe(true);
    await click('Skip permissions for now');
    expect(setPermissionsSkipped).toHaveBeenCalledWith(true);
    expect(visible()).toContain('Fictional meeting practice');
    expect(complete).not.toHaveBeenCalled();
    await click('Back to permissions');
    expect(visible()).toContain('Allow access');
    expect(ask).not.toHaveBeenCalled();
  });
});
