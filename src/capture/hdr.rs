use super::ScreenRect;
use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{
    Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
    DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL, DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
    DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_DEVICE_INFO_TYPE,
    DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO,
    DISPLAYCONFIG_SDR_WHITE_LEVEL, DISPLAYCONFIG_SOURCE_DEVICE_NAME, DisplayConfigGetDeviceInfo,
    GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
};
use windows::Win32::Foundation::{
    ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, HMODULE, HWND, LPARAM, RECT,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_11_0,
    D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE,
    D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext,
    ID3D11Multithread, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020, DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIDevice, IDXGIFactory1, IDXGIOutput6,
};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFOEXW,
    MonitorFromPoint, MonitorFromWindow,
};
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::core::{BOOL, IInspectable, Interface, Ref, factory};

const DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO_2: i32 = 15;
const DISPLAYCONFIG_ADVANCED_COLOR_MODE_HDR: i32 = 2;

const MIN_SDR_WHITE_SCALE: f32 = 1.0;
const MAX_SDR_WHITE_SCALE: f32 = 12.5;
const SCREENSHOT_HDR_PEAK_THRESHOLD: f32 = 1.02;
const SCREENSHOT_HDR_KNEE: f32 = 0.80;
const VIDEO_HDR_KNEE: f32 = 0.85;
const WGC_SCREENSHOT_TIMEOUT: Duration = Duration::from_millis(1200);
/// Covers a first capture and the retry, each waiting out `WGC_SCREENSHOT_TIMEOUT`.
const SNAPSHOT_REPLY_TIMEOUT: Duration = Duration::from_secs(5);
/// Below this many pixels, threads cost more than they save.
const PARALLEL_PIXEL_THRESHOLD: usize = 256 * 1024;

/// Windows 11 24H2+ `DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO_2` layout (not yet in `windows 0.62`).
#[repr(C)]
struct DisplayConfigGetAdvancedColorInfo2 {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    value: u32,
    color_encoding: i32,
    bits_per_color_channel: u32,
    active_color_mode: i32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MonitorColorInfo {
    pub hmonitor: isize,
    pub rect: ScreenRect,
    pub device_name: String,
    pub is_hdr: bool,
    /// Linear scRGB multiplier of 80-nit reference white (`SDRWhiteLevel / 1000.0`).
    /// Always `1.0` for SDR displays; clamped to `[1.0, 12.5]` for HDR displays.
    pub sdr_white_scale: f32,
}

/// Parameters controlling linear scRGB FP16 -> sRGB SDR tone mapping.
///
/// After dividing linear scRGB by `sdr_white_scale`:
/// - Values in `[0.0, knee]` map 1:1 (bit-exact SDR midtones & shadows).
/// - Values above `knee` smoothly compress into `[knee, 1.0]` using a C1-continuous MaxRGB
///   rational shoulder so HDR highlights retain detail instead of clipping to flat white.
/// - When `peak_limit <= 0.0`, the shoulder asymptotically approaches `1.0` as input -> +inf
///   (used for live video to avoid frame-to-frame exposure pumping).
/// - When `peak_limit > 1.0`, the shoulder maps `peak_limit` directly to `1.0` (used for
///   still screenshots containing true HDR highlights).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HdrTonemapParams {
    pub sdr_white_scale: f32,
    pub knee: f32,
    pub peak_limit: f32,
}

impl HdrTonemapParams {
    /// Exact 1:1 SDR normalization (`[0.0, 1.0]` untouched, hard-clamped at `1.0`).
    pub fn exact_sdr(sdr_white_scale: f32) -> Self {
        Self {
            sdr_white_scale: sanitize_sdr_white_scale(sdr_white_scale),
            knee: 1.0,
            peak_limit: 0.0,
        }
    }

    /// Video-recording parameters: exact 1:1 on SDR displays, and fixed exposure-locked shoulder
    /// (`knee = 0.85`, unbounded peak) on HDR displays so HDR highlights never blow out or flicker.
    pub fn for_video(info: &MonitorColorInfo) -> Self {
        if info.is_hdr {
            Self {
                sdr_white_scale: sanitize_sdr_white_scale(info.sdr_white_scale),
                knee: VIDEO_HDR_KNEE,
                peak_limit: 0.0,
            }
        } else {
            Self::exact_sdr(1.0)
        }
    }

    /// Still-screenshot parameters tuned to the measured spatially coherent normalized peak:
    /// pure SDR frames stay 100% bit-exact (`knee = 1.0`, `#FFFFFF == 255`), while frames with
    /// coherent HDR highlights use an asymptotic C1 shoulder (`knee = 0.80`, unbounded peak) so
    /// bright speculars never clip or flatten regardless of how high they spike.
    pub fn for_screenshot_peak(sdr_white_scale: f32, normalized_peak: f32) -> Self {
        let scale = sanitize_sdr_white_scale(sdr_white_scale);
        if !normalized_peak.is_finite() || normalized_peak <= SCREENSHOT_HDR_PEAK_THRESHOLD {
            Self::exact_sdr(scale)
        } else {
            Self {
                sdr_white_scale: scale,
                knee: SCREENSHOT_HDR_KNEE,
                peak_limit: 0.0,
            }
        }
    }
}

/// Converts Windows `DISPLAYCONFIG_SDR_WHITE_LEVEL.SDRWhiteLevel` (1000 = 80 nits = 1.0x)
/// to a safe linear scRGB scale factor in `[1.0, 12.5]`.
pub fn sdr_white_scale_from_raw(raw_level: u32) -> f32 {
    if raw_level == 0 {
        return 1.0;
    }
    (raw_level as f32 / 1000.0).clamp(MIN_SDR_WHITE_SCALE, MAX_SDR_WHITE_SCALE)
}

fn sanitize_sdr_white_scale(scale: f32) -> f32 {
    if scale.is_finite() {
        scale.clamp(MIN_SDR_WHITE_SCALE, MAX_SDR_WHITE_SCALE)
    } else {
        1.0
    }
}

/// IEEE 754 binary16 (FP16) bit pattern -> `f32`.
#[inline]
pub fn f16_to_f32(bits: u16) -> f32 {
    let sign = u32::from((bits >> 15) & 1);
    let exp = u32::from((bits >> 10) & 0x1F);
    let mant = u32::from(bits & 0x3FF);
    let f_bits = if exp == 0 {
        if mant == 0 {
            sign << 31
        } else {
            let mut m = mant;
            let mut e = 127u32 - 14;
            while (m & 0x400) == 0 {
                m <<= 1;
                e -= 1;
            }
            m &= 0x3FF;
            (sign << 31) | (e << 23) | (m << 13)
        }
    } else if exp == 31 {
        (sign << 31) | (0xFF << 23) | (mant << 13)
    } else {
        (sign << 31) | ((exp + 112) << 23) | (mant << 13)
    };
    f32::from_bits(f_bits)
}

#[cfg(test)]
pub(crate) fn f32_to_f16(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xFF) as i32;
    let mant = bits & 0x007F_FFFF;
    if exp == 0xFF {
        return sign | 0x7C00 | if mant != 0 { 0x0200 } else { 0 };
    }
    let half_exp = exp - 127 + 15;
    if half_exp >= 31 {
        return sign | 0x7C00;
    }
    if half_exp <= 0 {
        if half_exp < -10 {
            return sign;
        }
        let m = (mant | 0x0080_0000) >> (1 - half_exp + 13);
        return sign | (m as u16);
    }
    sign | ((half_exp as u16) << 10) | ((mant >> 13) as u16)
}

#[inline]
pub fn linear_to_srgb(v: f32) -> f32 {
    if !v.is_finite() || v <= 0.0 {
        return 0.0;
    }
    if v >= 1.0 {
        return 1.0;
    }
    if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

const SRGB_LUT_SIZE: usize = 4096;

fn srgb_lut() -> &'static [u8; SRGB_LUT_SIZE + 1] {
    static LUT: OnceLock<Box<[u8; SRGB_LUT_SIZE + 1]>> = OnceLock::new();
    LUT.get_or_init(|| {
        let mut table = Box::new([0u8; SRGB_LUT_SIZE + 1]);
        for (i, slot) in table.iter_mut().enumerate() {
            let lin = i as f32 / SRGB_LUT_SIZE as f32;
            *slot = (linear_to_srgb(lin) * 255.0 + 0.5) as u8;
        }
        table
    })
}

#[inline]
pub fn linear_to_srgb_u8(v: f32) -> u8 {
    if !v.is_finite() || v <= 0.0 {
        return 0;
    }
    if v >= 1.0 {
        return 255;
    }
    // Near black, use exact linear segment so dark tones keep full precision.
    if v <= 0.003_130_8 {
        return (v * (12.92 * 255.0) + 0.5) as u8;
    }
    let idx = (v * SRGB_LUT_SIZE as f32 + 0.5) as usize;
    srgb_lut()[idx.min(SRGB_LUT_SIZE)]
}

#[inline]
fn sanitize_linear_channel(v: f32) -> f32 {
    if v.is_finite() && v > 0.0 { v } else { 0.0 }
}

