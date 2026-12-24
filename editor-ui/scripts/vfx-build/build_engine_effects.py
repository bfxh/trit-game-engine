"""把 Godot / Unity / UE 的公开特效源转成 TRIT 引擎特效并写入特效库。

- Godot 4：解析 `.tscn`（CPUParticles2D / GPUParticles2D、ParticleProcessMaterial、Curve、Gradient），
  每个粒子节点转成一个可单独拆分的粒子层（数量 / 寿命 / 重力 / 初速度 / 旋转 / 缩放曲线 / 颜色渐变 / 贴图）。
- Unity：解析 ParticleSystem 的 C# 参数脚本（Resources_Holder_Singleton.cs）+ Material + Sprite 贴图，
  每个效果转成一个粒子层（maxParticles / startLifetime / startSize / startSpeed / 发射形状 / 颜色渐变 / 贴图）。
- UE5 Niagara：解析 DreamFX 文本源 `.dfs`（System / Emitter / InitializeParticle / SpawnBurst / AddVelocityInCone /
  GravityForce / Drag / ScaleSpriteSize / FloatCurve / HLSL 颜色），每个 Emitter 转成一个粒子层。

输出与 `build_style_effects.py` 相同：保留旧库全部条目，去掉旧的 `godot:`/`unity:`/`ue:` 效果和
`godot/`/`unity/`/`ue/` 贴图后重排 sheets.bin，再追加新贴图与效果，可重复运行。

源目录常量（换机器时改这里）：
- GODOT_SRC: https://github.com/haowg/GODOT-VFX-LIBRARY （MIT）
- UNITY_SRC: https://github.com/BharathVishal/Particle-System-Unity （Apache-2.0，unitypackage 已解包）
- UE_SRC:    https://github.com/TypeDreamMoon/DreamFX （MIT，DreamSource/FX 下的 .dfs 文本 Niagara 源）
"""
from __future__ import annotations

import io
import json
import math
import os
import re
import shutil
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter

ROOT = Path(__file__).resolve().parents[2]
VFX_DIR = ROOT / "editor-app" / "assets" / "vfx"
OUT_DIR = Path(r"D:\tmp\vfx_pack\engine_out")
BACKUP_DIR = Path(r"D:\tmp\vfx_pack\pre_engine_backup")

GODOT_SRC = Path(r"D:\tmp\vfx_engines\GODOT-VFX-LIBRARY\addons\vfx_library")
UNITY_SRC = Path(r"D:\tmp\vfx_engines\unity_particle8")
UE_SRC = Path(r"D:\tmp\vfx_engines\DreamFX\DreamSource\FX")

SRC_GODOT = 8
SRC_UNITY = 9
SRC_UE = 10
KEYS = 12
TEX_PREFIXES = ("godot/", "unity/", "ue/")
EFFECT_PREFIXES = ("godot:", "unity:", "ue:")


def clamp(v, a, b):
    return max(a, min(b, v))


def lerp(a, b, t):
    return a + (b - a) * t


def sample_table(table, t):
    """table: [(x, value)] sorted by x; linear interpolation."""
    if not table:
        return 0.0
    if t <= table[0][0]:
        return table[0][1]
    if t >= table[-1][0]:
        return table[-1][1]
    for i in range(len(table) - 1):
        x0, v0 = table[i]
        x1, v1 = table[i + 1]
        if x0 <= t <= x1:
            f = 0.0 if x1 == x0 else (t - x0) / (x1 - x0)
            return v0 + (v1 - v0) * f
    return table[-1][1]


def png_bytes(img: Image.Image) -> bytes:
    buf = io.BytesIO()
    img.save(buf, format="PNG", optimize=True)
    return buf.getvalue()


def fit_texture(img: Image.Image, max_side: int = 256) -> Image.Image:
    img = img.convert("RGBA")
    w, h = img.size
    s = min(1.0, max_side / max(w, h))
    if s < 1.0:
        img = img.resize((max(1, round(w * s)), max(1, round(h * s))), Image.LANCZOS)
    return img


class TexStore:
    """往 sheets.bin 尾部追加 PNG 贴图，带 id 去重。"""

    def __init__(self, base: bytearray, tex_list: list[dict]):
        self.buf = base
        self.list = tex_list
        self.ids = {t["id"]: t for t in tex_list}

    def add_image(self, tex_id: str, img: Image.Image, nearest: bool = False):
        img = fit_texture(img)
        data = png_bytes(img)
        w, h = img.size
        if tex_id in self.ids:
            return tex_id
        off = len(self.buf)
        self.buf.extend(data)
        rec = {"id": tex_id, "off": off, "len": len(data), "w": w, "h": h, "nearest": nearest}
        self.list.append(rec)
        self.ids[tex_id] = rec
        return tex_id

    def add_png(self, tex_id: str, data: bytes):
        img = Image.open(io.BytesIO(data))
        return self.add_image(tex_id, img)


# ─────────────────────────── 程序生成的通用贴图 ───────────────────────────

def make_soft_dot(size=64) -> Image.Image:
    img = Image.new("RGBA", (size, size), (255, 255, 255, 0))
    px = img.load()
    c = (size - 1) / 2.0
    for y in range(size):
        for x in range(size):
            r = math.hypot(x - c, y - c) / (size / 2.0)
            a = clamp(1.0 - r, 0.0, 1.0)
            a = a * a * (3.0 - 2.0 * a)
            px[x, y] = (255, 255, 255, int(255 * a))
    return img


def make_soft_ring(size=128, inner=0.68) -> Image.Image:
    img = Image.new("RGBA", (size, size), (255, 255, 255, 0))
    px = img.load()
    c = (size - 1) / 2.0
    for y in range(size):
        for x in range(size):
            r = math.hypot(x - c, y - c) / (size / 2.0)
            if r > 1.0:
                a = 0.0
            else:
                edge = clamp((r - inner) / 0.10, 0.0, 1.0)
                inner_fade = clamp((1.0 - r) / 0.08, 0.0, 1.0)
                a = edge * inner_fade if r >= inner else 0.0
            px[x, y] = (255, 255, 255, int(255 * clamp(a, 0.0, 1.0)))
    return img


def make_spark_streak(w=64, h=128) -> Image.Image:
    img = Image.new("RGBA", (w, h), (255, 255, 255, 0))
    px = img.load()
    cx, cy = (w - 1) / 2.0, (h - 1) / 2.0
    for y in range(h):
        vy = (y - cy) / cy
        for x in range(w):
            vx = (x - cx) / cx
            core = math.exp(-(vx * vx * 38.0 + vy * vy * 2.2))
            cross = math.exp(-(vx * vx * 3.0 + vy * vy * 16.0)) * 0.35
            a = clamp(core + cross, 0.0, 1.0)
            px[x, y] = (255, 255, 255, int(255 * a))
    return img


