"""写实风格特效：火焰爆炸 / 地面震波 / 地裂 / 烟雾 / 雷电 / 火花 / 熔岩 / 冰霜。

用多层 fbm 火焰场、体积烟、辉光模糊与发光碎片做出写实层次；
贴地效果（flat=True）是顶视素材，运行时铺在地面透视四边形上。
"""
from __future__ import annotations

import math
import random

import numpy as np
from PIL import Image, ImageDraw, ImageFilter

from style_fx_common import (
    FRAMES,
    SIZE,
    SS,
    add_glow,
    base_grid,
    blur_mask,
    clamp01,
    draw_ellipse,
    draw_line,
    draw_poly,
    ease_out,
    fbm,
    finish,
    hex_rgb,
    lerp,
    mask_to_layer,
    new_layer,
    over,
    pil_canvas,
    pil_to_layer,
    px,
    ramp,
    rgb255,
    ring_mask,
    smoothstep,
)


def C(h):
    return hex_rgb(h)


PAL = {
    "orange": dict(
        deep=C("#340800"),
        mid=C("#ff4a08"),
        hot=C("#ffb020"),
        core=C("#fff4cc"),
        accent=[255, 132, 36],
        smoke_dark=C("#120d0b"),
        smoke_light=C("#5c4a3e"),
        spark_a=C("#fff0c0"),
        spark_b=C("#ff8a20"),
    ),
    "oil": dict(
        deep=C("#220300"),
        mid=C("#e83208"),
        hot=C("#ff8a18"),
        core=C("#ffe2a0"),
        accent=[255, 96, 36],
        smoke_dark=C("#090807"),
        smoke_light=C("#453a33"),
        spark_a=C("#ffd590"),
        spark_b=C("#ff5a18"),
    ),
    "white": dict(
        deep=C("#4a2c06"),
        mid=C("#ff9c20"),
        hot=C("#ffe36a"),
        core=C("#fffdf0"),
        accent=[255, 232, 150],
        smoke_dark=C("#1c1712"),
        smoke_light=C("#7c6c58"),
        spark_a=C("#fffbe0"),
        spark_b=C("#ffd058"),
    ),
    "blue": dict(
        deep=C("#031238"),
        mid=C("#1f6cff"),
        hot=C("#8fd4ff"),
        core=C("#f2fbff"),
        accent=[110, 190, 255],
        smoke_dark=C("#0b1018"),
        smoke_light=C("#4e5d70"),
        spark_a=C("#e8f8ff"),
        spark_b=C("#5fb8ff"),
    ),
    "lava": dict(
        deep=C("#2a0400"),
        mid=C("#e02c04"),
        hot=C("#ff8a14"),
        core=C("#ffe9a8"),
        accent=[255, 104, 28],
        smoke_dark=C("#140d0a"),
        smoke_light=C("#5a4034"),
        spark_a=C("#fff0b8"),
        spark_b=C("#ff6e1c"),
    ),
}


def _star_flick(rng, x, y, r, n=4):
    pts = []
    for k in range(n * 2):
        a = math.pi * k / n + rng.random() * 0.25
        rr = r if k % 2 == 0 else r * 0.26
        pts.append((x + rr * math.cos(a), y + rr * math.sin(a)))
    return pts


# ── 火球爆炸 ────────────────────────────────────────────────────────────

