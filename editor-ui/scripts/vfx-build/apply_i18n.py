# -*- coding: utf-8 -*-
"""给 editor-app/assets/vfx/library.json 补齐中 / 英双语名字（原地写回，可重复执行）。

用法（在仓库根目录）：
    python scripts/vfx-build/apply_i18n.py

写入字段：
- effects[i].zh / effects[i].en：该特效的纯中文名 / 纯英文名（原来的 name 字段保持不动，
  作为库内稳定标识；source 2/3 的英文名就是原 name）。
- effects[i].layers[j].zh / .en：引擎层（组件）的纯中文名 / 纯英文名（原 name 保持为稳定标识）。
"""
import json
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
sys.path.insert(0, HERE)

from i18n_pvfx import pvfx_zh  # noqa: E402
from i18n_engine import engine_zh, pretty_engine_en  # noqa: E402
from i18n_layers import layer_zh_en, cn_num  # noqa: E402

LIB_JSON = os.path.join(ROOT, "editor-app", "assets", "vfx", "library.json")

# 两套 PVFX 同名（不同目录、动作不同）：按 key 单独区分中文名
PVFX_KEY_ZH_OVERRIDE = {
    "pvfx:fire/fireball-impact": "火焰弹命中",
}
PVFX_KEY_EN_OVERRIDE = {
    "pvfx:projectiles/fireball-impact": "Fireball impact B",
}

PIXEL_SIZE = {
    16: "十六", 24: "二十四", 32: "三十二", 48: "四十八", 64: "六十四",
}
PIXEL_TYPE = [
    ("Explosion", "爆炸"),
    ("Hit spark", "受击火花"),
    ("Magic", "法阵"),
    ("Aura", "光环"),
    ("Flame", "火焰"),
    ("Smoke", "烟雾"),
    ("Steam", "蒸汽"),
]
PIXEL_ATTR = {
    "fire": "火焰", "frost": "冰霜", "gold": "黄金", "toxic": "剧毒",
    "arcane": "奥术", "white": "圣白", "holy": "神圣", "ice": "寒冰",
    "gray": "灰白", "dust": "尘灰", "poison": "剧毒",
}
PIXEL_LETTER = {"a": "甲", "b": "乙"}

_CJK = re.compile(r"[\u3040-\u30ff\u3400-\u9fff]")
_BAD_ZH = re.compile(r"[A-Za-z0-9]")
_WS = re.compile(r"\s+")


def pixel_zh(name: str) -> str:
    """'Hit spark fire 32 a' -> '像素受击火花·火焰·三十二甲'。"""
    body = name.strip()
    letter = ""
    m = re.search(r"\s+([ab])$", body)
    if m:
        letter = PIXEL_LETTER[m.group(1)]
        body = body[: m.start()].strip()
    size = ""
    m = re.search(r"\s+(\d+)$", body)
    if m:
        n = int(m.group(1))
        size = PIXEL_SIZE.get(n, cn_num(n))
        body = body[: m.start()].strip()
    zh_type = None
    for en_t, zt in PIXEL_TYPE:
        if body == en_t or body.startswith(en_t + " "):
            zh_type = zt
            body = body[len(en_t):].strip()
            break
    if zh_type is None:
        raise ValueError("像素特效名不认识：" + name)
    parts = ["像素" + zh_type]
    if body:
        key = body.lower()
        if key not in PIXEL_ATTR:
            raise ValueError("像素属性不认识：" + body + " in " + name)
        parts.append(PIXEL_ATTR[key])
    if size:
        parts.append(size)
    return "·".join(parts) + letter


_DISAMBIG_ZH = "甲乙丙丁戊己庚辛壬癸"


def _dedupe(names, sep_zh=False):
    """同一特效里中文 / 英文重名时，第二次起追加 甲/乙… 或 A/B…（两套都独立判重）。"""
    out = []
    seen = {}
    for i, (z, e) in enumerate(names):
        pass
    return out


