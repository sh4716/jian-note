//! Built-in 4 themes (exact palette parity with QSS themes) & Simplified Chinese font selection.

use iced::border::Radius;
use iced::widget::{
    button, checkbox, container, mouse_area, scrollable, slider, text_editor, text_input,
};
use iced::{Background, Border, Color, Element, Font, Length, Padding, Shadow, Theme, Vector};
use std::sync::OnceLock;

pub const THEMES: &[(&str, &str)] = &[
    ("warm_yellow", "米黄便签"),
    ("light_gray", "浅灰简约"),
    ("dark", "暗黑护眼"),
    ("eye_green", "护眼青绿"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppThemeKey {
    WarmYellow,
    LightGray,
    Dark,
    EyeGreen,
}

impl AppThemeKey {
    pub fn from_key(key: &str) -> Self {
        match key {
            "light_gray" => Self::LightGray,
            "dark" => Self::Dark,
            "eye_green" => Self::EyeGreen,
            _ => Self::WarmYellow,
        }
    }

    pub fn as_key(self) -> &'static str {
        match self {
            Self::WarmYellow => "warm_yellow",
            Self::LightGray => "light_gray",
            Self::Dark => "dark",
            Self::EyeGreen => "eye_green",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::WarmYellow => "米黄便签",
            Self::LightGray => "浅灰简约",
            Self::Dark => "暗黑护眼",
            Self::EyeGreen => "护眼青绿",
        }
    }

    pub fn is_dark(self) -> bool {
        matches!(self, Self::Dark)
    }

    pub fn palette(self) -> ThemePalette {
        match self {
            Self::WarmYellow => ThemePalette {
                bg: hex(0xFFFBF0),
                border: hex(0xE2D1A8),
                title_bg: hex(0xFEF3C7),
                title_border: hex(0xEBD8A7),
                title_fg: hex(0x5B3E11),
                tab_bg: hex(0xFDF6E0),
                tab_border: hex(0xEDE0BC),
                tab_fg: hex(0x786445),
                tab_active_fg: hex(0xB45309),
                accent: hex(0xD97706),
                accent_hover: hex(0xB45309),
                fg: hex(0x2B2418),
                muted: hex(0x8A7757),
                card_bg: hex(0xFFFFFF),
                card_hover_bg: hex(0xFFFDF7),
                card_pinned_bg: hex(0xFFFDF4),
                card_border: hex(0xECE0BF),
                pill_bg: hex(0xFAF1D6),
                pill_hover: hex(0xFDE68A),
                pill_fg: hex(0x6B532C),
                input_bg: hex(0xFFFFFF),
                input_border: hex(0xE5D5AE),
                selection_bg: hex(0xFDE68A),
                badge_active_bg: hex(0xDCFCE7),
                badge_active_fg: hex(0x166534),
                badge_paused_bg: hex(0xFEE2E2),
                badge_paused_fg: hex(0x991B1B),
                badge_degraded_bg: hex(0xFEF9C3),
                badge_degraded_fg: hex(0x854D0E),
                type_badge_bg: hex(0xFEF3C7),
                type_badge_fg: hex(0x92400E),
                warning_bg: hex(0xFEF3C7),
                warning_border: hex(0xF59E0B),
                danger: hex(0xDC2626),
                danger_bg: hex(0xFEE2E2),
                edge_strip_bg: hex(0xF59E0B),
                edge_strip_border: hex(0xD97706),
                icon_hex: "#334155",
                is_dark: false,
            },
            Self::LightGray => ThemePalette {
                bg: hex(0xF4F6F9),
                border: hex(0xCBD5E1),
                title_bg: hex(0xE9EEF5),
                title_border: hex(0xD5DEE9),
                title_fg: hex(0x0F172A),
                tab_bg: hex(0xEEF2F7),
                tab_border: hex(0xD8E0EA),
                tab_fg: hex(0x64748B),
                tab_active_fg: hex(0x2563EB),
                accent: hex(0x2563EB),
                accent_hover: hex(0x1D4ED8),
                fg: hex(0x1E293B),
                muted: hex(0x64748B),
                card_bg: hex(0xFFFFFF),
                card_hover_bg: hex(0xF8FAFC),
                card_pinned_bg: hex(0xF0F7FF),
                card_border: hex(0xDCE3EC),
                pill_bg: hex(0xE2E8F0),
                pill_hover: hex(0xCBD5E1),
                pill_fg: hex(0x334155),
                input_bg: hex(0xFFFFFF),
                input_border: hex(0xCBD5E1),
                selection_bg: hex(0xBFDBFE),
                badge_active_bg: hex(0xDCFCE7),
                badge_active_fg: hex(0x166534),
                badge_paused_bg: hex(0xFEE2E2),
                badge_paused_fg: hex(0x991B1B),
                badge_degraded_bg: hex(0xFEF9C3),
                badge_degraded_fg: hex(0x854D0E),
                type_badge_bg: hex(0xDBEAFE),
                type_badge_fg: hex(0x1E40AF),
                warning_bg: hex(0xFEF9C3),
                warning_border: hex(0xEAB308),
                danger: hex(0xDC2626),
                danger_bg: hex(0xFEE2E2),
                edge_strip_bg: hex(0x3B82F6),
                edge_strip_border: hex(0x2563EB),
                icon_hex: "#334155",
                is_dark: false,
            },
            Self::Dark => ThemePalette {
                bg: hex(0x1B1E24),
                border: hex(0x353C49),
                title_bg: hex(0x232730),
                title_border: hex(0x323946),
                title_fg: hex(0xF8FAFC),
                tab_bg: hex(0x20242C),
                tab_border: hex(0x323946),
                tab_fg: hex(0x94A3B8),
                tab_active_fg: hex(0x60A5FA),
                accent: hex(0x3B82F6),
                accent_hover: hex(0x2563EB),
                fg: hex(0xE2E8F0),
                muted: hex(0x94A3B8),
                card_bg: hex(0x252A34),
                card_hover_bg: hex(0x2B313D),
                card_pinned_bg: hex(0x242D3C),
                card_border: hex(0x363E4D),
                pill_bg: hex(0x2A303C),
                pill_hover: hex(0x363E4E),
                pill_fg: hex(0xCBD5E1),
                input_bg: hex(0x252A34),
                input_border: hex(0x3A4252),
                selection_bg: hex(0x2563EB),
                badge_active_bg: hex(0x14532D),
                badge_active_fg: hex(0x86EFAC),
                badge_paused_bg: hex(0x7F1D1D),
                badge_paused_fg: hex(0xFCA5A5),
                badge_degraded_bg: hex(0x713F12),
                badge_degraded_fg: hex(0xFDE047),
                type_badge_bg: hex(0x1E3A5F),
                type_badge_fg: hex(0x93C5FD),
                warning_bg: hex(0x422006),
                warning_border: hex(0xCA8A04),
                danger: hex(0xEF4444),
                danger_bg: hex(0x450A0A),
                edge_strip_bg: hex(0x3B82F6),
                edge_strip_border: hex(0x60A5FA),
                icon_hex: "#CBD5E1",
                is_dark: true,
            },
            Self::EyeGreen => ThemePalette {
                bg: hex(0xEDF6EE),
                border: hex(0xB7D8BC),
                title_bg: hex(0xDCEEE0),
                title_border: hex(0xC2E0C7),
                title_fg: hex(0x1B4332),
                tab_bg: hex(0xE3F2E5),
                tab_border: hex(0xC6E2CA),
                tab_fg: hex(0x486B51),
                tab_active_fg: hex(0x2E7D32),
                accent: hex(0x2E7D32),
                accent_hover: hex(0x1B5E20),
                fg: hex(0x1E3022),
                muted: hex(0x52755A),
                card_bg: hex(0xF9FDF9),
                card_hover_bg: hex(0xF2FAF3),
                card_pinned_bg: hex(0xE8F6EA),
                card_border: hex(0xC5E1C9),
                pill_bg: hex(0xDDF0E0),
                pill_hover: hex(0xC8E6C9),
                pill_fg: hex(0x2D5A3D),
                input_bg: hex(0xF9FDF9),
                input_border: hex(0xBEDBC3),
                selection_bg: hex(0xA5D6A7),
                badge_active_bg: hex(0xC8E6C9),
                badge_active_fg: hex(0x1B5E20),
                badge_paused_bg: hex(0xFEE2E2),
                badge_paused_fg: hex(0x991B1B),
                badge_degraded_bg: hex(0xFEF9C3),
                badge_degraded_fg: hex(0x854D0E),
                type_badge_bg: hex(0xD7EFE0),
                type_badge_fg: hex(0x1B5E20),
                warning_bg: hex(0xFEF9C3),
                warning_border: hex(0xEAB308),
                danger: hex(0xDC2626),
                danger_bg: hex(0xFEE2E2),
                edge_strip_bg: hex(0x2E7D32),
                edge_strip_border: hex(0x1B5E20),
                icon_hex: "#334155",
                is_dark: false,
            },
        }
    }

    pub fn iced_theme(self) -> Theme {
        let p = self.palette();
        Theme::custom(
            self.label().to_string(),
            iced::theme::Palette {
                background: p.bg,
                text: p.fg,
                primary: p.accent,
                success: hex(0x16A34A),
                warning: hex(0xD97706),
                danger: p.danger,
            },
        )
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ThemePalette {
    pub bg: Color,
    pub border: Color,
    pub title_bg: Color,
    pub title_border: Color,
    pub title_fg: Color,
    pub tab_bg: Color,
    pub tab_border: Color,
    pub tab_fg: Color,
    pub tab_active_fg: Color,
    pub accent: Color,
    pub accent_hover: Color,
    pub fg: Color,
    pub muted: Color,
    pub card_bg: Color,
    pub card_hover_bg: Color,
    pub card_pinned_bg: Color,
    pub card_border: Color,
    pub pill_bg: Color,
    pub pill_hover: Color,
    pub pill_fg: Color,
    pub input_bg: Color,
    pub input_border: Color,
    pub selection_bg: Color,
    pub badge_active_bg: Color,
    pub badge_active_fg: Color,
    pub badge_paused_bg: Color,
    pub badge_paused_fg: Color,
    pub badge_degraded_bg: Color,
    pub badge_degraded_fg: Color,
    pub type_badge_bg: Color,
    pub type_badge_fg: Color,
    pub warning_bg: Color,
    pub warning_border: Color,
    pub danger: Color,
    pub danger_bg: Color,
    pub edge_strip_bg: Color,
    pub edge_strip_border: Color,
    pub icon_hex: &'static str,
    pub is_dark: bool,
}

pub const fn hex(rgb: u32) -> Color {
    Color::from_rgb(
        ((rgb >> 16) & 0xFF) as f32 / 255.0,
        ((rgb >> 8) & 0xFF) as f32 / 255.0,
        (rgb & 0xFF) as f32 / 255.0,
    )
}

pub fn parse_hex_color(s: &str) -> Color {
    let trimmed = s.trim().trim_start_matches('#');
    if trimmed.len() == 6
        && let Ok(v) = u32::from_str_radix(trimmed, 16)
    {
        return hex(v);
    }
    hex(0xFFF9C4)
}

pub fn is_dark_hex(s: &str) -> bool {
    let c = parse_hex_color(s);
    let lum = 0.299 * (c.r * 255.0) + 0.587 * (c.g * 255.0) + 0.114 * (c.b * 255.0);
    lum < 130.0
}

pub fn with_alpha(c: Color, alpha: f32) -> Color {
    Color {
        a: alpha.clamp(0.0, 1.0),
        ..c
    }
}

/// Detect and return the best installed Simplified Chinese system font family
/// so CJK glyphs never accidentally fall back to Japanese glyph variants (Noto Sans CJK JP).
pub fn detect_preferred_sc_font() -> Font {
    static PREFERRED: OnceLock<Font> = OnceLock::new();
    *PREFERRED.get_or_init(|| {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();

        #[cfg(target_os = "windows")]
        let candidates: &[&str] = &[
            "Microsoft YaHei UI",
            "Microsoft YaHei",
            "Noto Sans CJK SC",
            "Source Han Sans SC",
            "SimHei",
            "PingFang SC",
        ];
        #[cfg(not(target_os = "windows"))]
        let candidates: &[&str] = &[
            "Noto Sans CJK SC",
            "Noto Sans SC",
            "Source Han Sans SC",
            "Source Han Sans CN",
            "WenQuanYi Micro Hei",
            "WenQuanYi Zen Hei",
            "PingFang SC",
            "Hiragino Sans GB",
            "Droid Sans Fallback",
            "AR PL UMing CN",
            "Microsoft YaHei",
        ];

        for cand in candidates {
            let exists = db.faces().any(|face| {
                face.families
                    .iter()
                    .any(|(fam, _)| fam.eq_ignore_ascii_case(cand))
            });
            if exists {
                return Font::with_name(cand);
            }
        }
        Font::DEFAULT
    })
}

// =========================================================================
// Reusable iced widget styles
// =========================================================================
pub fn root_container_style(
    p: ThemePalette,
    opacity: f32,
    rounded: bool,
) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        text_color: Some(p.fg),
        background: Some(Background::Color(with_alpha(p.bg, opacity))),
        border: Border {
            color: p.border,
            width: 1.0,
            radius: if rounded { Radius::from(10.0) } else { Radius::from(0.0) },
        },
        shadow: Shadow::default(),
        snap: true,
    }
}

pub fn edge_hidden_style(p: ThemePalette) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        text_color: Some(Color::WHITE),
        background: Some(Background::Color(with_alpha(p.edge_strip_bg, 0.85))),
        border: Border {
            color: p.edge_strip_border,
            width: 1.0,
            radius: Radius::from(3.0),
        },
        shadow: Shadow::default(),
        snap: true,
    }
}

