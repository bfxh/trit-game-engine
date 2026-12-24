//! 编辑器插件系统（v1 · 声明式）：`assets/plugins/<id>/plugin.toml` → 插件管理器 / 顶栏「插件」菜单 /
//! 命令面板（Ctrl+K）/ 检视器「＋ 加组件」/ 底栏「输出」页。
//!
//! 一个插件 = 一个目录：
//! ```text
//! assets/plugins/
//!   enabled.toml               ← 启用状态覆盖（插件管理器点开关自动写；没列到的跟 default_enabled 走）
//!   scene-stats/
//!     plugin.toml              ← 清单（id / name / version / api / commands / components）
//!     stats.ps1
//! ```
//!
//! 清单里能声明三样东西（当前 API = 1）：
//! - `[[commands]] kind = "builtin"`：转发到编辑器内建命令（`cmd` 写内置命令 id，见 [`crate::cmd::by_id`]）；
//! - `[[commands]] kind = "shell"`：拉起外部程序 / 脚本（`program` + `args`，cwd 默认插件目录），
//!   stdout / stderr 收进底栏「输出」页；环境变量带 `TRIT_PLUGIN_ID / TRIT_PLUGIN_DIR / TRIT_APP_DIR /
//!   TRIT_SCENE_FILE / TRIT_SCENE_SOURCE`；
//! - `[[components]]`：给场景实体加组件用的「组件模板」（名字 + 默认值 + 说明），启用后出现在检视器
//!   「＋ 加组件」的候选芯片里，默认值直接来自清单。
//!
//! 说明：这不是动态库插件 —— 插件不跑进编辑器进程，靠「清单声明 + 子进程 / 内建命令转发」扩展编辑器。

use crate::app::{EditorApp, Workspace};
use eframe::egui::{
    self, Color32, CornerRadius, FontId, Layout, Margin, RichText, Sense, Align2,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};
use trit_scene::ComponentValue;
use ui_kit::theme::{Colors, Theme};
use ui_kit::widgets as w;

/// 当前编辑器支持的插件 API 版本（清单里的 `api` 必须等于它，否则插件标「无法加载」）。
pub const PLUGIN_API: u32 = 1;
/// 启用状态覆盖文件名（在 `assets/plugins/` 下）。
const STATE_FILE: &str = "enabled.toml";
/// 插件设置值文件名（在 `assets/plugins/` 下）。
const SETTINGS_FILE: &str = "settings.toml";

// ───────────────────────────── 清单模型（plugin.toml）─────────────────────────────

fn api_default() -> u32 {
    PLUGIN_API
}
fn default_enabled() -> bool {
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CommandKind {
    /// 转发到编辑器内建命令（`cmd` = 内置命令 id）。
    Builtin,
    /// 拉起外部程序 / 脚本（`program` + `args`）。
    Shell,
}
impl Default for CommandKind {
    fn default() -> Self {
        CommandKind::Builtin
    }
}
impl CommandKind {
    pub fn label(self) -> &'static str {
        match self {
            CommandKind::Builtin => "内置命令",
            CommandKind::Shell => "外部脚本",
        }
    }
}

/// 组件默认值（TOML 写作 `{ kind = "int", value = 100 }`）。
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "lowercase")]
pub enum PluginValue {
    Int(i64),
    Float(f64),
    Bool(bool),
    Text(String),
    Vec3(Vec<i64>),
}
impl Default for PluginValue {
    fn default() -> Self {
        PluginValue::Int(1)
    }
}
impl PluginValue {
    /// 转内核 `ComponentValue`；不合法（vec3 不是 3 个、float 不是有限数）返回 None。
    pub fn to_component(&self) -> Option<ComponentValue> {
        match self {
            PluginValue::Int(i) => Some(ComponentValue::Int(*i)),
            PluginValue::Float(f) => f.is_finite().then_some(ComponentValue::Float(*f)),
            PluginValue::Bool(b) => Some(ComponentValue::Bool(*b)),
            PluginValue::Text(t) => Some(ComponentValue::Text(t.clone())),
            PluginValue::Vec3(v) => {
                (v.len() == 3).then(|| ComponentValue::Vec3i([v[0], v[1], v[2]]))
            }
        }
    }
    /// 一行摘要（`int 100` / `float 1.5` / `vec3i(1,2,3)` …），管理器和芯片提示里用。
    pub fn summary(&self) -> String {
        match self {
            PluginValue::Int(i) => format!("int {}", i),
            PluginValue::Float(f) => format!("float {}", f),
            PluginValue::Bool(b) => format!("bool {}", b),
            PluginValue::Text(t) => format!("text \"{}\"", t),
            PluginValue::Vec3(v) => format!(
                "vec3i({})",
                v.iter()
                    .map(|x| x.to_string())
                    .collect::<Vec<_>>()
                    .join(",")
            ),
        }
    }
    /// 类型名（`int` / `float` / `bool` / `text` / `vec3`），校验设置类型、UI 判断用。
    pub fn kind_name(&self) -> &'static str {
        match self {
            PluginValue::Int(_) => "int",
            PluginValue::Float(_) => "float",
            PluginValue::Bool(_) => "bool",
            PluginValue::Text(_) => "text",
            PluginValue::Vec3(_) => "vec3",
        }
    }
    /// 转成环境变量里的字符串（`TRIT_SET_<ID>`）：int → `100`，float → `1.5`，bool → `true`/`false`，text 原样。
    pub fn to_env_string(&self) -> String {
        match self {
            PluginValue::Int(i) => i.to_string(),
            PluginValue::Float(f) => format!("{f}"),
            PluginValue::Bool(b) => b.to_string(),
            PluginValue::Text(t) => t.clone(),
            PluginValue::Vec3(v) => v
                .iter()
                .map(|x| x.to_string())
                .collect::<Vec<_>>()
                .join(","),
        }
    }
}

/// 插件设置项（TOML 写作 `[[settings]]`，默认值仍是 `{ kind = "int", value = 6 }` 这种形式）。
/// 设置值由插件管理器编辑、落盘 `assets/plugins/settings.toml`，shell 命令执行时作为
/// `TRIT_SET_<ID 大写>` 环境变量注入。
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct SettingDef {
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub default: PluginValue,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CommandDef {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub tip: String,
    #[serde(default)]
    pub kind: CommandKind,
    /// kind = "builtin"：编辑器内建命令 id（如 `build` / `scene.run`，见 `cmd::by_id`）。
    #[serde(default)]
    pub cmd: String,
    /// kind = "shell"：可执行程序（powershell / cmd / python / 绝对路径…）。
    #[serde(default)]
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
    /// kind = "shell"：工作目录，相对插件目录（空 = 插件目录本身）。
    #[serde(default)]
    pub cwd: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ComponentDef {
    pub name: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub default: PluginValue,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "api_default")]
    pub api: u32,
    #[serde(default = "default_enabled")]
    pub default_enabled: bool,
    #[serde(default)]
    pub commands: Vec<CommandDef>,
    #[serde(default)]
    pub components: Vec<ComponentDef>,
    /// 插件设置项（`[[settings]]`）：管理器里可编辑，值存 `settings.toml`，shell 命令拿环境变量。
    #[serde(default)]
    pub settings: Vec<SettingDef>,
}

/// 同步给内核场景检视器「＋ 加组件」的插件组件：(组件名, 默认值, 说明, 插件显示名)。
pub type KernelComp = (String, ComponentValue, String, String);

// ───────────────────────────── 运行时模型 ─────────────────────────────

#[derive(Clone)]
pub struct Plugin {
    pub dir: PathBuf,
    pub manifest: Manifest,
    /// 生效中的启用状态（清单有错时恒为 false）。
    pub enabled: bool,
    /// 清单读 / 解析 / 校验失败的原因；None = 能加载。
    pub error: Option<String>,
}
impl Plugin {
    pub fn id(&self) -> &str {
        if self.manifest.id.trim().is_empty() {
            ""
        } else {
            &self.manifest.id
        }
    }
    pub fn ok(&self) -> bool {
        self.error.is_none()
    }
}

/// 最近一次插件命令（内建转发 / 外部脚本）的运行结果 → 底栏「输出」页展示。
#[derive(Clone)]
pub struct PluginRunLog {
    pub when: String,
    pub plugin: String,
    pub plugin_id: String,
    pub title: String,
    /// `内建命令 build` / `powershell -NoProfile … -File stats.ps1`
    pub detail: String,
    pub ok: bool,
    pub code: Option<i32>,
    pub ms: u128,
    pub lines: Vec<String>,
    /// shell 命令还在后台跑（输出逐行追加中，`ms` 跟着刷新）。
    pub running: bool,
    /// 被用户点了「⏹ 取消」杀掉的（`ok = false`、`code = None`）。
    pub cancelled: bool,
}

/// 后台 shell 运行发回主线程的消息（stdout/stderr 合并成行）。
pub enum ShellMsg {
    Line(String),
    Done { code: Option<i32>, cancelled: bool },
}

/// 正在后台跑的 shell 插件命令（同一时刻最多一个；`plugins::poll` 每帧收行 → `last_run`）。
pub struct ActiveRun {
    pub plugin_idx: usize,
    pub cmd_idx: usize,
    pub cancel: Arc<AtomicBool>,
    rx: Receiver<ShellMsg>,
    t0: Instant,
}

/// 插件管理器左栏一行的快照（UI 画之前先拿到，避免边渲染边借 app）。
#[derive(Clone)]
pub struct PluginRow {
    pub idx: usize,
    pub id: String,
    pub name: String,
    pub version: String,
    pub enabled: bool,
    pub error: Option<String>,
}

/// 插件管理器右栏详情快照。
#[derive(Clone)]
pub struct PluginDetail {
    pub idx: usize,
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub description: String,
    pub api: u32,
    pub enabled: bool,
    pub error: Option<String>,
    pub dir: PathBuf,
    pub commands: Vec<CommandDef>,
    pub components: Vec<ComponentDef>,
    pub settings: Vec<SettingDef>,
    /// 每个设置项的当前值（已套用 `settings.toml` 里存的值；没存过的就是清单默认值）。
    pub values: Vec<PluginValue>,
}

#[derive(Default, Serialize, Deserialize)]
struct EnabledState {
    #[serde(default)]
    enabled: BTreeMap<String, bool>,
}

#[derive(Default, Serialize, Deserialize)]
struct SettingsState {
    /// 插件 id → (设置 id → 值)。只存改过的；没列到的跟清单默认值走。
    #[serde(default)]
    settings: BTreeMap<String, BTreeMap<String, PluginValue>>,
}

/// 插件注册表（挂在 `EditorApp.plugins` 上）。
pub struct PluginRegistry {
    /// `50-app/assets/plugins`
    pub dir: PathBuf,
    /// `50-app/assets/plugins/enabled.toml`
    pub state_path: PathBuf,
    /// `50-app/assets/plugins/settings.toml`
    pub settings_path: PathBuf,
    pub plugins: Vec<Plugin>,
    /// 插件管理器浮层开着没有。
    pub open: bool,
    /// 管理器当前选中的插件 id。
    pub selected: Option<String>,
    /// 最近一次扫描的摘要（管理器顶部那句）。
    pub note: String,
    /// 最近一次插件命令的运行结果（底栏「输出」页）。
    pub last_run: Option<PluginRunLog>,
    /// 插件设置值（`settings.toml` 里存的；见 [`PluginRegistry::setting_value`]）。
    pub settings: BTreeMap<String, BTreeMap<String, PluginValue>>,
    /// 管理器工具行「新插件 id」输入框。
    pub new_id: String,
    /// 正在后台跑的 shell 插件命令（最多一个）。
    pub active: Option<ActiveRun>,
    /// 停用确认：场景里还在用这个插件的组件时，第一次点「停用」先在这里挂起（插件下标）。
    pub confirm_disable: Option<usize>,
}

