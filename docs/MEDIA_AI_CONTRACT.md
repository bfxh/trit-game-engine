# TRIT Media Editor — AI JSON Contract (`trit-media-editor 1`)

`trit-media-cli`、`trit-studio` 素材工作区与 `trit-media` 引擎 crate 共用同一套版本化状态模型与校验器。视频不在该契约范围内。

## 1. 状态文档 `EditorStateDoc`

```json
{
  "schema": "trit-media-editor 1",
  "selected_image": "textures/crystal.png",
  "layers": [
    {
      "asset": "textures/crystal.png",
      "name": "crystal",
      "edits": {
        "crop": { "x": 0.0, "y": 0.0, "width": 1.0, "height": 1.0 },
        "effects": [
          { "kind": { "type": "contrast", "amount": 1.15 }, "enabled": true }
        ]
      },
      "visible": true,
      "opacity": 1.0,
      "blend": "normal",
      "placement": { "scale": 1.0, "offset_x": 0.0, "offset_y": 0.0, "fit": "contain" },
      "mask": { "kind": { "type": "none" }, "invert": false },
      "group": null
    }
  ],
  "groups": [],
  "brush": { "radius": 0.08, "softness": 0.35, "eraser": false }
}
```

- 图层只引用 `ImageLibrary` 素材 id（`textures/`、`icons/`、`images/`、`generated/` 下的 PNG），不内嵌像素；导出 PNG 位于 `assets/generated/<名称>_edit.png`，并被扫描回素材库。
- 数组顺序：`layers[0]` 为底层并决定画布尺寸（其裁剪后的像素尺寸），后续图层自下而上合成；`groups` 最多 4 个，`layers` 最多 8 层。
- 严格校验（`validate`）：schema、层数/组数上限、组引用、素材存在性、所有数值范围（裁剪 `x/y 0..=1`、`width/height 0.05..=1` 且 x+w≤1、y+h≤1；opacity `0..=1`；placement `scale 0.1..=4`、`offset -1..=1`；效果参数范围；蒙版参数/点数/笔画上限；brush `radius 0.005..=0.5`、`softness 0..=1`）。窗口实时编辑与 CLI 操作均为 clamp/校验后的合法状态。

### 混合与排列

- `blend`: `normal` / `multiply` / `screen` / `overlay` / `darken` / `lighten` / `add`（tag 均为 snake_case）。
- `placement.fit`: `contain`（保持比例适配）或 `stretch`（拉伸填满）；随后乘以 `scale` 再按 `offset_x/offset_y`（画布宽高比例）平移，居中为 0。
- `edits.effects` 有序（先→后）：`{"type":"brightness","amount":0.1}`、`contrast`、`saturation`、`hue_shift`（`degrees`）、`blur`（`radius_px`）、`tint`（`hue_deg`,`strength`）、`vignette`（`strength`,`radius`）、`grain`（`amount`）；缺省参数使用调色板默认值，最多 8 层；`enabled=false` 跳过。
- 预设 `apply_preset` 可用 `preset`：`original` / `warm` / `cool` / `mono` / `soft` / `film` / `neon` / `sunset`。

### 蒙版 `mask`

| 类型 | JSON `kind` | 说明 |
| --- | --- | --- |
| 无 | `{"type":"none"}` | 全可见 |
| 线性渐变 | `{"type":"linear","angle_deg":0,"start":0.35,"end":0.65}` | 角度 0=左→右，90=上→下；`start>end` 反向 |
| 径向 | `{"type":"radial","center_x":0.5,"center_y":0.5,"radius_x":0.35,"radius_y":0.35,"feather":0.35}` | 椭圆内部可见，羽化过渡到边缘 |
| 画笔 | `{"type":"brush","strokes":[{"points":[[0.2,0.5],[0.8,0.5]],"radius":0.08,"softness":0.35,"erase":false}]}` | 归一化画布坐标折线；半径/羽化为短边比例；`erase` 擦除；最多 64 笔、每笔 256 点 |
| 自由套索 | `{"type":"lasso","points":[[0.2,0.2],[0.8,0.2],[0.8,0.8],[0.2,0.8]],"feather":0.15}` | 闭合多边形（≥3 点）；`feather` 为短边比例；最多 256 点 |

`invert: true` 反转蒙版。画笔/套索在合成时按画布短边归一化栅格化（带反锯齿/羽化）；`rasterize()` 也作为引擎 API 暴露。

### 图层组

`groups` 项：`{ "name": "FX", "visible": true, "opacity": 1.0, "blend": "normal", "mask": {...} }`。属于同一 `group` 索引的图层先离屏隔离合成，再按组的 `visible/opacity/blend/mask` 叠加到主画布（位置在该组第一个成员处）。`remove_group` 会把成员退组并前移后续组索引；`assign_layer_to_group` 的 `group: null` 表示退组。

### 合成缓存

