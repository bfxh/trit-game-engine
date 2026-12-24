//! 实时着色器特效（GLSL · eframe/glow 后端）：
//! - 25 套互不重复的程序化特效：相位护盾 / 传送门 / 等离子 / 极光 / 熔岩 / 霜环爆裂 /
//!   黑洞 / 冲击波 / 时空扭曲 / 赛博故障 / 全息 / 光束 / 星云 / 火焰漩涡 /
//!   闪电风暴 / 符文法阵 / 星尘 / 神圣光环 / 湮灭裂隙 / 水波 / 毒雾 / 水晶 /
//!   脉冲力场 / 火焰喷射 / 日冕爆发…
//! - 作为 `PaintCallback` 直接画进当前帧缓冲：视口、时间线合成画面、左栏缩略图共用同一套程序。
//! - 支持颜色 / 色相 / 饱和 / 冷暖、强度（亮度）、细节（噪声）、扭曲（湍流）、
//!   缩放 / 位置 / 旋转、内容拆分裁切与淡入淡出（gain_mul）。
//!
//! 约束：和液态玻璃一样只在 glow 后端生效；编译失败的着色器只记一次日志并跳过，不影响其他特效。

use eframe::egui::{self, Context, Id, PaintCallback, Rect, Shape};
use eframe::glow::HasContext as _;
use eframe::{egui_glow, glow};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use crate::vfx_render::VfxParams;

const STATE_ID: &str = "editor-app.shader-fx";

/// 一条着色器特效的静态定义。`body` 是 GLSL 片段函数体，必须定义
/// `vec4 effect(vec2 p, float t)`，返回直通色 `vec4(rgb, alpha)`；p ∈ 视口近似 [-1,1]（y 向上）。
#[derive(Clone, Copy)]
pub struct ShaderDef {
    pub id: u8,
    pub key: &'static str,
    pub zh: &'static str,
    pub en: &'static str,
    pub dur: f32,
    pub accent: [u8; 3],
    /// 舞台锚点高度（米）：浮空类 1.0 左右，贴地类 0.45 左右。
    pub anchor_y: f32,
    /// 画布世界半径（米）：决定视口 / 缩略图中的显示大小。
    pub world: f32,
    /// 默认用正常混合（需要黑芯压暗背景的特效为 true），其余默认加色。
    pub blend_normal: bool,
    pub body: &'static str,
}

/// 全部着色器特效（顺序即库内顺序；key 稳定，存档 / 收藏都按 key 走）。
pub fn defs() -> &'static [ShaderDef] {
    &ALL
}

pub fn def(id: u8) -> Option<&'static ShaderDef> {
    ALL.get(id as usize).filter(|d| d.id == id)
}

// ───────────────────────── 公共 GLSL 头 ─────────────────────────

const GLSL_PRELUDE: &str = r#"
float h11(float n) { return fract(sin(n * 127.1 + 3.7) * 43758.5453123); }
float h21(vec2 p) {
    p = fract(p * vec2(123.34, 456.21));
    p += dot(p, p + 45.32);
    return fract(p.x * p.y);
}
vec2 h22(vec2 p) {
    float n = h21(p);
    return vec2(n, h21(p + n * 37.17 + 11.3));
}
float vnoise(vec2 p) {
    vec2 i = floor(p), f = fract(p);
    f = f * f * (3.0 - 2.0 * f);
    float a = h21(i), b = h21(i + vec2(1.0, 0.0));
    float c = h21(i + vec2(0.0, 1.0)), d = h21(i + vec2(1.0, 1.0));
    return mix(mix(a, b, f.x), mix(c, d, f.x), f.y);
}
float fbm(vec2 p) {
    float s = 0.0, a = 0.5;
    mat2 m = mat2(1.6, 1.2, -1.2, 1.6);
    float decay = 0.40 + 0.20 * clamp(u_detail, 0.0, 1.0);
    for (int i = 0; i < 5; i++) {
        s += a * vnoise(p);
        p = m * p + vec2(1.7, 9.2);
        a *= decay;
    }
    return s;
}
float fbm3(vec2 p) {
    float s = 0.0, a = 0.5;
    mat2 m = mat2(1.6, 1.2, -1.2, 1.6);
    for (int i = 0; i < 3; i++) {
        s += a * vnoise(p);
        p = m * p + vec2(1.7, 9.2);
        a *= 0.5;
    }
    return s;
}
mat2 rot(float a) { float c = cos(a), s = sin(a); return mat2(c, -s, s, c); }
float sdCircle(vec2 p, float r) { return length(p) - r; }
float sdBox(vec2 p, vec2 b) { vec2 d = abs(p) - b; return length(max(d, 0.0)) + min(max(d.x, d.y), 0.0); }
float glow(float d, float w) { return w * w / (d * d + w * w); }
float ring(float r, float w) { return smoothstep(w, 0.0, abs(r)); }
float sat(float x) { return clamp(x, 0.0, 1.0); }
float hexGrid(vec2 p) {
    p.x *= 0.57735026919;
    p.y += mod(floor(p.x), 2.0) * 0.5;
    p = abs(fract(p) - 0.5);
    return abs(max(p.x * 1.5 + p.y, p.y * 2.0) - 1.0);
}
"#;

const GLSL_VS: &str = r#"
uniform vec4 u_rect;
uniform vec2 u_screen;
out vec2 v_uv;
void main() {
    vec2 uv = vec2(float(gl_VertexID & 1), float((gl_VertexID >> 1) & 1));
    v_uv = uv;
    vec2 px = u_rect.xy + uv * u_rect.zw;
    gl_Position = vec4(px / u_screen * 2.0 - 1.0, 0.0, 1.0);
}
"#;

const GLSL_FRAME_HEAD: &str = r#"
in vec2 v_uv;
out vec4 o_fx;
uniform float u_time;
uniform float u_aspect;
uniform float u_rot;
uniform float u_seed;
uniform float u_intensity;
uniform float u_detail;
uniform float u_warp;
uniform vec3 u_color;
uniform vec3 u_color2;
uniform vec3 u_hi;
uniform vec4 u_crop;
"#;

fn fragment_source(header: &str, body: &str) -> String {
    format!(
        "{header}{GLSL_FRAME_HEAD}{GLSL_PRELUDE}{body}\n\
void main() {{\n\
    vec2 uv = v_uv;\n\
    float vy = 1.0 - uv.y;\n\
    if (uv.x < u_crop.x || uv.x > u_crop.z || vy < u_crop.y || vy > u_crop.w) discard;\n\
    vec2 p = (uv * 2.0 - 1.0) * vec2(u_aspect, 1.0);\n\
    float w = clamp(u_warp, 0.0, 1.0);\n\
    vec2 pw = p + w * 0.10 * vec2(sin(p.y * 3.7 + u_time * 1.2 + u_seed), cos(p.x * 3.3 - u_time * 1.0 + u_seed * 1.7));\n\
    p = rot(-u_rot) * pw;\n\
    vec4 c = effect(p, u_time);\n\
    c.rgb = max(c.rgb, 0.0) * u_intensity;\n\
    c.a = clamp(c.a, 0.0, 1.0);\n\
    vec2 edge = abs(uv * 2.0 - 1.0);\n\
    float fade = 1.0 - smoothstep(0.88, 1.0, max(edge.x, edge.y));\n\
    o_fx = vec4(c.rgb * c.a * fade, c.a * fade);\n\
}}\n"
    )
}

// ───────────────────────── 25 套 GLSL 特效 ─────────────────────────

