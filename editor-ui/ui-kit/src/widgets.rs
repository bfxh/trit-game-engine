//! 通用小部件与绘制辅助。全部从 Theme 取色，不写死 hex。

use crate::theme::{Colors, Theme};
use egui::{
    pos2, vec2, Align, Button, Color32, CornerRadius, DragValue, Frame, Layout, Margin, Mesh,
    Painter, Rect, Response, RichText, ScrollArea, Sense, Shape, Stroke, TextEdit, TextStyle, Ui,
    UiBuilder,
};

/// 竖直渐变填充（Mesh 的两个三角形）。
pub fn vgradient(painter: &Painter, rect: Rect, top: Color32, bottom: Color32) {
    if rect.width() <= 1.0 || rect.height() <= 1.0 {
        return;
    }
    let mut mesh = Mesh::default();
    mesh.colored_vertex(rect.left_top(), top);
    mesh.colored_vertex(rect.right_top(), top);
    mesh.colored_vertex(rect.right_bottom(), bottom);
    mesh.colored_vertex(rect.left_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(Shape::mesh(mesh));
}

/// 径向渐变光晕：中心 color、边缘 alpha=0 的三角扇。
/// 比画同心圆平滑得多（同心圆会有明显的一圈圈硬边），用来画灯光、粒子外晕、舞台环境光。
pub fn radial_glow(painter: &Painter, center: egui::Pos2, radius: f32, color: Color32) {
    if radius <= 1.0 || color.a() == 0 {
        return;
    }
    let segs = 40u32;
    let mut mesh = Mesh::default();
    mesh.colored_vertex(center, color);
    for i in 0..=segs {
        let a = i as f32 / segs as f32 * std::f32::consts::TAU;
        mesh.colored_vertex(
            center + vec2(a.cos() * radius, a.sin() * radius),
            Colors::alpha(color, 0),
        );
    }
    for i in 1..=segs {
        mesh.add_triangle(0, i, i + 1);
    }
    painter.add(Shape::mesh(mesh));
}

/// 水平渐变（用于进度条、渐变条）。
pub fn hgradient(painter: &Painter, rect: Rect, left: Color32, right: Color32) {
    if rect.width() <= 1.0 || rect.height() <= 1.0 {
        return;
    }
    let mut mesh = Mesh::default();
    mesh.colored_vertex(rect.left_top(), left);
    mesh.colored_vertex(rect.right_top(), right);
    mesh.colored_vertex(rect.right_bottom(), right);
    mesh.colored_vertex(rect.left_bottom(), left);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(Shape::mesh(mesh));
}

/// 面板底：暖褐渐变（面板顶亮、底暗，差 2–4%）。
pub fn paint_panel_bg(ui: &Ui, theme: &Theme) {
    vgradient(
        ui.painter(),
        ui.max_rect(),
        theme.colors.bg_panel_top,
        theme.colors.bg_panel_bottom,
    );
}

/// 画布底。
pub fn paint_canvas_bg(ui: &Ui, theme: &Theme) {
    vgradient(
        ui.painter(),
        ui.max_rect(),
        theme.colors.bg_canvas_top,
        theme.colors.bg_canvas_bottom,
    );
}

/// 一条 1px 发丝线。
pub fn hairline(painter: &Painter, a: egui::Pos2, b: egui::Pos2, color: Color32) {
    painter.line_segment([a, b], Stroke::new(1.0_f32, color));
}

/// 小号分区标题（灰、11px、字距略松）。
pub fn section_title(ui: &mut Ui, theme: &Theme, text: &str) {
    ui.label(
        RichText::new(text)
            .size(11.0)
            .color(theme.colors.text_3)
            .strong(),
    );
}

/// 胶囊 chip。选中时：accent 淡底 + accent 字；未选中：raised 底 + 次级文字。
/// 选中状态切换走 140ms 过渡（颜色从选中态 lerp 到未选中态，不瞬变）。
pub fn chip(ui: &mut Ui, theme: &Theme, text: &str, selected: bool) -> Response {
    let t = crate::motion::anim_bool(
        ui.ctx(),
        ("chip", ui.unique_id().value(), text),
        selected,
        crate::motion::TOGGLE_MS,
    );
    let mix = crate::motion::mix;
    let fill = mix(theme.colors.bg_raised, Colors::alpha(theme.colors.accent, 40), t);
    let stroke = mix(theme.colors.line, theme.colors.accent, t);
    let fg = mix(theme.colors.text_2, theme.colors.accent, t);
    ui.add(
        Button::new(RichText::new(text).size(12.0).color(fg))
            .fill(fill)
            .stroke(Stroke::new(1.0_f32, stroke)),
    )
}

/// 危险操作 chip（删除 / 清空）：暗底 + 红字红边，和普通操作拉开距离。
pub fn danger_chip(ui: &mut Ui, theme: &Theme, text: &str) -> Response {
    ui.add(
        Button::new(RichText::new(text).size(12.0).color(theme.colors.err))
            .fill(Colors::alpha(theme.colors.err, 18))
            .stroke(Stroke::new(1.0_f32, Colors::alpha(theme.colors.err, 120))),
    )
}

/// 强调按钮（主操作：▶ 运行）。
pub fn accent_button(ui: &mut Ui, theme: &Theme, text: &str) -> Response {
    ui.add(
        Button::new(
            RichText::new(text)
                .size(12.0)
                .color(Color32::from_rgb(26, 15, 7))
                .strong(),
        )
        .fill(theme.colors.accent)
        .stroke(Stroke::new(1.0_f32, theme.colors.accent)),
    )
}

/// 搜索框。
pub fn search_edit(ui: &mut Ui, theme: &Theme, text: &mut String, hint: &str) -> Response {
    // 第 70 轮：有内容时右侧给一个「清」按钮，点一下立刻清空并收回焦点。
    let mut clear = false;
    let resp = ui
        .horizontal(|ui| {
            let mut w = ui.available_width();
            if !text.is_empty() {
                w = (w - 27.0).max(48.0);
            }
            let resp = ui.add_sized(
                [w, 22.0],
                TextEdit::singleline(text)
                    .hint_text(RichText::new(hint).color(theme.colors.text_3).size(12.0)),
            );
            if !text.is_empty() {
                let btn = ui.add(
                    Button::new(RichText::new("清").size(10.0).color(theme.colors.text_2))
                        .min_size(vec2(23.0, 22.0))
                        .fill(theme.colors.bg_raised)
                        .stroke(Stroke::new(1.0_f32, theme.colors.line)),
                );
                if btn.on_hover_text("清空搜索").clicked() {
                    clear = true;
                }
            }
            resp
        })
        .inner;
    if clear {
        text.clear();
        resp.request_focus();
    }
    resp
}

/// 固定宽度的属性名标签。
pub fn prop_label(ui: &mut Ui, theme: &Theme, text: &str, width: f32) {
    ui.add_sized(
        [width, 22.0],
        egui::Label::new(RichText::new(text).size(12.0).color(theme.colors.text_2))
            .selectable(false),
    );
}

/// 数值框的 ↑/↓ 步进：按 speed 的量级取 0.01 / 0.1 / 1。
fn step_of(speed: f32) -> f32 {
    let e = speed.max(1e-4).log10().round();
    10f32.powf(e).clamp(0.01, 10.0)
}

/// 数值拖拽框（scrub）。四种改法：
/// 拖拽（速度 = speed）· 单击直接输入 · **Shift + 拖 精调 ×0.1** · 悬停时 **↑/↓ 步进**。
pub fn drag_value(ui: &mut Ui, value: &mut f32, speed: f32, width: f32) -> Response {
    let fine = ui.input(|i| i.modifiers.shift);
    let mut tmp = *value;
    let sp = if fine { speed * 0.1 } else { speed };
    let mut resp = ui
        .add_sized(
            [width, 22.0],
            DragValue::new(&mut tmp)
                .speed(sp)
                .max_decimals(2)
                .fixed_decimals(2),
        )
        .on_hover_text("拖拽改值 · 单击直接输入 · Shift+拖 精调 ×0.1 · 悬停时 ↑/↓ 步进");
    // ↑/↓ 步进：只在悬停、且没在输入框里时生效（不抢键盘）
    if resp.hovered() && !ui.ctx().wants_keyboard_input() {
        let step = step_of(speed);
        let d = ui.input(|i| {
            i.key_pressed(egui::Key::ArrowUp) as i8 - i.key_pressed(egui::Key::ArrowDown) as i8
        }) as f32;
        if d != 0.0 {
            tmp = ((tmp + d * step) * 100.0).round() / 100.0;
            resp.mark_changed();
        }
    }
    if resp.changed() {
        *value = tmp;
    }
    resp
}

/// 一行「属性名 + 三个数值（X/Y/Z）」。轴色是行业标准，不算强调色。
pub fn vec3_row(ui: &mut Ui, theme: &Theme, label: &str, v: &mut [f32; 3]) {
    let axis_colors = [
        Color32::from_rgb(0xF8, 0x71, 0x71),
        Color32::from_rgb(0x4A, 0xDE, 0x80),
        Color32::from_rgb(0x6E, 0xA8, 0xFF),
    ];
    ui.horizontal(|ui| {
        prop_label(ui, theme, label, 54.0);
        for (i, axis) in ["X", "Y", "Z"].iter().enumerate() {
            ui.label(
                RichText::new(*axis)
                    .size(11.0)
                    .color(axis_colors[i])
                    .strong(),
            );
            drag_value(ui, &mut v[i], 0.05, 48.0);
        }
    });
}

/// 组件卡片：标题行（启用开关 + 标题 + 右侧 ⋯）+ 内容。
/// 对应检视器里的一个组件（Transform、发射器……）。
pub fn component_card<R>(
    ui: &mut Ui,
    theme: &Theme,
    title: &str,
    enabled: &mut bool,
    body: impl FnOnce(&mut Ui) -> R,
) -> R {
    let frame = Frame::new()
        .fill(theme.colors.bg_raised)
        .stroke(Stroke::new(1.0_f32, theme.colors.line))
        .corner_radius(CornerRadius::same(theme.radius.card))
        .inner_margin(Margin::same(10));
    let resp = frame.show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.checkbox(enabled, "");
            ui.label(
                RichText::new(title)
                    .size(12.0)
                    .color(if *enabled {
                        theme.colors.text_1
                    } else {
                        theme.colors.text_3
                    })
                    .strong(),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new("⋯").color(theme.colors.text_3).size(13.0));
            });
        });
        ui.add_space(4.0);
        ui.add_enabled_ui(*enabled, |ui| body(ui)).inner
    });
    ui.add_space(8.0);
    resp.inner
}

