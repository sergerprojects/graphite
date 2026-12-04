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
import { usePlatform } from '@/hooks/usePlatform';

const EVERY = 4 * 60 * 60 * 1000;
const RETRY_WHILE_RECORDING = 10 * 60 * 1000;

interface Release {
  version: string;
  installed?: boolean;
  downloadUrl?: string;
}

interface UpdateBannerState {
  release: Release | null;
  meetingBusy: boolean;
  updating: boolean;
  error: string | null;
  updateNow: () => void;
}

const UpdateBannerContext = createContext<UpdateBannerState | null>(null);

/** Check the signed release feed for Home and the tray. */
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
  const applying = useRef(false);
  const action = useRef<() => void>(() => {});
  const [release, setRelease] = useState<Release | null>(null);
  const [updating, setUpdating] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    let timer: ReturnType<typeof setTimeout>;
    const canApply = async () => {
      if (busy.current) return false;
      const recording = await recordingService.getRecordingState();
      return !busy.current && !recording.is_recording;
    };

    const apply = async (restart: boolean) => {
      if (applying.current || busy.current) return;
      applying.current = true;
      setUpdating(true);
      setError(null);
      try {
        if (!(await canApply())) return;
        const update = found.current ?? (restart ? await findUpdate() : null);
        if (!update) {
          if (restart) toast.success('Graphite is up to date');
          return;
        }
        found.current = update;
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
        applying.current = false;
        if (alive) setUpdating(false);
      }
    };

    const tick = async () => {
      let next = EVERY;
      try {
        let update: Update | null;
        try {
          update = found.current ?? await findUpdate();
        } catch {
          const published = await checkForUpdate();
          if (alive && published.newer && published.url) {
            setRelease({ version: published.latest, downloadUrl: published.url });
          }
          return;
        }
        if (!alive) return;
        found.current = update;
        void invoke('set_update_ready', { version: update?.version ?? null }).catch(() => {});
        if (update) {
          setRelease({ version: update.version, installed: installed.current === update.version });
          // The Windows installer exits Graphite, so wait for the user's click.
          if (host.current === 'macos' && !busy.current) await apply(false);
          if (host.current === 'macos' && installed.current !== update.version) {
            next = RETRY_WHILE_RECORDING;
          }
        } else {
          setRelease(null);
        }
      } catch {
        // Leave any visible update in place while offline.
      } finally {
        if (alive) timer = setTimeout(tick, next);
      }
    };

    const fromTray = () => {
      if (busy.current) {
        toast('Finish saving the meeting before updating.');
        return;
      }
      void apply(true);
    };
    action.current = fromTray;
    window.addEventListener('update-and-restart-from-tray', fromTray);
    timer = setTimeout(tick, 8000);
    return () => {
      alive = false;
      clearTimeout(timer);
      window.removeEventListener('update-and-restart-from-tray', fromTray);
    };
  }, []);

  return (
    <UpdateBannerContext.Provider value={{ release, meetingBusy, updating, error, updateNow: () => action.current() }}>
      {children}
    </UpdateBannerContext.Provider>
  );
}

export function UpdateBanner() {
  const update = useContext(UpdateBannerContext);
  if (!update?.release) return null;
  const { release, meetingBusy, updating, error, updateNow } = update;
  const releaseUrl = release.downloadUrl;
  return (
    <section aria-label="Graphite update" className="shrink-0 border-y border-stone-200 bg-stone-100 px-4 py-2 sm:px-6">
      <div className="mx-auto flex max-w-5xl flex-wrap items-center justify-between gap-2">
        <div className="flex items-start gap-2 text-sm text-stone-800" role="status">
          <ArrowDownToLine className="mt-0.5 h-4 w-4 shrink-0" aria-hidden />
          <div>
            <p className="font-medium">Graphite {release.version} {release.installed ? 'is ready' : 'is available'}</p>
            {meetingBusy && <p className="text-xs text-stone-600">Update after your meeting is saved.</p>}
            {error && <p className="text-xs text-red-700">{error}</p>}
          </div>
        </div>
        {releaseUrl ? (
          <Button size="sm" variant="outline" onClick={() => void openExternal(releaseUrl)}>
            View release
          </Button>
        ) : (
          <Button size="sm" onClick={updateNow} disabled={meetingBusy || updating}>
            {updating ? 'Updating…' : release.installed ? 'Restart to update' : 'Update and restart'}
          </Button>
        )}
      </div>
    </section>
  );
}
