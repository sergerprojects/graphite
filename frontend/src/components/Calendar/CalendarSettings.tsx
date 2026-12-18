'use client';

import { useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { toast } from 'sonner';
import { disable, enable, isEnabled } from '@tauri-apps/plugin-autostart';
import { Switch } from '@/components/ui/switch';
import { usePlatform } from '@/hooks/usePlatform';
import { ChatProviderConnection, useChatProviderConnection } from '@/components/AI/ChatProviderConnection';
import { type ChatProvider } from '@/lib/chat';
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
  type AppleCalendarChoice,
  type CalendarCheckReport,
  CALENDAR_SETUP_PROMPT,
  CalendarRecordMode,
  CalendarStatus,
  CalendarCheck,
  calendarCheckAsText,
  describeCalendarCheck,
  connectChatGptCalendar,
  connectCalendar,
  connectAppleCalendar,
  listAppleCalendars,
  getCalendarRecordMode,
  getCalendarStatus,
  setCalendarSource,
  getIgnoredApps,
  getSilenceStopMinutes,
  setSilenceStopMinutes,
  setIgnoredApps,
  setCalendarIcalUrl,
  setCalendarRecordMode,
} from '@/lib/calendar';

const SOURCE_LABELS = {
  apple: 'Apple Calendar',
  chatgpt: 'Google Calendar through ChatGPT',
  ical: 'a private calendar link',
  claude: 'Google Calendar through Claude',
  google: 'Google Calendar (existing sign-in)',
};

const MODE_LABELS: Record<CalendarRecordMode, string> = {
  off: 'Off',
  prompt: 'Ask me',
  auto: 'Start automatically',
};

function CalendarConnectorSetup({ provider }: { provider: ChatProvider }) {
  const connection = useChatProviderConnection(provider);
  return <ChatProviderConnection provider={provider} connection={connection} />;
}

export type CalendarConnectionState = {
  connected: boolean;
  busy: boolean;
  needsVerification?: boolean;
};

