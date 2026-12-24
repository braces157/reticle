use crate::capture::{
    HdrTonemapParams, MonitorColorInfo, monitor_handle_for_window, query_monitor_color_infos,
};
use crate::clipboard;
use std::collections::HashMap;
use crate::record::audio::{AUDIO_SAMPLE_RATE, AudioMixer};
use crate::record::capture::{WgcCapturer, is_wgc_supported};
use crate::record::clock::ActiveClock;
use crate::record::encode::{EncoderConfig, Mp4Encoder};
use crate::record::gpu::{D3dVideoPipeline, nv12_to_square_rgba_thumb};
use crate::record::save;
use crate::record::target::{
    WindowHealth, compute_output_dimensions, compute_video_bitrate, is_window_still_valid,
};
use crate::record::types::{
    HudSnapshot, RecordArtifact, RecordControl, RecordPhase, RecordQuality, RecordRequest,
    RecordTarget, VideoThumb,
};
use crate::ui::{EguiContextSlot, UiEvent, wake_ui};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};

const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(3);
const HUD_READY_TIMEOUT: Duration = Duration::from_millis(1500);
const DISK_CHECK_INTERVAL: Duration = Duration::from_secs(5);
const HDR_COLOR_REFRESH_INTERVAL: Duration = Duration::from_millis(500);
const LOW_DISK_STOP_BYTES: u64 = save::MIN_FREE_DISK_BYTES / 2;
const MAX_AUDIO_CHUNK_FRAMES: usize = 4_800; // 100 ms at 48 kHz

struct ComMtaGuard {
    should_uninit: bool,
}

impl ComMtaGuard {
    fn init() -> Result<Self, String> {
        // SAFETY: Initializes COM in MTA mode for the dedicated recorder worker thread.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr.is_ok() {
            Ok(Self {
                should_uninit: true,
            })
        } else {
            // RPC_E_CHANGED_MODE (0x80010106) means COM is already initialized on this thread.
            const RPC_E_CHANGED_MODE: i32 = -2147417850_i32;
            if hr.0 == RPC_E_CHANGED_MODE {
                Ok(Self {
                    should_uninit: false,
                })
            } else {
                Err(format!("CoInitializeEx failed: {hr:?}"))
            }
        }
    }
}

impl Drop for ComMtaGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            // SAFETY: Paired with a successful `CoInitializeEx` on this same worker thread.
            unsafe {
                CoUninitialize();
            }
        }
    }
}

pub struct RecordController {
    snapshot: Arc<HudSnapshot>,
    control_tx: Option<Sender<RecordControl>>,
    worker: Option<JoinHandle<()>>,
}

impl Default for RecordController {
    fn default() -> Self {
        Self::new()
    }
}

impl RecordController {
    pub fn new() -> Self {
        Self {
            snapshot: Arc::new(HudSnapshot::new()),
            control_tx: None,
            worker: None,
        }
    }

    pub fn snapshot(&self) -> Arc<HudSnapshot> {
        Arc::clone(&self.snapshot)
    }

    pub fn is_active(&self) -> bool {
        self.snapshot.phase().is_active() || self.worker.as_ref().is_some_and(|h| !h.is_finished())
    }

    /// Reaps a finished worker thread handle and ensures snapshot resets even after unexpected panic.
    pub fn poll_finished_worker(&mut self) -> bool {
        if self.worker.as_ref().is_some_and(|h| h.is_finished()) {
            if let Some(handle) = self.worker.take() {
                let _ = handle.join();
            }
            self.control_tx = None;
            self.snapshot.reset();
            return true;
        }
        false
    }

    /// Starts a recording session on a dedicated MTA worker thread.
    ///
    /// When `hud_ready` is `Some`, WGC capture waits until the root UI confirms the HUD window is
    /// capture-excluded (or kept permanently hidden) so the HUD never leaks into frame 0.
    pub fn start(
        &mut self,
        request: RecordRequest,
        hud_ready: Option<Arc<AtomicBool>>,
        ui_tx: Sender<UiEvent>,
        egui_slot: EguiContextSlot,
    ) -> Result<(), String> {
        self.poll_finished_worker();
        if self.is_active() {
            return Err("A recording is already in progress.".to_string());
        }
        if !is_wgc_supported() {
            return Err(
                "Screen recording requires Windows 10 version 2004 (build 19041) or newer."
                    .to_string(),
            );
        }

        let (ctrl_tx, ctrl_rx) = mpsc::channel::<RecordControl>();
        self.snapshot.reset();
        self.snapshot
            .set_phase(if request.settings.countdown_secs > 0 {
                RecordPhase::Countdown
            } else {
                RecordPhase::Starting
            });
        self.snapshot
            .set_countdown(u32::from(request.settings.countdown_secs));

        let snapshot = Arc::clone(&self.snapshot);
        let spawn_res = thread::Builder::new()
            .name("reticle-recorder".to_string())
            .spawn(move || {
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    run_recording_worker(
                        request,
                        hud_ready,
                        ctrl_rx,
                        Arc::clone(&snapshot),
                        &egui_slot,
                    )
                }))
                .unwrap_or_else(|_| {
                    WorkerOutcome::Failed(
                        "Recording worker encountered an unexpected internal error.".to_string(),
                    )
                });
                // Send the terminal UiEvent BEFORE resetting snapshot phase so `is_active()`
                // stays true until the event is guaranteed to be visible in `ui_rx`.
                match outcome {
                    WorkerOutcome::Saved(artifact) => {
                        let _ = ui_tx.send(UiEvent::RecordingFinished(Ok(artifact)));
                    }
                    WorkerOutcome::Discarded => {
                        let _ = ui_tx.send(UiEvent::RecordingDiscarded);
                    }
                    WorkerOutcome::Failed(err) => {
                        let _ = ui_tx.send(UiEvent::RecordingFinished(Err(err)));
                    }
                }
                snapshot.reset();
                wake_ui(&egui_slot);
            });

        match spawn_res {
            Ok(handle) => {
                self.control_tx = Some(ctrl_tx);
                self.worker = Some(handle);
                Ok(())
            }
            Err(e) => {
                // Reset snapshot immediately so a failed spawn never wedges future snips/recordings.
                self.snapshot.reset();
                Err(format!("Failed to spawn recording thread: {e}"))
            }
        }
    }

    pub fn send_control(&self, control: RecordControl) {
        if let Some(ref tx) = self.control_tx {
            let _ = tx.send(control);
        }
    }

    #[cfg(test)]
    pub fn stop_and_wait(&mut self, timeout: Duration) -> bool {
        self.send_control(RecordControl::Stop);
        let deadline = Instant::now() + timeout;
        while self.worker.as_ref().is_some_and(|h| !h.is_finished()) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        self.poll_finished_worker();
        !self.is_active()
    }
}

