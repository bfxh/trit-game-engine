"""把真实下载的 CC0 特效素材打包进 editor-app/assets/vfx 特效库。

来源：
- open-RPGFXS（vetyj2/open-RPGFXS，CC0-1.0）：315 张 384px 序列图集 + JSON 元数据
- Zuujis free game assets effects（zuujis-cc0/free-game-assets-effects，CC0-1.0）：48 条像素特效条带
- OpenGameArt CC0 包（见 LICENSES-downloaded.md）：逐帧序列 / 规则网格图集 / 条带

规则：
- 保留全部旧条目，只替换 `dl:` 前缀的条目，脚本可重复运行；
- 每条素材单独成一套特效，不改旧 key、不生成组合变体；
- 贴图上限 1024×1024（open-RPGFXS 1120×1120），帧尺寸按比例缩到 ≤128（open-RPGFXS 160）；
- 中文名全中文、英文名全英文，全局唯一；重名自动追加 甲/乙/丙… 与 I/II/III…。
"""
from __future__ import annotations

import io
import json
import math
import os
import re
import shutil
from pathlib import Path

import numpy as np
from PIL import Image

ROOT = Path(__file__).resolve().parents[2]
VFX_DIR = ROOT / "editor-app" / "assets" / "vfx"
OUT_DIR = Path(r"D:\tmp\vfx_pack\dl_out")
BACKUP_DIR = Path(r"D:\tmp\vfx_pack\pre_dl_backup")

DL = Path(r"D:\tmp\vfx_dl")
OGA = DL / "oga_extract"
RPG = DL / "open_rpgfxs" / "open-RPGFXS-main"
ZUU = DL / "zuujis" / "free-game-assets-effects-main"

MAX_FRAME = 128
RPG_FRAME = 160

# 中文序号，保证名称全局唯一时追加的后缀也是纯中文 / 纯英文
CN_NUM = "零一二三四五六七八九"
CN_ORD = ["甲", "乙", "丙", "丁", "戊", "己", "庚", "辛", "壬", "癸"]
ROMAN = ["I", "II", "III", "IV", "V", "VI", "VII", "VIII", "IX", "X", "XI", "XII",
         "XIII", "XIV", "XV", "XVI", "XVII", "XVIII", "XIX", "XX"]


