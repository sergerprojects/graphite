//! While a recording runs: watch who the call app marks as speaking (Google Meet in
//! Chrome) and keep a timeline in `active_speakers.json` next to the recording. When
//! the meeting is saved, `apply` writes those names onto the transcript lines that
//! still have placeholder labels or a tightly bracketed gap.

use super::ax::{self, CallApp, Limits};
use super::speakers::{assign, collapse, is_placeholder, name_for, self_names, voice_names, Line, Sample, Span};
use super::{active, clock, meet, perms, voices};
use sqlx::{Row, SqlitePool};
use std::path::{Path, PathBuf};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Wry};

const FAST: Duration = Duration::from_millis(500);
const IDLE: Duration = Duration::from_secs(3);
const WRITE_EVERY: Duration = Duration::from_secs(10);

pub const FILE: &str = "active_speakers.json";

// ---------------------------------------------------------------------------
// Live names: while the meeting runs, a voice ("Speaker 2") that keeps lining up with
// one name in the call app gets that name straight away.
// ---------------------------------------------------------------------------

const HISTORY_SECONDS: f64 = 90.0;
const MIN_OBS: u32 = 2;
const MIN_SHARE: f64 = 0.8;
const LINE_COVERAGE: f64 = 0.65;

#[derive(Default)]
struct Live {
    webinar: VecDeque<(f64, String)>,
    history: VecDeque<Sample>,
    pair: MeetPair,
    per_voice: HashMap<String, HashMap<String, u32>>,
    /// Everyone the call app lists, as it last said.
    roster: Vec<String>,
    observed_labels: HashSet<String>,
    self_labels: HashSet<String>,
    attendees: Vec<crate::calendar::CalendarAttendee>,
    announced: HashMap<String, String>,
}

static LIVE: Mutex<Option<Live>> = Mutex::new(None);

fn with_live<R>(f: impl FnOnce(&mut Live) -> R) -> R {
    let mut g = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Live::default))
}

/// Names the call app lists right now (for the "Who's who" choices).
pub fn live_roster() -> Vec<String> {
    with_live(|l| {
        let mut names: Vec<_> = l.roster.iter().filter_map(|name| remote_name(l, name)).collect();
        names.sort();
        names.dedup();
        names
    })
}

pub(super) fn live_reset() {
    *LIVE.lock().unwrap_or_else(|e| e.into_inner()) = Some(Live::default());
}

fn identity_key(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

pub(crate) fn matches_attendee(label: &str, attendee: &crate::calendar::CalendarAttendee) -> bool {
    if label.contains('@') {
        return label.eq_ignore_ascii_case(&attendee.email);
    }
    let key = identity_key(label);
    !key.is_empty() && (key == identity_key(&attendee.name)
        || attendee.email.split_once('@').is_some_and(|(handle, _)| key == identity_key(handle)))
}

/// A structured handle can stand for a uniquely observed full display name.
/// Require the entire name, never guess from initials, first names, or edit distance.
fn roster_display_name<'a>(label: &str, roster: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let label = label.trim();
    // A full address has its own identity. Only a calendar match can merge it.
    if !label.chars().all(|c| c.is_alphanumeric() || matches!(c, '.' | '_' | '-'))
        || !(label.contains('.') || label.contains('_'))
    {
        return None;
    }
    let key = identity_key(label);
    let mut matches = roster.into_iter().filter(|name| {
        name.split_whitespace().count() >= 2 && identity_key(name) == key
    });
    let display = matches.next()?;
    matches.all(|other| other == display).then_some(display)
}

/// Match only unique calendar aliases. Explicit self markers and the calendar owner cannot
/// supply a remote name, even before the mic has produced a single line.
fn remote_name(live: &Live, label: &str) -> Option<String> {
    let label = label.trim();
    if label.is_empty() || label.eq_ignore_ascii_case("You")
        || label.to_ascii_lowercase().ends_with(" (me)")
        || label.to_ascii_lowercase().ends_with(" (you)")
        || live.self_labels.contains(&identity_key(label))
    {
        return None;
    }
    let mut matches = live.attendees.iter().filter(|a| matches_attendee(label, a));
    match matches.next() {
        Some(a) if a.is_self || matches.next().is_some() => None,
        Some(a) if !a.name.trim().is_empty() => {
            let name = a.name.trim();
            let display = roster_display_name(name, live.observed_labels.iter().map(String::as_str)).unwrap_or(name);
            (!live.self_labels.contains(&identity_key(display))
                && !live.attendees.iter().any(|owner| owner.is_self && matches_attendee(display, owner)))
                .then(|| display.to_string())
        },
        Some(_) => Some(label.to_string()),
        None => {
            let name = roster_display_name(label, live.observed_labels.iter().map(String::as_str)).unwrap_or(label);
            (!live.self_labels.contains(&identity_key(name))
                && !live.attendees.iter().any(|a| a.is_self && matches_attendee(name, a)))
                .then(|| name.to_string())
        }
    }
}

// Separate from the active-speaker timeline. A roster is evidence of presence,
// never evidence of speech, and must not train a voice or populate the sidecar.
#[derive(Default)]
struct MeetPair {
    people: Vec<String>,
    samples: VecDeque<Sample>,
    explicit_self: Option<String>,
    mic: HashMap<String, (usize, f64)>,
    mic_until: f64,
    group: bool,
}

impl MeetPair {
    fn observe(&mut self, t: f64, speaking: &[String], own: &[String], roster: &[String], meet: bool) {
        self.group |= meet && roster.len() > 2;
        if !meet || self.group || roster.len() != 2 || own.len() > 1
            || roster.iter().any(|n| identity_key(n).is_empty() || is_placeholder(n))
            || identity_key(&roster[0]) == identity_key(&roster[1])
        {
            self.samples.clear();
            return;
        }
        let mut people = roster.to_vec();
        people.sort();
        // A rotating two-tile layout can hide a larger call. A third
        // distinct participant invalidates this shortcut for the session.
        if !self.people.is_empty() && self.people != people {
            self.group = true;
            self.samples.clear();
            return;
        }
        if self.people.is_empty() || self.samples.back().is_some_and(|last| t <= last.t) {
            *self = Self { people, ..Self::default() };
        }
        if let Some(name) = own.first() {
            if !roster.contains(name) || self.explicit_self.as_ref().is_some_and(|n| n != name) {
                self.samples.clear();
                return;
            }
            self.explicit_self = Some(name.clone());
        }
        self.samples.push_back(Sample { t, speaking: speaking.to_vec() });
        while self.samples.front().is_some_and(|s| t - s.t > HISTORY_SECONDS) {
            self.samples.pop_front();
        }
    }

    // Require continuous observations bracketing the audio. Never fill a gap
    // in the roster itself, even if the same names eventually reappear.
    fn covered(&self, start: f64, end: f64) -> Option<impl Iterator<Item = &Sample>> {
        let first = self.samples.iter().rposition(|s| s.t <= start)?;
        let last = self.samples.iter().position(|s| s.t >= end)?;
        if start >= end || first >= last || start - self.samples[first].t > TURN_MARKER_REACH
            || self.samples[last].t - end > TURN_MARKER_REACH
            || (first..last).any(|i| self.samples[i+1].t - self.samples[i].t > MAX_FLICKER_SPAN)
        {
            return None;
        }
        Some(self.samples.range(first..=last))
    }

    fn microphone(&mut self, start: f64, end: f64) {
        if start < self.mic_until || end - start < 0.5 {
            return;
        }
        let Some(samples) = self.covered(start, end) else { return };
        let TurnMarker::Name(name) = turn_marker(samples, start, end) else { return };
        if self.people.contains(&name) {
            let evidence = self.mic.entry(name).or_default();
            evidence.0 += 1;
            evidence.1 += (end - start).min(3.0);
            self.mic_until = end;
        }
    }

