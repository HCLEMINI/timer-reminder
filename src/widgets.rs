use std::cell::{Cell, RefCell};
use std::f32::consts::{FRAC_PI_2, TAU};
use std::time::Instant;

use windui::core::{EventCtx, Widget};
use windui::event::{CursorShape, Event, MouseButton, PointerKind};
use windui::geometry::{Color, Point, Rect, Size};
use windui::render::image::{Fit, Image};
use windui::render::{Canvas, Paint};
use windui::spec::Align;
use windui::style::Style;
use windui::text::{TextEngine, TextStyle};

use crate::app::{AppCtx, CardAction, handle_card_action, handle_overlay_action};
use crate::config::format_clock;
use crate::core::Shared;
use crate::theme::*;

fn paint(color: Color) -> Paint {
    Paint::fill(color)
}

fn rgba(r: u8, g: u8, b: u8, a: f32) -> Color {
    Color::rgba(r, g, b, (a.clamp(0.0, 1.0) * 255.0).round() as u8)
}

fn style(size: f32, weight: u16) -> TextStyle<'static> {
    TextStyle::new(size).with_weight(weight)
}

/// 画圆环的一段（或整圈）：外弧 + 反向内弧组成一个闭合多边形，用非零环绕规则镂空。
fn fill_ring_arc(
    canvas: &mut dyn Canvas,
    cx: f32,
    cy: f32,
    radius: f32,
    thickness: f32,
    start: f32,
    sweep: f32,
    color: Color,
) {
    if sweep <= 0.0005 || radius <= 0.0 || thickness <= 0.0 {
        return;
    }
    let sweep = sweep.min(TAU);
    let steps = ((sweep / TAU) * 144.0).ceil().max(6.0) as usize;
    let outer = radius + thickness * 0.5;
    let inner = (radius - thickness * 0.5).max(0.0);
    let mut pts: Vec<(f32, f32)> = Vec::with_capacity((steps + 1) * 2);
    for i in 0..=steps {
        let a = start + sweep * (i as f32 / steps as f32);
        pts.push((cx + outer * a.cos(), cy + outer * a.sin()));
    }
    for i in (0..=steps).rev() {
        let a = start + sweep * (i as f32 / steps as f32);
        pts.push((cx + inner * a.cos(), cy + inner * a.sin()));
    }
    canvas.fill_polygon(&[&pts], &paint(color));
}

fn flush_polyline(canvas: &mut dyn Canvas, run: &mut Vec<(f32, f32)>, width: f32, color: Color) {
    if run.len() >= 2 {
        canvas.draw_polyline(run, width, &paint(color));
    }
    run.clear();
}

/// 只画落在 clip 矩形内的那部分圆环（用于卡片/全屏背景四角的装饰弧线，不会溢出边界）。
fn draw_decor_ring(
    canvas: &mut dyn Canvas,
    cx: f32,
    cy: f32,
    radius: f32,
    width: f32,
    color: Color,
    clip: Rect,
) {
    let inside = |px: f32, py: f32| {
        px >= clip.x as f32 + 0.6
            && px <= clip.right() as f32 - 0.6
            && py >= clip.y as f32 + 0.6
            && py <= clip.bottom() as f32 - 0.6
    };
    let steps = 240usize;
    let mut run: Vec<(f32, f32)> = Vec::new();
    for i in 0..=steps {
        let a = TAU * i as f32 / steps as f32;
        let p = (cx + radius * a.cos(), cy + radius * a.sin());
        if inside(p.0, p.1) {
            run.push(p);
        } else {
            flush_polyline(canvas, &mut run, width, color);
        }
    }
    flush_polyline(canvas, &mut run, width, color);
}

fn wrap_text(canvas: &mut dyn Canvas, text: &str, ts: &TextStyle, max_w: f32) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for raw in text.split('\n') {
        if raw.is_empty() {
            lines.push(String::new());
            continue;
        }
        let mut cur = String::new();
        for ch in raw.chars() {
            let mut candidate = cur.clone();
            candidate.push(ch);
            if !cur.is_empty() && canvas.text_advance(&candidate, ts) > max_w {
                lines.push(std::mem::take(&mut cur));
                cur.push(ch);
            } else {
                cur = candidate;
            }
        }
        if !cur.is_empty() {
            lines.push(cur);
        }
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

fn elide(canvas: &mut dyn Canvas, text: &str, ts: &TextStyle, max_w: f32) -> String {
    if max_w <= 8.0 {
        return String::new();
    }
    if canvas.text_advance(text, ts) <= max_w {
        return text.to_owned();
    }
    let ell = "…";
    let ell_w = canvas.text_advance(ell, ts);
    let mut out = String::new();
    for ch in text.chars() {
        let mut cand = out.clone();
        cand.push(ch);
        if canvas.text_advance(&cand, ts) + ell_w > max_w {
            break;
        }
        out = cand;
    }
    out.push_str(ell);
    out
}

// ---------------------------------------------------------------------------
// 右侧深绿状态卡片（待开始 / 计时中 / 开始 / 立即提醒 / 停止 / 预览）
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Default)]
struct CardHits {
    bounds: Rect,
    primary: Rect,
    secondary: Rect,
    running: bool,
}

