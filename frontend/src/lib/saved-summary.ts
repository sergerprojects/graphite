import { invoke } from '@tauri-apps/api/core';
import { toast } from 'sonner';
import type { Transcript } from '@/types';
import { configService } from '@/services/configService';
import {
  detectAndCacheSummaryLanguage,
  readCachedDetectedSummaryLanguage,
  readMeetingSummaryLanguage,
} from '@/lib/summary-language-preferences';

const AUTO_SUMMARY_KEY = 'isAutoSummary';
export const DEFAULT_SUMMARY_TEMPLATE = 'standard_meeting';

export function readAutomaticSummaryPreference(): boolean | null {
  if (typeof window === 'undefined') return false;
  try {
    const value = localStorage.getItem(AUTO_SUMMARY_KEY);
    return value === null ? null : value === 'true';
  } catch {
    return false;
  }
}

export function saveAutomaticSummaryPreference(enabled: boolean) {
  localStorage.setItem(AUTO_SUMMARY_KEY, String(enabled));
}

export async function resolveSummaryLanguage(meetingId: string, transcriptTexts: string[]): Promise<string | null> {
  try {
    const perMeeting = await readMeetingSummaryLanguage(meetingId);
    if (perMeeting.language) return perMeeting.language;
  } catch (err) {
    console.warn('Failed to load meeting summary language:', err);
    toast.warning('Could not load saved summary language', {
      description: 'Using Auto for this generation.',
    });
  }

  try {
    const cachedDetected = await readCachedDetectedSummaryLanguage(meetingId);
    if (cachedDetected) return cachedDetected;
  } catch (err) {
    console.warn('Failed to load cached detected summary language:', err);
  }

  try {
    const detection = await detectAndCacheSummaryLanguage(meetingId, transcriptTexts);
    if (detection.reason === 'tie') {
      toast.warning('Bilingual transcript detected', {
        description: 'Pick a summary language manually if Auto chooses the wrong fallback.',
      });
    }
    return detection.language;
  } catch (err) {
    console.warn('Failed to detect transcript summary language:', err);
    return null;
  }
}

export async function fetchSavedSummaryTranscripts(meetingId: string): Promise<Transcript[]> {
  const firstPage = await invoke<{ transcripts: Transcript[]; total_count: number }>('api_get_meeting_transcripts', {
    meetingId, limit: 1, offset: 0,
  });
  if (firstPage.total_count <= 1) return firstPage.transcripts;
  const all = await invoke<{ transcripts: Transcript[] }>('api_get_meeting_transcripts', {
    meetingId, limit: firstPage.total_count, offset: 0,
  });
  return all.transcripts;
}

function formatTime(seconds: number | undefined, fallbackTimestamp: string): string {
  if (seconds == null || !Number.isFinite(seconds) || seconds < 0) return fallbackTimestamp;
  const total = Math.floor(seconds);
  return `[${String(Math.floor(total / 60)).padStart(2, '0')}:${String(total % 60).padStart(2, '0')}]`;
}

export function buildSummaryTranscriptPayload(transcripts: Transcript[]) {
  const visible = transcripts.filter(item => item.text.trim());
  return {
    transcriptText: visible.map(item => {
      const stamp = formatTime(item.audio_start_time, item.timestamp);
      return `${stamp} ${item.speaker ? `${item.speaker}: ` : ''}${item.text}`;
    }).join('\n'),
    transcriptTexts: visible.map(item => item.text),
  };
}

/** Merged copies have their own notes folder. Keep retries consistent with the first generation. */
export async function savedMeetingPayload(transcripts: Transcript[], folder?: string | null) {
  const payload = buildSummaryTranscriptPayload(transcripts);
  if (!folder || !/(?:^|[\\/])merged-[A-Za-z0-9_-]+$/.test(folder)) return payload;
  const notes = (await invoke<string>('read_meeting_notes', { folder })).trim();
  if (!notes) return payload;
  return {
    transcriptText: [payload.transcriptText, 'Meeting notes\n' + notes].filter(Boolean).join('\n\n'),
    transcriptTexts: payload.transcriptTexts.length ? payload.transcriptTexts : [notes],
  };
}

/** Runs once the final recording (including any continuation merge) has committed in SQLite. */
export async function queueSavedRecordingSummary(meetingId: string) {
  const preference = readAutomaticSummaryPreference();
  if (preference === false) return;

  const model = await configService.getModelConfig();
  if (preference === null) {
    // Unset preferences can only enable an already-installed on-device model.
    if (model?.provider !== 'builtin-ai' || !model.model) return;
    const ready = await invoke<boolean>('builtin_ai_is_model_ready', { modelName: model.model, refresh: true });
    if (!ready) return;
  }
  if (!model?.provider || !model.model) {
    throw new Error('Choose an AI provider in Settings → AI Setup, then open the meeting to generate a summary.');
  }

  const { transcriptText, transcriptTexts } = buildSummaryTranscriptPayload(await fetchSavedSummaryTranscripts(meetingId));
  if (!transcriptText) return;
  const summaryLanguage = await resolveSummaryLanguage(meetingId, transcriptTexts);
  if (readAutomaticSummaryPreference() === false) return;

  return invoke('api_process_transcript', {
    text: transcriptText,
    model: model.provider,
    modelName: model.model,
    meetingId,
    templateId: DEFAULT_SUMMARY_TEMPLATE,
    summaryLanguage,
    onlyIfUnstarted: true,
  });
}
