'use client';

import React, { useState, useEffect, useRef } from 'react';
import { ArrowLeft, Settings2, Sparkles, Mic, Database as DatabaseIcon, Plug, ScanText } from 'lucide-react';
import { useRouter } from 'next/navigation';
import { TranscriptSettings } from '@/components/TranscriptSettings';
import { RecordingSettings } from '@/components/RecordingSettings';
import { PreferenceSettings } from '@/components/PreferenceSettings';
import { AISetupTab } from '@/components/Settings/AISetupTab';
import { ConnectionsTab } from '@/components/Settings/ConnectionsTab';
import { CaptureTab } from '@/components/Settings/CaptureTab';
import { useConfig } from '@/contexts/ConfigContext';
import { Tabs, TabsList, TabsTrigger, TabsContent } from '@/components/ui/tabs';

// Tabs configuration (constant)
const TABS = [
  { value: 'recording', label: 'Meetings', icon: Mic },
  { value: 'connections', label: 'Connections', icon: Plug },
  { value: 'ai-setup', label: 'AI Setup', icon: Sparkles },
  { value: 'capture', label: 'Capture', icon: ScanText },
  { value: 'transcription', label: 'Transcription', icon: DatabaseIcon },
  { value: 'general', label: 'General', icon: Settings2 }
] as const;

export default function SettingsPage() {
  const router = useRouter();
  const { transcriptModelConfig, setTranscriptModelConfig } = useConfig();

  const [activeTab, setActiveTab] = useState('recording');
  const tabRefs = useRef<(HTMLButtonElement | null)[]>([]);
  useEffect(() => {
    const target = window.location.hash === '#calendar' ? 'connections' : window.location.hash.slice(1);
    if (TABS.some(tab => tab.value === target)) setActiveTab(target);
  }, []);

  return (
    <div className="h-screen bg-gray-50 flex flex-col">
      {/* Fixed Header */}
      <div className="sticky top-0 z-10 bg-gray-50 border-b border-gray-200">
        <div className="max-w-6xl mx-auto px-8 py-6">
          <div className="flex items-center gap-4">
            <button
              onClick={() => router.back()}
              className="flex items-center gap-2 text-gray-600 hover:text-gray-900 transition-colors"
            >
              <ArrowLeft className="w-5 h-5" />
              <span>Back</span>
            </button>
            <h1 className="font-display text-3xl font-semibold">Settings</h1>
          </div>
        </div>
      </div>

      {/* Scrollable Content */}
      <div className="flex-1 overflow-y-auto">
        <div className="max-w-6xl mx-auto p-[clamp(12px,4%,32px)] pt-6">
          {/* Tabs */}
          <Tabs value={activeTab} onValueChange={setActiveTab}>
            <div className="min-w-0">
              <TabsList className="h-auto w-full flex-wrap justify-start gap-1 rounded-xl border bg-card p-1">
                {TABS.map((tab, index) => {
                  const Icon = tab.icon;
                  return (
                    <TabsTrigger
                      key={tab.value}
                      value={tab.value}
                      ref={el => { tabRefs.current[index] = el }}
                      className="flex flex-auto items-center gap-1.5 rounded-lg px-3 py-2 text-muted-foreground hover:text-foreground data-[state=active]:bg-ring/10 data-[state=active]:text-ring data-[state=active]:shadow-none motion-reduce:transition-none"
                    >
                      <Icon className="w-4 h-4" />
                      {tab.label}
                    </TabsTrigger>
                  );
                })}

              </TabsList>
            </div>

            <TabsContent value="recording" className="mt-6">
              <RecordingSettings />
            </TabsContent>
            <TabsContent value="connections" className="mt-6">
              <ConnectionsTab />
            </TabsContent>
            <TabsContent value="ai-setup" className="mt-6">
              <AISetupTab onOpenCalendar={() => {
                setActiveTab('connections');
                tabRefs.current[TABS.findIndex(tab => tab.value === 'connections')]?.focus();
              }} />
            </TabsContent>
            <TabsContent value="capture" className="mt-6">
              <CaptureTab />
            </TabsContent>
            <TabsContent value="transcription" className="mt-6">
              <TranscriptSettings
                transcriptModelConfig={transcriptModelConfig}
                setTranscriptModelConfig={setTranscriptModelConfig}
              />
            </TabsContent>
            <TabsContent value="general" className="mt-6">
              <PreferenceSettings />
            </TabsContent>
          </Tabs>
        </div>
      </div>
    </div>
  );
};
