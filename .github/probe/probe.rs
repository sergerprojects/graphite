// Test-only replacement entry. No UI, meeting database, capture device or user data.
use crate::{
    audio::{
        incremental_saver::IncrementalAudioSaver,
        recording_commands::{IS_RECORDING, IS_RECORDING_STOPPING},
        AudioChunk, RecordingDeviceType, RecordingState,
    },
    quit_update as q,
};
use std::{
    fs,
    io::Write,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering::SeqCst},
    time::Duration,
};
use tauri_plugin_updater::UpdaterExt;
pub(crate) static BLOCKS: AtomicUsize = AtomicUsize::new(0);
fn dir() -> PathBuf {
    PathBuf::from(std::env::var_os("GRAPHITE_PROBE_DIR").unwrap())
        .canonicalize()
        .unwrap()
}
pub(crate) fn mark(s: &str) {
    let mut f = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir().join("proof.log"))
        .unwrap();
    writeln!(f, "{s}").unwrap();
    f.sync_all().unwrap();
}
async fn blocked(app: &tauri::AppHandle, phase: &str) {
    let wanted = BLOCKS.load(SeqCst) + 1;
    app.exit(0);
    for _ in 0..200 {
        tokio::time::sleep(Duration::from_millis(25)).await;
        if BLOCKS.load(SeqCst) == wanted {
            mark(phase);
            return;
        }
    }
    panic!("missing exit event: {phase}");
}
fn tone(saver: &mut IncrementalAudioSaver, state: &RecordingState, index: u64) {
    assert!(state.is_recording() && !state.is_paused());
    let data = (0..48000)
        .map(|i| {
            0.2 * (std::f32::consts::TAU * (330. + 110. * index as f32) * i as f32 / 48000.).sin()
        })
        .collect();
    saver
        .add_chunk(AudioChunk {
            data,
            sample_rate: 48000,
            timestamp: index as f64,
            chunk_id: index,
            device_type: RecordingDeviceType::System,
            source_windows: vec![],
        })
        .unwrap();
}
async fn exercise(app: tauri::AppHandle) {
    let port: u16 = fs::read_to_string(dir().join("port.txt"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let url = format!("http://127.0.0.1:{port}/latest.json")
        .parse()
        .unwrap();
    let key = fs::read_to_string(dir().join("updater.pub")).unwrap();
    let update = app
        .updater_builder()
        .no_proxy()
        .pubkey(key.trim())
        .endpoints(vec![url])
        .unwrap()
        .build()
        .unwrap()
        .check()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(update.download_url.host_str(), Some("127.0.0.1"));
    assert_eq!(update.download_url.port(), Some(port));
    q::probe_stage(update, 1).await.unwrap();
    mark("staged");
    let startup = q::activity().unwrap();
    blocked(&app, "blocked-starting").await;
    let state = RecordingState::new();
    state.start_recording().unwrap();
    IS_RECORDING.store(true, SeqCst);
    drop(startup);
    let folder = dir().join("fictional");
    fs::create_dir(&folder).unwrap();
    fs::create_dir(folder.join(".checkpoints")).unwrap();
    let mut saver = IncrementalAudioSaver::new(folder.clone(), 48000).unwrap();
    tone(&mut saver, &state, 0);
    blocked(&app, "blocked-recording").await;
    if std::env::var("GRAPHITE_PROBE_HOLD").as_deref() == Ok("1") {
        let go = dir().join("continue.txt");
        tokio::time::timeout(Duration::from_secs(90), async {
            while !go.is_file() {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .expect("No continue.txt from installer test");
    }
    tone(&mut saver, &state, 1);
    state.pause_recording().unwrap();
    blocked(&app, "blocked-paused").await;
    assert!(state.is_paused());
    state.resume_recording().unwrap();
    tone(&mut saver, &state, 2);
    blocked(&app, "blocked-resumed").await;
    tone(&mut saver, &state, 3);
    IS_RECORDING_STOPPING.store(true, SeqCst);
    state.stop_recording();
    blocked(&app, "blocked-stopping").await;
    let audio = saver.finalize().await.unwrap();
    assert!(fs::metadata(&audio).unwrap().len() > 1024);
    fs::File::options()
        .write(true)
        .open(audio)
        .unwrap()
        .sync_all()
        .unwrap();
    q::saving();
    IS_RECORDING.store(false, SeqCst);
    IS_RECORDING_STOPPING.store(false, SeqCst);
    blocked(&app, "blocked-saving").await;
    let mut f = fs::File::create(folder.join("transcript.txt")).unwrap();
    writeln!(f, "Fictional call. Four tones delivered.").unwrap();
    f.sync_all().unwrap();
    drop(f);
    let summary = q::activity().unwrap();
    q::meeting_save_finished(true);
    blocked(&app, "blocked-summary").await;
    let mut f = fs::File::create(folder.join("summary.txt")).unwrap();
    writeln!(f, "Fictional call completed.").unwrap();
    f.sync_all().unwrap();
    drop(f);
    drop(summary);
    mark("saved");
    app.exit(0);
}
pub fn run() {
    assert!(!dir().join("proof.log").exists());
    std::panic::set_hook(Box::new(|e| {
        mark(&format!("panic {e}"));
        std::process::exit(1)
    }));
    mark("started");
    #[cfg(target_os = "macos")]
    assert!(std::env::current_exe()
        .unwrap()
        .canonicalize()
        .unwrap()
        .starts_with(dir().join("Applications")));
    let mut context = tauri::generate_context!();
    context.config_mut().app.windows.clear();
    context.config_mut().plugins.0.get_mut("updater").unwrap()
        ["dangerousInsecureTransportProtocol"] = serde_json::json!(true);
    tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| {
            tauri::async_runtime::spawn(exercise(app.handle().clone()));
            Ok(())
        })
        .build(context)
        .unwrap()
        .run(|app, event| {
            if let tauri::RunEvent::ExitRequested { api, code, .. } = event {
                if q::ordinary_quit(code) {
                    q::request(app, api)
                }
            }
        });
}
