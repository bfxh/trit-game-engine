//! v0.78.0：Blender 风格右栏的公共页（引擎约束 / 素材库）+ 外部素材库拖入登记 + 后端共用登记表。

use crate::app::EditorApp;
use editor_core::assetlib::{self, AssetKind, AssetLibrary, LibRegistry};
use editor_core::shell::{self, GameRules, ModuleLoad};
use egui::{
    self, vec2, Align2, Color32, CornerRadius, Frame, Margin, RichText, ScrollArea, Sense, Stroke,
    Ui,
};
use ui_kit::inspector as insp;
use ui_kit::inspector::{Icon, InspectorState, Tab};
use ui_kit::theme::{Colors, Theme};
use ui_kit::widgets as w;

/// 场景工作区右栏内置页签。
pub const SCENE_TABS: [Tab; 3] = [
    Tab {
        icon: Icon::Cube,
        label: "物体属性",
    },
    Tab {
        icon: Icon::Shield,
        label: "引擎约束",
    },
    Tab {
        icon: Icon::Folder,
        label: "素材库",
    },
];

/// 特效工作区右栏内置页签。
pub const VFX_TABS: [Tab; 3] = [
    Tab {
        icon: Icon::Spark,
        label: "特效属性",
    },
    Tab {
        icon: Icon::Shield,
        label: "引擎约束",
    },
    Tab {
        icon: Icon::Folder,
        label: "素材库",
    },
];

/// 带底色的卡片（约束页 / 素材库页共用）。
pub fn card<R>(
    ui: &mut Ui,
    theme: &Theme,
    title: &str,
    badge: Option<&str>,
    body: impl FnOnce(&mut Ui) -> R,
) -> R {
    Frame::new()
        .fill(theme.colors.bg_raised)
        .stroke(Stroke::new(1.0_f32, theme.colors.line))
        .corner_radius(CornerRadius::same(theme.radius.card))
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(title)
                        .size(12.0)
                        .strong()
                        .color(theme.colors.text_1),
                );
                if let Some(b) = badge {
                    insp::locked_badge(ui, theme, b);
                }
            });
            ui.add_space(6.0);
            body(ui)
        })
        .inner
}

/// 独立画一页（左 10px 边距 + 垂直滚动），给约束 / 素材库 / 自定义页共用。
pub fn page_scroll(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.add_space(10.0);
                ui.vertical(|ui| {
                    ui.set_width((ui.available_width() - 10.0).max(100.0));
                    add(ui)
                });
            });
            ui.add_space(12.0);
        });
}

/// 当前页号解析成 `Builtin(n)` / `Custom(i)`。
pub fn page_of(state: &InspectorState, ws: usize, tabs_len: usize) -> insp::Page {
    insp::resolve_page(state.tabs[ws], tabs_len, state.custom_tabs.len())
}

