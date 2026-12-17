//! Only a positively identified presentation surface is eligible. Application
//! controls, arbitrary large images, and window titles alone are never stages.
use super::{
    active,
    ax::{CallApp, Node},
    meet, same_window, share_crop, ShareCrop,
};
use crate::capture::screen::WindowInfo;
type Rect = [f64; 4];

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Share {
    pub app: CallApp,
    pub pid: i32,
    pub window: Rect,
    pub title: String,
    pub owner: String,
    pub own: bool,
    pub crop: Rect,
}

impl Share {
    pub fn bind<'a>(&self, windows: &'a [WindowInfo]) -> Option<&'a WindowInfo> {
        let mut matches = windows
            .iter()
            .filter(|w| w.pid == self.pid && w.on_screen && same_window(self.window, w.frame));
        let w = matches.next()?;
        fn normalize(title: &str) -> &str {
            title
                .strip_suffix(" - Google Chrome")
                .or_else(|| title.strip_suffix(" – Google Chrome"))
                .unwrap_or(title)
                .trim()
        }
        if matches.next().is_some()
            || (!w.title.is_empty()
                && !self.title.is_empty()
                && normalize(&w.title) != normalize(&self.title))
        {
            return None;
        }
        Some(w)
    }
}

fn valid(r: Rect) -> bool {
    r.iter().all(|v| v.is_finite()) && r[2] > 0. && r[3] > 0.
}
fn contains(a: Rect, b: Rect) -> bool {
    valid(a) && valid(b) && (0..2).all(|i| a[i] <= b[i] && b[i] + b[i + 2] <= a[i] + a[i + 2])
}
fn labels(n: &Node) -> impl Iterator<Item = &str> {
    [n.title.as_str(), n.desc.as_str(), n.help.as_str()]
        .into_iter()
        .map(str::trim)
        .filter(|s| !s.is_empty())
}
fn class(n: &Node, c: &str) -> bool {
    n.dom_classes.iter().any(|s| s == c)
}
fn native_surface(app: CallApp, n: &Node) -> bool {
    if !matches!(
        n.role.as_str(),
        "AXGroup" | "AXImage" | "AXVideo" | "AXScrollArea" | "AXSplitGroup" | "AXUnknown"
    ) {
        return false;
    }
    let tags: &[&str] = match app {
        CallApp::Slack => &[
            "p-huddle_screen_share",
            "p-huddle_screen_share__video",
            "p-huddle_peer_tile__video--screen_share",
            "p-huddle_screen_share_video",
        ],
        CallApp::Teams => &[
            "screen-share-renderer",
            "screenshare-video",
            "screen-share-video",
            "shared-content-view",
            "screenshare-renderer",
        ],
        CallApp::Zoom => &["ZMScreenShareView", "ZMShareView", "ZMShareContentView"],
        _ => return false,
    };
    tags.iter()
        .any(|tag| class(n, tag) || n.id == *tag || n.dom_id == *tag)
        || labels(n).any(|s| {
            let l = s.to_lowercase();
            matches!(
                l.as_str(),
                "shared screen"
                    | "shared content"
                    | "screen sharing content"
                    | "screen share"
                    | "screen share video"
                    | "shared presentation"
                    | "shared screen content"
            ) || l.ends_with("'s screen")
                || l.ends_with("’s screen")
                || l.starts_with("screen shared by ")
        })
}

fn presenter(text: &str) -> Option<String> {
    let t = text.trim().to_lowercase().replace('’', "'");
    if matches!(
        t.as_str(),
        "you are sharing your screen"
            | "you're sharing your screen"
            | "you are presenting"
            | "your screen"
            | "you are screen sharing"
    ) {
        return Some("you".into());
    }
    let t = t
        .strip_prefix("you are viewing ")
        .or_else(|| t.strip_prefix("you're viewing "))
        .unwrap_or(&t);
    let name = t
        .strip_suffix("'s screen")
        .or_else(|| t.strip_suffix(" is sharing their screen"))
        .or_else(|| t.strip_suffix(" is sharing a screen"))
        .or_else(|| t.strip_suffix(" is presenting"))
        .or_else(|| t.strip_suffix(" is screen sharing"))
        .or_else(|| t.strip_prefix("screen shared by "))?
        .trim();
    (!name.is_empty()
        && name.len() <= 100
        && !matches!(
            name,
            "someone" | "a participant" | "presenter" | "another participant"
        ))
    .then(|| name.into())
}

