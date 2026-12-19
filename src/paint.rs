//! 窗口自绘：背景、统计、便签行、已完成标题行、滚动条、输入条和右键菜单。
//!
//! 分两层画（见 `theme.rs`）：先画不透明的内容层，再把输入条、菜单等控件用半透明
//! 颜色叠在上面。所有会动的部分读取 `motion.rs` 里的动画进度，本文件只负责画。

use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::{
    IntersectClipRect, RestoreDC, SaveDC, DT_CENTER, DT_END_ELLIPSIS, DT_NOPREFIX, DT_SINGLELINE,
    DT_VCENTER, HDC,
};
use windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect;

use crate::app::{App, MENU_ITEMS};
use crate::gfx::{draw_text, fill, hairline, line, round_fill, soft_shadow, stroke};
use crate::layout::Row;
use crate::motion::ease_out;
use crate::theme::{
    argb, cref, fade, over, scale, ACCENT, BG, BLACK, CLOSE_HOVER_ALPHA, CLOSE_IDLE, DELETE,
    EDGE_ALPHA, FOCUS, FOCUS_HALO_ALPHA, GLASS_ALPHA, HOVER_ALPHA, INK, LABEL, MENU_ALPHA,
    SCROLL_ALPHA, SECONDARY, SEPARATOR, SHINE_ALPHA, STRIKE, WHITE,
};

