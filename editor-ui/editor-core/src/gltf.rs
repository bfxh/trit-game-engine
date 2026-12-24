//! 第十一轮：极简 glTF 2.0 / GLB **骨架** 导入（不引第三方 JSON 库，自己手写一个够用的小解析器）。
//!
//! 只读「节点层级 + 平移 / 旋转（四元数）」：每个节点 → 一根骨，子节点挂在父骨末端（`Anchor::Tip`），
//! 本地平移直接变成骨头长度 / `offset`，本地旋转（四元数 → `Ry·Rx·Rz` 欧拉角）变成该骨的 3 个摆角通道默认值。
//! 根节点用 `Mode::Root`（6 个通道：xyz 平移 + 俯仰 / 偏航 / 翻滚），其余节点用 `Mode::Plain`（rx / ry / rz 3 个通道）。
//!
//! 不读：网格 / 蒙皮 / 权重 / 动画轨 / 缩放非 1 的节点（忽略缩放，只保留旋转与位置）。
//! 自动等比缩放：整棵骨架静止高度不在 40～600cm 之间（比如 glTF 常用米：1.8）时，按 170cm 等比放大 / 缩小。
//! 上限 64 根骨（原型舞台够用；超出的节点忽略并在骨骼名里不出现）。

use std::path::Path;

use crate::anim::{intern, ChannelDef, Kind};
use crate::rig3d::{v3, DOWN, UP};
use crate::skeleton::{Anchor, BoneDef, FxDef, Mode, RigId, Shape, Skeleton, Tint};

/// 导入结果里给 Toast 用的小结
#[derive(Clone)]
pub struct GltfImport {
    pub skeleton: Skeleton,
    /// 原始静止高度（cm，缩放前）
    pub raw_height: f32,
    /// 是否触发了自动等比缩放（缩放到 170cm）
    pub scaled: bool,
    /// glTF 里一共有多少节点（> `bones.len()` 说明被 64 根上限截掉了）
    pub total_nodes: usize,
}

impl std::fmt::Debug for GltfImport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GltfImport")
            .field("name", &self.skeleton.name)
            .field("bones", &self.skeleton.bones.len())
            .field("raw_height", &self.raw_height)
            .field("scaled", &self.scaled)
            .field("total_nodes", &self.total_nodes)
            .finish()
    }
}

/// 从磁盘读一个 .gltf / .glb 文件并转成骨架。
pub fn import_file(path: &Path) -> Result<GltfImport, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("读不到文件：{}（{}）", path.display(), e))?;
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "imported".into());
    import_bytes(&bytes, &stem)
}

/// 从内存字节（.gltf 文本 或 .glb 二进制）导入。
pub fn import_bytes(bytes: &[u8], name: &str) -> Result<GltfImport, String> {
    let json_bytes: &[u8] = if bytes.len() >= 12 && &bytes[0..4] == b"glTF" {
        glb_json_chunk(bytes)?
    } else {
        bytes
    };
    let text = std::str::from_utf8(json_bytes).map_err(|_| "不是合法的 UTF-8 glTF / GLB 文件".to_string())?;
    let root = parse_json(text).map_err(|e| format!("JSON 解析失败：{}", e))?;
    build_skeleton(&root, name)
}

/// GLB：12 字节头（magic / version / length）+ 若干 chunk（u32 len / u32 type / payload）。取第一个 `JSON` chunk。
fn glb_json_chunk(bytes: &[u8]) -> Result<&[u8], String> {
    let rd = |o: usize| -> Result<u32, String> {
        bytes
            .get(o..o + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .ok_or_else(|| "GLB 文件被截断".to_string())
    };
    let ver = rd(4)?;
    if ver != 2 {
        return Err(format!("只支持 glTF 2.0 的 GLB（这个文件 version = {}）", ver));
    }
    let mut off = 12usize;
    while off + 8 <= bytes.len() {
        let len = rd(off)? as usize;
        let ty = rd(off + 4)?;
        let body = off + 8;
        let end = body.saturating_add(len).min(bytes.len());
        if ty == 0x4E4F_534A {
            return Ok(&bytes[body..end]);
        }
        off = body.saturating_add(len);
        if len == 0 {
            break;
        }
    }
    Err("GLB 里没有 JSON chunk".into())
}

// ───────────────────────────── 极简 JSON ─────────────────────────────

#[derive(Debug, Clone)]
enum J {
    Null,
    Bool,
    Num(f64),
    Str(String),
    Arr(Vec<J>),
    Obj(Vec<(String, J)>),
}

impl J {
    fn get(&self, k: &str) -> Option<&J> {
        match self {
            J::Obj(p) => p.iter().find(|(kk, _)| kk == k).map(|(_, v)| v),
            _ => None,
        }
    }
    fn arr(&self) -> Option<&[J]> {
        match self {
            J::Arr(a) => Some(a),
            _ => None,
        }
    }
    fn num(&self) -> Option<f64> {
        match self {
            J::Num(n) => Some(*n),
            _ => None,
        }
    }
    fn usize(&self) -> Option<usize> {
        self.num().filter(|n| *n >= 0.0).map(|n| n as usize)
    }
    fn str(&self) -> Option<&str> {
        match self {
            J::Str(s) => Some(s),
            _ => None,
        }
    }
}

struct JP<'a> {
    b: &'a [u8],
    i: usize,
    depth: u32,
}

fn parse_json(text: &str) -> Result<J, String> {
    let mut p = JP {
        b: text.as_bytes(),
        i: 0,
        depth: 0,
    };
    p.ws();
    let v = p.value()?;
    p.ws();
    if p.i != p.b.len() {
        return Err(format!("第 {} 字节后面还有多余内容", p.i));
    }
    Ok(v)
}

