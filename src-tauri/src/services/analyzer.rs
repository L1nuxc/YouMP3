use anyhow::{anyhow, Result};
use rustfft::{num_complex::Complex, FftPlanner};
use serde_json::{json, Value};
use std::fs::File;
use std::path::Path;
use std::process::Stdio;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use tokio::process::Command;

const SAMPLE_RATE: f32 = 44100.0;
const MAX_PCM_BYTES: usize = 40 * 1024 * 1024;
const MAX_ANALYZE_SECONDS: f64 = 180.0;
const WAVEFORM_BINS: usize = 900;
const PITCH_CLASSES: [&str; 12] = [
    "C", "C#", "D", "Eb", "E", "F", "F#", "G", "Ab", "A", "Bb", "B",
];
// Temperley / Krumhansl-Schmuckler pitch profiles
const MAJOR_PROFILE: [f64; 12] = [
    6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88,
];
const MINOR_PROFILE: [f64; 12] = [
    6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17,
];

/// Lower the current worker thread priority to `BELOW_NORMAL` on Windows so background
/// DSP analysis and waveform generation never interfere with UI smoothness or WASAPI playback.
#[cfg(windows)]
pub fn set_current_thread_below_normal() {
    unsafe {
        use windows_sys::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
        };
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
}

#[cfg(not(windows))]
pub fn set_current_thread_below_normal() {}

/// Probe audio duration natively via Symphonia without spawning `ffmpeg.exe`.
pub fn probe_duration_native(audio_file: &Path) -> Option<f64> {
    let file = File::open(audio_file).ok()?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = audio_file.extension().and_then(|s| s.to_str()) {
        hint.with_extension(ext);
    }
    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .ok()?;
    let track = probed
        .format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)?;
    let sr = track.codec_params.sample_rate? as f64;
    let n_frames = track.codec_params.n_frames? as f64;
    let dur = n_frames / sr;
    if dur.is_finite() && dur > 0.0 {
        Some(dur)
    } else {
        None
    }
}

/// Decode an audio file natively with Symphonia into mono 44.1 kHz f32 PCM samples
/// (up to `max_seconds`). Zero external processes spawned.
fn decode_symphonia_mono_44k(audio_file: &Path, max_seconds: f64) -> Result<Vec<f32>> {
    let file = File::open(audio_file)?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = audio_file.extension().and_then(|s| s.to_str()) {
        hint.with_extension(ext);
    }

    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(|e| anyhow!("Symphonia probe failed: {e}"))?;

    let mut format = probed.format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or_else(|| anyhow!("No audio track found"))?;
    let track_id = track.id;
    let codec_params = track.codec_params.clone();
    let mut decoder = symphonia::default::get_codecs()
        .make(&codec_params, &DecoderOptions::default())
        .map_err(|e| anyhow!("Symphonia decoder unavailable: {e}"))?;

    let max_out_samples = (max_seconds * SAMPLE_RATE as f64) as usize;
    let mut out_samples: Vec<f32> = Vec::with_capacity(max_out_samples.min(44100 * 60));
    let mut sample_buf: Option<SampleBuffer<f32>> = None;

    // Linear resampling state across packet boundaries
    let mut src_pos: f64 = 0.0;
    let mut prev_sample: f32 = 0.0;
    let mut has_prev = false;

    loop {
        if out_samples.len() >= max_out_samples {
            break;
        }
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymphoniaError::IoError(e))
                if e.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(SymphoniaError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(_) => break,
        };
        if packet.track_id() != track_id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(_) => break,
        };
        let spec = *decoded.spec();
        let channels = spec.channels.count().max(1);
        let src_rate = spec.rate.max(1) as f64;
        let frames = decoded.frames();
        if frames == 0 {
            continue;
        }

        let buf = sample_buf.get_or_insert_with(|| {
            SampleBuffer::<f32>::new(decoded.capacity() as u64, spec)
        });
        if buf.capacity() < frames * channels {
            *buf = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
        }
        buf.copy_interleaved_ref(decoded);
        let interleaved = buf.samples();

        // Mix down to mono
        let mut mono = Vec::with_capacity(frames);
        for frame in interleaved.chunks_exact(channels) {
            let mut sum = 0.0f32;
            for &s in frame {
                if s.is_finite() {
                    sum += s;
                }
            }
            mono.push(sum / channels as f32);
        }

        if (src_rate - SAMPLE_RATE as f64).abs() < 1.0 {
            let take = mono.len().min(max_out_samples - out_samples.len());
            out_samples.extend_from_slice(&mono[..take]);
        } else {
            let step = src_rate / SAMPLE_RATE as f64;
            let len = mono.len();
            while (src_pos as usize) < len && out_samples.len() < max_out_samples {
                let idx = src_pos.floor() as isize;
                let frac = (src_pos - idx as f64) as f32;
                let s0 = if idx < 0 {
                    if has_prev { prev_sample } else { mono[0] }
                } else {
                    mono[idx as usize]
                };
                let s1 = mono[((idx + 1).max(0) as usize).min(len - 1)];
                out_samples.push(s0 + (s1 - s0) * frac);
                src_pos += step;
            }
            src_pos -= len as f64;
            if let Some(&last) = mono.last() {
                prev_sample = last;
                has_prev = true;
            }
        }
    }

    if out_samples.is_empty() {
        return Err(anyhow!("Decoded 0 audio samples"));
    }
    Ok(out_samples)
}

