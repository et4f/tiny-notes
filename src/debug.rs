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
        match part {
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
            "hover" | "hover-delete" => {
                app.hover_row = Some(0);
                app.hover_fx_row = Some(0);
                app.hover_delete = part == "hover-delete";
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
        use windows_sys::Win32::{
            Graphics::Gdi::{RestoreDC, SaveDC, SetViewportOrgEx},
            UI::WindowsAndMessaging::{
                SendMessageW, SetWindowTextW, PRF_CLIENT, PRF_ERASEBKGND, WM_PRINTCLIENT,
            },
        };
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
            ("multiline", "整理下周的出差安排\r\n确认车票和酒店预订"),
        ] {
            SetWindowTextW(app.edit, crate::gfx::wide(content).as_ptr());
            app.sync_motion();
            app.anim_focus.snap(1.);
            let (w, h) = (app.width, app.height);
            let (dc, bmp, old) = canvas(w, h);
            app.paint(dc);
            let rect = app.editor_rect();
            let saved = SaveDC(dc);
            SetViewportOrgEx(dc, rect.left, rect.top, null_mut());
            SendMessageW(
                app.edit,
                WM_PRINTCLIENT,
                dc as usize,
                (PRF_CLIENT | PRF_ERASEBKGND) as isize,
            );
            RestoreDC(dc, saved);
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

            for scene in [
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
            ] {
                let (mut app, _, _) = App::new(Paths::open());
                app.rebuild_heights();
                apply_scene(&mut app, scene);
                let (w, h) = (app.width, app.height);
                let (dc, bmp, old) = canvas(w, h);
                // 窗口的底色平时由后备缓冲区带出来，这里先铺一层。
                crate::gfx::fill(dc, 0, 0, w, h, crate::theme::cref(crate::theme::BG));
                app.paint(dc);
                let name = format!("{}.bmp", scene.replace('+', "_"));
                let path = std::path::Path::new(&dir).join(&name);
                save_bmp(dc, bmp, w, h, &path).expect("写入界面截图失败");
                SelectObject(dc, old);
                DeleteObject(bmp);
                DeleteDC(dc);
            }
        }
    }
}
