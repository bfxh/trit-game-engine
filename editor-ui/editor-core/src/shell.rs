//! 引擎壳契约（v0.78.0）：前后端分离 + 禁止上帝对象 + 内核按需加载。
//!
//! 边界规则：
//! - **引擎自身永远前后端分离**（[`ENGINE_FORCES_FRONT_BACK_SPLIT`] 编译期常量，不可关闭）：
//!   前端（`editor-app` 窗口 / egui）只显示与发命令；数据、校验、扫描、库查询等后端逻辑住在
//!   本 crate 与 `editor-app::backend`（`--backend` 无窗口 CLI），不打开工程文件也能运行。
//! - **游戏工程默认前后端分离**（[`GameRules::front_back_split`] 默认 `true`）：
//!   游戏逻辑在后端权威运行，前端只渲染；确实要做单进程小游戏时可以显式关掉。
//! - **禁止上帝对象**（[`GameRules::forbid_god_objects`] 默认 `true`）：
//!   单个实体组件数 / 单个脚本对象字段数超过上限即判违规（[`GameRules::check_entity`]）。
//! - **内核按需加载**（[`GameRules::lazy_modules`] 默认 `true`）：
//!   场景 / 特效 / 动画 / 音频 / 联机 / 烘焙各自是独立内核模块，按需拉起，不一次全装。

use serde::{Deserialize, Serialize};

/// 引擎壳自身永远强制前后端分离（不可由工程配置关闭）。
pub const ENGINE_FORCES_FRONT_BACK_SPLIT: bool = true;

/// 单个实体默认最多允许 12 个组件；超过即视为「上帝对象」。
pub const DEFAULT_MAX_ENTITY_COMPONENTS: u32 = 12;
/// 单个脚本对象默认最多允许 16 个字段；超过即视为「上帝对象」。
pub const DEFAULT_MAX_SCRIPT_FIELDS: u32 = 16;

/// 游戏工程约束（随 `project.toml` 的 `[rules]` 落盘；老工程缺这一段 → 用默认值）。
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct GameRules {
    /// 游戏前后端分离：后端权威 + 前端只渲染。默认开；引擎壳本身永远分离。
    pub front_back_split: bool,
    /// 禁止上帝对象：单实体组件数 / 单脚本字段数超过上限判违规。
    pub forbid_god_objects: bool,
    /// 单个实体允许的最大组件数。
    pub max_entity_components: u32,
    /// 单个脚本对象允许的最大字段数。
    pub max_script_fields: u32,
    /// 内核模块按需加载（不一次全装）。
    pub lazy_modules: bool,
}

impl Default for GameRules {
    fn default() -> Self {
        Self {
            front_back_split: true,
            forbid_god_objects: true,
            max_entity_components: DEFAULT_MAX_ENTITY_COMPONENTS,
            max_script_fields: DEFAULT_MAX_SCRIPT_FIELDS,
            lazy_modules: true,
        }
    }
}

impl GameRules {
    /// 夹回合法范围（反序列化坏档 / 用户输入兜底）。
    pub fn sanitize(&mut self) {
        self.max_entity_components = self.max_entity_components.clamp(2, 128);
        self.max_script_fields = self.max_script_fields.clamp(4, 256);
    }

    /// 单实体约束自检：返回人话违规列表（空 = 通过）。
    pub fn check_entity(&self, name: &str, components: usize, script_fields: usize) -> Vec<String> {
        let mut out = Vec::new();
        if !self.forbid_god_objects {
            return out;
        }
        let max_c = self.max_entity_components.clamp(2, 128) as usize;
        let max_f = self.max_script_fields.clamp(4, 256) as usize;
        if components > max_c {
            out.push(format!(
                "上帝对象「{}」：挂了 {} 个组件（上限 {}）——拆成多个实体 / 子系统",
                name, components, max_c
            ));
        }
        if script_fields > max_f {
            out.push(format!(
                "上帝脚本「{}」：一个对象 {} 个字段（上限 {}）——拆成多个组件脚本",
                name, script_fields, max_f
            ));
        }
        out
    }

    /// 给界面 / CLI 用的一行摘要。
    pub fn summary(&self) -> String {
        format!(
            "前后端分离={} · 禁止上帝对象={}（组件≤{} / 字段≤{}）· 内核按需={}",
            if self.front_back_split { "开" } else { "关(单进程)" },
            if self.forbid_god_objects { "开" } else { "关" },
            self.max_entity_components,
            self.max_script_fields,
            if self.lazy_modules { "开" } else { "关" },
        )
    }
}

/// 内核模块加载策略。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModuleLoad {
    /// 常驻（入口即装）
    Eager,
    /// 按需（第一次用到才拉起）
    Lazy,
}

