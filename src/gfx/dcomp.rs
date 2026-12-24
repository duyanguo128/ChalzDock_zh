use crate::config::{AppConfig, ThemePreset};
use crate::gfx::backdrop::BackdropManager;
use crate::gfx::liquid_glass::{
    BackdropMode as GlassBackdropMode, GlassDrawParams, LiquidGlassRenderer,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use windows::core::{s, w, Interface, Result};
use windows::Win32::Foundation::{BOOL, HMODULE, HWND, POINT, RECT};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_BEZIER_SEGMENT, D2D1_COLOR_F,
    D2D1_COMPOSITE_MODE_SOURCE_OVER, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_BEGIN_HOLLOW,
    D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT,
    D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap1, ID2D1Device, ID2D1DeviceContext, ID2D1Effect, ID2D1Factory1,
    ID2D1Geometry, ID2D1Image, ID2D1LinearGradientBrush, ID2D1SolidColorBrush, ID2D1StrokeStyle,
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_LARGE, D2D1_ARC_SIZE_SMALL,
    D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_NONE,
    D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1, D2D1_BUFFER_PRECISION_8BPC_UNORM,
    D2D1_CAP_STYLE_ROUND, D2D1_COLOR_INTERPOLATION_MODE_PREMULTIPLIED, D2D1_COLOR_SPACE_SRGB,
    D2D1_DASH_STYLE_SOLID, D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_GAUSSIANBLUR_PROP_BORDER_MODE,
    D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
    D2D1_INTERPOLATION_MODE_LINEAR, D2D1_LAYER_OPTIONS1_NONE, D2D1_LAYER_PARAMETERS1,
    D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_LINE_JOIN_ROUND,
    D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES, D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES1,
    D2D1_STROKE_TRANSFORM_TYPE_NORMAL, D2D1_SWEEP_DIRECTION_CLOCKWISE,
    D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE, CLSID_D2D1GaussianBlur,
};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11RenderTargetView,
    ID3D11ShaderResourceView, ID3D11Texture2D, D3D11_BIND_RENDER_TARGET,
    D3D11_BIND_SHADER_RESOURCE, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT,
    DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
    DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Dwm::{
    DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMWA_SYSTEMBACKDROP_TYPE,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DWMWCP_ROUND,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    IDXGIDevice, IDXGIDevice3, IDXGIFactory2, IDXGISurface, IDXGISwapChain1, DXGI_SCALING_STRETCH,
    DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT,
};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnLoad,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE, WDA_NONE,
};

/// Shared HLSL Liquid Glass renderer + lazy GPU live-backdrop state.
pub struct LiquidGlassRuntime {
    pub renderer: LiquidGlassRenderer,
    pub backdrop: BackdropManager,
    pub live_capture_allowed: bool,
}

/// Shared GPU graphics context (one per process, reused across Dock, Dynamic Island, Start, Spotlight).
pub struct GfxContext {
    pub d3d_device: ID3D11Device,
    pub d3d_context: ID3D11DeviceContext,
    pub dxgi_factory: IDXGIFactory2,
    pub d2d_factory: ID2D1Factory1,
    pub d2d_device: ID2D1Device,
    pub dcomp_device: IDCompositionDevice,
    pub dwrite: IDWriteFactory,
    pub wic: IWICImagingFactory,
    pub liquid_glass: Option<Rc<RefCell<LiquidGlassRuntime>>>,
    live_backdrop_active: Cell<bool>,
}

impl GfxContext {
    pub fn new() -> Result<Self> {
        unsafe {
            let mut d3d_device = None;
            let mut d3d_context = None;
            let feature_levels = [D3D_FEATURE_LEVEL_11_0];
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&feature_levels),
                D3D11_SDK_VERSION,
                Some(&mut d3d_device),
                None,
                Some(&mut d3d_context),
            )?;
            let d3d_device = d3d_device.unwrap();
            let d3d_context = d3d_context.unwrap();
            let dxgi_device: IDXGIDevice = d3d_device.cast()?;
            let adapter = dxgi_device.GetAdapter()?;
            let dxgi_factory: IDXGIFactory2 = adapter.GetParent()?;

            let d2d_factory: ID2D1Factory1 =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let d2d_device = d2d_factory.CreateDevice(&dxgi_device)?;
            let dcomp_device: IDCompositionDevice = DCompositionCreateDevice(&dxgi_device)?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let wic: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;

            let primary_bounds = primary_monitor_rect();
            let liquid_glass = LiquidGlassRenderer::new(&d3d_device).ok().map(|renderer| {
                let backdrop = BackdropManager::new(primary_bounds);
                Rc::new(RefCell::new(LiquidGlassRuntime {
                    renderer,
                    backdrop,
                    live_capture_allowed: true,
                }))
            });

            Ok(Self {
                d3d_device,
                d3d_context,
                dxgi_factory,
                d2d_factory,
                d2d_device,
                dcomp_device,
                dwrite,
                wic,
                liquid_glass,
                live_backdrop_active: Cell::new(false),
            })
        }
    }

    pub fn set_live_capture_allowed(&self, allowed: bool) {
        let released = if let Some(lg) = &self.liquid_glass {
            let mut rt = lg.borrow_mut();
            rt.live_capture_allowed = allowed;
            if !allowed {
                self.live_backdrop_active.set(false);
                rt.backdrop.release_live()
            } else {
                false
            }
        } else {
            false
        };
        if released {
            self.trim_gpu_memory();
        }
    }

    /// Non-blocking live desktop poll (returns `true` only when a fresh desktop frame arrived).
    pub fn poll_live_backdrop(&self) -> bool {
        let Some(lg) = &self.liquid_glass else {
            return false;
        };
        let mut rt = lg.borrow_mut();
        if !rt.live_capture_allowed {
            return false;
        }
        let updated = rt
            .backdrop
            .poll_live_frame(&self.d3d_device, &self.d3d_context);
        self.live_backdrop_active
            .set(rt.backdrop.has_live_resources());
        updated
    }

    /// Releases DXGI Desktop Duplication resources if active.
    /// O(1) no-op (without touching `RefCell`) when already inactive.
    /// Returns `true` only when GPU live-capture buffers were actually freed.
    pub fn release_live_backdrop(&self) -> bool {
        if !self.live_backdrop_active.replace(false) {
            return false;
        }
        if let Some(lg) = &self.liquid_glass {
            return lg.borrow_mut().backdrop.release_live();
        }
        false
    }

    pub fn on_display_changed(&self, mon_bounds: RECT) {
        let released = if let Some(lg) = &self.liquid_glass {
            self.live_backdrop_active.set(false);
            lg.borrow_mut().backdrop.on_display_changed(mon_bounds)
        } else {
            false
        };
        if released {
            self.trim_gpu_memory();
        }
    }

    /// Asks DXGI to release temporary GPU/staging allocations after dropping idle popup surfaces
    /// or live backdrop buffers.
    pub fn trim_gpu_memory(&self) {
        unsafe {
            self.d3d_context.Flush();
            if let Ok(dxgi3) = self.d3d_device.cast::<IDXGIDevice3>() {
                dxgi3.Trim();
            }
            let _ = self.dcomp_device.Commit();
        }
    }

    pub fn create_text_format(
        &self,
        size: f32,
        weight: FontWeight,
        align: TextAlign,
        wrap: bool,
    ) -> Result<IDWriteTextFormat> {
        unsafe {
            let dw_weight: DWRITE_FONT_WEIGHT = match weight {
                FontWeight::Normal => DWRITE_FONT_WEIGHT_NORMAL,
                FontWeight::SemiBold => DWRITE_FONT_WEIGHT_SEMI_BOLD,
                FontWeight::Bold => DWRITE_FONT_WEIGHT_BOLD,
            };
            let fmt = self.dwrite.CreateTextFormat(
                w!("Segoe UI Variable Display"),
                None,
                dw_weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!("en-us"),
            )?;
            let ta = match align {
                TextAlign::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                TextAlign::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                TextAlign::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            };
            fmt.SetTextAlignment(ta)?;
            fmt.SetParagraphAlignment(if wrap {
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR
            } else {
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER
            })?;
            fmt.SetWordWrapping(if wrap {
                DWRITE_WORD_WRAPPING_WRAP
            } else {
                DWRITE_WORD_WRAPPING_NO_WRAP
            })?;
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                delimiter: 0,
                delimiterCount: 0,
            };
            let ellipsis = self.dwrite.CreateEllipsisTrimmingSign(&fmt)?;
            fmt.SetTrimming(&trimming, &ellipsis)?;
            Ok(fmt)
        }
    }

    /// Decodes an in-memory PNG/JPEG/ICO byte slice directly into a GPU `ID2D1Bitmap1`.
    pub fn load_bitmap_from_bytes(
        &self,
        dc: &ID2D1DeviceContext,
        bytes: &[u8],
    ) -> Result<ID2D1Bitmap1> {
        unsafe {
            let stream = self.wic.CreateStream()?;
            stream.InitializeFromMemory(bytes)?;
            let decoder = self.wic.CreateDecoderFromStream(
                &stream,
                std::ptr::null(),
                WICDecodeMetadataCacheOnLoad,
            )?;
            let frame = decoder.GetFrame(0)?;
            let converter = self.wic.CreateFormatConverter()?;
            converter.Initialize(
                &frame,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )?;
            dc.CreateBitmapFromWicBitmap(&converter, None)
        }
    }

    /// Creates a GPU `ID2D1Bitmap1` from raw premultiplied BGRA pixels.
    pub fn load_bitmap_from_bgra(
        &self,
        dc: &ID2D1DeviceContext,
        width: u32,
        height: u32,
        bgra: &[u8],
    ) -> Result<ID2D1Bitmap1> {
        unsafe {
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            };
            dc.CreateBitmap(
                windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_U { width, height },
                Some(bgra.as_ptr() as *const _),
                width * 4,
                &props,
            )
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum FontWeight {
    Normal,
    SemiBold,
    #[allow(dead_code)]
    Bold,
}

#[derive(Debug, Clone, Copy)]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackdropMode {
    None,
    SmokedAcrylic,
    LiquidGlass,
}

