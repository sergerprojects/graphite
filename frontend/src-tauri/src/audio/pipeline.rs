use std::sync::Arc;
use std::collections::VecDeque;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use anyhow::Result;
use log::{debug, error, info, warn};
use crate::batch_audio_metric;
use super::batch_processor::AudioMetricsBatcher;
use rubato::{Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction};

use super::devices::AudioDevice;
use super::recording_state::{source_for_interval, AudioChunk, AudioError, AudioSourceWindow, RecordingState, DeviceType};
use super::audio_processing::{audio_to_mono, LoudnessNormalizer, NoiseSuppressionProcessor, HighPassFilter};
use super::vad::{ContinuousVadProcessor, DetectedSpeech};

/// How long a silence must last before the VAD closes a speech segment, and
/// therefore how long the audio clips handed to the ASR engine are.
///
/// Live-path policy: 500ms (matches the established Meetily Pro live policy).
/// The batch paths (`import.rs` / `retranscription.rs`) use 2000ms instead —
/// they have no latency requirement, so they optimize purely for ASR request
/// length. The live path cannot: with continuous audio (e.g. a podcast played
/// as system audio) a 2000ms redemption keeps one VAD segment open
/// indefinitely, withholds live transcript emission, and overruns the
/// accumulated-speech-buffer warning threshold. Bounded live segmentation
/// during continuous speech is tracked separately in #756.
const VAD_REDEMPTION_TIME_MS: u32 = 500;
const SOURCE_WINDOW_MS: usize = 40;
// The mic resampler and system tap deliver on different callbacks. Allow a short
// grace period before treating the unfinished peer window as silence.
const MIX_PEER_GRACE: Duration = Duration::from_millis(150);
const CAPTURE_DIAGNOSTIC_SECONDS: usize = 5;
const CAPTURE_SIGNAL_FLOOR: f64 = 1e-8;

fn note_transcription_diagnostic(topic: &str, details: &str) {
    if !cfg!(test) {
        crate::capture::trace::note(topic, details);
    }
}


/// Speaker labelling: a VAD segment is labelled "You" (Microphone) only when
/// the mic energy over the segment exceeds the system-audio energy by this
/// factor; otherwise it is "Others" (System). Biased toward Others because
/// speaker bleed into the mic, plus the mic's -23 LUFS normalization, can
/// inflate mic energy while someone else is talking. Tune with the per-segment
/// energy log line in `AudioPipeline::label_speaker`.
const SPEAKER_RATIO: f64 = 1.5;

/// Combined (mic + system) mean-square energy below which a segment is treated
/// as silence and labelled Others.
const SPEAKER_SILENCE_ENERGY: f64 = 1e-10;

/// Mean-square energy of a window of samples.
fn mean_square(samples: &[f32]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    samples.iter().map(|&x| (x as f64) * (x as f64)).sum::<f64>() / samples.len() as f64
}

/// Sum per-window (mic, system) energies over the windows overlapping
/// [start_ms, end_ms], weighted by overlap. Windows are contiguous, each
/// `window_ms` long, starting at 0ms.
fn segment_energies(energies: &[(f64, f64)], window_ms: f64, start_ms: f64, end_ms: f64) -> (f64, f64) {
    if window_ms <= 0.0 || end_ms <= start_ms || energies.is_empty() {
        return (0.0, 0.0);
    }
    let first = (start_ms.max(0.0) / window_ms).floor() as usize;
    let last = ((end_ms / window_ms).ceil() as usize).min(energies.len());
    let (mut mic_e, mut sys_e) = (0.0, 0.0);
    for (i, &(mic, sys)) in energies.iter().enumerate().take(last).skip(first) {
        let w_start = i as f64 * window_ms;
        let w_end = w_start + window_ms;
        let overlap = (end_ms.min(w_end) - start_ms.max(w_start)).max(0.0) / window_ms;
        mic_e += mic * overlap;
        sys_e += sys * overlap;
    }
    (mic_e, sys_e)
}

/// Label a speech segment by which stream dominated it:
/// Microphone ("You") if mic energy > SPEAKER_RATIO * system energy, else
/// System ("Others"). Silence defaults to System.
fn label_segment_speaker(energies: &[(f64, f64)], window_ms: f64, start_ms: f64, end_ms: f64) -> DeviceType {
    let (mic_e, sys_e) = segment_energies(energies, window_ms, start_ms, end_ms);
    if mic_e + sys_e < SPEAKER_SILENCE_ENERGY {
        return DeviceType::System;
    }
    if mic_e > SPEAKER_RATIO * sys_e {
        DeviceType::Microphone
    } else {
        DeviceType::System
    }
}

/// A short mixed VAD segment can straddle a speaker change. Recover only a
/// continuous, strongly microphone-dominant portion. The recognizer must not
/// receive the preceding remote words under the local speaker label.
fn short_mic_slice(
    windows: &[AudioSourceWindow],
    voiced: std::ops::Range<f64>,
) -> Option<std::ops::Range<f64>> {
    const MIN_LOCAL_SECONDS: f64 = 0.10;
    const MIN_MIC_DOMINANCE: f64 = 4.0;
    const MIN_VOICED_SHARE: f64 = 0.55;

    let mut current: Option<std::ops::Range<f64>> = None;
    let mut best: Option<std::ops::Range<f64>> = None;
    for window in windows.iter().filter(|w| w.end > voiced.start && w.start < voiced.end) {
        if window.mic_energy < CAPTURE_SIGNAL_FLOOR
            || window.mic_energy <= MIN_MIC_DOMINANCE * window.system_energy
        {
            current = None;
            continue;
        }
        let start = window.start.max(voiced.start);
        let end = window.end.min(voiced.end);
        let span = match &mut current {
            Some(span) if start - span.end < 1e-6 => {
                span.end = end;
                span.clone()
            }
            _ => {
                let span = start..end;
                current = Some(span.clone());
                span
            }
        };
        if best.as_ref().map_or(true, |previous| {
            span.end - span.start > previous.end - previous.start
        }) {
            best = Some(span);
        }
    }
    let minimum = MIN_LOCAL_SECONDS.max(MIN_VOICED_SHARE * (voiced.end - voiced.start));
    best.filter(|span| span.end - span.start >= minimum)
}

/// Ring buffer for synchronized audio mixing
/// Accumulates samples from mic and system streams until we have aligned windows
struct AudioMixerRingBuffer {
    mic_buffer: VecDeque<f32>,
    system_buffer: VecDeque<f32>,
    window_size_samples: usize,  // Fixed mixing window (e.g., 50ms)
    max_buffer_size: usize,  // Safety limit (e.g., 100ms)
    window_ms: f64,  // Duration of one mixing window, derived from window_size_samples
    window_ready_since: Option<Instant>,
}

impl AudioMixerRingBuffer {
    fn new(sample_rate: u32) -> Self {
        // Use 50ms windows for mixing
        let window_ms = 600.0;
        let window_size_samples = (sample_rate as f32 * window_ms / 1000.0) as usize;

        // CRITICAL FIX: Increase max buffer to 400ms for system audio stability
        // System audio (especially Core Audio on macOS) can have significant jitter
        // due to sample-by-sample streaming → batching → channel transmission
        // Accounts for: RNNoise buffering + Core Audio jitter + processing delays
        let max_buffer_size = window_size_samples * 8;  // 400ms (was 200ms)

        info!("🔊 Ring buffer initialized: window={}ms ({} samples), max={}ms ({} samples)",
              window_ms, window_size_samples,
              window_ms * 8.0, max_buffer_size);

        Self {
            mic_buffer: VecDeque::with_capacity(max_buffer_size),
            system_buffer: VecDeque::with_capacity(max_buffer_size),
            window_size_samples,
            max_buffer_size,
            window_ms: window_size_samples as f64 * 1000.0 / sample_rate as f64,
            window_ready_since: None,
        }
    }

