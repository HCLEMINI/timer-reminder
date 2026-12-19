//! 轻量 GDI 绘图工具与配色：整个界面直接使用系统 GDI 绘制，
//! 不加载字体文件、不创建大尺寸离屏位图，避免 GL/字体数据占用常驻内存。

#![allow(clippy::too_many_arguments)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{COLORREF, RECT, SIZE};
use windows_sys::Win32::Graphics::Gdi::{
    Arc, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, CreatePen, CreateSolidBrush,
    DEFAULT_CHARSET, DEFAULT_PITCH, DT_CALCRECT, DT_CENTER, DT_NOPREFIX, DT_WORDBREAK,
    DeleteObject, DrawTextW, Ellipse, FF_DONTCARE, FillRect, GetStockObject, GetTextExtentPoint32W,
    HBRUSH, HDC, HFONT, HGDIOBJ, HPEN, LineTo, MoveToEx, NULL_BRUSH, NULL_PEN, OUT_DEFAULT_PRECIS,
    PS_SOLID, RoundRect, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};

/// 以 0xRRGGBB 形式描述的颜色。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub const fn hex(v: u32) -> Self {
        Self(
            ((v >> 16) & 0xFF) as u8,
            ((v >> 8) & 0xFF) as u8,
            (v & 0xFF) as u8,
        )
    }

    pub const fn colorref(self) -> COLORREF {
        (self.0 as u32) | ((self.1 as u32) << 8) | ((self.2 as u32) << 16)
    }
}

/// 将前景色按 `alpha`（0–255）混合到背景色上，模拟半透明效果。
pub const fn mix(fg: Rgb, bg: Rgb, alpha: u32) -> Rgb {
    let inv = 255 - alpha;
    Rgb(
        ((fg.0 as u32 * alpha + bg.0 as u32 * inv + 127) / 255) as u8,
        ((fg.1 as u32 * alpha + bg.1 as u32 * inv + 127) / 255) as u8,
        ((fg.2 as u32 * alpha + bg.2 as u32 * inv + 127) / 255) as u8,
    )
}

pub const BG: Rgb = Rgb::hex(0xF4F0E7);
pub const CARD: Rgb = Rgb::hex(0xFFFDF8);
pub const CARD_BORDER: Rgb = Rgb::hex(0xE6DED0);
pub const FIELD: Rgb = Rgb::hex(0xF8F4EC);
pub const FIELD_BORDER: Rgb = Rgb::hex(0xE2D9CA);
pub const INK: Rgb = Rgb::hex(0x182520);
pub const INK_SOFT: Rgb = Rgb::hex(0x52605A);
pub const INK_MUTED: Rgb = Rgb::hex(0x86908A);
pub const ACCENT: Rgb = Rgb::hex(0xECA83F);
pub const ACCENT_HOVER: Rgb = Rgb::hex(0xF5B957);
pub const ACCENT_SOFT: Rgb = Rgb::hex(0xFBEED8);
pub const ACCENT_DEEP: Rgb = Rgb::hex(0xA26413);
pub const DANGER: Rgb = Rgb::hex(0xC85A41);
pub const DANGER_HOVER: Rgb = Rgb::hex(0xD76950);
pub const DARK_CARD: Rgb = Rgb::hex(0x15241F);
pub const DARK_BORDER: Rgb = Rgb::hex(0x2B3D36);
pub const DARK_TEXT: Rgb = Rgb::hex(0xF8F5ED);
pub const DARK_MUTED: Rgb = Rgb::hex(0x9FB0A8);
pub const DARK_MUTED_LIGHT: Rgb = Rgb::hex(0xC7D1CB);
pub const DARK_TRACK: Rgb = Rgb::hex(0x2A3D36);
pub const DARK_GHOST_BORDER: Rgb = Rgb::hex(0x3D524A);
pub const DARK_PILL_BG: Rgb = Rgb::hex(0x233730);
pub const DARK_PILL_BORDER: Rgb = Rgb::hex(0x324840);
pub const DARK_PILL_DOT_OFF: Rgb = Rgb::hex(0x70857C);
pub const OVERLAY_BG: Rgb = Rgb::hex(0x0D1C18);
pub const OVERLAY_TEXT: Rgb = Rgb::hex(0xF7F3E9);
pub const OVERLAY_TEAL: Rgb = Rgb::hex(0x92D8C5);
pub const BADGE_BG: Rgb = Rgb::hex(0xEEE8DC);
pub const GREEN_DOT: Rgb = Rgb::hex(0x4E997C);
pub const WARN: Rgb = Rgb::hex(0xF1BE77);
pub const DANGER_TEXT: Rgb = Rgb::hex(0xFFF8F3);
pub const PRIMARY_DISABLED_FILL: Rgb = Rgb::hex(0xE8E0D2);
pub const PRIMARY_DISABLED_TEXT: Rgb = Rgb::hex(0xA49F95);
pub const TOGGLE_OFF: Rgb = Rgb::hex(0xD9D1C4);
pub const LINK_HOVER_RED: Rgb = Rgb::hex(0xF2A88E);

