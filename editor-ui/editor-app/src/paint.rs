//! 视口占位绘制：场景视口与特效预览视口。
//! 这些图形都是 egui painter 画的占位画面；接上 wgpu 离屏纹理后，
//! 只要把 `scene_viewport` / `vfx_viewport` 换成 register_native_texture 的图片即可，
//! 外面的面板、悬浮工具条、状态描边全部不用动。

use eframe::egui::{
    pos2, vec2, Align2, Color32, CornerRadius, FontId, Painter, Pos2, Rect, Shape, Stroke,
    StrokeKind, Vec2,
};
use ui_kit::theme::Theme;
use ui_kit::widgets as w;

/// 场景视口：径向渐变暗场 + 透视地面网格 + 等距方块 + Gizmo + 运行态描边。
pub fn scene_viewport(painter: &Painter, rect: Rect, theme: &Theme, running: bool, snap: bool) {
    // 1 · 背景：不是纯黑，带一点暖灰的渐变（第十三轮：去蓝）
    ui_kit::widgets::vgradient(
        painter,
        rect,
        Color32::from_rgb(0x1C, 0x17, 0x12),
        Color32::from_rgb(0x0C, 0x0A, 0x08),
    );

    // 2 · 主光晕（左上）
    let light = pos2(rect.left() + rect.width() * 0.22, rect.top() + rect.height() * 0.20);
    let gl = (rect.height() / 560.0).clamp(0.6, 1.5);
    w::radial_glow(
        painter,
        light,
        270.0 * gl,
        Color32::from_rgba_unmultiplied(255, 186, 104, 46),
    );
    w::radial_glow(
        painter,
        light,
        120.0 * gl,
        Color32::from_rgba_unmultiplied(255, 208, 140, 44),
    );

    // 3 · 地平线 + 地面透视网格
    let hz = rect.top() + rect.height() * 0.46;
    let vp = pos2(rect.center().x, hz);
    let gc = Color32::from_rgba_unmultiplied(255, 255, 255, 13);
    for i in -12..=12 {
        let xb = rect.center().x + i as f32 * rect.width() / 10.0;
        painter.line_segment([vp, pos2(xb, rect.bottom())], Stroke::new(1.0_f32, gc));
    }
    for i in 1..=12 {
        let f = i as f32 / 12.0;
        let y = hz + f * f * (rect.bottom() - hz);
        painter.line_segment(
            [pos2(rect.left(), y), pos2(rect.right(), y)],
            Stroke::new(1.0_f32, gc),
        );
    }
    painter.line_segment(
        [pos2(rect.left(), hz), pos2(rect.right(), hz)],
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 22)),
    );

    // 4 · 选中的方块（等距立方体）
    let s = (rect.height() * 0.10).clamp(34.0, 78.0);
    let c = pos2(rect.center().x, hz + rect.height() * 0.13);
    let top = pos2(c.x, c.y - s * 1.15);
    let lt = pos2(c.x - s, c.y - s * 0.62);
    let rt = pos2(c.x + s, c.y - s * 0.62);
    let mid = pos2(c.x, c.y - s * 0.10);
    let lb = pos2(c.x - s, c.y + s * 0.42);
    let rb = pos2(c.x + s, c.y + s * 0.42);
    let bot = pos2(c.x, c.y + s * 0.95);

    // 地面投影
    painter.add(Shape::ellipse_filled(
        pos2(c.x, bot.y + s * 0.10),
        vec2(s * 1.25, s * 0.28),
        Color32::from_rgba_unmultiplied(0, 0, 0, 95),
    ));

    let edge = Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 26));
    painter.add(Shape::convex_polygon(
        vec![top, rt, mid, lt],
        Color32::from_rgb(0x4A, 0x3E, 0x32),
        edge,
    ));
    painter.add(Shape::convex_polygon(
        vec![lt, mid, bot, lb],
        Color32::from_rgb(0x32, 0x2A, 0x22),
        edge,
    ));
    painter.add(Shape::convex_polygon(
        vec![mid, rt, rb, bot],
        Color32::from_rgb(0x3B, 0x33, 0x28),
        edge,
    ));

    // 选中轮廓（accent）
    painter.add(Shape::closed_line(
        vec![top, rt, rb, bot, lb, lt],
        Stroke::new(1.5_f32, theme.colors.accent),
    ));

    // 5 · Gizmo：X 红 / Y 绿 / Z 蓝（行业标准轴色）
    gizmo_axis(painter, mid, vec2(s * 0.95, s * 0.55), Color32::from_rgb(0xF8, 0x71, 0x71), "X");
    gizmo_axis(painter, mid, vec2(0.0, -s * 0.95), Color32::from_rgb(0x4A, 0xDE, 0x80), "Y");
    gizmo_axis(painter, mid, vec2(-s * 0.95, s * 0.55), Color32::from_rgb(0x6E, 0xA8, 0xFF), "Z");

    if snap {
        // 吸附时给方块加一个四角小括号，暗示网格吸附
        let br = s * 1.45;
        let bc = pos2(c.x, c.y);
        let l = 10.0;
        let col = Stroke::new(1.5_f32, theme.colors.accent);
        for (dx, dy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
            let p = pos2(bc.x + dx * br, bc.y + dy * br * 0.8);
            painter.line_segment([p, pos2(p.x - dx * l, p.y)], col);
            painter.line_segment([p, pos2(p.x, p.y - dy * l)], col);
        }
    }

    // 6 · 运行态：四周 2px 状态描边 + 顶部「运行中」胶囊
    if running {
        painter.rect_stroke(
            rect.shrink(1.5),
            CornerRadius::ZERO,
            Stroke::new(2.0_f32, theme.colors.running),
            StrokeKind::Inside,
        );
        // 移到工具条下面一行，窄窗口时不会和右上角悬浮工具条撞在一起
        let pill = Rect::from_center_size(pos2(rect.center().x, rect.top() + 60.0), vec2(224.0, 24.0));
        painter.rect_filled(pill, CornerRadius::same(12), Color32::from_rgb(0x0D, 0x28, 0x1B));
        painter.rect_stroke(
            pill,
            CornerRadius::same(12),
            Stroke::new(1.0_f32, theme.colors.running),
            StrokeKind::Inside,
        );
        painter.text(
            pill.center(),
            Align2::CENTER_CENTER,
            "● 运行中 · 停止后场景原样恢复",
            FontId::proportional(11.0),
            theme.colors.running,
        );
    }
}

fn gizmo_axis(p: &Painter, o: Pos2, v: Vec2, col: Color32, name: &str) {
    let tip = o + v;
    p.line_segment([o, tip], Stroke::new(2.0_f32, col));
    p.circle_filled(tip, 4.5, col);
    p.text(
        tip + v.normalized() * 13.0,
        Align2::CENTER_CENTER,
        name,
        FontId::proportional(10.0),
        col,
    );
}

/// 特效渲染已拆到独立模块（程序化贴图 / 批量精灵 / 分层配方），这里保留对外导出与兼容接口。
#[allow(unused_imports)]
pub use crate::vfx_render::{
    all_layers, clamp_floor_delay, clamp_floor_fx, clamp_floor_power, clamp_floor_radius,
    clip_fade_weight_2, clip_fade_weight_c, curve_progress, fade_curve_progress, grade_color,
    hsv_to_rgb, key_frame_value, layer_def, layers_of, rgb_to_hsv, vfx_thumb, vfx_viewport_clips,
    Keyframe, RenderClip, VfxParams, BLEND_NAMES, DEFAULT_FLOOR_RADIUS, DEFAULT_HI, FLOOR_FX_NAMES,
    TRACK_NAMES,
};

// ══════════════════════════════════════════════════════════════════
// 第九轮：动画工作区 · 3D 舞台
//   轨道相机透视投影 → 地面网格 → 地面投影阴影 → 按深度排序的立体骨架
//   → 3D 轨迹 / 3D 洋葱皮 / 刀光轨迹带 / 命中环 → 右下角相机坐标轴
//   坐标系：X 右、Y 上、Z 前（角色静止面朝 +Z）；单位 cm，地面 y = 0。
// ══════════════════════════════════════════════════════════════════

use crate::anim::{self, Cam};
use crate::rig3d::{mv, v3, V3, AX, FWD, UP};
use crate::skeleton::{self, FxDef, FxKind, Shape as SShape, SkelPose, Skeleton, Tint};

