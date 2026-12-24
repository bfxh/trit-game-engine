//! 第六轮：模态对话框 —— ①未保存确认（打开 / 载入示例 / 退出 / 关窗）②另存为（路径输入）。
//! 第十一轮：③导入 glTF 骨架（路径输入；导入成功后切到动画工作区并展开骨骼树）。
//!
//! 两层叠法：全屏暗幕 Area（Order::Foreground，吃掉点击）+ 居中玻璃面板 Area（Order::Tooltip）。
//! 弹窗开着时 `cmd::handle_keys` 直接让路，Esc / Enter 由本模块自己消费。

use crate::app::{EditorApp, Workspace};
use crate::persist;
use eframe::egui::{
    self, Align, Align2, Button, Color32, Context, CornerRadius, FontFamily, FontId, Key, Layout,
    Margin, Modifiers, RichText, Sense, TextEdit, Ui,
};
use ui_kit::theme::Theme;
use ui_kit::widgets as w;

/// 「有未保存改动时想干什么」——确认弹窗据此换按钮文案，确认后走同一条执行路径。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PendingAction {
    Open,
    LoadDemo,
    Quit,
}

impl PendingAction {
    /// 「要先保存，再 ___ 吗？」里的动词
    fn verb(self) -> &'static str {
        match self {
            PendingAction::Open => "重新打开磁盘上的工程",
            PendingAction::LoadDemo => "载入示例工程",
            PendingAction::Quit => "退出编辑器",
        }
    }
    /// 主按钮（accent）
    pub fn save_label(self) -> &'static str {
        match self {
            PendingAction::Open => "保存并打开",
            PendingAction::LoadDemo => "保存并载入",
            PendingAction::Quit => "保存并退出",
        }
    }
    /// 次按钮
    pub fn discard_label(self) -> &'static str {
        match self {
            PendingAction::Open => "不保存，直接打开",
            PendingAction::LoadDemo => "不保存，直接载入",
            PendingAction::Quit => "不保存，直接退出",
        }
    }
    /// 弹窗底下的小字：丢掉的是什么
    fn loss_note(self) -> &'static str {
        match self {
            PendingAction::Open => "不保存会丢掉当前改动，回到上次保存的版本（没有保存过的话会提示找不到工程）。",
            PendingAction::LoadDemo => "不保存会丢掉当前改动；磁盘上的工程文件不会被改，载入后按 Ctrl+O 还能回去。",
            PendingAction::Quit => "不保存会丢掉当前改动，关掉就找不回来了——除非之前存过。",
        }
    }
}

pub struct ConfirmState {
    pub action: PendingAction,
    /// 「保存并…」写盘失败时的错误（比如目录只读），显示在弹窗里而不是默默吞掉
    pub error: Option<String>,
}

pub struct SaveAsState {
    pub input: String,
    pub error: Option<String>,
    /// 刚打开那一帧把焦点给输入框
    first: bool,
}

impl SaveAsState {
    fn new() -> Self {
        Self {
            input: persist::suggest_save_as_path().display().to_string(),
            error: None,
            first: true,
        }
    }
}

/// 第十一轮：glTF 导入弹窗的状态
pub struct ImportState {
    pub input: String,
    pub error: Option<String>,
    first: bool,
}

/// 示例骨架 `samples/tripod.gltf` 的路径（编译期按源码相对位置算出来；源码包解压在哪都能找到）。
pub fn sample_gltf_path() -> String {
    let p = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../samples/tripod.gltf"));
    p.to_string_lossy().to_string()
}

impl ImportState {
    fn new() -> Self {
        Self {
            input: sample_gltf_path(),
            error: None,
            first: true,
        }
    }
}

/// 第十二轮：glTF 导出弹窗的状态
pub struct ExportState {
    pub input: String,
    pub error: Option<String>,
    first: bool,
}

impl ExportState {
    /// 默认落盘：数据目录 / `{骨架名}.gltf`（避开重名）
    fn new(app: &EditorApp) -> Self {
        let name = app.anim.skeleton().name;
        let p = persist::suggest_export_path(&persist::data_dir(), name);
        Self {
            input: p.to_string_lossy().to_string(),
            error: None,
            first: true,
        }
    }
}