const UI_FONT_FACE: &str = "Microsoft YaHei UI";

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct FontKey {
    px: i32,
    bold: bool,
}

/// 缓存 GDI 字体/画刷/画笔对象；进程退出前统一释放。
pub struct GdiCache {
    fonts: HashMap<FontKey, HFONT>,
    brushes: HashMap<u32, HBRUSH>,
    pens: HashMap<(u32, i32), HPEN>,
}

impl GdiCache {
    pub fn new() -> Self {
        Self {
            fonts: HashMap::new(),
            brushes: HashMap::new(),
            pens: HashMap::new(),
        }
    }

    pub fn font(&mut self, px: i32, bold: bool) -> HFONT {
        let key = FontKey {
            px: px.max(1),
            bold,
        };
        if let Some(&font) = self.fonts.get(&key) {
            return font;
        }
        let face: Vec<u16> = UI_FONT_FACE
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let font = unsafe {
            CreateFontW(
                -key.px,
                0,
                0,
                0,
                if bold { 700 } else { 400 },
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                OUT_DEFAULT_PRECIS as u32,
                CLIP_DEFAULT_PRECIS as u32,
                CLEARTYPE_QUALITY as u32,
                (DEFAULT_PITCH as u32) | (FF_DONTCARE as u32),
                face.as_ptr(),
            )
        };
        self.fonts.insert(key, font);
        font
    }

    pub fn brush(&mut self, color: Rgb) -> HBRUSH {
        let key = color.colorref();
        if let Some(&brush) = self.brushes.get(&key) {
            return brush;
        }
        let brush = unsafe { CreateSolidBrush(key) };
        self.brushes.insert(key, brush);
        brush
    }

    fn pen(&mut self, color: Rgb, width: i32) -> HPEN {
        let key = (color.colorref(), width.max(1));
        if let Some(&pen) = self.pens.get(&key) {
            return pen;
        }
        let pen = unsafe { CreatePen(PS_SOLID, key.1, key.0) };
        self.pens.insert(key, pen);
        pen
    }
}

impl Drop for GdiCache {
    fn drop(&mut self) {
        unsafe {
            for (_, font) in self.fonts.drain() {
                DeleteObject(font as HGDIOBJ);
            }
            for (_, brush) in self.brushes.drain() {
                DeleteObject(brush as HGDIOBJ);
            }
            for (_, pen) in self.pens.drain() {
                DeleteObject(pen as HGDIOBJ);
            }
        }
    }
}

/// 绑定到某个 HDC 的轻量绘图上下文。
#[derive(Clone, Copy)]
pub struct Painter<'a> {
    pub hdc: HDC,
    cache: &'a RefCell<GdiCache>,
}

impl<'a> Painter<'a> {
    pub fn new(hdc: HDC, cache: &'a RefCell<GdiCache>) -> Self {
        Self { hdc, cache }
    }

    pub fn fill_rect(&self, r: RECT, color: Rgb) {
        let mut cache = self.cache.borrow_mut();
        let brush = cache.brush(color);
        unsafe {
            FillRect(self.hdc, &r, brush);
        }
    }

    /// 绘制圆角矩形；`radius` 为圆角半径（像素）。
    pub fn round_rect(&self, r: RECT, radius: i32, fill: Option<Rgb>, stroke: Option<(i32, Rgb)>) {
        if r.right <= r.left || r.bottom <= r.top {
            return;
        }
        let mut cache = self.cache.borrow_mut();
        let brush = match fill {
            Some(color) => cache.brush(color) as HGDIOBJ,
            None => unsafe { GetStockObject(NULL_BRUSH) },
        };
        let pen = match stroke {
            Some((width, color)) => cache.pen(color, width) as HGDIOBJ,
            None => unsafe { GetStockObject(NULL_PEN) },
        };
        unsafe {
            let old_brush = SelectObject(self.hdc, brush);
            let old_pen = SelectObject(self.hdc, pen);
            let d = radius.max(0).saturating_mul(2);
            RoundRect(self.hdc, r.left, r.top, r.right, r.bottom, d, d);
            SelectObject(self.hdc, old_brush);
            SelectObject(self.hdc, old_pen);
        }
    }

