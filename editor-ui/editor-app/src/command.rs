//! 命令面板（⌘K）：全屏暗罩 + 顶部居中液态玻璃面板（白名单浮层）。
//! 命令清单来自 [`crate::cmd`] 的统一命令表（菜单栏 / 右键菜单 / 快捷键一览同一来源），
//! 再加上「选中实体 / 打开特效 / 打开动作」这类带下标的动态项。

use crate::app::EditorApp;
use crate::cmd::{self, Exec};
use eframe::egui::{
    self, pos2, vec2, Align, Align2, Color32, CornerRadius, FontId, Layout, Margin, RichText, Sense,
    TextEdit,
};
use ui_kit::motion;
use ui_kit::theme::{Colors, Theme};
use ui_kit::widgets as w;

#[derive(Default)]
pub struct PaletteState {
    pub open: bool,
    pub query: String,
    pub selected: usize,
    pub focus: bool,
    /// 面板打开的时刻（ctx time，秒）——进出场动效 200ms ease-out 用
    pub opened_at: f64,
    pub just_opened: bool,
}

pub fn open(app: &mut EditorApp) {
    // 命令面板会列出全部特效（懒加载：打开前先补全外部特效库）
    app.vfx.ensure_lib_loaded();
    app.palette.open = true;
    app.palette.query.clear();
    app.palette.selected = 0;
    app.palette.focus = true;
    app.palette.just_opened = true;
    app.ctx_menu.close();
}

pub fn toggle(app: &mut EditorApp) {
    if app.palette.open {
        app.palette.open = false;
    } else {
        open(app);
    }
}

struct PalItem {
    title: String,
    group: &'static str,
    key: String,
    search: String,
    exec: Exec,
}

fn push_item(items: &mut Vec<PalItem>, title: String, group: &'static str, key: &str, kw: &str, exec: Exec) {
    let search = format!("{} {} {} {}", title, group, key, kw).to_lowercase();
    items.push(PalItem {
        title,
        group,
        key: key.to_string(),
        search,
        exec,
    });
}

