import { afterEach, expect, mock, test } from 'bun:test';
import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { FeedbackLink } from '../../src/components/Sidebar/FeedbackLink';

const originalWindow = Object.getOwnPropertyDescriptor(globalThis, 'window');
const originalUrl = process.env.NEXT_PUBLIC_GRAPHITE_FEEDBACK_URL;
const sample = 'https://salesforce.enterprise.slack.com/archives/C0000000000';
let view: ReactTestRenderer;
afterEach(() => {
  view?.unmount();
  if (originalWindow) Object.defineProperty(globalThis, 'window', originalWindow);
  else Reflect.deleteProperty(globalThis, 'window');
  if (originalUrl === undefined) delete process.env.NEXT_PUBLIC_GRAPHITE_FEEDBACK_URL;
  else process.env.NEXT_PUBLIC_GRAPHITE_FEEDBACK_URL = originalUrl;
});

test.each([true, false])('feedback opens channel only on click, collapsed=%s', async collapsed => {
  process.env.NEXT_PUBLIC_GRAPHITE_FEEDBACK_URL = sample;
  const invoke = mock(async () => {});
  Object.defineProperty(globalThis, 'window', { configurable: true, value: { __TAURI_INTERNALS__: { invoke } } });
  view = create(<FeedbackLink collapsed={collapsed} />);
  const link = view.root.findByProps({ 'aria-label': 'Feedback in Slack' });
  expect(link.children.includes('Feedback')).toBe(!collapsed);
  expect(invoke).not.toHaveBeenCalled();
  await act(async () => link.props.onClick());
  expect(invoke).toHaveBeenCalledTimes(1);
  expect(invoke).toHaveBeenCalledWith('open_external', { url: sample }, undefined);
});

test.each(['', sample.replace('https:', 'http:'), sample.replace('.com/', '.com.example.org/'), sample + '?q=secret', sample.replace('/C', '/D')])('reject unexpected feedback target %s', url => {
  process.env.NEXT_PUBLIC_GRAPHITE_FEEDBACK_URL = url;
  view = create(<FeedbackLink collapsed={false} />);
  expect(view.toJSON()).toBeNull();
});