/// 竖直视场角 30°（水平视场随视口宽高比）
const FOV_Y: f32 = 0.523_598_8;
/// 缩略图固定用和舞台默认视角同一只 3/4 镜头（缩略图和舞台不会「两个角度」）
const THUMB_CAM: Cam = Cam {
    yaw: -0.62,
    pitch: 0.24,
    dist: 470.0,
};
/// 假想主光源方向（盒子各面的明暗 / 轮盘胎面的明暗）
const LIGHT: V3 = v3(-0.35, 0.8, 0.45);

#[derive(Clone, Copy)]
struct View {
    eye: V3,
    r: V3,
    u: V3,
    f: V3,
    fpx: f32,
    cx: f32,
    cy: f32,
    dist: f32,
}

impl View {
    /// `target_y` = 镜头注视高度（人形 92、载具 40，来自 `Skeleton::view_y`）
    fn new(rect: Rect, cam: Cam, target_y: f32) -> View {
        let mut cam = cam;
        cam.clamp();
        let target = v3(0.0, target_y, 0.0);
        let (sy, cyaw) = cam.yaw.sin_cos();
        let (sp, cp) = cam.pitch.sin_cos();
        let dir = v3(sy * cp, sp, cyaw * cp); // 目标 → 相机
        let eye = target.add(dir.mul(cam.dist));
        let f = dir.mul(-1.0).norm();
        let r = f.cross(v3(0.0, 1.0, 0.0)).norm();
        let u = r.cross(f).norm();
        View {
            eye,
            r,
            u,
            f,
            fpx: rect.height() / (2.0 * (FOV_Y * 0.5).tan()),
            cx: rect.center().x,
            cy: rect.top() + rect.height() * 0.555,
            dist: cam.dist,
        }
    }

    /// 世界点 → (屏幕坐标, 相机深度 zc；越大越远)
    fn pt(&self, p: V3) -> (Pos2, f32) {
        let rel = p.sub(self.eye);
        let z = rel.dot(self.f).max(1.0);
        (
            pos2(
                self.cx + rel.dot(self.r) * self.fpx / z,
                self.cy - rel.dot(self.u) * self.fpx / z,
            ),
            z,
        )
    }

    /// 深度 z 处每 cm 对应多少屏幕像素
    fn ppm(&self, z: f32) -> f32 {
        self.fpx / z.max(1.0)
    }
}

#[derive(Clone, Copy)]
struct Pal3 {
    limb: Color32,
    torso: Color32,
    /// 铜色强调件（四臂魔像的副臂）
    accent: Color32,
    /// 深色枪铁（载具炮塔 / 轮盘 / 附件）
    dark: Color32,
    head: Color32,
    visor: Color32,
    joint: Color32,
    blade: Color32,
    /// 剑脊高光（alpha = 0 时不画；幽灵曲线 / 洋葱皮没有高光）
    ridge: Color32,
    gold: Color32,
    /// 高光强度：主体 1.0、缩略图 0.85、幽灵 0
    hi: f32,
}

fn pal_main() -> Pal3 {
    Pal3 {
        limb: Color32::from_rgb(0xB8, 0xA4, 0x8A),
        torso: Color32::from_rgb(0x9C, 0x88, 0x70),
        accent: Color32::from_rgb(0xE0, 0x9A, 0x5E),
        dark: Color32::from_rgb(0x68, 0x59, 0x49),
        head: Color32::from_rgb(0xD2, 0xBF, 0xA4),
        visor: Color32::from_rgb(0xFF, 0xF1, 0xD6),
        joint: Color32::from_rgb(0xE6, 0xD8, 0xC2),
        blade: Color32::from_rgb(0xF5, 0xEE, 0xDF),
        ridge: Color32::from_rgba_unmultiplied(255, 255, 255, 150),
        gold: Color32::from_rgb(0xCF, 0xAE, 0x70),
        hi: 1.0,
    }
}

fn pal_thumb() -> Pal3 {
    // 小尺寸下比舞台亮一档，深色卡片上剪影才清楚
    Pal3 {
        limb: Color32::from_rgb(0xD6, 0xC0, 0xA2),
        torso: Color32::from_rgb(0xB8, 0xA2, 0x86),
        accent: Color32::from_rgb(0xF2, 0xB4, 0x7C),
        dark: Color32::from_rgb(0x8A, 0x77, 0x62),
        head: Color32::from_rgb(0xEA, 0xD8, 0xBC),
        visor: Color32::from_rgb(0xFF, 0xF7, 0xE6),
        joint: Color32::from_rgb(0xF4, 0xE8, 0xD2),
        blade: Color32::from_rgb(0xFC, 0xF6, 0xE9),
        ridge: Color32::from_rgba_unmultiplied(255, 255, 255, 120),
        gold: Color32::from_rgb(0xE2, 0xBE, 0x7E),
        hi: 0.85,
    }
}

fn pal_ghost(col: Color32, a: u8) -> Pal3 {
    let c = Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), a);
    let z = Color32::from_rgba_unmultiplied(0, 0, 0, 0);
    Pal3 {
        limb: c,
        torso: c,
        accent: c,
        dark: c,
        head: c,
        visor: c,
        joint: c,
        blade: c,
        ridge: z,
        gold: c,
        hi: 0.0,
    }
}

fn tint_of(pal: &Pal3, t: Tint) -> Color32 {
    match t {
        Tint::Torso => pal.torso,
        Tint::Limb => pal.limb,
        Tint::Accent => pal.accent,
        Tint::Head => pal.head,
        Tint::Joint => pal.joint,
        Tint::Gold => pal.gold,
        Tint::Blade => pal.blade,
        Tint::Dark => pal.dark,
    }
}

/// 深度雾：近处亮一点、远处暗一点（配合透视把纵深拉开）
fn shade_depth(col: Color32, z: f32, dist: f32) -> Color32 {
    if col.a() == 0 {
        return col;
    }
    let t = ((z - (dist - 140.0)) / 300.0).clamp(0.0, 1.0);
    let k = 1.06 - 0.40 * t;
    let f = |v: u8| (v as f32 * k).min(255.0) as u8;
    Color32::from_rgba_unmultiplied(f(col.r()), f(col.g()), f(col.b()), col.a())
}

fn lighten(c: Color32, t: f32) -> Color32 {
    let f = |v: u8| (v as f32 + (255.0 - v as f32) * t).min(255.0) as u8;
    Color32::from_rgba_unmultiplied(f(c.r()), f(c.g()), f(c.b()), c.a())
}

fn scale_col(c: Color32, k: f32) -> Color32 {
    let f = |v: u8| (v as f32 * k).clamp(0.0, 255.0) as u8;
    Color32::from_rgba_unmultiplied(f(c.r()), f(c.g()), f(c.b()), c.a())
}

enum Prim {
    /// 胶囊肢体：世界线段 a→b、粗细 w cm、颜色；hi = 高光强度
    Seg {
        a: V3,
        b: V3,
        w: f32,
        col: Color32,
        hi: f32,
    },
    /// 球关节
    Dot {
        p: V3,
        r: f32,
        col: Color32,
        hi: f32,
    },
    /// 世界空间多边形（剑身、盒子面、轮盘、刀光带）
    Poly { pts: Vec<V3>, col: Color32 },
}

/// 收集所有待画图元，各自带一个相机深度，最后从远到近画（画家算法）。
struct Parts {
    list: Vec<(f32, Prim)>,
}

impl Parts {
    fn new() -> Self {
        Parts { list: Vec::new() }
    }
    fn push(&mut self, view: &View, depth_at: V3, prim: Prim) {
        self.list.push((view.pt(depth_at).1, prim));
    }
}

