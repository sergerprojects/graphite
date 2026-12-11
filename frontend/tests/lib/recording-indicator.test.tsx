import { afterEach, expect, mock, test } from 'bun:test';
import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import IndicatorPage from '../../src/app/indicator/page';

const originalWindow = Object.getOwnPropertyDescriptor(globalThis, 'window');
let renderer: ReactTestRenderer | undefined;

afterEach(async () => {
  await act(async () => renderer?.unmount());
  renderer = undefined;
  if (originalWindow) Object.defineProperty(globalThis, 'window', originalWindow);
  else Reflect.deleteProperty(globalThis, 'window');
});

test('the indicator keeps Open and Stop actions with an hour-long paused recording', async () => {
  let finishStop!: () => void;
  const invoke = mock(async (command: string) => {
    if (command === 'indicator_state') return { recording: true, paused: true, secs: 3662 };
    if (command === 'indicator_stop') return new Promise<void>(resolve => { finishStop = resolve; });
    if (command === 'indicator_open') return;
    throw new Error(`Unexpected command ${command}`);
  });
  Object.defineProperty(globalThis, 'window', { configurable: true, value: { __TAURI_INTERNALS__: { invoke } } });

  await act(async () => {
    renderer = create(<IndicatorPage />);
  });
  const view = renderer!.root;
  expect(view.findByProps({ role: 'timer' }).children).toEqual(['1:01:02']);
  expect(view.findAllByType('span').some(span => span.children.join('') === 'Paused')).toBe(true);

  const [open, stop] = view.findAllByType('button');
  expect(open.children).toEqual(['Open']);
  expect(stop.children).toEqual(['Stop']);
  expect(stop.props['data-tauri-drag-region']).toBeUndefined();

  await act(async () => open.props.onClick());
  expect(invoke).toHaveBeenLastCalledWith('indicator_open', {}, undefined);

  let pending!: Promise<void>;
  await act(async () => { pending = stop.props.onClick(); });
  expect(stop.props.disabled).toBe(true);
  expect(stop.children).toEqual(['Stopping']);
  expect(invoke).toHaveBeenLastCalledWith('indicator_stop', {}, undefined);

  await act(async () => { finishStop(); await pending; });
  expect(stop.props.disabled).toBe(false);
  expect(stop.children).toEqual(['Stop']);
});
