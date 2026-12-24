//! EditorApp：顶栏、状态栏、工作区切换、Toast、体检入口、主题变体 —— 键盘 / 菜单都收口在 `cmd`。

use crate::{cmd, diag, dialog, persist, scene, vfx};
use eframe::egui::{
    self, Align, Align2, Button, Color32, CornerRadius, FontFamily, FontId, Frame, Layout, Margin,
    RichText, Sense, Stroke,
};
use ui_kit::motion;
use ui_kit::theme::{Theme, Variant};
use ui_kit::widgets as w;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Workspace {
    Scene,
    Vfx,
    Anim,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LayoutPreset {
    Default,
    Level,
    Animation,
    Debug,
    Zen,
}

impl LayoutPreset {
    pub const ALL: [LayoutPreset; 5] = [
        LayoutPreset::Default,
        LayoutPreset::Level,
        LayoutPreset::Animation,
        LayoutPreset::Debug,
        LayoutPreset::Zen,
    ];
    pub fn label(self) -> &'static str {
        match self {
            LayoutPreset::Default => "默认",
            LayoutPreset::Level => "关卡设计",
            LayoutPreset::Animation => "动画",
            LayoutPreset::Debug => "调试",
            LayoutPreset::Zen => "纯视口",
        }
    }
}

/// Toast 最大宽度（第八轮 F）：超过就折行，别让长消息在右下角竖着贴成 3 行窄条。
pub const TOAST_MAX_W: f32 = 380.0;

/// Toast 一条：ttl 倒计时 + 总时长（进场 140ms / 退场 200ms 用）。
pub struct Toast {
    pub msg: String,
    pub ttl: f64,
    pub total: f64,
}

pub struct EditorApp {
    pub theme: Theme,
    pub workspace: Workspace,
    pub layout: LayoutPreset,
    /// 真实内核场景（trit-editor `SceneDocument` 打开的 crystal_slice.scene 工作副本）；
    /// 打不开时为 None，场景工作区回退到 r13 原型数据。
    pub kernel: Option<crate::kernel_scene::KernelScene>,
    pub scene: scene::SceneState,
    pub vfx: vfx::VfxState,
    pub anim: crate::anim::AnimState,
    pub palette: crate::command::PaletteState,
    pub running: bool,
    /// 真实游戏子进程（trit-window.exe）：UI 进程 ≠ 游戏进程，点「▶ 运行」时拉起。
    pub game: Option<crate::game::GameProc>,
    pub fps: f32,
    pub zen: bool,
    pub toast: Option<Toast>,
    // ── 第四轮：主题变体 / 动效 / 体检 / 浮层 / 侧栏折叠
    pub theme_variant: Variant,
    pub applied_variant: Variant,
    pub reduce_motion: bool,
    pub applied_reduce: Option<bool>,
    pub diag_open: bool,
    pub diag_flash: f32,
    pub diag_sig: (u8, usize, usize),
    /// 第 48 轮：每帧只体检一次（update 里算好存这儿），状态栏胶囊 / 体检抽屉直接复用，
    /// 不再各自重算一遍（原来一帧要算 2~3 次，每次 ~0.24 ms）。
    pub diag_cache: Vec<diag::Diag>,
    pub help_open: bool,
    /// 第 60 轮：帮助面板当前页签（0 菜单快捷键 · 1 鼠标与单键 · 2 右键菜单）。
    pub help_tab: usize,
    /// 第 61 轮：帮助面板搜索框内容与「请求聚焦」标记（跨三页筛选）。
    pub help_search: String,
    pub help_focus: bool,
    /// 「设置」窗口是否打开（顶栏右侧「设置」按钮）。
    pub settings_open: bool,
    pub ctx_menu: cmd::CtxMenu,
    pub quit: bool,
    pub anim_left_collapsed: bool,
    pub anim_right_collapsed: bool,
    /// 第十轮：动画左栏的骨骼树是否展开
    pub rig_tree_open: bool,
    /// 第十一轮：右栏「骨骼 · 改骨」/「挂点特效」卡里当前选中的骨下标（纯 UI 状态，不落盘）
    pub bone_edit: usize,
    // ── 第五轮：持久化（工程签名 / 脏标记 / 设置签名）
    pub saved_sig: String,
    pub dirty: bool,
    pub saved_once: bool,
    pub ui_sig: String,
    /// 设置防抖：ui_sig 变了先记下落盘时刻（缩放 / 平移拖拽时每帧都在变，别每帧写盘）
    ui_save_at: f64,
    sig_timer: f64,
    win_title: String,
    // ── 第六轮：模态弹窗（未保存确认 / 另存为）+ 当前工程文件（另存为后切路径）
    pub confirm: Option<dialog::ConfirmState>,
    pub save_as: Option<dialog::SaveAsState>,
    /// 第十一轮：导入 glTF 骨架弹窗（路径输入）
    pub import_gltf: Option<dialog::ImportState>,
    /// 第十二轮：导出 glTF 骨架弹窗（路径输入）
    pub export_gltf: Option<dialog::ExportState>,
    /// 第十二轮：正在拖舞台关节 gizmo（改选中骨的 offset）；松手 / 清空
    pub gizmo_drag: Option<crate::paint::GizmoDrag>,
    /// `None` = 数据目录里的默认 `project.toml`；另存为 / 上次打开的工程 → `Some(路径)`
    pub project_file: Option<std::path::PathBuf>,
    /// 工程动画资产 `assets/animations/studio_sequence.motion.json`（trit-animation 1）→ trit-anim 内核剪辑。
    pub anim_proj: Option<crate::anim_project::AnimProject>,
    /// 上面这份资产映射进 `anim.clips` 的那条动作下标（「工程 · 主角移动/弹跳」）。
    pub anim_proj_clip: Option<usize>,
    /// 最近一次「构建」的内核 trit-assets 管线日志（cook / verify / 场景校验 / 预制体校验 / bundle），
    /// 场景工作区底栏「输出」页展示（见 builder.rs）。
    pub build: Option<crate::builder::BuildLog>,
    /// 编辑器插件：`assets/plugins/<id>/plugin.toml` 扫描结果 + 启用状态 + 插件管理器浮层状态。
    pub plugins: crate::plugins::PluginRegistry,
    /// v0.78.0：引擎壳对游戏工程的约束（前后端分离 / 禁止上帝对象 / 内核按需），随 project.toml 落盘。
    pub rules: editor_core::shell::GameRules,
    /// v0.78.0：Blender 风格右栏页签状态（内置页 + 底部自定义页），随 ui.toml 落盘。
    pub inspector: ui_kit::inspector::InspectorState,
    /// v0.78.0：拖进窗口登记的外部素材库（扫描缓存；登记表在数据目录 libraries.toml）。
    pub asset_libs: Vec<editor_core::assetlib::AssetLibrary>,
}

