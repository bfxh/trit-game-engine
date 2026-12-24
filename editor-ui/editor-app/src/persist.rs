//! 第五 / 六轮：工程与设置持久化（文件 I/O 与「内存状态 ↔ 文档」的搬运；文档结构住在 `editor-core`）。
//!
//! 两个文件，都在 [`data_dir`] 下：
//! - `project.toml` —— 工程数据：场景（选中实体 / 变换 / 组件参数 / 显隐锁定）、特效（参数 / 选中 / 循环 / 速度）、
//!   动画（每个动作的循环开关、变速段、17 个通道的关键帧：帧号 / 值 / 缓动）。序列、入出点与当前动作也存。
//!   结构定义与 TOML 解析 / 版本校验在 `editor-core::project`；这里恢复时以 `SceneState::new / VfxState::new /
//!   AnimState::new` 为骨架，把数据盖上去——这样实体名 / 通道名这些 `&'static str` 不用序列化，也不会被脏文件写坏。
//! - `ui.toml` —— 编辑器偏好：主题变体、减少动效、工作区、动画左右栏折叠、底栏开关、动画区几个开关、
//!   上次打开的工程路径（`last_project`，另存为之后重启还记得去开那个文件）。
//!
//! 数据目录优先级：`EDITOR_DATA_DIR` > Windows `%APPDATA%\engine-editor` > `$XDG_CONFIG_HOME/engine-editor`
//! > `~/.config/engine-editor` > 当前目录 `.engine-editor`（都能写、写不了就静默不存，编辑器照常用）。
//!
//! 脏标记：`project_sig()` 是把当前工程快照 `toml::to_string` 之后的字符串，和 `app.saved_sig`
//! （上次保存 / 打开 / 还原时的签名）比，不一样就是「未保存 ●」——不用在每个改数据的地方埋 `dirty = true`。

use crate::anim::AnimState;
use crate::app::{EditorApp, Workspace};
use crate::scene::SceneState;
use crate::vfx::VfxState;
use editor_core::project::{AnimDoc, ProjectDoc, SceneDoc, VfxDoc};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Component, Path, PathBuf};
use ui_kit::theme::Variant;

/// 工程格式版本（定义在 editor-core，这里 re-export 方便老路径继续引用）
pub use editor_core::project::FORMAT_VERSION;

// ───────────────────────────── 路径 ─────────────────────────────

pub fn data_dir() -> PathBuf {
    if let Ok(d) = std::env::var("EDITOR_DATA_DIR") {
        if !d.is_empty() {
            return PathBuf::from(d);
        }
    }
    if cfg!(windows) {
        if let Ok(a) = std::env::var("APPDATA") {
            if !a.is_empty() {
                return PathBuf::from(a).join("engine-editor");
            }
        }
    }
    if let Ok(x) = std::env::var("XDG_CONFIG_HOME") {
        if !x.is_empty() {
            return PathBuf::from(x).join("engine-editor");
        }
    }
    if let Ok(h) = std::env::var("HOME") {
        if !h.is_empty() {
            return PathBuf::from(h).join(".config").join("engine-editor");
        }
    }
    PathBuf::from(".engine-editor")
}

pub fn settings_path() -> PathBuf {
    data_dir().join("ui.toml")
}

pub fn project_path() -> PathBuf {
    data_dir().join("project.toml")
}

fn write_atomic(path: &Path, text: &str) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            fs::create_dir_all(dir).map_err(|e| format!("建目录失败（{}）：{}", dir.display(), e))?;
        }
    }
    // 先写 .tmp 再 rename：写到一半崩了也不会把好文件截断
    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    fs::write(&tmp, text.as_bytes()).map_err(|e| format!("写盘失败（{}）：{}", tmp.display(), e))?;
    fs::rename(&tmp, path).map_err(|e| format!("替换文件失败（{}）：{}", path.display(), e))?;
    Ok(())
}

// ───────────────────────────── 快照 / 应用 ─────────────────────────────
// 文档结构住在 editor-core（`editor_core::project`），这里只负责「内存状态 ↔ 文档」的搬运。

/// 场景状态 → 文档。
pub fn scene_doc(s: &SceneState) -> SceneDoc {
    SceneDoc {
        selected: s.selected,
        pos: s.pos,
        rot: s.rot,
        scale: s.scale,
        speed: s.speed,
        jump: s.jump,
        fov: s.fov,
        light_intensity: s.light_intensity,
        hp: s.hp,
        main_cam: s.main_cam,
        fx_loop: s.fx_loop,
        cast_shadow: s.cast_shadow,
        visible: s.entities.iter().map(|e| e.visible).collect(),
        locked: s.entities.iter().map(|e| e.locked).collect(),
    }
}

/// 特效状态 → 文档。
pub fn vfx_doc(v: &VfxState) -> VfxDoc {
    VfxDoc {
        selected: v.selected,
        looping: v.looping,
        speed: v.speed,
        color: v.color,
        hue: v.hue,
        sat: v.sat,
        warm: v.warm,
        shape: v.shape,
        radius: v.radius,
        rate: v.rate,
        lifetime: v.lifetime,
        speed_p: v.speed_p,
        size: v.size,
        count: v.count,
        brightness: v.brightness,
        noise: v.noise,
        turbulence: v.turbulence,
        gravity: v.gravity,
        trail: v.trail,
        clips: v.clip_docs(),
        xfade_secs: v.xfade_secs,
        loop_a: v.loop_a,
        loop_b: v.loop_b,
    }
}

/// 从当前编辑器状态拍一份工程文档。
pub fn snapshot(app: &EditorApp) -> ProjectDoc {
    ProjectDoc {
        version: FORMAT_VERSION,
        scene: scene_doc(&app.scene),
        vfx: vfx_doc(&app.vfx),
        anim: AnimDoc::from_state(&app.anim),
        rules: app.rules.clone(),
    }
}

/// 工程签名：当前快照的紧凑 toml 串。和 `app.saved_sig` 比 → 脏标记；也用来判断设置有没有变。
pub fn project_sig(app: &EditorApp) -> String {
    toml::to_string(&snapshot(app)).unwrap_or_default()
}

