//! 桌面镜像经 D3D11 输出磨砂背景和操作控件，正文在同一张 DIB 上绘制一次。
//! 静止背景复用像素缓存。系统关闭透明或捕获暂不可用时使用同版式的纯色底。
pub(crate) mod frost;
use std::cell::{Cell, RefCell};
use std::mem::size_of;
use std::ptr::null_mut;
use std::slice;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

use glass_backdrop::{list_outputs, DesktopCapture, Frame};
mod optics;
use glass_d3d11::{read_texture_rgba8, BackdropEncoding, Device, GlassControl, OutputEncoding};
use optics::{draw_panels, finish_material, Scene};
use windows::core::{Error, Result};
use windows::Win32::Foundation::{E_FAIL, RECT as CaptureRect};
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Device, ID3D11DeviceContext, ID3D11RenderTargetView, ID3D11ShaderResourceView,
    ID3D11Texture2D, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BOX,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_SAMPLE_DESC,
};
use windows_sys::Win32::Foundation::{COLORREF, HWND, POINT};
use windows_sys::Win32::Graphics::Gdi::{
    ClientToScreen, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush, GetDC,
    ReleaseDC, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    IsWindowVisible, SetWindowDisplayAffinity, UpdateLayeredWindow, ULW_ALPHA,
    WDA_EXCLUDEFROMCAPTURE,
};

use crate::app::App;
use crate::gfx;

const UNTRIED: u8 = 0;
const ACTIVE: u8 = 1;
const FAILED: u8 = 2;
static STATE: AtomicU8 = AtomicU8::new(UNTRIED);

/// 输入框的兜底底色（真正的玻璃有效时输入框完全透明，只在这里作为刷子备用）。
pub const INPUT_BG: (u8, u8, u8) = (34, 43, 72);

/// `WM_TIMER` 里用于更新桌面镜像的编号。
pub const POLL_TIMER_ID: usize = 0x7A31;

thread_local! {
    static PIPELINE: RefCell<Option<Pipeline>> = const { RefCell::new(None) };
    static FALLBACK: RefCell<Option<Surface>> = const { RefCell::new(None) };
    static RETRY: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// 当前是否应该使用玻璃输入样式；尚未尝试时也为真，避免第一次创建输入框就带上实底。
pub fn usable() -> bool {
    STATE.load(Ordering::Relaxed) != FAILED
}

/// 仅调试构建支持截图测试：跳过 WDA 排除并冻结桌面镜像，以便用普通截图工具
/// 查看真实的逐像素透明结果。发布构建不读取这个环境变量。
pub fn test_no_capture_exclusion() -> bool {
    #[cfg(debug_assertions)]
    {
        std::env::var_os("TINY_NOTES_TEST_UNEXCLUDED_CAPTURE").is_some()
    }
    #[cfg(not(debug_assertions))]
    {
        false
    }
}

// ───────────────────────────── 32 位 DIB 画布 ─────────────────────────────

/// 可被 GDI 绘制、也可被 `UpdateLayeredWindow` 直接消费的预乘 BGRA 位图。
struct Surface {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    width: i32,
    height: i32,
}

impl Surface {
    unsafe fn new(width: i32, height: i32) -> Option<Self> {
        if width < 1 || height < 1 || width > i16::MAX as i32 || height > i16::MAX as i32 {
            return None;
        }
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return None;
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut core::ffi::c_void = null_mut();
        let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if bitmap.is_null() || bits.is_null() {
            if !bitmap.is_null() {
                DeleteObject(bitmap);
            }
            DeleteDC(dc);
            return None;
        }
        let old = SelectObject(dc, bitmap);
        if old.is_null() {
            DeleteObject(bitmap);
            DeleteDC(dc);
            return None;
        }
        Some(Self {
            dc,
            bitmap,
            old,
            bits: bits as *mut u8,
            width,
            height,
        })
    }

    unsafe fn pixels_mut(&mut self) -> &mut [u8] {
        slice::from_raw_parts_mut(self.bits, self.width as usize * self.height as usize * 4)
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            if !self.old.is_null() {
                SelectObject(self.dc, self.old);
            }
            if !self.bitmap.is_null() {
                DeleteObject(self.bitmap);
            }
            if !self.dc.is_null() {
                DeleteDC(self.dc);
            }
        }
    }
}

