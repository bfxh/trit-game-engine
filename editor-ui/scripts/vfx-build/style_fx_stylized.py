"""风格化特效：硬边几何、干净描边、双色/三色平涂、刻度环与战术标记。

不把任何商业游戏名当分类名；这一组统一归类为「风格化」，共 30 套。
"""
from __future__ import annotations

import math
import random

import numpy as np

from style_fx_common import (
    FRAMES,
    SIZE,
    add_glow,
    base_grid,
    circle_pts,
    clamp01,
    draw_ellipse,
    draw_line,
    draw_poly,
    ease_out,
    finish,
    lerp,
    nstar_pts,
    over,
    pil_canvas,
    pil_to_layer,
    rot_pts,
    smoothstep,
    star_pts,
)


OUT = (14, 20, 34, 240)
WHITE = (255, 255, 255, 250)


def _rgba(c, a=1.0):
    return (int(max(0, min(255, c[0]))), int(max(0, min(255, c[1]))), int(max(0, min(255, c[2]))), int(max(0, min(255, a * 255))))


def _overlay(rgb, a, img):
    lr, la = pil_to_layer(img)
    return over(rgb, a, lr, la)


def _poly(d, pts, fill=None, outline=OUT, w=3.0, fill_a=1.0, out_a=1.0):
    if fill is not None:
        draw_poly(d, pts, fill=_rgba(fill, fill_a))
    if outline is not None and w > 0:
        draw_poly(d, pts, outline=_rgba(outline, out_a), width=w)


def _diamond(cx, cy, rx, ry=None, rot=0.0):
    if ry is None:
        ry = rx
    pts = [(cx + rx, cy), (cx, cy + ry), (cx - rx, cy), (cx, cy - ry)]
    return rot_pts(pts, rot, cx, cy)


def _rect(cx, cy, hw, hh, rot=0.0):
    pts = [(cx - hw, cy - hh), (cx + hw, cy - hh), (cx + hw, cy + hh), (cx - hw, cy + hh)]
    return rot_pts(pts, rot, cx, cy)


def _chevron(cx, cy, w, h, rot=0.0):
    pts = [(-w, -h * 0.5), (0.0, 0.0), (-w, h * 0.5), (-w * 0.55, h * 0.5), (w * 0.45, 0.0), (-w * 0.55, -h * 0.5)]
    return rot_pts([(cx + x, cy + y) for x, y in pts], rot, cx, cy)


def _ticks(d, r0, r1, n, col, w=2.0, start=0.0, alpha=1.0, rng=None):
    for k in range(n):
        aa = start + k / n * math.tau
        ww = w * (1.0 if k % 3 else 1.8)
        draw_line(d, [(r0 * math.cos(aa), r0 * math.sin(aa)), (r1 * math.cos(aa), r1 * math.sin(aa))], _rgba(col, alpha), width=ww)


def _rays(d, cx, cy, r0, r1, n, col, alpha=1.0, width=2.0, jitter=0.0, rng=None):
    for k in range(n):
        aa = k / n * math.tau + (rng.uniform(-jitter, jitter) if rng else 0.0)
        ra = r0 * (0.8 + 0.35 * rng.random() if rng else 1.0)
        rb = r1 * (0.85 + 0.2 * rng.random() if rng else 1.0)
        draw_line(d, [(cx + ra * math.cos(aa), cy + ra * math.sin(aa)), (cx + rb * math.cos(aa), cy + rb * math.sin(aa))], _rgba(col, alpha), width=width)


def _ring(d, r, col, w, outline=OUT, ow=3.0, out_a=1.0):
    if r <= 0.02:
        return
    if outline is not None and ow > 0:
        draw_ellipse(d, 0, 0, r, r, outline=_rgba(outline, out_a), width=w + ow * 2.0)
    draw_ellipse(d, 0, 0, r, r, outline=_rgba(col, out_a), width=w)


# ── 贴地脉冲系列（flat）─────────────────────────────────────────────────

def fx_pulse(pal, seed, mode="single"):
    rng = random.Random(seed | 5)

    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.06, p) * (1.0 - smoothstep(0.55, 1.0, p))
        x, y, r, ang = base_grid()
        rgb = np.zeros((SIZE, SIZE, 3), dtype=np.float32)
        a = np.zeros((SIZE, SIZE), dtype=np.float32)
        # 硬边光晕：径向分三段，不用柔焦
        glow = (np.exp(-((r / 0.9) ** 4.0)) * 0.5 + (r < 0.38) * 0.12) * env
        rgb, a = add_glow(rgb, a, pal["glow"], glow * 0.6)
        img, d = pil_canvas()
        grow = ease_out(min(1.0, p / 0.5))
        fade = 1.0 - smoothstep(0.55, 1.0, p)
        R = 0.16 + 0.80 * grow
        _ring(d, R, pal["main"], 5.0, OUT, 3.0)
        if mode in ("double", "triple"):
            _ring(d, R * 0.70, pal["main2"], 4.0, OUT, 2.5)
        if mode == "triple":
            _ring(d, R * 0.42, pal["main"], 3.0, OUT, 2.0)
        if mode == "crosshair":
            _ticks(d, R - 0.05, R + 0.08, 4, pal["main"], 4.0, start=0.0)
        else:
            _ticks(d, R - 0.015, R + 0.055, 24, pal["main"], 2.0, alpha=0.9)
        # 四向菱形刻度
        for k in range(4):
            aa = k * math.pi / 2 + p * 0.8
            cx, cy = R * math.cos(aa), R * math.sin(aa)
            _poly(d, _diamond(cx, cy, 0.055, 0.055, aa), pal["main2"], OUT, 2.4)
        # 中心白闪：早期
        if p < 0.36:
            k0 = (1.0 - p / 0.36)
            _poly(d, nstar_pts(0, 0, 0.30 * k0, 0.06 * k0, 4, 0.4), WHITE, None, 0)
            _poly(d, nstar_pts(0, 0, 0.22 * k0, 0.045 * k0, 4, 0.4 + math.pi / 4), pal["bright"], None, 0)
        # 碎片
        for k in range(10):
            aa = rng.random() * math.tau
            rr = (0.25 + 0.7 * rng.random()) * grow
            sk = 0.025 + 0.025 * rng.random()
            _poly(d, _diamond(rr * math.cos(aa), rr * math.sin(aa), sk, sk * 0.5, aa), pal["main2"], None, 0, fill_a=fade)
        rgb, a = _overlay(rgb, a, img)
        return finish(rgb, a)

    return frame


def fx_emp(pal, seed):
    """电磁脉冲：贴地 / 环形分段电弧与雷达刻度向外炸开。"""
    rng = random.Random(seed | 11)

    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.05, p) * (1.0 - smoothstep(0.5, 1.0, p))
        x, y, r, ang = base_grid()
        rgb = np.zeros((SIZE, SIZE, 3), dtype=np.float32)
        a = np.zeros((SIZE, SIZE), dtype=np.float32)
        glow = np.exp(-((r / 0.8) ** 4.0)) * env * 0.35
        rgb, a = add_glow(rgb, a, pal["glow"], glow)
        img, d = pil_canvas()
        grow = ease_out(min(1.0, p / 0.45))
        R = 0.20 + 0.78 * grow
        # 分段环：每段之间留缺口，硬边旋转
        for layer, (rr, w, seg, gap, col) in enumerate(((R, 6.0, 5, 0.16, pal["main"]), (R * 0.68, 4.0, 7, 0.25, pal["main2"]))):
            if rr < 0.05:
                continue
            for s in range(seg):
                a0 = s * math.tau / seg + p * (1.4 if layer == 0 else -1.8) + gap
                a1 = (s + 1) * math.tau / seg + p * (1.4 if layer == 0 else -1.8) - gap
                pts = [(rr * math.cos(a0 + (a1 - a0) * t / 8.0), rr * math.sin(a0 + (a1 - a0) * t / 8.0)) for t in range(9)]
                draw_line(d, pts, OUT, width=w + 6.0)
                draw_line(d, pts, _rgba(col, 0.97), width=w)
        # 雷达刻度
        _ticks(d, R * 0.86, R * 0.96, 32, pal["bright"], 1.8, start=p * 0.6, alpha=0.9)
        # 放射锯齿闪电（硬边折线）
        for k in range(8):
            aa = k / 8.0 * math.tau + p * 0.5
            pts = [(0.22 * math.cos(aa), 0.22 * math.sin(aa))]
            for s in range(1, 5):
                rr = 0.22 + (R - 0.22) * s / 4.0
                off = (0.10 if s % 2 else -0.08) * (0.6 + 0.4 * rng.random())
                pts.append((rr * math.cos(aa + off), rr * math.sin(aa + off)))
            draw_line(d, pts, OUT, width=7.0)
            draw_line(d, pts, _rgba(pal["main2"], 0.95), width=3.4)
            draw_line(d, pts, _rgba(pal["bright"], 0.85), width=1.2)
        # 中心白星
        if p < 0.42:
            k0 = 1.0 - p / 0.42
            _poly(d, nstar_pts(0, 0, 0.26 * k0, 0.07 * k0, 6, p * 4), WHITE, OUT, 2.4)
        rgb, a = _overlay(rgb, a, img)
        return finish(rgb, a)

    return frame


