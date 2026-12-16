//! Calendar integration (read-only): a private iCal link (preferred, no
//! cloud project) or gcloud Application Default Credentials (Google API).
//!
//! - Knows upcoming meetings so the app can prompt to record (see `poller`).
//! - Links a finished recording only to a chosen calendar event and stores the event
//!   JSON on the meeting row + metadata.json.
//!
//! If credentials are missing/invalid the whole feature is silently off and
//! the app behaves exactly as before.

pub mod autorecord;
pub mod claude_cal;
pub mod doctor;
pub mod google;
pub mod ical;
pub mod mic_activity;
pub mod people;
pub mod poller;
mod recovery;
pub mod silence;
mod chatgpt_cal;
mod system_calendar;

use chrono::{DateTime, Duration, NaiveTime, TimeZone, Utc};
use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::SqlitePool;
use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, atomic::{AtomicU64, Ordering}};
use tokio::sync::{Mutex, RwLock};
use tauri::Manager;

use chatgpt_cal::ChatGptCalendar;
use claude_cal::ClaudeCalendar;
use google::GoogleCalendarClient;
use ical::IcalClient;

/// Calendar sources yield Google-API-shaped JSON.
pub(crate) enum Source {
    Google(Arc<GoogleCalendarClient>),
    Ical(Arc<IcalClient>),
    Claude(Arc<ClaudeCalendar>),
    ChatGpt(ChatGptCalendar),
    Apple(String),
}

impl Source {
    async fn list_events(&self, min: DateTime<Utc>, max: DateTime<Utc>) -> anyhow::Result<Vec<Value>> {
        match self {
            Source::Google(c) => c.list_events(min, max).await,
            Source::Ical(c) => c.list_events(min, max).await,
            Source::Claude(c) => c.list_events(min, max).await,
            Source::ChatGpt(c) => c.list_events(min, max).await,
            Source::Apple(id) => system_calendar::list_events(id, min, max).await,
        }
    }

    async fn directory_name(&self, email: &str) -> anyhow::Result<Option<String>> {
        match self {
            Source::Google(c) => c.directory_name(email).await,
            Source::Ical(_) | Source::Claude(_) | Source::ChatGpt(_) | Source::Apple(_) => Ok(None),
        }
    }

    async fn invalidate(&self) {
        match self {
            Source::Claude(c) => c.invalidate().await,
            Source::ChatGpt(c) => c.invalidate().await,
            _ => {}
        }
    }

    fn name(&self) -> &'static str {
        match self {
            Source::Google(_) => "google",
            Source::Ical(_) => "ical",
            Source::Claude(_) => "claude",
            Source::ChatGpt(_) => "chatgpt",
            Source::Apple(_) => "apple",
        }
    }
}

