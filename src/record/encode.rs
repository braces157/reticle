use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use windows::core::{s, w, IUnknown, Interface, PCSTR, PCWSTR};
use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::Graphics::Direct3D11::ID3D11Device;
use windows::Win32::Media::MediaFoundation::{
    eAVEncH264VProfile_Main, IMFAttributes, IMFDXGIDeviceManager, IMFMediaBuffer, IMFMediaType,
    IMFSample, IMFSinkWriter, MF_MT_AAC_PAYLOAD_TYPE, MF_MT_AUDIO_AVG_BYTES_PER_SECOND,
    MF_MT_AUDIO_BITS_PER_SAMPLE, MF_MT_AUDIO_BLOCK_ALIGNMENT, MF_MT_AUDIO_NUM_CHANNELS,
    MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_AVG_BITRATE, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_RATE,
    MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_MPEG2_PROFILE,
    MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE, MF_MT_TRANSFER_FUNCTION, MF_MT_VIDEO_NOMINAL_RANGE,
    MF_MT_VIDEO_PRIMARIES, MF_MT_YUV_MATRIX,
    MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, MF_SINK_WRITER_D3D_MANAGER,
    MF_TRANSCODE_CONTAINERTYPE, MF_VERSION, MFAudioFormat_AAC, MFAudioFormat_PCM,
    MFCreateAttributes, MFCreateDXGIDeviceManager, MFCreateMediaType, MFCreateMemoryBuffer,
    MFCreateSample, MFCreateSinkWriterFromURL, MFMediaType_Audio, MFMediaType_Video,
    MFNominalRange_16_235, MFShutdown, MFSTARTUP_NOSOCKET, MFStartup,
    MFTranscodeContainerType_FMPEG4, MFTranscodeContainerType_MPEG4, MFVideoFormat_H264,
    MFVideoFormat_NV12, MFVideoInterlace_Progressive, MFVideoPrimaries_BT709,
    MFVideoTransFunc_709, MFVideoTransferMatrix_BT709,
};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};

const AUDIO_SAMPLE_RATE: u32 = 48_000;
const AUDIO_CHANNELS: u32 = 2;
const AUDIO_BITS_PER_SAMPLE: u32 = 16;
const PCM_BLOCK_ALIGNMENT: u32 = AUDIO_CHANNELS * (AUDIO_BITS_PER_SAMPLE / 8);
const PCM_AVG_BYTES_PER_SECOND: u32 = AUDIO_SAMPLE_RATE * PCM_BLOCK_ALIGNMENT;

#[derive(Debug, Clone, Copy)]
pub struct EncoderConfig {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate: u32,
    pub enable_audio: bool,
    pub audio_bitrate: u32,
}

impl EncoderConfig {
    pub fn validate(&self) -> Result<(), String> {
        if self.width == 0 || self.height == 0 {
            return Err("encoder dimensions must be non-zero".to_string());
        }
        if !self.width.is_multiple_of(2) || !self.height.is_multiple_of(2) {
            return Err(format!(
                "H.264 NV12 requires even dimensions, got {}x{}",
                self.width, self.height
            ));
        }
        if self.fps == 0 {
            return Err("encoder fps must be greater than zero".to_string());
        }
        if self.bitrate == 0 {
            return Err("encoder video bitrate must be greater than zero".to_string());
        }
        if self.enable_audio && self.audio_bitrate == 0 {
            return Err("encoder audio bitrate must be greater than zero".to_string());
        }
        Ok(())
    }
}

/// Media Foundation H.264/AAC MP4 sink writer.
///
/// Field drop order is significant: `sink_writer` and `dxgi_manager` MUST drop before
/// `_mf_session` calls `MFShutdown()`.
pub struct Mp4Encoder {
    sink_writer: Option<IMFSinkWriter>,
    dxgi_manager: Option<IMFDXGIDeviceManager>,
    _mf_session: MfSession,
    video_stream_index: u32,
    audio_stream_index: Option<u32>,
    nv12_min_bytes: usize,
    hardware_transforms_requested: bool,
    used_fragmented_mp4: bool,
}