def fx_fireball(pal, seed, chunks=False, heavy_smoke=False, pillar=False):
    x, y, r, ang = base_grid()
    spark_rng = random.Random(seed | 17)

    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.09, p) * (1.0 - smoothstep(0.50, 1.0, p))
        grow = ease_out(min(1.0, p / 0.70))
        rad = 0.14 + 0.66 * grow
        if pillar:
            rad_x = 0.15 + 0.30 * grow
            rad_y = 0.48 + 0.40 * grow
            cy0 = -0.14 + 0.10 * grow
            rr_eff = np.sqrt((x / rad_x) ** 2 + ((y - cy0) / rad_y) ** 2)
            lobe = (0.14 * np.sin(ang * 4.0 + p * 3.0 + seed) + 0.08 * np.sin(ang * 7.0 - p * 2.0)) * (1.0 - 0.4 * rr_eff)
        else:
            rr_eff = r / rad
            # 火舌：低频角向起伏打破正圆，再叠 fbm 湍流
            lobe = (0.16 * np.sin(ang * 3.0 + seed * 0.11 + p * 1.6)
                    + 0.10 * np.sin(ang * 5.0 - seed * 0.07 - p * 2.2)) * (1.0 - 0.55 * rr_eff)
        swirl = 0.35 * np.sin(ang * 3.0 + p * 4.0 + seed)
        nx = x * (2.7 + 1.25 * grow) + swirl * y * 1.4
        ny = y * (2.9 + 1.35 * grow) - swirl * x * 0.7 - p * 0.8
        n1 = fbm(nx + seed * 0.13, ny + seed * 0.07, seed, 4)
        n2 = fbm(nx * 2.2 + 3.1, ny * 2.2 - 1.7 + p * 2.2, seed + 29, 3)
        f = (1.0 - rr_eff) + lobe + (n1 - 0.5) * (1.35 if not pillar else 1.05) + (n2 - 0.5) * 0.42
        # 核心向外逐级降温
        heat = clamp01(f * 1.0 + 0.25 * (1.0 - rr_eff) - 0.10 * p)
        fire_a = smoothstep(-0.04, 0.26, f) * env
        rgb = ramp(
            heat,
            [
                (0.08, pal["deep"]),
                (0.30, pal["mid"]),
                (0.58, pal["hot"]),
                (0.82, pal["core"]),
                (1.0, pal["core"]),
            ],
        )
        a = fire_a

        # 外围黑烟：横向 & 后期更明显
        smoke_f = smoothstep(-0.32, 0.02, f) * (1.0 - smoothstep(0.05, 0.36, f))
        smoke_t = smoothstep(0.10, 0.28, p) * (1.0 - smoothstep(0.62, 0.98, p))
        smoke_mix = 0.62 if heavy_smoke else 0.36
        sa = smoke_f * smoke_t * smoke_mix * (0.55 + 0.6 * n2)
        scol = ramp(n2, [(0.15, pal["smoke_dark"]), (0.85, pal["smoke_light"])])
        rgb, a = over(rgb, a, scol, clamp01(sa))
        rgb, a = over(scol, clamp01(sa) * 0.9, rgb, a * 0.92)  # 让火芯叠在烟上

        # 外围热辉光（大范围柔光，形状随噪声起伏，不再是一圈死圆）
        if pillar:
            glow = np.exp(-((rr_eff / 1.35) ** 2.4)) * env * (0.55 + 0.35 * n1) * 0.55
        else:
            glow = np.exp(-((r / (rad * 1.32 + 0.10)) ** 2.4)) * env * (0.42 + 0.55 * n1) * 0.55
        rgb, a = add_glow(rgb, a, pal["hot"], glow * 0.5)

        # 冲击波薄环：只在大爆炸里有，且被噪声打断，避免完美圆圈
        if not pillar:
            ring_r = rad * 1.04 + 0.04 * grow
            ring = np.exp(-((r - ring_r) / 0.026) ** 2) * env * (1.0 - p) * (0.15 + 0.6 * n1) * 0.42
            rgb, a = add_glow(rgb, a, lerp(pal["hot"], pal["core"], 0.5), ring)

        # 熔岩壳块（没有 Alpha 的硬块，靠暖色发光勾边）
        if chunks:
            img, d = pil_canvas()
            rng = random.Random(seed | 904)
            n = 12
            for k in range(n):
                aa = rng.random() * math.tau
                dist = (0.18 + 0.62 * rng.random()) * ease_out(min(1.0, p / 0.6))
                cx = math.cos(aa) * dist
                cy = math.sin(aa) * dist * (0.85 if not pillar else 1.15)
                sz = (0.025 + 0.055 * rng.random()) * (1.0 - 0.55 * p)
                rot = rng.random() * math.tau + p * 2.4
                pts = []
                verts = 5 + int(rng.random() * 3)
                for v in range(verts):
                    va = rot + math.tau * v / verts
                    vr = sz * (0.72 + 0.5 * rng.random())
                    pts.append((cx + vr * math.cos(va), cy + vr * math.sin(va)))
                col = pal["deep"] * 0.6 + pal["mid"] * (0.35 + 0.45 * (1.0 - p))
                draw_poly(d, pts, fill=rgb255(col, 1.0), outline=rgb255(pal["hot"], 0.9), width=1.1)
            crgb, ca = pil_to_layer(img)
            rgb, a = over(rgb, a, crgb, ca * env)

        # 火花拖尾 + 白热颗粒
        img, d = pil_canvas()
        rng = random.Random(seed | 333)
        for k in range(26 if not pillar else 18):
            aa = rng.random() * math.tau
            sp = 0.45 + 0.75 * rng.random()
            delay = 0.03 + rng.random() * 0.16
            q = max(0.0, min(1.0, (p - delay) / (0.9 - delay)))
            dist = sp * ease_out(q) * 0.95
            if dist <= 0.02:
                continue
            va = 0.55 + 0.35 * rng.random()
            cx = math.cos(aa) * dist * (0.85 if not pillar else 0.6)
            cy = math.sin(aa) * dist * (0.85 if not pillar else 1.25) - 0.22 * q * q
            trail = (0.05 + 0.08 * rng.random()) * (0.4 + sp * 0.6)
            tx = cx - math.cos(aa) * trail
            ty = cy - math.sin(aa) * trail + 0.05 * q
            alpha = (1.0 - smoothstep(0.55, 1.0, p)) * va * smoothstep(0.0, 0.08, p)
            draw_line(d, [(tx, ty), (cx, cy)], rgb255(lerp(pal["spark_b"], pal["spark_a"], q), alpha * 0.7), width=2.4)
            draw_line(d, [(tx, ty), (cx, cy)], rgb255(pal["spark_a"], alpha), width=1.0)
            draw_ellipse(d, cx, cy, 0.018, 0.018, fill=rgb255(pal["core"], alpha))
        srgb, sa = pil_to_layer(img)
        rgb, a = over(rgb, a, srgb, sa)

        return finish(rgb, a)

    return frame


# ── 贴地：震波 / 地裂 ──────────────────────────────────────────────────

def fx_ground_shock(pal, seed, mode="dust"):
    x, y, r, ang = base_grid()
    cx_a, cy_a = np.cos(ang), np.sin(ang)

    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.08, p) * (1.0 - smoothstep(0.46, 1.0, p))
        R = 0.10 + 0.84 * ease_out(min(1.0, p / 0.62))
        # 角度噪声让环不是正圆：有的方向扬得远、有的方向收得快
        a1 = fbm(cx_a * 2.1 + seed * 0.3, cy_a * 2.1, seed + 2, 3)
        a2 = fbm(cx_a * 5.0 - seed * 0.1, cy_a * 5.0, seed + 11, 2)
        R_mod = R + (a1 - 0.5) * 0.14 * (0.4 + 0.6 * p)
        thick = (0.085 if mode != "air" else 0.045) * (1.0 - 0.35 * p)
        n1 = fbm(x * 3.1 + seed * 0.2 + p * 0.4, y * 3.1 - p * 0.3, seed, 4)
        n2 = fbm(x * 7.0, y * 7.0 + seed, seed + 7, 3)
        wav = np.abs(r - R_mod) / thick
        if mode == "air":
            dust = np.exp(-(wav ** 2.4)) * (0.45 + 0.55 * n2) * (0.7 + 0.45 * a1)
        else:
            # 主扬尘环 + 内侧翻滚尘浪
            ring1 = np.exp(-(wav ** 1.7)) * (0.55 + 0.65 * n1) * (0.55 + 0.55 * n2)
            wav2 = np.abs(r - R_mod * 0.68) / (thick * 1.6)
            ring2 = np.exp(-(wav2 ** 2.0)) * (0.35 + 0.5 * n1) * 0.45
            dust = np.maximum(ring1, ring2)
        a = clamp01(dust * env * (1.15 if mode != "air" else 0.95))
        shade = clamp01(0.25 + n2 * 0.55 + a2 * 0.25 - 0.10 * wav)
        if mode == "air":
            col = ramp(shade, [(0.1, pal["smoke_dark"]), (0.55, pal["smoke_light"]), (0.95, pal["spark_a"])])
        else:
            col = ramp(shade, [(0.12, pal["smoke_dark"]), (0.62, pal["smoke_light"]), (0.92, pal["hot"])])
        rgb = col
        # 中心余烬 / 地面受光（不规则）
        flash = np.exp(-((r / (0.14 + 0.22 * p)) ** 2.2)) * smoothstep(0.16, 0.0, p) * (0.6 + 0.4 * n1) * 0.55
        rgb, a = add_glow(rgb, a, pal["hot"], flash)
        # 环缘的一圈薄高光（贴着扬尘，不是贯穿全盘的辐条）
        rim = np.exp(-((np.abs(r - R_mod - thick * 0.55) / 0.02) ** 2)) * (0.2 + 0.8 * a2) * env * (1.0 - p) * 0.42
        rgb, a = add_glow(rgb, a, pal["spark_a"], rim)

        # 飞散尘块 / 碎屑
        img, d = pil_canvas()
        rng = random.Random(seed | 55)
        for k in range(30):
            aa = rng.random() * math.tau
            sp = 0.5 + 0.55 * rng.random()
            dist = 0.10 + sp * ease_out(min(1.0, p / 0.72))
            cx = math.cos(aa) * dist
            cy = math.sin(aa) * dist
            size = (0.010 + 0.024 * rng.random()) * (1.0 - 0.45 * p)
            alpha = (1.0 - smoothstep(0.55, 1.0, p)) * env * (0.5 + 0.4 * rng.random())
            # 朝向中心的一小段拖尾，表现向外抛
            tx = cx - math.cos(aa) * size * 3.2
            ty = cy - math.sin(aa) * size * 3.2
            colr = lerp(pal["smoke_light"], pal["hot"], 0.25 + 0.35 * rng.random())
            draw_line(d, [(tx, ty), (cx, cy)], rgb255(colr, alpha * 0.5), width=1.8)
            draw_ellipse(d, cx, cy, size, size, fill=rgb255(colr, alpha * 0.85))
        prgb, pa = pil_to_layer(img)
        rgb, a = over(rgb, a, prgb, pa)
        return finish(rgb, a)

    return frame


