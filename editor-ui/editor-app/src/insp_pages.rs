//! v0.78.0：Blender 风格右栏的公共页（引擎约束 / 素材库）+ 外部素材库拖入登记 + 后端共用登记表。

use crate::app::EditorApp;
use editor_core::assetlib::{self, AssetKind, AssetLibrary, LibRegistry};
use editor_core::mapgen::{self, MapGenParams, MapStyle};
use crate::render3d::RenderSettings;
use editor_core::shell::{self, GameRules, ModuleLoad};
use egui::{
    self, vec2, Align2, Color32, CornerRadius, Frame, Margin, RichText, ScrollArea, Sense, Stroke,
    Ui,
};
use ui_kit::inspector as insp;
use ui_kit::inspector::{Icon, InspectorState, Tab};
use ui_kit::theme::{Colors, Theme};
use ui_kit::widgets as w;

/// 场景工作区右栏内置页签（v0.79.0 加「地图」，v0.80.0 加「渲染」）。
pub const SCENE_TABS: [Tab; 5] = [
    Tab {
        icon: Icon::Cube,
        label: "物体属性",
    },
    Tab {
        icon: Icon::Shield,
        label: "引擎约束",
    },
    Tab {
        icon: Icon::Map,
        label: "地图生成",
    },
    Tab {
        icon: Icon::Folder,
        label: "素材库",
    },
    Tab {
        icon: Icon::Sliders,
        label: "渲染",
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

/// 把扫描后的素材库登记进列表（去重）；`persist=true` 时同步写回 libraries.toml。
/// 拖放、右栏「登记路径」、后端 `--backend import` 共用同一语义。
pub fn register_scanned(
    libs: &mut Vec<AssetLibrary>,
    path: &std::path::Path,
    persist: bool,
) -> Result<String, String> {
    let lib = assetlib::scan_path(path)?;
    let norm = |p: &str| p.replace('\\', "/").trim_end_matches('/').to_lowercase();
    let k = norm(&lib.path);
    if libs.iter().any(|l| norm(&l.path) == k) {
        return Ok(format!("素材库已在列表：{}", lib.name));
    }
    let msg = format!(
        "已登记素材库「{}」：{} 个文件（{}）",
        lib.name,
        lib.total_files,
        lib.summary()
    );
    libs.push(lib);
    if persist {
        save_asset_libs_list(libs);
    }
    Ok(msg)
}

/// 素材库页（独立函数：编辑器右栏与真实内核场景右栏共用）。
/// 自己处理「登记路径」输入与移除登记（写回 libraries.toml），拖放之外也有一条可验证的入口。
pub fn draw_libraries_page(ui: &mut Ui, theme: &Theme, libs: &mut Vec<AssetLibrary>) {
    let input_id = egui::Id::new("trit_lib_import_input");
    let msg_id = egui::Id::new("trit_lib_import_msg");
    let mut input = ui
        .ctx()
        .data(|d| d.get_temp::<String>(input_id))
        .unwrap_or_default();
    let mut msg = ui
        .ctx()
        .data(|d| d.get_temp::<String>(msg_id))
        .unwrap_or_default();
    let mut remove: Option<String> = None;
    page_scroll(ui, |ui| {
        card(
            ui,
            theme,
            "外部素材库（像 Blender 一样拖进来）",
            Some("原位引用"),
            |ui| {
                insp::note(
                    ui,
                    theme,
                    "把整个文件夹或单个文件直接拖进窗口即可登记：贴图 / 模型 / 特效 / 音频 / 着色器 / Blender 工程（.blend）都认（.blend 会读文件头显示版本 / 位宽 / 压缩）。只登记路径不复制文件，登记表在数据目录 libraries.toml，后端 --backend import <路径> 也能登记。",
                );
            },
        );
        ui.add_space(8.0);
        // 拖放之外的后备入口：粘贴路径登记（可自动化验证 / 不方便拖文件时用）
        ui.horizontal_wrapped(|ui| {
            ui.add_space(10.0);
            let avail = ui.available_width();
            let resp = ui.add(
                egui::TextEdit::singleline(&mut input)
                    .hint_text("粘贴或输入文件夹 / 文件路径…")
                    .desired_width((avail - 92.0).max(120.0)),
            );
            let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if w::chip(ui, theme, "登记路径", false).clicked() || enter {
                let p = input.trim().to_string();
                if p.is_empty() {
                    msg = "先粘贴一个文件夹或文件路径".to_string();
                } else {
                    match register_scanned(libs, std::path::Path::new(&p), true) {
                        Ok(m) => {
                            msg = m;
                            input.clear();
                        }
                        Err(e) => msg = format!("登记失败：{e}"),
                    }
                }
            }
        });
        if !msg.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.add_space(10.0);
                let col = if msg.contains("失败") || msg.contains("不可用") {
                    theme.colors.err
                } else {
                    theme.colors.text_2
                };
                ui.add(
                    egui::Label::new(RichText::new(&msg).size(11.0).color(col)).wrap(),
                );
            });
        }
        ui.add_space(8.0);
        if libs.is_empty() {
            w::empty_hint(
                ui,
                theme,
                "还没有外部素材库",
                "把文件夹 / 文件拖进窗口松手，或在上方粘贴路径点「登记路径」",
            );
            return;
        }
        for lib in libs.iter() {
            card(
                ui,
                theme,
                &lib.name,
                Some(if lib.is_dir { "文件夹" } else { "文件" }),
                |ui| {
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
                    // .blend 文件头摘要（版本 / 位宽 / 端序 / 压缩）
                    let blends: Vec<&assetlib::AssetEntry> = lib
                        .entries
                        .iter()
                        .filter(|e| e.kind == AssetKind::Blender)
                        .take(4)
                        .collect();
                    if !blends.is_empty() {
                        ui.add_space(2.0);
                        for be in blends {
                            let short = be.rel.rsplit('/').next().unwrap_or(&be.rel);
                            let desc = be
                                .blend
                                .as_ref()
                                .map(|b| b.summary())
                                .unwrap_or_else(|| "Blender 工程".to_string());
                            ui.add(
                                egui::Label::new(
                                    RichText::new(format!("{short} · {desc}"))
                                        .size(10.0)
                                        .color(theme.colors.text_3),
                                )
                                .wrap(),
                            );
                        }
                    }
                    if !lib.entries.is_empty() {
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = vec2(4.0, 3.0);
                            for e in lib.entries.iter().take(28) {
                                let col = kind_color(e.kind, theme);
                                let short = e.rel.rsplit('/').next().unwrap_or(&e.rel);
                                let tip = if e.kind == AssetKind::Blender {
                                    let head = e
                                        .blend
                                        .as_ref()
                                        .map(|b| b.summary())
                                        .unwrap_or_else(|| "Blender 工程".to_string());
                                    format!("{} · {:.1} KB\n{}", e.rel, e.bytes as f32 / 1024.0, head)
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
                },
            );
            ui.add_space(8.0);
        }
    });
    if let Some(p) = remove {
        libs.retain(|l| l.path != p);
        save_asset_libs_list(libs);
        msg = format!("已移除素材库登记：{p}");
    }
    ui.ctx().data_mut(|d| {
        d.insert_temp(input_id, input);
        d.insert_temp(msg_id, msg);
    });
}

/// 右栏「地图生成」页（v0.79.0，场景工作区内置页）：
/// 参数 / 预览纹理 / 上次结果都放在 egui 临时数据里（不落工程、不依赖 EditorApp 字段），
/// 约束页 / 素材库页一样能被真实内核场景与旧 demo 右栏共用。
/// 返回要显示的 Toast（导出成功/失败时）。
pub fn draw_map_page(ui: &mut Ui, theme: &Theme) -> Option<String> {
    let p_id = egui::Id::new("trit_mapgen_params_v1");
    let tex_id = egui::Id::new("trit_mapgen_tex_v1");
    let sig_id = egui::Id::new("trit_mapgen_sig_v1");
    let stat_id = egui::Id::new("trit_mapgen_stat_v1");
    let msg_id = egui::Id::new("trit_mapgen_msg_v1");
    let mut params = ui
        .ctx()
        .data(|d| d.get_temp::<MapGenParams>(p_id))
        .unwrap_or_default()
        .sanitized();
    let mut msg = ui
        .ctx()
        .data(|d| d.get_temp::<String>(msg_id))
        .unwrap_or_default();
    let mut toast: Option<String> = None;
    page_scroll(ui, |ui| {
        card(ui, theme, "程序化地图（高度图）", Some("本地生成"), |ui| {
            insp::note(
                ui,
                theme,
                "确定性噪声高度图（同种子同结果）：岛屿 / 大陆 / 山脉 / 群岛四种风格，可调种子、尺寸、倍频、起伏、海平面；预览用低分辨率，导出按所选尺寸写 PNG 到数据目录 maps/。后端 --backend mapgen <seed> <size> <style> [out.png] 同款算法。",
            );
        });
        ui.add_space(8.0);
        card(ui, theme, "风格", None, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(5.0, 4.0);
                for st in MapStyle::ALL {
                    if w::chip(ui, theme, st.label(), params.style == st).clicked() {
                        params.style = st;
                    }
                }
            });
        });
        ui.add_space(8.0);
        ui.add_space(8.0);
        params = params.sanitized();
        let prev_n = params.size.min(160);
        let sig = format!(
            "{}|{}|{}|{}|{:.4}|{:.4}",
            params.seed,
            params.style.key(),
            prev_n,
            params.octaves,
            params.roughness,
            params.sea_level
        );
        let cached_sig = ui.ctx().data(|d| d.get_temp::<String>(sig_id)).unwrap_or_default();
        let cached_tex = ui.ctx().data(|d| d.get_temp::<egui::TextureHandle>(tex_id));
        if cached_sig != sig || cached_tex.is_none() {
            let mut pp = params;
            pp.size = prev_n;
            let data = mapgen::generate(&pp);
            let rgba = data.rgba();
            let img = egui::ColorImage::from_rgba_unmultiplied(
                [prev_n as usize, prev_n as usize],
                &rgba,
            );
            let tex = ui.ctx().load_texture(
                "trit_mapgen_preview",
                img,
                egui::TextureOptions::LINEAR,
            );
            let (lo, hi) = data.range();
            let stat = format!(
                "陆地 {:.0}% · 高度 {:.2}–{:.2} · 预览 {}×{}",
                data.land_ratio() * 100.0,
                lo,
                hi,
                prev_n,
                prev_n
            );
            ui.ctx().data_mut(|d| {
                d.insert_temp(tex_id, tex);
                d.insert_temp(sig_id, sig.clone());
                d.insert_temp(stat_id, stat);
            });
        }
        let tex = ui.ctx().data(|d| d.get_temp::<egui::TextureHandle>(tex_id));
        let stat = ui.ctx().data(|d| d.get_temp::<String>(stat_id)).unwrap_or_default();
        card(ui, theme, "预览", None, |ui| {
            if let Some(tex) = &tex {
                let side = ui.available_width().clamp(120.0, 260.0);
                ui.add(
                    egui::Image::new(egui::load::SizedTexture::new(tex.id(), vec2(side, side)))
                        .fit_to_exact_size(vec2(side, side)),
                );
                ui.add_space(2.0);
                ui.add(egui::Label::new(RichText::new(&stat).size(10.5).color(theme.colors.text_2)).wrap());
            }
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
                if w::chip(ui, theme, "换种子", false).clicked() {
                    params.seed = params
                        .seed
                        .wrapping_mul(1_664_525)
                        .wrapping_add(1_013_904_223);
                }
                if w::chip(ui, theme, "导出 PNG", true).clicked() {
                    let data = mapgen::generate(&params);
                    let rgba = data.rgba();
                    let dir = crate::persist::data_dir().join("maps");
                    let _ = std::fs::create_dir_all(&dir);
                    let fname = format!(
                        "map_{}_{}_{}.png",
                        params.style.key(),
                        params.seed,
                        data.w
                    );
                    let path = dir.join(&fname);
                    match image::save_buffer(&path, &rgba, data.w, data.h, image::ColorType::Rgba8) {
                        Ok(_) => {
                            let m = format!("已导出地图：{}（{}×{}）", path.display(), data.w, data.h);
                            msg = m.clone();
                            toast = Some(m);
                        }
                        Err(e) => {
                            msg = format!("导出失败：{e}");
                            toast = Some(msg.clone());
                        }
                    }
                }
            });
        });
        card(ui, theme, "参数", None, |ui| {
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "种子", 60.0);
                ui.add(egui::DragValue::new(&mut params.seed).speed(1.0));
            });
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "尺寸", 60.0);
                ui.add(egui::DragValue::new(&mut params.size).speed(1.0).range(32..=512));
                ui.label(w::dim(theme, "px（导出用）"));
            });
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "倍频", 60.0);
                ui.add(egui::DragValue::new(&mut params.octaves).speed(0.1).range(1..=8));
            });
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "起伏", 60.0);
                w::drag_value(ui, &mut params.roughness, 0.01, 64.0);
            });
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "海平面", 60.0);
                w::drag_value(ui, &mut params.sea_level, 0.01, 64.0);
            });
            ui.label(w::dim(theme, "「起伏」越大细节越碎；「海平面」越高陆地越少。"));
        });
        ui.add_space(8.0);
        if !msg.is_empty() {
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.add_space(10.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(&msg)
                            .size(10.5)
                            .color(if msg.contains("失败") { theme.colors.err } else { theme.colors.text_2 }),
                    )
                    .wrap(),
                );
            });
        }
    });
    ui.ctx().data_mut(|d| {
        d.insert_temp(p_id, params);
        d.insert_temp(msg_id, msg);
    });
    toast
}