    fn add_samples(&mut self, device_type: DeviceType, samples: Vec<f32>) {
        // Log buffer health periodically for diagnostics
        static mut SAMPLE_COUNTER: u64 = 0;
        unsafe {
            SAMPLE_COUNTER += 1;
            if SAMPLE_COUNTER % 200 == 0 {
                debug!("📊 Ring buffer status: mic={} samples, sys={} samples (max={})",
                       self.mic_buffer.len(), self.system_buffer.len(), self.max_buffer_size);
            }
        }

        match device_type {
            DeviceType::Microphone => self.mic_buffer.extend(samples),
            DeviceType::System => self.system_buffer.extend(samples),
        }

        // CRITICAL FIX: Add warnings before dropping samples
        // This helps diagnose timing issues in production
        if self.mic_buffer.len() > self.max_buffer_size {
            warn!("⚠️ Microphone buffer overflow: {} > {} samples, dropping oldest {} samples",
                  self.mic_buffer.len(), self.max_buffer_size,
                  self.mic_buffer.len() - self.max_buffer_size);
        }
        if self.system_buffer.len() > self.max_buffer_size {
            error!("🔴 SYSTEM AUDIO BUFFER OVERFLOW: {} > {} samples, dropping {} samples - THIS CAUSES DISTORTION!",
                  self.system_buffer.len(), self.max_buffer_size,
                  self.system_buffer.len() - self.max_buffer_size);
        }

        // Safety: prevent buffer overflow (keep only last 200ms)
        while self.mic_buffer.len() > self.max_buffer_size {
            self.mic_buffer.pop_front();
        }
        while self.system_buffer.len() > self.max_buffer_size {
            self.system_buffer.pop_front();
        }
    }

    fn extract_window(&mut self, now: Instant) -> Option<MixWindow> {
        let mic_ready = self.mic_buffer.len() >= self.window_size_samples;
        let system_ready = self.system_buffer.len() >= self.window_size_samples;
        if !mic_ready && !system_ready {
            return None;
        }
        let ready_since = *self.window_ready_since.get_or_insert(now);
        if !(mic_ready && system_ready) && now.duration_since(ready_since) < MIX_PEER_GRACE {
            return None;
        }
        self.window_ready_since = None;
        Some(self.take_samples(self.window_size_samples))
    }

    fn drain_tail(&mut self) -> Option<MixWindow> {
        let samples = self.mic_buffer.len().max(self.system_buffer.len()).min(self.window_size_samples);
        (samples > 0).then(|| self.take_samples(samples))
    }

    fn take_samples(&mut self, samples: usize) -> MixWindow {
        fn take(buffer: &mut VecDeque<f32>, samples: usize) -> Vec<f32> {
            let mut output: Vec<f32> = buffer.drain(..samples.min(buffer.len())).collect();
            output.resize(samples, 0.0);
            output
        }
        MixWindow {
            mic_samples: samples.min(self.mic_buffer.len()),
            mic: take(&mut self.mic_buffer, samples),
            system: take(&mut self.system_buffer, samples),
        }
    }

}

struct MixWindow {
    mic: Vec<f32>,
    system: Vec<f32>,
    mic_samples: usize,
}

#[derive(Default)]
struct CaptureDiagnostics {
    start_sample: usize,
    mic_samples: usize,
    mic_signal_windows: u32,
    vad_queued: u32,
}

impl CaptureDiagnostics {
    fn flush(&mut self, end_sample: usize, sample_rate: u32) {
        if self.start_sample == end_sample {
            return;
        }
        let start_ms = self.start_sample * 1000 / sample_rate as usize;
        let end_ms = end_sample * 1000 / sample_rate as usize;
        let mic_ms = self.mic_samples * 1000 / sample_rate as usize;
        let padded_mic_ms = (end_sample - self.start_sample - self.mic_samples) * 1000 / sample_rate as usize;
        note_transcription_diagnostic("transcript-capture", &format!(
            "start_ms={start_ms} end_ms={end_ms} mic_ms={mic_ms} padded_mic_ms={padded_mic_ms} mic_signal_windows={} vad_queued={}",
            self.mic_signal_windows, self.vad_queued,
        ));
        *self = Self { start_sample: end_sample, ..Self::default() };
    }
}

/// Simple audio mixer without aggressive ducking
/// Combines mic + system audio with basic clipping prevention
struct ProfessionalAudioMixer;

impl ProfessionalAudioMixer {
    fn new(_sample_rate: u32) -> Self {
        Self
    }

    fn mix_window(&mut self, mic_window: &[f32], sys_window: &[f32]) -> Vec<f32> {
        // Handle different lengths (already padded by extract_window, but defensive)
        let max_len = mic_window.len().max(sys_window.len());
        let mut mixed = Vec::with_capacity(max_len);

        // Professional mixing with soft scaling to prevent distortion
        // Uses proportional scaling instead of hard clamping to avoid artifacts
        for i in 0..max_len {
            let mic = mic_window.get(i).copied().unwrap_or(0.0);
            let sys = sys_window.get(i).copied().unwrap_or(0.0);

            // Pre-scale system audio to 70% to leave headroom
            // This prevents constant soft scaling which can cause pumping artifacts
            // Mic is normalized to -23 LUFS (already optimal), system needs reduction
            let sys_scaled = sys * 1.0;
            let _mic_scaled = mic * 0.8;  // Reserved for future mic scaling

            // Sum without ducking - mic stays at full volume, system slightly reduced
            let sum = mic + sys_scaled;

            // CRITICAL FIX: Soft scaling prevents distortion artifacts
            // If the sum would exceed ±1.0, scale down PROPORTIONALLY
            // This avoids hard clipping distortion that sounds like "radio breaks"
            let sum_abs = sum.abs();
            let mixed_sample = if sum_abs > 1.0 {
                // Scale down to fit within ±1.0
                sum / sum_abs
            } else {
                sum
            };

            mixed.push(mixed_sample);
        }

        mixed
    }
}

/// Simplified audio capture without broadcast channels
#[derive(Clone)]
pub struct AudioCapture {
    device: Arc<AudioDevice>,
    state: Arc<RecordingState>,
    sample_rate: u32,        // Original device sample rate
    channels: u16,
    chunk_counter: Arc<std::sync::atomic::AtomicU64>,
    device_type: DeviceType,
    recording_sender: Option<mpsc::UnboundedSender<AudioChunk>>,
    needs_resampling: bool,  // Flag if resampling is required
    // CRITICAL FIX: Persistent resampler to preserve energy across chunks
    resampler: Arc<std::sync::Mutex<Option<SincFixedIn<f32>>>>,
    // Buffering for variable-size chunks → fixed-size resampler input
    resampler_input_buffer: Arc<std::sync::Mutex<Vec<f32>>>,
    resampler_chunk_size: usize,  // Fixed chunk size for resampler (512 samples)
    // Audio enhancement processors (microphone only)
    noise_suppressor: Arc<std::sync::Mutex<Option<NoiseSuppressionProcessor>>>,
    high_pass_filter: Arc<std::sync::Mutex<Option<HighPassFilter>>>,
    // EBU R128 normalizer for microphone audio (per-device, stateful)
    normalizer: Arc<std::sync::Mutex<Option<LoudnessNormalizer>>>,
    // Note: Using global recording timestamp for synchronization
}