/// Native Rust waveform generator via Symphonia (0 `ffmpeg.exe` processes!).
/// Runs on a `BELOW_NORMAL` priority blocking thread and returns 900 sqrt-normalized peaks.
pub async fn compute_waveform_native(audio_file: &Path, hint_duration: f64) -> Result<Value> {
    let path = audio_file.to_path_buf();
    tokio::task::spawn_blocking(move || {
        set_current_thread_below_normal();
        compute_waveform_symphonia_sync(&path, hint_duration)
    })
    .await?
}

fn compute_waveform_symphonia_sync(audio_file: &Path, hint_duration: f64) -> Result<Value> {
    let file = File::open(audio_file)?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = audio_file.extension().and_then(|s| s.to_str()) {
        hint.with_extension(ext);
    }

    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(|e| anyhow!("Symphonia probe failed: {e}"))?;

    let mut format = probed.format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or_else(|| anyhow!("No audio track found"))?;
    let track_id = track.id;
    let codec_params = track.codec_params.clone();
    let known_rate = codec_params.sample_rate.unwrap_or(0) as f64;
    let known_frames = codec_params.n_frames.unwrap_or(0) as f64;

    let mut decoder = symphonia::default::get_codecs()
        .make(&codec_params, &DecoderOptions::default())
        .map_err(|e| anyhow!("Symphonia decoder unavailable: {e}"))?;

    let expected_total_frames: Option<f64> = if known_frames > 0.0 {
        Some(known_frames)
    } else if hint_duration.is_finite() && hint_duration > 0.0 && known_rate > 0.0 {
        Some(hint_duration * known_rate)
    } else {
        None
    };

    let mut peaks = vec![0.0f64; WAVEFORM_BINS];
    // Fallback fine-grained bucket buffer when total frame count isn't known in advance
    let mut raw_block_peaks: Vec<f64> = if expected_total_frames.is_none() {
        Vec::with_capacity(4096)
    } else {
        Vec::new()
    };
    const BLOCK_FRAMES: usize = 512;
    let mut cur_block_peak = 0.0f64;
    let mut cur_block_count = 0usize;

    let mut decoded_frames: u64 = 0;
    let mut actual_rate: f64 = known_rate;
    let mut sample_buf: Option<SampleBuffer<f32>> = None;

    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymphoniaError::IoError(e))
                if e.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(SymphoniaError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(_) => break,
        };
        if packet.track_id() != track_id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(_) => break,
        };
        let spec = *decoded.spec();
        let channels = spec.channels.count().max(1);
        if actual_rate <= 0.0 {
            actual_rate = spec.rate as f64;
        }
        let frames = decoded.frames();
        if frames == 0 {
            continue;
        }

        let buf = sample_buf.get_or_insert_with(|| {
            SampleBuffer::<f32>::new(decoded.capacity() as u64, spec)
        });
        if buf.capacity() < frames * channels {
            *buf = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
        }
        buf.copy_interleaved_ref(decoded);
        let samples = buf.samples();

        if let Some(total_f) = expected_total_frames {
            for (fi, frame) in samples.chunks_exact(channels).enumerate() {
                let mut sum = 0.0f64;
                for &s in frame {
                    if s.is_finite() {
                        sum += s as f64;
                    }
                }
                let v = (sum / channels as f64).abs();
                let global_f = (decoded_frames + fi as u64) as f64;
                let bin = ((global_f / total_f) * WAVEFORM_BINS as f64).floor() as usize;
                let clamped = bin.min(WAVEFORM_BINS - 1);
                if v > peaks[clamped] {
                    peaks[clamped] = v;
                }
            }
        } else {
            for frame in samples.chunks_exact(channels) {
                let mut sum = 0.0f64;
                for &s in frame {
                    if s.is_finite() {
                        sum += s as f64;
                    }
                }
                let v = (sum / channels as f64).abs();
                if v > cur_block_peak {
                    cur_block_peak = v;
                }
                cur_block_count += 1;
                if cur_block_count >= BLOCK_FRAMES {
                    raw_block_peaks.push(cur_block_peak);
                    cur_block_peak = 0.0;
                    cur_block_count = 0;
                }
            }
        }
        decoded_frames += frames as u64;
    }

    if decoded_frames == 0 {
        return Err(anyhow!("Не удалось прочитать аудио."));
    }

    if expected_total_frames.is_none() {
        if cur_block_count > 0 {
            raw_block_peaks.push(cur_block_peak);
        }
        let total_blocks = raw_block_peaks.len().max(1) as f64;
        for (bi, &v) in raw_block_peaks.iter().enumerate() {
            let bin = (((bi as f64) / total_blocks) * WAVEFORM_BINS as f64).floor() as usize;
            let clamped = bin.min(WAVEFORM_BINS - 1);
            if v > peaks[clamped] {
                peaks[clamped] = v;
            }
        }
    }

    let duration = if hint_duration.is_finite() && hint_duration > 0.0 {
        hint_duration
    } else if actual_rate > 0.0 {
        decoded_frames as f64 / actual_rate
    } else {
        return Err(anyhow!("Некорректная длительность аудио."));
    };

    let max_val = peaks
        .iter()
        .copied()
        .fold(0.0f64, f64::max)
        .max(1e-12);
    let normalized: Vec<f64> = peaks
        .into_iter()
        .map(|v| (((v / max_val).sqrt()) * 1000.0).round() / 1000.0)
        .collect();
    Ok(json!({ "duration": duration, "peaks": normalized }))
}

