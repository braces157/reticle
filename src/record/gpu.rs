use std::mem::ManuallyDrop;
use windows::core::Interface;
use windows::Win32::Foundation::{HMODULE, RECT};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_11_0,
    D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D,
    ID3D11VideoContext, ID3D11VideoDevice, ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator,
    ID3D11VideoProcessorInputView, ID3D11VideoProcessorOutputView, D3D11_BIND_RENDER_TARGET,
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_FLAG,
    D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ,
    D3D11_SDK_VERSION, D3D11_TEX2D_VPIV, D3D11_TEX2D_VPOV, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, D3D11_VIDEO_COLOR, D3D11_VIDEO_COLOR_0,
    D3D11_VIDEO_COLOR_RGBA, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_COLOR_SPACE,
    D3D11_VIDEO_PROCESSOR_CONTENT_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_STREAM,
    D3D11_VIDEO_USAGE_OPTIMAL_SPEED, D3D11_VPIV_DIMENSION_TEXTURE2D, D3D11_VPOV_DIMENSION_TEXTURE2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
};

struct VideoProcessorState {
    video_device: ID3D11VideoDevice,
    video_context: ID3D11VideoContext,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    nv12_rt: ID3D11Texture2D,
    nv12_vpov: ID3D11VideoProcessorOutputView,
    nv12_staging: ID3D11Texture2D,
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
}

struct BgraStagingState {
    tex: ID3D11Texture2D,
    width: u32,
    height: u32,
}

/// D3D11 device + GPU `VideoProcessorBlt` BGRA-to-NV12 pipeline with CPU BT.709 fallback.
pub struct D3dVideoPipeline {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    video: Option<VideoProcessorState>,
    failed_gpu_dims: Option<(u32, u32, u32, u32)>,
    bgra_staging: Option<BgraStagingState>,
}

impl D3dVideoPipeline {
    /// Creates a D3D11 hardware device with BGRA support (and video support when available),
    /// falling back to WARP software rasterization if hardware creation fails.
    pub fn new() -> Result<Self, String> {
        let levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
        let bgra_video = D3D11_CREATE_DEVICE_FLAG(
            D3D11_CREATE_DEVICE_BGRA_SUPPORT.0 | D3D11_CREATE_DEVICE_VIDEO_SUPPORT.0,
        );

        let attempts = [
            (D3D_DRIVER_TYPE_HARDWARE, bgra_video),
            (D3D_DRIVER_TYPE_HARDWARE, D3D11_CREATE_DEVICE_BGRA_SUPPORT),
            (D3D_DRIVER_TYPE_WARP, D3D11_CREATE_DEVICE_BGRA_SUPPORT),
        ];

        let mut last_err = None;
        let mut created = None;
        for (driver_type, flags) in attempts {
            let mut dev: Option<ID3D11Device> = None;
            let mut ctx: Option<ID3D11DeviceContext> = None;
            // SAFETY: Standard D3D11 device creation with valid stack-allocated output pointers.
            let res = unsafe {
                D3D11CreateDevice(
                    None,
                    driver_type,
                    HMODULE::default(),
                    flags,
                    Some(&levels),
                    D3D11_SDK_VERSION,
                    Some(&mut dev),
                    None,
                    Some(&mut ctx),
                )
            };
            match (res, dev, ctx) {
                (Ok(()), Some(d), Some(c)) => {
                    created = Some((d, c));
                    break;
                }
                (Err(e), _, _) => last_err = Some(e.to_string()),
                _ => last_err = Some("D3D11CreateDevice returned null device or context".into()),
            }
        }

        let (device, context) = created.ok_or_else(|| {
            format!(
                "failed to create D3D11 device: {}",
                last_err.unwrap_or_else(|| "unknown error".into())
            )
        })?;

        if let Ok(mt) = device.cast::<ID3D11Multithread>() {
            // SAFETY: Enabling multithread protection before sharing device/context with WGC callback thread.
            unsafe {
                let _ = mt.SetMultithreadProtected(true);
            }
        } else if let Ok(mt) = context.cast::<ID3D11Multithread>() {
            // SAFETY: Enabling multithread protection on immediate context as fallback.
            unsafe {
                let _ = mt.SetMultithreadProtected(true);
            }
        }

        Ok(Self {
            device,
            context,
            video: None,
            failed_gpu_dims: None,
            bgra_staging: None,
        })
    }

