import { expect, mock, test } from 'bun:test';
import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { ConnectionsTab } from '../../src/components/Settings/ConnectionsTab';
import { SavedCalendarLink } from '../../src/components/Calendar/CalendarLink';
import { directory, lookupTitles, saveDirectory } from '../../src/lib/directory';

test('Slack browser return, failed check, opt-in, saved invitees, and revocation', async () => {
  const old = Object.getOwnPropertyDescriptors(globalThis);
  const store = new Map();
  let fail = true;
  const staff = 'demo@salesforce.com';
  const guest = 'demo@example.com';
  const invoke = mock(async (name: string, args: any) => {
    if (name === 'calendar_status') return { enabled: false };
    if (name === 'chat_provider_status') return 'ready';
    if (name === 'open_external') return;
    if (name === 'slack_check_connection') {
      if (fail) throw Error('secret');
      return;
    }
    if (name === 'calendar_event_for_meeting') return {
      attendees: [staff, guest].map(email => ({ name: 'Demo', email })),
    };
    if (name === 'slack_attendee_titles') return { [staff]: 'Product Lead', [guest]: 'Wrong' };
    throw Error(name);
  });
  Object.defineProperty(globalThis, 'window', { configurable: true, value: Object.assign(new EventTarget(), { __TAURI_INTERNALS__: { invoke }, __TAURI_OS_PLUGIN_INTERNALS__: { platform: 'macos' } }) });
  Object.defineProperty(globalThis, 'localStorage', { configurable: true, value: {
    getItem: (k: string) => store.get(k), setItem: (k: string, v: string) => store.set(k,v), removeItem: (k: string) => store.delete(k),
  } });
  let root!: ReactTestRenderer;
  const text = () => JSON.stringify(root.toJSON());
  const calls = (s: string) => invoke.mock.calls.filter(([name]) => name === s);
  const click = (s: string) => act(async () => {
    const button = root.root.findAllByType('button').find(b => b.findAll(node => node.children.some(c => typeof c === 'string' && c.trim() === s)).length);
    if (!button) throw Error('Missing ' + s);
    await button.props.onClick();
  });
  try {
    await act(async () => { root = create(<ConnectionsTab onboarding />); });
    await click('Slack');
    await click('Connect Slack');
    expect(calls('open_external')[0][1].url).toBe('https://chatgpt.com/plugins/slack');
    await act(async () => { window.dispatchEvent(new Event('focus')); window.dispatchEvent(new Event('focus')); });
    expect(calls('slack_check_connection')).toHaveLength(1);
    expect(directory()).toBeNull();
    expect(text()).not.toContain('secret');
    fail = false;
    await click('Verify Slack');
    expect(directory()?.enabled).toBe(false);
    await lookupTitles([staff]);
    expect(calls('slack_attendee_titles')).toHaveLength(0);
    const optIn = root.root.findByProps({ 'aria-label': 'Show Slack job titles in meeting invitees' });
    await act(async () => optIn.props.onChange({ target: { checked: true } }));
    await act(async () => root.update(<SavedCalendarLink meetingId="fictional" onLinked={() => {}} />));
    expect(calls('slack_attendee_titles')).toHaveLength(0);
    await act(async () => root.root.findByType('button').props.onClick());
    expect(calls('slack_attendee_titles')[0][1]).toEqual({ provider: 'chatgpt', emails: [staff] });
    expect(text()).toContain('Product Lead');
    expect(text()).not.toContain('Wrong');
    const pending = lookupTitles([staff, staff.toUpperCase(), guest]);
    await act(async () => saveDirectory(null));
    expect(await pending).toEqual({});
    expect(text()).not.toContain('Product Lead');
  } finally {
    if (root) act(() => root.unmount());
    for (const key of ['window','localStorage']) {
      if (old[key]) Object.defineProperty(globalThis, key, old[key]);
      else Reflect.deleteProperty(globalThis, key);
    }
  }
});
