//! While a recording runs: notice when someone shares their screen in a supported call, take a picture of the shared content whenever it changes, read its
//! text, and save both with the meeting. Needs Accessibility and Screen Recording
//! and the "Snapshots" switch in Settings.

use super::ax::{self, CallApp, Limits};
use super::keeper::{KeepRules, Keeper};
use super::{active, clock, meet, perms, screen, store};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Wry};

const IDLE: Duration = Duration::from_secs(2);
const ACTIVE: Duration = Duration::from_secs(1);

/// The two rectangles describe the same window (screen points, a little slack).
pub fn same_window(a: [f64; 4], b: [f64; 4]) -> bool {
    a.iter().zip(b.iter()).all(|(x, y)| (x - y).abs() <= 3.0)
}

/// How much of the smaller box lies inside the other (0 to 1). Window frames from the
/// accessibility tree and from the screen-capture list differ by a few points at most.
pub fn overlap_ratio(a: [f64; 4], b: [f64; 4]) -> f64 {
    let w = (a[0] + a[2]).min(b[0] + b[2]) - a[0].max(b[0]);
    let h = (a[1] + a[3]).min(b[1] + b[3]) - a[1].max(b[1]);
    if w <= 0.0 || h <= 0.0 {
        return 0.0;
    }
    let smaller = (a[2] * a[3]).min(b[2] * b[3]).max(1.0);
    (w * h / smaller).min(1.0)
}

/// Pixel rectangle inside a captured window picture for a stage given in screen points.
pub fn stage_in_pixels(
    window: [f64; 4],
    stage: [f64; 4],
    pic_w: usize,
    pic_h: usize,
) -> (usize, usize, usize, usize) {
    let sx = pic_w as f64 / window[2].max(1.0);
    let sy = pic_h as f64 / window[3].max(1.0);
    let x = ((stage[0] - window[0]) * sx).max(0.0);
    let y = ((stage[1] - window[1]) * sy).max(0.0);
    (
        x as usize,
        y as usize,
        (stage[2] * sx) as usize,
        (stage[3] * sy) as usize,
    )
}

enum ShareCrop {
    Clear([f64; 4]),
    Recovered([f64; 4]),
    TileOverlap,
    NoShare,
}

/// Find the largest rectangle in the reported stage that excludes every known tile.
/// Search tile edges in both directions, so a right-side tile cannot make us
/// discard the usable area above a multi-row gallery.
fn largest_clear_stage(stage: [f64; 4], tiles: &[active::Tile]) -> Option<[f64; 4]> {
    const MARGIN: f64 = 2.0;
    let [left, top, width, height] = stage;
    let (right, bottom) = (left + width, top + height);
    let mut blockers: Vec<_> = tiles
        .iter()
        .filter_map(|tile| {
            let [x, y, w, h] = tile.rect;
            let rect = [
                (x - MARGIN).max(left),
                (y - MARGIN).max(top),
                (x + w + MARGIN).min(right),
                (y + h + MARGIN).min(bottom),
            ];
            (rect[0] < rect[2] && rect[1] < rect[3]).then_some(rect)
        })
        .collect();
    blockers.sort_by(|a, b| a[1].total_cmp(&b[1]));

    let mut edges: Vec<_> = blockers.iter().flat_map(|r| [r[0], r[2]]).collect();
    edges.extend([left, right]);
    edges.sort_by(f64::total_cmp);
    edges.dedup();

    let mut best = None;
    let mut best_area = 0.0;
    for (i, &x0) in edges.iter().enumerate() {
        for &x1 in &edges[i + 1..] {
            let width = x1 - x0;
            if width < 200.0 {
                continue;
            }
            let mut gap_start = top;
            let mut consider_gap = |y0: f64, y1: f64| {
                let height = y1 - y0;
                if height >= 150.0 && width * height > best_area {
                    best_area = width * height;
                    best = Some([x0, y0, width, height]);
                }
            };
            for tile in blockers.iter().filter(|r| r[0] < x1 && r[2] > x0) {
                consider_gap(gap_start, tile[1]);
                gap_start = gap_start.max(tile[3]);
            }
            consider_gap(gap_start, bottom);
        }
    }
    best
}

