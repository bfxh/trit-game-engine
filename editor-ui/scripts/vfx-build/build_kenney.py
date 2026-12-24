"""把 CC0 的 Kenney Particle Pack 转成「多层、可在主界面拆分」的粒子特效并写入特效库。

与 §62 的 16 帧烘焙序列帧不同：这里每套特效由 4–6 个独立图层组成（光效 / 粒子 / 法阵·贴地），
打开整套后按 Alt 分层、点层名孤立、按 S 或双击片段即可切开，保留完整整套、用时再拆。

- 原料：Kenney Particle Pack（CC0 1.0），`D:\\tmp\\vfx_dl\\kenney_pack\\PNG\\*.png`
  （zip：`https://opengameart.org/sites/default/files/kenney_particlePack.zip`）
- 处理：512×512 黑底灰度图 → 亮度转 alpha、白色 RGB、256×256，追加进 `sheets.bin`
- 基底：现有 library.json + sheets.bin，先移除旧的 `kenney:` 效果与 `kenney/` 贴图，脚本可重复运行
- 30 个配方 × 3 风格（写实 / 二次元 / 风格化）= 90 套，全部为多图层引擎式特效
"""
from __future__ import annotations

import io
import json
import math
import os
import shutil
import sys
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parents[2]
VFX_DIR = ROOT / "editor-app" / "assets" / "vfx"
SRC = Path(r"D:\tmp\vfx_dl\kenney_pack\PNG")
LICENSE = Path(r"D:\tmp\vfx_dl\kenney_pack\License.txt")
OUT_DIR = Path(r"D:\tmp\vfx_pack\kenney_out")
BACKUP_DIR = Path(r"D:\tmp\vfx_pack\pre_kenney_backup")
PNG_SIZE = 256
KEYS = 12

STYLES = [
    ("realistic", 4, "写实", "Realistic"),
    ("anime", 5, "二次元", "Anime"),
    ("stylized", 6, "风格化", "Stylized"),
]


def clamp(v, a, b):
    return max(a, min(b, v))


def mix(a, b, t):
    return a + (b - a) * t


def sat(rgb, f):
    """按亮度做饱和度缩放。"""
    r, g, b = rgb
    l = 0.299 * r + 0.587 * g + 0.114 * b
    return tuple(int(clamp(l + (c - l) * f, 0, 255)) for c in (r, g, b))


def heat(rgb, f):
    r, g, b = rgb
    return tuple(int(clamp(c * f, 0, 255)) for c in (r, g, b))


# ───────────────────────────── 贴图预处理 ─────────────────────────────


def prep_textures(out_bin: bytearray, textures: list, used: set[str]) -> dict[str, str]:
    ids = {}
    for path in sorted(SRC.glob("*.png")):
        name = path.stem
        if name not in used:
            continue
        im = Image.open(path).convert("RGB")
        lum = im.convert("L")
        # 亮度提升一点：Kenney 原图黑底 + 曝光型灰白粒子，直接当 alpha 会偏暗
        lut = [int(clamp(((i / 255.0) ** 0.85) * 1.18 * 255.0, 0, 255)) for i in range(256)]
        lum = lum.point(lut).resize((PNG_SIZE, PNG_SIZE), Image.Resampling.LANCZOS)
        rgba = Image.merge("RGBA", (Image.new("L", lum.size, 255),) * 3 + (lum,))
        buf = io.BytesIO()
        rgba.save(buf, format="PNG", optimize=True)
        data = buf.getvalue()
        tid = f"kenney/{name}"
        ids[name] = tid
        textures.append({
            "id": tid,
            "off": len(out_bin),
            "len": len(data),
            "w": PNG_SIZE,
            "h": PNG_SIZE,
            "nearest": False,
        })
        out_bin.extend(data)
    if len(ids) < len(used):
        missing = sorted(used - set(ids))
        raise SystemExit(f"missing Kenney textures: {missing}")
    return ids


# ───────────────────────────── 图层构造 ─────────────────────────────


class Pal:
    """一套风格下的贴图选择与配色。"""

    def __init__(self, style: str, main, hot, accent, smoke):
        self.style = style
        self.main = main
        self.hot = hot
        self.accent = accent
        self.smoke = smoke
        if style == "realistic":
            self.tex_flame = "flame_03"
            self.tex_fire = "fire_01"
            self.tex_smoke = "smoke_04"
            self.tex_spark = "spark_02"
            self.tex_star = "star_02"
            self.tex_ring = "circle_04"
            self.tex_gring = "circle_03"
            self.tex_magic = "magic_02"
            self.tex_symbol = "symbol_01"
            self.tex_twirl = "twirl_01"
            self.tex_slash = "slash_02"
            self.tex_slash2 = "slash_03"
            self.tex_trace = "trace_03"
            self.tex_bolt = ["trace_01", "trace_02", "trace_03"]
            self.tex_pillar = "light_02"
            self.tex_dirt = "dirt_02"
            self.tex_muzzle = "flare_01"
        elif style == "anime":
            self.tex_flame = "flame_05"
            self.tex_fire = "fire_02"
            self.tex_smoke = "smoke_07"
            self.tex_spark = "spark_05"
            self.tex_star = "star_06"
            self.tex_ring = "circle_02"
            self.tex_gring = "circle_05"
            self.tex_magic = "magic_01"
            self.tex_symbol = "magic_03"
            self.tex_twirl = "twirl_02"
            self.tex_slash = "slash_04"
            self.tex_slash2 = "slash_01"
            self.tex_trace = "trace_05"
            self.tex_bolt = ["trace_04", "trace_05", "trace_06"]
            self.tex_pillar = "light_01"
            self.tex_dirt = "dirt_01"
            self.tex_muzzle = "muzzle_05"
        else:
            self.tex_flame = "flame_06"
            self.tex_fire = "fire_02"
            self.tex_smoke = "smoke_09"
            self.tex_spark = "spark_06"
            self.tex_star = "star_03"
            self.tex_ring = "circle_01"
            self.tex_gring = "circle_04"
            self.tex_magic = "magic_04"
            self.tex_symbol = "symbol_02"
            self.tex_twirl = "twirl_03"
            self.tex_slash = "slash_01"
            self.tex_slash2 = "slash_04"
            self.tex_trace = "trace_06"
            self.tex_bolt = ["trace_07", "trace_04", "trace_05"]
            self.tex_pillar = "light_03"
            self.tex_dirt = "dirt_03"
            self.tex_muzzle = "muzzle_02"