impl<'a> JP<'a> {
    fn ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\n' | b'\r') {
            self.i += 1;
        }
    }
    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }
    fn value(&mut self) -> Result<J, String> {
        self.depth += 1;
        if self.depth > 96 {
            return Err("嵌套太深（>96 层）".into());
        }
        self.ws();
        let c = self.peek().ok_or_else(|| "JSON 提前结束".to_string())?;
        let out = match c {
            b'{' => {
                self.i += 1;
                let mut items: Vec<(String, J)> = Vec::new();
                self.ws();
                if self.peek() == Some(b'}') {
                    self.i += 1;
                } else {
                    loop {
                        self.ws();
                        if self.peek() != Some(b'"') {
                            return Err(format!("第 {} 字节：对象的键必须是字符串", self.i));
                        }
                        let k = self.string()?;
                        self.ws();
                        if self.peek() != Some(b':') {
                            return Err(format!("第 {} 字节：键后面缺冒号", self.i));
                        }
                        self.i += 1;
                        let v = self.value()?;
                        items.push((k, v));
                        self.ws();
                        match self.peek() {
                            Some(b',') => self.i += 1,
                            Some(b'}') => {
                                self.i += 1;
                                break;
                            }
                            _ => return Err(format!("第 {} 字节：对象里缺 , 或 }}", self.i)),
                        }
                    }
                }
                J::Obj(items)
            }
            b'[' => {
                self.i += 1;
                let mut items: Vec<J> = Vec::new();
                self.ws();
                if self.peek() == Some(b']') {
                    self.i += 1;
                } else {
                    loop {
                        let v = self.value()?;
                        items.push(v);
                        self.ws();
                        match self.peek() {
                            Some(b',') => self.i += 1,
                            Some(b']') => {
                                self.i += 1;
                                break;
                            }
                            _ => return Err(format!("第 {} 字节：数组里缺 , 或 ]", self.i)),
                        }
                    }
                }
                J::Arr(items)
            }
            b'"' => J::Str(self.string()?),
            b't' => {
                self.lit("true")?;
                J::Bool
            }
            b'f' => {
                self.lit("false")?;
                J::Bool
            }
            b'n' => {
                self.lit("null")?;
                J::Null
            }
            b'-' | b'0'..=b'9' => self.number()?,
            other => return Err(format!("第 {} 字节：不认识的字符 {:?}", self.i, other as char)),
        };
        self.depth -= 1;
        Ok(out)
    }
    fn lit(&mut self, w: &str) -> Result<(), String> {
        if self.b[self.i..].starts_with(w.as_bytes()) {
            self.i += w.len();
            Ok(())
        } else {
            Err(format!("第 {} 字节：应该以 {} 开头", self.i, w))
        }
    }
    fn number(&mut self) -> Result<J, String> {
        let st = self.i;
        if self.peek() == Some(b'-') {
            self.i += 1;
        }
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.i += 1;
        }
        if self.peek() == Some(b'.') {
            self.i += 1;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.i += 1;
            }
        }
        if matches!(self.peek(), Some(b'e') | Some(b'E')) {
            self.i += 1;
            if matches!(self.peek(), Some(b'+') | Some(b'-')) {
                self.i += 1;
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.i += 1;
            }
        }
        let s = std::str::from_utf8(&self.b[st..self.i]).map_err(|_| "数字不是 UTF-8".to_string())?;
        s.parse::<f64>()
            .map(J::Num)
            .map_err(|_| format!("第 {} 字节：数字「{}」不合法", st, s))
    }
    fn string(&mut self) -> Result<String, String> {
        // 调用时 self.b[self.i] == '"'
        self.i += 1;
        let mut out = String::new();
        loop {
            let c = self.peek().ok_or_else(|| "字符串没闭合".to_string())?;
            self.i += 1;
            match c {
                b'"' => break,
                b'\\' => {
                    let e = self.peek().ok_or_else(|| "转义符后面没东西".to_string())?;
                    self.i += 1;
                    match e {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let hi = self.hex4()?;
                            let ch = if (0xD800..0xDC00).contains(&hi) {
                                // 代理对：后面应跟 \uXXXX 低位
                                if self.peek() == Some(b'\\') && self.b.get(self.i + 1) == Some(&b'u') {
                                    self.i += 2;
                                    let lo = self.hex4()?;
                                    let cp = 0x10000 + ((hi - 0xD800) << 10) + (lo.wrapping_sub(0xDC00) & 0x3FF);
                                    char::from_u32(cp).unwrap_or('\u{FFFD}')
                                } else {
                                    '\u{FFFD}'
                                }
                            } else {
                                char::from_u32(hi).unwrap_or('\u{FFFD}')
                            };
                            out.push(ch);
                        }
                        _ => return Err(format!("第 {} 字节：不认识的转义 \\{}", self.i, e as char)),
                    }
                }
                c if c < 0x20 => return Err("字符串里有未转义的控制字符".into()),
                _ => {
                    // 还原 UTF-8：回退 1 字节，按 utf8 字符边界往后读
                    self.i -= 1;
                    let rest = std::str::from_utf8(&self.b[self.i..])
                        .map_err(|_| "字符串不是合法 UTF-8".to_string())?;
                    let ch = rest.chars().next().ok_or_else(|| "字符串没闭合".to_string())?;
                    out.push(ch);
                    self.i += ch.len_utf8();
                }
            }
        }
        Ok(out)
    }
    fn hex4(&mut self) -> Result<u32, String> {
        let s = self
            .b
            .get(self.i..self.i + 4)
            .ok_or_else(|| "\\u 后面缺 4 位十六进制".to_string())?;
        let s = std::str::from_utf8(s).map_err(|_| "\\u 转义不是 ASCII".to_string())?;
        let v = u32::from_str_radix(s, 16).map_err(|_| format!("\\u{} 不合法", s))?;
        self.i += 4;
        Ok(v)
    }
}

/// 三维向量小工具（从 JSON 数组读 [x,y,z]，缺省给默认）
fn vec3_of(j: Option<&J>, d: [f32; 3]) -> [f32; 3] {
    let Some(a) = j.and_then(|v| v.arr()) else {
        return d;
    };
    let mut o = d;
    for k in 0..3 {
        if let Some(n) = a.get(k).and_then(|v| v.num()) {
            o[k] = n as f32;
        }
    }
    o
}

/// 四元数 (x,y,z,w) → `Ry(yaw)·Rx(pitch)·Rz(roll)` 欧拉角（度）。
/// glTF 节点旋转是局部四元数；我们的 `Mode::Root / Mode::Plain` 用的旋转顺序正是 `ry * rx * rz`。
fn quat_to_euler_deg(q: [f32; 4]) -> (f32, f32, f32) {
    let (x, y, z, w) = (q[0], q[1], q[2], q[3]);
    let n = (x * x + y * y + z * z + w * w).sqrt();
    if n < 1e-8 {
        return (0.0, 0.0, 0.0);
    }
    let (x, y, z, w) = (x / n, y / n, z / n, w / n);
    // 旋转矩阵 R = Ry(yaw)·Rx(pitch)·Rz(roll)
    let m21 = 2.0 * (y * z + w * x);
    let m20 = 2.0 * (x * z - w * y);
    let m22 = 1.0 - 2.0 * (x * x + y * y);
    let m12 = 2.0 * (y * z - w * x);
    let m02 = 2.0 * (x * z + w * y);
    let m10 = 2.0 * (x * y + w * z);
    let m11 = 1.0 - 2.0 * (x * x + z * z);
    let pitch = (-m12).clamp(-1.0, 1.0).asin();
    let (yaw, roll) = if m12 > 0.9999 {
        // 万向锁（pitch = −90°）：yaw 置 0，roll 用 m20 / m21 反解
        (0.0, (-m20).atan2(-m21))
    } else if m12 < -0.9999 {
        // 万向锁（pitch = +90°）
        (0.0, m20.atan2(m21))
    } else {
        (m02.atan2(m22), m10.atan2(m11))
    };
    (pitch.to_degrees(), yaw.to_degrees(), roll.to_degrees())
}

