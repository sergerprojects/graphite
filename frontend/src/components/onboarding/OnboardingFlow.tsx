import React, { useState } from 'react';
import { useOnboarding } from '@/contexts/OnboardingContext';
import { usePlatform } from '@/hooks/usePlatform';
import {
  WelcomeStep,
  PermissionsStep,
  DownloadProgressStep,
  PracticeStep,
} from './steps';

interface OnboardingFlowProps {
  onComplete: () => void;
}

export function OnboardingFlow({ onComplete }: OnboardingFlowProps) {
  const { currentStep } = useOnboarding();
  const platform = usePlatform();
  const [showPractice, setShowPractice] = useState(false);
  const isMac = platform === 'macos';
  const isSetup = currentStep === 3 && platform !== 'unknown';

  return (
    <div className="onboarding-flow">
      {currentStep === 1 && <WelcomeStep />}
      {currentStep === 2 && <DownloadProgressStep />}
      {currentStep === 3 && platform === 'unknown' && (
        <p role="status" className="flex h-screen items-center justify-center text-sm text-gray-600">Getting setup ready…</p>
      )}
      {isSetup && isMac && !showPractice && <PermissionsStep onContinue={() => setShowPractice(true)} />}
      {isSetup && (!isMac || showPractice) && (
        <PracticeStep onComplete={onComplete} onBack={isMac ? () => setShowPractice(false) : undefined} />
      )}
    </div>
  );
}
