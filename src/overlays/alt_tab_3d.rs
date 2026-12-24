use crate::config::AppConfig;
use crate::gfx::dcomp::{
    rect_f, wide_null, CompositionSurface, FontWeight, GfxContext, SurfaceRole, TextAlign,
    ThemeTokens,
};
use crate::gfx::spring::Spring;
use crate::shell::icons::RawIcon;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use windows::core::{s, Interface, PCSTR, Result};
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{
    Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::{BOOL, HMODULE, HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT,
    D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap1, ID2D1Factory1, ID2D1RenderTarget,
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES,
    D2D1_BUFFER_PRECISION_8BPC_UNORM, D2D1_COLOR_INTERPOLATION_MODE_PREMULTIPLIED,
    D2D1_COLOR_SPACE_SRGB, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_GAMMA_2_2, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
    D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT,
};
use windows::Win32::Graphics::Direct3D::Fxc::{D3DCompile, D3DCOMPILE_OPTIMIZATION_LEVEL3};
use windows::Win32::Graphics::Direct3D::{
    ID3DBlob, D3D11_SRV_DIMENSION_TEXTURE2D, D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0,
    D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11BlendState, ID3D11Buffer, ID3D11DepthStencilState, ID3D11Device,
    ID3D11DeviceContext, ID3D11PixelShader, ID3D11RasterizerState, ID3D11RenderTargetView,
    ID3D11SamplerState, ID3D11ShaderResourceView, ID3D11Texture2D, ID3D11VertexShader,
    D3D11_BIND_CONSTANT_BUFFER, D3D11_BIND_SHADER_RESOURCE, D3D11_BLEND_DESC,
    D3D11_BLEND_INV_SRC_ALPHA, D3D11_BLEND_ONE, D3D11_BLEND_OP_ADD, D3D11_BUFFER_DESC,
    D3D11_COLOR_WRITE_ENABLE_ALL, D3D11_COMPARISON_NEVER, D3D11_CPU_ACCESS_READ,
    D3D11_CPU_ACCESS_WRITE, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CULL_NONE,
    D3D11_DEPTH_STENCIL_DESC, D3D11_FILL_SOLID, D3D11_FILTER_MIN_MAG_MIP_LINEAR,
    D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ, D3D11_MAP_WRITE_DISCARD, D3D11_RASTERIZER_DESC,
    D3D11_RENDER_TARGET_BLEND_DESC, D3D11_SAMPLER_DESC, D3D11_SDK_VERSION,
    D3D11_SHADER_RESOURCE_VIEW_DESC, D3D11_SHADER_RESOURCE_VIEW_DESC_0, D3D11_SUBRESOURCE_DATA,
    D3D11_TEX2D_SRV, D3D11_TEXTURE2D_DESC, D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_USAGE_DYNAMIC,
    D3D11_USAGE_IMMUTABLE, D3D11_USAGE_STAGING, D3D11_VIEWPORT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleBitmap, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject,
    GdiFlush, GetDC, ReleaseDC, SelectObject, SetBrushOrgEx, SetStretchBltMode, StretchBlt,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HALFTONE, HDC, SRCCOPY,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
    WICBitmapCacheOnLoad,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsHungAppWindow, IsIconic, IsWindow};

pub const MAX_ALT_TAB_CARDS: usize = 16;
pub const FALLBACK_CARD_W: u32 = 640;
pub const FALLBACK_CARD_H: u32 = 400;

const ALT_TAB_3D_HLSL: &str = include_str!("../gfx/shaders/alt_tab_3d.hlsl");
const PW_RENDERFULLCONTENT: u32 = 0x0000_0002;
const MAX_CAPTURE_W: i32 = 1120;
const MAX_CAPTURE_H: i32 = 700;
const DEFAULT_CARD_ASPECT: f32 = 1.6;
const FOV_Y_RAD: f32 = 0.76; // ~43.5 deg
const CAM_DIST: f32 = 2.68;
const CARD_H_WORLD: f32 = 1.04;

#[link(name = "user32")]
extern "system" {
    fn PrintWindow(hwnd: HWND, hdcblt: HDC, nflags: u32) -> BOOL;
}

#[derive(Clone)]
pub struct AltTabWindowEntry {
    pub hwnd: HWND,
    pub title: String,
    pub app_name: String,
    pub exe_path: String,
    pub icon: Option<RawIcon>,
    pub is_iconic: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CardPose3D {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub yaw_rad: f32,
    pub scale: f32,
    pub brightness: f32,
    pub focus: f32,
    pub alpha: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct CardCB {
    mvp: [[f32; 4]; 4],
    params0: [f32; 4],
    params1: [f32; 4],
    params2: [f32; 4],
}

struct CapturedCard {
    hwnd: HWND,
    title: String,
    app_name: String,
    srv: Option<ID3D11ShaderResourceView>,
    icon_bmp: Option<ID2D1Bitmap1>,
    icon_raw: Option<RawIcon>,
    is_iconic: bool,
    is_fallback: bool,
    card_aspect: f32,
}

pub struct AltTab3DView {
    surface: CompositionSurface,
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    cbuf: ID3D11Buffer,
    sampler: ID3D11SamplerState,
    blend_state: ID3D11BlendState,
    raster_state: ID3D11RasterizerState,
    depth_state: ID3D11DepthStencilState,
    scroll_spring: Spring,
    open_fade: Spring,
    selected_idx: usize,
    hovered_idx: Option<usize>,
    cards: Vec<CapturedCard>,
    fmt_title: IDWriteTextFormat,
    fmt_app: IDWriteTextFormat,
    fmt_counter: IDWriteTextFormat,
    last_theme_liquid: Option<bool>,
    last_card_scale: f32,
    last_tilt_deg: f32,
}

// ============================================================================
// Pure 3D Math & Painter's Order
// ============================================================================

/// Left-handed Direct3D perspective projection matrix (`z_ndc` in `[0, 1]`).
pub fn perspective_matrix(fov_y_rad: f32, aspect: f32, near: f32, far: f32) -> [[f32; 4]; 4] {
    let f = 1.0 / (fov_y_rad * 0.5).tan();
    let safe_aspect = aspect.max(0.01);
    let q = far / (far - near);
    [
        [f / safe_aspect, 0.0, 0.0, 0.0],
        [0.0, f, 0.0, 0.0],
        [0.0, 0.0, q, -near * q],
        [0.0, 0.0, 1.0, 0.0],
    ]
}

fn mat4_mul(a: &[[f32; 4]; 4], b: &[[f32; 4]; 4]) -> [[f32; 4]; 4] {
    let mut out = [[0.0f32; 4]; 4];
    for r in 0..4 {
        for c in 0..4 {
            out[r][c] = a[r][0] * b[0][c]
                + a[r][1] * b[1][c]
                + a[r][2] * b[2][c]
                + a[r][3] * b[3][c];
        }
    }
    out
}

fn mat4_mul_vec4(m: &[[f32; 4]; 4], v: [f32; 4]) -> [f32; 4] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2] + m[0][3] * v[3],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2] + m[1][3] * v[3],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2] + m[2][3] * v[3],
        m[3][0] * v[0] + m[3][1] * v[1] + m[3][2] * v[2] + m[3][3] * v[3],
    ]
}

fn effective_cam_dist(vp_aspect: f32) -> f32 {
    if vp_aspect < 1.15 {
        CAM_DIST * (1.15 / vp_aspect.max(0.35))
    } else {
        CAM_DIST
    }
}

