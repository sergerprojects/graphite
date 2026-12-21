'use client';

import { useCallback, useEffect, useState } from 'react';
import { toast } from 'sonner';
import { Button } from '@/components/ui/button';
import { Switch } from '@/components/ui/switch';
import { openExternal } from '@/lib/chat';
import {
  FEEDBACK_URL,
  appDiagnostics,
  getRememberVoices,
  installVoiceModels,
  openGraphiteFolder,
  setRememberVoices,
  voiceModelsStatus,
} from '@/lib/beta';
import { UpdateAction, useUpdateNotice } from '@/components/UpdateNotice';

const row = 'flex items-center justify-between gap-4 rounded-lg border p-4';

function copy(text: string, done: string) {
  navigator.clipboard.writeText(text).then(
    () => toast.success(done),
    () => toast.error('Could not copy.')
  );
}

/** Updates, voice models, diagnostics, and storage. */
export function HealthSettings() {
  const [voice, setVoice] = useState<{ python_env: boolean; model: boolean } | null>(null);
  const [installing, setInstalling] = useState(false);
  const [remember, setRemember] = useState<boolean | null>(null);
  const update = useUpdateNotice();

  const refresh = useCallback(() => {
    voiceModelsStatus().then(setVoice).catch(() => setVoice(null));
    getRememberVoices().then(setRemember).catch(() => setRemember(null));
  }, []);
  useEffect(refresh, [refresh]);

  const install = async () => {
    setInstalling(true);
    try {
      toast.success(await installVoiceModels(), { duration: 8000 });
    } catch (e) {
      toast.error(String(e), { duration: 12000 });
    } finally {
      setInstalling(false);
      refresh();
    }
  };

  const voiceReady = voice?.python_env && voice?.model;

  return (
    <div className="space-y-4">
      <h3 className="text-lg font-semibold text-gray-900">Health and updates</h3>

      <div className={row}>
        <div className="flex-1">
          <div className="font-medium">Updates</div>
          <div role="status" className="text-sm text-gray-600">
            {update?.release
              ? `Graphite ${update.release.version} ${update.release.installed ? 'is ready' : 'is available'}`
              : update?.checkMessage ?? 'Graphite checks for updates automatically.'}
            {update?.release?.staged && !update.error && <p>Installs when you quit Graphite after your meeting is saved.</p>}
            {update?.release && update.checkMessage && <p>{update.checkMessage}</p>}
            {update?.release && update.meetingBusy && <p>Update after your meeting is saved.</p>}
            {update?.error && <p className="text-red-700">{update.error}</p>}
          </div>
        </div>
        <div className="flex shrink-0 gap-2">
          <UpdateAction />
          <Button size="sm" variant="outline" onClick={update?.checkNow} disabled={!update || update.checking || update.updating}>
            {update?.checking ? 'Checking…' : 'Check now'}
          </Button>
        </div>
      </div>

      <div className={row}>
        <div className="flex-1">
          <div className="font-medium">Voice models</div>
          <div className="text-sm text-gray-600">
            Tell people apart by voice (Speaker 1, 2, 3) when the call app can&apos;t name them. About 110 MB, installs in a few minutes.
          </div>
        </div>
        {voiceReady ? (
          <span className="text-sm text-green-700">Installed</span>
        ) : (
          <Button size="sm" onClick={install} disabled={installing}>{installing ? 'Installing…' : 'Install'}</Button>
        )}
      </div>

      <div className={row}>
        <div className="flex-1 pr-2">
          <div className="font-medium">Remember voices</div>
          <div className="text-sm text-gray-600">
            Saves the voices of people the call app named, on this Mac only, so the next meeting can name them sooner. These are voiceprints; some places require consent for them. Off by default.
          </div>
        </div>
        <Switch
          checked={remember === true}
          disabled={remember === null}
          onCheckedChange={v => {
            setRemember(v);
            setRememberVoices(v).catch(() => setRemember(!v));
          }}
        />
      </div>

      <div className={row}>
        <div className="flex-1">
          <div className="font-medium">Your data</div>
          <div className="text-sm text-gray-600">
            Transcripts and notes stay on this Mac, in your Movies folder (graphite-recordings) and Application Support. Delete a meeting from the sidebar; delete the folders to remove everything.
          </div>
        </div>
        <div className="flex shrink-0 gap-2">
          <Button size="sm" variant="outline" onClick={() => openGraphiteFolder('meetings')}>Meetings</Button>
          <Button size="sm" variant="outline" onClick={() => openGraphiteFolder('data')}>Settings folder</Button>
        </div>
      </div>

      <div className={row}>
        <div className="flex-1">
          <div className="font-medium">Something wrong?</div>
          <div className="text-sm text-gray-600">Copy a short report (versions and what is set up, no meeting content) and send it with your question.</div>
        </div>
        <div className="flex shrink-0 gap-2">
          <Button size="sm" variant="outline" onClick={async () => copy(await appDiagnostics(), 'Diagnostics copied.')}>Copy diagnostics</Button>
          <Button size="sm" variant="outline" onClick={() => openExternal(FEEDBACK_URL)}>Report a problem</Button>
        </div>
      </div>
    </div>
  );
}
