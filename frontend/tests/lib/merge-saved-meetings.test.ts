import { expect, mock, test, beforeEach } from 'bun:test';

let fail = false;
const warning = mock();
const invoke = mock(async (command: string, args: Record<string, unknown>) => {
  if (command === 'meetings_merge_copy') return 'copy';
  if (command === 'api_get_meeting_metadata') return {folder_path:'merged-fictional'};
  if (command === 'read_meeting_notes') return 'First note\n\nSecond note';
  if (command === 'api_get_meeting_transcripts') {
    const transcripts = [{speaker:'Ana', text:'First part',audio_start_time:0},
      {speaker:'Sam',text:'Second part',audio_start_time:101}];
    return {total_count:2,transcripts:transcripts.slice(0, Number(args.limit))};
  }
  if (command === 'api_process_transcript' && !fail) return {process_id:'job'};
  throw new Error(command);
});
mock.module('@tauri-apps/api/core',()=>({invoke}));
mock.module('sonner',()=>({toast:{warning}}));
mock.module('../../src/services/configService',()=>({configService:{getModelConfig:async()=>({provider:'builtin-ai',model:'fixture'})}}));
mock.module('../../src/lib/summary-language-preferences',()=>({
  readMeetingSummaryLanguage:async()=>({language:'en'}),
  readCachedDetectedSummaryLanguage:mock(),detectAndCacheSummaryLanguage:mock(),
}));
const {mergeSavedMeetings}=await import('../../src/lib/merge-saved-meetings');
beforeEach(()=>{invoke.mockClear();warning.mockClear();fail=false;});
test('one summary for the complete merged note, independent of auto-summary',async()=>{
  expect(await mergeSavedMeetings(['a','b'],' Review ','On this device')).toBe('copy');
  expect(invoke.mock.calls[0]).toEqual(['meetings_merge_copy',{meetingIds:['a','b'],title:'Review'}]);
  expect(invoke.mock.calls.filter(([name])=>name==='api_process_transcript')).toEqual([
    ['api_process_transcript',expect.objectContaining({meetingId:'copy',onlyIfUnstarted:true,
      text:'[00:00] Ana: First part\n[01:41] Sam: Second part\n\nMeeting notes\nFirst note\n\nSecond note'})]
  ]);
});
test('summary failure returns the committed copy without merging twice',async()=>{
  fail=true;
  expect(await mergeSavedMeetings(['a','b'],'Review','On this device')).toBe('copy');
  expect(warning).toHaveBeenCalledTimes(1);
  expect(invoke.mock.calls.filter(([name])=>name==='meetings_merge_copy')).toHaveLength(1);
});
test('provider change prevents sending the transcript',async()=>{
  expect(await mergeSavedMeetings(['a','b'],'Review','Claude')).toBe('copy');
  expect(invoke).toHaveBeenCalledTimes(1);
  expect(warning).toHaveBeenCalledTimes(1);
});
