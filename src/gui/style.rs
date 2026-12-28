//! Visual theme palettes (Dark `#161719` & Light `#F5F6F8`) and widget styles.

use iced::border::Radius;
use iced::overlay::menu;
use iced::widget::{button, container, pick_list, rule, scrollable, slider, text_editor, text_input};
use iced::{Background, Border, Color, Shadow, Vector};

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub main_bg: Color,
    pub tray_bg: Color,
    pub console_dark_bg: Color,
    pub border: Color,
    pub border_strong: Color,
    pub text: Color,
    pub muted: Color,
    pub dim: Color,
    pub maroon: Color,
    pub maroon_highlight: Color,
    pub maroon_hover: Color,
    pub maroon_border: Color,
    pub maroon_primary: Color,
    pub maroon_primary_hover: Color,
    pub accent_text: Color,
    pub primary_text: Color,
    pub red_text: Color,
    pub green_text: Color,
    pub yellow_text: Color,
    pub orange_text: Color,
    pub scrollbar_thumb: Color,
    pub modal_backdrop: Color,
    pub shadow_color: Color,
}

pub const DARK: Palette = Palette {
    main_bg: Color::from_rgb(0.086, 0.090, 0.098),
    tray_bg: Color::from_rgb(0.145, 0.149, 0.165),
    console_dark_bg: Color::from_rgb(0.063, 0.067, 0.075),
    border: Color::from_rgba(1.0, 1.0, 1.0, 0.07),
    border_strong: Color::from_rgba(1.0, 1.0, 1.0, 0.14),
    text: Color::from_rgb(0.945, 0.953, 0.965),
    muted: Color::from_rgb(0.580, 0.600, 0.640),
    dim: Color::from_rgb(0.420, 0.440, 0.480),
    maroon: Color::from_rgb(0.502, 0.0, 0.0),
    maroon_highlight: Color::from_rgba(0.502, 0.0, 0.0, 0.28),
    maroon_hover: Color::from_rgba(0.502, 0.0, 0.0, 0.16),
    maroon_border: Color::from_rgba(0.502, 0.0, 0.0, 0.72),
    maroon_primary: Color::from_rgba(0.502, 0.0, 0.0, 0.58),
    maroon_primary_hover: Color::from_rgba(0.502, 0.0, 0.0, 0.84),
    accent_text: Color::from_rgb(0.92, 0.36, 0.36),
    primary_text: Color::from_rgb(0.96, 0.97, 0.98),
    red_text: Color::from_rgb(0.92, 0.36, 0.36),
    green_text: Color::from_rgb(0.43, 0.90, 0.68),
    yellow_text: Color::from_rgb(0.96, 0.80, 0.34),
    orange_text: Color::from_rgb(0.96, 0.58, 0.28),
    scrollbar_thumb: Color::from_rgba(1.0, 1.0, 1.0, 0.16),
    modal_backdrop: Color::from_rgba(0.0, 0.0, 0.0, 0.65),
    shadow_color: Color::from_rgba(0.0, 0.0, 0.0, 0.45),
};

pub const LIGHT: Palette = Palette {
    main_bg: Color::from_rgb(0.957, 0.961, 0.969),
    tray_bg: Color::from_rgb(1.0, 1.0, 1.0),
    console_dark_bg: Color::from_rgb(0.922, 0.929, 0.945),
    border: Color::from_rgba(0.06, 0.09, 0.16, 0.10),
    border_strong: Color::from_rgba(0.06, 0.09, 0.16, 0.20),
    text: Color::from_rgb(0.094, 0.102, 0.122),
    muted: Color::from_rgb(0.322, 0.345, 0.400),
    dim: Color::from_rgb(0.431, 0.455, 0.510),
    maroon: Color::from_rgb(0.580, 0.04, 0.06),
    maroon_highlight: Color::from_rgba(0.60, 0.05, 0.06, 0.14),
    maroon_hover: Color::from_rgba(0.60, 0.05, 0.06, 0.08),
    maroon_border: Color::from_rgba(0.60, 0.05, 0.06, 0.55),
    maroon_primary: Color::from_rgba(0.58, 0.04, 0.06, 0.90),
    maroon_primary_hover: Color::from_rgba(0.50, 0.02, 0.04, 1.0),
    accent_text: Color::from_rgb(0.76, 0.15, 0.15),
    primary_text: Color::from_rgb(0.98, 0.98, 0.99),
    red_text: Color::from_rgb(0.76, 0.15, 0.15),
    green_text: Color::from_rgb(0.08, 0.56, 0.33),
    yellow_text: Color::from_rgb(0.72, 0.48, 0.03),
    orange_text: Color::from_rgb(0.80, 0.39, 0.05),
    scrollbar_thumb: Color::from_rgba(0.06, 0.09, 0.16, 0.20),
    modal_backdrop: Color::from_rgba(0.06, 0.09, 0.16, 0.35),
    shadow_color: Color::from_rgba(0.06, 0.09, 0.16, 0.16),
};