def fx_sonic(pal, seed):
    """声波环：连续多道细锐同心环，像声呐一样向外推。"""
    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.06, p) * (1.0 - smoothstep(0.60, 1.0, p))
        x, y, r, ang = base_grid()
        rgb = np.zeros((SIZE, SIZE, 3), dtype=np.float32)
        a = np.zeros((SIZE, SIZE), dtype=np.float32)
        glow = np.exp(-((r / 0.85) ** 4.0)) * env * 0.26
        rgb, a = add_glow(rgb, a, pal["glow"], glow)
        img, d = pil_canvas()
        for k in range(5):
            t = clamp01(p * 1.45 - k * 0.13)
            if t <= 0:
                continue
            rr = 0.10 + 0.88 * ease_out(t)
            kf = (1.0 - smoothstep(0.72, 1.0, t)) * env
            col = pal["bright"] if k % 2 == 0 else pal["main"]
            w = (4.6 if k == 0 else 3.0) * (1.0 - 0.3 * t)
            draw_ellipse(d, 0, 0, rr, rr, outline=OUT, width=w + 5.0)
            draw_ellipse(d, 0, 0, rr, rr, outline=_rgba(col, kf), width=w)
        # 横向声波刻度线（左右各几道短线）
        for s in (-1, 1):
            for k in range(5):
                xx = s * (0.14 + 0.15 * k + 0.32 * ease_out(p) * (k / 4.0))
                hh = 0.03 + 0.05 * (1.0 - p)
                if abs(xx) < 0.98:
                    draw_line(d, [(xx, -hh), (xx, hh)], _rgba(pal["main2"], 0.85 * env), width=2.4)
        _poly(d, _diamond(0, 0, 0.12 * (1 - 0.4 * p), 0.12 * (1 - 0.4 * p), p * 3), pal["main2"], OUT, 2.6)
        _poly(d, _diamond(0, 0, 0.055 * (1 - 0.4 * p), 0.055 * (1 - 0.4 * p), p * 3), WHITE, None, 0)
        rgb, a = _overlay(rgb, a, img)
        return finish(rgb, a)

    return frame


def fx_heal(pal, seed):
    """治疗脉冲：贴地绿色环 + 上浮十字。"""
    rng = random.Random(seed | 17)

    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.08, p) * (1.0 - smoothstep(0.62, 1.0, p))
        x, y, r, ang = base_grid()
        rgb = np.zeros((SIZE, SIZE, 3), dtype=np.float32)
        a = np.zeros((SIZE, SIZE), dtype=np.float32)
        glow = np.exp(-((r / 0.8) ** 4.0)) * env * 0.30
        rgb, a = add_glow(rgb, a, pal["glow"], glow)
        img, d = pil_canvas()
        grow = ease_out(min(1.0, p / 0.45))
        R = 0.22 + 0.68 * grow
        _ring(d, R, pal["main"], 5.0, OUT, 3.0)
        _ring(d, R * 0.62, pal["main2"], 3.0, OUT, 2.0)
        _ticks(d, R * 0.90, R * 1.02, 16, pal["main2"], 2.0, start=p * 0.7)
        # 环内十字排布
        for k in range(4):
            aa = k * math.pi / 2 + math.pi / 4 + p * 0.6
            cx, cy = R * 0.42 * math.cos(aa), R * 0.42 * math.sin(aa)
            sz = 0.07
            _poly(d, [(cx - sz * 0.32, cy - sz), (cx + sz * 0.32, cy - sz), (cx + sz * 0.32, cy - sz * 0.32), (cx + sz, cy - sz * 0.32),
                      (cx + sz, cy + sz * 0.32), (cx + sz * 0.32, cy + sz * 0.32), (cx + sz * 0.32, cy + sz), (cx - sz * 0.32, cy + sz),
                      (cx - sz * 0.32, cy + sz * 0.32), (cx - sz, cy + sz * 0.32), (cx - sz, cy - sz * 0.32), (cx - sz * 0.32, cy - sz * 0.32)],
                  pal["main2"], OUT, 2.2)
        # 上浮的十字
        for k in range(7):
            aa = rng.random() * math.tau
            t = (p * 1.4 + rng.random()) % 1.0
            cx, cy = 0.55 * rng.uniform(-1, 1), -0.55 + 1.15 * t
            sz = 0.05 + 0.025 * rng.random()
            al = smoothstep(0.0, 0.15, t) * (1.0 - smoothstep(0.75, 1.0, t)) * env
            _poly(d, _rect(cx, cy, sz * 0.32, sz, 0.0), pal["bright"], None, 0, fill_a=al)
            _poly(d, _rect(cx, cy, sz, sz * 0.32, 0.0), pal["bright"], None, 0, fill_a=al)
        rgb, a = _overlay(rgb, a, img)
        return finish(rgb, a)

    return frame


def fx_haste(pal, seed):
    """加速力场：贴地旋转双箭头环 + 前冲速度线。"""
    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.08, p) * (1.0 - smoothstep(0.62, 1.0, p))
        x, y, r, ang = base_grid()
        rgb = np.zeros((SIZE, SIZE, 3), dtype=np.float32)
        a = np.zeros((SIZE, SIZE), dtype=np.float32)
        glow = np.exp(-((r / 0.84) ** 4.0)) * env * 0.28
        rgb, a = add_glow(rgb, a, pal["glow"], glow)
        img, d = pil_canvas()
        grow = ease_out(min(1.0, p / 0.40))
        R = 0.86 * grow
        for rr, w, col, n, dr in ((R, 6.0, pal["main"], 8, 1.2), (R * 0.66, 3.6, pal["main2"], 6, -1.8), (R * 0.34, 2.6, pal["bright"], 4, 2.6)):
            if rr < 0.06:
                continue
            for k in range(n):
                aa = k / n * math.tau + p * dr
                ca, sa = math.cos(aa), math.sin(aa)
                loc = [(-0.10, -0.095), (0.10, 0.0), (-0.10, 0.095), (-0.025, 0.0)]
                pts = [(rr * ca + x_ * ca - y_ * sa, rr * sa + x_ * sa + y_ * ca) for x_, y_ in loc]
                _poly(d, pts, col, OUT, 2.4)
        # 中心菱形与四角
        _poly(d, _diamond(0, 0, 0.16 * grow, 0.16 * grow, p * 2), pal["main"], OUT, 2.8)
        _poly(d, _diamond(0, 0, 0.085 * grow, 0.085 * grow, p * 2), WHITE, None, 0)
        # 外圈速度线
        rng = random.Random(seed | 19)
        for k in range(14):
            aa = rng.random() * math.tau
            r0 = R * rng.uniform(1.02, 1.08)
            ln = rng.uniform(0.08, 0.18)
            draw_line(d, [(r0 * math.cos(aa), r0 * math.sin(aa)), ((r0 + ln) * math.cos(aa), (r0 + ln) * math.sin(aa))],
                      _rgba(pal["bright"], 0.75 * env), width=2.2)
        rgb, a = _overlay(rgb, a, img)
        return finish(rgb, a)

    return frame


def fx_target(pal, seed, mode="mark"):
    """目标标记 / 锁定标记：硬边准星、括号与中心菱形。"""
    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.08, p) * (1.0 - smoothstep(0.62, 1.0, p))
        x, y, r, ang = base_grid()
        rgb = np.zeros((SIZE, SIZE, 3), dtype=np.float32)
        a = np.zeros((SIZE, SIZE), dtype=np.float32)
        glow = np.exp(-((r / 0.72) ** 4.0)) * env * 0.24
        rgb, a = add_glow(rgb, a, pal["glow"], glow)
        img, d = pil_canvas()
        grow = ease_out(min(1.0, p / 0.26))
        R = 0.62 * grow
        if mode == "mark":
            # 分段圆环 + 四角刻度
            for s in range(4):
                a0 = s * math.tau / 4 + 0.20
                a1 = (s + 1) * math.tau / 4 - 0.20
                pts = [(R * math.cos(a0 + (a1 - a0) * t / 10), R * math.sin(a0 + (a1 - a0) * t / 10)) for t in range(11)]
                draw_line(d, pts, OUT, width=9.0)
                draw_line(d, pts, _rgba(pal["main"], 0.96), width=4.4)
            # 四向长刻度
            for k in range(4):
                aa = k * math.pi / 2 + p * 0.5
                draw_line(d, [((R - 0.16) * math.cos(aa), (R - 0.16) * math.sin(aa)), ((R + 0.16) * math.cos(aa), (R + 0.16) * math.sin(aa))], OUT, width=8.0)
                draw_line(d, [((R - 0.16) * math.cos(aa), (R - 0.16) * math.sin(aa)), ((R + 0.16) * math.cos(aa), (R + 0.16) * math.sin(aa))], _rgba(pal["bright"], 0.97), width=3.0)
            _poly(d, _diamond(0, 0, 0.10 * grow, 0.10 * grow, p * 2), pal["main2"], OUT, 2.4)
            _poly(d, _diamond(0, 0, 0.045 * grow, 0.045 * grow, p * 2), WHITE, None, 0)
            _ticks(d, R * 0.76, R * 0.84, 12, pal["main"], 1.8, start=-p * 0.6)
        else:
            # 锁定：四角括号向内收紧 + 中心十字
            gap = 0.14 + 0.10 * (1.0 - ease_out(p))
            L = 0.24 * grow
            for sx in (-1, 1):
                for sy in (-1, 1):
                    cx, cy = sx * (R * 0.72 + gap), sy * (R * 0.72 + gap)
                    pts = [(cx - sx * L, cy), (cx, cy), (cx, cy - sy * L)]
                    draw_line(d, pts, OUT, width=9.0)
                    draw_line(d, pts, _rgba(pal["main"], 0.97), width=4.4)
                    draw_line(d, pts, _rgba(pal["bright"], 0.95), width=1.6)
            # 中心十字
            cl = 0.14 + 0.05 * math.sin(p * 22)
            draw_line(d, [(-cl, 0), (cl, 0)], OUT, width=6.0)
            draw_line(d, [(-cl, 0), (cl, 0)], _rgba(pal["main2"], 0.97), width=2.6)
            draw_line(d, [(0, -cl), (0, cl)], OUT, width=6.0)
            draw_line(d, [(0, -cl), (0, cl)], _rgba(pal["main2"], 0.97), width=2.6)
            # 外旋转碎片弧
            for s in range(3):
                a0 = s * math.tau / 3 + p * 2.2
                pts = [(R * 0.98 * math.cos(a0 + t * 0.5), R * 0.98 * math.sin(a0 + t * 0.5)) for t in range(8)]
                draw_line(d, pts, OUT, width=7.0)
                draw_line(d, pts, _rgba(pal["main"], 0.95), width=3.2)
            # 锁定成功闪光
            hit = smoothstep(0.48, 0.56, p) * (1.0 - smoothstep(0.62, 0.82, p))
            if hit > 0.02:
                _poly(d, nstar_pts(0, 0, 0.34 * hit, 0.07 * hit, 4, 0.3), WHITE, None, 0, fill_a=hit)
                _ring(d, 0.30 + 0.25 * (1 - hit), pal["bright"], 2.4, out_a=hit)
        rgb, a = _overlay(rgb, a, img)
        return finish(rgb, a)

    return frame


