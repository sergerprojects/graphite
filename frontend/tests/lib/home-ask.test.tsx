import { test, expect, mock, beforeEach, afterEach } from 'bun:test';
import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import type { CalendarEvent } from '../../src/lib/calendar';
let provider = 'local';
const push = mock(() => {});
mock.module('next/navigation', () => ({ useRouter: () => ({ push }) }));
mock.module('../../src/hooks/useMeetingAi', () => ({ useMeetingAi: () => ({
  provider, label: provider, loading: false, connection: { status: 'ready' },
}) }));
let updates: {id: string; name: string; prompt: string}[] = [];
mock.module('../../src/lib/live-content', () => ({ useLiveContent: () => ({ recipes: updates }) }));
const { HomeAsk, bounds } = await import('../../src/components/Home/HomeAsk');
const event = {summary:'Orchid review',start:new Date(Date.now()+3600000).toISOString(),attendees:[{name:'Pat'}]} as CalendarEvent;
const source = { id:'a', title:'Orchid', date:'2026-12-11', excerpt:'Private fictional excerpt' };
let empty = false;
const invoke = mock(async (command:string, args:any): Promise<unknown> => {
  if(command === 'folders_list') return [{id:'f',name:'Trees'}];
  if(command === 'home_sources') return { searched:2, sources: empty ? [] : [source] };
  if(command === 'home_answer') return 'Draft summary [1]';
  throw new Error(command);
});
let renderer:ReactTestRenderer;
let saved = '';
const win = Object.getOwnPropertyDescriptor(globalThis,'window');
const storage = Object.getOwnPropertyDescriptor(globalThis,'localStorage');
const click = async (text:string) => {
  const b=renderer.root.findAllByType('button').find(n=> n.props['aria-label']===text || n.children.join('').includes(text));
  expect(b).toBeDefined();
  await act(async()=>{await b!.props.onClick();});
};
beforeEach(async()=>{
  updates=[]; saved=''; provider='local'; empty=false; invoke.mockClear();
  Object.defineProperty(globalThis,'window',{configurable:true,value:Object.assign(new EventTarget(),{__TAURI_INTERNALS__:{invoke}})});
  Object.defineProperty(globalThis,'localStorage',{configurable:true,value:{getItem:()=>saved||null,setItem:(_:string,s:string)=>{saved=s;}}});
  await act(async()=>{renderer=create(<HomeAsk events={[event]} />);});
  expect(invoke).not.toHaveBeenCalled();
});
afterEach(async()=>{
  await act(async()=>renderer.unmount());
  if(win) Object.defineProperty(globalThis,'window',win); else Reflect.deleteProperty(globalThis,'window');
  if(storage) Object.defineProperty(globalThis,'localStorage',storage); else Reflect.deleteProperty(globalThis,'localStorage');
});
test('week starts at local Monday and excludes future meetings',()=>{
  const now=new Date(2026,11,20,15);
  expect(bounds('week',now)).toEqual({since:new Date(2026,11,14).toISOString(),until:now.toISOString()});
  expect(bounds('all',now).since).toBeNull();
});
test('folder scope, traceable sources, follow-up drafts, history without answers or excerpts',async()=>{
  await click('Ask across');
  await act(async()=>renderer.root.findByProps({'aria-label':'Folder'}).props.onChange({target:{value:'f'}}));
  await click('Summarize folder');
  expect(invoke.mock.calls.at(-2)?.[1].folder).toBe('f');
  expect(invoke.mock.calls.at(-1)?.[1].provider).toBe('local');
  await click('Draft email');
  expect(invoke.mock.calls.at(-1)?.[1].history[1].text).toBe('Draft summary [1]');
  await click('Draft Slack');
  expect(invoke.mock.calls.every(([c])=>['folders_list','home_sources','home_answer'].includes(c))).toBe(true);
  expect(saved).not.toContain(source.excerpt);
  expect(saved).not.toContain('Draft summary');
  await click('Recent questions'); await click('Clear history');
  expect(saved).toBe('[]');
  await click('Orchid');
  expect(push).toHaveBeenCalledWith('/meeting-details?id=a');
});
test.each(['claude','chatgpt'])('review before sending to %s, cancel sends nothing',async p=>{
  provider=p;
  await click('Ask across'); await click('Prep next meeting');
  expect(invoke.mock.calls.at(-1)?.[1].query).toContain('Orchid review Pat');
  await click('Cancel');
  expect(invoke.mock.calls.some(([c])=>c==='home_answer')).toBe(false);
  await click('This week');
  await click('Send to '+p);
  expect(invoke.mock.calls.at(-1)?.[1].provider).toBe(p);
});
test('empty scope never calls model',async()=>{
  empty=true;
  await click('Ask across'); await click('This week');
  expect(renderer.root.findByProps({role:'alert'}).children.join('')).toContain('No saved meeting');
  expect(invoke.mock.calls.at(-1)?.[0]).toBe('home_sources');
});