def make_smoke_puff(size=128) -> Image.Image:
    img = Image.new("RGBA", (size, size), (255, 255, 255, 0))
    px = img.load()
    c = (size - 1) / 2.0
    for y in range(size):
        for x in range(size):
            dx = (x - c) / (size / 2.0)
            dy = (y - c) / (size / 2.0)
            r = math.hypot(dx, dy)
            n = 0.5 + 0.25 * math.sin(dx * 6.0 + 0.7) * math.cos(dy * 5.3 - 0.4) + 0.18 * math.sin((dx + dy) * 9.0)
            a = clamp((1.0 - r) * 1.35 - 0.18 * n, 0.0, 1.0)
            a = a * a * (3.0 - 2.0 * a) * 0.85
            px[x, y] = (255, 255, 255, int(255 * a))
    return img.filter(ImageFilter.GaussianBlur(1.2))


# ─────────────────────────── 通用解析工具 ───────────────────────────

def parse_number_list(s: str):
    return [float(x) for x in re.findall(r"-?\d+(?:\.\d+)?(?:e[-+]?\d+)?", s)]


def parse_vec(s: str, n: int):
    if not s:
        return [0.0] * n
    m = re.search(r"\(([^)]*)\)", s)
    body = m.group(1) if m else s
    vals = [float(x) for x in re.findall(r"-?\d+(?:\.\d+)?(?:e[-+]?\d+)?", body)]
    if len(vals) < n:
        vals += [0.0] * (n - len(vals))
    return vals[:n]


def rgb_to_u8(r, g, b, a=1.0):
    return [int(round(clamp(r, 0.0, 1.0) * 255)), int(round(clamp(g, 0.0, 1.0) * 255)),
            int(round(clamp(b, 0.0, 1.0) * 255)), int(round(clamp(a, 0.0, 1.0) * 255))]


def sample_gradient(offsets, colors, n=KEYS):
    """offsets: [x...]; colors: [(r,g,b,a)...] → n 个 RGBA u8。"""
    table = sorted(zip(offsets, colors), key=lambda p: p[0])
    out = []
    for i in range(n):
        t = i / (n - 1)
        if not table:
            out.append([255, 255, 255, 255])
            continue
        if t <= table[0][0]:
            c = table[0][1]
        elif t >= table[-1][0]:
            c = table[-1][1]
        else:
            c = table[-1][1]
            for j in range(len(table) - 1):
                x0, c0 = table[j]
                x1, c1 = table[j + 1]
                if x0 <= t <= x1:
                    f = 0.0 if x1 == x0 else (t - x0) / (x1 - x0)
                    c = [lerp(c0[k], c1[k], f) for k in range(4)]
                    break
        out.append(rgb_to_u8(*c))
    return out


def sample_curve_table(table, n=KEYS):
    return [sample_table(table, i / (n - 1)) for i in range(n)]


def world_curve(points):
    """points: [[x,y,z]...] 长度 12 → 规范化成 float 列表。"""
    pts = []
    for p in points[:KEYS]:
        v = [round(float(c), 4) for c in p]
        while len(v) < 3:
            v.append(0.0)
        pts.append(v[:3])
    while len(pts) < KEYS:
        pts.append(list(pts[-1]) if pts else [0.0, 0.0, 0.0])
    return pts


def scl_curve(points):
    pts = []
    for p in points[:KEYS]:
        v = [round(max(0.02, float(c)), 4) for c in p]
        while len(v) < 2:
            v.append(v[0] if v else 0.1)
        pts.append(v[:2])
    while len(pts) < KEYS:
        pts.append(list(pts[-1]) if pts else [0.1, 0.1])
    return pts


def rot_curve(vals):
    vals = [round(float(v), 3) for v in vals[:KEYS]]
    while len(vals) < KEYS:
        vals.append(vals[-1] if vals else 0.0)
    return vals