impl PluginRegistry {
    /// 读 `<app_dir>/assets/plugins` 下全部插件并套上 `enabled.toml` / `settings.toml` 的状态。
    pub fn at(app_dir: &Path) -> Self {
        let dir = app_dir.join("assets").join("plugins");
        let state_path = dir.join(STATE_FILE);
        let settings_path = dir.join(SETTINGS_FILE);
        let mut r = Self {
            dir,
            state_path,
            settings_path,
            plugins: Vec::new(),
            open: false,
            selected: None,
            note: String::new(),
            last_run: None,
            settings: BTreeMap::new(),
            new_id: String::new(),
            active: None,
            confirm_disable: None,
        };
        r.settings = r.load_settings();
        r.rescan();
        r
    }

    fn load_settings(&self) -> BTreeMap<String, BTreeMap<String, PluginValue>> {
        std::fs::read_to_string(&self.settings_path)
            .ok()
            .and_then(|s| toml::from_str::<SettingsState>(&s).ok())
            .map(|s| s.settings)
            .unwrap_or_default()
    }

    /// 把当前设置值写进 `settings.toml`。
    fn save_settings(&self) -> Result<(), String> {
        let st = SettingsState {
            settings: self.settings.clone(),
        };
        let body = format!(
            "# 编辑器插件设置（插件管理器里改自动写；没列到的设置跟 plugin.toml 的 default 走）\n{}",
            toml::to_string(&st).map_err(|e| e.to_string())?
        );
        if let Some(parent) = self.settings_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        std::fs::write(&self.settings_path, body).map_err(|e| e.to_string())
    }

    /// 某设置项的当前值：`settings.toml` 里存过且类型对得上就用存的，否则用清单默认值。
    pub fn setting_value(&self, plugin_id: &str, def: &SettingDef) -> PluginValue {
        self.settings
            .get(plugin_id)
            .and_then(|m| m.get(&def.id))
            .filter(|v| v.kind_name() == def.default.kind_name())
            .cloned()
            .unwrap_or_else(|| def.default.clone())
    }

    /// 改一项设置并立刻写盘（类型必须和清单默认值一致）。
    pub fn set_setting(
        &mut self,
        plugin_id: &str,
        def: &SettingDef,
        value: PluginValue,
    ) -> Result<(), String> {
        if value.kind_name() != def.default.kind_name() {
            return Err(format!(
                "设置「{}」要的是 {}，给的是 {}",
                def.id,
                def.default.kind_name(),
                value.kind_name()
            ));
        }
        self.settings
            .entry(plugin_id.to_owned())
            .or_default()
            .insert(def.id.clone(), value);
        self.save_settings()
            .map_err(|e| format!("写 settings.toml 失败：{e}"))
    }

    /// 把某个插件的设置全部恢复成清单默认值（从 `settings.toml` 里删掉它的条目）。
    pub fn reset_settings(&mut self, plugin_id: &str) {
        self.settings.remove(plugin_id);
        let _ = self.save_settings();
    }

    /// 这个插件的设置 → 环境变量：(`TRIT_SET_<ID 大写>`, 值) + `TRIT_PLUGIN_SETTINGS`（settings.toml 路径）。
    pub fn setting_envs(&self, p: &Plugin) -> Vec<(String, String)> {
        let mut v = vec![(
            "TRIT_PLUGIN_SETTINGS".to_owned(),
            self.settings_path.to_string_lossy().into_owned(),
        )];
        for d in &p.manifest.settings {
            v.push((
                format!("TRIT_SET_{}", env_key(&d.id)),
                self.setting_value(p.id(), d).to_env_string(),
            ));
        }
        v
    }

    /// 重新扫描插件目录（保留当前选中的插件 id，找不到就选第一个）。
    pub fn rescan(&mut self) {
        let state = self.load_state();
        let mut out: Vec<Plugin> = Vec::new();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut entries: Vec<PathBuf> = match std::fs::read_dir(&self.dir) {
            Ok(rd) => rd.filter_map(|e| e.ok().map(|e| e.path())).collect(),
            Err(_) => Vec::new(),
        };
        entries.sort();
        for d in entries {
            if !d.is_dir() {
                continue;
            }
            let manifest_path = d.join("plugin.toml");
            if !manifest_path.is_file() {
                continue;
            }
            let fallback_id = d
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let parsed = std::fs::read_to_string(&manifest_path)
                .map_err(|e| format!("读 plugin.toml 失败：{e}"))
                .and_then(|s| {
                    toml::from_str::<Manifest>(&s).map_err(|e| format!("plugin.toml 解析失败：{e}"))
                });
            match parsed {
                Ok(m) => {
                    let id = if m.id.trim().is_empty() {
                        fallback_id.clone()
                    } else {
                        m.id.clone()
                    };
                    let mut error = validate(&m);
                    let dup = !seen.insert(id.clone());
                    if dup {
                        let msg = format!("插件 id「{id}」和前面的插件重复");
                        error = Some(match error {
                            Some(e) => format!("{e}；{msg}"),
                            None => msg,
                        });
                    }
                    out.push(Plugin {
                        dir: d,
                        manifest: m,
                        enabled: false,
                        error,
                    });
                }
                Err(e) => {
                    // 清单读不了 / 解析失败：也列出来（红字写原因），id 用目录名占位
                    let _ = seen.insert(fallback_id.clone());
                    let placeholder = Manifest {
                        id: fallback_id.clone(),
                        name: fallback_id.clone(),
                        version: String::new(),
                        author: String::new(),
                        description: String::new(),
                        api: PLUGIN_API,
                        default_enabled: false,
                        commands: Vec::new(),
                        components: Vec::new(),
                        settings: Vec::new(),
                    };
                    out.push(Plugin {
                        dir: d.clone(),
                        manifest: placeholder,
                        enabled: false,
                        error: Some(format!("{}：{e}", manifest_path.display())),
                    });
                }
            }
        }
        for p in &mut out {
            let want = state
                .get(p.id())
                .copied()
                .unwrap_or(p.manifest.default_enabled);
            p.enabled = p.ok() && want;
        }
        // 选中态：还在就保留，不在就选第一个能加载的 / 第一个
        let keep = self
            .selected
            .as_ref()
            .is_some_and(|s| out.iter().any(|p| p.id() == s));
        if !keep {
            self.selected = out
                .iter()
                .find(|p| p.ok())
                .or_else(|| out.first())
                .map(|p| p.id().to_owned());
        }
        self.plugins = out;
        self.confirm_disable = None;
        let n = self.plugins.len();
        let on = self.plugins.iter().filter(|p| p.enabled).count();
        let bad = self.plugins.iter().filter(|p| !p.ok()).count();
        self.note = if !self.dir.is_dir() {
            format!("未找到插件目录 {}（放进去后点「重新扫描」）", self.dir.display())
        } else if n == 0 {
            "插件目录是空的（每个插件一个子目录，里面放 plugin.toml）".to_owned()
        } else {
            format!("已发现 {n} 个插件 · 已启用 {on} 个 · 停用 {} 个 · 无法加载 {bad} 个", n - on - bad)
        };
    }

    fn load_state(&self) -> BTreeMap<String, bool> {
        std::fs::read_to_string(&self.state_path)
            .ok()
            .and_then(|s| toml::from_str::<EnabledState>(&s).ok())
            .map(|s| s.enabled)
            .unwrap_or_default()
    }

    /// 把当前所有「能加载的插件」的启用状态写进 `enabled.toml`。
    pub fn save_state(&self) -> Result<(), String> {
        let mut st = EnabledState::default();
        for p in &self.plugins {
            if p.ok() {
                st.enabled.insert(p.id().to_owned(), p.enabled);
            }
        }
        let body = format!(
            "# 编辑器插件启用状态（插件管理器里点开关自动写；没列到的插件跟 plugin.toml 的 default_enabled 走）\n{}",
            toml::to_string(&st).map_err(|e| e.to_string())?
        );
        if let Some(parent) = self.state_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        std::fs::write(&self.state_path, body).map_err(|e| e.to_string())
    }

    /// 设某个插件的启用状态并立刻落盘（清单有错的插件拒绝）。返回新的状态。
    pub fn set_enabled(&mut self, idx: usize, on: bool) -> Result<bool, String> {
        let Some(p) = self.plugins.get_mut(idx) else {
            return Err("没有这个插件".to_owned());
        };
        if !p.ok() {
            return Err("这个插件清单有错，修好 plugin.toml 再启用".to_owned());
        }
        p.enabled = on;
        self.save_state().map_err(|e| format!("写 enabled.toml 失败：{e}"))?;
        let n = self.plugins.len();
        let en = self.plugins.iter().filter(|p| p.enabled).count();
        let bad = self.plugins.iter().filter(|p| !p.ok()).count();
        self.note = format!("已发现 {n} 个插件 · 已启用 {en} 个 · 停用 {} 个 · 无法加载 {bad} 个", n - en - bad);
        Ok(on)
    }

    pub fn enabled(&self) -> impl Iterator<Item = &Plugin> {
        self.plugins.iter().filter(|p| p.ok() && p.enabled)
    }

    /// 已启用插件的命令清单：(插件下标, 命令下标, 标题, 提示, 插件显示名)。
    pub fn enabled_command_list(&self) -> Vec<(usize, usize, String, String, String)> {
        let mut v = Vec::new();
        for (pi, p) in self.plugins.iter().enumerate() {
            if !p.ok() || !p.enabled {
                continue;
            }
            for (ci, c) in p.manifest.commands.iter().enumerate() {
                v.push((pi, ci, c.title.clone(), c.tip.clone(), p.manifest.name.clone()));
            }
        }
        v
    }

    /// 按 (插件 id, 命令 id) 找一条命令的下标（截图钩子 / 测试用）。
    pub fn find_command(&self, plugin_id: &str, cmd_id: &str) -> Option<(usize, usize)> {
        self.plugins.iter().enumerate().find_map(|(pi, p)| {
            if p.id() != plugin_id {
                return None;
            }
            p.manifest
                .commands
                .iter()
                .position(|c| c.id == cmd_id)
                .map(|ci| (pi, ci))
        })
    }

    /// 启用插件的组件是否提供了这个名字的模板。
    #[allow(dead_code)] // 单测在用；以后外部钩子 / 工具也可以直接查清单
    pub fn component_def(&self, name: &str) -> Option<&ComponentDef> {
        self.enabled().find_map(|p| {
            p.manifest
                .components
                .iter()
                .find(|c| c.name == name && c.default.to_component().is_some())
        })
    }

    /// 启用插件贡献的组件默认值 → 同步进 `KernelScene.plugin_comps`。
    pub fn kernel_comps(&self) -> Vec<KernelComp> {
        let mut v = Vec::new();
        for p in self.enabled() {
            for c in &p.manifest.components {
                if let Some(val) = c.default.to_component() {
                    v.push((
                        c.name.clone(),
                        val,
                        c.summary.clone(),
                        p.manifest.name.clone(),
                    ));
                }
            }
        }
        v
    }

    pub fn rows(&self) -> Vec<PluginRow> {
        self.plugins
            .iter()
            .enumerate()
            .map(|(idx, p)| PluginRow {
                idx,
                id: p.id().to_owned(),
                name: p.manifest.name.clone(),
                version: p.manifest.version.clone(),
                enabled: p.enabled,
                error: p.error.clone(),
            })
            .collect()
    }