/// 通用骨架发射器：只认 `Skeleton` 的骨头数据（粗细 / 球 / 面罩 / 形状 / 配色），不认识具体是哪副骨架。
fn emit_skel(view: &View, skel: &Skeleton, sp: &SkelPose, pal: &Pal3, parts: &mut Parts) {
    let h = |v: f32| v * pal.hi;
    let seg = |parts: &mut Parts, a: V3, b: V3, w: f32, col: Color32, hi: f32| {
        parts.push(
            view,
            a.lerp(b, 0.5),
            Prim::Seg {
                a,
                b,
                w,
                col,
                hi: h(hi),
            },
        );
    };
    let dot = |parts: &mut Parts, p: V3, r: f32, col: Color32, hi: f32| {
        parts.push(
            view,
            p,
            Prim::Dot {
                p,
                r,
                col,
                hi: h(hi),
            },
        );
    };
    for (i, b) in skel.bones.iter().enumerate() {
        let bp = &sp.bones[i];
        let col = tint_of(pal, b.tint);
        // 胶囊骨段
        if b.capsule_w > 0.0 {
            seg(parts, bp.joint, bp.tip, b.capsule_w, col, 1.0);
        }
        // 关节球 / 末端点球
        if b.ball > 0.0 {
            let p = if b.ball_at_tip { bp.tip } else { bp.joint };
            let hi = if b.ball_at_tip { 0.8 } else { 0.6 };
            dot(parts, p, b.ball, tint_of(pal, b.ball_tint), hi);
        }
        // 发光面罩横缝（绑在头的旋转上）
        if b.visor {
            let face = bp.joint.add(mv(bp.rot, FWD).mul(11.5));
            let face_w = mv(bp.rot, AX).mul(5.0);
            seg(parts, face.sub(face_w), face.add(face_w), 6.2, pal.visor, 1.0);
        }
        match b.shape {
            SShape::None => {}
            SShape::Blade { half_w } => emit_blade(view, bp, b.len, half_w, col, pal, parts),
            SShape::Box { w, h: hh, d, z0 } => emit_box(view, bp, w, hh, d, z0, col, pal, parts),
            SShape::Wheel { r, w } => emit_wheel(view, bp, r, w, col, pal, parts),
        }
    }
}

/// 刀片：三角剑身（根部在关节前 6cm、尖端在 关节 + 方向 × len）+ 剑脊高光 + 护手 + 柄 + 柄头。
fn emit_blade(
    view: &View,
    bp: &crate::skeleton::BonePose,
    len: f32,
    half_w: f32,
    col: Color32,
    pal: &Pal3,
    parts: &mut Parts,
) {
    let h = |v: f32| v * pal.hi;
    let wr = bp.joint;
    let dir = mv(bp.rot, v3(0.0, -1.0, 0.0)).norm();
    let ax = mv(bp.rot, AX);
    let w = ax.mul(half_w);
    let base = wr.add(dir.mul(6.0));
    let tip = wr.add(dir.mul(len));
    let tri = vec![base.add(w), tip, base.sub(w)];
    parts.push(
        view,
        base.lerp(tip, 0.42),
        Prim::Poly { pts: tri, col },
    );
    if pal.ridge.a() > 0 {
        let ra = wr.add(dir.mul(10.0));
        let rb = wr.add(dir.mul((len - 6.0).max(14.0)));
        parts.push(
            view,
            ra.lerp(rb, 0.5),
            Prim::Seg {
                a: ra,
                b: rb,
                w: 1.3,
                col: pal.ridge,
                hi: 0.0,
            },
        );
    }
    let gw = (len * 0.144).clamp(5.0, 9.5);
    let gc = wr.add(dir.mul(6.0));
    let seg = |parts: &mut Parts, a: V3, b: V3, w: f32, c: Color32, hi: f32| {
        parts.push(
            view,
            a.lerp(b, 0.5),
            Prim::Seg {
                a,
                b,
                w,
                col: c,
                hi: h(hi),
            },
        );
    };
    seg(parts, gc.add(ax.mul(gw)), gc.sub(ax.mul(gw)), 3.2, pal.gold, 1.0);
    seg(parts, wr.add(dir.mul(-6.0)), wr, 4.6, pal.gold, 1.0);
    let pom = wr.add(dir.mul(-8.0));
    parts.push(
        view,
        pom,
        Prim::Dot {
            p: pom,
            r: 4.0,
            col: pal.gold,
            hi: h(0.5),
        },
    );
}

/// 盒子：局部系 8 个角 → 6 个面；法线背向镜头的面剔除，朝向镜头的面按主光源方向调明暗，再描一圈细边线。
fn emit_box(
    view: &View,
    bp: &crate::skeleton::BonePose,
    w: f32,
    h: f32,
    d: f32,
    z0: f32,
    col: Color32,
    pal: &Pal3,
    parts: &mut Parts,
) {
    let x = w * 0.5;
    let y = h * 0.5;
    let local = [
        v3(-x, -y, z0),
        v3(x, -y, z0),
        v3(x, y, z0),
        v3(-x, y, z0),
        v3(-x, -y, z0 + d),
        v3(x, -y, z0 + d),
        v3(x, y, z0 + d),
        v3(-x, y, z0 + d),
    ];
    let pts: [V3; 8] = [
        bp.joint.add(mv(bp.rot, local[0])),
        bp.joint.add(mv(bp.rot, local[1])),
        bp.joint.add(mv(bp.rot, local[2])),
        bp.joint.add(mv(bp.rot, local[3])),
        bp.joint.add(mv(bp.rot, local[4])),
        bp.joint.add(mv(bp.rot, local[5])),
        bp.joint.add(mv(bp.rot, local[6])),
        bp.joint.add(mv(bp.rot, local[7])),
    ];
    // 顶点绕序按外法线右手定则（从外面看是逆时针 / 顺时针都行，凸多边形填充不看绕序）
    let faces: [([usize; 4], V3); 6] = [
        ([4, 5, 6, 7], v3(0.0, 0.0, 1.0)),
        ([1, 0, 3, 2], v3(0.0, 0.0, -1.0)),
        ([5, 1, 2, 6], v3(1.0, 0.0, 0.0)),
        ([0, 4, 7, 3], v3(-1.0, 0.0, 0.0)),
        ([3, 7, 6, 2], v3(0.0, 1.0, 0.0)),
        ([0, 1, 5, 4], v3(0.0, -1.0, 0.0)),
    ];
    let light = LIGHT.norm();
    for (idx, n) in faces {
        let wn = mv(bp.rot, n);
        let c = pts[idx[0]]
            .add(pts[idx[1]])
            .add(pts[idx[2]])
            .add(pts[idx[3]])
            .mul(0.25);
        let to_cam = view.eye.sub(c);
        if wn.dot(to_cam) <= 0.0 {
            continue; // 背面剔除
        }
        let (fc, edge) = if pal.hi > 0.0 {
            let shade = 0.64 + 0.42 * wn.dot(light).max(0.0);
            (
                scale_col(col, shade),
                Color32::from_rgba_unmultiplied(255, 255, 255, 34),
            )
        } else {
            (col, Color32::from_rgba_unmultiplied(0, 0, 0, 0))
        };
        parts.push(
            view,
            c,
            Prim::Poly {
                pts: idx.iter().map(|&i| pts[i]).collect(),
                col: fc,
            },
        );
        if edge.a() > 0 {
            for k in 0..4 {
                let a = pts[idx[k]];
                let b = pts[idx[(k + 1) % 4]];
                parts.push(
                    view,
                    a.lerp(b, 0.5),
                    Prim::Seg {
                        a,
                        b,
                        w: 1.1,
                        col: edge,
                        hi: 0.0,
                    },
                );
            }
        }
    }
}

/// 轮盘：轴 = 骨头局部 X（`bp.rot` 里已经含转向 + 自转）；对镜头可见的半圈胎面 + 朝向镜头的那一侧圆盘
/// （18 边形）+ 4 根随自转一起转的辐条 + 轮毂点。
fn emit_wheel(
    view: &View,
    bp: &crate::skeleton::BonePose,
    r: f32,
    w: f32,
    col: Color32,
    pal: &Pal3,
    parts: &mut Parts,
) {
    use std::f32::consts::TAU;
    let ax = mv(bp.rot, AX).norm();
    let u = mv(bp.rot, UP);
    let v = mv(bp.rot, FWD);
    let c = bp.joint;
    let hw = w * 0.5;
    let n = 18usize;
    let ring: Vec<(f32, V3)> = (0..n)
        .map(|i| {
            let a = i as f32 / n as f32 * TAU;
            (a, c.add(u.mul(a.cos() * r)).add(v.mul(a.sin() * r)))
        })
        .collect();
    let light = LIGHT.norm();
    // 胎面：相邻两条母线 + 宽度两侧围成的四边形，只画朝向镜头的
    for i in 0..n {
        let (_, a) = ring[i];
        let (_, b) = ring[(i + 1) % n];
        let fc = a.add(b).mul(0.5);
        let nrm = fc.sub(c).norm();
        if nrm.dot(view.eye.sub(fc)) <= 0.0 {
            continue;
        }
        let quad = vec![
            a.add(ax.mul(hw)),
            b.add(ax.mul(hw)),
            b.sub(ax.mul(hw)),
            a.sub(ax.mul(hw)),
        ];
        let shade = 0.50 + 0.34 * nrm.dot(light).max(0.0);
        parts.push(
            view,
            fc,
            Prim::Poly {
                pts: quad,
                col: scale_col(col, shade),
            },
        );
    }
    // 朝向镜头的那一侧圆盘
    let side = if ax.dot(view.eye.sub(c)) >= 0.0 { 1.0 } else { -1.0 };
    let off = ax.mul(hw * side);
    let face_c = c.add(off);
    let disc: Vec<V3> = ring.iter().map(|(_, p)| p.add(off)).collect();
    let rim_col = if pal.hi > 0.0 {
        scale_col(lighten(col, 0.16), 1.02)
    } else {
        col
    };
    parts.push(
        view,
        face_c,
        Prim::Poly {
            pts: disc.clone(),
            col: rim_col,
        },
    );
    // 轮辋细环
    if pal.hi > 0.0 {
        for i in 0..n {
            let a = disc[i];
            let b = disc[(i + 1) % n];
            parts.push(
                view,
                a.lerp(b, 0.5).add(off.mul(0.02)),
                Prim::Seg {
                    a,
                    b,
                    w: 1.3,
                    col: lighten(col, 0.34),
                    hi: 0.0,
                },
            );
        }
    }
    // 辐条（±u / ±v，随自转转）+ 轮毂
    let hub = c.add(ax.mul(hw * side * 1.03));
    for (su, sv) in [(1.0f32, 0.0f32), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
        let e = face_c.add(u.mul(su * r * 0.84)).add(v.mul(sv * r * 0.84));
        parts.push(
            view,
            face_c.lerp(e, 0.5).add(ax.mul(hw * side * 0.04)),
            Prim::Seg {
                a: hub,
                b: e,
                w: (r * 0.14).max(2.2),
                col: lighten(col, 0.30),
                hi: 0.0,
            },
        );
    }
    parts.push(
        view,
        hub,
        Prim::Dot {
            p: hub,
            r: r * 0.20,
            col: if pal.hi > 0.0 { pal.joint } else { col },
            hi: 0.5 * pal.hi,
        },
    );
}

