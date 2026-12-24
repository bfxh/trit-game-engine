//! UI 展览馆：把设计文档第 11 章落地成一个能跑的窗口。
//! 和编辑器共用同一份 ui-kit（theme.toml），所以这里看到的就是编辑器里会出现的。

use eframe::egui::{
    self, pos2, vec2, Align, Align2, Color32, CornerRadius, FontId, Frame, Layout, Margin, Rect,
    RichText, Sense, Stroke, StrokeKind, Ui,
};
use ui_kit::theme::{Colors, Theme};
use ui_kit::widgets as w;

const PAGES: [&str; 7] = [
    "色板与 token",
    "字体 · 间距 · 圆角",
    "组件状态",
    "图标馆",
    "材质馆",
    "动效馆",
    "文案馆",
];

fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t) * (1.0 - t)
}

fn hex(c: Color32) -> String {
    if c.a() < 255 {
        format!(
            "#{:02X}{:02X}{:02X} · α {:.2}",
            c.r(),
            c.g(),
            c.b(),
            c.a() as f32 / 255.0
        )
    } else {
        format!("#{:02X}{:02X}{:02X}", c.r(), c.g(), c.b())
    }
}

struct GalleryApp {
    theme: Theme,
    page: usize,
    // 组件状态页
    demo_check: bool,
    demo_text: String,
    demo_slider: f32,
    demo_drag: f32,
    demo_combo: usize,
    demo_tab: usize,
    // 图标馆
    icon_hover: Option<usize>,
}

impl GalleryApp {
    fn new(theme: Theme) -> Self {
        Self {
            theme,
            page: 0,
            demo_check: true,
            demo_text: "玩家跟着鼠标走".into(),
            demo_slider: 0.42,
            demo_drag: 1.25,
            demo_combo: 0,
            demo_tab: 1,
            icon_hover: None,
        }
    }

