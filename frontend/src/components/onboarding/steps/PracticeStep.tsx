import React from 'react';
import { ChevronLeft } from 'lucide-react';
import { AIProviderSettings } from '@/components/AI/AIProviderSettings';
import { Button } from '@/components/ui/button';
import { OnboardingContainer } from '../OnboardingContainer';
import { PracticeExample } from '../PracticeExample';

export function PracticeStep({ onBack, onContinue }: { onBack?: () => void; onContinue: () => void }) {
  return (
    <OnboardingContainer
      title="Set up Graphite AI"
      description="Optional. Use AI on this device or connect Claude or ChatGPT, then try a fictional question."
      hideProgress
    >
      <div className="mx-auto max-w-lg space-y-4">
        <section className="rounded-xl border border-gray-200 bg-white p-4">
          <AIProviderSettings />
        </section>
        <PracticeExample />
        <div className="flex flex-wrap items-center justify-between gap-3">
          {onBack && <Button onClick={onBack} variant="ghost"><ChevronLeft /> Back to permissions</Button>}
          <Button onClick={onContinue} className="ml-auto">Continue to Connections</Button>
        </div>
        <p className="pb-2 text-right text-xs text-gray-600">You can try meeting chat later in Settings → AI Setup.</p>
      </div>
    </OnboardingContainer>
  );
}
