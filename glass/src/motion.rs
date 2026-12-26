//! 动画：按时间推进的缓动，以及驱动它们的定时器。
//!
//! 规则（对齐苹果的设计规范）：
//!
//! - 动画只用来解释界面变化，时长在 0.1–0.35 秒之间，统一用“先快后慢”的缓出曲线。
//! - 进度按真实时间计算，与定时器频率、显示器刷新率无关：掉帧时只是帧少，不会变慢。
//! - 跟随系统的“显示动画”开关；关掉后所有状态直接到位。
//! - 没有动画时不占用任何定时器，静止时零开销。

use std::time::Instant;

use windows_sys::Win32::Graphics::Gdi::InvalidateRect;
use windows_sys::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetFocus;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    KillTimer, SetTimer, SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION,
};

use crate::app::App;

/// 动画定时器的编号。
const TIMER_ID: usize = 1;
/// 帧间隔（毫秒）。动画期间把系统定时器精度提到 1 毫秒，这样在 120 Hz 以上的
/// 显示器上也能逐帧更新；上限约 160 帧/秒，再高人眼也看不出区别。
const FRAME_MS: u32 = 6;

// 时长（秒）。
pub const D_REVEAL: f32 = 0.24;
pub const D_HIDE: f32 = 0.20;
pub const D_MENU_IN: f32 = 0.20;
pub const D_MENU_OUT: f32 = 0.15;
pub const D_HOVER_IN: f32 = 0.12;
pub const D_HOVER_OUT: f32 = 0.15;
pub const D_EXPAND: f32 = 0.32;
pub const D_FOCUS: f32 = 0.25;
pub const D_SCROLLBAR_IN: f32 = 0.10;
pub const D_SCROLLBAR_OUT: f32 = 0.35;
/// 停止滚动后滚动条停留多久再淡出。
pub const SCROLLBAR_LINGER: f32 = 0.9;
/// 删除后的“撤销”提示条显示多久（毫秒）。
pub const TOAST_LINGER_MS: u32 = 6000;
/// 提示条自动消失用的定时器编号。
pub const TOAST_TIMER_ID: usize = 2;
pub const SCROLL_TIMER_ID: usize = 3;

pub const D_TOAST_IN: f32 = 0.22;
pub const D_TOAST_OUT: f32 = 0.18;

/// 缓出三次曲线：开始快、结尾慢。
pub fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t) * (1.0 - t) * (1.0 - t)
}

/// 一个从 `from` 到 `to` 的过渡。中途改目标时从当前值继续，不会跳。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Anim {
    from: f32,
    to: f32,
    elapsed: f32,
    duration: f32,
}

impl Anim {
    pub const fn fixed(value: f32) -> Self {
        Anim {
            from: value,
            to: value,
            elapsed: 1.0,
            duration: 0.0,
        }
    }

    pub fn value(&self) -> f32 {
        if self.is_done() {
            self.to
        } else {
            self.from + (self.to - self.from) * ease_out(self.elapsed / self.duration)
        }
    }

    /// 不做过渡，直接跳到 `value`。
    pub fn snap(&mut self, value: f32) {
        self.from = value;
        self.to = value;
        self.duration = 0.0;
        self.elapsed = 0.0;
    }

    pub fn is_done(&self) -> bool {
        self.duration <= 0.0 || self.elapsed >= self.duration
    }

    /// 用 `duration` 秒过渡到 `to`；时长为 0 表示立即到位。
    ///
    /// 目标没变时什么都不做：动画按自己的时间走完，不会因为每帧都对齐目标而反复重来。
    pub fn retarget(&mut self, to: f32, duration: f32) {
        if self.to == to {
            if duration <= 0.0 && !self.is_done() {
                self.from = to;
                self.duration = 0.0;
            }
            return;
        }
        self.from = self.value();
        self.to = to;
        self.duration = duration.max(0.0);
        self.elapsed = 0.0;
        if self.from == to {
            self.duration = 0.0;
        }
    }

    /// 推进 `dt` 秒；返回数值是否还在变化。
    pub fn advance(&mut self, dt: f32) -> bool {
        if self.is_done() {
            return false;
        }
        self.elapsed += dt.max(0.0);
        true
    }
}

/// 系统是否开启了“在窗口中最小化和最大化时显示窗口动画”（即动画效果）。
pub fn system_animations_enabled() -> bool {
    let mut enabled = 0i32;
    unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            &mut enabled as *mut i32 as *mut core::ffi::c_void,
            0,
        );
    }
    enabled != 0
}

fn flag(value: bool) -> f32 {
    if value {
        1.0
    } else {
        0.0
    }
}

