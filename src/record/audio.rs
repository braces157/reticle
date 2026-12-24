use std::collections::VecDeque;
use std::ffi::c_void;
use std::ptr::{addr_of, read_unaligned};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_E_DEVICE_INVALIDATED, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_LOOPBACK, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator,
    MMDeviceEnumerator, WAVEFORMATEX, WAVEFORMATEXTENSIBLE, WAVE_FORMAT_PCM, eCapture, eConsole,
    eRender,
};
use windows::Win32::Media::KernelStreaming::{KSDATAFORMAT_SUBTYPE_PCM, WAVE_FORMAT_EXTENSIBLE};
use windows::Win32::Media::Multimedia::{
    KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, WAVE_FORMAT_IEEE_FLOAT,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};

/// Target mixed output sample rate (Hz) fed to the AAC encoder.
pub const AUDIO_SAMPLE_RATE: u32 = 48_000;
/// Target mixed output channel count (stereo).
pub const AUDIO_CHANNELS: u16 = 2;

/// ~200 ms shared-mode capture buffer in 100-nanosecond units.
const WASAPI_BUFFER_DURATION_HNS: i64 = 2_000_000;
/// Generous safety ceiling per source (~2 s at 48 kHz) so temporary encoder stalls don't chop speech.
const MAX_BACKLOG_FRAMES: usize = (AUDIO_SAMPLE_RATE * 2) as usize;
/// Threshold where smooth soft-limiting engages.
const LIMITER_KNEE: f32 = 0.9;

pub struct AudioStartResult {
    pub mixer: Option<AudioMixer>,
    pub warning: Option<String>,
}

pub struct AudioMixer {
    system: Option<WasapiSource>,
    mic: Option<WasapiSource>,
    system_disconnect_warned: bool,
    mic_disconnect_warned: bool,
    overflow_warned: bool,
}

