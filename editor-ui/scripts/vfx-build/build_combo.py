"""把 Kenney CC0 多层粒子体系扩展成真正互不重复的多层特效（纯元数据，不新增贴图 / 不增大 sheets.bin）。

- 第 72 轮去重：同一套形态不再按 25 配色 × 3 画风 × 4 动势复制 9,000 套换色 / 换参数副本。
  每个配方只保留自己的原配色，生成 3 画风 × 4 动势 = 12 套候选，再按「视觉数据指纹（忽略颜色和名字）」
  去重，只保留真正不同的形态；不同配方 / 预设撞成同一形态时只留第一套。
- 同时按完整视觉数据（含颜色）去掉旧库里完全相同的重复条目（如 Gohlem1 / Rock2）。
- key 前缀 combo:，脚本可重复运行；不修改 sheets.bin 与任何旧条目。
"""
from __future__ import annotations

import hashlib
import json
import os
import shutil
from pathlib import Path

import build_kenney as B

ROOT = Path(__file__).resolve().parents[2]
VFX_DIR = ROOT / "editor-app" / "assets" / "vfx"
OUT_DIR = Path(r"D:\tmp\vfx_pack\combo_out")
BACKUP_DIR = Path(r"D:\tmp\vfx_pack\pre_combo_backup")
KEYS = B.KEYS

# 配色中文 / 英文后缀（与 build_kenney.FAM 的 25 个 key 一一对应）
PAL_NAMES = {
    "fire": ("烈焰", "Blaze"),
    "shock": ("苍蓝", "Shock"),
    "arcane": ("奥术", "Arcane"),
    "violet": ("幽紫", "Violet"),
    "neon": ("霓虹", "Neon"),
    "earth": ("岩土", "Earth"),
    "holy": ("圣辉", "Holy"),
    "electric": ("电光", "Electric"),
    "aurora": ("极光", "Aurora"),
    "ice": ("寒霜", "Frost"),
    "shadow": ("暗影", "Shadow"),
    "flame": ("熔火", "Molten"),
    "firefly": ("流萤", "Firefly"),
    "teal": ("青碧", "Teal"),
    "ember": ("余烬", "Ember"),
    "storm": ("雷暴", "Storm"),
    "solar": ("烈阳", "Solar"),
    "moon": ("月华", "Moon"),
    "starburst": ("星爆", "Starburst"),
    "poison": ("剧毒", "Venom"),
    "gold": ("黄金", "Gold"),
    "shatter": ("碎晶", "Shatter"),
    "prism": ("棱镜", "Prism"),
    "ghost": ("幽魂", "Ghost"),
    "lime": ("青柠", "Lime"),
}

# 动势预设：中文名, 英文名, key 后缀, 尺寸倍率, 时长倍率, 旋转倍率, 旋转偏移(度), 纵向轨迹倍率, 横向散射倍率, 粒子数倍率, 透明度倍率
PRESETS = [
    ("宏阔", "Grand", "grand", 1.18, 1.10, 1.00, 0.0, 1.08, 1.15, 1.05, 1.00),
    ("绵长", "Lingering", "lingering", 1.00, 1.34, 0.82, 0.0, 1.00, 1.00, 1.10, 0.90),
    ("回旋", "Winding", "winding", 1.05, 1.02, 1.60, 26.0, 1.16, 1.10, 1.14, 1.00),
    ("狂暴", "Wild", "wild", 0.90, 0.82, 2.05, 58.0, 1.34, 1.34, 1.36, 1.08),
]

# 30 套母版的中性形态名（与 build_kenney.RECIPES 顺序一一对应）；配色交给 25 套调色板前缀，避免「寒霜·熔火喷发」这种语义打架
GENERIC_NAMES = [
    ("爆裂", "Burst"),
    ("冲击", "Shockwave"),
    ("喷泉", "Fountain"),
    ("法阵", "Sigil"),
    ("汇聚", "Convergence"),
    ("斩击", "Slash"),
    ("尘爆", "Dust Blast"),
    ("洗礼", "Blessing"),
    ("电弧", "Arc"),
    ("星雨", "Star Shower"),
    ("星云", "Nebula"),
    ("喷发", "Eruption"),
    ("寒晶", "Frost Bloom"),
    ("吞噬", "Devour"),
    ("漩涡", "Vortex"),
    ("光柱", "Pillar"),
    ("龙卷", "Tornado"),
    ("流萤", "Dance"),
    ("飞刃", "Blades"),
    ("升腾", "Rising"),
    ("雷霆", "Thunder"),
    ("耀斑", "Flare"),
    ("环舞", "Halo Dance"),
    ("星环", "Star Halo"),
    ("毒雾", "Spread"),
    ("迸发", "Surge"),
    ("碎裂", "Shatter"),
    ("棱镜", "Prism"),
    ("烛火", "Ghost Flame"),
    ("光环", "Ring"),
]


