import { expect, mock, test } from 'bun:test';
import React from 'react';
import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import type { Platform } from '../../src/hooks/usePlatform';

import { previousProblem, recovery, rememberAttempt, updateProblem } from '../../src/lib/update-recovery';

test('update messages only expose safe categories and detect signature, disk, and location failures', () => {
  const raw = 'signature mismatch at /Users/private/path?token=secret';
  expect(updateProblem('download', raw, 'unknown')).toBe('verify');
  expect(updateProblem('install', 'OS error 28', 'Applications')).toBe('storage');
  expect(updateProblem('install', 'permission denied', 'disk image')).toBe('location');
  expect(updateProblem('download', 'timeout', 'unknown')).toBe('download');
  expect(updateProblem('restart', 'timeout', 'unknown')).toBe('restart');
  const result = recovery('verify', { currentVersion: '1.0.0', version: raw }, 'macos', 'Applications');
  expect(result.details).toContain('verify');
  expect(JSON.stringify(result)).not.toContain('private');
});

test('reopening the old copy after install pauses the loop only for that version pair', () => {
  const descriptor = Object.getOwnPropertyDescriptor(globalThis, 'localStorage');
  let stored = '';
  Object.defineProperty(globalThis, 'localStorage', { configurable: true, value: {
    getItem: () => stored, setItem: (_: string, value: string) => { stored = value; },
  }});
  try {
    const update = { currentVersion: '1.0.0', version: '1.1.0' };
    rememberAttempt(update, 'installed');
    expect(previousProblem(update, 'macos')).toBe('outdated');
    expect(previousProblem(update, 'windows')).toBe('windows');
    expect(previousProblem({ ...update, version: '1.2.0' }, 'macos')).toBeNull();
    expect(previousProblem({ ...update, currentVersion: '1.0.1' }, 'macos')).toBeNull();
    rememberAttempt(update, 'install');
    expect(previousProblem(update, 'macos')).toBe('install');
  } finally {
    if (descriptor) Object.defineProperty(globalThis, 'localStorage', descriptor);
    else Reflect.deleteProperty(globalThis, 'localStorage');
  }
});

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
    value: Object.assign(new EventTarget(), { __TAURI_INTERNALS__: { invoke: async (cmd: string) => cmd === 'capture_status' ? { names: true, snapshots: true, accessibility: false, screen_recording: false } : undefined } }),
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
    const { UpdateNotice, UpdateBanner, UpdateAction, SidebarUpdateBadge } = await import('../../src/components/UpdateNotice');
    const render = (collapsed = true) => <UpdateNotice><SidebarUpdateBadge collapsed={collapsed} /><UpdateBanner /><UpdateAction /></UpdateNotice>;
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
    // Windows now stages its verified installer, but never invokes install on a timer.
    expect(download).toHaveBeenCalledTimes(2);
    expect(install).toHaveBeenCalledTimes(1);
    expect(restart).not.toHaveBeenCalled();
    expect(badge('9.9.11')?.props.title).toContain('Installs when you quit Graphite.');
    expect(renderer!.root.findAllByType('section')).toHaveLength(0);

    // A failed user-requested installation must allow recovery without endlessly
    // retrying or reusing the old package, even after a manual update check.
    platform = 'macos';
    await act(async () => { renderer!.update(render()); });
    install.mockImplementationOnce(async () => { throw new Error('permission denied /Users/private'); });
    await act(async () => { await start(); });
    expect(download).toHaveBeenCalledTimes(2);
    expect(install).toHaveBeenCalledTimes(1);
    await act(async () => { await start(); });
    expect(download).toHaveBeenCalledTimes(2);
    expect(install).toHaveBeenCalledTimes(1);
    nativeRecording = true;
    await act(async () => { action().props.onClick(); });
    expect(install).toHaveBeenCalledTimes(1);
    nativeRecording = false;
    await act(async () => { action().props.onClick(); });
    expect(download).toHaveBeenCalledTimes(2);
    expect(install).toHaveBeenCalledTimes(2);
    expect(JSON.stringify(renderer!.toJSON())).toContain('Installation failed');
    expect(JSON.stringify(renderer!.toJSON())).toContain('Get installer');
    expect(JSON.stringify(renderer!.toJSON())).not.toContain('/Users/private');
    latest = { ...release, version: '9.9.11', close: mock(async () => {}) };
    await act(async () => { await start(); });
    expect(install).toHaveBeenCalledTimes(2);
    restart.mockImplementationOnce(async () => { throw new Error('blocked'); });
    await act(async () => { action().props.onClick(); });
    expect(download).toHaveBeenCalledTimes(3);
    expect(install).toHaveBeenCalledTimes(3);
    expect(JSON.stringify(renderer!.toJSON())).toContain('Update installed');
    const { CaptureNotice } = await import('../../src/components/Live/CaptureNotice');
    await act(async () => { renderer!.update(<UpdateNotice><UpdateBanner /><CaptureNotice /></UpdateNotice>); });
    expect(JSON.stringify(renderer!.toJSON())).toContain('Restart to update before changing permissions');
    expect(JSON.stringify(renderer!.toJSON())).not.toContain('Check access');
    await act(async () => { action().props.onClick(); });
    expect(restart).toHaveBeenCalledTimes(2);
    expect(install).toHaveBeenCalledTimes(3);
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