fn share_crop(stage: [f64; 4], tiles: &[active::Tile], controls_top: Option<f64>) -> ShareCrop {
    let trim_controls = |mut region: [f64; 4]| {
        if let Some(top) = controls_top {
            let cut = region[1] + region[3] - top;
            if top > region[1] + region[3] * 0.5 && cut > 0.0 && cut <= region[3] * 0.17 {
                region[3] = (top - 2.0 - region[1]).max(0.0);
            }
        }
        region
    };
    // A toolbar above the share or a sidebar outside it must not turn a
    // bottom gallery into a right-hand grid. Validate against every tile below.
    let inside: Vec<_> = tiles
        .iter()
        .filter(|t| overlap_ratio(stage, t.rect) > 0.0)
        .cloned()
        .collect();
    let strip_removed = active::without_tile_strip(stage, &inside);
    let region = trim_controls(active::without_tiles(strip_removed, tiles));
    let coverage = active::tile_coverage(region, tiles);
    if region[2] > 0.0 && region[3] > 0.0 && coverage == 0.0 {
        return ShareCrop::Clear(region);
    }

    // A share plus gallery can fool the strip heuristic. Look for a substantial
    // tile-free area in the original stage before treating it as just the call.
    if let Some(clear) = largest_clear_stage(stage, tiles).map(trim_controls) {
        if clear[3] >= 150.0 && clear[2] * clear[3] >= 0.35 * stage[2] * stage[3] {
            return ShareCrop::Recovered(clear);
        }
    }
    if coverage >= 0.5 {
        ShareCrop::NoShare
    } else {
        ShareCrop::TileOverlap
    }
}

use crate::audio::recording_commands as recording;
use std::sync::{Mutex, OnceLock};
use tokio::sync::{mpsc, oneshot, Semaphore};
#[path = "share_detector.rs"]
pub(crate) mod detector;
use detector::Share;

static STATUS: Mutex<&'static str> = Mutex::new("off");
pub fn status() -> String {
    STATUS.lock().unwrap_or_else(|e| e.into_inner()).to_string()
}
fn publish(app: &AppHandle<Wry>, next: &'static str) {
    let mut saved = STATUS.lock().unwrap_or_else(|e| e.into_inner());
    if *saved != next {
        *saved = next;
        drop(saved);
        let _ = app.emit("snapshot-status", next);
        super::trace::note("snapshots", next);
    }
}

type Epoch = (i64, usize);
type Reply = oneshot::Sender<Result<String, String>>;
static REQUEST: OnceLock<mpsc::Sender<(Epoch, Reply)>> = OnceLock::new();

pub async fn manual(app: AppHandle<Wry>) -> Result<String, String> {
    let Some(session) = clock::snapshot_epoch() else {
        publish(&app, "off");
        return Err(NO_SESSION.1.into());
    };
    if let Err((state, msg)) = ready(&app, session).await {
        publish(&app, state);
        return Err(msg.into());
    }
    let (tx, rx) = oneshot::channel();
    REQUEST
        .get()
        .ok_or("The snapshot watcher is unavailable.")?
        .try_send((session, tx))
        .map_err(|_| "A snapshot request is already in progress.")?;
    rx.await.map_err(|_| "The snapshot watcher stopped.")?
}

pub fn start(app: AppHandle<Wry>) {
    let (tx, rx) = mpsc::channel(1);
    if REQUEST.set(tx).is_err() {
        return;
    }
    // A single owner serializes manual requests, automatic captures and writes.
    let _ = std::thread::Builder::new()
        .name("snapshots".into())
        .spawn(move || tauri::async_runtime::block_on(run(app, rx)));
}

#[derive(Default)]
struct Watcher {
    session: Option<(i64, PathBuf)>,
    share: Option<Share>,
    keeper: Keeper,
}