enum WorkerOutcome {
    Saved(RecordArtifact),
    Discarded,
    Failed(String),
}

fn append_warning(existing: &mut Option<String>, next: impl Into<String>) {
    let next = next.into();
    if next.trim().is_empty() {
        return;
    }
    match existing {
        Some(prev) => {
            prev.push_str(" · ");
            prev.push_str(&next);
        }
        None => *existing = Some(next),
    }
}

/// Computes the monitor-local crop rectangle for `RecordTarget::Area`.
///
/// Returns:
/// - `Ok(None)` ONLY for non-area targets (`Window`, `Display`),
/// - `Ok(Some(crop))` for valid area crops (`>= 2×2` even dimensions),
/// - `Err(_)` if an area target falls outside the current source frame (e.g., monitor resized),
///   preventing accidental full-display capture outside the user's selected region.
fn compute_area_crop(
    target: &RecordTarget,
    item_w: u32,
    item_h: u32,
) -> Result<Option<(u32, u32, u32, u32)>, String> {
    let RecordTarget::Area {
        monitor_rect,
        crop_phys,
        ..
    } = target
    else {
        return Ok(None);
    };
    let rel_x = (crop_phys.x - monitor_rect.x).max(0) as u32;
    let rel_y = (crop_phys.y - monitor_rect.y).max(0) as u32;
    let max_w = item_w.saturating_sub(rel_x);
    let max_h = item_h.saturating_sub(rel_y);
    let crop_w = (crop_phys.width.max(0) as u32).min(max_w) & !1;
    let crop_h = (crop_phys.height.max(0) as u32).min(max_h) & !1;
    if crop_w >= 2 && crop_h >= 2 {
        Ok(Some((rel_x, rel_y, crop_w, crop_h)))
    } else {
        Err("Selected recording area moved outside the display bounds".to_string())
    }
}

fn preserve_nonempty_or_cleanup(partial_path: &Path) -> bool {
    match std::fs::metadata(partial_path) {
        Ok(meta) if meta.len() > 0 => true,
        _ => {
            let _ = save::discard_partial_file(partial_path);
            false
        }
    }
}

fn sync_audio_hud(
    audio_mixer: &Option<AudioMixer>,
    snapshot: &HudSnapshot,
    egui_slot: &EguiContextSlot,
) {
    let (sys_live, mic_live) = match audio_mixer.as_ref() {
        Some(m) => (m.is_system_active(), m.is_mic_active()),
        None => (false, false),
    };
    let prev = snapshot.load();
    if prev.system_audio_available != sys_live || prev.mic_available != mic_live {
        snapshot.set_audio_availability(sys_live, mic_live);
        wake_ui(egui_slot);
    }
}

