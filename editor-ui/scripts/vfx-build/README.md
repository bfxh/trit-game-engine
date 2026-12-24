# 外部特效库资源生成脚本（vfx-build）

这组脚本把三套免费特效素材转成编辑器内置的 `editor-app/assets/vfx/library.json` + `sheets.bin`（当前共 1145 套外部特效：引擎 275 / PVFX 序列帧 820 / 像素 50）。运行时只读这两个产物，不需要 Python 或源素材；只有要**重新生成素材库**时才需要跑这里。

## 文件

| 脚本 | 作用 | 输入 | 输出 |
|---|---|---|---|
| `build_effekseer.py` | 解析 Effekseer 样例工程的 `.efk` XML（节点树、贴图、粒子轨迹、颜色、淡入淡出），压成「每层一种贴图 + 轨迹 + 粒子数」的平面层 | `D:\tmp\vfx_src\effekseer`（Effekseer 官方样例仓库） | `D:\tmp\vfx_pack\effekseer.json`、`vfx_pack\tex\*.png` |
| `build_pixel.py` | 收集免费像素特效包的帧数 / 尺寸 / fps / 调色板 | `D:\tmp\fpe\free_pixel_effects`、`D:\tmp\fpl\free-pixel-loops` | `D:\tmp\vfx_pack\pixel.json`、`vfx_pack\pixel\*.png` |
| `make_extras.py` | 给 PVFX 部分特效派生 4 套换色变体（aurora / crimson / jade / amethyst）的调色板 | `D:\tmp\pvfx_index.json`、`D:\tmp\pvfx_src_cache` | `D:\tmp\pvfx_extra_variants.json`（供 PVFX 导出流程补渲变体） |
| `build_library.py` | 汇总三路结果：打包贴图到 `sheets.bin`，写出 `library.json`（含每套特效的时长、主色、层 / 序列帧信息） | `D:\tmp\vfx_pack`、`D:\tmp\pvfx_out\meta`、`D:\tmp\pvfx_out\png` | `D:\tmp\vfx_pack\library.json`、`D:\tmp\vfx_pack\sheets.bin` |

## 跑的顺序

1. `build_effekseer.py`
2. `build_pixel.py`
3. `make_extras.py`（可选，只影响换色变体）
4. （PVFX 导出流程产出 `D:\tmp\pvfx_out\{meta,png}`）
5. `build_library.py`

最后把 `D:\tmp\vfx_pack\library.json` 与 `D:\tmp\vfx_pack\sheets.bin` 复制到 `editor-app/assets/vfx/`，重新编译编辑器即可。当前产物：外部特效 1145 套、贴图 1046 张、`sheets.bin` 约 23 MB。

## 说明

- 脚本里的源目录 / 输出目录写死为 `D:\tmp\...`（原始抓取与转换都在那台工作站上完成），换机器时改每个脚本开头的 `ROOT / OUT / PACK` 常量即可。
- `library.json` 版式为 `{version, textures:[{id,off,len,w,h,nearest}], effects:[...]}`；`effects[i].source` 1 = 引擎、2 = PVFX 序列帧、3 = 像素；有 `sheet` 的走序列帧，有 `layers` 的按层逐粒子绘制。
- 这些脚本不做去黑底：无 Alpha 的贴图由运行时 `vfx_lib::decode_texture` 的 `key_out_dark_background` 按最亮通道键出（亮度 → 不透明度）。
- 生成的 `library.json` / `sheets.bin` 已随仓库提交，通常不需要重跑；脚本只为需要换素材源或扩库时留档。