fn build_card_mvp(
    pose: &CardPose3D,
    vp_aspect: f32,
    card_w_world: f32,
    card_h_world: f32,
    y_offset: f32,
) -> [[f32; 4]; 4] {
    let sx = card_w_world * pose.scale;
    let sy = card_h_world * pose.scale;
    let cos_y = pose.yaw_rad.cos();
    let sin_y = pose.yaw_rad.sin();
    let cam_dist = effective_cam_dist(vp_aspect);

    // Model * View (camera at (0, 0, -cam_dist) looking along +Z)
    let mv = [
        [cos_y * sx, 0.0, sin_y, pose.x],
        [0.0, sy, 0.0, pose.y + y_offset],
        [-sin_y * sx, 0.0, cos_y, pose.z + cam_dist],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let proj = perspective_matrix(FOV_Y_RAD, vp_aspect, 0.1, 32.0);
    mat4_mul(&proj, &mv)
}

/// Computes the Curved Cinema Wall 3D pose for a card at `rel_offset = card_idx - scroll_pos`
/// with configurable maximum side-card tilt angle (`0.0..=60.0` degrees).
pub fn card_coverflow_pose_with_tilt(
    rel_offset: f32,
    card_aspect: f32,
    max_yaw_deg: f32,
) -> CardPose3D {
    let abs_rel = rel_offset.abs();
    if abs_rel < 1e-5 {
        return CardPose3D {
            x: 0.0,
            y: 0.10,
            z: 0.0,
            yaw_rad: 0.0,
            scale: 1.0,
            brightness: 1.0,
            focus: 1.0,
            alpha: 1.0,
        };
    }

    let sign = rel_offset.signum();
    let side_blend = (abs_rel * 1.4).clamp(0.0, 1.0);
    let tilt_deg = max_yaw_deg.clamp(0.0, 60.0);
    let max_yaw_rad = tilt_deg.to_radians();
    // Concave inward arc: inner edge closer to camera, outer edge curves smoothly back
    let yaw_rad =
        -sign * max_yaw_rad * side_blend * (0.72 + 0.28 * (abs_rel - 1.0).clamp(0.0, 1.0));

    // Smoothly interpolate spacing across 0° (Flat Glass) -> 24° (Cinema Wall) -> 60° (Deep Flip 3D)
    let (first_mult, space_mult) = if tilt_deg <= 24.0 {
        let t = tilt_deg / 24.0;
        (0.94 + (0.88 - 0.94) * t, 0.62 + (0.54 - 0.62) * t)
    } else {
        let t = (tilt_deg - 24.0) / (60.0 - 24.0);
        (0.88 + (0.72 - 0.88) * t, 0.54 + (0.34 - 0.54) * t)
    };
    let safe_aspect = card_aspect.clamp(1.0, 2.4);
    let first_step = first_mult * safe_aspect;
    let spacing = space_mult * safe_aspect;
    let x = if abs_rel <= 1.0 {
        rel_offset * first_step
    } else {
        sign * (first_step + (abs_rel - 1.0) * spacing)
    };

    let z = side_blend * (0.34 + 0.16 * abs_rel);
    let scale = (1.0 - 0.08 * side_blend - 0.04 * (abs_rel - 1.0).clamp(0.0, 2.0)).max(0.54);
    let brightness = if abs_rel <= 1.0 {
        1.0 - 0.20 * abs_rel
    } else if abs_rel <= 2.0 {
        0.80 - 0.22 * (abs_rel - 1.0)
    } else {
        0.58 - 0.16 * (abs_rel - 2.0).clamp(0.0, 1.0)
    };
    let focus = (1.0 - abs_rel * 2.5).clamp(0.0, 1.0);
    let alpha = if abs_rel <= 4.2 {
        1.0
    } else {
        (1.0 - (abs_rel - 4.2) / 1.2).clamp(0.0, 1.0)
    };

    CardPose3D {
        x,
        y: 0.10,
        z,
        yaw_rad,
        scale,
        brightness,
        focus,
        alpha,
    }
}

/// Computes the Curved Cinema Wall 3D pose for a card at `rel_offset = card_idx - scroll_pos` (24 deg default tilt).
pub fn card_coverflow_pose(rel_offset: f32, card_aspect: f32) -> CardPose3D {
    card_coverflow_pose_with_tilt(rel_offset, card_aspect, 24.0)
}

/// Returns card indices sorted back-to-front (outermost first, focused center last).
pub fn painter_order_indices(count: usize, scroll_pos: f32) -> Vec<usize> {
    let mut indices: Vec<usize> = (0..count).collect();
    indices.sort_by(|&a, &b| {
        let da = (a as f32 - scroll_pos).abs();
        let db = (b as f32 - scroll_pos).abs();
        db.total_cmp(&da).then_with(|| a.cmp(&b))
    });
    indices
}

/// Projects the 4 corners of a tilted 3D card into 2D viewport coordinates.
pub fn project_card_quad(
    pose: &CardPose3D,
    vp_w: f32,
    vp_h: f32,
    card_w_world: f32,
    card_h_world: f32,
) -> [(f32, f32); 4] {
    let safe_w = vp_w.max(1.0);
    let safe_h = vp_h.max(1.0);
    let mvp = build_card_mvp(pose, safe_w / safe_h, card_w_world, card_h_world, 0.0);

    let corners = [
        [-0.5, 0.5, 0.0, 1.0],
        [0.5, 0.5, 0.0, 1.0],
        [0.5, -0.5, 0.0, 1.0],
        [-0.5, -0.5, 0.0, 1.0],
    ];

    let mut out = [(0.0f32, 0.0f32); 4];
    for (i, c) in corners.into_iter().enumerate() {
        let clip = mat4_mul_vec4(&mvp, c);
        let w = clip[3].abs().max(0.001);
        let ndc_x = clip[0] / w;
        let ndc_y = clip[1] / w;
        out[i] = ((ndc_x * 0.5 + 0.5) * safe_w, (0.5 - ndc_y * 0.5) * safe_h);
    }
    out
}

/// Returns true when `pt` lies inside or on the edges of the convex 2D quad `corners`.
pub fn point_in_quad(pt: (f32, f32), corners: [(f32, f32); 4]) -> bool {
    let mut has_pos = false;
    let mut has_neg = false;
    for i in 0..4 {
        let a = corners[i];
        let b = corners[(i + 1) % 4];
        let cross = (b.0 - a.0) * (pt.1 - a.1) - (b.1 - a.1) * (pt.0 - a.0);
        if cross > 0.0 {
            has_pos = true;
        } else if cross < 0.0 {
            has_neg = true;
        }
        if has_pos && has_neg {
            return false;
        }
    }
    true
}

/// Projects the 4 corners of a tilted 3D card into an axis-aligned 2D bounding rect.
pub fn project_card_bounds(
    pose: &CardPose3D,
    vp_w: f32,
    vp_h: f32,
    card_w_world: f32,
    card_h_world: f32,
) -> D2D_RECT_F {
    let quad = project_card_quad(pose, vp_w, vp_h, card_w_world, card_h_world);

    let mut min_x = f32::MAX;
    let mut min_y = f32::MAX;
    let mut max_x = f32::MIN;
    let mut max_y = f32::MIN;

    for (sx, sy) in quad {
        min_x = min_x.min(sx);
        min_y = min_y.min(sy);
        max_x = max_x.max(sx);
        max_y = max_y.max(sy);
    }

    D2D_RECT_F {
        left: min_x,
        top: min_y,
        right: max_x,
        bottom: max_y,
    }
}

// ============================================================================
// D3D11 Shader Compilation & Window Capture
// ============================================================================

unsafe fn compile_shader(source: &str, entry: PCSTR, target: PCSTR) -> Result<ID3DBlob> {
    let mut code = None;
    let mut _errors = None;
    D3DCompile(
        source.as_ptr() as *const _,
        source.len(),
        PCSTR::null(),
        None,
        None,
        entry,
        target,
        D3DCOMPILE_OPTIMIZATION_LEVEL3,
        0,
        &mut code,
        Some(&mut _errors),
    )?;
    Ok(code.unwrap())
}

fn extract_icon_dominant_color(icon: Option<&RawIcon>) -> (f32, f32, f32) {
    let Some(ic) = icon else {
        return (0.70, 0.74, 0.82);
    };
    let mut sum_r = 0.0_f64;
    let mut sum_g = 0.0_f64;
    let mut sum_b = 0.0_f64;
    let mut total_w = 0.0_f64;
    for px in ic.bgra.as_chunks::<4>().0 {
        let a = px[3] as f64 / 255.0;
        if a < 0.25 {
            continue;
        }
        // Un-premultiply
        let b = (px[0] as f64 / 255.0 / a).clamp(0.0, 1.0);
        let g = (px[1] as f64 / 255.0 / a).clamp(0.0, 1.0);
        let r = (px[2] as f64 / 255.0 / a).clamp(0.0, 1.0);
        let max_c = r.max(g).max(b);
        let min_c = r.min(g).min(b);
        let sat = max_c - min_c;
        // Prefer chromatic pixels over pure dark/white background pixels
        if max_c < 0.14 {
            continue;
        }
        let weight = a * (0.25 + sat * 2.5);
        sum_r += r * weight;
        sum_g += g * weight;
        sum_b += b * weight;
        total_w += weight;
    }
    if total_w <= 1e-3 {
        return (0.70, 0.74, 0.82);
    }
    (
        (sum_r / total_w) as f32,
        (sum_g / total_w) as f32,
        (sum_b / total_w) as f32,
    )
}

unsafe fn create_fallback_text_formats(
    dwrite: &IDWriteFactory,
) -> Result<(IDWriteTextFormat, IDWriteTextFormat)> {
    let font = wide_null("Segoe UI Variable Text");
    let locale = wide_null("en-US");
    let trimming = DWRITE_TRIMMING {
        granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
        delimiter: 0,
        delimiterCount: 0,
    };
    let ellipsis = dwrite.CreateEllipsisTrimmingSign(
        &dwrite.CreateTextFormat(
            windows::core::PCWSTR(font.as_ptr()),
            None,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            22.0,
            windows::core::PCWSTR(locale.as_ptr()),
        )?,
    )?;

    let fmt_app = dwrite.CreateTextFormat(
        windows::core::PCWSTR(font.as_ptr()),
        None,
        DWRITE_FONT_WEIGHT_SEMI_BOLD,
        DWRITE_FONT_STYLE_NORMAL,
        DWRITE_FONT_STRETCH_NORMAL,
        22.0,
        windows::core::PCWSTR(locale.as_ptr()),
    )?;
    fmt_app.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
    fmt_app.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
    fmt_app.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
    fmt_app.SetTrimming(&trimming, &ellipsis)?;

    let fmt_sub = dwrite.CreateTextFormat(
        windows::core::PCWSTR(font.as_ptr()),
        None,
        DWRITE_FONT_WEIGHT_NORMAL,
        DWRITE_FONT_STYLE_NORMAL,
        DWRITE_FONT_STRETCH_NORMAL,
        14.0,
        windows::core::PCWSTR(locale.as_ptr()),
    )?;
    fmt_sub.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
    fmt_sub.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
    fmt_sub.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
    fmt_sub.SetTrimming(&trimming, &ellipsis)?;

    Ok((fmt_app, fmt_sub))
}

struct FallbackBakeCtx<'a> {
    d2d_factory: &'a ID2D1Factory1,
    wic: &'a IWICImagingFactory,
    fmt_app: &'a IDWriteTextFormat,
    fmt_sub: &'a IDWriteTextFormat,
}