impl AudioMixer {
    /// Opens and initializes WASAPI endpoints in the stopped state so `start_capture()` can start
    /// them cleanly at the exact recording epoch after Media Foundation `BeginWriting()`.
    ///
    /// If both `enable_system` and `enable_mic` are `false`, returns immediately without
    /// touching COM or WASAPI. Caller must have COM initialized on the current thread when
    /// at least one audio source is enabled.
    pub fn prepare(enable_system: bool, enable_mic: bool) -> AudioStartResult {
        if !enable_system && !enable_mic {
            return AudioStartResult {
                mixer: None,
                warning: None,
            };
        }

        let mut warnings = Vec::new();
        // SAFETY: Caller has initialized COM on this thread; MMDeviceEnumerator is the
        // standard system CLSID for enumerating audio endpoints.
        let enumerator: IMMDeviceEnumerator =
            match unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) } {
                Ok(e) => e,
                Err(e) => {
                    return AudioStartResult {
                        mixer: None,
                        warning: Some(format!("Audio unavailable (device enumerator failed): {e}")),
                    };
                }
            };

        let system = if enable_system {
            match WasapiSource::open(&enumerator, true) {
                Ok(src) => Some(src),
                Err(msg) => {
                    warnings.push(format!("System audio unavailable: {msg}"));
                    None
                }
            }
        } else {
            None
        };

        let mic = if enable_mic {
            match WasapiSource::open(&enumerator, false) {
                Ok(src) => Some(src),
                Err(msg) => {
                    warnings.push(format!("Microphone unavailable: {msg}"));
                    None
                }
            }
        } else {
            None
        };

        let system_active = system.is_some();
        let mic_active = mic.is_some();
        let warning = if warnings.is_empty() {
            None
        } else {
            Some(warnings.join("; "))
        };

        let mixer = if system_active || mic_active {
            Some(Self {
                system,
                mic,
                system_disconnect_warned: false,
                mic_disconnect_warned: false,
                overflow_warned: false,
            })
        } else {
            None
        };

        AudioStartResult { mixer, warning }
    }

    /// Starts all prepared WASAPI endpoints at the recording epoch and clears any stale buffers.
    pub fn start_capture(&mut self) -> Option<String> {
        let mut warnings = Vec::new();
        if let Some(src) = self.system.as_mut() {
            if let Err(e) = src.start() {
                self.system = None;
                self.system_disconnect_warned = true;
                warnings.push(format!("System audio could not start: {e}"));
            } else {
                src.discard_pending();
            }
        }
        if let Some(src) = self.mic.as_mut() {
            if let Err(e) = src.start() {
                self.mic = None;
                self.mic_disconnect_warned = true;
                warnings.push(format!("Microphone could not start: {e}"));
            } else {
                src.discard_pending();
            }
        }
        if warnings.is_empty() {
            None
        } else {
            Some(warnings.join("; "))
        }
    }

    pub fn has_any_source(&self) -> bool {
        self.system.is_some() || self.mic.is_some()
    }

    pub fn is_system_active(&self) -> bool {
        self.system.is_some()
    }

    pub fn is_mic_active(&self) -> bool {
        self.mic.is_some()
    }

    /// Pumps available WASAPI packets into internal queues without popping output frames.
    /// Calling this before and after potentially blocking video encode calls reduces overrun risk.
    pub fn pump_packets(&mut self) -> Option<String> {
        let mut warnings = Vec::new();

        if let Some(src) = self.system.as_mut() {
            match src.drain_packets() {
                Ok(overflowed) => {
                    if overflowed && !self.overflow_warned {
                        self.overflow_warned = true;
                        warnings.push("Audio buffer overflow under heavy load".to_string());
                    }
                }
                Err(e) => {
                    if let Some(mut dropped) = self.system.take() {
                        dropped.stop();
                    }
                    if !self.system_disconnect_warned {
                        self.system_disconnect_warned = true;
                        warnings.push(format!("System audio stopped: {e}"));
                    }
                }
            }
        }

        if let Some(src) = self.mic.as_mut() {
            match src.drain_packets() {
                Ok(overflowed) => {
                    if overflowed && !self.overflow_warned {
                        self.overflow_warned = true;
                        warnings.push("Audio buffer overflow under heavy load".to_string());
                    }
                }
                Err(e) => {
                    if let Some(mut dropped) = self.mic.take() {
                        dropped.stop();
                    }
                    if !self.mic_disconnect_warned {
                        self.mic_disconnect_warned = true;
                        warnings.push(format!("Microphone stopped: {e}"));
                    }
                }
            }
        }

        if warnings.is_empty() {
            None
        } else {
            Some(warnings.join("; "))
        }
    }

    /// Flushes only the system audio endpoint queue and resampler (called on unmute so
    /// audio captured during the muted interval is never emitted).
    pub fn flush_system(&mut self) {
        if let Some(src) = self.system.as_mut() {
            src.discard_pending();
        }
    }

    /// Flushes only the microphone endpoint queue and resampler (called on unmute so
    /// speech captured during the muted interval is never emitted).
    pub fn flush_mic(&mut self) {
        if let Some(src) = self.mic.as_mut() {
            src.discard_pending();
        }
    }

    /// Drains available WASAPI packets from active sources, mixes into exactly `target_frames`
    /// stereo frames (`target_frames * 2` interleaved `i16` samples), and returns any
    /// one-time device-disconnect or overflow warning.
    pub fn drain_mixed_pcm_i16(
        &mut self,
        system_muted: bool,
        mic_muted: bool,
        target_frames: usize,
    ) -> (Vec<i16>, Option<String>) {
        let warning = self.pump_packets();

        let mut out = Vec::with_capacity(target_frames * AUDIO_CHANNELS as usize);
        for _ in 0..target_frames {
            let sys_frame = self
                .system
                .as_mut()
                .and_then(|s| s.queue.pop_front())
                .unwrap_or([0.0, 0.0]);
            let mic_frame = self
                .mic
                .as_mut()
                .and_then(|s| s.queue.pop_front())
                .unwrap_or([0.0, 0.0]);

            let (l, r) = mix_stereo_frame(sys_frame, mic_frame, system_muted, mic_muted);
            out.push(f32_to_i16(soft_limit(l)));
            out.push(f32_to_i16(soft_limit(r)));
        }

        (out, warning)
    }

    /// Discards all queued WASAPI packets and internal buffers (called while paused).
    pub fn discard_pending(&mut self) {
        if let Some(src) = self.system.as_mut() {
            src.discard_pending();
        }
        if let Some(src) = self.mic.as_mut() {
            src.discard_pending();
        }
    }

    /// Stops all active WASAPI audio clients (idempotent).
    pub fn stop(&mut self) {
        if let Some(src) = self.system.as_mut() {
            src.stop();
        }
        if let Some(src) = self.mic.as_mut() {
            src.stop();
        }
    }
}