/// 把工程文档盖到 app 上：先重置成内置骨架（实体名 / 通道名 / 默认值），再逐项覆盖。
pub fn apply(app: &mut EditorApp, doc: &ProjectDoc) {
    // ── v0.78.0 引擎壳约束（老工程缺 [rules] → 默认：游戏前后端分离 + 禁止上帝对象）
    app.rules = doc.rules.clone();
    app.rules.sanitize();
    // ── 场景
    let mut s = SceneState::new();
    let sd = &doc.scene;
    s.selected = sd.selected.min(s.entities.len().saturating_sub(1));
    s.pos = sd.pos;
    s.rot = sd.rot;
    s.scale = sd.scale;
    s.speed = sd.speed;
    s.jump = sd.jump;
    s.fov = sd.fov;
    s.light_intensity = sd.light_intensity;
    s.hp = sd.hp;
    s.main_cam = sd.main_cam;
    s.fx_loop = sd.fx_loop;
    s.cast_shadow = sd.cast_shadow;
    for (i, e) in s.entities.iter_mut().enumerate() {
        if let Some(v) = sd.visible.get(i) {
            e.visible = *v;
        }
        if let Some(l) = sd.locked.get(i) {
            e.locked = *l;
        }
    }
    app.scene = s;

    // ── 特效（v0.79.0：没用到外部特效时懒加载，不解析全量库）
    let vd = &doc.vfx;
    let need_full = vd.selected >= crate::vfx::KIND_KEYS.len() || !vd.clips.is_empty();
    let mut v = if need_full {
        VfxState::new()
    } else {
        VfxState::new_lazy()
    };
    v.selected = vd.selected.min(v.effects.len().saturating_sub(1));
    v.looping = vd.looping;
    v.speed = vd.speed;
    v.color = vd.color;
    v.hue = vd.hue;
    v.sat = vd.sat;
    v.warm = vd.warm;
    v.shape = vd.shape;
    v.radius = vd.radius;
    v.rate = vd.rate;
    v.lifetime = vd.lifetime;
    v.speed_p = vd.speed_p;
    v.size = vd.size;
    v.count = vd.count;
    v.brightness = vd.brightness;
    v.noise = vd.noise;
    v.turbulence = vd.turbulence;
    v.gravity = vd.gravity;
    v.trail = vd.trail;
    // 第 40 轮：交叉淡化过渡秒数 / 循环区间随工程恢复
    v.xfade_secs = if vd.xfade_secs.is_finite() {
        vd.xfade_secs.clamp(0.05, 30.0)
    } else {
        0.30
    };
    v.loop_a = vd.loop_a.max(0.0);
    v.loop_b = vd.loop_b.max(0.0);
    v.loop_on = v.loop_b > v.loop_a + 0.05;
    // 第 29 轮：合成时间线随工程落盘。老档（v1）没有 clips → 按选中特效重建整层（和以前一致）。
    if vd.clips.is_empty() {
        v.rebuild_clips();
    } else {
        v.clips_from_docs(&vd.clips);
    }
    app.vfx = v;

    // ── 动画
    // 四个视图开关（吸附整帧 / 洋葱皮 / 轨迹 / 缩略图）是偏好（ui.toml），不是工程数据：
    // Ctrl+O / 启动恢复换掉整份 AnimState 时要把当前值带过来，否则会被冲回默认。
    let keep_view = (
        app.anim.snap,
        app.anim.onion,
        app.anim.trail,
        app.anim.show_thumbs,
        app.anim.show_curve,
        app.anim.tl_zoom,
        app.anim.tl_scroll,
        app.anim.cam,
    );
    // 第十轮：先按工程里存的骨架 key 造对应骨架（动作库 / 通道表 / 示例动作都是该骨架的），旧工程的缺省 = 人形
    // 第十一轮：rig = "custom" 时从 [anim.custom] 还原自定义骨架（骨架缺失 / 损坏就回落人形）
    let rig = editor_core::skeleton::RigId::from_key(&doc.anim.rig);
    let ad = &doc.anim;
    let mut a = if rig == editor_core::skeleton::RigId::Custom {
        let sd_skel = ad.custom.as_ref().map(|sd| (sd, sd.to_skeleton()));
        match sd_skel {
            Some((sd, Ok(skel))) => {
                let base = AnimState::for_rig(editor_core::skeleton::RigId::Humanoid);
                let want = ad.clips.len().max(1);
                let mut clips = base.clips.clone();
                while clips.len() < want {
                    let src = clips.len() % base.clips.len();
                    let mut c = clips[src].clone();
                    c.name = editor_core::anim::intern(format!("动作 {}", clips.len() + 1));
                    clips.push(c);
                }
                clips.truncate(want);
                for cl in &mut clips {
                    editor_core::anim::refit_clip(cl, &skel);
                }
                let mut st = base;
                st.load_custom(skel, sd.origin_rig(), clips, ad.seq.clone(), ad.cur);
                st
            }
            _ => AnimState::for_rig(editor_core::skeleton::RigId::Humanoid),
        }
    } else {
        AnimState::for_rig(rig)
    };
    a.snap = keep_view.0;
    a.onion = keep_view.1;
    a.trail = keep_view.2;
    a.show_thumbs = keep_view.3;
    a.show_curve = keep_view.4;
    a.tl_zoom = keep_view.5;
    a.tl_scroll = keep_view.6;
    a.cam = keep_view.7;
    a.cur = ad.cur.min(a.clips.len().saturating_sub(1));
    let seq: Vec<usize> = ad
        .seq
        .iter()
        .copied()
        .filter(|i| *i < a.clips.len())
        .collect();
    if !seq.is_empty() {
        a.seq = seq;
    }
    for (ci, cd) in ad.clips.iter().enumerate() {
        if ci >= a.clips.len() {
            break;
        }
        cd.apply_to(&mut a.clips[ci]);
    }
    let len = a.clips[a.cur].len_out();
    // 入出点跟着工程走：缺省（旧文件 / 默认）回 [0, len]
    a.in_f = ad.in_f.clamp(0.0, (len - 1.0).max(0.0));
    let o = if ad.out_f <= 0.0 { len } else { ad.out_f };
    a.out_f = o.clamp(a.in_f + 1.0, len.max(a.in_f + 1.0));
    // 播放头停在入点上（F5 入点 → 打开后就在 F5，而不是停在区间外的 F0）
    // 注意：AnimState.time 的单位是「帧」，不是秒（tick 里 time += dt * FPS）。
    a.time = a.in_f;
    // 视野按当前动作长度夹一遍（换工程 / 换动作后 tl_scroll 可能越界）
    a.tl_clamp();
    a.playing = false;
    a.last_cut_delta = None;
    a.last_cut_desc = None;
    app.anim = a;
}

/// 第十一轮：把磁盘上的 .gltf / .glb 骨架导进来——替换当前自定义骨架（内置三套模板不动），
/// 动作库换成两份自动示例，切到动画工作区并展开骨骼树。返回给 Toast 的一句话。
pub fn import_gltf(app: &mut EditorApp, path: &Path) -> Result<String, String> {
    use editor_core::skeleton::RigId;
    let r = editor_core::gltf::import_file(path)?;
    let raw_h = r.raw_height;
    let scaled = r.scaled;
    let total = r.total_nodes;
    let skel = r.skeleton;
    let nb = skel.bones.len();
    let nch = skel.defs.len();
    let name = skel.name.to_string();
    let _ = app.anim.import_custom(skel, RigId::Custom);
    app.workspace = Workspace::Anim;
    app.rig_tree_open = true;
    let mut msg = format!("已导入「{}」· {} 根骨 · {} 通道", name, nb, nch);
    if total > nb {
        msg.push_str(&format!("（文件里 {} 个节点，只取前 {} 根）", total, nb));
    }
    if scaled {
        msg.push_str(&format!("· 原始高 {:.1}cm 不在 40–600，已按 170cm 等比缩放", raw_h));
    }
    msg.push_str("· 动作库已换成「导入 · 待机 / 导入 · 摆臂」· Ctrl+S 才存进工程");
    Ok(msg)
}

