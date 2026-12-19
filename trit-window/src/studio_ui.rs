//! Shared UI painting primitives for the TRIT editor chrome.
//!
//! `PaintCtx` wraps an `lssmj_ui::UiCanvas` plus an optional shaped-text font
//! and implements the small immediate-mode vocabulary (buttons, sliders,
//! clipped text, toggles) used by the 3D engine editor and the embedded image
//! asset editor. Colors are display-referred RGBA in `0..=1`.

#![allow(dead_code)]

use lssmj_glass::MotionPresetId;
use lssmj_ui::{FontFace, ShapedLine, UiAtlasPage, UiCanvas};

pub(crate) const TEXT: [f32; 4] = [0.97, 0.98, 1.0, 1.0];
pub(crate) const TEXT_DIM: [f32; 4] = [0.84, 0.88, 0.95, 1.0];
pub(crate) const ACCENT: [f32; 4] = [0.42, 0.80, 1.0, 1.0];
pub(crate) const ACCENT_FILL: [f32; 4] = [0.30, 0.68, 1.0, 0.34];
pub(crate) const SURFACE: [f32; 4] = [1.0, 1.0, 1.0, 0.085];
pub(crate) const SURFACE_HOVER: [f32; 4] = [1.0, 1.0, 1.0, 0.16];
pub(crate) const SURFACE_PRESSED: [f32; 4] = [1.0, 1.0, 1.0, 0.24];
pub(crate) const OUTLINE: [f32; 4] = [1.0, 1.0, 1.0, 0.27];
pub(crate) const TRACK: [f32; 4] = [0.0, 0.0, 0.0, 0.35];

// Flat engine-editor chrome colors (Unity/Godot-style docked panels).
pub(crate) const EDITOR_TOOLBAR: [f32; 4] = [0.060, 0.070, 0.088, 1.0];
pub(crate) const EDITOR_PANEL: [f32; 4] = [0.078, 0.089, 0.110, 1.0];
pub(crate) const EDITOR_HEADER: [f32; 4] = [0.110, 0.125, 0.152, 1.0];
pub(crate) const EDITOR_BORDER: [f32; 4] = [0.205, 0.230, 0.278, 1.0];
pub(crate) const EDITOR_VIEWPORT: [f32; 4] = [0.040, 0.046, 0.058, 1.0];
pub(crate) const EDITOR_ACCENT: [f32; 4] = [0.310, 0.620, 1.0, 1.0];
pub(crate) const EDITOR_ACCENT_FILL: [f32; 4] = [0.180, 0.380, 0.660, 0.72];
pub(crate) const EDITOR_TEXT: [f32; 4] = [0.95, 0.96, 0.99, 1.0];
pub(crate) const EDITOR_DIM: [f32; 4] = [0.72, 0.77, 0.86, 1.0];

/// Engine-editor dock layout: top toolbar, left Hierarchy + Project split,
/// center Scene viewport, right Inspector and a bottom Console panel.
#[derive(Clone, Copy, Debug)]
pub(crate) struct EditorShellLayout {
    /// Top toolbar rectangle.
    pub top_bar: [f32; 4],
    /// Shared UI scale derived from window height.
    pub scale: f32,
    /// Left column rectangle (hierarchy + project).
    pub left: [f32; 4],
    /// Top-left Hierarchy panel.
    pub hierarchy: [f32; 4],
    /// Bottom-left Project panel.
    pub project: [f32; 4],
    /// Center Scene viewport panel.
    pub viewport: [f32; 4],
    /// Right Inspector panel.
    pub inspector: [f32; 4],
    /// Bottom Console panel.
    pub console: [f32; 4],
}