fn draw_parts(p: &Painter, view: &View, mut parts: Parts, fog: bool) {
    parts.list.sort_by(|a, b| {
        b.0.partial_cmp(&a.0)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    for (_, prim) in parts.list {
        match prim {
            Prim::Seg { a, b, w, col, hi } => {
                if col.a() == 0 {
                    continue;
                }
                let (sa, za) = view.pt(a);
                let (sb, zb) = view.pt(b);
                let z = (za + zb) * 0.5;
                let wpx = (w * view.ppm(z)).max(1.3);
                let base = if fog { shade_depth(col, z, view.dist) } else { col };
                p.line_segment([sa, sb], Stroke::new(wpx, base));
                p.circle_filled(sa, wpx * 0.5, base);
                p.circle_filled(sb, wpx * 0.5, base);
                // 屏幕左上的假想光源：靠光一侧补一条细高光，圆柱体感就出来了
                if hi > 0.02 && col.a() > 180 && wpx > 2.2 {
                    let off = vec2(-0.52, -0.84) * (wpx * 0.20);
                    let hcol = lighten(base, 0.34 * hi);
                    p.line_segment(
                        [sa + off, sb + off],
                        Stroke::new((wpx * 0.30).max(0.9), hcol),
                    );
                }
            }
            Prim::Dot { p: c, r, col, hi } => {
                if col.a() == 0 {
                    continue;
                }
                let (s, z) = view.pt(c);
                let rpx = (r * view.ppm(z)).max(1.3);
                let base = if fog { shade_depth(col, z, view.dist) } else { col };
                p.circle_filled(s, rpx, base);
                if hi > 0.02 && col.a() > 180 && rpx > 3.2 {
                    p.circle_filled(
                        s + vec2(-0.24, -0.30) * rpx,
                        rpx * 0.50,
                        lighten(base, 0.32 * hi),
                    );
                }
            }
            Prim::Poly { pts, col } => {
                if col.a() == 0 || pts.len() < 3 {
                    continue;
                }
                let mut scr = Vec::with_capacity(pts.len());
                let mut zs = 0.0;
                for q in &pts {
                    let (sp, z) = view.pt(*q);
                    scr.push(sp);
                    zs += z;
                }
                let z = zs / pts.len() as f32;
                let base = if fog { shade_depth(col, z, view.dist) } else { col };
                p.add(Shape::convex_polygon(scr, base, Stroke::NONE));
            }
        }
    }
}

fn line3(p: &Painter, view: &View, a: V3, b: V3, w: f32, col: Color32) {
    let (sa, _) = view.pt(a);
    let (sb, _) = view.pt(b);
    p.line_segment([sa, sb], Stroke::new(w, col));
}

/// 3D 地面：XZ 平面 4m×4m 网格（每格 50cm）+ 两个同心站台环 + X / Z 轴色线。
fn draw_ground(p: &Painter, view: &View) {
    let ext = 200.0f32;
    let step = 50.0f32;
    for i in -4i32..=4 {
        let c = i as f32 * step;
        let boost = if i.abs() == 1 { 7 } else { 0 };
        // 沿 Z 走的线（固定 x = c）
        let col_z = if i == 0 {
            Color32::from_rgba_unmultiplied(110, 168, 255, 52)
        } else {
            Color32::from_rgba_unmultiplied(255, 255, 255, 15 + boost)
        };
        line3(p, view, v3(c, 0.0, -ext), v3(c, 0.0, ext), 1.0, col_z);
        // 沿 X 走的线（固定 z = c）
        let col_x = if i == 0 {
            Color32::from_rgba_unmultiplied(248, 113, 113, 44)
        } else {
            Color32::from_rgba_unmultiplied(255, 255, 255, 15 + boost)
        };
        line3(p, view, v3(-ext, 0.0, c), v3(ext, 0.0, c), 1.0, col_x);
    }
    // 站台环：半径 64cm（亮）/ 128cm（淡），投影出来是透视椭圆
    for (r, a, w) in [(64.0f32, 34u8, 1.4f32), (128.0, 15, 1.0)] {
        let n = 40;
        let mut prev: Option<Pos2> = None;
        for i in 0..=n {
            let t = i as f32 / n as f32 * std::f32::consts::TAU;
            let q = v3(r * t.cos(), 0.0, r * t.sin());
            let (sp, _) = view.pt(q);
            if let Some(pv) = prev {
                p.line_segment(
                    [pv, sp],
                    Stroke::new(w, Color32::from_rgba_unmultiplied(232, 210, 180, a)),
                );
            }
            prev = Some(sp);
        }
    }
}

/// 地面投影阴影（通用版）：把骨架各骨段沿「左上光源」方向斜着投到 y = 0 平面，先画在网格上、模型下。
/// 胶囊骨投成粗线；盒子投成 8 角在平面上的凸包；轮盘投成贴地椭圆；根关节留一团落影。
fn draw_shadow(p: &Painter, view: &View, skel: &Skeleton, sp: &SkelPose, alpha: u8) {
    use std::f32::consts::TAU;
    let g = |q: V3| v3(q.x + q.y * 0.16, 0.0, q.z - q.y * 0.10);
    let col = Color32::from_rgba_unmultiplied(0, 0, 0, alpha);
    let seg = |a: V3, b: V3, w: f32| {
        let (sa, za) = view.pt(g(a));
        let (sb, zb) = view.pt(g(b));
        let z = (za + zb) * 0.5;
        let wpx = (w * view.ppm(z)).max(1.2);
        p.line_segment([sa, sb], Stroke::new(wpx, col));
        p.circle_filled(sa, wpx * 0.5, col);
        p.circle_filled(sb, wpx * 0.5, col);
    };
    for (i, b) in skel.bones.iter().enumerate() {
        let bp = &sp.bones[i];
        if b.capsule_w > 0.0 {
            seg(bp.joint, bp.tip, b.capsule_w + 2.0);
        }
        match b.shape {
            SShape::Blade { .. } => seg(bp.joint, bp.tip, 3.6),
            SShape::Box { w, h, d, z0 } => {
                // 8 个角投影到地面 → 绕质心按角度排序就是凸包（凸体透视投影仍是凸的）
                let x = w * 0.5;
                let y = h * 0.5;
                let mut scr: Vec<Pos2> = Vec::with_capacity(8);
                for (sx, sy, sz) in [
                    (-x, -y, z0),
                    (x, -y, z0),
                    (x, y, z0),
                    (-x, y, z0),
                    (-x, -y, z0 + d),
                    (x, -y, z0 + d),
                    (x, y, z0 + d),
                    (-x, y, z0 + d),
                ] {
                    let q = bp.joint.add(mv(bp.rot, v3(sx, sy, sz)));
                    scr.push(view.pt(g(q)).0);
                }
                let cen = scr
                    .iter()
                    .fold(vec2(0.0, 0.0), |acc, q| acc + q.to_vec2())
                    / scr.len() as f32;
                scr.sort_by(|a, b| {
                    let aa = (a.y - cen.y).atan2(a.x - cen.x);
                    let bb = (b.y - cen.y).atan2(b.x - cen.x);
                    aa.partial_cmp(&bb).unwrap_or(std::cmp::Ordering::Equal)
                });
                p.add(Shape::convex_polygon(
                    scr,
                    Color32::from_rgba_unmultiplied(0, 0, 0, alpha.saturating_sub(8)),
                    Stroke::NONE,
                ));
            }
            SShape::Wheel { r, .. } => {
                let c = g(bp.joint);
                let ring: Vec<Pos2> = (0..16)
                    .map(|i| {
                        let a = i as f32 / 16.0 * TAU;
                        view.pt(c.add(v3(a.cos() * r * 0.96, 0.0, a.sin() * r * 0.96))).0
                    })
                    .collect();
                p.add(Shape::convex_polygon(
                    ring,
                    Color32::from_rgba_unmultiplied(0, 0, 0, alpha),
                    Stroke::NONE,
                ));
            }
            SShape::None => {}
        }
    }
    // 骨架根关节落在地上的一团（只留一个，不然头 / 手的圆影糊成一摊）
    let (s0, z) = view.pt(g(sp.bones[0].joint));
    p.circle_filled(s0, (9.5 * view.ppm(z)).max(1.5), col);
}

// ───────────────────────────── 第十一轮：通用挂点特效（读骨架的 `fx` 表） ─────────────────────────────

/// 挂点特效的锚点：某根骨末端（`at_tip`，剑尖 / 炮口 / 头顶）或关节（胸口 / 掌心 / 车体中心）；骨下标越界时钳到最后一根。
fn fx_anchor(sp: &SkelPose, def: &FxDef) -> V3 {
    match sp.bones.get(def.bone.min(sp.bones.len().saturating_sub(1))) {
        Some(bp) => {
            if def.at_tip {
                bp.tip
            } else {
                bp.joint
            }
        }
        None => sp.root(),
    }
}

/// 某条特效通道当帧的强度（0～1.2；通道越界 / 没关键帧时给 0）。
fn fx_strength(pose: &[f32], def: &FxDef) -> f32 {
    pose.get(def.ch).copied().unwrap_or(0.0).clamp(0.0, 1.2)
}

/// 往白色方向混 `t`（0 = 原色，1 = 纯白）：给特效的亮核 / 高光边用。
fn toward_white(c: [u8; 3], t: f32) -> Color32 {
    let m = |v: u8| -> u8 { (v as f32 + (255.0 - v as f32) * t).round().clamp(0.0, 255.0) as u8 };
    Color32::from_rgb(m(c[0]), m(c[1]), m(c[2]))
}

/// 特效颜色 + alpha（0～255，自动钳制）。
fn fx_rgba(c: [u8; 3], a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(c[0], c[1], c[2], a.round().clamp(0.0, 255.0) as u8)
}

/// 帧相关的伪随机（0～1）：火花的方向 / 长度抖动用，同一个 i 在同一帧稳定、换帧就变。
fn fx_hash01(k: u32, frame: f32) -> f32 {
    let mut x = k.wrapping_mul(2_654_435_761) ^ (frame * 31.0).to_bits().rotate_left(7);
    x ^= x >> 15;
    x = x.wrapping_mul(2_246_822_519);
    (x % 1000) as f32 / 1000.0
}

/// 刀光带（第十一轮通用版）：遍历 `skel.fx` 里所有 `SlashRibbon` 条目，各沿挂点骨最近若干帧的
/// 「内侧点 → 末端」轨迹扫出一条 3D 带状面，越旧越淡；颜色 / 缩放 / 触发阈值来自 `FxDef`。
fn slash_parts(view: &View, skel: &Skeleton, clip: &anim::Clip, frame: f32, parts: &mut Parts) {
    for def in &skel.fx {
        if def.kind.is_ribbon() {
            ribbon_parts(view, skel, def, clip, frame, parts);
        }
    }
}

fn ribbon_parts(
    view: &View,
    skel: &Skeleton,
    def: &FxDef,
    clip: &anim::Clip,
    frame: f32,
    parts: &mut Parts,
) {
    if skel.bones.is_empty() {
        return;
    }
    let pose = clip.pose(frame);
    let sl = fx_strength(&pose, def);
    if sl <= def.threshold.max(0.0) {
        return;
    }
    let tip_b = def.bone.min(skel.bones.len() - 1);
    let len = clip.len_out();
    let n = 9usize;
    let step = 0.17 + 0.03 * sl;
    let backtrack = 44.0 * def.scale.max(0.1);
    let col = def.color;
    let edge = toward_white(col, 0.62);
    let mut samples: Vec<(V3, V3)> = Vec::new();
    for i in 0..=n {
        let t = frame - i as f32 * step;
        if t < -0.2 || t > len + 0.2 {
            continue;
        }
        let ps = clip.pose(t.clamp(0.0, len));
        let sp = skeleton::eval(skel, &ps);
        let bp = &sp.bones[tip_b];
        let dir = bp.tip.sub(bp.joint).norm();
        // 内侧取「握点往前」（= 末端往回 `44 × scale` cm），外沿取末端（剑尖 / 副剑尖）
        let inner = bp.tip.sub(dir.mul(backtrack));
        let outer = bp.tip;
        samples.push((inner, outer));
    }
    let m = samples.len();
    if m < 2 {
        return;
    }
    for i in 0..m - 1 {
        let f = 1.0 - i as f32 / (m - 1) as f32; // 越旧越淡
        let a = sl * 138.0 * f.powf(1.5);
        let (i0, o0) = samples[i];
        let (i1, o1) = samples[i + 1];
        if a > 2.0 {
            parts.push(
                view,
                i0.lerp(o0, 0.55),
                Prim::Poly {
                    pts: vec![i0, o0, o1, i1],
                    col: fx_rgba(col, a),
                },
            );
        }
        let a2 = sl * 175.0 * f.powi(2);
        if a2 > 2.0 {
            parts.push(
                view,
                o0.lerp(o1, 0.5),
                Prim::Seg {
                    a: o1,
                    b: o0,
                    w: 1.5 + 1.7 * f,
                    col: fx_rgba([edge.r(), edge.g(), edge.b()], a2),
                    hi: 0.0,
                },
            );
        }
    }
}

/// 挂点特效叠加层（模型最上层，屏幕空间）：遍历 `skel.fx` 里除刀光带外的所有条目。
/// · 炮口火光：两层圆形辉光 + 6 道星芒   · 能量辉光：柔和外晕 + 亮核
/// · 火花：一圈向外飞散的小线段 + 亮点 · 冲击环：随强度扩散的双层圆环
fn draw_fx_overlay(
    p: &Painter,
    view: &View,
    skel: &Skeleton,
    sp: &SkelPose,
    pose: &[f32],
    frame: f32,
) {
    for def in &skel.fx {
        if def.kind.is_ribbon() {
            continue;
        }
        let v = fx_strength(pose, def);
        if v <= def.threshold.max(0.0) {
            continue;
        }
        let (pt, z) = view.pt(fx_anchor(sp, def));
        let ppm = view.ppm(z);
        let s = def.scale.max(0.1);
        let col = def.color;
        let flick = 0.86 + 0.14 * (frame * 7.3).sin().abs();
        match def.kind {
            FxKind::MuzzleFlash => {
                w::radial_glow(p, pt, 88.0 * ppm * flick * s, fx_rgba(col, v * 120.0));
                w::radial_glow(p, pt, 42.0 * ppm * flick * s, fx_rgba([255, 228, 170], v * 190.0));
                let c = fx_rgba([255, 220, 150], v * 230.0);
                for i in 0..6 {
                    let ang = i as f32 * 60.0 + 9.0 + (frame * 13.0) % 30.0;
                    let (sn, cs) = ang.to_radians().sin_cos();
                    let d = vec2(sn, -cs);
                    p.line_segment(
                        [pt + d * 10.0 * ppm * s, pt + d * (30.0 + 10.0 * flick) * ppm * s],
                        Stroke::new(2.4_f32, c),
                    );
                }
            }
            FxKind::Glow => {
                w::radial_glow(p, pt, 58.0 * ppm * s * (0.75 + 0.35 * v), fx_rgba(col, v * 70.0));
                w::radial_glow(p, pt, 24.0 * ppm * s, fx_rgba([toward_white(col, 0.5).r(), toward_white(col, 0.5).g(), toward_white(col, 0.5).b()], v * 160.0));
                let core = toward_white(col, 0.72);
                p.circle_filled(
                    pt,
                    (4.6 * ppm * s).max(1.2),
                    Color32::from_rgba_unmultiplied(core.r(), core.g(), core.b(), (v * 230.0).clamp(0.0, 255.0) as u8),
                );
            }
            FxKind::Sparks => {
                let n = 9i32;
                for i in 0..n {
                    let k = i as u32;
                    let h = fx_hash01(k * 7 + 3, frame);
                    let h2 = fx_hash01(k * 13 + 11, frame);
                    let ang = i as f32 * (360.0 / n as f32) + 9.0 + (frame * 17.0) % 23.0;
                    let (sn, cs) = ang.to_radians().sin_cos();
                    let d = vec2(sn, -cs);
                    let r0 = (6.0 + 10.0 * h) * ppm * s;
                    let len = (16.0 + 34.0 * (0.35 + 0.65 * v) * (0.45 + 0.55 * h2)) * ppm * s;
                    let a = v * (0.55 + 0.45 * h2) * 235.0;
                    let cc = fx_rgba([toward_white(col, 0.15 + 0.35 * h).r(), toward_white(col, 0.15 + 0.35 * h).g(), toward_white(col, 0.15 + 0.35 * h).b()], a);
                    let tip = pt + d * (r0 + len);
                    p.line_segment([pt + d * r0, tip], Stroke::new((1.5 + 1.1 * h) * s.min(1.6), cc));
                    p.circle_filled(tip, (1.3 + 1.5 * h2).max(1.0) * s.min(1.5), cc);
                }
                let core = toward_white(col, 0.7);
                p.circle_filled(
                    pt,
                    (3.2 * ppm * s).max(1.0),
                    Color32::from_rgba_unmultiplied(core.r(), core.g(), core.b(), (v * 200.0).clamp(0.0, 255.0) as u8),
                );
            }
            FxKind::ShockRing => {
                let r = (12.0 + 52.0 * v) * ppm * s;
                let fade = v * (1.0 - 0.45 * v).clamp(0.0, 1.0);
                p.circle_stroke(pt, r, Stroke::new((2.6 * s).max(1.2), fx_rgba(col, fade * 230.0)));
                let hi = toward_white(col, 0.5);
                p.circle_stroke(pt, r * 0.62, Stroke::new((1.6 * s).max(1.0), Color32::from_rgba_unmultiplied(hi.r(), hi.g(), hi.b(), (fade * 140.0).clamp(0.0, 255.0) as u8)));
                p.circle_filled(pt, (4.0 * ppm * s).max(1.0), fx_rgba([toward_white(col, 0.6).r(), toward_white(col, 0.6).g(), toward_white(col, 0.6).b()], v * 180.0));
            }
            FxKind::SlashRibbon => {}
        }
    }
}

/// 右下角相机坐标轴：X 红 / Y 绿 / Z 蓝，跟着相机一起转（背面轴先画、正面轴后画）。
fn draw_axis_gizmo(p: &Painter, view: &View, c: Pos2) {
    let len = 22.0f32;
    let axes: [(V3, Color32, &str); 3] = [
        (v3(1.0, 0.0, 0.0), Color32::from_rgb(0xF8, 0x71, 0x71), "X"),
        (v3(0.0, 1.0, 0.0), Color32::from_rgb(0x4A, 0xDE, 0x80), "Y"),
        (v3(0.0, 0.0, 1.0), Color32::from_rgb(0x6E, 0xA8, 0xFF), "Z"),
    ];
    let mut order: Vec<(f32, Vec2, Color32, &str)> = axes
        .iter()
        .map(|(a, col, name)| {
            // 轴端点 = 相机右 / 上方向上的分量；depth>0 表示该轴指向远离相机
            let dx = a.dot(view.r);
            let dy = -a.dot(view.u);
            let depth = a.dot(view.f);
            (depth, vec2(dx, dy) * len, *col, *name)
        })
        .collect();
    order.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    // 底盘
    p.circle_filled(c, 3.0, Color32::from_rgba_unmultiplied(255, 255, 255, 40));
    for (depth, v, col, name) in order {
        let a = if depth > 0.0 { 150 } else { 245 };
        let cc = Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), a);
        let tip = c + v;
        p.line_segment([c, tip], Stroke::new(2.2_f32, cc));
        p.circle_filled(tip, 5.2, cc);
        p.text(
            tip + v * 0.42,
            Align2::CENTER_CENTER,
            name,
            FontId::monospace(8.5),
            Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 235),
        );
    }
}

