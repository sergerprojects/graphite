//! Screen pictures and text recognition (macOS).
//!
//! - list a process's windows and capture one as a `Frame` (ScreenCaptureKit, needs
//!   Screen Recording permission),
//! - read the text out of a cropped frame (Apple Vision, on-device).

use super::frame::Frame;

#[derive(Debug, Clone)]
pub struct WindowInfo {
    pub id: u32,
    pub title: String,
    pub pid: i32,
    /// x, y, width, height in screen points.
    pub frame: [f64; 4],
    pub on_screen: bool,
}

#[cfg(target_os = "macos")]
pub async fn windows_of_pid(pid: i32) -> Result<Vec<WindowInfo>, String> {
    use cidre::sc;
    let content = sc::ShareableContent::current()
        .await
        .map_err(|e| format!("{e:?}"))?;
    let mut out = Vec::new();
    for w in content.windows().iter() {
        let Some(app) = w.owning_app() else { continue };
        if app.process_id() != pid {
            continue;
        }
        let f = w.frame();
        out.push(WindowInfo {
            id: w.id(),
            title: w.title().map(|t| t.to_string()).unwrap_or_default(),
            pid,
            frame: [f.origin.x, f.origin.y, f.size.width, f.size.height],
            on_screen: w.is_on_screen(),
        });
    }
    Ok(out)
}

/// Picture of one window at its pixel size. The window must be on screen.
#[cfg(target_os = "macos")]
pub async fn capture_verified(target: &WindowInfo) -> Result<Frame, String> {
    use cidre::{cv, sc};
    let content = sc::ShareableContent::current()
        .await
        .map_err(|e| format!("{e:?}"))?;
    let window = content
        .windows()
        .iter()
        .find(|w| {
            let f = w.frame();
            w.id() == target.id
                && w.is_on_screen()
                && w.owning_app()
                    .is_some_and(|app| app.process_id() == target.pid)
                && w.title().map(|t| t.to_string()).unwrap_or_default() == target.title
                && [f.origin.x, f.origin.y, f.size.width, f.size.height] == target.frame
        })
        .ok_or_else(|| "window is gone".to_string())?
        .retained();
    let filter = sc::ContentFilter::with_desktop_independent_window(&window);
    // The window's real pixel size: its size in points times the display's scale (1 on a plain
    // monitor, 2 on a Retina one). Asking for more does not enlarge it, it pads the picture with
    // black, and then every position worked out from the picture's size is off.
    let (mut w, mut h) = (target.frame[2] as usize, target.frame[3] as usize);
    let info = sc::ShareableContent::info_for_filter(&filter);
    let (scale, rect) = (info.point_pixel_scale() as f64, info.content_rect());
    if scale > 0.0 && rect.size.width > 0.0 && rect.size.height > 0.0 {
        w = (rect.size.width * scale).round() as usize;
        h = (rect.size.height * scale).round() as usize;
    }
    let mut cfg = sc::StreamCfg::new();
    cfg.set_width(w);
    cfg.set_height(h);
    cfg.set_scales_to_fit(true);
    cfg.set_pixel_format(cv::PixelFormat::_32_BGRA);
    cfg.set_shows_cursor(false);
    let buf = sc::ScreenshotManager::capture_sample_buf(&filter, &cfg)
        .await
        .map_err(|e| format!("{e:?}"))?;
    let image = buf.image_buf().ok_or("no image in capture")?;
    // SAFETY: the sample buffer of a screenshot holds a pixel buffer.
    let pixels: &cv::PixelBuf = unsafe { &*(image as *const cv::ImageBuf as *const cv::PixelBuf) };
    pixel_buf_to_frame(pixels)
}

#[cfg(target_os = "macos")]
#[link(name = "CoreVideo", kind = "framework")]
extern "C" {
    fn CVPixelBufferLockBaseAddress(pb: *const std::ffi::c_void, flags: u64) -> i32;
    fn CVPixelBufferUnlockBaseAddress(pb: *const std::ffi::c_void, flags: u64) -> i32;
    fn CVPixelBufferGetBaseAddress(pb: *const std::ffi::c_void) -> *const u8;
    fn CVPixelBufferGetBytesPerRow(pb: *const std::ffi::c_void) -> usize;
}

