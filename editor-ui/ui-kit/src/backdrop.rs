//! 液态玻璃的「真·背景层」：用 glow（OpenGL）绘制回调把浮层背后的画面抓下来 →
//! 可分离高斯模糊（blur）→ 饱和度（saturate）→ 边缘折射 + 轻微色散（refract）→
//! 圆角合成回原处。样式层（烟熏 tint 填充、1px 描边、顶部高光、阴影）仍由
//! `glass.rs` 的 egui Frame 盖在它上面。
//!
//! 用法：`glass::glass_show()` 已经替你排好顺序——先在 painter 里占一个占位，
//! 等内容排完版拿到最终矩形后，把占位替换成这里的 `PaintCallback`；因为它排在
//! Frame 背景之前，回调执行时帧缓冲里正好是「玻璃下面」的画面。
//!
//! 约束：只在 glow 后端（eframe 默认）生效；窗口缩放 / 换显卡导致 GL 上下文重建后
//! 旧句柄失效，本原型的做法是首次失败就退回样式层（半透明 tint 仍能看）。
//! wgpu 版本见文档第 12 章。

use crate::theme::Theme;
use eframe::glow::HasContext as _;
use eframe::{egui, egui_glow, glow};
use egui::{Context, Id, Rect, Shape};
use std::num::NonZeroU32;
use std::sync::{Arc, Mutex};

const STATE_ID: &str = "ui-kit.glass-backdrop";

/// 一次玻璃合成需要的参数（逻辑像素，回调里 × dpi 换成物理像素）。
#[derive(Clone, Copy, Debug)]
pub struct BackdropStyle {
    /// 玻璃圆角（逻辑 px）——必须和 Frame 的 corner_radius 一致
    pub radius: f32,
    /// 模糊半径（逻辑 px）
    pub blur_px: f32,
    /// 饱和度倍数
    pub saturate: f32,
    /// 边缘折射最大位移（逻辑 px）
    pub refract_px: f32,
    /// 折射作用带宽（逻辑 px）：从内缘往里多少 px 开始"弯"
    pub band_px: f32,
    /// 顶部内高光强度（0..~0.5）
    pub rim: f32,
}

impl BackdropStyle {
    pub fn from_theme(theme: &Theme, radius: f32) -> Self {
        let g = &theme.glass;
        let rim_a = g.rim_top.a() as f32 / 255.0;
        Self {
            radius,
            blur_px: g.blur_px,
            saturate: g.saturate,
            refract_px: g.refract_px,
            band_px: g.refract_band_px,
            rim: rim_a * 1.7,
        }
    }
}

#[derive(Clone)]
struct BackdropHandle {
    state: Arc<Mutex<State>>,
}

enum State {
    Uninit,
    Ready(Gl),
    /// 初始化失败过：之后每帧直接跳过（样式层照常显示）
    Failed,
}

/// 每帧开头（`EditorApp::new`）调一次，把 GL 状态挂到 egui 的临时数据里。
pub fn install(ctx: &Context) {
    ctx.data_mut(|d| {
        d.insert_temp(
            Id::new(STATE_ID),
            BackdropHandle {
                state: Arc::new(Mutex::new(State::Uninit)),
            },
        );
    });
}

/// 生成一枚排在「玻璃背景之前」的绘制回调形状。返回 None 表示没有安装/后端不支持。
/// 环境变量 `GLASS_BACKDROP=0` 可强制关掉真模糊（只留样式层），方便对比截图 / 排障。
pub fn backdrop_shape(ctx: &Context, rect: Rect, style: BackdropStyle) -> Option<Shape> {
    use std::sync::OnceLock;
    static ON: OnceLock<bool> = OnceLock::new();
    if !*ON.get_or_init(|| std::env::var("GLASS_BACKDROP").map(|v| v != "0").unwrap_or(true)) {
        return None;
    }
    let handle = ctx.data(|d| d.get_temp::<BackdropHandle>(Id::new(STATE_ID)))?;
    let margin = style.blur_px + style.refract_px + 6.0;
    let region = rect.expand(margin);
    let state = handle.state.clone();
    let cb = egui_glow::CallbackFn::new(move |info, painter| {
        let gl = painter.gl();
        // SAFETY: 回调由 egui_glow 在当前 GL 上下文的渲染线程里调用；本函数自己保存/恢复它动过的状态。
        unsafe { paint_with_gl(gl, &state, &info, rect, style, margin) };
    });
    Some(Shape::Callback(egui::PaintCallback {
        rect: region,
        callback: Arc::new(cb),
    }))
}