    pub fn device(&self) -> &ID3D11Device {
        &self.device
    }

    /// Converts a BGRA D3D11 texture (with optional crop and aspect-preserving black letterbox)
    /// into tightly packed BT.709 NV12 bytes of length `dst_w * dst_h * 3 / 2`.
    #[allow(clippy::too_many_arguments)]
    pub fn convert_to_nv12(
        &mut self,
        src_tex: &ID3D11Texture2D,
        src_w: u32,
        src_h: u32,
        crop: Option<(u32, u32, u32, u32)>,
        dst_w: u32,
        dst_h: u32,
        nv12_out: &mut Vec<u8>,
    ) -> Result<(), String> {
        if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
            return Err("invalid zero dimension for NV12 conversion".into());
        }
        if !dst_w.is_multiple_of(2) || !dst_h.is_multiple_of(2) {
            return Err(format!("NV12 output size must be even ({dst_w}x{dst_h})"));
        }

        let dims = (src_w, src_h, dst_w, dst_h);
        if self.failed_gpu_dims != Some(dims) {
            match self.try_gpu_convert_to_nv12(src_tex, src_w, src_h, crop, dst_w, dst_h, nv12_out) {
                Ok(()) => return Ok(()),
                Err(err) => {
                    log::warn!("GPU VideoProcessorBlt failed ({err}); falling back to CPU NV12");
                    self.video = None;
                    self.failed_gpu_dims = Some(dims);
                }
            }
        }

