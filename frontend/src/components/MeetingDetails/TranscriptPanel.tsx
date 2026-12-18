"use client";

import { Transcript, TranscriptSegmentData } from '@/types';
import { VirtualizedTranscriptView } from '@/components/VirtualizedTranscriptView';
import { useMemo } from 'react';
import { toast } from 'sonner';
import { deleteTranscriptSegment, relabelSpeaker } from '@/lib/capture';

import type { SnapshotJump } from '@/lib/snapshot-jump';

interface TranscriptPanelProps {
  snapshotJump?: SnapshotJump;
  transcripts: Transcript[];
  isRecording: boolean;
  disableAutoScroll?: boolean;

  // Optional pagination props (when using virtualization)
  usePagination?: boolean;
  segments?: TranscriptSegmentData[];
  hasMore?: boolean;
  isLoadingMore?: boolean;
  totalCount?: number;
  loadedCount?: number;
  onLoadMore?: () => void;

  // Retranscription props
  meetingId?: string;
  onRefetchTranscripts?: () => Promise<void>;
}

export function TranscriptPanel({
  snapshotJump,
  transcripts,
  isRecording,
  disableAutoScroll = false,
  usePagination = false,
  segments,
  hasMore,
  isLoadingMore,
  totalCount,
  loadedCount,
  onLoadMore,
  meetingId,
  onRefetchTranscripts,
}: TranscriptPanelProps) {
  // Convert transcripts to segments if pagination is not used but we want virtualization
  const convertedSegments = useMemo(() => {
    if (usePagination && segments) {
      return segments;
    }
    // Convert transcripts to segments for virtualization
    return transcripts.map(t => ({
      id: t.id,
      timestamp: t.audio_start_time ?? 0,
      endTime: t.audio_end_time,
      text: t.text,
      confidence: t.confidence,
      speaker: t.speaker,
    }));
  }, [transcripts, usePagination, segments]);

  return (
    <div className="flex h-full min-w-0 w-full bg-white flex-col relative @container">
      {/* Transcript content - use virtualized view for better performance */}
      <div className="flex-1 overflow-hidden pb-4">
        <VirtualizedTranscriptView
          snapshotJump={snapshotJump}
          groupSpeakerRows
          segments={convertedSegments}
          isRecording={isRecording}
          isPaused={false}
          isProcessing={false}
          isStopping={false}
          enableStreaming={false}
          showConfidence={true}
          disableAutoScroll={disableAutoScroll}
          hasMore={hasMore}
          isLoadingMore={isLoadingMore}
          totalCount={totalCount}
          loadedCount={loadedCount}
          onLoadMore={onLoadMore}
          onDeleteSegment={meetingId && onRefetchTranscripts ? async (id) => {
            try {
              await deleteTranscriptSegment(meetingId, id);
              await onRefetchTranscripts();
            } catch (e) {
              toast.error(`Could not delete the line: ${e}`);
            }
          } : undefined}
          onRenameSpeaker={meetingId && onRefetchTranscripts ? async (from, to) => {
            try {
              await relabelSpeaker(meetingId, from, to);
              await onRefetchTranscripts();
            } catch (e) {
              toast.error(`Could not rename the speaker: ${e}`);
            }
          } : undefined}
        />
      </div>
    </div>
  );
}