/** One slice of the calendar and auto-record settings: launch at login, calendar connection, or auto-record rules. */
export function CalendarSettings({
  section,
  onConnectionChange,
}: {
  section: 'login' | 'calendar' | 'record';
  onConnectionChange?: (state: CalendarConnectionState) => void;
}) {
  const platform = usePlatform();
  const [appleBusy, setAppleBusy] = useState(false);
  const [appleChoices, setAppleChoices] = useState<AppleCalendarChoice[] | null>(null);
  const [appleSelection, setAppleSelection] = useState('');
  const [appleError, setAppleError] = useState<string>();
  const [status, setStatus] = useState<CalendarStatus | null>(null);
  const [mode, setMode] = useState<CalendarRecordMode>('prompt');
  const [route, setRoute] = useState<'apple' | 'google' | null>(null);
  const [launchAtLogin, setLaunchAtLogin] = useState<boolean | null>(null);
  const [meetingAlert, setMeetingAlert] = useState<boolean | null>(null);
  const [connectingChatGpt, setConnectingChatGpt] = useState(false);
  const [chatGptSetupOpen, setChatGptSetupOpen] = useState(false);
  const [claudeSetupOpen, setClaudeSetupOpen] = useState(false);
  const [ignoredText, setIgnoredText] = useState('');
  const [sourceBusy, setSourceBusy] = useState(false);
  const [check, setCheck] = useState<CalendarCheck | null>(null);
  const [report, setReport] = useState<CalendarCheckReport | null>(null);
  const [checking, setChecking] = useState(false);
  const browser = useRef<(() => void) | null>(null);
  const [waiting, setWaiting] = useState<ChatProvider | null>(null);
  const [browserError, setBrowserError] = useState<string | null>(null);
  useEffect(() => () => { browser.current?.(); }, [section]);
  const cancelBrowser = () => {
    browser.current?.();
    setWaiting(null);
    setBrowserError(null);
  };
  const [silenceMinutes, setSilenceMinutes] = useState('10');

  useEffect(() => {
    if (section === 'login') {
      isEnabled().then(setLaunchAtLogin).catch(() => setLaunchAtLogin(null));
      invoke<boolean>('get_meeting_alert').then(setMeetingAlert).catch(() => setMeetingAlert(null));
    }
    if (section === 'record') {
      getIgnoredApps().then(apps => setIgnoredText(apps.join(', ')));
      getSilenceStopMinutes().then(m => setSilenceMinutes(String(m)));
    }
  }, [section]);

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
    if (section === 'calendar') getCalendarStatus().then(next => { if (active) setStatus(next); });
    if (section === 'record') getCalendarRecordMode().then(next => { if (active) setMode(next); });
    return () => { active = false; };
  }, [section]);

  const refreshStatus = async () => setStatus(await getCalendarStatus());

  const clearCheck = () => {
    cancelBrowser();
    setCheck(null);
    setReport(null);
  };

  const copyForAssistant = (text: string) => {
    navigator.clipboard.writeText(text).then(
      () => toast.success('Copied for your assistant'),
      () => toast.error('Could not copy'),
    );
  };

  const handleDisconnectProvider = async () => {
    cancelBrowser();
    setSourceBusy(true);
    try {
      setStatus(await setCalendarSource('google'));
      clearCheck();
    } catch (error) {
      toast.error('Could not switch', { description: String(error) });
    } finally {
      setSourceBusy(false);
    }
  };

  const handleConnectChatGpt = async () => {
    setConnectingChatGpt(true);
    clearCheck();
    try {
      const next = await connectChatGptCalendar();
      setStatus(next);
      setReport({
        source: 'chatgpt',
        verification: next.verification ?? (next.reason ? { state: 'refresh_failed' } : null),
      });
      if (next.reason || next.verification?.state === 'refresh_failed') setChatGptSetupOpen(true);
    } catch {
      setReport({ source: 'chatgpt', verification: { state: 'refresh_failed' } });
      setChatGptSetupOpen(true);
    } finally {
      setConnectingChatGpt(false);
    }
  };

  const handleConnectClaude = async () => {
    setChecking(true);
    clearCheck();
    try {
      const result = await connectCalendar();
      setCheck(result);
      setReport({ source: 'claude', diagnosis: result.state, verification: result.verification });
      if (!result.ok) setClaudeSetupOpen(true);
      await refreshStatus();
    } catch {
      setReport({ source: 'claude', verification: { state: 'refresh_failed' } });
      setClaudeSetupOpen(true);
    } finally {
      setChecking(false);
    }
  };

  const handleRemoveCalendarLink = async () => {
    setSourceBusy(true);
    try {
      setStatus(await setCalendarIcalUrl(null));
      clearCheck();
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

  const chooseAppleCalendar = async () => {
    setAppleBusy(true);
    setAppleError(undefined);
    try {
      const calendars = await listAppleCalendars();
      setAppleChoices(calendars);
      setAppleSelection('');
    } catch (error) {
      setAppleError(String(error));
    } finally {
      setAppleBusy(false);
    }
  };

  const handleConnectAppleCalendar = async (id?: string) => {
    setAppleBusy(true);
    setAppleError(undefined);
    clearCheck();
    try {
      const next = await connectAppleCalendar(id);
      setStatus(next);
      setReport({
        source: 'apple',
        verification: next.verification ?? (next.reason ? { state: 'refresh_failed' } : null),
      });
      if (next.enabled && next.source === 'apple' && !next.reason &&
        next.verification?.state !== 'refresh_failed' && next.verification?.state !== 'superseded') {
        setAppleChoices(null);
      }
    } catch {
      setReport({ source: 'apple', verification: { state: 'refresh_failed' } });
    } finally {
      setAppleBusy(false);
    }
  };

  const changingConnection = connectingChatGpt || checking || sourceBusy || appleBusy;
  // Register before launching the browser so a fast app switch is not missed.
  // Only the selected provider gets a single check, never every window focus.
  const openConnector = async (provider: ChatProvider) => {
    if (changingConnection) return;
    clearCheck();
    const url = provider === 'chatgpt'
      ? 'https://chatgpt.com/apps/google-calendar/connector_947e0d954944416db111db556030eea6'
      : 'https://claude.ai/settings/connectors';
    let left = false;
    const onBlur = () => { left = true; };
    const onFocus = () => {
      if (!left || browser.current !== cleanup) return;
      cleanup();
      void (provider === 'chatgpt' ? handleConnectChatGpt() : handleConnectClaude());
    };
    function cleanup() {
      window.removeEventListener('blur', onBlur);
      window.removeEventListener('focus', onFocus);
      if (browser.current === cleanup) browser.current = null;
    }
    browser.current = cleanup;
    window.addEventListener('blur', onBlur);
    window.addEventListener('focus', onFocus);
    setWaiting(provider);
    try {
      await invoke('open_external', { url });
    } catch {
      if (browser.current !== cleanup) return;
      cancelBrowser();
      setBrowserError('Couldn’t open your browser. Open Google Calendar in your assistant’s connections, then check again here.');
    }
  };

  const calendarRoute = platform === 'macos' ? route ?? (status?.source === 'apple' ? 'apple' : 'google') : 'google';
  const calendarConnected = status?.enabled === true && !status.reason;
  const displayedReport: CalendarCheckReport | null = report?.verification?.state === 'verified'
    && (report.source !== status?.source || !status.enabled || status.reason || (report.source === 'claude' && !check?.ok))
    ? { source: report.source, verification: { state: 'superseded' } }
    : report;
  const checkDescription = displayedReport ? describeCalendarCheck(displayedReport) : null;
  const needsVerification = Boolean(waiting || (displayedReport && (!calendarConnected || displayedReport.source === status?.source) && !checkDescription?.verified));

  useEffect(() => {
    onConnectionChange?.({ connected: calendarConnected, busy: changingConnection, needsVerification });
  }, [onConnectionChange, calendarConnected, changingConnection, needsVerification]);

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
        <div className="space-y-3 rounded-lg border bg-gray-50 p-4">
          {status === null && <p role="status" className="text-sm text-gray-600">Checking calendar connection…</p>}
          {status?.enabled && (
            <div role="status" className="space-y-1 break-words text-sm">
              <p className="font-medium">{`Using ${status.source ? SOURCE_LABELS[status.source] : 'your calendar connection'}`}</p>
              {status.reason && <p className="text-amber-900">{status.reason}</p>}
            </div>
          )}
          {!status?.enabled && status?.source && status.reason && (
            <p role="alert" className="break-words text-sm text-amber-900">{status.reason}</p>
          )}

          {platform === 'macos' && status?.source !== 'ical' && (
            <div role="group" aria-label="Calendar connection" className="grid gap-2 sm:grid-cols-2">
              <Button type="button" variant="outline" aria-pressed={calendarRoute === 'google'} onClick={() => setRoute('google')}
                disabled={changingConnection || status === null}
                className="h-auto flex-col items-start whitespace-normal px-3 py-2 text-left aria-pressed:border-gray-700">
                Google Calendar
                <span className="text-xs font-normal text-gray-600">Connect through ChatGPT or Claude</span>
              </Button>
              <Button type="button" variant="outline" aria-pressed={calendarRoute === 'apple'} onClick={() => { cancelBrowser(); setRoute('apple'); }}
                disabled={changingConnection || status === null}
                className="h-auto flex-col items-start whitespace-normal px-3 py-2 text-left aria-pressed:border-gray-700">
                Calendar on this Mac
                <span className="text-xs font-normal text-gray-600">Use a synced calendar</span>
              </Button>
            </div>
          )}

          {calendarRoute === 'apple' && status?.source !== 'ical' && (
            <div className="space-y-2 rounded-lg border p-3">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="min-w-0 flex-1 text-sm">
                  <p className="text-xs text-gray-600">
                    Choose a calendar synced to this Mac. To add your work Google account, go to System Settings → Internet Accounts and turn on Calendars. You can keep using Google Calendar in your browser.
                  </p>
                </div>
                {status?.source === 'apple' && (
                  <Button size="sm" variant="outline" onClick={() => void handleConnectAppleCalendar()} disabled={changingConnection}>
                    Check this calendar
                  </Button>
                )}
                <Button size="sm" onClick={() => void chooseAppleCalendar()} disabled={changingConnection || status === null}>
                  {appleBusy ? 'Checking…' : 'Choose a calendar'}
                </Button>
              </div>
              {appleChoices && (
                appleChoices.length === 0 ? (
                  <p className="text-xs text-gray-600">No calendars found. Check that Calendars is enabled for your account in System Settings.</p>
                ) : (
                  <div className="flex flex-wrap gap-2">
                    <select aria-label="Apple calendar to read" value={appleSelection} onChange={event => setAppleSelection(event.target.value)}
                      className="min-w-0 flex-1 rounded border bg-white px-2 text-sm" disabled={changingConnection}>
                      <option value="">Choose a calendar</option>
                      {appleChoices.map(choice => (
                        <option key={choice.id} value={choice.id}>{choice.name}{choice.account ? ` · ${choice.account}` : ''}</option>
                      ))}
                    </select>
                    <Button size="sm" disabled={!appleSelection || changingConnection} onClick={() => void handleConnectAppleCalendar(appleSelection)}>Use this calendar</Button>
                  </div>
                )
              )}
              {appleError && <p role="alert" className="text-xs text-amber-900">{appleError}</p>}
            </div>
          )}

          {calendarRoute === 'google' && status?.source !== 'ical' && (
            <div className="space-y-3">
              <p className="text-xs text-gray-600">Choose one account for Google Calendar. Your meeting AI stays the same. Already connected? Use the account button to check Coming up.</p>
              <div className="rounded-lg border p-3">
                <div className="flex flex-wrap items-center justify-between gap-3">
                  <div className="min-w-0 flex-1 text-sm text-gray-700">
                    <div className="font-medium">ChatGPT</div>
                    <p className="text-xs text-gray-600">Reads calendar events without model calls.</p>
                    <div className="mt-2 flex flex-wrap items-center gap-x-3 gap-y-1 text-xs">
                      <button type="button" disabled={changingConnection || !status} className="font-medium underline"
                        onClick={() => void openConnector('chatgpt')}>Connect Google Calendar in ChatGPT ↗</button>
                      <button type="button" aria-expanded={chatGptSetupOpen} disabled={changingConnection}
                        className="underline" onClick={() => { cancelBrowser(); setChatGptSetupOpen(v => !v); }}>
                        ChatGPT sign-in
                      </button>
                    </div>
                    {chatGptSetupOpen && <CalendarConnectorSetup provider="chatgpt" />}
                  </div>
                  <Button size="sm" onClick={handleConnectChatGpt} disabled={changingConnection || status === null}>
                    {connectingChatGpt ? 'Checking…' : status?.source === 'chatgpt' ? 'Check ChatGPT' : 'Use ChatGPT'}
                  </Button>
                </div>
              </div>

              <div className="space-y-3 rounded-lg border p-3">
                <div className="flex flex-wrap items-center justify-between gap-3">
                  <div className="text-sm text-gray-700">
                    <div className="font-medium">Claude</div>
                    <p className="text-xs text-gray-600">Uses Haiku and counts toward your Claude usage.</p>
                    <div className="mt-2 flex flex-wrap items-center gap-x-3 gap-y-1 text-xs">
                      <button type="button" disabled={changingConnection || !status} className="font-medium underline"
                        onClick={() => void openConnector('claude')}>Connect Google Calendar in Claude ↗</button>
                      <button type="button" aria-expanded={claudeSetupOpen} disabled={changingConnection}
                        className="underline" onClick={() => { cancelBrowser(); setClaudeSetupOpen(v => !v); }}>
                        Claude sign-in
                      </button>
                    </div>
                    {claudeSetupOpen && <CalendarConnectorSetup provider="claude" />}
                  </div>
                  <Button size="sm" onClick={handleConnectClaude} disabled={changingConnection || status === null}>
                    {checking ? 'Checking…' : status?.source === 'claude' ? 'Check Claude' : 'Use Claude'}
                  </Button>
                </div>

              </div>
            </div>
          )}

          {waiting && (
            <div className="flex flex-wrap items-center gap-2 text-sm" role="status">
              <p className="min-w-0 flex-1">Choose Google Calendar in {waiting === 'chatgpt' ? 'ChatGPT' : 'Claude'} and approve your work account. Graphite will check Coming up when you return.</p>
              <Button type="button" size="sm" variant="outline" onClick={cancelBrowser}>Cancel</Button>
            </div>
          )}
          {browserError && <p role="alert" className="text-sm text-amber-900">{browserError}</p>}
          {displayedReport && checkDescription && !changingConnection && (
            <div
              role="status"
              className={`space-y-2 rounded-md border p-3 text-sm ${checkDescription.verified ? 'border-green-200 bg-green-50 text-green-800' : 'border-amber-200 bg-amber-50 text-amber-900'}`}
            >
              <p className="font-medium">{checkDescription.title}</p>
              <p>{checkDescription.detail}</p>
              {check && !displayedReport.verification && !check.ok && (
                <>
                  <p>{check.message}</p>
                  {check.steps.length > 0 && (
                    <ol className="list-decimal space-y-1 pl-5 text-xs">
                      {check.steps.map(step => <li key={step}>{step}</li>)}
                    </ol>
                  )}
                </>
              )}
              <Button size="sm" variant="outline" onClick={() => copyForAssistant(calendarCheckAsText(displayedReport))}>
                Copy calendar check for my assistant
              </Button>
            </div>
          )}

          <div className="flex flex-wrap gap-2">
            <Button size="sm" variant="outline" onClick={() => copyForAssistant(CALENDAR_SETUP_PROMPT)}>
              Copy calendar setup prompt
            </Button>
            {(status?.source === 'claude' || status?.source === 'chatgpt' || status?.source === 'apple') && (
              <Button variant="outline" size="sm" onClick={handleDisconnectProvider} disabled={changingConnection}>
                Disconnect {SOURCE_LABELS[status.source]}
              </Button>
            )}
            {status?.source === 'ical' && (
              <Button variant="outline" size="sm" onClick={handleRemoveCalendarLink} disabled={changingConnection}>
                Remove existing calendar link
              </Button>
            )}
          </div>
        </div>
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