// ───────────────────────────── 入口 ─────────────────────────────

/// 请求执行一个「可能丢改动」的动作：不脏就直接做；脏就弹确认框。
pub fn request(app: &mut EditorApp, action: PendingAction) {
    // 弹窗出现前现算一次脏标记：0.2s 的轮询可能还没到点，不能拿旧值决定要不要拦
    app.dirty = persist::project_sig(app) != app.saved_sig;
    if !app.dirty {
        execute(app, action);
        return;
    }
    app.palette.open = false;
    app.help_open = false;
    app.ctx_menu.close();
    app.save_as = None;
    app.confirm = Some(ConfirmState {
        action,
        error: None,
    });
}

/// 真正去执行（确认过 / 不脏时走这里）。
pub fn execute(app: &mut EditorApp, action: PendingAction) {
    match action {
        PendingAction::Open => match persist::load_project(app) {
            Ok(path) => app.toast(format!("已打开工程 ← {}", path.display())),
            Err(e) => app.toast(e),
        },
        PendingAction::LoadDemo => {
            persist::reset_demo(app);
            app.workspace = Workspace::Scene;
            app.toast("已载入示例工程：场景 / 特效 / 动画回到内置演示数据（按 Ctrl+S 才算存下来）");
        }
        PendingAction::Quit => app.quit = true,
    }
}

/// 打开「另存为」对话框（默认填数据目录里一个没被占用的 project-copy*.toml）。
pub fn open_save_as(app: &mut EditorApp) {
    app.confirm = None;
    app.palette.open = false;
    app.help_open = false;
    app.ctx_menu.close();
    app.save_as = None;
    app.import_gltf = None;
    app.export_gltf = None;
    app.save_as = Some(SaveAsState::new());
}

/// 第十一轮：打开「导入 glTF 骨架」对话框（默认填示例 samples/tripod.gltf）。
pub fn open_import(app: &mut EditorApp) {
    app.confirm = None;
    app.palette.open = false;
    app.help_open = false;
    app.ctx_menu.close();
    app.save_as = None;
    app.export_gltf = None;
    app.import_gltf = Some(ImportState::new());
}

/// 把「导入 glTF」对话框里填的路径导进来；成功返回 true（弹窗关闭、动作已交给 persist::import_gltf）。
fn commit_import(app: &mut EditorApp) -> bool {
    let Some(st) = app.import_gltf.take() else {
        return false;
    };
    match persist::resolve_import_path(&st.input) {
        Err(e) => {
            app.import_gltf = Some(ImportState {
                input: st.input,
                error: Some(e),
                first: false,
            });
            false
        }
        Ok(path) => match persist::import_gltf(app, &path) {
            Ok(msg) => {
                app.toast(msg);
                true
            }
            Err(e) => {
                app.import_gltf = Some(ImportState {
                    input: st.input,
                    error: Some(format!("导入失败：{}", e)),
                    first: false,
                });
                false
            }
        },
    }
}

/// 第十二轮：打开「导出 glTF 骨架」对话框（默认填数据目录里 `{骨架名}.gltf`）。
pub fn open_export(app: &mut EditorApp) {
    app.confirm = None;
    app.palette.open = false;
    app.help_open = false;
    app.ctx_menu.close();
    app.save_as = None;
    app.import_gltf = None;
    app.export_gltf = Some(ExportState::new(app));
}

/// 把「导出 glTF」对话框里填的路径落盘；成功返回 true（弹窗关闭、已弹 Toast）。
fn commit_export(app: &mut EditorApp) -> bool {
    let Some(st) = app.export_gltf.take() else {
        return false;
    };
    match persist::resolve_export_path(&st.input) {
        Err(e) => {
            app.export_gltf = Some(ExportState {
                input: st.input,
                error: Some(e),
                first: false,
            });
            false
        }
        Ok(path) => match persist::export_gltf(app, &path) {
            Ok(msg) => {
                app.toast(msg);
                true
            }
            Err(e) => {
                app.export_gltf = Some(ExportState {
                    input: st.input,
                    error: Some(format!("导出失败：{}", e)),
                    first: false,
                });
                false
            }
        },
    }
}

