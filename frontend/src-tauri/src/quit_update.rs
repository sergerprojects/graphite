//! An ordinary quit may consume one already verified package. No network on quit.
//! The same lock admits recording starts, native summaries and installation.
use std::sync::Mutex;
use tauri::Manager;
use tauri_plugin_updater::Update;

struct Package {
    rid: u32,
    update: Update,
    bytes: Vec<u8>,
}

#[derive(Default)]
struct Gate {
    jobs: usize,
    saving: bool,
    incomplete: bool,
    installing: bool,
    exiting: bool,
    ready: Option<Package>,
}
static GATE: Mutex<Gate> = Mutex::new(Gate {
    jobs: 0,
    saving: false,
    incomplete: false,
    installing: false,
    exiting: false,
    ready: None,
});

#[derive(Debug, PartialEq)]
enum Decision {
    Busy,
    Wait,
    Exit,
    Install,
}

impl Gate {
    fn decide(&mut self, recording: bool, ready: bool) -> Decision {
        if self.exiting {
            return Decision::Exit;
        }
        if self.busy(recording) {
            return Decision::Busy;
        }
        if self.installing {
            return Decision::Wait;
        }
        if self.incomplete || !ready {
            self.exiting = true;
            return Decision::Exit;
        }
        self.installing = true;
        Decision::Install
    }

    fn finish_save(&mut self, complete: bool) {
        if self.saving {
            self.incomplete |= !complete;
        }
        self.saving = false;
    }

    fn enter(&mut self) -> Result<(), String> {
        if self.installing || self.exiting {
            return Err("Graphite is closing or installing an update.".into());
        }
        self.jobs += 1;
        Ok(())
    }

    fn busy(&self, recording: bool) -> bool {
        recording || self.saving || self.jobs != 0
    }

    fn claim(&mut self, recording: bool) -> bool {
        if self.busy(recording) || self.installing || self.exiting {
            return false;
        }
        self.installing = true;
        true
    }
}

pub struct Activity;
pub fn activity() -> Result<Activity, String> {
    GATE.lock().unwrap().enter()?;
    Ok(Activity)
}
impl Drop for Activity {
    fn drop(&mut self) {
        GATE.lock().unwrap().jobs -= 1;
    }
}

pub fn saving() {
    GATE.lock().unwrap().saving = true;
}

#[tauri::command]
pub fn meeting_save_finished(complete: bool) {
    GATE.lock().unwrap().finish_save(complete);
}

#[tauri::command]
pub async fn stage_quit_update(webview: tauri::Webview, rid: u32) -> Result<(), String> {
    if webview.label() != "main" {
        return Err("Main window required".into());
    }
    let mut update = webview
        .resources_table()
        .get::<Update>(rid)
        .map_err(|e| e.to_string())?
        .as_ref()
        .clone();
    update.timeout = Some(std::time::Duration::from_secs(300));
    // Tauri checks the installed public key before returning any bytes.
    let bytes = update
        .download(|_, _| {}, || {})
        .await
        .map_err(|e| e.to_string())?;
    let mut gate = GATE.lock().unwrap();
    if !gate.installing && !gate.exiting {
        gate.ready = Some(Package { rid, update, bytes });
    }
    Ok(())
}

#[tauri::command]
pub fn discard_quit_update(rid: u32) {
    let mut gate = GATE.lock().unwrap();
    if gate.ready.as_ref().is_some_and(|p| p.rid == rid) {
        gate.ready = None;
    }
}

fn recording() -> bool {
    crate::audio::recording_commands::capture_busy()
}

// Manual installation keeps the existing restart UX but takes the same lock.
#[tauri::command]
pub async fn install_staged_update(rid: u32) -> Result<(), String> {
    let package = {
        let mut gate = GATE.lock().unwrap();
        if !gate.ready.as_ref().is_some_and(|p| p.rid == rid) {
            return Err("No matching download".into());
        }
        if !gate.claim(recording()) {
            return Err("Meeting still active".into());
        }
        gate.ready.take().unwrap()
    };
    let result = package
        .update
        .install(package.bytes)
        .map_err(|e| e.to_string());
    if result.is_err() {
        GATE.lock().unwrap().installing = false;
    }
    result
}

#[tauri::command]
pub fn guard_update_restart() -> Result<(), String> {
    if GATE.lock().unwrap().claim(recording()) {
        Ok(())
    } else {
        Err("Meeting still active".into())
    }
}

#[tauri::command]
pub fn release_install_guard() {
    GATE.lock().unwrap().installing = false;
}

#[cfg(any(windows, test))]
const WINDOWS_QUIT_ARGS: &[&str] = &["/S", "/UPDATE"];

#[cfg(windows)]
fn install_on_quit(package: Package) -> Result<(), String> {
    // Tauri 2.10 injects /R even in Quiet mode. Graphite distributes a signed
    // NSIS exe, so launch that verified installer without the restart flag.
    use std::io::Write;
    if !package.update.download_url.path().ends_with("-setup.exe")
        || !package.bytes.starts_with(b"MZ")
    {
        return Err("Expected NSIS installer".into());
    }
    let mut file = tempfile::Builder::new()
        .prefix("Graphite-")
        .suffix(".exe")
        .tempfile()
        .map_err(|e| e.to_string())?;
    file.write_all(&package.bytes).map_err(|e| e.to_string())?;
    let path = file.into_temp_path();
    std::process::Command::new(&path)
        .args(WINDOWS_QUIT_ARGS)
        .spawn()
        .map_err(|e| e.to_string())?;
    // The installer needs to stay on disk until it finishes.
    let _ = path.keep();
    Ok(())
}

