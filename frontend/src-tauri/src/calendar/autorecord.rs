//! Auto-record: when the mic says "joined a call", match it to a calendar
//! video meeting and (per `calendar_record_mode`) start recording, prompt, or
//! do nothing. Recordings started here are stopped when the mic says "left"
//! or at event end + 10 min. Manually started recordings are never touched.
//!
//! Start goes through the frontend's normal start path (event
//! `calendar-record-request`); stop goes through the tray's stop path so the
//! frontend save flow (`recording-stop-complete`) runs exactly as for a
//! manual stop.

use chrono::{DateTime, Duration, Local, Utc};
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use tauri::{AppHandle, Emitter, Runtime, Wry};
use tauri_plugin_store::StoreExt;
use tokio_util::sync::CancellationToken;

use super::mic_activity::{self, MicDebounce, MicSample, MicTransition};
use super::poller::{notify, MEETING_STARTING_EVENT};
use super::{CalendarEvent, STATE};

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
/// Auto-started recordings stop at event end + this.
const AUTO_STOP_AFTER_END: Duration = Duration::minutes(10);
/// Forget an auto-start request if recording hasn't begun within this.
const START_CONFIRM_TIMEOUT: Duration = Duration::seconds(90);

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
pub enum Action {
    /// Start recording this event now (mode auto).
    AutoStart(CalendarEvent),
    /// Show the regular "meeting starting" prompt (mode prompt).
    PromptEvent(CalendarEvent),
    /// Unmatched call: ask "Record this call?".
    PromptAdhoc,
    /// Stop a recording this logic started.
    AutoStop { title: String },
}

#[derive(Debug, Clone)]
struct AutoSession {
    title: String,
    event_end: DateTime<Utc>,
    requested_at: DateTime<Utc>,
    confirmed: bool,
}

pub struct TickInput<'a> {
    pub now: DateTime<Utc>,
    pub mode: RecordMode,
    /// Debounced "in a call" level.
    pub joined: bool,
    pub transition: Option<MicTransition>,
    /// Continuous raw mic-active time (None when idle).
    pub mic_active_for: Option<Duration>,
    pub is_recording: bool,
    pub events: &'a [CalendarEvent],
    /// Event ids recorded/dismissed elsewhere this session.
    pub excluded: &'a HashSet<String>,
}