    pub fn selected_index(&self) -> Option<usize> {
        let sel = self.selected.as_deref()?;
        self.plugins.iter().position(|p| p.id() == sel)
    }

    pub fn detail(&self, idx: usize) -> Option<PluginDetail> {
        let p = self.plugins.get(idx)?;
        let values = p
            .manifest
            .settings
            .iter()
            .map(|s| self.setting_value(p.id(), s))
            .collect();
        Some(PluginDetail {
            idx,
            id: p.id().to_owned(),
            name: p.manifest.name.clone(),
            version: p.manifest.version.clone(),
            author: p.manifest.author.clone(),
            description: p.manifest.description.clone(),
            api: p.manifest.api,
            enabled: p.enabled,
            error: p.error.clone(),
            dir: p.dir.clone(),
            commands: p.manifest.commands.clone(),
            components: p.manifest.components.clone(),
            settings: p.manifest.settings.clone(),
            values,
        })
    }

    /// 这条插件命令现在是不是正在后台跑（管理器里显示「⏹ 取消」用）。
    pub fn is_running(&self, pi: usize, ci: usize) -> bool {
        self.active
            .as_ref()
            .is_some_and(|a| a.plugin_idx == pi && a.cmd_idx == ci)
    }
}

/// 设置 id → 环境变量名后缀：`top_n` → `TOP_N`（非字母数字换 `_`）。
fn env_key(id: &str) -> String {
    id.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect()
}

/// 清单校验：返回第一条（合并多条的）错误说明；None = 能加载。
fn validate(m: &Manifest) -> Option<String> {
    let mut errs: Vec<String> = Vec::new();
    if m.id.trim().is_empty() {
        errs.push("缺少 id".to_owned());
    } else if !m
        .id
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_'))
    {
        errs.push(format!("id「{}」只能用小写字母 / 数字 / - / _", m.id));
    }
    if m.name.trim().is_empty() {
        errs.push("缺少 name".to_owned());
    }
    if m.api != PLUGIN_API {
        errs.push(format!(
            "插件 API 版本 {} ≠ 编辑器支持的 {}（这份插件是给别的编辑器版本写的）",
            m.api, PLUGIN_API
        ));
    }
    let mut cmd_ids: BTreeSet<&str> = BTreeSet::new();
    for c in &m.commands {
        if c.id.trim().is_empty() {
            errs.push("[[commands]] 有一条没写 id".to_owned());
            continue;
        }
        if !cmd_ids.insert(c.id.as_str()) {
            errs.push(format!("[[commands]] id「{}」重复", c.id));
        }
        if c.title.trim().is_empty() {
            errs.push(format!("命令「{}」缺 title", c.id));
        }
        match c.kind {
            CommandKind::Builtin => {
                if c.cmd.trim().is_empty() {
                    errs.push(format!("命令「{}」kind=builtin 但没写 cmd", c.id));
                } else if crate::cmd::by_id(c.cmd.trim()).is_none() {
                    errs.push(format!(
                        "命令「{}」引用了未知的内置命令「{}」",
                        c.id, c.cmd
                    ));
                }
            }
            CommandKind::Shell => {
                if c.program.trim().is_empty() {
                    errs.push(format!("命令「{}」kind=shell 但没写 program", c.id));
                }
            }
        }
    }
    let mut comp_names: BTreeSet<&str> = BTreeSet::new();
    for c in &m.components {
        if !trit_scene::is_valid_component_name(c.name.trim()) {
            errs.push(format!(
                "组件名「{}」不合法（只能小写字母 / 数字 / _ - .，1–64 字节）",
                c.name
            ));
        } else if !comp_names.insert(c.name.as_str()) {
            errs.push(format!("组件「{}」重复", c.name));
        }
        if c.default.to_component().is_none() {
            errs.push(format!(
                "组件「{}」的默认值不合法（vec3 必须正好 3 个整数，float 必须是有限数）",
                c.name
            ));
        }
    }
    let mut set_ids: BTreeSet<&str> = BTreeSet::new();
    for s in &m.settings {
        let ok_id = !s.id.trim().is_empty()
            && s.id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
        if !ok_id {
            errs.push(format!(
                "设置 id「{}」不合法（只能用小写字母 / 数字 / _，会变成环境变量 TRIT_SET_<ID>）",
                s.id
            ));
        } else if !set_ids.insert(s.id.as_str()) {
            errs.push(format!("设置「{}」重复", s.id));
        }
        if s.title.trim().is_empty() {
            errs.push(format!("设置「{}」缺 title", s.id));
        }
        match &s.default {
            PluginValue::Vec3(_) => errs.push(format!(
                "设置「{}」的默认值不能是 vec3（只支持 int / float / bool / text）",
                s.id
            )),
            PluginValue::Float(f) if !f.is_finite() => {
                errs.push(format!("设置「{}」的默认值不是有限数", s.id))
            }
            _ => {}
        }
    }
    if errs.is_empty() {
        None
    } else {
        Some(errs.join("；"))
    }
}

// ───────────────────────────── 命令执行 ─────────────────────────────

/// shell 命令行摘要（`powershell -File stats.ps1`），管理器与日志里展示。
pub fn shell_cmdline(def: &CommandDef) -> String {
    let mut s = def.program.trim().to_owned();
    for a in &def.args {
        s.push(' ');
        if a.contains(' ') {
            s.push('"');
            s.push_str(a);
            s.push('"');
        } else {
            s.push_str(a);
        }
    }
    s
}

/// 同步执行一条 shell 插件命令：返回 (成功, 退出码, 耗时 ms, 输出行)。
/// 编辑器里跑命令现在走异步的 [`spawn_shell`]；这个同步版留给单测 / 模板自检（不想起线程的场景）。
#[allow(dead_code)]
pub fn exec_shell(
    def: &CommandDef,
    plugin_id: &str,
    plugin_dir: &Path,
    envs: &[(String, String)],
) -> (bool, Option<i32>, u128, Vec<String>) {
    let t0 = Instant::now();
    let cwd = if def.cwd.trim().is_empty() {
        plugin_dir.to_path_buf()
    } else {
        plugin_dir.join(def.cwd.trim())
    };
    let cwd = if cwd.is_dir() { cwd } else { plugin_dir.to_path_buf() };
    let mut c = std::process::Command::new(def.program.trim());
    c.args(&def.args).current_dir(&cwd);
    c.env("TRIT_PLUGIN_ID", plugin_id)
        .env("TRIT_PLUGIN_DIR", plugin_dir);
    for (k, v) in envs {
        c.env(k, v);
    }
    match c.output() {
        Ok(out) => {
            let ok = out.status.success();
            let mut lines: Vec<String> = String::from_utf8_lossy(&out.stdout)
                .lines()
                .map(|l| l.trim_end().to_owned())
                .filter(|l| !l.is_empty())
                .collect();
            let err_lines: Vec<String> = String::from_utf8_lossy(&out.stderr)
                .lines()
                .map(|l| l.trim_end().to_owned())
                .filter(|l| !l.is_empty())
                .collect();
            if !err_lines.is_empty() {
                lines.push("— stderr —".to_owned());
                lines.extend(err_lines);
            }
            if lines.len() > 200 {
                lines.truncate(200);
                lines.push("…（输出过长，已截断到 200 行）".to_owned());
            }
            (ok, out.status.code(), t0.elapsed().as_millis(), lines)
        }
        Err(e) => (
            false,
            None,
            t0.elapsed().as_millis(),
            vec![format!("启动 `{}` 失败：{}", shell_cmdline(def), e)],
        ),
    }
}

/// 结束 shell 子进程：Windows 上 `cmd /C` 这类壳会再起子进程（ping 等），只 TerminateProcess 杀不干净，
/// 子进程还会握着 stdout 管道不放，读线程要等它自己跑完才退出（取消命令的 Done 会拖 30 s）。
/// 所以 Windows 先 `taskkill /F /T /PID` 把整棵进程树一起收掉，再走普通的 kill / wait。
fn kill_shell_tree(child: &mut std::process::Child) {
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("taskkill")
            .args(["/F", "/T", "/PID", &child.id().to_string()])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// 后台起一个 shell 命令（不阻塞 UI）：stdout / stderr 两个读线程逐行送 `ShellMsg::Line` 进 channel；
/// 等待线程每 12ms `try_wait` 一轮，看到取消标志就 `kill`；等两个读线程 join 完才发 `ShellMsg::Done`
/// （保证 Done 之前的行都已经在 channel 里）。启动失败直接返回 Err（不 panic）。
pub fn spawn_shell(
    def: &CommandDef,
    plugin_id: &str,
    plugin_dir: &Path,
    envs: &[(String, String)],
) -> Result<(Receiver<ShellMsg>, Arc<AtomicBool>), String> {
    let cwd = if def.cwd.trim().is_empty() {
        plugin_dir.to_path_buf()
    } else {
        plugin_dir.join(def.cwd.trim())
    };
    let cwd = if cwd.is_dir() { cwd } else { plugin_dir.to_path_buf() };
    let mut c = std::process::Command::new(def.program.trim());
    c.args(&def.args)
        .current_dir(&cwd)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    c.env("TRIT_PLUGIN_ID", plugin_id)
        .env("TRIT_PLUGIN_DIR", plugin_dir);
    for (k, v) in envs {
        c.env(k, v);
    }
    let mut child = c
        .spawn()
        .map_err(|e| format!("启动 `{}` 失败：{}", shell_cmdline(def), e))?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let (tx, rx) = std::sync::mpsc::channel::<ShellMsg>();
    let cancel = Arc::new(AtomicBool::new(false));

    fn pump<R: std::io::Read + Send + 'static>(
        r: R,
        tx: std::sync::mpsc::Sender<ShellMsg>,
    ) -> std::thread::JoinHandle<()> {
        std::thread::spawn(move || {
            let mut br = BufReader::new(r);
            let mut buf: Vec<u8> = Vec::new();
            loop {
                buf.clear();
                match br.read_until(b'\n', &mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        let s = String::from_utf8_lossy(&buf).trim_end().to_owned();
                        if !s.is_empty() && tx.send(ShellMsg::Line(s)).is_err() {
                            break;
                        }
                    }
                }
            }
        })
    }
    let h_out = stdout.map(|o| pump(o, tx.clone()));
    let h_err = stderr.map(|o| pump(o, tx.clone()));
    let cancel_wait = cancel.clone();
    std::thread::spawn(move || {
        let mut cancelled = false;
        let code = loop {
            if cancel_wait.load(Ordering::Relaxed) {
                cancelled = true;
                kill_shell_tree(&mut child);
                break None;
            }
            match child.try_wait() {
                Ok(Some(st)) => break st.code(),
                Ok(None) => std::thread::sleep(Duration::from_millis(12)),
                Err(_) => break None,
            }
        };
        if let Some(h) = h_out {
            let _ = h.join();
        }
        if let Some(h) = h_err {
            let _ = h.join();
        }
        let _ = tx.send(ShellMsg::Done { code, cancelled });
    });
    Ok((rx, cancel))
}

