import React, { useState } from 'react';
import { ChevronLeft } from 'lucide-react';
import { Button } from '@/components/ui/button';
import { useOnboarding } from '@/contexts/OnboardingContext';
import { OnboardingContainer } from '../OnboardingContainer';
import { PracticeExample } from '../PracticeExample';

export function PracticeStep({ onBack, onComplete }: { onBack?: () => void; onComplete: () => void }) {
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
      title="Try meeting chat"
      description="Optional. Connect Claude or ChatGPT, then ask about a fictional meeting."
      hideProgress
    >
      <div className="mx-auto max-w-lg space-y-4">
        <PracticeExample disabled={finishing} />
        <div className="flex flex-wrap items-center justify-between gap-3">
          {onBack && <Button onClick={onBack} disabled={finishing} variant="ghost"><ChevronLeft /> Back to permissions</Button>}
          <Button onClick={finish} disabled={finishing} className="ml-auto">
            {finishing ? 'Finishing setup…' : 'Finish setup'}
          </Button>
        </div>
        {finishFailed && <p role="alert" className="text-right text-sm text-red-700">Couldn’t finish setup. Try again.</p>}
        <p className="pb-2 text-right text-xs text-gray-600">
          You can finish without trying chat. Find AI accounts in Settings → General and connect your calendar in Settings → Calendar.
        </p>
      </div>
    </OnboardingContainer>
  );
}
