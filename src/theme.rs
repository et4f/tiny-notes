//! 配色：只有黑、白、灰，没有任何彩色。
//!
//! 两层结构：
//!
//! - **内容层**：中性浅灰底、近黑正文、灰色次要文字、发丝分隔线，全部不透明，保证可读。
//! - **控件层**：输入条、右键菜单、空状态按钮等“浮”在内容上，用接近不透明的白色着色，
//!   配一圈很淡的边缘和柔和投影。
//!
//! 半透明效果用 GDI+ 的 ARGB 颜色直接画，所以颜色以 `(r, g, b)` 加透明度表示；
//! 需要不透明近似值（文字、原生输入框背景）时用 [`over`] 预先混合。

use windows_sys::Win32::Foundation::COLORREF;

pub type Rgb = (u8, u8, u8);

// ── 内容层 ──────────────────────────────────────────────────────────────────
/// 窗口底色。
pub const BG: Rgb = (244, 244, 244);
/// 正文。
pub const LABEL: Rgb = (27, 27, 27);
/// 次要文字：时间、统计、已完成标题（悬停高亮上也够 4.5:1）。
pub const SECONDARY: Rgb = (87, 87, 87);
/// 行间发丝分隔线。
pub const SEPARATOR: Rgb = (229, 229, 229);

// ── 强调：单色界面里用近黑代替彩色，只用于图形 ────────────────────────────────
/// 加号、箭头、插入线等强调图形。
pub const ACCENT: Rgb = (20, 20, 20);
/// 输入条聚焦时的边框：深灰，不用纯黑，看起来不那么硬。
pub const FOCUS: Rgb = (55, 55, 55);
/// 删除按钮悬停时的叉。
pub const DELETE: Rgb = (20, 20, 20);

// ── 原色 ────────────────────────────────────────────────────────────────────
pub const WHITE: Rgb = (255, 255, 255);
pub const BLACK: Rgb = (0, 0, 0);
/// 图标、高亮用的近黑。
pub const INK: Rgb = (30, 30, 30);

// ── 控件层：预先混合好的不透明近似值 ──────────────────────────────────────────
/// 玻璃控件内部（输入框、菜单、空状态按钮）。
pub const GLASS: Rgb = over(WHITE, 235, BG);
/// 窗口和玻璃控件的边缘：比底色暗一圈。
pub const EDGE: Rgb = over(BLACK, 26, BG);
/// 已完成文字的删除线。
pub const STRIKE: Rgb = over(SECONDARY, 153, BG);
/// 没有悬停时删除叉的颜色。
pub const CLOSE_IDLE: Rgb = over(INK, 153, BG);

// ── 控件层：绘制时使用的透明度（0–255） ────────────────────────────────────────
/// 玻璃填充的不透明度。
pub const GLASS_ALPHA: u8 = 235;
/// 玻璃边缘的暗度。
pub const EDGE_ALPHA: u8 = 18;
/// 顶部高光线的亮度。
pub const SHINE_ALPHA: u8 = 200;
/// 菜单比输入条更实一些，文字更清楚。
pub const MENU_ALPHA: u8 = 250;
/// 行悬停高亮。
pub const HOVER_ALPHA: u8 = 18;
/// 删除按钮悬停时的浅灰底色。
pub const CLOSE_HOVER_ALPHA: u8 = 28;
/// 滚动条滑块。
pub const SCROLL_ALPHA: u8 = 150;
/// 输入条聚焦时外侧那圈很淡的深色光晕。
pub const FOCUS_HALO_ALPHA: u8 = 7;
pub const fn over(fg: Rgb, alpha: u8, bg: Rgb) -> Rgb {
    const fn mix(f: u8, a: u32, b: u8) -> u8 {
        ((f as u32 * a + b as u32 * (255 - a) + 127) / 255) as u8
    }
    let a = alpha as u32;
    (mix(fg.0, a, bg.0), mix(fg.1, a, bg.1), mix(fg.2, a, bg.2))
}

/// 透明度乘以 0–1 的系数（动画过程中让整个控件淡入淡出）。
pub fn scale(alpha: u8, factor: f32) -> u8 {
    (alpha as f32 * factor.clamp(0.0, 1.0)).round() as u8
}

/// 转成 GDI 的 `COLORREF`。
pub const fn cref(c: Rgb) -> COLORREF {
    (c.0 as u32) | ((c.1 as u32) << 8) | ((c.2 as u32) << 16)
}

/// 转成 GDI+ 的 ARGB 颜色。
pub const fn argb(c: Rgb, alpha: u8) -> u32 {
    ((alpha as u32) << 24) | ((c.0 as u32) << 16) | ((c.1 as u32) << 8) | c.2 as u32
}

