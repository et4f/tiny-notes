//! 只存在于调试构建：把界面导出成图片，用来在不截屏的情况下核对绘制效果。
//!
//! - `TINYNOTS_DUMP=<文件.bmp>`：画完第一帧后把后备缓冲区存成 BMP，然后直接退出。
//! - `TINYNOTS_SCENE=<状态>`：导出前摆出的界面状态，多个用 `+` 连接，例如
//!   `expanded+menu`。可用：`menu`、`input`、`input-idle`、`expanded`、`hover`、
//!   `hover-delete`、`scroll`、`empty`。
//!
//! 正式构建里这个模块整个不存在。

use std::path::PathBuf;
use std::sync::OnceLock;

use windows_sys::Win32::Graphics::Gdi::{HBITMAP, HDC};
use windows_sys::Win32::System::Threading::ExitProcess;

use crate::app::App;
use crate::gfx::save_bmp;

fn dump_path() -> Option<&'static PathBuf> {
    static PATH: OnceLock<Option<PathBuf>> = OnceLock::new();
    PATH.get_or_init(|| std::env::var_os("TINYNOTS_DUMP").map(PathBuf::from))
        .as_ref()
}

pub fn dump_requested() -> bool {
    dump_path().is_some()
}

/// 把界面摆到指定的状态，并把相关动画直接设为终点的进度。
pub unsafe fn apply_scene(app: &mut App, scene: &str) {
    for part in scene.split('+') {
        if let Some(value) = part.strip_prefix("transparency=") {
            if let Ok(level) = value.parse::<u8>() {
                app.appearance.transparency = level.min(4) * 25;
            }
            continue;
        }
        if let Some(value) = part.strip_prefix("frost=") {
            if let Ok(level) = value.parse::<u8>() {
                app.appearance.frost = level.min(4) * 25;
            }
            continue;
        }
        if let Some(value) = part.strip_prefix("weight=") {
            if let Ok(weight) = value.parse::<i32>() {
                app.set_font_weight(weight);
            }
            continue;
        }
        if let Some(value) = part.strip_prefix("size=") {
            if let Ok(size) = value.parse::<i32>() {
                app.set_font_size(size);
            }
            continue;
        }
        match part {
            "light" => {
                app.appearance.palette = crate::theme::LIGHT;
                app.appearance.mode = crate::theme::Mode::Light;
            }
            "clear" => app.appearance.glass = crate::theme::GlassMode::Clear,
            "tinted" => app.appearance.glass = crate::theme::GlassMode::Tinted,
            "collapsed" => {
                app.completed_expanded = false;
                app.anim_expand.snap(0.);
                app.anim_chevron.snap(0.);
            }

            "dark" => {
                app.appearance.palette = crate::theme::DARK;
                app.appearance.mode = crate::theme::Mode::Dark;
            }
            "narrow" => {
                app.width = app.min_width();
                app.height = app.min_height();
                app.set_font_size(crate::app::FONT_MAX);
                app.rebuild_heights();
            }
            "menu" => {
                let (x, y) = (app.width - app.s(200), app.s(80));
                app.open_menu(x, y);
                app.anim_menu.snap(1.0);
            }
            "input" => {
                app.composer.open = true;
                app.anim_input.snap(1.0);
                app.anim_focus.snap(1.0);
            }
            "input-idle" => {
                app.composer.has_draft = true;
            }
            "opening" => {
                app.composer.open = true;
                app.anim_input.snap(0.54);
            }
            "expanded" => {
                app.completed_expanded = true;
                app.anim_expand.snap(1.0);
                app.anim_chevron.snap(1.0);
            }
            "hover" | "hover-delete" | "hover-toggle" => {
                app.hover_row = Some(0);
                app.hover_fx_row = Some(0);
                app.hover_delete = part == "hover-delete";
                app.hover_toggle = part == "hover-toggle";
                app.anim_hover.snap(1.0);
            }
            "scroll" => {
                app.scroll = app.max_scroll();
                app.anim_scrollbar.snap(1.0);
            }
            "toast" => {
                if !app.tasks.is_empty() {
                    app.tasks.remove(0);
                    app.rebuild_heights();
                }
                app.anim_toast.snap(1.0);
            }
            "empty" => {
                app.tasks.clear();
                app.layout.clear();
            }
            _ => {}
        }
    }
}

/// 画出指定状态并存盘，然后结束进程（不经过窗口销毁流程，不会写入任何数据文件）。
pub unsafe fn dump(app: &mut App, mem: HDC, bmp: HBITMAP, w: i32, h: i32) {
    if mem.is_null() || bmp.is_null() {
        ExitProcess(1);
    }
    let scene = std::env::var("TINYNOTS_SCENE").unwrap_or_default();
    apply_scene(app, &scene);
    app.paint(mem);
    if let Some(path) = dump_path() {
        save_bmp(mem, bmp, w, h, path).expect("截图写入失败");
    }
    ExitProcess(0)
}

