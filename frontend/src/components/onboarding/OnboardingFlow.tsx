import React, { useState } from 'react';
import { useOnboarding } from '@/contexts/OnboardingContext';
import { usePlatform } from '@/hooks/usePlatform';
import {
  WelcomeStep,
  PermissionsStep,
  DownloadProgressStep,
  PracticeStep,
  CalendarStep,
} from './steps';

interface OnboardingFlowProps {
  onComplete: () => void;
}

export function OnboardingFlow({ onComplete }: OnboardingFlowProps) {
  const { currentStep } = useOnboarding();
  const platform = usePlatform();
  const [setupStep, setSetupStep] = useState<'permissions' | 'practice' | 'calendar'>('permissions');
  const isMac = platform === 'macos';
  const isSetup = currentStep === 3 && platform !== 'unknown';
  const showPermissions = isMac && setupStep === 'permissions';

  return (
    <div className="onboarding-flow">
      {currentStep === 1 && <WelcomeStep />}
      {currentStep === 2 && <DownloadProgressStep />}
      {currentStep === 3 && platform === 'unknown' && (
        <p role="status" className="flex h-screen items-center justify-center text-sm text-gray-600">Getting setup ready…</p>
      )}
      {isSetup && showPermissions && <PermissionsStep onContinue={() => setSetupStep('practice')} />}
      {isSetup && !showPermissions && setupStep !== 'calendar' && (
        <PracticeStep
          onContinue={() => setSetupStep('calendar')}
          onBack={isMac ? () => setSetupStep('permissions') : undefined}
        />
      )}
      {isSetup && setupStep === 'calendar' && (
        <CalendarStep onComplete={onComplete} onBack={() => setSetupStep('practice')} />
      )}
    </div>
  );
}
