pub mod smtc;
pub mod stream_source;

use crate::audio::stream_source::SharedAudioStream;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use rustfft::{num_complex::Complex, Fft, FftPlanner};
use serde::Serialize;
use std::collections::VecDeque;
use std::fs::File;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::{FormatOptions, SeekMode, SeekTo};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;

const FFT_SIZE: usize = 1024;
const FFT_RING_LEN: usize = 2048;
/// Lookahead decoded PCM buffer per deck (~4 s of stereo @ 48 kHz ≈ 1.5 MB) to absorb UI/CPU spikes cleanly.
const DECK_PCM_CAP_SAMPLES: usize = 48000 * 2 * 4;

static CACHED_FFT: Lazy<Arc<dyn Fft<f32>>> = Lazy::new(|| {
    let mut planner = FftPlanner::<f32>::new();
    planner.plan_fft_forward(FFT_SIZE)
});

static HANN_WINDOW: Lazy<[f32; FFT_SIZE]> = Lazy::new(|| {
    let mut win = [0.0f32; FFT_SIZE];
    for (i, slot) in win.iter_mut().enumerate() {
        *slot = 0.5
            * (1.0 - (2.0 * std::f32::consts::PI * i as f32 / (FFT_SIZE - 1) as f32).cos());
    }
    win
});

#[derive(Debug, Clone, Default, Serialize)]
pub struct SpectrumSnapshot {
    pub bass: f32,
    pub mids: f32,
    pub highs: f32,
    pub pulse: f32,
    pub pace: f32,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct NativePlayerState {
    pub available: bool,
    pub active: bool,
    pub playing: bool,
    pub loading: bool,
    #[serde(rename = "trackId")]
    pub track_id: String,
    pub time: f64,
    pub duration: f64,
    pub buffered: f64,
    pub volume: f32,
    #[serde(rename = "crossfadeSec")]
    pub crossfade_sec: f32,
    pub ended: bool,
    pub error: Option<String>,
    #[serde(rename = "autoCrossfadedId", skip_serializing_if = "Option::is_none")]
    pub auto_crossfaded_id: Option<String>,
    pub spectrum: SpectrumSnapshot,
}

pub enum DeckSource {
    LocalFile {
        path: PathBuf,
        hint_ext: String,
    },
    Stream {
        stream: SharedAudioStream,
        hint_ext: String,
    },
}

struct DeckBuffer {
    track_id: String,
    pcm: Mutex<VecDeque<f32>>,
    played_frames: AtomicU64,
    output_rate: u32,
    duration_bits: AtomicU64,
    ready: AtomicBool,
    decoder_eof: AtomicBool,
    ended: AtomicBool,
    stop_flag: AtomicBool,
    seek_req: Mutex<Option<f64>>,
    wake: parking_lot::Condvar,
    error: Mutex<Option<String>>,
    stream_ref: Option<SharedAudioStream>,
}

impl DeckBuffer {
    fn new(
        track_id: String,
        output_rate: u32,
        hint_duration: f64,
        stream_ref: Option<SharedAudioStream>,
    ) -> Arc<Self> {
        Arc::new(Self {
            track_id,
            pcm: Mutex::new(VecDeque::with_capacity(DECK_PCM_CAP_SAMPLES / 4)),
            played_frames: AtomicU64::new(0),
            output_rate: output_rate.max(8000),
            duration_bits: AtomicU64::new(hint_duration.max(0.0).to_bits()),
            ready: AtomicBool::new(false),
            decoder_eof: AtomicBool::new(false),
            ended: AtomicBool::new(false),
            stop_flag: AtomicBool::new(false),
            seek_req: Mutex::new(None),
            wake: parking_lot::Condvar::new(),
            error: Mutex::new(None),
            stream_ref,
        })
    }

    fn duration_sec(&self) -> f64 {
        f64::from_bits(self.duration_bits.load(Ordering::Relaxed))
    }

    fn set_duration_sec(&self, d: f64) {
        if d.is_finite() && d > 0.0 {
            self.duration_bits.store(d.to_bits(), Ordering::Relaxed);
        }
    }

    fn time_sec(&self) -> f64 {
        self.played_frames.load(Ordering::Relaxed) as f64 / self.output_rate as f64
    }

    fn buffered_sec(&self) -> f64 {
        let dur = self.duration_sec();
        if let Some(ref s) = self.stream_ref {
            let frac = s.buffered_fraction();
            if dur > 0.0 {
                return dur * frac;
            }
        } else if dur > 0.0 {
            return dur;
        }
        let queued_frames = self.pcm.lock().len() as u64 / 2;
        (self.played_frames.load(Ordering::Relaxed) + queued_frames) as f64
            / self.output_rate as f64
    }

    fn stop(&self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        self.wake.notify_all();
        if let Some(ref s) = self.stream_ref {
            s.cancel();
        }
    }

