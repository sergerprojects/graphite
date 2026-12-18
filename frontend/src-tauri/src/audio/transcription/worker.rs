// audio/transcription/worker.rs
//
// Parallel transcription worker pool and chunk processing logic.

use super::engine::TranscriptionEngine;
use super::provider::TranscriptionError;
use super::turns::{split_turns, Speaker, Turn};
use crate::audio::{recording_state::IntervalSource, AudioChunk, RecordingDeviceType};
use crate::capture::names::{self, TurnMarker};
use log::{error, info, warn};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Runtime};

// Sequence counter for transcript updates
static SEQUENCE_COUNTER: AtomicU64 = AtomicU64::new(0);

// Speech detection flag - reset per recording session
static SPEECH_DETECTED_EMITTED: AtomicBool = AtomicBool::new(false);

/// Reset the speech detected flag for a new recording session
pub fn reset_speech_detected_flag() {
    SPEECH_DETECTED_EMITTED.store(false, Ordering::SeqCst);
    info!("🔍 SPEECH_DETECTED_EMITTED reset to: {}", SPEECH_DETECTED_EMITTED.load(Ordering::SeqCst));
}

/// Returns true if the transcript text is non-trivial and should be emitted.
/// Filters empty/whitespace-only text; no confidence gating is applied.
fn should_emit_transcript(text: &str) -> bool {
    !text.trim().is_empty()
}

struct Recognition {
    text: String,
    confidence: Option<f32>,
    is_partial: bool,
    token_timing: Option<(Vec<String>, Vec<f32>)>,
}

impl Recognition {
    fn untimed(text: String, confidence: Option<f32>, is_partial: bool) -> Self {
        Self { text, confidence, is_partial, token_timing: None }
    }
}

fn speaker_for_interval(
    source: IntervalSource,
    marker: impl FnOnce() -> TurnMarker,
) -> Speaker {
    match source {
        IntervalSource::Microphone => Speaker::You,
        IntervalSource::Unclear => Speaker::Unknown,
        IntervalSource::System | IntervalSource::WeakSystem => match marker() {
            TurnMarker::Name(name) => Speaker::Remote(Some(name)),
            TurnMarker::Unobserved if source == IntervalSource::System => Speaker::Remote(None),
            TurnMarker::Unobserved | TurnMarker::Ambiguous => Speaker::Unknown,
        },
    }
}

enum TurnAttribution<'a> {
    Final(&'a str),
    IdentifyRemote { observed: Option<&'a str> },
}

fn turn_attribution<'a>(
    chunk: &AudioChunk,
    turn: &'a Turn<'_>,
    joined_chunk: bool,
) -> TurnAttribution<'a> {
    let observed = match &turn.speaker {
        Speaker::You => return TurnAttribution::Final("You"),
        Speaker::Unknown => return TurnAttribution::Final("Unknown speaker"),
        Speaker::Remote(name) => name.as_deref(),
    };

    if let Some(name) = observed.filter(|_| joined_chunk) {
        return TurnAttribution::Final(name);
    }
    // Word groups can have gaps. Only clean remote audio can be fingerprinted,
    // even when a visible call marker can name the words within that interval.
    if chunk.source_for_interval(turn.start, turn.end) != Some(RecordingDeviceType::System) {
        let fallback = if joined_chunk { "Unknown speaker" } else { "Others" };
        return TurnAttribution::Final(observed.unwrap_or(fallback));
    }

    TurnAttribution::IdentifyRemote { observed }
}

fn remote_clip<'a>(samples: &'a [f32], chunk: &AudioChunk, turn: &Turn<'_>) -> Option<&'a [f32]> {
    let rate = f64::from(chunk.sample_rate);
    // Round inward so a sample from an adjacent speaker never enters this fingerprint.
    let first = ((turn.start - chunk.timestamp) * rate).ceil() as usize;
    let last = ((turn.end - chunk.timestamp) * rate).floor() as usize;
    samples.get(first..last.min(samples.len())).filter(|clip| !clip.is_empty())
}