def main():
    with open(LIB_JSON, encoding="utf-8") as f:
        lib = json.load(f)
    backup = os.path.join("D:", os.sep, "tmp", "library.before_i18n.json")
    if not os.path.exists(backup):
        os.makedirs(os.path.dirname(backup), exist_ok=True)
        with open(LIB_JSON, "rb") as src, open(backup, "wb") as dst:
            dst.write(src.read())

    errors = []
    for e in lib["effects"]:
        src = e.get("source", 0)
        name = e.get("name", "")
        if src == 1:
            zh = engine_zh(e["key"])
            en = pretty_engine_en(name)
        elif src == 2:
            zh = PVFX_KEY_ZH_OVERRIDE.get(e["key"]) or pvfx_zh(name)
            en = PVFX_KEY_EN_OVERRIDE.get(e["key"]) or name
        elif src == 3:
            zh = pixel_zh(name)
            en = name
        else:
            zh, en = name, name
        if not zh:
            errors.append("缺中文名：" + e["key"] + " / " + name)
            zh = name
        if not en:
            errors.append("缺英文名：" + e["key"] + " / " + name)
            en = name
        e["zh"] = zh
        e["en"] = en

        layers = e.get("layers") or []
        if layers:
            conv = []
            for l in layers:
                z, en_l, unknown = layer_zh_en(l.get("name", ""))
                if not z or not en_l or unknown:
                    errors.append("层名翻译失败：{} / {} -> {} {} {}".format(
                        e["key"], l.get("name"), z, en_l, unknown))
                    z, en_l = l.get("name", ""), l.get("name", "")
                conv.append([z, en_l, l])
            # 同一特效内重名消歧：中文用「·甲 / ·乙」，英文用 " A / B"
            for idx in range(len(conv)):
                z, en_l, l = conv[idx]
                prev_z = [conv[k][0] for k in range(idx)]
                prev_e = [conv[k][1] for k in range(idx)]
                if z in prev_z:
                    k = prev_z.count(z)
                    while z + "·" + _DISAMBIG_ZH[k] in prev_z:
                        k += 1
                    z = z + "·" + _DISAMBIG_ZH[k % len(_DISAMBIG_ZH)]
                if en_l in prev_e:
                    k = prev_e.count(en_l)
                    letters = "ABCDEFGHIJKLMNOPQRSTUVWXYZ"
                    cand = en_l + " " + letters[k % 26]
                    while cand in prev_e:
                        k += 1
                        cand = en_l + " " + letters[k % 26]
                    en_l = cand
                conv[idx][0], conv[idx][1] = z, en_l
            for z, en_l, l in conv:
                l["zh"] = z
                l["en"] = en_l

    # ── 校验：中文名全中文（无拉丁字母 / 数字），英文名全英文（无汉字 / 假名） ──
    zh_all, en_all = [], []
    for e in lib["effects"]:
        zh, en = e["zh"], e["en"]
        if _BAD_ZH.search(zh):
            errors.append("中文名含英文/数字：{} -> {}".format(e["key"], zh))
        if not _CJK.search(zh):
            errors.append("中文名没有汉字：{} -> {}".format(e["key"], zh))
        if _CJK.search(en):
            errors.append("英文名含汉字/假名：{} -> {}".format(e["key"], en))
        zh_all.append(zh)
        en_all.append(en)
        for l in e.get("layers") or []:
            lz, le = l["zh"], l["en"]
            if _BAD_ZH.search(lz) or not _CJK.search(lz):
                errors.append("层中文名不合规：{} / {} -> {}".format(e["key"], l["name"], lz))
            if _CJK.search(le):
                errors.append("层英文名含汉字/假名：{} / {} -> {}".format(e["key"], l["name"], le))

    dup_zh = sorted({x for x in zh_all if zh_all.count(x) > 1})
    dup_en = sorted({x for x in en_all if en_all.count(x) > 1})
    if errors:
        print("ERRORS:", len(errors))
        for x in errors[:40]:
            print("  ", x)
        sys.exit(1)

    tmp = LIB_JSON + ".tmp"
    with open(tmp, "w", encoding="utf-8", newline="") as f:
        json.dump(lib, f, ensure_ascii=False, separators=(",", ":"))
    os.replace(tmp, LIB_JSON)
    n_layer = sum(len(e.get("layers") or []) for e in lib["effects"])
    print("effects", len(lib["effects"]), "layers", n_layer)
    print("duplicate effect zh names", len(dup_zh), dup_zh[:10])
    print("duplicate effect en names", len(dup_en), dup_en[:10])
    print("size MB", round(os.path.getsize(LIB_JSON) / 1e6, 3))


if __name__ == "__main__":
    main()