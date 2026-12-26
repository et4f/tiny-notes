//! 顶部快速新建。原生 EDIT 在点击时立即接收键盘输入，鼠标经过不改变编辑状态。
//! 用裁剪区域控制过渡，输入框在整个展开过程中保持最终宽度，避免文字反复折行。
use crate::{
    app::App,
    theme::{argb, cref},
};
use std::{
    ffi::c_void,
    mem::size_of,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    Graphics::Gdi::{
        CreateRectRgn, DeleteObject, GetDC, GetTextMetricsW, IntersectClipRect, InvalidateRect,
        ReleaseDC, RestoreDC, SaveDC, SelectObject, SetWindowRgn, DT_LEFT, DT_NOPREFIX,
        DT_SINGLELINE, DT_TOP, DT_VCENTER, HDC, TEXTMETRICW,
    },
    UI::{
        Controls::{EM_GETLINECOUNT, EM_LINEINDEX, EM_SCROLLCARET},
        Input::Ime::{ImmGetCompositionStringW, ImmGetContext, ImmReleaseContext, GCS_COMPSTR},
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
    pub editing: Option<usize>,
    saved_draft: String,
    pub composing: bool,
    pub has_draft: bool,
    pub line_height: i32,
    pub lines: i32,
    // 原生窗口和裁剪区的上次尺寸，避免每次按键重新布局。
    size: (i32, i32),
    clip: Option<(i32, i32, i32)>,
}

impl App {
    /// GPU 分层窗口里的原生 EDIT 负责键盘、选区和输入法状态，但它无法把像素画到
    /// `UpdateLayeredWindow` 的玻璃表面上。这里按同一字体与几何位置画出文字、
    /// 占位提示和插入符，让输入条真正叠在液态玻璃上。
    pub unsafe fn paint_input_overlay(&self, dc: HDC, opacity: f32) {
        if self.edit.is_null() || !self.composer.open || opacity <= 0.001 {
            return;
        }
        let edit = self.editor_rect();
        let r = self.animated_input_rect();
        let clip_left = (r.left + self.s(18)).max(edit.left).min(edit.right);
        let clip_bottom = (r.bottom - self.s(8)).min(edit.bottom);
        let saved = SaveDC(dc);
        if saved == 0 {
            return;
        }
        IntersectClipRect(dc, clip_left, edit.top, edit.right, clip_bottom);

        let committed = self.edit_text();
        let mut units: Vec<u16> = committed.encode_utf16().collect();
        let raw_sel = SendMessageW(self.edit, 0x00B0, 0, 0);
        let sel_start = (raw_sel & 0xffff) as usize;
        let sel_end = ((raw_sel >> 16) & 0xffff) as usize;
        let composing = self.composition_string();
        let has_composition = !composing.is_empty();
        if has_composition {
            let at = sel_start.min(units.len());
            units.splice(at..at, composing);
        }
        let text = String::from_utf16_lossy(&units);
        if text.is_empty() {
            if !self.composer.composing {
                crate::gfx::draw_text(
                    dc,
                    if self.composer.editing.is_some() {
                        "编辑便签"
                    } else {
                        "新建便签"
                    },
                    edit,
                    self.font_edit,
                    cref(self.appearance.palette.sub),
                    DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
                );
            }
        } else {
            // EDIT 自己把过长的内容向上滚动；从它当前的第一条可见逻辑行开始画，
            // 这样五行的显示上限与原生光标的可见范围保持一致。
            let first = SendMessageW(self.edit, 0x00CE, 0, 0) as usize;
            let from = if first > 0 {
                (SendMessageW(self.edit, 0x00BB, first, 0) as usize).min(units.len())
            } else {
                0
            };
            // 原生选区平时由 EDIT 画白底。分层窗口里它不会出现，这里按真实的
            // 字符坐标补一层蓝色选区，再画白字；跨行时每行覆盖到行首/行尾。
            if !has_composition
                && GetFocus() == self.edit
                && sel_end > sel_start
                && sel_end <= units.len()
            {
                let (first_pos, last_pos) = (
                    self.edit_boundary_pos(&units, sel_start),
                    self.edit_boundary_pos(&units, sel_end),
                );
                if let (Some((x1, y1)), Some((x2, y2))) = (first_pos, last_pos) {
                    let line = self.composer.line_height.max(1);
                    let mut rects = Vec::new();
                    let clamp_y = |y: i32| (y + edit.top).clamp(edit.top, edit.bottom);
                    if y1 == y2 {
                        rects.push(RECT {
                            left: edit.left + x1,
                            top: clamp_y(y1),
                            right: edit.left + x2,
                            bottom: clamp_y(y1 + line),
                        });
                    } else {
                        rects.push(RECT {
                            left: edit.left + x1,
                            top: clamp_y(y1),
                            right: edit.right,
                            bottom: clamp_y(y1 + line),
                        });
                        let mut y = y1 + line;
                        while y < y2 {
                            rects.push(RECT {
                                left: edit.left,
                                top: clamp_y(y),
                                right: edit.right,
                                bottom: clamp_y(y + line),
                            });
                            y += line;
                        }
                        rects.push(RECT {
                            left: edit.left,
                            top: clamp_y(y2),
                            right: edit.left + x2,
                            bottom: clamp_y(y2 + line),
                        });
                    }
                    for mut rect in rects {
                        rect.left = rect.left.clamp(edit.left, edit.right);
                        rect.right = rect.right.clamp(edit.left, edit.right);
                        rect.top = rect.top.clamp(edit.top, edit.bottom);
                        rect.bottom = rect.bottom.clamp(edit.top, edit.bottom);
                        if rect.right > rect.left && rect.bottom > rect.top {
                            crate::gfx::round_fill(
                                dc,
                                rect,
                                self.s(2),
                                Some(argb(self.appearance.palette.accent, 80)),
                                None,
                                0,
                            );
                        }
                    }
                }
            }
            // 使用原生 EDIT 的折行边界，避免长链接、连续英文或中文标点与插入符错位。
            let mut start = from;
            for line in 0..self.composer.lines as usize {
                if start >= units.len() {
                    break;
                }
                let next = SendMessageW(self.edit, EM_LINEINDEX, first + line + 1, 0);
                let end = if next < 0 {
                    units.len()
                } else {
                    (next as usize).min(units.len())
                };
                if end <= start {
                    break;
                }
                let text = String::from_utf16_lossy(&units[start..end]);
                let top = edit.top + line as i32 * self.composer.line_height;
                crate::gfx::draw_text(
                    dc,
                    text.trim_end_matches(['\r', '\n']),
                    RECT {
                        top,
                        bottom: top + self.composer.line_height,
                        ..edit
                    },
                    self.font_edit,
                    cref(self.appearance.palette.text),
                    DT_LEFT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX,
                );
                start = end;
            }
        }

        if GetFocus() == self.edit && !self.composer.composing && sel_end == sel_start {
            if let Some((cx, cy)) = self.edit_boundary_pos(&units, sel_end) {
                let x = edit.left + cx;
                let y = edit.top + cy;
                let bw = self.s(1).max(1);
                let top = y + self.s(2);
                let bottom = y + self.composer.line_height - self.s(2);
                if bottom > top {
                    crate::gfx::fill(
                        dc,
                        x,
                        top,
                        x + bw,
                        bottom,
                        cref(self.appearance.palette.accent),
                    );
                }
            }
        }
        RestoreDC(dc, saved);
    }

    /// 查询原生 EDIT 中某个 UTF-16 位置相对控件左上角的坐标。它同时考虑换行与
    /// 自动折行，因此自绘文字和系统维护的光标位置可以对上。
    unsafe fn edit_char_pos(&self, index: usize) -> Option<(i32, i32)> {
        let pos = SendMessageW(self.edit, 0x00D6, index, 0);
        if pos == -1 {
            None
        } else {
            Some((
                (pos & 0xffff) as u16 as i16 as i32,
                ((pos >> 16) & 0xffff) as u16 as i16 as i32,
            ))
        }
    }

    /// 原生 EDIT 对“文本末尾”的下标会返回 -1。末尾光标要按最后一条逻辑行
    /// 的起点测宽，否则在行尾（最常见的是刚打完字时）整个光标都会消失。
    /// 选区终点也可能是末尾，所以它和光标共用这个边界查询。
    unsafe fn edit_boundary_pos(&self, units: &[u16], index: usize) -> Option<(i32, i32)> {
        if index == 0 {
            return Some((0, 0));
        }
        if index < units.len() {
            return self.edit_char_pos(index);
        }
        if index > units.len() {
            return None;
        }
        let line_count = SendMessageW(self.edit, EM_GETLINECOUNT, 0, 0).max(1) as usize;
        let last_line = line_count - 1;
        let line_start = SendMessageW(self.edit, EM_LINEINDEX, last_line, 0).max(0) as usize;
        let start = line_start.min(units.len());
        if start == units.len() {
            // 文本以换行结束时，光标落在最后的空行。
            let previous = self.edit_char_pos(units.len() - 1)?;
            return Some((0, previous.1 + self.composer.line_height));
        }
        let y = self.edit_char_pos(start)?.1;
        let hdc = GetDC(self.edit);
        let width = if hdc.is_null() {
            0
        } else {
            let w = crate::gfx::text_width(
                hdc,
                &String::from_utf16_lossy(&units[start..]),
                self.font_edit,
            );
            ReleaseDC(self.edit, hdc);
            w
        };
        Some((width, y))
    }

    /// 正在组字的拼音等尚不在 EDIT 的正文里；向输入法上下文取内联组合串，画在
    /// 光标位置，避免用户选词时看不到输入内容。候选窗仍由系统输入法负责。
    unsafe fn composition_string(&self) -> Vec<u16> {
        if !self.composer.composing || self.edit.is_null() {
            return Vec::new();
        }
        let context = ImmGetContext(self.edit);
        if context.is_null() {
            return Vec::new();
        }
        let bytes = ImmGetCompositionStringW(context, GCS_COMPSTR, null_mut(), 0);
        let mut result = Vec::new();
        if bytes > 0 {
            let mut buf = vec![0u16; bytes as usize / 2 + 1];
            let copied = ImmGetCompositionStringW(
                context,
                GCS_COMPSTR,
                buf.as_mut_ptr() as *mut c_void,
                bytes as u32,
            );
            if copied > 0 {
                buf.truncate(copied as usize / 2);
                result = buf;
            }
        }
        ImmReleaseContext(self.edit, context);
        result
    }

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

    /// 用同一输入条修改便签。新建草稿独立存放，提交和取消都原样还原。
    pub unsafe fn edit_note(&mut self, idx: usize) {
        if self.composer.open || self.edit.is_null() || self.resizing {
            return;
        }
        let Some(task) = self.tasks.get(idx) else {
            return;
        };
        let text = crate::gfx::wide(&task.text.replace('\n', "\r\n"));
        self.composer.saved_draft = self.edit_text();
        self.composer.editing = Some(idx);
        windows_sys::Win32::UI::WindowsAndMessaging::SetWindowTextW(self.edit, text.as_ptr());
        self.focus_input();
        SendMessageW(
            self.edit,
            windows_sys::Win32::UI::Controls::EM_SETSEL,
            text.len() - 1,
            -1,
        );
        SendMessageW(self.edit, EM_SCROLLCARET, 0, 0);
    }

    pub unsafe fn focus_input(&mut self) {
        if self.edit.is_null() || self.resizing {
            return;
        }
        if !self.composer.open {
            self.clear_hover();
            self.selected = None;
            self.composer.open = true;
            self.position_edit();
            self.sync_motion();
            self.sync_edit_window();
            ShowWindow(self.edit, SW_SHOWNA);
        }
        SetFocus(self.edit);
        InvalidateRect(self.hwnd, null(), 0);
    }

    /// 收起新建时保留草稿；取消或提交编辑时恢复先前的新建草稿。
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
        if self.composer.editing.take().is_some() {
            let draft = std::mem::take(&mut self.composer.saved_draft);
            windows_sys::Win32::UI::WindowsAndMessaging::SetWindowTextW(
                self.edit,
                crate::gfx::wide(&draft).as_ptr(),
            );
            SendMessageW(
                self.edit,
                windows_sys::Win32::UI::Controls::EM_SETSEL,
                draft.encode_utf16().count(),
                -1,
            );
        }
        self.sync_motion();
        InvalidateRect(self.hwnd, null(), 0);
    }

    pub unsafe fn edit_changed(&mut self) {
        let was_draft = self.composer.has_draft;

        let text = self.edit_text();
        self.composer.has_draft = !text.trim().is_empty();
        if !was_draft || text.is_empty() {
            InvalidateRect(self.edit, null(), 1);
        }
        // 快速键入时立即露出光标，首字不必等待过渡结束。
        if self.composer.open {
            self.anim_input.snap(1.);
        }
        self.position_edit();
        self.sync_edit_window();
        // 粘贴和撤销即使没有改变行数也会改变正文。
        InvalidateRect(self.hwnd, null(), 0);
    }

    /// 将新字体交给原生 EDIT 后再销毁旧字体，重算行高、换行与光标位置。
    pub unsafe fn refresh_editor_font(&mut self) {
        use windows_sys::Win32::UI::{
            Controls::EM_SETMARGINS,
            WindowsAndMessaging::{EC_LEFTMARGIN, EC_RIGHTMARGIN, WM_SETFONT},
        };
        if self.edit.is_null() {
            return;
        }
        SendMessageW(self.edit, WM_SETFONT, self.font_edit as usize, 0);
        SendMessageW(
            self.edit,
            EM_SETMARGINS,
            (EC_LEFTMARGIN | EC_RIGHTMARGIN) as usize,
            0,
        );
        self.composer.line_height = 0;
        self.composer.size = (0, 0);
        self.position_edit();
        self.sync_edit_window();
        if self.composer.open {
            SendMessageW(self.edit, EM_SCROLLCARET, 0, 0);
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
            if self.composer.editing.is_some() {
                "编辑便签"
            } else {
                "新建便签"
            },
            rc,
            self.font_edit,
            cref(self.appearance.palette.sub),
            DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
        );
        ReleaseDC(hwnd, dc);
    }
}
