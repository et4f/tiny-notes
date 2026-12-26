//! 通知区（托盘）图标与菜单，以及显示 / 隐藏到托盘。

use std::mem::size_of;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::POINT;
use windows_sys::Win32::Graphics::Gdi::InvalidateRect;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, DestroyWindow, GetCursorPos, IsWindowVisible,
    KillTimer, LoadIconW, PostMessageW, SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow,
    TrackPopupMenu, HWND_TOPMOST, IDI_APPLICATION, MF_OWNERDRAW, MF_SEPARATOR, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SW_HIDE, SW_RESTORE, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    WM_NULL,
};

use crate::app::App;
use crate::gfx::wide;

pub const APP_NAME: &str = "极简便签";
const TRAY_UID: u32 = 1;
const TRAY_SHOW_HIDE: usize = 1;
const TRAY_EXIT: usize = 2;

pub const TRAY_RETRY_TIMER: usize = 5;
const RETRY_MS: u32 = 2_000;

// 每次收起前都向系统核实。资源管理器恢复时，进程的缓存可能已经过期。
fn register_icon(known: bool, mut send: impl FnMut(u32) -> bool) -> bool {
    let ops = if known {
        [NIM_MODIFY, NIM_ADD]
    } else {
        [NIM_ADD, NIM_MODIFY]
    };
    ops.into_iter().any(&mut send)
}