        self.cpu_fallback_convert_to_nv12(src_tex, src_w, src_h, crop, dst_w, dst_h, nv12_out)
    }

    #[allow(clippy::too_many_arguments)]
    fn try_gpu_convert_to_nv12(
        &mut self,
        src_tex: &ID3D11Texture2D,
        src_w: u32,
        src_h: u32,
        crop: Option<(u32, u32, u32, u32)>,
        dst_w: u32,
        dst_h: u32,
        nv12_out: &mut Vec<u8>,
    ) -> Result<(), String> {
        let needs_rebuild = !matches!(
            &self.video,
            Some(v) if v.src_w == src_w && v.src_h == src_h && v.dst_w == dst_w && v.dst_h == dst_h
        );
        if needs_rebuild {
            self.video = Some(create_video_processor_state(&self.device, &self.context, src_w, src_h, dst_w, dst_h)?);
        }

        let vp = self.video.as_ref().expect("video processor state initialized");
        let (cx, cy, cw, ch) = clamp_crop(src_w, src_h, crop);
        let (ox, oy, fw, fh) = compute_aspect_fit_rect(cw, ch, dst_w, dst_h);

        let iv_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPIV {
                    MipSlice: 0,
                    ArraySlice: 0,
                },
            },
        };
        let mut input_view: Option<ID3D11VideoProcessorInputView> = None;
        // SAFETY: `src_tex` is a valid BGRA texture created on the same device, and `iv_desc` matches Texture2D.
        unsafe {
            vp.video_device
                .CreateVideoProcessorInputView(src_tex, &vp.enumerator, &iv_desc, Some(&mut input_view))
                .map_err(|e| format!("CreateVideoProcessorInputView: {e}"))?;
        }
        let input_view =
            input_view.ok_or_else(|| "CreateVideoProcessorInputView returned null".to_string())?;

        let src_rect = RECT {
            left: cx as i32,
            top: cy as i32,
            right: (cx + cw) as i32,
            bottom: (cy + ch) as i32,
        };
        let dst_rect = RECT {
            left: ox as i32,
            top: oy as i32,
            right: (ox + fw) as i32,
            bottom: (oy + fh) as i32,
        };
        let target_rect = RECT {
            left: 0,
            top: 0,
            right: dst_w as i32,
            bottom: dst_h as i32,
        };

        // RGB full-range (0..255) input -> BT.709 limited/studio-range (16..235) YCbCr output.
        // D3D11_VIDEO_PROCESSOR_COLOR_SPACE bit layout:
        //   Usage:1 (0) | RGB_Range:1 (1) | YCbCr_Matrix:1 (2) | YCbCr_xvYCC:1 (3) | Nominal_Range:2 (4..5)
        let input_cs = D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 2 << 4 };
        let output_cs = D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
            _bitfield: (1 << 2) | (1 << 4),
        };
        let bg_black = D3D11_VIDEO_COLOR {
            Anonymous: D3D11_VIDEO_COLOR_0 {
                RGBA: D3D11_VIDEO_COLOR_RGBA {
                    R: 0.0,
                    G: 0.0,
                    B: 0.0,
                    A: 1.0,
                },
            },
        };

        // SAFETY: All video processor interfaces and views belong to the same device; `input_view`
        // remains owned on the stack for the duration of `VideoProcessorBlt` so `ManuallyDrop` never leaks or dangles.
        unsafe {
            vp.video_context
                .VideoProcessorSetStreamFrameFormat(&vp.processor, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
            vp.video_context
                .VideoProcessorSetStreamAutoProcessingMode(&vp.processor, 0, false);
            vp.video_context
                .VideoProcessorSetStreamColorSpace(&vp.processor, 0, &input_cs);
            vp.video_context
                .VideoProcessorSetOutputColorSpace(&vp.processor, &output_cs);
            vp.video_context
                .VideoProcessorSetOutputBackgroundColor(&vp.processor, false, &bg_black);
            vp.video_context
                .VideoProcessorSetOutputTargetRect(&vp.processor, true, Some(&target_rect));
            vp.video_context
                .VideoProcessorSetStreamSourceRect(&vp.processor, 0, true, Some(&src_rect));
            vp.video_context
                .VideoProcessorSetStreamDestRect(&vp.processor, 0, true, Some(&dst_rect));

            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: ManuallyDrop::new(Some(input_view)),
                ..Default::default()
            };
            let blt_res = vp.video_context.VideoProcessorBlt(
                &vp.processor,
                &vp.nv12_vpov,
                0,
                std::slice::from_ref(&stream),
            );
            // SAFETY: `VideoProcessorBlt` borrows `pInputSurface` only for the call; drop it
            // explicitly on both success and error paths to avoid leaking a COM reference.
            ManuallyDrop::drop(&mut stream.pInputSurface);
            blt_res.map_err(|e| format!("VideoProcessorBlt: {e}"))?;

            self.context.CopyResource(&vp.nv12_staging, &vp.nv12_rt);

            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.context
                .Map(&vp.nv12_staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .map_err(|e| format!("Map(nv12_staging): {e}"))?;

            let result = copy_nv12_planes(&mapped, dst_w, dst_h, nv12_out);
            self.context.Unmap(&vp.nv12_staging, 0);
            result
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn cpu_fallback_convert_to_nv12(
        &mut self,
        src_tex: &ID3D11Texture2D,
        src_w: u32,
        src_h: u32,
        crop: Option<(u32, u32, u32, u32)>,
        dst_w: u32,
        dst_h: u32,
        nv12_out: &mut Vec<u8>,
    ) -> Result<(), String> {
        let needs_rebuild = !matches!(
            &self.bgra_staging,
            Some(s) if s.width == src_w && s.height == src_h
        );
        if needs_rebuild {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: src_w,
                Height: src_h,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                MiscFlags: 0,
            };
            let mut tex: Option<ID3D11Texture2D> = None;
            // SAFETY: Valid staging texture descriptor with CPU read access.
            unsafe {
                self.device
                    .CreateTexture2D(&desc, None, Some(&mut tex))
                    .map_err(|e| format!("CreateTexture2D(bgra_staging): {e}"))?;
            }
            let tex = tex.ok_or_else(|| "CreateTexture2D(bgra_staging) returned null".to_string())?;
            self.bgra_staging = Some(BgraStagingState {
                tex,
                width: src_w,
                height: src_h,
            });
        }

        let staging = self.bgra_staging.as_ref().expect("bgra staging initialized");
        // SAFETY: `staging.tex` matches `src_tex` format/dimensions and is mapped read-only until unmapped.
        unsafe {
            self.context.CopyResource(&staging.tex, src_tex);

            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.context
                .Map(&staging.tex, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .map_err(|e| format!("Map(bgra_staging): {e}"))?;

            let stride = mapped.RowPitch as usize;
            let byte_len = stride.saturating_mul(src_h as usize);
            if mapped.pData.is_null() {
                self.context.Unmap(&staging.tex, 0);
                return Err("Map(bgra_staging) returned null pData".into());
            }

            let src_slice = std::slice::from_raw_parts(mapped.pData.cast::<u8>(), byte_len);
            cpu_bgra_to_nv12_bt709(src_slice, stride, src_w, src_h, crop, dst_w, dst_h, nv12_out);
            self.context.Unmap(&staging.tex, 0);
        }
        Ok(())
    }
}

fn create_video_processor_state(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
) -> Result<VideoProcessorState, String> {
    let video_device: ID3D11VideoDevice = device
        .cast()
        .map_err(|e| format!("cast ID3D11VideoDevice: {e}"))?;
    let video_context: ID3D11VideoContext = context
        .cast()
        .map_err(|e| format!("cast ID3D11VideoContext: {e}"))?;

    let content_desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
        InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
        InputFrameRate: DXGI_RATIONAL {
            Numerator: 60,
            Denominator: 1,
        },
        InputWidth: src_w,
        InputHeight: src_h,
        OutputFrameRate: DXGI_RATIONAL {
            Numerator: 60,
            Denominator: 1,
        },
        OutputWidth: dst_w,
        OutputHeight: dst_h,
        Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
    };

    // SAFETY: All COM interfaces are valid and descriptors match progressive 60fps conversion.
    unsafe {
        let enumerator = video_device
            .CreateVideoProcessorEnumerator(&content_desc)
            .map_err(|e| format!("CreateVideoProcessorEnumerator: {e}"))?;
        let processor = video_device
            .CreateVideoProcessor(&enumerator, 0)
            .map_err(|e| format!("CreateVideoProcessor: {e}"))?;

        let rt_desc = D3D11_TEXTURE2D_DESC {
            Width: dst_w,
            Height: dst_h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut nv12_rt: Option<ID3D11Texture2D> = None;
        device
            .CreateTexture2D(&rt_desc, None, Some(&mut nv12_rt))
            .map_err(|e| format!("CreateTexture2D(nv12_rt): {e}"))?;
        let nv12_rt = nv12_rt.ok_or_else(|| "CreateTexture2D(nv12_rt) returned null".to_string())?;

        let vpov_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
            },
        };
        let mut nv12_vpov: Option<ID3D11VideoProcessorOutputView> = None;
        video_device
            .CreateVideoProcessorOutputView(&nv12_rt, &enumerator, &vpov_desc, Some(&mut nv12_vpov))
            .map_err(|e| format!("CreateVideoProcessorOutputView: {e}"))?;
        let nv12_vpov = nv12_vpov
            .ok_or_else(|| "CreateVideoProcessorOutputView returned null".to_string())?;

        let staging_desc = D3D11_TEXTURE2D_DESC {
            Width: dst_w,
            Height: dst_h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        let mut nv12_staging: Option<ID3D11Texture2D> = None;
        device
            .CreateTexture2D(&staging_desc, None, Some(&mut nv12_staging))
            .map_err(|e| format!("CreateTexture2D(nv12_staging): {e}"))?;
        let nv12_staging =
            nv12_staging.ok_or_else(|| "CreateTexture2D(nv12_staging) returned null".to_string())?;

        Ok(VideoProcessorState {
            video_device,
            video_context,
            enumerator,
            processor,
            nv12_rt,
            nv12_vpov,
            nv12_staging,
            src_w,
            src_h,
            dst_w,
            dst_h,
        })
    }
}