/// 时间轴缩略图 / 悬停放大预览：把一帧姿势按固定的 3/4 透视镜头画进 rect（人形 / 四臂 / 载具走同一个通用发射器）。
pub fn figure_thumb(painter: &Painter, rect: Rect, skel: &Skeleton, pose: &[f32]) {
    if rect.width() < 2.0 || rect.height() < 2.0 {
        return;
    }
    let clipped = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
    let view = View::new(rect, THUMB_CAM, skel.view_y);
    let sp = skeleton::eval(skel, pose);
    // 投在地面的影子
    draw_shadow(&clipped, &view, skel, &sp, 92);
    let mut parts = Parts::new();
    emit_skel(&view, skel, &sp, &pal_thumb(), &mut parts);
    draw_parts(&clipped, &view, parts, false);
}

/// 动画工作区主视口：3D 舞台（轨道相机）+ 3D 运动轨迹 + 3D 洋葱皮 + 深度排序的通用骨架
/// + 挂点特效（刀光带 / 炮口火光 / 命中环）。
pub fn anim_stage(
    painter: &Painter,
    rect: Rect,
    skel: &Skeleton,
    clip: &anim::Clip,
    frame: f32,
    onion: bool,
    trail: bool,
    cam: Cam,
) {
    let clipped = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
    let p = &clipped;

    // 背景：冷调渐变，不是纯黑
    w::vgradient(
        p,
        rect,
        Color32::from_rgb(0x1C, 0x17, 0x12),
        Color32::from_rgb(0x0C, 0x0A, 0x08),
    );
    let view = View::new(rect, cam, skel.view_y);

    // 舞台光：模型背后的暖白轮廓光（跟着镜头走，转到哪都在模型身后）+ 地面暖光
    let (pc, zc) = view.pt(v3(0.0, skel.view_y + 14.0, 0.0));
    w::radial_glow(
        p,
        pc,
        215.0 * view.ppm(zc),
        Color32::from_rgba_unmultiplied(255, 214, 164, 22),
    );
    let (pg, zg) = view.pt(v3(0.0, 0.0, 0.0));
    w::radial_glow(
        p,
        pg,
        150.0 * view.ppm(zg),
        Color32::from_rgba_unmultiplied(255, 186, 104, 16),
    );

    // 3D 地面网格 + 站台环
    draw_ground(p, &view);

    let len = clip.len_out();

    // 3D 运动轨迹：根骨（骨盆 / 车体）在每个输出帧的位置（变速后跟着重新采样）
    if trail {
        let n = (len.ceil() as usize).clamp(2, 160);
        let pts: Vec<Pos2> = (0..=n)
            .map(|i| {
                let f = len * i as f32 / n as f32;
                let ps = clip.pose(f);
                let sp = skeleton::eval(skel, &ps);
                view.pt(sp.root()).0
            })
            .collect();
        for wnd in pts.windows(2) {
            p.line_segment(
                [wnd[0], wnd[1]],
                Stroke::new(1.4_f32, Color32::from_rgba_unmultiplied(236, 178, 108, 90)),
            );
        }
        for (i, pt) in pts.iter().enumerate() {
            if i % 2 == 0 {
                p.circle_filled(
                    *pt,
                    1.9,
                    Color32::from_rgba_unmultiplied(236, 178, 108, 150),
                );
            }
        }
    }

    // 洋葱皮：前 1、2 帧（青绿）+ 后 1、2 帧（暖橙），都是同一副骨架的同款投影
    if onion {
        for (d, col, a) in [
            (-2.0f32, Color32::from_rgb(0x3D, 0xC9, 0xAE), 20u8),
            (-1.0, Color32::from_rgb(0x3D, 0xC9, 0xAE), 38),
            (1.0, Color32::from_rgb(0xF5, 0xA6, 0x6B), 38),
            (2.0, Color32::from_rgb(0xF5, 0xA6, 0x6B), 20),
        ] {
            let t = frame + d;
            if !(0.0..=len).contains(&t) {
                continue;
            }
            let ps = clip.pose(t);
            let sp = skeleton::eval(skel, &ps);
            let mut gp = Parts::new();
            emit_skel(&view, skel, &sp, &pal_ghost(col, a), &mut gp);
            draw_parts(p, &view, gp, false);
        }
    }

    // 当前帧：通用 FK
    let pose = clip.pose(frame);
    let sp = skeleton::eval(skel, &pose);
    // 命中环的挂点：优先 `tip_bone`（剑尖 / 炮口），没有就退到第一条特效的锚点，再退到根
    let tip_pt = sp
        .tip_point(skel)
        .or_else(|| skel.fx.first().map(|d| fx_anchor(&sp, d)))
        .unwrap_or_else(|| sp.root());

    // 地面投影阴影（先画：永远在地面上、模型下面）
    draw_shadow(p, &view, skel, &sp, 50);

    // 刀光类特效在挂点处的辉光（画在模型前、图元后：先铺光晕再压模型，免得光盖住脸）
    for def in &skel.fx {
        if !def.kind.is_ribbon() {
            continue;
        }
        let v = fx_strength(&pose, def);
        if v <= def.threshold.max(0.0) {
            continue;
        }
        let (tp, tz) = view.pt(fx_anchor(&sp, def));
        w::radial_glow(
            p,
            tp,
            62.0 * view.ppm(tz) * def.scale.max(0.1),
            fx_rgba(def.color, v * 88.0),
        );
    }

    // 立体骨架 + 刀光轨迹带，统一按相机深度从远到近画
    let mut parts = Parts::new();
    emit_skel(&view, skel, &sp, &pal_main(), &mut parts);
    slash_parts(&view, skel, clip, frame, &mut parts);
    draw_parts(p, &view, parts, true);

    // 命中帧：挂点（剑尖 / 炮口）一圈告警环 + 放射短线（屏幕空间，正对镜头）
    let hit_on = skel
        .hit_ch
        .and_then(|c| pose.get(c).copied())
        .unwrap_or(0.0)
        > 0.5;
    if hit_on {
        let (tip, tz) = view.pt(tip_pt);
        let ppm = view.ppm(tz);
        let c = Color32::from_rgba_unmultiplied(0xFB, 0xBF, 0x24, 235);
        p.circle_stroke(tip, 20.0 * ppm, Stroke::new(2.2_f32, c));
        p.circle_stroke(
            tip,
            31.0 * ppm,
            Stroke::new(1.4_f32, Color32::from_rgba_unmultiplied(0xFB, 0xBF, 0x24, 90)),
        );
        for i in 0..8 {
            let ang = i as f32 * 45.0 + 12.0;
            let (sn, cs) = ang.to_radians().sin_cos();
            let d = vec2(sn, -cs);
            p.line_segment(
                [tip + d * 26.0 * ppm, tip + d * 34.0 * ppm],
                Stroke::new(2.0_f32, c),
            );
        }
    }

    // 挂点特效叠加层（炮口火光 / 能量辉光 / 火花 / 冲击环，来自骨架的 `fx` 表）：叠在模型最上层
    draw_fx_overlay(p, &view, skel, &sp, &pose, frame);

    // 右下角相机坐标轴
    draw_axis_gizmo(
        p,
        &view,
        pos2(rect.right() - 46.0, rect.bottom() - 74.0),
    );

    // 视口压边
    p.rect_stroke(
        rect,
        CornerRadius::ZERO,
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 12)),
        StrokeKind::Inside,
    );
}