pub fn palette(light_mode: bool) -> Palette {
    if light_mode { LIGHT } else { DARK }
}

pub fn parse_hex_color(raw: &str) -> Option<Color> {
    let hex = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some(Color::from_rgb8(r, g, b))
}

fn color_luminance(c: Color) -> f32 {
    0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b
}

pub fn rgb_to_hsv(c: Color) -> (f32, f32, f32) {
    let max = c.r.max(c.g).max(c.b);
    let min = c.r.min(c.g).min(c.b);
    let delta = max - min;
    let h = if delta < 1e-5 {
        0.0
    } else if (max - c.r).abs() < 1e-5 {
        60.0 * (((c.g - c.b) / delta).rem_euclid(6.0))
    } else if (max - c.g).abs() < 1e-5 {
        60.0 * ((c.b - c.r) / delta + 2.0)
    } else {
        60.0 * ((c.r - c.g) / delta + 4.0)
    };
    let s = if max < 1e-5 { 0.0 } else { delta / max };
    (h, s.clamp(0.0, 1.0), max.clamp(0.0, 1.0))
}

pub fn hsv_to_rgb(h_deg: f32, s: f32, v: f32) -> Color {
    let s = s.clamp(0.0, 1.0);
    let v = v.clamp(0.0, 1.0);
    let h = h_deg.rem_euclid(360.0) / 60.0;
    let c = v * s;
    let x = c * (1.0 - ((h % 2.0) - 1.0).abs());
    let m = v - c;
    let (r1, g1, b1) = if h < 1.0 {
        (c, x, 0.0)
    } else if h < 2.0 {
        (x, c, 0.0)
    } else if h < 3.0 {
        (0.0, c, x)
    } else if h < 4.0 {
        (0.0, x, c)
    } else if h < 5.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    Color::from_rgb(
        (r1 + m).clamp(0.0, 1.0),
        (g1 + m).clamp(0.0, 1.0),
        (b1 + m).clamp(0.0, 1.0),
    )
}