type Failure = (&'static str, &'static str);
const NO_SESSION: Failure = ("off", "Start recording before taking a snapshot.");
const BLOCKED: Failure = (
    "blocked",
    "Couldn’t isolate the shared screen safely. Keep one presentation visible and close overlapping panels.",
);
const WAITING: Failure = (
    "waiting",
    "No supported screen share is visible. Show a presentation and try again.",
);

async fn ready(app: &AppHandle<Wry>, id: Epoch) -> Result<PathBuf, Failure> {
    if !recording::is_recording().await || clock::snapshot_epoch() != Some(id) {
        return Err(NO_SESSION);
    }
    if !super::snapshots_enabled(app) {
        return Err(("off", "Enable snapshots in Settings first."));
    }
    if recording::is_recording_paused().await {
        return Err(("paused", "Resume recording before taking a snapshot."));
    }
    if !perms::screen_granted() || !perms::accessibility_granted() {
        return Err((
            "permission",
            "Allow Screen Recording and Accessibility in macOS Settings.",
        ));
    }
    recording::get_meeting_folder_path()
        .await
        .ok()
        .flatten()
        .map(PathBuf::from)
        .ok_or((
            "waiting",
            "The meeting is still starting. Try again in a moment.",
        ))
}

async fn run(app: AppHandle<Wry>, mut rx: mpsc::Receiver<(Epoch, Reply)>) {
    let mut watcher = Watcher::default();
    loop {
        let delay = if watcher.share.is_some() {
            ACTIVE
        } else {
            IDLE
        };
        let request = tokio::time::timeout(delay, rx.recv()).await.ok().flatten();
        let Some(id) = clock::snapshot_epoch() else {
            watcher = Watcher::default();
            publish(&app, "off");
            if let Some((_, reply)) = request {
                let _ = reply.send(Err(NO_SESSION.1.into()));
            }
            continue;
        };
        if request.as_ref().is_some_and(|(old, _)| *old != id) {
            if let Some((_, reply)) = request {
                let _ = reply.send(Err("The recording changed. Try again.".into()));
            }
            continue;
        }
        let result = watcher.tick(&app, id, request.is_some()).await;
        let answer = match result {
            Ok(saved) => {
                publish(&app, "sharing");
                saved.ok_or_else(|| "No snapshot was saved.".to_string())
            }
            Err((state, msg)) => {
                watcher.share = None;
                watcher.keeper.reset_picture();
                publish(&app, state);
                Err(msg.to_string())
            }
        };
        if let Some((_, reply)) = request {
            let _ = reply.send(answer);
        }
    }
}

fn scan(app: CallApp, pid: i32) -> Result<Option<Share>, Failure> {
    let windows = ax::snapshot_windows(pid, app != CallApp::Zoom, &Limits::poll());
    let mut found = None;
    for window in windows {
        if let Some(view) = detector::detect(app, pid, &window).map_err(|_| BLOCKED)? {
            if found.replace(view).is_some() {
                return Err(BLOCKED);
            }
        }
    }
    Ok(found)
}

fn discover() -> Result<Share, Failure> {
    let mut found = None;
    for app in [
        CallApp::Slack,
        CallApp::Zoom,
        CallApp::Teams,
        CallApp::Chrome,
    ] {
        for pid in ax::find_pids(app) {
            if let Some(view) = scan(app, pid)? {
                if found.replace(view).is_some() {
                    return Err(BLOCKED);
                }
            }
        }
    }
    found.ok_or(WAITING)
}

async fn check(app: &AppHandle<Wry>, id: Epoch, dir: &Path, view: &Share) -> Result<(), Failure> {
    if ready(app, id).await? != dir {
        return Err(NO_SESSION);
    }
    if view.own && !super::own_shares_enabled(app) {
        return Err(("own", "Capturing your own share is disabled."));
    }
    if clock::snapshot_epoch() != Some(id) {
        return Err(NO_SESSION);
    }
    Ok(())
}

