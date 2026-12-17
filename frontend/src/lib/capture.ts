import { invoke } from '@tauri-apps/api/core';

export interface CaptureStatus {
  accessibility: boolean;
  screen_recording: boolean;
  names: boolean;
  snapshots: boolean;
  own_shares: boolean;
  snapshot_cloud_text: boolean;
}

export interface MeetingImage {
  name: string;
  /** Absolute path, usable with convertFileSrc. */
  path: string;
  /** Seconds into the recording when it was taken. */
  at: number | null;
  /** Text read off the image. */
  text: string | null;
}

export const getCaptureStatus = () => invoke<CaptureStatus>('capture_status');
export const requestAccessibility = () => invoke<boolean>('capture_request_accessibility');
export const requestScreenRecording = () => invoke<boolean>('capture_request_screen');
export const setCaptureNames = (enabled: boolean) => invoke<void>('set_capture_names', { enabled });
export const setCaptureSnapshots = (enabled: boolean) => invoke<void>('set_capture_snapshots', { enabled });

export const listMeetingImages = (folder: string) =>
  invoke<MeetingImage[]>('list_meeting_images', { folder });
export const readMeetingImage = (folder: string, name: string) =>
  invoke<number[]>('read_meeting_image', { folder, name });
export const deleteMeetingImage = (folder: string, name: string) =>
  invoke<void>('delete_meeting_image', { folder, name });
export const readMeetingNotes = (folder: string) => invoke<string>('read_meeting_notes', { folder });

/** Opens the macOS privacy pane for a permission. */
export const openPrivacyPane = (pane: 'Privacy_Accessibility' | 'Privacy_ScreenCapture') =>
  invoke<void>('open_system_settings', { preferencePane: pane });

/** Copy one snapshot into Downloads; resolves to the new file's path. */
export const exportMeetingImage = (folder: string, name: string) =>
  invoke<string>('export_meeting_image', { folder, name });

/** Remove one line from a saved transcript. */
export const deleteTranscriptSegment = (meetingId: string, segmentId: string) =>
  invoke<number>('delete_transcript_segment', { meetingId, segmentId });
/** Rename a speaker for the whole saved meeting. */
export const relabelSpeaker = (meetingId: string, from: string, to: string) =>
  invoke<number>('relabel_speaker', { meetingId, from, to });

export type SnapshotStatus = 'waiting' | 'sharing' | 'off' | 'paused' | 'blocked' | 'permission' | 'own' | 'limit' | 'storage';
export const getSnapshotStatus = () => invoke<SnapshotStatus>('get_snapshot_status');
export const captureSnapshotNow = () => invoke<string>('capture_snapshot_now');

export const setSnapshotCloudText = (enabled: boolean) => invoke<void>('set_capture_snapshot_cloud_text', { enabled });
export const setCaptureOwnShares = (enabled: boolean) => invoke<void>('set_capture_own_shares', { enabled });

/** Watches the call app for a few seconds and reports who it marks as speaking. */
export const testSpeakers = () => invoke<string>('capture_speakers_test');

/** Forget the voices remembered from earlier meetings. */
export const forgetSavedVoices = () => invoke<void>('forget_saved_voices');

/** People the call app lists on screen right now. */
export const getLiveRoster = () => invoke<string[]>('capture_live_roster');
