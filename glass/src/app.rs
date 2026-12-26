//! 应用状态：便签列表、布局度量、拖动 / 悬停 / 菜单等交互状态，以及保存。
//!
//! 窗口过程在 `wndproc.rs`，绘制在 `paint.rs`，输入框在 `input.rs`，托盘在 `tray.rs`。

use std::fs;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicPtr, Ordering};
use std::time::Instant;

use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleBitmap, CreateCompatibleDC, CreateSolidBrush, DeleteDC, DeleteObject,
    InvalidateRect, SelectObject, HBITMAP, HBRUSH, HDC, HFONT, HGDIOBJ,
};
use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetFocus};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, GetWindowRect, KillTimer, SetTimer, SetWindowTextW, SystemParametersInfoW,
    SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SPI_GETWORKAREA,
};

use crate::gfx::{font_face, make_font, wide};
use crate::model::{decode_tasks, encode_tasks, sort_tasks, Stamp, Task};
use crate::motion::{system_animations_enabled, Anim, TOAST_LINGER_MS, TOAST_TIMER_ID};
use crate::storage::{load_window_state, Paths};
use crate::theme::{cref, GLASS};

pub const SAVE_TIMER_ID: usize = 4;
const SAVE_RETRY_MS: u32 = 10_000;

/// 单条便签的最大字符数。
pub const MAX_TASK_CHARS: usize = 1200;
pub const FONT_DEFAULT: i32 = 17;
pub const FONT_MIN: i32 = 11;
pub const FONT_MAX: i32 = 20;
pub const FONT_WEIGHT_DEFAULT: i32 = 500;
pub const FONT_WEIGHTS: [i32; 5] = [300, 400, 500, 600, 700];

pub fn font_weight_name(weight: i32) -> &'static str {
    match weight {
        300 => "细",
        400 => "常规",
        500 => "中等",
        600 => "半粗",
        700 => "粗",
        _ => "中等",
    }
}

/// 窗口内右键菜单的条目，顺序与绘制、点击判断一致。
pub const MENU_ITEMS: [&str; 8] = [
    "隐藏到托盘",
    "外观",
    "玻璃",
    "透明度",
    "磨砂度",
    "字重",
    "字号",
    "退出",
];

static APP: AtomicPtr<App> = AtomicPtr::new(std::ptr::null_mut());

/// 登记唯一的应用实例（`App` 以 `Box` 放在堆上，进程存续期间不释放）。
pub fn install(app: &mut App) {
    APP.store(app as *mut App, Ordering::Relaxed);
}

pub fn is_installed() -> bool {
    !APP.load(Ordering::Relaxed).is_null()
}

/// 取得应用实例。
///
/// # Safety
///
/// 只能在唯一的界面线程上调用。Win32 调用（`ShowWindow`、`SetFocus`、`SendMessage` 等）会同步
/// 重入窗口过程，届时会再次取得实例；重入期间不得让外层调用依赖“某个字段在这段时间内不变”，
/// 需要在调用返回后重新读取状态。
#[must_use]
pub unsafe fn app_mut() -> &'static mut App {
    &mut *APP.load(Ordering::Relaxed)
}

#[derive(Clone, Copy)]
pub struct SliderDrag {
    pub item: usize,
    start: u8,
    offset: i32,
    scroll: i32,
}

#[derive(Clone, Copy)]
pub struct SliderTrack {
    pub left: i32,
    pub right: i32,
    pub y: i32,
    pub radius: i32,
    pub max: u8,
}

impl SliderTrack {
    pub fn x(self, value: u8) -> i32 {
        let max = i32::from(self.max);
        self.left + ((self.right - self.left) * i32::from(value.min(self.max)) + max / 2) / max
    }
    fn value(self, x: i32) -> u8 {
        let width = (self.right - self.left).max(1);
        (((x - self.left).clamp(0, width) * i32::from(self.max) + width / 2) / width) as u8
    }
}

#[derive(Clone, Copy)]
pub struct MenuState {
    pub slider: Option<SliderDrag>,
    pub rect: RECT,
    pub hover: Option<usize>,
    /// 正在淡出：不再响应悬停和点击。
    pub closing: bool,
}

/// 刚删除、还可以撤销的一条便签：`at` 是它原来的位置。
#[derive(Clone)]
pub struct Deleted {
    pub at: usize,
    pub task: Task,
}

pub struct App {
    pub hwnd: HWND,
    pub edit: HWND,
    pub edit_old_proc: isize,
    pub tasks: Vec<Task>,
    pub appearance: crate::theme::Appearance,
    pub selected: Option<usize>,
    pub layout: Vec<crate::layout::MeasuredRow>,
    pub font_title: HFONT,
    pub dirty: bool,
    /// 标记本次会话写入或恢复的待同步副本。
    has_pending: bool,
    pub save_warning: Option<&'static str>,
    pub dpi: i32,
    pub font_size: i32,
    pub font_weight: i32,
    pub width: i32,
    pub height: i32,
    pub scroll: i32,
    pub hover_row: Option<usize>,
    pub hover_delete: bool,
    pub hover_toggle: bool,
    pub tracking_leave: bool,
    pub delete_pending: Option<usize>,
    pub drag_pending: Option<usize>,
    pub drag_active: bool,
    pub drag_start: POINT,
    pub drag_target: Option<usize>,
    pub completed_expanded: bool,
    pub menu: Option<MenuState>,
    pub resizing: bool,
    pub resize_start_cursor: POINT,
    pub resize_start_w: i32,
    pub resize_start_h: i32,
    pub paths: Paths,
    pub font_task: HFONT,
    pub font_done: HFONT,
    pub font_small: HFONT,
    pub font_summary: HFONT,
    pub font_edit: HFONT,
    pub font_menu: HFONT,
    pub font_value: HFONT,
    pub font_section: HFONT,
    pub input_brush: HBRUSH,
    pub glass_input_brush: HBRUSH,
    pub composer: crate::input::Composer,
    pub anim_height: Anim,
    pub tray_added: bool,
    pub taskbar_created_msg: u32,
    /// 上次折行时的窗口宽度；宽度没变就不必重新折行。
    pub layout_width: i32,
    /// 上一次成功保存的内容，用来生成 `notes.bak`（不再每次回读文件）。
    pub saved_content: Vec<u8>,
    /// 复用的后备缓冲区。
    pub buf_dc: HDC,
    pub buf_bmp: HBITMAP,
    pub buf_old: HGDIOBJ,
    pub buf_w: i32,
    pub buf_h: i32,
    // ── 动画（见 `motion.rs`） ───────────────────────────────────────────────
    /// 输入条的显示进度。
    pub anim_input: Anim,
    /// 右键菜单的不透明度。
    pub anim_menu: Anim,
    /// 输入框焦点环。
    pub anim_focus: Anim,
    /// 行悬停高亮；`hover_fx_row` 是正在淡入 / 淡出的那一行。
    pub anim_hover: Anim,
    pub hover_fx_row: Option<usize>,
    /// 已完成组的展开进度和箭头转向。
    pub anim_expand: Anim,
    pub anim_chevron: Anim,
    /// 滚动条的显示进度。
    pub anim_scrollbar: Anim,
    pub scroll_seen: i32,
    pub scrollbar_until: Option<Instant>,
    // ── 删除后的“撤销”提示条 ────────────────────────────────────────────────
    /// 刚删除、还能撤销的便签；为 `None` 时提示条不显示。
    pub deleted: Option<Deleted>,
    /// 提示条的显示进度。
    pub anim_toast: Anim,
    /// 提示条自动消失用的定时器是否开着。
    pub toast_on: bool,
    /// 系统关闭了“显示动画”时为真：所有过渡直接到位。
    pub reduce_motion: bool,
    pub timer_on: bool,
    pub last_tick: Option<Instant>,
}

impl App {
    /// 创建应用状态，同时返回窗口初始位置 `(x, y)`。
    pub unsafe fn new(paths: Paths) -> (Box<App>, i32, i32) {
        Self::at_dpi(paths, GetDpiForSystem().max(96) as i32)
    }

    pub(crate) unsafe fn at_dpi(paths: Paths, dpi: i32) -> (Box<App>, i32, i32) {
        let scale = |v: i32| ((v as f32) * (dpi as f32) / 96.0).round() as i32;
        let mut width = scale(380);
        let mut height = scale(526);
        let saved = load_window_state(&paths.window_state);
        if let Some(state) = &saved {
            if let Some(w) = state.width {
                width = w.clamp(scale(300), scale(900));
            }
            if let Some(h) = state.height {
                height = h.clamp(scale(360), scale(900));
            }
        }
        let font_size = saved
            .and_then(|s| s.font_size)
            .unwrap_or(FONT_DEFAULT)
            .clamp(FONT_MIN, FONT_MAX);
        let font_weight = saved
            .and_then(|s| s.font_weight)
            .filter(|w| FONT_WEIGHTS.contains(w))
            .unwrap_or(FONT_WEIGHT_DEFAULT);

        let (mut x, mut y) = (80, 80);
        let mut work = RECT::default();
        if SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            &mut work as *mut _ as *mut core::ffi::c_void,
            0,
        ) != 0
        {
            x = work.right - width - scale(28);
            y = work.top + scale(40);
        }
        if let Some((sx, sy)) = saved.map(|s| (s.x, s.y)) {
            // 多显示器：允许记忆位置落在任意一块屏幕上，只把完全跑丢的窗口拉回来。
            let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
            let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(width + 16);
            let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(height + 16);
            let max_x = vx + vw - width - 8;
            let max_y = vy + vh - height - 8;
            x = sx.clamp(vx + 8, max_x.max(vx + 8));
            y = sy.clamp(vy + 8, max_y.max(vy + 8));
        }

