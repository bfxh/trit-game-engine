//! 主题 token：serde 读 theme.toml，转成 Color32，应用到 egui Style。

use egui::{Color32, Context, CornerRadius, FontFamily, FontId, Stroke, TextStyle};
use serde::Deserialize;

const THEME_TOML: &str = include_str!("../theme.toml");

#[derive(Clone, Debug, Deserialize)]
struct ThemeFile {
    color: ColorFile,
    radius: RadiusFile,
    glass: GlassFile,
    motion: MotionFile,
}

#[derive(Clone, Debug, Deserialize)]
struct ColorFile {
    bg_canvas_top: String,
    bg_canvas_bottom: String,
    bg_panel_top: String,
    bg_panel_bottom: String,
    bg_raised: String,
    bg_hover: String,
    line: String,
    line_strong: String,
    text_1: String,
    text_2: String,
    text_3: String,
    accent: String,
    accent_pressed: String,
    ok: String,
    warn: String,
    err: String,
    running: String,
    paused: String,
}

#[derive(Clone, Debug, Deserialize)]
struct RadiusFile {
    control: u8,
    card: u8,
    glass: u8,
}

#[derive(Clone, Debug, Deserialize)]
struct GlassFile {
    blur_px: f32,
    saturate: f32,
    tint: String,
    rim_top: String,
    refract_px: f32,
    refract_band_px: f32,
}

#[derive(Clone, Debug, Deserialize)]
struct MotionFile {
    fast_ms: u32,
    normal_ms: u32,
    spring_stiffness: f32,
    spring_damping: f32,
}

#[derive(Clone, Debug)]
pub struct Colors {
    pub bg_canvas_top: Color32,
    pub bg_canvas_bottom: Color32,
    pub bg_panel_top: Color32,
    pub bg_panel_bottom: Color32,
    pub bg_raised: Color32,
    pub bg_hover: Color32,
    pub line: Color32,
    pub line_strong: Color32,
    pub text_1: Color32,
    pub text_2: Color32,
    pub text_3: Color32,
    pub accent: Color32,
    pub accent_pressed: Color32,
    pub ok: Color32,
    pub warn: Color32,
    pub err: Color32,
    pub running: Color32,
    pub paused: Color32,
}

impl Colors {
    /// 给任意颜色加 alpha（0..=255）。
    pub fn alpha(c: Color32, a: u8) -> Color32 {
        Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Radius {
    pub control: u8,
    pub card: u8,
    pub glass: u8,
}

#[derive(Clone, Debug)]
pub struct GlassStyle {
    pub blur_px: f32,
    pub saturate: f32,
    pub tint: Color32,
    pub rim_top: Color32,
    pub refract_px: f32,
    pub refract_band_px: f32,
}

#[derive(Clone, Debug)]
pub struct Motion {
    pub fast_ms: u32,
    pub normal_ms: u32,
    pub spring_stiffness: f32,
    pub spring_damping: f32,
}

/// 界面主题变体：暖铜（默认）/ 高对比 / 色弱（Okabe-Ito 通道色）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Variant {
    Default,
    HighContrast,
    Colorblind,
}

impl Variant {
    pub const ALL: [Variant; 3] = [Variant::Default, Variant::HighContrast, Variant::Colorblind];