# ── 碎裂 / 星芒 ─────────────────────────────────────────────────────────

def fx_shatter(pal, seed, shape="diamond"):
    """几何碎裂：菱形 / 六边 / 三角碎片从中心爆开，硬边描边。"""
    rng = random.Random(seed | 23)
    n = {"diamond": 10, "hex": 9, "tri": 12}[shape]
    shards = []
    for k in range(n):
        aa = k / n * math.tau + rng.uniform(-0.16, 0.16)
        rr = 0.62 + 0.30 * rng.random()
        sz = 0.13 + 0.09 * rng.random()
        spin = rng.uniform(-2.6, 2.6)
        inner = rng.random()

    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.07, p) * (1.0 - smoothstep(0.56, 1.0, p))
        x, y, r, ang = base_grid()
        rgb = np.zeros((SIZE, SIZE, 3), dtype=np.float32)
        a = np.zeros((SIZE, SIZE), dtype=np.float32)
        glow = np.exp(-((r / 0.6) ** 4.0)) * env * 0.34
        rgb, a = add_glow(rgb, a, pal["glow"], glow)
        img, d = pil_canvas()
        grow = ease_out(min(1.0, p / 0.40))
        fade = 1.0 - smoothstep(0.60, 1.0, p)
        # 中心爆星
        R0 = 0.28 * (0.4 + 0.6 * grow)
        if shape == "diamond":
            _poly(d, nstar_pts(0, 0, R0, R0 * 0.36, 4, math.pi / 4 + p), pal["bright"], OUT, 4.0)
            _poly(d, nstar_pts(0, 0, R0 * 0.58, R0 * 0.2, 4, math.pi / 4 + p), WHITE, None, 0)
        elif shape == "hex":
            _poly(d, circle_pts(0, 0, R0, n=6, rot=p), pal["bright"], OUT, 4.0)
            _poly(d, circle_pts(0, 0, R0 * 0.56, n=6, rot=p + math.pi / 6), pal["main2"], OUT, 2.4)
            _poly(d, circle_pts(0, 0, R0 * 0.28, n=6, rot=p), WHITE, None, 0)
        else:
            _poly(d, nstar_pts(0, 0, R0, R0 * 0.28, 3, p), pal["bright"], OUT, 4.0)
            _poly(d, nstar_pts(0, 0, R0, R0 * 0.28, 3, p + math.pi), pal["main2"], OUT, 3.0)
            _poly(d, nstar_pts(0, 0, R0 * 0.34, R0 * 0.10, 3, p), WHITE, None, 0)
        # 碎片
        for k in range(n):
            aa = k / n * math.tau + rng.uniform(-0.16, 0.16)
            rr = (0.72 + 0.3 * rng.random()) * grow
            sz = 0.13 + 0.09 * rng.random()
            spin = rng.uniform(-2.6, 2.6)
            cx, cy = 0.10 + rr * 0.86 * math.cos(aa), rr * 0.86 * math.sin(aa) + 0.04
            rot = spin * p * 0.8 + aa
            if shape == "diamond":
                pts = _diamond(cx, cy, sz * 1.25, sz * 0.52, rot)
            elif shape == "hex":
                pts = circle_pts(cx, cy, sz, n=6, rot=rot)
            else:
                pts = [(cx + sz * 1.25 * math.cos(rot + q * math.tau / 3), cy + sz * 1.25 * math.sin(rot + q * math.tau / 3)) for q in range(3)]
            fill = pal["main"] if k % 2 == 0 else pal["main2"]
            if shape == "diamond" and k % 3 == 0:
                fill = pal["bright"]
            _poly(d, pts, fill, OUT, 3.2, fill_a=fade)
            # 碎片高光切面
            if k % 2 == 0:
                hp = [(cx + (px_ - cx) * 0.52, cy + (py_ - cy) * 0.52) for px_, py_ in pts]
                draw_poly(d, hp, fill=_rgba(WHITE, 0.55 * fade))
        # 放射速度线
        rngl = random.Random(seed | 29)
        for k in range(10):
            aa = rngl.random() * math.tau
            r0 = 0.35 + 0.45 * grow * rngl.random()
            r1 = r0 + 0.16 + 0.16 * rngl.random()
            draw_line(d, [(r0 * math.cos(aa), r0 * math.sin(aa)), (r1 * math.cos(aa), r1 * math.sin(aa))], _rgba(pal["bright"], 0.78 * fade), width=2.0)
        rgb, a = _overlay(rgb, a, img)
        return finish(rgb, a)

    return frame


def fx_armor_star(pal, seed):
    """护甲星芒：菱形核心 + 八向硬边星芒与三角碎片。"""
    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.06, p) * (1.0 - smoothstep(0.52, 1.0, p))
        x, y, r, ang = base_grid()
        rgb = np.zeros((SIZE, SIZE, 3), dtype=np.float32)
        a = np.zeros((SIZE, SIZE), dtype=np.float32)
        glow = np.exp(-((r / 0.64) ** 4.0)) * env * 0.30
        rgb, a = add_glow(rgb, a, pal["glow"], glow)
        img, d = pil_canvas()
        grow = ease_out(min(1.0, p / 0.34))
        fade = 1.0 - smoothstep(0.56, 1.0, p)
        R = (0.25 + 0.65 * grow) * (1.0 + 0.04 * math.sin(p * 18))
        # 8 向长星芒（窄三角）
        for k in range(8):
            aa = k * math.tau / 8 + p * 0.35
            ln = R if k % 2 == 0 else R * 0.68
            ww = 0.09 if k % 2 == 0 else 0.065
            ca, sa = math.cos(aa), math.sin(aa)
            pts = [(ln * ca, ln * sa), (ww * -sa, ww * ca), (-ww * -sa, -ww * ca)]
            # 修正：底边绕中心
            pts = [(ln * ca + 0.0, ln * sa + 0.0), (0.02 * ca - ww * sa, 0.02 * sa + ww * ca), (0.02 * ca + ww * sa, 0.02 * sa - ww * ca)]
            _poly(d, pts, pal["main"] if k % 2 == 0 else pal["main2"], OUT, 3.2, fill_a=fade)
        # 中心菱形层
        _poly(d, _diamond(0, 0, 0.26 * grow, 0.30 * grow, p * 0.6), pal["bright"], OUT, 4.0)
        _poly(d, _diamond(0, 0, 0.17 * grow, 0.20 * grow, p * 0.6), WHITE, None, 0)
        _poly(d, _diamond(0, 0, 0.085 * grow, 0.10 * grow, p * 0.6), pal["main2"], None, 0)
        # 外圈短刻度
        _ticks(d, R * 1.08, R * 1.22, 16, pal["bright"], 2.0, start=p, alpha=0.8 * fade)
        rgb, a = _overlay(rgb, a, img)
        return finish(rgb, a)

    return frame


def fx_prism_shards(pal, seed):
    """棱镜碎片：半透明三角棱镜向四周飞散，带彩虹色面。"""
    rng = random.Random(seed | 31)
    cols = [(110, 240, 232), (126, 180, 255), (196, 140, 255), (255, 130, 190), (255, 214, 120)]
    shards = []
    for k in range(10):
        aa = k / 10.0 * math.tau + rng.uniform(-0.2, 0.2)
        shards.append((aa, 0.65 + 0.32 * rng.random(), 0.15 + 0.10 * rng.random(), rng.uniform(-2.2, 2.2), cols[k % len(cols)]))

    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.08, p) * (1.0 - smoothstep(0.56, 1.0, p))
        x, y, r, ang = base_grid()
        rgb = np.zeros((SIZE, SIZE, 3), dtype=np.float32)
        a = np.zeros((SIZE, SIZE), dtype=np.float32)
        glow = np.exp(-((r / 0.62) ** 4.0)) * env * 0.28
        rgb, a = add_glow(rgb, a, (150, 210, 255), glow)
        img, d = pil_canvas()
        grow = ease_out(min(1.0, p / 0.40))
        fade = 1.0 - smoothstep(0.58, 1.0, p)
        # 中心白棱镜
        _poly(d, circle_pts(0, 0, 0.20 * (0.4 + 0.6 * grow), n=3, rot=p * 0.4), WHITE, OUT, 3.6)
        _poly(d, circle_pts(0, 0, 0.12 * (0.4 + 0.6 * grow), n=3, rot=p * 0.4 + math.pi), (180, 236, 255), OUT, 2.0)
        for (aa, dist, sz, spin, col) in shards:
            dd = 0.14 + dist * 0.72 * grow
            cx, cy = dd * math.cos(aa), dd * math.sin(aa)
            rot = aa + spin * p * 0.5
            pts = [(cx + sz * 1.25 * math.cos(rot + q * math.tau / 3), cy + sz * 1.25 * math.sin(rot + q * math.tau / 3)) for q in range(3)]
            _poly(d, pts, col, OUT, 3.0, fill_a=0.78 * fade, out_a=fade)
            # 棱镜亮面
            tri2 = [(cx + (px_ - cx) * 0.55 + sz * 0.12, cy + (py_ - cy) * 0.55 + sz * 0.12) for px_, py_ in pts]
            draw_poly(d, tri2, fill=_rgba(WHITE, 0.65 * fade))
            # 细光线
            draw_line(d, [(cx, cy), (cx + 0.20 * math.cos(rot + math.pi / 6), cy + 0.20 * math.sin(rot + math.pi / 6))], _rgba(col, 0.55 * fade), width=1.8)
        rgb, a = _overlay(rgb, a, img)
        return finish(rgb, a)

    return frame