/// Copies a mapped NV12 staging texture into tightly packed Y + interleaved UV planes.
///
/// # Safety
/// Caller must guarantee `mapped` comes from an actively mapped `DXGI_FORMAT_NV12` texture
/// of size `dst_w × dst_h` with valid `RowPitch` and readable `pData`.
unsafe fn copy_nv12_planes(
    mapped: &D3D11_MAPPED_SUBRESOURCE,
    dst_w: u32,
    dst_h: u32,
    nv12_out: &mut Vec<u8>,
) -> Result<(), String> {
    if mapped.pData.is_null() {
        return Err("Map(nv12_staging) returned null pData".into());
    }
    let pitch = mapped.RowPitch as usize;
    let w = dst_w as usize;
    let h = dst_h as usize;
    if pitch < w {
        return Err(format!("invalid NV12 row pitch {pitch} < width {w}"));
    }

    let y_len = w * h;
    let uv_rows = h / 2;
    let total_len = y_len + w * uv_rows;
    nv12_out.resize(total_len, 0);

    // SAFETY: Caller guarantees `mapped.pData` covers at least `pitch * (h + uv_rows)` bytes.
    let base = mapped.pData.cast::<u8>();
    unsafe {
        for row in 0..h {
            let src = std::slice::from_raw_parts(base.add(row * pitch), w);
            nv12_out[row * w..(row + 1) * w].copy_from_slice(src);
        }
        let uv_base = base.add(h * pitch);
        for row in 0..uv_rows {
            let src = std::slice::from_raw_parts(uv_base.add(row * pitch), w);
            let dst_off = y_len + row * w;
            nv12_out[dst_off..dst_off + w].copy_from_slice(src);
        }
    }
    Ok(())
}

