import { test, expect, mock } from 'bun:test';
import { create, act, type ReactTestRenderer } from 'react-test-renderer';
import type { CalendarEvent } from '../../src/lib/calendar';

const start = mock(async () => {});
const join = mock(async () => {});
const now = new Date(2026, 2, 8, 13, 0);
function event(id: string, offset: number, base = now) {
  return {id, summary:id, start:new Date(+base+offset*60000).toISOString(),
    end:new Date(+base+(offset+30)*60000).toISOString(), attendees:[], video_url:'https://example.org/call'} as unknown as CalendarEvent;
}
const current = event('Team',-8,new Date());
mock.module('next/navigation', () => ({useRouter:()=>({push:mock()}),usePathname:()=>'/'}));
mock.module('../../src/contexts/RecordingStateContext',()=>({useRecordingState:()=>({isRecording:false})}));
mock.module('../../src/lib/calendar',()=>({
  addCalendarInvite:mock(), getCalendarWeek:async()=>({enabled:true,events:[current]}),
  getHomeMeetings:async()=>[], startRecordingForEvent:start, refreshCalendar:mock(),
}));
mock.module('../../src/lib/chat',()=>({openExternal:join}));
mock.module('../../src/components/Home/HomeAsk',()=>({HomeAsk:()=>null}));
const {HomeView,agendaGroups}=await import('../../src/components/Home/HomeView');

test('only finished meetings collapse, overlapping events remain actionable',()=>{
  const {days,earlier}=agendaGroups([event('B',0),event('old',-30),event('C',1440),event('A',-15)],now);
  expect(earlier.map(e=>e.id)).toEqual(['old']);
  expect(days.map(d=>d.label)).toEqual(['Today','Tomorrow']);
  expect(days[0].events.map(e=>e.id)).toEqual(['A','B']);
});
test('Join opens the link without starting transcription and Start now uses the selected event',async()=>{
  let view!: ReactTestRenderer;
  await act(async()=>{view=create(<HomeView />);});
  await act(async()=>view.root.findByProps({'aria-label':'Join Team'}).props.onClick());
  expect(join).toHaveBeenCalledWith(current.video_url);
  expect(start).not.toHaveBeenCalled();
  await act(async()=>view.root.findByProps({'aria-label':'Start now · Team'}).props.onClick());
  expect(start).toHaveBeenCalledWith(current,'/',expect.any(Function));
  await act(async()=>view.unmount());
});