    fn remote(&self, start: f64, end: f64) -> Option<&str> {
        let mut samples = self.covered(start, end)?;
        // Prefer Meet's explicit self marker. Otherwise require sustained
        // independent microphone evidence with a 3:1 margin over bleed.
        let own = self.explicit_self.as_ref().or_else(|| {
            self.people.iter().find(|name| {
                let (turns, seconds) = self.mic.get(*name).copied().unwrap_or_default();
                turns >= 2 && seconds >= 5.0 && self.mic.iter()
                    .all(|(other, (_, rival))| other == *name || seconds >= 3.0 * rival)
            })
        })?;
        let remote = self.people.iter().find(|name| *name != own)?;
        samples.all(|s| s.speaking.is_empty() || s.speaking.as_slice() == std::slice::from_ref(remote))
            .then_some(remote.as_str())
    }
}

pub(crate) fn note_meet_microphone(start: f64, end: f64) {
    with_live(|l| l.pair.microphone(start, end));
}

pub(crate) fn meet_pair_remote(start: f64, end: f64) -> Option<String> {
    with_live(|l| {
        // Invitees may veto a partial gallery, never supply the missing person.
        if l.attendees.len() > 2 { return None; }
        remote_name(l, l.pair.remote(start, end)?)
    })
}

fn stable_webinar(history: &VecDeque<(f64, String)>, start: f64, end: f64) -> Option<&str> {
    // A poll includes other call apps plus the 500ms sleep. Require two
    // matching samples even for a brief turn between consecutive polls.
    let mut points = history.iter().filter(|(t, _)| *t >= start - 1.7 && *t <= end + 1.1);
    let (first, name) = points.next()?;
    let mut last = *first;
    for (t, label) in points {
        if label != name || t - last > 1.7 { return None; }
        last = *t;
    }
    (*first <= start + 0.6 && last >= end - 0.9 && last - first >= 0.45).then_some(name)
}

pub(crate) fn webinar_remote(start: f64, end: f64) -> Option<String> {
    with_live(|l| {
        let name = stable_webinar(&l.webinar, start, end)?;
        remote_name(l, name).map(|n| format!("{n} (likely)"))
    })
}

fn live_publish(t: f64, speaking: &[String], self_labels: &[String], roster: &[String], meet: bool) -> Vec<String> {
    with_live(|l| {
        // Meet's floating preview can omit "(You)". Use a linked calendar
        // owner only when both visible tiles uniquely match both attendees.
        // Never invent a tile or treat presence as evidence of speech.
        let mut own = self_labels;
        if meet && own.is_empty() && roster.len() == 2 && l.attendees.len() == 2 {
            if let (Some(owner), Some(guest)) = (l.attendees.iter().find(|a| a.is_self),
                l.attendees.iter().find(|a| !a.is_self)) {
                for i in 0..2 {
                    if matches_attendee(&roster[i], owner) && !matches_attendee(&roster[i], guest)
                        && matches_attendee(&roster[1 - i], guest) && !matches_attendee(&roster[1 - i], owner)
                    {
                        own = &roster[i..=i];
                    }
                }
            }
        }
        l.pair.observe(t, speaking, own, roster, meet);
        l.self_labels.extend(self_labels.iter().map(|name| identity_key(name)));
        l.observed_labels.extend(roster.iter().cloned());
        let mut names: Vec<String> = speaking.iter().filter_map(|name| {
            if l.self_labels.contains(&identity_key(name)) || l.attendees.iter().any(|a| a.is_self && matches_attendee(name, a)) {
                Some("You".to_string())
            } else {
                remote_name(l, name)
            }
        }).collect();
        names.sort();
        names.dedup();
        l.history.push_back(Sample { t, speaking: names.clone() });
        while l.history.front().is_some_and(|sample| t - sample.t > HISTORY_SECONDS) {
            l.history.pop_front();
        }
        names
    })
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum TurnMarker {
    Name(String),
    Ambiguous,
    Unobserved,
}

const TURN_MARKER_REACH: f64 = 0.85;
// The watcher samples at 500 ms. One empty observation may be a badge flicker,
// but only within two normal polling ticks bracketed by the very same speaker.
const MAX_FLICKER_SPAN: f64 = 1.15;

fn turn_marker<'a>(samples: impl IntoIterator<Item = &'a Sample>, start: f64, end: f64) -> TurnMarker {
    let mut before = None;
    let mut after = None;
    let mut unique: Option<String> = None;
    let mut ambiguous = false;
    let mut blank_samples = 0;
    let mut empty_boundary = false;
    for sample in samples.into_iter().filter(|sample| (start - TURN_MARKER_REACH..=end + TURN_MARKER_REACH).contains(&sample.t)) {
        if sample.t <= start {
            before = Some(sample);
            continue;
        }
        if sample.t >= end {
            after = Some(sample);
            break;
        }
        match sample.speaking.as_slice() {
            [] => blank_samples += 1,
            [name] if unique.as_ref().map_or(true, |old| old == name) => unique = Some(name.clone()),
            _ => ambiguous = true,
        }
    }
    for sample in [before.as_ref(), after.as_ref()].into_iter().flatten() {
        match sample.speaking.as_slice() {
            [] => empty_boundary = true,
            [name] if unique.as_ref().map_or(true, |old| old == name) => unique = Some(name.clone()),
            _ => ambiguous = true,
        }
    }
    if ambiguous {
        TurnMarker::Ambiguous
    } else if let (Some(before), Some(after), Some(name), false) = (before, after, unique, empty_boundary) {
        if blank_samples == 0 || (blank_samples == 1 && after.t - before.t <= MAX_FLICKER_SPAN) {
            TurnMarker::Name(name)
        } else {
            TurnMarker::Unobserved
        }
    } else {
        TurnMarker::Unobserved
    }
}

/// Use observations that bracket a turn. Never carry the last marker into a quick reply.
pub(crate) fn live_turn_marker(start: f64, end: f64) -> TurnMarker {
    with_live(|l| match turn_marker(l.history.iter(), start, end) {
        TurnMarker::Name(name) => remote_name(l, &name).map_or(TurnMarker::Ambiguous, TurnMarker::Name),
        evidence => evidence,
    })
}

/// A stored voice match is eligible in live chat only when the current call or
/// calendar corroborates that the name belongs to someone else in this meeting.
pub fn known_remote_name(name: &str) -> Option<String> {
    with_live(|l| {
        let name = remote_name(l, name)?;
        (l.roster.iter().any(|n| n.eq_ignore_ascii_case(&name))
            || l.attendees.iter().any(|a| !a.is_self && matches_attendee(&name, a))).then_some(name)
    })
}

/// Update the provisional UI name when independent chunks agree. A later conflict
/// retracts the automatic choice, but an explicit choice in the editor stays in place.
pub fn note_voice_name<R: tauri::Runtime>(app: &AppHandle<R>, voice: &str, name: &str) {
    let changed = with_live(|l| {
        let counts = l.per_voice.entry(voice.to_string()).or_default();
        *counts.entry(name.to_string()).or_default() += 1;
        let total: u32 = counts.values().sum();
        let best = counts.iter().max_by_key(|(_, n)| **n).and_then(|(candidate, n)| {
            (*n >= MIN_OBS && *n as f64 / total as f64 >= MIN_SHARE)
                .then(|| candidate.clone())
        });
        if l.announced.get(voice) == best.as_ref() {
            return None;
        }
        if let Some(name) = &best {
            l.announced.insert(voice.to_string(), name.clone());
        } else {
            l.announced.remove(voice);
        }
        Some(best)
    });
    if let Some(name) = changed {
        use tauri::Emitter;
        let _ = app.emit("speaker-auto-named", serde_json::json!({ "label": voice, "name": name }));
    }
}

