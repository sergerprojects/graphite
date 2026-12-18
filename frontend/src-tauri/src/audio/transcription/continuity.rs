//! Resolve one VAD clip before emitting rows. Token times locate possible
//! handoffs. They are not independent measurements of speaker identity.
use super::turns::{Speaker, Turn};
use crate::audio::{recording_state::IntervalSource, AudioChunk};
use crate::capture::names::TurnMarker;

const PAUSE: f64 = 0.75;
const MIN_HANDOFF: f64 = 0.10;
const MAX_HOLE: f64 = 1.0;

// Look past the token edges: an 80 ms "yes" may be part of a much longer
// mic run. Protect sustained competing audio, including simultaneous voices.
fn competing_input(chunk: &AudioChunk, start: f64, end: f64) -> bool {
    if chunk.source_windows.is_empty() {
        return true;
    }
    let mut run = 0.;
    let mut last = f64::NEG_INFINITY;
    let first = chunk
        .source_windows
        .partition_point(|w| w.end <= start - MIN_HANDOFF);
    for w in chunk.source_windows[first..]
        .iter()
        .take_while(|w| w.start < end + MIN_HANDOFF)
    {
        if w.mic_energy < 1e-8 || w.system_energy > 2.5 * w.mic_energy {
            run = 0.;
            continue;
        }
        if w.start > last + 0.001 {
            run = 0.;
        }
        last = w.end;
        run += w.end - w.start;
        if run >= MIN_HANDOFF && last > start && last - run < end - 1e-6 {
            return true;
        }
    }
    false
}

fn boundary(row: &Turn<'_>) -> bool {
    let text = row
        .text
        .trim_matches(|c: char| !c.is_alphanumeric())
        .to_ascii_lowercase();
    matches!(
        text.as_str(),
        "yes"
            | "no"
            | "right"
            | "yeah"
            | "yep"
            | "okay"
            | "ok"
            | "uh"
            | "thanks"
            | "sure"
            | "exactly"
            | "agreed"
            | "mm-hmm"
    )
}

