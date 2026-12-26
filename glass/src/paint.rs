//! 内容、编辑条与工具栏共用一套排版。只有玻璃底层依赖 D3D11。
use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::{
    IntersectClipRect, RestoreDC, SaveDC, DT_CENTER, DT_END_ELLIPSIS, DT_NOPREFIX, DT_SINGLELINE,
    DT_VCENTER, HDC,
};
use windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect;

use crate::app::{App, MENU_ITEMS};
use crate::gfx::{draw_text, fill, line, round_fill, soft_shadow, stroke, text_width};
use crate::layout::Row;
use crate::motion::ease_out;
use crate::theme::{argb, cref, fade, over, scale, ACCENT, DELETE, WHITE};

fn center(r: RECT) -> (f32, f32) {
    (
        (r.left + r.right) as f32 / 2.,
        (r.top + r.bottom) as f32 / 2.,
    )
}
fn inset(r: RECT, d: i32) -> RECT {
    RECT {
        left: r.left + d,
        top: r.top + d,
        right: r.right - d,
        bottom: r.bottom - d,
    }
}
const TEXT: u32 = DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX;

impl App {
    /// iOS 的大型「＋」动作按钮：浏览时是加号，编辑时同一枚玻璃钮旋转成关闭叉。
    unsafe fn paint_new_button(&self, dc: HDC, rc: RECT, p: f32, glass: bool) {
        let radius = (rc.right - rc.left) / 2;
        let pal = self.appearance.palette;
        let close = self.composer.open;
        if !glass {
            let color = if close { pal.card } else { ACCENT };
            round_fill(
                dc,
                rc,
                radius,
                Some(argb(color, if close { 215 } else { 224 })),
                Some(argb(WHITE, 66)),
                self.s(1),
            );
        }
        let (cx, cy) = center(rc);
        let angle = p * std::f32::consts::FRAC_PI_4;
        let (sin, cos) = angle.sin_cos();
        let a = self.sf(9.5);
        for (x, y) in [(cos, sin), (-sin, cos)] {
            stroke(
                dc,
                &[(cx - a * x, cy - a * y), (cx + a * x, cy + a * y)],
                self.sf(2.3),
                argb(if close { pal.text } else { WHITE }, 255),
            );
        }
    }

    unsafe fn paint_summary(&self, dc: HDC, glass: bool) {
        let p = self.anim_input.value();
        let title_alpha = (1. - p * 2.).clamp(0., 1.);
        let add = self.add_button_rect();
        let pal = self.appearance.palette;
        if title_alpha > 0. {
            let more = self.more_rect();
            let title = RECT {
                left: self.s(22),
                right: more.left - self.s(6),
                top: self.s(12),
                bottom: self.s(58),
            };
            draw_text(
                dc,
                "便签",
                title,
                self.font_title,
                fade(pal.text, pal.bg, title_alpha),
                TEXT,
            );
            let summary = if let Some(warning) = self.save_warning {
                warning.to_owned()
            } else if !self.hwnd.is_null() && !self.tray_added {
                "正在连接托盘".to_owned()
            } else if self.composer.has_draft {
                "有未提交的草稿".to_owned()
            } else if self.first_done() == 0 && !self.tasks.is_empty() {
                "全部完成".to_owned()
            } else {
                format!("{} 项待办", self.first_done())
            };
            let r = RECT {
                left: self.s(24),
                right: more.left - self.s(4),
                top: self.s(56),
                bottom: self.s(82),
            };
            draw_text(
                dc,
                &summary,
                r,
                self.font_summary,
                fade(
                    if self.save_warning.is_some() {
                        DELETE
                    } else {
                        pal.ink
                    },
                    pal.bg,
                    title_alpha,
                ),
                TEXT,
            );
            if !glass || p > 0.001 {
                let circle = inset(more, self.s(2));
                round_fill(
                    dc,
                    circle,
                    self.s(22),
                    Some(argb(pal.card, scale(168, title_alpha))),
                    Some(argb(WHITE, scale(78, title_alpha))),
                    self.s(1),
                );
            }
            let (x, y) = center(more);
            for dx in [-7., 0., 7.] {
                let cx = (x + self.sf(dx)).round() as i32;
                let dy = self.s(2);
                round_fill(
                    dc,
                    RECT {
                        left: cx - dy,
                        right: cx + dy,
                        top: y as i32 - dy,
                        bottom: y as i32 + dy,
                    },
                    dy,
                    Some(argb(pal.text, scale(255, title_alpha))),
                    None,
                    0,
                );
            }
        }
        self.paint_input(dc, glass);
        self.paint_new_button(dc, add, p, glass);
    }