def pair(v):
    if isinstance(v, (int, float)):
        return [float(v), float(v)]
    return [float(v[0]), float(v[1])]


def ease_curve(a, b, power=1.7, kind="out"):
    keys = []
    for i in range(KEYS):
        u = i / (KEYS - 1)
        if kind == "out":
            e = 1.0 - (1.0 - u) ** power
        elif kind == "in":
            e = u ** power
        elif kind == "inout":
            e = u * u * (3 - 2 * u)
        else:
            e = u
        keys.append(mix(a, b, e))
    return keys


def L(
    tex: str,
    zh: str,
    en: str,
    track: int,
    rgb,
    s0,
    s1,
    life: float,
    *,
    offset=0.0,
    interval=0.0,
    count=1,
    p0=(0.0, 0.0, 0.0),
    p1=(0.0, 0.0, 0.0),
    rot0=0.0,
    rot1=0.0,
    fade_in=0.05,
    fade_out=0.3,
    alpha=255,
    rgb2=None,
    ease=1.7,
    arc=(0.0, 0.0, 0.0),
    add=True,
    ring=None,
):
    s0p, s1p = pair(s0), pair(s1)
    sw = ease_curve(s0p[0], s1p[0], ease, "out")
    sh = ease_curve(s0p[1], s1p[1], ease, "out")
    pos = []
    for i in range(KEYS):
        u = i / (KEYS - 1)
        bump = math.sin(math.pi * u)
        pos.append([
            mix(p0[0], p1[0], u) + arc[0] * bump,
            mix(p0[1], p1[1], u) + arc[1] * bump,
            mix(p0[2], p1[2], u) + arc[2] * bump,
        ])
    rot = [mix(rot0, rot1, (i / (KEYS - 1)) ** 0.85) for i in range(KEYS)]
    r2 = rgb2 or rgb
    a1 = max(0, int(round(alpha * 0.12)))
    col = []
    for i in range(KEYS):
        u = i / (KEYS - 1)
        col.append([
            int(round(mix(rgb[0], r2[0], u))),
            int(round(mix(rgb[1], r2[1], u))),
            int(round(mix(rgb[2], r2[2], u))),
            int(round(mix(alpha, a1, u))),
        ])
    cl = clamp(fade_out, 0.0, life)
    return {
        "name": en,
        "zh": zh,
        "en": en,
        "track": track,
        "tex": tex,
        "uv": [0.0, 0.0, 1.0, 1.0],
        "p0": [float(v) for v in p0],
        "p1": [float(v) for v in p1],
        "s0": s0p,
        "s1": s1p,
        "rot0": float(rot0),
        "rot1": float(rot1),
        "c0": [int(rgb[0]), int(rgb[1]), int(rgb[2]), int(alpha)],
        "c1": [int(r2[0]), int(r2[1]), int(r2[2]), a1],
        "count": int(clamp(count, 1, 48)),
        "life": round(float(life), 4),
        "offset": round(float(offset), 4),
        "interval": round(float(interval), 4),
        "fade_in": round(float(clamp(fade_in, 0.0, life)), 4),
        "fade_out": round(cl, 4),
        "add": bool(add),
        "pos": pos,
        "scl": [[round(sw[i], 4), round(sh[i], 4)] for i in range(KEYS)],
        "rot": [round(r, 3) for r in rot],
        "col": col,
        **({"ring": ring} if ring else {}),
    }


def gring(inner=0.76, segs=56):
    return {"inner": inner, "segs": segs, "mode": 0}


# ───────────────────────────── 配方 ─────────────────────────────


def a_burst(P: Pal, dur: float, *, big=1.0, up=1.0, dry=False):
    sz = big
    return [
        L(P.tex_muzzle, "核心闪光", "Core Flash", 0, P.hot, 0.5 * sz, 2.4 * sz, 0.2,
          fade_out=0.18, alpha=255, ease=1.4),
        L(P.tex_flame, "焰心", "Flame Core", 0, P.main, 0.9 * sz, 2.1 * sz, 0.5,
          count=3, interval=0.05, p0=(0, 0, 0), p1=(0, 0.35, 0), rot0=-12, rot1=18,
          rgb2=P.accent, fade_out=0.3, alpha=235, add=True),
        L(P.tex_gring, "地面冲击环", "Ground Shock Ring", 2, P.main, 0.9 * sz, 4.6 * sz, 0.55,
          offset=0.02, rgb2=P.hot, fade_out=0.4, alpha=235, ease=2.1, ring=gring(0.76)),
        L(P.tex_spark, "爆散火星", "Burst Sparks", 1, P.hot, 0.16, 0.035, 0.8,
          count=18, interval=0.016, p0=(0, 0.08, 0), p1=(0, 0.55 * up, 0), arc=(0, 0.35 * up, 0),
          rot0=0, rot1=210, rgb2=P.accent, fade_in=0.02, fade_out=0.45, alpha=255),
        L(P.tex_smoke, "滚烟", "Smoke Plume", 1, P.smoke, 0.75 * sz, 2.7 * sz, 1.25,
          count=5, interval=0.05, p0=(0, 0.25, 0), p1=(0, 0.95 * up, 0), rot0=-8, rot1=42,
          fade_in=0.12, fade_out=0.65, alpha=120, add=False),
        L(P.tex_star, "余烬", "Embers", 1, P.accent, 0.11, 0.025, 1.05,
          offset=0.16, count=10, interval=0.06, p0=(0, 0.2, 0), p1=(0, 1.45 * up, 0),
          arc=(0, 0.18, 0), rot0=0, rot1=160, rgb2=P.main, fade_in=0.05, fade_out=0.55, alpha=215),
    ]