def _build_cracks(seed, n_main=7):
    rng = random.Random(seed)
    paths = []
    for m in range(n_main):
        base_a = math.tau * m / n_main + rng.uniform(-0.22, 0.22)
        main = []
        x, y = 0.0, 0.0
        a = base_a
        steps = 5 + int(rng.random() * 3)
        for s in range(steps):
            seg_len = 0.10 + 0.10 * rng.random()
            a += rng.uniform(-0.42, 0.42)
            nx, ny = x + math.cos(a) * seg_len, y + math.sin(a) * seg_len
            if math.hypot(nx, ny) > 0.94:
                break
            main.append((x, y, nx, ny))
            # 分叉
            if s >= 1 and rng.random() < 0.55:
                ba = a + rng.choice([-1, 1]) * rng.uniform(0.45, 0.95)
                bx, by = nx, ny
                for b in range(2 + int(rng.random() * 2)):
                    bl = 0.05 + 0.08 * rng.random()
                    ba += rng.uniform(-0.35, 0.35)
                    ex, ey = bx + math.cos(ba) * bl, by + math.sin(ba) * bl
                    main.append((bx, by, ex, ey))
                    bx, by = ex, ey
            x, y = nx, ny
        paths.extend(main)
    return paths


def fx_ground_cracks(pal, seed, glow_col, bright=1.0):
    x, y, r, ang = base_grid()
    paths = _build_cracks(seed)
    rng = random.Random(seed | 901)

    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.08, p) * (1.0 - smoothstep(0.58, 1.0, p))
        prog = ease_out(min(1.0, p / 0.55))
        dark, glow = new_layer()
        core_col = lerp(glow_col, pal["core"], 0.72)
        # 地面受光晕 + 烟尘
        n = fbm(x * 3.2 + seed, y * 3.2, seed, 3)
        haze = np.exp(-((r / 0.58) ** 2.2)) * env * (0.18 + 0.22 * n)
        dark, glow = add_glow(dark, glow, pal["hot"], haze * 0.5)
        smoke = smoothstep(0.18, 0.78, fbm(x * 4.2, y * 4.2 + seed * 0.3, seed + 5, 4) + (0.35 - r * 0.5)) * env
        smoke_a = clamp01(smoke * 0.38 * (1.0 - smoothstep(0.5, 1.0, p)))
        scol = ramp(n, [(0.2, pal["smoke_dark"]), (0.85, pal["smoke_light"])])
        dark, glow = over(dark, glow, scol, smoke_a)

        # 裂纹本体（多层描边）
        img_dark, dd = pil_canvas()
        img_line, dl = pil_canvas()
        img_core, dc = pil_canvas()
        for (x0, y0, x1, y1) in paths:
            # 沿路径分段显现
            d0 = math.hypot(x0, y0)
            d1 = math.hypot(x1, y1)
            # 用距离中心近似做推进；早期从中心往外裂
            if d0 > prog * 1.05:
                continue
            t = 1.0 if d1 <= prog * 1.05 else max(0.0, (prog * 1.05 - d0) / max(1e-4, d1 - d0))
            ex, ey = lerp(x0, x1, t), lerp(y0, y1, t)
            wid = (9.0 - 5.0 * p) * (0.55 + 0.45 * (1.0 - min(1.0, d0 / 0.9)))
            draw_line(dd, [(x0, y0), (ex, ey)], (12, 8, 6, 235), width=wid)
            draw_line(dl, [(x0, y0), (ex, ey)], rgb255(glow_col, 0.92 * bright), width=max(1.4, wid * 0.42))
            draw_line(dc, [(x0, y0), (ex, ey)], rgb255(core_col, 0.95), width=max(1.0, wid * 0.16))
        drgb, da = pil_to_layer(img_dark)
        lrgb, la = pil_to_layer(img_line)
        crgb, ca = pil_to_layer(img_core)
        dark, glow = over(dark, glow, drgb, da * env)
        dark, glow = over(dark, glow, lrgb, la * env)
        dark, glow = over(dark, glow, crgb, ca * env)
        # 裂纹外发光
        m = mask_to_layer(
            lambda d: [
                draw_line(d, [(lerp(x0, x1, 0.0), lerp(y0, y1, 0.0)), (x1, y1)], 255, width=2.4 * SS)  # type: ignore
                for (x0, y0, x1, y1) in []
            ],
            glow_col,
        )
        # 重新画一条较粗的发光遮罩（PIL mask 不支持 RGBA 颜色，直接新建 L 图）
        gm = Image.new("L", (SIZE * SS, SIZE * SS), 0)
        gd = ImageDraw.Draw(gm)
        for (x0, y0, x1, y1) in paths:
            d0 = math.hypot(x0, y0)
            if d0 > prog * 1.05:
                continue
            draw_line(gd, [(x0, y0), (x1, y1)], 255, width=5.5 * SS)
        gm = gm.resize((SIZE, SIZE), Image.Resampling.LANCZOS).filter(ImageFilter.GaussianBlur(4.5))
        gm_arr = np.asarray(gm, dtype=np.float32) / 255.0
        dark, glow = add_glow(dark, glow, glow_col, gm_arr * env * 0.75)

        # 悬浮碎石 / 余烬
        img, d = pil_canvas()
        for k in range(22):
            aa = rng.random() * math.tau
            dist = (0.08 + 0.72 * rng.random()) * ease_out(min(1.0, p / 0.6))
            cx, cy = math.cos(aa) * dist, math.sin(aa) * dist
            q = smoothstep(0.08, 0.3, p) * (1.0 - smoothstep(0.55, 1.0, p))
            if rng.random() < 0.5:
                draw_ellipse(d, cx, cy, 0.011, 0.011, fill=rgb255(core_col, 0.9 * q))
            else:
                draw_poly(
                    d,
                    [(cx - 0.02, cy - 0.012), (cx + 0.012, cy - 0.02), (cx + 0.02, cy + 0.012), (cx - 0.006, cy + 0.018)],
                    fill=rgb255(pal["smoke_dark"], 0.9 * q),
                    outline=rgb255(glow_col, 0.5 * q),
                    width=0.8,
                )
        prgb, pa = pil_to_layer(img)
        dark, glow = over(dark, glow, prgb, pa)
        return finish(dark, glow)

    return frame


