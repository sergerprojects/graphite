import { invoke } from '@tauri-apps/api/core';
import type { ChatProvider } from './chat';

const key = 'graphite.directory.v1';
export type Directory = { provider: ChatProvider; enabled: boolean };
export function directory(): Directory | null {
  try {
    const value = JSON.parse(localStorage.getItem(key) || 'null');
    if (value?.provider === 'claude' || value?.provider === 'chatgpt') {
      return { provider: value.provider, enabled: value.enabled === true };
    }
  } catch { /* No stored opt-in. */ }
  return null;
}

const pending = new Map<string, Promise<Record<string, string>>>();
let generation = 0;
export function saveDirectory(value: Directory | null) {
  if (value) localStorage.setItem(key, JSON.stringify(value));
  else localStorage.removeItem(key);
  generation++;
  pending.clear();
  window.dispatchEvent(new Event('graphite-directory-change'));
}

export function workEmails(emails: string[]) {
  return Array.from(new Set(emails.map(e => e.trim().toLowerCase())
    .filter(e => /^[a-z0-9._+'-]+@salesforce\.com$/.test(e)))).sort();
}

export async function lookupTitles(emails: string[]) {
  const config = directory();
  const list = workEmails(emails);
  if (!config?.enabled || !list.length) return {};
  const token = generation;
  const result: Record<string, string> = {};
  for (let i = 0; i < list.length; i += 25) {
    if (token !== generation || directory()?.provider !== config.provider || !directory()?.enabled) return {};
    const batch = list.slice(i, i + 25);
    const id = JSON.stringify([config.provider, batch]);
    let request = pending.get(id);
    if (!request) {
      request = invoke<Record<string, string>>('slack_attendee_titles', { provider: config.provider, emails: batch })
        .finally(() => { if (generation === token) pending.delete(id); });
      pending.set(id, request);
    }
    const titles = await request;
    if (token !== generation || directory()?.provider !== config.provider || !directory()?.enabled) return {};
    for (const email of batch) {
      const title = titles[email];
      if (typeof title === 'string' && title.trim()) result[email] = title.trim().slice(0, 160);
    }
  }
  return result;
}
