import { expect, mock, test } from 'bun:test';
import React from 'react';
import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import type { Platform } from '../../src/hooks/usePlatform';

const modules = {
  platform: { ...await import('../../src/hooks/usePlatform') },
  updater: { ...await import('../../src/lib/updater') },
  recording: { ...await import('../../src/services/recordingService') },
  context: { ...await import('../../src/contexts/RecordingStateContext') },
};

test('the sidebar and Home share signed updates and wait until recording saves', async () => {
  let isSaving = false;
  let nativeRecording = false;
  let platform: Platform = 'macos';
  const download = mock(async () => {});
  const install = mock(async () => {});
  const release = { version: '9.9.9', download, install, close: mock(async () => {}) };
  let latest = release;
  let offline = false;
  const findUpdate = mock(async () => {
    if (offline) throw new Error('Offline');
    return latest;
  });
  const restart = mock(async () => {});
  const setWindow = Object.getOwnPropertyDescriptor(globalThis, 'window');
  const originalTimeout = globalThis.setTimeout;
  let start!: () => unknown;
  Object.defineProperty(globalThis, 'window', {
    configurable: true,
    value: Object.assign(new EventTarget(), { __TAURI_INTERNALS__: { invoke: async () => {} } }),
  });
  globalThis.setTimeout = ((handler: (...args: unknown[]) => void, timeout?: number, ...args: unknown[]) => {
    if (timeout !== 8000) return originalTimeout(handler, timeout, ...args);
    start = () => handler(...args);
    return originalTimeout(() => {}, timeout);
  }) as typeof setTimeout;

  mock.module('../../src/hooks/usePlatform', () => ({ ...modules.platform, usePlatform: () => platform }));
  mock.module('../../src/lib/updater', () => ({ ...modules.updater, findUpdate, restartGraphite: restart }));
  mock.module('../../src/services/recordingService', () => ({
    ...modules.recording, recordingService: { getRecordingState: async () => ({ is_recording: nativeRecording }) },
  }));
  mock.module('../../src/contexts/RecordingStateContext', () => ({
    ...modules.context, useRecordingState: () => ({ isSaving }),
  }));

  let renderer: ReactTestRenderer | undefined;
  try {
    const { UpdateNotice, UpdateBanner, SidebarUpdateBadge } = await import('../../src/components/UpdateNotice');
    const render = (collapsed = true) => <UpdateNotice><SidebarUpdateBadge collapsed={collapsed} /><UpdateBanner /></UpdateNotice>;
    const checkFromMenu = () => window.dispatchEvent(new Event('check-updates-from-tray'));
    await act(async () => { renderer = create(render()); });
    expect(renderer!.toJSON()).toBeNull();
    await act(async () => { checkFromMenu(); checkFromMenu(); });
    expect(findUpdate).toHaveBeenCalledTimes(1);
    expect(download).not.toHaveBeenCalled();
    expect(install).not.toHaveBeenCalled();
    const badge = (version: string) => renderer!.root.findAllByType('button')
      .find(node => node.props['aria-label']?.startsWith(`Graphite ${version} `));
    expect(badge('9.9.9')).toBeDefined();

    platform = 'windows';
    isSaving = true;
    await act(async () => { renderer!.update(render(false)); });
    await act(async () => { await start(); });
    const action = () => renderer!.root.findAllByType('button').find(node => !node.props['aria-label'])!;
    expect(action().props.disabled).toBe(true);
    expect(JSON.stringify(renderer!.toJSON())).toContain('is available');
    expect(install).not.toHaveBeenCalled();

    isSaving = false;
    await act(async () => { renderer!.update(render()); });
    expect(action().props.disabled).toBe(false);
    expect(download).not.toHaveBeenCalled();
    download.mockImplementationOnce(async () => { nativeRecording = true; });
    await act(async () => { action().props.onClick(); });
    expect(download).toHaveBeenCalledTimes(1);
    expect(install).not.toHaveBeenCalled();

    const repeated = { ...release, close: mock(async () => {}), download: mock(async () => {}) };
    latest = repeated;
    await act(async () => { checkFromMenu(); });
    expect(repeated.close).toHaveBeenCalledTimes(1);
    expect(release.close).not.toHaveBeenCalled();

    nativeRecording = false;
    await act(async () => { action().props.onClick(); });
    expect(download).toHaveBeenCalledTimes(1);
    expect(install).toHaveBeenCalledTimes(1);
    expect(repeated.download).not.toHaveBeenCalled();
    expect(restart).not.toHaveBeenCalled();

    latest = { ...release, version: '9.9.10' };
    await act(async () => { checkFromMenu(); });
    expect(badge('9.9.9')).toBeUndefined();
    expect(badge('9.9.10')).toBeDefined();
    expect(install).toHaveBeenCalledTimes(1);
    expect(release.close).toHaveBeenCalledTimes(1);

    offline = true;
    await act(async () => { checkFromMenu(); });
    expect(badge('9.9.10')).toBeDefined();

    offline = false;
    latest = { ...release, version: '9.9.11' };
    await act(async () => { await start(); });
    expect(badge('9.9.10')).toBeUndefined();
    expect(badge('9.9.11')).toBeDefined();
  } finally {
    await act(async () => renderer?.unmount());
    globalThis.setTimeout = originalTimeout;
    if (setWindow) Object.defineProperty(globalThis, 'window', setWindow);
    else Reflect.deleteProperty(globalThis, 'window');
    mock.module('../../src/hooks/usePlatform', () => modules.platform);
    mock.module('../../src/lib/updater', () => modules.updater);
    mock.module('../../src/services/recordingService', () => modules.recording);
    mock.module('../../src/contexts/RecordingStateContext', () => modules.context);
  }
});