# ── 烟雾 ────────────────────────────────────────────────────────────────

def fx_smoke(pal, seed, mode="burst"):
    x, y, r, ang = base_grid()
    rng = random.Random(seed | 71)
    puffs = []
    if mode == "column":
        for k in range(9):
            t = k / 8.0
            puffs.append((t * 0.12 + rng.uniform(-0.08, 0.08), -0.62 + 1.22 * t + rng.uniform(-0.04, 0.04),
                          rng.uniform(0.14, 0.22), rng.uniform(-0.10, 0.10), rng.uniform(0.75, 1.05)))
    elif mode == "dust":
        for k in range(11):
            t = k / 10.0
            puffs.append(((-0.52 + 1.04 * t) + rng.uniform(-0.06, 0.06), -0.20 + rng.uniform(-0.10, 0.10),
                          rng.uniform(0.14, 0.21), (t - 0.5) * 0.55, rng.uniform(0.45, 0.68)))
    else:
        for k in range(8):
            aa = k / 8.0 * math.tau + rng.uniform(-0.3, 0.3)
            dd = 0.06 + 0.24 * (0.35 + 0.65 * rng.random())
            puffs.append((math.cos(aa) * dd, math.sin(aa) * dd * 0.78 + 0.02,
                          rng.uniform(0.16, 0.25), math.cos(aa) * 0.35, rng.uniform(0.8, 1.1)))
        puffs.append((0.02, 0.04, 0.26, 0.0, 0.95))
    dark = lerp(pal["smoke_dark"], np.array([34.0, 30.0, 28.0], dtype=np.float32) / 255.0, 0.35)
    light = lerp(pal["smoke_light"], np.array([176.0, 164.0, 152.0], dtype=np.float32) / 255.0, 0.42)
    if mode == "ember":
        light = lerp(light, pal["hot"], 0.10)

    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.12, p) * (1.0 - smoothstep(0.50, 1.0, p))
        grow = ease_out(min(1.0, p / 0.72))
        n1 = fbm(x * 3.2 + seed * 0.2 + p * 0.55, y * 3.2 - p * 0.45 + seed * 0.1, seed, 4)
        n2 = fbm(x * 7.0 - p * 0.8, y * 7.0 + p * 0.9, seed + 13, 3)
        f = np.full_like(x, -1.0)
        for (bx, by, br, drift, aspect) in puffs:
            cx = bx + drift * grow * (0.6 if mode != "column" else 0.5) + 0.025 * np.sin(p * 4.0 + by * 9.0)
            cy = by - (0.14 if mode == "column" else 0.05) * grow + 0.02 * np.sin(p * 3.0 + bx * 11.0)
            rad = br * (0.42 + 0.78 * grow)
            rx = rad if aspect <= 0.75 else rad / max(0.45, aspect ** 0.5)
            ry = rad * aspect
            if mode == "column":
                rx = rad * (0.62 + 0.35 * clamp01((by + 0.65) / 1.3))
                ry = rad * 0.86
            d = np.sqrt(((x - cx) / rx) ** 2 + ((y - cy) / ry) ** 2)
            g = 1.0 - d + (n1 - 0.5) * 0.72 + (n2 - 0.5) * 0.22
            f = np.maximum(f, g)
        dens = smoothstep(0.0, 0.34, f) * env
        a = clamp01(dens * 0.96)
        # 左上受光、右下压暗，再叠湍流，让烟团有体积感
        shade = clamp01(0.42 + 0.46 * (y + 0.15) - 0.20 * x + 0.36 * (n2 - 0.5) + 0.12 * (n1 - 0.5))
        rgb = ramp(shade, [(0.10, dark), (0.52, lerp(dark, light, 0.62)), (0.92, light)])
        if mode == "ember":
            ember = np.exp(-((x / 0.40) ** 2 + ((y + 0.24) / 0.24) ** 2)) * (0.5 + 0.5 * n2) * env
            rgb, a = add_glow(rgb, a, pal["mid"], ember * 0.55)
            rgb, a = add_glow(rgb, a, pal["hot"], ember * ember * 0.45)
        return finish(rgb, a)

    return frame


# ── 雷电 ────────────────────────────────────────────────────────────────

def _jag_path(rng, x0, y0, x1, y1, steps=9, wander=0.18):
    pts = [(x0, y0)]
    for s in range(1, steps):
        t = s / steps
        bx = lerp(x0, x1, t)
        by = lerp(y0, y1, t)
        # 垂直方向偏移
        dx, dy = x1 - x0, y1 - y0
        ln = math.hypot(dx, dy) + 1e-6
        off = (rng.random() - 0.5) * 2.0 * wander * (0.4 + 0.6 * t)
        pts.append((bx - dy / ln * off, by + dx / ln * off))
    pts.append((x1, y1))
    return pts


