//! 统一绘制、滚动和命中测试的几何。每行保存自然高度和累计偏移。
//! 扩展已完成组时只改变裁剪边界，避免把多行文字挤在一起。
use crate::{
    app::App,
    gfx::{fit_chars, text_width},
    model::{wrap_text, Task},
};
use windows_sys::Win32::{
    Foundation::RECT,
    Graphics::Gdi::{GetDC, ReleaseDC, SelectObject, HDC},
};

pub struct MeasuredRow {
    pub lines: Vec<String>,
    pub strike_widths: Vec<i32>,
    pub dates: Vec<String>,
    pub height: i32,
    offset: i32,
}

#[derive(Clone, Copy)]
pub struct Row {
    pub idx: usize,
    pub top: i32,
    pub height: i32,
}

impl App {
    pub fn list_top(&self) -> i32 {
        self.s(68) + self.anim_height.value().round() as i32
    }
    pub fn extra_height(&self) -> i32 {
        if self.composer.open {
            (self.composer.lines - 1).max(0) * self.composer.line_height
        } else {
            0
        }
    }
    pub fn add_button_rect(&self) -> RECT {
        let right = self.width - self.s(14);
        RECT {
            left: right - self.s(44),
            right,
            top: self.s(16),
            bottom: self.s(60),
        }
    }

    pub fn new_note_at(&self, x: i32, y: i32) -> bool {
        !self.composer.open
            && (Self::point_in(&self.add_button_rect(), x, y)
                || (self.tasks.is_empty() && Self::point_in(&self.empty_plus_rect(), x, y)))
    }

    pub fn submit_rect(&self) -> RECT {
        let add = self.add_button_rect();
        let right = add.left - self.s(8);
        RECT {
            left: right - self.s(44),
            right,
            ..add
        }
    }

    pub fn list_bottom(&self) -> i32 {
        self.height - self.s(10)
    }
    pub fn list_h(&self) -> i32 {
        (self.list_bottom() - self.list_top()).max(0)
    }

    pub fn input_rect(&self) -> RECT {
        RECT {
            left: self.s(12),
            top: self.s(12),
            right: self.submit_rect().right + self.s(2),
            bottom: self.s(64) + self.extra_height(),
        }
    }

    pub fn editor_rect(&self) -> RECT {
        let r = self.input_rect();
        let line = self.composer.line_height.max(self.s(16));
        let top = self.s(38) - line / 2 - 1;
        RECT {
            left: r.left + self.s(18),
            right: self.submit_rect().left - self.s(5),
            top,
            bottom: top + line * self.composer.lines.max(1) + 2,
        }
    }

    /// 输入框从加号下方向左展开，加号留在原位并旋转成关闭按钮。
    pub fn animated_input_rect(&self) -> RECT {
        let a = self.add_button_rect();
        let b = self.input_rect();
        let p = self.anim_input.value();
        let mix = |a: i32, b: i32| a + ((b - a) as f32 * p).round() as i32;
        RECT {
            left: mix(a.left, b.left),
            top: mix(a.top, b.top),
            right: mix(a.right, b.right),
            bottom: mix(a.bottom, self.s(64)) + self.anim_height.value().round() as i32,
        }
    }

    pub fn resize_grip_rect(&self) -> RECT {
        // 没有原生边框，拉伸命中区贴住窗口右下角。
        // 之前只有 20×20 并排除了最外 4px，抓边框/圆角时很容易点空。
        RECT {
            left: self.width - self.s(34),
            top: self.height - self.s(18),
            right: self.width,
            bottom: self.height,
        }
    }

    pub fn min_width(&self) -> i32 {
        self.s(300)
    }

    pub fn min_height(&self) -> i32 {
        self.s(360)
    }

    pub fn text_width(&self) -> i32 {
        (self.width - self.text_left() - self.s(56)).max(self.s(80))
    }

    pub fn delete_rect(&self, row_y: i32) -> RECT {
        let d = self.s(44);
        RECT {
            left: self.width - self.s(56),
            top: row_y + self.s(8),
            right: self.width - self.s(12),
            bottom: row_y + self.s(8) + d,
        }
    }