/// 每帧调用：收后台 shell 运行的新输出行（最多留 200 行）、刷新用时；收到 `Done` 就收尾 + toast。
pub fn poll(app: &mut EditorApp, ctx: &egui::Context) {
    let Some(active) = app.plugins.active.as_ref() else {
        return;
    };
    let elapsed = active.t0.elapsed().as_millis();
    let mut msgs: Vec<ShellMsg> = Vec::new();
    let mut disconnected = false;
    loop {
        match active.rx.try_recv() {
            Ok(m) => msgs.push(m),
            Err(TryRecvError::Empty) => break,
            Err(TryRecvError::Disconnected) => {
                disconnected = true;
                break;
            }
        }
    }
    let mut done_info: Option<(Option<i32>, bool)> = None;
    if let Some(log) = app.plugins.last_run.as_mut() {
        for m in msgs {
            match m {
                ShellMsg::Line(l) => {
                    if log.lines.len() < 200 {
                        log.lines.push(l);
                    } else if log.lines.len() == 200 {
                        log.lines.push("…（输出超过 200 行，后面的省略）".to_owned());
                    }
                }
                ShellMsg::Done { code, cancelled } => done_info = Some((code, cancelled)),
            }
        }
        if done_info.is_none() && disconnected {
            log.lines
                .push("（后台线程意外断开，没有收到结束状态）".to_owned());
            done_info = Some((None, false));
        }
        log.ms = elapsed;
        if let Some((code, cancelled)) = done_info {
            log.running = false;
            log.cancelled = cancelled;
            log.code = code;
            log.ok = code == Some(0) && !cancelled;
        }
    }
    if done_info.is_some() {
        app.plugins.active = None;
        let info = app.plugins.last_run.as_ref().map(|l| {
            (
                l.plugin.clone(),
                l.title.clone(),
                l.ms,
                l.lines.len(),
                l.code,
                l.cancelled,
            )
        });
        if let Some((plugin, title, ms, n, code, cancelled)) = info {
            if cancelled {
                app.toast(format!(
                    "插件「{plugin}」→ {title} · 已取消（用时 {ms} ms · {n} 行输出）"
                ));
            } else {
                let tail = match code {
                    Some(c) => format!("退出码 {c}"),
                    None => "没能启动".to_owned(),
                };
                app.toast(format!(
                    "插件「{plugin}」→ {title} · {tail} · {n} 行输出 · {ms} ms（详见底栏「输出」）"
                ));
            }
        }
    } else {
        ctx.request_repaint_after(Duration::from_millis(60));
    }
}

/// 取消正在后台跑的 shell 插件命令（输出页 / 插件管理器里的「⏹ 取消」，或 Esc? 不，只走按钮）。
pub fn cancel_run(app: &mut EditorApp) {
    let c = app.plugins.active.as_ref().map(|a| a.cancel.clone());
    if let Some(c) = c {
        c.store(true, Ordering::Relaxed);
        app.toast("正在取消插件命令…");
    }
}

/// 执行一个插件的某条命令（菜单 / 命令面板 / 管理器里点「执行」都走这里）。
pub fn run_command(app: &mut EditorApp, pi: usize, ci: usize) {
    let Some(p) = app.plugins.plugins.get(pi) else {
        return;
    };
    if !p.ok() {
        app.toast("这个插件清单有错，修好 plugin.toml 再试");
        return;
    }
    if !p.enabled {
        app.toast(format!("插件「{}」还没启用（插件 → 插件管理器…）", p.manifest.name));
        return;
    }
    let Some(def) = p.manifest.commands.get(ci).cloned() else {
        return;
    };
    let pname = p.manifest.name.clone();
    let pid = p.id().to_owned();
    let pdir = p.dir.clone();
    let when = crate::builder::clock_hms();
    match def.kind {
        CommandKind::Builtin => {
            let id = def.cmd.trim().to_owned();
            match crate::cmd::by_id(&id) {
                Some(c) => {
                    app.plugins.last_run = Some(PluginRunLog {
                        when,
                        plugin: pname,
                        plugin_id: pid,
                        title: def.title.clone(),
                        detail: format!("内置命令 {id}"),
                        ok: true,
                        code: None,
                        ms: 0,
                        lines: Vec::new(),
                        running: false,
                        cancelled: false,
                    });
                    // 内建命令自己的 toast / 状态自己会写，这里不覆盖
                    crate::cmd::run(app, c);
                }
                None => {
                    let msg = format!("未知的内置命令「{id}」（plugin.toml 的 [[commands]] cmd 写错了）");
                    app.plugins.last_run = Some(PluginRunLog {
                        when,
                        plugin: pname.clone(),
                        plugin_id: pid,
                        title: def.title.clone(),
                        detail: format!("内置命令 {id}"),
                        ok: false,
                        code: None,
                        ms: 0,
                        lines: vec![msg.clone()],
                        running: false,
                        cancelled: false,
                    });
                    app.toast(format!("插件「{pname}」：{msg}"));
                }
            }
        }
        CommandKind::Shell => {
            // 同一时刻只跑一个 shell 插件命令（输出页只有一段 last_run）
            if let Some(a) = &app.plugins.active {
                let who = app
                    .plugins
                    .last_run
                    .as_ref()
                    .map(|l| format!("「{}」{}", l.plugin, l.title))
                    .unwrap_or_else(|| "上一条命令".to_owned());
                let _ = a;
                app.toast(format!(
                    "已有插件命令在运行：{who} · 等它跑完，或在「输出」页 / 插件管理器里点「⏹ 取消」"
                ));
                return;
            }
            let app_dir = app.app_dir();
            let mut envs: Vec<(String, String)> = vec![(
                "TRIT_APP_DIR".to_owned(),
                app_dir.to_string_lossy().into_owned(),
            )];
            if let Some(k) = &app.kernel {
                envs.push((
                    "TRIT_SCENE_FILE".to_owned(),
                    k.path.to_string_lossy().into_owned(),
                ));
                envs.push((
                    "TRIT_SCENE_SOURCE".to_owned(),
                    k.source.to_string_lossy().into_owned(),
                ));
            }
            // A2：插件的 [[settings]] → TRIT_SET_<ID> 环境变量（+ TRIT_PLUGIN_SETTINGS）
            if let Some(p) = app.plugins.plugins.get(pi) {
                envs.extend(app.plugins.setting_envs(p));
            }
            let detail = shell_cmdline(&def);
            match spawn_shell(&def, &pid, &pdir, &envs) {
                Ok((rx, cancel)) => {
                    app.plugins.last_run = Some(PluginRunLog {
                        when,
                        plugin: pname.clone(),
                        plugin_id: pid,
                        title: def.title.clone(),
                        detail,
                        ok: false,
                        code: None,
                        ms: 0,
                        lines: Vec::new(),
                        running: true,
                        cancelled: false,
                    });
                    app.plugins.active = Some(ActiveRun {
                        plugin_idx: pi,
                        cmd_idx: ci,
                        cancel,
                        rx,
                        t0: Instant::now(),
                    });
                    // 输出页：切到场景工作区的底栏「输出」
                    if app.workspace == Workspace::Scene && app.kernel.is_some() {
                        app.scene.bottom_open = true;
                        app.scene.bottom_tab = 0;
                    }
                    app.toast(format!(
                        "插件「{pname}」→ {} · 运行中…（输出实时写到「输出」页）",
                        def.title
                    ));
                }
                Err(e) => {
                    app.plugins.last_run = Some(PluginRunLog {
                        when,
                        plugin: pname.clone(),
                        plugin_id: pid,
                        title: def.title.clone(),
                        detail,
                        ok: false,
                        code: None,
                        ms: 0,
                        lines: vec![e.clone()],
                        running: false,
                        cancelled: false,
                    });
                    if app.workspace == Workspace::Scene && app.kernel.is_some() {
                        app.scene.bottom_open = true;
                        app.scene.bottom_tab = 0;
                    }
                    app.toast(format!("插件「{pname}」→ {} · {e}", def.title));
                }
            }
        }
    }
}

// ───────────────────────────── 设置 / 场景占用 / 新插件模板 ─────────────────────────────

/// 内核场景里每个组件名被多少个实体使用（插件停用确认 / 体检用）。没有内核场景 → 空表。
pub fn scene_component_usage(app: &EditorApp) -> BTreeMap<String, usize> {
    let mut m: BTreeMap<String, usize> = BTreeMap::new();
    if let Some(k) = &app.kernel {
        for e in k.doc.scene().iter_entities() {
            for (name, _) in e.components() {
                *m.entry(name.to_owned()).or_insert(0) += 1;
            }
        }
    }
    m
}

/// 一个插件的组件模板里，有哪些在场景里被用了：`(组件名, 实体数)`（没用到的组件不列）。
pub fn plugin_component_usage(usage: &BTreeMap<String, usize>, p: &Plugin) -> Vec<(String, usize)> {
    p.manifest
        .components
        .iter()
        .filter_map(|c| usage.get(&c.name).map(|n| (c.name.clone(), *n)))
        .collect()
}

/// 检查一个 shell 命令的 `args` 里有没有引用插件目录里的脚本文件（`.ps1 / .py / .sh / .bat / .cmd / .js / .vbs`），
/// 有而且文件不存在 → 返回那个文件名（体检的「脚本缺失」用）。
pub fn missing_script(p: &Plugin, c: &CommandDef) -> Option<String> {
    let base = if c.cwd.trim().is_empty() {
        p.dir.clone()
    } else {
        let d = p.dir.join(c.cwd.trim());
        if d.is_dir() { d } else { p.dir.clone() }
    };
    for a in &c.args {
        let t = a.trim();
        if t.starts_with('-') || t.contains(' ') {
            continue;
        }
        let lower = t.to_ascii_lowercase();
        let is_script = [".ps1", ".py", ".sh", ".bat", ".cmd", ".js", ".vbs"]
            .iter()
            .any(|ext| lower.ends_with(ext));
        if is_script && !base.join(t).is_file() {
            return Some(t.to_owned());
        }
    }
    None
}

/// 新插件模板的 `plugin.toml` 文本 + `hello.ps1` 文本。
pub fn plugin_template_files(id: &str) -> (String, String) {
    let toml = format!(
        r#"# {id} —— 「＋ 新建插件」自动生成的插件模板
# 改这个文件或 hello.ps1 之后，在插件管理器里点「↻ 重新扫描」生效。
# 字段说明见 50-app/editor-ui/README.md 的插件章节。

id = "{id}"
name = "{id} · 新建插件"
version = "0.1.0"
author = "trit-editor"
description = "自动生成的插件模板：1 条脚本命令 hello + 1 个组件模板 + 1 项设置 greeting。点「▶ 执行」跑 hello.ps1（读 TRIT_SET_GREETING），在场景实体上试试加组件 {id}.demo。"
api = 1
default_enabled = true

[[commands]]
id = "hello"
title = "打个招呼（脚本）"
tip = "拉起 hello.ps1：打印设置项 greeting 和当前场景文件名（TRIT_SCENE_FILE）"
kind = "shell"
program = "powershell"
args = ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "hello.ps1"]

[[components]]
name = "{id}.demo"
summary = "模板生成的示例组件"
default = {{ kind = "int", value = 1 }}

[[settings]]
id = "greeting"
title = "问候语"
summary = "传给 hello.ps1 的环境变量 TRIT_SET_GREETING"
default = {{ kind = "text", value = "你好，插件" }}
"#
    );
    let script = format!(
        r#"# {id} · 自动生成的插件脚本（UTF-8 带 BOM：Windows PowerShell 5.1 也能正确读中文）
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
Write-Output "hello from {id}"
Write-Output ("greeting = " + $env:TRIT_SET_GREETING)
if ($env:TRIT_SCENE_FILE) {{ Write-Output ("scene = " + (Split-Path -Leaf $env:TRIT_SCENE_FILE)) }}
"#
    );
    (toml, script)
}