// ───────────────────────────── 节点 → Skeleton ─────────────────────────────

const MAX_BONES: usize = 64;

struct RawNode {
    name: String,
    t: [f32; 3],
    euler: (f32, f32, f32),
    children: Vec<usize>,
}

fn build_skeleton(root: &J, name: &str) -> Result<GltfImport, String> {
    let nodes_j = root
        .get("nodes")
        .and_then(|v| v.arr())
        .ok_or_else(|| "不是 glTF 骨架：文件里没有 nodes 数组".to_string())?;
    let total_nodes = nodes_j.len();
    if total_nodes == 0 {
        return Err("glTF 里 nodes 是空的，没有可导入的骨骼".into());
    }
    let mut raw: Vec<RawNode> = Vec::with_capacity(total_nodes);
    let mut has_parent = vec![false; total_nodes];
    for (i, n) in nodes_j.iter().enumerate() {
        let nm = n
            .get("name")
            .and_then(|v| v.str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("节点 {}", i));
        let t = vec3_of(n.get("translation"), [0.0, 0.0, 0.0]);
        let rotation = n
            .get("rotation")
            .and_then(|v| v.arr())
            .map(|a| {
                let mut o = [0.0f32, 0.0, 0.0, 1.0];
                for k in 0..4 {
                    if let Some(v) = a.get(k).and_then(|v| v.num()) {
                        o[k] = v as f32;
                    }
                }
                o
            })
            .unwrap_or([0.0, 0.0, 0.0, 1.0]);
        let children: Vec<usize> = n
            .get("children")
            .and_then(|v| v.arr())
            .map(|a| {
                a.iter()
                    .filter_map(|c| c.usize())
                    .filter(|&c| c < total_nodes)
                    .collect()
            })
            .unwrap_or_default();
        for &c in &children {
            has_parent[c] = true;
        }
        raw.push(RawNode {
            name: nm,
            t,
            euler: quat_to_euler_deg(rotation),
            children,
        });
    }
    // 根节点：优先 scenes[scene].nodes，其次 scenes[0].nodes，再其次「没人当孩子」的节点
    let mut roots: Vec<usize> = Vec::new();
    if let Some(scenes) = root.get("scenes").and_then(|v| v.arr()) {
        let si = root.get("scene").and_then(|v| v.usize()).unwrap_or(0);
        if let Some(sc) = scenes.get(si).or_else(|| scenes.first()) {
            if let Some(a) = sc.get("nodes").and_then(|v| v.arr()) {
                roots = a
                    .iter()
                    .filter_map(|c| c.usize())
                    .filter(|&c| c < total_nodes)
                    .collect();
            }
        }
    }
    if roots.is_empty() {
        roots = (0..total_nodes).filter(|&i| !has_parent[i]).collect();
    }
    if roots.is_empty() {
        roots.push(0);
    }
    roots.truncate(MAX_BONES);
    // 宽度优先展开成骨列表（父骨一定排在子骨前面 → eval 单趟顺序求值即可）
    let mut order: Vec<(usize, Option<usize>)> = Vec::new(); // (节点号, 父节点在 order 里的位置)
    let mut seen = vec![false; total_nodes];
    let mut queue: Vec<(usize, Option<usize>)> = roots.iter().map(|&r| (r, None)).collect();
    for &r in &roots {
        seen[r] = true;
    }
    let mut qi = 0;
    while qi < queue.len() && order.len() < MAX_BONES {
        let (ni, par) = queue[qi];
        qi += 1;
        let my = order.len();
        order.push((ni, par));
        for &c in &raw[ni].children {
            if !seen[c] && order.len() + (queue.len() - qi) < MAX_BONES {
                seen[c] = true;
                queue.push((c, Some(my)));
            }
        }
    }
    // 每个节点的「第一个孩子」的本地平移：父骨的方向 · 长度 = 这个向量（子骨接在父骨末端）
    let first_child_t: Vec<Option<[f32; 3]>> = order
        .iter()
        .map(|&(ni, _)| {
            raw[ni]
                .children
                .iter()
                .find(|&&c| seen[c])
                .map(|&c| raw[c].t)
        })
        .collect();

    // 原始高度（静止姿势下按 glTF 本地偏移累加近似：用 FK 更准，但先得建出骨架 → 建完再缩放）
    let mut sk = assemble(&raw, &order, &first_child_t, name);
    let (min_y, max_y) = rest_height(&sk);
    let raw_height = (max_y - min_y).max(0.0);
    let mut scaled = false;
    if raw_height > 1e-3 && !(40.0..=600.0).contains(&raw_height) {
        let f = 170.0 / raw_height;
        scale_skeleton(&mut sk, f);
        scaled = true;
    }
    // 镜头注视高度 = 缩放后静止姿势包围盒中点
    let (min_y2, max_y2) = rest_height(&sk);
    sk.view_y = if max_y2 > min_y2 + 1e-3 {
        (min_y2 + max_y2) * 0.5
    } else {
        80.0
    };
    Ok(GltfImport {
        skeleton: sk,
        raw_height,
        scaled,
        total_nodes,
    })
}