impl AudioCapture {
    pub fn new(
        device: Arc<AudioDevice>,
        state: Arc<RecordingState>,
        sample_rate: u32,
        channels: u16,
        device_type: DeviceType,
        recording_sender: Option<mpsc::UnboundedSender<AudioChunk>>,
    ) -> Self {
        // CRITICAL FIX: Detect if resampling is needed
        // Pipeline expects 48kHz, but Bluetooth devices often report 8kHz, 16kHz, or 44.1kHz
        const TARGET_SAMPLE_RATE: u32 = 48000;
        let needs_resampling = sample_rate != TARGET_SAMPLE_RATE;

        // Detect device kind (Bluetooth vs Wired) for adaptive processing
        // Use reasonable defaults for buffer size (512 samples is typical)
        let device_kind = super::device_detection::InputDeviceKind::detect(&device.name, 512, sample_rate);

        if needs_resampling {
            warn!(
                "⚠️ SAMPLE RATE MISMATCH DETECTED ⚠️"
            );
            warn!(
                "🔄 [{:?}] Audio device '{}' ({:?}) reports {} Hz (pipeline expects {} Hz)",
                device_type, device.name, device_kind, sample_rate, TARGET_SAMPLE_RATE
            );
            warn!(
                "🔄 Automatic resampling will be applied: {} Hz → {} Hz",
                sample_rate, TARGET_SAMPLE_RATE
            );

            // Log which resampling strategy will be used
            let ratio = TARGET_SAMPLE_RATE as f64 / sample_rate as f64;
            let strategy = if ratio >= 2.0 {
                "High-quality upsampling (sinc_len=512, Cubic interpolation)"
            } else if ratio >= 1.5 {
                "Moderate upsampling (sinc_len=384, Cubic)"
            } else if ratio > 1.0 {
                "Small upsampling (sinc_len=256, Linear)"
            } else if ratio <= 0.5 {
                "Anti-aliased downsampling (sinc_len=512, Cubic)"
            } else {
                "Moderate downsampling (sinc_len=384, Linear)"
            };
            info!("   Resampling strategy: {}", strategy);
        } else {
            info!(
                "✅ [{:?}] Audio device '{}' ({:?}) uses {} Hz (matches pipeline)",
                device_type, device.name, device_kind, sample_rate
            );
        }

        // Initialize audio enhancement processors for MICROPHONE ONLY
        // System audio doesn't need enhancement (already clean)
        let (noise_suppressor, high_pass_filter, normalizer) = if matches!(device_type, DeviceType::Microphone) {
            // Initialize noise suppression (RNNoise) at 48kHz - CONDITIONAL based on flag
            let ns = if super::ffmpeg_mixer::RNNOISE_APPLY_ENABLED {
                match NoiseSuppressionProcessor::new(TARGET_SAMPLE_RATE) {
                    Ok(processor) => {
                        info!("✅ RNNoise noise suppression ENABLED for microphone '{}' (10-15 dB reduction)", device.name);
                        Some(processor)
                    }
                    Err(e) => {
                        warn!("⚠️ Failed to create noise suppressor: {}, continuing without noise suppression", e);
                        None
                    }
                }
            } else {
                info!("ℹ️ RNNoise noise suppression DISABLED for microphone '{}' (flag: RNNOISE_APPLY_ENABLED=false)", device.name);
                info!("   Whisper handles noise well internally - RNNoise is optional");
                None
            };

            // Initialize high-pass filter (removes rumble below 80 Hz)
            let hpf = {
                let filter = HighPassFilter::new(TARGET_SAMPLE_RATE, 80.0);
                info!("✅ High-pass filter initialized for microphone '{}' (cutoff: 80 Hz)", device.name);
                Some(filter)
            };

            // Initialize EBU R128 normalizer (professional loudness standard)
            let norm = match LoudnessNormalizer::new(1, TARGET_SAMPLE_RATE) {
                Ok(normalizer) => {
                    info!("✅ EBU R128 normalizer initialized for microphone '{}' (target: -23 LUFS)", device.name);
                    Some(normalizer)
                }
                Err(e) => {
                    warn!("⚠️ Failed to create normalizer for microphone: {}, normalization disabled", e);
                    None
                }
            };

            (ns, hpf, norm)
        } else {
            // System audio: no enhancement needed
            info!("ℹ️ System audio '{}' captured raw (no enhancement)", device.name);
            (None, None, None)
        };

        // CRITICAL FIX: Initialize persistent resampler to preserve energy across chunks
        // Creating a new resampler per chunk causes energy amplification and incorrect output sizes
        // Use fixed chunk size of 512 samples with buffering for variable-size input
        const RESAMPLER_CHUNK_SIZE: usize = 512;

        let resampler = if needs_resampling {
            let ratio = TARGET_SAMPLE_RATE as f64 / sample_rate as f64;

            // Adaptive parameters based on sample rate ratio (same logic as resample_audio)
            let (sinc_len, interpolation_type, oversampling) = if ratio >= 2.0 {
                (512, SincInterpolationType::Cubic, 512)
            } else if ratio >= 1.5 {
                (384, SincInterpolationType::Cubic, 384)
            } else if ratio > 1.0 {
                (256, SincInterpolationType::Linear, 256)
            } else if ratio <= 0.5 {
                (512, SincInterpolationType::Cubic, 512)
            } else {
                (384, SincInterpolationType::Linear, 384)
            };

            let params = SincInterpolationParameters {
                sinc_len,
                f_cutoff: 0.95,
                interpolation: interpolation_type,
                oversampling_factor: oversampling,
                window: WindowFunction::BlackmanHarris2,
            };

            match SincFixedIn::<f32>::new(
                ratio,
                2.0,  // Maximum relative deviation
                params,
                RESAMPLER_CHUNK_SIZE,
                1,    // Mono
            ) {
                Ok(resampler) => {
                    info!("✅ Persistent resampler initialized for '{}' ({}Hz → {}Hz, chunk_size={})",
                          device.name, sample_rate, TARGET_SAMPLE_RATE, RESAMPLER_CHUNK_SIZE);
                    info!("   Buffering enabled for variable-size chunks (e.g., 320, 512, 1024, etc.)");
                    Some(resampler)
                }
                Err(e) => {
                    warn!("⚠️ Failed to create persistent resampler: {}, will use fallback", e);
                    None
                }
            }
        } else {
            None
        };

        Self {
            device,
            state,
            sample_rate,
            channels,
            chunk_counter: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            device_type,
            recording_sender,
            needs_resampling,
            resampler: Arc::new(std::sync::Mutex::new(resampler)),
            resampler_input_buffer: Arc::new(std::sync::Mutex::new(Vec::with_capacity(RESAMPLER_CHUNK_SIZE * 2))),
            resampler_chunk_size: RESAMPLER_CHUNK_SIZE,
            noise_suppressor: Arc::new(std::sync::Mutex::new(noise_suppressor)),
            high_pass_filter: Arc::new(std::sync::Mutex::new(high_pass_filter)),
            normalizer: Arc::new(std::sync::Mutex::new(normalizer)),
            // Using global recording time for sync
        }
    }