/// 引擎约束页（独立函数：编辑器右栏与真实内核场景右栏共用）。
pub fn draw_rules_page(
    ui: &mut Ui,
    theme: &Theme,
    rules: &mut GameRules,
    kernel: Option<&crate::kernel_scene::KernelScene>,
) {
        page_scroll(ui, |ui| {
            // 引擎壳本身（锁定）
            card(ui, theme, "引擎壳 · 锁定不可关", Some("强制"), |ui| {
                ui.label(
                    RichText::new("前后端分离（引擎自身永远强制）")
                        .size(12.0)
                        .color(theme.colors.text_1),
                );
                insp::note(
                    ui,
                    theme,
                    "前端（本窗口）只负责绘制和发命令；数据、校验、库查询、文件夹扫描都在后端（editor-core + `--backend` 无窗口命令行）。部分后端命令不打开任何工程文件也能跑，比如 `引擎编辑器.exe --backend stats`。",
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new(format!(
                        "引擎壳常量 ENGINE_FORCES_FRONT_BACK_SPLIT = {}",
                        shell::ENGINE_FORCES_FRONT_BACK_SPLIT
                    ))
                    .size(10.5)
                    .color(theme.colors.ok),
                );
            });
            ui.add_space(8.0);

            // 游戏工程约束
            card(ui, theme, "游戏工程约束", Some("随工程落盘"), |ui| {
                ui.checkbox(
                    &mut rules.front_back_split,
                    RichText::new("游戏前后端分离（默认开）")
                        .size(12.0)
                        .color(theme.colors.text_2),
                );
                insp::note(
                    ui,
                    theme,
                    if rules.front_back_split {
                        "后端权威 + 前端只渲染；游戏进程（trit-window.exe）与编辑器 UI 分属两个进程。"
                    } else {
                        "已改成单进程游戏（不推荐）：游戏逻辑和画面同进程；引擎壳本身仍然前后端分离。"
                    },
                );
                ui.add_space(4.0);
                ui.checkbox(
                    &mut rules.forbid_god_objects,
                    RichText::new("禁止上帝对象（默认开 · 主要约束）")
                        .size(12.0)
                        .color(theme.colors.text_2),
                );
                if rules.forbid_god_objects {
                    ui.horizontal(|ui| {
                        w::prop_label(ui, theme, "单实体组件上限", 98.0);
                        let mut v = rules.max_entity_components as f32;
                        if w::drag_value(ui, &mut v, 1.0, 48.0).changed() {
                            rules.max_entity_components = v.round().clamp(2.0, 128.0) as u32;
                        }
                        ui.label(w::dim(theme, "个"));
                    });
                    ui.horizontal(|ui| {
                        w::prop_label(ui, theme, "单脚本字段上限", 98.0);
                        let mut v = rules.max_script_fields as f32;
                        if w::drag_value(ui, &mut v, 1.0, 48.0).changed() {
                            rules.max_script_fields = v.round().clamp(4.0, 256.0) as u32;
                        }
                        ui.label(w::dim(theme, "个"));
                    });
                    insp::note(
                        ui,
                        theme,
                        "一个实体挂太多组件、或一个脚本对象塞太多字段，就是上帝对象；超过上限在下面自检里直接报违规。",
                    );
                }
                ui.add_space(4.0);
                ui.checkbox(
                    &mut rules.lazy_modules,
                    RichText::new("内核按需加载（不一次全装）")
                        .size(12.0)
                        .color(theme.colors.text_2),
                );
                insp::note(
                    ui,
                    theme,
                    "场景 / 特效 / 动画 / 素材库各自是独立内核模块，用到才拉起；后端 CLI 也只加载当前命令需要的那个模块。",
                );
            });
            ui.add_space(8.0);

            // 当前场景自检
            card(ui, theme, "当前场景自检", None, |ui| {
                let Some(k) = kernel else {
                    ui.label(w::dim(theme, "真实内核场景未打开，无法自检。"));
                    return;
                };
                let mut worst = (0usize, String::new());
                let mut viol: Vec<String> = Vec::new();
                let mut entities = 0usize;
                for e in k.doc.scene().iter_entities() {
                    entities += 1;
                    let n = e.components().len();
                    let name = e.name().unwrap_or("未命名").to_string();
                    if n > worst.0 {
                        worst = (n, name.clone());
                    }
                    viol.extend(rules.check_entity(&name, n, 0));
                }
                ui.label(
                    RichText::new(format!(
                        "{} 个实体 · 共 {} 个组件 · 最多组件：{}（{} 个）",
                        entities,
                        k.component_count(),
                        worst.1,
                        worst.0
                    ))
                    .size(11.0)
                    .color(theme.colors.text_2),
                );
                ui.add_space(3.0);
                if !rules.forbid_god_objects {
                    ui.label(w::dim(theme, "禁止上帝对象已关闭 · 不检查。"));
                } else if viol.is_empty() {
                    ui.label(
                        RichText::new("✓ 未发现上帝对象").size(11.0).color(theme.colors.ok),
                    );
                } else {
                    for v in viol {
                        ui.label(RichText::new(format!("⚠ {v}")).size(11.0).color(theme.colors.err));
                    }
                }
            });
            ui.add_space(8.0);

            // 内核模块清单
            card(ui, theme, "内核模块（前后端 + 加载方式）", None, |ui| {
                for m in shell::MODULES {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        ui.label(
                            RichText::new(m.label)
                                .size(11.5)
                                .strong()
                                .color(theme.colors.text_1),
                        );
                        ui.label(
                            RichText::new(m.side)
                                .size(10.0)
                                .color(if m.side.contains("后端") {
                                    theme.colors.ok
                                } else {
                                    theme.colors.accent
                                }),
                        );
                        ui.label(
                            RichText::new(match m.load {
                                ModuleLoad::Eager => "常驻",
                                ModuleLoad::Lazy => "按需",
                            })
                            .size(10.0)
                            .color(theme.colors.text_3),
                        );
                        ui.label(w::dim(theme, m.note));
                    });
                }
            });
        });
}

