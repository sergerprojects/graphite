import { expect, test, mock } from 'bun:test';
import { act, create, type ReactTestRenderer } from 'react-test-renderer';

const save = mock(async () => 'new-id');
const merged = mock();
const wrap = ({children}: {children: React.ReactNode}) => <div>{children}</div>;
mock.module('../../src/components/ui/dialog', () => ({
  Dialog:wrap, DialogContent:wrap, DialogDescription:wrap, DialogTitle:wrap,
}));
mock.module('../../src/hooks/useMeetingAi', () => ({
  useMeetingAi: () => ({ provider:'claude', label:'Claude', loading:false }),
}));
mock.module('@/lib/merge-saved-meetings', () => ({mergeSavedMeetings:save}));
const {MergeMeetingsDialog, useMergeDrag} = await import('../../src/components/Sidebar/MergeMeetingsDialog');

test('merge dialog orders notes, discloses provider and blocks confirmation during recording', async () => {
  const meetings = [3,1,2].map(n => ({id:'note-'+n,title:'Test '+n,createdAt:'2026-01-0'+n}));
  const dialog = (recording:boolean) => <MergeMeetingsDialog initial={['note-3','note-1']} meetings={meetings}
    recording={recording} close={()=>{}} onMerged={merged} />;
  let view!:ReactTestRenderer;
  await act(async()=>{view=create(dialog(true));});
  const confirm = () => view.root.findAllByType('button').at(-1)!;
  expect(confirm().props.disabled).toBe(true);
  await act(async()=>{await confirm().props.onClick();});
  expect(save).not.toHaveBeenCalled();
  await act(async()=>{view.update(dialog(false));});
  expect(JSON.stringify(view.toJSON())).toContain('to Claude');
  await act(async()=>{
    view.root.findAllByType('input')[0].props.onChange({target:{value:'Combined'}});
    view.root.findAllByProps({type:'checkbox'}).at(-1)!.props.onChange();
  });
  await act(async()=>{await confirm().props.onClick();});
  expect(save).toHaveBeenCalledWith(['note-1','note-2','note-3'],'Combined','Claude');
  expect(merged).toHaveBeenCalledWith({id:'new-id',title:'Combined'});
  act(()=>view.unmount());
});

test('drag opens a preview only on a different meeting and suppresses the follow-up click', async () => {
  const open=mock();
  let handlers!: ReturnType<ReturnType<typeof useMergeDrag>['handlers']>;
  function Drag() { handlers=useMergeDrag(open).handlers('a',true); return null; }
  let view!:ReactTestRenderer;
  await act(async()=>{view=create(<Drag/>);});
  const before=Object.getOwnPropertyDescriptor(globalThis,'document');
  let target='a';
  Object.defineProperty(globalThis,'document',{configurable:true,value:{elementFromPoint:()=>({closest:()=>({dataset:{mergeNote:target}})})}});
  try {
    const e={button:0,clientX:0,clientY:0,currentTarget:{setPointerCapture:mock()}} as unknown as React.PointerEvent<HTMLButtonElement>;
    const drag=()=>{handlers.onPointerDown(e);handlers.onPointerMove({...e,clientY:60});handlers.onPointerUp({...e,clientY:60});};
    act(drag);
    expect(open).not.toHaveBeenCalled();
    target='b';
    act(drag);
    expect(open).toHaveBeenCalledWith(['a','b']);
    const stopPropagation=mock();
    handlers.onClickCapture({detail:1,stopPropagation} as unknown as React.MouseEvent);
    expect(stopPropagation).toHaveBeenCalled();
  } finally {
    act(()=>view.unmount());
    if(before) Object.defineProperty(globalThis,'document',before);
    else Reflect.deleteProperty(globalThis,'document');
  }
});

test('folder drops stay separate from merges, including during recording and cancellation', async () => {
  const open = mock();
  const file = mock();
  let handlers!: ReturnType<ReturnType<typeof useMergeDrag>['handlers']>;
  function Drag() {
    handlers = useMergeDrag(open, file).handlers('saved-id', true, false);
    return null;
  }
  let view!: ReactTestRenderer;
  await act(async () => { view = create(<Drag />); });
  const before = Object.getOwnPropertyDescriptor(globalThis, 'document');
  let dataset: DOMStringMap = { folderDrop: 'plans', folderName: 'Plans' };
  Object.defineProperty(globalThis, 'document', { configurable: true, value: {
    elementFromPoint: () => ({ closest: () => ({ dataset }) }),
  } });
  try {
    const event = { button: 0, clientX: 0, clientY: 0, currentTarget: { setPointerCapture: mock() } } as unknown as React.PointerEvent<HTMLButtonElement>;
    const drag = (cancel = false) => {
      handlers.onPointerDown(event);
      handlers.onPointerMove({ ...event, clientY: 80 });
      if (cancel) handlers.onPointerCancel();
      handlers.onPointerUp({ ...event, clientY: 80 });
    };
    act(() => drag(true));
    expect(file).not.toHaveBeenCalled();
    act(() => drag());
    expect(file).toHaveBeenCalledWith('saved-id', 'plans', 'Plans');
    dataset = { mergeNote: 'other' };
    act(() => drag());
    dataset = { folderArea: '' };
    act(() => drag());
    expect(open).not.toHaveBeenCalled();
    expect(file).toHaveBeenCalledTimes(1);
  } finally {
    act(() => view.unmount());
    if (before) Object.defineProperty(globalThis, 'document', before);
    else Reflect.deleteProperty(globalThis, 'document');
  }
});
