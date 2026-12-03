//! Auto-record: when the mic says "joined a call", match it to a calendar
//! video meeting and (per `calendar_record_mode`) start recording, prompt, or
//! do nothing. Automatic stops require call-exit evidence or sustained quiet
//! with reliable mic inactivity. Calendar timing alone cannot end a recording.
//!
//! Start goes through the frontend's normal start path (event
//! `calendar-record-request`); stop goes through the tray's stop path so the
//! frontend save flow (`recording-stop-complete`) runs exactly as for a
//! manual stop.

use chrono::{DateTime, Duration, Local, Utc};
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::{atomic::{AtomicBool, Ordering}, Mutex};
use tauri::{AppHandle, Emitter, Runtime, Wry};
use tauri_plugin_store::StoreExt;
use tokio_util::sync::CancellationToken;

use super::mic_activity::{self, MicDebounce, MicSample};
use super::poller::{notify, MEETING_STARTING_EVENT};
use super::{CalendarEvent, STATE};
use crate::capture::{leave, trace::{self, StopTrigger}};

/// Frontend: start a recording (payload `{ event: CalendarEvent | null, title }`).
pub const RECORD_REQUEST_EVENT: &str = "calendar-record-request";
/// The user is in the call for this event; any "start the meeting" prompt is moot.
pub const MEETING_JOINED_EVENT: &str = "calendar-meeting-joined";
/// Frontend: ask "Record this call?" (payload `{ title }`).
pub const ADHOC_CALL_EVENT: &str = "calendar-adhoc-call";

const SAMPLE_INTERVAL_SECS: u64 = 2;
/// Event matches a join when now is in [start - 5min, end + 5min].
const MATCH_SLACK: Duration = Duration::minutes(5);
/// Unmatched call: prompt after the mic has been active this long.
const ADHOC_PROMPT_AFTER: Duration = Duration::seconds(20);
/// A quiet auto-started recording can stop this long after its event ends.
const AUTO_STOP_AFTER_END: Duration = Duration::minutes(10);
/// Forget an auto-start request if recording hasn't begun within this.
const START_CONFIRM_TIMEOUT: Duration = Duration::seconds(90);
/// Only a near-term rejoin during the same scheduled slot can resume recording.
const RECONNECT_WINDOW: Duration = Duration::minutes(5);

const STORE_FILE: &str = "recording_preferences.json";
const STORE_KEY: &str = "calendar_record_mode";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum RecordMode {
    Off,
    #[default]
    Prompt,
    Auto,
}

impl RecordMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "off" => Some(Self::Off),
            "prompt" => Some(Self::Prompt),
            "auto" => Some(Self::Auto),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Prompt => "prompt",
            Self::Auto => "auto",
        }
    }
}

static MODE: Lazy<std::sync::RwLock<RecordMode>> = Lazy::new(|| std::sync::RwLock::new(RecordMode::default()));
static CANCEL: Lazy<CancellationToken> = Lazy::new(CancellationToken::new);
static CHECKING_RECONNECT: AtomicBool = AtomicBool::new(false);
static RECONNECT_REQUEST: Mutex<Option<ResumeRequest>> = Mutex::new(None);

/// Keep Chrome's call watcher awake while there is a reconnect to verify.
pub(crate) fn watches_for_reconnect() -> bool {
    CHECKING_RECONNECT.load(Ordering::Relaxed)
        || RECONNECT_REQUEST.lock().is_ok_and(|request| {
            request.as_ref().is_some_and(|request| Utc::now() < request.reconnect.expires_at)
        })
}

fn current_mode() -> RecordMode {
    MODE.read().map(|m| *m).unwrap_or_default()
}

fn load_mode<R: Runtime>(app: &AppHandle<R>) -> RecordMode {
    app.store(STORE_FILE)
        .ok()
        .and_then(|store| store.get(STORE_KEY))
        .and_then(|v| v.as_str().and_then(RecordMode::parse))
        .unwrap_or_default()
}

const IGNORED_KEY: &str = "ignored_apps";

fn load_ignored_apps<R: Runtime>(app: &AppHandle<R>) -> Vec<String> {
    app.store(super::ical::STORE_FILE)
        .ok()
        .and_then(|st| st.get(IGNORED_KEY))
        .and_then(|v| serde_json::from_value::<Vec<String>>(v).ok())
        .unwrap_or_default()
}

/// Apps whose microphone use never counts as "joined a call".
#[tauri::command]
pub async fn get_ignored_apps<R: Runtime>(app: AppHandle<R>) -> Vec<String> {
    load_ignored_apps(&app)
}

#[tauri::command]
pub async fn set_ignored_apps<R: Runtime>(app: AppHandle<R>, apps: Vec<String>) -> Result<(), String> {
    let cleaned: Vec<String> = apps.iter().map(|a| a.trim().to_string()).filter(|a| !a.is_empty()).collect();
    let store = app.store(super::ical::STORE_FILE).map_err(|e| format!("Failed to access store: {}", e))?;
    store.set(IGNORED_KEY, serde_json::json!(cleaned));
    store.save().map_err(|e| format!("Failed to save store: {}", e))?;
    mic_activity::set_user_ignored(&cleaned);
    Ok(())
}

#[tauri::command]
pub async fn get_calendar_record_mode<R: Runtime>(app: AppHandle<R>) -> String {
    let mode = load_mode(&app);
    if let Ok(mut m) = MODE.write() {
        *m = mode;
    }
    mode.as_str().to_string()
}

#[tauri::command]
pub async fn set_calendar_record_mode<R: Runtime>(app: AppHandle<R>, mode: String) -> Result<(), String> {
    let parsed = RecordMode::parse(&mode).ok_or_else(|| format!("invalid mode: {}", mode))?;
    let store = app.store(STORE_FILE).map_err(|e| format!("Failed to access store: {}", e))?;
    store.set(STORE_KEY, serde_json::json!(parsed.as_str()));
    store.save().map_err(|e| format!("Failed to save store: {}", e))?;
    if let Ok(mut m) = MODE.write() {
        *m = parsed;
    }
    log::info!("Calendar: record mode set to {}", parsed.as_str());
    Ok(())
}

// ---------------------------------------------------------------------------
// Pure decision logic (unit tested)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum Action {
    /// Start recording this event now (mode auto).
    AutoStart(CalendarEvent),
    /// Rejoin the same invite after a confirmed automatic mic-loss stop.
    Resume(CalendarEvent, Reconnect),
    /// Show the regular "meeting starting" prompt (mode prompt).
    PromptEvent(CalendarEvent),
    /// Unmatched call: ask "Record this call?".
    PromptAdhoc,
    /// Stop a recording this logic started.
    AutoStop { title: String, reason: StopTrigger },
}

#[derive(Debug, Clone)]
struct AutoSession {
    event_id: String,
    title: String,
    event_end: DateTime<Utc>,
    requested_at: DateTime<Utc>,
    confirmed: bool,
    awaiting_resume_claim: bool,
}

#[derive(Debug, Clone, PartialEq)]
struct Reconnect {
    event_id: String,
    room: String,
    expires_at: DateTime<Utc>,
}