fn clamp_crop(src_w: u32, src_h: u32, crop: Option<(u32, u32, u32, u32)>) -> (u32, u32, u32, u32) {
    match crop {
        Some((cx, cy, cw, ch)) => {
            let x = cx.min(src_w.saturating_sub(1));
            let y = cy.min(src_h.saturating_sub(1));
            let w = cw.max(1).min(src_w - x);
            let h = ch.max(1).min(src_h - y);
            (x, y, w, h)
        }
        None => (0, 0, src_w, src_h),
    }
}

/// Computes an aspect-preserving destination rect `(x, y, w, h)` centered inside `dst_w × dst_h`.
///
/// Offsets and dimensions are aligned to even pixels when `dst >= 2` so NV12 4:2:0 chroma samples
/// line up cleanly with the image edges during letterboxing.
pub fn compute_aspect_fit_rect(
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
) -> (u32, u32, u32, u32) {
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        return (0, 0, 0, 0);
    }

    let lhs = src_w as u64 * dst_h as u64;
    let rhs = src_h as u64 * dst_w as u64;
    if lhs == rhs {
        return (0, 0, dst_w, dst_h);
    }

    let (raw_w, raw_h) = if lhs > rhs {
        // Source is wider: fit width, letterbox top/bottom.
        let h = ((src_h as u64 * dst_w as u64) as f64 / src_w as f64).round() as u32;
        (dst_w, h.clamp(1, dst_h))
    } else {
        // Source is taller: fit height, pillarbox left/right.
        let w = ((src_w as u64 * dst_h as u64) as f64 / src_h as f64).round() as u32;
        (w.clamp(1, dst_w), dst_h)
    };

    let align_even = |val: u32, limit: u32| -> u32 {
        if limit >= 2 {
            (val.max(2) & !1).min(limit & !1)
        } else {
            val.min(limit)
        }
    };

    let fit_w = align_even(raw_w, dst_w);
    let fit_h = align_even(raw_h, dst_h);
    let x = ((dst_w - fit_w) / 2) & !1;
    let y = ((dst_h - fit_h) / 2) & !1;
    (x, y, fit_w, fit_h)
}

#[inline]
fn rgb_to_y_bt709(r: i32, g: i32, b: i32) -> u8 {
    // BT.709 limited range (16..235), scaled by 1024.
    (((187 * r + 629 * g + 64 * b + 512) >> 10) + 16).clamp(16, 235) as u8
}