        let saved_content = paths.load_content();
        let pending = paths.load_pending(&saved_content);
        let mut tasks = decode_tasks(pending.as_deref().unwrap_or(&saved_content));
        sort_tasks(&mut tasks);

        let app = Box::new(App {
            hwnd: null_mut(),
            edit: null_mut(),
            edit_old_proc: 0,
            tasks,
            appearance: crate::theme::Appearance::load(
                &paths.window_state.with_file_name("appearance.txt"),
            ),
            selected: None,
            layout: Vec::new(),
            font_title: make_font(28, 700, dpi, font_face()),
            dirty: pending.is_some(),
            save_warning: pending.as_ref().map(|_| "已存副本"),
            has_pending: pending.is_some(),
            dpi,
            font_size,
            font_weight,
            width,
            height,
            scroll: 0,
            hover_row: None,
            hover_delete: false,
            hover_toggle: false,
            tracking_leave: false,
            delete_pending: None,
            drag_pending: None,
            drag_active: false,
            drag_start: POINT::default(),
            drag_target: None,
            completed_expanded: true,
            menu: None,
            resizing: false,
            resize_start_cursor: POINT::default(),
            resize_start_w: 0,
            resize_start_h: 0,
            paths,
            font_task: make_font(font_size, font_weight, dpi, font_face()),
            font_done: make_font(font_size, Self::done_weight(font_weight), dpi, font_face()),
            font_small: make_font(Self::small_size_of(font_size), 500, dpi, font_face()),
            font_summary: make_font(15, 500, dpi, font_face()),
            font_menu: make_font(16, 500, dpi, font_face()),
            font_value: make_font(14, 500, dpi, font_face()),
            font_section: make_font(16, 600, dpi, font_face()),
            font_edit: make_font(
                Self::edit_size(font_size),
                Self::edit_weight(font_weight),
                dpi,
                font_face(),
            ),
            input_brush: CreateSolidBrush(cref(GLASS)),
            glass_input_brush: CreateSolidBrush(cref(crate::glass::INPUT_BG)),
            composer: Default::default(),
            anim_height: Anim::fixed(0.),
            tray_added: false,
            taskbar_created_msg: 0,
            layout_width: 0,
            saved_content,
            buf_dc: null_mut(),
            buf_bmp: null_mut(),
            buf_old: null_mut(),
            buf_w: 0,
            buf_h: 0,
            anim_input: Anim::fixed(0.0),
            anim_menu: Anim::fixed(0.0),
            anim_focus: Anim::fixed(0.0),
            anim_hover: Anim::fixed(0.0),
            hover_fx_row: None,
            anim_expand: Anim::fixed(1.0),
            anim_chevron: Anim::fixed(1.0),
            anim_scrollbar: Anim::fixed(0.0),
            scroll_seen: 0,
            scrollbar_until: None,
            deleted: None,
            anim_toast: Anim::fixed(0.0),
            toast_on: false,
            reduce_motion: !system_animations_enabled(),
            timer_on: false,
            last_tick: None,
        });

