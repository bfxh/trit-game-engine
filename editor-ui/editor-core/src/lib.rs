//! editor-core：编辑器的纯数据层（不依赖 egui / eframe，可以单独测、单独复用）。
//!
//! - [`anim`]：动画 / 剪辑的数据模型与操作（25 通道关键帧——原 17 个平面通道 + 8 个 3D 自由度、
//!   无损变速 Warp、入出点裁剪、剪辑序列、动作一致性检查、撤销重做、3D 轨道相机）。
//! - [`rig3d`]：3D 骨架正向运动学（把一帧姿势摆成 3D 关节坐标，纯数学、可单测）。
//! - [`skeleton`]：第十轮的**数据驱动通用骨架**——人形剑士 / 四臂魔像 / 突击坦克三套骨骼 + 通道定义 + 示例动作，
//!   通用 FK `eval`（人形与 `rig3d` 逐关节等价）。
//! - [`gltf`]：第十一轮的极简 glTF 2.0 / GLB **骨架** 导入（手写 JSON 解析，节点层级 → 同一套 `Skeleton`）。
//! - [`project`]：工程文档模型（`project.toml` 的结构、默认值、TOML 读写、`version` 校验与旧档迁移）；
//!   第十一轮起包含自定义骨架 `SkelDoc`（`[anim.custom]`）与动作名 / 基准长度 / 姿势标签。
//!
//! UI 层（`editor-app`）只负责把 `SceneState / VfxState / AnimState` 和这里的文档互相倒。

pub mod anim;
pub mod assetlib;
pub mod gltf;
pub mod mapgen;
pub mod project;
pub mod rig3d;
pub mod shell;
pub mod skeleton;

pub use project::*;