#[cfg(any(target_os = "macos", test))]
fn mac_app_parent<'a>(
    exe: &'a std::path::Path,
    home: Option<&std::path::Path>,
) -> Option<&'a std::path::Path> {
    let bundle = exe.ancestors().nth(3)?;
    if bundle.extension()?.to_str()? != "app" || !exe.starts_with(bundle.join("Contents/MacOS")) {
        return None;
    }
    let parent = bundle.parent()?;
    (parent == std::path::Path::new("/Applications")
        || home.is_some_and(|h| parent == h.join("Applications")))
    .then_some(parent)
}

#[cfg(not(windows))]
fn install_on_quit(package: Package) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        // Avoid the updater's elevation prompt for read-only installations.
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
        let parent = mac_app_parent(&exe, home.as_deref())
            .ok_or("Install Graphite in Applications first")?;
        let _probe = tempfile::tempdir_in(parent).map_err(|e| e.to_string())?;
    }
    package
        .update
        .install(package.bytes)
        .map_err(|e| e.to_string())
}

// Tray uses app.exit(0); native Cmd-Q has no code. Keep Tauri's explicit
// restart code and failure exits out of the automatic installation path.
pub fn ordinary_quit(code: Option<i32>) -> bool {
    matches!(code, None | Some(0))
}

fn finish_install(result: Result<(), String>, gate: &Mutex<Gate>) {
    if result.is_err() {
        log::warn!("Could not apply the signed update on quit. Retry on next launch.");
    }
    gate.lock().unwrap().exiting = true;
}

pub fn request(app: &tauri::AppHandle, api: tauri::ExitRequestApi) {
    let mut gate = GATE.lock().unwrap();
    let ready = gate.ready.is_some();
    match gate.decide(recording(), ready) {
        Decision::Exit => return,
        Decision::Busy => {
            api.prevent_exit();
            drop(gate);
            crate::tray::focus_main_window(app);
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.eval("window.dispatchEvent(new Event('quit-meeting-busy'))");
            }
            return;
        }
        Decision::Wait => {
            api.prevent_exit();
            return;
        }
        Decision::Install => api.prevent_exit(),
    }
    let package = gate.ready.take().expect("staged under gate lock");
    drop(gate);
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        finish_install(install_on_quit(package), &GATE);
        app.exit(0);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recording_start_save_and_background_summary_exclude_install() {
        let mut gate = Gate::default();
        gate.enter().unwrap();
        assert!(!gate.claim(false));
        gate.jobs -= 1;
        assert!(!gate.claim(true));
        gate.saving = true;
        assert!(!gate.claim(false));
        gate.enter().unwrap();
        gate.saving = false;
        assert!(!gate.claim(false));
        gate.jobs -= 1;
        assert!(gate.claim(false));
        assert!(!gate.claim(false));
        assert!(gate.enter().is_err());
        gate.installing = false;
        gate.exiting = true;
        assert!(gate.enter().is_err());
    }
    #[test]
    fn quit_only_consumes_an_idle_complete_download_once() {
        let mut gate = Gate::default();
        assert_eq!(gate.decide(true, true), Decision::Busy);
        gate.saving = true;
        assert_eq!(gate.decide(false, true), Decision::Busy);
        gate.saving = false;
        gate.enter().unwrap();
        assert_eq!(gate.decide(false, true), Decision::Busy);
        gate.jobs -= 1;
        assert_eq!(gate.decide(false, true), Decision::Install);
        assert_eq!(gate.decide(false, true), Decision::Wait);
        assert!(gate.enter().is_err());
        gate.exiting = true;
        assert_eq!(gate.decide(false, false), Decision::Exit);
        let mut incomplete = Gate {
            incomplete: true,
            ..Gate::default()
        };
        assert_eq!(incomplete.decide(false, true), Decision::Exit);
        let mut empty = Gate::default();
        assert_eq!(empty.decide(false, false), Decision::Exit);
        assert!(empty.enter().is_err());
    }
    #[test]
    fn explicit_quit_and_failed_install_exit_without_retry_or_relaunch() {
        assert!(ordinary_quit(None));
        assert!(ordinary_quit(Some(0)));
        assert!(!ordinary_quit(Some(tauri::RESTART_EXIT_CODE)));
        assert!(!ordinary_quit(Some(1)));
        let gate = Mutex::new(Gate::default());
        assert_eq!(gate.lock().unwrap().decide(false, true), Decision::Install);
        finish_install(Err("fictional failure".into()), &gate);
        assert_eq!(gate.lock().unwrap().decide(false, true), Decision::Exit);
        let mut save = Gate {
            saving: true,
            ..Gate::default()
        };
        save.finish_save(false);
        assert_eq!(save.decide(false, true), Decision::Exit);
        let mut ok = Gate {
            saving: true,
            ..Gate::default()
        };
        ok.finish_save(true);
        assert_eq!(ok.decide(false, true), Decision::Install);
    }
    #[test]
    fn mac_only_updates_installed_applications() {
        use std::path::Path;
        for (base, ok) in [
            ("/Applications", true),
            ("/Users/demo/Applications", true),
            ("/Volumes/Graphite", false),
            ("/Users/demo/Downloads", false),
            ("/private/tmp/AppTranslocation/test/d", false),
        ] {
            let exe = Path::new(base).join("Graphite.app/Contents/MacOS/graphite");
            assert_eq!(
                mac_app_parent(&exe, Some(Path::new("/Users/demo"))).is_some(),
                ok
            );
        }
        assert!(mac_app_parent(Path::new("/tmp/target/debug/graphite"), None).is_none());
    }
    #[test]
    fn windows_quit_does_not_request_relaunch() {
        assert_eq!(WINDOWS_QUIT_ARGS, ["/S", "/UPDATE"]);
    }
}