def a_shock(P: Pal, dur: float, *, big=1.0):
    sz = big
    return [
        L(P.tex_muzzle, "中心爆闪", "Core Flash", 0, P.hot, 0.5 * sz, 2.1 * sz, 0.18,
          fade_out=0.16, alpha=255, ease=1.4),
        L(P.tex_ring, "环形光波", "Ring Wave", 0, P.main, 0.8 * sz, 3.8 * sz, 0.42,
          rgb2=P.hot, fade_out=0.32, alpha=220, ease=2.4),
        L(P.tex_gring, "地面扩散环", "Ground Ring", 2, P.main, 1.0 * sz, 5.4 * sz, 0.68,
          offset=0.02, rgb2=P.hot, fade_out=0.5, alpha=245, ease=2.4, ring=gring(0.8)),
        L(P.tex_smoke, "环状尘烟", "Ring Dust", 1, P.smoke, 0.55 * sz, 2.8 * sz, 1.15,
          count=6, interval=0.03, p0=(0, 0.15, 0), p1=(0, 0.6, 0), rot0=-15, rot1=55,
          fade_in=0.1, fade_out=0.6, alpha=115, add=False),
        L(P.tex_spark, "飞散火花", "Flying Sparks", 1, P.accent, 0.14, 0.03, 0.72,
          count=14, interval=0.014, p0=(0, 0.05, 0), p1=(0, 0.5, 0), arc=(0, 0.28, 0),
          rot0=0, rot1=180, rgb2=P.hot, fade_in=0.02, fade_out=0.4, alpha=255),
        L(P.tex_star, "细碎星芒", "Star Glints", 0, P.hot, 0.24, 0.04, 0.5,
          offset=0.04, count=5, interval=0.035, rot0=0, rot1=90, rgb2=P.main,
          fade_out=0.35, alpha=210),
    ]


def a_magic(P: Pal, dur: float, *, big=1.0, inner=0.06, spin=60.0):
    sz = big
    hold = dur * 0.82
    return [
        L(P.tex_magic, "地面法阵", "Magic Circle", 2, P.main, 0.8 * sz, 3.8 * sz, hold,
          rot0=0, rot1=spin, rgb2=P.hot, fade_in=0.12, fade_out=hold * 0.5, alpha=235,
          ease=2.2, ring=gring(inner, 72)),
        L(P.tex_symbol, "内圈符印", "Inner Sigil", 2, P.hot, 0.4 * sz, 2.3 * sz, hold * 0.85,
          offset=0.08, rot0=40, rot1=-30, rgb2=P.accent, fade_in=0.1, fade_out=hold * 0.45,
          alpha=220, ease=2.0, ring=gring(0.3, 64)),
        L(P.tex_twirl, "旋升光涡", "Rising Swirl", 0, P.accent, 1.0 * sz, 3.0 * sz, hold * 0.9,
          offset=0.05, count=2, interval=0.16, rot0=-40, rot1=150, rgb2=P.main,
          fade_in=0.14, fade_out=hold * 0.4, alpha=175),
        L(P.tex_star, "升腾星屑", "Ascending Stars", 1, P.hot, 0.18, 0.055, 1.1,
          count=12, interval=0.075, p0=(0, 0.08, 0), p1=(0, 1.85, 0), arc=(0, 0.22, 0),
          rot0=0, rot1=180, rgb2=P.accent, fade_in=0.08, fade_out=0.55, alpha=230),
        L(P.tex_ring, "呼吸光环", "Breathing Halo", 0, P.main, 1.3 * sz, 2.1 * sz, hold,
          count=3, interval=0.24, rgb2=P.hot, fade_in=0.18, fade_out=hold * 0.4, alpha=125),
        L(P.tex_spark, "法阵火花", "Circle Sparks", 1, P.accent, 0.12, 0.022, 0.8,
          offset=0.02, count=10, interval=0.05, p0=(0, 0.08, 0), p1=(0, 0.75, 0), arc=(0, 0.2, 0),
          rot0=0, rot1=120, rgb2=P.hot, fade_in=0.03, fade_out=0.45, alpha=220),
    ]