/// Minimum overlap (fraction of recording OR of event) to count as a match.
const MIN_OVERLAP_FRAC: f64 = 0.25;
const DESCRIPTION_MAX_CHARS: usize = 1500;
/// How far ahead the in-app "Upcoming" list looks (the poller itself caches
/// through the end of tomorrow for the tray menu).
pub const LOOKAHEAD_HOURS: i64 = 12;
/// Prompt when an event starts within this window...
const PROMPT_BEFORE: Duration = Duration::minutes(2);
/// ...or started less than this long ago.
const PROMPT_AFTER: Duration = Duration::minutes(10);
/// A pending (prompt-started) event is only trusted for recordings that began
/// within this long of the Record click.
const PENDING_MAX_AGE: Duration = Duration::minutes(5);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CalendarAttendee {
    pub name: String,
    pub email: String,
    pub response_status: Option<String>,
    pub organizer: bool,
    /// This attendee is the calendar owner (you).
    #[serde(default)]
    pub is_self: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CalendarEvent {
    pub id: String,
    pub summary: String,
    /// RFC3339
    pub start: String,
    /// RFC3339
    pub end: String,
    pub attendees: Vec<CalendarAttendee>,
    pub organizer: Option<String>,
    pub html_link: Option<String>,
    pub location: Option<String>,
    pub description: Option<String>,
    pub video_url: Option<String>,
}

impl CalendarEvent {
    pub fn bounds(&self) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
        let s = DateTime::parse_from_rfc3339(&self.start).ok()?.with_timezone(&Utc);
        let e = DateTime::parse_from_rfc3339(&self.end).ok()?.with_timezone(&Utc);
        Some((s, e))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalendarStatus {
    pub enabled: bool,
    pub reason: Option<String>,
    /// Calendar connection currently selected, when enabled.
    #[serde(default)]
    pub source: Option<String>,
    /// Set only by a user-initiated connection check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification: Option<CalendarVerification>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerificationState {
    Verified,
    Empty,
    Filtered,
    RefreshFailed,
    Superseded,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalendarVerification {
    pub state: VerificationState,
    pub fetched_count: Option<usize>,
    pub visible_count: Option<usize>,
    pub checked_at: String,
}

impl CalendarVerification {
    fn failed(state: VerificationState) -> Self {
        Self {
            state,
            fetched_count: None,
            visible_count: None,
            checked_at: Utc::now().to_rfc3339(),
        }
    }
}

struct FetchedWeek {
    fetched_count: usize,
    events: Vec<CalendarEvent>,
}

impl FetchedWeek {
    fn verification(&self, checked_at: String) -> CalendarVerification {
        let visible_count = self.events.len();
        let state = if visible_count > 0 {
            VerificationState::Verified
        } else if self.fetched_count == 0 {
            VerificationState::Empty
        } else {
            VerificationState::Filtered
        };
        CalendarVerification {
            state,
            fetched_count: Some(self.fetched_count),
            visible_count: Some(visible_count),
            checked_at,
        }
    }
}

// ---------------------------------------------------------------------------
// Shared state
// ---------------------------------------------------------------------------

pub(crate) struct CalendarState {
    client: RwLock<Option<Arc<Source>>>,
    selection: Mutex<()>,
    selection_version: AtomicU64,
    status: RwLock<CalendarStatus>,
    /// All timed events from now-15min through end of tomorrow (local).
    pub(crate) upcoming: RwLock<Vec<CalendarEvent>>,
    /// Serializes reads and atomic replacements of the recovered-event file.
    recovered: Mutex<()>,
    pending: Mutex<Option<(CalendarEvent, DateTime<Utc>)>>,
    /// Event ids recorded or dismissed this app session (auto-record skips them).
    excluded: Mutex<HashSet<String>>,
    /// Event the user picked for the recording already in progress (no age limit).
    attach_running: Mutex<Option<CalendarEvent>>,
    /// When the event list was last refreshed from the source (RFC3339).
    updated_at: RwLock<Option<String>>,
}

pub(crate) static STATE: Lazy<CalendarState> = Lazy::new(|| CalendarState {
    client: RwLock::new(None),
    selection: Mutex::new(()),
    selection_version: AtomicU64::new(0),
    status: RwLock::new(CalendarStatus {
        enabled: false,
        reason: Some("Calendar not initialized".to_string()),
        source: None,
        verification: None,
    }),
    upcoming: RwLock::new(Vec::new()),
    recovered: Mutex::new(()),
    pending: Mutex::new(None),
    excluded: Mutex::new(HashSet::new()),
    attach_running: Mutex::new(None),
    updated_at: RwLock::new(None),
});

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CalendarPreference {
    Google,
    Claude,
    ChatGpt,
    Apple,
}

impl CalendarPreference {
    fn from_store(value: Option<&str>) -> Self {
        match value {
            Some("claude") => Self::Claude,
            Some("chatgpt") => Self::ChatGpt,
            Some("apple") if cfg!(target_os = "macos") => Self::Apple,
            _ => Self::Google,
        }
    }
}

/// Use the private calendar link when one is configured, otherwise the selected source.
pub(crate) async fn init_client<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    ical_url: Option<String>,
    preference: CalendarPreference,
) -> bool {
    if let Some(url) = ical_url {
        *STATE.client.write().await = Some(Arc::new(Source::Ical(Arc::new(IcalClient::new(url)))));
        *STATE.status.write().await = CalendarStatus {
            enabled: true,
            reason: None,
            source: Some("ical".to_string()),
            verification: None,
        };
        log::info!("Calendar: using private iCal link");
        return true;
    }
    if preference == CalendarPreference::ChatGpt {
        let Ok(app_data) = app.path().app_data_dir() else {
            *STATE.client.write().await = None;
            *STATE.status.write().await = CalendarStatus {
                enabled: false,
                reason: Some("Graphite could not open its ChatGPT settings.".into()),
                source: None,
                verification: None,
            };
            return false;
        };
        select_chatgpt(ChatGptCalendar::new(app_data)).await;
        return true;
    }
    if preference == CalendarPreference::Apple {
        if let Some(id) = load_apple_calendar(app) {
            select_apple_calendar(id).await;
            return true;
        }
    }
    if preference == CalendarPreference::Claude {
        *STATE.client.write().await = Some(Arc::new(Source::Claude(Arc::new(ClaudeCalendar::new()))));
        *STATE.status.write().await = CalendarStatus {
            enabled: true,
            reason: None,
            source: Some("claude".to_string()),
            verification: None,
        };
        log::info!("Calendar: using the Claude Google connector");
        return true;
    }
    match google::AdcCredentials::load() {
        Ok(creds) => {
            *STATE.client.write().await =
                Some(Arc::new(Source::Google(Arc::new(GoogleCalendarClient::new(creds)))));
            *STATE.status.write().await = CalendarStatus {
                enabled: true,
                reason: None,
                source: Some("google".to_string()),
                verification: None,
            };
            log::info!("Calendar: Google credentials loaded, calendar integration enabled");
            true
        }
        Err(e) => {
            log::info!("Calendar: integration disabled ({})", e);
            *STATE.client.write().await = None;
            *STATE.status.write().await = CalendarStatus {
                enabled: false,
                reason: Some(e.to_string()),
                source: None,
                verification: None,
            };
            false
        }
    }
}

async fn client() -> Option<Arc<Source>> {
    STATE.client.read().await.clone()
}

/// Look up real names for attendees that only have an email handle (max 15 per call).
/// Quietly gives up for the session on an email when the directory can't answer.
pub(crate) async fn resolve_attendee_names(events: &[CalendarEvent]) {
    people::reload();
    let pending = people::unresolved(
        events
            .iter()
            .flat_map(|e| e.attendees.iter())
            .filter(|a| !a.is_self)
            .map(|a| (a.name.as_str(), a.email.as_str())),
    );
    if pending.is_empty() {
        return;
    }
    let Some(source) = client().await else { return };
    for email in pending.into_iter().take(15) {
        people::mark_tried(&email);
        match source.directory_name(&email).await {
            Ok(Some(name)) => {
                log::info!("Calendar: resolved a real name from the directory");
                people::remember(&email, &name);
            }
            Ok(None) => {}
            Err(e) => {
                log::info!("Calendar: directory lookup unavailable ({})", e);
                break; // scope/API problem: don't hammer it
            }
        }
    }
}

/// How far the calendar view reaches: from the start of today through the next 7 days.
const WEEK_EXTRA_DAYS: i64 = 6;

fn cache_path(source: Option<&Source>) -> Option<std::path::PathBuf> {
    let file = match source {
        Some(Source::ChatGpt(_)) => "calendar-cache-chatgpt.json",
        Some(Source::Apple(_)) => return None, // Never reuse another selected calendar's disk cache.
        _ => "calendar-cache.json",
    };
    dirs::home_dir().map(|h| h.join(".graphite").join(file))
}

/// Last good event list from disk (so Home is not empty while the first refresh runs).
pub(crate) async fn load_cache() {
    let selected = STATE.client.read().await;
    let Some(path) = cache_path(selected.as_deref()) else { return };
    let Ok(raw) = std::fs::read_to_string(&path) else { return };
    let Ok(v) = serde_json::from_str::<Value>(&raw) else { return };
    let (Some(at), Some(events)) = (v.get("updated_at").and_then(|x| x.as_str()), v.get("events")) else { return };
    let fresh = DateTime::parse_from_rfc3339(at).map_or(false, |t| Utc::now() - t.with_timezone(&Utc) < Duration::hours(24));
    if !fresh {
        return;
    }
    if let Ok(events) = serde_json::from_value::<Vec<CalendarEvent>>(events.clone()) {
        if STATE.upcoming.read().await.is_empty() {
            *STATE.upcoming.write().await = events;
            *STATE.updated_at.write().await = Some(at.to_string());
        }
    }
}

fn save_cache(source: &Source, events: &[CalendarEvent], at: &str) {
    let Some(path) = cache_path(Some(source)) else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("json.tmp");
    if let Ok(json) = serde_json::to_string(&serde_json::json!({"updated_at": at, "events": events})) {
        if std::fs::write(&tmp, json).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
}

/// Fetch the same timed rows used by Coming up. An explicit setup check uses a
/// fresh source instance, so its counts cannot come from an old cache or Add invite.
async fn fetch_week(source: &Source) -> anyhow::Result<FetchedWeek> {
    let now = chrono::Local::now();
    let from = start_of_today(&now);
    let to = end_of_day_plus(&now, WEEK_EXTRA_DAYS);
    let raw = source.list_events(from, to).await?;
    Ok(project_week(raw, from, to))
}

fn project_week(raw: Vec<Value>, from: DateTime<Utc>, to: DateTime<Utc>) -> FetchedWeek {
    let fetched_count = raw.len();
    let events = raw.iter().filter_map(parse_event)
        .filter(|event| event.bounds().is_some_and(|(start, end)| start < end && start < to && end > from))
        .collect();
    FetchedWeek { fetched_count, events }
}

// Call while holding the selected-source lock so an older refresh cannot
// publish its rows against a replacement connection.
async fn publish_week<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    source: &Source,
    events: &[CalendarEvent],
    at: &str,
) {
    *STATE.upcoming.write().await = events.to_vec();
    *STATE.updated_at.write().await = Some(at.to_string());
    STATE.status.write().await.reason = None;
    crate::tray::set_calendar_events(app, true, events);
    save_cache(source, events, at);
}

/// Fetch today + the next 7 days from the source and publish them (cache, tray, state).
pub(crate) async fn refresh_window<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> anyhow::Result<Vec<CalendarEvent>> {
    let source = client().await.ok_or_else(|| anyhow::anyhow!("calendar disabled"))?;
    let result = fetch_week(&source).await;
    if let Ok(week) = &result {
        resolve_attendee_names(&week.events).await;
    }
    let selected = STATE.client.read().await;
    if !selected.as_ref().is_some_and(|current| Arc::ptr_eq(current, &source)) {
        anyhow::bail!("Calendar source changed during refresh.");
    }
    let week = match result {
        Ok(week) => week,
        Err(error) => {
            STATE.status.write().await.reason = Some(error.to_string());
            return Err(error);
        }
    };
    publish_week(app, &source, &week.events, &Utc::now().to_rfc3339()).await;
    Ok(week.events)
}

#[derive(Debug, Serialize)]
pub struct WeekView {
    pub events: Vec<CalendarEvent>,
    pub updated_at: Option<String>,
    /// Plain-language problem with the last refresh, if any.
    pub error: Option<String>,
    pub enabled: bool,
    pub can_add_by_link: bool,
}

/// Everything from the start of today through the next 7 days (past events included), oldest first.
#[tauri::command]
pub async fn calendar_week() -> WeekView {
    let selected = STATE.client.read().await;
    let mut events = recovery::presented_events_for(selected.as_deref()).await;
    events.sort_by(|a, b| a.start.cmp(&b.start));
    let status = STATE.status.read().await.clone();
    WeekView {
        events,
        updated_at: STATE.updated_at.read().await.clone(),
        error: status.reason.clone(),
        enabled: status.enabled,
        can_add_by_link: matches!(selected.as_deref(), Some(Source::Claude(_) | Source::ChatGpt(_))),
    }
}

/// Refresh now (ignores the source's cache) and return the new week.
#[tauri::command]
pub async fn calendar_refresh(app: tauri::AppHandle<tauri::Wry>) -> WeekView {
    if let Some(c) = client().await {
        c.invalidate().await;
    }
    let _ = refresh_window(&app).await;
    calendar_week().await
}

/// Read a linked Google Calendar event and keep it in the local views for this week.
#[tauri::command]
pub async fn calendar_add_by_link(link: String) -> Result<CalendarEvent, String> {
    recovery::add(&link).await
}

/// The calendar event a saved meeting was matched to, if any.
#[tauri::command]
pub async fn calendar_event_for_meeting(
    state: tauri::State<'_, crate::state::AppState>,
    meeting_id: String,
) -> Result<Option<CalendarEvent>, String> {
    use sqlx::Row;
    let row = sqlx::query("SELECT calendar_event_json FROM meetings WHERE id = ?")
        .bind(&meeting_id)
        .fetch_optional(state.db_manager.pool())
        .await
        .map_err(|e| e.to_string())?;
    Ok(row
        .and_then(|r| r.try_get::<Option<String>, _>("calendar_event_json").ok().flatten())
        .and_then(|j| serde_json::from_str(&j).ok()))
}

/// Fetch and normalize events overlapping the window.
pub(crate) async fn fetch_events(
    time_min: DateTime<Utc>,
    time_max: DateTime<Utc>,
) -> anyhow::Result<Vec<CalendarEvent>> {
    let client = client()
        .await
        .ok_or_else(|| anyhow::anyhow!("calendar disabled"))?;
    fetch_from_source(&client, time_min, time_max).await
}

async fn fetch_from_source(
    source: &Source,
    time_min: DateTime<Utc>,
    time_max: DateTime<Utc>,
) -> anyhow::Result<Vec<CalendarEvent>> {
    let raw = source.list_events(time_min, time_max).await?;
    Ok(raw.iter().filter_map(parse_event).collect())
}

// ---------------------------------------------------------------------------
// Pure helpers (unit tested)
// ---------------------------------------------------------------------------

static VIDEO_URL_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r#"(?i)https?://(?:[a-z0-9-]+\.)*(?:zoom\.us|zoomgov\.com|teams\.microsoft\.com|teams\.live\.com|meet\.google\.com|tel\.meet)(?:/[^\s"'<>]*)?"#,
    )
    .expect("valid video url regex")
});

static DEFAULT_TITLE_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"^Meeting (?:\d{2}_\d{2}_\d{2}_\d{2}_\d{2}_\d{2}|\d{4}-\d{2}-\d{2}_\d{2}-\d{2}-\d{2})$").expect("valid title regex")
});

/// True when the title is still auto-generated: frontend "Meeting dd_mm_yy_hh_mm_ss"
/// or backend fallback "Meeting YYYY-MM-DD_HH-MM-SS".
pub fn is_default_title(title: &str) -> bool {
    DEFAULT_TITLE_RE.is_match(title.trim())
}

fn find_video_url_in_text(text: &str) -> Option<String> {
    let m = VIDEO_URL_RE.find(text)?;
    let url = m
        .as_str()
        .replace("&amp;", "&")
        .trim_end_matches(|c| matches!(c, '.' | ',' | ';' | ')' | ']'))
        .to_string();
    Some(url)
}

