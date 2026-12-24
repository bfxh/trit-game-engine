#!/usr/bin/env python3
"""生成 TRIT 示例 HDRI：assets/hdri/golden_hour.hdr（1024x512 等距柱状 Radiance RGBE，新式 RLE）。

纯程序化：金色黄昏天空（天顶钴蓝 → 地平暖橙）、太阳光斑、薄云带、深色地面与地平线反射光。
输出可直接拖进编辑器窗口，或填路径 `hdri/golden_hour.hdr`。
"""
import math
import os

W, H = 1024, 512
SUN_AZ = math.radians(48.0)
SUN_EL = math.radians(7.5)
SUN = (
    math.cos(SUN_EL) * math.sin(SUN_AZ),
    math.sin(SUN_EL),
    math.cos(SUN_EL) * math.cos(SUN_AZ),
)
TAU = math.pi * 2.0


def clamp(x, lo, hi):
    return lo if x < lo else hi if x > hi else x


def mix(a, b, k):
    return (a[0] + (b[0] - a[0]) * k, a[1] + (b[1] - a[1]) * k, a[2] + (b[2] - a[2]) * k)


def smoothstep(e0, e1, x):
    t = clamp((x - e0) / (e1 - e0), 0.0, 1.0)
    return t * t * (3.0 - 2.0 * t)


def hash2(ix, iy):
    n = (ix * 374761393 + iy * 668265263) & 0xFFFFFFFF
    n = ((n ^ (n >> 13)) * 1274126177) & 0xFFFFFFFF
    return ((n ^ (n >> 16)) & 0xFFFFFF) / 16777215.0


def vnoise(x, y):
    ix = math.floor(x)
    iy = math.floor(y)
    fx = x - ix
    fy = y - iy
    ux = fx * fx * (3.0 - 2.0 * fx)
    uy = fy * fy * (3.0 - 2.0 * fy)
    a = hash2(ix, iy)
    b = hash2(ix + 1, iy)
    c = hash2(ix, iy + 1)
    d = hash2(ix + 1, iy + 1)
    return a + (b - a) * ux + (c - a) * uy + (a - b - c + d) * ux * uy


def fbm(x, y, octaves=4):
    s = 0.0
    amp = 0.5
    norm = 0.0
    for o in range(octaves):
        s += vnoise(x, y) * amp
        norm += amp
        x = x * 2.03 + 11.7
        y = y * 2.01 + 5.3
        amp *= 0.5
    return s / norm


# 低分辨率云图（等距柱状），主循环双线性取样，省时间。
CW, CH = 256, 64
cloud_field = []
for j in range(CH):
    v = (j + 0.5) / CH
    for i in range(CW):
        u = (i + 0.5) / CW
        wx = fbm(u * 9.0 + 3.0, v * 13.0 + 1.0, 3)
        wy = fbm(u * 9.0 + 17.0, v * 13.0 + 9.0, 3)
        c = fbm(u * 7.0 + (wx - 0.5) * 2.2, v * 30.0 + (wy - 0.5) * 1.5, 4)
        cloud_field.append(c)


def sample_cloud(u, v):
    fx = (u % 1.0) * CW - 0.5
    fy = clamp(v, 0.0, 1.0) * CH - 0.5
    x0 = math.floor(fx)
    y0 = math.floor(fy)
    tx = fx - x0
    ty = fy - y0
    x0m = x0 % CW
    x1m = (x0 + 1) % CW
    y0c = int(clamp(y0, 0, CH - 1))
    y1c = int(clamp(y0 + 1, 0, CH - 1))
    a = cloud_field[y0c * CW + x0m]
    b = cloud_field[y0c * CW + x1m]
    c = cloud_field[y1c * CW + x0m]
    d = cloud_field[y1c * CW + x1m]
    top = a + (b - a) * tx
    bot = c + (d - c) * tx
    return top + (bot - top) * ty


