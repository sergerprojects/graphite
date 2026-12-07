//! While a recording runs: notice when someone shares their screen in Google Meet
//! (Chrome), take a picture of the shared content whenever it changes, read its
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
pub fn stage_in_pixels(window: [f64; 4], stage: [f64; 4], pic_w: usize, pic_h: usize) -> (usize, usize, usize, usize) {
    let sx = pic_w as f64 / window[2].max(1.0);
    let sy = pic_h as f64 / window[3].max(1.0);
    let x = ((stage[0] - window[0]) * sx).max(0.0);
    let y = ((stage[1] - window[1]) * sy).max(0.0);
    (x as usize, y as usize, (stage[2] * sx) as usize, (stage[3] * sy) as usize)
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
    let mut blockers: Vec<_> = tiles.iter().filter_map(|tile| {
        let [x, y, w, h] = tile.rect;
        let rect = [
            (x - MARGIN).max(left), (y - MARGIN).max(top),
            (x + w + MARGIN).min(right), (y + h + MARGIN).min(bottom),
        ];
        (rect[0] < rect[2] && rect[1] < rect[3]).then_some(rect)
    }).collect();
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
    let strip_removed = active::without_tile_strip(stage, tiles);
    let region = trim_controls(active::without_tiles(strip_removed, tiles));
    let coverage = active::tile_coverage(region, tiles);
    if region[2] > 0.0 && region[3] > 0.0 && coverage < 0.2 {
        return ShareCrop::Clear(region);
    }

    // A share plus gallery can fool the strip heuristic. Look for a substantial
    // tile-free area in the original stage before treating it as just the call.
    if let Some(clear) = largest_clear_stage(stage, tiles).map(trim_controls) {
        if clear[3] >= 150.0 && clear[2] * clear[3] >= 0.35 * stage[2] * stage[3] {
            return ShareCrop::Recovered(clear);
        }
    }
    if coverage >= 0.5 { ShareCrop::NoShare } else { ShareCrop::TileOverlap }
}

pub fn start(app: AppHandle<Wry>) {
    // Apple objects are not Send, so everything lives on one dedicated thread.
    let _ = std::thread::Builder::new()
        .name("snapshots".into())
        .spawn(move || tauri::async_runtime::block_on(run(app)));
}

async fn run(app: AppHandle<Wry>) {
    let mut keeper = Keeper::new(KeepRules::default());
    let mut was_recording = false;
    let mut folder: Option<PathBuf> = None;
    let mut sharing = false;
    loop {
        tokio::time::sleep(if sharing { ACTIVE } else { IDLE }).await;
        let recording = crate::audio::recording_commands::is_recording().await;
        if !recording {
            was_recording = false;
            sharing = false;
            continue;
        }
        if !was_recording {
            was_recording = true;
            keeper = Keeper::new(KeepRules::default());
            folder = None;
            sharing = false;
        }
        if !super::snapshots_enabled(&app) {
            super::trace::note("snapshots", "off in Settings");
            continue;
        }
        if !perms::screen_granted() {
            super::trace::note("snapshots", "Screen Recording is not allowed for Graphite, so shared screens cannot be captured");
        } else if !perms::accessibility_granted() {
            super::trace::note("snapshots", "Accessibility is not allowed for Graphite");
        }
        if crate::audio::recording_commands::is_recording_paused().await
            || !perms::screen_granted()
            || !perms::accessibility_granted()
        {
            sharing = false;
            continue;
        }
        if folder.is_none() {
            folder = crate::audio::recording_commands::get_meeting_folder_path()
                .await
                .ok()
                .flatten()
                .map(PathBuf::from);
            if let Some(f) = &folder {
                keeper.set_kept(store::count(f));
            }
        }
        let Some(dir) = folder.clone() else { continue };
        match tick(&app, &dir, &mut keeper).await {
            Ok(active) => {
                sharing = active;
                super::trace::note("snapshots", if active { "someone is sharing; watching for changes" } else { "no screen share on screen" });
            }
            Err(e) => {
                log::debug!("snapshots: {e}");
                super::trace::note("snapshots", &format!("could not take a picture: {e}"));
                sharing = false;
            }
        }
    }
}