def fx_lightning(pal, seed, mode="strike"):
    x, y, r, ang = base_grid()

    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.06, p) * (1.0 - smoothstep(0.55, 1.0, p))
        flick = 0.78 + 0.22 * math.sin(i * 2.7 + seed) + (0.12 if i in (3, 4, 8) else 0.0)
        flick = max(0.55, min(1.15, flick))
        rgb, a = new_layer()
        img, d = pil_canvas()
        img_glow, dg = pil_canvas()
        rng = random.Random(seed | (i // 2) * 137)

        if mode == "strike":
            # 落雷：上 → 下，带两条分叉，底部落点炸开
            strike = (0.08, -0.58)
            pts = _jag_path(rng, 0.02, 0.96, strike[0], strike[1], 11, 0.26)
            paths = [pts]
            for f in (0.25, 0.45, 0.62):
                k = int(len(pts) * f)
                bx, by = pts[k]
                ex = bx + rng.uniform(-0.46, 0.46)
                ey = by - rng.uniform(0.14, 0.34)
                paths.append(_jag_path(rng, bx, by, ex, ey, 5, 0.10))
            impact = strike
        elif mode == "chain":
            paths = []
            for k in range(3):
                a0 = (k * 2.1 + seed) % math.tau
                x0, y0 = 0.70 * math.cos(a0), 0.70 * math.sin(a0)
                a1 = a0 + math.pi + rng.uniform(-0.7, 0.7)
                x1, y1 = 0.55 * math.cos(a1), 0.55 * math.sin(a1)
                paths.append(_jag_path(rng, x0, y0, x1, y1, 8, 0.16))
            impact = (0.0, 0.0)
        elif mode == "orb":
            paths = []
            for k in range(6):
                a0 = k / 6 * math.tau + rng.uniform(-0.2, 0.2) + p * 1.2
                r0 = 0.10
                r1 = 0.44 + 0.22 * rng.random()
                x0, y0 = r0 * math.cos(a0), r0 * math.sin(a0)
                x1, y1 = r1 * math.cos(a0 + rng.uniform(-0.5, 0.5)), r1 * math.sin(a0 + rng.uniform(-0.5, 0.5))
                paths.append(_jag_path(rng, x0, y0, x1, y1, 5, 0.10))
            impact = (0.0, 0.0)
        else:  # burst
            paths = []
            for k in range(9):
                a0 = k / 9 * math.tau + rng.uniform(-0.2, 0.2)
                r1 = 0.36 + 0.28 * rng.random()
                x0, y0 = 0.06 * math.cos(a0), 0.06 * math.sin(a0)
                x1, y1 = r1 * math.cos(a0 + rng.uniform(-0.3, 0.3)), r1 * math.sin(a0 + rng.uniform(-0.3, 0.3))
                paths.append(_jag_path(rng, x0, y0, x1, y1, 5, 0.10))
            impact = (0.0, 0.0)

        blue = C("#7fd4ff")
        violet = C("#9a7bff")
        core = C("#ffffff")
        # 底光遮罩
        gm = Image.new("L", (SIZE * SS, SIZE * SS), 0)
        gd = ImageDraw.Draw(gm)
        for pts in paths:
            draw_line(gd, pts, 255, width=10.0 * SS)
        gm = gm.resize((SIZE, SIZE), Image.Resampling.LANCZOS).filter(ImageFilter.GaussianBlur(5.5))
        ga = np.asarray(gm, dtype=np.float32) / 255.0 * env * flick
        rgb, a = add_glow(rgb, a, blue, ga * 0.75)
        # 中层 / 核心
        for pts in paths:
            draw_line(d, pts, rgb255(lerp(violet, blue, 0.5), 0.85), width=5.4)
            draw_line(d, pts, rgb255(blue, 0.95), width=3.2)
            draw_line(d, pts, rgb255(core, 1.0), width=1.4)
        # 电弧周围细碎火花
        for k in range(14):
            aa = rng.random() * math.tau
            dist = 0.25 + rng.random() * 0.55
            cx, cy = impact[0] + math.cos(aa) * dist, impact[1] + math.sin(aa) * dist
            draw_ellipse(d, cx, cy, 0.016, 0.016, fill=rgb255(core, 0.85))
        lrgb, la = pil_to_layer(img)
        rgb, a = over(rgb, a, lrgb, la * env * flick)

        if mode == "orb":
            # 球心：白热核心 + 蓝色包层
            orb = np.exp(-((r / 0.19) ** 2.2)) * env * flick
            rgb, a = add_glow(rgb, a, blue, orb * 0.95)
            rgb, a = add_glow(rgb, a, core, np.exp(-((r / 0.085) ** 2)) * env * 1.1)
        if mode in ("strike", "burst", "chain"):
            ix, iy = impact
            d2 = (x - ix) ** 2 + (y - iy) ** 2
            flash = np.exp(-(d2 / (0.09 + 0.10 * (1.0 - p)) ** 2)) * env * 1.2
            rgb, a = add_glow(rgb, a, blue, flash * 0.9)
            rgb, a = add_glow(rgb, a, core, flash * 0.55)
            # 地面小电环
            ring = np.exp(-((np.sqrt(d2) - (0.10 + 0.36 * ease_out(p))) / 0.028) ** 2) * env * (1.0 - p) * 0.9
            rgb, a = add_glow(rgb, a, blue, ring * 0.75)
        return finish(rgb, a)

    return frame


# ── 火花 / 余烬 ──────────────────────────────────────────────────────────

def fx_sparks(pal, seed, mode="metal"):
    rgb0, a0 = new_layer()

    def frame(i):
        p = i / (FRAMES - 1)
        rgb, a = new_layer()
        x, y, r, ang = base_grid()
        rng = random.Random(seed | 88)
        if mode == "embers":
            # 无缝循环的漂浮余烬：圆环上绕行的轻柔火星
            pp = i / FRAMES
            for k in range(30):
                a0 = rng.random() * math.tau
                r0 = 0.16 + 0.62 * rng.random()
                sp = 0.5 + 0.5 * rng.random()
                aa = a0 + pp * math.tau * sp
                cx = math.cos(aa) * r0
                cy = math.sin(aa) * r0 + 0.12 * math.sin(pp * math.tau * 2 + k)
                sz = 0.012 + 0.016 * rng.random()
                flick = 0.55 + 0.45 * math.sin(pp * math.tau * (1 + k % 3) + k)
                col = lerp(pal["spark_b"], pal["spark_a"], rng.random() * 0.5 + 0.5 * flick)
                img, d = pil_canvas()
                draw_ellipse(d, cx, cy, sz * 2.6, sz * 2.6, fill=rgb255(pal["mid"], 0.25 * flick))
                draw_ellipse(d, cx, cy, sz, sz, fill=rgb255(col, 0.95 * flick))
                pr, pa = pil_to_layer(img)
                rgb, a = over(rgb, a, pr, pa)
            # 底部微弱暖光
            glow = np.exp(-((r / 0.6) ** 2)) * 0.12
            rgb, a = add_glow(rgb, a, pal["mid"], glow)
            return finish(rgb, a)

        env = smoothstep(0.0, 0.05, p) * (1.0 - smoothstep(0.55, 1.0, p))
        img, d = pil_canvas()
        n = 40 if mode != "weld" else 30
        for k in range(n):
            aa = rng.random() * math.tau
            if mode == "fountain":
                aa = -math.pi * 0.15 - rng.random() * math.pi * 0.7
                aa = -math.pi / 2 + (rng.random() - 0.5) * 1.5
                speed = 0.55 + 0.75 * rng.random()
                grav = 0.55
            elif mode == "spray":
                speed = 0.35 + 0.65 * rng.random()
                grav = 0.12
            elif mode == "weld":
                speed = 0.30 + 0.55 * rng.random()
                grav = 0.30
            else:
                speed = 0.40 + 0.70 * rng.random()
                grav = 0.38
            delay = rng.random() * 0.14
            q = max(0.0, min(1.0, (p - delay) / (0.86 - delay)))
            dist = speed * (1.0 - (1.0 - q) ** 2)
            cx = math.cos(aa) * dist
            cy = math.sin(aa) * dist - grav * q * q * 0.7
            if abs(cx) > 0.98 or abs(cy) > 0.98 or q <= 0.01:
                continue
            # 尾巴朝来向
            tx = cx - math.cos(aa) * (0.06 + 0.11 * speed) * (0.4 + 0.6 * q)
            ty = cy - math.sin(aa) * (0.06 + 0.11 * speed) * (0.4 + 0.6 * q) + grav * 0.12 * q
            alpha = env * (1.0 - smoothstep(0.72, 1.0, q)) * (0.6 + 0.4 * rng.random())
            col = lerp(pal["spark_b"], pal["spark_a"], q * 0.8 + 0.2 * rng.random())
            draw_line(d, [(tx, ty), (cx, cy)], rgb255(col, alpha * 0.35), width=3.4)
            draw_line(d, [(tx, ty), (cx, cy)], rgb255(col, alpha * 0.92), width=1.4)
            draw_ellipse(d, cx, cy, 0.015, 0.015, fill=rgb255(pal["core"], alpha))
        lrgb, la = pil_to_layer(img)
        rgb, a = over(rgb, a, lrgb, la)
        # 中心爆闪
        flash = np.exp(-((r / (0.10 + 0.24 * p)) ** 2)) * smoothstep(0.20, 0.0, p) * 0.9
        rgb, a = add_glow(rgb, a, pal["hot"], flash)
        rgb, a = add_glow(rgb, a, pal["core"], flash * 0.5)
        return finish(rgb, a)

    return frame


# ── 熔岩 / 等离子 / 冰霜 / 热闪 ─────────────────────────────────────────

def fx_lava(pal, seed, mode="splash"):
    x, y, r, ang = base_grid()
    rng = random.Random(seed | 606)

    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.08, p) * (1.0 - smoothstep(0.55, 1.0, p))
        rgb, a = new_layer()
        img, d = pil_canvas()
        if mode == "splash":
            # 从中心向四周喷熔岩：亮核 + 熔岩块 + 拖尾
            rr = r / (0.25 + 0.58 * ease_out(p))
            n = fbm(x * 4.0 + seed, y * 4.0, seed, 3)
            core = np.exp(-(rr ** 2.4)) * env * (0.7 + 0.5 * n)
            rgb, a = add_glow(rgb, a, pal["mid"], core * 0.9)
            rgb, a = add_glow(rgb, a, pal["hot"], np.exp(-(rr * 1.8) ** 2) * env * 0.9)
            rgb, a = add_glow(rgb, a, pal["core"], np.exp(-(rr * 3.0) ** 2) * env * 0.8)
            for k in range(14):
                aa = rng.random() * math.tau
                sp = 0.45 + 0.5 * rng.random()
                dist = 0.05 + sp * ease_out(min(1.0, p / 0.7))
                cx, cy = math.cos(aa) * dist, math.sin(aa) * dist - 0.16 * p * p
                sz = 0.025 + 0.05 * rng.random()
                pts = []
                for v in range(6):
                    va = v / 6 * math.tau + rng.random() * 0.3
                    rr2 = sz * (0.7 + 0.5 * rng.random())
                    pts.append((cx + rr2 * math.cos(va), cy + rr2 * math.sin(va)))
                draw_poly(d, pts, fill=rgb255(pal["hot"], 0.95), outline=rgb255(pal["deep"], 1.0), width=1.0)
                draw_ellipse(d, cx - sz * 0.2, cy + sz * 0.2, sz * 0.35, sz * 0.28, fill=rgb255(pal["core"], 0.9))
                # 拖尾
                draw_line(d, [(cx * 0.86, cy * 0.86), (cx, cy)], rgb255(pal["mid"], 0.65), width=2.2)
        else:  # fountain
            # 熔岩喷泉：自下而上
            # 底池
            pool = np.exp(-(((x / 0.50) ** 2 + ((y + 0.62) / 0.12) ** 2))) * env
            rgb, a = add_glow(rgb, a, pal["mid"], pool * 0.9)
            rgb, a = add_glow(rgb, a, pal["hot"], pool * 0.5)
            for k in range(26):
                col_t = rng.random()
                vx = rng.uniform(-0.34, 0.34)
                vy = rng.uniform(0.75, 1.35)
                delay = rng.random() * 0.18
                q = max(0.0, min(1.0, (p - delay) / (0.82 - delay)))
                cx = vx * q
                cy = -0.58 + vy * (1.0 - (1.0 - q) ** 1.8) - 0.42 * q * q
                if q <= 0.01:
                    continue
                sz = (0.018 + 0.035 * rng.random()) * (1.0 - 0.35 * q)
                # 拖尾
                px0 = vx * max(0.0, q - 0.12)
                py0 = -0.58 + vy * (1.0 - (1.0 - max(0.0, q - 0.12)) ** 1.8) - 0.42 * (max(0.0, q - 0.12) ** 2)
                draw_line(d, [(px0, py0), (cx, cy)], rgb255(pal["mid"], 0.55 * env), width=3.2)
                draw_line(d, [(px0, py0), (cx, cy)], rgb255(pal["hot"], 0.9 * env), width=1.4)
                draw_ellipse(d, cx, cy, sz, sz * 1.15, fill=rgb255(pal["core"], 0.95 * env), outline=rgb255(pal["deep"], env), width=0.8)
            # 中心喷柱
            col = np.exp(-(((x) / (0.12 + 0.10 * p)) ** 2)) * smoothstep(-0.58, -0.25, y) * smoothstep(0.25 + 0.45 * ease_out(p), 0.05, y)
            n = fbm(x * 5.5, y * 3.0 + p * 3.0 + seed, seed, 3)
            rgb, a = add_glow(rgb, a, pal["mid"], clamp01(col * (0.4 + 0.7 * n)) * env * 0.8)
            rgb, a = add_glow(rgb, a, pal["core"], clamp01(col * n * 0.7) * env * 0.7)
        lrgb, la = pil_to_layer(img)
        rgb, a = over(rgb, a, lrgb, la)
        return finish(rgb, a)

    return frame


def fx_plasma(pal, seed):
    x, y, r, ang = base_grid()
    rng = random.Random(seed | 414)

    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.07, p) * (1.0 - smoothstep(0.55, 1.0, p))
        R = 0.12 + 0.78 * ease_out(min(1.0, p / 0.65))
        rgb, a = new_layer()
        n = fbm(x * 4.0 + seed, y * 4.0, seed, 3)
        # 核心白闪
        core = np.exp(-((r / (0.10 + 0.22 * p)) ** 2)) * env
        rgb, a = add_glow(rgb, a, pal["hot"], core * 0.9)
        rgb, a = add_glow(rgb, a, pal["core"], core * core * 0.8)
        # 等离子主环
        ring = np.exp(-((np.abs(r - R) / 0.035) ** 2)) * env * (0.6 + 0.5 * n)
        rgb, a = add_glow(rgb, a, pal["hot"], ring * 1.15)
        rgb, a = add_glow(rgb, a, pal["core"], ring * ring * 0.75)
        # 外圈细环 + 放射状电弧
        ring2 = np.exp(-((np.abs(r - R * 1.16) / 0.014) ** 2)) * env * (1.0 - p) * 0.7
        rgb, a = add_glow(rgb, a, pal["mid"], ring2)
        img, d = pil_canvas()
        for k in range(14):
            aa = rng.random() * math.tau
            r0, r1 = R * (0.95 + 0.1 * rng.random()), R * (1.1 + 0.25 * rng.random())
            pts = _jag_path(rng, r0 * math.cos(aa), r0 * math.sin(aa), min(0.94, r1) * math.cos(aa), min(0.94, r1) * math.sin(aa), 4, 0.035)
            draw_line(d, pts, rgb255(pal["hot"], 0.85 * env), width=2.0)
            draw_line(d, pts, rgb255(pal["core"], 0.95 * env), width=0.9)
        lrgb, la = pil_to_layer(img)
        rgb, a = over(rgb, a, lrgb, la)
        return finish(rgb, a)

    return frame


