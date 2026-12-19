use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use chrono::Local;

use crate::config::Config;

#[derive(Clone)]
pub struct Shared(pub Rc<RefCell<Core>>);

impl Shared {
    pub fn new(cfg: Config) -> Self {
        Self(Rc::new(RefCell::new(Core::new(cfg))))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartError {
    ZeroPeriod,
    EmptyMessage,
}

impl StartError {
    pub fn text(self) -> &'static str {
        match self {
            StartError::ZeroPeriod => "提醒周期至少需要 1 秒",
            StartError::EmptyMessage => "请先填写提醒内容",
        }
    }
}

/// 定时器运行时状态（全部在 UI 线程内访问）。
pub struct Core {
    /// 最近一次从界面同步下来的配置。
    pub cfg: Config,
    pub cfg_dirty: bool,
    pub last_edit: Instant,
    pub running: bool,
    pub deadline: Option<Instant>,
    /// 当前这一轮使用的周期与文案（运行期间改设置不打断本轮）。
    pub active_total: Duration,
    pub active_label: String,
    /// 全屏提醒窗口 / 预览窗口是否正开着；开着期间计时暂停。
    pub overlay_open: bool,
    /// 右侧状态卡片最近一次绘制时的绝对逻辑矩形（供 1Hz 局部重绘使用）。
    pub card_rect: Option<windui::geometry::Rect>,
    /// 上次同步到界面信号里的周期提示 / 字数提示，避免每 100ms 重复写信号。
    pub last_period_hint: String,
    pub last_count_hint: String,
    /// 上次让状态卡片重绘时的快照（运行态、剩余秒数、配置周期）。
    pub last_card_key: Option<(bool, u64, u64, bool)>,
    /// 全屏弹窗打开后主动置前的重试计数与完成标志。
    pub focus_attempts: u8,
    pub focus_done: bool,
}

impl Core {
    pub fn new(cfg: Config) -> Self {
        let active_total = cfg.duration();
        let active_label = cfg.period_label();
        Self {
            cfg,
            cfg_dirty: false,
            last_edit: Instant::now(),
            running: false,
            deadline: None,
            active_total,
            active_label,
            overlay_open: false,
            card_rect: None,
            last_period_hint: String::new(),
            last_count_hint: String::new(),
            last_card_key: None,
            focus_attempts: 0,
            focus_done: false,
        }
    }

    /// 把界面上最新设置同步进模型；返回是否有变化。
    pub fn sync_cfg(&mut self, live: Config, now: Instant) -> bool {
        if self.cfg == live {
            return false;
        }
        self.cfg = live;
        self.cfg_dirty = true;
        self.last_edit = now;
        if !self.running {
            self.active_total = self.cfg.duration();
            self.active_label = self.cfg.period_label();
        }
        true
    }

    
    pub fn start(&mut self, now: Instant) -> Result<(), StartError> {
        if self.cfg.total_seconds() < 1 {
            return Err(StartError::ZeroPeriod);
        }
        if self.cfg.message.trim().is_empty() {
            return Err(StartError::EmptyMessage);
        }
        self.running = true;
        self.active_total = self.cfg.duration();
        self.active_label = self.cfg.period_label();
        self.deadline = Some(now + self.active_total);
        self.overlay_open = false;
        Ok(())
    }

    pub fn stop(&mut self) {
        self.running = false;
        self.deadline = None;
    }

    /// 本轮剩余时间（不低于 0）。
    pub fn remaining(&self, now: Instant) -> Duration {
        if !self.running {
            return Duration::ZERO;
        }
        self.deadline
            .and_then(|d| d.checked_duration_since(now))
            .unwrap_or(Duration::ZERO)
    }

    /// 表盘显示用的剩余秒数（向上取整，避免刚到 0 就提前闪成 00:00）。
    pub fn remaining_secs(&self, now: Instant) -> u64 {
        let ms = self.remaining(now).as_millis();
        if ms == 0 {
            0
        } else {
            ((ms + 999) / 1000) as u64
        }
    }

    /// 本轮进度比例（1.0 = 刚开始，0.0 = 到点）。
    pub fn fraction(&self, now: Instant) -> f32 {
        if !self.running || self.active_total.is_zero() {
            return 0.0;
        }
        let total = self.active_total.as_secs_f64();
        let remain = self.remaining(now).as_secs_f64();
        (remain / total).clamp(0.0, 1.0) as f32
    }

    /// 是否到点应当弹窗（弹窗已经开着时不重复触发）。
    pub fn is_due(&self, now: Instant) -> bool {
        self.running
            && !self.overlay_open
            && self.deadline.is_some_and(|d| now >= d)
    }

    pub fn mark_overlay_open(&mut self) {
        self.overlay_open = true;
        self.focus_attempts = 0;
        self.focus_done = false;
    }

    /// 关闭全屏提醒后：继续计时（从此刻起重新计一个周期）或停止定时。
    ///
    /// 预览弹窗关闭时（`stop = false`）不改变原来的运行状态；
    /// 没有弹窗开着时重复调用是安全的空操作。
    pub fn finish_overlay(&mut self, now: Instant, stop: bool) {
        if !self.overlay_open {
            return;
        }
        self.overlay_open = false;
        self.focus_done = true;
        if stop {
            self.running = false;
            self.deadline = None;
            return;
        }
        if !self.running {
            return;
        }
        // 运行期间改过设置的话，从下一轮开始生效；若新周期不合法则沿用上一轮。
        let next_total = if self.cfg.is_valid() && self.cfg.total_seconds() >= 1 {
            self.cfg.duration()
        } else if !self.active_total.is_zero() {
            self.active_total
        } else {
            Duration::from_secs(1)
        };
        self.active_total = next_total;
        if self.cfg.is_valid() {
            self.active_label = self.cfg.period_label();
        }
        self.deadline = Some(now + next_total);
    }

