//! Stop on affirmative evidence that the Google Meet call we observed has ended.
//! Missing accessibility data or a missing Chrome recording badge is ambiguous.

use super::ax::{self, CallApp, ChromeTab, Limits, Node};
use super::{
    perms,
    trace::{self, StopTrigger},
};
use std::time::{Duration, Instant};
use std::{collections::HashSet, sync::Mutex};
use tauri::{AppHandle, Wry};

const LEFT_AFTER: Duration = Duration::from_millis(900);
const LEFT_WITHOUT_PAGE_AFTER: Duration = Duration::from_millis(1800);
const ROOM_END_CONFIRM_WINDOW: Duration = Duration::from_secs(4);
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
            | "you've left the meeting"
            | "you have left the meeting"
            | "you've been removed from the meeting"
            | "you were removed from the meeting"
            | "this meeting has ended"
            | "the meeting has ended"
            | "your meeting has ended"
            | "the host has ended this meeting"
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
    reconnecting: Vec<LiveMeet>,
    terminal_tabs: Vec<TerminalTab>,
    outside_meet_tabs: Vec<String>,
}

#[derive(Clone, Debug)]
struct TerminalTab {
    title: String,
    room: Option<String>,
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

fn is_meet_title(title: &str) -> bool {
    title.starts_with("Meet - ") || is_generic_meet_title(title) || is_left_text(title)
}

fn committed_outside_meet(title: &str, address: &str, pages: &[&Node]) -> bool {
    if title.is_empty() || is_meet_title(title) {
        return false;
    }
    // Chrome's own selected New Tab page can expose no URL or content at all.
    if title == "New Tab" && address.trim().is_empty() {
        return true;
    }
    let mut matching = pages.iter().filter(|page| page.title == title);
    let Some(page) = matching.next().filter(|_| matching.next().is_none()) else {
        return false;
    };
    let Ok(page_url) = url::Url::parse(&page.url) else {
        return false;
    };
    let address = address.trim();
    let address_url = url::Url::parse(address)
        .ok()
        .filter(|url| url.has_host())
        .or_else(|| url::Url::parse(&format!("https://{address}")).ok());
    let Some(address_url) = address_url else {
        return false;
    };
    // The address field by itself might be edited without committing a navigation.
    // The web area's actual URL must independently show the same external site.
    matches!(page_url.scheme(), "http" | "https")
        && page_url
            .host_str()
            .is_some_and(|host| host != "meet.google.com" && address_url.host_str() == Some(host))
}

/// Browse Chrome's own controls and outer web areas, without letting page
/// content impersonate a tab strip or the address bar.
fn walk_chrome_ui<'a>(node: &'a Node, visit: &mut impl FnMut(&'a Node)) {
    visit(node);
    if node.role != "AXWebArea" {
        for child in &node.children {
            walk_chrome_ui(child, visit);
        }
    }
}

fn is_selected(value: &str) -> bool {
    matches!(value, "true" | "1")
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PageState {
    Live,
    Reconnecting,
    Ended,
    Home,
    Unknown,
}

fn is_live_control(node: &Node) -> bool {
    let labels = [&node.title, &node.desc, &node.value];
    (node.subrole == "AXLandmarkRegion"
        && labels.iter().any(|label| label.as_str() == "Call controls"))
        || (node.role == "AXButton" && labels.iter().any(|label| label.as_str() == "Leave call"))
}

/// Restrict a high-trust panel to the browser's top-level Meet content.
/// An embedded page or presentation can contain its own buttons and dialogs.
fn walk_meet_ui<'a>(node: &'a Node, visit: &mut impl FnMut(&'a Node)) {
    visit(node);
    for child in node
        .children
        .iter()
        .filter(|child| child.role != "AXWebArea")
    {
        walk_meet_ui(child, visit);
    }
}

fn is_scoped_end_panel(panel: &Node) -> bool {
    let dialog = matches!(
        panel.role.as_str(),
        "AXDialog" | "AXAlertDialog" | "AXAlert"
    ) || matches!(
        panel.subrole.as_str(),
        "AXApplicationDialog" | "AXApplicationAlertDialog"
    );
    let main = panel.subrole == "AXLandmarkMain";
    if !dialog && !main {
        return false;
    }

    let mut message = false;
    let mut rejoin = false;
    let mut home = false;
    let mut live_controls = false;
    walk_meet_ui(panel, &mut |node| {
        let labels = [&node.title, &node.desc, &node.value];
        message |= (matches!(node.role.as_str(), "AXHeading" | "AXAlert")
            || (dialog && node.role == "AXStaticText"))
            && labels.iter().any(|label| is_left_text(label));
        if matches!(node.role.as_str(), "AXButton" | "AXLink") {
            rejoin |= labels
                .iter()
                .any(|label| matches!(label.as_str(), "Rejoin" | "Rejoin call"));
            home |= labels
                .iter()
                .any(|label| label.as_str() == "Return to home screen");
        }
        live_controls |= is_live_control(node);
    });
    message
        && !live_controls
        && (if dialog {
            rejoin || home
        } else {
            rejoin && home
        })
}

pub(super) fn live_meet_page(page: &Node) -> bool {
    matches!(classify_page(page, false), PageState::Live)
}

fn classify_page(page: &Node, home: bool) -> PageState {
    let mut controls = false;
    let mut reconnecting = false;
    let mut end_heading = false;
    let mut end_text = false;
    let mut exit_action = false;
    let mut start_meeting = false;
    let mut meeting_code = false;
    walk_meet_ui(page, &mut |node| {
        let labels = [&node.title, &node.desc, &node.value];
        controls |= is_live_control(node);
        let heading = matches!(node.role.as_str(), "AXHeading" | "AXAlert");
        reconnecting |= heading
            && labels.iter().any(|label| {
                matches!(
                    label
                        .trim()
                        .trim_end_matches(['.', '…'])
                        .to_ascii_lowercase()
                        .as_str(),
                    "trying to reconnect" | "reconnecting" | "reconnecting to the meeting"
                )
            });
        end_heading |= heading && labels.iter().any(|label| is_left_text(label));
        end_text |= node.role == "AXStaticText" && labels.iter().any(|label| is_left_text(label));
        exit_action |= matches!(node.role.as_str(), "AXButton" | "AXLink")
            && labels.iter().any(|label| {
                matches!(
                    label.as_str(),
                    "Rejoin" | "Rejoin call" | "Return to home screen"
                )
            });
        if home {
            start_meeting |= node.role == "AXButton"
                && labels.iter().any(|label| label.as_str() == "New meeting");
            meeting_code |= node.role == "AXTextField"
                && labels
                    .iter()
                    .any(|label| label.as_str() == "Enter a code or link");
        }
    });
    if controls {
        // Chrome may retain the old call toolbar and recording badge while
        // Meet switches to its separate, actionable post-call screen.
        if !reconnecting && (end_heading || end_text) && exit_action {
            let mut confirmed_panel = false;
            walk_meet_ui(page, &mut |node| {
                confirmed_panel |= !confirmed_panel && is_scoped_end_panel(node)
            });
            if confirmed_panel {
                return PageState::Ended;
            }
        }
        PageState::Live
    } else if reconnecting {
        PageState::Reconnecting
    } else if end_heading || (end_text && exit_action) {
        PageState::Ended
    } else if home && start_meeting && meeting_code {
        PageState::Home
    } else {
        PageState::Unknown
    }
}

fn inspect_windows(windows: &[Node]) -> ChromeEvidence {
    let mut evidence = ChromeEvidence::default();
    for window in windows {
        let mut selected = Vec::new();
        let mut room = None;
        let mut home_address = false;
        let mut addresses = Vec::new();
        let mut marked = Vec::new();
        let mut pages = Vec::new();
        walk_chrome_ui(window, &mut |node| {
            if is_browser_tab(node) {
                let (title, in_use) = split_tab_title(&node.title);
                let selected_here = is_selected(&node.value);
                if selected_here {
                    selected.push(title);
                }
                if in_use {
                    if let Some(meet_title) = title.strip_prefix("Meet - ") {
                        marked.push((meet_title, selected_here));
                    }
                }
            }
            if node.role == "AXTextField" && node.title == "Address and search bar" {
                addresses.push(node.value.as_str());
                home_address |= is_meet_home(&node.value);
                if let Some(code) = meet_room(&node.value) {
                    room = Some(code);
                }
            }
            if node.role == "AXWebArea" {
                pages.push(node);
            }
        });

        let selected = match selected.as_slice() {
            [only] => Some(*only),
            _ => None,
        };
        if let (Some(tab), [address]) = (selected, addresses.as_slice()) {
            if committed_outside_meet(tab, address, &pages) {
                evidence.outside_meet_tabs.push(tab.to_owned());
            }
        }
        let address_missing = addresses.iter().all(|address| address.trim().is_empty());
        if selected.is_none() {
            let mut candidates = pages.iter().filter_map(|page| {
                let page_room = meet_room(&page.url)?;
                (is_meet_title(&page.title) && (address_missing || room == Some(page_room)))
                    .then_some((*page, page_room))
            });
            if let Some((page, page_room)) =
                candidates.next().filter(|_| candidates.next().is_none())
            {
                if classify_page(page, false) == PageState::Ended {
                    // Without AX selection, this becomes terminal only if a
                    // separate native inventory positively verifies the tracked tab.
                    evidence.terminal_tabs.push(TerminalTab {
                        title: page.title.clone(),
                        room: Some(page_room.to_owned()),
                    });
                }
            }
        }
        let mut terminal_selected_tab = false;
        if let Some(tab) = selected.filter(|tab| is_meet_title(tab)) {
            let home = home_address && is_generic_meet_title(tab);
            let mut candidates = pages.into_iter().filter(|page| {
                // A real URL can correlate the page even after its title changes.
                // If Chrome exposes no URL, require the selected tab title and address.
                if page.url.is_empty() {
                    page.title == tab && (room.is_some() || home)
                } else if home {
                    is_meet_home(&page.url)
                } else if address_missing {
                    // The committed AX page URL can replace a temporarily absent
                    // omnibox, but only when its top-level title matches the selected tab.
                    page.title == tab && meet_room(&page.url).is_some()
                } else {
                    room.is_some() && room == meet_room(&page.url)
                }
            });
            if let Some(page) = candidates.next().filter(|_| candidates.next().is_none()) {
                let selected_room = room.or_else(|| meet_room(&page.url));
                let call = LiveMeet {
                    title: tab.strip_prefix("Meet - ").unwrap_or(tab).to_owned(),
                    room: selected_room.map(str::to_owned),
                };
                match classify_page(page, home) {
                    PageState::Live if call.room.is_some() => evidence.live.push(call),
                    PageState::Reconnecting if call.room.is_some() => {
                        evidence.reconnecting.push(call)
                    }
                    PageState::Ended if call.room.is_some() => {
                        evidence.ended.push(call);
                        terminal_selected_tab = true;
                    }
                    PageState::Ended | PageState::Home if home => {
                        terminal_selected_tab = true;
                    }
                    _ => {}
                }
                if terminal_selected_tab {
                    evidence.terminal_tabs.push(TerminalTab {
                        title: tab.to_owned(),
                        room: selected_room.map(str::to_owned),
                    });
                }
            }
        }

        for (title, selected_here) in marked {
            let selected_here = selected_here && selected.is_some();
            if selected_here && terminal_selected_tab {
                continue; // Chrome can retain the media badge on this ended tab.
            }
            let call = LiveMeet {
                title: title.to_owned(),
                room: room.filter(|_| selected_here).map(str::to_owned),
            };
            if !evidence.live.contains(&call) {
                evidence.live.push(call);
            }
        }
    }
    evidence
}

fn confirmed_same_room(call: &LiveMeet, ended: &LiveMeet) -> bool {
    call.room
        .as_ref()
        .is_some_and(|room| ended.room.as_ref() == Some(room))
}

fn terminal_for_selected_tab<'a>(
    candidate: &str,
    is_selected: impl FnOnce() -> bool,
    titles: impl Iterator<Item = &'a str>,
    terminal_tabs: &'a [TerminalTab],
) -> Option<&'a TerminalTab> {
    let mut matching = terminal_tabs
        .iter()
        .filter(|terminal| terminal.title == candidate);
    let terminal = matching.next()?;
    (matching.next().is_none()
        && titles
            .filter(|title| split_tab_title(title).0 == candidate)
            .count()
            == 1
        && is_selected())
    .then_some(terminal)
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
    PresentSelected,
    Closed,
    NavigatedAway,
    EndedPage,
}