#[derive(Debug, Default)]
pub struct AutoRecorder {
    handled: HashSet<String>,
    adhoc_done: bool,
    session: Option<AutoSession>,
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
/// Without the call on screen naming the next meeting, move on this long after both the old
/// meeting's slot ended and the new one started.
const HOP_AFTER: Duration = Duration::minutes(3);

/// Back-to-back meetings: the recording belongs to `current`, but you have moved on. Returns the
/// meeting to switch to. Two signals, never one alone against a clear "still here":
/// - the call on screen is named after the next meeting (and not the current one), or
/// - you are in a call, the current slot has been over for 3 minutes, and the next meeting has
///   been going for 3 minutes (no call title needed: works for Zoom and Teams too).
/// A meeting that was started or dismissed already (`excluded`) is never switched to, so a meeting
/// you recorded by hand is left alone.
pub fn hop_target<'a>(
    events: &'a [CalendarEvent],
    current: &CalendarEvent,
    excluded: &HashSet<String>,
    joined: bool,
    now: DateTime<Utc>,
    call_title: Option<&str>,
) -> Option<&'a CalendarEvent> {
    let named = |e: &CalendarEvent| call_title.map(|t| e.summary.trim().eq_ignore_ascii_case(t.trim())).unwrap_or(false);
    let next = pick_from(events.iter().filter(|e| e.id != current.id), now, call_title)?;
    if excluded.contains(&next.id) {
        return None;
    }
    let (cur_start, cur_end) = current.bounds()?;
    let (next_start, _) = next.bounds()?;
    // Only a meeting that begins after the current one: never a long earlier one you are also invited to.
    if next_start <= cur_start {
        return None;
    }
    if named(current) {
        return None; // the call on screen is still the current meeting
    }
    if named(next) {
        return Some(next);
    }
    (joined && now >= cur_end.max(next_start) + HOP_AFTER).then_some(next)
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
    pub fn adopt(&mut self, event: &CalendarEvent, now: DateTime<Utc>) {
        self.handled.insert(event.id.clone());
        self.session = Some(AutoSession {
            title: event.summary.clone(),
            event_end: event.bounds().map(|(_, e)| e).unwrap_or(now),
            requested_at: now,
            confirmed: false,
        });
    }

    pub fn is_auto_session(&self) -> bool {
        self.session.is_some()
    }

    pub fn tick(&mut self, i: &TickInput) -> Vec<Action> {
        let mut out = Vec::new();

        // 1. Track / stop our own auto-started recording.
        if let Some(mut s) = self.session.take() {
            let keep = if !s.confirmed {
                if i.is_recording {
                    s.confirmed = true;
                    true
                } else {
                    i.now - s.requested_at <= START_CONFIRM_TIMEOUT
                }
            } else {
                // Stopped by someone else (manual stop) -> forget it.
                i.is_recording
            };
            if keep && s.confirmed {
                if i.transition == Some(MicTransition::Left) || i.now >= s.event_end + AUTO_STOP_AFTER_END {
                    out.push(Action::AutoStop { title: s.title.clone() });
                    return out;
                }
            }
            if keep {
                self.session = Some(s);
            }
        }

        // 2. Once-per-continuous-mic-session ad-hoc prompt.
        if i.mic_active_for.is_none() {
            self.adhoc_done = false;
        }

        if i.is_recording || self.session.is_some() || i.mode == RecordMode::Off || !i.joined {
            return out;
        }

        // 3. Joined: calendar match?
        if let Some(ev) = matching_event(i.events, i.now) {
            // A call that belongs to a meeting never gets the ad-hoc prompt.
            self.adhoc_done = true;
            if self.handled.contains(&ev.id) || i.excluded.contains(&ev.id) {
                return out;
            }
            self.handled.insert(ev.id.clone());
            match i.mode {
                RecordMode::Auto => {
                    let event_end = ev.bounds().map(|(_, e)| e).unwrap_or(i.now);
                    self.session = Some(AutoSession {
                        title: ev.summary.clone(),
                        event_end,
                        requested_at: i.now,
                        confirmed: false,
                    });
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
            let transition = match mic_activity::sample() {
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

            // Back-to-back meetings: you moved on from the one being recorded. Hop with you.
            if is_recording && current_mode() != RecordMode::Off {
                if let Some(cur) = recording_event(rec_started).await {
                    let title = super::call_title();
                    let target = hop_target(&events, &cur, &excluded, debounce.is_joined(), now, title.as_deref()).cloned();
                    if let Some(next) = target {
                        if hop_told.insert(next.id.clone()) {
                            if current_mode() == RecordMode::Auto {
                                perform_hop(&app, &next).await;
                                recorder.adopt(&next, Utc::now());
                                continue;
                            }
                            log::info!("Calendar: offering to move on from {} to {}", cur.summary, next.summary);
                            let _ = app.emit(HOP_PROMPT_EVENT, serde_json::json!({ "event": &next, "from": &cur.summary }));
                            notify(&app, format!("{} is starting. Switch notes from {}? Open Graphite", next.summary, cur.summary)).await;
                        }
                    }
                }
            }

            let mut actions = recorder.tick(&TickInput {
                now,
                mode: current_mode(),
                joined: debounce.is_joined(),
                transition,
                mic_active_for: debounce.active_for(now),
                is_recording,
                events: &events,
                excluded: &excluded,
            });
            // Any recording, however it started (a huddle you chose to record, a Zoom you started
            // by hand): once the call app lets go of the mic and it has gone quiet, the call is over.
            if actions.is_empty() {
                let paused = crate::audio::recording_commands::is_recording_paused().await;
                if should_stop_after_call(is_recording, paused, call_seen, debounce.is_joined(), super::silence::silent_secs()) {
                    log::info!("Calendar: the call app released the mic and it is quiet, ending the meeting");
                    call_seen = false;
                    actions.push(Action::AutoStop { title: "this call (it ended)".to_string() });
                }
            }
            for action in actions {
                perform(&app, action).await;
            }
        }
    });
}

/// Save the recording that is running, wait until it is saved, then start `event`. The save has to
/// finish first: it is what takes the old meeting's calendar link, so starting sooner would hand the
/// old recording the new meeting's name.
pub(crate) async fn perform_hop(app: &AppHandle<Wry>, event: &CalendarEvent) {
    log::info!("Calendar: moving on to {} ({})", event.summary, event.id);
    STATE.excluded.lock().await.insert(event.id.clone());
    if crate::audio::recording_commands::is_recording().await {
        if let Err(e) = crate::tray::stop_recording_and_save(app).await {
            log::error!("Calendar: hop could not stop the old recording: {}", e);
            return;
        }
    }
    // Recorder stopped, then the page's save takes the old meeting's calendar link.
    for _ in 0..120 {
        let stopped = !crate::audio::recording_commands::is_recording().await;
        let saved = STATE.pending.lock().await.is_none() && STATE.attach_running.lock().await.is_none();
        if stopped && saved {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    let payload = serde_json::json!({ "event": event, "title": &event.summary });
    if let Err(e) = app.emit(RECORD_REQUEST_EVENT, payload) {
        log::warn!("Calendar: failed to emit {}: {}", RECORD_REQUEST_EVENT, e);
    }
    notify(app, format!("Moved on to {} (click the menu bar icon to stop)", event.summary)).await;
}

/// The "Switch" button of the hop prompt (Ask-me mode).
#[tauri::command]
pub async fn calendar_hop(app: AppHandle<Wry>, event: CalendarEvent) {
    perform_hop(&app, &event).await;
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

async fn perform(app: &AppHandle<Wry>, action: Action) {
    match action {
        Action::AutoStart(event) => {
            log::info!("Calendar: auto-starting recording for event {}", event.id);
            let payload = serde_json::json!({ "event": &event, "title": &event.summary });
            if let Err(e) = app.emit(RECORD_REQUEST_EVENT, payload) {
                log::warn!("Calendar: failed to emit {}: {}", RECORD_REQUEST_EVENT, e);
            }
            notify(app, format!("Transcribing {} (click the menu bar icon to stop)", event.summary)).await;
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
        Action::AutoStop { title } => {
            log::info!("Calendar: auto-stopping recording");
            match crate::tray::stop_recording_and_save(app).await {
                Ok(()) => notify(app, format!("Stopped transcribing {}", title)).await,
                Err(e) => log::error!("Calendar: auto-stop failed: {}", e),
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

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
            transition: Option<MicTransition>,
            active_secs: Option<i64>,
            is_recording: bool,
        ) -> Vec<Action> {
            self.r.tick(&TickInput {
                now: at(now),
                mode,
                joined,
                transition,
                mic_active_for: active_secs.map(Duration::seconds),
                is_recording,
                events: &self.events,
                excluded: &self.excluded,
            })
        }
    }

    const S: &str = "2026-11-12T15:00:00Z";
    const E: &str = "2026-11-12T15:30:00Z";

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
    fn auto_mode_starts_once_and_stops_on_left() {
        let mut sim = Sim::new(vec![ev("v", S, E, true)]);
        let a = sim.tick("2026-11-12T15:01:00Z", RecordMode::Auto, true, Some(MicTransition::Joined), Some(8), false);
        assert!(matches!(a.as_slice(), [Action::AutoStart(e)] if e.id == "v"));
        // Recording comes up; no further actions.
        assert!(sim.tick("2026-11-12T15:01:02Z", RecordMode::Auto, true, None, Some(10), true).is_empty());
        assert!(sim.r.is_auto_session());
        // Left -> stop.
        let a = sim.tick("2026-11-12T15:20:00Z", RecordMode::Auto, false, Some(MicTransition::Left), None, true);
        assert_eq!(a, vec![Action::AutoStop { title: "Mtg v".into() }]);
        assert!(!sim.r.is_auto_session());
        // Rejoin same meeting after stop: deduped, no restart, no ad-hoc prompt.
        assert!(sim.tick("2026-11-12T15:21:00Z", RecordMode::Auto, true, Some(MicTransition::Joined), Some(8), false).is_empty());
        assert!(sim.tick("2026-11-12T15:21:30Z", RecordMode::Auto, true, None, Some(38), false).is_empty());
    }

    #[test]
    fn auto_stop_at_event_end_plus_10() {
        let mut sim = Sim::new(vec![ev("v", S, E, true)]);
        sim.tick("2026-11-12T15:00:30Z", RecordMode::Auto, true, Some(MicTransition::Joined), Some(8), false);
        sim.tick("2026-11-12T15:00:32Z", RecordMode::Auto, true, None, Some(10), true);
        assert!(sim.tick("2026-11-12T15:39:58Z", RecordMode::Auto, true, None, Some(2000), true).is_empty());
        let a = sim.tick("2026-11-12T15:40:00Z", RecordMode::Auto, true, None, Some(2400), true);
        assert_eq!(a, vec![Action::AutoStop { title: "Mtg v".into() }]);
        // Still on the call afterwards: no ad-hoc prompt, no restart.
        assert!(sim.tick("2026-11-12T15:40:02Z", RecordMode::Auto, true, None, Some(2402), false).is_empty());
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
            video_url: Some("https://meet.google.com/x".to_string()),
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

    #[test]
    fn the_call_on_screen_naming_the_next_meeting_moves_on_at_once() {
        let (events, excluded) = day();
        let now = at("2026-11-30T15:31:00Z");
        let hop = hop_target(&events, &events[0], &excluded, true, now, Some("Meeting b"));
        assert_eq!(hop.map(|e| e.id.as_str()), Some("b"));
    }

    #[test]
    fn still_in_the_old_call_never_moves_on() {
        let (events, excluded) = day();
        // The slot ran over; the screen still says the old meeting.
        let now = at("2026-11-30T15:50:00Z");
        assert!(hop_target(&events, &events[0], &excluded, true, now, Some("Meeting a")).is_none());
    }

    #[test]
    fn without_a_title_it_waits_three_minutes_past_both() {
        let (events, excluded) = day();
        assert!(hop_target(&events, &events[0], &excluded, true, at("2026-11-30T15:32:59Z"), None).is_none());
        assert_eq!(hop_target(&events, &events[0], &excluded, true, at("2026-11-30T15:33:00Z"), None).map(|e| e.id.as_str()), Some("b"));
        // Not in a call at all: leave the recording alone.
        assert!(hop_target(&events, &events[0], &excluded, false, at("2026-11-30T15:40:00Z"), None).is_none());
    }

    #[test]
    fn a_meeting_already_started_or_dismissed_is_left_alone() {
        let (events, mut excluded) = day();
        excluded.insert("b".to_string());
        assert!(hop_target(&events, &events[0], &excluded, true, at("2026-11-30T15:40:00Z"), Some("Meeting b")).is_none());
    }

    #[test]
    fn only_a_later_meeting_counts() {
        // The recording is of the later one; the all-morning one that began earlier is never "next".
        let events = vec![ev("long", "2026-11-30T14:00:00Z", "2026-11-30T17:00:00Z"), ev("a", "2026-11-30T15:00:00Z", "2026-11-30T15:30:00Z")];
        let excluded: HashSet<String> = ["a".to_string()].into_iter().collect();
        assert!(hop_target(&events, &events[1], &excluded, true, at("2026-11-30T15:40:00Z"), Some("Meeting long")).is_none());
    }

    #[test]
    fn a_hopped_recording_is_not_started_twice_and_ends_with_its_slot() {
        let (events, _) = day();
        let mut r = AutoRecorder::default();
        r.adopt(&events[1], at("2026-11-30T15:31:00Z"));
        assert!(r.is_auto_session());
        let excluded = HashSet::new();
        let tick = |r: &mut AutoRecorder, now: &str, rec: bool| {
            r.tick(&TickInput { now: at(now), mode: RecordMode::Auto, joined: true, transition: None, mic_active_for: Some(Duration::seconds(300)), is_recording: rec, events: &events, excluded: &excluded })
        };
        assert!(tick(&mut r, "2026-11-30T15:31:05Z", true).is_empty());
        assert!(tick(&mut r, "2026-11-30T15:45:00Z", true).is_empty());
        assert_eq!(tick(&mut r, "2026-11-30T16:10:00Z", true), vec![Action::AutoStop { title: "Meeting b".into() }]);
    }
}