fn blocker(n: &Node) -> bool {
    matches!(
        n.role.as_str(),
        "AXTextArea"
            | "AXTextField"
            | "AXDialog"
            | "AXPopover"
            | "AXSheet"
            | "AXMenu"
            | "AXAlert"
            | "AXDrawer"
            | "AXToolbar"
    ) || matches!(
        n.subrole.as_str(),
        "AXLandmarkComplementary" | "AXApplicationDialog"
    ) || n.dom_classes.iter().any(|c| {
        c == "p-huddle_peer_tile"
            || c.starts_with("p-huddle_thread")
            || c.contains("chat-pane")
            || c.contains("message-list")
            || c.starts_with("p-thread")
            || c.contains("chat-panel")
            || c.contains("participant-tile")
            || c.contains("video-tile")
            || c.contains("gallery-view")
    }) || labels(n).any(|s| {
        let t = s.to_lowercase();
        matches!(
            t.as_str(),
            "chat"
                | "meeting chat"
                | "in-call messages"
                | "messages"
                | "thread"
                | "people"
                | "participants"
                | "call controls"
                | "reactions"
                | "captions"
                | "meeting controls"
                | "side panel"
        ) || t.contains(", computer audio")
            || t.contains(", video off")
            || t.contains(", video on")
            || t.ends_with(", active speaker")
    })
}

fn native(app: CallApp, window: &Node) -> Result<Option<(Rect, String, bool)>, ()> {
    let mut stages = Vec::new();
    let mut names = std::collections::HashSet::new();
    let mut call = false;
    let mut own = false;
    window.walk(&mut |n| {
        if native_surface(app, n) {
            if let Some(f) = n
                .frame
                .filter(|r| valid(*r) && r[2] >= 200. && r[3] >= 150.)
            {
                stages.push(f);
            }
        }
        if app == CallApp::Slack
            && (class(n, "p-view_contents--huddle") || class(n, "p-huddle_window_content"))
        {
            call = true;
        }
        if n.role == "AXButton" {
            for s in labels(n) {
                if matches!(
                    s.to_lowercase().as_str(),
                    "leave"
                        | "leave meeting"
                        | "leave call"
                        | "leave huddle"
                        | "hang up"
                        | "end meeting"
                ) {
                    call = true;
                }
                if matches!(
                    s.to_lowercase().as_str(),
                    "stop sharing" | "stop share" | "stop presenting" | "stop screen sharing"
                ) {
                    own = true;
                }
            }
        }
        if std::ptr::eq(n, window)
            || native_surface(app, n)
            || matches!(n.role.as_str(), "AXHeading" | "AXStatus" | "AXAlert")
        {
            names.extend(labels(n).filter_map(presenter));
        }
    });
    if stages.is_empty() {
        return Ok(None);
    }
    let detached = app == CallApp::Zoom
        && (presenter(&window.title).is_some()
            || window.title.to_lowercase().contains("screen share"));
    if !call && !detached {
        return Ok(None);
    }
    if own {
        names.insert("you".into());
    }
    if names.len() != 1 {
        return Err(());
    }
    let owner = names.into_iter().next().ok_or(())?;
    own |= matches!(owner.as_str(), "you" | "your" | "me" | "my")
        || owner.contains("(you)")
        || owner.contains("(me)");
    let stage = stages
        .iter()
        .copied()
        .find(|r| stages.iter().all(|outer| contains(*outer, *r)))
        .ok_or(())?;
    Ok(Some((stage, owner, own)))
}

