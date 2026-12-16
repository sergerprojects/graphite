'use client';

import { useEffect, useSyncExternalStore } from 'react';
import { setTheme } from '@tauri-apps/api/app';

export type Appearance = 'system' | 'light' | 'dark';
const key = 'graphite.appearance';
const changed = 'graphite-appearance-changed';
const query = '(prefers-color-scheme: dark)';

export function readAppearance(): Appearance {
  try {
    const value = localStorage.getItem(key);
    if (value === 'light' || value === 'dark') return value;
  } catch { /* Follow the system when storage is unavailable. */ }
  return 'system';
}

export function saveAppearance(value: Appearance) {
  localStorage.setItem(key, value);
  window.dispatchEvent(new Event(changed));
}

function subscribe(refresh: () => void) {
  const media = window.matchMedia(query);
  window.addEventListener(changed, refresh);
  window.addEventListener('storage', refresh);
  media.addEventListener('change', refresh);
  return () => {
    window.removeEventListener(changed, refresh);
    window.removeEventListener('storage', refresh);
    media.removeEventListener('change', refresh);
  };
}

export function useAppearance() {
  return useSyncExternalStore(subscribe, readAppearance, (): Appearance => 'system');
}

function resolved() {
  const value = readAppearance();
  return value === 'system' ? (window.matchMedia(query).matches ? 'dark' : 'light') : value;
}

export function useColorScheme() {
  return useSyncExternalStore(subscribe, resolved, () => 'light' as const);
}

/** The main window alone owns native appearance. The chip and alert only mirror it. */
export function useApplyAppearance(main: boolean) {
  const preference = useAppearance();
  const scheme = useColorScheme();
  useEffect(() => {
    document.documentElement.classList.toggle('dark', scheme === 'dark');
  }, [scheme]);
  useEffect(() => {
    if (main) void setTheme(preference === 'system' ? null : preference).catch(() => {});
  }, [main, preference]);
}
