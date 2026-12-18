"use client";
import type { SnapshotJump } from '@/lib/snapshot-jump';
import { useState, useEffect, useRef } from 'react';
import { motion } from 'framer-motion';
import { MeetingSummary, SummaryProcessResponse } from '@/types';
import { useSidebar } from '@/components/Sidebar/SidebarProvider';
import Analytics from '@/lib/analytics';
import { invoke } from '@tauri-apps/api/core';
import { toast } from 'sonner';
import { MeetingChat } from '@/components/MeetingDetails/MeetingChat';
import { TranscriptButtonGroup } from '@/components/MeetingDetails/TranscriptButtonGroup';
import { TranscriptPanel } from '@/components/MeetingDetails/TranscriptPanel';
import { SavedCalendarLink } from '@/components/Calendar/CalendarLink';
import { SummaryPanel } from '@/components/MeetingDetails/SummaryPanel';
import { MeetingDetailsView, type MeetingDetailsTab } from '@/components/MeetingDetails/MeetingDetailsView';

// Custom hooks
import { useMeetingData } from '@/hooks/meeting-details/useMeetingData';
import { useSummaryGeneration } from '@/hooks/meeting-details/useSummaryGeneration';
import { useTemplates } from '@/hooks/meeting-details/useTemplates';
import { useCopyOperations } from '@/hooks/meeting-details/useCopyOperations';
import { useMeetingOperations } from '@/hooks/meeting-details/useMeetingOperations';
import { useConfig } from '@/contexts/ConfigContext';
import { parseSummaryContent } from '@/lib/summary-content';