    pub fn label(self) -> &'static str {
        match self {
            Variant::Default => "暖铜",
            Variant::HighContrast => "高对比",
            Variant::Colorblind => "色弱",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Variant::Default => Variant::HighContrast,
            Variant::HighContrast => Variant::Colorblind,
            Variant::Colorblind => Variant::Default,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Theme {
    pub variant: Variant,
    pub colors: Colors,
    pub radius: Radius,
    pub glass: GlassStyle,
    pub motion: Motion,
}

impl Theme {
    pub fn load() -> Self {
        Self::load_variant(Variant::Default)
    }

    pub fn load_variant(variant: Variant) -> Self {
        let f: ThemeFile = toml::from_str(THEME_TOML).expect("theme.toml 解析失败");
        let c = |s: &str| parse_color(s);
        let mut t = Theme {
            variant,
            colors: Colors {
                bg_canvas_top: c(&f.color.bg_canvas_top),
                bg_canvas_bottom: c(&f.color.bg_canvas_bottom),
                bg_panel_top: c(&f.color.bg_panel_top),
                bg_panel_bottom: c(&f.color.bg_panel_bottom),
                bg_raised: c(&f.color.bg_raised),
                bg_hover: c(&f.color.bg_hover),
                line: c(&f.color.line),
                line_strong: c(&f.color.line_strong),
                text_1: c(&f.color.text_1),
                text_2: c(&f.color.text_2),
                text_3: c(&f.color.text_3),
                accent: c(&f.color.accent),
                accent_pressed: c(&f.color.accent_pressed),
                ok: c(&f.color.ok),
                warn: c(&f.color.warn),
                err: c(&f.color.err),
                running: c(&f.color.running),
                paused: c(&f.color.paused),
            },
            radius: Radius {
                control: f.radius.control,
                card: f.radius.card,
                glass: f.radius.glass,
            },
            glass: GlassStyle {
                blur_px: f.glass.blur_px,
                saturate: f.glass.saturate,
                tint: c(&f.glass.tint),
                rim_top: c(&f.glass.rim_top),
                refract_px: f.glass.refract_px,
                refract_band_px: f.glass.refract_band_px,
            },
            motion: Motion {
                fast_ms: f.motion.fast_ms,
                normal_ms: f.motion.normal_ms,
                spring_stiffness: f.motion.spring_stiffness,
                spring_damping: f.motion.spring_damping,
            },
        };
        if variant == Variant::HighContrast {
            t.apply_high_contrast();
        }
        t
    }

    /// 高对比：压暗底（暖黑）、提亮字和描边，强调色更亮（深色底上 AA 级对比）；同样不带蓝。
    fn apply_high_contrast(&mut self) {
        let c = &mut self.colors;
        c.bg_canvas_top = Color32::from_rgb(0x0b, 0x08, 0x06);
        c.bg_canvas_bottom = Color32::from_rgb(0x05, 0x04, 0x03);
        c.bg_panel_top = Color32::from_rgb(0x12, 0x0f, 0x0b);
        c.bg_panel_bottom = Color32::from_rgb(0x0b, 0x09, 0x07);
        c.bg_raised = Color32::from_rgb(0x28, 0x20, 0x18);
        c.bg_hover = Color32::from_rgb(0x3c, 0x30, 0x24);
        c.line = Color32::from_rgba_unmultiplied(255, 242, 224, 40);
        c.line_strong = Color32::from_rgba_unmultiplied(255, 242, 224, 86);
        c.text_1 = Color32::from_rgb(0xff, 0xff, 0xff);
        c.text_2 = Color32::from_rgb(0xe8, 0xdd, 0xcc);
        c.text_3 = Color32::from_rgb(0xb5, 0xa7, 0x93);
        c.accent = Color32::from_rgb(0xff, 0xb4, 0x5c);
        c.accent_pressed = Color32::from_rgb(0xe8, 0x8f, 0x33);
        c.ok = Color32::from_rgb(0x6c, 0xf2, 0x92);
        c.warn = Color32::from_rgb(0xff, 0xd4, 0x5c);
        c.err = Color32::from_rgb(0xff, 0x8c, 0x82);
    }

    /// 把主题套到 egui 的全局 Style 上。
    pub fn apply(&self, ctx: &Context) {
        let c = &self.colors;
        let mut style = (*ctx.style()).clone();

        let mut v = egui::Visuals::dark();
        v.override_text_color = Some(c.text_1);
        v.panel_fill = Color32::TRANSPARENT;
        v.window_fill = c.bg_panel_top;
        v.window_stroke = Stroke::new(1.0_f32, c.line_strong);
        v.window_shadow = egui::epaint::Shadow {
            offset: [0, 12],
            blur: 36,
            spread: 0,
            color: Color32::from_rgba_unmultiplied(0, 0, 0, 120),
        };
        v.popup_shadow = egui::epaint::Shadow {
            offset: [0, 8],
            blur: 24,
            spread: 0,
            color: Color32::from_rgba_unmultiplied(0, 0, 0, 110),
        };
        v.extreme_bg_color = Color32::from_rgb(0x14, 0x10, 0x0c);
        v.faint_bg_color = c.bg_raised;
        v.hyperlink_color = c.accent;
        v.selection.bg_fill = Colors::alpha(c.accent, 56);
        v.selection.stroke = Stroke::new(1.0_f32, c.accent);

        let cr = CornerRadius::same(self.radius.control);
        v.widgets.noninteractive.bg_fill = Color32::TRANSPARENT;
        v.widgets.noninteractive.weak_bg_fill = Color32::TRANSPARENT;
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, c.line);
        v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, c.text_2);
        v.widgets.noninteractive.corner_radius = cr;

        v.widgets.inactive.bg_fill = c.bg_raised;
        v.widgets.inactive.weak_bg_fill = c.bg_raised;
        v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, c.line);
        v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, c.text_1);
        v.widgets.inactive.corner_radius = cr;