/// 可折叠参数区块（第 58 轮）：整行标题可点，▾ 展开 / ▸ 收起。
/// 和 `component_card` 的区别：不画没有实际作用的启用勾选框与 `⋯`，只保留真实的展开 / 收起。
/// 收起时只占一行标题；展开时才运行 `body`。
pub fn section_card(
    ui: &mut Ui,
    theme: &Theme,
    title: &str,
    tip: &str,
    open: &mut bool,
    body: impl FnOnce(&mut Ui),
) {
    section_card_summary(ui, theme, title, "", tip, open, body);
}

/// 带右侧当前值摘要的可折叠卡片（第 70 轮）：收起时也能看到「颜色 #FF8A00 / 位置 0,0,0 / 大小 1.0×」。
/// 展开箭头用手绘三角，避免字体缺字时变成「小方框」被误认成复选框。
pub fn section_card_summary(
    ui: &mut Ui,
    theme: &Theme,
    title: &str,
    summary: &str,
    tip: &str,
    open: &mut bool,
    body: impl FnOnce(&mut Ui),
) {
    let frame = Frame::new()
        .fill(theme.colors.bg_raised)
        .stroke(Stroke::new(
            1.0_f32,
            if *open { theme.colors.line_strong } else { theme.colors.line },
        ))
        .corner_radius(CornerRadius::same(theme.radius.card))
        .inner_margin(Margin::same(10));
    frame.show(ui, |ui| {
        let (rect, resp) = ui.allocate_exact_size(
            vec2(ui.available_width(), 18.0),
            Sense::click(),
        );
        let hovered = resp.hovered();
        let fg = if *open || hovered {
            theme.colors.text_1
        } else {
            theme.colors.text_2
        };
        let tri_col = if hovered { theme.colors.accent } else { theme.colors.text_3 };
        let p = ui.painter();
        let cx = rect.left() + 5.0;
        let cy = rect.center().y;
        let pts = if *open {
            vec![
                pos2(cx - 4.0, cy - 2.0),
                pos2(cx + 4.0, cy - 2.0),
                pos2(cx, cy + 2.8),
            ]
        } else {
            vec![
                pos2(cx - 2.0, cy - 4.0),
                pos2(cx + 2.8, cy),
                pos2(cx - 2.0, cy + 4.0),
            ]
        };
        p.add(Shape::convex_polygon(pts, tri_col, Stroke::NONE));
        p.text(
            pos2(rect.left() + 15.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            title,
            egui::FontId::proportional(12.0),
            fg,
        );
        if !summary.is_empty() {
            p.text(
                pos2(rect.right(), rect.center().y),
                egui::Align2::RIGHT_CENTER,
                summary,
                egui::FontId::proportional(10.5),
                theme.colors.text_3,
            );
        }
        if hovered {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let resp = if tip.is_empty() {
            resp
        } else {
            resp.on_hover_text(tip)
        };
        if resp.clicked() {
            *open = !*open;
        }
        if *open {
            ui.add_space(6.0);
            body(ui);
        }
    });
    ui.add_space(8.0);
}

/// 小键帽（快捷键提示）。
pub fn keycap(ui: &mut Ui, theme: &Theme, text: &str) {
    Frame::new()
        .fill(theme.colors.bg_raised)
        .stroke(Stroke::new(1.0_f32, theme.colors.line_strong))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(5, 1))
        .show(ui, |ui| {
            ui.label(
                RichText::new(text)
                    .size(11.0)
                    .color(theme.colors.text_2),
            );
        });
}

/// 整行可点的列表行：选中 = accent 8% 底 + 左侧 2px 指示条；悬停 = bg.hover。
/// `add` 里画这一行的内容。
pub fn row_frame(
    ui: &mut Ui,
    theme: &Theme,
    selected: bool,
    hovered: bool,
    height: f32,
) -> (Rect, Response) {
    let width = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    let is_hovered = resp.hovered() || hovered;
    if selected {
        ui.painter().rect_filled(
            rect.shrink2(vec2(6.0, 1.0)),
            CornerRadius::same(5),
            Colors::alpha(theme.colors.accent, 34),
        );
        let ind = Rect::from_min_size(
            pos2(rect.left() + 6.0, rect.top() + 5.0),
            vec2(2.0, (height - 10.0).max(2.0)),
        );
        ui.painter()
            .rect_filled(ind, CornerRadius::same(1), theme.colors.accent);
    } else if is_hovered {
        ui.painter().rect_filled(
            rect.shrink2(vec2(6.0, 1.0)),
            CornerRadius::same(5),
            theme.colors.bg_hover,
        );
    }
    (rect, resp)
}

/// 在已有的行 rect 里开一个子 Ui 用来放内容。
pub fn row_child<'a>(ui: &'a mut Ui, rect: Rect, pad_l: f32, pad_r: f32) -> Ui {
    let inner = Rect::from_min_max(
        pos2(rect.left() + pad_l, rect.top()),
        pos2(rect.right() - pad_r, rect.bottom()),
    );
    ui.new_child(
        UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::left_to_right(Align::Center)),
    )
}

