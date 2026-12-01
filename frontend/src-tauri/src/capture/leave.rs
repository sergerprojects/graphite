//! Stop on affirmative evidence that the Google Meet call we observed has ended.
//! Missing accessibility data or a missing Chrome recording badge is ambiguous.

use super::ax::{self, CallApp, Limits, Node};
use super::perms;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Wry};

const LEFT_AFTER: Duration = Duration::from_secs(3);
const POLL: Duration = Duration::from_secs(2);
const FRESH_CALL: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct LiveMeet {
    pub title: String,
    pub room: Option<String>,
}

struct LiveObservation {
    unique_call: Option<LiveMeet>,
    seen: Instant,
}

static LIVE: Mutex<Option<LiveObservation>> = Mutex::new(None);

pub(crate) fn has_live_call() -> bool {
    LIVE.lock().is_ok_and(|state| {
        state
            .as_ref()
            .is_some_and(|obs| obs.seen.elapsed() < FRESH_CALL)
    })
}

pub(crate) fn live_call() -> Option<LiveMeet> {
    LIVE.lock()
        .ok()?
        .as_ref()
        .filter(|obs| obs.seen.elapsed() < FRESH_CALL)?
        .unique_call
        .clone()
}

pub(crate) fn meet_room(value: &str) -> Option<&str> {
    let url = value
        .trim()
        .strip_prefix("https://")
        .unwrap_or(value.trim());
    let path = url.strip_prefix("meet.google.com/")?;
    let code = path.split(['?', '#', '/']).next()?;
    let mut groups = code.split('-');
    for size in [3, 4, 3] {
        let group = groups.next()?;
        if group.len() != size || !group.bytes().all(|b| b.is_ascii_lowercase()) {
            return None;
        }
    }
    groups.next().is_none().then_some(code)
}

fn is_left_text(t: &str) -> bool {
    let text = t
        .trim()
        .trim_end_matches(['.', '!'])
        .to_lowercase()
        .replace('’', "'");
    matches!(
        text.as_str(),
        "you left the meeting"
            | "you've been removed from the meeting"
            | "you were removed from the meeting"
            | "this meeting has ended"
            | "the meeting has ended"
            | "your meeting has ended"
    )
}

fn is_browser_tab(node: &Node) -> bool {
    node.role == "AXRadioButton" && node.subrole == "AXTabButton"
}

fn split_tab_title(title: &str) -> (&str, bool) {
    for status in [
        " - Camera and microphone recording",
        " - Microphone recording",
        " - Camera recording",
    ] {
        if let Some(title) = title.strip_suffix(status) {
            return (title, true);
        }
    }
    (title, false)
}

#[derive(Debug, Default)]
struct ChromeEvidence {
    live: Vec<LiveMeet>,
    ended: Vec<LiveMeet>,
}

fn inspect_windows(windows: &[Node]) -> ChromeEvidence {
    let mut evidence = ChromeEvidence::default();
    for window in windows {
        let mut selected = None;
        let mut room = None;
        let mut marked = Vec::new();
        window.walk(&mut |node| {
            if is_browser_tab(node) {
                let (title, in_use) = split_tab_title(&node.title);
                if node.value == "true" {
                    selected = Some(title);
                }
                if in_use {
                    if let Some(meet_title) = title.strip_prefix("Meet - ") {
                        marked.push((title, meet_title));
                    }
                }
            }
            if node.role == "AXTextField" && node.title == "Address and search bar" {
                if let Some(code) = meet_room(&node.value) {
                    room = Some(code);
                }
            }
        });

        for (tab, title) in marked {
            evidence.live.push(LiveMeet {
                title: title.to_owned(),
                room: room.filter(|_| selected == Some(tab)).map(str::to_owned),
            });
        }

        let (Some(tab), Some(room)) = (selected, room) else {
            continue;
        };
        if !tab.starts_with("Meet - ") && !matches!(tab, "Meet" | "Google Meet") {
            continue;
        }
        // Chrome's selected tab, address bar, and web area must all describe the same call.
        let mut page = None;
        window.walk(&mut |node| {
            if page.is_none() && node.role == "AXWebArea" && node.title == tab {
                page = Some(node);
            }
        });
        let Some(page) = page else { continue };
        let title = tab.strip_prefix("Meet - ").unwrap_or(tab);

        let mut controls = false;
        let mut end_heading = false;
        page.walk(&mut |node| {
            controls |= (node.subrole == "AXLandmarkRegion"
                && (node.title == "Call controls" || node.desc == "Call controls"))
                || (node.role == "AXButton"
                    && (node.title == "Leave call" || node.desc == "Leave call"));
            end_heading |= matches!(node.role.as_str(), "AXHeading" | "AXAlert")
                && [&node.title, &node.desc, &node.value]
                    .into_iter()
                    .any(|t| is_left_text(t));
        });

        let call = LiveMeet {
            title: title.to_owned(),
            room: Some(room.to_owned()),
        };
        if controls {
            if !evidence.live.contains(&call) {
                evidence.live.push(call);
            }
        } else if end_heading {
            evidence.ended.push(call);
        }
    }
    evidence
}