impl Mp4Encoder {
    pub fn create(
        output_path: &Path,
        cfg: EncoderConfig,
        d3d_device: Option<&ID3D11Device>,
    ) -> Result<Self, String> {
        cfg.validate()?;

        let mf_session = MfSession::startup()?;
        let wide_url: Vec<u16> = output_path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();

        // Prefer fragmented MP4 (crash-safe) with hardware encoding and explicit BT.709 SDR
        // metadata first, falling back through software / regular MP4 and minimal metadata for
        // third-party MFT compatibility.
        let attempts = [
            (true, true, true),
            (false, true, true),
            (true, false, true),
            (false, false, true),
            (true, true, false),
            (false, true, false),
            (true, false, false),
            (false, false, false),
        ];

        let mut last_err = String::new();
        for (use_hardware, use_fmp4, full_color_metadata) in attempts {
            let device = if use_hardware { d3d_device } else { None };
            match try_create_writer(
                &wide_url,
                cfg,
                device,
                use_hardware,
                use_fmp4,
                full_color_metadata,
            ) {
                Ok((sink_writer, dxgi_manager, video_stream_index, audio_stream_index)) => {
                    let nv12_min_bytes = (cfg.width as usize)
                        .saturating_mul(cfg.height as usize)
                        .saturating_mul(3)
                        / 2;
                    return Ok(Self {
                        sink_writer: Some(sink_writer),
                        dxgi_manager,
                        _mf_session: mf_session,
                        video_stream_index,
                        audio_stream_index,
                        nv12_min_bytes,
                        hardware_transforms_requested: use_hardware,
                        used_fragmented_mp4: use_fmp4,
                    });
                }
                Err(e) => {
                    log::warn!(
                        "MP4 encoder init failed (hardware={use_hardware}, fmp4={use_fmp4}, color_meta={full_color_metadata}): {e}"
                    );
                    last_err = e;
                    // Remove any partial output created before retrying the next configuration.
                    let _ = std::fs::remove_file(output_path);
                }
            }
        }

        Err(format!(
            "failed to initialize H.264/MP4 encoder (all hardware/software fallbacks failed): {last_err}"
        ))
    }

    pub fn hardware_transforms_requested(&self) -> bool {
        self.hardware_transforms_requested
    }

    pub fn used_fragmented_mp4(&self) -> bool {
        self.used_fragmented_mp4
    }

    pub fn write_video_nv12(
        &mut self,
        nv12: &[u8],
        timestamp_hns: i64,
        duration_hns: i64,
    ) -> Result<(), String> {
        if nv12.len() < self.nv12_min_bytes {
            return Err(format!(
                "NV12 frame buffer too small: got {} bytes, need at least {}",
                nv12.len(),
                self.nv12_min_bytes
            ));
        }

        let writer = self
            .sink_writer
            .as_ref()
            .ok_or_else(|| "encoder already finalized".to_string())?;
        write_bytes_sample(writer, self.video_stream_index, nv12, timestamp_hns, duration_hns)
    }

    pub fn write_audio_pcm_i16(
        &mut self,
        samples: &[i16],
        timestamp_hns: i64,
        duration_hns: i64,
    ) -> Result<(), String> {
        let Some(audio_idx) = self.audio_stream_index else {
            return Ok(());
        };
        if samples.is_empty() {
            return Ok(());
        }

        let writer = self
            .sink_writer
            .as_ref()
            .ok_or_else(|| "encoder already finalized".to_string())?;

        // SAFETY: `i16` has no padding or invalid bit patterns and Windows is little-endian.
        let bytes = unsafe {
            std::slice::from_raw_parts(samples.as_ptr().cast::<u8>(), std::mem::size_of_val(samples))
        };
        write_bytes_sample(writer, audio_idx, bytes, timestamp_hns, duration_hns)
    }

    pub fn finalize(mut self) -> Result<(), String> {
        let writer = self
            .sink_writer
            .take()
            .ok_or_else(|| "encoder already finalized".to_string())?;
        // SAFETY: Writer has had BeginWriting called and all samples submitted.
        let res = unsafe { writer.Finalize() }
            .map_err(|e| format!("failed to finalize MP4 output: {e}"));
        // Explicitly release writer and DXGI manager before `_mf_session` drops and calls MFShutdown.
        drop(writer);
        self.dxgi_manager.take();
        res
    }
}

struct MfModuleGuard(HMODULE);