# ── 斩击 / 光束 / 弹体 ─────────────────────────────────────────────────

def fx_arc_blade(pal, seed, mode="single"):
    """弧刃斩：硬边几何刃弧（窄月牙多边形），断口平直，带刻度与菱形火花。"""
    rng = random.Random(seed | 37)

    def _blade(d, mid, half, r_out, r_in, col, bright, alpha=1.0):
        if half < 0.04:
            return
        n = 26
        outer = []
        inner = []
        for k in range(n):
            u = k / (n - 1)
            aa = mid - half + 2 * half * u
            taper = math.sin(math.pi * u) ** 0.55
            inner.append(((r_out - (r_out - r_in) * taper) * math.cos(aa), (r_out - (r_out - r_in) * taper) * math.sin(aa)))
            outer.append((r_out * math.cos(aa), r_out * math.sin(aa)))
        pts = outer + inner[::-1]
        _poly(d, pts, col, OUT, 3.2, fill_a=alpha, out_a=alpha)
        # 刃口亮线
        cut = []
        for k in range(1, n - 1):
            u = k / (n - 1)
            aa = mid - half + 2 * half * u
            rr = r_out - 0.025 - 0.02 * math.sin(math.pi * u)
            cut.append((rr * math.cos(aa), rr * math.sin(aa)))
        draw_line(d, cut, _rgba(bright, alpha), width=3.4)

    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.06, p) * (1.0 - smoothstep(0.52, 1.0, p))
        x, y, r, ang = base_grid()
        rgb = np.zeros((SIZE, SIZE, 3), dtype=np.float32)
        a = np.zeros((SIZE, SIZE), dtype=np.float32)
        glow = np.exp(-((r / 0.72) ** 4.0)) * env * 0.25
        rgb, a = add_glow(rgb, a, pal["glow"], glow)
        img, d = pil_canvas()
        fade = 1.0 - smoothstep(0.55, 1.0, p)
        t = ease_out(clamp01(p / 0.44))
        if mode == "cross":
            _blade(d, math.radians(50), math.radians(92) * t, 0.98, 0.70, pal["main"], pal["bright"], 1.0)
            t2 = ease_out(clamp01((p - 0.14) / 0.42))
            if t2 > 0:
                _blade(d, math.radians(130), math.radians(90) * t2, 0.98, 0.70, pal["main2"], pal["bright"], 1.0)
        elif mode == "twin":
            _blade(d, math.radians(45), math.radians(100) * t, 1.0, 0.74, pal["main"], pal["bright"], 1.0)
            t2 = ease_out(clamp01((p - 0.10) / 0.40))
            if t2 > 0:
                _blade(d, math.radians(135), math.radians(90) * t2, 1.0, 0.74, pal["main2"], pal["bright"], 1.0)
        else:
            _blade(d, math.radians(58), math.radians(118) * t, 1.0, 0.72, pal["main"], pal["bright"], 1.0)
        # 断口速度线
        for k in range(7):
            aa = rng.random() * math.tau
            r0 = 0.45 + 0.3 * rng.random()
            ln = 0.16 + 0.16 * rng.random()
            draw_line(d, [(r0 * math.cos(aa), r0 * math.sin(aa)), ((r0 + ln) * math.cos(aa), (r0 + ln) * math.sin(aa))],
                      _rgba(pal["bright"], 0.7 * fade), width=2.0)
        # 菱形火花
        for k in range(5):
            aa = rng.random() * math.tau
            rr = 0.35 + 0.55 * rng.random()
            sk = 0.035 + 0.03 * rng.random()
            _poly(d, _diamond(rr * math.cos(aa), rr * math.sin(aa), sk, sk * 1.6, aa + p * 3), pal["bright"], OUT, 1.8, fill_a=fade)
        rgb, a = _overlay(rgb, a, img)
        return finish(rgb, a)

    return frame


def fx_tracer(pal, seed, mode="shot"):
    """曳光弹 / 飞镖 / 火花喷束：硬边弹道。"""
    rng = random.Random(seed | 41)

    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.05, p) * (1.0 - smoothstep(0.65, 1.0, p))
        x, y, r, ang = base_grid()
        rgb = np.zeros((SIZE, SIZE, 3), dtype=np.float32)
        a = np.zeros((SIZE, SIZE), dtype=np.float32)
        glow = np.exp(-((r / 0.62) ** 4.0)) * env * 0.22
        rgb, a = add_glow(rgb, a, pal["glow"], glow)
        img, d = pil_canvas()
        if mode == "jet":
            # 从原点向右上喷出的锥形火花束
            for k in range(26):
                aa = rng.uniform(-0.42, 0.42)
                sp = 0.35 + 0.75 * rng.random()
                t = clamp01(p * 1.1)
                r0 = 0.05 + sp * 0.62 * t
                L = 0.08 + 0.16 * rng.random()
                r1 = min(1.15, r0 + L)
                x0s, y0s = r0 * math.cos(aa), r0 * math.sin(aa)
                x1s, y1s = r1 * math.cos(aa), r1 * math.sin(aa)
                col = pal["bright"] if k % 3 == 0 else pal["main"]
                draw_line(d, [(x0s, y0s), (x1s, y1s)], _rgba(OUT, 0.9), width=5.0)
                draw_line(d, [(x0s, y0s), (x1s, y1s)], _rgba(col, 0.95), width=2.4)
            _poly(d, _diamond(0.02, 0.0, 0.11 * (1 - 0.3 * p), 0.09 * (1 - 0.3 * p), 0.0), WHITE, OUT, 2.6)
            # 锥形边框线
            for s in (-1, 1):
                aa = s * 0.42
                draw_line(d, [(0.03, 0.0), (1.05 * ease_out(min(1.0, p / 0.7)) * math.cos(aa), 1.05 * math.sin(aa))], _rgba(pal["bright"], 0.35 * env), width=2.0)
        else:
            t = ease_out(min(1.0, p / 0.68))
            cx = -0.72 + 1.48 * t
            cy = -0.42 + 0.86 * t + (0.10 * math.sin(p * 6) if mode == "dart" else 0.0)
            ang0 = math.atan2(0.86, 1.48)
            if mode == "shot":
                # 细长曳光弹：亮芯 + 封套 + 尾线
                ca, sa = math.cos(ang0), math.sin(ang0)
                tail = 0.55 * (1.0 - 0.3 * p)
                for w_, col, al in ((0.065, OUT, 1.0), (0.045, pal["main"], 1.0), (0.022, pal["bright"], 1.0), (0.009, WHITE, 1.0)):
                    p0 = (cx - tail * ca, cy - tail * sa)
                    p1 = (cx + 0.12 * ca, cy + 0.12 * sa)
                    px_, py_ = -sa * w_, ca * w_
                    pts = [(p0[0] + px_, p0[1] + py_), (p1[0] + px_, p1[1] + py_), (p1[0] - px_, p1[1] - py_), (p0[0] - px_, p0[1] - py_)]
                    draw_poly(d, pts, fill=_rgba(col, al))
                _poly(d, _diamond(cx + 0.04, cy + 0.02, 0.11, 0.10, 0.0), WHITE, OUT, 2.4)
                # 尾端刻度线
                for k in range(4):
                    u = 0.2 + k * 0.16
                    xx, yy = cx - tail * u * ca, cy - tail * u * sa
                    draw_line(d, [(xx - sa * 0.06, yy + ca * 0.06), (xx + sa * 0.06, yy - ca * 0.06)], _rgba(pal["bright"], 0.8 * env), width=1.8)
            elif mode == "dart":
                # 三枚菱形飞镖旋转拖尾
                for k in range(3):
                    ph = p * 2.6 + k * 0.55
                    dx = cx - 0.18 * k * math.cos(ang0) - 0.05 * k
                    dy = cy - 0.18 * k * math.sin(ang0) + 0.09 * math.sin(ph * 3) * k
                    rot = ang0 + math.sin(ph) * 0.25
                    pts = rot_pts([(0.15, 0.0), (0.0, 0.085), (-0.13, 0.0), (0.0, -0.085)], rot)
                    pts = [(dx + px_, dy + py_) for px_, py_ in pts]
                    _poly(d, pts, pal["main"] if k == 0 else pal["main2"], OUT, 2.8, fill_a=1.0 - 0.22 * k)
                    _poly(d, _diamond(dx, dy, 0.035, 0.025, rot), WHITE, None, 0)
                    # 拖尾
                    tx, ty = dx - 0.40 * math.cos(ang0), dy - 0.40 * math.sin(ang0)
                    draw_line(d, [(tx, ty), (dx, dy)], _rgba(pal["bright"], 0.5 * env), width=2.2)
            else:  # orb / 能量弹
                rad = 0.22 + 0.05 * math.sin(p * 20)
                # 拖尾
                draw_line(d, [(cx - 0.55 * math.cos(ang0), cy - 0.55 * math.sin(ang0)), (cx, cy)], _rgba(OUT, 0.9), width=18.0)
                draw_line(d, [(cx - 0.52 * math.cos(ang0), cy - 0.52 * math.sin(ang0)), (cx, cy)], _rgba(pal["main"], 0.85), width=9.0)
                draw_line(d, [(cx - 0.42 * math.cos(ang0), cy - 0.42 * math.sin(ang0)), (cx, cy)], _rgba(pal["bright"], 0.85), width=3.6)
                # 菱形弹体
                _poly(d, _diamond(cx, cy, rad * 1.15, rad, ang0), pal["main"], OUT, 3.6)
                _poly(d, _diamond(cx - 0.01, cy + 0.01, rad * 0.72, rad * 0.62, ang0), pal["bright"], None, 0)
                _poly(d, _diamond(cx - 0.02, cy + 0.02, rad * 0.32, rad * 0.28, ang0), WHITE, None, 0)
        rgb, a = _overlay(rgb, a, img)
        return finish(rgb, a)

    return frame