pub fn format_hex_color(c: Color) -> String {
    let r = (c.r.clamp(0.0, 1.0) * 255.0).round() as u8;
    let g = (c.g.clamp(0.0, 1.0) * 255.0).round() as u8;
    let b = (c.b.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{r:02X}{g:02X}{b:02X}")
}

/// Builds a `size x size` RGBA Hue/Saturation circle at full brightness (`V = 1.0`).
pub fn build_color_wheel_rgba(size: u32) -> Vec<u8> {
    let mut out = vec![0u8; (size * size * 4) as usize];
    let center = (size as f32) * 0.5;
    let radius = center - 1.5;
    for y in 0..size {
        for x in 0..size {
            let dx = x as f32 + 0.5 - center;
            let dy = y as f32 + 0.5 - center;
            let dist = (dx * dx + dy * dy).sqrt();
            let idx = ((y * size + x) * 4) as usize;
            if dist > radius + 1.0 {
                continue;
            }
            let alpha = if dist <= radius {
                255u8
            } else {
                ((1.0 - (dist - radius)).clamp(0.0, 1.0) * 255.0).round() as u8
            };
            let sat = (dist / radius).clamp(0.0, 1.0);
            let hue = dy.atan2(dx).to_degrees().rem_euclid(360.0);
            let col = hsv_to_rgb(hue, sat, 1.0);
            out[idx] = (col.r * 255.0).round() as u8;
            out[idx + 1] = (col.g * 255.0).round() as u8;
            out[idx + 2] = (col.b * 255.0).round() as u8;
            out[idx + 3] = alpha;
        }
    }
    out
}

pub fn theme_palette(
    light_mode: bool,
    bg_hex: &str,
    surface_hex: &str,
    accent_hex: &str,
) -> Palette {
    let mut p = palette(light_mode);
    if let Some(bg) = parse_hex_color(bg_hex) {
        p.main_bg = bg;
        let is_light = color_luminance(bg) > 0.42;
        p.console_dark_bg = if is_light {
            Color::from_rgb(
                (bg.r - 0.04).max(0.0),
                (bg.g - 0.04).max(0.0),
                (bg.b - 0.04).max(0.0),
            )
        } else {
            Color::from_rgb(bg.r * 0.72, bg.g * 0.72, bg.b * 0.72)
        };
        if is_light {
            p.text = LIGHT.text;
            p.muted = LIGHT.muted;
            p.dim = LIGHT.dim;
            p.border = LIGHT.border;
            p.border_strong = LIGHT.border_strong;
            p.scrollbar_thumb = LIGHT.scrollbar_thumb;
        } else {
            p.text = DARK.text;
            p.muted = DARK.muted;
            p.dim = DARK.dim;
            p.border = DARK.border;
            p.border_strong = DARK.border_strong;
            p.scrollbar_thumb = DARK.scrollbar_thumb;
        }
    }
    if let Some(surface) = parse_hex_color(surface_hex) {
        p.tray_bg = surface;
    }
    let is_light_bg = color_luminance(p.main_bg) > 0.42;
    p.accent_text = if is_light_bg {
        LIGHT.accent_text
    } else {
        DARK.accent_text
    };
    if let Some(acc) = parse_hex_color(accent_hex) {
        p.maroon = acc;
        p.maroon_highlight = Color::from_rgba(acc.r, acc.g, acc.b, if is_light_bg { 0.16 } else { 0.28 });
        p.maroon_hover = Color::from_rgba(acc.r, acc.g, acc.b, if is_light_bg { 0.09 } else { 0.16 });
        p.maroon_border = Color::from_rgba(acc.r, acc.g, acc.b, if is_light_bg { 0.55 } else { 0.72 });
        p.maroon_primary = Color::from_rgba(acc.r, acc.g, acc.b, if is_light_bg { 0.90 } else { 0.58 });
        p.maroon_primary_hover = Color::from_rgba(acc.r, acc.g, acc.b, if is_light_bg { 1.0 } else { 0.84 });
        p.accent_text = derive_icon_accent(acc, is_light_bg);
        p.primary_text = if color_luminance(acc) > 0.50 {
            Color::from_rgb(0.08, 0.09, 0.11)
        } else {
            Color::from_rgb(0.98, 0.98, 0.99)
        };
    }
    p
}

fn derive_icon_accent(acc: Color, is_light_bg: bool) -> Color {
    let (h, s, v) = rgb_to_hsv(acc);
    if is_light_bg {
        hsv_to_rgb(h, s.min(0.85), v.clamp(0.45, 0.76))
    } else {
        hsv_to_rgb(h, s.min(0.65), v.max(0.92))
    }
}

pub fn accent_slider(p: Palette) -> slider::Style {
    slider::Style {
        rail: slider::Rail {
            backgrounds: (Background::Color(p.maroon_border), Background::Color(p.console_dark_bg)),
            width: 5.0,
            border: Border {
                radius: Radius::from(999.0),
                width: 0.0,
                color: Color::TRANSPARENT,
            },
        },
        handle: slider::Handle {
            shape: slider::HandleShape::Circle { radius: 7.0 },
            background: Background::Color(p.text),
            border_width: 1.5,
            border_color: p.maroon_border,
        },
    }
}

pub fn panel(p: Palette, bg: Color, radius: f32) -> container::Style {
    container::Style {
        background: Some(Background::Color(bg)),
        border: Border {
            radius: Radius::from(radius),
            width: 1.0,
            color: p.border,
        },
        ..Default::default()
    }
}

pub fn console_card(p: Palette) -> container::Style {
    container::Style {
        background: Some(Background::Color(p.tray_bg)),
        border: Border {
            radius: Radius::from(10.0),
            width: 1.0,
            color: p.border_strong,
        },
        shadow: Shadow {
            color: p.shadow_color,
            offset: Vector::new(0.0, 2.0),
            blur_radius: 12.0,
        },
        ..Default::default()
    }
}

pub fn console_header(p: Palette, collapsed: bool) -> container::Style {
    let bottom = if collapsed { 9.0 } else { 0.0 };
    container::Style {
        background: Some(Background::Color(p.tray_bg)),
        border: Border {
            radius: Radius {
                top_left: 9.0,
                top_right: 9.0,
                bottom_right: bottom,
                bottom_left: bottom,
            },
            ..Default::default()
        },
        ..Default::default()
    }
}

pub fn console_log_box(p: Palette) -> container::Style {
    container::Style {
        background: Some(Background::Color(p.console_dark_bg)),
        border: Border {
            radius: Radius {
                top_left: 0.0,
                top_right: 0.0,
                bottom_right: 9.0,
                bottom_left: 9.0,
            },
            ..Default::default()
        },
        ..Default::default()
    }
}

pub fn pane_bg(bg: Color) -> container::Style {
    container::Style {
        background: Some(Background::Color(bg)),
        ..Default::default()
    }
}

pub fn divider_rule(p: Palette) -> rule::Style {
    // Opaque blend over `main_bg` so every pane line reads the same shade regardless of background.
    let a = p.border.a;
    let color = Color::from_rgb(
        p.main_bg.r + (p.border.r - p.main_bg.r) * a,
        p.main_bg.g + (p.border.g - p.main_bg.g) * a,
        p.main_bg.b + (p.border.b - p.main_bg.b) * a,
    );
    rule::Style {
        color,
        radius: Radius::from(0.0),
        fill_mode: rule::FillMode::Full,
        snap: true,
    }
}

fn nav_button_with_base(
    p: Palette,
    base: Color,
    active: bool,
    hovered: bool,
) -> button::Style {
    button::Style {
        background: Some(Background::Color(if active {
            p.maroon_highlight
        } else if hovered {
            p.maroon_hover
        } else {
            base
        })),
        border: Border {
            radius: Radius::from(6.0),
            ..Default::default()
        },
        text_color: p.text,
        ..Default::default()
    }
}

pub const SELECTION_COLOR: Color = Color::from_rgb(
    0x30 as f32 / 255.0,
    0x4E as f32 / 255.0,
    0x75 as f32 / 255.0,
);

pub fn bold_font() -> iced::Font {
    iced::Font {
        weight: iced::font::Weight::Bold,
        ..iced::Font::DEFAULT
    }
}

pub fn neutral_hover(p: Palette) -> Color {
    // Translucent overlay so hover/active pills adapt naturally to any custom background or surface color.
    if color_luminance(p.main_bg) > 0.42 {
        Color::from_rgba(0.0, 0.0, 0.0, 0.07)
    } else {
        Color::from_rgba(1.0, 1.0, 1.0, 0.08)
    }
}

pub fn subtle_control_bg(p: Palette) -> Color {
    if color_luminance(p.main_bg) > 0.42 {
        Color::from_rgb(
            (p.main_bg.r - 0.025).max(0.0),
            (p.main_bg.g - 0.025).max(0.0),
            (p.main_bg.b - 0.025).max(0.0),
        )
    } else {
        Color::from_rgb(
            (p.main_bg.r + 0.028).min(1.0),
            (p.main_bg.g + 0.028).min(1.0),
            (p.main_bg.b + 0.028).min(1.0),
        )
    }
}

pub fn chrome_bg(p: Palette) -> Color {
    // Blend 45% toward tray_bg so the titlebar stays subtler than cards/console while still tinting with custom themes.
    let t = 0.45;
    Color::from_rgb(
        p.main_bg.r + (p.tray_bg.r - p.main_bg.r) * t,
        p.main_bg.g + (p.tray_bg.g - p.main_bg.g) * t,
        p.main_bg.b + (p.tray_bg.b - p.main_bg.b) * t,
    )
}

pub fn sidebar_bg(p: Palette) -> Color {
    // Subtle 20% tint from tray_bg, then dimmed so the rail stays clearly distinct from main_bg and chrome_bg.
    let t = 0.20;
    let mix = |a: f32, b: f32| a + (b - a) * t;
    let (r, g, b) = (
        mix(p.main_bg.r, p.tray_bg.r),
        mix(p.main_bg.g, p.tray_bg.g),
        mix(p.main_bg.b, p.tray_bg.b),
    );
    if color_luminance(p.main_bg) > 0.42 {
        Color::from_rgb((r - 0.05).max(0.0), (g - 0.05).max(0.0), (b - 0.05).max(0.0))
    } else {
        Color::from_rgb(r * 0.56, g * 0.56, b * 0.56)
    }
}

pub fn segment_button(p: Palette, active: bool, hovered: bool) -> button::Style {
    let bg = if active || hovered {
        Some(Background::Color(neutral_hover(p)))
    } else {
        None
    };
    button::Style {
        background: bg,
        border: Border {
            radius: Radius::from(5.0),
            ..Default::default()
        },
        text_color: if active || hovered { p.text } else { p.muted },
        ..Default::default()
    }
}

pub fn nav_button(p: Palette, active: bool, hovered: bool) -> button::Style {
    nav_button_with_base(p, Color::TRANSPARENT, active, hovered)
}

pub fn tray_nav_button(p: Palette, active: bool, hovered: bool) -> button::Style {
    button::Style {
        background: Some(Background::Color(if active {
            neutral_hover(p)
        } else if hovered {
            neutral_hover(p)
        } else {
            p.tray_bg
        })),
        border: Border {
            radius: Radius::from(6.0),
            ..Default::default()
        },
        text_color: p.text,
        ..Default::default()
    }
}

pub fn flat_link_button(p: Palette, hovered: bool) -> button::Style {
    button::Style {
        background: Some(Background::Color(Color::TRANSPARENT)),
        border: Border::default(),
        text_color: if hovered { p.text } else { p.muted },
        ..Default::default()
    }
}

pub fn soft_button(p: Palette, hovered: bool) -> button::Style {
    button::Style {
        background: Some(Background::Color(if hovered {
            neutral_hover(p)
        } else {
            Color::TRANSPARENT
        })),
        border: Border {
            radius: Radius::from(6.0),
            ..Default::default()
        },
        text_color: if hovered { p.text } else { p.muted },
        ..Default::default()
    }
}

pub fn primary_button(p: Palette, hovered: bool) -> button::Style {
    button::Style {
        background: Some(Background::Color(if hovered {
            p.maroon_primary_hover
        } else {
            p.maroon_primary
        })),
        border: Border {
            radius: Radius::from(6.0),
            ..Default::default()
        },
        text_color: p.primary_text,
        ..Default::default()
    }
}

fn grid_card_bg(p: Palette, selected: bool, hovered: bool) -> Background {
    Background::Color(if selected || hovered {
        neutral_hover(p)
    } else {
        Color::TRANSPARENT
    })
}

pub fn grid_card_container(p: Palette, selected: bool, hovered: bool) -> container::Style {
    container::Style {
        background: Some(grid_card_bg(p, selected, hovered)),
        border: Border {
            radius: Radius::from(8.0),
            ..Default::default()
        },
        ..Default::default()
    }
}

pub fn grid_card_button(p: Palette, selected: bool, hovered: bool) -> button::Style {
    button::Style {
        background: Some(grid_card_bg(p, selected, hovered)),
        border: Border {
            radius: Radius::from(8.0),
            ..Default::default()
        },
        text_color: p.text,
        ..Default::default()
    }
}

pub fn context_menu_card(p: Palette) -> container::Style {
    container::Style {
        background: Some(Background::Color(p.tray_bg)),
        border: Border {
            radius: Radius::from(8.0),
            width: 1.0,
            color: p.border_strong,
        },
        shadow: Shadow {
            color: p.shadow_color,
            offset: Vector::new(0.0, 4.0),
            blur_radius: 16.0,
        },
        ..Default::default()
    }
}

pub fn tooltip_box(p: Palette) -> container::Style {
    container::Style {
        background: Some(Background::Color(p.tray_bg)),
        border: Border {
            radius: Radius::from(6.0),
            width: 1.0,
            color: p.border_strong,
        },
        shadow: Shadow {
            color: p.shadow_color,
            offset: Vector::new(0.0, 2.0),
            blur_radius: 8.0,
        },
        ..Default::default()
    }
}

pub fn floating_toolbar_pill(p: Palette) -> container::Style {
    // Match `background.a` to half of `shadow.color.a`: `iced_wgpu`'s `solid.wgsl` evaluates
    // `smoothstep(-blur, blur, 0) == 0.5` at the rect edge, so matching eliminates the hard seam.
    let _ = p;
    container::Style {
        background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.75))),
        border: Border {
            radius: Radius::from(999.0),
            width: 0.0,
            color: Color::TRANSPARENT,
        },
        shadow: Shadow {
            color: Color::BLACK,
            offset: Vector::ZERO,
            blur_radius: 18.0,
        },
        ..Default::default()
    }
}