// ───────────────────────── 第十二轮：关节拖拽 gizmo ─────────────────────────
//
// 自定义骨架 + 右栏选中一根非根骨时，在它的关节上画三轴箭头（红 X / 绿 Y / 蓝 Z，按**父骨当前朝向**）：
// 按住某一根轴拖 → 改这根骨的 `offset` 的对应分量（= 把关节沿父骨局部轴挪动）。
// 根骨没有 offset（它的位置来自 Root 模式的 6 条通道），所以不画 gizmo。

/// 关节三轴 gizmo 的屏幕几何（每帧按当前帧姿势 + 相机重算）。
pub struct JointGizmo {
    /// 关节的屏幕坐标
    pub joint: Pos2,
    /// 三根轴箭头尖的屏幕坐标（0 = X / 1 = Y / 2 = Z）
    pub tips: [Pos2; 3],
    /// 轴的世界长度（cm；按关节处的像素密度自适应，屏幕上大概 52px 长）
    pub len: f32,
}

/// 拖 gizmo 的状态（存在 `EditorApp::gizmo_drag` 上，跨帧保留）。
#[derive(Clone, Copy)]
pub struct GizmoDrag {
    pub bone: usize,
    pub axis: usize,
    /// 按下那一刻的指针位置
    pub start_mouse: Pos2,
    /// 按下那一刻这根骨的 offset
    pub start_offset: V3,
    /// 按下那一刻「沿这根轴走 `len` cm」的屏幕位移（像素）；拖拽数学都按它线性换算
    pub axis_px: Vec2,
    /// 按下那一刻 gizmo 轴的世界长度（cm）
    pub len: f32,
    /// 是否已经拍过撤销快照（第一次真的挪动了才拍，点一下没拖不占撤销步）
    pub snapped: bool,
}