pub fn title_bar_style(
    p: ThemePalette,
    opacity: f32,
    rounded: bool,
) -> impl Fn(&Theme) -> container::Style {
    let r = if rounded {
        Radius {
            top_left: 9.0,
            top_right: 9.0,
            bottom_right: 0.0,
            bottom_left: 0.0,
        }
    } else {
        Radius::from(0.0)
    };
    move |_| container::Style {
        text_color: Some(p.title_fg),
        background: Some(Background::Color(with_alpha(p.title_bg, opacity))),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: r,
        },
        shadow: Shadow::default(),
        snap: true,
    }
}

pub fn tab_bar_style(p: ThemePalette, opacity: f32) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        text_color: Some(p.tab_fg),
        background: Some(Background::Color(with_alpha(p.tab_bg, opacity))),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: Radius::from(0.0),
        },
        shadow: Shadow::default(),
        snap: true,
    }
}

pub fn divider_style(color: Color, opacity: f32) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(with_alpha(color, opacity))),
        ..Default::default()
    }
}

pub fn card_style(p: ThemePalette, pinned: bool) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        text_color: Some(p.fg),
        background: Some(Background::Color(if pinned {
            p.card_pinned_bg
        } else {
            p.card_bg
        })),
        border: Border {
            color: if pinned { p.accent } else { p.card_border },
            width: if pinned { 1.5 } else { 1.0 },
            radius: Radius::from(8.0),
        },
        shadow: Shadow::default(),
        snap: true,
    }
}