def transform_layers(layers, scale_mul, dur_mul, spin_mul, rot_shift, y_mul, xz_mul, count_mul, alpha_mul):
    for l in layers:
        r0, r1 = float(l["rot0"]), float(l["rot1"])
        if abs(r0) > 1e-6 or abs(r1) > 1e-6:
            nr0 = r0 + rot_shift
            nr1 = nr0 + (r1 - r0) * spin_mul
            l["rot0"] = round(nr0, 3)
            l["rot1"] = round(nr1, 3)
            l["rot"] = [round(B.mix(nr0, nr1, (i / (KEYS - 1)) ** 0.85), 3) for i in range(KEYS)]
        for p in l["pos"]:
            p[0] = round(p[0] * xz_mul, 4)
            p[1] = round(p[1] * y_mul, 4)
            p[2] = round(p[2] * xz_mul, 4)
        for pk in ("p0", "p1"):
            l[pk] = [round(l[pk][0] * xz_mul, 4), round(l[pk][1] * y_mul, 4), round(l[pk][2] * xz_mul, 4)]
        if int(l["count"]) > 1:
            l["count"] = int(B.clamp(round(int(l["count"]) * count_mul), 1, 48))
        if abs(alpha_mul - 1.0) > 1e-6:
            l["c0"][3] = int(B.clamp(round(l["c0"][3] * alpha_mul), 0, 255))
            l["c1"][3] = int(B.clamp(round(l["c1"][3] * alpha_mul), 0, 255))
            for c in l["col"]:
                c[3] = int(B.clamp(round(c[3] * alpha_mul), 0, 255))

        # 精简体积：rot / col 曲线与 rot0→rot1 / c0→c1 线性等价，运行时自带回退，直接删；
        # 无弧度的 pos 曲线也等价于 p0→p1 直线，删掉；有弧度的保留 12 点并压到 3 位小数。
        l.pop("rot", None)
        l.pop("col", None)
        p0, p1 = l["p0"], l["p1"]
        max_dev = 0.0
        for i, p in enumerate(l["pos"]):
            u = i / (KEYS - 1)
            for k in range(3):
                lin = p0[k] + (p1[k] - p0[k]) * u
                max_dev = max(max_dev, abs(p[k] - lin))
        if max_dev < 1e-3:
            l.pop("pos", None)
        else:
            l["pos"] = [[round(v, 3) for v in p] for p in l["pos"]]
        l["scl"] = [[round(w, 3), round(h, 3)] for w, h in l["scl"]]