impl Drop for MfModuleGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Balances a successful `LoadLibraryExW` call for this module handle.
            let _ = unsafe { FreeLibrary(self.0) };
        }
    }
}

struct MfSession {
    // Dropped AFTER `MfSession::drop` calls `MFShutdown()` so delay-loaded MF DLLs stay pinned.
    _mfreadwrite: MfModuleGuard,
    _mfplat: MfModuleGuard,
}

fn load_and_verify_mf_dll(
    dll_name: PCWSTR,
    display_name: &str,
    required_exports: &[PCSTR],
) -> Result<MfModuleGuard, String> {
    // SAFETY: Loads a system DLL from System32 to preflight delay-loaded Media Foundation calls.
    let module = unsafe { LoadLibraryExW(dll_name, None, LOAD_LIBRARY_SEARCH_SYSTEM32) }.map_err(
        |e| {
            format!(
                "Media Foundation ({display_name}) is not installed on this system ({e}). \
                 On Windows N editions, install the Media Feature Pack to enable screen recording."
            )
        },
    )?;
    let guard = MfModuleGuard(module);
    for &export in required_exports {
        // SAFETY: `module` is a live loaded library handle and `export` is a static NUL-terminated ASCII name.
        if unsafe { GetProcAddress(guard.0, export) }.is_none() {
            let sym = unsafe { export.to_string() }.unwrap_or_else(|_| "unknown".to_string());
            return Err(format!(
                "Media Foundation ({display_name}) is missing required export `{sym}`. \
                 Install or repair the Windows Media Feature Pack."
            ));
        }
    }
    Ok(guard)
}

impl MfSession {
    fn startup() -> Result<Self, String> {
        let mfplat = load_and_verify_mf_dll(
            w!("mfplat.dll"),
            "mfplat.dll",
            &[
                s!("MFStartup"),
                s!("MFShutdown"),
                s!("MFCreateAttributes"),
                s!("MFCreateMediaType"),
                s!("MFCreateMemoryBuffer"),
                s!("MFCreateSample"),
                s!("MFCreateDXGIDeviceManager"),
            ],
        )?;
        let mfreadwrite = load_and_verify_mf_dll(
            w!("mfreadwrite.dll"),
            "mfreadwrite.dll",
            &[s!("MFCreateSinkWriterFromURL")],
        )?;

        // SAFETY: Both delay-loaded MF DLLs and their required exports are loaded and verified above;
        // balances with MFShutdown in Drop.
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET) }.map_err(|e| {
            format!(
                "Media Foundation startup failed ({e}). On Windows N editions, install the Media Feature Pack."
            )
        })?;
        Ok(Self {
            _mfreadwrite: mfreadwrite,
            _mfplat: mfplat,
        })
    }
}

impl Drop for MfSession {
    fn drop(&mut self) {
        // SAFETY: Balances the single successful MFStartup in `MfSession::startup` while module
        // guards are still alive (field drops run after `Drop::drop`).
        let _ = unsafe { MFShutdown() };
    }
}