def cn_int(n: int) -> str:
    """0..9999 -> 纯中文数字（不出现 ASCII 数字）。"""
    n = int(n)
    if n < 10:
        return CN_NUM[n]
    if n < 20:
        return "十" + (CN_NUM[n - 10] if n > 10 else "")
    if n < 100:
        return CN_NUM[n // 10] + "十" + (CN_NUM[n % 10] if n % 10 else "")
    if n < 1000:
        rest = n % 100
        s = CN_NUM[n // 100] + "百"
        if rest == 0:
            return s
        if rest < 10:
            return s + "零" + CN_NUM[rest]
        return s + cn_int(rest)
    if n < 10000:
        rest = n % 1000
        s = CN_NUM[n // 1000] + "千"
        if rest == 0:
            return s
        if rest < 100:
            return s + "零" + (cn_int(rest) if rest >= 10 else CN_NUM[rest])
        return s + cn_int(rest)
    return "".join(CN_NUM[int(c)] for c in str(n))


def roman(n: int) -> str:
    if 1 <= n <= len(ROMAN):
        return ROMAN[n - 1]
    return "".join(chr(ord("A") + (n // 26) % 26) + chr(ord("A") + n % 26) for _ in [0]).strip("A") or "Z"


def digit_words(s: str) -> str:
    return "".join(CN_NUM[int(c)] if c.isdigit() else c for c in s)


def nat_key(name: str):
    return [int(t) if t.isdigit() else t.lower() for t in re.split(r"(\d+)", name)]


# ───────────────────────── 帧读取 ─────────────────────────
def load_seq(d: Path, pattern: str = "*.png", exclude: tuple[str, ...] = ()) -> list[Image.Image]:
    files = [f for f in d.glob(pattern) if f.is_file() and not f.name.startswith(".")]
    files = [f for f in files if f.name not in exclude and "__MACOSX" not in str(f)]
    files.sort(key=lambda f: nat_key(f.name))
    frames = [Image.open(f).convert("RGBA") for f in files]
    if not frames:
        raise RuntimeError(f"empty seq: {d}")
    sizes = {f.size for f in frames}
    if len(sizes) > 1:
        # 如元素武器附魔每帧挥砍范围不同：统一居中垫到同一画布，别丢帧
        W = max(f.width for f in frames)
        H = max(f.height for f in frames)
        out = []
        for f in frames:
            if f.size == (W, H):
                out.append(f)
            else:
                cv = Image.new("RGBA", (W, H), (0, 0, 0, 0))
                cv.alpha_composite(f, ((W - f.width) // 2, (H - f.height) // 2))
                out.append(cv)
        return out
    return frames


def load_merged_seq(dirs: list[Path], pattern: str = "*.png") -> list[Image.Image]:
    files = []
    for d in dirs:
        files += [f for f in d.glob(pattern) if f.is_file() and not f.name.startswith(".")]
    files.sort(key=lambda f: nat_key(f.name))
    frames = [Image.open(f).convert("RGBA") for f in files]
    if not frames:
        raise RuntimeError(f"empty merged seq: {dirs}")
    w, h = frames[0].size
    return [f for f in frames if f.size == (w, h)]


def _trim_tail(frames: list[Image.Image]) -> list[Image.Image]:
    last = len(frames) - 1
    while last > 0 and frames[last].getchannel("A").getbbox() is None:
        last -= 1
    return frames[: last + 1]


def slice_grid(path: Path, cols: int, rows: int, trim_tail: bool = True) -> list[Image.Image]:
    im = Image.open(path).convert("RGBA")
    w, h = im.size
    cw, ch = w // cols, h // rows
    frames = []
    for r in range(rows):
        for c in range(cols):
            frames.append(im.crop((c * cw, r * ch, (c + 1) * cw, (r + 1) * ch)))
    return _trim_tail(frames) if trim_tail else frames


def slice_strip(path: Path, frames: int) -> list[Image.Image]:
    im = Image.open(path).convert("RGBA")
    w, h = im.size
    fw = w // frames
    out = [im.crop((i * fw, 0, (i + 1) * fw, h)) for i in range(frames)]
    return _trim_tail(out)


def slice_named_fires(path: Path) -> list[Image.Image]:
    m = re.search(r"_(\d+)x(\d+)\.png$", path.name)
    if not m:
        raise RuntimeError(f"bad fires name: {path.name}")
    fw, fh = int(m.group(1)), int(m.group(2))
    im = Image.open(path).convert("RGBA")
    w, h = im.size
    cols, rows = w // fw, h // fh
    frames = []
    for r in range(rows):
        for c in range(cols):
            frames.append(im.crop((c * fw, r * fh, (c + 1) * fw, (r + 1) * fh)))
    return _trim_tail(frames)


# ───────────────────────── 图集与主色 ─────────────────────────
def accent_of(frames: list[Image.Image]) -> list[int]:
    n = len(frames)
    samples = [frames[i] for i in sorted({n // 3, n // 2, (2 * n) // 3, max(0, n - 2)})]
    vals = []
    for im in samples:
        a = np.asarray(im, dtype=np.float32)
        px = a.reshape(-1, 4)
        px = px[px[:, 3] > 64]
        if len(px) == 0:
            continue
        rgb = px[:, :3]
        lum = rgb @ np.array([0.299, 0.587, 0.114], dtype=np.float32)
        k = max(1, len(px) // 6)
        idx = np.argpartition(lum, -k)[-k:]
        vals.append(rgb[idx])
    if not vals:
        return [255, 255, 255]
    v = np.concatenate(vals)
    mean = v.mean(axis=0)
    sat = mean.max() - mean.min()
    if sat < 18:
        # 接近灰白：提亮一档，避免地面动效默认色一片灰
        mean = np.clip(mean * 1.05 + 12, 0, 255)
    return [int(round(c)) for c in np.clip(mean, 0, 255)]


def resize_frames(frames: list[Image.Image], max_side: int, nearest: bool) -> list[Image.Image]:
    w, h = frames[0].size
    if max(w, h) <= max_side:
        return frames
    scale = max_side / float(max(w, h))
    nw, nh = max(1, round(w * scale)), max(1, round(h * scale))
    res = Image.NEAREST if nearest else Image.LANCZOS
    return [f.resize((nw, nh), res) for f in frames]


def build_atlas(frames: list[Image.Image], cols: int | None = None):
    n = len(frames)
    fw, fh = frames[0].size
    if cols is None:
        cols = 8 if n > 36 else 6 if n > 16 else 4 if n > 4 else 2 if n > 1 else 1
    cols = max(1, min(cols, n))
    rows = math.ceil(n / cols)
    atlas = Image.new("RGBA", (cols * fw, rows * fh), (0, 0, 0, 0))
    for i, f in enumerate(frames):
        atlas.paste(f, ((i % cols) * fw, (i // cols) * fh))
    return atlas, fw, fh, cols, rows


def png_bytes(im: Image.Image) -> bytes:
    buf = io.BytesIO()
    im.save(buf, format="PNG", compress_level=6)
    return buf.getvalue()


class Builder:
    def __init__(self):
        lib_path = VFX_DIR / "library.json"
        bin_path = VFX_DIR / "sheets.bin"
        lib = json.loads(lib_path.read_text(encoding="utf-8"))
        old_bin = bin_path.read_bytes()
        if not BACKUP_DIR.exists():
            BACKUP_DIR.mkdir(parents=True, exist_ok=True)
            shutil.copy2(lib_path, BACKUP_DIR / "library.json")
            shutil.copy2(bin_path, BACKUP_DIR / "sheets.bin")

        self.kept_tex = [t for t in lib["textures"] if not t["id"].startswith("dl/")]
        self.kept_fx = [e for e in lib["effects"] if not e["key"].startswith("dl:")]
        kept_ids = {t["id"] for t in self.kept_tex}
        for e in self.kept_fx:
            if "sheet" in e and e["sheet"]["tex"] not in kept_ids:
                raise SystemExit(f"missing texture {e['sheet']['tex']}")

        self.out = bytearray()
        self.new_tex = []
        for t in self.kept_tex:
            chunk = old_bin[t["off"]: t["off"] + t["len"]]
            if len(chunk) != t["len"]:
                raise SystemExit(f"bad slice {t['id']}")
            nt = dict(t)
            nt["off"] = len(self.out)
            self.out.extend(chunk)
            self.new_tex.append(nt)

        self.used_zh = {e["zh"] for e in self.kept_fx}
        self.used_en = {e["en"] for e in self.kept_fx}
        self.used_key = {e["key"] for e in self.kept_fx}
        self.used_tex = {t["id"] for t in self.new_tex}
        self.new_fx = []
        self.manifest = []
        self.counter = {}

    def unique_names(self, zh: str, en: str) -> tuple[str, str]:
        if zh not in self.used_zh and en not in self.used_en:
            return zh, en
        for i in range(0, 200):
            zs = CN_ORD[i % len(CN_ORD)] if i < len(CN_ORD) else CN_ORD[(i // len(CN_ORD)) % len(CN_ORD)] + CN_ORD[i % len(CN_ORD)]
            rs = roman(i + 1) if i + 1 <= len(ROMAN) else "X" + roman((i + 1) % len(ROMAN))
            z2, e2 = zh + "·" + zs, en + " " + rs
            if z2 not in self.used_zh and e2 not in self.used_en:
                return z2, e2
        raise RuntimeError(f"cannot unique name: {zh} / {en}")

    def add(self, origin: str, slug: str, zh_base: str, en_base: str, frames: list[Image.Image],
            source: int, fps: float, *, loop: bool = False, world: float = 2.1, add: bool = False,
            flat: bool = False, max_side: int = MAX_FRAME, cols: int | None = None,
            atlas_ready: tuple | None = None, src_url: str = "", license_: str = "CC0-1.0"):
        key = f"dl:{origin}/{slug}"
        tex_id = f"dl/{origin}/{slug}"
        assert key not in self.used_key, key
        assert tex_id not in self.used_tex, tex_id

        if atlas_ready is not None:
            atlas, fw, fh, acols, arows, nframes = atlas_ready
            accent = accent_of(frames)
        else:
            nearest = source in (2, 3)
            frames = resize_frames(frames, max_side, nearest)
            atlas, fw, fh, acols, arows = build_atlas(frames, cols)
            nframes = len(frames)
            accent = accent_of(frames)

        data = png_bytes(atlas)
        off = len(self.out)
        self.out.extend(data)
        self.new_tex.append({"id": tex_id, "off": off, "len": len(data), "w": atlas.width, "h": atlas.height, "nearest": source in (2, 3)})

        zh, en = self.unique_names(zh_base, en_base)
        dur = max(0.08, round(nframes / float(fps), 4))
        fx = {
            "key": key,
            "name": en,
            "source": source,
            "dur": dur,
            "accent": accent,
            "sheet": {
                "tex": tex_id,
                "fw": float(fw),
                "fh": float(fh),
                "cols": int(acols),
                "rows": int(arows),
                "frames": int(nframes),
                "fps": float(fps),
                "loop": bool(loop),
                "world": round(float(world), 2),
                "add": bool(add),
                "flat": bool(flat),
            },
            "zh": zh,
            "en": en,
        }
        self.new_fx.append(fx)
        self.manifest.append({"key": key, "zh": zh, "en": en, "source": source, "frames": int(nframes),
                              "fw": int(fw), "fh": int(fh), "atlas_w": atlas.width, "atlas_h": atlas.height,
                              "png_bytes": len(data), "origin": origin, "source_url": src_url, "license": license_})
        self.used_key.add(key)
        self.used_tex.add(tex_id)
        self.used_zh.add(zh)
        self.used_en.add(en)

    def finish(self):
        all_tex = self.new_tex
        all_fx = self.kept_fx + self.new_fx
        keys = [e["key"] for e in all_fx]
        assert len(keys) == len(set(keys)), "duplicate effect key"
        for e in self.new_fx:
            zh, en = e["zh"], e["en"]
            assert zh and any("\u4e00" <= c <= "\u9fff" for c in zh), zh
            assert not any(c.isascii() and c.isalnum() for c in zh), zh
            assert en and all(c.isascii() for c in en) and any(c.isalpha() for c in en), en
        for field in ("zh", "en"):
            vals = [e[field] for e in all_fx]
            assert len(vals) == len(set(vals)), f"duplicate {field}"
        for t in all_tex:
            assert t["off"] + t["len"] <= len(self.out), t
        out_lib = {"version": 1, "textures": all_tex, "effects": all_fx}
        OUT_DIR.mkdir(parents=True, exist_ok=True)
        (OUT_DIR / "library.json").write_text(json.dumps(out_lib, ensure_ascii=False, separators=(",", ":")), encoding="utf-8")
        (OUT_DIR / "sheets.bin").write_bytes(bytes(self.out))
        (OUT_DIR / "manifest.json").write_text(json.dumps(self.manifest, ensure_ascii=False, indent=1), encoding="utf-8")
        for name in ("library.json", "sheets.bin"):
            src = OUT_DIR / name
            dst = VFX_DIR / name
            tmp = dst.with_suffix(dst.suffix + ".tmp")
            shutil.copy2(src, tmp)
            os.replace(tmp, dst)
        print(f"kept {len(self.kept_fx)} + new {len(self.new_fx)} = {len(all_fx)} effects")
        print(f"textures {len(all_tex)}  json {len((VFX_DIR/'library.json').read_bytes())/1e6:.1f} MB  bin {len((VFX_DIR/'sheets.bin').read_bytes())/1e6:.1f} MB")
        by_origin = {}
        for m in self.manifest:
            by_origin[m["origin"]] = by_origin.get(m["origin"], 0) + 1
        print("new by origin:", by_origin)


# ───────────────────────── 1. open-RPGFXS ─────────────────────────
RPG_CATS = {
    "01": ("投射", "Projectile"),
    "02": ("重击", "Strike"),
    "03": ("剑击", "Slash"),
    "04": ("元素冲击", "Elemental Impact"),
    "05": ("地裂", "Ground Break"),
    "06": ("云雾", "Mist"),
    "07": ("守护", "Ward"),
    "08": ("状态", "Status"),
    "09": ("奥术", "Arcane"),
}
CONCEPT_ZH = {
    "projectile": "飞弹", "continuous": "持续流", "slash": "斩击", "water": "水", "ice": "冰",
    "arrow": "箭矢", "fire": "火焰", "burst": "爆裂", "electric": "雷电", "impact": "冲击",
    "rock": "岩石", "blunt": "钝击", "buff": "增益", "knife": "飞刀", "blood": "血",
    "wind": "风", "shield": "护盾", "shadow": "暗影", "magic": "魔法", "sequence": "连击",
    "ground": "地面", "smoke": "烟雾", "heal": "治愈", "poison": "毒", "light": "圣光",
    "rain": "雨", "debuff": "削弱",
}
CONCEPT_EN = {k: k.capitalize() for k in CONCEPT_ZH}


def add_rpgfxs(b: Builder):
    files = sorted((RPG / "spritesheets").glob("*/*.json"))
    for jf in files:
        j = json.loads(jf.read_text(encoding="utf-8"))
        png = jf.with_suffix(".png")
        if not png.exists():
            continue
        cols, rows = int(j["columns"]), int(j["rows"])
        frames_n = int(j["frame_count"])
        fw0, fh0 = j["frame_size"]
        im = Image.open(png).convert("RGBA")
        exp = (cols * fw0, rows * fh0)
        if im.size != exp:
            raise RuntimeError(f"rpg size mismatch {png.name}: {im.size} != {exp}")
        # 整张 7×7 网格等比缩到 160px 帧，保持原始行列
        atlas = im.resize((cols * RPG_FRAME, rows * RPG_FRAME), Image.LANCZOS)
        # 取实际有效帧作为主色样本
        cells = []
        for i in range(min(frames_n, cols * rows)):
            c, r = i % cols, i // cols
            cells.append(im.crop((c * fw0, r * fh0, (c + 1) * fw0, (r + 1) * fh0)))
        fps = min(30.0, max(8.0, float(j.get("fps", 24.0))))
        cat = str(j.get("category", "09")).zfill(2)
        c_zh, c_en = RPG_CATS.get(cat, ("奥术", "Arcane"))
        concepts = [c for c in j.get("concepts", []) if c in CONCEPT_ZH]
        lead = concepts[0] if concepts else "magic"
        second = concepts[1] if len(concepts) > 1 and concepts[1] != lead else None
        zh_base = f"风格化·{CONCEPT_ZH.get(second, '')}{CONCEPT_ZH[lead]}·{c_zh}"
        en_base = f"Stylized {CONCEPT_EN.get(second, '')} {CONCEPT_EN[lead]} {c_en}".replace("  ", " ")
        flat = cat == "05"
        world = 2.2 if not flat else 2.4
        b.add("rpgfxs", j["code"].lower(), zh_base, en_base, cells, 6, fps, loop=False, world=world,
              add=lead in ("fire", "electric", "light", "magic"), flat=flat, max_side=RPG_FRAME,
              atlas_ready=(atlas, RPG_FRAME, RPG_FRAME, cols, rows, frames_n),
              src_url="https://github.com/vetyj2/open-RPGFXS", license_="CC0-1.0")


# ───────────────────────── 2. Zuujis 48 ─────────────────────────
ZUUJIS = {
    "explosions/small_pop": ("像素·小型爆裂", "Pixel Small Pop", 1.5),
    "explosions/large_fireball": ("像素·大型火球", "Pixel Large Fireball", 2.3),
    "explosions/fiery_bloom": ("像素·炽焰绽放", "Pixel Fiery Bloom", 2.0),
    "explosions/smoky_blast": ("像素·浓烟爆轰", "Pixel Smoky Blast", 2.0),
    "explosions/mushroom_cloud": ("像素·蘑菇云爆", "Pixel Mushroom Cloud", 2.4),
    "explosions/crystal_detonation": ("像素·水晶爆裂", "Pixel Crystal Detonation", 2.0),
    "impacts/hit_sparks": ("像素·命中火花", "Pixel Hit Sparks", 1.5),
    "impacts/ground_dust": ("像素·地面尘土", "Pixel Ground Dust", 1.8),
    "impacts/crescent_slash": ("像素·月牙斩击", "Pixel Crescent Slash", 2.0),
    "impacts/punch_flash": ("像素·拳击闪光", "Pixel Punch Flash", 1.5),
    "impacts/ricochet_blue": ("像素·蓝色跳弹", "Pixel Blue Ricochet", 1.5),
    "impacts/heavy_stomp": ("像素·重踏震波", "Pixel Heavy Stomp", 2.0),
    "lightning/forked_bolt_blue": ("像素·蓝色分叉闪电", "Pixel Blue Forked Bolt", 2.0),
    "lightning/forked_bolt_purple": ("像素·紫色分叉闪电", "Pixel Purple Forked Bolt", 2.0),
    "lightning/chain_arc": ("像素·连锁电弧", "Pixel Chain Arc", 2.0),
    "lightning/static_cage": ("像素·静电牢笼", "Pixel Static Cage", 2.0),
    "lightning/sky_strike": ("像素·天降雷击", "Pixel Sky Strike", 2.4),
    "lightning/ground_arcs": ("像素·地面电弧", "Pixel Ground Arcs", 2.0),
    "magic/star_burst": ("像素·星芒爆闪", "Pixel Star Burst", 2.0),
    "magic/healing_crosses": ("像素·治愈十字", "Pixel Healing Crosses", 2.0),
    "magic/hex_shield": ("像素·六角护盾", "Pixel Hex Shield", 2.0),
    "magic/teleport_gate": ("像素·传送门", "Pixel Teleport Gate", 2.4),
    "magic/fairy_sparkles": ("像素·妖精微光", "Pixel Fairy Sparkles", 1.5),
    "magic/moon_seal": ("像素·月轮法印", "Pixel Moon Seal", 2.0),
    "smoke/chimney_puff": ("像素·烟囱轻烟", "Pixel Chimney Puff", 1.5),
    "smoke/steam_puff": ("像素·蒸汽喷吐", "Pixel Steam Puff", 2.0),
    "smoke/soot_trail": ("像素·煤烟拖尾", "Pixel Soot Trail", 2.0),
    "smoke/signal_trail": ("像素·信号烟迹", "Pixel Signal Trail", 2.0),
    "smoke/smoke_ring": ("像素·烟环", "Pixel Smoke Ring", 2.0),
    "smoke/dust_ring": ("像素·尘环", "Pixel Dust Ring", 2.0),
    "splatters/water_splash": ("像素·水花飞溅", "Pixel Water Splash", 2.0),
    "splatters/slime_splat_green": ("像素·绿色黏液", "Pixel Green Slime Splat", 2.0),
    "splatters/slime_drip_purple": ("像素·紫色黏液滴", "Pixel Purple Slime Drip", 2.0),
    "splatters/paint_splat_coral": ("像素·珊瑚颜料溅", "Pixel Coral Paint Splat", 2.0),
    "splatters/paint_splat_teal": ("像素·青色颜料溅", "Pixel Teal Paint Splat", 1.5),
    "splatters/ink_drop": ("像素·墨滴飞溅", "Pixel Ink Drop", 1.5),
    "sci_fi/laser_hit": ("像素·激光命中", "Pixel Laser Hit", 2.0),
    "sci_fi/plasma_burst": ("像素·等离子爆裂", "Pixel Plasma Burst", 2.0),
    "sci_fi/warp_jump": ("像素·曲速跳跃", "Pixel Warp Jump", 2.4),
    "sci_fi/energy_ring": ("像素·能量环", "Pixel Energy Ring", 2.0),
    "sci_fi/scanner_ping": ("像素·扫描脉冲", "Pixel Scanner Ping", 2.0),
    "sci_fi/reactor_overload": ("像素·反应堆过载", "Pixel Reactor Overload", 2.4),
    "elements/fire_pillar": ("像素·火柱升腾", "Pixel Fire Pillar", 2.0),
    "elements/water_wave": ("像素·水波涌动", "Pixel Water Wave", 2.0),
    "elements/ice_spikes": ("像素·冰刺突起", "Pixel Ice Spikes", 2.0),
    "elements/earth_heave": ("像素·地隆石起", "Pixel Earth Heave", 2.0),
    "elements/wind_twister": ("像素·旋风卷起", "Pixel Wind Twister", 2.0),
    "elements/ember_whirl": ("像素·余烬旋舞", "Pixel Ember Whirl", 2.0),
}


def add_zuujis(b: Builder):
    idx = json.loads((ZUU / "index.json").read_text(encoding="utf-8"))
    fps = float(idx.get("fps", 15))
    for e in idx["effects"]:
        path = e["path"]
        zh, en, world = ZUUJIS[path]
        d = ZUU / path
        # 每套是 1 行横向条带 spritesheet.png
        sprite = d / "spritesheet.png"
        fw, fh = e["frame_size"]
        n = int(e["frame_count"])
        im = Image.open(sprite).convert("RGBA")
        assert im.size == (fw * n, fh), f"{path} {im.size} != {(fw * n, fh)}"
        frames = [im.crop((i * fw, 0, (i + 1) * fw, fh)) for i in range(n)]
        b.add("zuujis", path.replace("/", "-"), zh, en, frames, 3, fps, loop=False, world=world,
              src_url="https://github.com/zuujis-cc0/free-game-assets-effects", license_="CC0-1.0")


# ───────────────────────── 3. OpenGameArt 各包 ─────────────────────────
OGA_URL = "https://opengameart.org/content/"


def add_oga_sequences(b: Builder):
    # 3.1 Blender 体积粒子：5 形态 × 5 配色 = 25 套
    base = OGA / "25-special-effects-rendered-with-blender" / "blender-volumetric-particles-effects" / "effect-images"
    forms = {"explosion": ("爆炸", "Explosion"), "flame": ("火焰", "Flame"), "flat_effect": ("平面焰", "Flat Flame"),
             "ring": ("光环", "Ring"), "shockwave": ("冲击波", "Shockwave")}
    colors = {"blueish_flame": ("蓝焰", "Blue Flame"), "blueish_smoke": ("蓝烟", "Blue Smoke"),
              "fire": ("烈焰", "Fire"), "fire+smoke": ("火烟", "Fire Smoke"), "magic": ("魔光", "Magic")}
    for form, (fz, fe) in forms.items():
        for color, (cz, ce) in colors.items():
            frames = load_seq(base / form / color)
            b.add("oga-blender", f"{form}-{color.replace('+', '-')}", f"写实·{fz}{cz}", f"Realistic {fe} {ce}",
                  frames, 4, 24 if len(frames) >= 30 else 20, loop=False, world=2.2, add=True,
                  src_url=OGA_URL + "25-special-effects-rendered-with-blender")

    # 3.2 魔焰（正面 / 斜视）
    d = OGA / "magic-flame" / "magic-flame"
    frames = load_seq(d / "magic-flame-effect")
    b.add("oga-magicflame", "magic-flame-front", "写实·魔焰正面", "Realistic Magic Flame Front", frames, 4, 25, loop=True, world=2.4,
          src_url=OGA_URL + "magic-flame")
    d2 = OGA / "magic-flame" / "magic-flame-persp2"
    frames2 = load_seq(d2, exclude=("magic-flame-persp2.png",))
    b.add("oga-magicflame", "magic-flame-persp", "写实·魔焰斜视", "Realistic Magic Flame Angled", frames2, 4, 25, loop=True, world=2.4,
          add=True, src_url=OGA_URL + "magic-flame")

    # 3.3 星火火球 4 变体
    sp = OGA / "sparkling-fireball-effect" / "sparkling_fireball_pack"
    specs = [("particles_fireball", "写实·星火火球", "Realistic Spark Fireball"),
             ("particles_fireball_small", "写实·小型星火火球", "Realistic Small Spark Fireball"),
             ("particles_fireball_wind", "写实·星风火球", "Realistic Spark Wind Fireball"),
             ("particles_fireball_small_wind", "写实·小型星风火球", "Realistic Small Spark Wind Fireball")]
    for dname, zh, en in specs:
        frames = load_seq(sp / dname)
        b.add("oga-fireball", dname.replace("_", "-"), zh, en, frames, 4, 25, loop=True, world=2.1, add=True,
              src_url=OGA_URL + "sparkling-fireball-effect")

    # 3.4 2D 法术 10 套
    sp = OGA / "2d-spell-effects" / "FX"
    spells = [("fx1_blue_topEffect", "二次元·蓝色灵光", "Anime Blue Aura"),
              ("fx2_swordFire", "二次元·剑刃燃火", "Anime Sword Fire"),
              ("fx3_fireBall", "二次元·火焰弹", "Anime Fireball"),
              ("fx4_sign_of_fire", "二次元·火焰印记", "Anime Fire Sign"),
              ("fx5_fire_scissors", "二次元·火剪双焰", "Anime Fire Scissors"),
              ("fx6_eaterFire", "二次元·噬火蜘蛛", "Anime Spider Fire"),
              ("fx7_energyBall", "二次元·能量球", "Anime Energy Ball"),
              ("fx8_lighteningBall", "二次元·闪电球", "Anime Lightning Ball"),
              ("fx9_rainOnGround", "二次元·地面雨落", "Anime Ground Rain"),
              ("fx10_blackExplosion", "二次元·黑色爆裂", "Anime Black Explosion")]
    for dname, zh, en in spells:
        frames = load_seq(sp / dname)
        b.add("oga-spell2d", dname.lower(), zh, en, frames, 5, 18, loop=False, world=2.1,
              src_url=OGA_URL + "2d-spell-effects")

    # 3.5 5 套 2D 特效
    sp = OGA / "5x-special-effects-2d" / "2d-special-effects"
    specs = [("green_effect", "风格化·翠绿脉冲", "Stylized Green Pulse"),
             ("light_glow_effect", "风格化·辉光闪烁", "Stylized Glow Flicker"),
             ("magic_effect", "风格化·奥术回响", "Stylized Arcane Echo"),
             ("magic_effect_2", "风格化·奥术回响二式", "Stylized Arcane Echo II"),
             ("sparks_effect", "风格化·火花飞溅", "Stylized Spark Scatter")]
    for dname, zh, en in specs:
        frames = load_seq(sp / dname)
        b.add("oga-5x", dname.replace("_", "-"), zh, en, frames, 6, 16, loop=False, world=2.0,
              src_url=OGA_URL + "5x-special-effects-2d")

    # 3.6 Gothicvania 像素魔法 4 套
    sp = OGA / "gothicvania-magic-pack-9" / "magic_pack_9_files" / "Magic Pack 9 files" / "sprites"
    specs = [("DarkBolt", "像素·暗影箭", "Pixel Dark Bolt"),
             ("FireBomb", "像素·火焰炸弹", "Pixel Fire Bomb"),
             ("Lightning", "像素·落雷", "Pixel Lightning"),
             ("spark", "像素·星火", "Pixel Spark")]
    for dname, zh, en in specs:
        frames = load_seq(sp / dname)
        b.add("oga-gothic", dname.lower(), zh, en, frames, 3, 15, loop=False, world=1.9,
              src_url=OGA_URL + "gothicvania-magic-pack-9")

    # 3.7 奥术魔球 6 套
    sp = OGA / "arcane-magic-effect" / "Arcane_Effect"
    for i in range(1, 7):
        d = sp / f"{i:02d}"
        frames = load_seq(d)
        b.add("oga-arcane", f"arcane-{i:02d}", f"二次元·奥术魔球{cn_int(i)}", f"Anime Arcane Orb {roman(i)}",
              frames, 5, 12, loop=False, world=2.0, src_url=OGA_URL + "arcane-magic-effect")

    # 3.8 武器斩击 4 风格（每个风格 5 个子目录共 30 帧）
    ws = OGA / "weapon-slash-effect"
    styles = [(ws / "Classic" / "Classic", "经典", "Classic", 1),
              (ws / "Alternative 1 Purple" / "Alternative 1", "紫影", "Purple", 2),
              (ws / "Alternative 2 Blue" / "Alternative 2", "蓝光", "Blue", 3),
              (ws / "Alternative 3 Fire" / "Alternative 3", "烈焰", "Fire", 4)]
    for base_dir, cz, ce, idx in styles:
        dirs = [base_dir / str(k) for k in range(1, 6)]
        frames = load_merged_seq(dirs)
        b.add("oga-slash", f"slash-{idx}", f"风格化·{cz}斩击", f"Stylized {ce} Slash",
              frames, 6, 20, loop=False, world=2.0, src_url=OGA_URL + "weapon-slash-effect")

    # 3.9 拾取星爆 / 蓝环爆
    frames = load_seq(OGA / "item-popup-starburst" / "starburst" / "starburst" / "png sequence")
    b.add("oga-starburst", "starburst", "风格化·星芒绽放", "Stylized Starburst Bloom", frames, 6, 24, loop=False, world=2.2,
          src_url=OGA_URL + "item-popup-starburst")
    d = OGA / "animated-blue-ring-explosion" / "Blue Ring Explosion"
    files = [f for f in d.glob("Blue Ring Explosion*.png") if "Explosion1.png" not in f.name]
    files.sort(key=lambda f: nat_key(f.name))
    frames = [Image.open(f).convert("RGBA") for f in files]
    b.add("oga-ring", "blue-ring", "风格化·蓝环爆裂", "Stylized Blue Ring Blast", frames, 6, 20, loop=False, world=2.4,
          src_url=OGA_URL + "animated-blue-ring-explosion")

    # 3.10 电击消散
    frames = load_seq(OGA / "electrical-disintegration-animation" / "disintegrate-fx")
    b.add("oga-zap", "electrical-disintegration", "像素·电击消散", "Pixel Electric Disintegration", frames, 3, 12, loop=False, world=1.6,
          src_url=OGA_URL + "electrical-disintegration-animation")

    # 3.11 爆炸包 Explosions 1（4 套）
    ex = OGA / "explosions-1"
    found = {}
    for p in ex.rglob("*.png"):
        if "__MACOSX" in str(p):
            continue
        if p.parent.name in ("Combined PNG", "purpleexplosion", "greenexplosion", "yellowexplosiojn"):
            found.setdefault(p.parent.name, []).append(p)
    specs = [("Combined PNG", "写实·混合爆裂", "Realistic Mixed Explosion"),
             ("purpleexplosion", "写实·紫焰爆裂", "Realistic Purple Explosion"),
             ("greenexplosion", "写实·绿焰爆裂", "Realistic Green Explosion"),
             ("yellowexplosiojn", "写实·黄焰爆裂", "Realistic Yellow Explosion")]
    for dname, zh, en in specs:
        fs = sorted(found[dname], key=lambda f: nat_key(f.name))
        frames = [Image.open(f).convert("RGBA") for f in fs]
        b.add("oga-explosions1", dname.lower().replace(" ", "-"), zh, en, frames, 4, 14, loop=False, world=2.5,
              src_url=OGA_URL + "explosions-1")

    # 3.12 写实烟雾 5 套
    sp = OGA / "smoke-particle-assets" / "smokeParticleAssets" / "PNG"
    specs = [("Black smoke", "写实·黑烟弥漫", "Realistic Black Smoke", 20),
             ("Explosion", "写实·烟爆", "Realistic Smoke Explosion", 16),
             ("Fart", "写实·浊气喷吐", "Realistic Gas Puff", 16),
             ("Flash", "写实·闪爆", "Realistic Flash Burst", 16),
             ("White puff", "写实·白烟团", "Realistic White Puff", 20)]
    for dname, zh, en, fps in specs:
        frames = load_seq(sp / dname)
        b.add("oga-smoke", dname.lower().replace(" ", "-"), zh, en, frames, 4, fps, loop=False, world=2.3,
              src_url=OGA_URL + "smoke-particle-assets")

    # 3.13 魔法特效 4 套（Fire Wrath / Cosmic Time / Water / Light，各 25 帧）
    def collect(root: Path, dir_glob: str, file_glob: str) -> list[Image.Image]:
        files = []
        for d in sorted([p for p in root.glob(dir_glob) if p.is_dir()], key=lambda p: nat_key(p.name)):
            files += sorted(d.glob(file_glob), key=lambda f: nat_key(f.name))
        return [Image.open(f).convert("RGBA") for f in files]

    frames = collect(OGA / "fire-wrath-magic-effect" / "Fire Wrath - Magic Effect" / "SD", "*/", "Fire-Wrath__*.png")
    b.add("oga-firewrath", "fire-wrath", "二次元·怒火喷涌", "Anime Fire Wrath", frames, 5, 20, loop=False, world=2.4,
          src_url=OGA_URL + "fire-wrath-magic-effect")
    frames = collect(OGA / "cosmic-time-magic-effect" / "Cosmic Time - Magic Effect", "*/", "Cosmic_*.png")
    b.add("oga-cosmic", "cosmic-time", "二次元·时空涡流", "Anime Cosmic Time", frames, 5, 20, loop=False, world=2.4,
          src_url=OGA_URL + "cosmic-time-magic-effect")
    frames = collect(OGA / "water-magic-effect" / "Water_Effect", "*/", "Water__*.png")
    b.add("oga-water", "water-surge", "二次元·碧水涌动", "Anime Water Surge", frames, 5, 20, loop=False, world=2.3,
          src_url=OGA_URL + "water-magic-effect")
    frames = load_seq(OGA / "light-magic-effect" / "LightEffects", "LightEffect_*.png")
    b.add("oga-light", "light-descent", "二次元·圣光降临", "Anime Light Descent", frames, 5, 20, loop=False, world=2.4,
          add=True, src_url=OGA_URL + "light-magic-effect")

    # 3.14 Animated Fires 9 条像素序列
    sp = OGA / "animated-fires" / "Fires"
    specs = [("Fireball_68x9.png", "像素·飞行火球", "Pixel Fireball", True),
             ("Iceball_84x9.png", "像素·飞行冰球", "Pixel Iceball", True),
             ("Jumping_Small_Fireball_14x45.png", "像素·跳跃小火球", "Pixel Jumping Fireball", True),
             ("Jumping_Small_Iceball_14x41.png", "像素·跳跃小冰球", "Pixel Jumping Iceball", True),
             ("Jumping_Small_Poisonball_13x40.png", "像素·跳跃小毒球", "Pixel Jumping Poisonball", True),
             ("Poisonball_65x9.png", "像素·飞行毒球", "Pixel Poisonball", True),
             ("Small_Fireball_10x26.png", "像素·小火球", "Pixel Small Fireball", True),
             ("Small_Iceball_9x24.png", "像素·小冰球", "Pixel Small Iceball", True),
             ("Small_Poisonball_9x25.png", "像素·小毒球", "Pixel Small Poisonball", True)]
    for fname, zh, en, lp in specs:
        frames = slice_named_fires(sp / fname)
        b.add("oga-fires", Path(fname).stem.lower().replace("_", "-"), zh, en, frames, 3, 18, loop=lp, world=1.5,
              src_url=OGA_URL + "animated-fires")

    # 3.15 LPC 像素爆炸 27 条（320×32 = 10 帧）
    lpcmap = {
        "bang2d-1": ("爆破一", "Bang I"), "bang2d-2": ("爆破二", "Bang II"), "bang2d-3": ("爆破三", "Bang III"),
        "bang2d-plasma-1": ("等离子爆破", "Plasma Bang"), "donut2d-1": ("环形爆破一", "Donut Bang I"),
        "donut2d-2": ("环形爆破二", "Donut Bang II"), "lumpybang2d-1": ("块状爆破一", "Lumpy Bang I"),
        "lumpybang2d-2": ("块状爆破二", "Lumpy Bang II"), "nicebang2d-1": ("精致爆破一", "Nice Bang I"),
        "nicebang2d-2": ("精致爆破二", "Nice Bang II"), "simplebang2d": ("简易爆破", "Simple Bang"),
        "smoke2d-1": ("烟雾爆裂一", "Smoke Burst I"), "smoke2d-2": ("烟雾爆裂二", "Smoke Burst II"),
        "smoke2d-3": ("烟雾爆裂三", "Smoke Burst III"), "smokingbits-1": ("余烟碎屑一", "Smoking Bits I"),
        "smokingbits-2": ("余烟碎屑二", "Smoking Bits II"), "sparkles-2": ("闪光星点二", "Sparkles II"),
        "sparkles-blue-1": ("蓝色星点一", "Blue Sparkles I"), "sparkles-blue-2": ("蓝色星点二", "Blue Sparkles II"),
        "sparkles": ("闪光星点", "Sparkles"), "sparks-1": ("火星飞溅一", "Sparks I"), "sparks-2": ("火星飞溅二", "Sparks II"),
        "sparksblue-1": ("蓝色火星一", "Blue Sparks I"), "sparksblue-2": ("蓝色火星二", "Blue Sparks II"),
        "test-3": ("试炼爆裂三", "Test Burst III"), "test-4": ("试炼爆裂四", "Test Burst IV"), "test": ("试炼爆裂", "Test Burst"),
    }
    sp = OGA / "lpc-explosions" / "Pix"
    for f in sorted(sp.glob("*.png"), key=lambda f: f.name):
        stem = f.stem
        if stem not in lpcmap:
            continue
        cz, ce = lpcmap[stem]
        frames = slice_strip(f, 10)
        b.add("oga-lpc", stem, f"像素·{cz}", f"Pixel {ce}", frames, 3, 16, loop=False, world=1.5,
              src_url=OGA_URL + "lpc-explosions")

    # 3.16 Animated Explosions 6 条（方形帧横向条带）
    sp = OGA / "animated-explosions" / "explosions-pack" / "explosions-pack" / "spritesheets"
    for i in range(1, 7):
        f = sp / f"explosion-{i}.png"
        im = Image.open(f).convert("RGBA")
        w, h = im.size
        n = w // h
        frames = slice_strip(f, n)
        b.add("oga-explosions", f"explosion-{i}", f"像素·动画爆炸{cn_int(i)}", f"Pixel Animated Explosion {roman(i)}",
              frames, 3, 16, loop=False, world=1.9, src_url=OGA_URL + "animated-explosions")

    # 3.17 70 套 2D 爆炸 / 烟 / 弹道（1024² 规则 4×4 网格）
    sp = OGA / "70-animated-2d-game-effects" / "70_Effects_0" / "70_Effects"
    for f in sorted(sp.glob("*.png"), key=lambda f: f.name):
        stem = f.stem
        frames = slice_grid(f, 4, 4)
        m = re.match(r"^explosion(\d+)(?: \((\d+)\))?$", stem)
        if m:
            num = int(m.group(1))
            var = int(m.group(2)) if m.group(2) else 0
            zh, en = f"风格化·爆裂序列{cn_int(num)}号", f"Stylized Explosion Sequence {num}"
            if var:
                zh += f"·{cn_int(var)}式"
                en += f" {roman(var)}"
        elif stem == "muzzle flash":
            zh, en = "风格化·枪口焰", "Stylized Muzzle Flash"
        elif stem == "smoke":
            zh, en = "风格化·轻烟", "Stylized Light Smoke"
        elif stem == "smoke2":
            zh, en = "风格化·浓烟", "Stylized Dense Smoke"
        elif stem == "projectile":
            zh, en = "风格化·飞行弹", "Stylized Projectile"
        elif stem == "projectile1":
            zh, en = "风格化·飞行弹二式", "Stylized Projectile II"
        elif stem == "projectile4":
            zh, en = "风格化·飞行弹四式", "Stylized Projectile IV"
        else:
            zh, en = "风格化·" + digit_words(stem), "Stylized " + stem
        b.add("oga-70fx", stem.replace(" ", "-"), zh, en, frames, 6, 16, loop=False, world=2.1,
              src_url=OGA_URL + "70-animated-2d-game-effects")

    # 3.18 Animated Particle Effects #1（14 张 1024²，8×8）
    sp = OGA / "animated-particle-effects-1" / "para_CC0_particlefx-1"
    for i, f in enumerate(sorted(sp.glob("particlefx_*.png"), key=lambda f: nat_key(f.name)), 1):
        frames = slice_grid(f, 8, 8)
        b.add("oga-partfx1", f"particlefx-{i:02d}", f"风格化·粒子特效{cn_int(i)}", f"Stylized Particle Effect {roman(i)}",
              frames, 6, 20, loop=False, world=2.2, src_url=OGA_URL + "animated-particle-effects-1")

    # 3.19 Animated Particle Effects #2（16 张，1024² 用 8×8，512² 用 4×4）
    sp = OGA / "animated-particle-effects-2" / "para_CC0_particlefx-2"
    p2map = {
        "air_bubbles_01": ("气泡升腾一", "Air Bubbles I"), "air_bubbles_02": ("气泡升腾二", "Air Bubbles II"),
        "blood_hit_01": ("血花飞溅一", "Blood Hit I"), "blood_hit_02": ("血花飞溅二", "Blood Hit II"),
        "blood_hit_03": ("血花飞溅三", "Blood Hit III"), "blood_hit_04": ("血花飞溅四", "Blood Hit IV"),
        "blood_hit_05": ("血花飞溅五", "Blood Hit V"), "blood_hit_06": ("血花飞溅六", "Blood Hit VI"),
        "blood_hit_08": ("血花飞溅八", "Blood Hit VIII"),
        "fire_01": ("烈焰喷涌一", "Fire Stream I"), "fire_01b": ("烈焰喷涌二", "Fire Stream II"),
        "fire_01c": ("烈焰喷涌三", "Fire Stream III"), "fire_02": ("火焰爆燃", "Fire Burst"),
        "lighter_flame_01": ("打火机火苗", "Lighter Flame"), "teleporter_01": ("传送光柱", "Teleporter Beam"),
        "teleporter_hit": ("传送命中", "Teleporter Hit"),
    }
    for f in sorted(sp.glob("*.png"), key=lambda f: nat_key(f.name)):
        stem = f.stem
        if stem not in p2map:
            continue
        zh, en = p2map[stem]
        im = Image.open(f)
        grid = 8 if max(im.size) >= 1024 else 4
        frames = slice_grid(f, grid, grid)
        b.add("oga-partfx2", stem.replace("_", "-"), f"风格化·{zh}", f"Stylized {en}", frames, 6, 20, loop=False,
              world=2.2, src_url=OGA_URL + "animated-particle-effects-2")

    # 3.21 Warped Shooting FX（像素射击：6 发射物 + 6 命中）
    sp = OGA / "warped-shooting-fx" / "warped_shooting_fx_files" / "Warped shooting fx files" / "Pixelart"
    specs = [("Bolt", "像素·脉冲射线", "Pixel Pulse Ray"), ("charged", "像素·蓄能电弧", "Pixel Charged Arc"),
             ("crossed", "像素·交叉电刃", "Pixel Crossed Bolt"), ("Pulse", "像素·脉冲波", "Pixel Pulse Wave"),
             ("spark", "像素·星火弹", "Pixel Spark Shot"), ("waveform", "像素·波形光束", "Pixel Waveform Beam")]
    for dname, zh, en in specs:
        frames = load_seq(sp / dname / "frames")
        b.add("oga-warped", dname.lower(), zh, en, frames, 3, 14, loop=False, world=1.5,
              src_url=OGA_URL + "warped-shooting-fx")
    for i, dname in enumerate(["hits/hits-1", "hits/Hits-2", "hits/Hits-3", "hits/hits-4", "hits/Hits-5", "hits/Hits-6"], 1):
        frames = load_seq(sp / dname / "frames")
        b.add("oga-warped", f"hit-{i}", f"像素·命中光斑{cn_int(i)}", f"Pixel Hit Flash {roman(i)}", frames, 3, 14,
              loop=False, world=1.5, src_url=OGA_URL + "warped-shooting-fx")

    # 3.22 燃烧烈焰（前焰 / 侧焰，各 40 帧循环）
    sp = OGA / "fire-fx-burning-fire-animation" / "FIRE" / "fire_1_40"
    for tag, zh, en in [("fire_1f_40_", "写实·燃烧烈焰", "Realistic Burning Flame"),
                        ("fire_1b_40_", "写实·燃烧烈焰侧影", "Realistic Burning Flame Side")]:
        frames = load_seq(sp, tag + "*.png")
        b.add("oga-burningfire", tag.split("_")[1], zh, en, frames, 4, 20, loop=True, world=2.0,
              src_url=OGA_URL + "fire-fx-burning-fire-animation")

    # 3.23 元素武器附魔 6 套
    sp = OGA / "elemental-weapons-effect" / "Elemental Weapons Effect"
    specs = [("Arcane", "风格化·奥术武器附魔", "Stylized Arcane Weapon Enchant"),
             ("Blood", "风格化·血纹武器附魔", "Stylized Blood Weapon Enchant"),
             ("Fire", "风格化·烈焰武器附魔", "Stylized Fire Weapon Enchant"),
             ("Ice", "风格化·寒冰武器附魔", "Stylized Ice Weapon Enchant"),
             ("Light", "风格化·圣光武器附魔", "Stylized Light Weapon Enchant"),
             ("Nature", "风格化·自然武器附魔", "Stylized Nature Weapon Enchant")]
    for dname, zh, en in specs:
        frames = load_seq(sp / dname)
        b.add("oga-elemweapon", dname.lower(), zh, en, frames, 6, 12, loop=False, world=2.4,
              src_url=OGA_URL + "elemental-weapons-effect")

    # 3.24 512×512 巨型爆炸 / 火焰爆冲 / 天使护盾
    frames = load_seq(OGA / "512x512-explosion" / "explosion_512")
    b.add("oga-bigexplosion", "explosion-512", "写实·巨型爆炸", "Realistic Giant Explosion", frames, 4, 20,
          loop=False, world=2.6, src_url=OGA_URL + "512x512-explosion")
    frames = load_seq(OGA / "fire-explode" / "fueguito")
    b.add("oga-firejet", "fire-jet", "写实·火焰爆冲", "Realistic Fire Jet", frames, 4, 20, loop=False, world=1.5,
          src_url=OGA_URL + "fire-explode")
    frames = load_seq(OGA / "angel-shield-effect" / "Angel Shield Effect", "AngelShieldEffect_*.png")
    b.add("oga-angelshield", "angel-shield", "风格化·天使护盾", "Stylized Angel Shield", frames, 6, 12, loop=False,
          world=2.3, src_url=OGA_URL + "angel-shield-effect")

    # 3.25 激光子弹 66 种弹道外形（单帧）
    sp = OGA / "assets-free-laser-bullets-pack-2020" / "sprites_-_lasers_bullets_1_66v2.5" / "Laser Sprites"
    fs = sorted(sp.glob("*.png"), key=lambda f: nat_key(f.name))
    for i, f in enumerate(fs, 1):
        im = Image.open(f).convert("RGBA")
        b.add("oga-lasers", f"laser-{i:02d}", f"风格化·激光弹{cn_int(i)}", f"Stylized Laser Bolt {i:02d}", [im], 6, 1.0,
              loop=False, world=1.3, src_url=OGA_URL + "assets-free-laser-bullets-pack-2020")

    # 3.20 2D 爆炸逐帧图集 2 包（各 4 张 4096²，8×8 取 128px 帧）
    packs = [
        ("oga-expseq1", OGA / "2d-explosion-animations-frame-by-frame" / "Free - 2D Explosion Animations" / "Free - 2D Explosion Animations",
         "写实·爆炸序列", "Realistic Explosion Sequence", "2d-explosion-animations-frame-by-frame"),
        ("oga-expseq2", OGA / "2d-explosion-animations-2-frame-by-frame" / "free explosion animations 2" / "Free Explosion Animations 2",
         "写实·连环爆裂", "Realistic Chain Explosion", "2d-explosion-animations-2-frame-by-frame"),
    ]
    for origin, dirp, zbase, ebase, url_slug in packs:
        fs = sorted([f for f in dirp.glob("*.png") if f.is_file()], key=lambda f: nat_key(f.name))
        for i, f in enumerate(fs[:4], 1):
            frames = slice_grid(f, 8, 8)
            b.add(origin, f"seq-{i}", f"{zbase}{cn_int(i)}", f"{ebase} {roman(i)}", frames, 4, 16, loop=False,
                  world=2.6, src_url=OGA_URL + url_slug)


# ───────────────────────── 3.26 追加：OGA 已下载但尚未转换的动画素材 ─────────────────────────
def add_oga_more(b: Builder):
    # 大地震击（25 帧跨 5 个目录）
    sp = OGA / "earth-impact-magic-effect" / "Earth Impact - Magic Effect"
    frames = load_merged_seq([sp / str(i) for i in range(1, 6)])
    b.add("oga-earthimpact", "earth-impact", "二次元·大地震击", "Anime Earth Impact", frames, 5, 18, loop=False, world=2.4,
          src_url=OGA_URL + "earth-impact-magic-effect")

    # 纯净飞弹（25 帧）
    sp = OGA / "pure-projectile-magic-effect" / "Pure Projectile Effect" / "Files"
    frames = load_seq(sp, "Pure_*.png")
    b.add("oga-pureproj", "pure-projectile", "二次元·纯净飞弹", "Anime Pure Projectile", frames, 5, 20, loop=False, world=2.1,
          add=True, src_url=OGA_URL + "pure-projectile-magic-effect")

    # 自然之心（20 帧，根须生长→心形→蓝珠）
    sp = OGA / "nature-magic-effect" / "Nature Magic Effect"
    frames = load_seq(sp, "[0-3]-*.png")
    b.add("oga-nature", "nature-heart", "二次元·自然之心", "Anime Nature Heart", frames, 5, 12, loop=False, world=2.4,
          src_url=OGA_URL + "nature-magic-effect")

    # 音乐魔法：4 配色 × 5 音符 = 20 套
    sp = OGA / "music-magic-effect"
    colors = [("Classic_0", "原色", "Original"), ("Alternative 1 Gold", "金色", "Gold"),
              ("Alternative 2 Fire", "赤焰", "Fire"), ("Alternative 3 Purple", "紫辉", "Purple")]
    for folder, cz, ce in colors:
        for i in range(1, 6):
            frames = load_seq(sp / folder / str(i), "Music_*.png")
            b.add("oga-musicmagic", f"{ce.lower()}-note-{i}", f"风格化·{cz}音符{cn_int(i)}",
                  f"Stylized {ce} Music Note {roman(i)}", frames, 6, 10, loop=False, world=1.9, add=True,
                  src_url=OGA_URL + "music-magic-effect")

    # 20 张像素法术/元素序列帧表（每格 100px，N×N 网格）
    sp = OGA / "free-pixel-effects-pack" / "Free Pixel Effects Pack"
    pixel_sheets = [
        ("1_magicspell_spritesheet.png", "魔法星弹", "Magic Spell"),
        ("2_magic8_spritesheet.png", "魔法八芒星", "Magic Star"),
        ("3_bluefire_spritesheet.png", "蓝色火焰", "Blue Fire"),
        ("4_casting_spritesheet.png", "施法光阵", "Casting Circle"),
        ("5_magickahit_spritesheet.png", "魔法命中", "Magic Hit"),
        ("6_flamelash_spritesheet.png", "火焰鞭击", "Flame Lash"),
        ("7_firespin_spritesheet.png", "火焰旋舞", "Fire Spin"),
        ("8_protectioncircle_spritesheet.png", "守护光阵", "Protection Circle"),
        ("9_brightfire_spritesheet.png", "炽白烈焰", "Bright Fire"),
        ("10_weaponhit_spritesheet.png", "兵刃命中", "Weapon Hit"),
        ("11_fire_spritesheet.png", "像素火焰", "Pixel Fire"),
        ("12_nebula_spritesheet.png", "星云爆发", "Nebula Burst"),
        ("13_vortex_spritesheet.png", "旋涡吞噬", "Vortex"),
        ("14_phantom_spritesheet.png", "幻影闪现", "Phantom"),
        ("15_loading_spritesheet.png", "蓄力光环", "Loading Ring"),
        ("16_sunburn_spritesheet.png", "日灼爆发", "Sunburn"),
        ("17_felspell_spritesheet.png", "邪能法术", "Fel Spell"),
        ("18_midnight_spritesheet.png", "午夜暗影", "Midnight"),
        ("19_freezing_spritesheet.png", "冻结寒霜", "Freezing"),
        ("20_magicbubbles_spritesheet.png", "魔法气泡", "Magic Bubbles"),
    ]
    for fname, cz, ce in pixel_sheets:
        f = sp / fname
        w, h = Image.open(f).size
        n = round(w / 100)
        frames = slice_grid(f, n, n)
        b.add("oga-freepixel", fname.split("_")[1] if fname.split("_")[0].isdigit() else fname.split("_")[0],
              f"像素·{cz}", f"Pixel {ce}", frames, 3, 14, loop=False, world=1.9,
              src_url=OGA_URL + "free-pixel-effects-pack")

    # 22 张像素法术横向条带（96×16 或 128×16）
    sp = OGA / "pixel-art-spells" / "pixelart_spells_1" / "Pixelart Spells" / "PNG Files"
    spell_names = [
        ("Arcane Bolt", "奥术飞弹", "Arcane Bolt"), ("Black And White Ray", "黑白射线", "Mono Ray"),
        ("Black And White Sparks", "黑白火花", "Mono Sparks"), ("Bolt Of Purity", "纯净圣弹", "Bolt Of Purity"),
        ("Darkness Bolt", "暗影飞弹", "Darkness Bolt"), ("Darkness Orb", "暗影法球", "Darkness Orb"),
        ("Fireball", "火球术", "Fireball"), ("Firebomb", "火焰炸弹", "Firebomb"),
        ("Ice Lance", "寒冰长矛", "Ice Lance"), ("Light Bolt", "圣光飞弹", "Light Bolt"),
        ("Magic Orb", "魔法宝珠", "Magic Orb"), ("Magic Ray", "魔法射线", "Magic Ray"),
        ("Magic Sparks", "魔法火花", "Magic Sparks"), ("Pixelart Shield", "像素护盾", "Pixel Shield"),
        ("Plant Missle", "藤蔓飞弹", "Plant Missile"), ("Pure Bolt 2", "纯净飞弹二式", "Pure Bolt II"),
        ("Rock Sling", "飞石术", "Rock Sling"), ("Splash", "水花飞溅", "Splash"),
        ("Water Blast", "水爆术", "Water Blast"), ("Water Bolt", "水流飞弹", "Water Bolt"),
        ("Water Orb", "水之宝珠", "Water Orb"), ("Wind Bolt", "疾风飞弹", "Wind Bolt"),
    ]
    for fname, cz, ce in spell_names:
        f = sp / (fname + ".png")
        w, h = Image.open(f).size
        frames = slice_strip(f, max(1, w // h))
        b.add("oga-pixelspells", fname.lower().replace(" ", "-"), f"像素·{cz}", f"Pixel {ce}", frames, 3, 12,
              loop=False, world=1.5, src_url=OGA_URL + "pixel-art-spells")

    # The Juice Box：5 套手绘元素序列
    sp = OGA / "the-juice-box" / "JuiceBox" / "PNG Sequences"
    juice = [("Earth", "大地震波", "Earthquake"), ("Fire", "烈焰冲击", "Fire Impact"),
             ("Heart", "爱心治愈", "Heart Heal"), ("Water", "水波涌动", "Water Wave"),
             ("Wind", "疾风旋流", "Wind Gust")]
    for dname, cz, ce in juice:
        frames = load_seq(sp / dname, "*.png")
        b.add("oga-juicebox", dname.lower(), f"风格化·{cz}", f"Stylized {ce}", frames, 6, 14, loop=False, world=2.0,
              src_url=OGA_URL + "the-juice-box")

    # 天使之翼 8 套（每套 5 帧）
    sp = OGA / "angel-wings-effect" / "Wings_Effect"
    for i in range(8):
        frames = load_seq(sp / str(i), "*.png")
        b.add("oga-angelwings", f"wings-{i}", f"风格化·天使之翼{cn_int(i + 1)}",
              f"Stylized Angel Wings {roman(i + 1)}", frames, 6, 10, loop=False, world=2.3, add=True,
              src_url=OGA_URL + "angel-wings-effect")

    # 火焰圆环 64 帧（50px/格，8×8）
    f = OGA / "fire-circle-fx" / "Fire_Circles" / "fire_circles_50x50px.png"
    frames = slice_grid(f, 8, 8)
    b.add("oga-firecircle", "fire-ring", "像素·火焰圆环", "Pixel Fire Ring", frames, 3, 18, loop=False, world=1.8,
          src_url=OGA_URL + "fire-circle-fx")

    # 进阶爆裂 6 张 1024²（10×10 格 / 100px 帧）
    sp = OGA / "more-explosions" / "exports_0"
    for i, fname in enumerate(["test", "test3", "test4", "test5", "test6", "tests"], 1):
        frames = slice_grid(sp / (fname + ".png"), 10, 10)
        b.add("oga-moreexpl", fname, f"风格化·进阶爆裂{cn_int(i)}", f"Stylized Advanced Burst {roman(i)}", frames, 6, 20,
              loop=False, world=2.3, src_url=OGA_URL + "more-explosions")

    # 奥术辉光 5 + 耀斑 1（1024²，8×8 / 128px 帧）
    sp = OGA / "magic-and-smoke-effect" / "magic and smoke" / "magic and smoke"
    for i in range(1, 6):
        frames = slice_grid(sp / f"magic{i}.png", 8, 8)
        b.add("oga-aurasmoke", f"magic-{i}", f"风格化·奥术辉光{cn_int(i)}", f"Stylized Arcane Aura {roman(i)}", frames, 6,
              14, loop=False, world=2.1, src_url=OGA_URL + "magic-and-smoke-effect")
    frames = slice_grid(sp / "magicFlare.png", 8, 8)
    b.add("oga-aurasmoke", "magic-flare", "风格化·奥术耀斑", "Stylized Arcane Flare", frames, 6, 14, loop=False, world=2.2,
          src_url=OGA_URL + "magic-and-smoke-effect")

    # 烟尘 4 套（2048²，16×16 / 128px 帧）
    smokes = [("smokeTestHigh", "浓烟升腾", "Thick Smoke Rise"), ("smokeTestLow", "薄烟袅袅", "Light Smoke Wisp"),
              ("smokeTestMed", "中段烟云", "Mid Smoke Cloud"), ("smokeTestMedLong", "长烟拖尾", "Long Smoke Trail")]
    for fname, cz, ce in smokes:
        frames = slice_grid(sp / (fname + ".png"), 16, 16)
        b.add("oga-aurasmoke", fname.lower(), f"写实·{cz}", f"Realistic {ce}", frames, 4, 18, loop=False, world=2.6,
              src_url=OGA_URL + "magic-and-smoke-effect")

    # 卡通枪口焰 16 帧
    sp = OGA / "16-toon-muzzle-flash" / "muzzle_flashs" / "muzzle_flashs"
    frames = load_seq(sp, "m_*.png")
    b.add("oga-toonmuzzle", "muzzle-flash", "二次元·卡通枪口焰", "Anime Toon Muzzle Flash", frames, 5, 16, loop=False,
          world=1.8, src_url=OGA_URL + "16-toon-muzzle-flash")

    # 能量传送门 16 帧
    sp = OGA / "portal-1" / "Portal_Free" / "Portal_For_Kroote"
    frames = load_seq(sp, "MegaPortal*.png")
    b.add("oga-portal", "energy-portal", "二次元·能量传送门", "Anime Energy Portal", frames, 5, 14, loop=True, world=2.4,
          add=True, src_url=OGA_URL + "portal-1")

    # 故障陨石 11 帧
    sp = OGA / "meteor-glitch" / "glitch_meteor" / "glitch_meteor"
    frames = load_seq(sp, "meteor0*.png")
    b.add("oga-meteor", "glitch-meteor", "风格化·故障陨石", "Stylized Glitch Meteor", frames, 6, 12, loop=False,
          world=2.4, src_url=OGA_URL + "meteor-glitch")

    # 血魔爆裂 25 帧
    sp = OGA / "blood-magic-effect" / "Blood - Magic Effect"
    frames = load_seq(sp, "Blood-Magic-Effect_*.png")
    b.add("oga-bloodmagic", "blood-magic", "二次元·血魔爆裂", "Anime Blood Magic Burst", frames, 5, 18, loop=False,
          world=2.2, src_url=OGA_URL + "blood-magic-effect")

    # 烈焰火球 28 帧
    sp = OGA / "fireball-effect" / "Fireball - Effect"
    frames = load_seq(sp, "Effects_Fire_0_*.png")
    b.add("oga-fireballfx", "blazing-fireball", "二次元·烈焰火球", "Anime Blazing Fireball", frames, 5, 18, loop=False,
          world=2.2, add=True, src_url=OGA_URL + "fireball-effect")

    # 细小火焰弹 89 帧
    sp = OGA / "small-fireball" / "small_fireball" / "small_fireball" / "fireball_separate"
    frames = load_seq(sp, "*.png")
    b.add("oga-smallfireball", "small-fireball", "像素·细小火焰弹", "Pixel Tiny Fireball", frames, 3, 24, loop=True,
          world=1.4, add=True, src_url=OGA_URL + "small-fireball")

    # 血迹拖尾 / 血花飞溅
    sp = OGA / "bloodsplatter-and-bloodsplash-animation" / "bloodsplat" / "bloodsplat"
    frames = load_seq(sp, "bloodtrail_*.png")
    b.add("oga-bloodsplat", "blood-trail", "像素·血迹拖尾", "Pixel Blood Trail", frames, 3, 10, loop=False, world=1.6,
          src_url=OGA_URL + "bloodsplatter-and-bloodsplash-animation")
    sp2 = sp / "blooddropsplash"
    frames = load_seq(sp2, "splattersplash_*.png")
    b.add("oga-bloodsplat", "blood-splat", "像素·血花飞溅", "Pixel Blood Splat", frames, 3, 10, loop=False, world=1.8,
          src_url=OGA_URL + "bloodsplatter-and-bloodsplash-animation")

    # 像素血魔飞弹 7 帧
    sp = OGA / "evil-blood-orb-animated" / "EvilBloodProjectile"
    frames = load_seq(sp, "evilProjectile*.png")
    b.add("oga-evilorb", "blood-orb", "像素·血魔飞弹", "Pixel Blood Orb", frames, 3, 10, loop=True, world=1.4,
          add=True, src_url=OGA_URL + "evil-blood-orb-animated")

    # 十六位像素炸弹 3 帧
    sp = OGA / "16-bit-animated-bomb" / "16_bit_animated_bomb"
    frames = load_seq(sp, "*.png")
    b.add("oga-bomb16", "bomb-16bit", "像素·十六位炸弹", "Pixel 16-bit Bomb", frames, 3, 8, loop=True, world=1.2,
          src_url=OGA_URL + "16-bit-animated-bomb")

    # 斩击轨迹合集：Small 38 式 + Big 5 式 + Huge 3 式（单帧刀光）
    base = OGA / "slash-effect-collection" / "Slash Effect Collection" / "Slash Effect Collection"
    idx = 0
    for sub, pattern, n_expected in [("Small", "small_*.png", 38), ("Big", "*.png", 5), ("Huge", "*.png", 3)]:
        d = base / sub
        fs = sorted([f for f in d.glob(pattern) if f.is_file() and "Sheet" not in f.name], key=lambda f: nat_key(f.name))
        for f in fs[:n_expected]:
            idx += 1
            im = Image.open(f).convert("RGBA")
            b.add("oga-slashtrail", f"{sub.lower()}-{idx:02d}", f"风格化·斩击轨迹{cn_int(idx)}",
                  f"Stylized Slash Trail {idx:02d}", [im], 6, 1.0, loop=False, world=2.1,
                  src_url=OGA_URL + "slash-effect-collection")



def main():
    b = Builder()
    add_rpgfxs(b)
    add_zuujis(b)
    add_oga_sequences(b)
    add_oga_more(b)
    b.finish()


if __name__ == "__main__":
    main()