/// Native Rust BPM + Key analyzer:
/// Decodes audio natively via `symphonia` on a `BELOW_NORMAL` priority thread (zero `ffmpeg.exe` spawn!),
/// computing spectral-flux autocorrelation BPM and FFT chromagram Key/Scale via `rustfft`.
/// Falls back to `ffmpeg` only if a file uses an exotic codec not supported by Symphonia.
pub async fn analyze_audio_file(
    ffmpeg_bin: &Path,
    audio_file: &Path,
    need_bpm: bool,
    need_key: bool,
) -> Result<Value> {
    let path = audio_file.to_path_buf();
    let native_res = tokio::task::spawn_blocking(move || {
        set_current_thread_below_normal();
        let samples = decode_symphonia_mono_44k(&path, MAX_ANALYZE_SECONDS)?;
        analyze_f32_samples(&samples, need_bpm, need_key)
    })
    .await?;

    match native_res {
        Ok(val) => Ok(val),
        Err(native_err) => {
            // Preserve user-facing audio validation errors without spawning ffmpeg
            let msg = native_err.to_string();
            if msg.contains("5 секунд") || msg.contains("тишина") {
                return Err(native_err);
            }
            // Fallback for unsupported exotic codecs (e.g. raw Opus)
            analyze_audio_via_ffmpeg_fallback(ffmpeg_bin, audio_file, need_bpm, need_key).await
        }
    }
}

