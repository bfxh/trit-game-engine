"""三风格特效（写实 / 二次元 / 风格化）程序化生成的公共工具。

所有画面都画成 128×128、16 帧的 RGBA 精灵表；画布坐标 x 向右、y 向上，取值 [-1, 1]。
"""
from __future__ import annotations

import math
from functools import lru_cache

import numpy as np
from PIL import Image, ImageDraw, ImageFilter

SIZE = 128
FRAMES = 16
COLS = 4
ROWS = 4
SS = 2  # 矢量层 2 倍超采样


# ── 基础数学 ────────────────────────────────────────────────────────────

def clamp01(x):
    return np.clip(x, 0.0, 1.0)


def smoothstep(e0, e1, x):
    t = np.clip((x - e0) / (e1 - e0 + 1e-12), 0.0, 1.0)
    return t * t * (3.0 - 2.0 * t)


def ease_out(x):
    x = np.clip(x, 0.0, 1.0)
    return 1.0 - (1.0 - x) ** 3


def ease_in(x):
    x = np.clip(x, 0.0, 1.0)
    return x * x


def ease_in_out(x):
    x = np.clip(x, 0.0, 1.0)
    return x * x * (3.0 - 2.0 * x)


def lerp(a, b, t):
    return a + (b - a) * t


@lru_cache(maxsize=1)
def base_grid():
    """返回 (x, y, r, ang) 四个 128×128 数组，y 轴向上，r 为到原点距离。"""
    c = (np.arange(SIZE, dtype=np.float32) + 0.5) / SIZE * 2.0 - 1.0
    x, y = np.meshgrid(c, -c)
    r = np.sqrt(x * x + y * y)
    ang = np.arctan2(y, x)
    return x.astype(np.float32), y.astype(np.float32), r.astype(np.float32), ang.astype(np.float32)


def hex_rgb(h):
    h = h.lstrip("#")
    return np.array([int(h[0:2], 16), int(h[2:4], 16), int(h[4:6], 16)], dtype=np.float32) / 255.0


def rgb255(rgb, a=1.0):
    return (
        int(round(max(0.0, min(1.0, float(rgb[0]))) * 255)),
        int(round(max(0.0, min(1.0, float(rgb[1]))) * 255)),
        int(round(max(0.0, min(1.0, float(rgb[2]))) * 255)),
        int(round(max(0.0, min(1.0, float(a))) * 255)),
    )


def ramp(v, stops):
    """按 stops=[(pos, rgb_float3), ...] 对数组 v 做分段线性着色。"""
    v = np.clip(v, stops[0][0], stops[-1][0])
    out = np.zeros(v.shape + (3,), dtype=np.float32)
    for (p0, c0), (p1, c1) in zip(stops[:-1], stops[1:]):
        m = (v >= p0) & (v <= p1)
        if not np.any(m):
            continue
        t = ((v[m] - p0) / max(1e-6, p1 - p0))[:, None]
        out[m] = c0[None, :] * (1.0 - t) + c1[None, :] * t
    out[v < stops[0][0]] = stops[0][1]
    out[v > stops[-1][0]] = stops[-1][1]
    return out


# ── 值噪声 / fbm ────────────────────────────────────────────────────────

def _hash2(ix, iy, seed):
    a = ix.astype(np.int64)
    b = iy.astype(np.int64)
    n = (a * 374761393 + b * 668265263 + int(seed) * 1442695041) & 0x7FFFFFFF
    n = ((n ^ (n >> 13)) * 1274126177) & 0x7FFFFFFF
    n = n ^ (n >> 16)
    return (n & 0xFFFF).astype(np.float32) / 65535.0


def vnoise(x, y, seed=0):
    ix = np.floor(x).astype(np.int64)
    iy = np.floor(y).astype(np.int64)
    fx = (x - ix).astype(np.float32)
    fy = (y - iy).astype(np.float32)
    u = fx * fx * (3.0 - 2.0 * fx)
    v = fy * fy * (3.0 - 2.0 * fy)
    a = _hash2(ix, iy, seed)
    b = _hash2(ix + 1, iy, seed)
    c = _hash2(ix, iy + 1, seed)
    d = _hash2(ix + 1, iy + 1, seed)
    top = a + (b - a) * u
    bot = c + (d - c) * u
    return top + (bot - top) * v