pub fn backdrop_mode_for(cfg: &AppConfig) -> BackdropMode {
    if !cfg.acrylic_backdrop {
        BackdropMode::None
    } else {
        match cfg.theme {
            ThemePreset::SmokedObsidian => BackdropMode::SmokedAcrylic,
            ThemePreset::LiquidGlass => BackdropMode::LiquidGlass,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurfaceRole {
    DockCapsule,
    IslandPill,
    ControlCenterTray,
    DenseOverlay,
}

#[allow(dead_code, clippy::enum_variant_names)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlassButtonStyle {
    /// Dark smoked translucent liquid glass capsule (idle / OFF state)
    DarkGlass,
    /// Luminous frosted white glass capsule (active toggle / primary pill like liquidglass.onemorethink.dev)
    LightGlass,
    /// Tinted accent liquid glass capsule (e.g., iOS blue Wi-Fi/BT, warm amber Night Light)
    TintedGlass { r: u8, g: u8, b: u8 },
}

#[derive(Debug, Clone, Copy)]
pub struct LiquidDropletParams {
    pub rect: D2D_RECT_F,
    pub radius: f32,
    pub opacity: f32,
    /// Dominant icon or neighbor accent color `(r, g, b)` bleeding onto the upper curved glass rim.
    pub accent_rgb: (f32, f32, f32),
    /// Accent glow intensity (`0.0..=1.0`).
    pub accent_strength: f32,
    /// `0.0` = Dock hover droplet (rich refraction), `1.0` = sheer slider/toggle crystal lens.
    pub sheer_center: f32,
}

#[derive(Debug, Clone, Copy)]
pub struct ThemeTokens {
    pub is_liquid: bool,
    pub text_primary: (f32, f32, f32, f32),
    pub text_secondary: (f32, f32, f32, f32),
    pub text_muted: (f32, f32, f32, f32),
    pub divider: (f32, f32, f32, f32),
    pub recessed_well: (f32, f32, f32, f32),
    pub recessed_rim: (f32, f32, f32, f32),
    pub hover_fill: (f32, f32, f32, f32),
    pub hover_rim: (f32, f32, f32, f32),
    pub active_pill_fill: (f32, f32, f32, f32),
    pub active_pill_rim: (f32, f32, f32, f32),
}

impl ThemeTokens {
    pub fn from_config(cfg: &AppConfig) -> Self {
        if cfg.is_liquid_glass() {
            Self {
                is_liquid: true,
                text_primary: (1.0, 1.0, 1.0, 1.0),
                text_secondary: (0.90, 0.94, 0.99, 0.94),
                text_muted: (0.76, 0.82, 0.90, 0.88),
                divider: (1.0, 1.0, 1.0, 0.16),
                recessed_well: (0.05, 0.08, 0.14, 0.44),
                recessed_rim: (1.0, 1.0, 1.0, 0.24),
                hover_fill: (1.0, 1.0, 1.0, 0.18),
                hover_rim: (1.0, 1.0, 1.0, 0.36),
                active_pill_fill: (1.0, 1.0, 1.0, 0.24),
                active_pill_rim: (1.0, 1.0, 1.0, 0.44),
            }
        } else {
            Self {
                is_liquid: false,
                text_primary: (0.96, 0.97, 0.99, 0.98),
                text_secondary: (0.80, 0.84, 0.90, 0.92),
                text_muted: (0.62, 0.66, 0.74, 0.88),
                divider: (1.0, 1.0, 1.0, 0.10),
                recessed_well: (0.03, 0.035, 0.05, 0.82),
                recessed_rim: (1.0, 1.0, 1.0, 0.12),
                hover_fill: (1.0, 1.0, 1.0, 0.10),
                hover_rim: (1.0, 1.0, 1.0, 0.16),
                active_pill_fill: (1.0, 1.0, 1.0, 0.17),
                active_pill_rim: (1.0, 1.0, 1.0, 0.22),
            }
        }
    }
}

struct GlassScratch {
    w: u32,
    h: u32,
    _tex: ID3D11Texture2D,
    rtv: ID3D11RenderTargetView,
    bitmap: ID2D1Bitmap1,
}

/// Hardware-accelerated DirectComposition surface bound to a `WS_EX_NOREDIRECTIONBITMAP` HWND.
pub struct CompositionSurface {
    pub hwnd: HWND,
    pub width: u32,
    pub height: u32,
    pub dpi_scale: f32,
    pub swapchain: IDXGISwapChain1,
    pub dc: ID2D1DeviceContext,
    d3d_device: ID3D11Device,
    d3d_context: ID3D11DeviceContext,
    rtv: Option<ID3D11RenderTargetView>,
    liquid_glass: Option<Rc<RefCell<LiquidGlassRuntime>>>,
    card_scratch: RefCell<Option<GlassScratch>>,
    refract_snap: RefCell<Option<(u32, u32, ID3D11Texture2D, ID3D11ShaderResourceView)>>,
    clip_depth: Cell<u32>,
    blur_dc: ID2D1DeviceContext,
    d2d_factory: ID2D1Factory1,
    solid_brush: ID2D1SolidColorBrush,
    blur_brush: ID2D1SolidColorBrush,
    lg_panel_fill: ID2D1LinearGradientBrush,
    lg_capsule_fill: ID2D1LinearGradientBrush,
    lg_rim_stroke: ID2D1LinearGradientBrush,
    #[allow(dead_code)]
    lg_btn_fresnel_rim: ID2D1LinearGradientBrush,
    #[allow(dead_code)]
    lg_btn_sheen: ID2D1LinearGradientBrush,
    pub _target: IDCompositionTarget,
    pub _visual: IDCompositionVisual,
    blur_effect: Option<ID2D1Effect>,
}

impl CompositionSurface {
    pub fn new(gfx: &GfxContext, hwnd: HWND, width: u32, height: u32, dpi_scale: f32) -> Result<Self> {
        let width = width.max(2);
        let height = height.max(2);
        unsafe {
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: width,
                Height: height,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                Stereo: false.into(),
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                Flags: 0,
            };

            let swapchain = gfx
                .dxgi_factory
                .CreateSwapChainForComposition(&gfx.d3d_device, &desc, None)?;

            let dc = gfx
                .d2d_device
                .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            let blur_dc = gfx
                .d2d_device
                .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            dc.SetDpi(96.0 * dpi_scale, 96.0 * dpi_scale);
            blur_dc.SetDpi(96.0 * dpi_scale, 96.0 * dpi_scale);

            let white = D2D1_COLOR_F {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 1.0,
            };
            let solid_brush = dc.CreateSolidColorBrush(&white, None)?;
            let blur_brush = blur_dc.CreateSolidColorBrush(&white, None)?;

            let lg_panel_fill = create_linear_gradient_brush(
                &dc,
                &[
                    stop(0.00, 0.92, 0.95, 1.0, 0.16),
                    stop(0.50, 0.14, 0.18, 0.26, 0.24),
                    stop(1.00, 0.85, 0.92, 1.0, 0.10),
                ],
            )?;
            let lg_capsule_fill = create_linear_gradient_brush(
                &dc,
                &[
                    stop(0.00, 0.96, 0.98, 1.0, 0.22),
                    stop(0.52, 0.14, 0.18, 0.26, 0.24),
                    stop(1.00, 0.88, 0.94, 1.0, 0.14),
                ],
            )?;
            let lg_rim_stroke = create_linear_gradient_brush(
                &dc,
                &[
                    stop(0.00, 1.0, 1.0, 1.0, 0.65),
                    stop(0.35, 0.94, 0.97, 1.0, 0.28),
                    stop(0.70, 0.90, 0.95, 1.0, 0.18),
                    stop(1.00, 0.96, 0.98, 1.0, 0.44),
                ],
            )?;
            let lg_btn_fresnel_rim = create_linear_gradient_brush(
                &dc,
                &[
                    stop(0.00, 1.0, 1.0, 1.0, 0.78),
                    stop(0.24, 0.95, 0.97, 1.0, 0.20),
                    stop(0.52, 0.90, 0.94, 1.0, 0.06),
                    stop(0.78, 0.94, 0.97, 1.0, 0.22),
                    stop(1.00, 0.97, 0.99, 1.0, 0.52),
                ],
            )?;
            let lg_btn_sheen = create_linear_gradient_brush(
                &dc,
                &[
                    stop(0.00, 1.0, 1.0, 1.0, 0.22),
                    stop(0.38, 0.94, 0.97, 1.0, 0.04),
                    stop(0.76, 0.90, 0.94, 1.0, 0.01),
                    stop(1.00, 0.94, 0.97, 1.0, 0.10),
                ],
            )?;

            let target = gfx.dcomp_device.CreateTargetForHwnd(hwnd, true)?;
            let visual = gfx.dcomp_device.CreateVisual()?;
            visual.SetContent(&swapchain)?;
            target.SetRoot(&visual)?;
            gfx.dcomp_device.Commit()?;

            let blur_effect = dc.CreateEffect(&CLSID_D2D1GaussianBlur).ok();

            let mut surface = Self {
                hwnd,
                width,
                height,
                dpi_scale,
                swapchain,
                dc,
                d3d_device: gfx.d3d_device.clone(),
                d3d_context: gfx.d3d_context.clone(),
                rtv: None,
                liquid_glass: gfx.liquid_glass.clone(),
                card_scratch: RefCell::new(None),
                refract_snap: RefCell::new(None),
                clip_depth: Cell::new(0),
                blur_dc,
                d2d_factory: gfx.d2d_factory.clone(),
                solid_brush,
                blur_brush,
                lg_panel_fill,
                lg_capsule_fill,
                lg_rim_stroke,
                lg_btn_fresnel_rim,
                lg_btn_sheen,
                _target: target,
                _visual: visual,
                blur_effect,
            };
            surface.bind_backbuffer()?;
            Ok(surface)
        }
    }

    fn bind_backbuffer(&mut self) -> Result<()> {
        unsafe {
            let backbuffer: ID3D11Texture2D = self.swapchain.GetBuffer(0)?;
            let mut rtv = None;
            let _ = self
                .d3d_device
                .CreateRenderTargetView(&backbuffer, None, Some(&mut rtv));
            self.rtv = rtv;

            let surface: IDXGISurface = backbuffer.cast()?;
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0 * self.dpi_scale,
                dpiY: 96.0 * self.dpi_scale,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                ..Default::default()
            };
            let bitmap = self.dc.CreateBitmapFromDxgiSurface(&surface, Some(&props))?;
            self.dc.SetTarget(&bitmap);
            Ok(())
        }
    }

    pub fn resize(&mut self, width: u32, height: u32, dpi_scale: f32) -> Result<()> {
        let width = width.max(2);
        let height = height.max(2);
        if self.width == width && self.height == height && (self.dpi_scale - dpi_scale).abs() < 0.01 {
            return Ok(());
        }
        unsafe {
            self.dc.SetTarget(None);
            self.rtv = None;
            *self.card_scratch.borrow_mut() = None;
            *self.refract_snap.borrow_mut() = None;
            self.d3d_context.OMSetRenderTargets(None, None);
            self.d3d_context.Flush();
            if let Err(err) = self.swapchain.ResizeBuffers(
                2,
                width,
                height,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                Default::default(),
            ) {
                let _ = self.bind_backbuffer();
                return Err(err);
            }
            self.width = width;
            self.height = height;
            self.dpi_scale = dpi_scale;
            self.dc.SetDpi(96.0 * dpi_scale, 96.0 * dpi_scale);
            self.bind_backbuffer()?;
        }
        Ok(())
    }

    pub fn begin_draw(&self) {
        unsafe {
            self.dc.BeginDraw();
            self.dc.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));
        }
    }

    pub fn end_draw(&self) {
        unsafe {
            let _ = self.dc.EndDraw(None, None);
            let _ = self.swapchain.Present(1, Default::default());
        }
    }

    pub fn brush(&self, r: f32, g: f32, b: f32, a: f32) -> Option<ID2D1SolidColorBrush> {
        unsafe {
            self.solid_brush.SetColor(&D2D1_COLOR_F { r, g, b, a });
        }
        Some(self.solid_brush.clone())
    }

    /// Draws a Smoked Black Glass rounded surface with layered soft shadow and subtle silver-white border sheen.
    pub fn draw_smoked_glass(&self, rect: D2D_RECT_F, radius: f32, opacity: f32, draw_shadow: bool) {
        unsafe {
            if draw_shadow {
                // Fast multi-ring GPU soft drop shadow (zero CPU blur cost)
                for i in (1..=4).rev() {
                    let spread = i as f32 * 2.8;
                    let y_off = i as f32 * 1.4;
                    let alpha = 0.085 * (5 - i) as f32 / 4.0;
                    if let Some(sb) = self.brush(0.0, 0.0, 0.0, alpha) {
                        let rr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: rect.left - spread,
                                top: rect.top - spread * 0.4 + y_off,
                                right: rect.right + spread,
                                bottom: rect.bottom + spread + y_off,
                            },
                            radiusX: radius + spread * 0.6,
                            radiusY: radius + spread * 0.6,
                        };
                        self.dc.FillRoundedRectangle(&rr, &sb);
                    }
                }
            }

            let rr = D2D1_ROUNDED_RECT {
                rect,
                radiusX: radius,
                radiusY: radius,
            };

            // Pure neutral smoked black glass (zero blue/green tint; low alpha lets DWM Acrylic shine through)
            if let Some(fill) = self.brush(0.055, 0.058, 0.064, opacity.clamp(0.15, 0.96)) {
                self.dc.FillRoundedRectangle(&rr, &fill);
            }

            // Crisp hairline silver-white glass rim
            if let Some(rim) = self.brush(1.0, 1.0, 1.0, 0.14) {
                let inset = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: rect.left + 0.5,
                        top: rect.top + 0.5,
                        right: rect.right - 0.5,
                        bottom: rect.bottom - 0.5,
                    },
                    radiusX: (radius - 0.5).max(0.0),
                    radiusY: (radius - 0.5).max(0.0),
                };
                self.dc.DrawRoundedRectangle(&inset, &rim, 1.0, None);
            }
        }
    }

    pub fn fill_lg_panel(&self, rect: D2D_RECT_F, radius: f32, opacity: f32) {
        unsafe {
            self.lg_panel_fill
                .SetStartPoint(D2D_POINT_2F { x: rect.left, y: rect.top });
            self.lg_panel_fill
                .SetEndPoint(D2D_POINT_2F { x: rect.left, y: rect.bottom });
            self.lg_panel_fill.SetOpacity(opacity.clamp(0.0, 1.0));
            let rr = D2D1_ROUNDED_RECT {
                rect,
                radiusX: radius,
                radiusY: radius,
            };
            self.dc.FillRoundedRectangle(&rr, &self.lg_panel_fill);
        }
    }

    pub fn fill_lg_capsule(&self, rect: D2D_RECT_F, radius: f32, opacity: f32) {
        unsafe {
            self.lg_capsule_fill
                .SetStartPoint(D2D_POINT_2F { x: rect.left, y: rect.top });
            self.lg_capsule_fill
                .SetEndPoint(D2D_POINT_2F { x: rect.left, y: rect.bottom });
            self.lg_capsule_fill.SetOpacity(opacity.clamp(0.0, 1.0));
            let rr = D2D1_ROUNDED_RECT {
                rect,
                radiusX: radius,
                radiusY: radius,
            };
            self.dc.FillRoundedRectangle(&rr, &self.lg_capsule_fill);
        }
    }

    pub fn stroke_lg_rim(&self, rect: D2D_RECT_F, radius: f32, width: f32, inset: f32, opacity: f32) {
        unsafe {
            self.lg_rim_stroke
                .SetStartPoint(D2D_POINT_2F { x: rect.left, y: rect.top });
            self.lg_rim_stroke
                .SetEndPoint(D2D_POINT_2F { x: rect.right, y: rect.bottom });
            self.lg_rim_stroke.SetOpacity(opacity.clamp(0.0, 1.0));
            let rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: rect.left + inset,
                    top: rect.top + inset,
                    right: rect.right - inset,
                    bottom: rect.bottom - inset,
                },
                radiusX: (radius - inset).max(0.0),
                radiusY: (radius - inset).max(0.0),
            };
            self.dc.DrawRoundedRectangle(&rr, &self.lg_rim_stroke, width, None);
        }
    }

    fn draw_soft_shadow(&self, rect: D2D_RECT_F, radius: f32, base_alpha: f32) {
        unsafe {
            for i in (1..=4).rev() {
                let spread = i as f32 * 2.8;
                let y_off = i as f32 * 1.4;
                let alpha = base_alpha * (5 - i) as f32 / 4.0;
                if let Some(sb) = self.brush(0.0, 0.0, 0.0, alpha) {
                    let rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: rect.left - spread,
                            top: rect.top - spread * 0.4 + y_off,
                            right: rect.right + spread,
                            bottom: rect.bottom + spread + y_off,
                        },
                        radiusX: radius + spread * 0.6,
                        radiusY: radius + spread * 0.6,
                    };
                    self.dc.FillRoundedRectangle(&rr, &sb);
                }
            }
        }
    }

    fn is_dc_transform_identity(&self) -> bool {
        let mut m = windows::Foundation::Numerics::Matrix3x2::identity();
        unsafe {
            self.dc.GetTransform(&mut m);
        }
        (m.M11 - 1.0).abs() < 1e-4
            && m.M12.abs() < 1e-4
            && m.M21.abs() < 1e-4
            && (m.M22 - 1.0).abs() < 1e-4
            && m.M31.abs() < 1e-4
            && m.M32.abs() < 1e-4
    }

    fn client_origin_px(&self) -> (i32, i32) {
        unsafe {
            let mut pt = POINT { x: 0, y: 0 };
            if ClientToScreen(self.hwnd, &mut pt).as_bool() {
                return (pt.x, pt.y);
            }
            let mut rc = RECT::default();
            if GetWindowRect(self.hwnd, &mut rc).is_ok() {
                return (rc.left, rc.top);
            }
            (0, 0)
        }
    }

    fn ensure_card_scratch(&self, min_w: u32, min_h: u32) -> bool {
        let need_alloc = {
            let guard = self.card_scratch.borrow();
            match guard.as_ref() {
                Some(s) => s.w < min_w || s.h < min_h,
                None => true,
            }
        };
        if !need_alloc {
            return true;
        }
        let w = min_w.next_power_of_two().clamp(64, 2048);
        let h = min_h.next_power_of_two().clamp(64, 2048);
        unsafe {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE).0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let mut tex = None;
            if self
                .d3d_device
                .CreateTexture2D(&desc, None, Some(&mut tex))
                .is_err()
            {
                return false;
            }
            let Some(tex) = tex else {
                return false;
            };
            let mut rtv = None;
            if self
                .d3d_device
                .CreateRenderTargetView(&tex, None, Some(&mut rtv))
                .is_err()
            {
                return false;
            }
            let Some(rtv) = rtv else {
                return false;
            };
            let Ok(dxgi_surf) = tex.cast::<IDXGISurface>() else {
                return false;
            };
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                ..Default::default()
            };
            let Ok(bitmap) = self.dc.CreateBitmapFromDxgiSurface(&dxgi_surf, Some(&props)) else {
                return false;
            };
            *self.card_scratch.borrow_mut() = Some(GlassScratch {
                w,
                h,
                _tex: tex,
                rtv,
                bitmap,
            });
            true
        }
    }

    /// Releases the cached swapchain snapshot (`refract_snap`) and offscreen glass scratch
    /// texture so hidden popups do not retain extra GPU surfaces in VRAM.
    pub fn release_refract_snap(&self) {
        *self.refract_snap.borrow_mut() = None;
        *self.card_scratch.borrow_mut() = None;
    }

    fn ensure_refract_snap(&self, w: u32, h: u32) -> bool {
        let need_alloc = {
            let guard = self.refract_snap.borrow();
            match guard.as_ref() {
                Some((sw, sh, _, _)) => *sw != w || *sh != h,
                None => true,
            }
        };
        if !need_alloc {
            return true;
        }
        unsafe {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let mut tex = None;
            if self
                .d3d_device
                .CreateTexture2D(&desc, None, Some(&mut tex))
                .is_err()
            {
                return false;
            }
            let Some(tex) = tex else {
                return false;
            };
            let mut srv = None;
            if self
                .d3d_device
                .CreateShaderResourceView(&tex, None, Some(&mut srv))
                .is_err()
            {
                return false;
            }
            let Some(srv) = srv else {
                return false;
            };
            *self.refract_snap.borrow_mut() = Some((w, h, tex, srv));
            true
        }
    }

    /// Renders optical HLSL Liquid Glass for `rect`.
    /// When `prefer_direct` is true and no D2D clip/transform is active, executes a direct
    /// `dc.EndDraw()` -> D3D11 draw to cached swapchain RTV -> `dc.BeginDraw()` handoff.
    /// Otherwise renders the exact same HLSL shader into a cached offscreen D3D11 texture and
    /// composites via `dc.DrawBitmap` + `dc.Flush` so active D2D layers/clips/transforms stay valid.
    #[allow(clippy::too_many_arguments)]
    fn try_draw_hlsl_glass_ext(
        &self,
        cfg: &AppConfig,
        rect: D2D_RECT_F,
        radius: f32,
        role_id: f32,
        hovered_or_sheer: f32,
        bulge_axis_dip: f32,
        bulge_sigma_dip: f32,
        bulge_amp_dip: f32,
        bulge_vertical: bool,
        opacity: f32,
        accent_rgb: [f32; 3],
        accent_strength: f32,
        prefer_direct: bool,
    ) -> bool {
        if rect.right <= rect.left + 0.5 || rect.bottom <= rect.top + 0.5 || opacity <= 0.002 {
            return false;
        }
        let Some(lg_rc) = &self.liquid_glass else {
            return false;
        };
        let lg = lg_rc.borrow();

        let dpi = self.dpi_scale.max(0.5);
        let rect_px = [
            rect.left * dpi,
            rect.top * dpi,
            rect.right * dpi,
            rect.bottom * dpi,
        ];
        let bulge_axis_px = bulge_axis_dip * dpi;
        let bulge_sigma_px = (bulge_sigma_dip * dpi).max(1.0);
        let bulge_amp_px = (bulge_amp_dip * dpi).max(0.0);

        let (origin_x, origin_y) = self.client_origin_px();
        let center_px = (
            origin_x + ((rect_px[0] + rect_px[2]) * 0.5).round() as i32,
            origin_y + ((rect_px[1] + rect_px[3]) * 0.5).round() as i32,
        );
        let fallback_bounds = monitor_rect_for_hwnd(self.hwnd);
        let want_live = cfg.glass_live_refraction && lg.live_capture_allowed;
        let (backdrop_srv, monitor_bounds, backdrop_mode) = if want_live {
            match lg.backdrop.active_live_backdrop(center_px) {
                Some((srv, bounds)) => (Some(srv), bounds, GlassBackdropMode::Desktop),
                None => (None, fallback_bounds, GlassBackdropMode::None),
            }
        } else {
            (None, fallback_bounds, GlassBackdropMode::None)
        };

        let can_direct =
            prefer_direct && self.rtv.is_some() && self.clip_depth.get() == 0 && self.is_dc_transform_identity();

        if can_direct {
            let Some(rtv) = &self.rtv else {
                return false;
            };
            let params = GlassDrawParams {
                rect_px,
                rt_size_px: (self.width, self.height),
                origin_screen_px: (origin_x as f32, origin_y as f32),
                monitor_bounds,
                radius_px: radius * dpi,
                dpi_scale: dpi,
                refraction: cfg.glass_refraction,
                dispersion: cfg.glass_dispersion,
                frost: cfg.glass_frost,
                tint: cfg.glass_tint,
                role_id,
                hovered: hovered_or_sheer,
                bulge_x_px: bulge_axis_px,
                bulge_sigma_px,
                bulge_amp_px,
                bulge_vertical,
                opacity: opacity.clamp(0.0, 1.0),
                accent_rgb,
                accent_strength: accent_strength.clamp(0.0, 1.0),
                backdrop_mode,
            };
            unsafe {
                let mut saved_transform = windows::Foundation::Numerics::Matrix3x2::identity();
                self.dc.GetTransform(&mut saved_transform);
                if self.dc.EndDraw(None, None).is_err() {
                    self.dc.BeginDraw();
                    self.dc.SetTransform(&saved_transform);
                    return false;
                }
                lg.renderer
                    .draw(&self.d3d_context, rtv, backdrop_srv, &params);
                self.dc.BeginDraw();
                self.dc.SetTransform(&saved_transform);
            }
            return true;
        }

        // Safe clipped/transformed/card/droplet path: render HLSL into cached GPU scratch texture,
        // then composite through Direct2D without ending the active D2D batch or layer stack.
        let bulge_pad = bulge_amp_px.ceil() + 2.0;
        let (pad_x, pad_y) = if bulge_vertical {
            (bulge_pad, 2.0)
        } else {
            (2.0, bulge_pad)
        };
        let x0 = (rect_px[0] - pad_x).floor();
        let y0 = (rect_px[1] - pad_y).floor();
        let px_w = ((rect_px[2] + pad_x).ceil() - x0) as i32;
        let px_h = ((rect_px[3] + pad_y).ceil() - y0) as i32;
        let px_w = px_w.clamp(2, 2048) as u32;
        let px_h = px_h.clamp(2, 2048) as u32;
        if !self.ensure_card_scratch(px_w, px_h) {
            return false;
        }
        let guard = self.card_scratch.borrow();
        let Some(scratch) = guard.as_ref() else {
            return false;
        };
        let local_params = GlassDrawParams {
            rect_px: [
                rect_px[0] - x0,
                rect_px[1] - y0,
                rect_px[2] - x0,
                rect_px[3] - y0,
            ],
            rt_size_px: (scratch.w, scratch.h),
            origin_screen_px: (origin_x as f32 + x0, origin_y as f32 + y0),
            monitor_bounds,
            radius_px: radius * dpi,
            dpi_scale: dpi,
            refraction: cfg.glass_refraction,
            dispersion: cfg.glass_dispersion,
            frost: cfg.glass_frost,
            tint: cfg.glass_tint,
            role_id,
            hovered: hovered_or_sheer,
            bulge_x_px: if bulge_vertical {
                bulge_axis_px - y0
            } else {
                bulge_axis_px - x0
            },
            bulge_sigma_px,
            bulge_amp_px,
            bulge_vertical,
            opacity: opacity.clamp(0.0, 1.0),
            accent_rgb,
            accent_strength: accent_strength.clamp(0.0, 1.0),
            backdrop_mode,
        };
        unsafe {
            self.d3d_context
                .ClearRenderTargetView(&scratch.rtv, &[0.0, 0.0, 0.0, 0.0]);
            lg.renderer
                .draw(&self.d3d_context, &scratch.rtv, backdrop_srv, &local_params);

            let src_rect = D2D_RECT_F {
                left: 0.0,
                top: 0.0,
                right: px_w as f32,
                bottom: px_h as f32,
            };
            let dest_rect = D2D_RECT_F {
                left: x0 / dpi,
                top: y0 / dpi,
                right: (x0 + px_w as f32) / dpi,
                bottom: (y0 + px_h as f32) / dpi,
            };
            self.dc.DrawBitmap(
                &scratch.bitmap,
                Some(&dest_rect),
                1.0,
                D2D1_INTERPOLATION_MODE_LINEAR,
                Some(&src_rect),
                None,
            );
            let _ = self.dc.Flush(None, None);
        }
        true
    }

    fn try_draw_hlsl_glass(
        &self,
        cfg: &AppConfig,
        rect: D2D_RECT_F,
        radius: f32,
        role_id: f32,
        hovered: bool,
        prefer_direct: bool,
    ) -> bool {
        self.try_draw_hlsl_glass_ext(
            cfg,
            rect,
            radius,
            role_id,
            if hovered { 1.0 } else { 0.0 },
            0.0,
            1.0,
            0.0,
            false,
            1.0,
            [1.0, 1.0, 1.0],
            0.0,
            prefer_direct,
        )
    }

    /// Builds a rounded-capsule PathGeometry with subtle organic surface-tension bulges
    /// on the top/bottom edges (`bulge_vertical == false`) or left/right edges (`bulge_vertical == true`).
    fn create_bulged_capsule_geometry(
        &self,
        rect: D2D_RECT_F,
        radius: f32,
        bulge_axis: f32,
        amp: f32,
        bulge_vertical: bool,
    ) -> Option<ID2D1Geometry> {
        if bulge_vertical {
            return self.create_vertical_bulged_capsule_geometry(rect, radius, bulge_axis, amp);
        }
        let w = rect.right - rect.left;
        let h = rect.bottom - rect.top;
        if w <= 2.0 || h <= 2.0 {
            return None;
        }
        let r = radius.clamp(0.0, (w * 0.5).min(h * 0.5));
        let straight_l = rect.left + r;
        let straight_r = rect.right - r;
        let half_span = 46.0_f32;
        if straight_r - straight_l < 24.0 || amp <= 0.05 {
            return None;
        }
        let bx = bulge_axis.clamp(straight_l + 6.0, straight_r - 6.0);
        // Smoothly taper amplitude near endcaps so corners stay geometrically crisp
        let margin_l = (bx - straight_l) / 28.0;
        let margin_r = (straight_r - bx) / 28.0;
        let eff_amp = amp * margin_l.min(margin_r).clamp(0.0, 1.0);
        if eff_amp <= 0.05 {
            return None;
        }
        let b0 = (bx - half_span).max(straight_l);
        let b1 = (bx + half_span).min(straight_r);
        let span_l = (bx - b0).max(1.0);
        let span_r = (b1 - bx).max(1.0);

        unsafe {
            let path = self.d2d_factory.CreatePathGeometry().ok()?;
            let sink = path.Open().ok()?;
            sink.BeginFigure(
                D2D_POINT_2F {
                    x: straight_l,
                    y: rect.top,
                },
                D2D1_FIGURE_BEGIN_FILLED,
            );
            if b0 > straight_l + 0.5 {
                sink.AddLine(D2D_POINT_2F { x: b0, y: rect.top });
            }
            // Top edge upward swell (left half -> peak -> right half)
            sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                point1: D2D_POINT_2F {
                    x: b0 + span_l * 0.48,
                    y: rect.top,
                },
                point2: D2D_POINT_2F {
                    x: bx - span_l * 0.36,
                    y: rect.top - eff_amp,
                },
                point3: D2D_POINT_2F {
                    x: bx,
                    y: rect.top - eff_amp,
                },
            });
            sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                point1: D2D_POINT_2F {
                    x: bx + span_r * 0.36,
                    y: rect.top - eff_amp,
                },
                point2: D2D_POINT_2F {
                    x: b1 - span_r * 0.48,
                    y: rect.top,
                },
                point3: D2D_POINT_2F { x: b1, y: rect.top },
            });
            if b1 < straight_r - 0.5 {
                sink.AddLine(D2D_POINT_2F {
                    x: straight_r,
                    y: rect.top,
                });
            }
            // Top-right corner arc
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: D2D_POINT_2F {
                    x: rect.right,
                    y: rect.top + r,
                },
                size: D2D_SIZE_F {
                    width: r,
                    height: r,
                },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: D2D1_ARC_SIZE_SMALL,
            });
            // Right edge
            if rect.bottom - r > rect.top + r + 0.1 {
                sink.AddLine(D2D_POINT_2F {
                    x: rect.right,
                    y: rect.bottom - r,
                });
            }
            // Bottom-right corner arc
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: D2D_POINT_2F {
                    x: straight_r,
                    y: rect.bottom,
                },
                size: D2D_SIZE_F {
                    width: r,
                    height: r,
                },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: D2D1_ARC_SIZE_SMALL,
            });
            // Bottom edge downward swell (right half -> peak -> left half)
            if b1 < straight_r - 0.5 {
                sink.AddLine(D2D_POINT_2F {
                    x: b1,
                    y: rect.bottom,
                });
            }
            sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                point1: D2D_POINT_2F {
                    x: b1 - span_r * 0.48,
                    y: rect.bottom,
                },
                point2: D2D_POINT_2F {
                    x: bx + span_r * 0.36,
                    y: rect.bottom + eff_amp,
                },
                point3: D2D_POINT_2F {
                    x: bx,
                    y: rect.bottom + eff_amp,
                },
            });
            sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                point1: D2D_POINT_2F {
                    x: bx - span_l * 0.36,
                    y: rect.bottom + eff_amp,
                },
                point2: D2D_POINT_2F {
                    x: b0 + span_l * 0.48,
                    y: rect.bottom,
                },
                point3: D2D_POINT_2F {
                    x: b0,
                    y: rect.bottom,
                },
            });
            if b0 > straight_l + 0.5 {
                sink.AddLine(D2D_POINT_2F {
                    x: straight_l,
                    y: rect.bottom,
                });
            }
            // Bottom-left corner arc
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: D2D_POINT_2F {
                    x: rect.left,
                    y: rect.bottom - r,
                },
                size: D2D_SIZE_F {
                    width: r,
                    height: r,
                },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: D2D1_ARC_SIZE_SMALL,
            });
            // Left edge
            if rect.bottom - r > rect.top + r + 0.1 {
                sink.AddLine(D2D_POINT_2F {
                    x: rect.left,
                    y: rect.top + r,
                });
            }
            // Top-left corner arc
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: D2D_POINT_2F {
                    x: straight_l,
                    y: rect.top,
                },
                size: D2D_SIZE_F {
                    width: r,
                    height: r,
                },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: D2D1_ARC_SIZE_SMALL,
            });
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close().ok()?;
            Some(path.into())
        }
    }

    /// Builds a vertical rounded-capsule PathGeometry with cubic-Bezier surface-tension swells
    /// on the left and right edges centered at `bulge_y`.
    fn create_vertical_bulged_capsule_geometry(
        &self,
        rect: D2D_RECT_F,
        radius: f32,
        bulge_y: f32,
        amp: f32,
    ) -> Option<ID2D1Geometry> {
        let w = rect.right - rect.left;
        let h = rect.bottom - rect.top;
        if w <= 2.0 || h <= 2.0 {
            return None;
        }
        let r = radius.clamp(0.0, (w * 0.5).min(h * 0.5));
        let straight_t = rect.top + r;
        let straight_b = rect.bottom - r;
        let half_span = 46.0_f32;
        if straight_b - straight_t < 24.0 || amp <= 0.05 {
            return None;
        }
        let by = bulge_y.clamp(straight_t + 6.0, straight_b - 6.0);
        let margin_t = (by - straight_t) / 28.0;
        let margin_b = (straight_b - by) / 28.0;
        let eff_amp = amp * margin_t.min(margin_b).clamp(0.0, 1.0);
        if eff_amp <= 0.05 {
            return None;
        }
        let b0 = (by - half_span).max(straight_t);
        let b1 = (by + half_span).min(straight_b);
        let span_t = (by - b0).max(1.0);
        let span_b = (b1 - by).max(1.0);

        unsafe {
            let path = self.d2d_factory.CreatePathGeometry().ok()?;
            let sink = path.Open().ok()?;
            sink.BeginFigure(
                D2D_POINT_2F {
                    x: rect.left + r,
                    y: rect.top,
                },
                D2D1_FIGURE_BEGIN_FILLED,
            );
            // Top edge
            if rect.right - r > rect.left + r + 0.1 {
                sink.AddLine(D2D_POINT_2F {
                    x: rect.right - r,
                    y: rect.top,
                });
            }
            // Top-right corner arc
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: D2D_POINT_2F {
                    x: rect.right,
                    y: straight_t,
                },
                size: D2D_SIZE_F {
                    width: r,
                    height: r,
                },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: D2D1_ARC_SIZE_SMALL,
            });
            // Right edge outward (+X) swell
            if b0 > straight_t + 0.5 {
                sink.AddLine(D2D_POINT_2F {
                    x: rect.right,
                    y: b0,
                });
            }
            sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                point1: D2D_POINT_2F {
                    x: rect.right,
                    y: b0 + span_t * 0.48,
                },
                point2: D2D_POINT_2F {
                    x: rect.right + eff_amp,
                    y: by - span_t * 0.36,
                },
                point3: D2D_POINT_2F {
                    x: rect.right + eff_amp,
                    y: by,
                },
            });
            sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                point1: D2D_POINT_2F {
                    x: rect.right + eff_amp,
                    y: by + span_b * 0.36,
                },
                point2: D2D_POINT_2F {
                    x: rect.right,
                    y: b1 - span_b * 0.48,
                },
                point3: D2D_POINT_2F {
                    x: rect.right,
                    y: b1,
                },
            });
            if b1 < straight_b - 0.5 {
                sink.AddLine(D2D_POINT_2F {
                    x: rect.right,
                    y: straight_b,
                });
            }
            // Bottom-right corner arc
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: D2D_POINT_2F {
                    x: rect.right - r,
                    y: rect.bottom,
                },
                size: D2D_SIZE_F {
                    width: r,
                    height: r,
                },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: D2D1_ARC_SIZE_SMALL,
            });
            // Bottom edge
            if rect.right - r > rect.left + r + 0.1 {
                sink.AddLine(D2D_POINT_2F {
                    x: rect.left + r,
                    y: rect.bottom,
                });
            }
            // Bottom-left corner arc
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: D2D_POINT_2F {
                    x: rect.left,
                    y: straight_b,
                },
                size: D2D_SIZE_F {
                    width: r,
                    height: r,
                },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: D2D1_ARC_SIZE_SMALL,
            });
            // Left edge outward (-X) swell
            if b1 < straight_b - 0.5 {
                sink.AddLine(D2D_POINT_2F {
                    x: rect.left,
                    y: b1,
                });
            }
            sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                point1: D2D_POINT_2F {
                    x: rect.left,
                    y: b1 - span_b * 0.48,
                },
                point2: D2D_POINT_2F {
                    x: rect.left - eff_amp,
                    y: by + span_b * 0.36,
                },
                point3: D2D_POINT_2F {
                    x: rect.left - eff_amp,
                    y: by,
                },
            });
            sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                point1: D2D_POINT_2F {
                    x: rect.left - eff_amp,
                    y: by - span_t * 0.36,
                },
                point2: D2D_POINT_2F {
                    x: rect.left,
                    y: b0 + span_t * 0.48,
                },
                point3: D2D_POINT_2F {
                    x: rect.left,
                    y: b0,
                },
            });
            if b0 > straight_t + 0.5 {
                sink.AddLine(D2D_POINT_2F {
                    x: rect.left,
                    y: straight_t,
                });
            }
            // Top-left corner arc
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: D2D_POINT_2F {
                    x: rect.left + r,
                    y: rect.top,
                },
                size: D2D_SIZE_F {
                    width: r,
                    height: r,
                },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: D2D1_ARC_SIZE_SMALL,
            });
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close().ok()?;
            Some(path.into())
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_smoked_glass_with_bulge(
        &self,
        rect: D2D_RECT_F,
        radius: f32,
        opacity: f32,
        draw_shadow: bool,
        bulge_axis: f32,
        bulge_strength: f32,
        bulge_vertical: bool,
    ) {
        let amp = (2.6 * bulge_strength).clamp(0.0, 3.2);
        if amp <= 0.05 {
            self.draw_smoked_glass(rect, radius, opacity, draw_shadow);
            return;
        }
        let Some(geom) =
            self.create_bulged_capsule_geometry(rect, radius, bulge_axis, amp, bulge_vertical)
        else {
            self.draw_smoked_glass(rect, radius, opacity, draw_shadow);
            return;
        };
        if draw_shadow {
            self.draw_soft_shadow(rect, radius, 0.085);
        }
        unsafe {
            if let Some(fill) = self.brush(0.055, 0.058, 0.064, opacity.clamp(0.15, 0.96)) {
                self.dc.FillGeometry(&geom, &fill, None);
            }
            let inset_rect = D2D_RECT_F {
                left: rect.left + 0.5,
                top: rect.top + 0.5,
                right: rect.right - 0.5,
                bottom: rect.bottom - 0.5,
            };
            let rim_geom = self
                .create_bulged_capsule_geometry(
                    inset_rect,
                    (radius - 0.5).max(0.0),
                    bulge_axis,
                    amp,
                    bulge_vertical,
                )
                .unwrap_or(geom);
            if let Some(rim) = self.brush(1.0, 1.0, 1.0, 0.14) {
                self.dc.DrawGeometry(&rim_geom, &rim, 1.0, None);
            }
        }
    }

    pub fn draw_themed_glass(
        &self,
        cfg: &AppConfig,
        role: SurfaceRole,
        rect: D2D_RECT_F,
        radius: f32,
        opacity: f32,
        draw_shadow: bool,
    ) {
        self.draw_themed_glass_with_bulge_and_fade(
            cfg,
            role,
            rect,
            radius,
            opacity,
            1.0,
            draw_shadow,
            0.0,
            0.0,
            false,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_themed_glass_faded(
        &self,
        cfg: &AppConfig,
        role: SurfaceRole,
        rect: D2D_RECT_F,
        radius: f32,
        opacity: f32,
        fade: f32,
        draw_shadow: bool,
    ) {
        self.draw_themed_glass_with_bulge_and_fade(
            cfg,
            role,
            rect,
            radius,
            opacity,
            fade,
            draw_shadow,
            0.0,
            0.0,
            false,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_themed_glass_with_bulge(
        &self,
        cfg: &AppConfig,
        role: SurfaceRole,
        rect: D2D_RECT_F,
        radius: f32,
        opacity: f32,
        draw_shadow: bool,
        bulge_axis: f32,
        bulge_strength: f32,
        bulge_vertical: bool,
    ) {
        self.draw_themed_glass_with_bulge_and_fade(
            cfg,
            role,
            rect,
            radius,
            opacity,
            1.0,
            draw_shadow,
            bulge_axis,
            bulge_strength,
            bulge_vertical,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_themed_glass_with_bulge_and_fade(
        &self,
        cfg: &AppConfig,
        role: SurfaceRole,
        rect: D2D_RECT_F,
        radius: f32,
        opacity: f32,
        fade: f32,
        draw_shadow: bool,
        bulge_axis: f32,
        bulge_strength: f32,
        bulge_vertical: bool,
    ) {
        let fade = fade.clamp(0.0, 1.0);
        if fade <= 0.005 {
            return;
        }
        let bulge_strength = if role == SurfaceRole::DockCapsule {
            bulge_strength.clamp(0.0, 1.2)
        } else {
            0.0
        };
        if !cfg.is_liquid_glass() {
            let smoked_alpha = if fade < 0.999 {
                (opacity * cfg.glass_tint).clamp(0.0, 0.96)
            } else {
                (opacity * cfg.glass_tint).clamp(0.15, 0.96)
            };
            self.draw_smoked_glass_with_bulge(
                rect,
                radius,
                smoked_alpha,
                draw_shadow && fade > 0.25,
                bulge_axis,
                bulge_strength,
                bulge_vertical,
            );
            return;
        }

        let (shadow_alpha, role_id) = match role {
            SurfaceRole::DockCapsule => (0.060, 0.0),
            SurfaceRole::IslandPill => (0.070, 1.0),
            SurfaceRole::ControlCenterTray => (0.055, 2.0),
            SurfaceRole::DenseOverlay => (0.055, 3.0),
        };
        if draw_shadow {
            self.draw_soft_shadow(rect, radius, shadow_alpha * fade);
        }

        let bulge_amp = if bulge_strength > 0.005 {
            2.8 * bulge_strength
        } else {
            0.0
        };
        if self.try_draw_hlsl_glass_ext(
            cfg,
            rect,
            radius,
            role_id,
            0.0,
            bulge_axis,
            32.0,
            bulge_amp,
            bulge_vertical,
            fade,
            [1.0, 1.0, 1.0],
            0.0,
            true,
        ) {
            return;
        }

        // Automatic fallback to Direct2D gradient Liquid Glass if HLSL/backdrop is unavailable
        match role {
            SurfaceRole::DockCapsule => {
                if let Some(geom) = (bulge_amp > 0.05)
                    .then(|| {
                        self.create_bulged_capsule_geometry(
                            rect,
                            radius,
                            bulge_axis,
                            bulge_amp,
                            bulge_vertical,
                        )
                    })
                    .flatten()
                {
                    unsafe {
                        if let Some(b) = self.brush(
                            0.07,
                            0.10,
                            0.16,
                            (0.20 * cfg.glass_tint).clamp(0.12, 0.34),
                        ) {
                            self.dc.FillGeometry(&geom, &b, None);
                        }
                        if bulge_vertical {
                            self.lg_capsule_fill.SetStartPoint(D2D_POINT_2F {
                                x: rect.left - bulge_amp,
                                y: rect.top,
                            });
                            self.lg_capsule_fill.SetEndPoint(D2D_POINT_2F {
                                x: rect.right + bulge_amp,
                                y: rect.top,
                            });
                            self.lg_rim_stroke.SetStartPoint(D2D_POINT_2F {
                                x: rect.left - bulge_amp,
                                y: rect.top,
                            });
                            self.lg_rim_stroke.SetEndPoint(D2D_POINT_2F {
                                x: rect.right + bulge_amp,
                                y: rect.bottom,
                            });
                        } else {
                            self.lg_capsule_fill.SetStartPoint(D2D_POINT_2F {
                                x: rect.left,
                                y: rect.top - bulge_amp,
                            });
                            self.lg_capsule_fill.SetEndPoint(D2D_POINT_2F {
                                x: rect.left,
                                y: rect.bottom + bulge_amp,
                            });
                            self.lg_rim_stroke.SetStartPoint(D2D_POINT_2F {
                                x: rect.left,
                                y: rect.top - bulge_amp,
                            });
                            self.lg_rim_stroke.SetEndPoint(D2D_POINT_2F {
                                x: rect.right,
                                y: rect.bottom + bulge_amp,
                            });
                        }
                        self.lg_capsule_fill
                            .SetOpacity((opacity * 1.15 * cfg.glass_tint).clamp(0.55, 1.0));
                        self.dc.FillGeometry(&geom, &self.lg_capsule_fill, None);
                        self.lg_rim_stroke.SetOpacity(1.0);
                        self.dc.DrawGeometry(&geom, &self.lg_rim_stroke, 1.25, None);
                    }
                    return;
                }
                self.fill_rounded_rect(
                    rect,
                    radius,
                    (0.07, 0.10, 0.16, (0.20 * cfg.glass_tint).clamp(0.12, 0.34)),
                );
                self.fill_lg_capsule(
                    rect,
                    radius,
                    (opacity * 1.15 * cfg.glass_tint).clamp(0.55, 1.0),
                );
                self.stroke_lg_rim(rect, radius, 1.25, 0.6, 1.0);
                let lip_x0 = rect.left + radius * 0.7;
                let lip_x1 = rect.right - radius * 0.7;
                if lip_x1 > lip_x0 {
                    self.draw_line(
                        lip_x0,
                        rect.top + 1.4,
                        lip_x1,
                        rect.top + 1.4,
                        1.0,
                        (1.0, 1.0, 1.0, 0.38),
                    );
                }
            }
            SurfaceRole::IslandPill => {
                self.fill_rounded_rect(
                    rect,
                    radius,
                    (0.06, 0.085, 0.135, (0.42 * cfg.glass_tint).clamp(0.32, 0.62)),
                );
                self.fill_lg_panel(rect, radius, 0.85);
                self.stroke_lg_rim(rect, radius, 1.25, 0.6, 1.0);
            }
            SurfaceRole::ControlCenterTray => {
                let base_a = if cfg.acrylic_backdrop {
                    (0.09 * cfg.glass_tint).clamp(0.05, 0.18)
                } else {
                    0.30
                };
                self.fill_rounded_rect(rect, radius, (0.08, 0.11, 0.17, base_a));
                self.fill_lg_panel(rect, radius, 0.45);
                self.stroke_lg_rim(rect, radius, 1.0, 0.5, 0.50);
            }
            SurfaceRole::DenseOverlay => {
                let base_a = if cfg.acrylic_backdrop {
                    (0.28 * cfg.glass_tint).clamp(0.24, 0.42)
                } else {
                    (0.54 * cfg.glass_tint).clamp(0.42, 0.72)
                };
                self.fill_rounded_rect(rect, radius, (0.07, 0.10, 0.16, base_a));
                self.fill_lg_panel(rect, radius, 0.95);
                self.stroke_lg_rim(rect, radius, 1.25, 0.6, 0.92);
            }
        }
    }

    /// Draws a clear refractive Liquid Glass Droplet (matching iOS 26 / Chalz reference):
    /// convex dome lens, luminous specular rim, and directional neighbor/icon color bleed.
    pub fn draw_liquid_droplet(&self, cfg: &AppConfig, params: LiquidDropletParams) {
        let opacity = params.opacity.clamp(0.0, 1.0);
        let w = params.rect.right - params.rect.left;
        let h = params.rect.bottom - params.rect.top;
        if opacity <= 0.004 || w <= 2.0 || h <= 2.0 {
            return;
        }
        let radius = params.radius.clamp(0.0, (w * 0.5).min(h * 0.5));
        let accent_str = params.accent_strength.clamp(0.0, 1.0);
        let sheer = params.sheer_center.clamp(0.0, 1.0);

        // Subtle grounded contact shadow beneath the floating crystal lens
        self.fill_rounded_rect(
            D2D_RECT_F {
                left: params.rect.left + 0.5,
                top: params.rect.top + 1.6,
                right: params.rect.right - 0.5,
                bottom: params.rect.bottom + 2.0,
            },
            radius,
            (0.0, 0.0, 0.02, 0.20 * opacity),
        );

        // Native HLSL role_id = 5 refractive LiquidDroplet pass in LiquidGlass theme
        if cfg.is_liquid_glass()
            && self.try_draw_hlsl_glass_ext(
                cfg,
                params.rect,
                radius,
                5.0,
                sheer,
                0.0,
                1.0,
                0.0,
                false,
                opacity,
                [params.accent_rgb.0, params.accent_rgb.1, params.accent_rgb.2],
                accent_str,
                false,
            )
        {
            return;
        }

        // Studio-grade Direct2D Liquid Glass Droplet (SmokedObsidian or backdrop fallback)
        let clipped = self.push_rounded_clip(params.rect, radius);

        // 1. Translucent smoked crystal core (sheerer in slider mode so track shines right through)
        let core_alpha = if sheer > 0.5 { 0.14 } else { 0.24 } * opacity;
        self.fill_rounded_rect(params.rect, radius, (0.06, 0.07, 0.095, core_alpha));

        // 2. Subtle convex vertical glass meniscus scatter
        self.fill_lg_capsule(
            params.rect,
            radius,
            (if sheer > 0.5 { 0.34 } else { 0.48 }) * opacity,
        );

        // 3. Directional dominant-icon / neighbor color bleed along the upper curved rim
        if accent_str > 0.01 {
            let (ar, ag, ab) = params.accent_rgb;
            let cx = (params.rect.left + params.rect.right) * 0.5;
            let top_glow_y = params.rect.top + h * 0.04;
            let rx = (w * 0.70).max(8.0);
            let ry = (h * 0.72).max(8.0);
            self.fill_radial_glow(
                cx,
                top_glow_y,
                rx,
                ry,
                &[
                    stop(0.00, ar, ag, ab, 0.56 * accent_str * opacity),
                    stop(0.42, ar, ag, ab, 0.24 * accent_str * opacity),
                    stop(0.78, ar, ag, ab, 0.06 * accent_str * opacity),
                    stop(1.00, ar, ag, ab, 0.0),
                ],
            );
        }

        // 4. Inner soft lower-right caustic light bounce
        let cx = (params.rect.left + params.rect.right) * 0.5;
        self.fill_radial_glow(
            cx + w * 0.12,
            params.rect.bottom - h * 0.06,
            (w * 0.58).max(6.0),
            (h * 0.44).max(6.0),
            &[
                stop(0.0, 0.94, 0.97, 1.0, 0.22 * opacity),
                stop(0.65, 0.88, 0.93, 1.0, 0.06 * opacity),
                stop(1.0, 0.88, 0.93, 1.0, 0.0),
            ],
        );

        // 5. Soft inner bezel glow ring
        self.stroke_rounded_rect(
            D2D_RECT_F {
                left: params.rect.left + 1.6,
                top: params.rect.top + 1.6,
                right: params.rect.right - 1.6,
                bottom: params.rect.bottom - 1.6,
            },
            (radius - 1.6).max(0.0),
            2.2,
            (0.95, 0.97, 1.0, 0.12 * opacity),
        );

        if clipped {
            self.pop_rounded_clip();
        }

        // 6. Crisp bright glass specular border ring (tinted softly at top by dominant accent)
        self.stroke_lg_rim(params.rect, radius, 1.35, 0.65, 0.96 * opacity);
        if accent_str > 0.02 {
            let (ar, ag, ab) = params.accent_rgb;
            let tr = (ar * 0.68 + 0.32).clamp(0.0, 1.0);
            let tg = (ag * 0.68 + 0.30).clamp(0.0, 1.0);
            let tb = (ab * 0.68 + 0.28).clamp(0.0, 1.0);
            if let Ok(rim_brush) = create_linear_gradient_brush(
                &self.dc,
                &[
                    stop(0.00, tr, tg, tb, 0.86 * accent_str * opacity),
                    stop(0.45, tr, tg, tb, 0.32 * accent_str * opacity),
                    stop(1.00, 1.0, 1.0, 1.0, 0.0),
                ],
            ) {
                unsafe {
                    rim_brush.SetStartPoint(D2D_POINT_2F {
                        x: cx,
                        y: params.rect.top,
                    });
                    rim_brush.SetEndPoint(D2D_POINT_2F {
                        x: cx,
                        y: params.rect.top + h * 0.72,
                    });
                    let rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: params.rect.left + 0.65,
                            top: params.rect.top + 0.65,
                            right: params.rect.right - 0.65,
                            bottom: params.rect.bottom - 0.65,
                        },
                        radiusX: (radius - 0.65).max(0.0),
                        radiusY: (radius - 0.65).max(0.0),
                    };
                    self.dc.DrawRoundedRectangle(&rr, &rim_brush, 1.35, None);
                }
            }
        }
    }

    /// Renders a live in-surface refracting Liquid Glass lens directly over the current
    /// swapchain backbuffer (100% screen-share-safe even when Live Desktop Refraction is OFF).
    /// Flushes D2D, GPU-copies the swapchain backbuffer into a lazily cached SRV (`refract_snap`),
    /// runs the HLSL `LocalSurface` meniscus refraction + RGB dispersion pass (`role_id = 5.0`),
    /// and resumes D2D with its exact prior transform intact. Falls back cleanly to D2D if HLSL
    /// is unavailable or a D2D clip layer is active.
    #[allow(dead_code)]
    pub fn draw_liquid_lens_over_surface(&self, cfg: &AppConfig, params: LiquidDropletParams) {
        let opacity = params.opacity.clamp(0.0, 1.0);
        let w = params.rect.right - params.rect.left;
        let h = params.rect.bottom - params.rect.top;
        if opacity <= 0.004 || w <= 2.0 || h <= 2.0 {
            return;
        }
        let radius = params.radius.clamp(0.0, (w * 0.5).min(h * 0.5));
        let accent_str = params.accent_strength.clamp(0.0, 1.0);
        let sheer = params.sheer_center.clamp(0.0, 1.0);

        if let (Some(lg_rc), Some(rtv)) = (&self.liquid_glass, &self.rtv) {
            if self.clip_depth.get() == 0 {
                let mut saved_transform = windows::Foundation::Numerics::Matrix3x2::identity();
                unsafe {
                    self.dc.GetTransform(&mut saved_transform);
                }
                let axis_aligned = saved_transform.M12.abs() < 1e-4
                    && saved_transform.M21.abs() < 1e-4
                    && saved_transform.M11 > 0.01
                    && saved_transform.M22 > 0.01;
                if axis_aligned && self.ensure_refract_snap(self.width, self.height) {
                    let dpi = self.dpi_scale.max(0.5);
                    let rect_px = [
                        (params.rect.left * saved_transform.M11 + saved_transform.M31) * dpi,
                        (params.rect.top * saved_transform.M22 + saved_transform.M32) * dpi,
                        (params.rect.right * saved_transform.M11 + saved_transform.M31) * dpi,
                        (params.rect.bottom * saved_transform.M22 + saved_transform.M32) * dpi,
                    ];
                    let radius_px =
                        radius * saved_transform.M11.min(saved_transform.M22) * dpi;
                    let (origin_x, origin_y) = self.client_origin_px();
                    let local_bounds = RECT {
                        left: 0,
                        top: 0,
                        right: self.width as i32,
                        bottom: self.height as i32,
                    };
                    let draw_params = GlassDrawParams {
                        rect_px,
                        rt_size_px: (self.width, self.height),
                        origin_screen_px: (origin_x as f32, origin_y as f32),
                        monitor_bounds: local_bounds,
                        radius_px,
                        dpi_scale: dpi,
                        refraction: cfg.glass_refraction,
                        dispersion: cfg.glass_dispersion,
                        frost: cfg.glass_frost,
                        tint: cfg.glass_tint,
                        role_id: 5.0,
                        hovered: sheer,
                        bulge_x_px: 0.0,
                        bulge_sigma_px: 1.0,
                        bulge_amp_px: 0.0,
                        bulge_vertical: false,
                        opacity,
                        accent_rgb: [
                            params.accent_rgb.0,
                            params.accent_rgb.1,
                            params.accent_rgb.2,
                        ],
                        accent_strength: accent_str,
                        backdrop_mode: GlassBackdropMode::LocalSurface,
                    };

                    let snap_guard = self.refract_snap.borrow();
                    if let Some((_, _, snap_tex, snap_srv)) = snap_guard.as_ref() {
                        let lg = lg_rc.borrow();
                        let drew = unsafe {
                            if self.dc.EndDraw(None, None).is_err() {
                                self.dc.BeginDraw();
                                self.dc.SetTransform(&saved_transform);
                                false
                            } else {
                                let ok = if let Ok(backbuffer) =
                                    self.swapchain.GetBuffer::<ID3D11Texture2D>(0)
                                {
                                    self.d3d_context.OMSetRenderTargets(None, None);
                                    self.d3d_context.CopyResource(snap_tex, &backbuffer);
                                    lg.renderer.draw(
                                        &self.d3d_context,
                                        rtv,
                                        Some(snap_srv),
                                        &draw_params,
                                    );
                                    true
                                } else {
                                    false
                                };
                                self.dc.BeginDraw();
                                self.dc.SetTransform(&saved_transform);
                                ok
                            }
                        };
                        if drew {
                            return;
                        }
                    }
                }
            }
        }

        // Clean D2D fallback when HLSL renderer is unavailable (e.g., WARP/headless) or clipped
        self.draw_liquid_droplet(cfg, params);
    }

    /// Draws a liquid-glass pill/capsule button matching `liquidglass.onemorethink.dev`:
    /// subtle fluid hover swell (+2.5%) & tactile press compression (-2.0%), grounded contact
    /// shadow, clean smooth interior fill (`DarkGlass`, `LightGlass` with outer halo bloom, or
    /// `TintedGlass` with top-inner glow), and a razor-crisp directional specular Fresnel rim.
    #[allow(dead_code, clippy::too_many_arguments)]
    pub fn draw_glass_button_capsule(
        &self,
        cfg: &AppConfig,
        rect: D2D_RECT_F,
        radius: f32,
        style: GlassButtonStyle,
        hover_t: f32,
        press_t: f32,
        opacity: f32,
    ) {
        let opacity = opacity.clamp(0.0, 1.0);
        let w = rect.right - rect.left;
        let h = rect.bottom - rect.top;
        if opacity <= 0.004 || w <= 2.0 || h <= 2.0 {
            return;
        }
        let hover_t = hover_t.clamp(0.0, 1.0);
        let press_t = press_t.clamp(0.0, 1.0);

        let scale = 1.0 + 0.025 * hover_t - 0.020 * press_t;
        let cx = (rect.left + rect.right) * 0.5;
        let cy = (rect.top + rect.bottom) * 0.5;
        let sw = w * scale;
        let sh = h * scale;
        let r_rect = D2D_RECT_F {
            left: cx - sw * 0.5,
            top: cy - sh * 0.5,
            right: cx + sw * 0.5,
            bottom: cy + sh * 0.5,
        };
        let rad = (radius * scale).clamp(0.0, (sw * 0.5).min(sh * 0.5));
        let lift = (1.0 + 0.25 * hover_t - 0.45 * press_t).clamp(0.45, 1.35);

        // 1. Grounded soft contact shadow (+ soft outer bloom for luminous/tinted capsules)
        for i in (1..=2).rev() {
            let spread = i as f32 * 1.65 * lift;
            let y_off = i as f32 * 1.15 * lift;
            let sh_a = (if i == 1 { 0.16 } else { 0.07 }) * opacity * lift.min(1.1);
            self.fill_rounded_rect(
                D2D_RECT_F {
                    left: r_rect.left - spread * 0.7,
                    top: r_rect.top + y_off * 0.5,
                    right: r_rect.right + spread * 0.7,
                    bottom: r_rect.bottom + spread * 0.55 + y_off,
                },
                rad + spread * 0.5,
                (0.0, 0.0, 0.02, sh_a),
            );
        }

        match style {
            GlassButtonStyle::LightGlass => {
                // Soft luminous white outer halo bloom (like liquidglass.onemorethink.dev light pills)
                let bloom_boost = 1.0 + 0.25 * hover_t;
                for (spread, a) in [(4.2_f32, 0.055_f32), (1.9_f32, 0.12_f32)] {
                    self.fill_rounded_rect(
                        D2D_RECT_F {
                            left: r_rect.left - spread,
                            top: r_rect.top - spread,
                            right: r_rect.right + spread,
                            bottom: r_rect.bottom + spread,
                        },
                        rad + spread * 0.75,
                        (0.96, 0.97, 1.0, a * bloom_boost * opacity),
                    );
                }
            }
            GlassButtonStyle::TintedGlass { r, g, b } => {
                let (tr, tg, tb) = (r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
                let glow_a = (0.12 + 0.07 * hover_t) * opacity;
                self.fill_rounded_rect(
                    D2D_RECT_F {
                        left: r_rect.left - 2.4,
                        top: r_rect.top - 1.6,
                        right: r_rect.right + 2.4,
                        bottom: r_rect.bottom + 2.8,
                    },
                    rad + 1.8,
                    (tr, tg, tb, glow_a),
                );
            }
            GlassButtonStyle::DarkGlass => {}
        }

        // 2. Smooth interior glass fill + liquid meniscus depth sheen (clipped inside capsule)
        let clipped = self.push_rounded_clip(r_rect, rad);
        match style {
            GlassButtonStyle::DarkGlass => {
                let tint_bias = if cfg.is_liquid_glass() { 0.0 } else { 0.03 };
                let base_a = (0.36 + tint_bias + 0.07 * hover_t + 0.03 * press_t)
                    .clamp(0.36, 0.46)
                    * opacity;
                // rgba(18, 20, 26, 0.36..0.46)
                self.fill_rounded_rect(
                    r_rect,
                    rad,
                    (18.0 / 255.0, 20.0 / 255.0, 26.0 / 255.0, base_a),
                );

                unsafe {
                    self.lg_btn_sheen
                        .SetStartPoint(D2D_POINT_2F { x: cx, y: r_rect.top });
                    self.lg_btn_sheen
                        .SetEndPoint(D2D_POINT_2F { x: cx, y: r_rect.bottom });
                    self.lg_btn_sheen
                        .SetOpacity(((0.56 + 0.24 * hover_t) * opacity).clamp(0.0, 1.0));
                    let rr = D2D1_ROUNDED_RECT {
                        rect: r_rect,
                        radiusX: rad,
                        radiusY: rad,
                    };
                    self.dc.FillRoundedRectangle(&rr, &self.lg_btn_sheen);
                }

                // Soft lower-right internal caustic bounce
                self.fill_radial_glow(
                    cx + sw * 0.16,
                    r_rect.bottom - sh * 0.05,
                    (sw * 0.54).max(6.0),
                    (sh * 0.48).max(6.0),
                    &[
                        stop(0.0, 0.94, 0.97, 1.0, (0.09 + 0.05 * hover_t) * opacity),
                        stop(0.7, 0.90, 0.94, 1.0, 0.025 * opacity),
                        stop(1.0, 0.90, 0.94, 1.0, 0.0),
                    ],
                );
            }
            GlassButtonStyle::LightGlass => {
                let base_a = (0.90 + 0.06 * hover_t - 0.02 * press_t).clamp(0.88, 0.96) * opacity;
                // rgba(244, 246, 250, 0.90..0.96)
                self.fill_rounded_rect(
                    r_rect,
                    rad,
                    (244.0 / 255.0, 246.0 / 255.0, 250.0 / 255.0, base_a),
                );

                // Subtle pearlescent top specular sheen for pillowy frosted white glass depth
                unsafe {
                    self.lg_btn_sheen
                        .SetStartPoint(D2D_POINT_2F { x: cx, y: r_rect.top });
                    self.lg_btn_sheen
                        .SetEndPoint(D2D_POINT_2F { x: cx, y: r_rect.bottom });
                    self.lg_btn_sheen
                        .SetOpacity(((0.78 + 0.18 * hover_t) * opacity).clamp(0.0, 1.0));
                    let rr = D2D1_ROUNDED_RECT {
                        rect: r_rect,
                        radiusX: rad,
                        radiusY: rad,
                    };
                    self.dc.FillRoundedRectangle(&rr, &self.lg_btn_sheen);
                }
            }
            GlassButtonStyle::TintedGlass { r, g, b } => {
                let (tr, tg, tb) = (r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
                let base_a = (if cfg.is_liquid_glass() { 0.74 } else { 0.80 }
                    + 0.10 * hover_t
                    - 0.04 * press_t)
                    .clamp(0.66, 0.92)
                    * opacity;
                self.fill_rounded_rect(r_rect, rad, (tr, tg, tb, base_a));

                // Top-inner luminous backlit tint glow
                let lr = (tr * 0.45 + 0.55).clamp(0.0, 1.0);
                let lg_c = (tg * 0.45 + 0.55).clamp(0.0, 1.0);
                let lb = (tb * 0.45 + 0.55).clamp(0.0, 1.0);
                self.fill_radial_glow(
                    cx,
                    r_rect.top + sh * 0.06,
                    (sw * 0.68).max(8.0),
                    (sh * 0.65).max(8.0),
                    &[
                        stop(0.00, lr, lg_c, lb, (0.44 + 0.10 * hover_t) * opacity),
                        stop(0.55, lr, lg_c, lb, 0.14 * opacity),
                        stop(1.00, lr, lg_c, lb, 0.0),
                    ],
                );

                // Subtle lower edge caustic bounce
                self.fill_radial_glow(
                    cx + sw * 0.14,
                    r_rect.bottom - sh * 0.05,
                    (sw * 0.52).max(6.0),
                    (sh * 0.42).max(6.0),
                    &[
                        stop(0.0, 1.0, 1.0, 1.0, 0.18 * opacity),
                        stop(0.7, lr, lg_c, lb, 0.05 * opacity),
                        stop(1.0, lr, lg_c, lb, 0.0),
                    ],
                );
            }
        }
        if clipped {
            self.pop_rounded_clip();
        }

        // 3. Razor-crisp directional specular Fresnel rim (bright top-left & bottom-right silver arcs)
        let rim_op = match style {
            GlassButtonStyle::DarkGlass => (0.72 + 0.24 * hover_t) * opacity,
            GlassButtonStyle::LightGlass => (0.92 + 0.08 * hover_t) * opacity,
            GlassButtonStyle::TintedGlass { .. } => (0.82 + 0.18 * hover_t) * opacity,
        }
        .clamp(0.0, 1.0);
        unsafe {
            self.lg_btn_fresnel_rim.SetStartPoint(D2D_POINT_2F {
                x: r_rect.left,
                y: r_rect.top,
            });
            self.lg_btn_fresnel_rim.SetEndPoint(D2D_POINT_2F {
                x: r_rect.right,
                y: r_rect.bottom,
            });
            self.lg_btn_fresnel_rim.SetOpacity(rim_op);
            let inset = 0.55;
            let rim_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: r_rect.left + inset,
                    top: r_rect.top + inset,
                    right: r_rect.right - inset,
                    bottom: r_rect.bottom - inset,
                },
                radiusX: (rad - inset).max(0.0),
                radiusY: (rad - inset).max(0.0),
            };
            self.dc
                .DrawRoundedRectangle(&rim_rr, &self.lg_btn_fresnel_rim, 1.15, None);
        }

        // Delicate top-edge inner specular catchlight line (avoids flat borders, adds crystal depth)
        let lip_l = r_rect.left + rad * 0.72;
        let lip_r = r_rect.right - rad * 0.72;
        if lip_r > lip_l + 3.0 {
            let lip_a = match style {
                GlassButtonStyle::DarkGlass => (0.24 + 0.10 * hover_t) * opacity,
                GlassButtonStyle::LightGlass => 0.45 * opacity,
                GlassButtonStyle::TintedGlass { .. } => (0.34 + 0.10 * hover_t) * opacity,
            };
            self.draw_line(
                lip_l,
                r_rect.top + 1.15,
                lip_r,
                r_rect.top + 1.15,
                0.85,
                (1.0, 1.0, 1.0, lip_a),
            );
        }
    }

    fn fill_radial_glow(
        &self,
        cx: f32,
        cy: f32,
        rx: f32,
        ry: f32,
        stops: &[D2D1_GRADIENT_STOP],
    ) {
        unsafe {
            let Ok(stop_collection) = self.dc.CreateGradientStopCollection(
                stops,
                D2D1_COLOR_SPACE_SRGB,
                D2D1_COLOR_SPACE_SRGB,
                D2D1_BUFFER_PRECISION_8BPC_UNORM,
                D2D1_EXTEND_MODE_CLAMP,
                D2D1_COLOR_INTERPOLATION_MODE_PREMULTIPLIED,
            ) else {
                return;
            };
            let props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                center: D2D_POINT_2F { x: cx, y: cy },
                gradientOriginOffset: D2D_POINT_2F { x: 0.0, y: 0.0 },
                radiusX: rx,
                radiusY: ry,
            };
            if let Ok(brush) = self
                .dc
                .CreateRadialGradientBrush(&props, None, &stop_collection)
            {
                let el = D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: cx, y: cy },
                    radiusX: rx,
                    radiusY: ry,
                };
                self.dc.FillEllipse(&el, &brush);
            }
        }
    }

    pub fn draw_themed_card(&self, cfg: &AppConfig, rect: D2D_RECT_F, radius: f32, hovered: bool) {
        if !cfg.is_liquid_glass() {
            self.fill_rounded_rect(
                rect,
                radius,
                (0.045, 0.048, 0.058, if hovered { 0.50 } else { 0.40 }),
            );
            self.stroke_rounded_rect(
                D2D_RECT_F {
                    left: rect.left + 0.5,
                    top: rect.top + 0.5,
                    right: rect.right - 0.5,
                    bottom: rect.bottom - 0.5,
                },
                (radius - 0.5).max(0.0),
                1.0,
                (1.0, 1.0, 1.0, if hovered { 0.18 } else { 0.12 }),
            );
            return;
        }

        // Subtle floating drop shadow under the optical glass capsule
        self.fill_rounded_rect(
            D2D_RECT_F {
                left: rect.left + 0.5,
                top: rect.top + 1.5,
                right: rect.right - 0.5,
                bottom: rect.bottom + 1.5,
            },
            radius,
            (0.0, 0.02, 0.06, 0.15),
        );

        if self.try_draw_hlsl_glass(cfg, rect, radius, 4.0, hovered, false) {
            return;
        }

        // Automatic fallback to Direct2D gradient Liquid Glass capsule
        self.fill_rounded_rect(
            rect,
            radius,
            (0.06, 0.09, 0.15, if hovered { 0.28 } else { 0.22 }),
        );
        self.fill_lg_capsule(rect, radius, if hovered { 1.0 } else { 0.85 });
        self.stroke_lg_rim(rect, radius, 1.15, 0.55, if hovered { 1.0 } else { 0.84 });
    }

    pub fn fill_rounded_rect(&self, rect: D2D_RECT_F, radius: f32, rgba: (f32, f32, f32, f32)) {
        if let Some(b) = self.brush(rgba.0, rgba.1, rgba.2, rgba.3) {
            unsafe {
                let rr = D2D1_ROUNDED_RECT {
                    rect,
                    radiusX: radius,
                    radiusY: radius,
                };
                self.dc.FillRoundedRectangle(&rr, &b);
            }
        }
    }

    pub fn fill_ellipse(&self, cx: f32, cy: f32, rx: f32, ry: f32, rgba: (f32, f32, f32, f32)) {
        if let Some(b) = self.brush(rgba.0, rgba.1, rgba.2, rgba.3) {
            unsafe {
                let el = D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: cx, y: cy },
                    radiusX: rx,
                    radiusY: ry,
                };
                self.dc.FillEllipse(&el, &b);
            }
        }
    }

    pub fn stroke_rounded_rect(
        &self,
        rect: D2D_RECT_F,
        radius: f32,
        width: f32,
        rgba: (f32, f32, f32, f32),
    ) {
        if let Some(b) = self.brush(rgba.0, rgba.1, rgba.2, rgba.3) {
            unsafe {
                let rr = D2D1_ROUNDED_RECT {
                    rect,
                    radiusX: radius,
                    radiusY: radius,
                };
                self.dc.DrawRoundedRectangle(&rr, &b, width, None);
            }
        }
    }

    pub fn draw_text(
        &self,
        text: &str,
        fmt: &IDWriteTextFormat,
        rect: D2D_RECT_F,
        rgba: (f32, f32, f32, f32),
    ) {
        if text.is_empty() {
            return;
        }
        let text = crate::i18n::display(text);
        if let Some(b) = self.brush(rgba.0, rgba.1, rgba.2, rgba.3) {
            let wide: Vec<u16> = text.encode_utf16().collect();
            unsafe {
                self.dc.DrawText(
                    &wide,
                    fmt,
                    &rect,
                    &b,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }
    }

    pub fn draw_text_themed(
        &self,
        cfg: &AppConfig,
        text: &str,
        fmt: &IDWriteTextFormat,
        rect: D2D_RECT_F,
        rgba: (f32, f32, f32, f32),
    ) {
        if text.is_empty() {
            return;
        }
        let text = crate::i18n::display(text);
        let wide: Vec<u16> = text.encode_utf16().collect();
        if cfg.is_liquid_glass() {
            if let Some(shadow_b) = self.brush(0.01, 0.03, 0.08, 0.42 * rgba.3) {
                let shadow_rect = D2D_RECT_F {
                    left: rect.left,
                    top: rect.top + 0.85,
                    right: rect.right,
                    bottom: rect.bottom + 0.85,
                };
                unsafe {
                    self.dc.DrawText(
                        &wide,
                        fmt,
                        &shadow_rect,
                        &shadow_b,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }
        }
        if let Some(b) = self.brush(rgba.0, rgba.1, rgba.2, rgba.3) {
            unsafe {
                self.dc.DrawText(
                    &wide,
                    fmt,
                    &rect,
                    &b,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }
    }

    pub fn draw_text_sensitive(
        &self,
        text: &str,
        fmt: &IDWriteTextFormat,
        rect: D2D_RECT_F,
        rgba: (f32, f32, f32, f32),
    ) {
        if text.is_empty() {
            return;
        }
        if let Some(b) = self.brush(rgba.0, rgba.1, rgba.2, rgba.3) {
            let mut wide: Vec<u16> = text.encode_utf16().collect();
            unsafe {
                self.dc.DrawText(
                    &wide,
                    fmt,
                    &rect,
                    &b,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                );
                for w in &mut wide {
                    std::ptr::write_volatile(w, 0);
                }
            }
            std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
        }
    }

    /// Draws text through hardware `D2D1GaussianBlur` using a dedicated offscreen `ID2D1DeviceContext`
    /// so `self.dc` never changes targets mid-frame (100% Direct2D spec compliant).
    pub fn draw_blurred_text(
        &self,
        text: &str,
        fmt: &IDWriteTextFormat,
        rect: D2D_RECT_F,
        rgba: (f32, f32, f32, f32),
        std_dev: f32,
    ) {
        if text.is_empty() {
            return;
        }
        let text = crate::i18n::display(text);
        let Some(blur) = &self.blur_effect else {
            self.draw_text("••••••", fmt, rect, rgba);
            return;
        };
        let w = ((rect.right - rect.left).ceil().max(8.0) * self.dpi_scale) as u32;
        let h = ((rect.bottom - rect.top).ceil().max(8.0) * self.dpi_scale) as u32;

        unsafe {
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0 * self.dpi_scale,
                dpiY: 96.0 * self.dpi_scale,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
                ..Default::default()
            };
            let Ok(offscreen) = self.blur_dc.CreateBitmap(
                windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_U { width: w, height: h },
                None,
                0,
                &props,
            ) else {
                self.draw_text("••••••", fmt, rect, rgba);
                return;
            };

            self.blur_dc.SetTarget(&offscreen);
            self.blur_dc.BeginDraw();
            self.blur_dc.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));
            self.blur_brush.SetColor(&D2D1_COLOR_F {
                r: rgba.0,
                g: rgba.1,
                b: rgba.2,
                a: rgba.3,
            });
            let local_rect = D2D_RECT_F {
                left: 0.0,
                top: 0.0,
                right: rect.right - rect.left,
                bottom: rect.bottom - rect.top,
            };
            let wide: Vec<u16> = text.encode_utf16().collect();
            self.blur_dc.DrawText(
                &wide,
                fmt,
                &local_rect,
                &self.blur_brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
            );
            let _ = self.blur_dc.EndDraw(None, None);
            self.blur_dc.SetTarget(None::<&ID2D1Image>);

            blur.SetInput(0, &offscreen, true);
            let sd = std_dev.clamp(1.0, 10.0);
            let _ = blur.SetValue(
                D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32,
                windows::Win32::Graphics::Direct2D::D2D1_PROPERTY_TYPE_FLOAT,
                &sd.to_ne_bytes(),
            );
            let border_soft: u32 = 0; // D2D1_BORDER_MODE_SOFT
            let _ = blur.SetValue(
                D2D1_GAUSSIANBLUR_PROP_BORDER_MODE.0 as u32,
                windows::Win32::Graphics::Direct2D::D2D1_PROPERTY_TYPE_ENUM,
                &border_soft.to_ne_bytes(),
            );
            if let Ok(output) = blur.GetOutput() {
                self.dc.DrawImage(
                    &output,
                    Some(&D2D_POINT_2F {
                        x: rect.left,
                        y: rect.top,
                    }),
                    None,
                    D2D1_INTERPOLATION_MODE_LINEAR,
                    D2D1_COMPOSITE_MODE_SOURCE_OVER,
                );
            }
        }
    }

    pub fn draw_bitmap(&self, bmp: &ID2D1Bitmap1, dest: D2D_RECT_F, opacity: f32) {
        unsafe {
            self.dc.DrawBitmap(
                bmp,
                Some(&dest),
                opacity,
                D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                None,
                None,
            );
        }
    }

    pub fn push_rounded_clip(&self, rect: D2D_RECT_F, radius: f32) -> bool {
        unsafe {
            let rr = D2D1_ROUNDED_RECT {
                rect,
                radiusX: radius,
                radiusY: radius,
            };
            if let Ok(geom) = self.d2d_factory.CreateRoundedRectangleGeometry(&rr) {
                let clip: ID2D1Geometry = geom.into();
                let params = D2D1_LAYER_PARAMETERS1 {
                    contentBounds: rect,
                    geometricMask: std::mem::ManuallyDrop::new(Some(clip)),
                    maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                    maskTransform: windows::Foundation::Numerics::Matrix3x2::identity(),
                    opacity: 1.0,
                    opacityBrush: std::mem::ManuallyDrop::new(None),
                    layerOptions: D2D1_LAYER_OPTIONS1_NONE,
                };
                self.dc.PushLayer(&params, None);
                std::mem::ManuallyDrop::into_inner(params.geometricMask);
                self.clip_depth.set(self.clip_depth.get().saturating_add(1));
                return true;
            }
            false
        }
    }

    pub fn pop_rounded_clip(&self) {
        unsafe {
            self.dc.PopLayer();
        }
        self.clip_depth.set(self.clip_depth.get().saturating_sub(1));
    }

    pub fn draw_bitmap_rounded(
        &self,
        bmp: &ID2D1Bitmap1,
        dest: D2D_RECT_F,
        radius: f32,
        opacity: f32,
    ) {
        unsafe {
            let rr = D2D1_ROUNDED_RECT {
                rect: dest,
                radiusX: radius,
                radiusY: radius,
            };
            if let Ok(geom) = self.d2d_factory.CreateRoundedRectangleGeometry(&rr) {
                let clip: ID2D1Geometry = geom.into();
                let params = D2D1_LAYER_PARAMETERS1 {
                    contentBounds: dest,
                    geometricMask: std::mem::ManuallyDrop::new(Some(clip)),
                    maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                    maskTransform: windows::Foundation::Numerics::Matrix3x2::identity(),
                    opacity: 1.0,
                    opacityBrush: std::mem::ManuallyDrop::new(None),
                    layerOptions: D2D1_LAYER_OPTIONS1_NONE,
                };
                self.dc.PushLayer(&params, None);
                self.dc.DrawBitmap(
                    bmp,
                    Some(&dest),
                    opacity,
                    D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                    None,
                    None,
                );
                self.dc.PopLayer();
                std::mem::ManuallyDrop::into_inner(params.geometricMask);
            } else {
                self.draw_bitmap(bmp, dest, opacity);
            }
        }
    }

    pub fn fill_triangle(
        &self,
        p0: (f32, f32),
        p1: (f32, f32),
        p2: (f32, f32),
        rgba: (f32, f32, f32, f32),
    ) {
        let Some(b) = self.brush(rgba.0, rgba.1, rgba.2, rgba.3) else {
            return;
        };
        unsafe {
            let Ok(path) = self.d2d_factory.CreatePathGeometry() else {
                return;
            };
            let Ok(sink) = path.Open() else {
                return;
            };
            sink.BeginFigure(D2D_POINT_2F { x: p0.0, y: p0.1 }, D2D1_FIGURE_BEGIN_FILLED);
            sink.AddLine(D2D_POINT_2F { x: p1.0, y: p1.1 });
            sink.AddLine(D2D_POINT_2F { x: p2.0, y: p2.1 });
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            if sink.Close().is_ok() {
                self.dc.FillGeometry(&path, &b, None);
            }
        }
    }

    /// Draws a crisp seamless speaker cone (single PathGeometry, zero diagonal AA seam) + smooth arc sound waves (or X if muted).
    pub fn draw_speaker_icon(
        &self,
        x: f32,
        mid_y: f32,
        level: f32,
        muted: bool,
        rgba: (f32, f32, f32, f32),
    ) {
        if let Some(b) = self.brush(rgba.0, rgba.1, rgba.2, rgba.3) {
            unsafe {
                if let Ok(path) = self.d2d_factory.CreatePathGeometry() {
                    if let Ok(sink) = path.Open() {
                        // Single closed polygon: rounded-feel base + flared acoustic cone
                        sink.BeginFigure(
                            D2D_POINT_2F { x, y: mid_y - 2.5 },
                            D2D1_FIGURE_BEGIN_FILLED,
                        );
                        sink.AddLine(D2D_POINT_2F { x: x + 3.3, y: mid_y - 2.5 });
                        sink.AddLine(D2D_POINT_2F { x: x + 7.7, y: mid_y - 5.9 });
                        sink.AddLine(D2D_POINT_2F { x: x + 8.3, y: mid_y - 5.5 });
                        sink.AddLine(D2D_POINT_2F { x: x + 8.3, y: mid_y + 5.5 });
                        sink.AddLine(D2D_POINT_2F { x: x + 7.7, y: mid_y + 5.9 });
                        sink.AddLine(D2D_POINT_2F { x: x + 3.3, y: mid_y + 2.5 });
                        sink.AddLine(D2D_POINT_2F { x, y: mid_y + 2.5 });
                        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                        if sink.Close().is_ok() {
                            self.dc.FillGeometry(&path, &b, None);
                        }
                    }
                }
            }
        }

        if muted || level <= 0.005 {
            self.draw_line(x + 10.6, mid_y - 2.8, x + 15.4, mid_y + 2.8, 1.6, rgba);
            self.draw_line(x + 15.4, mid_y - 2.8, x + 10.6, mid_y + 2.8, 1.6, rgba);
        } else {
            // Smooth round-capped sound wave arcs
            self.draw_arc(x + 8.2, mid_y, 3.8, -42.0, 84.0, 1.5, rgba);
            if level > 0.45 {
                self.draw_arc(
                    x + 8.2,
                    mid_y,
                    6.7,
                    -46.0,
                    92.0,
                    1.5,
                    (rgba.0, rgba.1, rgba.2, rgba.3 * 0.80),
                );
            }
        }
    }

    pub fn draw_line(
        &self,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        width: f32,
        rgba: (f32, f32, f32, f32),
    ) {
        if let Some(b) = self.brush(rgba.0, rgba.1, rgba.2, rgba.3) {
            unsafe {
                self.dc.DrawLine(
                    D2D_POINT_2F { x: x0, y: y0 },
                    D2D_POINT_2F { x: x1, y: y1 },
                    &b,
                    width,
                    None,
                );
            }
        }
    }

    pub fn stroke_ellipse(
        &self,
        cx: f32,
        cy: f32,
        rx: f32,
        ry: f32,
        width: f32,
        rgba: (f32, f32, f32, f32),
    ) {
        if let Some(b) = self.brush(rgba.0, rgba.1, rgba.2, rgba.3) {
            unsafe {
                let ell = D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: cx, y: cy },
                    radiusX: rx,
                    radiusY: ry,
                };
                self.dc.DrawEllipse(&ell, &b, width, None);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_arc(
        &self,
        cx: f32,
        cy: f32,
        radius: f32,
        start_deg: f32,
        sweep_deg: f32,
        stroke: f32,
        rgba: (f32, f32, f32, f32),
    ) {
        if radius <= 0.0 || stroke <= 0.0 || sweep_deg.abs() <= 0.001 {
            return;
        }
        if sweep_deg.abs() >= 359.99 {
            self.stroke_ellipse(cx, cy, radius, radius, stroke, rgba);
            return;
        }
        let Some(b) = self.brush(rgba.0, rgba.1, rgba.2, rgba.3) else {
            return;
        };

        let start_rad = start_deg.to_radians();
        let end_rad = (start_deg + sweep_deg).to_radians();
        let start_pt = D2D_POINT_2F {
            x: cx + radius * start_rad.cos(),
            y: cy + radius * start_rad.sin(),
        };
        let end_pt = D2D_POINT_2F {
            x: cx + radius * end_rad.cos(),
            y: cy + radius * end_rad.sin(),
        };

        let arc = D2D1_ARC_SEGMENT {
            point: end_pt,
            size: D2D_SIZE_F {
                width: radius,
                height: radius,
            },
            rotationAngle: 0.0,
            sweepDirection: if sweep_deg >= 0.0 {
                D2D1_SWEEP_DIRECTION_CLOCKWISE
            } else {
                D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE
            },
            arcSize: if sweep_deg.abs() > 180.0 {
                D2D1_ARC_SIZE_LARGE
            } else {
                D2D1_ARC_SIZE_SMALL
            },
        };

        let stroke_props = D2D1_STROKE_STYLE_PROPERTIES1 {
            startCap: D2D1_CAP_STYLE_ROUND,
            endCap: D2D1_CAP_STYLE_ROUND,
            dashCap: D2D1_CAP_STYLE_ROUND,
            lineJoin: D2D1_LINE_JOIN_ROUND,
            miterLimit: 10.0,
            dashStyle: D2D1_DASH_STYLE_SOLID,
            dashOffset: 0.0,
            transformType: D2D1_STROKE_TRANSFORM_TYPE_NORMAL,
        };

        unsafe {
            let Ok(path) = self.d2d_factory.CreatePathGeometry() else {
                return;
            };
            let Ok(sink) = path.Open() else {
                return;
            };
            sink.BeginFigure(start_pt, D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddArc(&arc);
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            if sink.Close().is_ok() {
                let style: Option<ID2D1StrokeStyle> = self
                    .d2d_factory
                    .CreateStrokeStyle(&stroke_props, None)
                    .ok()
                    .and_then(|s| s.cast().ok());
                self.dc.DrawGeometry(&path, &b, stroke, style.as_ref());
            }
        }
    }
}

fn stop(position: f32, r: f32, g: f32, b: f32, a: f32) -> D2D1_GRADIENT_STOP {
    D2D1_GRADIENT_STOP {
        position,
        color: D2D1_COLOR_F { r, g, b, a },
    }
}

fn create_linear_gradient_brush(
    dc: &ID2D1DeviceContext,
    stops: &[D2D1_GRADIENT_STOP],
) -> Result<ID2D1LinearGradientBrush> {
    unsafe {
        let stop_collection = dc.CreateGradientStopCollection(
            stops,
            D2D1_COLOR_SPACE_SRGB,
            D2D1_COLOR_SPACE_SRGB,
            D2D1_BUFFER_PRECISION_8BPC_UNORM,
            D2D1_EXTEND_MODE_CLAMP,
            D2D1_COLOR_INTERPOLATION_MODE_PREMULTIPLIED,
        )?;
        let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
            startPoint: D2D_POINT_2F { x: 0.0, y: 0.0 },
            endPoint: D2D_POINT_2F { x: 0.0, y: 1.0 },
        };
        dc.CreateLinearGradientBrush(&props, None, &stop_collection)
    }
}

#[repr(C)]
struct AccentPolicy {
    accent_state: u32,
    accent_flags: u32,
    gradient_color: u32,
    animation_id: u32,
}

#[repr(C)]
struct WindowCompositionAttribData {
    attrib: u32,
    data: *mut std::ffi::c_void,
    size_of_data: usize,
}

type SetWindowCompositionAttributeFn =
    unsafe extern "system" fn(HWND, *mut WindowCompositionAttribData) -> BOOL;

fn set_window_composition_acrylic(hwnd: HWND, mode: BackdropMode) {
    static SWCA: std::sync::OnceLock<Option<SetWindowCompositionAttributeFn>> =
        std::sync::OnceLock::new();
    let func = *SWCA.get_or_init(|| unsafe {
        let user32 = GetModuleHandleW(w!("user32.dll")).ok()?;
        let proc = GetProcAddress(user32, s!("SetWindowCompositionAttribute"))?;
        Some(std::mem::transmute::<
            unsafe extern "system" fn() -> isize,
            SetWindowCompositionAttributeFn,
        >(proc))
    });
    let Some(swca) = func else {
        return;
    };

    let mut policy = match mode {
        BackdropMode::SmokedAcrylic => AccentPolicy {
            accent_state: 4, // ACCENT_ENABLE_ACRYLICBLURBEHIND
            accent_flags: 2,
            gradient_color: 0x1010_1216,
            animation_id: 0,
        },
        BackdropMode::LiquidGlass => AccentPolicy {
            accent_state: 4, // ACCENT_ENABLE_ACRYLICBLURBEHIND
            accent_flags: 2,
            gradient_color: 0x12FA_F2EC, // 0xAABBGGRR crystal sheer sky-ice tint
            animation_id: 0,
        },
        BackdropMode::None => AccentPolicy {
            accent_state: 0, // ACCENT_DISABLED
            accent_flags: 0,
            gradient_color: 0,
            animation_id: 0,
        },
    };
    let mut data = WindowCompositionAttribData {
        attrib: 19, // WCA_ACCENT_POLICY
        data: (&mut policy as *mut AccentPolicy).cast(),
        size_of_data: std::mem::size_of::<AccentPolicy>(),
    };
    unsafe {
        let _ = swca(hwnd, &mut data);
    }
}

/// Applies or removes Windows 11 Acrylic backdrop on overlay HWNDs.
/// Uses `ACCENT_ENABLE_ACRYLICBLURBEHIND` so blur persists cleanly across focus changes and
/// `SW_HIDE -> SW_SHOW` transitions instead of falling back to Windows 11's solid inactive tint.
/// When `mode == BackdropMode::None`, clears backdrop & corner frame completely so pure
/// DirectComposition per-pixel alpha transparency matches the Dock and Dynamic Island identically.
pub fn apply_dwm_backdrop(hwnd: HWND, mode: BackdropMode) {
    unsafe {
        let backdrop_auto: i32 = 0; // DWMSBT_AUTO (never let SystemBackdrop fall back to flat grey)
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &backdrop_auto as *const _ as *const _,
            std::mem::size_of::<i32>() as u32,
        );
        if mode != BackdropMode::None {
            let dark: i32 = 1;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                &dark as *const _ as *const _,
                std::mem::size_of::<i32>() as u32,
            );
            let corner = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &corner as *const _ as *const _,
                std::mem::size_of_val(&corner) as u32,
            );
            let margins = MARGINS {
                cxLeftWidth: -1,
                cxRightWidth: -1,
                cyTopHeight: -1,
                cyBottomHeight: -1,
            };
            let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
            set_window_composition_acrylic(hwnd, mode);
        } else {
            set_window_composition_acrylic(hwnd, BackdropMode::None);
            let corner = DWMWCP_DONOTROUND;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &corner as *const _ as *const _,
                std::mem::size_of_val(&corner) as u32,
            );
            let margins = MARGINS {
                cxLeftWidth: 0,
                cxRightWidth: 0,
                cyTopHeight: 0,
                cyBottomHeight: 0,
            };
            let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
        }
    }
}

