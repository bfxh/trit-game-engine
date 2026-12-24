mod anim_project;
mod anim_ui;
mod app;
mod backend;
mod builder;
mod cmd;
mod command;
mod diag;
mod dialog;
mod game;
mod insp_pages;
mod kernel_scene;
mod render3d;
mod thumbs;
mod paint;
mod persist;
mod plugins;
mod scene;
mod shader_fx;
mod vfx;
mod vfx_lib;
mod vfx_pinyin;
mod stage_actor;
mod vfx_render;
mod vfx_export;
mod tex_cache;
mod viewport_nav;
mod weather;
mod weather_render;

/// 动画 / 剪辑的数据模型第六轮搬进了 `editor-core`（纯数据、无 UI 依赖）；
/// 这里 re-export 一下，`crate::anim::…` 的旧路径全部照旧能用。
pub use editor_core::anim;
/// 第九轮：3D 骨架 FK 也放在 editor-core（纯数学、可单测），同样 re-export 成 `crate::rig3d`。
pub use editor_core::rig3d;
/// 第十轮：数据驱动通用骨架（人形 / 四臂魔像 / 突击坦克）。
pub use editor_core::skeleton;

use app::EditorApp;

/// 窗口初始大小：默认 1440×900；`EDITOR_WIN=1100x680` 可以指定（最小 1100×680，给小屏 / 无头截图用）
fn win_size() -> [f32; 2] {
    if let Ok(v) = std::env::var("EDITOR_WIN") {
        let v = v.to_lowercase();
        let mut it = v.split(['x', '×', ',']);
        if let (Some(a), Some(b)) = (it.next(), it.next()) {
            if let (Ok(w), Ok(h)) = (a.trim().parse::<f32>(), b.trim().parse::<f32>()) {
                if (1100.0..=6000.0).contains(&w) && (680.0..=4000.0).contains(&h) {
                    return [w, h];
                }
            }
        }
    }
    [1440.0, 900.0]
}