/// Applies SDR white-level normalization + optional C1 MaxRGB highlight shoulder tone mapping
/// and returns linear SDR `[r, g, b]` in `[0.0, 1.0]`.
#[inline]
pub fn tonemap_scrgb_to_linear_sdr(rgb: [f32; 3], params: HdrTonemapParams) -> [f32; 3] {
    let inv_scale = 1.0 / sanitize_sdr_white_scale(params.sdr_white_scale);
    let mut r = sanitize_linear_channel(rgb[0]) * inv_scale;
    let mut g = sanitize_linear_channel(rgb[1]) * inv_scale;
    let mut b = sanitize_linear_channel(rgb[2]) * inv_scale;

    let knee = params.knee.clamp(0.0, 1.0);
    let peak = r.max(g).max(b);
    if knee < 1.0 && peak > knee {
        let h = 1.0 - knee;
        let mapped = if params.peak_limit > 1.0 {
            let range = (params.peak_limit - knee).max(h + 1e-4);
            let x = (peak - knee).min(range);
            let hr = h * range;
            knee + (hr * x) / (hr + (range - h) * x)
        } else {
            let x = peak - knee;
            knee + (h * x) / (x + h)
        };
        let ratio = mapped / peak;
        r *= ratio;
        g *= ratio;
        b *= ratio;
    }

    [r.min(1.0), g.min(1.0), b.min(1.0)]
}

/// Converts one linear scRGB RGB triple into sRGB `[b, g, r, 255]` BGRA bytes.
#[inline]
pub fn scrgb_to_bgra8(rgb: [f32; 3], params: HdrTonemapParams) -> [u8; 4] {
    let [r, g, b] = tonemap_scrgb_to_linear_sdr(rgb, params);
    [
        linear_to_srgb_u8(b),
        linear_to_srgb_u8(g),
        linear_to_srgb_u8(r),
        255,
    ]
}

/// Converts a single row of packed `R16G16B16A16_FLOAT` pixels (`width * 4` `u16`s) into
/// `B8G8R8A8_UNORM` bytes (`width * 4` `u8`s).
pub fn convert_fp16_row_to_bgra8(src_u16: &[u16], dst_bgra: &mut [u8], params: HdrTonemapParams) {
    let pixel_count = (src_u16.len() / 4).min(dst_bgra.len() / 4);
    for i in 0..pixel_count {
        let s = i * 4;
        let rgb = [
            f16_to_f32(src_u16[s]),
            f16_to_f32(src_u16[s + 1]),
            f16_to_f32(src_u16[s + 2]),
        ];
        let bgra = scrgb_to_bgra8(rgb, params);
        dst_bgra[s..s + 4].copy_from_slice(&bgra);
    }
}

fn wide_str_to_string(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

#[derive(Debug, Clone)]
struct EnumeratedMonitor {
    hmonitor: isize,
    rect: ScreenRect,
    device_name: String,
}

fn enumerate_monitors_with_names() -> Vec<EnumeratedMonitor> {
    unsafe extern "system" fn enum_proc(
        monitor: HMONITOR,
        _dc: HDC,
        _rect: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        // SAFETY: `data` points to a stack-owned `Vec<EnumeratedMonitor>` live for `EnumDisplayMonitors`.
        let out = unsafe { &mut *(data.0 as *mut Vec<EnumeratedMonitor>) };
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: `MONITORINFOEXW` starts with `MONITORINFO` and `cbSize` is initialized.
        if unsafe { GetMonitorInfoW(monitor, (&raw mut info).cast()).as_bool() } {
            let r = info.monitorInfo.rcMonitor;
            let w = r.right - r.left;
            let h = r.bottom - r.top;
            if w > 0 && h > 0 {
                out.push(EnumeratedMonitor {
                    hmonitor: monitor.0 as isize,
                    rect: ScreenRect {
                        x: r.left,
                        y: r.top,
                        width: w,
                        height: h,
                    },
                    device_name: wide_str_to_string(&info.szDevice),
                });
            }
        }
        BOOL(1)
    }

    let mut out = Vec::new();
    // SAFETY: Standard read-only Win32 monitor enumeration.
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(enum_proc),
            LPARAM((&raw mut out) as isize),
        );
    }
    out
}

#[derive(Default)]
struct DxgiHdrLookup {
    by_hmonitor: HashMap<isize, bool>,
    by_device_name: HashMap<String, bool>,
}

impl DxgiHdrLookup {
    fn query() -> Self {
        let mut lookup = Self::default();
        // SAFETY: Read-only DXGI adapter/output enumeration querying `DXGI_OUTPUT_DESC1`.
        unsafe {
            let Ok(factory1) = CreateDXGIFactory1::<IDXGIFactory1>() else {
                return lookup;
            };
            let mut adapter_idx = 0;
            while let Ok(adapter) = factory1.EnumAdapters1(adapter_idx) {
                let mut output_idx = 0;
                while let Ok(output) = adapter.EnumOutputs(output_idx) {
                    if let Ok(out6) = output.cast::<IDXGIOutput6>()
                        && let Ok(desc1) = out6.GetDesc1()
                    {
                        let is_hdr_pq =
                            desc1.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020;
                        let hmon = desc1.Monitor.0 as isize;
                        if hmon != 0 {
                            lookup.by_hmonitor.entry(hmon).or_insert(is_hdr_pq);
                        }
                        let name = wide_str_to_string(&desc1.DeviceName);
                        if !name.is_empty() {
                            lookup.by_device_name.entry(name).or_insert(is_hdr_pq);
                        }
                    }
                    output_idx += 1;
                }
                adapter_idx += 1;
            }
        }
        lookup
    }

    fn is_hdr(&self, hmonitor: isize, device_name: &str) -> Option<bool> {
        self.by_hmonitor
            .get(&hmonitor)
            .copied()
            .or_else(|| self.by_device_name.get(device_name).copied())
    }
}

/// Resolves legacy (pre-Win11-24H2) advanced color flags into HDR vs SDR/ACM without blindly
/// classifying Auto Color Management (WCG) displays as HDR when DXGI cannot confirm PQ output.
fn resolve_legacy_hdr_state(
    advanced_color_enabled: bool,
    wide_color_enforced: bool,
    dxgi_hdr: Option<bool>,
    sdr_white_raw: Option<u32>,
) -> bool {
    if !advanced_color_enabled {
        return false;
    }
    if let Some(confirmed) = dxgi_hdr {
        return confirmed;
    }
    if wide_color_enforced {
        return false;
    }
    // Windows only raises SDRWhiteLevel above 1000 (80 nits) when HDR is active.
    sdr_white_raw.is_some_and(|raw| raw > 1000)
}

/// Inserts a source path's `(is_hdr, sdr_white_scale)` preserving `QueryDisplayConfig`'s
/// path-priority order so lower-priority cloned targets never overwrite the primary target.
fn record_priority_device_color(
    by_device: &mut HashMap<String, (bool, f32)>,
    device_name: String,
    is_hdr: bool,
    sdr_white_scale: f32,
) {
    by_device
        .entry(device_name)
        .or_insert((is_hdr, sdr_white_scale));
}

fn query_active_display_paths() -> Vec<DISPLAYCONFIG_PATH_INFO> {
    for _ in 0..3 {
        let mut num_paths = 0u32;
        let mut num_modes = 0u32;
        // SAFETY: Standard DisplayConfig buffer size query.
        let size_err = unsafe {
            GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut num_paths, &mut num_modes)
        };
        if size_err != ERROR_SUCCESS || num_paths == 0 {
            return Vec::new();
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); num_paths as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); num_modes as usize];
        // SAFETY: `paths` and `modes` match the capacities passed in `num_paths`/`num_modes`.
        let query_err = unsafe {
            QueryDisplayConfig(
                QDC_ONLY_ACTIVE_PATHS,
                &mut num_paths,
                paths.as_mut_ptr(),
                &mut num_modes,
                modes.as_mut_ptr(),
                None,
            )
        };
        if query_err == ERROR_SUCCESS {
            paths.truncate(num_paths as usize);
            return paths;
        }
        if query_err != ERROR_INSUFFICIENT_BUFFER {
            return Vec::new();
        }
    }
    Vec::new()
}

fn query_sdr_white_level_raw(path: &DISPLAYCONFIG_PATH_INFO) -> Option<u32> {
    let mut wl = DISPLAYCONFIG_SDR_WHITE_LEVEL {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
            size: std::mem::size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>() as u32,
            adapterId: path.targetInfo.adapterId,
            id: path.targetInfo.id,
        },
        SDRWhiteLevel: 0,
    };
    // SAFETY: Pointer is derived from the full `DISPLAYCONFIG_SDR_WHITE_LEVEL` packet whose
    // first field is `header` (`#[repr(C)]`), preserving write provenance across the whole struct.
    if unsafe { DisplayConfigGetDeviceInfo((&raw mut wl).cast()) } == 0 {
        Some(wl.SDRWhiteLevel)
    } else {
        None
    }
}

