use base64::{engine::general_purpose, Engine};
use chrono::{DateTime, Local, Utc};
use once_cell::sync::Lazy;
use regex::Regex;
use std::{fs, io, path::Path, path::PathBuf};
use url::Url;

use super::{end_of_day_plus, start_of_today, CalendarEvent, Source, STATE, WEEK_EXTRA_DAYS};

const INVALID_LINK: &str = "Paste a link to an individual Google Calendar event.";
const SAVE_ERROR: &str = "Graphite couldn't save the recovered event locally.";

static EVENT_PATH: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"^/calendar/(?:u/[0-9]+/)?(?:r/)?(?:event|eventedit)(?:/([A-Za-z0-9_=-]+))?/?$")
        .expect("valid Google Calendar event path")
});

struct EventLink {
    event_id: String,
    calendar_id: String,
}

fn parse_link(link: &str) -> Result<EventLink, &'static str> {
    let link = link.trim();
    if link.len() > 4096 {
        return Err(INVALID_LINK);
    }
    let url = Url::parse(link).map_err(|_| INVALID_LINK)?;
    if url.scheme() != "https"
        || !matches!(
            url.host_str(),
            Some("calendar.google.com" | "www.google.com")
        )
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return Err(INVALID_LINK);
    }
    let path = EVENT_PATH.captures(url.path()).ok_or(INVALID_LINK)?;
    let path_id = path.get(1).map(|m| m.as_str());
    let mut query_ids = url.query_pairs().filter(|(key, _)| key == "eid");
    let query_id = query_ids.next().map(|(_, value)| value);
    if query_ids.next().is_some() || (path_id.is_some() && query_id.is_some()) {
        return Err(INVALID_LINK);
    }
    let encoded = path_id.or(query_id.as_deref()).ok_or(INVALID_LINK)?;
    let decoder = if encoded.ends_with('=') {
        &general_purpose::URL_SAFE
    } else {
        &general_purpose::URL_SAFE_NO_PAD
    };
    let payload = decoder.decode(encoded).map_err(|_| INVALID_LINK)?;
    let payload = std::str::from_utf8(&payload).map_err(|_| INVALID_LINK)?;
    let (event_id, calendar_id) = payload.split_once(' ').ok_or(INVALID_LINK)?;
    if event_id.is_empty()
        || event_id.len() > 1024
        || !event_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        || calendar_id.len() > 320
    {
        return Err(INVALID_LINK);
    }

    let calendar_id = if calendar_id == "primary" {
        calendar_id.to_string()
    } else {
        let (local, domain) = calendar_id.split_once('@').ok_or(INVALID_LINK)?;
        if local.is_empty()
            || domain.is_empty()
            || !local
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
            || !domain
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
        {
            return Err(INVALID_LINK);
        }
        let domain = if domain == "g" {
            "group.calendar.google.com"
        } else {
            domain
        };
        format!("{local}@{domain}")
    };
    Ok(EventLink {
        event_id: event_id.to_string(),
        calendar_id,
    })
}

type WeekBounds = (DateTime<Utc>, DateTime<Utc>);

fn week_bounds() -> WeekBounds {
    let now = Local::now();
    (start_of_today(&now), end_of_day_plus(&now, WEEK_EXTRA_DAYS))
}

fn in_week(event: &CalendarEvent, (first, last): WeekBounds) -> bool {
    event
        .bounds()
        .is_some_and(|(start, end)| start < end && start < last && end > first)
}

fn file_path(source: &Source) -> Result<PathBuf, &'static str> {
    let file = match source {
        Source::ChatGpt(_) => "calendar-recovered-chatgpt.json",
        _ => "calendar-recovered.json",
    };
    dirs::home_dir()
        .map(|home| home.join(".graphite").join(file))
        .ok_or(SAVE_ERROR)
}