impl Reconnect {
    fn matches_room(&self, call: Option<&leave::LiveMeet>) -> bool {
        call.and_then(|call| call.room.as_deref()) == Some(self.room.as_str())
    }

    fn event_at<'a>(&self, events: &'a [CalendarEvent], now: DateTime<Utc>) -> Option<&'a CalendarEvent> {
        // An overlapping invite may reuse the same Meet room. The room only
        // confirms the original calendar slot when that match is unique.
        let mut active = events.iter().filter(|event| {
            event.video_url.as_deref().and_then(leave::meet_room) == Some(self.room.as_str())
                && event.bounds().is_some_and(|(start, end)| start <= now && now < end)
        });
        let event = active.next()?;
        (event.id == self.event_id && active.next().is_none()).then_some(event)
    }
}

struct ResumeRequest {
    reconnect: Reconnect,
    claimed: bool,
}

impl ResumeRequest {
    fn claim(&mut self, event_id: &str, now: DateTime<Utc>, live: Option<&leave::LiveMeet>, events: &[CalendarEvent]) -> bool {
        if self.claimed || self.reconnect.event_id != event_id || now >= self.reconnect.expires_at
            || !self.reconnect.matches_room(live) || self.reconnect.event_at(events, now).is_none()
        {
            return false;
        }
        self.claimed = true;
        true
    }

    fn confirms(&self, event: Option<&CalendarEvent>) -> bool {
        self.claimed && event.is_some_and(|event| event.id == self.reconnect.event_id)
    }
}

struct TickInput<'a> {
    pub now: DateTime<Utc>,
    pub mode: RecordMode,
    /// Debounced "in a call" level.
    pub joined: bool,
    /// Continuous raw mic-active time (None when idle).
    pub mic_active_for: Option<Duration>,
    pub is_recording: bool,
    pub can_stop_quiet_call: bool,
    /// Affirmative Meet room evidence, only while another process has the mic.
    pub reconnect_call: Option<&'a leave::LiveMeet>,
    pub confirmed_resume_event_id: Option<&'a str>,
    pub events: &'a [CalendarEvent],
    /// Event ids recorded/dismissed elsewhere this session.
    pub excluded: &'a HashSet<String>,
}

#[derive(Debug, Default)]
struct AutoRecorder {
    handled: HashSet<String>,
    adhoc_done: bool,
    session: Option<AutoSession>,
    reconnect: Option<Reconnect>,
}

/// Video event whose [start-5min, end+5min] contains now; closest start wins. When the call
/// on screen names itself (a Meet tab titled "Meet - <meeting>"), the event with that
/// name wins over the others: that is how a double-booked slot picks the right meeting.
pub fn matching_event(events: &[CalendarEvent], now: DateTime<Utc>) -> Option<&CalendarEvent> {
    pick_event(events, now, super::call_title().as_deref())
}

pub fn pick_event<'a>(events: &'a [CalendarEvent], now: DateTime<Utc>, call_title: Option<&str>) -> Option<&'a CalendarEvent> {
    pick_from(events.iter(), now, call_title)
}

fn pick_from<'a>(events: impl Iterator<Item = &'a CalendarEvent>, now: DateTime<Utc>, call_title: Option<&str>) -> Option<&'a CalendarEvent> {
    let named = |e: &CalendarEvent| call_title.map(|t| e.summary.trim().eq_ignore_ascii_case(t.trim())).unwrap_or(false);
    events
        .filter(|e| e.video_url.is_some())
        .filter_map(|e| e.bounds().map(|b| (e, b)))
        .filter(|(_, (s, end))| *s - MATCH_SLACK <= now && now <= *end + MATCH_SLACK)
        // Concurrent events: the one the call is titled after, then ones with other people on
        // the invite, then the closest start (to the minute), then the smaller meeting (a 1:1
        // over a broadcast you were merely invited to).
        .min_by_key(|(e, (s, _))| {
            let others = e.attendees.iter().filter(|a| !a.is_self).count();
            (!named(e), others == 0, (*s - now).num_seconds().abs() / 120, e.attendees.len())
        })
        .map(|(e, _)| e)
}

/// Frontend: "B is starting, switch from A?" (payload `{ event, from }`), in Ask-me mode.
pub const HOP_PROMPT_EVENT: &str = "calendar-meeting-hop";
/// Move on only when the call on screen identifies a later, different meeting.
fn hop_target<'a>(
    events: &'a [CalendarEvent],
    current: &CalendarEvent,
    excluded: &HashSet<String>,
    now: DateTime<Utc>,
    call: &leave::LiveMeet,
) -> Option<&'a CalendarEvent> {
    let candidates = events.iter().filter(|event| {
        event.id != current.id && !excluded.contains(&event.id)
    });
    let next = if let Some(active_room) = call.room.as_ref() {
        let same_room = |event: &CalendarEvent| {
            event.video_url.as_deref().and_then(leave::meet_room) == Some(active_room.as_str())
        };
        if same_room(current) {
            return None;
        }
        pick_from(candidates.filter(|event| same_room(event)), now, Some(&call.title))?
    } else {
        let named = |event: &CalendarEvent| event.summary.trim().eq_ignore_ascii_case(call.title.trim());
        if named(current) {
            return None;
        }
        pick_from(candidates.filter(|event| named(event)), now, Some(&call.title))?
    };
    let (current_start, _) = current.bounds()?;
    let (next_start, _) = next.bounds()?;
    (next_start > current_start).then_some(next)
}

/// Default name for an unmatched call.
pub fn adhoc_title<Tz: chrono::TimeZone>(now: &DateTime<Tz>) -> String
where
    Tz::Offset: std::fmt::Display,
{
    format!("Call {}", now.format("%H:%M"))
}

/// How long it must also have been quiet (no transcript line) before a released mic ends the meeting.
const CALL_OVER_QUIET_SECS: i64 = 45;

/// The app that was using the mic (Slack huddle, Zoom, Teams, a phone app...) let go of it and
/// it has been quiet since: the call is over, whoever started the recording. Needs the call to
/// have been seen during this recording, so a meeting in a room (no call app) is never stopped
/// by this.
pub fn should_stop_after_call(recording: bool, paused: bool, call_seen: bool, call_still_joined: bool, silent_secs: i64) -> bool {
    recording && !paused && call_seen && !call_still_joined && silent_secs >= CALL_OVER_QUIET_SECS
}

impl AutoRecorder {
    /// A recording for `event` was just started by a hop: treat it like an auto-start (it ends when
    /// you leave the call or the slot is over), and never start it a second time.
    fn adopt(&mut self, event: &CalendarEvent, now: DateTime<Utc>) {
        self.handled.insert(event.id.clone());
        self.session = Some(AutoSession {
            event_id: event.id.clone(),
            title: event.summary.clone(),
            event_end: event.bounds().map(|(_, e)| e).unwrap_or(now),
            requested_at: now,
            confirmed: false,
            awaiting_resume_claim: false,
        });
    }

    #[cfg(test)]
    fn is_auto_session(&self) -> bool {
        self.session.is_some()
    }

