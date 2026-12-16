import { expect, mock, test } from 'bun:test';
import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { AppearanceSettings } from '../../src/components/Settings/Appearance';
import { useApplyAppearance, useColorScheme } from '../../src/lib/appearance';

test('Appearance follows System, persists overrides, syncs popups and resets native appearance', async () => {
  const previous = ['window', 'localStorage', 'document'].map(k => Object.getOwnPropertyDescriptor(globalThis, k));
  const storage = new Map([['graphite.appearance', 'invalid']]);
  const media = Object.assign(new EventTarget(), { matches: true });
  const invoke = mock(async () => {});
  const fakeWindow = Object.assign(new EventTarget(), { matchMedia: () => media, __TAURI_INTERNALS__: { invoke } });
  const toggle = mock(() => {});
  const mount = (main: boolean) => {
    function Example() {
      useApplyAppearance(main);
      return <div data-scheme={useColorScheme()}><AppearanceSettings /></div>;
    }
    return create(<Example />);
  };
  let view: ReactTestRenderer | undefined;
  try {
    const install = (key: string, value: unknown) => Object.defineProperty(globalThis, key, { configurable: true, value });
    install('window', fakeWindow);
    install('document', { documentElement: { classList: { toggle } } });
    install('localStorage', { getItem: (k: string) => storage.get(k), setItem: (k: string, v: string) => storage.set(k, v) });
    await act(async () => { view = mount(true); });
    const check = (choice: string, scheme: string) => {
      expect(view!.root.findByProps({ value: choice }).props.checked).toBe(true);
      expect(view!.root.findByProps({ 'data-scheme': scheme })).toBeDefined();
      expect(toggle).toHaveBeenLastCalledWith('dark', scheme === 'dark');
    };
    const pick = async (value: string) => act(async () => { view!.root.findByProps({ value }).props.onChange(); });
    check('system', 'dark');
    await act(async () => { media.matches = false; media.dispatchEvent(new Event('change')); });
    check('system', 'light');
    await pick('dark');
    check('dark', 'dark');
    expect(invoke).toHaveBeenLastCalledWith('plugin:app|set_app_theme', { theme: 'dark' }, undefined);
    await act(async () => { view!.unmount(); });
    await act(async () => { view = mount(true); });
    check('dark', 'dark');
    await pick('light');
    check('light', 'light');
    await act(async () => { media.matches = true; media.dispatchEvent(new Event('change')); });
    check('light', 'light');
    await pick('system');
    check('system', 'dark');
    expect(invoke).toHaveBeenLastCalledWith('plugin:app|set_app_theme', { theme: null }, undefined);
    await act(async () => { view!.unmount(); });
    invoke.mockClear();
    await act(async () => { view = mount(false); });
    await act(async () => { storage.set('graphite.appearance', 'light'); fakeWindow.dispatchEvent(new Event('storage')); });
    check('light', 'light');
    expect(invoke).not.toHaveBeenCalled();
  } finally {
    await act(async () => { view?.unmount(); });
    ['window', 'localStorage', 'document'].forEach((k, i) => {
      if (previous[i]) Object.defineProperty(globalThis, k, previous[i]!);
      else Reflect.deleteProperty(globalThis, k);
    });
  }
});
