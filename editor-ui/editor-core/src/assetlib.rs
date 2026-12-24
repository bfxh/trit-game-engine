//! 外部素材库：像 Blender 一样把整个文件夹 / 文件拖进窗口就登记（原位引用，不复制）。
//!
//! - [`scan_path`]：文件夹递归扫描（跳过 `.git` / `node_modules` / `target` / 隐藏项），
//!   按扩展名分类为贴图 / 模型 / 特效 / 音频 / 着色器 / Blender 工程 / 其他；
//!   最多保留 [`MAX_ENTRIES`] 条明细，总数与分类计数仍统计全部文件。
//! - [`LibRegistry`]：登记表，随数据目录的 `libraries.toml` 落盘；GUI 拖入与
//!   `editor-app --backend import <路径>` 共用同一份登记表（后端不开窗口、不开工程也能登记）。
//! - Blender 兼容：`.blend` 文件登记为 [`AssetKind::Blender`]（外部工程引用；导出 GLB 后可拖进场景）。

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// 单个素材库最多保留的明细条数（防止几十万文件的目录卡住界面）。
pub const MAX_ENTRIES: usize = 400;
/// 扫描时最多访问的文件数（超过就停，标记 truncated）。
pub const MAX_VISIT: usize = 50_000;

/// 素材分类。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AssetKind {
    Texture,
    Model,
    Effect,
    Audio,
    Shader,
    Blender,
    Other,
}

impl AssetKind {
    pub const ALL: [AssetKind; 7] = [
        AssetKind::Texture,
        AssetKind::Model,
        AssetKind::Effect,
        AssetKind::Audio,
        AssetKind::Shader,
        AssetKind::Blender,
        AssetKind::Other,
    ];
    pub fn idx(self) -> usize {
        match self {
            AssetKind::Texture => 0,
            AssetKind::Model => 1,
            AssetKind::Effect => 2,
            AssetKind::Audio => 3,
            AssetKind::Shader => 4,
            AssetKind::Blender => 5,
            AssetKind::Other => 6,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            AssetKind::Texture => "贴图",
            AssetKind::Model => "模型",
            AssetKind::Effect => "特效",
            AssetKind::Audio => "音频",
            AssetKind::Shader => "着色器",
            AssetKind::Blender => "Blender",
            AssetKind::Other => "其他",
        }
    }
}

/// 按小写扩展名（不带点）分类。
pub fn classify_ext(ext: &str) -> AssetKind {
    match ext.trim_start_matches('.').to_ascii_lowercase().as_str() {
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "tga" | "svg" | "exr" | "hdr"
        | "tif" | "tiff" => AssetKind::Texture,
        "glb" | "gltf" | "obj" | "fbx" | "dae" | "stl" | "ply" | "usd" | "usdz" => {
            AssetKind::Model
        }
        "blend" => AssetKind::Blender,
        "effect" | "vfx" | "tscn" | "dfs" | "dfe" | "niagara" | "upage" => AssetKind::Effect,
        "wav" | "mp3" | "ogg" | "flac" | "aiff" => AssetKind::Audio,
        "glsl" | "frag" | "vert" | "shader" | "wgsl" | "hlsl" | "fx" => AssetKind::Shader,
        _ => AssetKind::Other,
    }
}

/// `.blend` 文件头信息（只读前 12 字节，不解析 DNA / 数据块）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlendInfo {
    /// 版本号文本（如 "4.05" / "2.79"）；压缩或未知时为空。
    pub version: String,
    /// 指针位宽：32 或 64（未知 / 压缩时为 0）。
    pub pointer_bits: u8,
    pub big_endian: bool,
    /// 压缩标识（"zstd" / "gzip" / 空 = 未压缩或未知）。
    pub compressed: &'static str,
    /// 是否读到了合法的 `BLENDER` 明文文件头。
    pub header_ok: bool,
}

impl BlendInfo {
    /// 一行给界面 / 提示用的描述。
    pub fn summary(&self) -> String {
        if self.header_ok {
            format!(
                "Blender {} · {} 位 · {}",
                self.version,
                self.pointer_bits,
                if self.big_endian { "大端" } else { "小端" }
            )
        } else if !self.compressed.is_empty() {
            format!(
                "Blender 工程 · {} 压缩（看不到版本头；在 Blender 里导出 GLB 后可拖进场景）",
                self.compressed
            )
        } else {
            "Blender 工程（文件头未识别；可在 Blender 里导出 GLB 后拖进场景）".to_string()
        }
    }
}

