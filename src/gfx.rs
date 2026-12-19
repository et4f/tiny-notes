//! GDI / GDI+ 绘制小工具：字体、填充、线条、文字、抗锯齿圆角矩形、半透明着色与阴影。
//!
//! 文字始终用 GDI 画（采用灰度抗锯齿，避免彩色边缘）；形状用 GDI+ 画，可以用 ARGB 半透明颜色
//! 直接叠在已经画好的内容上。GDI+ 不可用时自动退回 GDI（半透明按不透明处理）。

use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use windows_sys::Win32::Foundation::{COLORREF, RECT, SIZE};
use windows_sys::Win32::Graphics::Gdi::{
    AddFontMemResourceEx, CreateFontW, CreatePen, CreateSolidBrush, DeleteObject, DrawTextW,
    FillRect, GetStockObject, GetTextExtentExPointW, GetTextExtentPoint32W, LineTo, MoveToEx,
    RoundRect, SelectObject, SetBkMode, SetDCBrushColor, SetDCPenColor, SetTextColor,
    ANTIALIASED_QUALITY, DC_BRUSH, DC_PEN, DEFAULT_CHARSET, HDC, HFONT, NULL_BRUSH, NULL_PEN,
    PS_SOLID, TRANSPARENT,
};
use windows_sys::Win32::Graphics::GdiPlus::{
    FillModeAlternate, GdipAddPathArc, GdipAddPathLine, GdipClosePathFigure, GdipCreateFromHDC,
    GdipCreatePath, GdipCreatePen1, GdipCreateSolidFill, GdipDeleteBrush, GdipDeleteGraphics,
    GdipDeletePath, GdipDeletePen, GdipDrawLines, GdipDrawPath, GdipFillPath, GdipSetPenEndCap,
    GdipSetPenLineJoin, GdipSetPenStartCap, GdipSetSmoothingMode, GdiplusShutdown, GpBrush,
    GpGraphics, GpPath, GpPen, GpSolidFill, LineCapRound, LineJoinRound, PointF,
    SmoothingModeAntiAlias, UnitPixel,
};

/// GDI+ 启动令牌，0 表示不可用（此时圆角退回 GDI 绘制）。
static GDIP_TOKEN: AtomicUsize = AtomicUsize::new(0);
static EMBEDDED_FONT_READY: AtomicBool = AtomicBool::new(false);

pub fn set_gdiplus_token(token: usize) {
    GDIP_TOKEN.store(token, Ordering::Relaxed);
}

pub fn set_embedded_font_ready(ready: bool) {
    EMBEDDED_FONT_READY.store(ready, Ordering::Relaxed);
}

/// 内嵌字体是否加载成功。
pub fn embedded_font_ready() -> bool {
    EMBEDDED_FONT_READY.load(Ordering::Relaxed)
}

/// 内嵌的 OPPO Sans 4.0（未修改的原始字体文件，见 LICENSE 与 README 中的字体授权说明）。
static OPPO_FONT_DATA: &[u8] = include_bytes!("../fonts/OPPO Sans 4.0.ttf");

/// 把内嵌字体装进本进程，之后可以按名字取 Light / Regular / Bold 实例。返回是否加载成功。
pub fn load_embedded_font() -> bool {
    let mut count = 0u32;
    // SAFETY: 字体数据在程序里，生命周期是整个进程；只调用一次。
    let handle = unsafe {
        AddFontMemResourceEx(
            OPPO_FONT_DATA.as_ptr() as *const core::ffi::c_void,
            OPPO_FONT_DATA.len() as u32,
            null(),
            &mut count as *mut u32 as *const u32,
        )
    };
    let ready = !handle.is_null() && count > 0;
    set_embedded_font_ready(ready);
    ready
}

/// 程序退出前释放 GDI+。
pub unsafe fn shutdown_gdiplus() {
    let token = GDIP_TOKEN.swap(0, Ordering::Relaxed);
    if token != 0 {
        GdiplusShutdown(token);
    }
}

pub fn font_face() -> &'static str {
    if embedded_font_ready() {
        "OPPO Sans 4.0"
    } else {
        "OPPOSans"
    }
}