    /// Process audio data directly from callback
    pub fn process_audio_data(&self, data: &[f32]) {
        // Check if still recording
        if !self.state.is_recording() {
            return;
        }

        // Convert to mono if needed
        let mut mono_data = if self.channels > 1 {
            audio_to_mono(data, self.channels)
        } else {
            data.to_vec()
        };

        // CRITICAL FIX: Resample to 48kHz if device uses different sample rate
        // This fixes Bluetooth devices (like Sony WH-1000XM4) that report 16kHz or 44.1kHz
        // Without this, audio is sped up 3x and VAD fails
        //
        // IMPORTANT: Uses PERSISTENT resampler with BUFFERING to preserve energy across chunks
        // Creating a new resampler per chunk causes energy amplification (173.5% RMS)
        // Buffering handles variable chunk sizes (320, 512, 1024, etc.) by accumulating to fixed 512-sample chunks
        const TARGET_SAMPLE_RATE: u32 = 48000;
        if self.needs_resampling {
            let before_len = mono_data.len();
            let before_rms = if !mono_data.is_empty() {
                (mono_data.iter().map(|&x| x * x).sum::<f32>() / mono_data.len() as f32).sqrt()
            } else {
                0.0
            };

            // Use persistent resampler with buffering to handle variable chunk sizes
            let mut resampled_output = Vec::new();
            let mut used_persistent_resampler = false;

            if let Ok(mut buffer_lock) = self.resampler_input_buffer.lock() {
                // Add new samples to buffer
                buffer_lock.extend_from_slice(&mono_data);

                // Process complete chunks through the resampler
                if let Ok(mut resampler_lock) = self.resampler.lock() {
                    if let Some(ref mut resampler) = *resampler_lock {
                        used_persistent_resampler = true;

                        // Process as many complete chunks as we have
                        while buffer_lock.len() >= self.resampler_chunk_size {
                            // Extract exactly chunk_size samples
                            let chunk: Vec<f32> = buffer_lock.drain(0..self.resampler_chunk_size).collect();

                            // Rubato expects input as Vec<Vec<f32>> (one Vec per channel)
                            let waves_in = vec![chunk];

                            match resampler.process(&waves_in, None) {
                                Ok(mut waves_out) => {
                                    if let Some(output) = waves_out.pop() {
                                        resampled_output.extend_from_slice(&output);
                                    }
                                }
                                Err(e) => {
                                    warn!("⚠️ Persistent resampler processing failed: {}", e);
                                    used_persistent_resampler = false;
                                    break;
                                }
                            }
                        }
                        // Remaining samples in buffer will be processed in next iteration
                    }
                }
            }

            // CRITICAL: Only update mono_data if we got output from persistent resampler
            // If buffer is accumulating (< 512 samples), skip this chunk - data is safely buffered
            // and will be processed in next iteration with proper resampling
            let has_resampled_output = !resampled_output.is_empty();

            if has_resampled_output {
                mono_data = resampled_output;
            } else if !used_persistent_resampler {
                // Only fallback if persistent resampler is not available at all
                mono_data = super::audio_processing::resample_audio(
                    &mono_data,
                    self.sample_rate,
                    TARGET_SAMPLE_RATE,
                );
            } else {
                // Buffering: samples are accumulating in buffer, waiting for 512-sample chunk
                // Don't send partial/unprocessed data - return early
                // Audio is NOT lost - it's in the buffer and will be processed next iteration
                return;
            }

            // Log resampling only occasionally to avoid spam
            let chunk_id = self.chunk_counter.load(std::sync::atomic::Ordering::SeqCst);
            if chunk_id % 100 == 0 && has_resampled_output {
                let after_len = mono_data.len();
                let after_rms = if !mono_data.is_empty() {
                    (mono_data.iter().map(|&x| x * x).sum::<f32>() / mono_data.len() as f32).sqrt()
                } else {
                    0.0
                };
                let ratio = TARGET_SAMPLE_RATE as f64 / self.sample_rate as f64;
                let rms_preservation = if before_rms > 0.0 { (after_rms / before_rms) * 100.0 } else { 100.0 };

                let buffer_size = if let Ok(buf) = self.resampler_input_buffer.lock() {
                    buf.len()
                } else {
                    0
                };

                info!(
                    "🔄 [{:?}] Persistent buffered resampler: {}Hz → {}Hz (ratio: {:.2}x)",
                    self.device_type,
                    self.sample_rate,
                    TARGET_SAMPLE_RATE,
                    ratio
                );
                info!(
                    "   Chunk {}: {} → {} samples, RMS preservation: {:.1}%, buffer: {}",
                    chunk_id,
                    before_len,
                    after_len,
                    rms_preservation,
                    buffer_size
                );
            }
        }

        // AUDIO ENHANCEMENT PIPELINE (Microphone Only)
        // Processing order is critical: high-pass → noise suppression → normalization
        // This ensures noise is removed before being amplified by the normalizer
        if matches!(self.device_type, DeviceType::Microphone) {
            // STEP 1: Apply high-pass filter to remove low-frequency rumble (< 80 Hz)
            if let Ok(mut hpf_lock) = self.high_pass_filter.lock() {
                if let Some(ref mut filter) = *hpf_lock {
                    mono_data = filter.process(&mono_data);
                }
            }

            // STEP 2: Apply RNNoise noise suppression (10-15 dB reduction) - CONDITIONAL
            if super::ffmpeg_mixer::RNNOISE_APPLY_ENABLED {
                if let Ok(mut ns_lock) = self.noise_suppressor.lock() {
                    if let Some(ref mut suppressor) = *ns_lock {
                        let before_len = mono_data.len();
                        mono_data = suppressor.process(&mono_data);
                        let after_len = mono_data.len();

                        // CRITICAL MONITORING: Track buffer health
                        let chunk_id = self.chunk_counter.load(std::sync::atomic::Ordering::SeqCst);
                        if chunk_id % 100 == 0 {
                            let buffered = suppressor.buffered_samples();
                            let length_delta = (before_len as i32 - after_len as i32).abs();

                            debug!("🔇 Noise suppression health: in={}, out={}, delta={}, buffered={}, RMS={:.4}",
                                   before_len, after_len, length_delta, buffered,
                                   if !mono_data.is_empty() {
                                       (mono_data.iter().map(|&x| x * x).sum::<f32>() / mono_data.len() as f32).sqrt()
                                   } else { 0.0 });

                            // WARN if accumulating samples (potential latency buildup)
                            if buffered > 1000 {
                                warn!("⚠️ RNNoise accumulating samples: {} buffered (potential latency issue!)",
                                      buffered);
                            }

                            // WARN if significant length mismatch
                            if length_delta > 50 {
                                warn!("⚠️ RNNoise length mismatch: input={} output={} (delta={})",
                                      before_len, after_len, length_delta);
                            }
                        }
                    }
                }
            }

            // STEP 3: Apply EBU R128 normalization (professional loudness standard)
            if let Ok(mut normalizer_lock) = self.normalizer.lock() {
                if let Some(ref mut normalizer) = *normalizer_lock {
                    mono_data = normalizer.normalize_loudness(&mono_data);

                    // Log normalization occasionally for debugging
                    let chunk_id = self.chunk_counter.load(std::sync::atomic::Ordering::SeqCst);
                    if chunk_id % 200 == 0 && !mono_data.is_empty() {
                        let rms = (mono_data.iter().map(|&x| x * x).sum::<f32>() / mono_data.len() as f32).sqrt();
                        let peak = mono_data.iter().map(|&x| x.abs()).fold(0.0f32, f32::max);
                        debug!("🎤 After normalization chunk {}: RMS={:.4}, Peak={:.4}", chunk_id, rms, peak);
                    }
                }
            }
        }

        // Create audio chunk with stream-specific timestamp (get ID first for logging)
        let chunk_id = self.chunk_counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);

        // RAW AUDIO: No gain applied here - will be applied AFTER mixing
        // This prevents amplifying system audio bleed-through in the microphone

        // DIAGNOSTIC: Log audio levels for debugging (especially mic issues)
        // if chunk_id % 100 == 0 && !mono_data.is_empty() {
        //     let raw_rms = (mono_data.iter().map(|&x| x * x).sum::<f32>() / mono_data.len() as f32).sqrt();
        //     let raw_peak = mono_data.iter().map(|&x| x.abs()).fold(0.0f32, f32::max);

        //         info!("🎙️ [{:?}] Chunk {} - Raw: RMS={:.6}, Peak={:.6}",
        //               self.device_type, chunk_id, raw_rms, raw_peak);

        //     // Warn if microphone is completely silent
        //     if matches!(self.device_type, DeviceType::Microphone) && raw_rms == 0.0 && raw_peak == 0.0 {
        //         warn!("⚠️ Microphone producing ZERO audio - check permissions or hardware!");
        //     }
        // }
        // else if chunk_id % 100 == 0 && matches!(self.device_type, DeviceType::System) {
        //     let raw_rms = (mono_data.iter().map(|&x| x * x).sum::<f32>() / mono_data.len() as f32).sqrt();
        //     let raw_peak = mono_data.iter().map(|&x| x.abs()).fold(0.0f32, f32::max);
        //     info!("🔊 [{:?}] Chunk {} - Raw: RMS={:.6}, Peak={:.6}",
        //       self.device_type, chunk_id, raw_rms, raw_peak);
            