fn same_call(a: &LiveMeet, b: &LiveMeet) -> bool {
    match (&a.room, &b.room) {
        (Some(a), Some(b)) => a == b,
        _ => a.title.eq_ignore_ascii_case(&b.title),
    }
}

#[derive(Debug, Default)]
struct Watch {
    seen: Option<LiveMeet>,
    left_since: Option<Instant>,
}

impl Watch {
    fn observe(&mut self, evidence: &ChromeEvidence, now: Instant) -> bool {
        if !evidence.live.is_empty() {
            // Only track an unambiguous call: with two live tabs we cannot stop the
            // recording when one ends. Prefer the room ID when it is visible.
            let first = evidence
                .live
                .iter()
                .find(|call| call.room.is_some())
                .unwrap_or(&evidence.live[0]);
            self.seen = evidence
                .live
                .iter()
                .all(|call| same_call(first, call))
                .then(|| first.clone());
            self.left_since = None;
            return false;
        }
        if self
            .seen
            .as_ref()
            .is_some_and(|call| evidence.ended.iter().any(|ended| same_call(call, ended)))
        {
            let since = *self.left_since.get_or_insert(now);
            return now.duration_since(since) >= LEFT_AFTER;
        }
        self.left_since = None;
        false
    }
}

pub fn start(app: AppHandle<Wry>) {
    let _ = std::thread::Builder::new()
        .name("meet-leave".into())
        .spawn(move || tauri::async_runtime::block_on(run(app)));
}