    fn request_seek(&self, sec: f64) {
        let clamped = sec.max(0.0);
        {
            let mut pending = self.seek_req.lock();
            *pending = Some(clamped);
        }
        self.ended.store(false, Ordering::SeqCst);
        self.decoder_eof.store(false, Ordering::SeqCst);
        self.played_frames.store(
            (clamped * self.output_rate as f64).round() as u64,
            Ordering::SeqCst,
        );
        self.pcm.lock().clear();
        if let Some(ref s) = self.stream_ref {
            s.notify_seek_interrupt();
        }
        self.wake.notify_all();
    }
}

struct MixerState {
    primary: Option<Arc<DeckBuffer>>,
    secondary: Option<Arc<DeckBuffer>>,
    outgoing: Option<Arc<DeckBuffer>>,
    playing: bool,
    volume: f32,
    crossfade_sec: f32,
    fade_pos_frames: u64,
    fade_total_frames: u64,
    auto_crossfaded_id: Option<String>,
    output_rate: u32,
    fft_ring: [f32; FFT_RING_LEN],
    fft_write_idx: usize,
}

impl MixerState {
    fn new(output_rate: u32) -> Self {
        Self {
            primary: None,
            secondary: None,
            outgoing: None,
            playing: false,
            volume: 0.8,
            crossfade_sec: 0.0,
            fade_pos_frames: 0,
            fade_total_frames: 0,
            auto_crossfaded_id: None,
            output_rate: output_rate.max(8000),
            fft_ring: [0.0; FFT_RING_LEN],
            fft_write_idx: 0,
        }
    }
}

struct RhythmState {
    baseline: f32,
    last_beat: Option<Instant>,
    beat_interval_ms: f32,
}

impl Default for RhythmState {
    fn default() -> Self {
        Self {
            baseline: 0.0,
            last_beat: None,
            beat_interval_ms: 0.0,
        }
    }
}

/// Native Rust WASAPI Audio Engine (`cpal` + `symphonia` + `rustfft`):
/// - Instant streaming decode starting from the first 16–32 KB of audio
/// - Smooth equal-power dual-deck crossfade
/// - Realtime 1024-pt FFT spectrum (`bass`, `mids`, `highs`, `pulse`, `pace`)
/// - Runs completely independent of WebView2 so music plays seamlessly while hidden in tray.
pub struct NativeAudioEngine {
    available: Arc<AtomicBool>,
    mixer: Arc<Mutex<MixerState>>,
    rhythm: Mutex<RhythmState>,
    shutdown_flag: Arc<AtomicBool>,
}

impl NativeAudioEngine {
    pub fn new() -> Arc<Self> {
        let available = Arc::new(AtomicBool::new(false));
        let shutdown_flag = Arc::new(AtomicBool::new(false));
        let mixer = Arc::new(Mutex::new(MixerState::new(48000)));

        let (init_tx, init_rx) = std::sync::mpsc::channel::<bool>();
        let mixer_audio = mixer.clone();
        let avail_audio = available.clone();
        let shut_audio = shutdown_flag.clone();

        std::thread::Builder::new()
            .name("yoump3-wasapi-audio".into())
            .spawn(move || {
                let host = cpal::default_host();
                let Some(device) = host.default_output_device() else {
                    let _ = init_tx.send(false);
                    return;
                };
                let Ok(default_cfg) = device.default_output_config() else {
                    let _ = init_tx.send(false);
                    return;
                };

                let channels = default_cfg.channels().max(1) as usize;
                let sample_rate = default_cfg.sample_rate().0;
                mixer_audio.lock().output_rate = sample_rate;

                let stream_cfg: cpal::StreamConfig = default_cfg.clone().into();
                let m_cb = mixer_audio.clone();

                let build_res = match default_cfg.sample_format() {
                    cpal::SampleFormat::F32 => device.build_output_stream(
                        &stream_cfg,
                        move |data: &mut [f32], _| {
                            render_audio_callback_f32(&m_cb, data, channels);
                        },
                        |_err| {},
                        None,
                    ),
                    cpal::SampleFormat::I16 => device.build_output_stream(
                        &stream_cfg,
                        move |data: &mut [i16], _| {
                            let mut tmp = vec![0.0f32; data.len()];
                            render_audio_callback_f32(&m_cb, &mut tmp, channels);
                            for (dst, src) in data.iter_mut().zip(tmp.iter()) {
                                *dst = (src.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
                            }
                        },
                        |_err| {},
                        None,
                    ),
                    cpal::SampleFormat::U16 => device.build_output_stream(
                        &stream_cfg,
                        move |data: &mut [u16], _| {
                            let mut tmp = vec![0.0f32; data.len()];
                            render_audio_callback_f32(&m_cb, &mut tmp, channels);
                            for (dst, src) in data.iter_mut().zip(tmp.iter()) {
                                *dst = ((src.clamp(-1.0, 1.0) * 0.5 + 0.5) * u16::MAX as f32)
                                    as u16;
                            }
                        },
                        |_err| {},
                        None,
                    ),
                    _ => {
                        let _ = init_tx.send(false);
                        return;
                    }
                };

                match build_res {
                    Ok(stream) => {
                        if stream.play().is_ok() {
                            avail_audio.store(true, Ordering::SeqCst);
                            let _ = init_tx.send(true);
                            // Keep stream alive on this dedicated supervisor thread until shutdown
                            while !shut_audio.load(Ordering::Relaxed) {
                                std::thread::sleep(Duration::from_millis(120));
                            }
                            drop(stream);
                        } else {
                            let _ = init_tx.send(false);
                        }
                    }
                    Err(_) => {
                        let _ = init_tx.send(false);
                    }
                }
            })
            .ok();

        let _ = init_rx.recv_timeout(Duration::from_millis(1500));

        Arc::new(Self {
            available,
            mixer,
            rhythm: Mutex::new(RhythmState::default()),
            shutdown_flag,
        })
    }

    pub fn is_available(&self) -> bool {
        self.available.load(Ordering::Relaxed)
    }

    pub fn output_sample_rate(&self) -> u32 {
        self.mixer.lock().output_rate
    }

    pub fn play(
        &self,
        track_id: String,
        source: DeckSource,
        duration_sec: f64,
        start_sec: f64,
        autoplay: bool,
    ) {
        let output_rate = self.output_sample_rate();
        let stream_ref = match &source {
            DeckSource::Stream { stream, .. } => Some(stream.clone()),
            DeckSource::LocalFile { .. } => None,
        };
        let deck = DeckBuffer::new(track_id, output_rate, duration_sec, stream_ref);
        if start_sec > 0.05 {
            deck.request_seek(start_sec);
        }
        spawn_decode_thread(deck.clone(), source);

        let mut m = self.mixer.lock();
        if let Some(old) = m.primary.take() {
            old.stop();
        }
        if let Some(old_sec) = m.secondary.take() {
            old_sec.stop();
        }
        if let Some(old) = m.outgoing.take() { old.stop(); }
        m.primary = Some(deck);
        m.playing = autoplay;
        m.auto_crossfaded_id = None;
        *self.rhythm.lock() = RhythmState::default();
    }

    pub fn preload_next(&self, track_id: String, source: DeckSource, duration_sec: f64) {
        let output_rate = self.output_sample_rate();
        let stream_ref = match &source {
            DeckSource::Stream { stream, .. } => Some(stream.clone()),
            DeckSource::LocalFile { .. } => None,
        };
        let deck = DeckBuffer::new(track_id, output_rate, duration_sec, stream_ref);
        spawn_decode_thread(deck.clone(), source);

        let mut m = self.mixer.lock();
        if let Some(old) = m.secondary.take() {
            old.stop();
        }
        m.secondary = Some(deck);
    }

    pub fn discard_preload(&self) {
        if let Some(deck) = self.mixer.lock().secondary.take() { deck.stop(); }
    }

    pub fn promote_ready(&self, id: &str, autoplay: bool) -> bool {
        let mut m = self.mixer.lock();
        if !m.secondary.as_ref().is_some_and(|deck| deck.track_id == id
            && deck.ready.load(Ordering::Acquire) && deck.error.lock().is_none()
            && !deck.pcm.lock().is_empty()) { return false; }
        if let Some(old) = m.primary.take() { old.stop(); }
        if let Some(old) = m.outgoing.take() { old.stop(); }
        m.primary = m.secondary.take();
        m.auto_crossfaded_id = None;
        m.playing = autoplay;
        *self.rhythm.lock() = RhythmState::default();
        true
    }

    pub fn start_crossfade(&self, duration_sec: f32) -> bool {
        let mut m = self.mixer.lock();
        if !m.playing || m.primary.is_none() || m.outgoing.is_some()
            || !m.secondary.as_ref().is_some_and(|deck| deck.ready.load(Ordering::Acquire) && deck.error.lock().is_none()) {
            return false;
        }
        let sec = duration_sec.clamp(0.15, 8.0);
        m.outgoing = m.primary.take();
        m.primary = m.secondary.take();
        m.fade_pos_frames = 0;
        m.fade_total_frames = ((sec as f64) * m.output_rate as f64).round().max(1.0) as u64;
        m.auto_crossfaded_id = None;
        true
    }

    pub fn pause(&self) {
        let mut m = self.mixer.lock();
        m.playing = false;
    }

    pub fn resume(&self) {
        let mut m = self.mixer.lock();
        if m.primary.is_some() {
            m.playing = true;
        }
    }

    pub fn toggle(&self) -> bool {
        let mut m = self.mixer.lock();
        if m.primary.is_some() {
            m.playing = !m.playing;
            m.playing
        } else {
            false
        }
    }

    pub fn stop(&self) {
        let mut m = self.mixer.lock();
        m.playing = false;
        m.auto_crossfaded_id = None;
        if let Some(old) = m.outgoing.take() { old.stop(); }
        if let Some(old) = m.primary.take() {
            old.stop();
        }
        if let Some(old) = m.secondary.take() {
            old.stop();
        }
    }

    pub fn seek(&self, seconds: f64) {
        let mut m = self.mixer.lock();
        if let Some(old) = m.outgoing.take() { old.stop(); }
        if let Some(ref deck) = m.primary {
            deck.request_seek(seconds);
        }
    }

    pub fn set_volume(&self, volume: f32) {
        self.mixer.lock().volume = volume.clamp(0.0, 1.0);
    }

    pub fn set_crossfade(&self, seconds: f32) {
        self.mixer.lock().crossfade_sec = seconds.clamp(0.0, 8.0);
    }

    pub fn is_playing(&self) -> bool {
        let m = self.mixer.lock();
        m.playing && m.primary.is_some()
    }

    pub fn snapshot(&self, include_spectrum: bool) -> NativePlayerState {
        let (available, playing, volume, crossfade_sec, output_rate, primary, auto_crossfaded_id, ring_copy) = {
            let mut m = self.mixer.lock();
            let ring_opt = if include_spectrum && m.playing && m.primary.is_some() {
                let mut samples = [0.0f32; FFT_SIZE];
                let start = (m.fft_write_idx + FFT_RING_LEN - FFT_SIZE) % FFT_RING_LEN;
                for (i, dst) in samples.iter_mut().enumerate() {
                    *dst = m.fft_ring[(start + i) % FFT_RING_LEN];
                }
                Some(samples)
            } else {
                None
            };
            (
                self.available.load(Ordering::Relaxed),
                m.playing,
                m.volume,
                m.crossfade_sec,
                m.output_rate,
                m.primary.clone(),
                m.auto_crossfaded_id.take(),
                ring_opt,
            )
        };

        let spectrum = match ring_copy {
            Some(samples) => self.compute_spectrum(&samples, output_rate),
            None => SpectrumSnapshot::default(),
        };

        let Some(deck) = primary else {
            return NativePlayerState {
                available,
                active: false,
                playing: false,
                loading: false,
                track_id: String::new(),
                time: 0.0,
                duration: 0.0,
                buffered: 0.0,
                volume,
                crossfade_sec,
                ended: false,
                error: None,
                auto_crossfaded_id,
                spectrum,
            };
        };

        let ready = deck.ready.load(Ordering::Relaxed);
        let ended = deck.ended.load(Ordering::Relaxed);
        let err = deck.error.lock().clone();
        let time = deck.time_sec();
        let duration = deck.duration_sec();
        let buffered = deck.buffered_sec();

        NativePlayerState {
            available,
            active: true,
            playing: playing && ready && !ended && err.is_none(),
            loading: playing && !ready && !ended && err.is_none(),
            track_id: deck.track_id.clone(),
            time,
            duration,
            buffered,
            volume,
            crossfade_sec,
            ended,
            error: err,
            auto_crossfaded_id,
            spectrum,
        }
    }

    fn compute_spectrum(&self, samples: &[f32; FFT_SIZE], sample_rate: u32) -> SpectrumSnapshot {
        let fft = &*CACHED_FFT;
        let window = &*HANN_WINDOW;
        let mut buf = [Complex::new(0.0f32, 0.0f32); FFT_SIZE];
        for i in 0..FFT_SIZE {
            buf[i] = Complex::new(samples[i] * window[i], 0.0);
        }
        fft.process(&mut buf);

        let bins = FFT_SIZE / 2;
        let mut mags = [0.0f32; FFT_SIZE / 2];
        for k in 0..bins {
            let m = (buf[k].re * buf[k].re + buf[k].im * buf[k].im).sqrt() / (FFT_SIZE as f32 * 0.5);
            // Convert linear magnitude to dB-normalized 0..1 matching Web Audio AnalyserNode (-100..-30 dB)
            let db = if m > 1e-6 { 20.0 * m.log10() } else { -100.0 };
            mags[k] = ((db + 100.0) / 70.0).clamp(0.0, 1.0);
        }

        let bin_hz = sample_rate as f32 / FFT_SIZE as f32;
        let bass_end = ((210.0 / bin_hz).round() as usize).clamp(3, bins);
        let mid_end = ((2200.0 / bin_hz).round() as usize).clamp(bass_end, bins);
        let high_end = ((9500.0 / bin_hz).round() as usize).clamp(mid_end, bins);

        let mean_band = |start: usize, end: usize| -> f32 {
            if end <= start {
                return 0.0;
            }
            let sum: f32 = mags[start..end].iter().sum();
            (sum / (end - start) as f32).powf(1.3)
        };

        let bass = mean_band(1, bass_end);
        let mids = mean_band(bass_end, mid_end);
        let highs = mean_band(mid_end, high_end);
        let rhythm_val = bass * 0.56 + mids * 0.28 + highs * 0.16;

        let now = Instant::now();
        let mut r = self.rhythm.lock();
        let since_ms = r
            .last_beat
            .map(|t| now.duration_since(t).as_secs_f32() * 1000.0)
            .unwrap_or(9999.0);
        if rhythm_val > 0.16 && rhythm_val > r.baseline + 0.047 && since_ms > 220.0 {
            if r.last_beat.is_some() && since_ms < 950.0 {
                r.beat_interval_ms = if r.beat_interval_ms > 0.0 {
                    0.7 * r.beat_interval_ms + 0.3 * since_ms
                } else {
                    since_ms
                };
            }
            r.last_beat = Some(now);
        }
        r.baseline += (rhythm_val - r.baseline) * 0.16;

        let pulse = r
            .last_beat
            .map(|t| (-(now.duration_since(t).as_secs_f32() * 1000.0) / 125.0).exp())
            .unwrap_or(0.0);
        let pace = if r.beat_interval_ms > 0.0 && since_ms < 1500.0 {
            ((680.0 - r.beat_interval_ms) / 410.0).clamp(0.0, 1.0)
        } else {
            0.0
        };

        SpectrumSnapshot {
            bass,
            mids,
            highs,
            pulse,
            pace,
        }
    }

    pub fn shutdown(&self) {
        self.stop();
        self.shutdown_flag.store(true, Ordering::SeqCst);
    }
}

fn render_audio_callback_f32(mixer_arc: &Arc<Mutex<MixerState>>, out: &mut [f32], channels: usize) {
    let mut m = mixer_arc.lock();
    if !m.playing || m.primary.is_none() {
        out.fill(0.0);
        return;
    }

    let vol = m.volume;
    let frames = out.len() / channels.max(1);

    // Auto-crossfade when the primary decoder hits EOF earlier than catalog duration
    // (common in My Wave streams) and a secondary deck is already ready.
    if m.crossfade_sec >= 0.15 && m.outgoing.is_none() {
        let should_auto = if let (Some(ref p), Some(ref s)) = (&m.primary, &m.secondary) {
            if p.decoder_eof.load(Ordering::Relaxed)
                && p.error.lock().is_none()
                && s.ready.load(Ordering::Acquire)
                && s.error.lock().is_none()
            {
                let rem_frames = (p.pcm.lock().len() / 2) as u64;
                let fade_frames =
                    (m.crossfade_sec.clamp(0.15, 8.0) * m.output_rate as f32).round() as u64;
                if rem_frames > 0 && rem_frames <= fade_frames {
                    Some(rem_frames.max(1))
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };
        if let Some(fade_len) = should_auto {
            let new_primary = m.secondary.take().unwrap();
            let old_primary = m.primary.take().unwrap();
            let next_id = new_primary.track_id.clone();
            m.outgoing = Some(old_primary);
            m.primary = Some(new_primary);
            m.fade_pos_frames = 0;
            m.fade_total_frames = fade_len;
            m.auto_crossfaded_id = Some(next_id);
        }
    }

    let primary = m.primary.clone().unwrap();
    let outgoing = m.outgoing.clone();
    let mut tail = outgoing.as_ref().map(|d| d.pcm.lock());
    let mut pcm = primary.pcm.lock();
    for f in 0..frames {
        let (mut l, mut r) = if pcm.len() >= 2 {
            primary.played_frames.fetch_add(1, Ordering::Relaxed);
            (pcm.pop_front().unwrap(), pcm.pop_front().unwrap())
        } else {
            if primary.decoder_eof.load(Ordering::Relaxed) && primary.ready.load(Ordering::Relaxed) {
                primary.ended.store(true, Ordering::Release);
                m.playing = false;
            }
            (0.0, 0.0)
        };
        if let Some(old) = tail.as_mut() {
            if m.fade_pos_frames < m.fade_total_frames {
                let t = m.fade_pos_frames as f32 / m.fade_total_frames as f32;
                let (incoming, fading) = (t * std::f32::consts::FRAC_PI_2).sin_cos();
                l = l * incoming + old.pop_front().unwrap_or_default() * fading;
                r = r * incoming + old.pop_front().unwrap_or_default() * fading;
                m.fade_pos_frames += 1;
            }
        }
        l = (l * vol).clamp(-1.0, 1.0);
        r = (r * vol).clamp(-1.0, 1.0);
        write_frame(out, f, channels, l, r);
        let wi = m.fft_write_idx;
        m.fft_ring[wi] = (l + r) * 0.5;
        m.fft_write_idx = (wi + 1) % FFT_RING_LEN;
    }
    drop(tail);
    if m.fade_pos_frames >= m.fade_total_frames {
        if let Some(old) = m.outgoing.take() { old.stop(); }
    }
}

#[inline]
fn write_frame(out: &mut [f32], frame_idx: usize, channels: usize, l: f32, r: f32) {
    let base = frame_idx * channels;
    if channels == 1 {
        out[base] = (l + r) * 0.5;
    } else {
        out[base] = l;
        out[base + 1] = r;
        for c in 2..channels {
            out[base + c] = 0.0;
        }
    }
}

fn spawn_decode_thread(deck: Arc<DeckBuffer>, source: DeckSource) {
    let _ = std::thread::Builder::new()
        .name("yoump3-symphonia-deck".into())
        .spawn(move || {
            let (media_source, ext): (Box<dyn MediaSource>, String) = match source {
                DeckSource::LocalFile { path, hint_ext } => match File::open(&path) {
                    Ok(f) => (Box::new(f), hint_ext),
                    Err(e) => {
                        *deck.error.lock() = Some(format!("File open error: {e}"));
                        deck.decoder_eof.store(true, Ordering::SeqCst);
                        return;
                    }
                },
                DeckSource::Stream { stream, hint_ext } => {
                    // Wait for the first 16 KB (or EOF) so Symphonia can probe immediately
                    if !stream.wait_initial(16 * 1024) {
                        if !deck.stop_flag.load(Ordering::Relaxed) {
                            *deck.error.lock() = Some("STREAM_INTERRUPTED: no audio data".into());
                        }
                        deck.decoder_eof.store(true, Ordering::SeqCst);
                        return;
                    }
                    (Box::new(stream.reader()), hint_ext)
                }
            };

            let mss = MediaSourceStream::new(media_source, Default::default());
            let mut hint = Hint::new();
            if !ext.is_empty() {
                hint.with_extension(&ext);
            }

            let probed = match symphonia::default::get_probe().format(
                &hint,
                mss,
                &FormatOptions {
                    enable_gapless: true,
                    ..Default::default()
                },
                &MetadataOptions::default(),
            ) {
                Ok(p) => p,
                Err(e) => {
                    *deck.error.lock() = Some(format!("UNSUPPORTED_CODEC: {e}"));
                    deck.decoder_eof.store(true, Ordering::SeqCst);
                    return;
                }
            };

            let mut format = probed.format;
            let Some(track) = format
                .tracks()
                .iter()
                .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
            else {
                *deck.error.lock() = Some("UNSUPPORTED_CODEC: no audio track".into());
                deck.decoder_eof.store(true, Ordering::SeqCst);
                return;
            };
            let track_id = track.id;
            let codec_params = track.codec_params.clone();
            if let (Some(n_frames), Some(sr)) = (codec_params.n_frames, codec_params.sample_rate) {
                if sr > 0 && n_frames > 0 {
                    deck.set_duration_sec(n_frames as f64 / sr as f64);
                }
            }

            let mut decoder = match symphonia::default::get_codecs()
                .make(&codec_params, &DecoderOptions::default())
            {
                Ok(d) => d,
                Err(e) => {
                    *deck.error.lock() = Some(format!("UNSUPPORTED_CODEC: {e}"));
                    deck.decoder_eof.store(true, Ordering::SeqCst);
                    return;
                }
            };

            let dst_rate = deck.output_rate as f64;
            let mut sample_buf: Option<SampleBuffer<f32>> = None;
            let mut stereo_l: Vec<f32> = Vec::with_capacity(2048);
            let mut stereo_r: Vec<f32> = Vec::with_capacity(2048);
            let mut out_chunk: Vec<f32> = Vec::with_capacity(4096);
            let mut src_pos: f64 = 0.0;
            let mut prev_l = 0.0f32;
            let mut prev_r = 0.0f32;
            let mut has_prev = false;
            let mut first_packet = true;
            let mut discard_frames = 0usize;

            loop {
                if deck.stop_flag.load(Ordering::Relaxed) {
                    return;
                }

                // Handle pending seek request
                let seek = deck.seek_req.lock().take();
                if let Some(seek_sec) = seek {
                    let secs = seek_sec.floor() as u64;
                    let frac = seek_sec - secs as f64;
                    let result = format.seek(
                        SeekMode::Accurate,
                        SeekTo::Time {
                            time: Time::new(secs, frac),
                            track_id: Some(track_id),
                        },
                    );
                    if let Err(SymphoniaError::IoError(ref io_err)) = result {
                        if io_err.kind() == std::io::ErrorKind::Interrupted {
                            if deck.seek_req.lock().is_some() {
                                continue;
                            }
                        }
                    }
                    discard_frames = match result {
                        Ok(seeked) => codec_params.time_base.map_or(0, |base| {
                            let delta = base.calc_time(seeked.required_ts.saturating_sub(seeked.actual_ts));
                            ((delta.seconds as f64 + delta.frac) * dst_rate).round() as usize
                        }),
                        Err(SymphoniaError::SeekError(symphonia::core::errors::SeekErrorKind::Unseekable))
                            if first_packet => (seek_sec * dst_rate).round() as usize,
                        Err(e) => {
                            *deck.error.lock() = Some(format!("Seek failed: {e}"));
                            return;
                        }
                    };
                    decoder.reset();
                    src_pos = 0.0;
                    has_prev = false;
                    deck.pcm.lock().clear();
                    deck.played_frames.store(
                        (seek_sec * deck.output_rate as f64).round() as u64,
                        Ordering::SeqCst,
                    );
                    deck.decoder_eof.store(false, Ordering::SeqCst);
                }

                // Throttle decode when PCM ring buffer has >= 2.5 seconds buffered
                if deck.pcm.lock().len() >= DECK_PCM_CAP_SAMPLES {
                    let mut pending = deck.seek_req.lock();
                    if pending.is_none() { deck.wake.wait_for(&mut pending, Duration::from_millis(12)); }
                    continue;
                }

                let packet = match format.next_packet() {
                    Ok(p) => p,
                    Err(SymphoniaError::IoError(e))
                        if e.kind() == std::io::ErrorKind::Interrupted =>
                    {
                        if deck.stop_flag.load(Ordering::Relaxed) {
                            return;
                        }
                        // Seek interrupted blocked read -> loop immediately to handle pending seek_req
                        continue;
                    }
                    Err(SymphoniaError::IoError(e))
                        if e.kind() == std::io::ErrorKind::UnexpectedEof =>
                    {
                        if deck.stream_ref.as_ref().is_some_and(|s| s.failed()) || discard_frames > 0
                            || !deck.ready.load(Ordering::Acquire) {
                            *deck.error.lock() = Some("STREAM_INTERRUPTED".into());
                            return;
                        }
                        deck.decoder_eof.store(true, Ordering::SeqCst);
                        // Wait in case user seeks back after EOF
                        while !deck.stop_flag.load(Ordering::Relaxed) {
                            let mut pending = deck.seek_req.lock();
                            if pending.is_some() {
                                break;
                            }
                            deck.wake.wait_for(&mut pending, Duration::from_millis(30));
                        }
                        if deck.stop_flag.load(Ordering::Relaxed) {
                            return;
                        }
                        continue;
                    }
                    Err(SymphoniaError::ResetRequired) => {
                        decoder.reset();
                        continue;
                    }
                    Err(_) => {
                        if !deck.stop_flag.load(Ordering::Relaxed) {
                            *deck.error.lock() = Some("STREAM_INTERRUPTED".into());
                        }
                        return;
                    }
                };

                if packet.track_id() != track_id {
                    continue;
                }
                first_packet = false;
                let decoded = match decoder.decode(&packet) {
                    Ok(d) => d,
                    Err(SymphoniaError::DecodeError(_)) => continue,
                    Err(_) => {
                        *deck.error.lock() = Some("Audio decode error".into());
                        return;
                    }
                };
                let spec = *decoded.spec();
                let ch = spec.channels.count().max(1);
                let src_rate = spec.rate.max(1) as f64;
                let frames = decoded.frames();
                if frames == 0 {
                    continue;
                }

                let buf = sample_buf.get_or_insert_with(|| {
                    SampleBuffer::<f32>::new(decoded.capacity() as u64, spec)
                });
                if buf.capacity() < frames * ch {
                    *buf = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
                }
                buf.copy_interleaved_ref(decoded);
                let interleaved = buf.samples();

                // Extract stereo source frames (reusing buffers to avoid per-packet allocations)
                stereo_l.clear();
                stereo_r.clear();
                for frame in interleaved.chunks_exact(ch) {
                    let l = if frame[0].is_finite() { frame[0] } else { 0.0 };
                    let r = if ch >= 2 {
                        if frame[1].is_finite() { frame[1] } else { 0.0 }
                    } else {
                        l
                    };
                    stereo_l.push(l);
                    stereo_r.push(r);
                }

                // Resample to WASAPI output sample rate and push into deck PCM queue
                out_chunk.clear();
                if (src_rate - dst_rate).abs() < 1.0 {
                    for i in 0..frames {
                        out_chunk.push(stereo_l[i]);
                        out_chunk.push(stereo_r[i]);
                    }
                } else {
                    let step = src_rate / dst_rate;
                    while (src_pos as usize) < frames {
                        let idx = src_pos.floor() as isize;
                        let frac = (src_pos - idx as f64) as f32;
                        let (l0, r0) = if idx < 0 {
                            if has_prev {
                                (prev_l, prev_r)
                            } else {
                                (stereo_l[0], stereo_r[0])
                            }
                        } else {
                            (stereo_l[idx as usize], stereo_r[idx as usize])
                        };
                        let next_i = ((idx + 1).max(0) as usize).min(frames - 1);
                        let l = l0 + (stereo_l[next_i] - l0) * frac;
                        let r = r0 + (stereo_r[next_i] - r0) * frac;
                        out_chunk.push(l);
                        out_chunk.push(r);
                        src_pos += step;
                    }
                    src_pos -= frames as f64;
                    prev_l = stereo_l[frames - 1];
                    prev_r = stereo_r[frames - 1];
                    has_prev = true;
                }

                let skip = discard_frames.min(out_chunk.len() / 2);
                discard_frames -= skip;
                if skip * 2 < out_chunk.len() {
                    let pending = deck.seek_req.lock();
                    if pending.is_some() { continue; }
                    let mut q = deck.pcm.lock();
                    q.extend(out_chunk[skip * 2..].iter().copied());
                    if !deck.ready.load(Ordering::Relaxed) {
                        deck.ready.store(true, Ordering::SeqCst);
                    }
                }
            }
        });
}

/// Map an audio MIME content-type to a Symphonia extension hint.
/// Returns `None` for formats unsupported by pure-Rust Symphonia (e.g. WebM/Opus) so the
/// caller can fall back cleanly to HTML5 `<audio>`.
pub fn symphonia_hint_for_mime(ct: &str) -> Option<&'static str> {
    let m = ct.to_ascii_lowercase();
    if m.contains("mp4") || m.contains("m4a") || m.contains("aac") {
        Some("m4a")
    } else if m.contains("mpeg") || m.contains("mp3") {
        Some("mp3")
    } else if m.contains("flac") {
        Some("flac")
    } else if m.contains("wav") {
        Some("wav")
    } else if m.contains("ogg") {
        Some("ogg")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crossfade_promotes_before_first_sample_and_keeps_tail() {
        let engine = NativeAudioEngine {
            available: Arc::new(AtomicBool::new(true)),
            mixer: Arc::new(Mutex::new(MixerState::new(8000))),
            rhythm: Mutex::new(RhythmState::default()),
            shutdown_flag: Arc::new(AtomicBool::new(false)),
        };
        let old = DeckBuffer::new("old".into(), 8000, 30., None);
        let next = DeckBuffer::new("next".into(), 8000, 45., None);
        old.pcm.lock().extend(vec![0.5; 4000]);
        next.pcm.lock().extend(vec![0.25; 4000]);
        {
            let mut mixer = engine.mixer.lock();
            mixer.playing = true;
            mixer.primary = Some(old.clone());
            mixer.secondary = Some(next.clone());
        }
        assert!(!engine.start_crossfade(0.2));
        next.ready.store(true, Ordering::Release);
        assert!(engine.start_crossfade(0.2));
        let snap = engine.snapshot(false);
        assert_eq!((snap.track_id.as_str(), snap.time, snap.duration), ("next", 0., 45.));
        let mut samples = [0.; 3400];
        render_audio_callback_f32(&engine.mixer, &mut samples, 2);
        assert_eq!(samples[0], 0.4);
        assert_eq!(samples[3399], 0.2);
        assert!(old.stop_flag.load(Ordering::Acquire));
        assert_eq!(engine.snapshot(false).time, 1700. / 8000.);
    }

    #[test]
    fn auto_crossfade_on_decoder_eof_sets_id() {
        let engine = NativeAudioEngine {
            available: Arc::new(AtomicBool::new(true)),
            mixer: Arc::new(Mutex::new(MixerState::new(8000))),
            rhythm: Mutex::new(RhythmState::default()),
            shutdown_flag: Arc::new(AtomicBool::new(false)),
        };
        let old = DeckBuffer::new("ym:1".into(), 8000, 180., None);
        let next = DeckBuffer::new("ym:2".into(), 8000, 180., None);
        // Only 1000 stereo frames left (2000 f32s) with decoder_eof=true
        old.pcm.lock().extend(vec![0.5; 2000]);
        old.ready.store(true, Ordering::Release);
        old.decoder_eof.store(true, Ordering::Release);
        next.pcm.lock().extend(vec![0.25; 4000]);
        next.ready.store(true, Ordering::Release);
        {
            let mut mixer = engine.mixer.lock();
            mixer.playing = true;
            mixer.crossfade_sec = 2.0;
            mixer.primary = Some(old);
            mixer.secondary = Some(next);
        }
        let mut samples = [0.0f32; 400];
        render_audio_callback_f32(&engine.mixer, &mut samples, 2);
        let snap1 = engine.snapshot(false);
        assert_eq!(snap1.auto_crossfaded_id.as_deref(), Some("ym:2"));
        assert_eq!(snap1.track_id, "ym:2");
        // auto_crossfaded_id is consumed once
        assert_eq!(engine.snapshot(false).auto_crossfaded_id, None);
    }

    #[test]
    fn test_streaming_media_source_and_mime_hints() {
        let stream = SharedAudioStream::new(Some(10));
        stream.push(b"hello");
        stream.push(b"world");
        stream.finish();
        assert_eq!(stream.buffered_bytes(), 10);
        assert!((stream.buffered_fraction() - 1.0).abs() < 1e-6);

        let mut reader = stream.reader();
        let mut buf = [0u8; 5];
        use std::io::{Read, Seek, SeekFrom};
        assert_eq!(reader.read(&mut buf).unwrap(), 5);
        assert_eq!(&buf, b"hello");
        reader.seek(SeekFrom::Start(2)).unwrap();
        assert_eq!(reader.read(&mut buf).unwrap(), 5);
        assert_eq!(&buf, b"llowo");

        assert_eq!(symphonia_hint_for_mime("audio/mp4"), Some("m4a"));
        assert_eq!(symphonia_hint_for_mime("audio/mpeg"), Some("mp3"));
        assert_eq!(symphonia_hint_for_mime("audio/webm"), None);
    }
}