/// 50-app 工程根目录：内核会话的资源目录上一级；拿不到就退回编译期 `CARGO_MANIFEST_DIR/../..`。
pub fn default_app_dir(kernel: Option<&crate::kernel_scene::KernelScene>) -> std::path::PathBuf {
    kernel
        .and_then(|k| k.thumbs.assets_dir())
        .and_then(|d| d.parent())
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| {
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("..")
                .join("..")
        })
}

impl EditorApp {
    pub fn new(theme: Theme) -> Self {
        let kernel = crate::kernel_scene::KernelScene::open_default().ok();
        let plugins_dir = default_app_dir(kernel.as_ref());
        let mut app = Self {
            theme,
            workspace: Workspace::Scene,
            layout: LayoutPreset::Default,
            kernel,
            scene: scene::SceneState::new(),
            vfx: vfx::VfxState::new_lazy(),
            anim: crate::anim::AnimState::new(),
            palette: crate::command::PaletteState::default(),
            running: false,
            game: None,
            fps: 60.0,
            zen: false,
            toast: None,
            theme_variant: Variant::Default,
            applied_variant: Variant::Default,
            reduce_motion: false,
            applied_reduce: None,
            diag_open: false,
            diag_flash: 0.0,
            diag_sig: (0, 0, 0),
            diag_cache: Vec::new(),
            help_open: false,
            help_tab: 0,
            help_search: String::new(),
            help_focus: false,
            settings_open: false,
            ctx_menu: cmd::CtxMenu::default(),
            quit: false,
            anim_left_collapsed: false,
            anim_right_collapsed: false,
            rig_tree_open: false,
            bone_edit: 0,
            saved_sig: String::new(),
            dirty: false,
            saved_once: false,
            ui_sig: String::new(),
            ui_save_at: 0.0,
            sig_timer: 0.0,
            win_title: String::new(),
            confirm: None,
            save_as: None,
            import_gltf: None,
            export_gltf: None,
            gizmo_drag: None,
            project_file: None,
            anim_proj: None,
            anim_proj_clip: None,
            build: None,
            plugins: crate::plugins::PluginRegistry::at(&plugins_dir),
            rules: editor_core::shell::GameRules::default(),
            inspector: ui_kit::inspector::InspectorState::default(),
            asset_libs: Vec::new(),
        };
        app.reload_asset_libs();
        app.sync_plugin_comps();
        // 工程动画资产 → trit-anim 内核剪辑 → 挂进动画工作区动作库（「工程 · 主角移动/弹跳」）
        app.anim_proj = crate::anim_project::AnimProject::load_default().ok();
        app.ensure_anim_project();
        let ds = diag::collect(&app);
        let ok_n = ds.iter().filter(|d| d.sev == diag::Sev::Ok).count();
        app.diag_sig = (app.workspace as u8, ok_n, ds.len());
        app.diag_cache = ds;
        // 初始快照 = 「没改过」；真正落过盘 / 打开过工程才会 saved_once = true
        app.saved_sig = persist::project_sig(&app);
        app.ui_sig = persist::settings_string(&app);
        app
    }

    /// 把工程动画资产（trit-anim 内核剪辑）挂进动画工作区动作库（人形骨架才挂 25 通道动作）。
    /// 工程恢复 / 重置示例 / 切骨架都会把动作库换回内置 6 个动作，这里负责重新挂上；
    /// `show_anim` 每帧开头调一次（已有同名动作时只是扫一遍名字，开销可忽略）。
    pub fn ensure_anim_project(&mut self) {
        if self.anim_proj.is_none() {
            self.anim_proj = crate::anim_project::AnimProject::load_default().ok();
        }
        let Some(p) = &self.anim_proj else {
            self.anim_proj_clip = None;
            return;
        };
        if p.transform().is_none() {
            self.anim_proj_clip = None;
            return;
        }
        let name = crate::anim_project::EDITOR_CLIP_NAME;
        if let Some(i) = self.anim.clips.iter().position(|c| c.name == name) {
            self.anim_proj_clip = Some(i);
            return;
        }
        if self.anim.rig != crate::skeleton::RigId::Humanoid || self.anim.is_custom() {
            self.anim_proj_clip = None;
            return;
        }
        let clip = p.transform().map(|t| t.editor_clip());
        match clip {
            Some(clip) if clip.channels.len() == 25 => {
                self.anim.clips.push(clip);
                self.anim_proj_clip = Some(self.anim.clips.len() - 1);
            }
            _ => self.anim_proj_clip = None,
        }
    }

    /// 切到动画工作区并打开工程动作「主角移动/弹跳」（从场景底栏「动画」页跳过来用）。
    pub fn open_anim_project_clip(&mut self) {
        self.workspace = Workspace::Anim;
        self.anim_left_collapsed = false;
        self.ensure_anim_project();
        if let Some(i) = self.anim_proj_clip {
            self.anim.select_clip(i);
            // 工程动作把角色垫高/放大 1.68 倍：默认机位拉远一点，整个人（含落点圈）在画面里
            self.anim.cam = crate::anim::CAM_DEFAULT;
            self.anim.cam.dist = 900.0;
        }
    }