/// Detect a joinable video link: hangoutLink, conferenceData entry points,
/// then location / description text.
pub fn detect_video_url(raw: &Value) -> Option<String> {
    if let Some(link) = raw.get("hangoutLink").and_then(|v| v.as_str()) {
        if !link.is_empty() {
            return Some(link.to_string());
        }
    }

    // Connector-shaped events: hangoutLink is null; the link is in conferenceUrl / videoEntryPoint.
    for ptr in ["/conferenceUrl", "/conferenceData/videoEntryPoint/uri", "/conferenceData/moreDetailsEntryPoint/uri"] {
        if let Some(u) = raw.pointer(ptr).and_then(|v| v.as_str()).filter(|u| u.starts_with("http")) {
            return Some(u.to_string());
        }
    }

    if let Some(eps) = raw
        .pointer("/conferenceData/entryPoints")
        .and_then(|v| v.as_array())
    {
        let uri_of = |ep: &Value| ep.get("uri").and_then(|u| u.as_str()).map(String::from);
        if let Some(uri) = eps
            .iter()
            .find(|ep| ep.get("entryPointType").and_then(|t| t.as_str()) == Some("video"))
            .and_then(uri_of)
        {
            return Some(uri);
        }
        if let Some(uri) = eps
            .iter()
            .filter_map(uri_of)
            .find(|u| u.starts_with("http"))
        {
            return Some(uri);
        }
    }

    for field in ["location", "description", "htmlLink"] {
        if let Some(text) = raw.get(field).and_then(|v| v.as_str()) {
            if let Some(url) = find_video_url_in_text(text) {
                return Some(url);
            }
        }
    }
    None
}

/// Normalize a raw Google event. Returns None for cancelled, all-day, and
/// events the user (attendee self=true) declined.
pub fn parse_event(raw: &Value) -> Option<CalendarEvent> {
    if raw.get("status").and_then(|v| v.as_str()) == Some("cancelled") {
        return None;
    }
    // All-day events have start.date, not start.dateTime.
    let start = raw.pointer("/start/dateTime")?.as_str()?.to_string();
    let end = raw.pointer("/end/dateTime")?.as_str()?.to_string();
    let id = raw.get("id")?.as_str()?.to_string();

    let raw_attendees = raw
        .get("attendees")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let declined = raw_attendees.iter().any(|a| {
        a.get("self").and_then(|v| v.as_bool()) == Some(true)
            && a.get("responseStatus").and_then(|v| v.as_str()) == Some("declined")
    });
    if declined {
        return None;
    }

    let attendees = raw_attendees
        .iter()
        .filter(|a| a.get("resource").and_then(|v| v.as_bool()) != Some(true))
        .filter_map(|a| {
            let email = a.get("email").and_then(Value::as_str).unwrap_or_default().to_string();
            let name = a
                .get("displayName")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(String::from)
                .or_else(|| people::lookup(&email))
                .unwrap_or_else(|| email.split('@').next().unwrap_or(&email).to_string());
            if email.is_empty() && name.is_empty() {
                return None;
            }
            Some(CalendarAttendee {
                name,
                email,
                response_status: a
                    .get("responseStatus")
                    .and_then(|v| v.as_str())
                    .map(String::from),
                organizer: a.get("organizer").and_then(|v| v.as_bool()).unwrap_or(false),
                is_self: a.get("self").and_then(|v| v.as_bool()).unwrap_or(false),
            })
        })
        .collect();

    let str_field = |k: &str| {
        raw.get(k)
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(String::from)
    };

    Some(CalendarEvent {
        id,
        summary: str_field("summary")
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|| "(No title)".to_string()),
        start,
        end,
        attendees,
        organizer: raw
            .pointer("/organizer/email")
            .and_then(|v| v.as_str())
            .map(String::from),
        html_link: str_field("htmlLink"),
        location: str_field("location"),
        description: str_field("description")
            .map(|d| d.chars().take(DESCRIPTION_MAX_CHARS).collect()),
        video_url: detect_video_url(raw),
    })
}

/// Best event for a recording window (same rule as import-graphite.py
/// match_event): overlap >= 25% of the recording or of the event; prefer
/// larger overlap, then events with attendees, then shorter events.
pub fn best_match(
    events: &[CalendarEvent],
    rec_start: DateTime<Utc>,
    rec_end: DateTime<Utc>,
) -> Option<CalendarEvent> {
    let rec_secs = (rec_end - rec_start).num_seconds().max(1) as f64;
    let mut best: Option<(&CalendarEvent, (bool, i64, i64, usize, i64))> = None;

    for e in events {
        let Some((es, ee)) = e.bounds() else { continue };
        let ov = (rec_end.min(ee) - rec_start.max(es)).num_seconds();
        if ov <= 0 {
            continue;
        }
        let ev_secs = (ee - es).num_seconds().max(1) as f64;
        let frac = (ov as f64 / rec_secs).max(ov as f64 / ev_secs);
        if frac < MIN_OVERLAP_FRAC {
            continue;
        }
        // Real meetings (other people on the invite) beat solo blocks; then how much of the
        // EVENT the recording covers (a 30-min call beats a 3-hour block), then raw overlap.
        let others = e.attendees.iter().filter(|a| !a.is_self).count();
        let cover = ((ov as f64 / ev_secs) * 10.0).round() as i64;
        let score = (others > 0, cover, ov, e.attendees.len().min(2), -(ee - es).num_seconds());
        if best.as_ref().map_or(true, |(_, s)| score > *s) {
            best = Some((e, score));
        }
    }
    best.map(|(e, _)| e.clone())
}

/// Start of today in `now`'s timezone, as UTC.
pub fn start_of_today<Tz: TimeZone>(now: &DateTime<Tz>) -> DateTime<Utc> {
    now.timezone()
        .from_local_datetime(&now.date_naive().and_time(NaiveTime::MIN))
        .earliest()
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or_else(|| now.with_timezone(&Utc) - Duration::hours(24))
}

/// End of the day `extra_days` after today (local), as UTC.
pub fn end_of_day_plus<Tz: TimeZone>(now: &DateTime<Tz>, extra_days: i64) -> DateTime<Utc> {
    let midnight = (now.date_naive() + Duration::days(extra_days + 1)).and_time(NaiveTime::MIN);
    now.timezone()
        .from_local_datetime(&midnight)
        .earliest()
        .or_else(|| now.timezone().from_local_datetime(&(midnight + Duration::hours(1))).earliest())
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or_else(|| now.with_timezone(&Utc) + Duration::hours(24 * (extra_days + 1)))
}

/// End of tomorrow (= start of the day after tomorrow) in `now`'s timezone,
/// as UTC. Used as the poller's fetch horizon.
pub fn end_of_tomorrow<Tz: TimeZone>(now: &DateTime<Tz>) -> DateTime<Utc> {
    let day_after = now.date_naive() + Duration::days(2);
    let midnight = day_after.and_time(NaiveTime::MIN);
    now.timezone()
        .from_local_datetime(&midnight)
        .earliest()
        // Midnight skipped by a DST jump: fall back to 1am.
        .or_else(|| now.timezone().from_local_datetime(&(midnight + Duration::hours(1))).earliest())
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or_else(|| now.with_timezone(&Utc) + Duration::hours(48))
}

/// The one other person on a 1:1: you are an attendee and exactly one other
/// real attendee exists. Lets "Others" be shown by name without any audio work.
pub fn one_other_name(event: &CalendarEvent) -> Option<String> {
    if !event.attendees.iter().any(|a| a.is_self) {
        return None;
    }
    let others: Vec<&CalendarAttendee> = event.attendees.iter().filter(|a| !a.is_self).collect();
    (others.len() == 1 && !others[0].name.trim().is_empty())
        .then(|| people::lookup(&others[0].email).unwrap_or_else(|| others[0].name.trim().to_string()))
}

static CALL_TITLE: std::sync::Mutex<Option<(String, std::time::Instant)>> = std::sync::Mutex::new(None);

/// The title of the call on screen ("Meet - Leaders Weekly" gives "Leaders Weekly"), noted by
/// the call watchers so a double-booked slot can pick the meeting you are actually in.
pub fn set_call_title(title: &str) {
    let t = title.trim().strip_prefix("Meet - ").unwrap_or(title.trim()).trim();
    if !t.is_empty() {
        *CALL_TITLE.lock().unwrap_or_else(|e| e.into_inner()) = Some((t.to_string(), std::time::Instant::now()));
    }
}

/// The call title noted in the last 20 minutes, if any.
pub fn call_title() -> Option<String> {
    let g = CALL_TITLE.lock().unwrap_or_else(|e| e.into_inner());
    g.as_ref().filter(|(_, at)| at.elapsed() < std::time::Duration::from_secs(20 * 60)).map(|(t, _)| t.clone())
}

/// Should the poller prompt for this event right now?
pub fn should_prompt(event: &CalendarEvent, now: DateTime<Utc>) -> bool {
    if event.video_url.is_none() {
        return false;
    }
    let Some((start, end)) = event.bounds() else { return false };
    if end <= now {
        return false;
    }
    start <= now + PROMPT_BEFORE && now - start < PROMPT_AFTER
}

// ---------------------------------------------------------------------------
// Save-time attachment
// ---------------------------------------------------------------------------

/// Recording window from the meeting folder's metadata.json
/// (created_at .. completed_at, or created_at + duration_seconds).
fn recording_window_from_metadata(folder: &Path) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
    let raw = std::fs::read_to_string(folder.join("metadata.json")).ok()?;
    let v: Value = serde_json::from_str(&raw).ok()?;
    let parse = |k: &str| {
        v.get(k)
            .and_then(|x| x.as_str())
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|d| d.with_timezone(&Utc))
    };
    let start = parse("created_at")?;
    let end = parse("completed_at")
        .or_else(|| {
            v.get("duration_seconds")
                .and_then(|d| d.as_f64())
                .map(|secs| start + Duration::milliseconds((secs * 1000.0) as i64))
        })
        .unwrap_or_else(Utc::now);
    Some((start, end.max(start)))
}