/// 把 GDI+ 的 ARGB 颜色压成不透明的 `COLORREF`（GDI+ 不可用时的退路）。
pub const fn cref_of(color: u32) -> COLORREF {
    let r = (color >> 16) & 0xff;
    let g = (color >> 8) & 0xff;
    let b = color & 0xff;
    r << 16 | g << 8 | b
}

/// 文字不能用 GDI+ 画，只能把文字颜色向背景色混合来模拟淡入淡出。
pub fn fade(fg: Rgb, bg: Rgb, factor: f32) -> COLORREF {
    cref(over(fg, scale(255, factor), bg))
}

/// 相对亮度（WCAG）。只在测试里用来检查配色。
#[cfg(test)]
fn luminance(c: Rgb) -> f32 {
    let channel = |v: u8| {
        let s = v as f32 / 255.0;
        if s <= 0.03928 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(c.0) + 0.7152 * channel(c.1) + 0.0722 * channel(c.2)
}

/// 对比度比值，例如白底黑字为 21。
#[cfg(test)]
pub fn contrast(a: Rgb, b: Rgb) -> f32 {
    let la = luminance(a);
    let lb = luminance(b);
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 半透明高亮叠在底色上的实际颜色。
    const HOVER: Rgb = over(INK, HOVER_ALPHA, BG);
    const CLOSE_HOVER: Rgb = over(INK, CLOSE_HOVER_ALPHA, BG);
    const SCROLL: Rgb = over(INK, SCROLL_ALPHA, BG);

    /// 小字（时间、统计、菜单项）至少 4.5:1。
    #[test]
    fn text_meets_wcag_aa() {
        for (name, fg, bg) in [
            ("正文/底色", LABEL, BG),
            ("次要文字/底色", SECONDARY, BG),
            ("正文/悬停", LABEL, HOVER),
            ("次要文字/悬停", SECONDARY, HOVER),
            ("正文/玻璃", LABEL, GLASS),
            ("正文/删除悬停", LABEL, CLOSE_HOVER),
        ] {
            let ratio = contrast(fg, bg);
            assert!(ratio >= 4.5, "{name} 的对比度只有 {ratio:.2}");
        }
    }

    /// 每个通道都相等，才算真正的灰色。
    #[test]
    fn every_color_is_gray() {
        for (name, c) in [
            ("底色", BG),
            ("正文", LABEL),
            ("次要文字", SECONDARY),
            ("分隔线", SEPARATOR),
            ("强调", ACCENT),
            ("玻璃", GLASS),
            ("边缘", EDGE),
        ] {
            assert!(c.0 == c.1 && c.1 == c.2, "{name} 不是灰色: {c:?}");
        }
    }

    /// 图形（加号、删除叉、焦点环）至少 3:1。
    #[test]
    fn graphics_meet_wcag_non_text() {
        for (name, fg, bg) in [
            ("强调色/底色", ACCENT, BG),
            ("强调色/玻璃", ACCENT, GLASS),
            ("删除叉/底色", DELETE, BG),
            ("删除叉/悬停", DELETE, CLOSE_HOVER),
            ("删除叉/底色", CLOSE_IDLE, BG),
            ("滚动条/底色", SCROLL, BG),
        ] {
            let ratio = contrast(fg, bg);
            assert!(ratio >= 3.0, "{name} 的对比度只有 {ratio:.2}");
        }
    }

    #[test]
    fn over_hits_both_ends() {
        assert_eq!(over(DELETE, 0, BG), BG);
        assert_eq!(over(DELETE, 255, BG), DELETE);
        assert_eq!(over(WHITE, 255, BG), WHITE);
    }

    #[test]
    fn over_matches_halfway_value() {
        let c = over(WHITE, 128, BLACK);
        assert!((127..=129).contains(&c.0) && c.0 == c.1 && c.1 == c.2);
    }

    #[test]
    fn fade_ends_at_foreground_and_background() {
        assert_eq!(fade(LABEL, BG, 0.0), cref(BG));
        assert_eq!(fade(LABEL, BG, 1.0), cref(LABEL));
    }

    #[test]
    fn color_encodings() {
        assert_eq!(cref((1, 2, 3)), 0x03_02_01);
        assert_eq!(argb((1, 2, 3), 128), 0x80_01_02_03);
        assert_eq!(cref_of(argb((1, 2, 3), 128)), 0x01_02_03);
    }

    #[test]
    fn scale_stays_in_range() {
        assert_eq!(scale(200, -1.0), 0);
        assert_eq!(scale(200, 2.0), 200);
        assert_eq!(scale(200, 0.5), 100);
    }
}
