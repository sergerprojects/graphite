'use client';

import { useCallback, useEffect, useState } from 'react';
import { toast } from 'sonner';
import { Switch } from '@/components/ui/switch';
import { Button } from '@/components/ui/button';
import {
  testSpeakers,
  forgetSavedVoices,
  CaptureStatus,
  getCaptureStatus,
  openPrivacyPane,
  requestAccessibility,
  requestScreenRecording,
  setCaptureNames,
  setCaptureSnapshots,
  setCaptureOwnShares,
  setSnapshotCloudText,
} from '@/lib/capture';

function PermissionRow({
  granted,
  label,
  onSetUp,
}: {
  granted: boolean;
  label: string;
  onSetUp: () => void;
}) {
  return (
    <div className="flex items-center justify-between gap-3 text-sm">
      <span className={granted ? 'text-green-700' : 'text-gray-600'}>
        {granted ? `${label}: allowed` : `${label}: not allowed yet`}
      </span>
      {!granted && (
        <Button size="sm" variant="outline" onClick={onSetUp}>
          Set up
        </Button>
      )}
    </div>
  );
}

export function CaptureSettings() {
  const [status, setStatus] = useState<CaptureStatus | null>(null);

  const refresh = useCallback(() => {
    getCaptureStatus().then(setStatus).catch(() => {});
  }, []);

  useEffect(() => {
    refresh();
    // Permissions are granted in System Settings; re-check when we come back.
    window.addEventListener('focus', refresh);
    return () => window.removeEventListener('focus', refresh);
  }, [refresh]);

  const setUpAccessibility = async () => {
    const ok = await requestAccessibility().catch(() => false);
    if (!ok) await openPrivacyPane('Privacy_Accessibility').catch(() => {});
    refresh();
  };

  const setUpScreen = async () => {
    const ok = await requestScreenRecording().catch(() => false);
    if (!ok) await openPrivacyPane('Privacy_ScreenCapture').catch(() => {});
    refresh();
  };

  const toggleNames = async (on: boolean) => {
    try {
      await setCaptureNames(on);
      setStatus(s => (s ? { ...s, names: on } : s));
      if (on && status && !status.accessibility) await setUpAccessibility();
    } catch (e) {
      toast.error(`Could not change this setting: ${e}`);
    }
  };

  const toggleCloudText = async (on: boolean) => {
    try {
      await setSnapshotCloudText(on);
      setStatus(s => s ? { ...s, snapshot_cloud_text: on } : s);
    } catch (e) {
      toast.error(String(e));
    }
  };

  const toggleOwnShares = async (on: boolean) => {
    try {
      await setCaptureOwnShares(on);
      setStatus(s => (s ? { ...s, own_shares: on } : s));
    } catch (e) {
      toast.error(`Could not change this setting: ${e}`);
    }
  };

  const toggleSnapshots = async (on: boolean) => {
    try {
      await setCaptureSnapshots(on);
      setStatus(s => (s ? { ...s, snapshots: on } : s));
      if (on) {
        toast.info('Snapshots save shared content on this Mac. Make sure everyone on the call is fine with that.');
        if (status && !status.screen_recording) await setUpScreen();
        if (status && !status.accessibility) await setUpAccessibility();
      }
    } catch (e) {
      toast.error(`Could not change this setting: ${e}`);
    }
  };

  return (
    <div className="space-y-3">
      <h3 className="pt-2 text-lg font-semibold text-gray-900">Capture</h3>
      <div className="p-4 border rounded-lg space-y-3">
        <div className="flex items-center justify-between">
          <div className="flex-1 pr-4">
            <div className="font-medium">Names from the call app</div>
            <div className="text-sm text-gray-600">
              Graphite uses the speaking indicator in Google Meet (Chrome), Zoom, Teams and Slack Desktop Huddles to label the live and saved transcript. For Slack, keep the Huddle window open with participant tiles visible. If Graphite can’t confirm a name, it uses a speaker label. Voices you confirm stay on this Mac.
            </div>
          </div>
          <Switch checked={status?.names ?? true} disabled={!status} onCheckedChange={toggleNames} />
        </div>
        {status && (status.names || !status.accessibility) && (
          <PermissionRow granted={status.accessibility} label="Accessibility" onSetUp={setUpAccessibility} />
        )}
      </div>

      <div className="p-4 border rounded-lg space-y-3">
        <div className="flex items-center justify-between">
          <div className="flex-1 pr-4">
            <div className="font-medium">Snapshots of shared screens</div>
            <div className="text-sm text-gray-600">
              During recording, Graphite saves changes to shared content in Google Meet (Chrome), Slack desktop Huddles, Teams and Zoom on this Mac. Keep the presentation visible. Use the camera in live notes or press ⌘⇧S to save a snapshot. Pause recording to pause snapshots.
            </div>
          </div>
          <Switch aria-label="Snapshots of shared screens" checked={status?.snapshots ?? false} disabled={!status} onCheckedChange={toggleSnapshots} />
        </div>
        {status && status.snapshots && (
          <div className="space-y-2">
            <PermissionRow granted={status.screen_recording} label="Screen Recording" onSetUp={setUpScreen} />
            <PermissionRow granted={status.accessibility} label="Accessibility" onSetUp={setUpAccessibility} />
            <div className="flex items-center justify-between gap-3 pt-1 text-sm text-gray-600">
              <span>Include my own presentations when supported</span>
              <Switch aria-label="Include my own presentations" checked={status.own_shares} onCheckedChange={toggleOwnShares} />
            </div>
          </div>
        )}
        <div className="flex items-center justify-between gap-3 border-t pt-3">
          <div>
            <div className="font-medium">Share snapshot text with cloud AI</div>
            <p className="text-sm text-gray-600">Allow Graphite to include text read from saved snapshots when using Claude or ChatGPT. On-device AI keeps this text local. Images stay on this Mac.</p>
          </div>
          <Switch aria-label="Share snapshot text with cloud AI" checked={status?.snapshot_cloud_text ?? false}
            disabled={!status} onCheckedChange={toggleCloudText} />
        </div>
      </div>
    </div>
  );
}

export function CaptureDiagnostics() {
  const forgetVoices = async () => {
    try {
      await forgetSavedVoices();
      toast.success('Forgot the voices remembered from earlier meetings.');
    } catch (e) {
      toast.error(String(e));
    }
  };

  const checkSpeakers = async () => {
    try {
      toast.success(await testSpeakers(), { duration: 12000 });
    } catch (e) {
      toast.error(String(e));
    }
  };

  return (
    <div className="space-y-3">
      <div className="p-4 border rounded-lg space-y-2">
        <div className="font-medium">Call-app diagnostics</div>
        <div className="text-sm text-gray-600">
          Check speaker detection during a call or clear saved voices from this Mac.
        </div>
        <div className="flex flex-wrap gap-2">
          <Button size="sm" variant="outline" onClick={checkSpeakers}>Who is speaking now?</Button>
          <Button size="sm" variant="outline" onClick={forgetVoices}>Forget remembered voices</Button>
        </div>
      </div>
    </div>
  );
}