def main() -> None:
    lib_path = VFX_DIR / "library.json"
    bin_path = VFX_DIR / "sheets.bin"
    lib = json.loads(lib_path.read_text(encoding="utf-8"))

    if not BACKUP_DIR.exists():
        BACKUP_DIR.mkdir(parents=True, exist_ok=True)
        shutil.copy2(lib_path, BACKUP_DIR / "library.json")
        shutil.copy2(bin_path, BACKUP_DIR / "sheets.bin")

    kept_fx = [e for e in lib["effects"] if not e["key"].startswith("combo:")]
    tex_ids = {t["id"] for t in lib["textures"]}
    used_zh = {e["zh"] for e in kept_fx}
    used_en = {e["en"] for e in kept_fx}
    used_key = {e["key"] for e in kept_fx}

    def shape_fp(e: dict) -> str:
        """忽略配色 / 名字的视觉形态指纹：同形态只留一套（不再靠换色复制上万套）。"""
        layers = []
        for l in e.get("layers", []):
            layers.append({
                "tex": l["tex"],
                "count": l.get("count"),
                "life": round(float(l.get("life", 0)), 2),
                "offset": round(float(l.get("offset", 0)), 2),
                "interval": round(float(l.get("interval", 0)), 2),
                "p0": [round(float(v), 2) for v in l.get("p0", [])],
                "p1": [round(float(v), 2) for v in l.get("p1", [])],
                "s0": [round(float(v), 2) for v in l.get("s0", [])],
                "s1": [round(float(v), 2) for v in l.get("s1", [])],
                "pos": [[round(float(v), 2) for v in p] for p in l.get("pos", [])],
                "scl": [[round(float(v), 2) for v in p] for p in l.get("scl", [])],
                "rot0": round(float(l.get("rot0", 0)), 2),
                "rot1": round(float(l.get("rot1", 0)), 2),
                "uv": [round(float(v), 3) for v in l.get("uv", [])],
            })
        sh = e.get("sheet")
        if sh:
            sh = {k: (round(float(v), 2) if isinstance(v, (int, float)) else v) for k, v in sh.items()}
        return hashlib.sha1(
            json.dumps({"dur": round(float(e.get("dur", 1.0)), 2), "sheet": sh, "layers": layers}, sort_keys=True).encode()
        ).hexdigest()

    def exact_fp(e: dict) -> str:
        core = {
            "source": e.get("source", 0),
            "dur": round(float(e.get("dur", 1.0)), 3),
            "layers": e.get("layers", []),
            "sheet": e.get("sheet"),
        }
        return hashlib.sha1(json.dumps(core, sort_keys=True, ensure_ascii=False).encode()).hexdigest()

    new_fx = []
    by_style = {}
    seen_shapes = {shape_fp(e) for e in kept_fx if not e.get("sheet")}
    skipped_same = 0
    for ri, (_, _, recipe_fam, base_dur, fn, base_kw) in enumerate(B.RECIPES):
        gen_zh, gen_en = GENERIC_NAMES[ri]
        recipe_slug = f"{ri + 1:02d}-{gen_en.lower().replace(' ', '-')}"
        # 第 72 轮：每个配方只用自己的原配色；不再遍历 25 个调色板复制同形态换色
        fam_key, fam = recipe_fam, B.FAM[recipe_fam]
        pal_zh, pal_en = PAL_NAMES[fam_key]
        for style, source, zh_style, en_style in B.STYLES:
            pal = B.style_palette(style, fam)
            for pzh, pen, pslug, smul, dmul, spinm, rshift, ymul, xzmul, cmul, amul in PRESETS:
                kw = dict(base_kw)
                kwargs_big = kw.get("big", 1.0) * smul
                layers = fn(pal, base_dur * dmul, **{**kw, "big": kwargs_big})
                B.apply_style(layers, style)
                transform_layers(layers, smul, dmul, spinm, rshift, ymul, xzmul, cmul, amul)
                for l in layers:
                    tid = l["tex"]
                    if not tid.startswith("kenney/"):
                        l["tex"] = "kenney/" + tid
                    if l["tex"] not in tex_ids:
                        raise SystemExit(f"missing texture {l['tex']}")
                dur = round(
                    max(l["offset"] + (l["count"] - 1) * l["interval"] + l["life"] for l in layers), 3
                )
                zh = f"{zh_style}·{pal_zh}·{gen_zh}·{pzh}"
                en = f"{en_style} Particle - {pal_en} {gen_en} - {pen}"
                key = f"combo:{style}/{recipe_slug}-{fam_key}-{pslug}"
                assert key not in used_key, key
                assert zh not in used_zh, zh
                assert en not in used_en, en
                fx = {
                    "key": key,
                    "name": en,
                    "source": source,
                    "dur": max(0.08, dur),
                    "accent": list(pal.main),
                    "zh": zh,
                    "en": en,
                    "layers": layers,
                }
                fp = shape_fp(fx)
                if fp in seen_shapes:
                    skipped_same += 1
                    continue
                seen_shapes.add(fp)
                new_fx.append(fx)
                used_key.add(key)
                used_zh.add(zh)
                used_en.add(en)
                by_style[style] = by_style.get(style, 0) + 1

    # 第 72 轮：旧库里也按完整视觉数据去重（只留第一套，key/名称仍唯一）
    deduped = []
    seen_exact = set()
    dropped_old = 0
    for e in kept_fx:
        fp = exact_fp(e)
        if fp in seen_exact:
            dropped_old += 1
            continue
        seen_exact.add(fp)
        deduped.append(e)
    kept_fx = deduped
    all_fx = kept_fx + new_fx
    print(f"combo candidates skipped as same shape: {skipped_same}; old exact duplicates dropped: {dropped_old}")
    keys = [e["key"] for e in all_fx]
    assert len(keys) == len(set(keys)), "duplicate effect key"
    for field in ("zh", "en"):
        vals = [e[field] for e in all_fx]
        assert len(vals) == len(set(vals)), f"duplicate {field}"
    for e in new_fx:
        assert e["zh"] and not any(c.isascii() and c.isalnum() for c in e["zh"]), e["zh"]
        assert e["en"] and all(c.isascii() for c in e["en"]) and any(c.isalpha() for c in e["en"]), e["en"]
        assert 4 <= len(e["layers"]) <= 6, (e["zh"], len(e["layers"]))
        for l in e["layers"]:
            assert len(l["scl"]) == KEYS
            if "pos" in l:
                assert len(l["pos"]) == KEYS
            assert l["zh"] and not any(c.isascii() and c.isalnum() for c in l["zh"]), l["zh"]
            assert l["en"] and all(c.isascii() for c in l["en"]), l["en"]

    out_lib = {"version": lib.get("version", 1), "textures": lib["textures"], "effects": all_fx}
    OUT_DIR.mkdir(parents=True, exist_ok=True)
    (OUT_DIR / "library.json").write_text(
        json.dumps(out_lib, ensure_ascii=False, separators=(",", ":")), encoding="utf-8"
    )
    src = OUT_DIR / "library.json"
    dst = lib_path
    tmp = dst.with_suffix(dst.suffix + ".tmp")
    shutil.copy2(src, tmp)
    os.replace(tmp, dst)
    print(f"new combo effects: {len(new_fx)} by style: {by_style}")
    print(f"total external effects: {len(all_fx)}  textures: {len(lib['textures'])}")
    print(f"library.json: {lib_path.stat().st_size / 1e6:.2f} MB (sheets.bin untouched: {bin_path.stat().st_size / 1e6:.2f} MB)")


if __name__ == "__main__":
    main()