/// 工程恢复到「内置示例」（场景 / 特效 / 动画全回演示数据）。
pub fn reset_demo(app: &mut EditorApp) {
    app.scene = SceneState::new();
    app.vfx = VfxState::new_lazy();
    // 视图开关属于偏好，重置演示数据不动它们
    let keep_view = (
        app.anim.snap,
        app.anim.onion,
        app.anim.trail,
        app.anim.show_thumbs,
        app.anim.show_curve,
        app.anim.tl_zoom,
        app.anim.tl_scroll,
        app.anim.cam,
    );
    app.anim = AnimState::new();
    app.anim.snap = keep_view.0;
    app.anim.onion = keep_view.1;
    app.anim.trail = keep_view.2;
    app.anim.show_thumbs = keep_view.3;
    app.anim.show_curve = keep_view.4;
    app.anim.tl_zoom = keep_view.5;
    app.anim.tl_scroll = keep_view.6;
    app.anim.cam = keep_view.7;
    app.anim.tl_clamp();
}

// ───────────────────────────── 当前工程路径 ─────────────────────────────

/// 当前会话在编辑的工程文件：`app.project_file`（另存为 / 记忆的上次工程）优先，否则数据目录里的 `project.toml`。
pub fn active_project_path(app: &EditorApp) -> PathBuf {
    app.project_file.clone().unwrap_or_else(project_path)
}

pub fn home_dir() -> Option<PathBuf> {
    std::env::var("HOME")
        .ok()
        .filter(|h| !h.is_empty())
        .or_else(|| std::env::var("USERPROFILE").ok().filter(|h| !h.is_empty()))
        .map(PathBuf::from)
}

/// 词法规整路径里的 `.` / `..`（不碰文件系统）。
fn normalize_path(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                } else if !out.has_root() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// 把「另存为」对话框里敲的路径变成绝对路径：
/// - 空 → 报错；`~` / `~/x` / `~\x` → 主目录；相对路径 → 落在数据目录下；
/// - 没写后缀自动补 `.toml`；写了别的后缀拒绝；指向已存在的目录拒绝。
pub fn resolve_project_path(input: &str) -> Result<PathBuf, String> {
    let raw = input.trim();
    if raw.is_empty() {
        return Err("路径不能为空".into());
    }
    let need_home = || "找不到主目录（HOME / USERPROFILE 都没设）".to_string();
    let expanded: PathBuf = if raw == "~" {
        home_dir().ok_or_else(need_home)?
    } else if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        home_dir().ok_or_else(need_home)?.join(rest)
    } else {
        PathBuf::from(raw)
    };
    let mut p = if expanded.is_absolute() {
        expanded
    } else {
        data_dir().join(expanded)
    };
    p = normalize_path(&p);
    match p.extension().map(|e| e.to_string_lossy().to_lowercase()) {
        None => {
            p.set_extension("toml");
        }
        Some(ext) if ext == "toml" => {}
        Some(ext) => return Err(format!("工程文件要用 .toml 后缀（现在是 .{}）", ext)),
    }
    if p.is_dir() {
        return Err(format!("{} 是一个目录，不是工程文件", p.display()));
    }
    if p.file_name().is_none() {
        return Err("路径里没有文件名".into());
    }
    Ok(p)
}

/// 第十一轮：解析 glTF 导入弹窗里填的路径（`~` 展开、相对路径落在数据目录、必须是存在的 .gltf / .glb 文件）。
pub fn resolve_import_path(input: &str) -> Result<PathBuf, String> {
    let raw = input.trim();
    if raw.is_empty() {
        return Err("路径不能为空".into());
    }
    let expanded: PathBuf = if raw == "~" {
        home_dir().ok_or_else(|| "找不到主目录（HOME / USERPROFILE 都没设）".to_string())?
    } else if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        home_dir()
            .ok_or_else(|| "找不到主目录（HOME / USERPROFILE 都没设）".to_string())?
            .join(rest)
    } else {
        PathBuf::from(raw)
    };
    let p = if expanded.is_absolute() {
        expanded
    } else {
        data_dir().join(expanded)
    };
    let p = normalize_path(&p);
    match p.extension().map(|e| e.to_string_lossy().to_lowercase()) {
        Some(ext) if ext == "gltf" || ext == "glb" => {}
        Some(ext) => return Err(format!("只支持 .gltf / .glb 骨架文件（现在是 .{}）", ext)),
        None => return Err("要写清楚是 .gltf 还是 .glb 文件".into()),
    }
    if !p.exists() {
        return Err(format!("找不到文件：{}", p.display()));
    }
    if p.is_dir() {
        return Err(format!("{} 是一个目录，不是 glTF 文件", p.display()));
    }
    Ok(p)
}

/// 第 68 轮：解析自定义舞台模型路径（.glb / .obj；支持首尾引号、`~`、相对当前目录或数据目录）。
pub fn resolve_model_path(input: &str) -> Result<PathBuf, String> {
    let raw = input.trim().trim_matches('"').trim_matches('\'').trim();
    if raw.is_empty() {
        return Err("路径不能为空".into());
    }
    let expanded: PathBuf = if raw == "~" {
        home_dir().ok_or_else(|| "找不到主目录（HOME / USERPROFILE 都没设）".to_string())?
    } else if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        home_dir()
            .ok_or_else(|| "找不到主目录（HOME / USERPROFILE 都没设）".to_string())?
            .join(rest)
    } else {
        PathBuf::from(raw)
    };
    let mut p = if expanded.is_absolute() {
        expanded
    } else if expanded.exists() {
        expanded
    } else {
        data_dir().join(expanded)
    };
    p = normalize_path(&p);
    match p.extension().map(|e| e.to_string_lossy().to_lowercase()) {
        Some(ext) if ext == "glb" || ext == "obj" => {}
        Some(ext) => return Err(format!("只支持 .glb / .obj 模型文件（现在是 .{}）", ext)),
        None => return Err("要写清楚是 .glb 还是 .obj 文件".into()),
    }
    if !p.exists() {
        return Err(format!("找不到文件：{}", p.display()));
    }
    if p.is_dir() {
        return Err(format!("{} 是一个目录，不是模型文件", p.display()));
    }
    Ok(p)
}

