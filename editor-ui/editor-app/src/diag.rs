//! 全局「体检」：把动画区原来那张「动作一致性检查」卡升格成三个工作区共用的一套诊断。
//!
//! - [`collect`] 只读当前工作区的数据，产出一组 `Diag`（√ / ! + 一句话 + 明细 + 一键修 + 去看）
//! - 状态栏胶囊（[`status_pill`]）显示 `√ 体检 5/5`，有没过的变黄；计数变化时会闪一下（动效 token 140ms）
//! - 点开是浮在画布上的玻璃抽屉（[`show_drawer`]）：白名单浮层，不进常驻面板
//! - 「修复」走的是普通命令（[`crate::cmd::run`]）——动画里修完能 Ctrl+Z 撤销

use crate::anim::Fix;
use crate::app::{EditorApp, Workspace};
use crate::cmd::{self, Cmd, Exec};
use crate::scene::EntityKind;
use eframe::egui::{self, Align, Layout, Margin, RichText, Stroke};
use ui_kit::theme::{Colors, Theme};
use ui_kit::widgets as w;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Sev {
    Ok,
    Warn,
}

pub struct Diag {
    pub sev: Sev,
    pub title: String,
    pub detail: String,
    /// (点击后执行的命令, chip 文案)
    pub fix: Option<(Exec, &'static str)>,
    pub go: Option<(Exec, &'static str)>,
}

fn ok(title: impl Into<String>, detail: impl Into<String>) -> Diag {
    Diag {
        sev: Sev::Ok,
        title: title.into(),
        detail: detail.into(),
        fix: None,
        go: None,
    }
}

fn warn(
    title: impl Into<String>,
    detail: impl Into<String>,
    fix: Option<(Exec, &'static str)>,
    go: Option<(Exec, &'static str)>,
) -> Diag {
    Diag {
        sev: Sev::Warn,
        title: title.into(),
        detail: detail.into(),
        fix,
        go,
    }
}

pub fn collect(app: &EditorApp) -> Vec<Diag> {
    let mut v = match app.workspace {
        Workspace::Scene => scene_diags(app),
        Workspace::Vfx => vfx_diags(app),
        Workspace::Anim => anim_diags(app),
    };
    // A3：插件检查（三个工作区都挂上）：清单错误 / 脚本缺失 / 已停用但场景还在用它的组件
    v.extend(plugin_diags(app));
    v
}

/// 插件体检：
/// - 有插件清单读不了 / 校验不过 → 每条一个黄色 !（「去看」打开插件管理器）；
/// - 已启用插件的 shell 命令引用的脚本文件（.ps1 / .py / …）不存在 → 「脚本缺失」；
/// - 插件停用了、但场景里还有实体带它的组件 → 「已停用但场景还在用」；
/// - 都没问题 → 一条 √ 汇总（已发现 / 已启用 / 停用 / 贡献多少命令和组件模板）。
fn plugin_diags(app: &EditorApp) -> Vec<Diag> {
    let reg = &app.plugins;
    let mut v = Vec::new();
    let n = reg.plugins.len();
    if n == 0 {
        v.push(ok(
            "插件：没有发现插件",
            format!(
                "{} 下没有 plugin.toml（放进去后 插件 → 插件管理器 → 重新扫描）",
                reg.dir.display()
            ),
        ));
        return v;
    }
    let usage = crate::plugins::scene_component_usage(app);
    let mut any_warn = false;
    for p in reg.enabled() {
        for c in &p.manifest.commands {
            if c.kind != crate::plugins::CommandKind::Shell {
                continue;
            }
            if let Some(missing) = crate::plugins::missing_script(p, c) {
                any_warn = true;
                v.push(warn(
                    format!("插件「{}」脚本缺失", p.manifest.name),
                    format!(
                        "命令「{}」要跑的 {} 不在插件目录里（{}）",
                        c.title,
                        missing,
                        p.dir.display()
                    ),
                    None,
                    Some((Exec::Cmd(Cmd::EditPlugins), "去看")),
                ));
            }
        }
    }
    for p in &reg.plugins {
        if let Some(e) = &p.error {
            any_warn = true;
            let short: String = if e.chars().count() > 96 {
                format!("{}…", e.chars().take(95).collect::<String>())
            } else {
                e.clone()
            };
            v.push(warn(
                format!("插件「{}」清单有错", p.manifest.name),
                format!("{short}（改好 plugin.toml 后 插件 → 重新扫描）"),
                None,
                Some((Exec::Cmd(Cmd::EditPlugins), "去看")),
            ));
        } else if !p.enabled {
            let used = crate::plugins::plugin_component_usage(&usage, p);
            if !used.is_empty() {
                any_warn = true;
                let list = used
                    .iter()
                    .map(|(name, c)| format!("{name} × {c}"))
                    .collect::<Vec<_>>()
                    .join("、");
                v.push(warn(
                    format!("插件「{}」已停用，但场景还在用它的组件", p.manifest.name),
                    format!("{list} 仍留在场景里（检视器不再有默认值芯片）"),
                    None,
                    Some((Exec::Cmd(Cmd::EditPlugins), "去看")),
                ));
            }
        }
    }
    if !any_warn {
        let on = reg.plugins.iter().filter(|p| p.enabled).count();
        let bad = reg.plugins.iter().filter(|p| !p.ok()).count();
        let off = n - on - bad;
        let ncmd: usize = reg.enabled().map(|p| p.manifest.commands.len()).sum();
        let ncomp: usize = reg.enabled().map(|p| p.manifest.components.len()).sum();
        v.push(ok(
            "插件状态正常",
            format!(
                "已发现 {n} 个 · 已启用 {on} · 停用 {off} · 错误 0 · 贡献 {ncmd} 条命令 / {ncomp} 个组件模板"
            ),
        ));
    }
    v
}

pub fn workspace_label(ws: Workspace) -> &'static str {
    match ws {
        Workspace::Scene => "场景",
        Workspace::Vfx => "特效",
        Workspace::Anim => "动画",
    }
}

fn scene_diags(app: &EditorApp) -> Vec<Diag> {
    let mut v = Vec::new();
    let s = &app.scene;
    let find = |k: EntityKind| s.entities.iter().position(|e| e.kind == k);

    // 1 · 玩家是否就位
    match find(EntityKind::Player) {
        Some(i) => v.push(Diag {
            go: Some((Exec::SelectEntity(i), "去看")),
            ..ok("玩家已就位", "出生点、摄像机、玩家都在场景里")
        }),
        None => v.push(warn(
            "场景里没有玩家",
            "加一个玩家实体，运行后才能操控",
            None,
            Some((Exec::Cmd(Cmd::Tool(1)), "去看")),
        )),
    }

    // 2 · 摄像机 FOV
    let fov = s.fov;
    if (40.0..=100.0).contains(&fov) {
        v.push(ok(
            "摄像机视野正常",
            format!("FOV {:.0}°（建议 40°–100°）", fov),
        ));
    } else {
        v.push(warn(
            "摄像机视野超出范围",
            format!("FOV {:.0}° 会把画面边缘拉花（建议 40°–100°）", fov),
            Some((Exec::Cmd(Cmd::FixFov), "修复")),
            find(EntityKind::Camera).map(|i| (Exec::SelectEntity(i), "去看")),
        ));
    }

    // 3 · 主光强度
    let li = s.light_intensity;
    if (0.5..=4.0).contains(&li) {
        v.push(ok(
            "主光强度正常",
            format!("强度 {:.2}（建议 0.5–4.0）", li),
        ));
    } else {
        let hint = if li > 4.0 { "会过曝" } else { "场景会太黑" };
        v.push(warn(
            "主光强度超出范围",
            format!("强度 {:.2} {}（建议 0.5–4.0）", li, hint),
            Some((Exec::Cmd(Cmd::FixLight), "修复")),
            find(EntityKind::Light).map(|i| (Exec::SelectEntity(i), "去看")),
        ));
    }

    // 4 · 敌人生命值
    let hp = s.hp;
    if hp > 0.0 {
        v.push(ok("敌人生命值有效", format!("生命值 {:.0}（> 0）", hp)));
    } else {
        v.push(warn(
            "敌人生命值 ≤ 0",
            format!("生命值 {:.0}：一碰就死，或者永远死不了", hp),
            Some((Exec::Cmd(Cmd::FixHp), "修复")),
            find(EntityKind::Enemy).map(|i| (Exec::SelectEntity(i), "去看")),
        ));
    }

    // 5 · 实体预算
    let n = s.entities.len();
    if n <= 64 {
        v.push(ok(
            "实体数量在预算内",
            format!("{} / 64 个实体", n),
        ));
    } else {
        v.push(warn(
            "实体数量超出预算",
            format!("{} 个实体（预算 64）：视口会变卡", n),
            None,
            None,
        ));
    }
    v
}

fn vfx_diags(app: &EditorApp) -> Vec<Diag> {
    let mut v = Vec::new();
    let x = &app.vfx;

    // 1 · 发射预算
    let per = x.count * x.rate;
    if per <= 12000.0 {
        v.push(ok(
            "发射预算正常",
            format!(
                "{} × {} = {} 粒/秒（预算 12000）",
                x.count.round(),
                x.rate,
                per.round()
            ),
        ));
    } else {
        v.push(warn(
            "发射预算超了",
            format!(
                "{} × {} = {} 粒/秒（预算 12000）：低端机会掉帧",
                x.count.round(),
                x.rate,
                per.round()
            ),
            Some((Exec::Cmd(Cmd::FixVfxBudget), "修复")),
            None,
        ));
    }

    // 2 · 生命周期
    if (0.05..=3.0).contains(&x.lifetime) {
        v.push(ok(
            "生命周期正常",
            format!("{:.2} s（建议 0.05–3.0 s）", x.lifetime),
        ));
    } else {
        v.push(warn(
            "生命周期超出范围",
            format!("{:.2} s：太短看不到，太长粒子会堆积", x.lifetime),
            Some((Exec::Cmd(Cmd::FixVfxLifetime), "修复")),
            None,
        ));
    }

    // 3 · 亮度
    if (0.05..=2.0).contains(&x.brightness) {
        v.push(ok(
            "亮度正常",
            format!("{:.2}（建议 0.05–2.0）", x.brightness),
        ));
    } else {
        v.push(warn(
            "亮度超出范围",
            format!("{:.2}：{}", x.brightness, if x.brightness > 2.0 { "会过曝成一片白" } else { "几乎看不见" }),
            Some((Exec::Cmd(Cmd::FixVfxBrightness), "修复")),
            None,
        ));
    }

    // 4 · 正值参数
    if x.radius > 0.0 && x.size > 0.0 && x.rate > 0.0 {
        v.push(ok(
            "发射器参数为正",
            format!("半径 {:.2} · 粒子尺寸 {:.2} · 发射率 {:.0}", x.radius, x.size, x.rate),
        ));
    } else {
        v.push(warn(
            "发射器参数有非正值",
            format!("半径 {:.2} · 粒子尺寸 {:.2} · 发射率 {:.0}：有一个 ≤ 0 就看不到粒子", x.radius, x.size, x.rate),
            Some((Exec::Cmd(Cmd::FixVfxPositive), "修复")),
            None,
        ));
    }
    v
}

fn anim_diags(app: &EditorApp) -> Vec<Diag> {
    app.anim
        .checks()
        .into_iter()
        .map(|c| {
            let fix = match c.fix {
                Fix::None => None,
                Fix::Snap => Some((Exec::Cmd(Cmd::AnimSnap), "卡帧")),
                Fix::LoopSeam => Some((Exec::Cmd(Cmd::AnimFixLoop), "修复")),
                Fix::AlignAll => Some((Exec::Cmd(Cmd::AnimAlignAll), "对齐")),
            };
            if c.ok {
                ok(c.title, c.detail)
            } else {
                warn(c.title, c.detail, fix, None)
            }
        })
        .collect()
}

/// 状态栏上的体检胶囊：`√ 体检 5/5`（全过绿色，有没过的黄色）+ 计数变化脉冲。
pub fn status_pill(app: &mut EditorApp, ui: &mut egui::Ui, theme: &Theme) {
    // 第 48 轮：直接用 update 这一帧算好的体检结果（空的话才自己算，比如单测直接调状态栏）
    let owned;
    let ds: &[Diag] = if app.diag_cache.is_empty() {
        owned = collect(app);
        &owned
    } else {
        &app.diag_cache
    };
    let n = ds.len();
    let ok_n = ds.iter().filter(|d| d.sev == Sev::Ok).count();
    let all_ok = ok_n == n;
    let col = if all_ok { theme.colors.ok } else { theme.colors.warn };
    let flash = if app.reduce_motion { 0.0 } else { app.diag_flash.clamp(0.0, 1.0) };
    let fill = ui_kit::motion::mix(
        theme.colors.bg_raised,
        Colors::alpha(col, 84),
        flash * 0.85,
    );
    let stroke = ui_kit::motion::mix(theme.colors.line, col, 0.35 + 0.65 * flash);
    let text = format!("{} 体检 {}/{}", if all_ok { "√" } else { "!" }, ok_n, n);
    let resp = ui
        .add(
            egui::Button::new(RichText::new(text).size(11.0).color(col).monospace())
                .fill(fill)
                .stroke(Stroke::new(1.0_f32, stroke)),
        )
        .on_hover_text(
            "打开体检：当前工作区的检查项。有没过的会变黄；点开能「一键修」或「带我去看」（Ctrl+Shift+D）",
        );
    if resp.clicked() {
        app.diag_open = !app.diag_open;
    }
}

/// 体检抽屉：右上角浮在画布上的玻璃浮层（不是常驻面板）。
pub fn show_drawer(app: &mut EditorApp, ctx: &egui::Context, theme: &Theme) {
    let t = ui_kit::motion::anim_bool(
        ctx,
        "diag_drawer",
        app.diag_open,
        ui_kit::motion::POPUP_MS,
    );
    if t <= 0.001 && !app.diag_open {
        return;
    }
    if t > 0.001 && t < 0.999 {
        ctx.request_repaint();
    }
    let e = ui_kit::motion::ease_out(t);
    // 第 48 轮：复用 update 这一帧的体检结果（空的话才自己算）
    let owned;
    let ds: &[Diag] = if app.diag_cache.is_empty() {
        owned = collect(app);
        &owned
    } else {
        &app.diag_cache
    };
    let n = ds.len();
    let ok_n = ds.iter().filter(|d| d.sev == Sev::Ok).count();
    let all_ok = ok_n == n;
    let ws_label = workspace_label(app.workspace);
    let screen = ctx.screen_rect();
    let wpx = 356.0f32.min(screen.width() - 24.0);
    let max_h = (screen.height() * 0.58).clamp(200.0, 560.0);
    let pos = egui::pos2(
        screen.right() - wpx - 12.0 + (1.0 - e) * 18.0,
        screen.top() + 48.0,
    );

    let mut exec: Option<Exec> = None;
    let mut close = false;
    egui::Area::new(egui::Id::new("diag_drawer"))
        .order(egui::Order::Foreground)
        .fixed_pos(pos)
        .show(ctx, |ui| {
            ui.set_opacity(e.clamp(0.0, 1.0));
            ui.set_width(wpx);
            ui_kit::glass::glass_show(
                ui,
                theme,
                ui_kit::glass::glass_frame(theme).inner_margin(Margin::same(14)),
                |ui| {
                    ui.set_width(wpx - 28.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("体检")
                                .size(13.0)
                                .strong()
                                .color(theme.colors.text_1),
                        );
                        ui.label(
                            RichText::new(format!("{}工作区", ws_label))
                                .size(11.0)
                                .color(theme.colors.text_3),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if w::chip(ui, theme, "×", false)
                                .on_hover_text("关闭（Esc）")
                                .clicked()
                            {
                                close = true;
                            }
                            ui.label(
                                RichText::new(format!("{}/{} 通过", ok_n, n))
                                    .size(11.0)
                                    .strong()
                                    .monospace()
                                    .color(if all_ok { theme.colors.ok } else { theme.colors.warn }),
                            );
                        });
                    });
                    ui.add_space(6.0);
                    ui.separator();
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical()
                        .max_height(max_h)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 6.0;
                            for d in ds {
                                let col = match d.sev {
                                    Sev::Ok => theme.colors.ok,
                                    Sev::Warn => theme.colors.warn,
                                };
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 8.0;
                                    ui.label(
                                        RichText::new(match d.sev {
                                            Sev::Ok => "√",
                                            Sev::Warn => "!",
                                        })
                                        .size(12.0)
                                        .strong()
                                        .color(col),
                                    );
                                    ui.vertical(|ui| {
                                        ui.spacing_mut().item_spacing.y = 1.0;
                                        let wcol = (ui.available_width() - 70.0).max(120.0);
                                        ui.set_width(wcol);
                                        ui.label(
                                            RichText::new(&d.title)
                                                .size(12.0)
                                                .strong()
                                                .color(theme.colors.text_1),
                                        );
                                        ui.label(
                                            RichText::new(&d.detail)
                                                .size(11.0)
                                                .color(theme.colors.text_3),
                                        );
                                    });
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if let Some((ex, label)) = &d.go {
                                            if w::chip(ui, theme, *label, false)
                                                .on_hover_text("跳过去看这一项")
                                                .clicked()
                                            {
                                                exec = Some(*ex);
                                            }
                                        }
                                        if let Some((ex, label)) = &d.fix {
                                            if w::chip(ui, theme, *label, true)
                                                .on_hover_text(cmd::tip(match ex {
                                                    Exec::Cmd(c) => *c,
                                                    _ => Cmd::HelpAbout,
                                                }))
                                                .clicked()
                                            {
                                                exec = Some(*ex);
                                            }
                                        }
                                    });
                                });
                            }
                        });
                    ui.add_space(6.0);
                    ui.separator();
                    ui.add_space(2.0);
                    ui.label(w::dim(
                        theme,
                        "只读检查，不改数据；「修复」走正常命令，动画工作区修完可 Ctrl+Z 撤销",
                    ));
                },
            );
        });

    if let Some(ex) = exec {
        cmd::run_exec(app, ex);
    }
    if close {
        app.diag_open = false;
    }
}