    fn header(&mut self, ctx: &egui::Context) {
        let theme = self.theme.clone();
        egui::TopBottomPanel::top("gallery_top")
            .exact_height(48.0)
            .frame(Frame::NONE)
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                w::vgradient(
                    ui.painter(),
                    rect,
                    theme.colors.bg_panel_top,
                    theme.colors.bg_panel_bottom,
                );
                w::hairline(
                    ui.painter(),
                    rect.left_bottom(),
                    rect.right_bottom(),
                    theme.colors.line,
                );
                ui.horizontal_centered(|ui| {
                    ui.add_space(16.0);
                    let (logo, _) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::hover());
                    ui.painter().rect_filled(logo, CornerRadius::same(5), theme.colors.accent);
                    ui.painter().text(
                        logo.center(),
                        Align2::CENTER_CENTER,
                        "E",
                        FontId::proportional(12.0),
                        Color32::from_rgb(26, 15, 7),
                    );
                    ui.label(
                        RichText::new("UI 展览馆")
                            .size(13.5)
                            .strong()
                            .color(theme.colors.text_1),
                    );
                    ui.label(w::dim(
                        &theme,
                        "同一份 theme.toml 驱动编辑器与展览馆 · 改 token 两边一起变",
                    ));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(16.0);
                        ui.label(w::dim(&theme, format!("第 {} / {} 馆", self.page + 1, PAGES.len())));
                    });
                });
            });
    }

    fn nav(&mut self, ctx: &egui::Context) {
        let theme = self.theme.clone();
        egui::SidePanel::left("gallery_nav")
            .resizable(false)
            .exact_width(190.0)
            .frame(Frame::NONE)
            .show(ctx, |ui| {
                let full = ui.max_rect();
                w::paint_panel_bg(ui, &theme);
                ui.painter().vline(
                    full.right() - 0.5,
                    full.y_range(),
                    Stroke::new(1.0_f32, theme.colors.line),
                );
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.add_space(16.0);
                    w::section_title(ui, &theme, "展 馆 目 录");
                });
                ui.add_space(4.0);
                for (i, name) in PAGES.iter().enumerate() {
                    let (rect, resp) = w::row_frame(ui, &theme, self.page == i, false, 31.0);
                    let mut cu = w::row_child(ui, rect, 18.0, 8.0);
                    cu.label(
                        RichText::new(format!("{:02}", i + 1))
                            .size(10.0)
                            .color(theme.colors.text_3)
                            .monospace(),
                    );
                    cu.label(RichText::new(*name).size(12.5).color(if self.page == i {
                        theme.colors.text_1
                    } else {
                        theme.colors.text_2
                    }));
                    if resp.clicked() {
                        self.page = i;
                    }
                }
                ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        ui.add_space(16.0);
                        ui.label(RichText::new("■").size(9.0).color(theme.colors.accent));
                        ui.label(w::dim(&theme, "v0.1 原型 · 占位图标非品牌资产"));
                    });
                });
            });
    }

    fn body(&mut self, ctx: &egui::Context) {
        let theme = self.theme.clone();
        egui::CentralPanel::default()
            .frame(Frame::NONE)
            .show(ctx, |ui| {
                w::paint_canvas_bg(ui, &theme);
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add_space(18.0);
                        ui.horizontal(|ui| {
                            ui.add_space(26.0);
                            ui.vertical(|ui| {
                                let width = (ui.available_width() - 26.0).max(300.0);
                                ui.set_width(width);
                                match self.page {
                                    0 => self.page_tokens(ui, &theme),
                                    1 => self.page_type(ui, &theme),
                                    2 => self.page_widgets(ui, &theme),
                                    3 => self.page_icons(ui, &theme),
                                    4 => self.page_materials(ui, &theme),
                                    5 => self.page_motion(ui, &theme),
                                    _ => self.page_copy(ui, &theme),
                                }
                                ui.add_space(30.0);
                            });
                        });
                    });
            });
    }

    // ── 01 色板与 token ──────────────────────────────────────────
    fn page_tokens(&mut self, ui: &mut Ui, theme: &Theme) {
        self.page_title(ui, theme, "色板与 token", "所有颜色只从这里取；代码里不写死 hex。面板底色是暖褐渐变，不是 #000。");

        let c = &theme.colors;
        let swatches: [(&str, Color32); 20] = [
            ("canvas_top", c.bg_canvas_top),
            ("canvas_bottom", c.bg_canvas_bottom),
            ("panel_top", c.bg_panel_top),
            ("panel_bottom", c.bg_panel_bottom),
            ("bg_raised", c.bg_raised),
            ("bg_hover", c.bg_hover),
            ("line 6%", c.line),
            ("line_strong 10%", c.line_strong),
            ("text_1", c.text_1),
            ("text_2", c.text_2),
            ("text_3", c.text_3),
            ("accent", c.accent),
            ("accent_pressed", c.accent_pressed),
            ("ok", c.ok),
            ("warn", c.warn),
            ("err", c.err),
            ("running", c.running),
            ("paused", c.paused),
            ("glass tint", theme.glass.tint),
            ("glass rim_top", theme.glass.rim_top),
        ];
        let gap = 10.0;
        let cols = 5;
        let cw = ((ui.available_width() - gap * (cols - 1) as f32) / cols as f32).max(110.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = vec2(gap, gap);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing = vec2(gap, gap);
                for chunk in swatches.chunks(cols) {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        for (name, color) in chunk {
                            swatch(ui, theme, name, *color, cw);
                        }
                    });
                }
            });
        });

        ui.add_space(16.0);
        w::section_title(ui, theme, "RADIUS · GLASS · MOTION");
        ui.add_space(6.0);
        let cols4: Vec<(&str, String)> = vec![
            ("圆角 control", format!("{} px", theme.radius.control)),
            ("圆角 card", format!("{} px", theme.radius.card)),
            ("圆角 glass", format!("{} px", theme.radius.glass)),
            ("玻璃 blur", format!("{} px", theme.glass.blur_px)),
            ("玻璃 saturate", format!("{:.1}", theme.glass.saturate)),
            ("折射 refract", format!("{} px / band {} px", theme.glass.refract_px, theme.glass.refract_band_px)),
            ("动效 fast", format!("{} ms", theme.motion.fast_ms)),
            ("动效 normal", format!("{} ms", theme.motion.normal_ms)),
            ("弹簧", format!("k {:.0} · c {:.0}", theme.motion.spring_stiffness, theme.motion.spring_damping)),
        ];
        // 手动按行换行：Frame / 子 Ui 在 horizontal_wrapped 里算不出宽度，会溢出边界
        let card_w = 152.0;
        let card_h = 42.0;
        let gap = 8.0;
        let cols = (((ui.available_width() + gap) / (card_w + gap)).floor() as usize).max(1);
        for chunk in cols4.chunks(cols) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for (k, v) in chunk {
                    let (rect, _) = ui.allocate_exact_size(vec2(card_w, card_h), Sense::hover());
                    ui.painter().rect_filled(
                        rect,
                        CornerRadius::same(theme.radius.card),
                        theme.colors.bg_raised,
                    );
                    ui.painter().rect_stroke(
                        rect,
                        CornerRadius::same(theme.radius.card),
                        Stroke::new(1.0_f32, theme.colors.line),
                        StrokeKind::Inside,
                    );
                    ui.painter().text(
                        rect.left_top() + vec2(10.0, 7.0),
                        Align2::LEFT_TOP,
                        *k,
                        FontId::proportional(10.5),
                        theme.colors.text_3,
                    );
                    ui.painter().text(
                        rect.left_bottom() + vec2(10.0, -7.0),
                        Align2::LEFT_BOTTOM,
                        v.as_str(),
                        FontId::new(11.5, egui::FontFamily::Monospace),
                        theme.colors.text_1,
                    );
                }
            });
            ui.add_space(gap);
        }
    }

    // ── 02 字体·间距·圆角 ─────────────────────────────────────────
    fn page_type(&mut self, ui: &mut Ui, theme: &Theme) {
        self.page_title(ui, theme, "字体 · 间距 · 圆角", "字号分四档，层级靠字重和颜色，不靠加粗放大。");

        let rows: [(&str, f32, Color32, &str); 5] = [
            ("标题 15", 15.0, theme.colors.text_1, "场景工作区 · 关卡_01"),
            ("正文 12.5", 12.5, theme.colors.text_1, "把玩家拖进场景，松手就摆好了。"),
            ("小号 11", 11.0, theme.colors.text_2, "提示与属性名：移动速度 5.00 m/s"),
            ("三级 10.5", 10.5, theme.colors.text_3, "1.20s · 2.4MB · 已保存 · 就绪"),
            ("等宽 11.5", 11.5, theme.colors.text_2, "player_controller.rs:42  找不到组件"),
        ];
        Frame::new()
            .fill(theme.colors.bg_raised)
            .stroke(Stroke::new(1.0_f32, theme.colors.line))
            .corner_radius(CornerRadius::same(theme.radius.card))
            .inner_margin(Margin::same(14))
            .show(ui, |ui| {
                for (tag, size, color, sample) in rows {
                    ui.horizontal(|ui| {
                        ui.add_sized(
                            [110.0, 24.0],
                            egui::Label::new(w::dim(theme, tag)).selectable(false),
                        );
                        let rt = if tag.starts_with("等宽") {
                            RichText::new(sample).monospace().size(size).color(color)
                        } else {
                            RichText::new(sample).size(size).color(color)
                        };
                        ui.label(rt);
                    });
                    ui.add_space(2.0);
                }
            });

        ui.add_space(16.0);
        w::section_title(ui, theme, "圆角");
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            for (label, r) in [
                ("control 4", theme.radius.control),
                ("card 8", theme.radius.card),
                ("glass 18", theme.radius.glass),
            ] {
                ui.vertical(|ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(96.0, 56.0), Sense::hover());
                    ui.painter().rect_filled(rect, CornerRadius::same(r), theme.colors.bg_raised);
                    ui.painter().rect_stroke(
                        rect,
                        CornerRadius::same(r),
                        Stroke::new(1.0_f32, theme.colors.line_strong),
                        StrokeKind::Inside,
                    );
                    ui.label(w::dim(theme, label));
                });
            }
        });

        ui.add_space(16.0);
        w::section_title(ui, theme, "间距节奏（4 的倍数：4 / 8 / 12 / 16 / 24）");
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            for s in [4.0f32, 8.0, 12.0, 16.0, 24.0] {
                ui.vertical(|ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(s, 28.0), Sense::hover());
                    ui.painter().rect_filled(rect, CornerRadius::same(2), Colors::alpha(theme.colors.accent, 140));
                    ui.label(w::dim(theme, format!("{:.0}", s)));
                });
            }
        });
    }

    // ── 03 组件状态 ──────────────────────────────────────────────
    fn page_widgets(&mut self, ui: &mut Ui, theme: &Theme) {
        self.page_title(ui, theme, "组件状态", "每个控件六个状态：默认 / 悬停 / 按下 / 禁用 / 聚焦 / 选中。少一个都算没做完。");

        w::section_title(ui, theme, "按钮 · 六态（静态示意）");
        ui.add_space(6.0);
        let states: [(&str, Color32, Color32, Color32, bool); 6] = [
            ("默认", theme.colors.bg_raised, theme.colors.line, theme.colors.text_1, true),
            ("悬停", theme.colors.bg_hover, theme.colors.line_strong, theme.colors.text_1, true),
            ("按下", theme.colors.accent_pressed, theme.colors.accent, Color32::WHITE, true),
            ("禁用", Colors::alpha(theme.colors.bg_raised, 110), Colors::alpha(theme.colors.line, 120), theme.colors.text_3, true),
            ("聚焦", theme.colors.bg_raised, theme.colors.accent, theme.colors.text_1, true),
            ("选中", Colors::alpha(theme.colors.accent, 40), theme.colors.accent, theme.colors.accent, true),
        ];
        ui.horizontal_wrapped(|ui| {
            for (label, fill, stroke, fg, _) in states {
                Frame::new()
                    .fill(fill)
                    .stroke(Stroke::new(1.0_f32, stroke))
                    .corner_radius(CornerRadius::same(theme.radius.control))
                    .inner_margin(Margin::symmetric(14, 6))
                    .show(ui, |ui| {
                        ui.label(RichText::new(format!("{} · {}", label, label)).size(12.0).color(fg));
                    });
            }
        });

        ui.add_space(16.0);
        w::section_title(ui, theme, "活控件（可以点）");
        ui.add_space(6.0);
        Frame::new()
            .fill(theme.colors.bg_raised)
            .stroke(Stroke::new(1.0_f32, theme.colors.line))
            .corner_radius(CornerRadius::same(theme.radius.card))
            .inner_margin(Margin::same(14))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let _ = w::accent_button(ui, theme, "▶ 运行");
                    let _ = ui.add(egui::Button::new(RichText::new("次要操作").size(12.0)));
                    let _ = ui.add(egui::Button::new(RichText::new("禁用").size(12.0)).fill(theme.colors.bg_raised));
                    if w::chip(ui, theme, "火焰", self.demo_tab == 0).clicked() {
                        self.demo_tab = 0;
                    }
                    if w::chip(ui, theme, "雷电", self.demo_tab == 1).clicked() {
                        self.demo_tab = 1;
                    }
                    if w::chip(ui, theme, "爆炸", self.demo_tab == 2).clicked() {
                        self.demo_tab = 2;
                    }
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.scope(|ui| {
                        ui.set_width(220.0);
                        w::search_edit(ui, theme, &mut self.demo_text, "搜索实体…");
                    });
                    egui::ComboBox::from_id_salt("gallery_combo")
                        .selected_text(["透视 · 3D", "正交 · 2D"][self.demo_combo])
                        .width(120.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.demo_combo, 0, "透视 · 3D");
                            ui.selectable_value(&mut self.demo_combo, 1, "正交 · 2D");
                        });
                    ui.checkbox(&mut self.demo_check, RichText::new("循环预览").size(12.0));
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    w::prop_label(ui, theme, "移动速度", 70.0);
                    w::drag_value(ui, &mut self.demo_drag, 0.05, 70.0);
                    ui.label(w::dim(theme, "m/s  ← 左右拖动就能改"));
                    ui.add_space(12.0);
                    ui.add(egui::Slider::new(&mut self.demo_slider, 0.0..=1.0).show_value(false));
                    ui.label(w::dim(theme, format!("{:.2}", self.demo_slider)));
                });
            });

        ui.add_space(16.0);
        w::section_title(ui, theme, "组件卡片 / 键帽 / 空状态");
        ui.add_space(6.0);
        let mut enabled = true;
        ui.allocate_ui_with_layout(
            vec2(360.0, 130.0),
            Layout::top_down(Align::LEFT),
            |ui| {
                ui.set_width(336.0);
                w::component_card(ui, theme, "Transform", &mut enabled, |ui| {
                    w::vec3_row(ui, theme, "位置", &mut [1.25, 0.0, -0.75]);
                });
            },
        );
        ui.horizontal(|ui| {
            w::keycap(ui, theme, "⌘K");
            ui.label(w::dim(theme, "命令面板"));
            w::keycap(ui, theme, "Tab");
            ui.label(w::dim(theme, "专注模式"));
            w::keycap(ui, theme, "空格");
            ui.label(w::dim(theme, "播放 / 暂停"));
        });
    }

    // ── 04 图标馆 ────────────────────────────────────────────────
    fn page_icons(&mut self, ui: &mut Ui, theme: &Theme) {
        self.page_title(ui, theme, "图标馆", "第一版用几何符号占位：先统一 16px 网格、线宽 1.5、同一个视觉重量；之后换正式图标时只换字形不换版式。");

        let icons: [(&str, &str, &str); 24] = [
            ("▶", "运行", "运行场景 / 播放特效"),
            ("⏸", "暂停", "暂停模拟"),
            ("■", "停止", "停止并还原场景"),
            ("↺", "重置", "从头播放"),
            ("＋", "新建", "添加实体 / 组件"),
            ("×", "关闭", "关闭标签 / 弹层"),
            ("◉", "可见", "实体显示中"),
            ("○", "隐藏", "实体已隐藏"),
            ("◆", "关键帧", "时间轴上的关键帧"),
            ("●", "状态点", "状态栏状态指示"),
            ("⌘K", "命令面板", "打开全局命令"),
            ("▼", "下拉", "展开选项"),
            ("⋯", "更多", "组件右上角菜单"),
            ("↑", "上移", "命令面板选择上一条"),
            ("↓", "下移", "命令面板选择下一条"),
            ("Enter", "执行", "执行选中的命令"),
            ("⚠", "警告", "不致命，但要处理"),
            ("?", "帮助", "说明与快捷键"),
            ("□", "框选", "矩形选择工具"),
            ("↔", "移动", "移动工具"),
            ("⟳", "旋转", "旋转工具"),
            ("↗", "缩放", "缩放工具"),
            ("#", "网格", "吸附 / 网格开关"),
            ("◎", "聚焦", "聚焦到选中对象"),
        ];
        let gap = 10.0;
        let cw = 186.0;
        let avail = ui.available_width();
        let cols = ((avail + gap) / (cw + gap)).floor().max(1.0) as usize;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = vec2(gap, gap);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing = vec2(gap, gap);
                for (row_idx, chunk) in icons.chunks(cols).enumerate() {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        for (col_idx, (glyph, name, usage)) in chunk.iter().enumerate() {
                            let idx = row_idx * cols + col_idx;
                            let (rect, resp) = ui.allocate_exact_size(vec2(cw, 64.0), Sense::hover());
                            let hovered = resp.hovered();
                            ui.painter().rect_filled(
                                rect,
                                CornerRadius::same(theme.radius.card),
                                if hovered { theme.colors.bg_hover } else { theme.colors.bg_raised },
                            );
                            ui.painter().rect_stroke(
                                rect,
                                CornerRadius::same(theme.radius.card),
                                Stroke::new(1.0_f32, theme.colors.line),
                                StrokeKind::Inside,
                            );
                            let box_rect = Rect::from_min_size(rect.min + vec2(10.0, 12.0), vec2(32.0, 32.0));
                            ui.painter().rect_filled(
                                box_rect,
                                CornerRadius::same(8),
                                Colors::alpha(theme.colors.accent, 26),
                            );
                            ui.painter().text(
                                box_rect.center(),
                                Align2::CENTER_CENTER,
                                *glyph,
                                FontId::proportional(if glyph.len() > 1 { 12.0 } else { 16.0 }),
                                theme.colors.text_1,
                            );
                            ui.painter().text(
                                rect.left_top() + vec2(52.0, 14.0),
                                Align2::LEFT_TOP,
                                *name,
                                FontId::proportional(12.0),
                                theme.colors.text_1,
                            );
                            ui.painter().text(
                                rect.left_top() + vec2(52.0, 34.0),
                                Align2::LEFT_TOP,
                                *usage,
                                FontId::proportional(9.5),
                                theme.colors.text_3,
                            );
                            if hovered {
                                self.icon_hover = Some(idx);
                            }
                        }
                    });
                }
            });
        });
        ui.add_space(8.0);
        ui.label(w::dim(
            theme,
            "命名规范：动词优先（运行 / 停止 / 重置），不写「点击此处」；危险操作配 err 红，且必须二次确认。",
        ));
    }

    // ── 05 材质馆 ────────────────────────────────────────────────
    fn page_materials(&mut self, ui: &mut Ui, theme: &Theme) {
        self.page_title(ui, theme, "材质馆", "四种材质各管一类表面：画布、面板、卡片、玻璃。玻璃是白名单浮层专用，常驻面板一律不透明暖褐。");

        let mats: [(&str, &str); 4] = [
            ("画布 canvas", "视口底：竖直渐变 #1B1611 → #0D0A08"),
            ("面板 panel", "常驻面板底：#1D1814 → #14110E，绝不用 #000"),
            ("卡片 raised", "实色 #262019 + 1px 描边 + 圆角 8"),
            ("玻璃 glass", "烟熏 tint 38% · 模糊 24px · 顶部高光"),
        ];
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            for (name, desc) in mats {
                let tile_w = 226.0;
                ui.allocate_ui_with_layout(
                    vec2(tile_w, 150.0),
                    Layout::top_down(Align::LEFT),
                    |ui| {
                        ui.set_width(tile_w);
                        let (rect, _) = ui.allocate_exact_size(vec2(tile_w, 84.0), Sense::hover());
                        let mut tile_radius = 8u8;
                        match name {
                            n if n.starts_with("画布") => w::vgradient(
                                ui.painter(),
                                rect,
                                theme.colors.bg_canvas_top,
                                theme.colors.bg_canvas_bottom,
                            ),
                            n if n.starts_with("面板") => w::vgradient(
                                ui.painter(),
                                rect,
                                theme.colors.bg_panel_top,
                                theme.colors.bg_panel_bottom,
                            ),
                            n if n.starts_with("卡片") => {
                                ui.painter().rect_filled(
                                    rect,
                                    CornerRadius::same(8),
                                    Color32::from_rgb(0x11, 0x0D, 0x0A),
                                );
                                let inner = rect.shrink(14.0);
                                ui.painter().rect_filled(
                                    inner,
                                    CornerRadius::same(8),
                                    theme.colors.bg_raised,
                                );
                                ui.painter().rect_stroke(
                                    inner,
                                    CornerRadius::same(8),
                                    Stroke::new(1.0_f32, theme.colors.line),
                                    StrokeKind::Inside,
                                );
                            }
                            _ => {
                                tile_radius = 10;
                                // 玻璃放在彩色背景上才看得出真假
                                ui.painter().rect_filled(
                                    rect,
                                    CornerRadius::same(10),
                                    Color32::from_rgb(0x3A, 0x29, 0x1F),
                                );
                                ui.painter().circle_filled(
                                    pos2(rect.left() + 58.0, rect.top() + 50.0),
                                    38.0,
                                    Color32::from_rgb(0xFF, 0x8A, 0x4C),
                                );
                                ui.painter().circle_filled(
                                    pos2(rect.left() + 128.0, rect.top() + 38.0),
                                    32.0,
                                    Color32::from_rgb(0xE5, 0x8B, 0xA4),
                                );
                                ui.painter().circle_filled(
                                    pos2(rect.left() + 110.0, rect.top() + 66.0),
                                    24.0,
                                    Color32::from_rgb(0x4A, 0xDE, 0x80),
                                );
                                let bar = rect.shrink2(vec2(20.0, 22.0));
                                ui.painter().rect_filled(
                                    bar,
                                    CornerRadius::same(14),
                                    theme.glass.tint,
                                );
                                ui.painter().rect_stroke(
                                    bar,
                                    CornerRadius::same(14),
                                    Stroke::new(1.0_f32, Colors::alpha(Color32::WHITE, 34)),
                                    StrokeKind::Inside,
                                );
                                ui.painter().line_segment(
                                    [
                                        pos2(bar.left() + 18.0, bar.top() + 1.0),
                                        pos2(bar.right() - 18.0, bar.top() + 1.0),
                                    ],
                                    Stroke::new(1.0_f32, Colors::alpha(Color32::WHITE, 60)),
                                );
                            }
                        }
                        // 统一描边，暗色材质才看得出边界
                        ui.painter().rect_stroke(
                            rect,
                            CornerRadius::same(tile_radius),
                            Stroke::new(1.0_f32, theme.colors.line_strong),
                            StrokeKind::Inside,
                        );
                        ui.add_space(5.0);
                        ui.label(RichText::new(name).size(12.0).color(theme.colors.text_1));
                        ui.label(RichText::new(desc).size(10.5).color(theme.colors.text_3));
                    },
                );
            }
        });

        ui.add_space(18.0);
        w::section_title(ui, theme, "玻璃实样（放在深色 / 彩色 / 杂色背景上）");
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            for bg in 0..3 {
                let (rect, _) = ui.allocate_exact_size(vec2(300.0, 122.0), Sense::hover());
                let p = ui.painter();
                match bg {
                    0 => {
                        w::vgradient(p, rect, Color32::from_rgb(0x1C, 0x17, 0x12), Color32::from_rgb(0x0C, 0x0A, 0x08));
                    }
                    1 => {
                        p.rect_filled(rect, CornerRadius::same(10), Color32::from_rgb(0x2A, 0x22, 0x1B));
                        p.circle_filled(pos2(rect.left() + 80.0, rect.top() + 70.0), 50.0, Color32::from_rgb(0xFF, 0x9A, 0x4D));
                        p.circle_filled(pos2(rect.left() + 170.0, rect.top() + 40.0), 44.0, Color32::from_rgb(0xE5, 0x94, 0x3F));
                        p.circle_filled(pos2(rect.left() + 238.0, rect.top() + 82.0), 40.0, Color32::from_rgb(0xE5, 0x8B, 0xA4));
                    }
                    _ => {
                        p.rect_filled(rect, CornerRadius::same(10), Color32::from_rgb(0x2F, 0x3A, 0x2F));
                        for i in 0..9 {
                            let x = rect.left() + 18.0 + i as f32 * 32.0;
                            p.rect_filled(
                                Rect::from_min_size(pos2(x, rect.top() + 20.0), vec2(14.0, 90.0)),
                                CornerRadius::same(4),
                                if i % 2 == 0 { Color32::from_rgb(0x6B, 0x8F, 0x6B) } else { Color32::from_rgb(0x8F, 0x7A, 0x58) },
                            );
                        }
                    }
                }
                // 玻璃条
                let bar = Rect::from_min_size(rect.min + vec2(18.0, 38.0), vec2(rect.width() - 36.0, 46.0));
                p.rect_filled(bar, CornerRadius::same(14), theme.glass.tint);
                p.rect_stroke(
                    bar,
                    CornerRadius::same(14),
                    Stroke::new(1.0_f32, Colors::alpha(Color32::WHITE, 30)),
                    StrokeKind::Inside,
                );
                // 顶部 1px 高光
                let hl = Rect::from_min_size(pos2(bar.left() + 16.0, bar.top() + 1.0), vec2(bar.width() - 32.0, 1.0));
                w::hgradient(
                    p,
                    hl,
                    Colors::alpha(Color32::WHITE, 0),
                    Colors::alpha(Color32::WHITE, 0),
                );
                p.line_segment(
                    [pos2(bar.left() + 20.0, bar.top() + 1.0), pos2(bar.right() - 20.0, bar.top() + 1.0)],
                    Stroke::new(1.0_f32, Colors::alpha(Color32::WHITE, 46)),
                );
                p.text(
                    bar.center(),
                    Align2::CENTER_CENTER,
                    "液态玻璃 · 烟熏 · 只用于浮层",
                    FontId::proportional(11.5),
                    Color32::from_rgb(0xF2, 0xEB, 0xE1),
                );
                let _ = p;
            }
        });
        ui.add_space(8.0);
        ui.label(w::dim(
            theme,
            "原型里是「半透明 tint + 1px 描边 + 阴影」先定气质；真正的背景模糊 / 边缘折射要 wgpu 离屏采样，见文档第 12 章。",
        ));

        ui.add_space(14.0);
        w::section_title(ui, theme, "反例（不要这样做）");
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            for (name, note) in [
                ("纯黑面板", "#000 像坏掉的屏幕：没有层次，还显脏。"),
                ("到处玻璃", "面板也玻璃 = 字看不清、眼睛累、掉帧。"),
                ("塑料亮边", "饱和蓝渐变 + 硬高光 = 十年前的 Web 按钮。"),
            ] {
                ui.vertical(|ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(200.0, 44.0), Sense::hover());
                    w::vgradient(ui.painter(), rect, Color32::from_rgb(0x00, 0x00, 0x00), Color32::from_rgb(0x00, 0x00, 0x00));
                    ui.painter().text(
                        rect.center(),
                        Align2::CENTER_CENTER,
                        name,
                        FontId::proportional(11.5),
                        Color32::from_rgb(0xB3, 0xA7, 0x98),
                    );
                    ui.label(RichText::new(note).size(10.5).color(theme.colors.text_3));
                });
            }
        });
    }

    // ── 06 动效馆 ────────────────────────────────────────────────
    fn page_motion(&mut self, ui: &mut Ui, theme: &Theme) {
        self.page_title(ui, theme, "动效馆", "动效只解释因果：120ms 给悬停反馈，200ms 给面板展开，弹簧给拖拽和浮层；不做装饰动画。");
        ui.ctx().request_repaint();
        let t = ui.input(|i| i.time) as f32;
        let cycle = 2.6f32;
        let phase = (t % cycle) / cycle;
        let x = if phase < 0.5 { ease_out(phase * 2.0) } else { 1.0 - ease_out((phase - 0.5) * 2.0) };

        let rows: [(&str, &str, f32); 3] = [
            ("悬停反馈", "120 ms ease-out", x),
            ("面板展开", "200 ms ease-out", ease_out(x)),
            ("弹簧浮层", "stiffness 320 · damping 28（近似）", (x + (t * 9.0).sin() * 0.04 * (1.0 - x)).clamp(0.0, 1.0)),
        ];
        for (name, desc, p) in rows {
            ui.allocate_ui_with_layout(
                vec2(640.0, 86.0),
                Layout::top_down(Align::LEFT),
                |ui| {
                    ui.set_width(640.0);
                    Frame::new()
                        .fill(theme.colors.bg_raised)
                        .stroke(Stroke::new(1.0_f32, theme.colors.line))
                        .corner_radius(CornerRadius::same(theme.radius.card))
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.add_sized(
                                    [90.0, 22.0],
                                    egui::Label::new(
                                        RichText::new(name).size(12.0).color(theme.colors.text_1),
                                    ),
                                );
                                ui.label(w::dim(theme, desc));
                            });
                            ui.add_space(6.0);
                            let (rect, _) =
                                ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
                            ui.painter().rect_filled(
                                rect,
                                CornerRadius::same(13),
                                Color32::from_rgb(0x14, 0x10, 0x0C),
                            );
                            let knob_x = rect.left() + 13.0 + p * (rect.width() - 26.0);
                            ui.painter().circle_filled(
                                pos2(knob_x, rect.center().y),
                                11.0,
                                theme.colors.accent,
                            );
                            ui.painter().circle_stroke(
                                pos2(knob_x, rect.center().y),
                                11.0,
                                Stroke::new(1.0_f32, Colors::alpha(Color32::WHITE, 60)),
                            );
                        });
                },
            );
            ui.add_space(8.0);
        }
        ui.add_space(6.0);
        ui.label(w::dim(
            theme,
            "所有动效都要尊重「减少动态效果」系统设置（Rust 侧读系统偏好即可跳过过渡，直接到位）。",
        ));
    }

    // ── 07 文案馆 ────────────────────────────────────────────────
    fn page_copy(&mut self, ui: &mut Ui, theme: &Theme) {
        self.page_title(ui, theme, "文案馆", "写人话，给下一步。报错说「哪里错了 + 我该怎么改」，不说错误码堆栈。");

        let pairs: [(&str, &str, &str); 5] = [
            ("报错", "NullReferenceException: Object reference not set…", "player_controller.rs:42 找不到组件 PlayerInput    → 点击定位"),
            ("空状态", "暂无数据", "还没有动画轨道 · 给实体添加「动画播放器」后就能在这里编辑关键帧"),
            ("按钮", "确定 / 提交 / 执行操作", "运行 · 停止 · 重置 · 添加组件 · 设为默认摄像机（2–6 个字，动词开头）"),
            ("破坏性操作", "删除？", "删除「火焰」特效？引用它的 2 个场景会失效，删除后不可恢复。"),
            ("加载中", "Loading…", "正在编译着色器… 预计 3 秒（可继续编辑场景）"),
        ];
        for (scene, bad, good) in pairs {
            Frame::new()
                .fill(theme.colors.bg_raised)
                .stroke(Stroke::new(1.0_f32, theme.colors.line))
                .corner_radius(CornerRadius::same(theme.radius.card))
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    ui.label(RichText::new(scene).size(11.0).strong().color(theme.colors.text_3));
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.add_sized(
                            [34.0, 20.0],
                            egui::Label::new(RichText::new("×").size(13.0).color(theme.colors.err)).selectable(false),
                        );
                        ui.label(RichText::new(bad).size(12.0).color(theme.colors.text_3));
                    });
                    ui.horizontal(|ui| {
                        ui.add_sized(
                            [34.0, 20.0],
                            egui::Label::new(RichText::new("√").size(12.5).color(theme.colors.ok)).selectable(false),
                        );
                        ui.label(RichText::new(good).size(12.0).color(theme.colors.text_1));
                    });
                });
            ui.add_space(8.0);
        }
    }

    fn page_title(&mut self, ui: &mut Ui, theme: &Theme, title: &str, sub: &str) {
        ui.label(RichText::new(title).size(18.0).strong().color(theme.colors.text_1));
        ui.add_space(2.0);
        ui.label(RichText::new(sub).size(12.0).color(theme.colors.text_2));
        ui.add_space(16.0);
    }
}