/// 素材库页（独立函数：编辑器右栏与真实内核场景右栏共用）；返回要移除登记的路径。
pub fn draw_libraries_page(ui: &mut Ui, theme: &Theme, libs: &[AssetLibrary]) -> Option<String> {
        let mut remove: Option<String> = None;
        page_scroll(ui, |ui| {
            card(ui, theme, "外部素材库（像 Blender 一样拖进来）", Some("原位引用"), |ui| {
                insp::note(
                    ui,
                    theme,
                    "把整个文件夹或单个文件直接拖进窗口即可登记：贴图 / 模型 / 特效 / 音频 / 着色器 / Blender 工程（.blend）都认。只登记路径不复制文件，登记表在数据目录 libraries.toml，后端 `--backend import <路径>` 也能登记。",
                );
            });
            ui.add_space(8.0);
            if libs.is_empty() {
                w::empty_hint(
                    ui,
                    theme,
                    "还没有外部素材库",
                    "把文件夹 / 文件拖进窗口松手 → 自动登记",
                );
                return;
            }
            for lib in libs {
                card(ui, theme, &lib.name, Some(if lib.is_dir { "文件夹" } else { "文件" }), |ui| {
                    if !lib.error.is_empty() {
                        ui.label(
                            RichText::new(format!("路径不可用：{}", lib.error))
                                .size(11.0)
                                .color(theme.colors.err),
                        );
                        ui.label(w::dim(theme, &lib.path));
                        if w::danger_chip(ui, theme, "移除登记").clicked() {
                            remove = Some(lib.path.clone());
                        }
                        return;
                    }
                    ui.label(
                        RichText::new(format!(
                            "{} 个文件 · {:.1} MB · {}",
                            lib.total_files,
                            lib.total_bytes as f64 / (1024.0 * 1024.0),
                            lib.summary()
                        ))
                        .size(11.0)
                        .color(theme.colors.text_2),
                    );
                    ui.add(
                        egui::Label::new(
                            RichText::new(&lib.path)
                                .size(10.0)
                                .color(theme.colors.text_3),
                        )
                        .wrap(),
                    );
                    if !lib.entries.is_empty() {
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = vec2(4.0, 3.0);
                            for e in lib.entries.iter().take(28) {
                                let col = kind_color(e.kind, theme);
                                let short = e.rel.rsplit('/').next().unwrap_or(&e.rel);
                                let tip = if e.kind == AssetKind::Blender {
                                    format!(
                                        "{} · {:.1} KB\nBlender 工程（.blend）· 外部引用；在 Blender 里导出 GLB 后可拖进场景",
                                        e.rel,
                                        e.bytes as f32 / 1024.0
                                    )
                                } else {
                                    format!(
                                        "{} · {} · {:.1} KB",
                                        e.rel,
                                        e.kind.label(),
                                        e.bytes as f32 / 1024.0
                                    )
                                };
                                Frame::new()
                                    .fill(Colors::alpha(col, 24))
                                    .stroke(Stroke::new(1.0_f32, Colors::alpha(col, 110)))
                                    .corner_radius(CornerRadius::same(4))
                                    .inner_margin(Margin::symmetric(5, 2))
                                    .show(ui, |ui| {
                                        ui.label(RichText::new(short).size(10.5).color(col))
                                            .on_hover_text(tip);
                                    });
                            }
                        });
                        if lib.total_files > 28 {
                            ui.label(w::dim(
                                theme,
                                format!(
                                    "… 共 {} 个文件（明细最多留 {} 条）",
                                    lib.total_files,
                                    assetlib::MAX_ENTRIES
                                ),
                            ));
                        }
                    }
                    ui.add_space(4.0);
                    if w::danger_chip(ui, theme, "移除登记").clicked() {
                        remove = Some(lib.path.clone());
                    }
                });
                ui.add_space(8.0);
            }
        });
        remove
}

/// 真实内核场景右栏（`KernelScene::right_panel`）用的引擎壳上下文：
/// 从 `EditorApp` 拆分借出三个字段，避免把整个 App 借给内核场景。
pub struct ShellCtx<'a> {
    pub inspector: &'a mut InspectorState,
    pub rules: &'a mut GameRules,
    pub asset_libs: &'a mut Vec<AssetLibrary>,
}

/// 登记表路径：数据目录 / libraries.toml。
pub fn libraries_path() -> std::path::PathBuf {
    crate::persist::data_dir().join("libraries.toml")
}

/// 从 libraries.toml 读取并扫描全部登记的素材库（失败保留登记 + 错误原因）。
pub fn load_asset_libs() -> Vec<AssetLibrary> {
    let reg = LibRegistry::load(&libraries_path());
    reg.libraries
        .iter()
        .map(|lr| {
            let lib = assetlib::scan_path(std::path::Path::new(&lr.path));
            match lib {
                Ok(mut l) => {
                    if !lr.name.trim().is_empty() {
                        l.name = lr.name.clone();
                    }
                    l
                }
                Err(e) => AssetLibrary {
                    name: if lr.name.trim().is_empty() {
                        lr.path.clone()
                    } else {
                        lr.name.clone()
                    },
                    path: lr.path.clone(),
                    error: e,
                    ..Default::default()
                },
            }
        })
        .collect()
}