/// 把「另存为」对话框里当前填的路径落盘；成功返回 true（弹窗关闭、当前工程路径已切过去）。
fn commit_save_as(app: &mut EditorApp) -> bool {
    let Some(st) = app.save_as.take() else {
        return false;
    };
    let keep = |input: String, error: String| SaveAsState {
        input,
        error: Some(error),
        first: false,
    };
    match persist::resolve_project_path(&st.input) {
        Err(e) => {
            app.save_as = Some(keep(st.input, e));
            false
        }
        Ok(path) => match persist::save_project_as(app, &path) {
            Ok((p, bytes)) => {
                let kb = (bytes as f32 / 1024.0).max(0.1);
                app.toast(format!(
                    "已另存为 → {}（{:.1} KB）",
                    p.display(),
                    kb
                ));
                true
            }
            Err(e) => {
                app.save_as = Some(keep(st.input, format!("保存失败：{}", e)));
                false
            }
        },
    }
}

/// 确认弹窗主按钮：先存当前工程，存成功了再执行原动作；存失败就留在弹窗里报错。
fn confirm_save_and_go(app: &mut EditorApp) {
    let Some(st) = app.confirm.take() else {
        return;
    };
    match persist::save_project(app) {
        Ok((path, bytes)) => {
            let kb = (bytes as f32 / 1024.0).max(0.1);
            app.toast(format!(
                "已保存 → {}（{:.1} KB · 场景/特效/动画）",
                path.display(),
                kb
            ));
            execute(app, st.action);
        }
        Err(e) => {
            app.confirm = Some(ConfirmState {
                action: st.action,
                error: Some(format!("保存失败：{}", e)),
            });
        }
    }
}

// ───────────────────────────── 画 ─────────────────────────────

/// 画当前打开的模态框（确认优先）。每帧在 `update()` 末尾、Toast 之前调用。
pub fn show(app: &mut EditorApp, ctx: &Context, theme: &Theme) {
    if app.confirm.is_some() {
        show_confirm(app, ctx, theme);
    } else if app.save_as.is_some() {
        show_save_as(app, ctx, theme);
    } else if app.export_gltf.is_some() {
        show_export(app, ctx, theme);
    } else if app.import_gltf.is_some() {
        show_import(app, ctx, theme);
    }
}

/// 全屏暗幕：吃掉底下的点击；点空白处 = 取消。返回 true 表示点了暗幕。
fn dim_backdrop(ctx: &Context, id: &str) -> bool {
    let screen = ctx.screen_rect();
    let mut clicked = false;
    egui::Area::new(egui::Id::new(id))
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let resp = ui.allocate_rect(screen, Sense::click());
            ui.painter().rect_filled(
                screen,
                CornerRadius::ZERO,
                Color32::from_rgba_unmultiplied(0, 0, 0, 132),
            );
            if resp.clicked() {
                clicked = true;
            }
        });
    clicked
}

/// 圆形感叹号徽章（暖黄底 + 深色 !）
fn warn_badge(ui: &mut Ui, glyph: &str, color: Color32) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(26.0, 26.0), Sense::hover());
    ui.painter().circle_filled(r.center(), 13.0, color);
    ui.painter().text(
        r.center() + egui::vec2(0.0, 0.5),
        Align2::CENTER_CENTER,
        glyph,
        FontId::new(15.0, FontFamily::Proportional),
        Color32::from_rgb(18, 15, 6),
    );
}

