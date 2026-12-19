//! 定时提醒：Rust + windui 0.40 界面与调度逻辑。

use std::time::{Duration, Instant};

use chrono::Local;
use windui::core::EventCtx;
use windui::event::{Key, Monitor, WindowTarget, monitors, window_rect};
use windui::prelude::*;
use windui::render::image::Image;

use crate::config::{
    Config, MAX_HOURS, MAX_MESSAGE_CHARS, MAX_MINUTES, MAX_SECONDS, truncate_chars,
};
use crate::core::Shared;
use crate::theme::{self, *};
use crate::widgets::{OverlayView, StatusCard};

pub const WINDOW_W: i32 = 900;
pub const WINDOW_H: i32 = 600;
const CARD_W: i32 = 290;
const REMINDER_KEY: &str = "reminder";
const REMINDER_TITLE: &str = "定时提醒 · 全屏提醒";

#[derive(Clone, Copy, Debug)]
pub enum CardAction {
    Start,
    Stop,
    Immediate,
    Preview,
}

/// UI 线程内共享的句柄集合：定时状态 + 绑定在控件上的信号。
#[derive(Clone)]
pub struct AppCtx {
    pub shared: Shared,
    pub sig: UiSignals,
}

#[derive(Clone)]
pub struct UiSignals {
    pub hours: Signal<f64>,
    pub minutes: Signal<f64>,
    pub seconds: Signal<f64>,
    pub message: Signal<String>,
    pub sound: Signal<bool>,
    pub period_hint: Signal<String>,
    pub count_hint: Signal<String>,
    pub notice: Signal<String>,
}

impl AppCtx {
    fn new(cfg: Config) -> Self {
        let period_hint = if cfg.total_seconds() == 0 {
            "请设置提醒周期".to_owned()
        } else {
            format!("每 {} 提醒一次", cfg.period_label())
        };
        let count_hint = format!("{} / {}", cfg.message.chars().count(), MAX_MESSAGE_CHARS);
        let sig = UiSignals {
            hours: signal(cfg.hours as f64),
            minutes: signal(cfg.minutes as f64),
            seconds: signal(cfg.seconds as f64),
            message: signal(cfg.message.clone()),
            sound: signal(cfg.sound),
            period_hint: signal(period_hint.clone()),
            count_hint: signal(count_hint.clone()),
            notice: signal(String::new()),
        };
        let shared = Shared::new(cfg);
        {
            let mut core = shared.0.borrow_mut();
            core.last_period_hint = period_hint;
            core.last_count_hint = count_hint;
        }
        Self { shared, sig }
    }
}

pub fn run() {
    let cfg = Config::load();
    let ctx = AppCtx::new(cfg);

    let icon = WindowIcon::from_image(
        &Image::from_png_bytes(include_bytes!("../assets/icon-64.png")).expect("内嵌图标无法解码"),
    )
    .expect("窗口图标无效");

    let ctx_quit = ctx.clone();
    let tray = Tray::new()
        .tooltip("定时提醒")
        .icon_rgba(32, 32, include_bytes!("../assets/icon-32.rgba"))
        .on_left_click(|ctx| ctx.show_window())
        .on_double_click(|ctx| ctx.show_window())
        .menu(vec![
            TrayMenuItem::item("打开主界面", |ctx| ctx.show_window()),
            TrayMenuItem::item("隐藏到托盘", |ctx| ctx.hide_window()),
            TrayMenuItem::separator(),
            TrayMenuItem::item("退出", move |ctx| {
                save_if_dirty(&ctx_quit);
                ctx.quit();
            }),
        ]);

    let mut app = App::new("定时提醒", WINDOW_W, WINDOW_H)
        .icon(icon)
        .frameless()
        .resizable(false)
        .centered()
        .bg(c(C_BG))
        .theme(theme::app_theme())
        .hide_on_close()
        .escape_closes_window(false)
        .tray(tray)
        .screenshot_from_args();

    let ctx_close = ctx.clone();
    app = app.on_close_request(move |_ctx| {
        save_if_dirty(&ctx_close);
        true
    });

    let ctx_tick = ctx.clone();
    app = app.on_interval(Duration::from_millis(100), move |e| {
        tick(e, &ctx_tick);
    });

    app = app.content(build_ui(&ctx));
    app.run();
}