// Vision can hang inside a synchronous native call. Keep one worker at most,
// even across session changes. Only the watcher may commit a verified frame.
static OCR_SLOT: Semaphore = Semaphore::const_new(1);

async fn limited_ocr(
    slot: &'static Semaphore,
    limit: Duration,
    recognize: impl FnOnce() -> Option<String> + Send + 'static,
) -> Option<String> {
    let permit = slot.try_acquire().ok()?;
    let (tx, rx) = oneshot::channel();
    std::thread::Builder::new()
        .name("snapshot-ocr".into())
        .spawn(move || {
            let result = recognize();
            drop(permit);
            let _ = tx.send(result);
        })
        .ok()?;
    match tokio::time::timeout(limit, rx).await {
        Ok(Ok(text)) => text,
        _ => {
            super::trace::note(
                "snapshots",
                "Text recognition unavailable, continuing with image only",
            );
            None
        }
    }
}

impl Watcher {
    async fn tick(
        &mut self,
        app: &AppHandle<Wry>,
        id: Epoch,
        manual: bool,
    ) -> Result<Option<String>, Failure> {
        let dir = ready(app, id).await?;
        if self.session.as_ref() != Some(&(id.0, dir.clone())) {
            *self = Self {
                session: Some((id.0, dir.clone())),
                ..Self::default()
            };
        }
        self.keeper.set_kept(store::count(&dir));
        if self.keeper.kept() >= KeepRules::default().max_images {
            return Err(("limit", "This meeting has reached the snapshot limit."));
        }
        let view = discover()?;
        check(app, id, &dir, &view).await?;
        if self.share.as_ref() != Some(&view) {
            self.keeper.reset_picture();
            self.share = Some(view.clone());
        }
        let windows = screen::windows_of_pid(view.pid)
            .await
            .map_err(|_| BLOCKED)?;
        let target = view.bind(&windows).ok_or(BLOCKED)?;
        // Re-read the presenting surface immediately around capture. Never
        // save a stale crop if a tab, presenter, overlay or window changes.
        if scan(view.app, view.pid)?.as_ref() != Some(&view) {
            return Err(BLOCKED);
        }
        check(app, id, &dir, &view).await?;
        let at = clock::stream_now().ok_or(NO_SESSION)?;
        let pic = screen::capture_verified(target)
            .await
            .map_err(|_| BLOCKED)?;
        let after = screen::windows_of_pid(view.pid)
            .await
            .map_err(|_| BLOCKED)?;
        if view.bind(&after).map(|w| w.id) != Some(target.id)
            || scan(view.app, view.pid)?.as_ref() != Some(&view)
        {
            return Err(BLOCKED);
        }
        check(app, id, &dir, &view).await?;
        let shared = cropped(&pic, target.frame, view.crop).ok_or(BLOCKED)?;
        drop(pic);
        if shared.is_blank() {
            return Err((
                "waiting",
                "The presentation is blank. Try again when content is visible.",
            ));
        }
        let mut candidate = self.keeper.clone();
        if !candidate.offer_frame(&shared, at, manual) {
            self.keeper = candidate;
            return Ok(None);
        }
        let size = (shared.w, shared.h);
        let png = shared.to_png().map_err(|_| BLOCKED)?;
        let text = limited_ocr(&OCR_SLOT, Duration::from_secs(1), move || {
            screen::ocr_frame(&shared)
        })
        .await;
        if !manual && text.as_deref().is_some_and(|t| candidate.text_is_repeat(t)) {
            // Remember the checked pixels so a tiny animation doesn't cause
            // OCR every poll. Do not count it against the meeting limit.
            candidate.undo_keep();
            self.keeper = candidate;
            return Ok(None);
        }
        // Text recognition may outlast the share or a presenter handoff.
        if scan(view.app, view.pid)?.as_ref() != Some(&view) {
            return Err(BLOCKED);
        }
        check(app, id, &dir, &view).await?;
        let name = store::save(&dir, &png, text.as_deref(), at, size).map_err(|_| {
            (
                "storage",
                "Couldn’t save this snapshot. Check free space and try again.",
            )
        })?;
        if let Some(t) = text {
            candidate.remember_text(&t);
        }
        self.keeper = candidate;
        let _ = app.emit("snapshot-added", &name);
        Ok(Some(name))
    }
}