#[inline]
fn rgb_to_uv_bt709(r: i32, g: i32, b: i32) -> (u8, u8) {
    // BT.709 limited range (16..240), scaled by 1024; coefficients sum to 0 for neutral grays.
    let cb = (((-103 * r - 347 * g + 450 * b + 512) >> 10) + 128).clamp(16, 240) as u8;
    let cr = (((450 * r - 409 * g - 41 * b + 512) >> 10) + 128).clamp(16, 240) as u8;
    (cb, cr)
}

/// CPU fallback converting BGRA8 pixels to tightly packed BT.709 limited-range NV12.
///
/// Handles optional cropping, aspect-preserving nearest-neighbor scaling, and black letterboxing
/// (`Y = 16`, `U = V = 128`). Always writes `dw * dh * 3 / 2` bytes where `dw`/`dh` are floored even.
#[allow(clippy::too_many_arguments)]
pub fn cpu_bgra_to_nv12_bt709(
    bgra: &[u8],
    src_stride: usize,
    src_w: u32,
    src_h: u32,
    crop: Option<(u32, u32, u32, u32)>,
    dst_w: u32,
    dst_h: u32,
    nv12_out: &mut Vec<u8>,
) {
    let dw = (dst_w & !1) as usize;
    let dh = (dst_h & !1) as usize;
    let y_len = dw * dh;
    let uv_len = y_len / 2;
    nv12_out.resize(y_len + uv_len, 0);
    // Fill BT.709 studio black across letterbox margins.
    nv12_out[..y_len].fill(16);
    nv12_out[y_len..].fill(128);

    if src_w == 0 || src_h == 0 || dw == 0 || dh == 0 || src_stride < (src_w as usize) * 4 {
        return;
    }
    let min_needed = src_stride.saturating_mul((src_h - 1) as usize) + (src_w as usize) * 4;
    if bgra.len() < min_needed {
        return;
    }

    let (cx, cy, cw, ch) = clamp_crop(src_w, src_h, crop);
    let (ox, oy, fw, fh) = compute_aspect_fit_rect(cw, ch, dw as u32, dh as u32);
    if fw == 0 || fh == 0 {
        return;
    }

    let ox = ox as usize;
    let oy = oy as usize;
    let fw = fw as usize;
    let fh = fh as usize;
    let cx = cx as usize;
    let cy = cy as usize;
    let cw = cw as usize;
    let ch = ch as usize;

    let sample_rgb = |dx: usize, dy: usize| -> (i32, i32, i32) {
        let sx = cx + (dx * cw) / fw;
        let sy = cy + (dy * ch) / fh;
        let off = sy * src_stride + sx * 4;
        (bgra[off + 2] as i32, bgra[off + 1] as i32, bgra[off] as i32)
    };

    // Y plane.
    for dy in 0..fh {
        let dst_row = (oy + dy) * dw + ox;
        for dx in 0..fw {
            let (r, g, b) = sample_rgb(dx, dy);
            nv12_out[dst_row + dx] = rgb_to_y_bt709(r, g, b);
        }
    }

    // Interleaved UV plane (2x2 box average).
    let uv_start_row = oy / 2;
    let uv_rows = fh / 2;
    let uv_cols = fw / 2;
    let uv_start_col = ox;
    for uvy in 0..uv_rows {
        let dy0 = uvy * 2;
        let dy1 = (dy0 + 1).min(fh - 1);
        let dst_uv_row = y_len + (uv_start_row + uvy) * dw + uv_start_col;
        for uvx in 0..uv_cols {
            let dx0 = uvx * 2;
            let dx1 = (dx0 + 1).min(fw - 1);
            let p00 = sample_rgb(dx0, dy0);
            let p10 = sample_rgb(dx1, dy0);
            let p01 = sample_rgb(dx0, dy1);
            let p11 = sample_rgb(dx1, dy1);
            let r = (p00.0 + p10.0 + p01.0 + p11.0 + 2) >> 2;
            let g = (p00.1 + p10.1 + p01.1 + p11.1 + 2) >> 2;
            let b = (p00.2 + p10.2 + p01.2 + p11.2 + 2) >> 2;
            let (u, v) = rgb_to_uv_bt709(r, g, b);
            nv12_out[dst_uv_row + uvx * 2] = u;
            nv12_out[dst_uv_row + uvx * 2 + 1] = v;
        }
    }
}

