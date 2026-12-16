import { check, type Update } from '@tauri-apps/plugin-updater';
import { relaunch } from '@tauri-apps/plugin-process';

/** A newer signed build on GitHub, or null. Throws when the update feed can't be read. */
export const findUpdate = (): Promise<Update | null> => check({ timeout: 30000 });

export const restartGraphite = () => relaunch();