unsafe fn bake_fallback_card_with_ctx(
    ctx: &FallbackBakeCtx<'_>,
    app_name: &str,
    subtitle: &str,
    icon: Option<&RawIcon>,
    is_iconic: bool,
    is_liquid_glass: bool,
) -> Result<(u32, u32, Vec<u8>)> {
    let w = FALLBACK_CARD_W;
    let h = FALLBACK_CARD_H;
    let wf = w as f32;
    let hf = h as f32;

    let wic_bmp = ctx
        .wic
        .CreateBitmap(w, h, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;
    let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
        r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
        ..Default::default()
    };
    let rt: ID2D1RenderTarget = ctx
        .d2d_factory
        .CreateWicBitmapRenderTarget(&wic_bmp, &rt_props)?;

    // 1) Theme-aware vertical gradient (Liquid Glass crystal-slate vs Smoked Obsidian)
    let bg_stops = if is_liquid_glass {
        [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: D2D1_COLOR_F {
                    r: 28.0 / 255.0,
                    g: 34.0 / 255.0,
                    b: 48.0 / 255.0,
                    a: 1.0,
                },
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: D2D1_COLOR_F {
                    r: 18.0 / 255.0,
                    g: 22.0 / 255.0,
                    b: 32.0 / 255.0,
                    a: 1.0,
                },
            },
        ]
    } else {
        [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: D2D1_COLOR_F {
                    r: 0.0823,
                    g: 0.0902,
                    b: 0.1098,
                    a: 1.0,
                },
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: D2D1_COLOR_F {
                    r: 0.0471,
                    g: 0.0510,
                    b: 0.0667,
                    a: 1.0,
                },
            },
        ]
    };
    let bg_stop_coll =
        rt.CreateGradientStopCollection(&bg_stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
    let bg_brush = rt.CreateLinearGradientBrush(
        &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
            startPoint: D2D_POINT_2F { x: 0.0, y: 0.0 },
            endPoint: D2D_POINT_2F { x: 0.0, y: hf },
        },
        None,
        &bg_stop_coll,
    )?;

    // 2) Subtle radial ambient tint from app icon's dominant color
    let (tr, tg, tb) = extract_icon_dominant_color(icon);
    let glow_alpha = if is_liquid_glass { 0.18 } else { 0.14 };
    let glow_stops = [
        D2D1_GRADIENT_STOP {
            position: 0.0,
            color: D2D1_COLOR_F {
                r: tr,
                g: tg,
                b: tb,
                a: glow_alpha,
            },
        },
        D2D1_GRADIENT_STOP {
            position: 1.0,
            color: D2D1_COLOR_F {
                r: tr,
                g: tg,
                b: tb,
                a: 0.0,
            },
        },
    ];
    let glow_stop_coll =
        rt.CreateGradientStopCollection(&glow_stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
    let center_x = wf * 0.5;
    let icon_cy = 152.0_f32;
    let glow_brush = rt.CreateRadialGradientBrush(
        &D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
            center: D2D_POINT_2F {
                x: center_x,
                y: icon_cy,
            },
            gradientOriginOffset: D2D_POINT_2F { x: 0.0, y: 0.0 },
            radiusX: 168.0,
            radiusY: 168.0,
        },
        None,
        &glow_stop_coll,
    )?;

    let well_fill = rt.CreateSolidColorBrush(
        &D2D1_COLOR_F {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: if is_liquid_glass { 0.14 } else { 0.06 },
        },
        None,
    )?;
    let well_ring = rt.CreateSolidColorBrush(
        &D2D1_COLOR_F {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: if is_liquid_glass { 0.28 } else { 0.14 },
        },
        None,
    )?;
    let title_brush = rt.CreateSolidColorBrush(
        &D2D1_COLOR_F {
            r: if is_liquid_glass { 1.0 } else { 0.96 },
            g: if is_liquid_glass { 1.0 } else { 0.97 },
            b: if is_liquid_glass { 1.0 } else { 0.985 },
            a: 1.0,
        },
        None,
    )?;
    let sub_brush = rt.CreateSolidColorBrush(
        &D2D1_COLOR_F {
            r: if is_liquid_glass { 0.78 } else { 0.62 },
            g: if is_liquid_glass { 0.83 } else { 0.64 },
            b: if is_liquid_glass { 0.91 } else { 0.69 },
            a: if is_liquid_glass { 0.92 } else { 0.88 },
        },
        None,
    )?;

    rt.BeginDraw();
    rt.FillRectangle(&rect_f(0.0, 0.0, wf, hf), &bg_brush);

    if is_liquid_glass {
        // Top specular highlight strip for frosted crystal glass
        let sheen_stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 0.16,
                },
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 0.0,
                },
            },
        ];
        if let Ok(sheen_coll) =
            rt.CreateGradientStopCollection(&sheen_stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
        {
            if let Ok(sheen_brush) = rt.CreateLinearGradientBrush(
                &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                    startPoint: D2D_POINT_2F { x: 0.0, y: 0.0 },
                    endPoint: D2D_POINT_2F { x: 0.0, y: 72.0 },
                },
                None,
                &sheen_coll,
            ) {
                rt.FillRectangle(&rect_f(0.0, 0.0, wf, 72.0), &sheen_brush);
            }
        }
    }

    let glow_ellipse = D2D1_ELLIPSE {
        point: D2D_POINT_2F {
            x: center_x,
            y: icon_cy,
        },
        radiusX: 168.0,
        radiusY: 168.0,
    };
    rt.FillEllipse(&glow_ellipse, &glow_brush);

    // 3) Soft circular glass well
    let well = D2D1_ELLIPSE {
        point: D2D_POINT_2F {
            x: center_x,
            y: icon_cy,
        },
        radiusX: 54.0,
        radiusY: 54.0,
    };
    rt.FillEllipse(&well, &well_fill);
    rt.DrawEllipse(
        &well,
        &well_ring,
        if is_liquid_glass { 1.2 } else { 1.0 },
        None,
    );

    // 4) Crisp centered high-res app icon (72x72)
    if let Some(ic) = icon {
        if ic.width > 0
            && ic.height > 0
            && ic.bgra.len() == (ic.width as usize) * (ic.height as usize) * 4
        {
            let bmp_props = D2D1_BITMAP_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
            };
            if let Ok(bmp) = rt.CreateBitmap(
                D2D_SIZE_U {
                    width: ic.width,
                    height: ic.height,
                },
                Some(ic.bgra.as_ptr() as *const _),
                ic.width * 4,
                &bmp_props,
            ) {
                let icon_rect = rect_f(center_x - 36.0, icon_cy - 36.0, 72.0, 72.0);
                rt.DrawBitmap(
                    &bmp,
                    Some(&icon_rect),
                    1.0,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
            }
        }
    }

    // 5) Bold centered app name + subtle muted "Minimized" / window subtitle
    let primary_label = if !app_name.is_empty() {
        app_name
    } else if !subtitle.is_empty() {
        subtitle
    } else {
        "Window"
    };
    let title_w = wide_null(primary_label);
    let title_len = title_w.len().saturating_sub(1);
    rt.DrawText(
        &title_w[..title_len],
        ctx.fmt_app,
        &rect_f(48.0, 224.0, wf - 96.0, 32.0),
        &title_brush,
        D2D1_DRAW_TEXT_OPTIONS_CLIP,
        DWRITE_MEASURING_MODE_NATURAL,
    );

    let sub_label = if is_iconic {
        if !subtitle.is_empty() && subtitle != primary_label {
            format!("Minimized · {}", subtitle)
        } else {
            "Minimized".to_string()
        }
    } else if !subtitle.is_empty() && subtitle != primary_label {
        subtitle.to_string()
    } else {
        String::new()
    };
    if !sub_label.is_empty() {
        let sub_w = wide_null(&sub_label);
        let sub_len = sub_w.len().saturating_sub(1);
        rt.DrawText(
            &sub_w[..sub_len],
            ctx.fmt_sub,
            &rect_f(64.0, 258.0, wf - 128.0, 24.0),
            &sub_brush,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
            DWRITE_MEASURING_MODE_NATURAL,
        );
    }

    rt.EndDraw(None, None)?;

    let mut out = vec![0u8; (w as usize) * (h as usize) * 4];
    wic_bmp.CopyPixels(std::ptr::null(), w * 4, &mut out)?;
    for px in out.as_chunks_mut::<4>().0 {
        px[3] = 255;
    }
    Ok((w, h, out))
}

/// Bakes a crisp 640×400 fallback card in premultiplied BGRA (`alpha == 255`) for the given theme.
#[cfg_attr(not(test), allow(dead_code))]
pub fn bake_fallback_card_bgra_themed(
    app_name: &str,
    subtitle: &str,
    icon: Option<&RawIcon>,
    is_iconic: bool,
    is_liquid_glass: bool,
) -> Option<(u32, u32, Vec<u8>)> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let d2d_factory: ID2D1Factory1 =
            D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).ok()?;
        let wic: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;
        let (fmt_app, fmt_sub) = create_fallback_text_formats(&dwrite).ok()?;
        let ctx = FallbackBakeCtx {
            d2d_factory: &d2d_factory,
            wic: &wic,
            fmt_app: &fmt_app,
            fmt_sub: &fmt_sub,
        };
        bake_fallback_card_with_ctx(&ctx, app_name, subtitle, icon, is_iconic, is_liquid_glass)
            .ok()
    }
}

/// Bakes a crisp 640×400 smoked-obsidian fallback card in premultiplied BGRA (`alpha == 255`).
#[cfg_attr(not(test), allow(dead_code))]
pub fn bake_fallback_card_bgra(
    app_name: &str,
    subtitle: &str,
    icon: Option<&RawIcon>,
    is_iconic: bool,
) -> Option<(u32, u32, Vec<u8>)> {
    bake_fallback_card_bgra_themed(app_name, subtitle, icon, is_iconic, false)
}

fn downscale_bgra_crop(
    src: &[u8],
    src_pitch: usize,
    crop_x: u32,
    crop_y: u32,
    crop_w: u32,
    crop_h: u32,
) -> Option<(u32, u32, Vec<u8>)> {
    if crop_w < 8 || crop_h < 8 {
        return None;
    }
    let scale = (MAX_CAPTURE_W as f32 / crop_w as f32)
        .min(MAX_CAPTURE_H as f32 / crop_h as f32)
        .min(1.0);
    let dst_w = ((crop_w as f32 * scale).round() as u32).max(2);
    let dst_h = ((crop_h as f32 * scale).round() as u32).max(2);

    let mut out = vec![0u8; (dst_w as usize) * (dst_h as usize) * 4];
    let mut non_black = 0usize;

    for dy in 0..dst_h {
        let sy = crop_y + ((dy as f32 + 0.5) * crop_h as f32 / dst_h as f32).floor() as u32;
        let sy = sy.min(crop_y + crop_h - 1) as usize;
        let row = &src[sy * src_pitch..];
        for dx in 0..dst_w {
            let sx = crop_x + ((dx as f32 + 0.5) * crop_w as f32 / dst_w as f32).floor() as u32;
            let sx = sx.min(crop_x + crop_w - 1) as usize;
            let si = sx * 4;
            let di = ((dy * dst_w + dx) as usize) * 4;
            let b = row[si];
            let g = row[si + 1];
            let r = row[si + 2];
            if b > 4 || g > 4 || r > 4 {
                non_black += 1;
            }
            out[di] = b;
            out[di + 1] = g;
            out[di + 2] = r;
            out[di + 3] = 255;
        }
    }

    if non_black == 0 {
        None
    } else {
        Some((dst_w, dst_h, out))
    }
}

struct RoInitGuard {
    should_uninit: bool,
}

impl RoInitGuard {
    unsafe fn new() -> Self {
        let should_uninit = RoInitialize(RO_INIT_MULTITHREADED).is_ok();
        Self { should_uninit }
    }
}

impl Drop for RoInitGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe { RoUninitialize() };
        }
    }
}

struct WgcCaptureGuard {
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    token: Option<windows::Foundation::EventRegistrationToken>,
}

