"use client";

import { useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';

interface IndicatorState {
  recording: boolean;
  paused: boolean;
  secs: number;
}

function clock(total: number): string {
  const s = Math.max(0, Math.floor(total));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const sec = s % 60;
  const mm = String(m).padStart(2, '0');
  const ss = String(sec).padStart(2, '0');
  return h > 0 ? `${h}:${mm}:${ss}` : `${mm}:${ss}`;
}

/** Small always-on-top chip shown while recording and Graphite is in the background. */
export default function IndicatorPage() {
  const [state, setState] = useState<IndicatorState>({ recording: false, paused: false, secs: 0 });
  const [stopping, setStopping] = useState(false);

  useEffect(() => {
    const tick = () => invoke<IndicatorState>('indicator_state').then(setState).catch(() => {});
    tick();
    const t = setInterval(tick, 1000);
    return () => clearInterval(t);
  }, []);

  const stop = async () => {
    setStopping(true);
    try {
      await invoke('indicator_stop');
    } finally {
      setStopping(false);
    }
  };

  return (
    <div
      data-tauri-drag-region
      className="flex h-screen w-screen select-none items-center gap-0.5 rounded-full border border-gray-200 bg-white/95 px-1 shadow-lg min-[192px]:gap-2 min-[192px]:px-2"
    >
      <div data-tauri-drag-region className="flex min-w-0 flex-1 items-center gap-1.5 pl-1">
        {/* eslint-disable-next-line @next/next/no-img-element */}
        <img data-tauri-drag-region src="/icon_32x32@2x.png" alt="" className="hidden h-4 w-4 shrink-0 rounded-md min-[216px]:block" draggable={false} />
        <span
          data-tauri-drag-region
          aria-hidden="true"
          className={`hidden h-2 w-2 shrink-0 rounded-full min-[192px]:block ${state.paused ? 'bg-amber-500' : 'animate-pulse bg-red-500'}`}
        />
        <div data-tauri-drag-region className="flex min-w-0 flex-col">
          <span
            data-tauri-drag-region
            role="timer"
            aria-label="Elapsed recording time"
            className="truncate font-mono text-[11px] leading-4 tabular-nums text-gray-900 min-[192px]:text-xs"
          >
            {clock(state.secs)}
          </span>
          {state.paused ? (
            <span data-tauri-drag-region className="text-[10px] leading-3 text-gray-600">Paused</span>
          ) : (
            <span className="sr-only">Transcribing</span>
          )}
        </div>
      </div>
      <div className="flex shrink-0 items-center gap-1">
        <button
          type="button"
          onClick={() => invoke('indicator_open')}
          className="grid h-8 w-10 place-items-center rounded-full text-xs text-gray-700 hover:bg-gray-100 focus-visible:outline focus-visible:outline-2 focus-visible:outline-stone-500"
        >
          Open
        </button>
        <button
          type="button"
          onClick={stop}
          disabled={stopping}
          className="grid h-8 w-[52px] place-items-center rounded-full bg-gray-900 text-xs text-white hover:bg-gray-700 focus-visible:outline focus-visible:outline-2 focus-visible:outline-stone-500 disabled:opacity-50"
        >
          {stopping ? 'Stopping' : 'Stop'}
        </button>
      </div>
    </div>
  );
}