def a_star(P: Pal, dur: float, *, big=1.0, up=1.0):
    sz = big
    return [
        L(P.tex_muzzle, "星核爆闪", "Star Flash", 0, P.hot, 0.45 * sz, 2.2 * sz, 0.2,
          fade_out=0.18, alpha=255, ease=1.4),
        L(P.tex_star, "星芒主体", "Main Star", 0, P.hot, 0.6 * sz, 2.7 * sz, 0.48,
          rot0=0, rot1=60, rgb2=P.main, fade_out=0.36, alpha=250, ease=2.0),
        L(P.tex_ring, "扩散星环", "Star Ring", 0, P.main, 0.8 * sz, 4.0 * sz, 0.52,
          rgb2=P.accent, fade_out=0.4, alpha=210, ease=2.3),
        L(P.tex_star, "散落星子", "Scattered Stars", 1, P.main, 0.28, 0.05, 0.9,
          count=14, interval=0.024, p0=(0, 0.1, 0), p1=(0, 0.9 * up, 0), arc=(0, 0.3, 0),
          rot0=0, rot1=240, rgb2=P.hot, fade_in=0.03, fade_out=0.5, alpha=240),
        L(P.tex_spark, "闪烁火花", "Twinkle Sparks", 1, P.accent, 0.12, 0.02, 0.62,
          count=16, interval=0.011, p0=(0, 0.05, 0), p1=(0, 0.55 * up, 0), arc=(0, 0.2, 0),
          rot0=0, rot1=180, rgb2=P.hot, fade_in=0.02, fade_out=0.42, alpha=255),
        L(P.tex_smoke, "轻薄光烟", "Light Haze", 1, P.smoke, 0.85 * sz, 2.4 * sz, 1.2,
          count=4, interval=0.06, p0=(0, 0.2, 0), p1=(0, 0.85 * up, 0), rot0=0, rot1=30,
          fade_in=0.15, fade_out=0.6, alpha=78, add=False),
    ]


def a_converge(P: Pal, dur: float, *, big=1.0):
    sz = big
    return [
        L(P.tex_twirl, "向内漩涡", "Inward Swirl", 0, P.main, 2.4 * sz, 0.45 * sz, 0.9,
          count=3, interval=0.1, rot0=-120, rot1=220, rgb2=P.accent,
          fade_in=0.12, fade_out=0.25, alpha=190, ease=0.8),
        L(P.tex_spark, "聚拢光点", "Gathering Motes", 1, P.accent, 0.18, 0.035, 0.55,
          count=18, interval=0.022, p0=(0, 0.75, 0), p1=(0, 0.05, 0), rot0=0, rot1=160,
          rgb2=P.hot, fade_in=0.08, fade_out=0.08, alpha=245),
        L(P.tex_star, "内吸星屑", "Drawn Stars", 1, P.hot, 0.24, 0.05, 0.75,
          count=10, interval=0.04, p0=(0, 1.0, 0), p1=(0, 0.05, 0), rot0=0, rot1=120,
          rgb2=P.main, fade_in=0.1, fade_out=0.1, alpha=220),
        L(P.tex_muzzle, "汇聚爆闪", "Convergence Flash", 0, P.hot, 0.4 * sz, 2.5 * sz, 0.24,
          offset=0.52, fade_out=0.2, alpha=255, ease=1.4),
        L(P.tex_gring, "释放冲击环", "Release Ring", 2, P.main, 0.9 * sz, 4.8 * sz, 0.6,
          offset=0.55, rgb2=P.hot, fade_out=0.45, alpha=240, ease=2.3, ring=gring(0.78)),
        L(P.tex_flame, "释放焰心", "Release Flame", 0, P.main, 0.7 * sz, 2.0 * sz, 0.48,
          offset=0.54, count=2, interval=0.05, rgb2=P.accent, fade_out=0.32, alpha=210),
    ]


def a_slash(P: Pal, dur: float, *, big=1.0):
    sz = big
    return [
        L(P.tex_slash, "主斩击", "Main Slash", 0, P.hot, 0.5 * sz, 3.3 * sz, 0.23,
          rot0=-28, rot1=14, rgb2=P.main, fade_in=0.01, fade_out=0.18, alpha=255, ease=2.2),
        L(P.tex_slash2, "回旋副斩", "Cross Slash", 0, P.accent, 0.55 * sz, 2.7 * sz, 0.26,
          offset=0.05, rot0=160, rot1=204, rgb2=P.hot, fade_in=0.01, fade_out=0.2, alpha=225, ease=2.2),
        L(P.tex_trace, "拖尾残影", "Motion Trail", 0, P.main, 1.2 * sz, 3.5 * sz, 0.4,
          offset=0.02, rgb2=P.accent, fade_in=0.02, fade_out=0.32, alpha=180, ease=2.0),
        L(P.tex_muzzle, "命中闪点", "Impact Flash", 0, P.hot, 0.4 * sz, 1.9 * sz, 0.18,
          offset=0.06, fade_out=0.16, alpha=255, ease=1.4),
        L(P.tex_spark, "切割火花", "Cutting Sparks", 1, P.hot, 0.14, 0.03, 0.62,
          count=14, interval=0.012, p0=(0, 0, 0), p1=(0, 0.35, 0), arc=(0, 0.32, 0),
          rot0=0, rot1=200, rgb2=P.accent, fade_in=0.02, fade_out=0.4, alpha=250),
        L(P.tex_smoke, "刀风烟痕", "Slash Haze", 1, P.smoke, 0.5 * sz, 1.8 * sz, 0.9,
          offset=0.08, count=3, interval=0.03, rot0=0, rot1=25, fade_in=0.1, fade_out=0.5,
          alpha=85, add=False),
    ]