/// 右栏「渲染」页（v0.80.0，场景工作区第 5 个内置页）：编辑 `SceneRenderer.settings` 后处理参数。
/// v0.85.0：`hdri_status` 显示 HDRI 环境贴图加载结果（由 `SceneRenderer` 维护）。
/// v0.88.0：`probe_status` 显示反射探针捕获结果（由 `SceneRenderer` 维护）。
/// v0.90.0：`pass_ms` = 上次渲染分阶段耗时（光栅 / 阴影图 / SSAO / SSR / 大气雾 / 后处理，ms）。
/// 返回 true 表示有改动；缓存键自带 settings 指纹，下一帧视口自动重渲。
pub fn draw_render_page(
    ui: &mut Ui,
    theme: &Theme,
    s: &mut RenderSettings,
    hdri_status: &str,
    probe_status: &str,
    pass_ms: [f32; 9],
) -> bool {
    let before = s.clone().sanitized();
    page_scroll(ui, |ui| {
        card(ui, theme, "渲染 · 后处理", Some("实时预览"), |ui| {
            insp::note(
                ui,
                theme,
                "场景视口走线性 HDR 光栅化 + 后处理管线：主光方向阴影（PCSS 软阴影）→ SSAO 环境光遮蔽 → 屏幕空间反射（SSR）/ CPU 光追反射（二选一）→ IBL / HDRI / 反射探针环境光 → 大气雾 → 曝光 → 泛光 → 暗角 → ACES 色调映射 → sRGB。参数改完立刻重渲（相机 / 场景 / 设置都在缓存键里），偏好随 ui.toml 落盘。",
            );
        });
        ui.add_space(8.0);
        card(ui, theme, "预设", None, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(5.0, 4.0);
                for (i, name) in RenderSettings::PRESETS.iter().enumerate() {
                    let cur = *s == RenderSettings::preset(i).sanitized();
                    if w::chip(ui, theme, name, cur).clicked() {
                        let keep_hdri = s.hdri.clone();
                        *s = RenderSettings::preset(i);
                        s.hdri = keep_hdri;
                    }
                }
            });
        });
        ui.add_space(8.0);
        card(ui, theme, "天气（物理驱动）", None, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(5.0, 4.0);
                for (i, name) in crate::weather::PRESET_LABELS.iter().enumerate() {
                    let cur = s.weather as usize == i;
                    if w::chip(ui, theme, name, cur).clicked() {
                        crate::weather::apply_preset(s, i);
                    }
                }
            });
            ui.label(w::dim(theme, crate::weather::preset_desc(s.weather as usize)));
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "强度", 60.0);
                w::drag_value(ui, &mut s.weather_intensity, 0.05, 70.0);
                ui.label(w::dim(theme, "0.05–1.5"));
            });
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "气温", 60.0);
                w::drag_value(ui, &mut s.weather_temp_c, 0.5, 70.0);
                ui.label(w::dim(theme, "°C（0°C 切相态）"));
            });
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "风速", 60.0);
                w::drag_value(ui, &mut s.weather_wind, 0.2, 70.0);
                ui.label(w::dim(theme, "m/s"));
            });
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "积雪", 60.0);
                w::drag_value(ui, &mut s.weather_snow_cover, 0.01, 70.0);
                ui.label(w::dim(theme, "0–1"));
            });
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "动画", 60.0);
                if w::chip(ui, theme, "开", s.weather_anim).clicked() {
                    s.weather_anim = true;
                }
                if w::chip(ui, theme, "关", !s.weather_anim).clicked() {
                    s.weather_anim = false;
                }
                ui.label(w::dim(theme, "非晴预设 30 fps 重渲"));
            });
            let frame = crate::weather::WeatherFrame::from_settings(s);
            let fcol = if frame.active() {
                theme.colors.text_2
            } else {
                theme.colors.text_3
            };
            ui.label(RichText::new(crate::weather::readout_line(&frame)).size(11.0).color(fcol));
            ui.label(w::dim(theme, "物理核心移植自本地天气线（BSHSQ-w11b）：Murphy & Koop 饱和压 + 湿空气焓 / 定压饱和平衡（0°C 切雨 / 雨夹雪 / 雪）、正弦 + 1/f 噪声阵风、24×24 积雪层（风吹沉积 + 35° 休止角松弛）。渲染：阴云 / 白蒙、迎雪面积雪、雨湿压暗、能见度雾化 + 深度测试雨雪粒子；默认晴关通道，逐字节不变。"));
        });
        ui.add_space(8.0);
        card(ui, theme, "性能", None, |ui| {
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "渲染缩放", 60.0);
                w::drag_value(ui, &mut s.render_scale, 0.05, 70.0);
                ui.label(w::dim(theme, "0.5–1.0"));
            });
            ui.label(w::dim(theme, "视口内部渲染分辨率倍数（线性纹理放大到显示尺寸）：1.0 = 原生；0.75 ≈ 0.56× 像素；0.5 = 宽高各一半（1/4 像素）最快。只影响视口实时预览，缩略图 / 探针捕获不受影响；HUD「渲染 宽×高」显示实际内部分辨率。"));
            let sum: f32 = pass_ms.iter().sum();
            ui.label(w::dim(
                theme,
                &format!(
                    "上次渲染分阶段（合计 {:.1} ms，不含天空预填 / 场景准备；阴影图 0 = 命中缓存 / 未启用）：光栅 {:.1} · 阴影图 {:.1} · SSAO {:.1} · SSR {:.1} · 光追 {:.1} · 大气雾 {:.1} · 天气 {:.1} · 体积光 {:.1} · 后处理 {:.1} ms",
                    sum, pass_ms[0], pass_ms[1], pass_ms[2], pass_ms[3], pass_ms[7], pass_ms[4], pass_ms[8], pass_ms[6], pass_ms[5]
                ),
            ));
        });
        ui.add_space(8.0);
        card(ui, theme, "曝光与色调", None, |ui| {
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "曝光", 60.0);
                w::drag_value(ui, &mut s.exposure, 0.01, 70.0);
                ui.label(w::dim(theme, "0.25–4.0"));
            });
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "暗角", 60.0);
                w::drag_value(ui, &mut s.vignette, 0.01, 70.0);
                ui.label(w::dim(theme, "0–1.0"));
            });
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "色调映射", 60.0);
                if w::chip(ui, theme, "开", s.tonemap).clicked() {
                    s.tonemap = true;
                }
                if w::chip(ui, theme, "关", !s.tonemap).clicked() {
                    s.tonemap = false;
                }
            });
            ui.label(w::dim(theme, "色调映射 = ACES 风格压高光；关掉时超过 1 的线性亮度直接截断。"));
        });
        ui.add_space(8.0);
        card(ui, theme, "阴影", None, |ui| {
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "主光阴影", 60.0);
                if w::chip(ui, theme, "开", s.shadows).clicked() {
                    s.shadows = true;
                }
                if w::chip(ui, theme, "关", !s.shadows).clicked() {
                    s.shadows = false;
                }
            });
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "强度", 60.0);
                w::drag_value(ui, &mut s.shadow_strength, 0.01, 70.0);
                ui.label(w::dim(theme, "0–1.0"));
            });
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "软阴影", 60.0);
                w::drag_value(ui, &mut s.shadow_softness, 0.01, 70.0);
                ui.label(w::dim(theme, "0–1.0"));
            });
            ui.label(w::dim(theme, "1024² 正交深度图；软阴影 = PCSS（16 样本遮挡搜索 + 自适应半径 PCF），靠近遮挡物锐、越远越柔；0 = 固定 3×3 PCF。只压主光直射，环境光与补光不动。"));
        });
        ui.add_space(8.0);
        card(ui, theme, "环境光遮蔽（SSAO）", None, |ui| {
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "SSAO", 60.0);
                if w::chip(ui, theme, "开", s.ssao).clicked() {
                    s.ssao = true;
                }
                if w::chip(ui, theme, "关", !s.ssao).clicked() {
                    s.ssao = false;
                }
            });
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "强度", 60.0);
                w::drag_value(ui, &mut s.ssao_strength, 0.01, 70.0);
                ui.label(w::dim(theme, "0–1.0"));
            });
            ui.label(w::dim(theme, "屏幕空间 12 样本半球 + 3×3 模糊，接触处 / 夹角自然变暗；按像素非自发光权重暗化，发光水晶不受影响。"));
        });
        ui.add_space(8.0);
        card(ui, theme, "屏幕空间反射（SSR）", None, |ui| {
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "SSR", 60.0);
                if w::chip(ui, theme, "开", s.ssr).clicked() {
                    s.ssr = true;
                }
                if w::chip(ui, theme, "关", !s.ssr).clicked() {
                    s.ssr = false;
                }
            });
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "强度", 60.0);
                w::drag_value(ui, &mut s.ssr_strength, 0.01, 70.0);
                ui.label(w::dim(theme, "0–1.0"));
            });
            ui.label(w::dim(theme, "光滑 / 金属表面沿反射向量在深度缓冲里步进（最多 44 步），反射屏幕内可见的场景几何；按 Fresnel × (1−粗糙度)² 衰减并做 3×3 平滑，粗糙度 > 0.8 不参与；屏幕外的反射仍由环境贴图兜底。"));
        });
        ui.add_space(8.0);
        card(ui, theme, "光线追踪（CPU BVH）", None, |ui| {
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "光追", 60.0);
                if w::chip(ui, theme, "开", s.raytrace).clicked() {
                    s.raytrace = true;
                }
                if w::chip(ui, theme, "关", !s.raytrace).clicked() {
                    s.raytrace = false;
                }
            });
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "强度", 60.0);
                w::drag_value(ui, &mut s.rt_strength, 0.01, 70.0);
                ui.label(w::dim(theme, "0–1.0"));
            });
            ui.label(w::dim(theme, "CPU 软件 BVH（中位数划分，叶子 ≤ 4 三角形）+ Möller–Trumbore 求交：对金属 / 光滑像素沿世界反射向量发 1 次反射光线（每像素最多 1 条），命中点按同一套主光阴影 + 材质贴图 + IBL 着色，按 Fresnel × (1−粗糙度)² 混入；开启时替代 SSR（不再叠加屏幕空间反射），未命中保留 IBL 环境反射，粗糙度 > 0.8 不参与。BVH 与阴影图同指纹缓存，场景三角形不变时复用、变了自动重建，关闭光追即释放。纯 CPU 混合光追（反射通道），不是 GPU 硬件光追管线。"));
        });
        ui.add_space(8.0);
        card(ui, theme, "环境光（IBL）", None, |ui| {
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "IBL", 60.0);
                if w::chip(ui, theme, "开", s.ibl).clicked() {
                    s.ibl = true;
                }
                if w::chip(ui, theme, "关", !s.ibl).clicked() {
                    s.ibl = false;
                }
            });
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "强度", 60.0);
                w::drag_value(ui, &mut s.ibl_strength, 0.01, 70.0);
                ui.label(w::dim(theme, "0–2.0"));
            });
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "旋转", 60.0);
                w::drag_value(ui, &mut s.hdri_rot, 0.5, 70.0);
                ui.label(w::dim(theme, "0–360°"));
            });
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "亮度", 60.0);
                w::drag_value(ui, &mut s.hdri_exposure, 0.01, 70.0);
                ui.label(w::dim(theme, "0.1–8.0"));
            });
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "HDRI", 60.0);
                let avail = ui.available_width().max(80.0);
                ui.add(
                    egui::TextEdit::singleline(&mut s.hdri)
                        .hint_text("留空 = 程序化天空")
                        .desired_width((avail - 86.0).max(80.0)),
                );
            });
            ui.horizontal_wrapped(|ui| {
                ui.add_space(10.0);
                ui.spacing_mut().item_spacing = vec2(5.0, 4.0);
                // 示例 / 清除：示例路径相对 assets 目录；拖 .hdr 进窗口也会直接填这里。
                let demo = "hdri/golden_hour.hdr";
                if w::chip(ui, theme, "示例", s.hdri.trim() == demo).clicked() {
                    s.hdri = demo.to_string();
                    s.ibl = true;
                }
                if w::chip(ui, theme, "清除", s.hdri.trim().is_empty()).clicked() {
                    s.hdri.clear();
                }
                ui.label(w::dim(theme, "或把 .hdr 拖进窗口"));
            });
            let status = if hdri_status.trim().is_empty() {
                "未加载 HDRI（程序化天空）"
            } else {
                hdri_status
            };
            let status_col = if status.contains("失败") {
                theme.colors.err
            } else if status.starts_with("已加载") {
                theme.colors.accent
            } else {
                theme.colors.text_3
            };
            ui.label(
                RichText::new(status)
                    .size(11.0)
                    .color(status_col),
            );
            ui.label(w::dim(theme, "程序化天空：暮色地平 / 蓝天顶 / 地面反弹 + 主光太阳光斑。加载等距柱状 .hdr（Radiance RGBE）后：天空背景直接用 HDRI，预滤波 mip 链按粗糙度驱动高光反射，32×16 余弦辐照度图驱动漫反射；旋转 0–360° 绕 +Y 对齐 HDRI 太阳与主光，亮度只缩放 HDRI 天空与环境光；IBL 关 = 环境光与 HDRI 天空一起停，回到上面的背景。"));
        });
        ui.add_space(8.0);
        card(ui, theme, "反射探针", None, |ui| {
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "探针", 60.0);
                if w::chip(ui, theme, "开", s.probe).clicked() {
                    s.probe = true;
                }
                if w::chip(ui, theme, "关", !s.probe).clicked() {
                    s.probe = false;
                }
            });
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "位置 X", 60.0);
                w::drag_value(ui, &mut s.probe_x, 50.0, 70.0);
                ui.label(w::dim(theme, "mm"));
            });
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "位置 Y", 60.0);
                w::drag_value(ui, &mut s.probe_y, 50.0, 70.0);
                ui.label(w::dim(theme, "mm"));
            });
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "位置 Z", 60.0);
                w::drag_value(ui, &mut s.probe_z, 50.0, 70.0);
                ui.label(w::dim(theme, "mm"));
            });
            let pstatus = if probe_status.trim().is_empty() {
                "未启用反射探针（用 HDRI / 程序化环境）"
            } else {
                probe_status
            };
            let pcol = if pstatus.contains("失败") {
                theme.colors.err
            } else if pstatus.starts_with("已捕获") {
                theme.colors.accent
            } else {
                theme.colors.text_3
            };
            ui.label(RichText::new(pstatus).size(11.0).color(pcol));
            ui.label(w::dim(theme, "开启后从探针位置朝 6 个轴向各渲一张 48×48 简版视图（关阴影 / SSAO / SSR / 雾 / 泛光 / 色调映射），重投影成 64×32 等距柱状环境（预滤波 mip + 辐照度）驱动所有物体的 IBL 漫反射与高光反射；天空背景仍按 HDRI / 程序化背景。位置默认 (0, 1600, 0) mm ≈ 水晶簇中心；场景 / 位置 / HDRI 参数变化才重新捕获。"));
        });
        ui.add_space(8.0);
        card(ui, theme, "大气雾", None, |ui| {
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "雾", 60.0);
                if w::chip(ui, theme, "开", s.fog).clicked() {
                    s.fog = true;
                }
                if w::chip(ui, theme, "关", !s.fog).clicked() {
                    s.fog = false;
                }
            });
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "密度", 60.0);
                w::drag_value(ui, &mut s.fog_density, 0.01, 70.0);
                ui.label(w::dim(theme, "0–2.0"));
            });
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "高度衰减", 60.0);
                w::drag_value(ui, &mut s.fog_falloff, 0.01, 70.0);
                ui.label(w::dim(theme, "0–1.0"));
            });
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "太阳散射", 60.0);
                w::drag_value(ui, &mut s.fog_sun, 0.01, 70.0);
                ui.label(w::dim(theme, "0–1.0"));
            });
            ui.label(w::dim(theme, "只雾化几何像素（天空保持原样）：消光 σ = 密度 × 0.018/m，沿视线积分指数高度雾（特征高度 5 m，高度衰减 0 = 均匀距离雾）；雾色取 HDRI 地平线（无 HDRI 用暮色地平线），再叠加主光方向前向散射亮雾。"));
        });
        ui.add_space(8.0);
        card(ui, theme, "体积光（屏幕空间光轴）", None, |ui| {
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "体积光", 60.0);
                if w::chip(ui, theme, "开", s.godrays).clicked() {
                    s.godrays = true;
                }
                if w::chip(ui, theme, "关", !s.godrays).clicked() {
                    s.godrays = false;
                }
            });
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "强度", 60.0);
                w::drag_value(ui, &mut s.godray_strength, 0.01, 70.0);
                ui.label(w::dim(theme, "0–1.0"));
            });
            ui.label(w::dim(theme, "把 HDR 里超过 1.0 的亮像素（HDRI 太阳 / 强高光）在 1/4 分辨率朝最亮区域（亮像素的亮度加权中心）径向拖 24 步（每步 ×0.94 衰减、出界即停），再双线性叠回 HDR 走曝光 / 色调映射；越靠近亮源越亮，画面里没有超过 1.0 的亮源时不生效。纯屏幕空间近似，不读深度遮挡。"));
        });
        ui.add_space(8.0);
        card(ui, theme, "泛光（Bloom）", None, |ui| {
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "强度", 60.0);
                w::drag_value(ui, &mut s.bloom, 0.01, 70.0);
                ui.label(w::dim(theme, "0–2.0"));
            });
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "阈值", 60.0);
                w::drag_value(ui, &mut s.bloom_threshold, 0.01, 70.0);
                ui.label(w::dim(theme, "0.2–4.0"));
            });
            ui.label(w::dim(theme, "只让线性亮度超过阈值的几何像素（自发光水晶等）泛光；1/4 分辨率两次盒式模糊。"));
        });
        ui.add_space(8.0);
        card(ui, theme, "背景", None, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(5.0, 4.0);
                for (i, name) in RenderSettings::BG_LABELS.iter().enumerate() {
                    if w::chip(ui, theme, name, s.bg as usize == i).clicked() {
                        s.bg = i as u8;
                    }
                }
            });
            ui.label(w::dim(theme, "透明 = 背景 alpha 0 透出视口网格；暮色 / 夜空 = 纵向渐变不透明背景。"));
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add_space(10.0);
            if w::chip(ui, theme, "恢复默认", false).clicked() {
                let keep_hdri = s.hdri.clone();
                *s = RenderSettings::default();
                s.hdri = keep_hdri;
            }
        });
    });
    *s = s.clone().sanitized();
    *s != before
}