def fx_beam(pal, seed, mode="snipe"):
    """狙击光束 / 棱镜光束：横向硬边激光。"""
    rng = random.Random(seed | 43)

    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.06, p) * (1.0 - smoothstep(0.60, 1.0, p))
        x, y, r, ang = base_grid()
        rgb = np.zeros((SIZE, SIZE, 3), dtype=np.float32)
        a = np.zeros((SIZE, SIZE), dtype=np.float32)
        band = np.exp(-((y / (0.12 if mode == "snipe" else 0.26)) ** 4.0)) * env
        rgb, a = add_glow(rgb, a, pal["glow"], band * 0.30)
        img, d = pil_canvas()
        ext = -1.0 + 2.05 * ease_out(min(1.0, p / 0.36))
        if mode == "snipe":
            # 细亮线 + 白芯 + 枪口星
            for w_, col in ((0.075, OUT), (0.046, pal["main"]), (0.020, pal["bright"]), (0.007, WHITE)):
                draw_poly(d, [(-1.02, -w_ * 0.35), (ext, -w_), (ext, w_), (-1.02, w_ * 0.35)], fill=_rgba(col, 1.0))
            # 沿线菱形闪光
            for k in range(5):
                xx = -0.85 + 1.6 * ((k * 0.23 + p * 0.9) % 1.0) * ease_out(min(1.0, p / 0.36))
                _poly(d, _diamond(min(xx, ext), 0.0, 0.07, 0.035, 0.0), WHITE, None, 0, fill_a=0.9 * env)
            # 枪口爆闪
            mx = -0.90
            _poly(d, nstar_pts(mx, 0, 0.24 * (0.5 + 0.5 * env), 0.06, 4, 0.0), pal["bright"], OUT, 2.8)
            _poly(d, nstar_pts(mx, 0, 0.13 * (0.5 + 0.5 * env), 0.03, 4, math.pi / 4), WHITE, None, 0)
            _poly(d, _diamond(ext, 0, 0.11, 0.07, 0.0), WHITE, OUT, 2.2)
        else:
            # 宽棱镜光束：外层暗描边 + 主色 + 中层亮色 + 白芯 + 内部分色带
            w = 0.25 + 0.04 * math.sin(p * 22)
            pts = lambda a_, b_, c_, d_: [(-1.02, -a_), (ext, -w * b_), (ext, w * c_), (-1.02, d_)]
            _poly(d, pts(0.10, 1.18, 1.18, 0.10), OUT, OUT, 6.0)
            _poly(d, [(-1.0, -0.07), (ext, -w * 0.95), (ext, w * 0.95), (-1.0, 0.07)], pal["main"], None, 0)
            _poly(d, [(-1.0, -0.035), (ext, -w * 0.55), (ext, w * 0.55), (-1.0, 0.035)], pal["main2"], None, 0)
            _poly(d, [(-1.0, -0.015), (ext, -w * 0.24), (ext, w * 0.24), (-1.0, 0.015)], pal["bright"], None, 0)
            draw_line(d, [(-1.0, 0.0), (ext, 0.0)], WHITE, width=2.6)
            # 光束内刻度
            for k in range(8):
                xx = -0.85 + 1.75 * ((k / 8.0 + p * 0.6) % 1.0)
                if xx < ext - 0.03:
                    draw_line(d, [(xx, -w * 0.62), (xx, w * 0.62)], _rgba(OUT, 0.55), width=2.0)
            # 炮口环 + 端点星
            _poly(d, _diamond(-0.86, 0, 0.10, 0.24, 0.0), pal["bright"], OUT, 3.0)
            _poly(d, nstar_pts(ext, 0, 0.18, 0.05, 4, 0.0), pal["bright"], OUT, 2.8)
        rgb, a = _overlay(rgb, a, img)
        return finish(rgb, a)

    return frame


def fx_thrust(pal, seed):
    """推进尾焰：自下而上（喷口在底部）的硬边折线尾焰。"""
    rng = random.Random(seed | 47)

    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.10, p) * (1.0 - smoothstep(0.62, 1.0, p))
        x, y, r, ang = base_grid()
        rgb = np.zeros((SIZE, SIZE, 3), dtype=np.float32)
        a = np.zeros((SIZE, SIZE), dtype=np.float32)
        glow = np.exp(-((r / 0.62) ** 4.0)) * env * 0.26
        rgb, a = add_glow(rgb, a, pal["glow"], glow)
        img, d = pil_canvas()
        grow = ease_out(min(1.0, p / 0.30))
        L = (0.55 + 0.35 * grow) * (1.0 + 0.06 * math.sin(p * 20))
        w = 0.23 + 0.03 * math.sin(p * 16)
        # 多层硬边菱形尾焰
        _poly(d, _diamond(0.0, -0.28 + L * 0.5, w * 1.20, L * 0.62, 0.0), OUT, OUT, 6.0)
        _poly(d, _diamond(0.0, -0.28 + L * 0.47, w, L * 0.56, 0.0), pal["main"], None, 0)
        _poly(d, _diamond(0.0, -0.28 + L * 0.38, w * 0.66, L * 0.40, 0.0), pal["main2"], None, 0)
        _poly(d, _diamond(0.0, -0.30 + L * 0.26, w * 0.32, L * 0.22, 0.0), WHITE, None, 0)
        # 两侧喷口
        _poly(d, _diamond(-w * 1.35, -0.58, w * 0.42, 0.20, 0.0), pal["main2"], OUT, 3.0)
        _poly(d, _diamond(w * 1.35, -0.58, w * 0.42, 0.20, 0.0), pal["main2"], OUT, 3.0)
        _poly(d, _diamond(-w * 1.35, -0.60, w * 0.18, 0.10, 0.0), WHITE, None, 0)
        _poly(d, _diamond(w * 1.35, -0.60, w * 0.18, 0.10, 0.0), WHITE, None, 0)
        # 喷口环
        draw_line(d, [(-w * 1.05, -0.64), (w * 1.05, -0.64)], OUT, width=9.0)
        draw_line(d, [(-w * 1.05, -0.64), (w * 1.05, -0.64)], _rgba(pal["bright"], 0.95), width=4.0)
        # 尾焰速度线
        for k in range(10):
            xx = rng.uniform(-0.55, 0.55)
            y0 = -0.55 + rng.uniform(0.0, 0.5) + 0.3 * p
            ln = 0.08 + 0.10 * rng.random()
            draw_line(d, [(xx, y0), (xx, min(0.98, y0 + ln))], _rgba(pal["bright"], 0.7 * env), width=2.0)
        rgb, a = _overlay(rgb, a, img)
        return finish(rgb, a)

    return frame


def fx_flare(pal, seed):
    """爆闪弹：菱形爆闪核心 + 硬边星芒 + 快速扩散环。"""
    rng = random.Random(seed | 53)

    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.04, p) * (1.0 - smoothstep(0.46, 1.0, p))
        x, y, r, ang = base_grid()
        rgb = np.zeros((SIZE, SIZE, 3), dtype=np.float32)
        a = np.zeros((SIZE, SIZE), dtype=np.float32)
        glow = np.exp(-((r / 0.56) ** 4.0)) * env * 0.42
        rgb, a = add_glow(rgb, a, pal["glow"], glow)
        img, d = pil_canvas()
        grow = ease_out(min(1.0, p / 0.22))
        R = (0.3 + 0.55 * grow) * (1.0 - 0.15 * smoothstep(0.3, 1.0, p))
        # 四向长菱形星芒 + 四向短星芒
        for k in range(4):
            aa = k * math.pi / 2 + p * 0.5
            long_ = R if k % 2 == 0 else R * 0.66
            ca, sa = math.cos(aa), math.sin(aa)
            pts = [(long_ * ca, long_ * sa), (-0.06 * sa, 0.06 * ca), (-0.10 * ca, -0.10 * sa), (0.06 * sa, -0.06 * ca)]
            _poly(d, pts, pal["main"], OUT, 3.0)
        for k in range(4):
            aa = k * math.pi / 2 + math.pi / 4 + p * 0.5
            ca, sa = math.cos(aa), math.sin(aa)
            pts = [(R * 0.55 * ca, R * 0.55 * sa), (-0.09 * sa, 0.09 * ca), (-0.05 * ca, -0.05 * sa), (0.09 * sa, -0.09 * ca)]
            _poly(d, pts, pal["main2"], OUT, 2.4)
        # 中心菱形白芯
        _poly(d, _diamond(0, 0, 0.28 * grow, 0.28 * grow, 0.0), pal["bright"], OUT, 3.0)
        _poly(d, _diamond(0, 0, 0.16 * grow, 0.16 * grow, 0.0), WHITE, None, 0)
        # 扩散环
        rr = 0.24 + 0.68 * ease_out(min(1.0, p / 0.6))
        _ring(d, rr, pal["bright"], 3.0, OUT, 2.0)
        # 小菱形碎光
        for k in range(8):
            aa = rng.random() * math.tau
            dd = rr * rng.uniform(0.9, 1.12)
            sk = 0.035 + 0.03 * rng.random()
            _poly(d, _diamond(dd * math.cos(aa), dd * math.sin(aa), sk, sk * 1.5, aa + p * 3), pal["bright"], OUT, 1.8, fill_a=env)
        rgb, a = _overlay(rgb, a, img)
        return finish(rgb, a)

    return frame


# ── 护盾 / 屏障 / 裂隙 ─────────────────────────────────────────────────

