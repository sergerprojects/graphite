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

test('Home keeps the Windows update visible and waits for saving before installing', async () => {
  let isSaving = true;
  let nativeRecording = false;
  const platform: Platform = 'windows';
  const download = mock(async () => {});
  const install = mock(async () => {});
  const release = { version: '9.9.9', download, install };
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
  mock.module('../../src/lib/updater', () => ({ ...modules.updater, findUpdate: async () => release, restartGraphite: restart }));
  mock.module('../../src/services/recordingService', () => ({
    ...modules.recording, recordingService: { getRecordingState: async () => ({ is_recording: nativeRecording }) },
  }));
  mock.module('../../src/contexts/RecordingStateContext', () => ({
    ...modules.context, useRecordingState: () => ({ isSaving }),
  }));

  let renderer: ReactTestRenderer | undefined;
  try {
    const { UpdateNotice, UpdateBanner } = await import('../../src/components/UpdateNotice');
    const render = () => <UpdateNotice><UpdateBanner /></UpdateNotice>;
    await act(async () => { renderer = create(render()); });
    expect(renderer!.toJSON()).toBeNull();
    await act(async () => { await start(); });

    const action = () => renderer!.root.findByType('button');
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

    nativeRecording = false;
    await act(async () => { action().props.onClick(); });
    expect(download).toHaveBeenCalledTimes(1);
    expect(install).toHaveBeenCalledTimes(1);
    expect(restart).not.toHaveBeenCalled();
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
