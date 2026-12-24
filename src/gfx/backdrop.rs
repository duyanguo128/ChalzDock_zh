use std::time::{Duration, Instant};
use windows::core::Interface;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Device, ID3D11DeviceContext, ID3D11ShaderResourceView, ID3D11Texture2D,
    D3D11_BIND_SHADER_RESOURCE, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_MODE_ROTATION_IDENTITY, DXGI_MODE_ROTATION_UNSPECIFIED, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    IDXGIDevice, IDXGIOutput1, IDXGIOutputDuplication, DXGI_ERROR_WAIT_TIMEOUT,
    DXGI_OUTDUPL_FRAME_INFO,
};

const RETRY_BACKOFF: Duration = Duration::from_millis(1500);

/// GPU live-backdrop provider for the HLSL optical Liquid Glass shader.
/// Allocates zero RAM/VRAM until Live Refraction is explicitly enabled, then uses
/// zero-CPU-copy DXGI Desktop Duplication (`CopyResource` GPU→GPU).
pub struct BackdropManager {
    dupl: Option<IDXGIOutputDuplication>,
    live_tex: Option<ID3D11Texture2D>,
    live_srv: Option<ID3D11ShaderResourceView>,
    live_tex_w: u32,
    live_tex_h: u32,
    live_tex_fmt: u32,
    live_bounds: RECT,
    has_live_frame: bool,
    retry_after: Option<Instant>,
}

impl BackdropManager {
    pub fn new(mon_bounds: RECT) -> Self {
        Self {
            dupl: None,
            live_tex: None,
            live_srv: None,
            live_tex_w: 0,
            live_tex_h: 0,
            live_tex_fmt: 0,
            live_bounds: mon_bounds,
            has_live_frame: false,
            retry_after: None,
        }
    }

    /// Returns `true` if any DXGI duplication or live capture texture/state is currently held.
    pub fn has_live_resources(&self) -> bool {
        self.dupl.is_some()
            || self.live_tex.is_some()
            || self.live_srv.is_some()
            || self.has_live_frame
            || self.retry_after.is_some()
    }

    /// Returns the active live DXGI capture SRV and its screen-space bounds when available
    /// and covering `win_center_px`; otherwise `None`.
    pub fn active_live_backdrop(
        &self,
        win_center_px: (i32, i32),
    ) -> Option<(&ID3D11ShaderResourceView, RECT)> {
        if !self.has_live_frame {
            return None;
        }
        let srv = self.live_srv.as_ref()?;
        let b = self.live_bounds;
        if win_center_px.0 >= b.left
            && win_center_px.0 < b.right
            && win_center_px.1 >= b.top
            && win_center_px.1 < b.bottom
        {
            Some((srv, b))
        } else {
            None
        }
    }

    /// Releases DXGI OutputDuplication and live capture VRAM when Live Refraction is turned off.
    /// Returns `true` if GPU live-capture buffers were actually freed.
    pub fn release_live(&mut self) -> bool {
        let had_gpu = self.dupl.is_some() || self.live_tex.is_some() || self.live_srv.is_some();
        if !had_gpu && !self.has_live_frame && self.retry_after.is_none() {
            return false;
        }
        self.dupl = None;
        self.live_tex = None;
        self.live_srv = None;
        self.live_tex_w = 0;
        self.live_tex_h = 0;
        self.live_tex_fmt = 0;
        self.has_live_frame = false;
        self.retry_after = None;
        had_gpu
    }

    /// Resets live duplication and updates monitor bounds after display/DPI changes.
    /// Returns `true` if GPU live-capture buffers were freed.
    pub fn on_display_changed(&mut self, mon_bounds: RECT) -> bool {
        let released = self.release_live();
        self.live_bounds = mon_bounds;
        released
    }