impl App {
    pub unsafe fn refresh_tray(&mut self) -> bool {
        let mut icon = LoadIconW(
            GetModuleHandleW(null()),
            std::ptr::without_provenance::<u16>(1),
        );
        if icon.is_null() {
            icon = LoadIconW(null_mut(), IDI_APPLICATION);
        }
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_UID,
            uCallbackMessage: crate::WM_TRAYMSG,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            hIcon: icon,
            ..Default::default()
        };
        let tip = wide("极简便签 · 液态玻璃版");
        nid.szTip[..tip.len()].copy_from_slice(&tip);
        let was_ready = self.tray_added;
        self.tray_added =
            !icon.is_null() && register_icon(was_ready, |op| Shell_NotifyIconW(op, &nid) != 0);
        if self.tray_added {
            KillTimer(self.hwnd, TRAY_RETRY_TIMER);
        } else {
            // Explorer 启动中或刚重启时可能暂时拒绝添加图标。不要将窗口最小化到任务栏。
            SetTimer(self.hwnd, TRAY_RETRY_TIMER, RETRY_MS, None);
        }
        if self.tray_added != was_ready {
            InvalidateRect(self.hwnd, null(), 0);
        }
        self.tray_added
    }

    pub unsafe fn remove_tray_icon(&mut self) {
        KillTimer(self.hwnd, TRAY_RETRY_TIMER);
        let nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_UID,
            ..Default::default()
        };
        Shell_NotifyIconW(NIM_DELETE, &nid);
        self.tray_added = false;
    }

    pub unsafe fn request_exit(&mut self) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            MessageBoxW, IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_YESNO,
        };
        self.save();
        if !self.can_exit_safely() {
            let message = "最新改动未能安全保存。请检查磁盘空间和文件夹权限。选“否”保留窗口并自动重试。\n\n仍要退出并放弃本次改动吗？";
            if MessageBoxW(
                self.hwnd,
                wide(message).as_ptr(),
                wide(APP_NAME).as_ptr(),
                MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
            ) != IDYES
            {
                return;
            }
        }
        DestroyWindow(self.hwnd);
    }

    /// 关闭、Alt+F4、Esc 都只是收进托盘，进程继续运行。
    pub unsafe fn hide_to_tray(&mut self) {
        self.finish_resize();
        if self.composer.editing.is_none() {
            self.dismiss_input();
        }
        self.save();
        self.save_pos();
        self.menu = None;
        self.anim_menu.snap(0.);
        if self.refresh_tray() {
            ShowWindow(self.hwnd, SW_HIDE);
            crate::glass::sync_polling(self, false);
        } else {
            // 没有可靠的恢复入口时保持便签可见，并在标题处提示。
            self.show_main();
        }
    }

    pub unsafe fn show_main(&mut self) {
        if !self.composer.open {
            self.anim_height.snap(0.0);
            self.anim_input.snap(0.0);
            self.anim_focus.snap(0.0);
            if !self.edit.is_null() {
                ShowWindow(self.edit, SW_HIDE);
            }
        }
        ShowWindow(self.hwnd, SW_RESTORE);
        crate::glass::sync_polling(self, true);
        SetWindowPos(
            self.hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
        SetForegroundWindow(self.hwnd);
        SetFocus(if self.composer.open {
            self.edit
        } else {
            self.hwnd
        });
        InvalidateRect(self.hwnd, null(), 1);
    }

    /// 用系统弹出菜单处理键盘和关闭逻辑，项目文字、选中色由应用绘制。
    pub unsafe fn draw_tray_item(&self, item: &windows_sys::Win32::UI::Controls::DRAWITEMSTRUCT) {
        use crate::theme::{cref, ACCENT, WHITE};
        use windows_sys::Win32::{
            Graphics::Gdi::{DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER},
            UI::Controls::ODS_SELECTED,
        };
        let label = match item.itemID as usize {
            TRAY_SHOW_HIDE if IsWindowVisible(self.hwnd) != 0 => "隐藏便签",
            TRAY_SHOW_HIDE => "显示便签",
            TRAY_EXIT => "退出",
            _ => return,
        };
        let (bg, fg) = if item.itemState & ODS_SELECTED != 0 {
            (ACCENT, WHITE)
        } else {
            (self.appearance.palette.card, self.appearance.palette.text)
        };
        let mut r = item.rcItem;
        crate::gfx::fill(item.hDC, r.left, r.top, r.right, r.bottom, cref(bg));
        r.left += self.s(14);
        crate::gfx::draw_text(
            item.hDC,
            label,
            r,
            self.font_menu,
            cref(fg),
            DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
        );
    }

    pub unsafe fn show_tray_menu(&mut self) {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        let visible = IsWindowVisible(self.hwnd) != 0;
        AppendMenuW(menu, MF_OWNERDRAW, TRAY_SHOW_HIDE, null());
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(menu, MF_OWNERDRAW, TRAY_EXIT, null());

        let mut pt = POINT::default();
        GetCursorPos(&mut pt);
        // 菜单要能正常收到“点空白处关闭”的消息。
        SetForegroundWindow(self.hwnd);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
            pt.x,
            pt.y,
            0,
            self.hwnd,
            null(),
        );
        DestroyMenu(menu);
        match cmd as usize {
            TRAY_SHOW_HIDE => {
                if visible {
                    self.hide_to_tray();
                } else {
                    self.show_main();
                }
            }
            TRAY_EXIT => self.request_exit(),
            _ => {}
        }
        PostMessageW(self.hwnd, WM_NULL, 0, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn first_registration_and_repeated_hide() {
        for (known, expected) in [(false, NIM_ADD), (true, NIM_MODIFY)] {
            let mut ops = Vec::new();
            assert!(register_icon(known, |op| {
                ops.push(op);
                true
            }));
            assert_eq!(ops, [expected]);
        }
    }
    #[test]
    fn missing_icon_and_duplicate_registration_are_repaired() {
        for (known, wanted) in [
            (true, [NIM_MODIFY, NIM_ADD]),
            (false, [NIM_ADD, NIM_MODIFY]),
        ] {
            let mut ops = Vec::new();
            assert!(register_icon(known, |op| {
                ops.push(op);
                ops.len() == 2
            }));
            assert_eq!(ops, wanted);
        }
    }
    #[test]
    fn failure_does_not_assume_icon_exists() {
        assert!(!register_icon(true, |_| false));
        assert!(!register_icon(false, |_| false));
    }
}