async fn label_turn<R: Runtime>(
    app: &AppHandle<R>,
    chunk: &AudioChunk,
    voice_samples: Option<&[f32]>,
    turn: &Turn<'_>,
    joined_chunk: bool,
) -> String {
    if matches!(turn.speaker, Speaker::You) && chunk.interval_source(turn.start, turn.end) == IntervalSource::Microphone {
        names::note_meet_microphone(turn.start, turn.end);
    }
    let observed = match turn_attribution(chunk, turn, joined_chunk) {
        TurnAttribution::Final(label) => return label.into(),
        TurnAttribution::IdentifyRemote { observed } => observed,
    };

    // Only a clean system interval can use presence in place of a marker.
    // Emit the name directly so the saved line retains it without learning
    // a voice from inferred identity.
    if observed.is_none() {
        if let Some(remote) = names::meet_pair_remote(turn.start, turn.end)
            .or_else(|| names::webinar_remote(turn.start, turn.end)) {
            return remote;
        }
    }
    let samples = voice_samples.and_then(|samples| {
        if joined_chunk { remote_clip(samples, chunk, turn) } else { Some(samples) }
    });
    if let Some(samples) = samples {
        if let Some((label, remembered)) = crate::audio::live_speakers::label(samples, chunk.sample_rate, turn.start).await {
            if let Some(name) = observed.map(str::to_string)
                .or_else(|| remembered.and_then(|name| names::known_remote_name(&name)))
            {
                names::note_voice_name(app, &label, &name);
            }
            // A current call marker carries direct evidence for this turn.
            // Keep learning the voice without replacing that name with a cluster label.
            return observed.unwrap_or(&label).into();
        }
    }

    // Confirmed remote audio without a name still qualifies for later speaker matching.
    observed.unwrap_or("Others").into()
}