/// 没接真渲染的旧 demo 右栏用：设置存 egui 临时数据，不落盘。
pub fn draw_render_page_temp(ui: &mut Ui, theme: &Theme) {
    let id = egui::Id::new("trit_render_settings_demo");
    let mut s = ui
        .ctx()
        .data(|d| d.get_temp::<RenderSettings>(id))
        .unwrap_or_default();
    let _ = draw_render_page(ui, theme, &mut s, "", "", [0.0; 9]);
    ui.ctx().data_mut(|d| d.insert_temp(id, s));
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
        draw_libraries_page(ui, theme, &mut self.asset_libs);
    }

    // ───────────────────────────── 地图生成页 ─────────────────────────────
    pub fn map_gen_page(&mut self, ui: &mut Ui, theme: &Theme) {
        if let Some(m) = draw_map_page(ui, theme) {
            self.toast(m);
        }
    }

    // ───────────────────────────── 素材库登记逻辑 ─────────────────────────────
    /// 启动 / 后端改动后重新读取 libraries.toml 并扫描（扫描失败保留登记 + 错误原因）。
    pub fn reload_asset_libs(&mut self) {
        self.asset_libs = load_asset_libs();
    }

    /// 登记一个文件或文件夹为外部素材库；返回给人看的结果。
    pub fn add_asset_library_path(&mut self, path: &std::path::Path) -> Result<String, String> {
        register_scanned(&mut self.asset_libs, path, true)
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
            // v0.85.0：.hdr 拖进窗口 = 直接当 HDRI 环境贴图（Blender 式），不登记成素材库。
            let is_hdr = p
                .extension()
                .map(|e| e.to_string_lossy().eq_ignore_ascii_case("hdr"))
                .unwrap_or(false);
            if is_hdr {
                if let Some(k) = self.kernel.as_mut() {
                    let full = p.display().to_string();
                    k.renderer.settings.hdri = full.clone();
                    k.renderer.settings.ibl = true;
                    let name = p
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or(full);
                    msgs.push(format!("HDRI 环境：{name}（下一帧加载）"));
                } else {
                    msgs.push("HDRI 需要先打开场景工作区".to_string());
                }
                continue;
            }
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
                    format!("松手登记素材库（.hdr 直接当 HDRI 天空）· 共 {} 个文件", n),
                    egui::FontId::proportional(15.0),
                    theme.colors.text_1,
                );
                p.text(
                    rect.center() + vec2(0.0, 14.0),
                    Align2::CENTER_CENTER,
                    "文件夹 / 贴图 / 模型 / 特效 / .blend / .hdr（HDRI 天空）都行 · 后端 `--backend import` 同样可登记",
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
        assert_eq!(SCENE_TABS.len(), 5);
        assert!(SCENE_TABS[1].icon == Icon::Shield);
        // v0.79.0：地图页排在约束之后、素材库之前；v0.80.0：渲染页排最后
        assert_eq!(SCENE_TABS[2].label, "地图生成");
        assert!(SCENE_TABS[2].icon == Icon::Map);
        assert!(SCENE_TABS[3].icon == Icon::Folder);
        assert_eq!(SCENE_TABS[4].label, "渲染");
        assert!(SCENE_TABS[4].icon == Icon::Sliders);
        assert!(VFX_TABS[0].icon == Icon::Spark);
    }

    #[test]
    fn s82_register_scanned_adds_dedupes_and_scans_blend() {
        let dir = std::env::temp_dir().join(format!("trit_s82_lib_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("fire.png"), b"\x89PNG\r\n\x1a\nfake").unwrap();
        std::fs::write(dir.join("sub").join("hero.glb"), b"glTFfake").unwrap();
        // 64 位小端 Blender 4.05 头
        let mut blend = Vec::new();
        blend.extend_from_slice(b"BLENDER-v405");
        blend.extend_from_slice(&[0u8; 16]);
        std::fs::write(dir.join("scene.blend"), &blend).unwrap();
        let mut libs: Vec<AssetLibrary> = Vec::new();
        let msg = register_scanned(&mut libs, &dir, false).expect("登记应成功");
        assert!(msg.contains("已登记素材库"), "{msg}");
        assert_eq!(libs.len(), 1);
        assert!(libs[0].entries.iter().any(|e| e.kind == AssetKind::Blender && e.blend.is_some()));
        assert!(libs[0].entries.iter().any(|e| e.kind == AssetKind::Texture));
        // 同一路径再登记一次：不重复追加
        let msg2 = register_scanned(&mut libs, &dir, false).expect("重复登记不报错");
        assert!(msg2.contains("已在列表"), "{msg2}");
        assert_eq!(libs.len(), 1);
        // 不存在的路径：报错，不污染列表
        let err = register_scanned(&mut libs, &dir.join("nope"), false);
        assert!(err.is_err());
        assert_eq!(libs.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn s82_map_page_icon_and_default_params() {
        // 地图页默认参数与地图模块默认值一致；四个风格都在 ALL 里
        let p = MapGenParams::default();
        assert_eq!(p.style, MapStyle::Island);
        assert_eq!(MapStyle::ALL.len(), 4);
        for st in MapStyle::ALL {
            assert!(!st.label().is_empty() && !st.key().is_empty());
            assert_eq!(MapStyle::from_key(st.key()), Some(st));
        }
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
    fn s83_render_settings_presets_and_sanitize() {
        assert_eq!(RenderSettings::PRESETS.len(), 4);
        assert_eq!(RenderSettings::BG_LABELS.len(), 3);
        // 默认：色调映射开、背景透明、有微弱泛光与暗角、主光阴影开
        let d = RenderSettings::default();
        assert!(d.tonemap && d.bg == 0 && d.bloom > 0.0 && d.vignette > 0.0);
        assert!(d.shadows && d.shadow_strength > 0.0 && d.shadow_softness > 0.0);
        assert!(d.ssao && d.ssao_strength > 0.0);
        assert!(d.ibl && d.ibl_strength > 0.0);
        assert!(d.ssr && d.ssr_strength > 0.0);
        // 干净预设：关掉全部后处理
        let clean = RenderSettings::preset(3);
        assert!(!clean.tonemap && clean.bloom == 0.0 && clean.vignette == 0.0 && clean.bg == 0);
        // 越界 / NaN 夹紧回合法范围
        let bad = RenderSettings {
            exposure: f32::NAN,
            tonemap: true,
            bloom: 99.0,
            bloom_threshold: -5.0,
            vignette: 3.0,
            bg: 9,
            shadows: true,
            shadow_strength: f32::INFINITY,
            shadow_softness: f32::NAN,
            ssao: true,
            ssao_strength: f32::NAN,
            ibl: true,
            ibl_strength: f32::NAN,
            hdri: "  hdri/golden_hour.hdr  ".to_string(),
            ssr: true,
            ssr_strength: f32::NAN,
            hdri_rot: f32::NAN,
            hdri_exposure: f32::NAN,
            fog: true,
            fog_density: f32::NAN,
            fog_falloff: f32::INFINITY,
            fog_sun: -3.0,
            probe: true,
            probe_x: f32::NAN,
            probe_y: 999_999.0,
            probe_z: f32::INFINITY,
            render_scale: f32::NAN,
            godrays: true,
            godray_strength: f32::NAN,
            raytrace: true,
            rt_strength: f32::NAN,
            weather: 99,
            weather_intensity: f32::NAN,
            weather_wind: f32::INFINITY,
            weather_temp_c: f32::NAN,
            weather_snow_cover: 9.0,
            weather_anim: true,
            weather_time: f32::NAN,
        }
        .sanitized();
        assert_eq!(bad.exposure, 1.0);
        assert_eq!(bad.bloom, 2.0);
        assert_eq!(bad.bloom_threshold, 0.2);
        assert_eq!(bad.vignette, 1.0);
        assert_eq!(bad.bg, 2);
        assert_eq!(bad.shadow_strength, 0.78);
        assert_eq!(bad.shadow_softness, 0.55);
        assert_eq!(bad.ssao_strength, 0.65);
        assert_eq!(bad.ibl_strength, 0.65);
        assert_eq!(bad.hdri, "hdri/golden_hour.hdr", "HDRI 路径应去首尾空白");
        assert_eq!(bad.ssr_strength, 0.65, "SSR 强度 NaN 夹回默认");
        assert_eq!(bad.hdri_rot, 0.0, "HDRI 旋转 NaN 回 0");
        assert_eq!(bad.hdri_exposure, 1.0, "HDRI 亮度 NaN 回 1");
        assert_eq!(bad.fog_density, 0.45, "雾密度 NaN 夹回默认");
        assert_eq!(bad.fog_falloff, 0.50, "高度衰减 +∞ 非有限回默认");
        assert_eq!(bad.fog_sun, 0.0, "太阳散射负数夹到 0");
        assert_eq!(bad.probe_x, 0.0, "探针 X NaN 回默认 0");
        assert_eq!(bad.probe_y, 200_000.0, "探针 Y 越界夹到 200000");
        assert_eq!(bad.probe_z, 0.0, "探针 Z 非有限回默认 0");
        assert_eq!(bad.render_scale, 1.0, "渲染缩放 NaN 回默认 1.0");
        assert_eq!(d.render_scale, 1.0, "默认渲染缩放 1.0");
        assert_eq!(bad.godray_strength, 0.55, "体积光强度 NaN 回默认 0.55");
        assert!(!d.godrays, "默认不开体积光");
        assert_eq!(bad.rt_strength, 0.85, "光追强度 NaN 回默认 0.85");
        assert!(!d.raytrace, "默认不开光追");
        // v0.94.0：天气字段夹紧 / 默认关
        assert_eq!(bad.weather, 5, "天气预设越界夹到暴风雪索引 5");
        assert_eq!(bad.weather_intensity, 1.0, "天气强度 NaN 回默认 1.0");
        assert_eq!(bad.weather_wind, 2.0, "风速 +∞ 回默认 2.0 m/s");
        assert_eq!(bad.weather_temp_c, 18.0, "气温 NaN 回默认 18°C");
        assert_eq!(bad.weather_snow_cover, 1.0, "积雪越界夹到 1.0");
        assert_eq!(bad.weather_time, 0.0, "天气时间 NaN 回 0");
        assert_eq!(d.weather, 0, "默认晴（天气通道关）");
        assert!(d.weather_anim, "默认开天气动画");
        assert!(!d.probe, "默认反射探针关");
        assert_eq!((d.probe_x, d.probe_y, d.probe_z), (0.0, 1600.0, 0.0), "探针默认位置 (0,1600,0)");
        assert!(!d.fog, "默认大气雾关");
        // 指纹：参数变化 → 键变化（含阴影 / SSAO 开关与强度）；+0.0 与 -0.0 归一后相同
        assert_ne!(d.key(), clean.key());
        let mut no_sh = d.clone();
        no_sh.shadows = false;
        assert_ne!(no_sh.key(), d.key());
        let mut weak_sh = d.clone();
        weak_sh.shadow_strength = 0.3;
        assert_ne!(weak_sh.key(), d.key());
        let mut sharp_sh = d.clone();
        sharp_sh.shadow_softness = 0.0;
        assert_ne!(sharp_sh.key(), d.key());
        let mut no_ao = d.clone();
        no_ao.ssao = false;
        assert_ne!(no_ao.key(), d.key());
        let mut weak_ao = d.clone();
        weak_ao.ssao_strength = 0.2;
        assert_ne!(weak_ao.key(), d.key());
        let mut no_ibl = d.clone();
        no_ibl.ibl = false;
        assert_ne!(no_ibl.key(), d.key());
        let mut weak_ibl = d.clone();
        weak_ibl.ibl_strength = 0.2;
        assert_ne!(weak_ibl.key(), d.key());
        // v0.85.0：HDRI 路径进缓存键（换路径 → 重渲；首尾空白不算改动）
        let mut with_hdri = d.clone();
        with_hdri.hdri = "hdri/golden_hour.hdr".to_string();
        assert_ne!(with_hdri.key(), d.key());
        let mut same_hdri = with_hdri.clone();
        same_hdri.hdri = "  hdri/golden_hour.hdr  ".to_string();
        assert_eq!(same_hdri.key(), with_hdri.key());
        // v0.86.0：SSR 开关与强度进缓存键
        let mut no_ssr = d.clone();
        no_ssr.ssr = false;
        assert_ne!(no_ssr.key(), d.key());
        let mut weak_ssr = d.clone();
        weak_ssr.ssr_strength = 0.2;
        assert_ne!(weak_ssr.key(), d.key());
        // v0.86.0：HDRI 旋转角（环绕 0–360）与亮度（夹 0.1–8.0）进缓存键
        let mut rot = d.clone();
        rot.hdri_rot = 130.0;
        assert_ne!(rot.key(), d.key());
        let mut rot_wrap = d.clone();
        rot_wrap.hdri_rot = -30.0;
        assert_eq!(rot_wrap.sanitized().hdri_rot, 330.0, "负角度应环绕到 0–360");
        let mut rot_720 = d.clone();
        rot_720.hdri_rot = 720.0;
        assert_eq!(rot_720.sanitized().hdri_rot, 0.0);
        let mut dim = d.clone();
        dim.hdri_exposure = 0.4;
        assert_ne!(dim.key(), d.key());
        let mut bright = d.clone();
        bright.hdri_exposure = 99.0;
        assert_eq!(bright.sanitized().hdri_exposure, 8.0);
        // v0.87.0：大气雾开关 / 密度 / 高度衰减 / 太阳散射进缓存键与夹紧
        let mut fog = d.clone();
        fog.fog = true;
        assert_ne!(fog.key(), d.key());
        let mut fog_d = d.clone();
        fog_d.fog_density = 1.4;
        assert_ne!(fog_d.key(), d.key());
        let mut fog_f = d.clone();
        fog_f.fog_falloff = 0.9;
        assert_ne!(fog_f.key(), d.key());
        let mut fog_s = d.clone();
        fog_s.fog_sun = 0.2;
        assert_ne!(fog_s.key(), d.key());
        let mut fog_hi = d.clone();
        fog_hi.fog_density = 9.0;
        assert_eq!(fog_hi.sanitized().fog_density, 2.0);
        let movie = RenderSettings::preset(1);
        assert!(movie.fog && movie.fog_density > 0.0 && movie.fog_sun > 0.0, "电影预设默认开雾");
        // v0.88.0：反射探针开关与位置进缓存键与夹紧
        let mut pr = d.clone();
        pr.probe = true;
        assert_ne!(pr.key(), d.key());
        let mut prx = d.clone();
        prx.probe_x = 1200.0;
        assert_ne!(prx.key(), d.key());
        let mut pry = d.clone();
        pry.probe_y = 2200.0;
        assert_ne!(pry.key(), d.key());
        let mut prz = d.clone();
        prz.probe_z = -900.0;
        assert_ne!(prz.key(), d.key());
        let mut pr_hi = d.clone();
        pr_hi.probe_x = -999_999.0;
        assert_eq!(pr_hi.sanitized().probe_x, -200_000.0);
        assert!(!RenderSettings::preset(1).probe, "电影预设默认不开探针，保留 HDRI 环境");
        // v0.89.0：渲染缩放（0.5–1.0）进缓存键与夹紧
        let mut sc = d.clone();
        sc.render_scale = 0.75;
        assert_ne!(sc.key(), d.key());
        let mut sc_lo = d.clone();
        sc_lo.render_scale = 0.2;
        assert_eq!(sc_lo.sanitized().render_scale, 0.5);
        let mut sc_hi = d.clone();
        sc_hi.render_scale = 3.0;
        assert_eq!(sc_hi.sanitized().render_scale, 1.0);
        assert_eq!(RenderSettings::preset(1).render_scale, 1.0, "电影预设默认原生分辨率");
        // v0.92.0：体积光开关与强度进缓存键；电影预设默认开
        assert!(RenderSettings::preset(1).godrays, "电影预设默认开体积光");
        let mut gr = d.clone();
        gr.godrays = true;
        assert_ne!(gr.key(), d.key());
        let mut grs = d.clone();
        grs.godray_strength = 0.85;
        assert_ne!(grs.key(), d.key());
        let mut gr_lo = d.clone();
        gr_lo.godray_strength = -3.0;
        assert_eq!(gr_lo.sanitized().godray_strength, 0.0);
        let mut gr_hi = d.clone();
        gr_hi.godray_strength = 9.0;
        assert_eq!(gr_hi.sanitized().godray_strength, 1.0);
        // v0.93.0：光追开关与强度进缓存键；电影预设默认开光追；夹紧 0..1
        assert!(RenderSettings::preset(1).raytrace, "电影预设默认开光追");
        assert!(!RenderSettings::preset(2).raytrace && !RenderSettings::preset(3).raytrace);
        let mut rt = d.clone();
        rt.raytrace = true;
        assert_ne!(rt.key(), d.key());
        let mut rts = d.clone();
        rts.rt_strength = 0.5;
        assert_ne!(rts.key(), d.key());
        let mut rt_lo = d.clone();
        rt_lo.rt_strength = -3.0;
        assert_eq!(rt_lo.sanitized().rt_strength, 0.0);
        let mut rt_hi = d.clone();
        rt_hi.rt_strength = 9.0;
        assert_eq!(rt_hi.sanitized().rt_strength, 1.0);
        // v0.94.0：天气预设 / 强度 / 风 / 气温 / 积雪 / 动画 / 30 fps 时间相位进缓存键
        assert_eq!(crate::weather::PRESET_LABELS.len(), 6);
        assert!(!RenderSettings::preset(1).weather_anim.eq(&false), "预设保留默认天气动画开");
        assert_eq!(RenderSettings::preset(1).weather, 0, "电影预设默认天气晴（关）");
        assert_eq!(RenderSettings::preset(2).weather, 0);
        assert_eq!(RenderSettings::preset(3).weather, 0);
        let mut w = d.clone();
        crate::weather::apply_preset(&mut w, 5);
        assert_eq!(w.weather, 5);
        assert_ne!(w.key(), d.key(), "切到暴风雪应改变缓存键");
        let mut wo = d.clone();
        crate::weather::apply_preset(&mut wo, 1);
        assert_ne!(wo.key(), d.key());
        let mut wi = w.clone();
        wi.weather_intensity = 0.6;
        assert_ne!(wi.key(), w.key(), "天气强度应进缓存键");
        let mut ww = w.clone();
        ww.weather_wind = 12.0;
        assert_ne!(ww.key(), w.key(), "风速应进缓存键");
        let mut wt = w.clone();
        wt.weather_temp_c = -2.0;
        assert_ne!(wt.key(), w.key(), "气温应进缓存键");
        let mut ws = w.clone();
        ws.weather_snow_cover = 0.3;
        assert_ne!(ws.key(), w.key(), "积雪应进缓存键");
        // 动画开：时间以 30 fps 量化进键；动画关：时间不进键
        let mut wa = w.clone();
        wa.weather_anim = true;
        wa.weather_time = 0.01;
        let mut wb = w.clone();
        wb.weather_anim = true;
        wb.weather_time = 0.02;
        assert_eq!(wa.key(), wb.key(), "同一 1/30 s 槽内时间不改变缓存键");
        let mut wc = wb.clone();
        wc.weather_time = 0.05;
        assert_ne!(wc.key(), wb.key(), "跨 1/30 s 槽应改变缓存键");
        let mut woff = w.clone();
        woff.weather_anim = false;
        woff.weather_time = 1.0;
        let mut woff2 = w.clone();
        woff2.weather_anim = false;
        woff2.weather_time = 2.0;
        assert_eq!(woff.key(), woff2.key(), "关动画时时间相位不进键");
        assert_ne!(woff.key(), wc.key(), "动画开关本身进键");
        // 预设默认值合理
        let mut b = RenderSettings::default();
        crate::weather::apply_preset(&mut b, 5);
        assert!(b.weather_temp_c < -10.0 && b.weather_wind > 15.0 && b.weather_snow_cover > 0.9);
        crate::weather::apply_preset(&mut b, 4);
        assert!(b.weather_temp_c < 0.0 && b.weather_snow_cover > 0.3);
        let mut z = clean.clone();
        z.vignette = -0.0;
        assert_eq!(z.key(), clean.key());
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