pub fn show(app: &mut EditorApp, ctx: &egui::Context, theme: &Theme) {
    if !app.palette.open {
        return;
    }
    let screen = ctx.screen_rect();

    // 进场动效：200ms ease-out（透明度 + 上移 12px 收回）；「减少动效」时直接到位
    let now = ctx.input(|i| i.time);
    if app.palette.just_opened {
        app.palette.opened_at = now;
        app.palette.just_opened = false;
    }
    let age = (now - app.palette.opened_at).max(0.0) as f32;
    let raw = if motion::reduced(ctx) {
        1.0
    } else {
        (age / (motion::POPUP_MS as f32 / 1000.0)).clamp(0.0, 1.0)
    };
    let e = motion::ease_out(raw);
    if e < 1.0 {
        ctx.request_repaint();
    }

    // ── 1 · 全屏暗罩（点空白关闭）
    egui::Area::new(egui::Id::new("palette_dim"))
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let resp = ui.allocate_rect(screen, Sense::click());
            ui.painter().rect_filled(
                screen,
                CornerRadius::ZERO,
                Color32::from_rgba_unmultiplied(0, 0, 0, (116.0 * e).round() as u8),
            );
            if resp.clicked() {
                app.palette.open = false;
            }
        });
    if !app.palette.open {
        return;
    }

    // ── 2 · 构建清单：统一命令表 + 动态项
    let mut items: Vec<PalItem> = Vec::new();
    for c in cmd::ALL.iter().chain(cmd::FIXES.iter()) {
        let s = cmd::spec(*c);
        push_item(&mut items, s.title.to_string(), s.group, s.key, s.keywords, Exec::Cmd(*c));
    }
    for i in 0..app.scene.entities.len() {
        let name = app.scene.entities[i].name;
        push_item(
            &mut items,
            format!("选中实体：{}", name),
            "场景",
            "",
            "entity shiti xuanzhong",
            Exec::SelectEntity(i),
        );
    }
    for (i, e) in app.vfx.effects.iter().enumerate() {
        push_item(
            &mut items,
            format!("打开特效：{}", e.display_name(app.vfx.name_en)),
            "特效",
            "",
            "effect texiao dakai",
            Exec::OpenEffect(i),
        );
    }
    for i in 0..app.anim.clips.len() {
        let name = app.anim.clips[i].name;
        push_item(
            &mut items,
            format!("打开动作：{}", name),
            "动画",
            "",
            "clip dongzuo dakai",
            Exec::OpenClip(i),
        );
        push_item(
            &mut items,
            format!("追加动作到剪辑序列：{}", name),
            "动画",
            "",
            "clip append zhuijia",
            Exec::AppendClip(i),
        );
    }
    // 插件命令：已启用插件贡献的（内建转发 / 外部脚本）
    for (pi, ci, title, tip, pname) in app.plugins.enabled_command_list() {
        push_item(
            &mut items,
            format!("插件 · {}（{}）", title, pname),
            "插件",
            "",
            &format!("plugin chajian {} {}", pname, tip),
            Exec::PluginCmd(pi, ci),
        );
    }

    let q = app.palette.query.trim().to_lowercase();
    let filtered: Vec<usize> = items
        .iter()
        .enumerate()
        .filter(|(_, c)| q.is_empty() || c.search.contains(&q))
        .map(|(i, _)| i)
        .collect();

    // ── 3 · 键盘导航
    if !filtered.is_empty() {
        let len = filtered.len();
        let mut sel = app.palette.selected.min(len - 1);
        if ctx.input(|i| i.key_pressed(egui::Key::ArrowDown)) {
            sel = (sel + 1) % len;
        }
        if ctx.input(|i| i.key_pressed(egui::Key::ArrowUp)) {
            sel = (sel + len - 1) % len;
        }
        app.palette.selected = sel;
    } else {
        app.palette.selected = 0;
    }

    let mut execute: Option<usize> = None;

    // ── 4 · 玻璃面板（上移 12px 收回 + 淡入）
    let area_w = 580.0f32.min(screen.width() - 32.0);
    let pos = pos2(
        screen.center().x - area_w / 2.0,
        screen.top() + 110.0 - (1.0 - e) * 12.0,
    );
    egui::Area::new(egui::Id::new("palette"))
        .order(egui::Order::Tooltip)
        .fixed_pos(pos)
        .show(ctx, |ui| {
            ui.set_width(area_w);
            ui.set_opacity(0.25 + 0.75 * e);
            ui_kit::glass::glass_show(
                ui,
                theme,
                ui_kit::glass::glass_frame(theme).inner_margin(Margin::same(12)),
                |ui| {
                    ui.set_width(area_w - 24.0);

                    // 搜索行
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("⌘K")
                                .size(11.0)
                                .strong()
                                .color(theme.colors.accent),
                        );
                        ui.add_space(2.0);
                        let edit = ui.add(
                            TextEdit::singleline(&mut app.palette.query)
                                .frame(false)
                                .text_color(theme.colors.text_1)
                                .hint_text(
                                    RichText::new("搜索命令、场景、实体、特效、动作、快捷键…")
                                        .size(13.0)
                                        .color(theme.colors.text_3),
                                )
                                .desired_width(f32::INFINITY),
                        );
                        if app.palette.focus {
                            edit.request_focus();
                            app.palette.focus = false;
                        }
                        if edit.changed() {
                            app.palette.selected = 0;
                        }
                    });
                    ui.add_space(6.0);
                    ui.separator();
                    ui.add_space(2.0);

                    // 结果列表
                    let selected = app.palette.selected;
                    egui::ScrollArea::vertical()
                        .max_height(360.0)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            if filtered.is_empty() {
                                w::empty_hint(
                                    ui,
                                    theme,
                                    "没有匹配的命令",
                                    "试试「运行」「玩家」「火焰」「快捷键」",
                                );
                            }
                            ui.spacing_mut().item_spacing.y = 2.0;
                            for (rank, &ci) in filtered.iter().enumerate() {
                                let c = &items[ci];
                                let sel = rank == selected;
                                let (rect, resp) = ui.allocate_exact_size(
                                    vec2(ui.available_width(), 32.0),
                                    Sense::click(),
                                );
                                if sel {
                                    ui.painter().rect_filled(
                                        rect,
                                        CornerRadius::same(6),
                                        Colors::alpha(theme.colors.accent, 40),
                                    );
                                } else if resp.hovered() {
                                    ui.painter().rect_filled(
                                        rect,
                                        CornerRadius::same(6),
                                        theme.colors.bg_hover,
                                    );
                                }
                                ui.painter().text(
                                    pos2(rect.left() + 12.0, rect.center().y),
                                    Align2::LEFT_CENTER,
                                    &c.title,
                                    FontId::proportional(13.0),
                                    if sel {
                                        theme.colors.text_1
                                    } else {
                                        theme.colors.text_2
                                    },
                                );
                                let right = if !c.key.is_empty() {
                                    (c.key.as_str(), FontId::monospace(11.0), theme.colors.text_2)
                                } else {
                                    (c.group, FontId::proportional(11.0), theme.colors.text_3)
                                };
                                ui.painter().text(
                                    pos2(rect.right() - 12.0, rect.center().y),
                                    Align2::RIGHT_CENTER,
                                    right.0,
                                    right.1,
                                    right.2,
                                );
                                if resp.clicked() {
                                    execute = Some(ci);
                                }
                            }
                        });

                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        w::keycap(ui, theme, "↑");
                        w::keycap(ui, theme, "↓");
                        ui.label(w::dim(theme, "选择"));
                        ui.add_space(4.0);
                        w::keycap(ui, theme, "Enter");
                        ui.label(w::dim(theme, "执行"));
                        ui.add_space(4.0);
                        w::keycap(ui, theme, "esc");
                        ui.label(w::dim(theme, "关闭"));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(w::dim(theme, format!("{} 条命令", filtered.len())));
                        });
                    });
                },
            );
        });

    // ── 5 · 执行（统一走 cmd::run_exec）
    if ctx.input(|i| i.key_pressed(egui::Key::Enter)) {
        if let Some(&ci) = filtered.get(app.palette.selected) {
            execute = Some(ci);
        }
    }
    if let Some(ci) = execute {
        app.palette.open = false;
        let ex = items[ci].exec;
        cmd::run_exec(app, ex);
    }
}