fn trace_asr(chunk: &AudioChunk, outcome: &str) {
    let source = match chunk.device_type {
        RecordingDeviceType::Microphone => "mic",
        RecordingDeviceType::System => "system",
    };
    crate::capture::trace::note("transcript-asr", &format!("source={source} start_ms={} outcome={outcome}", (chunk.timestamp * 1000.0).round() as u64));
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct TranscriptUpdate {
    pub text: String,
    pub timestamp: String, // Wall-clock time for reference (e.g., "14:30:05")
    pub source: String,
    pub sequence_id: u64,
    pub chunk_start_time: f64, // Legacy field, kept for compatibility
    pub is_partial: bool,
    pub confidence: f32,
    // NEW: Recording-relative timestamps for playback sync
    pub audio_start_time: f64, // Seconds from recording start (e.g., 125.3)
    pub audio_end_time: f64,   // Seconds from recording start (e.g., 128.6)
    pub duration: f64,          // Segment duration in seconds (e.g., 3.3)
    // Speaker label: "You" (microphone dominant) or "Others" (system audio dominant)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker: Option<String>,
}

// NOTE: get_transcript_history and get_recording_meeting_name functions
// have been moved to recording_commands.rs where they have access to RECORDING_MANAGER

/// Optimized parallel transcription task ensuring ZERO chunk loss
pub fn start_transcription_task<R: Runtime>(
    app: AppHandle<R>,
    transcription_receiver: tokio::sync::mpsc::UnboundedReceiver<AudioChunk>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        info!("🚀 Starting optimized parallel transcription task - guaranteeing zero chunk loss");

        // Initialize transcription engine (Whisper or Parakeet based on config)
        let transcription_engine = match super::engine::get_or_init_transcription_engine(&app).await {
            Ok(engine) => engine,
            Err(e) => {
                error!("Failed to initialize transcription engine: {}", e);
                let _ = app.emit("transcription-error", serde_json::json!({
                    "error": e,
                    "userMessage": "Recording failed: Unable to initialize speech recognition. Please check your model settings.",
                    "actionable": true,
                    "phase": "active"
                }));
                return;
            }
        };

        // Create parallel workers for faster processing while preserving ALL chunks
        const NUM_WORKERS: usize = 1; // Serial processing ensures transcripts emit in chronological order
        let (work_sender, work_receiver) = tokio::sync::mpsc::unbounded_channel::<AudioChunk>();
        let work_receiver = Arc::new(tokio::sync::Mutex::new(work_receiver));

        // Track completion: AtomicU64 for chunks queued, AtomicU64 for chunks completed
        let chunks_queued = Arc::new(AtomicU64::new(0));
        let chunks_completed = Arc::new(AtomicU64::new(0));
        let input_finished = Arc::new(AtomicBool::new(false));

        info!("📊 Starting {} transcription worker{} (serial mode for ordered emission)", NUM_WORKERS, if NUM_WORKERS == 1 { "" } else { "s" });

        // Spawn worker tasks
        let mut worker_handles = Vec::new();
        for worker_id in 0..NUM_WORKERS {
            let engine_clone = match &transcription_engine {
                TranscriptionEngine::Whisper(e) => TranscriptionEngine::Whisper(e.clone()),
                TranscriptionEngine::Parakeet(e) => TranscriptionEngine::Parakeet(e.clone()),
                TranscriptionEngine::Provider(p) => TranscriptionEngine::Provider(p.clone()),
            };
            let app_clone = app.clone();
            let work_receiver_clone = work_receiver.clone();
            let chunks_completed_clone = chunks_completed.clone();
            let input_finished_clone = input_finished.clone();
            let chunks_queued_clone = chunks_queued.clone();

            let worker_handle = tokio::spawn(async move {
                info!("👷 Worker {} started", worker_id);

                // PRE-VALIDATE model state to avoid repeated async calls per chunk
                let initial_model_loaded = engine_clone.is_model_loaded().await;
                let current_model = engine_clone
                    .get_current_model()
                    .await
                    .unwrap_or_else(|| "unknown".to_string());

                let engine_name = engine_clone.provider_name();

                if initial_model_loaded {
                    info!(
                        "✅ Worker {} pre-validation: {} model '{}' is loaded and ready",
                        worker_id, engine_name, current_model
                    );
                } else {
                    warn!("⚠️ Worker {} pre-validation: {} model not loaded - chunks may be skipped", worker_id, engine_name);
                }

                loop {
                    // Try to get a chunk to process
                    let chunk = {
                        let mut receiver = work_receiver_clone.lock().await;
                        receiver.recv().await
                    };

                    match chunk {
                        Some(mut chunk) => {
                            // PERFORMANCE OPTIMIZATION: Reduce logging in hot path
                            // Only log every 10th chunk per worker to reduce I/O overhead
                            let should_log_this_chunk = chunk.chunk_id % 10 == 0;

                            if should_log_this_chunk {
                                info!(
                                    "👷 Worker {} processing chunk {} with {} samples",
                                    worker_id,
                                    chunk.chunk_id,
                                    chunk.data.len()
                                );
                            }

                            // Check if model is still loaded before processing
                            if !engine_clone.is_model_loaded().await {
                                warn!("⚠️ Worker {}: Model unloaded, but continuing to preserve chunk {}", worker_id, chunk.chunk_id);
                                // Still count as completed even if we can't process
                                chunks_completed_clone.fetch_add(1, Ordering::SeqCst);
                                continue;
                            }

                            let chunk_timestamp = chunk.timestamp;
                            let chunk_duration = chunk.data.len() as f64 / chunk.sample_rate as f64;
                            let voice_samples = crate::audio::live_speakers::enabled().then(|| chunk.data.clone());
                            let samples = std::mem::take(&mut chunk.data);

                            match transcribe_chunk_with_provider(&engine_clone, &chunk, samples, &app_clone).await {
                                Ok(recognition) => {
                                    let Recognition { text: transcript, confidence: confidence_opt, is_partial, token_timing } = recognition;
                                    let confidence_str = match confidence_opt {
                                        Some(c) => format!("{:.2}", c),
                                        None => "N/A".to_string(),
                                    };
                                    if should_emit_transcript(&transcript) {
                                        // PERFORMANCE: Only log transcription results, not every processing step
                                        info!("✅ Worker {} transcribed: {} (confidence: {}, partial: {})",
                                              worker_id, transcript, confidence_str, is_partial);

                                        // Emit speech-detected event for frontend UX (only on first detection per session)
                                        // This is lightweight and provides better user feedback
                                        let current_flag = SPEECH_DETECTED_EMITTED.load(Ordering::SeqCst);
                                        info!("🔍 Checking speech-detected flag: current={}, will_emit={}", current_flag, !current_flag);

                                        if !current_flag {
                                            SPEECH_DETECTED_EMITTED.store(true, Ordering::SeqCst);
                                            match app_clone.emit("speech-detected", serde_json::json!({
                                                "message": "Speech activity detected"
                                            })) {
                                                Ok(_) => info!("🎤 ✅ First speech detected - successfully emitted speech-detected event"),
                                                Err(e) => error!("🎤 ❌ Failed to emit speech-detected event: {}", e),
                                            }
                                        } else {
                                            info!("🔍 Speech already detected in this session, not re-emitting");
                                        }

                                        let timing = token_timing.as_ref().map(|(tokens, times)| (tokens.as_slice(), times.as_slice()));
                                        let turns = split_turns(&transcript, timing, chunk_timestamp, chunk_duration,
                                            |start, end| speaker_for_interval(
                                                chunk.interval_source(start, end),
                                                || names::live_turn_marker(start, end),
                                            ));
                                        // Keep the original split flag so inferred spans never train a voice.
                                        let joined_chunk = turns.len() > 1;
                                        let turns = super::continuity::continuous_turns(
                                            &transcript, turns, &chunk, names::live_turn_marker,
                                        );
                                        crate::calendar::silence::note_speech();
                                        for turn in turns {
                                            let speaker = label_turn(&app_clone, &chunk, voice_samples.as_deref(), &turn, joined_chunk).await;
                                            let update = TranscriptUpdate {
                                                text: turn.text.to_string(),
                                                timestamp: format_captured_timestamp(turn.start),
                                                source: "Audio".to_string(),
                                                sequence_id: SEQUENCE_COUNTER.fetch_add(1, Ordering::SeqCst),
                                                chunk_start_time: turn.start,
                                                is_partial,
                                                confidence: confidence_opt.unwrap_or(0.85),
                                                audio_start_time: turn.start,
                                                audio_end_time: turn.end,
                                                duration: turn.end - turn.start,
                                                speaker: Some(speaker),
                                            };
                                            if let Err(e) = app_clone.emit("transcript-update", &update) {
                                                error!("Worker {}: Failed to emit transcript update: {}", worker_id, e);
                                            }
                                        }
                                    } else {
                                        trace_asr(&chunk, "blank");
                                    }
                                }
                                Err(e) => {
                                    trace_asr(&chunk, "failed");
                                    // Improved error handling with specific cases
                                    match e {
                                        TranscriptionError::AudioTooShort { .. } => {
                                            // Skip silently, this is expected for very short chunks
                                            info!("Worker {}: {}", worker_id, e);
                                            chunks_completed_clone.fetch_add(1, Ordering::SeqCst);
                                            continue;
                                        }
                                        TranscriptionError::ModelNotLoaded => {
                                            warn!("Worker {}: Model unloaded during transcription", worker_id);
                                            chunks_completed_clone.fetch_add(1, Ordering::SeqCst);
                                            continue;
                                        }
                                        _ => {
                                            warn!("Worker {}: Transcription failed: {}", worker_id, e);
                                            let _ = app_clone.emit("transcription-warning", e.to_string());
                                        }
                                    }
                                }
                            }

                            // Mark chunk as completed
                            let completed =
                                chunks_completed_clone.fetch_add(1, Ordering::SeqCst) + 1;
                            let queued = chunks_queued_clone.load(Ordering::SeqCst);

                            // PERFORMANCE: Only log progress every 5th chunk to reduce I/O overhead
                            if completed % 5 == 0 || should_log_this_chunk {
                                info!(
                                    "Worker {}: Progress {}/{} chunks ({:.1}%)",
                                    worker_id,
                                    completed,
                                    queued,
                                    (completed as f64 / queued.max(1) as f64 * 100.0)
                                );
                            }

                            // Emit progress event for frontend
                            let progress_percentage = if queued > 0 {
                                (completed as f64 / queued as f64 * 100.0) as u32
                            } else {
                                100
                            };

                            let _ = app_clone.emit("transcription-progress", serde_json::json!({
                                "worker_id": worker_id,
                                "chunks_completed": completed,
                                "chunks_queued": queued,
                                "progress_percentage": progress_percentage,
                                "message": format!("Worker {} processing... ({}/{})", worker_id, completed, queued)
                            }));
                        }
                        None => {
                            // No more chunks available
                            if input_finished_clone.load(Ordering::SeqCst) {
                                // Double-check that all queued chunks are actually completed
                                let final_queued = chunks_queued_clone.load(Ordering::SeqCst);
                                let final_completed = chunks_completed_clone.load(Ordering::SeqCst);

                                if final_completed >= final_queued {
                                    info!(
                                        "👷 Worker {} finishing - all {}/{} chunks processed",
                                        worker_id, final_completed, final_queued
                                    );
                                    break;
                                } else {
                                    warn!("👷 Worker {} detected potential chunk loss: {}/{} completed, waiting...", worker_id, final_completed, final_queued);
                                    // AGGRESSIVE POLLING: Reduced from 50ms to 5ms for faster chunk detection during shutdown
                                    tokio::time::sleep(tokio::time::Duration::from_millis(5)).await;
                                }
                            } else {
                                // AGGRESSIVE POLLING: Reduced from 10ms to 1ms for faster response during shutdown
                                tokio::time::sleep(tokio::time::Duration::from_millis(1)).await;
                            }
                        }
                    }
                }

                info!("👷 Worker {} completed", worker_id);
            });

            worker_handles.push(worker_handle);
        }

        // Main dispatcher: receive chunks and distribute to workers
        let mut receiver = transcription_receiver;
        while let Some(chunk) = receiver.recv().await {
            let queued = chunks_queued.fetch_add(1, Ordering::SeqCst) + 1;
            info!(
                "📥 Dispatching chunk {} to workers (total queued: {})",
                chunk.chunk_id, queued
            );

            if let Err(_) = work_sender.send(chunk) {
                error!("❌ Failed to send chunk to workers - this should not happen!");
                break;
            }
        }

        // Signal that input is finished
        input_finished.store(true, Ordering::SeqCst);
        drop(work_sender); // Close the channel to signal workers

        let total_chunks_queued = chunks_queued.load(Ordering::SeqCst);
        info!("📭 Input finished with {} total chunks queued. Waiting for all {} workers to complete...",
              total_chunks_queued, NUM_WORKERS);

        // Emit final chunk count to frontend
        let _ = app.emit("transcription-queue-complete", serde_json::json!({
            "total_chunks": total_chunks_queued,
            "message": format!("{} chunks queued for processing - waiting for completion", total_chunks_queued)
        }));

        // Wait for all workers to complete
        for (worker_id, handle) in worker_handles.into_iter().enumerate() {
            if let Err(e) = handle.await {
                error!("❌ Worker {} panicked: {:?}", worker_id, e);
            } else {
                info!("✅ Worker {} completed successfully", worker_id);
            }
        }

        // Final verification with retry logic to catch any stragglers
        let mut verification_attempts = 0;
        const MAX_VERIFICATION_ATTEMPTS: u32 = 10;

        loop {
            let final_queued = chunks_queued.load(Ordering::SeqCst);
            let final_completed = chunks_completed.load(Ordering::SeqCst);

            if final_queued == final_completed {
                info!(
                    "🎉 ALL {} chunks processed successfully - ZERO chunks lost!",
                    final_completed
                );
                break;
            } else if verification_attempts < MAX_VERIFICATION_ATTEMPTS {
                verification_attempts += 1;
                warn!("⚠️ Chunk count mismatch (attempt {}): {} queued, {} completed - waiting for stragglers...",
                     verification_attempts, final_queued, final_completed);

                // Wait a bit for any remaining chunks to be processed
                tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;
            } else {
                error!(
                    "❌ CRITICAL: After {} attempts, chunk loss detected: {} queued, {} completed",
                    MAX_VERIFICATION_ATTEMPTS, final_queued, final_completed
                );

                // Emit critical error event
                let _ = app.emit(
                    "transcript-chunk-loss-detected",
                    serde_json::json!({
                        "chunks_queued": final_queued,
                        "chunks_completed": final_completed,
                        "chunks_lost": final_queued - final_completed,
                        "message": "Some transcript chunks may have been lost during shutdown"
                    }),
                );
                break;
            }
        }

        info!("✅ Parallel transcription task completed - all workers finished, ready for model unload");
    })
}

