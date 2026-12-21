import { beforeEach, afterEach, mock, expect, test } from 'bun:test';
import { create, act, type ReactTestRenderer } from 'react-test-renderer';

const wrap = ({children}: {children: React.ReactNode}) => <div>{children}</div>;
mock.module('../../src/components/ui/dialog', () => ({
  Dialog:wrap, DialogContent:wrap, DialogDescription:wrap, DialogTitle:wrap,
}));
let updates: {id: string; name: string; prompt: string}[] = [];
mock.module('../../src/lib/live-content', () => ({ useLiveContent: () => ({ recipes: updates }) }));
const {RecipeLibrary} = await import('../../src/components/Home/RecipeLibrary');
const original = Object.getOwnPropertyDescriptor(globalThis, 'localStorage');
const run = mock();
let view:ReactTestRenderer;
let saved:string|null;
let full:boolean;
const mount = (disabled=false) => {
  act(()=>{view=create(<RecipeLibrary disabled={disabled} hasNext={false} folderName="Orchid" seed="List our next steps." onRun={run}/>)});
  click('All recipes');
};
const button = (label:string) => view.root.findAllByType('button').find(n=>n.props['aria-label']===label || n.children.join('').trim().endsWith(label))!;
function click(label:string){act(()=>{button(label).props.onClick()})}
function change(tag:'input'|'select'|'textarea',value:string){act(()=>view.root.findByType(tag).props.onChange({target:{value}}))}
function submit(){act(()=>view.root.findByType('form').props.onSubmit({preventDefault(){}}))}
beforeEach(()=>{
  updates=[];saved=null;full=false;run.mockClear();
  Object.defineProperty(globalThis,'localStorage',{configurable:true,value:{
    getItem:()=>saved,setItem:(_:string,value:string)=>{if(full) throw Error();saved=value;},
  }});
});
afterEach(()=>{
  act(()=>view.unmount());
  if(original) Object.defineProperty(globalThis,'localStorage',original);
  else Reflect.deleteProperty(globalThis,'localStorage');
});

test('find and launch built-ins, prep needs an upcoming event',()=>{
  mount();
  expect(button('Run Prep next meeting').props.disabled).toBe(true);
  expect(button('Run Summarize folder')).toBeDefined();
  change('input','decision log');
  expect(button('Run Summarize folder')).toBeUndefined();
  click('Run Decision log');
  expect(run).toHaveBeenCalledWith(expect.objectContaining({id:'decisions'}));
});

test('personal recipes survive remount, can switch outputs, require delete confirmation',()=>{
  mount();
  click('New recipe');
  expect(view.root.findByType('textarea').props.value).toBe('List our next steps.');
  change('input','Orchid review');change('select','email');submit();
  act(()=>view.unmount());mount();
  click('Run Orchid review');
  expect(run).toHaveBeenCalledWith(expect.objectContaining({name:'Orchid review',output:'email'}));
  click('All recipes');click('Edit Orchid review');change('select','answer');
  change('textarea','Who owns the next review?');submit();
  expect(JSON.parse(saved!)[0]).toMatchObject({prompt:'Who owns the next review?'});
  expect(JSON.parse(saved!)[0].output).toBeUndefined();
  click('Edit Orchid review');click('Delete');click('Cancel');
  expect(JSON.parse(saved!)).toHaveLength(1);
  click('Delete');submit();
  expect(saved).toBe('[]');
});

test('enforces byte and length limits, retains draft when persistence fails',()=>{
  mount(true);expect(button('Run Draft email').props.disabled).toBe(true);
  click('New recipe');change('input','Orchid report');
  change('textarea','a'.repeat(1501));expect(button('Save recipe').props.disabled).toBe(true);
  change('textarea','字'.repeat(600));expect(button('Save recipe').props.disabled).toBe(false);
  change('select','email');expect(button('Save recipe').props.disabled).toBe(true);
  change('textarea','A short email');full=true;submit();
  expect(view.root.findByType('textarea').props.value).toBe('A short email');
  expect(saved).toBeNull();
  expect(view.root.findByProps({role:'alert'})).toBeDefined();
});

test('corrupted storage stays intact, built-ins still work',()=>{
  saved='broken';
  mount();expect(button('New recipe').props.disabled).toBe(true);
  click('Run Draft email');
  expect(run).toHaveBeenCalledWith(expect.objectContaining({action:'email'}));
  expect(saved).toBe('broken');
});

test('updated library keeps personal recipes and cannot inject an action', () => {
  saved = JSON.stringify([{id: 'mine-demo', name: 'My recap', prompt: 'Only my tasks.'}]);
  const custom = {id: 'new', name: 'Review risks', prompt: 'Review risks.', action: 'prep'};
  updates = [custom, {id: 'mine-demo', name: 'Other', prompt: 'Ignored.'}];
  mount();
  expect(button('Run My recap')).toBeDefined();
  expect(button('Run Other')).toBeUndefined();
  click('Run Review risks');
  expect(run.mock.calls[0][0].action).toBeUndefined();
});