/// 读取 `.blend` 文件头：`BLENDER` + 指针宽（`_`=32 / `-`=64）+ 端序（`v` 小端 / `V` 大端）+ 3 位版本号；
/// 也识别 zstd / gzip 压缩魔数（Blender 3.x+ 默认 zstd，压缩后看不到版本头）。
pub fn parse_blend_header(path: &Path) -> Option<BlendInfo> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).ok()?;
    let mut buf = [0u8; 12];
    let n = f.read(&mut buf).ok()?;
    if n < 4 {
        return None;
    }
    if buf[..4] == [0x28, 0xB5, 0x2F, 0xFD] {
        return Some(BlendInfo {
            version: String::new(),
            pointer_bits: 0,
            big_endian: false,
            compressed: "zstd",
            header_ok: false,
        });
    }
    if buf[..2] == [0x1F, 0x8B] {
        return Some(BlendInfo {
            version: String::new(),
            pointer_bits: 0,
            big_endian: false,
            compressed: "gzip",
            header_ok: false,
        });
    }
    if n >= 12 && &buf[..7] == b"BLENDER" {
        let pointer_bits = match buf[7] {
            b'-' => 64,
            b'_' => 32,
            _ => 0,
        };
        let big_endian = buf[8] == b'V';
        let ver = &buf[9..12];
        let version = if ver.iter().all(|b| b.is_ascii_digit()) {
            let num: u32 = ver.iter().fold(0u32, |a, b| a * 10 + (b - b'0') as u32);
            format!("{}.{:02}", num / 100, num % 100)
        } else {
            String::new()
        };
        return Some(BlendInfo {
            version,
            pointer_bits,
            big_endian,
            compressed: "",
            header_ok: true,
        });
    }
    None
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssetEntry {
    /// 相对素材库根目录的路径（单文件库时就是文件名）。
    pub rel: String,
    pub kind: AssetKind,
    pub bytes: u64,
    /// `.blend` 文件的前 12 字节头信息（其他类型为 None；读不到头也保留一个 header_ok=false 的说明）。
    pub blend: Option<BlendInfo>,
}

#[derive(Clone, Debug, Default)]
pub struct AssetLibrary {
    pub name: String,
    /// 绝对路径（已去掉 Windows `\\?\` 前缀）。
    pub path: String,
    pub is_dir: bool,
    pub total_files: usize,
    pub total_bytes: u64,
    /// 按 [`AssetKind::idx`] 计数。
    pub counts: [usize; 7],
    pub entries: Vec<AssetEntry>,
    pub truncated: bool,
    /// 启动时路径已不存在 / 读不了的原因（空 = 正常）。
    pub error: String,
}

impl AssetLibrary {
    pub fn count(&self, k: AssetKind) -> usize {
        self.counts[k.idx()]
    }
    /// 一行摘要：「贴图 12 · 模型 3 · 特效 1」。
    pub fn summary(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        for k in AssetKind::ALL {
            let n = self.count(k);
            if n > 0 {
                parts.push(format!("{} {}", k.label(), n));
            }
        }
        if parts.is_empty() {
            "空".to_string()
        } else {
            parts.join(" · ")
        }
    }
}

/// 去掉 Windows `\\?\` 前缀；其它平台原样返回。
pub fn clean_path(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    s.strip_prefix("//?/").unwrap_or(&s).to_string()
}

/// 登记表里的一行（路径 + 显示名）。
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct LibRef {
    pub name: String,
    pub path: String,
}

impl Default for LibRef {
    fn default() -> Self {
        Self {
            name: String::new(),
            path: String::new(),
        }
    }
}

/// 外部素材库登记表（数据目录 `libraries.toml`）。
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct LibRegistry {
    pub libraries: Vec<LibRef>,
}

fn norm_key(p: &str) -> String {
    let s = p.replace('\\', "/").trim_end_matches('/').to_string();
    if cfg!(windows) {
        s.to_ascii_lowercase()
    } else {
        s
    }
}

impl LibRegistry {
    pub fn add(&mut self, name: String, path: String) -> bool {
        let key = norm_key(&path);
        if key.is_empty() || self.libraries.iter().any(|l| norm_key(&l.path) == key) {
            return false;
        }
        self.libraries.push(LibRef { name, path });
        true
    }
    pub fn remove(&mut self, path: &str) -> bool {
        let key = norm_key(path);
        let before = self.libraries.len();
        self.libraries.retain(|l| norm_key(&l.path) != key);
        self.libraries.len() != before
    }
    pub fn to_toml(&self) -> Result<String, String> {
        toml::to_string_pretty(self).map_err(|e| e.to_string())
    }
    pub fn from_toml(text: &str) -> Result<Self, String> {
        toml::from_str(text).map_err(|e| e.to_string())
    }
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|t| Self::from_toml(&t).ok())
            .unwrap_or_default()
    }
    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let text = self.to_toml()?;
        std::fs::write(path, text).map_err(|e| e.to_string())
    }
}