/// 在插件根目录下按 id 建一个插件目录（`plugin.toml` + 带 BOM 的 `hello.ps1`）。已存在 / id 不合法 → Err。
pub fn write_plugin_template(plugins_dir: &Path, raw_id: &str) -> Result<PathBuf, String> {
    let id = raw_id.trim();
    if id.is_empty() {
        return Err("先填新插件 id（小写字母 / 数字 / - / _，比如 my-kit）".to_owned());
    }
    if !id
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_'))
    {
        return Err(format!("新插件 id「{id}」只能用小写字母 / 数字 / - / _"));
    }
    let dir = plugins_dir.join(id);
    if dir.exists() {
        return Err(format!("plugins/{id}/ 已经存在，换个 id"));
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("建目录失败：{e}"))?;
    let (toml, script) = plugin_template_files(id);
    std::fs::write(dir.join("plugin.toml"), toml).map_err(|e| format!("写 plugin.toml 失败：{e}"))?;
    // hello.ps1 必须带 UTF-8 BOM，Windows PowerShell 5.1 才能正常解析里面的中文
    let mut bytes: Vec<u8> = vec![0xEF, 0xBB, 0xBF];
    bytes.extend_from_slice(script.as_bytes());
    std::fs::write(dir.join("hello.ps1"), bytes).map_err(|e| format!("写 hello.ps1 失败：{e}"))?;
    Ok(dir)
}

/// 管理器工具行的「＋ 新建插件」：生成模板 → 重新扫描 → 选中新插件 → toast。
pub fn create_template(app: &mut EditorApp, raw_id: &str) {
    let id = raw_id.trim().to_owned();
    match write_plugin_template(&app.plugins.dir, &id) {
        Ok(dir) => {
            app.plugins.new_id.clear();
            app.plugins.rescan();
            app.plugins.selected = Some(id.clone());
            app.sync_plugin_comps();
            app.toast(format!(
                "已新建插件模板 plugins/{id}/（plugin.toml + hello.ps1 带 BOM）· 改完点「↻ 重新扫描」"
            ));
            let _ = dir;
        }
        Err(e) => app.toast(e),
    }
}

/// 点插件管理器的「启用 / 停用」时先看场景里有没有用它的组件：
/// 在启用状态、且场景里有实体在用它的组件 → 不立刻停用，挂起确认（`confirm_disable = Some(idx)`）；
/// 否则直接翻转（`confirm_disable` 之前已经挂起 → 这次就是确认后的「仍然停用」）。
pub fn request_toggle(app: &mut EditorApp, idx: usize) {
    let Some(p) = app.plugins.plugins.get(idx) else {
        return;
    };
    let enabled = p.enabled;
    let already = app.plugins.confirm_disable == Some(idx);
    if enabled && !already {
        let usage = scene_component_usage(app);
        let used = plugin_component_usage(&usage, p);
        if !used.is_empty() {
            app.plugins.confirm_disable = Some(idx);
            app.plugins.selected = Some(p.id().to_owned());
            return;
        }
    }
    app.plugins.confirm_disable = None;
    toggle_plugin(app, idx);
}

// ───────────────────────────── 动作（toggle / rescan）─────────────────────────────

/// 重新扫描插件目录 + 同步内核组件 + toast 摘要。
pub fn rescan(app: &mut EditorApp) {
    app.plugins.rescan();
    app.sync_plugin_comps();
    let note = app.plugins.note.clone();
    app.toast(format!("插件：{note}"));
}

/// 翻转某个插件的启用状态（写入 enabled.toml）→ 同步检视器组件 → toast。
pub fn toggle_plugin(app: &mut EditorApp, idx: usize) {
    let Some(p) = app.plugins.plugins.get(idx) else {
        return;
    };
    let name = p.manifest.name.clone();
    let want = !p.enabled;
    let ncmd = p.manifest.commands.len();
    let ncomp = p.manifest.components.len();
    match app.plugins.set_enabled(idx, want) {
        Ok(on) => {
            app.sync_plugin_comps();
            if on {
                app.toast(format!(
                    "已启用插件「{name}」· {ncmd} 条命令 + {ncomp} 个组件生效（已写 enabled.toml）"
                ));
            } else {
                app.toast(format!(
                    "已停用插件「{name}」· {ncmd} 条命令 + {ncomp} 个组件下线（已写 enabled.toml）"
                ));
            }
        }
        Err(e) => app.toast(e),
    }
}

fn open_in_os(dir: &Path) {
    let _ = std::fs::create_dir_all(dir);
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("explorer").arg(dir).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(dir).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
    }
}

// ───────────────────────────── 插件管理器浮层 ─────────────────────────────

enum Act {
    Close,
    Rescan,
    OpenDir,
    Select(String),
    Toggle(usize),
    Run(usize, usize),
    Cancel,
    Create(String),
    SetSetting(String, String, PluginValue),
    ResetSettings(String),
    CancelConfirm,
}