// ---------------------------------------------------------------------------
// 界面
// ---------------------------------------------------------------------------

fn build_ui(ctx: &AppCtx) -> Element {
    let title_bar = Element::row()
        .width_match()
        .height(44)
        .cross(Align::Stretch)
        .window_drag()
        .child(
            Element::row()
                .padding_edges(Insets::new(16, 0, 0, 0))
                .cross(Align::Center)
                .spacing(9)
                .child(
                    Element::image_bytes(include_bytes!("../assets/icon-32.png"))
                        .width(22)
                        .height(22),
                )
                .child(
                    Element::label("定时提醒")
                        .font_size(13.5)
                        .font_weight(600)
                        .fg(c(C_INK)),
                )
                .child(
                    Element::label("windui")
                        .font_size(10.5)
                        .font_weight(700)
                        .fg(c(C_AMBER_TEXT))
                        .bg(c(C_AMBER_SOFT))
                        .padding_xy(7, 2)
                        .corner(6.0),
                ),
        )
        .child(Element::flex_spacer())
        .child(Element::window_button(WindowButtonKind::Minimize))
        .child(Element::window_button(WindowButtonKind::Close));

    let header = Element::row()
        .width_match()
        .cross(Align::Center)
        .child(
            Element::col()
                .weight(1.0)
                .spacing(4)
                .child(
                    Element::label("专注当下，到点提醒")
                        .font_size(24.0)
                        .font_weight(700)
                        .fg(c(C_INK)),
                )
                .child(
                    Element::label("自定义周期与提醒内容，到点自动全屏弹窗。")
                        .font_size(12.5)
                        .fg(c(C_MUTED)),
                ),
        )
        .child(
            Element::label("设置自动保存")
                .font_size(11.5)
                .font_weight(600)
                .fg(c(C_GREEN_TEXT))
                .bg(c(C_GREEN_SOFT))
                .padding_xy(10, 5)
                .corner(999.0),
        );

    let period_card = build_period_card(ctx);
    let message_card = build_message_card(ctx);
    let left = Element::col()
        .weight(1.0)
        .spacing(13)
        .child(header)
        .child(period_card)
        .child(message_card);

    let card = Element::leaf()
        .widget(StatusCard::new(ctx.clone()))
        .width(CARD_W)
        .height_match();

    let body = Element::row()
        .width_match()
        .weight(1.0)
        .cross(Align::Stretch)
        .spacing(16)
        .padding_edges(Insets::new(22, 6, 22, 20))
        .child(left)
        .child(card);

    Element::col()
        .fill()
        .bg(c(C_BG))
        .child(title_bar)
        .child(body)
}

fn num_field(label: &str, value: Signal<f64>, max: f64, unit: &str) -> Element {
    Element::col()
        .weight(1.0)
        .spacing(5)
        .child(
            Element::label(label.to_owned())
                .font_size(11.5)
                .font_weight(500)
                .fg(c(C_MUTED)),
        )
        .child(
            Element::number_input(value, 0.0, max, 1.0)
                .decimals(0)
                .unit(unit.to_owned())
                .font_size(24.0)
                .font_weight(700)
                .fg(c(C_INK))
                .height(58)
                .width_match()
                .text_align(Align::Start),
        )
}

fn preset_button(ctx: &AppCtx, label: &str, total_secs: u64) -> Element {
    let ctx = ctx.clone();
    Element::button(label.to_owned())
        .small()
        .neutral()
        .outline_soft()
        .corner(999.0)
        .font_size(11.5)
        .on_click(move |e| apply_preset(e, &ctx, total_secs))
}

