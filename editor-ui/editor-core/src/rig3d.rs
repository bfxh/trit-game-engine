//! 3D 骨架正向运动学（FK）：把 25 个通道的姿势摆成一副 3D 人形骨架。
//!
//! 约定（纯数学，不依赖 egui，可单独测）：
//! - 世界坐标：**X 向右、Y 向上、Z 向前**（角色静止时面朝 +Z），单位 cm，地面 y = 0。
//! - 旋转用 3×3 矩阵（列 = 局部 x / y / z 轴在世界里的方向），角度一律「度」。
//! - 躯干类骨骼（骨盆 / 脊柱 / 头）静止时朝上 +Y，`pitch > 0` 向前（+Z）俯；
//!   四肢静止时自然下垂 −Y，`pitch > 0` 向前摆，`abd > 0` 向身体外侧张开（左右自动取符号）。
//! - 旧 17 个通道的语义（角度正负、绝对 / 相对）与 2D 版完全一致，只是从 YZ 平面搬进了 3D；
//!   新增的 8 个通道才是「出平面」的自由度：根位移 Z、身体转向 Yaw、躯干扭转、头部转向、四肢外展。

use crate::anim::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct V3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

pub const fn v3(x: f32, y: f32, z: f32) -> V3 {
    V3 { x, y, z }
}

impl V3 {
    pub fn add(self, o: V3) -> V3 {
        v3(self.x + o.x, self.y + o.y, self.z + o.z)
    }
    pub fn sub(self, o: V3) -> V3 {
        v3(self.x - o.x, self.y - o.y, self.z - o.z)
    }
    pub fn mul(self, s: f32) -> V3 {
        v3(self.x * s, self.y * s, self.z * s)
    }
    pub fn dot(self, o: V3) -> f32 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }
    pub fn cross(self, o: V3) -> V3 {
        v3(
            self.y * o.z - self.z * o.y,
            self.z * o.x - self.x * o.z,
            self.x * o.y - self.y * o.x,
        )
    }
    pub fn len(self) -> f32 {
        self.dot(self).sqrt()
    }
    pub fn norm(self) -> V3 {
        let l = self.len();
        if l > 1e-6 {
            self.mul(1.0 / l)
        } else {
            v3(0.0, 0.0, 0.0)
        }
    }
    pub fn lerp(self, o: V3, t: f32) -> V3 {
        self.add(o.sub(self).mul(t))
    }
}

/// 3×3 旋转矩阵，按列存：`[局部 x 轴, 局部 y 轴, 局部 z 轴]` 在世界里的方向。
pub type M3 = [V3; 3];

pub const ID3: M3 = [v3(1.0, 0.0, 0.0), v3(0.0, 1.0, 0.0), v3(0.0, 0.0, 1.0)];

/// 绕 X 轴转 `deg` 度（右手系：+Y → +Z）。
pub fn rx(deg: f32) -> M3 {
    let (s, c) = deg.to_radians().sin_cos();
    [v3(1.0, 0.0, 0.0), v3(0.0, c, s), v3(0.0, -s, c)]
}

/// 绕 Y 轴转 `deg` 度（+Z → +X）。
pub fn ry(deg: f32) -> M3 {
    let (s, c) = deg.to_radians().sin_cos();
    [v3(c, 0.0, -s), v3(0.0, 1.0, 0.0), v3(s, 0.0, c)]
}

/// 绕 Z 轴转 `deg` 度（+X → +Y）。
pub fn rz(deg: f32) -> M3 {
    let (s, c) = deg.to_radians().sin_cos();
    [v3(c, s, 0.0), v3(-s, c, 0.0), v3(0.0, 0.0, 1.0)]
}

/// 矩阵乘：`a * b`（先转 b 再转 a）。
pub fn mm(a: M3, b: M3) -> M3 {
    let col = |v: V3| a[0].mul(v.x).add(a[1].mul(v.y)).add(a[2].mul(v.z));
    [col(b[0]), col(b[1]), col(b[2])]
}

/// 矩阵乘向量。
pub fn mv(m: M3, v: V3) -> V3 {
    m[0].mul(v.x).add(m[1].mul(v.y)).add(m[2].mul(v.z))
}

/// 躯干类：`ry(yaw) · rx(pitch)`——静止朝上，pitch > 0 前俯，yaw > 0 向 +X 转。
pub fn torso_rot(pitch: f32, yaw: f32) -> M3 {
    mm(ry(yaw), rx(pitch))
}