/// 可复现的光学测试图。窄亮带用于观察曲面折射，渐变用于检查色调和裁切。
#[cfg(test)]
pub(crate) fn studio(u: f32, v: f32) -> [u8; 4] {
    let a = v + u * 0.54 + 0.115 * (u * 5.2 + v * 1.7).sin() + 0.045 * (u * 3.8 - v * 5.4).cos();
    let stops = [
        (-0.1, [31., 35., 93.]),
        (0.18, [53., 83., 178.]),
        (0.285, [58., 158., 250.]),
        (0.31, [136., 223., 255.]),
        (0.323, [25., 83., 198.]),
        (0.48, [29., 49., 130.]),
        (0.59, [84., 98., 212.]),
        (0.635, [197., 190., 255.]),
        (0.655, [255., 225., 220.]),
        (0.76, [247., 120., 119.]),
        (0.78, [250., 164., 120.]),
        (0.806, [255., 227., 168.]),
        (0.815, [201., 75., 106.]),
        (0.97, [90., 52., 143.]),
        (1.049, [72., 34., 130.]),
        (1.056, [185., 160., 244.]),
        (1.1, [93., 119., 235.]),
        (1.33, [16., 127., 200.]),
        (1.44, [15., 196., 215.]),
        (1.67, [32., 78., 121.]),
    ];
    let i = stops
        .partition_point(|(t, _)| *t < a)
        .clamp(1, stops.len() - 1);
    let (x, l) = stops[i - 1];
    let (y, r) = stops[i];
    let w = ((a - x) / (y - x)).clamp(0., 1.);
    let gleam =
        (1. - ((a - 0.91) * 730.).cos()).powi(2) * 7. * (1. - ((a - 0.91) * 11.).abs()).max(0.);
    let channel = |k: usize| (l[k] + (r[k] - l[k]) * w + gleam) as u8;
    [channel(2), channel(1), channel(0), 255]
}

