"""把写实 / 二次元 / 风格化三套生成器打包进 editor-app/assets/vfx 的特效库。

- 基底：现有 library.json + sheets.bin（保留引擎 / PVFX / 像素全部旧条目）
- 每次先过滤掉旧的 `style:` 效果与 `style/` 贴图，保证脚本可重复运行
- 三套生成结果各 16 帧 128×128，打成 512×512 图集追加进 sheets.bin
- 写回前备份到 D:\tmp\vfx_pack\pre_style_backup（仅首次）
"""
from __future__ import annotations

import io
import json
import os
import shutil
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(Path(__file__).resolve().parent))

from style_fx_common import FRAMES, SIZE, pack_sheet  # noqa: E402
import style_fx_realistic as real  # noqa: E402
import style_fx_anime as anime  # noqa: E402
import style_fx_stylized as styl  # noqa: E402

VFX_DIR = ROOT / "editor-app" / "assets" / "vfx"
OUT_DIR = Path(r"D:\tmp\vfx_pack\style_out")
BACKUP_DIR = Path(r"D:\tmp\vfx_pack\pre_style_backup")
PNG_DIR = Path(r"D:\tmp\vfx_pack\style_png")

STYLES = [("realistic", 4, real), ("anime", 5, anime), ("stylized", 6, styl)]


def main() -> None:
    lib_path = VFX_DIR / "library.json"
    bin_path = VFX_DIR / "sheets.bin"
    lib = json.loads(lib_path.read_text(encoding="utf-8"))
    old_bin = bin_path.read_bytes()

    # 首次运行先留一份原始备份
    if not BACKUP_DIR.exists():
        BACKUP_DIR.mkdir(parents=True, exist_ok=True)
        shutil.copy2(lib_path, BACKUP_DIR / "library.json")
        shutil.copy2(bin_path, BACKUP_DIR / "sheets.bin")

    # 1) 去掉旧 style 效果与贴图，并压缩重排 sheets.bin（丢弃无人引用的字节）
    kept_tex = [t for t in lib["textures"] if not t["id"].startswith("style/")]
    kept_fx = [e for e in lib["effects"] if not e["key"].startswith("style:")]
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

    # 2) 生成三套特效
    OUT_DIR.mkdir(parents=True, exist_ok=True)
    PNG_DIR.mkdir(parents=True, exist_ok=True)
    new_fx = []
    counts = {}
    for style, source, mod in STYLES:
        n = 0
        for spec in mod.EFFECTS:
            frames = mod.make_frames(spec)
            atlas = pack_sheet(frames)
            buf = io.BytesIO()
            atlas.save(buf, format="PNG", optimize=True)
            data = buf.getvalue()
            key_slug = spec["key"].split("/", 1)[1]
            tex_id = f"style/{style}/{key_slug}"
            png_path = PNG_DIR / f"{style}__{key_slug.replace('/', '_')}.png"
            png_path.write_bytes(data)
            off = len(out)
            out.extend(data)
            new_tex.append({"id": tex_id, "off": off, "len": len(data), "w": SIZE * 4, "h": SIZE * 4, "nearest": False})
            loop = bool(spec["loop"])
            fps = 12.0 if loop else 16.0
            dur = (FRAMES / fps) if loop else 1.0
            new_fx.append({
                "key": spec["key"],
                "name": spec["en"],
                "source": source,
                "dur": round(dur, 4),
                "accent": list(spec["accent"]),
                "sheet": {
                    "tex": tex_id,
                    "fw": SIZE,
                    "fh": SIZE,
                    "cols": 4,
                    "rows": 4,
                    "frames": FRAMES,
                    "fps": fps,
                    "loop": loop,
                    "world": float(spec["world"]),
                    "add": bool(spec["add"]),
                    "flat": bool(spec["flat"]),
                },
                "zh": spec["zh"],
                "en": spec["en"],
            })
            n += 1
        counts[style] = n

    all_tex = new_tex + []
    all_fx = kept_fx + new_fx
    # 3) 名称与键唯一性自检
    keys = [e["key"] for e in all_fx]
    assert len(keys) == len(set(keys)), "duplicate effect key"
    for e in new_fx:
        zh, en = e["zh"], e["en"]
        assert zh and all(not (c.isascii() and c.isalnum()) for c in zh), zh
        assert en and all(c.isascii() for c in en) and any(c.isalpha() for c in en), en
    for field in ("zh", "en"):
        vals = [e[field] for e in all_fx]
        assert len(vals) == len(set(vals)), f"duplicate {field}"

    out_lib = {"version": lib.get("version", 1), "textures": all_tex, "effects": all_fx}
    OUT_DIR.mkdir(parents=True, exist_ok=True)
    (OUT_DIR / "library.json").write_text(json.dumps(out_lib, ensure_ascii=False, separators=(",", ":")), encoding="utf-8")
    (OUT_DIR / "sheets.bin").write_bytes(bytes(out))

    # 4) 写回 assets（先写临时文件再替换，避免半截）
    for name in ("library.json", "sheets.bin"):
        src = OUT_DIR / name
        dst = VFX_DIR / name
        tmp = dst.with_suffix(dst.suffix + ".tmp")
        shutil.copy2(src, tmp)
        os.replace(tmp, dst)

    print(f"styles: {counts}")
    print(f"textures: {len(all_tex)}  effects: {len(all_fx)}")
    print(f"library.json: {(VFX_DIR / 'library.json').stat().st_size} bytes  sheets.bin: {(VFX_DIR / 'sheets.bin').stat().st_size} bytes")


if __name__ == "__main__":
    main()