def fx_thermal_flash(pal, seed):
    x, y, r, ang = base_grid()
    rng = random.Random(seed | 808)

    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.05, p) * (1.0 - smoothstep(0.42, 1.0, p))
        rgb, a = new_layer()
        n = fbm(x * 3.0 + seed + p * 2, y * 3.0, seed, 3)
        grow = 0.14 + 0.72 * ease_out(min(1.0, p / 0.45))
        glow = np.exp(-((r / grow) ** 2.2)) * env
        rgb, a = add_glow(rgb, a, pal["mid"], glow * 0.9)
        rgb, a = add_glow(rgb, a, pal["hot"], glow * (0.7 + 0.5 * n) * 0.75)
        rgb, a = add_glow(rgb, a, pal["core"], np.exp(-((r / (grow * 0.48)) ** 2)) * env * 0.95)
        # 热浪环
        ring_r = 0.14 + 0.78 * ease_out(p)
        ring = np.exp(-((np.abs(r - ring_r) / 0.028) ** 2)) * env * (1.0 - p) * 0.8
        rgb, a = add_glow(rgb, a, pal["hot"], ring)
        # 热纹亮斑
        img, d = pil_canvas()
        for k in range(18):
            aa = rng.random() * math.tau
            dist = rng.random() * 0.55
            cx, cy = math.cos(aa) * dist, math.sin(aa) * dist
            sz = 0.02 + 0.04 * rng.random()
            draw_line(d, [(cx * 0.6, cy * 0.6), (cx, cy)], rgb255(pal["core"], 0.55 * env), width=1.4)
            draw_ellipse(d, cx, cy, sz, sz, fill=rgb255(pal["hot"], 0.5 * env))
        lrgb, la = pil_to_layer(img)
        rgb, a = over(rgb, a, lrgb, la)
        return finish(rgb, a)

    return frame


