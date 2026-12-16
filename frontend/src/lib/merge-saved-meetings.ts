import { invoke } from '@tauri-apps/api/core';
import { toast } from 'sonner';
import { configService } from '@/services/configService';
import { meetingAiLabel } from './ai-provider';
import {
  savedMeetingPayload, DEFAULT_SUMMARY_TEMPLATE,
  fetchSavedSummaryTranscripts, resolveSummaryLanguage,
} from './saved-summary';

/** Explicit user request, independent of automatic summaries on recording stop. */
export async function mergeSavedMeetings(meetingIds: string[], title: string, providerLabel: string): Promise<string> {
  if (meetingIds.length < 2 || new Set(meetingIds).size !== meetingIds.length || !title.trim()) {
    throw new Error('Choose distinct meetings and a title.');
  }
  const meetingId = await invoke<string>('meetings_merge_copy', { meetingIds, title: title.trim() });
  // The copy is committed. Always navigate to it, even if generation is unavailable.
  try {
    const model = await configService.getModelConfig();
    if (!model?.model || meetingAiLabel(model) !== providerLabel) {
      throw new Error('Check AI Setup before generating a summary.');
    }
    const metadata = await invoke<{ folder_path?: string }>('api_get_meeting_metadata', { meetingId });
    if (!metadata.folder_path) throw new Error('Merged notes folder unavailable.');
    const { transcriptText: text, transcriptTexts } = await savedMeetingPayload(
      await fetchSavedSummaryTranscripts(meetingId), metadata.folder_path,
    );
    if (!text) throw new Error('No transcript or notes found.');
    const summaryLanguage = await resolveSummaryLanguage(meetingId, transcriptTexts);
    await invoke('api_process_transcript', {
      text, meetingId, model: model.provider, modelName: model.model,
      templateId: DEFAULT_SUMMARY_TEMPLATE, summaryLanguage, onlyIfUnstarted: true,
    });
  } catch (error) {
    toast.warning('Merged note saved. Summary couldn’t start.', {
      description: error instanceof Error ? error.message : 'Open the merged note to retry the summary.',
    });
  }
  return meetingId;
}