impl Drop for AudioMixer {
    fn drop(&mut self) {
        self.stop();
    }
}

struct WasapiSource {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    format: SourceFormat,
    resampler: StereoResampler,
    queue: VecDeque<[f32; 2]>,
    scratch_stereo: Vec<[f32; 2]>,
    started: bool,
}

impl WasapiSource {
    fn open(enumerator: &IMMDeviceEnumerator, loopback: bool) -> Result<Self, String> {
        let (flow, stream_flags) = if loopback {
            (eRender, AUDCLNT_STREAMFLAGS_LOOPBACK)
        } else {
            (eCapture, 0)
        };

        // SAFETY: `enumerator` is a valid initialized COM interface.
        let device = unsafe { enumerator.GetDefaultAudioEndpoint(flow, eConsole) }
            .map_err(|e| format!("no default endpoint: {e}"))?;

        // SAFETY: Activating IAudioClient on a valid IMMDevice in-process.
        let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }
            .map_err(|e| format!("failed to activate audio client: {e}"))?;

        // SAFETY: GetMixFormat returns a CoTaskMem-allocated WAVEFORMATEX owned by caller.
        let raw_mix_fmt = unsafe { client.GetMixFormat() }
            .map_err(|e| format!("failed to query mix format: {e}"))?;
        let mix_fmt_guard = CoTaskMemGuard(raw_mix_fmt);

        let format = parse_source_format(mix_fmt_guard.0)?;