pub(crate) fn editor_shell_layout(width: f32, height: f32) -> EditorShellLayout {
    let s = (height / 600.0).clamp(0.75, 2.0);
    let gap = 4.0 * s;
    let toolbar_h = 36.0 * s;
    let console_h = (68.0 * s).min(height * 0.2);
    let top_bar = [0.0, 0.0, width, toolbar_h];
    let console = [0.0, height - console_h, width, console_h];
    let middle_y = toolbar_h + gap;
    let middle_h = (console[1] - gap - middle_y).max(80.0);
    let left_w = (212.0 * s).min((width * 0.46).max(140.0));
    let right_w = (288.0 * s).min((width * 0.5).max(180.0));
    let left = [gap, middle_y, left_w, middle_h];
    let inspector = [width - gap - right_w, middle_y, right_w, middle_h];
    let viewport_x = left[0] + left[2] + gap;
    let viewport_w = (inspector[0] - gap - viewport_x).max(80.0);
    let viewport = [viewport_x, middle_y, viewport_w, middle_h];
    let hierarchy_h = (middle_h * 0.42).max(70.0);
    let hierarchy = [left[0], left[1], left[2], hierarchy_h];
    let project_y = left[1] + hierarchy_h + gap;
    let project = [
        left[0],
        project_y,
        left[2],
        (left[1] + left[3] - project_y).max(60.0),
    ];
    EditorShellLayout {
        top_bar,
        scale: s,
        left,
        hierarchy,
        project,
        viewport,
        inspector,
        console,
    }
}

/// Draws a flat docked editor panel with a title strip and returns its inner
/// content rectangle.
pub(crate) fn draw_editor_panel(
    ctx: &mut PaintCtx<'_>,
    rect: [f32; 4],
    title: &str,
    s: f32,
) -> [f32; 4] {
    let [x, y, w, h] = rect;
    ctx.ui.rect(rect, EDITOR_PANEL);
    ctx.ui.outline(rect, EDITOR_BORDER);
    let header_h = 22.0 * s;
    ctx.ui.rect(
        [x + 1.0, y + 1.0, (w - 2.0).max(0.0), header_h],
        EDITOR_HEADER,
    );
    ctx.ui.rect([x, y + header_h, w, 1.0], EDITOR_BORDER);
    let title_px = 11.5 * s;
    ctx.draw_text_clipped(
        x + 8.0 * s,
        y + (header_h - title_px * 1.25) * 0.5,
        title_px,
        EDITOR_TEXT,
        title,
        [x, y, w, header_h],
    );
    let pad = 10.0 * s;
    [
        x + pad,
        y + header_h + 6.0 * s,
        (w - 2.0 * pad).max(1.0),
        (h - header_h - 6.0 * s - pad).max(1.0),
    ]
}

/// Draws the bottom Console panel with status lines.
pub(crate) fn paint_console_panel(
    ctx: &mut PaintCtx<'_>,
    rect: [f32; 4],
    s: f32,
    lines: &[String],
) {
    let [x, y, w, h] = rect;
    ctx.ui.rect(rect, EDITOR_PANEL);
    ctx.ui.rect([x, y, w, 1.0], EDITOR_BORDER);
    let title_px = 11.0 * s;
    ctx.ui.rect([x, y, w, 20.0 * s], EDITOR_HEADER);
    ctx.ui.rect([x, y + 20.0 * s, w, 1.0], EDITOR_BORDER);
    ctx.draw_text_clipped(
        x + 8.0 * s,
        y + (20.0 * s - title_px * 1.25) * 0.5,
        title_px,
        EDITOR_TEXT,
        if ctx.has_font {
            "控制台 Console"
        } else {
            "CONSOLE"
        },
        [x, y, w, 20.0 * s],
    );
    let clip = [x, y, w, h];
    ctx.ui.push_clip(clip);
    let mut cy = y + 24.0 * s;
    let px = 10.5 * s;
    for line in lines.iter().take(3) {
        if cy + px > y + h {
            break;
        }
        ctx.draw_text(x + 8.0 * s, cy, px, EDITOR_DIM, line);
        cy += px * 1.45;
    }
    ctx.ui.pop_clip();
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum ValueFormat {
    Px,
    SignedPx,
    Float2,
    Float3,
    Percent,
    SignedPercent,
    Degree,
    Mm,
}

impl ValueFormat {
    fn format(self, value: f32) -> String {
        match self {
            Self::Px => format!("{value:.0} px"),
            Self::SignedPx => format!("{value:+.0} px"),
            Self::Float2 => format!("{value:.2}"),
            Self::Float3 => format!("{value:.3}"),
            Self::Percent => format!("{:.0}%", value * 100.0),
            Self::SignedPercent => format!("{:+.0}%", value * 100.0),
            Self::Degree => format!("{value:+.0} deg"),
            Self::Mm => format!("{value:.0} mm"),
        }
    }
}

pub struct PaintCtx<'a> {
    pub ui: &'a mut UiCanvas,
    pub font: Option<&'a mut FontFace>,
    pub has_font: bool,
    pub pointer: [f32; 2],
    pub pressed: bool,
    pub down: bool,
    pub released: bool,
    pub wheel: f32,
    pub active: Option<u32>,
    pub claimed: bool,
    pub shaped: std::collections::HashMap<(String, u32), ShapedLine>,
}

