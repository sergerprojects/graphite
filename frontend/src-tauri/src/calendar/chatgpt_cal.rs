//! Read Google Calendar through ChatGPT's connected app without asking a model to read it.
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    path::PathBuf,
    time::{Duration, Instant},
};

use anyhow::{anyhow, bail, Context};
use chrono::{DateTime, Utc};
use serde_json::{json, Value};

use crate::chatgpt_account::{CalendarReadTool, CalendarSession};

const MAX_PAGES: usize = 25;
const DETAIL_BATCH: usize = 10;
const READ_TIMEOUT: Duration = Duration::from_secs(45);
const CACHE_TTL: Duration = Duration::from_secs(4 * 60);

struct Snapshot {
    min: DateTime<Utc>,
    max: DateTime<Utc>,
    fetched: Instant,
    events: Vec<Value>,
}

pub(super) struct ChatGptCalendar {
    app_data: PathBuf,
    snapshot: tokio::sync::Mutex<Option<Snapshot>>,
}

impl ChatGptCalendar {
    pub(super) fn new(app_data: PathBuf) -> Self {
        Self {
            app_data,
            snapshot: tokio::sync::Mutex::new(None),
        }
    }

    pub(super) async fn list_events(
        &self,
        min: DateTime<Utc>,
        max: DateTime<Utc>,
    ) -> anyhow::Result<Vec<Value>> {
        let mut snapshot = self.snapshot.lock().await;
        if let Some(previous) = snapshot.as_ref() {
            if previous.fetched.elapsed() < CACHE_TTL && previous.min <= min && previous.max >= max
            {
                return Ok(previous.events.clone());
            }
        }
        let events = list_events(&self.app_data, min, max).await?;
        *snapshot = Some(Snapshot {
            min,
            max,
            fetched: Instant::now(),
            events: events.clone(),
        });
        Ok(events)
    }

    pub(super) async fn invalidate(&self) {
        *self.snapshot.lock().await = None;
    }

    pub(super) async fn get_event(
        &self,
        calendar: &str,
        id: &str,
    ) -> Result<super::CalendarEvent, String> {
        get_event(&self.app_data, calendar, id).await
    }
}

pub(super) async fn list_events(
    app_data: &Path,
    min: DateTime<Utc>,
    max: DateTime<Utc>,
) -> anyhow::Result<Vec<Value>> {
    tokio::time::timeout(READ_TIMEOUT, list(app_data, min, max))
        .await
        .context("ChatGPT took too long to read Google Calendar. Try again.")?
}

async fn list(
    app_data: &Path,
    min: DateTime<Utc>,
    max: DateTime<Utc>,
) -> anyhow::Result<Vec<Value>> {
    let mut session = CalendarSession::open(app_data)
        .await
        .map_err(|e| anyhow!(e))?;
    let mut entries = Vec::new();
    let mut page_token: Option<String> = None;
    let mut tokens_seen = HashSet::new();
    let mut ids_seen = HashSet::new();

    for _ in 0..MAX_PAGES {
        let mut arguments = json!({
            "time_min": min.to_rfc3339(),
            "time_max": max.to_rfc3339(),
            "timezone_str": "UTC",
            "calendar_id": "primary",
            "max_results": 50,
        });
        if let Some(token) = &page_token {
            arguments["next_page_token"] = json!(token);
        }
        let payload = session
            .read(CalendarReadTool::SearchEvents, arguments)
            .await
            .map_err(|e| anyhow!(e))?;
        let events = payload["events"]
            .as_array()
            .context("ChatGPT returned an unreadable calendar.")?;
        entries.extend(
            events
                .iter()
                .filter(|event| {
                    is_timed_invite(event)
                        && event["id"]
                            .as_str()
                            .is_some_and(|id| ids_seen.insert(id.to_owned()))
                })
                .cloned(),
        );
        match payload["next_page_token"]
            .as_str()
            .filter(|token| !token.is_empty())
        {
            None => return add_details(&mut session, entries).await,
            Some(token) if tokens_seen.insert(token.to_owned()) => {
                page_token = Some(token.to_owned())
            }
            Some(_) => break,
        }
    }
    bail!("ChatGPT could not finish reading every calendar page.")
}

fn is_timed_invite(event: &Value) -> bool {
    event["id"].as_str().is_some()
        && event["start"]
            .as_str()
            .is_some_and(|s| DateTime::parse_from_rfc3339(s).is_ok())
        && event["end"]
            .as_str()
            .is_some_and(|s| DateTime::parse_from_rfc3339(s).is_ok())
        && event["status"] != "cancelled"
        && event["my_response_status"] != "declined"
}

async fn read_details(
    session: &mut CalendarSession,
    calendar: &str,
    ids: &[&str],
) -> anyhow::Result<Vec<Value>> {
    let payload = session
        .read(
            CalendarReadTool::BatchReadEvent,
            json!({
                "calendar_id": calendar,
                "event_ids": ids,
            }),
        )
        .await
        .map_err(|e| anyhow!(e))?;
    payload["responses"]
        .as_array()
        .cloned()
        .context("ChatGPT returned unreadable meeting details.")
}