fn flush_pending_video(
    pending: &mut Option<(Vec<u8>, i64)>,
    recycle_buf: &mut Vec<u8>,
    encoder: &mut Mp4Encoder,
    end_hns: i64,
    min_dur_hns: i64,
    encoded_count: &mut u64,
) -> Result<(), String> {
    if let Some((buf, pts_hns)) = pending.take() {
        let dur_hns = (end_hns - pts_hns).max(min_dur_hns.max(10_000));
        let res = encoder.write_video_nv12(&buf, pts_hns, dur_hns);
        *recycle_buf = buf;
        res?;
        *encoded_count += 1;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn drain_audio_until(
    audio_mixer: &mut Option<AudioMixer>,
    encoder: &mut Mp4Encoder,
    target_hns: i64,
    audio_frames_written: &mut u64,
    snapshot: &HudSnapshot,
    egui_slot: &EguiContextSlot,
    warning: &mut Option<String>,
) {
    let target_total_frames =
        ((target_hns.max(0) as u128 * u128::from(AUDIO_SAMPLE_RATE)) / 10_000_000) as u64;
    while *audio_frames_written < target_total_frames {
        let Some(mixer) = audio_mixer.as_mut() else {
            break;
        };
        let remaining = (target_total_frames - *audio_frames_written) as usize;
        let chunk_frames = remaining.min(MAX_AUDIO_CHUNK_FRAMES);
        let (pcm, audio_warn) = mixer.drain_mixed_pcm_i16(
            snapshot.is_system_muted(),
            snapshot.is_mic_muted(),
            chunk_frames,
        );
        if let Some(w) = audio_warn {
            log::warn!("Audio runtime warning: {w}");
            append_warning(warning, w);
        }
        sync_audio_hud(audio_mixer, snapshot, egui_slot);

        let audio_ts_hns =
            ActiveClock::audio_sample_timestamp_hns(*audio_frames_written, AUDIO_SAMPLE_RATE);
        let audio_dur_hns =
            ActiveClock::audio_sample_duration_hns(chunk_frames as u64, AUDIO_SAMPLE_RATE);
        if let Err(err) = encoder.write_audio_pcm_i16(&pcm, audio_ts_hns, audio_dur_hns) {
            log::warn!("Audio encode write error (continuing video): {err}");
            append_warning(warning, "Audio stopped unexpectedly");
            if let Some(mut m) = audio_mixer.take() {
                m.stop();
            }
            sync_audio_hud(audio_mixer, snapshot, egui_slot);
            break;
        }
        *audio_frames_written += chunk_frames as u64;
    }
}

struct MonitorColorCache {
    by_hmonitor: HashMap<isize, MonitorColorInfo>,
    any_hdr: bool,
    last_refresh: Instant,
}

impl MonitorColorCache {
    fn new() -> Self {
        let mut cache = Self {
            by_hmonitor: HashMap::new(),
            any_hdr: false,
            last_refresh: Instant::now(),
        };
        cache.refresh();
        cache
    }

    fn refresh(&mut self) {
        let infos = query_monitor_color_infos();
        self.any_hdr = infos.iter().any(|m| m.is_hdr);
        self.by_hmonitor.clear();
        for info in infos {
            self.by_hmonitor.insert(info.hmonitor, info);
        }
        self.last_refresh = Instant::now();
    }

    fn refresh_if_due(&mut self) {
        if self.last_refresh.elapsed() >= HDR_COLOR_REFRESH_INTERVAL {
            self.refresh();
        }
    }

    fn should_capture_hdr_fp16(&self, target: &RecordTarget) -> bool {
        match *target {
            RecordTarget::Area { hmonitor, .. } | RecordTarget::Display { hmonitor, .. } => self
                .by_hmonitor
                .get(&hmonitor)
                .is_some_and(|info| info.is_hdr),
            // In mixed HDR+SDR setups, capture windows in FP16 so dragging a recorded window
            // onto or off an HDR monitor dynamically tracks its SDR white level cleanly.
            RecordTarget::Window { .. } => self.any_hdr,
        }
    }

    /// Resolves the target's current tonemapping parameters using a cheap per-frame monitor
    /// identity check for windows (`GetWindowRect` center -> `MonitorFromPoint`) backed by the
    /// cached display color map, avoiding up to 500 ms brightness flashes on monitor crossings.
    fn resolve_target_hdr_params(&mut self, target: &RecordTarget) -> HdrTonemapParams {
        let hmon = match *target {
            RecordTarget::Area { hmonitor, .. } | RecordTarget::Display { hmonitor, .. } => {
                hmonitor
            }
            RecordTarget::Window { hwnd, .. } => monitor_handle_for_window(hwnd),
        };
        if hmon != 0 && !self.by_hmonitor.contains_key(&hmon) {
            // New display appeared mid-recording; refresh immediately.
            self.refresh();
        }
        self.by_hmonitor
            .get(&hmon)
            .map(HdrTonemapParams::for_video)
            .unwrap_or_else(|| HdrTonemapParams::exact_sdr(1.0))
    }
}

fn run_recording_worker(
    request: RecordRequest,
    hud_ready: Option<Arc<AtomicBool>>,
    ctrl_rx: Receiver<RecordControl>,
    snapshot: Arc<HudSnapshot>,
    egui_slot: &EguiContextSlot,
) -> WorkerOutcome {
    let _com = match ComMtaGuard::init() {
        Ok(g) => g,
        Err(err) => return WorkerOutcome::Failed(err),
    };

    let settings = request.settings;
    let fps = if settings.fps == 60 { 60 } else { 30 };

    // Validate output folder and free space before touching capture devices.
    let (partial_path, final_path) = match save::prepare_output_paths(settings.save_dir.as_deref())
    {
        Ok(paths) => paths,
        Err(err) => return WorkerOutcome::Failed(err),
    };
    let recordings_dir = final_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| std::path::PathBuf::from("."));

    // Initialize D3D11 while the root UI applies capture exclusion to the hidden HUD viewport.
    let mut pipeline = match D3dVideoPipeline::new() {
        Ok(p) => p,
        Err(err) => {
            let _ = save::discard_partial_file(&partial_path);
            return WorkerOutcome::Failed(format!("Graphics initialization failed: {err}"));
        }
    };

    // Gate WGC start until the HUD viewport confirms `WDA_EXCLUDEFROMCAPTURE` (or stays hidden).
    if let Some(ref ready_flag) = hud_ready {
        let gate_deadline = Instant::now() + HUD_READY_TIMEOUT;
        while !ready_flag.load(Ordering::Acquire) && Instant::now() < gate_deadline {
            while let Ok(ctrl) = ctrl_rx.try_recv() {
                if matches!(ctrl, RecordControl::Discard | RecordControl::Stop) {
                    if let Err(err) = save::discard_partial_file(&partial_path) {
                        log::warn!("{err}");
                        return WorkerOutcome::Failed(err);
                    }
                    return WorkerOutcome::Discarded;
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    let mut color_cache = MonitorColorCache::new();
    let initial_hdr_fp16 = color_cache.should_capture_hdr_fp16(&request.target);
    let mut fp16_upgrade_blocked = false;

    let mut capturer = match WgcCapturer::start(
        pipeline.device(),
        &request.target,
        settings.capture_cursor,
        initial_hdr_fp16,
    ) {
        Ok(c) => c,
        Err(err) if initial_hdr_fp16 => {
            log::warn!("WGC FP16 HDR capture start failed ({err}); falling back to BGRA8");
            fp16_upgrade_blocked = true;
            match WgcCapturer::start(
                pipeline.device(),
                &request.target,
                settings.capture_cursor,
                false,
            ) {
                Ok(c) => c,
                Err(bgra_err) => {
                    let _ = save::discard_partial_file(&partial_path);
                    return WorkerOutcome::Failed(format!(
                        "Could not start capture session: {bgra_err}"
                    ));
                }
            }
        }
        Err(err) => {
            let _ = save::discard_partial_file(&partial_path);
            return WorkerOutcome::Failed(format!("Could not start capture session: {err}"));
        }
    };

    // Optional countdown while WGC warms up; Discard/Stop cancels cleanly.
    if settings.countdown_secs > 0 {
        let total = Duration::from_secs(u64::from(settings.countdown_secs));
        let countdown_start = Instant::now();
        snapshot.set_phase(RecordPhase::Countdown);
        wake_ui(egui_slot);

        while countdown_start.elapsed() < total {
            let rem = total.saturating_sub(countdown_start.elapsed());
            let rem_secs = rem.as_secs() as u32 + u32::from(rem.subsec_nanos() > 0);
            snapshot.set_countdown(rem_secs);

            while let Ok(ctrl) = ctrl_rx.try_recv() {
                if matches!(ctrl, RecordControl::Discard | RecordControl::Stop) {
                    capturer.stop();
                    if let Err(err) = save::discard_partial_file(&partial_path) {
                        log::warn!("{err}");
                        return WorkerOutcome::Failed(err);
                    }
                    return WorkerOutcome::Discarded;
                }
            }
            if capturer.is_closed() {
                capturer.stop();
                let _ = save::discard_partial_file(&partial_path);
                return WorkerOutcome::Failed(
                    "Target window closed before recording started.".to_string(),
                );
            }
            let _ = capturer.poll_latest_frame();
            thread::sleep(Duration::from_millis(20));
        }
    }

    snapshot.set_phase(RecordPhase::Starting);
    snapshot.set_countdown(0);
    wake_ui(egui_slot);

    // Wait briefly for the first WGC frame so we lock real physical dimensions cleanly.
    let first_frame_deadline = Instant::now() + FIRST_FRAME_TIMEOUT;
    let mut last_frame = None;
    while last_frame.is_none() {
        while let Ok(ctrl) = ctrl_rx.try_recv() {
            if matches!(ctrl, RecordControl::Discard | RecordControl::Stop) {
                capturer.stop();
                if let Err(err) = save::discard_partial_file(&partial_path) {
                    log::warn!("{err}");
                    return WorkerOutcome::Failed(err);
                }
                return WorkerOutcome::Discarded;
            }
        }
        if capturer.is_closed() {
            capturer.stop();
            let _ = save::discard_partial_file(&partial_path);
            return WorkerOutcome::Failed(
                "Target window closed before any frame was captured.".to_string(),
            );
        }
        if let Some((tex, fw, fh, frame_gen)) = capturer.poll_latest_frame() {
            let frame_hdr = capturer
                .is_hdr_fp16()
                .then(|| color_cache.resolve_target_hdr_params(&request.target));
            last_frame = Some((tex, fw, fh, frame_gen, frame_hdr));
            break;
        }
        if Instant::now() >= first_frame_deadline {
            capturer.stop();
            let _ = save::discard_partial_file(&partial_path);
            return WorkerOutcome::Failed(
                "Timed out waiting for the first captured frame (the window may be minimized or protected).".to_string(),
            );
        }
        thread::sleep(Duration::from_millis(10));
    }

    let (_, initial_w, initial_h, _, _) = last_frame.as_ref().expect("checked above");
    let crop = match compute_area_crop(&request.target, *initial_w, *initial_h) {
        Ok(c) => c,
        Err(err) => {
            capturer.stop();
            let _ = save::discard_partial_file(&partial_path);
            return WorkerOutcome::Failed(err);
        }
    };
    let (src_w, src_h) = crop
        .map(|(_, _, cw, ch)| (cw, ch))
        .unwrap_or((*initial_w, *initial_h));
    let (dst_w, dst_h) = compute_output_dimensions(src_w, src_h, settings.quality);
    let video_bitrate = compute_video_bitrate(dst_w, dst_h, fps, settings.quality);
    let audio_bitrate = match settings.quality {
        RecordQuality::Share => 128_000,
        RecordQuality::Full => 160_000,
    };

    // Prepare WASAPI endpoints in stopped state BEFORE creating the encoder, then start them
    // immediately after MF `BeginWriting()` so pre-roll audio cannot introduce a permanent A/V offset.
    let mut warning: Option<String> = None;
    let audio_prep = AudioMixer::prepare(settings.system_audio, settings.mic);
    if let Some(w) = audio_prep.warning {
        log::warn!("Audio prepare warning: {w}");
        append_warning(&mut warning, w);
    }
    let mut audio_mixer = audio_prep.mixer;
    let has_audio_stream = audio_mixer.as_ref().is_some_and(AudioMixer::has_any_source);

    let enc_cfg = EncoderConfig {
        width: dst_w,
        height: dst_h,
        fps,
        bitrate: video_bitrate,
        enable_audio: has_audio_stream,
        audio_bitrate,
    };

    let mut encoder = match Mp4Encoder::create(&partial_path, enc_cfg, Some(pipeline.device())) {
        Ok(enc) => enc,
        Err(err) => {
            if let Some(mut m) = audio_mixer {
                m.stop();
            }
            capturer.stop();
            let _ = save::discard_partial_file(&partial_path);
            return WorkerOutcome::Failed(err);
        }
    };

    // Start WASAPI capture and refresh WGC frame right at the shared QPC recording epoch.
    if let Some(ref mut mixer) = audio_mixer {
        if let Some(w) = mixer.start_capture() {
            log::warn!("Audio start warning: {w}");
            append_warning(&mut warning, w);
        }
        if !mixer.has_any_source() {
            audio_mixer = None;
        }
    }
    snapshot.set_system_muted(false);
    snapshot.set_mic_muted(false);
    sync_audio_hud(&audio_mixer, &snapshot, egui_slot);

    if let Some((tex, fw, fh, frame_gen)) = capturer.poll_latest_frame() {
        let frame_hdr = capturer
            .is_hdr_fp16()
            .then(|| color_cache.resolve_target_hdr_params(&request.target));
        last_frame = Some((tex, fw, fh, frame_gen, frame_hdr));
    }

    let hardware_transforms_requested = encoder.hardware_transforms_requested();
    let initial_hdr_scale = last_frame
        .as_ref()
        .and_then(|(_, _, _, _, p)| *p)
        .map_or(1.0, |p| p.sdr_white_scale);
    log::info!(
        "Recording started: {}x{} @ {}fps ({} bps, hw_req={}, fmp4={}, audio={}, hdr_fp16={}, sdr_scale={:.2})",
        dst_w,
        dst_h,
        fps,
        video_bitrate,
        hardware_transforms_requested,
        encoder.used_fragmented_mp4(),
        has_audio_stream,
        capturer.is_hdr_fp16(),
        initial_hdr_scale
    );

    let mut clock = ActiveClock::new();
    let frame_dur_hns = ActiveClock::video_frame_duration_hns(fps);
    let mut next_due_hns: i64 = 0;
    let mut encoded_video_frames: u64 = 0;
    let mut audio_frames_written: u64 = 0;
    let nv12_capacity = (dst_w as usize) * (dst_h as usize) * 3 / 2;
    let mut nv12_buf = Vec::with_capacity(nv12_capacity);
    let mut pending_video: Option<(Vec<u8>, i64)> = None;
    let mut first_frame_poster: Option<VideoThumb> = None;
    let mut last_disk_check = Instant::now();
    let mut user_paused = false;
    let mut auto_paused_minimized = false;
    let mut discard_requested = false;
    let mut fatal_err: Option<String> = None;

    snapshot.set_phase(RecordPhase::Recording);
    wake_ui(egui_slot);

    'capture: loop {
        // 1. Drain HUD / hotkey controls immediately.
        while let Ok(ctrl) = ctrl_rx.try_recv() {
            match ctrl {
                RecordControl::TogglePause => {
                    user_paused = !user_paused;
                    let should_pause = user_paused || auto_paused_minimized;
                    if should_pause && !clock.is_paused() {
                        // Freeze active clock BEFORE flushing so encoder flush latency never
                        // leaks into the active timeline on resume.
                        clock.pause();
                        let pause_hns = clock.elapsed_hns();
                        if let Err(err) = flush_pending_video(
                            &mut pending_video,
                            &mut nv12_buf,
                            &mut encoder,
                            pause_hns,
                            frame_dur_hns,
                            &mut encoded_video_frames,
                        ) {
                            fatal_err = Some(format!("Video encode error: {err}"));
                            break 'capture;
                        }
                        drain_audio_until(
                            &mut audio_mixer,
                            &mut encoder,
                            pause_hns,
                            &mut audio_frames_written,
                            &snapshot,
                            egui_slot,
                            &mut warning,
                        );
                        next_due_hns = pause_hns;
                        if let Some(ref mut m) = audio_mixer {
                            m.discard_pending();
                        }
                        snapshot.set_phase(RecordPhase::Paused);
                    } else if !should_pause && clock.is_paused() {
                        if let Some(ref mut m) = audio_mixer {
                            m.discard_pending();
                        }
                        clock.resume();
                        next_due_hns = clock.elapsed_hns();
                        snapshot.set_phase(RecordPhase::Recording);
                    }
                    wake_ui(egui_slot);
                }
                RecordControl::ToggleSystemMute => {
                    let was_muted = snapshot.is_system_muted();
                    let next = !was_muted;
                    if was_muted
                        && !next
                        && let Some(ref mut m) = audio_mixer
                    {
                        // Flush muted-period packets so unmuting never leaks prior audio.
                        m.flush_system();
                    }
                    snapshot.set_system_muted(next);
                    wake_ui(egui_slot);
                }
                RecordControl::ToggleMicMute => {
                    let was_muted = snapshot.is_mic_muted();
                    let next = !was_muted;
                    if was_muted
                        && !next
                        && let Some(ref mut m) = audio_mixer
                    {
                        // Flush muted-period packets so unmuting never leaks muted mic audio.
                        m.flush_mic();
                    }
                    snapshot.set_mic_muted(next);
                    wake_ui(egui_slot);
                }
                RecordControl::Stop => {
                    break 'capture;
                }
                RecordControl::Discard => {
                    discard_requested = true;
                    break 'capture;
                }
            }
        }

        // 2. Check target health (window close / minimize / WGC item closed).
        if capturer.is_closed() {
            append_warning(&mut warning, "Capture target closed — recording saved");
            break 'capture;
        }
        if let RecordTarget::Window { hwnd, .. } = request.target {
            match is_window_still_valid(hwnd) {
                WindowHealth::Closed => {
                    append_warning(&mut warning, "Target window closed — recording saved");
                    break 'capture;
                }
                WindowHealth::Minimized => {
                    if !auto_paused_minimized {
                        auto_paused_minimized = true;
                        if !clock.is_paused() {
                            clock.pause();
                            let pause_hns = clock.elapsed_hns();
                            if let Err(err) = flush_pending_video(
                                &mut pending_video,
                                &mut nv12_buf,
                                &mut encoder,
                                pause_hns,
                                frame_dur_hns,
                                &mut encoded_video_frames,
                            ) {
                                fatal_err = Some(format!("Video encode error: {err}"));
                                break 'capture;
                            }
                            drain_audio_until(
                                &mut audio_mixer,
                                &mut encoder,
                                pause_hns,
                                &mut audio_frames_written,
                                &snapshot,
                                egui_slot,
                                &mut warning,
                            );
                            next_due_hns = pause_hns;
                            if let Some(ref mut m) = audio_mixer {
                                m.discard_pending();
                            }
                            snapshot.set_phase(RecordPhase::Paused);
                            wake_ui(egui_slot);
                        }
                    }
                }
                WindowHealth::Active => {
                    if auto_paused_minimized {
                        auto_paused_minimized = false;
                        if !user_paused && clock.is_paused() {
                            if let Some(ref mut m) = audio_mixer {
                                m.discard_pending();
                            }
                            clock.resume();
                            next_due_hns = clock.elapsed_hns();
                            snapshot.set_phase(RecordPhase::Recording);
                            wake_ui(egui_slot);
                        }
                    }
                }
            }
        }

        // 3. While paused, keep draining WGC + discarding audio without advancing timeline.
        if clock.is_paused() {
            let _ = capturer.poll_latest_frame();
            if let Some(ref mut m) = audio_mixer {
                m.discard_pending();
            }
            thread::sleep(Duration::from_millis(20));
            continue;
        }

        // 4. Pump WASAPI packets early so OS capture ring never overflows during encode.
        if let Some(ref mut mixer) = audio_mixer {
            if let Some(w) = mixer.pump_packets() {
                log::warn!("Audio pump warning: {w}");
                append_warning(&mut warning, w);
            }
            sync_audio_hud(&audio_mixer, &snapshot, egui_slot);
        }

        // 5. Elapsed-time video pacing: skip missed deadlines instead of compressing playback speed.
        let now_hns = clock.elapsed_hns();
        if now_hns < next_due_hns {
            let wait_us = ((next_due_hns - now_hns) / 10).min(10_000) as u64;
            thread::sleep(Duration::from_micros(wait_us.max(500)));
            continue;
        }

        if let Err(err) = flush_pending_video(
            &mut pending_video,
            &mut nv12_buf,
            &mut encoder,
            now_hns,
            10_000,
            &mut encoded_video_frames,
        ) {
            fatal_err = Some(format!("Video encode error: {err}"));
            break 'capture;
        }

        // Periodically refresh display HDR state regardless of current capture format so enabling
        // HDR or connecting an HDR display mid-recording dynamically upgrades WGC to FP16.
        color_cache.refresh_if_due();
        let want_hdr_fp16 = !fp16_upgrade_blocked && color_cache.should_capture_hdr_fp16(&request.target);
        if want_hdr_fp16 != capturer.is_hdr_fp16() {
            match capturer.set_hdr_fp16(want_hdr_fp16) {
                Ok(true) => {
                    log::info!(
                        "Switched WGC capture format mid-recording (hdr_fp16={want_hdr_fp16})"
                    );
                }
                Ok(false) => {}
                Err(err) => {
                    log::warn!(
                        "Failed to switch WGC format (hdr_fp16={want_hdr_fp16}): {err}"
                    );
                    if want_hdr_fp16 {
                        fp16_upgrade_blocked = true;
                    }
                }
            }
        }

        if let Some((tex, fw, fh, frame_gen)) = capturer.poll_latest_frame() {
            let is_new_frame = last_frame
                .as_ref()
                .is_none_or(|(_, _, _, prev_gen, _)| *prev_gen != frame_gen);
            if is_new_frame {
                // Bind tone-map parameters to the newly arrived frame generation so a cached
                // texture from a previous monitor is never reprocessed with the new monitor's scale.
                let frame_hdr = capturer
                    .is_hdr_fp16()
                    .then(|| color_cache.resolve_target_hdr_params(&request.target));
                last_frame = Some((tex, fw, fh, frame_gen, frame_hdr));
            }
        }

        if let Some((ref tex, fw, fh, _, frame_hdr)) = last_frame {
            let frame_crop = match compute_area_crop(&request.target, fw, fh) {
                Ok(c) => c,
                Err(msg) => {
                    append_warning(&mut warning, format!("{msg} — recording saved"));
                    break 'capture;
                }
            };
            if let Err(err) = pipeline.convert_to_nv12(
                tex,
                fw,
                fh,
                frame_crop,
                dst_w,
                dst_h,
                frame_hdr,
                &mut nv12_buf,
            ) {
                fatal_err = Some(format!("Frame conversion error: {err}"));
                break 'capture;
            }
            if first_frame_poster.is_none() {
                first_frame_poster = nv12_to_square_rgba_thumb(&nv12_buf, dst_w, dst_h, 80);
            }
            let staged = std::mem::replace(&mut nv12_buf, Vec::with_capacity(nv12_capacity));
            pending_video = Some((staged, now_hns));
        }

        let missed_steps = ((now_hns - next_due_hns) / frame_dur_hns).max(0) + 1;
        next_due_hns += missed_steps * frame_dur_hns;

        // 6. Advance continuous audio independently against active elapsed time.
        let post_video_hns = clock.elapsed_hns();
        drain_audio_until(
            &mut audio_mixer,
            &mut encoder,
            post_video_hns,
            &mut audio_frames_written,
            &snapshot,
            egui_slot,
            &mut warning,
        );

        snapshot.set_elapsed_ms(clock.elapsed_ms());

        // 7. Periodic free-disk safeguard.
        if last_disk_check.elapsed() >= DISK_CHECK_INTERVAL {
            last_disk_check = Instant::now();
            if let Ok(free_bytes) = save::check_free_disk_space(&recordings_dir)
                && free_bytes < LOW_DISK_STOP_BYTES
            {
                append_warning(&mut warning, "Low disk space — recording stopped and saved");
                break 'capture;
            }
        }
    }

    // Freeze active elapsed time BEFORE flush/shutdown/finalize so reported duration matches content.
    let stop_hns = clock.elapsed_hns();
    let final_elapsed_ms = clock.elapsed_ms();
    clock.pause();

    if !discard_requested {
        if let Err(err) = flush_pending_video(
            &mut pending_video,
            &mut nv12_buf,
            &mut encoder,
            stop_hns,
            frame_dur_hns,
            &mut encoded_video_frames,
        ) && fatal_err.is_none()
        {
            fatal_err = Some(format!("Video encode error: {err}"));
        }
        drain_audio_until(
            &mut audio_mixer,
            &mut encoder,
            stop_hns,
            &mut audio_frames_written,
            &snapshot,
            egui_slot,
            &mut warning,
        );
    }

    // Stop capture + audio sources cleanly before finalizing the MP4 container.
    if let Some(mut mixer) = audio_mixer {
        mixer.stop();
    }
    capturer.stop();

    if discard_requested {
        drop(encoder);
        if let Err(err) = save::discard_partial_file(&partial_path) {
            log::warn!("{err}");
            return WorkerOutcome::Failed(err);
        }
        log::info!("Recording discarded by user");
        return WorkerOutcome::Discarded;
    }

    if encoded_video_frames == 0 {
        drop(encoder);
        if let Err(err) = save::discard_partial_file(&partial_path) {
            log::warn!("{err}");
        }
        return WorkerOutcome::Failed(
            fatal_err.unwrap_or_else(|| "No video frames were recorded.".to_string()),
        );
    }

    snapshot.set_phase(RecordPhase::Finalizing);
    wake_ui(egui_slot);

    if let Err(err) = encoder.finalize() {
        let kept = preserve_nonempty_or_cleanup(&partial_path);
        let detail = if kept {
            format!(
                "Failed to finalize MP4 ({err}). Partial recording preserved at {}",
                partial_path.display()
            )
        } else {
            format!("Failed to finalize MP4: {err}")
        };
        return WorkerOutcome::Failed(detail);
    }

    let size_bytes = match save::finalize_partial_file(&partial_path, &final_path) {
        Ok(sz) => sz,
        Err(err) => {
            // Finalize() succeeded — NEVER delete the finalized `.part` file on rename failure!
            let kept = preserve_nonempty_or_cleanup(&partial_path);
            let detail = if kept {
                format!(
                    "Saved finalized recording, but could not rename to {} ({err}). File kept at {}",
                    final_path.display(),
                    partial_path.display()
                )
            } else {
                err
            };
            return WorkerOutcome::Failed(detail);
        }
    };

    if let Some(err) = fatal_err {
        append_warning(&mut warning, format!("Stopped early ({err})"));
    }

    let mut copied_to_clipboard = false;
    if settings.auto_copy {
        match clipboard::copy_file_path(&final_path) {
            Ok(()) => copied_to_clipboard = true,
            Err(err) => {
                log::warn!("Clipboard file copy failed after recording: {err}");
                append_warning(&mut warning, "Saved (clipboard busy — click Copy)");
            }
        }
    }

    let artifact = RecordArtifact {
        path: final_path,
        duration: Duration::from_millis(final_elapsed_ms),
        size_bytes,
        width: dst_w,
        height: dst_h,
        fps,
        had_audio: has_audio_stream,
        hardware_transforms_requested,
        copied_to_clipboard,
        warning,
        poster: first_frame_poster,
    };

    log::info!(
        "Recording saved: {} ({} bytes, {}x{} @ {}fps, {:.1}s, hw_req={}, audio={}, copied={})",
        artifact.path.display(),
        artifact.size_bytes,
        artifact.width,
        artifact.height,
        artifact.fps,
        artifact.duration.as_secs_f32(),
        artifact.hardware_transforms_requested,
        artifact.had_audio,
        artifact.copied_to_clipboard
    );
    WorkerOutcome::Saved(artifact)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::{ScreenRect, monitors};

    #[test]
    fn compute_area_crop_rejects_out_of_bounds_area_instead_of_expanding() {
        let mon = ScreenRect {
            x: 0,
            y: 0,
            width: 2560,
            height: 1440,
        };
        let area = RecordTarget::Area {
            hmonitor: 1,
            monitor_rect: mon,
            crop_phys: ScreenRect {
                x: 2200,
                y: 100,
                width: 300,
                height: 300,
            },
        };
        // Display resolution shrinks from 2560 -> 1920: crop must error, NEVER return Ok(None)
        assert!(compute_area_crop(&area, 1920, 1080).is_err());

        // Non-area targets legitimately return Ok(None)
        let disp = RecordTarget::Display {
            hmonitor: 1,
            monitor_rect: mon,
        };
        assert_eq!(compute_area_crop(&disp, 1920, 1080), Ok(None));
    }

    /// Real end-to-end Windows Graphics Capture -> D3D11 NV12 -> Media Foundation H.264/fMP4
    /// smoke test. Runs live against the primary monitor for ~1 second with pause/resume, produces
    /// a real MP4 in OS temp, verifies ISO BMFF ftyp + moov/mdat structure, and cleans up.
    #[test]
    fn real_wgc_d3d11_mf_mp4_recording_smoke_test() {
        if !is_wgc_supported() {
            eprintln!("Skipping WGC smoke test: WGC unsupported on this OS");
            return;
        }
        let mons = monitors();
        let Some(primary) = mons.first().copied() else {
            eprintln!("Skipping WGC smoke test: no display monitor enumerated");
            return;
        };

        let temp_dir =
            std::env::temp_dir().join(format!("reticle_real_record_smoke_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp_dir);

        let crop_w = (primary.rect.width.min(640)) & !1;
        let crop_h = (primary.rect.height.min(360)) & !1;
        let target = RecordTarget::Area {
            hmonitor: primary.hmonitor,
            monitor_rect: primary.rect,
            crop_phys: ScreenRect {
                x: primary.rect.x,
                y: primary.rect.y,
                width: crop_w.max(64),
                height: crop_h.max(64),
            },
        };
        let settings = crate::record::RecordSettings {
            quality: RecordQuality::Share,
            fps: 30,
            system_audio: false,
            mic: false,
            countdown_secs: 0,
            auto_copy: false,
            capture_cursor: true,
            save_dir: Some(temp_dir.to_string_lossy().into_owned()),
        };

        let (ui_tx, ui_rx) = mpsc::channel();
        let egui_slot: EguiContextSlot = Arc::new(std::sync::OnceLock::new());
        let mut controller = RecordController::new();
        let snap = controller.snapshot();
        controller
            .start(RecordRequest { target, settings }, None, ui_tx, egui_slot)
            .expect("start recording");

        // Wait for cold-start initialization (D3D11 + WGC + first frame + MF) before timing capture.
        let ready_deadline = Instant::now() + Duration::from_secs(5);
        while snap.phase() != RecordPhase::Recording && Instant::now() < ready_deadline {
            thread::sleep(Duration::from_millis(15));
        }
        assert_eq!(
            snap.phase(),
            RecordPhase::Recording,
            "recorder never entered Recording phase"
        );

        // Record for ~500ms, pause 150ms, resume ~400ms, then stop.
        thread::sleep(Duration::from_millis(500));
        controller.send_control(RecordControl::TogglePause);
        thread::sleep(Duration::from_millis(150));
        controller.send_control(RecordControl::TogglePause);
        thread::sleep(Duration::from_millis(400));
        controller.send_control(RecordControl::Stop);

        let event = ui_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("recording finished event");
        assert!(controller.stop_and_wait(Duration::from_secs(3)));

        match event {
            UiEvent::RecordingFinished(Ok(artifact)) => {
                assert!(artifact.path.exists(), "MP4 output missing");
                assert!(
                    artifact.size_bytes > 1024,
                    "MP4 suspiciously small: {}",
                    artifact.size_bytes
                );
                let data = std::fs::read(&artifact.path).expect("read MP4");
                assert!(
                    data.len() >= 12 && &data[4..8] == b"ftyp",
                    "MP4 missing ISO BMFF ftyp box"
                );
                assert!(
                    data.windows(4).any(|w| w == b"moov"),
                    "MP4 missing moov box"
                );
                assert_eq!(artifact.width % 2, 0);
                assert_eq!(artifact.height % 2, 0);
                let poster = artifact.poster.as_ref().expect("first-frame poster thumb");
                assert_eq!((poster.width, poster.height), (80, 80));
                assert_eq!(poster.rgba.len(), 80 * 80 * 4);
                for px in poster.rgba.as_chunks::<4>().0 {
                    assert_eq!(px[3], 255, "poster pixel must be opaque");
                }
                assert!(
                    artifact.duration >= Duration::from_millis(700)
                        && artifact.duration <= Duration::from_millis(1500),
                    "unexpected encoded duration: {:?}",
                    artifact.duration
                );
                eprintln!(
                    "Smoke MP4 OK: {}x{} @ {}fps, {} bytes, hw_req={}, dur={:?}",
                    artifact.width,
                    artifact.height,
                    artifact.fps,
                    artifact.size_bytes,
                    artifact.hardware_transforms_requested,
                    artifact.duration
                );
            }
            UiEvent::RecordingFinished(Err(err)) => {
                panic!("Real WGC/MF smoke recording failed: {err}");
            }
            other => panic!("Unexpected UI event: {other:?}"),
        }

        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
