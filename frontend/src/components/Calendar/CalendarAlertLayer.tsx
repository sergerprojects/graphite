'use client';

import { useColorScheme } from '@/lib/appearance';
import { createContext, useCallback, useContext, useEffect, useRef, useState, type ReactNode } from 'react';
import { createPortal } from 'react-dom';
import { Toaster, toast } from 'sonner';

export const CALENDAR_TOASTER_ID = 'calendar-alerts';
const CALENDAR_HOTKEY = ['altKey', 'shiftKey', 'KeyT'];

/** Move one portal target so Sonner keeps the same toast queue and timers. */
export function createCalendarAlertHosts() {
  let viewport: HTMLElement | null = null;
  let fallback: HTMLElement | null = null;
  const dialogs = new Set<HTMLElement>();

  function move() {
    if (!viewport) return;
    const destination = [...dialogs].at(-1) ?? fallback;
    if (!destination) viewport.remove();
    else if (viewport.parentElement !== destination) destination.appendChild(viewport);
  }

  return {
    setViewport(node: HTMLElement | null) {
      if (viewport !== node) viewport?.remove();
      viewport = node;
      move();
    },
    setFallback(node: HTMLElement | null) {
      fallback = node;
      move();
    },
    addDialog(node: HTMLElement) {
      dialogs.add(node);
      move();
      return () => {
        dialogs.delete(node);
        move();
      };
    },
  };
}

const CalendarAlertHosts = createContext<ReturnType<typeof createCalendarAlertHosts> | null>(null);

export function CalendarAlertLayer({ children }: { children: ReactNode }) {
  const scheme = useColorScheme();
  const [hosts] = useState(createCalendarAlertHosts);
  const [viewport, setViewport] = useState<HTMLElement | null>(null);

  useEffect(() => {
    const target = document.createElement('div');
    target.dataset.calendarAlertViewport = '';
    hosts.setViewport(target);
    setViewport(target);
    return () => hosts.setViewport(null);
  }, [hosts]);

  return (
    <CalendarAlertHosts.Provider value={hosts}>
      {children}
      <div ref={hosts.setFallback} />
      {viewport && createPortal(
        <>
          <Toaster theme={scheme}
            id={CALENDAR_TOASTER_ID}
            position="top-right"
            hotkey={CALENDAR_HOTKEY}
            containerAriaLabel="Meeting alerts"
            richColors
            closeButton
          />
          <ReplayInitialCalendarAlerts />
        </>,
        viewport,
      )}
    </CalendarAlertHosts.Provider>
  );
}

// Sonner only subscribes to future notifications. Replay anything published before it mounted.
function ReplayInitialCalendarAlerts() {
  useEffect(() => {
    for (const alert of toast.getToasts()) {
      if ('dismiss' in alert || alert.toasterId !== CALENDAR_TOASTER_ID) continue;
      toast(alert.title, alert);
    }
  }, []);
  return null;
}

export function CalendarAlertDialogHost() {
  const hosts = useContext(CalendarAlertHosts);
  const release = useRef<(() => void) | undefined>();
  const attach = useCallback((node: HTMLDivElement | null) => {
    release.current?.();
    release.current = node ? hosts?.addDialog(node) : undefined;
  }, [hosts]);
  return hosts ? <div ref={attach} data-calendar-alert-dialog-host="" /> : null;
}

/** Radix uses React event ancestry for outside presses even when a portal is inside its DOM. */
export function guardCalendarAlertOutsideEvent<T extends Event & { detail: { originalEvent: Event } }>(
  handler?: (event: T) => void,
) {
  return (event: T) => {
    const target = event.detail.originalEvent.target;
    if (target instanceof Element && target.closest('[data-calendar-alert-viewport]')) {
      event.preventDefault();
      return;
    }
    handler?.(event);
  };
}