pub static ALL: [ShaderDef; 25] = [
    ShaderDef {
        id: 0,
        key: "shader.energy_shield",
        zh: "相位护盾",
        en: "Energy Shield",
        dur: 2.4,
        accent: [90, 190, 255],
        anchor_y: 1.05,
        world: 1.55,
        blend_normal: false,
        body: r#"
vec4 effect(vec2 p, float t) {
    float r = length(p);
    float wob = 0.025 * sin(p.x * 9.0 + t * 2.1) * sin(p.y * 7.0 - t * 1.7);
    float rr = r + wob;
    float edge = smoothstep(0.93, 0.78, rr);
    float shell = edge * smoothstep(0.45, 0.86, rr);
    vec2 q = p + 0.04 * vec2(sin(p.y * 5.0 + t), cos(p.x * 5.0 - t));
    float hx = hexGrid(q * 7.5 + vec2(0.0, t * 0.16));
    float lines = smoothstep(0.085, 0.015, hx) * edge;
    float cells = smoothstep(0.24, 0.02, hx) * smoothstep(0.86, 0.3, r);
    float ripple = ring(r - (0.32 + 0.34 * (0.5 + 0.5 * sin(t * 1.4 + 0.6))), 0.035) * edge;
    float scan = smoothstep(0.06, 0.0, abs(p.y - 0.7 * sin(t * 0.9))) * edge * 0.35;
    vec3 col = mix(u_color2, u_color, 0.35 + 0.65 * cells);
    col = mix(col, u_hi, clamp(ripple * 0.8 + scan, 0.0, 1.0));
    float a = clamp(shell * 0.22 + cells * 0.22 + lines * 0.62 + ripple * 0.8 + scan * 0.55, 0.0, 1.0);
    return vec4(col, a);
}
"#,
    },
    ShaderDef {
        id: 1,
        key: "shader.portal",
        zh: "传送门",
        en: "Portal",
        dur: 2.8,
        accent: [170, 95, 255],
        anchor_y: 1.05,
        world: 1.55,
        blend_normal: false,
        body: r#"
vec4 effect(vec2 p, float t) {
    vec2 q = rot(t * 0.35) * p;
    float r = length(q);
    float ang = atan(q.y, q.x);
    float swirl = sin(ang * 3.0 + r * 8.0 - t * 4.2);
    float n = fbm(vec2(ang * 2.2 + t * 0.35, r * 5.0 - t * 1.5));
    float disc = smoothstep(0.88, 0.76, r) * smoothstep(0.14, 0.52, r);
    float vortex = smoothstep(0.24, 0.92, n + swirl * 0.2);
    float outer = ring(r - 0.80, 0.055) + 0.45 * ring(r - 0.88, 0.02);
    float halo = exp(-abs(r - 0.80) * 9.0) * 0.35;
    float core = exp(-r * r * 22.0);
    vec3 col = mix(u_color2, u_color, vortex);
    col += u_color2 * pow(max(0.0, 1.0 - r / 0.9), 5.0) * 0.5;
    col = mix(col, u_hi, clamp(outer * 0.8 + core, 0.0, 1.0));
    float dark = smoothstep(0.46, 0.10, r) * 0.55;
    col *= 1.0 - dark;
    float a = clamp(disc * vortex * 0.95 + outer + halo + core * 0.9, 0.0, 1.0);
    return vec4(col, a);
}
"#,
    },
    ShaderDef {
        id: 2,
        key: "shader.plasma_orb",
        zh: "等离子球",
        en: "Plasma Orb",
        dur: 2.2,
        accent: [120, 230, 255],
        anchor_y: 1.05,
        world: 1.45,
        blend_normal: false,
        body: r#"
vec4 effect(vec2 p, float t) {
    float r = length(p);
    float core = smoothstep(0.86, 0.05, r);
    float n = fbm(p * 3.5 + vec2(t * 0.45, -t * 0.35));
    float arcs = 0.0;
    for (int i = 0; i < 4; i++) {
        float fi = float(i);
        vec2 q = rot(t * (0.4 + fi * 0.17) + fi * 1.3) * p;
        float w = abs(q.y - sin(q.x * (4.0 + fi) + t * 3.0 + fi) * 0.22 - sin(q.x * 9.0 + fi) * 0.06);
        arcs += 0.045 / (w * w + 0.012) * smoothstep(0.95, 0.35, abs(q.x));
    }
    float shell = smoothstep(0.90, 0.72, r) * smoothstep(0.58, 0.86, r);
    float rim = smoothstep(0.07, 0.0, abs(r - 0.88));
    vec3 col = mix(u_color2, u_color, smoothstep(0.1, 0.9, n + core * 0.5));
    col = mix(col, u_hi, clamp(core * core * 0.8 + arcs * 0.45, 0.0, 1.0));
    float a = clamp(core * 0.26 + shell * 0.35 + rim * 0.7 + arcs * 0.55 + exp(-r * r * 9.0) * 0.25, 0.0, 1.0);
    return vec4(col, a) * smoothstep(1.05, 0.94, r);
}
"#,
    },
    ShaderDef {
        id: 3,
        key: "shader.aurora",
        zh: "极光帷幕",
        en: "Aurora Curtain",
        dur: 2.8,
        accent: [80, 255, 190],
        anchor_y: 1.08,
        world: 1.65,
        blend_normal: false,
        body: r#"
vec4 effect(vec2 p, float t) {
    float x = p.x, y = p.y;
    float wav = sin(x * 3.2 + t * 0.5) * 0.22
              + sin(x * 7.1 - t * 0.8) * 0.10
              + (fbm(vec2(x * 2.0 + t * 0.15, t * 0.25)) - 0.5) * 0.32;
    float curtain = 0.0;
    for (int i = 0; i < 4; i++) {
        float fi = float(i);
        float bx = -0.62 + fi * 0.40 + wav * (0.55 + fi * 0.12);
        float band = exp(-pow((x - bx) * 3.0, 2.0));
        float h = 0.42 + 0.30 * sin(x * 4.0 + t * 0.7 + fi * 1.7);
        float vert = smoothstep(-0.98, h, y) * smoothstep(1.02, h, y);
        float streak = 0.5 + 0.5 * vnoise(vec2(x * 24.0 + fi * 3.0, y * 4.0 - t * 1.5));
        curtain += band * vert * (0.55 + 0.65 * streak);
    }
    curtain = smoothstep(0.12, 1.35, curtain + (fbm(vec2(x * 3.0, y * 2.0 + t * 0.2)) - 0.5) * 0.3);
    vec3 col = mix(u_color2, u_color, smoothstep(-0.3, 0.9, y));
    col = mix(col, u_hi, curtain * 0.35);
    float a = curtain * 0.82 * smoothstep(1.02, 0.86, max(abs(x), abs(y)));
    return vec4(col, a);
}
"#,
    },
    ShaderDef {
        id: 4,
        key: "shader.lava_flow",
        zh: "熔岩地脉",
        en: "Lava Flow",
        dur: 2.8,
        accent: [255, 120, 40],
        anchor_y: 0.60,
        world: 1.55,
        blend_normal: true,
        body: r#"
vec4 effect(vec2 p, float t) {
    vec2 q = p * 2.6 + vec2(t * 0.08, 0.0);
    float n1 = fbm(q + vec2(0.0, t * 0.16));
    float n2 = fbm(q * 2.15 - vec2(t * 0.20, 0.0));
    float c1 = smoothstep(0.055, 0.0, abs(n1 - 0.5));
    float c2 = smoothstep(0.035, 0.0, abs(n2 - 0.5));
    float crack = clamp(c1 + c2 * 0.8, 0.0, 1.0);
    float heat = 0.62 + 0.38 * sin(t * 2.0 + p.y * 7.0 + n1 * 4.0);
    float mask = smoothstep(1.02, 0.52, length(p));
    float hot = smoothstep(0.35, 0.9, n1 * 0.6 + n2 * 0.55);
    vec3 rock = mix(u_color2 * 0.22, u_color2 * 0.04, n1);
    vec3 magma = mix(u_color * 0.65, u_hi, clamp(hot * 0.8 + c1 * 0.4, 0.0, 1.0));
    vec3 col = mix(rock + u_color * 0.06, magma, clamp(crack * 1.25 + hot * 0.35, 0.0, 1.0));
    col *= 0.75 + 0.45 * heat * crack;
    float a = mask * clamp(0.55 + crack * 0.45 + hot * 0.15, 0.0, 1.0);
    return vec4(col, a);
}
"#,
    },
    ShaderDef {
        id: 5,
        key: "shader.frost_nova",
        zh: "霜环爆裂",
        en: "Frost Nova",
        dur: 2.4,
        accent: [150, 225, 255],
        anchor_y: 0.90,
        world: 1.60,
        blend_normal: false,
        body: r#"
vec4 effect(vec2 p, float t) {
    float r = length(p);
    float a = atan(p.y, p.x);
    float spikes = pow(max(0.0, abs(sin(a * 6.0 + sin(r * 5.0 - t * 0.8) * 0.22))), 5.0);
    float shard = smoothstep(0.94, 0.22, r) * pow(max(0.0, 1.0 - r), 1.3) * spikes * 1.9;
    float frost = smoothstep(0.52, 0.86, fbm(p * 4.0 + vec2(t * 0.12, -t * 0.08))) * smoothstep(0.95, 0.30, r);
    float rw = ring(r - (0.84 + 0.04 * sin(t * 1.5 + a * 5.0)), 0.05);
    float core = exp(-r * r * 12.0);
    vec3 col = mix(u_color, u_hi, clamp(shard * 0.8 + frost * 0.55 + core, 0.0, 1.0));
    col += u_color2 * frost * 0.25;
    float alpha = clamp(shard * 0.85 + frost * 0.5 + rw * 0.7 + core * 0.5, 0.0, 1.0) * smoothstep(1.02, 0.84, r);
    return vec4(col, alpha);
}
"#,
    },
    ShaderDef {
        id: 6,
        key: "shader.black_hole",
        zh: "黑洞引力",
        en: "Black Hole",
        dur: 2.8,
        accent: [255, 140, 60],
        anchor_y: 1.05,
        world: 1.55,
        blend_normal: true,
        body: r#"
vec4 effect(vec2 p, float t) {
    vec2 q = rot(t * 0.55) * p;
    float r = length(q);
    float a = atan(q.y, q.x);
    float disk = smoothstep(0.98, 0.45, r) * smoothstep(0.34, 0.46, r);
    float swirl = fbm(vec2(a * 1.8 + 4.0 / (r + 0.25) - t * 0.8, r * 4.0 - t * 0.5));
    float band = pow(max(0.0, 0.5 + 0.5 * sin(a * 2.0 + 7.0 / (r + 0.1) - t * 2.4 + swirl * 2.2)), 2.0);
    float photon = ring(r - 0.355, 0.028);
    float core = smoothstep(0.36, 0.30, r);
    vec3 col = mix(u_color2 * 0.85, u_color, swirl);
    col = mix(col, u_hi, clamp(band * 0.8 + photon, 0.0, 1.0));
    col = mix(col, vec3(0.0), core);
    float disk_a = clamp(disk * band * 0.95 + photon * 1.0, 0.0, 1.0);
    float alpha = max(disk_a, core);
    return vec4(col, alpha) * smoothstep(1.05, 0.95, r);
}
"#,
    },
    ShaderDef {
        id: 7,
        key: "shader.shockwave",
        zh: "冲击波",
        en: "Shockwave",
        dur: 1.8,
        accent: [255, 210, 110],
        anchor_y: 0.85,
        world: 1.65,
        blend_normal: false,
        body: r#"
vec4 effect(vec2 p, float t) {
    float r = length(p);
    float ph = fract(t * 0.55);
    float R = mix(0.14, 0.94, ph);
    float w = 0.055 + 0.18 * ph;
    float shock = smoothstep(w, 0.0, abs(r - R));
    float echo = 0.0;
    for (int i = 1; i < 4; i++) {
        float fi = float(i);
        echo += smoothstep(0.032, 0.0, abs(r - R + fi * 0.11 * (1.0 - ph))) * (0.45 - fi * 0.08);
    }
    float streak = 0.62 + 0.38 * sin(atan(p.y, p.x) * 18.0 + t * 2.0);
    float core = exp(-r * r * 15.0) * (1.0 - ph) * 0.6;
    vec3 col = mix(u_color, u_hi, clamp(shock + core, 0.0, 1.0));
    float a = clamp(shock * 1.1 * streak + echo * 0.55 + core, 0.0, 1.0) * (1.0 - ph * 0.35) * smoothstep(1.02, 0.88, r);
    return vec4(col, a);
}
"#,
    },
    ShaderDef {
        id: 8,
        key: "shader.warp_rift",
        zh: "时空扭曲",
        en: "Warp Rift",
        dur: 2.6,
        accent: [170, 120, 255],
        anchor_y: 1.0,
        world: 1.55,
        blend_normal: false,
        body: r#"
vec4 effect(vec2 p, float t) {
    vec2 c1 = vec2(0.34 * sin(t * 0.7), 0.22 * cos(t * 0.9));
    float d = length(p - c1);
    float bend = 0.22 / (d * d + 0.16);
    vec2 q = rot(bend * 0.9 + t * 0.12) * p;
    vec2 g = abs(fract(q * 4.5 + 0.5) - 0.5);
    float lines = smoothstep(0.065, 0.0, min(g.x, g.y));
    float ringw = ring(length(p) - 0.72 - 0.05 * sin(atan(p.y, p.x) * 5.0 + t * 1.4), 0.05);
    float spiral = smoothstep(0.10, 0.0, abs(fract(length(p) * 3.6 - atan(p.y, p.x) * 0.5 - t * 0.6) - 0.5)) * 0.55;
    vec3 col = mix(u_color2, u_color, clamp(lines + spiral * 0.5, 0.0, 1.0));
    col = mix(col, u_hi, clamp(ringw * 0.9 + spiral * 0.25, 0.0, 1.0));
    float a = clamp(lines * 0.58 + ringw * 0.9 + spiral * 0.5, 0.0, 1.0) * smoothstep(1.02, 0.84, length(p));
    return vec4(col, a);
}
"#,
    },
    ShaderDef {
        id: 9,
        key: "shader.cyber_glitch",
        zh: "赛博故障",
        en: "Cyber Glitch",
        dur: 1.8,
        accent: [255, 70, 180],
        anchor_y: 1.05,
        world: 1.50,
        blend_normal: false,
        body: r#"
vec4 effect(vec2 p, float t) {
    vec2 q = p;
    float slice = floor(q.y * 16.0 + t * 9.0);
    float shift = (h21(vec2(slice, floor(t * 12.0))) - 0.5) * 0.42;
    float jump = step(0.58, h21(vec2(floor(t * 9.0), slice * 0.37)));
    q.x += shift * jump;
    float band = smoothstep(0.42, 0.0, abs(fract(q.y * 3.0 - t * 0.8) - 0.5));
    float scan = 0.5 + 0.5 * sin(q.y * 90.0 + t * 20.0);
    float blocks = step(0.84, h21(floor(q * vec2(9.0, 6.0)) + floor(t * 8.0)));
    float lines = smoothstep(0.06, 0.0, abs(fract(q.y * 9.0 + t * 1.5) - 0.5));
    float core = smoothstep(0.86, 0.25, length(q * vec2(1.15, 0.85)));
    float edge = smoothstep(0.08, 0.0, abs(length(q * vec2(1.15, 0.85)) - 0.78));
    vec3 col = mix(u_color2, u_color, lines * 0.7 + band * 0.4);
    col = mix(col, u_hi, clamp(blocks * 0.75 + edge * 0.55, 0.0, 1.0));
    col.r += 0.55 * jump * band;
    col.b += 0.35 * (1.0 - jump) * band;
    col *= 0.75 + 0.35 * scan;
    float a = clamp((lines * 0.5 + band * 0.32 + blocks * 0.45 + edge * 0.5) * core + blocks * 0.25 * core, 0.0, 1.0);
    return vec4(col, a);
}
"#,
    },
    ShaderDef {
        id: 10,
        key: "shader.hologram",
        zh: "全息投影",
        en: "Hologram",
        dur: 2.2,
        accent: [80, 255, 220],
        anchor_y: 1.05,
        world: 1.45,
        blend_normal: false,
        body: r#"
vec4 effect(vec2 p, float t) {
    float r = length(p);
    float flick = 0.88 + 0.08 * sin(t * 37.0) + 0.04 * sin(t * 71.0);
    float lat = abs(fract(p.y * 10.0 - t * 1.2) - 0.5);
    float lon = abs(fract(atan(p.y, p.x) / 6.2831853 * 12.0 + t * 0.08) - 0.5);
    float sphere = smoothstep(0.90, 0.86, r);
    float wire = (smoothstep(0.085, 0.0, lat) + smoothstep(0.12, 0.0, lon) * smoothstep(0.95, 0.65, r)) * sphere;
    float scan = smoothstep(0.055, 0.0, abs(p.y - 0.72 * sin(t * 1.4)));
    float rim = ring(r - 0.84, 0.035);
    float base = exp(-pow((p.y + 0.86) * 8.0, 2.0)) * smoothstep(0.55, 0.0, abs(p.x));
    float bars = step(0.74, h21(vec2(floor(p.y * 26.0), floor(t * 10.0)))) * smoothstep(0.7, 0.15, r) * 0.25;
    vec3 col = mix(u_color, u_hi, clamp(scan + rim + base * 0.7, 0.0, 1.0));
    col = mix(col, u_color2, wire * 0.25);
    float a = clamp((wire * 0.52 + scan * 0.72 + rim * 0.72 + base * 0.85 + bars) * flick, 0.0, 1.0)
            * smoothstep(1.02, 0.90, r);
    return vec4(col, a);
}
"#,
    },
    ShaderDef {
        id: 11,
        key: "shader.energy_beam",
        zh: "能量光束",
        en: "Energy Beam",
        dur: 2.0,
        accent: [120, 200, 255],
        anchor_y: 1.0,
        world: 1.55,
        blend_normal: false,
        body: r#"
vec4 effect(vec2 p, float t) {
    float ax = abs(p.x + 0.045 * sin(p.y * 4.0 + t * 2.2));
    float core = exp(-ax * ax * 95.0);
    float halo = 0.08 / (ax * ax + 0.032);
    float fall = smoothstep(1.02, 0.55, abs(p.y));
    float pulse = 0.72 + 0.28 * sin(p.y * 9.0 - t * 7.0);
    float base = exp(-pow((p.y + 0.74) * 4.0, 2.0) - ax * ax * 12.0);
    float motes = pow(max(0.0, vnoise(p * vec2(26.0, 5.0) + vec2(0.0, -t * 2.4))), 6.0) * 0.8;
    float helix = exp(-pow(ax - 0.16 - 0.05 * sin(p.y * 10.0 - t * 5.0), 2.0) * 45.0) * fall * 0.6;
    vec3 col = mix(u_color, u_hi, clamp(core * 0.9 + base * 0.75 + helix * 0.4, 0.0, 1.0));
    float a = clamp((core * 1.15 + halo * 0.38 + helix * 0.6) * fall * pulse + base * 0.85 + motes * 0.4, 0.0, 1.0);
    a *= smoothstep(1.02, 0.92, max(abs(p.x), abs(p.y)));
    return vec4(col, a);
}
"#,
    },
    ShaderDef {
        id: 12,
        key: "shader.nebula",
        zh: "星云涌动",
        en: "Nebula",
        dur: 2.8,
        accent: [200, 100, 255],
        anchor_y: 1.05,
        world: 1.60,
        blend_normal: false,
        body: r#"
vec4 effect(vec2 p, float t) {
    vec2 q = p * 1.8 + vec2(t * 0.12, -t * 0.08);
    float n = fbm(q + fbm(q * 1.4 + vec2(t * 0.10)) * 0.8);
    float n2 = fbm(q * 2.1 - vec2(t * 0.15));
    float cloud = smoothstep(0.36, 0.86, n * 0.7 + n2 * 0.52);
    float mask = smoothstep(1.02, 0.32, length(p));
    vec3 col = mix(u_color2, u_color, smoothstep(0.22, 0.82, n2));
    col = mix(col, u_hi, pow(cloud, 3.0) * 0.75);
    vec2 sg = floor(p * 72.0);
    float star = pow(h21(sg + 3.1), 40.0) * 3.5 * (0.65 + 0.35 * sin(t * 4.0 + h21(sg) * 20.0));
    col += u_hi * star;
    float a = clamp(cloud * 0.55 + star * 0.5, 0.0, 1.0) * mask;
    return vec4(col, a);
}
"#,
    },
    ShaderDef {
        id: 13,
        key: "shader.flame_vortex",
        zh: "烈焰漩涡",
        en: "Flame Vortex",
        dur: 2.2,
        accent: [255, 110, 40],
        anchor_y: 1.0,
        world: 1.55,
        blend_normal: false,
        body: r#"
vec4 effect(vec2 p, float t) {
    float r = length(p);
    float a = atan(p.y, p.x);
    vec2 q = vec2(a * 1.5 + r * 3.5 - t * 1.6, r * 2.8 - t * 0.7);
    float n = fbm(q * 1.6 + fbm(q * 2.0) * 0.5);
    float arms = pow(max(0.0, sin(a * 3.0 + r * 6.0 - t * 4.0 + n * 3.5)), 2.5);
    float body = smoothstep(0.94, 0.2, r) * arms;
    float core = exp(-r * r * 14.0);
    vec3 col = mix(u_color2, u_color, smoothstep(0.15, 0.9, n + arms * 0.3));
    col = mix(col, u_hi, clamp(core * 1.15 + arms * arms * 0.55, 0.0, 1.0));
    float alpha = clamp(body * 1.05 + core * 0.8, 0.0, 1.0) * smoothstep(1.02, 0.86, r);
    return vec4(col, alpha);
}
"#,
    },
    ShaderDef {
        id: 14,
        key: "shader.lightning_storm",
        zh: "闪电风暴",
        en: "Lightning Storm",
        dur: 1.8,
        accent: [180, 220, 255],
        anchor_y: 1.05,
        world: 1.60,
        blend_normal: false,
        body: r#"
float bolt(vec2 p, float seed, float t) {
    float y = p.y + 0.12 * sin(t * 1.7 + seed);
    float jag = (vnoise(vec2(y * 7.0 + t * 6.0, seed * 3.1)) - 0.5) * 0.34
              + (vnoise(vec2(y * 19.0 - t * 4.0, seed)) - 0.5) * 0.12;
    float off = 0.26 * sin(seed * 4.0 + t * 0.6);
    float d = abs(p.x - off - jag);
    return 0.012 / (d * d + 0.0035);
}
vec4 effect(vec2 p, float t) {
    float r = length(p);
    float f1 = 0.55 + 0.45 * pow(max(0.0, sin(t * 13.0 + 0.3)), 6.0);
    float f2 = 0.45 + 0.55 * pow(max(0.0, sin(t * 17.0 + 2.1)), 8.0);
    float f3 = 0.40 + 0.60 * pow(max(0.0, sin(t * 11.0 + 4.3)), 6.0);
    float b1 = bolt(p, 1.0 + floor(t * 6.0) * 0.07, t);
    float b2 = bolt(p, 2.3 + floor(t * 8.0) * 0.05, t) * 0.8;
    float b3 = bolt(p, 4.1 + floor(t * 5.0) * 0.06, t) * 0.65;
    float arcs = clamp(b1 * f1 + b2 * f2 + b3 * f3, 0.0, 1.6);
    float mask = smoothstep(1.02, 0.86, max(abs(p.x), abs(p.y)));
    float flash = exp(-r * r * 2.2) * (0.08 + 0.14 * f1);
    vec3 col = mix(u_color, u_hi, clamp(arcs, 0.0, 1.0));
    float a = clamp(arcs * 0.85 + flash, 0.0, 1.0) * mask;
    return vec4(col, a);
}
"#,
    },
    ShaderDef {
        id: 15,
        key: "shader.rune_matrix",
        zh: "符文法阵",
        en: "Rune Matrix",
        dur: 2.6,
        accent: [255, 190, 80],
        anchor_y: 0.75,
        world: 1.55,
        blend_normal: false,
        body: r#"
vec4 effect(vec2 p, float t) {
    vec2 q = rot(t * 0.22) * p;
    float r = length(q);
    float a = atan(q.y, q.x);
    float ring1 = ring(r - 0.84, 0.022);
    float ring2 = ring(r - 0.64, 0.016);
    float ring3 = ring(r - 0.34, 0.018);
    float ticks = smoothstep(0.24, 0.12, abs(fract(a / 6.2831853 * 36.0) - 0.5)) * smoothstep(0.88, 0.86, r) * smoothstep(0.80, 0.82, r);
    float glyph = step(0.5, h21(vec2(floor(a / 6.2831853 * 28.0), 2.7))) * smoothstep(0.79, 0.77, r) * smoothstep(0.68, 0.70, r);
    vec2 q2 = rot(t * 0.42) * p;
    float sq = smoothstep(0.055, 0.0, abs(sdBox(q2, vec2(0.42))));
    float star = ring(r - 0.50 - 0.15 * cos(a * 5.0 + t * 0.55), 0.045);
    float pulse = 0.75 + 0.25 * sin(t * 3.2);
    vec3 col = mix(u_color, u_hi, clamp(ring1 + sq + star, 0.0, 1.0));
    col = mix(col, u_color2, clamp(glyph * 0.8, 0.0, 1.0));
    col *= 0.7 + 0.5 * pulse;
    float alpha = clamp(ring1 * 0.8 + ring2 * 0.55 + ring3 * 0.65 + ticks * 0.65 + glyph * 0.7 + sq * 0.6 + star * 0.8, 0.0, 1.0);
    alpha *= smoothstep(1.02, 0.93, r);
    return vec4(col, alpha);
}
"#,
    },
    ShaderDef {
        id: 16,
        key: "shader.stardust",
        zh: "粒子星尘",
        en: "Stardust",
        dur: 2.4,
        accent: [255, 225, 160],
        anchor_y: 1.05,
        world: 1.55,
        blend_normal: false,
        body: r#"
float starLayer(vec2 p, float t, float scale, float seed) {
    vec2 g = rot(seed) * (p * scale);
    vec2 id = floor(g);
    vec2 f = fract(g) - 0.5;
    float rnd = h21(id + vec2(seed * 7.1));
    vec2 off = (h22(id + vec2(seed)) - 0.5) * 0.62;
    float tw = pow(max(0.0, sin(t * (2.0 + rnd * 4.0) + rnd * 20.0)), 8.0);
    float d = length(f - off);
    return tw * smoothstep(0.13, 0.0, d);
}
vec4 effect(vec2 p, float t) {
    float r = length(p);
    float a = t * 0.15 + r * 0.8;
    vec2 q = rot(a) * p;
    float s1 = starLayer(q, t, 6.0, 0.0);
    float s2 = starLayer(rot(-a * 1.8) * p, t * 0.7, 9.5, 4.3) * 0.7;
    float dust = pow(max(0.0, vnoise(q * 14.0 + t * 0.2)), 8.0) * 0.35;
    float glow_c = exp(-r * r * 5.0) * 0.12;
    vec3 col = mix(u_color, u_hi, clamp(s1 + s2, 0.0, 1.0));
    float alpha = clamp(s1 * 1.3 + s2 * 0.9 + dust + glow_c, 0.0, 1.0) * smoothstep(1.02, 0.30, r);
    return vec4(col, alpha);
}
"#,
    },
    ShaderDef {
        id: 17,
        key: "shader.divine_aura",
        zh: "神圣光环",
        en: "Divine Aura",
        dur: 2.4,
        accent: [255, 225, 140],
        anchor_y: 1.05,
        world: 1.55,
        blend_normal: false,
        body: r#"
vec4 effect(vec2 p, float t) {
    float r = length(p);
    float halo = ring(r - 0.56, 0.032) + 0.45 * ring(r - 0.68, 0.014);
    float rays = 0.0;
    for (int i = 0; i < 4; i++) {
        float fi = float(i);
        float ang = atan(p.y, p.x);
        rays += pow(max(0.0, sin(ang * (5.0 + fi * 2.0) + sin(t * 0.9 + fi) * 0.8 + fi * 1.3)), 9.0);
    }
    float rayMask = smoothstep(1.0, 0.18, r) * smoothstep(0.10, 0.45, r) * (0.65 + 0.35 * sin(t * 2.0 + r * 4.0));
    float veil = smoothstep(0.88, 0.2, length(p * vec2(1.0, 0.62))) * 0.35;
    float core = exp(-r * r * 10.0);
    float motes = pow(max(0.0, vnoise(vec2(p.x * 18.0, p.y * 6.0 - t * 1.6))), 7.0) * 0.55;
    vec3 col = mix(u_color, u_hi, clamp(halo + core + motes, 0.0, 1.0));
    col += u_color2 * veil * 0.45;
    float a = clamp(halo * 0.85 + veil * 0.25 + core * 0.45 + rays * rayMask * 0.26 + motes * 0.5, 0.0, 1.0)
            * smoothstep(1.02, 0.84, r);
    return vec4(col, a);
}
"#,
    },
    ShaderDef {
        id: 18,
        key: "shader.void_rift",
        zh: "湮灭裂隙",
        en: "Void Rift",
        dur: 2.4,
        accent: [190, 80, 255],
        anchor_y: 1.02,
        world: 1.55,
        blend_normal: true,
        body: r#"
vec4 effect(vec2 p, float t) {
    float cx = 0.16 * sin(p.y * 4.0 + t * 1.1)
             + 0.07 * sin(p.y * 11.0 - t * 2.0)
             + 0.12 * (vnoise(vec2(p.y * 3.0, t * 0.7)) - 0.5);
    float d = abs(p.x - cx);
    float crack = smoothstep(0.09 + 0.05 * sin(p.y * 7.0 - t * 3.0), 0.0, d);
    float core = smoothstep(0.030, 0.0, d);
    float tend = smoothstep(0.09, 0.0, abs(p.x - cx - sin(p.y * 16.0 + t * 4.0) * 0.08 * (1.0 - abs(p.y)))) * 0.6;
    float mask = smoothstep(1.0, 0.62, abs(p.y)) * smoothstep(1.0, 0.55, abs(p.x));
    vec3 col = mix(u_color2, u_color, smoothstep(0.0, 0.085, d));
    col = mix(col, u_hi, core);
    col = mix(col, vec3(0.008, 0.0, 0.025), smoothstep(0.042, 0.012, d) * 0.8);
    float a = clamp(crack * 0.78 + core * 0.7 + tend * 0.5, 0.0, 1.0) * mask;
    return vec4(col, a);
}
"#,
    },
    ShaderDef {
        id: 19,
        key: "shader.water_ripple",
        zh: "水波折射",
        en: "Water Ripple",
        dur: 2.8,
        accent: [110, 210, 255],
        anchor_y: 0.65,
        world: 1.65,
        blend_normal: false,
        body: r#"
vec4 effect(vec2 p, float t) {
    vec2 q = p * 2.2;
    float w = fbm(q * 1.8 + vec2(t * 0.2, 0.0)) * 0.8;
    float r1 = length(p - vec2(0.10, 0.14));
    float caust = pow(max(0.0, 0.5 + 0.5 * sin(r1 * 26.0 - t * 5.0 + w * 4.0)), 4.0);
    vec2 q2 = rot(1.1) * p + vec2(0.28, 0.18);
    float r2 = length(q2);
    float wave = 0.5 + 0.5 * sin(r2 * 18.0 - t * 3.5 + w * 3.0);
    float hi = pow(caust * wave, 1.5) + pow(wave, 8.0) * 0.25;
    float mask = smoothstep(1.02, 0.72, length(p));
    vec3 col = mix(u_color, u_hi, clamp(hi, 0.0, 1.0));
    col += u_color2 * pow(caust, 3.0) * 0.3;
    float a = clamp(hi * 0.95 + caust * 0.14 + wave * 0.07, 0.0, 1.0) * mask;
    return vec4(col, a);
}
"#,
    },
    ShaderDef {
        id: 20,
        key: "shader.toxic_field",
        zh: "毒雾领域",
        en: "Toxic Field",
        dur: 2.8,
        accent: [150, 255, 80],
        anchor_y: 0.95,
        world: 1.60,
        blend_normal: false,
        body: r#"
vec4 effect(vec2 p, float t) {
    vec2 q = rot(t * 0.2) * p * 2.4;
    float n = fbm(q + vec2(t * 0.25, sin(t * 0.5) * 0.2));
    float n2 = fbm(q * 2.2 - vec2(t * 0.3, 0.0));
    float cloud = smoothstep(0.32, 0.86, n * 0.65 + n2 * 0.52);
    float bubbles = 0.0;
    for (int i = 0; i < 5; i++) {
        float fi = float(i);
        vec2 c = vec2(sin(t * 0.5 + fi * 2.1) * 0.45, cos(t * 0.37 + fi * 1.7) * 0.40);
        bubbles += ring(length(p - c) - 0.05 - 0.02 * sin(t * 2.0 + fi), 0.012);
    }
    vec3 col = mix(u_color2, u_color, cloud);
    col = mix(col, u_hi, clamp(bubbles * 0.8 + pow(cloud, 3.0) * 0.25, 0.0, 1.0));
    float a = clamp(cloud * 0.55 + bubbles * 0.72, 0.0, 1.0) * smoothstep(0.95, 0.38, length(p));
    return vec4(col, a);
}
"#,
    },
    ShaderDef {
        id: 21,
        key: "shader.crystal_shard",
        zh: "水晶棱镜",
        en: "Crystal Shard",
        dur: 2.4,
        accent: [200, 235, 255],
        anchor_y: 1.05,
        world: 1.50,
        blend_normal: false,
        body: r#"
vec4 effect(vec2 p, float t) {
    float r = length(p);
    vec2 q = rot(t * 0.18) * p;
    float d = sdBox(q, vec2(0.40, 0.62));
    float d2 = sdBox(rot(0.95 + t * 0.35) * p, vec2(0.30, 0.54));
    float inner = smoothstep(0.02, 0.32, min(d, d2));
    float edge = smoothstep(0.055, 0.0, abs(d - 0.08)) + smoothstep(0.045, 0.0, abs(d2 - 0.06)) * 0.8;
    float spec = pow(max(0.0, sin(q.x * 12.0 + q.y * 7.0 + t * 1.7)), 6.0) * smoothstep(0.3, 0.0, min(d, d2));
    float facet = abs(sin(atan(p.y, p.x) * 5.0 + sin(r * 4.0 + t * 0.5) * 0.3)) * r;
    float lines = smoothstep(0.055, 0.0, abs(fract(facet * 7.0 - t * 0.3) - 0.5)) * smoothstep(0.85, 0.1, r);
    vec3 col = mix(u_color2, u_color, clamp(inner + lines * 0.25, 0.0, 1.0));
    col = mix(col, u_hi, clamp(edge + spec * 0.75, 0.0, 1.0));
    vec3 prism = vec3(1.0, 0.55, 0.85) * pow(spec, 2.0) * 0.25;
    col += prism;
    float a = clamp(inner * 0.28 + edge * 0.85 + spec * 0.65 + lines * 0.25, 0.0, 1.0) * smoothstep(1.02, 0.82, r);
    return vec4(col, a);
}
"#,
    },
    ShaderDef {
        id: 22,
        key: "shader.pulse_field",
        zh: "脉冲力场",
        en: "Pulse Field",
        dur: 2.2,
        accent: [120, 160, 255],
        anchor_y: 1.0,
        world: 1.55,
        blend_normal: false,
        body: r#"
vec4 effect(vec2 p, float t) {
    float r = length(p);
    float a = atan(p.y, p.x);
    float pulse = 0.5 + 0.5 * sin(r * 11.0 - t * 4.0);
    float rings = smoothstep(0.22, 0.0, abs(fract(r * 3.2 - t * 0.9) - 0.5));
    float rim = ring(r - 0.82, 0.045);
    float rays = pow(max(0.0, sin(a * 12.0 + sin(t * 1.3) * 1.5)), 10.0) * smoothstep(0.82, 0.15, r) * 0.6;
    float field = smoothstep(0.86, 0.70, r) * (0.08 + 0.12 * pulse);
    vec3 col = mix(u_color, u_hi, clamp(rings + rim + rays, 0.0, 1.0));
    col = mix(col, u_color2, field * 1.5);
    float alpha = clamp(field + rings * 0.55 + rim * 0.8 + rays, 0.0, 1.0) * smoothstep(1.02, 0.88, r);
    return vec4(col, alpha);
}
"#,
    },
    ShaderDef {
        id: 23,
        key: "shader.fire_jet",
        zh: "火焰喷射",
        en: "Fire Jet",
        dur: 2.0,
        accent: [255, 130, 45],
        anchor_y: 0.95,
        world: 1.55,
        blend_normal: false,
        body: r#"
vec4 effect(vec2 p, float t) {
    float y = p.y;
    float x = p.x - 0.13 * sin(y * 5.0 + t * 2.2) * smoothstep(-0.8, 0.9, y);
    float n = fbm(vec2(x * 5.0, y * 3.5 - t * 3.4 + sin(x * 4.0 + t) * 0.4));
    float width = mix(0.44, 0.055, smoothstep(-0.78, 0.95, y));
    float body = smoothstep(width, 0.0, abs(x)) * smoothstep(-0.94, -0.55, y) * smoothstep(1.0, 0.45, y);
    body *= 0.55 + 0.78 * n;
    float tongue = smoothstep(0.25, 0.86, n + body * 0.55 - (y + 0.2) * 0.24);
    float core = exp(-pow(x / (0.17 + 0.12 * n), 2.0) * 8.0) * smoothstep(-0.82, 0.15, y) * smoothstep(0.96, 0.1, y);
    vec3 col = mix(u_color2, u_color, clamp(tongue + core * 0.55, 0.0, 1.0));
    col = mix(col, u_hi, clamp(core * 0.9 + pow(tongue, 3.0) * 0.45, 0.0, 1.0));
    float alpha = clamp(tongue * 0.9 + core * 0.75, 0.0, 1.0) * smoothstep(1.02, 0.84, length(p));
    return vec4(col, alpha);
}
"#,
    },
    ShaderDef {
        id: 24,
        key: "shader.solar_flare",
        zh: "日冕爆发",
        en: "Solar Flare",
        dur: 2.6,
        accent: [255, 180, 60],
        anchor_y: 1.05,
        world: 1.55,
        blend_normal: false,
        body: r#"
vec4 effect(vec2 p, float t) {
    float r = length(p);
    float a = atan(p.y, p.x);
    float disc = smoothstep(0.48, 0.42, r);
    float corona = exp(-max(0.0, r - 0.42) * 4.5);
    float rays = 0.5 + 0.5 * sin(a * 18.0 + sin(t * 1.3) * 1.5 + vnoise(vec2(a * 4.0, t * 0.4)) * 3.0);
    float flare = pow(max(0.0, sin(a * 5.0 + t * 0.8 + sin(t) * 0.7)), 6.0) * smoothstep(1.0, 0.42, r) * 0.7;
    float surf = vnoise(p * 10.0 + vec2(t * 0.6, -t * 0.5));
    vec3 col = mix(u_color2, u_color, clamp(surf + corona * 0.5, 0.0, 1.0));
    col = mix(col, u_hi, clamp(disc * 0.4 + pow(corona * rays, 1.5) * 0.65 + flare, 0.0, 1.0));
    float alpha = clamp(disc * 0.85 + corona * rays * 0.5 + flare * 0.6, 0.0, 1.0) * smoothstep(1.02, 0.88, r);
    return vec4(col, alpha);
}
"#,
    },
];