fn show_confirm(app: &mut EditorApp, ctx: &Context, theme: &Theme) {
    let esc = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
    let enter = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
    let mut cancel = dim_backdrop(ctx, "confirm_dim");
    if esc {
        cancel = true;
    }

    let Some(st) = &app.confirm else { return };
    let action = st.action;
    let err = st.error.clone();
    let active = persist::active_project_path(app);
    let file_name = active
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| active.display().to_string());

    let mut go_save = false;
    let mut go_discard = false;
    let screen = ctx.screen_rect();
    let wpx = 470.0f32.min(screen.width() - 40.0);

    egui::Area::new(egui::Id::new("confirm_panel"))
        .order(egui::Order::Tooltip)
        .anchor(Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .show(ctx, |ui| {
            ui.set_width(wpx);
            ui_kit::glass::glass_show(
                ui,
                theme,
                ui_kit::glass::glass_frame(theme).inner_margin(Margin::same(18)),
                |ui| {
                    ui.set_width(wpx - 36.0);
                    // 标题行：徽章 + 标题 + 文件名
                    ui.horizontal(|ui| {
                        warn_badge(ui, "!", theme.colors.warn);
                        ui.add_space(4.0);
                        ui.vertical(|ui| {
                            ui.add_space(2.0);
                            ui.label(
                                RichText::new("有未保存的改动")
                                    .size(14.0)
                                    .strong()
                                    .color(theme.colors.text_1),
                            );
                        });
                    });
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new(format!(
                            "「{}」改过之后还没保存。要先保存，再{}吗？",
                            file_name,
                            action.verb()
                        ))
                        .size(12.0)
                        .color(theme.colors.text_1),
                    );
                    ui.add_space(4.0);
                    ui.label(w::dim(theme, action.loss_note()));
                    if let Some(e) = &err {
                        ui.add_space(8.0);
                        ui.label(RichText::new(e.clone()).size(11.0).color(theme.colors.err));
                    }
                    ui.add_space(14.0);
                    ui.separator();
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        w::keycap(ui, theme, "esc");
                        ui.label(w::dim(theme, "取消（什么都不动）"));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if w::accent_button(ui, theme, action.save_label())
                                .on_hover_text("先写盘（Ctrl+S），再继续")
                                .clicked()
                            {
                                go_save = true;
                            }
                            ui.add_space(2.0);
                            if ui
                                .add(
                                    Button::new(
                                        RichText::new(action.discard_label())
                                            .size(12.0)
                                            .color(theme.colors.text_1),
                                    )
                                    .fill(theme.colors.bg_raised),
                                )
                                .clicked()
                            {
                                go_discard = true;
                            }
                        });
                    });
                },
            );
        });

    if cancel {
        app.confirm = None;
    } else if enter || go_save {
        confirm_save_and_go(app);
    } else if go_discard {
        if let Some(st) = app.confirm.take() {
            execute(app, st.action);
        }
    }
}

/// 「保存路径」输入框内容变了就清掉上一次的报错，免得旧错误一直挂着。
fn edit_path(ui: &mut Ui, theme: &Theme, st: &mut SaveAsState) {
    let resp = ui.add(
        TextEdit::singleline(&mut st.input)
            .font(FontId::new(12.0, FontFamily::Monospace))
            .hint_text(RichText::new("例如 ~/projects/my-level.toml").size(12.0).color(theme.colors.text_3))
            .desired_width(f32::INFINITY)
            .margin(Margin::symmetric(8, 6)),
    );
    if st.first {
        resp.request_focus();
        st.first = false;
    }
    if resp.changed() {
        st.error = None;
    }
}