pub struct StatusCard {
    app: AppCtx,
    hover: Cell<u8>,
    pressed: Cell<u8>,
    hits: RefCell<CardHits>,
}

impl StatusCard {
    pub fn new(app: AppCtx) -> Self {
        Self {
            app,
            hover: Cell::new(0),
            pressed: Cell::new(0),
            hits: RefCell::new(CardHits::default()),
        }
    }

    fn hit_id(&self, pos: Point) -> u8 {
        let h = self.hits.borrow();
        if h.bounds.w <= 0 {
            return 0;
        }
        if h.primary.contains(pos) {
            1
        } else if h.secondary.w > 0 && h.secondary.contains(pos) {
            2
        } else {
            0
        }
    }

    fn invalidate(&self, ctx: &mut EventCtx, id: u8) {
        let h = self.hits.borrow();
        let rect = match id {
            1 => h.primary,
            2 if h.secondary.w > 0 => h.secondary,
            _ => h.bounds,
        };
        if rect.w > 0 && rect.h > 0 {
            ctx.mark_dirty_rect(rect);
        } else {
            ctx.mark_dirty();
        }
    }
}

impl Widget for StatusCard {
    fn measure(&self, avail: Size, _style: &Style, _text: &mut dyn TextEngine) -> Size {
        Size::new(
            if avail.w > 80 { avail.w } else { 290 },
            if avail.h > 120 { avail.h } else { 520 },
        )
    }

    fn accessibility_name(&self) -> Option<String> {
        Some("定时状态卡片".to_owned())
    }