fn is_skipped_dir(name: &str) -> bool {
    matches!(name, ".git" | "node_modules" | "target" | "__pycache__")
        || name.starts_with('.')
}

fn push_file(
    lib: &mut AssetLibrary,
    root: &Path,
    abs: &Path,
    bytes: u64,
) {
    let rel = abs
        .strip_prefix(root)
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| {
            abs.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        });
    let ext = abs
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let kind = classify_ext(&ext);
    lib.total_files += 1;
    lib.total_bytes += bytes;
    lib.counts[kind.idx()] += 1;
    if lib.entries.len() < MAX_ENTRIES {
        let blend = if kind == AssetKind::Blender {
            Some(parse_blend_header(abs).unwrap_or(BlendInfo {
                version: String::new(),
                pointer_bits: 0,
                big_endian: false,
                compressed: "",
                header_ok: false,
            }))
        } else {
            None
        };
        lib.entries.push(AssetEntry {
            rel,
            kind,
            bytes,
            blend,
        });
    } else {
        lib.truncated = true;
    }
}

/// 扫描一个文件夹或单个文件，生成素材库视图。
pub fn scan_path(path: &Path) -> Result<AssetLibrary, String> {
    let canon: PathBuf = std::fs::canonicalize(path)
        .map_err(|e| format!("路径不存在或无权读取：{}（{}）", path.display(), e))?;
    let meta = std::fs::metadata(&canon).map_err(|e| e.to_string())?;
    let disp = clean_path(&canon);
    let name = canon
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "素材库".to_string());
    let mut lib = AssetLibrary {
        name,
        path: disp,
        is_dir: meta.is_dir(),
        ..Default::default()
    };
    if meta.is_file() {
        push_file(&mut lib, &parent_of(&canon), &canon, meta.len());
        return Ok(lib);
    }

    // 广度优先遍历（栈），跳过隐藏 / 依赖目录；root 自身用于计算 rel
    let mut stack: Vec<PathBuf> = vec![canon.clone()];
    let mut visited = 0usize;
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for ent in rd.flatten() {
            if visited >= MAX_VISIT {
                lib.truncated = true;
                stack.clear();
                break;
            }
            let p = ent.path();
            let Ok(md) = ent.metadata() else { continue };
            if md.is_dir() {
                let dn = ent.file_name().to_string_lossy().into_owned();
                if is_skipped_dir(&dn) {
                    continue;
                }
                stack.push(p);
            } else if md.is_file() {
                visited += 1;
                push_file(&mut lib, &canon, &p, md.len());
            }
        }
    }
    // 明细排序：按分类，再按相对路径
    lib.entries.sort_by(|a, b| {
        (a.kind.idx(), &a.rel)
            .cmp(&(b.kind.idx(), &b.rel))
    });
    Ok(lib)
}