impl Drop for WgcCaptureGuard {
    fn drop(&mut self) {
        if let Some(tok) = self.token.take() {
            let _ = self.pool.RemoveFrameArrived(tok);
        }
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

/// Returns `true` when the interior client region of a captured BGRA bitmap looks complete
/// (neither blank/black nor a uniform chrome-only fill such as GPU/DComp windows under PrintWindow).
pub fn print_window_interior_is_valid(w: u32, h: u32, bgra: &[u8]) -> bool {
    if w == 0 || h == 0 || bgra.len() != (w as usize) * (h as usize) * 4 {
        return false;
    }
    let (x0, x1, y0, y1) = if h > 96 && w > 48 {
        (12, w - 12, 40, h - 12)
    } else {
        (0, w, 0, h)
    };
    let ref_idx = ((y0 as usize) * (w as usize) + (x0 as usize)) * 4;
    let ref_b = bgra[ref_idx] as i16;
    let ref_g = bgra[ref_idx + 1] as i16;
    let ref_r = bgra[ref_idx + 2] as i16;

    let mut total = 0usize;
    let mut non_black = 0usize;
    let mut matching_ref = 0usize;
    for y in y0..y1 {
        let row_base = (y as usize) * (w as usize) * 4;
        for x in x0..x1 {
            let i = row_base + (x as usize) * 4;
            let b = bgra[i];
            let g = bgra[i + 1];
            let r = bgra[i + 2];
            total += 1;
            if b > 4 || g > 4 || r > 4 {
                non_black += 1;
            }
            if (b as i16 - ref_b).abs() <= 2
                && (g as i16 - ref_g).abs() <= 2
                && (r as i16 - ref_r).abs() <= 2
            {
                matching_ref += 1;
            }
        }
    }

    if total == 0 {
        return false;
    }
    let uniform_interior = matching_ref * 1000 > total * 997;
    let blank_interior = non_black * 200 < total;
    !uniform_interior && !blank_interior
}

fn capture_window_wgc(
    hwnd: HWND,
    win_rect: RECT,
    ext_rect: Option<RECT>,
    cancel: &AtomicBool,
) -> Option<(u32, u32, Vec<u8>)> {
    if cancel.load(Ordering::Acquire) {
        return None;
    }
    unsafe {
        let _ro_guard = RoInitGuard::new();
        if !GraphicsCaptureSession::IsSupported().unwrap_or(false) {
            return None;
        }
        let interop: IGraphicsCaptureItemInterop =
            windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>().ok()?;
        let item: GraphicsCaptureItem = interop.CreateForWindow(hwnd).ok()?;
        let item_size = item.Size().ok()?;
        if item_size.Width <= 8 || item_size.Height <= 8 {
            return None;
        }

        let mut d3d_dev = None;
        let mut d3d_ctx = None;
        let levels = [D3D_FEATURE_LEVEL_11_0];
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&levels),
            D3D11_SDK_VERSION,
            Some(&mut d3d_dev),
            None,
            Some(&mut d3d_ctx),
        )
        .ok()?;
        let d3d_dev = d3d_dev?;
        let d3d_ctx = d3d_ctx?;
        let dxgi_dev: IDXGIDevice = d3d_dev.cast().ok()?;
        let inspectable = CreateDirect3D11DeviceFromDXGIDevice(&dxgi_dev).ok()?;
        let winrt_dev: IDirect3DDevice = inspectable.cast().ok()?;

        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &winrt_dev,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            1,
            item_size,
        )
        .ok()?;
        let session = match pool.CreateCaptureSession(&item) {
            Ok(s) => s,
            Err(_) => {
                let _ = pool.Close();
                return None;
            }
        };
        let mut wgc_guard = WgcCaptureGuard {
            pool,
            session,
            token: None,
        };
        let _ = wgc_guard.session.SetIsBorderRequired(false);
        let _ = wgc_guard.session.SetIsCursorCaptureEnabled(false);

        let (tx, rx) = mpsc::sync_channel::<()>(1);
        let token = wgc_guard
            .pool
            .FrameArrived(&TypedEventHandler::new(
                move |_sender: &Option<Direct3D11CaptureFramePool>, _| {
                    let _ = tx.try_send(());
                    Ok(())
                },
            ))
            .ok()?;
        wgc_guard.token = Some(token);

        if cancel.load(Ordering::Acquire) || wgc_guard.session.StartCapture().is_err() {
            return None;
        }

        let deadline = Instant::now() + Duration::from_millis(160);
        let mut got_frame = false;
        while Instant::now() < deadline {
            if cancel.load(Ordering::Acquire) {
                return None;
            }
            let rem = deadline.saturating_duration_since(Instant::now());
            match rx.recv_timeout(rem.min(Duration::from_millis(15))) {
                Ok(()) => {
                    got_frame = true;
                    break;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        if !got_frame || cancel.load(Ordering::Acquire) {
            return None;
        }

        let frame = wgc_guard.pool.TryGetNextFrame().ok()?;
        let content_size = frame.ContentSize().ok()?;
        let surface = frame.Surface().ok()?;
        let access: IDirect3DDxgiInterfaceAccess = surface.cast().ok()?;
        let src_tex: ID3D11Texture2D = access.GetInterface().ok()?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        src_tex.GetDesc(&mut desc);
        let eff_w = desc.Width.min(content_size.Width.max(1) as u32);
        let eff_h = desc.Height.min(content_size.Height.max(1) as u32);
        if eff_w <= 8 || eff_h <= 8 {
            return None;
        }

        let staging_desc = D3D11_TEXTURE2D_DESC {
            Width: desc.Width,
            Height: desc.Height,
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
        let mut staging = None;
        d3d_dev
            .CreateTexture2D(&staging_desc, None, Some(&mut staging))
            .ok()?;
        let staging = staging?;
        d3d_ctx.CopyResource(&staging, &src_tex);

        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        d3d_ctx
            .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
            .ok()?;
        let pitch = mapped.RowPitch as usize;
        let slice = std::slice::from_raw_parts(
            mapped.pData as *const u8,
            pitch * desc.Height as usize,
        );

        // Crop invisible DWM shadow borders if WGC captured full GetWindowRect
        let (cx, cy, cw, ch) = if let Some(ext) = ext_rect {
            let win_w = (win_rect.right - win_rect.left).max(1) as u32;
            let win_h = (win_rect.bottom - win_rect.top).max(1) as u32;
            if (eff_w as i32 - win_w as i32).abs() <= 4
                && (eff_h as i32 - win_h as i32).abs() <= 4
            {
                let x0 = (ext.left - win_rect.left).max(0) as u32;
                let y0 = (ext.top - win_rect.top).max(0) as u32;
                let ew = (ext.right - ext.left).max(1) as u32;
                let eh = (ext.bottom - ext.top).max(1) as u32;
                let clamped_x = x0.min(eff_w - 1);
                let clamped_y = y0.min(eff_h - 1);
                (
                    clamped_x,
                    clamped_y,
                    ew.min(eff_w - clamped_x),
                    eh.min(eff_h - clamped_y),
                )
            } else {
                (0, 0, eff_w, eff_h)
            }
        } else {
            (0, 0, eff_w, eff_h)
        };

        let out = downscale_bgra_crop(slice, pitch, cx, cy, cw, ch);
        d3d_ctx.Unmap(&staging, 0);
        drop(frame);
        out
    }
}

pub fn capture_window_bgra(hwnd_raw: isize, cancel: &AtomicBool) -> Option<(u32, u32, Vec<u8>)> {
    if cancel.load(Ordering::Acquire) {
        return None;
    }
    let hwnd = HWND(hwnd_raw as *mut _);
    if hwnd.0.is_null() {
        return None;
    }
    unsafe {
        if !IsWindow(hwnd).as_bool() || IsIconic(hwnd).as_bool() || IsHungAppWindow(hwnd).as_bool()
        {
            return None;
        }
        let mut rect = RECT::default();
        if GetWindowRect(hwnd, &mut rect).is_err() {
            return None;
        }
        let src_w = rect.right - rect.left;
        let src_h = rect.bottom - rect.top;
        if src_w <= 8 || src_h <= 8 {
            return None;
        }

        let mut ext_rect = RECT::default();
        let has_ext = DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut ext_rect as *mut RECT as *mut _,
            std::mem::size_of::<RECT>() as u32,
        )
        .is_ok()
            && (ext_rect.right - ext_rect.left) > 8
            && (ext_rect.bottom - ext_rect.top) > 8;

        let (crop_x, crop_y, crop_w, crop_h) = if has_ext {
            let cx = (ext_rect.left - rect.left).clamp(0, src_w - 1);
            let cy = (ext_rect.top - rect.top).clamp(0, src_h - 1);
            let cw = (ext_rect.right - ext_rect.left).clamp(1, src_w - cx);
            let ch = (ext_rect.bottom - ext_rect.top).clamp(1, src_h - cy);
            (cx, cy, cw, ch)
        } else {
            (0, 0, src_w, src_h)
        };

        let mut pw_fallback: Option<(u32, u32, Vec<u8>)> = None;
        let mut pw_looks_complete = false;

        let screen_dc = GetDC(None);
        if !screen_dc.0.is_null() {
            let src_dc = CreateCompatibleDC(screen_dc);
            let src_bmp = if !src_dc.0.is_null() {
                CreateCompatibleBitmap(screen_dc, src_w, src_h)
            } else {
                Default::default()
            };
            if !src_dc.0.is_null() && !src_bmp.0.is_null() {
                let old_src = SelectObject(src_dc, src_bmp);
                if !old_src.0.is_null() {
                    if PrintWindow(hwnd, src_dc, PW_RENDERFULLCONTENT).as_bool() {
                        let scale = (MAX_CAPTURE_W as f32 / crop_w as f32)
                            .min(MAX_CAPTURE_H as f32 / crop_h as f32)
                            .min(1.0);
                        let dst_w = ((crop_w as f32 * scale).round() as i32).max(2);
                        let dst_h = ((crop_h as f32 * scale).round() as i32).max(2);

                        let dst_dc = CreateCompatibleDC(screen_dc);
                        if !dst_dc.0.is_null() {
                            let bmi = BITMAPINFO {
                                bmiHeader: BITMAPINFOHEADER {
                                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                                    biWidth: dst_w,
                                    biHeight: -dst_h,
                                    biPlanes: 1,
                                    biBitCount: 32,
                                    biCompression: BI_RGB.0,
                                    ..Default::default()
                                },
                                ..Default::default()
                            };
                            let mut bits_ptr: *mut std::ffi::c_void = std::ptr::null_mut();
                            if let Ok(dib_bmp) = CreateDIBSection(
                                dst_dc,
                                &bmi,
                                DIB_RGB_COLORS,
                                &mut bits_ptr,
                                None,
                                0,
                            ) {
                                let old_dst = SelectObject(dst_dc, dib_bmp);
                                if !old_dst.0.is_null() {
                                    let _ = SetStretchBltMode(dst_dc, HALFTONE);
                                    let _ = SetBrushOrgEx(dst_dc, 0, 0, None);
                                    let stretched = StretchBlt(
                                        dst_dc, 0, 0, dst_w, dst_h, src_dc, crop_x, crop_y,
                                        crop_w, crop_h, SRCCOPY,
                                    )
                                    .as_bool();
                                    let _ = GdiFlush();

                                    if stretched && !bits_ptr.is_null() {
                                        let total_px = (dst_w as usize) * (dst_h as usize);
                                        let raw = std::slice::from_raw_parts_mut(
                                            bits_ptr as *mut u8,
                                            total_px * 4,
                                        );
                                        let mut has_non_black = false;
                                        for px in raw.as_chunks_mut::<4>().0 {
                                            if px[0] > 4 || px[1] > 4 || px[2] > 4 {
                                                has_non_black = true;
                                            }
                                            px[3] = 255;
                                        }
                                        if has_non_black {
                                            pw_looks_complete = print_window_interior_is_valid(
                                                dst_w as u32,
                                                dst_h as u32,
                                                raw,
                                            );
                                            pw_fallback =
                                                Some((dst_w as u32, dst_h as u32, raw.to_vec()));
                                        }
                                    }
                                    SelectObject(dst_dc, old_dst);
                                }
                                let _ = DeleteObject(dib_bmp);
                            }
                            let _ = DeleteDC(dst_dc);
                        }
                    }
                    SelectObject(src_dc, old_src);
                }
            }
            if !src_bmp.0.is_null() {
                let _ = DeleteObject(src_bmp);
            }
            if !src_dc.0.is_null() {
                let _ = DeleteDC(src_dc);
            }
            let _ = ReleaseDC(None, screen_dc);
        }

        if pw_looks_complete {
            return pw_fallback;
        }
        if cancel.load(Ordering::Acquire) {
            return None;
        }

        // Fall back to fast single-frame WGC for DComp / Electron / WebView2 / WindowsTerminal
        capture_window_wgc(hwnd, rect, has_ext.then_some(ext_rect), cancel).or(pw_fallback)
    }
}

unsafe fn upload_immutable_bgra(
    device: &ID3D11Device,
    width: u32,
    height: u32,
    bgra: &[u8],
) -> Result<ID3D11ShaderResourceView> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_IMMUTABLE,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let init = D3D11_SUBRESOURCE_DATA {
        pSysMem: bgra.as_ptr() as *const _,
        SysMemPitch: width * 4,
        SysMemSlicePitch: 0,
    };
    let mut tex = None;
    device.CreateTexture2D(&desc, Some(&init), Some(&mut tex))?;
    let tex = tex.unwrap();

    let srv_desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        ViewDimension: D3D11_SRV_DIMENSION_TEXTURE2D,
        Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D11_TEX2D_SRV {
                MostDetailedMip: 0,
                MipLevels: 1,
            },
        },
    };
    let mut srv = None;
    device.CreateShaderResourceView(&tex, Some(&srv_desc), Some(&mut srv))?;
    Ok(srv.unwrap())
}