    fn paint(
        &self,
        bounds: Rect,
        _content: Rect,
        _focused: bool,
        _enabled: bool,
        canvas: &mut dyn Canvas,
        _style: &Style,
    ) {
        let now = Instant::now();
        let (running, overlay_open, remaining_secs, fraction, cfg_total, cfg_label, active_total_secs, next_clock) = {
            let st = self.app.shared.0.borrow();
            let remaining = st.remaining_secs(now);
            let frac = st.fraction(now);
            let next_clock = if st.running {
                st.next_clock_text(now)
            } else {
                String::new()
            };
            (
                st.running,
                st.overlay_open,
                remaining,
                frac,
                st.cfg.total_seconds(),
                st.cfg.period_label(),
                st.active_total.as_secs(),
                next_clock,
            )
        };

        let x = bounds.x as f32;
        let y = bounds.y as f32;
        let w = bounds.w as f32;
        let h = bounds.h as f32;
        let inner_x = x + 24.0;
        let inner_w = w - 48.0;

        // 卡片底
        canvas.fill_round_rect(x, y, w, h, 22.0, &paint(c(C_GREEN)));

        // 四角装饰弧线（裁剪在卡片内，缺角处不会漏色）
        let decor_clip = Rect::new(bounds.x + 14, bounds.y + 14, bounds.w - 28, bounds.h - 28);
        let tr_x = decor_clip.right() as f32;
        let tr_y = decor_clip.y as f32;
        draw_decor_ring(canvas, tr_x, tr_y, 92.0, 1.4, rgba(233, 162, 61, 0.22), decor_clip);
        draw_decor_ring(canvas, tr_x, tr_y, 142.0, 1.2, rgba(255, 248, 234, 0.09), decor_clip);
        draw_decor_ring(canvas, tr_x, tr_y, 196.0, 1.0, rgba(255, 248, 234, 0.05), decor_clip);
        let bl_x = decor_clip.x as f32;
        let bl_y = decor_clip.bottom() as f32;
        draw_decor_ring(canvas, bl_x, bl_y, 108.0, 1.2, rgba(233, 162, 61, 0.075), decor_clip);
        draw_decor_ring(canvas, bl_x, bl_y, 166.0, 1.0, rgba(255, 248, 234, 0.028), decor_clip);

        // 顶部状态胶囊
        let pill_y = y + 20.0;
        let pill_h = 28.0;
        if running {
            let txt = "计时中";
            let dot = if overlay_open { rgba(255, 248, 234, 0.85) } else { c(C_AMBER) };
            let bg = rgba(233, 162, 61, 0.20);
            let border = rgba(233, 162, 61, 0.46);
            let fg = c(0xF8C673);
            let ts = style(12.0, 600);
            let tw = canvas.text_advance(txt, &ts);
            let pw = 14.0 + 6.0 + 8.0 + tw + 14.0;
            canvas.fill_round_rect(inner_x, pill_y, pw, pill_h, 14.0, &paint(bg));
            canvas.stroke_round_rect(inner_x, pill_y, pw, pill_h, 14.0, 1.0, &paint(border));
            canvas.fill_circle(inner_x + 14.0 + 3.0, pill_y + 14.0, 3.0, &paint(dot));
            canvas.draw_text(
                txt,
                Rect::new((inner_x + 14.0 + 6.0 + 8.0) as i32, pill_y as i32, tw.ceil() as i32 + 4, pill_h as i32),
                fg,
                Align::Start,
                &ts,
            );
        } else {
            let txt = "待开始";
            let bg = rgba(255, 255, 255, 0.08);
            let border = rgba(255, 255, 255, 0.13);
            let fg = rgba(255, 248, 234, 0.82);
            let ts = style(12.0, 600);
            let tw = canvas.text_advance(txt, &ts);
            let pw = 14.0 + 6.0 + 8.0 + tw + 14.0;
            canvas.fill_round_rect(inner_x, pill_y, pw, pill_h, 14.0, &paint(bg));
            canvas.stroke_round_rect(inner_x, pill_y, pw, pill_h, 14.0, 1.0, &paint(border));
            canvas.fill_circle(inner_x + 14.0 + 3.0, pill_y + 14.0, 3.0, &paint(rgba(255, 248, 234, 0.42)));
            canvas.draw_text(
                txt,
                Rect::new((inner_x + 14.0 + 6.0 + 8.0) as i32, pill_y as i32, tw.ceil() as i32 + 4, pill_h as i32),
                fg,
                Align::Start,
                &ts,
            );
        }
        canvas.draw_text(
            "循环提醒",
            Rect::new((x + w - 24.0 - 80.0) as i32, pill_y as i32, 80, pill_h as i32),
            rgba(255, 248, 234, 0.40),
            Align::End,
            &style(11.5, 500),
        );

        // 小标题
        let section = if running {
            if overlay_open {
                "提醒弹窗已打开"
            } else {
                "距离下次提醒"
            }
        } else {
            "当前周期 · 准备就绪"
        };
        canvas.draw_text(
            section,
            Rect::new(inner_x as i32, (y + 60.0) as i32, inner_w as i32, 22),
            rgba(255, 248, 234, 0.58),
            Align::Start,
            &style(12.5, 500),
        );

        // 表盘
        let cx = x + w * 0.5;
        let cy = y + 178.0;
        let radius = 84.0;
        let thick = 10.0;
        fill_ring_arc(
            canvas,
            cx,
            cy,
            radius,
            thick,
            0.0,
            TAU,
            rgba(255, 255, 255, 0.09),
        );
        // 表盘内圈细线
        fill_ring_arc(
            canvas,
            cx,
            cy,
            radius - 21.0,
            1.2,
            0.0,
            TAU,
            rgba(255, 255, 255, 0.055),
        );
        // 12 个刻度点（内圈细线附近）
        for i in 0..12 {
            let a = i as f32 * TAU / 12.0 - FRAC_PI_2;
            let r0 = radius - 16.0;
            let r1 = if i % 3 == 0 { radius - 24.0 } else { radius - 20.0 };
            canvas.draw_line(
                cx + r0 * a.cos(),
                cy + r0 * a.sin(),
                cx + r1 * a.cos(),
                cy + r1 * a.sin(),
                1.4,
                &paint(rgba(255, 248, 234, 0.16)),
            );
        }

        if running {
            let sweep = fraction.clamp(0.0, 1.0) * TAU;
            if sweep > 0.0008 {
                fill_ring_arc(canvas, cx, cy, radius, thick + 8.0, -FRAC_PI_2, sweep, rgba(233, 162, 61, 0.14));
                fill_ring_arc(canvas, cx, cy, radius, thick, -FRAC_PI_2, sweep, c(0xF0AE4C));
                if sweep < TAU - 0.002 {
                    let start = -FRAC_PI_2;
                    let end = -FRAC_PI_2 + sweep;
                    canvas.fill_circle(
                        cx + radius * start.cos(),
                        cy + radius * start.sin(),
                        thick * 0.5,
                        &paint(c(0xF0AE4C)),
                    );
                    canvas.fill_circle(
                        cx + radius * end.cos(),
                        cy + radius * end.sin(),
                        thick * 0.5 + 1.4,
                        &paint(c(0xFFE3B0)),
                    );
                }
            } else {
                canvas.fill_circle(cx, cy - radius, thick * 0.5, &paint(c(C_AMBER)));
            }
        } else {
            fill_ring_arc(canvas, cx, cy, radius, thick, 0.0, TAU, c(0xF0AE4C));
            // 顶部小圆点，让静态表盘也有视觉焦点
            canvas.fill_circle(cx, cy - radius, thick * 0.5 + 1.4, &paint(c(0xFFE3B0)));
        }

        // 表盘中央时间
        let with_hours_running = active_total_secs >= 3600 || remaining_secs >= 3600;
        let (clock_text, caption) = if running {
            (format_clock(remaining_secs, with_hours_running), "剩余时间")
        } else {
            (format_clock(cfg_total, cfg_total >= 3600), "准备就绪")
        };
        let clock_size = if clock_text.len() > 5 { 31.0 } else { 38.0 };
        canvas.draw_text(
            &clock_text,
            Rect::new(x as i32, (cy - 32.0) as i32, w as i32, 44),
            c(C_CREAM),
            Align::Center,
            &style(clock_size, 700),
        );
        canvas.draw_text(
            caption,
            Rect::new(x as i32, (cy + 13.0) as i32, w as i32, 18),
            rgba(255, 248, 234, 0.52),
            Align::Center,
            &style(11.5, 500),
        );

        // 下次提醒 / 提醒周期
        let row_y = y + 284.0;
        let left_text = if running { "下次提醒" } else { "提醒周期" };
        canvas.draw_text(
            left_text,
            Rect::new(inner_x as i32, row_y as i32, 96, 24),
            rgba(255, 248, 234, 0.52),
            Align::Start,
            &style(12.5, 500),
        );
        let rt = style(14.5, 600);
        let right_w = (inner_w - 74.0).max(60.0);
        let right_text = if running {
            next_clock
        } else {
            elide(canvas, &cfg_label, &rt, right_w - 4.0)
        };
        canvas.draw_text(
            &right_text,
            Rect::new((x + w - 24.0 - right_w) as i32, row_y as i32, right_w as i32, 24),
            c(C_CREAM),
            Align::End,
            &rt,
        );

        let line_y = y + 322.0;
        canvas.draw_line(
            inner_x,
            line_y,
            x + w - 24.0,
            line_y,
            1.0,
            &paint(rgba(255, 255, 255, 0.09)),
        );

        // 说明文字（有输入/状态提示时优先显示提示）
        let notice = self.app.sig.notice.get();
        let (desc, desc_color) = if !notice.trim().is_empty() {
            (notice.as_str(), c(0xF8C978))
        } else if running {
            ("到点自动全屏提醒，关闭后开始下一轮计时。", rgba(255, 248, 234, 0.46))
        } else {
            ("点击开始，倒计时结束后自动弹出全屏提醒。", rgba(255, 248, 234, 0.46))
        };
        let dt = style(11.5, 400);
        let desc_lines = wrap_text(canvas, desc, &dt, inner_w - 4.0);
        for (i, line) in desc_lines.iter().enumerate() {
            canvas.draw_text(
                line,
                Rect::new(inner_x as i32, (y + 338.0 + i as f32 * 18.0) as i32, inner_w as i32, 18),
                desc_color,
                Align::Center,
                &dt,
            );
        }

        // 按钮布局
        let (primary, secondary) = if running {
            let bw = ((inner_w - 10.0) / 2.0).floor().max(60.0);
            let top = y + h - 100.0;
            (
                Rect::new(inner_x as i32, top as i32, bw as i32, 46),
                Rect::new((inner_x + bw + 10.0) as i32, top as i32, (inner_w - bw - 10.0) as i32, 46),
            )
        } else {
            (
                Rect::new(inner_x as i32, (y + h - 144.0) as i32, inner_w as i32, 48),
                Rect::new(inner_x as i32, (y + h - 86.0) as i32, inner_w as i32, 40),
            )
        };
        {
            let mut hits = self.hits.borrow_mut();
            *hits = CardHits {
                bounds,
                primary,
                secondary,
                running,
            };
            self.app.shared.0.borrow_mut().card_rect = Some(bounds);
        }

        let hover = self.hover.get();
        let pressed = self.pressed.get();

        // 主按钮
        {
            let (label, is_hover, is_press) = if running {
                ("立即提醒", hover == 1, pressed == 1)
            } else {
                ("开始计时", hover == 1, pressed == 1)
            };
            let bg = if is_press {
                c(C_AMBER_ACTIVE)
            } else if is_hover {
                c(C_AMBER_HOVER)
            } else {
                c(C_AMBER)
            };
            let p = primary;
            let prune = if running { 13.0 } else { 14.0 };
            if is_press {
                canvas.fill_round_rect(p.x as f32, p.y as f32 + 1.5, p.w as f32, p.h as f32, prune, &paint(bg));
            } else {
                canvas.fill_round_rect(p.x as f32, p.y as f32, p.w as f32, p.h as f32, prune, &paint(bg));
            }
            let bt = style(if running { 14.5 } else { 15.5 }, 700);
            let fg = c(0x14241D);
            let tw = canvas.text_advance(label, &bt);
            let tri_w = 11.0;
            let gap = 9.0;
            let group_w = tri_w + gap + tw;
            let gx = p.x as f32 + (p.w as f32 - group_w) * 0.5;
            let mid = p.y as f32 + p.h as f32 * 0.5 + if is_press { 1.0 } else { 0.0 };
            let tri = [(gx, mid - 6.5), (gx + 10.5, mid), (gx, mid + 6.5)];
            canvas.fill_polygon(&[&tri], &paint(fg));
            canvas.draw_text(
                label,
                Rect::new((gx + tri_w + gap) as i32, (mid - 12.0) as i32, tw.ceil() as i32 + 8, 24),
                fg,
                Align::Start,
                &bt,
            );
        }

        // 次按钮
        {
            let s = secondary;
            let (label, is_hover, is_press) = if running {
                ("停止定时", hover == 2, pressed == 2)
            } else {
                ("预览全屏弹窗", hover == 2, pressed == 2)
            };
            let (bg, border, fg) = if running {
                (
                    if is_press {
                        rgba(224, 122, 95, 0.26)
                    } else if is_hover {
                        rgba(224, 122, 95, 0.18)
                    } else {
                        rgba(255, 255, 255, 0.05)
                    },
                    if is_hover || is_press {
                        rgba(240, 160, 135, 0.50)
                    } else {
                        rgba(255, 255, 255, 0.18)
                    },
                    if is_hover || is_press { c(0xFFD9CC) } else { c(0xF2E6CE) },
                )
            } else {
                (
                    if is_press {
                        rgba(255, 255, 255, 0.13)
                    } else if is_hover {
                        rgba(255, 255, 255, 0.09)
                    } else {
                        rgba(255, 255, 255, 0.04)
                    },
                    if is_hover || is_press {
                        rgba(255, 255, 255, 0.34)
                    } else {
                        rgba(255, 255, 255, 0.20)
                    },
                    c(0xF2E6CE),
                )
            };
            let corner = if running { 13.0 } else { 12.0 };
            let off = if is_press { 1.0 } else { 0.0 };
            canvas.fill_round_rect(s.x as f32, s.y as f32 + off, s.w as f32, s.h as f32, corner, &paint(bg));
            canvas.stroke_round_rect(
                s.x as f32,
                s.y as f32 + off,
                s.w as f32,
                s.h as f32,
                corner,
                1.0,
                &paint(border),
            );
            canvas.draw_text(
                label,
                Rect::new(s.x, s.y + off as i32, s.w, s.h),
                fg,
                Align::Center,
                &style(if running { 14.0 } else { 13.0 }, 600),
            );
        }

        // 底部托盘提示
        let hint = if overlay_open {
            "关闭全屏弹窗后继续计时"
        } else {
            "关闭窗口后将最小化到托盘"
        };
        canvas.draw_text(
            hint,
            Rect::new(x as i32, (y + h - 34.0) as i32, w as i32, 16),
            rgba(255, 248, 234, 0.36),
            Align::Center,
            &style(11.0, 400),
        );
    }