    /// 把动画工作区对「工程 · 主角移动/弹跳」的改动（拖关键帧 / 改值 / 加删 / 改缓动 / 撤销重做）
    /// 写回 `assets/animations/studio_sequence.motion.json`，并用内核 `trit_anim::AnimationClip`
    /// 重新校验重建剪辑。没改时每帧只是一次轻量比对（`Ok(false)`），不会碰磁盘。
    pub fn sync_anim_project_asset(&mut self) {
        let Some(ci) = self.anim_proj_clip else {
            return;
        };
        if ci >= self.anim.clips.len() || self.anim.cur != ci {
            return;
        }
        let clip = self.anim.clips[ci].clone();
        let Some(proj) = &mut self.anim_proj else {
            return;
        };
        match proj.sync_from_editor_clip(&clip) {
            Ok(true) => {
                let n = proj.transform().map(|t| t.keys.len()).unwrap_or(0);
                self.toast(format!(
                    "已写回 {}：{} 个关键帧 · 动画校验通过",
                    crate::anim_project::MOTION_REL,
                    n
                ));
            }
            Ok(false) => {}
            Err(e) => self.toast(format!("写回动画资产失败：{e}")),
        }
    }

    /// 当前 50-app 工程根目录（构建 / 插件脚本环境变量用）。
    pub fn app_dir(&self) -> std::path::PathBuf {
        default_app_dir(self.kernel.as_ref())
    }

    /// 把启用插件贡献的组件默认值同步进内核场景检视器（「＋ 加组件」的芯片 / 默认值）。
    pub fn sync_plugin_comps(&mut self) {
        let comps = self.plugins.kernel_comps();
        if let Some(k) = self.kernel.as_mut() {
            k.set_plugin_comps(comps);
        }
    }

    /// 「构建」：对 `50-app/` 跑一轮内核 trit-assets 管线（cook → verify → 场景校验 → 预制体校验 → bundle）。
    /// 日志进 `self.build`（底栏「输出」页展示）并 toast 摘要；返回是否全部通过。
    pub fn run_build(&mut self) -> bool {
        let app_dir = self.app_dir();
        let log = crate::builder::run_build(&app_dir);
        let ok = log.ok;
        let summary = log.summary.clone();
        self.build = Some(log);
        self.workspace = Workspace::Scene;
        self.scene.bottom_open = true;
        self.scene.bottom_tab = 0;
        self.toast(summary);
        ok
    }

    pub fn toast(&mut self, msg: impl Into<String>) {
        self.toast = Some(Toast {
            msg: msg.into(),
            ttl: 2.6,
            total: 2.6,
        });
    }

    pub fn toggle_zen(&mut self) {
        self.zen = !self.zen;
        if self.zen {
            self.layout = LayoutPreset::Zen;
        } else if self.layout == LayoutPreset::Zen {
            self.layout = LayoutPreset::Default;
        }
    }

    /// 布局预设真正生效（5 个选项都接上了实际动作）。
    pub fn apply_preset(&mut self, p: LayoutPreset) {
        match p {
            LayoutPreset::Default => {
                self.zen = false;
                self.workspace = Workspace::Scene;
                self.scene.bottom_open = true;
                self.scene.bottom_tab = 0;
                self.scene.advanced = false;
            }
            LayoutPreset::Level => {
                // 关卡设计：场景工作区，收起底部面板，把高度让给视口
                self.zen = false;
                self.workspace = Workspace::Scene;
                self.scene.bottom_open = false;
            }
            LayoutPreset::Animation => {
                // 动画：切到动画 / 剪辑工作区
                self.zen = false;
                self.workspace = Workspace::Anim;
                self.anim.playing = true;
            }
            LayoutPreset::Debug => {
                // 调试：场景 + 底部打开「输出」标签 + 高级参数
                self.zen = false;
                self.workspace = Workspace::Scene;
                self.scene.bottom_open = true;
                self.scene.bottom_tab = 0;
                self.scene.advanced = true;
            }
            LayoutPreset::Zen => {
                self.zen = true;
            }
        }
    }