        v.widgets.hovered.bg_fill = c.bg_hover;
        v.widgets.hovered.weak_bg_fill = c.bg_hover;
        v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, c.line_strong);
        v.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, c.text_1);
        v.widgets.hovered.corner_radius = cr;

        v.widgets.active.bg_fill = c.accent_pressed;
        v.widgets.active.weak_bg_fill = c.accent_pressed;
        v.widgets.active.bg_stroke = Stroke::new(1.0_f32, c.accent);
        v.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
        v.widgets.active.corner_radius = cr;

        v.widgets.open.bg_fill = c.bg_hover;
        v.widgets.open.weak_bg_fill = c.bg_hover;
        v.widgets.open.bg_stroke = Stroke::new(1.0_f32, c.line_strong);
        v.widgets.open.fg_stroke = Stroke::new(1.0_f32, c.text_1);
        v.widgets.open.corner_radius = CornerRadius::same(self.radius.card);

        style.visuals = v;

        // 字阶只留四级：11（次要 / 标注）· 12（正文 / 按钮）· 13（标题 / 强调）· 18（页面大标题）。
        // 画布里的微标注（刻度尺、缩略图格、HUD 图例）9–10px 是例外。
        style.text_styles.insert(
            TextStyle::Body,
            FontId::new(13.0, FontFamily::Proportional),
        );
        style
            .text_styles
            .insert(TextStyle::Button, FontId::new(12.0, FontFamily::Proportional));
        style
            .text_styles
            .insert(TextStyle::Small, FontId::new(11.0, FontFamily::Proportional));
        style.text_styles.insert(
            TextStyle::Heading,
            FontId::new(18.0, FontFamily::Proportional),
        );
        style.text_styles.insert(
            TextStyle::Monospace,
            FontId::new(12.0, FontFamily::Monospace),
        );

        // 悬停过渡 = 90ms（「减少动效」打开时归零）
        style.animation_time = if crate::motion::reduced(ctx) {
            0.0
        } else {
            crate::motion::HOVER_MS as f32 / 1000.0
        };
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(8.0, 4.0);
        style.spacing.interact_size = egui::vec2(36.0, 24.0);
        style.spacing.scroll = egui::style::ScrollStyle::thin();

        // 编辑器是纯暗色界面：强制暗色偏好，并把同一份暗色样式写进 dark / light 两个槽位。
        // 只在当前主题槽写一次时，eframe 首帧跟随系统浅色会把样式切回默认浅色，导致输入框 / 下拉 / 按钮变白。
        ctx.set_theme(egui::ThemePreference::Dark);
        ctx.set_style_of(egui::Theme::Dark, style.clone());
        ctx.set_style_of(egui::Theme::Light, style);
    }
}

/// 解析 "#RRGGBB" 或 "rgba(r,g,b,a)"（a 为 0..1）。
pub fn parse_color(s: &str) -> Color32 {
    let s = s.trim();
    if let Some(hex) = s.strip_prefix('#') {
        let hex = hex.trim();
        if hex.len() >= 6 {
            let r = u8::from_str_radix(&hex[0..2], 16).unwrap_or(255);
            let g = u8::from_str_radix(&hex[2..4], 16).unwrap_or(255);
            let b = u8::from_str_radix(&hex[4..6], 16).unwrap_or(255);
            return Color32::from_rgb(r, g, b);
        }
    }
    if let Some(inner) = s
        .strip_prefix("rgba(")
        .or_else(|| s.strip_prefix("rgb("))
    {
        let inner = inner.trim_end_matches(')');
        let parts: Vec<&str> = inner.split(',').map(|p| p.trim()).collect();
        let r = parts.first().and_then(|p| p.parse().ok()).unwrap_or(255);
        let g = parts.get(1).and_then(|p| p.parse().ok()).unwrap_or(255);
        let b = parts.get(2).and_then(|p| p.parse().ok()).unwrap_or(255);
        let a = parts
            .get(3)
            .and_then(|p| p.parse::<f32>().ok())
            .map(|a| (a.clamp(0.0, 1.0) * 255.0).round() as u8)
            .unwrap_or(255);
        return Color32::from_rgba_unmultiplied(r, g, b, a);
    }
    Color32::from_rgb(255, 0, 255) // 解析失败：洋红，一眼能看出来
}