/// 第十二轮：解析「导出 glTF 骨架」弹窗里填的路径（`~` 展开、相对路径落数据目录、没写后缀自动补 `.gltf`、只认 `.gltf`）。
pub fn resolve_export_path(input: &str) -> Result<PathBuf, String> {
    let raw = input.trim();
    if raw.is_empty() {
        return Err("路径不能为空".into());
    }
    let need_home = || "找不到主目录（HOME / USERPROFILE 都没设）".to_string();
    let expanded: PathBuf = if raw == "~" {
        home_dir().ok_or_else(need_home)?
    } else if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        home_dir().ok_or_else(need_home)?.join(rest)
    } else {
        PathBuf::from(raw)
    };
    let mut p = if expanded.is_absolute() {
        expanded
    } else {
        data_dir().join(expanded)
    };
    p = normalize_path(&p);
    match p.extension().map(|e| e.to_string_lossy().to_lowercase()) {
        None => {
            p.set_extension("gltf");
        }
        Some(ext) if ext == "gltf" => {}
        Some(ext) if ext == "glb" => {
            return Err("导出只写 .gltf（JSON 文本）；.glb（二进制）暂不支持".into());
        }
        Some(ext) => return Err(format!("骨架导出要用 .gltf 后缀（现在是 .{}）", ext)),
    }
    if p.is_dir() {
        return Err(format!("{} 是一个目录，请写到文件", p.display()));
    }
    if p.file_name().is_none() {
        return Err("路径里没有文件名".into());
    }
    Ok(p)
}

/// 第十二轮：给「导出 glTF」挑一个默认落盘路径（`{骨架名}.gltf`，重名自动 `-2` / `-3`）。
pub fn suggest_export_path(dir: &Path, skel_name: &str) -> PathBuf {
    let tail = skel_name.split(" · ").last().unwrap_or(skel_name);
    let base: String = tail
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .collect::<String>()
        .trim_matches('-')
        .to_string();
    let base = if base.is_empty() { "skeleton".to_string() } else { base };
    let first = dir.join(format!("{base}.gltf"));
    if !first.exists() {
        return first;
    }
    for i in 2..1000 {
        let p = dir.join(format!("{base}-{i}.gltf"));
        if !p.exists() {
            return p;
        }
    }
    first
}

/// 第十二轮：把当前骨架按静止姿势导出成 `.gltf`（父目录不存在会建）。
/// 返回 Toast 文案：「已导出骨架「…」→ …（N 根骨 + K 个末端 = M 个节点 · X.X KB · 能导回本编辑器，也能拖进 Blender）」。
pub fn export_gltf(app: &EditorApp, path: &Path) -> Result<String, String> {
    let skel = app.anim.skeleton();
    let name = skel.name.to_string();
    let nb = skel.bones.len();
    if let Some(par) = path.parent() {
        if !par.as_os_str().is_empty() && !par.exists() {
            std::fs::create_dir_all(par)
                .map_err(|e| format!("建不了目录 {}（{}）", par.display(), e))?;
        }
    }
    let ex = editor_core::gltf::export_file(skel, path)?;
    let kb = ex.json.len() as f32 / 1024.0;
    let mut msg = format!(
        "已导出骨架「{}」→ {}（{} 根骨",
        name,
        path.display(),
        nb
    );
    if ex.end_nodes > 0 {
        msg.push_str(&format!(" + {} 个末端节点 = {} 节点", ex.end_nodes, ex.nodes));
    } else {
        msg.push_str(&format!(" = {} 节点", ex.nodes));
    }
    msg.push_str(&format!(" · {:.1} KB · 能导回本编辑器，也能拖进 Blender）", kb));
    Ok(msg)
}

/// 在 `dir` 里挑一个还没被占用的另存为文件名（`project-copy.toml` / `-2` / `-3` …）。
pub fn suggest_name_in(dir: &Path) -> PathBuf {
    let first = dir.join("project-copy.toml");
    if !first.exists() {
        return first;
    }
    for i in 2..1000 {
        let p = dir.join(format!("project-copy-{}.toml", i));
        if !p.exists() {
            return p;
        }
    }
    first
}

/// 「另存为」对话框的默认路径：数据目录里挑一个还没被占用的名字。
pub fn suggest_save_as_path() -> PathBuf {
    suggest_name_in(&data_dir())
}

// ───────────────────────────── 工程读写 ─────────────────────────────

fn save_to(app: &mut EditorApp, path: &Path) -> Result<(PathBuf, usize), String> {
    let doc = snapshot(app);
    let text = doc.to_toml_pretty()?;
    write_atomic(path, &text)?;
    app.saved_sig = project_sig(app);
    app.dirty = false;
    app.saved_once = true;
    Ok((path.to_path_buf(), text.len()))
}

/// 保存工程到当前路径（`app.project_file`，没另存过就是数据目录的 `project.toml`）。成功后同步 `saved_sig` 并置 `saved_once`。
pub fn save_project(app: &mut EditorApp) -> Result<(PathBuf, usize), String> {
    let path = active_project_path(app);
    save_to(app, &path)
}

/// 另存为：写到指定路径，成功后**当前工程路径切到那里**（之后 Ctrl+S / Ctrl+O / 状态栏提示都跟着走）。
pub fn save_project_as(app: &mut EditorApp, path: &Path) -> Result<(PathBuf, usize), String> {
    let out = save_to(app, path)?;
    app.project_file = Some(path.to_path_buf());
    Ok(out)
}

fn load_from(app: &mut EditorApp, path: &Path) -> Result<PathBuf, String> {
    let text = fs::read_to_string(path).map_err(|_| {
        format!(
            "还没保存过工程：找不到 {}（先按 Ctrl+S 保存一次）",
            path.display()
        )
    })?;
    let doc = ProjectDoc::from_toml(&text)?;
    apply(app, &doc);
    app.saved_sig = project_sig(app);
    app.dirty = false;
    app.saved_once = true;
    Ok(path.to_path_buf())
}

/// 读取当前工程路径并套到编辑器上。文件不存在 / 解析失败 / 版本过新都返回一句人话。
pub fn load_project(app: &mut EditorApp) -> Result<PathBuf, String> {
    let path = active_project_path(app);
    load_from(app, &path)
}

// ───────────────────────────── 设置（ui.toml）─────────────────────────────

fn variant_to_str(v: Variant) -> &'static str {
    match v {
        Variant::Default => "default",
        Variant::HighContrast => "hc",
        Variant::Colorblind => "cb",
    }
}

fn variant_from_str(s: &str) -> Variant {
    match s {
        "hc" | "high-contrast" => Variant::HighContrast,
        "cb" | "colorblind" => Variant::Colorblind,
        _ => Variant::Default,
    }
}

fn ws_to_str(w: Workspace) -> &'static str {
    match w {
        Workspace::Scene => "scene",
        Workspace::Vfx => "vfx",
        Workspace::Anim => "anim",
    }
}