impl PaintCtx<'_> {
    pub(crate) fn try_press(&mut self, id: u32, contains: bool) -> bool {
        if contains && self.pressed && !self.claimed && self.active.is_none() {
            self.active = Some(id);
            self.claimed = true;
            true
        } else {
            false
        }
    }

    /// Shapes `text` once per frame (per text/size pair) and keeps the canvas
    /// glyph atlas page in sync. Returns a copy of the shaped line.
    pub(crate) fn shaped(&mut self, text: &str, px: f32) -> Option<ShapedLine> {
        let px = px.max(5.0);
        let key = (text.to_owned(), px.to_bits());
        if let Some(line) = self.shaped.get(&key) {
            return Some(line.clone());
        }
        let face = self.font.as_deref_mut()?;
        let line = face.shape_line(text, px).ok()?;
        let atlas = face.glyph_atlas();
        let needs_sync = self.ui.atlas_page().is_none_or(|page| {
            page.version != atlas.version
                || page.width != atlas.width
                || page.height != atlas.height
        });
        if needs_sync {
            self.ui.set_glyph_atlas(UiAtlasPage {
                width: atlas.width,
                height: atlas.height,
                r8: atlas.pixels.to_vec(),
                version: atlas.version,
            });
        }
        self.shaped.insert(key, line.clone());
        Some(line)
    }

    /// Draws readable text with a subtle dark shadow underneath. The line is
    /// shaped once and both the shadow and foreground reuse its glyph quads.
    pub(crate) fn draw_text(
        &mut self,
        x: f32,
        y: f32,
        px: f32,
        color: [f32; 4],
        text: &str,
    ) -> f32 {
        if let Some(line) = self.shaped(text, px) {
            self.ui
                .draw_shaped_line(x + 1.0, y + 1.2, &line, [0.0, 0.0, 0.0, 0.55]);
            self.ui.draw_shaped_line(x, y, &line, color);
            return line.width;
        }
        let scale = (px.max(5.0) / 8.0).max(0.35);
        let ascii = fallback_ascii(text);
        self.ui
            .text(x + 1.0, y + 1.2, scale, [0.0, 0.0, 0.0, 0.55], &ascii);
        self.ui.text(x, y, scale, color, &ascii);
        self.ui.text_size(&ascii, scale)[0]
    }

    pub(crate) fn measure(&mut self, text: &str, px: f32) -> f32 {
        if let Some(line) = self.shaped(text, px) {
            return line.width;
        }
        let scale = (px.max(5.0) / 8.0).max(0.35);
        self.ui.text_size(&fallback_ascii(text), scale)[0]
    }

    pub(crate) fn draw_text_clipped(
        &mut self,
        x: f32,
        y: f32,
        px: f32,
        color: [f32; 4],
        text: &str,
        clip: [f32; 4],
    ) {
        self.ui.push_clip(clip);
        self.draw_text(x, y, px, color, text);
        self.ui.pop_clip();
    }

    pub(crate) fn button(
        &mut self,
        id: u32,
        rect: [f32; 4],
        label: &str,
        selected: bool,
        px: f32,
    ) -> bool {
        let hovered = rect_contains(rect, self.pointer);
        let clicked = self.try_press(id, hovered);
        let pressed = self.active == Some(id) && self.down;
        let fill = if selected {
            ACCENT_FILL
        } else if pressed {
            SURFACE_PRESSED
        } else if hovered {
            SURFACE_HOVER
        } else {
            SURFACE
        };
        if selected {
            // Soft outer glow ring so active controls read as lit glass.
            self.ui.rect(
                [rect[0] - 1.5, rect[1] - 1.5, rect[2] + 3.0, rect[3] + 3.0],
                [ACCENT[0], ACCENT[1], ACCENT[2], 0.13],
            );
        }
        self.ui.rect(rect, fill);
        // Top specular highlight inside each control.
        self.ui.rect(
            [rect[0] + 1.0, rect[1] + 1.0, (rect[2] - 2.0).max(1.0), 1.0],
            [1.0, 1.0, 1.0, if selected || hovered { 0.22 } else { 0.12 }],
        );
        self.ui
            .outline(rect, if selected { ACCENT } else { OUTLINE });
        let text_color = if selected || hovered { TEXT } else { TEXT_DIM };
        self.ui.push_clip(rect);
        let width = self.measure(label, px);
        let y = rect[1] + (rect[3] - px * 1.25) * 0.5;
        self.draw_text(rect[0] + (rect[2] - width) * 0.5, y, px, text_color, label);
        self.ui.pop_clip();
        clicked
    }

    /// Layer chip in advanced mode: selected highlight, dimmed when the layer
    /// is disabled.
    pub(crate) fn layer_button(
        &mut self,
        id: u32,
        rect: [f32; 4],
        label: &str,
        selected: bool,
        enabled: Option<bool>,
        px: f32,
    ) -> bool {
        let hovered = rect_contains(rect, self.pointer);
        let clicked = self.try_press(id, hovered);
        let pressed = self.active == Some(id) && self.down;
        let fill = if selected {
            ACCENT_FILL
        } else if pressed {
            SURFACE_PRESSED
        } else if hovered {
            SURFACE_HOVER
        } else {
            SURFACE
        };
        self.ui.rect(rect, fill);
        self.ui
            .outline(rect, if selected { ACCENT } else { OUTLINE });
        let is_on = enabled.unwrap_or(true);
        let text_color = if selected || hovered {
            TEXT
        } else if is_on {
            TEXT_DIM
        } else {
            [0.55, 0.58, 0.65, 1.0]
        };
        self.ui.push_clip(rect);
        let width = self.measure(label, px);
        let y = rect[1] + (rect[3] - px * 1.25) * 0.5;
        self.draw_text(rect[0] + (rect[2] - width) * 0.5, y, px, text_color, label);
        self.ui.pop_clip();
        clicked
    }

    pub(crate) fn toggle_chip(
        &mut self,
        id: u32,
        rect: [f32; 4],
        label: &str,
        value: &mut bool,
        px: f32,
    ) -> bool {
        let hovered = rect_contains(rect, self.pointer);
        let clicked = self.try_press(id, hovered);
        let mut changed = false;
        if clicked {
            *value = !*value;
            changed = true;
        }
        let pressed = self.active == Some(id) && self.down;
        let fill = if pressed {
            SURFACE_PRESSED
        } else if hovered {
            SURFACE_HOVER
        } else {
            SURFACE
        };
        self.ui.rect(rect, fill);
        self.ui.outline(rect, if *value { ACCENT } else { OUTLINE });
        let s = (rect[3] / 26.0).clamp(0.7, 2.0);
        let box_side = 11.0 * s;
        let box_rect = [
            rect[0] + 6.0 * s,
            rect[1] + (rect[3] - box_side) * 0.5,
            box_side,
            box_side,
        ];
        self.ui.rect(
            box_rect,
            if *value {
                ACCENT
            } else {
                [1.0, 1.0, 1.0, 0.08]
            },
        );
        self.ui
            .outline(box_rect, if *value { ACCENT } else { OUTLINE });
        let text_x = box_rect[0] + box_side + 6.0 * s;
        let text_y = rect[1] + (rect[3] - px * 1.25) * 0.5;
        self.ui.push_clip(rect);
        self.draw_text(
            text_x,
            text_y,
            px,
            if *value { TEXT } else { TEXT_DIM },
            label,
        );
        self.ui.pop_clip();
        changed
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn slider_row(
        &mut self,
        id: u32,
        rect: [f32; 4],
        label: &str,
        value: &mut f32,
        min: f32,
        max: f32,
        format: ValueFormat,
        s: f32,
    ) -> bool {
        let hovered = rect_contains(rect, self.pointer);
        let _ = self.try_press(id, hovered);
        let active_here = self.active == Some(id);
        let interacting = active_here && (self.down || self.pressed || self.released);
        let mut changed = false;
        if interacting {
            let frac = ((self.pointer[0] - rect[0]) / rect[2].max(1.0)).clamp(0.0, 1.0);
            let next = min + frac * (max - min);
            if (next - *value).abs() > 1.0e-4 {
                *value = next;
                changed = true;
            }
        }
        let fraction = ((*value - min) / (max - min).max(1.0e-6)).clamp(0.0, 1.0);
        let label_px = 13.0 * s;
        let value_px = 12.0 * s;
        let text = format.format(*value);
        let value_w = self.measure(&text, value_px);
        let top = rect[1] + 2.0 * s;
        let label_color = if hovered || active_here {
            TEXT
        } else {
            TEXT_DIM
        };
        self.draw_text(rect[0], top, label_px, label_color, label);
        let value_color = if active_here { ACCENT } else { TEXT };
        self.draw_text(
            rect[0] + rect[2] - value_w,
            top + 1.0 * s,
            value_px,
            value_color,
            &text,
        );
        let track_y = rect[1] + rect[3] - 8.0 * s;
        let track_h = 4.0 * s;
        self.ui.rect([rect[0], track_y, rect[2], track_h], TRACK);
        let fill_w = rect[2] * fraction;
        let fill_color = if hovered || active_here {
            ACCENT
        } else {
            [0.52, 0.74, 0.95, 0.9]
        };
        self.ui
            .rect([rect[0], track_y, fill_w, track_h], fill_color);
        let knob = 11.0 * s;
        let knob_x = (rect[0] + fill_w - knob * 0.5).clamp(rect[0], rect[0] + rect[2] - knob);
        let knob_color = if active_here {
            [1.0, 1.0, 1.0, 1.0]
        } else {
            [0.92, 0.95, 1.0, 0.96]
        };
        self.ui.rect(
            [knob_x, track_y + track_h * 0.5 - knob * 0.5, knob, knob],
            knob_color,
        );
        changed
    }
}

