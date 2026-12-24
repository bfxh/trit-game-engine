//! 场景工作区：场景树 / 场景视口 / 检视器 / 底部多标签。

use crate::app::EditorApp;
use crate::paint;
use eframe::egui::{
    self, Align, Align2, Button, Color32, CornerRadius, FontFamily, FontId, Frame, Layout, Rect,
    RichText, Sense, Stroke, StrokeKind, Ui, UiBuilder,
};
use ui_kit::theme::{Colors, Theme};
use ui_kit::widgets as w;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EntityKind {
    None,
    Ground,
    Player,
    Camera,
    Weapon,
    Enemy,
    Light,
    Effect,
}

pub struct Entity {
    pub name: &'static str,
    pub depth: u8,
    pub kind: EntityKind,
    pub visible: bool,
    pub locked: bool,
}

pub struct SceneState {
    pub entities: Vec<Entity>,
    pub selected: usize,
    pub search: String,
    pub insp_search: String,
    pub modified_only: bool,
    pub advanced: bool,
    pub bottom_tab: usize,
    pub bottom_open: bool,
    pub tool: usize,
    pub local_space: bool,
    pub snap: bool,
    pub two_d: bool,
    pub scene_tab: usize,
    pub history_idx: usize,
    // Transform
    pub pos: [f32; 3],
    pub rot: [f32; 3],
    pub scale: [f32; 3],
    // 组件参数
    pub speed: f32,
    pub jump: f32,
    pub fov: f32,
    pub light_intensity: f32,
    pub hp: f32,
    pub main_cam: bool,
    pub fx_loop: bool,
    pub cast_shadow: bool,
}

impl SceneState {
    pub fn new() -> Self {
        let e = |name, depth, kind| Entity {
            name,
            depth,
            kind,
            visible: true,
            locked: false,
        };
        Self {
            entities: vec![
                e("关卡_01", 0, EntityKind::None),
                e("地面", 1, EntityKind::Ground),
                e("出生点", 1, EntityKind::None),
                e("玩家", 1, EntityKind::Player),
                e("摄像机", 2, EntityKind::Camera),
                e("武器槽", 2, EntityKind::Weapon),
                e("敌人 · 史莱姆 A", 1, EntityKind::Enemy),
                e("敌人 · 史莱姆 B", 1, EntityKind::Enemy),
                e("灯光 · 主光", 1, EntityKind::Light),
                e("特效 · 火焰", 1, EntityKind::Effect),
            ],
            selected: 3,
            search: String::new(),
            insp_search: String::new(),
            modified_only: false,
            advanced: false,
            bottom_tab: 0,
            bottom_open: true,
            tool: 1, // 默认「移动」
            local_space: false,
            snap: false,
            two_d: false,
            scene_tab: 0,
            history_idx: 0,
            pos: [1.25, 0.0, -0.75],
            rot: [0.0, 0.0, 0.0],
            scale: [1.0, 1.0, 1.0],
            speed: 5.0,
            jump: 8.0,
            fov: 60.0,
            light_intensity: 2.0,
            hp: 30.0,
            main_cam: true,
            fx_loop: true,
            cast_shadow: true,
        }
    }
}

fn kind_color(kind: EntityKind, theme: &Theme) -> Color32 {
    match kind {
        EntityKind::Player => theme.colors.accent,
        EntityKind::Enemy => theme.colors.err,
        EntityKind::Light => theme.colors.warn,
        EntityKind::Effect => Color32::from_rgb(0xFF, 0x9A, 0x4D),
        EntityKind::Camera => Color32::from_rgb(0xE5, 0x8B, 0xA4),
        EntityKind::Ground => Color32::from_rgb(0x6F, 0x8F, 0x7A),
        EntityKind::Weapon => Color32::from_rgb(0xB3, 0xA7, 0x98),
        EntityKind::None => theme.colors.text_3,
    }
}

/// 贴图拖进场景时的默认生成参数：`(render.asset, half_mm, 材质说明)`。
/// 场景事件里组件名的展示文案：内部链接 / 引擎字段用中文说明，普通组件名原样显示。
fn comp_display(c: &str) -> String {
    match c {
        "name" => "名称".into(),
        "transform" => "变换".into(),
        "render.asset" => "外观资源".into(),
        "render.half_mm" => "模型尺寸".into(),
        "prefab.source" => "预制体链接".into(),
        "prefab.base" => "预制体基线".into(),
        other => other.into(),
    }
}

fn tex_drop_spec(name: &str) -> (i64, [i64; 3], &'static str) {
    let lower = name.to_lowercase();
    if lower.contains("floor") {
        (1, [1000, 100, 1000], "地板 · 浅蓝石纹")
    } else if lower.contains("crystal") {
        (10, [300, 300, 300], "水晶 · 青")
    } else if lower.contains("stone") {
        (2, [450, 700, 450], "石塔 · stone")
    } else {
        (2, [400, 400, 400], "石塔 · stone")
    }
}

fn asset_tile(ui: &mut Ui, theme: &Theme, name: &str, kind_color: Color32) {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(92.0, 66.0), Sense::click());
    let bg = if resp.hovered() {
        theme.colors.bg_hover
    } else {
        theme.colors.bg_raised
    };
    ui.painter()
        .rect_filled(rect, CornerRadius::same(6), bg);
    let icon_rect = Rect::from_min_size(rect.min + egui::vec2(10.0, 8.0), egui::vec2(24.0, 24.0));
    ui.painter()
        .rect_filled(icon_rect, CornerRadius::same(6), Colors::alpha(kind_color, 46));
    ui.painter().rect_stroke(
        icon_rect,
        CornerRadius::same(6),
        Stroke::new(1.0_f32, kind_color),
        StrokeKind::Inside,
    );
    ui.painter().text(
        rect.left_bottom() + egui::vec2(8.0, -7.0),
        Align2::LEFT_BOTTOM,
        name,
        FontId::new(10.0, FontFamily::Proportional),
        theme.colors.text_2,
    );
}

/// 底栏「输出」页顶部：最近一次「构建」（内核 trit-assets 管线：cook → verify → 场景校验 → 预制体校验 → bundle）。
/// 每步一行：`✓` / `✗` / `–` + 步骤 + 耗时，成功步骤的内核 stdout 并到同一行；失败步骤逐行红字列细节。
fn build_log_ui(ui: &mut Ui, theme: &Theme, b: &crate::builder::BuildLog) {
    use crate::builder::StepState;
    let row = |ui: &mut Ui, text: String, col: Color32, strong: bool| {
        ui.horizontal_wrapped(|ui| {
            ui.add_space(12.0);
            let mut rt = RichText::new(text).size(12.0).color(col).monospace();
            if strong {
                rt = rt.strong();
            }
            ui.add(egui::Label::new(rt).wrap());
        });
    };
    let col = if b.ok { theme.colors.ok } else { theme.colors.err };
    let tail = match &b.bundle_rel {
        Some(p) => format!("{p}（{:.1} KB）", b.bundle_bytes as f32 / 1024.0),
        None => "无产物".to_owned(),
    };
    row(
        ui,
        format!(
            "构建 · {} · {}/{} 步通过 · {} · 用时 {} ms",
            b.when,
            b.ok_count(),
            b.steps.len(),
            tail,
            b.elapsed_ms
        ),
        col,
        true,
    );
    let n = b.steps.len();
    for (i, s) in b.steps.iter().enumerate() {
        let (mark, col) = match s.state {
            StepState::Ok => ("OK", theme.colors.ok),
            StepState::Failed => ("失败", theme.colors.err),
            StepState::Skipped => ("跳过", theme.colors.text_3),
        };
        let head = format!("[{}/{}] {mark} {} · {} ms", i + 1, n, s.title, s.elapsed_ms);
        if s.state == StepState::Failed {
            row(ui, head, col, true);
            for l in &s.lines {
                row(ui, format!("      {l}"), theme.colors.err, false);
            }
        } else {
            let mut line = head;
            if !s.lines.is_empty() {
                line.push_str(" — ");
                line.push_str(&s.lines.join(" · "));
            }
            row(ui, line, col, false);
        }
    }
    ui.add_space(2.0);
}