/// 以像素为单位创建字体；`dpi` 为 96 时字号即 `size`。
pub unsafe fn make_font(size: i32, weight: i32, dpi: i32, face_name: &str) -> HFONT {
    let face = wide(face_name);
    let h = -(((size as f32) * (dpi as f32) / 96.0).round() as i32);
    CreateFontW(
        h,
        0,
        0,
        0,
        weight,
        0,
        0,
        0,
        DEFAULT_CHARSET as u32,
        0,
        0,
        ANTIALIASED_QUALITY as u32,
        0,
        face.as_ptr(),
    )
}

/// 测量 `text` 用 `font` 绘制时的宽度（像素）。
pub unsafe fn text_width(hdc: HDC, text: &str, font: HFONT) -> i32 {
    let w = wide(text);
    let old = SelectObject(hdc, font);
    let mut size = SIZE::default();
    GetTextExtentPoint32W(hdc, w.as_ptr(), (w.len() - 1) as i32, &mut size);
    SelectObject(hdc, old);
    size.cx
}

/// 当前选入 `hdc` 的字体下，`units` 里最多有多少个 UTF-16 单元能放进 `max_width` 像素。
/// 一次调用得出结果，不需要逐字测量。
pub unsafe fn fit_chars(hdc: HDC, units: &[u16], max_width: i32) -> usize {
    if units.is_empty() {
        return 0;
    }
    let mut fit = 0i32;
    let mut size = SIZE::default();
    GetTextExtentExPointW(
        hdc,
        units.as_ptr(),
        units.len() as i32,
        max_width,
        &mut fit,
        null_mut(),
        &mut size,
    );
    fit.max(0) as usize
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 用实心颜色填充矩形。借用设备上下文自带的画刷，不反复创建 GDI 对象。
pub unsafe fn fill(hdc: HDC, l: i32, t: i32, r: i32, b: i32, color: COLORREF) {
    let rc = RECT {
        left: l,
        top: t,
        right: r,
        bottom: b,
    };
    SetDCBrushColor(hdc, color);
    FillRect(hdc, &rc, GetStockObject(DC_BRUSH));
}

/// 水平发丝线：`y` 取整到像素，保证是干净的一行。
pub unsafe fn hairline(hdc: HDC, left: i32, right: i32, y: i32, color: COLORREF) {
    fill(hdc, left, y, right, y + 1, color);
}

pub unsafe fn line(hdc: HDC, x1: i32, y1: i32, x2: i32, y2: i32, width: i32, color: COLORREF) {
    // 1 像素的线用设备上下文自带的画笔；更粗的线才单独创建。
    let created;
    let pen = if width <= 1 {
        SetDCPenColor(hdc, color);
        created = false;
        GetStockObject(DC_PEN)
    } else {
        created = true;
        CreatePen(PS_SOLID, width, color)
    };
    let old = SelectObject(hdc, pen);
    MoveToEx(hdc, x1, y1, null_mut());
    LineTo(hdc, x2, y2);
    SelectObject(hdc, old);
    if created {
        DeleteObject(pen);
    }
}

pub unsafe fn draw_text(
    hdc: HDC,
    text: &str,
    mut rc: RECT,
    font: HFONT,
    color: COLORREF,
    flags: u32,
) {
    let w = wide(text);
    let old = SelectObject(hdc, font);
    SetTextColor(hdc, color);
    SetBkMode(hdc, TRANSPARENT as i32);
    DrawTextW(hdc, w.as_ptr(), -1, &mut rc, flags);
    SelectObject(hdc, old);
}

// ── GDI+ ────────────────────────────────────────────────────────────────────

unsafe fn new_graphics(hdc: HDC) -> *mut GpGraphics {
    if GDIP_TOKEN.load(Ordering::Relaxed) == 0 {
        return null_mut();
    }
    let mut graphics: *mut GpGraphics = null_mut();
    if GdipCreateFromHDC(hdc, &mut graphics) != 0 {
        return null_mut();
    }
    GdipSetSmoothingMode(graphics, SmoothingModeAntiAlias);
    graphics
}

/// 圆角矩形路径，四角用 90° 圆弧。
unsafe fn new_round_path(rc: RECT, radius: i32) -> *mut GpPath {
    new_round_path_f(
        rc.left as f32,
        rc.top as f32,
        (rc.right - rc.left).max(0) as f32,
        (rc.bottom - rc.top).max(0) as f32,
        radius as f32,
    )
}

/// 同上，坐标可以是小数（描边时要向内缩半个线宽）。
unsafe fn new_round_path_f(x: f32, y: f32, w: f32, h: f32, radius: f32) -> *mut GpPath {
    let mut path: *mut GpPath = null_mut();
    if GdipCreatePath(FillModeAlternate, &mut path) != 0 {
        return null_mut();
    }
    let r = radius.max(0.0).min(w / 2.0).min(h / 2.0);
    let d = r * 2.0;
    GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
    GdipAddPathLine(path, x + r, y, x + w - r, y);
    GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
    GdipAddPathLine(path, x + w, y + r, x + w, y + h - r);
    GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
    GdipAddPathLine(path, x + w - r, y + h, x + r, y + h);
    GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
    GdipAddPathLine(path, x, y + h - r, x, y + r);
    GdipClosePathFigure(path);
    path
}

unsafe fn new_brush(color: u32) -> *mut GpSolidFill {
    let mut brush: *mut GpSolidFill = null_mut();
    if GdipCreateSolidFill(color, &mut brush) != 0 {
        return null_mut();
    }
    brush
}

/// 圆头折线画笔（图标、箭头都用它，线条两端是圆的）。
unsafe fn new_round_pen(color: u32, width: f32) -> *mut GpPen {
    let mut pen: *mut GpPen = null_mut();
    if GdipCreatePen1(color, width, UnitPixel, &mut pen) != 0 {
        return null_mut();
    }
    GdipSetPenStartCap(pen, LineCapRound);
    GdipSetPenEndCap(pen, LineCapRound);
    GdipSetPenLineJoin(pen, LineJoinRound);
    pen
}

unsafe fn inset(rect: RECT, by: i32) -> RECT {
    RECT {
        left: rect.left + by,
        top: rect.top + by,
        right: rect.right - by,
        bottom: rect.bottom - by,
    }
}

unsafe fn inflate(rect: RECT, by: i32) -> RECT {
    inset(rect, -by)
}

/// GDI 退路：不透明地画出圆角矩形。
unsafe fn gdi_round_fill(
    hdc: HDC,
    rc: RECT,
    radius: i32,
    fill_color: Option<COLORREF>,
    border_color: Option<COLORREF>,
    border_width: i32,
) {
    let brush = match fill_color {
        Some(c) => CreateSolidBrush(c),
        None => GetStockObject(NULL_BRUSH),
    };
    let pen = match border_color {
        Some(c) => CreatePen(PS_SOLID, border_width.max(1), c),
        None => GetStockObject(NULL_PEN),
    };
    let old_brush = SelectObject(hdc, brush);
    let old_pen = SelectObject(hdc, pen);
    RoundRect(
        hdc,
        rc.left,
        rc.top,
        rc.right,
        rc.bottom,
        radius * 2,
        radius * 2,
    );
    SelectObject(hdc, old_brush);
    SelectObject(hdc, old_pen);
    if fill_color.is_some() {
        DeleteObject(brush);
    }
    if border_color.is_some() {
        DeleteObject(pen);
    }
}

/// 抗锯齿圆角矩形。`fill` / `border` 是 ARGB 颜色，可以半透明；描边画在形状内侧。
pub unsafe fn round_fill(
    hdc: HDC,
    rc: RECT,
    radius: i32,
    fill: Option<u32>,
    border: Option<u32>,
    border_width: i32,
) {
    if fill.is_none() && border.is_none() {
        return;
    }
    let graphics = new_graphics(hdc);
    if graphics.is_null() {
        gdi_round_fill(
            hdc,
            rc,
            radius,
            fill.map(crate::theme::cref_of),
            border.map(crate::theme::cref_of),
            border_width,
        );
        return;
    }
    let path = new_round_path(rc, radius);
    if !path.is_null() {
        if let Some(color) = fill {
            let brush = new_brush(color);
            if !brush.is_null() {
                GdipFillPath(graphics, brush as *mut GpBrush, path);
                GdipDeleteBrush(brush as *mut GpBrush);
            }
        }
        if let Some(color) = border {
            let width = border_width.max(1) as f32;
            let mut pen: *mut GpPen = null_mut();
            if GdipCreatePen1(color, width, UnitPixel, &mut pen) == 0 && !pen.is_null() {
                // 不用 GDI+ 的“内嵌描边”：它画带圆弧的路径时会出现锯齿和断续。
                // 改成把路径向内缩半个线宽，再用居中的笔画，效果一样且边缘平滑。
                let half = width / 2.0;
                let inner = new_round_path_f(
                    rc.left as f32 + half,
                    rc.top as f32 + half,
                    (rc.right - rc.left).max(0) as f32 - width,
                    (rc.bottom - rc.top).max(0) as f32 - width,
                    radius as f32 - half,
                );
                if !inner.is_null() {
                    GdipDrawPath(graphics, pen, inner);
                    GdipDeletePath(inner);
                }
                GdipDeletePen(pen);
            }
        }
        GdipDeletePath(path);
    }
    GdipDeleteGraphics(graphics);
}

/// 柔和投影：沿形状轮廓向外叠三圈逐渐变淡的半透明黑，内半圈落在形状里，形成玻璃的厚度感。
///
/// `strength` 为 0–1，动画淡入淡出时用它整体调节浓淡。
pub unsafe fn soft_shadow(hdc: HDC, rc: RECT, radius: i32, strength: f32) {
    if strength <= 0.001 {
        return;
    }
    let graphics = new_graphics(hdc);
    if graphics.is_null() {
        return;
    }
    // （线宽，不透明度）：由内到外越来越淡。
    for (width, alpha) in [
        (2.0, 5.0),
        (4.0, 4.0),
        (6.0, 3.0),
        (8.0, 2.0),
        (10.0, 1.0),
        (12.0, 1.0),
    ] {
        let color = crate::theme::argb((0, 0, 0), (alpha * strength).round() as u8);
        let grow = (width / 2.0) as i32;
        let mut bounds = inflate(rc, grow);
        bounds.top += 2;
        bounds.bottom += 2;
        let path = new_round_path(bounds, radius + grow);
        if path.is_null() {
            continue;
        }
        let pen = new_round_pen(color, width);
        if !pen.is_null() {
            GdipDrawPath(graphics, pen, path);
            GdipDeletePen(pen);
        }
        GdipDeletePath(path);
    }
    GdipDeleteGraphics(graphics);
}

/// 列表在固定工具栏和输入区的边缘轻微淡出，不改变内容本身的背景。
pub unsafe fn scroll_edge(dc: HDC, y: i32, w: i32, h: i32, top: bool) {
    use crate::theme::{argb, BG};
    use windows_sys::Win32::Graphics::GdiPlus::{
        GdipCreateLineBrushFromRectI, GdipFillRectangleI, LinearGradientModeVertical, Rect,
        WrapModeTileFlipXY,
    };
    let graphics = new_graphics(dc);
    if graphics.is_null() {
        return;
    }
    let rect = Rect {
        X: 0,
        Y: y,
        Width: w,
        Height: h,
    };
    let mut brush = null_mut();
    let (a, b) = if top { (255, 0) } else { (0, 255) };
    if GdipCreateLineBrushFromRectI(
        &rect,
        argb(BG, a),
        argb(BG, b),
        LinearGradientModeVertical,
        WrapModeTileFlipXY,
        &mut brush,
    ) == 0
    {
        GdipFillRectangleI(graphics, brush.cast(), 0, y, w, h);
        GdipDeleteBrush(brush.cast());
    }
    GdipDeleteGraphics(graphics);
}

/// 画一条圆头折线（图标、箭头、删除线）。坐标可以是小数，交给 GDI+ 抗锯齿。
pub unsafe fn stroke(hdc: HDC, points: &[(f32, f32)], width: f32, color: u32) {
    if points.len() < 2 {
        return;
    }
    let pts: Vec<PointF> = points.iter().map(|&(x, y)| PointF { X: x, Y: y }).collect();
    let graphics = new_graphics(hdc);
    if graphics.is_null() {
        let pen = CreatePen(
            PS_SOLID,
            width.round().max(1.0) as i32,
            crate::theme::cref_of(color),
        );
        let old = SelectObject(hdc, pen);
        MoveToEx(
            hdc,
            pts[0].X.round() as i32,
            pts[0].Y.round() as i32,
            null_mut(),
        );
        for p in &pts[1..] {
            LineTo(hdc, p.X.round() as i32, p.Y.round() as i32);
        }
        SelectObject(hdc, old);
        DeleteObject(pen);
        return;
    }
    let pen = new_round_pen(color, width);
    if !pen.is_null() {
        GdipDrawLines(graphics, pen, pts.as_ptr(), pts.len() as i32);
        GdipDeletePen(pen);
    }
    GdipDeleteGraphics(graphics);
}

/// 把内存位图存成 32 位 BMP，只在调试构建里用来导出界面截图。
#[cfg(debug_assertions)]
pub unsafe fn save_bmp(
    hdc: HDC,
    bmp: windows_sys::Win32::Graphics::Gdi::HBITMAP,
    w: i32,
    h: i32,
    path: &std::path::Path,
) -> std::io::Result<()> {
    use std::fs;
    use windows_sys::Win32::Graphics::Gdi::{
        GetDIBits, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS,
    };

    let mut info = BITMAPINFO::default();
    info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    info.bmiHeader.biWidth = w;
    info.bmiHeader.biHeight = -h; // 负数：从上往下存放
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    info.bmiHeader.biCompression = 0;
    let mut pixels = vec![0u8; (w as usize) * (h as usize) * 4];
    GetDIBits(
        hdc,
        bmp,
        0,
        h as u32,
        pixels.as_mut_ptr() as *mut core::ffi::c_void,
        &mut info,
        DIB_RGB_COLORS,
    );

    let mut file = Vec::with_capacity(54 + pixels.len());
    file.extend_from_slice(b"BM");
    file.extend_from_slice(&(54 + pixels.len() as u32).to_le_bytes());
    file.extend_from_slice(&0u32.to_le_bytes());
    file.extend_from_slice(&54u32.to_le_bytes());
    file.extend_from_slice(&40u32.to_le_bytes());
    file.extend_from_slice(&w.to_le_bytes());
    file.extend_from_slice(&(-h).to_le_bytes());
    file.extend_from_slice(&1u16.to_le_bytes());
    file.extend_from_slice(&32u16.to_le_bytes());
    file.extend_from_slice(&0u32.to_le_bytes());
    file.extend_from_slice(&(pixels.len() as u32).to_le_bytes());
    file.extend_from_slice(&0u32.to_le_bytes());
    file.extend_from_slice(&0u32.to_le_bytes());
    file.extend_from_slice(&0u32.to_le_bytes());
    file.extend_from_slice(&0u32.to_le_bytes());
    file.extend_from_slice(&pixels);
    fs::write(path, file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::argb;

    /// 测试进程里也要先启动 GDI+。
    fn ensure_gdiplus() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            use windows_sys::Win32::Graphics::GdiPlus::{GdiplusStartup, GdiplusStartupInput};
            let input = GdiplusStartupInput {
                GdiplusVersion: 1,
                DebugEventCallback: 0,
                SuppressBackgroundThread: 0,
                SuppressExternalCodecs: 0,
            };
            let mut token = 0usize;
            if unsafe { GdiplusStartup(&mut token, &input, null_mut()) } == 0 {
                set_gdiplus_token(token);
            }
        });
    }

    /// 一块 32 位的内存画布，不需要窗口。
    fn canvas(
        w: i32,
        h: i32,
    ) -> (
        HDC,
        windows_sys::Win32::Graphics::Gdi::HBITMAP,
        windows_sys::Win32::Graphics::Gdi::HGDIOBJ,
    ) {
        use windows_sys::Win32::Graphics::Gdi::{
            CreateCompatibleDC, CreateDIBSection, SelectObject, BITMAPINFO, BITMAPINFOHEADER,
            DIB_RGB_COLORS,
        };
        let mut info = BITMAPINFO::default();
        info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = w;
        info.bmiHeader.biHeight = -h;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        info.bmiHeader.biCompression = 0;
        let mut bits: *mut core::ffi::c_void = null_mut();
        // SAFETY: 只创建内存画布，参数都是有效的。
        let (bmp, dc, old) = unsafe {
            let bmp = CreateDIBSection(null_mut(), &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            let dc = CreateCompatibleDC(null_mut());
            let old = SelectObject(dc, bmp);
            (bmp, dc, old)
        };
        (dc, bmp, old)
    }

    unsafe fn release(
        (dc, bmp, old): (
            HDC,
            windows_sys::Win32::Graphics::Gdi::HBITMAP,
            windows_sys::Win32::Graphics::Gdi::HGDIOBJ,
        ),
    ) {
        SelectObject(dc, old);
        DeleteObject(bmp);
        windows_sys::Win32::Graphics::Gdi::DeleteDC(dc);
    }

    unsafe fn pixel(hdc: HDC, x: i32, y: i32) -> (u8, u8, u8) {
        let c = windows_sys::Win32::Graphics::Gdi::GetPixel(hdc, x, y);
        (
            (c & 0xff) as u8,
            ((c >> 8) & 0xff) as u8,
            ((c >> 16) & 0xff) as u8,
        )
    }

    /// 半透明填充必须真的叠在已有内容上（玻璃效果的前提）。
    #[test]
    fn translucent_fill_blends_with_what_is_underneath() {
        ensure_gdiplus();
        use crate::theme::{argb as make, cref};
        let canvas = canvas(40, 40);
        // SAFETY: 画布和坐标都在有效范围内。
        unsafe {
            let dc = canvas.0;
            fill(dc, 0, 0, 40, 40, cref((255, 255, 255)));
            round_fill(
                dc,
                RECT {
                    left: 10,
                    top: 10,
                    right: 30,
                    bottom: 30,
                },
                4,
                Some(make((0, 0, 0), 128)),
                None,
                0,
            );
            let (r, g, b) = pixel(dc, 20, 20);
            assert!(
                (120..=135).contains(&r) && (120..=135).contains(&g) && (120..=135).contains(&b),
                "半透明黑叠在白色上应接近中灰，实际 ({r},{g},{b})"
            );
            let (r, _, _) = pixel(dc, 2, 2);
            assert_eq!(r, 255, "形状外面不应被改动");
            release(canvas);
        }
    }

    #[test]
    fn stroke_draws_where_the_line_is() {
        ensure_gdiplus();
        let canvas = canvas(40, 40);
        // SAFETY: 画布和坐标都在有效范围内。
        unsafe {
            let dc = canvas.0;
            fill(dc, 0, 0, 40, 40, crate::theme::cref((255, 255, 255)));
            stroke(dc, &[(5.0, 20.0), (35.0, 20.0)], 2.0, argb((0, 0, 0), 255));
            assert_eq!(pixel(dc, 20, 20).0, 0);
            assert_eq!(pixel(dc, 20, 5).0, 255);
            release(canvas);
        }
    }

    #[test]
    fn embedded_font_is_selected_for_all_weights() {
        use windows_sys::Win32::Graphics::Gdi::GetTextFaceW;
        assert!(load_embedded_font());
        let canvas = canvas(64, 64);
        unsafe {
            for weight in [400, 500, 700] {
                let font = make_font(16, weight, 96, font_face());
                let old = SelectObject(canvas.0, font);
                let mut buf = [0u16; 64];
                let count = GetTextFaceW(canvas.0, 64, buf.as_mut_ptr());
                let actual = String::from_utf16_lossy(&buf[..count.max(0) as usize]);
                assert!(actual.contains("OPPO Sans"), "weight {weight}: {actual:?}");
                SelectObject(canvas.0, old);
                DeleteObject(font);
            }
            release(canvas);
        }
    }

    #[test]
    fn shadow_darkens_outside_but_not_the_shape() {
        ensure_gdiplus();
        let canvas = canvas(80, 80);
        // SAFETY: 画布和坐标都在有效范围内。
        unsafe {
            let dc = canvas.0;
            fill(dc, 0, 0, 80, 80, crate::theme::cref((255, 255, 255)));
            soft_shadow(
                dc,
                RECT {
                    left: 20,
                    top: 20,
                    right: 60,
                    bottom: 60,
                },
                10,
                1.0,
            );
            assert!(pixel(dc, 40, 17).0 < 255, "紧贴形状外侧应有阴影");
            assert_eq!(pixel(dc, 40, 5).0, 255, "离形状较远处不应有阴影");
            release(canvas);
        }
    }
}