fn assemble(
    raw: &[RawNode],
    order: &[(usize, Option<usize>)],
    first_child_t: &[Option<[f32; 3]>],
    name: &str,
) -> Skeleton {
    let mut bones: Vec<BoneDef> = Vec::with_capacity(order.len());
    let mut defs: Vec<ChannelDef> = Vec::new();
    let mut tip_bone: Option<usize> = None;
    let mut default_channel: usize = 0;
    let mut first_non_root = true;
    for (bi, &(ni, par)) in order.iter().enumerate() {
        let nd = &raw[ni];
        let id = intern(format!("n{ni}"));
        let bname = intern(nd.name.clone());
        let depth = match par {
            None => 0,
            Some(p) => {
                let mut d = 1;
                let mut cur = p;
                while let Some(pp) = order[cur].1 {
                    d += 1;
                    cur = pp;
                }
                d
            }
        };
        let fc = first_child_t[bi];
        // 父骨末端指向本骨的方向（= 本骨的 dir·len）；没有下一段的叶子骨默认向下 12cm
        let (dir, len) = match fc {
            Some(t) if (t[0] * t[0] + t[1] * t[1] + t[2] * t[2]).sqrt() > 1e-3 => {
                let l = (t[0] * t[0] + t[1] * t[1] + t[2] * t[2]).sqrt();
                (v3(t[0] / l, t[1] / l, t[2] / l), l)
            }
            // 叶子节点：glTF 里没给方向，只当「末端关节」画一个球，不硬编一段假骨头
            _ => (DOWN, 0.0),
        };
        let tint = match depth {
            0 => Tint::Torso,
            1 => Tint::Accent,
            2 => Tint::Limb,
            _ => Tint::Joint,
        };
        let cap = (len * 0.16).clamp(3.2, 10.0);
        let ball = (cap * 0.5).clamp(2.4, 5.5);
        if par.is_none() {
            // 根：6 个通道（xyz 平移 + 俯仰 / 偏航 / 翻滚），默认值 = glTF 的 translation / rotation
            let base = defs.len();
            let specs: [(&'static str, &'static str, f32, f32, f32); 6] = [
                ("左右 X", "cm", nd.t[0], -300.0, 300.0),
                ("上下 Y", "cm", nd.t[1], -100.0, 400.0),
                ("前后 Z", "cm", nd.t[2], -300.0, 300.0),
                ("俯仰", "°", nd.euler.0, -180.0, 180.0),
                ("偏航", "°", nd.euler.1, -180.0, 180.0),
                ("翻滚", "°", nd.euler.2, -180.0, 180.0),
            ];
            for (suffix, unit, def, mn, mx) in specs {
                let cn = intern(format!("{} · {}", nd.name, suffix));
                let kind = if unit == "cm" { Kind::Pos } else { Kind::Rot };
                defs.push((cn, kind, def, unit, mn, mx));
            }
            let mode = Mode::Root {
                tx: Some(base),
                ty: Some(base + 1),
                tz: Some(base + 2),
                pitch: Some(base + 3),
                yaw: Some(base + 4),
                roll: Some(base + 5),
            };
            let mut b = BoneDef::new(id, bname, None, mode);
            // 根骨的 dir·len 指向第一个孩子（子骨锚在根骨末端）
            b.dir = if let Some(t) = fc {
                let l = (t[0] * t[0] + t[1] * t[1] + t[2] * t[2]).sqrt();
                if l > 1e-3 {
                    v3(t[0] / l, t[1] / l, t[2] / l)
                } else {
                    UP
                }
            } else {
                UP
            };
            b.len = if let Some(t) = fc {
                (t[0] * t[0] + t[1] * t[1] + t[2] * t[2]).sqrt()
            } else {
                0.0
            };
            if b.len < 1e-3 {
                b.len = 14.0;
                b.dir = UP;
            }
            b.offset = v3(0.0, 0.0, 0.0);
            b.capsule_w = ball * 0.6;
            b.ball = ball;
            b.ball_at_tip = false;
            b.ball_tint = Tint::Joint;
            b.tint = tint;
            b.anchor = Anchor::Tip;
            bones.push(b);
        } else {
            let p = par.unwrap();
            // 本骨 offset：父骨末端 = 父骨关节 + 父 rot·(父 dir·父 len)；父 dir·len 已经设成「第一个孩子的 t」
            let off = match first_child_t[p] {
                Some(ft) => v3(nd.t[0] - ft[0], nd.t[1] - ft[1], nd.t[2] - ft[2]),
                None => v3(nd.t[0], nd.t[1], nd.t[2]),
            };
            let base = defs.len();
            for (suffix, def) in [("绕 X", nd.euler.0), ("绕 Y", nd.euler.1), ("绕 Z", nd.euler.2)] {
                let cn = intern(format!("{} · {}", nd.name, suffix));
                defs.push((cn, Kind::Rot, def, "°", -180.0, 180.0));
            }
            if first_non_root && par == Some(0) {
                default_channel = base;
                first_non_root = false;
            }
            let mode = Mode::Plain {
                rx: Some((base, 1.0)),
                ry: Some((base + 1, 1.0)),
                rz: Some((base + 2, 1.0)),
                slide: None,
            };
            let mut b = BoneDef::new(id, bname, Some(p), mode);
            b.offset = off;
            b.len = len;
            b.dir = dir;
            b.capsule_w = cap;
            b.ball = ball;
            b.ball_at_tip = false;
            b.ball_tint = Tint::Joint;
            b.tint = tint;
            b.anchor = Anchor::Tip;
            b.shape = Shape::None;
            bones.push(b);
        }
        if fc.is_none() {
            tip_bone = Some(bi);
        }
    }
    let nch = defs.len();
    let last_bone = bones.len().saturating_sub(1);
    Skeleton {
        rig: RigId::Custom,
        name: intern(format!("glTF · {}", name)),
        bones,
        defs,
        squash_ch: None,
        hit_ch: None,
        fx_ch: None,
        tip_bone: tip_bone.or(Some(last_bone)),
        fx_ribbon: false,
        view_y: 80.0,
        default_channel: default_channel.min(nch.saturating_sub(1)),
        fx: Vec::<FxDef>::new(),
    }
}

/// 静止姿势（全部通道取默认值）下骨架的 y 范围（只看关节和末端）。
fn rest_height(sk: &Skeleton) -> (f32, f32) {
    let pose: Vec<f32> = sk.defs.iter().map(|d| d.2).collect();
    let sp = crate::skeleton::eval(sk, &pose);
    let mut lo = f32::INFINITY;
    let mut hi = f32::NEG_INFINITY;
    for b in &sp.bones {
        for y in [b.joint.y, b.tip.y] {
            lo = lo.min(y);
            hi = hi.max(y);
        }
    }
    if lo.is_finite() && hi.is_finite() {
        (lo, hi)
    } else {
        (0.0, 1.0)
    }
}

