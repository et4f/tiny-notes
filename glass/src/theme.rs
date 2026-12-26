//! 语义色与系统外观。阅读层在玻璃上增加一层稳定的衬底。
use windows_sys::Win32::Foundation::COLORREF;
use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows_sys::Win32::UI::Accessibility::HIGHCONTRASTW;
use windows_sys::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETHIGHCONTRAST};

pub type Rgb = (u8, u8, u8);
pub const WHITE: Rgb = (255, 255, 255);
pub const ACCENT: Rgb = (0, 107, 231);
pub const DELETE: Rgb = (210, 43, 55);
pub const BG: Rgb = (27, 29, 36);
pub const GLASS: Rgb = (44, 46, 53);
pub const GLASS_LEVEL_DEFAULT: u8 = 50;

// 前四个字段仍供旧版读取。精确值另存，避免把 1% 到 4% 当作旧档位。
fn read_level(legacy: Option<&str>, exact: Option<&str>) -> u8 {
    let parse = |text: &str| text.trim().parse::<u8>().ok();
    exact
        .and_then(parse)
        .map(|x| x.min(100))
        .or_else(|| legacy.and_then(parse).map(|x| x.min(4) * 25))
        .unwrap_or(GLASS_LEVEL_DEFAULT)
}

fn tint_delta(level: u8, range: i32) -> i32 {
    // 对称取整，保证 0 / 25 / 50 / 75 / 100 与原来完全一致。
    let delta = 50 - i32::from(level.min(100));
    (delta * range + 25 * delta.signum()) / 50
}

pub fn frost_blur(base: f32, level: u8) -> f32 {
    let level = level.min(100) as f32;
    if level <= 25. {
        (base - 4.).max(0.) * level / 25.
    } else if level <= 50. {
        base - (50. - level) * 4. / 25.
    } else {
        base + (level - 50.) * 16. / 50.
    }
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Rgb,
    pub card: Rgb,
    pub text: Rgb,
    pub sub: Rgb,
    pub accent: Rgb,
    pub ink: Rgb,
    pub light: bool,
}

impl Palette {
    // 先限制底色的遮盖量，再对极亮或极暗的桌面局部补偿，保留背景的色相变化。
    /// 透明度越高，衬底越薄，桌面颜色透出越多；两端仍做可读性补偿。
    pub fn glass_color_level(self, mode: GlassMode, backdrop: Rgb, transparency: u8) -> Rgb {
        let tint = match mode {
            GlassMode::Clear => {
                if self.light {
                    100
                } else {
                    116
                }
            }
            GlassMode::System => {
                if self.light {
                    138
                } else {
                    151
                }
            }
            GlassMode::Tinted => 236,
            GlassMode::Solid => return self.bg,
        };
        let tint = (tint + tint_delta(transparency, 40)).clamp(0, 255) as u8;
        let (r, g, b) = over(self.bg, tint, backdrop);
        let luma = (54 * r as i32 + 183 * g as i32 + 19 * b as i32) >> 8;
        let delta = if self.light {
            (144 - luma).max(0)
        } else {
            (81 - luma).min(0)
        };
        let offset = |v: u8| (v as i32 + delta).clamp(0, 255) as u8;
        (offset(r), offset(g), offset(b))
    }

    pub fn card_opacity_level(self, mode: GlassMode, transparency: u8) -> u8 {
        let alpha = match (mode, self.light) {
            (GlassMode::Clear, true) => 122,
            (GlassMode::Clear, false) => 143,
            (GlassMode::System, true) => 172,
            (GlassMode::System, false) => 182,
            _ => 250,
        };
        if mode == GlassMode::Solid {
            alpha
        } else {
            (alpha as i32 + tint_delta(transparency, 36)).clamp(0, 255) as u8
        }
    }
}

pub const DARK: Palette = Palette {
    bg: BG,
    card: GLASS,
    text: (251, 251, 255),
    sub: (199, 201, 211),
    accent: (113, 188, 255),
    ink: WHITE,
    light: false,
};
pub const LIGHT: Palette = Palette {
    bg: (235, 239, 247),
    card: WHITE,
    text: (23, 26, 34),
    sub: (58, 64, 76),
    accent: (0, 88, 188),
    ink: (22, 31, 53),
    light: true,
};

#[derive(Default, Clone, Copy, PartialEq)]
pub enum Mode {
    #[default]
    System,
    Light,
    Dark,
}
impl Mode {
    pub fn next(self) -> Self {
        match self {
            Self::System => Self::Light,
            Self::Light => Self::Dark,
            Self::Dark => Self::System,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::System => "跟随系统",
            Self::Light => "浅色",
            Self::Dark => "深色",
        }
    }
}

