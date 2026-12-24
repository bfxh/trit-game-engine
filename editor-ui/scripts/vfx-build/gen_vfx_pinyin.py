#!/usr/bin/env python3
"""生成 `editor-app/src/vfx_pinyin.rs`：所有中文特效名 / 组件名的无声调拼音与首字母表。

用法：
    PYTHONPATH=<pypinyin 目录> python scripts/vfx-build/gen_vfx_pinyin.py

数据来源（三处并集，幂等）：
  - `editor-app/assets/vfx/library.json` 的 `effects[].zh` 与 `effects[].layers[].zh`
  - `editor-app/src/vfx_render.rs` 原生层的 `zh: "..."`
  - `editor-app/src/vfx.rs` 8 个原生特效的 `e("火焰", ...)` 名字
"""
import json
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
APP = os.path.join(ROOT, "editor-app")

def collect_zh():
    names = set()
    lib = json.load(open(os.path.join(APP, "assets", "vfx", "library.json"), encoding="utf-8"))
    for e in lib["effects"]:
        if e.get("zh"):
            names.add(e["zh"])
        for l in e.get("layers") or []:
            if l.get("zh"):
                names.add(l["zh"])
    render = open(os.path.join(APP, "src", "vfx_render.rs"), encoding="utf-8").read()
    for m in re.finditer(r'zh:\s*"([^"]+)"', render):
        names.add(m.group(1))
    vfx = open(os.path.join(APP, "src", "vfx.rs"), encoding="utf-8").read()
    for m in re.finditer(r'\be\("([^"]+)",\s*"[^"]+",\s*KIND_KEYS\[', vfx):
        names.add(m.group(1))
    # 只保留含汉字的条目
    return sorted(n for n in names if any("\u4e00" <= ch <= "\u9fff" for ch in n))


def to_pinyin(name):
    from pypinyin import lazy_pinyin
    syl = lazy_pinyin(name)
    full = "".join(ch for ch in "".join(syl).lower() if ch.isascii() and ch.isalnum())
    ini = "".join(s[0] for s in syl if s and s[0].isascii() and s[0].isalnum()).lower()
    return full, ini


def main():
    names = collect_zh()
    rows = []
    for zh in names:
        full, ini = to_pinyin(zh)
        if not full:
            continue
        rows.append((zh, full, ini))
    rows.sort(key=lambda r: r[0])
    out = os.path.join(APP, "src", "vfx_pinyin.rs")
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write("//! 由 `scripts/vfx-build/gen_vfx_pinyin.py` 自动生成（pypinyin 0.56 无声调）。\n")
        f.write("//! 中文特效名 / 组件名 → (全拼, 首字母)；表按中文名字节序排序，供二分查找。\n\n")
        f.write("/// (中文名, 全拼小写去空格, 首字母小写)\n")
        f.write("static PINYIN_TABLE: &[(&str, &str, &str)] = &[\n")
        for zh, full, ini in rows:
            f.write('    ("%s", "%s", "%s"),\n' % (zh, full, ini))
        f.write("];\n\n")
        f.write("/// 查中文名的拼音（全拼、首字母）；表里没有的返回空串。\n")
        f.write("pub fn lookup(zh: &str) -> (&'static str, &'static str) {\n")
        f.write("    if zh.is_empty() {\n        return (\"\", \"\");\n    }\n")
        f.write("    match PINYIN_TABLE.binary_search_by(|row| row.0.cmp(zh)) {\n")
        f.write("        Ok(i) => (PINYIN_TABLE[i].1, PINYIN_TABLE[i].2),\n")
        f.write("        Err(_) => (\"\", \"\"),\n    }\n}\n\n")
        f.write("#[cfg(test)]\nmod tests {\n    use super::*;\n\n")
        f.write("    #[test]\n    fn lookup_covers_names_and_is_sorted() {\n")
        f.write("        let (py, ini) = lookup(\"火焰\");\n        assert_eq!(py, \"huoyan\");\n        assert_eq!(ini, \"hy\");\n")
        f.write("        let (py, ini) = lookup(\"爆炸\");\n        assert_eq!(py, \"baozha\");\n        assert_eq!(ini, \"bz\");\n")
        f.write("        assert_eq!(lookup(\"不存在\"), (\"\", \"\"));\n")
        f.write("        assert!(PINYIN_TABLE.windows(2).all(|w| w[0].0 < w[1].0));\n")
        f.write("        assert!(PINYIN_TABLE.len() > 1500);\n    }\n}\n")
    print("wrote %s: %d entries" % (out, len(rows)))


if __name__ == "__main__":
    main()