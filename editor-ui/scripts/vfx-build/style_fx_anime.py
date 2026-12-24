"""二次元 / 动漫风格特效：粗描边、平涂色块、纯白高光、速度线、漫画烟与夸张星爆。

全部 30 套使用 2 倍超采样 PIL 绘制后并入 128 像素序列帧；
运行时同一张图集按 billboard 或贴地（flat）绘制。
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
    arc_band_pts,
    base_grid,
    blur_mask,
    circle_pts,
    clamp01,
    draw_arc,
    draw_ellipse,
    draw_line,
    draw_poly,
    ease_out,
    fbm,
    finish,
    lerp,
    nstar_pts,
    over,
    pil_canvas,
    pil_to_layer,
    ramp,
    rgb255,
    rot_pts,
    smoothstep,
    star_pts,
)


OUT = (26, 18, 46, 246)
OUT_SOFT = (26, 18, 46, 165)


def _rgba(c, a=1.0):
    return (int(max(0, min(255, c[0]))), int(max(0, min(255, c[1]))), int(max(0, min(255, c[2]))), int(max(0, min(255, a * 255))))


def _mix(a, b, t):
    return tuple(int(round(a[k] + (b[k] - a[k]) * t)) for k in range(3))


def _overlay(rgb, a, img, alpha=1.0):
    lr, la = pil_to_layer(img)
    return over(rgb, a, lr, la * alpha)


def _speed_lines(d, rng, cx, cy, r0, r1, n, col, width=1.6, spread=0.10, alpha=0.85):
    for _ in range(n):
        aa = rng.random() * math.tau
        w = (0.5 + rng.random()) * spread
        ra = r0 * (0.6 + 0.5 * rng.random())
        rb = r1 * (0.85 + 0.25 * rng.random())
        pts = [(cx + ra * math.cos(aa), cy + ra * math.sin(aa)),
               (cx + rb * math.cos(aa), cy + rb * math.sin(aa)),
               (cx + rb * 0.96 * math.cos(aa + w), cy + rb * 0.96 * math.sin(aa + w)),
               (cx + ra * math.cos(aa + w * 0.25), cy + ra * math.sin(aa + w * 0.25))]
        draw_poly(d, pts, fill=_rgba(col, alpha))


def _crescent_pts(mid, half, r_out, r_in, sy=1.0, taper=0.8, n=40):
    pts = arc_band_pts(r_out, r_in, mid - half, mid + half, n=n, taper=taper)
    return [(x, y * sy) for x, y in pts]


def _draw_crescent(d, mid, half, r_out, r_in, col, bright, outline=OUT, sy=1.0, width=2.6, glow_col=None):
    if half < 0.03:
        return
    outer = arc_band_pts(r_out, r_in, mid - half, mid + half, n=36, taper=0.65)
    outer = [(x, y * sy) for x, y in outer]
    if glow_col is not None:
        for off in (0.05, 0.0):
            gl = arc_band_pts(r_out + off + 0.05, r_in - 0.03, mid - half, mid + half, n=36, taper=0.65)
            gl = [(x, y * sy) for x, y in gl]
            draw_poly(d, gl, fill=_rgba(glow_col, 0.22))
    # 粗描边 + 平涂
    draw_poly(d, outer, fill=outline, outline=outline, width=width + 4.0)
    inner = arc_band_pts(r_out - 0.025, r_in + 0.02, mid - half * 0.94, mid + half * 0.94, n=36, taper=0.68)
    inner = [(x, y * sy) for x, y in inner]
    draw_poly(d, inner, fill=_rgba(col, 1.0))
    # 亮色刃口（靠外缘）与纯白高光
    hot = arc_band_pts(r_out - 0.03, lerp(r_out, r_in, 0.52), mid - half * 0.86, mid + half * 0.86, n=36, taper=0.72)
    hot = [(x, y * sy) for x, y in hot]
    draw_poly(d, hot, fill=_rgba(bright, 0.95))
    core = arc_band_pts(r_out - 0.055, lerp(r_out, r_in, 0.70), mid - half * 0.62, mid + half * 0.62, n=30, taper=0.8)
    core = [(x, y * sy) for x, y in core]
    draw_poly(d, core, fill=_rgba((255, 255, 255), 0.96))


def fx_slash(pal, seed, variant="single"):
    """月牙斩 / 十字斩 / 居合 / 水刃 / 风刃 / 水墨 / 暗影 / 落樱斩。"""
    rng = random.Random(seed | 3)

    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.07, p) * (1.0 - smoothstep(0.55, 1.0, p))
        rgb = np.zeros((SIZE, SIZE, 3), dtype=np.float32)
        a = np.zeros((SIZE, SIZE), dtype=np.float32)
        x, y, r, ang = base_grid()
        # 干净的平涂辉光背景（不用模糊，保持赛璐璐感）
        g = np.exp(-((r / 0.62) ** 2.0)) * env * 0.30
        rgb, a = add_glow(rgb, a, pal["glow"], g)

        img, d = pil_canvas()
        t = clamp01(p / (0.46 if variant != "cross" else 0.52))
        sweep = ease_out(t)
        fade = 1.0 - smoothstep(0.58, 1.0, p)
        if variant == "cross":
            _draw_crescent(d, math.radians(52), math.radians(84) * sweep, 0.98, 0.48, pal["main"], pal["bright"], glow_col=pal["glow"])
            t2 = clamp01((p - 0.16) / 0.46)
            if t2 > 0:
                _draw_crescent(d, math.radians(128), math.radians(82) * ease_out(t2), 0.98, 0.48, pal["main2"], pal["bright2"], glow_col=pal["glow"])
            if p > 0.25:
                # 交点十字闪光
                k = smoothstep(0.2, 0.36, p) * (1.0 - smoothstep(0.5, 0.8, p))
                cx0, cy0 = 0.10, 0.02
                draw_poly(d, star_pts(cx0, cy0, 0.30 * (0.5 + 0.5 * k), 0.07 * (0.5 + 0.5 * k), 4, 0.3), fill=_rgba((255, 255, 255), 0.95 * k), outline=OUT, width=2.0)
        elif variant == "iai":
            # 居合：先一道极细横光，再展开宽月牙
            _draw_crescent(d, math.radians(6), math.radians(150) * sweep, 1.12, 0.60, pal["main"], pal["bright"], sy=0.36, glow_col=pal["glow"])
            if p > 0.28:
                k = clamp01((p - 0.28) / 0.22)
                _draw_crescent(d, math.radians(-4), math.radians(160) * k, 1.08, 0.54, pal["main2"], pal["bright2"], sy=0.30, glow_col=pal["glow"])
        elif variant == "water":
            _draw_crescent(d, math.radians(60), math.radians(98) * sweep, 0.98, 0.50, pal["main"], pal["bright"], glow_col=pal["glow"])
            # 水滴
            for k in range(14):
                aa = rng.uniform(math.radians(10), math.radians(120))
                rr = (0.35 + 0.55 * rng.random()) * ease_out(min(1.0, p / 0.6))
                sz = 0.035 + 0.04 * rng.random()
                px0 = rr * math.cos(aa) + (p - 0.4) * 0.35 * math.cos(aa)
                py0 = rr * math.sin(aa) + (p - 0.4) * 0.35 * math.sin(aa)
                draw_ellipse(d, px0, py0, sz * 0.7, sz, fill=_rgba(pal["bright"], 0.9 * fade), outline=OUT, width=1.4)
        elif variant == "wind":
            for k in range(4):
                off = k * 0.16
                tt = clamp01((p - off) / 0.5)
                if tt <= 0:
                    continue
                _draw_crescent(d, math.radians(50 - k * 14), math.radians(92) * ease_out(tt), 0.98 - k * 0.08, 0.66 - k * 0.06,
                               pal["main"], pal["bright"], glow_col=pal["glow"], width=2.0)
            # 叶片状风屑
            for k in range(7):
                aa = rng.random() * math.tau
                rr = 0.25 + 0.75 * ease_out(min(1.0, p / 0.6)) * rng.random()
                lx, ly = rr * math.cos(aa), rr * math.sin(aa) * 0.8
                rot = aa + p * 2.0
                leaf = rot_pts([(lx - 0.06, ly), (lx, ly + 0.03), (lx + 0.07, ly), (lx, ly - 0.03)], rot, lx, ly)
                draw_poly(d, leaf, fill=_rgba(pal["bright"], 0.9 * fade), outline=OUT, width=1.2)
        elif variant == "ink":
            # 水墨：浓墨粗笔画 + 飞白 + 朱红落款
            half = math.radians(140) * sweep
            _draw_crescent(d, math.radians(64), half, 1.0, 0.45, (16, 14, 22), (36, 32, 44), outline=(8, 6, 12, 255), width=3.4)
            # 飞白缺口
            for k in range(5):
                aa = math.radians(64) + rng.uniform(-1.1, 1.1)
                rr = rng.uniform(0.55, 0.95)
                draw_line(d, [(rr * math.cos(aa), rr * math.sin(aa)), ((rr - 0.20) * math.cos(aa + 0.04), (rr - 0.20) * math.sin(aa + 0.04))],
                          _rgba((245, 240, 230), 0.85), width=2.6)
            for k in range(18):
                aa = rng.uniform(0, math.tau)
                dd = (0.25 + 0.75 * rng.random()) * ease_out(min(1.0, p / 0.5))
                sz = 0.015 + 0.03 * rng.random()
                draw_ellipse(d, dd * math.cos(aa), dd * math.sin(aa), sz, sz * 0.7, fill=(14, 12, 18, int(220 * fade)))
        elif variant == "shadow":
            _draw_crescent(d, math.radians(58), math.radians(102) * sweep, 0.98, 0.46, pal["main"], pal["bright"], outline=(10, 4, 24, 255), glow_col=pal["glow"], width=3.2)
            # 暗焰尾
            for k in range(10):
                aa = math.radians(20 + 95 * rng.random())
                rr = 0.45 + 0.45 * rng.random()
                sz = 0.05 + 0.05 * rng.random()
                pts = [(rr * math.cos(aa), rr * math.sin(aa)),
                       ((rr + sz * 1.8) * math.cos(aa - 0.10), (rr + sz * 1.8) * math.sin(aa - 0.10)),
                       ((rr + sz * 2.5) * math.cos(aa), (rr + sz * 2.5) * math.sin(aa)),
                       ((rr + sz * 1.8) * math.cos(aa + 0.10), (rr + sz * 1.8) * math.sin(aa + 0.10))]
                draw_poly(d, pts, fill=_rgba(pal["main2"], 0.85 * fade), outline=(12, 4, 28, 220), width=1.4)
        else:
            _draw_crescent(d, math.radians(58), math.radians(98) * sweep, 0.98, 0.50, pal["main"], pal["bright"], glow_col=pal["glow"])
            if variant == "petal":
                for k in range(12):
                    aa = rng.random() * math.tau
                    rr = (0.25 + 0.7 * ease_out(min(1.0, p / 0.6))) * (0.4 + 0.6 * rng.random())
                    _petal(d, rr * math.cos(aa), rr * math.sin(aa) - 0.15 * p, 0.045, aa + p * 3.0, pal["main2"], OUT, 1.1, 0.9 * fade)
        # 速度线 / 闪星
        if variant in ("single", "cross", "iai", "petal", "shadow"):
            _speed_lines(d, rng, 0.0, 0.0, 0.55, 1.15, 10, (255, 255, 255), width=1.5, alpha=0.55 * fade)
            for k in range(5):
                aa = rng.random() * math.tau
                rr = 0.35 + 0.6 * rng.random()
                sx, sy = rr * math.cos(aa), rr * math.sin(aa)
                sk = (0.03 + 0.035 * rng.random()) * (0.5 + 0.5 * fade)
                draw_poly(d, star_pts(sx, sy, sk, sk * 0.25, 4, aa), fill=(255, 255, 255, int(245 * fade)), outline=OUT, width=1.0)
        # 淡出：整层乘 fade 通过 PIL 图透明处理：把 img 放到 alpha 通道
        rgb, a = _overlay(rgb, a, img, alpha=clamp01(0.25 + 0.75 * fade) if p > 0.55 else 1.0)
        return finish(rgb, a)

    return frame


def _petal(d, cx, cy, sz, rot, col, outline=OUT, width=1.2, alpha=1.0):
    pts = [(0, 0), (0.45, 0.55), (0.15, 1.15), (0.0, 0.95), (-0.18, 1.18), (-0.5, 0.55)]
    pp = [(cx + x * sz * 2.0, cy + y * sz * 2.0) for x, y in pts]
    pp = rot_pts(pp, rot, cx, cy)
    draw_poly(d, pp, fill=_rgba(col, alpha), outline=_rgba(outline[:3], outline[3] / 255.0 * alpha), width=width)


def fx_star_burst(pal, seed, variant="star"):
    """漫画星爆：夸张多角星 + 粗描边 + 平涂分层 + 放射速度线。"""
    rng = random.Random(seed | 9)

    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.06, p) * (1.0 - smoothstep(0.52, 1.0, p))
        x, y, r, ang = base_grid()
        rgb = np.zeros((SIZE, SIZE, 3), dtype=np.float32)
        a = np.zeros((SIZE, SIZE), dtype=np.float32)
        fl = np.exp(-((r / 0.55) ** 2)) * env * 0.25
        rgb, a = add_glow(rgb, a, pal["glow"], fl)
        img, d = pil_canvas()
        grow = ease_out(min(1.0, p / 0.32))
        fade = 1.0 - smoothstep(0.55, 1.0, p)
        # 外层速度线（黑+彩色双层，漫画爆炸背景）
        if p < 0.62:
            _speed_lines(d, rng, 0.0, 0.0, 0.32, 1.18, 22, (255, 255, 255), width=2.0, alpha=0.75 * env)
        npts = 9 if variant == "star" else 8
        R = (0.28 + 0.62 * grow) * (1.0 + 0.04 * math.sin(p * 22.0 + seed))
        rot = p * 0.5 + seed * 0.2
        # 外层星：主色 + 粗黑描边
        star = nstar_pts(0.0, 0.0, R, R * 0.46, npts, rot)
        draw_poly(d, star, fill=OUT, outline=OUT, width=7.0)
        draw_poly(d, nstar_pts(0.0, 0.0, R * 0.94, R * 0.45, npts, rot), fill=_rgba(pal["main"], 1.0))
        # 中层：亮色星，略微旋转错位
        if variant == "impact":
            star2 = nstar_pts(0.0, 0.0, R * 0.78, R * 0.36, npts, rot + math.pi / npts)
            draw_poly(d, star2, fill=OUT, outline=OUT, width=4.0)
            draw_poly(d, nstar_pts(0.0, 0.0, R * 0.73, R * 0.34, npts, rot + math.pi / npts), fill=_rgba(pal["bright"], 1.0))
        else:
            draw_poly(d, nstar_pts(0.0, 0.0, R * 0.70, R * 0.34, npts, rot + math.pi / npts * 0.5), fill=_rgba(pal["bright"], 1.0))
        # 内核白星
        draw_poly(d, nstar_pts(0.02, 0.02, R * 0.42, R * 0.18, 7, rot + 0.4), fill=_rgba((255, 255, 255), 1.0))
        # 外围小闪星
        for k in range(7):
            aa = rng.random() * math.tau
            rr = R * (0.7 + 0.55 * rng.random())
            sk = (0.035 + 0.04 * rng.random()) * (0.4 + 0.6 * grow) * fade
            draw_poly(d, star_pts(rr * math.cos(aa), rr * math.sin(aa), sk, sk * 0.24, 4, aa), fill=(255, 255, 255, int(240 * fade)), outline=OUT, width=1.2)
        rgb, a = _overlay(rgb, a, img)
        return finish(rgb, a)

    return frame


def fx_orb(pal, seed, mode="chi"):
    """气弹 / 暗球：带粗描边的球形弹体 + 拖尾 + 高光。"""
    rng = random.Random(seed | 13)

    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.06, p) * (1.0 - smoothstep(0.68, 1.0, p))
        x, y, r, ang = base_grid()
        rgb = np.zeros((SIZE, SIZE, 3), dtype=np.float32)
        a = np.zeros((SIZE, SIZE), dtype=np.float32)
        cx, cy = 0.24 - 0.42 * ease_out(p) if mode == "chi" else -0.18 + 0.30 * ease_out(p), 0.06
        rad = 0.28 + 0.16 * ease_out(min(1.0, p / 0.45)) + 0.03 * math.sin(p * 26)
        glow = np.exp(-(((x - cx) / (rad * 1.9)) ** 2 + ((y - cy) / (rad * 1.9)) ** 2)) * env * 0.35
        rgb, a = add_glow(rgb, a, pal["glow"], glow)
        img, d = pil_canvas()
        # 拖尾：向后甩的粗线 / 火焰舌
        tail = 0.85 if mode == "chi" else 0.55
        for k in range(4):
            yy = cy + (k - 1.5) * rad * 0.34
            sway = 0.05 * math.sin(p * 9 + k)
            pts = [(cx - rad * 0.45, yy - 0.02), (cx - rad * 0.45 - tail * (0.5 + 0.25 * k), yy + sway),
                   (cx - rad * 0.45 - tail * (0.45 + 0.2 * k), yy + rad * 0.22 + sway), (cx - rad * 0.35, yy + rad * 0.22)]
            draw_poly(d, pts, fill=_rgba(pal["deep"], 0.75), outline=OUT, width=2.4)
            draw_line(d, [(cx - rad * 0.5, yy + 0.03), (cx - rad * 0.5 - tail * (0.35 + 0.2 * k), yy + 0.03 + sway)],
                      _rgba(pal["bright"], 0.9), width=4.0)
        # 球体黑描边
        draw_ellipse(d, cx, cy, rad + 0.035, rad + 0.035, fill=OUT)
        draw_ellipse(d, cx, cy, rad, rad, fill=_rgba(pal["main"], 1.0))
        # 内层亮面月牙
        draw_ellipse(d, cx - rad * 0.12, cy - rad * 0.12, rad * 0.72, rad * 0.72, fill=_rgba(pal["bright"], 1.0))
        draw_ellipse(d, cx - rad * 0.22, cy - rad * 0.22, rad * 0.36, rad * 0.34, fill=_rgba((255, 255, 255), 0.98))
        # 表面小电弧 / 斑点
        for k in range(6):
            aa = rng.random() * math.tau
            dd = rad * (0.5 + 0.35 * rng.random())
            sx, sy = cx + dd * math.cos(aa), cy + dd * math.sin(aa)
            draw_poly(d, star_pts(sx, sy, 0.045, 0.012, 4, aa), fill=_rgba(pal["bright2"], 0.9), outline=OUT, width=1.0)
        # 速度线
        _speed_lines(d, rng, 0.0, 0.0, 0.55, 1.15, 9, (255, 255, 255), width=1.6, alpha=0.5 * env)
        rgb, a = _overlay(rgb, a, img)
        return finish(rgb, a)

    return frame


def fx_beam(pal, seed):
    """光束：从左侧炮口向右喷射的粗光束，粗描边 + 平涂分层 + 前缘星芒。"""
    rng = random.Random(seed | 19)

    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.08, p) * (1.0 - smoothstep(0.62, 1.0, p))
        x, y, r, ang = base_grid()
        rgb = np.zeros((SIZE, SIZE, 3), dtype=np.float32)
        a = np.zeros((SIZE, SIZE), dtype=np.float32)
        wav = 0.6 + 0.4 * np.sin(p * 30)
        band = np.exp(-((y / (0.30 + 0.04 * wav)) ** 2.0)) * smoothstep(-1.0, -0.85, x) * env
        rgb, a = add_glow(rgb, a, pal["glow"], band * 0.35)
        img, d = pil_canvas()
        ext = -0.95 + 1.9 * ease_out(min(1.0, p / 0.42))
        w = 0.26 + 0.07 * math.sin(p * 24 + seed)
        # 粗描边外壳
        draw_poly(d, [(-1.02, -w * 0.28), (ext, -w), (ext, w), (-1.02, w * 0.28)], fill=OUT, outline=OUT, width=7.0)
        draw_poly(d, [(-1.0, -w * 0.22), (ext, -w * 0.84), (ext, w * 0.84), (-1.0, w * 0.22)], fill=_rgba(pal["main"], 1.0))
        draw_poly(d, [(-1.0, -w * 0.11), (ext * 0.98, -w * 0.50), (ext * 0.98, w * 0.50), (-1.0, w * 0.11)], fill=_rgba(pal["bright"], 1.0))
        draw_line(d, [(-1.0, 0.0), (ext * 0.98, 0.0)], _rgba((255, 255, 255), 0.96), width=w * 70)
        # 炮口能量环
        mx = -0.86
        draw_ellipse(d, mx, 0.0, 0.10, w * 1.25, fill=_rgba(pal["bright2"], 0.9), outline=OUT, width=3.0)
        draw_ellipse(d, mx, 0.0, 0.05, w * 0.72, fill=(255, 255, 255, 250))
        # 前缘星芒 + 散射粒子
        for k in range(8):
            aa = rng.uniform(-0.8, 0.8)
            sx, sy = ext * 0.98, math.sin(aa) * w * 0.9
            sk = (0.05 + 0.05 * rng.random()) * (0.4 + 0.6 * ease_out(min(1.0, p / 0.4)))
            draw_poly(d, star_pts(sx + 0.02, sy, sk * 1.5, sk * 0.3, 4, p * 4), fill=_rgba((255, 255, 255), 0.9), outline=OUT, width=1.3)
        # 横向速度线
        for k in range(9):
            yy = rng.uniform(-0.75, 0.75)
            x1 = ext * rng.uniform(0.6, 0.95)
            x0 = x1 - rng.uniform(0.15, 0.4)
            draw_line(d, [(x0, yy), (x1, yy)], _rgba(pal["bright"], 0.55 * env), width=2.0)
        rgb, a = _overlay(rgb, a, img)
        return finish(rgb, a)

    return frame


def fx_magic_circle(pal, seed):
    """法阵：贴地俯视的平涂魔法阵，旋转 + 六芒星 + 符文刻度 + 呼吸发光。"""
    rng = random.Random(seed | 31)

    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.12, p) * (1.0 - smoothstep(0.72, 1.0, p))
        x, y, r, ang = base_grid()
        rgb = np.zeros((SIZE, SIZE, 3), dtype=np.float32)
        a = np.zeros((SIZE, SIZE), dtype=np.float32)
        glow = np.exp(-((r / 0.82) ** 4.0)) * env * (0.45 + 0.10 * math.sin(p * 18))
        rgb, a = add_glow(rgb, a, pal["glow"], glow * 0.8)
        img, d = pil_canvas()
        grow = ease_out(min(1.0, p / 0.25))
        rot = p * 0.9
        R = 0.88 * grow
        gold = _rgba(pal["main"], 0.95)
        hot = _rgba(pal["bright"], 0.98)
        # 外圈双环
        for rr, w, col in [(R, 4.5, OUT), (R - 0.035, 3.2, hot), (R * 0.86, 2.2, gold), (R * 0.60, 2.0, gold), (R * 0.30, 2.0, gold)]:
            draw_ellipse(d, 0, 0, rr, rr, outline=col, width=w)
        # 刻度与符文：两圈之间的短线和几何符
        for k in range(24):
            aa = rot + k / 24.0 * math.tau
            r0, r1 = R * 0.88, R * 0.97
            if k % 3 == 0:
                draw_line(d, [(r0 * math.cos(aa), r0 * math.sin(aa)), (r1 * math.cos(aa), r1 * math.sin(aa))], hot, width=3.0)
            else:
                draw_line(d, [(r0 * math.cos(aa), r0 * math.sin(aa)), (r1 * math.cos(aa), r1 * math.sin(aa))], gold, width=1.6)
        for k in range(12):
            aa = -rot + k / 12.0 * math.tau
            rr = R * 0.73
            cx, cy = rr * math.cos(aa), rr * math.sin(aa)
            # 极简符文：折线 + 小圈
            pts = [(cx - 0.035, cy - 0.035), (cx + 0.02, cy - 0.05), (cx - 0.015, cy), (cx + 0.035, cy + 0.04)]
            draw_line(d, rot_pts(pts, aa + math.pi / 2, cx, cy), gold, width=2.2)
            draw_ellipse(d, cx, cy + 0.075, 0.018, 0.018, outline=gold, width=1.8)
        # 六芒星（两三角交错，粗描边 + 亮芯）
        tri1 = [(R * 0.58 * math.cos(rot + math.pi / 2 + k * math.tau / 3), R * 0.58 * math.sin(rot + math.pi / 2 + k * math.tau / 3)) for k in range(3)]
        tri2 = [(R * 0.58 * math.cos(-rot + math.pi / 2 + k * math.tau / 3), R * 0.58 * math.sin(-rot + math.pi / 2 + k * math.tau / 3)) for k in range(3)]
        for tri in (tri1, tri2):
            draw_poly(d, tri, outline=OUT, width=5.2)
            draw_poly(d, tri, outline=gold, width=2.6)
        # 中心能量球：平涂圆 + 白高光
        pulse = 0.16 + 0.03 * math.sin(p * 22)
        draw_ellipse(d, 0, 0, pulse + 0.03, pulse + 0.03, fill=OUT)
        draw_ellipse(d, 0, 0, pulse, pulse, fill=_rgba(pal["bright"], 0.95))
        draw_ellipse(d, -pulse * 0.3, pulse * 0.3, pulse * 0.42, pulse * 0.42, fill=(255, 255, 255, 245))
        # 升起的星屑
        for k in range(10):
            aa = k / 10.0 * math.tau + rot
            rr = R * (0.35 + 0.55 * rng.random())
            sk = 0.03 + 0.03 * rng.random()
            draw_poly(d, star_pts(rr * math.cos(aa), rr * math.sin(aa), sk, sk * 0.25, 4, aa), fill=hot, outline=OUT, width=1.0)
        rgb, a = _overlay(rgb, a, img)
        return finish(rgb, a)

    return frame


def fx_thunder(pal, seed):
    """二次元雷击：粗黑描边 + 明黄平涂折线 + 白色芯 + 落点星爆。"""
    rng = random.Random(seed | 29)

    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.05, p) * (1.0 - smoothstep(0.45, 1.0, p))
        x, y, r, ang = base_grid()
        rgb = np.zeros((SIZE, SIZE, 3), dtype=np.float32)
        a = np.zeros((SIZE, SIZE), dtype=np.float32)
        flash = np.exp(-(((x - 0.05) ** 2) / 0.35 + ((y + 0.55) ** 2) / 0.18)) * env * 0.4
        rgb, a = add_glow(rgb, a, pal["glow"], flash)
        img, d = pil_canvas()
        vis = clamp01(p / 0.28)
        # 主雷：从顶部落到下方 [-0.05,-0.45]
        pts = [(0.12, 1.02)]
        steps = 9
        for k in range(1, steps + 1):
            yy = 1.02 - (1.45 / steps) * k
            xx = 0.12 + (0.15 * (1 if k % 2 else -1) * (0.4 + 0.6 * rng.random()) - 0.07 * k / steps)
            pts.append((xx, yy))
        pts.append((-0.06, -0.46))
        nvis = max(2, int(len(pts) * vis))
        seg = pts[:nvis]
        draw_line(d, seg, OUT, width=17.0)
        draw_line(d, seg, _rgba(pal["main"], 1.0), width=11.0)
        draw_line(d, seg, _rgba(pal["bright"], 1.0), width=5.0)
        draw_line(d, seg, (255, 255, 255, 250), width=2.2)
        # 分叉
        for b in range(3):
            k0 = rng.randint(2, 6)
            bx, by = pts[k0]
            bpts = [(bx, by)]
            dirx = (1 if b % 2 == 0 else -1) * (0.25 + 0.2 * rng.random())
            for j in range(3):
                bx += dirx * (0.6 - 0.12 * j) + rng.uniform(-0.08, 0.08)
                by -= 0.12 + 0.06 * rng.random()
                bpts.append((bx, by))
            nb = max(2, int(len(bpts) * vis))
            draw_line(d, bpts[:nb], OUT, width=11.0)
            draw_line(d, bpts[:nb], _rgba(pal["main"], 0.95), width=6.5)
            draw_line(d, bpts[:nb], _rgba(pal["bright"], 0.95), width=2.4)
        # 落点星爆
        if p > 0.20:
            k = smoothstep(0.20, 0.32, p) * (1.0 - smoothstep(0.55, 0.85, p))
            R = 0.52 * (0.5 + 0.5 * k)
            st = nstar_pts(-0.06, -0.46, R, R * 0.42, 8, 0.2)
            draw_poly(d, st, fill=OUT, outline=OUT, width=6.0)
            draw_poly(d, nstar_pts(-0.06, -0.46, R * 0.92, R * 0.40, 8, 0.2), fill=_rgba(pal["main"], 1.0))
            draw_poly(d, nstar_pts(-0.06, -0.46, R * 0.58, R * 0.26, 8, 0.6), fill=_rgba(pal["bright"], 1.0))
            draw_poly(d, nstar_pts(-0.06, -0.46, R * 0.32, R * 0.14, 6, 0.1), fill=(255, 255, 255, 250))
            # 速度线
            _speed_lines(d, rng, -0.06, -0.46, 0.30, 0.95, 12, pal["bright"], width=1.7, alpha=0.65 * k)
        rgb, a = _overlay(rgb, a, img)
        return finish(rgb, a)

    return frame


def fx_sakura(pal, seed, mode="storm"):
    """樱花：花瓣群旋转/飘落（loop 用于持续落樱）。"""
    rng = random.Random(seed | 37)
    count = 22 if mode == "storm" else 26
    petals = [(rng.random(), rng.random(), rng.random(), rng.random() * math.tau, 0.7 + 0.6 * rng.random()) for _ in range(count)]

    def frame(i):
        p = i / (FRAMES - 1)
        env = 1.0 if mode == "rain" else smoothstep(0.0, 0.12, p) * (1.0 - smoothstep(0.70, 1.0, p))
        x, y, r, ang = base_grid()
        rgb = np.zeros((SIZE, SIZE, 3), dtype=np.float32)
        a = np.zeros((SIZE, SIZE), dtype=np.float32)
        if mode != "rain":
            glow = np.exp(-((r / 0.72) ** 2)) * env * 0.20
            rgb, a = add_glow(rgb, a, pal["glow"], glow)
        img, d = pil_canvas()
        for (u, v, w, rot0, sc) in petals:
            if mode == "storm":
                t = (p * 1.15 + u) % 1.0
                aa = rot0 + t * math.tau * (0.6 + 0.5 * v)
                rr = (0.12 + 0.80 * t) * (0.75 + 0.3 * w)
                cx, cy = rr * math.cos(aa), rr * math.sin(aa) * 0.82 + 0.08 * math.sin(t * 6 + u * 9)
                alpha = smoothstep(0.0, 0.1, t) * (1.0 - smoothstep(0.82, 1.0, t)) * env
            else:
                t = (p * 0.95 + u) % 1.0
                cx = -0.85 + 1.7 * ((v + 0.25 * t) % 1.0)
                cy = 0.95 - 1.9 * t + 0.10 * math.sin(t * 9 + u * 10)
                cx += 0.10 * math.sin(t * 7 + w * 6)
                alpha = smoothstep(0.0, 0.08, t) * (1.0 - smoothstep(0.86, 1.0, t))
            rot = rot0 + p * 4.0 * sc
            col = _mix(pal["main"], pal["bright"], 0.25 + 0.55 * w)
            _petal(d, cx, cy, 0.052 * sc, rot, col, OUT, 1.4, alpha)
        rgb, a = _overlay(rgb, a, img)
        return finish(rgb, a)

    return frame


def fx_ice(pal, seed):
    """冰晶爆裂：粗描边的多面菱形冰锥从中心炸开，白高光 + 冷色平涂。"""
    rng = random.Random(seed | 41)
    shards = []
    for k in range(11):
        aa = k / 11.0 * math.tau + rng.uniform(-0.25, 0.25)
        shards.append((aa, 0.75 + 0.3 * rng.random(), 0.16 + 0.10 * rng.random(), rng.random()))

    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.07, p) * (1.0 - smoothstep(0.56, 1.0, p))
        x, y, r, ang = base_grid()
        rgb = np.zeros((SIZE, SIZE, 3), dtype=np.float32)
        a = np.zeros((SIZE, SIZE), dtype=np.float32)
        glow = np.exp(-((r / 0.58) ** 2)) * env * 0.32
        rgb, a = add_glow(rgb, a, pal["glow"], glow)
        img, d = pil_canvas()
        grow = ease_out(min(1.0, p / 0.40))
        # 爆心：白色多角冰星
        R0 = 0.30 * (0.4 + 0.6 * grow)
        draw_poly(d, nstar_pts(0, 0, R0 + 0.03, R0 * 0.30 + 0.02, 6, 0.3), fill=OUT, outline=OUT, width=5.0)
        draw_poly(d, nstar_pts(0, 0, R0, R0 * 0.30, 6, 0.3), fill=_rgba(pal["bright"], 1.0))
        draw_poly(d, nstar_pts(0, 0, R0 * 0.55, R0 * 0.16, 6, 0.8), fill=(255, 255, 255, 250))
        for (aa, dist, sz, rnd) in shards:
            dd = 0.12 + dist * 0.72 * grow
            cx, cy = dd * math.cos(aa), dd * math.sin(aa)
            length = sz * (0.7 + 0.6 * grow) * (1.0 - 0.25 * p)
            wid = length * 0.36
            # 菱形冰晶：尖端朝外
            loc = [(-length * 1.35, 0), (-length * 0.15, wid), (length * 1.2, 0), (length * 0.05, -wid)]
            pts = rot_pts([(cx + px_, cy + py_) for px_, py_ in loc], aa, cx, cy)
            draw_poly(d, pts, fill=OUT, outline=OUT, width=4.4)
            draw_poly(d, rot_pts([(cx + px_ * 0.84, cy + py_ * 0.84) for px_, py_ in loc], aa, cx, cy), fill=_rgba(pal["main"], 0.95))
            # 左半亮面
            hl = [(-length * 1.15, 0), (-length * 0.12, wid * 0.72), (length * 0.55, 0), (-length * 0.2, 0.0)]
            draw_poly(d, rot_pts([(cx + px_, cy + py_) for px_, py_ in hl], aa, cx, cy), fill=_rgba(pal["bright"], 0.92))
            # 白高光
            draw_line(d, rot_pts([(cx - length * 0.9, cy - wid * 0.15), (cx + length * 0.2, cy - wid * 0.25)], aa, cx, cy), (255, 255, 255, 240), width=1.6)
        # 冰晶碎粒闪星
        for k in range(12):
            aa = rng.random() * math.tau
            dd = (0.35 + 0.62 * rng.random()) * grow
            sk = 0.035 + 0.04 * rng.random()
            draw_poly(d, star_pts(dd * math.cos(aa), dd * math.sin(aa), sk, sk * 0.22, 4, aa), fill=(255, 255, 255, 235), outline=OUT, width=1.0)
        rgb, a = _overlay(rgb, a, img)
        return finish(rgb, a)

    return frame


def fx_shadow_flame(pal, seed):
    """暗影焰：黑紫平涂火焰舌向上升腾，洋红描边，核心亮紫。"""
    rng = random.Random(seed | 43)
    tongues = [(rng.uniform(-0.5, 0.5), 0.3 + 0.5 * rng.random(), rng.uniform(0.16, 0.26), rng.random() * 6) for _ in range(9)]

    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.10, p) * (1.0 - smoothstep(0.55, 1.0, p))
        x, y, r, ang = base_grid()
        rgb = np.zeros((SIZE, SIZE, 3), dtype=np.float32)
        a = np.zeros((SIZE, SIZE), dtype=np.float32)
        glow = np.exp(-((r / 0.60) ** 2.0)) * env * 0.30
        rgb, a = add_glow(rgb, a, pal["glow"], glow)
        img, d = pil_canvas()
        grow = ease_out(min(1.0, p / 0.38))
        # 底部暗影环
        draw_ellipse(d, 0, -0.38, 0.55 * grow, 0.12 * grow, fill=(10, 4, 22, 200), outline=_rgba(pal["bright"], 0.9), width=3.0)
        for (bx, h, w, ph) in tongues:
            base_y = -0.40 + 0.12 * rng.random()
            top = base_y + (0.55 + h) * grow
            sway = 0.10 * math.sin(p * 7.0 + ph)
            cx = bx * (0.5 + 0.55 * grow)
            # 火舌外形：底部宽、尖端摇摆
            pts = [(cx - w, base_y), (cx - w * 0.75, base_y + (top - base_y) * 0.42),
                   (cx - w * 0.35 + sway, base_y + (top - base_y) * 0.75),
                   (cx + sway * 1.4, top),
                   (cx + w * 0.45 + sway, base_y + (top - base_y) * 0.62),
                   (cx + w * 0.85, base_y + (top - base_y) * 0.30), (cx + w, base_y)]
            draw_poly(d, pts, fill=(10, 4, 22, 245), outline=(10, 4, 22, 245), width=8.0)
            pin = [(cx + (px_ - cx) * 0.74, base_y + (py_ - base_y) * 0.78) for px_, py_ in pts]
            draw_poly(d, pin, fill=_rgba(pal["main"], 0.96))
            pin2 = [(cx + (px_ - cx) * 0.48, base_y + (py_ - base_y) * 0.52) for px_, py_ in pts]
            draw_poly(d, pin2, fill=_rgba(pal["bright"], 0.96))
            pin3 = [(cx + (px_ - cx) * 0.22, base_y + (py_ - base_y) * 0.26) for px_, py_ in pts]
            draw_poly(d, pin3, fill=_rgba(pal["bright2"], 0.95))
        # 升空紫焰星屑
        for k in range(9):
            aa = rng.random() * math.tau
            dd = 0.15 + 0.7 * rng.random() * grow
            sx, sy = dd * math.cos(aa) * 0.7, -0.3 + dd * (0.6 + 0.7 * rng.random()) - 0.25 * p
            sk = 0.035 + 0.035 * rng.random()
            draw_poly(d, star_pts(sx, sy, sk, sk * 0.3, 4, p * 3 + aa), fill=_rgba(pal["bright2"], 0.9), outline=(10, 4, 22, 230), width=1.1)
        rgb, a = _overlay(rgb, a, img)
        return finish(rgb, a)

    return frame


def fx_spirit_pressure(pal, seed):
    """灵压：贴地俯视的重力压迫圈，多层同心环 + 向内收束的速度线 + 中心白闪。"""
    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.08, p) * (1.0 - smoothstep(0.55, 1.0, p))
        x, y, r, ang = base_grid()
        rgb = np.zeros((SIZE, SIZE, 3), dtype=np.float32)
        a = np.zeros((SIZE, SIZE), dtype=np.float32)
        glow = np.exp(-((r / 0.78) ** 2.4)) * env * 0.35
        rgb, a = add_glow(rgb, a, pal["glow"], glow)
        img, d = pil_canvas()
        grow = ease_out(min(1.0, p / 0.35))
        R = 0.88 * grow
        # 同心粗环（黑描边 + 亮芯）
        for k, rr in enumerate((R, R * 0.72, R * 0.44)):
            if rr < 0.04:
                continue
            wv = 0.03 * math.sin(p * 16 + k * 1.4)
            draw_ellipse(d, 0, 0, rr + wv, rr + wv, outline=OUT, width=9.0)
            draw_ellipse(d, 0, 0, rr + wv, rr + wv, outline=_rgba(pal["main"], 0.95), width=4.6)
            draw_ellipse(d, 0, 0, rr + wv - 0.012, rr + wv - 0.012, outline=_rgba(pal["bright"], 0.95), width=1.8)
        # 向内收束的速度线（带描边）
        rng = random.Random(seed | 47)
        for k in range(26):
            aa = k / 26.0 * math.tau + 0.05 * math.sin(p * 9 + k)
            r0 = 0.92 * grow
            r1 = 0.30 + 0.22 * ((k * 7) % 5) / 4.0
            p0 = (r0 * math.cos(aa), r0 * math.sin(aa))
            p1 = (r1 * math.cos(aa), r1 * math.sin(aa))
            draw_line(d, [p0, p1], OUT, width=5.6)
            draw_line(d, [p0, p1], _rgba(pal["bright"], 0.85 * env), width=2.4)
        # 中心六角印记 + 白闪
        hexp = circle_pts(0, 0, 0.20 * grow, n=6)
        draw_poly(d, hexp, fill=OUT, outline=OUT, width=6.0)
        draw_poly(d, circle_pts(0, 0, 0.17 * grow, n=6), fill=_rgba(pal["main"], 0.95))
        draw_poly(d, star_pts(0, 0, 0.16 * grow, 0.045 * grow, 6, p * 1.8), fill=(255, 255, 255, 245))
        rgb, a = _overlay(rgb, a, img)
        return finish(rgb, a)

    return frame


def fx_shield(pal, seed):
    """六边护盾：粗描边六边形能量盾 + 内层六角晶格 + 受击高光。"""
    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.08, p) * (1.0 - smoothstep(0.66, 1.0, p))
        x, y, r, ang = base_grid()
        rgb = np.zeros((SIZE, SIZE, 3), dtype=np.float32)
        a = np.zeros((SIZE, SIZE), dtype=np.float32)
        glow = np.exp(-((r / 0.68) ** 2.2)) * env * 0.30
        rgb, a = add_glow(rgb, a, pal["glow"], glow)
        img, d = pil_canvas()
        pop = ease_out(min(1.0, p / 0.20))
        R = 0.78 * pop * (1.0 + 0.03 * math.sin(p * 22))
        # 外六边形
        outer = circle_pts(0, 0, R, n=6, rot=math.pi / 6)
        draw_poly(d, outer, fill=(12, 30, 44, 120), outline=OUT, width=9.0)
        draw_poly(d, outer, outline=_rgba(pal["main"], 0.96), width=5.0)
        inner = circle_pts(0, 0, R * 0.86, n=6, rot=math.pi / 6)
        draw_poly(d, inner, outline=_rgba(pal["bright"], 0.92), width=2.2)
        # 晶格：三条对角线 + 中心小六边形
        for k in range(3):
            aa = k * math.pi / 3 + math.pi / 6
            draw_line(d, [(-R * 0.78 * math.cos(aa), -R * 0.78 * math.sin(aa)), (R * 0.78 * math.cos(aa), R * 0.78 * math.sin(aa))],
                      _rgba(pal["bright"], 0.55), width=1.8)
        mid = circle_pts(0, 0, R * 0.46, n=6, rot=0.0)
        draw_poly(d, mid, fill=_rgba(pal["bright"], 0.16), outline=_rgba(pal["bright"], 0.9), width=2.0)
        # 顶点小星
        for k in range(6):
            aa = k * math.tau / 6 + math.pi / 6
            sx, sy = R * 0.98 * math.cos(aa), R * 0.98 * math.sin(aa)
            draw_poly(d, star_pts(sx, sy, 0.07, 0.02, 4, aa), fill=(255, 255, 255, 240), outline=OUT, width=1.6)
        # 受击裂纹闪光（中段）
        hit = smoothstep(0.22, 0.32, p) * (1.0 - smoothstep(0.42, 0.68, p))
        if hit > 0.02:
            cx, cy = 0.16, 0.10
            draw_poly(d, star_pts(cx, cy, 0.28 * hit, 0.07 * hit, 6, 0.4), fill=(255, 255, 255, int(230 * hit)))
            draw_poly(d, star_pts(cx, cy, 0.36 * hit, 0.05 * hit, 5, 0.9), outline=_rgba(pal["bright"], 0.9 * hit), width=2.2)
            for k in range(3):
                aa = 0.4 + k * 1.1
                draw_line(d, [(cx, cy), (cx + 0.34 * hit * math.cos(aa), cy + 0.34 * hit * math.sin(aa))], OUT, width=4.0)
                draw_line(d, [(cx, cy), (cx + 0.34 * hit * math.cos(aa), cy + 0.34 * hit * math.sin(aa))], _rgba(pal["bright"], 0.9), width=1.8)
        rgb, a = _overlay(rgb, a, img)
        return finish(rgb, a)

    return frame


def fx_flash_star(pal, seed):
    """闪星：中心四芒星弹跳放大 + 周围小星 + 环形闪光。"""
    rng = random.Random(seed | 53)

    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.05, p) * (1.0 - smoothstep(0.48, 1.0, p))
        x, y, r, ang = base_grid()
        rgb = np.zeros((SIZE, SIZE, 3), dtype=np.float32)
        a = np.zeros((SIZE, SIZE), dtype=np.float32)
        glow = np.exp(-((r / 0.55) ** 2.0)) * env * 0.35
        rgb, a = add_glow(rgb, a, pal["glow"], glow)
        img, d = pil_canvas()
        pop = math.sin(min(1.0, p / 0.34) * math.pi * 0.5) * (1.0 - 0.15 * smoothstep(0.34, 1.0, p))
        R = 0.86 * pop
        # 四芒主星，纵向拉长
        pts = []
        for k in range(8):
            a_ = k * math.pi / 4 + p * 0.4
            rr = R if k % 2 == 0 else R * 0.19
            sx, sy = rr * math.cos(a_) * 0.78, rr * math.sin(a_) * 1.0
            pts.append((sx, sy))
        draw_poly(d, pts, fill=OUT, outline=OUT, width=8.0)
        pts2 = [(px_ * 0.93, py_ * 0.93) for px_, py_ in pts]
        draw_poly(d, pts2, fill=_rgba(pal["main"], 1.0))
        pts3 = [(px_ * 0.62, py_ * 0.64) for px_, py_ in pts]
        draw_poly(d, pts3, fill=_rgba(pal["bright"], 1.0))
        pts4 = [(px_ * 0.30, py_ * 0.32) for px_, py_ in pts]
        draw_poly(d, pts4, fill=(255, 255, 255, 250))
        # 圆环光晕
        ring_r = 0.38 + 0.45 * ease_out(min(1.0, p / 0.5))
        k2 = (1.0 - smoothstep(0.15, 0.6, p)) * env
        if k2 > 0.02:
            draw_ellipse(d, 0, 0, ring_r, ring_r, outline=_rgba(pal["bright"], 0.65 * k2), width=3.0)
        # 小星点
        for k in range(8):
            aa = rng.random() * math.tau
            dd = 0.35 + 0.55 * rng.random()
            sk = (0.05 + 0.055 * rng.random()) * (0.3 + 0.7 * pop)
            draw_poly(d, star_pts(dd * math.cos(aa), dd * math.sin(aa), sk, sk * 0.2, 4, aa + p * 2), fill=_rgba(pal["bright"], 0.95), outline=OUT, width=1.4)
        rgb, a = _overlay(rgb, a, img)
        return finish(rgb, a)

    return frame


def fx_feather_wind(pal, seed):
    """羽风：三条粗描边风弧 + 白羽旋飞。"""
    rng = random.Random(seed | 59)
    feathers = [(rng.random() * math.tau, 0.35 + 0.6 * rng.random(), 0.6 + 0.6 * rng.random()) for _ in range(7)]

    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.09, p) * (1.0 - smoothstep(0.58, 1.0, p))
        x, y, r, ang = base_grid()
        rgb = np.zeros((SIZE, SIZE, 3), dtype=np.float32)
        a = np.zeros((SIZE, SIZE), dtype=np.float32)
        glow = np.exp(-((r / 0.66) ** 2.0)) * env * 0.24
        rgb, a = add_glow(rgb, a, pal["glow"], glow)
        img, d = pil_canvas()
        grow = ease_out(min(1.0, p / 0.4))
        # 风弧：三个偏心椭圆弧
        for k in range(3):
            phase = p * 3.0 + k * 2.1
            a0 = phase
            a1 = phase + 1.5 + 0.8 * grow
            pts = [( (0.22 * math.cos(k * 2.1)) + 0.80 * grow * math.cos(a0 + (a1 - a0) * t / 30.0),
                     (0.16 * math.sin(k * 2.1)) + 0.52 * grow * math.sin(a0 + (a1 - a0) * t / 30.0) ) for t in range(31)]
            draw_line(d, pts, OUT, width=10.0)
            draw_line(d, pts, _rgba(pal["main"], 0.96), width=5.0)
            draw_line(d, pts, _rgba(pal["bright"], 0.95), width=1.8)
        # 羽毛
        for (aa0, dd, sc) in feathers:
            t = (p * 1.2 + aa0 / math.tau) % 1.0
            aa = aa0 + t * 3.4
            rr = dd * (0.3 + 0.7 * ease_out(t))
            cx, cy = rr * math.cos(aa) * 0.85, rr * math.sin(aa) * 0.7 + 0.10 * math.sin(t * 8)
            rot = aa + 0.9 + 0.3 * math.sin(p * 7 + aa0)
            L = 0.20 * sc
            feather = [(cx - L * 0.5, cy), (cx - L * 0.1, cy + L * 0.20), (cx + L * 0.5, cy + L * 0.04),
                       (cx + L * 0.38, cy), (cx + L * 0.5, cy - L * 0.04), (cx - L * 0.1, cy - L * 0.20)]
            fp = rot_pts(feather, rot, cx, cy)
            draw_poly(d, fp, fill=OUT, outline=OUT, width=4.2)
            fp2 = [(cx + (px_ - cx) * 0.80, cy + (py_ - cy) * 0.80) for px_, py_ in fp]
            draw_poly(d, fp2, fill=_rgba(pal["bright"], 0.97))
            draw_line(d, rot_pts([(cx - L * 0.42, cy), (cx + L * 0.42, cy)], rot, cx, cy), _rgba(pal["main"], 0.95), width=1.6)
            alpha = smoothstep(0.0, 0.12, t) * (1.0 - smoothstep(0.78, 1.0, t)) * env
            if alpha < 0.95:
                pass
        # 小风屑
        for k in range(8):
            aa = rng.random() * math.tau
            rr = (0.3 + 0.6 * rng.random()) * grow
            draw_line(d, [(rr * math.cos(aa), rr * math.sin(aa)), ((rr - 0.1) * math.cos(aa + 0.2), (rr - 0.1) * math.sin(aa + 0.2))], _rgba(pal["bright"], 0.8 * env), width=1.8)
        rgb, a = _overlay(rgb, a, img)
        return finish(rgb, a)

    return frame


def fx_comic_smoke(pal, seed):
    """漫画烟：多个平涂圆团叠出蓬松烟云，粗描边 + 灰紫阴影 + 小烟圈。"""
    rng = random.Random(seed | 61)
    puffs = [(rng.uniform(-0.34, 0.34), rng.uniform(-0.28, 0.28), rng.uniform(0.20, 0.32), rng.random() * 6) for _ in range(8)]

    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.10, p) * (1.0 - smoothstep(0.55, 1.0, p))
        x, y, r, ang = base_grid()
        rgb = np.zeros((SIZE, SIZE, 3), dtype=np.float32)
        a = np.zeros((SIZE, SIZE), dtype=np.float32)
        img, d = pil_canvas()
        grow = ease_out(min(1.0, p / 0.44))
        # 背后的速度线
        _speed_lines(d, rng, 0.0, 0.0, 0.50, 1.15, 10, (255, 255, 255), width=1.8, alpha=0.42 * env)
        # 外轮廓烟团（黑色厚描边打底）
        for (cx, cy, rad, ph) in puffs:
            rr = rad * (0.4 + 0.7 * grow) * (1.0 + 0.04 * math.sin(p * 12 + ph))
            dx = cx * (0.6 + 0.4 * grow) + 0.05 * math.sin(p * 5 + ph)
            dy = cy * (0.6 + 0.4 * grow) - 0.10 * p + 0.05 * math.sin(p * 4 + ph)
            draw_ellipse(d, dx, dy, rr + 0.045, rr + 0.045, fill=OUT)
        draw_ellipse(d, 0.02, 0.0, 0.43 * (0.42 + 0.58 * grow), 0.39 * (0.42 + 0.58 * grow), fill=OUT)
        # 主层浅色
        for (cx, cy, rad, ph) in puffs:
            rr = rad * (0.4 + 0.7 * grow) * (1.0 + 0.04 * math.sin(p * 12 + ph))
            dx = cx * (0.6 + 0.4 * grow) + 0.05 * math.sin(p * 5 + ph)
            dy = cy * (0.6 + 0.4 * grow) - 0.10 * p + 0.05 * math.sin(p * 4 + ph)
            draw_ellipse(d, dx, dy, rr, rr, fill=_rgba(pal["main"], 1.0))
        draw_ellipse(d, 0.02, 0.0, 0.41 * (0.42 + 0.58 * grow), 0.37 * (0.42 + 0.58 * grow), fill=_rgba(pal["main"], 1.0))
        # 右下阴影月牙 + 左上白高光
        for (cx, cy, rad, ph) in puffs:
            rr = rad * (0.4 + 0.7 * grow)
            dx = cx * (0.6 + 0.4 * grow) + 0.05 * math.sin(p * 5 + ph)
            dy = cy * (0.6 + 0.4 * grow) - 0.10 * p + 0.05 * math.sin(p * 4 + ph)
            draw_ellipse(d, dx + rr * 0.16, dy - rr * 0.18, rr * 0.62, rr * 0.56, fill=_rgba(pal["shade"], 0.55))
            draw_ellipse(d, dx - rr * 0.26, dy + rr * 0.26, rr * 0.34, rr * 0.28, fill=_rgba(pal["bright"], 0.95))
        # 蓬松边上的小烟团（补外轮廓）
        for k in range(5):
            aa = k / 5.0 * math.tau + 0.4
            rr = 0.55 * (0.4 + 0.6 * grow)
            sx, sy = rr * math.cos(aa), rr * math.sin(aa) * 0.82
            sr = 0.10 * (0.4 + 0.6 * grow)
            draw_ellipse(d, sx, sy, sr + 0.04, sr + 0.04, fill=OUT)
            draw_ellipse(d, sx, sy, sr, sr, fill=_rgba(pal["main"], 1.0))
        # 飞出的小烟泡
        for k in range(4):
            t = clamp01((p - 0.15 - k * 0.06) / 0.6)
            if t <= 0:
                continue
            aa = -0.4 + k * 0.5
            sx = 0.25 * math.cos(aa) + 0.25 * math.sin(p * 4 + k)
            sy = 0.25 + 0.55 * ease_out(t) * math.sin(aa)
            sr = (0.045 + 0.02 * k) * (1.0 - 0.4 * t)
            draw_ellipse(d, sx, sy, sr + 0.025, sr + 0.025, fill=OUT)
            draw_ellipse(d, sx, sy, sr, sr, fill=_rgba(pal["bright"], 0.95))
        rgb, a = _overlay(rgb, a, img, alpha=clamp01(0.3 + 0.7 * env) if p > 0.78 else 1.0)
        return finish(rgb, a)

    return frame


def fx_aura(pal, seed):
    """爆气：自下而上的多股平涂气焰 + 脚底光环 + 上升速度线。"""
    rng = random.Random(seed | 67)
    spikes = [(rng.uniform(-0.42, 0.42), rng.uniform(0.35, 0.85), rng.random() * 6, rng.uniform(0.08, 0.13)) for _ in range(11)]

    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.14, p) * (1.0 - smoothstep(0.68, 1.0, p))
        x, y, r, ang = base_grid()
        rgb = np.zeros((SIZE, SIZE, 3), dtype=np.float32)
        a = np.zeros((SIZE, SIZE), dtype=np.float32)
        glow = np.exp(-((r / 0.62) ** 2.2)) * env * 0.30
        rgb, a = add_glow(rgb, a, pal["glow"], glow)
        img, d = pil_canvas()
        grow = ease_out(min(1.0, p / 0.32))
        # 脚底光环
        draw_ellipse(d, 0, -0.58, 0.46 * grow, 0.10 * grow, fill=(20, 14, 40, 190), outline=_rgba(pal["bright"], 0.9), width=3.0)
        # 外圈气焰舌（从底部向上跳动）
        for (bx, h, ph, w) in spikes:
            base = -0.58 + 0.06 * rng.random()
            top = base + (0.45 + h) * grow * (0.85 + 0.15 * math.sin(p * 14 + ph))
            sway = 0.11 * math.sin(p * 8 + ph)
            cx = bx * (0.75 + 0.25 * grow)
            pts = [(cx - w, base), (cx - w * 0.7, base + (top - base) * 0.48),
                   (cx - w * 0.2 + sway * 0.5, base + (top - base) * 0.80),
                   (cx + sway, top), (cx + w * 0.35 + sway * 0.4, base + (top - base) * 0.66),
                   (cx + w * 0.8, base + (top - base) * 0.34), (cx + w, base)]
            draw_poly(d, pts, fill=OUT, outline=OUT, width=7.0)
            pin = [(cx + (px_ - cx) * 0.76, base + (py_ - base) * 0.84) for px_, py_ in pts]
            draw_poly(d, pin, fill=_rgba(pal["main"], 0.95))
            pin2 = [(cx + (px_ - cx) * 0.50, base + (py_ - base) * 0.58) for px_, py_ in pts]
            draw_poly(d, pin2, fill=_rgba(pal["bright"], 0.95))
            pin3 = [(cx + (px_ - cx) * 0.24, base + (py_ - base) * 0.30) for px_, py_ in pts]
            draw_poly(d, pin3, fill=(255, 255, 255, 245))
        # 上升的短速度线
        for k in range(14):
            xx = rng.uniform(-0.62, 0.62)
            y0 = -0.3 + rng.uniform(0.0, 0.6) - 0.35 * p
            yy = -0.2 + ((y0 + 0.4 * p + 0.8) % 1.4)
            ln = 0.10 + 0.12 * rng.random()
            draw_line(d, [(xx, yy), (xx, yy + ln)], _rgba(pal["bright"], 0.7 * env), width=2.0)
        # 星屑
        for k in range(8):
            aa = rng.random() * math.tau
            dd = 0.2 + 0.55 * rng.random()
            sx, sy = dd * math.cos(aa), -0.5 + (dd + 0.5) * (0.4 + 0.6 * rng.random()) * grow
            sk = 0.035 + 0.03 * rng.random()
            draw_poly(d, star_pts(sx, sy, sk, sk * 0.24, 4, p * 4), fill=_rgba(pal["bright"], 0.9 * env), outline=OUT, width=1.0)
        rgb, a = _overlay(rgb, a, img)
        return finish(rgb, a)

    return frame


def fx_ground_slam(pal, seed, mode="slam"):
    """贴地：地面重击 / 冲击环。俯视平面上的粗描边冲击圈与放射碎裂。"""
    rng = random.Random(seed | 73)

    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.06, p) * (1.0 - smoothstep(0.50, 1.0, p))
        x, y, r, ang = base_grid()
        rgb = np.zeros((SIZE, SIZE, 3), dtype=np.float32)
        a = np.zeros((SIZE, SIZE), dtype=np.float32)
        glow = np.exp(-((r / 0.78) ** 2.4)) * env * 0.26
        rgb, a = add_glow(rgb, a, pal["glow"], glow)
        img, d = pil_canvas()
        grow = ease_out(min(1.0, p / 0.42))
        if mode == "slam":
            # 中心爆星
            R0 = 0.42 * grow * (1.0 + 0.06 * math.sin(p * 20))
            st = nstar_pts(0, 0, R0, R0 * 0.46, 10, p * 0.6)
            draw_poly(d, st, fill=OUT, outline=OUT, width=9.0)
            draw_poly(d, nstar_pts(0, 0, R0 * 0.93, R0 * 0.44, 10, p * 0.6), fill=_rgba(pal["main"], 0.96))
            draw_poly(d, nstar_pts(0, 0, R0 * 0.66, R0 * 0.30, 10, p * 0.6 + 0.3), fill=_rgba(pal["bright"], 0.97))
            draw_poly(d, nstar_pts(0, 0, R0 * 0.36, R0 * 0.16, 8, 0.2), fill=(255, 255, 255, 248))
            # 放射裂纹（粗黑边 + 亮芯）
            rng2 = random.Random(seed | 75)
            for k in range(10):
                aa = k / 10.0 * math.tau + rng2.uniform(-0.18, 0.18)
                len_ = (0.5 + 0.45 * rng2.random()) * grow
                pts = [(0.0, 0.0)]
                for s in range(1, 5):
                    rr = len_ * s / 4.0
                    pts.append((rr * math.cos(aa + rng2.uniform(-0.14, 0.14)), rr * math.sin(aa + rng2.uniform(-0.14, 0.14))))
                draw_line(d, pts, OUT, width=9.0)
                draw_line(d, pts, _rgba(pal["main"], 0.95), width=4.4)
                draw_line(d, pts, _rgba(pal["bright"], 0.95), width=1.6)
        # 扩散粗环
        R = 0.16 + 0.78 * grow
        if mode == "ring":
            for rr, w, col in ((R, 12.0, OUT), (R, 7.0, _rgba(pal["main"], 0.95)), (R - 0.03, 3.4, _rgba(pal["bright"], 0.96))):
                draw_ellipse(d, 0, 0, rr, rr, outline=col, width=w)
            R2 = R * 0.68
            if R2 > 0.08:
                draw_ellipse(d, 0, 0, R2, R2, outline=OUT, width=7.0)
                draw_ellipse(d, 0, 0, R2, R2, outline=_rgba(pal["bright"], 0.85), width=3.0)
            draw_poly(d, star_pts(0, 0, 0.20 * (1.0 - 0.3 * p), 0.05, 4, 0.4), fill=(255, 255, 255, 245), outline=OUT, width=2.2)
        else:
            if R > 0.3:
                draw_ellipse(d, 0, 0, R, R, outline=OUT, width=10.0)
                draw_ellipse(d, 0, 0, R, R, outline=_rgba(pal["main"], 0.8), width=4.6)
        # 环上的速度线
        _speed_lines(d, rng, 0.0, 0.0, 0.30 + 0.3 * grow, 1.12, 18, (255, 255, 255), width=1.8, alpha=0.42 * env)
        rgb, a = _overlay(rgb, a, img)
        return finish(rgb, a)

    return frame


def fx_flame_burst(pal, seed):
    """二次元炎爆：夸张锯齿火团，粗描边 + 橙红平涂 + 明黄内焰 + 白芯。"""
    rng = random.Random(seed | 79)
    lobes = [(k / 9.0 * math.tau + rng.uniform(-0.2, 0.2), 0.55 + 0.35 * rng.random(), rng.random()) for k in range(9)]

    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.07, p) * (1.0 - smoothstep(0.50, 1.0, p))
        x, y, r, ang = base_grid()
        rgb = np.zeros((SIZE, SIZE, 3), dtype=np.float32)
        a = np.zeros((SIZE, SIZE), dtype=np.float32)
        glow = np.exp(-((r / 0.65) ** 2.0)) * env * 0.30
        rgb, a = add_glow(rgb, a, pal["glow"], glow)
        img, d = pil_canvas()
        grow = ease_out(min(1.0, p / 0.36))
        # 外层锯齿火团
        pts = []
        for (aa, ln, ph) in lobes:
            for step in range(3):
                a_ = aa + (step - 1) * 0.24
                rr = (0.86 if step == 1 else 0.50) * ln * (0.45 + 0.62 * grow) * (0.9 + 0.1 * math.sin(p * 9 + ph))
                pts.append((rr * math.cos(a_) * 1.0, rr * math.sin(a_) * 0.92 + 0.08))
        pts.sort(key=lambda q: math.atan2(q[1] - 0.08, q[0]))
        draw_poly(d, pts, fill=OUT, outline=OUT, width=10.0)
        pin = [(px_ * 0.92, 0.08 + (py_ - 0.08) * 0.92) for px_, py_ in pts]
        draw_poly(d, pin, fill=_rgba(pal["main"], 0.98))
        # 中层亮火
        pts2 = [(px_ * 0.66, 0.06 + (py_ - 0.08) * 0.64) for px_, py_ in pin]
        draw_poly(d, pts2, fill=_rgba(pal["bright"], 0.98))
        # 内核不规则亮星
        Rc = 0.36 * grow
        pts3 = []
        for k in range(10):
            aa = k * math.pi / 5 + p * 0.8
            rr = Rc * (1.25 if k % 2 == 0 else 0.72)
            pts3.append((rr * math.cos(aa), rr * math.sin(aa) + 0.05))
        draw_poly(d, pts3, fill=_rgba(pal["bright2"], 1.0))
        draw_poly(d, nstar_pts(0, 0.05, Rc * 0.58, Rc * 0.24, 6, 0.3), fill=(255, 255, 255, 250))
        # 飞散的火星
        for k in range(10):
            aa = rng.random() * math.tau
            dd = (0.55 + 0.45 * rng.random()) * (0.4 + 0.6 * grow)
            sk = 0.04 + 0.04 * rng.random()
            draw_poly(d, star_pts(dd * math.cos(aa), 0.08 + dd * math.sin(aa), sk * 1.3, sk * 0.3, 4, aa), fill=_rgba(pal["bright"], 0.95), outline=OUT, width=1.3)
        _speed_lines(d, rng, 0.0, 0.05, 0.5, 1.15, 12, (255, 255, 255), width=1.8, alpha=0.48 * env)
        rgb, a = _overlay(rgb, a, img)
        return finish(rgb, a)

    return frame


def fx_light_arrow(pal, seed):
    """光矢：一支粗描边的箭形光弹沿对角飞出，拖尾 + 星屑。"""
    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.07, p) * (1.0 - smoothstep(0.66, 1.0, p))
        x, y, r, ang = base_grid()
        rgb = np.zeros((SIZE, SIZE, 3), dtype=np.float32)
        a = np.zeros((SIZE, SIZE), dtype=np.float32)
        glow = np.exp(-((r / 0.66) ** 2.0)) * env * 0.28
        rgb, a = add_glow(rgb, a, pal["glow"], glow)
        img, d = pil_canvas()
        t = ease_out(min(1.0, p / 0.72))
        cx, cy = -0.62 + 1.05 * t, -0.52 + 0.95 * t
        ang0 = math.atan2(0.95, 1.05)
        # 拖尾：多层细长三角条纹（黑边 + 主色 + 白芯）
        for k in range(4):
            off = (k - 1.5) * 0.055
            L = 0.55 + 0.18 * (k % 2)
            back = 0.55
            pts = [(cx - back * 1.7 * math.cos(ang0) - off * math.sin(ang0), cy - back * 1.7 * math.sin(ang0) + off * math.cos(ang0)),
                   (cx - back * 0.4 * math.cos(ang0) - off * 0.7 * math.sin(ang0), cy - back * 0.4 * math.sin(ang0) + off * 0.7 * math.cos(ang0)),
                   (cx - back * 0.4 * math.cos(ang0) + off * 0.7 * math.sin(ang0), cy - back * 0.4 * math.sin(ang0) - off * 0.7 * math.cos(ang0)),
                   (cx - back * 1.7 * math.cos(ang0) + off * math.sin(ang0), cy - back * 1.7 * math.sin(ang0) - off * math.cos(ang0))]
            draw_poly(d, pts, fill=OUT, outline=OUT, width=5.0)
            pin = [(cx + (px_ - cx) * 1.0, cy + (py_ - cy) * 1.0) for px_, py_ in pts]
            pin = [(cx + (px_ - cx) * 0.84, cy + (py_ - cy) * 0.84) for px_, py_ in pts]
            draw_poly(d, pin, fill=_rgba(pal["main"], 0.9))
            pin2 = [(cx + (px_ - cx) * 0.48, cy + (py_ - cy) * 0.48) for px_, py_ in pts]
            draw_poly(d, pin2, fill=_rgba(pal["bright"], 0.95))
        # 箭头本体
        loc = [(0.42, 0), (-0.12, 0.16), (-0.20, 0.0), (-0.12, -0.16)]
        def tr(pts):
            return [(cx + px_ * 1.35, cy + py_ * 1.35) for px_, py_ in rot_pts(pts, ang0)]
        arrow = tr(loc)
        draw_poly(d, arrow, fill=OUT, outline=OUT, width=9.0)
        arr2 = [(cx + (px_ - cx) * 0.84, cy + (py_ - cy) * 0.84) for px_, py_ in arrow]
        draw_poly(d, arr2, fill=_rgba(pal["main"], 1.0))
        arr3 = [(cx + (px_ - cx) * 0.53, cy + (py_ - cy) * 0.53) for px_, py_ in arrow]
        draw_poly(d, arr3, fill=_rgba(pal["bright"], 1.0))
        arr4 = [(cx + (px_ - cx) * 0.25, cy + (py_ - cy) * 0.25) for px_, py_ in arrow]
        draw_poly(d, arr4, fill=(255, 255, 255, 250))
        # 星屑拖尾
        rng = random.Random(seed | 83)
        for k in range(8):
            back = rng.uniform(0.2, 0.85)
            sx, sy = cx - back * 1.2 * math.cos(ang0) + rng.uniform(-0.1, 0.1), cy - back * 1.2 * math.sin(ang0) + rng.uniform(-0.1, 0.1)
            sk = 0.03 + 0.035 * rng.random()
            draw_poly(d, star_pts(sx, sy, sk, sk * 0.25, 4, k), fill=(255, 255, 255, 235), outline=OUT, width=1.0)
        rgb, a = _overlay(rgb, a, img)
        return finish(rgb, a)

    return frame


def fx_focus_lines(pal, seed):
    """集中线：漫画里的全身拟声集中线，瞬间从四周向中心收束再炸开。"""
    rng = random.Random(seed | 89)
    angs = sorted(rng.uniform(0, math.tau) for _ in range(46))

    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.08, p) * (1.0 - smoothstep(0.55, 1.0, p))
        x, y, r, ang = base_grid()
        rgb = np.zeros((SIZE, SIZE, 3), dtype=np.float32)
        a = np.zeros((SIZE, SIZE), dtype=np.float32)
        glow = np.exp(-((r / 0.30) ** 2.0)) * env * 0.30
        rgb, a = add_glow(rgb, a, pal["glow"], glow)
        img, d = pil_canvas()
        inner = 0.30 + 0.34 * env + 0.05 * math.sin(p * 18)
        for k, aa in enumerate(angs):
            if k % 2 == 0:
                continue
            w = 0.02 + 0.035 * rng.random()
            r0 = inner * (0.85 + 0.35 * rng.random())
            r1 = 1.25
            pts = [(r0 * math.cos(aa), r0 * math.sin(aa)),
                   (r1 * math.cos(aa - w * 0.25), r1 * math.sin(aa - w * 0.25)),
                   (r1 * math.cos(aa + w * 0.25), r1 * math.sin(aa + w * 0.25))]
            col = (14, 12, 26, int(235 * env)) if k % 4 == 0 else (255, 255, 255, int(215 * env))
            draw_poly(d, pts, fill=col)
        # 中心闪星
        st = nstar_pts(0, 0, 0.32 * env + 0.05, 0.07 * env + 0.02, 4, p * 0.7)
        draw_poly(d, st, fill=OUT, outline=OUT, width=5.0)
        draw_poly(d, nstar_pts(0, 0, 0.27 * env + 0.04, 0.055 * env + 0.015, 4, p * 0.7), fill=_rgba(pal["bright"], 1.0))
        draw_poly(d, nstar_pts(0, 0, 0.13 * env + 0.02, 0.028 * env + 0.01, 4, p * 0.7), fill=(255, 255, 255, 250))
        rgb, a = _overlay(rgb, a, img)
        return finish(rgb, a)

    return frame


# ── 调色板 ──────────────────────────────────────────────────────────────
PAL = {
    "slash": dict(main=(92, 222, 255), bright=(214, 250, 255), glow=(72, 182, 255), bright2=(255, 255, 255), deep=(24, 100, 200)),
    "cross": dict(main=(255, 84, 96), main2=(255, 186, 72), bright=(255, 240, 200), bright2=(255, 255, 255), glow=(255, 86, 82), deep=(140, 20, 36)),
    "iai": dict(main=(168, 116, 255), main2=(255, 140, 220), bright=(246, 224, 255), bright2=(255, 255, 255), glow=(160, 100, 255), deep=(76, 36, 150)),
    "water": dict(main=(64, 162, 255), bright=(198, 240, 255), glow=(50, 140, 255), bright2=(255, 255, 255), deep=(12, 60, 150)),
    "wind": dict(main=(96, 226, 172), bright=(220, 255, 236), glow=(72, 210, 150), bright2=(255, 255, 255), deep=(16, 110, 86)),
    "ink": dict(main=(20, 18, 28), bright=(240, 234, 220), glow=(200, 60, 50), bright2=(255, 255, 255), deep=(10, 8, 16)),
    "shadow": dict(main=(72, 30, 128), main2=(190, 64, 255), bright=(255, 128, 248), glow=(150, 48, 255), bright2=(255, 220, 255), deep=(20, 6, 40)),
    "petal": dict(main=(255, 146, 198), main2=(255, 196, 224), bright=(255, 244, 250), glow=(255, 120, 180), bright2=(255, 255, 255), deep=(160, 40, 90)),
    "star": dict(main=(255, 208, 64), bright=(255, 246, 176), glow=(255, 190, 60), bright2=(255, 255, 255), deep=(150, 76, 10)),
    "impact": dict(main=(255, 126, 48), bright=(255, 228, 120), glow=(255, 140, 50), bright2=(255, 255, 255), deep=(130, 30, 10)),
    "chi": dict(main=(72, 208, 255), bright=(178, 244, 255), glow=(60, 180, 255), bright2=(255, 255, 255), deep=(20, 90, 180)),
    "dark": dict(main=(112, 54, 200), bright=(226, 150, 255), glow=(136, 64, 255), bright2=(255, 255, 255), deep=(28, 8, 70)),
    "beam": dict(main=(255, 110, 190), bright=(255, 226, 246), glow=(255, 90, 180), bright2=(255, 255, 255), deep=(140, 20, 90)),
    "gold": dict(main=(255, 204, 72), bright=(255, 244, 180), glow=(255, 190, 60), bright2=(255, 255, 255), deep=(140, 80, 10)),
    "thunder": dict(main=(255, 220, 72), bright=(255, 250, 200), glow=(255, 210, 60), bright2=(255, 255, 255), deep=(150, 90, 10)),
    "sakura": dict(main=(255, 158, 204), bright=(255, 232, 244), glow=(255, 130, 190), bright2=(255, 255, 255), deep=(150, 50, 100)),
    "ice": dict(main=(104, 198, 255), bright=(214, 246, 255), glow=(90, 180, 255), bright2=(255, 255, 255), deep=(20, 80, 150)),
    "shadow_flame": dict(main=(96, 32, 160), bright=(206, 70, 255), glow=(140, 40, 240), bright2=(255, 220, 255), deep=(16, 4, 36)),
    "spirit": dict(main=(116, 196, 255), bright=(224, 244, 255), glow=(90, 170, 255), bright2=(255, 255, 255), deep=(20, 60, 140)),
    "shield": dict(main=(64, 222, 200), bright=(200, 255, 242), glow=(52, 210, 180), bright2=(255, 255, 255), deep=(10, 90, 80)),
    "flash": dict(main=(255, 226, 92), bright=(255, 250, 200), glow=(255, 220, 90), bright2=(255, 255, 255), deep=(150, 100, 10)),
    "wind_pal": dict(main=(84, 214, 230), bright=(238, 255, 255), glow=(80, 200, 220), bright2=(255, 255, 255), deep=(14, 100, 120)),
    "smoke": dict(main=(236, 230, 244), shade=(176, 166, 200), bright=(255, 255, 255), glow=(200, 190, 230), bright2=(255, 255, 255), deep=(90, 80, 120)),
    "aura": dict(main=(255, 120, 50), bright=(255, 214, 96), glow=(255, 140, 60), bright2=(255, 255, 255), deep=(140, 30, 10)),
    "slam": dict(main=(255, 156, 64), bright=(255, 236, 168), glow=(255, 150, 60), bright2=(255, 255, 255), deep=(130, 40, 10)),
    "ring": dict(main=(112, 206, 255), bright=(224, 248, 255), glow=(90, 180, 255), bright2=(255, 255, 255), deep=(20, 80, 160)),
    "flame": dict(main=(255, 102, 38), bright=(255, 190, 56), glow=(255, 110, 40), bright2=(255, 248, 204), deep=(120, 24, 8)),
    "light_arrow": dict(main=(255, 214, 96), bright=(255, 248, 206), glow=(255, 200, 80), bright2=(255, 255, 255), deep=(150, 100, 10)),
    "focus": dict(main=(255, 255, 255), bright=(255, 255, 255), glow=(210, 190, 255), bright2=(255, 255, 255), deep=(20, 16, 40)),
}


EFFECTS = []


def _add(key, zh, en, accent, fn, args=None, flat=False, loop=False, world=2.1, add=True):
    EFFECTS.append(
        dict(
            style="anime",
            key=f"style:anime/{key}",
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


# 斩击 ×8
_add("moon-slash", "二次元·月牙斩", "Anime Moon Slash", [92, 222, 255], "slash", {"pal": "slash", "seed": 11, "variant": "single"})
_add("cross-slash", "二次元·十字斩", "Anime Cross Slash", [255, 84, 96], "slash", {"pal": "cross", "seed": 19, "variant": "cross"})
_add("iai-slash", "二次元·居合斩", "Anime Iai Slash", [168, 116, 255], "slash", {"pal": "iai", "seed": 23, "variant": "iai"})
_add("water-slash", "二次元·水刃斩", "Anime Water Blade", [64, 162, 255], "slash", {"pal": "water", "seed": 29, "variant": "water"})
_add("wind-slash", "二次元·风刃斩", "Anime Wind Blade", [96, 226, 172], "slash", {"pal": "wind", "seed": 31, "variant": "wind"})
_add("ink-slash", "二次元·水墨斩", "Anime Ink Slash", [220, 80, 64], "slash", {"pal": "ink", "seed": 37, "variant": "ink"})
_add("shadow-slash", "二次元·暗影斩", "Anime Shadow Slash", [190, 64, 255], "slash", {"pal": "shadow", "seed": 41, "variant": "shadow"})
_add("petal-slash", "二次元·落樱斩", "Anime Petal Slash", [255, 146, 198], "slash", {"pal": "petal", "seed": 43, "variant": "petal"})

# 弹体 / 光束 ×4
_add("chi-bomb", "二次元·气弹", "Anime Chi Bomb", [72, 208, 255], "orb", {"pal": "chi", "seed": 47, "mode": "chi"})
_add("dark-orb", "二次元·暗球", "Anime Dark Orb", [112, 54, 200], "orb", {"pal": "dark", "seed": 53, "mode": "orb"})
_add("energy-beam", "二次元·光束", "Anime Energy Beam", [255, 110, 190], "beam", {"pal": "beam", "seed": 59})
_add("light-arrow", "二次元·光矢", "Anime Light Arrow", [255, 214, 96], "light_arrow", {"pal": "light_arrow", "seed": 61})

# 星爆 ×3
_add("comic-star", "二次元·漫画星爆", "Anime Comic Star Burst", [255, 208, 64], "star_burst", {"pal": "star", "seed": 67, "variant": "star"})
_add("comic-impact", "二次元·冲击星爆", "Anime Impact Burst", [255, 126, 48], "star_burst", {"pal": "impact", "seed": 71, "variant": "impact"})
_add("flash-star", "二次元·闪星", "Anime Flash Star", [255, 226, 92], "flash_star", {"pal": "flash", "seed": 73})

# 场景 / 持续 ×4
_add("magic-circle", "二次元·法阵", "Anime Magic Circle", [255, 204, 72], "magic_circle", {"pal": "gold", "seed": 79}, flat=True, world=3.2)
_add("sakura-storm", "二次元·樱吹雪", "Anime Sakura Storm", [255, 158, 204], "sakura", {"pal": "sakura", "seed": 83, "mode": "storm"}, world=2.5)
_add("sakura-rain", "二次元·樱花雨", "Anime Sakura Rain", [255, 158, 204], "sakura", {"pal": "sakura", "seed": 89, "mode": "rain"}, loop=True, world=2.6)
_add("focus-lines", "二次元·集中线", "Anime Focus Lines", [210, 190, 255], "focus_lines", {"pal": "focus", "seed": 97}, world=2.4)

# 自然元素 ×5
_add("thunder-bolt", "二次元·雷击", "Anime Thunder Bolt", [255, 220, 72], "thunder", {"pal": "thunder", "seed": 101})
_add("ice-burst", "二次元·冰晶爆裂", "Anime Ice Crystal Burst", [104, 198, 255], "ice", {"pal": "ice", "seed": 103})
_add("shadow-flame", "二次元·暗影焰", "Anime Shadow Flame", [206, 70, 255], "shadow_flame", {"pal": "shadow_flame", "seed": 107})
_add("flame-burst", "二次元·炎爆", "Anime Flame Burst", [255, 102, 38], "flame_burst", {"pal": "flame", "seed": 109})
_add("feather-wind", "二次元·羽风", "Anime Feather Wind", [84, 214, 230], "feather_wind", {"pal": "wind_pal", "seed": 113})

# 防护 / 气场 ×2
_add("hex-shield", "二次元·护盾", "Anime Hex Shield", [64, 222, 200], "shield", {"pal": "shield", "seed": 127})
_add("energy-aura", "二次元·爆气", "Anime Energy Aura", [255, 120, 50], "aura", {"pal": "aura", "seed": 131})

# 贴地 / 烟 ×3
_add("spirit-pressure", "二次元·灵压", "Anime Spirit Pressure", [116, 196, 255], "spirit_pressure", {"pal": "spirit", "seed": 137}, flat=True, world=3.2)
_add("ground-slam", "二次元·地面重击", "Anime Ground Slam", [255, 156, 64], "ground_slam", {"pal": "slam", "seed": 139, "mode": "slam"}, flat=True, world=3.2)
_add("shock-ring", "二次元·冲击环", "Anime Shock Ring", [112, 206, 255], "ground_slam", {"pal": "ring", "seed": 149, "mode": "ring"}, flat=True, world=3.2)
_add("comic-smoke", "二次元·漫画烟", "Anime Comic Smoke", [236, 230, 244], "comic_smoke", {"pal": "smoke", "seed": 151}, world=2.4, add=False)


def make_frames(spec):
    name = spec["fn"]
    args = spec["args"]
    if name == "slash":
        fn = fx_slash(PAL[args["pal"]], args["seed"], args.get("variant", "single"))
    elif name == "star_burst":
        fn = fx_star_burst(PAL[args["pal"]], args["seed"], args.get("variant", "star"))
    elif name == "orb":
        fn = fx_orb(PAL[args["pal"]], args["seed"], args.get("mode", "chi"))
    elif name == "beam":
        fn = fx_beam(PAL[args["pal"]], args["seed"])
    elif name == "magic_circle":
        fn = fx_magic_circle(PAL[args["pal"]], args["seed"])
    elif name == "thunder":
        fn = fx_thunder(PAL[args["pal"]], args["seed"])
    elif name == "sakura":
        fn = fx_sakura(PAL[args["pal"]], args["seed"], args.get("mode", "storm"))
    elif name == "ice":
        fn = fx_ice(PAL[args["pal"]], args["seed"])
    elif name == "shadow_flame":
        fn = fx_shadow_flame(PAL[args["pal"]], args["seed"])
    elif name == "spirit_pressure":
        fn = fx_spirit_pressure(PAL[args["pal"]], args["seed"])
    elif name == "shield":
        fn = fx_shield(PAL[args["pal"]], args["seed"])
    elif name == "flash_star":
        fn = fx_flash_star(PAL[args["pal"]], args["seed"])
    elif name == "feather_wind":
        fn = fx_feather_wind(PAL[args["pal"]], args["seed"])
    elif name == "comic_smoke":
        fn = fx_comic_smoke(PAL[args["pal"]], args["seed"])
    elif name == "aura":
        fn = fx_aura(PAL[args["pal"]], args["seed"])
    elif name == "ground_slam":
        fn = fx_ground_slam(PAL[args["pal"]], args["seed"], args.get("mode", "slam"))
    elif name == "flame_burst":
        fn = fx_flame_burst(PAL[args["pal"]], args["seed"])
    elif name == "light_arrow":
        fn = fx_light_arrow(PAL[args["pal"]], args["seed"])
    elif name == "focus_lines":
        fn = fx_focus_lines(PAL[args["pal"]], args["seed"])
    else:
        raise ValueError(f"unknown anime fn: {name}")
    return [fn(i) for i in range(FRAMES)]
