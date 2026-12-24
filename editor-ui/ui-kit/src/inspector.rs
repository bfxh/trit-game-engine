//! Blender 风格属性面板外壳（v0.78.0）：左侧竖排图标页签 + 底部「＋自定义页」+ 钉住 + 自绘图标。
//!
//! 参考 Blender 的 Properties 编辑器（右下角）：
//! - 左边一条深色竖栏放图标页签（物体 / 引擎约束 / 素材库 / 自定义…），当前页高亮左侧竖条；
//! - 顶部标题（对象名 + 副标题）与「钉住」按钮；
//! - 竖栏最底部是「＋」：新建一个自定义属性页（键 = 值），为后续接 Houdini / 地图生成等专业面板预留；
//! - 所有图标都用 Painter 矢量画，不依赖字体里有没有对应符号。

use crate::theme::{Colors, Theme};
use crate::widgets as w;
use egui::{
    pos2, vec2, Align, Color32, CornerRadius, Label, Layout, Painter, Rect, Response, RichText,
    ScrollArea, Sense, Stroke, TextEdit, Ui,
};
use serde::{Deserialize, Serialize};

/// 左侧图标竖栏宽度。
pub const RAIL_W: f32 = 34.0;

/// 自绘图标（不依赖字体符号）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Icon {
    /// 立方体：对象 / 物体属性
    Cube,
    /// 四角星：特效
    Spark,
    /// 盾牌：引擎约束
    Shield,
    /// 文件夹：素材库
    Folder,
    /// 滑杆：自定义参数 / 修改器
    Sliders,
    /// 地球：世界
    Globe,
    /// 叠层：图层
    Layers,
    /// 山形折线：地图生成
    Map,
    /// 加号页（自定义页用）
    Custom,
}

/// 一个内置页签。
#[derive(Clone, Copy)]
pub struct Tab {
    pub icon: Icon,
    pub label: &'static str,
}

/// 自定义页里的一条 键 = 值。
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct CustomProp {
    pub key: String,
    pub value: String,
}

/// 一个用户自定义属性页（位于图标竖栏底部，可多个）。
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct CustomTab {
    pub name: String,
    pub props: Vec<CustomProp>,
}

/// 三个工作区（场景 0 / 特效 1 / 动画 2）共用的右栏页签状态，随 ui.toml 落盘。
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct InspectorState {
    /// 每个工作区当前页：`0..tabs.len()` = 内置页；`>= tabs.len()` = 自定义页（下标 = 值 - tabs.len()）。
    pub tabs: [usize; 3],
    /// 钉住：切换对象 / 特效时不跳回第一页。
    pub pinned: bool,
    /// 底部「＋」新建的自定义页（跨工作区共用）。
    pub custom_tabs: Vec<CustomTab>,
    /// 上一次选中的对象 / 特效下标（只用于钉住判断，不落盘）。
    #[serde(skip)]
    pub last_sel: [usize; 3],
}

impl Default for InspectorState {
    fn default() -> Self {
        Self {
            tabs: [0, 0, 0],
            pinned: false,
            custom_tabs: Vec::new(),
            last_sel: [usize::MAX, usize::MAX, usize::MAX],
        }
    }
}

/// 当前页解析结果。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Builtin(usize),
    Custom(usize),
}

pub fn resolve_page(page: usize, tabs_len: usize, custom_len: usize) -> Page {
    if page < tabs_len {
        Page::Builtin(page)
    } else {
        Page::Custom((page - tabs_len).min(custom_len.saturating_sub(1)))
    }
}

/// 钉住联动：切换选中对象 / 特效时，没钉住就跳回第一页；返回是否发生了跳页。
pub fn follow_selection(state: &mut InspectorState, ws: usize, sel: usize) -> bool {
    if state.last_sel[ws] != sel {
        let first = state.last_sel[ws] == usize::MAX;
        state.last_sel[ws] = sel;
        // 第一次看到选中（启动恢复）只记录，不跳页，保住上次落盘的页签
        if !first && !state.pinned && state.tabs[ws] != 0 {
            state.tabs[ws] = 0;
            return true;
        }
    }
    false
}