async fn add_details(
    session: &mut CalendarSession,
    entries: Vec<Value>,
) -> anyhow::Result<Vec<Value>> {
    let mut out = Vec::with_capacity(entries.len());
    for batch in entries.chunks(DETAIL_BATCH) {
        let ids: Vec<_> = batch
            .iter()
            .filter_map(|event| event["id"].as_str())
            .collect();
        let details = read_details(session, "primary", &ids).await?;
        let by_id: HashMap<_, _> = details
            .iter()
            .filter_map(|event| Some((event["id"].as_str()?, event)))
            .collect();
        for event in batch {
            let details = event["id"].as_str().and_then(|id| by_id.get(id).copied());
            out.push(normalize(event, details));
        }
    }
    Ok(out)
}

pub(super) async fn get_event(
    app_data: &Path,
    calendar: &str,
    id: &str,
) -> Result<super::CalendarEvent, String> {
    tokio::time::timeout(READ_TIMEOUT, async {
        let mut session = CalendarSession::open(app_data).await?;
        let details = read_details(&mut session, calendar, &[id])
            .await
            .map_err(|e| e.to_string())?;
        details
            .iter()
            .find(|event| event["id"] == id && is_timed_invite(event))
            .and_then(|event| super::parse_event(&normalize(event, None)))
            .ok_or_else(|| {
                "ChatGPT could not read that calendar invite. Check your access in Google Calendar."
                    .to_string()
            })
    })
    .await
    .map_err(|_| "ChatGPT took too long to read the invite. Try again.".to_string())?
}

fn normalize(event: &Value, details: Option<&Value>) -> Value {
    let field = |name: &str| {
        details
            .and_then(|event| event.get(name))
            .filter(|value| !value.is_null())
            .unwrap_or(&event[name])
    };
    let attendees: Vec<Value> = field("attendees")
        .as_array()
        .into_iter()
        .flatten()
        .map(|attendee| {
            json!({
                "email": attendee["email"],
                "displayName": attendee["display_name"],
                "responseStatus": attendee["response_status"],
                "organizer": attendee["organizer"],
                "self": attendee["self"],
                "resource": attendee["resource"],
            })
        })
        .collect();
    json!({
        "id": field("id"),
        "summary": field("summary"),
        "status": field("status"),
        "start": { "dateTime": field("start") },
        "end": { "dateTime": field("end") },
        "htmlLink": field("url"),
        "hangoutLink": field("hangout_link"),
        "description": field("description"),
        "location": field("location"),
        "organizer": field("organizer"),
        "attendees": attendees,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires an existing work account with Google Calendar connected in ChatGPT"]
    async fn reads_the_signed_in_work_calendar() {
        let path = std::env::var_os("GRAPHITE_TEST_CHATGPT_APP_DATA")
            .expect("Set the Graphite app data directory");
        let now = chrono::Local::now();
        let calendar = ChatGptCalendar::new(path.into());
        let raw = calendar
            .list_events(
                super::super::start_of_today(&now),
                super::super::end_of_day_plus(&now, 6),
            )
            .await
            .expect("the chosen account should have Google Calendar connected");
        let events: Vec<_> = raw.iter().filter_map(super::super::parse_event).collect();
        assert_eq!(
            raw.len(),
            events.len(),
            "every agenda entry should normalize"
        );
        println!(
            "Read {} upcoming timed events through ChatGPT.",
            events.len()
        );
    }

    #[test]
    fn preserves_invite_details_from_the_connected_app() {
        let search = json!({
            "id": "fixture1", "summary": "Team meeting",
            "start": "2026-12-04T19:00:00Z", "end": "2026-12-04T19:30:00Z",
            "url": "https://calendar.google.com/calendar/event?eid=abc",
            "hangout_link": "https://meet.google.com/abc-defg-hij",
            "my_response_status": "accepted"
        });
        let detail = json!({ "id": "fixture1", "attendees": [
            {"email":"guest@example.com","display_name":"Example Guest","response_status":"accepted"},
            {"email":"room@example.com","resource":true}
        ]});
        assert!(is_timed_invite(&search));
        let event = super::super::parse_event(&normalize(&search, Some(&detail))).unwrap();
        assert_eq!(event.summary, "Team meeting");
        assert_eq!(event.attendees.len(), 1);
        assert_eq!(event.attendees[0].name, "Example Guest");
        assert_eq!(
            event.video_url.as_deref(),
            Some("https://meet.google.com/abc-defg-hij")
        );
    }

    #[test]
    fn skips_all_day_cancelled_and_declined_search_results() {
        assert!(!is_timed_invite(
            &json!({"id":"abc","start":"2026-12-04","end":"2026-12-05"})
        ));
        let mut event = json!({"id":"abc","start":"2026-12-04T19:00:00Z","end":"2026-12-04T19:30:00Z","status":"cancelled"});
        assert!(!is_timed_invite(&event));
        event["status"] = json!("confirmed");
        event["my_response_status"] = json!("declined");
        assert!(!is_timed_invite(&event));
    }
}