    /// Called only after this stop won finalization and requested the regular save.
    fn note_mic_loss_stop(&mut self, event: Option<&CalendarEvent>, stopped_at: DateTime<Utc>, mode: RecordMode) {
        let Some(session) = self.session.take().filter(|session| session.confirmed) else { return };
        let Some(event) = event.filter(|event| event.id == session.event_id && mode == RecordMode::Auto) else { return };
        let Some((start, end)) = event.bounds() else { return };
        if stopped_at < start || stopped_at >= end {
            return;
        }
        let Some(room) = event.video_url.as_deref().and_then(leave::meet_room) else { return };
        self.reconnect = Some(Reconnect {
            event_id: event.id.clone(),
            room: room.to_owned(),
            expires_at: (stopped_at + RECONNECT_WINDOW).min(end),
        });
    }

    fn try_resume(&mut self, input: &TickInput) -> Option<Action> {
        let reconnect = self.reconnect.as_ref()?;
        // Another recording or a confirmed different call cancels the old rejoin.
        if input.is_recording || input.mode != RecordMode::Auto || input.now >= reconnect.expires_at
            || input.reconnect_call.is_some_and(|call| call.room.is_some() && !reconnect.matches_room(Some(call)))
        {
            self.reconnect = None;
            return None;
        }
        if !input.joined || !reconnect.matches_room(input.reconnect_call) {
            return None;
        }
        let event = reconnect.event_at(input.events, input.now)?;
        let mut reconnect = self.reconnect.take()?;
        reconnect.expires_at = reconnect.expires_at.min(input.now + START_CONFIRM_TIMEOUT);
        self.adopt(event, input.now);
        if let Some(session) = self.session.as_mut() {
            session.awaiting_resume_claim = true;
        }
        Some(Action::Resume(event.clone(), reconnect))
    }

    fn tick(&mut self, i: &TickInput) -> Vec<Action> {
        let mut out = Vec::new();

        // 1. Track / stop our own auto-started recording.
        if let Some(mut s) = self.session.take() {
            let keep = if !s.confirmed {
                if i.is_recording {
                    s.confirmed = !s.awaiting_resume_claim || i.confirmed_resume_event_id == Some(s.event_id.as_str());
                    s.confirmed
                } else {
                    i.now - s.requested_at <= START_CONFIRM_TIMEOUT
                }
            } else {
                // Stopped by someone else (manual stop) -> forget it.
                i.is_recording
            };
            if keep && s.confirmed {
                if i.can_stop_quiet_call && i.now >= s.event_end + AUTO_STOP_AFTER_END {
                    out.push(Action::AutoStop { title: s.title.clone(), reason: StopTrigger::CalendarEnded });
                    return out;
                }
            }
            if keep {
                self.session = Some(s);
            }
        }

        if let Some(action) = self.try_resume(i) {
            return vec![action];
        }
        if self.reconnect.as_ref().is_some_and(|reconnect| reconnect.matches_room(i.reconnect_call)) {
            // The browser is in the original room but its calendar slot is
            // ambiguous. Do not restart under another invite in that room.
            return out;
        }

        // 2. Once-per-continuous-mic-session ad-hoc prompt.
        if i.mic_active_for.is_none() {
            self.adhoc_done = false;
        }

        if i.is_recording || self.session.is_some() || i.mode == RecordMode::Off || !i.joined {
            return out;
        }

        // 3. Joined: calendar match?
        let next_event = match i.reconnect_call.and_then(|call| call.room.as_deref()) {
            Some(room) => pick_from(
                i.events.iter().filter(|event| event.video_url.as_deref().and_then(leave::meet_room) == Some(room)),
                i.now,
                None,
            ),
            None => matching_event(i.events, i.now),
        };
        if let Some(ev) = next_event {
            // A call that belongs to a meeting never gets the ad-hoc prompt.
            self.adhoc_done = true;
            if self.handled.contains(&ev.id) || i.excluded.contains(&ev.id) {
                return out;
            }
            self.handled.insert(ev.id.clone());
            match i.mode {
                RecordMode::Auto => {
                    self.adopt(ev, i.now);
                    out.push(Action::AutoStart(ev.clone()));
                }
                RecordMode::Prompt => out.push(Action::PromptEvent(ev.clone())),
                RecordMode::Off => {}
            }
            return out;
        }

        // 4. No match (huddle / ad-hoc): never auto-start; prompt once after 20s.
        if !self.adhoc_done && i.mic_active_for.map_or(false, |d| d >= ADHOC_PROMPT_AFTER) {
            self.adhoc_done = true;
            out.push(Action::PromptAdhoc);
        }
        out
    }
}

// ---------------------------------------------------------------------------
// Runtime loop
// ---------------------------------------------------------------------------

pub fn stop() {
    CANCEL.cancel();
}