// ───────────────────────── GL 运行期 ─────────────────────────

#[derive(Clone)]
struct ShaderHandle {
    state: Arc<Mutex<State>>,
}

enum State {
    Uninit,
    Ready(Gl),
    Failed,
}

struct Gl {
    vao: glow::VertexArray,
    header: String,
    programs: HashMap<u8, Prog>,
    failed: HashSet<u8>,
}

struct Prog {
    program: glow::Program,
    locs: Locs,
}

struct Locs {
    rect: Option<glow::UniformLocation>,
    screen: Option<glow::UniformLocation>,
    time: Option<glow::UniformLocation>,
    aspect: Option<glow::UniformLocation>,
    rot: Option<glow::UniformLocation>,
    seed: Option<glow::UniformLocation>,
    intensity: Option<glow::UniformLocation>,
    detail: Option<glow::UniformLocation>,
    warp: Option<glow::UniformLocation>,
    color: Option<glow::UniformLocation>,
    color2: Option<glow::UniformLocation>,
    hi: Option<glow::UniformLocation>,
    crop: Option<glow::UniformLocation>,
}

#[derive(Clone, Copy)]
struct FxUniforms {
    time: f32,
    aspect: f32,
    rot: f32,
    seed: f32,
    intensity: f32,
    detail: f32,
    warp: f32,
    color: [f32; 3],
    color2: [f32; 3],
    hi: [f32; 3],
    crop: [f32; 4],
    blend: u8,
}