        // SAFETY: Initialize uses the endpoint's native mix format pointer which remains
        // alive via `mix_fmt_guard` for the entire call.
        unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                stream_flags,
                WASAPI_BUFFER_DURATION_HNS,
                0,
                mix_fmt_guard.0,
                None,
            )
        }
        .map_err(|e| format!("failed to initialize audio client: {e}"))?;

        // Explicitly drop mix format after Initialize returns.
        drop(mix_fmt_guard);

        // SAFETY: Audio client is initialized and supports IAudioCaptureClient.
        let capture: IAudioCaptureClient = unsafe { client.GetService() }
            .map_err(|e| format!("failed to acquire capture client: {e}"))?;

        Ok(Self {
            client,
            capture,
            format,
            resampler: StereoResampler::new(format.sample_rate, AUDIO_SAMPLE_RATE),
            queue: VecDeque::with_capacity(AUDIO_SAMPLE_RATE as usize / 2),
            scratch_stereo: Vec::new(),
            started: false,
        })
    }

    fn start(&mut self) -> Result<(), String> {
        if !self.started {
            // SAFETY: Client is initialized with a valid capture service.
            unsafe { self.client.Start() }.map_err(|e| format!("failed to start audio client: {e}"))?;
            self.started = true;
        }
        Ok(())
    }

    fn drain_packets(&mut self) -> Result<bool, String> {
        if !self.started {
            return Ok(false);
        }
        let mut overflowed = false;
        loop {
            // SAFETY: `self.capture` is an active capture client on an initialized stream.
            let packet_frames = match unsafe { self.capture.GetNextPacketSize() } {
                Ok(n) => n,
                Err(e) if e.code() == AUDCLNT_E_DEVICE_INVALIDATED => {
                    return Err("audio device disconnected".to_string());
                }
                Err(e) => {
                    return Err(format!("GetNextPacketSize failed: {e}"));
                }
            };

            if packet_frames == 0 {
                break;
            }

            let mut data_ptr: *mut u8 = std::ptr::null_mut();
            let mut frames_read: u32 = 0;
            let mut flags: u32 = 0;

            // SAFETY: Valid out pointers for GetBuffer; ReleaseBuffer is always called below.
            match unsafe {
                self.capture
                    .GetBuffer(&mut data_ptr, &mut frames_read, &mut flags, None, None)
            } {
                Ok(()) => {}
                Err(e) if e.code() == AUDCLNT_E_DEVICE_INVALIDATED => {
                    return Err("audio device disconnected".to_string());
                }
                Err(e) => {
                    return Err(format!("GetBuffer failed: {e}"));
                }
            }

            let is_silent =
                (flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)) != 0 || data_ptr.is_null();

            self.scratch_stereo.clear();
            if is_silent {
                self.scratch_stereo
                    .resize(frames_read as usize, [0.0, 0.0]);
            } else {
                let byte_len = frames_read as usize * self.format.bytes_per_frame;
                // SAFETY: `GetBuffer` returned `frames_read` frames of `self.format` bytes at
                // `data_ptr`, valid until `ReleaseBuffer` is called below.
                let raw = unsafe { std::slice::from_raw_parts(data_ptr, byte_len) };
                decode_and_downmix(raw, self.format, &mut self.scratch_stereo);
            }

            // SAFETY: Matches the preceding successful `GetBuffer` call with `frames_read`.
            let release_res = unsafe { self.capture.ReleaseBuffer(frames_read) };

            self.resampler
                .push(&self.scratch_stereo, &mut self.queue);
            if trim_backlog(&mut self.queue, MAX_BACKLOG_FRAMES) {
                overflowed = true;
            }

            match release_res {
                Ok(()) => {}
                Err(e) if e.code() == AUDCLNT_E_DEVICE_INVALIDATED => {
                    return Err("audio device disconnected".to_string());
                }
                Err(e) => {
                    return Err(format!("ReleaseBuffer failed: {e}"));
                }
            }
        }

        Ok(overflowed)
    }

    fn discard_pending(&mut self) {
        loop {
            // SAFETY: `self.capture` is valid while source is alive.
            let Ok(packet_frames) = (unsafe { self.capture.GetNextPacketSize() }) else {
                break;
            };
            if packet_frames == 0 {
                break;
            }
            let mut data_ptr: *mut u8 = std::ptr::null_mut();
            let mut frames_read: u32 = 0;
            let mut flags: u32 = 0;
            // SAFETY: Matches ReleaseBuffer immediately below.
            if unsafe {
                self.capture
                    .GetBuffer(&mut data_ptr, &mut frames_read, &mut flags, None, None)
            }
            .is_err()
            {
                break;
            }
            // SAFETY: Matches the preceding successful GetBuffer call.
            if unsafe { self.capture.ReleaseBuffer(frames_read) }.is_err() {
                break;
            }
        }

        self.queue.clear();
        self.resampler.reset();
    }

    fn stop(&mut self) {
        if self.started {
            // SAFETY: `self.client` was started successfully during `open`.
            let _ = unsafe { self.client.Stop() };
            self.started = false;
        }
    }
}

struct CoTaskMemGuard(*mut WAVEFORMATEX);

impl Drop for CoTaskMemGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: Pointer was allocated by COM (`IAudioClient::GetMixFormat`).
            unsafe { CoTaskMemFree(Some(self.0.cast::<c_void>())) };
            self.0 = std::ptr::null_mut();
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SampleFormat {
    Float32,
    Pcm8,
    Pcm16,
    Pcm24,
    Pcm32,
}

#[derive(Debug, Clone, Copy)]
struct SourceFormat {
    sample_rate: u32,
    channels: usize,
    bits_per_sample: u16,
    bytes_per_frame: usize,
    sample_format: SampleFormat,
}

