'use client';

import { createContext, useContext, useEffect, useRef, useState, type ReactNode } from 'react';
import { ArrowDownToLine } from 'lucide-react';
import { toast } from 'sonner';
import { invoke } from '@tauri-apps/api/core';
import type { Update } from '@tauri-apps/plugin-updater';
import { checkForUpdate } from '@/lib/beta';
import { openExternal } from '@/lib/chat';
import { findUpdate, restartGraphite } from '@/lib/updater';
import { useRecordingState } from '@/contexts/RecordingStateContext';
import { recordingService } from '@/services/recordingService';
import { Button } from '@/components/ui/button';
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover';
import { usePlatform } from '@/hooks/usePlatform';

const EVERY = 4 * 60 * 60 * 1000;
const RETRY_WHILE_BUSY = 10 * 60 * 1000;

interface Release {
  version: string;
  installed?: boolean;
  downloadUrl?: string;
}

interface UpdateState {
  release: Release | null;
  meetingBusy: boolean;
  updating: boolean;
  error: string | null;
  checking: boolean;
  checkMessage: string | null;
  checkNow: () => void;
  updateNow: () => void;
}

const UpdateContext = createContext<UpdateState | null>(null);
export const useUpdateNotice = () => useContext(UpdateContext);

/** Share release discovery and the recording-safe install across the app. */
export function UpdateNotice({ children }: { children: ReactNode }) {
  const { isRecording, isStartingRecording, isStopping, isProcessing, isSaving } = useRecordingState();
  const meetingBusy = isRecording || isStartingRecording || isStopping || isProcessing || isSaving;
  const platform = usePlatform();
  const host = useRef(platform);
  host.current = platform;
  const busy = useRef(meetingBusy);
  busy.current = meetingBusy;
  const installed = useRef<string | null>(null);
  const downloaded = useRef<Update | null>(null);
  const found = useRef<Update | null>(null);
  const [release, setRelease] = useState<Release | null>(null);
  const [updating, setUpdating] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [checking, setChecking] = useState(false);
  const [checkMessage, setCheckMessage] = useState<string | null>(null);
  const updateAction = useRef<() => void>(() => {});
  const checkAction = useRef<() => void>(() => {});

  useEffect(() => {
    let alive = true;
    let timer: ReturnType<typeof setTimeout>;
    let applying = false;
    let checkingManually = false;
    let finding: Promise<Release | null> | null = null;
    const canApply = async () => {
      if (busy.current) return false;
      const recording = await recordingService.getRecordingState();
      return !busy.current && !recording.is_recording;
    };

    const getLatest = () => finding ??= (async () => {
      const previous = found.current;
      let update: Update | null;
      try {
        update = await findUpdate();
      } catch (error) {
        if (previous) throw error;
        const published = await checkForUpdate();
        const next = published.newer && published.url ? { version: published.latest, downloadUrl: published.url } : null;
        if (alive) setRelease(next);
        return next;
      }

      if (!alive) {
        if (update && update !== previous) void update.close().catch(() => {});
        return null;
      }
      if (!update && previous && installed.current === previous.version) update = previous;
      if (previous && update?.version === previous.version && update !== previous) {
        void update.close().catch(() => {});
        update = previous;
      } else if (previous && update !== previous) {
        if (downloaded.current === previous) downloaded.current = null;
        void previous.close().catch(() => {});
      }
      found.current = update;
      const next = update ? { version: update.version, installed: installed.current === update.version } : null;
      void invoke('set_update_ready', { version: update?.version ?? null }).catch(() => {});
      setRelease(next);
      return next;
    })().finally(() => { finding = null; });

    const apply = async (restart: boolean) => {
      if (applying || busy.current) return;
      applying = true;
      setUpdating(true);
      setError(null);
      try {
        if (!(await canApply())) return;
        if (finding) await finding.catch(() => null);
        if (!found.current && restart) await getLatest();
        const update = found.current;
        if (!alive || !update) return;
        if (installed.current !== update.version) {
          if (downloaded.current !== update) {
            await update.download();
            downloaded.current = update;
          }
          if (!alive || !(await canApply())) return;
          await update.install();
          installed.current = update.version;
          if (alive) setRelease({ version: update.version, installed: true });
        }
        if (restart && host.current !== 'windows' && alive && await canApply()) {
          await restartGraphite();
        }
      } catch {
        if (alive) setError('Couldn’t update Graphite. Try again.');
      } finally {
        applying = false;
        if (alive) setUpdating(false);
      }
    };

    const tick = async () => {
      let next = EVERY;
      try {
        if (applying) {
          next = RETRY_WHILE_BUSY;
          return;
        }
        const latest = await getLatest();
        // Windows installation exits Graphite, so only act there on a user's click.
        if (alive && latest && found.current && host.current === 'macos') {
          if (!busy.current) await apply(false);
          if (installed.current !== latest.version) next = RETRY_WHILE_BUSY;
        }
      } catch {
        // Leave any visible update in place while offline.
      } finally {
        if (alive) timer = setTimeout(tick, next);
      }
    };

    const check = async (showToast: boolean) => {
      if (checkingManually) return;
      if (applying) {
        if (showToast) toast('Graphite is updating.');
        return;
      }
      checkingManually = true;
      setChecking(true);
      setCheckMessage(null);
      try {
        const latest = await getLatest();
        const message = latest ? releaseMessage(latest) : 'Graphite is up to date.';
        if (!alive) return;
        setCheckMessage(latest ? null : message);
        if (showToast) toast.success(message);
      } catch {
        if (!alive) return;
        const message = 'Couldn’t check for Graphite updates. Try again.';
        setCheckMessage(message);
        if (showToast) toast.error(message);
      } finally {
        checkingManually = false;
        if (alive) setChecking(false);
      }
    };

    const fromMenu = () => {
      if (busy.current) {
        toast('Finish saving the meeting before updating.');
        return;
      }
      void apply(true);
    };
    const checkFromMenu = () => void check(true);
    updateAction.current = fromMenu;
    checkAction.current = () => void check(false);
    window.addEventListener('update-and-restart-from-tray', fromMenu);
    window.addEventListener('check-updates-from-tray', checkFromMenu);
    timer = setTimeout(tick, 8000);
    return () => {
      alive = false;
      clearTimeout(timer);
      window.removeEventListener('update-and-restart-from-tray', fromMenu);
      window.removeEventListener('check-updates-from-tray', checkFromMenu);
    };
  }, []);

  return (
    <UpdateContext.Provider value={{
      release, meetingBusy, updating, error, checking, checkMessage,
      checkNow: () => checkAction.current(), updateNow: () => updateAction.current(),
    }}>
      {children}
    </UpdateContext.Provider>
  );
}