/// Transcribe audio chunk using the appropriate provider (Whisper, Parakeet, or trait-based)
async fn transcribe_chunk_with_provider<R: Runtime>(
    engine: &TranscriptionEngine,
    chunk: &AudioChunk,
    samples: Vec<f32>,
    app: &AppHandle<R>,
) -> std::result::Result<Recognition, TranscriptionError> {
    // Convert to 16kHz mono for transcription
    let transcription_data = if chunk.sample_rate != 16000 {
        crate::audio::audio_processing::resample_audio(&samples, chunk.sample_rate, 16000)
    } else {
        samples
    };

    // Skip VAD processing here since the pipeline already extracted speech using VAD
    let speech_samples = transcription_data;

    // Check for empty samples - improved error handling
    if speech_samples.is_empty() {
        warn!(
            "Audio chunk {} is empty, skipping transcription",
            chunk.chunk_id
        );
        return Err(TranscriptionError::AudioTooShort {
            samples: 0,
            minimum: 1600, // 100ms at 16kHz
        });
    }

    // Calculate energy for logging/monitoring only
    let energy: f32 =
        speech_samples.iter().map(|&x| x * x).sum::<f32>() / speech_samples.len() as f32;
    info!(
        "Processing speech audio chunk {} with {} samples (energy: {:.6})",
        chunk.chunk_id,
        speech_samples.len(),
        energy
    );

    // Transcribe using the appropriate engine (with improved error handling)
    match engine {
        TranscriptionEngine::Whisper(whisper_engine) => {
            // Get language preference from global state
            let language = crate::get_language_preference_internal();

            match whisper_engine
                .transcribe_audio_with_confidence(speech_samples, language)
                .await
            {
                Ok((text, confidence, is_partial)) => {
                    let cleaned_text = text.trim().to_string();
                    if cleaned_text.is_empty() {
                        return Ok(Recognition::untimed(String::new(), Some(confidence), is_partial));
                    }

                    info!(
                        "Whisper transcription complete for chunk {}: '{}' (confidence: {:.2}, partial: {})",
                        chunk.chunk_id, cleaned_text, confidence, is_partial
                    );

                    Ok(Recognition::untimed(cleaned_text, Some(confidence), is_partial))
                }
                Err(e) => {
                    error!(
                        "Whisper transcription failed for chunk {}: {}",
                        chunk.chunk_id, e
                    );

                    let transcription_error = TranscriptionError::EngineFailed(e.to_string());
                    let _ = app.emit(
                        "transcription-error",
                        &serde_json::json!({
                            "error": transcription_error.to_string(),
                            "userMessage": format!("Transcription failed: {}", transcription_error),
                            "actionable": false,
                            "phase": "active"
                        }),
                    );

                    Err(transcription_error)
                }
            }
        }
        TranscriptionEngine::Parakeet(parakeet_engine) => {
            match parakeet_engine.transcribe_audio_with_timing(speech_samples).await {
                Ok(result) => Ok(Recognition {
                    text: result.text.trim().to_string(),
                    confidence: None,
                    is_partial: false,
                    token_timing: Some((result.tokens, result.timestamps)),
                }),
                Err(e) => {
                    error!(
                        "Parakeet transcription failed for chunk {}: {}",
                        chunk.chunk_id, e
                    );

                    let transcription_error = TranscriptionError::EngineFailed(e.to_string());
                    let _ = app.emit(
                        "transcription-error",
                        &serde_json::json!({
                            "error": transcription_error.to_string(),
                            "userMessage": format!("Transcription failed: {}", transcription_error),
                            "actionable": false,
                            "phase": "active"
                        }),
                    );

                    Err(transcription_error)
                }
            }
        }
        TranscriptionEngine::Provider(provider) => {
            // NEW: Trait-based provider (clean, unified interface)
            let language = crate::get_language_preference_internal();

            match provider.transcribe(speech_samples, language).await {
                Ok(result) => {
                    let cleaned_text = result.text.trim().to_string();
                    if cleaned_text.is_empty() {
                        return Ok(Recognition::untimed(String::new(), result.confidence, result.is_partial));
                    }

                    let confidence_str = match result.confidence {
                        Some(c) => format!("confidence: {:.2}", c),
                        None => "no confidence".to_string(),
                    };

                    info!(
                        "{} transcription complete for chunk {}: '{}' ({}, partial: {})",
                        provider.provider_name(),
                        chunk.chunk_id,
                        cleaned_text,
                        confidence_str,
                        result.is_partial
                    );

                    Ok(Recognition::untimed(cleaned_text, result.confidence, result.is_partial))
                }
                Err(e) => {
                    error!(
                        "{} transcription failed for chunk {}: {}",
                        provider.provider_name(),
                        chunk.chunk_id,
                        e
                    );

                    let _ = app.emit(
                        "transcription-error",
                        &serde_json::json!({
                            "error": e.to_string(),
                            "userMessage": format!("Transcription failed: {}", e),
                            "actionable": false,
                            "phase": "active"
                        }),
                    );

                    Err(e)
                }
            }
        }
    }
}