/// Decodes a center-cropped square RGBA thumbnail (2×2 supersampled) directly from a BT.709
/// limited-range NV12 frame so the completion toast displays the real first video frame with
/// zero extra GPU readback or Media Foundation decode.
pub fn nv12_to_square_rgba_thumb(
    nv12: &[u8],
    src_w: u32,
    src_h: u32,
    target_size: u32,
) -> Option<crate::record::types::VideoThumb> {
    let w = src_w as usize;
    let h = src_h as usize;
    let t = target_size as usize;
    if w < 2 || h < 2 || t == 0 {
        return None;
    }
    let y_len = w.checked_mul(h)?;
    let total_len = y_len.checked_add(y_len / 2)?;
    if nv12.len() < total_len {
        return None;
    }

    let side = w.min(h);
    let x0 = (w - side) / 2;
    let y0 = (h - side) / 2;

    let sample_rgb = |sx: usize, sy: usize| -> (u32, u32, u32) {
        let y_val = nv12[sy * w + sx] as i32;
        let uv_off = y_len + (sy / 2) * w + (sx & !1);
        let u_val = nv12[uv_off] as i32;
        let v_val = nv12[uv_off + 1] as i32;

        // Inverse BT.709 limited-range matrix:
        // R = 1.164*(Y-16) + 1.793*(V-128)
        // G = 1.164*(Y-16) - 0.213*(U-128) - 0.533*(V-128)
        // B = 1.164*(Y-16) + 2.112*(U-128)
        let c = (y_val - 16).max(0);
        let d = u_val - 128;
        let e = v_val - 128;
        let r = ((298 * c + 459 * e + 128) >> 8).clamp(0, 255) as u32;
        let g = ((298 * c - 55 * d - 136 * e + 128) >> 8).clamp(0, 255) as u32;
        let b = ((298 * c + 541 * d + 128) >> 8).clamp(0, 255) as u32;
        (r, g, b)
    };

    let mut rgba = Vec::with_capacity(t * t * 4);
    for dy in 0..t {
        let sy0 = y0 + (dy * side) / t;
        let sy1 = (y0 + ((dy * 2 + 1) * side) / (t * 2)).min(h - 1);
        for dx in 0..t {
            let sx0 = x0 + (dx * side) / t;
            let sx1 = (x0 + ((dx * 2 + 1) * side) / (t * 2)).min(w - 1);
            let p00 = sample_rgb(sx0, sy0);
            let p10 = sample_rgb(sx1, sy0);
            let p01 = sample_rgb(sx0, sy1);
            let p11 = sample_rgb(sx1, sy1);
            let r = ((p00.0 + p10.0 + p01.0 + p11.0 + 2) >> 2) as u8;
            let g = ((p00.1 + p10.1 + p01.1 + p11.1 + 2) >> 2) as u8;
            let b = ((p00.2 + p10.2 + p01.2 + p11.2 + 2) >> 2) as u8;
            rgba.extend_from_slice(&[r, g, b, 255]);
        }
    }

    Some(crate::record::types::VideoThumb {
        width: target_size,
        height: target_size,
        rgba,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid_bgra(w: u32, h: u32, r: u8, g: u8, b: u8) -> Vec<u8> {
        let mut buf = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..(w * h) {
            buf.extend_from_slice(&[b, g, r, 255]);
        }
        buf
    }

    #[test]
    fn aspect_fit_exact_letterbox_and_pillarbox() {
        assert_eq!(compute_aspect_fit_rect(1920, 1080, 1280, 720), (0, 0, 1280, 720));
        assert_eq!(compute_aspect_fit_rect(1600, 900, 160, 120), (0, 14, 160, 90));
        assert_eq!(compute_aspect_fit_rect(900, 1600, 160, 120), (46, 0, 68, 120));
        assert_eq!(compute_aspect_fit_rect(0, 100, 160, 120), (0, 0, 0, 0));
    }

    #[test]
    fn cpu_bgra_to_nv12_primary_colors_and_extremes() {
        let mut out = Vec::new();
        let cases = [
            // (R, G, B, expected Y, expected U, expected V)
            (0, 0, 0, 16u8, 128u8, 128u8),
            (255, 255, 255, 235, 128, 128),
            (255, 0, 0, 63, 102, 240),
            (0, 255, 0, 173, 42, 26),
            (0, 0, 255, 32, 240, 118),
        ];

        for (r, g, b, ey, eu, ev) in cases {
            let bgra = solid_bgra(16, 16, r, g, b);
            cpu_bgra_to_nv12_bt709(&bgra, 16 * 4, 16, 16, None, 16, 16, &mut out);
            assert_eq!(out.len(), 16 * 16 * 3 / 2);
            let y = out[0];
            let u = out[16 * 16];
            let v = out[16 * 16 + 1];
            assert!(
                (y as i32 - ey as i32).abs() <= 2,
                "RGB({r},{g},{b}) Y={y}, expected {ey}"
            );
            assert!(
                (u as i32 - eu as i32).abs() <= 2,
                "RGB({r},{g},{b}) U={u}, expected {eu}"
            );
            assert!(
                (v as i32 - ev as i32).abs() <= 2,
                "RGB({r},{g},{b}) V={v}, expected {ev}"
            );
        }
    }

    #[test]
    fn cpu_bgra_to_nv12_respects_crop_and_letterbox() {
        let w = 16u32;
        let h = 16u32;
        // Left half red, right half blue.
        let mut bgra = solid_bgra(w, h, 255, 0, 0);
        for row in 0..h as usize {
            for col in (w / 2) as usize..w as usize {
                let off = (row * w as usize + col) * 4;
                bgra[off] = 255; // B
                bgra[off + 1] = 0; // G
                bgra[off + 2] = 0; // R
            }
        }

        // Crop only the right half (blue: 8x16) into a 16x16 destination -> pillarboxed left/right.
        let mut out = Vec::new();
        cpu_bgra_to_nv12_bt709(&bgra, (w * 4) as usize, w, h, Some((8, 0, 8, 16)), 16, 16, &mut out);
        assert_eq!(out.len(), 16 * 16 * 3 / 2);

        // Left & right pillarbox borders should be black (Y=16, U=128, V=128).
        assert_eq!(out[0], 16);
        assert_eq!(out[15], 16);
        assert_eq!(out[16 * 16], 128);
        assert_eq!(out[16 * 16 + 1], 128);

        // Center should be blue.
        let center_y = out[8 * 16 + 8];
        let center_u = out[16 * 16 + 4 * 16 + 8];
        let center_v = out[16 * 16 + 4 * 16 + 9];
        assert!((center_y as i32 - 32).abs() <= 2);
        assert!((center_u as i32 - 240).abs() <= 2);
        assert!((center_v as i32 - 118).abs() <= 2);
    }

    #[test]
    fn nv12_to_square_rgba_thumb_roundtrips_bt709_colors() {
        let mut nv12 = Vec::new();
        for (r, g, b) in [
            (240u8, 30u8, 30u8),
            (30, 220, 40),
            (30, 60, 240),
            (245, 245, 245),
        ] {
            let bgra = solid_bgra(160, 90, r, g, b);
            cpu_bgra_to_nv12_bt709(&bgra, 160 * 4, 160, 90, None, 160, 90, &mut nv12);
            let thumb = nv12_to_square_rgba_thumb(&nv12, 160, 90, 80).expect("thumb");
            assert_eq!((thumb.width, thumb.height), (80, 80));
            assert_eq!(thumb.rgba.len(), 80 * 80 * 4);
            let center = (40 * 80 + 40) * 4;
            let (tr, tg, tb, ta) = (
                thumb.rgba[center],
                thumb.rgba[center + 1],
                thumb.rgba[center + 2],
                thumb.rgba[center + 3],
            );
            assert_eq!(ta, 255);
            assert!((tr as i32 - r as i32).abs() <= 14, "r: {tr} vs {r}");
            assert!((tg as i32 - g as i32).abs() <= 14, "g: {tg} vs {g}");
            assert!((tb as i32 - b as i32).abs() <= 14, "b: {tb} vs {b}");
        }
    }
}