pub fn search_box(p: Palette) -> container::Style {
    container::Style {
        background: Some(Background::Color(subtle_control_bg(p))),
        border: Border {
            radius: Radius::from(7.0),
            width: 1.0,
            color: p.border_strong,
        },
        ..Default::default()
    }
}

pub fn transparent_input(p: Palette, _status: text_input::Status) -> text_input::Style {
    text_input::Style {
        background: Background::Color(Color::TRANSPARENT),
        border: Border::default(),
        icon: p.muted,
        placeholder: p.dim,
        value: p.text,
        selection: SELECTION_COLOR,
    }
}

pub fn console_prompt_input(p: Palette, status: text_input::Status) -> text_input::Style {
    let focused = matches!(status, text_input::Status::Focused { .. });
    text_input::Style {
        background: Background::Color(Color::TRANSPARENT),
        border: Border::default(),
        icon: p.muted,
        placeholder: if focused { p.dim } else { Color::TRANSPARENT },
        value: p.text,
        selection: SELECTION_COLOR,
    }
}

pub fn dim_selectable_text_input(p: Palette, _status: text_input::Status) -> text_input::Style {
    text_input::Style {
        background: Background::Color(Color::TRANSPARENT),
        border: Border::default(),
        icon: p.muted,
        placeholder: p.dim,
        value: p.dim,
        selection: SELECTION_COLOR,
    }
}