/// Spawn the mic watcher. No-op where mic activity can't be sampled.
pub fn start(app: AppHandle<Wry>) {
    if mic_activity::sample().is_none() {
        log::info!("Calendar: mic activity unavailable on this platform, auto-record off");
        return;
    }
    if let Ok(mut m) = MODE.write() {
        *m = load_mode(&app);
    }
    mic_activity::set_user_ignored(&load_ignored_apps(&app));
    tauri::async_runtime::spawn(async move {
        let cancel = CANCEL.clone();
        let mut debounce = MicDebounce::default();
        let mut recorder = AutoRecorder::default();
        let mut joined_told: HashSet<String> = HashSet::new();
        // Meetings already offered or switched to by "moving on", and when this recording began.
        let mut hop_told: HashSet<String> = HashSet::new();
        let mut rec_started: Option<DateTime<Utc>> = None;
        // A call app was holding the mic at some point during this recording.
        let mut call_seen = false;
        loop {
            tokio::select! {
                _ = cancel.cancelled() => break,
                _ = tokio::time::sleep(std::time::Duration::from_secs(SAMPLE_INTERVAL_SECS)) => {}
            }
            let now = Utc::now();
            let is_recording = crate::audio::recording_commands::is_recording().await;

            // Device-level fallback can't distinguish Graphite's own capture:
            // hold state while we record.
            let mic = mic_activity::sample();
            let transition = match mic {
                Some(MicSample::OtherProcesses(active)) => debounce.update(active, now),
                Some(MicSample::DeviceOnly(active)) if !is_recording => debounce.update(active, now),
                _ => None,
            };
            if let Some(t) = transition {
                log::info!("Calendar: mic {:?}", t);
            }

            if !is_recording {
                call_seen = false;
                rec_started = None;
            } else {
                rec_started.get_or_insert(now);
                if debounce.is_joined() {
                    call_seen = true;
                }
            }

            let resume_request = RECONNECT_REQUEST.lock().ok().and_then(|mut request| {
                if is_recording || current_mode() != RecordMode::Auto {
                    request.take()
                } else if request.as_ref().is_some_and(|request| now >= request.reconnect.expires_at) {
                    request.take();
                    trace::reconnect("request_expired");
                    None
                } else {
                    None
                }
            });
            let mut confirmed_resume = None;
            if let Some(request) = resume_request {
                if is_recording && request.claimed {
                    let associated = recording_event(rec_started).await;
                    if request.confirms(associated.as_ref()) {
                        trace::reconnect("recording_started");
                        confirmed_resume = Some(request.reconnect.event_id);
                    } else {
                        trace::reconnect("different_recording_started");
                    }
                } else if is_recording {
                    trace::reconnect("another_recording_started");
                } else {
                    trace::reconnect("auto_mode_disabled");
                }
            }

            let events = STATE.upcoming.read().await.clone();
            let excluded = STATE.excluded.lock().await.clone();

            // Already recording or already in the call: stop offering to start it.
            if is_recording {
                crate::meeting_alert::close_for(&app, None);
            } else if debounce.is_joined() {
                if let Some(ev) = matching_event(&events, now) {
                    crate::meeting_alert::close_for(&app, Some(&ev.id));
                    if joined_told.insert(ev.id.clone()) {
                        let _ = app.emit(MEETING_JOINED_EVENT, serde_json::json!({ "id": &ev.id }));
                    }
                }
            }

            // Only fresh Chrome evidence can identify the next room. An overlapping
            // calendar slot and an open mic can also mean the current call ran long.
            let live_call = leave::live_call();
            if is_recording && current_mode() != RecordMode::Off {
                if let (Some(cur), Some(call)) = (recording_event(rec_started).await, live_call.as_ref()) {
                    let target = hop_target(&events, &cur, &excluded, now, call).cloned();
                    if let Some(next) = target {
                        if hop_told.insert(next.id.clone()) {
                            if current_mode() == RecordMode::Auto {
                                if perform_hop(&app, &next, StopTrigger::CalendarSwitch).await {
                                    recorder.adopt(&next, Utc::now());
                                    continue;
                                }
                                hop_told.remove(&next.id);
                            } else {
                                log::info!("Calendar: offering to move on from {} to {}", cur.summary, next.summary);
                                let _ = app.emit(HOP_PROMPT_EVENT, serde_json::json!({ "event": &next, "from": &cur.summary }));
                                notify(&app, format!("{} is starting. Switch notes from {}? Open Graphite", next.summary, cur.summary)).await;
                            }
                        }
                    }
                }
            }

            let paused = crate::audio::recording_commands::is_recording_paused().await;
            let can_stop_quiet_call = mic == Some(MicSample::OtherProcesses(false))
                && !leave::has_live_call()
                && should_stop_after_call(is_recording, paused, true, debounce.is_joined(), super::silence::silent_secs());
            let was_waiting = recorder.reconnect.is_some();
            let mut actions = recorder.tick(&TickInput {
                now,
                mode: current_mode(),
                joined: debounce.is_joined(),
                mic_active_for: debounce.active_for(now),
                is_recording,
                can_stop_quiet_call,
                reconnect_call: if debounce.is_joined() && mic == Some(MicSample::OtherProcesses(true)) { live_call.as_ref() } else { None },
                confirmed_resume_event_id: confirmed_resume.as_deref(),
                events: &events,
                excluded: &excluded,
            });
            // Any recording, however it started (a huddle you chose to record, a Zoom you started
            // by hand): once the call app lets go of the mic and it has gone quiet, the call is over.
            if actions.is_empty() && can_stop_quiet_call && call_seen {
                call_seen = false;
                actions.push(Action::AutoStop { title: "this call (it ended)".to_string(), reason: StopTrigger::MicReleased });
            }
            if was_waiting && recorder.reconnect.is_none()
                && !actions.iter().any(|action| matches!(action, Action::Resume(_, _)))
            {
                trace::reconnect("waiting_ended");
            }
            for action in actions {
                if matches!(action, Action::AutoStop { reason: StopTrigger::MicReleased, .. }) {
                    let event = recording_event(rec_started).await;
                    if perform(&app, action).await {
                        recorder.note_mic_loss_stop(event.as_ref(), now, current_mode());
                        trace::reconnect(if recorder.reconnect.is_some() { "armed" } else { "not_eligible" });
                    }
                } else {
                    perform(&app, action).await;
                }
            }
            CHECKING_RECONNECT.store(recorder.reconnect.is_some(), Ordering::Relaxed);
        }
        CHECKING_RECONNECT.store(false, Ordering::Relaxed);
    });
}