def fx_hex_shield(pal, seed):
    """六边护盾：薄而挺括的多层六边形，内部晶格线，受击闪白。"""
    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.08, p) * (1.0 - smoothstep(0.66, 1.0, p))
        x, y, r, ang = base_grid()
        rgb = np.zeros((SIZE, SIZE, 3), dtype=np.float32)
        a = np.zeros((SIZE, SIZE), dtype=np.float32)
        glow = np.exp(-((r / 0.70) ** 4.0)) * env * 0.28
        rgb, a = add_glow(rgb, a, pal["glow"], glow)
        img, d = pil_canvas()
        grow = ease_out(min(1.0, p / 0.20))
        R = 0.78 * grow * (1.0 + 0.025 * math.sin(p * 20))
        # 外六边形：深色半透明填充 + 双线边
        outer = circle_pts(0, 0, R, n=6, rot=math.pi / 6)
        _poly(d, outer, pal["deep"], OUT, 5.0, fill_a=0.42)
        _poly(d, outer, None, pal["main"], 3.6)
        _poly(d, circle_pts(0, 0, R * 0.88, n=6, rot=math.pi / 6), None, pal["main2"], 1.8)
        # 晶格：六边形内部 6 条辐射线 + 内六边形
        for k in range(6):
            aa = k * math.tau / 6
            draw_line(d, [(R * 0.36 * math.cos(aa), R * 0.36 * math.sin(aa)), (R * 0.86 * math.cos(aa), R * 0.86 * math.sin(aa))], _rgba(pal["bright"], 0.50), width=1.6)
        _poly(d, circle_pts(0, 0, R * 0.44, n=6, rot=math.pi / 6), None, pal["bright"], 1.8)
        _poly(d, circle_pts(0, 0, R * 0.20, n=6, rot=0.0), pal["main2"], OUT, 2.0, fill_a=0.85)
        # 顶角闪点
        for k in range(6):
            aa = k * math.tau / 6 + math.pi / 6
            _poly(d, _diamond(R * 0.99 * math.cos(aa), R * 0.99 * math.sin(aa), 0.045, 0.045, aa), WHITE, OUT, 1.8)
        # 受击高光
        hit = smoothstep(0.22, 0.30, p) * (1.0 - smoothstep(0.40, 0.64, p))
        if hit > 0.02:
            cx, cy = 0.14, 0.12
            _poly(d, nstar_pts(cx, cy, 0.26 * hit, 0.06 * hit, 4, 0.4), WHITE, None, 0, fill_a=hit)
            _poly(d, _diamond(cx, cy, 0.20 * hit, 0.20 * hit, 0.4), None, pal["bright"], 2.0, out_a=hit)
            for k in range(3):
                aa = 0.6 + k * 1.2
                draw_line(d, [(cx, cy), (cx + 0.36 * hit * math.cos(aa), cy + 0.36 * hit * math.sin(aa))], _rgba(OUT, hit), width=4.0)
                draw_line(d, [(cx, cy), (cx + 0.36 * hit * math.cos(aa), cy + 0.36 * hit * math.sin(aa))], _rgba(pal["bright"], hit), width=1.6)
        rgb, a = _overlay(rgb, a, img)
        return finish(rgb, a)

    return frame


def fx_barrier(pal, seed):
    """屏障墙：竖立的矩形能量墙 + 六边晶格 + 扫描线。"""
    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.10, p) * (1.0 - smoothstep(0.68, 1.0, p))
        x, y, r, ang = base_grid()
        rgb = np.zeros((SIZE, SIZE, 3), dtype=np.float32)
        a = np.zeros((SIZE, SIZE), dtype=np.float32)
        glow = np.exp(-((r / 0.7) ** 4.0)) * env * 0.25
        rgb, a = add_glow(rgb, a, pal["glow"], glow)
        img, d = pil_canvas()
        grow = ease_out(min(1.0, p / 0.26))
        hw = 0.62 * grow
        hh = 0.76 * grow
        # 墙体：切角矩形
        cut = 0.10
        wall = [(-hw + cut, hh), (hw - cut, hh), (hw, hh - cut), (hw, -hh + cut), (hw - cut, -hh), (-hw + cut, -hh), (-hw, -hh + cut), (-hw, hh - cut)]
        _poly(d, wall, pal["deep"], OUT, 5.0, fill_a=0.46)
        _poly(d, wall, None, pal["main"], 3.4)
        # 六边晶格（裁剪在墙内）
        step = 0.24
        for row in range(-3, 4):
            for col in range(-3, 4):
                cx = (col + (0.5 if row % 2 else 0.0)) * step
                cy = row * step * 0.86
                if abs(cx) > hw - 0.12 or abs(cy) > hh - 0.12:
                    continue
                hx = circle_pts(cx, cy, 0.105, n=6, rot=0.0)
                _poly(d, hx, None, pal["main2"], 1.5, out_a=0.65)
        # 扫描线
        scan_y = -hh + 2 * hh * ((p * 1.6) % 1.0)
        draw_line(d, [(-hw + 0.05, scan_y), (hw - 0.05, scan_y)], _rgba(pal["bright"], 0.75 * env), width=3.0)
        # 顶底横梁
        draw_line(d, [(-hw, hh), (hw, hh)], OUT, width=7.0)
        draw_line(d, [(-hw, hh), (hw, hh)], _rgba(pal["bright"], 0.95), width=3.0)
        draw_line(d, [(-hw, -hh), (hw, -hh)], OUT, width=7.0)
        draw_line(d, [(-hw, -hh), (hw, -hh)], _rgba(pal["bright"], 0.95), width=3.0)
        # 四角菱形
        for sx in (-1, 1):
            for sy in (-1, 1):
                _poly(d, _diamond(sx * hw, sy * hh, 0.075, 0.075, 0.0), pal["main2"], OUT, 2.4)
        rgb, a = _overlay(rgb, a, img)
        return finish(rgb, a)

    return frame


def fx_rift_gate(pal, seed):
    """裂隙之门：竖立的菱形传送裂隙 + 分段旋转环 + 吸入粒子。"""
    rng = random.Random(seed | 59)

    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.10, p) * (1.0 - smoothstep(0.66, 1.0, p))
        x, y, r, ang = base_grid()
        rgb = np.zeros((SIZE, SIZE, 3), dtype=np.float32)
        a = np.zeros((SIZE, SIZE), dtype=np.float32)
        glow = np.exp(-((r / 0.62) ** 4.0)) * env * 0.34
        rgb, a = add_glow(rgb, a, pal["glow"], glow)
        img, d = pil_canvas()
        grow = ease_out(min(1.0, p / 0.26))
        hh = 0.78 * grow
        hw = 0.30 * grow * (1.0 + 0.05 * math.sin(p * 16))
        # 外分段环（椭圆）
        for s in range(6):
            a0 = s * math.tau / 6 + p * 0.8
            a1 = a0 + 0.72
            pts = [(0.66 * math.cos(a0 + (a1 - a0) * t / 10), 0.74 * math.sin(a0 + (a1 - a0) * t / 10)) for t in range(11)]
            draw_line(d, pts, OUT, width=9.0)
            draw_line(d, pts, _rgba(pal["main"], 0.95), width=4.4)
        # 裂隙本体：立起的菱形
        gate = [(0, hh), (hw, 0), (0, -hh), (-hw, 0)]
        _poly(d, gate, OUT, OUT, 7.0)
        _poly(d, [(0, hh * 0.88), (hw * 0.84, 0), (0, -hh * 0.88), (-hw * 0.84, 0)], pal["main"], None, 0, fill_a=0.80)
        _poly(d, [(0, hh * 0.62), (hw * 0.50, 0), (0, -hh * 0.62), (-hw * 0.50, 0)], pal["main2"], None, 0)
        _poly(d, [(0, hh * 0.30), (hw * 0.20, 0), (0, -hh * 0.30), (-hw * 0.20, 0)], WHITE, None, 0)
        # 横向裂纹光
        for k in range(3):
            yy = -hh * 0.45 + k * hh * 0.45 + 0.03 * math.sin(p * 14 + k)
            draw_line(d, [(-hw * 0.55, yy), (hw * 0.55, yy)], _rgba(WHITE, 0.75), width=2.0)
        # 吸入粒子
        for k in range(10):
            aa = rng.random() * math.tau
            t = (p * 1.3 + rng.random()) % 1.0
            rr = 0.85 * (1.0 - t) + 0.12
            sx, sy = rr * math.cos(aa), rr * math.sin(aa) * 1.05
            sk = 0.025 + 0.03 * rng.random()
            _poly(d, _diamond(sx, sy, sk, sk * 1.5, aa), pal["bright"], None, 0, fill_a=env * (0.4 + 0.6 * t))
        rgb, a = _overlay(rgb, a, img)
        return finish(rgb, a)

    return frame


# ── 烟 / 气场 ───────────────────────────────────────────────────────────