fn query_display_color_by_device_name(
    device_to_hmon: &HashMap<String, isize>,
) -> HashMap<String, (bool, f32)> {
    let mut by_device = HashMap::new();
    let paths = query_active_display_paths();
    if paths.is_empty() {
        return by_device;
    }

    let mut dxgi_hdr_cache: Option<DxgiHdrLookup> = None;

    // `QueryDisplayConfig` returns active paths in priority order; keep the highest-priority
    // target for any cloned GDI source name instead of letting later targets overwrite it.
    for path in &paths {
        let mut src_name = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                size: std::mem::size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                adapterId: path.sourceInfo.adapterId,
                id: path.sourceInfo.id,
            },
            ..Default::default()
        };
        // SAFETY: Pointer is derived from the full packet so Windows can write `viewGdiDeviceName`.
        if unsafe { DisplayConfigGetDeviceInfo((&raw mut src_name).cast()) } != 0 {
            continue;
        }
        let device_name = wide_str_to_string(&src_name.viewGdiDeviceName);
        if device_name.is_empty() || by_device.contains_key(&device_name) {
            continue;
        }
        let hmon = device_to_hmon.get(&device_name).copied().unwrap_or(0);

        // Prefer Windows 11 24H2+ `GET_ADVANCED_COLOR_INFO_2` so Auto Color Management (WCG)
        // on SDR monitors is cleanly distinguished from true HDR.
        let mut ac2 = DisplayConfigGetAdvancedColorInfo2 {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_TYPE(
                    DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO_2,
                ),
                size: std::mem::size_of::<DisplayConfigGetAdvancedColorInfo2>() as u32,
                adapterId: path.targetInfo.adapterId,
                id: path.targetInfo.id,
            },
            value: 0,
            color_encoding: 0,
            bits_per_color_channel: 0,
            active_color_mode: 0,
        };
        let mut cached_sdr_raw: Option<Option<u32>> = None;
        // SAFETY: Pointer is derived from the full `DisplayConfigGetAdvancedColorInfo2` packet.
        let is_hdr = if unsafe { DisplayConfigGetDeviceInfo((&raw mut ac2).cast()) } == 0 {
            ac2.active_color_mode == DISPLAYCONFIG_ADVANCED_COLOR_MODE_HDR
        } else {
            // Fallback for Windows 10 / Windows 11 <= 23H2.
            let mut ac1 = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
                    size: std::mem::size_of::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>() as u32,
                    adapterId: path.targetInfo.adapterId,
                    id: path.targetInfo.id,
                },
                ..Default::default()
            };
            // SAFETY: Pointer is derived from the full `DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO` packet.
            if unsafe { DisplayConfigGetDeviceInfo((&raw mut ac1).cast()) } == 0 {
                let raw_flags = unsafe { ac1.Anonymous.value };
                let advanced_color_enabled = (raw_flags & 0x2) != 0;
                let wide_color_enforced = (raw_flags & 0x4) != 0;
                if advanced_color_enabled {
                    let dxgi = dxgi_hdr_cache.get_or_insert_with(DxgiHdrLookup::query);
                    let dxgi_hdr = dxgi.is_hdr(hmon, &device_name);
                    let sdr_raw = if dxgi_hdr.is_none() && !wide_color_enforced {
                        let raw = query_sdr_white_level_raw(path);
                        cached_sdr_raw = Some(raw);
                        raw
                    } else {
                        None
                    };
                    resolve_legacy_hdr_state(
                        advanced_color_enabled,
                        wide_color_enforced,
                        dxgi_hdr,
                        sdr_raw,
                    )
                } else {
                    false
                }
            } else {
                let dxgi = dxgi_hdr_cache.get_or_insert_with(DxgiHdrLookup::query);
                dxgi.is_hdr(hmon, &device_name).unwrap_or(false)
            }
        };

        let sdr_white_scale = if is_hdr {
            let raw = cached_sdr_raw
                .unwrap_or_else(|| query_sdr_white_level_raw(path))
                .unwrap_or(0);
            sdr_white_scale_from_raw(raw)
        } else {
            1.0
        };

        record_priority_device_color(&mut by_device, device_name, is_hdr, sdr_white_scale);
    }

    by_device
}

/// Queries all active monitors with their HDR state and linear scRGB SDR white scale.
pub fn query_monitor_color_infos() -> Vec<MonitorColorInfo> {
    let mons = enumerate_monitors_with_names();
    if mons.is_empty() {
        return Vec::new();
    }
    let device_to_hmon: HashMap<String, isize> = mons
        .iter()
        .map(|m| (m.device_name.clone(), m.hmonitor))
        .collect();
    let color_map = query_display_color_by_device_name(&device_to_hmon);
    mons.into_iter()
        .map(|m| {
            let (is_hdr, sdr_white_scale) = color_map
                .get(&m.device_name)
                .copied()
                .unwrap_or((false, 1.0));
            MonitorColorInfo {
                hmonitor: m.hmonitor,
                rect: m.rect,
                device_name: m.device_name,
                is_hdr,
                sdr_white_scale,
            }
        })
        .collect()
}

/// Returns the `HMONITOR` controlling a window's Advanced Color / HDR white level.
///
/// Matches Windows Advanced Color guidance by resolving the monitor containing the window's
/// center point (`GetWindowRect` + `MonitorFromPoint`), falling back to `MonitorFromWindow`.
pub fn monitor_handle_for_window(hwnd: isize) -> isize {
    if hwnd == 0 {
        return 0;
    }
    let handle = HWND(hwnd as *mut std::ffi::c_void);
    // SAFETY: Read-only Win32 window geometry and monitor lookup queries.
    unsafe {
        let mut rect = RECT::default();
        if GetWindowRect(handle, &mut rect).is_ok()
            && rect.right > rect.left
            && rect.bottom > rect.top
        {
            let center = POINT {
                x: rect.left + (rect.right - rect.left) / 2,
                y: rect.top + (rect.bottom - rect.top) / 2,
            };
            let hmon = MonitorFromPoint(center, MONITOR_DEFAULTTONEAREST);
            if !hmon.is_invalid() {
                return hmon.0 as isize;
            }
        }
        MonitorFromWindow(handle, MONITOR_DEFAULTTONEAREST).0 as isize
    }
}

struct ScopedComMta {
    should_uninit: bool,
}

impl ScopedComMta {
    fn init() -> Self {
        // SAFETY: Called only on our own capture threads, never winit's; `drop` pairs it.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Self {
            should_uninit: hr.is_ok(),
        }
    }
}

impl Drop for ScopedComMta {
    fn drop(&mut self) {
        if self.should_uninit {
            // SAFETY: Paired with `CoInitializeEx` on this same helper thread.
            unsafe {
                CoUninitialize();
            }
        }
    }
}

fn create_screenshot_d3d11_device() -> Result<(ID3D11Device, ID3D11DeviceContext), String> {
    let levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
    let mut last_err = String::new();
    for driver in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
        let mut dev: Option<ID3D11Device> = None;
        let mut ctx: Option<ID3D11DeviceContext> = None;
        // SAFETY: Standard D3D11 device creation with stack output pointers.
        let res = unsafe {
            D3D11CreateDevice(
                None,
                driver,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut dev),
                None,
                Some(&mut ctx),
            )
        };
        match (res, dev, ctx) {
            (Ok(()), Some(d), Some(c)) => {
                if let Ok(mt) = d.cast::<ID3D11Multithread>() {
                    // SAFETY: Enables multithread protection before sharing with WGC callback thread.
                    unsafe {
                        let _ = mt.SetMultithreadProtected(true);
                    }
                }
                return Ok((d, c));
            }
            (Err(e), _, _) => last_err = e.to_string(),
            _ => last_err = "D3D11CreateDevice returned null device or context".into(),
        }
    }
    Err(format!("D3D11CreateDevice failed: {last_err}"))
}

type StagedFrame = (ID3D11Texture2D, u32, u32);
type FrameArrivalSlot = Arc<(Mutex<Option<Result<StagedFrame, String>>>, Condvar)>;

struct PendingMonitorCapture {
    mon_idx: usize,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    token: i64,
    arrival: FrameArrivalSlot,
}

impl PendingMonitorCapture {
    fn start(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        winrt_device: &IDirect3DDevice,
        item: &GraphicsCaptureItem,
        mon_idx: usize,
    ) -> Result<Self, String> {
        let size = item.Size().map_err(|e| format!("Size: {e}"))?;
        if size.Width <= 0 || size.Height <= 0 {
            return Err(format!("invalid capture size {}x{}", size.Width, size.Height));
        }

        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            winrt_device,
            DirectXPixelFormat::R16G16B16A16Float,
            1,
            size,
        )
        .map_err(|e| format!("CreateFreeThreaded(FP16): {e}"))?;

        let arrival = Arc::new((
            Mutex::new(Option::<Result<(ID3D11Texture2D, u32, u32), String>>::None),
            Condvar::new(),
        ));
        let arrival_cb = Arc::clone(&arrival);
        let dev_cb = device.clone();
        let ctx_cb = context.clone();