/// 把素材库列表写回 libraries.toml。
pub fn save_asset_libs_list(libs: &[AssetLibrary]) {
    let mut reg = LibRegistry::default();
    for l in libs {
        reg.add(l.name.clone(), l.path.clone());
    }
    let _ = reg.save(&libraries_path());
}

impl EditorApp {
    // ───────────────────────────── 引擎约束页 ─────────────────────────────
    pub fn rules_page(&mut self, ui: &mut Ui, theme: &Theme) {
        let mut rules = self.rules.clone();
        let kernel = self.kernel.as_ref();
        draw_rules_page(ui, theme, &mut rules, kernel);
        if rules != self.rules {
            rules.sanitize();
            self.rules = rules;
        }
    }

    // ───────────────────────────── 素材库页 ─────────────────────────────
    pub fn libraries_page(&mut self, ui: &mut Ui, theme: &Theme) {
        if let Some(path) = draw_libraries_page(ui, theme, &self.asset_libs) {
            self.remove_asset_library(&path);
        }
    }

    // ───────────────────────────── 素材库登记逻辑 ─────────────────────────────
    /// 启动 / 后端改动后重新读取 libraries.toml 并扫描（扫描失败保留登记 + 错误原因）。
    pub fn reload_asset_libs(&mut self) {
        self.asset_libs = load_asset_libs();
    }

    /// 把当前素材库列表写回 libraries.toml（去重交给 LibRegistry::add）。
    pub fn save_asset_libs(&self) {
        save_asset_libs_list(&self.asset_libs);
    }

    /// 登记一个文件或文件夹为外部素材库；返回给人看的结果。
    pub fn add_asset_library_path(&mut self, path: &std::path::Path) -> Result<String, String> {
        let lib = assetlib::scan_path(path)?;
        let key = lib.path.replace('\\', "/").trim_end_matches('/').to_lowercase();
        if self
            .asset_libs
            .iter()
            .any(|l| l.path.replace('\\', "/").trim_end_matches('/').to_lowercase() == key)
        {
            return Ok(format!("素材库已在列表：{}", lib.name));
        }
        let msg = format!(
            "已登记素材库「{}」：{} 个文件（{}）",
            lib.name,
            lib.total_files,
            lib.summary()
        );
        self.asset_libs.push(lib);
        self.save_asset_libs();
        Ok(msg)
    }

    pub fn remove_asset_library(&mut self, path: &str) {
        self.asset_libs.retain(|l| l.path != path);
        self.save_asset_libs();
        self.toast(format!("已移除素材库登记：{path}"));
    }

    /// 窗口级拖放：收到 dropped_files 就逐个登记素材库（不改工程文件）。
    pub fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        if dropped.is_empty() {
            return;
        }
        let mut msgs: Vec<String> = Vec::new();
        for f in dropped {
            let Some(p) = f.path else { continue };
            match self.add_asset_library_path(&p) {
                Ok(m) => msgs.push(m),
                Err(e) => msgs.push(format!("登记失败：{e}")),
            }
        }
        if !msgs.is_empty() {
            self.toast(msgs.join(" · "));
        }
    }

    /// 拖着文件悬在窗口上时画一层提示（松手即登记）。
    pub fn draw_drop_overlay(&mut self, ctx: &egui::Context) {
        let n = ctx.input(|i| i.raw.hovered_files.len());
        if n == 0 {
            return;
        }
        let theme = self.theme.clone();
        let screen = ctx.screen_rect();
        egui::Area::new(egui::Id::new("drop_overlay"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                ui.allocate_rect(screen, Sense::hover());
                let p = ui.painter();
                p.rect_filled(
                    screen,
                    CornerRadius::ZERO,
                    Color32::from_rgba_unmultiplied(8, 10, 14, 168),
                );
                let rect = egui::Rect::from_center_size(screen.center(), vec2(520.0, 96.0));
                p.rect_filled(rect, CornerRadius::same(12), theme.colors.bg_panel_top);
                p.rect_stroke(
                    rect,
                    CornerRadius::same(12),
                    Stroke::new(1.5_f32, theme.colors.accent),
                    egui::StrokeKind::Inside,
                );
                p.text(
                    rect.center() - vec2(0.0, 12.0),
                    Align2::CENTER_CENTER,
                    format!("松手登记 {} 个素材库（原位引用，不复制）", n),
                    egui::FontId::proportional(15.0),
                    theme.colors.text_1,
                );
                p.text(
                    rect.center() + vec2(0.0, 14.0),
                    Align2::CENTER_CENTER,
                    "文件夹 / 贴图 / 模型 / 特效 / .blend 都行 · 后端 `--backend import` 同样可登记",
                    egui::FontId::proportional(11.0),
                    theme.colors.text_3,
                );
            });
    }
}

