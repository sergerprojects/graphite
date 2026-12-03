//! Keep the recognized text intact while splitting it at timestamped speaker handoffs.

const TOKEN_FRAME: f64 = 0.08;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Speaker {
    You,
    Remote(Option<String>),
    Unknown,
}

#[derive(Debug, PartialEq)]
pub(super) struct Turn<'a> {
    pub text: &'a str,
    pub start: f64,
    pub end: f64,
    pub speaker: Speaker,
}

struct Word {
    offset: usize,
    start: f64,
    last_token: f64,
}

/// Bind token timestamps back to the engine's final transcript. The original text stays
/// authoritative for punctuation/spacing. A mismatch leaves the whole transcript intact.
fn timed_words(text: &str, tokens: &[String], timestamps: &[f32], duration: f64) -> Option<Vec<Word>> {
    if tokens.len() != timestamps.len() || duration <= 0.0 || timestamps.iter().any(|t| {
        !t.is_finite() || *t < 0.0 || f64::from(*t) > duration + TOKEN_FRAME
    }) || timestamps.windows(2).any(|pair| pair[0] > pair[1]) {
        return None;
    }
    let last_sample = (duration - 1.0 / 16_000.0).max(0.0);
    let mut decoded = tokens.iter().zip(timestamps).flat_map(|(token, ts)| {
        token.chars().filter(|c| !c.is_whitespace()).map(move |c| (c, f64::from(*ts).min(last_sample)))
    });
    let mut words: Vec<Word> = Vec::new();
    let mut at_word_start = true;
    for (offset, ch) in text.char_indices() {
        if ch.is_whitespace() {
            at_word_start = true;
            continue;
        }
        let (actual, time) = decoded.next()?;
        if actual != ch {
            return None;
        }
        if at_word_start {
            words.push(Word { offset, start: time, last_token: time });
            at_word_start = false;
        } else if let Some(word) = words.last_mut() {
            word.last_token = time;
        }
    }
    if decoded.next().is_some() || words.is_empty() {
        return None;
    }
    Some(words)
}

