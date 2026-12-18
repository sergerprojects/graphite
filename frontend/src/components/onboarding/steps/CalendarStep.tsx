import React, { useState } from 'react';
import { ChevronLeft } from 'lucide-react';
import { ConnectionsTab } from '@/components/Settings/ConnectionsTab';
import { type CalendarConnectionState } from '@/components/Calendar/CalendarSettings';
import { Button } from '@/components/ui/button';
import { useOnboarding } from '@/contexts/OnboardingContext';
import { OnboardingContainer } from '../OnboardingContainer';

export function CalendarStep({ onBack, onComplete }: { onBack: () => void; onComplete: () => void }) {
  const { completeOnboarding } = useOnboarding();
  const [finishing, setFinishing] = useState(false);
  const [finishFailed, setFinishFailed] = useState(false);
  const [slackVerified, setSlackVerified] = useState(false);
  const [calendar, setCalendar] = useState<CalendarConnectionState>({ connected: false, busy: false });

  async function finish() {
    if (finishing || calendar.busy) return;
    setFinishing(true);
    setFinishFailed(false);
    try {
      await completeOnboarding();
      onComplete();
    } catch {
      setFinishFailed(true);
      setFinishing(false);
    }
  }

  const finishLabel = calendar.connected || slackVerified
    ? (calendar.needsVerification ? 'Finish without calendar verification' : 'Finish setup')
    : 'Skip for now';

  return (
    <OnboardingContainer
      title="Connect your work apps"
      description="Choose what to connect. You can skip this step and keep working on this device."
      hideProgress
      footer={(
        <div className="mx-auto max-w-lg space-y-2">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <Button onClick={onBack} disabled={finishing || calendar.busy} variant="ghost"><ChevronLeft /> Back to practice</Button>
            <Button onClick={finish} disabled={finishing || calendar.busy}>
              {finishing ? 'Finishing setup…' : finishLabel}
            </Button>
          </div>
          {finishFailed && <p role="alert" className="text-sm text-red-700">Couldn’t finish setup. Try again.</p>}
          <p className="text-xs text-gray-600">
            You can connect later in Settings → Connections. Your meeting AI is set separately in Settings → AI Setup.
          </p>
        </div>
      )}
    >
      <div className="mx-auto max-w-lg">
        <ConnectionsTab onboarding onSlackVerified={setSlackVerified} onConnectionChange={setCalendar} />
      </div>
    </OnboardingContainer>
  );
}