    /// Non-blocking 0ms poll of DXGI Desktop Duplication.
    /// Returns `true` ONLY when a fresh desktop frame was copied on the GPU so callers
    /// avoid repainting when the desktop is idle (~0% GPU).
    pub fn poll_live_frame(
        &mut self,
        device: &ID3D11Device,
        ctx: &ID3D11DeviceContext,
    ) -> bool {
        if self.dupl.is_none() {
            if let Some(until) = self.retry_after {
                if Instant::now() < until {
                    return false;
                }
            }
            if !self.init_duplication(device) {
                self.retry_after = Some(Instant::now() + RETRY_BACKOFF);
                return false;
            }
        }

        let Some(dupl) = self.dupl.clone() else {
            return false;
        };

        let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut desktop_res = None;
        let acquire = unsafe { dupl.AcquireNextFrame(0, &mut frame_info, &mut desktop_res) };

        match acquire {
            Err(err) if err.code() == DXGI_ERROR_WAIT_TIMEOUT => false,
            Err(_) => {
                // Access lost (UAC, lock screen, mode switch, RDP) -> clean fallback + backoff
                self.dupl = None;
                self.has_live_frame = false;
                self.retry_after = Some(Instant::now() + RETRY_BACKOFF);
                false
            }
            Ok(()) => {
                let mut updated = false;
                let has_visual_update = frame_info.LastPresentTime != 0
                    || frame_info.TotalMetadataBufferSize > 0
                    || !self.has_live_frame;

                if has_visual_update {
                    if let Some(res) = desktop_res {
                        if let Ok(src_tex) = res.cast::<ID3D11Texture2D>() {
                            updated = self.copy_live_texture(device, ctx, &src_tex);
                        }
                    }
                }
                unsafe {
                    let _ = dupl.ReleaseFrame();
                }
                updated
            }
        }
    }

    fn init_duplication(&mut self, device: &ID3D11Device) -> bool {
        unsafe {
            let Ok(dxgi_device) = device.cast::<IDXGIDevice>() else {
                return false;
            };
            let Ok(adapter) = dxgi_device.GetAdapter() else {
                return false;
            };

            let mut primary_output = None;
            let mut primary_bounds = self.live_bounds;
            let mut primary_rotated = false;
            let mut idx = 0u32;
            while let Ok(output) = adapter.EnumOutputs(idx) {
                if let Ok(desc) = output.GetDesc() {
                    let r = desc.DesktopCoordinates;
                    if primary_output.is_none() || (r.left == 0 && r.top == 0) {
                        primary_output = Some(output);
                        primary_bounds = r;
                        primary_rotated = desc.Rotation != DXGI_MODE_ROTATION_IDENTITY
                            && desc.Rotation != DXGI_MODE_ROTATION_UNSPECIFIED;
                        if r.left == 0 && r.top == 0 {
                            break;
                        }
                    }
                }
                idx += 1;
            }

            if primary_rotated {
                // Skip unrotated DXGI live capture on rotated portrait outputs;
                // shader cleanly uses screen-share-safe translucent glass shell.
                self.retry_after = Some(Instant::now() + Duration::from_secs(30));
                return false;
            }

            let Some(output) = primary_output else {
                return false;
            };
            let Ok(output1) = output.cast::<IDXGIOutput1>() else {
                return false;
            };
            let Ok(dupl) = output1.DuplicateOutput(device) else {
                return false;
            };

            self.dupl = Some(dupl);
            self.live_bounds = primary_bounds;
            self.retry_after = None;
            true
        }
    }

    fn copy_live_texture(
        &mut self,
        device: &ID3D11Device,
        ctx: &ID3D11DeviceContext,
        src_tex: &ID3D11Texture2D,
    ) -> bool {
        unsafe {
            let mut src_desc = D3D11_TEXTURE2D_DESC::default();
            src_tex.GetDesc(&mut src_desc);
            if src_desc.Width == 0 || src_desc.Height == 0 {
                return false;
            }

            let fmt_raw = src_desc.Format.0 as u32;
            let need_realloc = self.live_tex.is_none()
                || self.live_srv.is_none()
                || self.live_tex_w != src_desc.Width
                || self.live_tex_h != src_desc.Height
                || self.live_tex_fmt != fmt_raw;

            if need_realloc {
                let dst_desc = D3D11_TEXTURE2D_DESC {
                    Width: src_desc.Width,
                    Height: src_desc.Height,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: src_desc.Format,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                    CPUAccessFlags: 0,
                    MiscFlags: 0,
                };
                let mut tex = None;
                if device
                    .CreateTexture2D(&dst_desc, None, Some(&mut tex))
                    .is_err()
                {
                    return false;
                }
                let Some(tex) = tex else {
                    return false;
                };
                let mut srv = None;
                if device
                    .CreateShaderResourceView(&tex, None, Some(&mut srv))
                    .is_err()
                {
                    return false;
                }
                let Some(srv) = srv else {
                    return false;
                };
                self.live_tex = Some(tex);
                self.live_srv = Some(srv);
                self.live_tex_w = src_desc.Width;
                self.live_tex_h = src_desc.Height;
                self.live_tex_fmt = fmt_raw;
            }

            if let Some(dst_tex) = &self.live_tex {
                ctx.CopyResource(dst_tex, src_tex);
                self.has_live_frame = true;
                true
            } else {
                false
            }
        }
    }
}
