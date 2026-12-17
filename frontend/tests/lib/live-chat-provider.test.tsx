import { afterEach, beforeEach, describe, expect, mock, test } from 'bun:test';
import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import type { ChatProvider, ChatProviderStatus, MeetingAiProvider } from '../../src/lib/chat';

import type { ModelConfig } from '../../src/services/configService';

const originalConfig = { ...await import('../../src/contexts/ConfigContext') };
const previousChat = { ...await import('../../src/lib/chat') };
let renderer: ReactTestRenderer | undefined;
const originalWindow = Object.getOwnPropertyDescriptor(globalThis, 'window');
const preferences = new Map<string, string>();
const localModel: ModelConfig = { provider: 'builtin-ai', model: 'qwen3.5:4b', whisperModel: 'base' };
const cloudModel: ModelConfig = { provider: 'chatgpt', model: 'default', whisperModel: 'base' };
let savedConfig: ModelConfig;
let configLoading: boolean;
const config = { ...originalConfig, useConfig: () => ({ modelConfig: savedConfig, isModelConfigLoading: configLoading }) };
let localStatus: ChatProviderStatus;
let chatgptStatus: ChatProviderStatus;
let failSignIn: boolean;
const getTranscript = mock(async () => 'Fictional transcript');
const invoke = mock(async (command: string, args?: Record<string, unknown>) => {
  if (command === 'chat_provider_status') return args?.provider === 'chatgpt' ? chatgptStatus : args?.provider === 'local' ? localStatus : 'ready';
  if (command === 'chat_provider_sign_in') {
    if (failSignIn) throw new Error('Fictional native error');
    chatgptStatus = 'ready';
    return;
  }
  if (command === 'open_external') return;
  if (command === 'meeting_chat') return args?.provider === 'chatgpt' ? 'ChatGPT answer' : 'Local answer';
  throw new Error(`Unexpected command: ${command}`);
});
const chat = {
  ...previousChat,
  chatProviderStatus: (provider: MeetingAiProvider) => invoke('chat_provider_status', { provider }),
  signInChatProvider: (provider: ChatProvider) => invoke('chat_provider_sign_in', { provider }),
  openExternal: (url: string) => invoke('open_external', { url }),
  askMeeting: (args: Parameters<typeof previousChat.askMeeting>[0]) => invoke('meeting_chat', args),
};
mock.module('../../src/lib/chat', () => chat);
mock.module('../../src/contexts/ConfigContext', () => config);
const { LiveChat } = await import('../../src/components/Live/LiveChat');

beforeEach(() => {
  savedConfig = localModel;
  configLoading = false;
  localStatus = 'ready';
  chatgptStatus = 'ready';
  failSignIn = false;
  preferences.clear();
  invoke.mockClear();
  getTranscript.mockClear();
  mock.module('../../src/lib/chat', () => chat);
  mock.module('../../src/contexts/ConfigContext', () => config);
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
  mock.module('../../src/contexts/ConfigContext', () => originalConfig);
  if (originalWindow) Object.defineProperty(globalThis, 'window', originalWindow);
  else Reflect.deleteProperty(globalThis, 'window');
});

function meetingChat(finished = false, chatOpen = true) {
  return (
    <LiveChat
      title="Fictional meeting"
      attendees={['Example Person']}
      getTranscript={getTranscript}
      notes="Fictional notes"
      snapshotFolder={finished ? 'saved-fiction' : 'live-fiction'}
      finished={finished}
      dock={finished ? undefined : {
        open: chatOpen,
        onOpen: () => {},
        onClose: () => {},
        audioControls: <button>Stop recording</button>,
        askToggle: <button>{chatOpen ? 'Close Ask' : 'Open Ask'}</button>,
      }}
    />
  );
}