pub(crate) fn detect(app: CallApp, pid: i32, window: &Node) -> Result<Option<Share>, ()> {
    if window.role != "AXWindow" {
        return Ok(None);
    }
    let mut tiles = vec![];
    let (stage, owner, mut own, root) = if app == CallApp::Chrome {
        let Some(page) = meet::meet_page(window) else {
            return Ok(None);
        };
        if crate::capture::leave::meet_room(&page.url).is_none()
            || !crate::capture::leave::live_meet_page(page)
        {
            return Ok(None);
        }
        let Some(s) = meet::detect(window) else {
            return Ok(None);
        };
        // The whole browser page is not a presentation. Reject an embedded
        // meeting inside a different page and any fallback to the full page.
        let mut embedded = false;
        window.walk(&mut |n| {
            if n.role == "AXWebArea" && !std::ptr::eq(n, page) {
                n.walk(&mut |child| embedded |= std::ptr::eq(child, page));
            }
        });
        if embedded || s.presenter.is_empty() || !contains(s.page, s.stage) || s.page == s.stage {
            return Err(());
        }
        tiles = active::meet_tiles(page);
        (
            s.stage,
            s.presenter.clone(),
            s.own || s.presenter.eq_ignore_ascii_case("you"),
            page,
        )
    } else {
        let Some((stage, owner, own)) = native(app, window)? else {
            return Ok(None);
        };
        (stage, owner, own, window)
    };
    let frame = window.frame.ok_or(())?;
    if window.truncated || !contains(frame, stage) || stage == frame {
        return Err(());
    }
    let mut unsafe_overlay = false;
    root.walk(&mut |n| {
        if n.role == "AXButton"
            && labels(n).any(|s| {
                matches!(
                    s.to_lowercase().as_str(),
                    "stop presenting"
                        | "stop sharing"
                        | "stop screen sharing"
                        | "stop share"
                        | "stop sharing your screen"
                )
            })
        {
            own = true;
        }
        if !blocker(n) {
            return;
        }
        let Some(rect) = n.frame else {
            unsafe_overlay = true;
            return;
        };
        if !valid(rect) {
            return;
        }
        tiles.push(active::Tile {
            name: String::new(),
            is_self: false,
            classes: Default::default(),
            area: rect[2] * rect[3],
            rect,
        });
    });
    if unsafe_overlay || tiles.len() > 128 {
        return Err(());
    }
    let crop = match share_crop(stage, &tiles, meet::controls_top(root)) {
        ShareCrop::Clear(c) | ShareCrop::Recovered(c) => c,
        _ => return Err(()),
    };
    if !contains(stage, crop)
        || crop[2] < 200.
        || crop[3] < 150.
        || active::tile_coverage(crop, &tiles) > 0.
    {
        return Err(());
    }
    Ok(Some(Share {
        app,
        pid,
        window: frame,
        title: window.title.clone(),
        owner,
        own,
        crop,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn node(role: &str, title: &str, frame: Rect) -> Node {
        Node {
            role: role.into(),
            title: title.into(),
            frame: Some(frame),
            ..Default::default()
        }
    }
    fn window(app: CallApp) -> Node {
        let mut w = node("AXWindow", "Example meeting", [0., 0., 1200., 810.]);
        let mut stage = node("AXGroup", "Ana Park’s screen", [12., 85., 901., 620.]);
        let mut leave = node("AXButton", "Leave", [600., 750., 75., 32.]);
        match app {
            CallApp::Chrome => {
                let mut page = node("AXWebArea", "Meet - Example", [0., 55., 1200., 755.]);
                page.url = "https://meet.google.com/abc-defg-hij".into();
                leave.title = "Leave call".into();
                let mut region = node("AXGroup", "Presentation", [10., 55., 900., 30.]);
                region.subrole = "AXLandmarkRegion".into();
                region.children.push(node(
                    "AXHeading",
                    "Ana Park (Presenting)",
                    [20., 55., 200., 26.],
                ));
                stage.subrole = "AXLandmarkMain".into();
                stage.title.clear();
                stage
                    .children
                    .push(node("AXImage", "", stage.frame.unwrap()));
                page.children = vec![stage, region, leave];
                w.children = vec![page];
                return w;
            }
            CallApp::Zoom => {
                w.title = "You are viewing Ana Park’s screen".into();
                stage.id = "ZMShareView".into();
                w.children = vec![stage];
                return w;
            }
            CallApp::Slack => w.dom_classes.push("p-huddle_window_content".into()),
            CallApp::Teams => stage.dom_classes.push("screen-share-renderer".into()),
        }
        w.children = vec![stage, leave];
        w
    }
    #[test]
    fn verified_shares_exclude_chat_and_detect_presenter_switches() {
        for app in [
            CallApp::Chrome,
            CallApp::Slack,
            CallApp::Teams,
            CallApp::Zoom,
        ] {
            let mut w = window(app);
            let first = detect(app, 7, &w).unwrap().unwrap();
            assert!(!first.own);
            let chat = node("AXGroup", "Meeting chat", [800., 60., 400., 700.]);
            if app == CallApp::Chrome {
                w.children[0].children.push(chat);
            } else {
                w.children.push(chat);
            }
            let second = detect(app, 7, &w).unwrap().unwrap();
            assert!(second.crop[0] + second.crop[2] <= 800.);
            assert_ne!(first, second);
            if app == CallApp::Chrome {
                w.children[0].children[1].children[0].title = "Ben Cho (Presenting)".into();
            } else {
                w.children[0].title = "Ben Cho’s screen".into();
                if app == CallApp::Zoom {
                    w.title = "You are viewing Ben Cho’s screen".into();
                }
            }
            assert_ne!(second.owner, detect(app, 7, &w).unwrap().unwrap().owner);
        }
    }
    #[test]
    fn rejects_ambiguous_surfaces_and_unrelated_windows() {
        let mut w = window(CallApp::Slack);
        let other = node("AXImage", "Ana Park’s screen", [50., 90., 490., 690.]);
        w.children.push(other);
        assert!(detect(CallApp::Slack, 7, &w).is_err());
        w.children.clear();
        w.children
            .push(node("AXImage", "Chat attachment", [10., 10., 950., 680.]));
        assert_eq!(detect(CallApp::Slack, 7, &w), Ok(None));
        let mut w = window(CallApp::Zoom);
        w.children.clear();
        assert_eq!(detect(CallApp::Zoom, 7, &w), Ok(None));
        let mut w = window(CallApp::Chrome);
        w.children[0].url = "https://example.org/meet".into();
        assert_eq!(detect(CallApp::Chrome, 7, &w), Ok(None));
    }
    #[test]
    fn own_or_unknown_presenter_is_not_treated_as_remote() {
        let mut w = window(CallApp::Teams);
        w.children[0].title = "Shared screen".into();
        assert!(detect(CallApp::Teams, 7, &w).is_err());
        w.children
            .push(node("AXButton", "Stop sharing", [0., 720., 120., 60.]));
        assert!(detect(CallApp::Teams, 7, &w).unwrap().unwrap().own);
        w.children[0].title = "Ana Park’s screen".into();
        assert!(detect(CallApp::Teams, 7, &w).is_err());
    }
    #[test]
    fn requires_exactly_one_visible_window_from_the_matching_process() {
        let share = detect(CallApp::Zoom, 7, &window(CallApp::Zoom))
            .unwrap()
            .unwrap();
        let w = WindowInfo {
            pid: 7,
            id: 42,
            title: share.title.clone(),
            frame: share.window,
            on_screen: true,
        };
        assert_eq!(share.bind(std::slice::from_ref(&w)).unwrap().id, 42);
        assert!(share
            .bind(&[
                w.clone(),
                WindowInfo {
                    id: 43,
                    ..w.clone()
                }
            ])
            .is_none());
        assert!(share
            .bind(&[WindowInfo {
                pid: 8,
                ..w.clone()
            }])
            .is_none());
        assert!(share
            .bind(&[WindowInfo {
                title: "Private chat".into(),
                ..w.clone()
            }])
            .is_none());
        assert!(share
            .bind(&[WindowInfo {
                on_screen: false,
                ..w
            }])
            .is_none());
    }
    #[test]
    fn verifies_meet_local_controls_and_rejects_incomplete_layouts() {
        let mut w = window(CallApp::Chrome);
        w.children[0]
            .children
            .push(node("AXButton", "Stop presenting", [900., 740., 120., 50.]));
        assert!(detect(CallApp::Chrome, 7, &w).unwrap().unwrap().own);
        w.truncated = true;
        assert!(detect(CallApp::Chrome, 7, &w).is_err());
        let mut w = window(CallApp::Teams);
        w.children
            .push(node("AXGroup", "Meeting chat", [935., 90., 220., 700.]));
        let s = detect(CallApp::Teams, 7, &w).unwrap().unwrap();
        assert_eq!(s.crop, [12., 85., 901., 620.]);
        w.children.last_mut().unwrap().frame = None;
        assert!(detect(CallApp::Teams, 7, &w).is_err());
    }
    #[test]
    fn synthetic_share_detection_benchmark() {
        let started = std::time::Instant::now();
        let mut cases = 0;
        for app in [
            CallApp::Slack,
            CallApp::Teams,
            CallApp::Zoom,
            CallApp::Chrome,
        ] {
            let shown = window(app);
            let mut hidden = shown.clone();
            hidden.children.clear();
            for _ in 0..250 {
                assert!(detect(app, 7, &shown).unwrap().is_some());
                assert!(detect(app, 7, &hidden).unwrap().is_none());
                cases += 2;
            }
        }
        eprintln!(
            "{} synthetic AX decisions in {:?}",
            cases,
            started.elapsed()
        );
    }
}