/// 右栏内容区（去掉左侧图标竖栏后的矩形）。
pub fn content_rect(full: Rect) -> Rect {
    Rect::from_min_max(pos2(full.left() + RAIL_W, full.top()), full.max)
}

/// 画左侧图标竖栏 + 底部「＋」。返回当前页号（内置页下标或 `tabs.len() + 自定义下标`）。
pub fn rail(
    ui: &mut Ui,
    theme: &Theme,
    state: &mut InspectorState,
    ws: usize,
    tabs: &[Tab],
    rect: Rect,
) -> usize {
    let p = ui.painter_at(rect);
    p.rect_filled(rect, CornerRadius::ZERO, theme.colors.bg_panel_bottom);
    p.vline(
        rect.right() - 0.5,
        rect.y_range(),
        Stroke::new(1.0_f32, theme.colors.line),
    );

    let total = tabs.len() + state.custom_tabs.len();
    let active = state.tabs[ws].min(total.saturating_sub(1));
    let mut y = rect.top() + 8.0;
    let bw = RAIL_W - 8.0;
    let mut clicked_page: Option<usize> = None;

    for (i, t) in tabs.iter().enumerate() {
        let br = Rect::from_min_size(pos2(rect.left() + 4.0, y), vec2(bw, 26.0));
        let resp = ui.interact(
            br,
            ui.id().with(("insp_rail_tab", ws, i)),
            Sense::click(),
        );
        let is_active = active == i;
        paint_tab_bg(&p, theme, br, is_active, resp.hovered());
        draw_icon(&p, br, t.icon, if is_active { theme.colors.accent } else { theme.colors.text_2 });
        let resp = resp.on_hover_text(t.label);
        if resp.clicked() {
            clicked_page = Some(i);
        }
        y += 30.0;
    }

    let mut delete_custom: Option<usize> = None;
    for (ci, ct) in state.custom_tabs.iter().enumerate() {
        let idx = tabs.len() + ci;
        let br = Rect::from_min_size(pos2(rect.left() + 4.0, y), vec2(bw, 26.0));
        let resp = ui.interact(
            br,
            ui.id().with(("insp_rail_custom", ws, ci)),
            Sense::click(),
        );
        let is_active = active == idx;
        paint_tab_bg(&p, theme, br, is_active, resp.hovered());
        draw_icon(
            &p,
            br,
            Icon::Custom,
            if is_active { theme.colors.accent } else { theme.colors.text_2 },
        );
        let resp = resp.on_hover_text(format!("自定义页 · {}（右键删除）", ct.name));
        if resp.clicked() {
            clicked_page = Some(idx);
        }
        if resp.secondary_clicked() {
            delete_custom = Some(ci);
        }
        y += 30.0;
        if y > rect.bottom() - 44.0 {
            break;
        }
    }
    if let Some(ci) = delete_custom {
        state.custom_tabs.remove(ci);
        if state.tabs[ws] >= tabs.len() + state.custom_tabs.len() {
            state.tabs[ws] = 0;
        }
    }

    // 底部「＋」：新建自定义页（Blender 下面那排可扩展页签）
    let plus = Rect::from_min_size(
        pos2(rect.left() + 4.0, rect.bottom() - 32.0),
        vec2(bw, 24.0),
    );
    let resp = ui.interact(plus, ui.id().with(("insp_rail_plus", ws)), Sense::click());
    if resp.hovered() {
        p.rect_filled(plus, CornerRadius::same(5), theme.colors.bg_hover);
    }
    let pc = if resp.hovered() { theme.colors.accent } else { theme.colors.text_2 };
    let cx = plus.center().x;
    let cy = plus.center().y;
    p.line_segment([pos2(cx - 5.0, cy), pos2(cx + 5.0, cy)], Stroke::new(1.6_f32, pc));
    p.line_segment([pos2(cx, cy - 5.0), pos2(cx, cy + 5.0)], Stroke::new(1.6_f32, pc));
    if resp.on_hover_text("＋ 新建自定义页（键 = 值，底部可扩展）").clicked() {
        let n = state.custom_tabs.len() + 1;
        state.custom_tabs.push(CustomTab {
            name: format!("自定义 {n}"),
            props: Vec::new(),
        });
        state.tabs[ws] = tabs.len() + state.custom_tabs.len() - 1;
        clicked_page = Some(state.tabs[ws]);
    }

    if let Some(pg) = clicked_page {
        state.tabs[ws] = pg;
    }
    let max_idx = tabs.len() + state.custom_tabs.len();
    if state.tabs[ws] >= max_idx {
        state.tabs[ws] = 0;
    }
    state.tabs[ws]
}