fn try_create_writer(
    wide_url: &[u16],
    cfg: EncoderConfig,
    d3d_device: Option<&ID3D11Device>,
    use_hardware: bool,
    use_fmp4: bool,
    full_color_metadata: bool,
) -> Result<(IMFSinkWriter, Option<IMFDXGIDeviceManager>, u32, Option<u32>), String> {
    let mut attrs_opt: Option<IMFAttributes> = None;
    // SAFETY: `attrs_opt` is a valid out pointer for `IMFAttributes`.
    unsafe { MFCreateAttributes(&mut attrs_opt, 3) }
        .map_err(|e| format!("MFCreateAttributes failed: {e}"))?;
    let attrs = attrs_opt.ok_or_else(|| "MFCreateAttributes returned null".to_string())?;

    let container = if use_fmp4 {
        MFTranscodeContainerType_FMPEG4
    } else {
        MFTranscodeContainerType_MPEG4
    };
    // SAFETY: Setting standard container type and hardware transform attributes.
    unsafe {
        attrs
            .SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &container)
            .map_err(|e| format!("SetGUID(MF_TRANSCODE_CONTAINERTYPE) failed: {e}"))?;
        attrs
            .SetUINT32(
                &MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS,
                u32::from(use_hardware),
            )
            .map_err(|e| format!("SetUINT32(MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS) failed: {e}"))?;
    }
    let dxgi_manager = if let Some(device) = d3d_device {
        let mut reset_token: u32 = 0;
        let mut mgr_opt: Option<IMFDXGIDeviceManager> = None;
        // SAFETY: Valid out pointers for `MFCreateDXGIDeviceManager`.
        unsafe { MFCreateDXGIDeviceManager(&mut reset_token, &mut mgr_opt) }
            .map_err(|e| format!("MFCreateDXGIDeviceManager failed: {e}"))?;
        let mgr = mgr_opt.ok_or_else(|| "MFCreateDXGIDeviceManager returned null".to_string())?;

        let unknown: IUnknown = device
            .cast()
            .map_err(|e| format!("failed to cast ID3D11Device to IUnknown: {e}"))?;
        // SAFETY: `unknown` is a valid D3D11 device bound to the manager using its reset token.
        unsafe { mgr.ResetDevice(&unknown, reset_token) }
            .map_err(|e| format!("IMFDXGIDeviceManager::ResetDevice failed: {e}"))?;

        let mgr_unknown: IUnknown = mgr
            .cast()
            .map_err(|e| format!("failed to cast DXGI manager to IUnknown: {e}"))?;
        // SAFETY: `MF_SINK_WRITER_D3D_MANAGER` expects an `IUnknown` implementing IMFDXGIDeviceManager.
        unsafe { attrs.SetUnknown(&MF_SINK_WRITER_D3D_MANAGER, &mgr_unknown) }
            .map_err(|e| format!("failed to set MF_SINK_WRITER_D3D_MANAGER: {e}"))?;
        Some(mgr)
    } else {
        None
    };

    // SAFETY: `wide_url` is null-terminated and lives across the call; `attrs` is initialized.
    let writer = unsafe { MFCreateSinkWriterFromURL(PCWSTR(wide_url.as_ptr()), None, &attrs) }
        .map_err(|e| format!("MFCreateSinkWriterFromURL failed: {e}"))?;

    let video_out = build_video_output_type(cfg, full_color_metadata)?;
    // SAFETY: `video_out` is a configured H.264 IMFMediaType.
    let video_idx = unsafe { writer.AddStream(&video_out) }
        .map_err(|e| format!("AddStream(H.264) failed: {e}"))?;

    let video_in = build_video_input_type(cfg, full_color_metadata)?;
    // SAFETY: `video_in` is a configured NV12 IMFMediaType matching `video_idx`.
    unsafe { writer.SetInputMediaType(video_idx, &video_in, None) }
        .map_err(|e| format!("SetInputMediaType(NV12) failed: {e}"))?;

    let audio_idx = if cfg.enable_audio {
        let audio_out = build_audio_output_type(cfg)?;
        // SAFETY: `audio_out` is a configured AAC IMFMediaType.
        let idx = unsafe { writer.AddStream(&audio_out) }
            .map_err(|e| format!("AddStream(AAC) failed: {e}"))?;

        let audio_in = build_audio_input_type()?;
        // SAFETY: `audio_in` is a configured PCM IMFMediaType matching `idx`.
        unsafe { writer.SetInputMediaType(idx, &audio_in, None) }
            .map_err(|e| format!("SetInputMediaType(PCM) failed: {e}"))?;
        Some(idx)
    } else {
        None
    };

    // SAFETY: All streams and input media types are configured.
    unsafe { writer.BeginWriting() }.map_err(|e| format!("BeginWriting failed: {e}"))?;

    Ok((writer, dxgi_manager, video_idx, audio_idx))
}

