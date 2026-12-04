import type { ChatProvider } from './chat';

const PROVIDER_PREFERENCE = 'graphite.meetingChatProvider';

export function loadMeetingChatProvider(): ChatProvider {
  try {
    return window.localStorage.getItem(PROVIDER_PREFERENCE) === 'chatgpt' ? 'chatgpt' : 'claude';
  } catch {
    return 'claude';
  }
}

export function saveMeetingChatProvider(provider: ChatProvider): boolean {
  try {
    window.localStorage.setItem(PROVIDER_PREFERENCE, provider);
    return true;
  } catch {
    return false;
  }
}