pub fn insert_plus_button(p: Palette, hovered: bool) -> button::Style {
    button::Style {
        background: Some(Background::Color(if hovered {
            neutral_hover(p)
        } else {
            p.tray_bg
        })),
        border: Border {
            radius: Radius::from(5.0),
            width: 1.0,
            color: p.border_strong,
        },
        text_color: p.text,
        ..Default::default()
    }
}

pub fn modal_backdrop(p: Palette) -> container::Style {
    container::Style {
        background: Some(Background::Color(p.modal_backdrop)),
        ..Default::default()
    }
}

pub fn missing_file_banner(p: Palette) -> container::Style {
    container::Style {
        background: Some(Background::Color(Color { a: 0.08, ..p.red_text })),
        border: Border {
            radius: Radius::from(8.0),
            width: 1.0,
            color: Color { a: 0.45, ..p.red_text },
        },
        ..Default::default()
    }
}

pub fn modal_card(p: Palette) -> container::Style {
    container::Style {
        background: Some(Background::Color(p.tray_bg)),
        border: Border {
            radius: Radius::from(10.0),
            width: 1.0,
            color: p.border_strong,
        },
        shadow: Shadow {
            color: p.shadow_color,
            offset: Vector::new(0.0, 8.0),
            blur_radius: 28.0,
        },
        ..Default::default()
    }
}