// ───────────────────────── GL 资源 ─────────────────────────

struct Locs {
    // 顶点着色器（两个程序共用）
    rect: Option<glow::UniformLocation>,
    screen: Option<glow::UniformLocation>,
    // 模糊
    b_tex: Option<glow::UniformLocation>,
    b_uvscale: Option<glow::UniformLocation>,
    b_texel: Option<glow::UniformLocation>,
    b_dir: Option<glow::UniformLocation>,
    b_radius: Option<glow::UniformLocation>,
    // 合成
    c_tex: Option<glow::UniformLocation>,
    c_uvscale: Option<glow::UniformLocation>,
    c_texel: Option<glow::UniformLocation>,
    c_size: Option<glow::UniformLocation>,
    c_geom: Option<glow::UniformLocation>,
    c_radius: Option<glow::UniformLocation>,
    c_band: Option<glow::UniformLocation>,
    c_refract: Option<glow::UniformLocation>,
    c_sat: Option<glow::UniformLocation>,
    c_rim: Option<glow::UniformLocation>,
}

struct Gl {
    prog_blur: glow::Program,
    prog_comp: glow::Program,
    vao: glow::VertexArray,
    tex_src: glow::Texture,
    tex_a: glow::Texture,
    tex_b: glow::Texture,
    fbo_a: glow::Framebuffer,
    fbo_b: glow::Framebuffer,
    cap_w: i32,
    cap_h: i32,
    locs: Locs,
}

const VS: &str = r#"
uniform vec4 u_rect;    // x, y, w, h（像素；GL 坐标，原点左下）
uniform vec2 u_screen;  // 目标帧缓冲尺寸（像素）
out vec2 v_uv;
void main() {
    vec2 uv = vec2(float(gl_VertexID & 1), float((gl_VertexID >> 1) & 1));
    v_uv = uv;
    vec2 px = u_rect.xy + uv * u_rect.zw;
    gl_Position = vec4(px / u_screen * 2.0 - 1.0, 0.0, 1.0);
}
"#;

const FS_BLUR: &str = r#"
uniform sampler2D u_tex;
uniform vec2 u_uvscale; // 有效区域在纹理里占的比例（纹理按最大尺寸分配）
uniform vec2 u_texel;   // 有效区域「每像素」对应的 uv 步长
uniform vec2 u_dir;     // (1,0) 横向 / (0,1) 纵向
uniform float u_radius; // 模糊半径（像素）
in vec2 v_uv;
out vec4 o;
void main() {
    vec2 base = v_uv * u_uvscale;
    vec2 st = u_dir * u_texel * (u_radius * 0.25);
    vec3 acc = texture(u_tex, base).rgb * 0.2270270270;
    acc += (texture(u_tex, base + st).rgb + texture(u_tex, base - st).rgb) * 0.1945945946;
    acc += (texture(u_tex, base + st * 2.0).rgb + texture(u_tex, base - st * 2.0).rgb) * 0.1216216216;
    acc += (texture(u_tex, base + st * 3.0).rgb + texture(u_tex, base - st * 3.0).rgb) * 0.0540540541;
    acc += (texture(u_tex, base + st * 4.0).rgb + texture(u_tex, base - st * 4.0).rgb) * 0.0162162162;
    o = vec4(acc, 1.0);
}
"#;

const FS_COMP: &str = r#"
uniform sampler2D u_tex;  // 模糊后的背景
uniform vec2 u_texel;     // 每像素 uv 步长
uniform vec2 u_size;      // 区域尺寸（像素）
uniform vec4 u_geom;      // 玻璃矩形 x, y, w, h（区域局部像素，原点左下）
uniform float u_radius;   // 圆角（像素）
uniform float u_band;     // 折射带宽（像素）
uniform float u_refract;  // 折射位移（像素）
uniform float u_sat;      // 饱和度
uniform float u_rim;      // 顶部内高光
in vec2 v_uv;
out vec4 o;