`CompositeCache`（`trit-media`）按内容摘要缓存：
- 每层裁剪+特效烘焙结果（`edited_hits/misses`）；
- 画笔/套索蒙版栅格（`mask_hits/misses`，按画布尺寸 + 蒙版摘要）；
- 隔离图层组合成结果（`group_hits/misses`，组成员渲染摘要；单独调整组 opacity/blend/mask 不失效成员缓存）。

`CompositeDocument::bake_with_cache(&mut cache)` 使用缓存；`trit-studio` 跨帧复用一个缓存。 

## 2. 操作 `EditorOp`

操作是带 `"op"` 标签的 JSON 对象（也接受数组）。完整清单：

```json
{"op":"select_image","asset":"textures/base.png"}
{"op":"add_layer","asset":"textures/floor.png","name":"floor"}
{"op":"remove_layer","index":1}
{"op":"move_layer","from":1,"to":0}
{"op":"set_layer_visible","index":1,"visible":false}
{"op":"set_layer_opacity","index":1,"opacity":0.5}
{"op":"set_layer_blend","index":1,"blend":"multiply"}
{"op":"set_layer_placement","index":1,"placement":{"scale":0.5,"offset_x":0.1,"offset_y":-0.1,"fit":"contain"}}
{"op":"set_layer_mask","index":1,"mask":{"kind":{"type":"brush","strokes":[{"points":[[0.3,0.5],[0.7,0.5]],"radius":0.15}],"invert":false}}
{"op":"add_group","name":"FX"}
{"op":"remove_group","index":0}
{"op":"set_group_visible","index":0,"visible":true}
{"op":"set_group_opacity","index":0,"opacity":0.8}
{"op":"set_group_blend","index":0,"blend":"screen"}
{"op":"set_group_mask","index":0,"mask":{"kind":{"type":"radial"}}}
{"op":"assign_layer_to_group","layer":1,"group":0}
{"op":"set_crop","layer":0,"crop":{"x":0.1,"y":0.1,"width":0.8,"height":0.8}}
{"op":"add_effect","layer":0,"effect":{"type":"grain","amount":0.05}}
{"op":"remove_effect","layer":0,"effect":0}
{"op":"toggle_effect","layer":0,"effect":0,"enabled":false}
{"op":"move_effect","layer":0,"from":0,"to":1}
{"op":"set_effect_param","layer":0,"effect":0,"param":0,"value":1.5}
{"op":"apply_preset","layer":0,"preset":"film"}
{"op":"set_brush","radius":0.2,"softness":0.6,"eraser":true}
{"op":"undo"}
{"op":"redo"}
```

- 所有操作先校验当前状态合法；越界索引、缺失素材、未知预设、历史下溢（空栈 undo/redo）等返回错误。
- 操作参数 clamp 到文档范围（如 opacity、效果参数、crop、placement、mask）；`remove_layer` 禁止删除最后一层。
- `undo/redo` 由 `apply_ops_with_history` 维护（每次调用独立历史，容量 64 步）：普通操作先记录当前快照，再应用；新操作清空 redo 分支。

## 3. CLI：`trit-media-cli`

```powershell
# 打印初始状态 JSON
cargo run -p trit-window --bin trit-media-cli -- --root assets --asset textures/crystal.png

# 应用操作、导出状态并烘焙 PNG
cargo run -p trit-window --bin trit-media-cli -- --root assets --asset textures/crystal.png `
  --op '{"op":"add_layer","asset":"textures/floor.png"}' `
  --op '{"op":"set_layer_mask","index":1,"mask":{"kind":{"type":"lasso","points":[[0.2,0.2],[0.8,0.2],[0.8,0.8],[0.2,0.8]],"feather":0.1}}}' `
  --op '{"op":"add_group","name":"FX"}' `
  --op '{"op":"assign_layer_to_group","layer":1,"group":0}' `
  --out state.json --bake out.png

# 对已有状态执行 ops 文件（对象或数组），dry-run 仅校验/内存烘焙
cargo run -p trit-window --bin trit-media-cli -- --root assets --state state.json --ops ops.json --dry-run
```

- 默认 `--root` 为 `50-app/assets`；未给 `--state` 时以 `--asset` 或素材库首个 PNG 建立单层初始状态。
- 未指定 `--out` 时把最终状态 JSON 打印到 stdout（stdout 只有 JSON，适合 AI/脚本消费）；指定 `--out` 时打印 `OK ops=... layers=... groups=... state=... baked=...`。
- `--bake <file>` 合成并写出 PNG；`--dry-run` 验证库/状态/操作并尝试内存烘焙，但不写 `--out`/`--bake`，输出 `DRY RUN ok ...`。
- 错误输出到 stderr 并以非零码退出；`--help` 列出完整操作摘要。
- 窗口 `trit-studio` 素材工作区与 CLI 共享 `EditorStateDoc`/`CompositeDocument` 类型及校验器（窗口状态可转换为同一 JSON 文档；单元测试覆盖 roundtrip）。

## 4. 明确不做

- 视频导入/解码/时间线、音频、3D 场景联动、远程协作或多用户并发编辑不在本契约内。