impl App {
    /// 把每个动画的目标对齐到当前状态。状态在哪里改变都可以，下一次绘制或下一帧
    /// 之前统一在这里对齐，不需要在每个改动处手工触发动画。
    pub unsafe fn sync_motion(&mut self) {
        let d = |secs: f32| if self.reduce_motion { 0.0 } else { secs };

        // 顶部输入条沿工具栏展开，多行内容单独调整高度。
        self.anim_input.retarget(
            flag(self.composer.open),
            d(if self.composer.open { D_REVEAL } else { D_HIDE }),
        );

        self.anim_height
            .retarget(self.extra_height() as f32, d(0.16));
        // 右键菜单：打开淡入，正在关闭的淡出；完全看不见后才真正移除。
        let menu_open = matches!(&self.menu, Some(m) if !m.closing);
        self.anim_menu.retarget(
            flag(menu_open),
            d(if menu_open { D_MENU_IN } else { D_MENU_OUT }),
        );
        if self.menu.is_some() && self.anim_menu.is_done() && self.anim_menu.value() <= 0.0 {
            self.menu = None;
        }

        // 输入框的焦点环。
        let focused = self.composer.open && GetFocus() == self.edit;
        self.anim_focus.retarget(flag(focused), d(D_FOCUS));

        // 悬停高亮：鼠标换到另一行时，高亮立刻跟到新的一行（否则连续往下划过时，
        // 上一行还在淡出，新的一行要等到淡出结束才接得上，看上去就是隔一行才亮）。
        // 鼠标离开列表后，记录的那一行留在原处淡出。
        if self.hover_row.is_some() || self.anim_hover.value() <= 0.001 {
            self.hover_fx_row = self.hover_row;
        }
        {
            let lit = self.hover_row.is_some();
            self.anim_hover
                .retarget(flag(lit), d(if lit { D_HOVER_IN } else { D_HOVER_OUT }));
        }

        // 已完成组：展开 / 收起，箭头同时转向。
        let expanded = flag(self.completed_expanded);
        self.anim_expand.retarget(expanded, d(D_EXPAND));
        self.anim_chevron.retarget(expanded, d(D_EXPAND));

        // 滚动条：滚动时出现，停下片刻后淡去。
        if self.scroll != self.scroll_seen {
            self.scroll_seen = self.scroll;
            if !self.hwnd.is_null() {
                SetTimer(
                    self.hwnd,
                    SCROLL_TIMER_ID,
                    (SCROLLBAR_LINGER * 1000.) as u32,
                    None,
                );
            }
            self.scrollbar_until =
                Some(Instant::now() + std::time::Duration::from_secs_f32(SCROLLBAR_LINGER));
        }
        let scrolling =
            self.max_scroll() > 0 && self.scrollbar_until.is_some_and(|t| Instant::now() < t);
        self.anim_scrollbar.retarget(
            flag(scrolling),
            d(if scrolling {
                D_SCROLLBAR_IN
            } else {
                D_SCROLLBAR_OUT
            }),
        );

        // 删除后的提示条：出现时淡入上浮，撤销或到时间后淡出。
        let toast = self.toast_on && self.deleted.is_some();
        self.anim_toast
            .retarget(flag(toast), d(if toast { D_TOAST_IN } else { D_TOAST_OUT }));

        if self.reduce_motion {
            self.sync_edit_window();
            self.scroll = self.scroll.min(self.max_scroll());
        }
        if self.motion_active() {
            self.start_timer();
        }
    }

    fn motion_active(&self) -> bool {
        !self.anim_input.is_done()
            || !self.anim_height.is_done()
            || !self.anim_menu.is_done()
            || !self.anim_focus.is_done()
            || !self.anim_hover.is_done()
            || !self.anim_expand.is_done()
            || !self.anim_chevron.is_done()
            || !self.anim_scrollbar.is_done()
            || !self.anim_toast.is_done()
    }

    unsafe fn start_timer(&mut self) {
        if self.timer_on {
            return;
        }
        timeBeginPeriod(1);
        SetTimer(self.hwnd, TIMER_ID, FRAME_MS, None);
        self.timer_on = true;
        self.last_tick = None;
    }

    unsafe fn stop_timer(&mut self) {
        if !self.timer_on {
            return;
        }
        KillTimer(self.hwnd, TIMER_ID);
        timeEndPeriod(1);
        self.timer_on = false;
        self.last_tick = None;
    }

    pub unsafe fn end_scroll_linger(&mut self) {
        KillTimer(self.hwnd, SCROLL_TIMER_ID);
        self.scrollbar_until = None;
        InvalidateRect(self.hwnd, std::ptr::null(), 0);
    }

    /// 程序退出前调用：停掉定时器并还原系统定时器精度。
    pub unsafe fn shutdown_motion(&mut self) {
        self.stop_timer();
        KillTimer(self.hwnd, TOAST_TIMER_ID);
        KillTimer(self.hwnd, SCROLL_TIMER_ID);
        self.toast_on = false;
    }