#[allow(dead_code)]
pub fn apply_dwm_acrylic(hwnd: HWND, enabled: bool) {
    apply_dwm_backdrop(
        hwnd,
        if enabled {
            BackdropMode::SmokedAcrylic
        } else {
            BackdropMode::None
        },
    );
}

/// Excludes or restores a window from DXGI Desktop Duplication capture using
/// `SetWindowDisplayAffinity` (`WDA_EXCLUDEFROMCAPTURE` / `WDA_NONE`) so live Liquid Glass
/// refraction samples only the desktop/windows behind ChalzDock without a feedback loop.
pub fn set_window_capture_excluded(hwnd: HWND, excluded: bool) -> bool {
    if hwnd.0.is_null() {
        return false;
    }
    let affinity = if excluded {
        WDA_EXCLUDEFROMCAPTURE
    } else {
        WDA_NONE
    };
    unsafe { SetWindowDisplayAffinity(hwnd, affinity).is_ok() }
}

fn primary_monitor_rect() -> RECT {
    unsafe {
        let hmon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &mut info).as_bool() {
            info.rcMonitor
        } else {
            RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            }
        }
    }
}

fn monitor_rect_for_hwnd(hwnd: HWND) -> RECT {
    unsafe {
        let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &mut info).as_bool() {
            info.rcMonitor
        } else {
            primary_monitor_rect()
        }
    }
}

pub fn rect_f(x: f32, y: f32, w: f32, h: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}

pub fn point_in_rect(px: f32, py: f32, r: D2D_RECT_F) -> bool {
    px >= r.left && px <= r.right && py >= r.top && py <= r.bottom
}

pub fn wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