fn parse_source_format(ptr: *const WAVEFORMATEX) -> Result<SourceFormat, String> {
    if ptr.is_null() {
        return Err("WASAPI returned null mix format".to_string());
    }

    // SAFETY: `WAVEFORMATEX` from GetMixFormat is valid for at least `size_of::<WAVEFORMATEX>()`
    // bytes; `read_unaligned` handles any packing alignment safely.
    let fmt = unsafe { read_unaligned(ptr) };
    let channels = fmt.nChannels as usize;
    let sample_rate = fmt.nSamplesPerSec;
    let bits_per_sample = fmt.wBitsPerSample;
    let bytes_per_frame = fmt.nBlockAlign as usize;

    if channels == 0 || sample_rate == 0 || bytes_per_frame == 0 {
        return Err(format!(
            "invalid WASAPI mix format: {sample_rate} Hz, {channels} ch, blockAlign={bytes_per_frame}"
        ));
    }

    let min_frame_bytes = channels.saturating_mul((bits_per_sample as usize).div_ceil(8));
    if bytes_per_frame < min_frame_bytes {
        return Err(format!(
            "invalid WASAPI block alignment: {bytes_per_frame} < {min_frame_bytes}"
        ));
    }

    let tag = fmt.wFormatTag as u32;
    let sample_format = if tag == WAVE_FORMAT_IEEE_FLOAT {
        if bits_per_sample == 32 {
            SampleFormat::Float32
        } else {
            return Err(format!("unsupported float bit depth: {bits_per_sample}"));
        }
    } else if tag == WAVE_FORMAT_PCM {
        pcm_format_for_bits(bits_per_sample)?
    } else if tag == WAVE_FORMAT_EXTENSIBLE {
        if (fmt.cbSize as usize) < 22 {
            return Err("truncated WAVEFORMATEXTENSIBLE mix format".to_string());
        }
        let ext_ptr = ptr.cast::<WAVEFORMATEXTENSIBLE>();
        // SAFETY: `tag == WAVE_FORMAT_EXTENSIBLE` and `cbSize >= 22` guarantees the full
        // `WAVEFORMATEXTENSIBLE` struct is readable; `addr_of!` + `read_unaligned` avoids
        // creating an unaligned reference to the `#[repr(C, packed(1))]` struct.
        let sub_format = unsafe { read_unaligned(addr_of!((*ext_ptr).SubFormat)) };
        if sub_format == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT {
            if bits_per_sample == 32 {
                SampleFormat::Float32
            } else {
                return Err(format!(
                    "unsupported extensible float bit depth: {bits_per_sample}"
                ));
            }
        } else if sub_format == KSDATAFORMAT_SUBTYPE_PCM {
            pcm_format_for_bits(bits_per_sample)?
        } else {
            return Err(format!("unsupported WASAPI extensible subtype: {sub_format:?}"));
        }
    } else {
        return Err(format!("unsupported WASAPI format tag: {tag}"));
    };

    Ok(SourceFormat {
        sample_rate,
        channels,
        bits_per_sample,
        bytes_per_frame,
        sample_format,
    })
}

fn pcm_format_for_bits(bits: u16) -> Result<SampleFormat, String> {
    match bits {
        8 => Ok(SampleFormat::Pcm8),
        16 => Ok(SampleFormat::Pcm16),
        24 => Ok(SampleFormat::Pcm24),
        32 => Ok(SampleFormat::Pcm32),
        other => Err(format!("unsupported PCM bit depth: {other}")),
    }
}

