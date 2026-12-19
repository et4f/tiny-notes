//! 顶部快速新建。原生 EDIT 在点击时立即接收键盘输入，鼠标经过不改变编辑状态。
//! 用裁剪区域控制过渡，输入框在整个展开过程中保持最终宽度，避免文字反复折行。
use crate::{
    app::App,
    theme::{cref, SECONDARY},
};
use std::{
    mem::size_of,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    Graphics::Gdi::{
        CreateRectRgn, DeleteObject, GetDC, GetTextMetricsW, InvalidateRect, ReleaseDC,
        SelectObject, SetWindowRgn, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, TEXTMETRICW,
    },
    UI::{
        Controls::{EM_GETLINECOUNT, EM_SCROLLCARET},
        Input::KeyboardAndMouse::{
            GetFocus, SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
        },
        WindowsAndMessaging::{
            GetClientRect, GetWindowTextLengthW, GetWindowTextW, MoveWindow, SendMessageW,
            ShowWindow, SW_HIDE, SW_SHOWNA,
        },
    },
};

#[derive(Default)]
pub struct Composer {
    pub open: bool,
    pub composing: bool,
    pub has_draft: bool,
    pub line_height: i32,
    pub lines: i32,
    // 原生窗口和裁剪区的上次尺寸，避免每次按键重新布局。
    size: (i32, i32),
    clip: Option<(i32, i32, i32)>,
}

impl App {
    pub unsafe fn track_leave(hwnd: HWND, flag: &mut bool) {
        let mut tme = TRACKMOUSEEVENT {
            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE,
            hwndTrack: hwnd,
            dwHoverTime: 0,
        };
        if TrackMouseEvent(&mut tme) != 0 {
            *flag = true;
        }
    }

    pub unsafe fn edit_text(&self) -> String {
        let len = GetWindowTextLengthW(self.edit);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; len as usize + 1];
        let n = GetWindowTextW(self.edit, buf.as_mut_ptr(), buf.len() as i32);
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }

    pub unsafe fn focus_input(&mut self) {
        if self.edit.is_null() || self.resizing {
            return;
        }
        if !self.composer.open {
            self.clear_hover();
            self.composer.open = true;
            self.position_edit();
            self.sync_motion();
            self.sync_edit_window();
            ShowWindow(self.edit, SW_SHOWNA);
        }
        SetFocus(self.edit);
        InvalidateRect(self.hwnd, null(), 0);
    }

    /// 收起只改变展示状态。跨窗口切换、Esc 和托盘都保留原生编辑控件里的文字及选区。
    pub unsafe fn dismiss_input(&mut self) {
        if !self.composer.open {
            return;
        }
        self.composer.open = false;
        self.composer.composing = false;
        if GetFocus() == self.edit {
            SetFocus(self.hwnd);
        }
        ShowWindow(self.edit, SW_HIDE);
        self.sync_motion();
        InvalidateRect(self.hwnd, null(), 0);
    }

    pub unsafe fn edit_changed(&mut self) {
        let previous = (self.composer.has_draft, self.composer.lines);
        let opening = !self.anim_input.is_done();
        let text = self.edit_text();
        self.composer.has_draft = !text.trim().is_empty();
        if !previous.0 || text.is_empty() {
            InvalidateRect(self.edit, null(), 1);
        }
        // 快速键入时立即露出光标，首字不必等待过渡结束。
        if self.composer.open {
            self.anim_input.snap(1.);
        }
        self.position_edit();
        self.sync_edit_window();
        if opening || previous != (self.composer.has_draft, self.composer.lines) {
            InvalidateRect(self.hwnd, null(), 0);
        }
    }

    /// 取实际字体的行高。先确定可用宽度，再向 EDIT 询问自动换行后的行数。
    pub unsafe fn position_edit(&mut self) {
        if self.edit.is_null() {
            return;
        }
        if self.composer.line_height == 0 {
            let dc = GetDC(self.edit);
            let old = SelectObject(dc, self.font_edit);
            let mut tm = TEXTMETRICW::default();
            GetTextMetricsW(dc, &mut tm);
            SelectObject(dc, old);
            ReleaseDC(self.edit, dc);
            self.composer.line_height = tm.tmHeight.max(self.s(16));
        }
        let old_size = self.composer.size;
        let line = self.composer.line_height;
        let rect = self.editor_rect();
        let width = rect.right - rect.left;
        if self.composer.size.0 != width {
            let height = rect.bottom - rect.top;
            self.composer.size = (width, height);
            MoveWindow(self.edit, rect.left, rect.top, width, height, 0);
        }
        let lines = (SendMessageW(self.edit, EM_GETLINECOUNT, 0, 0) as i32).clamp(1, 5);
        self.composer.lines = lines;
        let height = line * lines + 2;
        if self.composer.size.1 != height {
            self.composer.size.1 = height;
            MoveWindow(self.edit, rect.left, rect.top, width, height, 0);
            SendMessageW(self.edit, EM_SCROLLCARET, 0, 0);
        }
        if old_size != self.composer.size {
            InvalidateRect(self.edit, null(), 1);
        }
    }

    pub unsafe fn sync_edit_window(&mut self) {
        if self.edit.is_null() || !self.composer.open {
            return;
        }
        let edit = self.editor_rect();
        let r = self.animated_input_rect();
        let (width, height) = self.composer.size;
        let left = (r.left + self.s(18) - edit.left).clamp(0, width);
        let bottom = (r.bottom - self.s(8) - edit.top).clamp(0, height);
        let clip = (left > 0 || bottom < height).then_some((left, bottom, width));
        if clip == self.composer.clip {
            return;
        }
        let region = if clip.is_some() {
            CreateRectRgn(left, 0, width, bottom)
        } else {
            null_mut()
        };
        // SetWindowRgn 成功时系统接管区域的所有权。
        if SetWindowRgn(self.edit, region, 1) != 0 {
            self.composer.clip = clip;
        } else if !region.is_null() {
            DeleteObject(region);
        }
    }

    pub unsafe fn paint_edit_watermark(&self, hwnd: HWND) {
        if self.composer.composing || GetWindowTextLengthW(hwnd) != 0 {
            return;
        }
        let dc = GetDC(hwnd);
        if dc.is_null() {
            return;
        }
        let mut rc = RECT::default();
        GetClientRect(hwnd, &mut rc);
        rc.left += self.s(2);
        crate::gfx::draw_text(
            dc,
            "新建便签",
            rc,
            self.font_edit,
            cref(SECONDARY),
            DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
        );
        ReleaseDC(hwnd, dc);
    }
}
