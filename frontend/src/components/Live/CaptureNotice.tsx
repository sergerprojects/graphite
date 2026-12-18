'use client';

import { useEffect, useState } from 'react';
import { useUpdateNotice } from '@/components/UpdateNotice';
import { usePlatform } from '@/hooks/usePlatform';
import { CaptureStatus, getCaptureStatus, openPrivacyPane, requestAccessibility, requestScreenRecording } from '@/lib/capture';

/**
 * While transcribing: if call names or screen-share snapshots are switched on but macOS
 * has not allowed what they need, say so right here, with a button to fix it.
 */
export function CaptureNotice() {
  const [s, setS] = useState<CaptureStatus | null>(null);
  const platform = usePlatform();
  const update = useUpdateNotice();

  useEffect(() => {
    let alive = true;
    const poll = () => getCaptureStatus().then(v => alive && setS(v)).catch(() => {});
    poll();
    const id = setInterval(poll, 5000);
    return () => {
      alive = false;
      clearInterval(id);
    };
  }, []);

  // Names and snapshots read the call app through macOS Accessibility; only the Mac has them for now.
  if (!s || platform !== 'macos') return null;
  const needAccess = (s.names || s.snapshots) && !s.accessibility;
  const features = s.names && needAccess ? (s.snapshots ? 'Speaker names and snapshots' : 'Speaker names') : 'Snapshots';
  const needScreen = s.snapshots && !s.screen_recording;
  if (!needAccess && !needScreen) return null;

  const permissions = needAccess && needScreen ? 'Accessibility and Screen Recording' : needAccess ? 'Accessibility' : 'Screen Recording';
  if (update?.release?.installed) {
    return (
      <div role="status" className="mb-3 rounded-lg border border-amber-200 bg-amber-50 px-3 py-2 text-sm text-amber-900">
        Graphite can’t use {permissions} right now. Once this meeting saves, choose Restart to update before changing permissions.
      </div>
    );
  }

  const fix = async () => {
    if (needAccess) {
      await requestAccessibility().catch(() => {});
      await openPrivacyPane('Privacy_Accessibility').catch(() => {});
    } else {
      await requestScreenRecording().catch(() => {});
      await openPrivacyPane('Privacy_ScreenCapture').catch(() => {});
    }
  };

  return (
    <div className="mb-3 flex items-center justify-between gap-3 rounded-lg border border-amber-200 bg-amber-50 px-3 py-2 text-sm text-amber-900">
      <span>
        {features} need {permissions} access. If already enabled, quit and reopen Graphite after this meeting saves.
      </span>
      <button onClick={fix} className="shrink-0 rounded-md bg-amber-900 px-2.5 py-1 text-xs text-white hover:bg-amber-800">
        Check access
      </button>
    </div>
  );
}