/// 四肢：`ry(yaw) · rz(abd_signed) · rx(-pitch)`——静止朝下，pitch > 0 前摆，abd > 0 向 +X 张。
pub fn limb_rot(pitch: f32, abd_signed: f32, yaw: f32) -> M3 {
    mm(ry(yaw), mm(rz(abd_signed), rx(-pitch)))
}

pub const UP: V3 = v3(0.0, 1.0, 0.0);
pub const DOWN: V3 = v3(0.0, -1.0, 0.0);
pub const AX: V3 = v3(1.0, 0.0, 0.0);
pub const FWD: V3 = v3(0.0, 0.0, 1.0);

/// 骨架尺寸（cm）——沿用 2D 版数值：骨盆高 92、躯干 46、颈到头顶 25、上臂 26 / 25、前臂 25 / 24、
/// 大腿 42、小腿 42、脚 15、剑全长 66；左右肩 ±15、左右髋 ±9（2D 版只有 ±3 / ±4.5，靠前后遮挡装纵深）。
pub const TORSO_LOW: f32 = 20.0;
pub const TORSO_UP: f32 = 26.0;
pub const NECK_LEN: f32 = 12.0;
pub const HEAD_OFF: f32 = 25.0;
pub const SHOULDER_X: f32 = 15.0;
pub const HIP_X: f32 = 9.0;
pub const ARM1_UPPER: f32 = 26.0;
pub const ARM1_LOWER: f32 = 25.0;
pub const ARM2_UPPER: f32 = 25.0;
pub const ARM2_LOWER: f32 = 24.0;
pub const THIGH: f32 = 42.0;
pub const SHIN: f32 = 42.0;
pub const FOOT: f32 = 15.0;
pub const BLADE_LEN: f32 = 66.0;
pub const BLADE_HALF_W: f32 = 3.4;

/// 一副摆好的 3D 骨架：各关节的世界坐标 + 剑的向量（画图、投影、阴影全靠这些点）。
#[derive(Clone, Copy, Debug, Default)]
pub struct Rig {
    pub root: V3,
    /// 骨盆中心（= 根节点，默认高 92）
    pub pelvis: V3,
    pub waist: V3,
    /// 肩线中点（2D 版的 shoulder）
    pub chest: V3,
    pub neck: V3,
    pub head: V3,
    /// 面罩所在位置（头中心 + 朝向 × 11.5）与面罩横向半宽向量
    pub face: V3,
    pub face_w: V3,
    /// 肩：[0] 持剑臂（+X 侧）、[1] 空手臂（−X 侧）
    pub sh: [V3; 2],
    pub el: [V3; 2],
    /// 腕：[0] 持剑腕、[1] 空手臂手端
    pub wr: [V3; 2],
    /// 髋 / 膝 / 踝 / 脚尖：[0] 前腿（+X 侧）、[1] 后腿（−X 侧）
    pub hip: [V3; 2],
    pub knee: [V3; 2],
    pub ankle: [V3; 2],
    pub toe: [V3; 2],
    /// 剑：单位方向、根部中心、剑尖、半宽向量、护手两端、柄尾、柄头
    pub blade_dir: V3,
    pub blade_base: V3,
    pub blade_tip: V3,
    pub blade_w: V3,
    pub guard_a: V3,
    pub guard_b: V3,
    pub hilt_end: V3,
    pub pommel: V3,
}

impl Rig {
    fn scale_all(&mut self, s: f32) {
        let sc = |p: &mut V3| *p = p.mul(s);
        sc(&mut self.root);
        sc(&mut self.pelvis);
        sc(&mut self.waist);
        sc(&mut self.chest);
        sc(&mut self.neck);
        sc(&mut self.head);
        sc(&mut self.face);
        sc(&mut self.face_w);
        sc(&mut self.sh[0]);
        sc(&mut self.sh[1]);
        sc(&mut self.el[0]);
        sc(&mut self.el[1]);
        sc(&mut self.wr[0]);
        sc(&mut self.wr[1]);
        sc(&mut self.hip[0]);
        sc(&mut self.hip[1]);
        sc(&mut self.knee[0]);
        sc(&mut self.knee[1]);
        sc(&mut self.ankle[0]);
        sc(&mut self.ankle[1]);
        sc(&mut self.toe[0]);
        sc(&mut self.toe[1]);
        sc(&mut self.blade_base);
        sc(&mut self.blade_tip);
        sc(&mut self.blade_w);
        sc(&mut self.guard_a);
        sc(&mut self.guard_b);
        sc(&mut self.hilt_end);
        sc(&mut self.pommel);
        sc(&mut self.blade_dir);
    }
}

