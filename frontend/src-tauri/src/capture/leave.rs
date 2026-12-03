//! Stop on affirmative evidence that the Google Meet call we observed has ended.
//! Missing accessibility data or a missing Chrome recording badge is ambiguous.

use super::ax::{self, CallApp, ChromeTab, Limits, Node};
use super::{perms, trace::StopTrigger};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Wry};

const LEFT_AFTER: Duration = Duration::from_millis(900);
const POLL: Duration = Duration::from_millis(900);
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
    home: bool,
}

fn is_meet_home(value: &str) -> bool {
    let value = value.trim();
    let path = value
        .strip_prefix("https://")
        .unwrap_or(value)
        .split(['?', '#'])
        .next();
    matches!(
        path,
        Some("meet.google.com" | "meet.google.com/" | "meet.google.com/landing")
    )
}

fn is_generic_meet_title(title: &str) -> bool {
    matches!(title, "Meet" | "Google Meet")
}

fn inspect_windows(windows: &[Node]) -> ChromeEvidence {
    let mut evidence = ChromeEvidence::default();
    for window in windows {
        let mut selected = None;
        let mut room = None;
        let mut home_address = false;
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
                home_address |= is_meet_home(&node.value);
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

        let Some(tab) = selected else { continue };
        if !tab.starts_with("Meet - ") && !is_generic_meet_title(tab) {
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
        let mut start_meeting = false;
        let mut meeting_code = false;
        page.walk(&mut |node| {
            controls |= (node.subrole == "AXLandmarkRegion"
                && (node.title == "Call controls" || node.desc == "Call controls"))
                || (node.role == "AXButton"
                    && (node.title == "Leave call" || node.desc == "Leave call"));
            end_heading |= matches!(node.role.as_str(), "AXHeading" | "AXAlert")
                && [&node.title, &node.desc, &node.value]
                    .into_iter()
                    .any(|t| is_left_text(t));
            if home_address && is_generic_meet_title(tab) {
                start_meeting |= node.role == "AXButton"
                    && (node.title == "New meeting" || node.desc == "New meeting");
                meeting_code |= node.role == "AXTextField"
                    && (node.title == "Enter a code or link"
                        || node.desc == "Enter a code or link");
            }
        });
        evidence.home |= home_address && !controls && start_meeting && meeting_code;
        let Some(room) = room else { continue };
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TabPresence {
    Unknown,
    Present,
    Closed,
    RedirectedHome,
}

struct TrackedTab {
    pid: i32,
    call: LiveMeet,
    tab: ChromeTab,
}

impl TrackedTab {
    fn match_live(pid: i32, call: &LiveMeet, tabs: &[(String, ChromeTab)]) -> Option<Self> {
        let mut matches = tabs.iter().filter(|(title, _)| {
            split_tab_title(title).0.strip_prefix("Meet - ") == Some(&call.title)
        });
        let (_, tab) = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        Some(Self {
            pid,
            call: call.clone(),
            tab: tab.clone(),
        })
    }

    fn presence(&self, pid: i32, tabs: &[(String, ChromeTab)], home: bool) -> TabPresence {
        if self.pid != pid {
            return TabPresence::Unknown;
        }
        if let Some((title, tab)) = tabs.iter().find(|(_, tab)| tab == &self.tab) {
            let name = split_tab_title(title).0;
            // Require the same native tab to be selected and the only candidate for the
            // homepage observed in the page scan. An unrelated Meet home is not enough.
            if home
                && is_generic_meet_title(name)
                && tab.is_selected()
                && tabs
                    .iter()
                    .filter(|(title, _)| is_generic_meet_title(split_tab_title(title).0))
                    .count()
                    == 1
            {
                return TabPresence::RedirectedHome;
            }
            return TabPresence::Present;
        }
        // A tab can get a fresh accessibility identity when it moves between windows.
        // Keep recording if its title is still present, or another Meet is live.
        if tabs.iter().any(|(title, _)| {
            let (title, in_use) = split_tab_title(title);
            title
                .strip_prefix("Meet - ")
                .is_some_and(|name| in_use || name.eq_ignore_ascii_case(&self.call.title))
        }) {
            return TabPresence::Unknown;
        }
        if self.tab.is_destroyed() {
            TabPresence::Closed
        } else {
            TabPresence::Unknown
        }
    }
}

fn unique_call(evidence: &ChromeEvidence) -> Option<&LiveMeet> {
    let call = evidence
        .live
        .iter()
        .find(|call| call.room.is_some())
        .or_else(|| evidence.live.first())?;
    evidence
        .live
        .iter()
        .all(|other| same_call(call, other))
        .then_some(call)
}

#[derive(Debug, Default)]
struct Watch {
    seen: Option<LiveMeet>,
    candidate: Option<(StopTrigger, Instant)>,
}

impl Watch {
    fn observe(
        &mut self,
        evidence: &ChromeEvidence,
        tab: TabPresence,
        now: Instant,
    ) -> Option<StopTrigger> {
        if !evidence.live.is_empty() {
            // With two live calls we cannot stop when one of them leaves.
            self.seen = unique_call(evidence).cloned();
            self.candidate = None;
            return None;
        }
        let reason = self.seen.as_ref().and_then(|call| {
            if tab == TabPresence::RedirectedHome
                || evidence.ended.iter().any(|ended| same_call(call, ended))
            {
                Some(StopTrigger::MeetEnded)
            } else if tab == TabPresence::Closed {
                Some(StopTrigger::MeetTabClosed)
            } else {
                None
            }
        });
        let Some(reason) = reason else {
            self.candidate = None;
            return None;
        };
        if let Some((previous, since)) = self.candidate {
            if previous == reason {
                return (now.duration_since(since) >= LEFT_AFTER).then_some(reason);
            }
        }
        self.candidate = Some((reason, now));
        None
    }
}

pub fn start(app: AppHandle<Wry>) {
    let _ = std::thread::Builder::new()
        .name("meet-leave".into())
        .spawn(move || tauri::async_runtime::block_on(run(app)));
}

async fn run(app: AppHandle<Wry>) {
    let mut watch = Watch::default();
    let mut tracked_tab: Option<TrackedTab> = None;
    let mut page_was_missing = true;
    let mut ticker = tokio::time::interval(POLL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        ticker.tick().await;
        let recording = crate::audio::recording_commands::is_recording().await;
        if !recording {
            watch = Watch::default();
            tracked_tab = None;
            page_was_missing = true;
            if !crate::calendar::autorecord::watches_for_reconnect() {
                if let Ok(mut latest) = LIVE.lock() {
                    *latest = None;
                }
                continue;
            }
        }
        let pid = perms::accessibility_granted()
            .then(|| ax::find_pid(CallApp::Chrome))
            .flatten();
        // Copy the small native inventory before the deeper page scan, but only
        // when acquiring a tab or verifying a change. A steady live tab needs a
        // single native identity check rather than scanning every Chrome window.
        let tabs = pid
            .filter(|_| {
                tracked_tab
                    .as_ref()
                    .is_none_or(|tracked| page_was_missing || tracked.tab.is_destroyed())
            })
            .and_then(ax::chrome_tabs);
        let mut evidence = pid
            .map(|pid| inspect_windows(&ax::snapshot_windows(pid, false, &Limits::poll())))
            .unwrap_or_default();
        if let Some(tabs) = &tabs {
            // The bounded page scan may not reach every tab strip. A positive
            // native recording badge still protects the next live call.
            for (title, _) in tabs {
                let (title, in_use) = split_tab_title(title);
                if let Some(title) = title.strip_prefix("Meet - ").filter(|_| in_use) {
                    if !evidence.live.iter().any(|call| call.title == title) {
                        evidence.live.push(LiveMeet {
                            title: title.to_owned(),
                            room: None,
                        });
                    }
                }
            }
        }
        page_was_missing = evidence.live.is_empty();
        let live = unique_call(&evidence);
        if !evidence.live.is_empty()
            && tracked_tab.as_ref().is_some_and(|tracked| {
                pid != Some(tracked.pid) || !live.is_some_and(|call| same_call(call, &tracked.call))
            })
        {
            tracked_tab = None;
        }
        let mut tab = TabPresence::Unknown;
        if let (Some(pid), Some(tabs)) = (pid, tabs.as_deref()) {
            if let Some(call) = live {
                if let Some(matched) = TrackedTab::match_live(pid, call, tabs) {
                    tracked_tab = Some(matched);
                }
            } else if let Some(tracked) = &tracked_tab {
                tab = tracked.presence(pid, tabs, evidence.home);
            }
        }
        let now = Instant::now();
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
        let trigger = if recording { watch.observe(&evidence, tab, now) } else { None };
        if let Some(trigger) = trigger {
            if let Ok(mut latest) = LIVE.lock() {
                *latest = None;
            }
            if let Err(e) = crate::tray::stop_recording_and_save(&app, trigger).await {
                log::warn!("Meet call ended but stopping failed: {e}");
            }
            watch = Watch::default();
            tracked_tab = None;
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
        assert_eq!(
            watch.observe(&inspect_windows(&[live()]), TabPresence::Unknown, t),
            None
        );
        let ended = inspect_windows(&[end(ROOM)]);
        assert_eq!(
            watch.observe(&ended, TabPresence::Unknown, t + Duration::from_millis(100)),
            None
        );
        assert_eq!(
            watch.observe(
                &ended,
                TabPresence::Unknown,
                t + Duration::from_millis(1050)
            ),
            Some(StopTrigger::MeetEnded)
        );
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
        watch.observe(&inspect_windows(&[live()]), TabPresence::Unknown, t);
        for (seconds, evidence) in [
            (5, inspect_windows(&[window(ROOM, "Planning", vec![])])),
            (30, ChromeEvidence::default()),
            (40, inspect_windows(&[end(OTHER_ROOM)])),
            (80, inspect_windows(&[end(OTHER_ROOM)])),
        ] {
            assert_eq!(
                watch.observe(
                    &evidence,
                    TabPresence::Unknown,
                    t + Duration::from_secs(seconds)
                ),
                None
            );
        }
    }

    #[test]
    fn rejoining_cancels_a_pending_end() {
        let mut watch = Watch::default();
        let t = Instant::now();
        watch.observe(&inspect_windows(&[live()]), TabPresence::Unknown, t);
        let ended = inspect_windows(&[end(ROOM)]);
        assert_eq!(
            watch.observe(&ended, TabPresence::Unknown, t + Duration::from_millis(100)),
            None
        );
        assert_eq!(
            watch.observe(
                &inspect_windows(&[live()]),
                TabPresence::Unknown,
                t + Duration::from_millis(500)
            ),
            None
        );
        assert_eq!(
            watch.observe(&ended, TabPresence::Unknown, t + Duration::from_secs(5)),
            None
        );
    }

    #[test]
    fn definitely_closed_tab_stops_in_about_a_second() {
        let mut watch = Watch::default();
        let t = Instant::now();
        watch.observe(&inspect_windows(&[live()]), TabPresence::Present, t);
        let no_meet = ChromeEvidence::default();
        assert_eq!(
            watch.observe(
                &no_meet,
                TabPresence::Closed,
                t + Duration::from_millis(500)
            ),
            None
        );
        assert_eq!(
            watch.observe(
                &no_meet,
                TabPresence::Closed,
                t + Duration::from_millis(1500)
            ),
            Some(StopTrigger::MeetTabClosed)
        );
    }

    #[test]
    fn missing_inventory_or_tab_reappearance_interrupts_confirmation() {
        let mut watch = Watch::default();
        let t = Instant::now();
        let no_meet = ChromeEvidence::default();
        watch.observe(&inspect_windows(&[live()]), TabPresence::Present, t);
        watch.observe(
            &no_meet,
            TabPresence::Closed,
            t + Duration::from_millis(800),
        );
        watch.observe(&no_meet, TabPresence::Unknown, t + Duration::from_secs(2));
        assert_eq!(
            watch.observe(&no_meet, TabPresence::Closed, t + Duration::from_secs(3)),
            None
        );
        watch.observe(&no_meet, TabPresence::Present, t + Duration::from_secs(4));
        assert_eq!(
            watch.observe(&no_meet, TabPresence::Closed, t + Duration::from_secs(5)),
            None
        );
    }

    #[test]
    fn new_live_room_wins_over_previous_closed_tab() {
        let controls = vec![node("AXButton", "Leave call", vec![])];
        let next = inspect_windows(&[window(OTHER_ROOM, "Next Planning", controls)]);
        let mut watch = Watch::default();
        let t = Instant::now();
        watch.observe(&inspect_windows(&[live()]), TabPresence::Present, t);
        watch.observe(
            &ChromeEvidence::default(),
            TabPresence::Closed,
            t + Duration::from_millis(800),
        );
        assert_eq!(
            watch.observe(&next, TabPresence::Closed, t + Duration::from_secs(2)),
            None
        );
        assert_eq!(watch.seen, unique_call(&next).cloned());
    }

    #[test]
    fn only_the_tracked_tab_may_redirect_home() {
        let mut watch = Watch::default();
        let t = Instant::now();
        watch.observe(&inspect_windows(&[live()]), TabPresence::Present, t);
        let arbitrary_home = ChromeEvidence {
            home: true,
            ..Default::default()
        };
        assert_eq!(
            watch.observe(
                &arbitrary_home,
                TabPresence::Unknown,
                t + Duration::from_secs(1)
            ),
            None
        );
        assert_eq!(
            watch.observe(
                &arbitrary_home,
                TabPresence::RedirectedHome,
                t + Duration::from_secs(2)
            ),
            None
        );
        assert_eq!(
            watch.observe(
                &arbitrary_home,
                TabPresence::RedirectedHome,
                t + Duration::from_secs(3)
            ),
            Some(StopTrigger::MeetEnded)
        );
    }

    #[test]
    fn homepage_needs_the_meet_address_and_landing_controls() {
        let home = |address: &str, controls: Vec<Node>| {
            let tab = Node {
                subrole: "AXTabButton".into(),
                value: "true".into(),
                ..node("AXRadioButton", "Google Meet", vec![])
            };
            let address = Node {
                value: address.into(),
                ..node("AXTextField", "Address and search bar", vec![])
            };
            let page = node("AXWebArea", "Google Meet", controls);
            node("AXWindow", "Google Meet", vec![tab, address, page])
        };
        let controls = vec![
            node("AXButton", "New meeting", vec![]),
            node("AXTextField", "Enter a code or link", vec![]),
        ];
        assert!(
            inspect_windows(&[home(
                "https://meet.google.com/landing?authuser=0",
                controls.clone()
            )])
            .home
        );
        assert!(!inspect_windows(&[home("https://meet.google.com.example", controls)]).home);
        assert!(!inspect_windows(&[home("https://meet.google.com", vec![])]).home);
    }

    #[test]
    fn reconnecting_page_is_not_a_terminal_page() {
        let page = window(
            ROOM,
            "Planning",
            vec![node("AXHeading", "Trying to reconnect", vec![])],
        );
        assert!(inspect_windows(&[page]).ended.is_empty());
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