fn decode_sample(bytes: &[u8], format: SampleFormat) -> f32 {
    match format {
        SampleFormat::Float32 => {
            let v = f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            if v.is_finite() { v } else { 0.0 }
        }
        SampleFormat::Pcm8 => (bytes[0] as f32 - 128.0) / 128.0,
        SampleFormat::Pcm16 => i16::from_le_bytes([bytes[0], bytes[1]]) as f32 / 32_768.0,
        SampleFormat::Pcm24 => {
            let raw = (bytes[0] as i32) | ((bytes[1] as i32) << 8) | ((bytes[2] as i32) << 16);
            // Sign-extend 24-bit signed integer to 32-bit.
            let signed = (raw << 8) >> 8;
            signed as f32 / 8_388_608.0
        }
        SampleFormat::Pcm32 => i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as f32 / 2_147_483_648.0,
    }
}

fn decode_and_downmix(raw: &[u8], format: SourceFormat, out: &mut Vec<[f32; 2]>) {
    let bytes_per_sample = (format.bits_per_sample as usize) / 8;
    let frame_count = raw.len() / format.bytes_per_frame;
    out.reserve(frame_count);

    let mut ch_buf = [0.0f32; 16];
    let channels = format.channels.min(ch_buf.len());

    for frame_idx in 0..frame_count {
        let frame_start = frame_idx * format.bytes_per_frame;
        let frame = &raw[frame_start..frame_start + format.bytes_per_frame];

        for (ch, slot) in ch_buf.iter_mut().enumerate().take(channels) {
            let off = ch * bytes_per_sample;
            if off + bytes_per_sample <= frame.len() {
                *slot = decode_sample(&frame[off..off + bytes_per_sample], format.sample_format);
            } else {
                *slot = 0.0;
            }
        }

        out.push(downmix_to_stereo(&ch_buf[..channels]));
    }
}

/// Downmixes 1..=N interleaved channel samples for a single frame to stereo `[left, right]`.
fn downmix_to_stereo(samples: &[f32]) -> [f32; 2] {
    const SQRT_HALF: f32 = std::f32::consts::FRAC_1_SQRT_2;

    match samples.len() {
        0 => [0.0, 0.0],
        1 => [samples[0], samples[0]],
        2 => [samples[0], samples[1]],
        3 => {
            // FL, FR, FC
            let scale = 1.0 / (1.0 + SQRT_HALF);
            let c = SQRT_HALF * samples[2];
            [(samples[0] + c) * scale, (samples[1] + c) * scale]
        }
        4 => {
            // Quad: FL, FR, BL, BR
            [
                0.5 * (samples[0] + samples[2]),
                0.5 * (samples[1] + samples[3]),
            ]
        }
        6 => {
            // 5.1: FL, FR, FC, LFE, BL, BR (LFE omitted for clean voice/screen capture)
            let scale = 1.0 / (1.0 + SQRT_HALF + SQRT_HALF);
            let c = SQRT_HALF * samples[2];
            [
                (samples[0] + c + SQRT_HALF * samples[4]) * scale,
                (samples[1] + c + SQRT_HALF * samples[5]) * scale,
            ]
        }
        8.. => {
            // 7.1+: FL, FR, FC, LFE, BL, BR, SL, SR
            let scale = 1.0 / (1.0 + SQRT_HALF + 2.0 * SQRT_HALF);
            let c = SQRT_HALF * samples[2];
            [
                (samples[0] + c + SQRT_HALF * (samples[4] + samples[6])) * scale,
                (samples[1] + c + SQRT_HALF * (samples[5] + samples[7])) * scale,
            ]
        }
        _ => {
            // Generic fallback (e.g., 5 or 7 channels): FL, FR, FC + remaining split L/R.
            let mut l = samples[0];
            let mut r = samples[1];
            let mut wl = 1.0f32;
            let mut wr = 1.0f32;
            if samples.len() >= 3 {
                let c = SQRT_HALF * samples[2];
                l += c;
                r += c;
                wl += SQRT_HALF;
                wr += SQRT_HALF;
            }
            for (idx, &s) in samples[3..].iter().enumerate() {
                if idx % 2 == 0 {
                    l += SQRT_HALF * s;
                    wl += SQRT_HALF;
                } else {
                    r += SQRT_HALF * s;
                    wr += SQRT_HALF;
                }
            }
            [l / wl, r / wr]
        }
    }
}