        //     // Warn if system audio is completely silent
        //     if raw_rms == 0.0 && raw_peak == 0.0 {
        //         warn!("⚠️ System audio producing ZERO audio - check permissions or hardware!");
        //     }
        // }

        // Use global recording timestamp for proper synchronization
        let timestamp = self.state.get_recording_duration().unwrap_or(0.0);

        // RAW AUDIO CHUNK: No gain applied - will be mixed and gained downstream
        // Use 48kHz if we resampled, otherwise use original rate
        let audio_chunk = AudioChunk {
            data: mono_data,  // Raw audio (resampled if needed), no gain yet
            sample_rate: if self.needs_resampling { 48000 } else { self.sample_rate },
            timestamp,
            chunk_id,
            device_type: self.device_type.clone(),
            source_windows: Vec::new(),
        };

        // NOTE: Raw audio is NOT sent to recording saver to prevent echo
        // Only the mixed audio (from AudioPipeline) is saved to file (see pipeline.rs:726-736)
        // This ensures we only record once: mic + system properly mixed
        // Individual raw streams go only to the transcription pipeline below

        // Send to processing pipeline for transcription
        if let Err(e) = self.state.send_audio_chunk(audio_chunk) {
            // Check if this is the "pipeline not ready" error
            if e.to_string().contains("Audio pipeline not ready") {
                // This is expected during initialization, just log it as debug
                debug!("Audio pipeline not ready yet, skipping chunk {}", chunk_id);
                return;
            }

            warn!("Failed to send audio chunk: {}", e);
            // More specific error handling based on failure reason
            let error = if e.to_string().contains("channel closed") {
                AudioError::ChannelClosed
            } else if e.to_string().contains("full") {
                AudioError::BufferOverflow
            } else {
                AudioError::ProcessingFailed
            };
            self.state.report_error(error);
        } else {
            debug!("Sent audio chunk {} ({} samples)", chunk_id, data.len());
        }
    }

    /// Handle stream errors with enhanced disconnect detection
    pub fn handle_stream_error(&self, error: cpal::StreamError) {
        error!("Audio stream error for {}: {}", self.device.name, error);

        let error_str = error.to_string().to_lowercase();

        // Enhanced error detection for device disconnection
        let audio_error = if error_str.contains("device is no longer available")
            || error_str.contains("device not found")
            || error_str.contains("device disconnected")
            || error_str.contains("no such device")
            || error_str.contains("device unavailable")
            || error_str.contains("device removed")
        {
            warn!("🔌 Device disconnect detected for: {}", self.device.name);
            AudioError::DeviceDisconnected
        } else if error_str.contains("permission") || error_str.contains("access denied") {
            AudioError::PermissionDenied
        } else if error_str.contains("channel closed") {
            AudioError::ChannelClosed
        } else if error_str.contains("stream") && error_str.contains("failed") {
            AudioError::StreamFailed
        } else {
            warn!("Unknown audio error: {}", error);
            AudioError::StreamFailed
        };

        self.state.report_error(audio_error);
    }
}

/// VAD-driven audio processing pipeline
/// Uses Voice Activity Detection to segment speech in real-time and send only speech to Whisper
pub struct AudioPipeline {
    receiver: mpsc::UnboundedReceiver<AudioChunk>,
    transcription_sender: mpsc::UnboundedSender<AudioChunk>,
    state: Arc<RecordingState>,
    vad_processor: ContinuousVadProcessor,
    sample_rate: u32,
    chunk_id_counter: u64,
    // Performance optimization: reduce logging frequency
    last_summary_time: std::time::Instant,
    processed_chunks: u64,
    // Smart batching for audio metrics
    metrics_batcher: Option<AudioMetricsBatcher>,
    // PROFESSIONAL AUDIO MIXING: Ring buffer + RMS-based mixer
    ring_buffer: AudioMixerRingBuffer,
    mixer: ProfessionalAudioMixer,
    // Recording sender for pre-mixed audio
    recording_sender_for_mixed: Option<mpsc::UnboundedSender<AudioChunk>>,
    // Per mixed window (mic, system) mean-square energy, indexed by window number,
    // used to label VAD segments as You (mic) / Others (system)
    window_energies: Vec<(f64, f64)>,
    source_windows: Vec<AudioSourceWindow>,
    mixed_samples: usize,
    capture_diagnostics: CaptureDiagnostics,
}

impl AudioPipeline {
    pub fn new(
        receiver: mpsc::UnboundedReceiver<AudioChunk>,
        transcription_sender: mpsc::UnboundedSender<AudioChunk>,
        state: Arc<RecordingState>,
        target_chunk_duration_ms: u32,
        sample_rate: u32,
        mic_device_name: String,
        mic_device_kind: super::device_detection::InputDeviceKind,
        system_device_name: String,
        system_device_kind: super::device_detection::InputDeviceKind,
    ) -> Result<Self> {
        // Log device characteristics for adaptive buffering
        info!("🎛️ AudioPipeline initializing with device characteristics:");
        info!("   Mic: '{}' ({:?}) - Buffer: {:?}",
              mic_device_name, mic_device_kind, mic_device_kind.buffer_timeout());
        info!("   System: '{}' ({:?}) - Buffer: {:?}",
              system_device_name, system_device_kind, system_device_kind.buffer_timeout());

        // Device kind information can be used for adaptive buffering in the future
        // For now, we log it for monitoring and potential optimization
        let _ = (mic_device_name, mic_device_kind, system_device_name, system_device_kind);

        // Create VAD processor. The VAD processor handles 48kHz->16kHz resampling
        // internally.
        //
        // Redemption time is how long a silence must last before the VAD closes a
        // speech segment, so it decides how long the audio clips handed to the ASR
        // engine are. Conversational speech pauses constantly for breath and
        // mid-sentence thought, and every pause longer than this becomes a segment
        // boundary and therefore a separate transcription request.
        //
        // This was 400ms, which fragmented a 26-minute meeting into 322 requests with
        // a median length of 3.5s. Whisper is a fixed 30-second-window model: below
        // that it zero-pads the window and leans on its language-model prior, which
        // was trained on web subtitles, so short clips come back as memorised
        // boilerplate ("subscribe to the channel", "thank you") instead of speech.
        // Measured on a real recording, 47% of segment boundaries sat in the
        // 0.42-0.75s range that a longer redemption bridges.
        //
        // 500ms is the live-path policy (see the constant's doc comment). The
        // batch value (2000ms, `import.rs`/`retranscription.rs`) was tried here
        // first, but under continuous system audio it kept a VAD segment open
        // indefinitely and withheld live transcript emission, so live and batch
        // deliberately diverge. Bounded live segments under continuous speech
        // are tracked in #756.
        let vad_processor =
            ContinuousVadProcessor::new_live(sample_rate, VAD_REDEMPTION_TIME_MS)?;
        info!(
            "VAD-driven pipeline: segments dispatched per speech burst (redemption_time={}ms)",
            VAD_REDEMPTION_TIME_MS
        );

        // Initialize professional audio mixing components
        let ring_buffer = AudioMixerRingBuffer::new(sample_rate);
        let mixer = ProfessionalAudioMixer::new(sample_rate);

        // Note: target_chunk_duration_ms is ignored - VAD controls segmentation now
        let _ = target_chunk_duration_ms;

        Ok(Self {
            receiver,
            transcription_sender,
            state,
            vad_processor,
            sample_rate,
            chunk_id_counter: 0,
            // Performance optimization: reduce logging frequency
            last_summary_time: std::time::Instant::now(),
            processed_chunks: 0,
            // Initialize metrics batcher for smart batching
            metrics_batcher: Some(AudioMetricsBatcher::new()),
            // Initialize professional audio mixing
            ring_buffer,
            mixer,
            recording_sender_for_mixed: None,  // Will be set by manager
            window_energies: Vec::new(),
            source_windows: Vec::new(),
            mixed_samples: 0,
            capture_diagnostics: CaptureDiagnostics::default(),
        })
    }