/// 底栏「输出」页：最近一次插件命令（内建转发 / 外部脚本）的运行结果。
/// 样式跟 build_log_ui 对齐：一行摘要 + 逐行输出（失败 / 出错行红字）。
/// A1：`running` 时摘要写「运行中…」并在行尾给「⏹ 取消」按钮（点了返回 true，调用方去 cancel_run）。
fn plugin_run_ui(ui: &mut Ui, theme: &Theme, p: &crate::plugins::PluginRunLog) -> bool {
    let mut want_cancel = false;
    let row = |ui: &mut Ui, text: String, col: Color32, strong: bool| {
        ui.horizontal_wrapped(|ui| {
            ui.add_space(12.0);
            let mut rt = RichText::new(text).size(12.0).color(col).monospace();
            if strong {
                rt = rt.strong();
            }
            ui.add(egui::Label::new(rt).wrap());
        });
    };
    let col = if p.running {
        theme.colors.accent
    } else if p.ok {
        theme.colors.ok
    } else {
        theme.colors.err
    };
    let status = if p.running {
        format!("运行中… · 已输出 {} 行", p.lines.len())
    } else if p.cancelled {
        "已取消（⏹ 被用户中止）".to_owned()
    } else if p.ok {
        match p.code {
            Some(c) => format!("成功 · 退出码 {c}"),
            None => "成功".to_owned(),
        }
    } else {
        match p.code {
            Some(c) => format!("失败 · 退出码 {c}"),
            None => "失败 · 没能启动".to_owned(),
        }
    };
    ui.horizontal_wrapped(|ui| {
        ui.add_space(12.0);
        ui.add(
            egui::Label::new(
                RichText::new(format!(
                    "插件命令 · {} · 「{}」（{} · {}）· {} · {} · 用时 {} ms",
                    p.when, p.title, p.plugin, p.plugin_id, p.detail, status, p.ms
                ))
                .size(12.0)
                .monospace()
                .strong()
                .color(col),
            )
            .wrap(),
        );
        if p.running {
            if w::chip(ui, theme, "⏹ 取消", false)
                .on_hover_text("杀掉这个插件命令的子进程（已输出到这里的行保留）")
                .clicked()
            {
                want_cancel = true;
            }
        }
    });
    for l in &p.lines {
        let lc = if p.running || p.ok {
            theme.colors.text_2
        } else if p.cancelled {
            theme.colors.text_3
        } else {
            theme.colors.err
        };
        row(ui, format!("      {l}"), lc, false);
    }
    ui.add_space(2.0);
    want_cancel
}

impl EditorApp {
    pub fn show_scene(&mut self, ctx: &egui::Context, theme: &Theme) {
        // 真实内核模式：SceneDocument 打开成功时，整个场景工作区读写内核（r13 界面不变）。
        if self.kernel.is_some() {
            let zen = self.zen;
            let t = ui_kit::motion::anim_bool(
                ctx,
                "scene_bottom_open",
                self.scene.bottom_open && !zen,
                ui_kit::motion::POPUP_MS,
            );
            if !zen && t > 0.001 {
                self.scene_bottom_panel(ctx, theme, t);
            }
            if let Some(k) = self.kernel.as_mut() {
                // 拆分借用：内核场景右栏要用页签状态 / 约束规则 / 素材库，不把整个 App 借进去
                let mut shell = crate::insp_pages::ShellCtx {
                    inspector: &mut self.inspector,
                    rules: &mut self.rules,
                    asset_libs: &mut self.asset_libs,
                };
                k.ui(ctx, theme, zen, &mut shell);
            }
            if t > 0.001 && t < 0.999 {
                ctx.request_repaint();
            }
            return;
        }
        if !self.zen {
            // 底部面板展开 / 收起走 200ms ease-out（减少动效时瞬间到位）；收起到 0 后不再画
            let t = ui_kit::motion::anim_bool(
                ctx,
                "scene_bottom_open",
                self.scene.bottom_open,
                ui_kit::motion::POPUP_MS,
            );
            if self.scene.bottom_open || t > 0.001 {
                self.scene_bottom_panel(ctx, theme, t);
            }
            self.scene_left_panel(ctx, theme);
            self.scene_right_panel(ctx, theme);
            if t > 0.001 && t < 0.999 {
                ctx.request_repaint();
            }
        }
        self.scene_center(ctx, theme);
    }