unsafe fn surface_upload(hwnd: HWND, surface: &Surface) -> bool {
    surface_upload_region(hwnd, surface, surface.width, surface.height)
}

unsafe fn surface_upload_region(hwnd: HWND, surface: &Surface, width: i32, height: i32) -> bool {
    let screen = GetDC(null_mut());
    if screen.is_null() {
        return false;
    }
    let mut dst = POINT { x: 0, y: 0 };
    ClientToScreen(hwnd, &mut dst);
    let src = POINT { x: 0, y: 0 };
    let size = windows_sys::Win32::Foundation::SIZE {
        cx: width,
        cy: height,
    };
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    let ok = UpdateLayeredWindow(
        hwnd, screen, &dst, &size, surface.dc, &src, 0, &blend, ULW_ALPHA,
    ) != 0;
    ReleaseDC(null_mut(), screen);
    ok
}

// ───────────────────────────── 桌面与输出选择 ─────────────────────────────

unsafe fn window_origin(hwnd: HWND) -> POINT {
    let mut p = POINT { x: 0, y: 0 };
    ClientToScreen(hwnd, &mut p);
    p
}

fn window_capture_rect(origin: POINT, width: i32, height: i32) -> CaptureRect {
    CaptureRect {
        left: origin.x,
        top: origin.y,
        right: origin.x + width,
        bottom: origin.y + height,
    }
}

fn intersection_area(a: &CaptureRect, b: &CaptureRect) -> i64 {
    let l = a.left.max(b.left);
    let t = a.top.max(b.top);
    let r = a.right.min(b.right);
    let btm = a.bottom.min(b.bottom);
    (r - l).max(0) as i64 * (btm - t).max(0) as i64
}

/// 屏幕上的窗口矩形（物理像素）在捕获输出内需要排除的部分，坐标相对输出左上角。
fn capture_ignore(
    capture: &DesktopCapture,
    origin: POINT,
    width: i32,
    height: i32,
) -> [CaptureRect; 1] {
    let window = window_capture_rect(origin, width, height);
    let out = capture.output_rect();
    let l = window.left.max(out.left) - out.left;
    let t = window.top.max(out.top) - out.top;
    let r = window.right.min(out.right) - out.left;
    let b = window.bottom.min(out.bottom) - out.top;
    [CaptureRect {
        left: l,
        top: t,
        right: r.max(l),
        bottom: b.max(t),
    }]
}

// ───────────────────────────── GPU 管线 ─────────────────────────────

struct Pipeline {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    control: GlassControl,
    capture: DesktopCapture,
    width: u32,
    height: u32,
    scene_format: DXGI_FORMAT,
    scene: ID3D11Texture2D,
    scene_srv: ID3D11ShaderResourceView,
    scene_rtv: ID3D11RenderTargetView,
    target: ID3D11Texture2D,
    target_rtv: ID3D11RenderTargetView,
    background: Vec<u8>,
    cached: Option<(i32, i32, Scene)>,
    output: Surface,
}

// 以实际协商的镜像格式为准。分层窗口仍输出 BGRA8，FP16 输入保持线性，避免二次解码。
fn glass_control(
    device: &ID3D11Device,
    w: u32,
    h: u32,
    format: DXGI_FORMAT,
) -> Result<GlassControl> {
    let encoding = match format {
        DXGI_FORMAT_B8G8R8A8_UNORM => BackdropEncoding::Srgb,
        DXGI_FORMAT_R16G16B16A16_FLOAT => BackdropEncoding::Linear,
        _ => return Err(Error::from(E_FAIL)),
    };
    GlassControl::with_encodings(device, w, h, encoding, OutputEncoding::Srgb)
}