def fx_frost(seed):
    x, y, r, ang = base_grid()
    rng = random.Random(seed | 241)

    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.08, p) * (1.0 - smoothstep(0.55, 1.0, p))
        rgb, a = new_layer()
        n = fbm(x * 4.2 + seed, y * 4.2, seed + 5, 4)
        mist = np.exp(-((r / (0.32 + 0.46 * ease_out(p))) ** 2)) * (0.45 + 0.55 * n) * env
        rgb, a = add_glow(rgb, a, C("#a8e8ff"), mist * 0.45)
        img, d = pil_canvas()
        # 冰晶：从中心射出的六棱长片
        for k in range(11):
            aa = k / 11 * math.tau + rng.uniform(-0.2, 0.2)
            grow = ease_out(min(1.0, p / 0.52))
            r_out = (0.26 + 0.58 * rng.random()) * grow
            if r_out < 0.08:
                continue
            wid = 0.035 + 0.055 * rng.random()
            ca, sa = math.cos(aa), math.sin(aa)
            tip = (ca * r_out, sa * r_out)
            bx, by = ca * r_out * 0.22, sa * r_out * 0.22
            side = (-sa * wid * r_out, ca * wid * r_out)
            pts = [
                (bx + side[0], by + side[1]),
                (tip[0], tip[1]),
                (bx - side[0], by - side[1]),
            ]
            draw_poly(d, pts, fill=rgb255(lerp(C("#c8f2ff"), C("#ffffff"), 0.5 * rng.random()), 0.62 * env),
                      outline=rgb255(C("#e9fbff"), 0.95 * env), width=1.3)
            draw_line(d, [(bx, by), tip], rgb255(C("#ffffff"), 0.85 * env), width=0.9)
        # 中心冰雾团
        draw_ellipse(d, 0, 0, 0.16 + 0.20 * p, 0.16 + 0.20 * p, fill=rgb255(C("#dff6ff"), 0.22 * env))
        for k in range(18):
            aa = rng.random() * math.tau
            dist = rng.random() * (0.28 + 0.56 * ease_out(p))
            sz = 0.01 + 0.018 * rng.random()
            draw_ellipse(d, math.cos(aa) * dist, math.sin(aa) * dist, sz, sz, fill=rgb255(C("#ffffff"), 0.85 * env * (1.0 - p * 0.5)))
        lrgb, la = pil_to_layer(img)
        rgb, a = over(rgb, a, lrgb, la)
        return finish(rgb, a)

    return frame


# ── 特效清单（写实 30 套） ────────────────────────────────────────────────

EFFECTS = []


def _add(key, zh, en, accent, fn, args=None, flat=False, loop=False, world=2.1, add=True):
    EFFECTS.append(
        dict(
            style="realistic",
            key=f"style:realistic/{key}",
            zh=zh,
            en=en,
            accent=accent,
            fn=fn,
            args=args or {},
            flat=flat,
            loop=loop,
            world=world,
            add=add,
        )
    )


# 火球爆炸 ×5
_add("flame-burst", "写实·烈焰爆裂", "Realistic Flame Burst", [255, 128, 32], "fireball", {"pal": "orange", "seed": 11})
_add("oil-blast", "写实·油火爆裂", "Realistic Fuel Blast", [255, 92, 36], "fireball", {"pal": "oil", "seed": 23, "heavy_smoke": True})
_add("white-burst", "写实·白磷爆燃", "Realistic White Phosphorus Burst", [255, 234, 170], "fireball", {"pal": "white", "seed": 37})
_add("blue-blast", "写实·蓝焰爆裂", "Realistic Blue Flame Blast", [116, 196, 255], "fireball", {"pal": "blue", "seed": 41})
_add("lava-blast", "写实·熔岩爆发", "Realistic Lava Burst", [255, 110, 32], "fireball", {"pal": "lava", "seed": 53, "chunks": True})