#[cfg(target_os = "macos")]
fn pixel_buf_to_frame(pb: &cidre::cv::PixelBuf) -> Result<Frame, String> {
    use std::ffi::c_void;
    const READ_ONLY: u64 = 1;
    let (w, h) = (pb.width(), pb.height());
    let raw = pb as *const cidre::cv::PixelBuf as *const c_void;
    // SAFETY: `raw` is a live CVPixelBuffer; the base address is only read between
    // lock and unlock, and every row read stays inside `bytes_per_row * h`.
    unsafe {
        if CVPixelBufferLockBaseAddress(raw, READ_ONLY) != 0 {
            return Err("could not lock the capture".into());
        }
        let stride = CVPixelBufferGetBytesPerRow(raw);
        let base = CVPixelBufferGetBaseAddress(raw);
        let result = if base.is_null() || stride < w * 4 {
            Err("unexpected pixel layout".to_string())
        } else {
            let mut data = Vec::with_capacity(w * h * 4);
            for row in 0..h {
                data.extend_from_slice(std::slice::from_raw_parts(base.add(row * stride), w * 4));
            }
            Frame::new(w, h, data).ok_or_else(|| "empty capture".to_string())
        };
        CVPixelBufferUnlockBaseAddress(raw, READ_ONLY);
        result
    }
}

/// Vision receives only the verified presentation crop, never a temporary file.
#[cfg(target_os = "macos")]
pub fn ocr_frame(frame: &Frame) -> Option<String> {
    use cidre::{cv, ns, vn};
    let pb = cv::PixelBuf::new(frame.w, frame.h, cv::PixelFormat::_32_BGRA, None).ok()?;
    let raw = &*pb as *const cv::PixelBuf as *const std::ffi::c_void;
    let width = frame.w.checked_mul(4)?;
    if frame.bgra.len() != width.checked_mul(frame.h)? {
        return None;
    }
    // SAFETY: a newly allocated, uniquely held BGRA pixel buffer is write
    // locked until every row has been copied within its checked stride.
    unsafe {
        if CVPixelBufferLockBaseAddress(raw, 0) != 0 {
            return None;
        }
        let stride = CVPixelBufferGetBytesPerRow(raw);
        let dst = CVPixelBufferGetBaseAddress(raw).cast_mut();
        if dst.is_null() || stride < width {
            CVPixelBufferUnlockBaseAddress(raw, 0);
            return None;
        }
        for (i, row) in frame.bgra.chunks_exact(width).enumerate() {
            std::ptr::copy_nonoverlapping(row.as_ptr(), dst.add(i * stride), width);
        }
        if CVPixelBufferUnlockBaseAddress(raw, 0) != 0 {
            return None;
        }
    }
    let handler = vn::ImageRequestHandler::with_cv_pixel_buf(&pb, None)?;
    let mut req = vn::RecognizeTextRequest::new();
    req.set_recognition_level(vn::RequestTextRecognitionLevel::Accurate);
    req.set_uses_lang_correction(true);
    let base: &vn::Request = &req;
    let reqs = ns::Array::from_slice(&[base]);
    handler.perform(&reqs).ok()?;
    let results = req.results()?;
    let lines: Vec<String> = results
        .iter()
        .filter_map(|obs| {
            let cands = obs.top_candidates(1);
            cands.iter().next().map(|c| c.string().to_string())
        })
        .collect();
    let text = lines.join("\n");
    (!text.trim().is_empty()).then_some(text)
}

#[cfg(not(target_os = "macos"))]
pub async fn windows_of_pid(_pid: i32) -> Result<Vec<WindowInfo>, String> {
    Err("only on macOS".into())
}
#[cfg(not(target_os = "macos"))]
pub async fn capture_verified(_target: &WindowInfo) -> Result<Frame, String> {
    Err("only on macOS".into())
}
#[cfg(not(target_os = "macos"))]
pub fn ocr_frame(_frame: &Frame) -> Option<String> {
    None
}