def a_dust(P: Pal, dur: float, *, big=1.0):
    sz = big
    return [
        L(P.tex_muzzle, "中心闷闪", "Core Flash", 0, P.hot, 0.4 * sz, 1.7 * sz, 0.16,
          fade_out=0.14, alpha=220, ease=1.4),
        L(P.tex_gring, "地面震波", "Ground Shock", 2, P.main, 0.8 * sz, 4.4 * sz, 0.6,
          offset=0.02, rgb2=P.hot, fade_out=0.48, alpha=235, ease=2.3, ring=gring(0.78)),
        L(P.tex_smoke, "翻卷尘云", "Rolling Dust", 1, P.smoke, 0.7 * sz, 3.2 * sz, 1.6,
          count=8, interval=0.035, p0=(0, 0.15, 0), p1=(0, 0.85, 0), rot0=-10, rot1=50,
          fade_in=0.1, fade_out=0.75, alpha=150, add=False),
        L(P.tex_dirt, "飞溅碎屑", "Flying Debris", 1, P.main, 0.2, 0.06, 0.82,
          count=12, interval=0.018, p0=(0, 0.1, 0), p1=(0, 0.42, 0), arc=(0, 0.48, 0),
          rot0=0, rot1=220, rgb2=P.smoke, fade_in=0.02, fade_out=0.45, alpha=235, add=False),
        L(P.tex_spark, "迸射火星", "Flying Sparks", 1, P.accent, 0.11, 0.02, 0.58,
          count=10, interval=0.014, p0=(0, 0.05, 0), p1=(0, 0.55, 0), arc=(0, 0.32, 0),
          rot0=0, rot1=160, rgb2=P.hot, fade_in=0.02, fade_out=0.4, alpha=240),
    ]


def a_blessing(P: Pal, dur: float, *, big=1.0):
    sz = big
    hold = dur * 0.85
    return [
        L(P.tex_pillar, "光柱", "Light Pillar", 0, P.main, [0.7 * sz, 2.4 * sz], [1.15 * sz, 3.3 * sz], hold,
          count=2, interval=0.12, rgb2=P.hot, fade_in=0.16, fade_out=hold * 0.45, alpha=170),
        L(P.tex_magic, "地面圣环", "Holy Halo", 2, P.main, 1.0 * sz, 2.9 * sz, hold,
          rot0=0, rot1=45, rgb2=P.hot, fade_in=0.12, fade_out=hold * 0.45, alpha=225,
          ease=2.2, ring=gring(0.42, 64)),
        L(P.tex_twirl, "环绕光带", "Orbit Ribbon", 0, P.accent, 0.8 * sz, 2.3 * sz, hold * 0.9,
          offset=0.05, rot0=-60, rot1=180, rgb2=P.main, fade_in=0.15, fade_out=hold * 0.4, alpha=160),
        L(P.tex_star, "升腾光屑", "Rising Motes", 1, P.hot, 0.2, 0.055, 1.15,
          count=12, interval=0.07, p0=(0, 0.05, 0), p1=(0, 1.9, 0), arc=(0, 0.15, 0),
          rot0=0, rot1=120, rgb2=P.accent, fade_in=0.08, fade_out=0.58, alpha=235),
        L(P.tex_spark, "细碎圣光", "Holy Sparks", 1, P.hot, 0.1, 0.022, 0.72,
          offset=0.03, count=10, interval=0.06, p0=(0, 0.1, 0), p1=(0, 1.3, 0),
          rot0=0, rot1=90, rgb2=P.main, fade_in=0.04, fade_out=0.45, alpha=225),
        L(P.tex_ring, "柔光环", "Soft Halo", 0, P.main, 1.25 * sz, 1.9 * sz, hold,
          count=2, interval=0.28, rgb2=P.hot, fade_in=0.2, fade_out=hold * 0.4, alpha=105),
    ]


def a_arc(P: Pal, dur: float, *, big=1.0):
    sz = big
    t0, t1, t2 = P.tex_bolt
    return [
        L(t0, "主雷击", "Main Bolt", 0, P.hot, 0.8 * sz, 2.5 * sz, 0.24,
          count=2, interval=0.07, rot0=-8, rot1=14, rgb2=P.main, fade_in=0.01, fade_out=0.2, alpha=255, ease=1.9),
        L(t1, "分叉电弧", "Branch Arc", 0, P.main, 0.75 * sz, 2.9 * sz, 0.3,
          offset=0.05, rot0=82, rot1=102, rgb2=P.hot, fade_in=0.01, fade_out=0.24, alpha=225, ease=1.9),
        L(t2, "回弹弧光", "Rebound Arc", 0, P.accent, 0.65 * sz, 2.7 * sz, 0.26,
          offset=0.1, rot0=-72, rot1=-52, rgb2=P.hot, fade_in=0.01, fade_out=0.22, alpha=215, ease=1.9),
        L(P.tex_gring, "地面电环", "Ground Discharge", 2, P.accent, 0.8 * sz, 4.2 * sz, 0.46,
          offset=0.03, rgb2=P.hot, fade_out=0.38, alpha=235, ease=2.3, ring=gring(0.78)),
        L(P.tex_spark, "电离火花", "Ion Sparks", 1, P.hot, 0.12, 0.022, 0.56,
          count=18, interval=0.01, p0=(0, 0.1, 0), p1=(0, 0.7, 0), arc=(0, 0.4, 0),
          rot0=0, rot1=180, rgb2=P.accent, fade_in=0.02, fade_out=0.4, alpha=255),
        L(P.tex_muzzle, "二次放电", "Second Flash", 0, P.hot, 0.4 * sz, 1.8 * sz, 0.17,
          offset=0.09, fade_out=0.15, alpha=235, ease=1.4),
    ]