        (app, x, y)
    }

    /// 把 96 DPI 下的设计尺寸换算成当前缩放下的像素。
    pub fn s(&self, v: i32) -> i32 {
        ((v as f32) * (self.dpi as f32) / 96.0).round() as i32
    }

    /// 同上，但保留小数（线宽、图标尺寸这类不取整更平滑的尺寸）。
    pub fn sf(&self, v: f32) -> f32 {
        v * self.dpi as f32 / 96.0
    }

    pub fn line_step(&self) -> i32 {
        self.s(self.font_size + 7)
    }

    // 输入框和注释设可读下限。菜单和分组标题保持固定，调节时控件不会跳动。
    pub fn edit_size(size: i32) -> i32 {
        size.clamp(16, 20)
    }
    fn edit_weight(weight: i32) -> i32 {
        weight.clamp(500, 600)
    }
    fn done_weight(weight: i32) -> i32 {
        weight.min(500).min((weight - 100).max(400))
    }
    fn small_size_of(size: i32) -> i32 {
        (size - 4).clamp(12, 15)
    }
    pub fn meta_h(&self) -> i32 {
        self.s(Self::small_size_of(self.font_size) + 5)
    }

    pub unsafe fn set_font_size(&mut self, size: i32) {
        self.set_text_style(size.clamp(FONT_MIN, FONT_MAX), self.font_weight);
    }

    pub unsafe fn set_font_weight(&mut self, weight: i32) {
        if FONT_WEIGHTS.contains(&weight) {
            self.set_text_style(self.font_size, weight);
        }
    }

    unsafe fn set_text_style(&mut self, size: i32, weight: i32) {
        if (size, weight) == (self.font_size, self.font_weight) {
            return;
        }
        let old_edit = (
            Self::edit_size(self.font_size),
            Self::edit_weight(self.font_weight),
        );
        let edit = (Self::edit_size(size), Self::edit_weight(weight));
        let old_task = self.font_task;
        let old_done = self.font_done;
        let old_small = self.font_small;
        let old_editor = self.font_edit;
        self.font_size = size;
        self.font_weight = weight;
        self.font_task = make_font(size, weight, self.dpi, font_face());
        self.font_done = make_font(size, Self::done_weight(weight), self.dpi, font_face());
        self.font_small = make_font(Self::small_size_of(size), 500, self.dpi, font_face());
        if old_edit != edit {
            self.font_edit = make_font(edit.0, edit.1, self.dpi, font_face());
            self.refresh_editor_font();
            if !old_editor.is_null() {
                DeleteObject(old_editor);
            }
        }
        for font in [old_task, old_done, old_small] {
            if !font.is_null() {
                DeleteObject(font);
            }
        }
        self.rebuild_heights();
        if !self.hwnd.is_null() {
            InvalidateRect(self.hwnd, null(), 0);
        }
    }

    /// `delta` 为滚轮增量（一格 120）；返回字号是否真的变了。
    pub unsafe fn zoom_by(&mut self, delta: i32) -> bool {
        if delta == 0 {
            return false;
        }
        let steps = if delta > 0 {
            (delta / 120).max(1)
        } else {
            (delta / 120).min(-1)
        };
        let before = self.font_size;
        self.set_font_size(self.font_size + steps);
        if before == self.font_size {
            return false;
        }
        self.save_pos();
        true
    }

    pub unsafe fn scroll_to(&mut self, top: bool) {
        let next = if top { 0 } else { self.max_scroll() };
        if next != self.scroll {
            self.scroll = next;
            self.hover_row = None;
            self.hover_delete = false;
            self.hover_toggle = false;
            InvalidateRect(self.hwnd, null(), 0);
        }
    }

    pub fn clear_drag(&mut self) {
        self.drag_pending = None;
        self.drag_active = false;
        self.drag_target = None;
    }

    pub unsafe fn cancel_drag(&mut self) {
        if self.drag_pending.is_some() {
            self.clear_drag();
            ReleaseCapture();
            InvalidateRect(self.hwnd, null(), 0);
        }
    }

    /// 松开鼠标：没有真正拖动过就当作一次点击（编辑正文），否则落到插入线位置。
    pub unsafe fn end_drag(&mut self) {
        let Some(idx) = self.drag_pending else {
            return;
        };
        let active = self.drag_active;
        let target = self.drag_target.unwrap_or(idx);
        self.selected = None;
        self.clear_drag();
        ReleaseCapture();
        if !active {
            self.edit_note(idx);
            return;
        }
        let Some(task) = self.tasks.get(idx) else {
            return;
        };
        let first_done = self.first_done();
        let (start, end) = if task.done {
            (first_done, self.tasks.len())
        } else {
            (0, first_done)
        };
        let target = target.clamp(start, end);
        if target != idx && target != idx + 1 {
            let measured = self.layout.remove(idx);
            let task = self.tasks.remove(idx);
            let at = if target > idx { target - 1 } else { target };
            self.tasks.insert(at, task);
            self.layout.insert(at, measured);
            self.update_offsets(idx.min(at));
            self.dirty = true;
            self.scroll = self.scroll.min(self.max_scroll());
            self.save();
        }
        self.hover_row = None;
        self.hover_delete = false;
        self.hover_toggle = false;
        InvalidateRect(self.hwnd, null(), 0);
    }

    pub fn can_exit_safely(&self) -> bool {
        !self.dirty
            || (self.has_pending
                && self.paths.load_content() == self.saved_content
                && self.paths.load_pending(&self.saved_content).as_deref()
                    == Some(encode_tasks(&self.tasks).as_bytes()))
    }

    pub fn save(&mut self) {
        if !self.dirty {
            return;
        }
        let out = encode_tasks(&self.tasks).into_bytes();
        let paths = &self.paths;
        let old_warning = self.save_warning;
        let unchanged = out == self.saved_content;
        let synced = unchanged || paths.save_primary(&self.saved_content, &out).is_ok();
        if synced {
            self.saved_content = out;
            self.dirty = false;
            self.save_warning = None;
            if self.has_pending {
                // 撤销到原内容时也要清理副本，否则重启会再次显示已撤销的改动。
                match fs::remove_file(paths.pending_path()) {
                    Err(e) if unchanged && e.kind() != std::io::ErrorKind::NotFound => {
                        self.dirty = true;
                        self.save_warning = Some("副本待清理");
                    }
                    _ => self.has_pending = false,
                }
            }
        } else if (self.has_pending
            && paths.load_pending(&self.saved_content).as_ref() == Some(&out))
            || paths.store_pending(&self.saved_content, &out).is_ok()
        {
            self.has_pending = true;
            self.save_warning = Some("已存副本");
        } else {
            self.save_warning = Some("保存失败");
        }
        if !self.hwnd.is_null() {
            unsafe {
                if self.dirty {
                    SetTimer(self.hwnd, SAVE_TIMER_ID, SAVE_RETRY_MS, None);
                } else {
                    KillTimer(self.hwnd, SAVE_TIMER_ID);
                }
                if self.save_warning != old_warning {
                    InvalidateRect(self.hwnd, null(), 0);
                }
            }
        }
    }

    pub unsafe fn save_pos(&self) {
        if self.hwnd.is_null() {
            return;
        }
        let mut r = RECT::default();
        if GetWindowRect(self.hwnd, &mut r) != 0 && r.left > -20000 && r.top > -20000 {
            let _ = fs::write(
                &self.paths.window_state,
                format!(
                    "{},{},{},{},{},{}",
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    self.font_size,
                    self.font_weight
                ),
            );
        }
    }

    pub unsafe fn change_appearance(&mut self, item: usize) {
        let old = self.appearance;
        let mode = if item == 1 { old.mode.next() } else { old.mode };
        let glass = if item == 2 && !old.high_contrast {
            old.glass.next()
        } else {
            old.glass
        };
        let mut appearance = crate::theme::Appearance::query(mode, glass);
        appearance.transparency = old.transparency;
        appearance.frost = old.frost;
        self.appearance = appearance;
        self.reduce_motion = !system_animations_enabled();
        if matches!(item, 1 | 2) {
            self.save_appearance();
        }
        crate::glass::sync_polling(
            self,
            windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible(self.hwnd) != 0,
        );
        InvalidateRect(self.hwnd, null(), 0);
    }

    pub unsafe fn choose_menu(&mut self, item: Option<usize>) {
        // 允许直接连续切换外观并立即查看选项，不必反复打开菜单。
        if !matches!(item, Some(1..=6)) {
            self.close_menu();
        }
        match item {
            Some(0) => self.hide_to_tray(),
            Some(i @ 1..=2) => self.change_appearance(i),
            Some(7) => self.request_exit(),
            _ => {}
        }
    }

    pub unsafe fn select_row(&mut self, down: bool) {
        let len = if self.completed_expanded {
            self.tasks.len()
        } else {
            self.first_done()
        };
        if len == 0 {
            self.selected = None;
            return;
        }
        let idx = match self.selected {
            Some(i) if down => (i + 1).min(len - 1),
            Some(i) => i.saturating_sub(1).min(len - 1),
            None if down => 0,
            None => len - 1,
        };
        self.selected = Some(idx);
        self.clear_hover();
        let y = self.row_top(idx);
        let low = y + self.layout[idx].height - self.list_bottom();
        let high = y - self.list_top();
        self.scroll = (self.scroll + low.max(0).min(high)).clamp(0, self.max_scroll());
        InvalidateRect(self.hwnd, null(), 0);
    }

    pub fn add_current(&mut self) {
        unsafe {
            if self.composer.composing {
                return;
            }
            let raw = self.edit_text();
            let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
            let trimmed = normalized.trim();
            if trimmed.is_empty() {
                return;
            }
            let spaced = trimmed.replace('\t', "    ");
            if let Some(idx) = self.composer.editing {
                if let Some(task) = self.tasks.get_mut(idx) {
                    if task.text != spaced {
                        task.text = spaced;
                        self.dirty = true;
                        self.rebuild_heights();
                        self.save();
                    }
                }
                self.dismiss_input();
                return;
            }
            let text: String = spaced.chars().take(MAX_TASK_CHARS).collect();
            let at = self.first_done();
            self.tasks.insert(
                at,
                Task {
                    text,
                    done: false,
                    created: Stamp::now(),
                    done_at: None,
                },
            );
            self.measure_inserted(at);
            SetWindowTextW(self.edit, wide("").as_ptr());
            // 只滚动到刚好露出新增便签。长便签优先显示开头。
            let start = self.row_top(at) - self.list_top() - self.s(8);
            let end = self.row_top(at) + self.layout[at].height + self.s(8) - self.list_bottom();
            self.scroll = (self.scroll + end.max(0).min(start)).clamp(0, self.max_scroll());
            InvalidateRect(self.edit, null(), 1);
            SetFocus(self.edit);
            self.save();
            InvalidateRect(self.hwnd, null(), 0);
        }
    }

    pub fn toggle(&mut self, idx: usize) {
        if idx >= self.tasks.len() {
            return;
        }
        self.selected = None;
        let mut task = self.tasks.remove(idx);
        task.done = !task.done;
        task.done_at = if task.done { Some(Stamp::now()) } else { None };
        self.discard_measurement(idx);
        let at = self.insertion_index(&task, usize::MAX);
        self.tasks.insert(at, task);
        unsafe { self.measure_inserted(at) };
        self.scroll = self.scroll.min(self.max_scroll());
        self.hover_row = None;
        self.hover_delete = false;
        self.hover_toggle = false;
        self.save();
        unsafe { InvalidateRect(self.hwnd, null(), 0) };
    }

    /// 删除一条便签。删掉的内容会记下来，在提示条里可以撤销。
    pub fn remove(&mut self, idx: usize) {
        if idx >= self.tasks.len() {
            return;
        }
        self.selected = None;
        let task = self.tasks.remove(idx);
        self.discard_measurement(idx);
        self.clear_hover();
        self.scroll = self.scroll.min(self.max_scroll());
        unsafe { self.show_delete_toast(Deleted { at: idx, task }) };
        self.save();
        unsafe { InvalidateRect(self.hwnd, null(), 0) };
    }

    // ── 删除后的撤销提示 ────────────────────────────────────────────────────
    /// 显示“已删除 · 撤销”提示条，并在几秒后自动消失。
    unsafe fn show_delete_toast(&mut self, deleted: Deleted) {
        self.deleted = Some(deleted);
        // 重复设置会把计时重新从头算，连续删除时提示条不会中途消失。
        if !self.hwnd.is_null() {
            SetTimer(self.hwnd, TOAST_TIMER_ID, TOAST_LINGER_MS, None);
        }
        self.toast_on = true;
    }

    /// 到时间了：提示条淡出。
    pub unsafe fn expire_toast(&mut self) {
        KillTimer(self.hwnd, TOAST_TIMER_ID);
        self.toast_on = false;
        // 隐藏提示后，Ctrl+Z 仍可恢复本次会话最后删除的一项。
        InvalidateRect(self.hwnd, null(), 0);
    }

    /// 把刚删除的便签放回原来的位置。
    pub unsafe fn undo_delete(&mut self) {
        KillTimer(self.hwnd, TOAST_TIMER_ID);
        self.toast_on = false;
        let Some(deleted) = self.deleted.take() else {
            return;
        };
        self.selected = None;
        let at = self.insertion_index(&deleted.task, deleted.at);
        if let Some(idx) = self.composer.editing.as_mut() {
            if at <= *idx {
                *idx += 1;
            }
        }
        self.tasks.insert(at, deleted.task);
        self.measure_inserted(at);
        self.scroll = self.scroll.min(self.max_scroll());
        self.hover_row = None;
        self.hover_delete = false;
        self.hover_toggle = false;
        self.save();
        InvalidateRect(self.hwnd, null(), 0);
    }

    /// 提示条的位置：水平居中，悬在输入条上方。
    pub fn toast_rect(&self) -> RECT {
        let w = self.s(216);
        let h = self.s(44);
        let left = (self.width - w) / 2;
        let bottom = self.list_bottom() - self.s(12);
        RECT {
            left,
            top: bottom - h,
            right: left + w,
            bottom,
        }
    }

    /// 提示条里“撤销”两个字的可点击范围。
    pub fn undo_rect(&self) -> RECT {
        let t = self.toast_rect();
        RECT {
            left: t.right - self.s(16) - self.s(40),
            top: t.top,
            right: t.right - self.s(10),
            bottom: t.bottom,
        }
    }

    /// 提示条是否正在显示（淡入淡出到一半以下时不响应点击）。
    pub fn toast_shown(&self) -> bool {
        self.toast_on && self.deleted.is_some() && self.anim_toast.value() > 0.5
    }

    /// 与窗口等大的内存位图，绘制时复用；尺寸变化时重建。失败时返回空句柄。
    pub unsafe fn back_buffer(&mut self, hdc: HDC, w: i32, h: i32) -> HDC {
        if !self.buf_dc.is_null() && self.buf_w == w && self.buf_h == h {
            return self.buf_dc;
        }
        self.free_back_buffer();
        let dc = CreateCompatibleDC(hdc);
        if dc.is_null() {
            return null_mut();
        }
        let bmp = CreateCompatibleBitmap(hdc, w.max(1), h.max(1));
        let old = SelectObject(dc, bmp);
        if bmp.is_null() || old.is_null() {
            SelectObject(dc, old);
            if !bmp.is_null() {
                DeleteObject(bmp);
            }
            DeleteDC(dc);
            return null_mut();
        }
        self.buf_dc = dc;
        self.buf_bmp = bmp;
        self.buf_old = old;
        self.buf_w = w;
        self.buf_h = h;
        dc
    }

    pub unsafe fn free_back_buffer(&mut self) {
        if self.buf_dc.is_null() {
            return;
        }
        SelectObject(self.buf_dc, self.buf_old);
        DeleteObject(self.buf_bmp);
        DeleteDC(self.buf_dc);
        self.buf_dc = null_mut();
        self.buf_bmp = null_mut();
        self.buf_old = null_mut();
        self.buf_w = 0;
        self.buf_h = 0;
    }

    // ── 悬停 ────────────────────────────────────────────────────────────────
    pub fn update_hover(&mut self, x: i32, y: i32) -> bool {
        let old = (self.hover_row, self.hover_delete, self.hover_toggle);
        self.hover_row = None;
        self.hover_delete = false;
        self.hover_toggle = false;
        if let Some(idx) = self.row_at(x, y) {
            self.hover_row = Some(idx);
            let row_y = self.row_top(idx);
            if Self::point_in(&self.delete_rect(row_y), x, y) {
                self.hover_delete = true;
            } else if Self::point_in(&self.toggle_rect(row_y), x, y) {
                self.hover_toggle = true;
            }
        }
        old != (self.hover_row, self.hover_delete, self.hover_toggle)
    }

    pub fn clear_hover(&mut self) {
        self.hover_row = None;
        self.hover_delete = false;
        self.hover_toggle = false;
    }

    // ── 右键菜单 ────────────────────────────────────────────────────────────
    fn save_appearance(&self) {
        let path = self.paths.window_state.with_file_name("appearance.txt");
        let _ = crate::storage::write_atomic(&path, self.appearance.config().as_bytes());
    }

    // 四个滑块各占一行半，窄窗也保留完整的标签与命中区域。
    pub fn menu_size(&self) -> (i32, i32) {
        let height = (self.list_bottom() - self.s(16)).min(self.s(422));
        (self.s(262).min(self.width - self.s(20)), height)
    }

    pub fn menu_item_rect(&self, i: usize) -> RECT {
        const UNITS: [i32; 9] = [0, 2, 4, 6, 9, 12, 15, 18, 20];
        let Some(menu) = self.menu.as_ref() else {
            return RECT::default();
        };
        let pad = self.s(6);
        let r = menu.rect;
        let edge = |n: usize| {
            r.top + pad + (r.bottom - r.top - pad * 2) * UNITS[n] / UNITS[MENU_ITEMS.len()]
        };
        RECT {
            left: r.left + pad,
            right: r.right - pad,
            top: edge(i),
            bottom: edge(i + 1),
        }
    }

    pub fn slider_track(&self, item: usize) -> SliderTrack {
        let row = self.menu_item_rect(item);
        SliderTrack {
            left: row.left + self.s(46),
            right: row.right - self.s(46),
            y: row.bottom - (row.bottom - row.top) / 4,
            radius: self.s(10),
            max: match item {
                3 | 4 => 100,
                5 => (FONT_WEIGHTS.len() - 1) as u8,
                6 => (FONT_MAX - FONT_MIN) as u8,
                _ => unreachable!("not a slider"),
            },
        }
    }

    pub fn slider_level(&self, item: usize) -> u8 {
        match item {
            3 => self.appearance.transparency,
            4 => self.appearance.frost,
            5 => FONT_WEIGHTS
                .iter()
                .position(|&w| w == self.font_weight)
                .expect("validated weight") as u8,
            6 => (self.font_size - FONT_MIN) as u8,
            _ => unreachable!("not a slider"),
        }
    }

    pub fn active_slider(&self) -> Option<SliderDrag> {
        self.menu.as_ref()?.slider
    }

    unsafe fn preview_slider(&mut self, item: usize, level: u8) {
        match item {
            3 => self.appearance.transparency = level,
            4 => self.appearance.frost = level,
            5 => return self.set_font_weight(FONT_WEIGHTS[level as usize]),
            6 => return self.set_font_size(FONT_MIN + i32::from(level)),
            _ => unreachable!("not a slider"),
        }
        InvalidateRect(self.hwnd, null(), 0);
    }

    unsafe fn save_slider(&self, item: usize) {
        match item {
            3 | 4 => self.save_appearance(),
            5 | 6 => self.save_pos(),
            _ => unreachable!("not a slider"),
        }
    }

    pub unsafe fn key_slider(&mut self, item: usize, level: u8) {
        let level = level.min(self.slider_track(item).max);
        if self.slider_level(item) != level {
            self.preview_slider(item, level);
            self.save_slider(item);
        }
    }

    pub unsafe fn start_slider(&mut self, item: usize, x: i32, y: i32) {
        let row = self.menu_item_rect(item);
        let track = self.slider_track(item);
        let start = self.slider_level(item);
        let Some(menu) = self.menu.as_mut() else {
            return;
        };
        menu.hover = Some(item);
        InvalidateRect(self.hwnd, null(), 0);
        // 点击标题只聚焦，拖动圆钮时保留指针和中心的偏移。
        if y < (row.top + row.bottom) / 2 {
            return;
        }
        let dx = x - track.x(start);
        let offset = if dx.abs() <= track.radius && x > track.left && x < track.right {
            dx
        } else {
            0
        };
        menu.slider = Some(SliderDrag {
            item,
            start,
            offset,
            scroll: self.scroll,
        });
        windows_sys::Win32::UI::Input::KeyboardAndMouse::SetCapture(self.hwnd);
        self.move_slider(x);
    }

    pub unsafe fn move_slider(&mut self, x: i32) {
        if let Some(drag) = self.active_slider() {
            let track = self.slider_track(drag.item);
            let level = if x <= track.left {
                0
            } else if x >= track.right {
                track.max
            } else {
                track.value(x - drag.offset)
            };
            if self.slider_level(drag.item) != level {
                self.preview_slider(drag.item, level);
            }
        }
    }

    pub unsafe fn finish_slider(&mut self, cancel: bool) {
        let Some(drag) = self.menu.as_mut().and_then(|m| m.slider.take()) else {
            return;
        };
        if cancel {
            self.preview_slider(drag.item, drag.start);
            self.scroll = drag.scroll.min(self.max_scroll());
        } else if self.slider_level(drag.item) != drag.start {
            self.save_slider(drag.item);
        }
        InvalidateRect(self.hwnd, null(), 0);
        // ReleaseCapture 会同步触发 WM_CAPTURECHANGED，先清掉状态。
        if windows_sys::Win32::UI::Input::KeyboardAndMouse::GetCapture() == self.hwnd {
            ReleaseCapture();
        }
    }

    pub unsafe fn open_menu(&mut self, x: i32, y: i32) {
        let (w, h) = self.menu_size();
        let left = x.clamp(self.s(10), (self.width - w - self.s(10)).max(self.s(10)));
        let top = y.clamp(
            self.s(10),
            (self.list_bottom() - h - self.s(6)).max(self.s(10)),
        );
        self.hover_row = None;
        self.hover_delete = false;
        self.hover_toggle = false;
        self.menu = Some(MenuState {
            slider: None,
            rect: RECT {
                left,
                top,
                right: left + w,
                bottom: top + h,
            },
            hover: None,
            closing: false,
        });
        InvalidateRect(self.hwnd, null(), 0);
    }

    /// 关闭菜单：先淡出，淡出后才真正移除。已经完全看不见时立即移除。
    pub unsafe fn close_menu(&mut self) {
        self.finish_slider(false);
        let gone = self.anim_menu.value() <= 0.001;
        match self.menu.as_mut() {
            Some(menu) if !gone => menu.closing = true,
            Some(_) => self.menu = None,
            None => {}
        }
        InvalidateRect(self.hwnd, null(), 0);
    }

    pub fn menu_item_at(&self, x: i32, y: i32) -> Option<usize> {
        let menu = self.menu.as_ref()?;
        if menu.closing || !Self::point_in(&menu.rect, x, y) {
            return None;
        }
        (0..MENU_ITEMS.len()).find(|&i| Self::point_in(&self.menu_item_rect(i), x, y))
    }

    pub unsafe fn finish_resize(&mut self) {
        if !self.resizing {
            return;
        }
        self.resizing = false;
        crate::glass::frost::end();
        ReleaseCapture();
        self.relayout_after_resize();
        InvalidateRect(self.hwnd, null(), 0);
        windows_sys::Win32::Graphics::Gdi::UpdateWindow(self.hwnd);
        self.save_pos();
    }

    pub unsafe fn relayout_after_resize(&mut self) {
        self.position_edit();
        self.sync_edit_window();
        if self.needs_relayout() {
            self.rebuild_heights();
        }
        self.scroll = self.scroll.min(self.max_scroll());
    }
}