    fn top_bar(&mut self, ctx: &egui::Context, theme: &Theme) {
        egui::TopBottomPanel::top("top_bar")
            .exact_height(40.0)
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
                    ui.add_space(10.0);

                    // ── Logo + 引擎名 ─────────────────────────────
                    let (logo, _) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), Sense::hover());
                    ui.painter()
                        .rect_filled(logo, CornerRadius::same(5), theme.colors.accent);
                    ui.painter().text(
                        logo.center(),
                        Align2::CENTER_CENTER,
                        "E",
                        FontId::new(11.0, FontFamily::Proportional),
                        Color32::from_rgb(9, 12, 18),
                    );
                    ui.label(
                        RichText::new("ENGINE")
                            .size(12.0)
                            .strong()
                            .color(theme.colors.text_1),
                    );
                    ui.add_space(4.0);

                    // ── 菜单栏：接统一命令表（cmd::menu_bar）
                    ui.scope(|ui| {
                        ui.spacing_mut().button_padding = egui::vec2(6.0, 4.0);
                        ui.spacing_mut().item_spacing.x = 1.0;
                        cmd::menu_bar(self, ui, theme);
                    });

                    ui.add_space(4.0);
                    ui.separator();

                    // ── 工作区开关：场景 | 特效 | 动画 ─────────────
                    let mut ws = self.workspace;
                    Frame::new()
                        .fill(Color32::from_rgb(0x0a, 0x0c, 0x10))
                        .corner_radius(CornerRadius::same(7))
                        .inner_margin(Margin::same(2))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 2.0;
                                for (wsp, label, tip) in [
                                    (Workspace::Scene, "场景", cmd::tip(cmd::Cmd::Ws(Workspace::Scene))),
                                    (Workspace::Vfx, "特效", cmd::tip(cmd::Cmd::Ws(Workspace::Vfx))),
                                    (Workspace::Anim, "动画", cmd::tip(cmd::Cmd::Ws(Workspace::Anim))),
                                ] {
                                    let sel = ws == wsp;
                                    let t = motion::anim_bool(
                                        ui.ctx(),
                                        ("ws_tab", label),
                                        sel,
                                        motion::TOGGLE_MS,
                                    );
                                    let fill = motion::mix(
                                        Color32::TRANSPARENT,
                                        ui_kit::theme::Colors::alpha(theme.colors.accent, 46),
                                        t,
                                    );
                                    let fg = motion::mix(theme.colors.text_2, theme.colors.accent, t);
                                    let stroke = motion::mix(
                                        Color32::TRANSPARENT,
                                        theme.colors.accent,
                                        t,
                                    );
                                    let btn = Button::new(
                                        RichText::new(format!("  {label}  ")).size(12.0).color(fg),
                                    )
                                    .fill(fill)
                                    .stroke(Stroke::new(1.0_f32, stroke));
                                    if ui.add(btn).on_hover_text(tip).clicked() {
                                        ws = wsp;
                                    }
                                }
                            });
                        });
                    self.workspace = ws;

                    ui.add_space(6.0);

                    // ── 布局预设 ─────────────────────────────────
                    ui.label(w::dim(theme, "布局"));
                    let prev_layout = self.layout;
                    egui::ComboBox::from_id_salt("layout_preset")
                        .selected_text(
                            RichText::new(self.layout.label())
                                .size(12.0)
                                .color(theme.colors.text_1),
                        )
                        .width(88.0)
                        .show_ui(ui, |ui| {
                            for p in LayoutPreset::ALL {
                                ui.selectable_value(&mut self.layout, p, p.label());
                            }
                        });
                    if self.layout != prev_layout {
                        self.apply_preset(self.layout);
                    }

                    // ── 右侧：构建 / 运行 / ⌘K ───────────────────
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(10.0);

                        if ui
                            .add(Button::new(
                                RichText::new("⌘K").size(12.0).color(theme.colors.text_2),
                            )
                            .fill(theme.colors.bg_raised))
                            .on_hover_text(cmd::tip(cmd::Cmd::EditPalette))
                            .clicked()
                        {
                            crate::command::open(self);
                        }

                        if ui
                            .add(
                                Button::new(
                                    RichText::new("⚙ 设置").size(12.0).color(theme.colors.text_1),
                                )
                                .fill(theme.colors.bg_raised),
                            )
                            .on_hover_text("设置 · 特效名称语言（中文 / English）")
                            .clicked()
                        {
                            self.settings_open = true;
                        }

                        match self.workspace {
                            Workspace::Scene => {
                                if self.running {
                                    let stop = Button::new(
                                        RichText::new("■ 停止")
                                            .size(12.0)
                                            .color(Color32::WHITE),
                                    )
                                    .fill(theme.colors.err);
                                    if ui.add(stop).clicked() {
                                        cmd::run(self, cmd::Cmd::SceneStop);
                                    }
                                    // ⏸ 暂停 / ▶ 继续：挂起 / 恢复真实游戏进程的全部线程（编辑器照常）
                                    let mut game_msg: Option<String> = None;
                                    if let Some(g) = self.game.as_mut() {
                                        let (label, tip) = if g.suspended {
                                            (
                                                "▶ 继续",
                                                "恢复游戏进程（ntdll!NtResumeProcess）· 被挂起的线程接着跑",
                                            )
                                        } else {
                                            (
                                                "⏸ 暂停",
                                                "挂起游戏进程的全部线程（ntdll!NtSuspendProcess）· 编辑器（UI 进程）不受影响",
                                            )
                                        };
                                        let btn = Button::new(
                                            RichText::new(label).size(12.0).color(theme.colors.text_1),
                                        )
                                        .fill(theme.colors.bg_raised);
                                        if ui.add(btn).on_hover_text(tip).clicked() {
                                            let res = if g.suspended {
                                                g.resume()
                                            } else {
                                                g.suspend()
                                            };
                                            game_msg = Some(match res {
                                                Ok(()) if g.suspended => format!(
                                                    "已暂停游戏进程 PID {}（NtSuspendProcess · 全部线程挂起 · 编辑器照常）",
                                                    g.pid
                                                ),
                                                Ok(()) => format!(
                                                    "已继续游戏进程 PID {}（NtResumeProcess）",
                                                    g.pid
                                                ),
                                                Err(e) => format!("暂停/继续游戏进程失败：{e}"),
                                            });
                                        }
                                    }
                                    if let Some(m) = game_msg {
                                        self.toast(m);
                                    }
                                    // ↻ 重载：重写临时场景（含未保存编辑）→ 停旧进程 → 重启 trit-window
                                    if ui
                                        .add(
                                            Button::new(
                                                RichText::new("↻ 重载")
                                                    .size(12.0)
                                                    .color(theme.colors.text_1),
                                            )
                                            .fill(theme.colors.bg_raised),
                                        )
                                        .on_hover_text(
                                            "把当前场景（含未保存编辑）交给游戏窗口重新运行 · 改动立刻生效",
                                        )
                                        .clicked()
                                    {
                                        cmd::run(self, cmd::Cmd::SceneReload);
                                    }
                                    if let Some(g) = &self.game {
                                        ui.label(
                                            RichText::new(format!("PID {}", g.pid))
                                                .size(11.0)
                                                .monospace()
                                                .color(theme.colors.text_3),
                                        )
                                        .on_hover_text(format!(
                                            "游戏窗口独立运行：{}\n编辑器不渲染游戏画面",
                                            g.exe.display()
                                        ));
                                    }
                                } else if w::accent_button(ui, theme, "▶ 运行")
                                    .on_hover_text(cmd::tip(cmd::Cmd::SceneRun))
                                    .clicked()
                                {
                                    cmd::run(self, cmd::Cmd::SceneRun);
                                }
                            }
                            Workspace::Vfx => {
                                if ui
                                    .add(
                                        Button::new(
                                            RichText::new("导出 ▼")
                                                .size(12.0)
                                                .color(theme.colors.text_1),
                                        )
                                        .fill(theme.colors.bg_raised)
                                        .stroke(Stroke::new(1.0_f32, theme.colors.line)),
                                    )
                                    .on_hover_text(
                                        "导出特效：GIF 动图 / PNG 序列帧（打开导出面板）",
                                    )
                                    .clicked()
                                {
                                    // 第 37 轮：这个按钮就是特效导出面板的开关（不再是单点导出 fire.effect，避免两套导出）
                                    self.vfx.export.open = !self.vfx.export.open;
                                    if !self.vfx.export.open && self.vfx.export_job.is_none() {
                                        self.vfx.export.seconds = self
                                            .vfx
                                            .export
                                            .seconds
                                            .clamp(0.2, 30.0);
                                    }
                                }
                                if w::chip(ui, theme, "循环预览", self.vfx.looping)
                                    .on_hover_text(cmd::tip(cmd::Cmd::VfxToggleLoop))
                                    .clicked()
                                {
                                    cmd::run(self, cmd::Cmd::VfxToggleLoop);
                                }
                            }
                            Workspace::Anim => {
                                if ui
                                    .add(
                                        Button::new(
                                            RichText::new("导出动作 ▼")
                                                .size(12.0)
                                                .color(theme.colors.text_1),
                                        )
                                        .fill(theme.colors.bg_raised)
                                        .stroke(Stroke::new(1.0_f32, theme.colors.line)),
                                    )
                                    .on_hover_text(cmd::tip(cmd::Cmd::FileExport))
                                    .clicked()
                                {
                                    cmd::run(self, cmd::Cmd::FileExport);
                                }
                                if w::chip(ui, theme, "循环动作", self.anim.clip().looped)
                                    .on_hover_text("循环动作：一致性检查会多一项「循环接缝」")
                                    .clicked()
                                {
                                    self.apply_anim_act(crate::anim_ui::Act::ToggleLoop);
                                }
                            }
                        }

                        if ui
                            .add(Button::new(RichText::new("构建").size(12.0).color(theme.colors.text_1)))
                            .on_hover_text(cmd::tip(cmd::Cmd::Build))
                            .clicked()
                        {
                            cmd::run(self, cmd::Cmd::Build);
                        }
                    });
                });

                // ── 顶栏正中：版本号（00.075.0 格式，主/次版本补零对齐）──
                ui.painter().text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    center_version_text(env!("CARGO_PKG_VERSION")),
                    FontId::new(11.0, FontFamily::Monospace),
                    theme.colors.text_3,
                );
            });
    }

    fn status_bar(&mut self, ctx: &egui::Context, theme: &Theme) {
        if self.zen {
            return;
        }
        egui::TopBottomPanel::bottom("status_bar")
            .exact_height(24.0)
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
                    rect.left_top(),
                    rect.right_top(),
                    theme.colors.line,
                );

                ui.horizontal_centered(|ui| {
                    ui.add_space(10.0);
                    let (dot, text) = match self.workspace {
                        Workspace::Scene => {
                            if self.running {
                                if self.game.as_ref().map(|g| g.suspended).unwrap_or(false) {
                                    (theme.colors.warn, "运行中 · 已暂停")
                                } else {
                                    (theme.colors.running, "运行中")
                                }
                            } else {
                                (theme.colors.text_3, "就绪")
                            }
                        }
                        Workspace::Vfx => {
                            if self.vfx.playing {
                                (theme.colors.running, "预览中")
                            } else {
                                (theme.colors.text_3, "就绪")
                            }
                        }
                        Workspace::Anim => {
                            if self.anim.playing {
                                (theme.colors.running, "播放中")
                            } else {
                                (theme.colors.text_3, "已暂停")
                            }
                        }
                    };
                    ui.label(RichText::new("●").size(8.0).color(dot));
                    ui.label(RichText::new(text).size(11.0).color(theme.colors.text_2));
                    ui.label(RichText::new("·").size(11.0).color(theme.colors.text_3));
                    // 读数字段统一等宽（帧号 / 计数不抖）
                    let info = match self.workspace {
                        Workspace::Scene => {
                            if let Some(k) = &self.kernel {
                                format!(
                                    "场景 {} · {} 个实体 · 撤销 {} / 重做 {} 步",
                                    k.file_name(),
                                    k.entity_count(),
                                    k.doc.undo_depth(),
                                    k.doc.redo_depth()
                                )
                            } else {
                                format!("场景 关卡_01 · {} 个实体", self.scene.entities.len())
                            }
                        }
                        Workspace::Vfx => format!(
                            "特效 {} · {:.2} s",
                            self.vfx.current().display_name(self.vfx.name_en),
                            self.vfx.timeline_duration()
                        ),
                        Workspace::Anim => format!(
                            "动作 {} · F{:.0}/F{:.0} · {} 键 · {} 段变速 · {} 步可撤销",
                            self.anim.clip().name,
                            self.anim.time.round(),
                            self.anim.len(),
                            self.anim.clip().total_keys(),
                            self.anim.clip().warps.len(),
                            self.anim.undo_stack.len()
                        ),
                    };
                    ui.label(
                        RichText::new(info)
                            .size(11.0)
                            .monospace()
                            .color(theme.colors.text_3),
                    );
                    ui.label(RichText::new("·").size(11.0).color(theme.colors.text_3));
                    // 保存态：改过 = 未保存 ●（暖黄）；落过盘 = 已保存；从没存过 = 示例 · 未落盘
                    let kernel_state: Option<(bool, bool)> = if self.workspace == Workspace::Scene {
                        self.kernel.as_ref().map(|k| (k.dirty, k.saved_once))
                    } else {
                        None
                    };
                    let (save_txt, save_col) = if let Some((dirty, saved_once)) = kernel_state {
                        if dirty {
                            ("未保存 ●".to_string(), theme.colors.warn)
                        } else if saved_once {
                            ("已保存".to_string(), theme.colors.text_3)
                        } else {
                            ("已载入".to_string(), theme.colors.text_3)
                        }
                    } else if self.dirty {
                        ("未保存 ●".to_string(), theme.colors.warn)
                    } else if self.saved_once {
                        ("已保存".to_string(), theme.colors.text_3)
                    } else {
                        ("示例 · 未落盘".to_string(), theme.colors.text_3)
                    };
                    ui.label(RichText::new(save_txt).size(11.0).color(save_col))
                        .on_hover_text(format!(
                            "工程文件：{}\nCtrl+S 保存 · Ctrl+Shift+S 另存为 · Ctrl+O 重新打开",
                            persist::active_project_path(self).display()
                        ));
                    ui.add_space(10.0);
                    // 体检胶囊：√ 体检 5/5（点开抽屉）
                    diag::status_pill(self, ui, theme);

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(10.0);
                        ui.label(
                            RichText::new(format!("FPS {:.0}", self.fps))
                                .size(11.0)
                                .monospace()
                                .color(theme.colors.text_3),
                        );
                        ui.label(RichText::new("·").size(11.0).color(theme.colors.text_3));
                        ui.label(
                            RichText::new("内存 128 MB")
                                .size(11.0)
                                .color(theme.colors.text_3),
                        );
                    });
                });
            });
    }

    fn toast_layer(&mut self, ctx: &egui::Context, theme: &Theme) {
        // 第 77 轮：导出是整窗截图裁视口，顶部居中的 Toast 会被截进 GIF / PNG / 视频帧——
        // 导出进行中不画 Toast（进度与提示由导出面板自己显示）。
        if toast_suppressed_by_export(self.workspace, self.vfx.exporting()) {
            return;
        }
        let Some(t) = &self.toast else { return };
        // 进场 140ms ease-out、退场 200ms；上滑 8px
        let age = (t.total - t.ttl).max(0.0) as f32;
        let a_in = if motion::reduced(ctx) {
            1.0
        } else {
            motion::ease_out((age / (motion::TOGGLE_MS as f32 / 1000.0)).clamp(0.0, 1.0))
        };
        let a_out = if motion::reduced(ctx) {
            1.0
        } else {
            (t.ttl as f32 / (motion::POPUP_MS as f32 / 1000.0)).clamp(0.0, 1.0)
        };
        let alpha = a_in.min(a_out);
        let dy = (1.0 - a_in) * 8.0;
        let msg = t.msg.clone();
        egui::Area::new(egui::Id::new("toast"))
            .order(egui::Order::Foreground)
            // 第 70 轮：toast 从右下挪到顶部居中，不再盖住时间线右下角与缩放控件
            .anchor(Align2::CENTER_TOP, egui::vec2(0.0, 96.0 + dy))
            .interactable(false)
            .show(ctx, |ui| {
                ui.set_opacity(alpha.clamp(0.0, 1.0));
                ui_kit::glass::glass_show(
                    ui,
                    theme,
                    ui_kit::glass::glass_frame(theme).inner_margin(Margin::symmetric(16, 10)),
                    |ui| {
                        // 第八轮 F：最大宽度 380px，超长消息按词折行，不再被挤成 3 行竖条
                        ui.set_max_width(TOAST_MAX_W);
                        ui.add(
                            egui::Label::new(RichText::new(msg).size(12.0).color(theme.colors.text_1))
                                .wrap(),
                        );
                    },
                );
            });
    }
    /// 「设置」窗口：目前提供「特效名称语言：中文 / English」二选一，切换立即生效并自动落盘。
    fn show_settings(&mut self, ctx: &egui::Context, theme: &Theme) {
        if !self.settings_open {
            return;
        }
        let screen = ctx.screen_rect();
        let mut close = false;
        egui::Area::new(egui::Id::new("settings_dim"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let resp = ui.allocate_rect(screen, Sense::click());
                ui.painter().rect_filled(
                    screen,
                    CornerRadius::ZERO,
                    Color32::from_rgba_unmultiplied(0, 0, 0, 116),
                );
                if resp.clicked() {
                    close = true;
                }
            });
        let wpx = 440.0f32.min(screen.width() - 40.0);
        egui::Area::new(egui::Id::new("settings_panel"))
            .order(egui::Order::Tooltip)
            .anchor(Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.set_width(wpx);
                ui_kit::glass::glass_show(
                    ui,
                    theme,
                    ui_kit::glass::glass_frame(theme).inner_margin(Margin::same(16)),
                    |ui| {
                        ui.set_width(wpx - 32.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("设置")
                                    .size(13.0)
                                    .strong()
                                    .color(theme.colors.text_1),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                w::keycap(ui, theme, "esc");
                                ui.label(w::dim(theme, "关闭"));
                            });
                        });
                        ui.add_space(6.0);
                        ui.separator();
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new("特效名称语言")
                                .size(12.5)
                                .strong()
                                .color(theme.colors.text_1),
                        );
                        ui.add_space(2.0);
                        ui.label(w::dim(
                            theme,
                            "中文：特效名 / 组件名全部用纯中文名；English：全部用纯英文名。",
                        ));
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            for (en, label, tip) in [
                                (false, "中文", "所有特效名、组件名显示为纯中文"),
                                (true, "English", "All effect and component names in English"),
                            ] {
                                let sel = self.vfx.name_en == en;
                                let fg = if sel {
                                    Color32::from_rgb(9, 12, 18)
                                } else {
                                    theme.colors.text_1
                                };
                                let btn = Button::new(RichText::new(label).size(12.5).color(fg))
                                    .fill(if sel {
                                        theme.colors.accent
                                    } else {
                                        theme.colors.bg_raised
                                    })
                                    .min_size(egui::vec2(108.0, 30.0));
                                if ui.add(btn).on_hover_text(tip).clicked() && !sel {
                                    self.vfx.name_en = en;
                                    self.toast(if en {
                                        "特效名称语言：English".to_string()
                                    } else {
                                        "特效名称语言：中文".to_string()
                                    });
                                }
                            }
                        });
                        ui.add_space(10.0);
                        let cur = self.vfx.current();
                        ui.label(w::dim(
                            theme,
                            &format!(
                                "示例：{} · {} 个特效均已有中 / 英两套名字",
                                cur.display_name(self.vfx.name_en),
                                self.vfx.total_effect_count_hint()
                            ),
                        ));
                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui
                                    .add(
                                        Button::new(
                                            RichText::new("完成")
                                                .size(12.0)
                                                .color(theme.colors.text_1),
                                        )
                                        .fill(theme.colors.bg_raised),
                                    )
                                    .clicked()
                                {
                                    close = true;
                                }
                            });
                        });
                    },
                );
            });
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            close = true;
        }
        if close {
            self.settings_open = false;
        }
    }

}

