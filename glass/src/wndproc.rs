//! 主窗口过程与输入框子类过程：把 Windows 消息翻译成对 `App` 的调用。

use std::ffi::c_void;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, EndPaint, GetStockObject, InvalidateRect, ScreenToClient, SetBkColor,
    SetBkMode, SetTextColor, HOLLOW_BRUSH, PAINTSTRUCT, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{
    EM_REPLACESEL, EM_SETLIMITTEXT, EM_SETMARGINS, WM_MOUSELEAVE,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_CONTROL, VK_ESCAPE,
    VK_NEXT, VK_PRIOR, VK_RETURN,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetClientRect, GetCursorPos, GetWindowLongPtrW, LoadCursorW,
    PostQuitMessage, SendMessageW, SetCursor, SetWindowLongPtrW, SetWindowPos, EC_LEFTMARGIN,
    EC_RIGHTMARGIN, ES_AUTOVSCROLL, ES_LEFT, ES_MULTILINE, ES_NOHIDESEL, ES_WANTRETURN,
    GWLP_WNDPROC, GWL_EXSTYLE, HTCAPTION, HTCLIENT, IDC_ARROW, IDC_HAND, IDC_IBEAM, IDC_SIZENS,
    IDC_SIZENWSE, SC_MINIMIZE, SIZE_MINIMIZED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER,
    WM_ACTIVATE, WM_CAPTURECHANGED, WM_CHAR, WM_CLOSE, WM_COMMAND, WM_CREATE, WM_CTLCOLOREDIT,
    WM_DESTROY, WM_DISPLAYCHANGE, WM_DRAWITEM, WM_ERASEBKGND, WM_IME_COMPOSITION,
    WM_IME_ENDCOMPOSITION, WM_IME_STARTCOMPOSITION, WM_KEYDOWN, WM_KEYUP, WM_KILLFOCUS,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MEASUREITEM, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_MOVE,
    WM_NCLBUTTONDBLCLK, WM_NCLBUTTONDOWN, WM_PAINT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETCURSOR,
    WM_SETFOCUS, WM_SETFONT, WM_SIZE, WM_SYSCOMMAND, WM_TIMER, WS_CHILD, WS_EX_TRANSPARENT,
};

use crate::app::{app_mut, is_installed, App, MAX_TASK_CHARS};
use crate::gfx::wide;
use crate::theme::{cref, GLASS};
use crate::{EDIT_ID, WM_TRAYMSG};

const EN_CHANGE: u32 = 0x0300;
const SRCCOPY: u32 = 0x00CC0020;

fn xy_from_lparam(lparam: LPARAM) -> (i32, i32) {
    (
        (lparam & 0xffff) as u16 as i16 as i32,
        ((lparam >> 16) & 0xffff) as u16 as i16 as i32,
    )
}

fn wheel_delta(wparam: WPARAM) -> i32 {
    (((wparam >> 16) & 0xffff) as u16 as i16) as i32
}

fn ctrl_pressed(wparam: WPARAM) -> bool {
    // 滚轮消息的 MK_CONTROL 标志，加上实时的 Ctrl 键状态。
    (wparam & 0x0008) != 0
        || unsafe { GetAsyncKeyState(VK_CONTROL as i32) < 0 }
        || unsafe { GetKeyState(VK_CONTROL as i32) < 0 }
}