fn setting(name: &str) -> Option<bool> {
    let key = crate::gfx::wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let name = crate::gfx::wide(name);
    let mut v = 0u32;
    let mut size = 4;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&mut v as *mut u32).cast(),
            &mut size,
        )
    };
    (status == 0).then_some(v != 0)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GlassMode {
    System,
    Clear,
    Tinted,
    Solid,
}
impl GlassMode {
    pub fn next(self) -> Self {
        match self {
            Self::System => Self::Clear,
            Self::Clear => Self::Tinted,
            Self::Tinted => Self::Solid,
            Self::Solid => Self::System,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::System => "跟随系统",
            Self::Clear => "通透",
            Self::Tinted => "加深",
            Self::Solid => "纯色",
        }
    }
}

#[derive(Clone, Copy)]
pub struct Appearance {
    pub mode: Mode,
    pub glass: GlassMode,
    pub transparency: u8,
    pub frost: u8,
    pub high_contrast: bool,
    pub palette: Palette,
    pub opaque: bool,
}

impl Appearance {
    pub fn load(path: &std::path::Path) -> Self {
        let cfg = std::fs::read_to_string(path).unwrap_or_default();
        let mut parts = cfg.split(',');
        let mode = match parts.next() {
            Some("浅色") => Mode::Light,
            Some("深色") => Mode::Dark,
            _ => Mode::System,
        };
        let glass = match parts.next() {
            Some("通透") => GlassMode::Clear,
            Some("加深") => GlassMode::Tinted,
            Some("纯色") => GlassMode::Solid,
            None if cfg.is_empty() => GlassMode::Clear,
            _ => GlassMode::System,
        };
        let legacy_transparency = parts.next();
        let legacy_frost = parts.next();
        let transparency = read_level(legacy_transparency, parts.next());
        let frost = read_level(legacy_frost, parts.next());
        let mut appearance = Self::query(mode, glass);
        appearance.transparency = transparency;
        appearance.frost = frost;
        appearance
    }
    pub fn config(self) -> String {
        let legacy = |level: u8| (level.min(100) + 12) / 25;
        format!(
            "{},{},{},{},{},{}",
            self.mode.name(),
            self.glass.name(),
            legacy(self.transparency),
            legacy(self.frost),
            self.transparency,
            self.frost
        )
    }

