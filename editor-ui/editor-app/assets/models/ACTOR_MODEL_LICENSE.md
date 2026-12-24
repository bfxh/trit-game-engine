# 舞台人物模型许可与出处（ACTOR_MODEL_LICENSE）

工程里特效预览舞台上站立的 3D 人物（方块头）来自下面这个**公有领域（CC0）**模型，按原许可可商用、可修改、无需署名；这里仍把出处与改动写清楚，方便追溯。

## 来源

| 项 | 内容 |
|---|---|
| 原模型 | Casual Character |
| 作者 | Quaternius（<https://poly.pizza/u/Quaternius>） |
| 所属包 | Ultimate Modular Men Pack |
| 模型页 | <https://poly.pizza/m/kZ3DmIoGip>（页面标注 “FBX/GLTF format • Public Domain (CC0)”） |
| 包页面 | <https://poly.pizza/bundle/Ultimate-Modular-Men-Pack-ZiH8muWqwQ>（页面标注 “Licence Public Domain (CC0)”） |
| GLB 直链 | <https://static.poly.pizza/90a9e2d4-053f-42f1-99a2-8f5e1180ea7f.glb> |
| 许可协议 | **CC0 1.0 Universal**（Creative Commons Zero，公有领域贡献）· <https://creativecommons.org/publicdomain/zero/1.0/> |

> CC0 1.0 要点：作者放弃著作权及相关权利，任何人可以复制、修改、发行、商用，无需署名。本文件不是许可强制要求，只是工程内留档。

## 工程内留档文件

- 原始模型：`editor-app/assets/models/actor_casual_cc0.glb`
  - 1,430,660 字节，SHA-256 `FEA7E71271203E7073F1A073FA1208DE7402DF276F87F80E149BF7589B5D46B4`
  - 原样保存，未改动，可随时用它重新烘焙。
- 烘焙后的运行时网格：`editor-app/assets/stage_actor.bin`
  - 32,590 字节，SHA-256 `1A7D61E09A957F7E94181C32725DB99716115084567B01DA48889F4C60FB3FB2`
  - 1065 顶点 / 2198 三角形，由脚本 `scripts/vfx-build/gen_stage_actor.py` 生成（纯标准库，可重跑）。

## 对原模型做的修改

1. 丢掉原头部网格 `Casual2_Head`，**头部换成方块**（立方体，边长 0.365 m，中心 `[0.024, 1.668, 0.097]`，顶面与 1.85 m 齐平，底部压住脖子）；方块 6 个外表面由运行时按参数绘制，不在 `stage_actor.bin` 的三角形里。
2. 按节点静止姿势 + `inverseBindMatrices` 把蒙皮骨架烘焙成自然站立姿态（不带骨骼动画）。
3. 人体总高（含原头部位置）归一到 1.85 m，旋转 180° 面向 -Z 对准舞台相机，脚底落在 Y=0、XZ 居中到舞台原点。
4. 身体按 3 cm 网格做顶点聚类简化，保留低模轮廓，每帧约 2200 个三角形。
5. 颜色取原材质的 `baseColorFactor`，做线性 → sRGB 转换并整体提亮约 22%；方块头颜色 `RGB(150, 140, 126)` 为工程自定。

除此以外没有改动其他东西；运行时只读取 `stage_actor.bin`，不依赖网络。