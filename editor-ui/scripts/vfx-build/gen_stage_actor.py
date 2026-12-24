#!/usr/bin/env python3
"""第 51 轮：把 CC0 人物模型烘焙成特效预览舞台的 3D 人物网格（方块头）。

来源模型：Quaternius《Ultimate Modular Men Pack》里的 Casual Character
  - 模型页：https://poly.pizza/m/kZ3DmIoGip （标注 Public Domain (CC0)）
  - 作者：Quaternius（https://poly.pizza/u/Quaternius）
  - 许可：CC0 1.0 Universal（公有领域贡献，可商用、可修改、无需署名）
  - 工程内留档：editor-app/assets/models/actor_casual_cc0.glb
                editor-app/assets/models/ACTOR_MODEL_LICENSE.md
  - SHA-256：FEA7E71271203E7073F1A073FA1208DE7402DF276F87F80E149BF7589B5D46B4

脚本做的事（纯标准库，可重复运行）：
  1. 读 GLB，取所有蒙皮网格，按节点静止姿势 + inverseBindMatrices 烘焙成站立姿态；
  2. 丢掉原模型的 Head 网格，全部高度归一到 1.85 m，并转 180° 让它面向 -Z（对准舞台相机）；
  3. 身体按 3 cm 网格做顶点聚类简化（保留低模轮廓、把每帧绘制三角形压到约 2000 个）；
  4. 按顶点法线把三角形绕向统一朝外（运行时才能做背面剔除）；
  5. 根据原头部包围盒算出方块头的中心与边长（顶面与 1.85 m 齐平，底部压住脖子）；
  6. 写成 editor-app/assets/stage_actor.bin：
       magic  b"STA1"
       u32    vertex_count
       u32    tri_count
       f32x4  cube_cx, cube_cy, cube_cz, cube_size
       f32x3 * vertex_count   顶点坐标（米，Y 向上）
       u16x3 * tri_count      三角形顶点下标
       u8x3  * tri_count      每个三角形的基色（sRGB）

用法（在 50-app/editor-ui 下）：
  python scripts/vfx-build/gen_stage_actor.py
  python scripts/vfx-build/gen_stage_actor.py --glb path/to/casual.glb --out path/to/stage_actor.bin
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import struct
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
DEFAULT_GLB = ROOT / "editor-app" / "assets" / "models" / "actor_casual_cc0.glb"
DEFAULT_OUT = ROOT / "editor-app" / "assets" / "stage_actor.bin"

TARGET_HEIGHT = 1.85      # 舞台人偶目标身高（米）
GRID = 0.03               # 顶点聚类格子边长（米）
COLOR_GAIN = 1.22         # 材质基色提亮（原 GLB 的 baseColorFactor 偏暗）
CUBE_MARGIN = 1.04        # 方块头边长相对原头部包围盒（宽/深取大者）的系数
MAGIC = b"STA1"

COMPONENT_TYPES = {
    5120: ("b", 1),
    5121: ("B", 1),
    5122: ("h", 2),
    5123: ("H", 2),
    5125: ("I", 4),
    5126: ("f", 4),
}
TYPE_SIZES = {"SCALAR": 1, "VEC2": 2, "VEC3": 3, "VEC4": 4, "MAT4": 16}


# ── 小型矩阵 / 向量工具（4x4 行主序嵌套 list）────────────────────────

def mat_identity():
    return [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]]


def mat_mul(a, b):
    out = [[0.0] * 4 for _ in range(4)]
    for i in range(4):
        for k in range(4):
            aik = a[i][k]
            if aik == 0.0:
                continue
            for j in range(4):
                out[i][j] += aik * b[k][j]
    return out


def mat_vec(m, v):
    return [m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2] + m[i][3] * v[3] for i in range(4)]


def mat3_vec(m, v):
    return [m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2] for i in range(3)]


def mat_translation(x, y, z):
    m = mat_identity()
    m[0][3], m[1][3], m[2][3] = x, y, z
    return m


def mat_scale(x, y, z):
    m = mat_identity()
    m[0][0], m[1][1], m[2][2] = x, y, z
    return m


def mat_quat(q):
    x, y, z, w = q
    n = math.sqrt(x * x + y * y + z * z + w * w) or 1.0
    x, y, z, w = x / n, y / n, z / n, w / n
    m = mat_identity()
    m[0][0] = 1.0 - 2.0 * (y * y + z * z)
    m[0][1] = 2.0 * (x * y - z * w)
    m[0][2] = 2.0 * (x * z + y * w)
    m[1][0] = 2.0 * (x * y + z * w)
    m[1][1] = 1.0 - 2.0 * (x * x + z * z)
    m[1][2] = 2.0 * (y * z - x * w)
    m[2][0] = 2.0 * (x * z - y * w)
    m[2][1] = 2.0 * (y * z + x * w)
    m[2][2] = 1.0 - 2.0 * (x * x + y * y)
    return m


def node_local(node):
    if "matrix" in node:
        raw = node["matrix"]  # glTF 列主序
        return [[raw[c * 4 + r] for c in range(4)] for r in range(4)]
    out = mat_translation(*node.get("translation", [0.0, 0.0, 0.0]))
    out = mat_mul(out, mat_quat(node.get("rotation", [0.0, 0.0, 0.0, 1.0])))
    out = mat_mul(out, mat_scale(*node.get("scale", [1.0, 1.0, 1.0])))
    return out


def sub(a, b):
    return [a[0] - b[0], a[1] - b[1], a[2] - b[2]]


def cross(a, b):
    return [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]


def dot(a, b):
    return a[0] * b[0] + a[1] * b[1] + a[2] * b[2]


def norm(v):
    ln = math.sqrt(dot(v, v))
    return [v[0] / ln, v[1] / ln, v[2] / ln] if ln > 1e-12 else [0.0, 0.0, 0.0]


# ── GLB / glTF 读取 ───────────────────────────────────────────────────

def load_glb(path: Path):
    raw = path.read_bytes()
    magic, version, _length = struct.unpack_from("<4sII", raw, 0)
    if magic != b"glTF" or version != 2:
        raise SystemExit(f"不是 glTF 2.0 GLB：{path}")
    jlen, jtype = struct.unpack_from("<II", raw, 12)
    if jtype != 0x4E4F534A:
        raise SystemExit("GLB 首块不是 JSON")
    doc = json.loads(raw[20:20 + jlen])
    off = 20 + jlen
    blen, btype = struct.unpack_from("<II", raw, off)
    if btype != 0x004E4942:
        raise SystemExit("GLB 次块不是 BIN")
    binary = raw[off + 8:off + 8 + blen]
    return doc, binary


def read_accessor(doc, binary, index):
    a = doc["accessors"][index]
    bv = doc["bufferViews"][a["bufferView"]]
    fmt, size = COMPONENT_TYPES[a["componentType"]]
    n = TYPE_SIZES[a["type"]]
    count = a["count"]
    start = bv.get("byteOffset", 0) + a.get("byteOffset", 0)
    stride = bv.get("byteStride", 0) or size * n
    normalized = bool(a.get("normalized"))
    out = []
    for i in range(count):
        vals = struct.unpack_from("<" + fmt * n, binary, start + i * stride)
        if normalized and fmt != "f":
            denom = {"b": 127.0, "B": 255.0, "h": 32767.0, "H": 65535.0, "I": 4294967295.0}[fmt]
            vals = tuple(v / denom for v in vals)
        out.append(vals[0] if n == 1 else list(vals))
    return out


def read_mat4_accessor(doc, binary, index):
    # glTF 16 个 float 为列主序
    flat = read_accessor(doc, binary, index)
    return [[flat[c * 4 + r] for c in range(4)] for r in range(4)]


def world_matrices(doc):
    nodes = doc["nodes"]
    parent = {}
    for i, n in enumerate(nodes):
        for c in n.get("children", []):
            parent[c] = i
    cache = {}

    def calc(i):
        if i in cache:
            return cache[i]
        m = node_local(nodes[i])
        if i in parent:
            m = mat_mul(calc(parent[i]), m)
        cache[i] = m
        return m

    for i in range(len(nodes)):
        calc(i)
    return cache


def linear_to_srgb(c: float) -> float:
    c = max(0.0, min(1.0, c))
    s = 12.92 * c if c <= 0.0031308 else 1.055 * (c ** (1.0 / 2.4)) - 0.055
    return max(0.0, min(1.0, s * COLOR_GAIN))


def material_color_srgb(doc, material_index):
    mat = doc["materials"][material_index] if material_index is not None else {}
    factor = mat.get("pbrMetallicRoughness", {}).get("baseColorFactor", [0.7, 0.7, 0.7, 1.0])
    r, g, b = (int(round(linear_to_srgb(c) * 255.0)) for c in factor[:3])
    return (r, g, b)


def skinned_primitives(doc, binary, matrices):
    """返回 [(mesh_name, [(p0,p1,p2,n0,n1,n2,color), ...]), ...]，全部在静止站姿世界坐标。"""
    nodes = doc["nodes"]
    out = []
    for node_index, node in enumerate(nodes):
        if "mesh" not in node or "skin" not in node:
            continue
        mesh = doc["meshes"][node["mesh"]]
        mesh_name = mesh.get("name", f"mesh-{node['mesh']}")
        skin = doc["skins"][node["skin"]]
        joints = skin["joints"]
        ibm_raw = read_accessor(doc, binary, skin["inverseBindMatrices"])
        ibm = [
            [[ibm_raw[k][c * 4 + r] for c in range(4)] for r in range(4)]
            for k in range(len(joints))
        ]
        joint_mats = [mat_mul(matrices[joints[k]], ibm[k]) for k in range(len(joints))]
        tris = []
        for prim in mesh["primitives"]:
            attrs = prim["attributes"]
            pos = read_accessor(doc, binary, attrs["POSITION"])
            nor = read_accessor(doc, binary, attrs["NORMAL"]) if "NORMAL" in attrs else None
            joints0 = read_accessor(doc, binary, attrs["JOINTS_0"])
            weights0 = read_accessor(doc, binary, attrs["WEIGHTS_0"])
            if "indices" in prim:
                indices = [int(v) for v in read_accessor(doc, binary, prim["indices"])]
            else:
                indices = list(range(len(pos)))
            color = material_color_srgb(doc, prim.get("material"))
            world_p = []
            world_n = []
            for vi in range(len(pos)):
                j4 = joints0[vi]
                w4 = weights0[vi]
                total = sum(w4) or 1.0
                blended = [[0.0] * 4 for _ in range(4)]
                for j, w in zip(j4, w4):
                    if w == 0.0:
                        continue
                    ww = w / total
                    jm = joint_mats[int(j)]
                    for r in range(4):
                        for c in range(4):
                            blended[r][c] += jm[r][c] * ww
                p = mat_vec(blended, [pos[vi][0], pos[vi][1], pos[vi][2], 1.0])
                world_p.append([p[0], p[1], p[2]])
                if nor is not None:
                    nn = mat3_vec(blended, nor[vi])
                    world_n.append(norm(nn))
                else:
                    world_n.append([0.0, 0.0, 0.0])
            for k in range(0, len(indices) - 2, 3):
                ia, ib, ic = indices[k], indices[k + 1], indices[k + 2]
                if ia == ib or ib == ic or ia == ic:
                    continue
                tris.append((world_p[ia], world_p[ib], world_p[ic],
                             world_n[ia], world_n[ib], world_n[ic], color))
        out.append((mesh_name, tris))
    return out


# ── 烘焙主流程 ────────────────────────────────────────────────────────

def bake(glb_path: Path, out_path: Path):
    doc, binary = load_glb(glb_path)
    matrices = world_matrices(doc)
    groups = skinned_primitives(doc, binary, matrices)
    if not groups:
        raise SystemExit("模型里没有找到蒙皮网格")

    # 1) 用「身体 + 原头部」一起算总高，保证身体比例和原模型一致
    all_pts = []
    head_pts = []
    for name, tris in groups:
        for t in tris:
            all_pts.extend((t[0], t[1], t[2]))
            if "head" in name.lower():
                head_pts.extend((t[0], t[1], t[2]))
    y_min = min(p[1] for p in all_pts)
    y_max = max(p[1] for p in all_pts)
    scale = TARGET_HEIGHT / (y_max - y_min)

    def place0(p):
        # 高度归一 + 平移到脚踩地面 + 转 180°（面向 -Z，对准舞台相机）
        return [-p[0] * scale, (p[1] - y_min) * scale, -p[2] * scale]

    # 身体在 XZ 平面居中：人物站到舞台原点（特效也以原点为中心摆放）
    body_pts = []
    for name, tris in groups:
        if "head" in name.lower():
            continue
        for t in tris:
            body_pts.extend((place0(t[0]), place0(t[1]), place0(t[2])))
    bx = (min(p[0] for p in body_pts) + max(p[0] for p in body_pts)) * 0.5
    bz = (min(p[2] for p in body_pts) + max(p[2] for p in body_pts)) * 0.5

    def place(p):
        q = place0(p)
        return [q[0] - bx, q[1], q[2] - bz]

    # 2) 方块头：用原头部包围盒算中心与边长
    if not head_pts:
        raise SystemExit("模型没有独立的 Head 网格，无法按原头部位置放方块")
    hmin = [min(p[i] for p in head_pts) for i in range(3)]
    hmax = [max(p[i] for p in head_pts) for i in range(3)]
    hc = place([(hmin[0] + hmax[0]) * 0.5, (hmin[1] + hmax[1]) * 0.5, (hmin[2] + hmax[2]) * 0.5])
    cube_size = max(hmax[0] - hmin[0], hmax[2] - hmin[2]) * scale * CUBE_MARGIN
    cube_cx = hc[0]
    cube_cz = hc[2]
    cube_cy = TARGET_HEIGHT - cube_size * 0.5

    # 3) 只保留身体，丢弃原头部网格；统一绕向后按 3 cm 网格聚类简化
    body = []
    dropped_head = 0
    for name, tris in groups:
        if "head" in name.lower():
            dropped_head += len(tris)
            continue
        for p0, p1, p2, n0, n1, n2, color in tris:
            q0, q1, q2 = place(p0), place(p1), place(p2)
            # 绕向对齐顶点法线：glTF 里用混合矩阵的线性部分转法线
            # （monotonic 缩放 + 旋转，方向不变；否则翻面）
            g = cross(sub(q1, q0), sub(q2, q0))
            if dot(g, n0) + dot(g, n1) + dot(g, n2) < 0.0:
                q1, q2 = q2, q1
                n1, n2 = n2, n1
            body.append((q0, q1, q2, n0, n1, n2, color))

    if GRID > 0.0:
        cells = {}
        verts = []
        vnormals = []
        tris = []
        tri_seen = set()
        for q0, q1, q2, n0, n1, n2, color in body:
            ids = []
            for q, n in ((q0, n0), (q1, n1), (q2, n2)):
                key = (round(q[0] / GRID), round(q[1] / GRID), round(q[2] / GRID))
                idx = cells.get(key)
                if idx is None:
                    idx = len(verts)
                    cells[key] = idx
                    verts.append(q)
                    vnormals.append([n[0], n[1], n[2]])
                else:
                    vnormals[idx] = [vnormals[idx][k] + n[k] for k in range(3)]
                ids.append(idx)
            if len(set(ids)) < 3:
                continue
            a, b, c = (verts[i] for i in ids)
            g = cross(sub(b, a), sub(c, a))
            if dot(g, g) < 1e-10:
                continue
            sig = tuple(sorted(ids))
            if sig in tri_seen:
                continue
            tri_seen.add(sig)
            # 用聚类后的平均顶点法线再确认一次绕向
            if dot(g, vnormals[ids[0]]) + dot(g, vnormals[ids[1]]) + dot(g, vnormals[ids[2]]) < 0.0:
                ids[1], ids[2] = ids[2], ids[1]
            tris.append((ids[0], ids[1], ids[2], color))
    else:
        verts = []
        tris = []
        for q0, q1, q2, _n0, _n1, _n2, color in body:
            base = len(verts)
            verts.extend((q0, q1, q2))
            tris.append((base, base + 1, base + 2, color))

    if not verts or not tris:
        raise SystemExit("烘焙后没有剩余三角形")
    if len(verts) > 0xFFFF:
        raise SystemExit(f"顶点数 {len(verts)} 超过 u16 上限")

    # 4) 写二进制
    out = bytearray()
    out += MAGIC
    out += struct.pack("<II", len(verts), len(tris))
    out += struct.pack("<4f", cube_cx, cube_cy, cube_cz, cube_size)
    for v in verts:
        out += struct.pack("<3f", *v)
    for a, b, c, _color in tris:
        out += struct.pack("<3H", a, b, c)
    for _a, _b, _c, color in tris:
        out += struct.pack("<3B", *color)
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_bytes(bytes(out))
    sha = hashlib.sha256(out).hexdigest().upper()

    xs = [v[0] for v in verts]
    ys = [v[1] for v in verts]
    zs = [v[2] for v in verts]
    summary = {
        "output": str(out_path),
        "bytes": len(out),
        "sha256": sha,
        "vertices": len(verts),
        "triangles": len(tris),
        "dropped_head_triangles": dropped_head,
        "bbox_min": [round(min(xs), 3), round(min(ys), 3), round(min(zs), 3)],
        "bbox_max": [round(max(xs), 3), round(max(ys), 3), round(max(zs), 3)],
        "cube_center": [round(cube_cx, 3), round(cube_cy, 3), round(cube_cz, 3)],
        "cube_size": round(cube_size, 3),
        "grid_m": GRID,
        "target_height_m": TARGET_HEIGHT,
    }
    print(json.dumps(summary, ensure_ascii=False, indent=2))


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--glb", type=Path, default=DEFAULT_GLB)
    ap.add_argument("--out", type=Path, default=DEFAULT_OUT)
    args = ap.parse_args()
    if not args.glb.is_file():
        raise SystemExit(f"找不到源模型：{args.glb}")
    bake(args.glb, args.out)


if __name__ == "__main__":
    main()