pub unsafe extern "system" fn wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if !is_installed() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let app = app_mut();

    // 资源管理器重启后托盘图标会丢，收到 TaskbarCreated 时补回来。
    if app.taskbar_created_msg != 0 && msg == app.taskbar_created_msg {
        app.tray_added = false;
        app.refresh_tray();
        InvalidateRect(hwnd, null(), 0);
        return 0;
    }

    if msg == WM_TRAYMSG {
        match (lparam & 0xffff) as u32 {
            WM_LBUTTONUP => app.show_main(),
            WM_RBUTTONUP => app.show_tray_menu(),
            _ => {}
        }
        return 0;
    }

    match msg {
        WM_CREATE => {
            app.hwnd = hwnd;
            // 分层玻璃窗口必须把自己排除在桌面截图之外，否则会无限捕捉自己的画面。
            crate::glass::prepare(hwnd);
            // 若上次只写入了副本，启动时立即尝试同步。
            app.save();
            let hinst = GetModuleHandleW(null());
            let edit = CreateWindowExW(
                0,
                wide("EDIT").as_ptr(),
                wide("").as_ptr(),
                WS_CHILD
                    | ES_LEFT as u32
                    | ES_MULTILINE as u32
                    | ES_AUTOVSCROLL as u32
                    | ES_WANTRETURN as u32
                    | ES_NOHIDESEL as u32,
                0,
                0,
                10,
                10,
                hwnd,
                EDIT_ID as *mut c_void,
                hinst,
                null(),
            );
            app.edit = edit;
            if !edit.is_null() {
                // 保留原生 EDIT 的键盘、输入法和选区行为；透明重绘让父窗口的玻璃垫在文字
                // 下面，文字变化时也不会留下旧输入框的底色或残影。
                SetWindowLongPtrW(
                    edit,
                    GWL_EXSTYLE,
                    GetWindowLongPtrW(edit, GWL_EXSTYLE) | WS_EX_TRANSPARENT as isize,
                );
                SendMessageW(edit, WM_SETFONT, app.font_edit as usize, 1);
                SendMessageW(edit, EM_SETLIMITTEXT, MAX_TASK_CHARS, 0);
                SendMessageW(
                    edit,
                    EM_SETMARGINS,
                    (EC_LEFTMARGIN | EC_RIGHTMARGIN) as usize,
                    0,
                );
                app.edit_old_proc =
                    SetWindowLongPtrW(edit, GWLP_WNDPROC, edit_proc as *const () as usize as isize);
            }
            app.position_edit();
            app.rebuild_heights();
            app.scroll = 0;
            crate::glass::sync_polling(app, true);
            0
        }
        WM_SYSCOMMAND if (wparam as u32 & 0xfff0) == SC_MINIMIZE => {
            app.hide_to_tray();
            0
        }
        WM_SIZE if wparam as u32 == SIZE_MINIMIZED => {
            // 直接调用系统最小化时也收进托盘，不能用最小化尺寸覆盖布局。
            app.hide_to_tray();
            0
        }
        WM_SIZE => {
            let mut rc = RECT::default();
            GetClientRect(hwnd, &mut rc);
            if rc.right > 0 && rc.bottom > 0 {
                app.width = rc.right;
                app.height = rc.bottom;
            }
            if app.resizing && crate::glass::frost::ready() {
                // 整段拉伸共用同一张缩略图。编辑框、文字折行与滚动边界留到松手时更新。
                InvalidateRect(hwnd, null(), 0);
                return 0;
            }
            app.position_edit();
            app.sync_edit_window();
            app.scroll = app.scroll.min(app.max_scroll());
            // 只有宽度影响折行；只改高度时不必重新排版。
            if app.needs_relayout() {
                app.rebuild_heights();
            }
            InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut rc = RECT::default();
            GetClientRect(hwnd, &mut rc);
            if app.resizing && crate::glass::frost::ready() {
                if crate::glass::frost::present(app, rc.right, rc.bottom) {
                    EndPaint(hwnd, &ps);
                    return 0;
                }
                // 无法分配或提交预览时恢复实时绘制。
                crate::glass::frost::end();
                app.relayout_after_resize();
            }
            // 状态变化先对齐到动画，再按当前进度绘制；有过渡在进行时启动帧定时器。
            app.sync_motion();
            let (w, h) = (rc.right.max(1), rc.bottom.max(1));
            // 真正的逐像素透明：合成结果由 UpdateLayeredWindow 整窗提交给 DWM。
            // 若连兜底位图都无法提交，才退回旧的内存位图 + BitBlt 路径。
            if !crate::glass::present(app, w, h) {
                let mem = app.back_buffer(hdc, w, h);
                let target = if mem.is_null() { hdc } else { mem };
                app.paint(target);
                #[cfg(debug_assertions)]
                if crate::debug::dump_requested() {
                    let bmp = app.buf_bmp;
                    crate::debug::dump(app, mem, bmp, rc.right, rc.bottom);
                }
                if !mem.is_null() {
                    BitBlt(hdc, 0, 0, rc.right, rc.bottom, mem, 0, 0, SRCCOPY);
                }
            }
            EndPaint(hwnd, &ps);
            0
        }
        WM_TIMER => {
            match wparam {
                crate::glass::POLL_TIMER_ID => {
                    if crate::glass::poll(app) {
                        InvalidateRect(hwnd, null(), 0);
                    }
                }
                crate::tray::TRAY_RETRY_TIMER => {
                    if !app.tray_added {
                        app.refresh_tray();
                    }
                }
                crate::app::SAVE_TIMER_ID => app.save(),
                crate::motion::TOAST_TIMER_ID => app.expire_toast(),
                crate::motion::SCROLL_TIMER_ID => app.end_scroll_linger(),
                _ => app.tick_motion(),
            }
            0
        }
        windows_sys::Win32::UI::WindowsAndMessaging::WM_SETTINGCHANGE
        | windows_sys::Win32::UI::WindowsAndMessaging::WM_THEMECHANGED => {
            app.finish_resize();
            app.change_appearance(usize::MAX);
            0
        }
        WM_MOVE | WM_DISPLAYCHANGE => {
            if msg == WM_DISPLAYCHANGE {
                app.finish_resize();
                crate::glass::shutdown();
            }
            InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_MEASUREITEM if wparam == 0 && lparam != 0 => {
            let m = &mut *(lparam as *mut windows_sys::Win32::UI::Controls::MEASUREITEMSTRUCT);
            m.itemWidth = app.s(116) as u32;
            m.itemHeight = app.s(44) as u32;
            1
        }
        WM_DRAWITEM if wparam == 0 && lparam != 0 => {
            app.draw_tray_item(
                &*(lparam as *const windows_sys::Win32::UI::Controls::DRAWITEMSTRUCT),
            );
            1
        }
        WM_ERASEBKGND => 1,
        WM_CTLCOLOREDIT => {
            let hdc = wparam as _;
            SetTextColor(hdc, cref(app.appearance.palette.text));
            if crate::glass::usable() {
                // 输入框完全透出父窗口的玻璃；只绘制文字、选区和闪烁的光标。
                SetBkColor(hdc, cref(crate::glass::INPUT_BG));
                SetBkMode(hdc, TRANSPARENT as i32);
                GetStockObject(HOLLOW_BRUSH) as LRESULT
            } else {
                // D3D 不可用时回到原版的外观。
                SetBkColor(hdc, cref(GLASS));
                app.input_brush as LRESULT
            }
        }
        WM_COMMAND => {
            let id = wparam & 0xffff;
            let code = ((wparam >> 16) & 0xffff) as u32;
            if id == EDIT_ID && code == EN_CHANGE {
                app.edit_changed();
            }
            0
        }
        WM_ACTIVATE => {
            let active = wparam & 0xffff != 0;
            let result = DefWindowProcW(hwnd, msg, wparam, lparam);
            if app.composer.open {
                if active && wparam >> 16 == 0 {
                    SetFocus(app.edit);
                } else if !active
                    && app.composer.editing.is_none()
                    && !app.composer.has_draft
                    && !app.composer.composing
                {
                    app.dismiss_input();
                }
            }
            result
        }
        WM_MOUSEMOVE => {
            if app.resizing {
                let mut pt = POINT::default();
                GetCursorPos(&mut pt);
                let nw =
                    (app.resize_start_w + pt.x - app.resize_start_cursor.x).max(app.min_width());
                let nh =
                    (app.resize_start_h + pt.y - app.resize_start_cursor.y).max(app.min_height());
                if (nw, nh) == (app.width, app.height) {
                    return 0;
                }
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    0,
                    0,
                    nw,
                    nh,
                    SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
                if crate::glass::frost::ready() {
                    windows_sys::Win32::Graphics::Gdi::UpdateWindow(hwnd);
                }
                return 0;
            }
            let (x, y) = xy_from_lparam(lparam);
            if app.active_slider().is_some() {
                app.move_slider(x);
                return 0;
            }
            if app.drag_pending.is_some() {
                if !app.drag_active {
                    let dx = (x - app.drag_start.x).abs();
                    let dy = (y - app.drag_start.y).abs();
                    if dx > app.s(6) || dy > app.s(6) {
                        app.drag_active = true;
                        app.hover_delete = false;
                        app.hover_toggle = false;
                    }
                }
                if app.drag_active {
                    // 拖到列表上下边缘附近时自动滚动。
                    let margin = app.s(28);
                    if y < app.list_top() + margin {
                        app.scroll = (app.scroll - app.s(8)).max(0);
                    } else if y > app.list_bottom() - margin {
                        app.scroll = (app.scroll + app.s(8)).min(app.max_scroll());
                    }
                    app.drag_target = Some(app.drag_insert_target(y));
                    app.hover_row = app.drag_pending;
                    app.hover_delete = false;
                    app.hover_toggle = false;
                    InvalidateRect(hwnd, null(), 0);
                }
                return 0;
            }
            if app.menu.is_some() {
                let new_hover = app.menu_item_at(x, y);
                if app.menu.as_ref().and_then(|m| m.hover) != new_hover {
                    if let Some(menu) = app.menu.as_mut() {
                        menu.hover = new_hover;
                    }
                    InvalidateRect(hwnd, null(), 0);
                }
                return 0;
            }
            if !app.tracking_leave {
                App::track_leave(hwnd, &mut app.tracking_leave);
            }
            if !app.composer.open && app.update_hover(x, y) {
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WM_MOUSELEAVE => {
            app.tracking_leave = false;
            if app.active_slider().is_some() {
                return 0;
            }
            if app.menu.is_some() {
                if let Some(menu) = app.menu.as_mut() {
                    menu.hover = None;
                }
                InvalidateRect(hwnd, null(), 0);
                return 0;
            }
            app.clear_hover();
            InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_LBUTTONDOWN => {
            let (x, y) = xy_from_lparam(lparam);
            // 菜单正在淡出时再来一次点击：直接把菜单撤掉，这次点击照常处理。
            if app.menu.as_ref().is_some_and(|m| m.closing) {
                app.menu = None;
            }
            if app.menu.is_some() {
                if app.active_slider().is_none() {
                    match app.menu_item_at(x, y) {
                        Some(item @ 3..=6) => app.start_slider(item, x, y),
                        item => app.choose_menu(item),
                    }
                }
                return 0;
            }
            if app.toast_shown() && App::point_in(&app.toast_rect(), x, y) {
                if App::point_in(&app.undo_rect(), x, y) {
                    app.undo_delete();
                }
                return 0;
            }
            if App::point_in(&app.resize_grip_rect(), x, y) {
                app.resizing = true;
                app.resize_start_w = app.width;
                app.resize_start_h = app.height;
                GetCursorPos(&mut app.resize_start_cursor);
                SetCapture(hwnd);
                crate::glass::frost::begin(app);
                InvalidateRect(hwnd, null(), 0);
                return 0;
            }
            if app.composer.open {
                if App::point_in(&app.add_button_rect(), x, y) {
                    app.dismiss_input();
                } else if App::point_in(&app.submit_rect(), x, y) {
                    if app.composer.has_draft {
                        app.add_current();
                    }
                    if app.composer.open {
                        SetFocus(app.edit);
                    }
                } else if App::point_in(&app.input_rect(), x, y) {
                    SetFocus(app.edit);
                } else {
                    // 修改正文时要求显式提交或取消，避免点到列表丢失修改。
                    if app.composer.editing.is_some() {
                        SetFocus(app.edit);
                    } else {
                        app.dismiss_input();
                    }
                }
                return 0;
            }
            if App::point_in(&app.more_rect(), x, y) {
                let btn = app.more_rect();
                app.open_menu(
                    app.width - app.menu_size().0 - app.s(16),
                    btn.bottom + app.s(6),
                );
                return 0;
            }
            if app.new_note_at(x, y) {
                app.focus_input();
                return 0;
            }
            if let Some(tr) = app.completed_toggle_rect() {
                if App::point_in(&tr, x, y) {
                    app.toggle_completed_expanded();
                    SetFocus(hwnd);
                    InvalidateRect(hwnd, null(), 0);
                    return 0;
                }
            }
            if let Some(idx) = app.row_at(x, y) {
                let row_y = app.row_top(idx);
                SetFocus(hwnd);
                if App::point_in(&app.toggle_rect(row_y), x, y) {
                    app.toggle(idx);
                } else if App::point_in(&app.delete_rect(row_y), x, y) {
                    app.delete_pending = Some(idx);
                    app.update_hover(x, y);
                    SetCapture(hwnd);
                } else if app.tasks[idx].done {
                    app.edit_note(idx);
                } else {
                    app.drag_pending = Some(idx);
                    app.drag_active = false;
                    app.drag_target = Some(idx);
                    app.drag_start = POINT { x, y };
                    SetCapture(hwnd);
                }
                InvalidateRect(hwnd, null(), 0);
                return 0;
            }
            // 没有标题栏：按住空白处拖动便签。
            SetFocus(hwnd);
            ReleaseCapture();
            SendMessageW(hwnd, WM_NCLBUTTONDOWN, HTCAPTION as usize, 0);
            0
        }
        WM_LBUTTONUP if app.active_slider().is_some() => {
            app.move_slider(xy_from_lparam(lparam).0);
            app.finish_slider(false);
            0
        }
        windows_sys::Win32::UI::WindowsAndMessaging::WM_CANCELMODE
            if app.active_slider().is_some() =>
        {
            app.finish_slider(true);
            0
        }
        WM_LBUTTONUP => {
            if let Some(idx) = app.delete_pending.take() {
                let (x, y) = xy_from_lparam(lparam);
                ReleaseCapture();
                if app.row_at(x, y) == Some(idx)
                    && App::point_in(&app.delete_rect(app.row_top(idx)), x, y)
                {
                    app.remove(idx);
                }
            } else if app.drag_pending.is_some() {
                app.end_drag();
            } else {
                app.finish_resize();
            }
            0
        }
        WM_CAPTURECHANGED => {
            app.finish_slider(false);
            app.delete_pending = None;
            app.cancel_drag();
            app.finish_resize();
            0
        }
        WM_RBUTTONUP => {
            if app.resizing
                || app.composer.editing.is_some()
                || app.delete_pending.is_some()
                || app.drag_pending.is_some()
            {
                return 0;
            }
            app.dismiss_input();
            let (x, y) = xy_from_lparam(lparam);
            if app.menu.is_some() {
                app.close_menu();
            } else {
                app.open_menu(x, y);
            }
            0
        }
        WM_MOUSEWHEEL if app.resizing || app.active_slider().is_some() => 0,
        WM_MOUSEWHEEL => {
            if app.menu.is_some() {
                app.close_menu();
            }
            let delta = wheel_delta(wparam);
            if ctrl_pressed(wparam) {
                app.zoom_by(delta);
                return 0;
            }
            let max = app.max_scroll();
            if max > 0 {
                let step = app.s(56);
                app.scroll = (app.scroll - delta * step / 120).clamp(0, max);
                app.hover_row = None;
                app.hover_delete = false;
                app.hover_toggle = false;
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WM_SETCURSOR => {
            let hit = (lparam & 0xffff) as u32;
            if hit == HTCLIENT {
                let mut pt = POINT::default();
                GetCursorPos(&mut pt);
                ScreenToClient(hwnd, &mut pt);
                let cursor = if App::point_in(&app.resize_grip_rect(), pt.x, pt.y) {
                    IDC_SIZENWSE
                } else if app.drag_active {
                    IDC_SIZENS
                } else if app.menu.is_some() {
                    if app.menu_item_at(pt.x, pt.y).is_some() {
                        IDC_HAND
                    } else {
                        return DefWindowProcW(hwnd, msg, wparam, lparam);
                    }
                } else if app.composer.open {
                    if App::point_in(&app.add_button_rect(), pt.x, pt.y)
                        || (app.composer.has_draft && App::point_in(&app.submit_rect(), pt.x, pt.y))
                    {
                        IDC_HAND
                    } else if App::point_in(&app.editor_rect(), pt.x, pt.y) {
                        IDC_IBEAM
                    } else {
                        IDC_ARROW
                    }
                } else if App::point_in(&app.more_rect(), pt.x, pt.y)
                    || app.new_note_at(pt.x, pt.y)
                    || (app.toast_shown() && App::point_in(&app.undo_rect(), pt.x, pt.y))
                    || app
                        .completed_toggle_rect()
                        .is_some_and(|r| App::point_in(&r, pt.x, pt.y))
                    || app.row_at(pt.x, pt.y).is_some()
                {
                    IDC_HAND
                } else {
                    return DefWindowProcW(hwnd, msg, wparam, lparam);
                };
                SetCursor(LoadCursorW(null_mut(), cursor));
                return 1;
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_KEYDOWN => {
            use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
                VK_DELETE, VK_DOWN, VK_END, VK_F2, VK_HOME, VK_LEFT, VK_RIGHT, VK_SPACE, VK_UP,
            };
            let key = wparam as u16;
            if app.active_slider().is_some() {
                if key == VK_ESCAPE {
                    app.finish_slider(true);
                }
                return 0;
            }
            if app.resizing {
                if key == VK_ESCAPE {
                    app.finish_resize();
                }
                return 0;
            }
            if app.delete_pending.is_some() {
                if key == VK_ESCAPE {
                    app.delete_pending = None;
                    ReleaseCapture();
                }
                return 0;
            }
            if app.drag_pending.is_some() {
                if key == VK_ESCAPE {
                    app.cancel_drag();
                }
                return 0;
            }
            if !app.composer.open && key == windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_APPS
            {
                let btn = app.more_rect();
                app.open_menu(
                    app.width - app.menu_size().0 - app.s(16),
                    btn.bottom + app.s(6),
                );
                return 0;
            }
            if let Some(menu) = app.menu.as_mut().filter(|m| !m.closing) {
                let count = crate::app::MENU_ITEMS.len();
                match key {
                    VK_LEFT | VK_RIGHT | VK_HOME | VK_END => {
                        if let Some(item @ 3..=6) = menu.hover {
                            let level = app.slider_level(item);
                            let max = app.slider_track(item).max;
                            let value = match key {
                                VK_HOME => 0,
                                VK_END => max,
                                VK_LEFT => level.saturating_sub(1),
                                _ => (level + 1).min(max),
                            };
                            app.key_slider(item, value);
                        }
                        return 0;
                    }
                    VK_UP | VK_DOWN => {
                        let down = key == VK_DOWN;
                        menu.hover = Some(match menu.hover {
                            Some(i) if down => (i + 1) % count,
                            Some(i) => (i + count - 1) % count,
                            None if down => 0,
                            None => count - 1,
                        });
                        InvalidateRect(hwnd, null(), 0);
                        return 0;
                    }
                    VK_RETURN | VK_SPACE => {
                        let pick = menu.hover;
                        app.choose_menu(pick);
                        return 0;
                    }
                    _ => {}
                }
            } else if !app.composer.open {
                if wparam == b'Z' as usize && ctrl_pressed(0) {
                    app.undo_delete();
                    return 0;
                }
                if matches!(key, VK_UP | VK_DOWN) {
                    app.select_row(key == VK_DOWN);
                    return 0;
                }
                if let Some(i) = app.selected {
                    match key {
                        VK_SPACE => {
                            app.toggle(i);
                            return 0;
                        }
                        VK_RETURN | VK_F2 => {
                            app.edit_note(i);
                            return 0;
                        }
                        VK_DELETE => {
                            app.remove(i);
                            return 0;
                        }
                        _ => {}
                    }
                }
            }
            if wparam == b'N' as usize && ctrl_pressed(0) {
                app.close_menu();
                app.focus_input();
                return 0;
            }
            if wparam == VK_PRIOR as usize || wparam == VK_NEXT as usize {
                if app.menu.is_some() {
                    app.close_menu();
                }
                app.scroll_to(wparam == VK_PRIOR as usize);
                0
            } else if app.menu.is_some() && wparam == VK_ESCAPE as usize {
                app.close_menu();
                0
            } else if wparam == VK_ESCAPE as usize {
                if app.composer.open {
                    app.dismiss_input();
                } else {
                    app.hide_to_tray();
                }
                0
            } else {
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
        }
        WM_NCLBUTTONDBLCLK => {
            // 双击空白处拖动时不最大化。
            if wparam as u32 == HTCAPTION {
                0
            } else {
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
        }
        WM_CLOSE => {
            // Alt+F4 / 关闭按钮都只收进托盘；真正退出走托盘菜单。
            app.hide_to_tray();
            0
        }
        WM_DESTROY => {
            crate::glass::frost::end();
            app.save();
            app.save_pos();
            app.remove_tray_icon();
            app.shutdown_motion();
            app.free_back_buffer();
            crate::glass::shutdown();
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// 输入法组合期间由原生 EDIT 处理选词键。平时 Enter 提交，Ctrl+Enter 换行，Esc 保留草稿并收起。
unsafe extern "system" fn edit_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if !is_installed() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let app = app_mut();
    if app.menu.is_some() {
        if msg == WM_KEYDOWN && wparam == VK_ESCAPE as usize {
            app.close_menu();
            return 0;
        }
        if msg == WM_LBUTTONDOWN || msg == WM_RBUTTONDOWN {
            app.close_menu();
        }
    }
    if msg == WM_IME_STARTCOMPOSITION {
        app.composer.composing = true;
        app.anim_input.snap(1.);
        app.sync_edit_window();
        InvalidateRect(hwnd, null(), 1);
        InvalidateRect(app.hwnd, null(), 0);
    }
    if msg == WM_IME_ENDCOMPOSITION {
        app.composer.composing = false;
        InvalidateRect(hwnd, null(), 1);
        InvalidateRect(app.hwnd, null(), 0);
    }
    if msg == WM_KEYDOWN && !app.composer.composing {
        if wparam == b'A' as usize && ctrl_pressed(0) {
            SendMessageW(hwnd, windows_sys::Win32::UI::Controls::EM_SETSEL, 0, -1);
            InvalidateRect(app.hwnd, null(), 0);
            return 0;
        }
        if wparam == b'N' as usize && ctrl_pressed(0) {
            return 0;
        }
        if wparam == VK_PRIOR as usize || wparam == VK_NEXT as usize {
            if app.menu.is_some() {
                app.close_menu();
            }
            app.scroll_to(wparam == VK_PRIOR as usize);
            return 0;
        }
        if wparam == VK_RETURN as usize {
            if ctrl_pressed(0) || GetKeyState(0x10) < 0 {
                // Ctrl+Enter 插入换行，不提交。
                let newline = wide("\r\n");
                SendMessageW(hwnd, EM_REPLACESEL, 1, newline.as_ptr() as isize);
            } else {
                // 普通 Enter 直接加入便签列表。
                app.add_current();
            }
            return 0;
        }
        if wparam == VK_ESCAPE as usize {
            app.dismiss_input();
            return 0;
        }
    }
    if msg == WM_MOUSEWHEEL && ctrl_pressed(wparam) {
        app.zoom_by(wheel_delta(wparam));
        return 0;
    }
    // 屏蔽回车/ESC 的字符消息，避免系统提示音或额外换行。
    if msg == WM_CHAR && !app.composer.composing && matches!(wparam, 1 | 10 | 13 | 14 | 27) {
        return 0;
    }
    if msg == WM_SETFOCUS || msg == WM_KILLFOCUS {
        InvalidateRect(hwnd, null(), 1);
        InvalidateRect(app.hwnd, null(), 0);
    }
    let result = if app.edit_old_proc != 0 {
        let old: windows_sys::Win32::UI::WindowsAndMessaging::WNDPROC =
            std::mem::transmute(app.edit_old_proc);
        if let Some(f) = old {
            f(hwnd, msg, wparam, lparam)
        } else {
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
    } else {
        DefWindowProcW(hwnd, msg, wparam, lparam)
    };
    // 多行 EDIT 接收 WM_SETTEXT 时不会发送 EN_CHANGE，提交后须同步清除草稿状态和行高。
    if msg == windows_sys::Win32::UI::WindowsAndMessaging::WM_SETTEXT && result != 0 {
        app.edit_changed();
    }
    if msg == WM_PAINT {
        app.paint_edit_watermark(hwnd);
    }
    // 分层窗口的文字由父窗口统一绘制。原生 EDIT 处理键、鼠标和输入法之后通知父
    // 窗口重画，这样移动插入符、扩选、内联组字都能立刻反映到玻璃上。
    if app.composer.open
        && matches!(
            msg,
            WM_KEYDOWN
                | WM_KEYUP
                | WM_CHAR
                | WM_LBUTTONDOWN
                | WM_LBUTTONUP
                | WM_MOUSEMOVE
                | WM_IME_COMPOSITION
        )
    {
        InvalidateRect(app.hwnd, null(), 0);
    }
    result
}