def fx_smoke(pal, seed, mode="burst"):
    """战术烟球：由多边形（八边形）烟团叠出的硬边烟云，双色切面。"""
    rng = random.Random(seed | 61)
    if mode == "wall":
        puffs = [(-0.56 + 1.12 * k / 7.0 + rng.uniform(-0.04, 0.04), -0.18 + rng.uniform(-0.18, 0.20), rng.uniform(0.20, 0.28), rng.random() * 6) for k in range(8)]
        puffs += [(-0.40 + 0.8 * k / 3.0, -0.36 + rng.uniform(-0.04, 0.06), rng.uniform(0.18, 0.24), rng.random() * 6) for k in range(4)]
    else:
        puffs = [(rng.uniform(-0.32, 0.32), rng.uniform(-0.26, 0.26), rng.uniform(0.22, 0.33), rng.random() * 6) for _ in range(8)]
        puffs.append((0.02, 0.0, 0.38, 0.0))

    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.12, p) * (1.0 - smoothstep(0.56, 1.0, p))
        x, y, r, ang = base_grid()
        rgb = np.zeros((SIZE, SIZE, 3), dtype=np.float32)
        a = np.zeros((SIZE, SIZE), dtype=np.float32)
        img, d = pil_canvas()
        grow = ease_out(min(1.0, p / 0.42))
        # 背后速度线
        for k in range(8):
            aa = k / 8.0 * math.tau + 0.2
            draw_line(d, [(0.62 * math.cos(aa), 0.62 * math.sin(aa)), (1.15 * math.cos(aa), 1.15 * math.sin(aa))], _rgba(pal["bright"], 0.3 * env), width=2.0)
        items = []
        for (cx, cy, rad, ph) in puffs:
            rr = rad * (0.35 + 0.70 * grow) * (1.0 + 0.04 * math.sin(p * 11 + ph))
            dx = cx * (0.55 + 0.50 * grow) + 0.04 * math.sin(p * 5 + ph)
            dy = cy * (0.55 + 0.50 * grow) - (0.16 if mode == "wall" else 0.08) * p + 0.04 * math.sin(p * 4 + ph)
            items.append((dx, dy, rr, ph))
        # 底层描边八边形（合并成一团剪影）
        for (dx, dy, rr, ph) in items:
            pts = circle_pts(dx, dy, rr + 0.036, n=8, rot=math.pi / 8 + ph * 0.05)
            draw_poly(d, pts, fill=OUT)
        # 主体两层色切面
        for (dx, dy, rr, ph) in items:
            pts = circle_pts(dx, dy, rr, n=8, rot=math.pi / 8 + ph * 0.05)
            _poly(d, pts, None, pal["deep"], 3.2)
            draw_poly(d, pts, fill=_rgba(pal["main"], 1.0))
            # 左上亮切面
            hl = circle_pts(dx - rr * 0.16, dy + rr * 0.16, rr * 0.66, n=8, rot=math.pi / 8 + ph * 0.05)
            draw_poly(d, hl, fill=_rgba(pal["light"], 0.85))
            # 右下暗切面
            sh = circle_pts(dx + rr * 0.20, dy - rr * 0.22, rr * 0.50, n=8, rot=math.pi / 8 + ph * 0.05)
            draw_poly(d, sh, fill=_rgba(pal["shade"], 0.55))
            # 小高光块
            draw_poly(d, circle_pts(dx - rr * 0.30, dy + rr * 0.32, rr * 0.18, n=4, rot=0.3), fill=_rgba(WHITE, 0.85))
        # 飘散小烟块
        for k in range(3):
            t = clamp01((p - 0.14 - k * 0.05) / 0.6)
            if t <= 0:
                continue
            sx = (-0.3 + k * 0.3) * grow + 0.06 * math.sin(p * 5 + k)
            sy = 0.30 + 0.45 * ease_out(t) * (0.5 + 0.5 * (k % 2))
            sr = 0.075 * (1.0 - 0.35 * t)
            draw_poly(d, circle_pts(sx, sy, sr + 0.03, n=6, rot=0.2), fill=OUT)
            draw_poly(d, circle_pts(sx, sy, sr, n=6, rot=0.2), fill=_rgba(pal["light"], 0.95))
        rgb, a = _overlay(rgb, a, img)
        return finish(rgb, a)

    return frame


def fx_energy_orb(pal, seed):
    """能量弹：菱形切面球 + 倾斜轨道环 + 拖尾。"""
    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.06, p) * (1.0 - smoothstep(0.66, 1.0, p))
        x, y, r, ang = base_grid()
        rgb = np.zeros((SIZE, SIZE, 3), dtype=np.float32)
        a = np.zeros((SIZE, SIZE), dtype=np.float32)
        cx, cy = -0.20 + 0.42 * ease_out(p), 0.04
        rad = 0.33 + 0.05 * math.sin(p * 24)
        glow = np.exp(-(((x - cx) / (rad * 1.9)) ** 4 + ((y - cy) / (rad * 1.9)) ** 4)) * env * 0.34
        rgb, a = add_glow(rgb, a, pal["glow"], glow)
        img, d = pil_canvas()
        # 尾迹：双层硬边矩形
        for k, (hh, col) in enumerate(((rad * 0.72, OUT), (rad * 0.52, pal["deep"]), (rad * 0.28, pal["main"]))):
            pts = [(cx - 0.95, cy - hh * 0.3), (cx - rad * 0.2, cy - hh), (cx - rad * 0.2, cy + hh), (cx - 0.95, cy + hh * 0.3)]
            draw_poly(d, pts, fill=_rgba(col, 0.9 if k else 1.0))
        # 倾斜轨道环（后半 + 前半被球体挡）
        tor_pts = [(cx + rad * 1.35 * math.cos(t * math.tau / 40), cy + rad * 0.42 * math.sin(t * math.tau / 40)) for t in range(41)]
        rot = rot_pts(tor_pts, -0.35, cx, cy)
        draw_line(d, rot, OUT, width=9.0)
        draw_line(d, rot, _rgba(pal["main2"], 0.95), width=4.2)
        # 球体：多边形切面
        sph = circle_pts(cx, cy, rad, n=8, rot=math.pi / 8 + p * 0.4)
        _poly(d, sph, pal["main"], OUT, 5.0)
        _poly(d, circle_pts(cx - rad * 0.10, cy + rad * 0.10, rad * 0.70, n=8, rot=math.pi / 8 + p * 0.4), pal["main2"], None, 0)
        _poly(d, _diamond(cx - rad * 0.18, cy + rad * 0.18, rad * 0.36, rad * 0.36, 0.0), WHITE, None, 0)
        # 环前半（弧带）
        for s in range(2):
            a0 = 0.15 + s * 0.85
            pts = [(cx + rad * 1.35 * math.cos(a0 + t * 0.45), cy + rad * 0.42 * math.sin(a0 + t * 0.45)) for t in range(10)]
            pts = rot_pts(pts, -0.35, cx, cy)
            draw_line(d, pts, OUT, width=8.0)
            draw_line(d, pts, _rgba(pal["bright"], 0.95), width=3.4)
        # 外围菱形刻度
        for k in range(4):
            aa = k * math.pi / 2 + p * 2.0
            _poly(d, _diamond(cx + rad * 1.5 * math.cos(aa), cy + rad * 1.5 * math.sin(aa), 0.045, 0.045, aa), pal["bright"], OUT, 1.8)
        rgb, a = _overlay(rgb, a, img)
        return finish(rgb, a)

    return frame


def fx_blink(pal, seed):
    """闪现：三连菱形残影 + 水平切割速度线。"""
    rng = random.Random(seed | 67)

    def frame(i):
        p = i / (FRAMES - 1)
        env = smoothstep(0.0, 0.06, p) * (1.0 - smoothstep(0.55, 1.0, p))
        x, y, r, ang = base_grid()
        rgb = np.zeros((SIZE, SIZE, 3), dtype=np.float32)
        a = np.zeros((SIZE, SIZE), dtype=np.float32)
        glow = np.exp(-((r / 0.72) ** 4.0)) * env * 0.26
        rgb, a = add_glow(rgb, a, pal["glow"], glow)
        img, d = pil_canvas()
        fade = 1.0 - smoothstep(0.52, 1.0, p)
        t = ease_out(min(1.0, p / 0.55))
        # 横向速度线
        for k in range(16):
            yy = rng.uniform(-0.75, 0.75)
            x0 = -1.0 + rng.uniform(0.0, 0.5)
            ln = 0.25 + 0.45 * rng.random()
            draw_line(d, [(x0, yy), (min(1.0, x0 + ln), yy)], _rgba(pal["bright"], 0.55 * env * fade), width=1.8 + 1.6 * rng.random())
        # 三连残影（菱形角色剪影），从右到左依次变淡
        for k in range(3):
            ph = t - k * 0.16
            if ph < 0:
                continue
            cx = -0.55 + 0.95 * ph - k * 0.14
            sc = 1.0 - 0.10 * k
            al = clamp01(1.0 - 0.33 * k) * fade
            # 身体：纵向菱形
            body = _diamond(cx, 0.04, 0.21 * sc, 0.44 * sc, 0.0)
            _poly(d, body, pal["main"] if k == 0 else pal["deep"], OUT, 3.6, fill_a=al)
            if k == 0:
                _poly(d, _diamond(cx - 0.02, 0.14, 0.09 * sc, 0.26 * sc, 0.0), pal["bright"], None, 0, fill_a=al)
                _poly(d, _diamond(cx, 0.06, 0.055 * sc, 0.10 * sc, 0.0), WHITE, None, 0, fill_a=al)
            # 横向残影条
            draw_line(d, [(cx - 0.42 * sc, 0.04), (cx + 0.42 * sc, 0.04)], _rgba(pal["bright"], 0.55 * al), width=2.4)
        # 残影消失处的小闪星
        sx = -0.55 + 0.95 * t - 0.28
        if p > 0.25:
            k2 = smoothstep(0.25, 0.38, p) * (1.0 - smoothstep(0.5, 0.75, p))
            _poly(d, _diamond(sx, 0.04, 0.20 * k2, 0.28 * k2, 0.4), pal["bright"], OUT, 2.4, fill_a=k2)
        rgb, a = _overlay(rgb, a, img)
        return finish(rgb, a)

    return frame


# ── 调色板 ──────────────────────────────────────────────────────────────
PAL = {
    "cyan": dict(main=(64, 232, 226), main2=(70, 150, 255), bright=(214, 255, 250), glow=(60, 210, 220), deep=(10, 38, 54), light=(148, 250, 240), shade=(20, 112, 140)),
    "red": dict(main=(255, 78, 82), main2=(255, 178, 82), bright=(255, 232, 204), glow=(255, 86, 76), deep=(56, 12, 20), light=(255, 164, 144), shade=(150, 32, 44)),
    "violet": dict(main=(168, 108, 255), main2=(255, 104, 210), bright=(244, 224, 255), glow=(160, 100, 255), deep=(34, 14, 62), light=(220, 182, 255), shade=(86, 40, 146)),
    "amber": dict(main=(255, 196, 64), main2=(255, 118, 56), bright=(255, 246, 204), glow=(255, 186, 60), deep=(56, 32, 8), light=(255, 226, 144), shade=(160, 86, 20)),
    "green": dict(main=(72, 232, 164), main2=(146, 246, 210), bright=(232, 255, 244), glow=(60, 220, 150), deep=(8, 48, 34), light=(170, 250, 214), shade=(20, 110, 80)),
    "white": dict(main=(236, 242, 255), main2=(150, 190, 255), bright=(255, 255, 255), glow=(190, 214, 255), deep=(22, 30, 48), light=(255, 255, 255), shade=(110, 130, 170)),
    "smoke": dict(main=(128, 148, 166), main2=(86, 104, 122), bright=(230, 242, 250), glow=(150, 180, 200), deep=(20, 28, 38), light=(196, 214, 228), shade=(50, 64, 80)),
    "fire": dict(main=(255, 120, 52), main2=(255, 206, 96), bright=(255, 246, 204), glow=(255, 140, 60), deep=(54, 20, 10), light=(255, 190, 120), shade=(160, 60, 24)),
    "ice": dict(main=(116, 214, 255), main2=(196, 236, 255), bright=(240, 252, 255), glow=(100, 190, 255), deep=(14, 38, 62), light=(206, 242, 255), shade=(46, 104, 156)),
}