def a_orbit(P: Pal, dur: float, *, big=1.0, inner=0.55, swirl_in=True):
    sz = big
    hold = dur * 0.85
    layers = [
        L(P.tex_ring, "外旋光环", "Outer Halo", 0, P.main, 1.0 * sz, 2.7 * sz, hold,
          count=2, interval=0.18, rot0=0, rot1=90, rgb2=P.hot, fade_in=0.14, fade_out=hold * 0.4, alpha=185),
        L(P.tex_magic, "地面星环", "Ground Star Ring", 2, P.accent, 1.2 * sz, 3.3 * sz, hold,
          rot0=0, rot1=-90, rgb2=P.main, fade_in=0.15, fade_out=hold * 0.45, alpha=215,
          ease=2.1, ring=gring(inner, 64)),
        L(P.tex_star, "环绕星子", "Orbiting Stars", 1, P.hot, 0.22, 0.06, 1.0,
          count=10, interval=0.07, p0=(0, 0.15, 0), p1=(0, 0.55, 0), arc=(0, 0.2, 0),
          rot0=0, rot1=200, rgb2=P.accent, fade_in=0.08, fade_out=0.5, alpha=235),
        L(P.tex_spark, "旋绕微粒", "Swirling Motes", 1, P.accent, 0.11, 0.02, 0.75,
          offset=0.03, count=14, interval=0.04, p0=(0, 0.1, 0), p1=(0, 0.85, 0), arc=(0, 0.18, 0),
          rot0=0, rot1=150, rgb2=P.hot, fade_in=0.04, fade_out=0.42, alpha=230),
        L(P.tex_pillar if P.style != "anime" else P.tex_ring, "柔和光幕", "Soft Veil", 0, P.hot, 1.0 * sz, 1.85 * sz, hold,
          count=1, rgb2=P.main, fade_in=0.2, fade_out=hold * 0.4, alpha=95),
    ]
    if swirl_in:
        layers.insert(2, L(P.tex_twirl, "内卷涡流", "Inner Swirl", 0, P.main, 1.5 * sz, 0.7 * sz, hold * 0.8,
                           offset=0.06, count=3, interval=0.1, rot0=0, rot1=240, rgb2=P.accent,
                           fade_in=0.14, fade_out=hold * 0.35, alpha=165, ease=0.9))
    return layers


def a_fall(P: Pal, dur: float, *, big=1.0):
    sz = big
    return [
        L(P.tex_star, "坠落星体", "Falling Stars", 1, P.hot, 0.3, 0.12, 1.15,
          count=18, interval=0.055, p0=(0, 2.4, 0), p1=(0, 0.15, 0), rot0=0, rot1=60,
          rgb2=P.main, fade_in=0.08, fade_out=0.35, alpha=245),
        L(P.tex_trace, "星尾拖光", "Star Trails", 0, P.main, 0.5, 0.16, 0.9,
          count=12, interval=0.08, p0=(0, 2.5, 0), p1=(0, 0.25, 0), rot0=0, rot1=0,
          rgb2=P.accent, fade_in=0.12, fade_out=0.3, alpha=165),
        L(P.tex_spark, "落地星屑", "Landing Sparks", 1, P.accent, 0.1, 0.02, 0.7,
          count=14, interval=0.06, p0=(0, 0.12, 0), p1=(0, 0.35, 0), arc=(0, 0.25, 0),
          rot0=0, rot1=180, rgb2=P.hot, fade_in=0.02, fade_out=0.45, alpha=225),
        L(P.tex_ring, "柔光星环", "Soft Star Halo", 0, P.main, 1.2 * sz, 3.0 * sz, dur * 0.9,
          count=1, rot0=0, rot1=30, rgb2=P.hot, fade_in=0.2, fade_out=dur * 0.4, alpha=115),
    ]


# ───────────────────────────── 30 个配方 ─────────────────────────────
# (中文, 英文, 配色, 时长, 构造器, 关键字参数)
FAM = {
    "fire": ((255, 126, 52), (255, 236, 190), (255, 78, 24), (146, 118, 102)),
    "shock": ((112, 196, 255), (242, 250, 255), (70, 130, 255), (132, 148, 166)),
    "arcane": ((122, 110, 255), (235, 226, 255), (90, 220, 255), (126, 122, 158)),
    "violet": ((178, 96, 255), (248, 226, 255), (255, 84, 206), (138, 120, 160)),
    "neon": ((255, 70, 110), (255, 238, 240), (60, 220, 255), (150, 128, 132)),
    "earth": ((226, 172, 112), (255, 240, 210), (255, 120, 46), (160, 140, 122)),
    "holy": ((255, 216, 118), (255, 252, 230), (255, 176, 58), (170, 156, 126)),
    "electric": ((88, 172, 255), (232, 246, 255), (162, 110, 255), (124, 140, 162)),
    "aurora": ((88, 236, 186), (228, 255, 244), (255, 120, 210), (122, 148, 142)),
    "ice": ((132, 220, 255), (244, 253, 255), (176, 150, 255), (142, 158, 178)),
    "shadow": ((98, 72, 166), (202, 180, 255), (255, 74, 160), (88, 82, 108)),
    "flame": ((255, 136, 48), (255, 242, 196), (255, 64, 32), (150, 116, 96)),
    "firefly": ((168, 255, 120), (250, 255, 220), (255, 218, 96), (126, 148, 118)),
    "teal": ((62, 232, 214), (228, 255, 250), (255, 206, 96), (118, 144, 144)),
    "ember": ((255, 112, 48), (255, 222, 168), (255, 70, 28), (128, 108, 96)),
    "storm": ((255, 224, 90), (255, 252, 230), (120, 196, 255), (142, 142, 138)),
    "solar": ((255, 196, 70), (255, 252, 224), (255, 100, 50), (162, 148, 120)),
    "moon": ((178, 206, 255), (244, 250, 255), (206, 164, 255), (136, 146, 168)),
    "starburst": ((130, 196, 255), (244, 250, 255), (255, 112, 200), (138, 144, 166)),
    "poison": ((138, 228, 74), (236, 255, 208), (186, 92, 255), (112, 138, 106)),
    "gold": ((255, 204, 76), (255, 252, 226), (255, 124, 40), (160, 144, 116)),
    "shatter": ((186, 204, 255), (250, 252, 255), (138, 112, 255), (136, 138, 158)),
    "prism": ((255, 96, 196), (236, 250, 255), (255, 214, 76), (146, 134, 156)),
    "ghost": ((116, 244, 214), (224, 255, 246), (150, 130, 255), (116, 142, 138)),
    "lime": ((156, 255, 88), (244, 255, 222), (66, 224, 255), (120, 148, 122)),
}