impl eframe::App for EditorApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // v0.79.0：外部特效库懒加载 —— 只在确实需要时（特效工作区 / 导出 / 导出面板打开）才补全
        if self.workspace == Workspace::Vfx || self.vfx.exporting() || self.vfx.export.open {
            self.vfx.ensure_lib_loaded();
        }
        // 第 37 轮：特效导出轮询（截屏 → 裁视口 → 写 PNG / GIF）——放在画 UI 之前，先收帧再画下一帧
        crate::vfx_export::vfx_export_poll(self, ctx);
        let dt = ctx.input(|i| i.stable_dt).min(0.1);

        // 主题变体变了才重新 apply（默认 / 高对比 / 色弱）
        if self.theme_variant != self.applied_variant {
            self.theme = Theme::load_variant(self.theme_variant);
            self.theme.apply(ctx);
            self.applied_variant = self.theme_variant;
        }
        // 「减少动效」开关：只在变化时写一次
        if self.applied_reduce != Some(self.reduce_motion) {
            motion::set_reduced(ctx, self.reduce_motion);
            self.applied_reduce = Some(self.reduce_motion);
        }
        let theme = self.theme.clone();

        if dt > 0.0 {
            self.fps = self.fps * 0.92 + (1.0 / dt) * 0.08;
        }

        // 真实游戏进程守护：trit-window.exe 自己退出/被杀 → running 归零并提示。
        let game_exited = match self.game.as_mut() {
            Some(g) => !g.alive(),
            None => false,
        };
        if game_exited {
            self.game = None;
            self.running = false;
            self.toast("游戏进程已退出 · 编辑器回到编辑态");
        }
        if self.game.is_some() {
            // 有子进程时低频轮询存活，休眠帧里也能发现它退出了
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }

        // 键盘：全局快捷键 + 弹层让路，全部在 cmd::handle_keys 里收口
        cmd::handle_keys(self, ctx);

        // v0.78.0：窗口级拖放 —— 把文件夹 / 文件拖进来 → 登记为外部素材库（原位引用）
        self.handle_dropped_files(ctx);

        // A1：后台 shell 插件命令的流式输出（逐帧收行 / 收尾 toast / 运行中预约重绘）
        crate::plugins::poll(self, ctx);

        // 推进模拟
        match self.workspace {
            Workspace::Vfx => {
                self.vfx.tick(dt);
                // 第 48 轮：预览播放时每帧主动预约重绘。
                // 之前这里没人 request_repaint（只有悬停卡片 / toast 才会），egui 没输入事件就休眠 →
                // 鼠标一停预览冻在某一帧、动一下才走一帧，就是「有时候卡卡的」的根子。
                crate::vfx::vfx_repaint_if_playing(ctx, self.vfx.playing);
            }
            Workspace::Anim => self.anim.tick(dt),
            Workspace::Scene => {}
        }

        // 脏标记：每 0.2s 比一次工程快照签名；不同 = 未保存 ●
        // （egui 没事件就休眠，所以没到点时要主动预约下一帧，否则改完值鼠标一停状态栏不刷新）
        self.sig_timer += dt as f64;
        if self.sig_timer >= 0.2 {
            self.sig_timer = 0.0;
            self.dirty = persist::project_sig(self) != self.saved_sig;
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(220 - (self.sig_timer * 1000.0) as u64));
        }
        // 窗口标题带脏标记：有未保存改动时标题栏出现「未保存修改 ●」（macOS/Windows/Linux 都认）
        let want_title = if self.dirty {
            format!("TRIT 引擎编辑器 v{} · 未保存修改 ●", env!("CARGO_PKG_VERSION"))
        } else {
            format!("TRIT 引擎编辑器 v{}", env!("CARGO_PKG_VERSION"))
        };
        if self.win_title != want_title {
            self.win_title = want_title.clone();
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(want_title));
        }
        // 设置自动落盘：偏好一变就写 ui.toml（主题 / 减少动效 / 工作区 / 折叠 / 底栏 / 动画视图开关 / 时间轴缩放平移）
        // 第八轮 C：缩放 / 平移拖拽时每帧都在变 → 防抖 0.5s，停了再写，退出前兜底冲一次
        let now_t = ctx.input(|i| i.time);
        let usig = persist::settings_string(self);
        if usig != self.ui_sig {
            self.ui_sig = usig;
            self.ui_save_at = now_t + 0.5;
        }
        if self.ui_save_at > 0.0 {
            let left = self.ui_save_at - now_t;
            if left <= 0.0 {
                self.ui_save_at = 0.0;
                persist::save_settings(self);
            } else {
                // 第九轮踩坑：egui 的 request_repaint_after 只对「本帧」有效——只设一次的话，
                // 中途被悬浮动画等提前唤醒一帧、而那帧没再请求，0.5s 的定时就被丢了 → 永不落盘。
                // 所以倒计时没到期的每一帧都要重新把唤醒时间往后挂。
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(left.max(0.02)));
            }
        }

        // 体检计数变化 → 脉冲闪一下（动效 token；减少动效时不算）
        self.diag_flash = (self.diag_flash - dt as f32 * 3.2).max(0.0);
        let ds = diag::collect(self);
        let ok_n = ds.iter().filter(|d| d.sev == diag::Sev::Ok).count();
        let sig = (self.workspace as u8, ok_n, ds.len());
        if sig != self.diag_sig {
            self.diag_sig = sig;
            if !self.reduce_motion {
                self.diag_flash = 1.0;
            }
        }
        // 第 48 轮：这一帧的体检结果留给状态栏胶囊 / 体检抽屉直接用，不再各自重算
        self.diag_cache = ds;
        if self.diag_flash > 0.0 {
            ctx.request_repaint();
        }

        // Toast 倒计时（存在期间保持重绘，进场 / 退场动效才连续）
        if let Some(t) = &mut self.toast {
            t.ttl -= dt as f64;
            if t.ttl <= 0.0 {
                self.toast = None;
            }
            ctx.request_repaint();
        }

        // 关窗口按钮：有未保存改动先弹确认（拦下这次关闭），确认后 app.quit = true 再真的关
        if !self.quit && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            dialog::request(self, dialog::PendingAction::Quit);
        }
        if self.quit {
            if self.ui_save_at > 0.0 {
                self.ui_save_at = 0.0;
                persist::save_settings(self);
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }

        if !self.zen {
            self.top_bar(ctx, &theme);
        }
        self.status_bar(ctx, &theme);

        match self.workspace {
            Workspace::Scene => self.show_scene(ctx, &theme),
            Workspace::Vfx => self.show_vfx(ctx, &theme),
            Workspace::Anim => self.show_anim(ctx, &theme),
        }

        diag::show_drawer(self, ctx, &theme);
        // 拖着文件悬在窗口上时的「松手登记素材库」提示层
        self.draw_drop_overlay(ctx);
        cmd::show_ctx(self, ctx, &theme);
        cmd::show_help(self, ctx, &theme);
        self.show_settings(ctx, &theme);
        // 插件管理器浮层（编辑 → 插件管理器… / 顶栏「插件」菜单 / 命令面板）
        crate::plugins::show_manager(self, ctx, &theme);
        // 模态框：确认 / 另存为（画在命令面板之上、Toast 之下）
        dialog::show(self, ctx, &theme);
        crate::command::show(self, ctx, &theme);
        self.toast_layer(ctx, &theme);
    }
}