pub(crate) fn motion_label(preset: MotionPresetId, has_font: bool) -> &'static str {
    if has_font {
        match preset {
            MotionPresetId::Quick => "快速",
            MotionPresetId::Standard => "标准",
            MotionPresetId::Emphasized => "强调",
            MotionPresetId::Snappy => "利落",
            MotionPresetId::Gentle => "柔和",
            MotionPresetId::Bouncy => "弹跳",
        }
    } else {
        match preset {
            MotionPresetId::Quick => "QUICK",
            MotionPresetId::Standard => "STANDARD",
            MotionPresetId::Emphasized => "EMPH",
            MotionPresetId::Snappy => "SNAPPY",
            MotionPresetId::Gentle => "GENTLE",
            MotionPresetId::Bouncy => "BOUNCY",
        }
    }
}

fn fallback_ascii(text: &str) -> String {
    text.chars()
        .map(|ch| {
            if ch.is_ascii() {
                ch.to_ascii_uppercase()
            } else {
                '?'
            }
        })
        .collect()
}

pub(crate) fn rect_contains(rect: [f32; 4], pos: [f32; 2]) -> bool {
    rect[2] > 0.0
        && rect[3] > 0.0
        && pos[0] >= rect[0]
        && pos[0] < rect[0] + rect[2]
        && pos[1] >= rect[1]
        && pos[1] < rect[1] + rect[3]
}

/// Greedy character wrap for clipped inspector descriptions.
pub(crate) fn wrap_text(
    ctx: &mut PaintCtx<'_>,
    text: &str,
    px: f32,
    max_width: f32,
    max_lines: usize,
) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        if ch == '\n' {
            lines.push(std::mem::take(&mut current));
            if lines.len() >= max_lines {
                break;
            }
            continue;
        }
        let mut candidate = current.clone();
        candidate.push(ch);
        if ctx.measure(&candidate, px) > max_width && !current.is_empty() {
            lines.push(std::mem::take(&mut current));
            if lines.len() >= max_lines {
                break;
            }
            current.push(ch);
        } else {
            current = candidate;
        }
    }
    if lines.len() < max_lines && !current.is_empty() {
        lines.push(current);
    }
    lines
}
