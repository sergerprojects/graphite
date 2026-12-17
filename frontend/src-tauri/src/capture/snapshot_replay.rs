//! Local acceptance replay. No app windows, personal data, or network needed.
use super::{
    ax::{CallApp, Node},
    files,
    frame::Frame,
    keeper::Keeper,
    screen,
    snapshots::{cropped, detector::detect},
    store,
};
use std::{collections::BTreeSet, path::Path, process::Command};

#[test]
#[ignore = "runs macOS Vision on fictional slides rendered by Swift"]
fn fictional_snapshot_replay() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let script =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/snapshot-fixtures.swift");
    assert!(Command::new("swift")
        .arg(script)
        .arg(dir)
        .status()
        .unwrap()
        .success());
    for app in [
        CallApp::Chrome,
        CallApp::Slack,
        CallApp::Teams,
        CallApp::Zoom,
    ] {
        replay_platform(dir, app);
    }
}

fn replay_platform(fixtures: &Path, app: CallApp) {
    let meeting = tempfile::tempdir().unwrap();
    let dir = meeting.path();
    let mut keeper = Keeper::new(Default::default());
    let mut distinct = BTreeSet::new();
    let mut duplicates = 0;
    let mut t = 0.0;
    // The two presenters use the same slide template. Revisit earlier slides.
    for (pos, id) in (0..24).chain([4, 7, 14, 20, 21, 23]).enumerate() {
        if pos == 12 {
            keeper.reset_picture();
        }
        let window = call_window(app, false, if pos < 12 { "Riley" } else { "Morgan" });
        let share = detect(app, 10, &window).unwrap().expect("visible share");
        let raw = std::fs::read(fixtures.join(format!("{id}.bgra"))).unwrap();
        let mut pixels = [255, 0, 255, 255].repeat(1100 * 700);
        for (y, row) in raw.chunks_exact(960 * 4).enumerate() {
            let at = ((y + 70) * 1100 + 40) * 4;
            pixels[at..at + row.len()].copy_from_slice(row);
        }
        let raw_window = Frame::new(1100, 700, pixels).unwrap();
        let base = cropped(&raw_window, share.window, share.crop).unwrap();
        assert!(!base.bgra.chunks_exact(4).any(|px| px == [255, 0, 255, 255]));
        for tick in 0..6 {
            let mut frame = base.clone();
            // A moving cursor should neither force a save nor prevent settling.
            for y in 130..142 {
                let offset = 4 * (y * frame.w + 70 + tick * 100);
                frame.bgra[offset..offset + 32].fill(50);
            }
            t += 1.0;
            assert!(!frame.is_blank());
            if !keeper.offer_frame(&frame, t, false) {
                continue;
            }
            let png = frame.to_png().unwrap();
            let text = screen::ocr_frame(&frame).expect("Vision should read the slide");
            if id == 0 {
                assert!(
                    text.to_lowercase().contains("pipeline"),
                    "Unexpected OCR: {text}"
                );
            }
            if keeper.text_is_repeat(&text) {
                keeper.undo_keep();
                continue;
            }
            keeper.remember_text(&text);
            store::save(dir, &png, Some(&text), t, (frame.w, frame.h)).unwrap();
            if !distinct.insert(id) {
                duplicates += 1;
            }
        }
    }
    let images = files::list_images(dir);
    assert_eq!(images.len(), distinct.len() + duplicates);
    assert!(images.windows(2).all(|pair| pair[0].at < pair[1].at));
    assert!(images
        .iter()
        .all(|i| i.text.as_ref().is_some_and(|t| !t.is_empty())));
    let missing = (0..24)
        .filter(|i| !distinct.contains(i))
        .collect::<Vec<_>>();
    eprintln!(
        "{app:?} captured {}/24 distinct screens, {duplicates} duplicates, missing {missing:?}",
        distinct.len()
    );
    assert!(distinct.len() * 100 >= 95 * 24);
    assert!(duplicates * 100 < 5 * images.len());
    assert!(!dir.join("screens/.diag").exists());
}

fn call_window(app: CallApp, overlap: bool, presenter: &str) -> Node {
    let node = |role: &str, title: &str, frame| Node {
        role: role.into(),
        title: title.into(),
        frame: Some(frame),
        ..Node::default()
    };
    let bounds = [-1400., -300., 1100., 700.];
    let stage = [-1360., -230., 960., 540.];
    let panel = if overlap {
        [-640., -250., 320., 610.]
    } else {
        [-395., -250., 88., 610.]
    };
    let mut window = node("AXWindow", "Review", bounds);
    let mut view = node("AXGroup", &format!("{presenter}’s screen"), stage);
    let chat = node("AXGroup", "Thread", panel);
    let leave = node("AXButton", "Leave call", [-990., 330., 80., 30.]);
    if app == CallApp::Chrome {
        let mut page = node("AXWebArea", "Meet - Review", bounds);
        page.url = "https://meet.google.com/abc-defg-hij".into();
        let mut presentation = node("AXGroup", "Presentation", [-1355., -285., 500., 35.]);
        presentation.subrole = "AXLandmarkRegion".into();
        presentation.children.push(node(
            "AXHeading",
            &format!("{presenter} (Presenting)"),
            presentation.frame.unwrap(),
        ));
        view.subrole = "AXLandmarkMain".into();
        view.children.push(node("AXImage", "", stage));
        page.children = vec![presentation, view, chat, leave];
        window.children.push(page);
    } else if app == CallApp::Zoom {
        window.title = format!("You are viewing {presenter}’s screen");
        view.id = "ZMShareView".into();
        window.children = vec![view, chat];
    } else {
        if app == CallApp::Slack {
            window.dom_classes.push("p-huddle_window_content".into());
        }
        if app == CallApp::Teams {
            view.dom_classes.push("screen-share-renderer".into());
        }
        window.children = vec![view, chat, leave];
    }
    window
}

// Simulate a second display to the left, a private panel over the right
// quarter of the stage, and an unrelated overlapping window from another PID.
#[test]
fn four_platforms_keep_only_presenter_pixels() {
    use super::screen::WindowInfo;
    for app in [
        CallApp::Chrome,
        CallApp::Slack,
        CallApp::Teams,
        CallApp::Zoom,
    ] {
        let window = call_window(app, true, "Morgan");
        let bounds = window.frame.unwrap();
        let share = detect(app, 10, &window).unwrap().expect("known share");
        let target = WindowInfo {
            id: 11,
            pid: 10,
            frame: bounds,
            on_screen: true,
            title: window.title.clone(),
        };
        let other = WindowInfo {
            id: 12,
            pid: 101,
            ..target.clone()
        };
        let options = [other, target];
        assert_eq!(share.bind(&options).unwrap().id, 11);
        for scale in [1usize, 2] {
            let w = 1100 * scale;
            let h = 700 * scale;
            // Everything unshared (including the overlapping thread) is magenta.
            let mut pixels = [255, 0, 255, 255].repeat(w * h);
            for y in 70 * scale..610 * scale {
                pixels[(y * w + 40 * scale) * 4..(y * w + 760 * scale) * 4].fill(200);
            }
            let window_pic = Frame::new(w, h, pixels).unwrap();
            let saved = cropped(&window_pic, bounds, share.crop).unwrap();
            assert!(
                saved.w >= 700 * scale && saved.h >= 520 * scale,
                "{app:?} clipped stage"
            );
            assert!(
                saved.bgra.iter().all(|p| *p == 200),
                "{app:?} included private pixels"
            );
        }
    }
}