fn build_period_card(ctx: &AppCtx) -> Element {
    let fields = Element::row()
        .width_match()
        .cross(Align::Start)
        .spacing(10)
        .child(num_field("小时", ctx.sig.hours, MAX_HOURS as f64, "时"))
        .child(num_field("分钟", ctx.sig.minutes, MAX_MINUTES as f64, "分"))
        .child(num_field("秒", ctx.sig.seconds, MAX_SECONDS as f64, "秒"));

    let presets = Element::row()
        .width_match()
        .cross(Align::Center)
        .spacing(7)
        .child(
            Element::label("常用周期")
                .font_size(11.5)
                .font_weight(500)
                .fg(c(C_MUTED)),
        )
        .child(preset_button(ctx, "1 分钟", 60))
        .child(preset_button(ctx, "5 分钟", 300))
        .child(preset_button(ctx, "10 分钟", 600))
        .child(preset_button(ctx, "25 分钟", 1500))
        .child(preset_button(ctx, "1 小时", 3600));

    Element::col()
        .width_match()
        .bg(c(C_CARD))
        .border(c(C_BORDER), 1)
        .corner(18.0)
        .padding(18)
        .spacing(12)
        .child(
            Element::row()
                .width_match()
                .cross(Align::Center)
                .child(
                    Element::label("提醒周期")
                        .font_size(14.5)
                        .font_weight(700)
                        .fg(c(C_INK)),
                )
                .child(Element::flex_spacer())
                .child(
                    Element::label_signal(ctx.sig.period_hint)
                        .font_size(11.5)
                        .font_weight(600)
                        .fg(c(C_AMBER_TEXT))
                        .bg(c(C_AMBER_SOFT))
                        .padding_xy(10, 4)
                        .corner(999.0),
                ),
        )
        .child(fields)
        .child(presets)
}

fn build_message_card(ctx: &AppCtx) -> Element {
    let input = Element::text_input(
        ctx.sig.message,
        "输入到点后要显示的提醒内容…",
    )
    .multiline()
    .wrap(true)
    .width_match()
    .height(108)
    .font_size(14.0)
    .line_height(1.55)
    .fg(c(C_INK))
    .pad_x(12)
    .pad_y(10);

    let sound_row = Element::row()
        .width_match()
        .cross(Align::Center)
        .spacing(9)
        .child(
            Element::label("提示音")
                .font_size(13.0)
                .font_weight(600)
                .fg(c(C_INK)),
        )
        .child(
            Element::label("弹窗出现时播放系统提示音")
                .font_size(11.5)
                .fg(c(C_MUTED)),
        )
        .child(Element::flex_spacer())
        .child(Element::switch(ctx.sig.sound));

    Element::col()
        .width_match()
        .bg(c(C_CARD))
        .border(c(C_BORDER), 1)
        .corner(18.0)
        .padding(18)
        .spacing(10)
        .child(
            Element::row()
                .width_match()
                .cross(Align::Center)
                .child(
                    Element::label("提醒内容")
                        .font_size(14.5)
                        .font_weight(700)
                        .fg(c(C_INK)),
                )
                .child(Element::flex_spacer())
                .child(
                    Element::label_signal(ctx.sig.count_hint)
                        .font_size(11.5)
                        .fg(c(C_MUTED)),
                ),
        )
        .child(input)
        .child(sound_row)
}

// ---------------------------------------------------------------------------
// 配置同步 / 提示 / 动作
// ---------------------------------------------------------------------------

fn read_live(sig: &UiSignals) -> Config {
    let hours = sig.hours.get().round().clamp(0.0, MAX_HOURS as f64) as u32;
    let minutes = sig.minutes.get().round().clamp(0.0, MAX_MINUTES as f64) as u32;
    let seconds = sig.seconds.get().round().clamp(0.0, MAX_SECONDS as f64) as u32;
    let mut message = sig.message.get();
    truncate_chars(&mut message, MAX_MESSAGE_CHARS);
    Config {
        hours,
        minutes,
        seconds,
        message,
        sound: sig.sound.get(),
    }
}

fn sync_live(ctx: &AppCtx) -> Config {
    let live = read_live(&ctx.sig);
    let mut st = ctx.shared.0.borrow_mut();
    st.sync_cfg(live.clone(), Instant::now());
    live
}

fn save_if_dirty(ctx: &AppCtx) {
    let cfg = {
        let mut st = ctx.shared.0.borrow_mut();
        if st.cfg_dirty {
            st.cfg_dirty = false;
            Some(st.cfg.clone())
        } else {
            None
        }
    };
    if let Some(cfg) = cfg {
        cfg.save();
    }
}

fn mark_card_dirty(ctx: &mut EventCtx, app: &AppCtx) {
    let rect = app.shared.0.borrow().card_rect;
    if let Some(r) = rect {
        ctx.mark_dirty_rect(r);
    } else {
        ctx.mark_dirty_all();
    }
}

