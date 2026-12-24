use crate::record::types::RecordTarget;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use windows::core::{factory, IInspectable, Interface, Ref};
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{
    Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D, D3D11_BIND_SHADER_RESOURCE, D3D11_BOX,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;

/// Returns `true` when Windows Graphics Capture (WGC) is supported on this OS build.
pub fn is_wgc_supported() -> bool {
    GraphicsCaptureSession::IsSupported().unwrap_or(false)
}

struct SharedFrameState {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    latest_texture: Option<ID3D11Texture2D>,
    latest_size: (u32, u32),
    latest_format: Option<DXGI_FORMAT>,
    frame_generation: u64,
    pool_size: (u32, u32),
    pending_pool_size: Option<(u32, u32)>,
}

/// Free-threaded Windows Graphics Capture session delivering the latest D3D11 texture
/// (`B8G8R8A8` for SDR or `R16G16B16A16Float` scRGB for HDR capture).
pub struct WgcCapturer {
    winrt_device: IDirect3DDevice,
    pixel_format: DirectXPixelFormat,
    item: GraphicsCaptureItem,
    frame_pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    shared: Arc<Mutex<SharedFrameState>>,
    closed: Arc<AtomicBool>,
    frame_arrived_token: Option<i64>,
    closed_token: Option<i64>,
    stopped: bool,
}

impl WgcCapturer {
    pub fn start(
        device: &ID3D11Device,
        target: &RecordTarget,
        capture_cursor: bool,
        use_hdr_fp16: bool,
    ) -> Result<Self, String> {
        if !is_wgc_supported() {
            return Err("Windows Graphics Capture is not supported on this system".into());
        }

        // SAFETY: `device` is a valid caller-owned D3D11 device; retrieves its immediate context.
        let context = unsafe { device.GetImmediateContext() }
            .map_err(|e| format!("GetImmediateContext: {e}"))?;

        let dxgi_device: IDXGIDevice = device
            .cast()
            .map_err(|e| format!("cast IDXGIDevice: {e}"))?;
        // SAFETY: `dxgi_device` is a valid DXGI device owned by the caller's D3D11 device.
        let winrt_inspectable = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi_device) }
            .map_err(|e| format!("CreateDirect3D11DeviceFromDXGIDevice: {e}"))?;
        let winrt_device: IDirect3DDevice = winrt_inspectable
            .cast()
            .map_err(|e| format!("cast IDirect3DDevice: {e}"))?;

        let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
            .map_err(|e| format!("IGraphicsCaptureItemInterop factory: {e}"))?;

        let item: GraphicsCaptureItem = match target {
            RecordTarget::Area { hmonitor, .. } | RecordTarget::Display { hmonitor, .. } => {
                // SAFETY: `hmonitor` originates from `EnumDisplayMonitors` and is passed to WinRT interop.
                unsafe { interop.CreateForMonitor(HMONITOR(*hmonitor as *mut std::ffi::c_void)) }
                    .map_err(|e| format!("CreateForMonitor: {e}"))?
            }
            RecordTarget::Window { hwnd, .. } => {
                // SAFETY: `hwnd` originates from window enumeration; invalid windows return an Err HRESULT.
                unsafe { interop.CreateForWindow(HWND(*hwnd as *mut std::ffi::c_void)) }
                    .map_err(|e| format!("CreateForWindow: {e}"))?
            }
        };

        let initial_size = item
            .Size()
            .map_err(|e| format!("GraphicsCaptureItem::Size: {e}"))?;
        if initial_size.Width <= 0 || initial_size.Height <= 0 {
            return Err(format!(
                "capture item has invalid size ({}x{})",
                initial_size.Width, initial_size.Height
            ));
        }

        let pixel_format = if use_hdr_fp16 {
            DirectXPixelFormat::R16G16B16A16Float
        } else {
            DirectXPixelFormat::B8G8R8A8UIntNormalized
        };

        let frame_pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &winrt_device,
            pixel_format,
            2,
            initial_size,
        )
        .map_err(|e| format!("CreateFreeThreaded({pixel_format:?}): {e}"))?;

        let shared = Arc::new(Mutex::new(SharedFrameState {
            device: device.clone(),
            context,
            latest_texture: None,
            latest_size: (initial_size.Width as u32, initial_size.Height as u32),
            latest_format: None,
            frame_generation: 0,
            pool_size: (initial_size.Width as u32, initial_size.Height as u32),
            pending_pool_size: None,
        }));
        let closed = Arc::new(AtomicBool::new(false));

        let shared_cb = Arc::clone(&shared);
        let closed_cb = Arc::clone(&closed);
        let frame_handler = TypedEventHandler::<Direct3D11CaptureFramePool, IInspectable>::new(
            move |sender: Ref<Direct3D11CaptureFramePool>, _| {
                if closed_cb.load(Ordering::Acquire) {
                    return Ok(());
                }
                let Some(pool) = sender.as_ref() else {
                    return Ok(());
                };
                let Ok(frame) = pool.TryGetNextFrame() else {
                    return Ok(());
                };

                // Always close the frame promptly so free-threaded pool buffers never stall.
                handle_arrived_frame(&shared_cb, &frame);
                let _ = frame.Close();
                Ok(())
            },
        );

        let frame_arrived_token = frame_pool
            .FrameArrived(&frame_handler)
            .map_err(|e| format!("FrameArrived: {e}"))?;

        let closed_flag = Arc::clone(&closed);
        let closed_handler = TypedEventHandler::<GraphicsCaptureItem, IInspectable>::new(
            move |_, _| {
                closed_flag.store(true, Ordering::Release);
                Ok(())
            },
        );
        let closed_token = item
            .Closed(&closed_handler)
            .map_err(|e| format!("Closed: {e}"))?;

        let session = frame_pool
            .CreateCaptureSession(&item)
            .map_err(|e| format!("CreateCaptureSession: {e}"))?;

        if let Err(err) = session.SetIsCursorCaptureEnabled(capture_cursor) {
            log::warn!("SetIsCursorCaptureEnabled({capture_cursor}) failed: {err}");
        }
        // Ignore on Windows 10 builds where border suppression is unavailable.
        let _ = session.SetIsBorderRequired(false);

        if let Err(err) = session.StartCapture() {
            let _ = frame_pool.RemoveFrameArrived(frame_arrived_token);
            let _ = item.RemoveClosed(closed_token);
            let _ = session.Close();
            let _ = frame_pool.Close();
            return Err(format!("StartCapture: {err}"));
        }

        Ok(Self {
            winrt_device,
            pixel_format,
            item,
            frame_pool,
            session,
            shared,
            closed,
            frame_arrived_token: Some(frame_arrived_token),
            closed_token: Some(closed_token),
            stopped: false,
        })
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    pub fn is_hdr_fp16(&self) -> bool {
        self.pixel_format == DirectXPixelFormat::R16G16B16A16Float
    }

    /// Dynamically switches the WGC frame pool between `B8G8R8A8UIntNormalized` and
    /// `R16G16B16A16Float` (e.g. if HDR is toggled or an HDR monitor is connected mid-recording),
    /// invalidating the cached texture so stale frames from the old format are never reused.
    pub fn set_hdr_fp16(&mut self, use_hdr_fp16: bool) -> Result<bool, String> {
        let next_format = if use_hdr_fp16 {
            DirectXPixelFormat::R16G16B16A16Float
        } else {
            DirectXPixelFormat::B8G8R8A8UIntNormalized
        };
        if self.pixel_format == next_format || self.stopped || self.is_closed() {
            return Ok(false);
        }

        let (pool_w, pool_h) = {
            let state = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            state.pending_pool_size.unwrap_or(state.pool_size)
        };
        let new_size = SizeInt32 {
            Width: pool_w.max(1) as i32,
            Height: pool_h.max(1) as i32,
        };
        self.frame_pool
            .Recreate(&self.winrt_device, next_format, 2, new_size)
            .map_err(|e| format!("Recreate({next_format:?}): {e}"))?;

        self.pixel_format = next_format;
        let mut state = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        state.latest_texture = None;
        state.latest_format = None;
        state.pool_size = (pool_w.max(1), pool_h.max(1));
        state.pending_pool_size = None;
        Ok(true)
    }

    /// Recreates the WGC frame pool if a window resize occurred, and returns a clone of the
    /// most recently captured D3D11 texture along with its `(width, height, generation)`.
    pub fn poll_latest_frame(&mut self) -> Option<(ID3D11Texture2D, u32, u32, u64)> {
        let (recreate_size, latest) = {
            let mut state = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            let recreate = if !self.stopped && !self.is_closed() {
                state.pending_pool_size.take()
            } else {
                state.pending_pool_size = None;
                None
            };
            let tex = state.latest_texture.as_ref().map(|t| {
                (
                    t.clone(),
                    state.latest_size.0,
                    state.latest_size.1,
                    state.frame_generation,
                )
            });
            (recreate, tex)
        };

        if let Some((w, h)) = recreate_size {
            let new_size = SizeInt32 {
                Width: w as i32,
                Height: h as i32,
            };
            match self.frame_pool.Recreate(
                &self.winrt_device,
                self.pixel_format,
                2,
                new_size,
            ) {
                Ok(()) => {
                    let mut state = self.shared.lock().unwrap_or_else(|e| e.into_inner());
                    state.pool_size = (w, h);
                }
                Err(err) => {
                    log::warn!("Direct3D11CaptureFramePool::Recreate({w}x{h}) failed: {err}");
                }
            }
        }

        latest
    }

    /// Idempotently removes event handlers, closes the capture session and frame pool, and
    /// releases the cached GPU texture.
    pub fn stop(&mut self) {
        if self.stopped {
            return;
        }
        self.stopped = true;
        self.closed.store(true, Ordering::Release);

        if let Some(token) = self.frame_arrived_token.take() {
            let _ = self.frame_pool.RemoveFrameArrived(token);
        }
        if let Some(token) = self.closed_token.take() {
            let _ = self.item.RemoveClosed(token);
        }

        let _ = self.session.Close();
        let _ = self.frame_pool.Close();

        let mut state = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        state.latest_texture = None;
    }
}