fn texture(
    device: &ID3D11Device,
    format: DXGI_FORMAT,
    w: u32,
    h: u32,
) -> Result<(
    ID3D11Texture2D,
    ID3D11ShaderResourceView,
    Option<ID3D11RenderTargetView>,
)> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    unsafe {
        let mut tex: Option<ID3D11Texture2D> = None;
        device.CreateTexture2D(&desc, None, Some(&mut tex))?;
        let tex = tex.ok_or_else(|| Error::from(E_FAIL))?;
        let mut srv: Option<ID3D11ShaderResourceView> = None;
        device.CreateShaderResourceView(&tex, None, Some(&mut srv))?;
        let mut rtv: Option<ID3D11RenderTargetView> = None;
        device.CreateRenderTargetView(&tex, None, Some(&mut rtv))?;
        Ok((tex, srv.ok_or_else(|| Error::from(E_FAIL))?, rtv))
    }
}

impl Pipeline {
    unsafe fn new(hwnd: HWND, width: u32, height: u32) -> Result<Self> {
        let Device { device, context } = Device::new()?;
        let origin = window_origin(hwnd);
        let window = window_capture_rect(origin, width as i32, height as i32);
        let mut best: Option<(i64, glass_backdrop::OutputInfo)> = None;
        for info in list_outputs(&device)? {
            let area = intersection_area(&window, &info.desktop_rect);
            if area > 0 && best.as_ref().is_none_or(|(a, _)| area > *a) {
                best = Some((area, info));
            }
        }
        let (_, info) = best.ok_or_else(|| Error::from(E_FAIL))?;
        let mut capture = DesktopCapture::new(&device, &context, info.index)?;
        capture.set_verify_ignored_changes(true);
        capture.set_verify_all_changes(true);
        Self::with_capture(device, context, capture, width, height)
    }

    unsafe fn with_capture(
        device: ID3D11Device,
        context: ID3D11DeviceContext,
        capture: DesktopCapture,
        width: u32,
        height: u32,
    ) -> Result<Self> {
        let scene_format = DXGI_FORMAT(capture.mirror_format());
        let control = glass_control(&device, width, height, scene_format)?;
        let (scene, scene_srv, scene_rtv) = texture(&device, scene_format, width, height)?;
        let (target, _target_srv, target_rtv) =
            texture(&device, DXGI_FORMAT_B8G8R8A8_UNORM, width, height)?;
        let scene_rtv = scene_rtv.ok_or_else(|| Error::from(E_FAIL))?;
        let target_rtv = target_rtv.ok_or_else(|| Error::from(E_FAIL))?;
        let output =
            Surface::new(width as i32, height as i32).ok_or_else(|| Error::from(E_FAIL))?;
        Ok(Self {
            device,
            context,
            control,
            capture,
            width,
            height,
            scene_format,
            scene,
            scene_srv,
            scene_rtv,
            target,
            target_rtv,
            background: Vec::new(),
            cached: None,
            output,
        })
    }

    fn ignore(&self, hwnd: HWND) -> [CaptureRect; 1] {
        capture_ignore(
            &self.capture,
            unsafe { window_origin(hwnd) },
            self.width as i32,
            self.height as i32,
        )
    }

    fn fits(&self, hwnd: HWND) -> bool {
        let window = window_capture_rect(
            unsafe { window_origin(hwnd) },
            self.width as i32,
            self.height as i32,
        );
        // 窗口略微越过边界时仍能复用捕获设备，避免每帧重编译着色器。
        let out = self.capture.output_rect();
        let area = intersection_area(&window, &out);
        area > 0
            && (area * 2 >= self.width as i64 * self.height as i64
                || list_outputs(&self.device).is_ok_and(|outputs| {
                    !outputs
                        .iter()
                        .any(|o| intersection_area(&window, &o.desktop_rect) > area)
                }))
    }

    /// 新管线刚建好时，镜像纹理里还没有欢迎画面；等一帧真正的桌面。
    unsafe fn warm_up(&mut self, hwnd: HWND) -> Result<()> {
        let ignore = self.ignore(hwnd);
        for _ in 0..8 {
            match self.capture.acquire(16, &ignore)? {
                Frame::Changed | Frame::Echo => return Ok(()),
                Frame::Idle => {}
            }
        }
        Err(Error::from(E_FAIL))
    }