fn paint_tab_bg(p: &Painter, theme: &Theme, rect: Rect, active: bool, hovered: bool) {
    if active {
        p.rect_filled(rect, CornerRadius::same(5), Colors::alpha(theme.colors.accent, 40));
        let bar = Rect::from_min_size(
            pos2(rect.left() + 1.0, rect.top() + 5.0),
            vec2(2.0, rect.height() - 10.0),
        );
        p.rect_filled(bar, CornerRadius::same(1), theme.colors.accent);
    } else if hovered {
        p.rect_filled(rect, CornerRadius::same(5), theme.colors.bg_hover);
    }
}

/// 用 Painter 画 14×14 左右的线性图标。
pub fn draw_icon(p: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let c = rect.center();
    let s = Stroke::new(1.25_f32, color);
    match icon {
        Icon::Cube => {
            let r = 5.5;
            let top = pos2(c.x, c.y - r);
            let rt = pos2(c.x + r * 0.92, c.y - r * 0.45);
            let rb = pos2(c.x + r * 0.92, c.y + r * 0.45);
            let bot = pos2(c.x, c.y + r);
            let lb = pos2(c.x - r * 0.92, c.y + r * 0.45);
            let lt = pos2(c.x - r * 0.92, c.y - r * 0.45);
            for (a, b) in [
                (top, rt),
                (rt, rb),
                (rb, bot),
                (bot, lb),
                (lb, lt),
                (lt, top),
                (lt, c),
                (c, rb),
                (c, rt),
            ] {
                p.line_segment([a, b], s);
            }
        }
        Icon::Spark => {
            // 四角星：中心到四个尖 + 内凹点
            let r = 6.0;
            let k = 1.9;
            let pts = vec![
                pos2(c.x, c.y - r),
                pos2(c.x + k * 0.5, c.y - k * 0.5),
                pos2(c.x + r, c.y),
                pos2(c.x + k * 0.5, c.y + k * 0.5),
                pos2(c.x, c.y + r),
                pos2(c.x - k * 0.5, c.y + k * 0.5),
                pos2(c.x - r, c.y),
                pos2(c.x - k * 0.5, c.y - k * 0.5),
            ];
            p.add(egui::Shape::convex_polygon(pts, Colors::alpha(color, 40), s));
        }
        Icon::Shield => {
            let pts = vec![
                pos2(c.x, c.y - 6.0),
                pos2(c.x + 5.0, c.y - 3.6),
                pos2(c.x + 4.4, c.y + 1.6),
                pos2(c.x, c.y + 6.0),
                pos2(c.x - 4.4, c.y + 1.6),
                pos2(c.x - 5.0, c.y - 3.6),
            ];
            p.add(egui::Shape::convex_polygon(pts, Colors::alpha(color, 26), s));
            p.line_segment([pos2(c.x - 2.2, c.y + 0.2), pos2(c.x - 0.4, c.y + 2.0)], s);
            p.line_segment([pos2(c.x - 0.4, c.y + 2.0), pos2(c.x + 2.6, c.y - 1.6)], s);
        }
        Icon::Folder => {
            let r = Rect::from_center_size(c, vec2(11.0, 8.0));
            p.rect_stroke(r, CornerRadius::same(2), s, egui::StrokeKind::Inside);
            let tab = Rect::from_min_size(pos2(r.left(), r.top() - 2.4), vec2(5.0, 2.4));
            p.line_segment([tab.left_top(), pos2(tab.right(), tab.top())], s);
            p.line_segment([tab.left_top(), tab.left_bottom()], s);
            p.line_segment([tab.left_bottom(), pos2(r.left() + 1.5, r.top())], s);
            p.line_segment([pos2(tab.right(), tab.top()), pos2(r.right(), r.top())], s);
        }
        Icon::Sliders => {
            for (i, _x) in [-4.0f32, 0.0, 4.0].iter().enumerate() {
                let y = c.y - 3.6 + i as f32 * 3.6;
                p.line_segment([pos2(c.x - 5.2, y), pos2(c.x + 5.2, y)], s);
            }
            for (dx, dy) in [(-2.0f32, -3.6f32), (2.0, 0.0), (-1.0, 3.6)] {
                p.circle_filled(pos2(c.x + dx, c.y + dy), 1.7, color);
            }
        }
        Icon::Globe => {
            p.circle_stroke(c, 5.6, s);
            p.line_segment([pos2(c.x - 5.4, c.y), pos2(c.x + 5.4, c.y)], s);
            p.line_segment([pos2(c.x, c.y - 5.4), pos2(c.x, c.y + 5.4)], s);
            p.line_segment([pos2(c.x - 3.0, c.y - 3.4), pos2(c.x + 3.0, c.y - 3.4)], s);
            p.line_segment([pos2(c.x - 3.0, c.y + 3.4), pos2(c.x + 3.0, c.y + 3.4)], s);
        }
        Icon::Layers => {
            for dy in [-3.0f32, 1.0] {
                let pts = vec![
                    pos2(c.x, c.y + dy - 3.0),
                    pos2(c.x + 5.6, c.y + dy),
                    pos2(c.x, c.y + dy + 3.0),
                    pos2(c.x - 5.6, c.y + dy),
                ];
                p.add(egui::Shape::convex_polygon(pts, Colors::alpha(color, 20), s));
            }
        }
        Icon::Map => {
            // 山峰折线 + 基线（地图 / 地形）
            let pts = [
                pos2(c.x - 5.6, c.y + 3.2),
                pos2(c.x - 2.4, c.y - 2.4),
                pos2(c.x - 0.2, c.y + 1.4),
                pos2(c.x + 1.6, c.y - 1.6),
                pos2(c.x + 3.2, c.y + 1.2),
                pos2(c.x + 4.6, c.y - 0.2),
                pos2(c.x + 5.8, c.y + 3.2),
            ];
            for w in pts.windows(2) {
                p.line_segment([w[0], w[1]], s);
            }
            p.line_segment([pos2(c.x - 5.8, c.y + 3.8), pos2(c.x + 5.8, c.y + 3.8)], s);
        }
        Icon::Custom => {
            // 小方框 + 中间一个点（自定义属性页）
            let r = Rect::from_center_size(c, vec2(9.5, 9.5));
            p.rect_stroke(r, CornerRadius::same(2), s, egui::StrokeKind::Inside);
            p.circle_filled(c, 1.5, color);
        }
    }
}