    /// Run the VAD-driven audio processing pipeline
    pub async fn run(mut self) -> Result<()> {
        info!("VAD-driven audio pipeline started - segments sent in real-time based on speech detection");

        // CRITICAL FIX: Continue processing until channel is closed, not based on recording state
        // This ensures ALL chunks are processed during shutdown, fixing premature meeting completion
        // Previous bug: Loop checked `while self.state.is_recording()` which caused early exit when
        // stop_recording() was called, losing flush signals and remaining chunks in the pipeline
        let mut last_chunk_timestamp = 0.0;
        loop {
            // Receive audio chunks with timeout
            match tokio::time::timeout(
                std::time::Duration::from_millis(50), // Shorter timeout for responsiveness
                self.receiver.recv()
            ).await {
                Ok(Some(chunk)) => {
                    // PERFORMANCE OPTIMIZATION: Eliminate per-chunk logging overhead
                    // Logging in hot paths causes severe performance degradation
                    self.processed_chunks += 1;

                    // Smart batching: collect metrics instead of logging every chunk
                    if let Some(ref batcher) = self.metrics_batcher {
                        let avg_level = chunk.data.iter().map(|&x| x.abs()).sum::<f32>() / chunk.data.len() as f32;
                        let duration_ms = chunk.data.len() as f64 / chunk.sample_rate as f64 * 1000.0;

                        batch_audio_metric!(
                            Some(batcher),
                            chunk.chunk_id,
                            chunk.data.len(),
                            duration_ms,
                            avg_level
                        );
                    }

                    // CRITICAL: Log summary only every 200 chunks OR every 60 seconds (99.5% reduction)
                    // This eliminates I/O overhead in the audio processing hot path
                    // Use performance-optimized debug macro that compiles to nothing in release builds
                    if self.processed_chunks % 200 == 0 || self.last_summary_time.elapsed().as_secs() >= 60 {
                        perf_debug!("Pipeline processed {} chunks, current chunk: {} ({} samples)",
                                   self.processed_chunks, chunk.chunk_id, chunk.data.len());
                        self.last_summary_time = std::time::Instant::now();
                    }

                    // STEP 1: Add raw audio to ring buffer for mixing
                    // Microphone audio is already normalized at capture level (AudioCapture)
                    // System audio remains raw
                    last_chunk_timestamp = chunk.timestamp;
                    self.ring_buffer.add_samples(chunk.device_type, chunk.data);
                }
                Ok(None) => {
                    info!("Audio pipeline: sender closed after processing {} chunks", self.processed_chunks);
                    break;
                }
                Err(_) => {} // Check the mixing deadline even if a peer stream is absent.
            }
            let now = Instant::now();
            while let Some(window) = self.ring_buffer.extract_window(now) {
                self.process_mix_window(window, last_chunk_timestamp);
            }
        }

        // Drain queued audio first, without waiting for a peer that has closed.
        while let Some(window) = self.ring_buffer.drain_tail() {
            self.process_mix_window(window, last_chunk_timestamp);
        }
        match self.vad_processor.flush_detected() {
            Ok(segments) => {
                for segment in segments {
                    self.queue_segment(segment);
                }
            }
            Err(e) => warn!("Failed to flush VAD processor: {}", e),
        }

        self.capture_diagnostics.flush(self.mixed_samples, self.sample_rate);
        info!("VAD-driven audio pipeline ended");
        Ok(())
    }

    fn process_mix_window(&mut self, window: MixWindow, timestamp: f64) {
        let MixWindow { mic, system, mic_samples } = window;
        self.window_energies.push((mean_square(&mic), mean_square(&system)));
        self.capture_diagnostics.mic_samples += mic_samples;
        let source_frames = (self.sample_rate as usize * SOURCE_WINDOW_MS / 1000).max(1);
        for (index, (mic, system)) in mic.chunks(source_frames).zip(system.chunks(source_frames)).enumerate() {
            let start = self.mixed_samples + index * source_frames;
            let mic_energy = mean_square(mic);
            if mic_energy >= CAPTURE_SIGNAL_FLOOR {
                self.capture_diagnostics.mic_signal_windows += 1;
            }
            self.source_windows.push(AudioSourceWindow {
                start: start as f64 / f64::from(self.sample_rate),
                end: (start + mic.len()) as f64 / f64::from(self.sample_rate),
                mic_energy,
                system_energy: mean_square(system),
            });
        }
        self.mixed_samples += mic.len();

        // Capture already normalizes the mic. Keep system audio at its natural level.
        let mixed = self.mixer.mix_window(&mic, &system);
        match self.vad_processor.process_detected_audio(&mixed) {
            Ok(segments) => {
                // A completed candidate counts as speech only if it passes the local turn gate.
                if self.vad_processor.speech_active() {
                    crate::calendar::silence::note_speech();
                }
                for segment in segments {
                    self.queue_segment(segment);
                }
            }
            Err(e) => {
                warn!("VAD error: {}", e);
                note_transcription_diagnostic("transcript-vad", &format!(
                    "end_ms={} outcome=error", self.mixed_samples * 1000 / self.sample_rate as usize,
                ));
            }
        }
        if self.mixed_samples - self.capture_diagnostics.start_sample
            >= self.sample_rate as usize * CAPTURE_DIAGNOSTIC_SECONDS
        {
            self.capture_diagnostics.flush(self.mixed_samples, self.sample_rate);
        }

        if let Some(sender) = &self.recording_sender_for_mixed {
            let _ = sender.send(AudioChunk {
                data: mixed,
                sample_rate: self.sample_rate,
                timestamp,
                chunk_id: self.chunk_id_counter,
                device_type: DeviceType::Microphone,
                source_windows: Vec::new(),
            });
        }
    }

    fn queue_segment(&mut self, detected: DetectedSpeech) {
        let is_short = detected.is_short();
        let segment = detected.segment;
        // Both providers accept at least 50ms of input (800 samples at 16kHz).
        if segment.samples.len() < 800 {
            return;
        }
        const ASR_SAMPLE_RATE: u32 = 16000;
        let mut start_sec = segment.start_timestamp_ms / 1000.0;
        let end_sec = segment.end_timestamp_ms / 1000.0;
        let mut samples = segment.samples;
        let start_index = self.source_windows.partition_point(|window| window.end <= start_sec);
        let end_index = self.source_windows.partition_point(|window| window.start < end_sec);
        let source_windows = &self.source_windows[start_index..end_index];
        let speaker = if is_short {
            let voiced = detected.voiced_ms.start / 1000.0..detected.voiced_ms.end / 1000.0;
            let mut outcome = "short_local_queued";
            if source_for_interval(source_windows, voiced.start, voiced.end)
                != Some(DeviceType::Microphone)
            {
                let Some(span) = short_mic_slice(source_windows, voiced) else {
                    note_transcription_diagnostic("transcript-vad", &format!(
                        "start_ms={:.0} end_ms={:.0} outcome=short_not_clear_local",
                        detected.voiced_ms.start, detected.voiced_ms.end,
                    ));
                    return;
                };
                let first = ((span.start - start_sec) * f64::from(ASR_SAMPLE_RATE)).round() as usize;
                let last = (((span.end - start_sec) * f64::from(ASR_SAMPLE_RATE)).round() as usize)
                    .min(samples.len());
                if last.saturating_sub(first) < 800 {
                    return;
                }
                samples.truncate(last);
                samples.drain(..first);
                start_sec += first as f64 / f64::from(ASR_SAMPLE_RATE);
                outcome = "short_local_trimmed";
            }
            note_transcription_diagnostic("transcript-vad", &format!(
                "start_ms={:.0} end_ms={:.0} outcome={outcome}",
                detected.voiced_ms.start, detected.voiced_ms.end,
            ));
            DeviceType::Microphone
        } else {
            self.label_speaker(segment.start_timestamp_ms, segment.end_timestamp_ms)
        };

        crate::calendar::silence::note_speech();
        let chunk = AudioChunk {
            data: samples,
            sample_rate: ASR_SAMPLE_RATE,
            timestamp: start_sec,
            chunk_id: self.chunk_id_counter,
            device_type: speaker,
            source_windows: source_windows.to_vec(),
        };
        if let Err(e) = self.transcription_sender.send(chunk) {
            warn!("Failed to send VAD segment: {}", e);
        } else {
            self.chunk_id_counter += 1;
            self.capture_diagnostics.vad_queued += 1;
        }
    }