/// 算关节 gizmo 的屏幕几何；根骨 / 下标越界返回 `None`。
pub fn joint_gizmo_geom(rect: Rect, skel: &Skeleton, pose: &[f32], bone: usize, cam: Cam) -> Option<JointGizmo> {
    let b = skel.bones.get(bone)?;
    let parent = b.parent?;
    let view = View::new(rect, cam, skel.view_y);
    let sp = skeleton::eval(skel, pose);
    let bp = sp.bones.get(bone)?;
    let dirs = sp.bones.get(parent)?.rot;
    let (joint, zj) = view.pt(bp.joint);
    let ppm = view.ppm(zj).max(0.05);
    let len = (54.0 / ppm).clamp(8.0, 110.0);
    let mut tips = [joint; 3];
    for k in 0..3 {
        tips[k] = view.pt(bp.joint.add(dirs[k].mul(len))).0;
    }
    Some(JointGizmo { joint, tips, len })
}

/// 指针在不在某根轴上：返回最近的轴（0/1/2）。离关节太近的那一小截不算（避免三轴在原点抢点击）。
pub fn pick_joint_gizmo(g: &JointGizmo, mouse: Pos2) -> Option<usize> {
    let mut best: Option<(usize, f32)> = None;
    for k in 0..3 {
        let a = g.joint;
        let b = g.tips[k];
        let ab = b - a;
        let l = ab.length();
        if l < 7.0 {
            continue; // 这根轴几乎正对镜头（投影太短），不参与拾取
        }
        let t = ((mouse - a).dot(ab) / (l * l)).clamp(0.0, 1.0);
        if t * l < 9.0 {
            continue;
        }
        let closest = a + ab * t;
        // 轴尖的箭头给一点额外宽容（11px）
        let tol = if t > 0.92 { 11.0 } else { 8.0 };
        let score = (mouse - closest).length();
        if score <= tol && best.map(|(_, s)| score < s).unwrap_or(true) {
            best = Some((k, score));
        }
    }
    best.map(|(k, _)| k)
}

/// 画关节三轴 gizmo：`active` = 正在拖的轴（高亮加粗、最上层），`hover` = 悬停的轴。
pub fn draw_joint_gizmo(painter: &Painter, g: &JointGizmo, active: Option<usize>, hover: Option<usize>) {
    let cols = [
        Color32::from_rgb(0xF2, 0x6D, 0x6D),
        Color32::from_rgb(0x6B, 0xD4, 0x8A),
        Color32::from_rgb(0x5B, 0x9B, 0xFF),
    ];
    for pass in 0..2 {
        for k in 0..3 {
            let hot = active == Some(k) || (active.is_none() && hover == Some(k));
            if (pass == 1) != hot {
                continue; // 先画普通的，再把高亮的那根压在最上面
            }
            let a = g.joint;
            let b = g.tips[k];
            let d = b - a;
            let l = d.length();
            if l < 3.0 {
                continue;
            }
            let u = d / l;
            let c = cols[k];
            let col = if hot { toward_white([c.r(), c.g(), c.b()], 0.28) } else { c };
            let wdt = if hot { 3.4_f32 } else { 2.4_f32 };
            painter.line_segment([a, b], Stroke::new(wdt, col));
            let n = Vec2::new(-u.y, u.x);
            let head = if hot { 11.5 } else { 9.5 };
            let p1 = b + u * 2.5;
            let p2 = b - u * head + n * (head * 0.46);
            let p3 = b - u * head - n * (head * 0.46);
            painter.add(Shape::convex_polygon(
                vec![p1, p2, p3],
                col,
                Stroke::new(0.6_f32, Color32::from_rgba_unmultiplied(26, 16, 9, 160)),
            ));
            let lp = b + u * 13.0;
            painter.text(
                lp,
                Align2::CENTER_CENTER,
                ["X", "Y", "Z"][k],
                FontId::monospace(10.5),
                col,
            );
        }
    }
    // 关节中心点（盖住三根轴的起点）
    painter.circle_filled(g.joint, 5.0, Color32::from_rgba_unmultiplied(30, 21, 14, 235));
    painter.circle_stroke(
        g.joint,
        5.0,
        Stroke::new(1.6_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 235)),
    );
    if active.is_some() || hover.is_some() {
        painter.circle_stroke(
            g.joint,
            9.0,
            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 80)),
        );
    }
}