impl Drop for App {
    fn drop(&mut self) {
        unsafe {
            self.free_back_buffer();
            for handle in [
                self.font_title,
                self.font_menu,
                self.font_value,
                self.font_section,
                self.font_edit,
                self.font_done,
                self.font_task,
                self.font_small,
                self.font_summary,
                self.input_brush,
                self.glass_input_brush,
            ] {
                if !handle.is_null() {
                    DeleteObject(handle);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 一份只属于这个测试的临时数据目录，里面有三条未完成的便签。
    fn temp_paths(tag: &str) -> Paths {
        // 放在测试程序旁边：有些环境下临时目录对子进程不可写。
        let dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()))
            .unwrap_or_else(std::env::temp_dir)
            .join(format!("tinynots-test-{tag}-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(
            dir.join("notes.txt"),
            "[ ]\t2026-12-12 09:05\t\t甲\n[ ]\t2026-12-12 09:06\t\t乙\n[ ]\t2026-12-12 09:07\t\t丙\n",
        );
        Paths {
            notes: dir.join("notes.txt"),
            fallback_notes: dir.join("fallback.txt"),
            safety_notes: dir.join("safety.txt"),
            backup_notes: dir.join("notes.bak"),
            window_state: dir.join("window.txt"),
        }
    }

    fn drop_dir(paths: &Paths) {
        if let Some(dir) = paths.notes.parent() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn sliders_fit_minimum_window_and_roundtrip_every_percent() {
        for dpi in [96, 120, 144, 192, 240] {
            let (mut app, _, _) = unsafe { App::at_dpi(temp_paths("sliders"), dpi) };
            app.width = app.min_width();
            app.height = app.min_height();
            let (w, h) = app.menu_size();
            assert!(w + app.s(20) <= app.width && h < app.list_bottom());
            app.menu = Some(MenuState {
                slider: None,
                closing: false,
                hover: None,
                rect: RECT {
                    left: 0,
                    top: 0,
                    right: w,
                    bottom: h,
                },
            });
            for item in 3..=6 {
                let row = app.menu_item_rect(item);
                let track = app.slider_track(item);
                assert!(
                    track.y + track.radius <= row.bottom
                        && track.y - track.radius >= (row.top + row.bottom) / 2
                );
                for n in 0..=track.max {
                    let x = track.x(n);
                    assert_eq!(track.value(x), n);
                    assert_eq!(app.menu_item_at(x, track.y), Some(item));
                }
            }
        }
    }

    #[test]
    fn long_dates_fit_narrow_windows() {
        let paths = temp_paths("long-dates");
        unsafe {
            let (mut a, _, _) = App::at_dpi(paths.clone(), 96);
            a.width = a.min_width();
            a.set_font_size(FONT_MAX);
            a.tasks[0].done = true;
            let mut stamp = a.tasks[0].created;
            stamp.year = 2001;
            stamp.month = 12;
            stamp.day = 28;
            a.tasks[0].done_at = Some(stamp);
            a.rebuild_heights();
            let dc = windows_sys::Win32::Graphics::Gdi::GetDC(a.hwnd);
            let row = &a.layout[0];
            assert!(row
                .dates
                .iter()
                .all(|v| crate::gfx::text_width(dc, v, a.font_small) <= a.text_width()));
            assert!(row.dates.join(" ").contains("完成"));
            windows_sys::Win32::Graphics::Gdi::ReleaseDC(a.hwnd, dc);
        }
        drop_dir(&paths);
    }

    #[test]
    fn font_sliders_restore_saved_values_and_keep_scroll_in_bounds() {
        let paths = temp_paths("font-slider-restore");
        fs::write(&paths.window_state, "100,100,330,360,19,600").unwrap();
        let (mut app, _, _) = unsafe { App::at_dpi(paths.clone(), 96) };
        assert_eq!((app.slider_level(5), app.slider_level(6)), (3, 8));
        for size in [11, 20, 16] {
            unsafe {
                app.set_font_size(size);
            }
            assert!(app.scroll <= app.max_scroll());
            assert_eq!(app.font_weight, 600);
        }
        assert_eq!(
            load_window_state(&paths.window_state).unwrap().font_size,
            Some(19)
        );
    }

    // 创建独立的隐藏窗口，使用实际窗口过程和原生 EDIT，不接触用户数据或托盘。
    #[test]
    fn native_window_add_complete_delete_and_undo() {
        use windows_sys::Win32::{
            System::LibraryLoader::GetModuleHandleW, UI::WindowsAndMessaging::*,
        };
        let paths = temp_paths("native-smoke");
        crate::gfx::load_embedded_font();
        unsafe {
            let name = wide("TinyNotesTestWindow");
            let instance = GetModuleHandleW(null());
            let class = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(crate::wndproc::wndproc),
                hInstance: instance,
                lpszClassName: name.as_ptr(),
                ..Default::default()
            };
            assert_ne!(RegisterClassExW(&class), 0);
            let (mut app, _, _) = App::new(paths.clone());
            app.reduce_motion = true;
            install(&mut app);
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED,
                name.as_ptr(),
                name.as_ptr(),
                WS_POPUP | WS_CLIPCHILDREN,
                0,
                0,
                app.width,
                app.height,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            assert!(!hwnd.is_null() && !app.edit.is_null());
            let click = |x: i32, y: i32| {
                let pos = ((y << 16) | x) as isize;
                SendMessageW(hwnd, WM_LBUTTONDOWN, 1, pos);
                SendMessageW(hwnd, WM_LBUTTONUP, 0, pos);
            };
            let add = app.add_button_rect();
            // 右键与更多按钮共用同一菜单。
            let pos = ((app.s(38) << 16) | app.s(35)) as isize;
            SendMessageW(hwnd, WM_RBUTTONUP, 0, pos);
            assert!(app.menu.is_some());
            SendMessageW(hwnd, WM_KEYDOWN, 27, 0);
            app.sync_motion();
            assert!(app.menu.is_none());
            let more = app.more_rect();
            click(more.left + 5, more.top + 5);
            let mode = app.menu_item_rect(1);
            click(mode.left + 8, mode.top + 8);
            let saved = crate::theme::Appearance::load(
                &paths.window_state.with_file_name("appearance.txt"),
            );
            assert!(saved.mode == crate::theme::Mode::Light);
            let glass = app.menu_item_rect(2);
            if !app.appearance.high_contrast {
                for expected in [
                    crate::theme::GlassMode::Tinted,
                    crate::theme::GlassMode::Solid,
                    crate::theme::GlassMode::System,
                    crate::theme::GlassMode::Clear,
                ] {
                    click(glass.left + 8, glass.top + 8);
                    let saved = crate::theme::Appearance::load(
                        &paths.window_state.with_file_name("appearance.txt"),
                    );
                    assert_eq!(saved.glass, expected);
                    assert_eq!(saved.opaque, app.appearance.opaque);
                }
            }
            let config = paths.window_state.with_file_name("appearance.txt");
            fs::write(&config, "浅色,通透,3,1").unwrap();
            let legacy = crate::theme::Appearance::load(&config);
            assert_eq!((legacy.transparency, legacy.frost), (75, 25));
            app.save_appearance();
            for item in [3, 4] {
                let track = app.slider_track(item);
                let point = |x: i32| ((track.y << 16) | (x & 0xffff)) as isize;
                for expected in [0, 100, 37, 50] {
                    click(track.x(expected), track.y);
                    let saved = crate::theme::Appearance::load(&config);
                    assert_eq!(app.slider_level(item), expected);
                    assert_eq!(
                        (saved.transparency, saved.frost),
                        if item == 3 {
                            (expected, 50)
                        } else {
                            (50, expected)
                        }
                    );
                }
                SendMessageW(hwnd, WM_LBUTTONDOWN, 1, point(track.x(50)));
                SendMessageW(hwnd, WM_MOUSEMOVE, 1, point(track.right + 120));
                assert_eq!(app.slider_level(item), 100);
                assert_eq!(crate::theme::Appearance::load(&config).frost, 50);
                SendMessageW(hwnd, WM_MOUSEMOVE, 1, point(-25));
                assert_eq!(app.slider_level(item), 0);
                SendMessageW(hwnd, WM_KEYDOWN, 27, 0);
                assert_eq!(app.slider_level(item), 50);
                assert!(app.menu.is_some() && app.active_slider().is_none());
                SendMessageW(hwnd, WM_LBUTTONDOWN, 1, point(track.x(50)));
                SendMessageW(hwnd, WM_MOUSEMOVE, 1, point(track.x(71)));
                SendMessageW(hwnd, WM_CAPTURECHANGED, 0, 0);
                assert!(app.active_slider().is_none());
                let saved = crate::theme::Appearance::load(&config);
                assert_eq!(
                    if item == 3 {
                        saved.transparency
                    } else {
                        saved.frost
                    },
                    71
                );
                for (key, expected) in [
                    (0x24, 0),
                    (0x25, 0),
                    (0x27, 1),
                    (0x23, 100),
                    (0x27, 100),
                    (0x25, 99),
                ] {
                    SendMessageW(hwnd, WM_KEYDOWN, key, 0);
                    assert_eq!(app.slider_level(item), expected);
                }
                click(track.x(50), track.y);
            }
            let glass_cfg = fs::read(&config).unwrap();
            for (item, initial, max) in [(5, 2, 4), (6, (FONT_DEFAULT - FONT_MIN) as u8, 9)] {
                let track = app.slider_track(item);
                let pos = |x: i32| ((track.y << 16) | (x & 0xffff)) as isize;
                let saved = || {
                    let state = load_window_state(&paths.window_state).unwrap();
                    (state.font_weight.unwrap(), state.font_size.unwrap())
                };
                assert_eq!(track.max, max);
                assert_eq!(app.slider_level(item), initial);
                for n in 0..=max {
                    click(track.x(n), track.y);
                    assert!(app.menu.is_some());
                    assert_eq!(app.slider_level(item), n);
                    assert_eq!(
                        saved(),
                        if item == 5 {
                            (FONT_WEIGHTS[n as usize], FONT_DEFAULT)
                        } else {
                            (500, FONT_MIN + i32::from(n))
                        }
                    );
                }
                let prior = saved();
                SendMessageW(hwnd, WM_LBUTTONDOWN, 1, pos(track.right));
                SendMessageW(hwnd, WM_MOUSEMOVE, 1, pos(track.left - 20));
                assert_eq!(app.slider_level(item), 0);
                assert_eq!(saved(), prior);
                SendMessageW(hwnd, WM_KEYDOWN, 27, 0);
                assert_eq!(app.slider_level(item), max);
                assert_eq!(saved(), prior);
                SendMessageW(hwnd, WM_LBUTTONDOWN, 1, pos(track.right));
                SendMessageW(hwnd, WM_MOUSEMOVE, 1, pos(track.x(1)));
                SendMessageW(hwnd, WM_CAPTURECHANGED, 0, 0);
                assert_eq!(app.slider_level(item), 1);
                assert_eq!(saved(), (app.font_weight, app.font_size));
                for (key, value) in [
                    (0x24, 0),
                    (0x25, 0),
                    (0x27, 1),
                    (0x23, max),
                    (0x27, max),
                    (0x25, max - 1),
                ] {
                    SendMessageW(hwnd, WM_KEYDOWN, key, 0);
                    assert_eq!(app.slider_level(item), value);
                    assert_eq!(saved(), (app.font_weight, app.font_size));
                }
                click(track.x(initial), track.y);
                assert_eq!(saved(), (500, FONT_DEFAULT));
                assert_eq!(fs::read(&config).unwrap(), glass_cfg);
            }
            assert!(app.zoom_by(120));
            assert_eq!(
                load_window_state(&paths.window_state).unwrap().font_size,
                Some(FONT_DEFAULT + 1)
            );
            assert!(app.zoom_by(-120));
            SendMessageW(hwnd, WM_KEYDOWN, 27, 0);
            app.sync_motion();
            // 使用真实分层窗口和虚构列表模拟连续拉伸，禁止桌面捕获。
            let previous = app.appearance;
            app.appearance.opaque = true;
            app.appearance.high_contrast = false;
            let (w, h) = (app.width, app.height);
            assert!(crate::glass::present(&app, w, h));
            let resize = |width, height| {
                assert_ne!(
                    SetWindowPos(
                        hwnd,
                        null_mut(),
                        0,
                        0,
                        width,
                        height,
                        SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE
                    ),
                    0
                );
                SendMessageW(hwnd, WM_PAINT, 0, 0);
            };
            for stop in [WM_LBUTTONUP, WM_CAPTURECHANGED] {
                let grip = (((app.height - app.s(14)) << 16) | (app.width - app.s(14))) as isize;
                SendMessageW(hwnd, WM_LBUTTONDOWN, 1, grip);
                assert!(app.resizing && crate::glass::frost::ready());
                for d in [24, 56, -23, 40] {
                    resize(w + app.s(d), h + app.s(d));
                    assert_eq!(app.layout_width, w);
                    assert!(crate::glass::frost::ready());
                }
                SendMessageW(hwnd, stop, 0, 0);
                assert!(!app.resizing && !crate::glass::frost::ready());
                assert_eq!(app.width, w + app.s(40));
                assert_eq!(app.layout_width, app.width);
                assert_eq!(app.tasks.len(), 3);
                resize(w, h);
            }
            app.appearance = previous;
            let single_top = app.list_top();
            let edit = app.edit;
            let set_text = |value: &str| {
                SetWindowTextW(edit, wide(value).as_ptr());
            };
            let button = || click(add.left + 10, add.top + 10);
            let key = |key: usize| {
                SendMessageW(edit, WM_KEYDOWN, key, 0);
            };
            SendMessageW(
                hwnd,
                WM_MOUSEMOVE,
                0,
                (((app.height - 1) << 16) | 20) as isize,
            );
            assert!(!app.composer.open, "经过底边不得打开输入框");
            button();
            assert!(app.composer.open);
            assert_eq!(single_top - app.s(24), app.list_top());
            let submit = app.submit_rect();
            let send = || click(submit.left + 10, submit.top + 10);
            set_text("  ");
            send();
            assert_eq!(app.tasks.len(), 3);
            set_text("1\r\n2\r\n3\r\n4\r\n5\r\n6");
            app.sync_motion();
            assert_eq!(app.composer.lines, 5);
            assert_eq!(
                app.list_top(),
                single_top - app.s(24) + 4 * app.composer.line_height
            );
            set_text("第一行\r\n第二行");
            app.sync_motion();
            assert_eq!(app.composer.lines, 2);
            let menu_font = app.font_menu;
            for (size, weight) in [(20, 700), (11, 300), (FONT_DEFAULT, FONT_WEIGHT_DEFAULT)] {
                app.set_font_size(size);
                app.set_font_weight(weight);
                app.sync_motion();
                assert_eq!(SendMessageW(edit, WM_GETFONT, 0, 0) as HFONT, app.font_edit);
                assert_eq!(app.font_menu, menu_font);
                assert_eq!(app.edit_text(), "第一行\r\n第二行");
                assert_eq!(app.composer.lines, 2);
                let r = app.editor_rect();
                assert_eq!(r.bottom - r.top, 2 * app.composer.line_height + 2);
                assert!(r.bottom < app.input_rect().bottom && r.top > app.input_rect().top);
            }
            assert!(app.composer.has_draft);
            key(27);
            assert!(!app.composer.open && app.composer.has_draft);
            assert_eq!(app.list_top(), single_top);
            button();
            assert_eq!(app.edit_text(), "第一行\r\n第二行");
            button();
            assert!(!app.composer.open);
            button();
            SendMessageW(edit, WM_IME_STARTCOMPOSITION, 0, 0);
            assert!(app.composer.composing);
            key(13);
            assert_eq!(app.tasks.len(), 3, "选词期间不提交");
            SendMessageW(edit, WM_IME_ENDCOMPOSITION, 0, 0);
            set_text("第一行\r\n第二行");
            send();
            assert_eq!(app.tasks.len(), 4);
            assert_eq!(app.tasks[3].text, "第一行\n第二行");
            assert_eq!(GetWindowTextLengthW(app.edit), 0);
            assert!(app.composer.open && !app.composer.has_draft);
            assert_eq!(app.composer.lines, 1);
            click(app.text_left() + app.s(3), app.row_top(0) + app.s(15));
            assert!(!app.composer.open);
            assert!(!app.tasks[0].done);
            click(app.text_left() + app.s(3), app.row_top(0) + app.s(15));
            assert_eq!(app.composer.editing, Some(0));
            set_text("只试写，不保存");
            key(27);
            assert_eq!(app.tasks[0].text, "甲");
            button();
            set_text("待续草稿");
            key(27);
            let created = app.tasks[0].created;
            click(app.text_left() + app.s(3), app.row_top(0) + app.s(15));
            set_text("修订正文\r\n第二行");
            key(13);
            assert_eq!(app.tasks[0].text, "修订正文\n第二行");
            assert_eq!(app.tasks[0].created, created);
            assert_eq!(app.edit_text(), "待续草稿");
            assert!(!app.composer.open && app.composer.editing.is_none());
            button();
            set_text("");
            key(27);
            let toggle = app.toggle_rect(app.row_top(0));
            click(
                (toggle.left + toggle.right) / 2,
                (toggle.top + toggle.bottom) / 2,
            );
            assert!(app.tasks[3].done);
            let close = app.delete_rect(app.row_top(0));
            let del_pos = (((close.top + app.s(20)) << 16) | (close.left + app.s(20))) as isize;
            SendMessageW(hwnd, WM_LBUTTONDOWN, 1, del_pos);
            assert_eq!(app.tasks.len(), 4);
            SendMessageW(hwnd, WM_LBUTTONUP, 0, 0);
            assert_eq!(app.tasks.len(), 4);
            click(close.left + app.s(20), close.top + app.s(20));
            assert_eq!(app.tasks.len(), 3);
            app.sync_motion();
            let undo = app.undo_rect();
            click(undo.left + 5, undo.top + 5);
            assert_eq!(app.tasks.len(), 4);
            assert_eq!(app.tasks[0].text, "乙");
            let main_key = |key: usize| {
                SendMessageW(hwnd, WM_KEYDOWN, key, 0);
            };
            main_key(0x26);
            assert_eq!(app.selected, Some(3));
            let done_at = app.tasks[3].done_at;
            main_key(0x71);
            assert_eq!(app.composer.editing, Some(3));
            set_text("已完成的修订");
            let toggle = app.toggle_rect(app.row_top(3));
            click(
                (toggle.left + toggle.right) / 2,
                (toggle.top + toggle.bottom) / 2,
            );
            assert_eq!(app.composer.editing, Some(3));
            SendMessageW(hwnd, WM_ACTIVATE, 0, 0);
            assert_eq!(app.edit_text(), "已完成的修订");
            key(13);
            assert_eq!(app.tasks[3].done_at, done_at);
            assert_eq!(app.tasks[3].text, "已完成的修订");
            assert!(app.tasks[3].done);
            let group = app.completed_toggle_rect().unwrap();
            click(group.left + 4, group.top + 6);
            app.sync_motion();
            assert!(!app.completed_expanded);
            main_key(0x26);
            assert_eq!(app.selected, Some(2));
            click(group.left + 4, group.top + 6);
            app.sync_motion();
            assert!(app.completed_expanded);
            app.reduce_motion = false;
            button();
            assert!(!app.anim_input.is_done());
            SendMessageW(edit, WM_CHAR, '测' as usize, 0);
            assert_eq!(app.edit_text(), "测");
            assert!(app.composer.has_draft);
            assert_eq!(app.anim_input.value(), 1.);
            key(13);
            assert_eq!(app.tasks.len(), 5);
            assert!(app.composer.open && !app.composer.has_draft);
            key(27);
            assert!(!app.composer.open);
            #[cfg(debug_assertions)]
            crate::debug::tests::capture_editor(&mut app);
            let lock = lock_primary(&paths);
            app.toggle(0);
            assert_eq!(app.save_warning, Some("已存副本"));
            drop(lock);
            SendMessageW(hwnd, WM_TIMER, SAVE_TIMER_ID, 0);
            assert!(!app.dirty && app.save_warning.is_none());
            assert_eq!(paths.load_content(), encode_tasks(&app.tasks).as_bytes());
            // 仅在交互式 Windows 桌面显式运行，仍只用独立样例数据。
            if std::env::var_os("TINYNOTES_TEST_TRAY").is_some() {
                use windows_sys::Win32::UI::Shell::{
                    Shell_NotifyIconGetRect, NOTIFYICONIDENTIFIER,
                };
                let check_icon = || {
                    let key = NOTIFYICONIDENTIFIER {
                        cbSize: std::mem::size_of::<NOTIFYICONIDENTIFIER>() as u32,
                        hWnd: hwnd,
                        uID: 1,
                        ..Default::default()
                    };
                    let mut rc = RECT::default();
                    let hr = Shell_NotifyIconGetRect(&key, &mut rc);
                    eprintln!(
                        "tray rect hr={hr:#x} ({},{})..({},{})",
                        rc.left, rc.top, rc.right, rc.bottom
                    );
                    hr >= 0
                };
                let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
                assert_eq!(ex & (WS_EX_APPWINDOW | WS_EX_TOOLWINDOW), WS_EX_TOOLWINDOW);
                app.taskbar_created_msg = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
                assert!(
                    app.refresh_tray(),
                    "Win32 error {}",
                    windows_sys::Win32::Foundation::GetLastError()
                );
                assert!(check_icon());
                app.appearance.opaque = true;
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    -10000,
                    -10000,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
                );
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                assert_ne!(IsWindowVisible(hwnd), 0);
                SendMessageW(hwnd, WM_RBUTTONUP, 0, pos);
                let r = app.menu_item_rect(0);
                click(r.left + 12, r.top + 12);
                assert_eq!(IsWindowVisible(hwnd), 0);
                assert!(check_icon());
                for (msg, key) in [
                    (WM_CLOSE, 0),
                    (WM_SYSCOMMAND, SC_MINIMIZE as usize),
                    (WM_KEYDOWN, 27),
                ] {
                    SendMessageW(hwnd, crate::WM_TRAYMSG, 1, WM_LBUTTONUP as isize);
                    assert_ne!(IsWindowVisible(hwnd), 0);
                    assert_eq!(IsIconic(hwnd), 0);
                    SendMessageW(hwnd, msg, key, 0);
                    assert_eq!(IsWindowVisible(hwnd), 0);
                    assert!(check_icon());
                }
                app.remove_tray_icon();
                SendMessageW(hwnd, app.taskbar_created_msg, 0, 0);
                assert!(check_icon());
                assert_eq!(IsWindowVisible(hwnd), 0);
                app.remove_tray_icon();
                SendMessageW(hwnd, WM_TIMER, crate::tray::TRAY_RETRY_TIMER, 0);
                assert!(check_icon());
                app.remove_tray_icon();
            }
            assert_ne!(DestroyWindow(hwnd), 0);
            APP.store(null_mut(), Ordering::Relaxed);
            UnregisterClassW(name.as_ptr(), instance);
            assert_eq!(crate::model::load_tasks(&paths.notes).len(), 5);
        }
        drop_dir(&paths);
    }

    #[test]
    fn cards_clip_to_the_list_and_disappear_when_collapsed() {
        let paths = temp_paths("card-geometry");
        let (mut app, _, _) = unsafe { App::new(paths.clone()) };
        unsafe {
            app.rebuild_heights();
        }
        assert_eq!(app.card_rects().count(), 1);
        app.toggle(1);
        assert_eq!(app.card_rects().count(), 2);
        let boundary = app.completed_header_rect().unwrap();
        let cards: Vec<_> = app.card_rects().collect();
        assert_eq!(cards[0].0.bottom, boundary.top);
        assert_eq!(cards[1].0.top, boundary.bottom);
        app.anim_expand.snap(0.);
        assert_eq!(app.card_rects().count(), 1);
        app.anim_expand.snap(1.);
        app.height = app.min_height();
        for y in [0, app.max_scroll() / 2, app.max_scroll()] {
            app.scroll = y;
            for (r, radius) in app.card_rects() {
                assert!(r.top >= app.list_top() && r.bottom <= app.list_bottom());
                assert!(r.top < r.bottom && radius * 2 <= r.bottom - r.top);
            }
        }
        app.tasks.clear();
        app.layout.clear();
        assert_eq!(app.card_rects().count(), 0);
        drop_dir(&paths);
    }

    #[test]
    fn compact_rows_and_toolbar_use_the_available_width() {
        let paths = temp_paths("compact");
        let (mut app, _, _) = unsafe { App::new(paths.clone()) };
        for dpi in [96, 120, 144, 192] {
            app.dpi = dpi;
            app.width = app.min_width();
            let add = app.add_button_rect();
            let send = app.submit_rect();
            assert!(app.new_note_at(add.left + 1, add.top + 1));
            assert!(!app.new_note_at(send.left + 1, send.top + 1));
            assert_eq!(app.text_left() + app.text_width(), app.toggle_rect(0).left);
            assert_eq!(app.animated_input_rect().left, app.input_rect().right);
            assert!(app.input_rect().right < add.left);
            app.anim_input.snap(1.);
            assert_eq!(app.animated_input_rect().left, app.input_rect().left);
            assert!(app.editor_rect().right < send.left && send.right < add.left);
            app.anim_input.snap(0.);
        }
        drop_dir(&paths);
    }

    #[test]
    fn undo_after_toggle_keeps_groups_and_layout_in_sync() {
        let paths = temp_paths("undo-sort");
        let (mut app, _, _) = unsafe { App::new(paths.clone()) };
        unsafe {
            app.rebuild_heights();
        }
        let unchanged = app.layout[1].lines.as_ptr();
        app.remove(2);
        app.toggle(0);
        unsafe {
            app.undo_delete();
        }
        assert_eq!(app.first_done(), 2);
        assert_eq!(app.layout[0].lines.as_ptr(), unchanged);
        assert_eq!(app.layout.len(), app.tasks.len());
        for (idx, task) in app.tasks.iter().enumerate() {
            assert_eq!(task.text, app.layout[idx].lines[0]);
            assert_eq!(app.row_at(app.width / 2, app.row_top(idx) + 1), Some(idx));
        }
        drop_dir(&paths);
    }

    #[test]
    fn large_list_skips_hidden_rows_and_clips_collapsed_group() {
        let paths = temp_paths("skip-hidden");
        let (mut app, _, _) = unsafe { App::new(paths.clone()) };
        app.completed_expanded = false;
        app.anim_expand.snap(0.);
        app.tasks = vec![app.tasks[0].clone(); 2000];
        for t in &mut app.tasks[1000..] {
            t.done = true;
        }
        unsafe {
            app.rebuild_heights();
        }
        app.scroll = app.max_scroll();
        let rows = app.visible_rows().collect::<Vec<_>>();
        assert!(rows.len() < 12);
        assert_eq!(rows.last().unwrap().idx, 999);
        assert_eq!(app.row_at(app.width / 2, app.row_top(1001)), None);
        app.anim_expand.snap(1.);
        app.scroll = app.max_scroll();
        assert_eq!(app.visible_rows().last().unwrap().idx, 1999);
        drop_dir(&paths);
    }

    // 只允许其它打开者读取，模拟 Windows 上主文件被占用、无法原子替换。
    fn lock_primary(paths: &Paths) -> fs::File {
        use std::os::windows::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&paths.notes)
            .unwrap()
    }

    #[test]
    fn locked_primary_recovers_latest_changes_after_restart() {
        let paths = temp_paths("locked");
        let old = paths.load_content();
        let lock = lock_primary(&paths);
        let (mut app, _, _) = unsafe { App::new(paths.clone()) };
        app.toggle(0);
        app.toggle(0);
        let latest = encode_tasks(&app.tasks).into_bytes();
        assert_eq!(app.save_warning, Some("已存副本"));
        assert!(app.can_exit_safely());
        assert_eq!(paths.load_content(), old);
        drop(app);

        let (mut reopened, _, _) = unsafe { App::new(paths.clone()) };
        assert_eq!(reopened.first_done(), 1);
        assert_eq!(encode_tasks(&reopened.tasks).into_bytes(), latest);
        reopened.save();
        assert!(reopened.dirty);
        drop(lock);
        reopened.save();
        assert!(!reopened.dirty && reopened.save_warning.is_none());
        assert_eq!(paths.load_content(), latest);
        assert_eq!(fs::read(&paths.safety_notes).unwrap(), latest);
        assert_eq!(fs::read(&paths.backup_notes).unwrap(), old);
        assert!(!paths.pending_path().exists());
        drop_dir(&paths);
    }

    #[test]
    fn failed_copy_warns_on_exit_and_retries() {
        let mut paths = temp_paths("both-blocked");
        paths.fallback_notes = paths.notes.with_file_name("missing").join("notes.txt");
        let lock = lock_primary(&paths);
        let (mut app, _, _) = unsafe { App::new(paths.clone()) };
        app.toggle(0);
        assert_eq!(app.save_warning, Some("保存失败"));
        assert!(!app.can_exit_safely());
        assert!(!paths.pending_path().exists());
        drop(lock);
        app.save();
        assert!(app.can_exit_safely());
        assert_eq!(app.save_warning, None);
        assert_eq!(paths.load_content(), encode_tasks(&app.tasks).as_bytes());
        drop_dir(&paths);
    }

    #[test]
    fn pending_can_represent_empty_list_and_undo() {
        let paths = temp_paths("empty-pending");
        let (app, _, _) = unsafe { App::new(paths.clone()) };
        let base = encode_tasks(&app.tasks);
        fs::write(&paths.notes, &base).unwrap();
        let lock = lock_primary(&paths);
        paths.store_pending(base.as_bytes(), b"").unwrap();
        let (mut reopened, _, _) = unsafe { App::new(paths.clone()) };
        assert!(reopened.tasks.is_empty() && reopened.dirty);
        reopened.tasks = app.tasks.clone();
        reopened.save();
        assert!(!reopened.dirty && !paths.pending_path().exists());
        drop(lock);
        drop_dir(&paths);
    }

    #[test]
    fn stale_or_truncated_pending_cannot_replace_primary() {
        let paths = temp_paths("stale-pending");
        let old = paths.load_content();
        paths.store_pending(&old, b"").unwrap();
        fs::write(&paths.notes, b"[ ] newer\n").unwrap();
        let (mut app, _, _) = unsafe { App::new(paths.clone()) };
        app.save();
        assert_eq!(app.tasks[0].text, "newer");
        assert_eq!(paths.load_content(), b"[ ] newer\n");
        let mut buf = fs::read(paths.pending_path()).unwrap();
        buf.pop();
        fs::write(paths.pending_path(), buf).unwrap();
        assert!(paths.load_pending(&old).is_none());
        paths.store_pending(&old, b"invalid\n").unwrap();
        assert!(paths.load_pending(&old).is_none());
        drop_dir(&paths);
    }

    #[test]
    fn repeated_save_does_not_rotate_last_backup() {
        let paths = temp_paths("backup");
        let (mut app, _, _) = unsafe { App::new(paths.clone()) };
        let original = fs::read(&paths.notes).unwrap();
        app.toggle(0);
        app.save();
        assert_eq!(fs::read(&paths.backup_notes).unwrap(), original);
        drop_dir(&paths);
    }

    #[test]
    fn hover_highlight_reaches_every_row() {
        let paths = temp_paths("hover");
        let (mut app, _, _) = unsafe { App::new(paths.clone()) };
        unsafe {
            app.rebuild_heights();
            assert_eq!(app.tasks.len(), 3, "样例便签没有读进来");
            let tops: Vec<i32> = (0..app.tasks.len())
                .map(|i| app.row_top(i) + app.s(6))
                .collect();
            for (i, &y) in tops.iter().enumerate() {
                app.update_hover(app.width / 2, y);
                assert!(!app.hover_delete && !app.hover_toggle);
                app.sync_motion();
                assert_eq!(app.hover_fx_row, Some(i), "高亮没有跟到第 {i} 行");
                for _ in 0..30 {
                    app.tick_motion();
                    std::thread::sleep(std::time::Duration::from_millis(4));
                }
                assert!(
                    app.anim_hover.value() > 0.9,
                    "第 {i} 行的高亮没有淡入到位：{}",
                    app.anim_hover.value()
                );
            }
            let toggle = app.toggle_rect(app.row_top(0));
            app.update_hover(
                (toggle.left + toggle.right) / 2,
                (toggle.top + toggle.bottom) / 2,
            );
            assert_eq!(app.hover_row, Some(0));
            assert!(app.hover_toggle && !app.hover_delete);
            let delete = app.delete_rect(app.row_top(0));
            app.update_hover(delete.left + app.s(4), delete.top + app.s(4));
            assert!(app.hover_delete && !app.hover_toggle);
            app.clear_hover();
            assert!(app.hover_row.is_none() && !app.hover_delete && !app.hover_toggle);
            app.shutdown_motion();
        }
        drop_dir(&paths);
    }

    /// 删除后记下被删的便签；撤销后它回到原来的位置。
    #[test]
    fn undo_survives_toast_timeout() {
        let paths = temp_paths("undo-later");
        let (mut app, _, _) = unsafe { App::new(paths.clone()) };
        app.remove(0);
        unsafe {
            app.expire_toast();
            assert!(!app.toast_shown());
            app.undo_delete();
            assert_eq!(app.tasks[0].text, "甲");
            app.shutdown_motion();
        }
        drop_dir(&paths);
    }

    #[test]
    fn undo_puts_the_deleted_note_back() {
        let paths = temp_paths("undo");
        let (mut app, _, _) = unsafe { App::new(paths.clone()) };
        let before: Vec<String> = app.tasks.iter().map(|t| t.text.clone()).collect();
        app.remove(1);
        assert_eq!(app.tasks.len(), before.len() - 1);
        assert!(app.deleted.is_some(), "删除后应该可以撤销");
        unsafe {
            app.undo_delete();
            app.shutdown_motion();
        }
        let after: Vec<String> = app.tasks.iter().map(|t| t.text.clone()).collect();
        assert_eq!(after, before, "撤销后应恢复成删除前的顺序");
        assert!(app.deleted.is_none());
        drop_dir(&paths);
    }
}