/// Save the recording that is running, wait until it is saved, then start `event`. The save has to
/// finish first: it is what takes the old meeting's calendar link, so starting sooner would hand the
/// old recording the new meeting's name.
async fn perform_hop(app: &AppHandle<Wry>, event: &CalendarEvent, trigger: StopTrigger) -> bool {
    log::info!("Calendar: moving on to {} ({})", event.summary, event.id);
    let was_recording = crate::audio::recording_commands::is_recording().await;
    if was_recording {
        if let Err(e) = crate::tray::stop_recording_and_save(app, trigger).await {
            log::error!("Calendar: hop could not stop the old recording: {e}");
            return false;
        }
        // The page's save takes the old meeting's calendar link.
        let mut saved = false;
        for _ in 0..120 {
            if STATE.pending.lock().await.is_none() && STATE.attach_running.lock().await.is_none() {
                saved = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
        if !saved {
            log::warn!("Calendar: hop waiting for the previous save timed out");
            return false;
        }
    }
    STATE.excluded.lock().await.insert(event.id.clone());
    let payload = serde_json::json!({ "event": event, "title": &event.summary });
    if let Err(e) = app.emit(RECORD_REQUEST_EVENT, payload) {
        STATE.excluded.lock().await.remove(&event.id);
        log::warn!("Calendar: failed to emit {}: {}", RECORD_REQUEST_EVENT, e);
        return false;
    }
    notify(app, format!("Moved on to {} (click the menu bar icon to stop)", event.summary)).await;
    true
}

/// The "Switch" button of the hop prompt (Ask-me mode).
#[tauri::command]
pub async fn calendar_hop(app: AppHandle<Wry>, event: CalendarEvent) {
    perform_hop(&app, &event, StopTrigger::CalendarSwitch).await;
}

/// The meeting the recording in progress belongs to, when it was started for one. A link made
/// before this recording began (an old prompt that was never saved) is not trusted.
async fn recording_event(rec_started: Option<DateTime<Utc>>) -> Option<CalendarEvent> {
    if let Some(e) = STATE.attach_running.lock().await.clone() {
        return Some(e);
    }
    let (event, clicked) = STATE.pending.lock().await.clone()?;
    let started = rec_started?;
    ((started - clicked).num_seconds().abs() <= 5 * 60).then_some(event)
}

/// The frontend calls this immediately before starting, after the previous
/// transcript has finished saving. Consume the one-use request only if the
/// exact call is still active, so a delayed start cannot record another call.
#[tauri::command]
pub async fn calendar_claim_resume(event_id: String) -> bool {
    let blocked = if current_mode() != RecordMode::Auto {
        Some("claim_auto_mode_disabled")
    } else if crate::audio::recording_commands::is_recording().await {
        Some("claim_recording_active")
    } else if STATE.pending.lock().await.is_some() || STATE.attach_running.lock().await.is_some() {
        Some("claim_waiting_for_save")
    } else if mic_activity::sample() != Some(MicSample::OtherProcesses(true)) {
        Some("claim_mic_inactive")
    } else {
        None
    };
    if let Some(reason) = blocked {
        trace::reconnect(reason);
        return false;
    }
    let live = leave::live_call();
    let upcoming = STATE.upcoming.read().await;
    let now = Utc::now();
    let Ok(mut request) = RECONNECT_REQUEST.lock() else { return false };
    let valid = request.as_mut().is_some_and(|request| request.claim(&event_id, now, live.as_ref(), &upcoming));
    trace::reconnect(if valid { "claimed" } else { "claim_unavailable_or_room_changed" });
    valid
}

async fn perform(app: &AppHandle<Wry>, action: Action) -> bool {
    match action {
        Action::AutoStart(event) => {
            log::info!("Calendar: auto-starting recording for event {}", event.id);
            let payload = serde_json::json!({ "event": &event, "title": &event.summary });
            if let Err(e) = app.emit(RECORD_REQUEST_EVENT, payload) {
                log::warn!("Calendar: failed to emit {}: {}", RECORD_REQUEST_EVENT, e);
            }
            notify(app, format!("Transcribing {} (click the menu bar icon to stop)", event.summary)).await;
        }
        Action::Resume(event, reconnect) => {
            if let Ok(mut request) = RECONNECT_REQUEST.lock() {
                *request = Some(ResumeRequest { reconnect, claimed: false });
            } else {
                return false;
            }
            trace::reconnect("requested");
            let payload = serde_json::json!({ "event": &event, "title": &event.summary, "resume": true });
            if let Err(e) = app.emit(RECORD_REQUEST_EVENT, payload) {
                if let Ok(mut request) = RECONNECT_REQUEST.lock() {
                    *request = None;
                }
                trace::reconnect("request_failed");
                log::warn!("Calendar: failed to request reconnect: {e}");
                return false;
            }
        }
        Action::PromptEvent(event) => {
            log::info!("Calendar: joined meeting, prompting (event {})", event.id);
            let _ = app.emit(MEETING_STARTING_EVENT, serde_json::json!({ "event": &event }));
            notify(app, format!("{} — open Graphite to take notes", event.summary)).await;
        }
        Action::PromptAdhoc => {
            let title = adhoc_title(&Local::now());
            log::info!("Calendar: unmatched call detected, prompting");
            let _ = app.emit(ADHOC_CALL_EVENT, serde_json::json!({ "title": &title }));
            notify(app, "Take notes on this call? Open Graphite to start".to_string()).await;
        }
        Action::AutoStop { title, reason } => {
            log::info!("Calendar: auto-stopping recording");
            match crate::tray::stop_recording_and_save(app, reason).await {
                Ok(()) => notify(app, format!("Stopped transcribing {}", title)).await,
                Err(e) => {
                    log::error!("Calendar: auto-stop failed: {}", e);
                    return false;
                }
            }
        }
    }
    true
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::mic_activity::MicTransition;

    #[test]
    fn a_released_mic_and_quiet_end_any_recording_that_saw_a_call() {
        // The huddle ended: mic released (no longer "joined"), 45 s of quiet.
        assert!(should_stop_after_call(true, false, true, false, 45));
        assert!(!should_stop_after_call(true, false, true, false, 44), "someone was just talking");
        assert!(!should_stop_after_call(true, false, true, true, 600), "the call app still has the mic");
        assert!(!should_stop_after_call(true, false, false, false, 600), "a meeting in a room: no call was ever seen");
        assert!(!should_stop_after_call(true, true, true, false, 600), "paused");
        assert!(!should_stop_after_call(false, false, true, false, 600), "not recording");
    }

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    fn ev(id: &str, start: &str, end: &str, video: bool) -> CalendarEvent {
        CalendarEvent {
            id: id.to_string(),
            summary: format!("Mtg {}", id),
            start: start.to_string(),
            end: end.to_string(),
            attendees: vec![],
            organizer: None,
            html_link: None,
            location: None,
            description: None,
            video_url: video.then(|| "https://meet.google.com/x".to_string()),
        }
    }

    struct Sim {
        r: AutoRecorder,
        events: Vec<CalendarEvent>,
        excluded: HashSet<String>,
    }

    impl Sim {
        fn new(events: Vec<CalendarEvent>) -> Self {
            Sim { r: AutoRecorder::default(), events, excluded: HashSet::new() }
        }
        fn tick(
            &mut self,
            now: &str,
            mode: RecordMode,
            joined: bool,
            _transition: Option<MicTransition>,
            active_secs: Option<i64>,
            is_recording: bool,
        ) -> Vec<Action> {
            self.r.tick(&TickInput {
                now: at(now),
                mode,
                joined,
                mic_active_for: active_secs.map(Duration::seconds),
                is_recording,
                can_stop_quiet_call: is_recording && !joined && active_secs.is_none(),
                reconnect_call: None,
                confirmed_resume_event_id: None,
                events: &self.events,
                excluded: &self.excluded,
            })
        }
    }

    const S: &str = "2026-11-12T15:00:00Z";
    const E: &str = "2026-11-12T15:30:00Z";

    const DISCONNECT: &str = "2026-12-02T15:05:54Z";
    const REJOIN: &str = "2026-12-02T15:06:53Z";
    const MIC_READY: &str = "2026-12-02T15:07:01Z";

    fn reconnect_sim(end: &str) -> Sim {
        let mut event = ev("test", "2026-12-02T14:45:00Z", end, true);
        event.video_url = Some("https://meet.google.com/abc-defg-hij".into());
        let mut sim = Sim::new(vec![event]);
        let first = sim.tick("2026-12-02T14:50:00Z", RecordMode::Auto, true, None, Some(8), false);
        assert!(matches!(first.as_slice(), [Action::AutoStart(_)]));
        sim.tick("2026-12-02T14:50:03Z", RecordMode::Auto, true, None, Some(11), true);
        // The calendar claim persists because the first part owns the invite.
        sim.excluded.insert("test".into());
        sim
    }

    fn resume_tick(sim: &mut Sim, timestamp: &str, room: Option<&str>, joined: bool, mode: RecordMode, is_recording: bool) -> Vec<Action> {
        let call = room.map(|room| leave::LiveMeet { title: "Fictional Planning".into(), room: Some(room.into()) });
        sim.r.tick(&TickInput {
            now: at(timestamp),
            mode,
            joined,
            mic_active_for: joined.then_some(Duration::seconds(8)),
            is_recording,
            can_stop_quiet_call: false,
            reconnect_call: call.as_ref(),
            confirmed_resume_event_id: None,
            events: &sim.events,
            excluded: &sim.excluded,
        })
    }

    #[test]
    fn same_slot_reconnect_after_confirmed_mic_loss_starts_once() {
        let mut sim = reconnect_sim("2026-12-02T15:20:00Z");
        sim.r.note_mic_loss_stop(sim.events.first(), at(DISCONNECT), RecordMode::Auto);
        let room = Some("abc-defg-hij");
        assert!(resume_tick(&mut sim, REJOIN, room, false, RecordMode::Auto, false).is_empty());
        let actions = resume_tick(&mut sim, MIC_READY, room, true, RecordMode::Auto, false);
        assert!(matches!(actions.as_slice(), [Action::Resume(event, _)] if event.id == "test"));
        assert!(resume_tick(&mut sim, "2026-12-02T15:07:03Z", room, true, RecordMode::Auto, false).is_empty());
        assert!(resume_tick(&mut sim, "2026-12-02T15:07:05Z", room, true, RecordMode::Auto, true).is_empty());
    }

    #[test]
    fn another_recording_cannot_confirm_an_unclaimed_reconnect() {
        let mut sim = reconnect_sim("2026-12-02T15:20:00Z");
        sim.r.note_mic_loss_stop(sim.events.first(), at(DISCONNECT), RecordMode::Auto);
        let actions = resume_tick(&mut sim, MIC_READY, Some("abc-defg-hij"), true, RecordMode::Auto, false);
        assert!(matches!(actions.as_slice(), [Action::Resume(_, _)]));
        resume_tick(&mut sim, "2026-12-02T15:07:03Z", None, true, RecordMode::Auto, true);
        assert!(!sim.r.is_auto_session());
    }

    #[test]
    fn resume_claim_is_one_use_and_requires_the_original_attached_invite() {
        let mut sim = reconnect_sim("2026-12-02T15:20:00Z");
        sim.r.note_mic_loss_stop(sim.events.first(), at(DISCONNECT), RecordMode::Auto);
        let actions = resume_tick(&mut sim, MIC_READY, Some("abc-defg-hij"), true, RecordMode::Auto, false);
        let [Action::Resume(event, reconnect)] = actions.as_slice() else { panic!("resume not offered") };
        let live = leave::LiveMeet { title: "Fictional Planning".into(), room: Some("abc-defg-hij".into()) };
        let mut request = ResumeRequest { reconnect: reconnect.clone(), claimed: false };
        let now = at("2026-12-02T15:07:03Z");
        assert!(!request.confirms(Some(event)));
        assert!(!request.claim(&event.id, now, None, &sim.events));
        assert!(request.claim(&event.id, now, Some(&live), &sim.events));
        assert!(!request.claim(&event.id, now, Some(&live), &sim.events));
        assert!(!request.confirms(None));
        let mut different = event.clone();
        different.id = "unrelated".into();
        assert!(!request.confirms(Some(&different)));
        assert!(request.confirms(Some(event)));
        sim.r.tick(&TickInput {
            now,
            mode: RecordMode::Auto,
            joined: true,
            mic_active_for: Some(Duration::seconds(10)),
            is_recording: true,
            can_stop_quiet_call: false,
            reconnect_call: Some(&live),
            confirmed_resume_event_id: Some(event.id.as_str()),
            events: &sim.events,
            excluded: &sim.excluded,
        });
        assert!(sim.r.session.as_ref().is_some_and(|session| session.confirmed));
    }

    #[test]
    fn reconnect_cannot_restart_manual_or_explicit_end_or_closed_tab() {
        // The runtime reports only MicReleased to the recorder. Other successful
        // stop reasons simply leave the original handled and excluded claims.
        let room = Some("abc-defg-hij");
        let mut sim = reconnect_sim("2026-12-02T15:20:00Z");
        assert!(resume_tick(&mut sim, DISCONNECT, None, false, RecordMode::Auto, false).is_empty());
        assert!(resume_tick(&mut sim, MIC_READY, room, true, RecordMode::Auto, false).is_empty());
    }

    #[test]
    fn reconnect_needs_original_room_and_an_active_slot() {
        let room = Some("abc-defg-hij");
        let mut sim = reconnect_sim(MIC_READY);
        sim.r.note_mic_loss_stop(sim.events.first(), at(DISCONNECT), RecordMode::Auto);
        assert!(resume_tick(&mut sim, MIC_READY, room, true, RecordMode::Auto, false).is_empty());
        assert!(sim.r.reconnect.is_none());

        let mut sim = reconnect_sim("2026-12-02T15:20:00Z");
        sim.r.note_mic_loss_stop(sim.events.first(), at(DISCONNECT), RecordMode::Auto);
        assert!(resume_tick(&mut sim, REJOIN, None, true, RecordMode::Auto, false).is_empty());
        assert!(resume_tick(&mut sim, MIC_READY, Some("klm-nopq-rst"), true, RecordMode::Auto, false).is_empty());
        assert!(sim.r.reconnect.is_none());
    }

    #[test]
    fn overlapping_invites_in_the_same_room_cannot_resume_the_original() {
        let mut sim = reconnect_sim("2026-12-02T15:20:00Z");
        let mut overlapping = sim.events[0].clone();
        overlapping.id = "overlap".into();
        overlapping.start = "2026-12-02T15:06:00Z".into();
        sim.events.push(overlapping);
        sim.r.note_mic_loss_stop(sim.events.first(), at(DISCONNECT), RecordMode::Auto);
        let actions = resume_tick(&mut sim, MIC_READY, Some("abc-defg-hij"), true, RecordMode::Auto, false);
        assert!(actions.is_empty());
    }

    #[test]
    fn a_different_calendar_room_cancels_resume_and_starts_the_next_invite() {
        let mut sim = reconnect_sim("2026-12-02T15:20:00Z");
        let mut next = ev("next", "2026-12-02T15:06:00Z", "2026-12-02T15:30:00Z", true);
        next.video_url = Some("https://meet.google.com/klm-nopq-rst".into());
        sim.events.push(next);
        sim.r.note_mic_loss_stop(sim.events.first(), at(DISCONNECT), RecordMode::Auto);
        let actions = resume_tick(&mut sim, MIC_READY, Some("klm-nopq-rst"), true, RecordMode::Auto, false);
        assert!(matches!(actions.as_slice(), [Action::AutoStart(event)] if event.id == "next"));
        assert!(sim.r.reconnect.is_none());
    }

    #[test]
    fn reconnect_expires_and_cancels_on_mode_change_or_another_recording() {
        for (timestamp, mode, recording) in [
            ("2026-12-02T15:10:54Z", RecordMode::Auto, false),
            (MIC_READY, RecordMode::Off, false),
            (MIC_READY, RecordMode::Auto, true),
        ] {
            let mut sim = reconnect_sim("2026-12-02T15:20:00Z");
            sim.r.note_mic_loss_stop(sim.events.first(), at(DISCONNECT), RecordMode::Auto);
            assert!(resume_tick(&mut sim, timestamp, Some("abc-defg-hij"), true, mode, recording).is_empty());
            assert!(sim.r.reconnect.is_none());
        }
    }

    #[test]
    fn match_window_and_video_only() {
        let events = vec![ev("v", S, E, true), ev("nv", S, E, false)];
        assert_eq!(matching_event(&events, at("2026-11-12T14:54:59Z")), None);
        assert_eq!(matching_event(&events, at("2026-11-12T14:55:00Z")).unwrap().id, "v");
        assert_eq!(matching_event(&events, at("2026-11-12T15:35:00Z")).unwrap().id, "v");
        assert_eq!(matching_event(&events, at("2026-11-12T15:35:01Z")), None);
        // Back-to-back: closest start wins.
        let b2b = vec![ev("a", "2026-11-12T14:30:00Z", S, true), ev("b", S, E, true)];
        assert_eq!(matching_event(&b2b, at("2026-11-12T15:02:00Z")).unwrap().id, "b");
    }

    #[test]
    fn auto_mode_starts_once_and_ignores_mic_release_inside_slot() {
        let mut sim = Sim::new(vec![ev("v", S, E, true)]);
        let a = sim.tick("2026-11-12T15:01:00Z", RecordMode::Auto, true, Some(MicTransition::Joined), Some(8), false);
        assert!(matches!(a.as_slice(), [Action::AutoStart(e)] if e.id == "v"));
        // Recording comes up; no further actions.
        assert!(sim.tick("2026-11-12T15:01:02Z", RecordMode::Auto, true, None, Some(10), true).is_empty());
        assert!(sim.r.is_auto_session());
        // The mic released mid-meeting, even though the audio is quiet.
        let a = sim.tick("2026-11-12T15:20:00Z", RecordMode::Auto, false, Some(MicTransition::Left), None, true);
        assert!(a.is_empty());
        assert!(sim.r.is_auto_session());
    }

    #[test]
    fn auto_stop_after_event_end_requires_call_to_be_quiet_and_mic_idle() {
        let mut sim = Sim::new(vec![ev("v", S, E, true)]);
        sim.tick("2026-11-12T15:00:30Z", RecordMode::Auto, true, Some(MicTransition::Joined), Some(8), false);
        sim.tick("2026-11-12T15:00:32Z", RecordMode::Auto, true, None, Some(10), true);
        assert!(sim.tick("2026-11-12T15:39:58Z", RecordMode::Auto, true, None, Some(2000), true).is_empty());
        assert!(sim.tick("2026-11-12T15:40:00Z", RecordMode::Auto, true, None, Some(2400), true).is_empty());
        let a = sim.tick("2026-11-12T15:44:00Z", RecordMode::Auto, false, None, None, true);
        assert_eq!(a, vec![Action::AutoStop { title: "Mtg v".into(), reason: StopTrigger::CalendarEnded }]);
        // Still on the call afterwards: no ad-hoc prompt, no restart.
        assert!(sim.tick("2026-11-12T15:44:02Z", RecordMode::Auto, true, None, Some(2642), false).is_empty());
    }

    #[test]
    fn manual_recording_never_auto_stopped() {
        let mut sim = Sim::new(vec![ev("v", S, E, true)]);
        // User already recording when they join.
        assert!(sim.tick("2026-11-12T15:01:00Z", RecordMode::Auto, true, Some(MicTransition::Joined), Some(8), true).is_empty());
        assert!(sim.tick("2026-11-12T15:20:00Z", RecordMode::Auto, false, Some(MicTransition::Left), None, true).is_empty());
        assert!(sim.tick("2026-11-12T16:00:00Z", RecordMode::Auto, false, None, None, true).is_empty());
    }

    #[test]
    fn manual_stop_of_auto_session_forgets_it() {
        let mut sim = Sim::new(vec![ev("v", S, E, true)]);
        sim.tick("2026-11-12T15:01:00Z", RecordMode::Auto, true, Some(MicTransition::Joined), Some(8), false);
        sim.tick("2026-11-12T15:01:02Z", RecordMode::Auto, true, None, Some(10), true);
        // User stops manually.
        assert!(sim.tick("2026-11-12T15:05:00Z", RecordMode::Auto, true, None, Some(240), false).is_empty());
        assert!(!sim.r.is_auto_session());
        // Later user starts manually again; Left must not stop it.
        assert!(sim.tick("2026-11-12T15:06:00Z", RecordMode::Auto, true, None, Some(300), true).is_empty());
        assert!(sim.tick("2026-11-12T15:25:00Z", RecordMode::Auto, false, Some(MicTransition::Left), None, true).is_empty());
    }

    #[test]
    fn unconfirmed_start_times_out() {
        let mut sim = Sim::new(vec![ev("v", S, E, true)]);
        sim.tick("2026-11-12T15:01:00Z", RecordMode::Auto, true, Some(MicTransition::Joined), Some(8), false);
        assert!(sim.r.is_auto_session());
        sim.tick("2026-11-12T15:03:00Z", RecordMode::Auto, true, None, Some(128), false);
        assert!(!sim.r.is_auto_session());
    }

    #[test]
    fn prompt_mode_prompts_once_per_event() {
        let mut sim = Sim::new(vec![ev("v", S, E, true)]);
        let a = sim.tick("2026-11-12T14:58:00Z", RecordMode::Prompt, true, Some(MicTransition::Joined), Some(8), false);
        assert!(matches!(a.as_slice(), [Action::PromptEvent(e)] if e.id == "v"));
        assert!(sim.tick("2026-11-12T14:58:30Z", RecordMode::Prompt, true, None, Some(38), false).is_empty());
        assert!(!sim.r.is_auto_session());
    }

    #[test]
    fn excluded_events_and_off_mode_do_nothing() {
        let mut sim = Sim::new(vec![ev("v", S, E, true)]);
        assert!(sim.tick("2026-11-12T15:01:00Z", RecordMode::Off, true, Some(MicTransition::Joined), Some(60), false).is_empty());
        sim.excluded.insert("v".into());
        assert!(sim.tick("2026-11-12T15:01:02Z", RecordMode::Auto, true, None, Some(62), false).is_empty());
        assert!(sim.tick("2026-11-12T15:01:30Z", RecordMode::Auto, true, None, Some(90), false).is_empty());
    }

    #[test]
    fn adhoc_call_prompts_after_20s_never_autostarts() {
        // Only a non-video event, so no match.
        let mut sim = Sim::new(vec![ev("nv", S, E, false)]);
        for mode in [RecordMode::Auto, RecordMode::Prompt] {
            sim.r = AutoRecorder::default();
            assert!(sim.tick("2026-11-12T15:00:08Z", mode, true, Some(MicTransition::Joined), Some(8), false).is_empty());
            assert!(sim.tick("2026-11-12T15:00:18Z", mode, true, None, Some(18), false).is_empty());
            assert_eq!(sim.tick("2026-11-12T15:00:20Z", mode, true, None, Some(20), false), vec![Action::PromptAdhoc]);
            assert!(sim.tick("2026-11-12T15:05:00Z", mode, true, None, Some(300), false).is_empty(), "once per mic session");
            assert!(!sim.r.is_auto_session());
            // Mic goes idle (still debounced-joined), then a new continuous session.
            assert!(sim.tick("2026-11-12T15:05:02Z", mode, true, None, None, false).is_empty());
            assert_eq!(sim.tick("2026-11-12T15:05:30Z", mode, true, None, Some(26), false), vec![Action::PromptAdhoc]);
        }
        // Off: nothing.
        sim.r = AutoRecorder::default();
        assert!(sim.tick("2026-11-12T15:00:20Z", RecordMode::Off, true, None, Some(30), false).is_empty());
    }

    #[test]
    fn adhoc_title_and_mode_parse() {
        use chrono::{FixedOffset, TimeZone};
        let est = FixedOffset::west_opt(5 * 3600).unwrap();
        assert_eq!(adhoc_title(&est.with_ymd_and_hms(2026, 11, 12, 9, 5, 0).unwrap()), "Call 09:05");
        assert_eq!(RecordMode::parse("auto"), Some(RecordMode::Auto));
        assert_eq!(RecordMode::parse("bogus"), None);
        assert_eq!(RecordMode::default().as_str(), "prompt");
    }
}

#[cfg(test)]
mod concurrent_pick_tests {
    use super::*;
    use crate::calendar::{CalendarAttendee, CalendarEvent};

    fn ev(id: &str, end_min: i64, people: &[(&str, bool)]) -> CalendarEvent {
        let start = DateTime::parse_from_rfc3339("2026-11-13T17:00:00Z").unwrap().with_timezone(&Utc);
        CalendarEvent {
            id: id.to_string(),
            summary: id.to_string(),
            start: start.to_rfc3339(),
            end: (start + Duration::minutes(end_min)).to_rfc3339(),
            attendees: people
                .iter()
                .map(|(n, me)| CalendarAttendee {
                    name: n.to_string(),
                    email: format!("{}@example.com", n),
                    response_status: None,
                    organizer: false,
                    is_self: *me,
                })
                .collect(),
            organizer: None,
            html_link: None,
            location: None,
            description: None,
            video_url: Some("https://meet.google.com/x".to_string()),
        }
    }

    #[test]
    fn the_call_on_screen_decides_a_double_booked_slot() {
        let now: DateTime<Utc> = "2026-11-13T17:01:00Z".parse().unwrap();
        let mk = |id: &str, name: &str, people: usize| {
            let mut e = ev(id, 30, &[("me", true)]);
            e.summary = name.to_string();
            for i in 0..people {
                e.attendees.push(CalendarAttendee { name: format!("p{i}"), email: format!("p{i}@x.com"), response_status: None, organizer: false, is_self: false });
            }
            e
        };
        let events = vec![mk("big", "Weekly Staff Call", 60), mk("small", "Leaders Weekly", 12)];
        assert_eq!(pick_event(&events, now, None).unwrap().id, "small", "without a hint: the smaller meeting");
        assert_eq!(pick_event(&events, now, Some("Weekly Staff Call")).unwrap().id, "big");
        assert_eq!(pick_event(&events, now, Some("leaders weekly ")).unwrap().id, "small");
        assert_eq!(pick_event(&events, now, Some("Something else")).unwrap().id, "small");
    }

    #[test]
    fn one_on_one_beats_solo_broadcast_and_big_group_at_same_start() {
        let now = DateTime::parse_from_rfc3339("2026-11-13T17:00:30Z").unwrap().with_timezone(&Utc);
        let solo = ev("broadcast", 45, &[("me", true)]);
        let one_on_one = ev("one-on-one", 30, &[("me", true), ("sam", false)]);
        let group = ev("group", 60, &[("me", true), ("a", false), ("b", false), ("c", false)]);
        let events = vec![solo, group, one_on_one];
        assert_eq!(matching_event(&events, now).unwrap().id, "one-on-one");
    }
}

#[cfg(test)]
mod hop_tests {
    use super::*;

    fn ev(id: &str, start: &str, end: &str) -> CalendarEvent {
        CalendarEvent {
            id: id.to_string(),
            summary: format!("Meeting {id}"),
            start: start.to_string(),
            end: end.to_string(),
            attendees: vec![],
            organizer: None,
            html_link: None,
            location: None,
            description: None,
            video_url: Some(format!("https://meet.google.com/{room}", room = if id == "a" { "abc-defg-hij" } else { "klm-nopq-rst" })),
        }
    }
    fn at(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    fn day() -> (Vec<CalendarEvent>, HashSet<String>) {
        let events = vec![
            ev("a", "2026-11-30T15:00:00Z", "2026-11-30T15:30:00Z"),
            ev("b", "2026-11-30T15:30:00Z", "2026-11-30T16:00:00Z"),
        ];
        (events, ["a".to_string()].into_iter().collect())
    }

    fn call(title: &str, room: Option<&str>) -> leave::LiveMeet {
        leave::LiveMeet { title: title.into(), room: room.map(str::to_owned) }
    }

    #[test]
    fn the_call_on_screen_naming_the_next_meeting_moves_on_at_once() {
        let (events, excluded) = day();
        let now = at("2026-11-30T15:31:00Z");
        let hop = hop_target(&events, &events[0], &excluded, now, &call("Meeting b", None));
        assert_eq!(hop.map(|e| e.id.as_str()), Some("b"));
    }

    #[test]
    fn recurring_title_can_move_to_a_different_room() {
        let (mut events, excluded) = day();
        events[0].summary = "Weekly Planning".into();
        events[1].summary = "Weekly Planning".into();
        let now = at("2026-11-30T15:31:00Z");
        let hop = hop_target(&events, &events[0], &excluded, now, &call("Weekly Planning", Some("klm-nopq-rst")));
        assert_eq!(hop.map(|e| e.id.as_str()), Some("b"));
        assert!(hop_target(&events, &events[0], &excluded, now, &call("Weekly Planning", None)).is_none());
    }

    #[test]
    fn a_calendar_slot_or_an_unmatched_call_does_not_end_an_overrun() {
        let (events, excluded) = day();
        let now = at("2026-11-30T15:50:00Z");
        assert!(hop_target(&events, &events[0], &excluded, now, &call("Meeting a", Some("abc-defg-hij"))).is_none());
        assert!(hop_target(&events, &events[0], &excluded, now, &call("Other", Some("uvw-xyza-bcd"))).is_none());
        assert!(hop_target(&events, &events[0], &excluded, now, &call("Other", None)).is_none());
    }

    #[test]
    fn an_earlier_or_excluded_meeting_does_not_trigger_a_hop() {
        let (events, mut excluded) = day();
        let now = at("2026-11-30T15:40:00Z");
        assert!(hop_target(&events, &events[1], &HashSet::new(), now, &call("Meeting a", Some("abc-defg-hij"))).is_none());
        excluded.insert("b".into());
        assert!(hop_target(&events, &events[0], &excluded, now, &call("Meeting b", Some("klm-nopq-rst"))).is_none());
    }

    #[test]
    fn a_hopped_recording_is_not_started_twice_and_can_run_past_its_slot() {
        let (events, _) = day();
        let mut r = AutoRecorder::default();
        r.adopt(&events[1], at("2026-11-30T15:31:00Z"));
        assert!(r.is_auto_session());
        let excluded = HashSet::new();
        let tick = |r: &mut AutoRecorder, now: &str, rec: bool| {
            r.tick(&TickInput { now: at(now), mode: RecordMode::Auto, joined: true, mic_active_for: Some(Duration::seconds(300)), is_recording: rec, can_stop_quiet_call: false, reconnect_call: None, confirmed_resume_event_id: None, events: &events, excluded: &excluded })
        };
        assert!(tick(&mut r, "2026-11-30T15:31:05Z", true).is_empty());
        assert!(tick(&mut r, "2026-11-30T15:45:00Z", true).is_empty());
        assert!(tick(&mut r, "2026-11-30T16:10:00Z", true).is_empty());
    }
}