    /// 只刷新镜像，不做 GPU 绘制。用于轻量轮询。
    fn refresh(&mut self, hwnd: HWND, timeout_ms: u32) -> Result<Frame> {
        let ignore = self.ignore(hwnd);
        let frame = self.capture.acquire(timeout_ms, &ignore)?;
        if self.capture.mirror_format() != self.scene_format.0 {
            return Err(Error::from(E_FAIL));
        }
        if frame == Frame::Changed {
            let r = ignore[0];
            if !self
                .capture
                .last_copied()
                .iter()
                .any(|rect| intersection_area(rect, &r) > 0)
            {
                return Ok(Frame::Idle);
            }
            self.cached = None;
        }
        Ok(frame)
    }

    unsafe fn compose(&mut self, app: &App, hwnd: HWND) -> Result<()> {
        let origin = window_origin(hwnd);
        let key = (origin.x, origin.y, Scene::new(app));
        if self.cached.as_ref() != Some(&key) {
            let (w, h) = (self.width, self.height);
            self.context
                .ClearRenderTargetView(&self.target_rtv, &[0.0, 0.0, 0.0, 0.0]);
            self.context
                .ClearRenderTargetView(&self.scene_rtv, &[0.0, 0.0, 0.0, 0.0]);

            // 背景贴图只取窗口覆盖到的桌面区域；窗口在输出里的偏移可能不为零。
            let window = window_capture_rect(origin, w as i32, h as i32);
            let out = self.capture.output_rect();
            let il = window.left.max(out.left);
            let it = window.top.max(out.top);
            let ir = window.right.min(out.right);
            let ib = window.bottom.min(out.bottom);
            if ir > il && ib > it {
                let bx = D3D11_BOX {
                    left: (il - out.left) as u32,
                    top: (it - out.top) as u32,
                    right: (ir - out.left) as u32,
                    bottom: (ib - out.top) as u32,
                    front: 0,
                    back: 1,
                };
                let dst_x = (il - window.left) as u32;
                let dst_y = (it - window.top) as u32;
                self.context.CopySubresourceRegion(
                    &self.scene,
                    0,
                    dst_x,
                    dst_y,
                    0,
                    self.capture.mirror(),
                    0,
                    Some(&bx as *const D3D11_BOX),
                );
            }

            draw_panels(
                app,
                &key.2,
                &self.control,
                &self.context,
                &self.scene_srv,
                &self.target_rtv,
            );
            let (_, _, rgba) = read_texture_rgba8(&self.device, &self.context, &self.target)?;
            finish_material(app, &key.2, &rgba, &mut self.output);
            self.background.clear();
            self.background.extend_from_slice(self.output.pixels_mut());
            self.cached = Some(key);
        } else {
            self.output.pixels_mut().copy_from_slice(&self.background);
        }
        compose_ui(app, &self.background, &mut self.output);
        Ok(())
    }

    unsafe fn upload(&self, hwnd: HWND) -> bool {
        surface_upload(hwnd, &self.output)
    }
}

fn fallback(app: &App, width: i32, height: i32) -> bool {
    FALLBACK.with(|slot| {
        let mut guard = slot.borrow_mut();
        if guard
            .as_ref()
            .is_none_or(|s| s.width != width || s.height != height)
        {
            *guard = None;
            *guard = unsafe { Surface::new(width, height) };
        }
        let Some(surface) = guard.as_mut() else {
            return false;
        };
        unsafe {
            gfx::fill(surface.dc, 0, 0, width, height, COLORREF::default());
            app.paint(surface.dc);
            GdiFlush();
            finish_alpha(surface, app.s(28));
            surface_upload(app.hwnd, surface)
        }
    })
}

// ───────────────────────────── 玻璃面板与材质 ─────────────────────────────

