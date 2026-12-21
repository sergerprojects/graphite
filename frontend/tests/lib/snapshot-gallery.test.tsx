import { afterEach, beforeEach, expect, mock, test } from 'bun:test';
import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { CaptureSettings } from '../../src/components/Calendar/CaptureSettings';
import { Switch } from '../../src/components/ui/switch';
import { ImageStrip } from '../../src/components/Images/ImageStrip';
import { snapshotTarget } from '../../src/lib/snapshot-jump';

const original = Object.getOwnPropertyDescriptor(globalThis, 'window');
const image = { name: 'sample.png', path: '/fixture/sample.png', at: 83.5, text: 'Demo' };
let rows: typeof image[];
let gallery: ReactTestRenderer | undefined;
const onJump = mock((_seconds: number) => {});
const events = new Map<string, (event: {payload: string}) => void>();
const preferences = mock((_command: string, _enabled: boolean) => {});
let captures = 0;
let readFailure = false;
const shortcut = () => window.dispatchEvent(Object.assign(new Event('keydown', { cancelable: true }), {
  key: 'S', shiftKey: true, metaKey: true,
}));
const button = (label: string) => gallery!.root.findByProps({ 'aria-label': label });

beforeEach(() => {
  captures = 0;
  readFailure = false;
  rows = [];
  onJump.mockClear();
  events.clear();
  const invoke = async (command: string, options: any) => {
    if (command === 'capture_status') return {
      snapshots: true, own_shares: false, accessibility: true, names: false, screen_recording: true,
    };
    if (command.startsWith('set_capture_')) return preferences(command, options.enabled);
    if (command === 'list_meeting_images') {
      if (readFailure) throw Error('Read failure');
      return rows;
    }
    if (command === 'get_snapshot_status') return 'waiting';
    if (command === 'capture_snapshot_now') { captures++; rows = [image]; return image.name; }
    if (command === 'plugin:event|listen') { events.set(options.event, options.handler); return events.size; }
    if (command === 'plugin:event|unlisten') return;
    throw new Error(command);
  };
  Object.defineProperty(globalThis, 'window', { configurable: true, value: Object.assign(new EventTarget(), {
    __TAURI_INTERNALS__: { invoke, transformCallback: (cb: unknown) => cb, convertFileSrc: (path: string) => path },
    __TAURI_EVENT_PLUGIN_INTERNALS__: { unregisterListener: (event: string) => events.delete(event) },
  }) });
});

afterEach(async () => {
  await act(async () => { gallery?.unmount(); });
  gallery = undefined;
  if (original) Object.defineProperty(globalThis, 'window', original);
  else Reflect.deleteProperty(globalThis, 'window');
});

test('detected share waits for this meeting’s files and retries failed reads', async () => {
  await act(async () => { gallery = create(<ImageStrip live folder="/fixture" />); });
  const status = () => gallery!.root.findByProps({ role: 'status' }).children.join('');
  const added = () => act(async () => { events.get('snapshot-added')!({ payload: image.name }); });
  await act(async () => { events.get('snapshot-status')!({ payload: 'sharing' }); });
  expect(status()).toBe('Screen share detected · No snapshots saved yet. Click Snapshot to capture now.');
  expect(button('Take snapshot').props.disabled).toBe(false);
  await added();
  expect(status()).toContain('No snapshots saved yet');
  readFailure = true;
  await added();
  expect(status()).toContain('Couldn’t check saved snapshots');
  readFailure = false;
  rows = [image];
  await added();
  expect(status()).toBe('Screen share detected · 1 saved');
  expect(button('Open image 1')).toBeTruthy();
});

test('manual capture and hotkey, live events, pause, blocked and disabled', async () => {
  await act(async () => { gallery = create(<ImageStrip live folder="/fixture" onJump={onJump} />); });
  const status = () => gallery!.root.findByProps({ role: 'status' }).children.join('');
  expect(status()).toBe('Waiting for screen share');
  await act(async () => { events.get('snapshot-status')!({ payload: 'sharing' }); });
  await act(async () => { await button('Take snapshot').props.onClick(); });
  expect(status()).toBe('Screen share detected · 1 saved');
  button('Jump to transcript at 1:23').props.onClick();
  expect(onJump).toHaveBeenCalledWith(83.5);
  await act(async () => { shortcut(); });
  expect(captures).toBe(2);
  await act(async () => { events.get('snapshot-status')!({ payload: 'blocked' }); });
  expect(status()).toContain('Retrying automatically');
  expect(button('Take snapshot').props.disabled).toBe(false);
  await act(async () => { shortcut(); });
  expect(captures).toBe(3);
  for (const payload of ['paused', 'permission', 'own', 'limit', 'storage', 'off']) {
    await act(async () => { events.get('snapshot-status')!({ payload }); });
    if (payload !== 'off') expect(button('Take snapshot').props.disabled).toBe(true);
    else expect(gallery!.root.findAllByProps({ 'aria-label': 'Take snapshot' })).toHaveLength(0);
    shortcut();
  }
  expect(captures).toBe(3);
});

test('saved gallery jumps and never registers capture actions', async () => {
  rows = [image];
  await act(async () => { gallery = create(<ImageStrip folder="/fixture" onJump={onJump} />); });
  act(() => gallery!.root.findByProps({ 'aria-expanded': false }).props.onClick());
  button('Jump to transcript at 1:23').props.onClick();
  expect(onJump).toHaveBeenCalledWith(83.5);
  shortcut();
  expect(captures).toBe(0);
  expect(events.size).toBe(0);
});

test('timestamp jumps to a fragment within a paragraph and requests later pages when needed', () => {
  const blocks = [{ textLength: 10, segments: [
    { id: 'first', timestamp: 4, endTime: 6, text: 'Hello' },
    { id: 'second', timestamp: 7, endTime: 9, text: 'World' },
  ] }];
  expect(snapshotTarget(blocks, 8, false)).toEqual({ index: 0, id: 'second', distance: 0 });
  expect(snapshotTarget(blocks, 11, true)).toBe('load');
  expect(snapshotTarget(blocks, 11, false)).toMatchObject({ id: 'second' });
  expect(snapshotTarget([], 11, false)).toBeUndefined();
});


test('own shares and sharing text with cloud AI require separate choices', async () => {
  await act(async () => { gallery = create(<CaptureSettings />); });
  const toggle = (label: string) => gallery!.root.findAllByType(Switch).find(n => n.props['aria-label'] === label)!.props;
  const cloud = 'Share snapshot text with cloud AI';
  const own = 'Include my own presentations';
  expect(toggle(cloud).checked).toBe(false);
  await act(async () => { await toggle(own).onCheckedChange(true); });
  expect(preferences).toHaveBeenCalledWith('set_capture_own_shares', true);
  expect(toggle(cloud).checked).toBe(false);
  await act(async () => { await toggle(cloud).onCheckedChange(true); });
  expect(preferences).toHaveBeenCalledWith('set_capture_snapshot_cloud_text', true);
  await act(async () => { await toggle('Snapshots of shared screens').onCheckedChange(false); });
  await act(async () => { await toggle(cloud).onCheckedChange(false); });
  expect(preferences).toHaveBeenCalledWith('set_capture_snapshot_cloud_text', false);
  expect(toggle(cloud).checked).toBe(false);
});