fn apply_preset(ctx: &mut EventCtx, app: &AppCtx, total_secs: u64) {
    let total = total_secs.min(
        u64::from(MAX_HOURS) * 3600 + u64::from(MAX_MINUTES) * 60 + u64::from(MAX_SECONDS),
    );
    let h = (total / 3600) as f64;
    let m = ((total % 3600) / 60) as f64;
    let s = (total % 60) as f64;
    app.sig.hours.set(h);
    app.sig.minutes.set(m);
    app.sig.seconds.set(s);
    app.sig.notice.set(String::new());
    let _ = sync_live(app);
    let mut period_update = None;
    {
        let mut st = app.shared.0.borrow_mut();
        let ph = format!("每 {} 提醒一次", st.cfg.period_label());
        if st.last_period_hint != ph {
            st.last_period_hint = ph.clone();
            period_update = Some(ph);
        }
    }
    if let Some(ph) = period_update {
        app.sig.period_hint.set(ph);
    }
    ctx.release_focus();
    mark_card_dirty(ctx, app);
}

pub fn handle_card_action(ctx: &mut EventCtx, app: &AppCtx, action: CardAction) {
    match action {
        CardAction::Start => {
            let _ = sync_live(app);
            let now = Instant::now();
            let result = {
                let mut st = app.shared.0.borrow_mut();
                let r = st.start(now);
                if r.is_ok() {
                    st.cfg_dirty = false;
                }
                r
            };
            match result {
                Ok(()) => {
                    let cfg = {
                        let mut st = app.shared.0.borrow_mut();
                        // 启动成功：清空可能残留的错误提示，并立即落盘本轮设置。
                        st.cfg_dirty = false;
                        st.cfg.clone()
                    };
                    cfg.save();
                    app.sig.notice.set(String::new());
                    ctx.release_focus();
                    mark_card_dirty(ctx, app);
                }
                Err(err) => {
                    app.sig.notice.set(err.text().to_owned());
                    ctx.release_focus();
                    mark_card_dirty(ctx, app);
                }
            }
        }
        CardAction::Stop => {
            {
                let mut st = app.shared.0.borrow_mut();
                st.stop();
            }
            let _ = sync_live(app);
            save_if_dirty(app);
            app.sig.notice.set(String::new());
            ctx.release_focus();
            mark_card_dirty(ctx, app);
        }
        CardAction::Preview => {
            let live = sync_live(app);
            save_if_dirty(app);
            if live.total_seconds() < 1 {
                app.sig.notice.set("提醒周期至少需要 1 秒".to_owned());
                ctx.release_focus();
                mark_card_dirty(ctx, app);
                return;
            }
            if live.message.trim().is_empty() {
                app.sig.notice.set("请先填写提醒内容".to_owned());
                ctx.release_focus();
                mark_card_dirty(ctx, app);
                return;
            }
            app.sig.notice.set(String::new());
            ctx.release_focus();
            show_overlay(ctx, &app.shared, true);
        }
        CardAction::Immediate => {
            if !app.shared.0.borrow().running {
                return;
            }
            let _ = sync_live(app);
            save_if_dirty(app);
            ctx.release_focus();
            show_overlay(ctx, &app.shared, false);
        }
    }
}

// ---------------------------------------------------------------------------
// 全屏提醒窗口
// ---------------------------------------------------------------------------

fn pick_monitor() -> Monitor {
    let mons = monitors();
    if let Some(r) = window_rect(WindowTarget::Main) {
        let cx = r.x as f32 + r.w as f32 * 0.5;
        let cy = r.y as f32 + r.h as f32 * 0.5;
        if let Some(m) = mons.iter().find(|m| {
            cx >= m.bounds.x as f32
                && cx < (m.bounds.x + m.bounds.w) as f32
                && cy >= m.bounds.y as f32
                && cy < (m.bounds.y + m.bounds.h) as f32
        }) {
            return *m;
        }
    }
    mons.iter()
        .copied()
        .find(|m| m.primary)
        .or_else(|| mons.first().copied())
        .unwrap_or(Monitor {
            bounds: Rect::new(0, 0, 1920, 1080),
            work_area: Rect::new(0, 0, 1920, 1040),
            scale: 1.0,
            primary: true,
        })
}