// ============================================================================
// AltTab3DView Implementation
// ============================================================================

impl AltTab3DView {
    pub fn new(gfx: &GfxContext, hwnd: HWND, w: u32, h: u32, dpi: f32) -> Result<Self> {
        let surface = CompositionSurface::new(gfx, hwnd, w, h, dpi)?;

        unsafe {
            let vs_blob = compile_shader(ALT_TAB_3D_HLSL, s!("VSMain"), s!("vs_5_0"))?;
            let ps_blob = compile_shader(ALT_TAB_3D_HLSL, s!("PSMain"), s!("ps_5_0"))?;
            let vs_bytes = std::slice::from_raw_parts(
                vs_blob.GetBufferPointer() as *const u8,
                vs_blob.GetBufferSize(),
            );
            let ps_bytes = std::slice::from_raw_parts(
                ps_blob.GetBufferPointer() as *const u8,
                ps_blob.GetBufferSize(),
            );

            let mut vs = None;
            gfx.d3d_device
                .CreateVertexShader(vs_bytes, None, Some(&mut vs))?;
            let mut ps = None;
            gfx.d3d_device
                .CreatePixelShader(ps_bytes, None, Some(&mut ps))?;

            let cbuf_desc = D3D11_BUFFER_DESC {
                ByteWidth: std::mem::size_of::<CardCB>() as u32,
                Usage: D3D11_USAGE_DYNAMIC,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                MiscFlags: 0,
                StructureByteStride: 0,
            };
            let mut cbuf = None;
            gfx.d3d_device
                .CreateBuffer(&cbuf_desc, None, Some(&mut cbuf))?;

            let samp_desc = D3D11_SAMPLER_DESC {
                Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                MipLODBias: 0.0,
                MaxAnisotropy: 1,
                ComparisonFunc: D3D11_COMPARISON_NEVER,
                BorderColor: [0.0; 4],
                MinLOD: 0.0,
                MaxLOD: f32::MAX,
            };
            let mut sampler = None;
            gfx.d3d_device
                .CreateSamplerState(&samp_desc, Some(&mut sampler))?;

            let mut blend_desc = D3D11_BLEND_DESC::default();
            blend_desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: true.into(),
                SrcBlend: D3D11_BLEND_ONE,
                DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOp: D3D11_BLEND_OP_ADD,
                SrcBlendAlpha: D3D11_BLEND_ONE,
                DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOpAlpha: D3D11_BLEND_OP_ADD,
                RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
            };
            let mut blend_state = None;
            gfx.d3d_device
                .CreateBlendState(&blend_desc, Some(&mut blend_state))?;

            let raster_desc = D3D11_RASTERIZER_DESC {
                FillMode: D3D11_FILL_SOLID,
                CullMode: D3D11_CULL_NONE,
                FrontCounterClockwise: false.into(),
                DepthBias: 0,
                DepthBiasClamp: 0.0,
                SlopeScaledDepthBias: 0.0,
                DepthClipEnable: true.into(),
                ScissorEnable: false.into(),
                MultisampleEnable: false.into(),
                AntialiasedLineEnable: false.into(),
            };
            let mut raster_state = None;
            gfx.d3d_device
                .CreateRasterizerState(&raster_desc, Some(&mut raster_state))?;

            let depth_desc = D3D11_DEPTH_STENCIL_DESC {
                DepthEnable: false.into(),
                StencilEnable: false.into(),
                ..Default::default()
            };
            let mut depth_state = None;
            gfx.d3d_device
                .CreateDepthStencilState(&depth_desc, Some(&mut depth_state))?;

            let fmt_title =
                gfx.create_text_format(15.0, FontWeight::SemiBold, TextAlign::Left, false)?;
            let fmt_app =
                gfx.create_text_format(12.0, FontWeight::Normal, TextAlign::Left, false)?;
            let fmt_counter =
                gfx.create_text_format(12.5, FontWeight::SemiBold, TextAlign::Right, false)?;

            Ok(Self {
                surface,
                vs: vs.unwrap(),
                ps: ps.unwrap(),
                cbuf: cbuf.unwrap(),
                sampler: sampler.unwrap(),
                blend_state: blend_state.unwrap(),
                raster_state: raster_state.unwrap(),
                depth_state: depth_state.unwrap(),
                scroll_spring: Spring::new(0.0, 320.0, 33.0),
                open_fade: Spring::new(0.0, 360.0, 35.0),
                selected_idx: 0,
                hovered_idx: None,
                cards: Vec::new(),
                fmt_title,
                fmt_app,
                fmt_counter,
                last_theme_liquid: None,
                last_card_scale: 1.0,
                last_tilt_deg: 44.0,
            })
        }
    }

    pub fn open_session(
        &mut self,
        gfx: &GfxContext,
        entries: Vec<AltTabWindowEntry>,
        initial_select: usize,
        is_liquid_glass: bool,
    ) {
        self.release_session();
        self.last_theme_liquid = Some(is_liquid_glass);

        let is_liquid = is_liquid_glass;
        let fallback_fmts = unsafe { create_fallback_text_formats(&gfx.dwrite).ok() };

        for entry in entries.into_iter().take(MAX_ALT_TAB_CARDS) {
            let icon_bmp = entry.icon.as_ref().and_then(|ic| {
                gfx.load_bitmap_from_bgra(&self.surface.dc, ic.width, ic.height, &ic.bgra)
                    .ok()
            });
            let app_name = if entry.app_name.is_empty() {
                std::path::Path::new(&entry.exe_path)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_string()
            } else {
                entry.app_name
            };

            let srv = fallback_fmts
                .as_ref()
                .and_then(|(fmt_app, fmt_sub)| unsafe {
                    let bake_ctx = FallbackBakeCtx {
                        d2d_factory: &gfx.d2d_factory,
                        wic: &gfx.wic,
                        fmt_app,
                        fmt_sub,
                    };
                    bake_fallback_card_with_ctx(
                        &bake_ctx,
                        &app_name,
                        &entry.title,
                        entry.icon.as_ref(),
                        entry.is_iconic,
                        is_liquid,
                    )
                    .ok()
                })
                .and_then(|(w, h, bgra)| unsafe {
                    upload_immutable_bgra(&gfx.d3d_device, w, h, &bgra).ok()
                });

            self.cards.push(CapturedCard {
                hwnd: entry.hwnd,
                title: entry.title,
                app_name,
                srv,
                icon_bmp,
                icon_raw: entry.icon,
                is_iconic: entry.is_iconic,
                is_fallback: true,
                card_aspect: DEFAULT_CARD_ASPECT,
            });
        }

        if self.cards.is_empty() {
            self.selected_idx = 0;
            self.scroll_spring.snap(0.0);
        } else {
            self.selected_idx = initial_select.min(self.cards.len() - 1);
            self.scroll_spring.snap(self.selected_idx as f32);
        }
        self.hovered_idx = None;
        self.open_fade.snap(0.0);
        self.open_fade.target = 1.0;
    }

    pub fn upload_card_bgra(
        &mut self,
        gfx: &GfxContext,
        idx: usize,
        w: u32,
        h: u32,
        bgra: &[u8],
    ) -> bool {
        let Some(card) = self.cards.get_mut(idx) else {
            return false;
        };
        if w == 0 || h == 0 || bgra.len() != (w as usize) * (h as usize) * 4 {
            return false;
        }
        let Ok(srv) = (unsafe { upload_immutable_bgra(&gfx.d3d_device, w, h, bgra) }) else {
            return false;
        };
        card.srv = Some(srv);
        card.is_fallback = false;
        card.icon_raw = None;
        card.card_aspect = (w as f32 / h as f32).clamp(1.15, 2.2);
        true
    }

    /// Drops all captured GPU textures and D2D icon bitmaps immediately (~0 MB idle RAM).
    pub fn release_session(&mut self) {
        self.cards.clear();
        self.cards.shrink_to_fit();
        self.hovered_idx = None;
        self.selected_idx = 0;
    }

    pub fn step_selection(&mut self, delta: isize) {
        let len = self.cards.len();
        if len == 0 {
            return;
        }
        let next = wrap_index(self.selected_idx, delta, len);
        self.selected_idx = next;
        self.scroll_spring.target = next as f32;
    }

    pub fn select_index(&mut self, idx: usize) {
        if idx < self.cards.len() {
            self.selected_idx = idx;
            self.scroll_spring.target = idx as f32;
        }
    }

    pub fn selected_hwnd(&self) -> Option<HWND> {
        self.cards.get(self.selected_idx).map(|c| c.hwnd)
    }

    pub fn is_empty(&self) -> bool {
        self.cards.is_empty()
    }

    pub fn step_animations(&mut self, dt: f32) -> bool {
        let s = self.scroll_spring.step(dt);
        let f = self.open_fade.step(dt);
        s || f
    }

    pub fn handle_mouse_move(&mut self, x: f32, y: f32) -> bool {
        let hit = self.hit_test(x, y);
        if hit != self.hovered_idx {
            self.hovered_idx = hit;
            true
        } else {
            false
        }
    }

    /// Hit-tests 3D cards front-to-back (reverse painter's order).
    pub fn hit_test(&self, x: f32, y: f32) -> Option<usize> {
        if self.cards.is_empty() {
            return None;
        }
        let dpi = self.surface.dpi_scale.max(0.5);
        let vp_w = self.surface.width as f32 / dpi;
        let vp_h = self.surface.height as f32 / dpi;
        let scroll_pos = self.scroll_spring.value;
        let card_h_world = CARD_H_WORLD * self.last_card_scale.clamp(0.75, 1.25);

        let order = painter_order_indices(self.cards.len(), scroll_pos);
        for &idx in order.iter().rev() {
            let card = &self.cards[idx];
            let pose = card_coverflow_pose_with_tilt(
                idx as f32 - scroll_pos,
                card.card_aspect,
                self.last_tilt_deg,
            );
            if pose.alpha <= 0.01 {
                continue;
            }
            let quad = project_card_quad(
                &pose,
                vp_w,
                vp_h,
                card_h_world * card.card_aspect,
                card_h_world,
            );
            if point_in_quad((x, y), quad) {
                return Some(idx);
            }
        }
        None
    }

    pub fn resize(&mut self, _gfx: &GfxContext, w: u32, h: u32, dpi: f32) -> Result<()> {
        self.surface.resize(w, h, dpi)
    }

    fn rebake_fallback_cards(&mut self, gfx: &GfxContext, is_liquid_glass: bool) {
        if !self.cards.iter().any(|c| c.is_fallback) {
            return;
        }
        let Ok((fmt_app, fmt_sub)) = (unsafe { create_fallback_text_formats(&gfx.dwrite) }) else {
            return;
        };
        let bake_ctx = FallbackBakeCtx {
            d2d_factory: &gfx.d2d_factory,
            wic: &gfx.wic,
            fmt_app: &fmt_app,
            fmt_sub: &fmt_sub,
        };
        for card in &mut self.cards {
            if !card.is_fallback {
                continue;
            }
            if let Ok((w, h, bgra)) = unsafe {
                bake_fallback_card_with_ctx(
                    &bake_ctx,
                    &card.app_name,
                    &card.title,
                    card.icon_raw.as_ref(),
                    card.is_iconic,
                    is_liquid_glass,
                )
            } {
                if let Ok(srv) = unsafe { upload_immutable_bgra(&gfx.d3d_device, w, h, &bgra) } {
                    card.srv = Some(srv);
                }
            }
        }
    }

    pub fn render(&mut self, gfx: &GfxContext, cfg: &AppConfig) {
        let is_liquid = cfg.is_liquid_glass();
        self.last_card_scale = cfg.alt_tab_3d_card_scale.clamp(0.75, 1.25);
        self.last_tilt_deg = cfg.alt_tab_3d_tilt_deg.clamp(0.0, 60.0);
        if self.last_theme_liquid != Some(is_liquid) {
            self.last_theme_liquid = Some(is_liquid);
            self.rebake_fallback_cards(gfx, is_liquid);
        }

        let fade = self.open_fade.value.clamp(0.0, 1.0);
        let dpi = self.surface.dpi_scale.max(0.5);
        let vp_w_dip = self.surface.width as f32 / dpi;
        let vp_h_dip = self.surface.height as f32 / dpi;
        let backdrop_dim = cfg.alt_tab_3d_backdrop_dim.clamp(0.0, 0.85);

        // Pass 1: D2D clear + theme-aware radial scrim respecting alt_tab_3d_backdrop_dim
        unsafe {
            self.surface.dc.BeginDraw();
            self.surface.dc.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));
            if backdrop_dim > 0.005 {
                let (center_col, outer_col, fallback_col) = if is_liquid {
                    (
                        D2D1_COLOR_F {
                            r: 0.055,
                            g: 0.068,
                            b: 0.095,
                            a: (backdrop_dim * 0.58).clamp(0.0, 0.85) * fade,
                        },
                        D2D1_COLOR_F {
                            r: 0.024,
                            g: 0.030,
                            b: 0.044,
                            a: (backdrop_dim * 0.88).clamp(0.0, 0.88) * fade,
                        },
                        (
                            0.040,
                            0.049,
                            0.070,
                            (backdrop_dim * 0.72).clamp(0.0, 0.85) * fade,
                        ),
                    )
                } else {
                    (
                        D2D1_COLOR_F {
                            r: 0.035,
                            g: 0.038,
                            b: 0.048,
                            a: (backdrop_dim * 0.82).clamp(0.0, 0.88) * fade,
                        },
                        D2D1_COLOR_F {
                            r: 0.018,
                            g: 0.020,
                            b: 0.026,
                            a: (backdrop_dim * 1.12).clamp(0.0, 0.88) * fade,
                        },
                        (
                            0.024,
                            0.027,
                            0.035,
                            (backdrop_dim * 0.96).clamp(0.0, 0.88) * fade,
                        ),
                    )
                };
                let scrim_stops = [
                    D2D1_GRADIENT_STOP {
                        position: 0.0,
                        color: center_col,
                    },
                    D2D1_GRADIENT_STOP {
                        position: 1.0,
                        color: outer_col,
                    },
                ];
                let drew_radial = self
                    .surface
                    .dc
                    .CreateGradientStopCollection(
                        &scrim_stops,
                        D2D1_COLOR_SPACE_SRGB,
                        D2D1_COLOR_SPACE_SRGB,
                        D2D1_BUFFER_PRECISION_8BPC_UNORM,
                        D2D1_EXTEND_MODE_CLAMP,
                        D2D1_COLOR_INTERPOLATION_MODE_PREMULTIPLIED,
                    )
                    .and_then(|coll| {
                        let r = vp_w_dip.max(vp_h_dip) * 0.72;
                        self.surface.dc.CreateRadialGradientBrush(
                            &D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                                center: D2D_POINT_2F {
                                    x: vp_w_dip * 0.5,
                                    y: vp_h_dip * 0.44,
                                },
                                gradientOriginOffset: D2D_POINT_2F { x: 0.0, y: 0.0 },
                                radiusX: r,
                                radiusY: r,
                            },
                            None,
                            &coll,
                        )
                    })
                    .map(|brush| {
                        self.surface
                            .dc
                            .FillRectangle(&rect_f(0.0, 0.0, vp_w_dip, vp_h_dip), &brush);
                    })
                    .is_ok();
                if !drew_radial {
                    self.surface.fill_rounded_rect(
                        rect_f(0.0, 0.0, vp_w_dip, vp_h_dip),
                        0.0,
                        fallback_col,
                    );
                }
            }
            if self.surface.dc.EndDraw(None, None).is_err() {
                return;
            }
        }

        // Pass 2: D3D11 3D CoverFlow cards + optional floor reflections
        if !self.cards.is_empty() && fade > 0.005 {
            self.render_3d_cards(gfx, cfg, fade, vp_w_dip, vp_h_dip, dpi);
        }

        // Pass 3: D2D floating Liquid Glass / Smoked Obsidian bottom info pill
        unsafe {
            self.surface.dc.BeginDraw();
        }
        self.render_d2d_overlays(cfg, fade, vp_w_dip, vp_h_dip);
        unsafe {
            if self.surface.dc.EndDraw(None, None).is_ok() {
                let _ = self.surface.swapchain.Present(1, Default::default());
                let _ = gfx.dcomp_device.Commit();
            }
        }
    }

    fn render_3d_cards(
        &self,
        gfx: &GfxContext,
        cfg: &AppConfig,
        fade: f32,
        vp_w_dip: f32,
        vp_h_dip: f32,
        dpi: f32,
    ) {
        unsafe {
            let Ok(backbuffer) = self.surface.swapchain.GetBuffer::<ID3D11Texture2D>(0) else {
                return;
            };
            let mut rtv: Option<ID3D11RenderTargetView> = None;
            if gfx
                .d3d_device
                .CreateRenderTargetView(&backbuffer, None, Some(&mut rtv))
                .is_err()
            {
                return;
            }
            let Some(rtv) = rtv else {
                return;
            };

            let ctx = &gfx.d3d_context;
            let rt_w = self.surface.width.max(1) as f32;
            let rt_h = self.surface.height.max(1) as f32;
            let vp_aspect = vp_w_dip.max(1.0) / vp_h_dip.max(1.0);

            let vp = D3D11_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: rt_w,
                Height: rt_h,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            };

            let rtvs = [Some(rtv)];
            let cbufs = [Some(self.cbuf.clone())];
            let samps = [Some(self.sampler.clone())];

            ctx.OMSetRenderTargets(Some(&rtvs), None);
            ctx.RSSetViewports(Some(&[vp]));
            ctx.RSSetState(&self.raster_state);
            ctx.OMSetBlendState(&self.blend_state, None, 0xFFFF_FFFF);
            ctx.OMSetDepthStencilState(&self.depth_state, 0);
            ctx.IASetInputLayout(None);
            ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            ctx.VSSetShader(&self.vs, None);
            ctx.PSSetShader(&self.ps, None);
            ctx.VSSetConstantBuffers(0, Some(&cbufs));
            ctx.PSSetConstantBuffers(0, Some(&cbufs));
            ctx.PSSetSamplers(0, Some(&samps));

            let scroll_pos = self.scroll_spring.value;
            let order = painter_order_indices(self.cards.len(), scroll_pos);
            let card_scale = cfg.alt_tab_3d_card_scale.clamp(0.75, 1.25);
            let tilt_deg = cfg.alt_tab_3d_tilt_deg.clamp(0.0, 60.0);
            let show_reflections = cfg.alt_tab_3d_reflections;
            let card_h_world = CARD_H_WORLD * card_scale;
            let is_liquid_f = if cfg.is_liquid_glass() { 1.0 } else { 0.0 };
            let glass_frost = cfg.glass_frost.clamp(0.0, 1.0);
            let glass_dispersion = cfg.glass_dispersion.clamp(0.0, 1.5);

            for &idx in &order {
                let card = &self.cards[idx];
                let pose =
                    card_coverflow_pose_with_tilt(idx as f32 - scroll_pos, card.card_aspect, tilt_deg);
                let alpha = pose.alpha * fade;
                if alpha <= 0.01 {
                    continue;
                }

                let card_w_world = card_h_world * card.card_aspect;
                let bounds =
                    project_card_bounds(&pose, vp_w_dip, vp_h_dip, card_w_world, card_h_world);
                let card_w_px = ((bounds.right - bounds.left) * dpi).max(64.0);
                let has_tex = if card.srv.is_some() { 1.0 } else { 0.0 };
                let is_fallback_f = if card.is_fallback { 1.0 } else { 0.0 };
                let params2 = [is_liquid_f, glass_frost, glass_dispersion, is_fallback_f];

                let srvs = [card.srv.clone()];
                ctx.PSSetShaderResources(0, Some(&srvs));

                // 1) Optional floor reflection pass
                if show_reflections {
                    let refl_y_offset = -card_h_world * pose.scale - 0.03;
                    let refl_mvp =
                        build_card_mvp(&pose, vp_aspect, card_w_world, card_h_world, refl_y_offset);
                    self.draw_card_quad(
                        ctx,
                        CardCB {
                            mvp: refl_mvp,
                            params0: [card.card_aspect, pose.brightness, 0.0, alpha],
                            params1: [has_tex, 1.0, card_w_px, 0.045],
                            params2,
                        },
                    );
                }

                // 2) Soft ambient drop shadow behind focused card
                if pose.focus > 0.35 {
                    let shadow_strength = ((pose.focus - 0.35) / 0.65).clamp(0.0, 1.0);
                    let mut shadow_pose = pose;
                    shadow_pose.scale *= 1.06;
                    shadow_pose.y -= 0.025;
                    shadow_pose.z += 0.015;
                    let shadow_mvp =
                        build_card_mvp(&shadow_pose, vp_aspect, card_w_world, card_h_world, 0.0);
                    self.draw_card_quad(
                        ctx,
                        CardCB {
                            mvp: shadow_mvp,
                            params0: [card.card_aspect, 1.0, pose.focus, alpha * shadow_strength],
                            params1: [0.0, 2.0, card_w_px, 0.055],
                            params2,
                        },
                    );
                }

                // 3) Main 3D card pass
                let main_mvp = build_card_mvp(&pose, vp_aspect, card_w_world, card_h_world, 0.0);
                let focus_boost = if self.hovered_idx == Some(idx) && pose.focus < 0.5 {
                    0.35
                } else {
                    pose.focus
                };
                self.draw_card_quad(
                    ctx,
                    CardCB {
                        mvp: main_mvp,
                        params0: [card.card_aspect, pose.brightness, focus_boost, alpha],
                        params1: [has_tex, 0.0, card_w_px, 0.045],
                        params2,
                    },
                );
            }

            // Unbind SRV, shaders, states, and RTV cleanly so D2D Pass 3 has zero resource hazards
            ctx.PSSetShaderResources(0, Some(&[None]));
            ctx.VSSetShader(None, None);
            ctx.PSSetShader(None, None);
            ctx.OMSetBlendState(None, None, u32::MAX);
            ctx.RSSetState(None);
            ctx.OMSetDepthStencilState(None, 0);
            ctx.OMSetRenderTargets(None, None);
        }
    }

    unsafe fn draw_card_quad(&self, ctx: &ID3D11DeviceContext, cb: CardCB) {
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        if ctx
            .Map(&self.cbuf, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))
            .is_err()
        {
            return;
        }
        std::ptr::copy_nonoverlapping(
            &cb as *const CardCB as *const u8,
            mapped.pData as *mut u8,
            std::mem::size_of::<CardCB>(),
        );
        ctx.Unmap(&self.cbuf, 0);
        ctx.Draw(6, 0);
    }

    fn render_d2d_overlays(
        &self,
        cfg: &AppConfig,
        fade: f32,
        vp_w_dip: f32,
        vp_h_dip: f32,
    ) {
        if fade <= 0.01 || self.cards.is_empty() {
            return;
        }

        // Floating Liquid Glass / Smoked Obsidian stadium pill
        if let Some(sel) = self.cards.get(self.selected_idx) {
            let card_scale = cfg.alt_tab_3d_card_scale.clamp(0.75, 1.25);
            let (pill_x, pill_y, pill_w, pill_h) =
                compute_info_pill_rect_scaled(vp_w_dip, vp_h_dip, card_scale);
            let pill_rect = rect_f(pill_x, pill_y, pill_w, pill_h);
            let radius = pill_h * 0.5;
            let tokens = ThemeTokens::from_config(cfg);

            let glass_alpha = if cfg.is_liquid_glass() {
                fade
            } else {
                cfg.dock_opacity.clamp(0.42, 0.90) * fade
            };
            self.surface.draw_themed_glass_faded(
                cfg,
                SurfaceRole::IslandPill,
                pill_rect,
                radius,
                glass_alpha,
                fade,
                true,
            );

            let compact = pill_h < 50.0;
            let icon_sz = if compact { 24.0 } else { 28.0 };
            let icon_x = pill_x + 16.0;
            let icon_y = pill_y + (pill_h - icon_sz) * 0.5;
            if let Some(bmp) = &sel.icon_bmp {
                self.surface
                    .draw_bitmap(bmp, rect_f(icon_x, icon_y, icon_sz, icon_sz), fade);
            }

            let text_x = icon_x + icon_sz + 12.0;
            let badge_w = 56.0;
            let badge_h = if compact { 22.0 } else { 26.0 };
            let badge_x = pill_x + pill_w - badge_w - 14.0;
            let badge_y = pill_y + (pill_h - badge_h) * 0.5;
            let title_w = (badge_x - text_x - 10.0).max(60.0);

            let title_str = if sel.title.is_empty() {
                sel.app_name.as_str()
            } else {
                sel.title.as_str()
            };
            let (title_y, app_y) = if compact {
                (pill_y + 4.0, pill_y + 21.0)
            } else {
                (pill_y + 8.0, pill_y + 28.0)
            };
            self.surface.draw_text_themed(
                cfg,
                title_str,
                &self.fmt_title,
                rect_f(text_x, title_y, title_w, 20.0),
                (
                    tokens.text_primary.0,
                    tokens.text_primary.1,
                    tokens.text_primary.2,
                    tokens.text_primary.3 * fade,
                ),
            );
            self.surface.draw_text(
                &sel.app_name,
                &self.fmt_app,
                rect_f(text_x, app_y, title_w, 18.0),
                (
                    tokens.text_muted.0,
                    tokens.text_muted.1,
                    tokens.text_muted.2,
                    tokens.text_muted.3 * fade,
                ),
            );

            let badge_rect = rect_f(badge_x, badge_y, badge_w, badge_h);
            self.surface.fill_rounded_rect(
                badge_rect,
                badge_h * 0.5,
                (
                    tokens.recessed_well.0,
                    tokens.recessed_well.1,
                    tokens.recessed_well.2,
                    tokens.recessed_well.3 * fade,
                ),
            );
            self.surface.stroke_rounded_rect(
                badge_rect,
                badge_h * 0.5,
                1.0,
                (
                    tokens.recessed_rim.0,
                    tokens.recessed_rim.1,
                    tokens.recessed_rim.2,
                    tokens.recessed_rim.3 * fade,
                ),
            );
            let counter = format!("{} / {}", self.selected_idx + 1, self.cards.len());
            self.surface.draw_text(
                &counter,
                &self.fmt_counter,
                rect_f(badge_x, badge_y, badge_w - 8.0, badge_h),
                (
                    tokens.text_secondary.0,
                    tokens.text_secondary.1,
                    tokens.text_secondary.2,
                    tokens.text_secondary.3 * fade,
                ),
            );
        }
    }
}