/// Stateful linear-interpolation stereo resampler preserving phase across packets.
struct StereoResampler {
    in_rate: u32,
    out_rate: u32,
    step: f64,
    pos: f64,
    prev: [f32; 2],
    has_prev: bool,
}

impl StereoResampler {
    fn new(in_rate: u32, out_rate: u32) -> Self {
        Self {
            in_rate,
            out_rate,
            step: in_rate as f64 / out_rate as f64,
            pos: 0.0,
            prev: [0.0, 0.0],
            has_prev: false,
        }
    }

    fn reset(&mut self) {
        self.pos = 0.0;
        self.prev = [0.0, 0.0];
        self.has_prev = false;
    }

    fn push(&mut self, input: &[[f32; 2]], out: &mut VecDeque<[f32; 2]>) {
        if input.is_empty() {
            return;
        }

        if self.in_rate == self.out_rate {
            out.extend(input.iter().copied());
            return;
        }

        let mut slice = input;
        if !self.has_prev {
            self.prev = slice[0];
            self.has_prev = true;
            self.pos = 0.0;
            slice = &slice[1..];
            if slice.is_empty() {
                return;
            }
        }

        // `prev` sits at virtual position 0.0; `slice[i]` sits at position `(i + 1) as f64`.
        let len = slice.len() as f64;
        while self.pos < len {
            let (a, b, frac) = if self.pos < 1.0 {
                (self.prev, slice[0], self.pos as f32)
            } else {
                let shifted = self.pos - 1.0;
                let idx = shifted.floor() as usize;
                (slice[idx], slice[idx + 1], (shifted - idx as f64) as f32)
            };

            let l = a[0] + (b[0] - a[0]) * frac;
            let r = a[1] + (b[1] - a[1]) * frac;
            out.push_back([l, r]);
            self.pos += self.step;
        }

        self.prev = slice[slice.len() - 1];
        self.pos = (self.pos - len).max(0.0);
    }
}

fn trim_backlog(queue: &mut VecDeque<[f32; 2]>, max_frames: usize) -> bool {
    if queue.len() > max_frames {
        let drop_count = queue.len() - max_frames;
        queue.drain(..drop_count);
        true
    } else {
        false
    }
}

fn mix_stereo_frame(
    sys: [f32; 2],
    mic: [f32; 2],
    system_muted: bool,
    mic_muted: bool,
) -> (f32, f32) {
    let sl = if system_muted { 0.0 } else { sys[0] };
    let sr = if system_muted { 0.0 } else { sys[1] };
    let ml = if mic_muted { 0.0 } else { mic[0] };
    let mr = if mic_muted { 0.0 } else { mic[1] };
    (sl + ml, sr + mr)
}

/// C1-smooth soft limiter: transparent below `|x| <= 0.9`, smoothly compressed toward `±1.0` above.
fn soft_limit(x: f32) -> f32 {
    if !x.is_finite() {
        return 0.0;
    }
    let abs = x.abs();
    if abs <= LIMITER_KNEE {
        x
    } else {
        let headroom = 1.0 - LIMITER_KNEE;
        let excess = abs - LIMITER_KNEE;
        x.signum() * (LIMITER_KNEE + headroom * (excess / (headroom + excess)))
    }
}