fn show_save_as(app: &mut EditorApp, ctx: &Context, theme: &Theme) {
    let esc = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
    let enter = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
    let backdrop_click = dim_backdrop(ctx, "saveas_dim");

    let Some(mut st) = app.save_as.take() else {
        return;
    };
    let mut do_save = false;
    let screen = ctx.screen_rect();
    let wpx = 590.0f32.min(screen.width() - 40.0);
    let active = persist::active_project_path(app);

    egui::Area::new(egui::Id::new("saveas_panel"))
        .order(egui::Order::Tooltip)
        .anchor(Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .show(ctx, |ui| {
            ui.set_width(wpx);
            ui_kit::glass::glass_show(
                ui,
                theme,
                ui_kit::glass::glass_frame(theme).inner_margin(Margin::same(18)),
                |ui| {
                    ui.set_width(wpx - 36.0);
                    // 标题行
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("另存为")
                                .size(14.0)
                                .strong()
                                .color(theme.colors.text_1),
                        );
                        ui.label(w::dim(
                            theme,
                            "把当前工程（场景 / 特效 / 动画·剪辑）存到新的 project.toml",
                        ));
                    });
                    ui.add_space(10.0);
                    ui.label(w::dim(theme, "保存路径"));
                    ui.add_space(3.0);
                    edit_path(ui, theme, &mut st);

                    // 快捷位置：点一下把输入框换成那个目录下的新文件名
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label(w::dim(theme, "放到："));
                        let home = persist::home_dir();
                        let mut targets: Vec<(&str, std::path::PathBuf)> = vec![(
                            "数据目录",
                            persist::suggest_name_in(&persist::data_dir()),
                        )];
                        if let Some(h) = &home {
                            targets.push(("主目录", persist::suggest_name_in(h)));
                            targets.push(("桌面", persist::suggest_name_in(&h.join("Desktop"))));
                        }
                        for (label, path) in targets {
                            if w::chip(ui, theme, label, false)
                                .on_hover_text(path.display().to_string())
                                .clicked()
                            {
                                st.input = path.display().to_string();
                                st.error = None;
                            }
                        }
                    });

                    // 预览 / 校验：合法就显示「将保存到 …」，已存在就变暖黄警告，不合法就红字
                    ui.add_space(8.0);
                    if let Some(e) = &st.error {
                        ui.label(RichText::new(e.clone()).size(11.0).color(theme.colors.err));
                    } else {
                        match persist::resolve_project_path(&st.input) {
                            Ok(p) => {
                                let same_as_active = p == active;
                                if p.exists() && !same_as_active {
                                    ui.label(
                                        RichText::new(format!(
                                            "! 文件已存在：保存会覆盖它 · {}",
                                            p.display()
                                        ))
                                        .size(11.0)
                                        .color(theme.colors.warn),
                                    );
                                } else if same_as_active {
                                    ui.label(
                                        RichText::new(format!(
                                            "→ 就是当前工程文件（原地覆盖）· {}",
                                            p.display()
                                        ))
                                        .size(11.0)
                                        .color(theme.colors.text_3),
                                    );
                                } else {
                                    ui.label(
                                        RichText::new(format!("→ 将保存到 {}", p.display()))
                                            .size(11.0)
                                            .color(theme.colors.text_3),
                                    );
                                }
                            }
                            Err(e) => {
                                ui.label(
                                    RichText::new(e).size(11.0).color(theme.colors.err),
                                );
                            }
                        }
                    }
                    ui.label(w::dim(
                        theme,
                        "相对路径落在数据目录；~ 开头 = 主目录；没写后缀自动补 .toml",
                    ));

                    ui.add_space(12.0);
                    ui.separator();
                    ui.add_space(8.0);
                    let will_overwrite = match persist::resolve_project_path(&st.input) {
                        Ok(p) => p.exists() && p != active,
                        Err(_) => false,
                    };
                    ui.horizontal(|ui| {
                        w::keycap(ui, theme, "esc");
                        ui.label(w::dim(theme, "取消"));
                        ui.add_space(8.0);
                        w::keycap(ui, theme, "enter");
                        ui.label(w::dim(theme, "保存"));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let label = if will_overwrite { "覆盖保存" } else { "保存" };
                            if w::accent_button(ui, theme, label).clicked() {
                                do_save = true;
                            }
                        });
                    });
                },
            );
        });

    if esc || backdrop_click {
        // 取消：丢掉输入（下次打开重新给默认路径）
        return;
    }
    if enter || do_save {
        app.save_as = Some(st);
        commit_save_as(app);
    } else {
        app.save_as = Some(st);
    }
}