    /// Label a VAD segment You/Others from the recorded per-window energies.
    fn label_speaker(&self, start_ms: f64, end_ms: f64) -> DeviceType {
        let window_ms = self.ring_buffer.window_ms;
        let (mic_e, sys_e) = segment_energies(&self.window_energies, window_ms, start_ms, end_ms);
        let label = label_segment_speaker(&self.window_energies, window_ms, start_ms, end_ms);
        info!("🗣️ Speaker label {:?} for segment {:.0}-{:.0}ms: mic_e={:.3e}, sys_e={:.3e} (ratio={})",
              label, start_ms, end_ms, mic_e, sys_e, SPEAKER_RATIO);
        label
    }
}

/// Simple audio pipeline manager
pub struct AudioPipelineManager {
    pipeline_handle: Option<JoinHandle<Result<()>>>,
    audio_sender: Option<mpsc::UnboundedSender<AudioChunk>>,
}

impl AudioPipelineManager {
    pub fn new() -> Self {
        Self {
            pipeline_handle: None,
            audio_sender: None,
        }
    }

    /// Start the audio pipeline with device information for adaptive buffering
    pub fn start(
        &mut self,
        state: Arc<RecordingState>,
        transcription_sender: mpsc::UnboundedSender<AudioChunk>,
        target_chunk_duration_ms: u32,
        sample_rate: u32,
        recording_sender: Option<mpsc::UnboundedSender<AudioChunk>>,
        mic_device_name: String,
        mic_device_kind: super::device_detection::InputDeviceKind,
        system_device_name: String,
        system_device_kind: super::device_detection::InputDeviceKind,
    ) -> Result<()> {
        // Log device information for adaptive buffering
        info!("🎙️ Starting pipeline with device info:");
        info!("   Microphone: '{}' ({:?})", mic_device_name, mic_device_kind);
        info!("   System Audio: '{}' ({:?})", system_device_name, system_device_kind);

        // Create audio processing channel
        let (audio_sender, audio_receiver) = mpsc::unbounded_channel::<AudioChunk>();


        // Create and start pipeline with device information for adaptive mixing
        let mut pipeline = AudioPipeline::new(
            audio_receiver,
            transcription_sender,
            state.clone(),
            target_chunk_duration_ms,
            sample_rate,
            mic_device_name,
            mic_device_kind,
            system_device_name,
            system_device_kind,
        )?;
        state.set_audio_sender(audio_sender.clone());

        // CRITICAL FIX: Connect recording sender to receive pre-mixed audio
        // This ensures both mic AND system audio are captured in recordings
        pipeline.recording_sender_for_mixed = recording_sender;

        let handle = tokio::spawn(async move {
            pipeline.run().await
        });

        self.pipeline_handle = Some(handle);
        self.audio_sender = Some(audio_sender);

        info!("Audio pipeline manager started with mixed audio recording");
        Ok(())
    }

    /// Stop the audio pipeline
    pub async fn stop(&mut self) -> Result<()> {
        // Drop the sender to close the pipeline
        self.audio_sender = None;

        // Wait for pipeline to finish
        if let Some(handle) = self.pipeline_handle.take() {
            match handle.await {
                Ok(result) => result,
                Err(e) => {
                    error!("Pipeline task failed: {}", e);
                    Ok(())
                }
            }
        } else {
            Ok(())
        }
    }

}