unsafe fn compose_ui(app: &App, background: &[u8], surface: &mut Surface) {
    app.paint_layers(surface.dc, true);
    GdiFlush();
    // 使用真实玻璃底淡出滚出视区的字形，避免在渐变壁纸上出现横贯窗口的纯色条。
    if app.max_scroll() > 0 {
        let width = surface.width as usize;
        let height = surface.height;
        let left = app.s(16) as usize;
        let pixels = surface.pixels_mut();
        let feather = app.s(10);
        for (show, y, dy) in [
            (app.scroll > 0, app.list_top(), 1),
            (app.scroll < app.max_scroll(), app.list_bottom() - 1, -1),
        ] {
            if !show || width <= 2 * left {
                continue;
            }
            for j in 0..feather {
                let row = y + dy * j;
                if !(0..height).contains(&row) {
                    continue;
                }
                let a = (feather - j) as u32 * 256 / feather as u32;
                let start = 4 * (row as usize * width + left);
                let end = start + (width - 2 * left) * 4;
                for (d, &s) in pixels[start..end].iter_mut().zip(&background[start..end]) {
                    *d = ((s as u32 * a + *d as u32 * (256 - a)) >> 8) as u8;
                }
            }
        }
    }
    if let Some(menu) = app.menu.as_ref() {
        // 菜单玻璃透出的是折射后的颜色，不让下方的字形和分隔线重叠。
        optics::restore_menu(app, menu.rect, background, surface);
        app.paint_menu(surface.dc, true);
        GdiFlush();
    }
    finish_alpha(surface, app.s(28));
}

// GDI 写字会清零 alpha。正文区域全覆盖，只对四角重建抗锯齿和预乘色。
unsafe fn finish_alpha(surface: &mut Surface, radius: i32) {
    let (w, h) = (surface.width as usize, surface.height as usize);
    let pixels = surface.pixels_mut();
    for p in pixels.as_chunks_mut::<4>().0 {
        p[3] = 255;
    }
    mask_corners(surface, radius, w, h);
}

unsafe fn mask_corners(surface: &mut Surface, radius: i32, w: usize, h: usize) {
    let stride = surface.width as usize;
    let pixels = surface.pixels_mut();
    let radius = (radius as usize).min(w / 2).min(h / 2);
    for y in 0..radius {
        for x in 0..radius {
            let dx = (radius - x) as f32 - 0.5;
            let dy = (radius - y) as f32 - 0.5;
            let a = ((radius as f32 + 0.5 - dx.hypot(dy)).clamp(0., 1.) * 255.).round() as u32;
            if a == 255 {
                continue;
            }
            for (u, v) in [
                (x, y),
                (w - 1 - x, y),
                (x, h - 1 - y),
                (w - 1 - x, h - 1 - y),
            ] {
                let i = (v * stride + u) * 4;
                for c in &mut pixels[i..i + 4] {
                    *c = ((*c as u32 * a + 127) / 255) as u8;
                }
            }
        }
    }
}

fn cooling_down() -> bool {
    RETRY.get().is_some_and(|at| Instant::now() < at)
}

/// 必须在显示窗前调用：让本窗口不进入自己的桌面截图（防止无限镜像）。
pub unsafe fn prepare(hwnd: HWND) {
    if test_no_capture_exclusion() {
        return;
    }
    if SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) == 0 {
        STATE.store(FAILED, Ordering::Relaxed);
    }
}

/// 动画或轮询发现桌面已变：刷新镜像，返回 `true` 时由调用方 InvalidateRect。
pub unsafe fn poll(app: &App) -> bool {
    if app.appearance.opaque
        || app.resizing
        || cooling_down()
        || test_no_capture_exclusion()
        || STATE.load(Ordering::Relaxed) == FAILED
        || IsWindowVisible(app.hwnd) == 0
    {
        return false;
    }
    PIPELINE.with(|slot| {
        let mut guard = slot.borrow_mut();
        let Some(pipeline) = guard.as_mut() else {
            // 第一次绘制还没发生：让 WM_PAINT 去做。已成功过但丢了捕获时重试。
            return true;
        };
        if !pipeline.fits(app.hwnd) {
            *guard = None;
            return true;
        }
        match pipeline.refresh(app.hwnd, 0) {
            Ok(Frame::Changed) => true,
            Ok(Frame::Idle | Frame::Echo) => false,
            Err(_) => {
                // ACCESS_LOST（锁屏、分辨率改变、UAC 等）或其他捕获错误：重建。
                *guard = None;
                RETRY.set(Some(Instant::now() + Duration::from_millis(500)));
                true
            }
        }
    })
}