/// 第十一轮：「导入 glTF 骨架」对话框（照「另存为」的样子做：路径输入 + 实时校验预览 + 示例快捷 chip）。
fn show_import(app: &mut EditorApp, ctx: &Context, theme: &Theme) {
    let esc = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
    let enter = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
    let backdrop_click = dim_backdrop(ctx, "import_dim");

    let Some(mut st) = app.import_gltf.take() else {
        return;
    };
    let mut do_import = false;
    let screen = ctx.screen_rect();
    let wpx = 590.0f32.min(screen.width() - 40.0);

    egui::Area::new(egui::Id::new("import_panel"))
        .order(egui::Order::Tooltip)
        .anchor(Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .show(ctx, |ui| {
            ui.set_width(wpx);
            ui_kit::glass::glass_show(
                ui,
                theme,
                ui_kit::glass::glass_frame(theme).inner_margin(Margin::same(18)),
                |ui| {
                    ui.set_width(wpx - 36.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("导入 glTF 骨架")
                                .size(14.0)
                                .strong()
                                .color(theme.colors.text_1),
                        );
                        ui.label(w::dim(
                            theme,
                            "读 .gltf / .glb 的节点层级 → 每个节点一根骨，自己的旋转当摆角通道",
                        ));
                    });
                    ui.add_space(10.0);
                    ui.label(w::dim(theme, "文件路径（.gltf 或 .glb）"));
                    ui.add_space(3.0);
                    let resp = ui.add(
                        TextEdit::singleline(&mut st.input)
                            .font(FontId::new(12.0, FontFamily::Monospace))
                            .hint_text(
                                RichText::new("例如 ~/models/hero.gltf")
                                    .size(12.0)
                                    .color(theme.colors.text_3),
                            )
                            .desired_width(f32::INFINITY)
                            .margin(Margin::symmetric(8, 6)),
                    );
                    if st.first {
                        resp.request_focus();
                        st.first = false;
                    }
                    if resp.changed() {
                        st.error = None;
                    }

                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label(w::dim(theme, "快捷："));
                        let sample = sample_gltf_path();
                        if w::chip(ui, theme, "示例 · tripod.gltf（三脚机甲）", false)
                            .on_hover_text(sample.clone())
                            .clicked()
                        {
                            st.input = sample.clone();
                            st.error = None;
                        }
                        let sample_glb = sample.replace(".gltf", ".glb");
                        if std::path::Path::new(&sample_glb).exists()
                            && w::chip(ui, theme, "示例 · tripod.glb", false).clicked()
                        {
                            st.input = sample_glb;
                            st.error = None;
                        }
                    });

                    ui.add_space(8.0);
                    if let Some(e) = &st.error {
                        ui.label(RichText::new(e.clone()).size(11.0).color(theme.colors.err));
                    } else {
                        match persist::resolve_import_path(&st.input) {
                            Ok(p) => {
                                ui.label(
                                    RichText::new(format!("→ 将导入 {}", p.display()))
                                        .size(11.0)
                                        .color(theme.colors.text_3),
                                );
                            }
                            Err(e) => {
                                ui.label(RichText::new(e).size(11.0).color(theme.colors.err));
                            }
                        }
                    }
                    ui.label(w::dim(
                        theme,
                        "相对路径落在数据目录；~ 开头 = 主目录。导入会占掉「自定义骨架」槽位（内置三套模板不动）；",
                    ));
                    ui.label(w::dim(
                        theme,
                        "只读节点平移 / 旋转（四元数），网格 / 蒙皮 / 动画轨不读；高度不在 40–600cm 的会按 170cm 等比缩放。",
                    ));

                    ui.add_space(12.0);
                    ui.separator();
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        w::keycap(ui, theme, "esc");
                        ui.label(w::dim(theme, "取消"));
                        ui.add_space(8.0);
                        w::keycap(ui, theme, "enter");
                        ui.label(w::dim(theme, "导入"));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if w::accent_button(ui, theme, "导入骨架").clicked() {
                                do_import = true;
                            }
                        });
                    });
                },
            );
        });

    if esc || backdrop_click {
        return;
    }
    if enter || do_import {
        app.import_gltf = Some(st);
        commit_import(app);
    } else {
        app.import_gltf = Some(st);
    }
}