/// 一个内核模块的描述（约束页 / 后端 `modules` 命令共用）。
#[derive(Clone, Copy, Debug)]
pub struct ModuleSpec {
    pub key: &'static str,
    pub label: &'static str,
    pub side: &'static str,
    pub load: ModuleLoad,
    pub note: &'static str,
}

/// 引擎内核模块清单：前后端怎么分、哪些按需加载。
pub const MODULES: &[ModuleSpec] = &[
    ModuleSpec {
        key: "shell",
        label: "引擎壳",
        side: "后端",
        load: ModuleLoad::Eager,
        note: "约束 / 工程 I/O / 撤销栈；无窗口也能跑（--backend）",
    },
    ModuleSpec {
        key: "scene",
        label: "场景",
        side: "后端",
        load: ModuleLoad::Lazy,
        note: "真实内核场景文档（trit-editor / trit-scene）；打开场景工作区才装",
    },
    ModuleSpec {
        key: "vfx",
        label: "特效",
        side: "后端",
        load: ModuleLoad::Lazy,
        note: "特效库 + 粒子 / 着色器渲染数据；进入特效工作区才展开",
    },
    ModuleSpec {
        key: "anim",
        label: "动画",
        side: "后端",
        load: ModuleLoad::Lazy,
        note: "骨架 / 动作 / 关键帧内核（editor-core::anim）",
    },
    ModuleSpec {
        key: "ui",
        label: "界面",
        side: "前端",
        load: ModuleLoad::Eager,
        note: "egui 窗口与绘制；只读后端状态 + 发命令，不藏业务规则",
    },
    ModuleSpec {
        key: "game",
        label: "游戏进程",
        side: "前端/后端（游戏默认分离）",
        load: ModuleLoad::Lazy,
        note: "▶ 运行时拉起独立 trit-window.exe；编辑器 UI 进程 ≠ 游戏进程",
    },
    ModuleSpec {
        key: "assets",
        label: "素材库",
        side: "后端",
        load: ModuleLoad::Lazy,
        note: "拖入的外部文件夹扫描 / 登记（libraries.toml）；按需读取，不整库加载",
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn s81_defaults_enforce_split_and_forbid_god_objects() {
        let r = GameRules::default();
        assert!(ENGINE_FORCES_FRONT_BACK_SPLIT);
        assert!(r.front_back_split, "游戏默认必须前后端分离");
        assert!(r.forbid_god_objects);
        assert!(r.lazy_modules);
        assert_eq!(r.max_entity_components, 12);
        assert_eq!(r.max_script_fields, 16);
        assert!(r.check_entity("玩家", 4, 8).is_empty());
        let v = r.check_entity("玩家", 13, 0);
        assert_eq!(v.len(), 1);
        assert!(v[0].contains("13") && v[0].contains("12"));
        let v = r.check_entity("总控", 3, 17);
        assert_eq!(v.len(), 1);
        assert!(v[0].contains("17") && v[0].contains("16"));
    }

    #[test]
    fn s81_god_object_can_be_turned_off_and_sanitize_clamps() {
        let mut r = GameRules {
            forbid_god_objects: false,
            max_entity_components: 0,
            max_script_fields: 9999,
            ..Default::default()
        };
        r.sanitize();
        assert_eq!(r.max_entity_components, 2);
        assert_eq!(r.max_script_fields, 256);
        assert!(r.check_entity("大杂烩", 99, 99).is_empty());
        // 只关前后端分离 = 单进程游戏，引擎壳常量仍强制分离
        let solo = GameRules {
            front_back_split: false,
            ..Default::default()
        };
        assert!(ENGINE_FORCES_FRONT_BACK_SPLIT);
        assert!(solo.summary().contains("单进程"));
    }

    #[test]
    fn s81_rules_toml_roundtrip_and_old_project_defaults() {
        let r = GameRules {
            front_back_split: false,
            forbid_god_objects: true,
            max_entity_components: 8,
            max_script_fields: 20,
            lazy_modules: true,
        };
        let text = toml::to_string(&r).unwrap();
        let back: GameRules = toml::from_str(&text).unwrap();
        assert_eq!(back, r);
        // 老工程没有 [rules]：serde default 补全
        let old: GameRules = toml::from_str("").unwrap();
        assert_eq!(old, GameRules::default());
    }

    #[test]
    fn s81_module_plan_has_lazy_kernels_and_frontend_boundary() {
        assert!(MODULES.iter().any(|m| m.key == "vfx" && m.load == ModuleLoad::Lazy));
        assert!(MODULES.iter().any(|m| m.key == "scene" && m.load == ModuleLoad::Lazy));
        assert!(MODULES.iter().any(|m| m.key == "ui" && m.side == "前端"));
        assert!(MODULES.iter().any(|m| m.key == "shell" && m.side == "后端"));
        // 后端模块占多数：内核都在后端，前端只有绘制 / 游戏进程入口
        let back = MODULES.iter().filter(|m| m.side.contains("后端")).count();
        assert!(back >= 5);
    }
}