impl Default for AudioPipelineManager {
    fn default() -> Self {
        Self::new()
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_live_vad_redemption_matches_pro_policy() {
        // Live uses the established 500ms pause policy; it does not bound
        // uninterrupted speech. Batch import/retranscription use 2000ms.
        // See #679 and #756.
        assert_eq!(VAD_REDEMPTION_TIME_MS, 500);
    }


    #[test]
    fn waits_for_a_short_mic_turn_crossing_the_mixer_boundary() {
        let now = Instant::now();
        let mut buffer = AudioMixerRingBuffer::new(16000);
        let window = buffer.window_size_samples;
        let late_tail = 768; // 48ms, the size of one gap in the field capture counters.
        let initial_voice = 1_440;

        buffer.add_samples(DeviceType::System, vec![0.0; window]);
        let mut first_mic = vec![0.0; window - late_tail];
        first_mic[window - late_tail - initial_voice..].fill(0.25);
        buffer.add_samples(DeviceType::Microphone, first_mic);
        assert!(buffer.extract_window(now).is_none());

        buffer.add_samples(DeviceType::Microphone, vec![0.25; late_tail]);
        let first = buffer.extract_window(now + Duration::from_millis(100)).unwrap();
        assert_eq!(first.mic_samples, window);
        assert!(first.mic[..window - initial_voice - late_tail].iter().all(|&x| x == 0.0));
        assert!(first.mic[window - initial_voice - late_tail..].iter().all(|&x| x == 0.25));
        assert!(first.system.iter().all(|&x| x == 0.0));
    }

    #[test]
    fn missing_peer_only_delays_a_window_until_the_grace_deadline() {
        let now = Instant::now();
        let mut buffer = AudioMixerRingBuffer::new(16000);
        let window = buffer.window_size_samples;
        buffer.add_samples(DeviceType::Microphone, vec![0.25; window]);
        assert!(buffer.extract_window(now).is_none());
        assert!(buffer.extract_window(now + MIX_PEER_GRACE - Duration::from_millis(1)).is_none());
        let mixed = buffer.extract_window(now + MIX_PEER_GRACE).unwrap();
        assert_eq!(mixed.mic_samples, window);
        assert!(mixed.system.iter().all(|&x| x == 0.0));
        assert!(buffer.drain_tail().is_none());
    }

    #[tokio::test]
    async fn drains_partial_mic_and_system_window_at_shutdown() {
        use super::super::device_detection::InputDeviceKind;

        let rate = 16000;
        let (capture_tx, capture_rx) = mpsc::unbounded_channel();
        let (transcription_tx, _transcription_rx) = mpsc::unbounded_channel();
        let (recording_tx, mut recording_rx) = mpsc::unbounded_channel();
        let mut pipeline = AudioPipeline::new(
            capture_rx, transcription_tx, RecordingState::new(), 0, rate,
            "Fixture mic".into(), InputDeviceKind::Wired,
            "Fixture system".into(), InputDeviceKind::Wired,
        ).unwrap();
        pipeline.recording_sender_for_mixed = Some(recording_tx);

        // The last raw window is 200ms. Only its first 100ms has matching system samples.
        for (index, (kind, audio)) in [
            (DeviceType::System, vec![0.125; 1600]),
            (DeviceType::Microphone, vec![0.25; 3200]),
        ].into_iter().enumerate() {
            capture_tx.send(AudioChunk {
                data: audio, sample_rate: rate, timestamp: 0.0, chunk_id: index as u64,
                device_type: kind, source_windows: Vec::new(),
            }).unwrap();
        }
        drop(capture_tx);

        pipeline.run().await.unwrap();
        let final_window = recording_rx.try_recv().expect("queued audio must survive capture shutdown");
        assert_eq!(final_window.data[..1600], vec![0.375; 1600]);
        assert_eq!(final_window.data[1600..], vec![0.25; 1600]);
        assert!(recording_rx.try_recv().is_err(), "shutdown should send the tail once");
    }

    #[tokio::test]
    async fn short_voice_gate_accepts_only_clear_local_speech() {
        use super::super::device_detection::InputDeviceKind;

        let (_capture_tx, capture_rx) = mpsc::unbounded_channel();
        let (transcription_tx, mut transcription_rx) = mpsc::unbounded_channel();
        let mut pipeline = AudioPipeline::new(
            capture_rx, transcription_tx, RecordingState::new(), 0, 16000,
            "Fixture mic".into(), InputDeviceKind::Wired,
            "Fixture system".into(), InputDeviceKind::Wired,
        ).unwrap();

        let speech = || DetectedSpeech {
            segment: super::super::vad::SpeechSegment {
                samples: vec![0.01; 16000],
                start_timestamp_ms: 900.0,
                end_timestamp_ms: 1900.0,
                confidence: 0.9,
            },
            voiced_ms: 1200.0..1440.0,
        };
        let windows = |mic_energy, system_energy| (30..36).map(|i| AudioSourceWindow {
            start: i as f64 * 0.04,
            end: (i + 1) as f64 * 0.04,
            mic_energy,
            system_energy,
        }).collect();

        pipeline.source_windows = windows(1e-5, 1e-6);
        pipeline.queue_segment(speech());
        let recovered = transcription_rx.try_recv().unwrap();
        assert_eq!(recovered.device_type, DeviceType::Microphone);
        assert_eq!(recovered.source_for_interval(1.2, 1.44), Some(DeviceType::Microphone));

        pipeline.source_windows = windows(1e-5, 1e-5);
        pipeline.queue_segment(speech());
        assert!(transcription_rx.try_recv().is_err(), "mixed candidate is ambiguous");

        pipeline.source_windows = windows(1e-10, 1e-10);
        pipeline.queue_segment(speech());
        assert!(transcription_rx.try_recv().is_err(), "near silence must not reach recognition");

        pipeline.source_windows = windows(1e-6, 1e-5);
        pipeline.queue_segment(speech());
        assert!(transcription_rx.try_recv().is_err(), "remote candidate retains the prior gate");
    }

    #[tokio::test]
    async fn short_local_tail_survives_an_adjacent_remote_turn_without_sending_remote_audio() {
        use super::super::{device_detection::InputDeviceKind, vad::SpeechSegment};

        let (_capture_tx, capture_rx) = mpsc::unbounded_channel();
        let (transcription_tx, mut transcription_rx) = mpsc::unbounded_channel();
        let mut pipeline = AudioPipeline::new(
            capture_rx, transcription_tx, RecordingState::new(), 0, 16000,
            "Fixture mic".into(), InputDeviceKind::Wired,
            "Fixture system".into(), InputDeviceKind::Wired,
        ).unwrap();
        pipeline.source_windows = (30..34).map(|i| AudioSourceWindow {
            start: i as f64 * 0.04,
            end: (i + 1) as f64 * 0.04,
            mic_energy: if i == 30 { 0.00001 } else { 0.0001 },
            system_energy: if i == 30 { 0.01 } else { 0.00001 },
        }).collect();
        assert_eq!(source_for_interval(&pipeline.source_windows, 1.2, 1.35), None);
        let mut audio = vec![0.01; 16000];
        audio[..5440].fill(-0.5); // Remote speech before 1.24s.
        pipeline.queue_segment(DetectedSpeech {
            voiced_ms: 1200.0..1350.0,
            segment: SpeechSegment {
                samples: audio,
                start_timestamp_ms: 900.0,
                end_timestamp_ms: 1900.0,
                confidence: 0.9,
            },
        });
        let recovered = transcription_rx.try_recv().expect("clear local tail must reach ASR");
        assert_eq!(recovered.device_type, DeviceType::Microphone);
        assert!((recovered.timestamp - 1.24).abs() < 1e-6);
        assert_eq!(recovered.data, vec![0.01; 1760]);
        assert_eq!(recovered.source_for_interval(1.24, 1.35), Some(DeviceType::Microphone));
        assert!(transcription_rx.try_recv().is_err());
    }

    #[test]
    fn short_mic_fallback_rejects_echo_like_mix_and_separated_spikes() {
        let windows: Vec<_> = (0..6).map(|i| AudioSourceWindow {
            start: i as f64 * 0.04,
            end: (i + 1) as f64 * 0.04,
            mic_energy: if i % 2 == 0 { 1e-4 } else { 2e-5 },
            system_energy: 1e-5,
        }).collect();
        assert!(short_mic_slice(&windows, 0.0..0.24).is_none());
    }

    #[test]
    fn interval_source_evidence_does_not_assign_adjacent_remote_speech_to_mic() {
        let windows: Vec<_> = (0..10).map(|i| AudioSourceWindow {
            start: i as f64 * 0.04,
            end: (i + 1) as f64 * 0.04,
            mic_energy: if i < 7 { 0.01 } else { 0.0 },
            system_energy: if i < 7 { 0.0 } else { 0.01 },
        }).collect();
        assert_eq!(source_for_interval(&windows, 0.0, 0.24), Some(DeviceType::Microphone));
        assert_eq!(source_for_interval(&windows, 0.29, 0.4), Some(DeviceType::System));
        assert_eq!(source_for_interval(&windows, 0.0, 0.4), None);
    }

    const W: f64 = 600.0;

    #[test]
    fn test_speaker_label_mic_dominant() {
        let e = vec![(0.01, 0.001); 5];
        assert_eq!(label_segment_speaker(&e, W, 0.0, 3000.0), DeviceType::Microphone);
    }

    #[test]
    fn test_speaker_label_system_dominant() {
        let e = vec![(0.001, 0.01); 5];
        assert_eq!(label_segment_speaker(&e, W, 0.0, 3000.0), DeviceType::System);
        // Mic slightly louder but under the ratio (bleed) -> Others
        let e = vec![(0.012, 0.01); 5];
        assert_eq!(label_segment_speaker(&e, W, 0.0, 3000.0), DeviceType::System);
    }

    #[test]
    fn test_speaker_label_silence_defaults_to_others() {
        let e = vec![(0.0, 0.0); 5];
        assert_eq!(label_segment_speaker(&e, W, 0.0, 3000.0), DeviceType::System);
        // Segment past the recorded windows -> no energy -> Others
        assert_eq!(label_segment_speaker(&e, W, 6000.0, 7000.0), DeviceType::System);
    }

    #[test]
    fn test_speaker_label_segment_spanning_mixed_windows() {
        // Windows 0-1 system talk, windows 2-4 mic talk
        let e = vec![(0.0, 0.01), (0.0, 0.01), (0.02, 0.0), (0.02, 0.0), (0.02, 0.0)];
        // Segment covering only the tail of window 1 and windows 2-4 -> mic dominates
        assert_eq!(label_segment_speaker(&e, W, 1100.0, 3000.0), DeviceType::Microphone);
        // Segment mostly in system windows with a sliver of mic -> Others
        assert_eq!(label_segment_speaker(&e, W, 0.0, 1300.0), DeviceType::System);
        // Partial overlap weighting: 100ms of window 1 counts 1/6
        let (mic_e, sys_e) = segment_energies(&e, W, 1100.0, 1800.0);
        assert!((sys_e - 0.01 / 6.0).abs() < 1e-12);
        assert!((mic_e - 0.02).abs() < 1e-12);
    }
}