        let handler = TypedEventHandler::<Direct3D11CaptureFramePool, IInspectable>::new(
            move |sender: Ref<Direct3D11CaptureFramePool>, _| {
                let Some(p) = sender.as_ref() else {
                    return Ok(());
                };
                let Ok(frame) = p.TryGetNextFrame() else {
                    return Ok(());
                };

                let res = (|| -> Result<(ID3D11Texture2D, u32, u32), String> {
                    let csize = frame
                        .ContentSize()
                        .map_err(|e| format!("ContentSize: {e}"))?;
                    let surface = frame.Surface().map_err(|e| format!("Surface: {e}"))?;
                    let access = surface
                        .cast::<IDirect3DDxgiInterfaceAccess>()
                        .map_err(|e| format!("IDirect3DDxgiInterfaceAccess: {e}"))?;
                    // SAFETY: WGC frame surfaces are backed by `ID3D11Texture2D`.
                    let src_tex = unsafe { access.GetInterface::<ID3D11Texture2D>() }
                        .map_err(|e| format!("GetInterface<ID3D11Texture2D>: {e}"))?;

                    let mut desc = D3D11_TEXTURE2D_DESC::default();
                    // SAFETY: Valid stack descriptor out-parameter.
                    unsafe { src_tex.GetDesc(&mut desc) };
                    if desc.Format != DXGI_FORMAT_R16G16B16A16_FLOAT {
                        return Err(format!("unexpected WGC FP16 format: {:?}", desc.Format));
                    }
                    let copy_w = (csize.Width.max(0) as u32).min(desc.Width);
                    let copy_h = (csize.Height.max(0) as u32).min(desc.Height);
                    if copy_w == 0 || copy_h == 0 {
                        return Err("empty WGC frame".into());
                    }

                    let staging_desc = D3D11_TEXTURE2D_DESC {
                        Width: desc.Width,
                        Height: desc.Height,
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
                        SampleDesc: DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        Usage: D3D11_USAGE_STAGING,
                        BindFlags: 0,
                        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                        MiscFlags: 0,
                    };
                    let mut staging: Option<ID3D11Texture2D> = None;
                    // SAFETY: Valid staging descriptor matching source dimensions/format.
                    unsafe {
                        dev_cb
                            .CreateTexture2D(&staging_desc, None, Some(&mut staging))
                            .map_err(|e| format!("CreateTexture2D(staging): {e}"))?;
                    }
                    let staging = staging
                        .ok_or_else(|| "CreateTexture2D(staging) returned null".to_string())?;
                    // SAFETY: Device/context has multithread protection enabled.
                    unsafe { ctx_cb.CopyResource(&staging, &src_tex) };
                    Ok((staging, copy_w, copy_h))
                })();
                let _ = frame.Close();

                let (lock, cvar) = &*arrival_cb;
                let mut slot = lock.lock().unwrap_or_else(|e| e.into_inner());
                if slot.is_none() {
                    *slot = Some(res);
                    cvar.notify_all();
                }
                Ok(())
            },
        );

        let token = pool
            .FrameArrived(&handler)
            .map_err(|e| format!("FrameArrived: {e}"))?;
        let session = pool
            .CreateCaptureSession(item)
            .map_err(|e| format!("CreateCaptureSession: {e}"))?;
        let _ = session.SetIsCursorCaptureEnabled(false);
        let _ = session.SetIsBorderRequired(false);

        if let Err(err) = session.StartCapture() {
            let _ = pool.RemoveFrameArrived(token);
            let _ = session.Close();
            let _ = pool.Close();
            return Err(format!("StartCapture: {err}"));
        }

        Ok(Self {
            mon_idx,
            pool,
            session,
            token,
            arrival,
        })
    }

    fn finish_before(self, deadline: Instant) -> (usize, Result<(ID3D11Texture2D, u32, u32), String>) {
        let outcome = {
            let (lock, cvar) = &*self.arrival;
            let mut slot = lock.lock().unwrap_or_else(|e| e.into_inner());
            while slot.is_none() {
                let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                    break;
                };
                let (guard, wait_res) = cvar
                    .wait_timeout(slot, rem)
                    .unwrap_or_else(|e| e.into_inner());
                slot = guard;
                if wait_res.timed_out() {
                    break;
                }
            }
            slot.take()
        };

        let _ = self.pool.RemoveFrameArrived(self.token);
        let _ = self.session.Close();
        let _ = self.pool.Close();

        let res = match outcome {
            Some(r) => r,
            None => Err("timed out waiting for HDR WGC screenshot frame".into()),
        };
        (self.mon_idx, res)
    }
}

/// Repeated grabs of one rectangle on an HDR monitor, for scrolling capture. A Windows Graphics
/// Capture session stays open between grabs, so each costs milliseconds instead of the setup a
/// single screenshot pays. The tone curve is chosen from the first frame and then kept, so strips
/// taken moments apart match.
pub struct HdrRegionCapture {
    context: ID3D11DeviceContext,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    token: i64,
    /// The newest frame of the whole monitor, and whether one has arrived.
    latest: Arc<(Mutex<(ID3D11Texture2D, bool)>, Condvar)>,
    staging: ID3D11Texture2D,
    /// The rectangle, relative to the monitor.
    area: D3D11_BOX,
    monitor_size: (usize, usize),
    sdr_white_scale: f32,
    params: Option<HdrTonemapParams>,
    /// Last, so every interface above is released before COM is.
    _com: ScopedComMta,
}

impl HdrRegionCapture {
    /// `None` when `region` is not wholly on one HDR monitor. Use and drop the result on the
    /// calling thread.
    pub fn start(region: super::ScreenRect) -> Result<Option<Self>, String> {
        let Some(monitor) = query_monitor_color_infos().into_iter().find(|m| {
            m.is_hdr
                && region.x >= m.rect.x
                && region.y >= m.rect.y
                && region.right() <= m.rect.right()
                && region.bottom() <= m.rect.bottom()
        }) else {
            return Ok(None);
        };
        let com = ScopedComMta::init();
        if !GraphicsCaptureSession::IsSupported().unwrap_or(false) {
            return Err("Windows Graphics Capture is unavailable".into());
        }
        let (device, context) = create_screenshot_d3d11_device()?;
        let dxgi_device: IDXGIDevice = device
            .cast()
            .map_err(|e| format!("cast IDXGIDevice: {e}"))?;
        // SAFETY: `dxgi_device` belongs to our valid local `ID3D11Device`.
        let winrt_device: IDirect3DDevice =
            unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi_device) }
                .map_err(|e| format!("CreateDirect3D11DeviceFromDXGIDevice: {e}"))?
                .cast()
                .map_err(|e| format!("cast IDirect3DDevice: {e}"))?;
        let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
            .map_err(|e| format!("IGraphicsCaptureItemInterop: {e}"))?;
        // SAFETY: `hmonitor` comes from `EnumDisplayMonitors`.
        let item: GraphicsCaptureItem = unsafe {
            interop.CreateForMonitor(HMONITOR(monitor.hmonitor as *mut std::ffi::c_void))
        }
        .map_err(|e| format!("CreateForMonitor: {e}"))?;
        let size = item.Size().map_err(|e| format!("Size: {e}"))?;
        if (size.Width, size.Height) != (monitor.rect.width, monitor.rect.height) {
            return Err("capture size differs from the monitor".into());
        }
        let (width, height) = (size.Width as u32, size.Height as u32);

        let texture = |usage: D3D11_USAGE, cpu_access: u32| {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: width,
                Height: height,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: usage,
                BindFlags: 0,
                CPUAccessFlags: cpu_access,
                MiscFlags: 0,
            };
            let mut texture = None;
            // SAFETY: Valid descriptor and out-parameter.
            unsafe { device.CreateTexture2D(&desc, None, Some(&mut texture)) }
                .map_err(|e| format!("CreateTexture2D: {e}"))?;
            texture.ok_or_else(|| "CreateTexture2D returned null".to_string())
        };
        let newest = texture(D3D11_USAGE_DEFAULT, 0)?;
        let staging = texture(D3D11_USAGE_STAGING, D3D11_CPU_ACCESS_READ.0 as u32)?;

        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &winrt_device,
            DirectXPixelFormat::R16G16B16A16Float,
            2,
            size,
        )
        .map_err(|e| format!("CreateFreeThreaded(FP16): {e}"))?;
        let latest = Arc::new((Mutex::new((newest, false)), Condvar::new()));
        let (slot, copier) = (Arc::clone(&latest), context.clone());
        // Frames are taken as they come; a full pool would otherwise hold on to old ones.
        let handler = TypedEventHandler::<Direct3D11CaptureFramePool, IInspectable>::new(
            move |sender: Ref<Direct3D11CaptureFramePool>, _| {
                let Some(pool) = sender.as_ref() else {
                    return Ok(());
                };
                let Ok(frame) = pool.TryGetNextFrame() else {
                    return Ok(());
                };
                if let Ok(surface) = frame.Surface()
                    && let Ok(access) = surface.cast::<IDirect3DDxgiInterfaceAccess>()
                    // SAFETY: WGC frame surfaces are backed by `ID3D11Texture2D`.
                    && let Ok(source) = unsafe { access.GetInterface::<ID3D11Texture2D>() }
                {
                    let mut desc = D3D11_TEXTURE2D_DESC::default();
                    // SAFETY: Valid stack descriptor out-parameter.
                    unsafe { source.GetDesc(&mut desc) };
                    if (desc.Width, desc.Height, desc.Format)
                        == (width, height, DXGI_FORMAT_R16G16B16A16_FLOAT)
                    {
                        let (lock, arrived) = &*slot;
                        let mut latest = lock.lock().unwrap_or_else(|e| e.into_inner());
                        // SAFETY: Same size and format; the device is multithread protected.
                        unsafe { copier.CopyResource(&latest.0, &source) };
                        latest.1 = true;
                        arrived.notify_all();
                    }
                }
                let _ = frame.Close();
                Ok(())
            },
        );
        let token = pool
            .FrameArrived(&handler)
            .map_err(|e| format!("FrameArrived: {e}"))?;
        let session = pool
            .CreateCaptureSession(&item)
            .map_err(|e| format!("CreateCaptureSession: {e}"))?;
        let _ = session.SetIsCursorCaptureEnabled(false);
        let _ = session.SetIsBorderRequired(false);

        let left = (region.x - monitor.rect.x) as u32;
        let top = (region.y - monitor.rect.y) as u32;
        // From here on, dropping `capture` closes the session.
        let capture = Self {
            context,
            pool,
            session,
            token,
            latest,
            staging,
            area: D3D11_BOX {
                left,
                top,
                front: 0,
                right: left + region.width as u32,
                bottom: top + region.height as u32,
                back: 1,
            },
            monitor_size: (width as usize, height as usize),
            sdr_white_scale: monitor.sdr_white_scale,
            params: None,
            _com: com,
        };
        capture
            .session
            .StartCapture()
            .map_err(|e| format!("StartCapture: {e}"))?;
        {
            let (lock, arrived) = &*capture.latest;
            let latest = lock.lock().unwrap_or_else(|e| e.into_inner());
            let (latest, _) = arrived
                .wait_timeout_while(latest, WGC_SCREENSHOT_TIMEOUT, |latest| !latest.1)
                .unwrap_or_else(|e| e.into_inner());
            if !latest.1 {
                return Err("timed out waiting for the first HDR frame".into());
            }
        }
        Ok(Some(capture))
    }

    /// The region as it looks now, tone mapped to RGBA.
    pub fn grab(&mut self) -> Result<Vec<u8>, String> {
        let area = self.area;
        {
            let (lock, _) = &*self.latest;
            let latest = lock.lock().unwrap_or_else(|e| e.into_inner());
            // SAFETY: Both textures are monitor sized and `area` lies inside them.
            unsafe {
                if self.params.is_none() {
                    // The curve comes from the whole monitor, as it does for a screenshot.
                    self.context.CopyResource(&self.staging, &latest.0);
                } else {
                    self.context.CopySubresourceRegion(
                        &self.staging,
                        0,
                        area.left,
                        area.top,
                        0,
                        &latest.0,
                        0,
                        Some(&area),
                    );
                }
            }
        }
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: `staging` is a CPU-readable staging texture on this device.
        unsafe {
            self.context
                .Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
        }
        .map_err(|e| format!("Map: {e}"))?;
        if mapped.pData.is_null() {
            // SAFETY: Mapped above.
            unsafe { self.context.Unmap(&self.staging, 0) };
            return Err("Map returned no data".into());
        }
        let (monitor_width, monitor_height) = self.monitor_size;
        let pitch = mapped.RowPitch as usize;
        // SAFETY: The mapping spans every row of the texture until `Unmap` below.
        let fp16 = unsafe {
            std::slice::from_raw_parts(mapped.pData.cast::<u8>(), pitch * monitor_height)
        };
        let white = self.sdr_white_scale;
        let params = *self.params.get_or_insert_with(|| {
            let peak =
                estimate_fp16_normalized_peak(fp16, pitch, monitor_width, monitor_height, white);
            HdrTonemapParams::for_screenshot_peak(white, peak)
        });
        let width = (area.right - area.left) as usize;
        let height = (area.bottom - area.top) as usize;
        let mut pixels = vec![0u8; width * height * 4];
        blit_fp16_into_virtual_bgra(
            &fp16[area.top as usize * pitch + area.left as usize * 8..],
            pitch,
            params,
            &mut pixels,
            BlitTarget {
                full_w: width,
                dst_x: 0,
                dst_y: 0,
                copy_w: width,
                copy_h: height,
            },
        );
        // SAFETY: Mapped above.
        unsafe { self.context.Unmap(&self.staging, 0) };
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        Ok(pixels)
    }
}

