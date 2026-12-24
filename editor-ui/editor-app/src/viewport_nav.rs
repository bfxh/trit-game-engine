//! 主界面视口导航统一协议（第 67 轮）：场景 3D 视口与特效视口共用同一套鼠标规则。
//!
//! 统一后的规则（两个主界面完全一致）：
//! - 右键拖动 = 自由旋转视角（不自动吸附轴向）
//! - 中键拖动 / 按住空格 + 左键拖动 = 平移视角（无边界，不夹 ±6 m）
//! - 滚轮 = 推拉远近（宽范围 0.35–300 m / 场景 0.3–5000 m）
//! - 左键点空白区域 = 不改选中、不移动特效、不退出孤立（想看全部用「显示全部」/ Esc）
//! - 双击中键 = 视角复位
//!
//! 本文件只放与具体渲染器无关的纯计算，方便写单测锁住「两处用同一套规则」。

/// 主界面导航手势。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavGesture {
    /// 右键拖动：绕目标自由旋转（yaw / pitch）。
    Orbit,
    /// 中键或空格+左键拖动：平移视口目标。
    Pan,
}

/// 根据当前按键状态决定这一帧是不是导航手势。
/// 优先级：右键旋转 > 中键平移 > 空格+左键平移；其他情况都不是导航，交给选择 / 拖特效。
pub fn nav_gesture(
    secondary_down: bool,
    middle_down: bool,
    primary_down: bool,
    space_down: bool,
) -> Option<NavGesture> {
    if secondary_down {
        Some(NavGesture::Orbit)
    } else if middle_down {
        Some(NavGesture::Pan)
    } else if space_down && primary_down {
        Some(NavGesture::Pan)
    } else {
        None
    }
}

/// 归一化 yaw 到 [-180, 180)。
pub fn wrap_yaw(yaw: f32) -> f32 {
    if !yaw.is_finite() {
        return 0.0;
    }
    let mut y = yaw % 360.0;
    if y >= 180.0 {
        y -= 360.0;
    } else if y < -180.0 {
        y += 360.0;
    }
    y
}

/// 轨道拖动增量：横向拖改 yaw、纵向拖改 pitch（每像素 0.28° / 0.22°）。
/// 俯仰只保留 0..=89° 的几何保护（避免翻到地面以下），不做轴向吸附。
pub fn orbit_step(yaw: f32, pitch: f32, dx_px: f32, dy_px: f32) -> (f32, f32) {
    let y = wrap_yaw(yaw - dx_px * 0.28);
    let p = if pitch.is_finite() { pitch + dy_px * 0.22 } else { 24.0 };
    (y, p.clamp(0.0, 89.0))
}

/// 滚轮缩放：返回新的距离；正滚轮（向上）拉近，负滚轮推远。
/// 使用指数缩放，任意距离下手感一致；只保留防止除零的几何上下限，不设紧边界。
pub fn wheel_dist(dist: f32, scroll_y: f32, min: f32, max: f32) -> f32 {
    let d = if dist.is_finite() { dist } else { 5.4 };
    let s = if scroll_y.is_finite() { scroll_y } else { 0.0 };
    let e = (-s * 0.0018).clamp(-40.0, 40.0);
    (d * e.exp()).clamp(min, max)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gesture_priority_is_shared_by_scene_and_vfx() {
        assert_eq!(nav_gesture(true, true, true, true), Some(NavGesture::Orbit));
        assert_eq!(nav_gesture(false, true, true, true), Some(NavGesture::Pan));
        assert_eq!(nav_gesture(false, false, true, true), Some(NavGesture::Pan));
        assert_eq!(nav_gesture(false, false, true, false), None);
        assert_eq!(nav_gesture(false, false, false, true), None);
    }

    #[test]
    fn orbit_has_no_axis_snap_and_wheel_is_unbounded_within_geometry() {
        let (y, p) = orbit_step(18.0, 24.0, 100.0, 0.0);
        assert!((y - (-10.0)).abs() < 1e-4, "yaw={y}");
        assert!((p - 24.0).abs() < 1e-4);
        // 靠近正视图也不会被吸到 0°
        let (y2, _) = orbit_step(1.5, 2.0, 39.3, 0.0);
        assert!(y2.abs() > 0.2, "靠近 0° 不应自动吸附，实际 yaw={y2}");
        let near = wheel_dist(5.4, 5000.0, 0.35, 300.0);
        let far = wheel_dist(5.4, -5000.0, 0.35, 300.0);
        assert!((near - 0.35).abs() < 1e-4);
        assert!((far - 300.0).abs() < 1e-4);
        assert_eq!(wrap_yaw(180.0), -180.0);
        assert_eq!(wrap_yaw(-190.0), 170.0);
    }
}