fn write_event_to_metadata(folder: &Path, event_json: &Value) -> anyhow::Result<()> {
    let path = folder.join("metadata.json");
    if !path.exists() {
        return Ok(());
    }
    let raw = std::fs::read_to_string(&path)?;
    let mut v: Value = serde_json::from_str(&raw)?;
    let Some(obj) = v.as_object_mut() else {
        anyhow::bail!("metadata.json root is not an object");
    };
    obj.insert("calendar_event".to_string(), event_json.clone());
    let tmp = folder.join(format!(".metadata.json.calendar.{}.tmp", uuid::Uuid::new_v4()));
    std::fs::write(&tmp, serde_json::to_string_pretty(&v)?)?;
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

/// Apply the live "Speaker N = person" choices (speaker_names.json in the recording folder) to the saved transcript.
async fn apply_speaker_names(pool: &SqlitePool, meeting_id: &str, folder: Option<&Path>) -> HashSet<String> {
    let mut manual_names = HashSet::new();
    let Some(folder) = folder else { return manual_names };
    let Ok(raw) = std::fs::read_to_string(folder.join("speaker_names.json")) else { return manual_names };
    let Ok(names) = serde_json::from_str::<std::collections::HashMap<String, String>>(&raw) else { return manual_names };
    for (label, name) in names {
        let name = name.trim();
        if name.is_empty() || name == label || !label.starts_with("Speaker ") {
            continue;
        }
        manual_names.insert(name.to_owned());
        if let Err(e) = sqlx::query("UPDATE transcripts SET speaker = ? WHERE meeting_id = ? AND speaker = ?")
            .bind(name)
            .bind(meeting_id)
            .bind(&label)
            .execute(pool)
            .await
        {
            log::warn!("Calendar: failed to apply speaker name for {}: {}", meeting_id, e);
        }
    }
    manual_names
}

fn canonical_speaker_name(label: &str, attendees: &[CalendarAttendee], manual_names: &HashSet<String>) -> Option<String> {
    if manual_names.contains(label) || matches!(label, "You" | "Others" | "Unknown speaker") || label.starts_with("Speaker ") {
        return None;
    }
    let mut matches = attendees.iter().filter(|attendee| crate::capture::names::matches_attendee(label, attendee));
    let attendee = matches.next()?;
    if attendee.is_self || matches.next().is_some() {
        return None;
    }
    let name = people::lookup(&attendee.email).unwrap_or_else(|| attendee.name.trim().to_owned());
    (!name.is_empty() && name != label).then_some(name)
}

async fn canonicalize_saved_speaker_names(
    pool: &SqlitePool,
    meeting_id: &str,
    attendees: &[CalendarAttendee],
    manual_names: &HashSet<String>,
) -> Result<(), sqlx::Error> {
    let mut transaction = pool.begin().await?;
    let labels = sqlx::query_scalar::<_, String>(
        "SELECT DISTINCT speaker FROM transcripts WHERE meeting_id = ? AND speaker IS NOT NULL",
    )
    .bind(meeting_id)
    .fetch_all(&mut *transaction)
    .await?;
    for label in labels {
        let Some(name) = canonical_speaker_name(&label, attendees, manual_names) else { continue };
        sqlx::query("UPDATE transcripts SET speaker = ? WHERE meeting_id = ? AND speaker = ?")
            .bind(name)
            .bind(meeting_id)
            .bind(label)
            .execute(&mut *transaction)
            .await?;
    }
    transaction.commit().await
}

/// Suggestions use the actual recording start, never the later save time.
#[tauri::command]
pub async fn calendar_link_choices(
    state: tauri::State<'_, crate::state::AppState>,
    meeting_id: String,
) -> Result<Vec<CalendarEvent>, String> {
    saved_link_choices(state.db_manager.pool(), &meeting_id).await.map_err(|e| e.to_string())
}

async fn saved_link_choices(pool: &SqlitePool, meeting_id: &str) -> Result<Vec<CalendarEvent>, sqlx::Error> {
    let folder: Option<String> = sqlx::query_scalar(
        "SELECT folder_path FROM meetings WHERE id = ? AND calendar_event_json IS NULL AND folder_path IS NOT NULL",
    )
    .bind(meeting_id)
    .fetch_optional(pool)
    .await?;
    let Some((started, _)) = folder.as_deref().filter(|p| !p.is_empty())
        .and_then(|p| recording_window_from_metadata(Path::new(p))) else {
        return Ok(vec![]);
    };
    Ok(STATE.upcoming.read().await.iter()
        .filter(|e| e.bounds().is_some_and(|(start, end)| start <= started && started < end))
        .cloned()
        .collect())
}

/// Attach an explicitly selected invite to an independent saved note. Never consume
/// the pending event of another recording, merge notes, or rewrite saved speakers.
#[tauri::command]
pub async fn calendar_attach_to_saved(
    state: tauri::State<'_, crate::state::AppState>,
    meeting_id: String,
    event: CalendarEvent,
) -> Result<String, String> {
    link_saved_note(state.db_manager.pool(), &meeting_id, &event)
        .await
        .map_err(|e| e.to_string())
}

async fn link_saved_note(
    pool: &SqlitePool,
    meeting_id: &str,
    event: &CalendarEvent,
) -> anyhow::Result<String> {
    let event_json = serde_json::to_value(event)?;
    let mut tx = pool.begin().await?;
    let (mut title, folder): (String, Option<String>) = sqlx::query_as(
        "UPDATE meetings SET calendar_event_json = ?, updated_at = ?
         WHERE id = ? AND calendar_event_json IS NULL RETURNING title, folder_path",
    )
    .bind(event_json.to_string())
    .bind(Utc::now())
    .bind(meeting_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| anyhow::anyhow!("This note is already linked or no longer exists."))?;
    if is_default_title(&title) && !event.summary.trim().is_empty() {
        title = event.summary.clone();
        sqlx::query("UPDATE meetings SET title = ? WHERE id = ?")
            .bind(&title).bind(meeting_id).execute(&mut *tx).await?;
        sqlx::query("UPDATE transcript_chunks SET meeting_name = ? WHERE meeting_id = ?")
            .bind(&title).bind(meeting_id).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    if let Some(folder) = folder.filter(|path| !path.is_empty()) {
        if let Err(e) = write_event_to_metadata(Path::new(&folder), &event_json) {
            log::warn!("Calendar: failed to write calendar_event to metadata.json: {e}");
        }
    }
    Ok(title)
}

/// Only a chosen event can supply a title, attendees or speaker labels.
/// Overlap with an invite is a suggestion, never consent to link the note.
/// Never fails the save: all errors are logged and swallowed.
pub async fn attach_to_saved_meeting(
    pool: &SqlitePool,
    meeting_id: &str,
    meeting_title: &str,
    folder_path: Option<&str>,
) -> Option<String> {
    let manual_speaker_names = apply_speaker_names(pool, meeting_id, folder_path.map(Path::new)).await;
    if let Some(f) = folder_path.map(Path::new) {
        // Names the call app showed while people spoke (runs before manual choices are lost: it
        // only touches lines still labelled Others / Speaker N).
        let n = crate::capture::names::apply(pool, meeting_id, f, &manual_speaker_names).await;
        if n > 0 {
            log::info!("Speaker names: {} line(s) named from the call app", n);
        }
    }
    let forced = STATE.attach_running.lock().await.take();
    let pending = STATE.pending.lock().await.take();
    let folder = folder_path.map(Path::new);
    let event = forced.or_else(|| {
        let (event, clicked_at) = pending?;
        if let Some((start, _)) = folder.and_then(recording_window_from_metadata) {
            if (start - clicked_at).num_seconds().abs() > PENDING_MAX_AGE.num_seconds() {
                return None;
            }
        }
        Some(event)
    })?;

    let event_json = serde_json::to_value(&event).ok()?;
    let event_str = event_json.to_string();

    if let Err(e) = crate::database::repositories::meeting::MeetingsRepository::set_calendar_event(
        pool, meeting_id, &event_str,
    )
    .await
    {
        log::warn!("Calendar: failed to store event on meeting {}: {}", meeting_id, e);
    }

    if let Some(folder) = folder {
        if let Err(e) = write_event_to_metadata(folder, &event_json) {
            log::warn!("Calendar: failed to write calendar_event to metadata.json: {}", e);
        }
    }

    log::info!("Calendar: attached event {} to meeting {}", event.id, meeting_id);

    if let Err(error) = canonicalize_saved_speaker_names(pool, meeting_id, &event.attendees, &manual_speaker_names).await {
        log::warn!("Calendar: failed to normalize saved speaker names: {error}");
    }

    // 1:1: show the other person by name instead of "Others".
    if let Some(name) = one_other_name(&event) {
        // A 1:1 has exactly one remote voice, so "Speaker N" lines are that same person
        // split up by the voice labeller; fold them in too. Your own lines say "You".
        match sqlx::query("UPDATE transcripts SET speaker = ? WHERE meeting_id = ? AND (speaker = 'Others' OR speaker LIKE 'Speaker %')")
            .bind(&name)
            .bind(meeting_id)
            .execute(pool)
            .await
        {
            Ok(r) => log::info!("Calendar: labelled {} 'Others' lines as the 1:1 attendee", r.rows_affected()),
            Err(e) => log::warn!("Calendar: failed to name 1:1 speaker for {}: {}", meeting_id, e),
        }
    }

    if is_default_title(meeting_title) && !event.summary.is_empty() {
        match crate::database::repositories::meeting::MeetingsRepository::update_meeting_name(
            pool,
            meeting_id,
            &event.summary,
        )
        .await
        {
            Ok(true) => return Some(event.summary.clone()),
            Ok(false) => {}
            Err(e) => log::warn!("Calendar: failed to rename meeting {}: {}", meeting_id, e),
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Tauri commands
// ---------------------------------------------------------------------------

const SOURCE_KEY: &str = "calendar_source";

async fn begin_selection() -> u64 {
    let _selection = STATE.selection.lock().await;
    STATE.selection_version.fetch_add(1, Ordering::SeqCst) + 1
}

fn selection_is_current(version: u64) -> bool {
    STATE.selection_version.load(Ordering::SeqCst) == version
}

fn ready_week(
    fetched: anyhow::Result<FetchedWeek>,
    still_current: bool,
) -> Result<FetchedWeek, CalendarVerification> {
    if !still_current {
        return Err(CalendarVerification::failed(VerificationState::Superseded));
    }
    fetched.map_err(|_| CalendarVerification::failed(VerificationState::RefreshFailed))
}

async fn check_and_select(
    app: &tauri::AppHandle<tauri::Wry>,
    version: u64,
    source: Source,
    setting: Option<(&str, Value)>,
) -> Result<CalendarVerification, String> {
    use tauri_plugin_store::StoreExt;
    let fetched = fetch_week(&source).await;
    let _selection = STATE.selection.lock().await;
    let week = match ready_week(fetched, selection_is_current(version)) {
        Ok(week) => week,
        Err(verification) => return Ok(verification),
    };
    let mut selected = STATE.client.write().await;
    let store = app.store(ical::STORE_FILE).map_err(|_| "Could not open calendar settings.")?;
    let mut settings = vec![(SOURCE_KEY, serde_json::json!(source.name()))];
    let claude_tool = setting.as_ref()
        .filter(|(key, _)| *key == TOOL_KEY)
        .and_then(|(_, value)| value.as_str())
        .map(String::from);
    settings.extend(setting);
    let previous = settings.iter().map(|(key, _)| (*key, store.get(*key))).collect::<Vec<_>>();
    for (key, value) in settings {
        store.set(key, value);
    }
    if store.save().is_err() {
        for (key, value) in previous {
            if let Some(value) = value {
                store.set(key, value);
            } else {
                store.delete(key);
            }
        }
        return Err("Could not save calendar settings.".into());
    }
    if let Some(tool) = claude_tool {
        claude_cal::set_preferred(Some(tool));
    }
    let at = Utc::now().to_rfc3339();
    *STATE.status.write().await = CalendarStatus {
        enabled: true,
        reason: None,
        source: Some(source.name().to_string()),
        verification: None,
    };
    publish_week(app, &source, &week.events, &at).await;
    *selected = Some(Arc::new(source));
    Ok(week.verification(at))
}

async fn status_after_check(version: u64, verification: CalendarVerification) -> CalendarStatus {
    let mut status = calendar_status().await;
    let verification = verification_for_selection(version, verification);
    status.reason = match verification.state {
        VerificationState::RefreshFailed => Some("Graphite could not refresh Coming up from this calendar.".into()),
        VerificationState::Superseded => Some("Another calendar selection replaced this check.".into()),
        _ => None,
    };
    status.verification = Some(verification);
    status
}

fn verification_for_selection(version: u64, verification: CalendarVerification) -> CalendarVerification {
    if selection_is_current(version) {
        verification
    } else {
        CalendarVerification::failed(VerificationState::Superseded)
    }
}

pub(crate) fn load_preference<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> CalendarPreference {
    use tauri_plugin_store::StoreExt;
    let stored = app.store(ical::STORE_FILE).ok().and_then(|st| st.get(SOURCE_KEY));
    CalendarPreference::from_store(stored.as_ref().and_then(Value::as_str))
}

/// Pick the calendar source: "claude" (your Claude Google connector) or "google" (gcloud sign-in).
#[tauri::command]
pub async fn calendar_set_source(app: tauri::AppHandle<tauri::Wry>, source: String) -> Result<CalendarStatus, String> {
    use tauri_plugin_store::StoreExt;
    if source != "claude" && source != "google" {
        return Err("unknown source".to_string());
    }
    let version = begin_selection().await;
    let _selection = STATE.selection.lock().await;
    if !selection_is_current(version) {
        return Err("Another calendar selection replaced this check.".into());
    }
    let store = app.store(ical::STORE_FILE).map_err(|e| format!("Failed to access store: {}", e))?;
    let preference = CalendarPreference::from_store(Some(&source));
    store.set(SOURCE_KEY, serde_json::json!(source));
    store.save().map_err(|e| format!("Failed to save store: {}", e))?;
    if !init_client(&app, load_ical_url(&app), preference).await {
        STATE.upcoming.write().await.clear();
        *STATE.updated_at.write().await = None;
        crate::tray::set_calendar_events(&app, false, &[]);
        return Ok(STATE.status.read().await.clone());
    }
    // Refresh now; the first Claude fetch takes a while, so the UI shows the status immediately.
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let _ = refresh_window(&handle).await;
    });
    Ok(STATE.status.read().await.clone())
}

const TOOL_KEY: &str = "calendar_claude_tool";

/// The connector tool the setup check proved works, saved so it survives a restart.
pub(crate) fn load_claude_tool<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> Option<String> {
    use tauri_plugin_store::StoreExt;
    app.store(ical::STORE_FILE)
        .ok()?
        .get(TOOL_KEY)?
        .as_str()
        .map(String::from)
        .filter(|t| !t.is_empty())
}

/// Look at Claude Code and say what, if anything, is missing for the calendar. Changes nothing.
#[tauri::command]
pub async fn calendar_diagnose() -> doctor::Check {
    doctor::run_check(false).await
}

/// Check the Claude connection and publish a fresh Coming up snapshot before
/// reporting success. An older connection remains active if the read fails.
#[tauri::command]
pub async fn calendar_connect(app: tauri::AppHandle<tauri::Wry>) -> Result<doctor::Check, String> {
    if load_ical_url(&app).is_some() {
        return Err("Remove the private calendar link before switching calendar connections.".into());
    }
    let version = begin_selection().await;
    let mut check = doctor::run_check(false).await;
    if !selection_is_current(version) {
        check.finish_verification(CalendarVerification::failed(VerificationState::Superseded));
        return Ok(check);
    }
    if let Some(tool) = check.tool.clone().filter(|_| check.ok) {
        let source = Source::Claude(Arc::new(ClaudeCalendar::for_tool(tool.clone())));
        let verification = check_and_select(
            &app, version, source, Some((TOOL_KEY, serde_json::json!(tool))),
        ).await?;
        check.finish_verification(verification_for_selection(version, verification));
    }
    Ok(check)
}

async fn select_chatgpt(calendar: ChatGptCalendar) {
    *STATE.client.write().await = Some(Arc::new(Source::ChatGpt(calendar)));
    *STATE.status.write().await = CalendarStatus {
        enabled: true,
        reason: None,
        source: Some("chatgpt".to_string()),
        verification: None,
    };
    log::info!("Calendar: using the ChatGPT Google Calendar connection");
}

/// Prove the connected app can read the displayed calendar before switching providers.
#[tauri::command]
pub async fn calendar_connect_chatgpt(
    app: tauri::AppHandle<tauri::Wry>,
) -> Result<CalendarStatus, String> {
    if load_ical_url(&app).is_some() {
        return Err("Remove the private calendar link before switching calendar connections.".into());
    }
    let version = begin_selection().await;
    let app_data = app.path().app_data_dir().map_err(|_| "Graphite could not open its ChatGPT settings.")?;
    let source = Source::ChatGpt(ChatGptCalendar::new(app_data));
    let verification = check_and_select(&app, version, source, None).await?;
    Ok(status_after_check(version, verification).await)
}

const APPLE_CALENDAR_KEY: &str = "apple_calendar_id";

fn load_apple_calendar<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> Option<String> {
    use tauri_plugin_store::StoreExt;
    app.store(ical::STORE_FILE).ok()?.get(APPLE_CALENDAR_KEY)?
        .as_str().filter(|id| !id.is_empty()).map(String::from)
}

async fn select_apple_calendar(id: String) {
    *STATE.client.write().await = Some(Arc::new(Source::Apple(id)));
    *STATE.status.write().await = CalendarStatus {
        enabled: true,
        reason: None,
        source: Some("apple".to_string()),
        verification: None,
    };
}

#[tauri::command]
pub async fn calendar_list_apple() -> Result<Vec<system_calendar::CalendarChoice>, String> {
    system_calendar::list_calendars().await
}

#[tauri::command]
pub async fn calendar_connect_apple(
    app: tauri::AppHandle<tauri::Wry>,
    id: Option<String>,
) -> Result<CalendarStatus, String> {
    if load_ical_url(&app).is_some() {
        return Err("Remove the private calendar link before switching calendar connections.".into());
    }
    let id = id.or_else(|| load_apple_calendar(&app)).ok_or("Choose an Apple Calendar to check first.")?;
    let version = begin_selection().await;
    // The Settings button obtains permission before showing choices. This command never prompts.
    let source = Source::Apple(id.clone());
    let verification = check_and_select(
        &app, version, source, Some((APPLE_CALENDAR_KEY, serde_json::json!(id))),
    ).await?;
    Ok(status_after_check(version, verification).await)
}

/// Saved iCal link from the app store, if any. Never logged.
pub(crate) fn load_ical_url<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> Option<String> {
    use tauri_plugin_store::StoreExt;
    app.store(ical::STORE_FILE)
        .ok()?
        .get(ical::STORE_KEY)?
        .as_str()
        .map(String::from)
        .filter(|u| !u.is_empty())
}

/// Connect (Some(url)) or disconnect (None) the private iCal link. A new link
/// is downloaded and parsed first; nothing is saved if that fails.
#[tauri::command]
pub async fn calendar_set_ical_url(
    app: tauri::AppHandle<tauri::Wry>,
    url: Option<String>,
) -> Result<CalendarStatus, String> {
    use tauri_plugin_store::StoreExt;
    let version = begin_selection().await;
    let _selection = STATE.selection.lock().await;
    if !selection_is_current(version) {
        return Err("Another calendar selection replaced this check.".into());
    }
    let store = app
        .store(ical::STORE_FILE)
        .map_err(|e| format!("Failed to access store: {}", e))?;

    match url.filter(|u| !u.trim().is_empty()) {
        Some(raw) => {
            let url = ical::normalize_url(&raw).map_err(|e| e.to_string())?;
            let probe = IcalClient::new(url.clone());
            let count = probe.validate().await.map_err(|e| e.to_string())?;
            store.set(ical::STORE_KEY, serde_json::json!(url));
            store.save().map_err(|e| format!("Failed to save store: {}", e))?;
            init_client(&app, Some(url), CalendarPreference::Google).await;
            log::info!("Calendar: iCal link connected ({} events in the next week)", count);
            // Show meetings right away instead of waiting for the next poll.
            let _ = refresh_window(&app).await;
        }
        None => {
            store.delete(ical::STORE_KEY);
            store.save().map_err(|e| format!("Failed to save store: {}", e))?;
            init_client(&app, None, load_preference(&app)).await;
            if !STATE.status.read().await.enabled {
                STATE.upcoming.write().await.clear();
                crate::tray::set_calendar_events(&app, false, &[]);
            }
            log::info!("Calendar: iCal link removed");
        }
    }
    Ok(STATE.status.read().await.clone())
}

#[tauri::command]
pub async fn calendar_status() -> CalendarStatus {
    let _selected = STATE.client.read().await;
    STATE.status.read().await.clone()
}

/// Upcoming (not yet ended) events in the next 12h, from the poller cache.
#[tauri::command]
pub async fn calendar_upcoming() -> Vec<CalendarEvent> {
    let now = Utc::now();
    let horizon = now + Duration::hours(LOOKAHEAD_HOURS);
    recovery::presented_events()
        .await
        .into_iter()
        .filter(|e| e.bounds().map_or(false, |(start, end)| end > now && start < horizon))
        .collect()
}

/// Everything not yet ended through the end of tomorrow, from the poller cache
/// (the Home screen's "Coming up").
#[tauri::command]
pub async fn calendar_agenda() -> Vec<CalendarEvent> {
    let now = Utc::now();
    recovery::presented_events()
        .await
        .into_iter()
        .filter(|e| e.bounds().map_or(false, |(_, end)| end > now))
        .collect()
}

#[derive(Debug, Serialize)]
pub struct HomeMeeting {
    pub id: String,
    pub title: String,
    /// Event start when the meeting matched a calendar event, else when it was saved. RFC3339.
    pub when: String,
    /// Other attendees' names (you excluded), empty when no calendar match.
    pub attendees: Vec<String>,
    /// Calendar event this recording belongs to (several recordings can share one).
    pub event_id: Option<String>,
}

/// Recent saved meetings with who was in them, for the Home list.
#[tauri::command]
pub async fn calendar_home_meetings(
    state: tauri::State<'_, crate::state::AppState>,
    limit: Option<i64>,
) -> Result<Vec<HomeMeeting>, String> {
    use sqlx::Row;
    let rows = sqlx::query(
        "SELECT id, title, created_at, calendar_event_json FROM meetings ORDER BY created_at DESC LIMIT ?",
    )
    .bind(limit.unwrap_or(60).clamp(1, 500))
    .fetch_all(state.db_manager.pool())
    .await
    .map_err(|e| e.to_string())?;

    Ok(rows
        .into_iter()
        .filter_map(|r| {
            let id: String = r.try_get("id").ok()?;
            let title: String = r.try_get("title").ok()?;
            let created: DateTime<Utc> = r.try_get("created_at").ok()?;
            let event: Option<CalendarEvent> = r
                .try_get::<Option<String>, _>("calendar_event_json")
                .ok()
                .flatten()
                .and_then(|j| serde_json::from_str(&j).ok());
            let event_id = event.as_ref().map(|e| e.id.clone());
            let (when, attendees) = match event {
                Some(e) => (
                    e.start.clone(),
                    e.attendees.iter().filter(|a| !a.is_self).map(|a| people::lookup(&a.email).unwrap_or_else(|| a.name.clone())).collect(),
                ),
                None => (created.to_rfc3339(), Vec::new()),
            };
            Some(HomeMeeting { id, title, when, attendees, event_id })
        })
        .collect())
}

/// "This is the meeting": attach the recording already in progress to this event.
#[tauri::command]
pub async fn calendar_attach_to_running(event: CalendarEvent) {
    STATE.excluded.lock().await.insert(event.id.clone());
    *STATE.attach_running.lock().await = Some(event);
}

async fn chosen_recording_event() -> Option<CalendarEvent> {
    if let Some(event) = STATE.attach_running.lock().await.clone() {
        return Some(event);
    }
    STATE.pending.lock().await.as_ref().map(|(event, _)| event.clone())
}

/// Only return an explicitly linked event. Agenda suggestions are separate.
#[tauri::command]
pub async fn calendar_current_event() -> Option<CalendarEvent> {
    let mut event = chosen_recording_event().await?;
    for a in event.attendees.iter_mut() {
        if let Some(name) = people::lookup(&a.email) {
            a.name = name;
        }
    }
    Some(event)
}

/// A 1:1 attendee is only a valid speaker hint after linking the event.
#[tauri::command]
pub async fn calendar_current_other_name() -> Option<String> {
    one_other_name(&chosen_recording_event().await?)
}

pub async fn current_other_count() -> Option<usize> {
    other_count(&chosen_recording_event().await?)
}

pub fn other_count(event: &CalendarEvent) -> Option<usize> {
    event
        .attendees
        .iter()
        .any(|a| a.is_self)
        .then(|| event.attendees.iter().filter(|a| !a.is_self).count())
}

#[tauri::command]
pub async fn calendar_event_for_window(
    start_rfc3339: String,
    end_rfc3339: String,
) -> Result<Option<CalendarEvent>, String> {
    if client().await.is_none() {
        return Ok(None);
    }
    let start = DateTime::parse_from_rfc3339(&start_rfc3339)
        .map_err(|e| format!("invalid start: {}", e))?
        .with_timezone(&Utc);
    let end = DateTime::parse_from_rfc3339(&end_rfc3339)
        .map_err(|e| format!("invalid end: {}", e))?
        .with_timezone(&Utc);
    let events = fetch_events(start, end.max(start)).await.map_err(|e| e.to_string())?;
    Ok(best_match(&events, start, end.max(start)))
}

/// Remember (or clear) the event a recording is being started for, so the
/// save path can attach it.
#[tauri::command]
pub async fn calendar_set_pending_event(event: Option<CalendarEvent>) {
    if let Some(e) = &event {
        STATE.excluded.lock().await.insert(e.id.clone());
    }
    *STATE.attach_running.lock().await = None;
    *STATE.pending.lock().await = event.map(|e| (e, Utc::now()));
}

/// The user dismissed the prompt for this event: don't auto-record or
/// re-prompt it on join this session.
#[tauri::command]
pub async fn calendar_dismiss_event(event_id: String) {
    STATE.excluded.lock().await.insert(event_id);
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn timed(id: &str, start: &str, end: &str) -> Value {
        json!({
            "id": id,
            "status": "confirmed",
            "summary": format!("Event {}", id),
            "htmlLink": "https://www.google.com/calendar/event?eid=x",
            "start": {"dateTime": start},
            "end": {"dateTime": end},
            "organizer": {"email": "boss@example.com"},
        })
    }

    #[tokio::test]
    async fn overlapping_invite_only_becomes_context_by_explicit_choice() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new().max_connections(1)
            .connect("sqlite::memory:").await.unwrap();
        sqlx::query("CREATE TABLE meetings (id TEXT PRIMARY KEY, title TEXT, updated_at TEXT, folder_path TEXT, calendar_event_json TEXT);
            CREATE TABLE transcripts (meeting_id TEXT, speaker TEXT);
            CREATE TABLE transcript_chunks (meeting_id TEXT, meeting_name TEXT);
            INSERT INTO transcripts VALUES ('note', 'Others')")
            .execute(&pool).await.unwrap();
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("metadata.json");
        let start = Utc::now();
        let mut raw = timed("invite", &start.to_rfc3339(), &(start + Duration::minutes(30)).to_rfc3339());
        raw["attendees"] = json!([{"email":"me@example.com","self":true},{"email":"iris@example.com","displayName":"Iris"}]);
        let invite = parse_event(&raw).unwrap();
        let mut ended = invite.clone();
        ended.start = (start - Duration::minutes(30)).to_rfc3339();
        ended.end = start.to_rfc3339();
        *STATE.upcoming.write().await = vec![ended, invite.clone()];
        std::fs::write(&path, json!({"created_at":start}).to_string()).unwrap();
        sqlx::query("INSERT INTO meetings (id,title,folder_path) VALUES ('note','Custom',?),('other','Meeting 01_01_26_11_00_00',NULL)")
            .bind(folder.path().to_str()).execute(&pool).await.unwrap();

        calendar_set_pending_event(Some(invite.clone())).await;
        assert_eq!(calendar_current_other_name().await.as_deref(), Some("Iris"));
        calendar_attach_to_running(invite.clone()).await;
        calendar_set_pending_event(None).await;
        assert!(calendar_current_event().await.is_none());
        assert!(calendar_current_other_name().await.is_none());
        assert_eq!(current_other_count().await, None);
        assert_eq!(attach_to_saved_meeting(&pool, "note", "Custom", folder.path().to_str()).await, None);
        assert!(!std::fs::read_to_string(&path).unwrap().contains("calendar_event"));
        assert_eq!(saved_link_choices(&pool, "note").await.unwrap(), vec![invite.clone()]);

        calendar_attach_to_running(invite.clone()).await;
        assert_eq!(current_other_count().await, Some(1));
        assert_eq!(link_saved_note(&pool, "note", &invite).await.unwrap(), "Custom");
        assert!(link_saved_note(&pool, "note", &invite).await.is_err());
        assert!(saved_link_choices(&pool, "note").await.unwrap().is_empty());
        let metadata: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(metadata["calendar_event"]["id"], "invite");
        assert_eq!(sqlx::query_scalar::<_, String>("SELECT speaker FROM transcripts").fetch_one(&pool).await.unwrap(), "Others");
        assert_eq!(attach_to_saved_meeting(&pool, "other", "Meeting 01_01_26_11_00_00", None).await, Some(invite.summary));
        STATE.upcoming.write().await.clear();
        STATE.excluded.lock().await.remove("invite");
    }

    fn fictional_week(raw: Vec<Value>) -> FetchedWeek {
        let from = "2026-12-15T00:00:00Z".parse().unwrap();
        project_week(raw, from, from + Duration::days(7))
    }

    #[test]
    fn lisa_fixture_connection_reads_events_but_none_can_appear_in_coming_up() {
        let fixture = vec![
            json!({"id":"all-day","start":{"date":"2026-12-15"},"end":{"date":"2026-12-16"}}),
            timed("outside-visible-week", "2026-12-28T15:00:00Z", "2026-12-28T15:30:00Z"),
            timed("invalid-clock", "bad-clock", "2026-12-15T15:30:00Z"),
        ];
        let week = fictional_week(fixture);
        assert!(week.events.is_empty());
        let proof = week.verification("fixture time".into());
        assert_eq!(proof.state, VerificationState::Filtered);
        assert_eq!((proof.fetched_count, proof.visible_count), (Some(3), Some(0)));

        let genuinely_empty = fictional_week(vec![]).verification("fixture time".into());
        assert_eq!(genuinely_empty.state, VerificationState::Empty);
        assert_eq!((genuinely_empty.fetched_count, genuinely_empty.visible_count), (Some(0), Some(0)));
    }

    #[test]
    fn lisa_fixture_fresh_timed_event_is_the_row_we_publish_to_coming_up() {
        let raw = timed("fictional-visible", "2026-12-15T15:00:00Z", "2026-12-15T15:30:00Z");
        let week = fictional_week(vec![raw]);
        assert_eq!(week.events.first().map(|event| event.id.as_str()), Some("fictional-visible"));
        let proof = week.verification("fixture time".into());
        assert_eq!(proof.state, VerificationState::Verified);
        assert_eq!((proof.fetched_count, proof.visible_count), (Some(1), Some(1)));
        let diagnostic = serde_json::to_string(&proof).unwrap();
        assert!(!diagnostic.contains("fictional-visible"));
        assert!(!diagnostic.contains("boss@example.com"));
    }

    #[test]
    fn lisa_fixture_stale_or_failed_candidate_has_no_week_to_publish() {
        let old = fictional_week(vec![
            timed("old-cached-row", "2026-12-15T15:00:00Z", "2026-12-15T15:30:00Z"),
        ]);
        let mut displayed_week = old.events;
        // A server error can contain private event titles. It is never used in the proof.
        match ready_week(Err(anyhow::anyhow!("private fictional event")), true) {
            Ok(candidate) => displayed_week = candidate.events,
            Err(proof) => {
                assert_eq!(proof.state, VerificationState::RefreshFailed);
                assert!(proof.visible_count.is_none());
                assert!(!serde_json::to_string(&proof).unwrap().contains("private fictional event"));
            }
        }
        assert_eq!(displayed_week[0].id, "old-cached-row");
        let late = fictional_week(vec![
            timed("late-previous-source", "2026-12-15T16:00:00Z", "2026-12-15T16:30:00Z"),
        ]);
        match ready_week(Ok(late), false) {
            Ok(candidate) => displayed_week = candidate.events,
            Err(proof) => assert_eq!(proof.state, VerificationState::Superseded),
        }
        assert_eq!(displayed_week[0].id, "old-cached-row");
    }

    #[test]
    fn apple_calendar_preserves_named_attendees_and_join_urls() {
        let raw = serde_json::json!({
            "id": "fixture",
            "summary": "Planning session",
            "start": {"dateTime":"2026-12-07T15:00:00Z"},
            "end": {"dateTime":"2026-12-07T15:30:00Z"},
            "htmlLink": "https://meet.google.com/abc-defg-hij",
            "attendees": [{"email":"","displayName":"Example Person","responseStatus":"accepted"}]
        });
        let event = parse_event(&raw).expect("fixture should be a timed event");
        assert_eq!(event.attendees[0].name, "Example Person");
        assert_eq!(event.video_url.as_deref(), Some("https://meet.google.com/abc-defg-hij"));
    }

    #[test]
    fn zoom_link_in_description() {
        let mut raw = timed("z", "2026-11-12T10:00:00-05:00", "2026-11-12T10:30:00-05:00");
        raw["description"] =
            json!("Join: <a href=\"https://example.zoom.us/j/123456?pwd=abc&amp;x=1\">Zoom</a>.");
        let e = parse_event(&raw).unwrap();
        assert_eq!(e.video_url.as_deref(), Some("https://example.zoom.us/j/123456?pwd=abc&x=1"));
    }

    #[test]
    fn teams_link_in_location() {
        let mut raw = timed("t", "2026-11-12T10:00:00Z", "2026-11-12T11:00:00Z");
        raw["location"] = json!("Microsoft Teams Meeting https://teams.microsoft.com/l/meetup-join/19%3ameeting_abc");
        let e = parse_event(&raw).unwrap();
        assert!(e.video_url.unwrap().starts_with("https://teams.microsoft.com/l/meetup-join/"));

        let mut raw2 = timed("t2", "2026-11-12T10:00:00Z", "2026-11-12T11:00:00Z");
        raw2["description"] = json!("Join https://teams.live.com/meet/9999");
        assert_eq!(
            parse_event(&raw2).unwrap().video_url.as_deref(),
            Some("https://teams.live.com/meet/9999")
        );
    }

    #[test]
    fn meet_hangout_link_and_conference_data() {
        let mut raw = timed("m", "2026-11-12T10:00:00Z", "2026-11-12T11:00:00Z");
        raw["hangoutLink"] = json!("https://meet.google.com/abc-defg-hij");
        assert_eq!(
            parse_event(&raw).unwrap().video_url.as_deref(),
            Some("https://meet.google.com/abc-defg-hij")
        );

        let mut raw2 = timed("c", "2026-11-12T10:00:00Z", "2026-11-12T11:00:00Z");
        raw2["conferenceData"] = json!({"entryPoints": [
            {"entryPointType": "phone", "uri": "tel:+1-555-0100"},
            {"entryPointType": "video", "uri": "https://example.zoom.us/j/42"}
        ]});
        assert_eq!(
            parse_event(&raw2).unwrap().video_url.as_deref(),
            Some("https://example.zoom.us/j/42")
        );
    }

    #[test]
    fn other_count_needs_a_self_marker() {
        let mut ev = parse_event(&timed("a", "2026-11-13T16:30:00Z", "2026-11-13T17:00:00Z")).unwrap();
        let mk = |name: &str, is_self: bool| CalendarAttendee {
            name: name.to_string(),
            email: format!("{}@example.com", name.to_lowercase()),
            response_status: None,
            organizer: false,
            is_self,
        };
        ev.attendees = vec![mk("Me", true), mk("Maya", false), mk("Sam", false)];
        assert_eq!(other_count(&ev), Some(2));
        ev.attendees.iter_mut().for_each(|a| a.is_self = false);
        assert_eq!(other_count(&ev), None);
    }

    #[test]
    fn saved_transcript_merges_only_unambiguous_non_manual_speaker_aliases() {
        let person = |name: &str, email: &str, is_self| CalendarAttendee {
            name: name.to_owned(),
            email: email.to_owned(),
            response_status: None,
            organizer: false,
            is_self,
        };
        let mut people = vec![
            person("Fixture Person", "fixture.owner@sample.example", true),
            person("Alex Rivera", "a.rivera@sample.example", false),
        ];
        let manual_names = HashSet::from(["My chosen label".to_owned()]);
        assert_eq!(canonical_speaker_name("a.rivera", &people, &manual_names).as_deref(), Some("Alex Rivera"));
        assert_eq!(canonical_speaker_name("A.RIVERA@sample.example", &people, &manual_names).as_deref(), Some("Alex Rivera"));
        for unchanged in ["Alex Rivera", "fixture.owner", "You", "Others", "Unknown speaker", "Speaker 1", "No match"] {
            assert_eq!(canonical_speaker_name(unchanged, &people, &manual_names), None);
        }

        people.push(person("My chosen label", "some.body@sample.example", false));
        let manual_names = HashSet::from(["some.body".to_owned()]);
        assert_eq!(canonical_speaker_name("some.body", &people, &manual_names), None);
        people.push(person("Different invitee", "a.rivera@other.example", false));
        assert_eq!(canonical_speaker_name("a.rivera", &people, &manual_names), None);
        assert_eq!(canonical_speaker_name("a.rivera@sample.example", &people, &manual_names).as_deref(), Some("Alex Rivera"));
    }

    #[test]
    fn one_other_name_only_for_true_1on1() {
        let mut ev = parse_event(&timed("a", "2026-11-13T16:30:00Z", "2026-11-13T17:00:00Z")).unwrap();
        let mk = |name: &str, is_self: bool| CalendarAttendee {
            name: name.to_string(),
            email: format!("{}@example.com", name.to_lowercase()),
            response_status: None,
            organizer: false,
            is_self,
        };
        ev.attendees = vec![mk("Me", true), mk("Iris", false)];
        assert_eq!(one_other_name(&ev).as_deref(), Some("Iris"));
        ev.attendees = vec![mk("Me", true), mk("Iris", false), mk("Sam", false)];
        assert_eq!(one_other_name(&ev), None, "group meeting");
        ev.attendees = vec![mk("Iris", false)];
        assert_eq!(one_other_name(&ev), None, "no self marker: not sure it is a 1:1");
    }

    #[test]
    fn connector_shaped_event_has_a_video_link_and_wins_over_solo_block() {
        let g4g = json!({
            "id": "g", "status": "confirmed", "summary": "Specialist G4G Planning",
            "start": {"dateTime": "2026-11-13T14:00:00-05:00"}, "end": {"dateTime": "2026-11-13T14:30:00-05:00"},
            "hangoutLink": null, "conferenceUrl": "https://meet.google.com/kpa-gcmq-egs",
            "conferenceData": {"videoEntryPoint": {"uri": "https://meet.google.com/kpa-gcmq-egs"}, "moreDetailsEntryPoint": {"uri": "https://tel.meet/kpa-gcmq-egs?pin=1"}},
            "attendees": [{"email": "me@x.com", "self": true}, {"email": "maya@x.com", "displayName": "Maya"}]
        });
        let focus = json!({
            "id": "f", "status": "confirmed", "summary": "Heads-Down Focus Time",
            "start": {"dateTime": "2026-11-13T14:00:00-05:00"}, "end": {"dateTime": "2026-11-13T17:00:00-05:00"},
            "conferenceData": {}, "attendees": [{"email": "me@x.com", "self": true}]
        });
        let events: Vec<CalendarEvent> = [&g4g, &focus].iter().filter_map(|r| parse_event(r)).collect();
        assert_eq!(events[0].video_url.as_deref(), Some("https://meet.google.com/kpa-gcmq-egs"));
        assert!(events[1].video_url.is_none());
        let rec_start = DateTime::parse_from_rfc3339("2026-11-13T19:02:00Z").unwrap().with_timezone(&Utc);
        let rec_end = rec_start + Duration::minutes(58); // runs long: overlap with the 3 h block grows
        assert_eq!(best_match(&events, rec_start, rec_end).unwrap().id, "g");
    }

    #[test]
    fn week_window_spans_today_through_next_week_in_local_time() {
        use chrono::FixedOffset;
        let est = FixedOffset::west_opt(5 * 3600).unwrap();
        let now = est.with_ymd_and_hms(2026, 11, 13, 15, 30, 0).unwrap();
        // Local midnight today = 05:00Z; end of day 6 days out = local midnight of Nov 20 = 05:00Z Nov 20.
        assert_eq!(start_of_today(&now).to_rfc3339(), "2026-11-13T05:00:00+00:00");
        assert_eq!(end_of_day_plus(&now, 6).to_rfc3339(), "2026-11-20T05:00:00+00:00");
        assert_eq!(end_of_day_plus(&now, 1), end_of_tomorrow(&now));
    }

    #[test]
    fn declined_event_skipped() {
        let mut raw = timed("d", "2026-11-12T10:00:00Z", "2026-11-12T11:00:00Z");
        raw["attendees"] = json!([
            {"email": "me@example.com", "self": true, "responseStatus": "declined"},
            {"email": "other@example.com", "responseStatus": "accepted"}
        ]);
        assert!(parse_event(&raw).is_none());
    }

    #[test]
    fn all_day_event_skipped() {
        let raw = json!({
            "id": "a", "status": "confirmed", "summary": "Holiday",
            "start": {"date": "2026-11-12"}, "end": {"date": "2026-11-13"}
        });
        assert!(parse_event(&raw).is_none());
    }

    #[test]
    fn cancelled_event_skipped() {
        let mut raw = timed("x", "2026-11-12T10:00:00Z", "2026-11-12T11:00:00Z");
        raw["status"] = json!("cancelled");
        assert!(parse_event(&raw).is_none());
    }

    #[test]
    fn no_video_event_parsed_without_url_and_not_prompted() {
        let mut raw = timed("n", "2026-11-12T10:00:00Z", "2026-11-12T11:00:00Z");
        raw["location"] = json!("Conference Room 4");
        raw["description"] = json!("x".repeat(3000));
        raw["attendees"] = json!([
            {"email": "me@example.com", "self": true, "responseStatus": "accepted", "organizer": true},
            {"email": "room@resource.calendar.google.com", "resource": true},
            {"email": "pat@example.com", "displayName": "Pat", "responseStatus": "tentative"}
        ]);
        let e = parse_event(&raw).unwrap();
        assert!(e.video_url.is_none());
        assert_eq!(e.description.as_ref().unwrap().chars().count(), 1500);
        assert_eq!(e.attendees.len(), 2);
        assert_eq!(e.attendees[0].name, "me");
        assert!(e.attendees[0].organizer);
        assert_eq!(e.attendees[1].name, "Pat");
        let now = DateTime::parse_from_rfc3339("2026-11-12T10:00:00Z").unwrap().with_timezone(&Utc);
        assert!(!should_prompt(&e, now));
    }

    #[test]
    fn prompt_window() {
        let mut raw = timed("p", "2026-11-12T10:00:00Z", "2026-11-12T11:00:00Z");
        raw["hangoutLink"] = json!("https://meet.google.com/abc");
        let e = parse_event(&raw).unwrap();
        let at = |s: &str| DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc);
        assert!(!should_prompt(&e, at("2026-11-12T09:57:00Z")));
        assert!(should_prompt(&e, at("2026-11-12T09:58:00Z")));
        assert!(should_prompt(&e, at("2026-11-12T10:09:00Z")));
        assert!(!should_prompt(&e, at("2026-11-12T10:10:00Z")));
    }

    #[test]
    fn window_match_rules() {
        let mk = |id: &str, s: &str, e: &str, attendees: usize| {
            let mut ev = parse_event(&timed(id, s, e)).unwrap();
            ev.attendees = (0..attendees)
                .map(|i| CalendarAttendee {
                    name: format!("p{}", i),
                    email: format!("p{}@example.com", i),
                    response_status: None,
                    organizer: false,
                    is_self: false,
                })
                .collect();
            ev
        };
        let at = |s: &str| DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc);
        let block = mk("block", "2026-11-12T09:00:00Z", "2026-11-12T12:00:00Z", 0);
        let mtg = mk("mtg", "2026-11-12T10:00:00Z", "2026-11-12T10:30:00Z", 3);
        let other = mk("other", "2026-11-12T10:25:00Z", "2026-11-12T11:00:00Z", 2);
        let events = vec![block.clone(), mtg, other];

        // Recording 10:00-10:30: block and mtg tie on overlap; attendees win.
        let m = best_match(&events, at("2026-11-12T10:00:00Z"), at("2026-11-12T10:30:00Z")).unwrap();
        assert_eq!(m.id, "mtg");

        // No overlap -> None.
        assert!(best_match(&events, at("2026-11-12T13:00:00Z"), at("2026-11-12T13:30:00Z")).is_none());

        // Tiny overlap (<25% of both) -> not a match.
        let only_block = vec![mk("long", "2026-11-12T09:00:00Z", "2026-11-12T17:00:00Z", 0)];
        assert!(best_match(&only_block, at("2026-11-12T08:00:00Z"), at("2026-11-12T09:05:00Z")).is_none());
        // Short recording fully inside a long event -> match (100% of recording).
        assert!(best_match(&only_block, at("2026-11-12T10:00:00Z"), at("2026-11-12T10:10:00Z")).is_some());
    }

    #[test]
    fn fetch_horizon_is_end_of_tomorrow_local() {
        use chrono::FixedOffset;
        let est = FixedOffset::west_opt(5 * 3600).unwrap();
        // 11pm local on the 12th -> horizon is local midnight starting the 14th.
        let now = est.with_ymd_and_hms(2026, 11, 12, 23, 0, 0).unwrap();
        assert_eq!(end_of_tomorrow(&now).to_rfc3339(), "2026-11-14T05:00:00+00:00");
        // 00:30 local on the 13th (still the 13th locally, 05:30Z).
        let now = est.with_ymd_and_hms(2026, 11, 13, 0, 30, 0).unwrap();
        assert_eq!(end_of_tomorrow(&now).to_rfc3339(), "2026-11-15T05:00:00+00:00");
    }

    #[test]
    fn default_title_detection() {
        assert!(is_default_title("Meeting 12_11_26_10_00_05"));
        assert!(is_default_title("Meeting 2026-11-12_10-00-05"));
        assert!(!is_default_title("Weekly sync"));
        assert!(!is_default_title("Meeting 12_11_26"));
    }
}