/// 第 77 轮：特效导出进行中隐藏 Toast，避免顶部居中的导出提示被截进导出的 GIF / PNG / 视频帧。
fn toast_suppressed_by_export(workspace: Workspace, exporting: bool) -> bool {
    matches!(workspace, Workspace::Vfx) && exporting
}

// ══════════════════════════════════════════════════════════════════
// 桌面快捷 exe：把当前运行的程序复制到桌面「引擎编辑器.exe」
// ══════════════════════════════════════════════════════════════════

/// 把当前运行的程序复制到桌面「引擎编辑器.exe」（帮助菜单「把当前版本更新到桌面」）。
pub fn update_desktop_exe() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| format!("找不到当前程序：{e}"))?;
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .ok_or_else(|| "找不到用户目录".to_string())?;
    let desk = std::path::PathBuf::from(home).join("Desktop");
    copy_exe_to_desktop(&exe, &desk)
}

/// 把 `exe` 复制成 `desk/引擎编辑器.exe`：先写临时文件再改名（避免写一半），
/// 源和目标是同一个文件时直接返回说明（不自己覆盖自己）。
pub fn copy_exe_to_desktop(exe: &std::path::Path, desk: &std::path::Path) -> Result<String, String> {
    if !desk.is_dir() {
        return Err(format!("桌面目录不存在：{}", desk.display()));
    }
    let dst = desk.join("引擎编辑器.exe");
    if let (Ok(a), Ok(b)) = (exe.canonicalize(), dst.canonicalize()) {
        if a == b {
            return Err("现在运行的就是桌面上的版本，不用更新".to_string());
        }
    }
    let tmp = desk.join("引擎编辑器.exe.tmp");
    std::fs::copy(exe, &tmp).map_err(|e| format!("复制失败：{e}"))?;
    if std::fs::rename(&tmp, &dst).is_err() {
        // 改名覆盖失败（目标被占用 / 只读）→ 退回直接覆盖
        let _ = std::fs::remove_file(&tmp);
        std::fs::copy(exe, &dst).map_err(|e| format!("写入桌面失败：{e}"))?;
    }
    let mb = std::fs::metadata(&dst).map(|m| m.len()).unwrap_or(0) as f32 / 1_048_576.0;
    Ok(format!(
        "已更新桌面：{}（{:.1} MB）· 双击即可打开",
        dst.display(),
        mb
    ))
}