fn rgb01(c: [u8; 3]) -> [f32; 3] {
    [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0]
}

/// 每帧开头调一次：把 GL 状态挂进 egui 临时数据（和液态玻璃同一套路）。
pub fn install(ctx: &Context) {
    ctx.data_mut(|d| {
        d.insert_temp(
            Id::new(STATE_ID),
            ShaderHandle {
                state: Arc::new(Mutex::new(State::Uninit)),
            },
        );
    });
}

/// 生成一枚绘制回调形状，把第 `def_id` 套着色器画到 `rect`（逻辑坐标）。
/// `t` 是特效时间（秒，已含片段速度 / 偏移）；返回 None 表示未安装或参数无效。
pub fn shader_shape(ctx: &Context, rect: Rect, p: &VfxParams, def_id: u8, t: f32) -> Option<Shape> {
    if rect.width() < 3.0 || rect.height() < 3.0 {
        return None;
    }
    let d = def(def_id)?;
    let handle = ctx.data(|d| d.get_temp::<ShaderHandle>(Id::new(STATE_ID)))?;
    let base = p.graded();
    let color2 = crate::vfx_render::grade_color(p.color, p.hue + 55.0, p.sat.max(0.85), p.warm);
    let hi = p.hi_color([255, 246, 228]);
    let crop = crate::vfx_render::clamp_uv_crop(p.uv_crop);
    let gain = p.gain_mul.clamp(0.0, 1.0);
    let u = FxUniforms {
        time: if t.is_finite() { t } else { 0.0 },
        aspect: (rect.width() / rect.height().max(1.0)).clamp(0.2, 5.0),
        rot: crate::vfx_render::clamp_rot(p.rot).to_radians(),
        seed: d.id as f32,
        intensity: (p.brightness / 1.4).clamp(0.08, 2.6) * gain,
        detail: if p.noise.is_finite() { p.noise.clamp(0.0, 1.0) } else { 0.5 },
        warp: if p.turbulence.is_finite() { p.turbulence.clamp(0.0, 1.0) } else { 0.3 },
        color: rgb01(base),
        color2: rgb01(color2),
        hi: rgb01(hi),
        crop,
        blend: p.blend & 3,
    };
    let state = handle.state.clone();
    let cb = egui_glow::CallbackFn::new(move |info, painter| {
        let gl = painter.gl();
        // SAFETY: 回调由 egui_glow 在当前 GL 上下文的渲染线程里调用；本函数自己保存 / 恢复动到的状态。
        unsafe { paint_with_gl(gl, &state, &info, rect, def_id, u) };
    });
    Some(Shape::Callback(PaintCallback {
        rect,
        callback: Arc::new(cb),
    }))
}

