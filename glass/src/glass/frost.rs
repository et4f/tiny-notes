//! 拉伸时只取一次已经合成的窗口内容，按需放大成轻量快照；不重新排版列表。
//! 快照先降采样再做几遍模糊，拖动时只看到柔和的玻璃色块，文字不会跟着窗口被拉糊。
use super::{mask_corners, surface_upload_region, Surface};
use crate::{app::App, theme::Rgb};
use std::cell::RefCell;
use windows_sys::Win32::Graphics::Gdi::GdiFlush;

thread_local! {
    static PREVIEW: RefCell<Option<Preview>> = const {RefCell::new(None)};
}

struct Preview {
    width: usize,
    height: usize,
    pixels: Vec<u32>,
    rows: Vec<u32>,
    output: Option<Surface>,
}

// BGRA 的偶数、奇数字节分别在两个 16 位通道中插值。
#[inline]
fn mix(a: u32, b: u32, t: u32) -> u32 {
    let pair = |x: u32, y: u32| -> u32 {
        (((x & 0xff00ff) * (256 - t) + (y & 0xff00ff) * t) >> 8) & 0xff00ff
    };
    pair(a, b) | (pair(a >> 8, b >> 8) << 8)
}

impl Preview {
    /// 一次可分离盒式模糊（水平或垂直），边缘使用夹取处理。
    fn box_pass(src: &[u32], dst: &mut [u32], w: usize, h: usize, r: usize, horizontal: bool) {
        let r = r.min(if horizontal { w } else { h }).saturating_sub(1);
        if r == 0 {
            dst.copy_from_slice(src);
            return;
        }
        let (lines, len) = if horizontal { (h, w) } else { (w, h) };
        let window = (2 * r + 1) as u32;
        let at = |line: usize, pos: usize| -> u32 {
            if horizontal {
                src[line * w + pos]
            } else {
                src[pos * w + line]
            }
        };
        for line in 0..lines {
            let mut sum = [0u32; 4];
            for k in 0..=2 * r {
                let p = at(line, k.saturating_sub(r).min(len - 1));
                for (c, total) in sum.iter_mut().enumerate() {
                    *total += (p >> (c * 8)) & 0xff;
                }
            }
            for pos in 0..len {
                let value = (sum[0] / window)
                    | ((sum[1] / window) << 8)
                    | ((sum[2] / window) << 16)
                    | ((sum[3] / window) << 24);
                if horizontal {
                    dst[line * w + pos] = value;
                } else {
                    dst[pos * w + line] = value;
                }
                let leaving = at(line, pos.saturating_sub(r).min(len - 1));
                let entering = at(line, (pos + r + 1).min(len - 1));
                for (c, total) in sum.iter_mut().enumerate() {
                    *total = total
                        .saturating_sub((leaving >> (c * 8)) & 0xff)
                        .saturating_add((entering >> (c * 8)) & 0xff);
                }
            }
        }
    }

    unsafe fn snapshot(src: &mut Surface, step: usize, bg: Rgb) -> Self {
        GdiFlush();
        let (w, h) = (src.width as usize, src.height as usize);
        let width = w.div_ceil(step);
        let height = h.div_ceil(step);
        let mut pixels = Vec::with_capacity(width * height);
        let data = src.pixels_mut().as_chunks_mut::<4>().0;
        // 对每块取平均，同时将透明圆角还原到底色，避免拉宽时四角出现黑边。
        for y in (0..h).step_by(step) {
            for x in (0..w).step_by(step) {
                let (right, bottom) = ((x + step).min(w), (y + step).min(h));
                let mut sum = [0u32; 4];
                for j in y..bottom {
                    for p in &data[j * w + x..j * w + right] {
                        for k in 0..4 {
                            sum[k] += p[k] as u32;
                        }
                    }
                }
                let n = ((right - x) * (bottom - y)) as u32;
                let avg = |i: usize, c: u8| {
                    ((sum[i] + (255 * n - sum[3]) * c as u32 / 255) / n).min(255) as u8
                };
                pixels.push(u32::from_le_bytes([
                    avg(0, bg.2),
                    avg(1, bg.1),
                    avg(2, bg.0),
                    255,
                ]));
            }
        }
        let mut image = Self {
            width,
            height,
            pixels,
            rows: Vec::new(),
            output: None,
        };
        let mut scratch = vec![0u32; width * height];
        for _ in 0..2 {
            Self::box_pass(&image.pixels, &mut scratch, width, height, 3, true);
            Self::box_pass(&scratch, &mut image.pixels, width, height, 3, false);
        }
        image
    }