/// 插件管理器（编辑 → 插件管理器… / 插件 → 插件管理器… / Ctrl+K 搜「插件」）。
pub fn show_manager(app: &mut EditorApp, ctx: &egui::Context, theme: &Theme) {
    if !app.plugins.open {
        return;
    }
    // 先把要画的数据拍快照，渲染时只读这些；动作攒到最后统一执行（避免边画边借 app）
    let rows = app.plugins.rows();
    let sel_idx = app.plugins.selected_index();
    let detail = sel_idx.and_then(|i| app.plugins.detail(i));
    let note = app.plugins.note.clone();
    let dir = app.plugins.dir.clone();
    // 停用确认：挂起的是哪个插件 + 它在场景里被占用的组件
    let usage_map = scene_component_usage(app);
    let confirm_idx = app.plugins.confirm_disable;
    let confirm_usage: Vec<(String, usize)> = confirm_idx
        .and_then(|i| app.plugins.plugins.get(i))
        .map(|p| plugin_component_usage(&usage_map, p))
        .unwrap_or_default();

    let screen = ctx.screen_rect();
    let mut act: Option<Act> = None;

    // 1 · 暗罩（点空白关闭）
    egui::Area::new(egui::Id::new("plugins_dim"))
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let resp = ui.allocate_rect(screen, Sense::click());
            ui.painter().rect_filled(
                screen,
                CornerRadius::ZERO,
                Color32::from_rgba_unmultiplied(0, 0, 0, 116),
            );
            if resp.clicked() {
                act = Some(Act::Close);
            }
        });

    let wpx = 900.0f32.min(screen.width() - 40.0);
    let hpx = 620.0f32.min(screen.height() - 48.0);
    let list_h = (hpx - 168.0).max(160.0);

    // 2 · 玻璃面板
    egui::Area::new(egui::Id::new("plugins_panel"))
        .order(egui::Order::Tooltip)
        .anchor(Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .show(ctx, |ui| {
            ui.set_width(wpx);
            ui_kit::glass::glass_show(
                ui,
                theme,
                ui_kit::glass::glass_frame(theme).inner_margin(Margin::same(16)),
                |ui| {
                    ui.set_width(wpx - 32.0);

                    // 标题行
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("插件管理器")
                                .size(13.0)
                                .strong()
                                .color(theme.colors.text_1),
                        );
                        ui.add_space(2.0);
                        ui.label(w::dim(theme, note.clone()));
                        ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                            w::keycap(ui, theme, "esc");
                            ui.label(w::dim(theme, "关闭"));
                        });
                    });
                    ui.add_space(6.0);
                    ui.separator();
                    ui.add_space(6.0);

                    // 工具行
                    ui.horizontal(|ui| {
                        if w::chip(ui, theme, "↻ 重新扫描", false)
                            .on_hover_text(
                                "重新读 assets/plugins/*/plugin.toml：新放进去 / 改过的插件立刻出现",
                            )
                            .clicked()
                        {
                            act = Some(Act::Rescan);
                        }
                        if w::chip(ui, theme, "打开插件目录", false)
                            .on_hover_text(dir.display().to_string())
                            .clicked()
                        {
                            act = Some(Act::OpenDir);
                        }
                        // A3：新建插件模板（id 输入框 + 按钮）
                        ui.add_space(4.0);
                        ui.add(
                            egui::TextEdit::singleline(&mut app.plugins.new_id)
                                .hint_text("新插件 id（如 my-kit）")
                                .desired_width(150.0),
                        );
                        if w::chip(ui, theme, "＋ 新建插件", false)
                            .on_hover_text(
                                "按 id 在 assets/plugins/<id>/ 生成模板：plugin.toml + hello.ps1（带 BOM）\n· 1 条脚本命令 hello · 1 个组件模板 <id>.demo · 1 项设置 greeting",
                            )
                            .clicked()
                        {
                            act = Some(Act::Create(app.plugins.new_id.clone()));
                        }
                        ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(w::dim(theme, "assets/plugins/<id>/plugin.toml"));
                        });
                    });
                    ui.add_space(6.0);
                    ui.separator();
                    ui.add_space(6.0);

                    // 左列表 + 右详情
                    ui.horizontal_top(|ui| {
                        // ── 左：插件列表
                        ui.allocate_ui_with_layout(
                            egui::vec2(292.0, list_h),
                            Layout::top_down(egui::Align::LEFT),
                            |ui| {
                                egui::ScrollArea::vertical()
                                    .id_salt("plugins_list")
                                    .auto_shrink([false, false])
                                    .show(ui, |ui| {
                                        if rows.is_empty() {
                                            w::empty_hint(
                                                ui,
                                                theme,
                                                "还没发现插件",
                                                "每个插件一个子目录，里面放 plugin.toml",
                                            );
                                        }
                                        for r in &rows {
                                            let sel = detail.as_ref().is_some_and(|d| d.idx == r.idx);
                                            let (rect, resp) = ui.allocate_exact_size(
                                                egui::vec2(ui.available_width(), 42.0),
                                                Sense::click(),
                                            );
                                            if sel {
                                                ui.painter().rect_filled(
                                                    rect,
                                                    CornerRadius::same(6),
                                                    Colors::alpha(theme.colors.accent, 36),
                                                );
                                            } else if resp.hovered() {
                                                ui.painter().rect_filled(
                                                    rect,
                                                    CornerRadius::same(6),
                                                    theme.colors.bg_hover,
                                                );
                                            }
                                            let name_col = if r.error.is_some() {
                                                theme.colors.text_3
                                            } else {
                                                theme.colors.text_1
                                            };
                                            ui.painter().text(
                                                rect.left_top() + egui::vec2(10.0, 8.0),
                                                Align2::LEFT_TOP,
                                                &r.name,
                                                FontId::proportional(12.5),
                                                name_col,
                                            );
                                            let sub = if r.version.is_empty() {
                                                format!("{}", r.id)
                                            } else {
                                                format!("{} · v{}", r.id, r.version)
                                            };
                                            ui.painter().text(
                                                rect.left_top() + egui::vec2(10.0, 25.0),
                                                Align2::LEFT_TOP,
                                                sub,
                                                FontId::monospace(10.0),
                                                theme.colors.text_3,
                                            );
                                            let (tag, tag_col) = if r.error.is_some() {
                                                ("错误", theme.colors.err)
                                            } else if r.enabled {
                                                ("已启用", theme.colors.ok)
                                            } else {
                                                ("已停用", theme.colors.text_3)
                                            };
                                            ui.painter().text(
                                                rect.right_center() - egui::vec2(10.0, 0.0),
                                                Align2::RIGHT_CENTER,
                                                tag,
                                                FontId::proportional(10.5),
                                                tag_col,
                                            );
                                            if resp.clicked() {
                                                act = Some(Act::Select(r.id.clone()));
                                            }
                                        }
                                    });
                            },
                        );
                        ui.add_space(10.0);
                        // ── 右：详情
                        ui.allocate_ui_with_layout(
                            egui::vec2(ui.available_width(), list_h),
                            Layout::top_down(egui::Align::LEFT),
                            |ui| {
                                egui::ScrollArea::vertical()
                                    .id_salt("plugins_detail")
                                    .auto_shrink([false, false])
                                    .show(ui, |ui| {
                                        let Some(d) = detail.as_ref() else {
                                            w::empty_hint(
                                                ui,
                                                theme,
                                                "左边选一个插件",
                                                "详情：版本 / 作者 / 描述 / 贡献的命令和组件",
                                            );
                                            return;
                                        };
                                        // 标题 + 状态
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(&d.name)
                                                    .size(14.0)
                                                    .strong()
                                                    .color(theme.colors.text_1),
                                            );
                                            if !d.version.is_empty() {
                                                ui.label(w::dim(theme, format!("v{}", d.version)));
                                            }
                                            ui.add_space(6.0);
                                            if d.error.is_some() {
                                                ui.label(
                                                    RichText::new("无法加载")
                                                        .size(11.0)
                                                        .color(theme.colors.err),
                                                );
                                            } else if d.enabled {
                                                ui.label(
                                                    RichText::new("● 已启用")
                                                        .size(11.0)
                                                        .color(theme.colors.ok),
                                                );
                                            } else {
                                                ui.label(
                                                    RichText::new("○ 已停用")
                                                        .size(11.0)
                                                        .color(theme.colors.text_3),
                                                );
                                            }
                                        });
                                        ui.label(
                                            RichText::new(format!("id: {}", d.id))
                                                .size(10.5)
                                                .monospace()
                                                .color(theme.colors.text_3),
                                        );
                                        ui.label(w::dim(
                                            theme,
                                            format!(
                                                "API {} · 作者 {}",
                                                d.api,
                                                if d.author.trim().is_empty() {
                                                    "（未写）"
                                                } else {
                                                    d.author.as_str()
                                                }
                                            ),
                                        ));
                                        ui.add_space(4.0);
                                        if !d.description.trim().is_empty() {
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(d.description.trim())
                                                        .size(12.0)
                                                        .color(theme.colors.text_2),
                                                )
                                                .wrap(),
                                            );
                                            ui.add_space(4.0);
                                        }
                                        if let Some(e) = &d.error {
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(e)
                                                        .size(11.0)
                                                        .color(theme.colors.err),
                                                )
                                                .wrap(),
                                            );
                                            ui.add_space(4.0);
                                        }
                                        // 开关 + 打开目录
                                        ui.horizontal(|ui| {
                                            let can = d.error.is_none();
                                            let label = if d.enabled {
                                                "● 已启用 · 点击停用"
                                            } else {
                                                "○ 已停用 · 点击启用"
                                            };
                                            let r = ui.add_enabled(
                                                can,
                                                egui::Button::new(
                                                    RichText::new(label).size(11.5).color(
                                                        if d.enabled {
                                                            theme.colors.ok
                                                        } else {
                                                            theme.colors.text_2
                                                        },
                                                    ),
                                                )
                                                .fill(if d.enabled {
                                                    Colors::alpha(theme.colors.ok, 28)
                                                } else {
                                                    theme.colors.bg_raised
                                                })
                                                .corner_radius(CornerRadius::same(6)),
                                            );
                                            if r.on_hover_text(
                                                "启用 / 停用立刻生效并写入 assets/plugins/enabled.toml",
                                            ).clicked()
                                            {
                                                act = Some(Act::Toggle(d.idx));
                                            }
                                            if w::chip(ui, theme, "打开目录", false)
                                                .on_hover_text(d.dir.display().to_string())
                                                .clicked()
                                            {
                                                act = Some(Act::OpenDir);
                                            }
                                        });
                                        // 停用确认：场景里还在用这个插件的组件 → 先列出占用，再让你决定
                                        if confirm_idx == Some(d.idx) && !confirm_usage.is_empty() {
                                            ui.add_space(4.0);
                                            let list = confirm_usage
                                                .iter()
                                                .map(|(n, c)| format!("{n} × {c}"))
                                                .collect::<Vec<_>>()
                                                .join("、");
                                            egui::Frame::new()
                                                .fill(Colors::alpha(theme.colors.warn, 22))
                                                .stroke(egui::Stroke::new(
                                                    1.0_f32,
                                                    Colors::alpha(theme.colors.warn, 120),
                                                ))
                                                .corner_radius(CornerRadius::same(6))
                                                .inner_margin(Margin::same(8))
                                                .show(ui, |ui| {
                                                    ui.set_width(ui.available_width());
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(format!(
                                                                "⚠ 场景里还有实体在用这个插件的组件：{list}"
                                                            ))
                                                            .size(11.5)
                                                            .color(theme.colors.warn),
                                                        )
                                                        .wrap(),
                                                    );
                                                    ui.label(w::dim(
                                                        theme,
                                                        "停用后组件数据仍留在场景里（不删），但检视器不再提供默认值芯片，命令也会从菜单 / Ctrl+K 消失。",
                                                    ));
                                                    ui.horizontal(|ui| {
                                                        if w::chip(ui, theme, "仍然停用", true)
                                                            .clicked()
                                                        {
                                                            act = Some(Act::Toggle(d.idx));
                                                        }
                                                        if w::chip(ui, theme, "取消", false)
                                                            .clicked()
                                                        {
                                                            act = Some(Act::CancelConfirm);
                                                        }
                                                    });
                                                });
                                        }
                                        ui.add_space(8.0);
                                        ui.separator();
                                        ui.add_space(4.0);

                                        // 贡献的命令
                                        ui.label(w::dim(
                                            theme,
                                            format!("贡献 · 命令 {} 条", d.commands.len()),
                                        ));
                                        if d.commands.is_empty() {
                                            ui.label(
                                                RichText::new("（没有命令）")
                                                    .size(11.0)
                                                    .color(theme.colors.text_3),
                                            );
                                        }
                                        for (ci, c) in d.commands.iter().enumerate() {
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new(&c.title)
                                                        .size(12.0)
                                                        .color(theme.colors.text_1),
                                                );
                                                let target = match c.kind {
                                                    CommandKind::Builtin => {
                                                        format!("内置 → {}", c.cmd)
                                                    }
                                                    CommandKind::Shell => {
                                                        shell_cmdline(c)
                                                    }
                                                };
                                                // 命令行太长会把右边的「▶ 执行」挤出去：截到 ~40 字，完整内容进悬停提示
                                                let target_short = if target.chars().count() > 40 {
                                                    format!(
                                                        "{}…",
                                                        target.chars().take(39).collect::<String>()
                                                    )
                                                } else {
                                                    target.clone()
                                                };
                                                ui.label(
                                                    RichText::new(format!(
                                                        "[{}] {}",
                                                        c.kind.label(),
                                                        target_short
                                                    ))
                                                    .size(10.5)
                                                    .monospace()
                                                    .color(theme.colors.text_3),
                                                )
                                                .on_hover_text(format!(
                                                    "[{}] {}",
                                                    c.kind.label(),
                                                    target
                                                ));
                                                ui.with_layout(
                                                    Layout::right_to_left(egui::Align::Center),
                                                    |ui| {
                                                        if app.plugins.is_running(d.idx, ci) {
                                                            // A1：这条命令正在后台跑 → 显示取消
                                                            if w::chip(ui, theme, "⏹ 取消", false)
                                                                .on_hover_text(
                                                                    "杀掉这个插件命令的子进程（已输出的内容保留在「输出」页）",
                                                                )
                                                                .clicked()
                                                            {
                                                                act = Some(Act::Cancel);
                                                            }
                                                            return;
                                                        }
                                                        let can = d.error.is_none() && d.enabled;
                                                        let r = ui.add_enabled(
                                                            can,
                                                            egui::Button::new(
                                                                RichText::new("▶ 执行")
                                                                    .size(11.0)
                                                                    .color(
                                                                        theme.colors.accent,
                                                                    ),
                                                            )
                                                            .frame(false),
                                                        );
                                                        let r = if can {
                                                            r.on_hover_text(&c.tip)
                                                        } else {
                                                            r.on_disabled_hover_text(
                                                                "先启用插件才能执行",
                                                            )
                                                        };
                                                        if r.clicked() {
                                                            act = Some(Act::Run(d.idx, ci));
                                                        }
                                                    },
                                                );
                                            });
                                            if !c.tip.trim().is_empty() {
                                                ui.label(
                                                    RichText::new(format!("    {}", c.tip.trim()))
                                                        .size(10.5)
                                                        .color(theme.colors.text_3),
                                                );
                                            }
                                        }
                                        ui.add_space(6.0);

                                        // 贡献的组件
                                        ui.label(w::dim(
                                            theme,
                                            format!("贡献 · 组件 {} 个", d.components.len()),
                                        ));
                                        if d.components.is_empty() {
                                            ui.label(
                                                RichText::new("（没有组件）")
                                                    .size(11.0)
                                                    .color(theme.colors.text_3),
                                            );
                                        }
                                        for c in &d.components {
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new(&c.name)
                                                        .size(11.5)
                                                        .monospace()
                                                        .color(theme.colors.text_1),
                                                );
                                                ui.label(
                                                    RichText::new(format!(
                                                        "默认 {}",
                                                        c.default.summary()
                                                    ))
                                                    .size(10.5)
                                                    .monospace()
                                                    .color(theme.colors.accent),
                                                );
                                                if !c.summary.trim().is_empty() {
                                                    ui.label(w::dim(theme, c.summary.clone()));
                                                }
                                            });
                                        }
                                        // A2：插件设置（[[settings]]）—— 直接在这里改，改完立刻写 settings.toml
                                        if !d.settings.is_empty() {
                                            ui.add_space(6.0);
                                            ui.horizontal(|ui| {
                                                ui.label(w::dim(
                                                    theme,
                                                    format!(
                                                        "设置 · {} 项（存 settings.toml · 传给脚本 TRIT_SET_<ID>）",
                                                        d.settings.len()
                                                    ),
                                                ));
                                                ui.with_layout(
                                                    Layout::right_to_left(egui::Align::Center),
                                                    |ui| {
                                                        if w::chip(ui, theme, "↺ 恢复默认", false)
                                                            .on_hover_text(
                                                                "把这个插件的设置全部恢复成 plugin.toml 里的 default",
                                                            )
                                                            .clicked()
                                                        {
                                                            act = Some(Act::ResetSettings(
                                                                d.id.clone(),
                                                            ));
                                                        }
                                                    },
                                                );
                                            });
                                            for (si, s) in d.settings.iter().enumerate() {
                                                let mut v = d
                                                    .values
                                                    .get(si)
                                                    .cloned()
                                                    .unwrap_or_else(|| s.default.clone());
                                                ui.horizontal(|ui| {
                                                    let label = if s.title.trim().is_empty() {
                                                        s.id.as_str()
                                                    } else {
                                                        s.title.as_str()
                                                    };
                                                    ui.label(
                                                        RichText::new(label)
                                                            .size(11.5)
                                                            .color(theme.colors.text_1),
                                                    );
                                                    let mut changed = false;
                                                    match &mut v {
                                                        PluginValue::Int(x) => {
                                                            changed = ui
                                                                .add(
                                                                    egui::DragValue::new(x)
                                                                        .speed(1.0),
                                                                )
                                                                .changed();
                                                        }
                                                        PluginValue::Float(x) => {
                                                            changed = ui
                                                                .add(
                                                                    egui::DragValue::new(x)
                                                                        .speed(0.05),
                                                                )
                                                                .changed();
                                                        }
                                                        PluginValue::Bool(x) => {
                                                            changed =
                                                                ui.checkbox(x, "").changed();
                                                        }
                                                        PluginValue::Text(x) => {
                                                            changed = ui
                                                                .add(
                                                                    egui::TextEdit::singleline(x)
                                                                        .desired_width(150.0),
                                                                )
                                                                .changed();
                                                        }
                                                        PluginValue::Vec3(_) => {
                                                            ui.label(w::dim(theme, v.summary()));
                                                        }
                                                    }
                                                    if changed {
                                                        act = Some(Act::SetSetting(
                                                            d.id.clone(),
                                                            s.id.clone(),
                                                            v.clone(),
                                                        ));
                                                    }
                                                    ui.label(
                                                        RichText::new(format!("TRIT_SET_{}", env_key(&s.id)))
                                                            .size(10.0)
                                                            .monospace()
                                                            .color(theme.colors.text_3),
                                                    );
                                                    if !s.summary.trim().is_empty() {
                                                        ui.label(w::dim(theme, s.summary.clone()));
                                                    }
                                                });
                                            }
                                        }
                                        ui.add_space(8.0);
                                        ui.label(
                                            RichText::new(format!("目录 {}", d.dir.display()))
                                                .size(10.0)
                                                .monospace()
                                                .color(theme.colors.text_3),
                                        );
                                    });
                            },
                        );
                    });

                    ui.add_space(4.0);
                    ui.separator();
                    ui.label(w::dim(
                        theme,
                        "启用插件后：命令进顶栏「插件」菜单和 Ctrl+K · 组件进检视器「＋ 加组件」",
                    ));
                },
            );
        });

    // 3 · 执行攒下来的动作
    if let Some(a) = act {
        match a {
            Act::Close => app.plugins.open = false,
            Act::Rescan => rescan(app),
            Act::OpenDir => open_in_os(&dir),
            Act::Select(id) => {
                app.plugins.confirm_disable = None;
                app.plugins.selected = Some(id);
            }
            Act::Toggle(i) => request_toggle(app, i),
            Act::Run(pi, ci) => run_command(app, pi, ci),
            Act::Cancel => cancel_run(app),
            Act::Create(raw) => create_template(app, &raw),
            Act::SetSetting(pid, sid, val) => {
                let def = app
                    .plugins
                    .plugins
                    .iter()
                    .find(|p| p.id() == pid)
                    .and_then(|p| p.manifest.settings.iter().find(|s| s.id == sid))
                    .cloned();
                if let Some(def) = def {
                    if let Err(e) = app.plugins.set_setting(&pid, &def, val) {
                        app.toast(e);
                    }
                }
            }
            Act::ResetSettings(pid) => {
                app.plugins.reset_settings(&pid);
                let name = app
                    .plugins
                    .plugins
                    .iter()
                    .find(|p| p.id() == pid)
                    .map(|p| p.manifest.name.clone())
                    .unwrap_or_else(|| pid.clone());
                app.toast(format!("已把「{name}」的设置恢复成 plugin.toml 默认值（已写 settings.toml）"));
            }
            Act::CancelConfirm => app.plugins.confirm_disable = None,
        }
    }
}