def fbm(x, y, seed=0, octaves=4, lac=2.02, gain=0.5):
    amp = 1.0
    norm = 0.0
    total = 0.0
    fx, fy = x, y
    for o in range(octaves):
        total = total + vnoise(fx, fy, seed + o * 131) * amp
        norm += amp
        amp *= gain
        fx = fx * lac + 13.7
        fy = fy * lac + 7.3
    return total / norm


# ── 图层合成（float RGB + Alpha） ───────────────────────────────────────

def new_layer():
    return np.zeros((SIZE, SIZE, 3), dtype=np.float32), np.zeros((SIZE, SIZE), dtype=np.float32)


def over(dst_rgb, dst_a, src_rgb, src_a):
    """标准 source-over：src 盖在 dst 上。src_rgb 可为 (3,) 或 (S,S,3)。"""
    sa = clamp01(np.asarray(src_a, dtype=np.float32))
    da = clamp01(np.asarray(dst_a, dtype=np.float32))
    out_a = sa + da * (1.0 - sa)
    sr = np.asarray(src_rgb, dtype=np.float32)
    if sr.ndim == 1:
        sr = sr[None, None, :]
    num = sr * sa[..., None] + dst_rgb * (da * (1.0 - sa))[..., None]
    out_rgb = np.where(out_a[..., None] > 1e-6, num / np.maximum(out_a[..., None], 1e-6), 0.0)
    return out_rgb.astype(np.float32), clamp01(out_a).astype(np.float32)


def add_glow(rgb, a, color, alpha):
    """发光叠加：把颜色以 screen 方式加到 rgb，同时提高不透明度覆盖范围。"""
    ga = clamp01(np.asarray(alpha, dtype=np.float32))
    c = np.asarray(color, dtype=np.float32)
    if c.ndim == 1:
        c = c[None, None, :]
    screen = 1.0 - (1.0 - clamp01(rgb)) * (1.0 - clamp01(c * ga[..., None]))
    out_a = 1.0 - (1.0 - a) * (1.0 - ga)
    return screen.astype(np.float32), clamp01(out_a).astype(np.float32)


def finish(rgb, a):
    """float RGBA 图层 → uint8 RGBA 数组。"""
    out = np.zeros((SIZE, SIZE, 4), dtype=np.uint8)
    aa = clamp01(a)
    out[..., :3] = np.round(clamp01(rgb) * 255.0).astype(np.uint8)
    out[..., 3] = np.round(aa * 255.0).astype(np.uint8)
    out[out[..., 3] == 0] = 0
    return out


# ── PIL 矢量绘制（2 倍超采样） ──────────────────────────────────────────

def pil_canvas():
    img = Image.new("RGBA", (SIZE * SS, SIZE * SS), (0, 0, 0, 0))
    return img, ImageDraw.Draw(img)


def px(x, y, ss=SS):
    return ((x + 1.0) * 0.5 * SIZE * ss, (1.0 - y) * 0.5 * SIZE * ss)


def px_pts(pts, ss=SS):
    return [px(x, y, ss) for x, y in pts]


def pil_w(width_px, ss=SS):
    return max(1, int(round(width_px * ss)))


def draw_poly(d, pts, fill=None, outline=None, width=0.0, ss=SS):
    pp = px_pts(pts, ss)
    if fill is not None:
        d.polygon(pp, fill=fill)
    if outline is not None and width > 0:
        d.line(pp + [pp[0]], fill=outline, width=pil_w(width, ss), joint="curve")