#[cfg(test)]
mod vfx_sim_tests {
    use super::*;
    use crate::vfx_render::{vfx_particle_points, VfxParticle};

    fn base() -> VfxParams {
        VfxParams {
            color: [255, 150, 60],
            hue: 0.0,
            sat: 1.0,
            warm: 0.0,
            ox: 0.0,
            oz: 0.0,
            scale: 1.0,
            rot: 0.0,
            blend: 0,
            hi: [255, 250, 235],
            hi_amt: 0.0,
            kind: 0,
            layers: u32::MAX,
            gain_mul: 1.0,
            dur: 1.0,
            shape: 0,
            radius: 0.35,
            rate: 60.0,
            lifetime: 0.80,
            speed_p: 2.40,
            size: 0.12,
            count: 120.0,
            brightness: 1.4,
            noise: 0.35,
            turbulence: 0.20,
            gravity: -0.40,
            trail: 0.30,
            floor_fx: 0,
            floor_delay: 0.0,
            floor_radius: 2.4,
            floor_power: 1.0,
            floor_tint: [0, 0, 0],
            uv_crop: crate::vfx_render::UV_CROP_FULL,
        }
    }

    #[test]
    fn grade_color_neutral_is_identity_and_three_knobs_all_work() {
        assert_eq!(grade_color([255, 150, 60], 0.0, 1.0, 0.0), [255, 150, 60]);
        assert_eq!(grade_color([120, 80, 200], 0.0, 1.0, 0.0), [120, 80, 200]);
        // 色相旋转：红 +120° → 绿
        let g = grade_color([255, 40, 40], 120.0, 1.0, 0.0);
        assert!(g[1] > 180 && g[0] < 90, "红绕 120° 应偏绿：{g:?}");
        // 饱和度 0 → 去色成灰
        let gray = grade_color([255, 150, 60], 0.0, 0.0, 0.0);
        assert!(gray[0] == gray[1] && gray[1] == gray[2], "去色应三通道相等：{gray:?}");
        // 饱和度 2 → 更浓 / 更亮
        let dull = grade_color([190, 120, 80], 0.0, 1.0, 0.0);
        let vivid = grade_color([190, 120, 80], 0.0, 2.0, 0.0);
        assert!(vivid[0] > dull[0] && vivid[1] < dull[1], "加饱和应拉大通道差：{dull:?} → {vivid:?}");
        // 冷暖：偏冷 B 占优、偏暖 R 占优
        let cool = grade_color([200, 200, 200], 0.0, 1.0, -1.0);
        let warm = grade_color([200, 200, 200], 0.0, 1.0, 1.0);
        assert!(cool[2] > cool[0], "偏冷应偏蓝：{cool:?}");
        assert!(warm[0] > warm[2], "偏暖应偏金：{warm:?}");
        // 调色后主色确实带动梯度：蓝火 ≠ 橙火
        let mut p = base();
        p.color = [80, 160, 255];
        p.hue = -60.0;
        assert_ne!(p.graded(), base().graded());
        // 非法值回落到原样，不产生 NaN / 全黑
        assert_eq!(grade_color([255, 150, 60], f32::NAN, f32::NAN, f32::NAN), [255, 150, 60]);
    }

    #[test]
    fn live_count_follows_rate_lifetime_and_cap() {
        let mut p = base();
        assert_eq!(p.live_count(), 48, "60/s × 0.8s = 48，低于上限 120");
        p.count = 20.0;
        assert_eq!(p.live_count(), 20, "数量上限生效");
        p.count = 500.0;
        p.rate = 400.0;
        p.lifetime = 3.0;
        assert_eq!(p.live_count(), 320, "最多 320 颗");
        p.count = 0.0;
        assert_eq!(p.live_count(), 1, "至少 1 颗");
    }

    #[test]
    fn particle_points_are_deterministic_and_time_driven() {
        let p = base();
        let a = vfx_particle_points(&p, 0.3);
        let b = vfx_particle_points(&p, 0.3);
        let c = vfx_particle_points(&p, 0.7);
        assert_eq!(a.len(), p.live_count());
        assert_eq!(a.len(), b.len());
        for i in 0..a.len() {
            assert_eq!(a[i].pos, b[i].pos);
            assert_eq!(a[i].age01, b[i].age01);
            assert!((0.0..1.0).contains(&a[i].age01));
            assert!(a[i].pos.iter().all(|v| v.is_finite()));
        }
        let moved = a
            .iter()
            .zip(c.iter())
            .filter(|(x, y)| {
                (x.pos[0] - y.pos[0]).abs() > 1e-4
                    || (x.pos[1] - y.pos[1]).abs() > 1e-4
                    || (x.pos[2] - y.pos[2]).abs() > 1e-4
            })
            .count();
        assert!(moved > a.len() / 2, "时间推进后多数粒子应移动（{moved}/{}）", a.len());
    }

    fn mean_y(pts: &[VfxParticle]) -> f32 {
        pts.iter().map(|p| p.pos[1]).sum::<f32>() / pts.len() as f32
    }
    fn mean_xz(pts: &[VfxParticle]) -> f32 {
        pts.iter()
            .map(|p| (p.pos[0] * p.pos[0] + p.pos[2] * p.pos[2]).sqrt())
            .sum::<f32>()
            / pts.len() as f32
    }

    #[test]
    fn gravity_shapes_noise_and_turbulence_change_the_motion() {
        let t = 0.3;
        let p = base();
        // 重力：负值下落、正值上升
        let mut down = p;
        down.gravity = -2.0;
        let mut up = p;
        up.gravity = 2.0;
        let yd = mean_y(&vfx_particle_points(&down, t));
        let yu = mean_y(&vfx_particle_points(&up, t));
        assert!(yu > yd + 0.5, "正重力应更高：up={yu} down={yd}");

        // 形状：圆环的出生半径大，盒体横向散布大于锥体
        let mut cone = p;
        cone.shape = 1;
        let mut boxp = p;
        boxp.shape = 2;
        let mut ring = p;
        ring.shape = 3;
        let xz_cone = mean_xz(&vfx_particle_points(&cone, t));
        let xz_box = mean_xz(&vfx_particle_points(&boxp, t));
        let xz_ring = mean_xz(&vfx_particle_points(&ring, t));
        assert!(xz_box > 0.3, "盒体应散在半径附近：box={xz_box}");
        assert!((xz_box - xz_cone).abs() > 0.01, "盒体与锥体散布应不同：box={xz_box} cone={xz_cone}");
        assert!((xz_ring - xz_cone).abs() > 0.01, "圆环与锥体散布应不同：ring={xz_ring} cone={xz_cone}");
        assert!(xz_ring > 0.3, "圆环应落在环半径上：ring={xz_ring}");

        // 噪声 / 湍流：参数变化后位置应不同
        let mut noisy = p;
        noisy.noise = 2.0;
        let mut turb = p;
        turb.turbulence = 2.0;
        let base_pts = vfx_particle_points(&p, t);
        let noisy_pts = vfx_particle_points(&noisy, t);
        let turb_pts = vfx_particle_points(&turb, t);
        let diff = |a: &[VfxParticle], b: &[VfxParticle]| {
            a.iter()
                .zip(b.iter())
                .filter(|(x, y)| (x.pos[0] - y.pos[0]).abs() > 1e-3 || (x.pos[1] - y.pos[1]).abs() > 1e-3)
                .count()
        };
        assert!(diff(&base_pts, &noisy_pts) > base_pts.len() / 2, "噪声应改变轨迹");
        assert!(diff(&base_pts, &turb_pts) > base_pts.len() / 2, "湍流应改变轨迹");
    }
}