// ───────────────────────────── 单测 ─────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn tmp_root(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "trit-plugins-test-{}-{}-{:?}",
            tag,
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn write_plugin(root: &Path, dir: &str, manifest: &str) {
        let p = root.join("assets").join("plugins").join(dir);
        fs::create_dir_all(&p).unwrap();
        fs::write(p.join("plugin.toml"), manifest).unwrap();
    }

    #[test]
    fn scan_validate_enable_state_and_components() {
        let root = tmp_root("scan");
        write_plugin(
            &root,
            "alpha",
            r#"
id = "alpha"
name = "Alpha 工具"
version = "0.2.0"
author = "trit"
description = "示例插件"
api = 1
default_enabled = true

[[commands]]
id = "build-it"
title = "构建（插件转发）"
kind = "builtin"
cmd = "build"

[[commands]]
id = "say"
title = "打个招呼"
kind = "shell"
program = "cmd"
args = ["/C", "echo hello-from-alpha"]

[[components]]
name = "health.max"
summary = "最大生命值"
default = { kind = "int", value = 100 }

[[components]]
name = "spawn.tag"
summary = "生成物标签"
default = { kind = "text", value = "enemy" }
"#,
        );
        write_plugin(
            &root,
            "beta",
            r#"
id = "beta"
name = "Beta 组件包"
default_enabled = false

[[components]]
name = "pickup.value"
default = { kind = "int", value = 10 }
"#,
        );
        write_plugin(&root, "broken", "this is not = [valid toml");
        write_plugin(
            &root,
            "badapi",
            r#"
id = "badapi"
name = "旧 API"
api = 99
"#,
        );
        write_plugin(
            &root,
            "badcmd",
            r#"
id = "badcmd"
name = "坏命令"
[[commands]]
id = "x"
title = "坏"
kind = "builtin"
cmd = "no.such.command"
"#,
        );

        let mut reg = PluginRegistry::at(&root);
        assert_eq!(reg.plugins.len(), 5, "5 个子目录都该被列出来");
        let by = |id: &str| reg.plugins.iter().find(|p| p.id() == id).unwrap().clone();

        assert!(by("alpha").ok() && by("alpha").enabled);
        assert!(by("beta").ok() && !by("beta").enabled);
        assert!(by("broken").error.as_deref().unwrap_or("").contains("解析失败"));
        assert!(by("badapi").error.as_deref().unwrap_or("").contains("API 版本"));
        assert!(by("badcmd").error.as_deref().unwrap_or("").contains("未知的内置命令"));
        assert!(!by("broken").enabled && !by("badapi").enabled && !by("badcmd").enabled);

        // 组件默认值：只来自启用插件（alpha）
        let comps = reg.kernel_comps();
        assert_eq!(comps.len(), 2);
        assert_eq!(comps[0].0, "health.max");
        assert_eq!(comps[0].1, ComponentValue::Int(100));
        assert_eq!(comps[1].1, ComponentValue::Text("enemy".to_owned()));
        assert!(reg.component_def("pickup.value").is_none());
        assert_eq!(
            reg.component_def("health.max").unwrap().default,
            PluginValue::Int(100)
        );

        // 命令表：只有 alpha 的两条
        let cmds = reg.enabled_command_list();
        assert_eq!(cmds.len(), 2);
        assert_eq!(cmds[0].2, "构建（插件转发）");
        assert_eq!(reg.find_command("alpha", "say"), Some((0, 1)));

        // 启用 beta → 落盘；重开注册表仍记得
        let bi = reg.plugins.iter().position(|p| p.id() == "beta").unwrap();
        assert_eq!(reg.set_enabled(bi, true), Ok(true));
        assert_eq!(reg.kernel_comps().len(), 3);
        assert!(reg.state_path.is_file());
        let reg2 = PluginRegistry::at(&root);
        let beta2 = reg2.plugins.iter().find(|p| p.id() == "beta").unwrap();
        assert!(beta2.enabled, "enabled.toml 应记住 beta 已启用");

        // 有错的插件拒绝启用
        let bad_i = reg.plugins.iter().position(|p| p.id() == "badcmd").unwrap();
        assert!(reg.set_enabled(bad_i, true).is_err());
        assert!(!reg.plugins[bad_i].enabled);

        // 再停用 beta → 组件回到 2 个
        assert_eq!(reg.set_enabled(bi, false), Ok(false));
        assert_eq!(reg.kernel_comps().len(), 2);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn plugin_value_converts_to_component_value() {
        assert_eq!(PluginValue::Int(-3).to_component(), Some(ComponentValue::Int(-3)));
        assert_eq!(
            PluginValue::Float(1.5).to_component(),
            Some(ComponentValue::Float(1.5))
        );
        assert_eq!(PluginValue::Float(f64::INFINITY).to_component(), None);
        assert_eq!(PluginValue::Bool(true).to_component(), Some(ComponentValue::Bool(true)));
        assert_eq!(
            PluginValue::Text("x".into()).to_component(),
            Some(ComponentValue::Text("x".into()))
        );
        assert_eq!(
            PluginValue::Vec3(vec![1, 2, 3]).to_component(),
            Some(ComponentValue::Vec3i([1, 2, 3]))
        );
        assert_eq!(PluginValue::Vec3(vec![1, 2]).to_component(), None);
        assert_eq!(PluginValue::default(), PluginValue::Int(1));
        assert_eq!(PluginValue::Vec3(vec![1, 2, 3]).summary(), "vec3i(1,2,3)");
    }

    #[test]
    fn shell_plugin_runs_and_captures_output() {
        let root = tmp_root("shell");
        let pdir = root.join("assets").join("plugins").join("echoer");
        fs::create_dir_all(&pdir).unwrap();
        #[cfg(target_os = "windows")]
        let def = CommandDef {
            id: "say".into(),
            title: "echo".into(),
            tip: String::new(),
            kind: CommandKind::Shell,
            cmd: String::new(),
            program: "cmd".into(),
            args: vec!["/C".into(), "echo hello-plugin-output".into()],
            cwd: String::new(),
        };
        #[cfg(not(target_os = "windows"))]
        let def = CommandDef {
            id: "say".into(),
            title: "echo".into(),
            tip: String::new(),
            kind: CommandKind::Shell,
            cmd: String::new(),
            program: "sh".into(),
            args: vec!["-c".into(), "echo hello-plugin-output".into()],
            cwd: String::new(),
        };
        let envs = vec![("TRIT_APP_DIR".to_owned(), root.to_string_lossy().into_owned())];
        let (ok, code, _ms, lines) = exec_shell(&def, "echoer", &pdir, &envs);
        assert!(ok, "echo 脚本该成功：{lines:?}");
        assert_eq!(code, Some(0));
        assert!(lines.iter().any(|l| l.contains("hello-plugin-output")), "{lines:?}");
        assert_eq!(shell_cmdline(&def).split_whitespace().next(), Some(def.program.as_str()));

        // 启动不存在的程序 → 不 panic，返回失败 + 一行错误
        let mut bad = def.clone();
        bad.program = "definitely-not-a-real-program-xyz".into();
        let (ok, code, _, lines) = exec_shell(&bad, "echoer", &pdir, &envs);
        assert!(!ok && code.is_none() && lines.len() == 1, "{lines:?}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn builtin_command_ids_resolve() {
        // Cmd 没 derive Debug，用 == 断言
        assert!(crate::cmd::by_id("build") == Some(crate::cmd::Cmd::Build));
        assert!(crate::cmd::by_id("scene.run") == Some(crate::cmd::Cmd::SceneRun));
        assert!(crate::cmd::by_id("edit.plugins") == Some(crate::cmd::Cmd::EditPlugins));
        assert!(crate::cmd::by_id("  build  ") == Some(crate::cmd::Cmd::Build));
        assert!(crate::cmd::by_id("no.such").is_none());
        assert!(crate::cmd::by_id("").is_none());
    }

    #[test]
    fn validate_rejects_bad_manifests() {
        let base = || Manifest {
            id: "x".into(),
            name: "X".into(),
            version: String::new(),
            author: String::new(),
            description: String::new(),
            api: 1,
            default_enabled: true,
            commands: vec![],
            components: vec![],
            settings: vec![],
        };
        assert!(validate(&base()).is_none());
        let mut m = base();
        m.id = "Bad Id".into();
        assert!(validate(&m).unwrap().contains("id"));
        let mut m = base();
        m.components.push(ComponentDef {
            name: "Upper".into(),
            summary: String::new(),
            default: PluginValue::Int(1),
        });
        assert!(validate(&m).unwrap().contains("不合法"));
        let mut m = base();
        m.commands.push(CommandDef {
            id: "a".into(),
            title: "A".into(),
            tip: String::new(),
            kind: CommandKind::Builtin,
            cmd: "build".into(),
            program: String::new(),
            args: vec![],
            cwd: String::new(),
        });
        m.commands.push(CommandDef {
            id: "a".into(),
            title: "A2".into(),
            tip: String::new(),
            kind: CommandKind::Shell,
            cmd: String::new(),
            program: String::new(),
            args: vec![],
            cwd: String::new(),
        });
        let e = validate(&m).unwrap();
        assert!(e.contains("重复") && e.contains("program"), "{e}");

        // 设置校验：大写 id / 缺 title / vec3 默认值 / 重复 id 全被拒
        let mut m = base();
        m.settings.push(SettingDef {
            id: "Bad Id".into(),
            title: "x".into(),
            summary: String::new(),
            default: PluginValue::Int(1),
        });
        assert!(validate(&m).unwrap().contains("设置 id"), "{}", validate(&m).unwrap());
        let mut m = base();
        m.settings.push(SettingDef {
            id: "top_n".into(),
            title: String::new(),
            summary: String::new(),
            default: PluginValue::Int(6),
        });
        assert!(validate(&m).unwrap().contains("缺 title"));
        let mut m = base();
        m.settings.push(SettingDef {
            id: "v".into(),
            title: "V".into(),
            summary: String::new(),
            default: PluginValue::Vec3(vec![1, 2, 3]),
        });
        assert!(validate(&m).unwrap().contains("不能是 vec3"));
        let mut m = base();
        for _ in 0..2 {
            m.settings.push(SettingDef {
                id: "top_n".into(),
                title: "N".into(),
                summary: String::new(),
                default: PluginValue::Int(6),
            });
        }
        assert!(validate(&m).unwrap().contains("设置「top_n」重复"));
    }

    #[test]
    fn settings_persist_in_env_and_reset() {
        let root = tmp_root("settings");
        write_plugin(
            &root,
            "cfg",
            r#"
id = "cfg"
name = "配置演示"
[[commands]]
id = "say"
title = "say"
kind = "shell"
program = "cmd"
args = ["/C", "echo hi"]

[[settings]]
id = "top_n"
title = "Top N"
summary = "列前几"
default = { kind = "int", value = 6 }

[[settings]]
id = "ratio"
title = "比例"
default = { kind = "float", value = 1.5 }

[[settings]]
id = "loud"
title = "大声"
default = { kind = "bool", value = false }

[[settings]]
id = "greeting"
title = "问候"
default = { kind = "text", value = "你好" }
"#,
        );
        let mut reg = PluginRegistry::at(&root);
        let p = reg.plugins.iter().find(|p| p.id() == "cfg").unwrap().clone();
        assert!(p.ok(), "{:?}", p.error);
        assert_eq!(p.manifest.settings.len(), 4);

        // 默认值 + 环境变量
        let envs = |r: &PluginRegistry| -> BTreeMap<String, String> {
            r.setting_envs(r.plugins.iter().find(|p| p.id() == "cfg").unwrap())
                .into_iter()
                .collect()
        };
        let e = envs(&reg);
        assert_eq!(e.get("TRIT_SET_TOP_N").map(String::as_str), Some("6"));
        assert_eq!(e.get("TRIT_SET_RATIO").map(String::as_str), Some("1.5"));
        assert_eq!(e.get("TRIT_SET_LOUD").map(String::as_str), Some("false"));
        assert_eq!(e.get("TRIT_SET_GREETING").map(String::as_str), Some("你好"));
        assert!(e.get("TRIT_PLUGIN_SETTINGS").is_some_and(|s| s.ends_with("settings.toml")));

        // 改值 → 写 settings.toml → 重开还在；类型不符被拒
        let def_n = p.manifest.settings[0].clone();
        let def_g = p.manifest.settings[3].clone();
        assert!(reg.set_setting("cfg", &def_n, PluginValue::Text("x".into())).is_err());
        reg.set_setting("cfg", &def_n, PluginValue::Int(3)).unwrap();
        reg.set_setting("cfg", &def_g, PluginValue::Text("hello".into())).unwrap();
        assert!(reg.settings_path.is_file());
        let reg2 = PluginRegistry::at(&root);
        let e = envs(&reg2);
        assert_eq!(e.get("TRIT_SET_TOP_N").map(String::as_str), Some("3"));
        assert_eq!(e.get("TRIT_SET_GREETING").map(String::as_str), Some("hello"));
        let d = reg2.detail(0).unwrap();
        assert_eq!(d.values[0], PluginValue::Int(3));

        // 恢复默认 → settings.toml 里条目没了
        let mut reg3 = reg2;
        reg3.reset_settings("cfg");
        let e = envs(&reg3);
        assert_eq!(e.get("TRIT_SET_TOP_N").map(String::as_str), Some("6"));
        assert_eq!(e.get("TRIT_SET_GREETING").map(String::as_str), Some("你好"));
        let _ = fs::remove_dir_all(&root);
    }

    /// 在 channel 里等到 Done（超时返回 None），返回 (前面的行, Done)。
    fn collect_run(rx: &Receiver<ShellMsg>, timeout: Duration) -> Option<(Vec<String>, Option<i32>, bool)> {
        let t0 = Instant::now();
        let mut lines = Vec::new();
        while t0.elapsed() < timeout {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(ShellMsg::Line(l)) => lines.push(l),
                Ok(ShellMsg::Done { code, cancelled }) => return Some((lines, code, cancelled)),
                Err(_) => {}
            }
        }
        None
    }

    #[test]
    fn async_shell_streams_lines_and_supports_cancel() {
        let root = tmp_root("async");
        let pdir = root.join("assets").join("plugins").join("echoer");
        fs::create_dir_all(&pdir).unwrap();
        let envs: Vec<(String, String)> = vec![];

        // 1 · 普通命令：后台跑完 → 逐行 + Done{code 0}
        #[cfg(target_os = "windows")]
        let (ok_def, cancel_def) = (
            CommandDef {
                id: "ok".into(),
                title: "ok".into(),
                tip: String::new(),
                kind: CommandKind::Shell,
                cmd: String::new(),
                program: "cmd".into(),
                args: vec!["/C".into(), "echo line-one& echo line-two".into()],
                cwd: String::new(),
            },
            CommandDef {
                id: "slow".into(),
                title: "slow".into(),
                tip: String::new(),
                kind: CommandKind::Shell,
                cmd: String::new(),
                program: "cmd".into(),
                args: vec!["/C".into(), "echo started& ping -n 30 127.0.0.1 > nul& echo finished".into()],
                cwd: String::new(),
            },
        );
        #[cfg(not(target_os = "windows"))]
        let (ok_def, cancel_def) = (
            CommandDef {
                id: "ok".into(),
                title: "ok".into(),
                tip: String::new(),
                kind: CommandKind::Shell,
                cmd: String::new(),
                program: "sh".into(),
                args: vec!["-c".into(), "echo line-one; echo line-two".into()],
                cwd: String::new(),
            },
            CommandDef {
                id: "slow".into(),
                title: "slow".into(),
                tip: String::new(),
                kind: CommandKind::Shell,
                cmd: String::new(),
                program: "sh".into(),
                args: vec!["-c".into(), "echo started; sleep 30; echo finished".into()],
                cwd: String::new(),
            },
        );
        let (rx, _cancel) = spawn_shell(&ok_def, "echoer", &pdir, &envs).unwrap();
        let (lines, code, cancelled) = collect_run(&rx, Duration::from_secs(10)).expect("该跑完");
        assert_eq!(code, Some(0));
        assert!(!cancelled);
        assert!(lines.iter().any(|l| l.contains("line-one")), "{lines:?}");
        assert!(lines.iter().any(|l| l.contains("line-two")), "{lines:?}");

        // 2 · 长命令：先收到 started，再点取消 → Done{cancelled: true, code: None}，很快收尾
        let (rx, cancel) = spawn_shell(&cancel_def, "echoer", &pdir, &envs).unwrap();
        let first = rx.recv_timeout(Duration::from_secs(5)).expect("该先吐一行");
        let saw_started = match &first {
            ShellMsg::Line(l) => l.contains("started"),
            ShellMsg::Done { .. } => false,
        };
        assert!(saw_started, "第一行该是 started");
        assert!(!cancel.load(Ordering::Relaxed));
        cancel.store(true, Ordering::Relaxed);
        let t0 = Instant::now();
        let mut cancelled = false;
        let mut code = Some(-1);
        while t0.elapsed() < Duration::from_secs(6) {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(ShellMsg::Done { code: c, cancelled: cx }) => {
                    cancelled = cx;
                    code = c;
                    break;
                }
                Ok(_) => {}
                Err(_) => {}
            }
        }
        assert!(cancelled, "取消后 Done 该带 cancelled = true");
        assert_eq!(code, None);
        assert!(t0.elapsed() < Duration::from_secs(6));

        // 3 · 启动不存在的程序 → Err（不 panic）
        let mut bad = ok_def.clone();
        bad.program = "definitely-not-a-real-program-xyz".into();
        assert!(spawn_shell(&bad, "echoer", &pdir, &envs).is_err());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn new_plugin_template_loads_and_runs() {
        let root = tmp_root("template");
        let pdir = root.join("assets").join("plugins");
        fs::create_dir_all(&pdir).unwrap();
        // 非法 id / 重复创建
        assert!(write_plugin_template(&pdir, "Bad Id").is_err());
        assert!(write_plugin_template(&pdir, "").is_err());
        let dir = write_plugin_template(&pdir, "my-kit").unwrap();
        assert!(write_plugin_template(&pdir, "my-kit").is_err(), "重名该被拒");
        // hello.ps1 必须带 UTF-8 BOM（PS 5.1 才能正常读中文）
        let b = fs::read(dir.join("hello.ps1")).unwrap();
        assert_eq!(&b[..3], &[0xEF, 0xBB, 0xBF], "hello.ps1 缺 UTF-8 BOM");

        let reg = PluginRegistry::at(&root);
        let p = reg.plugins.iter().find(|p| p.id() == "my-kit").expect("模板插件该被扫到").clone();
        assert!(p.ok(), "{:?}", p.error);
        assert!(p.enabled);
        assert_eq!(p.manifest.commands.len(), 1);
        assert_eq!(p.manifest.components.len(), 1);
        assert_eq!(p.manifest.components[0].name, "my-kit.demo");
        assert_eq!(p.manifest.settings.len(), 1);
        assert_eq!(p.manifest.settings[0].id, "greeting");
        assert_eq!(
            reg.setting_value("my-kit", &p.manifest.settings[0]),
            PluginValue::Text("你好，插件".into())
        );
        assert!(missing_script(&p, &p.manifest.commands[0]).is_none(), "hello.ps1 存在");

        // 用设置环境变量真跑 hello.ps1（带 BOM 的中文输出该解出来）
        let envs: Vec<(String, String)> = reg.setting_envs(&p);
        if cfg!(target_os = "windows") {
            let (ok, code, _ms, lines) =
                exec_shell(&p.manifest.commands[0], "my-kit", &p.dir, &envs);
            assert!(ok && code == Some(0), "{lines:?}");
            assert!(lines.iter().any(|l| l.contains("hello from my-kit")), "{lines:?}");
            assert!(lines.iter().any(|l| l.contains("greeting = 你好，插件")), "{lines:?}");
        }

        // 脚本被删 → 体检能报出来
        fs::remove_file(dir.join("hello.ps1")).unwrap();
        assert_eq!(
            missing_script(&p, &p.manifest.commands[0]).as_deref(),
            Some("hello.ps1")
        );
        let _ = fs::remove_dir_all(&root);
    }
}