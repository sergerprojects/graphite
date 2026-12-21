import { invoke } from '@tauri-apps/api/core';
import { check } from '@tauri-apps/plugin-updater';
import { relaunch } from '@tauri-apps/plugin-process';

// Keep the signed bytes in native memory. Quit must never wait for a webview
// callback, a network request, or an unverified file from disk.
export const findUpdate = async () => {
  const update = await check({ timeout: 30000 });
  if (!update) return null;
  const args = { rid: update.rid };
  return {
    version: update.version,
    currentVersion: update.currentVersion,
    download: () => invoke<void>('stage_quit_update', args),
    install: () => invoke<void>('install_staged_update', args),
    async close() {
      try { await invoke('discard_quit_update', args); }
      finally { await update.close(); }
    },
  };
};
export type StagedUpdate = NonNullable<Awaited<ReturnType<typeof findUpdate>>>;

export const restartGraphite = () => relaunch();