#[cfg(windows)]
fn play_beep() {
    unsafe {
        windows_sys::Win32::System::Diagnostics::Debug::MessageBeep(0x0000_0030);
    }
}

#[cfg(not(windows))]
fn play_beep() {}

/// 全屏弹窗出现后主动把它切到前台：Windows 会阻止后台进程直接抢焦点，
/// 这里在弹窗刚出现后的几百毫秒内通过 AttachThreadInput 争取一次前台激活，
/// 保证 Enter / Esc 快捷键直接作用在提醒弹窗上；一旦成功或被用户切走就不再纠缠。
#[cfg(windows)]
fn ensure_overlay_focus(shared: &Shared) {
    use std::ptr;
    use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{SetActiveWindow, SetFocus};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, FindWindowW, GetForegroundWindow, GetWindowThreadProcessId,
        SetForegroundWindow,
    };

    {
        let mut st = shared.0.borrow_mut();
        if !st.overlay_open || st.focus_done {
            return;
        }
        if st.focus_attempts >= 12 {
            st.focus_done = true;
            return;
        }
        st.focus_attempts += 1;
    }

    unsafe {
        let wide: Vec<u16> = REMINDER_TITLE
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let hwnd = FindWindowW(ptr::null(), wide.as_ptr());
        if hwnd.is_null() {
            return;
        }
        if GetForegroundWindow() == hwnd {
            shared.0.borrow_mut().focus_done = true;
            return;
        }
        let cur_tid = GetCurrentThreadId();
        let fg = GetForegroundWindow();
        let fg_tid = if fg.is_null() {
            0
        } else {
            GetWindowThreadProcessId(fg, ptr::null_mut())
        };
        let attached =
            fg_tid != 0 && fg_tid != cur_tid && AttachThreadInput(cur_tid, fg_tid, 1) != 0;
        BringWindowToTop(hwnd);
        SetForegroundWindow(hwnd);
        SetActiveWindow(hwnd);
        SetFocus(hwnd);
        if attached {
            AttachThreadInput(cur_tid, fg_tid, 0);
        }
        if GetForegroundWindow() == hwnd {
            shared.0.borrow_mut().focus_done = true;
        }
    }
}

#[cfg(not(windows))]
fn ensure_overlay_focus(_shared: &Shared) {}

fn show_overlay(ctx: &mut EventCtx, shared: &Shared, preview: bool) {
    let snapshot = {
        let mut st = shared.0.borrow_mut();
        if st.overlay_open {
            return;
        }
        let cfg = st.cfg.clone();
        if preview && !cfg.is_valid() {
            drop(st);
            return;
        }
        let meta = if preview {
            format!("弹窗预览 · 当前周期 {}", cfg.period_label())
        } else {
            format!(
                "周期提醒 · 每 {} · 于 {} 触发",
                st.active_label,
                Local::now().format("%H:%M")
            )
        };
        st.mark_overlay_open();
        (cfg.message.clone(), meta, cfg.sound)
    };
    let (message, meta, sound) = snapshot;
    if !preview && sound {
        play_beep();
    }

    let m = pick_monitor();
    let x = m.bounds.x;
    let y = m.bounds.y;
    // 铺满所在显示器的物理区域（+1 逻辑 px 防止高 DPI 取整留下细缝）
    let w = ((m.bounds.w as f32) / m.scale).ceil() as i32 + 1;
    let h = ((m.bounds.h as f32) / m.scale).ceil() as i32 + 1;

    let sh_req = shared.clone();
    let sh_short = shared.clone();
    let sh_close = shared.clone();

    let req = Window::new(REMINDER_TITLE, w, h)
        .position(x, y)
        .frameless(true)
        .resizable(false)
        .skip_taskbar(true)
        .always_on_top(true)
        .activate_on_show(true)
        .escape_closes_window(false)
        .bg(c(C_GREEN))
        .single(REMINDER_KEY)
        .on_shortcut(move |ctx, ev| {
            if ev.pressed && matches!(ev.key, Key::Enter | Key::Escape) {
                finish_overlay_state(&sh_short, false);
                ctx.request_close();
                true
            } else {
                false
            }
        })
        .on_close_request(move |_ctx| {
            // Alt+F4 / 系统关闭：按“知道了，继续”处理，下一轮从关闭时重新计时
            finish_overlay_state(&sh_close, false);
            true
        })
        .content(move || {
            let icon = Image::from_png_bytes(include_bytes!("../assets/icon-64.png")).ok();
            Element::stack().fill().bg(c(C_GREEN)).child(
                Element::leaf()
                    .widget(OverlayView::new(
                        sh_req.clone(),
                        preview,
                        message.clone(),
                        meta.clone(),
                        icon,
                    ))
                    .fill(),
            )
        });

    ctx.open_window(req);
}