/// 隐藏到托盘或切换纯色时停止轮询，同时释放桌面镜像。
pub unsafe fn sync_polling(app: &App, visible: bool) {
    if visible && !app.appearance.opaque && usable() && !test_no_capture_exclusion() {
        windows_sys::Win32::UI::WindowsAndMessaging::SetTimer(app.hwnd, POLL_TIMER_ID, 16, None);
    } else {
        windows_sys::Win32::UI::WindowsAndMessaging::KillTimer(app.hwnd, POLL_TIMER_ID);
        shutdown();
    }
}

pub unsafe fn shutdown() {
    PIPELINE.with(|slot| *slot.borrow_mut() = None);
    FALLBACK.with(|slot| *slot.borrow_mut() = None);
}

/// 绘制一帧。先走真正的玻璃路径；失败时使用对应主题的纯色背景。
/// 返回 `false` 表示连兜底位图都没能显示（调用方仍可走原版 GDI）。
pub unsafe fn present(app: &App, width: i32, height: i32) -> bool {
    if app.appearance.opaque
        || app.resizing
        || cooling_down()
        || !usable()
        || width < 8
        || height < 8
    {
        return fallback(app, width, height);
    }
    let (w, h) = (width as u32, height as u32);
    let result = PIPELINE.with(|slot| -> Result<()> {
        let mut guard = slot.borrow_mut();
        if guard.as_ref().is_none_or(|p| !p.fits(app.hwnd)) {
            *guard = None;
            let mut pipeline = Pipeline::new(app.hwnd, w, h)?;
            pipeline.warm_up(app.hwnd)?;
            *guard = Some(pipeline);
        } else if guard
            .as_ref()
            .is_some_and(|p| (p.width, p.height) != (w, h))
        {
            // 同一显示器拉伸，不重启桌面复制会话，也无需等待一张新桌面帧。
            let Pipeline {
                device,
                context,
                capture,
                ..
            } = guard.take().ok_or_else(|| Error::from(E_FAIL))?;
            *guard = Some(Pipeline::with_capture(device, context, capture, w, h)?);
        }
        let pipeline = guard.as_mut().ok_or_else(|| Error::from(E_FAIL))?;
        // 有新的桌面镜像就取；没有就沿用上一帧镜像（不做无意义的重复绘制）。
        if !test_no_capture_exclusion() {
            pipeline.refresh(app.hwnd, 0)?;
        }
        pipeline.compose(app, app.hwnd)?;
        if pipeline.upload(app.hwnd) {
            Ok(())
        } else {
            Err(Error::from(E_FAIL))
        }
    });
    match result {
        Ok(()) => {
            STATE.store(ACTIVE, Ordering::Relaxed);
            RETRY.set(None);
            true
        }
        Err(_) => {
            PIPELINE.with(|slot| *slot.borrow_mut() = None);
            RETRY.set(Some(Instant::now() + Duration::from_secs(3)));
            fallback(app, width, height)
        }
    }
}