impl Drop for WgcCapturer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn handle_arrived_frame(
    shared: &Mutex<SharedFrameState>,
    frame: &windows::Graphics::Capture::Direct3D11CaptureFrame,
) {
    let Ok(content_size) = frame.ContentSize() else {
        return;
    };
    if content_size.Width <= 0 || content_size.Height <= 0 {
        return;
    }

    let Ok(surface) = frame.Surface() else {
        return;
    };
    let Ok(access) = surface.cast::<IDirect3DDxgiInterfaceAccess>() else {
        return;
    };
    // SAFETY: `surface` comes directly from `Direct3D11CaptureFrame`, backed by an `ID3D11Texture2D`.
    let Ok(src_tex) = (unsafe { access.GetInterface::<ID3D11Texture2D>() }) else {
        return;
    };

    let mut src_desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: `src_desc` is a valid stack-allocated descriptor out-parameter.
    unsafe { src_tex.GetDesc(&mut src_desc) };

    let copy_w = (content_size.Width as u32).min(src_desc.Width);
    let copy_h = (content_size.Height as u32).min(src_desc.Height);
    if copy_w == 0 || copy_h == 0 {
        return;
    }

    let mut state = shared.lock().unwrap_or_else(|e| e.into_inner());

    let needs_new_tex = state.latest_texture.is_none()
        || state.latest_size != (copy_w, copy_h)
        || state.latest_format != Some(src_desc.Format);
    if needs_new_tex {
        let tex_desc = D3D11_TEXTURE2D_DESC {
            Width: copy_w,
            Height: copy_h,
            MipLevels: 1,
            ArraySize: 1,
            Format: src_desc.Format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            // FP16 frames are sampled by the HLSL tonemap shader (requires SRV bind); BGRA8
            // frames feed directly into `CreateVideoProcessorInputView` which rejects SRV-only
            // textures on some GPU drivers and accepts `BindFlags = 0`.
            BindFlags: if src_desc.Format == DXGI_FORMAT_R16G16B16A16_FLOAT {
                D3D11_BIND_SHADER_RESOURCE.0 as u32
            } else {
                0
            },
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut new_tex: Option<ID3D11Texture2D> = None;
        // SAFETY: Valid default-usage texture descriptor matching the source format and clamped content size.
        let res = unsafe {
            state
                .device
                .CreateTexture2D(&tex_desc, None, Some(&mut new_tex))
        };
        if res.is_err() || new_tex.is_none() {
            return;
        }
        state.latest_texture = new_tex;
        state.latest_size = (copy_w, copy_h);
        state.latest_format = Some(src_desc.Format);
    }

    let content_dims = (content_size.Width as u32, content_size.Height as u32);
    if content_dims != state.pool_size {
        state.pending_pool_size = Some(content_dims);
    }

    if let Some(dst_tex) = state.latest_texture.as_ref() {
        // SAFETY: D3D11 device/context has multithread protection enabled; `dst_tex` has exact
        // dimensions `(copy_w, copy_h)` guaranteed <= `(src_desc.Width, src_desc.Height)`.
        unsafe {
            if copy_w == src_desc.Width && copy_h == src_desc.Height {
                state.context.CopyResource(dst_tex, &src_tex);
            } else {
                let src_box = D3D11_BOX {
                    left: 0,
                    top: 0,
                    front: 0,
                    right: copy_w,
                    bottom: copy_h,
                    back: 1,
                };
                state.context.CopySubresourceRegion(
                    dst_tex,
                    0,
                    0,
                    0,
                    0,
                    &src_tex,
                    0,
                    Some(&src_box),
                );
            }
        }
        state.frame_generation = state.frame_generation.wrapping_add(1);
    }
}