impl Drop for HdrRegionCapture {
    fn drop(&mut self) {
        let _ = self.pool.RemoveFrameArrived(self.token);
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

#[inline]
fn fp16_pixel_norm_peak(row_bytes: &[u8], x: usize, inv_scale: f32) -> f32 {
    let off = x * 8;
    let r = sanitize_linear_channel(f16_to_f32(u16::from_le_bytes([
        row_bytes[off],
        row_bytes[off + 1],
    ])));
    let g = sanitize_linear_channel(f16_to_f32(u16::from_le_bytes([
        row_bytes[off + 2],
        row_bytes[off + 3],
    ])));
    let b = sanitize_linear_channel(f16_to_f32(u16::from_le_bytes([
        row_bytes[off + 4],
        row_bytes[off + 5],
    ])));
    r.max(g).max(b) * inv_scale
}

/// Estimates the spatially coherent normalized peak luminance (`max(rgb) / sdr_white_scale`) of
/// an FP16 frame.
///
/// Scans every 2nd pixel (and full resolution for small frames) and verifies that any candidate
/// super-white pixel (`> 1.02`) has at least one adjacent horizontal or vertical neighbor also
/// `> 1.02`. This reliably catches small HDR patches and thin 2px highlights while ignoring
/// isolated single-pixel noise/NaN glitches on pure SDR desktops.
pub fn estimate_fp16_normalized_peak(
    fp16_bytes: &[u8],
    row_pitch: usize,
    width: usize,
    height: usize,
    sdr_white_scale: f32,
) -> f32 {
    if width == 0 || height == 0 || row_pitch < width * 8 {
        return 1.0;
    }
    let inv_scale = 1.0 / sanitize_sdr_white_scale(sdr_white_scale);
    let step = if width * height > 256 * 256 { 2 } else { 1 };
    // The result is the largest sample that counts, so row bands can be scanned in any order.
    let scan = |rows: std::ops::Range<usize>| {
        let mut coherent_peak = 0.0f32;
        for y in rows.step_by(step) {
            let row_off = y * row_pitch;
            let Some(row_bytes) = fp16_bytes.get(row_off..row_off + width * 8) else {
                break;
            };
            for x in (0..width).step_by(step) {
                let val = fp16_pixel_norm_peak(row_bytes, x, inv_scale);
                if val <= SCREENSHOT_HDR_PEAK_THRESHOLD {
                    if val > coherent_peak {
                        coherent_peak = val;
                    }
                    continue;
                }
                if val <= coherent_peak {
                    continue;
                }
                // Confirm at least one immediate 4-neighbor is also above the HDR threshold.
                let has_hdr_neighbor = (x + 1 < width
                    && fp16_pixel_norm_peak(row_bytes, x + 1, inv_scale)
                        > SCREENSHOT_HDR_PEAK_THRESHOLD)
                    || (x > 0
                        && fp16_pixel_norm_peak(row_bytes, x - 1, inv_scale)
                            > SCREENSHOT_HDR_PEAK_THRESHOLD)
                    || (y + 1 < height
                        && fp16_bytes
                            .get((y + 1) * row_pitch..(y + 1) * row_pitch + width * 8)
                            .is_some_and(|next_row| {
                                fp16_pixel_norm_peak(next_row, x, inv_scale)
                                    > SCREENSHOT_HDR_PEAK_THRESHOLD
                            }))
                    || (y > 0
                        && fp16_bytes
                            .get((y - 1) * row_pitch..(y - 1) * row_pitch + width * 8)
                            .is_some_and(|prev_row| {
                                fp16_pixel_norm_peak(prev_row, x, inv_scale)
                                    > SCREENSHOT_HDR_PEAK_THRESHOLD
                            }));
                if has_hdr_neighbor {
                    coherent_peak = val;
                }
            }
        }
        coherent_peak
    };

    let workers = if width * height >= PARALLEL_PIXEL_THRESHOLD {
        std::thread::available_parallelism().map_or(1, |n| n.get().min(8))
    } else {
        1
    };
    // Bands start on a sampled row, so every worker samples the same rows a single scan would.
    let band = height.div_ceil(workers).next_multiple_of(step);
    std::thread::scope(|scope| {
        let others: Vec<_> = (1..workers)
            .map(|w| (w * band).min(height)..((w + 1) * band).min(height))
            .map(|rows| {
                let scan = &scan;
                let spawned = std::thread::Builder::new().spawn_scoped(scope, {
                    let rows = rows.clone();
                    move || scan(rows)
                });
                (rows, spawned)
            })
            .collect();
        others
            .into_iter()
            .fold(scan(0..band.min(height)), |peak, (rows, spawned)| {
                // A band whose thread could not start or finish is scanned here instead.
                let found = spawned.ok().and_then(|handle| handle.join().ok());
                peak.max(found.unwrap_or_else(|| scan(rows)))
            })
    })
}

#[derive(Clone, Copy)]
struct BlitTarget {
    full_w: usize,
    dst_x: usize,
    dst_y: usize,
    copy_w: usize,
    copy_h: usize,
}

fn blit_fp16_into_virtual_bgra(
    fp16_bytes: &[u8],
    row_pitch: usize,
    params: HdrTonemapParams,
    dst_bgra: &mut [u8],
    target: BlitTarget,
) {
    let BlitTarget {
        full_w: dst_full_w,
        dst_x,
        dst_y,
        copy_w,
        copy_h,
    } = target;
    let row_stride_bytes = dst_full_w * 4;
    let start_byte = dst_y * row_stride_bytes;
    let end_byte = (dst_y + copy_h) * row_stride_bytes;
    let Some(dst_region) = dst_bgra.get_mut(start_byte..end_byte) else {
        return;
    };

    let workers = if copy_w * copy_h >= PARALLEL_PIXEL_THRESHOLD {
        std::thread::available_parallelism().map_or(1, |n| n.get().min(8))
    } else {
        1
    };

    let lut = ChannelLut::new(params);
    let lut = &lut;
    let convert_band = |row_start: usize, dst_band: &mut [u8]| {
        for (local_row, dst_row) in dst_band.chunks_exact_mut(row_stride_bytes).enumerate() {
            let src_y = row_start + local_row;
            let src_off = src_y * row_pitch;
            let Some(src_row) = fp16_bytes.get(src_off..src_off + copy_w * 8) else {
                break;
            };
            let dst_slice = &mut dst_row[dst_x * 4..(dst_x + copy_w) * 4];
            for (src, dst) in src_row
                .as_chunks::<8>()
                .0
                .iter()
                .zip(dst_slice.as_chunks_mut::<4>().0)
            {
                let [r0, r1, g0, g1, b0, b1, ..] = *src;
                *dst = lut.bgra([[r0, r1], [g0, g1], [b0, b1]].map(u16::from_le_bytes));
            }
        }
    };

    if workers <= 1 {
        convert_band(0, dst_region);
        return;
    }

    let rows_per_band = copy_h.div_ceil(workers);
    let band_bytes = rows_per_band * row_stride_bytes;
    let mut spawn_failed = false;
    std::thread::scope(|scope| {
        let mut bands = dst_region.chunks_mut(band_bytes).enumerate();
        let Some((_, first_band)) = bands.next() else {
            return;
        };
        for (band_idx, dst_band) in bands {
            let row_start = band_idx * rows_per_band;
            if std::thread::Builder::new()
                .spawn_scoped(scope, move || convert_band(row_start, dst_band))
                .is_err()
            {
                spawn_failed = true;
                break;
            }
        }
        if !spawn_failed {
            convert_band(0, first_band);
        }
    });
    if spawn_failed {
        convert_band(0, dst_region);
    }
}

/// Every FP16 value's sRGB byte (low byte), plus [`ABOVE_KNEE`] when that channel needs the
/// highlight shoulder. Almost every pixel is then three lookups, with the same result as
/// [`scrgb_to_bgra8`].
struct ChannelLut {
    table: Box<[u16; 1 << 16]>,
    params: HdrTonemapParams,
}

const ABOVE_KNEE: u16 = 0x100;

impl ChannelLut {
    fn new(params: HdrTonemapParams) -> Self {
        let inv_scale = 1.0 / sanitize_sdr_white_scale(params.sdr_white_scale);
        let knee = params.knee.clamp(0.0, 1.0);
        let mut table = Box::new([0u16; 1 << 16]);
        for (bits, entry) in (0..=u16::MAX).zip(table.iter_mut()) {
            let v = sanitize_linear_channel(f16_to_f32(bits)) * inv_scale;
            let above = if knee < 1.0 && v > knee {
                ABOVE_KNEE
            } else {
                0
            };
            *entry = u16::from(linear_to_srgb_u8(v.min(1.0))) | above;
        }
        Self { table, params }
    }

    #[inline]
    fn bgra(&self, rgb: [u16; 3]) -> [u8; 4] {
        let [r, g, b] = rgb.map(|bits| self.table[usize::from(bits)]);
        if (r | g | b) & ABOVE_KNEE == 0 {
            [b as u8, g as u8, r as u8, 255]
        } else {
            scrgb_to_bgra8(rgb.map(f16_to_f32), self.params)
        }
    }
}

/// Screenshots of HDR monitors, taken on a long-lived MTA thread. The D3D11 device and the
/// monitor capture items stay alive between screenshots, because creating them took longer than
/// the capture itself.
pub struct HdrSnapshot {
    monitors: Vec<MonitorColorInfo>,
    tiles: mpsc::Receiver<Vec<HdrTile>>,
}

/// One monitor's tone-mapped BGRA pixels, `monitor` indexing the requested list.
struct HdrTile {
    monitor: usize,
    bgra: Vec<u8>,
}

struct SnapshotRequest {
    monitors: Vec<MonitorColorInfo>,
    reply: mpsc::SyncSender<Vec<HdrTile>>,
}

impl HdrSnapshot {
    /// Starts capturing every HDR monitor in `monitors`. `None` when there is none, or HDR
    /// capture cannot run, in which case GDI pixels are all there is.
    pub fn start(monitors: &[MonitorColorInfo]) -> Option<Self> {
        let monitors: Vec<MonitorColorInfo> =
            monitors.iter().filter(|m| m.is_hdr).cloned().collect();
        if monitors.is_empty() {
            return None;
        }
        if !GraphicsCaptureSession::IsSupported().unwrap_or(false) {
            log::warn!("HDR display detected, but Windows Graphics Capture is unavailable");
            return None;
        }
        let (reply, tiles) = mpsc::sync_channel(1);
        let request = SnapshotRequest {
            monitors: monitors.clone(),
            reply,
        };
        send_to_snapshot_worker(request).then_some(Self { monitors, tiles })
    }

    /// Writes each captured monitor into `bgra`, which covers `bounds`, and returns the monitors
    /// that could not be captured.
    pub fn finish(self, bounds: ScreenRect, bgra: &mut [u8]) -> Vec<ScreenRect> {
        let tiles = self
            .tiles
            .recv_timeout(SNAPSHOT_REPLY_TIMEOUT)
            .unwrap_or_else(|err| {
                log::warn!("HDR screenshot did not finish: {err}");
                Vec::new()
            });
        let mut missing: Vec<Option<ScreenRect>> =
            self.monitors.iter().map(|m| Some(m.rect)).collect();
        for tile in tiles {
            if let Some(rect) = missing.get_mut(tile.monitor).and_then(Option::take) {
                super::copy_tile(bgra, bounds, rect, &tile.bgra);
            }
        }
        missing.into_iter().flatten().collect()
    }
}

/// Hands `request` to the screenshot thread, starting one if there is none or it has died.
/// False when that fails, so the next screenshot tries again.
fn send_to_snapshot_worker(request: SnapshotRequest) -> bool {
    static WORKER: Mutex<Option<mpsc::Sender<SnapshotRequest>>> = Mutex::new(None);
    let mut worker = WORKER.lock().unwrap_or_else(|e| e.into_inner());
    // A dead thread hands the request back.
    let request = match worker.as_ref() {
        Some(sender) => match sender.send(request) {
            Ok(()) => return true,
            Err(mpsc::SendError(request)) => request,
        },
        None => request,
    };
    let (sender, requests) = mpsc::channel();
    if let Err(err) = std::thread::Builder::new()
        .name("reticle-hdr-snip".to_string())
        .spawn(move || run_snapshot_worker(requests))
    {
        log::warn!("Failed to start the HDR screenshot thread: {err}");
        return false;
    }
    let sent = sender.send(request).is_ok();
    *worker = Some(sender);
    sent
}

struct SnapshotDevice {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    winrt_device: IDirect3DDevice,
    interop: IGraphicsCaptureItemInterop,
    items: HashMap<isize, GraphicsCaptureItem>,
}

impl SnapshotDevice {
    fn new() -> Result<Self, String> {
        let (device, context) = create_screenshot_d3d11_device()?;
        let dxgi_device: IDXGIDevice = device
            .cast()
            .map_err(|e| format!("cast IDXGIDevice: {e}"))?;
        // SAFETY: `dxgi_device` belongs to our valid local `ID3D11Device`.
        let winrt_device: IDirect3DDevice =
            unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi_device) }
                .map_err(|e| format!("CreateDirect3D11DeviceFromDXGIDevice: {e}"))?
                .cast()
                .map_err(|e| format!("cast IDirect3DDevice: {e}"))?;
        let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
            .map_err(|e| format!("IGraphicsCaptureItemInterop: {e}"))?;
        Ok(Self {
            device,
            context,
            winrt_device,
            interop,
            items: HashMap::new(),
        })
    }