    pub unsafe fn paint(&self, hdc: HDC) {
        self.paint_layers(hdc, false);
    }

    pub unsafe fn paint_layers(&self, hdc: HDC, glass: bool) {
        let pal = self.appearance.palette;
        let (w, h) = if self.hwnd.is_null() {
            (self.width, self.height)
        } else {
            let mut client = RECT::default();
            GetClientRect(self.hwnd, &mut client);
            (client.right, client.bottom)
        };
        if !glass {
            fill(hdc, 0, 0, w, h, cref(pal.bg));
        }
        self.paint_summary(hdc, glass);

        let saved = SaveDC(hdc);
        IntersectClipRect(hdc, 0, self.list_top(), w, self.list_bottom());
        if self.tasks.is_empty() {
            self.paint_empty(hdc, glass);
        } else {
            let split = self.first_done();
            let end = self.content_bottom();
            if !glass {
                for (rc, radius) in self.card_rects() {
                    round_fill(
                        hdc,
                        rc,
                        radius,
                        Some(argb(pal.card, 250)),
                        Some(argb(pal.ink, if pal.light { 9 } else { 18 })),
                        1,
                    );
                }
            }
            let clip = SaveDC(hdc);
            IntersectClipRect(hdc, 0, self.list_top(), w, end);
            for row in self.visible_rows() {
                if row.idx != 0 && row.idx != split {
                    stroke(
                        hdc,
                        &[
                            (self.text_left() as f32, (row.top + 1) as f32),
                            ((w - self.s(28)) as f32, (row.top + 1) as f32),
                        ],
                        self.sf(0.55).max(1.0),
                        argb(pal.ink, 34),
                    );
                }
                self.paint_row(hdc, row);
            }
            RestoreDC(hdc, clip);
            self.paint_completed_header(hdc, w);
            if let (true, Some(target)) = (self.drag_active, self.drag_target) {
                let ly = self.drag_line_y(target) as f32;
                let lx = self.s(18) as f32;
                let rx = (w - self.s(18)) as f32;
                stroke(
                    hdc,
                    &[(lx, ly), (rx, ly)],
                    self.sf(2.4).max(1.0),
                    argb(self.appearance.palette.accent, 255),
                );
                let r = self.sf(3.0);
                for x in [lx, rx] {
                    round_fill(
                        hdc,
                        RECT {
                            left: (x - r).round() as i32,
                            top: (ly - r).round() as i32,
                            right: (x + r).round() as i32,
                            bottom: (ly + r).round() as i32,
                        },
                        (r as i32).max(1),
                        Some(argb(self.appearance.palette.accent, 255)),
                        None,
                        0,
                    );
                }
            }
        }
        RestoreDC(hdc, saved);

        let edge = self.s(9);
        if !glass && self.scroll > 0 {
            crate::gfx::scroll_edge(hdc, self.list_top(), w, edge, true, pal.bg);
        }
        if !glass && self.scroll < self.max_scroll() {
            crate::gfx::scroll_edge(hdc, self.list_bottom() - edge, w, edge, false, pal.bg);
        }
        self.paint_scrollbar(hdc, w);
        // 右下角保留透明的缩放手势热区，不绘制可见的手柄或角标。
        self.paint_toast(hdc);
        if !glass {
            self.paint_menu(hdc, false);
        }
    }

