import { test, expect, mock } from 'bun:test';
import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { CalendarSettings } from '../../src/components/Calendar/CalendarSettings';

test('only the requested calendar checks once after browser return and verifies fresh visible meetings', async () => {
  const original = Object.getOwnPropertyDescriptor(globalThis, 'window');
  const platform = { ...await import('../../src/hooks/usePlatform') };
  mock.module('../../src/hooks/usePlatform', () => ({ ...platform, usePlatform: () => 'macos' }));
  let source = 'claude';
  let failOpen = false;
  const invoke = mock(async (command: string, args: { url?: string } = {}) => {
    if (command === 'calendar_status') return { source, enabled: true, reason: null };
    if (command === 'open_external') {
      if (failOpen) throw new Error('private data');
      return;
    }
    if (command === 'calendar_connect') return { ok: true, state: 'ready', verification: { state: 'empty', visible_count: 0 } };
    if (command === 'calendar_connect_chatgpt') {
      source = 'chatgpt';
      return { source, enabled: true, reason: null, verification: { state: 'verified', visible_count: 3 } };
    }
    throw new Error('Unexpected call ' + command);
  });
  Object.defineProperty(globalThis, 'window', { configurable: true, value: Object.assign(new EventTarget(), { __TAURI_INTERNALS__: { invoke } }) });
  let root!: ReactTestRenderer;
  const action = (text: string) => act(async () => {
    const button = root.root.findAllByType('button').find(b => b.children.join('').includes(text));
    if (!button) throw new Error('Missing button ' + text);
    await button.props.onClick();
  });
  const checkCalls = () => invoke.mock.calls.filter(([command]) => command.startsWith('calendar_connect'));
  const back = () => act(async () => {
    window.dispatchEvent(new Event('blur'));
    window.dispatchEvent(new Event('focus'));
    window.dispatchEvent(new Event('focus'));
  });
  try {
    await act(async () => { root = create(<CalendarSettings section="calendar" />); });
    await action('Connect Google Calendar in Claude');
    expect(invoke.mock.calls.at(-1)?.[1]?.url).toBe('https://claude.ai/settings/connectors');
    expect(checkCalls()).toHaveLength(0);
    await back();
    await back();
    expect(checkCalls()).toHaveLength(1);
    expect(JSON.stringify(root.toJSON())).toContain('No events returned');
    expect(JSON.stringify(root.toJSON())).not.toContain('Verified in Coming up');
    await action('Connect Google Calendar in ChatGPT');
    expect(invoke.mock.calls.at(-1)?.[1]?.url).toStartWith('https://chatgpt.com/apps/google-calendar/');
    await back();
    expect(checkCalls()).toHaveLength(2);
    expect(JSON.stringify(root.toJSON())).toContain('Verified in Coming up');
    await action('Connect Google Calendar in Claude');
    await action('Cancel');
    await back();
    expect(checkCalls()).toHaveLength(2);
    failOpen = true;
    await action('Connect Google Calendar in Claude');
    await back();
    expect(checkCalls()).toHaveLength(2);
    expect(JSON.stringify(root.toJSON())).toContain('Couldn’t open your browser');
    expect(JSON.stringify(root.toJSON())).not.toContain('private data');
  } finally {
    await act(async () => { root?.unmount(); });
    mock.module('../../src/hooks/usePlatform', () => platform);
    if (original) Object.defineProperty(globalThis, 'window', original);
    else Reflect.deleteProperty(globalThis, 'window');
  }
});