    fn item(&mut self, monitor: &MonitorColorInfo) -> Result<GraphicsCaptureItem, String> {
        let expected = (monitor.rect.width, monitor.rect.height);
        if let Some(item) = self.items.get(&monitor.hmonitor)
            && item.Size().is_ok_and(|s| (s.Width, s.Height) == expected)
        {
            return Ok(item.clone());
        }
        // SAFETY: `hmonitor` comes from `EnumDisplayMonitors`.
        let item: GraphicsCaptureItem = unsafe {
            self.interop
                .CreateForMonitor(HMONITOR(monitor.hmonitor as *mut std::ffi::c_void))
        }
        .map_err(|e| format!("CreateForMonitor: {e}"))?;
        self.items.insert(monitor.hmonitor, item.clone());
        Ok(item)
    }

    /// Captures `wanted` monitors at once, so multi-HDR setups share one deadline and closely
    /// aligned instants, then tone maps each. Failures are logged and left out.
    fn capture(&mut self, monitors: &[MonitorColorInfo], wanted: &[usize]) -> Vec<HdrTile> {
        let mut pending = Vec::with_capacity(wanted.len());
        for &index in wanted {
            let monitor = &monitors[index];
            let started = self.item(monitor).and_then(|item| {
                PendingMonitorCapture::start(
                    &self.device,
                    &self.context,
                    &self.winrt_device,
                    &item,
                    index,
                )
            });
            match started {
                Ok(capture) => pending.push(capture),
                Err(err) => log::warn!(
                    "HDR WGC screenshot start failed for {} ({err})",
                    monitor.device_name
                ),
            }
        }
        let deadline = Instant::now() + WGC_SCREENSHOT_TIMEOUT;
        // Finishing closes a session. Close them all before the slower tone mapping, because an
        // open one keeps copying new frames only to drop them.
        let frames: Vec<_> = pending
            .into_iter()
            .map(|capture| capture.finish_before(deadline))
            .collect();
        frames
            .into_iter()
            .filter_map(|(index, frame)| {
                let monitor = &monitors[index];
                frame
                    .and_then(|frame| self.tone_map(monitor, frame))
                    .map_err(|err| {
                        log::warn!(
                            "HDR WGC screenshot capture failed for {} ({err})",
                            monitor.device_name
                        );
                    })
                    .ok()
                    .map(|bgra| HdrTile {
                        monitor: index,
                        bgra,
                    })
            })
            .collect()
    }