def sky_color(u, v):
    theta = (u - 0.5) * TAU
    elev = (0.5 - v) * math.pi
    ce = math.cos(elev)
    dx = ce * math.sin(theta)
    dy = math.sin(elev)
    dz = ce * math.cos(theta)
    sun_k = 0.5 + 0.5 * math.cos(theta - SUN_AZ)  # 1 = 太阳方位

    warm_h = (1.25, 0.52, 0.16)
    cool_h = (0.27, 0.20, 0.34)
    horizon = mix(cool_h, warm_h, sun_k ** 1.6)
    zenith = (0.045, 0.085, 0.22)

    if elev >= 0.0:
        zt = smoothstep(0.0, 0.90, elev ** 0.72)
        col = mix(horizon, zenith, zt)
        # 近地平线的暖色辉光（太阳侧更强）
        glow = math.exp(-elev / 0.14) * (0.20 + 0.80 * sun_k ** 2.2)
        col = (
            col[0] + 0.80 * glow * 0.95,
            col[1] + 0.33 * glow * 0.95,
            col[2] + 0.10 * glow * 0.95,
        )
        # 薄云带：低仰角 1.5°–24°，被太阳侧染金
        band = smoothstep(0.015, 0.06, elev) * smoothstep(0.46, 0.16, elev)
        if band > 0.001:
            c = sample_cloud(u, v)
            dens = smoothstep(0.50, 0.72, c) * band
            if dens > 0.001:
                lit = mix((0.42, 0.36, 0.52), (1.30, 0.68, 0.34), sun_k ** 1.3)
                col = mix(col, lit, dens * 0.72)
        # 太阳光斑：核心 + 柔晕
        ang = math.acos(clamp(dx * SUN[0] + dy * SUN[1] + dz * SUN[2], -1.0, 1.0))
        if ang < 0.35:
            core = (
                16.0 * math.exp(-((ang / 0.016) ** 2))
                + 2.4 * math.exp(-((ang / 0.050) ** 2))
                + 0.55 * math.exp(-((ang / 0.140) ** 2))
            )
            col = (
                col[0] + 1.00 * core,
                col[1] + 0.68 * core,
                col[2] + 0.32 * core,
            )
    else:
        down = -elev
        g = mix((0.085, 0.066, 0.054), (0.024, 0.027, 0.034), smoothstep(0.0, 0.85, down))
        haze = math.exp(-down / 0.075)
        col = (
            g[0] + horizon[0] * 0.26 * haze,
            g[1] + horizon[1] * 0.26 * haze,
            g[2] + horizon[2] * 0.26 * haze,
        )
        # 太阳在地面的暖色反光
        g2 = math.exp(-down / 0.16) * (0.10 + 0.90 * sun_k ** 2.0)
        col = (
            col[0] + 0.42 * g2,
            col[1] + 0.20 * g2,
            col[2] + 0.08 * g2,
        )
    return (clamp(col[0], 0.0, 40.0), clamp(col[1], 0.0, 40.0), clamp(col[2], 0.0, 40.0))


def to_rgbe(r, g, b):
    m = max(r, g, b)
    if m < 1e-32:
        return (0, 0, 0, 0)
    v, e = math.frexp(m)  # m = v * 2^e, v in [0.5, 1)
    scale = v * 256.0 / m
    r8 = min(255, int(r * scale))
    g8 = min(255, int(g * scale))
    b8 = min(255, int(b * scale))
    return (r8, g8, b8, e + 128)


def rle_channel(vals):
    out = bytearray()
    n = len(vals)
    i = 0
    while i < n:
        run = 1
        while i + run < n and run < 127 and vals[i + run] == vals[i]:
            run += 1
        if run >= 3:
            out.append(128 + run)
            out.append(vals[i])
            i += run
        else:
            start = i
            i += 1
            while i < n and i - start < 128:
                # 后面出现 >=3 连续相同就切开
                if i + 2 < n and vals[i] == vals[i + 1] == vals[i + 2]:
                    break
                i += 1
            span = vals[start:i]
            out.append(len(span))
            out.extend(span)
    return out


def main():
    rows = []
    for y in range(H):
        v = (y + 0.5) / H
        rgba = []
        rows.append(rgba)
        for x in range(W):
            u = (x + 0.5) / W
            r, g, b = sky_color(u, v)
            rgba.append(to_rgbe(r, g, b))

    header = (
        "#?RADIANCE\n"
        "# TRIT golden hour procedural sky (1024x512 equirectangular)\n"
        "FORMAT=32-bit_rle_rgbe\n"
        "EXPOSURE=1.0\n"
        "\n"
        f"-Y {H} +X {W}\n"
    )
    out = bytearray(header.encode("ascii"))
    for rgba in rows:
        out.extend((2, 2, (W >> 8) & 0xFF, W & 0xFF))
        for ch in range(4):
            out.extend(rle_channel([p[ch] for p in rgba]))

    root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    dst_dir = os.path.join(root, "assets", "hdri")
    os.makedirs(dst_dir, exist_ok=True)
    dst = os.path.join(dst_dir, "golden_hour.hdr")
    with open(dst, "wb") as f:
        f.write(out)
    print(f"wrote {dst} ({len(out) / 1024:.0f} KB, {W}x{H})")


if __name__ == "__main__":
    main()