/// Computes `(x, y, w, h)` in DIPs for the bottom info pill, accounting for `card_scale`
/// (`0.75..=1.25`), preserving Dock clearance on tall screens and staying below the focused 3D
/// card on short / high-DPI viewports.
pub fn compute_info_pill_rect_scaled(
    vp_w_dip: f32,
    vp_h_dip: f32,
    card_scale: f32,
) -> (f32, f32, f32, f32) {
    let pill_w = 420.0_f32.min((vp_w_dip - 32.0).max(240.0));
    let pill_h = if vp_h_dip < 520.0 { 42.0 } else { 54.0 };
    let bottom_margin = if vp_h_dip >= 860.0 {
        96.0
    } else {
        (vp_h_dip * 0.095).clamp(12.0, 96.0)
    };

    let safe_scale = card_scale.clamp(0.75, 1.25);
    let card_h_world = CARD_H_WORLD * safe_scale;
    let focused_pose = card_coverflow_pose(0.0, DEFAULT_CARD_ASPECT);
    let focused_bounds = project_card_bounds(
        &focused_pose,
        vp_w_dip,
        vp_h_dip,
        card_h_world * DEFAULT_CARD_ASPECT,
        card_h_world,
    );
    let min_pill_y = focused_bounds.bottom + 8.0;
    let ideal_pill_y = (vp_h_dip - pill_h - bottom_margin).max(20.0);
    let max_pill_y = (vp_h_dip - pill_h - 8.0).max(20.0);
    let pill_y = ideal_pill_y.max(min_pill_y).min(max_pill_y);
    let pill_x = (vp_w_dip - pill_w) * 0.5;
    (pill_x, pill_y, pill_w, pill_h)
}

