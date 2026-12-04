import React from 'react';
import { ChevronLeft } from 'lucide-react';
import { Button } from '@/components/ui/button';
import { OnboardingContainer } from '../OnboardingContainer';
import { PracticeExample } from '../PracticeExample';

export function PracticeStep({ onBack, onContinue }: { onBack?: () => void; onContinue: () => void }) {
  return (
    <OnboardingContainer
      title="Try meeting chat"
      description="Optional. Connect Claude or ChatGPT, then ask about a fictional meeting."
      hideProgress
    >
      <div className="mx-auto max-w-lg space-y-4">
        <PracticeExample configureChat />
        <div className="flex flex-wrap items-center justify-between gap-3">
          {onBack && <Button onClick={onBack} variant="ghost"><ChevronLeft /> Back to permissions</Button>}
          <Button onClick={onContinue} className="ml-auto">Continue to Calendar</Button>
        </div>
        <p className="pb-2 text-right text-xs text-gray-600">You can try meeting chat later in Settings → AI Setup.</p>
      </div>
    </OnboardingContainer>
  );
}
