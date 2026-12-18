import { invoke } from '@tauri-apps/api/core';

export type ChatProvider = 'claude' | 'chatgpt';
export type MeetingAiProvider = 'local' | ChatProvider;
export type ChatProviderStatus = 'ready' | 'signed_out' | 'missing' | 'unavailable';
export interface ChatTurn {
  role: 'user' | 'assistant';
  text: string;
}

/** Ask the selected provider about the meeting, live or finished. */
export async function askMeeting(args: {
  question: string;
  transcript: string;
  notes: string;
  title: string;
  attendees: string[];
  history: ChatTurn[];
  /** Guard: native rejects a request if the saved provider changed before sending. */
  provider: MeetingAiProvider;
  /** True once the meeting is over: answers look back at the whole call. */
  finished?: boolean;
  snapshotFolder?: string | null;
}): Promise<string> {
  return invoke<string>('meeting_chat', args);
}

export function chatProviderStatus(provider: MeetingAiProvider): Promise<ChatProviderStatus> {
  return invoke<ChatProviderStatus>('chat_provider_status', { provider });
}

export function signInChatProvider(provider: ChatProvider): Promise<void> {
  return invoke<void>('chat_provider_sign_in', { provider });
}

export async function openExternal(url: string): Promise<void> {
  try {
    await invoke('open_external', { url });
  } catch {
    // ignore: only https links are opened
  }
}

export function verifyChatProvider(provider: ChatProvider): Promise<void> {
  return invoke<void>('chat_provider_verify', { provider });
}
