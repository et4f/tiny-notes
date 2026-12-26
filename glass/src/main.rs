#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! 极简便签 · 液态玻璃版 —— 置顶桌面便签，通透的玻璃界面。
//! 无标题栏、自动保存、完成后划线，每条记录保留填写/完成时间。
//!
//! | 模块 | 内容 |
//! | --- | --- |
//! | `app` | 应用状态、布局度量、拖动 / 悬停 / 菜单状态、保存 |
//! | `layout` | 行测量缓存、可见区域与命中测试 |
//! | `model` | 便签数据、时间戳、文本编码与文件读取 |
//! | `storage` | 数据文件位置、启动时的迁移与恢复、窗口状态文件 |
//! | `theme` | 配色：中性色内容层 + 着色玻璃控件层（含对比度测试） |
//! | `glass` | D3D11 玻璃折射面板；失败时回退到原版 GDI 外观 |
//! | `motion` | 动画进度、缓动与帧定时器 |
//! | `paint` | 窗口自绘 |
//! | `input` | 顶部输入框的显示、定位与水印 |
//! | `tray` | 通知区图标与菜单 |
//! | `wndproc` | 窗口过程与输入框子类过程 |
//! | `gfx` | GDI / GDI+ 绘制小工具 |

mod app;
#[cfg(debug_assertions)]
mod debug;
mod gfx;
mod glass;
mod input;
mod layout;
mod model;
mod motion;
mod paint;
mod storage;
mod theme;
mod tray;
mod wndproc;

use std::ffi::c_void;
use std::mem::size_of;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{GetLastError, SetLastError, ERROR_ALREADY_EXISTS};
use windows_sys::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND,
};
use windows_sys::Win32::Graphics::Gdi::{InvalidateRect, UpdateWindow};
use windows_sys::Win32::Graphics::GdiPlus::{GdiplusStartup, GdiplusStartupInput};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DispatchMessageW, FindWindowW, GetMessageW, LoadCursorW, LoadIconW,
    RegisterClassExW, RegisterWindowMessageW, SetForegroundWindow, SetProcessDPIAware,
    SetWindowPos, ShowWindow, TranslateMessage, CS_DROPSHADOW, HWND_TOPMOST, IDC_ARROW,
    IDI_APPLICATION, MSG, SWP_FRAMECHANGED, SW_HIDE, SW_RESTORE, SW_SHOW, WM_APP, WNDCLASSEXW,
    WS_CLIPCHILDREN, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::app::{install, App};
use crate::gfx::{
    embedded_font_ready, load_embedded_font, set_gdiplus_token, shutdown_gdiplus, wide,
};
use crate::storage::Paths;
use crate::tray::APP_NAME;
use crate::wndproc::wndproc;

const CLASS_NAME: &str = "TinyNotesWnd";
/// 输入框子控件的 ID。
pub const EDIT_ID: usize = 1001;
/// 托盘图标回调使用的私有消息。
pub const WM_TRAYMSG: u32 = WM_APP + 1;

fn main() {
    unsafe {
        SetProcessDPIAware();

        // GDI+ 只用来把圆角矩形画成抗锯齿的；GDI 负责文字。
        let gp_input = GdiplusStartupInput {
            GdiplusVersion: 1,
            DebugEventCallback: 0,
            SuppressBackgroundThread: 0,
            SuppressExternalCodecs: 0,
        };
        let mut gp_token = 0usize;
        if GdiplusStartup(&mut gp_token, &gp_input, null_mut()) == 0 {
            set_gdiplus_token(gp_token);
        }

        // 把内嵌的 OPPO Sans 4.0 变量字体直接装进进程，按需取 Light/Regular/Bold 实例。
        load_embedded_font();

        // 只运行一个实例：第二次启动时把已经开着的窗口叫到前面。
        let class_name = wide(CLASS_NAME);
        let mutex_name = wide("Local\\TinyNotes.SingleInstance.v1");
        SetLastError(0);
        let _mutex = CreateMutexW(null(), 1, mutex_name.as_ptr());
        if !_mutex.is_null() && GetLastError() == ERROR_ALREADY_EXISTS {
            let existing = FindWindowW(class_name.as_ptr(), null());
            if !existing.is_null() {
                ShowWindow(existing, SW_RESTORE);
                SetForegroundWindow(existing);
            }
            return;
        }

        let hinst = GetModuleHandleW(null());
        let app_icon = {
            let icon = LoadIconW(hinst, std::ptr::without_provenance::<u16>(1));
            if icon.is_null() {
                LoadIconW(null_mut(), IDI_APPLICATION)
            } else {
                icon
            }
        };
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_DROPSHADOW,
            lpfnWndProc: Some(wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: app_icon,
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: app_icon,
        };
        if RegisterClassExW(&wc) == 0 {
            return;
        }

        let (mut app, x, y) = App::new(Paths::open());
        install(&mut app);
        let initial_w = app.width;
        let initial_h = app.height;
        let title = wide(if embedded_font_ready() {
            "极简便签 · 液态玻璃版"
        } else {
            APP_NAME
        });
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_POPUP | WS_CLIPCHILDREN,
            x,
            y,
            initial_w,
            initial_h,
            null_mut(),
            null_mut(),
            hinst,
            null(),
        );
        if hwnd.is_null() {
            return;
        }

        // Win11 的圆角由 DWM 裁出；同时明确关闭 DWM 的描边，避免圆角外再叠一圈细线。
        let corner = DWMWCP_ROUND;
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            &corner as *const _ as *const c_void,
            size_of::<i32>() as u32,
        );
        let border = DWMWA_COLOR_NONE;
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR as u32,
            &border as *const _ as *const c_void,
            size_of_val(&border) as u32,
        );

        app.taskbar_created_msg = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
        app.refresh_tray();
        ShowWindow(hwnd, SW_SHOW);
        // A layered window has no surface until UpdateLayeredWindow runs.  The
        // first ShowWindow/UpdateWindow pair does not always leave an invalid
        // region behind, which used to leave the note blank until the first
        // mouse move or hover invalidation.  Explicitly request the first
        // layered frame before entering the message loop.
        InvalidateRect(hwnd, null(), 0);
        UpdateWindow(hwnd);
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            x,
            y,
            initial_w,
            initial_h,
            SWP_FRAMECHANGED,
        );
        if !app.edit.is_null() {
            ShowWindow(app.edit, SW_HIDE);
        }
        SetFocus(hwnd);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        shutdown_gdiplus();
    }
}