    fn tone_map(
        &self,
        monitor: &MonitorColorInfo,
        (staging, frame_w, frame_h): StagedFrame,
    ) -> Result<Vec<u8>, String> {
        let (width, height) = (
            monitor.rect.width.max(0) as usize,
            monitor.rect.height.max(0) as usize,
        );
        if (frame_w as usize, frame_h as usize) != (width, height) {
            return Err(format!(
                "frame size {frame_w}x{frame_h} != monitor {width}x{height}"
            ));
        }
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: `staging` is a CPU-readable staging texture on this device.
        unsafe {
            self.context
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
        }
        .map_err(|e| format!("Map: {e}"))?;
        if mapped.pData.is_null() {
            // SAFETY: Mapped above.
            unsafe { self.context.Unmap(&staging, 0) };
            return Err("Map returned no data".into());
        }
        let pitch = mapped.RowPitch as usize;
        // SAFETY: Mapped staging texture stays valid until `Unmap` below.
        let fp16 = unsafe {
            std::slice::from_raw_parts(mapped.pData.cast::<u8>(), pitch.saturating_mul(height))
        };
        let peak =
            estimate_fp16_normalized_peak(fp16, pitch, width, height, monitor.sdr_white_scale);
        let params = HdrTonemapParams::for_screenshot_peak(monitor.sdr_white_scale, peak);
        let mut bgra = vec![0u8; width * height * 4];
        blit_fp16_into_virtual_bgra(
            fp16,
            pitch,
            params,
            &mut bgra,
            BlitTarget {
                full_w: width,
                dst_x: 0,
                dst_y: 0,
                copy_w: width,
                copy_h: height,
            },
        );
        // SAFETY: Balances the successful `Map` call above.
        unsafe { self.context.Unmap(&staging, 0) };
        log::debug!(
            "HDR screenshot tonemapped {} ({width}x{height}, sdr_scale={:.2}, peak={peak:.2}, knee={:.2})",
            monitor.device_name,
            params.sdr_white_scale,
            params.knee
        );
        Ok(bgra)
    }
}

