import React, { useState } from 'react';
import { ChevronLeft } from 'lucide-react';
import { CalendarSettings } from '@/components/Calendar/CalendarSettings';
import { Button } from '@/components/ui/button';
import { useOnboarding } from '@/contexts/OnboardingContext';
import { OnboardingContainer } from '../OnboardingContainer';

export function CalendarStep({ onBack, onComplete }: { onBack: () => void; onComplete: () => void }) {
  const { completeOnboarding } = useOnboarding();
  const [finishing, setFinishing] = useState(false);
  const [finishFailed, setFinishFailed] = useState(false);

  async function finish() {
    if (finishing) return;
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

  return (
    <OnboardingContainer
      title="Connect your calendar"
      description="Optional. Graphite reads your calendar to name meetings and see who was invited."
      hideProgress
      footer={(
        <div className="mx-auto max-w-lg space-y-2">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <Button onClick={onBack} disabled={finishing} variant="ghost"><ChevronLeft /> Back to practice</Button>
            <Button onClick={finish} disabled={finishing}>{finishing ? 'Finishing setup…' : 'Finish setup'}</Button>
          </div>
          {finishFailed && <p role="alert" className="text-sm text-red-700">Couldn’t finish setup. Try again.</p>}
          <p className="text-xs text-gray-600">
            You can finish without connecting. Find calendar connections in Settings → Calendar and chat accounts in Settings → AI Setup.
          </p>
        </div>
      )}
    >
      <div className="mx-auto max-w-lg">
        <CalendarSettings section="calendar" />
      </div>
    </OnboardingContainer>
  );
}
