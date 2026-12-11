//! A small log of what the call-watching parts are doing, so "why did it not name anyone?"
//! has an answer. One line per change (repeats are dropped), kept under ~200 KB, in
//! `~/Library/Logs/Graphite/capture.log`. No meeting content: only states and counts.

use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

static LAST: Mutex<Option<std::collections::HashMap<String, String>>> = Mutex::new(None);
const MAX_BYTES: u64 = 200_000;

/// Fixed labels only. Never write meeting titles, URLs, transcript text or error payloads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopTrigger {
    Manual,
    Tray,
    Indicator,
    MeetEnded,
    MeetTabClosed,
    MeetTabNavigated,
    MicReleased,
    CalendarEnded,
    CalendarQuiet,
    CalendarSwitch,
    Silence,
    Sleep,
}

impl StopTrigger {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Tray => "tray",
            Self::Indicator => "indicator",
            Self::MeetEnded => "meet_end_page",
            Self::MeetTabClosed => "meet_tab_closed",
            Self::MeetTabNavigated => "meet_tab_navigated",
            Self::MicReleased => "mic_released_and_quiet",
            Self::CalendarEnded => "calendar_end_and_quiet",
            Self::CalendarQuiet => "calendar_end_grace_and_quiet",
            Self::CalendarSwitch => "calendar_switch",
            Self::Silence => "silence_limit",
            Self::Sleep => "sleep_detected",
        }
    }
}

pub fn path() -> Option<PathBuf> {
    Some(crate::platform::log_dir()?.join("capture.log"))
}

/// Record `state` for `who` (e.g. who = "names", state = "Accessibility not allowed"),
/// only when it differs from the last thing `who` said.
pub fn note(who: &str, state: &str) {
    let mut guard = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let last = guard.get_or_insert_with(Default::default);
    if last.get(who).map(String::as_str) == Some(state) {
        return;
    }
    last.insert(who.to_string(), state.to_string());
    write(who, state);
}

/// Do not deduplicate stop events: two successive meetings can end the same way.
pub fn stop(trigger: StopTrigger, outcome: &'static str) {
    let _guard = LAST.lock().unwrap_or_else(|e| e.into_inner());
    write(
        "stop",
        &format!("reason={} result={outcome}", trigger.as_str()),
    );
}

/// An automatic reconnect transition. Callers provide fixed labels only.
pub(crate) fn reconnect(stage: &'static str) {
    let _guard = LAST.lock().unwrap_or_else(|e| e.into_inner());
    write("reconnect", stage);
}

fn write(who: &str, state: &str) {
    let Some(p) = path() else { return };
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if std::fs::metadata(&p)
        .map(|m| m.len() > MAX_BYTES)
        .unwrap_or(false)
    {
        let _ = std::fs::rename(&p, p.with_extension("old"));
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&p)
    {
        let _ = writeln!(
            f,
            "{} [{}] {}",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S %z"),
            who,
            state
        );
    }
}

/// The last `n` lines, for the diagnostics report.
pub fn tail(n: usize) -> String {
    let Some(p) = path() else {
        return String::new();
    };
    let text = std::fs::read_to_string(p).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}