def accent_from_cols(cols):
    mid = cols[len(cols) // 2] if cols else [255, 255, 255, 255]
    return [mid[0], mid[1], mid[2]]


# ─────────────────────────── Godot .tscn ───────────────────────────

def parse_godot_subresources(text: str):
    subs = {}
    # 按 [sub_resource ...] 分块
    chunks = re.split(r"(?m)^\[sub_resource ", text)
    for ch in chunks[1:]:
        head, _, body = ch.partition("\n")
        id_m = re.search(r'id="([^"]+)"', head)
        type_m = re.search(r'type="([^"]+)"', head)
        if not id_m:
            continue
        subs[id_m.group(1)] = {"type": type_m.group(1) if type_m else "", "body": body}
    return subs


def parse_godot_gradient(subs, sub_id):
    g = subs.get(sub_id)
    if not g:
        return None
    m_off = re.search(r"offsets\s*=\s*PackedFloat32Array\(([^)]*)\)", g["body"])
    m_col = re.search(r"colors\s*=\s*PackedColorArray\(([^)]*)\)", g["body"])
    if not m_off or not m_col:
        return None
    offs = parse_number_list(m_off.group(1))
    cols = parse_number_list(m_col.group(1))
    colors = []
    for i in range(0, len(cols) - 3, 4):
        colors.append(cols[i:i + 4])
    return sample_gradient(offs, colors)


def parse_godot_curve(subs, sub_id):
    c = subs.get(sub_id)
    if not c:
        return None
    m = re.search(r"_data\s*=\s*\[([^\]]*)\]", c["body"])
    if not m:
        return None
    raw = m.group(1)
    pts = re.findall(r"Vector2\(\s*([-\d.eE]+)\s*,\s*([-\d.eE]+)\s*\)", raw)
    if not pts:
        return None
    table = sorted([(float(x), float(y)) for x, y in pts], key=lambda p: p[0])
    return sample_curve_table(table)


def godot_gradient_from_prop(subs, prop_val: str):
    """prop_val 可能是 SubResource("Gradient_x") 或 GradientTexture1D → Gradient。"""
    m = re.search(r'SubResource\("([^"]+)"\)', prop_val or "")
    if not m:
        return None
    sid = m.group(1)
    sub = subs.get(sid)
    if not sub:
        return None
    if sub["type"] == "GradientTexture1D":
        m2 = re.search(r'gradient\s*=\s*SubResource\("([^"]+)"\)', sub["body"])
        if m2:
            return parse_godot_gradient(subs, m2.group(1))
        return None
    if sub["type"] == "Gradient":
        return parse_godot_gradient(subs, sid)
    return None


def godot_curve_from_prop(subs, prop_val: str):
    m = re.search(r'SubResource\("([^"]+)"\)', prop_val or "")
    if not m:
        return None
    sid = m.group(1)
    sub = subs.get(sid)
    if not sub:
        return None
    if sub["type"] in ("CurveTexture", "CurveTexture2D"):
        m2 = re.search(r'curve\s*=\s*SubResource\("([^"]+)"\)', sub["body"])
        if m2:
            return parse_godot_curve(subs, m2.group(1))
        return None
    if sub["type"] == "Curve":
        return parse_godot_curve(subs, sid)
    return None


def parse_godot_scene(path: Path, tex_store: TexStore, shared_tex: dict, tex_files: dict):
    text = path.read_text(encoding="utf-8", errors="ignore")
    subs = parse_godot_subresources(text)

    # ext_resource 路径 → 贴图 id
    ext_tex = {}
    for m in re.finditer(r'\[ext_resource type="([^"]+)"[^\]]*path="res://([^"]+)"[^\]]*id="([^"]+)"', text):
        etype, rel, rid = m.group(1), m.group(2), m.group(3)
        if etype == "Texture2D":
            full = GODOT_SRC.parent / rel.split("addons/vfx_library/", 1)[-1] if "addons/vfx_library/" in rel else GODOT_SRC / rel
            # 路径统一到 GODOT_SRC
            if "assets/effect/" in rel:
                full = GODOT_SRC / "assets" / "effect" / rel.split("assets/effect/", 1)[1]
            if full.exists():
                key = full.stem.lower()
                if key not in tex_files:
                    data = full.read_bytes()
                    img = Image.open(io.BytesIO(data))
                    tex_id = tex_store.add_image(f"godot/{key}", img)
                    tex_files[key] = tex_id
                ext_tex[rid] = tex_files[key]

    nodes = []
    chunks = re.split(r"(?m)^\[node ", text)
    for ch in chunks[1:]:
        head, _, body = ch.partition("\n")
        name_m = re.search(r'name="([^"]+)"', head)
        type_m = re.search(r'type="([^"]+)"', head)
        if not name_m or not type_m:
            continue
        ntype = type_m.group(1)
        if ntype not in ("CPUParticles2D", "GPUParticles2D"):
            continue
        props = {}
        for line in body.splitlines():
            line = line.strip()
            if not line or line.startswith("[") or line.startswith("#"):
                continue
            m = re.match(r"([A-Za-z0-9_]+)\s*=\s*(.+)$", line)
            if m:
                props[m.group(1)] = m.group(2).strip()
        nodes.append((name_m.group(1), ntype, props))
    if not nodes:
        return None

    scene_name = path.stem
    layers = []
    accent = None
    g = 0.015  # 1 个 Godot 像素 ≈ 1.5 cm（让 32px 粒子 ≈ 0.48m）

    def sq(v, default=0.0):
        try:
            return float(v)
        except Exception:
            return default

    for node_i, (nname, ntype, props) in enumerate(nodes):
        is_gpu = ntype == "GPUParticles2D"
        proc = {}
        if is_gpu and "process_material" in props:
            pm = re.search(r'SubResource\("([^"]+)"\)', props["process_material"])
            if pm and pm.group(1) in subs:
                pb = subs[pm.group(1)]["body"]
                for line in pb.splitlines():
                    line = line.strip()
                    m = re.match(r"([A-Za-z0-9_]+)\s*=\s*(.+)$", line)
                    if m:
                        proc[m.group(1)] = m.group(2).strip()

        def pr(key, default=None):
            v = props.get(key)
            if v is None:
                v = proc.get(key)
            return default if v is None else v

        amount = int(sq(pr("amount", "8"), 8))
        amount = max(1, min(48, amount))
        life = max(0.05, sq(pr("lifetime", "1"), 1.0))
        one_shot = str(pr("one_shot", "false")).lower() == "true"
        explosiveness = sq(pr("explosiveness", "0"), 0.0)
        randomness = sq(pr("randomness", "0"), 0.0)
        add = False
        mat = pr("material", "")
        mm = re.search(r'SubResource\("([^"]+)"\)', mat or "")
        if mm and mm.group(1) in subs:
            if "blend_mode = 1" in subs[mm.group(1)]["body"]:
                add = True

        # 贴图选择
        tex_id = None
        if "texture" in props:
            tm = re.search(r'ExtResource\("([^"]+)"\)', props["texture"])
            if tm:
                tex_id = ext_tex.get(tm.group(1))
        is_ring_scene = any(k in scene_name for k in ("circle", "ring", "aura", "portal"))
        if tex_id is None:
            if is_ring_scene:
                tex_id = shared_tex["ring"]
                tex_w = tex_h = 48
            else:
                tex_id = shared_tex["dot"]
                tex_w = tex_h = 10
        else:
            rec = tex_store.ids[tex_id]
            tex_w, tex_h = rec["w"], rec["h"]

        # 方向 + 节点旋转（Godot 2D y 向下 → 世界 y 向上）
        direction = parse_vec(pr("direction", "Vector2(0, -1)"), 2) if pr("direction") else [0.0, -1.0]
        if abs(direction[0]) + abs(direction[1]) < 1e-6:
            direction = [0.0, -1.0]
        rot_rad = sq(props.get("rotation", "0"), 0.0)
        dx = direction[0] * math.cos(rot_rad) - direction[1] * math.sin(rot_rad)
        dy = direction[0] * math.sin(rot_rad) + direction[1] * math.cos(rot_rad)
        # 归一化
        dn = math.hypot(dx, dy) or 1.0
        ux, uy = dx / dn, dy / dn

        vmin = sq(pr("initial_velocity_min", "0"), sq(pr("initial_velocity", "0"), 0.0))
        vmax = sq(pr("initial_velocity_max", "0"), sq(pr("initial_velocity", "0"), 0.0))
        speed = (vmin + vmax) / 2.0
        gv = parse_vec(pr("gravity", "Vector2(0, 0)"), 2) if pr("gravity") else [0.0, 0.0]
        gx, gy = gv[0] * g, gv[1] * g
        vx_w, vy_w = ux * speed * g, uy * speed * g * -1.0
        # Godot 的 y 向下：世界 y = -(Godot y)，这里先把 y 分量翻转
        vy_w = (uy * speed * g) * -1.0

        # 旋转：节点 rotation + 角速度
        ang_min = sq(pr("angular_velocity_min", "0"), 0.0)
        ang_max = sq(pr("angular_velocity_max", "0"), 0.0)
        ang = (ang_min + ang_max) / 2.0
        rot0 = -math.degrees(rot_rad) if "Chain" in nname else 0.0
        if nname.lower().startswith("chain"):
            rot0 = 0.0
        rot1 = rot0 + ang * life

        # 缩放曲线
        scale_curve = godot_curve_from_prop(subs, pr("scale_amount_curve", "") or "")
        smin = sq(pr("scale_min", pr("scale_amount_min", "1")), 1.0)
        smax = sq(pr("scale_max", pr("scale_amount_max", "1")), smin)
        if scale_curve is None:
            scale_curve = [1.0] * KEYS
        if is_gpu and "scale_min" in proc:
            smin, smax = sq(pr("scale_min", "1")), sq(pr("scale_max", "1"), smin)
        s_avg = (smin + smax) / 2.0
        base_w = max(tex_w, 8) * g
        base_h = max(tex_h, 8) * g
        scl = []
        for i in range(KEYS):
            k = s_avg * max(0.0, scale_curve[i])
            scl.append([base_w * k, base_h * k])

        # 颜色渐变
        col_ramp = godot_gradient_from_prop(subs, pr("color_ramp", "") or "")
        if col_ramp is None:
            col_ramp = [[255, 255, 255, 255]] * KEYS
        if accent is None:
            accent = accent_from_cols(col_ramp)

        # 位置曲线：初速度 + 重力
        pos = []
        for i in range(KEYS):
            a = i / (KEYS - 1)
            t = a * life
            pos.append([vx_w * t, vy_w * t + 0.5 * (-gy) * t * t, 0.0])
        # 地面环带层：贴地（法阵 / 光环 / 传送门）
        flat = bool(is_ring_scene and tex_id in (shared_tex["ring"],)) and len(nodes) == 1
        track = 2 if flat else 1
        if flat:
            amount = 1
            interval = 0.0
            scl = [[base_w * s_avg, base_h * s_avg]] * KEYS
            pos = [[0.0, 0.0, 0.0]] * KEYS
            rot0, rot1 = 0.0, 180.0
        elif one_shot:
            interval = 0.0
        else:
            interval = life / amount

        # 限制最大运动范围（防止 Godot 重力把雪花/雨滴甩到舞台 10 米外）
        max_abs = max(max(abs(c) for c in p) for p in pos) or 0.0
        if max_abs > 3.0:
            k_clamp = 3.0 / max_abs
            pos = [[c * k_clamp for c in p] for p in pos]
        scl = [[max(0.02, pair[0]), max(0.02, pair[1])] for pair in scl]

        layers.append({
            "name": nname,
            "tex": tex_id,
            "uv": [0.0, 0.0, 1.0, 1.0],
            "p0": pos[0],
            "p1": pos[-1],
            "s0": scl[0],
            "s1": scl[-1],
            "rot0": round(rot0, 3),
            "rot1": round(rot1, 3),
            "c0": col_ramp[0],
            "c1": col_ramp[-1],
            "count": amount,
            "life": round(life, 4),
            "offset": 0.0,
            "interval": round(interval, 5),
            "fade_in": 0.0,
            "fade_out": 0.0,
            "add": add,
            "track": track,
            "pos": world_curve(pos),
            "scl": scl_curve(scl),
            "rot": rot_curve([rot0 + (rot1 - rot0) * (i / (KEYS - 1)) for i in range(KEYS)]),
            "col": col_ramp,
        })

    dur = max((l["offset"] + (l["count"] - 1) * l["interval"] + l["life"]) for l in layers)
    return {
        "key": f"godot:vfx_library/{scene_name}",
        "name": scene_name,
        "source": SRC_GODOT,
        "dur": round(max(0.15, dur), 4),
        "accent": accent or [255, 255, 255],
        "layers": layers,
    }


GODOT_NAMES = {
    "ash_particles": ("余烬飘散", "Ash Drift"),
    "blood_splash": ("血液飞溅", "Blood Splash"),
    "campfire_smoke": ("营火烟尘", "Campfire Smoke"),
    "candle_flame": ("烛火摇曳", "Candle Flicker"),
    "combat_particle": ("战斗粒子", "Combat Particle"),
    "combo_ring": ("连击光环", "Combo Ring"),
    "dash_trail": ("冲刺拖尾", "Dash Trail"),
    "dust_cloud": ("尘埃云", "Dust Cloud"),
    "energy_burst": ("能量爆发", "Energy Burst"),
    "falling_leaves": ("林间落叶", "Woodland Leaves"),
    "fireball_trail": ("火球拖尾", "Fireball Trail"),
    "fireflies": ("夜萤飞舞", "Night Fireflies"),
    "heal_particles": ("治疗粒子", "Heal Particles"),
    "ice_frost": ("冰霜", "Ice Frost"),
    "jump_dust": ("跳跃尘土", "Jump Dust"),
    "lightning_chain": ("闪电链", "Lightning Chain"),
    "magic_aura": ("魔法灵光", "Magic Aura"),
    "poison_cloud": ("毒雾", "Poison Cloud"),
    "portal_vortex": ("传送旋涡", "Portal Vortex"),
    "rain_drops": ("雨滴", "Rain Drops"),
    "shield_break": ("护盾碎裂", "Shield Break"),
    "snow_flakes": ("雪花", "Snow Flakes"),
    "sparks": ("火星", "Sparks"),
    "steam": ("蒸汽", "Steam"),
    "summon_circle": ("召唤法阵", "Summon Circle"),
    "torch_fire": ("火炬火焰", "Torch Fire"),
    "wall_slide_spark": ("蹬墙火花", "Wall Slide Spark"),
    "water_splash": ("水花", "Water Splash"),
    "waterfall_mist": ("瀑布水雾", "Waterfall Mist"),
    "wood_debris": ("碎木飞溅", "Wood Splinters"),
}


# ─────────────────────────── Unity 8 粒子 ───────────────────────────

UNITY_MAT_TO_IDX = {
    "one_Of_Eight": 0,
    "two_Of_Eight": 1,
    "three_Of_Eight": 2,
    "four_Of_Eight": 3,
    "five_Of_Eight": 4,
    "six_Of_Eight": 5,
    "seven_Of_Eight": 6,
    "eight_Of_Eight": 7,
}

UNITY_NAMES = [
    ("星屑飘散", "Unity Particle 01"),
    ("微光浮尘", "Unity Particle 02"),
    ("光点喷流·甲", "Unity Particle 03"),
    ("光点喷流·乙", "Unity Particle 04"),
    ("星霜散射·甲", "Unity Particle 05"),
    ("星霜散射·乙", "Unity Particle 06"),
    ("星屑旋舞", "Unity Particle 07"),
    ("微光涟漪", "Unity Particle 08"),
]


def extract_unity_package() -> Path:
    """从已解包的 unitypackage 里还原 Assets/ 目录结构。"""
    if not UNITY_SRC.exists():
        raise SystemExit(f"Unity source not found: {UNITY_SRC}")
    out = Path(r"D:\tmp\vfx_engines\unity_particle8\extracted")
    out.mkdir(parents=True, exist_ok=True)
    for d in UNITY_SRC.iterdir():
        if not d.is_dir() or d == out:
            continue
        pn = d / "pathname"
        asset = d / "asset"
        if not pn.exists() or not asset.exists() or not asset.is_file():
            continue
        rel = pn.read_text(encoding="utf-8", errors="ignore").strip()
        if not rel:
            continue
        dst = out / rel
        dst.parent.mkdir(parents=True, exist_ok=True)
        if not dst.exists():
            shutil.copy2(asset, dst)
        meta = d / "asset.meta"
        if meta.exists() and meta.is_file() and not Path(str(dst) + ".meta").exists():
            shutil.copy2(meta, Path(str(dst) + ".meta"))
    return out


def parse_unity_effects(tex_store: TexStore, shared_tex: dict):
    root = extract_unity_package()
    script = root / "Assets" / "Scripts" / "Resources_Holder_Singleton.cs"
    if not script.exists():
        raise SystemExit(f"missing Unity script: {script}")
    src = script.read_text(encoding="utf-8", errors="ignore")

    # GUID → PNG 路径
    guid_to_png = {}
    for meta in (root / "Assets" / "Sprites").rglob("*.png.meta"):
        m = re.search(r"(?m)^guid:\s*([0-9a-f]{32})\s*$", meta.read_text(encoding="utf-8", errors="ignore"))
        if m:
            guid_to_png[m.group(1)] = meta.with_name(meta.name[:-5])

    # material index → texture path
    mat_tex = {}
    for mat in (root / "Assets" / "Materials" / "Particles").glob("*.mat"):
        idx = int(mat.stem)
        body = mat.read_text(encoding="utf-8", errors="ignore")
        m = re.search(r"m_Texture:\s*\{fileID:\s*\d+,\s*guid:\s*([0-9a-f]{32})", body)
        if m and m.group(1) in guid_to_png:
            mat_tex[idx] = guid_to_png[m.group(1)]

    # 按 index 拆 C# if/else 块：每个 blocks 的正则只取第一处赋值（if 块内部重复出现一次也无妨）
    idx_blocks = {}
    # 以 `cur_Index_For_Particles == k` 为起点切分
    marks = [(int(m.group(1)), m.start()) for m in
             re.finditer(r"cur_Index_For_Particles\s*==\s*(\d)\s*\)", src)]
    # 去重保留每个 index 第一次出现（init 是 0 的重复）
    seen = {}
    for idx, pos in marks:
        if idx not in seen:
            seen[idx] = pos
    order = sorted(seen.items(), key=lambda p: p[1])
    for k, (idx, pos) in enumerate(order):
        end = order[k + 1][1] if k + 1 < len(order) else len(src)
        idx_blocks[idx] = src[pos:end]

    effects = []
    for idx in range(8):
        block = idx_blocks.get(idx, "")
        # 只分析到当前 if 分支结束（遇下一个 } else if 或方法结束），粗略截取第一段
        def num(pat, default):
            m = re.search(pat, block)
            return float(m.group(1)) if m else default

        max_particles = int(num(r"maxParticles\s*=\s*([0-9.]+)", 30.0))
        lifetime = num(r"startLifetime\s*=\s*([0-9.]+)f", 5.0)
        size_vals = re.search(r"startSize\s*=\s*new ParticleSystem\.MinMaxCurve\s*\(([0-9.]+)f,\s*([0-9.]+)f\)", block)
        size_min, size_max = (float(size_vals.group(1)), float(size_vals.group(2))) if size_vals else (0.5, 1.0)
        speed_vals = re.search(r"startSpeed\s*=\s*new ParticleSystem\.MinMaxCurve\s*\(([0-9.]+)f,\s*([0-9.]+)f\)", block)
        speed_min, speed_max = (float(speed_vals.group(1)), float(speed_vals.group(2))) if speed_vals else (0.05, 0.05)
        rate = num(r"rateOverTime\s*=\s*([0-9.]+)f", 10.0)
        shape_m = re.search(r"shapeType\s*=\s*ParticleSystemShapeType\.(\w+)", block)
        shape = shape_m.group(1) if shape_m else "Box"
        scale_m = re.search(r"scale\s*=\s*new Vector3\s*\(([^)]*)\)", block)
        box = parse_vec(scale_m.group(1), 3) if scale_m else [12.69, 7.83, 8.88]
        mat_m = re.search(r"sharedMaterial\s*=\s*(\w+_Of_Eight)", block)
        mat_idx = UNITY_MAT_TO_IDX.get(mat_m.group(1), idx) if mat_m else idx

        # 颜色渐变：按出现的顺序取 ColorKey / AlphaKey
        ckeys = [(m.group(1), float(m.group(2))) for m in re.finditer(
            r"new GradientColorKey\s*\(\s*Color\.(\w+)\s*,\s*([0-9.]+)f\s*\)", block)]
        akeys = [(float(m.group(1)), float(m.group(2))) for m in re.finditer(
            r"new GradientAlphaKey\s*\(\s*([0-9.]+)f\s*,\s*([0-9.]+)f\s*\)", block)]
        color_map = {"white": (1, 1, 1), "black": (0, 0, 0), "red": (1, 0, 0), "green": (0, 1, 0),
                     "blue": (0, 0, 1), "yellow": (1, 1, 0), "cyan": (0, 1, 1), "magenta": (1, 0, 1)}
        ctable = [(t, color_map.get(name, (1, 1, 1))) for name, t in ckeys] or [(0.0, (1, 1, 1)), (1.0, (1, 1, 1))]
        atable = [(t, a) for a, t in akeys] or [(0.0, 1.0), (1.0, 1.0)]
        cols = []
        for i in range(KEYS):
            tt = i / (KEYS - 1)
            rgb = [255, 255, 255]
            for j in range(len(ctable) - 1):
                t0, c0 = ctable[j]
                t1, c1 = ctable[j + 1]
                if t0 <= tt <= t1:
                    f = 0.0 if t1 == t0 else (tt - t0) / (t1 - t0)
                    rgb = [int(255 * lerp(c0[k], c1[k], f)) for k in range(3)]
                    break
            a = 1.0
            for j in range(len(atable) - 1):
                t0, a0 = atable[j]
                t1, a1 = atable[j + 1]
                if t0 <= tt <= t1:
                    f = 0.0 if t1 == t0 else (tt - t0) / (t1 - t0)
                    a = lerp(a0, a1, f)
                    break
            cols.append([rgb[0], rgb[1], rgb[2], int(round(clamp(a, 0, 1) * 255))])

        tex_path = mat_tex.get(mat_idx) or mat_tex.get(idx)
        if tex_path and tex_path.exists():
            img = Image.open(tex_path)
            tex_id = tex_store.add_image(f"unity/particle_{idx}", img)
            rec = tex_store.ids[tex_id]
            tex_w, tex_h = rec["w"], rec["h"]
        else:
            tex_id = shared_tex["dot"]
            tex_w = tex_h = 64

        # 世界换算：Unity 1 unit ≈ 0.19m（12.69 盒宽 ≈ 2.4m）
        k = 0.19
        size_avg = (size_min + size_max) / 2.0
        aspect = tex_w / max(tex_h, 1)
        w0 = max(0.06, size_avg * k * 1.25)
        h0 = w0 / max(aspect, 0.01)
        scl = [[w0 * (0.85 + 0.3 * i / (KEYS - 1)), h0 * (0.85 + 0.3 * i / (KEYS - 1))] for i in range(KEYS)]

        speed_avg = (speed_min + speed_max) / 2.0
        # Box 发射在屏幕上是四散漂浮；Cone 发射向上
        if shape == "Cone":
            vx, vy = 0.0, speed_avg * k
        else:
            vx, vy = speed_avg * k, speed_avg * k * 0.3
        pos = [[vx * (i / (KEYS - 1)) * lifetime, vy * (i / (KEYS - 1)) * lifetime, 0.0] for i in range(KEYS)]
        # 轻微上升漂移，避免所有粒子停在原点
        for i in range(KEYS):
            pos[i][1] += 0.35 * (i / (KEYS - 1))

        count = max(4, min(48, max_particles))
        interval = lifetime / count
        zh, en = UNITY_NAMES[idx]
        effects.append({
            "key": f"unity:particle_system_unity/{idx:02d}",
            "name": f"Particle {idx:02d}",
            "source": SRC_UNITY,
            "dur": round(lifetime, 4),
            "accent": accent_from_cols(cols),
            "zh": zh,
            "en": en,
            "layers": [{
                "name": f"System {idx:02d}",
                "tex": tex_id,
                "uv": [0.0, 0.0, 1.0, 1.0],
                "p0": pos[0],
                "p1": pos[-1],
                "s0": scl[0],
                "s1": scl[-1],
                "rot0": 0.0,
                "rot1": 360.0 if idx in (3, 4, 5, 6) else 0.0,
                "c0": cols[0],
                "c1": cols[-1],
                "count": count,
                "life": round(lifetime, 4),
                "offset": 0.0,
                "interval": round(interval, 5),
                "fade_in": 0.0,
                "fade_out": 0.0,
                "add": idx not in (0, 5),
                "track": 1,
                "pos": world_curve(pos),
                "scl": scl_curve(scl),
                "rot": rot_curve([360.0 * (i / (KEYS - 1)) if idx in (3, 4, 5, 6) else 0.0 for i in range(KEYS)]),
                "col": cols,
            }],
        })
    return effects


# ─────────────────────────── UE5 Niagara .dfs ───────────────────────────

UE_NAMES = {
    "NS_ToonHitSpark": ("卡通命中火花", "Toon Hit Spark"),
    "NS_DreamFXGpuSmoke": ("显卡烟尘", "GPU Smoke"),
    "NS_DreamFXModules": ("模块光环", "Module Motes"),
    "NS_DreamFXPhase1": ("初阶星火", "Phase One Sparks"),
    "NS_DreamFXDynamicMesh": ("动态网格流", "Dynamic Mesh Fan"),
    "NS_CheatSheetSparks": ("速查火花", "CheatSheet Sparks"),
}


def strip_comments(src: str) -> str:
    # 去掉 // 行注释（hlsl 小块里也不含 //；保留换行）
    return re.sub(r"//[^\n]*", "", src)


def parse_ue_properties(src: str):
    props = {}
    m = re.search(r"Properties\s*=\s*\{", src)
    if not m:
        return props
    rest = src[m.end():]
    # Properties 块里可能有 Group(...) { ... } 嵌套，取到第一个 Emitter / 其它顶层块为止
    end = len(rest)
    for pat in (r"\n\s*Emitter\s+\w+\s*\{", r"\n\s*DynamicMesh", r"\n\s*Renderers", r"\n\s*Scalability"):
        mm = re.search(pat, rest)
        if mm and mm.start() < end:
            end = mm.start()
    body = rest[:end]
    for line in body.splitlines():
        line = line.strip()
        mm = re.match(r"(int|float|Color|Vector\d?|bool)\s+(\w+)\s*=\s*([^;\[]+)", line)
        if mm:
            props[mm.group(2)] = mm.group(3).strip()
    return props


def ue_eval(expr: str, props: dict) -> float:
    if expr is None:
        return 0.0
    e = expr.strip()
    m = re.search(r"User\.(\w+)", e)

    def repl(mm):
        v = props.get(mm.group(1), "0")
        vs = re.sub(r"[^0-9.\-+*/\s]", "", v) or "0"
        return f"({vs})"

    if m:
        e = re.sub(r"User\.(\w+)", repl, e)
    # 去掉其它标识符（RandomRangeFloat / Minimum 等）
    nums = re.findall(r"-?\d+(?:\.\d+)?", e)
    if not nums:
        return 0.0
    try:
        # 只允许四则运算与数字
        safe = re.sub(r"[^0-9+\-*/().\s]", "", e)
        return float(eval(safe, {"__builtins__": {}}, {}))
    except Exception:
        return float(nums[0])


def parse_ue_color(expr: str, props: dict):
    m = re.search(r"User\.(\w+)", expr)
    if m:
        expr = props.get(m.group(1), expr)
    if isinstance(expr, str) and expr.startswith("("):
        vals = parse_vec(expr, 4)
        if len(vals) < 4:
            vals += [1.0] * (4 - len(vals))
        return vals[:4]
    return [1.0, 1.0, 1.0, 1.0]


def parse_ue_curves(src: str):
    """返回所有 curve { t -> v; } 中第一张表；值域归一化到最大 1。"""
    m = re.search(r"FloatCurve\s*=\s*curve\s*\{(.*?)\}", src, re.S)
    if not m:
        return None
    pts = [(float(a), float(b)) for a, b in re.findall(r"([0-9.]+)\s*->\s*([0-9.]+)", m.group(1))]
    if not pts:
        return None
    pts.sort()
    mx = max(v for _, v in pts) or 1.0
    return sample_curve_table([(t, v / mx) for t, v in pts])


def parse_ue_dfs(path: Path, tex_store: TexStore, shared_tex: dict):
    raw = path.read_text(encoding="utf-8", errors="ignore")
    src = strip_comments(raw)
    name_m = re.search(r'System\(Name="([^"]+)"', src)
    sys_name = name_m.group(1).split("/")[-1] if name_m else path.stem
    props = parse_ue_properties(src)
    emitters = []
    # Emitter <Name> { ... 到下一个顶层 Emitter 或文件末尾
    marks = [(m.start(), m.group(1)) for m in re.finditer(r"(?m)^\s{0,4}Emitter\s+(\w+)\s*\{", src)]
    for k, (pos, ename) in enumerate(marks):
        end = marks[k + 1][0] if k + 1 < len(marks) else len(src)
        emitters.append((ename, src[pos:end]))
    if not emitters:
        return None

    # 系统级纹理选择（Niagara 示例源没有绑定贴图 → 按系统类型给通用贴图）
    tex_key = "dot"
    if "Spark" in sys_name or "CheatSheet" in sys_name:
        tex_key = "spark"
    elif "Smoke" in sys_name or "smoke" in sys_name:
        tex_key = "smoke"
    elif "DynamicMesh" in sys_name:
        tex_key = "ring"
    tex_id = shared_tex[tex_key]
    rec_tex = tex_store.ids[tex_id]
    tex_w, tex_h = rec_tex["w"], rec_tex["h"]
    accent = None
    layers = []
    for li, (ename, block) in enumerate(emitters):
        loop_once = "LoopBehavior = Once" in block or "LifeCycleMode = Self" in block and "Once" in block
        # 寿命
        life = 1.0
        m = re.search(r"Lifetime\s*=\s*([^;\n,]+)", block)
        if m:
            life = ue_eval(m.group(1), props)
        else:
            mmin = re.search(r"LifetimeMin\s*=\s*([^;\n,]+)", block)
            mmax = re.search(r"LifetimeMax\s*=\s*([^;\n,]+)", block)
            if mmin and mmax:
                life = (ue_eval(mmin.group(1), props) + ue_eval(mmax.group(1), props)) / 2.0
        life = clamp(life, 0.08, 8.0)

        # 数量 / 速率
        count = None
        m = re.search(r"SpawnBurst_Instantaneous\((.*?)\)", block, re.S)
        if m:
            mc = re.search(r"SpawnCount\s*=\s*([^,\n)]+)", m.group(1))
            if mc:
                count = int(round(ue_eval(mc.group(1), props)))
        mrate = re.search(r"SpawnRate\s*=\s*([^,\n)]+)", block)
        if mrate:
            rate = ue_eval(mrate.group(1), props)
            count = int(round(rate * life))
            loop_once = False
        if count is None:
            count = 24
        count = max(2, min(48, count))

        # 尺寸（UE cm → m：×0.01，再放大一点让它在舞台里可见 ×2.5）
        size = 5.0
        m = re.search(r"UniformSpriteSize\s*=\s*([^,\n)]+)", block)
        if m:
            size = ue_eval(m.group(1), props)
        else:
            mmin = re.search(r"UniformSpriteSizeMin\s*=\s*([^,\n)]+)", block)
            mmax = re.search(r"UniformSpriteSizeMax\s*=\s*([^,\n)]+)", block)
            if mmin and mmax:
                size = (ue_eval(mmin.group(1), props) + ue_eval(mmax.group(1), props)) / 2.0
        size = clamp(size, 1.0, 40.0)
        base_w = size * 0.025
        aspect = tex_w / max(tex_h, 1)
        if tex_key == "spark":
            base_w *= 0.55
        base_h = base_w / max(aspect, 0.01)

        curve = parse_ue_curves(block) or [1.0] * KEYS
        scl = [[base_w * curve[i], base_h * curve[i]] for i in range(KEYS)]

        # 初速度 / 重力 / 阻力
        cone_angle = 45.0
        m = re.search(r"ConeAngle\s*=\s*([^,\n)]+)", block)
        if m:
            cone_angle = ue_eval(m.group(1), props)
        speed = 200.0
        m = re.search(r"VelocityStrength\s*=\s*([^,)\n]+)", block, re.S)
        if m:
            speed = ue_eval(m.group(1), props)
        gx, gy, gz = 0.0, 0.0, 0.0
        m = re.search(r"Gravity\s*=\s*\(([^)]+)\)", block)
        if m:
            gv = parse_vec(m.group(1), 3)
            gx, gy, gz = gv[0] * 0.01, gv[1] * 0.01, gv[2] * 0.01
        drag = 0.0
        m = re.search(r"Drag\s*=\s*([^,\n)]+)", block)
        if m:
            drag = ue_eval(m.group(1), props)

        speed_m = speed * 0.01 * 0.75
        ang = math.radians(max(5.0, min(85.0, cone_angle)))
        v_horiz = speed_m * math.cos(ang) * 0.4
        v_vert = speed_m * math.sin(ang) * 0.9 + 0.5
        pos = []
        for i in range(KEYS):
            a = i / (KEYS - 1)
            tt = a * life
            # 简化阻力：e^{-drag * t} 积分近似
            if drag > 0.01:
                decay = (1.0 - math.exp(-drag * tt)) / drag
            else:
                decay = tt
            pos.append([
                v_horiz * decay,
                v_vert * decay + 0.5 * gy * tt * tt,
                v_horiz * decay * 0.35,
            ])
        # 让烟往上飘一点
        if "Smoke" in sys_name:
            for i in range(KEYS):
                pos[i][1] += 0.4 * (i / (KEYS - 1))

        # 颜色
        col = [1.0, 1.0, 1.0, 1.0]
        m = re.search(r"ColorMinimum\s*=\s*([^,\n)]+|User\.\w+)", block)
        m2 = re.search(r"ColorMaximum\s*=\s*([^,\n)]+|User\.\w+)", block)
        if m and m2:
            c1 = parse_ue_color(m.group(1), props)
            c2 = parse_ue_color(m2.group(1), props)
            col = [lerp(c1[k], c2[k], 0.6) for k in range(4)]
        else:
            mc = re.search(r"\bColor\s*=\s*(\([^)]+\)|User\.\w+)", block)
            if mc:
                col = parse_ue_color(mc.group(1), props)
            mh = re.search(r"Color\s+Particles\.Color\s*=\s*hlsl\s*\{(.*?)\}", block, re.S)
            if mh:
                mu = re.search(r"User\.(\w+)", mh.group(1))
                if mu:
                    col = parse_ue_color("User." + mu.group(1), props)
        # HLSL 颜色里 saturate(1.0 - NormalizedAge) → alpha 线性淡出
        fade = 1.0
        if "saturate(1.0 - Particles.NormalizedAge)" in block or "saturate(1.0-Particles.NormalizedAge)" in block:
            fade = 0.0
        cols = []
        for i in range(KEYS):
            a01 = i / (KEYS - 1)
            alpha = col[3] * ((1.0 - a01) if fade == 0.0 else 1.0)
            if "Smoke" in sys_name:
                alpha = col[3] * clamp(1.0 - abs(a01 - 0.4) * 1.4, 0.0, 1.0)
            cols.append(rgb_to_u8(col[0], col[1], col[2], alpha))
        if accent is None:
            accent = accent_from_cols(cols)

        # 旋转：ToonSpin 模块给一点自转
        spin = 360.0 if "ToonSpin" in block else 0.0
        rotated = any(k in ename.lower() or k in sys_name for k in ())  # 占位
        # 复用：根据系统决定是否贴地
        flat = tex_key == "ring" and "DynamicMesh" in sys_name
        if flat:
            count = 4
        interval = 0.0 if loop_once else life / count
        if loop_once and count > 4:
            interval = life * 0.08 / count

        layers.append({
            "name": ename,
            "tex": tex_id,
            "uv": [0.0, 0.0, 1.0, 1.0],
            "p0": pos[0],
            "p1": pos[-1],
            "s0": scl[0],
            "s1": scl[-1],
            "rot0": 0.0,
            "rot1": spin * life,
            "c0": cols[0],
            "c1": cols[-1],
            "count": count,
            "life": round(life, 4),
            "offset": 0.0,
            "interval": round(interval, 5),
            "fade_in": 0.0,
            "fade_out": 0.0,
            "add": tex_key in ("spark", "ring"),
            "track": 2 if flat else 1,
            "pos": world_curve(pos),
            "scl": scl_curve(scl),
            "rot": rot_curve([spin * life * (i / (KEYS - 1)) for i in range(KEYS)]),
            "col": cols,
        })

    dur = max((l["offset"] + (l["count"] - 1) * l["interval"] + l["life"]) for l in layers)
    # LoopBehavior Infinite 的连续发射层：循环周期 = life 更自然
    if any(l["interval"] > 0 for l in layers) and all(l["offset"] == 0 for l in layers):
        dur = max(l["life"] for l in layers)
    zh, en = UE_NAMES.get(sys_name, (sys_name, sys_name))
    return {
        "key": f"ue:dreamfx/{sys_name}",
        "name": sys_name,
        "source": SRC_UE,
        "dur": round(max(0.15, dur), 4),
        "accent": accent or [255, 255, 255],
        "zh": zh,
        "en": en,
        "layers": layers,
    }


# ─────────────────────────── 主流程 ───────────────────────────

def main():
    lib_path = VFX_DIR / "library.json"
    bin_path = VFX_DIR / "sheets.bin"
    lib = json.loads(lib_path.read_text(encoding="utf-8"))
    old_bin = bin_path.read_bytes()

    BACKUP_DIR.mkdir(parents=True, exist_ok=True)
    if not (BACKUP_DIR / "library.json").exists():
        shutil.copy2(lib_path, BACKUP_DIR / "library.json")
        shutil.copy2(bin_path, BACKUP_DIR / "sheets.bin")

    kept_tex = [t for t in lib["textures"] if not t["id"].startswith(TEX_PREFIXES)]
    kept_fx = [e for e in lib["effects"] if not e["key"].startswith(EFFECT_PREFIXES)]
    kept_ids = {t["id"] for t in kept_tex}
    for e in kept_fx:
        if "sheet" in e and e["sheet"]["tex"] not in kept_ids:
            raise SystemExit(f"missing texture {e['sheet']['tex']}")

    out = bytearray()
    new_tex = []
    for t in kept_tex:
        chunk = old_bin[t["off"]: t["off"] + t["len"]]
        if len(chunk) != t["len"]:
            raise SystemExit(f"bad slice {t['id']}")
        nt = dict(t)
        nt["off"] = len(out)
        out.extend(chunk)
        new_tex.append(nt)
    # sheets.bin 重排后，旧贴图 offset 变了：先按 offset 映射回新位置
    old_off_to_new = {}
    for t_old, t_new in zip(kept_tex, new_tex):
        old_off_to_new[t_old["off"]] = t_new["off"]

    store = TexStore(out, new_tex)

    # 程序生成的通用贴图
    shared_tex = {
        "dot": store.add_image("godot/soft_dot", make_soft_dot(64)),
        "ring": store.add_image("godot/soft_ring", make_soft_ring(128)),
    }
    ue_dot = store.add_image("ue/soft_dot", make_soft_dot(64))
    ue_spark = store.add_image("ue/spark_streak", make_spark_streak(64, 128))
    ue_smoke = store.add_image("ue/smoke_puff", make_smoke_puff(128))
    ue_ring = store.add_image("ue/soft_ring", make_soft_ring(128))

    new_effects = []

    # 1) Godot
    godot_dir = GODOT_SRC / "effects"
    tex_files = {}
    if godot_dir.exists():
        for p in sorted(godot_dir.glob("*.tscn")):
            eff = parse_godot_scene(p, store, shared_tex, tex_files)
            if not eff:
                continue
            zh, en = GODOT_NAMES.get(p.stem, (p.stem, p.stem))
            eff["zh"], eff["en"] = zh, en
            new_effects.append(eff)

    # 2) Unity
    try:
        unity_fx = parse_unity_effects(store, shared_tex)
        new_effects.extend(unity_fx)
    except SystemExit as e:
        print("unity skipped:", e)

    # 3) UE
    ue_shared = {"dot": ue_dot, "spark": ue_spark, "smoke": ue_smoke, "ring": ue_ring}
    ue_paths = []
    if UE_SRC.exists():
        ue_paths += sorted((UE_SRC / "Samples").glob("*.dfs"))
        ue_paths += [UE_SRC / "CheatSheet" / "NS_CheatSheetSparks.dfs"]
    for p in ue_paths:
        if not p.exists():
            continue
        eff = parse_ue_dfs(p, store, ue_shared)
        if eff:
            new_effects.append(eff)

    # 名字唯一性 / 必填字段校验
    cn_idx = ["一", "二", "三", "四", "五", "六", "七", "八", "九", "十", "十一", "十二"]
    for e in new_effects:
        n = len(e["layers"])
        for i, l in enumerate(e["layers"]):
            if n == 1:
                l["zh"] = e["zh"]
                l["en"] = e["en"]
            else:
                l["zh"] = f"{e['zh']}·第{cn_idx[i % len(cn_idx)]}节"
                l["en"] = f"{e['en']} Part {i + 1}"
    all_fx = kept_fx + new_effects
    used_zh = {e.get("zh") or e.get("name") for e in kept_fx}
    used_en = {e.get("en") or e.get("name") for e in kept_fx}
    for e in new_effects:
        zh, en = e["zh"], e["en"]
        assert zh and all(not (c.isascii() and c.isalnum()) for c in zh), f"bad zh {zh}"
        assert en and all(c.isascii() for c in en) and any(c.isalpha() for c in en), f"bad en {en}"
        if zh in used_zh:
            zh = zh + "·二"
            e["zh"] = zh
        if en in used_en:
            en = en + " II"
            e["en"] = en
        used_zh.add(zh)
        used_en.add(en)
        assert e["layers"], e["key"]
        for l in e["layers"]:
            assert l["tex"] in store.ids, l["tex"]

    keys = [e["key"] for e in all_fx]
    assert len(keys) == len(set(keys)), "duplicate effect key"

    out_lib = {"version": lib.get("version", 1), "textures": store.list, "effects": all_fx}
    OUT_DIR.mkdir(parents=True, exist_ok=True)
    (OUT_DIR / "library.json").write_text(json.dumps(out_lib, ensure_ascii=False, separators=(",", ":")), encoding="utf-8")
    (OUT_DIR / "sheets.bin").write_bytes(bytes(store.buf))

    for name in ("library.json", "sheets.bin"):
        src = OUT_DIR / name
        dst = VFX_DIR / name
        tmp = dst.with_suffix(dst.suffix + ".tmp")
        shutil.copy2(src, tmp)
        os.replace(tmp, dst)

    by_src = {}
    for e in new_effects:
        by_src[e["source"]] = by_src.get(e["source"], 0) + 1
    print("engine effects added:", by_src)
    for e in new_effects:
        print(f"  [{e['source']}] {e['key']}  layers={len(e['layers'])} dur={e['dur']}")
    print(f"textures: {len(store.list)}  effects: {len(all_fx)}")
    print(f"library.json: {lib_path.stat().st_size} bytes  sheets.bin: {bin_path.stat().st_size} bytes")


if __name__ == "__main__":
    main()