fn f32_to_i16(x: f32) -> i16 {
    (x * 32_767.0)
        .round()
        .clamp(i16::MIN as f32, i16::MAX as f32) as i16
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downmix_mono_to_stereo() {
        assert_eq!(downmix_to_stereo(&[0.5]), [0.5, 0.5]);
        assert_eq!(downmix_to_stereo(&[-0.25]), [-0.25, -0.25]);
    }

    #[test]
    fn downmix_5_1_to_stereo_normalizes_and_omits_lfe() {
        let frame = [0.8, 0.2, 0.6, 1.0, 0.4, 0.0];
        let [l, r] = downmix_to_stereo(&frame);
        assert!(l > r);
        assert!(l.abs() <= 1.0 && r.abs() <= 1.0);

        // Changing LFE alone must not affect output.
        let frame_no_lfe = [0.8, 0.2, 0.6, 0.0, 0.4, 0.0];
        assert_eq!(downmix_to_stereo(&frame_no_lfe), [l, r]);

        // Full-scale on all channels must remain bounded in [-1, 1].
        let hot = [1.0, 1.0, 1.0, 1.0, 1.0, 1.0];
        let [hl, hr] = downmix_to_stereo(&hot);
        assert!((hl - 1.0).abs() < 1e-5);
        assert!((hr - 1.0).abs() < 1e-5);
    }

    #[test]
    fn resampler_44100_to_48000_length_and_continuity() {
        let in_rate = 44_100u32;
        let mut r = StereoResampler::new(in_rate, AUDIO_SAMPLE_RATE);

        // Generate 1 second of a linear ramp split across uneven chunk sizes.
        let input: Vec<[f32; 2]> = (0..in_rate)
            .map(|i| {
                let v = i as f32 / in_rate as f32;
                [v, -v]
            })
            .collect();

        let mut out = VecDeque::new();
        let mut offset = 0;
        let chunk_sizes = [1, 441, 1024, 333, 480];
        let mut ci = 0;
        while offset < input.len() {
            let len = chunk_sizes[ci % chunk_sizes.len()].min(input.len() - offset);
            r.push(&input[offset..offset + len], &mut out);
            offset += len;
            ci += 1;
        }

        // Expect ~48,000 frames (within 2 frames due to 1-frame interpolation lookahead).
        let diff = (out.len() as isize - AUDIO_SAMPLE_RATE as isize).abs();
        assert!(diff <= 2, "unexpected resampled length: {}", out.len());

        // Ramp must be strictly non-decreasing on L and non-increasing on R with no clicks.
        let max_step = 2.0 / AUDIO_SAMPLE_RATE as f32;
        let items: Vec<[f32; 2]> = out.into_iter().collect();
        for pair in items.windows(2) {
            let dl = pair[1][0] - pair[0][0];
            let dr = pair[1][1] - pair[0][1];
            assert!(dl >= -1e-6 && dl <= max_step, "L jump: {dl}");
            assert!(dr <= 1e-6 && dr >= -max_step, "R jump: {dr}");
        }
    }

    #[test]
    fn soft_limiter_is_transparent_below_knee_and_prevents_clipping() {
        assert_eq!(soft_limit(0.0), 0.0);
        assert_eq!(soft_limit(0.5), 0.5);
        assert_eq!(soft_limit(-0.9), -0.9);
        assert_eq!(soft_limit(f32::NAN), 0.0);

        let loud_pos = soft_limit(2.5);
        let loud_neg = soft_limit(-2.5);
        assert!(loud_pos > 0.9 && loud_pos < 1.0);
        assert!(loud_neg < -0.9 && loud_neg > -1.0);
        assert!(soft_limit(10.0) > soft_limit(2.5));

        let i16_pos = f32_to_i16(loud_pos);
        let i16_neg = f32_to_i16(loud_neg);
        assert!(i16_pos > 29_000);
        assert!(i16_neg < -29_000);
    }

    #[test]
    fn mute_flags_zero_individual_sources() {
        let sys = [0.4, 0.2];
        let mic = [0.1, 0.3];
        assert_eq!(mix_stereo_frame(sys, mic, false, false), (0.5, 0.5));
        assert_eq!(mix_stereo_frame(sys, mic, true, false), (0.1, 0.3));
        assert_eq!(mix_stereo_frame(sys, mic, false, true), (0.4, 0.2));
        assert_eq!(mix_stereo_frame(sys, mic, true, true), (0.0, 0.0));
    }

    #[test]
    fn start_with_both_disabled_skips_wasapi() {
        let res = AudioMixer::prepare(false, false);
        assert!(res.mixer.is_none());
        assert!(res.warning.is_none());
    }
}