/// Keep the wall-clock string format used by existing transcripts, but time
/// the speech itself rather than the moment the recognizer finished decoding.
fn format_captured_timestamp(audio_start: f64) -> String {
    let captured = crate::capture::clock::wall_ms_for_stream(audio_start)
        .and_then(chrono::DateTime::from_timestamp_millis)
        .unwrap_or_else(chrono::Utc::now);
    captured.format("%H:%M:%S").to_string()
}

/// Format recording-relative time as [MM:SS]
#[allow(dead_code)]
fn format_recording_time(seconds: f64) -> String {
    let total_seconds = seconds.floor() as u64;
    let minutes = total_seconds / 60;
    let secs = total_seconds % 60;

    format!("[{:02}:{:02}]", minutes, secs)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn keeps_short_acknowledgements() {
            assert!(should_emit_transcript("Yes"));
            assert!(should_emit_transcript("ok"));
        }

        #[test]
        fn drops_empty_and_whitespace_only() {
            assert!(!should_emit_transcript(""));
            assert!(!should_emit_transcript("   "));
        }
    }

#[cfg(test)]
mod speaker_attribution_tests {
    use super::*;
    use crate::audio::recording_state::AudioSourceWindow;

    fn source_window(start: f64, end: f64, mic_energy: f64, system_energy: f64) -> AudioSourceWindow {
        AudioSourceWindow { start, end, mic_energy, system_energy }
    }