fn swatch(ui: &mut Ui, theme: &Theme, name: &str, color: Color32, width: f32) {
    ui.vertical(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(width, 44.0), Sense::hover());
        ui.painter().rect_filled(rect, CornerRadius::same(8), color);
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(8),
            Stroke::new(1.0_f32, theme.colors.line_strong),
            StrokeKind::Inside,
        );
        ui.add_space(1.0);
        ui.label(RichText::new(name).size(11.0).color(theme.colors.text_2));
        ui.label(RichText::new(hex(color)).size(10.0).color(theme.colors.text_3).monospace());
    });
}

impl eframe::App for GalleryApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.header(ctx);
        self.nav(ctx);
        self.body(ctx);
    }
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 860.0])
            .with_min_inner_size([980.0, 640.0])
            .with_title("UI 展览馆 · 色板 / 组件 / 图标 / 材质 / 动效 / 文案"),
        ..Default::default()
    };
    eframe::run_native(
        "gallery",
        options,
        Box::new(|cc| {
            ui_kit::install_cjk_font(&cc.egui_ctx);
            let theme = ui_kit::Theme::load();
            theme.apply(&cc.egui_ctx);
            let mut app = GalleryApp::new(theme);
            // 开发便利：GALLERY_PAGE=0..6 直接从某一馆启动（无头截图用）
            if let Ok(p) = std::env::var("GALLERY_PAGE") {
                if let Ok(i) = p.trim().parse::<usize>() {
                    app.page = i.min(PAGES.len() - 1);
                }
            }
            Ok(Box::new(app))
        }),
    )
}