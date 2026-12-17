//! Capture features driven by what the call app shows: participant names and
//! shared-screen snapshots. Everything stays on this Mac and each feature has
//! its own switch in Settings.

pub mod clock;
pub mod edit;
pub mod files;
pub mod frame;
pub mod keeper;
pub mod leave;
pub mod meet;
pub mod names;
pub mod screen;
pub mod snapshots;
pub mod speakers;
pub mod trace;
pub mod voices;
pub mod store;
pub mod perms;

use serde::Serialize;
use tauri::{AppHandle, Wry};
use tauri_plugin_store::StoreExt;

const NAMES_KEY: &str = "capture_names";
const SNAPSHOTS_KEY: &str = "capture_snapshots";
const SNAPSHOT_CLOUD_TEXT_KEY: &str = "capture_snapshot_cloud_text";
const OWN_SHARES_KEY: &str = "capture_own_shares";

fn store_bool(app: &AppHandle<impl tauri::Runtime>, key: &str, default: bool) -> bool {
    app.store(crate::calendar::ical::STORE_FILE)
        .ok()
        .and_then(|st| st.get(key))
        .and_then(|v| v.as_bool())
        .unwrap_or(default)
}

fn set_store_bool(app: &AppHandle<Wry>, key: &str, value: bool) -> Result<(), String> {
    let store = app
        .store(crate::calendar::ical::STORE_FILE)
        .map_err(|e| format!("Failed to access store: {e}"))?;
    store.set(key, serde_json::json!(value));
    store.save().map_err(|e| format!("Failed to save store: {e}"))
}

/// Names from the call app: on by default (needs Accessibility to do anything).
pub fn names_enabled(app: &AppHandle<Wry>) -> bool {
    store_bool(app, NAMES_KEY, true)
}

/// Snapshots store other people's shared content: off until switched on.
pub fn snapshots_enabled(app: &AppHandle<Wry>) -> bool {
    store_bool(app, SNAPSHOTS_KEY, false)
}

/// Also capture the screen you share yourself (for trying snapshots alone).
pub fn own_shares_enabled(app: &AppHandle<Wry>) -> bool {
    store_bool(app, OWN_SHARES_KEY, false)
}

#[derive(Serialize)]
pub struct CaptureStatus {
    pub snapshot_cloud_text: bool,
    pub own_shares: bool,
    pub accessibility: bool,
    pub screen_recording: bool,
    pub names: bool,
    pub snapshots: bool,
}

#[tauri::command]
pub async fn capture_status(app: AppHandle<Wry>) -> CaptureStatus {
    CaptureStatus {
        snapshot_cloud_text: snapshot_ai_allowed(&app, false),
        own_shares: own_shares_enabled(&app),
        accessibility: perms::accessibility_granted(),
        screen_recording: perms::screen_granted(),
        names: names_enabled(&app),
        snapshots: snapshots_enabled(&app),
    }
}

/// Shows the macOS prompt (first time) and returns whether access is granted.
#[tauri::command]
pub async fn capture_request_accessibility() -> bool {
    perms::request_accessibility()
}

#[tauri::command]
pub async fn capture_request_screen() -> bool {
    perms::request_screen()
}

#[tauri::command]
pub async fn set_capture_names(app: AppHandle<Wry>, enabled: bool) -> Result<(), String> {
    set_store_bool(&app, NAMES_KEY, enabled)
}

#[tauri::command]
pub async fn set_capture_snapshots(app: AppHandle<Wry>, enabled: bool) -> Result<(), String> {
    set_store_bool(&app, SNAPSHOTS_KEY, enabled)
}

/// Reading a screen share does not grant permission to send its text to a provider.
/// Recheck the preference on each request. A missing or unreadable store fails closed.
pub fn snapshot_ai_allowed(app: &AppHandle<impl tauri::Runtime>, local: bool) -> bool {
    local || store_bool(app, SNAPSHOT_CLOUD_TEXT_KEY, false)
}

#[tauri::command]
pub async fn set_capture_snapshot_cloud_text(app: AppHandle<Wry>, enabled: bool) -> Result<(), String> {
    set_store_bool(&app, SNAPSHOT_CLOUD_TEXT_KEY, enabled)
}

pub mod active;
pub mod ax;

/// Both automatic and manual captures must pass the same recording,
/// permission, share and crop checks. The UI cannot select a window.
#[tauri::command]
pub async fn capture_snapshot_now(app: AppHandle<Wry>) -> Result<String, String> {
    snapshots::manual(app).await
}

#[tauri::command]
pub fn get_snapshot_status() -> String {
    if cfg!(target_os = "macos") { snapshots::status() } else { "off".into() }
}

/// Self-test for speaker names: watch the call app for a few seconds and report the
/// people it lists and who it marked as speaking.
#[cfg(target_os = "macos")]
#[tauri::command]
pub async fn capture_speakers_test() -> Result<String, String> {
    if !perms::accessibility_granted() {
        return Err("Accessibility is not allowed yet (Settings, Capture).".into());
    }
    tauri::async_runtime::spawn_blocking(|| {
        let mut observer = names::SpeakerObserver::default();
        let mut heard: Vec<String> = Vec::new();
        let mut seen_call = false;
        for _ in 0..8 {
            if let Some((who, _)) = names::read_speaking(&mut observer) {
                seen_call = true;
                for n in who {
                    if !heard.contains(&n) {
                        heard.push(n);
                    }
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(600));
        }
        if !seen_call {
            return Err("No call found. Open your Google Meet, Zoom, Teams or Slack Desktop Huddle window and try again.".to_string());
        }
        Ok(if heard.is_empty() {
            "Found the call, but nobody was marked as speaking in those 5 seconds. Talk, or ask someone to, and try again.".to_string()
        } else {
            format!("Speaking now: {}", heard.join(", "))
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(not(target_os = "macos"))]
#[tauri::command]
pub async fn capture_speakers_test() -> Result<String, String> {
    Err("only on macOS".into())
}

/// People the call app lists on screen right now.
#[tauri::command]
pub async fn capture_live_roster() -> Vec<String> {
    names::live_roster()
}

/// Delete the voices Graphite remembered from earlier meetings (saved only on this Mac).
#[tauri::command]
pub async fn forget_saved_voices() -> Result<(), String> {
    let path = dirs::home_dir().ok_or("no home folder")?.join(".graphite").join("voices.json");
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

#[tauri::command]
pub async fn set_capture_own_shares(app: AppHandle<Wry>, enabled: bool) -> Result<(), String> {
    set_store_bool(&app, OWN_SHARES_KEY, enabled)
}

#[cfg(all(test, target_os = "macos"))]
mod snapshot_replay;
