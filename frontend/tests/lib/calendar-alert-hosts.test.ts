import { expect, mock, test } from 'bun:test';
import {
  createCalendarAlertHosts,
  guardCalendarAlertOutsideEvent,
} from '../../src/components/Calendar/CalendarAlertLayer';

class Host {
  parentElement: Host | null = null;
  readonly children = new Set<Host>();

  appendChild(child: Host) {
    child.remove();
    child.parentElement = this;
    this.children.add(child);
  }

  remove() {
    this.parentElement?.children.delete(this);
    this.parentElement = null;
  }

  asElement() {
    return this as unknown as HTMLElement;
  }
}

test('calendar alert viewport keeps the same toast while moving through and closing stacked dialogs', () => {
  const hosts = createCalendarAlertHosts();
  const fallback = new Host();
  const viewport = new Host();
  const alert = new Host();
  const recovery = new Host();
  const settings = new Host();
  viewport.appendChild(alert);
  hosts.setFallback(fallback.asElement());
  hosts.setViewport(viewport.asElement());
  expect(viewport.parentElement).toBe(fallback);

  const releaseRecovery = hosts.addDialog(recovery.asElement());
  const releaseSettings = hosts.addDialog(settings.asElement());
  expect(viewport.parentElement).toBe(settings);
  releaseSettings();
  expect(viewport.parentElement).toBe(recovery);
  releaseRecovery();
  expect(viewport.parentElement).toBe(fallback);
  expect([...viewport.children]).toEqual([alert]);

  const reopen = hosts.addDialog(recovery.asElement());
  expect(viewport.parentElement).toBe(recovery);
  reopen();
  expect(viewport.parentElement).toBe(fallback);
});

test('calendar portal actions do not trigger outside dismissal and normal outside actions do', () => {
  class Target {
    constructor(private readonly calendar: boolean) {}
    closest(selector: string) {
      return this.calendar && selector === '[data-calendar-alert-viewport]' ? this : null;
    }
  }
  const previousElement = Object.getOwnPropertyDescriptor(globalThis, 'Element');
  Object.defineProperty(globalThis, 'Element', { configurable: true, value: Target });

  try {
    const outside = mock((_event: Event) => {});
    const handler = guardCalendarAlertOutsideEvent(outside);
    const interaction = (calendar: boolean) => Object.assign(
      new Event('interactOutside', { cancelable: true }),
      { detail: { originalEvent: { target: new Target(calendar) } as unknown as Event } },
    );

    const alertAction = interaction(true);
    handler(alertAction);
    expect(alertAction.defaultPrevented).toBe(true);
    expect(outside).not.toHaveBeenCalled();

    const background = interaction(false);
    handler(background);
    expect(background.defaultPrevented).toBe(false);
    expect(outside).toHaveBeenCalledWith(background);
  } finally {
    if (previousElement) Object.defineProperty(globalThis, 'Element', previousElement);
    else Reflect.deleteProperty(globalThis, 'Element');
  }
});