fn build_video_output_type(
    cfg: EncoderConfig,
    full_color_metadata: bool,
) -> Result<IMFMediaType, String> {
    // SAFETY: Creates a fresh empty IMFMediaType.
    let mt = unsafe { MFCreateMediaType() }.map_err(|e| format!("MFCreateMediaType failed: {e}"))?;
    let frame_size = pack_u64(cfg.width, cfg.height);
    let frame_rate = pack_u64(cfg.fps, 1);
    let par = pack_u64(1, 1);

    // SAFETY: Setting standard H.264 output media type attributes.
    unsafe {
        mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
            .map_err(|e| format!("video out MF_MT_MAJOR_TYPE failed: {e}"))?;
        mt.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)
            .map_err(|e| format!("video out MF_MT_SUBTYPE failed: {e}"))?;
        mt.SetUINT32(&MF_MT_AVG_BITRATE, cfg.bitrate)
            .map_err(|e| format!("video out MF_MT_AVG_BITRATE failed: {e}"))?;
        mt.SetUINT32(
            &MF_MT_INTERLACE_MODE,
            MFVideoInterlace_Progressive.0 as u32,
        )
        .map_err(|e| format!("video out MF_MT_INTERLACE_MODE failed: {e}"))?;
        mt.SetUINT64(&MF_MT_FRAME_SIZE, frame_size)
            .map_err(|e| format!("video out MF_MT_FRAME_SIZE failed: {e}"))?;
        mt.SetUINT64(&MF_MT_FRAME_RATE, frame_rate)
            .map_err(|e| format!("video out MF_MT_FRAME_RATE failed: {e}"))?;
        mt.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, par)
            .map_err(|e| format!("video out MF_MT_PIXEL_ASPECT_RATIO failed: {e}"))?;
        mt.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_Main.0 as u32)
            .map_err(|e| format!("video out MF_MT_MPEG2_PROFILE failed: {e}"))?;
        if full_color_metadata {
            // Tag explicit SDR BT.709 limited-range VUI/colr metadata so players on HDR displays
            // never misinterpret nominal range or apply HDR/Auto-HDR brightness boosts.
            mt.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)
                .map_err(|e| format!("video out MF_MT_VIDEO_PRIMARIES failed: {e}"))?;
            mt.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)
                .map_err(|e| format!("video out MF_MT_TRANSFER_FUNCTION failed: {e}"))?;
            mt.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)
                .map_err(|e| format!("video out MF_MT_YUV_MATRIX failed: {e}"))?;
            mt.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)
                .map_err(|e| format!("video out MF_MT_VIDEO_NOMINAL_RANGE failed: {e}"))?;
        }
    }
    Ok(mt)
}

fn build_video_input_type(
    cfg: EncoderConfig,
    full_color_metadata: bool,
) -> Result<IMFMediaType, String> {
    // SAFETY: Creates a fresh empty IMFMediaType.
    let mt = unsafe { MFCreateMediaType() }.map_err(|e| format!("MFCreateMediaType failed: {e}"))?;
    let frame_size = pack_u64(cfg.width, cfg.height);
    let frame_rate = pack_u64(cfg.fps, 1);
    let par = pack_u64(1, 1);

    // SAFETY: Setting standard NV12 input media type attributes.
    unsafe {
        mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
            .map_err(|e| format!("video in MF_MT_MAJOR_TYPE failed: {e}"))?;
        mt.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)
            .map_err(|e| format!("video in MF_MT_SUBTYPE failed: {e}"))?;
        mt.SetUINT32(
            &MF_MT_INTERLACE_MODE,
            MFVideoInterlace_Progressive.0 as u32,
        )
        .map_err(|e| format!("video in MF_MT_INTERLACE_MODE failed: {e}"))?;
        mt.SetUINT64(&MF_MT_FRAME_SIZE, frame_size)
            .map_err(|e| format!("video in MF_MT_FRAME_SIZE failed: {e}"))?;
        mt.SetUINT64(&MF_MT_FRAME_RATE, frame_rate)
            .map_err(|e| format!("video in MF_MT_FRAME_RATE failed: {e}"))?;
        mt.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, par)
            .map_err(|e| format!("video in MF_MT_PIXEL_ASPECT_RATIO failed: {e}"))?;
        mt.SetUINT32(&MF_MT_DEFAULT_STRIDE, cfg.width)
            .map_err(|e| format!("video in MF_MT_DEFAULT_STRIDE failed: {e}"))?;
        mt.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)
            .map_err(|e| format!("video in MF_MT_YUV_MATRIX failed: {e}"))?;
        if full_color_metadata {
            mt.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)
                .map_err(|e| format!("video in MF_MT_VIDEO_PRIMARIES failed: {e}"))?;
            mt.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)
                .map_err(|e| format!("video in MF_MT_TRANSFER_FUNCTION failed: {e}"))?;
            mt.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)
                .map_err(|e| format!("video in MF_MT_VIDEO_NOMINAL_RANGE failed: {e}"))?;
        }
    }
    Ok(mt)
}

