'use client';

import { useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { toast } from 'sonner';
import { disable, enable, isEnabled } from '@tauri-apps/plugin-autostart';
import { Switch } from '@/components/ui/switch';
import { ChatProviderConnection, useChatProviderConnection } from '@/components/AI/ChatProviderConnection';
import { openExternal, type ChatProvider } from '@/lib/chat';
import { Input } from '@/components/ui/input';
import { Button } from '@/components/ui/button';
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select';
import {
  CalendarEvent,
  CalendarRecordMode,
  CalendarStatus,
  CalendarCheck,
  checkAsText,
  connectChatGptCalendar,
  connectCalendar,
  formatEventTime,
  getCalendarRecordMode,
  getCalendarStatus,
  setCalendarSource,
  getIgnoredApps,
  getSilenceStopMinutes,
  setSilenceStopMinutes,
  setIgnoredApps,
  getUpcomingCalendarEvents,
  setCalendarIcalUrl,
  setCalendarRecordMode,
} from '@/lib/calendar';

const SOURCE_LABELS = {
  chatgpt: 'ChatGPT’s Google Calendar connection',
  ical: 'a private Google Calendar link',
  claude: 'Claude’s Google Calendar connection',
  google: 'Google Calendar',
};

const MODE_LABELS: Record<CalendarRecordMode, string> = {
  off: 'Off',
  prompt: 'Ask me',
  auto: 'Start automatically',
};

function CalendarConnectorSetup({ provider }: { provider: ChatProvider }) {
  const connection = useChatProviderConnection(provider);
  const name = provider === 'chatgpt' ? 'ChatGPT' : 'Claude';
  const url = provider === 'chatgpt'
    ? 'https://chatgpt.com/apps/google-calendar/connector_947e0d954944416db111db556030eea6'
    : 'https://claude.ai/settings/connectors';

  return (
    <div className="mt-2 space-y-2 text-xs text-gray-600">
      <ChatProviderConnection provider={provider} connection={connection} />
      <p>Connect Google Calendar with your work Google account, then return here to check the connection.</p>
      <button type="button" className="font-medium underline" onClick={() => void openExternal(url)}>
        Open {name} connections
      </button>
    </div>
  );
}

/** One slice of the calendar and auto-record settings: launch at login, calendar connection, or auto-record rules. */
export function CalendarSettings({ section }: { section: 'login' | 'calendar' | 'record' }) {
  const [status, setStatus] = useState<CalendarStatus | null>(null);
  const [mode, setMode] = useState<CalendarRecordMode>('prompt');
  const [events, setEvents] = useState<CalendarEvent[]>([]);
  const [launchAtLogin, setLaunchAtLogin] = useState<boolean | null>(null);
  const [meetingAlert, setMeetingAlert] = useState<boolean | null>(null);
  const [linkInput, setLinkInput] = useState('');
  const [connecting, setConnecting] = useState(false);
  const [connectingChatGpt, setConnectingChatGpt] = useState(false);
  const [chatGptError, setChatGptError] = useState<string>();
  const [chatGptSetupOpen, setChatGptSetupOpen] = useState(false);
  const [claudeSetupOpen, setClaudeSetupOpen] = useState(false);
  const [ignoredText, setIgnoredText] = useState('');
  const [sourceBusy, setSourceBusy] = useState(false);
  const [check, setCheck] = useState<CalendarCheck | null>(null);
  const [checking, setChecking] = useState(false);
  const [silenceMinutes, setSilenceMinutes] = useState('10');

  useEffect(() => {
    isEnabled().then(setLaunchAtLogin).catch(() => setLaunchAtLogin(null));
    invoke<boolean>('get_meeting_alert').then(setMeetingAlert).catch(() => setMeetingAlert(null));
    getIgnoredApps().then(apps => setIgnoredText(apps.join(', ')));
    getSilenceStopMinutes().then(m => setSilenceMinutes(String(m)));
  }, []);

  const handleLaunchAtLogin = async (checked: boolean) => {
    const previous = launchAtLogin;
    setLaunchAtLogin(checked);
    try {
      await (checked ? enable() : disable());
    } catch (error) {
      setLaunchAtLogin(previous);
      toast.error('Failed to change launch at login', { description: String(error) });
    }
  };

  useEffect(() => {
    let active = true;
    (async () => {
      const [s, m, upcoming] = await Promise.all([
        getCalendarStatus(),
        getCalendarRecordMode(),
        getUpcomingCalendarEvents(),
      ]);
      if (!active) return;
      setStatus(s);
      setMode(m);
      setEvents(upcoming.slice(0, 3));
    })();
    return () => {
      active = false;
    };
  }, []);

  const refreshEvents = async () => {
    const [s, upcoming] = await Promise.all([getCalendarStatus(), getUpcomingCalendarEvents()]);
    setStatus(s);
    setEvents(upcoming.slice(0, 3));
  };

  const handleDisconnectProvider = async () => {
    setSourceBusy(true);
    try {
      const next = await setCalendarSource('google');
      setStatus(next);
      setCheck(null);
      await refreshEvents();
    } catch (error) {
      toast.error('Could not switch', { description: String(error) });
    } finally {
      setSourceBusy(false);
    }
  };

  const handleConnectChatGpt = async () => {
    setConnectingChatGpt(true);
    setChatGptError(undefined);
    try {
      const next = await connectChatGptCalendar();
      setStatus(next);
      setCheck(null);
      if (next.reason) {
        toast.error('Could not refresh Google Calendar through ChatGPT', { description: next.reason });
      } else {
        toast.success('Google Calendar connected through ChatGPT');
      }
      await refreshEvents();
    } catch (error) {
      setChatGptError(String(error));
      setChatGptSetupOpen(true);
    } finally {
      setConnectingChatGpt(false);
    }
  };

  const handleConnectClaude = async () => {
    setChecking(true);
    try {
      const result = await connectCalendar();
      setCheck(result);
      if (result.ok) toast.success('Calendar connected');
      else setClaudeSetupOpen(true);
      await refreshEvents();
    } catch (error) {
      toast.error('Could not check the calendar', { description: String(error) });
    } finally {
      setChecking(false);
    }
  };

  const handleConnect = async () => {
    setConnecting(true);
    try {
      await setCalendarIcalUrl(linkInput);
      setLinkInput('');
      toast.success('Google Calendar connected');
      await refreshEvents();
    } catch (error) {
      toast.error('Could not connect calendar', { description: String(error) });
    } finally {
      setConnecting(false);
    }
  };

  const handleDisconnect = async () => {
    setSourceBusy(true);
    try {
      await setCalendarIcalUrl(null);
      await refreshEvents();
    } catch (error) {
      toast.error('Could not remove calendar link', { description: String(error) });
    } finally {
      setSourceBusy(false);
    }
  };

  const handleSilenceChange = async (value: string) => {
    const previous = silenceMinutes;
    setSilenceMinutes(value);
    try {
      await setSilenceStopMinutes(Number(value));
    } catch (error) {
      setSilenceMinutes(previous);
      toast.error('Failed to save', { description: String(error) });
    }
  };

  const saveIgnoredApps = async () => {
    const apps = ignoredText.split(',').map(a => a.trim()).filter(Boolean);
    try {
      await setIgnoredApps(apps);
      setIgnoredText(apps.join(', '));
      toast.success('Saved');
    } catch (error) {
      toast.error('Failed to save', { description: String(error) });
    }
  };

  const handleModeChange = async (value: string) => {
    const next = value as CalendarRecordMode;
    const previous = mode;
    setMode(next);
    try {
      await setCalendarRecordMode(next);
    } catch (error) {
      setMode(previous);
      toast.error('Failed to save the automatic-start setting', { description: String(error) });
    }
  };

  const changingConnection = connecting || connectingChatGpt || checking || sourceBusy;

  return (
    <div className="space-y-4">
      {section === 'login' && (
        <>
      <div className="flex items-center justify-between p-4 border rounded-lg">
        <div className="flex-1 pr-4">
          <div className="font-medium">Launch at login</div>
          <div className="text-sm text-gray-600">
            Starts Graphite in the menu bar when you log in, so meeting prompts and automatic start work.
          </div>
        </div>
        <Switch
          checked={launchAtLogin === true}
          disabled={launchAtLogin === null}
          onCheckedChange={handleLaunchAtLogin}
        />
      </div>

      <div className="flex items-center justify-between p-4 border rounded-lg">
        <div className="flex-1 pr-4">
          <div className="font-medium">Meeting pop-up</div>
          <div className="text-sm text-gray-600">
            A small pop-up shortly before a meeting with a video link, with one button to join and start notes.
          </div>
        </div>
        <Switch
          checked={meetingAlert === true}
          disabled={meetingAlert === null}
          onCheckedChange={(checked) => {
            setMeetingAlert(checked);
            invoke('set_meeting_alert', { enabled: checked }).catch(() => setMeetingAlert(!checked));
          }}
        />
      </div>

        </>
      )}

      {section === 'calendar' && (
        <>
      <div className="p-4 border rounded-lg bg-gray-50 space-y-3">
        <div className="font-medium">Google Calendar</div>
        <div className="text-sm text-gray-600 break-words">
          {status === null
            ? 'Checking…'
            : status.enabled
              ? `Using ${status.source ? SOURCE_LABELS[status.source] : 'your calendar connection'}${status.reason ? ` (last sync error: ${status.reason})` : ''}`
              : 'Choose a calendar connection below.'}
        </div>

        <p className="text-sm text-gray-600">
          Calendar and your AI account are set up separately. You can change your meeting assistant in AI Setup.
        </p>

        {status?.source !== 'ical' && (
          <div className="rounded-lg border p-3">
            <div className="flex flex-wrap items-center justify-between gap-3">
              <div className="min-w-0 flex-1 text-sm text-gray-700">
                <div className="font-medium">ChatGPT’s Google Calendar connection</div>
                <details className="text-xs text-gray-600" open={chatGptSetupOpen} onToggle={event => setChatGptSetupOpen(event.currentTarget.open)}>
                  <summary className="cursor-pointer">Set up ChatGPT and Google Calendar</summary>
                  {chatGptSetupOpen && <CalendarConnectorSetup provider="chatgpt" />}
                </details>
              </div>
              <Button size="sm" onClick={handleConnectChatGpt} disabled={changingConnection || status === null}>
                {connectingChatGpt ? 'Checking…' : status?.source === 'chatgpt' ? 'Check ChatGPT' : 'Connect through ChatGPT'}
              </Button>
            </div>
            {chatGptError && <p role="alert" className="mt-2 text-xs text-amber-900">{chatGptError}</p>}
          </div>
        )}

        {status?.source !== 'ical' && (
          <div className="space-y-3 rounded-lg border p-3">
            <div className="flex items-center justify-between gap-3">
              <div className="text-sm text-gray-700">
                <div className="font-medium">
                  Claude’s Google Calendar connection
                </div>
                <div className="text-xs text-gray-500">
                  <details open={claudeSetupOpen} onToggle={event => setClaudeSetupOpen(event.currentTarget.open)}>
                    <summary className="cursor-pointer">Set up Claude and Google Calendar</summary>
                    {claudeSetupOpen && <CalendarConnectorSetup provider="claude" />}
                  </details>
                </div>
              </div>
              <Button size="sm" onClick={handleConnectClaude} disabled={changingConnection || status === null}>
                {checking ? 'Checking… (up to 30 s)' : status?.source === 'claude' ? 'Check Claude' : 'Connect through Claude'}
              </Button>
            </div>

            {check && (
              <div className={`rounded-md border p-3 text-sm space-y-2 ${check.ok ? 'border-green-200 bg-green-50 text-green-800' : 'border-amber-200 bg-amber-50 text-amber-900'}`}>
                <div className="font-medium">{check.ok ? '✓ ' : ''}{check.message}</div>
                {check.steps.length > 0 && (
                  <ol className="list-decimal pl-5 space-y-1 text-xs">
                    {check.steps.map((st, i) => (
                      <li key={i}>{st}</li>
                    ))}
                  </ol>
                )}
                {!check.ok && (
                  <Button
                    size="sm"
                    variant="outline"
                    onClick={() => {
                      navigator.clipboard.writeText(checkAsText(check)).then(
                        () => toast.success('Copied. Paste it to your AI assistant and it can finish the setup.'),
                        () => toast.error('Could not copy'),
                      );
                    }}
                  >
                    Copy these steps for my AI assistant
                  </Button>
                )}
              </div>
            )}

          </div>
        )}

        {(status?.source === 'claude' || status?.source === 'chatgpt') && (
          <Button variant="outline" size="sm" onClick={handleDisconnectProvider} disabled={changingConnection}>
            Disconnect {SOURCE_LABELS[status.source]}
          </Button>
        )}

        {status?.source === 'ical' ? (
          <Button variant="outline" size="sm" onClick={handleDisconnect} disabled={changingConnection}>
            Remove link
          </Button>
        ) : (
          <details className="text-sm">
            <summary className="cursor-pointer text-xs text-gray-500">Private Google Calendar link</summary>
            <div className="space-y-2 pt-2">
              <p className="text-xs text-gray-500">
                In Google Calendar open Settings → your calendar → Integrate calendar and copy the{' '}
                <b>Secret address in iCal format</b>. Some companies disable this option. The link stays on this computer. Anyone with the link can read your calendar, so keep it private. Calendar changes can take a few hours to appear.
              </p>
              <div className="flex gap-2">
                <Input
                  type="password"
                  autoComplete="off"
                  placeholder="https://calendar.google.com/calendar/ical/…/basic.ics"
                  value={linkInput}
                  onChange={e => setLinkInput(e.target.value)}
                />
                <Button size="sm" onClick={handleConnect} disabled={changingConnection || !linkInput.trim()}>
                  {connecting ? 'Checking…' : 'Connect'}
                </Button>
              </div>
            </div>
          </details>
        )}
      </div>

        </>
      )}

      {section === 'record' && (
        <>
      <div className="flex items-center justify-between p-4 border rounded-lg">
        <div className="flex-1 pr-4">
          <div className="font-medium">When I join a meeting</div>
          <div className="text-sm text-gray-600">
            Automatic transcribing stops when the call ends or a few minutes after the meeting&apos;s end time.
          </div>
        </div>
        <Select value={mode} onValueChange={handleModeChange}>
          <SelectTrigger className="w-[200px]">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            {(Object.keys(MODE_LABELS) as CalendarRecordMode[]).map(m => (
              <SelectItem key={m} value={m}>
                {MODE_LABELS[m]}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
      </div>


      <div className="flex items-center justify-between p-4 border rounded-lg">
        <div className="flex-1 pr-4">
          <div className="font-medium">Stop when nobody is talking</div>
          <div className="text-sm text-gray-600">
            Ends and saves the meeting after this long with no speech in the transcript. Never while paused.
          </div>
        </div>
        <Select value={silenceMinutes} onValueChange={handleSilenceChange}>
          <SelectTrigger className="w-[200px]">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            {[['0', 'Never'], ['3', 'After 3 minutes'], ['5', 'After 5 minutes'], ['10', 'After 10 minutes'], ['15', 'After 15 minutes'], ['30', 'After 30 minutes']].map(([v, label]) => (
              <SelectItem key={v} value={v}>
                {label}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
      </div>


      <div className="p-4 border rounded-lg space-y-2">
        <div className="font-medium">Never treat these apps as a meeting</div>
        <div className="text-sm text-gray-600">
          Comma-separated app names (for example Discord, FaceTime). Using the microphone in these apps won&apos;t offer to take notes.
        </div>
        <div className="flex gap-2">
          <Input
            placeholder="Discord, FaceTime"
            value={ignoredText}
            onChange={e => setIgnoredText(e.target.value)}
            onKeyDown={e => e.key === 'Enter' && saveIgnoredApps()}
          />
          <Button size="sm" variant="outline" onClick={saveIgnoredApps}>
            Save
          </Button>
        </div>
      </div>

        </>
      )}
    </div>
  );
}
