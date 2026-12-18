'use client';

import type { ReactNode } from 'react';
import { MeetingViewToggle } from '@/components/MeetingViewToggle';

export type MeetingDetailsTab = 'transcript' | 'notes';

interface MeetingDetailsViewProps {
  transcript: ReactNode;
  summary: ReactNode;
  activeTab: MeetingDetailsTab;
  onTabChange: (tab: MeetingDetailsTab) => void;
  transcriptActions: ReactNode;
  notesActions: ReactNode;
}

export function MeetingDetailsView({
  transcript,
  summary,
  activeTab,
  onTabChange,
  transcriptActions,
  notesActions,
}: MeetingDetailsViewProps) {
  const transcriptOpen = activeTab === 'transcript';
  return (
    <div className="flex flex-1 min-h-0 min-w-0 flex-col @container">
      <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b px-4 py-2">
        <MeetingViewToggle value={activeTab} onChange={onTabChange} />
        <div className="min-w-0 max-w-full">
          {transcriptOpen ? transcriptActions : notesActions}
        </div>
      </div>
      {/* Both panes stay mounted and sized so editor state and scroll measurements survive switches. */}
      <div className="relative min-h-0 flex-1">
        <section aria-label="Transcript" aria-hidden={!transcriptOpen}
          className={`absolute inset-0 overflow-hidden ${transcriptOpen ? '' : 'invisible pointer-events-none'}`}>
          {transcript}
        </section>
        <section aria-label="My notes and summary" aria-hidden={transcriptOpen}
          className={`absolute inset-0 overflow-hidden ${transcriptOpen ? 'invisible pointer-events-none' : ''}`}>
          {summary}
        </section>
      </div>
    </div>
  );
}