    fn on_event(&mut self, ctx: &mut EventCtx, ev: &Event) -> bool {
        let Event::Pointer(p) = ev else {
            return false;
        };
        match p.kind {
            PointerKind::Move => {
                let id = self.hit_id(p.pos);
                let old = self.hover.replace(id);
                if old != id {
                    if old != 0 {
                        self.invalidate(ctx, old);
                    }
                    if id != 0 {
                        self.invalidate(ctx, id);
                    }
                }
                id != 0
            }
            PointerKind::Leave => {
                let old = self.hover.replace(0);
                let was_pressed = self.pressed.replace(0);
                if old != 0 {
                    self.invalidate(ctx, old);
                }
                if was_pressed != 0 && was_pressed != old {
                    self.invalidate(ctx, was_pressed);
                }
                false
            }
            PointerKind::Down if p.button == MouseButton::Left => {
                let id = self.hit_id(p.pos);
                if id != 0 {
                    self.pressed.set(id);
                    self.hover.set(id);
                    self.invalidate(ctx, id);
                    true
                } else {
                    false
                }
            }
            PointerKind::Up if p.button == MouseButton::Left => {
                let id = self.hit_id(p.pos);
                let down = self.pressed.replace(0);
                if down != 0 {
                    self.invalidate(ctx, down);
                    if down == id {
                        let running = self.hits.borrow().running;
                        let action = match (down, running) {
                            (1, false) => CardAction::Start,
                            (1, true) => CardAction::Immediate,
                            (2, true) => CardAction::Stop,
                            (2, false) => CardAction::Preview,
                            _ => return false,
                        };
                        handle_card_action(ctx, &self.app, action);
                        return true;
                    }
                }
                false
            }
            _ => false,
        }
    }