RECIPES = [
    ("炽焰爆裂", "Blazing Burst", "fire", 1.9, a_burst, {"big": 1.0}),
    ("环形冲击波", "Ring Shockwave", "shock", 1.8, a_shock, {"big": 1.0}),
    ("星火喷涌", "Spark Fountain", "holy", 2.1, a_star, {"big": 0.95, "up": 1.65}),
    ("法阵绽放", "Magic Circle Bloom", "arcane", 2.2, a_magic, {"big": 1.0, "inner": 0.05, "spin": 70}),
    ("能量汇聚", "Energy Convergence", "violet", 1.8, a_converge, {"big": 1.0}),
    ("弧光斩击", "Arc Slash", "neon", 1.4, a_slash, {"big": 1.0}),
    ("烟尘震爆", "Dust Blast", "earth", 2.0, a_dust, {"big": 1.0}),
    ("圣光洗礼", "Radiant Blessing", "holy", 2.2, a_blessing, {"big": 1.0}),
    ("电弧爆裂", "Arc Detonation", "electric", 1.5, a_arc, {"big": 1.0}),
    ("星雨飘落", "Star Shower", "shock", 2.4, a_fall, {"big": 1.0}),
    ("螺旋星云", "Spiral Nebula", "violet", 2.3, a_orbit, {"big": 1.0, "inner": 0.5, "swirl_in": True}),
    ("熔火喷发", "Molten Eruption", "flame", 2.2, a_burst, {"big": 1.12, "up": 1.3}),
    ("寒冰绽放", "Frost Bloom", "ice", 2.2, a_magic, {"big": 1.05, "inner": 0.12, "spin": 36}),
    ("暗影吞噬", "Shadow Devour", "shadow", 2.0, a_converge, {"big": 1.08}),
    ("极光漩涡", "Aurora Vortex", "aurora", 2.3, a_orbit, {"big": 1.05, "inner": 0.44, "swirl_in": True}),
    ("光柱降临", "Light Pillar", "holy", 2.2, a_blessing, {"big": 1.1}),
    ("火焰龙卷", "Flame Tornado", "flame", 2.3, a_orbit, {"big": 1.0, "inner": 0.6, "swirl_in": True}),
    ("流萤飞舞", "Firefly Dance", "firefly", 2.4, a_orbit, {"big": 0.9, "inner": 0.38, "swirl_in": False}),
    ("爆裂飞刃", "Burst Blades", "teal", 1.5, a_slash, {"big": 1.08}),
    ("余烬升腾", "Ember Rising", "ember", 2.2, a_star, {"big": 0.9, "up": 1.8}),
    ("雷霆万钧", "Thunder Strike", "storm", 1.5, a_arc, {"big": 1.05}),
    ("烈日耀斑", "Solar Flare", "solar", 1.9, a_star, {"big": 1.08, "up": 1.0}),
    ("月华环舞", "Moon Halo", "moon", 2.3, a_orbit, {"big": 1.0, "inner": 0.46, "swirl_in": False}),
    ("星环展开", "Star Halo", "starburst", 1.9, a_shock, {"big": 1.04}),
    ("毒雾蔓延", "Venom Spread", "poison", 2.1, a_dust, {"big": 1.06}),
    ("黄金迸发", "Golden Burst", "gold", 1.8, a_burst, {"big": 1.02}),
    ("碎裂冲击", "Shatter Impact", "shatter", 1.9, a_dust, {"big": 1.1}),
    ("幻彩棱镜", "Prism Flash", "prism", 2.2, a_magic, {"big": 1.02, "inner": 0.1, "spin": -54}),
    ("幽魂烛火", "Ghost Flame", "ghost", 2.0, a_burst, {"big": 0.9, "up": 1.45}),
    ("脉冲光环", "Pulse Ring", "lime", 1.8, a_shock, {"big": 0.96}),
]


def style_palette(style: str, fam):
    main, hot, accent, smoke = fam
    if style == "realistic":
        main = sat(main, 0.84)
        accent = sat(accent, 0.86)
        hot = heat(hot, 0.96)
    elif style == "anime":
        main = sat(main, 1.32)
        accent = sat(accent, 1.38)
        hot = heat(hot, 1.0)
    else:
        main = sat(main, 1.1)
        accent = sat(accent, 1.16)
    return Pal(style, main, hot, accent, smoke)


def apply_style(layers, style: str):
    """风格差异：写实更慢更厚烟、二次元更多星星火花、风格化更大更利落。"""
    for l in layers:
        tex = l["tex"]
        if style == "realistic":
            if tex.startswith("smoke"):
                l["scl"] = [[w * 1.18, h * 1.18] for w, h in l["scl"]]
                l["s1"] = [l["s1"][0] * 1.18, l["s1"][1] * 1.18]
                l["life"] = round(l["life"] * 1.1, 4)
                l["c0"][3] = min(255, int(l["c0"][3] * 1.12))
                l["col"][0][3] = l["c0"][3]
            if l["count"] > 1 and tex.startswith("spark"):
                l["count"] = max(6, int(l["count"] * 0.85))
        elif style == "anime":
            if l["count"] > 1:
                l["count"] = int(clamp(l["count"] * 1.32, 1, 48))
            l["scl"] = [[w * 1.04, h * 1.04] for w, h in l["scl"]]
            l["s1"] = [l["s1"][0] * 1.04, l["s1"][1] * 1.04]
        else:
            l["scl"] = [[w * 1.1, h * 1.1] for w, h in l["scl"]]
            l["s1"] = [l["s1"][0] * 1.1, l["s1"][1] * 1.1]
            l["rot0"] = round(l["rot0"] * 1.15, 3)
            l["rot1"] = round(l["rot1"] * 1.15, 3)