async fn analyze_audio_via_ffmpeg_fallback(
    ffmpeg_bin: &Path,
    audio_file: &Path,
    need_bpm: bool,
    need_key: bool,
) -> Result<Value> {
    let mut cmd = Command::new(ffmpeg_bin);
    #[cfg(windows)]
    {
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    cmd.args([
        "-nostdin",
        "-v",
        "error",
        "-protocol_whitelist",
        "file,pipe",
        "-i",
    ])
    .arg(audio_file)
    .args([
        "-t", "180", "-vn", "-ac", "1", "-ar", "44100", "-f", "f32le", "pipe:1",
    ])
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());

    let output = tokio::time::timeout(std::time::Duration::from_secs(90), cmd.output())
        .await
        .map_err(|_| anyhow!("Не удалось прочитать аудио за отведённое время."))??;

    if !output.status.success() {
        return Err(anyhow!("Не удалось прочитать аудио."));
    }
    if output.stdout.len() > MAX_PCM_BYTES {
        return Err(anyhow!("Файл слишком велик для анализа."));
    }

    let raw = output.stdout;
    tokio::task::spawn_blocking(move || {
        set_current_thread_below_normal();
        let count = raw.len() / 4;
        let mut samples = Vec::with_capacity(count);
        for chunk in raw.chunks_exact(4) {
            let s = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
            samples.push(if s.is_finite() { s } else { 0.0 });
        }
        analyze_f32_samples(&samples, need_bpm, need_key)
    })
    .await?
}

fn analyze_f32_samples(samples: &[f32], need_bpm: bool, need_key: bool) -> Result<Value> {
    if samples.len() < (SAMPLE_RATE as usize) * 5 {
        return Err(anyhow!("Для анализа нужно хотя бы 5 секунд аудио."));
    }
    let mut energy = 0.0f64;
    for &s in samples {
        if s.is_finite() {
            energy += (s as f64) * (s as f64);
        }
    }
    if !energy.is_finite() || energy / (samples.len() as f64) < 1e-9 {
        return Err(anyhow!("В файле тишина."));
    }

    let seconds = (samples.len() as f64 / SAMPLE_RATE as f64).round() as i64;
    let mut result = serde_json::Map::new();
    result.insert("seconds".into(), json!(seconds));
    result.insert("algorithm".into(), json!("RustDSP"));

    if need_bpm {
        let (bpm, conf) = estimate_bpm(samples);
        result.insert("bpm".into(), json!((bpm * 10.0).round() / 10.0));
        result.insert("bpmConfidence".into(), json!((conf * 1000.0).round() / 1000.0));
    }

    if need_key {
        let (key, scale, strength) = estimate_key(samples);
        result.insert("key".into(), json!(key));
        result.insert("scale".into(), json!(scale));
        result.insert("strength".into(), json!((strength * 1000.0).round() / 1000.0));
    }

    Ok(Value::Object(result))
}