fn ws_from_str(s: &str) -> Workspace {
    match s {
        "vfx" => Workspace::Vfx,
        "anim" => Workspace::Anim,
        _ => Workspace::Scene,
    }
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct UiSettings {
    pub theme_variant: String,
    pub reduce_motion: bool,
    /// 特效名称语言："zh"（默认，全中文）或 "en"（全英文）。
    pub vfx_name_lang: String,
    /// 特效舞台相机（第 50 轮）：环绕角度（度）/ 距离（米）/ 地面平移（米），中键操作后落盘。
    pub vfx_cam_yaw: f32,
    pub vfx_cam_pitch: f32,
    pub vfx_cam_dist: f32,
    pub vfx_cam_tx: f32,
    pub vfx_cam_tz: f32,
    /// 第 68 轮：自定义舞台模型路径（空 = 没导入）。
    pub vfx_stage_model: String,
    /// 第 68 轮：舞台类型（0 灰模人偶 / 1 球体 / 2 平面 / 3 空舞台 / 4 自定义）。
    pub vfx_stage: u8,
    /// 第 60 轮：左栏排序（0 默认顺序 / 1 按名称 / 2 按来源）。
    pub vfx_lib_sort: u8,
    /// 第 70 轮：收藏 / 最近打开的整套特效 key。
    pub vfx_fav_keys: Vec<String>,
    pub vfx_recent_keys: Vec<String>,
    /// 第 59 轮：右栏基本 / 高级页与 12 块卡片的折叠状态（空 = 用默认折叠）。
    pub vfx_basic: bool,
    pub vfx_sec_open: Vec<bool>,
    pub workspace: String,
    pub anim_left_collapsed: bool,
    pub anim_right_collapsed: bool,
    pub scene_bottom_open: bool,
    /// 第 70 轮：场景底栏默认收起（旧字段老配置多为 true，换新字段做一次迁移；之后仍随用户开合保存）。
    pub scene_bottom_open_v2: bool,
    pub anim_snap: bool,
    pub anim_onion: bool,
    pub anim_trail: bool,
    pub anim_show_thumbs: bool,
    pub anim_curve: bool,
    /// 动画时间轴视野：倍率（1.0 = 全片）+ 视野起点（输出帧）
    pub anim_zoom: f32,
    pub anim_scroll: f32,
    /// 3D 舞台轨道相机（yaw / pitch 弧度、距离 cm）——第九轮
    pub anim_cam_yaw: f32,
    pub anim_cam_pitch: f32,
    pub anim_cam_dist: f32,
    /// 上次打开 / 另存为的工程文件（绝对路径；空 = 数据目录里的默认 project.toml）
    pub last_project: String,
    /// v0.78.0：Blender 风格右栏页签状态 + 底部自定义页（随 ui.toml 落盘）。
    pub inspector: ui_kit::inspector::InspectorState,
    /// v0.80.0：场景视口渲染后处理（曝光 / 色调映射 / 泛光 / 暗角 / 背景）。
    pub render: crate::render3d::RenderSettings,
}

impl Default for UiSettings {
    fn default() -> Self {
        Self {
            theme_variant: "default".into(),
            reduce_motion: false,
            vfx_name_lang: "zh".into(),
            vfx_cam_yaw: crate::vfx_render::VfxCam::DEFAULT.yaw,
            vfx_cam_pitch: crate::vfx_render::VfxCam::DEFAULT.pitch,
            vfx_cam_dist: crate::vfx_render::VfxCam::DEFAULT.dist,
            vfx_cam_tx: crate::vfx_render::VfxCam::DEFAULT.tx,
            vfx_cam_tz: crate::vfx_render::VfxCam::DEFAULT.tz,
            vfx_stage_model: String::new(),
            vfx_stage: 0,
            vfx_lib_sort: 0,
            vfx_fav_keys: Vec::new(),
            vfx_recent_keys: Vec::new(),
            vfx_basic: true,
            vfx_sec_open: Vec::new(),
            workspace: "scene".into(),
            anim_left_collapsed: false,
            anim_right_collapsed: false,
            scene_bottom_open: false,
            scene_bottom_open_v2: false,
            anim_snap: true,
            anim_onion: true,
            anim_trail: true,
            anim_show_thumbs: true,
            anim_curve: true,
            anim_zoom: 1.0,
            anim_scroll: 0.0,
            anim_cam_yaw: crate::anim::CAM_DEFAULT.yaw,
            anim_cam_pitch: crate::anim::CAM_DEFAULT.pitch,
            anim_cam_dist: crate::anim::CAM_DEFAULT.dist,
            last_project: String::new(),
            inspector: ui_kit::inspector::InspectorState::default(),
            render: crate::render3d::RenderSettings::default(),
        }
    }
}

impl UiSettings {
    fn from_app(app: &EditorApp) -> Self {
        Self {
            theme_variant: variant_to_str(app.theme_variant).into(),
            reduce_motion: app.reduce_motion,
            vfx_name_lang: if app.vfx.name_en { "en".into() } else { "zh".into() },
            vfx_cam_yaw: app.vfx.cam.yaw,
            vfx_cam_pitch: app.vfx.cam.pitch,
            vfx_cam_dist: app.vfx.cam.dist,
            vfx_cam_tx: app.vfx.cam.tx,
            vfx_cam_tz: app.vfx.cam.tz,
            vfx_stage_model: app.vfx.stage_model_path.clone(),
            vfx_stage: app.vfx.stage.min(5) as u8,
            vfx_lib_sort: app.vfx.lib_sort.min(2),
            vfx_fav_keys: app.vfx.fav_keys.iter().cloned().collect(),
            vfx_recent_keys: app.vfx.recent_keys.clone(),
            vfx_basic: app.vfx.basic,
            vfx_sec_open: app.vfx.sec_open.to_vec(),
            workspace: ws_to_str(app.workspace).into(),
            anim_left_collapsed: app.anim_left_collapsed,
            anim_right_collapsed: app.anim_right_collapsed,
            scene_bottom_open: app.scene.bottom_open,
            scene_bottom_open_v2: app.scene.bottom_open,
            anim_snap: app.anim.snap,
            anim_onion: app.anim.onion,
            anim_trail: app.anim.trail,
            anim_show_thumbs: app.anim.show_thumbs,
            anim_curve: app.anim.show_curve,
            anim_zoom: app.anim.tl_zoom,
            anim_scroll: app.anim.tl_scroll,
            anim_cam_yaw: app.anim.cam.yaw,
            anim_cam_pitch: app.anim.cam.pitch,
            anim_cam_dist: app.anim.cam.dist,
            last_project: app
                .project_file
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            inspector: app.inspector.clone(),
            render: app
                .kernel
                .as_ref()
                .map(|k| k.renderer.settings.clone())
                .unwrap_or_default(),
        }
    }

    fn apply_to(&self, app: &mut EditorApp) {
        app.theme_variant = variant_from_str(&self.theme_variant);
        app.reduce_motion = self.reduce_motion;
        app.vfx.name_en = self.vfx_name_lang.eq_ignore_ascii_case("en");
        app.vfx.cam = vfx_cam_of(self);
        app.vfx.lib_sort = self.vfx_lib_sort.min(2);
        app.vfx.fav_keys = self.vfx_fav_keys.iter().cloned().collect();
        app.vfx.recent_keys = self.vfx_recent_keys.iter().take(16).cloned().collect();
        app.vfx.stage_model_path = self.vfx_stage_model.clone();
        if !self.vfx_stage_model.trim().is_empty() {
            // 模型文件可能已被移走：忽略错误，保留原路径，界面可重新导入
            let _ = crate::stage_actor::load_custom_model(std::path::Path::new(&self.vfx_stage_model));
        }
        // 舞台类型一并恢复：自定义舞台需模型确实加载成功，空舞台（3）可独立保存
        let want_stage = (self.vfx_stage as usize).min(5);
        app.vfx.stage = match want_stage {
            4 if crate::stage_actor::custom_model().is_some() => 4,
            4 => 0,
            other => other,
        };
        app.vfx.basic = self.vfx_basic;
        if self.vfx_sec_open.len() == app.vfx.sec_open.len() {
            app.vfx.sec_open.copy_from_slice(&self.vfx_sec_open);
        }
        app.workspace = ws_from_str(&self.workspace);
        app.anim_left_collapsed = self.anim_left_collapsed;
        app.anim_right_collapsed = self.anim_right_collapsed;
        app.scene.bottom_open = self.scene_bottom_open_v2;
        app.anim.snap = self.anim_snap;
        app.anim.onion = self.anim_onion;
        app.anim.trail = self.anim_trail;
        app.anim.show_thumbs = self.anim_show_thumbs;
        app.anim.show_curve = self.anim_curve;
        app.anim.tl_zoom = if self.anim_zoom.is_finite() { self.anim_zoom } else { 1.0 };
        app.anim.tl_scroll = if self.anim_scroll.is_finite() { self.anim_scroll } else { 0.0 };
        app.anim.tl_clamp();
        app.anim.cam.yaw = self.anim_cam_yaw;
        app.anim.cam.pitch = self.anim_cam_pitch;
        app.anim.cam.dist = self.anim_cam_dist;
        app.anim.cam.clamp(); // 非有限值 / 越界在这里兜底回默认
        app.inspector = self.inspector.clone();
        app.inspector.last_sel = [usize::MAX; 3];
        if let Some(k) = app.kernel.as_mut() {
            k.renderer.settings = self.render.clone().sanitized();
        }

        let last = self.last_project.trim();
        app.project_file = if last.is_empty() {
            None
        } else {
            Some(PathBuf::from(last))
        };
    }
}

/// 从设置读出特效舞台相机，并兜底夹回合法范围（旧档缺字段 = 默认机位）。
pub fn vfx_cam_of(s: &UiSettings) -> crate::vfx_render::VfxCam {
    crate::vfx_render::VfxCam {
        yaw: s.vfx_cam_yaw,
        pitch: s.vfx_cam_pitch,
        dist: s.vfx_cam_dist,
        tx: s.vfx_cam_tx,
        tz: s.vfx_cam_tz,
    }
    .sanitize()
}

pub fn settings_string(app: &EditorApp) -> String {
    toml::to_string(&UiSettings::from_app(app)).unwrap_or_default()
}

pub fn save_settings(app: &EditorApp) -> bool {
    let text = settings_string(app);
    write_atomic(&settings_path(), &text).is_ok()
}

/// 启动时还原：`ui.toml` 总是读；`project.toml` 只在不是开发钩子（`EDITOR_VIEW`）启动、
/// 也没设 `EDITOR_NO_RESTORE=1` 时自动恢复。坏文件不崩，回示例数据并 toast 报原因。
pub fn restore_session(app: &mut EditorApp) {
    let had_settings = match fs::read_to_string(settings_path()) {
        Ok(text) => match toml::from_str::<UiSettings>(&text) {
            Ok(s) => {
                s.apply_to(app);
                true
            }
            Err(_) => {
                app.toast("ui.toml 解析失败，已用默认偏好（下次保存会覆盖）");
                false
            }
        },
        Err(_) => false,
    };
    let _ = had_settings;
    app.ui_sig = settings_string(app);

    let dev_view = std::env::var("EDITOR_VIEW")
        .map(|v| !v.is_empty())
        .unwrap_or(false);
    let no_restore = std::env::var("EDITOR_NO_RESTORE")
        .map(|v| v == "1")
        .unwrap_or(false);
    let path = active_project_path(app);
    if dev_view || no_restore || !path.exists() {
        app.saved_sig = project_sig(app);
        app.dirty = false;
        return;
    }
    match load_project(app) {
        Ok(p) => {
            // 打开工程会停住动画 / 清空时间轴状态；启动恢复也一样
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| p.display().to_string());
            app.toast(format!("已恢复上次保存的工程 · {}（Ctrl+O 可重新打开）", name));
        }
        Err(e) => {
            app.toast(format!("工程没能恢复：{}（先用内置示例）", e));
            app.saved_sig = project_sig(app);
            app.dirty = false;
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use editor_core::project::AnimDoc;

    /// editor-core 里的 `Default`（缺字段 / 默认档的兜底值）必须和内置演示数据一模一样，
    /// 否则旧档缺字段时读出来的值会和新建工程不一致。
    #[test]
    fn doc_defaults_match_demo_state() {
        assert_eq!(scene_doc(&SceneState::new()), SceneDoc::default());
        let mut vd = vfx_doc(&VfxState::new());
        // 第 72 轮：新建状态默认只放 1 个「整套特效」片段（不自动拆层）
        assert_eq!(vd.clips.len(), 1);
        assert_eq!(vd.clips[0].layer, crate::vfx::WHOLE_LAYER_KEY);
        vd.clips.clear();
        assert_eq!(vd, VfxDoc::default());
        assert_eq!(AnimDoc::from_state(&AnimState::new()), AnimDoc::default());
    }

    /// 第 29 轮：合成时间线（切特效 / 加组件 / 挪片段 / 调色）写进工程 → toml → 读回 → 新状态还原，片段逐项一致。
    #[test]
    fn vfx_timeline_roundtrips_through_project_toml() {
        let mut v = VfxState::new();
        v.select(5); // 魔法阵
        v.time = 0.6;
        v.add_component(0, 5, 1.2); // 火焰 · 第 6 层加到 1.2 s
        v.selected_clip = Some(v.clips.len() - 1);
        v.hue = 42.0;
        v.sat = 1.35;
        v.warm = -0.25;
        v.color = [40, 200, 255];
        v.ox = 1.5;
        v.oz = -0.5;
        v.scale = 1.5;
        v.write_sliders_to_clips(); // 只改选中片段
        v.clips[1].start = 0.36; // 挪一段（时间线按 0.02 s 吸附）
        v.clips[1].dur = 0.9; // 裁一段
        v.clips[1].offset = 0.2;

        let doc = vfx_doc(&v);
        let proj = ProjectDoc {
            vfx: doc.clone(),
            ..ProjectDoc::default()
        };
        let text = proj.to_toml_pretty().unwrap();
        assert!(text.contains("[[vfx.clips]]"), "{text}");
        let back = ProjectDoc::from_toml(&text).unwrap();
        assert_eq!(back.vfx.clips, doc.clips);
        // 调色滑块也随工程回来
        assert_eq!(back.vfx.color, [40, 200, 255]);
        assert_eq!(back.vfx.hue, 42.0);
        assert_eq!(back.vfx.sat, 1.35);
        assert_eq!(back.vfx.warm, -0.25);

        let mut v2 = VfxState::new();
        v2.clips_from_docs(&back.vfx.clips);
        assert_eq!(vfx_doc(&v2).clips, doc.clips);
        // 调色也随片段回来
        let tinted = v2.clips.last().unwrap();
        assert_eq!(tinted.params.color, [40, 200, 255]);
        assert_eq!(tinted.params.hue, 42.0);
        // 第 30 轮：位置 / 大小也随片段写进工程再读回
        assert_eq!(tinted.params.ox, 1.5);
        assert_eq!(tinted.params.oz, -0.5);
        assert_eq!(tinted.params.scale, 1.5);
        assert_eq!(tinted.kind, 0);
        assert_eq!(tinted.layer, 5);

        // 坏数据：不认识的 key / 层名直接丢；非法数值回退
        let mut docs = back.vfx.clips.clone();
        let n_good = docs.len();
        let mut bad_key = docs[0].clone();
        bad_key.kind = "nope.effect".into();
        docs.push(bad_key);
        let mut bad_layer = docs[0].clone();
        bad_layer.layer = "不存在的层".into();
        docs.push(bad_layer);
        let mut bad_num = docs[0].clone();
        bad_num.layer = docs[0].layer.clone(); // 合法层名，只有数值是坏的
        bad_num.start = f32::NAN;
        bad_num.dur = -5.0;
        bad_num.offset = f32::INFINITY;
        bad_num.params.radius = f32::NAN;
        bad_num.params.ox = f32::NAN;
        bad_num.params.oz = 99.0;
        bad_num.params.scale = -1.0;
        docs.push(bad_num);
        let mut v3 = VfxState::new();
        v3.clips_from_docs(&docs);
        assert_eq!(v3.clips.len(), n_good + 1);
        let c = v3.clips.last().unwrap();
        assert_eq!(c.start, 0.0);
        assert!((c.dur - 0.06).abs() < 1e-6, "dur={}", c.dur); // -5 → 夹到 0.05 → 吸附 0.06
        assert_eq!(c.offset, 0.0);
        assert!(c.params.radius.is_finite());
        // 非法位置 / 大小回退居中、原大小；越界值夹回范围
        assert_eq!(c.params.ox, 0.0);
        assert_eq!(c.params.oz, 5.0);
        assert_eq!(c.params.scale, 0.25);
        // 还原后撤销栈是空的
        assert_eq!(v3.undo_len(), 0);
        assert_eq!(v3.redo_len(), 0);
    }

    #[test]
    fn resolve_accepts_plain_and_adds_toml_ext() {
        let base = std::env::temp_dir().join("engine-editor-test");
        let s = |rel: &str| base.join(rel).to_string_lossy().into_owned();
        let p = resolve_project_path(&s("demo")).unwrap();
        assert_eq!(p, base.join("demo.toml"));
        let p = resolve_project_path(&format!("  {}  ", s("a/b.toml"))).unwrap();
        assert_eq!(p, base.join("a/b.toml"));
        let p = resolve_project_path(&s("x/../c.toml")).unwrap();
        assert_eq!(p, base.join("c.toml"));
    }

    #[test]
    fn resolve_rejects_empty_and_wrong_ext() {
        assert!(resolve_project_path("   ").is_err());
        let e = resolve_project_path(&std::env::temp_dir().join("demo.json").to_string_lossy()).unwrap_err();
        assert!(e.contains(".toml"), "{}", e);
    }

    #[test]
    fn s49_vfx_name_lang_defaults_zh_roundtrips_and_reads_old_ui_toml() {
        // 默认中文
        assert_eq!(UiSettings::default().vfx_name_lang, "zh");
        // 旧 ui.toml 没有这个字段 → 反序列化默认 "zh"
        let old: UiSettings = toml::from_str("theme_variant = \"default\"\nreduce_motion = false\n").unwrap();
        assert_eq!(old.vfx_name_lang, "zh");
        let mut a = crate::app::EditorApp::new(ui_kit::theme::Theme::load());
        assert!(!a.vfx.name_en, "新开默认中文");
        // 切到 English → 设置串带 vfx_name_lang = "en" → 读回并 apply_to 另一实例 → name_en = true
        a.vfx.name_en = true;
        let text = settings_string(&a);
        assert!(text.contains("vfx_name_lang = \"en\""), "{text}");
        let parsed: UiSettings = toml::from_str(&text).unwrap();
        let mut b = crate::app::EditorApp::new(ui_kit::theme::Theme::load());
        parsed.apply_to(&mut b);
        assert!(b.vfx.name_en);
        // 再切回中文 → 落盘 "zh" 并还原
        a.vfx.name_en = false;
        let text2 = settings_string(&a);
        assert!(text2.contains("vfx_name_lang = \"zh\""), "{text2}");
        let parsed2: UiSettings = toml::from_str(&text2).unwrap();
        parsed2.apply_to(&mut b);
        assert!(!b.vfx.name_en);
    }

    #[test]
    fn s59_vfx_lib_view_and_right_panel_state_roundtrip() {
        // 第 59 轮：基本/高级页、右栏 12 块折叠状态都随 ui.toml 落盘（左栏固定缩略图网格，已无列表模式）。
        let mut a = crate::app::EditorApp::new(ui_kit::theme::Theme::load());
        a.vfx.basic = false;
        let mut sec = [false; 13];
        sec[2] = true;
        sec[8] = false;
        a.vfx.sec_open = sec;
        let text = settings_string(&a);
        let parsed: UiSettings = toml::from_str(&text).unwrap();
        assert!(!parsed.vfx_basic);
        assert_eq!(parsed.vfx_sec_open, sec.to_vec());
        let mut b = crate::app::EditorApp::new(ui_kit::theme::Theme::load());
        parsed.apply_to(&mut b);
        assert!(!b.vfx.basic);
        assert_eq!(b.vfx.sec_open, sec);
        // 旧 ui.toml 缺字段：不覆盖 VfxState::new() 的默认折叠；旧版残留的 vfx_lib_list 键也能正常读入（忽略未知键）
        let old: UiSettings = toml::from_str("theme_variant = \"default\"\nvfx_lib_list = true\n").unwrap();
        assert!(old.vfx_basic);
        assert!(old.vfx_sec_open.is_empty());
        let mut c = crate::app::EditorApp::new(ui_kit::theme::Theme::load());
        let before = c.vfx.sec_open;
        old.apply_to(&mut c);
        assert_eq!(c.vfx.sec_open, before);
        // 长度不对（比如老版本长度变化）也不 panic、不改默认
        let bad: UiSettings = toml::from_str("vfx_sec_open = [true, false]\n").unwrap();
        bad.apply_to(&mut c);
        assert_eq!(c.vfx.sec_open, before);
    }

    #[test]
    fn s60_vfx_lib_sort_roundtrip_and_clamp() {
        // 第 60 轮：左栏排序随 ui.toml 落盘；旧档缺字段走默认；非法值夹紧到 0..=2。
        let mut a = crate::app::EditorApp::new(ui_kit::theme::Theme::load());
        assert_eq!(a.vfx.lib_sort, 0);
        a.vfx.lib_sort = 2;
        let text = settings_string(&a);
        assert!(text.contains("vfx_lib_sort = 2"), "{text}");
        let parsed: UiSettings = toml::from_str(&text).unwrap();
        assert_eq!(parsed.vfx_lib_sort, 2);
        let mut b = crate::app::EditorApp::new(ui_kit::theme::Theme::load());
        parsed.apply_to(&mut b);
        assert_eq!(b.vfx.lib_sort, 2);

        let old: UiSettings = toml::from_str("theme_variant = \"default\"\n").unwrap();
        assert_eq!(old.vfx_lib_sort, 0);
        let bad: UiSettings = toml::from_str("vfx_lib_sort = 9\n").unwrap();
        let mut c = crate::app::EditorApp::new(ui_kit::theme::Theme::load());
        bad.apply_to(&mut c);
        assert_eq!(c.vfx.lib_sort, 2, "非法排序值夹紧到最大值");
    }
    #[test]
    fn s83_render_settings_roundtrip_and_old_toml_defaults() {
        use crate::render3d::RenderSettings;
        let mut st = UiSettings::default();
        st.render = RenderSettings::preset(1); // 电影
        st.render.hdri = "hdri/golden_hour.hdr".to_string(); // v0.85.0：HDRI 路径随 ui.toml 落盘
        st.render.ssr = true;
        st.render.ssr_strength = 0.75; // v0.86.0：SSR 开关与强度随 ui.toml 落盘
        st.render.hdri_rot = 130.0;
        st.render.hdri_exposure = 0.8; // v0.86.0：HDRI 旋转角 / 亮度随 ui.toml 落盘
        st.render.fog = true;
        st.render.fog_density = 0.85;
        st.render.fog_falloff = 0.35;
        st.render.fog_sun = 0.7; // v0.87.0：大气雾四字段随 ui.toml 落盘
        st.render.probe = true;
        st.render.probe_x = 1200.0;
        st.render.probe_y = 1700.0;
        st.render.probe_z = -800.0; // v0.88.0：反射探针开关与位置随 ui.toml 落盘
        st.render.render_scale = 0.75; // v0.89.0：渲染缩放随 ui.toml 落盘
        st.render.godrays = true;
        st.render.godray_strength = 0.8;
        st.render.raytrace = true;
        st.render.rt_strength = 0.65; // v0.92.0：体积光开关与强度随 ui.toml 落盘
        st.render.weather = 5;
        st.render.weather_intensity = 1.15;
        st.render.weather_wind = 18.5;
        st.render.weather_temp_c = -12.0;
        st.render.weather_snow_cover = 0.8;
        st.render.weather_anim = false; // v0.94.0：天气预设 / 强度 / 风 / 气温 / 积雪 / 动画随 ui.toml 落盘
        let text = toml::to_string(&st).unwrap();
        let back: UiSettings = toml::from_str(&text).unwrap();
        assert_eq!(back.render, st.render);
        // 旧版 ui.toml 没有 [render]：缺字段回默认（色调映射开、透明背景、无 HDRI）
        let old = text
            .lines()
            .filter(|l| !l.starts_with("exposure") && !l.starts_with("tonemap") && !l.starts_with("bloom") && !l.starts_with("vignette") && !l.starts_with("bg") && !l.starts_with("shadow") && !l.starts_with("ssao") && !l.starts_with("ibl") && !l.starts_with("hdri") && !l.starts_with("ssr") && !l.starts_with("fog") && !l.starts_with("probe") && !l.starts_with("render_scale") && !l.starts_with("godrays") && !l.starts_with("godray") && !l.starts_with("raytrace") && !l.starts_with("rt_") && !l.starts_with("weather"))
            .collect::<Vec<_>>()
            .join("\n");
        let parsed: UiSettings = toml::from_str(&old).unwrap();
        assert_eq!(parsed.render, RenderSettings::default());
        assert!(parsed.render.hdri.is_empty());
        assert!(parsed.render.ssr, "旧档缺 ssr 应回默认开");
        assert_eq!(parsed.render.ssr_strength, 0.65);
        assert_eq!(parsed.render.hdri_rot, 0.0);
        assert_eq!(parsed.render.hdri_exposure, 1.0);
        assert!(!parsed.render.fog, "旧档缺 fog 应回默认关");
        assert_eq!(parsed.render.fog_density, 0.45);
        assert_eq!(parsed.render.fog_falloff, 0.50);
        assert_eq!(parsed.render.fog_sun, 0.55);
        assert!(!parsed.render.probe, "旧档缺 probe 应回默认关");
        assert_eq!(
            (parsed.render.probe_x, parsed.render.probe_y, parsed.render.probe_z),
            (0.0, 1600.0, 0.0)
        );
        assert_eq!(parsed.render.render_scale, 1.0);
        assert!(!parsed.render.godrays, "旧档缺 godrays 应回默认关");
        assert_eq!(parsed.render.godray_strength, 0.55);
        assert!(!parsed.render.raytrace, "旧档缺 raytrace 应回默认关");
        assert_eq!(parsed.render.rt_strength, 0.85);
        assert_eq!(parsed.render.weather, 0, "旧档缺 weather 应回默认晴（天气通道关）");
        assert_eq!(parsed.render.weather_intensity, 1.0);
        assert_eq!(parsed.render.weather_wind, 2.0);
        assert_eq!(parsed.render.weather_temp_c, 18.0);
        assert_eq!(parsed.render.weather_snow_cover, 0.0);
        assert!(parsed.render.weather_anim, "旧档缺 weather_anim 应回默认开");
        assert!(
            !text.contains("weather_time"),
            "天气时间相位是运行时状态，不应落盘（{text}）"
        );
    }

}