/// 第十二轮：「导出 glTF 骨架」对话框（照「导入 / 另存为」的样子做：路径输入 + 放置 chip + 实时预览）。
fn show_export(app: &mut EditorApp, ctx: &Context, theme: &Theme) {
    let esc = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
    let enter = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
    let backdrop_click = dim_backdrop(ctx, "export_dim");

    let Some(mut st) = app.export_gltf.take() else {
        return;
    };
    let mut do_export = false;
    let screen = ctx.screen_rect();
    let wpx = 590.0f32.min(screen.width() - 40.0);
    // 当前骨架的导出统计（每帧算一次：几十 KB 的字符串，够便宜）
    let skel_name = app.anim.skeleton().name.to_string();
    let (nb, n_nodes, n_end) = {
        let sk = app.anim.skeleton();
        let ex = editor_core::gltf::export_bytes(sk);
        (sk.bones.len(), ex.nodes, ex.end_nodes)
    };

    egui::Area::new(egui::Id::new("export_panel"))
        .order(egui::Order::Tooltip)
        .anchor(Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .show(ctx, |ui| {
            ui.set_width(wpx);
            ui_kit::glass::glass_show(
                ui,
                theme,
                ui_kit::glass::glass_frame(theme).inner_margin(Margin::same(18)),
                |ui| {
                    ui.set_width(wpx - 36.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("导出 glTF 骨架")
                                .size(14.0)
                                .strong()
                                .color(theme.colors.text_1),
                        );
                        ui.label(w::dim(
                            theme,
                            "当前骨架按静止姿势写成 .gltf 节点树（每根骨一个节点）",
                        ));
                    });
                    ui.add_space(10.0);
                    ui.label(w::dim(theme, "保存路径（.gltf）"));
                    ui.add_space(3.0);
                    let resp = ui.add(
                        TextEdit::singleline(&mut st.input)
                            .font(FontId::new(12.0, FontFamily::Monospace))
                            .hint_text(
                                RichText::new("例如 ~/models/hero.gltf")
                                    .size(12.0)
                                    .color(theme.colors.text_3),
                            )
                            .desired_width(f32::INFINITY)
                            .margin(Margin::symmetric(8, 6)),
                    );
                    if st.first {
                        resp.request_focus();
                        st.first = false;
                    }
                    if resp.changed() {
                        st.error = None;
                    }

                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label(w::dim(theme, "放到："));
                        let file = std::path::Path::new(&st.input)
                            .file_name()
                            .map(|f| f.to_string_lossy().to_string())
                            .filter(|f| !f.is_empty())
                            .unwrap_or_else(|| format!("{}.gltf", nb));
                        let home = persist::home_dir();
                        let mut targets = vec![("数据目录", persist::data_dir().join(&file))];
                        if let Some(h) = &home {
                            targets.push(("主目录", h.join(&file)));
                            targets.push(("桌面", h.join("Desktop").join(&file)));
                        }
                        for (label, path) in targets {
                            if w::chip(ui, theme, label, false)
                                .on_hover_text(path.display().to_string())
                                .clicked()
                            {
                                st.input = path.display().to_string();
                                st.error = None;
                            }
                        }
                    });

                    ui.add_space(8.0);
                    if let Some(e) = &st.error {
                        ui.label(RichText::new(e.clone()).size(11.0).color(theme.colors.err));
                    } else {
                        match persist::resolve_export_path(&st.input) {
                            Ok(p) => {
                                let exists = p.exists();
                                ui.label(
                                    RichText::new(format!(
                                        "→ 将导出{}到 {}",
                                        if exists { "（覆盖）" } else { "" },
                                        p.display()
                                    ))
                                    .size(11.0)
                                    .color(if exists { theme.colors.warn } else { theme.colors.text_3 }),
                                );
                            }
                            Err(e) => {
                                ui.label(RichText::new(e).size(11.0).color(theme.colors.err));
                            }
                        }
                    }
                    ui.label(w::dim(
                        theme,
                        format!(
                            "骨架「{}」· {} 根骨 + {} 个末端节点 = {} 个节点；只写节点（名称 / 平移 / 四元数旋转 / 层级），",
                            skel_name, nb, n_end, n_nodes
                        ),
                    ));
                    ui.label(w::dim(
                        theme,
                        "不写网格 / 蒙皮 / 动画轨；有长度的叶子骨会补一个「… · 末端」子节点把剑尖 / 炮口位置写进去。",
                    ));

                    ui.add_space(12.0);
                    ui.separator();
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        w::keycap(ui, theme, "esc");
                        ui.label(w::dim(theme, "取消"));
                        ui.add_space(8.0);
                        w::keycap(ui, theme, "enter");
                        ui.label(w::dim(theme, "导出"));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if w::accent_button(ui, theme, "导出骨架").clicked() {
                                do_export = true;
                            }
                        });
                    });
                },
            );
        });

    if esc || backdrop_click {
        return;
    }
    if enter || do_export {
        app.export_gltf = Some(st);
        commit_export(app);
    } else {
        app.export_gltf = Some(st);
    }
}