fn build_audio_output_type(cfg: EncoderConfig) -> Result<IMFMediaType, String> {
    // SAFETY: Creates a fresh empty IMFMediaType.
    let mt = unsafe { MFCreateMediaType() }.map_err(|e| format!("MFCreateMediaType failed: {e}"))?;

    // SAFETY: Setting standard AAC output media type attributes.
    unsafe {
        mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)
            .map_err(|e| format!("audio out MF_MT_MAJOR_TYPE failed: {e}"))?;
        mt.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)
            .map_err(|e| format!("audio out MF_MT_SUBTYPE failed: {e}"))?;
        mt.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, AUDIO_SAMPLE_RATE)
            .map_err(|e| format!("audio out MF_MT_AUDIO_SAMPLES_PER_SECOND failed: {e}"))?;
        mt.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, AUDIO_CHANNELS)
            .map_err(|e| format!("audio out MF_MT_AUDIO_NUM_CHANNELS failed: {e}"))?;
        mt.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, AUDIO_BITS_PER_SAMPLE)
            .map_err(|e| format!("audio out MF_MT_AUDIO_BITS_PER_SAMPLE failed: {e}"))?;
        mt.SetUINT32(
            &MF_MT_AUDIO_AVG_BYTES_PER_SECOND,
            audio_avg_bytes_per_sec(cfg.audio_bitrate),
        )
        .map_err(|e| format!("audio out MF_MT_AUDIO_AVG_BYTES_PER_SECOND failed: {e}"))?;
        mt.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0)
            .map_err(|e| format!("audio out MF_MT_AAC_PAYLOAD_TYPE failed: {e}"))?;
    }
    Ok(mt)
}

fn build_audio_input_type() -> Result<IMFMediaType, String> {
    // SAFETY: Creates a fresh empty IMFMediaType.
    let mt = unsafe { MFCreateMediaType() }.map_err(|e| format!("MFCreateMediaType failed: {e}"))?;

    // SAFETY: Setting standard stereo 48 kHz 16-bit PCM input media type attributes.
    unsafe {
        mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)
            .map_err(|e| format!("audio in MF_MT_MAJOR_TYPE failed: {e}"))?;
        mt.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)
            .map_err(|e| format!("audio in MF_MT_SUBTYPE failed: {e}"))?;
        mt.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, AUDIO_SAMPLE_RATE)
            .map_err(|e| format!("audio in MF_MT_AUDIO_SAMPLES_PER_SECOND failed: {e}"))?;
        mt.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, AUDIO_CHANNELS)
            .map_err(|e| format!("audio in MF_MT_AUDIO_NUM_CHANNELS failed: {e}"))?;
        mt.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, AUDIO_BITS_PER_SAMPLE)
            .map_err(|e| format!("audio in MF_MT_AUDIO_BITS_PER_SAMPLE failed: {e}"))?;
        mt.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, PCM_BLOCK_ALIGNMENT)
            .map_err(|e| format!("audio in MF_MT_AUDIO_BLOCK_ALIGNMENT failed: {e}"))?;
        mt.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, PCM_AVG_BYTES_PER_SECOND)
            .map_err(|e| format!("audio in MF_MT_AUDIO_AVG_BYTES_PER_SECOND failed: {e}"))?;
    }
    Ok(mt)
}