fn estimate_bpm(samples: &[f32]) -> (f64, f64) {
    let frame_size = 1024usize;
    let hop = 512usize;
    let num_frames = samples.len().saturating_sub(frame_size) / hop;
    if num_frames < 32 {
        return (120.0, 0.0);
    }

    let mut planner = FftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(frame_size);
    let window: Vec<f32> = (0..frame_size)
        .map(|i| {
            0.5 * (1.0 - (2.0 * std::f32::consts::PI * i as f32 / (frame_size - 1) as f32).cos())
        })
        .collect();

    let mut prev_mag = vec![0.0f32; frame_size / 2];
    let mut flux = Vec::with_capacity(num_frames);
    let mut buf = vec![Complex::new(0.0f32, 0.0f32); frame_size];

    for f in 0..num_frames {
        let start = f * hop;
        for i in 0..frame_size {
            buf[i] = Complex::new(samples[start + i] * window[i], 0.0);
        }
        fft.process(&mut buf);
        let mut frame_flux = 0.0f32;
        for k in 1..(frame_size / 2) {
            let mag = (buf[k].re * buf[k].re + buf[k].im * buf[k].im).sqrt();
            let diff = mag - prev_mag[k];
            if diff > 0.0 {
                frame_flux += diff;
            }
            prev_mag[k] = mag;
        }
        flux.push(frame_flux as f64);
    }

    let mean: f64 = flux.iter().sum::<f64>() / flux.len() as f64;
    for v in &mut flux {
        *v = (*v - mean).max(0.0);
    }

    let fps = SAMPLE_RATE as f64 / hop as f64;
    let min_lag = (fps * 60.0 / 200.0).floor() as usize;
    let max_lag = ((fps * 60.0 / 60.0).ceil() as usize).min(flux.len() / 2);

    let mut best_lag = min_lag.max(1);
    let mut best_val = -1.0f64;
    let mut sum_val = 0.0f64;
    let mut count_val = 0usize;

    for lag in min_lag.max(1)..=max_lag {
        let mut acc = 0.0f64;
        let len = flux.len() - lag;
        for i in 0..len {
            acc += flux[i] * flux[i + lag];
        }
        let norm = acc / (len as f64);
        // Gentle perceptual prior around 90..150 BPM
        let candidate_bpm = fps * 60.0 / lag as f64;
        let prior = (-0.5 * ((candidate_bpm / 120.0).log2() / 0.65).powi(2)).exp();
        let weighted = norm * (0.7 + 0.3 * prior);
        sum_val += weighted;
        count_val += 1;
        if weighted > best_val {
            best_val = weighted;
            best_lag = lag;
        }
    }

    let bpm = (fps * 60.0 / best_lag as f64).clamp(60.0, 200.0);
    let avg = if count_val > 0 {
        sum_val / count_val as f64
    } else {
        1.0
    };
    let confidence = if avg > 1e-12 {
        ((best_val / avg - 1.0) / 3.0).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (bpm, confidence)
}

fn estimate_key(samples: &[f32]) -> (&'static str, &'static str, f64) {
    let frame_size = 4096usize;
    let hop = 4096usize;
    let num_frames = samples.len().saturating_sub(frame_size) / hop;
    if num_frames == 0 {
        return ("C", "major", 0.0);
    }

    let mut planner = FftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(frame_size);
    let window: Vec<f32> = (0..frame_size)
        .map(|i| {
            0.5 * (1.0 - (2.0 * std::f32::consts::PI * i as f32 / (frame_size - 1) as f32).cos())
        })
        .collect();

    let mut chroma = [0.0f64; 12];
    let mut buf = vec![Complex::new(0.0f32, 0.0f32); frame_size];
    let step = (num_frames / 300).max(1);

    for f in (0..num_frames).step_by(step) {
        let start = f * hop;
        for i in 0..frame_size {
            buf[i] = Complex::new(samples[start + i] * window[i], 0.0);
        }
        fft.process(&mut buf);
        for k in 1..(frame_size / 2) {
            let freq = k as f64 * SAMPLE_RATE as f64 / frame_size as f64;
            if !(65.0..=2100.0).contains(&freq) {
                continue;
            }
            let power = (buf[k].re as f64).powi(2) + (buf[k].im as f64).powi(2);
            let midi = 69.0 + 12.0 * (freq / 440.0).log2();
            let pc = ((midi.round() as i32).rem_euclid(12)) as usize;
            chroma[pc] += power.sqrt();
        }
    }

    let mut best_key = "C";
    let mut best_scale = "major";
    let mut best_corr = -2.0f64;

    for root in 0..12 {
        let rotated: [f64; 12] = std::array::from_fn(|i| chroma[(root + i) % 12]);
        let corr_maj = pearson(&rotated, &MAJOR_PROFILE);
        if corr_maj > best_corr {
            best_corr = corr_maj;
            best_key = PITCH_CLASSES[root];
            best_scale = "major";
        }
        let corr_min = pearson(&rotated, &MINOR_PROFILE);
        if corr_min > best_corr {
            best_corr = corr_min;
            best_key = PITCH_CLASSES[root];
            best_scale = "minor";
        }
    }

    (best_key, best_scale, best_corr.clamp(0.0, 1.0))
}

fn pearson(x: &[f64; 12], y: &[f64; 12]) -> f64 {
    let mx = x.iter().sum::<f64>() / 12.0;
    let my = y.iter().sum::<f64>() / 12.0;
    let mut num = 0.0;
    let mut dx = 0.0;
    let mut dy = 0.0;
    for i in 0..12 {
        let a = x[i] - mx;
        let b = y[i] - my;
        num += a * b;
        dx += a * a;
        dy += b * b;
    }
    let denom = (dx * dy).sqrt();
    if denom < 1e-12 {
        0.0
    } else {
        num / denom
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn write_test_wav(path: &Path, sample_rate: u32, seconds: u32, freq_hz: f32) {
        let total_samples = sample_rate * seconds;
        let data_bytes = total_samples * 2; // 16-bit PCM mono
        let mut f = File::create(path).unwrap();
        f.write_all(b"RIFF").unwrap();
        f.write_all(&(36 + data_bytes).to_le_bytes()).unwrap();
        f.write_all(b"WAVEfmt ").unwrap();
        f.write_all(&16u32.to_le_bytes()).unwrap();
        f.write_all(&1u16.to_le_bytes()).unwrap(); // PCM
        f.write_all(&1u16.to_le_bytes()).unwrap(); // mono
        f.write_all(&sample_rate.to_le_bytes()).unwrap();
        f.write_all(&(sample_rate * 2).to_le_bytes()).unwrap();
        f.write_all(&2u16.to_le_bytes()).unwrap();
        f.write_all(&16u16.to_le_bytes()).unwrap();
        f.write_all(b"data").unwrap();
        f.write_all(&data_bytes.to_le_bytes()).unwrap();
        for i in 0..total_samples {
            let t = i as f32 / sample_rate as f32;
            let amp = (2.0 * std::f32::consts::PI * freq_hz * t).sin() * 0.7;
            let s16 = (amp * i16::MAX as f32) as i16;
            f.write_all(&s16.to_le_bytes()).unwrap();
        }
    }

    #[tokio::test]
    async fn test_symphonia_native_waveform_and_dsp_without_ffmpeg() {
        let dir = tempfile::tempdir().unwrap();
        let wav_path = dir.path().join("a440.wav");
        write_test_wav(&wav_path, 48000, 6, 440.0);

        let dur = probe_duration_native(&wav_path).unwrap();
        assert!((dur - 6.0).abs() < 0.05);

        let wave = compute_waveform_native(&wav_path, dur).await.unwrap();
        let peaks = wave["peaks"].as_array().unwrap();
        assert_eq!(peaks.len(), 900);
        assert!(peaks.iter().any(|v| v.as_f64().unwrap_or(0.0) > 0.5));

        // Pass nonexistent ffmpeg path to prove zero ffmpeg.exe spawn!
        let fake_ffmpeg = Path::new("nonexistent-ffmpeg-binary-must-not-be-called");
        let analysis = analyze_audio_file(fake_ffmpeg, &wav_path, true, true)
            .await
            .unwrap();
        assert_eq!(analysis["algorithm"], "RustDSP");
        assert_eq!(analysis["key"], "A");
        let bpm = analysis["bpm"].as_f64().unwrap();
        assert!((60.0..=200.0).contains(&bpm));
    }
}