    /// iOS 风格的深色胶囊提示：左侧「已删除一条便签」，右侧强调蓝「撤销」。
    unsafe fn paint_toast(&self, hdc: HDC) {
        let p = self.anim_toast.value();
        if p <= 0.001 {
            return;
        }
        let mut r = self.toast_rect();
        let dy = ((1.0 - ease_out(p)) * self.s(8) as f32).round() as i32;
        r.top += dy;
        r.bottom += dy;
        let radius = (r.bottom - r.top) / 2;
        let fill = (20, 22, 32);
        let base = over(fill, 248, self.appearance.palette.bg);
        soft_shadow(hdc, r, radius, p);
        round_fill(
            hdc,
            r,
            radius,
            Some(argb(fill, scale(248, p))),
            Some(argb(WHITE, scale(40, p))),
            self.s(1).max(1),
        );
        draw_text(
            hdc,
            "已删除一条便签",
            RECT {
                left: r.left + self.s(18),
                top: r.top,
                right: r.right - self.s(18) - self.s(44),
                bottom: r.bottom,
            },
            self.font_summary,
            fade(WHITE, base, p),
            DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
        );
        draw_text(
            hdc,
            "撤销",
            self.undo_rect(),
            self.font_summary,
            fade((118, 193, 255), base, p),
            DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
    }

    /// 一行悬停时的圆角提亮区域，嵌在卡片内，和 iOS 列表的高亮内边距一致。
    fn hover_rect(&self, row: &Row) -> RECT {
        RECT {
            left: self.s(20),
            top: row.top + self.s(4),
            right: self.width - self.s(20),
            bottom: row.top + row.height - self.s(4),
        }
    }

    unsafe fn paint_row(&self, hdc: HDC, row: Row) {
        let idx = row.idx;
        let row_y = row.top;
        let Some(t) = self.tasks.get(idx) else {
            return;
        };
        let hover = if self.hover_fx_row == Some(idx) {
            self.anim_hover.value()
        } else {
            0.0
        };
        if hover > 0.001 {
            let rc = self.hover_rect(&row);
            round_fill(
                hdc,
                rc,
                self.s(22),
                Some(argb(self.appearance.palette.ink, scale(14, hover))),
                None,
                0,
            );
        }

        let pal = self.appearance.palette;
        if self.selected == Some(idx) || self.composer.editing == Some(idx) {
            round_fill(
                hdc,
                self.hover_rect(&row),
                self.s(15),
                Some(argb(pal.accent, 18)),
                Some(argb(pal.accent, 185)),
                self.s(1),
            );
        }
        let measured = &self.layout[idx];
        let text_top = row_y + self.s(10);
        let left = self.text_left();
        let right = left + self.text_width();
        let (font, color) = if t.done {
            (self.font_done, self.appearance.palette.sub)
        } else {
            (self.font_task, self.appearance.palette.text)
        };
        let step = self.line_step();
        let start = ((self.list_top() - text_top) / step).max(0) as usize;
        for (i, text) in measured.lines.iter().enumerate().skip(start) {
            let top = text_top + i as i32 * step;
            if top >= self.list_bottom() {
                break;
            }
            draw_text(
                hdc,
                text,
                RECT {
                    left,
                    right,
                    top,
                    bottom: top + step,
                },
                font,
                cref(color),
                DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
            );
            if let Some(&width) = measured.strike_widths.get(i) {
                let mid = top + step / 2 + self.s(1);
                // 完成项使用次级文字色和单像素删除线。
                line(
                    hdc,
                    left,
                    mid,
                    left + width,
                    mid,
                    1,
                    cref(self.appearance.palette.sub),
                );
            }
        }
        let mut top = text_top + measured.lines.len() as i32 * step + self.s(3);
        for date in &measured.dates {
            draw_text(
                hdc,
                date,
                RECT {
                    left,
                    right,
                    top,
                    bottom: top + self.meta_h(),
                },
                self.font_small,
                cref(self.appearance.palette.sub),
                TEXT,
            );
            top += self.meta_h();
        }

        // 静止的列表保持干净：行悬停或键盘选中时才浮现完成勾和删除叉，不画圆形底板。
        let selected = self.selected == Some(idx);
        let reveal = if self.appearance.high_contrast || selected {
            1.0
        } else {
            hover
        };
        if !self.composer.open && reveal > 0.001 {
            let tr = self.toggle_rect(row_y);
            let (tx, ty) = center(tr);
            let hot = self.hover_toggle && hover > 0.3;
            let u = self.sf(1.);
            // 勾号是纯图标：无底色、无描边，完成和恢复共用同一个入口。
            stroke(
                hdc,
                &[
                    (tx - 5.2 * u, ty + 0.2 * u),
                    (tx - 1.4 * u, ty + 3.8 * u),
                    (tx + 5.6 * u, ty - 4.2 * u),
                ],
                self.sf(if hot { 2.0 } else { 1.65 }).max(1.0),
                argb(if hot { pal.accent } else { pal.sub }, scale(255, reveal)),
            );
            let dr = self.delete_rect(row_y);
            let (cx, cy) = center(dr);
            if self.hover_delete && hover > 0.3 {
                let d = self.s(12);
                round_fill(
                    hdc,
                    inset(dr, d),
                    self.s(16),
                    Some(argb(DELETE, scale(238, hover))),
                    None,
                    0,
                );
            }
            let h = self.sf(4.1);
            let color = if self.hover_delete && hover > 0.3 {
                WHITE
            } else {
                self.appearance.palette.sub
            };
            let ink = argb(color, scale(255, reveal));
            let pen = self
                .sf(if self.hover_delete && hover > 0.3 {
                    1.9
                } else {
                    1.6
                })
                .max(1.0);
            stroke(hdc, &[(cx - h, cy - h), (cx + h, cy + h)], pen, ink);
            stroke(hdc, &[(cx + h, cy - h), (cx - h, cy + h)], pen, ink);
        }
    }

    unsafe fn paint_empty(&self, dc: HDC, glass: bool) {
        let p = self.anim_input.value();
        let r = self.empty_plus_rect();
        let y = if self.composer.open {
            (self.list_top() + self.list_bottom()) / 2 - self.s(24)
        } else {
            if p <= 0.001 {
                self.paint_new_button(dc, r, 0., glass);
            }
            r.bottom + self.s(20)
        };
        let label = RECT {
            left: self.s(12),
            right: self.width - self.s(12),
            top: y,
            bottom: y + self.s(28),
        };
        draw_text(
            dc,
            "还没有便签",
            label,
            self.font_section,
            cref(self.appearance.palette.text),
            TEXT | DT_CENTER,
        );
        let tip = if self.composer.open {
            "回车添加，Ctrl + 回车换行"
        } else if self.composer.has_draft {
            "点击加号继续编辑草稿"
        } else {
            "点击加号或按 Ctrl + N 新建"
        };
        draw_text(
            dc,
            tip,
            RECT {
                top: label.bottom,
                bottom: label.bottom + self.s(26),
                ..label
            },
            self.font_summary,
            cref(self.appearance.palette.ink),
            TEXT | DT_CENTER,
        );
    }

    unsafe fn paint_completed_header(&self, hdc: HDC, w: i32) {
        let Some(hd) = self.completed_header_rect() else {
            return;
        };
        if hd.bottom <= self.list_top() || hd.top >= self.list_bottom() {
            return;
        }
        let done = self.tasks.len() - self.first_done();
        let pal = self.appearance.palette;
        let label = "已完成";
        let left = self.s(24);
        let cy = (hd.top + hd.bottom) as f32 / 2.;
        let tw = text_width(hdc, label, self.font_section);
        draw_text(
            hdc,
            label,
            RECT {
                left,
                right: w - self.s(65),
                ..hd
            },
            self.font_section,
            cref(pal.ink),
            TEXT,
        );
        let n = done.to_string();
        let pw = (text_width(hdc, &n, self.font_small) + self.s(15)).max(self.s(23));
        let x = left + tw + self.s(8);
        let pill = RECT {
            left: x,
            right: x + pw,
            top: cy as i32 - self.s(11),
            bottom: cy as i32 + self.s(11),
        };
        round_fill(hdc, pill, self.s(11), Some(argb(pal.ink, 22)), None, 0);
        draw_text(
            hdc,
            &n,
            pill,
            self.font_small,
            cref(pal.text),
            TEXT | DT_CENTER,
        );
        let cx = (w - self.s(36)) as f32;
        let h = self.sf(4.2);
        let (sin, cos) = (self.anim_chevron.value() * std::f32::consts::FRAC_PI_2).sin_cos();
        let rotate = |x: f32, y: f32| (cx + x * cos - y * sin, cy + x * sin + y * cos);
        let (x1, y1) = rotate(-h * 0.55, -h);
        let (x2, y2) = rotate(h * 0.55, 0.0);
        let (x3, y3) = rotate(-h * 0.55, h);
        stroke(
            hdc,
            &[(x1, y1), (x2, y2), (x3, y3)],
            self.sf(1.9).max(1.0),
            argb(self.appearance.palette.text, 235),
        );
    }

    /// 内容超出可视高度时，右边缘出现 iOS 风格的圆头滚动指示条。
    unsafe fn paint_scrollbar(&self, hdc: HDC, w: i32) {
        let opacity = self.anim_scrollbar.value();
        let max_scroll = self.max_scroll();
        if max_scroll <= 0 || opacity <= 0.001 {
            return;
        }
        let track_top = self.list_top() + self.s(6);
        let track_bottom = self.list_bottom() - self.s(6);
        let track_h = (track_bottom - track_top).max(1);
        let total = self.content_height().max(1);
        let thumb_h = ((track_h as f32 * self.list_h() as f32 / total as f32).round() as i32)
            .clamp(self.s(24).min(track_h), track_h);
        let thumb_y = track_top
            + ((track_h - thumb_h) as f32 * self.scroll as f32 / max_scroll as f32).round() as i32;
        round_fill(
            hdc,
            RECT {
                left: w - self.s(7),
                top: thumb_y,
                right: w - self.s(3),
                bottom: thumb_y + thumb_h,
            },
            self.s(2),
            Some(argb(self.appearance.palette.ink, scale(122, opacity))),
            None,
            0,
        );
    }

    /// 展开后的胶囊输入条：蓝色发送键启用时是实心 iOS 蓝，无草稿时是半透明禁用态。
    unsafe fn paint_input(&self, dc: HDC, glass: bool) {
        let p = self.anim_input.value();
        if p <= 0.001 {
            return;
        }
        let r = self.animated_input_rect();
        let radius = self.s(30);
        let focus = self.anim_focus.value() * p;
        if focus > 0.001 {
            let d = self.s(2);
            round_fill(
                dc,
                inset(r, -d),
                radius + d,
                Some(argb(self.appearance.palette.accent, scale(12, focus))),
                None,
                0,
            );
        }
        if !glass {
            round_fill(
                dc,
                r,
                radius,
                Some(argb(self.appearance.palette.card, scale(215, p))),
                Some(argb(WHITE, scale(66, p))),
                1,
            );
        }
        if focus > 0.001 {
            round_fill(
                dc,
                r,
                radius,
                None,
                Some(argb(self.appearance.palette.accent, scale(150, focus))),
                self.s(1).max(1),
            );
        }
        let submit = self.submit_rect();
        let (x, y) = center(submit);
        let alpha = ((p - 0.32) / 0.68).clamp(0., 1.);
        if alpha > 0. {
            let button = inset(submit, self.s(3));
            let has_draft = self.composer.has_draft;
            let bg = if has_draft {
                argb(ACCENT, scale(255, alpha))
            } else {
                argb(self.appearance.palette.ink, scale(42, alpha))
            };
            let fg = if has_draft {
                WHITE
            } else {
                self.appearance.palette.sub
            };
            round_fill(
                dc,
                button,
                self.s(21),
                Some(bg),
                if has_draft {
                    None
                } else {
                    Some(argb(WHITE, scale(40, alpha)))
                },
                self.s(1).max(1),
            );
            let a = self.sf(6.2);
            let pen = self.sf(2.1);
            let ink = argb(fg, scale(255, alpha));
            // 新建和编辑共用同一枚向上箭头发送键，不再用勾号表示提交。
            stroke(
                dc,
                &[(x - a, y + a * 0.15), (x, y - a), (x + a, y + a * 0.15)],
                pen,
                ink,
            );
            stroke(dc, &[(x, y - a), (x, y + a)], pen, ink);
        }
        if (self.edit.is_null() || !self.composer.open) && p > 0.90 && !self.composer.has_draft {
            let color = cref(self.appearance.palette.sub);
            draw_text(
                dc,
                "新建便签",
                self.editor_rect(),
                self.font_edit,
                color,
                TEXT,
            );
        }
        if self.composer.open {
            self.paint_input_overlay(dc, p);
        }
    }

    unsafe fn paint_slider(&self, hdc: HDC, item: usize, label: &str, row: RECT) {
        use windows_sys::Win32::Graphics::Gdi::DT_RIGHT;
        let pal = self.appearance.palette;
        let level = self.slider_level(item);
        let (lo, hi, value) = match item {
            5 => (
                "细",
                "粗",
                format!(
                    "{} · {}",
                    crate::app::font_weight_name(self.font_weight),
                    self.font_weight
                ),
            ),
            6 => ("小", "大", self.font_size.to_string()),
            _ => ("轻", "重", format!("{level}%")),
        };
        let track = self.slider_track(item);
        let mid = (row.top + row.bottom) / 2;
        let title = RECT { bottom: mid, ..row };
        let markers = RECT { top: mid, ..row };
        draw_text(hdc, label, title, self.font_menu, cref(pal.text), TEXT);
        draw_text(
            hdc,
            &value,
            title,
            self.font_value,
            cref(pal.accent),
            TEXT | DT_RIGHT,
        );
        draw_text(hdc, lo, markers, self.font_value, cref(pal.sub), TEXT);
        draw_text(
            hdc,
            hi,
            markers,
            self.font_value,
            cref(pal.sub),
            TEXT | DT_RIGHT,
        );
        let x = track.x(level);
        let y = track.y;
        let half = self.s(2);
        let bar = RECT {
            left: track.left - half,
            right: track.right + half,
            top: y - half,
            bottom: y + half,
        };
        let hc = self.appearance.high_contrast;
        round_fill(
            hdc,
            bar,
            half,
            Some(argb(pal.ink, if hc { 255 } else { 53 })),
            None,
            0,
        );
        round_fill(
            hdc,
            RECT {
                right: x + half,
                ..bar
            },
            half,
            Some(argb(pal.accent, 255)),
            None,
            0,
        );
        let dragging = self.active_slider().is_some_and(|d| d.item == item);
        let r = track.radius;
        let thumb = RECT {
            left: x - r,
            right: x + r,
            top: y - r,
            bottom: y + r,
        };
        if dragging {
            round_fill(
                hdc,
                inset(thumb, -self.s(3)),
                r + self.s(3),
                Some(argb(pal.accent, 58)),
                None,
                0,
            );
        }
        let shadow = RECT {
            top: thumb.top + self.s(1),
            bottom: thumb.bottom + self.s(2),
            ..thumb
        };
        round_fill(hdc, shadow, r, Some(argb((0, 0, 0), 46)), None, 0);
        round_fill(
            hdc,
            thumb,
            r,
            Some(argb(if hc { pal.bg } else { WHITE }, 255)),
            Some(argb(
                if hc { pal.text } else { pal.accent },
                if dragging || hc { 255 } else { 112 },
            )),
            self.s(if dragging || hc { 2 } else { 1 }),
        );
    }

    pub(crate) unsafe fn paint_menu(&self, hdc: HDC, glass: bool) {
        let Some(menu) = self.menu.as_ref() else {
            return;
        };
        let opacity = self.anim_menu.value();
        if opacity <= 0.001 {
            return;
        }
        let r = menu.rect;
        let pal = self.appearance.palette;
        if !glass {
            soft_shadow(hdc, r, self.s(21), opacity);
            round_fill(
                hdc,
                r,
                self.s(21),
                Some(argb(pal.card, scale(253, opacity))),
                Some(argb(pal.ink, scale(30, opacity))),
                1,
            );
        }
        if opacity < 0.45 {
            return;
        }
        for (i, label) in MENU_ITEMS.iter().enumerate() {
            let item = self.menu_item_rect(i);
            if menu.hover == Some(i) && !menu.closing {
                round_fill(hdc, item, self.s(14), Some(argb(pal.ink, 24)), None, 0);
            }
            if i == 1 || i == MENU_ITEMS.len() - 1 {
                let y = item.top as f32;
                stroke(
                    hdc,
                    &[
                        ((item.left + self.s(12)) as f32, y),
                        ((item.right - self.s(12)) as f32, y),
                    ],
                    1.,
                    argb(pal.ink, 36),
                );
            }
            let row = RECT {
                left: item.left + self.s(12),
                right: item.right - self.s(12),
                ..item
            };
            if matches!(i, 3..=6) {
                self.paint_slider(hdc, i, label, row);
                continue;
            }
            draw_text(hdc, label, row, self.font_menu, cref(pal.text), TEXT);
            let value = match i {
                1 => self.appearance.mode.name().to_owned(),
                2 if self.appearance.high_contrast => "高对比度".to_owned(),
                2 => self.appearance.glass.name().to_owned(),
                _ => String::new(),
            };
            draw_text(
                hdc,
                &value,
                row,
                self.font_value,
                cref(pal.accent),
                TEXT | windows_sys::Win32::Graphics::Gdi::DT_RIGHT,
            );
        }
    }
}