pub(super) fn cropped(
    pic: &super::frame::Frame,
    wf: [f64; 4],
    region: [f64; 4],
) -> Option<super::frame::Frame> {
    // Round inward, including a guard for AX/window geometry differences.
    let sx = pic.w as f64 / wf[2];
    let sy = pic.h as f64 / wf[3];
    if !sx.is_finite() || !sy.is_finite() || (sx - sy).abs() > 0.02 {
        return None;
    }
    let x = ((region[0] - wf[0] + 3.) * sx).ceil() as usize;
    let y = ((region[1] - wf[1] + 3.) * sy).ceil() as usize;
    let right = ((region[0] + region[2] - wf[0] - 3.) * sx).floor() as usize;
    let bottom = ((region[1] + region[3] - wf[1] - 3.) * sy).floor() as usize;
    let block = pic.crop(x, y, right.checked_sub(x)?, bottom.checked_sub(y)?)?;
    let (x, y, w, h) = block.main_block();
    if w * 100 >= block.w * 85 && h * 100 >= block.h * 85 {
        block.crop(x, y, w, h)
    } else {
        Some(block)
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn stalled_ocr_does_not_block_following_snapshots_or_publish_late_text() {
        static SLOT: Semaphore = Semaphore::const_new(1);
        let (release, wait) = std::sync::mpsc::channel();
        let limit = Duration::from_secs(2);
        let text = limited_ocr(&SLOT, Duration::from_millis(30), move || {
            wait.recv_timeout(limit).unwrap();
            Some("previous slide".into())
        })
        .await;
        assert_eq!(text, None);
        assert_eq!(SLOT.available_permits(), 0);
        assert_eq!(
            limited_ocr(&SLOT, limit, || Some("busy".into())).await,
            None
        );
        release.send(()).unwrap();
        drop(
            tokio::time::timeout(limit, SLOT.acquire())
                .await
                .unwrap()
                .unwrap(),
        );
        let next = limited_ocr(&SLOT, limit, || Some("current slide".into())).await;
        assert_eq!(next.as_deref(), Some("current slide"));
    }

    // Geometry only. Never log titles, URLs, participant names or pixels.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    #[ignore = "requires a live Meet presentation and local screen permissions"]
    async fn probe_meet_snapshot() {
        let view = discover().expect("one active share");
        assert_eq!(view.app, CallApp::Chrome);
        let windows = screen::windows_of_pid(view.pid).await.expect("window list");
        let target = view.bind(&windows).expect("unique visible Meet window");
        assert!(matches!(scan(view.app, view.pid), Ok(Some(ref after)) if after == &view));
        println!("verified window {} crop {:?}", target.id, view.crop);
    }

    fn tile(rect: [f64; 4]) -> active::Tile {
        active::Tile {
            name: String::new(),
            is_self: false,
            classes: Default::default(),
            area: rect[2] * rect[3],
            rect,
        }
    }

    #[test]
    fn recovers_a_slide_above_a_deep_gallery_with_a_side_tile() {
        let stage = [0.0, 0.0, 1500.0, 1000.0];
        let mut tiles: Vec<_> = (0..6)
            .flat_map(|column| {
                (0..3).map(move |row| {
                    tile([
                        250.0 * f64::from(column),
                        468.0 + 177.0 * f64::from(row),
                        244.0,
                        171.0,
                    ])
                })
            })
            .collect();
        tiles.push(tile([1240.0, 0.0, 185.0, 462.0]));
        let legacy = active::without_tiles(active::without_tile_strip(stage, &tiles), &tiles);
        assert!(active::tile_coverage(legacy, &tiles) >= 0.5);

        let ShareCrop::Recovered(region) = share_crop(stage, &tiles, None) else {
            panic!("should recover the visible presentation above the gallery");
        };
        assert_eq!(region, [0.0, 0.0, 1238.0, 466.0]);
        assert_eq!(active::tile_coverage(region, &tiles), 0.0);
    }

    #[test]
    fn does_not_capture_a_full_gallery_or_its_thin_edge_gaps() {
        let stage = [0.0, 0.0, 1200.0, 900.0];
        let tiles: Vec<_> = (0..4)
            .flat_map(|column| {
                (0..4).map(move |row| {
                    tile([
                        300.0 * f64::from(column),
                        225.0 * f64::from(row),
                        294.0,
                        219.0,
                    ])
                })
            })
            .collect();
        assert!(matches!(
            share_crop(stage, &tiles, None),
            ShareCrop::NoShare
        ));
        assert!(largest_clear_stage(stage, &tiles).is_none());
    }

    #[test]
    fn meet_bottom_gallery_ignores_controls_outside_the_stage() {
        let stage = [-1296., -1210., 1611., 1030.];
        let mut tiles: Vec<_> = (0..19)
            .map(|i| {
                tile([
                    -1296. + 162. * (i % 10) as f64,
                    -442. + 137. * (i / 10) as f64,
                    150.,
                    125.,
                ])
            })
            .collect();
        tiles.push(tile([206., -1260., 66., 36.]));
        tiles.push(tile([330., -1210., 1., 1030.]));
        let ShareCrop::Clear(crop) = share_crop(stage, &tiles, None) else {
            panic!("expected a clear slide")
        };
        assert_eq!(crop, [-1296., -1210., 1611., 766.]);
        assert_eq!(active::tile_coverage(crop, &tiles), 0.);
    }

    #[test]
    fn standard_presentation_crop_still_clears_the_bottom_row() {
        let stage = [0.0, 0.0, 1200.0, 900.0];
        let tiles: Vec<_> = (0..5)
            .map(|i| tile([240.0 * f64::from(i), 724.0, 234.0, 170.0]))
            .collect();
        let ShareCrop::Clear(region) = share_crop(stage, &tiles, None) else {
            panic!("the ordinary presentation crop should still work");
        };
        assert_eq!(region, [0.0, 0.0, 1200.0, 722.0]);
        assert_eq!(active::tile_coverage(region, &tiles), 0.0);
    }

    #[test]
    fn window_match_allows_small_differences() {
        let a = [-1520.0, -1384.0, 2797.0, 1360.0];
        assert!(same_window(a, [-1519.0, -1383.5, 2797.0, 1361.0]));
        assert!(!same_window(a, [-1520.0, -1384.0, 1200.0, 800.0]));
    }

    #[test]
    fn windows_are_matched_by_overlap_not_exact_frames() {
        let ax = [-1583.0, -1392.0, 2460.0, 1286.0];
        assert!(overlap_ratio([-1583.0, -1392.0, 2460.0, 1286.0], ax) > 0.99);
        assert!(overlap_ratio([-1580.0, -1388.0, 2455.0, 1280.0], ax) > 0.95);
        assert!(overlap_ratio([0.0, 0.0, 500.0, 500.0], ax) < 0.01);
    }

    #[test]
    fn stage_maps_into_the_picture_at_2x() {
        // Window at (-1520,-1384) 2797x1360 points, captured at 2x.
        let win = [-1520.0, -1384.0, 2797.0, 1360.0];
        let stage = [-1203.0, -1065.0, 1563.0, 814.0];
        let (x, y, w, h) = stage_in_pixels(win, stage, 5594, 2720);
        assert_eq!((x, y), (634, 638));
        assert_eq!((w, h), (3126, 1628));
    }

    #[test]
    fn stage_left_of_the_window_clamps_to_zero() {
        let (x, y, _, _) = stage_in_pixels(
            [100.0, 100.0, 800.0, 600.0],
            [50.0, 90.0, 100.0, 100.0],
            800,
            600,
        );
        assert_eq!((x, y), (0, 0));
    }
}