    pub fn query(mode: Mode, glass: GlassMode) -> Self {
        let light = match mode {
            Mode::Light => true,
            Mode::Dark => false,
            Mode::System => setting("AppsUseLightTheme").unwrap_or(true),
        };
        let mut hc = HIGHCONTRASTW {
            cbSize: std::mem::size_of::<HIGHCONTRASTW>() as u32,
            ..Default::default()
        };
        let high = unsafe {
            SystemParametersInfoW(
                SPI_GETHIGHCONTRAST,
                hc.cbSize,
                (&mut hc as *mut HIGHCONTRASTW).cast(),
                0,
            ) != 0
                && hc.dwFlags & 1 != 0
        };
        let mut palette = if light { LIGHT } else { DARK };
        if high {
            use windows_sys::Win32::Graphics::Gdi::{
                GetSysColor, COLOR_HOTLIGHT, COLOR_WINDOW, COLOR_WINDOWTEXT,
            };
            let color = |i| {
                let [r, g, b, _] = unsafe { GetSysColor(i) }.to_le_bytes();
                (r, g, b)
            };
            let bg = color(COLOR_WINDOW);
            let text = color(COLOR_WINDOWTEXT);
            palette = Palette {
                bg,
                card: bg,
                text,
                sub: text,
                ink: text,
                accent: color(COLOR_HOTLIGHT),
                light: bg.1 > 128,
            };
        }
        Self {
            mode,
            glass,
            transparency: GLASS_LEVEL_DEFAULT,
            frost: GLASS_LEVEL_DEFAULT,
            high_contrast: high,
            palette,
            opaque: high
                || glass == GlassMode::Solid
                || (glass == GlassMode::System && !setting("EnableTransparency").unwrap_or(true)),
        }
    }
}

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

    #[test]
    fn text_meets_wcag_aa() {
        for p in [LIGHT, DARK] {
            for bg in [p.bg, p.card, over(p.ink, 14, p.card)] {
                for fg in [p.text, p.sub] {
                    assert!(contrast(fg, bg) >= 4.5, "{fg:?} on {bg:?}");
                }
            }
        }
    }

    #[test]
    fn transparent_header_is_readable_on_black_and_white() {
        for p in [LIGHT, DARK] {
            for wallpaper in [(0, 0, 0), WHITE] {
                for mode in [GlassMode::System, GlassMode::Clear, GlassMode::Tinted] {
                    let bg = p.glass_color_level(mode, wallpaper, GLASS_LEVEL_DEFAULT);
                    for fg in [p.text, p.ink] {
                        assert!(contrast(fg, bg) >= 4.5, "{fg:?} on {bg:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn glass_preserves_text_contrast_over_colorful_wallpapers() {
        for pal in [LIGHT, DARK] {
            for mode in [GlassMode::Clear, GlassMode::System, GlassMode::Tinted] {
                for r in (0..256).step_by(15) {
                    for g in (0..256).step_by(15) {
                        for b in (0..256).step_by(15) {
                            let bg = pal.glass_color_level(
                                mode,
                                (r as u8, g as u8, b as u8),
                                GLASS_LEVEL_DEFAULT,
                            );
                            let card = over(
                                pal.card,
                                pal.card_opacity_level(mode, GLASS_LEVEL_DEFAULT),
                                bg,
                            );
                            assert!(contrast(pal.ink, bg) >= 4.5, "header {bg:?}");
                            assert!(contrast(pal.sub, card) >= 4.5, "card {card:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn every_transparency_level_preserves_contrast() {
        for pal in [LIGHT, DARK] {
            for mode in [GlassMode::Clear, GlassMode::System, GlassMode::Tinted] {
                for level in 0..=100u8 {
                    for r in (0..=255u8).step_by(15) {
                        for g in (0..=255u8).step_by(15) {
                            for b in (0..=255u8).step_by(15) {
                                let bg = pal.glass_color_level(mode, (r, g, b), level);
                                let card = over(pal.card, pal.card_opacity_level(mode, level), bg);
                                assert!(
                                    contrast(pal.ink, bg) >= 4.5,
                                    "header {mode:?} level {level}: {bg:?}"
                                );
                                assert!(
                                    contrast(pal.sub, card) >= 4.5,
                                    "card {mode:?} level {level}: {card:?}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn slider_preserves_legacy_samples_and_interpolates() {
        for (i, value) in [0, 25, 50, 75, 100].into_iter().enumerate() {
            assert_eq!(tint_delta(value, 40), [40, 20, 0, -20, -40][i]);
            assert_eq!(tint_delta(value, 36), [36, 18, 0, -18, -36][i]);
            assert_eq!(frost_blur(8., value), [0., 4., 8., 16., 24.][i]);
            assert_eq!(frost_blur(11., value), [0., 7., 11., 19., 27.][i]);
        }
        for base in [8., 11.] {
            for v in 1..=100 {
                assert!(frost_blur(base, v) > frost_blur(base, v - 1));
            }
        }
    }

    #[test]
    fn reads_old_levels_and_exact_percentages() {
        assert_eq!(read_level(None, None), 50);
        for n in 0..=4 {
            assert_eq!(read_level(Some(&n.to_string()), None), 25 * n);
            assert_eq!(read_level(Some("0"), Some(&n.to_string())), n);
        }
        assert_eq!(read_level(Some("1"), Some("bad")), 25);
        assert_eq!(read_level(Some("2"), Some("119")), 100);
    }

    #[test]
    fn appearance_cycle_returns_to_system() {
        assert!(Mode::System.next().next().next() == Mode::System);
    }

    #[test]
    fn graphics_meet_wcag_non_text() {
        for p in [LIGHT, DARK] {
            assert!(contrast(p.accent, p.bg) >= 3.0);
        }
        assert!(contrast(WHITE, ACCENT) >= 3.0 && contrast(WHITE, DELETE) >= 3.0);
    }

    #[test]
    fn over_hits_both_ends() {
        assert_eq!(over(DELETE, 0, BG), BG);
        assert_eq!(over(DELETE, 255, BG), DELETE);
        assert_eq!(over(WHITE, 255, BG), WHITE);
    }

    #[test]
    fn over_matches_halfway_value() {
        let c = over(WHITE, 128, (0, 0, 0));
        assert!((127..=129).contains(&c.0) && c.0 == c.1 && c.1 == c.2);
    }

    #[test]
    fn fade_ends_at_foreground_and_background() {
        assert_eq!(fade(DARK.text, BG, 0.0), cref(BG));
        assert_eq!(fade(DARK.text, BG, 1.0), cref(DARK.text));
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