fn main() -> eframe::Result<()> {
    // v0.78.0：无窗口后端 CLI —— `引擎编辑器.exe --backend <子命令>` 不进 egui、不开工程文件就能跑
    if let Some(code) = backend::maybe_run() {
        std::process::exit(code);
    }
    let t_boot = std::time::Instant::now();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(win_size())
            .with_min_inner_size([1100.0, 680.0])
            .with_title(format!("TRIT 引擎编辑器 v{}", env!("CARGO_PKG_VERSION"))),
        ..Default::default()
    };

    eframe::run_native(
        "engine-editor",
        options,
        Box::new(|cc| {
            ui_kit::install_cjk_font(&cc.egui_ctx);
            let theme = ui_kit::Theme::load();
            theme.apply(&cc.egui_ctx);
            // 液态玻璃的「真模糊」GL 回调：把状态挂到 egui 临时数据里（glow 后端生效）
            ui_kit::backdrop::install(&cc.egui_ctx);
            // 实时着色器特效（GLSL）的 GL 程序缓存 / 回调状态
            shader_fx::install(&cc.egui_ctx);
            let mut app = EditorApp::new(theme);
            if std::env::var("TRIT_PERF_LOG").map_or(false, |v| v == "1") {
                eprintln!(
                    "[perf] EditorApp::new 完成（总启动 {:.1} ms）",
                    t_boot.elapsed().as_secs_f64() * 1000.0
                );
            }
            // 第五轮：先还原上次的偏好（ui.toml）与工程（project.toml，开发钩子启动时不恢复），再套 env 钩子
            persist::restore_session(&mut app);
            // v0.79.0：特效库懒加载 —— vfx 系启动钩子先补全外部特效库
            if std::env::var("EDITOR_VIEW")
                .map(|v| v.starts_with("vfx"))
                .unwrap_or(false)
            {
                app.vfx.ensure_lib_loaded();
            }
            // 开发便利：无头截图 / 演示时可以直接从某个状态启动。
            // EDITOR_VIEW = scene(默认) | vfx | vfx-advanced | palette | run
            //              | anim（打开动画工作区）
            //              | anim-edit（切到收招，停在第 10 帧并选中一个关键帧）
            //              | anim-speed（斩击：F4–F14 变速 0.5×，停在第 10 帧）
            //              | anim-trim（斩击：入点 F4 / 出点 F14，播放头停 F10，等待变速 / 裁剪）
            //              | anim-fixed（斩击：对齐衔接 + 卡帧 + 修复循环接缝后的状态）
            //              | anim-project（工程动画资产：动作库「工程 · 主角移动/弹跳」，停在 F51 弹起顶）
            // EDITOR_VFX_LANG=en：无头截图时直接把特效名切到 English（=1 / zh 保持中文）
            if let Ok(l) = std::env::var("EDITOR_VFX_LANG") {
                if l.eq_ignore_ascii_case("en") || l == "1" {
                    app.vfx.name_en = true;
                }
            }
            if let Ok(t) = std::env::var("EDITOR_THEME") {
                app.theme_variant = match t.as_str() {
                    "hc" | "high-contrast" => ui_kit::theme::Variant::HighContrast,
                    "cb" | "colorblind" => ui_kit::theme::Variant::Colorblind,
                    _ => ui_kit::theme::Variant::Default,
                };
            }
            // EDITOR_BOTTOM=res|anim|history|events|perf：无头截图时顺便把底部面板打开到指定页（VIEW 钩子不碰 bottom 时生效）
            if let Ok(b) = std::env::var("EDITOR_BOTTOM") {
                app.scene.bottom_open = true;
                app.scene.bottom_tab = match b.as_str() {
                    "res" => 1,
                    "anim" => 2,
                    "history" => 3,
                    "events" => 4,
                    "perf" => 5,
                    _ => 0,
                };
            }
            match std::env::var("EDITOR_VIEW").unwrap_or_default().as_str() {
                "scene" => app.workspace = app::Workspace::Scene,
                // scene-res：场景工作区 + 底部面板打开「资源」页（可拖瓦片：贴图 / models / scenes）
                "scene-res" => {
                    app.workspace = app::Workspace::Scene;
                    app.scene.bottom_open = true;
                    app.scene.bottom_tab = 1;
                }
                "vfx" => app.workspace = app::Workspace::Vfx,
                // vfx-shader：直接打开「着色器」分类与第一套实时着色器特效（截图 / 验收用）
                "vfx-shader" => {
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.basic = true;
                    if let Some(ci) = app
                        .vfx
                        .categories
                        .iter()
                        .position(|c| vfx::auto_cat(&c.name) == vfx::AutoCat::Shader)
                    {
                        app.vfx.cat_filter = ci + 1;
                    }
                    if let Some(i) = app.vfx.effects.iter().position(|e| e.source == 7) {
                        app.vfx.select(i);
                    }
                    app.vfx.time = 0.7;
                }
                "vfx-advanced" => {
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.basic = false;
                    app.vfx.time = 0.55;
                }
                "palette" => command::open(&mut app),
                // palette-plugins：命令面板搜「插件」——已启用插件贡献的命令出现在「插件」分组里
                "palette-plugins" => {
                    command::open(&mut app);
                    app.palette.query = "插件".to_owned();
                }
                "run" => cmd::run(&mut app, cmd::Cmd::SceneRun),
                // run-reload：▶ 运行 → 立刻 ↻ 重载（重写临时场景 + 停旧进程 + 重启 trit-window）
                "run-reload" => {
                    cmd::run(&mut app, cmd::Cmd::SceneRun);
                    cmd::run(&mut app, cmd::Cmd::SceneReload);
                }
                "anim" => {
                    app.workspace = app::Workspace::Anim;
                    app.anim.playing = false;
                    app.anim.time = 10.0;
                }
                "anim-project" => {
                    // 工程动作「主角移动/弹跳」（trit-anim 内核剪辑）：停在弹起顶 F51（序列 1.70 s）
                    app.open_anim_project_clip();
                    app.anim.playing = false;
                    app.anim.time = 51.0;
                }
                "anim-edit" => {
                    app.workspace = app::Workspace::Anim;
                    app.anim.playing = false;
                    app.anim.select_clip(anim::CLIP_RECOVER);
                    app.anim.playing = false;
                    app.anim.time = 10.0;
                    // 选中「持剑臂 · 下段」F8.4 那个亚帧关键帧
                    let clip = &mut app.anim.clips[app.anim.cur];
                    for c in clip.channels.iter_mut() {
                        for k in c.keys.iter_mut() {
                            k.selected = false;
                        }
                    }
                    if let Some(k) = app.anim.clips[app.anim.cur].channels[6]
                        .keys
                        .iter_mut()
                        .find(|k| (k.frame - 8.4).abs() < 0.01)
                    {
                        k.selected = true;
                    }
                    app.anim.active_channel = Some(6);
                }
                "anim-speed" => {
                    app.workspace = app::Workspace::Anim;
                    app.anim.playing = false;
                    app.anim.in_f = 4.0;
                    app.anim.out_f = 14.0;
                    let _ = app.anim.apply_speed(0.5);
                    app.anim.time = 10.0;
                }
                "anim-trim" => {
                    // 斩击：入点 F4 / 出点 F14，播放头停在 F10 —— 用来演示「变速 → 裁剪」
                    app.workspace = app::Workspace::Anim;
                    app.anim.playing = false;
                    app.anim.in_f = 4.0;
                    app.anim.out_f = 14.0;
                    app.anim.time = 10.0;
                }
                "anim-walk" => {
                    app.workspace = app::Workspace::Anim;
                    app.anim.select_clip(anim::CLIP_WALK);
                    app.anim.playing = false;
                    app.anim.time = 10.0;
                }
                "anim-hit" => {
                    app.workspace = app::Workspace::Anim;
                    app.anim.select_clip(anim::CLIP_HIT);
                    app.anim.playing = false;
                    app.anim.time = 4.0;
                }
                // ── 第四轮：菜单 / 右键菜单 / 体检 / 快捷键一览 / 侧栏折叠
                "settings" => {
                    // 设置窗口（特效名称语言：中文 / English）
                    app.workspace = app::Workspace::Vfx;
                    app.settings_open = true;
                }
                "diag" => {
                    app.diag_open = true;
                }
                "anim-diag" => {
                    app.workspace = app::Workspace::Anim;
                    app.anim.playing = false;
                    app.anim.time = 10.0;
                    app.diag_open = true;
                }
                "help" => {
                    app.help_open = true;
                    app.help_focus = true;
                }
                "anim-collapsed" => {
                    app.workspace = app::Workspace::Anim;
                    app.anim.playing = false;
                    app.anim.time = 10.0;
                    app.anim_left_collapsed = true;
                    app.anim_right_collapsed = true;
                }
                "anim-ctx" => {
                    app.workspace = app::Workspace::Anim;
                    app.anim.playing = false;
                    app.anim.time = 10.0;
                    app.anim.active_channel = Some(6);
                    let clip = &mut app.anim.clips[app.anim.cur];
                    clip.clear_selection();
                    if let Some(k) = clip.channels[6].keys.iter_mut().find(|k| (k.frame - 8.4).abs() < 0.01) {
                        k.selected = true;
                    }
                    use cmd::{CtxItem, Exec};
                    use anim::Interp;
                    let items = vec![
                        CtxItem::new("删除关键帧", Exec::Cmd(cmd::Cmd::AnimDelSel)).key("Del"),
                        CtxItem::new("缓动：阶梯 Step", Exec::Cmd(cmd::Cmd::AnimInterp(Interp::Step))),
                        CtxItem::new("缓动：线性 Linear", Exec::Cmd(cmd::Cmd::AnimInterp(Interp::Linear))),
                        CtxItem::new("缓动：平滑 Smooth", Exec::Cmd(cmd::Cmd::AnimInterp(Interp::Smooth))).checked(true),
                        CtxItem::new("吸附到整帧（全部亚帧键）", Exec::Cmd(cmd::Cmd::AnimSnap)),
                        CtxItem::new("在播放头打关键帧", Exec::Cmd(cmd::Cmd::AnimAddKey)).key("K"),
                    ];
                    app.ctx_menu.open_at(egui::pos2(760.0, 520.0), "持剑臂 · 下段 · 1 个选中", items);
                }
                "anim-fixed" => {
                    app.workspace = app::Workspace::Anim;
                    app.anim.playing = false;
                    app.apply_anim_act(anim_ui::Act::AlignAll);
                    app.apply_anim_act(anim_ui::Act::Snap);
                    app.anim.time = 10.0;
                }
                // ── 第八轮：叠加对比 / 水平段拉弧 / 长序列自动滚动
                "anim-pin" => {
                    app.workspace = app::Workspace::Anim;
                    app.anim.playing = false;
                    app.anim.select_clip(anim::CLIP_RECOVER);
                    app.anim.playing = false;
                    app.anim.time = 10.0;
                    for c in app.anim.clips[app.anim.cur].channels.iter_mut() {
                        for k in c.keys.iter_mut() {
                            k.selected = false;
                        }
                    }
                    if let Some(k) = app.anim.clips[app.anim.cur].channels[6]
                        .keys
                        .iter_mut()
                        .find(|k| (k.frame - 8.4).abs() < 0.01)
                    {
                        k.selected = true;
                    }
                    app.anim.active_channel = Some(6);
                    app.anim.curve_pins[0] = true; // 根位移 X（红）
                    app.anim.curve_pins[14] = true; // 整体挤压
                    app.anim.show_curve = true;
                }
                "anim-flat" => {
                    // 斩击 · 特效刀光：F6 = 1.0、F10 = 1.0 是一段水平线（dv = 0），选中 F6 键来拖出手柄
                    app.workspace = app::Workspace::Anim;
                    app.anim.playing = false;
                    app.anim.time = 10.0;
                    for c in app.anim.clips[app.anim.cur].channels.iter_mut() {
                        for k in c.keys.iter_mut() {
                            k.selected = false;
                        }
                    }
                    if let Some(k) = app.anim.clips[app.anim.cur].channels[16]
                        .keys
                        .iter_mut()
                        .find(|k| (k.frame - 6.0).abs() < 0.01)
                    {
                        k.selected = true;
                    }
                    app.anim.active_channel = Some(16);
                    app.anim.show_curve = true;
                }
                "anim-longseq" => {
                    app.workspace = app::Workspace::Anim;
                    app.anim.playing = false;
                    app.anim.time = 10.0;
                    app.anim.seq = vec![
                        anim::CLIP_IDLE,
                        anim::CLIP_WINDUP,
                        anim::CLIP_SLASH,
                        anim::CLIP_RECOVER,
                        anim::CLIP_HIT,
                        anim::CLIP_WALK,
                        anim::CLIP_IDLE,
                        anim::CLIP_WINDUP,
                        anim::CLIP_SLASH,
                        anim::CLIP_RECOVER,
                        anim::CLIP_HIT,
                        anim::CLIP_WALK,
                        anim::CLIP_IDLE,
                        anim::CLIP_WINDUP,
                        anim::CLIP_SLASH,
                        anim::CLIP_RECOVER,
                        anim::CLIP_HIT,
                        anim::CLIP_IDLE,
                    ];
                    app.anim.seq_sel = Some(0);
                }
                // ── 第九轮：3D 舞台预设 ──────────────────────────────
                // anim3d-flat：斩击停在命中帧 F10（劈砍到底、刀光拉满、躯干扭转 +26°、弓步向前 20cm）
                "anim3d-slash" => {
                    app.workspace = app::Workspace::Anim;
                    app.anim.playing = false;
                    app.anim.time = 10.0;
                }
                // anim3d-wind：起手停在蓄力帧 F14（拧腰后仰、持剑臂外展 42° 举过肩）
                "anim3d-wind" => {
                    app.workspace = app::Workspace::Anim;
                    app.anim.select_clip(anim::CLIP_WINDUP);
                    app.anim.playing = false;
                    app.anim.time = 14.0;
                }
                // anim3d-top：斩击 F8 俯视镜头（看横扫弧线与刀光带）
                "anim3d-top" => {
                    app.workspace = app::Workspace::Anim;
                    app.anim.playing = false;
                    app.anim.time = 9.6;
                    app.anim.cam = anim::Cam { yaw: -0.5, pitch: 1.04, dist: 440.0 };
                }
                // anim3d-front：斩击 F10 正面镜头
                "anim3d-front" => {
                    app.workspace = app::Workspace::Anim;
                    app.anim.playing = false;
                    app.anim.time = 10.0;
                    app.anim.cam = anim::CAM_FRONT;
                }
                // anim3d-walk：行走 F6 侧面镜头（老 2D 版就是看这个）
                "anim3d-walk" => {
                    app.workspace = app::Workspace::Anim;
                    app.anim.select_clip(anim::CLIP_WALK);
                    app.anim.playing = false;
                    app.anim.time = 6.0;
                    app.anim.cam = anim::CAM_SIDE;
                }
                // anim3d-idle：待机 F0 正面镜头（看左右对称：双腿 ±9cm、双臂外展 10° 垂在体侧）
                "anim3d-idle" => {
                    app.workspace = app::Workspace::Anim;
                    app.anim.select_clip(anim::CLIP_IDLE);
                    app.anim.playing = false;
                    app.anim.time = 0.0;
                    app.anim.cam = anim::CAM_FRONT;
                }
                // anim3d-spin：斩击播放中 + 转台自动环绕
                "anim3d-spin" => {
                    app.workspace = app::Workspace::Anim;
                    app.anim.playing = true;
                    app.anim.time = 6.0;
                    app.anim.cam_spin = true;
                }
                // ── 第十轮：通用骨架预设（四臂魔像 / 突击坦克）──────────
                // anim-fourarm：四臂魔像 · 乱斩停在命中帧 F10（主剑 + 副剑同时劈到底，四条手臂错相）
                "anim-fourarm" => {
                    app.workspace = app::Workspace::Anim;
                    app.anim.switch_rig(skeleton::RigId::FourArm);
                    app.anim.playing = false;
                    app.anim.time = 10.0;
                }
                // anim-fourarm-idle：四臂魔像 · 待机 F12 + 展开骨骼树（看 28 根骨 / 32 通道）
                "anim-fourarm-idle" => {
                    app.workspace = app::Workspace::Anim;
                    app.anim.switch_rig(skeleton::RigId::FourArm);
                    app.anim.playing = false;
                    app.anim.time = 12.0;
                    app.rig_tree_open = true;
                }
                // anim-fourarm-open：四臂魔像 · 乱斩起势 F4 正面镜头（看四条手臂上下排开）
                "anim-fourarm-open" => {
                    app.workspace = app::Workspace::Anim;
                    app.anim.switch_rig(skeleton::RigId::FourArm);
                    app.anim.playing = false;
                    app.anim.time = 4.0;
                    app.anim.cam = anim::CAM_FRONT;
                }
                // anim-tank：突击坦克 · 炮击 F9（开火帧：炮口火光拉满 + 命中环 + 炮管后坐 18cm + 车体后坐抬头）
                "anim-tank" => {
                    app.workspace = app::Workspace::Anim;
                    app.anim.switch_rig(skeleton::RigId::Vehicle);
                    app.anim.playing = false;
                    app.anim.time = 9.0;
                }
                // anim-tank-drive：突击坦克 · 巡航 F30（俯视角看四轮自转 + 前轮转向 + 炮塔扫描）
                "anim-tank-drive" => {
                    app.workspace = app::Workspace::Anim;
                    app.anim.switch_rig(skeleton::RigId::Vehicle);
                    app.anim.select_clip(0);
                    app.anim.playing = false;
                    app.anim.time = 20.0;
                    app.anim.cam = anim::CAM_TOP;
                }
                // anim-tank-climb：突击坦克 · 越障 F18（抬头爬坡到最高点：车身俯仰 −3°、侧倾 −6°）
                "anim-tank-climb" => {
                    app.workspace = app::Workspace::Anim;
                    app.anim.switch_rig(skeleton::RigId::Vehicle);
                    app.anim.select_clip(2);
                    app.anim.playing = false;
                    app.anim.time = 12.0;
                    app.anim.cam = anim::CAM_SIDE;
                }
                // anim-tank-tree：突击坦克 · 炮击 F4 瞄准中 + 展开骨骼树（9 根骨 / 16 通道）
                "anim-tank-tree" => {
                    app.workspace = app::Workspace::Anim;
                    app.anim.switch_rig(skeleton::RigId::Vehicle);
                    app.anim.playing = false;
                    app.anim.time = 6.0;
                    app.anim.active_channel = Some(9);
                    app.rig_tree_open = true;
                }
                // ── 第十一轮：改骨 / glTF 导入 / 挂点特效预设 ──────────
                // anim-custom-bone：人形复制成自定义 → 剑尖末端加一根「副刃」子骨（拉长加粗、强调色），
                // 斩击 F10：副刃甩到最低点 + 副刀光带 + 冲击环，右栏停在改骨卡、骨骼树展开
                "anim-custom-bone" => {
                    app.workspace = app::Workspace::Anim;
                    app.anim.switch_to_custom(); // 内置人形只读，先复制一份
                    let _ = app.anim.add_bone(7); // 挂在 #7「剑」末端 → 新骨 #21、新通道 #25
                    let nb = app.anim.skeleton().bones.len() - 1;
                    let ch = app.anim.active_channel.unwrap_or(0);
                    if let Some(c) = app.anim.custom.as_mut() {
                        let b = &mut c.skel.bones[nb];
                        b.name = anim::intern("副刃");
                        b.len = 36.0;
                        b.capsule_w = 6.0;
                        b.ball = 4.4;
                        b.tint = skeleton::Tint::Accent;
                        // 给副刃挂两条新特效：副刀光带（跟斩击通道）+ 命中冲击环（跟命中通道）
                        let mut ribbon = skeleton::FxDef::new(skeleton::FxKind::SlashRibbon, nb, anim::CH_SLASH);
                        ribbon.scale = 0.75;
                        ribbon.color = [255, 196, 110];
                        let mut ring = skeleton::FxDef::new(skeleton::FxKind::ShockRing, nb, anim::CH_HIT);
                        ring.scale = 0.9;
                        ring.color = [255, 170, 90];
                        c.skel.fx.push(ribbon);
                        c.skel.fx.push(ring);
                    }
                    // 给新通道补关键帧：待机 / 行走轻摆，斩击（#3）大幅甩出，命中（#5）跟着反甩
                    for cl in &mut app.anim.clips {
                        let l = cl.base_len.max(1.0);
                        let keys: Vec<anim::Key> = if cl.name.contains("斩") {
                            vec![
                                anim::Key::new(0.0, -30.0, anim::Interp::Smooth),
                                anim::Key::new(l * 0.25, 24.0, anim::Interp::Smooth),
                                anim::Key::new(l * 0.5, -72.0, anim::Interp::Smooth),
                                anim::Key::new(l * 0.7, -18.0, anim::Interp::Smooth),
                                anim::Key::new(l, -30.0, anim::Interp::Smooth),
                            ]
                        } else if cl.name.contains("命中") || cl.name.contains("受击") {
                            vec![
                                anim::Key::new(0.0, -30.0, anim::Interp::Smooth),
                                anim::Key::new(l * 0.35, 12.0, anim::Interp::Smooth),
                                anim::Key::new(l * 0.7, -52.0, anim::Interp::Smooth),
                                anim::Key::new(l, -30.0, anim::Interp::Smooth),
                            ]
                        } else {
                            vec![
                                anim::Key::new(0.0, -12.0, anim::Interp::Smooth),
                                anim::Key::new(l * 0.5, 14.0, anim::Interp::Smooth),
                                anim::Key::new(l, -12.0, anim::Interp::Smooth),
                            ]
                        };
                        if let Some(c) = cl.channels.get_mut(ch) {
                            c.keys = keys;
                        }
                    }
                    app.anim.sync_custom();
                    app.anim.select_clip(anim::CLIP_SLASH);
                    app.anim.playing = false;
                    app.anim.time = 10.0;
                    app.anim.active_channel = Some(ch);
                    app.bone_edit = nb;
                    app.rig_tree_open = true;
                }
                // anim-gltf-tripod：导入 samples/tripod.gltf（手写的三脚机甲 · 16 节点）→
                // 自动切到自定义骨架 + 两份演示动作，停在「摆臂」F15，3/4 视角看三条三段腿
                "anim-gltf-tripod" => {
                    app.workspace = app::Workspace::Anim;
                    let p = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../samples/tripod.gltf"));
                    if let Ok(im) = editor_core::gltf::import_file(p) {
                        let _ = app.anim.import_custom(im.skeleton, skeleton::RigId::Custom);
                        app.anim.playing = false;
                        app.anim.time = 15.0;
                        app.anim.cam = anim::Cam { yaw: -0.78, pitch: 0.2, dist: 470.0 }; // 3/4 平视，看三条三段腿排开
                        app.bone_edit = 3; // 前腿 · 大腿
                        app.rig_tree_open = true;
                    }
                }
                // anim-tank-fx：坦克复制成自定义 → 炮口同一条骨上再挂「火花 + 冲击环」两条通用特效，
                // 炮击 F9 开火帧（炮口火光 + 火花飞散 + 命中冲击环 + 车体命中环一起亮）
                "anim-tank-fx" => {
                    app.workspace = app::Workspace::Anim;
                    app.anim.switch_rig(skeleton::RigId::Vehicle);
                    app.anim.switch_to_custom();
                    if let Some(c) = app.anim.custom.as_mut() {
                        // 坦克内置通道：#14 = 命中脉冲，#15 = 炮口火光
                        let mut sparks = skeleton::FxDef::new(skeleton::FxKind::Sparks, 7, 15);
                        sparks.scale = 1.35;
                        sparks.color = [255, 214, 120];
                        let mut ring = skeleton::FxDef::new(skeleton::FxKind::ShockRing, 7, 14);
                        ring.scale = 1.5;
                        ring.color = [255, 150, 80];
                        c.skel.fx.push(sparks);
                        c.skel.fx.push(ring);
                    }
                    app.anim.sync_custom();
                    app.anim.playing = false;
                    app.anim.time = 9.0;
                    app.bone_edit = 7;
                    app.rig_tree_open = true;
                }
                // anim-export：自定义人形改名为「重装兵」→ 直接弹出「导出 glTF 骨架」弹窗（第十二轮）
                "anim-export" => {
                    app.workspace = app::Workspace::Anim;
                    let _ = app.anim.switch_to_custom();
                    if let Some(c) = app.anim.custom.as_mut() {
                        c.skel.name = "重装兵";
                    }
                    app.anim.sync_custom();
                    app.bone_edit = 7;
                    app.rig_tree_open = true;
                    crate::dialog::open_export(&mut app);
                }
                // ── 内核场景工作区：多选 / 复制粘贴 / 打开其它 .scene / 另存为 ──
                // scene-multi：多选 4 个塔（多选检视器 + 视口 4 个盒体描边 + 场景树 4 行高亮）
                "scene-multi" => {
                    app.workspace = app::Workspace::Scene;
                    if let Some(k) = app.kernel.as_mut() {
                        k.select_by_names(&["tower-1", "tower-2", "tower-3", "tower-4"]);
                    }
                }
                // scene-copied：多选 4 个塔并 Ctrl+C（剪贴板：4 个实体，可粘贴）
                "scene-copied" => {
                    app.workspace = app::Workspace::Scene;
                    if let Some(k) = app.kernel.as_mut() {
                        k.select_by_names(&["tower-1", "tower-2", "tower-3", "tower-4"]);
                        k.copy_selected();
                    }
                }
                // scene-pasted：复制 4 个塔 → ComposeScene 粘贴（场景多 4 个实体，新副本被选中）
                "scene-pasted" => {
                    app.workspace = app::Workspace::Scene;
                    if let Some(k) = app.kernel.as_mut() {
                        k.select_by_names(&["tower-1", "tower-2", "tower-3", "tower-4"]);
                        k.copy_selected();
                        k.paste_clipboard();
                    }
                }
                // scene-reparented：把 sentinel-c 挂到 crystal-cluster 下面（SetParent 的结果）
                "scene-reparented" => {
                    app.workspace = app::Workspace::Scene;
                    if let Some(k) = app.kernel.as_mut() {
                        k.select_by_names(&["sentinel-c"]);
                        let p = k.doc.scene().entities().into_iter().find(|id| {
                            k.doc.scene().name(*id) == Some("crystal-cluster")
                        });
                        let e = k.doc.scene().entities().into_iter().find(|id| {
                            k.doc.scene().name(*id) == Some("sentinel-c")
                        });
                        if let (Some(p), Some(e)) = (p, e) {
                            k.reparent_entities(&[e], Some(p));
                        }
                    }
                }
                // scene-open-run：打开另一个真实场景 assets/scenes/crystal_run.scene
                "scene-open-run" => {
                    app.workspace = app::Workspace::Scene;
                    if let Some(k) = app.kernel.as_mut() {
                        let src = k.scenes_dir().join("crystal_run.scene");
                        k.open_scene(&src);
                    }
                }
                // scene-dlg-open：打开「打开其它场景」弹窗（已有场景 chips 列好）
                "scene-dlg-open" => {
                    app.workspace = app::Workspace::Scene;
                    if let Some(k) = app.kernel.as_mut() {
                        k.begin_open_other();
                    }
                }
                // scene-dlg-saveas：打开「场景另存为」弹窗（默认名 crystal_slice_copy.scene）
                "scene-dlg-saveas" => {
                    app.workspace = app::Workspace::Scene;
                    if let Some(k) = app.kernel.as_mut() {
                        k.begin_save_as();
                    }
                }
                // scene-prefab-dlg：选中实体 → 弹出「存为预制体」弹窗（等同右键该行 →「存为预制体…」）
                "scene-prefab-dlg" => {
                    app.workspace = app::Workspace::Scene;
                    if let Some(k) = app.kernel.as_mut() {
                        if let Some(id) = k.selected() {
                            k.begin_save_prefab(id);
                        }
                    }
                }
                // scene-prefab-dlg-over：同名弹窗 —— 输入改成已存在的 crystal-cluster，看警告 +「覆盖已有」按钮
                "scene-prefab-dlg-over" => {
                    app.workspace = app::Workspace::Scene;
                    if let Some(k) = app.kernel.as_mut() {
                        if let Some(id) = k.selected() {
                            k.begin_save_prefab(id);
                            k.set_save_prefab_input("crystal-cluster");
                        }
                    }
                }
                // scene-prefab-inst：启动即把 assets/prefabs/ 里第一份预制体实例化到场景里（带 prefab.source 链接）
                "scene-prefab-inst" => {
                    app.workspace = app::Workspace::Scene;
                    if let Some(k) = app.kernel.as_mut() {
                        if let Some((pf, file)) = k
                            .prefabs
                            .first()
                            .map(|p| (p.prefab.clone(), p.file.clone()))
                        {
                            k.instantiate_prefab(&pf, Some([1400.0, 0.0, 0.0]), None, Some(&file));
                        }
                    }
                }
                // scene-prefab-ov：实例化 水晶簇.prefab → 改 crystal-1.render.asset=777、给 crystal-2 加 loot_tier →
                // 选中 crystal-1：检视器「预制体实例 · 覆写 2 项」清单（值 ← 模板值 + 每项「还原」）
                "scene-prefab-ov" => {
                    app.workspace = app::Workspace::Scene;
                    if let Some(k) = app.kernel.as_mut() {
                        if let Some((pf, file)) = k
                            .prefabs
                            .iter()
                            .find(|p| p.file == "crystal-cluster.prefab")
                            .map(|p| (p.prefab.clone(), p.file.clone()))
                        {
                            if k.instantiate_prefab(&pf, Some([1400.0, 0.0, 0.0]), None, Some(&file)) {
                                if let Some(root) = k.selected() {
                                    if let Some(c1) = k.hook_subtree_named(root, "crystal-1") {
                                        k.hook_set_component(
                                            c1,
                                            "render.asset",
                                            trit_scene::ComponentValue::Int(777),
                                        );
                                    }
                                    if let Some(c2) = k.hook_subtree_named(root, "crystal-2") {
                                        k.hook_set_component(
                                            c2,
                                            "loot_tier",
                                            trit_scene::ComponentValue::Int(1),
                                        );
                                    }
                                    if let Some(c1) = k.hook_subtree_named(root, "crystal-1") {
                                        k.select(c1);
                                    }
                                }
                            }
                        }
                    }
                }
                // scene-prefab-reverted：同上 + 还原 crystal-1 的 render.asset 覆写（清单里剩 1 项，状态栏是还原记录）
                "scene-prefab-reverted" => {
                    app.workspace = app::Workspace::Scene;
                    if let Some(k) = app.kernel.as_mut() {
                        if let Some((pf, file)) = k
                            .prefabs
                            .iter()
                            .find(|p| p.file == "crystal-cluster.prefab")
                            .map(|p| (p.prefab.clone(), p.file.clone()))
                        {
                            if k.instantiate_prefab(&pf, Some([1400.0, 0.0, 0.0]), None, Some(&file)) {
                                if let Some(root) = k.selected() {
                                    if let Some(c1) = k.hook_subtree_named(root, "crystal-1") {
                                        k.hook_set_component(
                                            c1,
                                            "render.asset",
                                            trit_scene::ComponentValue::Int(777),
                                        );
                                        k.hook_set_component(
                                            c1,
                                            "loot_tier",
                                            trit_scene::ComponentValue::Int(1),
                                        );
                                        let _ = k.revert_prefab_override(root, c1, "render.asset");
                                        k.select(c1);
                                    }
                                }
                            }
                        }
                    }
                }
                // scene-prefab-apply：把 crystal-cluster 存成演示模板「覆写演示」→ 实例化 → 改 crystal-1.render.asset=777 →
                // 「应用覆写回模板」写回 覆写演示.prefab（真实 crystal-cluster.prefab 不碰；截图脚本负责删演示预制体）
                "scene-prefab-apply" => {
                    app.workspace = app::Workspace::Scene;
                    if let Some(k) = app.kernel.as_mut() {
                        if let Some(src) = k.hook_find_named("crystal-cluster") {
                            k.commit_save_prefab(src, "覆写演示".to_owned(), true);
                            if let Some((pf, file)) = k
                                .prefabs
                                .iter()
                                .find(|p| p.file == "覆写演示.prefab")
                                .map(|p| (p.prefab.clone(), p.file.clone()))
                            {
                                if k.instantiate_prefab(&pf, Some([1400.0, 0.0, 0.0]), None, Some(&file)) {
                                    if let Some(root) = k.selected() {
                                        if let Some(c1) = k.hook_subtree_named(root, "crystal-1") {
                                            k.hook_set_component(
                                                c1,
                                                "render.asset",
                                                trit_scene::ComponentValue::Int(777),
                                            );
                                        }
                                        let _ = k.apply_overrides_to_template(root);
                                    }
                                }
                            }
                        }
                    }
                }
                // scene-prefab-nested：水晶簇实例挂到 sentinel-a 下 → sentinel-a 存成「嵌套演示」模板（含内层链接）→
                // 实例化 嵌套演示 到 [-1400,0,0] → 内层实例 crystal-1.render.asset=555 → 选中内层实例根（看它的实例卡）
                "scene-prefab-nested" => {
                    app.workspace = app::Workspace::Scene;
                    if let Some(k) = app.kernel.as_mut() {
                        let inner = k
                            .prefabs
                            .iter()
                            .find(|p| p.file == "crystal-cluster.prefab")
                            .map(|p| (p.prefab.clone(), p.file.clone()));
                        let sentinel = k.hook_find_named("sentinel-a");
                        if let (Some((pf, file)), Some(sentinel)) = (inner, sentinel) {
                            if k.instantiate_prefab(&pf, Some([0.0, 0.0, 0.0]), Some(sentinel), Some(&file)) {
                                k.select(sentinel);
                                k.commit_save_prefab(sentinel, "嵌套演示".to_owned(), true);
                                if let Some((opf, ofile)) = k
                                    .prefabs
                                    .iter()
                                    .find(|p| p.file == "嵌套演示.prefab")
                                    .map(|p| (p.prefab.clone(), p.file.clone()))
                                {
                                    if k.instantiate_prefab(&opf, Some([-1400.0, 0.0, 0.0]), None, Some(&ofile)) {
                                        if let Some(outer) = k.selected() {
                                            if let Some(nr) = k.hook_nested_root(outer) {
                                                if let Some(c1) = k.hook_subtree_named(nr, "crystal-1") {
                                                    k.hook_set_component(
                                                        c1,
                                                        "render.asset",
                                                        trit_scene::ComponentValue::Int(555),
                                                    );
                                                }
                                                k.select(nr);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                // scene-prefab-nested-refresh：同上 + 刷新外层实例（嵌套实例一并刷新，1 步撤销）→ 选中刷新后的内层实例根
                "scene-prefab-nested-refresh" => {
                    app.workspace = app::Workspace::Scene;
                    if let Some(k) = app.kernel.as_mut() {
                        let inner = k
                            .prefabs
                            .iter()
                            .find(|p| p.file == "crystal-cluster.prefab")
                            .map(|p| (p.prefab.clone(), p.file.clone()));
                        let sentinel = k.hook_find_named("sentinel-a");
                        if let (Some((pf, file)), Some(sentinel)) = (inner, sentinel) {
                            if k.instantiate_prefab(&pf, Some([0.0, 0.0, 0.0]), Some(sentinel), Some(&file)) {
                                k.select(sentinel);
                                k.commit_save_prefab(sentinel, "嵌套演示".to_owned(), true);
                                if let Some((opf, ofile)) = k
                                    .prefabs
                                    .iter()
                                    .find(|p| p.file == "嵌套演示.prefab")
                                    .map(|p| (p.prefab.clone(), p.file.clone()))
                                {
                                    if k.instantiate_prefab(&opf, Some([-1400.0, 0.0, 0.0]), None, Some(&ofile)) {
                                        if let Some(outer) = k.selected() {
                                            if let Some(nr) = k.hook_nested_root(outer) {
                                                if let Some(c1) = k.hook_subtree_named(nr, "crystal-1") {
                                                    k.hook_set_component(
                                                        c1,
                                                        "render.asset",
                                                        trit_scene::ComponentValue::Int(555),
                                                    );
                                                }
                                                let _ = k.refresh_prefab_instance(outer);
                                                let msg = k.status.clone();
                                                // 选中刷新后的内层嵌套实例根：检视器卡应显示
                                                // 「覆写 1 项：crystal-1 · render.asset int 555 ← 模板 int 10」
                                                if let Some(o2) = k.selected() {
                                                    if let Some(nr2) = k.hook_nested_root(o2) {
                                                        k.select(nr2);
                                                        k.status = msg; // 保留「刷新实例 · 含嵌套 1 个（已一并刷新）」那行
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                // scene-events：实例化 水晶簇 + 改一个组件后，底部打开「事件」页（内核 SceneEvent 队列）
                "scene-events" => {
                    app.workspace = app::Workspace::Scene;
                    app.scene.bottom_open = true;
                    app.scene.bottom_tab = 4;
                    if let Some(k) = app.kernel.as_mut() {
                        if let Some((pf, file)) = k
                            .prefabs
                            .iter()
                            .find(|p| p.file == "crystal-cluster.prefab")
                            .map(|p| (p.prefab.clone(), p.file.clone()))
                        {
                            if k.instantiate_prefab(&pf, Some([1400.0, 0.0, 0.0]), None, Some(&file)) {
                                if let Some(root) = k.selected() {
                                    if let Some(c1) = k.hook_subtree_named(root, "crystal-1") {
                                        k.hook_set_component(
                                            c1,
                                            "render.asset",
                                            trit_scene::ComponentValue::Int(777),
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
                // scene-build：启动即跑一轮「构建」（skeleton：trit-assets cook → verify → 场景校验 → 预制体校验 → bundle）
                "scene-build" => {
                    app.workspace = app::Workspace::Scene;
                    app.scene.bottom_open = true;
                    app.scene.bottom_tab = 0;
                    let _ = app.run_build();
                }
                // ── 插件系统（assets/plugins/<id>/plugin.toml）
                // plugins：直接打开插件管理器（选中第一个插件）
                "plugins" => {
                    app.plugins.open = true;
                    if app.plugins.selected.is_none() {
                        app.plugins.selected = app.plugins.rows().first().map(|r| r.id.clone());
                    }
                }
                // plugins-stats：插件管理器选中 scene-stats（脚本插件详情：shell 命令 + builtin 命令）
                "plugins-stats" => {
                    app.plugins.open = true;
                    app.plugins.selected = Some("scene-stats".to_owned());
                }
                // plugin-run：执行 scene-stats 的脚本命令（stats.ps1 → 统计当前场景工作副本）→ 底栏「输出」页
                "plugin-run" => {
                    app.workspace = app::Workspace::Scene;
                    if let Some((pi, ci)) = app.plugins.find_command("scene-stats", "stats") {
                        plugins::run_command(&mut app, pi, ci);
                    }
                    app.scene.bottom_open = true;
                    app.scene.bottom_tab = 0;
                }
                // plugin-comp：检视器「＋ 加组件」走插件组件模板：选中 crystal-cluster 加上 gameplay-kit 的 health.max（默认 100）
                "plugin-comp" => {
                    app.workspace = app::Workspace::Scene;
                    let target = app
                        .kernel
                        .as_ref()
                        .and_then(|k| k.hook_find_named("crystal-cluster"));
                    if let (Some(id), Some(k)) = (target, app.kernel.as_mut()) {
                        k.select(id);
                        k.add_plugin_component(id, "health.max");
                    }
                }
                // ── 插件 v1.1（A1 异步流式 / A2 设置 / A3 管理器补全）
                // plugin-stream：跑 stream-demo/tick（后台线程 + 逐行流式）—— 截「运行中」+「⏹ 取消」
                "plugin-stream" => {
                    app.workspace = app::Workspace::Scene;
                    if let Some((pi, ci)) = app.plugins.find_command("stream-demo", "tick") {
                        plugins::run_command(&mut app, pi, ci);
                    }
                    app.scene.bottom_open = true;
                    app.scene.bottom_tab = 0;
                }
                // plugin-stream-cancel：同上，900ms 后模拟点「⏹ 取消」—— 截「已取消」
                "plugin-stream-cancel" => {
                    app.workspace = app::Workspace::Scene;
                    if let Some((pi, ci)) = app.plugins.find_command("stream-demo", "tick") {
                        plugins::run_command(&mut app, pi, ci);
                        if let Some(a) = &app.plugins.active {
                            let c = a.cancel.clone();
                            std::thread::spawn(move || {
                                std::thread::sleep(std::time::Duration::from_millis(900));
                                c.store(true, std::sync::atomic::Ordering::Relaxed);
                            });
                        }
                    }
                    app.scene.bottom_open = true;
                    app.scene.bottom_tab = 0;
                }
                // plugins-settings：插件管理器选中 scene-stats —— 看「设置 · 1 项 top_n」+ 工具行「＋ 新建插件」
                "plugins-settings" => {
                    app.plugins.open = true;
                    app.plugins.selected = Some("scene-stats".to_owned());
                }
                // plugin-settings-run：把 scene-stats 的 top_n 设成 3（写 settings.toml）→ 跑 stats.ps1 → Top 3
                "plugin-settings-run" => {
                    app.workspace = app::Workspace::Scene;
                    let def = app
                        .plugins
                        .plugins
                        .iter()
                        .find(|p| p.id() == "scene-stats")
                        .and_then(|p| p.manifest.settings.iter().find(|s| s.id == "top_n"))
                        .cloned();
                    if let Some(def) = def {
                        let _ = app.plugins.set_setting("scene-stats", &def, plugins::PluginValue::Int(3));
                    }
                    if let Some((pi, ci)) = app.plugins.find_command("scene-stats", "stats") {
                        plugins::run_command(&mut app, pi, ci);
                    }
                    app.scene.bottom_open = true;
                    app.scene.bottom_tab = 0;
                }
                // plugin-new：工具行「＋ 新建插件」生成模板 my-kit → 重新扫描 → 选中它
                "plugin-new" => {
                    app.plugins.open = true;
                    plugins::create_template(&mut app, "my-kit");
                }
                // plugin-disable-confirm：给 crystal-cluster 加 health.max → 管理器选中 gameplay-kit → 点停用 → 挂起确认
                "plugin-disable-confirm" => {
                    app.workspace = app::Workspace::Scene;
                    let target = app
                        .kernel
                        .as_ref()
                        .and_then(|k| k.hook_find_named("crystal-cluster"));
                    if let (Some(id), Some(k)) = (target, app.kernel.as_mut()) {
                        k.select(id);
                        k.add_plugin_component(id, "health.max");
                    }
                    app.plugins.open = true;
                    app.plugins.selected = Some("gameplay-kit".to_owned());
                    let idx = app.plugins.plugins.iter().position(|p| p.id() == "gameplay-kit");
                    if let Some(i) = idx {
                        plugins::request_toggle(&mut app, i);
                    }
                }
                // plugin-diag：体检抽屉（场景 5 项 + 「插件状态正常」）
                "plugin-diag" => {
                    app.diag_open = true;
                }
                // plugin-diag-bad：临时塞一个坏插件（zz-bad-demo）→ 重扫 → 体检抽屉（「插件清单有错」黄 !）
                "plugin-diag-bad" => {
                    let d = app.plugins.dir.join("zz-bad-demo");
                    let _ = std::fs::create_dir_all(&d);
                    let _ = std::fs::write(
                        d.join("plugin.toml"),
                        "id = \"zz-bad-demo\"\nname = \"坏插件演示\"\napi = 1\n[[commands]]\nid = \"x\"\ntitle = \"坏\"\nkind = \"builtin\"\ncmd = \"no.such.command\"\n",
                    );
                    app.plugins.rescan();
                    app.sync_plugin_comps();
                    app.diag_open = true;
                }
                // ── 第十五轮：Gizmo 旋转/缩放/局部/吸附 · 外观卡 · 动画镜头/骨骼轨 · 特效预设/舞台
                "scene-gizmo-rot" => {
                    app.workspace = app::Workspace::Scene;
                    let target = app
                        .kernel
                        .as_ref()
                        .and_then(|k| k.hook_find_named("crystal-cluster"));
                    if let (Some(id), Some(k)) = (target, app.kernel.as_mut()) {
                        k.select(id);
                        k.hook_set_gizmo(kernel_scene::GizmoMode::Rotate, false, false);
                    }
                }
                "scene-gizmo-scale" => {
                    app.workspace = app::Workspace::Scene;
                    let target = app
                        .kernel
                        .as_ref()
                        .and_then(|k| k.hook_find_named("crystal-cluster"));
                    if let (Some(id), Some(k)) = (target, app.kernel.as_mut()) {
                        k.select(id);
                        k.hook_set_gizmo(kernel_scene::GizmoMode::Scale, true, true);
                    }
                }
                "scene-appearance" => {
                    app.workspace = app::Workspace::Scene;
                    let target = app
                        .kernel
                        .as_ref()
                        .and_then(|k| k.hook_find_named("crystal-2"));
                    if let (Some(id), Some(k)) = (target, app.kernel.as_mut()) {
                        k.select(id);
                    }
                }
                "anim-tracks" => {
                    app.open_anim_project_clip();
                    app.anim.playing = false;
                    app.anim.time = 78.0;
                }
                "vfx-fire" | "vfx-lightning" | "vfx-explosion" | "vfx-smoke" | "vfx-snow"
                | "vfx-magic" | "vfx-heal" | "vfx-shadow" => {
                    let idx = match std::env::var("EDITOR_VIEW").unwrap_or_default().as_str() {
                        "vfx-fire" => 0,
                        "vfx-lightning" => 1,
                        "vfx-explosion" => 2,
                        "vfx-smoke" => 3,
                        "vfx-snow" => 4,
                        "vfx-magic" => 5,
                        "vfx-heal" => 6,
                        _ => 7,
                    };
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(idx);
                    app.vfx.playing = false;
                    app.vfx.time = match idx {
                        0 => 0.55,
                        1 => 0.32,
                        2 => 0.34,
                        3 => 1.20,
                        4 => 1.50,
                        5 => 0.90,
                        6 => 0.80,
                        _ => 0.30,
                    };
                }
                "vfx-preset" => {
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(5);
                    let ps = vfx::builtin_presets();
                    if let Some(p) = ps.get(1) {
                        app.vfx.apply_preset(p);
                        app.vfx.write_sliders_to_clips();
                    }
                    app.vfx.playing = false;
                    app.vfx.time = 0.90;
                }
                "vfx-stage" => {
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    let ps = vfx::builtin_presets();
                    if let Some(p) = ps.first() {
                        app.vfx.apply_preset(p);
                        app.vfx.write_sliders_to_clips();
                    }
                    app.vfx.playing = false;
                    app.vfx.time = 0.42;
                    app.vfx.stage = 1;
                }
                // ── 第十六轮：组件拆分 / 合成时间线 ─────────────────
                "vfx-comp" => {
                    // 组件库页：最左轨道标签 + 单个组件卡片；底部是火焰全套的分层片段
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.lib_tab = 0;
                    app.vfx.cat_filter = 0;
                    app.vfx.playing = false;
                    app.vfx.time = 0.55;
                    app.vfx.selected_clip = Some(2);
                }
                "vfx-allfx" => {
                    // 总特效页：左侧竖排分类 + 整套特效卡（原生 + 1000+ 外部特效）
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.lib_tab = 1;
                    app.vfx.cat_filter = 0;
                    app.vfx.playing = false;
                    app.vfx.time = 0.55;
                    app.vfx.selected_clip = None;
                }
                "vfx-ext" => {
                    // 打开一个外部特效（EDITOR_VFX_KEY 指定 key，默认引擎转换的皮埃尔火球）
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.lib_tab = 1;
                    app.vfx.cat_filter = 0;
                    let key = std::env::var("EDITOR_VFX_KEY")
                        .unwrap_or_else(|_| "effekseer:Pierre02_130/FireBall".into());
                    if !app.vfx.select_by_key(&key) {
                        app.vfx.select_by_query(&key);
                    }
                    let dur = app.vfx.duration();
                    let frac: f32 = std::env::var("EDITOR_VFX_T")
                        .ok()
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(0.35);
                    app.vfx.playing = false;
                    app.vfx.time = (dur * frac).clamp(0.05, 5.0);
                    if std::env::var("EDITOR_VFX_HERO").map_or(false, |v| v == "1" || v == "true") {
                        app.vfx.time = app.vfx.hero_time_of(app.vfx.selected).clamp(0.04, dur.max(0.04));
                    }
                    app.vfx.selected_clip = None;
                }
                "vfx-ext-cat" => {
                    // 总特效页并切到指定分类（EDITOR_VFX_CAT=引擎/像素）
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.playing = false;
                    app.vfx.lib_tab = 1;
                    app.vfx.cat_filter = std::env::var("EDITOR_VFX_CAT")
                        .ok()
                        .and_then(|n| app.vfx.cat_index_by_name(&n))
                        .map(|i| i + 1)
                        .unwrap_or(0);
                    app.vfx.time = 0.55;
                    app.vfx.selected_clip = None;
                }
                "vfx-ext-comp" => {
                    // 组件库并切到指定分类（EDITOR_VFX_CAT=引擎/像素/光效/粒子/法阵）
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.playing = false;
                    app.vfx.lib_tab = 0;
                    app.vfx.cat_filter = std::env::var("EDITOR_VFX_CAT")
                        .ok()
                        .and_then(|n| app.vfx.cat_index_by_name(&n))
                        .map(|i| i + 1)
                        .unwrap_or(0);
                    app.vfx.time = 0.55;
                    app.vfx.selected_clip = None;
                }
                "vfx-ext-search" => {
                    // 总特效页 + 搜索框关键词（EDITOR_VFX_Q）
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.playing = false;
                    app.vfx.lib_tab = 1;
                    app.vfx.cat_filter = 0;
                    app.vfx.search = std::env::var("EDITOR_VFX_Q").unwrap_or_default();
                    app.vfx.time = 0.55;
                    app.vfx.selected_clip = None;
                }
                "vfx-s43-ext-grade" => {
                    // 外部特效调色验证：EDITOR_VFX_KEY（默认 FireBall）并跳到高光时刻；
                    // EDITOR_VFX_BLEND=0..3（加色 / 滤色 / 叠加 / 正常）；EDITOR_VFX_HI="120,235,255"；EDITOR_VFX_HI_AMT=0.9
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.lib_tab = 1;
                    app.vfx.cat_filter = 0;
                    let key = std::env::var("EDITOR_VFX_KEY")
                        .unwrap_or_else(|_| "effekseer:Pierre02_130/FireBall".into());
                    if !app.vfx.select_by_key(&key) {
                        app.vfx.select_by_query(&key);
                    }
                    let dur = app.vfx.duration();
                    app.vfx.playing = false;
                    app.vfx.time = app
                        .vfx
                        .hero_time_of(app.vfx.selected)
                        .clamp(0.04, dur.max(0.04));
                    app.vfx.blend = std::env::var("EDITOR_VFX_BLEND")
                        .ok()
                        .and_then(|s| s.parse::<u8>().ok())
                        .unwrap_or(0)
                        & 3;
                    if let Ok(v) = std::env::var("EDITOR_VFX_HI") {
                        let p: Vec<u8> = v
                            .split(',')
                            .filter_map(|x| x.trim().parse::<u8>().ok())
                            .collect();
                        if p.len() == 3 {
                            app.vfx.hi = [p[0], p[1], p[2]];
                        }
                    }
                    app.vfx.hi_amt = std::env::var("EDITOR_VFX_HI_AMT")
                        .ok()
                        .and_then(|s| s.parse::<f32>().ok())
                        .unwrap_or(0.0)
                        .clamp(0.0, 1.0);
                    // 没选中片段时 write_sliders_to_clips 会把主色 / 混合 / 高光写到当前特效的全部片段
                    app.vfx.write_sliders_to_clips();
                    app.vfx.selected_clip = None;
                    app.vfx.selected_clips.clear();
                }
                "vfx-s43-search" => {
                    // 多关键词搜索验证：EDITOR_VFX_Q 搜索词；EDITOR_VFX_TAB=1 总特效 / 0 组件库
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.playing = false;
                    app.vfx.lib_tab = std::env::var("EDITOR_VFX_TAB")
                        .ok()
                        .and_then(|s| s.parse::<usize>().ok())
                        .unwrap_or(1)
                        % 2;
                    app.vfx.cat_filter = 0;
                    app.vfx.search = std::env::var("EDITOR_VFX_Q").unwrap_or_default();
                    app.vfx.time = 0.55;
                    app.vfx.selected_clip = None;
                }
                "vfx-comp-particle" => {
                    // 组件库 · 粒子分类
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.lib_tab = 0;
                    app.vfx.cat_filter = app.vfx.cat_index_by_name("粒子").map(|i| i + 1).unwrap_or(0);
                    app.vfx.playing = false;
                    app.vfx.time = 0.55;
                }
                "vfx-compose" => {
                    // 跨特效组合：火焰全套 + 魔法阵外圈 + 雷电落雷主干，三个特效叠在一条时间线上
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.playing = false;
                    app.vfx.time = 0.40;
                    let a = app.vfx.add_component(5, 1, 0.40);
                    let _ = app.vfx.add_component(1, 2, 0.70);
                    app.vfx.selected_clip = Some(a);
                    app.vfx.time = 1.05;
                }
                "vfx-ctx" => {
                    // 右键 / X 组件菜单：列出当前特效的每一层 + 删除选中组件
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.playing = false;
                    app.vfx.time = 0.55;
                    app.vfx.selected_clip = Some(2);
                    let k = app.vfx.selected;
                    let items = app.vfx.layer_menu_items(k);
                    app.ctx_menu
                        .open_at(egui::pos2(330.0, 138.0), "特效 · 火焰 · 拆分组件", items);
                }
                "vfx-split" => {
                    // 在播放头分割选中组件：一段变两段，右半段被选中
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.playing = false;
                    app.vfx.selected_clip = Some(2);
                    app.vfx.time = 0.60;
                    let _ = app.vfx.split_selected();
                    app.vfx.time = 0.78;
                    app.vfx.basic = false;
                }
                "vfx-delouter" => {
                    // 删外圈留内圈：魔法阵删掉「外圈双环与刻度」层，其余层保留
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(5);
                    app.vfx.playing = false;
                    let _ = app.vfx.delete_layer(5, 1);
                    app.vfx.selected_clip = Some(3); // 中圈
                    app.vfx.time = 0.90;
                    app.vfx.basic = true;
                }
                "vfx-clear" => {
                    // 空时间线状态：清空后从左侧组件库添加
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.playing = false;
                    app.vfx.clear_timeline();
                    app.vfx.time = 0.0;
                }
                // ── 第十七轮：3 轨 + 高自由度调色 ─────────────────────
                "vfx-color-ice" => {
                    // 整体换色：火焰全套改冰蓝（主色 + 饱和度 + 偏冷），整条时间线一起变
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.color = [110, 200, 255];
                    app.vfx.hue = 0.0;
                    app.vfx.sat = 1.15;
                    app.vfx.warm = -0.25;
                    app.vfx.write_sliders_to_clips();
                    app.vfx.playing = false;
                    app.vfx.time = 0.55;
                    app.vfx.selected_clip = None;
                    app.vfx.basic = true;
                }
                "vfx-color-percomp" => {
                    // 单组件调色：只把「体积火团」改成青翠，其余层保持原火焰橙
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.playing = false;
                    app.vfx.time = 0.55;
                    if let Some(c) = app.vfx.clips.get_mut(2) {
                        c.params.color = [64, 220, 190];
                        c.params.hue = 0.0;
                        c.params.sat = 1.2;
                        c.params.warm = 0.0;
                    }
                    app.vfx.selected_clip = Some(2);
                    app.vfx.basic = true;
                }
                "vfx-color-magic" => {
                    // 魔法阵改冰蓝 + 加饱和 + 偏暖，验证另一套配方的全色阶跟着变
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(5);
                    app.vfx.color = [96, 160, 255];
                    app.vfx.hue = 0.0;
                    app.vfx.sat = 1.3;
                    app.vfx.warm = 0.3;
                    app.vfx.write_sliders_to_clips();
                    app.vfx.playing = false;
                    app.vfx.time = 0.90;
                    app.vfx.selected_clip = None;
                    app.vfx.basic = true;
                }
                "vfx-color-hue" => {
                    // 只拧色相偏移：火球 +120° 变翠绿火焰（主色不变）
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.hue = 120.0;
                    app.vfx.write_sliders_to_clips();
                    app.vfx.playing = false;
                    app.vfx.time = 0.55;
                    app.vfx.selected_clip = None;
                    app.vfx.basic = true;
                }
                "vfx-tracks" => {
                    // 组件库左栏只剩 光效 / 粒子 / 法阵 三个分类（外加「全部」与「＋」）
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.lib_tab = 0;
                    app.vfx.cat_filter = app.vfx.cat_index_by_name("光效").map(|i| i + 1).unwrap_or(0);
                    app.vfx.playing = false;
                    app.vfx.time = 0.55;
                    app.vfx.selected_clip = None;
                }
                // ── 第十八轮：组件卡片只显示名字 + 左侧自定义分类 ─────────
                "vfx-cat-names" => {
                    // 组件库「全部」：卡片上只有组件名字，没有类别 / 轨道副标题
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.lib_tab = 0;
                    app.vfx.cat_filter = 0;
                    app.vfx.playing = false;
                    app.vfx.time = 0.55;
                    app.vfx.selected_clip = Some(2);
                }
                "vfx-cat-custom" => {
                    // 自定义分类「角色」：跨特效混搭 3 个组件 + 2 套特效
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.lib_tab = 0;
                    app.vfx.playing = false;
                    app.vfx.time = 0.55;
                    app.vfx.selected_clip = None;
                    let ci = app.vfx.add_category("角色技能").unwrap_or(0);
                    let _ = app.vfx.toggle_comp_cat(ci, 0, 2);
                    let _ = app.vfx.toggle_comp_cat(ci, 5, 1);
                    let _ = app.vfx.toggle_comp_cat(ci, 1, 2);
                    let _ = app.vfx.toggle_effect_cat(ci, 0);
                    let _ = app.vfx.toggle_effect_cat(ci, 5);
                }
                "vfx-cat-custom-fx" => {
                    // 同一个「角色技能」分类在总特效页：只剩归进去的 火焰 / 魔法阵
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.playing = false;
                    app.vfx.time = 0.55;
                    app.vfx.selected_clip = None;
                    let ci = app.vfx.add_category("角色技能").unwrap_or(0);
                    let _ = app.vfx.toggle_comp_cat(ci, 0, 2);
                    let _ = app.vfx.toggle_comp_cat(ci, 5, 1);
                    let _ = app.vfx.toggle_effect_cat(ci, 0);
                    let _ = app.vfx.toggle_effect_cat(ci, 5);
                    app.vfx.lib_tab = 1;
                }
                "vfx-cat-new" => {
                    // 点「＋」后的行内新建输入框
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.lib_tab = 0;
                    app.vfx.cat_filter = 0;
                    app.vfx.playing = false;
                    app.vfx.time = 0.55;
                    app.vfx.selected_clip = None;
                    app.vfx.cat_edit = Some(vfx::CatEdit {
                        index: None,
                        buf: String::new(),
                        fresh: true,
                    });
                }
                "vfx-cat-rename" => {
                    // 右键分类「重命名」：输入框预填原名
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.lib_tab = 0;
                    app.vfx.playing = false;
                    app.vfx.time = 0.55;
                    app.vfx.selected_clip = None;
                    if let Some(ci) = app.vfx.cat_index_by_name("粒子") {
                        app.vfx.cat_filter = ci + 1;
                        app.vfx.cat_edit = Some(vfx::CatEdit {
                            index: Some(ci),
                            buf: "粒子".to_string(),
                            fresh: true,
                        });
                    }
                }
                "vfx-cat-menu" => {
                    // 组件卡片右键菜单：添加位置 + 每个分类的归入 / 移出
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.lib_tab = 0;
                    app.vfx.cat_filter = 0;
                    app.vfx.playing = false;
                    app.vfx.time = 0.55;
                    app.vfx.selected_clip = None;
                    let _ = app.vfx.toggle_comp_cat(1, 0, 2); // 体积火团同时归进「粒子」：演示一个组件可同时在多个分类
                    let items = app.vfx.comp_menu_items(0, 2);
                    app.ctx_menu
                        .open_at(egui::pos2(150.0, 150.0), "组件 · 体积火团", items);
                }
                "vfx-cat-empty" => {
                    // 空分类：新建后还没归类 → 空状态给出「右键卡片归入」的提示
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.lib_tab = 0;
                    app.vfx.playing = false;
                    app.vfx.time = 0.55;
                    app.vfx.selected_clip = None;
                    let _ = app.vfx.add_category("待归类");
                }
                // ── 第二十九轮：合成时间线落盘 + 撤销 / 重做 ─────────
                "vfx-undo-stack" => {
                    // 打开「爆炸」→ 0.4s 分割 → 加 火焰·火星余烬 到 0.6s → 复制到 1.2s（撤销栈 4 步）
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(2);
                    app.vfx.time = 0.40;
                    app.vfx.selected_clip = Some(0);
                    let _ = app.vfx.split_selected();
                    app.vfx.time = 0.60;
                    let _ = app.vfx.add_component(0, 5, 0.60);
                    app.vfx.time = 1.20;
                    let _ = app.vfx.duplicate_selected();
                    app.vfx.playing = false;
                    app.vfx.time = 0.55;
                    app.vfx.selected_clip = Some(app.vfx.clips.len() - 1);
                }
                "vfx-undo-drag" => {
                    // 火焰整层（刚启动的默认状态，撤销栈为空），供真实鼠标拖动片段后按 Ctrl+Z 验证「拖动片段」可撤销
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.playing = false;
                    app.vfx.time = 0.55;
                    app.vfx.selected_clip = None;
                }
                "vfx-persist" => {
                    // 合成落盘演示：魔法阵调成冰蓝 → 加 火焰·火星余烬 到 0.6s → 删掉「中心耀斑」→「符文圈」挪到 0.4s
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(5);
                    app.vfx.color = [96, 160, 255];
                    app.vfx.sat = 1.25;
                    app.vfx.write_sliders_to_clips();
                    app.vfx.time = 0.60;
                    app.vfx.add_component(0, 5, 0.60);
                    if let Some(l) = crate::paint::layers_of(5)
                        .iter()
                        .position(|d| d.name == "中心耀斑")
                    {
                        app.vfx.delete_layer(5, l);
                    }
                    if let Some(c) = app
                        .vfx
                        .clips
                        .iter_mut()
                        .find(|c| c.kind == 5 && c.layer_name(false) == "符文圈")
                    {
                        c.start = 0.40;
                    }
                    app.vfx.playing = false;
                    app.vfx.time = 0.55;
                    app.vfx.selected_clip = None;
                }
                // ── 第 31 轮：剪辑三件套 · 视口点选 · 阵列 · 混合模式 / 高光 ──
                "vfx-zoom" => {
                    // 时间线 3× 放大 + 往右平移 0.15 s：刻度变密、底部平移条变短
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.playing = false;
                    app.vfx.time = 0.55;
                    app.vfx.tl_zoom_to(3.0, 0.0);
                    app.vfx.tl_view = 0.15;
                    app.vfx.clamp_tl_view();
                    app.vfx.select_only(2);
                }
                "vfx-multi" => {
                    // 多选：火焰里 3 个片段一起选中（勾、亮边、右栏多选提示）
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.playing = false;
                    app.vfx.time = 0.55;
                    app.vfx.select_many(vec![1, 2, 3], Some(2));
                }
                "vfx-array" => {
                    // 阵列：选中「体积火团」复制 3 份排成一排
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.playing = false;
                    app.vfx.time = 0.60;
                    app.vfx.select_only(2);
                    app.vfx.dup_count = 3.0;
                    let _ = app.vfx.duplicate_array(3, vfx::ArrayLayout::Row, 0.0);
                }
                "vfx-array-ring" => {
                    // 阵列：选中「体积火团」复制 5 份围成环形
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.playing = false;
                    app.vfx.time = 0.60;
                    app.vfx.select_only(2);
                    app.vfx.dup_count = 5.0;
                    let _ = app.vfx.duplicate_array(5, vfx::ArrayLayout::Ring, 0.0);
                }
                // ── 第 32 轮：层叠顺序 · 复制粘贴 · 键盘微移 · 阵列时间错开 ──
                "vfx-order" => {
                    // 选中「体积火团」上移一层：盖到「白热内核」上面，时间线上的行也跟着换位
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.playing = false;
                    app.vfx.time = 0.55;
                    app.vfx.select_only(2);
                    let _ = app.vfx.reorder_selected(vfx::LayerOrder::Up);
                }
                "vfx-order-top" => {
                    // 选中「白热内核」置顶：从光效第 3 行挪到最下面一行，渲染最靠上
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.playing = false;
                    app.vfx.time = 0.55;
                    app.vfx.select_only(3);
                    let _ = app.vfx.reorder_selected(vfx::LayerOrder::Top);
                }
                "vfx-paste" => {
                    // 复制「体积火团」→ 播放头挪到 0.60 s → 粘贴：副本从 0.60 s 开始、整段选中
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.playing = false;
                    app.vfx.time = 0.55;
                    app.vfx.select_only(2);
                    let _ = app.vfx.copy_selected();
                    app.vfx.time = 0.60;
                    let _ = app.vfx.paste_clipboard();
                }
                "vfx-stagger" => {
                    // 阵列：选中「体积火团」复制 3 份排成一排，每份延后 0.15 s
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.playing = false;
                    app.vfx.time = 0.55;
                    app.vfx.select_only(2);
                    app.vfx.dup_count = 3.0;
                    app.vfx.dup_stagger = 0.15;
                    let _ = app.vfx.duplicate_array(3, vfx::ArrayLayout::Row, 0.15);
                }
                "vfx-nudge" => {
                    // 选中「白热内核」按 3 下 →：起点 0.15 s（连续微移合并成一步撤销）
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.playing = false;
                    app.vfx.time = 0.55;
                    app.vfx.select_only(3);
                    for _ in 0..3 {
                        let _ = app.vfx.nudge_selected(1, 0.05);
                    }
                }
                // ── 第 33 轮：片段淡入淡出 ──
                "vfx-fade" => {
                    // 选中「体积火团」淡入 0.35 s / 淡出 0.30 s；播放头停在淡入中段 0.14 s（预览半亮，时间线画出楔形 + 圆手柄）
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.playing = false;
                    app.vfx.select_only(2);
                    let _ = app.vfx.set_clip_fade(2, 0.35, 0.30);
                    app.vfx.time = 0.14;
                }
                "vfx-fade-mid" => {
                    // 同上，播放头在 0.60 s（淡入已走完：全亮，对照）
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.playing = false;
                    app.vfx.select_only(2);
                    let _ = app.vfx.set_clip_fade(2, 0.35, 0.30);
                    app.vfx.time = 0.60;
                }
                // ── 第 34 轮：片段播放速度 ──
                "vfx-speed" => {
                    // 选中「体积火团」速度 2.00×（时间线角标 + 右栏「片段速度」）；播放头 0.45 s → 特效内部走到 0.90 s
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.playing = false;
                    app.vfx.select_only(2);
                    let _ = app.vfx.set_clip_speed(2, 2.0);
                    app.vfx.time = 0.45;
                }
                "vfx-speed-slow" => {
                    // 同上，速度 0.50×（动画放慢一半，时间线时长不变）
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.playing = false;
                    app.vfx.select_only(2);
                    let _ = app.vfx.set_clip_speed(2, 0.5);
                    app.vfx.time = 0.45;
                }
                // ── 第 35 轮：多选批量改属性 ──
                "vfx-multi-edit" => {
                    // 多选 3 段（地面光晕 / 体积火团 / 白热内核）→ 一起设时长 1.00 s、淡入 0.25 s、速度 1.50×
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.playing = false;
                    app.vfx.select_many(vec![1, 2, 3], Some(2));
                    let _ = app.vfx.set_selected_duration(1.0);
                    let _ = app.vfx.set_selected_fades(Some(0.25), None);
                    let _ = app.vfx.set_selected_speeds(1.5);
                    app.vfx.time = 0.50;
                }
                // ── 第 36 轮：速度曲线 + 倒放 ──
                "vfx-curve" => {
                    // 选中「体积火团」→ 速度 1.50× + 曲线「渐快」；角标「1.50× 快」，右栏「片段速度」卡可见
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.playing = false;
                    app.vfx.select_only(2);
                    let _ = app.vfx.set_clip_speed(2, 1.5);
                    let _ = app.vfx.set_selected_curve(1);
                    app.vfx.time = 0.45;
                }
                "vfx-curve-slow" => {
                    // 同上：曲线「渐慢」+ 倒放（角标「1.50× 慢·倒」）
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.playing = false;
                    app.vfx.select_only(2);
                    let _ = app.vfx.set_clip_speed(2, 1.5);
                    let _ = app.vfx.set_selected_curve(2);
                    let _ = app.vfx.set_selected_reverse(true);
                    app.vfx.time = 0.45;
                }
                "vfx-curve-ease" => {
                    // 多选 3 段 → 一起设「缓入缓出」曲线（右栏多选批注 + 三段落都变「缓」角标）
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.playing = false;
                    app.vfx.select_many(vec![1, 2, 3], Some(2));
                    let _ = app.vfx.set_selected_curve(3);
                    let _ = app.vfx.set_selected_speeds(1.5);
                    app.vfx.time = 0.50;
                }
                // ── 37 轮：导出 PNG 序列帧 / GIF 动图 ──
                "vfx-export-ui" => {
                    // 打开导出面板（等真鼠标点「开始导出」）
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.playing = false;
                    app.vfx.time = 0.40;
                    app.vfx.export.open = true;
                    app.vfx.export.format = 0;
                    app.vfx.export.fps = 12;
                    app.vfx.export.seconds = 1.0;
                }
                "vfx-export-2x" => {
                    // 第 39 轮：打开导出面板并选中 2× 尺寸（GIF 12 fps 0.8 s）
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.playing = false;
                    app.vfx.time = 0.40;
                    app.vfx.export.open = true;
                    app.vfx.export.format = 0;
                    app.vfx.export.fps = 12;
                    app.vfx.export.seconds = 0.8;
                    app.vfx.export.scale = 2.0;
                }
                "vfx-export-png" => {
                    // 面板打开 + 格式切到「两个都要」、时长 0.6 s
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.playing = false;
                    app.vfx.time = 0.40;
                    app.vfx.export.open = true;
                    app.vfx.export.format = 2;
                    app.vfx.export.fps = 12;
                    app.vfx.export.seconds = 0.6;
                }
                "vfx-export-gif" => {
                    // 直接自动开跑：GIF 12 fps × 1.0 s；输出在数据目录 exports/fire.gif
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    // 第 48 轮：EDITOR_VFX_KEY 可指定导出哪个特效（验证外部贴图后台解码时的导出等待）
                    if let Ok(key) = std::env::var("EDITOR_VFX_KEY") {
                        if !app.vfx.select_by_key(&key) {
                            app.vfx.select_by_query(&key);
                        }
                    }
                    app.vfx.playing = false;
                    app.vfx.export.open = false;
                    app.vfx.export.format = 0;
                    app.vfx.export.fps = 12;
                    app.vfx.export.seconds = 1.0;
                    app.vfx.export.dir = String::new();
                    let _ = app.vfx.begin_export();
                }
                "vfx-export-both" => {
                    // 直接自动开跑：GIF + PNG 序列帧，0.5 s × 12 fps = 6 帧
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    // 第 48 轮：同上，EDITOR_VFX_KEY 可指定导出哪个特效
                    if let Ok(key) = std::env::var("EDITOR_VFX_KEY") {
                        if !app.vfx.select_by_key(&key) {
                            app.vfx.select_by_query(&key);
                        }
                    }
                    app.vfx.playing = false;
                    app.vfx.export.open = false;
                    app.vfx.export.format = 2;
                    app.vfx.export.fps = 12;
                    app.vfx.export.seconds = 0.5;
                    app.vfx.export.dir = String::new();
                    let _ = app.vfx.begin_export();
                }
                "vfx-export-long" => {
                    // 直接自动开跑长导出：30 fps × 10 s（240 帧），用来看进度窗 / 测取消
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.playing = false;
                    app.vfx.export.open = false;
                    app.vfx.export.format = 1;
                    app.vfx.export.fps = 30;
                    app.vfx.export.seconds = 10.0;
                    app.vfx.export.dir = String::new();
                    let _ = app.vfx.begin_export();
                }
                // ── 38 轮：淡入淡出曲线 + 自动交叉淡化 ──
                "vfx-fade-curve" => {
                    // 选中「体积火团」：淡入 0.45 s / 淡出 0.35 s，曲线「缓起」，播放头 0.18 s（权重 16%）
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.playing = false;
                    app.vfx.select_only(2);
                    let _ = app.vfx.set_clip_fade(2, 0.45, 0.35);
                    let _ = app.vfx.set_selected_fade_curve(2);
                    app.vfx.time = 0.18;
                }
                "vfx-fade-curve-multi" => {
                    // 多选 3 段（地面光晕 / 体积火团 / 白热内核）：淡入淡出 0.30 s + 曲线「缓落」
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.playing = false;
                    app.vfx.select_many(vec![1usize, 2, 3], Some(2));
                    let _ = app.vfx.set_selected_fades(Some(0.30), Some(0.30));
                    let _ = app.vfx.set_selected_fade_curve(3);
                    app.vfx.time = 0.10;
                }
                "vfx-xfade-ui" => {
                    // 真鼠标点「自动交叉淡化」用：「白热内核」起点先摆在 1.20 s、选「体积火团」、过渡 0.30 s，不自动执行
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.playing = false;
                    app.vfx.clips[3].start = 1.2;
                    app.vfx.select_only(2);
                    app.vfx.xfade_secs = 0.30;
                    app.vfx.time = 0.40;
                }
                "vfx-xfade" => {
                    // 「白热内核」起点拖到 1.20 s → 选「体积火团」→ 自动交叉淡化 0.30 s →
                    // 「白热内核」前移到 0.90 s，重叠 0.30 s（两段权重互补），播放头停在重叠区中央 1.05 s
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.playing = false;
                    app.vfx.clips[3].start = 1.2;
                    app.vfx.select_only(2);
                    app.vfx.xfade_secs = 0.30;
                    let _ = app.vfx.auto_crossfade_selected(0.30);
                    app.vfx.time = 1.05;
                }
                // ── 40 轮：动效编辑增强 + 导出增强 ──
                "vfx-s40-timeline" => {
                    // 总览：片段错开 + 打组 + 锁定 + 混合淡入淡出曲线 + 参数关键帧 + 循环区间
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.playing = false;
                    app.vfx.export.open = false;
                    for i in 0..app.vfx.clips.len() {
                        app.vfx.clips[i].start = i as f32 * 1.25;
                    }
                    app.vfx.select_many(vec![0usize, 1], Some(0));
                    let _ = app.vfx.group_selected();
                    app.vfx.select_only(3);
                    let _ = app.vfx.set_selected_locked(true);
                    app.vfx.select_only(2);
                    let _ = app.vfx.set_clip_fade(2, 0.45, 0.35);
                    let _ = app.vfx.set_selected_fade_curve(2);
                    let _ = app.vfx.set_selected_fade_out_curve(Some(3));
                    app.vfx.time = 2.75;
                    let _ = app.vfx.add_key_for_selected(0, 0.35);
                    app.vfx.time = 3.45;
                    let _ = app.vfx.add_key_for_selected(0, 1.0);
                    app.vfx.time = 3.0;
                    let _ = app.vfx.add_key_for_selected(1, 1.6);
                    app.vfx.time = 3.2;
                    let _ = app.vfx.add_key_for_selected(2, 45.0);
                    let _ = app.vfx.add_key_for_selected(3, 1.5);
                    app.vfx.time = 2.55;
                    let _ = app.vfx.set_loop_in();
                    app.vfx.time = 4.25;
                    let _ = app.vfx.set_loop_out();
                    app.vfx.time = 3.25;
                }
                "vfx-s40-multi" => {
                    // 多选 3 段：右栏顶部显示「已选 3 段 · 总长 3.60 s」
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.playing = false;
                    app.vfx.export.open = false;
                    for i in 0..app.vfx.clips.len() {
                        app.vfx.clips[i].start = i as f32 * 1.25;
                    }
                    app.vfx.select_many(vec![1usize, 2, 3], Some(2));
                    app.vfx.time = 3.1;
                }
                "vfx-s40-export" => {
                    // 打开导出面板：画幅 16:9 + 裁剪中心偏右 → 视口出现 16:9 裁剪框
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.playing = false;
                    app.vfx.time = 0.40;
                    app.vfx.loop_on = false;
                    app.vfx.loop_a = 0.0;
                    app.vfx.loop_b = 0.0;
                    app.vfx.export.open = true;
                    app.vfx.export.format = 0;
                    app.vfx.export.fps = 12;
                    app.vfx.export.seconds = 0.8;
                    app.vfx.export.scale = 1.0;
                    app.vfx.export.aspect = 1;
                    app.vfx.export.crop_cx = 0.58;
                    app.vfx.export.crop_cy = 0.5;
                    app.vfx.export.dir = String::new();
                }
                "vfx-s42-export-ext" => {
                    // 外部引擎特效真跑一次 GIF 导出（验证 key 转文件名 + 外部渲染进导出帧）
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.lib_tab = 1;
                    app.vfx.cat_filter = 0;
                    let key = std::env::var("EDITOR_VFX_KEY")
                        .unwrap_or_else(|_| "effekseer:Pierre02_130/FireBall".into());
                    if !app.vfx.select_by_key(&key) {
                        app.vfx.select_by_query(&key);
                    }
                    app.vfx.playing = false;
                    app.vfx.export.open = false;
                    app.vfx.export.format = 0;
                    app.vfx.export.fps = 10;
                    app.vfx.export.seconds = 0.8;
                    app.vfx.export.scale = 1.0;
                    app.vfx.export.aspect = 0;
                    app.vfx.export.crop_cx = 0.5;
                    app.vfx.export.crop_cy = 0.5;
                    app.vfx.export.dir = std::env::var("EDITOR_VFX_OUT")
                        .unwrap_or_else(|_| "D:/tmp/ed42-export".into());
                    app.vfx.time = 0.25;
                    let _ = app.vfx.begin_export();
                }
                "vfx-s40-export-run" => {
                    // 真跑一次：16:9 裁剪 + 循环区间 0.20–1.00 s（0.80 s）= 10 帧 GIF
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.playing = false;
                    app.vfx.export.open = false;
                    app.vfx.export.format = 0;
                    app.vfx.export.fps = 12;
                    app.vfx.export.scale = 1.0;
                    app.vfx.export.aspect = 1;
                    app.vfx.export.crop_cx = 0.5;
                    app.vfx.export.crop_cy = 0.5;
                    app.vfx.export.dir = String::new();
                    app.vfx.time = 0.20;
                    let _ = app.vfx.set_loop_in();
                    app.vfx.time = 1.00;
                    let _ = app.vfx.set_loop_out();
                    app.vfx.time = 0.55;
                    let _ = app.vfx.begin_export();
                }
                "vfx-s40-export-done" => {
                    // 导出面板完成态（带「打开所在文件夹」「复制路径」）
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.playing = false;
                    app.vfx.time = 0.40;
                    app.vfx.loop_on = false;
                    app.vfx.loop_a = 0.0;
                    app.vfx.loop_b = 0.0;
                    app.vfx.export.open = true;
                    app.vfx.export.format = 0;
                    app.vfx.export.fps = 12;
                    app.vfx.export.seconds = 1.4;
                    app.vfx.export.scale = 1.0;
                    app.vfx.export.aspect = 1;
                    app.vfx.export.crop_cx = 0.58;
                    app.vfx.export.crop_cy = 0.5;
                    app.vfx.export.dir = String::new();
                    let dir = app.vfx.export.out_dir();
                    let gif = dir.join("fire_804x448_12fps.gif");
                    app.vfx.last_export = Some(crate::vfx_export::ExportDone {
                        summary: "GIF · fire_804x448_12fps.gif · 17 帧 · 236 KB".into(),
                        open_dir: dir,
                        copy_path: gif,
                    });
                }
                "vfx-blend" => {
                    // 混合模式 + 高光：选中「体积火团」改成「叠加」+ 金色高光 0.85
                    app.workspace = app::Workspace::Vfx;
                    app.vfx.select(0);
                    app.vfx.playing = false;
                    app.vfx.time = 0.55;
                    app.vfx.selected_clip = Some(2);
                    app.vfx.selected_clips = vec![2];
                    let p = app.vfx.clips[2].params;
                    app.vfx.load_sliders_from(&p);
                    app.vfx.blend = 2;
                    app.vfx.hi = [255, 214, 120];
                    app.vfx.hi_amt = 0.85;
                    app.vfx.write_sliders_to_clips();
                    app.vfx.basic = true;
                }
                _ => {}
            }
            Ok(Box::new(app))
        }),
    )
}