fn write_bytes_sample(
    writer: &IMFSinkWriter,
    stream_index: u32,
    bytes: &[u8],
    timestamp_hns: i64,
    duration_hns: i64,
) -> Result<(), String> {
    let len_u32 = u32::try_from(bytes.len())
        .map_err(|_| format!("media sample too large: {} bytes", bytes.len()))?;

    // SAFETY: Allocates a memory buffer of `len_u32` bytes owned by `buffer`.
    let buffer: IMFMediaBuffer = unsafe { MFCreateMemoryBuffer(len_u32) }
        .map_err(|e| format!("MFCreateMemoryBuffer failed: {e}"))?;

    {
        let mut dst_ptr: *mut u8 = std::ptr::null_mut();
        // SAFETY: `dst_ptr` is a valid out pointer; `BufferLockGuard` unlocks on scope exit.
        unsafe { buffer.Lock(&mut dst_ptr, None, None) }
            .map_err(|e| format!("IMFMediaBuffer::Lock failed: {e}"))?;
        let _unlock = BufferLockGuard(&buffer);
        if dst_ptr.is_null() {
            return Err("IMFMediaBuffer::Lock returned null pointer".to_string());
        }
        // SAFETY: `buffer` was allocated with capacity >= `bytes.len()`.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst_ptr, bytes.len()) };
    }

    // SAFETY: Exactly `len_u32` valid bytes were written into `buffer`.
    unsafe { buffer.SetCurrentLength(len_u32) }
        .map_err(|e| format!("SetCurrentLength failed: {e}"))?;

    // SAFETY: Creates a fresh empty IMFSample.
    let sample: IMFSample =
        unsafe { MFCreateSample() }.map_err(|e| format!("MFCreateSample failed: {e}"))?;
    // SAFETY: Attaching valid buffer and timestamps before handing sample to sink writer.
    unsafe {
        sample
            .AddBuffer(&buffer)
            .map_err(|e| format!("AddBuffer failed: {e}"))?;
        sample
            .SetSampleTime(timestamp_hns)
            .map_err(|e| format!("SetSampleTime failed: {e}"))?;
        sample
            .SetSampleDuration(duration_hns)
            .map_err(|e| format!("SetSampleDuration failed: {e}"))?;
        writer
            .WriteSample(stream_index, &sample)
            .map_err(|e| format!("WriteSample(stream={stream_index}) failed: {e}"))?;
    }

    Ok(())
}

struct BufferLockGuard<'a>(&'a IMFMediaBuffer);

impl Drop for BufferLockGuard<'_> {
    fn drop(&mut self) {
        // SAFETY: Created only after a successful `IMFMediaBuffer::Lock` on `self.0`.
        let _ = unsafe { self.0.Unlock() };
    }
}

/// Packs a `(hi, lo)` pair of `u32` values into the Media Foundation `UINT64` attribute format.
pub fn pack_u64(hi: u32, lo: u32) -> u64 {
    ((hi as u64) << 32) | (lo as u64)
}

fn audio_avg_bytes_per_sec(audio_bitrate_bps: u32) -> u32 {
    audio_bitrate_bps / 8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_u64_encodes_hi_and_lo() {
        assert_eq!(pack_u64(1920, 1080), (1920u64 << 32) | 1080);
        assert_eq!(pack_u64(60, 1), (60u64 << 32) | 1);
        assert_eq!(pack_u64(1, 1), (1u64 << 32) | 1);
        assert_eq!(pack_u64(0, u32::MAX), u32::MAX as u64);
    }

    #[test]
    fn audio_byte_rate_math_matches_pcm_and_aac() {
        assert_eq!(PCM_BLOCK_ALIGNMENT, 4);
        assert_eq!(PCM_AVG_BYTES_PER_SECOND, 192_000);
        assert_eq!(audio_avg_bytes_per_sec(128_000), 16_000);
        assert_eq!(audio_avg_bytes_per_sec(160_000), 20_000);
    }

    #[test]
    fn encoder_config_validation_checks_invariants() {
        let valid = EncoderConfig {
            width: 1920,
            height: 1080,
            fps: 30,
            bitrate: 6_000_000,
            enable_audio: true,
            audio_bitrate: 128_000,
        };
        assert!(valid.validate().is_ok());

        let zero_dim = EncoderConfig { width: 0, ..valid };
        assert!(zero_dim.validate().is_err());

        let odd_dim = EncoderConfig { height: 1081, ..valid };
        assert!(odd_dim.validate().is_err());

        let zero_fps = EncoderConfig { fps: 0, ..valid };
        assert!(zero_fps.validate().is_err());

        let zero_vbr = EncoderConfig { bitrate: 0, ..valid };
        assert!(zero_vbr.validate().is_err());

        let zero_abr_enabled = EncoderConfig {
            enable_audio: true,
            audio_bitrate: 0,
            ..valid
        };
        assert!(zero_abr_enabled.validate().is_err());

        let zero_abr_disabled = EncoderConfig {
            enable_audio: false,
            audio_bitrate: 0,
            ..valid
        };
        assert!(zero_abr_disabled.validate().is_ok());
    }
}