// A candidate run needs a single marker throughout, actual remote speech,
// and no mic handoff. An unobserved or disputed marker ends propagation.
fn resolve(
    rows: &mut [Turn<'_>],
    mut marker: impl FnMut(f64, f64) -> TurnMarker,
    mut competing: impl FnMut(f64, f64) -> bool,
) {
    let mut i = 0;
    while i < rows.len() {
        let TurnMarker::Name(name) = marker(rows[i].start, rows[i].end) else {
            i += 1;
            continue;
        };
        let mut j = i;
        let mut anchors = Vec::new();
        while j < rows.len() {
            let r = &rows[j];
            if j > i
                && (r.start - rows[j - 1].end > PAUSE
                    || r.start < rows[j - 1].end
                    || r.end - rows[i].start > 12.
                    || !matches!(marker(rows[i].start, r.end), TurnMarker::Name(n) if n == name))
            {
                break;
            }
            match &r.speaker {
                Speaker::Remote(Some(n)) if *n != name => break,
                Speaker::Remote(_) => anchors.push(j),
                _ if boundary(r)
                    || r.end - r.start > MAX_HOLE
                    || (r.speaker == Speaker::You && r.end - r.start >= MIN_HANDOFF)
                    || competing(r.start, r.end) =>
                {
                    break
                }
                _ => {}
            }
            j += 1;
        }
        if let (Some(&first), Some(&last)) = (anchors.first(), anchors.last()) {
            // Seed only from observed remote evidence, never a name alone.
            // Require anchors on BOTH sides of a microphone spike.
            for k in i..j {
                let r = &rows[k];
                if r.speaker == Speaker::You && (k <= first || k >= last) {
                    continue;
                }
                if anchors
                    .iter()
                    .any(|&a| (rows[a].start - r.end).max(r.start - rows[a].end) <= PAUSE)
                {
                    rows[k].speaker = Speaker::Remote(Some(name.clone()));
                }
            }
        }
        i = j.max(i + 1);
    }
}

pub(super) fn continuous_turns<'a>(
    text: &'a str,
    mut rows: Vec<Turn<'a>>,
    chunk: &AudioChunk,
    mut marker: impl FnMut(f64, f64) -> TurnMarker,
) -> Vec<Turn<'a>> {
    if rows.len() < 2 {
        return rows;
    }
    // With no names available, let the voice model hear a full stretch of
    // system speech. Never concatenate unrelated clips or cross an overlap.
    let start = rows[0].start;
    let end = rows.last().unwrap().end;
    if rows.iter().any(|r| r.speaker == Speaker::Remote(None))
        && rows
            .iter()
            .all(|r| matches!(r.speaker, Speaker::Remote(None) | Speaker::Unknown))
        && rows
            .windows(2)
            .all(|w| w[1].start >= w[0].end && w[1].start - w[0].end <= PAUSE)
        && chunk.interval_source(start, end) == IntervalSource::System
        && !competing_input(chunk, start, end)
        && marker(start, end) == TurnMarker::Unobserved
        && rows
            .iter()
            .all(|r| marker(r.start, r.end) == TurnMarker::Unobserved)
    {
        return vec![Turn {
            text,
            start,
            end,
            speaker: Speaker::Remote(None),
        }];
    }
    resolve(&mut rows, marker, |a, b| competing_input(chunk, a, b));
    let mut out: Vec<Turn<'a>> = Vec::new();
    for row in rows {
        if let Some(prev) = out.last_mut().filter(|p| {
            p.speaker == row.speaker
                && row.start >= p.end
                && row.start - p.end <= PAUSE
                && matches!(p.speaker, Speaker::Remote(_))
        }) {
            // Both slices originate in the recognizer's original string.
            let start = prev.text.as_ptr() as usize - text.as_ptr() as usize;
            let end = row.text.as_ptr() as usize - text.as_ptr() as usize + row.text.len();
            prev.text = &text[start..end];
            prev.end = row.end;
        } else {
            out.push(row);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::{recording_state::AudioSourceWindow, RecordingDeviceType};

    fn clip(mic_end: f64) -> AudioChunk {
        let source_windows = (0..50)
            .map(|i| {
                let start = i as f64 / 25.;
                let mic = start >= 0.8 && start < mic_end;
                AudioSourceWindow {
                    start,
                    end: start + 0.04,
                    mic_energy: if mic { 0.1 } else { 0.0 },
                    system_energy: if mic { 0. } else { 0.1 },
                }
            })
            .collect();
        AudioChunk {
            data: vec![],
            sample_rate: 16000,
            timestamp: 0.,
            chunk_id: 0,
            device_type: RecordingDeviceType::System,
            source_windows,
        }
    }
    fn named() -> Speaker {
        Speaker::Remote(Some("Sam".into()))
    }
    fn stable(_: f64, _: f64) -> TurnMarker {
        TurnMarker::Name("Sam".into())
    }
    const TEXT: &str = "We plan to ship tomorrow.";
    fn fixture() -> Vec<Turn<'static>> {
        vec![
            Turn {
                text: &TEXT[..7],
                start: 0.,
                end: 0.72,
                speaker: named(),
            },
            Turn {
                text: &TEXT[8..10],
                start: 0.80,
                end: 0.88,
                speaker: Speaker::You,
            },
            Turn {
                text: &TEXT[11..15],
                start: 1.,
                end: 1.28,
                speaker: named(),
            },
            Turn {
                text: &TEXT[16..],
                start: 1.36,
                end: 1.92,
                speaker: Speaker::Unknown,
            },
        ]
    }

    #[test]
    fn marker_and_remote_anchors_recover_a_frame_and_keep_exact_text() {
        let out = continuous_turns(TEXT, fixture(), &clip(0.88), stable);
        assert_eq!(
            out,
            vec![Turn {
                text: TEXT,
                start: 0.,
                end: 1.92,
                speaker: named()
            }]
        );
    }
    #[test]
    fn mic_handoff_overlap_and_missing_evidence_are_protected() {
        let mut mixed = clip(1.0);
        for w in &mut mixed.source_windows {
            w.system_energy = 0.1;
        }
        let mut empty = clip(0.);
        empty.source_windows.clear();
        for chunk in [clip(1.0), mixed, empty] {
            let out = continuous_turns(TEXT, fixture(), &chunk, stable);
            assert_eq!(out[1].speaker, Speaker::You);
        }
        let mut words = fixture();
        words[1].text = "Yeah.";
        resolve(&mut words, stable, |_, _| false);
        assert_eq!(words[1].speaker, Speaker::You);
    }
    #[test]
    fn no_guess_at_switch_pause_or_disputed_marker() {
        for gap in [0., 1.] {
            let mut rows = fixture();
            rows[2].start += gap;
            rows[2].end += gap;
            resolve(
                &mut rows,
                |_, end| {
                    if gap == 0. && end >= 1. {
                        TurnMarker::Ambiguous
                    } else {
                        stable(0., 0.)
                    }
                },
                |_, _| false,
            );
            assert_eq!(rows[1].speaker, Speaker::You);
        }
        let mut rows = fixture();
        rows[2].speaker = Speaker::Remote(Some("Lee".into()));
        resolve(&mut rows, stable, |_, _| false);
        assert_eq!(rows[1].speaker, Speaker::You);
    }
    #[test]
    fn clean_unnamed_audio_reaches_voice_model_as_one_clip() {
        let mut rows = fixture();
        for r in &mut rows {
            r.speaker = if r.speaker == named() {
                Speaker::Remote(None)
            } else {
                Speaker::Unknown
            };
        }
        let out = continuous_turns(TEXT, rows, &clip(0.), |_, _| TurnMarker::Unobserved);
        assert_eq!(
            out,
            vec![Turn {
                text: TEXT,
                start: 0.,
                end: 1.92,
                speaker: Speaker::Remote(None)
            }]
        );
    }
}

