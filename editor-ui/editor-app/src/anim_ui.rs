//! 动画 / 剪辑工作区：动作库、剪辑序列、可编辑关键帧时间轴、一致性检查。
//! 这里的每一项都在把 ALT 时间轴（AnimLayerTracker）的能力翻成 Rust 原生实现。

use eframe::egui::{
    pos2, vec2, Align, Align2, Button, Color32, Context, CornerRadius, DragValue, FontId, Frame,
    Layout, Pos2, Rect, RichText, Sense, Shape, Stroke, StrokeKind, TextEdit, Ui, UiBuilder,
};
use ui_kit::theme::{Colors, Theme};
use ui_kit::widgets as w;

use crate::anim::{self, Fix, Interp, Kind};
use crate::skeleton::{self, RigId};
use crate::app::EditorApp;

const TIMELINE_HEADER_W: f32 = 118.0;

/// 时间轴「帧 ↔ 屏幕 x」换算：可视窗 [s, e] 映射到 [x0, x1]（缩放 / 平移都只动这四个数）。
#[derive(Clone, Copy)]
struct TLGeo {
    x0: f32,
    x1: f32,
    s: f32,
    e: f32,
}
impl TLGeo {
    fn tw(&self) -> f32 {
        (self.x1 - self.x0).max(1.0)
    }
    fn span(&self) -> f32 {
        (self.e - self.s).max(0.001)
    }
    fn x(&self, f: f32) -> f32 {
        self.x0 + (f - self.s) / self.span() * self.tw()
    }
    fn f(&self, x: f32) -> f32 {
        self.s + (x - self.x0) / self.tw() * self.span()
    }
    fn px_per_frame(&self) -> f32 {
        self.tw() / self.span()
    }
}

/// 关键帧类型色：位移红 / 旋转绿 / 自转青 / 缩放橙 / 特效玫红 / 事件黄（第十三轮起默认主题无蓝无紫）。
/// 色弱主题（`Variant::Colorblind`）换成 Okabe-Ito 色板（+ 青色给自转）：形状双编码仍然保留。
pub fn kind_color(theme: &Theme, k: Kind) -> Color32 {
    if theme.variant == ui_kit::theme::Variant::Colorblind {
        return match k {
            Kind::Pos => Color32::from_rgb(0xD5, 0x5E, 0x00),
            Kind::Rot => Color32::from_rgb(0x00, 0x9E, 0x73),
            Kind::Spin => Color32::from_rgb(0x56, 0xB4, 0xE9),
            Kind::Scale => Color32::from_rgb(0x00, 0x72, 0xB2),
            Kind::Fx => Color32::from_rgb(0xCC, 0x79, 0xA7),
            Kind::Event => Color32::from_rgb(0xE6, 0x9F, 0x00),
        };
    }
    match k {
        Kind::Pos => Color32::from_rgb(0xF8, 0x71, 0x71),
        Kind::Rot => Color32::from_rgb(0x4A, 0xDE, 0x80),
        Kind::Spin => Color32::from_rgb(0x2D, 0xD4, 0xBF),
        Kind::Scale => Color32::from_rgb(0xFB, 0x92, 0x3C),
        Kind::Fx => Color32::from_rgb(0xF4, 0x72, 0xB6),
        Kind::Event => Color32::from_rgb(0xFB, 0xBF, 0x24),
    }
}

fn fmt_factor(f: f32) -> String {
    let s = format!("{:.2}", f);
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn fix_label(f: Fix) -> &'static str {
    match f {
        Fix::None => "",
        Fix::Snap => "卡帧",
        Fix::LoopSeam => "修复",
        Fix::AlignAll => "对齐",
    }
}

fn fix_tip(f: Fix) -> &'static str {
    match f {
        Fix::None => "",
        Fix::Snap => "一键把亚帧关键帧吸回最近的整帧",
        Fix::LoopSeam => "把末帧姿势贴成和首帧一样，循环时不跳",
        Fix::AlignAll => "把所有不一致的衔接处：后一段第 0 帧对齐前一段末帧",
    }
}

/// 曲线带纵轴自动取景：按通道关键帧值域上下各留 15% 余量（并限制在通道定义域内）；
/// 贴边 / 值域太窄时向另一端补足，别把曲线压成一条线。活动通道和叠加的“幽灵通道”共用。
fn curve_auto_range(keys: &[anim::Key], c_min: f32, c_max: f32) -> (f32, f32) {
    if keys.is_empty() {
        return (c_min, c_max.max(c_min + 1e-3));
    }
    let mut vmin = f32::INFINITY;
    let mut vmax = f32::NEG_INFINITY;
    for k in keys {
        vmin = vmin.min(k.value);
        vmax = vmax.max(k.value);
    }
    let half = ((vmax - vmin).max((c_max - c_min) * 0.03)) * 1.15;
    let center = (vmin + vmax) * 0.5;
    let mut l = (center - half).max(c_min);
    let mut h = (center + half).min(c_max);
    if (h - l) < half * 1.6 {
        if l <= c_min + 1e-4 {
            h = (l + half * 2.0).min(c_max);
        } else {
            l = (h - half * 2.0).max(c_min);
        }
    }
    (l, h.max(l + 1e-3))
}

/// 第十一轮：挂点特效「只读行」（内置模板用）：色点 + 种类 · 挂哪根骨的哪端 · 触发通道，下行是说明 / 缩放 / 阈值。
fn fx_read_rows(ui: &mut Ui, theme: &Theme, sk: &skeleton::Skeleton, fx: &[skeleton::FxDef]) {
    for d in fx {
        let bname = sk
            .bones
            .get(d.bone.min(sk.bones.len().saturating_sub(1)))
            .map(|b| b.name)
            .unwrap_or("?");
        let cname = sk.defs.get(d.ch).map(|c| c.0).unwrap_or("?");
        ui.horizontal(|ui| {
            let col = Color32::from_rgb(d.color[0], d.color[1], d.color[2]);
            let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
            ui.painter().circle_filled(r.center(), 4.5, col);
            ui.label(
                RichText::new(format!(
                    "{} · 挂 {}（{}）· ch{} {}",
                    d.kind.label(),
                    bname,
                    if d.at_tip { "末端" } else { "关节" },
                    d.ch,
                    cname
                ))
                .size(11.0)
                .color(theme.colors.text_2),
            );
        });
        ui.label(w::dim(
            theme,
            format!("    {} · 缩放 {:.2} · 阈值 {:.2}", d.kind.desc(), d.scale, d.threshold),
        ));
    }
}

/// 面板里只发“意图”，画完统一在 `EditorApp::apply_anim_act` 里改数据，避免借用打架。
#[derive(Clone, Copy)]
pub enum Act {
    None,
    SelectClip(usize),
    AppendSeq(usize),
    RemoveSeq(usize),
    AlignJunction(usize),
    Undo,
    Redo,
    PlayPause,
    Rewind,
    AddKey,
    DelSel,
    Snap,
    ClearWarps,
    SetIn,
    SetOut,
    ClearRange,
    Trim,
    Speed(f32),
    RemoveWarp(usize),
    FixLoop,
    AlignAll,
    ToggleLoop,
    TogglePlaybackLoop,
    ToggleOnion,
    ToggleTrail,
    ToggleSnap,
    ToggleThumbs,
    /// 曲线编辑器带开 / 关
    ToggleCurve,
    /// 时间轴缩放（以播放头为不动点）
    ZoomIn,
    ZoomOut,
    ZoomFit,
    /// 剪辑序列：把第 from 段拖到第 to 位
    MoveSeq(usize, usize),
    /// 剪辑序列：键盘 / 右键把第 i 段左移（d=-1）或右移（d=+1）一位
    MoveSeqBy(usize, i8),
    /// 重置某个关键帧的贝塞尔缓动手柄
    ResetHandles { ch: usize, ki: usize },
    /// 曲线带叠加：固定 / 取消固定某通道（切到别的通道后仍以淡色曲线留在曲线带里）
    PinCurve(usize),
    /// 点缩略图 / 跳帧：把播放头停到这一输出帧
    Seek(f32),
    /// 右键菜单：把当前选中的所有关键帧缓动一次改掉（可撤销）
    SetInterpSelected(Interp),
    /// 空状态按钮：选中第 ch 个通道（并清掉旧的关键帧多选）
    SelectChannel(usize),
    /// 第十轮：切骨架模板（人形剑士 / 四臂魔像 / 突击坦克）——整套动作库 / 通道 / 3D 舞台一起换
    SetRig(RigId),
    /// 第十一轮：把当前骨架复制为自定义骨架并切过去（之后右栏「骨骼 · 改骨」可写）
    MakeCustom,
    /// 第十一轮：打开「导入 glTF 骨架」弹窗
    ImportGltf,
    /// 第十一轮：给第 b 根骨加一根子骨 / 删掉第 b 根骨（自定义骨架才有效）
    AddBone(usize),
    DelBone(usize),
    KeyEdit {
        ch: usize,
        ki: usize,
        frame: Option<f32>,
        value: Option<f32>,
        interp: Option<Interp>,
        delete: bool,
    },
}

impl EditorApp {
    pub fn apply_anim_act(&mut self, act: Act) {
        match act {
            Act::None => {}
            Act::SelectClip(i) => {
                self.anim.select_clip(i);
            }
            Act::AppendSeq(i) => {
                let m = self.anim.append_seq(i);
                self.toast(m);
            }
            Act::RemoveSeq(i) => {
                let m = self.anim.remove_seq(i);
                self.toast(m);
            }
            Act::AlignJunction(j) => {
                let m = self.anim.align_junction(j);
                self.toast(m);
            }
            Act::Undo => {
                if self.anim.undo() {
                    self.toast("已撤销（Ctrl+Shift+Z 重做）");
                } else {
                    self.toast("没有可撤销的操作");
                }
            }
            Act::Redo => {
                if self.anim.redo() {
                    self.toast("已重做");
                } else {
                    self.toast("没有可重做的操作");
                }
            }
            Act::PlayPause => self.anim.stop_toggle(),
            Act::Rewind => self.anim.rewind(),
            Act::AddKey => {
                let ch = self
                    .anim
                    .active_channel
                    .or_else(|| self.anim.clip().selected_key().map(|(c, _)| c));
                match ch {
                    Some(ch) => {
                        let m = self.anim.add_key(ch);
                        self.toast(m);
                    }
                    None => self.toast("先点时间轴左侧一行通道名，再按 K 打关键帧"),
                }
            }
            Act::DelSel => {
                let m = self.anim.delete_selected();
                self.toast(m);
            }
            Act::Snap => {
                let (n, left) = self.anim.snap_all_to_frames();
                if n == 0 {
                    self.toast("没有亚帧关键帧，已经全部在整帧上");
                } else {
                    self.toast(format!(
                        "已卡帧：{} 个亚帧关键帧吸回整帧，剩余亚帧 {}",
                        n, left
                    ));
                }
            }
            Act::ClearWarps => {
                let m = self.anim.clear_warps();
                self.toast(m);
            }
            Act::SetIn => self.anim.set_in(),
            Act::SetOut => self.anim.set_out(),
            Act::ClearRange => self.anim.clear_range(),
            Act::Trim => match self.anim.trim_to_range() {
                Ok(m) => self.toast(m),
                Err(m) => self.toast(m),
            },
            Act::Speed(f) => match self.anim.apply_speed(f) {
                Ok(m) => self.toast(m),
                Err(m) => self.toast(m),
            },
            Act::RemoveWarp(i) => {
                let m = self.anim.remove_warp(i);
                self.toast(m);
            }
            Act::FixLoop => match self.anim.fix_loop_seam() {
                Ok(m) => self.toast(m),
                Err(m) => self.toast(m),
            },
            Act::AlignAll => {
                let m = self.anim.align_all_junctions();
                self.toast(m);
            }
            Act::ToggleLoop => self.anim.toggle_loop(),
            Act::TogglePlaybackLoop => self.anim.looping = !self.anim.looping,
            Act::ToggleOnion => self.anim.onion = !self.anim.onion,
            Act::ToggleTrail => self.anim.trail = !self.anim.trail,
            Act::ToggleSnap => self.anim.snap = !self.anim.snap,
            Act::ToggleThumbs => self.anim.show_thumbs = !self.anim.show_thumbs,
            Act::ToggleCurve => self.anim.show_curve = !self.anim.show_curve,
            Act::ZoomIn => {
                let a = self.anim.time;
                self.anim.tl_set_zoom(self.anim.tl_zoom * 1.5, a);
            }
            Act::ZoomOut => {
                let a = self.anim.time;
                self.anim.tl_set_zoom(self.anim.tl_zoom / 1.5, a);
            }
            Act::ZoomFit => self.anim.tl_fit(),
            Act::MoveSeq(from, to) => {
                let m = self.anim.move_seq(from, to);
                if !m.is_empty() {
                    self.toast(m);
                }
            }
            Act::MoveSeqBy(i, d) => {
                let n = self.anim.seq.len();
                let to = i as isize + d as isize;
                if i >= n {
                    self.anim.seq_sel = None;
                } else if to < 0 || to >= n as isize {
                    self.toast(if d < 0 {
                        "已是剪辑序列第 1 段，不能再左移".to_string()
                    } else {
                        format!("已是剪辑序列最后一段（共 {} 段），不能再右移", n)
                    });
                } else {
                    let m = self.anim.move_seq(i, to as usize);
                    if !m.is_empty() {
                        self.toast(m);
                    }
                }
            }
            Act::ResetHandles { ch, ki } => {
                let cur = self.anim.cur;
                if ch < self.anim.clips[cur].channels.len()
                    && ki < self.anim.clips[cur].channels[ch].keys.len()
                {
                    self.anim.snapshot();
                    self.anim.clips[cur].channels[ch].keys[ki].reset_handles();
                    self.toast("已重置缓动手柄：回到默认平滑曲线（Ctrl+Z 可撤销）");
                }
            }
            Act::PinCurve(ch) => {
                if ch < self.anim.clips[self.anim.cur].channels.len() {
                    let on = !self.anim.curve_pins[ch];
                    self.anim.curve_pins[ch] = on;
                    let name = self.anim.clips[self.anim.cur].channels[ch].name;
                    if on {
                        // 固定了却看不到曲线带等于白固定：顺手把它打开
                        self.anim.show_curve = true;
                        self.toast(format!(
                            "曲线带叠加：已固定「{}」· 切到别的通道它仍以淡色留在曲线带里",
                            name
                        ));
                    } else {
                        self.toast(format!("曲线带叠加：已取消固定「{}」", name));
                    }
                }
            }
            Act::Seek(f) => {
                self.anim.playing = false;
                self.anim.drag_mode = 0;
                self.anim.time = f.clamp(0.0, self.anim.len());
                self.anim.tl_ensure_visible();
            }
            Act::SetRig(rig) => {
                let m = self.anim.switch_rig(rig);
                if !m.is_empty() {
                    self.toast(m);
                }
                self.rig_tree_open = self.anim.is_custom();
                self.bone_edit = 0;
            }
            Act::MakeCustom => {
                let m = self.anim.switch_to_custom();
                if !m.is_empty() {
                    self.toast(m);
                }
                self.rig_tree_open = true;
                self.bone_edit = 0;
            }
            Act::ImportGltf => crate::dialog::open_import(self),
            Act::AddBone(b) => {
                let m = self.anim.add_bone(b);
                self.toast(m);
                if self.anim.is_custom() {
                    self.bone_edit = self.anim.skeleton().bones.len().saturating_sub(1);
                    self.rig_tree_open = true;
                }
            }
            Act::DelBone(b) => {
                let m = self.anim.remove_bone(b);
                self.toast(m);
                let n = self.anim.skeleton().bones.len();
                if self.bone_edit >= n {
                    self.bone_edit = n.saturating_sub(1);
                }
            }
            Act::SelectChannel(ch) => {
                let cur = self.anim.cur;
                let name = self.anim.clips[cur].channels.get(ch).map(|c| c.name);
                if let Some(name) = name {
                    self.anim.clips[cur].clear_selection();
                    self.anim.active_channel = Some(ch);
                    self.toast(format!("已选通道「{}」· 拖播放头后按 K 打帧", name));
                }
            }
            Act::SetInterpSelected(it) => {
                let cur = self.anim.cur;
                if self.anim.clips[cur].selected_count() == 0 {
                    self.toast("先选中关键帧（点一下菱形，Shift / Ctrl 多选）");
                    return;
                }
                self.anim.snapshot();
                let mut n = 0;
                for chan in self.anim.clips[cur].channels.iter_mut() {
                    for k in chan.keys.iter_mut() {
                        if k.selected {
                            k.interp = it;
                            n += 1;
                        }
                    }
                }
                self.toast(format!("已把 {} 个关键帧的缓动改成「{}」（可撤销）", n, it.label()));
            }
            Act::KeyEdit {
                ch,
                ki,
                frame,
                value,
                interp,
                delete,
            } => {
                let cur = self.anim.cur;
                if ch >= self.anim.clips[cur].channels.len()
                    || ki >= self.anim.clips[cur].channels[ch].keys.len()
                {
                    return;
                }
                self.anim.snapshot();
                let base_len = self.anim.clips[cur].base_len;
                let clip = &mut self.anim.clips[cur];
                if delete {
                    clip.channels[ch].keys.remove(ki);
                } else {
                    let k = &mut clip.channels[ch].keys[ki];
                    if let Some(f) = frame {
                        k.frame = f.clamp(0.0, base_len);
                    }
                    if let Some(v) = value {
                        k.value = v;
                    }
                    if let Some(i) = interp {
                        k.interp = i;
                    }
                }
                clip.sort_all();
            }
        }
    }

    pub fn show_anim(&mut self, ctx: &Context, theme: &Theme) {
        // 工程恢复 / 重置示例会换掉整份动作库：确保「工程 · 主角移动/弹跳」（trit-anim 内核剪辑）还挂着
        self.ensure_anim_project();
        let mut acts: Vec<Act> = Vec::new();
        if !self.zen {
            self.anim_timeline_panel(ctx, theme, &mut acts);
            // 画布优先：左右栏可以折叠成 34px 的窄 rail（[ / ] 或面板抬头的 ‹ › 按钮），视口随之变宽
            if self.anim_left_collapsed {
                self.anim_left_rail(ctx, theme);
            } else {
                self.anim_left_panel(ctx, theme, &mut acts);
            }
            if self.anim_right_collapsed {
                self.anim_right_rail(ctx, theme);
            } else {
                self.anim_right_panel(ctx, theme, &mut acts);
            }
        }
        self.anim_center(ctx, theme, &mut acts);
        for a in acts {
            self.apply_anim_act(a);
        }
        // 工程动作编辑 → 写回 studio_sequence.motion.json（拖键 / 改值 / 加删 / 改缓动 / 撤销重做都在这里收口）
        self.sync_anim_project_asset();
    }

