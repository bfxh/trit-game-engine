"""生成三风格特效的预览拼图（只用于目检，不参与打包）。"""
import sys
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parent
sys.path.insert(0, str(ROOT))

from style_fx_common import FRAMES, SIZE, pack_sheet


def mosaic(effects, make_frames, out_path, frame_idx=6, cols=6, label=True):
    rows = (len(effects) + cols - 1) // cols
    cell = 148
    sheet = Image.new("RGB", (cols * cell, rows * (cell + (16 if label else 0))), (16, 18, 24))
    d = ImageDraw.Draw(sheet)
    for idx, spec in enumerate(effects):
        fr = make_frames(spec)[frame_idx]
        im = Image.fromarray(fr, mode="RGBA")
        bg = Image.new("RGBA", (SIZE, SIZE), (18, 20, 28, 255))
        bg.alpha_composite(im)
        bg = bg.convert("RGB").resize((cell - 16, cell - 16), Image.Resampling.LANCZOS)
        x = (idx % cols) * cell + 8
        y = (idx // cols) * (cell + (16 if label else 0)) + 8
        sheet.paste(bg, (x, y))
        if label:
            d.text((x, y + cell - 14), f"{idx:02d} {spec['en'][:18]}", fill=(210, 214, 220))
    sheet.save(out_path)
    print("wrote", out_path, len(effects))


if __name__ == "__main__":
    which = sys.argv[1] if len(sys.argv) > 1 else "all"
    out_dir = Path(sys.argv[2] if len(sys.argv) > 2 else r"D:\tmp\style_preview")
    out_dir.mkdir(parents=True, exist_ok=True)
    if which in ("all", "realistic"):
        import style_fx_realistic as real
        mosaic(real.EFFECTS, real.make_frames, out_dir / "realistic.png")
    if which in ("all", "anime"):
        import style_fx_anime as anime
        mosaic(anime.EFFECTS, anime.make_frames, out_dir / "anime.png")
    if which in ("all", "stylized"):
        import style_fx_stylized as styl
        mosaic(styl.EFFECTS, styl.make_frames, out_dir / "stylized.png")