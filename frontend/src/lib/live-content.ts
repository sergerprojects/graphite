'use client';

import { useSyncExternalStore } from 'react';
import { invoke } from '@tauri-apps/api/core';

export interface LiveContent {
  revision: number;
  recipes: { id: string; name: string; prompt: string; output?: 'email' }[];
  prompts: { id: string; label: string; question: string }[];
  noteTemplates?: { key: string; label: string; body: string }[];
  releaseNotes: { version: string; date: string; items: string[] }[];
}

const interval = 60_000;
const subscribers = new Set<() => void>();
let current: LiveContent | null = null;
let pending: Promise<void> | undefined;
let timer: ReturnType<typeof setInterval>;
let lastCheck = 0;

export const getLiveContent = () => current;

function accept(next: LiveContent | null) {
  if (!next || next.revision <= (current?.revision ?? 0)) return;
  current = next;
  subscribers.forEach(notify => notify());
}

export function refreshLiveContent(): Promise<void> {
  if (!pending) {
    lastCheck = Date.now();
    pending = invoke<LiveContent>('refresh_live_content').then(accept)
      .finally(() => { pending = undefined; });
  }
  return pending;
}

function background() {
  void refreshLiveContent().catch(() => { /* Retain the last verified revision offline. */ });
}

function focus() {
  if (Date.now() - lastCheck >= interval) background();
}

function subscribe(notify: () => void) {
  if (typeof window === "undefined" || typeof window.addEventListener !== "function") return () => {};
  subscribers.add(notify);
  if (subscribers.size === 1) {
    void invoke<LiveContent | null>('cached_live_content').then(accept).catch(() => {});
    focus();
    timer = setInterval(() => { if (typeof document === "undefined" || !document.hidden) background(); }, interval);
    window.addEventListener('focus', focus);
    window.addEventListener('online', background);
  }
  return () => {
    subscribers.delete(notify);
    if (!subscribers.size) {
      clearInterval(timer);
      window.removeEventListener('focus', focus);
      window.removeEventListener('online', background);
    }
  };
}

export function useLiveContent() {
  return useSyncExternalStore(subscribe, getLiveContent, () => null);
}