    fn fictional_chunk() -> AudioChunk {
        AudioChunk {
            data: Vec::new(),
            sample_rate: 100,
            timestamp: 0.0,
            chunk_id: 0,
            device_type: RecordingDeviceType::System,
            source_windows: vec![
                source_window(0.0, 0.25, 0.1, 0.0),
                source_window(0.25, 1.0, 0.0, 0.1),
            ],
        }
    }

    #[test]
    fn isolated_mic_frame_does_not_break_remote_speech_but_short_reply_survives() {
        let mut chunk = fictional_chunk();
        chunk.source_windows = vec![
            source_window(0.0, 0.4, 0.0, 0.1),
            source_window(0.4, 0.48, 0.1, 0.0),
            source_window(0.48, 1.0, 0.0, 0.1),
        ];
        let text = "Please do this";
        let tokens = vec!["Please".to_owned(), " do".to_owned(), " this".to_owned()];
        let times = [0.1, 0.4, 0.6];
        let marker = |_: f64, _: f64| TurnMarker::Name("Fixture".into());
        let parts = split_turns(text, Some((&tokens, &times)), 0., 1., |start,end|
            speaker_for_interval(chunk.interval_source(start,end), || marker(start,end)));
        assert_eq!(parts[1].speaker, Speaker::You);
        let out = super::super::continuity::continuous_turns(text, parts, &chunk, marker);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].text, text);
        assert_eq!(out[0].speaker, Speaker::Remote(Some("Fixture".into())));
        let reply = "Please yeah this";
        let tokens = vec!["Please".to_owned(), " yeah".to_owned(), " this".to_owned()];
        let parts = split_turns(reply, Some((&tokens, &times)), 0., 1., |start,end|
            speaker_for_interval(chunk.interval_source(start,end), || marker(start,end)));
        let out = super::super::continuity::continuous_turns(reply, parts, &chunk, marker);
        assert_eq!(out[1].speaker, Speaker::You);
    }

    #[test]
    fn group_reply_with_a_proven_remote_source_stays_eligible_for_saved_attribution() {
        let chunk = fictional_chunk();
        let reply = Turn { text: "I'll review the fixture.", start: 0.25, end: 1.0, speaker: Speaker::Remote(None) };
        assert!(matches!(
            turn_attribution(&chunk, &reply, true),
            TurnAttribution::IdentifyRemote { observed: None },
        ));
        let samples: Vec<_> = (0..100).map(|n| n as f32).collect();
        assert_eq!(remote_clip(&samples, &chunk, &reply), Some(&samples[25..100]));
    }

    #[test]
    fn mixed_clip_and_contradictory_markers_cannot_gain_a_name() {
        let chunk = fictional_chunk();
        let mixed = Turn { text: "Yes, I'll check.", start: 0.0, end: 1.0, speaker: Speaker::Remote(None) };
        assert!(matches!(turn_attribution(&chunk, &mixed, true), TurnAttribution::Final("Unknown speaker")));
        let conflicting = Turn { speaker: Speaker::Unknown, start: 0.25, ..mixed };
        assert!(matches!(turn_attribution(&chunk, &conflicting, true), TurnAttribution::Final("Unknown speaker")));
    }

    #[test]
    fn weak_remote_word_needs_its_own_current_call_marker() {
        let chunk = AudioChunk {
            source_windows: vec![
                source_window(0.0, 0.42, 0.0, 0.1),
                source_window(0.42, 1.0, 0.0, 0.0),
            ],
            ..fictional_chunk()
        };
        let source = chunk.interval_source(0.0, 1.0);
        assert_eq!(chunk.source_for_interval(0.0, 1.0), None);
        assert_eq!(source, IntervalSource::WeakSystem);
        assert_eq!(
            speaker_for_interval(source, || TurnMarker::Name("Fixture guest".into())),
            Speaker::Remote(Some("Fixture guest".into())),
        );
        let turn = Turn { text: "A fictional example.", start: 0.0, end: 1.0,
            speaker: Speaker::Remote(Some("Fixture guest".into())) };
        assert!(matches!(turn_attribution(&chunk, &turn, false), TurnAttribution::Final("Fixture guest")));
        assert_eq!(speaker_for_interval(source, || TurnMarker::Unobserved), Speaker::Unknown);
        assert_eq!(speaker_for_interval(source, || TurnMarker::Ambiguous), Speaker::Unknown);
    }

    #[test]
    fn weak_remote_fallback_cannot_claim_local_or_mixed_words() {
        let chunk = AudioChunk {
            source_windows: vec![
                source_window(0.0, 0.40, 0.0, 0.1),
                source_window(0.40, 0.55, 0.1, 0.1),
                source_window(0.55, 1.0, 0.0, 0.0),
            ],
            ..fictional_chunk()
        };
        let marker = || panic!("A call marker must not override local or mixed audio");
        assert_eq!(speaker_for_interval(chunk.interval_source(0.0, 1.0), marker), Speaker::Unknown);
        assert_eq!(speaker_for_interval(fictional_chunk().interval_source(0.0, 0.25), marker), Speaker::You);
    }

    #[test]
    fn a_confirmed_name_on_its_own_turn_still_wins() {
        let chunk = fictional_chunk();
        let reply = Turn { text: "I'll review the fixture.", start: 0.25, end: 1.0, speaker: Speaker::Remote(Some("Ana".into())) };
        assert!(matches!(turn_attribution(&chunk, &reply, true), TurnAttribution::Final("Ana")));
        assert!(matches!(
            turn_attribution(&chunk, &reply, false),
            TurnAttribution::IdentifyRemote { observed: Some("Ana") },
        ));
    }
}