pub fn start(app: AppHandle<Wry>) {
    let _ = std::thread::Builder::new()
        .name("speaker-names".into())
        .spawn(move || tauri::async_runtime::block_on(run(app)));
}

async fn run(app: AppHandle<Wry>) {
    let mut samples: Vec<Sample> = Vec::new();
    let mut folder: Option<PathBuf> = None;
    let mut last_write = Instant::now();
    let mut dirty = false;
    let mut session = None;
    let mut attendee_refresh = None;
    let mut delay = IDLE;
    let mut observer = SpeakerObserver::default();
    let mut roster: Vec<String> = Vec::new();
    loop {
        tokio::time::sleep(delay).await;
        delay = IDLE;
        let recording = crate::audio::recording_commands::is_recording().await;
        if !recording {
            if dirty {
                if let Some(f) = &folder {
                    write(f, &samples, &roster);
                }
                dirty = false;
            }
            session = None;
            continue;
        }
        let current_session = clock::session_start();
        if current_session.is_none() {
            continue;
        }
        if current_session != session {
            if dirty {
                if let Some(f) = &folder {
                    write(f, &samples, &roster);
                }
            }
            session = current_session;
            attendee_refresh = None;
            samples.clear();
            observer = SpeakerObserver::default();
            roster.clear();
            folder = None;
            dirty = false;
        }
        if crate::audio::recording_commands::is_recording_paused().await {
            continue;
        }
        if !super::names_enabled(&app) {
            super::trace::note("names", "off in Settings");
            continue;
        }
        if !perms::accessibility_granted() {
            super::trace::note("names", "Accessibility is not allowed for Graphite, so call names cannot be read");
            continue;
        }
        if folder.is_none() {
            folder = crate::audio::recording_commands::get_meeting_folder_path()
                .await
                .ok()
                .flatten()
                .map(PathBuf::from);
        }
        let Some(dir) = folder.clone() else { continue };
        if attendee_refresh.map_or(true, |last: Instant| last.elapsed() >= Duration::from_secs(15)) {
            let attendees = crate::calendar::calendar_current_event().await.map(|e| e.attendees).unwrap_or_default();
            with_live(|l| l.attendees = attendees);
            attendee_refresh = Some(Instant::now());
        }
        let Some(observed) = read_speaker_observation(&mut observer) else {
            with_live(|l| { l.pair.samples.clear(); l.webinar.clear(); });
            super::trace::note("names", "no supported call found on screen");
            continue;
        };
        if clock::session_start() != session {
            continue;
        }
        let Some(t) = clock::stream_now() else { continue };
        with_live(|l| {
            if let Some(name) = &observed.webinar {
                l.webinar.push_back((t, name.clone()));
                while l.webinar.front().is_some_and(|(at, _)| t - at > HISTORY_SECONDS) {
                    l.webinar.pop_front();
                }
            } else { l.webinar.clear(); }
        });
        if observed.group {
            with_live(|l| l.pair.group = true);
        }
        let speaking = live_publish(t, &observed.speaking, &observed.self_labels, &observed.roster, observed.meet);
        let listed: Vec<String> = with_live(|l| observed.roster.iter().filter_map(|n| remote_name(l, n)).collect());
        super::trace::note("names", &format!("watching a call: {} listed, {} speaking now", roster.len().max(listed.len()), speaking.len()));
        for n in listed {
            if !roster.contains(&n) {
                roster.push(n);
                dirty = true;
            }
        }
        with_live(|l| l.roster = roster.clone());
        delay = FAST;
        samples.push(Sample { t, speaking });
        dirty = true;
        if dirty && last_write.elapsed() >= WRITE_EVERY {
            write(&dir, &samples, &roster);
            last_write = Instant::now();
            dirty = false;
        }
    }
}

/// Who the running call app marks as speaking, or None when no supported call is on screen.
/// (names marked as speaking, everyone listed on the call when the app shows a roster)
pub(crate) fn read_speaking(observer: &mut SpeakerObserver) -> Option<(Vec<String>, Vec<String>)> {
    let observation = read_speaker_observation(observer)?;
    Some((observation.speaking, observation.roster))
}

#[derive(Default)]
struct Observation {
    webinar: Option<String>,
    meet: bool,
    group: bool,
    speaking: Vec<String>,
    roster: Vec<String>,
    self_labels: Vec<String>,
}

/// Keep working call discovery independent from Chrome's process order.
#[derive(Default)]
pub(crate) struct SpeakerObserver {
    chrome_pid: Option<i32>,
    tracker: active::MarkerTracker,
}

const MAX_CHROME_INSTANCES: usize = 4;

impl SpeakerObserver {
    fn find_meet_window(
        &mut self,
        mut pids: Vec<i32>,
        mut snapshot: impl FnMut(i32) -> Vec<ax::Node>,
    ) -> Option<ax::Node> {
        if let Some(index) = pids.iter().position(|pid| Some(*pid) == self.chrome_pid) {
            pids.swap(0, index);
        }
        for pid in pids.into_iter().take(MAX_CHROME_INSTANCES) {
            let window = snapshot(pid)
                .into_iter()
                .find(|window| meet::meet_page(window).is_some());
            if let Some(window) = window {
                if self.chrome_pid != Some(pid) {
                    // Marker learning belongs to the Chrome process that supplied it.
                    self.tracker = active::MarkerTracker::default();
                }
                self.chrome_pid = Some(pid);
                return Some(window);
            }
        }
        None
    }
}

fn read_speaker_observation(observer: &mut SpeakerObserver) -> Option<Observation> {
    // A dedicated Huddle grid is stronger evidence than a lingering Meet tab.
    // Read one window only. Never combine rosters from different calls.
    #[cfg(target_os = "macos")]
    if let Some(call) = ax::huddle_windows().iter().filter_map(|window| {
        let (speaking, roster, self_labels) = active::slack_observation(window);
        (!roster.is_empty()).then_some(Observation { speaking, roster, self_labels, ..Observation::default() })
    }).max_by_key(|o| (!o.speaking.is_empty(), o.roster.len())) {
        return Some(call);
    }
    // Independent Chrome processes can have no window or unrelated visible tabs.
    // Put a previously confirmed process first to keep normal polling fast.
    if let Some(window) = observer.find_meet_window(ax::find_pids(CallApp::Chrome), |pid| {
        ax::snapshot_windows(pid, true, &Limits::poll())
    }) {
        let page = meet::meet_page(&window)?;
        crate::calendar::set_call_title(&page.title);
        let tiles = active::meet_tiles(page);
        let mut who = observer.tracker.observe(&tiles);
        if who.is_empty() {
            who = meet::speaking(&window); // label-style marker, if Meet ever adds one
        }
        return Some(Observation {
            webinar: None,
            meet: super::leave::live_meet_page(page),
            group: active::meet_has_group_count(page),
            speaking: who,
            self_labels: tiles.iter().filter(|tile| tile.is_self).map(|tile| tile.name.clone()).collect(),
            roster: tiles.into_iter().map(|tile| tile.name).collect(),
        });
    }
    // Zoom
    if let Some(pid) = ax::find_pid(CallApp::Zoom) {
        let windows = ax::snapshot_windows(pid, false, &Limits::poll());
        if !windows.is_empty() {
            let mut who: Vec<String> = Vec::new();
            for w in &windows {
                for n in active::zoom_speaking(w) {
                    if !who.contains(&n) {
                        who.push(n);
                    }
                }
            }
            if !who.is_empty() {
                return Some(Observation { speaking: who, ..Observation::default() });
            }
            let mut candidates = windows.iter().filter_map(active::webinar_candidate);
            if let Some(name) = candidates.next() {
                if candidates.next().is_none() {
                    return Some(Observation { webinar: Some(name.clone()), roster: vec![name], ..Observation::default() });
                }
            }
        }
    }
    // An idle Zoom window must not mask the active Teams call. Keep each
    // roster scoped to one window, even with a floating Teams mini-view.
    if let Some(pid) = ax::find_pid(CallApp::Teams) {
        return ax::snapshot_windows(pid, true, &Limits::poll())
            .iter()
            .filter_map(|window| {
                let (speaking, roster, self_labels) = active::teams_observation(window);
                (!roster.is_empty()).then_some(Observation { speaking, roster, self_labels, ..Observation::default() })
            })
            .max_by_key(|o| (!o.speaking.is_empty(), o.roster.len()));
    }
    None
}

