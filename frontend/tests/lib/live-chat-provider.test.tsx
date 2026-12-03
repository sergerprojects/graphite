import { afterEach, beforeEach, describe, expect, mock, test } from 'bun:test';
import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import type { ChatProvider, ChatProviderStatus } from '../../src/lib/chat';

const previousChat = { ...await import('../../src/lib/chat') };
let renderer: ReactTestRenderer | undefined;
const originalWindow = Object.getOwnPropertyDescriptor(globalThis, 'window');
const preferences = new Map<string, string>();
let chatgptStatus: ChatProviderStatus;
let failSignIn: boolean;
const getTranscript = mock(async () => 'Fictional transcript');
const invoke = mock(async (command: string, args?: Record<string, unknown>) => {
  if (command === 'chat_provider_status') return args?.provider === 'chatgpt' ? chatgptStatus : 'ready';
  if (command === 'chat_provider_sign_in') {
    if (failSignIn) throw new Error('Fictional native error');
    chatgptStatus = 'ready';
    return;
  }
  if (command === 'open_external') return;
  if (command === 'meeting_chat') return args?.provider === 'chatgpt' ? 'ChatGPT answer' : 'Claude answer';
  throw new Error(`Unexpected command: ${command}`);
});
const chat = {
  ...previousChat,
  chatProviderStatus: (provider: ChatProvider) => invoke('chat_provider_status', { provider }),
  signInChatProvider: (provider: ChatProvider) => invoke('chat_provider_sign_in', { provider }),
  openExternal: (url: string) => invoke('open_external', { url }),
  askMeeting: (args: Parameters<typeof previousChat.askMeeting>[0]) => invoke('meeting_chat', args),
};
mock.module('../../src/lib/chat', () => chat);
const { LiveChat } = await import('../../src/components/Live/LiveChat');

beforeEach(() => {
  chatgptStatus = 'ready';
  failSignIn = false;
  preferences.clear();
  invoke.mockClear();
  getTranscript.mockClear();
  mock.module('../../src/lib/chat', () => chat);
  Object.defineProperty(globalThis, 'window', {
    configurable: true,
    value: Object.assign(new EventTarget(), {
      localStorage: {
        getItem: (key: string) => preferences.get(key) ?? null,
        setItem: (key: string, value: string) => preferences.set(key, value),
      },
    }),
  });
});

afterEach(async () => {
  if (renderer) await act(async () => renderer?.unmount());
  renderer = undefined;
  mock.module('../../src/lib/chat', () => previousChat);
  if (originalWindow) Object.defineProperty(globalThis, 'window', originalWindow);
  else Reflect.deleteProperty(globalThis, 'window');
});

async function render(finished = false) {
  await act(async () => {
    renderer = create(
      <LiveChat
        title="Fictional meeting"
        attendees={['Example Person']}
        getTranscript={getTranscript}
        notes="Fictional notes"
        finished={finished}
        dock={finished ? undefined : { open: true, onOpenChange: () => {}, toggleRef: { current: null } }}
      />,
    );
  });
}

function control(label: string) {
  return renderer!.root.findByProps({ 'aria-label': label });
}

async function change(label: string, value: string) {
  await act(async () => control(label).props.onChange({ target: { value } }));
}

async function send() {
  await act(async () => await control('Send').props.onClick());
}

describe('meeting chat provider', () => {
  test('defaults to Claude, retains speed and draft, and switches only on an explicit send', async () => {
    await render();
    expect(control('AI provider').props.value).toBe('claude');
    expect(invoke.mock.calls.map(([cmd]) => cmd)).toEqual(['chat_provider_status']);
    await change('Answer speed', 'haiku');
    await change('Ask about this meeting', 'First question');
    await send();
    expect(invoke).toHaveBeenLastCalledWith('meeting_chat', expect.objectContaining({
      provider: 'claude', model: 'haiku', question: 'First question', finished: false,
    }));

    await change('Ask about this meeting', 'Keep this draft');
    await change('AI provider', 'chatgpt');
    expect(invoke.mock.calls.map(([cmd]) => cmd)).toEqual(['chat_provider_status', 'meeting_chat', 'chat_provider_status']);
    expect(getTranscript).toHaveBeenCalledTimes(1);
    expect(control('Ask about this meeting').props.value).toBe('Keep this draft');
    expect(renderer!.root.findAllByProps({ 'aria-label': 'Answer speed' })).toHaveLength(0);
    const disclosure = JSON.stringify(renderer!.toJSON());
    expect(disclosure).toContain('ChatGPT via your signed-in account');
    expect(disclosure).toContain('chat history');

    await send();
    expect(invoke).toHaveBeenLastCalledWith('meeting_chat', expect.objectContaining({
      provider: 'chatgpt', question: 'Keep this draft', transcript: 'Fictional transcript', notes: 'Fictional notes',
      history: [{ role: 'user', text: 'First question' }, { role: 'assistant', text: 'Claude answer' }],
    }));
    await change('AI provider', 'claude');
    expect(control('Answer speed').props.value).toBe('haiku');
    expect(getTranscript).toHaveBeenCalledTimes(2);
  });

  test('signs in by request and keeps the saved meeting draft until an explicit send', async () => {
    chatgptStatus = 'signed_out';
    await render(true);
    await change('Ask about this meeting', 'Saved meeting question');
    await change('AI provider', 'chatgpt');
    expect(control('Send').props.disabled).toBe(true);
    await send();
    expect(getTranscript).not.toHaveBeenCalled();

    const signIn = () => clickButton('Sign in to ChatGPT');
    failSignIn = true;
    await signIn();
    expect(renderer!.root.findByProps({ role: 'alert' }).props.children).toContain('finish signing in');
    expect(control('Send').props.disabled).toBe(true);

    failSignIn = false;
    await signIn();
    expect(invoke.mock.calls.slice(-2).map(([command, payload]) => [command, payload])).toEqual([
      ['chat_provider_sign_in', { provider: 'chatgpt' }],
      ['chat_provider_status', { provider: 'chatgpt' }],
    ]);
    expect(control('Ask about this meeting').props.value).toBe('Saved meeting question');
    expect(getTranscript).not.toHaveBeenCalled();
    await send();
    expect(invoke).toHaveBeenLastCalledWith('meeting_chat', expect.objectContaining({
      provider: 'chatgpt', question: 'Saved meeting question', finished: true,
    }));
  });

  test('offers the official desktop download without opening it on provider selection', async () => {
    chatgptStatus = 'missing';
    await render();
    await change('AI provider', 'chatgpt');
    expect(invoke.mock.calls.map(([cmd]) => cmd)).toEqual(['chat_provider_status', 'chat_provider_status']);
    await clickButton('Get ChatGPT');
    expect(invoke).toHaveBeenLastCalledWith('open_external', { url: 'https://chatgpt.com/download' });
    expect(getTranscript).not.toHaveBeenCalled();
  });

  test('remembers an explicit provider across meetings without carrying questions or history', async () => {
    await render();
    await change('Ask about this meeting', 'Previous unsent question');
    await change('AI provider', 'chatgpt');
    await act(async () => renderer!.unmount());
    invoke.mockClear();

    await render(true);
    expect(control('AI provider').props.value).toBe('chatgpt');
    expect(control('Ask about this meeting').props.value).toBe('');
    expect(invoke.mock.calls).toEqual([['chat_provider_status', { provider: 'chatgpt' }]]);
    expect(getTranscript).not.toHaveBeenCalled();
  });
});

async function clickButton(label: string) {
  const button = renderer!.root.findAllByType('button').find(node => node.children.join('') === label);
  await act(async () => button!.props.onClick());
}