impl Gl {
    unsafe fn new(gl: &glow::Context) -> Result<Self, String> {
        let v = gl.version().clone();
        let header: String = if v.is_embedded {
            "#version 300 es\nprecision highp float;\nprecision highp int;\n".into()
        } else if v.major >= 3 && v.minor >= 2 {
            "#version 150\n".into()
        } else if v.major >= 3 {
            "#version 130\n".into()
        } else {
            return Err(format!("OpenGL {}.{} 太老（着色器特效需要 3.0+）", v.major, v.minor));
        };
        let vao = gl.create_vertex_array().map_err(|e| e.to_string())?;
        Ok(Self {
            vao,
            header,
            programs: HashMap::new(),
            failed: HashSet::new(),
        })
    }
}

unsafe fn link(gl: &glow::Context, vs: &str, fs: &str, tag: &str) -> Result<glow::Program, String> {
    let compile = |ty: u32, src: &str| -> Result<glow::Shader, String> {
        let sh = gl.create_shader(ty).map_err(|e| e.to_string())?;
        gl.shader_source(sh, src);
        gl.compile_shader(sh);
        if !gl.get_shader_compile_status(sh) {
            let log = gl.get_shader_info_log(sh);
            gl.delete_shader(sh);
            return Err(format!("{tag} 编译失败：{log}"));
        }
        Ok(sh)
    };
    let v = compile(glow::VERTEX_SHADER, vs)?;
    let f = compile(glow::FRAGMENT_SHADER, fs)?;
    let prog = gl.create_program().map_err(|e| e.to_string())?;
    gl.attach_shader(prog, v);
    gl.attach_shader(prog, f);
    gl.link_program(prog);
    let ok = gl.get_program_link_status(prog);
    let log = if ok { String::new() } else { gl.get_program_info_log(prog) };
    gl.detach_shader(prog, v);
    gl.detach_shader(prog, f);
    gl.delete_shader(v);
    gl.delete_shader(f);
    if ok {
        Ok(prog)
    } else {
        gl.delete_program(prog);
        Err(format!("{tag} 链接失败：{log}"))
    }
}