/// Evaluate attribution without loading raw audio or writing meeting data.
/// Stored rows lack the mic envelope and chunk boundaries. Treat every
/// historical mic tag as protected and report coverage, not accuracy.
#[cfg(test)]
#[test]
#[ignore = "set GRAPHITE_REPLAY_DIR to a local sidecar directory"]
fn replay_continuity() {
    let dir = std::path::PathBuf::from(std::env::var_os("GRAPHITE_REPLAY_DIR").unwrap());
    let load = |file: &str| {
        serde_json::from_slice::<serde_json::Value>(&std::fs::read(dir.join(file)).unwrap())
            .unwrap()
    };
    let transcript = load("transcripts.json");
    let spans = load("active_speakers.json");
    let mut rows: Vec<_> = transcript["segments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| Turn {
            text: r["text"].as_str().unwrap(),
            start: r["audio_start_time"].as_f64().unwrap(),
            end: r["audio_end_time"].as_f64().unwrap(),
            speaker: match r["speaker"].as_str().unwrap_or("") {
                "You" => Speaker::You,
                "Others" => Speaker::Remote(None),
                "" | "Unknown speaker" => Speaker::Unknown,
                n => Speaker::Remote(Some(n.to_owned())),
            },
        })
        .collect();
    rows.sort_by(|a, b| a.start.total_cmp(&b.start));
    let original: Vec<_> = rows.iter().map(|r| r.speaker.clone()).collect();
    resolve(
        &mut rows,
        |start, end| {
            let mut active = spans.as_array().unwrap().iter().filter(|s| {
                s["start"].as_f64().unwrap() < end && s["end"].as_f64().unwrap() > start
            });
            let Some(s) = active.next() else {
                return TurnMarker::Unobserved;
            };
            if active.next().is_some()
                || s["start"].as_f64().unwrap() > start
                || s["end"].as_f64().unwrap() < end
            {
                return TurnMarker::Ambiguous;
            }
            match s["name"].as_str().unwrap() {
                "" | "You" => TurnMarker::Ambiguous,
                n => TurnMarker::Name(n.into()),
            }
        },
        |a, b| {
            transcript["segments"].as_array().unwrap().iter().any(|r| {
                r["speaker"] == "You"
                    && r["audio_start_time"].as_f64() == Some(a)
                    && r["audio_end_time"].as_f64() == Some(b)
            })
        },
    );
    let mut improved = 0;
    for (r, s) in rows.iter().zip(original) {
        if r.speaker != s {
            assert!(matches!(s, Speaker::Unknown | Speaker::Remote(None)));
            improved += 1;
        }
    }
    println!("rows={} additional named fragments={improved}", rows.len());
}