fn load(path: &Path) -> io::Result<Vec<CalendarEvent>> {
    match fs::File::open(path) {
        Ok(file) => Ok(serde_json::from_reader(file)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

fn save(path: &Path, events: &[CalendarEvent]) -> Result<(), &'static str> {
    let dir = path.parent().ok_or(SAVE_ERROR)?;
    fs::create_dir_all(dir).map_err(|_| SAVE_ERROR)?;
    let mut temp = tempfile::NamedTempFile::new_in(dir).map_err(|_| SAVE_ERROR)?;
    serde_json::to_writer(&mut temp, events).map_err(|_| SAVE_ERROR)?;
    temp.as_file().sync_all().map_err(|_| SAVE_ERROR)?;
    temp.persist(path).map_err(|_| SAVE_ERROR)?;
    Ok(())
}

fn merge(events: &mut Vec<CalendarEvent>, recovered: &[CalendarEvent], week: WeekBounds) {
    for added in recovered.iter().filter(|event| in_week(event, week)) {
        if !events.iter().any(|event| event.id == added.id) {
            events.push(added.clone());
        }
    }
}

/// Overlay explicitly recovered events in the user-facing lists. The recording
/// matcher and auto-record loop keep using the normal connector snapshot.
pub(super) async fn presented_events() -> Vec<CalendarEvent> {
    let selected = STATE.client.read().await;
    presented_events_for(selected.as_deref()).await
}

pub(super) async fn presented_events_for(source: Option<&Source>) -> Vec<CalendarEvent> {
    let mut events = STATE.upcoming.read().await.clone();
    let Some(source @ (Source::Claude(_) | Source::ChatGpt(_))) = source else {
        return events;
    };
    let _lock = STATE.recovered.lock().await;
    let Ok(path) = file_path(source) else {
        return events;
    };
    let Ok(mut recovered) = load(&path) else {
        return events;
    };
    let week = week_bounds();
    let count = recovered.len();
    recovered.retain(|event| in_week(event, week));
    if count != recovered.len() {
        let _ = save(&path, &recovered);
    }
    merge(&mut events, &recovered, week);
    events
}

pub(super) async fn add(link: &str) -> Result<CalendarEvent, String> {
    let EventLink {
        event_id,
        calendar_id,
    } = parse_link(link)?;
    let message = "Connect Google Calendar through Claude or ChatGPT before adding an event link.";
    let client = super::client().await.ok_or(message)?;
    let event = match client.as_ref() {
        Source::Claude(_) => super::claude_cal::get_event(&event_id, &calendar_id).await?,
        Source::ChatGpt(calendar) => calendar.get_event(&calendar_id, &event_id).await?,
        _ => return Err(message.into()),
    };
    let _lock = STATE.recovered.lock().await;
    let week = week_bounds();
    if !in_week(&event, week) {
        return Err("This event is outside the dates shown in Graphite's calendar.".into());
    }
    let path = file_path(&client)?;
    let mut events = load(&path).map_err(|_| SAVE_ERROR)?;
    events.retain(|e| e.id != event.id && in_week(e, week));
    events.push(event.clone());
    save(&path, &events)?;
    Ok(event)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eid(payload: &str) -> String {
        general_purpose::URL_SAFE_NO_PAD.encode(payload)
    }

    #[test]
    fn parses_google_query_and_edit_links() {
        let token = eid("fixture_20260105T150000Z sample@example.com");
        let link = parse_link(&format!(
            "https://www.google.com/calendar/event?eid={token}&foo=bar"
        ))
        .unwrap();
        assert_eq!(link.event_id, "fixture_20260105T150000Z");
        assert_eq!(link.calendar_id, "sample@example.com");
        let token = general_purpose::URL_SAFE.encode("abc123 team@g");
        let link = parse_link(&format!(
            "https://calendar.google.com/calendar/u/1/r/eventedit/{token}"
        ))
        .unwrap();
        assert_eq!(link.calendar_id, "team@group.calendar.google.com");
    }

    #[test]
    fn rejects_untrusted_urls_and_invalid_eids() {
        let token = eid("fixture sample@example.com");
        for link in [
            format!("http://calendar.google.com/calendar/event?eid={token}"),
            format!("https://calendar.google.com.example.com/calendar/event?eid={token}"),
            format!("https://calendar.google.com@elsewhere.example.com/calendar/event?eid={token}"),
            format!("https://sample@calendar.google.com/calendar/event?eid={token}"),
            format!("https://calendar.google.com/calendar/render?eid={token}"),
            format!("https://calendar.google.com/calendar/event?eid={token}&eid={token}"),
            "https://calendar.google.com/calendar/event?eid=%%%".to_string(),
            format!(
                "https://calendar.google.com/calendar/event?eid={}",
                eid("fixture calendar\nunsafe")
            ),
        ] {
            assert!(parse_link(&link).is_err(), "accepted {link}");
        }
    }

    #[test]
    fn recovered_events_persist_replace_and_expire_while_source_entries_win() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("recovered.json");
        let make = |id: &str, date: &str| {
            super::super::parse_event(&serde_json::json!({
                "id": id, "summary": "Fictional event",
                "start": {"dateTime": format!("{date}T15:00:00Z")},
                "end": {"dateTime": format!("{date}T15:30:00Z")},
            }))
            .unwrap()
        };
        let recent = make("one", "2030-01-05");
        let candidate = make("two", "2030-01-05");
        let expired = make("three", "2030-01-04");
        let future = make("four", "2030-01-12");
        assert!(load(&path).unwrap().is_empty());
        save(&path, &[expired.clone()]).unwrap();
        let stored = vec![recent.clone(), candidate.clone(), expired, future];
        save(&path, &stored).unwrap();
        assert_eq!(load(&path).unwrap(), stored);
        let mut base = vec![CalendarEvent {
            summary: "Updated source title".into(),
            ..recent
        }];
        merge(
            &mut base,
            &stored,
            (
                "2030-01-05T00:00:00Z".parse().unwrap(),
                "2030-01-12T00:00:00Z".parse().unwrap(),
            ),
        );
        assert_eq!(base.len(), 2);
        assert_eq!(base[0].summary, "Updated source title");
        assert_eq!(base[1], candidate);
    }
}