unsafe fn compile_program(gl: &glow::Context, header: &str, id: u8) -> Result<Prog, String> {
    let d = def(id).ok_or_else(|| format!("未知着色器 {id}"))?;
    let vs = format!("{header}{GLSL_VS}");
    let fs = fragment_source(header, d.body);
    let program = link(gl, &vs, &fs, &format!("shader-fx-{}", d.key))?;
    let locs = Locs {
        rect: gl.get_uniform_location(program, "u_rect"),
        screen: gl.get_uniform_location(program, "u_screen"),
        time: gl.get_uniform_location(program, "u_time"),
        aspect: gl.get_uniform_location(program, "u_aspect"),
        rot: gl.get_uniform_location(program, "u_rot"),
        seed: gl.get_uniform_location(program, "u_seed"),
        intensity: gl.get_uniform_location(program, "u_intensity"),
        detail: gl.get_uniform_location(program, "u_detail"),
        warp: gl.get_uniform_location(program, "u_warp"),
        color: gl.get_uniform_location(program, "u_color"),
        color2: gl.get_uniform_location(program, "u_color2"),
        hi: gl.get_uniform_location(program, "u_hi"),
        crop: gl.get_uniform_location(program, "u_crop"),
    };
    Ok(Prog { program, locs })
}

/// `rect`：绘制矩形（逻辑坐标，左上原点）；回调里换算成 GL 像素矩形（左下原点）。
unsafe fn paint_with_gl(
    gl: &glow::Context,
    state: &Arc<Mutex<State>>,
    info: &egui::PaintCallbackInfo,
    rect: Rect,
    id: u8,
    u: FxUniforms,
) {
    let Ok(mut guard) = state.lock() else { return };
    match &*guard {
        State::Uninit => match Gl::new(gl) {
            Ok(g) => *guard = State::Ready(g),
            Err(e) => {
                eprintln!("[shader-fx] 初始化失败，跳过实时着色器：{e}");
                *guard = State::Failed;
                return;
            }
        },
        State::Failed => return,
        State::Ready(_) => {}
    }
    let State::Ready(g) = &mut *guard else { return };
    if g.failed.contains(&id) {
        return;
    }
    // 第一次真正绘制时把 25 套全部编译好（每套都很小）：滚卡片 / 切特效不再临时编译卡顿；
    // 编译失败的只记一次日志并永久跳过，不影响其它着色器和编辑器。
    if !g.programs.contains_key(&id) {
        let header = g.header.clone();
        let first = g.programs.is_empty() && g.failed.is_empty();
        for d in crate::shader_fx::defs() {
            if g.failed.contains(&d.id) || g.programs.contains_key(&d.id) {
                continue;
            }
            match compile_program(gl, &header, d.id) {
                Ok(p) => {
                    g.programs.insert(d.id, p);
                }
                Err(e) => {
                    eprintln!("[shader-fx] {e}");
                    g.failed.insert(d.id);
                }
            }
        }
        if first && std::env::var_os("TRIT_SHADER_LOG").is_some() {
            eprintln!(
                "[shader-fx] 全部编译完成：成功 {} 套，失败 {} 套",
                g.programs.len(),
                g.failed.len()
            );
        }
    }
    let Some(prog) = g.programs.get(&id) else { return };

    let ppp = info.pixels_per_point;
    let sw = info.screen_size_px[0] as i32;
    let sh = info.screen_size_px[1] as i32;
    if sw < 4 || sh < 4 {
        return;
    }
    let x0 = (rect.min.x * ppp).round() as i32;
    let x1 = (rect.max.x * ppp).round() as i32;
    let y_top = (rect.min.y * ppp).round() as i32;
    let y_bot = (rect.max.y * ppp).round() as i32;
    let rw = x1 - x0;
    let rh = y_bot - y_top;
    if rw < 2 || rh < 2 {
        return;
    }
    let rx = x0 as f32;
    let ry = (sh - y_bot) as f32;

    // 保存会动到的 GL 状态
    let mut prev_vp = [0i32; 4];
    gl.get_parameter_i32_slice(glow::VIEWPORT, &mut prev_vp);
    let prev_depth = gl.is_enabled(glow::DEPTH_TEST);
    let prev_cull = gl.is_enabled(glow::CULL_FACE);
    let prev_blend = gl.is_enabled(glow::BLEND);
    let prev_src_rgb = gl.get_parameter_i32(glow::BLEND_SRC_RGB);
    let prev_dst_rgb = gl.get_parameter_i32(glow::BLEND_DST_RGB);
    let prev_src_a = gl.get_parameter_i32(glow::BLEND_SRC_ALPHA);
    let prev_dst_a = gl.get_parameter_i32(glow::BLEND_DST_ALPHA);

    gl.viewport(0, 0, sw, sh);
    gl.disable(glow::DEPTH_TEST);
    gl.disable(glow::CULL_FACE);
    gl.enable(glow::BLEND);
    match u.blend {
        0 => gl.blend_func_separate(glow::ONE, glow::ONE, glow::ONE, glow::ONE),
        1 => gl.blend_func_separate(
            glow::ONE,
            glow::ONE_MINUS_SRC_COLOR,
            glow::ONE,
            glow::ONE_MINUS_SRC_ALPHA,
        ),
        _ => gl.blend_func_separate(
            glow::ONE,
            glow::ONE_MINUS_SRC_ALPHA,
            glow::ONE,
            glow::ONE_MINUS_SRC_ALPHA,
        ),
    }
    gl.bind_vertex_array(Some(g.vao));
    gl.use_program(Some(prog.program));
    let l = &prog.locs;
    gl.uniform_4_f32(l.rect.as_ref(), rx, ry, rw as f32, rh as f32);
    gl.uniform_2_f32(l.screen.as_ref(), sw as f32, sh as f32);
    gl.uniform_1_f32(l.time.as_ref(), u.time);
    gl.uniform_1_f32(l.aspect.as_ref(), u.aspect);
    gl.uniform_1_f32(l.rot.as_ref(), u.rot);
    gl.uniform_1_f32(l.seed.as_ref(), u.seed);
    gl.uniform_1_f32(l.intensity.as_ref(), u.intensity);
    gl.uniform_1_f32(l.detail.as_ref(), u.detail);
    gl.uniform_1_f32(l.warp.as_ref(), u.warp);
    gl.uniform_3_f32(l.color.as_ref(), u.color[0], u.color[1], u.color[2]);
    gl.uniform_3_f32(l.color2.as_ref(), u.color2[0], u.color2[1], u.color2[2]);
    gl.uniform_3_f32(l.hi.as_ref(), u.hi[0], u.hi[1], u.hi[2]);
    gl.uniform_4_f32(
        l.crop.as_ref(),
        u.crop[0],
        u.crop[1],
        u.crop[2],
        u.crop[3],
    );
    gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);

    // 还原状态（egui_glow 返回前还会自己再 prepare 一次）
    gl.bind_vertex_array(None);
    gl.viewport(prev_vp[0], prev_vp[1], prev_vp[2], prev_vp[3]);
    if prev_depth {
        gl.enable(glow::DEPTH_TEST);
    } else {
        gl.disable(glow::DEPTH_TEST);
    }
    if prev_cull {
        gl.enable(glow::CULL_FACE);
    } else {
        gl.disable(glow::CULL_FACE);
    }
    if prev_blend {
        gl.enable(glow::BLEND);
    } else {
        gl.disable(glow::BLEND);
    }
    gl.blend_func_separate(
        prev_src_rgb as u32,
        prev_dst_rgb as u32,
        prev_src_a as u32,
        prev_dst_a as u32,
    );
}