trait NativeTab: Clone + PartialEq {
    fn is_selected(&self) -> bool;
    fn is_destroyed(&self) -> bool;
}

impl NativeTab for ChromeTab {
    fn is_selected(&self) -> bool {
        ChromeTab::is_selected(self)
    }

    fn is_destroyed(&self) -> bool {
        ChromeTab::is_destroyed(self)
    }
}

struct TrackedTab<T> {
    pid: i32,
    call: LiveMeet,
    tab: T,
}

impl<T: NativeTab> TrackedTab<T> {
    fn match_live(pid: i32, call: &LiveMeet, tabs: &[(String, T)]) -> Option<Self> {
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

    fn presence(&self, pid: i32, tabs: &[(String, T)], evidence: &ChromeEvidence) -> TabPresence {
        if self.pid != pid {
            return TabPresence::Unknown;
        }
        if let Some((title, tab)) = tabs.iter().find(|(_, tab)| tab == &self.tab) {
            let name = split_tab_title(title).0;
            if terminal_for_selected_tab(
                name,
                || tab.is_selected(),
                tabs.iter().map(|(title, _)| title.as_str()),
                &evidence.terminal_tabs,
            )
            .is_some_and(|end| {
                self.call
                    .room
                    .as_ref()
                    .zip(end.room.as_ref())
                    .is_none_or(|(before, after)| before == after)
            }) {
                return TabPresence::EndedPage;
            }
            if !tab.is_selected() {
                return TabPresence::Present;
            }
            // Chrome's native tab element can persist after the tab it represented
            // has gone. A selected replacement is terminal only with positive
            // evidence of a committed non-Meet page and no old/in-use Meet tab.
            if self.call.room.is_some()
                && evidence
                    .outside_meet_tabs
                    .iter()
                    .filter(|title| title.as_str() == name)
                    .count()
                    == 1
                && tabs
                    .iter()
                    .filter(|(title, _)| split_tab_title(title).0 == name)
                    .count()
                    == 1
                && !tabs.iter().any(|(title, _)| {
                    let (title, in_use) = split_tab_title(title);
                    in_use
                        || is_generic_meet_title(title)
                        || title
                            .strip_prefix("Meet - ")
                            .is_some_and(|title| title.eq_ignore_ascii_case(&self.call.title))
                })
            {
                return TabPresence::NavigatedAway;
            }
            return TabPresence::PresentSelected;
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

struct BrowserScan<T> {
    pid: i32,
    evidence: ChromeEvidence,
    /// None is a failed or skipped inventory. An empty successful scan is different.
    tabs: Option<Vec<(String, T)>>,
}

struct ChromeTracking<T> {
    owner: Option<i32>,
    tracked_tab: Option<TrackedTab<T>>,
}

impl<T: NativeTab> ChromeTracking<T> {
    fn new() -> Self {
        Self {
            owner: None,
            tracked_tab: None,
        }
    }

    fn needs_inventory(&self, pid: i32, evidence: &ChromeEvidence) -> bool {
        // Other browser instances still need their badges checked, even when the
        // owner is steady and can skip its more expensive inventory.
        self.tracked_tab.as_ref().is_none_or(|tracked| {
            tracked.pid != pid
                || evidence.live.iter().all(|call| call.room.is_none())
                || tracked.tab.is_destroyed()
        })
    }

    fn observe(&mut self, scans: &[BrowserScan<T>]) -> (ChromeEvidence, TabPresence, bool) {
        let mut evidence = ChromeEvidence {
            live: scans
                .iter()
                .flat_map(|scan| scan.evidence.live.iter().cloned())
                .collect(),
            reconnecting: scans
                .iter()
                .flat_map(|scan| scan.evidence.reconnecting.iter().cloned())
                .collect(),
            ..Default::default()
        };
        if !evidence.live.is_empty() {
            // More than one Chrome process can be in the same Meet. Its URL may
            // be unique, but the native tab owner must be unique as well.
            let mut browsers = scans.iter().filter(|scan| !scan.evidence.live.is_empty());
            let owner = browsers.next().filter(|_| browsers.next().is_none());
            let mut live = unique_call(&evidence).cloned();
            let owner = owner.filter(|_| live.is_some());
            let pid = owner.map(|scan| scan.pid);
            if self.tracked_tab.as_ref().is_some_and(|tracked| {
                pid != Some(tracked.pid)
                    || !live
                        .as_ref()
                        .is_some_and(|call| same_call(call, &tracked.call))
            }) {
                self.tracked_tab = None;
            }
            self.owner = pid;
            if let Some((owner, call)) = owner.zip(live.as_mut()) {
                if let Some(mut matched) = owner
                    .tabs
                    .as_deref()
                    .and_then(|tabs| TrackedTab::match_live(owner.pid, call, tabs))
                {
                    if call.room.is_none() {
                        if let Some(previous) = self
                            .tracked_tab
                            .as_ref()
                            .filter(|tracked| tracked.tab == matched.tab)
                        {
                            // A badge on the exact native tab is useful liveness
                            // evidence without replacing its verified room.
                            call.room.clone_from(&previous.call.room);
                            matched.call.room.clone_from(&call.room);
                            for observed in &mut evidence.live {
                                if observed.room.is_none() && same_call(observed, call) {
                                    observed.room.clone_from(&call.room);
                                }
                            }
                        }
                    }
                    self.tracked_tab = Some(matched);
                } else if call.room.is_some() {
                    if let Some(tracked) = &mut self.tracked_tab {
                        tracked.call.room.clone_from(&call.room);
                    }
                }
            }
            evidence.ended = scans
                .iter()
                .flat_map(|scan| scan.evidence.ended.iter().cloned())
                .collect();
            return (
                evidence,
                TabPresence::Unknown,
                owner.is_some_and(|scan| scan.tabs.is_some()),
            );
        }

        let Some(owner) = scans.iter().find(|scan| Some(scan.pid) == self.owner) else {
            // A missing process or AX scan is not proof that the recorded tab closed.
            return (evidence, TabPresence::Unknown, false);
        };
        evidence.ended.clone_from(&owner.evidence.ended);
        evidence
            .terminal_tabs
            .clone_from(&owner.evidence.terminal_tabs);
        let tab = self
            .tracked_tab
            .as_ref()
            .zip(owner.tabs.as_deref())
            .map_or(TabPresence::Unknown, |(tracked, tabs)| {
                tracked.presence(owner.pid, tabs, &owner.evidence)
            });
        (evidence, tab, owner.tabs.is_some())
    }
}

fn add_native_badges<T: NativeTab>(evidence: &mut ChromeEvidence, tabs: &[(String, T)]) {
    // The bounded page scan may not reach every tab strip. A positive badge
    // protects a live call, but a stale badge for a terminal page does not.
    for (title, tab) in tabs {
        let (browser_title, in_use) = split_tab_title(title);
        if let Some(title) = browser_title.strip_prefix("Meet - ").filter(|_| in_use) {
            if terminal_for_selected_tab(
                browser_title,
                || tab.is_selected(),
                tabs.iter().map(|(title, _)| title.as_str()),
                &evidence.terminal_tabs,
            )
            .is_some()
            {
                // The outer page walk can see the same stale unselected badge
                // before the native inventory independently verifies selection.
                evidence
                    .live
                    .retain(|call| call.title != title || call.room.is_some());
                continue;
            }
            if !evidence.live.iter().any(|call| call.title == title) {
                evidence.live.push(LiveMeet {
                    title: title.to_owned(),
                    room: None,
                });
            }
        }
    }
}

#[derive(Debug)]
struct EndCandidate {
    reason: StopTrigger,
    since: Instant,
    verified_room: bool,
    selected_checks: u8,
}

#[derive(Debug, Default)]
struct Watch {
    seen: Option<LiveMeet>,
    candidate: Option<EndCandidate>,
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
        let call = self.seen.as_ref()?;
        if !evidence.reconnecting.is_empty() {
            self.candidate = None;
            return None;
        }

        let room_ended = evidence
            .ended
            .iter()
            .any(|ended| confirmed_same_room(call, ended));
        let reason = if room_ended || tab == TabPresence::EndedPage {
            Some(StopTrigger::MeetEnded)
        } else if tab == TabPresence::Closed {
            Some(StopTrigger::MeetTabClosed)
        } else if tab == TabPresence::NavigatedAway {
            Some(StopTrigger::MeetTabNavigated)
        } else {
            None
        };

        if self.candidate.as_ref().is_some_and(|candidate| {
            candidate.verified_room && now.duration_since(candidate.since) > ROOM_END_CONFIRM_WINDOW
        }) {
            self.candidate = None;
        }

        if let Some(reason) = reason {
            if let Some(candidate) = &mut self.candidate {
                // A same-room end page and native destruction of its tracked tab
                // corroborate each other, even if the last page can no longer load.
                let corroborated_departure = candidate.verified_room
                    && matches!(
                        reason,
                        StopTrigger::MeetTabClosed | StopTrigger::MeetTabNavigated
                    );
                let corroborated_room = room_ended
                    && matches!(
                        candidate.reason,
                        StopTrigger::MeetTabClosed | StopTrigger::MeetTabNavigated
                    );
                if candidate.reason == reason || corroborated_departure || corroborated_room {
                    if corroborated_room {
                        candidate.reason = StopTrigger::MeetEnded;
                    }
                    candidate.verified_room |= room_ended;
                    candidate.selected_checks = 0;
                    return (now.duration_since(candidate.since) >= LEFT_AFTER).then_some(reason);
                }
            }
            self.candidate = Some(EndCandidate {
                reason,
                since: now,
                verified_room: room_ended,
                selected_checks: 0,
            });
            return None;
        }

        let Some(candidate) = self
            .candidate
            .as_mut()
            .filter(|candidate| candidate.verified_room)
        else {
            self.candidate = None;
            return None;
        };
        // A weak scan cannot start or confirm an exit. After explicit same-room
        // end evidence only, two native checks of the same selected tab can
        // finish debounce while Chrome briefly drops the page accessibility tree.
        match tab {
            TabPresence::PresentSelected => {
                candidate.selected_checks = candidate.selected_checks.saturating_add(1);
                (candidate.selected_checks >= 2
                    && now.duration_since(candidate.since) >= LEFT_WITHOUT_PAGE_AFTER)
                    .then_some(candidate.reason)
            }
            TabPresence::Unknown => {
                candidate.selected_checks = 0;
                None
            }
            _ => {
                self.candidate = None;
                None
            }
        }
    }
}

pub fn start(app: AppHandle<Wry>) {
    let _ = std::thread::Builder::new()
        .name("meet-leave".into())
        .spawn(move || tauri::async_runtime::block_on(run(app)));
}

async fn run(app: AppHandle<Wry>) {
    let mut watch = Watch::default();
    let mut recording_session = None;
    let mut chrome = ChromeTracking::<ChromeTab>::new();
    let mut awakened_chrome = HashSet::new();
    let mut ticker = tokio::time::interval(POLL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        ticker.tick().await;
        let recording = crate::audio::recording_commands::is_recording().await;
        let session = recording.then(super::clock::session_start).flatten();
        if !recording || recording_session != session {
            // Calendar switches and quick manual restarts need no idle poll.
            recording_session = session;
            watch = Watch::default();
            chrome = ChromeTracking::new();
        }
        if !recording {
            if !crate::calendar::autorecord::watches_for_reconnect() {
                if let Ok(mut latest) = LIVE.lock() {
                    *latest = None;
                }
                trace::note("meet-watch", "idle");
                continue;
            }
        }
        let accessible = perms::accessibility_granted();
        let pids = if accessible {
            ax::find_pids(CallApp::Chrome)
        } else {
            Vec::new()
        };
        awakened_chrome.retain(|pid| pids.contains(pid));
        let scans: Vec<_> = pids
            .iter()
            .map(|&pid| {
                let wake = awakened_chrome.insert(pid);
                let mut evidence =
                    inspect_windows(&ax::snapshot_windows(pid, wake, &Limits::poll()));
                let tabs = chrome
                    .needs_inventory(pid, &evidence)
                    .then(|| ax::chrome_tabs(pid))
                    .flatten();
                if let Some(tabs) = &tabs {
                    add_native_badges(&mut evidence, tabs);
                }
                BrowserScan {
                    pid,
                    evidence,
                    tabs,
                }
            })
            .collect();
        let (evidence, tab, has_inventory) = chrome.observe(&scans);
        let live = unique_call(&evidence);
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
        let trigger = if session.is_some() {
            watch.observe(&evidence, tab, now)
        } else {
            None
        };
        if recording {
            let state = if trigger.is_some() {
                "terminal_confirmed"
            } else if watch.candidate.is_some() {
                "terminal_pending_confirmation"
            } else if !accessible {
                "accessibility_unavailable"
            } else if pids.is_empty() {
                "chrome_unavailable"
            } else if !evidence.ended.is_empty() && !evidence.live.is_empty() {
                "terminal_with_live_call"
            } else if live.is_some_and(|call| call.room.is_some()) {
                "live_room_observed"
            } else if live.is_some() {
                "live_badge_only"
            } else if !evidence.live.is_empty() {
                "multiple_live_calls"
            } else if watch.seen.is_none() {
                "no_tracked_live_call"
            } else if !evidence.terminal_tabs.is_empty() {
                "terminal_not_correlated"
            } else if !has_inventory {
                "tab_inventory_unavailable"
            } else if matches!(tab, TabPresence::Present | TabPresence::PresentSelected) {
                "tab_present_no_terminal_page"
            } else {
                "exit_unconfirmed"
            };
            trace::note("meet-watch", state);
        }
        if let Some(trigger) = trigger {
            if super::clock::session_start() != session {
                continue;
            }
            if let Ok(mut latest) = LIVE.lock() {
                *latest = None;
            }
            if let Err(e) = crate::tray::stop_recording_and_save(&app, trigger).await {
                log::warn!("Meet call ended but stopping failed: {e}");
            }
            watch = Watch::default();
            chrome = ChromeTracking::new();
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

    #[derive(Clone)]
    struct FixtureTab {
        id: u8,
        destroyed: std::rc::Rc<std::cell::Cell<bool>>,
    }

    impl PartialEq for FixtureTab {
        fn eq(&self, other: &Self) -> bool {
            self.id == other.id
        }
    }

    impl NativeTab for FixtureTab {
        fn is_selected(&self) -> bool {
            true
        }
        fn is_destroyed(&self) -> bool {
            self.destroyed.get()
        }
    }

    fn scan(
        pid: i32,
        windows: &[Node],
        tabs: Option<Vec<(&str, FixtureTab)>>,
    ) -> BrowserScan<FixtureTab> {
        let mut evidence = inspect_windows(windows);
        let tabs = tabs.map(|tabs| {
            tabs.into_iter()
                .map(|(title, tab)| (title.to_string(), tab))
                .collect::<Vec<_>>()
        });
        if let Some(tabs) = &tabs {
            add_native_badges(&mut evidence, tabs);
        }
        BrowserScan {
            pid,
            evidence,
            tabs,
        }
    }

    #[test]
    fn acquires_the_second_chromes_meet_and_confirms_only_its_destroyed_tab() {
        let tab = FixtureTab {
            id: 1,
            destroyed: Default::default(),
        };
        let mut chrome = ChromeTracking::new();
        let mut watch = Watch::default();
        let now = Instant::now();
        let (live, presence, found) = chrome.observe(&[
            scan(101, &[], Some(vec![])),
            scan(202, &[live()], Some(vec![("Meet - Planning", tab.clone())])),
        ]);
        assert!(found);
        assert_eq!(chrome.owner, Some(202));
        assert_eq!(
            chrome.tracked_tab.as_ref().map(|tracked| tracked.pid),
            Some(202)
        );
        assert_eq!(watch.observe(&live, presence, now), None);

        tab.destroyed.set(true);
        // Same-room terminal on the unrelated process cannot substitute for
        // a failed inventory from the process holding the recorded tab.
        let failed = [scan(101, &[end(ROOM)], Some(vec![])), scan(202, &[], None)];
        let (evidence, presence, found) = chrome.observe(&failed);
        assert!(!found);
        assert_eq!(presence, TabPresence::Unknown);
        assert!(evidence.ended.is_empty());
        assert_eq!(
            watch.observe(&evidence, presence, now + Duration::from_secs(1)),
            None
        );

        // The owner still exists after its final tab closes. Its empty native
        // inventory plus the invalid old handle is affirmative closure evidence.
        assert!(chrome.needs_inventory(202, &ChromeEvidence::default()));
        let closed = [scan(101, &[], Some(vec![])), scan(202, &[], Some(vec![]))];
        let (evidence, presence, found) = chrome.observe(&closed);
        assert!(found);
        assert_eq!(presence, TabPresence::Closed);
        assert_eq!(
            watch.observe(&evidence, presence, now + Duration::from_secs(2)),
            None
        );
        assert_eq!(
            watch.observe(&evidence, presence, now + Duration::from_secs(3)),
            Some(StopTrigger::MeetTabClosed)
        );
    }

    fn chrome_page(title: &str, address: &str, committed_url: &str) -> Node {
        let tab = Node {
            subrole: "AXTabButton".into(),
            value: "true".into(),
            ..node("AXRadioButton", title, vec![])
        };
        let address = Node {
            value: address.into(),
            ..node("AXTextField", "Address and search bar", vec![])
        };
        let page = Node {
            url: committed_url.into(),
            ..node("AXWebArea", title, vec![])
        };
        node("AXWindow", title, vec![tab, address, page])
    }

    #[test]
    fn a_recycled_ax_slot_can_confirm_the_tracked_meet_has_gone() {
        let tab = FixtureTab {
            id: 1,
            destroyed: Default::default(),
        };
        let mut chrome = ChromeTracking::new();
        let mut watch = Watch::default();
        let now = Instant::now();
        let (evidence, presence, _) = chrome.observe(&[scan(
            202,
            &[live()],
            Some(vec![("Meet - Planning", tab.clone())]),
        )]);
        assert_eq!(
            unique_call(&evidence).and_then(|call| call.room.as_deref()),
            Some("abc-defg-hij")
        );
        watch.observe(&evidence, presence, now);

        let badge = &[("Meet - Planning - Microphone recording", tab.clone())];
        let (evidence, presence, _) = chrome.observe(&[scan(202, &[], Some(badge.to_vec()))]);
        assert_eq!(
            unique_call(&evidence).and_then(|call| call.room.as_deref()),
            Some("abc-defg-hij")
        );
        watch.observe(&evidence, presence, now + Duration::from_secs(1));

        let replacement = chrome_page(
            "Reference",
            "example.com/guide",
            "https://example.com/guide",
        );
        let scan = scan(202, &[replacement], Some(vec![("Reference", tab)]));
        let (evidence, presence, _) = chrome.observe(&[scan]);
        assert_eq!(presence, TabPresence::NavigatedAway);
        assert_eq!(
            watch.observe(&evidence, presence, now + Duration::from_secs(2)),
            None
        );
        assert_eq!(
            watch.observe(&evidence, presence, now + Duration::from_secs(3)),
            Some(StopTrigger::MeetTabNavigated),
        );
    }

    #[test]
    fn an_uncommitted_navigation_or_a_meet_that_is_still_present_cannot_stop() {
        let tab = FixtureTab {
            id: 1,
            destroyed: Default::default(),
        };
        let other = FixtureTab {
            id: 2,
            destroyed: Default::default(),
        };
        let mut chrome = ChromeTracking::new();
        chrome.observe(&[scan(
            202,
            &[live()],
            Some(vec![("Meet - Planning", tab.clone())]),
        )]);
        let outside = chrome_page(
            "Reference",
            "example.com/guide",
            "https://example.com/guide",
        );
        let cases = [
            scan(
                202,
                &[chrome_page(
                    "Reference",
                    "example.com/guide",
                    "https://meet.google.com/abc-defg-hij",
                )],
                Some(vec![("Reference", tab.clone())]),
            ),
            scan(
                202,
                &[chrome_page(
                    "Google Meet",
                    "meet.google.com",
                    "https://meet.google.com/",
                )],
                Some(vec![("Google Meet", tab.clone())]),
            ),
            scan(
                202,
                &[outside.clone()],
                Some(vec![("Reference", tab.clone()), ("Meet - Planning", other)]),
            ),
            scan(
                202,
                &[outside],
                Some(vec![("Reference - Microphone recording", tab)]),
            ),
        ];
        for scan in cases {
            let (_, presence, _) = chrome.observe(&[scan]);
            assert_eq!(presence, TabPresence::PresentSelected);
        }
    }

    #[test]
    fn a_new_same_title_native_tab_does_not_inherit_the_old_room() {
        let original = FixtureTab {
            id: 1,
            destroyed: Default::default(),
        };
        let replacement = FixtureTab {
            id: 2,
            destroyed: Default::default(),
        };
        let mut chrome = ChromeTracking::new();
        chrome.observe(&[scan(
            202,
            &[live()],
            Some(vec![("Meet - Planning", original)]),
        )]);
        let (observed, _, _) = chrome.observe(&[scan(
            202,
            &[],
            Some(vec![(
                "Meet - Planning - Microphone recording",
                replacement.clone(),
            )]),
        )]);
        assert_eq!(
            unique_call(&observed).and_then(|call| call.room.as_deref()),
            None
        );
        let (_, presence, _) = chrome.observe(&[scan(
            202,
            &[chrome_page("New Tab", "", "")],
            Some(vec![("New Tab", replacement)]),
        )]);
        assert_eq!(presence, TabPresence::PresentSelected);
    }

    #[test]
    fn a_live_native_badge_in_another_chrome_vetoes_the_tracked_tab_close() {
        let recorded = FixtureTab {
            id: 1,
            destroyed: Default::default(),
        };
        let other = FixtureTab {
            id: 2,
            destroyed: Default::default(),
        };
        let mut chrome = ChromeTracking::new();
        let mut watch = Watch::default();
        let now = Instant::now();
        let (evidence, presence, _) = chrome.observe(&[
            scan(101, &[], Some(vec![])),
            scan(
                202,
                &[live()],
                Some(vec![("Meet - Planning", recorded.clone())]),
            ),
        ]);
        watch.observe(&evidence, presence, now);
        recorded.destroyed.set(true);
        let (evidence, presence, _) =
            chrome.observe(&[scan(101, &[], Some(vec![])), scan(202, &[], Some(vec![]))]);
        assert_eq!(presence, TabPresence::Closed);
        watch.observe(&evidence, presence, now + Duration::from_secs(1));
        let (evidence, presence, _) = chrome.observe(&[
            scan(
                101,
                &[],
                Some(vec![(
                    "Meet - Another meeting - Microphone recording",
                    other,
                )]),
            ),
            scan(202, &[], Some(vec![])),
        ]);
        assert_eq!(
            watch.observe(&evidence, presence, now + Duration::from_secs(2)),
            None
        );
        assert_eq!(chrome.owner, Some(101));
    }

    fn ended_with_stale_toolbar(room: &str, panel: Node) -> Node {
        let mut browser = window(
            room,
            "Planning",
            vec![node("AXButton", "Leave call", vec![]), panel],
        );
        browser.children[0]
            .title
            .push_str(" - Microphone recording");
        browser.children[2].url = format!("https://{room}");
        browser
    }

    fn end_dialog() -> Node {
        node(
            "AXDialog",
            "",
            vec![
                node("AXHeading", "This meeting has ended", vec![]),
                node("AXButton", "Rejoin", vec![]),
            ],
        )
    }

    #[test]
    fn explicit_post_call_panel_stops_while_the_native_tab_is_still_open() {
        let tab = FixtureTab {
            id: 1,
            destroyed: Default::default(),
        };
        let now = Instant::now();
        let mut chrome = ChromeTracking::new();
        let mut watch = Watch::default();
        let (evidence, presence, _) = chrome.observe(&[scan(
            202,
            &[live()],
            Some(vec![("Meet - Planning", tab.clone())]),
        )]);
        watch.observe(&evidence, presence, now);

        let mut ended = ended_with_stale_toolbar(ROOM, end_dialog());
        // After the call, Chrome may refresh the page AX tree before the
        // browser address field returns. The selected tab and committed URL agree.
        ended.children.remove(1);
        let tabs = Some(vec![(
            "Meet - Planning - Microphone recording",
            tab.clone(),
        )]);
        let scans = [scan(202, &[ended], tabs)];
        let (evidence, presence, _) = chrome.observe(&scans);
        assert!(!tab.is_destroyed());
        assert!(evidence.live.is_empty());
        assert_eq!(presence, TabPresence::EndedPage);
        assert_eq!(
            watch.observe(&evidence, presence, now + Duration::from_secs(1)),
            None
        );
        let (evidence, presence, _) = chrome.observe(&scans);
        assert_eq!(
            watch.observe(&evidence, presence, now + Duration::from_secs(2)),
            Some(StopTrigger::MeetEnded)
        );
    }

    #[test]
    fn incomplete_outer_selection_needs_a_unique_native_tab_to_confirm_end() {
        let tab = FixtureTab {
            id: 1,
            destroyed: Default::default(),
        };
        let mut chrome = ChromeTracking::new();
        chrome.observe(&[scan(
            202,
            &[live()],
            Some(vec![("Meet - Planning", tab.clone())]),
        )]);
        let mut ended = ended_with_stale_toolbar(ROOM, end_dialog());
        ended.children[0].value.clear();
        let without_native = scan(202, std::slice::from_ref(&ended), None);
        let (_evidence, presence, _) = chrome.observe(&[without_native]);
        assert_eq!(presence, TabPresence::Unknown);

        let tabs = Some(vec![("Meet - Planning - Microphone recording", tab)]);
        let (evidence, presence, _) = chrome.observe(&[scan(202, &[ended], tabs)]);
        assert!(evidence.live.is_empty());
        assert_eq!(presence, TabPresence::EndedPage);
    }

    #[test]
    fn terminal_main_needs_both_actions_and_cannot_override_reconnect_or_foreign_room() {
        let main = |children| Node {
            subrole: "AXLandmarkMain".into(),
            ..node("AXGroup", "", children)
        };
        let main_end = main(vec![
            node("AXHeading", "You left the meeting", vec![]),
            node("AXButton", "Rejoin call", vec![]),
            node("AXLink", "Return to home screen", vec![]),
        ]);
        assert_eq!(
            inspect_windows(&[ended_with_stale_toolbar(ROOM, main_end)])
                .ended
                .len(),
            1
        );
        let incomplete_main = main(vec![
            node("AXHeading", "You left the meeting", vec![]),
            node("AXButton", "Rejoin", vec![]),
        ]);
        assert!(
            inspect_windows(&[ended_with_stale_toolbar(ROOM, incomplete_main)])
                .ended
                .is_empty()
        );

        let embedded = node("AXWebArea", "Embedded content", vec![end_dialog()]);
        assert!(inspect_windows(&[ended_with_stale_toolbar(ROOM, embedded)])
            .ended
            .is_empty());
        let mut reconnect = ended_with_stale_toolbar(ROOM, end_dialog());
        reconnect.children[2]
            .children
            .push(node("AXAlert", "Reconnecting", vec![]));
        assert!(inspect_windows(&[reconnect]).ended.is_empty());

        let mut watch = Watch::default();
        let now = Instant::now();
        watch.observe(
            &inspect_windows(&[live()]),
            TabPresence::PresentSelected,
            now,
        );
        let foreign = inspect_windows(&[ended_with_stale_toolbar(OTHER_ROOM, end_dialog())]);
        assert_eq!(
            watch.observe(
                &foreign,
                TabPresence::PresentSelected,
                now + Duration::from_secs(1)
            ),
            None
        );
        assert_eq!(
            watch.observe(
                &foreign,
                TabPresence::PresentSelected,
                now + Duration::from_secs(2)
            ),
            None
        );
    }

    #[test]
    fn selected_terminal_page_is_not_vetoed_by_its_stale_badge() {
        let mut watch = Watch::default();
        let t = Instant::now();
        watch.observe(&inspect_windows(&[live()]), TabPresence::Present, t);
        let mut ended = end(ROOM);
        ended.children[0]
            .title
            .push_str(" - Camera and microphone recording");
        let evidence = inspect_windows(&[ended]);
        assert!(evidence.live.is_empty());
        assert_eq!(evidence.ended.len(), 1);
        assert_eq!(
            watch.observe(
                &evidence,
                TabPresence::Present,
                t + Duration::from_millis(200)
            ),
            None
        );
        assert_eq!(
            watch.observe(
                &evidence,
                TabPresence::Present,
                t + Duration::from_millis(1200)
            ),
            Some(StopTrigger::MeetEnded)
        );
    }

    #[test]
    fn explicit_call_controls_and_another_live_room_both_veto_stop() {
        let mut old = end(ROOM);
        old.children[0].title.push_str(" - Microphone recording");
        let another = window(
            OTHER_ROOM,
            "Other planning",
            vec![node("AXButton", "Leave call", vec![])],
        );
        let evidence = inspect_windows(&[old.clone(), another]);
        assert_eq!(evidence.live.len(), 1);
        assert_eq!(evidence.ended.len(), 1);
        let mut watch = Watch::default();
        let t = Instant::now();
        watch.observe(&inspect_windows(&[live()]), TabPresence::Present, t);
        assert_eq!(watch.observe(&evidence, TabPresence::Present, t), None);
        assert_eq!(
            watch.observe(&evidence, TabPresence::Present, t + Duration::from_secs(2)),
            None
        );
        old.children[2]
            .children
            .push(node("AXButton", "Leave call", vec![]));
        let evidence = inspect_windows(&[old]);
        assert_eq!(evidence.live.len(), 1);
        assert!(evidence.ended.is_empty());
    }

    #[test]
    fn terminal_page_requires_real_meet_scope_and_a_confirmed_room_match() {
        let mut w = window(
            ROOM,
            "Planning",
            vec![
                node("AXStaticText", "You've left the meeting", vec![]),
                node("AXButton", "Rejoin", vec![]),
            ],
        );
        w.children[0].value = "1".into();
        w.children[2].title = "You left the meeting".into();
        w.children[2].url = "https://meet.google.com/abc-defg-hij".into();
        assert_eq!(inspect_windows(&[w.clone()]).ended.len(), 1);
        w.children[2].children.pop();
        assert!(inspect_windows(&[w.clone()]).ended.is_empty());
        w.children[2]
            .children
            .push(node("AXButton", "Rejoin", vec![]));
        w.children[2].url = "https://meet.google.com.evil.example/abc-defg-hij".into();
        assert!(inspect_windows(&[w]).ended.is_empty());

        let evidence = inspect_windows(&[end(OTHER_ROOM)]);
        let mut watch = Watch {
            seen: Some(LiveMeet {
                title: "Planning".into(),
                room: None,
            }),
            ..Default::default()
        };
        let t = Instant::now();
        assert_eq!(watch.observe(&evidence, TabPresence::Present, t), None);
        assert_eq!(
            watch.observe(&evidence, TabPresence::Present, t + Duration::from_secs(3)),
            None
        );
    }

    #[test]
    fn native_stale_badge_is_ignored_only_for_the_unique_selected_terminal_tab() {
        let marked = "Meet - Planning - Microphone recording";
        let mut ended = end(ROOM);
        ended.children[0].title = marked.into();
        let evidence = inspect_windows(&[ended]);
        let terminal = &evidence.terminal_tabs;
        assert!(terminal_for_selected_tab(
            "Meet - Planning",
            || true,
            [marked].into_iter(),
            terminal
        )
        .is_some());
        assert!(terminal_for_selected_tab(
            "Meet - Planning",
            || false,
            [marked].into_iter(),
            terminal
        )
        .is_none());
        assert!(terminal_for_selected_tab(
            "Meet - Planning",
            || true,
            [marked, "Meet - Planning"].into_iter(),
            terminal
        )
        .is_none());
    }

    #[test]
    fn meet_landing_exit_panel_is_terminal_even_before_home_fields_load() {
        let mut landing = window(
            "https://meet.google.com/landing",
            "Planning",
            vec![
                node("AXStaticText", "You left the meeting", vec![]),
                node("AXLink", "Return to home screen", vec![]),
            ],
        );
        landing.children[0].title = "Google Meet".into();
        landing.children[2].title = "Google Meet".into();
        let evidence = inspect_windows(&[landing]);
        assert_eq!(evidence.terminal_tabs.len(), 1);
        assert!(evidence.ended.is_empty(), "home alone has no room binding");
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
    fn same_room_end_can_survive_a_disappearing_page_on_the_same_selected_tab() {
        let mut watch = Watch::default();
        let t = Instant::now();
        let no_page = ChromeEvidence::default();
        let ended = inspect_windows(&[end(ROOM)]);
        watch.observe(&inspect_windows(&[live()]), TabPresence::PresentSelected, t);
        assert_eq!(
            watch.observe(&ended, TabPresence::Unknown, t + Duration::from_secs(1)),
            None
        );
        assert_eq!(
            watch.observe(
                &no_page,
                TabPresence::PresentSelected,
                t + Duration::from_millis(1900)
            ),
            None
        );
        assert_eq!(
            watch.observe(
                &no_page,
                TabPresence::PresentSelected,
                t + Duration::from_millis(2800)
            ),
            Some(StopTrigger::MeetEnded)
        );
    }

    #[test]
    fn the_native_tab_really_closing_confirms_a_recent_same_room_end() {
        let mut watch = Watch::default();
        let t = Instant::now();
        watch.observe(&inspect_windows(&[live()]), TabPresence::PresentSelected, t);
        watch.observe(
            &inspect_windows(&[end(ROOM)]),
            TabPresence::Unknown,
            t + Duration::from_secs(1),
        );
        assert_eq!(
            watch.observe(
                &ChromeEvidence::default(),
                TabPresence::Closed,
                t + Duration::from_secs(2)
            ),
            Some(StopTrigger::MeetTabClosed)
        );
    }

    #[test]
    fn a_same_room_end_confirms_a_recent_native_departure() {
        let t = Instant::now();
        let live = inspect_windows(&[live()]);
        let ended = inspect_windows(&[end(ROOM)]);
        let no_page = ChromeEvidence::default();
        for departure in [TabPresence::Closed, TabPresence::NavigatedAway] {
            let mut watch = Watch::default();
            watch.observe(&live, TabPresence::PresentSelected, t);
            assert_eq!(
                watch.observe(&no_page, departure, t + Duration::from_secs(1)),
                None
            );
            assert_eq!(
                watch.observe(&ended, TabPresence::Unknown, t + Duration::from_secs(2)),
                Some(StopTrigger::MeetEnded)
            );
        }
    }

    #[test]
    fn an_early_end_panel_keeps_debounce_and_records_the_verified_reason() {
        let t = Instant::now();
        let ended = inspect_windows(&[end(ROOM)]);
        let no_page = ChromeEvidence::default();
        let mut watch = Watch::default();
        watch.observe(&inspect_windows(&[live()]), TabPresence::PresentSelected, t);
        watch.observe(&no_page, TabPresence::Closed, t + Duration::from_secs(1));
        assert_eq!(
            watch.observe(
                &ended,
                TabPresence::Unknown,
                t + Duration::from_millis(1400)
            ),
            None
        );
        assert_eq!(
            watch.observe(
                &no_page,
                TabPresence::PresentSelected,
                t + Duration::from_millis(1900)
            ),
            None
        );
        assert_eq!(
            watch.observe(
                &no_page,
                TabPresence::PresentSelected,
                t + Duration::from_millis(2800)
            ),
            Some(StopTrigger::MeetEnded)
        );
    }

    #[test]
    fn missing_ax_and_unselected_or_unrelated_tabs_cannot_confirm_a_pending_end() {
        let mut watch = Watch::default();
        let t = Instant::now();
        let no_page = ChromeEvidence::default();
        let ended = inspect_windows(&[end(ROOM)]);
        watch.observe(&inspect_windows(&[live()]), TabPresence::PresentSelected, t);
        watch.observe(&ended, TabPresence::Unknown, t + Duration::from_secs(1));
        for seconds in [2, 3, 6] {
            assert_eq!(
                watch.observe(
                    &no_page,
                    TabPresence::Unknown,
                    t + Duration::from_secs(seconds)
                ),
                None
            );
        }

        watch.observe(&ended, TabPresence::Unknown, t + Duration::from_secs(7));
        assert_eq!(
            watch.observe(&no_page, TabPresence::Present, t + Duration::from_secs(8)),
            None
        );
        assert_eq!(
            watch.observe(
                &no_page,
                TabPresence::PresentSelected,
                t + Duration::from_secs(9)
            ),
            None
        );
        watch.observe(
            &inspect_windows(&[end(OTHER_ROOM)]),
            TabPresence::Unknown,
            t + Duration::from_secs(10),
        );
        assert_eq!(
            watch.observe(
                &no_page,
                TabPresence::PresentSelected,
                t + Duration::from_secs(11)
            ),
            None
        );
        assert_eq!(
            watch.observe(
                &no_page,
                TabPresence::PresentSelected,
                t + Duration::from_secs(12)
            ),
            None
        );
    }

    #[test]
    fn a_live_or_reconnecting_room_cancels_the_pending_end() {
        let live_here = inspect_windows(&[live()]);
        let live_elsewhere = inspect_windows(&[window(
            OTHER_ROOM,
            "Another meeting",
            vec![node("AXButton", "Leave call", vec![])],
        )]);
        let reconnecting = inspect_windows(&[window(
            ROOM,
            "Planning",
            vec![
                node("AXHeading", "You left the meeting", vec![]),
                node("AXHeading", "Trying to reconnect…", vec![]),
            ],
        )]);
        assert_eq!(reconnecting.reconnecting.len(), 1);
        assert!(reconnecting.ended.is_empty());
        let no_page = ChromeEvidence::default();
        let ended = inspect_windows(&[end(ROOM)]);
        for resume in [&live_here, &live_elsewhere, &reconnecting] {
            let mut watch = Watch::default();
            let t = Instant::now();
            watch.observe(&live_here, TabPresence::PresentSelected, t);
            watch.observe(&ended, TabPresence::Unknown, t + Duration::from_secs(1));
            watch.observe(
                &no_page,
                TabPresence::PresentSelected,
                t + Duration::from_millis(1900),
            );
            assert_eq!(
                watch.observe(
                    resume,
                    TabPresence::PresentSelected,
                    t + Duration::from_millis(2800)
                ),
                None
            );
            assert_eq!(
                watch.observe(
                    &no_page,
                    TabPresence::PresentSelected,
                    t + Duration::from_millis(3700)
                ),
                None
            );
        }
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
            terminal_tabs: vec![TerminalTab {
                title: "Google Meet".into(),
                room: None,
            }],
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
                TabPresence::EndedPage,
                t + Duration::from_secs(2)
            ),
            None
        );
        assert_eq!(
            watch.observe(
                &arbitrary_home,
                TabPresence::EndedPage,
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
        assert!(!inspect_windows(&[home(
            "https://meet.google.com/landing?authuser=0",
            controls.clone()
        )])
        .terminal_tabs
        .is_empty());
        assert!(
            inspect_windows(&[home("https://meet.google.com.example", controls)])
                .terminal_tabs
                .is_empty()
        );
        assert!(inspect_windows(&[home("https://meet.google.com", vec![])])
            .terminal_tabs
            .is_empty());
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
