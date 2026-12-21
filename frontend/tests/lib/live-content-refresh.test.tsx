import { expect, test, mock } from 'bun:test';
import { act, create, type ReactTestRenderer } from 'react-test-renderer';

test('one refresh updates open views, ignores a late cache and survives offline refresh', async () => {
  const before = Object.getOwnPropertyDescriptor(globalThis,'window');
  const events = new EventTarget();
  Object.defineProperty(globalThis,'window',{ value: events, configurable: true });
  let resolve!: (v: object) => void;
  let cached!: (v: object) => void;
  let checks = 0;
  const invoke = (cmd: string) => {
    if (cmd === 'cached_live_content') return new Promise(r => { cached = r; });
    checks++;
    if (checks === 2) return Promise.reject(new Error('offline'));
    return new Promise(r => { resolve = r; });
  };
  mock.module('@tauri-apps/api/core', () => ({ invoke }));
  const { useLiveContent, refreshLiveContent } = await import('../../src/lib/live-content');
  function Panel() { return <span>{useLiveContent()?.revision ?? 0}</span>; }
  let view!: ReactTestRenderer;
  try {
    await act(async () => { view = create(<><Panel/><Panel/></>); });
    const same = refreshLiveContent();
    expect(checks).toBe(1);
    await act(async () => { resolve({revision:2}); await same; cached({revision:1}); });
    const values = () => view.root.findAllByType('span').map(s=>s.children[0]);
    expect(values()).toEqual(['2','2']);
    await expect(refreshLiveContent()).rejects.toThrow('offline');
    expect(values()).toEqual(['2','2']);
    await act(async () => { events.dispatchEvent(new Event('online')); resolve({ revision: 3 }); });
    expect(values()).toEqual(['3','3']);
  } finally {
    act(() => view?.unmount());
    if (before) Object.defineProperty(globalThis,'window',before);
    else Reflect.deleteProperty(globalThis,'window');
  }
});