/// 钉住按钮（图钉形状）：钉住后切换对象 / 特效保留当前页。
pub fn pin_button(ui: &mut Ui, theme: &Theme, pinned: &mut bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::click());
    let p = ui.painter();
    if resp.hovered() {
        p.rect_filled(rect, CornerRadius::same(4), theme.colors.bg_hover);
    }
    let col = if *pinned { theme.colors.accent } else { theme.colors.text_3 };
    let s = Stroke::new(1.35_f32, col);
    let c = rect.center();
    // 图钉：圆头 + 斜针
    p.circle_stroke(pos2(c.x - 1.6, c.y - 1.6), 2.8, s);
    p.line_segment([pos2(c.x - 1.6, c.y + 1.2), pos2(c.x + 3.6, c.y + 5.6)], s);
    p.line_segment([pos2(c.x - 4.4, c.y - 0.4), pos2(c.x + 1.2, c.y + 3.2)], s);
    let resp = resp.on_hover_text(if *pinned {
        "已钉住：切换对象 / 特效时保留当前页（点击取消）"
    } else {
        "钉住：切换对象 / 特效时不跳回第一页"
    });
    if resp.clicked() {
        *pinned = !*pinned;
    }
    resp
}

/// Blender 风格抬头：对象名 + 副标题 + 右上钉住按钮。
pub fn header(ui: &mut Ui, theme: &Theme, title: &str, subtitle: &str, pinned: &mut bool) {
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.add_space(10.0);
        ui.vertical(|ui| {
            ui.add(
                Label::new(
                    RichText::new(title)
                        .size(13.0)
                        .strong()
                        .color(theme.colors.text_1),
                )
                .wrap(),
            );
            if !subtitle.is_empty() {
                ui.add(
                    Label::new(
                        RichText::new(subtitle)
                            .size(10.5)
                            .color(theme.colors.text_3),
                    )
                    .wrap(),
                );
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
            ui.add_space(8.0);
            pin_button(ui, theme, pinned);
        });
    });
    ui.add_space(2.0);
}