    /// 折叠后的左栏：34px 窄 rail —— 展开按钮 + 竖排「动作库」+ 没过的检查数
    fn anim_left_rail(&mut self, ctx: &Context, theme: &Theme) {
        egui::SidePanel::left("anim_library_rail")
            .resizable(false)
            .exact_width(34.0)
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
                let mut expand = false;
                ui.vertical_centered(|ui| {
                    if w::chip(ui, theme, "›", false)
                        .on_hover_text(crate::cmd::tip(crate::cmd::Cmd::ViewCollapseLeft))
                        .clicked()
                    {
                        expand = true;
                    }
                    ui.add_space(12.0);
                    for ch in "动作库".chars() {
                        ui.label(
                            RichText::new(ch.to_string())
                                .size(11.0)
                                .color(theme.colors.text_3),
                        );
                    }
                    let bad = self.anim.checks().iter().filter(|c| !c.ok).count();
                    if bad > 0 {
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new(format!("!{}", bad))
                                .size(11.0)
                                .strong()
                                .color(theme.colors.warn),
                        );
                    }
                });
                if expand {
                    self.anim_left_collapsed = false;
                }
            });
    }

    /// 折叠后的右栏：34px 窄 rail
    fn anim_right_rail(&mut self, ctx: &Context, theme: &Theme) {
        egui::SidePanel::right("anim_inspector_rail")
            .resizable(false)
            .exact_width(34.0)
            .frame(Frame::NONE)
            .show(ctx, |ui| {
                let full = ui.max_rect();
                w::paint_panel_bg(ui, theme);
                ui.painter().vline(
                    full.left() + 0.5,
                    full.y_range(),
                    Stroke::new(1.0_f32, theme.colors.line),
                );
                ui.add_space(8.0);
                let mut expand = false;
                ui.vertical_centered(|ui| {
                    if w::chip(ui, theme, "‹", false)
                        .on_hover_text(crate::cmd::tip(crate::cmd::Cmd::ViewCollapseRight))
                        .clicked()
                    {
                        expand = true;
                    }
                    ui.add_space(12.0);
                    for ch in "检视器".chars() {
                        ui.label(
                            RichText::new(ch.to_string())
                                .size(11.0)
                                .color(theme.colors.text_3),
                        );
                    }
                });
                if expand {
                    self.anim_right_collapsed = false;
                }
            });
    }

    // ── 中间：人偶预览视口 ──────────────────────────────────────

    fn anim_center(&mut self, ctx: &Context, theme: &Theme, acts: &mut Vec<Act>) {
        egui::CentralPanel::default()
            .frame(Frame::NONE)
            .show(ctx, |ui| {
                let full = ui.max_rect();
                w::paint_canvas_bg(ui, theme);

                // ── 第九轮：3D 舞台轨道相机 ────────────────────────────
                // 转台自动环绕（预览时边看边转；一动鼠标拖拽就停）
                if self.anim.cam_spin {
                    let dt = ctx.input(|i| i.stable_dt).min(0.05);
                    self.anim.cam.yaw += dt * 0.55;
                    self.anim.cam.clamp();
                    ctx.request_repaint();
                }
                // 交互先注册、浮层（chips / 镜头条）后建 → 浮层在上、拖不到底下的舞台
                // ── 第十二轮：关节拖拽 gizmo（自定义骨架 + 选中不是根骨那根）──
                let gizmo_bone = {
                    let sk = self.anim.skeleton();
                    let b = self.bone_edit.min(sk.bones.len().saturating_sub(1));
                    if self.anim.is_custom() && sk.bones.get(b).map(|x| x.parent.is_some()).unwrap_or(false) {
                        Some(b)
                    } else {
                        None
                    }
                };
                let gizmo_geom = gizmo_bone.and_then(|b| {
                    let pose = self.anim.clip().pose(self.anim.time);
                    crate::paint::joint_gizmo_geom(full, self.anim.skeleton(), &pose, b, self.anim.cam)
                });
                let cam_resp = ui.interact(
                    full,
                    ui.id().with("anim_stage_cam"),
                    Sense::click_and_drag(),
                );
                // 按在轴上 → 拖关节（改这根骨的 offset）；按在空白 → 照旧转镜头
                if cam_resp.drag_started() {
                    // 同关键帧拖拽：drag_started 触发时指针已经移过阈值，命中要用「按下原点」
                    let press = ctx
                        .input(|i| i.pointer.press_origin())
                        .or_else(|| ctx.input(|i| i.pointer.interact_pos()));
                    if let (Some(g), Some(pos)) = (&gizmo_geom, press) {
                        if let Some(ax) = crate::paint::pick_joint_gizmo(g, pos) {
                            let b = gizmo_bone.unwrap_or(0);
                            let off = self.anim.skeleton().bones[b].offset;
                            self.gizmo_drag = Some(crate::paint::GizmoDrag {
                                bone: b,
                                axis: ax,
                                start_mouse: pos,
                                start_offset: off,
                                axis_px: g.tips[ax] - g.joint,
                                len: g.len,
                                snapped: false,
                            });
                            self.anim.cam_spin = false;
                        }
                    }
                }
                if let Some(mut drag) = self.gizmo_drag {
                    let down = ctx.input(|i| i.pointer.primary_down());
                    let cur = ctx.input(|i| i.pointer.latest_pos());
                    if down {
                        if let Some(m) = cur {
                            let l2 = drag.axis_px.length_sq();
                            if l2 > 4.0 {
                                // 沿轴走：指针位移在轴屏幕方向上的投影 → 换算成 cm（按按下那一刻的轴长线性换算）
                                let cm = (m - drag.start_mouse).dot(drag.axis_px) / l2 * drag.len;
                                let mut off = drag.start_offset;
                                let comp = match drag.axis { 0 => off.x, 1 => off.y, _ => off.z } + cm;
                                let comp = (comp * 10.0).round() / 10.0; // 0.1cm 取整
                                match drag.axis {
                                    0 => off.x = comp,
                                    1 => off.y = comp,
                                    _ => off.z = comp,
                                }
                                let diff = off.sub(drag.start_offset);
                                if diff.x.abs() + diff.y.abs() + diff.z.abs() > 1e-4 {
                                    if !drag.snapped {
                                        // 第一次真的挪动才拍快照：点一下没拖不占撤销步
                                        self.anim.snapshot();
                                        drag.snapped = true;
                                    }
                                    if let Some(c) = self.anim.custom.as_mut() {
                                        c.skel.bones[drag.bone].offset = off;
                                    }
                                    self.anim.sync_custom();
                                }
                            }
                        }
                        ctx.request_repaint();
                        self.gizmo_drag = Some(drag);
                    } else {
                        // 松手：有挪动就给 Toast
                        if drag.snapped {
                            if let Some(c) = self.anim.custom.as_ref() {
                                if let Some(b) = c.skel.bones.get(drag.bone) {
                                    let d = b.offset.sub(drag.start_offset);
                                    let msg = format!(
                                        "已挪动关节「{}」Δ({:+.1}, {:+.1}, {:+.1}) cm · 偏移 = ({:.1}, {:.1}, {:.1}) · Ctrl+Z 可撤销",
                                        b.name, d.x, d.y, d.z, b.offset.x, b.offset.y, b.offset.z
                                    );
                                    self.toast(msg);
                                }
                            }
                        }
                        self.gizmo_drag = None;
                    }
                }
                if cam_resp.dragged() && self.gizmo_drag.is_none() {
                    let d = cam_resp.drag_delta();
                    self.anim.cam.yaw -= d.x * 0.008; // 往右拖 → 物体跟手向右转（相机往左绕）
                    self.anim.cam.pitch += d.y * 0.006; // 往下拖 → 镜头升高俯看
                    self.anim.cam_spin = false;
                    self.anim.cam.clamp();
                    ctx.request_repaint();
                }
                let hover_axis = if self.gizmo_drag.is_none() && cam_resp.hovered() {
                    ctx.input(|i| i.pointer.interact_pos()).and_then(|m| {
                        gizmo_geom
                            .as_ref()
                            .and_then(|g| crate::paint::pick_joint_gizmo(g, m))
                    })
                } else {
                    None
                };
                if self.gizmo_drag.is_some() {
                    ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                } else if hover_axis.is_some() {
                    ctx.set_cursor_icon(egui::CursorIcon::Grab);
                }
                if cam_resp.hovered() {
                    let sc = ctx.input(|i| i.smooth_scroll_delta.y);
                    if sc.abs() > 0.01 {
                        // 滚轮往前推 → 镜头推近（距离按指数缩）
                        self.anim.cam.dist *= (-sc * 0.0016).exp();
                        self.anim.cam.clamp();
                    }
                }
                if cam_resp.double_clicked() {
                    // 双击空白（不在浮层上）→ 回默认 3/4 透视镜头
                    self.anim.cam = anim::CAM_DEFAULT;
                    self.anim.cam_spin = false;
                }

                let t = self.anim.time;
                let onion = self.anim.onion;
                let trail = self.anim.trail;
                let skel = self.anim.skeleton();
                crate::paint::anim_stage(
                    ui.painter(),
                    full,
                    skel,
                    self.anim.clip(),
                    t,
                    onion,
                    trail,
                    self.anim.cam,
                );
                // 关节 gizmo 画在模型之上、左上角文字之前
                if let Some(g) = &gizmo_geom {
                    crate::paint::draw_joint_gizmo(
                        ui.painter(),
                        g,
                        self.gizmo_drag.map(|d| d.axis),
                        hover_axis,
                    );
                }

                {
                    let p = ui.painter_at(full);
                    let clip = self.anim.clip();
                    let len = clip.len_out();
                    let pose = clip.pose(t);
                    let x = full.left() + 14.0;
                    let y = full.top() + 12.0;
                    let title_font = FontId::proportional(13.0);
                    p.text(pos2(x, y), Align2::LEFT_TOP, clip.name, title_font.clone(), theme.colors.text_1);
                    let tw = p
                        .layout_no_wrap(clip.name.to_string(), title_font, theme.colors.text_1)
                        .size()
                        .x;
                    // 命中帧徽标（骨架定义的事件通道开着的时候亮：人形 / 四臂 = ch15，载具 = ch14）
                    let hit_now = self
                        .anim
                        .skeleton()
                        .hit_ch
                        .map(|c| pose.get(c).copied().unwrap_or(0.0) > 0.5)
                        .unwrap_or(false);
                    if hit_now {
                        let bx = x + tw + 12.0;
                        let br = Rect::from_min_size(pos2(bx, y + 1.0), vec2(74.0, 18.0));
                        p.rect_filled(br, CornerRadius::same(9), Colors::alpha(theme.colors.warn, 34));
                        p.rect_stroke(
                            br,
                            CornerRadius::same(9),
                            Stroke::new(1.0_f32, theme.colors.warn),
                            StrokeKind::Inside,
                        );
                        p.text(
                            br.center(),
                            Align2::CENTER_CENTER,
                            "● 命中帧",
                            FontId::proportional(11.0),
                            theme.colors.warn,
                        );
                    }
                    p.text(
                        pos2(x, y + 22.0),
                        Align2::LEFT_TOP,
                        format!(
                            "F {:>4.1} / {:.0}   ·   {:.2} s @ {:.0} fps",
                            t,
                            len,
                            t / anim::FPS,
                            anim::FPS
                        ),
                        FontId::monospace(11.5),
                        theme.colors.text_2,
                    );
                    // 关键姿势标签
                    let mut nearest: Option<(f32, &'static str)> = None;
                    for (tf, name) in &clip.pose_tags {
                        let out_f = anim::map_frame(*tf, &clip.warps);
                        let d = (out_f - t).abs();
                        if d <= 2.0 && nearest.map(|(nd, _)| d < nd).unwrap_or(true) {
                            nearest = Some((d, name));
                        }
                    }
                    if let Some((_, name)) = nearest {
                        p.text(
                            pos2(x, y + 42.0),
                            Align2::LEFT_TOP,
                            format!("◆ 关键姿势：{}", name),
                            FontId::proportional(11.0),
                            theme.colors.accent,
                        );
                    }
                    // 洋葱皮图例
                    let ly = full.bottom() - 16.0;
                    p.circle_filled(pos2(x + 4.0, ly), 4.0, Color32::from_rgba_unmultiplied(0x3D, 0xC9, 0xAE, 150));
                    p.text(pos2(x + 12.0, ly), Align2::LEFT_CENTER, "前 2 帧", FontId::proportional(10.0), theme.colors.text_3);
                    p.circle_filled(pos2(x + 58.0, ly), 4.0, Color32::from_rgba_unmultiplied(0xF5, 0xA6, 0x6B, 150));
                    p.text(pos2(x + 66.0, ly), Align2::LEFT_CENTER, "后 2 帧", FontId::proportional(10.0), theme.colors.text_3);
                    // 视口窄的时候换成短版提示（长版会被舞台右缘裁掉半句）
                    let hint = if full.width() < 660.0 {
                        "· 空格 播放 · ←/→ 逐帧 · K 打帧 · 拖拽转视角 · 滚轮推拉 · 双击复位"
                    } else {
                        "· 空格 播放 · ←/→ 逐帧 · K 打帧 · Del 删帧 · Ctrl+Z 撤销 · 拖拽舞台转 3D 视角 / 滚轮推拉 / 双击复位"
                    };
                    p.text(
                        pos2(x + 118.0, ly),
                        Align2::LEFT_CENTER,
                        hint,
                        FontId::proportional(10.0),
                        theme.colors.text_3,
                    );
                    if self.zen {
                        p.text(
                            full.right_top() + vec2(-14.0, 12.0),
                            Align2::RIGHT_TOP,
                            "专注模式 · Tab 退出",
                            FontId::proportional(11.0),
                            theme.colors.text_3,
                        );
                    }
                }

                // 视口内悬浮玻璃条（白名单）：循环预览 / 吸附整帧 / 轨迹 / 洋葱皮 / 缩略图
                // 视口窄（< 660px）时折成两行，免得盖住左上角的动作名 / 帧读数（旧版会压上去）
                if !self.zen {
                    let narrow = full.width() < 660.0;
                    let chips: [(&str, bool, &str); 6] = [
                        ("循环预览", self.anim.looping, "循环播放（播到末帧回到第 0 帧）"),
                        ("吸附整帧", self.anim.snap, "拖动关键帧时吸附到整帧"),
                        ("轨迹", self.anim.trail, "显示根节点运动轨迹（随变速重新采样）"),
                        ("洋葱皮", self.anim.onion, "前 2 帧（青绿）/ 后 2 帧（橙）残影"),
                        ("缩略图", self.anim.show_thumbs, "刻度尺下的关键姿势缩略图带（点格子跳到那一帧）"),
                        ("曲线", self.anim.show_curve, "曲线编辑器带：当前通道的缓动曲线；拖关键帧点改值/改帧，拖圆点手柄弯曲线"),
                    ];
                    let mut tb = ui.new_child(
                        UiBuilder::new()
                            .max_rect(full.shrink(8.0))
                            .layout(Layout::right_to_left(Align::TOP)),
                    );
                    ui_kit::glass::glass_show(
                        &mut tb,
                        theme,
                        ui_kit::glass::glass_bar_frame(theme),
                        |ui| {
                            let mut chip_at = |ui: &mut Ui, i: usize| {
                                let (label, on, tip) = chips[i];
                                if w::chip(ui, theme, label, on).on_hover_text(tip).clicked() {
                                    acts.push(match i {
                                        0 => Act::TogglePlaybackLoop,
                                        1 => Act::ToggleSnap,
                                        2 => Act::ToggleTrail,
                                        3 => Act::ToggleOnion,
                                        4 => Act::ToggleThumbs,
                                        _ => Act::ToggleCurve,
                                    });
                                }
                            };
                            if narrow {
                                // 用定宽子容器（200px）装两行，玻璃条才会缩成右上角的小药丸；
                                // 直接 ui.vertical 会吃满整行可用宽度，把条撑成一整块盖住舞台。
                                ui.allocate_ui_with_layout(
                                    vec2(200.0, 0.0),
                                    Layout::top_down(Align::Min),
                                    |ui| {
                                        ui.spacing_mut().item_spacing.y = 4.0;
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 4.0;
                                            chip_at(ui, 0);
                                            chip_at(ui, 1);
                                            chip_at(ui, 2);
                                        });
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 4.0;
                                            chip_at(ui, 3);
                                            chip_at(ui, 4);
                                            chip_at(ui, 5);
                                        });
                                    },
                                );
                            } else {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 4.0;
                                    for i in 0..chips.len() {
                                        chip_at(ui, i);
                                    }
                                });
                            }
                        },
                    );

                    // 第九轮：3D 镜头条 —— 主浮条下方、靠右上：透视 / 前 / 侧 / 顶 / 背 + 转台环绕
                    let top_off = if narrow { 74.0 } else { 46.0 };
                    let bar_rect = Rect::from_min_max(
                        pos2(full.left() + 8.0, full.top() + top_off),
                        pos2(full.right() - 8.0, full.bottom() - 8.0),
                    );
                    let mut cb = ui.new_child(
                        UiBuilder::new()
                            .max_rect(bar_rect)
                            .layout(Layout::right_to_left(Align::TOP)),
                    );
                    let presets: [(&str, anim::Cam, &str); 5] = [
                        ("透视", anim::CAM_DEFAULT, "默认 3/4 透视视角 · 拖拽舞台转视角 · 滚轮推拉 · 双击复位"),
                        ("前", anim::CAM_FRONT, "正面：看左右对称 / 手臂外展"),
                        ("侧", anim::CAM_SIDE, "侧面：老 2D 版的视角，看前后摆动"),
                        ("顶", anim::CAM_TOP, "俯视：看横扫弧线 / 纵深位移"),
                        ("背", anim::CAM_BACK, "背面"),
                    ];
                    ui_kit::glass::glass_show(
                        &mut cb,
                        theme,
                        ui_kit::glass::glass_bar_frame(theme),
                        |ui| {
                            // 父布局是 right_to_left（靠右上停靠），所以这里按「视觉倒序」加：
                            // 最终从左到右 = 3D 视角 | 透视 前 侧 顶 背 | 环绕
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                if w::chip(ui, theme, "环绕", self.anim.cam_spin)
                                    .on_hover_text("转台自动环绕：预览时镜头匀速绕着人偶转；拖拽舞台或点镜头预设即停")
                                    .clicked()
                                {
                                    self.anim.cam_spin = !self.anim.cam_spin;
                                }
                                for (label, preset, tip) in presets.iter().rev() {
                                    let on = !self.anim.cam_spin && self.anim.cam.same_dir(preset);
                                    if w::chip(ui, theme, label, on).on_hover_text(*tip).clicked() {
                                        self.anim.cam = *preset;
                                        self.anim.cam_spin = false;
                                    }
                                }
                                ui.label(
                                    RichText::new("3D 视角")
                                        .font(FontId::proportional(10.0))
                                        .color(theme.colors.text_3),
                                );
                            });
                        },
                    );
                }
            });
    }

    // ── 左：动作库 + 动作一致性检查 ────────────────────────────

    /// 左栏 · 骨架模板切换 chip 行：人形 / 四臂 / 载具（点一下整套骨架 + 动作库 + 舞台一起换）
    fn anim_rig_bar(&mut self, ui: &mut Ui, theme: &Theme, acts: &mut Vec<Act>) {
        ui.horizontal(|ui| {
            ui.add_space(10.0);
            ui.label(RichText::new("骨架").size(11.0).color(theme.colors.text_3));
            ui.spacing_mut().item_spacing.x = 4.0;
            for rig in RigId::ALL {
                let on = self.anim.rig == rig;
                if w::chip(ui, theme, rig.short(), on)
                    .on_hover_text(format!("{}：{}", rig.name(), rig.tagline()))
                    .clicked()
                    && !on
                {
                    acts.push(Act::SetRig(rig));
                }
            }
            // 第十一轮：有自定义骨架（复制过 / 导入过）时多一个「自己改」chip（切走再切回不丢）
            if self.anim.custom.is_some() {
                let on = self.anim.rig == RigId::Custom;
                let tip = match &self.anim.custom {
                    Some(c) => format!(
                        "{}：自己改 / 导入的骨架 · {} 根骨 · {} 通道（改骨 / 挂点特效都在右栏）",
                        c.skel.name,
                        c.skel.bones.len(),
                        c.skel.defs.len()
                    ),
                    None => String::new(),
                };
                if w::chip(ui, theme, RigId::Custom.short(), on)
                    .on_hover_text(tip)
                    .clicked()
                    && !on
                {
                    acts.push(Act::SetRig(RigId::Custom));
                }
            }
        });
    }

    /// 左栏 · 骨架信息行（当前模板名 · 骨数 · 通道数）+ 右侧「骨骼树」展开 / 收起 chip
    fn anim_bone_header(&mut self, ui: &mut Ui, theme: &Theme) {
        let (name, nb, nc) = {
            let sk = self.anim.skeleton();
            (sk.name, sk.bones.len(), sk.defs.len())
        };
        let open = self.rig_tree_open;
        ui.horizontal(|ui| {
            ui.add_space(10.0);
            ui.label(
                RichText::new(format!("{} · {} 骨 · {} 通道", name, nb, nc))
                    .size(10.5)
                    .color(theme.colors.text_3),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(6.0);
                // 注意：CJK 字体里没有 ▾ / ▸ 字形（会画成豆腐块），这里用纯中文
                let label = if open { "收起骨骼树" } else { "展开骨骼树" };
                if w::chip(ui, theme, label, open)
                    .on_hover_text("展开 / 收起骨骼树：点一根骨头 → 时间轴跳到驱动它的通道（同一根骨高亮）")
                    .clicked()
                {
                    self.rig_tree_open = !open;
                }
            });
        });
    }

    /// 左栏 · 骨骼树：按父骨层级缩进；◆ = 带实体形状（刀片 / 盒子 / 轮盘），• = 胶囊骨段；
    /// 行尾标通道（ch5 / 4 通道 / 固定 = 无独立通道的挂点骨）；点一行选中它绑定的第一个通道。
    fn anim_bone_tree(&mut self, ui: &mut Ui, theme: &Theme, acts: &mut Vec<Act>, outer_h: f32) {
        let sk = self.anim.skeleton();
        let active = self.anim.active_channel;
        let n = sk.bones.len();
        // 树最多占左栏剩余高度的 ~32%（约 5 行），留够空间给动作列表 + 检查卡
        let max_h = (n as f32 * 21.0 + 6.0)
            .clamp(44.0, 158.0)
            .min((outer_h * 0.32).max(88.0));
        // 注意：不要再套 horizontal + vertical —— horizontal 里的子 vertical 可用高度会被压成一行高（~14px），
        // ScrollArea 的 max_height 会被它截断、只显示 3 行。用 outer_margin 做左右 10px 缩进，高度才拿得到左栏剩余高度。
        egui::Frame::NONE
            .outer_margin(egui::Margin { left: 10, right: 10, top: 0, bottom: 0 })
            .show(ui, |ui| {
                egui::Frame::NONE
                    .fill(Colors::alpha(theme.colors.bg_panel_bottom, 140))
                    .stroke(Stroke::new(1.0_f32, theme.colors.line))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(egui::Margin::symmetric(4, 4))
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("anim_bone_tree")
                            .max_height(max_h)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                let w_row = ui.available_width();
                                for b in 0..n {
                                    let bone = &sk.bones[b];
                                    let chs = sk.channels_of_bone(b);
                                    let on = active.map(|c| chs.contains(&c)).unwrap_or(false);
                                    let depth = sk.depth(b);
                                    let (rect, resp) = ui.allocate_exact_size(
                                        vec2(w_row, 20.0),
                                        Sense::click(),
                                    );
                                    let hovered = resp.hovered();
                                    let p = ui.painter();
                                    if on {
                                        p.rect_filled(
                                            rect.shrink2(vec2(2.0, 1.0)),
                                            CornerRadius::same(4),
                                            Colors::alpha(theme.colors.accent, 32),
                                        );
                                    } else if hovered {
                                        p.rect_filled(
                                            rect.shrink2(vec2(2.0, 1.0)),
                                            CornerRadius::same(4),
                                            Colors::alpha(Color32::WHITE, 8),
                                        );
                                    }
                                    // 层级引导线
                                    let x0 = rect.left() + 9.0;
                                    let guide = Colors::alpha(theme.colors.line, 230);
                                    for lv in 1..=depth {
                                        let gx = x0 + (lv as f32 - 1.0) * 11.0 + 3.0;
                                        p.line_segment(
                                            [
                                                pos2(gx, rect.top() + 2.0),
                                                pos2(gx, rect.bottom() - 2.0),
                                            ],
                                            Stroke::new(1.0_f32, guide),
                                        );
                                    }
                                    let ix = x0 + depth as f32 * 11.0;
                                    let has_shape = !matches!(bone.shape, skeleton::Shape::None);
                                    let dot_col = match bone.tint {
                                        skeleton::Tint::Torso => Color32::from_rgb(0xC2, 0xAE, 0x93),
                                        skeleton::Tint::Accent => Color32::from_rgb(0xE0, 0x9A, 0x5E),
                                        skeleton::Tint::Dark => Color32::from_rgb(0x8E, 0x7D, 0x69),
                                        skeleton::Tint::Head => Color32::from_rgb(0xEA, 0xDB, 0xC2),
                                        _ => Color32::from_rgb(0xAB, 0x98, 0x80),
                                    };
                                    p.text(
                                        pos2(ix, rect.center().y),
                                        Align2::LEFT_CENTER,
                                        if has_shape { "◆" } else { "•" },
                                        FontId::proportional(9.0),
                                        if on { theme.colors.accent } else { dot_col },
                                    );
                                    p.text(
                                        pos2(ix + 12.0, rect.center().y),
                                        Align2::LEFT_CENTER,
                                        bone.name,
                                        FontId::proportional(11.5),
                                        if on || hovered {
                                            theme.colors.text_1
                                        } else {
                                            theme.colors.text_2
                                        },
                                    );
                                    let tag = if chs.is_empty() {
                                        "固定".to_string()
                                    } else if chs.len() == 1 {
                                        format!("ch{}", chs[0])
                                    } else {
                                        format!("{} 通道", chs.len())
                                    };
                                    p.text(
                                        pos2(rect.right() - 6.0, rect.center().y),
                                        Align2::RIGHT_CENTER,
                                        tag,
                                        FontId::monospace(9.0),
                                        theme.colors.text_3,
                                    );
                                    let clicked = resp.clicked();
                                    let mut tip = format!(
                                        "{}\nid：{} · 父骨：{}\n",
                                        bone.name,
                                        bone.id,
                                        bone.parent
                                            .map(|pi| sk.bones[pi].name)
                                            .unwrap_or("（根）")
                                    );
                                    if chs.is_empty() {
                                        tip.push_str("固定挂点骨：没有独立通道，只跟着父骨动");
                                    } else {
                                        tip.push_str("驱动通道：");
                                        for (k, c) in chs.iter().enumerate() {
                                            if k > 0 {
                                                tip.push_str("、");
                                            }
                                            tip.push_str(sk.defs[*c].0);
                                        }
                                        tip.push_str("\n点一下 → 时间轴选中第一个通道");
                                    }
                                    resp.on_hover_text(tip);
                                    if clicked {
                                        // 第十一轮：改骨卡 / 加骨 / 删骨都盯着「当前选中的骨」
                                        self.bone_edit = b;
                                        if let Some(&c) = chs.first() {
                                            acts.push(Act::SelectChannel(c));
                                        }
                                    }
                                }
                            });
                    });
            });
    }

    fn anim_left_panel(&mut self, ctx: &Context, theme: &Theme, acts: &mut Vec<Act>) {
        let sw = ctx.screen_rect().width();
        egui::SidePanel::left("anim_library")
            .resizable(true)
            .default_width((sw * 0.185).clamp(252.0, 264.0))
            .width_range(220.0..=340.0)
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
                        RichText::new("动作库")
                            .size(13.0)
                            .strong()
                            .color(theme.colors.text_1),
                    );
                    ui.label(
                        RichText::new(format!("{}", self.anim.clips.len()))
                            .size(11.0)
                            .color(theme.colors.text_3),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(6.0);
                        ui.label(w::dim(theme, "30 fps"));
                        if w::chip(ui, theme, "收起", false)
                            .on_hover_text(format!("{}（把左栏收起来，给时间线让宽）", crate::cmd::tip(crate::cmd::Cmd::ViewCollapseLeft)))
                            .clicked()
                        {
                            self.anim_left_collapsed = true;
                        }
                    });
                });
                ui.add_space(4.0);
                // ── 第十轮：骨架模板切换 + 骨骼树（数据驱动通用骨架的入口）
                self.anim_rig_bar(ui, theme, acts);
                ui.add_space(3.0);
                self.anim_bone_header(ui, theme);
                if self.rig_tree_open {
                    ui.add_space(2.0);
                    // 用外层左栏的剩余高度算树的上限（嵌套 ui 里拿到的 available_height 会被前一行的布局压缩）
                    let outer_h = ui.available_height();
                    self.anim_bone_tree(ui, theme, acts, outer_h);
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.add_space(10.0);
                    ui.scope(|ui| {
                        ui.set_width((ui.available_width() - 10.0).max(60.0));
                        w::search_edit(ui, theme, &mut self.anim.search, "搜索动作…");
                    });
                });
                ui.add_space(4.0);

                let checks = self.anim.checks();
                // 三种高度三套排法。核心原则：列表的滚动区永远不能被挤成 0 / 负高度——
                // 旧版在小窗（≤768 高的笔记本、1100×680）里就是这样把动作列表的行直接画到检查卡上（UI 冲突）。
                //   ① ≥318：完整检查卡钉底（5 项 + 修复 chip），列表在上方滚动
                //   ② 172–318：迷你检查卡钉底（一行：通过数 + 待修数 + 修复 chip，悬停看明细），
                //      列表区至少还能剩 ≈86px（2 行）；骨架树展开 / 最小窗口时通常落到 ③
                //   ③ <172：列表 + 检查卡合成同一个滚动列（先 3 个动作，滚下去是检查卡）
                let avail_h = ui.available_height();
                if avail_h >= 318.0 {
                    self.anim_checks_pinned(ui, theme, &checks, acts, false);
                    ui.add_space(4.0);
                    self.anim_list_with_fade(ui, theme, acts);
                } else if avail_h >= 172.0 {
                    self.anim_checks_pinned(ui, theme, &checks, acts, true);
                    ui.add_space(4.0);
                    self.anim_list_with_fade(ui, theme, acts);
                } else {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            self.anim_clip_rows(ui, theme, acts);
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                ui.add_space(10.0);
                                ui.vertical(|ui| {
                                    ui.set_width((ui.available_width() - 10.0).max(120.0));
                                    self.anim_checks_card(ui, theme, &checks, acts);
                                });
                            });
                            ui.add_space(8.0);
                        });
                }
            });
    }

    /// 左栏底部：把检查卡钉在左栏底（compact=false 完整版 / true 压缩版）
    fn anim_checks_pinned(
        &mut self,
        ui: &mut Ui,
        theme: &Theme,
        checks: &[anim::Check],
        acts: &mut Vec<Act>,
        compact: bool,
    ) {
        egui::TopBottomPanel::bottom("anim_checks_footer")
            .frame(Frame::NONE)
            .show_inside(ui, |ui| {
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    ui.add_space(10.0);
                    ui.vertical(|ui| {
                        ui.set_width((ui.available_width() - 10.0).max(120.0));
                        if compact {
                            self.anim_checks_compact(ui, theme, checks, acts);
                        } else {
                            self.anim_checks_card(ui, theme, checks, acts);
                        }
                    });
                });
            });
    }

    /// 动作库列表的滚动区 + 底部 18px 渐隐（被截半的那一行溶进面板底色，而不是一刀硬切）
    fn anim_list_with_fade(&mut self, ui: &mut Ui, theme: &Theme, acts: &mut Vec<Act>) {
        let list_rect = ui.available_rect_before_wrap();
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            // 默认 min_scrolled_height=64：列表区被压到 64 以下时视口会硬撑到 64，
            // 多出来的行会漏出渐隐带、钻到下面的钉底检查卡底下（实测 54px 时漏 10px）。归零让视口严格等于列表区。
            .min_scrolled_height(0.0)
            .show(ui, |ui| {
                self.anim_clip_rows(ui, theme, acts);
            });
        // egui 的裁剪框会往外扩几 px（clip_rect_margin），滚动内容会漏到 list_rect 下方 2–3px；
        // 渐隐往下多盖 3px 把它一起压进面板底色，再往下就是检查卡了，不能盖到卡片边框。
        let fb = list_rect.bottom() + 3.0;
        let fade = Rect::from_min_max(pos2(list_rect.left(), fb - 20.0), pos2(list_rect.right(), fb));
        if fade.height() > 0.0 && fade.width() > 0.0 {
            let bg = theme.colors.bg_panel_bottom;
            let c0 = Color32::from_rgba_unmultiplied(bg.r(), bg.g(), bg.b(), 0);
            w::vgradient(ui.painter(), fade, c0, bg);
        }
    }

    /// 左栏 · 「动作一致性检查」压缩版（矮窗口钉底用）：通过数 + 没过的项（带修复 chip），悬停看全部明细
    fn anim_checks_compact(
        &mut self,
        ui: &mut Ui,
        theme: &Theme,
        checks: &[anim::Check],
        acts: &mut Vec<Act>,
    ) {
        // 矮窗口（150–318px）里钉底的迷你检查卡：只有标题 + 一行「通过数 · 没过的项 + 修复 chip」，
        // 完整明细放在悬停提示里。比上一版（每个失败项占一行）矮一半，把高度让给动作列表 / 骨骼树。
        let n = checks.len();
        let n_ok = checks.iter().filter(|c| c.ok).count();
        let all_ok = n_ok == n;
        let failed: Vec<&anim::Check> = checks.iter().filter(|c| !c.ok).collect();
        let mut full = String::new();
        for chk in checks {
            full.push_str(&format!(
                "{} {}：{}\n",
                if chk.ok { "√" } else { "!" },
                chk.title,
                chk.detail
            ));
        }
        let mut summary = String::new();
        for (k, chk) in failed.iter().enumerate() {
            if k > 0 {
                summary.push_str(" · ");
            }
            summary.push_str(&chk.title);
        }
        let mut en = true;
        let fix_first = failed
            .iter()
            .map(|c| c.fix)
            .find(|f| *f != Fix::None && failed.len() <= 2);
        w::component_card(ui, theme, "动作一致性检查", &mut en, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                ui.label(
                    RichText::new(if all_ok { "√" } else { "!" })
                        .size(11.0)
                        .strong()
                        .color(if all_ok { theme.colors.ok } else { theme.colors.warn }),
                );
                ui.label(
                    RichText::new(format!("{}/{} 通过", n_ok, n))
                        .size(11.0)
                        .strong()
                        .color(theme.colors.text_1),
                );
                if !failed.is_empty() {
                    // 只有 1 项失败才把名字写进来；多项时只写数量（名字在悬停明细里），免得被右侧修复 chip 挤断
                    let txt = if failed.len() == 1 {
                        format!("1 项待修 · {}", summary)
                    } else {
                        format!("{} 项待修", failed.len())
                    };
                    ui.label(RichText::new(txt).size(11.0).color(theme.colors.text_3));
                }
                if let Some(fix) = fix_first {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if w::chip(ui, theme, fix_label(fix), false)
                            .on_hover_text(fix_tip(fix))
                            .clicked()
                        {
                            acts.push(match fix {
                                Fix::Snap => Act::Snap,
                                Fix::LoopSeam => Act::FixLoop,
                                Fix::AlignAll => Act::AlignAll,
                                Fix::None => Act::None,
                            });
                        }
                    });
                }
            })
            .response
            .on_hover_text(full.trim_end().to_string());
        });
    }

    /// 左栏 · 「动作一致性检查」卡片（钉底 / 跟随列表两种模式共用）
    fn anim_checks_card(
        &mut self,
        ui: &mut Ui,
        theme: &Theme,
        checks: &[anim::Check],
        acts: &mut Vec<Act>,
    ) {
        let mut en = true;
        w::component_card(ui, theme, "动作一致性检查", &mut en, |ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            for chk in checks {
                let col = if chk.ok {
                    theme.colors.ok
                } else {
                    theme.colors.warn
                };
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    ui.label(
                        RichText::new(if chk.ok { "√" } else { "!" })
                            .size(11.0)
                            .strong()
                            .color(col),
                    );
                    ui.label(
                        RichText::new(&chk.title)
                            .size(11.0)
                            .strong()
                            .color(theme.colors.text_1),
                    );
                    ui.label(
                        RichText::new(&chk.detail)
                            .size(11.0)
                            .color(theme.colors.text_3),
                    );
                    if chk.fix != Fix::None {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if w::chip(ui, theme, fix_label(chk.fix), false)
                                .on_hover_text(fix_tip(chk.fix))
                                .clicked()
                            {
                                acts.push(match chk.fix {
                                    Fix::Snap => Act::Snap,
                                    Fix::LoopSeam => Act::FixLoop,
                                    Fix::AlignAll => Act::AlignAll,
                                    Fix::None => Act::None,
                                });
                            }
                        });
                    }
                });
            }
        });
    }

    /// 左栏 · 动作库的行（不含滚动容器，两种模式共用）
    fn anim_clip_rows(&mut self, ui: &mut Ui, theme: &Theme, acts: &mut Vec<Act>) {
        let q = self.anim.search.to_lowercase();
        ui.spacing_mut().item_spacing.y = 2.0;
        let mut any = false;
        let mut ctx_hit: Option<(usize, Pos2)> = None;
        // 动作库显示顺序：工程动作（来自磁盘资产的真动画）排第一行，内置原型动作按原顺序跟在后面。
        // 只改显示顺序，`ci` 仍是 `anim.clips` 的真实下标（CLIP_* 常量、序列、持久化都不受影响）。
        let mut order: Vec<usize> = (0..self.anim.clips.len()).collect();
        if let Some(p) = self.anim_proj_clip {
            if p < order.len() {
                order.retain(|&i| i != p);
                order.insert(0, p);
            }
        }
        for ci in order {
            let c = &self.anim.clips[ci];
            if !q.is_empty() && !c.name.to_lowercase().contains(&q) {
                continue;
            }
            any = true;
            let selected = ci == self.anim.cur;
            let is_proj = self.anim_proj_clip == Some(ci);
            let name = c.name;
            let meta = format!(
                "{:.0} 帧 · {:.2} s · {} · {} 键",
                c.len_out(),
                c.len_out() / anim::FPS,
                if c.looped { "循环" } else { "单次" },
                c.total_keys()
            );
            let mut click_row = false;
            let mut click_add = false;
            ui.horizontal(|ui| {
                ui.add_space(6.0);
                ui.vertical(|ui| {
                    let width = (ui.available_width() - 6.0).max(120.0);
                    ui.scope(|ui| {
                        ui.set_width(width);
                        let (rect, resp) = w::row_frame(ui, theme, selected, false, 40.0);
                        {
                            let mut child = w::row_child(ui, rect, 16.0, 42.0);
                            child.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                ui.add_space(5.0);
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    ui.label(
                                        RichText::new(name)
                                            .size(13.0)
                                            .strong()
                                            .color(theme.colors.text_1),
                                    );
                                    if is_proj {
                                        ui.label(
                                            RichText::new("工程动画")
                                                .size(10.0)
                                                .color(theme.colors.accent),
                                        )
                                        .on_hover_text(
                                            "来自 assets/animations/studio_sequence.motion.json\n工程里的动画资产，改关键帧会写回这个文件",
                                        );
                                    }
                                });
                                ui.label(
                                    RichText::new(meta)
                                        .size(11.0)
                                        .color(theme.colors.text_3),
                                );
                            });
                        }
                        let btn_rect = Rect::from_center_size(
                            pos2(rect.right() - 24.0, rect.center().y),
                            vec2(24.0, 24.0),
                        );
                        let btn = ui.interact(
                            btn_rect,
                            ui.id().with(("anim_append", ci)),
                            Sense::click(),
                        );
                        ui.painter().text(
                            btn_rect.center(),
                            Align2::CENTER_CENTER,
                            "＋",
                            FontId::proportional(15.0),
                            if btn.hovered() {
                                theme.colors.accent
                            } else {
                                theme.colors.text_3
                            },
                        );
                        if btn
                            .on_hover_text("追加到剪辑序列末尾（连招 / 过场按顺序拼）")
                            .clicked()
                        {
                            click_add = true;
                        } else if resp.clicked() {
                            click_row = true;
                        }
                        if resp.secondary_clicked() {
                            let pos = resp
                                .interact_pointer_pos()
                                .unwrap_or_else(|| resp.rect.center());
                            ctx_hit = Some((ci, pos));
                        }
                    });
                });
            });
            if click_add {
                acts.push(Act::AppendSeq(ci));
            } else if click_row {
                acts.push(Act::SelectClip(ci));
            }
        }
        if !any {
            let clicked = w::empty_steps(
                ui,
                theme,
                "没有匹配的动作",
                &["清空搜索框，看全部动作", "点动作右边的「＋」追加到序列"],
                "清空搜索",
            );
            if clicked {
                self.anim.search.clear();
            }
        }
        if let Some((ci, pos)) = ctx_hit {
            let name = self.anim.clips[ci].name;
            use crate::cmd::{CtxItem, Exec};
            let items = vec![
                CtxItem::new("打开此动作", Exec::OpenClip(ci)),
                CtxItem::new("追加到剪辑序列末尾", Exec::AppendClip(ci)),
            ];
            self.ctx_menu
                .open_at(pos, format!("动作 · {}", name), items);
        }
        ui.add_space(4.0);
    }

    // ── 右：检视器（关键帧 / 剪辑 + 变速段）────────────────────

    fn anim_right_panel(&mut self, ctx: &Context, theme: &Theme, acts: &mut Vec<Act>) {
        let sw = ctx.screen_rect().width();
        egui::SidePanel::right("anim_inspector")
            .resizable(true)
            .default_width((sw * 0.225).clamp(280.0, 324.0))
            .width_range(280.0..=440.0)
            .frame(Frame::NONE)
            .show(ctx, |ui| {
                let full = ui.max_rect();
                w::paint_panel_bg(ui, theme);
                ui.painter().vline(
                    full.left() + 0.5,
                    full.y_range(),
                    Stroke::new(1.0_f32, theme.colors.line),
                );
                let cur = self.anim.cur;
                let len = self.anim.len();
                let t = self.anim.time;
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    ui.label(
                        RichText::new(self.anim.clips[cur].name)
                            .size(13.0)
                            .strong()
                            .color(theme.colors.text_1),
                    );
                    ui.label(
                        RichText::new(format!("F {:.0} / {:.0}", t.round(), len))
                            .size(11.0)
                            .monospace()
                            .color(theme.colors.text_3),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(6.0);
                        if w::chip(ui, theme, "›", false)
                            .on_hover_text(crate::cmd::tip(crate::cmd::Cmd::ViewCollapseRight))
                            .clicked()
                        {
                            self.anim_right_collapsed = true;
                        }
                    });
                });
                ui.add_space(4.0);

                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.add_space(12.0);
                            ui.vertical(|ui| {
                                ui.set_width((ui.available_width() - 12.0).max(120.0));

                                // ── 卡 0：工程动画 · trit-anim 内核（只在选中「工程 · 主角移动/弹跳」时出现）
                                let mut cam_pending: Option<(
                                    i64,
                                    f64,
                                    f64,
                                    Vec<crate::anim_project::CameraKey>,
                                )> = None;
                                let mut skel_pending: Option<(i64, f64, f64, String, f64)> = None;
                                if self.anim_proj_clip == Some(cur) {
                                    if let Some(proj) = &self.anim_proj {
                                        if let Some(tc) = proj.transform() {
                                            let seq_t = t as f64 / anim::FPS as f64;
                                            let local = (seq_t - tc.start_s).clamp(0.0, tc.duration_s);
                                            let smp = tc.sample(seq_t);
                                            let file = proj
                                                .path
                                                .file_name()
                                                .map(|s| s.to_string_lossy().into_owned())
                                                .unwrap_or_default();
                                            let kb = proj.bytes as f64 / 1024.0;
                                            let k_tracks = tc.track_count();
                                            let k_keys = tc.keyframe_count();
                                            let k_dur = tc.duration_ns() as f64 / 1e9;
                                            let k_ok = tc.validated();
                                            let clip_label = tc.name.clone();
                                            let cam = proj.camera().map(|c| {
                                                (
                                                    c.name.clone(),
                                                    c.keyframe_count(),
                                                    c.start_s,
                                                    c.start_s + c.duration_s,
                                                    c.sample(seq_t),
                                                )
                                            });
                                            let skel_n = proj.skeleton_clip_count();
                                            let skel_clip = proj
                                                .tracks
                                                .iter()
                                                .filter_map(|tr| tr.skeleton.first().map(|s| s.clip_name.clone()))
                                                .next()
                                                .unwrap_or_default();
                                            let mut en = true;
                                            w::component_card(ui, theme, "工程动画", &mut en, |ui| {
                                                ui.spacing_mut().item_spacing.y = 4.0;
                                                ui.horizontal(|ui| {
                                                    w::prop_label(ui, theme, "资产", 48.0);
                                                    ui.label(
                                                        RichText::new(format!("{file} · {kb:.1} KB"))
                                                            .size(11.0)
                                                            .monospace()
                                                            .color(theme.colors.text_2),
                                                    );
                                                });
                                                ui.horizontal(|ui| {
                                                    w::prop_label(ui, theme, "", 48.0);
                                                    ui.label(
                                                        RichText::new(format!(
                                                            "{} fps · {:.1} s",
                                                            proj.fps, proj.duration_s
                                                        ))
                                                        .size(11.0)
                                                        .monospace()
                                                        .color(theme.colors.text_3),
                                                    );
                                                });
                                                ui.horizontal(|ui| {
                                                    w::prop_label(ui, theme, "动画片段", 48.0);
                                                    ui.label(
                                                        RichText::new(format!(
                                                            "「{clip_label}」{k_tracks}轨{k_keys}键·{k_dur:.2}s·{}",
                                                            if k_ok { "正常" } else { "异常" }
                                                        ))
                                                        .size(11.0)
                                                        .monospace()
                                                        .color(if k_ok { theme.colors.ok } else { theme.colors.warn }),
                                                    )
                                                    .on_hover_text("校验通过：轨/键时间单调、值域合法、剪辑名合法");
                                                });
                                                ui.add_space(2.0);
                                                ui.horizontal(|ui| {
                                                    w::prop_label(ui, theme, "采样时刻", 48.0);
                                                    ui.label(
                                                        RichText::new(format!("序列 {seq_t:.2} s → 剪辑内 {local:.2} s"))
                                                            .size(12.0)
                                                            .color(theme.colors.text_1),
                                                    );
                                                });
                                                if let Some(s) = smp {
                                                    ui.horizontal(|ui| {
                                                        w::prop_label(ui, theme, "位置", 48.0);
                                                        ui.label(
                                                            RichText::new(format!(
                                                                "({}, {}, {}) mm",
                                                                s.pos_mm[0], s.pos_mm[1], s.pos_mm[2]
                                                            ))
                                                            .size(12.0)
                                                            .monospace()
                                                            .color(theme.colors.accent),
                                                        );
                                                    });
                                                    ui.horizontal(|ui| {
                                                        w::prop_label(ui, theme, "姿态", 48.0);
                                                        ui.label(
                                                            RichText::new(format!(
                                                                "偏航 {:.1}° · 缩放 ×{:.3}",
                                                                s.yaw_deg, s.scale
                                                            ))
                                                            .size(12.0)
                                                            .monospace()
                                                            .color(theme.colors.accent),
                                                        );
                                                    });
                                                }
                                                ui.add_space(2.0);
                                                if let Some((_, _, _, _, Some(cs))) = &cam {
                                                    ui.horizontal(|ui| {
                                                        w::prop_label(ui, theme, "镜头", 48.0);
                                                        ui.label(
                                                            RichText::new(format!(
                                                                "偏航 {:.1}° · 俯仰 {:.1}° · {:.2} m",
                                                                cs.yaw_deg,
                                                                cs.pitch_deg,
                                                                cs.distance_mm / 1000.0
                                                            ))
                                                            .size(11.0)
                                                            .monospace()
                                                            .color(theme.colors.accent),
                                                        );
                                                    });
                                                    ui.horizontal(|ui| {
                                                        w::prop_label(ui, theme, "", 48.0);
                                                        ui.label(
                                                            RichText::new(format!(
                                                                "目标 ({}, {}, {})",
                                                                cs.target_mm[0], cs.target_mm[1], cs.target_mm[2]
                                                            ))
                                                            .size(11.0)
                                                            .monospace()
                                                            .color(theme.colors.accent),
                                                        );
                                                    });
                                                }
                                                ui.add_space(2.0);
                                                let cam_keys = cam.as_ref().map(|c| c.1).unwrap_or(0);
                                                ui.label(w::dim(
                                                    theme,
                                                    format!("同资产：骨骼 {skel_n} 片段 {skel_clip} · 镜头 {cam_keys} 键"),
                                                ));
                                                ui.label(w::dim(
                                                    theme,
                                                    "实时采样读数 · 拖播放头变",
                                                ));
                                                // ── 镜头轨编辑：时间 / 目标 / 朝向 / 距离（写回资产并重建内核剪辑）
                                                ui.separator();
                                                if let Some(cam) = proj.camera().cloned() {
                                                    let mut c_start = cam.start_s;
                                                    let mut c_dur = cam.duration_s;
                                                    let mut c_keys = cam.keys.clone();
                                                    let mut c_dirty = false;
                                                    let mut c_del: Option<usize> = None;
                                                    ui.horizontal(|ui| {
                                                        w::prop_label(ui, theme, "镜头轨", 48.0);
                                                        ui.label(
                                                            RichText::new(format!(
                                                                "「{}」{} 键",
                                                                cam.name,
                                                                c_keys.len()
                                                            ))
                                                            .size(11.0)
                                                            .strong()
                                                            .color(theme.colors.text_1),
                                                        );
                                                    });
                                                    ui.horizontal(|ui| {
                                                        w::prop_label(ui, theme, "", 48.0);
                                                        ui.label(w::dim(theme, "起点"));
                                                        c_dirty |= ui
                                                            .add(
                                                                DragValue::new(&mut c_start)
                                                                    .speed(0.05)
                                                                    .range(0.0..=proj.duration_s)
                                                                    .suffix(" s"),
                                                            )
                                                            .changed();
                                                        ui.label(w::dim(theme, "时长"));
                                                        c_dirty |= ui
                                                            .add(
                                                                DragValue::new(&mut c_dur)
                                                                    .speed(0.05)
                                                                    .range(0.1..=proj.duration_s)
                                                                    .suffix(" s"),
                                                            )
                                                            .changed();
                                                    });
                                                    ui.horizontal(|ui| {
                                                        w::prop_label(ui, theme, "", 48.0);
                                                        if w::chip(
                                                            ui,
                                                            theme,
                                                            "＋ 在播放头加镜头键",
                                                            false,
                                                        )
                                                        .on_hover_text(format!(
                                                            "按当前序列 {seq_t:.2} s 的镜头采样插一个键"
                                                        ))
                                                        .clicked()
                                                        {
                                                            if let Some(cs) = cam.sample(seq_t) {
                                                                let lt = ((seq_t - c_start)
                                                                    .clamp(0.0, c_dur)
                                                                    * 100.0)
                                                                    .round()
                                                                    / 100.0;
                                                                c_keys.push(
                                                                    crate::anim_project::CameraKey {
                                                                        time_s: lt,
                                                                        target_mm: [
                                                                            cs.target_mm[0] as f64,
                                                                            cs.target_mm[1] as f64,
                                                                            cs.target_mm[2] as f64,
                                                                        ],
                                                                        yaw_deg: cs.yaw_deg,
                                                                        pitch_deg: cs.pitch_deg,
                                                                        distance_mm: cs.distance_mm,
                                                                    },
                                                                );
                                                                c_dirty = true;
                                                            }
                                                        }
                                                    });
                                                    ui.push_id(("cam_keys", cam.id), |ui| {
                                                        ui.spacing_mut().item_spacing.y = 3.0;
                                                        for (ki, k) in c_keys.iter_mut().enumerate() {
                                                            ui.horizontal(|ui| {
                                                                ui.add_space(2.0);
                                                                ui.label(
                                                                    RichText::new(format!("#{}", ki + 1))
                                                                        .size(10.5)
                                                                        .color(theme.colors.text_3),
                                                                );
                                                                c_dirty |= ui
                                                                    .add(
                                                                        DragValue::new(&mut k.time_s)
                                                                            .speed(0.05)
                                                                            .range(0.0..=c_dur)
                                                                            .prefix("t ")
                                                                            .suffix(" s"),
                                                                    )
                                                                    .changed();
                                                                ui.with_layout(
                                                                    Layout::right_to_left(Align::Center),
                                                                    |ui| {
                                                                        if ui
                                                                            .add(
                                                                                Button::new(
                                                                                    RichText::new("✕")
                                                                                        .size(10.0)
                                                                                        .color(theme.colors.text_3),
                                                                                )
                                                                                .frame(false),
                                                                            )
                                                                            .on_hover_text(
                                                                                "删除这个镜头键（至少保留 1 个）",
                                                                            )
                                                                            .clicked()
                                                                        {
                                                                            c_del = Some(ki);
                                                                        }
                                                                    },
                                                                );
                                                            });
                                                            ui.horizontal(|ui| {
                                                                ui.add_space(14.0);
                                                                ui.label(w::dim(theme, "目标"));
                                                                for (i, ax) in
                                                                    ["X", "Y", "Z"].iter().enumerate()
                                                                {
                                                                    let r = ui.add_sized(
                                                                        [48.0, 20.0],
                                                                        DragValue::new(&mut k.target_mm[i])
                                                                            .speed(20.0)
                                                                            .prefix(format!("{ax} "))
                                                                            .suffix(" mm"),
                                                                    );
                                                                    c_dirty |= r.changed();
                                                                }
                                                            });
                                                            ui.horizontal(|ui| {
                                                                ui.add_space(14.0);
                                                                ui.label(w::dim(theme, "朝向"));
                                                                let r1 = ui
                                                                    .add_sized(
                                                                        [48.0, 20.0],
                                                                        DragValue::new(&mut k.yaw_deg)
                                                                            .speed(0.5)
                                                                            .suffix("°"),
                                                                    )
                                                                    .on_hover_text("偏航 Y（度）");
                                                                let r2 = ui
                                                                    .add_sized(
                                                                        [48.0, 20.0],
                                                                        DragValue::new(&mut k.pitch_deg)
                                                                            .speed(0.5)
                                                                            .suffix("°"),
                                                                    )
                                                                    .on_hover_text("俯仰（度）");
                                                                let r3 = ui
                                                                    .add_sized(
                                                                        [64.0, 20.0],
                                                                        DragValue::new(&mut k.distance_mm)
                                                                            .speed(50.0)
                                                                            .suffix(" mm"),
                                                                    )
                                                                    .on_hover_text("镜头距离（mm）");
                                                                c_dirty |=
                                                                    r1.changed() || r2.changed() || r3.changed();
                                                            });
                                                            ui.add_space(2.0);
                                                        }
                                                    });
                                                    if let Some(i) = c_del {
                                                        if c_keys.len() > 1 && i < c_keys.len() {
                                                            c_keys.remove(i);
                                                            c_dirty = true;
                                                        }
                                                    }
                                                    if c_dirty {
                                                        cam_pending = Some((
                                                            cam.id, c_start, c_dur, c_keys,
                                                        ));
                                                    }
                                                }
                                                // ── 骨骼轨编辑：片段起止 / 动作名 / 源时长
                                                let skels: Vec<crate::anim_project::SkeletonClipData> =
                                                    proj
                                                        .tracks
                                                        .iter()
                                                        .flat_map(|tr| tr.skeleton.iter().cloned())
                                                        .collect();
                                                if !skels.is_empty() {
                                                    ui.separator();
                                                    ui.horizontal(|ui| {
                                                        w::prop_label(ui, theme, "骨骼轨", 48.0);
                                                        ui.label(
                                                            RichText::new(format!(
                                                                "{} 段片段",
                                                                skels.len()
                                                            ))
                                                            .size(11.0)
                                                            .strong()
                                                            .color(theme.colors.text_1),
                                                        );
                                                    });
                                                    for s in skels {
                                                        let mut st = s.start_s;
                                                        let mut du = s.duration_s;
                                                        let mut nm = s.clip_name.clone();
                                                        let mut src = s.source_duration_s;
                                                        let mut sk_dirty = false;
                                                        ui.push_id(("skel_edit", s.id), |ui| {
                                                            ui.horizontal(|ui| {
                                                                ui.add_space(2.0);
                                                                ui.label(
                                                                    RichText::new(format!(
                                                                        "#{} {}",
                                                                        s.id, s.name
                                                                    ))
                                                                    .size(10.5)
                                                                    .monospace()
                                                                    .color(theme.colors.text_3),
                                                                );
                                                            });
                                                            ui.horizontal(|ui| {
                                                                ui.add_space(2.0);
                                                                ui.label(w::dim(theme, "起点"));
                                                                sk_dirty |= ui
                                                                    .add(
                                                                        DragValue::new(&mut st)
                                                                            .speed(0.05)
                                                                            .range(0.0..=proj.duration_s)
                                                                            .suffix(" s"),
                                                                    )
                                                                    .changed();
                                                                ui.label(w::dim(theme, "时长"));
                                                                sk_dirty |= ui
                                                                    .add(
                                                                        DragValue::new(&mut du)
                                                                            .speed(0.05)
                                                                            .range(0.05..=proj.duration_s)
                                                                            .suffix(" s"),
                                                                    )
                                                                    .changed();
                                                            });
                                                            ui.horizontal(|ui| {
                                                                ui.add_space(2.0);
                                                                ui.label(w::dim(theme, "动作"));
                                                                let r = ui.add(
                                                                    TextEdit::singleline(&mut nm)
                                                                        .desired_width(88.0)
                                                                        .font(FontId::monospace(11.0)),
                                                                );
                                                                if r.lost_focus() && r.changed() {
                                                                    sk_dirty = true;
                                                                }
                                                                ui.label(w::dim(theme, "源"));
                                                                sk_dirty |= ui
                                                                    .add(
                                                                        DragValue::new(&mut src)
                                                                            .speed(0.05)
                                                                            .range(0.05..=60.0)
                                                                            .suffix(" s"),
                                                                    )
                                                                    .changed();
                                                            });
                                                            ui.add_space(2.0);
                                                        });
                                                        if sk_dirty {
                                                            skel_pending =
                                                                Some((s.id, st, du, nm, src));
                                                        }
                                                    }
                                                }
                                                ui.label(w::dim(
                                                    theme,
                                                    "以上可改 · 改完自动写回资产并校验",
                                                ));
                                            });                                            ui.add_space(6.0);
                                        }
                                    }
                                }
                                if let Some((cid, st, du, keys)) = cam_pending {
                                    let res = self
                                        .anim_proj
                                        .as_mut()
                                        .map(|p| p.update_camera_clip(cid, st, du, &keys));
                                    match res {
                                        Some(Ok(true)) => {
                                            let n = self
                                                .anim_proj
                                                .as_ref()
                                                .and_then(|p| p.camera().map(|c| c.keys.len()))
                                                .unwrap_or(0);
                                            self.toast(format!(
                                                "已写回镜头轨：{n} 个关键帧 · 动画校验通过"
                                            ));
                                        }
                                        Some(Ok(false)) => {}
                                        Some(Err(e)) => {
                                            self.toast(format!("写回镜头轨失败：{e}"));
                                        }
                                        None => {}
                                    }
                                }
                                if let Some((sid, st, du, nm, src)) = skel_pending {
                                    let res = self.anim_proj.as_mut().map(|p| {
                                        p.update_skeleton_clip(sid, st, du, &nm, src)
                                    });
                                    match res {
                                        Some(Ok(true)) => {
                                            self.toast(format!(
                                                "已写回骨骼片段 #{sid}：{:.2}–{:.2}s · 动作「{}」",
                                                st,
                                                st + du,
                                                nm
                                            ));
                                        }
                                        Some(Ok(false)) => {}
                                        Some(Err(e)) => {
                                            self.toast(format!("写回骨骼片段失败：{e}"));
                                        }
                                        None => {}
                                    }
                                }

                                // ── 卡 1：关键帧
                                let mut en = true;
                                w::component_card(ui, theme, "关键帧", &mut en, |ui| {
                                    let sel_n = self.anim.clips[cur].selected_count();
                                    let sel = self.anim.clips[cur].selected_key();
                                    if sel_n == 0 {
                                        if let Some(ch) = self.anim.active_channel {
                                            let c = &self.anim.clips[cur].channels[ch];
                                            let cur_val = self.anim.clips[cur].sample(ch, t);
                                            let kc = kind_color(theme, c.kind);
                                            ui.horizontal(|ui| {
                                                ui.label(RichText::new("◆").size(11.0).color(kc));
                                                ui.label(
                                                    RichText::new(c.name)
                                                        .size(12.0)
                                                        .color(theme.colors.text_1),
                                                );
                                                ui.label(
                                                    RichText::new(c.kind.label())
                                                        .size(11.0)
                                                        .color(kc),
                                                );
                                            });
                                            ui.horizontal(|ui| {
                                                w::prop_label(ui, theme, "当前值", 58.0);
                                                ui.label(
                                                    RichText::new(format!(
                                                        "{:.2} {}",
                                                        cur_val, c.unit
                                                    ))
                                                    .size(12.0)
                                                    .color(theme.colors.text_1),
                                                );
                                            });
                                            ui.add_space(4.0);
                                            if w::accent_button(
                                                ui,
                                                theme,
                                                &format!("＋ 在 F{:.0} 打关键帧（K）", t.round()),
                                            )
                                            .clicked()
                                            {
                                                acts.push(Act::AddKey);
                                            }
                                            ui.add_space(4.0);
                                            ui.label(w::dim(
                                                theme,
                                                "点时间轴上的菱形选中关键帧；Shift/Ctrl 多选；拖动移动",
                                            ));
                                        } else {
                                            let clicked = w::empty_steps(
                                                ui,
                                                theme,
                                                "还没选通道",
                                                &[
                                                    "在左侧点一个动作打开",
                                                    "点时间轴左边的通道名",
                                                    "拖播放头到目标帧，按 K 打帧",
                                                ],
                                                "选「位移 X」通道",
                                            );
                                            if clicked {
                                                acts.push(Act::SelectChannel(0));
                                            }
                                        }
                                    } else if let Some((ch, ki)) = sel {
                                        let c = &self.anim.clips[cur].channels[ch];
                                        let k = &c.keys[ki];
                                        let kc = kind_color(theme, c.kind);
                                        let unit = c.unit;
                                        let kname = c.name;
                                        let kd = c.kind.label();
                                        let k_interp = k.interp;
                                        let mut f_out = self.anim.clips[cur].key_out_frame(ch, ki);
                                        let mut v = k.value;
                                        ui.horizontal(|ui| {
                                            ui.label(RichText::new("◆").size(11.0).color(kc));
                                            ui.label(
                                                RichText::new(kname)
                                                    .size(12.0)
                                                    .color(theme.colors.text_1),
                                            );
                                            ui.label(RichText::new(kd).size(11.0).color(kc));
                                        });
                                        ui.horizontal(|ui| {
                                            w::prop_label(ui, theme, "帧（输出）", 70.0);
                                            if w::drag_value(ui, &mut f_out, 0.2, 72.0).changed() {
                                                let warps = self.anim.clips[cur].warps.clone();
                                                let base_len = self.anim.clips[cur].base_len;
                                                let src = anim::inv_map(f_out, &warps, base_len);
                                                acts.push(Act::KeyEdit {
                                                    ch,
                                                    ki,
                                                    frame: Some(src),
                                                    value: None,
                                                    interp: None,
                                                    delete: false,
                                                });
                                            }
                                        });
                                        ui.horizontal(|ui| {
                                            w::prop_label(ui, theme, "值", 70.0);
                                            if w::drag_value(ui, &mut v, 0.5, 72.0).changed() {
                                                acts.push(Act::KeyEdit {
                                                    ch,
                                                    ki,
                                                    frame: None,
                                                    value: Some(v),
                                                    interp: None,
                                                    delete: false,
                                                });
                                            }
                                            ui.label(w::dim(theme, unit));
                                        });
                                        ui.horizontal(|ui| {
                                            w::prop_label(ui, theme, "缓动", 70.0);
                                            let mut ci_sel = k_interp;
                                            egui::ComboBox::from_id_salt("anim_interp")
                                                .selected_text(k_interp.label())
                                                .width(112.0)
                                                .show_ui(ui, |ui| {
                                                    for it in Interp::ALL {
                                                        if ui
                                                            .selectable_value(
                                                                &mut ci_sel,
                                                                it,
                                                                it.label(),
                                                            )
                                                            .clicked()
                                                        {
                                                            acts.push(Act::KeyEdit {
                                                                ch,
                                                                ki,
                                                                frame: None,
                                                                value: None,
                                                                interp: Some(it),
                                                                delete: false,
                                                            });
                                                        }
                                                    }
                                                });
                                        });
                                        if k_interp == Interp::Smooth {
                                            let custom = self.anim.clips[cur].channels[ch].keys[ki]
                                                .has_custom_handles();
                                            ui.horizontal(|ui| {
                                                w::prop_label(ui, theme, "手柄", 70.0);
                                                if custom {
                                                    if w::chip(ui, theme, "重置手柄", false)
                                                        .on_hover_text(
                                                            "把出手柄 / 入手柄恢复成默认 (1/3, 0) = 经典 smoothstep",
                                                        )
                                                        .clicked()
                                                    {
                                                        acts.push(Act::ResetHandles { ch, ki });
                                                    }
                                                    ui.label(w::dim(theme, "已自定义"));
                                                } else {
                                                    ui.label(w::dim(
                                                        theme,
                                                        format!("默认 {} · 曲线带里拖圆点改", k_interp.label()),
                                                    ));
                                                }
                                            });
                                        }
                                        ui.add_space(4.0);
                                        ui.horizontal(|ui| {
                                            let del_btn = egui::Button::new(
                                                RichText::new("删除此关键帧")
                                                    .size(11.0)
                                                    .color(theme.colors.err),
                                            )
                                            .fill(Colors::alpha(theme.colors.err, 22))
                                            .stroke(Stroke::new(
                                                1.0_f32,
                                                Colors::alpha(theme.colors.err, 110),
                                            ));
                                            if ui.add(del_btn).clicked() {
                                                acts.push(Act::KeyEdit {
                                                    ch,
                                                    ki,
                                                    frame: None,
                                                    value: None,
                                                    interp: None,
                                                    delete: true,
                                                });
                                            }
                                            ui.label(w::dim(theme, "Del 删除"));
                                        });
                                    } else {
                                        ui.label(
                                            RichText::new(format!("已选中 {} 个关键帧", sel_n))
                                                .size(12.0)
                                                .color(theme.colors.text_1),
                                        );
                                        ui.label(w::dim(
                                            theme,
                                            "拖动一起移动（吸附整帧）；Del 删除；Shift/Ctrl 点击增减",
                                        ));
                                        ui.add_space(4.0);
                                        if w::chip(ui, theme, "删除选中的关键帧", false).clicked()
                                        {
                                            acts.push(Act::DelSel);
                                        }
                                    }
                                });

                                // ── 卡 2：剪辑 + 变速段
                                let mut en2 = true;
                                w::component_card(ui, theme, "剪辑 · 入点 / 出点", &mut en2, |ui| {
                                    let c = &self.anim.clips[cur];
                                    let c_len = c.len_out();
                                    let c_looped = c.looped;
                                    let warps = c.warps.clone();
                                    let (in_f, out_f) = (self.anim.in_f, self.anim.out_f);
                                    ui.horizontal(|ui| {
                                        w::prop_label(ui, theme, "区间", 42.0);
                                        ui.label(
                                            RichText::new(format!(
                                                "F{:.0}–F{:.0}（{:.0} 帧）",
                                                in_f,
                                                out_f,
                                                (out_f - in_f).max(0.0)
                                            ))
                                            .size(12.0)
                                            .color(theme.colors.text_1),
                                        );
                                        ui.label(w::dim(
                                            theme,
                                            format!(
                                                "/ 全片 {:.0} 帧 · {}",
                                                c_len,
                                                if c_looped { "循环" } else { "单次" }
                                            ),
                                        ));
                                    });
                                    ui.add_space(4.0);
                                    ui.horizontal_wrapped(|ui| {
                                        ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                                        if w::chip(ui, theme, "[ 入点=当前帧", false)
                                            .on_hover_text("把入点放到播放头当前帧（也可以在刻度尺上拖把手）")
                                            .clicked()
                                        {
                                            acts.push(Act::SetIn);
                                        }
                                        if w::chip(ui, theme, "] 出点=当前帧", false)
                                            .on_hover_text("把出点放到播放头当前帧")
                                            .clicked()
                                        {
                                            acts.push(Act::SetOut);
                                        }
                                        if w::chip(ui, theme, "清除区间", false).clicked() {
                                            acts.push(Act::ClearRange);
                                        }
                                    });
                                    ui.add_space(4.0);
                                    if w::accent_button(
                                        ui,
                                        theme,
                                        "✂ 裁剪到区间（剪口补帧保姿势）",
                                    )
                                    .on_hover_text(
                                        "只保留 [入点, 出点]；自动在这一段首尾补关键帧，剪口那两帧姿势不变",
                                    )
                                    .clicked()
                                    {
                                        acts.push(Act::Trim);
                                    }
                                    ui.add_space(6.0);
                                    ui.label(w::dim(theme, "节奏 · 无损变速段"));
                                    if warps.is_empty() {
                                        ui.label(w::dim(
                                            theme,
                                            "无。点上方 0.5× / 2× 对 [入点, 出点] 变速：只动时间，不改关键帧姿势值。",
                                        ));
                                    } else {
                                        for (wi, wp) in warps.iter().enumerate() {
                                            ui.horizontal(|ui| {
                                                let col = if wp.factor > 1.0 {
                                                    Color32::from_rgb(0xF5, 0xA6, 0x6B)
                                                } else {
                                                    theme.colors.accent
                                                };
                                                ui.label(
                                                    RichText::new(format!(
                                                        "{}×",
                                                        fmt_factor(wp.factor)
                                                    ))
                                                    .size(12.0)
                                                    .strong()
                                                    .color(col),
                                                );
                                                ui.label(
                                                    RichText::new(format!(
                                                        "作用于源帧 F{:.0}–F{:.0}",
                                                        wp.from, wp.to
                                                    ))
                                                    .size(11.0)
                                                    .color(theme.colors.text_2),
                                                );
                                                ui.with_layout(
                                                    Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        if w::chip(ui, theme, "撤掉", false)
                                                            .clicked()
                                                        {
                                                            acts.push(Act::RemoveWarp(wi));
                                                        }
                                                    },
                                                );
                                            });
                                        }
                                    }
                                });

                                // ── 卡 3：骨骼 · 改骨（第十一轮）
                                ui.add_space(6.0);
                                self.anim_bone_edit_card(ui, theme, acts);
                                ui.add_space(6.0);
                                // ── 卡 4：挂点特效（第十一轮）
                                self.anim_fx_card(ui, theme, acts);

                                ui.add_space(6.0);
                            });
                        });
                    });
            });
    }

    /// 第十一轮 · 右栏卡 3「骨骼 · 改骨」：
    /// - 内置模板只读：给「复制为自定义骨架」+「导入 glTF…」两个入口；
    /// - 自定义骨架可写：选骨 → 改名字 / 偏移 XYZ / 长度 / 粗细 / 关节球 / 形状及参数 / 配色 / 球色 / 发光面罩 → 加子骨 / 删骨。
    fn anim_bone_edit_card(&mut self, ui: &mut Ui, theme: &Theme, acts: &mut Vec<Act>) {
        use crate::skeleton::{Shape as Sh, Tint};
        if !self.anim.is_custom() {
            let mut en = true;
            w::component_card(ui, theme, "骨骼 · 改骨", &mut en, |ui| {
                let (name, nb, nc) = {
                    let sk = self.anim.skeleton();
                    (sk.name, sk.bones.len(), sk.defs.len())
                };
                ui.label(w::dim(theme, format!("内置模板「{}」只读 · {} 骨 · {} 通道。", name, nb, nc)));
                ui.label(w::dim(
                    theme,
                    "复制一份成自定义骨架，每根骨的位置 / 长度 / 粗细 / 形状 / 颜色 / 名字都能改，还能加子骨、删骨（内置三套模板永远不动）。",
                ));
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if w::accent_button(ui, theme, "复制为自定义骨架")
                        .on_hover_text("clone 当前模板的骨骼 / 通道 / 特效表 + 动作库到「自己改」骨架；之后切回内置模板也还在")
                        .clicked()
                    {
                        acts.push(Act::MakeCustom);
                    }
                    if w::chip(ui, theme, "导入 glTF…", false)
                        .on_hover_text("读 .gltf / .glb 的节点层级当骨架（每个节点一根骨 + 自己的 rx/ry/rz 摆角通道）")
                        .clicked()
                    {
                        acts.push(Act::ImportGltf);
                    }
                });
            });
            return;
        }
        let nb = self.anim.skeleton().bones.len();
        if nb == 0 {
            return;
        }
        let b = self.bone_edit.min(nb - 1);
        let mut new_sel: Option<usize> = None;
        let mut en = true;
        w::component_card(ui, theme, "骨骼 · 改骨", &mut en, |ui| {
            let Some(c) = self.anim.custom.as_mut() else { return };
            let sk = &mut c.skel;
            // 选中骨（下拉里按层级缩进）
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "选中骨", 44.0);
                egui::ComboBox::from_id_salt("bone_edit_sel")
                    .selected_text(
                        RichText::new(format!("#{} {}", b, sk.bones[b].name)).size(11.5),
                    )
                    .width(176.0)
                    .show_ui(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .max_height(240.0)
                            .show(ui, |ui| {
                                for i in 0..sk.bones.len() {
                                    let d = sk.depth(i);
                                    let label = format!(
                                        "{}#{} {}",
                                        "· ".repeat(d.min(5)),
                                        i,
                                        sk.bones[i].name
                                    );
                                    if ui.selectable_label(i == b, label).clicked() {
                                        new_sel = Some(i);
                                    }
                                }
                            });
                    });
            });
            let parent_s: &'static str = sk.bones[b]
                .parent
                .map(|p| sk.bones[p].name)
                .unwrap_or("（根）");
            let mode_s = match sk.bones[b].mode {
                skeleton::Mode::Root { .. } => "根 · xyz 平移 + 俯仰/偏航/翻滚",
                skeleton::Mode::Torso { .. } => "躯干 · 累加俯仰 / 偏航",
                skeleton::Mode::LimbAbs { .. } => "绝对肢 · 俯仰 + 外展",
                skeleton::Mode::LimbRel { .. } => "相对肢 · 相对父骨摆角",
                skeleton::Mode::Plain { .. } => "自由铰链 · rx / ry / rz",
                skeleton::Mode::Attach => "固定挂点（不自己转）",
                skeleton::Mode::Pivot { .. } => "随父朝向",
            };
            let ndefs = sk.channels_of_bone(b).len();
            ui.label(w::dim(
                theme,
                format!("父骨：{} · {} · {} 通道", parent_s, mode_s, ndefs),
            ));

            // 名字
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "名字", 44.0);
                let mut nm = sk.bones[b].name.to_string();
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut nm)
                        .font(FontId::proportional(12.0))
                        .desired_width(176.0)
                        .margin(egui::Margin::symmetric(6, 4)),
                );
                if resp.changed() {
                    let t = nm.trim();
                    if !t.is_empty() {
                        sk.bones[b].name = anim::intern(t.to_string());
                    }
                }
            });
            // 偏移 XYZ
            let mut o = [
                sk.bones[b].offset.x,
                sk.bones[b].offset.y,
                sk.bones[b].offset.z,
            ];
            w::vec3_row(ui, theme, "偏移", &mut o);
            sk.bones[b].offset.x = o[0];
            sk.bones[b].offset.y = o[1];
            sk.bones[b].offset.z = o[2];
            // 长度 / 粗细 / 关节球
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "长度", 44.0);
                w::drag_value(ui, &mut sk.bones[b].len, 0.5, 58.0);
                ui.label(w::dim(theme, "粗"));
                w::drag_value(ui, &mut sk.bones[b].capsule_w, 0.2, 50.0);
                ui.label(w::dim(theme, "球"));
                w::drag_value(ui, &mut sk.bones[b].ball, 0.1, 48.0);
            });
            if sk.bones[b].len < 0.0 {
                sk.bones[b].len = 0.0;
            }
            sk.bones[b].capsule_w = sk.bones[b].capsule_w.clamp(0.0, 48.0);
            sk.bones[b].ball = sk.bones[b].ball.clamp(0.0, 32.0);

            // 形状
            let shape_label = |s: Sh| -> &'static str {
                match s {
                    Sh::None => "无（只画胶囊）",
                    Sh::Blade { .. } => "刀片",
                    Sh::Box { .. } => "盒子",
                    Sh::Wheel { .. } => "轮盘",
                }
            };
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "形状", 44.0);
                let cur = sk.bones[b].shape;
                egui::ComboBox::from_id_salt("bone_edit_shape")
                    .selected_text(shape_label(cur))
                    .width(128.0)
                    .show_ui(ui, |ui| {
                        for sh in [
                            Sh::None,
                            Sh::Blade { half_w: 5.0 },
                            Sh::Box {
                                w: 24.0,
                                h: 8.0,
                                d: 24.0,
                                z0: -12.0,
                            },
                            Sh::Wheel { r: 12.0, w: 6.0 },
                        ] {
                            if ui
                                .selectable_label(shape_label(cur) == shape_label(sh), shape_label(sh))
                                .clicked()
                            {
                                sk.bones[b].shape = sh;
                            }
                        }
                    });
            });
            match sk.bones[b].shape {
                Sh::None => {}
                Sh::Blade { mut half_w } => {
                    ui.horizontal(|ui| {
                        w::prop_label(ui, theme, "刃半宽", 44.0);
                        if w::drag_value(ui, &mut half_w, 0.2, 64.0).changed() {
                            sk.bones[b].shape = Sh::Blade {
                                half_w: half_w.clamp(0.5, 32.0),
                            };
                        }
                    });
                }
                Sh::Box {
                    w: mut bw,
                    h: mut bh,
                    d: mut bd,
                    mut z0,
                } => {
                    ui.horizontal(|ui| {
                        w::prop_label(ui, theme, "盒 宽/高", 44.0);
                        w::drag_value(ui, &mut bw, 0.5, 52.0);
                        w::drag_value(ui, &mut bh, 0.5, 52.0);
                        ui.label(w::dim(theme, "深 / 前移"));
                        w::drag_value(ui, &mut bd, 0.5, 46.0);
                        w::drag_value(ui, &mut z0, 0.5, 42.0);
                    });
                    let cur = sk.bones[b].shape;
                    if let Sh::Box { w: ow, h: oh, d: od, z0: oz } = cur {
                        if (ow - bw).abs() > 1e-4 || (oh - bh).abs() > 1e-4 || (od - bd).abs() > 1e-4 || (oz - z0).abs() > 1e-4 {
                            sk.bones[b].shape = Sh::Box {
                                w: bw.clamp(1.0, 300.0),
                                h: bh.clamp(1.0, 300.0),
                                d: bd.clamp(0.0, 400.0),
                                z0: z0.clamp(-400.0, 400.0),
                            };
                        }
                    }
                }
                Sh::Wheel { mut r, w: mut ww } => {
                    ui.horizontal(|ui| {
                        w::prop_label(ui, theme, "轮 半径/厚", 44.0);
                        w::drag_value(ui, &mut r, 0.3, 56.0);
                        w::drag_value(ui, &mut ww, 0.2, 56.0);
                    });
                    if let Sh::Wheel { r: or, w: ow } = sk.bones[b].shape {
                        if (or - r).abs() > 1e-4 || (ow - ww).abs() > 1e-4 {
                            sk.bones[b].shape = Sh::Wheel {
                                r: r.clamp(1.0, 120.0),
                                w: ww.clamp(1.0, 80.0),
                            };
                        }
                    }
                }
            }

            // 配色 / 关节球色
            ui.horizontal(|ui| {
                w::prop_label(ui, theme, "配色", 44.0);
                let cur = sk.bones[b].tint;
                egui::ComboBox::from_id_salt("bone_edit_tint")
                    .selected_text(RichText::new(cur.label()).size(11.0))
                    .width(108.0)
                    .show_ui(ui, |ui| {
                        for t in Tint::ALL {
                            if ui.selectable_label(cur == t, t.label()).clicked() {
                                sk.bones[b].tint = t;
                            }
                        }
                    });
                ui.label(w::dim(theme, "球"));
                let cur2 = sk.bones[b].ball_tint;
                egui::ComboBox::from_id_salt("bone_edit_ball_tint")
                    .selected_text(RichText::new(cur2.label()).size(11.0))
                    .width(96.0)
                    .show_ui(ui, |ui| {
                        for t in Tint::ALL {
                            if ui.selectable_label(cur2 == t, t.label()).clicked() {
                                sk.bones[b].ball_tint = t;
                            }
                        }
                    });
            });
            let mut visor = sk.bones[b].visor;
            if ui
                .checkbox(&mut visor, RichText::new("发光面罩横缝（头部用）").size(11.0))
                .changed()
            {
                sk.bones[b].visor = visor;
            }

            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if w::chip(ui, theme, "＋ 加子骨", false)
                    .on_hover_text(format!(
                        "在「{}」末端挂一根新骨（默认下垂 16cm、粗 7cm、带一个「新骨 · 摆角」通道；每个动作同步多一列）",
                        sk.bones[b].name
                    ))
                    .clicked()
                {
                    acts.push(Act::AddBone(b));
                }
                let is_root = sk.bones[b].parent.is_none();
                let del_btn = egui::Button::new(
                    RichText::new("删掉这根骨")
                        .size(11.5)
                        .color(if is_root { theme.colors.text_3 } else { theme.colors.err }),
                )
                .fill(Colors::alpha(theme.colors.err, if is_root { 10 } else { 22 }))
                .stroke(Stroke::new(
                    1.0_f32,
                    Colors::alpha(theme.colors.err, if is_root { 50 } else { 110 }),
                ));
                if ui
                    .add_enabled(!is_root, del_btn)
                    .on_hover_text(if is_root {
                        "根骨是整棵树的锚点（位置 + 朝向），不能删"
                    } else {
                        "删掉它：子骨改挂到它的父骨上；只有它引用的通道和挂在它身上的特效一并删掉（Ctrl+Z 可撤销）"
                    })
                    .clicked()
                {
                    acts.push(Act::DelBone(b));
                }
            });
            ui.label(w::dim(
                theme,
                "改数值即时生效；加骨 / 删骨的快照进 Ctrl+Z 撤销栈。名字边打边提交。",
            ));
            ui.label(w::dim(
                theme,
                "也可以直接在舞台里拖关节上的三轴箭头（红 X / 绿 Y / 蓝 Z，按父骨朝向）挪这根骨——根骨不画箭头。",
            ));
        });
        if let Some(i) = new_sel {
            self.bone_edit = i;
        }
    }

    /// 第十一轮 · 右栏卡 4「挂点特效」：一条 = 挂点骨（末端 / 关节）+ 触发通道 + 种类 + 缩放 / 阈值 / 颜色。
    /// 内置模板只读展示默认表；自定义骨架可加（最多 8 条）/ 删 / 改。
    fn anim_fx_card(&mut self, ui: &mut Ui, theme: &Theme, acts: &mut Vec<Act>) {
        use crate::skeleton::{FxDef, FxKind};
        let _ = acts;
        if !self.anim.is_custom() {
            let mut en = true;
            w::component_card(ui, theme, "挂点特效", &mut en, |ui| {
                let sk = self.anim.skeleton();
                if sk.fx.is_empty() {
                    ui.label(w::dim(theme, "这套骨架没有挂点特效。"));
                } else {
                    fx_read_rows(ui, theme, sk, &sk.fx);
                }
                ui.add_space(4.0);
                ui.label(w::dim(
                    theme,
                    "内置模板的特效表只读；复制为自定义骨架后可加 / 删 / 改：换骨、换触发通道、换种类（刀光带 / 炮口火光 / 能量辉光 / 火花 / 冲击环）、改缩放 / 阈值 / 颜色。",
                ));
            });
            return;
        }
        let sel_bone = self.bone_edit;
        let sel_ch = self.anim.active_channel;
        let mut en = true;
        w::component_card(ui, theme, "挂点特效", &mut en, |ui| {
            let Some(c) = self.anim.custom.as_mut() else { return };
            let sk = &mut c.skel;
            let nb = sk.bones.len();
            let nch = sk.defs.len();
            if nb == 0 || nch == 0 {
                ui.label(w::dim(theme, "骨架没有骨 / 通道，加不了特效。"));
                return;
            }
            let bone_names: Vec<&'static str> = sk.bones.iter().map(|b| b.name).collect();
            let depths: Vec<usize> = (0..nb).map(|b| sk.depth(b)).collect();
            let def_names: Vec<&'static str> = sk.defs.iter().map(|d| d.0).collect();
            if sk.fx.is_empty() {
                ui.label(w::dim(
                    theme,
                    "还没有挂点特效——点下面的「＋ 加一条」：会挂到改骨卡选中的骨 + 当前选中的通道。",
                ));
            }
            let mut del: Option<usize> = None;
            for i in 0..sk.fx.len() {
                let def = &mut sk.fx[i];
                ui.push_id(("fx_row", i), |ui| {
                    // 行 1：序号 + 种类 + 删
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("#{}", i)).size(10.5).color(theme.colors.text_3));
                        let mut kind = def.kind;
                        egui::ComboBox::from_id_salt(("fx_kind", i))
                            .selected_text(RichText::new(kind.label()).size(11.5))
                            .width(92.0)
                            .show_ui(ui, |ui| {
                                for k in FxKind::ALL {
                                    ui.selectable_value(&mut kind, k, k.label());
                                }
                            });
                        if kind != def.kind {
                            def.kind = kind;
                            def.color = kind.color();
                            def.scale = kind.scale();
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if w::chip(ui, theme, "删", false)
                                .on_hover_text("删掉这条挂点特效")
                                .clicked()
                            {
                                del = Some(i);
                            }
                        });
                    });
                    ui.label(w::dim(theme, def.kind.desc()));
                    // 行 2：挂点骨 + 末端 / 关节
                    ui.horizontal(|ui| {
                        w::prop_label(ui, theme, "挂点", 40.0);
                        let cb = def.bone.min(nb - 1);
                        egui::ComboBox::from_id_salt(("fx_bone", i))
                            .selected_text(RichText::new(format!("#{} {}", cb, bone_names[cb])).size(11.0))
                            .width(112.0)
                            .show_ui(ui, |ui| {
                                egui::ScrollArea::vertical().max_height(200.0).show(ui, |ui| {
                                    for b in 0..nb {
                                        let label = format!(
                                            "{}#{} {}",
                                            "· ".repeat(depths[b].min(4)),
                                            b,
                                            bone_names[b]
                                        );
                                        if ui.selectable_label(def.bone == b, label).clicked() {
                                            def.bone = b;
                                        }
                                    }
                                });
                            });
                        if w::chip(ui, theme, if def.at_tip { "末端" } else { "关节" }, def.at_tip)
                            .on_hover_text("特效点在骨末端（剑尖 / 炮口）还是骨关节（胸口 / 掌心 / 车体中心）；点一下切换")
                            .clicked()
                        {
                            def.at_tip = !def.at_tip;
                        }
                    });
                    // 行 3：触发通道 + 阈值
                    ui.horizontal(|ui| {
                        w::prop_label(ui, theme, "触发", 40.0);
                        let cc = def.ch.min(nch - 1);
                        egui::ComboBox::from_id_salt(("fx_ch", i))
                            .selected_text(format!("ch{} {}", cc, def_names[cc]))
                            .width(128.0)
                            .show_ui(ui, |ui| {
                                egui::ScrollArea::vertical().max_height(200.0).show(ui, |ui| {
                                    for ch in 0..nch {
                                        if ui
                                            .selectable_label(def.ch == ch, format!("ch{} {}", ch, def_names[ch]))
                                            .clicked()
                                        {
                                            def.ch = ch;
                                        }
                                    }
                                });
                            });
                        ui.label(w::dim(theme, "阈值"));
                        w::drag_value(ui, &mut def.threshold, 0.01, 42.0);
                        def.threshold = def.threshold.clamp(0.0, 1.0);
                    });
                    // 行 4：缩放 + 颜色
                    ui.horizontal(|ui| {
                        w::prop_label(ui, theme, "大小", 40.0);
                        w::drag_value(ui, &mut def.scale, 0.05, 44.0);
                        def.scale = def.scale.clamp(0.1, 4.0);
                        ui.add_space(2.0);
                        ui.color_edit_button_srgb(&mut def.color)
                            .on_hover_text("特效颜色（点开选色）");
                        if w::chip(ui, theme, "默认色", false).clicked() {
                            def.color = def.kind.color();
                        }
                    });
                    ui.add_space(4.0);
                    ui.separator();
                });
            }
            if let Some(i) = del {
                if i < sk.fx.len() {
                    sk.fx.remove(i);
                }
            }
            // 加一条
            ui.add_space(2.0);
            let sb = sel_bone.min(nb - 1);
            let sc = sel_ch
                .filter(|&c| c < nch)
                .or_else(|| sk.channels_of_bone(sb).first().copied())
                .unwrap_or(0)
                .min(nch - 1);
            ui.label(w::dim(
                theme,
                format!(
                    "＋ 加一条（挂「{}」{} · 触发 ch{} {}）",
                    bone_names[sb],
                    if sk.fx.len() >= 8 { "· 已满 8 条" } else { "" },
                    sc,
                    def_names[sc]
                ),
            ));
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                ui.add_enabled_ui(sk.fx.len() < 8, |ui| {
                    for k in FxKind::ALL {
                        if w::chip(ui, theme, k.label(), false)
                            .on_hover_text(format!("{}
挂到「{}」末端 · 触发通道 ch{} {}", k.desc(), bone_names[sb], sc, def_names[sc]))
                            .clicked()
                        {
                            let mut d = FxDef::new(k, sb, sc);
                            // 刀光带要看骨段方向扫，挂点默认用末端；其余也默认末端，用户可点「关节」
                            if k == FxKind::Glow && sk.bones[sb].len < 0.5 {
                                d.at_tip = false;
                            }
                            sk.fx.push(d);
                        }
                    }
                });
            });
        });
    }

    // ── 底：时间轴（工具栏 + 剪辑序列 + 刻度尺 + 分排轨道 + 节奏带）────

    fn anim_timeline_panel(&mut self, ctx: &Context, theme: &Theme, acts: &mut Vec<Act>) {
        // 窗口矮时别让 420 的时间轴把舞台挤没：默认高度按窗口高度取，最大高度也跟着收紧
        let sh = ctx.screen_rect().height();
        let want_h = (sh * 0.47).clamp(260.0, 420.0);
        let max_h = ((sh - 60.0) * 0.56).clamp(250.0, 600.0);
        egui::TopBottomPanel::bottom("anim_timeline")
            .resizable(true)
            .default_height(want_h)
            .height_range(240.0..=max_h)
            .frame(Frame::NONE)
            .show(ctx, |ui| {
                let full = ui.max_rect();
                w::paint_panel_bg(ui, theme);
                w::hairline(
                    ui.painter(),
                    full.left_top(),
                    full.right_top(),
                    theme.colors.line,
                );
                ui.add_space(6.0);

                // ── 工具栏
                ui.horizontal(|ui| {
                    ui.add_space(10.0);
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let playing = self.anim.playing;
                    let pb = if playing {
                        w::accent_button(ui, theme, "⏸ 暂停")
                    } else {
                        w::accent_button(ui, theme, "▶ 播放")
                    };
                    if pb
                        .on_hover_text(crate::cmd::tip(crate::cmd::Cmd::AnimPlayPause))
                        .clicked()
                    {
                        acts.push(Act::PlayPause);
                    }
                    if w::chip(ui, theme, "↺", false)
                        .on_hover_text(format!(
                            "{}\n回到第 0 帧并重新播放",
                            crate::cmd::tip(crate::cmd::Cmd::AnimRewind)
                        ))
                        .clicked()
                    {
                        acts.push(Act::Rewind);
                    }
                    ui.label(
                        RichText::new(format!(
                            "F {:>3.0} / {:.0}",
                            self.anim.time.round(),
                            self.anim.len()
                        ))
                        .monospace()
                        .size(12.0)
                        .color(theme.colors.text_1),
                    );
                    ui.label(w::dim(
                        theme,
                        format!(
                            "{:.2} s · {:.0} fps",
                            self.anim.time / anim::FPS,
                            anim::FPS
                        ),
                    ));
                    ui.separator();
                    // 时间轴缩放：− / 当前倍率（点击=适应） / ＋ / 适应
                    if w::chip(ui, theme, "−", false)
                        .on_hover_text("缩小时间轴（Ctrl+-）\n也支持：Ctrl+滚轮 以指针为中心缩放 · Shift+滚轮 / 中键拖动 平移")
                        .clicked()
                    {
                        acts.push(Act::ZoomOut);
                    }
                    let zoomed_now = self.anim.tl_zoom > 1.004;
                    let ztxt = if zoomed_now {
                        format!("{:.1}×", self.anim.tl_zoom)
                    } else {
                        "全片".to_string()
                    };
                    let zresp = ui
                        .add(
                            egui::Button::new(
                                RichText::new(ztxt)
                                    .monospace()
                                    .size(11.0)
                                    .color(if zoomed_now {
                                        theme.colors.accent
                                    } else {
                                        theme.colors.text_2
                                    }),
                            )
                            .fill(Colors::alpha(theme.colors.bg_raised, 170))
                            .stroke(Stroke::new(1.0_f32, theme.colors.line)),
                        )
                        .on_hover_text(
                            "时间轴缩放（当前视野占全片的百分比可看刻度尺左侧）\nCtrl+滚轮：以指针所在帧为中心缩放\nCtrl+= 放大 · Ctrl+- 缩小 · Ctrl+0 回到全片\nShift+滚轮 / 鼠标中键拖动：平移\n点这里 = 适应全片",
                        );
                    if zresp.clicked() {
                        acts.push(Act::ZoomFit);
                    }
                    if w::chip(ui, theme, "＋", false)
                        .on_hover_text("放大时间轴（Ctrl+=）")
                        .clicked()
                    {
                        acts.push(Act::ZoomIn);
                    }
                    if zoomed_now
                        && w::chip(ui, theme, "适应", false)
                            .on_hover_text("回到全片铺满（Ctrl+0）")
                            .clicked()
                    {
                        acts.push(Act::ZoomFit);
                    }
                    ui.separator();
                    let has_active = self.anim.active_channel.is_some()
                        || self.anim.clip().selected_count() > 0;
                    if ui
                        .add_enabled(
                            has_active,
                            egui::Button::new(RichText::new("＋ 打帧 K").size(12.0).color(
                                if has_active {
                                    theme.colors.accent
                                } else {
                                    theme.colors.text_3
                                },
                            ))
                            .fill(Colors::alpha(theme.colors.accent, 26))
                            .stroke(Stroke::new(1.0_f32, theme.colors.accent)),
                        )
                        .on_hover_text(format!(
                            "{}\n先点一行通道名，或选中一个关键帧",
                            crate::cmd::tip(crate::cmd::Cmd::AnimAddKey)
                        ))
                        .clicked()
                    {
                        acts.push(Act::AddKey);
                    }
                    let sel_n = self.anim.clip().selected_count();
                    if ui
                        .add_enabled(
                            sel_n > 0,
                            egui::Button::new(
                                RichText::new("删帧 Del")
                                    .size(12.0)
                                    .color(if sel_n > 0 {
                                        theme.colors.text_2
                                    } else {
                                        theme.colors.text_3
                                    }),
                            )
                            .fill(theme.colors.bg_raised)
                            .stroke(Stroke::new(1.0_f32, theme.colors.line)),
                        )
                        .on_hover_text(format!(
                            "{}\n删除选中的 {} 个关键帧 · Ctrl+Z 可撤销",
                            crate::cmd::tip(crate::cmd::Cmd::AnimDelSel),
                            sel_n
                        ))
                        .clicked()
                    {
                        acts.push(Act::DelSel);
                    }
                    if w::chip(ui, theme, "卡帧", false)
                        .on_hover_text(format!(
                            "{}\nALT 的「一键自动卡帧」：所有亚帧关键帧吸回最近整帧",
                            crate::cmd::tip(crate::cmd::Cmd::AnimSnap)
                        ))
                        .clicked()
                    {
                        acts.push(Act::Snap);
                    }
                    ui.separator();
                    ui.label(w::dim(theme, "无损变速"));
                    for f in [0.5f32, 0.75, 1.25, 1.5, 2.0] {
                        if w::chip(ui, theme, &format!("{}×", fmt_factor(f)), false)
                            .on_hover_text("对 [入点, 出点] 变速：只动时间轴，不改关键帧姿势值；可多段、可逐段撤掉")
                            .clicked()
                        {
                            acts.push(Act::Speed(f));
                        }
                    }
                    let nw = self.anim.clip().warps.len();
                    if ui
                        .add_enabled(
                            nw > 0,
                            egui::Button::new(
                                RichText::new("清除变速")
                                    .size(12.0)
                                    .color(if nw > 0 {
                                        theme.colors.text_2
                                    } else {
                                        theme.colors.text_3
                                    }),
                            )
                            .fill(theme.colors.bg_raised)
                            .stroke(Stroke::new(1.0_f32, theme.colors.line)),
                        )
                        .clicked()
                    {
                        acts.push(Act::ClearWarps);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(10.0);
                        let can_redo = !self.anim.redo_stack.is_empty();
                        let can_undo = !self.anim.undo_stack.is_empty();
                        ui.add_enabled_ui(can_redo, |ui| {
                            if w::chip(ui, theme, "重做", false)
                                .on_hover_text(crate::cmd::tip(crate::cmd::Cmd::EditRedo))
                                .clicked()
                            {
                                acts.push(Act::Redo);
                            }
                        });
                        ui.add_enabled_ui(can_undo, |ui| {
                            if w::chip(ui, theme, "撤销", false)
                                .on_hover_text(crate::cmd::tip(crate::cmd::Cmd::EditUndo))
                                .clicked()
                            {
                                acts.push(Act::Undo);
                            }
                        });
                        ui.label(w::dim(theme, format!("可撤销 {}", self.anim.undo_stack.len())));
                    });
                });

                ui.add_space(4.0);

                // ── 剪辑序列条
                self.anim_seq_strip(ui, theme, acts);

                // ── 时间轴主体
                self.anim_tracks(ui, theme, acts);
            });
    }

    fn anim_seq_strip(&mut self, ui: &mut Ui, theme: &Theme, acts: &mut Vec<Act>) {
        let drag_id = ui.id().with("anim_seq_drag_from");
        let mut drag_from: Option<usize> = ui.data(|d| d.get_temp::<usize>(drag_id));
        let mut release_now = false;
        // 序列条可视窗口（横向滚动区外面这一截）：拖块时指针贴近左右边缘就自动滚
        let avail = ui.available_rect_before_wrap();
        let view_rect = Rect::from_min_size(avail.min, vec2(avail.width(), 28.0));
        egui::ScrollArea::horizontal()
            .id_salt("anim_seq_scroll")
            .auto_shrink([false, true])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(ui, |ui| {
                let mut blocks: Vec<Rect> = Vec::new();
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    ui.label(
                        RichText::new("剪辑序列")
                            .size(11.0)
                            .strong()
                            .color(theme.colors.text_3),
                    );
                    let seq = self.anim.seq.clone();
                    let junctions = self.anim.junctions();
                    let cur = self.anim.cur;
                    let seq_sel = self.anim.seq_sel;
                    ui.spacing_mut().item_spacing.x = 4.0;
                    for (i, &ci) in seq.iter().enumerate() {
                        let c = &self.anim.clips[ci];
                        let wpx = (52.0 + c.len_out() * 1.15).clamp(78.0, 136.0);
                        let (rect, resp) =
                            ui.allocate_exact_size(vec2(wpx, 28.0), Sense::click_and_drag());
                        let resp = resp.on_hover_text(
                            "点击打开 · 按住左右拖：排序（拖到两侧边缘会自动滚动）\n右键：左移 / 右移一位 · 也可先点选中再按 Alt+← / Alt+→",
                        );
                        blocks.push(rect);
                        let selected = ci == cur;
                        let kb_sel = seq_sel == Some(i);
                        let being_dragged = drag_from == Some(i);
                        {
                            let p = ui.painter();
                            let fill = if being_dragged {
                                Colors::alpha(theme.colors.accent, 16)
                            } else if selected {
                                Colors::alpha(theme.colors.accent, 38)
                            } else if resp.hovered() {
                                theme.colors.bg_hover
                            } else {
                                theme.colors.bg_raised
                            };
                            p.rect_filled(rect, CornerRadius::same(6), fill);
                            let stroke = if being_dragged {
                                Colors::alpha(theme.colors.accent, 150)
                            } else if selected {
                                theme.colors.accent
                            } else if kb_sel {
                                Colors::alpha(theme.colors.accent, 170)
                            } else {
                                theme.colors.line
                            };
                            p.rect_stroke(
                                rect,
                                CornerRadius::same(6),
                                Stroke::new(if kb_sel && !selected { 1.4_f32 } else { 1.0_f32 }, stroke),
                                StrokeKind::Inside,
                            );
                            // 左侧小色条：循环动作铜橙（accent）、单次动作灰
                            let bar = Rect::from_min_size(
                                pos2(rect.left() + 5.0, rect.top() + 6.0),
                                vec2(2.5, 16.0),
                            );
                            p.rect_filled(
                                bar,
                                CornerRadius::same(1),
                                if c.looped {
                                    theme.colors.accent
                                } else {
                                    theme.colors.text_3
                                },
                            );
                            let txt_col = if being_dragged {
                                theme.colors.text_3
                            } else if selected {
                                theme.colors.text_1
                            } else {
                                theme.colors.text_2
                            };
                            p.text(
                                pos2(rect.left() + 12.0, rect.center().y),
                                Align2::LEFT_CENTER,
                                c.name,
                                FontId::proportional(12.0),
                                txt_col,
                            );
                            let del_rect = Rect::from_center_size(
                                pos2(rect.right() - 9.0, rect.center().y),
                                vec2(14.0, 20.0),
                            );
                            if seq.len() > 1 && !being_dragged {
                                p.text(
                                    del_rect.center(),
                                    Align2::CENTER_CENTER,
                                    "×",
                                    FontId::proportional(12.0),
                                    if resp.hovered() {
                                        theme.colors.text_2
                                    } else {
                                        Colors::alpha(theme.colors.text_3, 170)
                                    },
                                );
                            }
                        }
                        if resp.drag_started() {
                            drag_from = Some(i);
                            self.anim.seq_sel = Some(i);
                            ui.data_mut(|d| d.insert_temp(drag_id, i));
                        }
                        if drag_from == Some(i) && resp.drag_stopped() {
                            release_now = true;
                        }
                        if resp.clicked() && drag_from.is_none() {
                            let px = resp
                                .interact_pointer_pos()
                                .map(|q| q.x)
                                .unwrap_or(rect.center().x);
                            let del_rect = Rect::from_center_size(
                                pos2(rect.right() - 9.0, rect.center().y),
                                vec2(16.0, 24.0),
                            );
                            self.anim.seq_sel = Some(i);
                            if seq.len() > 1 && del_rect.contains(pos2(px, rect.center().y)) {
                                acts.push(Act::RemoveSeq(i));
                            } else {
                                acts.push(Act::SelectClip(ci));
                            }
                        }
                        // 右键：左移 / 右移一位（和键盘 Alt+← / Alt+→ 同一套动作）
                        if resp.secondary_clicked() && !self.ctx_menu.open && drag_from.is_none() {
                            if let Some(pos) = resp.interact_pointer_pos() {
                                use crate::cmd::{CtxItem, Exec};
                                self.anim.seq_sel = Some(i);
                                let cname = self.anim.clips[ci].name;
                                let items = vec![
                                    CtxItem::new("左移一位", Exec::MoveSeqBy(i, -1)).key("Alt+←"),
                                    CtxItem::new("右移一位", Exec::MoveSeqBy(i, 1)).key("Alt+→"),
                                ];
                                self.ctx_menu
                                    .open_at(pos, format!("序列 · {}", cname), items);
                            }
                        }
                        // 片段之间的衔接指示
                        if i + 1 < seq.len() {
                            let (jr, jresp) =
                                ui.allocate_exact_size(vec2(26.0, 28.0), Sense::click());
                            let (delta, ok) = junctions.get(i).copied().unwrap_or((0.0, true));
                            let col = if ok {
                                theme.colors.ok
                            } else {
                                theme.colors.warn
                            };
                            {
                                let jp = ui.painter();
                                jp.circle_filled(
                                    jr.center(),
                                    10.0,
                                    Colors::alpha(col, if ok { 26 } else { 48 }),
                                );
                                jp.circle_stroke(
                                    jr.center(),
                                    10.0,
                                    Stroke::new(1.0_f32, Colors::alpha(col, 180)),
                                );
                                jp.text(
                                    jr.center(),
                                    Align2::CENTER_CENTER,
                                    if ok { "√" } else { "!" },
                                    FontId::proportional(13.0),
                                    col,
                                );
                            }
                            let a_name = self.anim.clips[seq[i]].name;
                            let b_name = self.anim.clips[seq[i + 1]].name;
                            let tip = if ok {
                                format!(
                                    "衔接一致 · 姿势 Δ {:.2}\n{} → {}",
                                    delta, a_name, b_name
                                )
                            } else {
                                format!(
                                    "衔接不一致 · 姿势 Δ {:.2}（切过去会跳）\n点击：把后一段第 0 帧对齐到前一段末帧",
                                    delta
                                )
                            };
                            if jresp.on_hover_text(tip).clicked() && !ok && drag_from.is_none() {
                                acts.push(Act::AlignJunction(i));
                            }
                        }
                    }

                    // ── 拖拽重排：插入位置指示线 + 松手提交
                    if let Some(from) = drag_from {
                        let ptr = ui.ctx().pointer_interact_pos();
                        if let Some(pos) = ptr {
                            let n = blocks.len();
                            let mut k = n;
                            for (i, r) in blocks.iter().enumerate() {
                                if pos.x < r.center().x {
                                    k = i;
                                    break;
                                }
                            }
                            let to = if k > from { k - 1 } else { k };
                            if release_now {
                                if to != from && to < n {
                                    acts.push(Act::MoveSeq(from, to));
                                }
                                ui.data_mut(|d| d.remove::<usize>(drag_id));
                                drag_from = None;
                            } else if to != from && !blocks.is_empty() {
                                // 指示线画在两块之间的缝隙（衔接圆标中间）
                                let gx = if k == 0 {
                                    blocks[0].left() - 2.0
                                } else if k >= n {
                                    blocks[n - 1].right() + 2.0
                                } else {
                                    (blocks[k - 1].right() + blocks[k].left()) * 0.5
                                };
                                let top = blocks[0].top();
                                let bot = blocks[0].bottom();
                                let p = ui.painter();
                                // 缝里那颗衔接圆被指示线盖住不好看：先垫一块背景再画线
                                p.rect_filled(
                                    Rect::from_min_max(
                                        pos2(gx - 3.0, top - 3.0),
                                        pos2(gx + 3.0, bot + 3.0),
                                    ),
                                    CornerRadius::same(3),
                                    theme.colors.bg_panel_top,
                                );
                                p.rect_filled(
                                    Rect::from_min_max(
                                        pos2(gx - 1.5, top - 3.0),
                                        pos2(gx + 1.5, bot + 3.0),
                                    ),
                                    CornerRadius::same(1),
                                    theme.colors.accent,
                                );
                                p.text(
                                    pos2(gx, top - 1.0),
                                    Align2::CENTER_TOP,
                                    format!("{}", to + 1),
                                    FontId::monospace(8.5),
                                    theme.colors.accent,
                                );
                                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                            }
                        }
                        if release_now && drag_from.is_some() {
                            // 指针丢了（窗口外松开等）也要把状态清掉
                            ui.data_mut(|d| d.remove::<usize>(drag_id));
                            drag_from = None;
                        }
                    }

                    ui.add_space(4.0);
                    ui.menu_button(
                        RichText::new("＋ 追加动作").size(12.0).color(theme.colors.text_2),
                        |ui| {
                            for (ci, c) in self.anim.clips.iter().enumerate() {
                                if ui
                                    .button(format!("{}（{:.0} 帧）", c.name, c.len_out()))
                                    .clicked()
                                {
                                    acts.push(Act::AppendSeq(ci));
                                    ui.close_menu();
                                }
                            }
                        },
                    );
                });

                // ── 第八轮 E：拖拽自动滚动 —— 指针贴近序列条左右边缘就持续滚动，方便把块拖到长序列另一头
                if drag_from.is_some() && !release_now {
                    if let Some(ptr) = ui.ctx().pointer_interact_pos() {
                        let edge = 34.0f32;
                        let mut dir = 0.0f32;
                        if ptr.x < view_rect.left() + edge {
                            dir = -((view_rect.left() + edge - ptr.x) / edge).clamp(0.0, 1.0);
                        } else if ptr.x > view_rect.right() - edge {
                            dir = ((ptr.x - (view_rect.right() - edge)) / edge).clamp(0.0, 1.0);
                        }
                        if dir != 0.0 {
                            let dt = ui.input(|i| i.stable_dt).clamp(0.0, 0.05);
                            // scroll_with_delta 的语义是「内容位移」的反号：offset += -delta
                            // → 指望右看（靠近右边缘 dir>0）要传负的 dx
                            let step = dir * 460.0 * dt;
                            ui.scroll_with_delta_animation(
                                vec2(-step, 0.0),
                                egui::style::ScrollAnimation::none(),
                            );
                            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                            ui.ctx().request_repaint();
                        }
                    }
                }
            });
        let _ = release_now;
    }

    fn anim_tracks(&mut self, ui: &mut Ui, theme: &Theme, acts: &mut Vec<Act>) {
        let area = ui.available_rect_before_wrap();
        if area.height() < 40.0 || area.width() < 200.0 {
            return;
        }
        ui.allocate_rect(area, Sense::hover());

        let x0 = area.left() + TIMELINE_HEADER_W;
        let x1 = area.right() - 12.0;
        let dur = self.anim.len().max(1.0);

        // ── 缩放 / 平移的指针手势（指针在时间轴区域内才响应）
        let hover_pos = ui.input(|i| i.pointer.hover_pos());
        let over_tl = hover_pos.map(|p| area.contains(p)).unwrap_or(false);
        if over_tl {
            let (zoom_delta, mods, smooth) =
                ui.input(|i| (i.zoom_delta(), i.modifiers, i.smooth_scroll_delta));
            let px_f = TLGeo {
                x0,
                x1,
                s: self.anim.tl_scroll,
                e: self.anim.tl_end(),
            }
            .px_per_frame()
            .max(0.01);
            // Ctrl+滚轮 / 触控板捏合：egui 已把它折算成 zoom_delta（带指数平滑）
            if (zoom_delta - 1.0).abs() > 0.0008 {
                let hp = hover_pos.unwrap_or(area.center());
                let anchor = (self.anim.tl_scroll
                    + (hp.x - x0) / (x1 - x0).max(1.0) * self.anim.tl_span())
                .clamp(0.0, dur);
                self.anim.tl_set_zoom(self.anim.tl_zoom * zoom_delta, anchor);
                ui.ctx().request_repaint();
            } else if !(mods.ctrl || mods.command || mods.mac_cmd)
                && smooth.x.abs() > 0.01
                && smooth.y.abs() < 1.0
            {
                // Shift+滚轮（egui 转成横向滚动）或触控板横向滑动 → 平移
                self.anim.tl_pan(-smooth.x / px_f);
                ui.ctx().request_repaint();
            }
            // 鼠标中键拖动 → 平移
            let (mid_down, delta) = ui.input(|i| {
                (
                    i.pointer.button_down(egui::PointerButton::Middle),
                    i.pointer.delta(),
                )
            });
            if mid_down && delta.x.abs() > 0.0 && self.anim.tl_zoom > 1.001 {
                self.anim.tl_pan(-delta.x / px_f);
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            }
        }

        let view_s = self.anim.tl_scroll;
        let view_e = self.anim.tl_end();
        let zoomed = self.anim.tl_zoom > 1.001;
        let geo = TLGeo {
            x0,
            x1,
            s: view_s,
            e: view_e,
        };
        let tw = geo.tw();
        let to_x = move |f: f32| geo.x(f);
        let to_f = move |x: f32| geo.f(x);
        let snap_on = self.anim.snap;
        let snap_f = move |f: f32| if snap_on { f.round() } else { (f * 100.0).round() / 100.0 };

        let ruler_h = 24.0;
        let retime_h = 28.0;
        let curve_want_h = 96.0;
        // 缩略图带 / 曲线带 / 通道区三者抢高度：先保证通道区至少有总览 + 约 4 行（104px）；
        // 不够时缩略图先让路（曲线是用户手动开的），还不够才收起曲线。
        let tracks_budget = area.height() - ruler_h - retime_h - 2.0;
        let min_rows = 104.0;
        let want_curve = self.anim.show_curve && self.anim.active_channel.is_some();
        let mut thumb_h = if self.anim.show_thumbs && area.height() >= 240.0 {
            62.0
        } else {
            0.0
        };
        let mut curve_h = if want_curve && area.height() >= 220.0 {
            curve_want_h
        } else {
            0.0
        };
        if tracks_budget - thumb_h - curve_h < min_rows && curve_h > 0.0 && thumb_h > 0.0 {
            thumb_h = 0.0;
        }
        if tracks_budget - thumb_h - curve_h < min_rows {
            // 还挤：先把曲线带压扁（矮到 60px 以下就没法画了），保住总览 + 4 行轨道
            let room = tracks_budget - thumb_h - min_rows;
            if curve_h > 0.0 && room >= 60.0 {
                curve_h = room.min(curve_want_h);
            } else {
                curve_h = 0.0;
            }
        }
        let ruler_rect = Rect::from_min_size(area.left_top(), vec2(area.width(), ruler_h));
        let thumb_rect = Rect::from_min_size(
            pos2(area.left(), ruler_rect.bottom()),
            vec2(area.width(), thumb_h),
        );
        let curve_rect = Rect::from_min_size(
            pos2(area.left(), thumb_rect.bottom()),
            vec2(area.width(), curve_h),
        );
        let retime_rect = Rect::from_min_max(
            pos2(area.left(), area.bottom() - retime_h),
            area.right_bottom(),
        );
        let scroll_rect = Rect::from_min_max(
            pos2(area.left(), curve_rect.bottom()),
            pos2(area.right(), area.bottom() - retime_h - 2.0),
        );

        // ── 刻度尺（固定不动；内容层按 x0..x1 裁剪）
        {
            let ruler_clip = Rect::from_min_max(
                pos2(x0, ruler_rect.top()),
                pos2(x1, ruler_rect.bottom()),
            );
            let rp = ui.painter_at(ruler_rect);
            rp.rect_filled(ruler_clip, CornerRadius::ZERO, Colors::alpha(Color32::WHITE, 6));
            let rc = ui.painter_at(ruler_clip);
            // 步长：主刻度像素间距 ≥ 54px；放大后自动出现 0.5 / 0.25 / 0.05 帧的亚帧刻度
            let candidates = [
                0.25f32, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 20.0, 30.0, 60.0, 120.0, 240.0, 480.0,
            ];
            let mut step = *candidates.last().unwrap();
            for c in candidates {
                if c * geo.px_per_frame() >= 54.0 {
                    step = c;
                    break;
                }
            }
            let mut minor = if step >= 10.0 {
                step / 5.0
            } else if step >= 5.0 {
                1.0
            } else if step >= 0.5 {
                0.25
            } else {
                step / 5.0
            };
            if minor * geo.px_per_frame() < 4.0 {
                minor = step;
            }
            let k0 = (view_s / minor).ceil() as i32 - 1;
            let k1 = (view_e / minor).floor() as i32 + 1;
            for k in k0..=k1 {
                let f = k as f32 * minor;
                if f < -1e-3 || f > dur + 1e-3 {
                    continue;
                }
                let x = to_x(f);
                if x < x0 - 0.5 || x > x1 + 0.5 {
                    continue;
                }
                let major = ((f / step) - (f / step).round()).abs() < 2e-3;
                let col = if major {
                    Colors::alpha(theme.colors.text_3, 170)
                } else {
                    Colors::alpha(theme.colors.text_3, 70)
                };
                let h = if major { 8.0 } else { 4.0 };
                rc.line_segment(
                    [pos2(x, ruler_rect.bottom() - h), pos2(x, ruler_rect.bottom())],
                    Stroke::new(1.0_f32, col),
                );
                if major {
                    let label = if step < 0.5 {
                        format!("{:.2}", f)
                    } else if step < 1.5 && (f - f.round()).abs() > 0.01 {
                        format!("{:.1}", f)
                    } else {
                        format!("{:.0}", f)
                    };
                    rc.text(
                        pos2(x + 3.0, ruler_rect.top() + 2.0),
                        Align2::LEFT_TOP,
                        label,
                        FontId::monospace(9.5),
                        theme.colors.text_3,
                    );
                }
            }
            // 刻度尺左侧表头：全片时写「帧 · 30 fps」，缩放后写当前视野 + 倍率
            let hdr = if zoomed {
                format!("F{:.0}–{:.0} · {:.1}×", view_s, view_e, self.anim.tl_zoom)
            } else {
                "帧 · 30 fps".to_string()
            };
            rp.text(
                pos2(area.left() + 12.0, ruler_rect.center().y),
                Align2::LEFT_CENTER,
                hdr,
                FontId::proportional(if zoomed { 10.0 } else { 11.0 }),
                if zoomed {
                    theme.colors.accent
                } else {
                    theme.colors.text_3
                },
            );
            // 区间外压暗（按视野裁剪）
            let xi = to_x(self.anim.in_f).clamp(x0, x1);
            let xo = to_x(self.anim.out_f).clamp(x0, x1);
            if xi > x0 + 0.5 {
                rc.rect_filled(
                    Rect::from_min_max(pos2(x0, ruler_rect.top()), pos2(xi, ruler_rect.bottom())),
                    CornerRadius::ZERO,
                    Color32::from_rgba_unmultiplied(0, 0, 0, 70),
                );
            }
            if xo < x1 - 0.5 {
                rc.rect_filled(
                    Rect::from_min_max(pos2(xo, ruler_rect.top()), pos2(x1, ruler_rect.bottom())),
                    CornerRadius::ZERO,
                    Color32::from_rgba_unmultiplied(0, 0, 0, 70),
                );
            }
            // 入点 / 出点把手（在视野外就不画，免得贴着边误导）
            for (f, x, label) in [
                (self.anim.in_f, xi, "入"),
                (self.anim.out_f, xo, "出"),
            ] {
                if f < view_s - 0.01 || f > view_e + 0.01 {
                    continue;
                }
                rc.line_segment(
                    [pos2(x, ruler_rect.top()), pos2(x, ruler_rect.bottom())],
                    Stroke::new(1.5_f32, Colors::alpha(theme.colors.accent, 190)),
                );
                let handle =
                    Rect::from_center_size(pos2(x, ruler_rect.top() + 6.0), vec2(13.0, 11.0));
                rc.rect_filled(handle, CornerRadius::same(3), theme.colors.accent);
                rc.text(
                    handle.center(),
                    Align2::CENTER_CENTER,
                    label,
                    FontId::proportional(8.5),
                    Color32::from_rgb(26, 15, 7),
                );
            }
            // 播放头：三角 + 线（在视野内才画）
            let xp = to_x(self.anim.time);
            if xp >= x0 - 0.5 && xp <= x1 + 0.5 {
                let tri = vec![
                    pos2(xp - 5.0, ruler_rect.top() + 1.0),
                    pos2(xp + 5.0, ruler_rect.top() + 1.0),
                    pos2(xp, ruler_rect.top() + 11.0),
                ];
                rc.add(Shape::convex_polygon(tri, theme.colors.accent, Stroke::NONE));
                rc.line_segment(
                    [pos2(xp, ruler_rect.top() + 11.0), pos2(xp, ruler_rect.bottom())],
                    Stroke::new(1.5_f32, theme.colors.accent),
                );
            }
            // 第八轮 B：Alt+拖动框选缩放时的预览框
            if let Some((a, b)) = self.anim.zoom_box {
                let xa = to_x(a).clamp(x0, x1);
                let xb = to_x(b).clamp(x0, x1);
                let zr = Rect::from_min_max(
                    pos2(xa.min(xb), ruler_rect.top()),
                    pos2(xa.max(xb), ruler_rect.bottom()),
                );
                rc.rect_filled(zr, CornerRadius::ZERO, Colors::alpha(theme.colors.accent, 48));
                rc.rect_stroke(
                    zr,
                    CornerRadius::ZERO,
                    Stroke::new(1.0_f32, Colors::alpha(theme.colors.accent, 230)),
                    StrokeKind::Inside,
                );
                if zr.width() > 70.0 {
                    rc.text(
                        pos2(zr.center().x, ruler_rect.top() + 2.0),
                        Align2::CENTER_TOP,
                        format!("F{:.1}–{:.1} · 松开缩放到这里", a.min(b), a.max(b)),
                        FontId::proportional(9.5),
                        theme.colors.accent,
                    );
                }
            }
        }

        // 刻度尺交互：拖把手改入/出点，点空白/拖动 scrub 播放头；Alt+拖动 = 框选缩放；双击 = 回全片
        {
            let rresp = ui
                .interact(
                    ruler_rect,
                    ui.id().with("anim_ruler_hit"),
                    Sense::click_and_drag(),
                )
                .on_hover_text(
                    "点 / 拖：定位播放头 · 拖「入 / 出」把手：改剪辑区间\nAlt / Shift + 拖动：框选一段拉满时间轴（框选缩放）· 双击：回到全片\nCtrl+滚轮 以指针缩放 · Shift+滚轮 / 中键拖动 平移\n（Linux 下 Alt+拖动常被窗口管理器抢去拖窗口 → 这时用 Shift 一样能框选）",
                );
            let ptr = rresp.interact_pointer_pos();
            if rresp.drag_started() {
                let press = ui.input(|i| i.pointer.press_origin()).or(ptr);
                // Alt 在不少 Linux 桌面（openbox / XFCE / KDE…）被窗口管理器占成「拖窗口」，
                // 所以框选缩放同时认 Shift+拖动（实测踩坑：Alt+拖把整个窗口拖走了）
                let alt_down = ui.input(|i| i.modifiers.alt || i.modifiers.shift);
                if let Some(pos) = press {
                    let top_band = pos.y <= ruler_rect.top() + 15.0;
                    let fin = to_x(self.anim.in_f);
                    let fout = to_x(self.anim.out_f);
                    let in_vis = fin >= x0 - 8.0 && fin <= x1 + 8.0;
                    let out_vis = fout >= x0 - 8.0 && fout <= x1 + 8.0;
                    let d_in = if in_vis { (pos.x - fin).abs() } else { f32::MAX };
                    let d_out = if out_vis { (pos.x - fout).abs() } else { f32::MAX };
                    if alt_down && pos.x >= x0 - 4.0 && pos.x <= x1 + 4.0 {
                        // 第八轮 B：Alt / Shift+拖动 = 框选缩放（优先于入出点 / scrub）
                        let f = to_f(pos.x).clamp(view_s, view_e);
                        self.anim.drag_mode = 4;
                        self.anim.zoom_box = Some((f, f));
                    } else if top_band && d_in <= 8.0 && d_in <= d_out {
                        self.anim.drag_mode = 2;
                    } else if top_band && d_out <= 8.0 {
                        self.anim.drag_mode = 3;
                    } else if pos.x >= x0 - 4.0 && pos.x <= x1 + 4.0 {
                        self.anim.drag_mode = 1;
                        self.anim.playing = false;
                        self.anim.time = snap_f(to_f(pos.x).clamp(0.0, dur));
                    }
                }
            }
            if rresp.dragged() {
                if let Some(pos) = ptr {
                    let f = to_f(pos.x).clamp(0.0, dur);
                    match self.anim.drag_mode {
                        2 => {
                            self.anim.in_f =
                                f.round().clamp(0.0, (self.anim.out_f - 1.0).max(0.0));
                        }
                        3 => {
                            self.anim.out_f = f.round().clamp(
                                (self.anim.in_f + 1.0).min(self.anim.len()),
                                self.anim.len(),
                            );
                        }
                        1 => {
                            self.anim.time = snap_f(f);
                        }
                        4 => {
                            // 框选：只更新另一端，起点钉在按下处
                            let fz = to_f(pos.x).clamp(view_s, view_e);
                            if let Some(zb) = self.anim.zoom_box.as_mut() {
                                zb.1 = fz;
                            }
                        }
                        _ => {}
                    }
                }
            }
            if rresp.drag_stopped() {
                if self.anim.drag_mode == 4 {
                    if let Some((a, b)) = self.anim.zoom_box.take() {
                        // 太窄（不足 6px）当手滑，不缩放
                        if (b - a).abs() * geo.px_per_frame() >= 6.0 {
                            self.anim.tl_zoom_range(a, b);
                        }
                    }
                }
                self.anim.drag_mode = 0;
            }
            if rresp.clicked() {
                if let Some(pos) = ptr {
                    if pos.x >= x0 - 4.0 && pos.x <= x1 + 4.0 {
                        self.anim.playing = false;
                        self.anim.drag_mode = 0;
                        self.anim.time = snap_f(to_f(pos.x).clamp(0.0, dur));
                    }
                }
            }
            // 双击刻度尺 → 回到全片铺满（同 Ctrl+0 / 工具栏「适应」）
            if rresp.double_clicked() {
                self.anim.tl_fit();
            }
        }

        // ── 关键姿势缩略图带（点格子跳帧；悬停出放大预览）
        let mut hover_preview: Option<(f32, Option<&'static str>, Rect)> = None;
        if thumb_h > 0.0 {
            let p = ui.painter_at(thumb_rect);
            p.rect_filled(
                Rect::from_min_max(pos2(x0, thumb_rect.top()), pos2(x1, thumb_rect.bottom())),
                CornerRadius::ZERO,
                Colors::alpha(Color32::WHITE, 3),
            );
            p.line_segment(
                [
                    pos2(area.left(), thumb_rect.bottom() - 0.5),
                    pos2(area.right(), thumb_rect.bottom() - 0.5),
                ],
                Stroke::new(1.0_f32, theme.colors.line),
            );
            p.text(
                pos2(area.left() + 12.0, thumb_rect.center().y - 6.0),
                Align2::LEFT_CENTER,
                "关键姿势",
                FontId::proportional(11.0),
                theme.colors.text_1,
            );
            p.text(
                pos2(area.left() + 12.0, thumb_rect.center().y + 9.0),
                Align2::LEFT_CENTER,
                "悬停放大 · 点格跳帧",
                FontId::proportional(9.0),
                theme.colors.text_3,
            );
            let cur = self.anim.cur;
            let thumbs = self.anim.clips[cur].thumb_frames();
            let cell_w = 42.0f32;
            let cell_h = 44.0f32;
            let clip = &self.anim.clips[cur];
            let mut any_thumb_in_view = false;
            for (i, (f, tag)) in thumbs.iter().enumerate() {
                let cx_raw = to_x(*f);
                if cx_raw < x0 - cell_w * 0.5 - 8.0 || cx_raw > x1 + cell_w * 0.5 + 8.0 {
                    continue;
                }
                any_thumb_in_view = true;
                let cx = cx_raw.clamp(x0 + cell_w * 0.5 + 2.0, x1 - cell_w * 0.5 - 2.0);
                let cell = Rect::from_min_size(
                    pos2(cx - cell_w * 0.5, thumb_rect.top() + 3.0),
                    vec2(cell_w, cell_h),
                );
                let hit = Rect::from_min_max(
                    pos2(cell.left(), cell.top()),
                    pos2(cell.right(), cell.bottom() + 13.0),
                );
                let resp = ui.interact(hit, ui.id().with(("anim_thumb", i)), Sense::click());
                let is_cur = (self.anim.time - *f).abs() < 0.55;
                let hovered = resp.hovered();
                p.rect_filled(
                    cell,
                    CornerRadius::same(5),
                    if is_cur {
                        Color32::from_rgb(0x32, 0x28, 0x1E)
                    } else {
                        Color32::from_rgb(0x1E, 0x19, 0x14)
                    },
                );
                p.line_segment(
                    [
                        pos2(cell.left() + 5.0, cell.bottom() - 3.5),
                        pos2(cell.right() - 5.0, cell.bottom() - 3.5),
                    ],
                    Stroke::new(1.0_f32, Colors::alpha(Color32::WHITE, 24)),
                );
                let skel = self.anim.skeleton();
                crate::paint::figure_thumb(&p, cell.shrink(1.0), skel, &clip.pose(*f));
                let border = if is_cur {
                    Stroke::new(1.5_f32, Colors::alpha(theme.colors.accent, 235))
                } else if hovered {
                    Stroke::new(1.0_f32, Colors::alpha(Color32::WHITE, 70))
                } else {
                    Stroke::new(1.0_f32, theme.colors.line)
                };
                p.rect_stroke(cell, CornerRadius::same(5), border, StrokeKind::Inside);
                let fl = if (f - f.round()).abs() < 0.05 {
                    format!("{:.0}", f)
                } else {
                    format!("{:.1}", f)
                };
                let cap = match tag {
                    Some(t) => format!("F{} · {}", fl, t),
                    None => format!("F{}", fl),
                };
                p.text(
                    pos2(cx.min(x1 - 26.0), cell.bottom() + 3.0),
                    Align2::CENTER_TOP,
                    cap,
                    FontId::proportional(8.5),
                    if tag.is_some() {
                        Colors::alpha(theme.colors.warn, 240)
                    } else if is_cur || hovered {
                        theme.colors.text_1
                    } else {
                        theme.colors.text_3
                    },
                );
                if resp.clicked() {
                    acts.push(Act::Seek(*f));
                }
                if hovered {
                    hover_preview = Some((*f, *tag, cell));
                }
            }
            if !any_thumb_in_view && !thumbs.is_empty() {
                p.text(
                    pos2((x0 + x1) * 0.5, thumb_rect.center().y),
                    Align2::CENTER_CENTER,
                    "当前视野里没有关键姿势 · Ctrl+0 回到全片（或 Shift+滚轮平移）",
                    FontId::proportional(10.5),
                    theme.colors.text_3,
                );
            }
        }

        // ── 曲线编辑器带（活动通道的缓动曲线 + 贝塞尔手柄）
        if curve_h > 0.0 {
            self.anim_curve_band(ui, theme, curve_rect, geo, snap_on);
        }

        // ── 轨道区（可纵向滚动）：总览行 + 按类型分排的通道行
        let rows: Vec<(usize, Kind)> = {
            let clip = self.anim.clip();
            let mut v = Vec::new();
            for k in Kind::ORDER {
                for (ci, c) in clip.channels.iter().enumerate() {
                    if c.kind == k {
                        v.push((ci, k));
                    }
                }
            }
            v
        };
        let row_h = 21.0f32;
        let ov_h = 22.0f32;

        {
            let mut child = ui.new_child(
                UiBuilder::new()
                    .max_rect(scroll_rect)
                    .layout(Layout::top_down(Align::LEFT)),
            );
            egui::ScrollArea::vertical()
                .id_salt("anim_rows_scroll")
                .auto_shrink([false, false])
                .drag_to_scroll(false)
                .show(&mut child, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let total_h = ov_h + rows.len() as f32 * row_h + 6.0;
                    let (rows_rect, rresp) = ui.allocate_exact_size(
                        vec2(ui.available_width().max(100.0), total_h),
                        Sense::click_and_drag(),
                    );
                    let p = ui.painter_at(rows_rect);
                    // 时间轴内容层：左不越过 x0（表头），右不越过 x1
                    let clip_main = Rect::from_min_max(
                        pos2(x0, rows_rect.top()),
                        pos2(x1.min(rows_rect.right()), rows_rect.bottom()),
                    );
                    let pc = ui.painter_at(clip_main);
                    let mut key_hits: Vec<(Rect, usize, usize)> = Vec::new();
                    let cur = self.anim.cur;
                    let body_bottom = rows_rect.top() + ov_h + rows.len() as f32 * row_h;

                    // —— 总览标记行：所有关键帧位置自动汇总（ALT 的「自动标记关键帧位置」）
                    {
                        let clip = &self.anim.clips[cur];
                        let ov = Rect::from_min_size(
                            rows_rect.left_top(),
                            vec2(rows_rect.width(), ov_h),
                        );
                        pc.rect_filled(
                            Rect::from_min_size(pos2(x0, ov.top()), vec2(tw, ov_h)),
                            CornerRadius::ZERO,
                            Colors::alpha(theme.colors.warn, 10),
                        );
                        p.text(
                            pos2(rows_rect.left() + 12.0, ov.center().y),
                            Align2::LEFT_CENTER,
                            "总览标记",
                            FontId::proportional(11.0),
                            theme.colors.text_1,
                        );
                        p.text(
                            pos2(x0 - 8.0, ov.center().y),
                            Align2::RIGHT_CENTER,
                            format!("{} 键", clip.total_keys()),
                            FontId::proportional(9.5),
                            theme.colors.text_3,
                        );
                        let mut marks: Vec<(f32, Kind)> = Vec::new();
                        for ch in 0..clip.channels.len() {
                            let kind = clip.channels[ch].kind;
                            for ki in 0..clip.channels[ch].keys.len() {
                                let f = clip.key_out_frame(ch, ki).round();
                                if !marks.iter().any(|(ff, _)| (*ff - f).abs() < 0.01) {
                                    marks.push((f, kind));
                                }
                            }
                        }
                        marks.sort_by(|a, b| {
                            a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal)
                        });
                        for (f, kind) in &marks {
                            let x = to_x(*f);
                            if x < x0 - 2.0 || x > x1 + 2.0 {
                                continue;
                            }
                            let col = kind_color(theme, *kind);
                            pc.rect_filled(
                                Rect::from_center_size(pos2(x, ov.center().y), vec2(3.0, 12.0)),
                                CornerRadius::same(1),
                                Colors::alpha(col, 220),
                            );
                        }
                        for (tf, name) in &clip.pose_tags {
                            let x = to_x(anim::map_frame(*tf, &clip.warps));
                            if x < x0 - 4.0 || x > x1 + 4.0 {
                                continue;
                            }
                            pc.text(
                                pos2(x + 6.0, ov.center().y),
                                Align2::LEFT_CENTER,
                                format!("◆{}", name),
                                FontId::proportional(9.5),
                                Colors::alpha(theme.colors.warn, 230),
                            );
                        }
                    }

                    // —— 通道行
                    for (ri, &(ch, kind)) in rows.iter().enumerate() {
                        let y0 = rows_rect.top() + ov_h + ri as f32 * row_h;
                        let active = self.anim.active_channel == Some(ch);
                        if active {
                            pc.rect_filled(
                                Rect::from_min_size(pos2(x0, y0), vec2(tw, row_h)),
                                CornerRadius::ZERO,
                                Colors::alpha(theme.colors.accent, 16),
                            );
                        } else if ri % 2 == 1 {
                            pc.rect_filled(
                                Rect::from_min_size(pos2(x0, y0), vec2(tw, row_h)),
                                CornerRadius::ZERO,
                                Colors::alpha(Color32::WHITE, 5),
                            );
                        }
                        // 已固定叠加到曲线带的通道：行首竖条 + 表头小圆点
                        if self.anim.curve_pins[ch] {
                            p.rect_filled(
                                Rect::from_min_size(
                                    pos2(rows_rect.left() + 3.0, y0 + 4.0),
                                    vec2(2.0, row_h - 8.0),
                                ),
                                CornerRadius::same(1),
                                theme.colors.accent,
                            );
                        }
                        p.line_segment(
                            [
                                pos2(rows_rect.left() + 6.0, y0 + row_h),
                                pos2(rows_rect.right() - 6.0, y0 + row_h),
                            ],
                            Stroke::new(1.0_f32, theme.colors.line),
                        );
                        let clip = &self.anim.clips[cur];
                        let c = &clip.channels[ch];
                        let kc = kind_color(theme, kind);
                        // 类型色块 + 通道名 + 关键帧数（表头层）
                        p.rect_filled(
                            Rect::from_center_size(
                                pos2(rows_rect.left() + 16.0, y0 + row_h * 0.5),
                                vec2(6.0, 6.0),
                            ),
                            CornerRadius::same(2),
                            kc,
                        );
                        p.text(
                            pos2(rows_rect.left() + 26.0, y0 + row_h * 0.5),
                            Align2::LEFT_CENTER,
                            c.name,
                            FontId::proportional(11.0),
                            if active {
                                theme.colors.text_1
                            } else {
                                theme.colors.text_2
                            },
                        );
                        p.text(
                            pos2(x0 - 8.0, y0 + row_h * 0.5),
                            Align2::RIGHT_CENTER,
                            format!("{}", c.keys.len()),
                            FontId::proportional(9.5),
                            theme.colors.text_3,
                        );
                        // 关键帧（内容层，按视野裁剪）
                        for ki in 0..c.keys.len() {
                            let x = to_x(clip.key_out_frame(ch, ki));
                            if x < x0 - 2.0 || x > x1 + 2.0 {
                                continue;
                            }
                            let cy = y0 + row_h * 0.5;
                            let is_sel = c.keys[ki].selected;
                            let center = pos2(x, cy);
                            let size = if is_sel { 5.4 } else { 4.2 };
                            if is_sel {
                                w::radial_glow(&pc, center, 15.0, Colors::alpha(kc, 80));
                            }
                            draw_key_shape(&pc, center, size, kind, kc, is_sel);
                            key_hits.push((
                                Rect::from_center_size(center, vec2(14.0, row_h)),
                                ch,
                                ki,
                            ));
                        }
                    }

                    // 区间外压暗 + 入/出点竖线 + 播放头竖线（按视野裁剪）
                    {
                        let xi = to_x(self.anim.in_f).clamp(x0, x1);
                        let xo = to_x(self.anim.out_f).clamp(x0, x1);
                        if xi > x0 + 0.5 {
                            pc.rect_filled(
                                Rect::from_min_max(
                                    pos2(x0, rows_rect.top()),
                                    pos2(xi, body_bottom),
                                ),
                                CornerRadius::ZERO,
                                Color32::from_rgba_unmultiplied(8, 6, 4, 92),
                            );
                        }
                        if xo < x1 - 0.5 {
                            pc.rect_filled(
                                Rect::from_min_max(pos2(xo, rows_rect.top()), pos2(x1, body_bottom)),
                                CornerRadius::ZERO,
                                Color32::from_rgba_unmultiplied(8, 6, 4, 92),
                            );
                        }
                        for (f, x) in [(self.anim.in_f, xi), (self.anim.out_f, xo)] {
                            if f >= view_s - 0.01 && f <= view_e + 0.01 {
                                pc.line_segment(
                                    [pos2(x, rows_rect.top()), pos2(x, body_bottom)],
                                    Stroke::new(1.0_f32, Colors::alpha(theme.colors.accent, 120)),
                                );
                            }
                        }
                    }
                    let xp = to_x(self.anim.time);
                    if xp >= x0 - 0.5 && xp <= x1 + 0.5 {
                        pc.line_segment(
                            [pos2(xp, rows_rect.top()), pos2(xp, body_bottom)],
                            Stroke::new(1.5_f32, theme.colors.accent),
                        );
                    }

                    // —— 交互：选关键帧 / 拖关键帧 / 点行切换通道
                    let ptr = rresp.interact_pointer_pos();
                    let mods = ui.input(|i| i.modifiers);
                    let multi = mods.ctrl || mods.shift || mods.command;
                    if rresp.drag_started() {
                        // egui 的 drag_started 触发时指针已经移过阈值，命中判断必须用「按下原点」，
                        // 否则按在菱形边缘拖一下就抓空了。
                        let press = ui.input(|i| i.pointer.press_origin()).or(ptr);
                        if let Some(pos) = press {
                            if let Some(&(_, ch, ki)) =
                                key_hits.iter().find(|(r, _, _)| r.contains(pos))
                            {
                                self.anim.snapshot();
                                {
                                    let clip = &mut self.anim.clips[self.anim.cur];
                                    let cur_sel = clip.channels[ch].keys[ki].selected;
                                    if !multi || !cur_sel {
                                        clip.clear_selection();
                                    }
                                    clip.channels[ch].keys[ki].selected = true;
                                }
                                self.anim.active_channel = Some(ch);
                                let mut origins = Vec::new();
                                {
                                    let clip = &self.anim.clips[self.anim.cur];
                                    for (c, chan) in clip.channels.iter().enumerate() {
                                        for (kidx, k) in chan.keys.iter().enumerate() {
                                            if k.selected {
                                                origins.push((c, kidx, k.frame));
                                            }
                                        }
                                    }
                                }
                                self.anim.drag = Some(anim::KeyDrag {
                                    start_frame: to_f(pos.x),
                                    origins,
                                    moved: false,
                                });
                            }
                        }
                    }
                    if rresp.dragged() {
                        if let Some(pos) = ptr {
                            let pframe = to_f(pos.x);
                            let cur = self.anim.cur;
                            let snap = self.anim.snap;
                            let base_len = self.anim.clips[cur].base_len;
                            let clip = &mut self.anim.clips[cur];
                            if let Some(drag) = self.anim.drag.as_mut() {
                                let delta = pframe - drag.start_frame;
                                for &(ch, ki, orig) in &drag.origins {
                                    if let Some(k) = clip.channels[ch].keys.get_mut(ki) {
                                        let mut nf = (orig + delta).clamp(0.0, base_len);
                                        nf = if snap {
                                            nf.round()
                                        } else {
                                            (nf * 100.0).round() / 100.0
                                        };
                                        k.frame = nf.clamp(0.0, base_len);
                                    }
                                }
                                if delta.abs() > 0.01 {
                                    drag.moved = true;
                                }
                            }
                        }
                    }
                    if rresp.drag_stopped() {
                        if let Some(drag) = self.anim.drag.take() {
                            if drag.moved {
                                self.anim.clips[self.anim.cur].sort_all();
                            } else {
                                // 只按了一下没拖：把刚压进去的空快照弹掉，免得 Ctrl+Z 白按一次
                                self.anim.undo_stack.pop();
                            }
                        }
                    }
                    // 右键时间轴：关键帧菜单 / 通道菜单（指向谁就操作谁）
                    if rresp.secondary_clicked() && !self.ctx_menu.open {
                        if let Some(pos) = ptr {
                            use crate::cmd::{Cmd as C, CtxItem, Exec};
                            if let Some(&(_, ch, ki)) =
                                key_hits.iter().find(|(r, _, _)| r.contains(pos))
                            {
                                let cur = self.anim.cur;
                                {
                                    let clip = &mut self.anim.clips[cur];
                                    if !clip.channels[ch].keys[ki].selected {
                                        clip.clear_selection();
                                        clip.channels[ch].keys[ki].selected = true;
                                    }
                                }
                                self.anim.active_channel = Some(ch);
                                let n = self.anim.clips[cur].selected_count().max(1);
                                let it = self.anim.clips[cur].channels[ch].keys[ki].interp;
                                let name = format!(
                                    "{} · {} 个选中",
                                    self.anim.clips[cur].channels[ch].name, n
                                );
                                let items = vec![
                                    CtxItem::new("删除关键帧", Exec::Cmd(C::AnimDelSel)).key("Del"),
                                    CtxItem::new(
                                        "缓动：阶梯 Step",
                                        Exec::Cmd(C::AnimInterp(Interp::Step)),
                                    )
                                    .checked(it == Interp::Step),
                                    CtxItem::new(
                                        "缓动：线性 Linear",
                                        Exec::Cmd(C::AnimInterp(Interp::Linear)),
                                    )
                                    .checked(it == Interp::Linear),
                                    CtxItem::new(
                                        "缓动：平滑 Smooth",
                                        Exec::Cmd(C::AnimInterp(Interp::Smooth)),
                                    )
                                    .checked(it == Interp::Smooth),
                                    CtxItem::new("吸附到整帧（全部亚帧键）", Exec::Cmd(C::AnimSnap)),
                                    CtxItem::new("在播放头打关键帧", Exec::Cmd(C::AnimAddKey)).key("K"),
                                ];
                                self.ctx_menu.open_at(pos, name, items);
                            } else {
                                let rel = pos.y - rows_rect.top() - ov_h;
                                if rel >= 0.0 {
                                    let ri = (rel / row_h) as usize;
                                    if let Some(&(ch, _kind)) = rows.get(ri) {
                                        self.anim.active_channel = Some(ch);
                                        if pos.x >= x0 && pos.x <= x1 {
                                            self.anim.playing = false;
                                            self.anim.time = snap_f(to_f(pos.x).clamp(0.0, dur));
                                        }
                                        let cur = self.anim.cur;
                                        let name = format!(
                                            "通道 · {}",
                                            self.anim.clips[cur].channels[ch].name
                                        );
                                        let pinned = self.anim.curve_pins[ch];
                                        let items = vec![
                                            CtxItem::new("在播放头打关键帧", Exec::Cmd(C::AnimAddKey))
                                                .key("K"),
                                            CtxItem::new("删除选中的关键帧", Exec::Cmd(C::AnimDelSel))
                                                .key("Del"),
                                            CtxItem::new("卡帧（吸附到整帧）", Exec::Cmd(C::AnimSnap)),
                                            CtxItem::new("当前帧设为入点", Exec::Cmd(C::AnimSetIn)),
                                            CtxItem::new("当前帧设为出点", Exec::Cmd(C::AnimSetOut)),
                                            CtxItem::new(
                                                if pinned {
                                                    "曲线带：取消固定此通道"
                                                } else {
                                                    "曲线带：固定叠加此通道"
                                                },
                                                Exec::PinCurve(ch),
                                            )
                                            .checked(pinned),
                                        ];
                                        self.ctx_menu.open_at(pos, name, items);
                                    }
                                }
                            }
                        }
                    }
                    if rresp.clicked() {
                        if let Some(pos) = ptr {
                            if let Some(&(_, ch, ki)) =
                                key_hits.iter().find(|(r, _, _)| r.contains(pos))
                            {
                                let cur = self.anim.cur;
                                let clip = &mut self.anim.clips[cur];
                                if !multi {
                                    clip.clear_selection();
                                }
                                let k = &mut clip.channels[ch].keys[ki];
                                k.selected = if multi { !k.selected } else { true };
                                self.anim.active_channel = Some(ch);
                            } else {
                                let rel = pos.y - rows_rect.top() - ov_h;
                                if rel >= 0.0 {
                                    let ri = (rel / row_h) as usize;
                                    if ri < rows.len() {
                                        self.anim.active_channel = Some(rows[ri].0);
                                        if pos.x >= x0 && pos.x <= x1 {
                                            self.anim.playing = false;
                                            self.anim.time = snap_f(to_f(pos.x).clamp(0.0, dur));
                                        }
                                    }
                                }
                            }
                        }
                    }
                });
        }

        // ── 节奏带：无损变速段（bars 位置 = 该段在最终输出时间轴上的范围）+ 视野迷你滚动条
        {
            let rp = ui.painter_at(retime_rect);
            let band = Rect::from_min_max(
                pos2(area.left(), retime_rect.top() + 3.0),
                pos2(area.right(), retime_rect.bottom()),
            );
            rp.rect_filled(band, CornerRadius::ZERO, Colors::alpha(Color32::WHITE, 6));
            rp.line_segment(
                [
                    pos2(area.left() + 6.0, retime_rect.top() + 3.0),
                    pos2(area.right() - 6.0, retime_rect.top() + 3.0),
                ],
                Stroke::new(1.0_f32, theme.colors.line),
            );
            rp.text(
                pos2(area.left() + 12.0, retime_rect.center().y + 1.5),
                Align2::LEFT_CENTER,
                "节奏 · 无损变速",
                FontId::proportional(11.0),
                theme.colors.text_3,
            );
            let rc = ui.painter_at(Rect::from_min_max(
                pos2(x0, retime_rect.top()),
                pos2(x1, retime_rect.bottom()),
            ));
            let warps = self.anim.clips[self.anim.cur].warps.clone();
            let mut warp_del: Vec<(Rect, usize)> = Vec::new();
            if warps.is_empty() {
                rp.text(
                    pos2(x0 + 8.0, retime_rect.center().y + 1.5),
                    Align2::LEFT_CENTER,
                    "无变速：在刻度尺上拖入点 / 出点选区间 → 点上方 0.5× / 2×（只动时间，不动关键帧姿势值）",
                    FontId::proportional(11.0),
                    theme.colors.text_3,
                );
            } else {
                for (wi, wp) in warps.iter().enumerate() {
                    let xa = to_x(anim::map_frame(wp.from, &warps));
                    let xb = to_x(anim::map_frame(wp.to, &warps));
                    if xb <= x0 + 1.0 || xa >= x1 - 1.0 {
                        continue;
                    }
                    let bar = Rect::from_min_max(
                        pos2(xa.max(x0) + 1.0, retime_rect.top() + 7.0),
                        pos2(xb.min(x1) - 1.0, retime_rect.bottom() - 7.0),
                    );
                    if bar.width() < 6.0 {
                        continue;
                    }
                    let col = if wp.factor > 1.0 {
                        Color32::from_rgb(0xF5, 0xA6, 0x6B)
                    } else {
                        theme.colors.accent
                    };
                    rc.rect_filled(bar, CornerRadius::same(5), Colors::alpha(col, 34));
                    rc.rect_stroke(
                        bar,
                        CornerRadius::same(5),
                        Stroke::new(1.0_f32, Colors::alpha(col, 170)),
                        StrokeKind::Inside,
                    );
                    let label = format!("{}×", fmt_factor(wp.factor));
                    let show_del = bar.width() > 56.0;
                    rc.text(
                        pos2(
                            if show_del { bar.center().x - 7.0 } else { bar.center().x },
                            bar.center().y,
                        ),
                        Align2::CENTER_CENTER,
                        label,
                        FontId::proportional(11.0),
                        col,
                    );
                    if show_del {
                        let del = Rect::from_center_size(
                            pos2(bar.right() - 9.0, bar.center().y),
                            vec2(16.0, 16.0),
                        );
                        rc.text(
                            del.center(),
                            Align2::CENTER_CENTER,
                            "×",
                            FontId::proportional(11.0),
                            theme.colors.text_2,
                        );
                        warp_del.push((del, wi));
                    }
                }
            }
            // 缩放后：节奏带底部一条迷你滚动条（显示当前视野在全片里的位置，可点可拖）
            let mut mini_zone_top = f32::INFINITY;
            if zoomed {
                mini_zone_top = retime_rect.bottom() - 8.0;
                let track = Rect::from_min_max(
                    pos2(x0, retime_rect.bottom() - 5.0),
                    pos2(x1, retime_rect.bottom() - 1.5),
                );
                rc.rect_filled(track, CornerRadius::same(1), Colors::alpha(Color32::WHITE, 16));
                let vx0 = (x0 + (view_s / dur).clamp(0.0, 1.0) * tw).clamp(x0, x1);
                let vx1 = (x0 + (view_e / dur).clamp(0.0, 1.0) * tw).clamp(x0, x1);
                rc.rect_filled(
                    Rect::from_min_max(
                        pos2(vx0, track.top()),
                        pos2(vx1.max(vx0 + 8.0).min(x1), track.bottom()),
                    ),
                    CornerRadius::same(1),
                    Colors::alpha(theme.colors.accent, 210),
                );
                let mini_hit = Rect::from_min_max(
                    pos2(x0, retime_rect.bottom() - 9.0),
                    pos2(x1, retime_rect.bottom()),
                );
                let mresp = ui.interact(
                    mini_hit,
                    ui.id().with("anim_mini_scroll"),
                    Sense::click_and_drag(),
                );
                if mresp.dragged() || mresp.clicked() {
                    if let Some(pos) = mresp.interact_pointer_pos() {
                        let span = self.anim.tl_span();
                        let l = self.anim.len();
                        let f = to_f(pos.x);
                        let rel = ((pos.x - x0) / tw).clamp(0.0, 1.0);
                        self.anim.tl_scroll =
                            (f - span * rel).clamp(0.0, (l - span).max(0.0));
                        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                    }
                }
            }
            let rresp = ui.interact(
                retime_rect,
                ui.id().with("anim_retime_hit"),
                Sense::click(),
            );
            if rresp.clicked() {
                if let Some(pos) = rresp.interact_pointer_pos() {
                    if pos.y < mini_zone_top {
                        if let Some(&(_, wi)) = warp_del.iter().find(|(r, _)| r.contains(pos)) {
                            acts.push(Act::RemoveWarp(wi));
                        }
                    }
                }
            }
        }

        // ── 缩略图悬停放大预览（前景层玻璃卡片，不抢指针）
        if let Some((f, tag, cell)) = hover_preview {
            let cur = self.anim.cur;
            let clip = &self.anim.clips[cur];
            let skel = self.anim.skeleton();
            let pose = clip.pose(f);
            let fl = if (f - f.round()).abs() < 0.05 {
                format!("{:.0}", f)
            } else {
                format!("{:.1}", f)
            };
            let mut kn = 0usize;
            for ch in 0..clip.channels.len() {
                for k in 0..clip.channels[ch].keys.len() {
                    if (clip.key_out_frame(ch, k) - f).abs() < 0.3 {
                        kn += 1;
                    }
                }
            }
            let card_w = 156.0f32;
            let card_h = 198.0f32;
            let mut px = cell.center().x - card_w * 0.5;
            px = px.clamp(area.left() + 8.0, (area.right() - card_w - 8.0).max(area.left() + 8.0));
            let py = (cell.top() - card_h - 10.0).max(6.0);
            egui::Area::new(egui::Id::new("anim_thumb_preview"))
                .order(egui::Order::Foreground)
                .fixed_pos(pos2(px, py))
                .interactable(false)
                .show(ui.ctx(), |ui| {
                    ui_kit::glass::glass_show(
                        ui,
                        theme,
                        ui_kit::glass::glass_frame(theme),
                        |ui| {
                            let (r, _) = ui.allocate_exact_size(
                                vec2(card_w - 28.0, card_h - 28.0),
                                Sense::hover(),
                            );
                            let p = ui.painter();
                            p.text(
                                pos2(r.left(), r.top()),
                                Align2::LEFT_TOP,
                                format!("F{}", fl),
                                FontId::monospace(13.0),
                                theme.colors.text_1,
                            );
                            if let Some(t) = tag {
                                p.text(
                                    pos2(r.left() + 36.0, r.top() + 2.0),
                                    Align2::LEFT_TOP,
                                    format!("◆ {}", t),
                                    FontId::proportional(12.0),
                                    theme.colors.warn,
                                );
                            }
                            let fig = Rect::from_min_max(
                                pos2(r.left(), r.top() + 22.0),
                                pos2(r.right(), r.bottom() - 18.0),
                            );
                            p.rect_filled(fig, CornerRadius::same(7), Color32::from_rgb(0x1B, 0x15, 0x10));
                            p.line_segment(
                                [
                                    pos2(fig.left() + 10.0, fig.bottom() - 4.0),
                                    pos2(fig.right() - 10.0, fig.bottom() - 4.0),
                                ],
                                Stroke::new(1.0_f32, Colors::alpha(Color32::WHITE, 28)),
                            );
                            crate::paint::figure_thumb(&p, fig.shrink(2.0), skel, &pose);
                            p.rect_stroke(
                                fig,
                                CornerRadius::same(7),
                                Stroke::new(1.0_f32, Colors::alpha(theme.colors.accent, 120)),
                                StrokeKind::Inside,
                            );
                            p.text(
                                pos2(r.left(), r.bottom()),
                                Align2::LEFT_BOTTOM,
                                format!("{} 个关键帧 · 点击跳到这一帧", kn),
                                FontId::proportional(10.0),
                                theme.colors.text_3,
                            );
                        },
                    );
                });
        }
    }

    /// 曲线编辑器带：活动通道的缓动曲线（按输出帧采样，含变速）+ 关键帧点 + 选中键的贝塞尔手柄。
    /// 画在时间轴主体内、缩略图带下方；横轴与轨道区共用同一个 `TLGeo`（缩放 / 平移自动同步）。
    fn anim_curve_band(&mut self, ui: &mut Ui, theme: &Theme, rect: Rect, geo: TLGeo, snap_on: bool) {
        let Some(ch) = self.anim.active_channel else {
            return;
        };
        let cur = self.anim.cur;
        let dur = self.anim.len().max(0.01);
        let (c_name, c_unit, c_min, c_max, kind, warps, base_len) = {
            let clip = &self.anim.clips[cur];
            let c = &clip.channels[ch];
            (c.name, c.unit, c.min, c.max, c.kind, clip.warps.clone(), clip.base_len)
        };
        let out_frames: Vec<f32> = (0..self.anim.clips[cur].channels[ch].keys.len())
            .map(|ki| self.anim.clips[cur].key_out_frame(ch, ki))
            .collect();
        let keys: Vec<anim::Key> = self.anim.clips[cur].channels[ch].keys.clone();
        let kc = kind_color(theme, kind);
        let snap_f = move |f: f32| if snap_on { f.round() } else { (f * 100.0).round() / 100.0 };

        // 背景 + 上下分隔线 + 表头
        let p = ui.painter_at(rect);
        p.rect_filled(
            Rect::from_min_max(pos2(geo.x0, rect.top()), pos2(geo.x1, rect.bottom())),
            CornerRadius::ZERO,
            Colors::alpha(Color32::WHITE, 3),
        );
        p.line_segment(
            [pos2(rect.left(), rect.top() + 0.5), pos2(rect.right(), rect.top() + 0.5)],
            Stroke::new(1.0_f32, theme.colors.line),
        );
        p.line_segment(
            [pos2(rect.left(), rect.bottom() - 0.5), pos2(rect.right(), rect.bottom() - 0.5)],
            Stroke::new(1.0_f32, theme.colors.line),
        );
        p.text(
            pos2(rect.left() + 12.0, rect.top() + 16.0),
            Align2::LEFT_CENTER,
            "曲线编辑器",
            FontId::proportional(11.0),
            theme.colors.text_1,
        );
        p.rect_filled(
            Rect::from_center_size(pos2(rect.left() + 16.0, rect.top() + 35.0), vec2(6.0, 6.0)),
            CornerRadius::same(2),
            kc,
        );
        p.text(
            pos2(rect.left() + 24.0, rect.top() + 35.0),
            Align2::LEFT_CENTER,
            c_name,
            FontId::proportional(10.5),
            theme.colors.text_2,
        );
        p.text(
            pos2(rect.left() + 12.0, rect.top() + 54.0),
            Align2::LEFT_CENTER,
            "拖圆点 改值 / 改帧",
            FontId::proportional(9.0),
            theme.colors.text_3,
        );
        p.text(
            pos2(rect.left() + 12.0, rect.top() + 68.0),
            Align2::LEFT_CENTER,
            "选中 Smooth 键拖手柄",
            FontId::proportional(9.0),
            theme.colors.text_3,
        );
        // 「叠加」chip：固定 / 取消固定当前通道（切到别的通道后它仍以淡色留在曲线带里）
        let pinned_now = self.anim.curve_pins[ch];
        let pin_rect = Rect::from_min_size(pos2(rect.left() + 72.0, rect.top() + 8.0), vec2(40.0, 17.0));
        let pin_resp = ui
            .interact(pin_rect, ui.id().with("anim_curve_pin_hit"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(
                "曲线带叠加：固定当前通道后，切到别的通道它仍以淡色曲线留在带里（叠加对比）\n每条曲线各自按自身值域取景 · 图例在绘图区左上角\n右键左侧任意通道行也能固定 / 取消固定",
            );
        {
            let fill = if pinned_now {
                Colors::alpha(theme.colors.accent, if pin_resp.hovered() { 56 } else { 34 })
            } else if pin_resp.hovered() {
                theme.colors.bg_hover
            } else {
                Colors::alpha(theme.colors.bg_raised, 150)
            };
            let stroke = if pinned_now {
                theme.colors.accent
            } else {
                theme.colors.line
            };
            p.rect_filled(pin_rect, CornerRadius::same(5), fill);
            p.rect_stroke(
                pin_rect,
                CornerRadius::same(5),
                Stroke::new(1.0_f32, stroke),
                StrokeKind::Inside,
            );
            p.text(
                pin_rect.center(),
                Align2::CENTER_CENTER,
                "叠加",
                FontId::proportional(10.0),
                if pinned_now { theme.colors.accent } else { theme.colors.text_2 },
            );
        }
        if pin_resp.clicked() {
            // 走统一动作：带 Toast + 自动展开曲线带（右键菜单同一条路径）
            self.apply_anim_act(Act::PinCurve(ch));
        }

        let plot = Rect::from_min_max(
            pos2(geo.x0 + 2.0, rect.top() + 8.0),
            pos2(geo.x1 - 2.0, rect.bottom() - 8.0),
        );
        if plot.height() < 24.0 || plot.width() < 40.0 {
            return;
        }
        // 纵轴：按该通道关键帧的值域自动取景（带 15% 余量，限制在通道定义域内），
        // 否则像「根高度 Y」40..140cm 的固定刻度里，88→94→90 的起伏只有几像素，看不出曲线在弯。
        let (auto_lo, auto_hi) = curve_auto_range(&keys, c_min, c_max);
        // 拖关键帧点时用按下瞬间冻结的范围，否则「值变 → 纵轴重新取景 → val_at 又变」会正反馈
        let (lo, hi) = match &self.anim.curve_drag {
            Some(cd) if cd.ch == ch => (cd.lo, cd.hi),
            _ => (auto_lo, auto_hi),
        };
        let vy = |v: f32| plot.bottom() - ((v - lo) / (hi - lo)).clamp(-0.15, 1.15) * plot.height();
        let val_at = |y: f32| lo + (plot.bottom() - y) / plot.height() * (hi - lo);
        let pc = ui.painter_at(Rect::from_min_max(
            pos2(geo.x0, rect.top() + 1.0),
            pos2(geo.x1, rect.bottom() - 1.0),
        ));

        // 网格（0 / 50% / 100%）+ 上下限读数
        for frac in [0.0f32, 0.5, 1.0] {
            let y = plot.bottom() - frac * plot.height();
            pc.line_segment(
                [pos2(plot.left(), y), pos2(plot.right(), y)],
                Stroke::new(
                    1.0_f32,
                    Colors::alpha(Color32::WHITE, if frac == 0.5 { 10 } else { 16 }),
                ),
            );
        }
        let fmt_v = |v: f32| -> String {
            if (hi - lo) <= 30.0 {
                format!("{:.1}{}", v, c_unit)
            } else {
                format!("{:.0}{}", v, c_unit)
            }
        };
        pc.text(
            pos2(plot.right() - 5.0, plot.top() + 2.0),
            Align2::RIGHT_TOP,
            fmt_v(hi),
            FontId::monospace(8.5),
            Colors::alpha(theme.colors.text_3, 150),
        );
        pc.text(
            pos2(plot.right() - 5.0, plot.bottom() - 2.0),
            Align2::RIGHT_BOTTOM,
            fmt_v(lo),
            FontId::monospace(8.5),
            Colors::alpha(theme.colors.text_3, 150),
        );

        // ── 多通道叠加：被固定的其它通道画成淡色曲线（各自按自身值域取景，不参与拖动 / 命中）
        {
            let clip = &self.anim.clips[cur];
            for c2 in 0..clip.channels.len() {
                if c2 == ch || !self.anim.curve_pins[c2] {
                    continue;
                }
                let c2c = &clip.channels[c2];
                let (gl, gh) = curve_auto_range(&c2c.keys, c2c.min, c2c.max);
                let gcol = kind_color(theme, c2c.kind);
                let gvy = |v: f32| {
                    plot.bottom() - ((v - gl) / (gh - gl)).clamp(-0.15, 1.15) * plot.height()
                };
                let mut pts: Vec<Pos2> = Vec::new();
                let mut x = plot.left();
                while x <= plot.right() + 0.5 {
                    let f = geo.f(x).clamp(0.0, dur);
                    pts.push(pos2(x, gvy(clip.sample(c2, f))));
                    x += 2.0;
                }
                if pts.len() >= 2 {
                    pc.add(Shape::line(pts, Stroke::new(1.35_f32, Colors::alpha(gcol, 125))));
                }
                for ki in 0..c2c.keys.len() {
                    let gx = geo.x(clip.key_out_frame(c2, ki));
                    if gx < geo.x0 - 6.0 || gx > geo.x1 + 6.0 {
                        continue;
                    }
                    pc.circle_filled(pos2(gx, gvy(c2c.keys[ki].value)), 2.4, Colors::alpha(gcol, 150));
                }
            }
        }

        // 曲线（按输出帧采样 → 变速后的时间轴也对得上）
        {
            let clip = &self.anim.clips[cur];
            let mut pts: Vec<Pos2> = Vec::new();
            let mut x = plot.left();
            while x <= plot.right() + 0.5 {
                let f = geo.f(x).clamp(0.0, dur);
                pts.push(pos2(x, vy(clip.sample(ch, f))));
                x += 2.0;
            }
            if pts.len() >= 2 {
                pc.add(Shape::line(pts, Stroke::new(1.8_f32, kc)));
            }
        }

        // 叠加图例（绘图区左上角）：所有被固定的通道，当前通道加「（当前）」
        {
            let mut lx = plot.left() + 6.0;
            let ly = plot.top() + 10.0;
            for c2 in 0..self.anim.clips[cur].channels.len() {
                if !self.anim.curve_pins[c2] {
                    continue;
                }
                let c2c = &self.anim.clips[cur].channels[c2];
                let col = kind_color(theme, c2c.kind);
                let label = if c2 == ch {
                    format!("{}（当前）", c2c.name)
                } else {
                    c2c.name.to_string()
                };
                let w = 12.0 + label.chars().count() as f32 * 8.8;
                if lx + w > plot.right() - 54.0 {
                    break;
                }
                pc.circle_filled(
                    pos2(lx + 3.0, ly),
                    3.0,
                    if c2 == ch { col } else { Colors::alpha(col, 180) },
                );
                pc.text(
                    pos2(lx + 9.0, ly),
                    Align2::LEFT_CENTER,
                    label,
                    FontId::proportional(9.0),
                    Colors::alpha(theme.colors.text_2, 210),
                );
                lx += w + 8.0;
            }
        }

        // 入出点 / 播放头竖线（曲线带里也给一条淡的参照）
        {
            let xi = geo.x(self.anim.in_f);
            let xo = geo.x(self.anim.out_f);
            for x in [xi, xo] {
                if x >= geo.x0 && x <= geo.x1 {
                    pc.line_segment(
                        [pos2(x, rect.top() + 2.0), pos2(x, rect.bottom() - 2.0)],
                        Stroke::new(1.0_f32, Colors::alpha(theme.colors.accent, 70)),
                    );
                }
            }
            let xp = geo.x(self.anim.time);
            if xp >= geo.x0 && xp <= geo.x1 {
                pc.line_segment(
                    [pos2(xp, rect.top() + 2.0), pos2(xp, rect.bottom() - 2.0)],
                    Stroke::new(1.2_f32, Colors::alpha(theme.colors.accent, 170)),
                );
            }
        }

        // 选中且 Smooth 的键：贝塞尔手柄（出手柄→下一键；入手柄→上一键）
        let mut handle_hits: Vec<(Rect, usize, u8)> = Vec::new();
        for ki in 0..keys.len() {
            let k = &keys[ki];
            let x = geo.x(out_frames[ki]);
            if x < geo.x0 - 12.0 || x > geo.x1 + 12.0 {
                continue;
            }
            if !(k.selected && k.interp == Interp::Smooth) {
                continue;
            }
            let center = pos2(x, vy(k.value));
            if ki + 1 < keys.len() {
                let df_out = out_frames[ki + 1] - out_frames[ki];
                // 第八轮 D：手柄值分量是值空间绝对偏移 → dv=0 的水平段也能拉弯
                let hp = pos2(
                    geo.x(out_frames[ki] + k.out_h[0] * df_out),
                    vy(k.value + k.out_h[1]),
                );
                pc.line_segment([center, hp], Stroke::new(1.0_f32, Colors::alpha(kc, 160)));
                pc.circle_stroke(hp, 3.6, Stroke::new(2.0_f32, kc));
                pc.circle_filled(hp, 3.2, theme.colors.bg_panel_bottom);
                handle_hits.push((Rect::from_center_size(hp, vec2(15.0, 15.0)), ki, 0));
            }
            if ki > 0 {
                let df_out = out_frames[ki] - out_frames[ki - 1];
                let hp = pos2(
                    geo.x(out_frames[ki] - k.in_h[0] * df_out),
                    vy(k.value - k.in_h[1]),
                );
                pc.line_segment([center, hp], Stroke::new(1.0_f32, Colors::alpha(kc, 160)));
                pc.circle_stroke(hp, 3.6, Stroke::new(2.0_f32, kc));
                pc.circle_filled(hp, 3.2, theme.colors.bg_panel_bottom);
                handle_hits.push((Rect::from_center_size(hp, vec2(15.0, 15.0)), ki, 1));
            }
        }

        // 关键帧点
        let mut key_hits: Vec<(Rect, usize)> = Vec::new();
        for ki in 0..keys.len() {
            let k = &keys[ki];
            let x = geo.x(out_frames[ki]);
            if x < geo.x0 - 8.0 || x > geo.x1 + 8.0 {
                continue;
            }
            let center = pos2(x, vy(k.value));
            if k.selected {
                w::radial_glow(&pc, center, 14.0, Colors::alpha(kc, 95));
            }
            let r = if k.selected { 5.4 } else { 4.4 };
            pc.circle_filled(center, r, kc);
            pc.circle_stroke(
                center,
                r,
                Stroke::new(
                    1.2_f32,
                    if k.selected {
                        Color32::WHITE
                    } else {
                        Colors::alpha(Color32::BLACK, 170)
                    },
                ),
            );
            key_hits.push((Rect::from_center_size(center, vec2(16.0, 16.0)), ki));
        }

        // 交互：拖手柄 / 拖关键帧点（同时改帧和值）/ 点选 / 点空白定位播放头
        let multi = ui.input(|i| i.modifiers.ctrl || i.modifiers.shift || i.modifiers.command);
        // 交互区只从 x0 开始：左侧表头里的「叠加」chip 是独立按钮，别被曲线带的整块命中区盖住
        // （踩坑：后注册的 anim_curve_hit 覆盖整个 rect，把先注册的 chip 悬停 / 点击全吞了）
        let hit_rect = Rect::from_min_max(
            pos2(geo.x0 - 2.0, rect.top()),
            pos2(rect.right(), rect.bottom()),
        );
        let resp = ui.interact(hit_rect, ui.id().with("anim_curve_hit"), Sense::click_and_drag());
        let ptr = resp.interact_pointer_pos();
        if resp.drag_started() {
            let press = ui.input(|i| i.pointer.press_origin()).or(ptr);
            if let Some(pp) = press {
                if let Some(&(_, hki, side)) = handle_hits.iter().find(|(r, _, _)| r.contains(pp)) {
                    self.anim.snapshot();
                    self.anim.ease_drag = Some(anim::EaseDrag {
                        ch,
                        key: hki,
                        side,
                        moved: false,
                    });
                } else if let Some(&(_, ki)) = key_hits.iter().find(|(r, _)| r.contains(pp)) {
                    self.anim.snapshot();
                    {
                        let clip = &mut self.anim.clips[cur];
                        if !multi || !clip.channels[ch].keys[ki].selected {
                            clip.clear_selection();
                        }
                        clip.channels[ch].keys[ki].selected = true;
                    }
                    let orig = &self.anim.clips[cur].channels[ch].keys[ki];
                    let press_f = geo.f(pp.x).clamp(0.0, dur);
                    self.anim.curve_drag = Some(anim::CurveDrag {
                        ch,
                        key: ki,
                        press_src: anim::inv_map(press_f, &warps, base_len),
                        press_val: val_at(pp.y),
                        orig_src: orig.frame,
                        orig_value: orig.value,
                        lo,
                        hi,
                        moved: false,
                    });
                }
            }
        }
        if resp.dragged() {
            if let Some(p2) = ptr {
                if let Some(mut ed) = self.anim.ease_drag.take() {
                    // 第八轮 D：帧分量按 Δ帧 取比例；值分量 = 值空间绝对偏移（相对本键值，不再除以 Δ值）
                    let frames: Vec<f32> = out_frames.clone();
                    let cur_f = geo.f(p2.x).clamp(0.0, dur);
                    let val = val_at(p2.y);
                    let lim = (hi - lo) * 0.75;
                    let clip = &mut self.anim.clips[cur];
                    let ks = &mut clip.channels[ch].keys;
                    if ed.side == 0 && ed.key + 1 < ks.len() {
                        let (af, bf) = (frames[ed.key], frames[ed.key + 1]);
                        let df = bf - af;
                        let dx = if df.abs() > 1e-4 {
                            ((cur_f - af) / df).clamp(0.0, 1.0)
                        } else {
                            anim::HANDLE_DEFAULT[0]
                        };
                        let key_v = ks[ed.key].value;
                        let dy = (val - key_v).clamp(-lim, lim);
                        let k = &mut ks[ed.key];
                        if (k.out_h[0] - dx).abs() > 1e-3 || (k.out_h[1] - dy).abs() > 1e-3 {
                            ed.moved = true;
                        }
                        k.out_h = [dx, dy];
                        k.interp = Interp::Smooth;
                    } else if ed.side == 1 && ed.key > 0 && ed.key < ks.len() {
                        let (af, bf) = (frames[ed.key - 1], frames[ed.key]);
                        let df = bf - af;
                        let dx = if df.abs() > 1e-4 {
                            ((bf - cur_f) / df).clamp(0.0, 1.0)
                        } else {
                            anim::HANDLE_DEFAULT[0]
                        };
                        let key_v = ks[ed.key].value;
                        let dy = (key_v - val).clamp(-lim, lim);
                        let k = &mut ks[ed.key];
                        if (k.in_h[0] - dx).abs() > 1e-3 || (k.in_h[1] - dy).abs() > 1e-3 {
                            ed.moved = true;
                        }
                        k.in_h = [dx, dy];
                        k.interp = Interp::Smooth;
                    }
                    self.anim.ease_drag = Some(ed);
                }
                if let Some(mut cd) = self.anim.curve_drag.take() {
                    let cur_f = geo.f(p2.x).clamp(0.0, dur);
                    let now_src = anim::inv_map(cur_f, &warps, base_len);
                    let mut nf = cd.orig_src + (now_src - cd.press_src);
                    nf = if snap_on {
                        nf.round()
                    } else {
                        (nf * 100.0).round() / 100.0
                    };
                    nf = nf.clamp(0.0, base_len);
                    let nv = ((cd.orig_value + (val_at(p2.y) - cd.press_val)) * 100.0).round()
                        / 100.0;
                    let nv = nv.clamp(lo, hi);
                    let clip = &mut self.anim.clips[cur];
                    if let Some(k) = clip.channels[ch].keys.get_mut(cd.key) {
                        if (k.frame - nf).abs() > 1e-4 {
                            k.frame = nf;
                            cd.moved = true;
                        }
                        if (k.value - nv).abs() > 1e-4 {
                            k.value = nv;
                            cd.moved = true;
                        }
                    }
                    self.anim.curve_drag = Some(cd);
                }
            }
        }
        if resp.drag_stopped() {
            if let Some(cd) = self.anim.curve_drag.take() {
                if cd.moved {
                    self.anim.clips[cur].sort_all();
                } else {
                    self.anim.undo_stack.pop();
                }
            }
            if let Some(ed) = self.anim.ease_drag.take() {
                if !ed.moved {
                    self.anim.undo_stack.pop();
                }
                self.anim.clips[cur].sort_all();
            }
        }
        if resp.clicked() {
            if let Some(p2) = ptr {
                if let Some(&(_, ki)) = key_hits.iter().find(|(r, _)| r.contains(p2)) {
                    let clip = &mut self.anim.clips[cur];
                    if !multi {
                        clip.clear_selection();
                    }
                    let k = &mut clip.channels[ch].keys[ki];
                    k.selected = if multi { !k.selected } else { true };
                    self.anim.active_channel = Some(ch);
                } else if p2.y >= rect.top() && p2.y <= rect.bottom() {
                    self.anim.playing = false;
                    self.anim.time = snap_f(geo.f(p2.x).clamp(0.0, dur));
                }
            }
        }
        // 双击空白（不落在关键帧 / 手柄上）→ 回到全片铺满（同刻度尺双击）
        if resp.double_clicked() && !multi {
            if let Some(p2) = ptr {
                let on_key = key_hits.iter().any(|(r, _)| r.contains(p2))
                    || handle_hits.iter().any(|(r, _, _)| r.contains(p2))
                    || pin_rect.contains(p2);
                if !on_key {
                    self.anim.tl_fit();
                }
            }
        }
    }
}

fn draw_key_shape(p: &egui::Painter, c: Pos2, s: f32, kind: Kind, col: Color32, selected: bool) {
    match kind {
        Kind::Event => {
            // 事件：方块
            let r = Rect::from_center_size(c, vec2(s * 1.7, s * 1.7));
            p.rect_filled(r, CornerRadius::same(1), col);
            if selected {
                p.rect_stroke(
                    r.expand(1.6),
                    CornerRadius::same(2),
                    Stroke::new(1.5_f32, Color32::WHITE),
                    StrokeKind::Outside,
                );
            }
        }
        Kind::Fx => {
            // 特效：圆点
            p.circle_filled(c, s, col);
            if selected {
                p.circle_stroke(c, s + 2.0, Stroke::new(1.5_f32, Color32::WHITE));
            }
        }
        _ => {
            // 位移 / 旋转 / 缩放：菱形
            let pts = vec![
                pos2(c.x, c.y - s),
                pos2(c.x + s, c.y),
                pos2(c.x, c.y + s),
                pos2(c.x - s, c.y),
            ];
            p.add(Shape::convex_polygon(pts, col, Stroke::NONE));
            if selected {
                let r = s + 2.0;
                p.add(Shape::closed_line(
                    vec![
                        pos2(c.x, c.y - r),
                        pos2(c.x + r, c.y),
                        pos2(c.x, c.y + r),
                        pos2(c.x - r, c.y),
                    ],
                    Stroke::new(1.5_f32, Color32::WHITE),
                ));
            }
        }
    }
}