pub fn group_box_style(p: ThemePalette) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        text_color: Some(p.fg),
        background: Some(Background::Color(p.card_bg)),
        border: Border {
            color: p.card_border,
            width: 1.0,
            radius: Radius::from(8.0),
        },
        shadow: Shadow::default(),
        snap: true,
    }
}

pub fn warning_banner_style(p: ThemePalette) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        text_color: Some(p.fg),
        background: Some(Background::Color(p.warning_bg)),
        border: Border {
            color: p.warning_border,
            width: 1.0,
            radius: Radius::from(6.0),
        },
        shadow: Shadow::default(),
        snap: true,
    }
}

pub fn badge_style(bg: Color, fg: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        text_color: Some(fg),
        background: Some(Background::Color(bg)),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: Radius::from(8.0),
        },
        shadow: Shadow::default(),
        snap: true,
    }
}

pub fn toast_style() -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        text_color: Some(hex(0xFAFAFA)),
        background: Some(Background::Color(Color::from_rgba(0.09, 0.09, 0.11, 0.90))),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: Radius::from(14.0),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.25),
            offset: Vector::new(0.0, 2.0),
            blur_radius: 6.0,
        },
        snap: true,
    }
}

pub fn title_btn_style(
    p: ThemePalette,
    active: bool,
    is_close: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let bg = match status {
            button::Status::Hovered if is_close => Some(Background::Color(p.danger)),
            button::Status::Pressed if is_close => Some(Background::Color(p.danger)),
            button::Status::Hovered => Some(Background::Color(with_alpha(p.accent, 0.18))),
            button::Status::Pressed => Some(Background::Color(with_alpha(p.accent, 0.28))),
            _ if active => Some(Background::Color(p.accent)),
            _ => None,
        };
        let fg = if active || (is_close && matches!(status, button::Status::Hovered | button::Status::Pressed)) {
            Color::WHITE
        } else {
            p.title_fg
        };
        button::Style {
            background: bg,
            text_color: fg,
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: Radius::from(5.0),
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

pub fn tab_btn_style(
    p: ThemePalette,
    selected: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let bg = if selected {
            Some(Background::Color(p.bg))
        } else if matches!(status, button::Status::Hovered) {
            Some(Background::Color(with_alpha(p.accent, 0.08)))
        } else {
            None
        };
        button::Style {
            background: bg,
            text_color: if selected { p.tab_active_fg } else { p.tab_fg },
            border: Border {
                color: if selected { p.accent } else { Color::TRANSPARENT },
                width: if selected { 1.5 } else { 0.0 },
                radius: Radius::from(5.0),
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

pub fn primary_btn_style(p: ThemePalette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let bg = match status {
            button::Status::Hovered | button::Status::Pressed => p.accent_hover,
            button::Status::Disabled => with_alpha(p.accent, 0.45),
            button::Status::Active => p.accent,
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: Color::WHITE,
            border: Border {
                color: p.accent_hover,
                width: 1.0,
                radius: Radius::from(6.0),
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

pub fn secondary_btn_style(p: ThemePalette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let bg = match status {
            button::Status::Hovered => p.pill_hover,
            button::Status::Pressed => with_alpha(p.accent, 0.20),
            button::Status::Disabled => with_alpha(p.card_bg, 0.5),
            button::Status::Active => p.card_bg,
        };
        let fg = if matches!(status, button::Status::Disabled) {
            p.muted
        } else {
            p.fg
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: fg,
            border: Border {
                color: if matches!(status, button::Status::Hovered) {
                    p.accent
                } else {
                    p.card_border
                },
                width: 1.0,
                radius: Radius::from(6.0),
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

pub fn pill_btn_style(
    p: ThemePalette,
    selected: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let (bg, fg, border_c) = if selected {
            (p.accent, Color::WHITE, p.accent_hover)
        } else if matches!(status, button::Status::Hovered | button::Status::Pressed) {
            (p.pill_hover, p.pill_fg, p.accent)
        } else {
            (p.pill_bg, p.pill_fg, p.card_border)
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: fg,
            border: Border {
                color: border_c,
                width: 1.0,
                radius: Radius::from(11.0),
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

pub fn card_action_btn_style(
    p: ThemePalette,
    danger: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let (bg, fg, bc) = match status {
            button::Status::Hovered | button::Status::Pressed if danger => {
                (p.danger_bg, p.danger, p.danger)
            }
            button::Status::Hovered | button::Status::Pressed => (p.pill_hover, p.fg, p.accent),
            button::Status::Disabled => (with_alpha(p.pill_bg, 0.5), p.muted, p.card_border),
            button::Status::Active => (p.pill_bg, p.pill_fg, p.card_border),
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: fg,
            border: Border {
                color: bc,
                width: 1.0,
                radius: Radius::from(4.0),
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

pub fn list_item_btn_style(
    p: ThemePalette,
    selected: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let bg = if selected {
            p.pill_hover
        } else if matches!(status, button::Status::Hovered) {
            p.pill_bg
        } else {
            p.card_bg
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: if selected { p.tab_active_fg } else { p.fg },
            border: Border {
                color: if selected { p.accent } else { p.card_border },
                width: if selected { 1.0 } else { 0.5 },
                radius: Radius::from(5.0),
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

pub fn swatch_btn_style(
    swatch_color: Color,
    selected: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| button::Style {
        background: Some(Background::Color(swatch_color)),
        text_color: Color::TRANSPARENT,
        border: Border {
            color: if selected || matches!(status, button::Status::Hovered) {
                hex(0x0F172A)
            } else {
                hex(0x94A3B8)
            },
            width: if selected { 2.0 } else { 1.0 },
            radius: Radius::from(8.0),
        },
        shadow: Shadow::default(),
        snap: true,
    }
}

pub fn input_style(p: ThemePalette) -> impl Fn(&Theme, text_input::Status) -> text_input::Style {
    move |_, status| {
        let border_color = match status {
            text_input::Status::Focused { .. } => p.accent,
            text_input::Status::Hovered => p.accent,
            _ => p.input_border,
        };
        text_input::Style {
            background: Background::Color(p.input_bg),
            border: Border {
                color: border_color,
                width: 1.0,
                radius: Radius::from(6.0),
            },
            icon: p.muted,
            placeholder: p.muted,
            value: p.fg,
            selection: p.selection_bg,
        }
    }
}

#[allow(dead_code)]
pub fn editor_style(p: ThemePalette) -> impl Fn(&Theme, text_editor::Status) -> text_editor::Style {
    move |_, status| {
        let border_color = match status {
            text_editor::Status::Focused { .. } => p.accent,
            text_editor::Status::Hovered => p.accent,
            _ => p.input_border,
        };
        text_editor::Style {
            background: Background::Color(p.input_bg),
            border: Border {
                color: border_color,
                width: 1.0,
                radius: Radius::from(6.0),
            },
            placeholder: p.muted,
            value: p.fg,
            selection: p.selection_bg,
        }
    }
}

pub fn checkbox_style(p: ThemePalette) -> impl Fn(&Theme, checkbox::Status) -> checkbox::Style {
    move |_, status| {
        let checked = matches!(
            status,
            checkbox::Status::Active { is_checked: true }
                | checkbox::Status::Hovered { is_checked: true }
                | checkbox::Status::Disabled { is_checked: true }
        );
        checkbox::Style {
            background: Background::Color(if checked { p.accent } else { p.input_bg }),
            icon_color: Color::WHITE,
            border: Border {
                color: if checked { p.accent } else { p.input_border },
                width: 1.2,
                radius: Radius::from(4.0),
            },
            text_color: Some(p.fg),
        }
    }
}

pub fn slider_style(p: ThemePalette) -> impl Fn(&Theme, slider::Status) -> slider::Style {
    move |_, _| slider::Style {
        rail: slider::Rail {
            backgrounds: (
                Background::Color(p.accent),
                Background::Color(p.card_border),
            ),
            width: 4.0,
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: Radius::from(2.0),
            },
        },
        handle: slider::Handle {
            shape: slider::HandleShape::Circle { radius: 7.0 },
            background: Background::Color(p.accent),
            border_width: 1.5,
            border_color: Color::WHITE,
        },
    }
}

pub fn transparent_btn_style(
    fg: Color,
    hover_bg: Color,
    active_bg: Option<Color>,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let bg = match status {
            button::Status::Hovered | button::Status::Pressed => Some(Background::Color(hover_bg)),
            _ => active_bg.map(Background::Color),
        };
        button::Style {
            background: bg,
            text_color: fg,
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: Radius::from(4.0),
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ScrollableEditorColors {
    pub background: Color,
    pub border_color: Color,
    pub border_width: f32,
    pub border_radius: f32,
    pub text_color: Color,
    pub placeholder_color: Color,
    pub selection_color: Color,
    pub scrollbar_rail: Color,
    pub scrollbar_thumb: Color,
    pub scrollbar_thumb_hover: Color,
}

impl ScrollableEditorColors {
    pub fn from_palette(p: ThemePalette) -> Self {
        Self {
            background: p.input_bg,
            border_color: p.input_border,
            border_width: 1.0,
            border_radius: 6.0,
            text_color: p.fg,
            placeholder_color: p.muted,
            selection_color: p.selection_bg,
            scrollbar_rail: if p.is_dark {
                Color::from_rgba(1.0, 1.0, 1.0, 0.05)
            } else {
                Color::from_rgba(0.0, 0.0, 0.0, 0.04)
            },
            scrollbar_thumb: if p.is_dark {
                Color::from_rgba(1.0, 1.0, 1.0, 0.24)
            } else {
                Color::from_rgba(0.0, 0.0, 0.0, 0.22)
            },
            scrollbar_thumb_hover: if p.is_dark {
                Color::from_rgba(1.0, 1.0, 1.0, 0.42)
            } else {
                Color::from_rgba(0.0, 0.0, 0.0, 0.38)
            },
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn for_floating(
        background: Color,
        border_color: Color,
        border_width: f32,
        border_radius: f32,
        text_color: Color,
        placeholder_color: Color,
        selection_color: Color,
        dark: bool,
    ) -> Self {
        Self {
            background,
            border_color,
            border_width,
            border_radius,
            text_color,
            placeholder_color,
            selection_color,
            scrollbar_rail: if dark {
                Color::from_rgba(1.0, 1.0, 1.0, 0.06)
            } else {
                Color::from_rgba(0.0, 0.0, 0.0, 0.05)
            },
            scrollbar_thumb: if dark {
                Color::from_rgba(1.0, 1.0, 1.0, 0.26)
            } else {
                Color::from_rgba(0.15, 0.13, 0.11, 0.24)
            },
            scrollbar_thumb_hover: if dark {
                Color::from_rgba(1.0, 1.0, 1.0, 0.45)
            } else {
                Color::from_rgba(0.15, 0.13, 0.11, 0.42)
            },
        }
    }
}

/// Multi-line text editor wrapped in a clipped `scrollable` with a slim themed vertical scrollbar.
///
/// Why this is critical on `iced 0.14` + `tiny-skia`:
/// - `TextEditor` with `height(Length::Fill)` renders no scrollbar AND triggers an `iced_tiny_skia`
///   clip-mask bypass (`physical_bounds.is_within(&clip_bounds) == true`), causing scrolled glyphs
///   to bleed outside the box and stack/overlap at the top & bottom borders.
/// - Wrapping `text_editor(...).height(Length::Shrink)` inside `scrollable` hands scrolling to
///   `scrollable`, automatically renders a vertical scrollbar on overflow, and forces `tiny-skia`
///   to apply pixel-exact `clip_mask` clipping on every frame.
#[allow(clippy::too_many_arguments)]
pub fn scrollable_text_editor<'a, Message: Clone + 'a>(
    content: &'a text_editor::Content,
    placeholder: &'a str,
    font_size: f32,
    height: Length,
    colors: ScrollableEditorColors,
    editor_id: Option<iced::widget::Id>,
    scroll_id: Option<iced::widget::Id>,
    on_action: impl Fn(text_editor::Action) -> Message + 'a,
    on_focus_empty: Option<Message>,
    on_scroll: Option<Box<dyn Fn(scrollable::Viewport) -> Message + 'a>>,
) -> Element<'a, Message> {
    let mut ed = text_editor(content)
        .placeholder(placeholder)
        .on_action(on_action)
        .size(font_size)
        .padding(Padding {
            top: 5.0,
            right: 8.0,
            bottom: 5.0,
            left: 6.0,
        })
        .height(Length::Shrink)
        .style(move |_: &Theme, _| text_editor::Style {
            background: Background::Color(Color::TRANSPARENT),
            border: Border::default(),
            placeholder: colors.placeholder_color,
            value: colors.text_color,
            selection: colors.selection_color,
        });
    if let Some(eid) = editor_id {
        ed = ed.id(eid);
    }

    let mut sc = scrollable(ed)
        .width(Length::Fill)
        .height(Length::Fill)
        .direction(scrollable::Direction::Vertical(
            scrollable::Scrollbar::new()
                .width(6)
                .scroller_width(5)
                .margin(1),
        ))
        .style(move |_: &Theme, status| {
            let hovered = matches!(
                status,
                scrollable::Status::Hovered {
                    is_vertical_scrollbar_hovered: true,
                    ..
                } | scrollable::Status::Dragged {
                    is_vertical_scrollbar_dragged: true,
                    ..
                }
            );
            let rail = scrollable::Rail {
                background: Some(Background::Color(colors.scrollbar_rail)),
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: Radius::from(3.0),
                },
                scroller: scrollable::Scroller {
                    background: Background::Color(if hovered {
                        colors.scrollbar_thumb_hover
                    } else {
                        colors.scrollbar_thumb
                    }),
                    border: Border {
                        color: Color::TRANSPARENT,
                        width: 0.0,
                        radius: Radius::from(3.0),
                    },
                },
            };
            scrollable::Style {
                container: container::Style::default(),
                vertical_rail: rail,
                horizontal_rail: rail,
                gap: None,
                auto_scroll: scrollable::AutoScroll {
                    background: Background::Color(colors.background),
                    border: Border {
                        color: colors.border_color,
                        width: 1.0,
                        radius: Radius::from(12.0),
                    },
                    shadow: Shadow::default(),
                    icon: colors.text_color,
                },
            }
        });
    if let Some(sid) = scroll_id {
        sc = sc.id(sid);
    }
    if let Some(cb) = on_scroll {
        sc = sc.on_scroll(cb);
    }

    let sc_el: Element<'a, Message> = sc.into();
    let cur_pos = content.cursor().position;
    let cur_line_len = content
        .line(cur_pos.line)
        .map(|l| l.text.len())
        .unwrap_or(0);
    let cursor_sig = (cur_pos.line, cur_pos.column, content.line_count(), cur_line_len);
    let auto_follow: Element<'a, Message> = Element::new(AutoFollowCaretScroll {
        content: sc_el,
        cursor_sig,
    });

    let inner: Element<'a, Message> = if let Some(focus_msg) = on_focus_empty {
        mouse_area(auto_follow)
            .on_press(focus_msg)
            .interaction(iced::mouse::Interaction::Text)
            .into()
    } else {
        auto_follow
    };

    container(inner)
        .width(Length::Fill)
        .height(height)
        .padding(Padding {
            top: 1.0,
            right: 2.0,
            bottom: 1.0,
            left: 1.0,
        })
        .style(move |_: &Theme| container::Style {
            text_color: Some(colors.text_color),
            background: Some(Background::Color(colors.background)),
            border: Border {
                color: colors.border_color,
                width: colors.border_width,
                radius: Radius::from(colors.border_radius),
            },
            shadow: Shadow::default(),
            snap: true,
        })
        .into()
}

/// Wrapper around `Scrollable(TextEditor)` that keeps the real `cosmic-text` caret inside the
/// scrollable viewport on any keyboard edit/navigation without ever fighting manual wheel/bar scrolling.
struct AutoFollowCaretScroll<'a, Message> {
    content: Element<'a, Message>,
    cursor_sig: (usize, usize, usize, usize),
}

#[derive(Default)]
struct AutoFollowCaretState {
    last_cursor_sig: Option<(usize, usize, usize, usize)>,
    pending_follow: bool,
}

impl<Message> iced::advanced::Widget<Message, Theme, iced::Renderer>
    for AutoFollowCaretScroll<'_, Message>
{
    fn tag(&self) -> iced::advanced::widget::tree::Tag {
        iced::advanced::widget::tree::Tag::of::<AutoFollowCaretState>()
    }

    fn state(&self) -> iced::advanced::widget::tree::State {
        iced::advanced::widget::tree::State::new(AutoFollowCaretState {
            last_cursor_sig: Some(self.cursor_sig),
            pending_follow: false,
        })
    }

    fn size(&self) -> iced::Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> iced::Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn children(&self) -> Vec<iced::advanced::widget::Tree> {
        vec![iced::advanced::widget::Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut iced::advanced::widget::Tree) {
        let state = tree.state.downcast_mut::<AutoFollowCaretState>();
        if let Some(prev) = state.last_cursor_sig {
            if prev != self.cursor_sig {
                state.last_cursor_sig = Some(self.cursor_sig);
                state.pending_follow = true;
            }
        } else {
            state.last_cursor_sig = Some(self.cursor_sig);
        }
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn layout(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        renderer: &iced::Renderer,
        limits: &iced::advanced::layout::Limits,
    ) -> iced::advanced::layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn iced::advanced::widget::Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        event: &iced::Event,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::advanced::mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn iced::advanced::Clipboard,
        shell: &mut iced::advanced::Shell<'_, Message>,
        viewport: &iced::Rectangle,
    ) {
        let had_ime = shell.input_method().is_enabled();

        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );

        let is_redraw = matches!(
            event,
            iced::Event::Window(iced::window::Event::RedrawRequested(_))
        );
        if !is_redraw {
            return;
        }

        let state = tree.state.downcast_mut::<AutoFollowCaretState>();
        if !state.pending_follow {
            return;
        }
        state.pending_follow = false;

        if had_ime {
            return;
        }
        let iced::advanced::InputMethod::Enabled { cursor: caret, .. } = *shell.input_method()
        else {
            return;
        };

        let vp = layout.bounds();
        if vp.height <= 1.0 {
            return;
        }

        let pad_bottom = 8.0;
        let pad_top = 6.0;
        let delta_y = if caret.y + caret.height + pad_bottom > vp.y + vp.height {
            (caret.y + caret.height + pad_bottom) - (vp.y + vp.height)
        } else if caret.y - pad_top < vp.y {
            (caret.y - pad_top) - vp.y
        } else {
            0.0
        };

        if delta_y.abs() <= 0.5 {
            return;
        }

        struct ScrollByDelta {
            delta_y: f32,
            applied_dy: f32,
            done: bool,
        }

        impl iced::advanced::widget::Operation<()> for ScrollByDelta {
            fn traverse(
                &mut self,
                operate: &mut dyn FnMut(&mut dyn iced::advanced::widget::Operation<()>),
            ) {
                if !self.done {
                    operate(self);
                }
            }

            fn scrollable(
                &mut self,
                _id: Option<&iced::widget::Id>,
                bounds: iced::Rectangle,
                content_bounds: iced::Rectangle,
                translation: iced::Vector,
                state: &mut dyn iced::advanced::widget::operation::Scrollable,
            ) {
                if self.done {
                    return;
                }
                self.done = true;
                let max_scroll = (content_bounds.height - bounds.height).max(0.0);
                let old_y = translation.y;
                let new_y = (old_y + self.delta_y).clamp(0.0, max_scroll);
                self.applied_dy = new_y - old_y;
                if self.applied_dy.abs() > 0.25 {
                    state.scroll_to(iced::widget::operation::AbsoluteOffset {
                        x: None,
                        y: Some(new_y),
                    });
                }
            }
        }

        let mut scroll_op = ScrollByDelta {
            delta_y,
            applied_dy: 0.0,
            done: false,
        };
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, &mut scroll_op);

        if scroll_op.applied_dy.abs() > 0.25 {
            if let iced::advanced::InputMethod::Enabled {
                cursor: ime_cursor, ..
            } = shell.input_method_mut()
            {
                ime_cursor.y -= scroll_op.applied_dy;
            }
            shell.request_redraw();
        }
    }

    fn mouse_interaction(
        &self,
        tree: &iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::advanced::mouse::Cursor,
        viewport: &iced::Rectangle,
        renderer: &iced::Renderer,
    ) -> iced::advanced::mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn draw(
        &self,
        tree: &iced::advanced::widget::Tree,
        renderer: &mut iced::Renderer,
        theme: &Theme,
        style: &iced::advanced::renderer::Style,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::advanced::mouse::Cursor,
        viewport: &iced::Rectangle,
    ) {
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &iced::Rectangle,
        translation: iced::Vector,
    ) -> Option<iced::advanced::overlay::Element<'b, Message, Theme, iced::Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}
