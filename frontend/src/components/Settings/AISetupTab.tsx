'use client';

import { useEffect, useState } from 'react';
import { toast } from 'sonner';
import { AIProviderSettings, useSaveAiModel } from '@/components/AI/AIProviderSettings';
import { ModelSettingsModal, type ModelConfig } from '@/components/ModelSettingsModal';
import { PracticeExample } from '@/components/onboarding/PracticeExample';
import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle, DialogTrigger } from '@/components/ui/dialog';
import { useConfig } from '@/contexts/ConfigContext';
import { getCalendarStatus, type CalendarStatus } from '@/lib/calendar';
import { Switch } from '@/components/ui/switch';
import { PromptSettings } from './PromptSettings';

const calendarSourceLabels = {
  apple: 'Apple Calendar',
  claude: 'Claude connector',
  chatgpt: 'ChatGPT Google Calendar',
  google: 'Google Calendar',
  ical: 'Private calendar link',
};

function AdvancedModelSettings() {
  const { modelConfig, isModelConfigLoading } = useConfig();
  const saveModel = useSaveAiModel();
  const [open, setOpen] = useState(false);
  const [draft, setDraft] = useState(modelConfig);

  const save = async (config: ModelConfig) => {
    try {
      await saveModel(config);
    } catch (error) {
      toast.error('Could not save the AI model.');
      throw error;
    }

    setOpen(false);
    toast.success('AI model saved.');
  };

  return (
    <Dialog open={open} onOpenChange={nextOpen => {
      if (nextOpen) setDraft(modelConfig);
      setOpen(nextOpen);
    }}>
      <DialogTrigger asChild>
        <Button variant="outline" size="sm" disabled={isModelConfigLoading}>Advanced model settings</Button>
      </DialogTrigger>
      <DialogContent className="max-h-[calc(100dvh-2rem)] overflow-y-auto">
        <DialogTitle className="sr-only">Advanced model settings</DialogTitle>
        <DialogDescription className="sr-only">Manage existing or custom AI model configurations.</DialogDescription>
        <ModelSettingsModal
          modelConfig={draft}
          setModelConfig={setDraft}
          onSave={save}
          skipInitialFetch
          layout="dialog"
        />
      </DialogContent>
    </Dialog>
  );
}

export function AISetupTab({ onOpenCalendar }: { onOpenCalendar: () => void }) {
  const { isAutoSummary, toggleIsAutoSummary } = useConfig();
  const [calendar, setCalendar] = useState<CalendarStatus>();

  useEffect(() => {
    let active = true;
    void getCalendarStatus().then(status => { if (active) setCalendar(status); });
    return () => { active = false; };
  }, []);

  let calendarLabel = 'Checking calendar…';
  if (calendar) {
    calendarLabel = calendar.enabled
      ? (calendar.source ? calendarSourceLabels[calendar.source] : 'Calendar connected')
      : calendar.reason === 'unavailable' ? 'Calendar status unavailable' : 'No calendar connected';
  }

  return (
    <div className="space-y-6">
      <section aria-labelledby="graphite-ai" className="space-y-4 rounded-lg border p-4">
        <h2 id="graphite-ai" className="text-lg font-semibold text-gray-900">Graphite AI</h2>
        <AIProviderSettings />
        <div className="flex flex-wrap items-center gap-3 border-t pt-4">
          <Dialog>
            <DialogTrigger asChild><Button variant="outline" size="sm">Try meeting chat</Button></DialogTrigger>
            <DialogContent className="max-h-[calc(100dvh-2rem)] overflow-y-auto">
              <DialogHeader>
                <DialogTitle>Try meeting chat</DialogTitle>
                <DialogDescription>Ask your configured AI provider about a fictional meeting.</DialogDescription>
              </DialogHeader>
              <PracticeExample />
            </DialogContent>
          </Dialog>
          <AdvancedModelSettings />
        </div>
      </section>

      <section className="flex items-center justify-between gap-4 rounded-lg border p-4">
        <div>
          <h3 className="font-medium">Generate summaries automatically</h3>
          <p className="text-sm text-gray-600">Generate a summary when a newly recorded meeting opens, using the selected AI provider.</p>
        </div>
        <Switch aria-label="Generate summaries automatically" checked={isAutoSummary} onCheckedChange={toggleIsAutoSummary} />
      </section>

      <section className="space-y-3 rounded-lg border p-4">
        <PromptSettings />
      </section>

      <section className="flex flex-wrap items-center justify-between gap-3 rounded-lg border p-4">
        <div>
          <h3 className="font-medium">Calendar source</h3>
          <p className="text-sm text-gray-600">{calendarLabel}</p>
        </div>
        <Button variant="outline" size="sm" onClick={onOpenCalendar}>Open Calendar settings</Button>
      </section>
    </div>
  );
}