/// One look at Chrome. Returns whether someone is currently sharing.
async fn tick(app: &AppHandle<Wry>, dir: &Path, keeper: &mut Keeper) -> Result<bool, String> {
    let Some(pid) = ax::find_pid(CallApp::Chrome) else { return Ok(false) };
    let windows = ax::snapshot_windows(pid, true, &Limits::poll());
    let own_ok = super::own_shares_enabled(app);
    let found = windows.iter().find_map(|w| meet::detect(w).filter(|s| own_ok || !s.own).map(|s| (w, s)));
    let Some((win, share)) = found else {
        keeper.reset_picture();
        return Ok(false);
    };
    let wf = win.frame.ok_or("window has no frame")?;
    let sc_windows = screen::windows_of_pid(pid).await?;
    // The capture list's window that best matches the one the tree described.
    let target = sc_windows
        .iter()
        .filter(|s| s.on_screen && s.frame[2] > 300.0)
        .map(|s| (overlap_ratio(s.frame, wf) * (s.frame[2] * s.frame[3]).min(wf[2] * wf[3]) / (s.frame[2] * s.frame[3]).max(wf[2] * wf[3]), s))
        .filter(|(score, _)| *score > 0.8)
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, s)| s)
        .ok_or("window not found")?;
    let scale = (2560.0 / wf[2].max(1.0)).min(2.0);
    let pic = screen::capture_window(target.id, (wf[2] * scale) as usize, (wf[3] * scale) as usize).await?;
    // Meet's page is dark with the shared content as one big light block (plus its own
    // buttons around it). Take the whole page and keep that block, so a few points of
    // error in the page's reported positions cannot cut the content off. If the page has
    // no clear block (a dark share), fall back to the reported stage rectangle.
    // The strip of people's tiles beside or under the share moves constantly and is not
    // the shared content: cut it off before looking for the content.
    let tiles = meet::meet_page(win).map(active::meet_tiles).unwrap_or_default();
    let region = match share_crop(share.stage, &tiles, meet::controls_top(win)) {
        ShareCrop::Clear(region) => {
            super::trace::note("snapshot-crop", "standard crop clear");
            region
        }
        ShareCrop::Recovered(region) => {
            super::trace::note("snapshot-crop", "found tile-free presentation area");
            region
        }
        ShareCrop::NoShare => {
            super::trace::note("snapshot-crop", "no substantial area outside participant tiles");
            keeper.reset_picture();
            return Ok(false);
        }
        ShareCrop::TileOverlap => {
            super::trace::note("snapshot-crop", "participant tiles overlap presentation; skipped");
            return Ok(true);
        }
    };
    let (px, py, pw, ph) = stage_in_pixels(wf, region, pic.w, pic.h);
    let page_pic = pic.crop(px, py, pw, ph);
    let from_page = page_pic.as_ref().and_then(|p| {
        // Pixel bounds only fine-tune the reported area (a few points of slack). A dark slide
        // reads as "empty" to them, so a big cut is ignored rather than trusted.
        let block = match p.dense_bounds(40.0, 0.4) {
            Some((x, y, w, h)) if w * 100 >= p.w * 85 && h * 100 >= p.h * 85 => p.crop(x, y, w, h)?,
            _ => p.clone(),
        };
        // Whatever the layout, tiles beside or under the share are separated from it by black
        // gutters: keep the big piece.
        let (bx, by, bw, bh) = block.main_block();
        block.crop(bx, by, bw, bh)
    });
    let shared = match from_page {
        Some(f) => f,
        None => {
            let (x, y, w, h) = stage_in_pixels(wf, region, pic.w, pic.h);
            let Some(f) = pic.crop(x, y, w, h) else { return Ok(true) };
            f
        }
    };
    if shared.is_blank() {
        return Ok(true);
    }
    let t = clock::stream_now().unwrap_or(0.0);
    if keeper.offer(shared.ahash(), t) {
        let png = shared.to_png()?;
        let text = ocr_bytes(dir, &png);
        // The same slide cut a little differently reads the same: keep one.
        if let Some(t) = text.as_deref() {
            if keeper.text_is_repeat(t) {
                keeper.undo_keep();
                super::trace::note("snapshots", "same words as a picture already kept; skipped");
                return Ok(true);
            }
            keeper.remember_text(t);
        }
        let name = store::save(dir, &png, text.as_deref(), t, (shared.w, shared.h))?;
        // How this picture was cut, kept small and hidden, so a bad one can be explained.
        let diag = serde_json::json!({
            "window": wf, "stage": share.stage, "page": share.page, "region": region, "controls_top": meet::controls_top(win),
            "tiles": tiles.iter().map(|t| serde_json::json!({"name": t.name, "rect": t.rect})).collect::<Vec<_>>(),
            "picture_px": [pic.w, pic.h], "kept_px": [shared.w, shared.h], "presenter": share.presenter,
        });
        if let (Ok(j), Ok(p)) = (serde_json::to_vec_pretty(&diag), pic.scaled_to_width(1100).to_png()) {
            store::save_diag(dir, name.trim_end_matches(".png"), &j, &p);
        }
        super::trace::note("snapshots", &format!("saved {name}"));
        log::info!("snapshots: saved {name} ({} shared by {})", if share.own { "own screen" } else { "screen" }, share.presenter);
        let _ = app.emit("snapshot-added", name);
    }
    Ok(true)
}