    unsafe fn render(&mut self, w: i32, h: i32, radius: i32) -> Option<&Surface> {
        if w < 1 || h < 1 {
            return None;
        }
        // 按块扩容，拖动时复用画布。提交的尺寸始终为窗口实际大小。
        if self
            .output
            .as_ref()
            .is_none_or(|s| s.width < w || s.height < h)
        {
            let align = |v: i32| ((v + 127) / 128) * 128;
            self.output = Some(Surface::new(align(w), align(h))?);
        }
        let out = self.output.as_mut()?;
        let (w, h, stride) = (w as usize, h as usize, out.width as usize);
        self.rows.resize(w * self.height, 0);
        let x_step = ((self.width - 1) << 16) / w.saturating_sub(1).max(1);
        for (src, dst) in self
            .pixels
            .chunks_exact(self.width)
            .zip(self.rows.chunks_exact_mut(w))
        {
            for (x, d) in dst.iter_mut().enumerate() {
                let pos = x * x_step;
                let i = pos >> 16;
                *d = mix(
                    src[i],
                    src[(i + 1).min(self.width - 1)],
                    ((pos >> 8) & 255) as u32,
                );
            }
        }
        let px = out.pixels_mut().as_chunks_mut::<4>().0;
        for (y, row) in px.chunks_exact_mut(stride).take(h).enumerate() {
            let pos = y * (self.height - 1) * 256 / h.saturating_sub(1).max(1);
            let a = (pos >> 8) * w;
            let b = ((pos >> 8) + 1).min(self.height - 1) * w;
            let t = (pos & 255) as u32;
            for ((dst, &x), &z) in row[..w]
                .iter_mut()
                .zip(&self.rows[a..a + w])
                .zip(&self.rows[b..b + w])
            {
                *dst = mix(x, z, t).to_le_bytes();
            }
        }
        mask_corners(out, radius, w, h);
        Some(out)
    }
}

pub(crate) unsafe fn begin(app: &App) {
    end();
    if app.appearance.high_contrast {
        return;
    }
    let capture = |src: &mut Surface| {
        (src.width == app.width && src.height == app.height)
            .then(|| Preview::snapshot(src, app.s(5).max(1) as usize, app.appearance.palette.bg))
    };
    let cached = if !app.appearance.opaque && !super::cooling_down() {
        super::PIPELINE.with(|slot| {
            slot.borrow_mut()
                .as_mut()
                .and_then(|p| capture(&mut p.output))
        })
    } else {
        None
    };
    let image = cached
        .or_else(|| super::FALLBACK.with(|slot| slot.borrow_mut().as_mut().and_then(capture)));
    PREVIEW.set(image);
}

pub(crate) fn end() {
    PREVIEW.set(None);
}
pub(crate) fn ready() -> bool {
    PREVIEW.with(|slot| slot.try_borrow().map_or(true, |p| p.is_some()))
}

pub(crate) unsafe fn present(app: &App, w: i32, h: i32) -> bool {
    PREVIEW.with_borrow_mut(|slot| {
        slot.as_mut()
            .and_then(|s| s.render(w, h, app.s(28)))
            .is_some_and(|output| surface_upload_region(app.hwnd, output, w, h))
    })
}

#[cfg(all(test, debug_assertions))]
pub(super) unsafe fn export(app: &App, surface: &mut Surface, path: &std::path::Path) {
    let mut preview =
        Preview::snapshot(surface, app.s(5).max(1) as usize, app.appearance.palette.bg);
    let out = preview.render(app.width, app.height, app.s(28)).unwrap();
    let mut data = Vec::new();
    for y in 0..app.height as usize {
        data.extend_from_slice(std::slice::from_raw_parts(
            out.bits.add(y * out.width as usize * 4),
            app.width as usize * 4,
        ));
    }
    std::fs::write(path, data).unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn snapshot_softens_detail_and_reuses_the_destination() {
        unsafe {
            let mut s = Surface::new(120, 80).unwrap();
            for (i, p) in s.pixels_mut().as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let t = if i % 2 == 0 { 255 } else { 0 };
                *p = [t, t, t, 255];
            }
            let mut image = Preview::snapshot(&mut s, 5, (255, 255, 255));
            let first = image.render(211, 165, 20).unwrap().bitmap;
            for (w, h) in [(183, 123), (197, 179), (120, 80)] {
                let out = image.render(w, h, 20).unwrap();
                assert_eq!(out.bitmap, first);
                let stride = out.width as usize;
                let px =
                    std::slice::from_raw_parts(out.bits.cast::<[u8; 4]>(), stride * h as usize);
                for i in [0, w - 1, (h - 1) * out.width, (h - 1) * out.width + w - 1] {
                    assert_eq!(px[i as usize], [0; 4]);
                }
                let center = px[(h / 2 * out.width + w / 2) as usize];
                assert!(
                    (120..=134).contains(&center[0]),
                    "softened center should be mid-gray, got {center:?}"
                );
                assert_eq!(center[3], 255);
            }
        }
    }

    #[test]
    fn resize_preview_at_double_scale() {
        unsafe {
            let mut src = Surface::new(760, 1052).unwrap();
            src.pixels_mut().fill(255);
            let start = std::time::Instant::now();
            let mut image = Preview::snapshot(&mut src, 10, (255, 255, 255));
            let init = start.elapsed();
            let count = if cfg!(debug_assertions) { 2 } else { 40 };
            let start = std::time::Instant::now();
            for i in 0..count {
                let s = image.render(760 + i * 3, 1052 + i * 2, 56).unwrap();
                assert!(s.width >= 760 + i * 3);
            }
            eprintln!(
                "snapshot {init:?}, mean render {:?}",
                start.elapsed() / count as u32
            );
        }
    }
}