fn kind_color(k: AssetKind, theme: &Theme) -> Color32 {
    match k {
        AssetKind::Texture => Color32::from_rgb(0x6E, 0xA8, 0xFF),
        AssetKind::Model => Color32::from_rgb(0x4A, 0xDE, 0x80),
        AssetKind::Effect => theme.colors.accent,
        AssetKind::Audio => Color32::from_rgb(0xE0, 0x8A, 0xFF),
        AssetKind::Shader => Color32::from_rgb(0xFF, 0xD1, 0x66),
        AssetKind::Blender => Color32::from_rgb(0xFF, 0x9A, 0x3D),
        AssetKind::Other => theme.colors.text_3,
    }
}

/// 右侧栏宽度按窗口比例夹紧（避免小窗口时右栏太宽 / 撑出界面）。
pub fn right_panel_max_w(ctx: &egui::Context) -> f32 {
    let sw = ctx.screen_rect().width();
    (sw * 0.38).clamp(300.0, 440.0)
}

/// 按窗口宽度算右侧栏三元组（纯函数，便于单测）。
pub fn right_panel_widths_for(sw: f32) -> (f32, f32, f32) {
    let max_w = (sw * 0.38).clamp(300.0, 440.0);
    ((340.0f32).min(max_w), (390.0f32).min(max_w), max_w)
}

/// 右侧栏宽度三元组：`(最小宽度, 默认宽度, 最大宽度)`。
/// 加 34px 图标竖栏后，默认 390 = 356 内容区 + 竖栏（和 v0.77 的 320 内容区观感一致，卡片头不再挤）。
pub fn right_panel_widths(ctx: &egui::Context) -> (f32, f32, f32) {
    right_panel_widths_for(ctx.screen_rect().width())
}

/// 素材库页脚注（资源页复用）。
pub fn libraries_hint(ui: &mut Ui, theme: &Theme) {
    ui.label(
        RichText::new("外部素材库：把文件夹 / 文件拖进窗口即可登记（贴图 / 模型 / 特效 / .blend）")
            .size(11.0)
            .color(theme.colors.text_3),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use editor_core::shell::GameRules;

    #[test]
    fn s81_page_mapping_and_right_panel_cap() {
        let st = InspectorState::default();
        assert_eq!(page_of(&st, 0, SCENE_TABS.len()), insp::Page::Builtin(0));
        let mut st2 = st.clone();
        st2.custom_tabs.push(insp::CustomTab::default());
        st2.tabs[1] = 3;
        assert_eq!(page_of(&st2, 1, VFX_TABS.len()), insp::Page::Custom(0));
        assert_eq!(SCENE_TABS.len(), 3);
        assert!(SCENE_TABS[1].icon == Icon::Shield);
        assert!(VFX_TABS[0].icon == Icon::Spark);
    }

    #[test]
    fn s81_right_panel_widths_scale_and_clamp() {
        // 1440 宽：默认 390，夹在 340..440
        let (mn, def, mx) = right_panel_widths_for(1440.0);
        assert_eq!((mn, def, mx), (340.0, 390.0, 440.0));
        // 小窗口：整体按 38% 收窄，min 不超过 max
        let (mn, def, mx) = right_panel_widths_for(800.0);
        assert!((mx - 304.0).abs() < 0.01);
        assert!(mn <= mx && def <= mx && mn <= def);
        // 超小窗口：max 下限 300，默认/min 都收到 300
        let (mn, def, mx) = right_panel_widths_for(500.0);
        assert_eq!((mn, def, mx), (300.0, 300.0, 300.0));
    }

    #[test]
    fn s81_game_rules_defaults_are_safe_in_app() {
        let r = GameRules::default();
        assert!(r.front_back_split && r.forbid_god_objects && r.lazy_modules);
        assert!(!shell::MODULES.is_empty());
        let _ = egui::pos2(0.0, 0.0);
        let _ = egui::Align::Min;
        let _ = egui::Layout::top_down(egui::Align::Min);
    }
}