    pub fn ellipse(&self, r: RECT, fill: Option<Rgb>, stroke: Option<(i32, Rgb)>) {
        if r.right <= r.left || r.bottom <= r.top {
            return;
        }
        let mut cache = self.cache.borrow_mut();
        let brush = match fill {
            Some(color) => cache.brush(color) as HGDIOBJ,
            None => unsafe { GetStockObject(NULL_BRUSH) },
        };
        let pen = match stroke {
            Some((width, color)) => cache.pen(color, width) as HGDIOBJ,
            None => unsafe { GetStockObject(NULL_PEN) },
        };
        unsafe {
            let old_brush = SelectObject(self.hdc, brush);
            let old_pen = SelectObject(self.hdc, pen);
            Ellipse(self.hdc, r.left, r.top, r.right, r.bottom);
            SelectObject(self.hdc, old_brush);
            SelectObject(self.hdc, old_pen);
        }
    }

    pub fn arc(&self, bounds: RECT, start: (i32, i32), end: (i32, i32), width: i32, color: Rgb) {
        let mut cache = self.cache.borrow_mut();
        let pen = cache.pen(color, width) as HGDIOBJ;
        let brush = unsafe { GetStockObject(NULL_BRUSH) };
        unsafe {
            let old_brush = SelectObject(self.hdc, brush);
            let old_pen = SelectObject(self.hdc, pen);
            Arc(
                self.hdc,
                bounds.left,
                bounds.top,
                bounds.right,
                bounds.bottom,
                start.0,
                start.1,
                end.0,
                end.1,
            );
            SelectObject(self.hdc, old_brush);
            SelectObject(self.hdc, old_pen);
        }
    }

    pub fn line(&self, x1: i32, y1: i32, x2: i32, y2: i32, width: i32, color: Rgb) {
        let mut cache = self.cache.borrow_mut();
        let pen = cache.pen(color, width) as HGDIOBJ;
        unsafe {
            let old_pen = SelectObject(self.hdc, pen);
            MoveToEx(self.hdc, x1, y1, null_mut());
            LineTo(self.hdc, x2, y2);
            SelectObject(self.hdc, old_pen);
        }
    }

    fn with_font<R>(&self, px: i32, bold: bool, f: impl FnOnce() -> R) -> R {
        let font = self.cache.borrow_mut().font(px, bold);
        let old = unsafe { SelectObject(self.hdc, font as HGDIOBJ) };
        let result = f();
        unsafe {
            SelectObject(self.hdc, old);
        }
        result
    }

    /// 在 `rect` 内绘制文字，返回 DrawTextW 的结果。
    pub fn text(
        &self,
        text: &str,
        px: i32,
        bold: bool,
        color: Rgb,
        mut rect: RECT,
        flags: u32,
    ) -> i32 {
        if text.is_empty() {
            return 0;
        }
        let wide: Vec<u16> = text.encode_utf16().collect();
        self.with_font(px, bold, || unsafe {
            SetBkMode(self.hdc, TRANSPARENT as i32);
            SetTextColor(self.hdc, color.colorref());
            DrawTextW(
                self.hdc,
                wide.as_ptr(),
                wide.len() as i32,
                &mut rect,
                flags | DT_NOPREFIX,
            )
        })
    }

    pub fn text_width(&self, text: &str, px: i32, bold: bool) -> i32 {
        if text.is_empty() {
            return 0;
        }
        let wide: Vec<u16> = text.encode_utf16().collect();
        self.with_font(px, bold, || {
            let mut size = SIZE { cx: 0, cy: 0 };
            unsafe {
                GetTextExtentPoint32W(self.hdc, wide.as_ptr(), wide.len() as i32, &mut size);
            }
            size.cx
        })
    }

    /// 测量按 `max_width` 自动换行后的文字高度（像素）。
    pub fn wrapped_height(&self, text: &str, px: i32, bold: bool, max_width: i32) -> i32 {
        if text.is_empty() {
            return 0;
        }
        let wide: Vec<u16> = text.encode_utf16().collect();
        self.with_font(px, bold, || {
            let mut rect = RECT {
                left: 0,
                top: 0,
                right: max_width.max(1),
                bottom: 0,
            };
            unsafe {
                DrawTextW(
                    self.hdc,
                    wide.as_ptr(),
                    wide.len() as i32,
                    &mut rect,
                    DT_CALCRECT | DT_WORDBREAK | DT_CENTER | DT_NOPREFIX,
                );
            }
            rect.bottom - rect.top
        })
    }
}