/// 细滚动条（统一用 egui 自带滚动，让颜色跟主题走）。
pub fn scroll<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| add(ui))
        .inner
}

/// 空状态文案：一行主提示 + 一行次要说明，居中。
pub fn empty_hint(ui: &mut Ui, theme: &Theme, title: &str, sub: &str) {
    ui.vertical_centered(|ui| {
        ui.add_space(24.0);
        ui.label(RichText::new(title).size(13.0).color(theme.colors.text_2));
        ui.add_space(4.0);
        ui.label(RichText::new(sub).size(11.0).color(theme.colors.text_3));
    });
}

/// 空状态「三步走」：标题 + 带圈编号的短步骤（每步 ≤ 16 字）+ 一个操作 chip。
/// 返回 true 表示用户点了那个操作 chip。比一句灰字「没有内容」更能让新手知道下一步干嘛。
pub fn empty_steps(
    ui: &mut Ui,
    theme: &Theme,
    title: &str,
    steps: &[&str],
    action: &str,
) -> bool {
    let mut clicked = false;
    let w_inner = (ui.available_width() - 28.0).max(120.0);
    ui.add_space(16.0);
    ui.horizontal(|ui| {
        ui.add_space(14.0);
        ui.allocate_ui_with_layout(
            vec2(w_inner, 0.0),
            Layout::top_down(Align::Min),
            |ui| {
                ui.set_width(w_inner);
                ui.label(
                    RichText::new(title)
                        .size(13.0)
                        .strong()
                        .color(theme.colors.text_1),
                );
                ui.add_space(6.0);
                ui.spacing_mut().item_spacing.y = 3.0;
                for (i, s) in steps.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 7.0;
                        let (r, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                        ui.painter().circle_filled(
                            r.center(),
                            8.0,
                            Colors::alpha(theme.colors.accent, 34),
                        );
                        ui.painter().text(
                            r.center(),
                            egui::Align2::CENTER_CENTER,
                            format!("{}", i + 1),
                            egui::FontId::proportional(10.0),
                            theme.colors.accent,
                        );
                        ui.label(RichText::new(*s).size(12.0).color(theme.colors.text_2));
                    });
                }
                if !action.is_empty() {
                    ui.add_space(8.0);
                    if chip(ui, theme, action, false).clicked() {
                        clicked = true;
                    }
                }
            },
        );
    });
    ui.add_space(12.0);
    clicked
}

/// 让 `RichText` 快速带上次级颜色。
pub fn dim(theme: &Theme, text: impl Into<String>) -> RichText {
    RichText::new(text.into()).size(11.0).color(theme.colors.text_3)
}

/// 小号正文样式。
pub fn body_small(theme: &Theme, text: impl Into<String>) -> RichText {
    RichText::new(text.into()).size(12.0).color(theme.colors.text_2)
}

/// 让某个字色使用正文样式。
pub fn _unused(_: &TextStyle) {}
pub fn _unused2(_: &Painter) {}