/// Computes `(x, y, w, h)` in DIPs for the bottom info pill at default `card_scale = 1.0`.
#[cfg(test)]
pub fn compute_info_pill_rect(vp_w_dip: f32, vp_h_dip: f32) -> (f32, f32, f32, f32) {
    compute_info_pill_rect_scaled(vp_w_dip, vp_h_dip, 1.0)
}

fn wrap_index(current: usize, delta: isize, len: usize) -> usize {
    if len == 0 {
        return 0;
    }
    let cur = (current % len) as isize;
    ((cur + delta).rem_euclid(len as isize)) as usize
}

// ============================================================================
// Unit Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coverflow_pose_is_symmetric_and_centers_focused_card() {
        let center = card_coverflow_pose(0.0, 1.6);
        assert_eq!(center.x, 0.0);
        assert!((center.y - 0.10).abs() < 1e-5);
        assert_eq!(center.z, 0.0);
        assert_eq!(center.yaw_rad, 0.0);
        assert_eq!(center.scale, 1.0);
        assert_eq!(center.brightness, 1.0);
        assert_eq!(center.focus, 1.0);
        assert_eq!(center.alpha, 1.0);

        let left = card_coverflow_pose(-1.5, 1.6);
        let right = card_coverflow_pose(1.5, 1.6);
        assert!((left.x + right.x).abs() < 1e-5);
        assert!((left.yaw_rad + right.yaw_rad).abs() < 1e-5);
        assert!((left.z - right.z).abs() < 1e-5);
        assert!((left.scale - right.scale).abs() < 1e-5);
        assert!((left.brightness - right.brightness).abs() < 1e-5);
        assert!(right.z > 0.45);
        assert!(right.yaw_rad.abs() <= 24.0_f32.to_radians() + 1e-4);

        let n1 = card_coverflow_pose(1.0, 1.6);
        let n2 = card_coverflow_pose(2.0, 1.6);
        let n3 = card_coverflow_pose(3.0, 1.6);
        assert!((n1.brightness - 0.80).abs() < 1e-5);
        assert!((n2.brightness - 0.58).abs() < 1e-5);
        assert!((n3.brightness - 0.42).abs() < 1e-5);
        assert!((n1.x - 0.88 * 1.6).abs() < 1e-5);
        assert!((n2.x - (0.88 + 0.54) * 1.6).abs() < 1e-5);

        let far = card_coverflow_pose(5.5, 1.6);
        assert_eq!(far.alpha, 0.0);
    }

    #[test]
    fn painter_draw_order_sorts_outer_cards_before_focused_center() {
        let order = painter_order_indices(5, 2.0);
        assert_eq!(order.last().copied(), Some(2));
        // Outer cards (0 and 4, distance 2.0) must come before inner cards (1 and 3, distance 1.0)
        assert!(order[0] == 0 || order[0] == 4);
        assert!(order[1] == 0 || order[1] == 4);
        assert!(order[2] == 1 || order[2] == 3);
        assert!(order[3] == 1 || order[3] == 3);
    }

    #[test]
    fn perspective_projection_maps_center_card_inside_clip_space() {
        let center = card_coverflow_pose(0.0, 1.6);
        let bounds = project_card_bounds(&center, 1920.0, 1080.0, 1.6, 1.0);
        assert!(bounds.left > 0.0 && bounds.left < 960.0);
        assert!(bounds.right > 960.0 && bounds.right < 1920.0);
        assert!(bounds.top > 0.0 && bounds.top < 540.0);
        assert!(bounds.bottom > 540.0 && bounds.bottom < 1080.0);
    }

    #[test]
    fn hlsl_3d_alt_tab_shaders_compile_cleanly_with_d3dcompile() {
        assert_eq!(std::mem::size_of::<CardCB>(), 112);
        assert_eq!(std::mem::size_of::<CardCB>() % 16, 0);
        unsafe {
            let vs = compile_shader(ALT_TAB_3D_HLSL, s!("VSMain"), s!("vs_5_0"))
                .expect("alt_tab_3d VSMain failed to compile");
            let ps = compile_shader(ALT_TAB_3D_HLSL, s!("PSMain"), s!("ps_5_0"))
                .expect("alt_tab_3d PSMain failed to compile");
            assert!(vs.GetBufferSize() > 0);
            assert!(ps.GetBufferSize() > 0);
        }
    }

    #[test]
    fn step_selection_wraps_forward_and_backward() {
        assert_eq!(wrap_index(0, -1, 5), 4);
        assert_eq!(wrap_index(4, 1, 5), 0);
        assert_eq!(wrap_index(2, 2, 5), 4);
        assert_eq!(wrap_index(1, -3, 5), 3);
    }

    #[test]
    fn point_in_quad_rejects_tilted_transparent_corner_and_accepts_interior() {
        let side = card_coverflow_pose(1.0, 1.8);
        let quad = project_card_quad(&side, 1920.0, 1080.0, 1.8, 1.0);
        let bounds = project_card_bounds(&side, 1920.0, 1080.0, 1.8, 1.0);
        let center = (
            (quad[0].0 + quad[1].0 + quad[2].0 + quad[3].0) * 0.25,
            (quad[0].1 + quad[1].1 + quad[2].1 + quad[3].1) * 0.25,
        );
        assert!(point_in_quad(center, quad));

        // Top-right corner of the axis-aligned bounding box is outside the perspective-tilted quad
        let aabb_top_right = (bounds.right - 1.0, bounds.top + 1.0);
        assert!(crate::gfx::dcomp::point_in_rect(
            aabb_top_right.0,
            aabb_top_right.1,
            bounds
        ));
        assert!(!point_in_quad(aabb_top_right, quad));
    }

    #[test]
    fn portrait_viewport_scales_camera_so_wide_card_fits_without_clipping() {
        let center = card_coverflow_pose(0.0, 2.0);
        let bounds = project_card_bounds(&center, 1080.0, 1920.0, 2.0, 1.0);
        assert!(bounds.left >= 0.0, "left clipped: {}", bounds.left);
        assert!(bounds.right <= 1080.0, "right clipped: {}", bounds.right);
    }

    #[test]
    fn bake_fallback_card_bgra_produces_valid_premultiplied_buffer() {
        let mut icon_bgra = vec![0u8; 48 * 48 * 4];
        for px in icon_bgra.as_chunks_mut::<4>().0 {
            px[0] = 220;
            px[1] = 140;
            px[2] = 60;
            px[3] = 255;
        }
        let icon = RawIcon {
            width: 48,
            height: 48,
            bgra: icon_bgra,
        };
        let (w, h, bgra) = bake_fallback_card_bgra("Discord", "Direct Messages", Some(&icon), true)
            .expect("bake_fallback_card_bgra should succeed");
        assert_eq!(w, FALLBACK_CARD_W);
        assert_eq!(h, FALLBACK_CARD_H);
        assert_eq!(bgra.len(), (640 * 400 * 4) as usize);

        let mut has_non_zero_rgb = false;
        for px in bgra.as_chunks::<4>().0 {
            assert_eq!(px[3], 255, "every pixel must have alpha == 255");
            if px[0] > 0 || px[1] > 0 || px[2] > 0 {
                has_non_zero_rgb = true;
            }
        }
        assert!(has_non_zero_rgb, "baked card should contain crisp non-zero pixels");

        let (lw, lh, l_bgra) =
            bake_fallback_card_bgra_themed("Discord", "Direct Messages", Some(&icon), true, true)
                .expect("bake_fallback_card_bgra_themed(LiquidGlass) should succeed");
        assert_eq!(lw, FALLBACK_CARD_W);
        assert_eq!(lh, FALLBACK_CARD_H);
        assert_eq!(l_bgra.len(), (640 * 400 * 4) as usize);
        for px in l_bgra.as_chunks::<4>().0 {
            assert_eq!(px[3], 255, "every LiquidGlass pixel must have alpha == 255");
        }
        // Top-left pixel of LiquidGlass crystal-slate card must be visibly lighter/cooler than SmokedObsidian
        let obs_luma = bgra[0] as u32 + bgra[1] as u32 + bgra[2] as u32;
        let liq_luma = l_bgra[0] as u32 + l_bgra[1] as u32 + l_bgra[2] as u32;
        assert!(
            liq_luma > obs_luma,
            "LiquidGlass fallback ({}) should be lighter than SmokedObsidian ({})",
            liq_luma,
            obs_luma
        );
    }

    #[test]
    fn coverflow_pose_with_tilt_supports_flat_glass_and_deep_flip_3d() {
        let flat = card_coverflow_pose_with_tilt(1.0, 1.6, 0.0);
        assert_eq!(flat.yaw_rad, 0.0);
        assert!(flat.x > 1.3 && flat.z > 0.2);

        let deep = card_coverflow_pose_with_tilt(1.5, 1.6, 60.0);
        assert!(deep.yaw_rad.abs() > 44.0_f32.to_radians());
        assert!(deep.yaw_rad.abs() <= 60.0_f32.to_radians() + 1e-4);
        assert!(deep.x < card_coverflow_pose_with_tilt(1.5, 1.6, 0.0).x);
    }

    #[test]
    fn info_pill_clears_scaled_focused_card_at_1080p_and_short_high_dpi_viewport() {
        for (vp_w, vp_h) in [(1920.0_f32, 1080.0_f32), (683.0_f32, 384.0_f32)] {
            let card_scale = 1.25_f32;
            let card_h = CARD_H_WORLD * card_scale;
            let (_px, pill_top, _pw, pill_h) =
                compute_info_pill_rect_scaled(vp_w, vp_h, card_scale);
            let focused_pose = card_coverflow_pose(0.0, DEFAULT_CARD_ASPECT);
            let focused_bounds = project_card_bounds(
                &focused_pose,
                vp_w,
                vp_h,
                card_h * DEFAULT_CARD_ASPECT,
                card_h,
            );
            assert!(
                pill_top > focused_bounds.bottom,
                "at {}x{} (scale {}): pill_top ({}) must be > focused_card_bottom ({})",
                vp_w,
                vp_h,
                card_scale,
                pill_top,
                focused_bounds.bottom
            );
            assert!(
                pill_top + pill_h <= vp_h,
                "at {}x{} (scale {}): pill bottom ({}) must fit inside viewport",
                vp_w,
                vp_h,
                card_scale,
                pill_top + pill_h
            );
        }
    }

    #[test]
    fn print_window_interior_check_rejects_chrome_only_and_accepts_sparse_terminal() {
        let w = 400u32;
        let h = 300u32;

        // 1) Chrome-only GPU capture: bright 40px titlebar + uniform black client interior -> triggers WGC
        let mut chrome_only = vec![0u8; (w * h * 4) as usize];
        for y in 0..36u32 {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                chrome_only[i] = 48;
                chrome_only[i + 1] = 48;
                chrome_only[i + 2] = 52;
                chrome_only[i + 3] = 255;
            }
        }
        for px in chrome_only.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
        assert!(
            !print_window_interior_is_valid(w, h, &chrome_only),
            "chrome-only black interior must trigger WGC fallback"
        );

        // 2) Sparse dark terminal: dark background with ~1.2% crisp text pixels in interior -> valid
        let mut sparse_term = vec![0u8; (w * h * 4) as usize];
        for y in 50..250u32 {
            for x in (20..220u32).step_by(4) {
                if y % 6 == 0 {
                    let i = ((y * w + x) * 4) as usize;
                    sparse_term[i] = 210;
                    sparse_term[i + 1] = 215;
                    sparse_term[i + 2] = 220;
                    sparse_term[i + 3] = 255;
                }
            }
        }
        assert!(
            print_window_interior_is_valid(w, h, &sparse_term),
            "sparse dark terminal with real interior glyphs should be accepted"
        );
    }

    #[test]
    fn info_pill_clears_focused_card_at_1080p_and_short_high_dpi_viewport() {
        for (vp_w, vp_h) in [(1920.0_f32, 1080.0_f32), (683.0_f32, 384.0_f32)] {
            let (_px, pill_top, _pw, pill_h) = compute_info_pill_rect(vp_w, vp_h);
            let focused_pose = card_coverflow_pose(0.0, DEFAULT_CARD_ASPECT);
            let focused_bounds = project_card_bounds(
                &focused_pose,
                vp_w,
                vp_h,
                CARD_H_WORLD * DEFAULT_CARD_ASPECT,
                CARD_H_WORLD,
            );
            assert!(
                pill_top > focused_bounds.bottom,
                "at {}x{}: pill_top ({}) must be > focused_card_bottom ({})",
                vp_w,
                vp_h,
                pill_top,
                focused_bounds.bottom
            );
            assert!(
                pill_top + pill_h <= vp_h,
                "at {}x{}: pill bottom ({}) must fit inside viewport",
                vp_w,
                vp_h,
                pill_top + pill_h
            );
        }
    }
}