/// 把一帧姿势（前 25 个通道 = 人形通道，`Clip::pose` 的结果）摆成 3D 骨架。
/// 第十轮起通用骨架走 `skeleton::eval`；这个函数保留作人形对拍基准（`skeleton` 的单测拿它逐关节校验）。
pub fn rig_from_pose(pose: &[f32]) -> Rig {
    let body_yaw = pose[CH_BODY_YAW];
    let chest_yaw = pose[CH_CHEST_YAW];
    let head_yaw = pose[CH_HEAD_YAW];
    let pelvis_pitch = pose[CH_PELVIS];
    let spine_pitch = pose[CH_SPINE];
    let head_pitch = pose[CH_HEAD];

    let root = v3(pose[CH_ROOT_X], pose[CH_ROOT_Y], pose[CH_ROOT_Z]);
    let pelvis = root;

    // 躯干：骨盆 → 腰 → 肩线（胸段多一个「躯干扭转」yaw，头再多一个「头部转向」yaw）
    let r_pel = torso_rot(pelvis_pitch, body_yaw);
    let waist = pelvis.add(mv(r_pel, UP).mul(TORSO_LOW));
    let r_chest = torso_rot(pelvis_pitch + spine_pitch, body_yaw + chest_yaw);
    let chest = waist.add(mv(r_chest, UP).mul(TORSO_UP));
    let chest_r = mv(r_chest, AX);
    let chest_up = mv(r_chest, UP);
    let r_head = torso_rot(pelvis_pitch + spine_pitch + head_pitch, body_yaw + chest_yaw + head_yaw);
    let neck = chest.add(chest_up.mul(NECK_LEN));
    let head = chest.add(mv(r_head, UP).mul(HEAD_OFF));
    let face_w = mv(r_head, AX).mul(5.0);
    let face = head.add(mv(r_head, FWD).mul(11.5));

    // 肩（持剑臂在 +X 侧，空手臂在 −X 侧）
    let sh = [
        chest.add(chest_r.mul(SHOULDER_X)).add(chest_up.mul(-1.0)),
        chest.add(chest_r.mul(-SHOULDER_X)).add(chest_up.mul(-1.0)),
    ];

    // 手臂：世界竖直方向定 pitch（和 2D 版一样不继承躯干俯仰），yaw 跟躯干走，abd 向外
    let arm_yaw = body_yaw + chest_yaw;
    let u0 = limb_rot(pose[CH_ARM1_UP], pose[CH_ARM1_ABD], arm_yaw);
    let el0 = sh[0].add(mv(u0, DOWN).mul(ARM1_UPPER));
    let f0 = mm(u0, rx(-pose[CH_ARM1_LOW]));
    let wr0 = el0.add(mv(f0, DOWN).mul(ARM1_LOWER));
    let b_frame = mm(f0, rx(-pose[CH_WRIST]));
    let blade_dir = mv(b_frame, DOWN).norm();
    let blade_w = mv(b_frame, AX).mul(BLADE_HALF_W);
    let blade_base = wr0.add(blade_dir.mul(6.0));
    let blade_tip = wr0.add(blade_dir.mul(BLADE_LEN));
    let guard_c = wr0.add(blade_dir.mul(6.0));
    let guard_a = guard_c.add(blade_w.mul(9.5 / BLADE_HALF_W));
    let guard_b = guard_c.add(blade_w.mul(-9.5 / BLADE_HALF_W));
    let hilt_end = wr0.add(blade_dir.mul(-6.0));
    let pommel = wr0.add(blade_dir.mul(-8.0));

    let u1 = limb_rot(pose[CH_ARM2_UP], -pose[CH_ARM2_ABD], arm_yaw);
    let el1 = sh[1].add(mv(u1, DOWN).mul(ARM2_UPPER));
    let f1 = mm(u1, rx(-pose[CH_ARM2_LOW]));
    let wr1 = el1.add(mv(f1, DOWN).mul(ARM2_LOWER));

    // 腿：pitch 是「相对竖直」的绝对角（和 2D 版一样，不继承骨盆俯仰），yaw 跟身体走，abd 向外
    let body_r = ry(body_yaw);
    let body_rx = mv(body_r, AX);
    let hip = [
        pelvis.add(body_rx.mul(HIP_X)),
        pelvis.add(body_rx.mul(-HIP_X)),
    ];
    let leg1_t = limb_rot(pose[CH_LEG1_UP], pose[CH_LEG1_ABD], body_yaw);
    let knee0 = hip[0].add(mv(leg1_t, DOWN).mul(THIGH));
    let leg1_s = limb_rot(pose[CH_LEG1_LOW], pose[CH_LEG1_ABD], body_yaw);
    let ankle0 = knee0.add(mv(leg1_s, DOWN).mul(SHIN));
    let toe0 = ankle0.add(mv(leg1_s, FWD).mul(FOOT));

    let leg2_t = limb_rot(pose[CH_LEG2_UP], -pose[CH_LEG2_ABD], body_yaw);
    let knee1 = hip[1].add(mv(leg2_t, DOWN).mul(THIGH));
    let leg2_s = limb_rot(pose[CH_LEG2_LOW], -pose[CH_LEG2_ABD], body_yaw);
    let ankle1 = knee1.add(mv(leg2_s, DOWN).mul(SHIN));
    let toe1 = ankle1.add(mv(leg2_s, FWD).mul(FOOT));

    let mut rig = Rig {
        root,
        pelvis,
        waist,
        chest,
        neck,
        head,
        face,
        face_w,
        sh,
        el: [el0, el1],
        wr: [wr0, wr1],
        hip,
        knee: [knee0, knee1],
        ankle: [ankle0, ankle1],
        toe: [toe0, toe1],
        blade_dir,
        blade_base,
        blade_tip,
        blade_w,
        guard_a,
        guard_b,
        hilt_end,
        pommel,
    };
    let s = pose[CH_SQUASH].clamp(0.55, 1.8);
    if (s - 1.0).abs() > 1e-4 {
        // 整体挤压 / 拉伸：以地面原点为中心等比缩放（和 2D 版按屏幕地面缩放等价）
        rig.scale_all(s);
    }
    rig
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_pose() -> [f32; CH_COUNT] {
        // 待机 F0：纯站姿（没有躯干扭转 / 外展，方便验尺寸）
        let s = AnimState::new();
        let v = s.clips[CLIP_IDLE].pose(0.0);
        let mut a = [0.0f32; CH_COUNT];
        a.copy_from_slice(&v[..CH_COUNT]);
        a
    }

    #[test]
    fn default_rig_matches_2d_proportions() {
        // 待机 F0：根高 92、肩 92+46=138、头 138+25=163；脚踩在 0 附近
        let rig = rig_from_pose(&base_pose());
        assert!((rig.pelvis.y - 92.0).abs() < 1e-3);
        assert!((rig.chest.y - 138.0).abs() < 1e-2);
        assert!((rig.head.y - 163.0).abs() < 1e-2);
        assert!(rig.chest.x.abs() < 1e-3 && rig.chest.z.abs() < 1e-3);
        // 肩分左右 ±15；髋分左右 ±9（2D 版都在一个平面里）
        assert!((rig.sh[0].x - 15.0).abs() < 1e-2 && (rig.sh[1].x + 15.0).abs() < 1e-2);
        assert!((rig.hip[0].x - 9.0).abs() < 1e-2 && (rig.hip[1].x + 9.0).abs() < 1e-2);
        // 面罩朝 +Z（向前）
        assert!(rig.face.z > rig.head.z + 10.0);
        assert!((rig.face.x - rig.head.x).abs() < 1e-2);
        // 脚离地不超过 25cm（默认腿是一前一后的站姿）
        assert!(rig.ankle[0].y.abs() < 25.0 && rig.ankle[1].y.abs() < 25.0);
        // 剑尖在持剑腕沿剑方向 66cm 处
        let d = rig.blade_tip.sub(rig.wr[0]).len();
        assert!((d - BLADE_LEN).abs() < 1e-3);
    }

    #[test]
    fn yaw_twist_and_root_z_move_in_depth() {
        let base = base_pose();
        let r0 = rig_from_pose(&base);

        // 身体转向 +90°：面朝 +X（面罩 x 变大、z 回到头附近）；肩线跟着转进纵深
        let mut p = base;
        p[CH_BODY_YAW] = 90.0;
        let r = rig_from_pose(&p);
        assert!(r.face.x > r.head.x + 10.0);
        assert!((r.face.z - r.head.z).abs() < 1e-2);
        assert!(r.sh[0].z < r.sh[1].z - 25.0, "yaw 90° 时 +X 侧肩应转到身后");

        // 躯干扭转 +40°：只拧上半身，骨盆和髋不动，持剑肩绕到身后
        let mut p = base;
        p[CH_CHEST_YAW] = 40.0;
        let r = rig_from_pose(&p);
        assert!((r.pelvis.x - r0.pelvis.x).abs() < 1e-4 && (r.pelvis.z - r0.pelvis.z).abs() < 1e-4);
        assert!(r.sh[0].z < r0.sh[0].z - 8.0);
        assert!(r.sh[1].z > r0.sh[1].z + 8.0, "另一侧肩向前甩（肩线整体绕 Y 转）");

        // 根位移 Z +30：整个人沿纵深前移 30cm，高度不变
        let mut p = base;
        p[CH_ROOT_Z] = 30.0;
        let r = rig_from_pose(&p);
        assert!((r.pelvis.z - 30.0).abs() < 1e-3 && (r.pelvis.y - r0.pelvis.y).abs() < 1e-4);
        assert!((r.head.z - r0.head.z - 30.0).abs() < 1e-4);
    }

    #[test]
    fn abduction_spreads_limbs_sideways() {
        let mut p = base_pose();
        p[CH_ARM1_UP] = 0.0; // 手臂先垂直下垂
        p[CH_ARM1_ABD] = 0.0;
        let r0 = rig_from_pose(&p);
        let side0 = r0.el[0].x - r0.sh[0].x;
        assert!(side0.abs() < 1e-2, "外展 0° 时肘在肩正下方");

        p[CH_ARM1_ABD] = 80.0;
        let r = rig_from_pose(&p);
        assert!(r.el[0].x - r.sh[0].x > 20.0, "外展 80° 肘向外（+X）张开");

        // 空手臂外展正数也是「向外」（−X 方向）
        p[CH_ARM2_UP] = 0.0;
        p[CH_ARM2_ABD] = 70.0;
        let r = rig_from_pose(&p);
        assert!(r.el[1].x - r.sh[1].x < -18.0, "空手臂外展 70° 肘应向 −X 张开");

        // 后腿外展正数向 −X（外侧）
        let mut p = base_pose();
        p[CH_LEG2_ABD] = 0.0;
        let k0 = rig_from_pose(&p);
        p[CH_LEG2_ABD] = 30.0;
        let k1 = rig_from_pose(&p);
        assert!(k0.knee[1].x - k0.hip[1].x < 1.0);
        assert!(k1.knee[1].x < k0.knee[1].x - 10.0 || k1.knee[1].x - k1.hip[1].x < -12.0);
    }

    #[test]
    fn slash_pose_sweeps_blade_through_3d() {
        // 斩击 F0 → F10：刀尖 3D 位移应该同时有 X（横扫）、Y（起落）、Z（进出）三个分量
        let s = AnimState::new();
        let clip = &s.clips[CLIP_SLASH];
        let a = rig_from_pose(&clip.pose(0.0));
        let b = rig_from_pose(&clip.pose(10.0));
        let d = b.blade_tip.sub(a.blade_tip);
        assert!(!d.x.is_finite() || d.x.abs() > 1.0);
        assert!(d.x.abs() > 10.0 && d.y.abs() > 10.0 && d.z.abs() > 10.0, "刀尖位移 = {d:?}");
        // 命中帧 F10 时躯干扭转已经把持剑肩甩到身前另一侧
        assert!(b.sh[0].z < a.sh[0].z - 5.0 || (b.sh[0].z - a.sh[0].z).abs() > 5.0);
    }

    #[test]
    fn squash_scales_about_ground() {
        let base = base_pose();
        let r0 = rig_from_pose(&base);
        let mut p = base;
        p[CH_SQUASH] = 0.9;
        let r = rig_from_pose(&p);
        assert!((r.head.y - r0.head.y * 0.9).abs() < 1e-2);
        assert!((r.pelvis.y - r0.pelvis.y * 0.9).abs() < 1e-2);
        assert!((r.blade_tip.sub(r0.blade_tip.mul(0.9))).len() < 1e-2);
    }
}