pub fn search_input(p: Palette, status: text_input::Status) -> text_input::Style {
    let focused = matches!(status, text_input::Status::Focused { .. });
    text_input::Style {
        background: Background::Color(subtle_control_bg(p)),
        border: Border {
            radius: Radius::from(6.0),
            width: 1.0,
            color: if focused { p.border_strong } else { p.border },
        },
        icon: p.muted,
        placeholder: p.dim,
        value: p.text,
        selection: SELECTION_COLOR,
    }
}

pub fn link_text_button(p: Palette, hovered: bool) -> button::Style {
    button::Style {
        background: None,
        text_color: if hovered { p.text } else { p.muted },
        border: Border::default(),
        ..Default::default()
    }
}

pub fn dropdown_style(p: Palette, status: pick_list::Status) -> pick_list::Style {
    let active = matches!(
        status,
        pick_list::Status::Hovered | pick_list::Status::Opened { .. }
    );
    pick_list::Style {
        text_color: p.text,
        placeholder_color: p.dim,
        handle_color: p.muted,
        background: Background::Color(p.tray_bg),
        border: Border {
            radius: Radius::from(6.0),
            width: 1.0,
            color: if active { p.border_strong } else { p.border },
        },
    }
}

pub fn dropdown_menu_style(p: Palette) -> menu::Style {
    menu::Style {
        background: Background::Color(p.tray_bg),
        border: Border {
            radius: Radius::from(6.0),
            width: 1.0,
            color: p.border_strong,
        },
        text_color: p.text,
        selected_text_color: p.text,
        selected_background: Background::Color(neutral_hover(p)),
        shadow: Shadow {
            color: p.shadow_color,
            offset: Vector::new(0.0, 4.0),
            blur_radius: 14.0,
        },
    }
}