async fn run(app: AppHandle<Wry>) {
    let mut watch = Watch::default();
    loop {
        tokio::time::sleep(POLL).await;
        let recording = crate::audio::recording_commands::is_recording().await;
        if !recording {
            watch = Watch::default();
            if let Ok(mut latest) = LIVE.lock() {
                *latest = None;
            }
            continue;
        }
        let evidence = if perms::accessibility_granted() {
            ax::find_pid(CallApp::Chrome)
                .map(|pid| inspect_windows(&ax::snapshot_windows(pid, false, &Limits::poll())))
                .unwrap_or_default()
        } else {
            ChromeEvidence::default()
        };
        let now = Instant::now();
        let live = evidence
            .live
            .iter()
            .find(|call| call.room.is_some())
            .or_else(|| evidence.live.first())
            .filter(|first| evidence.live.iter().all(|call| same_call(first, call)));
        if !evidence.live.is_empty() {
            if let Ok(mut latest) = LIVE.lock() {
                *latest = Some(LiveObservation {
                    unique_call: live.cloned(),
                    seen: now,
                });
            }
        } else if let Ok(mut latest) = LIVE.lock() {
            if let Some(obs) = latest.as_mut() {
                obs.unique_call = None;
            }
        }
        if watch.observe(&evidence, now) {
            if let Ok(mut latest) = LIVE.lock() {
                *latest = None;
            }
            if let Err(e) =
                crate::tray::stop_recording_and_save(&app, super::trace::StopTrigger::MeetEnded)
                    .await
            {
                log::warn!("Meet call ended but stopping failed: {e}");
            }
            watch = Watch::default();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(role: &str, title: &str, children: Vec<Node>) -> Node {
        Node {
            role: role.into(),
            title: title.into(),
            children,
            ..Default::default()
        }
    }

    fn window(room: &str, title: &str, content: Vec<Node>) -> Node {
        let tab = Node {
            role: "AXRadioButton".into(),
            subrole: "AXTabButton".into(),
            title: format!("Meet - {title}"),
            value: "true".into(),
            ..Default::default()
        };
        let address = Node {
            value: room.into(),
            ..node("AXTextField", "Address and search bar", vec![])
        };
        let page = node("AXWebArea", &format!("Meet - {title}"), content);
        node(
            "AXWindow",
            &format!("Meet - {title}"),
            vec![tab, address, page],
        )
    }

    const ROOM: &str = "meet.google.com/abc-defg-hij";
    const OTHER_ROOM: &str = "meet.google.com/klm-nopq-rst";

    fn live() -> Node {
        window(
            ROOM,
            "Planning",
            vec![node("AXButton", "Leave call", vec![])],
        )
    }

    fn end(room: &str) -> Node {
        window(
            room,
            "Planning",
            vec![node("AXHeading", "You left the meeting", vec![])],
        )
    }

    #[test]
    fn same_room_end_page_stops_after_debounce() {
        let mut watch = Watch::default();
        let t = Instant::now();
        assert!(!watch.observe(&inspect_windows(&[live()]), t));
        let ended = inspect_windows(&[end(ROOM)]);
        assert!(!watch.observe(&ended, t + Duration::from_secs(1)));
        assert!(watch.observe(&ended, t + Duration::from_secs(4)));
    }

    #[test]
    fn outside_text_in_call_chat_or_other_chrome_page_cannot_stop_it() {
        let unrelated = end("documents.example/abc-defg-hij");
        let in_chat = window(
            ROOM,
            "Planning",
            vec![
                node("AXHeading", "You left the meeting", vec![]),
                node("AXButton", "Leave call", vec![]),
            ],
        );
        let evidence = inspect_windows(&[in_chat, unrelated]);
        assert_eq!(evidence.live.len(), 1);
        assert!(evidence.ended.is_empty());
    }

    #[test]
    fn missing_badge_lost_snapshot_or_other_room_does_not_stop() {
        let mut watch = Watch::default();
        let t = Instant::now();
        watch.observe(&inspect_windows(&[live()]), t);
        for (seconds, evidence) in [
            (5, inspect_windows(&[window(ROOM, "Planning", vec![])])),
            (30, ChromeEvidence::default()),
            (40, inspect_windows(&[end(OTHER_ROOM)])),
            (80, inspect_windows(&[end(OTHER_ROOM)])),
        ] {
            assert!(!watch.observe(&evidence, t + Duration::from_secs(seconds)));
        }
    }

    #[test]
    fn rejoining_cancels_a_pending_end() {
        let mut watch = Watch::default();
        let t = Instant::now();
        watch.observe(&inspect_windows(&[live()]), t);
        let ended = inspect_windows(&[end(ROOM)]);
        assert!(!watch.observe(&ended, t + Duration::from_secs(1)));
        assert!(!watch.observe(&inspect_windows(&[live()]), t + Duration::from_secs(2)));
        assert!(!watch.observe(&ended, t + Duration::from_secs(5)));
    }

    #[test]
    fn reads_only_real_meet_room_urls() {
        assert_eq!(
            meet_room("https://meet.google.com/abc-defg-hij?authuser=1"),
            Some("abc-defg-hij")
        );
        assert_eq!(
            meet_room("https://meet.google.com.example/abc-defg-hij"),
            None
        );
        assert_eq!(meet_room("https://meet.google.com/lookup/planning"), None);
    }
}