/// 自定义属性页内容：改名 / 改键值 / 加一行 / 删除本页。
pub fn custom_page(
    ui: &mut Ui,
    theme: &Theme,
    state: &mut InspectorState,
    ws: usize,
    idx: usize,
) {
    if idx >= state.custom_tabs.len() {
        state.tabs[ws] = 0;
        return;
    }
    let mut delete = false;
    ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.add_space(10.0);
                ui.label(
                    RichText::new("自定义属性页")
                        .size(12.0)
                        .strong()
                        .color(theme.colors.text_1),
                );
            });
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.add_space(10.0);
                ui.allocate_ui_with_layout(
                    vec2((ui.available_width() - 10.0).max(100.0), 0.0),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.add(
                            Label::new(
                                RichText::new("像 Blender 自定义属性 / Houdini 参数页：任意 键 = 值，随 ui.toml 落盘。")
                                    .size(10.5)
                                    .color(theme.colors.text_3),
                            )
                            .wrap(),
                        );
                    },
                );
            });
            ui.add_space(8.0);
            let w_in = (ui.available_width() - 20.0).max(100.0);
            ui.horizontal(|ui| {
                ui.add_space(10.0);
                ui.allocate_ui_with_layout(
                    vec2(w_in, 0.0),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.set_width(w_in);
                        let tab = &mut state.custom_tabs[idx];
                        ui.horizontal(|ui| {
                            w::prop_label(ui, theme, "页名", 44.0);
                            let wname = (ui.available_width() - 4.0).max(60.0);
                            ui.add_sized(
                                [wname, 22.0],
                                TextEdit::singleline(&mut tab.name)
                                    .hint_text(RichText::new("例如：地图生成 / 材质").size(12.0)),
                            );
                        });
                        ui.add_space(6.0);
                        let mut remove_row: Option<usize> = None;
                        for (i, pr) in tab.props.iter_mut().enumerate() {
                            ui.horizontal(|ui| {
                                let kw = 78.0f32;
                                let vw = (ui.available_width() - kw - 32.0).max(50.0);
                                ui.add_sized(
                                    [kw, 22.0],
                                    TextEdit::singleline(&mut pr.key)
                                        .hint_text(RichText::new("键").size(11.5)),
                                );
                                ui.add_sized(
                                    [vw, 22.0],
                                    TextEdit::singleline(&mut pr.value)
                                        .hint_text(RichText::new("值").size(11.5)),
                                );
                                if w::danger_chip(ui, theme, "×")
                                    .on_hover_text("删除这一条")
                                    .clicked()
                                {
                                    remove_row = Some(i);
                                }
                            });
                        }
                        if let Some(i) = remove_row {
                            tab.props.remove(i);
                        }
                        ui.add_space(4.0);
                        if w::chip(ui, theme, "＋ 添加属性", false).clicked() {
                            tab.props.push(CustomProp::default());
                        }
                        ui.add_space(10.0);
                        if w::danger_chip(ui, theme, "删除此页").clicked() {
                            delete = true;
                        }
                        ui.add_space(6.0);
                        ui.label(
                            w::dim(
                                theme,
                                format!(
                                    "{} 条属性 · 也可右键左侧页签图标直接删除",
                                    tab.props.len()
                                ),
                            ),
                        );
                    },
                );
            });
            ui.add_space(12.0);
        });
    if delete {
        state.custom_tabs.remove(idx);
        state.tabs[ws] = 0;
    }
}