/// 把整棵骨架等比缩放 `f` 倍（根骨的 xyz 平移通道默认值 / 所有 offset / len / 粗细 / 球）。
fn scale_skeleton(sk: &mut Skeleton, f: f32) {
    for b in &mut sk.bones {
        b.offset = b.offset.mul(f);
        b.len *= f;
        b.capsule_w *= f;
        b.ball *= f;
    }
    let nch = sk.defs.len();
    let mut scaled_default = vec![false; nch];
    for b in &sk.bones {
        if let Mode::Root { tx, ty, tz, .. } = b.mode {
            for c in [tx, ty, tz].into_iter().flatten() {
                if c < nch {
                    scaled_default[c] = true;
                }
            }
        }
    }
    for (i, d) in sk.defs.iter_mut().enumerate() {
        if scaled_default[i] {
            d.2 *= f;
        }
    }
}



// ───────────────────────── 第十二轮：导出 ─────────────────────────
//
// 把当前 `Skeleton` 按**静止姿势**（所有通道取默认值）反解成一份 glTF 2.0 节点树：
//   - 每根骨一个节点：`translation` = 它的关节在父骨局部系里的位置，`rotation` = 它的局部朝向（四元数）；
//   - 有长度却没有孩子的叶子骨（剑 / 天线 / 炮管…）补一个 `「名字 · 末端」` 子节点，把 tip 的位置也写进文件
//     （glTF 没有「骨头尾巴」的概念，Blender 里骨头尾就是子节点 / 自己设的长度）；
//   - 每个节点的 `children` 里把「平移最接近父骨 dir·len 的那个孩子」排第一 —— 我们的导入器把
//     `dir·len` 读成第一个孩子的平移，这样导回来的骨段朝向和长度能尽量和原来一致；
//   - 只写节点（名称 / 平移 / 旋转 / 父子），不写网格、蒙皮、动画轨 —— 给 Blender / 别的工具当骨架参考用。

/// 导出结果：JSON 文本 + 统计。
pub struct GltfExport {
    /// 完整 `.gltf`（JSON）文本，可直接写盘
    pub json: String,
    /// 节点总数 = 骨数 + 末端节点数
    pub nodes: usize,
    /// 额外补的末端节点数（有长度的叶子骨，一个补一个「… · 末端」子节点）
    pub end_nodes: usize,
}

/// 矩阵 → 四元数 `[x, y, z, w]`（列 = 局部轴，右手系，已归一化）。
fn mat_to_quat(m: crate::rig3d::M3) -> [f32; 4] {
    let (a00, a10, a20) = (m[0].x, m[0].y, m[0].z);
    let (a01, a11, a21) = (m[1].x, m[1].y, m[1].z);
    let (a02, a12, a22) = (m[2].x, m[2].y, m[2].z);
    let tr = a00 + a11 + a22;
    let (x, y, z, w) = if tr > 0.0 {
        let s = ((tr + 1.0).max(0.0)).sqrt() * 2.0;
        ((a21 - a12) / s, (a02 - a20) / s, (a10 - a01) / s, 0.25 * s)
    } else if a00 > a11 && a00 > a22 {
        let s = ((1.0 + a00 - a11 - a22).max(0.0)).sqrt() * 2.0;
        (0.25 * s, (a01 + a10) / s, (a02 + a20) / s, (a21 - a12) / s)
    } else if a11 > a22 {
        let s = ((1.0 + a11 - a00 - a22).max(0.0)).sqrt() * 2.0;
        ((a01 + a10) / s, 0.25 * s, (a12 + a21) / s, (a02 - a20) / s)
    } else {
        let s = ((1.0 + a22 - a00 - a11).max(0.0)).sqrt() * 2.0;
        ((a02 + a20) / s, (a12 + a21) / s, 0.25 * s, (a10 - a01) / s)
    };
    let n = (x * x + y * y + z * z + w * w).sqrt();
    if n > 1e-9 {
        [x / n, y / n, z / n, w / n]
    } else {
        [0.0, 0.0, 0.0, 1.0]
    }
}

/// `R^T · v`（R 的列 = 局部轴）：把世界向量换到 R 的局部系。
fn mtv(m: crate::rig3d::M3, v: crate::rig3d::V3) -> crate::rig3d::V3 {
    crate::rig3d::v3(m[0].dot(v), m[1].dot(v), m[2].dot(v))
}