fn write(dir: &Path, samples: &[Sample], roster: &[String]) {
    if !roster.is_empty() {
        if let Ok(json) = serde_json::to_vec(&serde_json::json!({ "names": roster })) {
            let _ = std::fs::write(dir.join(super::voices::ROSTER_FILE), json);
        }
    }
    let spans = collapse(samples);
    if spans.is_empty() {
        return;
    }
    match serde_json::to_vec_pretty(&spans) {
        Ok(json) => {
            let tmp = dir.join(".active_speakers.tmp");
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(&tmp, dir.join(FILE));
            }
        }
        Err(e) => log::warn!("speaker names: {e}"),
    }
}

pub fn read_spans(dir: &Path) -> Vec<Span> {
    std::fs::read_to_string(dir.join(FILE))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

const MERGE_SIM: f64 = 0.55;
const NAME_MIN_SECONDS: f64 = 6.0;
const NAME_RATIO: f64 = 1.8;
const LAG: f64 = 0.3;
const REMEMBER_MIN_SECONDS: f64 = 30.0;

/// Re-cluster this meeting's voices, relabel placeholder lines by voice, name the voices
/// the call app confirms, and remember them. Returns lines changed.
async fn voice_pass(
    pool: &SqlitePool,
    meeting_id: &str,
    j: &voices::Journal,
    lines: &mut Vec<Line>,
    spans: &[Span],
    me: &[String],
) -> usize {
    let embs: Vec<Vec<f32>> = j.entries.iter().map(|e| e.emb.clone()).collect();
    // A visible roster can omit participants, especially in a large or floating call.
    // It is unsafe to force unlike voices into one cluster to match its size.
    let ids = voices::recluster(&embs, None, MERGE_SIM);
    let k = ids.iter().copied().max().map(|m| m + 1).unwrap_or(0);
    let placeholder: Vec<Line> = lines.iter().filter(|l| is_placeholder(&l.speaker)).cloned().collect();
    let owner = voices::lines_to_clusters(&placeholder, &j.entries, &ids, 0.0);
    let label = |c: usize| format!("Speaker {}", c + 1);

    let mut changed = 0;
    for l in lines.iter_mut() {
        if let Some(c) = owner.get(&l.id) {
            let new = label(*c);
            if l.speaker != new {
                let ok = sqlx::query("UPDATE transcripts SET speaker = ? WHERE id = ? AND meeting_id = ?")
                    .bind(&new)
                    .bind(&l.id)
                    .bind(meeting_id)
                    .execute(pool)
                    .await
                    .is_ok();
                if ok {
                    l.speaker = new;
                    changed += 1;
                }
            }
        }
    }

    // Name voices: who was lit while each voice talked (best one-to-one pairing).
    let mut cluster_times: Vec<Vec<(f64, f64)>> = vec![Vec::new(); k];
    for (e, c) in j.entries.iter().zip(&ids) {
        cluster_times[*c].push((e.t0, e.t1));
    }
    let mut names: Vec<String> = spans.iter().map(|s| s.name.clone()).collect();
    names.sort();
    names.dedup();
    names.retain(|n| !me.iter().any(|m| m.eq_ignore_ascii_case(n)));
    if names.is_empty() || k == 0 {
        return changed;
    }
    let scores = voices::cooccurrence(&cluster_times, spans, &names, LAG);
    let mut profiles = voices::Profiles::load(&profile_path());
    let mut learned = false;
    for nm in voices::name_voices(&scores, &names, NAME_MIN_SECONDS, NAME_RATIO) {
        let mut conflict = false;
        for l in lines.iter_mut().filter(|line| owner.get(&line.id) == Some(&nm.cluster)) {
            if super::speakers::has_competing_turn(spans, l.start, l.end, &nm.name)
                || name_for(spans, l.start, l.end, LINE_COVERAGE).is_some_and(|observed| observed != nm.name) {
                conflict = true;
                continue;
            }
            if sqlx::query("UPDATE transcripts SET speaker = ? WHERE id = ? AND meeting_id = ?")
                .bind(&nm.name).bind(&l.id).bind(meeting_id).execute(pool).await.is_ok()
            {
                changed += 1;
                l.speaker = nm.name.clone();
            }
        }
        let talk: f64 = cluster_times[nm.cluster].iter().map(|(a, b)| b - a).sum();
        if !conflict && talk >= REMEMBER_MIN_SECONDS && crate::beta::remember_voices() {
            let mine: Vec<&Vec<f32>> = j.entries.iter().zip(&ids).filter(|(_, c)| **c == nm.cluster).map(|(e, _)| &e.emb).collect();
            profiles.remember(&j.model, &nm.name, &voices::centroid(&mine));
            learned = true;
        }
    }
    if learned {
        profiles.save(&profile_path());
    }
    changed
}

fn profile_path() -> std::path::PathBuf {
    dirs::home_dir().unwrap_or_default().join(".graphite").join("voices.json")
}

fn canonicalize_spans(spans: &mut Vec<Span>, display: impl Fn(&str) -> Option<String>) {
    spans.sort_by(|a, b| a.start.total_cmp(&b.start));
    let mut merged: Vec<Span> = Vec::with_capacity(spans.len());
    let mut last_by_name = HashMap::<String, usize>::new();
    for mut span in spans.drain(..) {
        if let Some(name) = display(&span.name) {
            span.name = name;
        }
        if let Some(previous) = last_by_name.get(&span.name).map(|index| &mut merged[*index]) {
            if span.start <= previous.end {
                previous.end = previous.end.max(span.end);
                continue;
            }
        }
        last_by_name.insert(span.name.clone(), merged.len());
        merged.push(span);
    }
    *spans = merged;
}

// Only bridge short holes between two independently named lines. Use the
// original observations, never the output of another inference as an anchor.
// Rows are ordered by audio start. Do not feed these guesses into voice learning.
fn continuous_gaps(lines: &[Line], spans: &[Span], excluded: &HashSet<String>, text: &[&str]) -> Vec<(String, String)> {
    let mut fills = Vec::new();
    let mut covered_until = f64::NEG_INFINITY;
    for (i, left) in lines.iter().enumerate() {
        let overlapping = left.start < covered_until;
        covered_until = covered_until.max(left.end);
        if overlapping || left.end <= left.start || is_placeholder(&left.speaker)
            || left.speaker == "Unknown speaker" || excluded.contains(&identity_key(&left.speaker))
            || text[i].trim_end().ends_with(['.', '?', '!']) { continue; }
        let mut j = i + 1;
        while j < lines.len() && lines[j].speaker == "Unknown speaker" { j += 1; }
        let Some(right) = lines.get(j) else { continue };
        if j == i + 1 || right.speaker != left.speaker || right.start - left.end > 1.5
            || lines.get(j + 1).is_some_and(|next| next.start < right.end)
            || lines[i..=j].windows(2).any(|w| w[1].end <= w[1].start
                || !(0.0..=0.35).contains(&(w[1].start - w[0].end))) { continue; }
        // Don't absorb a separate reply into the surrounding turn.
        if text[i+1..j].iter().any(|t| {
            let t = t.trim();
            t.is_empty() || t.ends_with(['.', '!', '?']) ||
            matches!(t.trim_end_matches(',').to_ascii_lowercase().as_str(),
                "yes" | "no" | "yeah" | "yep" | "right" | "ok" | "okay" | "sure" | "uh-huh" | "thanks")
        }) { continue; }
        let mut active = spans.iter().filter(|s| s.end > left.start && s.start < right.end);
        let Some(span) = active.next() else { continue };
        if active.next().is_some() || span.name != left.speaker || span.end - span.start < 2.0
            || span.start > left.start || span.end < right.end { continue; }
        fills.extend(lines[i+1..j].iter().map(|l| (l.id.clone(), left.speaker.clone())));
    }
    fills
}

/// Put the call app's names on the saved transcript. Never overwrites "You" or a name
/// a person already chose. Returns how many lines were renamed.
pub async fn apply(pool: &SqlitePool, meeting_id: &str, folder: &Path, manual_names: &HashSet<String>) -> usize {
    let mut spans = read_spans(folder);
    let roster = voices::read_roster(folder);
    let journal = voices::read_journal(folder).filter(|j| !j.entries.is_empty());
    if spans.is_empty() && journal.is_none() && roster.is_empty() {
        return 0;
    }
    let rows = match sqlx::query(
        "SELECT id, audio_start_time, audio_end_time, speaker, transcript FROM transcripts WHERE meeting_id = ? AND audio_start_time IS NOT NULL ORDER BY audio_start_time, id",
    )
    .bind(meeting_id)
    .fetch_all(pool)
    .await
    {
        Ok(r) => r,
        Err(e) => {
            log::warn!("speaker names: {e}");
            return 0;
        }
    };
    let lines: Vec<Line> = rows
        .iter()
        .map(|r| {
            let start: f64 = r.get("audio_start_time");
            let end: Option<f64> = r.get("audio_end_time");
            Line {
                id: r.get::<String, _>("id"),
                start,
                end: end.unwrap_or(start + 2.0),
                speaker: r.get::<Option<String>, _>("speaker").unwrap_or_default(),
            }
        })
        .collect();
    let mut me = self_names(&lines, &spans);
    me.push("You".into());
    let mut lines = lines;
    let mut changed = 0;
    let display = |label: &str| {
        let name = roster_display_name(label, roster.iter().map(String::as_str))?;
        (!me.iter().any(|own| identity_key(own) == identity_key(name)))
            .then(|| name.to_string())
    };
    canonicalize_spans(&mut spans, display);
    for line in lines.iter_mut().filter(|line| !manual_names.contains(&line.speaker)) {
        let Some(name) = display(&line.speaker) else { continue };
        match sqlx::query("UPDATE transcripts SET speaker = ? WHERE meeting_id = ? AND id = ? AND speaker = ?")
            .bind(&name).bind(meeting_id).bind(&line.id).bind(&line.speaker).execute(pool).await
        {
            Ok(updated) if updated.rows_affected() > 0 => {
                line.speaker = name;
                changed += 1;
            }
            Err(error) => log::warn!("speaker aliases: {error}"),
            _ => {}
        }
    }

    let excluded: HashSet<_> = me.iter().chain(manual_names).map(|name| identity_key(name)).collect();
    if !manual_names.contains("Unknown speaker") && !spans.is_empty() {
        let text: Vec<&str> = rows.iter().map(|r| r.get("transcript")).collect();
        for (id, name) in continuous_gaps(&lines, &spans, &excluded, &text) {
            match sqlx::query("UPDATE transcripts SET speaker = ? WHERE id = ? AND meeting_id = ? AND speaker = 'Unknown speaker'")
                .bind(name).bind(id).bind(meeting_id).execute(pool).await {
                Ok(r) => changed += r.rows_affected() as usize,
                Err(e) => log::warn!("speaker gap: {e}"),
            }
        }
    }

    // The whole-meeting voice pass: re-cluster the journal, pair voices with names.
    if let Some(j) = &journal {
        changed += voice_pass(pool, meeting_id, j, &mut lines, &spans, &me).await;
    }
    let named = assign(&lines, &spans, &me);
    for (id, name) in &named {
        if sqlx::query("UPDATE transcripts SET speaker = ? WHERE id = ? AND meeting_id = ?")
            .bind(name)
            .bind(id)
            .bind(meeting_id)
            .execute(pool)
            .await
            .is_ok()
        {
            changed += 1;
        }
    }
    // A matching voice can fill a gap in app observations, but it cannot erase
    // competing speech evidence, and stronger per-turn assignments have precedence.
    let directly_named: HashSet<_> = named.iter().map(|(id, _)| id.as_str()).collect();
    let fallback = voice_names(&lines, &named, 0.7);
    for line in lines.iter().filter(|line| !directly_named.contains(line.id.as_str())) {
        let Some(name) = fallback.get(&line.speaker) else { continue };
        if super::speakers::has_competing_turn(&spans, line.start, line.end, name) {
            continue;
        }
        if sqlx::query("UPDATE transcripts SET speaker = ? WHERE meeting_id = ? AND id = ? AND speaker = ?")
            .bind(name).bind(meeting_id).bind(&line.id).bind(&line.speaker).execute(pool).await.is_ok()
        {
            changed += 1;
        }
    }
    changed
}

#[cfg(test)]
mod live_tests {
    use super::*;

    #[test]
    fn saved_turn_needs_two_independent_anchors_and_one_unbroken_marker() {
        let mut lines: Vec<_> = ["Ana", "Unknown speaker", "Ana"].iter().enumerate()
            .map(|(i, s)| Line { id: i.to_string(), start: i as f64 * 0.4, end: i as f64 * 0.4 + 0.3, speaker: s.to_string() }).collect();
        let mut spans = vec![Span { start: 0., end: 3., name: "Ana".into() }];
        let text = ["Please", "check", "this."];
        let skip = HashSet::new();
        assert_eq!(continuous_gaps(&lines, &spans, &skip, &text), vec![("1".into(),"Ana".into())]);
        assert!(continuous_gaps(&lines, &spans, &HashSet::from(["ana".into()]), &text).is_empty());
        assert!(continuous_gaps(&lines, &spans, &skip, &["Please","Yeah","this."]).is_empty());
        for who in ["You", "Bob", "Speaker 1"] {
            lines[1].speaker = who.into();
            assert!(continuous_gaps(&lines, &spans, &skip, &text).is_empty());
        }
        lines[1].speaker = "Unknown speaker".into();
        lines[1].start = 0.2;
        assert!(continuous_gaps(&lines, &spans, &skip, &text).is_empty());
        lines[1].start = 0.4;
        spans.push(Span { start: 0.42, end: 0.43, name: "Bob".into() });
        assert!(continuous_gaps(&lines, &spans, &skip, &text).is_empty());
    }

    #[test]
    #[ignore = "set GRAPHITE_REPLAY_DIR to a local sidecar directory"]
    fn replay_saved_turns() {
        let dir = PathBuf::from(std::env::var("GRAPHITE_REPLAY_DIR").unwrap());
        let input: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join("transcripts.json")).unwrap()).unwrap();
        let mut rows: Vec<_> = input["segments"].as_array().unwrap().iter().collect();
        let mut spans = read_spans(&dir);
        assert!(!spans.is_empty());
        canonicalize_spans(&mut spans, |_| None);
        rows.sort_by(|a,b| a["audio_start_time"].as_f64().partial_cmp(&b["audio_start_time"].as_f64()).unwrap());
        let lines: Vec<_> = rows.iter().enumerate().map(|(i,r)| Line {
            id:i.to_string(), start:r["audio_start_time"].as_f64().unwrap(), end:r["audio_end_time"].as_f64().unwrap(),
            speaker:r["speaker"].as_str().unwrap_or_default().to_string()
        }).collect();
        let mut excluded: HashSet<_> = self_names(&lines,&spans).iter().map(|n| identity_key(n)).collect();
        excluded.insert(identity_key("You"));
        let text: Vec<_> = rows.iter().map(|r| r["text"].as_str().unwrap()).collect();
        let fills = continuous_gaps(&lines, &spans, &excluded, &text);
        println!("rows={} unknown={} filled={}",lines.len(),lines.iter().filter(|l| l.speaker=="Unknown speaker").count(),fills.len());
    }

    // The live state is one shared global: tests that touch it run one at a time.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

    #[test]
    fn meet_pair_fills_only_fresh_blank_intervals_without_learning_a_voice() {
        let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        live_reset();
        let pair = ["Alex Morgan".to_string(), "Ana Park".to_string()];
        for i in 0..=12 {
            live_publish(i as f64 / 2.0, &pair[..1], &[], &pair, true);
        }
        for i in 13..=20 {
            live_publish(i as f64 / 2.0, &[], &[], &pair, true);
        }
        assert_eq!(meet_pair_remote(7.0, 9.0), None);
        note_meet_microphone(0.0, 3.0);
        note_meet_microphone(0.0, 3.0);
        assert_eq!(meet_pair_remote(7.0, 9.0), None);
        note_meet_microphone(3.0, 6.0);
        assert_eq!(meet_pair_remote(7.0, 9.0).as_deref(), Some("Ana Park"));
        assert_eq!(meet_pair_remote(5.0, 7.0), None);
        assert_eq!(meet_pair_remote(9.0, 11.0), None);
        assert_eq!(live_turn_marker(7.0, 9.0), TurnMarker::Unobserved);
        assert!(with_live(|l| l.per_voice.is_empty()));
        live_reset();
        assert_eq!(meet_pair_remote(7.0, 9.0), None);
    }

    #[test]
    fn meet_pair_accepts_only_a_complete_calendar_match_for_unmarked_self() {
        let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let pair = ["Ana Park".to_string(), "Alex Morgan".to_string()];
        for guest in ["Ben Cho", "Alex Morgan", "Ana Park"] {
            live_reset();
            let attendee = |name: &str, is_self| crate::calendar::CalendarAttendee {
                name: name.into(), email: String::new(), is_self, response_status: None, organizer: false,
            };
            with_live(|l| l.attendees = vec![attendee("Alex Morgan", true), attendee(guest, false)]);
            for i in 0..=6 {
                live_publish(i as f64 / 2.0, &[], &[], &pair, true);
            }
            assert_eq!(meet_pair_remote(0.2, 2.9).as_deref(), (guest == "Ana Park").then_some("Ana Park"));
            assert_eq!(live_turn_marker(0.2, 2.9), TurnMarker::Unobserved);
        }
        live_reset();
    }

    #[test]
    fn meet_pair_requires_dominant_mic_evidence_unless_self_is_explicit() {
        let roster = ["Alex Morgan".to_string(), "Ana Park".to_string()];
        let mut pair = MeetPair::default();
        for i in 0..=4 {
            pair.observe(i as f64 / 2.0, &[], &[], &roster, true);
        }
        pair.mic.insert(roster[0].clone(), (12, 24.0));
        pair.mic.insert(roster[1].clone(), (9, 8.0));
        assert_eq!(pair.remote(0.2, 1.9), Some("Ana Park"));
        for seconds in [8.1, 24.0] {
            pair.mic.insert(roster[1].clone(), (9, seconds));
            assert_eq!(pair.remote(0.2, 1.9), None);
        }
        pair.observe(2.5, &[], &roster[..1], &roster, true);
        assert_eq!(pair.remote(2.0, 2.5), Some("Ana Park"));
    }

    #[test]
    fn meet_pair_rejects_rotating_two_tile_gallery() {
        let mut pair = MeetPair::default();
        for (i, guest) in ["Ana Park", "Ben Cho", "Ben Cho", "Ben Cho"].iter().enumerate() {
            let roster = ["Alex Morgan".to_string(), guest.to_string()];
            pair.observe(i as f64 / 2.0, &[], &roster[..1], &roster, true);
        }
        assert_eq!(pair.remote(0.6, 1.4), None);
    }

    #[test]
    fn meet_pair_respects_self_conflicts_group_switches_and_stale_samples() {
        let roster = ["Alex Morgan".to_string(), "Ana Park".to_string(), "Ben Cho".to_string()];
        let mut pair = MeetPair::default();
        for i in 0..=4 {
            pair.observe(i as f64 / 2.0, &[], &roster[..1], &roster[..2], true);
        }
        assert_eq!(pair.remote(0.2, 1.9), Some("Ana Park"));
        pair.observe(2.5, &roster[..2], &roster[..1], &roster[..2], true);
        assert_eq!(pair.remote(1.9, 2.5), None);
        pair.observe(5.0, &[], &roster[..1], &roster[..2], true);
        pair.observe(5.5, &[], &roster[..1], &roster[..2], true);
        assert_eq!(pair.remote(2.9, 5.4), None);
        pair.observe(6.0, &[], &roster[..1], &roster[..2], false);
        assert_eq!(pair.remote(5.2, 6.0), None);
        pair.observe(6.5, &[], &roster[..1], &roster, true);
        for i in 14..=20 {
            pair.observe(i as f64 / 2.0, &[], &roster[..1], &roster[..2], true);
        }
        assert_eq!(pair.remote(7.1, 9.9), None);
    }

    fn chrome_window(title: &str) -> ax::Node {
        ax::Node {
            role: "AXWindow".into(),
            children: vec![ax::Node {
                role: "AXWebArea".into(),
                title: title.into(),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn speaker_discovery_skips_a_windowless_chrome_and_reuses_the_meet_instance() {
        let mut observer = SpeakerObserver::default();
        let mut queried = Vec::new();
        let mut snapshot = |pid| {
            queried.push(pid);
            if pid == 202 { vec![chrome_window("Meet - Fixture")] } else { vec![] }
        };
        assert!(observer.find_meet_window(vec![101, 202], &mut snapshot).is_some());
        assert!(observer.find_meet_window(vec![101, 202], snapshot).is_some());
        assert_eq!(queried, vec![101, 202, 202]);
    }

    #[test]
    fn speaker_discovery_recovers_when_the_cached_chrome_leaves_meet() {
        let mut observer = SpeakerObserver::default();
        observer.chrome_pid = Some(202);
        let mut queried = Vec::new();
        let window = observer.find_meet_window(vec![101, 202], |pid| {
            queried.push(pid);
            if pid == 101 { vec![chrome_window("Meet - Fixture")] }
            else { vec![chrome_window("Fixture dashboard")] }
        });
        assert!(window.is_some());
        assert_eq!(observer.chrome_pid, Some(101));
        assert_eq!(queried, vec![202, 101]);
    }

    #[test]
    fn queued_audio_uses_its_own_speaker_and_does_not_fill_the_handoff() {
        let _g = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        live_reset();
        for (t, name) in [(1.0, "Ana Park"), (1.5, "Ana Park"), (2.0, "Ana Park"), (3.0, "Ben Cho"), (3.5, "Ben Cho"), (4.0, "Ben Cho")] {
            live_publish(t, &[name.to_string()], &[], &[], false);
        }
        assert_eq!(live_turn_marker(1.1, 1.8), TurnMarker::Name("Ana Park".into()));
        assert_eq!(live_turn_marker(3.1, 3.8), TurnMarker::Name("Ben Cho".into()));
        assert_eq!(live_turn_marker(2.1, 2.5), TurnMarker::Ambiguous, "the prior marker cannot claim a quick reply");
        assert_eq!(live_turn_marker(3.6, 4.1), TurnMarker::Unobserved, "the final marker cannot be extrapolated");
        assert_eq!(live_turn_marker(20.0, 25.0), TurnMarker::Unobserved);
    }

    #[test]
    fn an_isolated_empty_marker_is_only_bridged_between_the_same_speaker() {
        let make = |t, labels: &[&str]| Sample { t, speaking: labels.iter().map(|name| name.to_string()).collect() };
        let mut samples = vec![make(1.0, &["Ana Park"]), make(1.5, &[]), make(2.0, &["Ana Park"])];
        assert_eq!(turn_marker(&samples, 1.1, 1.9), TurnMarker::Name("Ana Park".into()));
        samples[2].speaking.push("Ben Cho".into());
        assert_eq!(turn_marker(&samples, 1.1, 1.9), TurnMarker::Ambiguous);
        samples[2] = make(2.4, &["Ana Park"]);
        assert_eq!(turn_marker(&samples, 1.1, 1.9), TurnMarker::Unobserved);
        samples[2] = make(2.0, &[]);
        assert_eq!(turn_marker(&samples, 1.1, 1.9), TurnMarker::Unobserved);
    }

    #[test]
    fn roster_aliases_require_a_full_unique_name_and_never_label_the_recorder() {
        let _g = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        live_reset();
        let roster = ["Ana Park".to_string(), "Alex Morgan".to_string()];
        assert_eq!(live_publish(1.0, &["ana.park".into()], &["Alex Morgan".into()], &roster, false), vec!["Ana Park"]);
        assert_eq!(live_publish(1.5, &["alex.morgan".into()], &[], &roster, false), vec!["You"]);
        assert_eq!(roster_display_name("a.park", roster.iter().map(String::as_str)), None);
        assert_eq!(roster_display_name("ana.park@other.example", roster.iter().map(String::as_str)), None);
        assert_eq!(roster_display_name("ana.park", ["Ana Park", "An Apark"]), None);
    }

    #[test]
    fn visible_pair_names_replace_calendar_handles_without_explicit_self_marker() {
        let _g = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        live_reset();
        let attendee = |name: &str, is_self| crate::calendar::CalendarAttendee {
            name: name.into(), email: format!("{name}@example.com"), is_self, response_status: None, organizer: false,
        };
        with_live(|l| l.attendees = vec![attendee("alex.morgan", true), attendee("ana.park", false)]);
        let roster = ["Alex Morgan".into(), "Ana Park".into()];
        for t in [1., 1.5, 2.] {
            assert_eq!(live_publish(t, &roster[1..], &[], &roster, true), vec!["Ana Park"]);
        }
        assert_eq!(meet_pair_remote(1.1, 1.9).as_deref(), Some("Ana Park"));
        live_reset();
    }

    #[test]
    fn calendar_aliases_resolve_without_naming_remote_audio_as_the_owner() {
        let _g = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        live_reset();
        let attendee = |name: &str, email: &str, is_self| crate::calendar::CalendarAttendee {
            name: name.into(), email: email.into(), is_self, response_status: None, organizer: false,
        };
        with_live(|l| l.attendees = vec![
            attendee("Alex Morgan", "alex.morgan@example.com", true),
            attendee("Ana Park", "ana.park@example.com", false),
            attendee("Ben Cho", "ben.cho@example.com", false),
            attendee("Other guest", "ben.cho@example.org", false),
        ]);
        assert_eq!(live_publish(1.0, &["alex.morgan".into(), "Device owner".into()], &["Device owner".into()], &[], false), vec!["You".to_string()]);
        assert_eq!(live_publish(2.0, &["ana.park".into(), "Ana Park".into(), "ben.cho".into()], &[], &[], false), vec!["Ana Park".to_string()]);
        assert_eq!(known_remote_name("ANA.PARK@example.com").as_deref(), Some("Ana Park"));
        assert_eq!(known_remote_name("Alex Morgan"), None);
    }
}

#[cfg(test)]
mod voice_pass_tests {
    use super::*;
    use crate::capture::speakers::Span;

    fn unit8(i: usize, j: f32) -> Vec<f32> {
        let mut v = vec![0.0f32; 8];
        v[i] = 1.0;
        v[(i + 1) % 8] = j;
        let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        v.iter().map(|x| x / n).collect()
    }

    #[tokio::test]
    async fn normal_save_bridges_unknowns_without_overwriting_choices() {
        let dir = std::env::temp_dir().join(format!("graphite-gap-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let pool = sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap();
        sqlx::query("CREATE TABLE transcripts (id TEXT PRIMARY KEY, meeting_id TEXT, audio_start_time REAL, audio_end_time REAL, speaker TEXT, transcript TEXT)")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO transcripts VALUES ('a','m',0,0.5,'Ana','The'), ('b','m',0.5,0.8,'Unknown speaker','blue'), ('c','m',0.8,1.3,'Ana','sky.')")
            .execute(&pool).await.unwrap();
        let spans = vec![Span { start: 0., end: 3., name: "Ana".into() }];
        std::fs::write(dir.join(FILE), serde_json::to_vec(&spans).unwrap()).unwrap();
        assert_eq!(apply(&pool, "m", &dir, &HashSet::from(["Ana".into()])).await, 0);
        assert_eq!(apply(&pool, "m", &dir, &HashSet::new()).await, 1);
        assert_eq!(sqlx::query_scalar::<_, String>("SELECT speaker FROM transcripts WHERE id='b'").fetch_one(&pool).await.unwrap(), "Ana");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn saved_aliases_and_overlapping_markers_use_the_roster_without_touching_manual_labels() {
        let dir = std::env::temp_dir().join(format!("graphite-speaker-alias-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let pool = sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap();
        sqlx::query("CREATE TABLE transcripts (id TEXT PRIMARY KEY, meeting_id TEXT, audio_start_time REAL, audio_end_time REAL, speaker TEXT, transcript TEXT DEFAULT '')")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO transcripts (id, meeting_id, audio_start_time, audio_end_time, speaker) VALUES ('a', 'm', 0.0, 1.0, 'ana.park'), ('b', 'm', 1.0, 2.0, 'Ana Park'), ('c', 'm', 2.0, 3.0, 'Others'), ('d', 'm', 3.0, 4.0, 'ben.cho'), ('e', 'm', 4.0, 5.0, 'Unknown speaker')")
            .execute(&pool).await.unwrap();
        std::fs::write(dir.join(voices::ROSTER_FILE), r#"{"names":["Ana Park","Ben Cho"]}"#).unwrap();
        let spans = vec![
            Span { start: 2.0, end: 2.7, name: "ana.park".into() },
            Span { start: 2.2, end: 3.0, name: "Ana Park".into() },
        ];
        std::fs::write(dir.join(FILE), serde_json::to_vec(&spans).unwrap()).unwrap();
        let changed = apply(&pool, "m", &dir, &HashSet::from(["ben.cho".into()])).await;
        assert_eq!(changed, 2);
        assert_eq!(sqlx::query_scalar::<_, String>("SELECT speaker FROM transcripts ORDER BY id").fetch_all(&pool).await.unwrap(),
            ["Ana Park", "Ana Park", "Ana Park", "ben.cho", "Unknown speaker"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn the_whole_pass_fixes_a_split_voice_and_names_it() {
        let dir = std::env::temp_dir().join(format!("graphite-pass-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let pool = sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap();
        sqlx::query("CREATE TABLE transcripts (id TEXT PRIMARY KEY, meeting_id TEXT, transcript TEXT, timestamp TEXT, audio_start_time REAL, audio_end_time REAL, duration REAL, speaker TEXT)")
            .execute(&pool)
            .await
            .unwrap();
        // Noah talks 0-40 s (the live labeller split him into Speaker 1 and Speaker 2),
        // Lena talks 40-80 s (Speaker 3), you speak 80-90 s.
        let rows = [
            ("a", 0.0, 10.0, "Speaker 1"),
            ("b", 12.0, 20.0, "Speaker 2"),
            ("c", 22.0, 38.0, "Speaker 1"),
            ("d", 42.0, 60.0, "Speaker 3"),
            ("e", 62.0, 78.0, "Speaker 3"),
            ("f", 80.0, 90.0, "You"),
        ];
        for (id, a, b, who) in rows {
            sqlx::query("INSERT INTO transcripts (id, meeting_id, transcript, timestamp, audio_start_time, audio_end_time, speaker) VALUES (?, 'm', 'x', 't', ?, ?, ?)")
                .bind(id).bind(a).bind(b).bind(who).execute(&pool).await.unwrap();
        }
        let e = |a: f64, b: f64, label: &str, v: Vec<f32>| voices::Entry { t0: a, t1: b, label: label.into(), emb: v };
        let journal = voices::Journal {
            model: "test-model".into(),
            entries: vec![
                e(0.0, 10.0, "Speaker 1", unit8(0, 0.05)),
                e(12.0, 20.0, "Speaker 2", unit8(0, 0.09)),
                e(22.0, 38.0, "Speaker 1", unit8(0, 0.07)),
                e(42.0, 60.0, "Speaker 3", unit8(4, 0.05)),
                e(62.0, 78.0, "Speaker 3", unit8(4, 0.08)),
            ],
        };
        voices::write_journal(&dir, &journal);
        std::fs::write(dir.join(voices::ROSTER_FILE), r#"{"names":["Ana Park","Cara Diaz","Alex Morgan"]}"#).unwrap();
        let spans = vec![
            Span { start: 0.0, end: 38.0, name: "Ana Park".into() },
            Span { start: 40.0, end: 78.0, name: "Cara Diaz".into() },
            Span { start: 80.0, end: 90.0, name: "Alex Morgan".into() },
        ];
        std::fs::write(dir.join(FILE), serde_json::to_vec(&spans).unwrap()).unwrap();

        // keep the test from touching the real saved voices
        std::env::set_var("HOME", &dir);
        let changed = apply(&pool, "m", &dir, &HashSet::new()).await;
        assert!(changed > 0);

        let who: HashMap<String, String> = sqlx::query("SELECT id, speaker FROM transcripts")
            .fetch_all(&pool)
            .await
            .unwrap()
            .iter()
            .map(|r| (r.get::<String, _>("id"), r.get::<String, _>("speaker")))
            .collect();
        assert_eq!(who["a"], "Ana Park");
        assert_eq!(who["b"], "Ana Park", "the split voice is rejoined");
        assert_eq!(who["c"], "Ana Park");
        assert_eq!(who["d"], "Cara Diaz");
        assert_eq!(who["e"], "Cara Diaz");
        assert_eq!(who["f"], "You", "your own lines are left alone");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Manual check against a live call (needs Accessibility for the terminal):
/// `cargo test --lib live_meet_probe -- --ignored --nocapture`
#[cfg(test)]
mod live_probe {
    use super::*;

    #[test]
    fn webinar_needs_stable_identity_across_the_turn() {
        let mut samples = VecDeque::from([(1., "Dana".into()), (1.5, "Dana".into()), (2., "Dana".into())]);
        assert_eq!(stable_webinar(&samples, 1., 2.), Some("Dana"));
        assert_eq!(stable_webinar(&samples, 1., 4.), None);
        samples[1].1 = "Sam".into();
        assert_eq!(stable_webinar(&samples, 1., 2.), None);
    }

    #[test]
    #[ignore = "requires an active local Zoom webinar"]
    fn live_webinar_probe() {
        let mut observer = SpeakerObserver::default();
        let mut samples = VecDeque::new();
        let start = Instant::now();
        for _ in 0..6 {
            let observed = read_speaker_observation(&mut observer).expect("no active call");
            let name = observed.webinar.expect("no sole presenter");
            assert!(observed.speaking.is_empty());
            samples.push_back((start.elapsed().as_secs_f64(),name));
            std::thread::sleep(FAST);
        }
        let candidate = stable_webinar(&samples, samples[0].0, samples[5].0).expect("unstable presenter");
        with_live(|l| l.webinar = samples.clone());
        assert_eq!(webinar_remote(samples[1].0, samples[4].0), Some(format!("{candidate} (likely)")));
        assert!(std::env::var("GRAPHITE_EXPECT_PRESENTER").is_ok_and(|name| name == candidate));
    }

    #[test]
    #[ignore]
    fn live_meet_probe() {
        let pid = ax::find_pid(CallApp::Chrome);
        println!("chrome pid: {pid:?}");
        let Some(pid) = pid else { return };
        let t = Instant::now();
        let windows = ax::snapshot_windows(pid, true, &Limits::poll());
        println!("windows: {} in {:?}, nodes: {:?}", windows.len(), t.elapsed(), windows.iter().map(|w| w.count()).collect::<Vec<_>>());
        for w in &windows {
            println!("  window role={} title={:?} meet_page={}", w.role, w.title, meet::meet_page(w).is_some());
        }
        for w in &windows {
            if let Some(page) = meet::meet_page(w) {
                println!("  share: {:?}", meet::detect(w));
                let tiles = active::meet_tiles(page);
                println!("  tiles: {}", tiles.len());
                if let Some(sh) = meet::detect(w) {
                    println!("  stage {:?}\n  region {:?}", sh.stage, active::without_tile_strip(sh.stage, &tiles));
                }
                for t in &tiles {
                    println!("    {:30} self={} classes={} v5h6Xc={} Oaajhc={}", t.name, t.is_self, t.classes.len(), t.classes.contains("v5h6Xc"), t.classes.contains("Oaajhc"));
                }
            }
        }
        let mut observer = SpeakerObserver::default();
        live_reset();
        let started = Instant::now();
        let mut last = None;
        for round in 0..6 {
            if let Some(o) = read_speaker_observation(&mut observer) {
                let t = started.elapsed().as_secs_f64();
                if o.group { with_live(|l| l.pair.group = true); }
                let who = live_publish(t, &o.speaking, &o.self_labels, &o.roster, o.meet);
                println!("round {round}: speaking={who:?} roster={} own={:?} pair={:?}", o.roster.len(),o.self_labels,last.and_then(|prev| meet_pair_remote(prev, t)));
                last = Some(t);
            } else {
                println!("round {round}: no call found");
            }
            std::thread::sleep(Duration::from_millis(700));
        }
    }
}