/// Text in a PNG, via a short-lived file inside the meeting's screens folder.
fn ocr_bytes(dir: &Path, png: &[u8]) -> Option<String> {
    let screens = store::screens_dir(dir);
    std::fs::create_dir_all(&screens).ok()?;
    let tmp = screens.join(".ocr.png");
    std::fs::write(&tmp, png).ok()?;
    let text = screen::ocr_png(&tmp);
    let _ = std::fs::remove_file(&tmp);
    text
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let mut tiles: Vec<_> = (0..6).flat_map(|column| {
            (0..3).map(move |row| tile([250.0 * f64::from(column), 468.0 + 177.0 * f64::from(row), 244.0, 171.0]))
        }).collect();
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
        let tiles: Vec<_> = (0..4).flat_map(|column| {
            (0..4).map(move |row| tile([300.0 * f64::from(column), 225.0 * f64::from(row), 294.0, 219.0]))
        }).collect();
        assert!(matches!(share_crop(stage, &tiles, None), ShareCrop::NoShare));
        assert!(largest_clear_stage(stage, &tiles).is_none());
    }

    #[test]
    fn standard_presentation_crop_still_clears_the_bottom_row() {
        let stage = [0.0, 0.0, 1200.0, 900.0];
        let tiles: Vec<_> = (0..5).map(|i| tile([240.0 * f64::from(i), 724.0, 234.0, 170.0])).collect();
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
        let (x, y, _, _) = stage_in_pixels([100.0, 100.0, 800.0, 600.0], [50.0, 90.0, 100.0, 100.0], 800, 600);
        assert_eq!((x, y), (0, 0));
    }
}

/// Manual check against a live share (needs Screen Recording and Accessibility for the terminal):
/// `cargo test --lib live_snapshot_probe -- --ignored --nocapture`
#[cfg(test)]
mod live_probe {
    use super::*;

    #[test]
    #[ignore]
    fn live_snapshot_probe() {
        tauri::async_runtime::block_on(async {
            let pid = ax::find_pid(CallApp::Chrome).expect("chrome");
            let windows = ax::snapshot_windows(pid, true, &Limits::poll());
            let found = windows.iter().find_map(|w| meet::detect(w).map(|s| (w, s)));
            let Some((win, share)) = found else { println!("no share found"); return };
            let wf = win.frame.expect("frame");
            println!("window {wf:?} share {share:?}");
            let tiles = active::meet_tiles(win);
            for t in &tiles { println!("tile {:?} {:?}", t.name, t.rect); }
            println!("region {:?} controls_top {:?}", active::without_tile_strip(share.stage, &tiles), meet::controls_top(win));
            let sc = screen::windows_of_pid(pid).await.expect("sc windows");
            println!("sc windows: {:?}", sc.iter().map(|s| (s.id, s.frame, s.on_screen)).collect::<Vec<_>>());
            let target = sc.iter().find(|s| same_window(s.frame, wf));
            println!("target: {:?}", target.map(|t| t.id));
            let Some(target) = target else { return };
            let scale = (2560.0 / wf[2].max(1.0)).min(2.0);
            let pic = screen::capture_window(target.id, (wf[2] * scale) as usize, (wf[3] * scale) as usize).await;
            match pic {
                Err(e) => println!("capture failed: {e}"),
                Ok(pic) => {
                    println!("picture {}x{} blank={}", pic.w, pic.h, pic.is_blank());
                    let (px, py, pw, ph) = stage_in_pixels(wf, share.page, pic.w, pic.h);
                    let page = pic.crop(px, py, pw, ph);
                    let b = page.as_ref().and_then(|p| p.dense_bounds(40.0, 0.4));
                    println!("page crop {:?}, dense bounds {:?}", page.as_ref().map(|p| (p.w, p.h)), b);
                    if let Some(p) = page {
                        let out = std::env::temp_dir().join("graphite-probe-page.png");
                        std::fs::write(&out, p.to_png().unwrap()).unwrap();
                        println!("saved {}", out.display());
                    }
                }
            }
        });
    }
}
