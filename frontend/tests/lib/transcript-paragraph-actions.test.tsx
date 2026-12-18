import { expect, mock, test } from 'bun:test';
import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { VirtualizedTranscriptView } from '@/components/VirtualizedTranscriptView';
import { TooltipProvider } from '@/components/ui/tooltip';

test('saved paragraph preserves words, jump targets and per-line deletion', async () => {
  const old = Object.getOwnPropertyDescriptor(globalThis, 'navigator');
  const writeText = mock(async (_text: string) => {});
  const remove = mock((_id: string) => {});
  const rename = mock((_from: string, _to: string) => {});
  const passthrough = ({ children }: any) => <div>{children}</div>;
  mock.module('@/components/ui/tooltip', () => ({
    Tooltip: passthrough, TooltipProvider: passthrough, TooltipTrigger: passthrough, TooltipContent: () => null,
  }));
  mock.module('@/components/ui/dropdown-menu', () => ({
    DropdownMenu: passthrough, DropdownMenuTrigger: passthrough,
    DropdownMenuContent: passthrough, DropdownMenuLabel: passthrough,
    DropdownMenuItem: ({ onSelect, children }: any) => <button type="button" onClick={onSelect} data-line>{children}</button>,
  }));
  Object.defineProperty(globalThis, 'navigator', { configurable: true, value: { clipboard: { writeText } } });
  let r!: ReactTestRenderer;
  try {
    const segments = ['Oh,', 'we can', 'share that.'].map((text, i) => ({
      text, speaker: 'Jo', id: String(i), timestamp: i, endTime: i + 0.98,
    }));
    await act(async () => {
      r = create(<TooltipProvider><VirtualizedTranscriptView segments={segments}
        onDeleteSegment={remove} onRenameSpeaker={rename} /></TooltipProvider>);
    });
    expect(r.root.findAllByType('p')).toHaveLength(1);
    for (const s of segments) expect(r.root.findAllByType('span').some(n => n.props.id === 'segment-' + s.id)).toBe(true);
    r.root.findByProps({'aria-label':'Copy this paragraph'}).props.onClick();
    expect(writeText).toHaveBeenCalledWith('Oh, we can share that.');
    r.root.findAllByProps({'data-line':true})[1].props.onClick();
    expect(remove.mock.calls).toEqual([['1']]);
    act(() => r.root.findByProps({ title: 'Rename this speaker' }).props.onClick());
    act(() => r.root.findByType('input').props.onChange({target:{value:'Jordan'}}));
    act(() => r.root.findByType('input').props.onBlur());
    expect(rename).toHaveBeenCalledWith('Jo','Jordan');
  } finally {
    if (r) act(() => r.unmount());
    if (old) Object.defineProperty(globalThis, 'navigator', old);
    else Reflect.deleteProperty(globalThis, 'navigator');
    mock.restore();
  }
});