def main() -> None:
    lib_path = VFX_DIR / "library.json"
    bin_path = VFX_DIR / "sheets.bin"
    lib = json.loads(lib_path.read_text(encoding="utf-8"))
    old_bin = bin_path.read_bytes()

    if not BACKUP_DIR.exists():
        BACKUP_DIR.mkdir(parents=True, exist_ok=True)
        shutil.copy2(lib_path, BACKUP_DIR / "library.json")
        shutil.copy2(bin_path, BACKUP_DIR / "sheets.bin")

    kept_tex = [t for t in lib["textures"] if not t["id"].startswith("kenney/")]
    kept_fx = [e for e in lib["effects"] if not e["key"].startswith("kenney:")]
    kept_ids = {t["id"] for t in kept_tex}
    for e in kept_fx:
        refs = []
        if "sheet" in e:
            refs.append(e["sheet"]["tex"])
        for l in e.get("layers") or []:
            refs.append(l["tex"])
        for r in refs:
            if r not in kept_ids:
                raise SystemExit(f"missing texture {r} for {e['key']}")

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

    # 先把全部配方展开，收集需要哪些贴图
    plans = []
    needed: set[str] = set()
    for idx, (zh0, en0, fam_key, dur, fn, kw) in enumerate(RECIPES):
        for style, source, zh_style, en_style in STYLES:
            pal = style_palette(style, FAM[fam_key])
            layers = fn(pal, dur, **kw)
            apply_style(layers, style)
            plans.append({
                "idx": idx,
                "style": style,
                "source": source,
                "zh": f"{zh_style}·{zh0}",
                "en": f"{en_style} Particle - {en0}",
                "dur": round(max(l["offset"] + (l["count"] - 1) * l["interval"] + l["life"] for l in layers), 3),
                "accent": list(pal.main),
                "layers": layers,
                "pal": pal,
            })
            for l in layers:
                needed.add(l["tex"])
    # 只保留包内实际存在的贴图名
    png_names = {p.stem for p in SRC.glob("*.png")}
    missing = sorted(needed - png_names)
    if missing:
        raise SystemExit(f"recipe references unknown Kenney texture: {missing}")

    ids = prep_textures(out, new_tex, needed)
    new_fx = []
    for p in plans:
        pal = p.pop("pal")
        layers = []
        for i, l in enumerate(p["layers"]):
            d = dict(l)
            d["tex"] = ids[l["tex"]]
            layers.append(d)
        p["layers"] = layers
        p["key"] = f"kenney:{p['style']}/{RECIPES[p['idx']][0]}#{RECIPES[p['idx']][1].lower().replace(' ', '-')}"
        p["name"] = p["en"]
        p["hero_hint"] = ""
        del p["idx"], p["hero_hint"], p["style"]
        new_fx.append(p)

    all_fx = kept_fx + new_fx
    keys = [e["key"] for e in all_fx]
    assert len(keys) == len(set(keys)), "duplicate effect key"
    for field in ("zh", "en"):
        vals = [e.get(field, e["name"]) for e in all_fx]
        dup = [v for i, v in enumerate(vals) if v in vals[:i]]
        assert not dup, f"duplicate {field}: {dup[:3]}"
    for e in new_fx:
        zh, en = e["zh"], e["en"]
        assert zh and all(not (c.isascii() and c.isalnum()) for c in zh), zh
        assert en and all(c.isascii() for c in en) and any(c.isalpha() for c in en), en
        assert 4 <= len(e["layers"]) <= 6, (zh, len(e["layers"]))
        for l in e["layers"]:
            assert l["en"] and all(c.isascii() for c in l["en"])
            assert l["zh"] and all(not (c.isascii() and c.isalnum()) for c in l["zh"])
            assert len(l["scl"]) == KEYS and len(l["col"]) == KEYS and len(l["pos"]) == KEYS

    out_lib = {"version": lib.get("version", 1), "textures": new_tex, "effects": all_fx}
    OUT_DIR.mkdir(parents=True, exist_ok=True)
    (OUT_DIR / "library.json").write_text(
        json.dumps(out_lib, ensure_ascii=False, separators=(",", ":")), encoding="utf-8"
    )
    (OUT_DIR / "sheets.bin").write_bytes(bytes(out))
    for name in ("library.json", "sheets.bin"):
        src, dst = OUT_DIR / name, VFX_DIR / name
        tmp = dst.with_suffix(dst.suffix + ".tmp")
        shutil.copy2(src, tmp)
        os.replace(tmp, dst)
    if LICENSE.exists():
        shutil.copy2(LICENSE, VFX_DIR / "LICENSE-kenney-particle-pack.txt")

    print(f"kenney effects: {len(new_fx)}  layers: {sum(len(e['layers']) for e in new_fx)}  textures: {len(ids)}")
    print(f"total effects: {len(all_fx)}  total textures: {len(new_tex)}")
    print(f"library.json: {lib_path.stat().st_size} bytes  sheets.bin: {bin_path.stat().st_size} bytes")


if __name__ == "__main__":
    main()