fn run_snapshot_worker(requests: mpsc::Receiver<SnapshotRequest>) {
    let _com = ScopedComMta::init();
    let mut device: Option<SnapshotDevice> = None;
    for request in requests {
        let mut tiles = Vec::new();
        let mut wanted: Vec<usize> = (0..request.monitors.len()).collect();
        // A cached device or item goes stale after a driver reset or a display change, so then a
        // failed monitor gets one more try with everything rebuilt.
        let attempts = if device.is_some() { 2 } else { 1 };
        for _ in 0..attempts {
            if device.is_none() {
                device = SnapshotDevice::new()
                    .map_err(|err| log::warn!("HDR screenshot setup failed: {err}"))
                    .ok();
            }
            let Some(current) = device.as_mut() else {
                break;
            };
            tiles.extend(current.capture(&request.monitors, &wanted));
            wanted.retain(|&index| tiles.iter().all(|tile: &HdrTile| tile.monitor != index));
            if wanted.is_empty() {
                break;
            }
            device = None;
        }
        let _ = request.reply.send(tiles);
        if let Some(device) = &device {
            // SAFETY: Releases the finished frames' textures now rather than at the next capture.
            unsafe { device.context.Flush() };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn srgb_u8_to_linear(v: u8) -> f32 {
        let s = v as f32 / 255.0;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    }

    #[test]
    fn channel_lut_matches_the_full_tone_curve_for_every_fp16_value() {
        let screenshot_hdr = HdrTonemapParams::for_screenshot_peak(2.5, 4.0);
        for params in [
            HdrTonemapParams::exact_sdr(1.0),
            HdrTonemapParams::exact_sdr(2.5),
            screenshot_hdr,
            HdrTonemapParams {
                sdr_white_scale: 3.0,
                knee: VIDEO_HDR_KNEE,
                peak_limit: 6.0,
            },
        ] {
            let lut = ChannelLut::new(params);
            // Alone, beside SDR neighbours, and beside a highlight that drives the shoulder.
            let neighbours = [0u16, f32_to_f16(0.4), f32_to_f16(30.0)];
            for bits in 0..=u16::MAX {
                for other in neighbours {
                    let pixel = [bits, other, bits];
                    assert_eq!(
                        lut.bgra(pixel),
                        scrgb_to_bgra8(pixel.map(f16_to_f32), params),
                        "bits {bits:#06x} beside {other:#06x} with {params:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn sdr_white_scale_from_raw_converts_and_clamps() {
        assert_eq!(sdr_white_scale_from_raw(0), 1.0);
        assert_eq!(sdr_white_scale_from_raw(500), 1.0);
        assert_eq!(sdr_white_scale_from_raw(1000), 1.0);
        assert!((sdr_white_scale_from_raw(2500) - 2.5).abs() < 1e-6);
        assert!((sdr_white_scale_from_raw(6000) - 6.0).abs() < 1e-6);
        assert_eq!(sdr_white_scale_from_raw(99_999), MAX_SDR_WHITE_SCALE);
    }

    #[test]
    fn linear_to_srgb_u8_roundtrips_every_srgb_byte_exactly() {
        for v in 0u8..=255 {
            let lin = srgb_u8_to_linear(v);
            assert_eq!(
                linear_to_srgb_u8(lin),
                v,
                "sRGB LUT mismatch at byte {v} (lin={lin})"
            );
        }
        assert_eq!(linear_to_srgb_u8(-0.5), 0);
        assert_eq!(linear_to_srgb_u8(f32::NAN), 0);
        assert_eq!(linear_to_srgb_u8(2.0), 255);
    }

    #[test]
    fn exact_sdr_normalizes_hdr_white_level_without_brightening() {
        // Simulated 200-nit HDR desktop (sdr_white_scale = 2.5):
        // SDR white = 2.5 linear -> must become exact RGB(255, 255, 255), never blown out.
        // Mid-gray sRGB(128) = ~0.2159 * 2.5 = 0.5397 linear -> must stay exact RGB(128, 128, 128).
        let params = HdrTonemapParams::exact_sdr(2.5);
        assert_eq!(scrgb_to_bgra8([2.5, 2.5, 2.5], params), [255, 255, 255, 255]);
        assert_eq!(scrgb_to_bgra8([0.0, 0.0, 0.0], params), [0, 0, 0, 255]);

        let mid = srgb_u8_to_linear(128) * 2.5;
        assert_eq!(scrgb_to_bgra8([mid, mid, mid], params), [128, 128, 128, 255]);

        // Negative wide-gamut scRGB channels and NaNs clamp safely to 0 without panicking.
        assert_eq!(
            scrgb_to_bgra8([-0.25, f32::NAN, 2.5], params),
            [255, 0, 0, 255]
        );
    }

    #[test]
    fn hdr_shoulder_preserves_midtones_and_compresses_highlights_monotonically() {
        let params = HdrTonemapParams::for_video(&MonitorColorInfo {
            hmonitor: 1,
            rect: ScreenRect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
            device_name: "DISPLAY1".into(),
            is_hdr: true,
            sdr_white_scale: 2.5,
        });

        // Dark and midtone SDR colors below knee (0.85) stay bit-exact!
        for srgb in [0u8, 32, 64, 128, 180, 220, 235] {
            let lin = srgb_u8_to_linear(srgb) * 2.5;
            let [b, g, r, a] = scrgb_to_bgra8([lin, lin, lin], params);
            assert_eq!(a, 255);
            assert_eq!((r, g, b), (srgb, srgb, srgb), "sRGB {srgb} drifted");
        }

        // Highlights above SDR white stay strictly monotonic and never exceed 1.0 (never clip early).
        let samples = [0.85f32, 1.0, 1.5, 2.0, 4.0, 10.0];
        let mut prev = 0.0f32;
        for norm in samples {
            let [r, _, _] = tonemap_scrgb_to_linear_sdr([norm * 2.5; 3], params);
            assert!(r > prev, "shoulder must be strictly increasing at {norm}");
            assert!(r <= 1.0, "shoulder must stay <= 1.0 at {norm}");
            prev = r;
        }

        // Screenshot asymptotic shoulder stays strictly monotonic even far past 12.5× SDR white
        // without darkening SDR midtones <= 0.80.
        let shot_hdr = HdrTonemapParams::for_screenshot_peak(2.5, 4.0);
        let [at_mid, _, _] = tonemap_scrgb_to_linear_sdr([0.5 * 2.5; 3], shot_hdr);
        assert!((at_mid - 0.5).abs() < 1e-6);
        let [at_4x, _, _] = tonemap_scrgb_to_linear_sdr([4.0 * 2.5; 3], shot_hdr);
        let [at_20x, _, _] = tonemap_scrgb_to_linear_sdr([20.0 * 2.5; 3], shot_hdr);
        assert!(at_4x > 0.95 && at_20x > at_4x && at_20x < 1.0);

        // Pure SDR screenshot on HDR monitor keeps knee = 1.0 (exact #FFFFFF = 255).
        let shot_sdr = HdrTonemapParams::for_screenshot_peak(2.5, 1.001);
        assert_eq!(shot_sdr.knee, 1.0);
        assert_eq!(
            scrgb_to_bgra8([2.5, 2.5, 2.5], shot_sdr),
            [255, 255, 255, 255]
        );
    }

    fn make_fp16_buffer(w: usize, h: usize, fill: [f32; 3]) -> Vec<u8> {
        let mut buf = Vec::with_capacity(w * h * 8);
        let px = [
            f32_to_f16(fill[0]).to_le_bytes(),
            f32_to_f16(fill[1]).to_le_bytes(),
            f32_to_f16(fill[2]).to_le_bytes(),
            f32_to_f16(1.0).to_le_bytes(),
        ];
        for _ in 0..(w * h) {
            for ch in px {
                buf.extend_from_slice(&ch);
            }
        }
        buf
    }

    fn set_fp16_pixel(buf: &mut [u8], w: usize, x: usize, y: usize, rgb: [f32; 3]) {
        let off = (y * w + x) * 8;
        buf[off..off + 2].copy_from_slice(&f32_to_f16(rgb[0]).to_le_bytes());
        buf[off + 2..off + 4].copy_from_slice(&f32_to_f16(rgb[1]).to_le_bytes());
        buf[off + 4..off + 6].copy_from_slice(&f32_to_f16(rgb[2]).to_le_bytes());
    }

    #[test]
    fn peak_estimator_detects_small_coherent_highlights_and_ignores_single_pixel_outliers() {
        let (w, h) = (600, 600);
        // Pure SDR white desktop (2.5 linear at sdr_white_scale = 2.5) + one isolated 10× hot pixel.
        let mut outlier = make_fp16_buffer(w, h, [2.5, 2.5, 2.5]);
        set_fp16_pixel(&mut outlier, w, 100, 100, [25.0, 25.0, 25.0]);
        let outlier_peak = estimate_fp16_normalized_peak(&outlier, w * 8, w, h, 2.5);
        assert!(
            outlier_peak <= SCREENSHOT_HDR_PEAK_THRESHOLD,
            "isolated 1px outlier should not trigger HDR shoulder (peak={outlier_peak})"
        );

        // Small 8×8 HDR patch (only 0.017% of pixels — would be discarded by p99.95).
        let mut patch = make_fp16_buffer(w, h, [1.25, 1.25, 1.25]);
        for y in 200..208 {
            for x in 200..208 {
                set_fp16_pixel(&mut patch, w, x, y, [10.0, 10.0, 10.0]);
            }
        }
        let patch_peak = estimate_fp16_normalized_peak(&patch, w * 8, w, h, 2.5);
        assert!(
            patch_peak >= 3.9,
            "small 8x8 HDR highlight must be detected (peak={patch_peak})"
        );

        // Thin 2px-tall bright HDR line.
        let mut line = make_fp16_buffer(w, h, [1.25, 1.25, 1.25]);
        for y in 300..302 {
            for x in 100..260 {
                set_fp16_pixel(&mut line, w, x, y, [7.5, 7.5, 7.5]);
            }
        }
        let line_peak = estimate_fp16_normalized_peak(&line, w * 8, w, h, 2.5);
        assert!(
            line_peak >= 2.9,
            "thin 2px HDR highlight line must be detected (peak={line_peak})"
        );
    }

    #[test]
    fn cloned_display_paths_preserve_highest_priority_entry_and_legacy_acm_is_not_hdr() {
        let mut map = HashMap::new();
        record_priority_device_color(&mut map, r"\\.\DISPLAY1".into(), true, 2.5);
        record_priority_device_color(&mut map, r"\\.\DISPLAY1".into(), false, 1.0);
        assert_eq!(map.get(r"\\.\DISPLAY1"), Some(&(true, 2.5)));

        // Legacy fallback: ACM/WCG (wide_color_enforced = true) or unconfirmed 80-nit SDR white
        // must not be misclassified as HDR.
        assert!(!resolve_legacy_hdr_state(true, true, None, Some(1000)));
        assert!(!resolve_legacy_hdr_state(true, false, None, Some(1000)));
        assert!(!resolve_legacy_hdr_state(true, false, Some(false), Some(2500)));
        assert!(resolve_legacy_hdr_state(true, false, Some(true), Some(1000)));
        assert!(resolve_legacy_hdr_state(true, false, None, Some(2500)));
    }

    #[test]
    fn fp16_row_conversion_handles_hdr_scale_accurately() {
        let mid_lin = srgb_u8_to_linear(128) * 2.5;
        let row_u16 = [
            f32_to_f16(2.5),
            f32_to_f16(mid_lin),
            f32_to_f16(0.0),
            f32_to_f16(1.0),
        ];
        let mut dst = [0u8; 4];
        convert_fp16_row_to_bgra8(&row_u16, &mut dst, HdrTonemapParams::exact_sdr(2.5));
        assert_eq!(dst[0], 0);
        assert!((dst[1] as i32 - 128).abs() <= 1, "g={}", dst[1]);
        assert_eq!(dst[2], 255);
        assert_eq!(dst[3], 255);
    }

    #[test]
    fn query_monitor_color_infos_returns_valid_scale_factors() {
        let infos = query_monitor_color_infos();
        for m in &infos {
            assert!(m.sdr_white_scale >= 1.0 && m.sdr_white_scale <= MAX_SDR_WHITE_SCALE);
            if !m.is_hdr {
                assert_eq!(m.sdr_white_scale, 1.0);
            }
            eprintln!(
                "Monitor {} ({}x{} at {},{}): hdr={} sdr_white_scale={:.2}",
                m.device_name, m.rect.width, m.rect.height, m.rect.x, m.rect.y, m.is_hdr, m.sdr_white_scale
            );
        }
    }

    #[test]
    fn capture_virtual_screen_handles_active_hdr_monitors_cleanly() {
        // Match `main.rs` Per-Monitor V2 DPI awareness so WGC physical frame size matches monitor rects.
        unsafe {
            let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
                windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            );
        }
        let t0 = Instant::now();
        let cap = crate::capture::capture_virtual_screen().expect("capture_virtual_screen");
        let elapsed = t0.elapsed();
        assert!(cap.width > 0 && cap.height > 0);
        assert_eq!(cap.bgra.len(), (cap.width as usize) * (cap.height as usize) * 4);
        // Cropping any active monitor produces opaque RGBA pixels (GDI leaves the unused X byte as
        // 0 on SDR/dead-space regions, while `crop_to_rgba` and HDR WGC replacement emit alpha 255).
        for mon in query_monitor_color_infos() {
            let sample = ScreenRect {
                x: mon.rect.x,
                y: mon.rect.y,
                width: mon.rect.width.min(64),
                height: mon.rect.height.min(64),
            };
            let cropped = cap.crop_to_rgba(sample).expect("crop monitor sample");
            for px in cropped.rgba.as_chunks::<4>().0 {
                assert_eq!(px[3], 255, "cropped monitor pixel must be opaque");
            }
            if mon.is_hdr {
                let dst_x = (mon.rect.x - cap.origin_x) as usize;
                let dst_y = (mon.rect.y - cap.origin_y) as usize;
                let off = (dst_y * cap.width as usize + dst_x) * 4;
                assert_eq!(
                    cap.bgra[off + 3],
                    255,
                    "HDR monitor region should have opaque alpha written by FP16 replacement"
                );
            }
        }
        eprintln!(
            "capture_virtual_screen OK: {}x{} in {:?}",
            cap.width, cap.height, elapsed
        );
    }
}