fn parent_of(p: &Path) -> PathBuf {
    p.parent().map(|x| x.to_path_buf()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn s81_classify_ext_covers_three_engines_and_blender() {
        assert_eq!(classify_ext("PNG"), AssetKind::Texture);
        assert_eq!(classify_ext("glb"), AssetKind::Model);
        assert_eq!(classify_ext("blend"), AssetKind::Blender);
        assert_eq!(classify_ext("tscn"), AssetKind::Effect);
        assert_eq!(classify_ext("dfs"), AssetKind::Effect);
        assert_eq!(classify_ext("wav"), AssetKind::Audio);
        assert_eq!(classify_ext("glsl"), AssetKind::Shader);
        assert_eq!(classify_ext("txt"), AssetKind::Other);
    }

    #[test]
    fn s81_registry_dedupes_and_roundtrips_toml() {
        let mut reg = LibRegistry::default();
        assert!(reg.add("贴图包".into(), "D:/Assets/Pack".into()));
        assert!(!reg.add("重复".into(), "d:/assets/pack/".into()));
        assert!(reg.add("模型".into(), "D:\\Assets\\Mix".into()));
        assert_eq!(reg.libraries.len(), 2);
        let text = reg.to_toml().unwrap();
        let mut back = LibRegistry::from_toml(&text).unwrap();
        assert_eq!(back, reg);
        assert!(back.remove("D:/Assets/Pack"));
        assert_eq!(back.libraries.len(), 1);
        // 空串 / 空文件 → 空表不报错
        assert_eq!(LibRegistry::from_toml("").unwrap(), LibRegistry::default());
    }

    #[test]
    fn s81_scan_folder_counts_kinds_and_skips_hidden() {
        let base = std::env::temp_dir().join(format!(
            "trit_assetlib_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("textures")).unwrap();
        std::fs::create_dir_all(base.join("models")).unwrap();
        std::fs::create_dir_all(base.join(".git")).unwrap();
        std::fs::create_dir_all(base.join("node_modules")).unwrap();
        std::fs::write(base.join("textures/fire.png"), [1u8; 8]).unwrap();
        std::fs::write(base.join("textures/smoke.jpg"), [1u8; 4]).unwrap();
        std::fs::write(base.join("models/hero.glb"), [1u8; 16]).unwrap();
        std::fs::write(base.join("hero.blend"), [1u8; 32]).unwrap();
        std::fs::write(base.join("fx.tscn"), [1u8; 2]).unwrap();
        std::fs::write(base.join(".git/config"), b"skip").unwrap();
        std::fs::write(base.join("node_modules/a.js"), b"skip").unwrap();

        let lib = scan_path(&base).unwrap();
        assert!(lib.is_dir);
        assert_eq!(lib.count(AssetKind::Texture), 2);
        assert_eq!(lib.count(AssetKind::Model), 1);
        assert_eq!(lib.count(AssetKind::Blender), 1);
        assert_eq!(lib.count(AssetKind::Effect), 1);
        assert_eq!(lib.total_files, 5, "隐藏 / 依赖目录要跳过");
        assert_eq!(lib.total_bytes, 8 + 4 + 16 + 32 + 2);
        assert!(lib.summary().contains("贴图 2"));
        assert!(lib.summary().contains("Blender 1"));
        assert_eq!(lib.entries[0].kind, AssetKind::Texture);
        assert!(lib.path.contains("trit_assetlib_"));

        // 单文件也能登记
        let one = scan_path(&base.join("hero.blend")).unwrap();
        assert!(!one.is_dir);
        assert_eq!(one.name, "hero.blend");
        assert_eq!(one.count(AssetKind::Blender), 1);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn s82_blend_header_is_parsed_for_plain_and_compressed_files() {
        let base = std::env::temp_dir().join(format!(
            "trit_blendhdr_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        // 明文头：BLENDER - v 405（64 位 / 小端 / 4.05）
        let mut plain = b"BLENDER-v405".to_vec();
        plain.extend_from_slice(&[0u8; 32]);
        std::fs::write(base.join("scene.blend"), &plain).unwrap();
        // 32 位大端 2.79：BLENDER _ V 279
        std::fs::write(base.join("legacy.blend"), b"BLENDER_V279xxxx").unwrap();
        // zstd 魔数（Blender 3.x+ 默认压缩）
        std::fs::write(base.join("packed.blend"), [0x28, 0xB5, 0x2F, 0xFD, 0, 0]).unwrap();
        // gzip 魔数
        std::fs::write(base.join("oldgz.blend"), [0x1F, 0x8B, 8, 0, 0, 0]).unwrap();
        // 垃圾文件：头未识别但仍给出说明
        std::fs::write(base.join("junk.blend"), b"not a blend file").unwrap();

        let lib = scan_path(&base).unwrap();
        assert_eq!(lib.count(AssetKind::Blender), 5);
        let find = |rel: &str| {
            lib.entries
                .iter()
                .find(|e| e.rel == rel)
                .and_then(|e| e.blend.clone())
                .unwrap()
        };
        let p = find("scene.blend");
        assert!(p.header_ok);
        assert_eq!(p.version, "4.05");
        assert_eq!(p.pointer_bits, 64);
        assert!(!p.big_endian);
        assert!(p.summary().contains("Blender 4.05"));
        assert!(p.summary().contains("64 位"));
        let l = find("legacy.blend");
        assert!(l.header_ok);
        assert_eq!(l.version, "2.79");
        assert_eq!(l.pointer_bits, 32);
        assert!(l.big_endian);
        assert!(l.summary().contains("大端"));
        let z = find("packed.blend");
        assert!(!z.header_ok);
        assert_eq!(z.compressed, "zstd");
        assert!(z.summary().contains("zstd"));
        let g = find("oldgz.blend");
        assert_eq!(g.compressed, "gzip");
        assert!(g.summary().contains("gzip"));
        let j = find("junk.blend");
        assert!(!j.header_ok);
        assert!(j.summary().contains("未识别") || j.summary().contains("未识别"));
        // 非 .blend 条目不带头信息
        std::fs::write(base.join("a.png"), [0u8; 4]).unwrap();
        let lib2 = scan_path(&base).unwrap();
        assert!(lib2.entries.iter().find(|e| e.rel == "a.png").unwrap().blend.is_none());
        let _ = std::fs::remove_dir_all(&base);
    }
}