import { test, expect, mock, afterEach } from 'bun:test';
import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { DEFAULT_PROMPTS, loadPrompts, promptDefaults, resetPrompts, savePrompts } from '../../src/lib/prompts';
import type { LiveContent } from '../../src/lib/live-content';

let content: LiveContent | null = null;
const wrap = ({ children }: { children: React.ReactNode }) => <div>{children}</div>;
mock.module('../../src/components/ui/dialog', () => ({
  Dialog: wrap, DialogTrigger: wrap, DialogContent: wrap, DialogTitle: wrap, DialogDescription: wrap, DialogHeader: wrap,
}));
const refresh = mock(async () => { throw Error('offline'); });
mock.module('../../src/lib/live-content', () => ({ useLiveContent: () => content, refreshLiveContent: refresh }));
const { ReleaseNotes } = await import('../../src/components/Sidebar/ReleaseNotes');
const previous = Object.getOwnPropertyDescriptor(globalThis, 'window');
let view: ReactTestRenderer | undefined;
afterEach(() => {
  act(() => view?.unmount());
  if (previous) Object.defineProperty(globalThis, 'window', previous);
  else Reflect.deleteProperty(globalThis, 'window');
  content = null;
});

test('legacy edits, removals and custom questions survive multiple catalog revisions', () => {
  const local = new Map<string, string>();
  Object.defineProperty(globalThis, 'window', { configurable: true, value: Object.assign(new EventTarget(), {
    localStorage: {getItem: (key:string) => local.get(key) ?? null, setItem: (key:string, value:string) => local.set(key,value), removeItem:(key:string)=>local.delete(key)},
  }) });
  const personal = {id:'personal', label:'Mine', question:'Custom question'};
  const legacy = [...DEFAULT_PROMPTS.slice(1), personal];
  legacy[0] = {...legacy[0], question:'My edit'};
  local.set('graphite.chatPrompts.v1', JSON.stringify(legacy));
  const defaults = promptDefaults(DEFAULT_PROMPTS.map(row=>({...row,question:'Updated'})));
  const current = loadPrompts(defaults);
  expect(current.map(p=>p.id)).toEqual(legacy.map(p=>p.id));
  expect(current[0].question).toBe('My edit');
  expect(current[1].question).toBe('Updated');
  savePrompts(current, defaults);
  const newer = promptDefaults(defaults.map(row=>({...row,question:'New version'})));
  expect(loadPrompts(newer)[1].question).toBe('New version');
  expect(loadPrompts(newer).at(-1)).toEqual(personal);
  savePrompts([], newer);
  expect(loadPrompts(newer)).toEqual([]);
  resetPrompts();
  expect(loadPrompts(newer)).toEqual(newer);
});

test('release notes update while open and remain available offline', async () => {
  act(()=>{view=create(<ReleaseNotes version="0.9.58" />);});
  const text = () => JSON.stringify(view!.toJSON());
  expect(text()).toContain('On Mac, shared slides');
  content = {revision: 3, prompts: [], recipes: [], releaseNotes: [{version:'1.2.3',date:'2026-12-30',items:['Fictional change']}]};
  act(()=>view!.update(<ReleaseNotes version="0.9.58" />));
  await act(async()=>{await view!.root.findAllByType('button')[1].props.onClick();});
  expect(text()).toContain('Fictional change');
  expect(text()).toContain('Showing saved content');
});

test('refresh preserves an in-progress prompt edit even between keystrokes', async () => {
  const local = new Map<string, string>();
  Object.defineProperty(globalThis, 'window', { configurable: true, value: Object.assign(new EventTarget(), {
    localStorage: {getItem: (key:string) => local.get(key) ?? null, setItem: (key:string, value:string) => local.set(key,value)},
  }) });
  const { PromptSettings } = await import('../../src/components/Settings/PromptSettings');
  act(()=>{view=create(<PromptSettings />);});
  const questions = () => view!.root.findAllByType('input').filter(n=>n.props['aria-label']==='Question');
  act(()=>questions()[0].props.onChange({target:{value:''}}));
  const prompts = DEFAULT_PROMPTS.map(row=>({...row,question:'Changed update'}));
  content={revision:1,prompts,recipes:[],releaseNotes:[]};
  act(()=>view!.update(<PromptSettings />));
  expect(questions()[0].props.value).toBe('');
  expect(questions()[1].props.value).toBe('Changed update');
  expect(questions()).toHaveLength(DEFAULT_PROMPTS.length);
  act(()=>questions()[0].props.onChange({target:{value:'My own question'}}));
  content={...content,revision:2,prompts:prompts.map(row=>({...row,question:'Later update'}))};
  act(()=>view!.update(<PromptSettings />));
  expect(questions()[0].props.value).toBe('My own question');
  expect(questions()[1].props.value).toBe('Later update');
});