    pub fn empty_plus_rect(&self) -> RECT {
        let d = self.s(56);
        let cx = self.width / 2;
        let cy = (self.list_top() + self.list_bottom()) / 2 - self.s(40);
        RECT {
            left: cx - d / 2,
            top: cy - d / 2,
            right: cx + d / 2,
            bottom: cy + d / 2,
        }
    }

    pub fn point_in(r: &RECT, x: i32, y: i32) -> bool {
        x >= r.left && x < r.right && y >= r.top && y < r.bottom
    }

    pub fn text_left(&self) -> i32 {
        self.s(26)
    }

    pub fn first_done(&self) -> usize {
        self.tasks.partition_point(|t| !t.done)
    }

    // 待办保留原位置，完成项按时间降序；同秒完成时新项在前，撤销时尽可能恢复原位。
    pub fn insertion_index(&self, task: &Task, preferred: usize) -> usize {
        let split = self.first_done();
        if !task.done {
            return preferred.min(split);
        }
        let done = &self.tasks[split..];
        let start = split + done.partition_point(|t| t.done_at > task.done_at);
        if preferred == usize::MAX {
            return start;
        }
        let end = split + done.partition_point(|t| t.done_at >= task.done_at);
        preferred.clamp(start, end)
    }

    unsafe fn measure(&self, dc: HDC, t: &Task) -> MeasuredRow {
        let font = if t.done {
            self.font_done
        } else {
            self.font_task
        };
        let old = SelectObject(dc, font);
        let width = self.text_width();
        let lines = wrap_text(&t.text, width, |units, max| fit_chars(dc, units, max));
        SelectObject(dc, old);
        let strike_widths = if t.done {
            lines
                .iter()
                .map(|s| text_width(dc, s, font).min(width))
                .collect()
        } else {
            Vec::new()
        };
        let mut dates = vec![t.created.storage()];
        if let Some(end) = t.done_at.filter(|_| t.done) {
            let date = end.storage();
            let same_day = dates[0].get(..10) == date.get(..10);
            let short = if same_day {
                date.get(11..).unwrap_or(&date)
            } else {
                &date
            };
            let combined = format!("{}  ·  {} 完成", dates[0], short);
            if text_width(dc, &combined, self.font_small) <= width {
                dates[0] = combined;
            } else {
                dates.push(format!("{} 完成", short));
            }
        }
        let height = self.s(14) * 2
            + self.s(3)
            + lines.len() as i32 * self.line_step()
            + dates.len() as i32 * self.meta_h();
        MeasuredRow {
            lines,
            strike_widths,
            dates,
            height,
            offset: 0,
        }
    }

    pub fn update_offsets(&mut self, from: usize) {
        let mut y = if from == 0 {
            0
        } else {
            let prev = &self.layout[from - 1];
            prev.offset + prev.height
        };
        for row in &mut self.layout[from..] {
            row.offset = y;
            y += row.height;
        }
    }

    pub unsafe fn rebuild_heights(&mut self) {
        let dc = GetDC(self.hwnd);
        self.layout = self.tasks.iter().map(|t| self.measure(dc, t)).collect();
        ReleaseDC(self.hwnd, dc);
        self.update_offsets(0);
        self.layout_width = self.width;
        self.scroll = self.scroll.min(self.max_scroll());
    }

    pub fn needs_relayout(&self) -> bool {
        self.layout_width != self.width || self.layout.len() != self.tasks.len()
    }

    pub fn discard_measurement(&mut self, idx: usize) {
        if self.layout.len() == self.tasks.len() + 1 {
            self.layout.remove(idx);
            self.update_offsets(idx);
        } else {
            unsafe { self.rebuild_heights() }
        }
        self.dirty = true;
    }