EFFECTS = []


def _add(key, zh, en, accent, fn, args=None, flat=False, loop=False, world=2.1, add=True):
    EFFECTS.append(dict(style="stylized", key=f"style:stylized/{key}", zh=zh, en=en, accent=accent,
                        fn=fn, args=args or {}, flat=flat, loop=loop, world=world, add=add))


# 贴地脉冲 ×5
_add("pulse-ring", "风格化·脉冲环", "Stylized Pulse Ring", [64, 232, 226], "pulse", {"pal": "cyan", "seed": 11, "mode": "single"}, flat=True, world=3.2)
_add("double-pulse", "风格化·双重脉冲", "Stylized Double Pulse", [64, 232, 226], "pulse", {"pal": "cyan", "seed": 13, "mode": "double"}, flat=True, world=3.2)
_add("triple-pulse", "风格化·三重脉冲", "Stylized Triple Pulse", [168, 108, 255], "pulse", {"pal": "violet", "seed": 17, "mode": "triple"}, flat=True, world=3.2)
_add("cross-pulse", "风格化·准星脉冲", "Stylized Crosshair Pulse", [255, 78, 82], "pulse", {"pal": "red", "seed": 19, "mode": "crosshair"}, flat=True, world=3.0)
_add("amp-pulse", "风格化·增幅脉冲", "Stylized Amp Pulse", [255, 196, 64], "pulse", {"pal": "amber", "seed": 23, "mode": "single"}, flat=True, world=3.0)

# 贴地功能场 ×5
_add("emp-burst", "风格化·电磁脉冲", "Stylized EMP Burst", [150, 190, 255], "emp", {"pal": "white", "seed": 29}, flat=True, world=3.2)
_add("sonic-ring", "风格化·声波环", "Stylized Sonic Ring", [64, 232, 226], "sonic", {"pal": "cyan", "seed": 31}, flat=True, world=3.2)
_add("heal-pulse", "风格化·治疗脉冲", "Stylized Heal Pulse", [72, 232, 164], "heal", {"pal": "green", "seed": 37}, flat=True, world=3.0, add=False)
_add("haste-field", "风格化·加速力场", "Stylized Haste Field", [255, 196, 64], "haste", {"pal": "amber", "seed": 41}, flat=True, world=3.0)
_add("target-mark", "风格化·目标标记", "Stylized Target Mark", [255, 78, 82], "target", {"pal": "red", "seed": 43, "mode": "mark"}, flat=True, world=2.8)

# 砍击 / 弹道 ×7
_add("arc-blade", "风格化·弧刃斩", "Stylized Arc Blade", [64, 232, 226], "arc_blade", {"pal": "cyan", "seed": 47, "mode": "single"})
_add("cross-blade", "风格化·十字弧刃", "Stylized Cross Arc Blade", [255, 78, 82], "arc_blade", {"pal": "red", "seed": 53, "mode": "cross"})
_add("twin-blade", "风格化·双生弧刃", "Stylized Twin Arc Blade", [168, 108, 255], "arc_blade", {"pal": "violet", "seed": 59, "mode": "twin"})
_add("tracer-shot", "风格化·曳光弹", "Stylized Tracer Shot", [255, 196, 64], "tracer", {"pal": "amber", "seed": 61, "mode": "shot"})
_add("dart-trail", "风格化·飞镖拖尾", "Stylized Dart Trail", [64, 232, 226], "tracer", {"pal": "cyan", "seed": 67, "mode": "dart"})
_add("spark-jet", "风格化·火花喷束", "Stylized Spark Jet", [255, 120, 52], "tracer", {"pal": "fire", "seed": 71, "mode": "jet"})
_add("energy-orb", "风格化·能量弹", "Stylized Energy Orb", [168, 108, 255], "energy_orb", {"pal": "violet", "seed": 73})

# 光束 / 推进 / 爆闪 ×4
_add("sniper-beam", "风格化·狙击光束", "Stylized Sniper Beam", [236, 242, 255], "beam", {"pal": "white", "seed": 79, "mode": "snipe"})
_add("prism-beam", "风格化·棱镜光束", "Stylized Prism Beam", [168, 108, 255], "beam", {"pal": "violet", "seed": 83, "mode": "prism"})
_add("thrust-flame", "风格化·推进尾焰", "Stylized Thrust Flame", [255, 120, 52], "thrust", {"pal": "fire", "seed": 89})
_add("flare-pop", "风格化·爆闪弹", "Stylized Flare Pop", [255, 246, 204], "flare", {"pal": "amber", "seed": 97})

# 碎裂 / 棱镜 / 星芒 ×4
_add("diamond-shatter", "风格化·菱形碎裂", "Stylized Diamond Shatter", [116, 214, 255], "shatter", {"pal": "ice", "seed": 101, "shape": "diamond"})
_add("hex-shatter", "风格化·六边碎裂", "Stylized Hex Shatter", [64, 232, 226], "shatter", {"pal": "cyan", "seed": 103, "shape": "hex"})
_add("triangle-shatter", "风格化·三角碎裂", "Stylized Triangle Shatter", [255, 78, 82], "shatter", {"pal": "red", "seed": 107, "shape": "tri"})
_add("armor-star", "风格化·护甲星芒", "Stylized Armor Star", [255, 196, 64], "armor_star", {"pal": "amber", "seed": 109})
_add("prism-shards", "风格化·棱镜碎片", "Stylized Prism Shards", [126, 180, 255], "prism_shards", {"pal": "white", "seed": 113})

# 护盾 / 屏障 / 裂隙 / 标记 ×5
_add("hex-shield", "风格化·六边护盾", "Stylized Hex Shield", [64, 232, 226], "hex_shield", {"pal": "cyan", "seed": 127})
_add("barrier-wall", "风格化·屏障墙", "Stylized Barrier Wall", [150, 190, 255], "barrier", {"pal": "white", "seed": 131})
_add("rift-gate", "风格化·裂隙之门", "Stylized Rift Gate", [168, 108, 255], "rift_gate", {"pal": "violet", "seed": 137})
_add("lock-on", "风格化·锁定标记", "Stylized Lock On", [255, 78, 82], "target", {"pal": "red", "seed": 139, "mode": "lock"})
_add("blink-dash", "风格化·闪现残影", "Stylized Blink Dash", [64, 232, 226], "blink", {"pal": "cyan", "seed": 149})

# 烟 ×2
_add("tactical-smoke", "风格化·战术烟球", "Stylized Tactical Smoke", [150, 182, 204], "smoke", {"pal": "smoke", "seed": 151, "mode": "burst"}, world=2.4, add=False)
_add("smoke-wall", "风格化·烟幕墙", "Stylized Smoke Wall", [150, 182, 204], "smoke", {"pal": "smoke", "seed": 157, "mode": "wall"}, world=2.8, add=False)


def make_frames(spec):
    name = spec["fn"]
    args = spec["args"]
    if name == "pulse":
        fn = fx_pulse(PAL[args["pal"]], args["seed"], args.get("mode", "single"))
    elif name == "emp":
        fn = fx_emp(PAL[args["pal"]], args["seed"])
    elif name == "sonic":
        fn = fx_sonic(PAL[args["pal"]], args["seed"])
    elif name == "heal":
        fn = fx_heal(PAL[args["pal"]], args["seed"])
    elif name == "haste":
        fn = fx_haste(PAL[args["pal"]], args["seed"])
    elif name == "target":
        fn = fx_target(PAL[args["pal"]], args["seed"], args.get("mode", "mark"))
    elif name == "shatter":
        fn = fx_shatter(PAL[args["pal"]], args["seed"], args.get("shape", "diamond"))
    elif name == "armor_star":
        fn = fx_armor_star(PAL[args["pal"]], args["seed"])
    elif name == "prism_shards":
        fn = fx_prism_shards(PAL[args["pal"]], args["seed"])
    elif name == "arc_blade":
        fn = fx_arc_blade(PAL[args["pal"]], args["seed"], args.get("mode", "single"))
    elif name == "tracer":
        fn = fx_tracer(PAL[args["pal"]], args["seed"], args.get("mode", "shot"))
    elif name == "beam":
        fn = fx_beam(PAL[args["pal"]], args["seed"], args.get("mode", "snipe"))
    elif name == "thrust":
        fn = fx_thrust(PAL[args["pal"]], args["seed"])
    elif name == "flare":
        fn = fx_flare(PAL[args["pal"]], args["seed"])
    elif name == "hex_shield":
        fn = fx_hex_shield(PAL[args["pal"]], args["seed"])
    elif name == "barrier":
        fn = fx_barrier(PAL[args["pal"]], args["seed"])
    elif name == "rift_gate":
        fn = fx_rift_gate(PAL[args["pal"]], args["seed"])
    elif name == "energy_orb":
        fn = fx_energy_orb(PAL[args["pal"]], args["seed"])
    elif name == "blink":
        fn = fx_blink(PAL[args["pal"]], args["seed"])
    elif name == "smoke":
        fn = fx_smoke(PAL[args["pal"]], args["seed"], args.get("mode", "burst"))
    else:
        raise ValueError(f"unknown stylized fn: {name}")
    return [fn(i) for i in range(FRAMES)]