pub fn clean_scrollbar(
    p: Palette,
    theme: &iced::Theme,
    status: scrollable::Status,
) -> scrollable::Style {
    let mut base = scrollable::default(theme, status);
    let active = matches!(
        status,
        scrollable::Status::Hovered { .. } | scrollable::Status::Dragged { .. }
    );
    let thumb = if active {
        let a = (p.scrollbar_thumb.a + 0.14).min(1.0);
        Color::from_rgba(p.scrollbar_thumb.r, p.scrollbar_thumb.g, p.scrollbar_thumb.b, a)
    } else {
        p.scrollbar_thumb
    };
    let rail = scrollable::Rail {
        background: Some(Background::Color(Color::TRANSPARENT)),
        border: Border::default(),
        scroller: scrollable::Scroller {
            background: Background::Color(thumb),
            border: Border {
                radius: Radius::from(4.0),
                ..Default::default()
            },
        },
    };
    base.container = container::Style::default();
    base.vertical_rail = rail;
    base.horizontal_rail = rail;
    base.gap = Some(Background::Color(Color::TRANSPARENT));
    base
}

pub fn transparent_code_editor(p: Palette) -> text_editor::Style {
    text_editor::Style {
        background: Background::Color(Color::TRANSPARENT),
        border: Border::default(),
        placeholder: p.dim,
        value: p.text,
        selection: SELECTION_COLOR,
    }
}

pub fn console_snap_target(p: Palette) -> container::Style {
    container::Style {
        background: Some(Background::Color(Color::from_rgba(
            p.maroon.r,
            p.maroon.g,
            p.maroon.b,
            0.22,
        ))),
        border: Border {
            radius: Radius::from(10.0),
            width: 2.0,
            color: p.maroon_border,
        },
        ..Default::default()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogKind {
    Info,
    Highlight,
    Success,
    Error,
}

/// Maps explicit console log levels to palette colors without scanning song titles.
pub fn log_color(p: Palette, kind: LogKind) -> Color {
    match kind {
        LogKind::Error => p.red_text,
        LogKind::Success => p.green_text,
        LogKind::Highlight => p.text,
        LogKind::Info => p.muted,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_and_builds_custom_palette() {
        assert!(parse_hex_color("#161719").is_some());
        assert!(parse_hex_color("800000").is_some());
        assert!(parse_hex_color("#12").is_none());

        let p = theme_palette(false, "#101214", "#222428", "#0055AA");
        assert!((p.main_bg.b - 20.0 / 255.0).abs() < 0.01);
        assert!((p.tray_bg.g - 36.0 / 255.0).abs() < 0.01);
        assert!((p.maroon.b - 170.0 / 255.0).abs() < 0.01);
        assert!(p.accent_text.b > 0.85 && p.accent_text.r < p.accent_text.b);
        assert!(color_luminance(sidebar_bg(p)) < color_luminance(p.main_bg));
        assert!(color_luminance(sidebar_bg(p)) < color_luminance(chrome_bg(p)));
        let lp = theme_palette(true, "", "", "");
        assert!(color_luminance(sidebar_bg(lp)) < color_luminance(lp.main_bg));
        assert!(color_luminance(sidebar_bg(lp)) < color_luminance(chrome_bg(lp)));

        let c = hsv_to_rgb(210.0, 0.75, 0.8);
        let (h, s, v) = rgb_to_hsv(c);
        assert!((h - 210.0).abs() < 0.5);
        assert!((s - 0.75).abs() < 0.01);
        assert!((v - 0.8).abs() < 0.01);
        assert_eq!(format_hex_color(Color::from_rgb8(0x80, 0x00, 0x00)), "#800000");
    }
}
