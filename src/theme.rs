use windui::geometry::Color;
use windui::theme::Theme;

// 暖米白 + 深墨绿 + 琥珀橙（沿用上一版视觉基因）
pub const C_BG: u32 = 0xF3EFE6;
pub const C_CARD: u32 = 0xFFFDF8;
pub const C_FIELD: u32 = 0xFAF7F0;
pub const C_BORDER: u32 = 0xE4DDCE;
pub const C_DIVIDER: u32 = 0xECE6DA;
pub const C_INK: u32 = 0x16241F;
pub const C_MUTED: u32 = 0x6E766D;
pub const C_SUBTLE: u32 = 0x979C91;

pub const C_AMBER: u32 = 0xE9A23D;
pub const C_AMBER_HOVER: u32 = 0xF4B458;
pub const C_AMBER_ACTIVE: u32 = 0xD68F2C;
pub const C_AMBER_TEXT: u32 = 0x9C590B;
pub const C_AMBER_SOFT: u32 = 0xFBF0DC;

pub const C_GREEN: u32 = 0x0D2A22;
pub const C_GREEN_SOFT: u32 = 0xE8F0E9;
pub const C_GREEN_TEXT: u32 = 0x2E6B52;
pub const C_CREAM: u32 = 0xFFF8EA;
pub const C_DANGER: u32 = 0xC85B45;

pub fn c(hex: u32) -> Color {
    Color::hex(hex)
}

/// 把 windui 的默认亮色主题调成这套暖色配色，让内置输入框、开关、按钮与自绘卡片统一。
pub fn app_theme() -> Theme {
    let mut t = Theme::default();

    t.palette.accent = c(C_AMBER);
    t.palette.accent_hover = c(C_AMBER_HOVER);
    t.palette.accent_active = c(C_AMBER_ACTIVE);
    t.palette.on_accent = c(0x16241D);
    t.palette.accent_text = Some(c(C_AMBER_TEXT));
    t.palette.bg = c(C_BG);
    t.palette.surface = c(C_CARD);
    t.palette.surface_alt = c(C_FIELD);
    t.palette.surface_inverse = c(C_GREEN);
    t.palette.on_surface_inverse = c(C_CREAM);
    t.palette.text = c(C_INK);
    t.palette.text_muted = c(C_MUTED);
    t.palette.text_subtle = c(C_SUBTLE);
    t.palette.text_disabled = c(0xB4B6AC);
    t.palette.border = c(C_BORDER);
    t.palette.track = c(0xD9D3C5);
    t.palette.placeholder = c(0xA6A79D);
    t.palette.divider = c(C_DIVIDER);
    t.palette.danger = c(C_DANGER);
    t.palette.success = c(0x3F8F6B);
    t.palette.warning = c(C_AMBER);

    t.input.bg = Some(c(C_FIELD));
    t.input.border = Some(c(C_BORDER));
    t.input.border_focus = Some(c(C_AMBER));
    t.input.placeholder = Some(c(0xA6A79D));
    t.input.selection = Some(Color::rgba(233, 162, 61, 76));
    t.input.cursor = Some(c(C_INK));
    t.input.corner = Some(12.0);

    t.button.corner = Some(12.0);

    t
}