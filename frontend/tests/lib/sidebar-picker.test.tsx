import { expect, test, mock } from 'bun:test';
import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { FolderChip } from '../../src/components/Folders/FolderChip';

test('sidebar files a saved meeting, moves it to a new folder and removes it without touching live state', async () => {
  const oldWindow = Object.getOwnPropertyDescriptor(globalThis, 'window');
  const oldDocument = Object.getOwnPropertyDescriptor(globalThis, 'document');
  const folders = [{ id: 'a', name: 'Planning' }];
  let folderId: string | null = null;
  const invoke = async (command: string, args: { meetingId: string; folderId: string | null; name: string }) => {
    if (command === 'folders_list') return [...folders];
    if (command === 'meeting_folders') return folderId ? [{ meeting_id: 'saved-id', folder_id: folderId }] : [];
    if (command === 'folder_create') {
      folders.push({ id: 'b', name: args.name });
      return folders[1];
    }
    if (command === 'meeting_set_folder' && args.meetingId === 'saved-id') {
      folderId = args.folderId;
      return;
    }
    throw Error(command);
  };
  Object.defineProperty(globalThis, 'window', { configurable: true, value: Object.assign(new EventTarget(), { __TAURI_INTERNALS__: { invoke } }) });
  Object.defineProperty(globalThis, 'document', { configurable: true, value: new EventTarget() });
  let view!: ReactTestRenderer;
  const filed = mock();
  try {
    await act(async () => { view = create(<FolderChip meetingId="saved-id" onFiled={filed} />); });
    const click = async (i: number) => act(async () => { await view.root.findAllByType('button')[i].props.onClick(); });
    expect(JSON.stringify(view.toJSON())).toContain('Add to folder');
    await click(0);
    await click(2);
    expect<string | null>(folderId).toBe('a');
    expect(JSON.stringify(view.toJSON())).toContain('Move to folder');
    await click(0);
    await click(3);
    await act(async () => { view.root.findByType('input').props.onChange({ target: { value: ' Demo ' } }); });
    await act(async () => { view.root.findByType('input').props.onKeyDown({ key: 'Enter' }); });
    expect(folders[1].name).toBe('Demo');
    expect<string | null>(folderId).toBe('b');
    await click(0);
    await click(1);
    expect<string | null>(folderId).toBeNull();
    expect(filed).toHaveBeenCalledTimes(3);
  } finally {
    act(() => view?.unmount());
    for (const [name, old] of [['window', oldWindow], ['document', oldDocument]] as const) {
      if (old) Object.defineProperty(globalThis, name, old);
      else Reflect.deleteProperty(globalThis, name);
    }
  }
});