/// 用固定的测试底图走真实着色器和排版路径，避免采集桌面或依赖桌面内容。
#[cfg(all(test, debug_assertions))]
pub unsafe fn export_glass(app: &App, path: &std::path::Path) {
    let Device { device, context } = Device::new().unwrap();
    let (w, h) = (app.width as u32, app.height as u32);
    let control = glass_control(&device, w, h, DXGI_FORMAT_B8G8R8A8_UNORM).unwrap();
    let (scene, srv, _) = texture(&device, DXGI_FORMAT_B8G8R8A8_UNORM, w, h).unwrap();
    let (target, _, rtv) = texture(&device, DXGI_FORMAT_B8G8R8A8_UNORM, w, h).unwrap();
    let studio = path
        .file_stem()
        .is_some_and(|n| n.to_string_lossy().contains("studio"));
    let mut bg = Vec::<u8>::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let u = x as f32 / w as f32;
            let v = y as f32 / h as f32;
            if studio {
                bg.extend_from_slice(&crate::debug::studio(u, v));
                continue;
            }
            let t = (0.5 + 0.5 * (u * 4. + v * 6.).sin()).powi(2);
            bg.extend_from_slice(&[
                (245. - 100. * t) as u8,
                (130. + 70. * u) as u8,
                (84. + 166. * t) as u8,
                255,
            ]);
        }
    }
    context.UpdateSubresource(&scene, 0, None, bg.as_ptr().cast(), w * 4, 0);
    let rtv = rtv.unwrap();
    context.ClearRenderTargetView(&rtv, &[0.; 4]);
    let layers = Scene::new(app);
    draw_panels(app, &layers, &control, &context, &srv, &rtv);
    let (_, _, rgba) = read_texture_rgba8(&device, &context, &target).unwrap();
    let mut surface = Surface::new(app.width, app.height).unwrap();
    finish_material(app, &layers, &rgba, &mut surface);
    let background = surface.pixels_mut().to_vec();
    compose_ui(app, &background, &mut surface);
    let px = surface.pixels_mut();
    assert_eq!(px[3], 0);
    assert_eq!(px[((w * h / 2 + w / 2) * 4 + 3) as usize], 255);
    std::fs::write(path, px).unwrap();
    if path.file_stem().is_some_and(|name| {
        matches!(
            name.to_str(),
            Some("light_clear" | "dark_clear" | "light_studio" | "dark_studio")
        )
    }) {
        frost::export(app, &mut surface, &path.with_extension("frost"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn linear_desktop_decodes_once_and_outputs_srgb() {
        // 仅在有图形设备时显式运行。使用固定颜色的浮点纹理，无需读取当前桌面。
        if std::env::var_os("TINYNOTS_GLASS_PREVIEW").is_none() {
            return;
        }
        use glass_core::{Material, RoundedRect};
        use glass_d3d11::GlassItem;
        unsafe {
            let Device { device, context } = Device::new().unwrap();
            let format = DXGI_FORMAT_R16G16B16A16_FLOAT;
            let control = glass_control(&device, 96, 96, format).unwrap();
            let (_scene, srv, source) = texture(&device, format, 96, 96).unwrap();
            let (target, _, dest) = texture(&device, DXGI_FORMAT_B8G8R8A8_UNORM, 96, 96).unwrap();
            let dest = dest.unwrap();
            context.ClearRenderTargetView(&source.unwrap(), &[0.25, 0.5, 1.5, 1.]);
            context.ClearRenderTargetView(&dest, &[0.; 4]);
            let m = Material {
                exposure: 1.,
                saturation: 1.,
                ..Material::regular()
            };
            let rect = RoundedRect::from_rect(0., 0., 96., 96., 20.);
            control.draw_batch(
                &context,
                &srv,
                &dest,
                control.size(),
                m.blur,
                &[GlassItem::new(rect, &m)],
            );
            let (_, _, rgba) = read_texture_rgba8(&device, &context, &target).unwrap();
            let center = rgba.as_chunks::<4>().0[48 * 96 + 48];
            for (value, want) in center.into_iter().zip([137, 188, 255, 255]) {
                assert!(value.abs_diff(want) <= 2, "{center:?}");
            }
        }
    }

    #[test]
    fn corners_are_premultiplied_and_center_is_opaque() {
        unsafe {
            let mut s = Surface::new(40, 48).unwrap();
            for p in s.pixels_mut().as_chunks_mut::<4>().0 {
                *p = [255, 127, 0, 0];
            }
            finish_alpha(&mut s, 15);
            let px = s.pixels_mut().as_chunks::<4>().0;
            assert_eq!(px[0], [0; 4]);
            assert_eq!(px[20 + 24 * 40], [255, 127, 0, 255]);
            assert!(px.iter().any(|p| p[3] > 0 && p[3] < 255));
            for (p, q) in px.iter().zip(px.iter().rev()) {
                assert_eq!(p, q);
                assert_eq!(p[0], p[3]);
                assert!(p[1] <= p[3]);
            }
        }
    }
}
