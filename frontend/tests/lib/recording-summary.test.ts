import { afterAll, afterEach, beforeEach, expect, mock, test } from 'bun:test';

const originalPreferences = { ...await import('../../src/lib/summary-language-preferences') };
const originalWindow = Object.getOwnPropertyDescriptor(globalThis, 'window');
const originalLocalStorage = Object.getOwnPropertyDescriptor(globalThis, 'localStorage');

let provider = 'builtin-ai';
let modelReady = true;
const invoke = mock(async (command: string, args?: Record<string, unknown>): Promise<unknown> => {
  if (command === 'api_get_meeting_transcripts') {
    const transcripts = [
      { id: 'one', text: 'I will send the draft.', speaker: 'Fictional Speaker', timestamp: '12:30:01', audio_start_time: 18 },
      { id: 'two', text: 'I will review it.', speaker: 'You', timestamp: '12:30:02' },
    ];
    return { transcripts: args?.limit === 1 ? transcripts.slice(0, 1) : transcripts, total_count: 2 };
  }
  if (command === 'api_get_model_config') return { provider, model: 'fictional-model' };
  if (command === 'builtin_ai_is_model_ready') return modelReady;
  if (command === 'api_process_transcript') return { process_id: 'queued' };
  throw new Error(`Unexpected command ${command}`);
});
mock.module('../../src/lib/summary-language-preferences', () => ({
  ...originalPreferences,
  readMeetingSummaryLanguage: async () => ({ language: 'es' }),
}));
const { queueSavedRecordingSummary, saveAutomaticSummaryPreference } = await import('../../src/lib/saved-summary');

afterAll(() => {
  mock.module('../../src/lib/summary-language-preferences', () => originalPreferences);
});

beforeEach(() => {
  invoke.mockClear();
  provider = 'builtin-ai';
  modelReady = true;
  const values = new Map<string, string>();
  Object.defineProperty(globalThis, 'window', { value: { __TAURI_INTERNALS__: { invoke } }, configurable: true });
  Object.defineProperty(globalThis, 'localStorage', { configurable: true, value: {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => { values.set(key, value); },
  } });
});

afterEach(() => {
  if (originalWindow) Object.defineProperty(globalThis, 'window', originalWindow);
  else Reflect.deleteProperty(globalThis, 'window');
  if (originalLocalStorage) Object.defineProperty(globalThis, 'localStorage', originalLocalStorage);
  else Reflect.deleteProperty(globalThis, 'localStorage');
});

test('an enabled recording save queues one background request using the final saved transcript and selected provider', async () => {
  saveAutomaticSummaryPreference(true);
  expect(await queueSavedRecordingSummary('fictional-saved-meeting')).toEqual({ process_id: 'queued' });
  expect(invoke.mock.calls.filter(call => call[0] === 'api_process_transcript')).toEqual([
    ['api_process_transcript', {
      meetingId: 'fictional-saved-meeting', model: 'builtin-ai', modelName: 'fictional-model',
      text: '[00:18] Fictional Speaker: I will send the draft.\n12:30:02 You: I will review it.',
      templateId: 'standard_meeting', summaryLanguage: 'es', onlyIfUnstarted: true,
    }],
  ]);
});

test('automatic summary opt-out does no reads and never queues a meeting', async () => {
  saveAutomaticSummaryPreference(false);
  await queueSavedRecordingSummary('fictional-private-meeting');
  expect(invoke).not.toHaveBeenCalled();
});


test('unset preference automatically queues only a ready on-device model', async () => {
  await queueSavedRecordingSummary('fictional-saved-meeting');
  expect(invoke.mock.calls.map(([command]) => command)).toContain('builtin_ai_is_model_ready');
  expect(invoke.mock.calls.map(([command]) => command)).toContain('api_process_transcript');
});

test('unset preference never sends to an account or starts a model download', async () => {
  provider = 'claude-code';
  await queueSavedRecordingSummary('fictional-saved-meeting');
  expect(invoke.mock.calls.map(([command]) => command)).toEqual(['api_get_model_config']);
  invoke.mockClear();
  provider = 'builtin-ai';
  modelReady = false;
  await queueSavedRecordingSummary('fictional-saved-meeting');
  expect(invoke.mock.calls.map(([command]) => command)).toEqual(['api_get_model_config', 'builtin_ai_is_model_ready']);
});