    /// 动画的每一帧（`WM_TIMER`）。
    pub unsafe fn tick_motion(&mut self) {
        let now = Instant::now();
        let dt = self
            .last_tick
            .map_or(0.0, |t| (now - t).as_secs_f32().min(0.1));
        self.last_tick = Some(now);

        self.sync_motion();
        for anim in [
            &mut self.anim_input,
            &mut self.anim_height,
            &mut self.anim_menu,
            &mut self.anim_focus,
            &mut self.anim_hover,
            &mut self.anim_expand,
            &mut self.anim_chevron,
            &mut self.anim_scrollbar,
            &mut self.anim_toast,
        ] {
            anim.advance(dt);
        }
        // 已完成组收起时内容变短，滚动位置跟着收回。
        self.scroll = self.scroll.min(self.max_scroll());
        self.sync_edit_window();
        InvalidateRect(self.hwnd, std::ptr::null(), 0);

        // 淡出结束后把菜单移除，悬停高亮归零后清掉记录的那一行。
        self.sync_motion();

        if !self.motion_active() {
            self.stop_timer();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ease_out_runs_from_zero_to_one() {
        assert_eq!(ease_out(0.0), 0.0);
        assert_eq!(ease_out(1.0), 1.0);
        assert_eq!(ease_out(-1.0), 0.0);
        assert_eq!(ease_out(2.0), 1.0);
    }

    #[test]
    fn ease_out_starts_fast_and_ends_slow() {
        let early = ease_out(0.25);
        let late = ease_out(0.75) - ease_out(0.5);
        assert!(early > 0.5, "前 1/4 的时间应走过一半以上，实际 {early}");
        assert!(early > late, "开头应比结尾快");
    }

    #[test]
    fn fixed_value_never_changes() {
        let mut a = Anim::fixed(0.3);
        assert_eq!(a.value(), 0.3);
        assert!(a.is_done());
        assert!(!a.advance(1.0));
        assert_eq!(a.value(), 0.3);
    }

    #[test]
    fn anim_ends_exactly_at_target() {
        let mut a = Anim::fixed(0.0);
        a.retarget(1.0, 0.3);
        assert!(!a.is_done());
        assert_eq!(a.value(), 0.0);
        for _ in 0..100 {
            a.advance(0.01);
        }
        assert!(a.is_done());
        assert_eq!(a.value(), 1.0);
    }

    /// 结果只取决于经过的时间，不取决于帧数。
    #[test]
    fn result_is_independent_of_frame_rate() {
        let run = |frames: usize, dt: f32| {
            let mut a = Anim::fixed(0.0);
            a.retarget(1.0, 0.3);
            for _ in 0..frames {
                a.advance(dt);
            }
            a.value()
        };
        assert!((run(30, 0.01) - run(3, 0.1)).abs() < 1e-6);
        assert!((run(300, 0.001) - run(3, 0.1)).abs() < 1e-6);
    }

    #[test]
    fn value_stays_between_start_and_target() {
        let mut a = Anim::fixed(1.0);
        a.retarget(0.0, 0.2);
        let mut last = 1.0;
        for _ in 0..19 {
            a.advance(0.01);
            let v = a.value();
            assert!(v <= last && v >= 0.0);
            last = v;
        }
        a.advance(0.05);
        assert!(a.is_done());
        assert_eq!(a.value(), 0.0);
    }

    /// 中途改方向时从当前值继续，不跳变。
    #[test]
    fn retarget_mid_flight_is_continuous() {
        let mut a = Anim::fixed(0.0);
        a.retarget(1.0, 0.3);
        a.advance(0.1);
        let before = a.value();
        assert!(before > 0.0 && before < 1.0);
        a.retarget(0.0, 0.2);
        assert_eq!(a.value(), before);
        a.advance(1.0);
        assert_eq!(a.value(), 0.0);
    }

    #[test]
    fn zero_duration_jumps_to_target() {
        let mut a = Anim::fixed(0.0);
        a.retarget(1.0, 0.0);
        assert!(a.is_done());
        assert_eq!(a.value(), 1.0);
    }

    #[test]
    fn retarget_to_same_target_is_noop() {
        let mut a = Anim::fixed(1.0);
        a.retarget(1.0, 0.3);
        assert!(a.is_done());
        assert_eq!(a.value(), 1.0);
    }

    /// 每一帧都重复对齐同一个目标，动画仍按原时长走完。
    #[test]
    fn repeating_the_same_target_does_not_restart() {
        let mut a = Anim::fixed(0.0);
        a.retarget(1.0, 0.3);
        for _ in 0..20 {
            a.advance(0.02);
            a.retarget(1.0, 0.3);
        }
        assert!(a.is_done());
        assert_eq!(a.value(), 1.0);
    }
}