    // ── 底部多标签 ──────────────────────────────────────────────
    fn scene_bottom_panel(&mut self, ctx: &egui::Context, theme: &Theme, t: f32) {
        let panel = egui::TopBottomPanel::bottom("scene_bottom")
            .resizable(t >= 0.999)
            .frame(Frame::NONE);
        let panel = if t < 0.999 {
            panel
                .default_height((180.0 * t).max(1.0))
                .height_range(1.0..=400.0)
        } else {
            panel.default_height(180.0).height_range(96.0..=400.0)
        };
        panel.show(ctx, |ui| {
                let rect = ui.max_rect();
                w::paint_panel_bg(ui, theme);
                w::hairline(
                    ui.painter(),
                    rect.left_top(),
                    rect.right_top(),
                    theme.colors.line,
                );
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add_space(8.0);
                    for (i, name) in ["输出", "资源", "动画", "历史", "事件", "性能"].iter().enumerate() {
                        let sel = self.scene.bottom_tab == i;
                        if w::chip(ui, theme, name, sel).clicked() {
                            self.scene.bottom_tab = i;
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(8.0);
                        if w::chip(ui, theme, "收起 ▾", false)
                            .on_hover_text(format!(
                                "{}\n把高度让给视口，数据不丢",
                                crate::cmd::tip(crate::cmd::Cmd::ViewToggleBottom)
                            ))
                            .clicked()
                        {
                            self.scene.bottom_open = false;
                        }
                    });
                });
                ui.add_space(4.0);
                ui.separator();

                let tab = self.scene.bottom_tab;
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add_space(2.0);
                        match tab {
                            0 => {
                                if let Some(b) = &self.build {
                                    build_log_ui(ui, theme, b);
                                }
                                if let Some(p) = &self.plugins.last_run {
                                    if plugin_run_ui(ui, theme, p) {
                                        crate::plugins::cancel_run(self);
                                    }
                                }
                                if let Some(k) = &self.kernel {
                                    let lines: Vec<(String, Color32)> = {
                                        let mut v = vec![
                                            (
                                                format!(
                                                    "已打开 {} · {} 个实体 · {} 个组件",
                                                    k.file_name(),
                                                    k.entity_count(),
                                                    k.component_count()
                                                ),
                                                theme.colors.text_2,
                                            ),
                                        ];
                                        // 第 70 轮：初始 status 也是「已打开 …」，和上面第一行重复时只保留一条
                                        let dup_open = k.status.starts_with("已打开 ")
                                            && k.status.contains(&k.file_name());
                                        if !dup_open && !k.status.trim().is_empty() {
                                            v.push((k.status.clone(), theme.colors.text_2));
                                        }
                                        v.push((
                                            "视口由场景数据驱动 · 选中实体可拖动 · 改动实时生效"
                                                .to_owned(),
                                            theme.colors.text_3,
                                        ));
                                        v
                                    };
                                    for (msg, col) in lines {
                                        ui.horizontal(|ui| {
                                            ui.add_space(12.0);
                                            ui.label(
                                                RichText::new(msg)
                                                    .size(12.0)
                                                    .color(col)
                                                    .monospace(),
                                            );
                                        });
                                    }
                                    if let Some(err) = &k.error {
                                        ui.horizontal(|ui| {
                                            ui.add_space(12.0);
                                            ui.label(
                                                RichText::new(format!("[错误] {}", err))
                                                    .size(12.0)
                                                    .color(theme.colors.err)
                                                    .monospace(),
                                            );
                                        });
                                    }
                                } else {
                                let logs: [(&str, Color32, &str); 3] = [
                                    ("信息", theme.colors.text_2, "场景已加载：关卡_01 · 10 个实体"),
                                    (
                                        "警告",
                                        theme.colors.warn,
                                        "材质「地面_草」没有设置贴图，已用默认颜色",
                                    ),
                                    (
                                        "错误",
                                        theme.colors.err,
                                        "player_controller.rs:42 · 找不到组件 PlayerInput    → 点击定位",
                                    ),
                                ];
                                for (lv, col, msg) in logs {
                                    ui.horizontal(|ui| {
                                        ui.add_space(12.0);
                                        ui.label(
                                            RichText::new(format!("[{}]", lv))
                                                .size(11.0)
                                                .color(col)
                                                .monospace(),
                                        );
                                        ui.label(
                                            RichText::new(msg)
                                                .size(12.0)
                                                .color(theme.colors.text_2)
                                                .monospace(),
                                        );
                                    });
                                }
                                }
                            }
                            1 => {
                                if let Some(k) = self.kernel.as_mut() {
                                    // 拖进场景的载荷：松手在视口 / 场景树里 → 内核 SpawnRich 生成实体（.scene → 打开它）
                                    ui.add_space(2.0);
                                    ui.horizontal(|ui| {
                                        ui.add_space(12.0);
                                        ui.label(
                                            RichText::new("贴图 textures/ · PNG")
                                                .size(11.5)
                                                .strong()
                                                .color(theme.colors.text_2),
                                        );
                                        ui.label(
                                            RichText::new(format!("{} 张 · 按住拖进视口 → 生成实体", k.thumbs.asset_textures().len()))
                                                .size(11.0)
                                                .color(theme.colors.text_3),
                                        );
                                    });
                                    ui.horizontal_wrapped(|ui| {
                                        ui.add_space(10.0);
                                        let n_tex = k.thumbs.asset_textures().len();
                                        for i in 0..n_tex {
                                            let (tname, tw, th, tid) = {
                                                let at = &k.thumbs.asset_textures()[i];
                                                (at.name.clone(), at.w, at.h, at.handle.id())
                                            };
                                            let (asset, half, tone) = tex_drop_spec(&tname);
                                            let (rect, resp) = ui.allocate_exact_size(
                                                egui::vec2(64.0, 84.0),
                                                egui::Sense::click_and_drag(),
                                            );
                                            let p = ui.painter_at(rect);
                                            if resp.hovered() || resp.dragged() {
                                                p.rect_filled(rect.shrink(2.0), egui::CornerRadius::same(6), theme.colors.bg_hover);
                                            }
                                            p.image(
                                                tid,
                                                egui::Rect::from_min_size(rect.min + egui::vec2(6.0, 4.0), egui::vec2(52.0, 46.0)),
                                                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                                                egui::Color32::WHITE,
                                            );
                                            p.text(
                                                rect.min + egui::vec2(32.0, 58.0),
                                                egui::Align2::CENTER_CENTER,
                                                &tname,
                                                egui::FontId::proportional(10.5),
                                                theme.colors.text_2,
                                            );
                                            p.text(
                                                rect.min + egui::vec2(32.0, 73.0),
                                                egui::Align2::CENTER_CENTER,
                                                format!("{}×{}", tw, th),
                                                egui::FontId::monospace(10.0),
                                                theme.colors.text_3,
                                            );
                                            let resp = resp.on_hover_text(format!(
                                                "{} · 贴图 {}×{}\n按住拖进 3D 视口（或拖到左侧场景树某一行上）→ 生成实体\n默认材质：{} · 尺寸 {}×{}×{} mm", tname, tw, th, tone, half[0], half[1], half[2]
                                            ));
                                            if resp.drag_started() {
                                                k.res_drag = Some(crate::kernel_scene::ResDrag {
                                                    label: tname.clone(),
                                                    prefix: format!("贴图-{}", tname.trim_end_matches(".png")),
                                                    asset,
                                                    half_mm: half,
                                                    open_scene: None,
                                                    prefab: None,
                                                    prefab_file: None,
                                                });
                                            }
                                        }
                                    });
                                    ui.add_space(6.0);
                                    if let Some(dir) = k.thumbs.assets_dir().map(|d| d.to_path_buf()) {
                                        for (title, folder) in [
                                            ("模型 models/ · 拖进场景 → 模型实体", "models"),
                                            ("场景 scenes/ · 拖进视口 → 打开这个 .scene", "scenes"),
                                            ("动画 animations/", "animations"),
                                        ] {
                                            let Ok(rd) = std::fs::read_dir(dir.join(folder)) else {
                                                continue;
                                            };
                                            let mut files: Vec<(String, u64, std::path::PathBuf)> = rd
                                                .filter_map(|e| e.ok())
                                                .filter_map(|e| {
                                                    let md = e.metadata().ok()?;
                                                    if md.is_file() {
                                                        Some((
                                                            e.file_name().to_string_lossy().into_owned(),
                                                            md.len(),
                                                            e.path(),
                                                        ))
                                                    } else {
                                                        None
                                                    }
                                                })
                                                .collect();
                                            files.sort();
                                            ui.horizontal_wrapped(|ui| {
                                                ui.add_space(12.0);
                                                ui.label(
                                                    RichText::new(title)
                                                        .size(11.0)
                                                        .color(theme.colors.text_3),
                                                );
                                                for (name, size, path) in files {
                                                    let meta = format!("{} · {:.1} KB", name, size as f32 / 1024.0);
                                                    let is_model = folder == "models";
                                                    let is_scene = folder == "scenes";
                                                    if is_model || is_scene {
                                                        let (rect, resp) = ui.allocate_exact_size(
                                                            egui::vec2(meta.len() as f32 * 6.4 + 18.0, 24.0),
                                                            egui::Sense::click_and_drag(),
                                                        );
                                                        let p = ui.painter_at(rect);
                                                        let hot = resp.hovered() || resp.dragged();
                                                        p.rect_filled(
                                                            rect,
                                                            egui::CornerRadius::same(5),
                                                            if hot {
                                                                ui_kit::theme::Colors::alpha(theme.colors.accent, 40)
                                                            } else {
                                                                theme.colors.bg_hover
                                                            },
                                                        );
                                                        p.rect_stroke(
                                                            rect,
                                                            egui::CornerRadius::same(5),
                                                            egui::Stroke::new(
                                                                1.0_f32,
                                                                if hot { theme.colors.accent } else { theme.colors.line },
                                                            ),
                                                            egui::StrokeKind::Inside,
                                                        );
                                                        p.text(
                                                            rect.center(),
                                                            egui::Align2::CENTER_CENTER,
                                                            &meta,
                                                            egui::FontId::monospace(11.0),
                                                            if hot { theme.colors.text_1 } else { theme.colors.text_2 },
                                                        );
                                                        let resp = resp.on_hover_text(if is_model {
                                                            format!("模型 {}\n按住拖进 3D 视口（或拖到场景树某一行上）→ 在场景里生成模型实体（水晶材质）", name)
                                                        } else {
                                                            format!("场景 {}\n按住拖进 3D 视口 → 打开这个 .scene（有未保存改动会先确认）\n也可以点一下直接打开", name)
                                                        });
                                                        if resp.drag_started() {
                                                            if is_scene {
                                                                k.res_drag = Some(crate::kernel_scene::ResDrag {
                                                                    label: name.clone(),
                                                                    prefix: name.clone(),
                                                                    asset: 0,
                                                                    half_mm: [0, 0, 0],
                                                                    open_scene: Some(path.clone()),
                                                                    prefab: None,
                                                                    prefab_file: None,
                                                                });
                                                            } else {
                                                                k.res_drag = Some(crate::kernel_scene::ResDrag {
                                                                    label: name.clone(),
                                                                    prefix: name.trim_end_matches(".glb").to_owned(),
                                                                    asset: 10,
                                                                    half_mm: [300, 700, 300],
                                                                    open_scene: None,
                                                                    prefab: None,
                                                                    prefab_file: None,
                                                                });
                                                            }
                                                        }
                                                        if is_scene && resp.clicked() {
                                                            k.request_open_scene(&path);
                                                        }
                                                    } else {
                                                        ui.label(
                                                            RichText::new(meta)
                                                                .size(11.0)
                                                                .monospace()
                                                                .color(theme.colors.text_2),
                                                        );
                                                    }
                                                }
                                            });
                                        }
                                    }
                                    // 预制体 prefabs/ · 拖进视口或场景树 → 内核 InstantiatePrefab 实例化整棵子树
                                    // 目录签名变了（外面新建 / 改了 / 删了 .prefab）就自动重扫，不用重开场景。
                                    if k.prefabs_dir_changed() {
                                        k.reload_prefabs();
                                    }
                                    ui.add_space(4.0);
                                    ui.horizontal_wrapped(|ui| {
                                        ui.add_space(12.0);
                                        ui.label(
                                            RichText::new("预制体 prefabs/ · 拖进视口/场景树 → 实例化")
                                                .size(11.0)
                                                .color(theme.colors.text_3),
                                        );
                                        if k.prefabs.is_empty() && k.prefab_error.is_none() {
                                            ui.label(
                                                RichText::new("还没有 —— 在场景树右键任一实体「存为预制体…」")
                                                    .size(11.0)
                                                    .color(theme.colors.text_3),
                                            );
                                        }
                                        let n_pf = k.prefabs.len();
                                        for i in 0..n_pf {
                                            let (pname, file, n_ent, n_nested, bytes, pf_clone) = {
                                                let pe = &k.prefabs[i];
                                                let bytes = std::fs::metadata(&pe.path)
                                                    .map(|m| m.len())
                                                    .unwrap_or(0);
                                                (
                                                    pe.name.clone(),
                                                    pe.file.clone(),
                                                    pe.entities,
                                                    pe.nested,
                                                    bytes,
                                                    pe.prefab.clone(),
                                                )
                                            };
                                            let meta = if n_nested > 0 {
                                                format!(
                                                    "{} · {} 实体 · 含{}嵌套 · {:.1} KB",
                                                    pname,
                                                    n_ent,
                                                    n_nested,
                                                    bytes as f32 / 1024.0
                                                )
                                            } else {
                                                format!(
                                                    "{} · {} 实体 · {:.1} KB",
                                                    pname,
                                                    n_ent,
                                                    bytes as f32 / 1024.0
                                                )
                                            };
                                            let chip_w = meta
                                                .chars()
                                                .map(|c| if c.is_ascii() { 6.4 } else { 11.2 })
                                                .sum::<f32>()
                                                + 18.0;
                                            let (rect, resp) = ui.allocate_exact_size(
                                                egui::vec2(chip_w, 24.0),
                                                egui::Sense::click_and_drag(),
                                            );
                                            let p = ui.painter_at(rect);
                                            let hot = resp.hovered() || resp.dragged();
                                            p.rect_filled(
                                                rect,
                                                egui::CornerRadius::same(5),
                                                if hot {
                                                    ui_kit::theme::Colors::alpha(theme.colors.accent, 40)
                                                } else {
                                                    theme.colors.bg_hover
                                                },
                                            );
                                            p.rect_stroke(
                                                rect,
                                                egui::CornerRadius::same(5),
                                                egui::Stroke::new(
                                                    1.0_f32,
                                                    if hot { theme.colors.accent } else { theme.colors.line },
                                                ),
                                                egui::StrokeKind::Inside,
                                            );
                                            p.text(
                                                rect.center(),
                                                egui::Align2::CENTER_CENTER,
                                                &meta,
                                                egui::FontId::monospace(11.0),
                                                if hot { theme.colors.text_1 } else { theme.colors.text_2 },
                                            );
                                            let resp = resp.on_hover_text(format!(
                                                "预制体 {} · 名字「{}」· {} 个实体（含子孙）{}\n按住拖进 3D 视口（落点 = 根位置）或拖到场景树某一行上（挂成它的子件）→ 实例化 · 1 步撤销\n右键实例可「从预制体刷新实例 / 还原覆写 / 应用覆写回模板」",
                                                file,
                                                pname,
                                                n_ent,
                                                if n_nested > 0 {
                                                    format!(" · 含 {n_nested} 个嵌套实例（刷新外层时一并刷新）")
                                                } else {
                                                    String::new()
                                                }
                                            ));
                                            if resp.drag_started() {
                                                k.res_drag = Some(crate::kernel_scene::ResDrag {
                                                    label: format!("预制体 · {}", pname),
                                                    prefix: pname.clone(),
                                                    asset: 0,
                                                    half_mm: [0, 0, 0],
                                                    open_scene: None,
                                                    prefab: Some(pf_clone),
                                                    prefab_file: Some(file.clone()),
                                                });
                                            }
                                        }
                                    });
                                    if let Some(pe) = &k.prefab_error {
                                        ui.horizontal_wrapped(|ui| {
                                            ui.add_space(12.0);
                                            ui.label(
                                                RichText::new(format!("[预制体读取失败] {}", pe))
                                                    .size(11.0)
                                                    .color(theme.colors.err),
                                            );
                                        });
                                    }
                                    // v0.78.0：外部素材库（拖进窗口登记的文件夹 / 素材包）—— 一行摘要，点右栏 📁 页管理
                                    if !self.asset_libs.is_empty() {
                                        ui.add_space(6.0);
                                        ui.horizontal_wrapped(|ui| {
                                            ui.add_space(12.0);
                                            ui.label(
                                                RichText::new(format!(
                                                    "外部素材库 {} 个（右栏 📁 管理 · 拖文件夹/文件进窗口登记）",
                                                    self.asset_libs.len()
                                                ))
                                                .size(11.0)
                                                .color(theme.colors.text_3),
                                            );
                                            for lib in &self.asset_libs {
                                                let meta = if lib.error.is_empty() {
                                                    format!(
                                                        "{} · {} 文件 · {:.1} MB",
                                                        lib.name,
                                                        lib.total_files,
                                                        lib.total_bytes as f32 / (1024.0 * 1024.0)
                                                    )
                                                } else {
                                                    format!("{} · 路径失效", lib.name)
                                                };
                                                ui.label(
                                                    RichText::new(meta)
                                                        .size(11.0)
                                                        .monospace()
                                                        .color(if lib.error.is_empty() {
                                                            theme.colors.text_2
                                                        } else {
                                                            theme.colors.warn
                                                        }),
                                                )
                                                .on_hover_text(format!(
                                                    "{}\n{}",
                                                    lib.path,
                                                    if lib.error.is_empty() {
                                                        lib.summary()
                                                    } else {
                                                        lib.error.clone()
                                                    }
                                                ));
                                            }
                                        });
                                    } else {
                                        ui.add_space(6.0);
                                        ui.horizontal_wrapped(|ui| {
                                            ui.add_space(12.0);
                                            crate::insp_pages::libraries_hint(ui, theme);
                                        });
                                    }
                                    if let Some(d) = &k.res_drag {
                                        ui.horizontal(|ui| {
                                            ui.add_space(12.0);
                                            ui.label(
                                                RichText::new(if d.prefab.is_some() {
                                                    "正在拖预制体 → 松手在 3D 视口里（落点 = 根位置）或左侧场景树某一行上（挂成子件）→ 实例化"
                                                } else {
                                                    "正在拖资源 → 松手在 3D 视口里任意位置（或左侧场景树某一行上）落点生成"
                                                })
                                                .size(11.0)
                                                .color(theme.colors.accent),
                                            );
                                        });
                                    }
                                } else {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.add_space(8.0);
                                        for (name, col) in [
                                            ("player.glb", theme.colors.accent),
                                            ("ground.glb", Color32::from_rgb(0x6F, 0x8F, 0x7A)),
                                            ("fire.effect", Color32::from_rgb(0xFF, 0x9A, 0x4D)),
                                            ("hero.png", Color32::from_rgb(0xD9, 0xB3, 0x82)),
                                            ("player_controller.rs", theme.colors.text_2),
                                            ("main.scene", theme.colors.warn),
                                        ] {
                                            asset_tile(ui, theme, name, col);
                                        }
                                    });
                                }
                            }
                            2 => {
                                if let Some(_k) = &self.kernel {
                                    let mut open_now = false;
                                    if let Some(proj) = &self.anim_proj {
                                        let (n_clips, n_tracks, n_keys) = proj.kernel_totals();
                                        ui.horizontal(|ui| {
                                            ui.add_space(12.0);
                                            ui.label(
                                                RichText::new(format!(
                                                    "工程动画资产 assets/animations/studio_sequence.motion.json · {:.1} KB · {} 剪辑 / {} 轨 / {} 键", proj.bytes as f32 / 1024.0, n_clips, n_tracks, n_keys
                                                ))
                                                .size(12.0)
                                                .color(theme.colors.text_2),
                                            );
                                        });
                                        // 每条真实轨一行（数据全部来自磁盘资产 + trit-anim 内核剪辑）
                                        for tr in &proj.tracks {
                                            let detail = if let Some(t) = &tr.transform {
                                                format!(
                                                    "{} 键 · {:.2}–{:.2} s · {} 轨 {} 键{} → 动作库「{}」",
                                                    t.keys.len(),
                                                    t.start_s,
                                                    t.start_s + t.duration_s,
                                                    t.track_count(),
                                                    t.keyframe_count(),
                                                    if t.validated() { " · 校验通过" } else { " · 校验失败" },
                                                    crate::anim_project::EDITOR_CLIP_NAME
                                                )
                                            } else if let Some(c) = &tr.camera {
                                                format!(
                                                    "{} 键 · {:.2}–{:.2} s · {} 轨 {} 键{}",
                                                    c.keys.len(),
                                                    c.start_s,
                                                    c.start_s + c.duration_s,
                                                    c.track_count(),
                                                    c.keyframe_count(),
                                                    if c.validated() { " · 校验通过" } else { " · 校验失败" }
                                                )
                                            } else if !tr.skeleton.is_empty() {
                                                let segs: Vec<String> = tr
                                                    .skeleton
                                                    .iter()
                                                    .map(|s| format!("{:.1}–{:.1}s", s.start_s, s.start_s + s.duration_s))
                                                    .collect();
                                                format!(
                                                    "{} 片段（{}）· clip {} · 源 {:.1} s（GPU 蒙皮在游戏窗口播）",
                                                    tr.skeleton.len(),
                                                    segs.join(" / "),
                                                    tr.skeleton[0].clip_name,
                                                    tr.skeleton[0].source_duration_s
                                                )
                                            } else {
                                                String::new()
                                            };
                                            ui.horizontal_wrapped(|ui| {
                                                ui.add_space(12.0);
                                                ui.label(
                                                    RichText::new(format!("{} · {}", tr.name, tr.kind))
                                                        .size(11.5)
                                                        .strong()
                                                        .color(theme.colors.text_1),
                                                );
                                                ui.label(
                                                    RichText::new(detail)
                                                        .size(11.0)
                                                        .monospace()
                                                        .color(theme.colors.text_3),
                                                );
                                            });
                                        }
                                        ui.add_space(4.0);
                                        ui.horizontal(|ui| {
                                            ui.add_space(12.0);
                                            if w::chip(ui, theme, "在动画工作区打开「主角移动/弹跳」", false).clicked() {
                                                open_now = true;
                                            }
                                            if let Some(e) = proj.errors.first() {
                                                ui.label(RichText::new(format!("⚠ {e}")).size(11.0).color(theme.colors.warn));
                                            }
                                        });
                                    } else {
                                        ui.horizontal(|ui| {
                                            ui.add_space(12.0);
                                            ui.label(
                                                RichText::new("没有读到工程动画资产 assets/animations/studio_sequence.motion.json")
                                                    .size(12.0)
                                                    .color(theme.colors.warn),
                                            );
                                        });
                                    }
                                    if open_now {
                                        self.open_anim_project_clip();
                                    }
                                } else {
                                let go = w::empty_steps(
                                    ui,
                                    theme,
                                    "尚无动画轨道",
                                    &[
                                        "给实体添加「动画播放器」组件",
                                        "切到「动画」工作区，选一个动作",
                                        "在时间轴上打关键帧，这里同步显示",
                                    ],
                                    "去动画工作区",
                                );
                                if go {
                                    self.workspace = crate::app::Workspace::Anim;
                                }
                                }
                            }
                            3 => {
                                let steps = [
                                    "移动 玩家 → (1.25, 0.00, -0.75)",
                                    "重命名 灯光 → 主光",
                                    "添加组件「网格渲染器」→ 玩家",
                                    "框选 2 个实体",
                                    "打开场景 关卡_01",
                                ];
                                for (i, s) in steps.iter().enumerate() {
                                    let sel = i == self.scene.history_idx;
                                    if ui
                                        .selectable_label(
                                            sel,
                                            RichText::new(*s).size(12.0).color(if sel {
                                                theme.colors.text_1
                                            } else {
                                                theme.colors.text_2
                                            }),
                                        )
                                        .clicked()
                                    {
                                        self.scene.history_idx = i;
                                    }
                                }
                            }
                            4 => {
                                // 事件：直接读内核 trit-scene 的 SceneEvent 队列（每次 apply 成功发一条）
                                if let Some(k) = &self.kernel {
                                    let scene = k.doc.scene();
                                    let evs = scene.events();
                                    let (mut n_sp, mut n_de, mut n_re, mut n_set, mut n_rm) =
                                        (0usize, 0usize, 0usize, 0usize, 0usize);
                                    for e in &evs {
                                        match e {
                                            trit_scene::SceneEvent::Spawned { .. } => n_sp += 1,
                                            trit_scene::SceneEvent::Despawned { .. } => n_de += 1,
                                            trit_scene::SceneEvent::Reparented { .. } => n_re += 1,
                                            trit_scene::SceneEvent::ComponentSet { .. } => n_set += 1,
                                            trit_scene::SceneEvent::ComponentRemoved { .. } => n_rm += 1,
                                        }
                                    }
                                    ui.horizontal(|ui| {
                                        ui.add_space(12.0);
                                        ui.label(
                                            RichText::new(format!(
                                                "场景事件 · {} 条（新增 {} · 删除 {} · 改父子 {} · 改组件 {} · 移除组件 {}）· 丢弃 {}",
                                                evs.len(),
                                                n_sp,
                                                n_de,
                                                n_re,
                                                n_set,
                                                n_rm,
                                                scene.dropped_events()
                                            ))
                                            .size(11.5)
                                            .color(theme.colors.text_2),
                                        );
                                    });
                                    ui.horizontal(|ui| {
                                        ui.add_space(12.0);
                                        ui.label(w::dim(
                                            theme,
                                            "场景里每次新增 / 删除 / 改父子 / 改组件 / 移除组件都会记一条事件，最新在最上面（显示最近 120 条）",
                                        ));
                                    });
                                    ui.add_space(2.0);
                                    for e in evs.iter().rev().take(120) {
                                        let (kind, col) = match e {
                                            trit_scene::SceneEvent::Spawned { .. } => {
                                                ("新增", theme.colors.running)
                                            }
                                            trit_scene::SceneEvent::Despawned { .. } => {
                                                ("删除", theme.colors.err)
                                            }
                                            trit_scene::SceneEvent::Reparented { .. } => {
                                                ("改父子", theme.colors.accent)
                                            }
                                            trit_scene::SceneEvent::ComponentSet { .. } => {
                                                ("改组件", theme.colors.text_2)
                                            }
                                            trit_scene::SceneEvent::ComponentRemoved { .. } => {
                                                ("移除组件", theme.colors.warn)
                                            }
                                        };
                                        let ent = e.entity();
                                        let ename = scene.name(ent).unwrap_or("—").to_owned();
                                        let detail = match e {
                                            trit_scene::SceneEvent::Spawned { .. } => {
                                                format!("#{ent} {ename}")
                                            }
                                            trit_scene::SceneEvent::Despawned { .. } => {
                                                format!("#{ent}")
                                            }
                                            trit_scene::SceneEvent::Reparented {
                                                old_parent,
                                                new_parent,
                                                ..
                                            } => {
                                                let f = |p: Option<trit_scene::EntityId>| match p {
                                                    Some(x) => format!("#{x}"),
                                                    None => "根".to_owned(),
                                                };
                                                format!("#{ent} {} → {}", f(*old_parent), f(*new_parent))
                                            }
                                            trit_scene::SceneEvent::ComponentSet { component, .. } => {
                                                format!("#{ent} {ename} · {}", comp_display(component.as_str()))
                                            }
                                            trit_scene::SceneEvent::ComponentRemoved { component, .. } => {
                                                format!("#{ent} {ename} · {}", comp_display(component.as_str()))
                                            }
                                        };
                                        ui.horizontal(|ui| {
                                            ui.add_space(12.0);
                                            ui.label(
                                                RichText::new(format!("{kind:<18}"))
                                                    .size(11.0)
                                                    .monospace()
                                                    .color(col),
                                            );
                                            ui.label(
                                                RichText::new(detail)
                                                    .size(11.5)
                                                    .monospace()
                                                    .color(theme.colors.text_2),
                                            );
                                        });
                                    }
                                } else {
                                    ui.horizontal(|ui| {
                                        ui.add_space(12.0);
                                        ui.label(w::dim(theme, "当前没有场景事件（未连接到场景）"));
                                    });
                                }
                            }
                            _ => {
                                ui.horizontal(|ui| {
                                    ui.add_space(12.0);
                                    ui.label(w::body_small(
                                        theme,
                                        format!(
                                            "FPS {:.0} ｜ 帧时间 {:.1} ms ｜ 实体 {} ｜ 绘制：实时预览",
                                            self.fps,
                                            1000.0 / self.fps.max(1.0),
                                            self.kernel
                                                .as_ref()
                                                .map(|k| k.entity_count())
                                                .unwrap_or(self.scene.entities.len())
                                        ),
                                    ));
                                });
                            }
                        }
                    });
            });
    }

    // ── 左：场景树 ──────────────────────────────────────────────
    fn scene_left_panel(&mut self, ctx: &egui::Context, theme: &Theme) {
        let mut click: Option<usize> = None;
        let mut pending: Option<String> = None;
        let mut ctx_hit: Option<(usize, egui::Pos2)> = None;
        egui::SidePanel::left("scene_tree")
            .resizable(true)
            .default_width(260.0)
            .width_range(210.0..=360.0)
            .frame(Frame::NONE)
            .show(ctx, |ui| {
                let full = ui.max_rect();
                w::paint_panel_bg(ui, theme);
                ui.painter().vline(
                    full.right() - 0.5,
                    full.y_range(),
                    Stroke::new(1.0_f32, theme.colors.line),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new("场景树")
                            .size(13.0)
                            .strong()
                            .color(theme.colors.text_1),
                    );
                    ui.label(
                        RichText::new(format!("{}", self.scene.entities.len()))
                            .size(11.0)
                            .color(theme.colors.text_3),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(8.0);
                        if ui
                            .add(Button::new(RichText::new("＋").size(13.0)))
                            .on_hover_text("添加实体")
                            .clicked()
                        {
                            pending = Some("已添加「新实体」".into());
                        }
                    });
                });
                ui.horizontal(|ui| {
                    ui.add_space(10.0);
                    ui.scope(|ui| {
                        ui.set_width((ui.available_width() - 10.0).max(60.0));
                        w::search_edit(ui, theme, &mut self.scene.search, "搜索实体…");
                    });
                });
                ui.add_space(4.0);

                let q = self.scene.search.to_lowercase();
                let mut shown = 0usize;
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        for i in 0..self.scene.entities.len() {
                            let e = &self.scene.entities[i];
                            if !q.is_empty() && !e.name.to_lowercase().contains(&q) {
                                continue;
                            }
                            shown += 1;
                            let selected = i == self.scene.selected;
                            let (rect, resp) = w::row_frame(ui, theme, selected, false, 24.0);
                            let mut cu = w::row_child(ui, rect, 12.0, 10.0);
                            cu.add_space(e.depth as f32 * 14.0);
                            cu.label(
                                RichText::new(if e.visible { "◉" } else { "○" })
                                    .size(10.0)
                                    .color(if e.visible {
                                        theme.colors.text_2
                                    } else {
                                        theme.colors.text_3
                                    }),
                            );
                            cu.label(
                                RichText::new("■")
                                    .size(8.0)
                                    .color(kind_color(e.kind, theme)),
                            );
                            cu.label(RichText::new(e.name).size(12.0).color(if selected {
                                theme.colors.text_1
                            } else {
                                theme.colors.text_2
                            }));
                            if e.locked {
                                cu.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.label(RichText::new("锁定").size(11.0).color(theme.colors.text_3));
                                });
                            }
                            if resp.clicked() {
                                click = Some(i);
                            }
                            if resp.secondary_clicked() {
                                ctx_hit = Some((
                                    i,
                                    resp.interact_pointer_pos()
                                        .unwrap_or_else(|| resp.rect.center()),
                                ));
                            }
                        }
                        if shown == 0 {
                            ui.add_space(10.0);
                            let cleared = w::empty_steps(
                                ui,
                                theme,
                                "没有匹配的实体",
                                &[
                                    "换个关键词，或清空搜索框",
                                    "右键实体可聚焦 / 重命名",
                                ],
                                "清空搜索",
                            );
                            if cleared {
                                self.scene.search.clear();
                            }
                        }
                    });
                if let Some((i, pos)) = ctx_hit {
                    use crate::cmd::{Cmd, CtxItem, Exec};
                    // 右键先指向：把该实体选中，再弹菜单（菜单里的「聚焦 F」就作用在它身上）
                    click = Some(i);
                    let name = self.scene.entities[i].name;
                    let items = vec![
                        CtxItem::new("聚焦此实体（视口居中）", Exec::Cmd(Cmd::SceneFocus)).key("F"),
                        CtxItem::new("进入动画工作区编辑动作", Exec::Cmd(Cmd::Ws(crate::app::Workspace::Anim))),
                        CtxItem::new("切到特效工作区", Exec::Cmd(Cmd::Ws(crate::app::Workspace::Vfx))),
                    ];
                    self.ctx_menu.open_at(pos, format!("实体 · {}", name), items);
                }
            });
        if let Some(i) = click {
            self.scene.selected = i;
        }
        if let Some(m) = pending {
            self.toast(m);
        }
    }

    // ── 右：检视器 ──────────────────────────────────────────────
    fn scene_right_panel(&mut self, ctx: &egui::Context, theme: &Theme) {
        let mut pending: Option<String> = None;
        let (wmin, wdef, wmax) = crate::insp_pages::right_panel_widths(ctx);
        egui::SidePanel::right("scene_inspector_v78b")
            .resizable(true)
            .default_width(wdef)
            .width_range(wmin..=wmax)
            .frame(Frame::NONE)
            .show(ctx, |ui| {
                ui.set_min_width(ui.available_width()); // 撑满面板宽度，否则 egui 会把记忆宽度塌到 min
                let full = ui.max_rect();
                w::paint_panel_bg(ui, theme);
                ui.painter().vline(
                    full.left() + 0.5,
                    full.y_range(),
                    Stroke::new(1.0_f32, theme.colors.line),
                );
                // v0.78.0：Blender 风格右栏 —— 左侧图标页签竖栏 + 底部「＋」自定义页
                ui_kit::inspector::follow_selection(&mut self.inspector, 0, self.scene.selected);
                let tabs = crate::insp_pages::SCENE_TABS;
                ui_kit::inspector::rail(ui, theme, &mut self.inspector, 0, &tabs, full);
                let crect = ui_kit::inspector::content_rect(full);
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(crect)
                        .layout(Layout::top_down(Align::Min)),
                );
                let ui = &mut child;
                match crate::insp_pages::page_of(&self.inspector, 0, tabs.len()) {
                    ui_kit::inspector::Page::Builtin(0) => {
                        let scene = &mut self.scene;
                        let name = scene.entities[scene.selected].name;
                        let sub = format!("实体 #{:02} · 游戏对象", scene.selected);
                        let mut pin = self.inspector.pinned;
                        ui_kit::inspector::header(ui, theme, name, &sub, &mut pin);
                        self.inspector.pinned = pin;
                        ui.horizontal(|ui| {
                            ui.add_space(10.0);
                            ui.scope(|ui| {
                                ui.set_width((ui.available_width() - 10.0).max(60.0));
                                w::search_edit(ui, theme, &mut scene.insp_search, "搜索属性…");
                            });
                        });
                        ui.add_space(2.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.add_space(10.0);
                            ui.checkbox(
                                &mut scene.modified_only,
                                RichText::new("只显示已改").size(11.0).color(theme.colors.text_2),
                            );
                            ui.checkbox(
                                &mut scene.advanced,
                                RichText::new("高级参数").size(11.0).color(theme.colors.text_2),
                            );
                        });
                        ui.add_space(2.0);
                        let q = scene.insp_search.trim().to_lowercase();
                        let hit = |terms: &[&str]| {
                            q.is_empty()
                                || terms.iter().any(|t| t.to_lowercase().contains(q.as_str()))
                        };
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.add_space(12.0);
                            ui.vertical(|ui| {
                                ui.set_width((ui.available_width() - 12.0).max(100.0));

                                let mut shown = 0usize;
                                if hit(&["transform", "位置", "旋转", "缩放", "变换"]) {
                                    shown += 1;
                                    let mut en = true;
                                    w::component_card(ui, theme, "Transform", &mut en, |ui| {
                                        w::vec3_row(ui, theme, "位置", &mut scene.pos);
                                        w::vec3_row(ui, theme, "旋转", &mut scene.rot);
                                        w::vec3_row(ui, theme, "缩放", &mut scene.scale);
                                    });
                                }

                                let kind = scene.entities[scene.selected].kind;
                                match kind {
                                    EntityKind::Player => {
                                        if hit(&["玩家", "控制器", "速度", "跳跃"]) {
                                            shown += 1;
                                            let mut en = true;
                                            w::component_card(ui, theme, "玩家控制器", &mut en, |ui| {
                                                ui.horizontal(|ui| {
                                                    w::prop_label(ui, theme, "移动速度", 64.0);
                                                    w::drag_value(ui, &mut scene.speed, 0.05, 64.0);
                                                    ui.label(w::dim(theme, "m/s"));
                                                });
                                                ui.horizontal(|ui| {
                                                    w::prop_label(ui, theme, "跳跃力度", 64.0);
                                                    w::drag_value(ui, &mut scene.jump, 0.05, 64.0);
                                                    ui.label(w::dim(theme, "m/s"));
                                                });
                                            });
                                        }
                                        if hit(&["网格", "渲染", "player"]) {
                                            shown += 1;
                                            let mut en2 = true;
                                            w::component_card(ui, theme, "网格渲染器", &mut en2, |ui| {
                                                ui.horizontal(|ui| {
                                                    w::prop_label(ui, theme, "网格", 64.0);
                                                    ui.label(w::body_small(theme, "player_capsule.glb"));
                                                });
                                            });
                                        }
                                    }
                                    EntityKind::Camera => {
                                        if hit(&["摄像机", "视野", "fov", "镜头"]) {
                                            shown += 1;
                                            let mut en = true;
                                            w::component_card(ui, theme, "摄像机", &mut en, |ui| {
                                                ui.horizontal(|ui| {
                                                    w::prop_label(ui, theme, "视野 FOV", 64.0);
                                                    w::drag_value(ui, &mut scene.fov, 0.2, 64.0);
                                                    ui.label(w::dim(theme, "°"));
                                                });
                                                ui.checkbox(
                                                    &mut scene.main_cam,
                                                    RichText::new("主摄像机").size(12.0).color(theme.colors.text_2),
                                                );
                                            });
                                        }
                                    }
                                    EntityKind::Effect => {
                                        if hit(&["特效", "资源", "循环"]) {
                                            shown += 1;
                                            let mut en = true;
                                            w::component_card(ui, theme, "特效实例", &mut en, |ui| {
                                                ui.horizontal(|ui| {
                                                    w::prop_label(ui, theme, "资源", 64.0);
                                                    ui.label(w::body_small(theme, "fire.effect"));
                                                });
                                                ui.checkbox(
                                                    &mut scene.fx_loop,
                                                    RichText::new("循环播放").size(12.0).color(theme.colors.text_2),
                                                );
                                            });
                                        }
                                    }
                                    EntityKind::Light => {
                                        if hit(&["灯光", "强度", "颜色", "光"]) {
                                            shown += 1;
                                            let mut en = true;
                                            w::component_card(ui, theme, "灯光", &mut en, |ui| {
                                                ui.horizontal(|ui| {
                                                    w::prop_label(ui, theme, "强度", 64.0);
                                                    w::drag_value(ui, &mut scene.light_intensity, 0.05, 64.0);
                                                });
                                                ui.horizontal(|ui| {
                                                    w::prop_label(ui, theme, "颜色", 64.0);
                                                    ui.label(w::body_small(theme, "暖白  #FFE2B8"));
                                                });
                                            });
                                        }
                                    }
                                    EntityKind::Enemy => {
                                        if hit(&["敌人", "生命", "hp"]) {
                                            shown += 1;
                                            let mut en = true;
                                            w::component_card(ui, theme, "敌人", &mut en, |ui| {
                                                ui.horizontal(|ui| {
                                                    w::prop_label(ui, theme, "生命值", 64.0);
                                                    w::drag_value(ui, &mut scene.hp, 0.5, 64.0);
                                                });
                                            });
                                        }
                                    }
                                    EntityKind::Ground => {
                                        if hit(&["网格", "渲染", "材质", "地面"]) {
                                            shown += 1;
                                            let mut en = true;
                                            w::component_card(ui, theme, "网格渲染器", &mut en, |ui| {
                                                ui.horizontal(|ui| {
                                                    w::prop_label(ui, theme, "材质", 64.0);
                                                    ui.label(w::body_small(theme, "ground_grass"));
                                                });
                                            });
                                        }
                                    }
                                    EntityKind::Weapon => {
                                        if hit(&["网格", "渲染", "武器", "sword"]) {
                                            shown += 1;
                                            let mut en = true;
                                            w::component_card(ui, theme, "网格渲染器", &mut en, |ui| {
                                                ui.horizontal(|ui| {
                                                    w::prop_label(ui, theme, "网格", 64.0);
                                                    ui.label(w::body_small(theme, "sword.glb"));
                                                });
                                            });
                                        }
                                    }
                                    EntityKind::None => {}
                                }

                                if scene.advanced {
                                    if hit(&["渲染", "高级", "阴影", "渲染层"]) {
                                        shown += 1;
                                        let mut en = true;
                                        w::component_card(ui, theme, "渲染 · 高级", &mut en, |ui| {
                                            ui.checkbox(
                                                &mut scene.cast_shadow,
                                                RichText::new("投射阴影").size(12.0).color(theme.colors.text_2),
                                            );
                                            ui.horizontal(|ui| {
                                                w::prop_label(ui, theme, "渲染层", 64.0);
                                                ui.label(w::body_small(theme, "Default"));
                                            });
                                        });
                                    }
                                }
                                if !q.is_empty() && shown == 0 {
                                    w::empty_hint(
                                        ui,
                                        theme,
                                        &format!("没有匹配「{}」的属性", scene.insp_search.trim()),
                                        "换个词：位置 / 旋转 / 缩放 / 速度 / 摄像机 / 灯光 / 敌人…",
                                    );
                                }

                                ui.add_space(2.0);
                                ui.menu_button(
                                    RichText::new("＋ 添加组件")
                                        .size(12.0)
                                        .color(theme.colors.accent),
                                    |ui| {
                                        ui.label(w::dim(theme, "按意图分类 · 不用记组件名"));
                                        ui.add_space(2.0);
                                        let items = [
                                            ("动", "让它会动", "运动组件"),
                                            ("重", "让它受重力", "刚体 · 重力"),
                                            ("撞", "让它能被撞", "碰撞体"),
                                            ("镜", "让镜头跟着它", "跟随镜头"),
                                            ("声", "让它发声", "音频源"),
                                            ("光", "让它发光", "发光材质"),
                                        ];
                                        for (tag, intent, comp) in items {
                                            if ui
                                                .button(format!(
                                                    "  {}    {}    ·  {}",
                                                    tag, intent, comp
                                                ))
                                                .clicked()
                                            {
                                                pending = Some(format!(
                                                    "已添加「{}」→ {}",
                                                    comp,
                                                    scene.entities[scene.selected].name
                                                ));
                                                ui.close_menu();
                                            }
                                        }
                                    },
                                );
                                ui.add_space(12.0);
                            });
                        });
                    });
                    }
                    ui_kit::inspector::Page::Builtin(1) => self.rules_page(ui, theme),
                    ui_kit::inspector::Page::Builtin(2) => self.map_gen_page(ui, theme),
                    ui_kit::inspector::Page::Builtin(4) => crate::insp_pages::draw_render_page_temp(ui, theme),
                    ui_kit::inspector::Page::Builtin(_) => self.libraries_page(ui, theme),
                    ui_kit::inspector::Page::Custom(ci) => {
                        ui_kit::inspector::custom_page(ui, theme, &mut self.inspector, 0, ci);
                    }
                }
            });
        if let Some(m) = pending {
            self.toast(m);
        }
    }

    // ── 中：场景标签条 + 视口 + 悬浮工具条 ──────────────────────
    fn scene_center(&mut self, ctx: &egui::Context, theme: &Theme) {
        egui::CentralPanel::default()
            .frame(Frame::NONE)
            .show(ctx, |ui| {
                let full = ui.max_rect();
                w::paint_canvas_bg(ui, theme);
                // 按住 Ctrl 临时吸附（真实编辑器里是 hold-to-snap；这里和工具条开关叠加）
                let ctrl_snap = ui.input(|i| i.modifiers.ctrl);
                let eff_snap = self.scene.snap || ctrl_snap;

                if self.zen {
                    let vp = full;
                    paint::scene_viewport(
                        &ui.painter_at(vp),
                        vp,
                        theme,
                        self.running,
                        eff_snap,
                    );
                    ui.painter().text(
                        vp.left_top() + egui::vec2(14.0, 12.0),
                        Align2::LEFT_TOP,
                        "专注模式 · Tab 退出",
                        FontId::proportional(11.0),
                        theme.colors.text_3,
                    );
                    return;
                }

                // 场景标签页
                ui.allocate_ui_with_layout(
                    egui::vec2(full.width(), 30.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.add_space(8.0);
                        for (i, name) in ["关卡_01", "测试场景"].iter().enumerate() {
                            let sel = self.scene.scene_tab == i;
                            let label = format!("{}   ×", name);
                            if w::chip(ui, theme, &label, sel).clicked() {
                                self.scene.scene_tab = i;
                            }
                        }
                        if ui
                            .add(Button::new(RichText::new("＋").size(12.0)))
                            .on_hover_text("新建场景")
                            .clicked()
                        {
                            self.toast("新建场景");
                        }
                    },
                );

                let vp = ui.available_rect_before_wrap();
                let _ = ui.allocate_rect(vp, Sense::hover());
                paint::scene_viewport(
                    &ui.painter_at(vp),
                    vp,
                    theme,
                    self.running,
                    eff_snap,
                );

                {
                    let p = ui.painter_at(vp);
                    let mode = if self.scene.two_d {
                        "正交 · 2D"
                    } else {
                        "透视 · 3D"
                    };
                    p.text(
                        vp.left_top() + egui::vec2(14.0, 12.0),
                        Align2::LEFT_TOP,
                        mode,
                        FontId::proportional(11.0),
                        theme.colors.text_2,
                    );
                    if eff_snap {
                        p.text(
                            vp.left_top() + egui::vec2(14.0, 28.0),
                            Align2::LEFT_TOP,
                            if self.scene.snap {
                                "吸附：0.25 m / 15°"
                            } else {
                                "吸附（按住 Ctrl）：0.25 m / 15°"
                            },
                            FontId::proportional(11.0),
                            theme.colors.text_3,
                        );
                    }
                    p.text(
                        vp.left_bottom() + egui::vec2(14.0, -10.0),
                        Align2::LEFT_BOTTOM,
                        "W 移动 · E 旋转 · R 缩放 · Q 选择 · F 聚焦 · 按住 Ctrl 吸附",
                        FontId::proportional(11.0),
                        theme.colors.text_3,
                    );
                }

                // 视口内悬浮工具条（玻璃白名单）
                let mut tool = self.scene.tool;
                let mut toggle_local = false;
                let mut toggle_snap = false;
                let mut toggle_2d = false;
                let (local_space, snap, two_d) = (
                    self.scene.local_space,
                    self.scene.snap,
                    self.scene.two_d,
                );
                {
                    let mut tb = ui.new_child(
                        UiBuilder::new()
                            .max_rect(vp.shrink(8.0))
                            .layout(Layout::right_to_left(Align::TOP)),
                    );
                    ui_kit::glass::glass_show(&mut tb, theme, ui_kit::glass::glass_bar_frame(theme), |ui| {
                        // tb 的布局是 right_to_left：先加的控件在最右边。
                        // 所以按「从右往左」的顺序加，屏幕上从左到右就是：选择 移动 旋转 缩放 | 世界 吸附 3D
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            if w::chip(ui, theme, if two_d { "2D" } else { "3D" }, two_d)
                                .clicked()
                            {
                                toggle_2d = true;
                            }
                            if w::chip(ui, theme, "吸附", snap || ctrl_snap).clicked() {
                                toggle_snap = true;
                            }
                            if w::chip(
                                ui,
                                theme,
                                if local_space { "局部" } else { "世界" },
                                false,
                            )
                            .clicked()
                            {
                                toggle_local = true;
                            }
                            ui.separator();
                            for (ti, label) in [(3usize, "缩放"), (2, "旋转"), (1, "移动"), (0, "选择")] {
                                if w::chip(ui, theme, label, tool == ti)
                                    .on_hover_text(crate::cmd::tip(crate::cmd::Cmd::Tool(ti)))
                                    .clicked()
                                {
                                    tool = ti;
                                }
                            }
                        });
                    });
                }
                self.scene.tool = tool;
                if toggle_local {
                    self.scene.local_space = !self.scene.local_space;
                }
                if toggle_snap {
                    self.scene.snap = !self.scene.snap;
                }
                if toggle_2d {
                    self.scene.two_d = !self.scene.two_d;
                }
            });
    }
}