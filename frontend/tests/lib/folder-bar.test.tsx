import { afterEach, beforeEach, expect, test } from 'bun:test';
import { useState } from 'react';
import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { FolderBar } from '../../src/components/Folders/FolderBar';
import { FOLDERS_CHANGED, type Folder } from '../../src/lib/folders';

const originalWindow = Object.getOwnPropertyDescriptor(globalThis, 'window');
const originalStorage = Object.getOwnPropertyDescriptor(globalThis, 'localStorage');
let view: ReactTestRenderer;
let folders: Folder[];
const counts = new Map([['42', 3]]);
function Sidebar() {
  const [active, setActive] = useState<string | null>(null);
  return <FolderBar active={active} onChange={setActive} counts={counts} total={12} />;
}

beforeEach(async () => {
  const storage = new Map<string, string>();
  folders = Array.from({ length: 50 }, (_, i) => ({ id: String(i), name: 'Fictional folder ' + i }));
  const invoke = async (command: string, args: { name: string }) => {
    if (command === 'folders_list') return [...folders];
    if (command === 'folder_create') {
      const folder = { id: 'created', name: args.name };
      folders.push(folder);
      return folder;
    }
    throw Error(command);
  };
  Object.defineProperty(globalThis, 'localStorage', { configurable: true, value: {
    getItem: (key: string) => storage.get(key) ?? null,
    setItem: (key: string, value: string) => storage.set(key, value),
  } });
  Object.defineProperty(globalThis, 'window', { configurable: true,
    value: Object.assign(new EventTarget(), { __TAURI_INTERNALS__: { invoke } }) });
  await act(async () => { view = create(<Sidebar />); });
});
afterEach(async () => {
  await act(async () => view.unmount());
  if (originalWindow) Object.defineProperty(globalThis, 'window', originalWindow);
  else Reflect.deleteProperty(globalThis, 'window');
  if (originalStorage) Object.defineProperty(globalThis, 'localStorage', originalStorage);
  else Reflect.deleteProperty(globalThis, 'localStorage');
});

const button = (label: string) => view.root.findByProps({ 'aria-label': label });
const click = async (label: string) => act(async () => { button(label).props.onClick(); });

test('many folders scroll vertically, selected filter stays visible and removable when collapsed', async () => {
  const rows = view.root.findAllByType('button').filter(b => b.props['aria-pressed'] !== undefined);
  expect(rows.length).toBe(51);
  expect(rows[0].findAllByType('span').at(-1)?.children).toEqual(['12']);
  expect(rows[43].findAllByType('span').at(-1)?.children).toEqual(['3']);
  expect(rows[43].parent?.props.className).toContain('overflow-y-auto');
  await act(async () => rows[43].props.onClick());
  await click('Collapse folders');
  expect(button('Expand folders').props.title).toBe('Fictional folder 42');
  await click('Clear folder filter');
  expect(button('Expand folders').props.title).toBe('Folders');
  await act(async () => view.unmount());
  await act(async () => { view = create(<Sidebar />); });
  expect(button('Expand folders').props['aria-expanded']).toBe(false);
});

test('creating from collapsed view selects new folder and deleting final folder clears filter', async () => {
  await click('Collapse folders');
  await click('New folder');
  await act(async () => button('Folder name').props.onChange({target: {value:'  Plans  '}}));
  await act(async () => view.root.findByType('form').props.onSubmit({ preventDefault() {} }));
  expect(button('Expand folders').props.title).toBe('Plans');
  folders = [];
  await act(async () => { window.dispatchEvent(new Event(FOLDERS_CHANGED)); });
  expect(button('Expand folders').props.title).toBe('Folders');
});

test('drag reveals collapsed folders temporarily, highlights the destination and excludes All notes', async () => {
  await click('Collapse folders');
  const bar = (overFolders: boolean) => <FolderBar active={null} onChange={setFilter} counts={counts} total={12} overFolders={overFolders} folderTarget="42" />;
  const setFilter = () => {};
  await act(async () => view.update(bar(true)));
  expect(view.root.findByProps({ 'data-folder-drop': '42' }).props.className).toContain('ring-2');
  expect(view.root.findByProps({ title: 'All notes' }).props['data-folder-drop']).toBeUndefined();
  await act(async () => view.update(bar(false)));
  expect(button('Expand folders').props['aria-expanded']).toBe(false);
});