float sd_round(vec2 p, vec2 h, float r) {
    vec2 q = abs(p) - h + r;
    return min(max(q.x, q.y), 0.0) + length(max(q, 0.0)) - r;
}

void main() {
    vec2 px = v_uv * u_size;
    vec2 c = u_geom.xy + u_geom.zw * 0.5;
    vec2 h = u_geom.zw * 0.5;
    float r = min(u_radius, min(h.x, h.y));
    float d = sd_round(px - c, h, r);
    float aa = max(fwidth(d), 0.75);
    float mask = 1.0 - smoothstep(-aa, aa, d);
    if (mask <= 0.001) discard;

    // 外法线（屏幕像素梯度；y 向上）
    vec2 g = vec2(dFdx(d), dFdy(d));
    g /= max(length(g), 1e-5);

    float inside = -d; // 距内缘的像素距离
    float band = 1.0 - clamp(inside / max(u_band, 0.001), 0.0, 1.0);
    float lens = band * band;

    // 边缘折射：越靠内缘，采样点越向外偏（把玻璃外侧的背景"折"进来），并带一点色散
    vec2 off = g * (u_refract * lens);
    vec3 col;
    col.r = texture(u_tex, (px + off * 1.00) * u_texel).r;
    col.g = texture(u_tex, (px + off * 0.74) * u_texel).g;
    col.b = texture(u_tex, (px + off * 0.48) * u_texel).b;

    // 饱和度
    float l = dot(col, vec3(0.2126, 0.7152, 0.0722));
    col = mix(vec3(l), col, u_sat);

    // 顶部内高光（"液面"湿润感）：法线朝上 + 贴近内缘
    float topness = clamp(g.y, 0.0, 1.0);
    float rim = 1.0 - clamp(inside / max(u_band * 0.85, 1.0), 0.0, 1.0);
    col += vec3(u_rim) * rim * rim * topness * topness;

    // 底部内阴影（玻璃厚度感）
    float botness = clamp(-g.y, 0.0, 1.0);
    float edge = 1.0 - clamp(inside / max(u_band * 1.5, 1.0), 0.0, 1.0);
    col *= 1.0 - 0.20 * edge * edge * botness * botness;

    o = vec4(col * mask, mask); // 预乘 alpha
}
"#;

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
            return Err(format!("OpenGL {}.{} 太老（需要 3.0+）", v.major, v.minor));
        };
        let vs = format!("{header}{VS}");
        let prog_blur = link(gl, &vs, &format!("{header}{FS_BLUR}"), "blur")?;
        let prog_comp = link(gl, &vs, &format!("{header}{FS_COMP}"), "composite")?;

        let locs = {
            let (pb, pc) = (prog_blur, prog_comp);
            Locs {
                rect: gl.get_uniform_location(pb, "u_rect"),
                screen: gl.get_uniform_location(pb, "u_screen"),
                b_tex: gl.get_uniform_location(pb, "u_tex"),
                b_uvscale: gl.get_uniform_location(pb, "u_uvscale"),
                b_texel: gl.get_uniform_location(pb, "u_texel"),
                b_dir: gl.get_uniform_location(pb, "u_dir"),
                b_radius: gl.get_uniform_location(pb, "u_radius"),
                c_tex: gl.get_uniform_location(pc, "u_tex"),
                c_uvscale: gl.get_uniform_location(pc, "u_uvscale"),
                c_texel: gl.get_uniform_location(pc, "u_texel"),
                c_size: gl.get_uniform_location(pc, "u_size"),
                c_geom: gl.get_uniform_location(pc, "u_geom"),
                c_radius: gl.get_uniform_location(pc, "u_radius"),
                c_band: gl.get_uniform_location(pc, "u_band"),
                c_refract: gl.get_uniform_location(pc, "u_refract"),
                c_sat: gl.get_uniform_location(pc, "u_sat"),
                c_rim: gl.get_uniform_location(pc, "u_rim"),
            }
        };
        let vao = gl.create_vertex_array().map_err(|e| e.to_string())?;
        let tex_src = new_tex(gl)?;
        let tex_a = new_tex(gl)?;
        let tex_b = new_tex(gl)?;
        let fbo_a = gl.create_framebuffer().map_err(|e| e.to_string())?;
        let fbo_b = gl.create_framebuffer().map_err(|e| e.to_string())?;
        Ok(Self {
            prog_blur,
            prog_comp,
            vao,
            tex_src,
            tex_a,
            tex_b,
            fbo_a,
            fbo_b,
            cap_w: 0,
            cap_h: 0,
            locs,
        })
    }

    /// 按需扩容三张纹理并挂到两个 FBO 上
    unsafe fn ensure(&mut self, gl: &glow::Context, w: i32, h: i32) -> Result<(), String> {
        if w <= self.cap_w && h <= self.cap_h {
            return Ok(());
        }
        self.cap_w = w.max(self.cap_w).max(64);
        self.cap_h = h.max(self.cap_h).max(64);
        for t in [self.tex_src, self.tex_a, self.tex_b] {
            gl.bind_texture(glow::TEXTURE_2D, Some(t));
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA8 as i32,
                self.cap_w,
                self.cap_h,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(None),
            );
        }
        for (fbo, tex) in [(self.fbo_a, self.tex_a), (self.fbo_b, self.tex_b)] {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(tex),
                0,
            );
            let st = gl.check_framebuffer_status(glow::FRAMEBUFFER);
            if st != glow::FRAMEBUFFER_COMPLETE {
                return Err(format!("FBO 不完整：0x{st:x}"));
            }
        }
        gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        gl.bind_texture(glow::TEXTURE_2D, None);
        Ok(())
    }
}