/// 顶栏正中的版本号文本：`0.75.0` → `00.075.0`（主版本补到 2 位、次版本补到 3 位，
/// 修订号原样）；多出来的段（如 `-rc1` / 第四段）原样接在末尾，不丢信息。
pub fn center_version_text(version: &str) -> String {
    let core = version.split(['-', '+']).next().unwrap_or(version);
    let mut parts = core.split('.');
    let major = parts.next().unwrap_or("0");
    let minor = parts.next().unwrap_or("0");
    let rest: Vec<&str> = parts.collect();
    let suffix = version.strip_prefix(core).unwrap_or("");
    let mut s = format!("{:0>2}.{:0>3}", major, minor);
    for p in rest {
        s.push('.');
        s.push_str(p);
    }
    s.push_str(suffix);
    s
}

#[cfg(test)]
mod desktop_tests {
    use super::*;

    #[test]
    fn center_version_text_zero_pads_major_and_minor() {
        assert_eq!(center_version_text("0.75.0"), "00.075.0");
        assert_eq!(center_version_text("0.76.1"), "00.076.1");
        assert_eq!(center_version_text("1.2.3"), "01.002.3");
        assert_eq!(center_version_text("0.75.0-rc1"), "00.075.0-rc1");
    }

    #[test]
    fn toast_hidden_only_while_vfx_exporting() {
        // 导出帧 = 整窗截图裁视口：导出期间必须不画 Toast（否则「开始导出…」会烙进 GIF/视频）
        assert!(toast_suppressed_by_export(Workspace::Vfx, true));
        assert!(!toast_suppressed_by_export(Workspace::Vfx, false));
        // 场景 / 动画工作区不受影响
        assert!(!toast_suppressed_by_export(Workspace::Scene, true));
        assert!(!toast_suppressed_by_export(Workspace::Anim, true));
    }

