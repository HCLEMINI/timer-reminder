//! 定时提醒：纯 Win32 + GDI 界面。
//!
//! 改用原生窗口与 GDI 后不再依赖 OpenGL / egui，也不把系统字体整文件载入内存，
//! 常驻内存从百余 MB 降到 10 MB 以内；界面配色、布局和交互与原 egui 版本保持一致。

use crate::config::{
    Config, MAX_HOURS, MAX_MESSAGE_CHARS, MAX_MINUTES, MAX_SECONDS, format_clock, period_label,
    truncate_chars,
};
use crate::theme::*;
use chrono::{DateTime, Local};
use std::cell::RefCell;
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::Diagnostics::Debug::MessageBeep;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForSystem, SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_DOWN, VK_ESCAPE,
    VK_RETURN, VK_SPACE, VK_TAB, VK_UP,
};
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const TIMER_ID: usize = 1;
const CLIENT_W: f32 = 960.0;
const CLIENT_H: f32 = 660.0;
const TRAY_ICON_ID: u32 = 1;
const WM_TRAY_CALLBACK: u32 = WM_APP + 1;
const MENU_OPEN: u32 = 1;
const MENU_EXIT: u32 = 2;

const PRESETS: [(&str, u64); 6] = [
    ("1 分钟", 60),
    ("5 分钟", 300),
    ("15 分钟", 900),
    ("25 分钟", 1500),
    ("45 分钟", 2700),
    ("1 小时", 3600),
];