    pub unsafe fn measure_inserted(&mut self, idx: usize) {
        self.dirty = true;
        if self.layout.len() + 1 != self.tasks.len() || self.layout_width != self.width {
            self.rebuild_heights();
            return;
        }
        let dc = GetDC(self.hwnd);
        let row = self.measure(dc, &self.tasks[idx]);
        ReleaseDC(self.hwnd, dc);
        self.layout.insert(idx, row);
        self.update_offsets(idx);
    }

    fn origin(&self) -> i32 {
        self.list_top() + self.s(8) - self.scroll
    }
    fn offset(&self, idx: usize) -> i32 {
        self.layout.get(idx).map_or_else(
            || self.layout.last().map_or(0, |r| r.offset + r.height),
            |r| r.offset,
        )
    }
    pub fn completed_gap(&self) -> i32 {
        if self.first_done() < self.tasks.len() {
            self.s(52)
        } else {
            0
        }
    }
    pub fn row_top(&self, idx: usize) -> i32 {
        self.origin()
            + self.offset(idx)
            + if idx >= self.first_done() {
                self.completed_gap()
            } else {
                0
            }
    }
    pub fn content_height(&self) -> i32 {
        let fixed = self.offset(self.first_done() + 1);
        let extra = self.offset(self.layout.len()) - fixed;
        self.s(8) * 2
            + self.completed_gap()
            + fixed
            + (extra as f32 * self.anim_expand.value()).round() as i32
    }
    pub fn content_bottom(&self) -> i32 {
        self.list_top() + self.content_height() - self.s(8) - self.scroll
    }
    pub fn max_scroll(&self) -> i32 {
        (self.content_height() - self.list_h()).max(0)
    }

    pub fn visible_rows(&self) -> impl Iterator<Item = Row> + '_ {
        let split = self.first_done();
        let gap = self.completed_gap();
        let origin = self.origin();
        let bottom = self.list_bottom().min(self.content_bottom());
        let top = self.list_top();
        let first = self
            .layout
            .partition_point(|r| origin + r.offset + r.height + gap <= top);
        self.layout
            .iter()
            .enumerate()
            .skip(first)
            .map(move |(idx, r)| Row {
                idx,
                top: origin + r.offset + if idx >= split { gap } else { 0 },
                height: r.height,
            })
            .take_while(move |r| r.top < bottom)
            .filter(move |r| r.top + r.height > top)
    }

    pub fn row_at(&self, x: i32, y: i32) -> Option<usize> {
        if x < self.s(12)
            || x >= self.width - self.s(12)
            || y < self.list_top()
            || y >= self.list_bottom().min(self.content_bottom())
        {
            return None;
        }
        self.visible_rows()
            .find(|r| y >= r.top && y < r.top + r.height)
            .map(|r| r.idx)
    }

    pub fn drag_insert_target(&self, y: i32) -> usize {
        let split = self.first_done().min(self.layout.len());
        let pos = y - self.origin();
        self.layout[..split].partition_point(|r| r.offset + r.height / 2 <= pos)
    }
    pub fn drag_line_y(&self, target: usize) -> i32 {
        let min = self.list_top() + self.s(2);
        (self.origin() + self.offset(target)).clamp(min, (self.list_bottom() - self.s(2)).max(min))
    }
    pub fn completed_header_rect(&self) -> Option<RECT> {
        let split = self.first_done();
        if split == self.tasks.len() {
            return None;
        }
        let top = self.origin() + self.offset(split);
        Some(RECT {
            left: self.s(12),
            right: self.width - self.s(12),
            top,
            bottom: top + self.completed_gap(),
        })
    }
    pub fn completed_toggle_rect(&self) -> Option<RECT> {
        if self.tasks.len() - self.first_done() < 2 {
            return None;
        }
        let mut r = self.completed_header_rect()?;
        r.top = r.top.max(self.list_top());
        r.bottom = r.bottom.min(self.list_bottom());
        (r.top < r.bottom).then_some(r)
    }
    pub fn toggle_completed_expanded(&mut self) {
        self.completed_expanded = !self.completed_expanded;
        self.scroll = self.scroll.min(self.max_scroll());
    }
}
