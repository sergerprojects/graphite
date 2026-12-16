import { resourceDir } from '@tauri-apps/api/path';
import type { Platform } from '@/hooks/usePlatform';

export const RELEASE_URL = 'https://github.com/sergerprojects/graphite/releases/latest';
const key = 'graphite.updater.lastAttempt.v1';

export type UpdateStage = 'check' | 'recording' | 'download' | 'install' | 'restart';
type Location = 'Applications' | 'disk image' | 'translocated' | 'other' | 'unknown';
type Version = { currentVersion: string; version: string };

export async function installLocation(platform: Platform): Promise<Location> {
  if (platform !== 'macos') return 'unknown';
  const path = await resourceDir().catch(() => '');
  if (!path) return 'unknown';
  if (path.includes('/AppTranslocation/')) return 'translocated';
  if (path.startsWith('/Volumes/Graphite')) return 'disk image';
  if (path.startsWith('/Applications/') || /^\/Users\/[^/]+\/Applications\//.test(path)) return 'Applications';
  return 'other';
}

// Never store or copy raw exception text, local paths, or URLs from the updater.
const guidance = {
  check: 'Couldn’t check for updates. Check your connection to GitHub and use Check now.',
  recording: 'Couldn’t confirm recording status. Wait for your meeting to save before trying again.',
  download: 'Download failed. Check your connection to GitHub, then retry or download the installer.',
  verify: 'Graphite couldn’t verify the download. The package was rejected. Get a fresh copy from the official release.',
  install: 'Installation failed. Check free space and permission to replace Graphite, or use the installer.',
  storage: 'Not enough disk space. Free up space before retrying the update.',
  location: 'After saving your meeting, quit Graphite, copy it to Applications and open that copy to update.',
  restart: 'Update installed. After saving your meeting, quit Graphite and reopen the updated app.',
  outdated: 'The previous update didn’t take effect. Open the updated copy in Applications or replace the old copy with the official download.',
  windows: 'The installer ran but this copy is still out of date. Close Graphite after saving and open the updated copy from Start, or run the official installer.',
};
type Issue = keyof typeof guidance;

export function updateProblem(stage: UpdateStage, error: unknown, location: Location): Issue {
  if (stage !== 'download' && stage !== 'install') return stage;
  if (/signature|minisign|public key|invalid.*signature/i.test(String(error))) return 'verify';
  if (/no space left|disk full|not enough space|os error (28|112)\b/i.test(String(error))) return 'storage';
  if (stage === 'install' && location !== 'Applications' && location !== 'unknown') return 'location';
  return stage;
}

export function recovery(issue: Issue, update: Version, platform: Platform, location: Location) {
  const safe = (v: string) => /^\d+\.\d+\.\d+$/.test(v) ? v : 'unknown';
  return {
    message: guidance[issue],
    details: `Graphite ${safe(update.currentVersion)} → ${safe(update.version)} · ${platform} · app location: ${location} · updater: ${issue}`,
  };
}

// The same old version seeing the same offer after an install indicates a
// stale launch. A new build on either side gets its own clean attempt.
export function rememberAttempt(update: Version, problem: Issue | 'installed') {
  try {
    localStorage.setItem(key, JSON.stringify({ from: update.currentVersion, to: update.version, problem }));
  } catch { /* In-memory protection remains active. */ }
}

export function previousProblem(update: Version, platform: Platform): Issue | null {
  try {
    const data = JSON.parse(localStorage.getItem(key) || 'null');
    if (!data || data.from !== update.currentVersion || data.to !== update.version) return null;
    if (data.problem === 'installed' || data.problem === 'restart') return platform === 'windows' ? 'windows' : 'outdated';
    if (Object.prototype.hasOwnProperty.call(guidance, data.problem)) return data.problem;
  } catch { /* Ignore damaged local preferences. */ }
  return null;
}
