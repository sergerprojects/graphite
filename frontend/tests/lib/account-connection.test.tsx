import { expect, mock, test } from 'bun:test';
import { act, create, type ReactTestRenderer } from 'react-test-renderer';

test('verification only sends a provider, requires a successful answer and retries after failure', async () => {
  const chat = { ...await import('../../src/lib/chat') };
  const platform = { ...await import('../../src/hooks/usePlatform') };
  const ready = new Set(['claude']);
  const verify = mock(async (_provider: string) => {});
  const signIn = mock(async (provider: string) => { ready.add(provider); });
  mock.module('../../src/hooks/usePlatform', () => ({ ...platform, usePlatform: () => 'macos' }));
  mock.module('../../src/lib/chat', () => ({
    ...chat, verifyChatProvider: verify, signInChatProvider: signIn,
    chatProviderStatus: async (id: string) => ready.has(id) ? 'ready' : 'signed_out',
  }));
  let view: ReactTestRenderer | undefined;
  try {
    const { ChatProviderConnection } = await import('../../src/components/AI/ChatProviderConnection');
    const click = async (label: string) => act(async () => {
      view!.root.findAllByType('button').find(b => b.children.join('') === label)!.props.onClick();
    });
    await act(async () => { view = create(<ChatProviderConnection provider="claude" />); });
    expect(verify).not.toHaveBeenCalled();
    verify.mockRejectedValueOnce(new Error('private error'));
    await click('Verify');
    expect(view!.root.findByProps({ role: 'alert' }).children.join('')).not.toContain('private error');
    await click('Retry verification');
    expect(view!.root.findByProps({ role: 'status' }).children.join('')).toContain('Claude answered');
    await act(async () => { view!.update(<ChatProviderConnection provider="chatgpt" />); });
    expect(view!.root.findAllByProps({ role: 'status' })).toHaveLength(0);
    await click('Sign in to ChatGPT');
    expect(signIn.mock.calls).toEqual([['chatgpt']]);
    expect(verify.mock.calls).toEqual([['claude'], ['claude'], ['chatgpt']]);
    expect(view!.root.findByProps({ role: 'status' }).children.join('')).toContain('ChatGPT answered');
  } finally {
    await act(async () => view?.unmount());
    mock.module('../../src/lib/chat', () => chat);
    mock.module('../../src/hooks/usePlatform', () => platform);
  }
});
