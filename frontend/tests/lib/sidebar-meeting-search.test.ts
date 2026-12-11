import { expect, test } from 'bun:test';
import { findSidebarMeetingMatches } from '../../src/components/Sidebar/SidebarMeetingSearch';

test('the compact meeting search keeps title hits and transcript snippets, newest first', () => {
  const meetings = [
    { id: 'one', title: 'Design review', createdAt: '2026-12-08' },
    { id: 'two', title: 'Weekly planning', createdAt: '2026-12-10' },
    { id: 'three', title: 'Sales update', createdAt: '2026-12-09' },
  ];
  const transcriptResults = [
    { id: 'two', title: 'Weekly planning', matchContext: 'Design review stays on Friday.', timestamp: '00:17' },
    { id: 'removed', title: 'Removed meeting', matchContext: 'design', timestamp: '00:03' },
  ];

  expect(findSidebarMeetingMatches(meetings, '  DESIGN ', transcriptResults)).toEqual([
    { ...meetings[1], snippet: 'Design review stays on Friday.' },
    { ...meetings[0], snippet: undefined },
  ]);
  expect(findSidebarMeetingMatches(meetings, ' ', transcriptResults)).toEqual([]);
});