    /// 运行中下一次提醒的本地时钟文字（HH:MM:SS）。
    pub fn next_clock_text(&self, now: Instant) -> String {
        let remain = self.remaining(now);
        let delta = chrono::Duration::from_std(remain).unwrap_or_else(|_| chrono::Duration::zero());
        (Local::now() + delta).format("%H:%M:%S").to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn core_with(secs: u64) -> Core {
        let mut cfg = Config::default();
        cfg.set_from_seconds(secs);
        Core::new(cfg)
    }

    #[test]
    fn start_and_due_cycle() {
        let t0 = Instant::now();
        let mut core = core_with(5);
        assert!(core.start(t0).is_ok());
        assert!(core.running);
        assert_eq!(core.deadline, Some(t0 + Duration::from_secs(5)));
        assert!(!core.is_due(t0 + Duration::from_secs(4)));
        assert!(core.is_due(t0 + Duration::from_secs(5)));

        core.mark_overlay_open();
        assert!(!core.is_due(t0 + Duration::from_secs(6)));

        core.finish_overlay(t0 + Duration::from_secs(7), false);
        assert!(!core.overlay_open);
        assert!(core.running);
        assert_eq!(core.deadline, Some(t0 + Duration::from_secs(12)));
    }

    #[test]
    fn invalid_config_cannot_start() {
        let t0 = Instant::now();
        let mut core = core_with(30);
        core.cfg.hours = 0;
        core.cfg.minutes = 0;
        core.cfg.seconds = 0;
        assert_eq!(core.start(t0), Err(StartError::ZeroPeriod));
        assert!(!core.running);

        core.cfg.seconds = 3;
        core.cfg.message = "   ".into();
        assert_eq!(core.start(t0), Err(StartError::EmptyMessage));
        assert!(!core.running);
    }

    #[test]
    fn stopping_from_overlay_ends_timer() {
        let t0 = Instant::now();
        let mut core = core_with(30);
        core.start(t0).unwrap();
        core.mark_overlay_open();
        core.finish_overlay(t0 + Duration::from_secs(30), true);
        assert!(!core.running);
        assert_eq!(core.deadline, None);
        assert!(!core.overlay_open);
        assert!(!core.is_due(t0 + Duration::from_secs(60)));
    }

    #[test]
    fn preview_close_does_not_start_or_reschedule() {
        let t0 = Instant::now();
        let mut core = core_with(30);
        core.mark_overlay_open();
        core.finish_overlay(t0 + Duration::from_secs(2), false);
        assert!(!core.running);
        assert_eq!(core.deadline, None);
        assert!(!core.overlay_open);
    }

    #[test]
    fn edits_during_run_apply_to_next_cycle() {
        let t0 = Instant::now();
        let mut core = core_with(10);
        core.start(t0).unwrap();
        let mut live = core.cfg.clone();
        live.set_from_seconds(20);
        assert!(core.sync_cfg(live, t0 + Duration::from_secs(1)));
        // 本轮周期与截止时间不变。
        assert_eq!(core.active_total, Duration::from_secs(10));
        assert_eq!(core.deadline, Some(t0 + Duration::from_secs(10)));

        core.mark_overlay_open();
        core.finish_overlay(t0 + Duration::from_secs(10), false);
        assert_eq!(core.active_total, Duration::from_secs(20));
        assert_eq!(core.active_label, "20 秒");
        assert_eq!(core.deadline, Some(t0 + Duration::from_secs(30)));
    }

    #[test]
    fn invalid_live_period_keeps_previous_cycle() {
        let t0 = Instant::now();
        let mut core = core_with(15);
        core.start(t0).unwrap();
        core.sync_cfg(
            Config {
                hours: 0,
                minutes: 0,
                seconds: 0,
                message: "测试".into(),
                sound: false,
            },
            t0,
        );
        core.mark_overlay_open();
        core.finish_overlay(t0 + Duration::from_secs(15), false);
        assert!(core.running);
        assert_eq!(core.active_total, Duration::from_secs(15));
        assert_eq!(core.deadline, Some(t0 + Duration::from_secs(30)));
    }

    #[test]
    fn remaining_and_fraction_shrink_over_time() {
        let t0 = Instant::now();
        let mut core = core_with(10);
        assert_eq!(core.remaining_secs(t0), 0);
        core.start(t0).unwrap();
        assert_eq!(core.remaining_secs(t0), 10);
        assert!((core.fraction(t0) - 1.0).abs() < 1e-6);
        assert_eq!(core.remaining_secs(t0 + Duration::from_millis(1500)), 9);
        assert!((core.fraction(t0 + Duration::from_secs(5)) - 0.5).abs() < 1e-3);
        assert_eq!(core.remaining_secs(t0 + Duration::from_secs(11)), 0);
        assert_eq!(core.fraction(t0 + Duration::from_secs(11)), 0.0);
    }

    #[test]
    fn stop_resets_running_state() {
        let t0 = Instant::now();
        let mut core = core_with(30);
        core.start(t0).unwrap();
        core.stop();
        assert!(!core.running);
        assert_eq!(core.deadline, None);
        assert!(!core.is_due(t0 + Duration::from_secs(100)));
        assert_eq!(core.remaining_secs(t0), 0);
    }
}