async function render(finished = false) {
  await act(async () => { renderer = create(meetingChat(finished)); });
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

describe('meeting chat uses the saved Graphite AI provider', () => {
  test('ignores the old chat preference, keeps the draft, and sends only by explicit action', async () => {
    preferences.set('graphite.meetingChatProvider', 'chatgpt');
    await render();
    expect(control('Change Graphite AI provider (currently On this device)')).toBeDefined();
    expect(invoke).toHaveBeenLastCalledWith('chat_provider_status', { provider: 'local' });
    await change('Ask about this meeting', 'First question');
    await send();
    expect(invoke).toHaveBeenLastCalledWith('meeting_chat', expect.objectContaining({
      provider: 'local', question: 'First question', finished: false, snapshotFolder: 'live-fiction',
    }));
    expect(invoke.mock.lastCall?.[1]).not.toHaveProperty('model');

    await change('Ask about this meeting', 'Keep this draft');
    savedConfig = cloudModel;
    await act(async () => renderer!.update(meetingChat()));
    expect(getTranscript).toHaveBeenCalledTimes(1);
    expect(control('Ask about this meeting').props.value).toBe('Keep this draft');
    expect(control('Change Graphite AI provider (currently ChatGPT)')).toBeDefined();
    expect(renderer!.root.findAllByType('p').map(node => node.children.join('')).join(' ')).toContain('this chat history with ChatGPT');

    await send();
    expect(invoke).toHaveBeenLastCalledWith('meeting_chat', expect.objectContaining({
      provider: 'chatgpt', question: 'Keep this draft', transcript: 'Fictional transcript', notes: 'Fictional notes',
      history: [{ role: 'user', text: 'First question' }, { role: 'assistant', text: 'Local answer' }],
    }));
  });

  test('clicking an empty live Ask pill opens quick questions without submitting', async () => {
    const chat = meetingChat(false, false);
    const onOpen = mock(() => {});
    await act(async () => { renderer = create(<LiveChat {...chat.props} dock={{ ...chat.props.dock, onOpen }} />); });
    await act(async () => control('Ask about this meeting').props.onClick());
    expect(onOpen).toHaveBeenCalledTimes(1);
    expect(getTranscript).not.toHaveBeenCalled();
  });

  test('closing and reopening the live dock preserves the unsent question and conversation', async () => {
    await render();
    const dock = control('Live meeting controls');
    const stop = dock.findAllByType('button').find(button => button.children.join('') === 'Stop recording');
    expect(stop).toBeDefined();
    expect(dock.findAllByType('button').some(button => button.children.join('') === 'Close Ask')).toBe(true);
    await change('Ask about this meeting', 'First question');
    await send();
    await change('Ask about this meeting', 'Keep this draft');

    await act(async () => renderer!.update(meetingChat(false, false)));
    expect(dock.findAllByType('button').find(button => button.children.join('') === 'Stop recording')).toBe(stop);
    expect(dock.findAllByType('button').some(button => button.children.join('') === 'Open Ask')).toBe(true);
    expect(renderer!.root.findAllByProps({ id: 'live-chat-panel' })).toHaveLength(0);
    expect(control('Ask about this meeting').props.value).toBe('Keep this draft');

    await act(async () => renderer!.update(meetingChat(false, true)));
    expect(renderer!.root.findByProps({ id: 'live-chat-panel' })).toBeDefined();
    await send();
    expect(invoke).toHaveBeenLastCalledWith('meeting_chat', expect.objectContaining({
      question: 'Keep this draft',
      history: [{ role: 'user', text: 'First question' }, { role: 'assistant', text: 'Local answer' }],
    }));
  });

  test('saved chat waits for an explicitly configured account to be signed in', async () => {
    savedConfig = cloudModel;
    chatgptStatus = 'signed_out';
    await render(true);
    await change('Ask about this meeting', 'Saved meeting question');
    expect(control('Send').props.disabled).toBe(true);
    await send();
    expect(getTranscript).not.toHaveBeenCalled();

    failSignIn = true;
    await clickButton('Sign in to ChatGPT');
    expect(renderer!.root.findByProps({ role: 'alert' }).props.children).toContain('finish signing in');
    expect(control('Send').props.disabled).toBe(true);

    failSignIn = false;
    await clickButton('Sign in to ChatGPT');
    expect(invoke.mock.calls.slice(-2)).toEqual([
      ['chat_provider_sign_in', { provider: 'chatgpt' }],
      ['chat_provider_status', { provider: 'chatgpt' }],
    ]);
    expect(control('Ask about this meeting').props.value).toBe('Saved meeting question');
    expect(getTranscript).not.toHaveBeenCalled();
    await send();
    expect(invoke).toHaveBeenLastCalledWith('meeting_chat', expect.objectContaining({
      provider: 'chatgpt', question: 'Saved meeting question', finished: true, snapshotFolder: 'saved-fiction',
    }));
  });

  test('blocks sends during saved config loading and without the local model', async () => {
    configLoading = true;
    localStatus = 'missing';
    await render();
    await change('Ask about this meeting', 'Unsent question');
    await send();
    expect(invoke).not.toHaveBeenCalled();

    configLoading = false;
    await act(async () => renderer!.update(meetingChat()));
    expect(control('Send').props.disabled).toBe(true);
    await send();
    expect(invoke.mock.calls).toEqual([['chat_provider_status', { provider: 'local' }]]);
    expect(getTranscript).not.toHaveBeenCalled();
  });

  test('keeps the expected provider while waiting for the transcript', async () => {
    let resolveTranscript!: (transcript: string) => void;
    getTranscript.mockImplementationOnce(() => new Promise(resolve => { resolveTranscript = resolve; }));
    await render();
    await change('Ask about this meeting', 'Question submitted to local AI');
    let pending!: Promise<void>;
    await act(async () => { pending = control('Send').props.onClick(); });

    savedConfig = cloudModel;
    await act(async () => renderer!.update(meetingChat()));
    await act(async () => { resolveTranscript('Fictional transcript'); await pending; });
    expect(invoke).toHaveBeenLastCalledWith('meeting_chat', expect.objectContaining({ provider: 'local' }));
  });
});

async function clickButton(label: string) {
  const button = renderer!.root.findAllByType('button').find(node => node.children.join('') === label);
  await act(async () => button!.props.onClick());
}

describe('quick question layout', () => {
  for (const finished of [false, true]) {
    test(`${finished ? 'saved' : 'live'} prompts wrap in a bounded area, separate from the controls`, async () => {
      preferences.set('graphite.chatPrompts.v1', JSON.stringify([
        { id: 'long', label: 'A'.repeat(120), question: 'Fictional question' },
      ]));
      await render(finished);
      const group = control('Quick questions');
      expect(group.props.className).toContain('flex-wrap');
      expect(group.props.className).toContain('overflow-y-auto');
      expect(group.props.className).toContain('max-height:460px');
      const buttons = group.findAllByType('button');
      expect(buttons.map(button => button.children.join(''))).toEqual(['A'.repeat(120), 'Slack follow-up']);
      for (const button of buttons) {
        expect(button.props.className).toContain('shrink-0');
        expect(button.props.className).toContain('min-h-7');
        expect(button.props.className).toContain('overflow-wrap:anywhere');
      }
      if (!finished) {
        const controls = control('Live meeting controls');
        expect(controls.findAllByType('button').map(button => button.children.join(''))).toContain('Stop recording');
        expect(controls.findAllByType('button').map(button => button.children.join(''))).toContain('Close Ask');
      }
    });
  }
});
