//! 液态玻璃：样式层 + 真模糊入口。
//!
//! - 样式层（`glass_frame` / `glass_bar_frame` / `paint_glass_rim`）：烟熏 tint + 1px 描边 +
//!   顶部 1px 高光 + 宽软阴影，都是 egui 自己画的。
//! - 真·背景层（`backdrop.rs`，glow 回调）：把浮层背后的画面抓下来做高斯模糊、饱和度、
//!   边缘折射/色散，再原样合成回去。
//! - 两者合起来请用 [`glass_show`]：它先在 painter 里占个位，等内容排完版、拿到最终矩形后
//!   把「模糊回调」填在 Frame 背景之前——这样回调执行时帧缓冲里正好是玻璃底下的画面。

use crate::theme::{Colors, Theme};
use egui::{Color32, CornerRadius, Frame, InnerResponse, Margin, Painter, Rect, Stroke, Ui};

/// 浮层玻璃的 Frame：只用于白名单（命令面板、菜单、Toast、视口悬浮工具条）。
pub fn glass_frame(theme: &Theme) -> Frame {
    let c = &theme.colors;
    Frame::new()
        .fill(theme.glass.tint)
        .stroke(Stroke::new(1.0_f32, Colors::alpha(Color32::WHITE, 26)))
        .corner_radius(CornerRadius::same(theme.radius.glass))
        .inner_margin(Margin::same(14))
        .shadow(egui::epaint::Shadow {
            offset: [0, 12],
            blur: 36,
            spread: 0,
            color: Color32::from_rgba_unmultiplied(0, 0, 0, 120),
        })
        .outer_margin(Margin::ZERO)
        .stroke(Stroke::new(1.0_f32, Colors::alpha(c.text_1, 24)))
}

/// 小号玻璃浮条（视口内悬浮工具条用）：更矮的圆角、更轻的阴影。
pub fn glass_bar_frame(theme: &Theme) -> Frame {
    Frame::new()
        .fill(theme.glass.tint)
        .stroke(Stroke::new(1.0_f32, Colors::alpha(Color32::WHITE, 26)))
        .corner_radius(CornerRadius::same((theme.radius.glass as f32 * 0.72) as u8))
        .inner_margin(Margin::symmetric(10, 5))
        .shadow(egui::epaint::Shadow {
            offset: [0, 6],
            blur: 20,
            spread: 0,
            color: Color32::from_rgba_unmultiplied(0, 0, 0, 90),
        })
}

/// 在给定矩形上补一圈「顶部 1px 高光 + 整体 0.5px 内描边」（给手绘玻璃用）。
pub fn paint_glass_rim(painter: &Painter, rect: Rect, radius: u8, theme: &Theme) {
    painter.rect_stroke(
        rect,
        CornerRadius::same(radius),
        Stroke::new(1.0_f32, Colors::alpha(Color32::WHITE, 22)),
        egui::StrokeKind::Inside,
    );
    // 顶部高光：左右两端淡出，中间最亮。
    let steps = 24;
    let r = radius as f32;
    let x0 = rect.left() + r;
    let x1 = rect.right() - r;
    if x1 > x0 {
        for i in 0..steps {
            let t0 = i as f32 / steps as f32;
            let t1 = (i + 1) as f32 / steps as f32;
            let a = (1.0 - (t0 * 2.0 - 1.0).abs()).max(0.0);
            let col = Colors::alpha(theme.glass.rim_top, (a * 255.0 * 0.9) as u8);
            painter.line_segment(
                [
                    egui::pos2(x0 + (x1 - x0) * t0, rect.top() + 0.5),
                    egui::pos2(x0 + (x1 - x0) * t1, rect.top() + 0.5),
                ],
                Stroke::new(1.0_f32, col),
            );
        }
    }
}
/// 带真模糊底层的玻璃容器：`frame` 决定样式（实心 tint / 描边 / 阴影 / 圆角 / 内边距），
/// 背景模糊与折射由 `backdrop` 模块的 GL 回调按同一圆角和 token 画在它下面。
///
/// 白名单不变：命令面板、Toast、视口悬浮工具条、视口 chip 条这几处浮层用；
/// 常驻面板不要用（常驻面板永远是不透明暖褐渐变）。
pub fn glass_show<R>(
    ui: &mut Ui,
    theme: &Theme,
    frame: Frame,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> InnerResponse<R> {
    // 占位：必须排在 Frame 自己的背景形状之前
    let idx = ui.painter().add(egui::Shape::Noop);
    let mut prepared = frame.begin(ui);
    let ret = add_contents(&mut prepared.content_ui);
    let content_rect = prepared.content_ui.min_rect();
    let widget_rect = prepared.frame.widget_rect(content_rect);
    let radius = prepared.frame.corner_radius.nw as f32;
    let style = crate::backdrop::BackdropStyle::from_theme(theme, radius);
    if let Some(shape) = crate::backdrop::backdrop_shape(ui.ctx(), widget_rect, style) {
        ui.painter().set(idx, shape);
    }
    let response = prepared.end(ui);
    InnerResponse::new(ret, response)
}
