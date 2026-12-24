//! 动效 token：三档时长（90 / 140 / 200 ms）+ ease-out + 「减少动效」开关。
//!
//! 规矩（见 ui-review §H）：动效只解释「刚才发生了什么」——状态变化有连续过渡，
//! 不做常驻循环动画（发光 / 扫光 / 呼吸灯 = 塑料感来源）。
//! 打开「减少动效」后所有过渡时长归零，并同步把 egui 自带控件动画时间设为 0。

use egui::{Color32, Context, Id};

/// 悬停（hover）——直接喂给 egui `Style::animation_time`
pub const HOVER_MS: u32 = 90;
/// 选中 / 开关（chip、勾选）
pub const TOGGLE_MS: u32 = 140;
/// 弹层 / 抽屉 / 折叠面板
pub const POPUP_MS: u32 = 200;

fn reduced_id() -> Id {
    Id::new("ui-kit/reduced-motion")
}

/// 全局开关：减少动效。
pub fn set_reduced(ctx: &Context, on: bool) {
    ctx.data_mut(|d| d.insert_temp(reduced_id(), on));
    ctx.style_mut(|s| {
        s.animation_time = if on { 0.0 } else { HOVER_MS as f32 / 1000.0 };
    });
}

pub fn reduced(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(reduced_id()).unwrap_or(false))
}

/// 该档位的实际时长（秒）；减少动效时 = 0。
pub fn dur(ctx: &Context, ms: u32) -> f32 {
    if reduced(ctx) {
        0.0
    } else {
        ms as f32 / 1000.0
    }
}

/// 0→1 的布尔过渡（egui 自带的平滑插值）。
pub fn anim_bool(ctx: &Context, id: impl std::hash::Hash, value: bool, ms: u32) -> f32 {
    ctx.animate_bool_with_time(Id::new(id), value, dur(ctx, ms))
}

/// 数值过渡。
pub fn anim_value(ctx: &Context, id: impl std::hash::Hash, value: f32, ms: u32) -> f32 {
    ctx.animate_value_with_time(Id::new(id), value, dur(ctx, ms))
}

/// ease-out cubic：快进慢出。
pub fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// 颜色混合（gamma 空间线性插值）。
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    a.lerp_to_gamma(b, t.clamp(0.0, 1.0))
}