/// 输入框与右键菜单共用的玻璃控件外观：投影、半透明填充、变暗的边缘、顶部高光。
///
/// `opacity` 是整体的显示进度；`fill_alpha` 决定玻璃本身的浓度。
unsafe fn glass_control(hdc: HDC, rc: RECT, radius: i32, fill_alpha: u8, opacity: f32) {
    if opacity <= 0.001 {
        return;
    }
    soft_shadow(hdc, rc, radius, opacity);
    round_fill(
        hdc,
        rc,
        radius,
        Some(argb(WHITE, scale(fill_alpha, opacity))),
        Some(argb(BLACK, scale(EDGE_ALPHA, opacity))),
        1,
    );
    // 顶部一条高光线：玻璃上缘反光，也是 iOS 27 用来区分层次的“更亮的高光”。
    let y = rc.top as f32 + 1.5;
    let inset = radius as f32 + 2.0;
    let (x1, x2) = ((rc.left as f32 + inset), (rc.right as f32 - inset));
    if x2 > x1 {
        stroke(
            hdc,
            &[(x1, y), (x2, y)],
            1.0,
            argb(WHITE, scale(SHINE_ALPHA, opacity)),
        );
    }
}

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
    /// 浏览时为加号，编辑时原位旋转成关闭按钮，保留同一个点击区域。
    unsafe fn paint_new_button(&self, dc: HDC, rc: RECT, p: f32) {
        let radius = (rc.right - rc.left) / 2;
        soft_shadow(dc, rc, radius, 0.65);
        let color = over(WHITE, scale(255, p), ACCENT);
        round_fill(
            dc,
            rc,
            radius,
            Some(argb(color, 255)),
            Some(argb(BLACK, scale(EDGE_ALPHA, p))),
            1,
        );
        let (cx, cy) = center(rc);
        let angle = p * std::f32::consts::FRAC_PI_4;
        let (sin, cos) = angle.sin_cos();
        let a = self.sf(9.);
        let ink = if p > 0.46 { LABEL } else { WHITE };
        for (x, y) in [(cos, sin), (-sin, cos)] {
            stroke(
                dc,
                &[(cx - a * x, cy - a * y), (cx + a * x, cy + a * y)],
                self.sf(2.),
                argb(ink, 255),
            );
        }
    }

    unsafe fn paint_summary(&self, dc: HDC) {
        let p = self.anim_input.value();
        let title_alpha = (1. - p * 2.).clamp(0., 1.);
        let add = self.add_button_rect();
        if title_alpha > 0. {
            let title = RECT {
                left: self.s(21),
                right: self.s(84),
                top: self.s(15),
                bottom: self.s(59),
            };
            draw_text(
                dc,
                "便签",
                title,
                self.font_title,
                fade(LABEL, BG, title_alpha),
                TEXT,
            );
            let summary = if let Some(warning) = self.save_warning {
                warning.to_owned()
            } else if !self.hwnd.is_null() && !self.tray_added {
                "正在连接托盘".to_owned()
            } else if self.composer.has_draft {
                "有草稿".to_owned()
            } else {
                format!("{} 项待办", self.first_done())
            };
            draw_text(
                dc,
                &summary,
                RECT {
                    left: self.s(89),
                    right: add.left - self.s(8),
                    top: self.s(24),
                    bottom: self.s(60),
                },
                self.font_summary,
                fade(SECONDARY, BG, title_alpha),
                TEXT,
            );
        }
        self.paint_input(dc);
        self.paint_new_button(dc, add, p);
    }

    pub unsafe fn paint(&self, hdc: HDC) {
        // 没有窗口时（调试构建导出界面图片）按记住的尺寸画。
        let (w, h) = if self.hwnd.is_null() {
            (self.width, self.height)
        } else {
            let mut client = RECT::default();
            GetClientRect(self.hwnd, &mut client);
            (client.right, client.bottom)
        };

        fill(hdc, 0, 0, w, h, cref(BG));
        self.paint_summary(hdc);

        // 条目区域（裁剪）
        let saved = SaveDC(hdc);
        IntersectClipRect(hdc, 0, self.list_top(), w, self.list_bottom());
        if self.tasks.is_empty() {
            self.paint_empty(hdc);
        } else {
            let split = self.first_done();
            let end = self.content_bottom();
            let top = self.row_top(0);
            let boundary = self.completed_header_rect().map_or(end, |r| r.top);
            for (y, b) in [(top, boundary), (self.row_top(split), end)] {
                if b > y && b > self.list_top() && y < self.list_bottom() {
                    let rc = RECT {
                        left: self.s(12),
                        right: w - self.s(12),
                        top: y.max(self.list_top() - self.s(24)),
                        bottom: b.min(self.list_bottom() + self.s(24)),
                    };
                    round_fill(hdc, rc, self.s(20), Some(argb(WHITE, 255)), None, 0);
                }
            }
            let clip = SaveDC(hdc);
            IntersectClipRect(hdc, 0, self.list_top(), w, end);
            for row in self.visible_rows() {
                if row.idx != 0 && row.idx != split {
                    hairline(
                        hdc,
                        self.text_left(),
                        w - self.text_left(),
                        row.top,
                        cref(SEPARATOR),
                    );
                }
                self.paint_row(hdc, row);
            }
            RestoreDC(hdc, clip);
            self.paint_completed_header(hdc, w);
            if self.drag_active {
                if let Some(target) = self.drag_target {
                    let ly = self.drag_line_y(target) as f32;
                    let half = self.sf(1.5).max(1.0);
                    stroke(
                        hdc,
                        &[(self.s(14) as f32, ly), ((w - self.s(14)) as f32, ly)],
                        half * 2.0,
                        argb(ACCENT, 255),
                    );
                }
            }
        }
        RestoreDC(hdc, saved);

        let edge = self.s(14);
        if self.scroll > 0 {
            crate::gfx::scroll_edge(hdc, self.list_top(), w, edge, true);
        }
        if self.scroll < self.max_scroll() {
            crate::gfx::scroll_edge(hdc, self.list_bottom() - edge, w, edge, false);
        }
        self.paint_scrollbar(hdc, w);
        self.paint_toast(hdc);
        self.paint_menu(hdc);
    }

    /// 删除后的提示条：深灰圆角条，写着“已删除”和可点击的“撤销”；出现时从下方浮起。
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
        let base = over((40, 40, 40), 245, BG);

        soft_shadow(hdc, r, radius, p);
        round_fill(
            hdc,
            r,
            radius,
            Some(argb((40, 40, 40), scale(245, p))),
            None,
            0,
        );
        draw_text(
            hdc,
            "已删除一条便签",
            RECT {
                left: r.left + self.s(16),
                top: r.top,
                right: r.right - self.s(16) - self.s(44),
                bottom: r.bottom,
            },
            self.font_small,
            fade((205, 205, 205), base, p),
            DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
        );
        draw_text(
            hdc,
            "撤销",
            self.undo_rect(),
            self.font_small,
            fade(WHITE, base, p),
            DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
        );
    }

    /// 便签行左侧、右侧到窗口边缘的高亮区域（悬停时出现）。
    fn hover_rect(&self, row: &Row) -> RECT {
        RECT {
            left: self.s(15),
            top: row.top + self.s(3),
            right: self.width - self.s(15),
            bottom: row.top + row.height - self.s(3),
        }
    }

    unsafe fn paint_row(&self, hdc: HDC, row: Row) {
        let idx = row.idx;
        let row_y = row.top;
        let Some(t) = self.tasks.get(idx) else {
            return;
        };
        let w = self.width;

        // 悬停高亮按动画进度淡入淡出。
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
                self.s(12),
                Some(argb(INK, scale(HOVER_ALPHA, hover))),
                None,
                0,
            );
        }

        let measured = &self.layout[idx];
        let text_top = row_y + self.s(14);
        let left = self.text_left();
        let right = w - self.s(56);
        let (font, color) = if t.done {
            (self.font_done, SECONDARY)
        } else {
            (self.font_task, LABEL)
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
                let mid = top + step / 2;
                line(hdc, left, mid, left + width, mid, 1, cref(STRIKE));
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
                cref(SECONDARY),
                TEXT,
            );
            top += self.meta_h();
        }

        // 悬停显示删除（圆头细线画的叉，随高亮一起淡入）
        if hover > 0.001 {
            let dr = self.delete_rect(row_y);
            if self.hover_delete {
                round_fill(
                    hdc,
                    inset(dr, self.s(8)),
                    self.s(14),
                    Some(argb(INK, scale(CLOSE_HOVER_ALPHA, hover))),
                    None,
                    0,
                );
            }
            let (cx, cy) = (
                (dr.left + dr.right) as f32 / 2.0,
                (dr.top + dr.bottom) as f32 / 2.0,
            );
            let h = self.sf(4.5);
            let color = if self.hover_delete {
                DELETE
            } else {
                CLOSE_IDLE
            };
            let argb_color = argb(color, scale(255, hover));
            stroke(
                hdc,
                &[(cx - h, cy - h), (cx + h, cy + h)],
                self.sf(1.6).max(1.0),
                argb_color,
            );
            stroke(
                hdc,
                &[(cx + h, cy - h), (cx - h, cy + h)],
                self.sf(1.6).max(1.0),
                argb_color,
            );
        }
    }

    unsafe fn paint_empty(&self, dc: HDC) {
        let r = self.empty_plus_rect();
        let y = if self.composer.open {
            (self.list_top() + self.list_bottom()) / 2 - self.s(24)
        } else {
            self.paint_new_button(dc, r, 0.);
            r.bottom + self.s(12)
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
            self.font_task,
            cref(LABEL),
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
                bottom: label.bottom + self.s(24),
                ..label
            },
            self.font_summary,
            cref(SECONDARY),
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
        draw_text(
            hdc,
            &format!("已完成  {done}"),
            RECT {
                left: self.text_left(),
                right: w - self.s(48),
                ..hd
            },
            self.font_summary,
            cref(SECONDARY),
            TEXT,
        );
        if done < 2 {
            return;
        }
        // 箭头：收起时指向右，展开时转 90° 指向下。
        let (cx, cy) = ((w - self.s(34)) as f32, (hd.top + self.s(26)) as f32);
        let h = self.sf(4.6);
        let (sin, cos) = (self.anim_chevron.value() * std::f32::consts::FRAC_PI_2).sin_cos();
        let rotate = |x: f32, y: f32| (cx + x * cos - y * sin, cy + x * sin + y * cos);
        let (x1, y1) = rotate(-h * 0.6, -h);
        let (x2, y2) = rotate(h * 0.6, 0.0);
        let (x3, y3) = rotate(-h * 0.6, h);
        stroke(
            hdc,
            &[(x1, y1), (x2, y2), (x3, y3)],
            self.sf(1.6).max(1.0),
            argb(SECONDARY, 255),
        );
    }

    /// 内容超出可视高度时，在右边缘画一条滚动条滑块；停下片刻后自动淡去。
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
                left: w - self.s(6),
                top: thumb_y,
                right: w - self.s(2),
                bottom: thumb_y + thumb_h,
            },
            self.s(2),
            Some(argb(INK, scale(SCROLL_ALPHA, opacity))),
            None,
            0,
        );
    }

    /// 浏览状态下不绘制输入栏，展开后才显示提交箭头。
    unsafe fn paint_input(&self, dc: HDC) {
        let p = self.anim_input.value();
        if p <= 0.001 {
            return;
        }
        let r = self.animated_input_rect();
        let radius = self.s(22) + (p * self.sf(4.)).round() as i32;
        let focus = self.anim_focus.value() * p;
        if focus > 0.001 {
            let d = self.s(2);
            round_fill(
                dc,
                inset(r, -d),
                radius + d,
                Some(argb(BLACK, scale(FOCUS_HALO_ALPHA, focus))),
                None,
                0,
            );
        }
        glass_control(dc, r, radius, GLASS_ALPHA, (p * 2.).min(1.));
        if focus > 0.001 {
            round_fill(
                dc,
                r,
                radius,
                None,
                Some(argb(FOCUS, scale(125, focus))),
                self.s(1),
            );
        }
        let submit = self.submit_rect();
        let (x, y) = center(submit);
        let alpha = ((p - 0.32) / 0.68).clamp(0., 1.);
        if alpha > 0. {
            let button = inset(submit, self.s(5));
            let (fg, bg) = if self.composer.has_draft {
                (WHITE, ACCENT)
            } else {
                (SECONDARY, SEPARATOR)
            };
            round_fill(
                dc,
                button,
                self.s(17),
                Some(argb(bg, scale(255, alpha))),
                None,
                0,
            );
            let a = self.sf(6.);
            let pen = self.sf(2.);
            let ink = argb(fg, scale(255, alpha));
            stroke(dc, &[(x - a, y), (x, y - a), (x + a, y)], pen, ink);
            stroke(dc, &[(x, y - a), (x, y + a)], pen, ink);
        }
        if (self.edit.is_null() || !self.composer.open) && p > 0.90 && !self.composer.has_draft {
            draw_text(
                dc,
                "新建便签",
                self.editor_rect(),
                self.font_edit,
                fade(SECONDARY, WHITE, (p - 0.9) * 10.),
                TEXT,
            );
        }
    }

    unsafe fn paint_menu(&self, hdc: HDC) {
        let Some(menu) = self.menu.as_ref() else {
            return;
        };
        let opacity = self.anim_menu.value();
        if opacity <= 0.001 {
            return;
        }
        let r = menu.rect;
        // 菜单浮在内容上，投影比输入条略重一点。
        glass_control(hdc, r, self.s(20), MENU_ALPHA, opacity);
        let menu_bg = over(WHITE, MENU_ALPHA, BG);

        let mid = (r.top + r.bottom) / 2;
        hairline(
            hdc,
            r.left + self.s(16),
            r.right - self.s(16),
            mid,
            fade(SEPARATOR, menu_bg, opacity),
        );
        for (i, label) in MENU_ITEMS.iter().enumerate() {
            let item = self.menu_item_rect(i);
            let mid = (item.top + item.bottom) as f32 / 2.0;
            if menu.hover == Some(i) && !menu.closing {
                round_fill(
                    hdc,
                    item,
                    self.s(14),
                    Some(argb(INK, scale(HOVER_ALPHA, opacity))),
                    None,
                    0,
                );
            }

            // 图标：第一条是一横（收起），第二条是叉（退出）。
            let icon_x = (r.left + self.s(18)) as f32;
            let width = self.sf(1.5).max(1.0);
            let icon = argb(SECONDARY, scale(255, opacity));
            if i == 0 {
                stroke(
                    hdc,
                    &[(icon_x, mid), (icon_x + self.s(12) as f32, mid)],
                    width,
                    icon,
                );
            } else {
                let h = self.sf(5.5);
                let x = icon_x + h;
                stroke(hdc, &[(x - h, mid - h), (x + h, mid + h)], width, icon);
                stroke(hdc, &[(x + h, mid - h), (x - h, mid + h)], width, icon);
            }

            draw_text(
                hdc,
                label,
                RECT {
                    left: r.left + self.s(44),
                    top: item.top,
                    right: r.right - self.s(12),
                    bottom: item.bottom,
                },
                self.font_edit,
                fade(LABEL, menu_bg, opacity),
                DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
            );
        }
    }
}