/// JSON 字符串转义（保留非 ASCII 原文，Blender / 别的工具都能读 UTF-8）。
fn jstr(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for ch in s.chars() {
        match ch {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// 数字写法：保留 4 位小数再掐掉多余的 0（`0` / `12.5` / `-3.25`），不写 `-0` / `NaN`。
fn jnum(v: f32) -> String {
    if !v.is_finite() {
        return "0".into();
    }
    let r = ((v as f64) * 10000.0).round() / 10000.0;
    if r == 0.0 {
        "0".into()
    } else {
        format!("{}", r)
    }
}

fn jnums(v: [f32; 3]) -> String {
    format!("[{}, {}, {}]", jnum(v[0]), jnum(v[1]), jnum(v[2]))
}

/// 把骨架导出成一份 `.gltf`（JSON 文本，不依赖任何外部库 / buffers）。
pub fn export_bytes(skel: &Skeleton) -> GltfExport {
    use crate::rig3d::{mv, v3, M3, V3};
    use crate::skeleton::{eval, Mode};
    let n = skel.bones.len();
    let pose0: Vec<f32> = skel.defs.iter().map(|d| d.2).collect();
    let rest = eval(skel, &pose0);
    let joint_w: Vec<V3> = rest.bones.iter().map(|b| b.joint).collect();
    let rot_w: Vec<M3> = rest.bones.iter().map(|b| b.rot).collect();

    // 局部平移 / 局部旋转
    let mut trans: Vec<V3> = vec![v3(0.0, 0.0, 0.0); n];
    let mut quat: Vec<[f32; 4]> = vec![[0.0, 0.0, 0.0, 1.0]; n];
    for i in 0..n {
        match skel.bones[i].parent {
            None => {
                trans[i] = joint_w[i];
                quat[i] = mat_to_quat(rot_w[i]);
            }
            Some(p) => {
                trans[i] = mtv(rot_w[p], joint_w[i].sub(joint_w[p]));
                let local: M3 = [
                    mtv(rot_w[p], rot_w[i][0]),
                    mtv(rot_w[p], rot_w[i][1]),
                    mtv(rot_w[p], rot_w[i][2]),
                ];
                quat[i] = mat_to_quat(local);
            }
        }
    }

    // 每个骨的孩子（先收集）
    let mut kids: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut roots: Vec<usize> = Vec::new();
    for i in 0..n {
        match skel.bones[i].parent {
            Some(p) if p < n => kids[p].push(i),
            _ => roots.push(i),
        }
    }
    // 叶子骨补末端节点：dir 取该模式实际用的方向（Pivot 用 mode.dir，其余用 b.dir）
    let mut end_of: Vec<Option<usize>> = vec![None; n];
    let mut end_trans: Vec<V3> = Vec::new();
    let mut end_names: Vec<String> = Vec::new();
    for i in 0..n {
        if !kids[i].is_empty() {
            continue;
        }
        let b = &skel.bones[i];
        let dir = match b.mode {
            Mode::Pivot { dir } => dir,
            _ => b.dir,
        };
        if b.len > 0.3 && dir.len() > 0.5 {
            let node = n + end_trans.len();
            end_of[i] = Some(node);
            end_trans.push(V3 { x: dir.x * b.len, y: dir.y * b.len, z: dir.z * b.len });
            end_names.push(format!("{} · 末端", b.name));
        }
    }
    // 孩子排序：把「平移最接近父骨 dir·len」的那个排第一（导入器拿第一个孩子定 dir / len）
    for i in 0..n {
        if kids[i].len() > 1 {
            let b = &skel.bones[i];
            let target = v3(b.dir.x * b.len, b.dir.y * b.len, b.dir.z * b.len);
            let score = |c: usize| -> f32 {
                if b.len <= 0.3 {
                    c as f32
                } else {
                    trans[c].sub(target).len()
                }
            };
            kids[i].sort_by(|&a, &b2| score(a).partial_cmp(&score(b2)).unwrap_or(std::cmp::Ordering::Equal));
        }
    }

    let nodes = n + end_trans.len();
    let mut out = String::with_capacity(nodes * 110 + 256);
    out.push_str("{\n");
    out.push_str("  \"asset\": { \"version\": \"2.0\", \"generator\": \"engine-editor editor-core gltf exporter (round 12)\" },\n");
    out.push_str("  \"scene\": 0,\n");
    out.push_str("  \"scenes\": [ { \"name\": ");
    out.push_str(&jstr(skel.name));
    out.push_str(", \"nodes\": [");
    out.push_str(&roots.iter().map(|r| r.to_string()).collect::<Vec<_>>().join(", "));
    out.push_str("] } ],\n  \"nodes\": [\n");
    // 节点 0..n：骨
    for i in 0..n {
        let b = &skel.bones[i];
        out.push_str("    { \"name\": ");
        out.push_str(&jstr(b.name));
        out.push_str(", \"translation\": ");
        out.push_str(&jnums([trans[i].x, trans[i].y, trans[i].z]));
        out.push_str(", \"rotation\": [");
        out.push_str(&format!("{}, {}, {}, {}", jnum(quat[i][0]), jnum(quat[i][1]), jnum(quat[i][2]), jnum(quat[i][3])));
        out.push(']');
        let mut ch = kids[i].clone();
        if let Some(e) = end_of[i] {
            ch.push(e);
        }
        if !ch.is_empty() {
            out.push_str(", \"children\": [");
            out.push_str(&ch.iter().map(|c| c.to_string()).collect::<Vec<_>>().join(", "));
            out.push(']');
        }
        out.push_str(" }");
        if i + 1 < nodes {
            out.push(',');
        }
        out.push('\n');
    }
    // 节点 n..：末端节点
    for k in 0..end_trans.len() {
        let t = end_trans[k];
        out.push_str("    { \"name\": ");
        out.push_str(&jstr(&end_names[k]));
        out.push_str(", \"translation\": ");
        out.push_str(&jnums([t.x, t.y, t.z]));
        out.push_str(" }");
        if n + k + 1 < nodes {
            out.push(',');
        }
        out.push('\n');
    }
    out.push_str("  ]\n}\n");
    let _ = mv; // 保持导入侧同款引用风格，避免未使用告警
    GltfExport { json: out, nodes, end_nodes: end_trans.len() }
}

/// 导出到文件：写 `.gltf`（JSON），返回统计。目录不存在会报错（由调用方决定要不要建）。
pub fn export_file(skel: &Skeleton, path: &Path) -> Result<GltfExport, String> {
    let ex = export_bytes(skel);
    std::fs::write(path, ex.json.as_bytes())
        .map_err(|e| format!("写不了文件：{}（{}）", path.display(), e))?;
    Ok(ex)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minimal_gltf_builds_forward_kinematics_chain() {
        let text = r#"{
            "scene": 0,
            "scenes": [{"nodes": [0]}],
            "nodes": [
                {"name": "Hips", "translation": [0, 100, 0], "children": [1]},
                {"name": "Spine", "translation": [0, 50, 0], "children": [2]},
                {"name": "Arm", "translation": [30, 0, 0]}
            ]
        }"#;
        let r = import_bytes(text.as_bytes(), "unit").unwrap();
        let sk = &r.skeleton;
        assert_eq!(sk.bones.len(), 3);
        assert_eq!(sk.rig, RigId::Custom);
        assert_eq!(sk.bones[0].parent, None);
        assert_eq!(sk.bones[1].parent, Some(0));
        assert_eq!(sk.bones[2].parent, Some(1));
        assert!(!r.scaled, "100+50cm 的骨架不该被缩放");
        assert_eq!(sk.defs.len(), 6 + 3 + 3);
        let pose: Vec<f32> = sk.defs.iter().map(|d| d.2).collect();
        let sp = crate::skeleton::eval(sk, &pose);
        // 根在 (0,100,0)；脊柱 = 根骨末端 (0,150,0)；手臂 = 脊柱末端 + (30,0,0)
        assert!((sp.bones[0].joint.x - 0.0).abs() < 1e-3 && (sp.bones[0].joint.y - 100.0).abs() < 1e-3);
        assert!((sp.bones[1].joint.y - 150.0).abs() < 1e-3, "{:?}", sp.bones[1].joint);
        assert!((sp.bones[2].joint.x - 30.0).abs() < 1e-3 && (sp.bones[2].joint.y - 150.0).abs() < 1e-3);
        // 给「绕 X」通道加 90°：手臂绕脊柱转（局部 offset 在旋转系里，绕 X 不影响 X 轴上的偏移）
        let mut p2 = pose.clone();
        if let Mode::Plain { rx: Some((c, k)), .. } = sk.bones[2].mode {
            p2[c] += 90.0 / k;
        }
        let sp2 = crate::skeleton::eval(sk, &p2);
        assert_eq!(sp2.bones.len(), 3);
    }

    #[test]
    fn quaternion_maps_to_ry_rx_rz_euler() {
        // 绕 X 轴 90°：(sin45, 0, 0, cos45) → pitch 90°
        let s = std::f32::consts::FRAC_1_SQRT_2;
        let (p, y, r) = quat_to_euler_deg([s, 0.0, 0.0, s]);
        assert!((p - 90.0).abs() < 0.01 && y.abs() < 0.01 && r.abs() < 0.01, "{p} {y} {r}");
        // 绕 Y 轴 90° → yaw 90°
        let (p, y, r) = quat_to_euler_deg([0.0, s, 0.0, s]);
        assert!(p.abs() < 0.01 && (y - 90.0).abs() < 0.01 && r.abs() < 0.01, "{p} {y} {r}");
        // 绕 Z 轴 -90° → roll -90°
        let (p, y, r) = quat_to_euler_deg([0.0, 0.0, -s, s]);
        assert!(p.abs() < 0.01 && y.abs() < 0.01 && (r + 90.0).abs() < 0.01, "{p} {y} {r}");
        // 四元数没归一化也能算
        let (p, _, _) = quat_to_euler_deg([2.0 * s, 0.0, 0.0, 2.0 * s]);
        assert!((p - 90.0).abs() < 0.01);
    }

    #[test]
    fn glb_binary_header_is_unwrapped() {
        let json = br#"{"nodes":[{"name":"Solo","children":[1]},{"name":"Tip","translation":[0,30,0]}]}"#;
        let mut glb: Vec<u8> = Vec::new();
        glb.extend_from_slice(b"glTF");
        glb.extend_from_slice(&2u32.to_le_bytes());
        glb.extend_from_slice(&0u32.to_le_bytes()); // 总长度占位
        glb.extend_from_slice(&(json.len() as u32).to_le_bytes());
        glb.extend_from_slice(&0x4E4F_534Au32.to_le_bytes());
        glb.extend_from_slice(json);
        // 再加一个假 BIN chunk（应被跳过）
        glb.extend_from_slice(&4u32.to_le_bytes());
        glb.extend_from_slice(&0x004E_4942u32.to_le_bytes());
        glb.extend_from_slice(&[0, 0, 0, 0]);
        let total = glb.len() as u32;
        glb[8..12].copy_from_slice(&total.to_le_bytes());
        let r = import_bytes(&glb, "glb-test").unwrap();
        assert_eq!(r.skeleton.bones.len(), 2);
        assert_eq!(r.skeleton.bones[1].parent, Some(0));
        assert!(r.skeleton.name.contains("glb-test"));
    }

    #[test]
    fn tiny_meter_scale_skeleton_is_scaled_to_stage_size() {
        let text = r#"{"nodes":[{"name":"Root","children":[1]},{"name":"Mid","translation":[0,1,0],"children":[2]},{"name":"Top","translation":[0,0.8,0]}]}"#;
        let r = import_bytes(text.as_bytes(), "meters").unwrap();
        assert!(r.scaled, "1.8m 的骨架应触发自动等比缩放");
        assert!((r.raw_height - 1.8).abs() < 0.05, "raw_height = {}", r.raw_height);
        let sk = &r.skeleton;
        let pose: Vec<f32> = sk.defs.iter().map(|d| d.2).collect();
        let sp = crate::skeleton::eval(sk, &pose);
        let h = sp.bones.iter().map(|b| b.tip.y).fold(f32::MIN, f32::max)
            - sp.bones[0].joint.y;
        assert!(h > 150.0 && h < 190.0, "缩放后高度 {h}");
        assert!(sk.view_y > 40.0 && sk.view_y < 130.0, "view_y = {}", sk.view_y);
    }

    #[test]
    fn garbage_and_empty_nodes_are_rejected_with_human_messages() {
        assert!(import_bytes(b"hello", "x").is_err());
        assert!(import_bytes(br#"{"nodes":[]}"#, "x").unwrap_err().contains("没有可导入的骨骼"));
        let e = import_bytes(br#"{"scenes":[]}"#, "x").unwrap_err();
        assert!(e.contains("nodes"), "{e}");
        // 截断的 GLB
        assert!(import_bytes(b"glTF\x02\0\0\0", "x").is_err());
        // 名字里的 \u 转义 + 中文
        let r = import_bytes(br#"{"nodes":[{"name":"\u9ab8\u9ac1 Root"}]}"#, "esc").unwrap();
        assert_eq!(r.skeleton.bones[0].name, "骸髁 Root");
    }

    /// 仓里那份手写示例 `samples/tripod.gltf`（三脚机甲）必须能直接导入：
    /// 16 个节点全部变成骨头、不触发缩放、脚没陷到地底、三段腿的层级没接错。
    #[test]
    fn shipped_tripod_sample_imports_cleanly() {
        let p = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../samples/tripod.gltf"));
        let r = import_file(p).expect("samples/tripod.gltf 应该能导入");
        let sk = &r.skeleton;
        assert_eq!(sk.bones.len(), 16, "16 个 glTF 节点应全部转成骨头");
        assert_eq!(r.total_nodes, 16);
        assert!(!r.scaled, "三脚机甲静止高度应在 40–600cm 内、不该被缩放（raw = {}）", r.raw_height);
        assert!(r.raw_height > 150.0 && r.raw_height < 280.0, "raw_height = {}", r.raw_height);
        assert_eq!(sk.name, "glTF · tripod");
        assert_eq!(sk.rig, crate::skeleton::RigId::Custom);
        // 层级（导入器按 BFS 重排下标）：机身 → 前腿髋 → 前腿大腿 → 前腿小腿 → 足端
        assert_eq!(sk.bones[0].name, "机身 Hull");
        assert_eq!(sk.bones[1].name, "传感器头 Sensor");
        assert_eq!(sk.bones[1].len, 0.0, "叶子节点只当末端关节，不编假骨头");
        assert_eq!(sk.bones[2].name, "前腿 · 髋");
        assert_eq!(sk.bones[2].parent, Some(0));
        assert_eq!(sk.bones[6].name, "前腿 · 大腿");
        assert_eq!(sk.bones[6].parent, Some(2));
        assert_eq!(sk.bones[10].name, "前腿 · 小腿");
        assert_eq!(sk.bones[10].parent, Some(6));
        assert_eq!(sk.bones[13].name, "前腿 · 足端");
        assert_eq!(sk.bones[13].parent, Some(10));
        assert_eq!(sk.bones[13].len, 0.0);
        assert_eq!(sk.bones[5].name, "顶置转塔");
        assert_eq!(sk.bones[5].parent, Some(0));
        assert_eq!(sk.bones[9].name, "转塔 · 探测臂");
        assert_eq!(sk.bones[9].parent, Some(5));
        // 静止姿势：脚不能陷到地底太深，头顶在 150cm 以上
        let pose: Vec<f32> = sk.defs.iter().map(|d| d.2).collect();
        let sp = crate::skeleton::eval(sk, &pose);
        let lo = sp.bones.iter().map(|b| b.joint.y.min(b.tip.y)).fold(f32::MAX, f32::min);
        let hi = sp.bones.iter().map(|b| b.joint.y.max(b.tip.y)).fold(f32::MIN, f32::max);
        assert!(lo > -40.0, "脚陷得太深：最低 {lo}");
        assert!(hi > 135.0, "太矮：最高 {hi}");
        assert!(((hi - lo) - r.raw_height).abs() < 2.0, "高度对不上：bbox {} vs raw {}", hi - lo, r.raw_height);
    }

    // ── 第十二轮：导出 ─────────────────────────────────────────────

    fn rest_map(sk: &crate::skeleton::Skeleton) -> std::collections::HashMap<String, (crate::rig3d::V3, crate::rig3d::V3, [crate::rig3d::V3; 3])> {
        let pose: Vec<f32> = sk.defs.iter().map(|d| d.2).collect();
        let sp = crate::skeleton::eval(sk, &pose);
        sk.bones
            .iter()
            .zip(sp.bones.iter())
            .map(|(b, bp)| (b.name.to_string(), (bp.joint, bp.tip, bp.rot)))
            .collect()
    }

    fn rot_diff(a: [crate::rig3d::V3; 3], b: [crate::rig3d::V3; 3]) -> f32 {
        (0..3).map(|k| (a[k].sub(b[k])).len()).fold(0.0, f32::max)
    }

    /// 三套内置骨架导出 → 用自己的导入器读回：每根骨（按名字对）静止姿势的关节位置 ±0.25cm、朝向 ±0.01；
    /// 叶子骨的末端节点落在原来的 tip 上；再导出再导入（第二遍）关节完全一致（定点）。
    #[test]
    fn exported_skeleton_reimports_with_same_rest_pose() {
        for rig in crate::skeleton::RigId::ALL {
            let sk = crate::skeleton::skeleton(rig);
            let ex = export_bytes(sk);
            assert!(ex.json.contains("\"version\": \"2.0\""), "缺 asset.version");
            assert!(ex.nodes == sk.bones.len() + ex.end_nodes);
            let back = import_bytes(ex.json.as_bytes(), "roundtrip").expect("导出的 glTF 应能被自己的导入器读回");
            assert_eq!(back.total_nodes, ex.nodes);
            assert!(!back.scaled, "{} 导出后被缩放了", sk.name);
            let orig = rest_map(sk);
            let got = rest_map(&back.skeleton);
            let mut matched = 0;
            for (i, b) in sk.bones.iter().enumerate() {
                let Some((gj, _gt, gr)) = got.get(b.name) else {
                    panic!("{}（{}）导回来找不到了", b.name, sk.name);
                };
                let (oj, _ot, or) = &orig[b.name];
                let dj = gj.sub(*oj).len();
                assert!(dj < 0.25, "{}「{}」关节偏移 {:.3}cm", sk.name, b.name, dj);
                assert!(rot_diff(*gr, *or) < 0.01, "{}「{}」朝向变了", sk.name, b.name);
                matched += 1;
                // 有长度没孩子的叶子骨：补的末端节点应落在原 tip 上
                let is_leaf = !sk.bones.iter().any(|c| c.parent == Some(i));
                if is_leaf && b.len > 0.3 && b.dir.len() > 0.5 {
                    let end_name = format!("{} · 末端", b.name);
                    let e = got.get(&end_name).unwrap_or_else(|| panic!("缺末端节点 {end_name}"));
                    let dt = e.0.sub(orig[b.name].1).len();
                    assert!(dt < 0.25, "{}「{}」末端偏离 tip {:.3}cm", sk.name, b.name, dt);
                }
            }
            assert_eq!(matched, sk.bones.len());
            // 第二遍：导出 → 导入 固定下来
            let ex2 = export_bytes(&back.skeleton);
            let back2 = import_bytes(ex2.json.as_bytes(), "roundtrip2").unwrap();
            let g1 = rest_map(&back.skeleton);
            let g2 = rest_map(&back2.skeleton);
            assert_eq!(g1.len(), g2.len(), "{} 第二遍骨数变了", sk.name);
            for (k, (j1, _, _)) in &g1 {
                let (j2, _, _) = g2.get(k).unwrap_or_else(|| panic!("第二遍找不到 {k}"));
                assert!(j2.sub(*j1).len() < 0.02, "{}「{}」第二遍漂移 {:.4}", sk.name, k, j2.sub(*j1).len());
            }
        }
    }

    /// 自定义骨架（加过子骨、改过长度 / 偏移 / 名字）也能导出，改过的数值原样带到 glTF 里。
    #[test]
    fn exported_custom_skeleton_keeps_edited_bone_offsets() {
        let mut sk = crate::skeleton::skeleton(crate::skeleton::RigId::Humanoid).clone();
        sk.rig = crate::skeleton::RigId::Custom;
        sk.name = "自定义 · 测试";
        let (bi, _ch) = sk.push_child_bone(7).expect("剑尖应能加子骨");
        sk.bones[bi].name = "副刃";
        sk.bones[bi].len = 36.0;
        sk.bones[bi].offset = crate::rig3d::v3(4.0, -6.0, 2.5);
        let ex = export_bytes(&sk);
        assert!(ex.json.contains("副刃"), "导出的 JSON 里应有改名后的骨名");
        let back = import_bytes(ex.json.as_bytes(), "custom-rt").expect("自定义骨架可导回");
        let orig = rest_map(&sk);
        let got = rest_map(&back.skeleton);
        for (name, (oj, _, _)) in &orig {
            let (gj, _, _) = got.get(name).unwrap_or_else(|| panic!("导回缺 {name}"));
            assert!(gj.sub(*oj).len() < 0.25, "{name} 关节偏了 {:.3}cm", gj.sub(*oj).len());
        }
    }
}