# 地面震波 ×4（贴地）
_add("dust-shock", "写实·尘爆震波", "Realistic Dust Shockwave", [196, 170, 136], "ground_shock", {"pal": "orange", "seed": 61, "mode": "dust"}, flat=True, world=3.2)
_add("air-shock", "写实·气浪冲击", "Realistic Air Blast Wave", [206, 226, 244], "ground_shock", {"pal": "blue", "seed": 67, "mode": "air"}, flat=True, world=3.0)
_add("scorch-wave", "写实·焦土热浪", "Realistic Scorch Heatwave", [255, 138, 48], "ground_shock", {"pal": "lava", "seed": 71, "mode": "dust"}, flat=True, world=3.2)
_add("frost-wave", "写实·冰霜震波", "Realistic Frost Shockwave", [158, 224, 255], "ground_shock", {"pal": "blue", "seed": 73, "mode": "air"}, flat=True, world=3.0)

# 地裂 ×3（贴地）
_add("lava-crack", "写实·熔岩地裂", "Realistic Lava Fissure", [255, 122, 30], "ground_cracks", {"pal": "lava", "seed": 79, "glow": "#ff7a18"}, flat=True, world=3.2)
_add("ember-crack", "写实·焦黑地裂", "Realistic Ember Fissure", [255, 96, 28], "ground_cracks", {"pal": "oil", "seed": 83, "glow": "#ff5e18"}, flat=True, world=3.2)
_add("volt-crack", "写实·雷霆地裂", "Realistic Thunder Fissure", [120, 196, 255], "ground_cracks", {"pal": "blue", "seed": 89, "glow": "#66bcff"}, flat=True, world=3.2)

# 烟雾 ×4
_add("smoke-burst", "写实·浓烟爆散", "Realistic Smoke Burst", [120, 106, 96], "smoke", {"pal": "orange", "seed": 97, "mode": "burst"}, world=2.3, add=False)
_add("smoke-column", "写实·灰白烟柱", "Realistic Smoke Column", [148, 144, 138], "smoke", {"pal": "white", "seed": 101, "mode": "column"}, world=2.6, add=False)
_add("dust-puff", "写实·尘雾爆开", "Realistic Dust Cloud", [166, 138, 108], "smoke", {"pal": "orange", "seed": 103, "mode": "dust"}, world=2.5, add=False)
_add("ember-smoke", "写实·余火黑烟", "Realistic Ember Smoke", [255, 102, 34], "smoke", {"pal": "oil", "seed": 107, "mode": "ember"}, world=2.3, add=False)

# 雷电 ×4
_add("thunder-strike", "写实·落雷", "Realistic Thunder Strike", [128, 200, 255], "lightning", {"pal": "blue", "seed": 113, "mode": "strike"})
_add("chain-arc", "写实·链式电弧", "Realistic Chain Arc", [148, 210, 255], "lightning", {"pal": "blue", "seed": 127, "mode": "chain"})
_add("plasma-orb", "写实·电浆球", "Realistic Plasma Orb", [120, 196, 255], "lightning", {"pal": "blue", "seed": 131, "mode": "orb"})
_add("static-burst", "写实·静电爆裂", "Realistic Static Burst", [170, 220, 255], "lightning", {"pal": "blue", "seed": 137, "mode": "burst"})

# 火花 ×4
_add("metal-sparks", "写实·金属火花", "Realistic Metal Sparks", [255, 192, 96], "sparks", {"pal": "orange", "seed": 139, "mode": "metal"})
_add("weld-sparks", "写实·焊接火花", "Realistic Welding Sparks", [200, 232, 255], "sparks", {"pal": "blue", "seed": 149, "mode": "weld"})
_add("ember-drift", "写实·余烬飘散", "Realistic Drifting Embers", [255, 132, 42], "sparks", {"pal": "orange", "seed": 151, "mode": "embers"}, loop=True)
_add("spark-spray", "写实·火星喷溅", "Realistic Spark Spray", [255, 112, 42], "sparks", {"pal": "lava", "seed": 157, "mode": "spray"})

# 熔岩 / 等离子 / 热闪 / 冰霜 / 火柱 ×6
_add("lava-splash", "写实·熔岩飞溅", "Realistic Lava Splash", [255, 112, 36], "lava", {"pal": "lava", "seed": 163, "mode": "splash"})
_add("lava-fountain", "写实·熔岩喷泉", "Realistic Lava Fountain", [255, 104, 30], "lava", {"pal": "lava", "seed": 167, "mode": "fountain"})
_add("plasma-pulse", "写实·等离子脉冲", "Realistic Plasma Pulse", [126, 188, 255], "plasma", {"pal": "blue", "seed": 173}, flat=True, world=3.2)
_add("heat-flash", "写实·热能爆闪", "Realistic Thermal Flash", [255, 164, 72], "thermal", {"pal": "white", "seed": 179})
_add("frost-burst", "写实·霜冻爆裂", "Realistic Frost Burst", [166, 228, 255], "frost", {"seed": 181})
_add("fire-pillar", "写实·火柱喷发", "Realistic Fire Pillar", [255, 120, 34], "fireball", {"pal": "orange", "seed": 191, "pillar": True})


def make_frames(spec):
    name = spec["fn"]
    args = spec["args"]
    if name == "fireball":
        pal = PAL[args["pal"]]
        fn = fx_fireball(
            pal,
            args["seed"],
            chunks=args.get("chunks", False),
            heavy_smoke=args.get("heavy_smoke", False),
            pillar=args.get("pillar", False),
        )
    elif name == "ground_shock":
        fn = fx_ground_shock(PAL[args["pal"]], args["seed"], args.get("mode", "dust"))
    elif name == "ground_cracks":
        fn = fx_ground_cracks(PAL[args["pal"]], args["seed"], C(args["glow"]))
    elif name == "smoke":
        fn = fx_smoke(PAL[args["pal"]], args["seed"], args.get("mode", "burst"))
    elif name == "lightning":
        fn = fx_lightning(PAL[args["pal"]], args["seed"], args.get("mode", "strike"))
    elif name == "sparks":
        fn = fx_sparks(PAL[args["pal"]], args["seed"], args.get("mode", "metal"))
    elif name == "lava":
        fn = fx_lava(PAL[args["pal"]], args["seed"], args.get("mode", "splash"))
    elif name == "plasma":
        fn = fx_plasma(PAL[args["pal"]], args["seed"])
    elif name == "thermal":
        fn = fx_thermal_flash(PAL[args["pal"]], args["seed"])
    elif name == "frost":
        fn = fx_frost(args["seed"])
    else:
        raise ValueError(f"unknown realistic fn: {name}")
    return [fn(i) for i in range(FRAMES)]