    fn cursor(&self) -> CursorShape {
        if self.hover.get() != 0 {
            CursorShape::Hand
        } else {
            CursorShape::Arrow
        }
    }
}

// ---------------------------------------------------------------------------
// 全屏提醒 / 预览弹窗（独立子窗口铺满所在显示器）
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Default)]
struct OverlayHits {
    bounds: Rect,
    primary: Rect,
    secondary: Rect,
}

pub struct OverlayView {
    shared: Shared,
    preview: bool,
    message: String,
    meta: String,
    icon: Option<Image>,
    hover: Cell<u8>,
    pressed: Cell<u8>,
    hits: RefCell<OverlayHits>,
}

impl OverlayView {
    pub fn new(
        shared: Shared,
        preview: bool,
        message: String,
        meta: String,
        icon: Option<Image>,
    ) -> Self {
        Self {
            shared,
            preview,
            message,
            meta,
            icon,
            hover: Cell::new(0),
            pressed: Cell::new(0),
            hits: RefCell::new(OverlayHits::default()),
        }
    }

    fn hit_id(&self, pos: Point) -> u8 {
        let h = self.hits.borrow();
        if h.bounds.w <= 0 {
            return 0;
        }
        if h.primary.contains(pos) {
            1
        } else if h.secondary.w > 0 && h.secondary.contains(pos) {
            2
        } else {
            0
        }
    }