function releaseMessage(release: Release) {
  return `Graphite ${release.version} ${release.installed ? 'is ready' : 'is available'}`;
}

function ReleaseDetails({ update }: { update: UpdateState & { release: Release } }) {
  return (
    <div role="status">
      <p className="text-sm font-medium text-stone-900">{releaseMessage(update.release)}</p>
      {update.meetingBusy && <p className="text-xs text-stone-600">Update after your meeting is saved.</p>}
      {update.error && <p className="text-xs text-red-700">{update.error}</p>}
    </div>
  );
}

export function UpdateAction() {
  const update = useUpdateNotice();
  if (!update?.release) return null;
  const { release, meetingBusy, updating, updateNow } = update;
  const releaseUrl = release.downloadUrl;
  return releaseUrl ? (
    <Button size="sm" variant="outline" onClick={() => void openExternal(releaseUrl)}>View release</Button>
  ) : (
    <Button size="sm" onClick={updateNow} disabled={meetingBusy || updating}>
      {updating ? 'Updating…' : release.installed ? 'Restart to update' : 'Update and restart'}
    </Button>
  );
}

export function SidebarUpdateBadge({ collapsed }: { collapsed: boolean }) {
  const update = useUpdateNotice();
  if (!update?.release) return null;
  const label = releaseMessage(update.release);
  return (
    <div className={collapsed ? 'flex w-full justify-center pb-1 pt-0.5' : 'ml-auto pr-1'}>
      <Popover>
        <PopoverTrigger asChild>
          <button
            type="button"
            className={`inline-flex h-7 items-center justify-center gap-1.5 rounded-full border border-amber-300 bg-amber-100 text-xs font-semibold text-amber-950 hover:bg-amber-200 focus-visible:outline focus-visible:outline-2 focus-visible:outline-amber-700 ${collapsed ? 'w-8' : 'px-2.5'}`}
            aria-label={label}
            title={label}
          >
            <ArrowDownToLine className="h-4 w-4" aria-hidden />
            {!collapsed && 'Update'}
          </button>
        </PopoverTrigger>
        <PopoverContent side={collapsed ? 'right' : 'bottom'} align="start" sideOffset={8} aria-label="Graphite update" className="w-[min(18rem,calc(100vw-1rem))] space-y-3 rounded-xl border-stone-200 bg-white p-3">
          <ReleaseDetails update={{ ...update, release: update.release }} />
          <UpdateAction />
        </PopoverContent>
      </Popover>
    </div>
  );
}

export function UpdateBanner() {
  const update = useUpdateNotice();
  if (!update?.release) return null;
  return (
    <section aria-label="Graphite update" className="shrink-0 border-y border-stone-200 bg-stone-100 px-4 py-2 sm:px-6">
      <div className="mx-auto flex max-w-5xl flex-wrap items-center justify-between gap-2">
        <div className="flex items-start gap-2 text-stone-800">
          <ArrowDownToLine className="mt-0.5 h-4 w-4 shrink-0" aria-hidden />
          <ReleaseDetails update={{ ...update, release: update.release }} />
        </div>
        <UpdateAction />
      </div>
    </section>
  );
}