/// 在右栏里画一枚「引擎壳强制」小徽章（约束页 / 设置共用）。
pub fn locked_badge(ui: &mut Ui, theme: &Theme, text: &str) {
    ui.label(
        RichText::new(text)
            .size(10.5)
            .color(theme.colors.accent)
            .background_color(Colors::alpha(theme.colors.accent, 28)),
    );
}

/// 画一小段折叠说明（标题 + 多行正文，自动换行）。
pub fn note(ui: &mut Ui, theme: &Theme, text: &str) {
    ui.add(
        Label::new(RichText::new(text).size(10.5).color(theme.colors.text_3)).wrap(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn s81_inspector_defaults_and_page_resolution() {
        let st = InspectorState::default();
        assert_eq!(st.tabs, [0, 0, 0]);
        assert!(!st.pinned);
        assert_eq!(resolve_page(0, 3, 0), Page::Builtin(0));
        assert_eq!(resolve_page(2, 3, 0), Page::Builtin(2));
        assert_eq!(resolve_page(3, 3, 1), Page::Custom(0));
        assert_eq!(resolve_page(4, 3, 2), Page::Custom(1));
        // 越界也夹到最后一个合法自定义页
        assert_eq!(resolve_page(9, 3, 2), Page::Custom(1));
    }

    #[test]
    fn s81_pin_keeps_tab_and_unpinned_follows_selection() {
        let mut st = InspectorState::default();
        st.tabs[0] = 2;
        // 第一次看到选中 → 不跳（只是记录）
        assert!(!follow_selection(&mut st, 0, 1));
        assert_eq!(st.tabs[0], 2);
        // 换选中、没钉 → 跳回第一页
        assert!(follow_selection(&mut st, 0, 2));
        assert_eq!(st.tabs[0], 0);
        // 切到第 2 页并钉住 → 换选中不跳
        st.tabs[0] = 2;
        st.pinned = true;
        assert!(!follow_selection(&mut st, 0, 3));
        assert_eq!(st.tabs[0], 2);
        // 各工作区互不影响
        st.tabs[1] = 1;
        assert!(!follow_selection(&mut st, 0, 4));
        assert_eq!(st.tabs[1], 1);
    }

    #[test]
    fn s81_custom_tabs_roundtrip_serde_and_content_rect() {
        let mut st = InspectorState::default();
        st.custom_tabs.push(CustomTab {
            name: "地图生成".into(),
            props: vec![CustomProp {
                key: "seed".into(),
                value: "42".into(),
            }],
        });
        let text = toml::to_string(&st).unwrap();
        let back: InspectorState = toml::from_str(&text).unwrap();
        assert_eq!(back.custom_tabs, st.custom_tabs);
        assert_eq!(back.tabs, st.tabs);
        let full = Rect::from_min_size(pos2(100.0, 50.0), vec2(320.0, 600.0));
        let c = content_rect(full);
        assert_eq!(c.left(), 100.0 + RAIL_W);
        assert_eq!(c.right(), 420.0);
        assert!(c.width() < full.width());
    }
}