    fn invalidate(&self, ctx: &mut EventCtx, id: u8) {
        let h = self.hits.borrow();
        let rect = match id {
            1 => h.primary,
            2 if h.secondary.w > 0 => h.secondary,
            _ => h.bounds,
        };
        if rect.w > 0 && rect.h > 0 {
            ctx.mark_dirty_rect(rect);
        } else {
            ctx.mark_dirty();
        }
    }
}

impl Widget for OverlayView {
    fn accessibility_name(&self) -> Option<String> {
        Some(if self.preview {
            "全屏提醒弹窗预览".to_owned()
        } else {
            "全屏提醒弹窗".to_owned()
        })
    }

    fn paint(
        &self,
        bounds: Rect,
        _content: Rect,
        _focused: bool,
        _enabled: bool,
        canvas: &mut dyn Canvas,
        _style: &Style,
    ) {
        let x = bounds.x as f32;
        let y = bounds.y as f32;
        let w = bounds.w as f32;
        let h = bounds.h as f32;

        // 深墨绿全屏底
        canvas.fill_rect(x, y, w, h, &paint(c(C_GREEN)));

        // 四角装饰弧线
        let clip = Rect::new(bounds.x + 2, bounds.y + 2, bounds.w - 4, bounds.h - 4);
        draw_decor_ring(canvas, x + 18.0, y + 18.0, 220.0, 1.6, rgba(233, 162, 61, 0.11), clip);
        draw_decor_ring(canvas, x + 18.0, y + 18.0, 340.0, 1.3, rgba(255, 248, 234, 0.055), clip);
        draw_decor_ring(canvas, x + 18.0, y + 18.0, 490.0, 1.1, rgba(255, 248, 234, 0.035), clip);
        draw_decor_ring(canvas, x + w - 18.0, y + h - 18.0, 250.0, 1.6, rgba(233, 162, 61, 0.09), clip);
        draw_decor_ring(canvas, x + w - 18.0, y + h - 18.0, 380.0, 1.3, rgba(255, 248, 234, 0.05), clip);
        draw_decor_ring(canvas, x + w - 18.0, y + h - 18.0, 540.0, 1.1, rgba(255, 248, 234, 0.032), clip);

        // 顶部品牌
        if let Some(img) = &self.icon {
            canvas.draw_image(img, Rect::new((x + 56.0) as i32, (y + 42.0) as i32, 38, 38), Fit::Contain, 10.0, 1.0);
        }
        canvas.draw_text(
            "定时提醒",
            Rect::new((x + 106.0) as i32, (y + 42.0) as i32, 220, 38),
            rgba(255, 248, 234, 0.90),
            Align::Start,
            &style(16.5, 600),
        );

        // 右上角角标
        {
            let badge = if self.preview { "预览模式" } else { "全屏提醒" };
            let bt = style(12.0, 600);
            let tw = canvas.text_advance(badge, &bt);
            let bw = tw + 30.0;
            let bh = 30.0;
            let bx = x + w - 56.0 - bw;
            let by = y + 46.0;
            let (bg, border, fg) = if self.preview {
                (rgba(233, 162, 61, 0.20), rgba(233, 162, 61, 0.48), c(0xF8C978))
            } else {
                (rgba(255, 255, 255, 0.07), rgba(255, 255, 255, 0.16), rgba(255, 248, 234, 0.78))
            };
            canvas.fill_round_rect(bx, by, bw, bh, 15.0, &paint(bg));
            canvas.stroke_round_rect(bx, by, bw, bh, 15.0, 1.0, &paint(border));
            canvas.draw_text(
                badge,
                Rect::new((bx + 10.0) as i32, by as i32, (bw - 20.0) as i32, bh as i32),
                fg,
                Align::Center,
                &bt,
            );
        }

        // 中央文案：自适应字号 + 换行
        let message = if self.message.trim().is_empty() {
            "到时间了"
        } else {
            self.message.trim()
        };
        let max_w = (w * 0.76).min(1120.0).max(260.0);
        let sizes = [68.0f32, 60.0, 54.0, 48.0, 42.0, 37.0, 33.0, 29.0, 26.0, 23.0];
        let max_block_h = h * 0.36;
        let mut chosen_size = 23.0f32;
        let mut chosen_lines = wrap_text(canvas, message, &style(23.0, 700), max_w);
        for &sz in &sizes {
            let ts = style(sz, 700);
            let lines = wrap_text(canvas, message, &ts, max_w);
            let lh = sz * 1.34;
            let max_lines = if sz >= 60.0 { 2 } else { 7 };
            if lines.len() <= max_lines && (lines.len() as f32) * lh <= max_block_h {
                chosen_size = sz;
                chosen_lines = lines;
                break;
            }
        }
        let line_h = chosen_size * 1.34;
        let block_h = chosen_lines.len() as f32 * line_h;
        let center_y = y + h * 0.50;
        let block_top = center_y - block_h * 0.5 + 10.0;
        let text_x = (x + (w - max_w) * 0.5) as i32;

        // 提示胶囊
        {
            let label = if self.preview { "弹窗预览" } else { "到时间了" };
            let pt = style(14.5, 600);
            let tw = canvas.text_advance(label, &pt);
            let pill_h = 36.0f32;
            let group_w = 7.0 + 9.0 + tw;
            let pill_w = group_w + 44.0;
            let pill_x = x + (w - pill_w) * 0.5;
            let pill_y = block_top - 20.0 - pill_h;
            canvas.fill_round_rect(pill_x, pill_y, pill_w, pill_h, 18.0, &paint(rgba(233, 162, 61, 0.20)));
            canvas.stroke_round_rect(pill_x, pill_y, pill_w, pill_h, 18.0, 1.2, &paint(rgba(233, 162, 61, 0.55)));
            canvas.fill_circle(pill_x + 22.0 + 3.5, pill_y + 18.0, 3.5, &paint(c(C_AMBER)));
            canvas.draw_text(
                label,
                Rect::new((pill_x + 22.0 + 7.0 + 9.0) as i32, pill_y as i32, tw.ceil() as i32 + 6, pill_h as i32),
                c(0xF8C978),
                Align::Start,
                &pt,
            );
        }

        // 大字提醒内容
        let mt = style(chosen_size, 700);
        for (i, line) in chosen_lines.iter().enumerate() {
            if line.is_empty() {
                continue;
            }
            let ry = (block_top + i as f32 * line_h) as i32;
            canvas.draw_text(
                line,
                Rect::new(text_x, ry, max_w as i32, line_h.ceil() as i32),
                c(C_CREAM),
                Align::Center,
                &mt,
            );
        }

        // 说明行
        canvas.draw_text(
            &self.meta,
            Rect::new(x as i32, (block_top + block_h + 24.0) as i32, w as i32, 24),
            rgba(255, 248, 234, 0.52),
            Align::Center,
            &style(13.0, 500),
        );

        // 底部按钮
        let btn_y = y + h - 132.0;
        let (primary, secondary) = if self.preview {
            (
                Rect::new((x + (w - 224.0) * 0.5) as i32, btn_y as i32, 224, 54),
                Rect::new(0, 0, 0, 0),
            )
        } else {
            let total_w = 224.0 + 14.0 + 150.0;
            let px = x + (w - total_w) * 0.5;
            (
                Rect::new(px as i32, btn_y as i32, 224, 54),
                Rect::new((px + 238.0) as i32, btn_y as i32, 150, 54),
            )
        };
        *self.hits.borrow_mut() = OverlayHits {
            bounds,
            primary,
            secondary,
        };

        let hover = self.hover.get();
        let pressed = self.pressed.get();

        // 主按钮
        {
            let is_hover = hover == 1;
            let is_press = pressed == 1;
            let bg = if is_press {
                c(C_AMBER_ACTIVE)
            } else if is_hover {
                c(C_AMBER_HOVER)
            } else {
                c(C_AMBER)
            };
            let p = primary;
            let off = if is_press { 1.5 } else { 0.0 };
            canvas.fill_round_rect(p.x as f32, p.y as f32 + off, p.w as f32, p.h as f32, 16.0, &paint(bg));
            let label = if self.preview { "关闭预览" } else { "知道了，继续" };
            canvas.draw_text(
                label,
                Rect::new(p.x, (p.y as f32 + off) as i32, p.w, p.h),
                c(0x14241D),
                Align::Center,
                &style(15.5, 700),
            );
        }

        // 停止定时（仅正式提醒）
        if secondary.w > 0 {
            let is_hover = hover == 2;
            let is_press = pressed == 2;
            let bg = if is_press {
                rgba(224, 122, 95, 0.26)
            } else if is_hover {
                rgba(224, 122, 95, 0.18)
            } else {
                rgba(255, 255, 255, 0.05)
            };
            let border = if is_hover || is_press {
                rgba(240, 160, 135, 0.52)
            } else {
                rgba(255, 255, 255, 0.20)
            };
            let fg = if is_hover || is_press { c(0xFFD9CC) } else { c(0xF2E6CE) };
            let off = if is_press { 1.5 } else { 0.0 };
            let s = secondary;
            canvas.fill_round_rect(s.x as f32, s.y as f32 + off, s.w as f32, s.h as f32, 16.0, &paint(bg));
            canvas.stroke_round_rect(
                s.x as f32,
                s.y as f32 + off,
                s.w as f32,
                s.h as f32,
                16.0,
                1.0,
                &paint(border),
            );
            canvas.draw_text(
                "停止定时",
                Rect::new(s.x, (s.y as f32 + off) as i32, s.w, s.h),
                fg,
                Align::Center,
                &style(15.0, 600),
            );
        }

        // 底部快捷键提示
        let hint = if self.preview {
            "按 Enter 或 Esc 关闭预览"
        } else {
            "按 Enter 或 Esc 关闭弹窗"
        };
        canvas.draw_text(
            hint,
            Rect::new(x as i32, (y + h - 54.0) as i32, w as i32, 20),
            rgba(255, 248, 234, 0.34),
            Align::Center,
            &style(12.0, 400),
        );
    }