pub(super) fn split_turns<'a>(
    text: &'a str,
    timing: Option<(&[String], &[f32])>,
    start: f64,
    duration: f64,
    mut classify: impl FnMut(f64, f64) -> Speaker,
) -> Vec<Turn<'a>> {
    let Some(words) = timing.and_then(|(tokens, timestamps)| timed_words(text, tokens, timestamps, duration)) else {
        return vec![Turn { text, start, end: start + duration, speaker: classify(start, start + duration) }];
    };

    let mut groups: Vec<(usize, f64, f64, Speaker)> = Vec::new();
    let mut i = 0;
    while let Some(word) = words.get(i) {
        // Same-frame words share evidence; there is no time information to split them.
        let mut next = i + 1;
        let mut last_token = word.last_token;
        while words.get(next).is_some_and(|other| other.start == word.start) {
            last_token = last_token.max(words[next].last_token);
            next += 1;
        }
        let end = (last_token + TOKEN_FRAME).min(words.get(next).map_or(duration, |w| w.start));
        let speaker = classify(start + word.start, start + end);
        if let Some(group) = groups.last_mut().filter(|group| group.3 == speaker) {
            group.2 = end;
        } else {
            groups.push((word.offset, word.start, end, speaker));
        }
        i = next;
    }

    // Preserve the old clip bounds for a uniform result, which can be re-embedded
    // with all of its context and used for playback.
    if groups.len() == 1 {
        return vec![Turn { text, start, end: start + duration, speaker: groups.remove(0).3 }];
    }
    groups.iter().enumerate().map(|(i, (offset, from, through, speaker))| {
        let next = groups.get(i + 1);
        let next_offset = next.map_or(text.len(), |g| g.0);
        let end = next.map_or(*through, |g| through.min(g.1));
        Turn { text: text[*offset..next_offset].trim_end(), start: start + from, end: start + end, speaker: speaker.clone() }
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn separates_quick_remote_to_local_reply_without_losing_punctuation() {
        let tokens = tokens(&[" Sor", "ry", " ,", " Chris", " No", " problem", "."]);
        let times = [0.16, 0.23, 0.28, 0.38, 0.72, 0.88, 1.05];
        let turns = split_turns("Sorry, Chris No problem.", Some((&tokens, &times)), 10.0, 1.30, |start, _| {
            if start < 10.60 { Speaker::Remote(Some("Ana".into())) } else { Speaker::You }
        });
        assert_eq!(turns.iter().map(|t| t.text).collect::<Vec<_>>(), vec!["Sorry, Chris", "No problem."]);
        assert_eq!(turns[0].speaker, Speaker::Remote(Some("Ana".into())));
        assert_eq!(turns[1].speaker, Speaker::You);
        assert!(turns[0].end <= turns[1].start);
    }

    #[test]
    fn splits_remote_handoff_and_keeps_an_ambiguous_word() {
        let tokens = tokens(&[" Good", "bye", " thanks", " See", " you"]);
        let times = [0.10, 0.20, 0.47, 0.66, 0.80];
        let turns = split_turns("Goodbye thanks See you", Some((&tokens, &times)), 0.0, 1.0, |start, end| {
            if end < 0.40 { Speaker::Remote(Some("Ana".into())) }
            else if start > 0.6 { Speaker::Remote(Some("Ben".into())) }
            else { Speaker::Unknown }
        });
        assert_eq!(turns.iter().map(|t| t.text).collect::<Vec<_>>(), vec!["Goodbye", "thanks", "See you"]);
        assert_eq!(turns[1].speaker, Speaker::Unknown);
        assert_eq!(turns[2].speaker, Speaker::Remote(Some("Ben".into())));
    }

    #[test]
    fn same_frame_words_never_create_a_zero_duration_turn() {
        let tokens = tokens(&[" Talk", " back", " now"]);
        let times = [0.1, 0.1, 0.5];
        let turns = split_turns("Talk back now", Some((&tokens, &times)), 0.0, 0.7, |start, _| {
            if start < 0.3 { Speaker::Unknown } else { Speaker::You }
        });
        assert_eq!(turns.iter().map(|t| t.text).collect::<Vec<_>>(), vec!["Talk back", "now"]);
        assert!(turns.iter().all(|t| t.start < t.end));
    }

    #[test]
    fn preserves_all_text_when_token_timing_is_missing_or_unusable() {
        let tokens = tokens(&["different"]);
        let text = "Café, no problem.";
        let turns = split_turns(text, Some((&tokens, &[0.1])), 0.0, 2.0, |_, _| Speaker::Unknown);
        assert_eq!(turns, vec![Turn { text, start: 0.0, end: 2.0, speaker: Speaker::Unknown }]);
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires local Parakeet model and a fictional mono 16kHz handoff fixture"]
fn live_parakeet_handoff_fixture() {
    use crate::audio::{recording_state::AudioSourceWindow, AudioChunk, RecordingDeviceType};
    use std::path::PathBuf;
    let audio_path = PathBuf::from(std::env::var_os("GRAPHITE_HANDOFF_WAV").expect("GRAPHITE_HANDOFF_WAV"));
    let model_path = PathBuf::from(std::env::var_os("GRAPHITE_HANDOFF_MODELS").expect("GRAPHITE_HANDOFF_MODELS"));
    let boundary: f64 = std::env::var("GRAPHITE_HANDOFF_BOUNDARY").expect("GRAPHITE_HANDOFF_BOUNDARY").parse().unwrap();
    let audio = crate::audio::decoder::decode_audio_file(&audio_path).unwrap();
    assert_eq!((audio.sample_rate, audio.channels), (16_000, 1));
    assert!(boundary > 0.0 && boundary < audio.duration_seconds);
    let mut model = crate::parakeet_engine::ParakeetModel::new(model_path, true).unwrap();
    let recognition = model.transcribe_samples(audio.samples).unwrap();
    let text = recognition.text.trim();
    // Recreate known source envelopes for the alternating synthetic voices. This exercises
    // the same interval classifier as the native live path without any mic permissions.
    let chunk = AudioChunk {
        data: Vec::new(),
        timestamp: 0.0,
        sample_rate: 16_000,
        chunk_id: 0,
        device_type: RecordingDeviceType::System,
        source_windows: vec![
            AudioSourceWindow { start: 0.0, end: boundary, mic_energy: 0.0, system_energy: 0.1 },
            AudioSourceWindow { start: boundary, end: audio.duration_seconds, mic_energy: 0.1, system_energy: 0.0 },
        ],
    };
    let turns = split_turns(text, Some((&recognition.tokens, &recognition.timestamps)), 0.0, audio.duration_seconds,
        |start, end| match chunk.source_for_interval(start, end) {
            Some(RecordingDeviceType::System) => Speaker::Remote(Some("Fixture guest".into())),
            Some(RecordingDeviceType::Microphone) => Speaker::You,
            None => Speaker::Unknown,
        });
    assert_eq!(turns.len(), 2, "{}", text);
    assert_eq!(turns[0].speaker, Speaker::Remote(Some("Fixture guest".into())));
    assert_eq!(turns[1].speaker, Speaker::You);
    assert!(turns[0].text.to_lowercase().contains("check the fixture"), "{}", turns[0].text);
    assert!(turns[1].text.to_lowercase().contains("review it tomorrow"), "{}", turns[1].text);
    assert_eq!(turns.iter().map(|t| t.text).collect::<Vec<_>>().join(" "), text);
}