unsafe fn new_tex(gl: &glow::Context) -> Result<glow::Texture, String> {
    let t = gl.create_texture().map_err(|e| e.to_string())?;
    gl.bind_texture(glow::TEXTURE_2D, Some(t));
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
    Ok(t)
}

unsafe fn link(gl: &glow::Context, vs: &str, fs: &str, tag: &str) -> Result<glow::Program, String> {
    let compile = |ty: u32, src: &str| -> Result<glow::Shader, String> {
        let sh = gl.create_shader(ty).map_err(|e| e.to_string())?;
        gl.shader_source(sh, src);
        gl.compile_shader(sh);
        if !gl.get_shader_compile_status(sh) {
            let log = gl.get_shader_info_log(sh);
            gl.delete_shader(sh);
            return Err(format!("{tag} 着色器编译失败：{log}"));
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
        Err(format!("{tag} 着色器链接失败：{log}"))
    }
}

// ───────────────────────── 每帧的绘制 ─────────────────────────

/// `rect`：玻璃卡片矩形（逻辑坐标，egui 坐标系：原点左上）。
unsafe fn paint_with_gl(
    gl: &glow::Context,
    state: &Arc<Mutex<State>>,
    info: &egui::PaintCallbackInfo,
    rect: Rect,
    style: BackdropStyle,
    margin: f32,
) {
    let Ok(mut guard) = state.lock() else { return };
    match &*guard {
        State::Uninit => match Gl::new(gl) {
            Ok(g) => *guard = State::Ready(g),
            Err(e) => {
                eprintln!("[glass] 真模糊初始化失败，退回样式层：{e}");
                *guard = State::Failed;
                return;
            }
        },
        State::Failed => return,
        State::Ready(_) => {}
    }

    let ppp = info.pixels_per_point;
    let sw = info.screen_size_px[0] as i32;
    let sh = info.screen_size_px[1] as i32;
    if sw < 8 || sh < 8 {
        return;
    }

    // 玻璃矩形（物理像素）
    let gx0 = (rect.min.x * ppp).round() as i32;
    let gx1 = (rect.max.x * ppp).round() as i32;
    let gy_top = (rect.min.y * ppp).round() as i32;
    let gy_bot = (rect.max.y * ppp).round() as i32;
    // 取背景区域：外扩 margin
    let m = (margin * ppp).ceil() as i32;
    let rx0 = (gx0 - m).max(0);
    let rx1 = (gx1 + m).min(sw);
    let ry_top = (gy_top - m).max(0);
    let ry_bot = (gy_bot + m).min(sh);
    let rw = rx1 - rx0;
    let rh = ry_bot - ry_top;
    if rw < 8 || rh < 8 || gx1 <= gx0 || gy_bot <= gy_top {
        return;
    }
    // GL 坐标（原点左下）：区域左下角
    let rx_gl = rx0;
    let ry_gl = sh - ry_bot;
    // 玻璃矩形在区域局部坐标（原点左下）
    let geom = [
        (gx0 - rx0) as f32,
        (ry_bot - gy_bot) as f32,
        (gx1 - gx0) as f32,
        (gy_bot - gy_top) as f32,
    ];

    let alloc_err: Option<String> = {
        let State::Ready(g) = &mut *guard else { return };
        g.ensure(gl, rw, rh).err()
    };
    if let Some(e) = alloc_err {
        eprintln!("[glass] 真模糊纹理分配失败，退回样式层：{e}");
        *guard = State::Failed;
        return;
    }
    let State::Ready(g) = &mut *guard else { return };

    // 保存我们要动到的 GL 状态
    let prev_fbo = gl.get_parameter_i32(glow::DRAW_FRAMEBUFFER_BINDING);
    let mut prev_vp = [0i32; 4];
    gl.get_parameter_i32_slice(glow::VIEWPORT, &mut prev_vp);
    let mut prev_sc = [0i32; 4];
    gl.get_parameter_i32_slice(glow::SCISSOR_BOX, &mut prev_sc);
    let prev_sc_on = gl.is_enabled(glow::SCISSOR_TEST);
    let prev_blend = gl.is_enabled(glow::BLEND);
    let prev_blend_rgb = [
        gl.get_parameter_i32(glow::BLEND_SRC_RGB),
        gl.get_parameter_i32(glow::BLEND_DST_RGB),
    ];
    let prev_active_tex = gl.get_parameter_i32(glow::ACTIVE_TEXTURE);
    let prev_tex0 = gl.get_parameter_i32(glow::TEXTURE_BINDING_2D);

    let cap_w = g.cap_w as f32;
    let cap_h = g.cap_h as f32;
    let uvscale = [rw as f32 / cap_w, rh as f32 / cap_h];
    let texel_px = [uvscale[0] / rw as f32, uvscale[1] / rh as f32]; // 每「区域像素」的 uv 步长
    let blur_r = (style.blur_px * ppp).max(1.0);
    let radius_px = style.radius * ppp;
    let band_px = (style.band_px * ppp).max(1.0);
    let refract_px = style.refract_px * ppp;

    // 1 · 把浮层背后的画面抓进纹理（此时主帧缓冲还没被玻璃盖住）
    gl.active_texture(glow::TEXTURE0);
    gl.bind_texture(glow::TEXTURE_2D, Some(g.tex_src));
    gl.copy_tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, rx_gl, ry_gl, rw, rh);

    gl.disable(glow::SCISSOR_TEST);
    gl.disable(glow::DEPTH_TEST);
    gl.disable(glow::CULL_FACE);
    gl.disable(glow::BLEND);
    gl.bind_vertex_array(Some(g.vao));
    gl.active_texture(glow::TEXTURE0);

    // 2 · 可分离高斯：横 H（src → A）→ 纵 V（A → B）
    let q = [0.0f32, 0.0, rw as f32, rh as f32];
    let sz = [rw as f32, rh as f32];
    let pass = |gl: &glow::Context,
                dst_fbo: glow::Framebuffer,
                src_tex: glow::Texture,
                dir: [f32; 2]| {
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(dst_fbo));
        gl.viewport(0, 0, rw, rh);
        gl.use_program(Some(g.prog_blur));
        gl.uniform_4_f32(g.locs.rect.as_ref(), q[0], q[1], q[2], q[3]);
        gl.uniform_2_f32(g.locs.screen.as_ref(), sz[0], sz[1]);
        gl.uniform_1_i32(g.locs.b_tex.as_ref(), 0);
        gl.uniform_2_f32(g.locs.b_uvscale.as_ref(), uvscale[0], uvscale[1]);
        gl.uniform_2_f32(g.locs.b_texel.as_ref(), texel_px[0], texel_px[1]);
        gl.uniform_2_f32(g.locs.b_dir.as_ref(), dir[0], dir[1]);
        gl.uniform_1_f32(g.locs.b_radius.as_ref(), blur_r);
        gl.bind_texture(glow::TEXTURE_2D, Some(src_tex));
        gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
    };
    pass(gl, g.fbo_a, g.tex_src, [1.0, 0.0]);
    pass(gl, g.fbo_b, g.tex_a, [0.0, 1.0]);

    // 3 · 合成回主帧缓冲：圆角 SDF + 边缘折射/色散 + 饱和度 + 顶部内高光 + 底部内阴影
    let fb = if prev_fbo == 0 {
        None
    } else {
        Some(glow::NativeFramebuffer(NonZeroU32::new(prev_fbo as u32).unwrap()))
    };
    gl.bind_framebuffer(glow::FRAMEBUFFER, fb);
    gl.viewport(0, 0, sw, sh);
    gl.use_program(Some(g.prog_comp));
    gl.uniform_4_f32(
        g.locs.rect.as_ref(),
        rx_gl as f32,
        ry_gl as f32,
        rw as f32,
        rh as f32,
    );
    gl.uniform_2_f32(g.locs.screen.as_ref(), sw as f32, sh as f32);
    gl.uniform_1_i32(g.locs.c_tex.as_ref(), 0);
    gl.uniform_2_f32(g.locs.c_uvscale.as_ref(), uvscale[0], uvscale[1]);
    gl.uniform_2_f32(g.locs.c_texel.as_ref(), texel_px[0], texel_px[1]);
    gl.uniform_2_f32(g.locs.c_size.as_ref(), sz[0], sz[1]);
    gl.uniform_4_f32(g.locs.c_geom.as_ref(), geom[0], geom[1], geom[2], geom[3]);
    gl.uniform_1_f32(g.locs.c_radius.as_ref(), radius_px);
    gl.uniform_1_f32(g.locs.c_band.as_ref(), band_px);
    gl.uniform_1_f32(g.locs.c_refract.as_ref(), refract_px);
    gl.uniform_1_f32(g.locs.c_sat.as_ref(), style.saturate);
    gl.uniform_1_f32(g.locs.c_rim.as_ref(), style.rim);
    gl.bind_texture(glow::TEXTURE_2D, Some(g.tex_b));
    gl.enable(glow::BLEND);
    gl.blend_func_separate(
        glow::ONE,
        glow::ONE_MINUS_SRC_ALPHA,
        glow::ONE_MINUS_DST_ALPHA,
        glow::ONE,
    );
    gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);

    // 4 · 还原状态（egui_glow 在回调返回后还会再 prepare 一次，但 FBO / 纹理这些它不管）
    gl.bind_framebuffer(glow::FRAMEBUFFER, fb);
    gl.viewport(prev_vp[0], prev_vp[1], prev_vp[2], prev_vp[3]);
    gl.scissor(prev_sc[0], prev_sc[1], prev_sc[2], prev_sc[3]);
    if prev_sc_on {
        gl.enable(glow::SCISSOR_TEST);
    }
    if prev_blend {
        gl.enable(glow::BLEND);
    } else {
        gl.disable(glow::BLEND);
    }
    gl.blend_func(prev_blend_rgb[0] as u32, prev_blend_rgb[1] as u32);
    gl.bind_vertex_array(None);
    gl.active_texture(prev_active_tex as u32);
    gl.bind_texture(
        glow::TEXTURE_2D,
        NonZeroU32::new(prev_tex0.max(0) as u32).map(glow::NativeTexture),
    );
    gl.active_texture(glow::TEXTURE0);
}