def draw_line(d, pts, fill, width=1.0, ss=SS):
    pp = px_pts(pts, ss)
    d.line(pp, fill=fill, width=pil_w(width, ss), joint="curve")
    # 补圆头，避免折线转角 / 端点出现缺口
    r = max(1, pil_w(width, ss) // 2)
    for p in (pp[0], pp[-1]):
        d.ellipse((p[0] - r, p[1] - r, p[0] + r, p[1] + r), fill=fill)


def draw_ellipse(d, cx, cy, rx, ry, fill=None, outline=None, width=0.0, ss=SS):
    c = px(cx, cy, ss)
    rx_px = rx * 0.5 * SIZE * ss
    ry_px = ry * 0.5 * SIZE * ss
    if rx_px <= 0.6 or ry_px <= 0.6:
        return
    box = (c[0] - rx_px, c[1] - ry_px, c[0] + rx_px, c[1] + ry_px)
    if fill is not None:
        d.ellipse(box, fill=fill)
    if outline is not None and width > 0:
        d.ellipse(box, outline=outline, width=pil_w(width, ss))


def draw_arc(d, cx, cy, rx, ry, a0, a1, fill, width=1.0, n=40, ss=SS):
    pts = [
        (cx + rx * math.cos(a0 + (a1 - a0) * i / (n - 1)), cy + ry * math.sin(a0 + (a1 - a0) * i / (n - 1)))
        for i in range(n)
    ]
    draw_line(d, pts, fill, width, ss)


def pil_to_layer(img):
    """2x 超采样 RGBA 图 → (rgb float, alpha float)。"""
    small = img.resize((SIZE, SIZE), Image.Resampling.LANCZOS)
    arr = np.asarray(small, dtype=np.float32) / 255.0
    return arr[..., :3].copy(), arr[..., 3].copy()


def mask_to_layer(draw_fn, color, ss=SS):
    """黑白 mask → 柔光层；draw_fn(draw) 用最终像素坐标下的白色绘制。"""
    m = Image.new("L", (SIZE * ss, SIZE * ss), 0)
    d = ImageDraw.Draw(m)
    draw_fn(d)
    m = m.resize((SIZE, SIZE), Image.Resampling.LANCZOS)
    return np.asarray(m, dtype=np.float32) / 255.0


def blur_mask(mask, radius):
    m = Image.fromarray(np.round(clamp01(mask) * 255).astype(np.uint8), mode="L")
    m = m.filter(ImageFilter.GaussianBlur(radius))
    return np.asarray(m, dtype=np.float32) / 255.0


# ── 几何工具 ────────────────────────────────────────────────────────────

def rot_pts(pts, ang, cx=0.0, cy=0.0):
    c, s = math.cos(ang), math.sin(ang)
    return [(cx + (x - cx) * c - (y - cy) * s, cy + (x - cx) * s + (y - cy) * c) for x, y in pts]


def circle_pts(cx, cy, rx, ry=None, n=56, rot=0.0):
    if ry is None:
        ry = rx
    pts = [(cx + rx * math.cos(2 * math.pi * k / n), cy + ry * math.sin(2 * math.pi * k / n)) for k in range(n)]
    return rot_pts(pts, rot, cx, cy) if rot else pts


def star_pts(cx, cy, r_out, r_in, points=4, rot=0.0):
    pts = []
    for k in range(points * 2):
        a = rot + math.pi * k / points + math.pi / 2
        r = r_out if k % 2 == 0 else r_in
        pts.append((cx + r * math.cos(a), cy + r * math.sin(a)))
    return pts


def nstar_pts(cx, cy, r_out, r_in, points, rot=0.0):
    pts = []
    for k in range(points * 2):
        a = rot + math.pi * k / points
        r = r_out if k % 2 == 0 else r_in
        pts.append((cx + r * math.cos(a), cy + r * math.sin(a)))
    return pts


def arc_band_pts(r_out, r_in, a0, a1, n=44, taper=0.0):
    """弧形带（月牙斩）：taper>0 时两端厚度渐收。"""
    outer, inner = [], []
    for i in range(n):
        u = i / (n - 1)
        a = a0 + (a1 - a0) * u
        thick = (r_out - r_in) * (math.sin(math.pi * u) ** taper if taper > 0 else 1.0)
        outer.append((r_out * math.cos(a), r_out * math.sin(a)))
        inner.append(((r_out - thick) * math.cos(a), (r_out - thick) * math.sin(a)))
    return outer + inner[::-1]


def ring_mask(r, radius, width, soft=0.02):
    return np.exp(-((r - radius) / max(1e-4, width + soft)) ** 2)


# ── 精灵表打包 ──────────────────────────────────────────────────────────

def pack_sheet(frames):
    """frames: 16 张 128×128 uint8 RGBA → 4×4 图集 PIL Image。"""
    assert len(frames) == FRAMES
    atlas = Image.new("RGBA", (SIZE * COLS, SIZE * ROWS), (0, 0, 0, 0))
    for i, fr in enumerate(frames):
        im = Image.fromarray(fr, mode="RGBA")
        atlas.paste(im, ((i % COLS) * SIZE, (i // COLS) * SIZE))
    return atlas


def frame_at(rgb, a):
    return finish(rgb, a)