/// 设置了 `TINYNOTS_SHOT_DIR` 时，把各个界面状态画成 BMP 存进去。
///
/// 在测试进程里直接绘制，不需要启动窗口，所以可以在没法截屏的环境里核对绘制效果。
/// 样例数据放在 `TINYNOTS_SAMPLE_DIR\notes.txt`，不会碰到真实的便签。
#[cfg(test)]
pub(crate) mod tests {
    use super::apply_scene;
    use crate::app::App;
    use crate::gfx::{load_embedded_font, save_bmp, set_gdiplus_token};
    use crate::storage::Paths;
    use std::ptr::null_mut;
    use windows_sys::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, BITMAPINFO,
        BITMAPINFOHEADER, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
    };
    use windows_sys::Win32::Graphics::GdiPlus::{GdiplusStartup, GdiplusStartupInput};

    /// 一块 32 位的内存画布。
    fn canvas(w: i32, h: i32) -> (HDC, HBITMAP, HGDIOBJ) {
        let mut info = BITMAPINFO::default();
        info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = w;
        info.bmiHeader.biHeight = -h;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        let mut bits: *mut core::ffi::c_void = null_mut();
        // SAFETY: 只创建内存画布，参数都是有效的。
        unsafe {
            let bmp = CreateDIBSection(null_mut(), &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            let dc = CreateCompatibleDC(null_mut());
            let old = SelectObject(dc, bmp);
            (dc, bmp, old)
        }
    }

    /// 导出实际多行 EDIT 绘制的内容，和主窗口使用同一块测试画布。
    pub unsafe fn capture_editor(app: &mut App) {
        use windows_sys::Win32::UI::WindowsAndMessaging::SetWindowTextW;
        let Ok(dir) = std::env::var("TINYNOTS_SHOT_DIR") else {
            return;
        };
        let sample = std::env::var("TINYNOTS_SAMPLE_DIR").expect("请指定样例目录");
        let mut token = 0usize;
        let input = GdiplusStartupInput {
            GdiplusVersion: 1,
            ..Default::default()
        };
        GdiplusStartup(&mut token, &input, null_mut());
        set_gdiplus_token(token);
        app.tasks = crate::model::load_tasks(&std::path::Path::new(&sample).join("notes.txt"));
        app.rebuild_heights();
        app.reduce_motion = true;
        app.focus_input();
        app.scroll = 0;
        for (name, content) in [
            ("typing", "周五下午去取照片"),
            (
                "link",
                "https://example.test/notes/abcdefghijklmnopqrstuvwxyz1234567890",
            ),
            ("editing", "确认周五的设计评审时间"),
            ("multiline", "整理下周的出差安排\r\n确认车票和酒店预订"),
        ] {
            if name == "editing" && !app.tasks.is_empty() {
                app.dismiss_input();
                app.edit_note(0);
                app.appearance.palette = crate::theme::DARK;
            } else if app.composer.editing.is_some() {
                app.dismiss_input();
                app.focus_input();
            }
            SetWindowTextW(app.edit, crate::gfx::wide(content).as_ptr());
            windows_sys::Win32::UI::WindowsAndMessaging::SendMessageW(
                app.edit,
                windows_sys::Win32::UI::Controls::EM_SETSEL,
                content.encode_utf16().count(),
                -1,
            );
            app.sync_motion();
            app.anim_focus.snap(1.);
            let (w, h) = (app.width, app.height);
            let (dc, bmp, old) = canvas(w, h);
            app.paint(dc);
            if std::env::var_os("TINYNOTS_GLASS_PREVIEW").is_some() {
                crate::glass::export_glass(
                    app,
                    &std::path::Path::new(&dir).join(format!("{name}.bgra")),
                );
            }
            save_bmp(
                dc,
                bmp,
                w,
                h,
                &std::path::Path::new(&dir).join(format!("{name}.bmp")),
            )
            .unwrap();
            SelectObject(dc, old);
            DeleteObject(bmp);
            DeleteDC(dc);
        }
    }

    #[test]
    fn export_scenes() {
        let Ok(dir) = std::env::var("TINYNOTS_SHOT_DIR") else {
            return;
        };
        let sample = std::env::var("TINYNOTS_SAMPLE_DIR").expect("请指定截图使用的样例数据目录");
        std::env::set_var("TINYNOTS_DATA_DIR", sample);
        // SAFETY: 测试进程里只有这一个线程在用 GDI+。
        unsafe {
            let input = GdiplusStartupInput {
                GdiplusVersion: 1,
                DebugEventCallback: 0,
                SuppressBackgroundThread: 0,
                SuppressExternalCodecs: 0,
            };
            let mut token = 0usize;
            GdiplusStartup(&mut token, &input, null_mut());
            set_gdiplus_token(token);
            load_embedded_font();

            // 玻璃参数用 5 × 5 样本插值，字体逐档实际排版。
            let mut samples = Vec::new();
            if std::env::var_os("TINYNOTS_GLASS_PREVIEW").is_some() {
                for theme in ["light", "dark"] {
                    for weight in crate::app::FONT_WEIGHTS {
                        for size in crate::app::FONT_MIN..=crate::app::FONT_MAX {
                            samples.push(format!("{theme}+studio+weight={weight}+size={size}"));
                        }
                    }
                    for t in 0..=4 {
                        for f in 0..=4 {
                            samples.push(format!("{theme}+studio+transparency={t}+frost={f}"));
                        }
                    }
                }
            }
            for scene in [
                "light+studio",
                "dark+studio",
                "light+studio+menu",
                "light+studio+narrow+menu",
                "dark+studio+transparency=3+frost=1+weight=600+size=18+menu",
                "dark+studio+menu",
                "light+studio+input",
                "light+studio+hover-toggle",
                "dark+studio+hover-toggle",
                "light+studio+narrow+scroll",
                "light+studio+collapsed",
                "dark+studio+empty",
                "dark+studio+input",
                "light+studio+frost=1",
                "dark+studio+frost=1",
                "light+studio+frost=3",
                "dark+studio+frost=3",
                "light+studio+frost=0",
                "dark+studio+frost=0",
                "light+studio+frost=4",
                "dark+studio+frost=4",
                "light",
                "dark",
                "light+clear",
                "dark+clear",
                "light+menu",
                "light+clear+menu",
                "dark+tinted",
                "light+collapsed",
                "dark+input",
                "dark+menu",
                "light+narrow+input",
                "light+empty",
                "light+hover-delete",
                "light+hover-toggle",
                "dark+hover-toggle",
                "light+weight=700+size=20",
                "light+weight=300+size=11",
                "light+clear+transparency=0+frost=0",
                "light+clear+transparency=4+frost=4",
                "dark+clear+transparency=4+frost=4",
                "light+clear+transparency=4+frost=0",
                "light+clear+transparency=0+frost=4",
                "dark+toast",
                "default",
                "expanded",
                "menu",
                "input",
                "input-idle",
                "hover-delete",
                "toast",
                "empty",
                "expanded+input+scroll",
                "narrow+expanded+scroll",
                "narrow+input",
                "opening",
                "empty+input",
            ]
            .into_iter()
            .chain(samples.iter().map(String::as_str))
            {
                if let Ok(filter) = std::env::var("TINYNOTS_SCENES") {
                    if !filter.split(',').any(|s| s == scene) {
                        continue;
                    }
                }
                let (mut app, _, _) = if scene.contains("studio") {
                    App::at_dpi(Paths::open(), 192)
                } else {
                    App::new(Paths::open())
                };
                app.rebuild_heights();
                apply_scene(&mut app, scene);
                let (w, h) = (app.width, app.height);
                let (dc, bmp, old) = canvas(w, h);
                // 窗口的底色平时由后备缓冲区带出来，这里先铺一层。
                crate::gfx::fill(dc, 0, 0, w, h, crate::theme::cref(crate::theme::BG));
                app.paint(dc);
                let name = format!("{}.bmp", scene.replace('+', "_"));
                let path = std::path::Path::new(&dir).join(&name);
                if (scene.starts_with("light") || scene.starts_with("dark"))
                    && std::env::var_os("TINYNOTS_GLASS_PREVIEW").is_some()
                {
                    crate::glass::export_glass(&app, &path.with_extension("bgra"));
                }
                save_bmp(dc, bmp, w, h, &path).expect("写入界面截图失败");
                SelectObject(dc, old);
                DeleteObject(bmp);
                DeleteDC(dc);
            }
        }
    }
}