    #[test]
    fn copy_exe_to_desktop_copies_overwrites_and_skips_self() {
        let root = std::env::temp_dir().join(format!("trit-desktop-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let desk = root.join("Desktop");
        std::fs::create_dir_all(&desk).unwrap();
        let src = root.join("editor-app.exe");
        std::fs::write(&src, b"hello-exe").unwrap();
        let msg = copy_exe_to_desktop(&src, &desk).unwrap();
        assert!(msg.contains("引擎编辑器.exe"), "{msg}");
        assert_eq!(std::fs::read(desk.join("引擎编辑器.exe")).unwrap(), b"hello-exe");
        // 运行的就是桌面上那份 → 不重复拷
        let err = copy_exe_to_desktop(&desk.join("引擎编辑器.exe"), &desk).unwrap_err();
        assert!(err.contains("不用更新"), "{err}");
        // 再更新一次 → 覆盖成新内容
        std::fs::write(&src, b"new-version-exe").unwrap();
        copy_exe_to_desktop(&src, &desk).unwrap();
        assert_eq!(std::fs::read(desk.join("引擎编辑器.exe")).unwrap(), b"new-version-exe");
        // 桌面目录不存在 → 中文报错
        let err = copy_exe_to_desktop(&src, &root.join("nope")).unwrap_err();
        assert!(err.contains("桌面目录不存在"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }
}