fn finish_overlay_state(shared: &Shared, stop: bool) {
    let now = Instant::now();
    let to_save = {
        let mut st = shared.0.borrow_mut();
        st.finish_overlay(now, stop);
        if stop && st.cfg_dirty {
            st.cfg_dirty = false;
            Some(st.cfg.clone())
        } else {
            None
        }
    };
    if let Some(cfg) = to_save {
        cfg.save();
    }
}

pub fn handle_overlay_action(ctx: &mut EventCtx, shared: &Shared, stop: bool) {
    finish_overlay_state(shared, stop);
    ctx.close_window(REMINDER_KEY);
}

// ---------------------------------------------------------------------------
// 100ms 定时滴答
// ---------------------------------------------------------------------------

fn tick(ctx: &mut EventCtx, app: &AppCtx) {
    let now = Instant::now();

    // 提醒内容超过 200 字时即时截断，保证输入框与配置一致。
    let msg = app.sig.message.get();
    if msg.chars().count() > MAX_MESSAGE_CHARS {
        let mut capped = msg;
        truncate_chars(&mut capped, MAX_MESSAGE_CHARS);
        app.sig.message.set(capped);
    }

    let live = read_live(&app.sig);
    let (period_update, count_update, to_save, cfg_changed) = {
        let mut st = app.shared.0.borrow_mut();
        let cfg_changed = st.sync_cfg(live, now);

        let mut period_update = None;
        let ph = if st.cfg.total_seconds() == 0 {
            "请设置提醒周期".to_owned()
        } else {
            format!("每 {} 提醒一次", st.cfg.period_label())
        };
        if st.last_period_hint != ph {
            st.last_period_hint = ph.clone();
            period_update = Some(ph);
        }

        let mut count_update = None;
        let ch = format!("{} / {}", st.cfg.message.chars().count(), MAX_MESSAGE_CHARS);
        if st.last_count_hint != ch {
            st.last_count_hint = ch.clone();
            count_update = Some(ch);
        }

        let mut to_save = None;
        if st.cfg_dirty && now.saturating_duration_since(st.last_edit) >= Duration::from_millis(450) {
            st.cfg_dirty = false;
            to_save = Some(st.cfg.clone());
        }
        (period_update, count_update, to_save, cfg_changed)
    };
    if cfg_changed && !app.sig.notice.get().is_empty() {
        app.sig.notice.set(String::new());
        mark_card_dirty(ctx, app);
    }
    if let Some(ph) = period_update {
        app.sig.period_hint.set(ph);
    }
    if let Some(ch) = count_update {
        app.sig.count_hint.set(ch);
    }
    if let Some(cfg) = to_save {
        cfg.save();
    }

    let due = app.shared.0.borrow().is_due(now);
    if due {
        show_overlay(ctx, &app.shared, false);
    }

    // 仅在画面内容真正变化时局部重绘状态卡片：运行中每秒一次；空闲时只在设置周期变化时。
    let want_dirty = {
        let mut st = app.shared.0.borrow_mut();
        let key = (
            st.running,
            st.remaining_secs(now),
            st.cfg.total_seconds(),
            st.overlay_open,
        );
        if st.last_card_key != Some(key) {
            st.last_card_key = Some(key);
            true
        } else {
            false
        }
    };
    if want_dirty {
        let rect = app.shared.0.borrow().card_rect;
        match rect {
            Some(r) => ctx.mark_dirty_rect(r),
            None => ctx.mark_dirty_all(),
        }
    }

    ensure_overlay_focus(&app.shared);
}