test('collapse and reopen keeps the answer and draft without another model request',async()=>{
  await click('Ask across'); await click('This week');
  await act(async()=>renderer.root.findByType('input').props.onChange({target:{value:'What changed?'}}));
  await click('Close Ask'); await click('Resume draft');
  expect(renderer.root.findByType('input').props.value).toBe('What changed?');
  expect(renderer.root.findAllByType('article')).toHaveLength(1);
  expect(invoke.mock.calls.filter(([c])=>c==='home_answer')).toHaveLength(1);
});

const { RecipeLibrary } = await import('../../src/components/Home/RecipeLibrary');
const { splitEmail } = await import('../../src/components/Home/EmailComposer');

test('a personal email recipe respects folder and time filters and opens an editable draft only after review',async()=>{
  provider='claude';
  await click('Ask across');
  await act(async()=>renderer.root.findByProps({'aria-label':'Folder'}).props.onChange({target:{value:'f'}}));
  await act(async()=>renderer.root.findByProps({'aria-label':'Date range'}).props.onChange({target:{value:'seven'}}));
  const recipe = {id:'mine-orchid',name:'Orchid recap',prompt:'Write a recap for Pat',output:'email'};
  await act(async()=>renderer.root.findByType(RecipeLibrary).props.onRun(recipe));
  expect(invoke.mock.calls.at(-1)?.[0]).toBe('home_sources');
  const scope = invoke.mock.calls.at(-1)?.[1];
  expect(scope.folder).toBe('f');
  expect(scope.since).toEqual(bounds('seven',new Date(scope.until)).since);
  expect(renderer.root.findAllByType('textarea')).toHaveLength(0);
  invoke.mockImplementationOnce(async()=> 'Subject: Orchid update\n\nHi Pat,\nHere are the next steps.');
  await click('Send to claude');
  expect(invoke.mock.calls.at(-1)?.[1].question).toContain('Begin with Subject:');
  const field = (name:string) => renderer.root.findByProps({'aria-label':name});
  expect(field('To').props.value).toBe('');
  expect(field('Email body').props.value).toContain('Hi Pat');
  await act(async()=>field('Email body').props.onChange({target:{value:'Revised draft'}}));
  await click('Close Ask'); await click('Continue chat');
  expect(field('Email body').props.value).toBe('Revised draft');
  invoke.mockImplementationOnce(async()=>({attendees:[
    {email:'user@example.org',is_self:true},{email:'declined@example.org',response_status:'declined'},
    {email:'pat@example.org'},{email:'Pat@example.org'}]}));
  await click('Choose from meeting invitees');
  expect(field('To').props.value).toBe('');
  expect(JSON.stringify(renderer.toJSON())).not.toContain('declined@example.org');
  await click('pat@example.org');
  expect(field('To').props.value).toBe('pat@example.org');
  expect(invoke.mock.calls.some(([c])=>c==='open_email_draft')).toBe(false);
  invoke.mockImplementationOnce(async()=>{throw 'Copy the message instead.';});
  await click('Open in Mail');
  expect(invoke.mock.calls.at(-1)).toEqual(['open_email_draft',{to:'pat@example.org',cc:'',bcc:'',subject:'Orchid update',body:'Revised draft'}]);
  expect(field('Email body').props.value).toBe('Revised draft');
  expect(saved).not.toContain('Revised draft');
  expect(saved).not.toContain('pat@example.org');
  await click('Discard draft'); await click('Discard edits');
  expect(renderer.root.findAllByType('textarea')).toHaveLength(0);
});
test('plain text and markdown email subjects do not populate address headers',()=>{
  expect(splitEmail('**Subject:** Project news\r\n\r\nHi!')).toMatchObject({subject:'Project news',body:'Hi!'});
  expect(splitEmail('To: stranger@example.org\nBody')).toMatchObject({to:'',body:'To: stranger@example.org\nBody'});
});
test('a recipe that changes scope leaves old answers out of the new request',async()=>{
  await click('Ask across');
  await click('Summarize recent meetings');
  await act(async()=>renderer.root.findByType(RecipeLibrary).props.onRun({action:'todos',prompt:'This week'}));
  expect(invoke.mock.calls.at(-1)?.[1].history).toEqual([]);
});
test('a typed prompt can produce a draft without opening the mail app',async()=>{
  await click('Ask across');
  await act(async()=>renderer.root.findByType('input').props.onChange({target:{value:'Thank the design team'}}));
  await click('Use prompt for email');
  expect(invoke.mock.calls.at(-1)?.[1].question).toContain('Thank the design team');
  expect(renderer.root.findByProps({'aria-label':'Email body'}).props.value).toBe('Draft summary [1]');
  expect(invoke.mock.calls.some(([c])=>c==='open_email_draft')).toBe(false);
});

test('updated prep chip uses the new prompt and retains calendar scope', async () => {
  updates = [{id: 'prep', name: 'Brief me', prompt: 'Explain open issues.'}];
  await click('Ask across');
  await click('Brief me');
  expect(invoke.mock.calls.at(-2)?.[1].query).toContain('Orchid review Pat');
  expect(invoke.mock.calls.at(-1)?.[1].question).toContain('Explain open issues.');
});