export default function PageContent({
  meeting,
  summaryData,
  initialSummary,
  onMeetingUpdated,
  onRefetchTranscripts,
  // Pagination props for efficient transcript loading
  segments,
  hasMore,
  isLoadingMore,
  totalCount,
  loadedCount,
  onLoadMore,
}: {
  meeting: any;
  summaryData: MeetingSummary | null;
  initialSummary: SummaryProcessResponse | null;
  onMeetingUpdated?: () => Promise<void>;
  onRefetchTranscripts?: () => Promise<void>;
  // Pagination props
  segments?: any[];
  hasMore?: boolean;
  isLoadingMore?: boolean;
  totalCount?: number;
  loadedCount?: number;
  onLoadMore?: () => void;
}) {
  console.log('📄 PAGE CONTENT: Initializing with data:', {
    meetingId: meeting.id,
    summaryDataKeys: summaryData ? Object.keys(summaryData) : null,
    transcriptsCount: meeting.transcripts?.length
  });

  // State
  const [customPrompt, setCustomPrompt] = useState<string>('');
  const isRecording = false;
  const [snapshotJump, setSnapshotJump] = useState<SnapshotJump & { meetingId: string }>();
  const [activeTab, setActiveTab] = useState<MeetingDetailsTab>('transcript');

  // Ref to store the modal open function from SummaryGeneratorButtonGroup
  const openModelSettingsRef = useRef<(() => void) | null>(null);
  const autoSwitchedSummaryMeetingIdsRef = useRef(new Set<string>());
  const manuallySelectedTabMeetingIdsRef = useRef(new Set<string>());

  // Sidebar context
  const { serverAddress } = useSidebar();

  // Get model config from ConfigContext
  const { modelConfig, isModelConfigLoading } = useConfig();

  // Custom hooks
  const meetingData = useMeetingData({ meeting, summaryData, onMeetingUpdated });
  const templates = useTemplates();

  // Callback to register the modal open function
  const handleRegisterModalOpen = (openFn: () => void) => {
    console.log('📝 Registering modal open function in PageContent');
    openModelSettingsRef.current = openFn;
  };

  // Callback to trigger modal open (called from error handler)
  const handleOpenModelSettings = () => {
    console.log('🔔 Opening model settings from PageContent');
    if (openModelSettingsRef.current) {
      openModelSettingsRef.current();
    } else {
      console.warn('⚠️ Modal open function not yet registered');
    }
  };

  // After a word fix or an undo the database changed behind the editor: read it all again.
  const reloadMeeting = async () => {
    const existing = await invoke<SummaryProcessResponse>('api_get_summary', { meetingId: meeting.id });
    meetingData.setAiSummary(parseSummaryContent(existing.data));
    await onRefetchTranscripts?.();
    await onMeetingUpdated?.();
  };

  const summaryGeneration = useSummaryGeneration({
    initialSummary,
    meeting,
    transcripts: meetingData.transcripts,
    modelConfig: modelConfig,
    isModelConfigLoading,
    selectedTemplate: templates.selectedTemplate,
    onMeetingUpdated,
    updateMeetingTitle: meetingData.updateMeetingTitle,
    setAiSummary: meetingData.setAiSummary,
    onOpenModelSettings: handleOpenModelSettings,
  });

  const copyOperations = useCopyOperations({
    meeting,
    transcripts: meetingData.transcripts,
    meetingTitle: meetingData.meetingTitle,
    aiSummary: meetingData.aiSummary,
    blockNoteSummaryRef: meetingData.blockNoteSummaryRef,
  });

  const meetingOperations = useMeetingOperations({
    meeting,
  });

  // Track page view
  useEffect(() => {
    Analytics.trackPageView('meeting_details');
  }, []);

  useEffect(() => {
    if (
      (meetingData.aiSummary || summaryGeneration.summaryStatus === 'completed')
      && !autoSwitchedSummaryMeetingIdsRef.current.has(meeting.id)
      && !manuallySelectedTabMeetingIdsRef.current.has(meeting.id)
    ) {
      autoSwitchedSummaryMeetingIdsRef.current.add(meeting.id);
      setActiveTab('notes');
    }
  }, [meeting.id, meetingData.aiSummary, summaryGeneration.summaryStatus]);

  return (
    <motion.div
      initial={{ opacity: 0, y: 20 }}
      animate={{ opacity: 1, y: 0 }}
      transition={{ duration: 0.3, ease: 'easeOut' }}
      className="flex flex-col h-screen min-w-0 bg-gray-50"
    >
      <div className="mx-auto flex min-h-0 w-full max-w-[1000px] flex-1 flex-col bg-white sm:px-4">
        <header className="flex shrink-0 flex-wrap items-center gap-x-3 px-4 pt-5 pb-1">
          <h1 className="min-w-0 flex-1 truncate font-serif text-2xl font-semibold" title={meetingData.meetingTitle}>
            {meetingData.meetingTitle}
          </h1>
          <SavedCalendarLink key={meeting.id} meetingId={meeting.id} onLinked={title => {
            meetingData.updateMeetingTitle(title);
            toast.success('Linked to calendar event');
          }} />
        </header>
        <MeetingDetailsView
          activeTab={activeTab}
          onTabChange={(tab) => {
            manuallySelectedTabMeetingIdsRef.current.add(meeting.id);
            setActiveTab(tab);
          }}
          transcriptActions={
            <TranscriptButtonGroup
              transcriptCount={totalCount ?? segments?.length ?? meetingData.transcripts.length}
              onCopyTranscript={copyOperations.handleCopyTranscript}
              onOpenMeetingFolder={meetingOperations.handleOpenMeetingFolder}
              meetingId={meeting.id}
              meetingFolderPath={meeting.folder_path}
              onRefetchTranscripts={onRefetchTranscripts}
            />
          }
          notesActions={(totalCount ?? meetingData.transcripts.length) > 0 && (
            <details className="relative text-sm">
              <summary className="cursor-pointer text-muted-foreground">Summary instructions{customPrompt.trim() ? ' •' : ''}</summary>
              <textarea aria-label="Summary instructions"
                placeholder="Add context for the next summary…"
                className="block mt-2 h-20 w-80 max-w-full resize-none rounded-lg border bg-white p-2 shadow-lg"
                value={customPrompt} onChange={e => setCustomPrompt(e.target.value)} />
            </details>
          )}
          transcript={
            <TranscriptPanel
              snapshotJump={snapshotJump?.meetingId === meeting.id ? snapshotJump : undefined}
              transcripts={meetingData.transcripts}
              isRecording={isRecording}
              disableAutoScroll={true}
              usePagination={true}
              segments={segments}
              hasMore={hasMore}
              isLoadingMore={isLoadingMore}
              totalCount={totalCount}
              loadedCount={loadedCount}
              onLoadMore={onLoadMore}
              meetingId={meeting.id}
              onRefetchTranscripts={onRefetchTranscripts}
            />
          }
          summary={
            <SummaryPanel
              onSnapshotJump={at => {
                manuallySelectedTabMeetingIdsRef.current.add(meeting.id);
                setActiveTab('transcript');
                setSnapshotJump({ at, meetingId: meeting.id, done: () => setSnapshotJump(undefined) });
              }}
              meeting={meeting}
              meetingTitle={meetingData.meetingTitle}
              summaryRef={meetingData.blockNoteSummaryRef}
              isSaving={meetingData.isSaving}
              isSummaryDirty={meetingData.isSummaryDirty}
              onSaveAll={meetingData.saveAllChanges}
              onCopySummary={copyOperations.handleCopySummary}
              aiSummary={meetingData.aiSummary}
              summaryStatus={summaryGeneration.summaryStatus}
              transcripts={meetingData.transcripts}
              modelConfig={modelConfig}
              onGenerateSummary={summaryGeneration.handleGenerateSummary}
              onStopGeneration={summaryGeneration.handleStopGeneration}
              customPrompt={customPrompt}
              onSaveSummary={meetingData.handleSaveSummary}
              onSummaryChange={meetingData.handleSummaryChange}
              onDirtyChange={meetingData.setIsSummaryDirty}
              summaryError={summaryGeneration.summaryError}
              onRegenerateSummary={summaryGeneration.handleRegenerateSummary}
              onReloadMeeting={reloadMeeting}
              getSummaryStatusMessage={summaryGeneration.getSummaryStatusMessage}
              availableTemplates={templates.availableTemplates}
              selectedTemplate={templates.selectedTemplate}
              onTemplateSelect={templates.handleTemplateSelection}
              isModelConfigLoading={isModelConfigLoading}
              onOpenModelSettings={handleRegisterModalOpen}
            />
          }
        />
        {(segments?.length || meetingData.transcripts.length) > 0 && (
          <div className="relative flex shrink-0 border-t border-gray-200 px-3 py-2">
            <MeetingChat meetingId={meeting.id} title={meetingData.meetingTitle} folder={meeting.folder_path} />
          </div>
        )}
      </div>
    </motion.div>
  );
}