// 个别 Win32 常量在 windows-sys 中没有导出，这里补上。
const WM_MOUSELEAVE: u32 = 0x02A3;
const EM_SETLIMITTEXT: u32 = 0x00C5;
const EM_SETCUEBANNER: u32 = 0x1501;
const WM_CTLCOLOREDIT: u32 = 0x0133;
const WM_CTLCOLORSTATIC: u32 = 0x0138;
const WM_SETFONT: u32 = 0x0030;
const HTCLIENT: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OverlayAction {
    /// 关闭弹窗；若为正式提醒，则重新开始完整的一轮倒计时。
    Dismiss,
    /// 关闭弹窗并停止定时。
    Stop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hot {
    None,
    Field(usize),
    Preset(usize),
    Toggle,
    Start,
    Preview,
    RemindNow,
    Stop,
    OverlayPrimary,
    OverlayStop,
}

struct OverlayState {
    message: String,
    preview: bool,
    triggered_at: DateTime<Local>,
    period: Duration,
}

#[derive(Clone, Copy)]
struct MainLayout {
    period_card: RECT,
    message_card: RECT,
    status_card: RECT,
    period_inner: RECT,
    message_inner: RECT,
    status_inner: RECT,
    logo: RECT,
    fields: [RECT; 3],
    presets: [RECT; 6],
    edit_box: RECT,
    edit_ctrl: RECT,
    toggle: RECT,
    preview_btn: RECT,
}

#[derive(Clone, Copy)]
struct StatusControls {
    pill: RECT,
    ring_center: POINT,
    ring_radius: i32,
    ring_stroke: i32,
    info: RECT,
    line: RECT,
    start: RECT,
    preview: RECT,
    remind: RECT,
    stop: RECT,
    hint: RECT,
}

struct OverlayMetrics {
    primary: RECT,
    stop: RECT,
    stop_visible: bool,
}

pub struct TimerApp {
    cfg: Config,
    running: bool,
    /// 正式倒计时进行中时的截止时刻；全屏提醒显示期间为 `None`。
    deadline: Option<Instant>,
    overlay: Option<OverlayState>,
    overlay_hwnd: Option<HWND>,
    main_hwnd: HWND,
    edit_hwnd: HWND,
    hinstance: *mut c_void,
    scale: f32,
    layout: MainLayout,
    cache: RefCell<GdiCache>,
    edit_focused: bool,
    edit_ready: bool,
    setting_edit_text: bool,
    active_field: Option<usize>,
    digit_buf: String,
    replace_digits: bool,
    hot: Hot,
    overlay_hot: Hot,
    mouse_tracking: bool,
    overlay_tracking: bool,
    hand_cursor: *mut c_void,
    arrow_cursor: *mut c_void,
    app_icon: HICON,
    app_icon_small: HICON,
    tray_icon_added: bool,
    taskbar_created_msg: u32,
    /// 右侧倒计时动态区域的双缓冲（仅覆盖圆环与“下次提醒”一行，约 0.8 MB）。
    dyn_dc: HDC,
    dyn_bmp: HBITMAP,
    dyn_old_bmp: HGDIOBJ,
    dyn_rect: RECT,
}

// ───────────────────────────── 入口 ─────────────────────────────

pub fn run() -> i32 {
    unsafe {
        // 必须在创建任何窗口前声明 DPI 感知，否则窗口会被系统按 96 DPI 缩放发虚。
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let hinstance = GetModuleHandleW(null());
        let mut app = Box::new(TimerApp::new(hinstance));
        app.create_windows();

        let mut msg: MSG = zeroed();
        loop {
            let ret = GetMessageW(&mut msg, null_mut(), 0, 0);
            if ret <= 0 {
                break;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        app.shutdown();
        msg.wParam as i32
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        if msg == WM_NCCREATE {
            let create = lparam as *const CREATESTRUCTW;
            if !create.is_null() {
                let app = (*create).lpCreateParams;
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, app as isize);
            }
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        if msg == WM_ERASEBKGND {
            return 1;
        }
        if msg == WM_NCDESTROY {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let app_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut TimerApp;
        if app_ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        (&mut *app_ptr).handle_message(hwnd, msg, wparam, lparam)
    }
}

// ───────────────────────────── 小工具 ─────────────────────────────

fn to_wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn lw(scale: f32, v: f32) -> i32 {
    (v * scale).round() as i32
}

fn fpx(scale: f32, logical_size: f32) -> i32 {
    ((logical_size * scale).round() as i32).max(1)
}

fn lrect(scale: f32, x: f32, y: f32, w: f32, h: f32) -> RECT {
    RECT {
        left: (x * scale).round() as i32,
        top: (y * scale).round() as i32,
        right: ((x + w) * scale).round() as i32,
        bottom: ((y + h) * scale).round() as i32,
    }
}

fn zero_rect() -> RECT {
    RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    }
}

fn circle_rect(cx: f32, cy: f32, r: f32) -> RECT {
    RECT {
        left: (cx - r).round() as i32,
        top: (cy - r).round() as i32,
        right: (cx + r).round() as i32,
        bottom: (cy + r).round() as i32,
    }
}

fn point_in(r: RECT, x: i32, y: i32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

fn rect_contains(outer: RECT, inner: RECT) -> bool {
    inner.left >= outer.left
        && inner.top >= outer.top
        && inner.right <= outer.right
        && inner.bottom <= outer.bottom
}

fn lo_word(v: isize) -> i32 {
    (v as usize & 0xFFFF) as u16 as i16 as i32
}

fn hi_word(v: isize) -> i32 {
    (((v as usize) >> 16) & 0xFFFF) as u16 as i16 as i32
}

fn to_crlf(text: &str) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\n', "\r\n")
}

fn normalize_edit_text(raw: &str) -> String {
    raw.replace("\r\n", "\n").replace('\r', "\n")
}

/// 规整全屏展示文字：统一换行符、去掉空白行，并限制为最多 8 段，避免极端多行内容溢出屏幕。
fn normalize_message_for_display(raw: &str) -> String {
    let unified = raw.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = unified
        .split('\n')
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();

    if lines.is_empty() {
        return String::new();
    }
    if lines.len() <= 8 {
        lines.join("\n")
    } else {
        let head = lines[..7].join("\n");
        let tail = lines[7..].join(" ");
        format!("{head}\n{tail}")
    }
}

fn play_sound() {
    unsafe {
        let _ = MessageBeep(MB_ICONEXCLAMATION);
    }
}

/// 从内嵌的 EXE 图标资源（app.rc 中 ID 为 1 的 ICON）加载指定尺寸的 HICON。
fn load_app_icon(hinstance: *mut c_void, size: i32) -> HICON {
    unsafe {
        let icon = LoadImageW(
            hinstance,
            1 as *const u16,
            IMAGE_ICON,
            size,
            size,
            LR_DEFAULTCOLOR,
        ) as HICON;
        if icon.is_null() {
            LoadIconW(null_mut(), IDI_APPLICATION)
        } else {
            icon
        }
    }
}

// ───────────────────────────── 布局计算 ─────────────────────────────

fn layout_main(scale: f32, p: &Painter<'_>) -> MainLayout {
    let period_card = lrect(scale, 26.0, 92.0, 578.0, 222.0);
    let message_card = lrect(scale, 26.0, 328.0, 578.0, 310.0);
    let status_card = lrect(scale, 622.0, 92.0, 312.0, 546.0);
    let period_inner = lrect(scale, 46.0, 112.0, 538.0, 182.0);
    let message_inner = lrect(scale, 46.0, 348.0, 538.0, 270.0);
    let status_inner = lrect(scale, 646.0, 114.0, 264.0, 502.0);
    let logo = lrect(scale, 26.0, 26.0, 46.0, 46.0);

    let gap = 10.0_f32;
    let field_w = ((538.0 - gap * 2.0) / 3.0).floor();
    let fields = [
        lrect(scale, 46.0, 144.0, field_w, 72.0),
        lrect(scale, 46.0 + field_w + gap, 144.0, field_w, 72.0),
        lrect(scale, 46.0 + (field_w + gap) * 2.0, 144.0, field_w, 72.0),
    ];

    let mut presets = [zero_rect(); 6];
    let mut chip_x = 46.0_f32;
    let chip_y = 227.0_f32;
    let chip_px = fpx(scale, 13.0);
    for (i, (label, _)) in PRESETS.iter().enumerate() {
        let tw = p.text_width(label, chip_px, false) as f32 / scale;
        let cw = (tw + 25.0).max(36.0);
        presets[i] = lrect(scale, chip_x, chip_y, cw, 30.0);
        chip_x += cw + 8.0;
    }

    let edit_box = lrect(scale, 46.0, 380.0, 538.0, 196.0);
    let edit_ctrl = lrect(scale, 60.0, 390.0, 510.0, 176.0);
    let toggle = lrect(scale, 46.0, 591.0, 44.0, 24.0);

    // “预览全屏弹窗”文字按钮：水平居中于右侧卡片，宽度随文字自适应。
    let preview_text_w = p.text_width("预览全屏弹窗", fpx(scale, 13.5), false) as f32 / scale;
    let preview_w = (preview_text_w + 20.0).max(40.0);
    let preview_btn = lrect(scale, 778.0 - preview_w * 0.5, 528.0, preview_w, 30.0);

    MainLayout {
        period_card,
        message_card,
        status_card,
        period_inner,
        message_inner,
        status_inner,
        logo,
        fields,
        presets,
        edit_box,
        edit_ctrl,
        toggle,
        preview_btn,
    }
}

fn overlay_metrics(p: &Painter<'_>, w: i32, h: i32, preview: bool, dpi: f32) -> OverlayMetrics {
    let k = (w as f32 / 1920.0).min(h as f32 / 1080.0).clamp(0.58, 2.4);
    let m = |v: f32| -> i32 { v.round().max(1.0) as i32 };
    let mx = (64.0 * k).max(28.0 * dpi);
    let btn_w = (320.0 * k).max(236.0 * dpi).min(w as f32 - 2.0 * mx - 24.0);
    let btn_h = (60.0 * k).max(46.0 * dpi);
    let cx_f = w as f32 * 0.5;
    let cy_f = h as f32 * 0.825;
    let primary = RECT {
        left: m(cx_f - btn_w * 0.5),
        top: m(cy_f - btn_h * 0.5),
        right: m(cx_f + btn_w * 0.5),
        bottom: m(cy_f + btn_h * 0.5),
    };

    let mut stop = zero_rect();
    if !preview {
        let font = m((14.5 * k).max(12.5 * dpi));
        let tw = p.text_width("停止定时", font, false) as f32;
        let sw = tw + (38.0 * k).max(28.0 * dpi);
        let sh = font as f32 * 1.45 + (16.0 * k).max(12.0 * dpi);
        let scy = cy_f + btn_h * 0.5 + (18.0 * k).max(10.0 * dpi) + sh * 0.5;
        stop = RECT {
            left: m(cx_f - sw * 0.5),
            top: m(scy - sh * 0.5),
            right: m(cx_f + sw * 0.5),
            bottom: m(scy + sh * 0.5),
        };
    }

    OverlayMetrics {
        primary,
        stop,
        stop_visible: !preview,
    }
}

impl TimerApp {
    fn new(hinstance: *mut c_void) -> Self {
        let dpi = unsafe { GetDpiForSystem() };
        let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
        let hand_cursor = unsafe { LoadCursorW(null_mut(), IDC_HAND) };
        let arrow_cursor = unsafe { LoadCursorW(null_mut(), IDC_ARROW) };
        let app_icon = load_app_icon(hinstance, 256);
        let app_icon_small = load_app_icon(hinstance, 32);
        let taskbar_created_msg =
            unsafe { RegisterWindowMessageW(to_wide("TaskbarCreated").as_ptr()) };
        Self {
            cfg: Config::load(),
            running: false,
            deadline: None,
            overlay: None,
            overlay_hwnd: None,
            main_hwnd: null_mut(),
            edit_hwnd: null_mut(),
            hinstance,
            scale,
            layout: unsafe { zeroed() },
            cache: RefCell::new(GdiCache::new()),
            edit_focused: false,
            edit_ready: false,
            setting_edit_text: false,
            active_field: None,
            digit_buf: String::new(),
            replace_digits: false,
            hot: Hot::None,
            overlay_hot: Hot::None,
            mouse_tracking: false,
            overlay_tracking: false,
            hand_cursor,
            arrow_cursor,
            app_icon,
            app_icon_small,
            tray_icon_added: false,
            taskbar_created_msg,
            dyn_dc: null_mut(),
            dyn_bmp: null_mut(),
            dyn_old_bmp: null_mut(),
            dyn_rect: zero_rect(),
        }
    }

    fn create_windows(&mut self) {
        unsafe {
            let class_name = to_wide("TimerReminderNativeWnd");
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: self.hinstance,
                hIcon: self.app_icon,
                hCursor: self.arrow_cursor,
                hbrBackground: null_mut(),
                lpszMenuName: null(),
                lpszClassName: class_name.as_ptr(),
                hIconSm: self.app_icon_small,
            };
            RegisterClassExW(&wc);

            let style = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
            let mut rc = RECT {
                left: 0,
                top: 0,
                right: lw(self.scale, CLIENT_W),
                bottom: lw(self.scale, CLIENT_H),
            };
            AdjustWindowRectEx(&mut rc, style, 0, 0);
            let ww = rc.right - rc.left;
            let wh = rc.bottom - rc.top;
            let screen_w = GetSystemMetrics(SM_CXSCREEN);
            let screen_h = GetSystemMetrics(SM_CYSCREEN);
            let x = ((screen_w - ww) / 2).max(0);
            let y = ((screen_h - wh) / 2).max(0);
            let title = to_wide("定时提醒");
            let app_ptr: *mut TimerApp = self;
            let hwnd = CreateWindowExW(
                0,
                class_name.as_ptr(),
                title.as_ptr(),
                style,
                x,
                y,
                ww,
                wh,
                null_mut(),
                null_mut(),
                self.hinstance,
                app_ptr as *const c_void,
            );
            if hwnd.is_null() {
                panic!("无法创建主窗口");
            }
            self.main_hwnd = hwnd;

            let hdc = GetDC(hwnd);
            self.layout = {
                let painter = Painter::new(hdc, &self.cache);
                layout_main(self.scale, &painter)
            };
            ReleaseDC(hwnd, hdc);

            self.create_edit_control();
            ShowWindow(hwnd, SW_SHOWNORMAL);
            UpdateWindow(hwnd);
            SetFocus(hwnd);
        }
        self.add_tray_icon();
    }

    fn create_edit_control(&mut self) {
        unsafe {
            let cls = to_wide("Edit");
            let empty = to_wide("");
            let r = self.layout.edit_ctrl;
            let style = WS_CHILD
                | WS_VISIBLE
                | WS_TABSTOP
                | ((ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN | ES_NOHIDESEL) as u32);
            let edit = CreateWindowExW(
                0,
                cls.as_ptr(),
                empty.as_ptr(),
                style,
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                self.main_hwnd,
                null_mut(),
                self.hinstance,
                null(),
            );
            self.edit_hwnd = edit;
            let font = self.cache.borrow_mut().font(fpx(self.scale, 17.0), false);
            SendMessageW(edit, WM_SETFONT, font as WPARAM, 1);
            SendMessageW(edit, EM_SETLIMITTEXT, MAX_MESSAGE_CHARS as WPARAM, 0);
            let text = to_wide(&to_crlf(&self.cfg.message));
            self.setting_edit_text = true;
            SetWindowTextW(edit, text.as_ptr());
            self.setting_edit_text = false;
            let cue = to_wide("写下你想在屏幕上看到的提醒…");
            SendMessageW(edit, EM_SETCUEBANNER, 1, cue.as_ptr() as isize);
            self.edit_ready = true;
            EnableWindow(edit, 1);
        }
    }

    fn shutdown(&mut self) {
        self.remove_tray_icon();
        self.cfg.save();
    }

    // ───────────────────────── 状态与调度 ─────────────────────────

    fn tick(&mut self) {
        if self.running && self.overlay.is_none() {
            if let Some(deadline) = self.deadline {
                if Instant::now() >= deadline {
                    self.deadline = None;
                    self.show_overlay(false);
                    return;
                }
            }
        }

        if self.running && self.overlay.is_none() && unsafe { IsWindowVisible(self.main_hwnd) } != 0
        {
            // 只让右侧倒计时动态区域失效；该区域会先画进内存位图再一次贴屏，避免闪烁。
            let dyn_rect = self.dynamic_rect();
            unsafe {
                InvalidateRect(self.main_hwnd, &dyn_rect, 0);
            }
        }
    }

    fn start_schedule(&mut self) {
        if !self.cfg.is_valid() {
            return;
        }
        self.running = true;
        self.deadline = Some(Instant::now() + self.cfg.duration());
        unsafe {
            SetTimer(self.main_hwnd, TIMER_ID, 50, None);
            EnableWindow(self.edit_hwnd, 0);
        }
        self.cfg.save();
        self.invalidate_main(None);
    }

    fn stop_schedule(&mut self) {
        self.running = false;
        self.deadline = None;
        unsafe {
            KillTimer(self.main_hwnd, TIMER_ID);
            EnableWindow(self.edit_hwnd, 1);
        }
        self.cfg.save();
        self.invalidate_main(None);
    }

    fn remind_now(&mut self) {
        if !self.running || !self.cfg.is_valid() {
            return;
        }
        self.deadline = None;
        self.show_overlay(false);
    }

    fn preview_overlay(&mut self) {
        if !self.cfg.is_valid() {
            return;
        }
        self.cfg.save();
        self.show_overlay(true);
    }

    fn show_overlay(&mut self, preview: bool) {
        if self.overlay.is_some() {
            return;
        }
        let message = normalize_message_for_display(self.cfg.message.trim());
        self.overlay = Some(OverlayState {
            message,
            preview,
            triggered_at: Local::now(),
            period: self.cfg.duration(),
        });
        self.overlay_hot = Hot::None;
        self.overlay_tracking = false;
        let hwnd = self.create_overlay_window();
        self.overlay_hwnd = Some(hwnd);
        unsafe {
            InvalidateRect(hwnd, null(), 0);
        }
        if self.cfg.sound {
            play_sound();
        }
    }

    fn create_overlay_window(&self) -> HWND {
        unsafe {
            let cls = to_wide("TimerReminderNativeWnd");
            let title = to_wide("定时提醒");
            let hmon = MonitorFromWindow(self.main_hwnd, MONITOR_DEFAULTTONEAREST);
            let mut mi: MONITORINFO = zeroed();
            mi.cbSize = size_of::<MONITORINFO>() as u32;
            let rc = if GetMonitorInfoW(hmon, &mut mi) != 0 {
                mi.rcMonitor
            } else {
                RECT {
                    left: 0,
                    top: 0,
                    right: GetSystemMetrics(SM_CXSCREEN),
                    bottom: GetSystemMetrics(SM_CYSCREEN),
                }
            };
            let w = rc.right - rc.left;
            let h = rc.bottom - rc.top;
            let app_ptr: *mut TimerApp = self as *const _ as *mut _;
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                cls.as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                rc.left,
                rc.top,
                w,
                h,
                null_mut(),
                null_mut(),
                self.hinstance,
                app_ptr as *const c_void,
            );
            SetWindowPos(hwnd, HWND_TOPMOST, rc.left, rc.top, w, h, SWP_SHOWWINDOW);
            ShowWindow(hwnd, SW_SHOW);
            SetForegroundWindow(hwnd);
            SetFocus(hwnd);
            hwnd
        }
    }

    fn dismiss_overlay(&mut self, action: OverlayAction) {
        let Some(ov) = self.overlay.take() else {
            return;
        };
        if let Some(h) = self.overlay_hwnd.take() {
            unsafe {
                DestroyWindow(h);
            }
        }
        self.overlay_hot = Hot::None;
        self.overlay_tracking = false;

        if !ov.preview && self.running {
            match action {
                OverlayAction::Dismiss => {
                    // 关闭后开始全新一轮，避免关闭耗时较长时立刻再次弹出。
                    self.deadline = Some(Instant::now() + ov.period);
                }
                OverlayAction::Stop => {
                    self.running = false;
                    self.deadline = None;
                    unsafe {
                        KillTimer(self.main_hwnd, TIMER_ID);
                        EnableWindow(self.edit_hwnd, 1);
                    }
                    self.cfg.save();
                }
            }
        }

        self.invalidate_main(None);
        if unsafe { IsWindowVisible(self.main_hwnd) } != 0 {
            unsafe {
                SetForegroundWindow(self.main_hwnd);
                SetFocus(self.main_hwnd);
            }
        }
    }

    fn tray_nid(&self, flags: NOTIFY_ICON_DATA_FLAGS) -> NOTIFYICONDATAW {
        let mut nid: NOTIFYICONDATAW = unsafe { zeroed() };
        nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = self.main_hwnd;
        nid.uID = TRAY_ICON_ID;
        nid.uFlags = flags;
        nid.uCallbackMessage = WM_TRAY_CALLBACK;
        nid.hIcon = self.app_icon_small;
        for (dst, src) in nid.szTip.iter_mut().zip("定时提醒".encode_utf16()) {
            *dst = src;
        }
        nid
    }

    fn add_tray_icon(&mut self) {
        if self.tray_icon_added || self.main_hwnd.is_null() {
            return;
        }
        let nid = self.tray_nid(NIF_MESSAGE | NIF_ICON | NIF_TIP);
        let ok = unsafe { Shell_NotifyIconW(NIM_ADD, &nid) };
        if ok != 0 {
            self.tray_icon_added = true;
        }
    }

    fn remove_tray_icon(&mut self) {
        if !self.tray_icon_added || self.main_hwnd.is_null() {
            self.tray_icon_added = false;
            return;
        }
        let nid = self.tray_nid(0);
        unsafe {
            Shell_NotifyIconW(NIM_DELETE, &nid);
        }
        self.tray_icon_added = false;
    }

    /// 点击窗口关闭按钮：隐藏主窗口到通知区域，定时与全屏提醒继续在后台工作。
    fn hide_to_tray(&mut self) {
        self.add_tray_icon();
        unsafe {
            ShowWindow(self.main_hwnd, SW_HIDE);
        }
    }

    fn show_main_from_tray(&mut self) {
        if self.main_hwnd.is_null() {
            return;
        }
        unsafe {
            if IsIconic(self.main_hwnd) != 0 {
                ShowWindow(self.main_hwnd, SW_RESTORE);
            } else {
                ShowWindow(self.main_hwnd, SW_SHOWNORMAL);
            }
            ShowWindow(self.main_hwnd, SW_SHOW);
            SetForegroundWindow(self.main_hwnd);
            SetFocus(self.main_hwnd);
        }
        self.invalidate_main(None);
    }

    fn on_tray_message(&mut self, mouse_msg: u32) {
        match mouse_msg {
            WM_LBUTTONUP | WM_LBUTTONDBLCLK => self.show_main_from_tray(),
            WM_RBUTTONUP => self.show_tray_menu(),
            _ => {}
        }
    }

    fn show_tray_menu(&mut self) {
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            let open = to_wide("打开主界面");
            let quit = to_wide("退出");
            AppendMenuW(menu, MF_STRING, MENU_OPEN as usize, open.as_ptr());
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            AppendMenuW(menu, MF_STRING, MENU_EXIT as usize, quit.as_ptr());
            let mut pt: POINT = zeroed();
            GetCursorPos(&mut pt);
            // 托盘弹出菜单要求先把宿主窗口切到前台，否则点击菜单外部时菜单不会自动消失。
            SetForegroundWindow(self.main_hwnd);
            let cmd = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN | TPM_RIGHTALIGN,
                pt.x,
                pt.y,
                0,
                self.main_hwnd,
                null(),
            );
            DestroyMenu(menu);
            PostMessageW(self.main_hwnd, WM_NULL, 0, 0);
            match cmd as u32 {
                MENU_OPEN => self.show_main_from_tray(),
                MENU_EXIT => self.exit_app(),
                _ => {}
            }
        }
    }

    /// 托盘菜单“退出”才真正结束进程：摘掉托盘图标、关闭窗口并退出消息循环。
    fn exit_app(&mut self) {
        self.remove_tray_icon();
        self.running = false;
        self.deadline = None;
        self.overlay = None;
        unsafe {
            KillTimer(self.main_hwnd, TIMER_ID);
            if let Some(h) = self.overlay_hwnd.take() {
                DestroyWindow(h);
            }
            if !self.main_hwnd.is_null() {
                DestroyWindow(self.main_hwnd);
                self.main_hwnd = null_mut();
            }
        }
        self.cfg.save();
    }

    fn invalidate_main(&self, rect: Option<&RECT>) {
        if self.main_hwnd.is_null() {
            return;
        }
        unsafe {
            InvalidateRect(self.main_hwnd, rect.map_or(null(), |r| r as *const RECT), 0);
        }
    }

    // ───────────────────────── 消息分发 ─────────────────────────

    fn handle_message(&mut self, hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        let is_main = hwnd == self.main_hwnd;

        // 资源管理器重启后会广播 TaskbarCreated，收到后重新添加托盘图标。
        if is_main && self.taskbar_created_msg != 0 && msg == self.taskbar_created_msg {
            self.tray_icon_added = false;
            self.add_tray_icon();
            return 0;
        }

        if is_main {
            match msg {
                WM_PAINT => {
                    self.paint_main(hwnd);
                    return 0;
                }
                WM_TIMER => {
                    if wparam == TIMER_ID {
                        self.tick();
                    }
                    return 0;
                }
                WM_LBUTTONDOWN => {
                    self.on_main_click(lo_word(lparam), hi_word(lparam));
                    return 0;
                }
                WM_MOUSEMOVE => {
                    self.on_main_mouse_move(lo_word(lparam), hi_word(lparam));
                    return 0;
                }
                WM_MOUSELEAVE => {
                    self.mouse_tracking = false;
                    if self.hot != Hot::None {
                        self.hot = Hot::None;
                        self.invalidate_main(None);
                    }
                    return 0;
                }
                WM_KEYDOWN => {
                    self.on_main_keydown(wparam as u16);
                    return 0;
                }
                WM_CHAR => {
                    self.on_main_char(wparam as u32);
                    return 0;
                }
                WM_COMMAND => {
                    self.on_command(wparam, lparam);
                    return 0;
                }
                WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC => {
                    return self.on_ctlcolor(wparam as *mut c_void);
                }
                WM_SETCURSOR => {
                    if ((lparam as usize) & 0xFFFF) as u32 == HTCLIENT && self.hot_is_clickable() {
                        unsafe {
                            SetCursor(self.hand_cursor);
                        }
                        return 1;
                    }
                }
                WM_TRAY_CALLBACK => {
                    if wparam as u32 == TRAY_ICON_ID {
                        self.on_tray_message((lparam as usize & 0xFFFF) as u32);
                    }
                    return 0;
                }
                WM_CLOSE => {
                    self.hide_to_tray();
                    return 0;
                }
                WM_DESTROY => {
                    unsafe {
                        PostQuitMessage(0);
                    }
                    return 0;
                }
                _ => {}
            }
        } else {
            match msg {
                WM_PAINT => {
                    self.paint_overlay(hwnd);
                    return 0;
                }
                WM_KEYDOWN => {
                    let vk = wparam as u16;
                    if vk == VK_RETURN || vk == VK_SPACE || vk == VK_ESCAPE {
                        self.dismiss_overlay(OverlayAction::Dismiss);
                        return 0;
                    }
                }
                WM_LBUTTONDOWN => {
                    self.on_overlay_click(hwnd, lo_word(lparam), hi_word(lparam));
                    return 0;
                }
                WM_MOUSEMOVE => {
                    self.on_overlay_mouse_move(hwnd, lo_word(lparam), hi_word(lparam));
                    return 0;
                }
                WM_MOUSELEAVE => {
                    self.overlay_tracking = false;
                    if self.overlay_hot != Hot::None {
                        self.overlay_hot = Hot::None;
                        unsafe {
                            InvalidateRect(hwnd, null(), 0);
                        }
                    }
                    return 0;
                }
                WM_SETCURSOR => {
                    if ((lparam as usize) & 0xFFFF) as u32 == HTCLIENT
                        && self.overlay_hot != Hot::None
                    {
                        unsafe {
                            SetCursor(self.hand_cursor);
                        }
                        return 1;
                    }
                }
                WM_CLOSE => {
                    self.dismiss_overlay(OverlayAction::Dismiss);
                    return 0;
                }
                WM_DESTROY => {
                    return 0;
                }
                _ => {}
            }
        }

        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    // ───────────────────────── 主界面输入 ─────────────────────────

    fn on_ctlcolor(&self, hdc: *mut c_void) -> LRESULT {
        unsafe {
            SetBkMode(hdc, TRANSPARENT as i32);
            SetBkColor(hdc, FIELD.colorref());
            SetTextColor(
                hdc,
                if self.running {
                    mix(INK, FIELD, 130).colorref()
                } else {
                    INK.colorref()
                },
            );
        }
        self.cache.borrow_mut().brush(FIELD) as LRESULT
    }

    fn on_command(&mut self, wparam: WPARAM, lparam: LPARAM) {
        let note = ((wparam >> 16) & 0xFFFF) as u32;
        let ctl = lparam as HWND;
        if ctl != self.edit_hwnd {
            return;
        }
        match note {
            EN_CHANGE => {
                if !self.edit_ready || self.setting_edit_text {
                    return;
                }
                let raw = self.read_edit_text();
                let mut text = normalize_edit_text(&raw);
                truncate_chars(&mut text, MAX_MESSAGE_CHARS);
                self.cfg.message = text;
                self.cfg.save();
                self.invalidate_main(None);
            }
            EN_SETFOCUS => {
                self.edit_focused = true;
                self.active_field = None;
                let r = self.layout.edit_box;
                self.invalidate_main(Some(&r));
            }
            EN_KILLFOCUS => {
                self.edit_focused = false;
                let r = self.layout.edit_box;
                self.invalidate_main(Some(&r));
            }
            _ => {}
        }
    }

    fn read_edit_text(&self) -> String {
        unsafe {
            let len = GetWindowTextLengthW(self.edit_hwnd);
            if len <= 0 {
                return String::new();
            }
            let mut buf = vec![0u16; len as usize + 1];
            let copied = GetWindowTextW(self.edit_hwnd, buf.as_mut_ptr(), buf.len() as i32);
            if copied <= 0 {
                return String::new();
            }
            String::from_utf16_lossy(&buf[..copied as usize])
        }
    }

    fn status_controls(&self) -> StatusControls {
        let s = self.scale;
        let pad = if self.running { 48.0_f32 } else { 39.0_f32 };
        let x = 646.0_f32;
        let y = 114.0 + pad;
        let w = 264.0_f32;
        let pill = lrect(s, x, y, 80.0, 28.0);
        let ring_top = y + 43.0;
        let cx = ((x + w * 0.5) * s).round() as i32;
        let cy = ((ring_top + 106.0) * s).round() as i32;
        let ring_radius = lw(s, 100.0);
        let ring_stroke = lw(s, 11.0).max(2);
        let info_top = ring_top + 212.0 + 11.0;
        let info = lrect(s, x, info_top, w, 20.0);
        let line_y = info_top + 20.0 + 14.0;
        let line = lrect(s, x, line_y, w, 1.0);
        let btns_top = line_y + 1.0 + 15.0;

        let mut sc = StatusControls {
            pill,
            ring_center: POINT { x: cx, y: cy },
            ring_radius,
            ring_stroke,
            info,
            line,
            start: zero_rect(),
            preview: self.layout.preview_btn,
            remind: zero_rect(),
            stop: zero_rect(),
            hint: zero_rect(),
        };
        if self.running {
            let bw = (w - 10.0) / 2.0;
            sc.remind = lrect(s, x, btns_top, bw, 50.0);
            sc.stop = lrect(s, x + bw + 10.0, btns_top, bw, 50.0);
            sc.hint = lrect(s, x, btns_top + 50.0 + 13.0, w, 20.0);
        } else {
            sc.start = lrect(s, x, btns_top, w, 54.0);
            sc.hint = lrect(s, x, btns_top + 54.0 + 5.0 + 30.0 + 2.0, w, 20.0);
        }
        sc
    }

    fn hit_test_main(&self, x: i32, y: i32) -> Hot {
        let l = &self.layout;
        if !self.running {
            for i in 0..3 {
                if point_in(l.fields[i], x, y) {
                    return Hot::Field(i);
                }
            }
            for i in 0..PRESETS.len() {
                if point_in(l.presets[i], x, y) {
                    return Hot::Preset(i);
                }
            }
            if point_in(l.toggle, x, y) {
                return Hot::Toggle;
            }
        }
        let sc = self.status_controls();
        if self.running {
            if point_in(sc.remind, x, y) {
                return Hot::RemindNow;
            }
            if point_in(sc.stop, x, y) {
                return Hot::Stop;
            }
        } else {
            if point_in(sc.start, x, y) {
                return Hot::Start;
            }
            if point_in(sc.preview, x, y) {
                return Hot::Preview;
            }
        }
        Hot::None
    }

    fn hot_is_clickable(&self) -> bool {
        match self.hot {
            Hot::Field(_) | Hot::Preset(_) | Hot::Toggle => !self.running,
            Hot::Start | Hot::Preview => !self.running && self.cfg.is_valid(),
            Hot::RemindNow | Hot::Stop => self.running,
            _ => self.overlay_hot != Hot::None,
        }
    }

    fn on_main_mouse_move(&mut self, x: i32, y: i32) {
        let new_hot = self.hit_test_main(x, y);
        if new_hot != self.hot {
            self.hot = new_hot;
            self.invalidate_main(None);
        }
        if !self.mouse_tracking {
            self.mouse_tracking = true;
            unsafe {
                let mut tme: TRACKMOUSEEVENT = zeroed();
                tme.cbSize = size_of::<TRACKMOUSEEVENT>() as u32;
                tme.dwFlags = TME_LEAVE;
                tme.hwndTrack = self.main_hwnd;
                TrackMouseEvent(&mut tme);
            }
        }
    }

    fn field_value(&self, idx: usize) -> u32 {
        match idx {
            0 => self.cfg.hours,
            1 => self.cfg.minutes,
            _ => self.cfg.seconds,
        }
    }

    fn field_max(idx: usize) -> u32 {
        match idx {
            0 => MAX_HOURS,
            1 => MAX_MINUTES,
            _ => MAX_SECONDS,
        }
    }

    fn set_field_value(&mut self, idx: usize, value: u32) {
        let value = value.min(Self::field_max(idx));
        match idx {
            0 => self.cfg.hours = value,
            1 => self.cfg.minutes = value,
            _ => self.cfg.seconds = value,
        }
    }

    fn focus_field(&mut self, idx: usize) {
        self.blur_field(true);
        self.active_field = Some(idx);
        self.digit_buf = self.field_value(idx).to_string();
        self.replace_digits = true;
        unsafe {
            SetFocus(self.main_hwnd);
        }
        self.invalidate_main(None);
    }

    fn blur_field(&mut self, save: bool) {
        let Some(idx) = self.active_field.take() else {
            return;
        };
        let value = self.digit_buf.parse::<u32>().unwrap_or(0);
        self.set_field_value(idx, value);
        self.digit_buf.clear();
        self.replace_digits = false;
        if save {
            self.cfg.save();
        }
    }

    fn on_main_click(&mut self, x: i32, y: i32) {
        let hit = self.hit_test_main(x, y);
        match hit {
            Hot::Field(i) => {
                if !self.running {
                    self.hot = Hot::Field(i);
                    self.focus_field(i);
                }
            }
            Hot::Preset(i) => {
                if !self.running {
                    self.blur_field(true);
                    self.cfg.set_from_seconds(PRESETS[i].1);
                    self.cfg.save();
                    self.invalidate_main(None);
                }
            }
            Hot::Toggle => {
                if !self.running {
                    self.blur_field(true);
                    self.cfg.sound = !self.cfg.sound;
                    self.cfg.save();
                    self.invalidate_main(None);
                }
            }
            Hot::Start => {
                self.blur_field(true);
                if self.cfg.is_valid() {
                    self.start_schedule();
                } else {
                    unsafe {
                        SetFocus(self.main_hwnd);
                    }
                }
            }
            Hot::Preview => {
                self.blur_field(true);
                if self.cfg.is_valid() {
                    self.preview_overlay();
                } else {
                    unsafe {
                        SetFocus(self.main_hwnd);
                    }
                }
            }
            Hot::RemindNow => {
                if self.running {
                    self.remind_now();
                }
            }
            Hot::Stop => {
                if self.running {
                    self.stop_schedule();
                }
            }
            _ => {
                self.blur_field(true);
                unsafe {
                    SetFocus(self.main_hwnd);
                }
                self.invalidate_main(None);
            }
        }
    }

    fn on_main_keydown(&mut self, vk: u16) {
        let Some(idx) = self.active_field else {
            return;
        };
        match vk {
            VK_UP | VK_DOWN => {
                let cur = self.field_value(idx) as i32;
                let delta = if vk == VK_UP { 1 } else { -1 };
                let next = (cur + delta).clamp(0, Self::field_max(idx) as i32) as u32;
                self.set_field_value(idx, next);
                self.digit_buf = next.to_string();
                self.replace_digits = true;
                self.cfg.save();
                self.invalidate_main(None);
            }
            VK_TAB => {
                let next = (idx + 1) % 3;
                self.blur_field(true);
                self.focus_field(next);
            }
            VK_ESCAPE => {
                self.blur_field(true);
                self.invalidate_main(None);
            }
            _ => {}
        }
    }

    fn on_main_char(&mut self, ch: u32) {
        let Some(idx) = self.active_field else {
            return;
        };
        let ch = char::from_u32(ch).unwrap_or('\0');
        if ch.is_ascii_digit() {
            if self.replace_digits {
                self.digit_buf.clear();
                self.replace_digits = false;
            }
            if self.digit_buf.len() < 2 {
                self.digit_buf.push(ch);
            }
            let parsed = self.digit_buf.parse::<u32>().unwrap_or(0);
            let max = Self::field_max(idx);
            if parsed > max {
                self.set_field_value(idx, max);
                self.digit_buf = max.to_string();
            } else {
                self.set_field_value(idx, parsed);
            }
            self.cfg.save();
            self.invalidate_main(None);
        } else if ch == '\u{8}' {
            if self.replace_digits {
                self.digit_buf.clear();
                self.replace_digits = false;
            } else {
                self.digit_buf.pop();
            }
            let parsed = self.digit_buf.parse::<u32>().unwrap_or(0);
            self.set_field_value(idx, parsed);
            self.cfg.save();
            self.invalidate_main(None);
        } else if ch == '\t' {
            let next = (idx + 1) % 3;
            self.blur_field(true);
            self.focus_field(next);
            self.invalidate_main(None);
        } else if ch == '\r' || ch == '\n' {
            self.blur_field(true);
            self.invalidate_main(None);
        } else if ch == '\u{1b}' {
            self.blur_field(true);
            self.invalidate_main(None);
        }
    }

    // ───────────────────────── 全屏弹窗输入 ─────────────────────────

    fn on_overlay_click(&mut self, hwnd: HWND, x: i32, y: i32) {
        let Some(preview) = self.overlay.as_ref().map(|o| o.preview) else {
            return;
        };
        let mut rc = zero_rect();
        unsafe {
            GetClientRect(hwnd, &mut rc);
        }
        let hdc = unsafe { GetDC(hwnd) };
        let metrics = {
            let p = Painter::new(hdc, &self.cache);
            overlay_metrics(
                &p,
                rc.right - rc.left,
                rc.bottom - rc.top,
                preview,
                self.scale,
            )
        };
        unsafe {
            ReleaseDC(hwnd, hdc);
        }

        if point_in(metrics.primary, x, y) {
            self.dismiss_overlay(OverlayAction::Dismiss);
        } else if metrics.stop_visible && point_in(metrics.stop, x, y) {
            self.dismiss_overlay(OverlayAction::Stop);
        }
    }

    fn on_overlay_mouse_move(&mut self, hwnd: HWND, x: i32, y: i32) {
        let Some(preview) = self.overlay.as_ref().map(|o| o.preview) else {
            return;
        };
        let mut rc = zero_rect();
        unsafe {
            GetClientRect(hwnd, &mut rc);
        }
        let hdc = unsafe { GetDC(hwnd) };
        let mut new_hot = Hot::None;
        {
            let p = Painter::new(hdc, &self.cache);
            let metrics = overlay_metrics(
                &p,
                rc.right - rc.left,
                rc.bottom - rc.top,
                preview,
                self.scale,
            );
            if point_in(metrics.primary, x, y) {
                new_hot = Hot::OverlayPrimary;
            } else if metrics.stop_visible && point_in(metrics.stop, x, y) {
                new_hot = Hot::OverlayStop;
            }
        }
        unsafe {
            ReleaseDC(hwnd, hdc);
        }
        if new_hot != self.overlay_hot {
            self.overlay_hot = new_hot;
            unsafe {
                InvalidateRect(hwnd, null(), 0);
            }
        }
        if !self.overlay_tracking {
            self.overlay_tracking = true;
            unsafe {
                let mut tme: TRACKMOUSEEVENT = zeroed();
                tme.cbSize = size_of::<TRACKMOUSEEVENT>() as u32;
                tme.dwFlags = TME_LEAVE;
                tme.hwndTrack = hwnd;
                TrackMouseEvent(&mut tme);
            }
        }
    }

    // ───────────────────────── 主界面绘制 ─────────────────────────

    fn paint_main(&mut self, hwnd: HWND) {
        unsafe {
            let mut ps: PAINTSTRUCT = zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            let dyn_rect = self.dynamic_rect();
            // 计时过程中由 WM_TIMER 触发的局部重绘：走内存位图双缓冲后一次 BitBlt。
            if self.running && self.overlay.is_none() && rect_contains(dyn_rect, ps.rcPaint) {
                self.paint_dynamic_buffered(hwnd, hdc);
            } else {
                self.draw_main(hdc);
            }
            EndPaint(hwnd, &ps);
        }
    }

    /// 计时时每 50ms 变化的区域：圆环、倒计时数字、说明与“下次提醒”一行。
    fn dynamic_rect(&self) -> RECT {
        let sc = self.status_controls();
        let cx = sc.ring_center.x;
        let cy = sc.ring_center.y;
        let reach = sc.ring_radius + sc.ring_stroke / 2 + 2;
        RECT {
            left: sc.info.left.min(cx - reach),
            top: cy - reach,
            right: sc.info.right.max(cx + reach),
            bottom: sc.info.bottom.max(cy + reach) + 2,
        }
    }

    fn release_dyn_buffer(&mut self) {
        unsafe {
            if !self.dyn_dc.is_null() {
                if !self.dyn_old_bmp.is_null() {
                    SelectObject(self.dyn_dc, self.dyn_old_bmp);
                }
                if !self.dyn_bmp.is_null() {
                    DeleteObject(self.dyn_bmp as HGDIOBJ);
                }
                DeleteDC(self.dyn_dc);
            }
        }
        self.dyn_dc = null_mut();
        self.dyn_bmp = null_mut();
        self.dyn_old_bmp = null_mut();
        self.dyn_rect = zero_rect();
    }

    fn ensure_dyn_buffer(&mut self, hwnd: HWND) {
        let r = self.dynamic_rect();
        if !self.dyn_dc.is_null()
            && self.dyn_rect.left == r.left
            && self.dyn_rect.top == r.top
            && self.dyn_rect.right == r.right
            && self.dyn_rect.bottom == r.bottom
        {
            return;
        }
        self.release_dyn_buffer();
        let w = r.right - r.left;
        let h = r.bottom - r.top;
        if w <= 0 || h <= 0 {
            return;
        }
        unsafe {
            let screen_dc = GetDC(hwnd);
            let dc = CreateCompatibleDC(screen_dc);
            let bmp = CreateCompatibleBitmap(screen_dc, w, h);
            ReleaseDC(hwnd, screen_dc);
            if dc.is_null() || bmp.is_null() {
                if !dc.is_null() {
                    DeleteDC(dc);
                }
                if !bmp.is_null() {
                    DeleteObject(bmp as HGDIOBJ);
                }
                return;
            }
            let old = SelectObject(dc, bmp as HGDIOBJ);
            self.dyn_dc = dc;
            self.dyn_bmp = bmp;
            self.dyn_old_bmp = old;
            self.dyn_rect = r;
        }
    }

    fn paint_dynamic_buffered(&mut self, hwnd: HWND, hdc: HDC) {
        self.ensure_dyn_buffer(hwnd);
        if self.dyn_dc.is_null() {
            self.draw_main(hdc);
            return;
        }
        let r = self.dyn_rect;
        let mem_dc = self.dyn_dc;
        unsafe {
            SetViewportOrgEx(mem_dc, -r.left, -r.top, null_mut());
            {
                let p = Painter::new(mem_dc, &self.cache);
                p.fill_rect(r, DARK_CARD);
                let s = self.scale;
                let fp = |size: f32| fpx(s, size);
                let px = |v: f32| lw(s, v);
                self.draw_status_dynamic(&p, &fp, &px);
            }
            SetViewportOrgEx(mem_dc, 0, 0, null_mut());
            BitBlt(
                hdc,
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                mem_dc,
                0,
                0,
                SRCCOPY,
            );
        }
    }

    fn draw_main(&self, hdc: *mut c_void) {
        let p = Painter::new(hdc, &self.cache);
        let s = self.scale;
        let fp = |size: f32| fpx(s, size);
        let px = |v: f32| lw(s, v);

        let full = RECT {
            left: 0,
            top: 0,
            right: px(CLIENT_W),
            bottom: px(CLIENT_H),
        };
        p.fill_rect(full, BG);

        self.draw_header(&p, s, fp, px);
        self.draw_period_card(&p, s, fp, px);
        self.draw_message_card(&p, fp, px);
        self.draw_status_card(&p, s, fp, px);
    }

    fn draw_header(
        &self,
        p: &Painter<'_>,
        s: f32,
        fp: impl Fn(f32) -> i32,
        px: impl Fn(f32) -> i32,
    ) {
        let logo = self.layout.logo;
        let cx = (logo.left + logo.right) / 2;
        let cy = (logo.top + logo.bottom) / 2;
        let ring_r = px(19.0);
        let stroke = px(3.0).max(2);
        p.ellipse(
            RECT {
                left: cx - ring_r,
                top: cy - ring_r,
                right: cx + ring_r,
                bottom: cy + ring_r,
            },
            None,
            Some((stroke, ACCENT)),
        );
        p.line(cx, cy, cx, cy - px(11.0), stroke, INK);
        p.line(cx, cy, cx + px(8.0), cy + px(5.0), stroke, INK);
        let dot = px(3.0);
        p.ellipse(
            RECT {
                left: cx - dot,
                top: cy - dot,
                right: cx + dot,
                bottom: cy + dot,
            },
            Some(ACCENT),
            None,
        );

        let title_rect = lrect(s, 86.0, 23.0, 380.0, 38.0);
        p.text(
            "定时提醒",
            fp(27.0),
            true,
            INK,
            title_rect,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
        let sub_rect = lrect(s, 87.0, 59.0, 560.0, 24.0);
        p.text(
            "自定义周期 · 全屏提醒 · 不错过重要的事",
            fp(13.0),
            false,
            INK_SOFT,
            sub_rect,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );

        let badge_text = "设置自动保存";
        let badge_tw = p.text_width(badge_text, fp(12.5), false) as f32 / s;
        let badge_w = (badge_tw + 42.0).max(96.0);
        let badge = lrect(s, 934.0 - badge_w, 36.0, badge_w, 28.0);
        p.round_rect(
            badge,
            px(14.0),
            Some(BADGE_BG),
            Some((px(1.0).max(1), CARD_BORDER)),
        );
        let dot_cx = badge.left + px(15.0);
        let dot_cy = (badge.top + badge.bottom) / 2;
        let gd = px(3.5);
        p.ellipse(
            RECT {
                left: dot_cx - gd,
                top: dot_cy - gd,
                right: dot_cx + gd,
                bottom: dot_cy + gd,
            },
            Some(GREEN_DOT),
            None,
        );
        let badge_text_rect = RECT {
            left: badge.left + px(25.0),
            right: badge.right,
            top: badge.top,
            bottom: badge.bottom,
        };
        p.text(
            badge_text,
            fp(12.5),
            false,
            INK_SOFT,
            badge_text_rect,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
    }

    fn draw_period_card(
        &self,
        p: &Painter<'_>,
        s: f32,
        fp: impl Fn(f32) -> i32,
        px: impl Fn(f32) -> i32,
    ) {
        let l = &self.layout;
        p.round_rect(
            l.period_card,
            px(22.0),
            Some(CARD),
            Some((px(1.0).max(1), CARD_BORDER)),
        );
        let inner = l.period_inner;
        let header = RECT {
            left: inner.left,
            right: inner.right,
            top: inner.top,
            bottom: inner.top + px(24.0),
        };
        p.text(
            "提醒周期",
            fp(16.0),
            true,
            INK,
            header,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
        p.text(
            "到点后全屏显示",
            fp(12.0),
            false,
            INK_MUTED,
            header,
            DT_RIGHT | DT_VCENTER | DT_SINGLELINE,
        );

        let labels = ["小时", "分钟", "秒"];
        let values = [
            format!("{:02}", self.cfg.hours),
            format!("{:02}", self.cfg.minutes),
            format!("{:02}", self.cfg.seconds),
        ];
        for i in 0..3 {
            let r = l.fields[i];
            let active = !self.running && self.active_field == Some(i);
            let hovered = !self.running && self.hot == Hot::Field(i);
            let border = if active {
                (px(1.6).max(2), ACCENT)
            } else if hovered {
                (px(1.2).max(1), mix(ACCENT, FIELD, 155))
            } else {
                (px(1.0).max(1), FIELD_BORDER)
            };
            p.round_rect(r, px(16.0), Some(FIELD), Some(border));
            let label_color = if self.running {
                mix(INK_MUTED, FIELD, 125)
            } else {
                INK_MUTED
            };
            let label_rect = RECT {
                left: r.left + px(14.0),
                right: r.right - px(8.0),
                top: r.top + px(7.0),
                bottom: r.top + px(27.0),
            };
            p.text(
                labels[i],
                fp(12.0),
                false,
                label_color,
                label_rect,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE,
            );
            let shown = if active {
                if self.digit_buf.is_empty() {
                    "0".to_owned()
                } else {
                    self.digit_buf.clone()
                }
            } else {
                values[i].clone()
            };
            let value_color = if self.running {
                mix(INK_MUTED, FIELD, 150)
            } else {
                INK
            };
            let value_rect = RECT {
                left: r.left + px(14.0),
                right: r.right - px(8.0),
                top: r.top + px(27.0),
                bottom: r.bottom - px(3.0),
            };
            p.text(
                &shown,
                fp(27.0),
                true,
                value_color,
                value_rect,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE,
            );
        }

        let total = self.cfg.total_seconds();
        for (i, (label, secs)) in PRESETS.iter().enumerate() {
            let r = l.presets[i];
            let selected = total == *secs;
            let hovered = !self.running && self.hot == Hot::Preset(i);
            let fill = if selected {
                ACCENT_SOFT
            } else if hovered {
                CARD
            } else {
                FIELD
            };
            let stroke = if selected {
                (px(1.2).max(2), ACCENT)
            } else if hovered {
                (px(1.0).max(1), ACCENT)
            } else if self.running {
                (px(1.0).max(1), mix(FIELD_BORDER, CARD, 130))
            } else {
                (px(1.0).max(1), FIELD_BORDER)
            };
            let text_color = if self.running {
                mix(INK_MUTED, CARD, 125)
            } else if selected {
                ACCENT_DEEP
            } else if hovered {
                INK
            } else {
                INK_SOFT
            };
            p.round_rect(r, px(15.0), Some(fill), Some(stroke));
            p.text(
                label,
                fp(13.0),
                false,
                text_color,
                r,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
        }

        let hint = if self.running {
            "计时中，停止后可修改周期与提醒内容"
        } else {
            "点击数字直接输入，上下键微调"
        };
        let hint_color = if self.running { ACCENT_DEEP } else { INK_MUTED };
        let hint_rect = lrect(s, 46.0, 268.0, 538.0, 20.0);
        p.text(
            hint,
            fp(12.0),
            false,
            hint_color,
            hint_rect,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
    }

    fn draw_message_card(&self, p: &Painter<'_>, fp: impl Fn(f32) -> i32, px: impl Fn(f32) -> i32) {
        let l = &self.layout;
        p.round_rect(
            l.message_card,
            px(22.0),
            Some(CARD),
            Some((px(1.0).max(1), CARD_BORDER)),
        );
        let inner = l.message_inner;
        let header = RECT {
            left: inner.left,
            right: inner.right,
            top: inner.top,
            bottom: inner.top + px(24.0),
        };
        p.text(
            "提醒内容",
            fp(16.0),
            true,
            INK,
            header,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
        p.text(
            "全屏大字显示 · 支持多行",
            fp(12.0),
            false,
            INK_MUTED,
            header,
            DT_RIGHT | DT_VCENTER | DT_SINGLELINE,
        );

        let box_r = l.edit_box;
        let box_stroke = if !self.running && self.edit_focused {
            (px(1.6).max(2), ACCENT)
        } else {
            (px(1.0).max(1), FIELD_BORDER)
        };
        p.round_rect(box_r, px(16.0), Some(FIELD), Some(box_stroke));

        // 底部一行：提示音开关、说明、字数计数。
        let row_top = box_r.bottom + px(12.0);
        let row_bottom = row_top + px(30.0);
        let row_cy = (row_top + row_bottom) / 2;
        let toggle = l.toggle;
        let enabled = !self.running;
        let hovered = enabled && self.hot == Hot::Toggle;
        let track_fill = if self.cfg.sound {
            if !enabled {
                mix(ACCENT, CARD, 110)
            } else if hovered {
                ACCENT_HOVER
            } else {
                ACCENT
            }
        } else if !enabled {
            mix(TOGGLE_OFF, CARD, 130)
        } else {
            TOGGLE_OFF
        };
        p.round_rect(
            toggle,
            (toggle.bottom - toggle.top) / 2,
            Some(track_fill),
            None,
        );
        let knob_r = px(9.0);
        let knob_cx = if self.cfg.sound {
            toggle.right - px(12.0)
        } else {
            toggle.left + px(12.0)
        };
        let knob_cy = (toggle.top + toggle.bottom) / 2;
        p.ellipse(
            RECT {
                left: knob_cx - knob_r,
                top: knob_cy - knob_r,
                right: knob_cx + knob_r,
                bottom: knob_cy + knob_r,
            },
            Some(if enabled { CARD } else { mix(CARD, CARD, 0) }),
            None,
        );

        let sound_text_rect = RECT {
            left: toggle.right + px(8.0),
            right: inner.right - px(80.0),
            top: row_top,
            bottom: row_bottom,
        };
        let sound_color = if enabled {
            INK_SOFT
        } else {
            mix(INK_SOFT, CARD, 150)
        };
        p.text(
            "弹出时播放提示音",
            fp(13.5),
            false,
            sound_color,
            sound_text_rect,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );

        let count = self.cfg.message.chars().count();
        let count_color = if count == 0 {
            DANGER
        } else if count >= MAX_MESSAGE_CHARS {
            ACCENT_DEEP
        } else {
            INK_MUTED
        };
        let count_rect = RECT {
            left: inner.right - px(100.0),
            right: inner.right,
            top: row_top,
            bottom: row_bottom,
        };
        let count_text = format!("{count} / {MAX_MESSAGE_CHARS}");
        p.text(
            &count_text,
            fp(12.5),
            false,
            count_color,
            count_rect,
            DT_RIGHT | DT_VCENTER | DT_SINGLELINE,
        );
        let _ = row_cy;
    }

    fn draw_status_card(
        &self,
        p: &Painter<'_>,
        s: f32,
        fp: impl Fn(f32) -> i32,
        px: impl Fn(f32) -> i32,
    ) {
        let l = &self.layout;
        p.round_rect(
            l.status_card,
            px(24.0),
            Some(DARK_CARD),
            Some((px(1.0).max(1), DARK_BORDER)),
        );
        let inner = l.status_inner;
        let sc = self.status_controls();
        let running = self.running;
        let valid = self.cfg.is_valid();
        let period_label_text = self.cfg.period_label();

        // 顶部状态胶囊 + 周期说明
        p.round_rect(
            sc.pill,
            (sc.pill.bottom - sc.pill.top) / 2,
            Some(DARK_PILL_BG),
            Some((px(1.0).max(1), DARK_PILL_BORDER)),
        );
        let pill_cy = (sc.pill.top + sc.pill.bottom) / 2;
        let dot_cx = sc.pill.left + px(16.0);
        let dot_r = px(4.0);
        p.ellipse(
            RECT {
                left: dot_cx - dot_r,
                top: pill_cy - dot_r,
                right: dot_cx + dot_r,
                bottom: pill_cy + dot_r,
            },
            Some(if running { ACCENT } else { DARK_PILL_DOT_OFF }),
            None,
        );
        let pill_text_rect = RECT {
            left: sc.pill.left + px(27.0),
            right: sc.pill.right,
            top: sc.pill.top,
            bottom: sc.pill.bottom,
        };
        p.text(
            if running { "计时中" } else { "待开始" },
            fp(12.5),
            true,
            if running {
                ACCENT_HOVER
            } else {
                DARK_MUTED_LIGHT
            },
            pill_text_rect,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
        let cycle_rect = RECT {
            left: inner.left,
            right: inner.right,
            top: sc.pill.top,
            bottom: sc.pill.bottom,
        };
        let cycle_text = format!("循环周期 · {period_label_text}");
        p.text(
            &cycle_text,
            fp(12.0),
            false,
            DARK_MUTED,
            cycle_rect,
            DT_RIGHT | DT_VCENTER | DT_SINGLELINE,
        );

        self.draw_status_dynamic(p, &fp, &px);
        p.fill_rect(sc.line, DARK_BORDER);

        if running {
            // 立即提醒（深色描边按钮）
            let remind_fill = if self.hot == Hot::RemindNow {
                mix(Rgb(255, 255, 255), DARK_CARD, 16)
            } else {
                DARK_CARD
            };
            p.round_rect(
                sc.remind,
                px(14.0),
                Some(remind_fill),
                Some((px(1.4).max(1), DARK_GHOST_BORDER)),
            );
            p.text(
                "立即提醒",
                fp(15.0),
                true,
                DARK_TEXT,
                sc.remind,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );

            // 停止（橙红实心按钮）
            let stop_fill = if self.hot == Hot::Stop {
                DANGER_HOVER
            } else {
                DANGER
            };
            p.round_rect(sc.stop, px(14.0), Some(stop_fill), None);
            p.text(
                "停止",
                fp(15.5),
                true,
                DANGER_TEXT,
                sc.stop,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );

            p.text(
                "关闭弹窗后，自动开始下一轮计时",
                fp(12.0),
                false,
                DARK_MUTED,
                sc.hint,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
        } else {
            // 开始（主按钮）
            let start_fill = if !valid {
                PRIMARY_DISABLED_FILL
            } else if self.hot == Hot::Start {
                ACCENT_HOVER
            } else {
                ACCENT
            };
            let start_text_color = if valid { INK } else { PRIMARY_DISABLED_TEXT };
            p.round_rect(sc.start, px(16.0), Some(start_fill), None);
            p.text(
                "开始",
                fp(19.0),
                true,
                start_text_color,
                sc.start,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );

            // 预览全屏弹窗（文字按钮）
            let preview_hovered = valid && self.hot == Hot::Preview;
            if preview_hovered {
                p.round_rect(
                    sc.preview,
                    px(10.0),
                    Some(mix(Rgb(255, 255, 255), DARK_CARD, 14)),
                    None,
                );
            }
            let preview_color = if !valid {
                mix(DARK_MUTED_LIGHT, DARK_CARD, 120)
            } else if preview_hovered {
                DARK_TEXT
            } else {
                DARK_MUTED_LIGHT
            };
            p.text(
                "预览全屏弹窗",
                fp(13.5),
                false,
                preview_color,
                sc.preview,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );

            p.text(
                "到点全屏显示，按 Enter 即可继续",
                fp(12.0),
                false,
                DARK_MUTED,
                sc.hint,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
        }
        let _ = (s, px);
    }

    /// 只绘制右侧状态卡里随时间变化的圆环、倒计时文字和“下次提醒”一行。
    /// 整卡绘制与计时中的双缓冲局部重绘共用这段代码。
    fn draw_status_dynamic(
        &self,
        p: &Painter<'_>,
        fp: &dyn Fn(f32) -> i32,
        px: &dyn Fn(f32) -> i32,
    ) {
        let sc = self.status_controls();
        let running = self.running;
        let total_secs = self.cfg.total_seconds();
        let period_label_text = self.cfg.period_label();

        // 圆环倒计时
        let now = Instant::now();
        let remaining = self
            .deadline
            .map(|deadline| deadline.saturating_duration_since(now));
        let remaining_secs = remaining
            .map(|rem| rem.as_secs_f64().ceil() as u64)
            .unwrap_or(0);
        let (progress, time_text, caption, with_hours) = if running {
            let rem = remaining.unwrap_or(Duration::ZERO);
            let progress = if total_secs > 0 {
                (rem.as_secs_f32() / total_secs as f32).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let with_hours = total_secs >= 3600;
            (
                progress,
                format_clock(remaining_secs, with_hours),
                "距离下次提醒",
                with_hours,
            )
        } else {
            let with_hours = total_secs >= 3600;
            (
                0.0,
                format_clock(total_secs, with_hours),
                "准备开始",
                with_hours,
            )
        };

        let cx = sc.ring_center.x;
        let cy = sc.ring_center.y;
        let rr = sc.ring_radius;
        let bounds = RECT {
            left: cx - rr,
            top: cy - rr,
            right: cx + rr,
            bottom: cy + rr,
        };
        p.ellipse(bounds, None, Some((sc.ring_stroke, DARK_TRACK)));
        if running {
            if progress >= 0.999 {
                p.ellipse(bounds, None, Some((sc.ring_stroke, ACCENT)));
            } else if progress > 0.003 {
                let phi = progress * std::f32::consts::TAU;
                let end_x = cx + (rr as f32 * phi.sin()).round() as i32;
                let end_y = cy - (rr as f32 * phi.cos()).round() as i32;
                p.arc(
                    bounds,
                    (end_x, end_y),
                    (cx, cy - rr),
                    sc.ring_stroke,
                    ACCENT,
                );
                let cap_r = sc.ring_stroke / 2;
                for (ccx, ccy) in [(cx, cy - rr), (end_x, end_y)] {
                    p.ellipse(
                        RECT {
                            left: ccx - cap_r,
                            top: ccy - cap_r,
                            right: ccx + cap_r,
                            bottom: ccy + cap_r,
                        },
                        Some(ACCENT),
                        None,
                    );
                }
            }
        }

        let time_px = fp(if with_hours { 34.0 } else { 45.0 });
        let time_rect = RECT {
            left: cx - px(108.0),
            right: cx + px(108.0),
            top: cy - px(8.0) - px(29.0),
            bottom: cy - px(8.0) + px(29.0),
        };
        p.text(
            &time_text,
            time_px,
            true,
            DARK_TEXT,
            time_rect,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
        let caption_rect = RECT {
            left: cx - px(108.0),
            right: cx + px(108.0),
            top: cy + px(22.0),
            bottom: cy + px(42.0),
        };
        p.text(
            caption,
            fp(12.5),
            false,
            DARK_MUTED,
            caption_rect,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );

        let (info_text, info_color) = if running {
            let text = match self.deadline {
                Some(deadline) => {
                    let rem = deadline.saturating_duration_since(now);
                    let next = Local::now()
                        + chrono::Duration::from_std(rem)
                            .unwrap_or_else(|_| chrono::Duration::zero());
                    format!("下次提醒  {}", next.format("%H:%M:%S"))
                }
                None => "等待关闭全屏弹窗…".to_owned(),
            };
            (text, DARK_MUTED_LIGHT)
        } else if total_secs == 0 {
            ("提醒周期至少为 1 秒".to_owned(), WARN)
        } else if self.cfg.message.trim().is_empty() {
            ("请先填写提醒内容".to_owned(), WARN)
        } else {
            (
                format!("点击「开始」，每 {period_label_text} 提醒一次"),
                DARK_MUTED_LIGHT,
            )
        };
        p.text(
            &info_text,
            fp(13.5),
            false,
            info_color,
            sc.info,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
    }

    // ───────────────────────── 全屏弹窗绘制 ─────────────────────────

    fn paint_overlay(&self, hwnd: HWND) {
        unsafe {
            let mut ps: PAINTSTRUCT = zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut rc = zero_rect();
            GetClientRect(hwnd, &mut rc);
            self.draw_overlay(hdc, rc.right - rc.left, rc.bottom - rc.top);
            EndPaint(hwnd, &ps);
        }
    }

    fn draw_overlay(&self, hdc: *mut c_void, w: i32, h: i32) {
        let Some(ov) = self.overlay.as_ref() else {
            return;
        };
        let p = Painter::new(hdc, &self.cache);
        let dpi = self.scale;
        let k = (w as f32 / 1920.0).min(h as f32 / 1080.0).clamp(0.58, 2.4);
        let d = dpi;
        let mp = |v: f32| -> i32 { v.round().max(1.0) as i32 };
        let full = RECT {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        };
        p.fill_rect(full, OVERLAY_BG);

        // 背景光斑与细环装饰
        let short = w.min(h) as f32;
        let wf = w as f32;
        let hf = h as f32;
        let c1x = wf - wf * 0.03;
        let c1y = hf * 0.02;
        let r1 = short * 0.44;
        p.ellipse(
            circle_rect(c1x, c1y, r1),
            Some(mix(ACCENT, OVERLAY_BG, 11)),
            None,
        );
        p.ellipse(
            circle_rect(c1x, c1y, r1),
            None,
            Some((mp((1.5 * k).max(1.0)), mix(ACCENT, OVERLAY_BG, 24))),
        );
        let c2x = wf * 0.02;
        let c2y = hf * 1.02;
        let r2 = short * 0.46;
        let teal = Rgb(47, 125, 105);
        p.ellipse(
            circle_rect(c2x, c2y, r2),
            Some(mix(teal, OVERLAY_BG, 19)),
            None,
        );
        let c3x = wf * 0.06;
        let c3y = hf * 0.94;
        let r3 = short * 0.48;
        let teal_light = Rgb(104, 190, 166);
        p.ellipse(
            circle_rect(c3x, c3y, r3),
            None,
            Some((mp((1.5 * k).max(1.0)), mix(teal_light, OVERLAY_BG, 20))),
        );

        // 顶部品牌栏
        let mx = (64.0 * k).max(28.0 * d);
        let top_y = (50.0 * k).max(26.0 * d);
        let logo_cx = mx + 11.0 * k;
        let logo_cy = top_y;
        let logo_r = 10.5 * k;
        p.ellipse(
            circle_rect(logo_cx, logo_cy, logo_r),
            None,
            Some((mp((2.3 * k).max(1.6)), ACCENT)),
        );
        let hand_w = mp((2.3 * k).max(1.6));
        let lx = logo_cx.round() as i32;
        let ly = logo_cy.round() as i32;
        p.line(lx, ly, lx, ly - mp(5.8 * k), hand_w, DARK_TEXT);
        p.line(
            lx,
            ly,
            lx + mp(4.2 * k),
            ly + mp(2.8 * k),
            hand_w,
            DARK_TEXT,
        );
        let dot_r = mp(1.8 * k);
        p.ellipse(
            RECT {
                left: lx - dot_r,
                top: ly - dot_r,
                right: lx + dot_r,
                bottom: ly + dot_r,
            },
            Some(ACCENT),
            None,
        );
        let brand_px = mp((17.0 * k).max(14.0 * d));
        let brand_text = "定时提醒";
        let brand_tw = p.text_width(brand_text, brand_px, true);
        let brand_rect = RECT {
            left: lx + mp(22.0 * k),
            right: lx + mp(22.0 * k) + brand_tw + mp(8.0 * k),
            top: ly - mp(18.0 * k),
            bottom: ly + mp(18.0 * k),
        };
        p.text(
            brand_text,
            brand_px,
            true,
            mix(DARK_TEXT, OVERLAY_BG, 215),
            brand_rect,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );

        // 右上角小标签
        let tag = if ov.preview {
            "弹窗预览"
        } else {
            "周期提醒"
        };
        let tag_px = mp((13.0 * k).max(11.0 * d));
        let tag_tw = p.text_width(tag, tag_px, false) as f32;
        let tag_w = tag_tw + 28.0 * k;
        let tag_h = (32.0 * k).max(26.0 * d);
        let tag_cx = wf - mx - tag_w * 0.5;
        let tag_rect = RECT {
            left: (tag_cx - tag_w * 0.5).round() as i32,
            top: (top_y - tag_h * 0.5).round() as i32,
            right: (tag_cx + tag_w * 0.5).round() as i32,
            bottom: (top_y + tag_h * 0.5).round() as i32,
        };
        p.round_rect(
            tag_rect,
            (tag_h * 0.5) as i32,
            Some(mix(Rgb(255, 255, 255), OVERLAY_BG, 12)),
            Some((mp(1.0), mix(Rgb(255, 255, 255), OVERLAY_BG, 26))),
        );
        p.text(
            tag,
            tag_px,
            false,
            DARK_MUTED_LIGHT,
            tag_rect,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );

        // 居中状态胶囊
        let pill_text = if ov.preview {
            "弹窗预览"
        } else {
            "到时间了"
        };
        let pill_px = mp((17.0 * k).max(13.5 * d));
        let pill_color = if ov.preview {
            OVERLAY_TEAL
        } else {
            ACCENT_HOVER
        };
        let pill_bg = if ov.preview {
            mix(Rgb(69, 150, 128), OVERLAY_BG, 34)
        } else {
            mix(ACCENT, OVERLAY_BG, 30)
        };
        let pill_stroke = if ov.preview {
            mix(teal_light, OVERLAY_BG, 95)
        } else {
            mix(ACCENT, OVERLAY_BG, 110)
        };
        let pill_tw = p.text_width(pill_text, pill_px, true) as f32;
        let dot_r = (4.5 * k).max(3.0 * d);
        let dot_gap = (8.0 * k).max(5.0 * d);
        let pill_pad = (21.0 * k).max(14.0 * d);
        let pill_w = pill_pad * 2.0 + dot_r * 2.0 + dot_gap + pill_tw;
        let pill_h = (42.0 * k).max(34.0 * d);
        let pill_cx = wf * 0.5;
        let pill_cy = hf * 0.245;
        let pill_rect = RECT {
            left: (pill_cx - pill_w * 0.5).round() as i32,
            top: (pill_cy - pill_h * 0.5).round() as i32,
            right: (pill_cx + pill_w * 0.5).round() as i32,
            bottom: (pill_cy + pill_h * 0.5).round() as i32,
        };
        p.round_rect(
            pill_rect,
            (pill_h * 0.5) as i32,
            Some(pill_bg),
            Some((mp(1.0), pill_stroke)),
        );
        let dcorx = (pill_rect.left as f32 + pill_pad + dot_r).round() as i32;
        let dcory = (pill_rect.top + pill_rect.bottom) / 2;
        let dr = dot_r.round().max(1.0) as i32;
        p.ellipse(
            RECT {
                left: dcorx - dr * 2,
                top: dcory - dr * 2,
                right: dcorx + dr * 2,
                bottom: dcory + dr * 2,
            },
            None,
            Some((mp(1.2), mix(pill_color, OVERLAY_BG, 80))),
        );
        p.ellipse(
            RECT {
                left: dcorx - dr,
                top: dcory - dr,
                right: dcorx + dr,
                bottom: dcory + dr,
            },
            Some(pill_color),
            None,
        );
        let pill_text_left = (dcorx as f32 + dot_r + dot_gap).round() as i32;
        let pill_text_rect = RECT {
            left: pill_text_left,
            right: pill_rect.right,
            top: pill_rect.top,
            bottom: pill_rect.bottom,
        };
        p.text(
            pill_text,
            pill_px,
            true,
            pill_color,
            pill_text_rect,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );

        // 自定义提醒内容：自动缩放以适配屏幕
        let max_text_w = (wf - 2.0 * (mx + 24.0 * k)).max(200.0 * d) as i32;
        let max_text_h = (hf * 0.37) as i32;
        let mut font_px = mp((90.0 * k).max(38.0 * d));
        let min_font_px = mp(18.0 * d);
        let mut text_h = p.wrapped_height(&ov.message, font_px, true, max_text_w);
        let mut guard = 0;
        while text_h > max_text_h && font_px > min_font_px && guard < 24 {
            font_px = (((font_px as f32) * 0.9).round() as i32).max(min_font_px);
            text_h = p.wrapped_height(&ov.message, font_px, true, max_text_w);
            guard += 1;
        }
        // 单段文字如果只是因为略超宽度才折行（末行只剩一两个字），
        // 在适度缩小字号后能单行放下时优先保持单行，避免孤字。
        if !ov.message.contains('\n') && p.text_width(&ov.message, font_px, true) > max_text_w {
            let floor = (((font_px as f32) * 0.62).round() as i32).max(min_font_px);
            let mut single = font_px;
            while single > floor && p.text_width(&ov.message, single, true) > max_text_w {
                single = (((single as f32) * 0.94).round() as i32).clamp(floor, single - 1);
            }
            if single >= floor && p.text_width(&ov.message, single, true) <= max_text_w {
                font_px = single;
                text_h = p.wrapped_height(&ov.message, font_px, true, max_text_w);
            }
        }
        let msg_cy = (hf * 0.485).round() as i32;
        let msg_rect = RECT {
            left: (w - max_text_w) / 2,
            right: (w + max_text_w) / 2,
            top: msg_cy - text_h / 2,
            bottom: msg_cy + text_h / 2 + mp(8.0 * k),
        };
        p.text(
            &ov.message,
            font_px,
            true,
            OVERLAY_TEXT,
            msg_rect,
            DT_CENTER | DT_WORDBREAK,
        );

        // 周期与触发时间
        let meta = if ov.preview {
            format!(
                "弹窗预览  ·  当前周期 {}  ·  {}",
                period_label(ov.period.as_secs()),
                ov.triggered_at.format("%m月%d日 %H:%M")
            )
        } else {
            format!(
                "提醒周期 {}  ·  {}",
                period_label(ov.period.as_secs()),
                ov.triggered_at.format("%Y年%m月%d日 %H:%M")
            )
        };
        let meta_px = mp((16.0 * k).max(12.5 * d));
        let meta_tw = p.text_width(&meta, meta_px, false);
        let meta_cy = (hf * 0.725).round() as i32;
        let meta_rect = RECT {
            left: (w - meta_tw) / 2 - mp(20.0),
            right: (w + meta_tw) / 2 + mp(20.0),
            top: meta_cy - mp(18.0 * k),
            bottom: meta_cy + mp(18.0 * k),
        };
        p.text(
            &meta,
            meta_px,
            false,
            DARK_MUTED,
            meta_rect,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );

        // 主按钮与次按钮
        let metrics = overlay_metrics(&p, w, h, ov.preview, dpi);
        let primary_fill = if self.overlay_hot == Hot::OverlayPrimary {
            ACCENT_HOVER
        } else {
            ACCENT
        };
        p.round_rect(
            metrics.primary,
            (metrics.primary.bottom - metrics.primary.top) / 2,
            Some(primary_fill),
            None,
        );
        let primary_text = if ov.preview {
            "关闭预览"
        } else {
            "知道了，继续"
        };
        let primary_px = mp((18.0 * k).max(15.0 * d));
        p.text(
            primary_text,
            primary_px,
            true,
            INK,
            metrics.primary,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );

        if metrics.stop_visible {
            let stop_px = mp((14.5 * k).max(12.5 * d));
            if self.overlay_hot == Hot::OverlayStop {
                p.round_rect(
                    metrics.stop,
                    mp(10.0 * k),
                    Some(mix(Rgb(255, 255, 255), OVERLAY_BG, 12)),
                    None,
                );
            }
            p.text(
                "停止定时",
                stop_px,
                false,
                if self.overlay_hot == Hot::OverlayStop {
                    LINK_HOVER_RED
                } else {
                    DARK_MUTED
                },
                metrics.stop,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
        }

        // 底部键盘提示
        let hint = if ov.preview {
            "按 Enter / 空格 关闭预览"
        } else {
            "按 Enter / 空格 继续  ·  关闭后开始全新一轮倒计时"
        };
        let hint_px = mp((13.0 * k).max(11.0 * d));
        let hint_tw = p.text_width(hint, hint_px, false);
        let hint_cy = h - (30.0 * k).max(17.0 * d) as i32;
        let hint_rect = RECT {
            left: (w - hint_tw) / 2 - mp(12.0),
            right: (w + hint_tw) / 2 + mp(12.0),
            top: hint_cy - mp(14.0 * k),
            bottom: hint_cy + mp(14.0 * k),
        };
        p.text(
            hint,
            hint_px,
            false,
            mix(DARK_MUTED, OVERLAY_BG, 185),
            hint_rect,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
    }
}

impl Drop for TimerApp {
    fn drop(&mut self) {
        self.cfg.save();
        self.release_dyn_buffer();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_message_keeps_short_multiline_text() {
        assert_eq!(
            normalize_message_for_display("  第一行\r\n\r\n第二行  "),
            "第一行\n第二行"
        );
    }

    #[test]
    fn display_message_limits_paragraph_count() {
        let raw = (1..=12)
            .map(|i| format!("第{i}行"))
            .collect::<Vec<_>>()
            .join("\n");
        let normalized = normalize_message_for_display(&raw);
        assert_eq!(normalized.lines().count(), 8);
        assert!(normalized.ends_with("第8行 第9行 第10行 第11行 第12行"));
    }

    #[test]
    fn display_message_handles_blank_input() {
        assert_eq!(normalize_message_for_display(" \n\r\n "), "");
    }

    #[test]
    fn edit_text_round_trips_line_endings() {
        let original = "第一行\n第二行\n";
        assert_eq!(normalize_edit_text(&to_crlf(original)), original);
    }
}