    fn on_event(&mut self, ctx: &mut EventCtx, ev: &Event) -> bool {
        let Event::Pointer(p) = ev else {
            return false;
        };
        match p.kind {
            PointerKind::Move => {
                let id = self.hit_id(p.pos);
                let old = self.hover.replace(id);
                if old != id {
                    if old != 0 {
                        self.invalidate(ctx, old);
                    }
                    if id != 0 {
                        self.invalidate(ctx, id);
                    }
                }
                id != 0
            }
            PointerKind::Leave => {
                let old = self.hover.replace(0);
                let was_pressed = self.pressed.replace(0);
                if old != 0 {
                    self.invalidate(ctx, old);
                }
                if was_pressed != 0 && was_pressed != old {
                    self.invalidate(ctx, was_pressed);
                }
                false
            }
            PointerKind::Down if p.button == MouseButton::Left => {
                let id = self.hit_id(p.pos);
                if id != 0 {
                    self.hover.set(id);
                    self.pressed.set(id);
                    self.invalidate(ctx, id);
                    true
                } else {
                    false
                }
            }
            PointerKind::Up if p.button == MouseButton::Left => {
                let id = self.hit_id(p.pos);
                let down = self.pressed.replace(0);
                if down != 0 {
                    self.invalidate(ctx, down);
                    if down == id {
                        handle_overlay_action(ctx, &self.shared, down == 2);
                        return true;
                    }
                }
                false
            }
            _ => false,
        }
    }

    fn cursor(&self) -> CursorShape {
        if self.hover.get() != 0 {
            CursorShape::Hand
        } else {
            CursorShape::Arrow
        }
    }
}