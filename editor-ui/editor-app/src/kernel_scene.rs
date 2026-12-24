//! 场景工作区 · 真实内核模式（r13 完整界面 + trit-editor / trit-scene 后端）。
//!
//! 当 `assets/scenes/crystal_slice.scene` 能打开时，场景工作区直接读写内核
//! `SceneDocument`（工作副本）：左栏是真实实体层级、右栏是真实 Transform 与组件、
//! 中央 3D 视口按 `world_transform` + `render.half_mm` 绘制真实 20 个实体。
//! 其余两个工作区（特效 / 动画）仍走 editor-core 原型数据，后续逐个接内核。
use eframe::egui::{
    self, pos2, vec2, Align, Align2, Button, Color32, CornerRadius, DragValue, FontId, Layout,
    Pos2, Rect, RichText, Sense, Stroke, TextEdit,
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use trit_editor::{SceneCommandOutcome, SceneDocument, SceneEditCommand};
use trit_scene::{
    ComponentValue, EntityId, Prefab, PrefabEntity, Scene, Transform, Q16_ONE, Q30_ONE,
};
use ui_kit::theme::{Colors, Theme};
use ui_kit::widgets as w;
/// 暖铜强调色（选中 / gizmo），与 ui-kit 默认主题 accent 一致。
const ACCENT: Color32 = Color32::from_rgb(0xE5, 0x94, 0x3F);
/// 轨道相机（世界毫米；yaw/pitch 单位度，pitch 为负表示镜头在上方俯视）。
#[derive(Clone, Copy, Debug)]
pub struct OrbitCam {
    pub target: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub dist: f32,
}
impl Default for OrbitCam {
    fn default() -> Self {
        Self {
            target: [0.0, 900.0, 0.0],
            yaw: 36.0,
            pitch: -16.0,
            dist: 60_000.0,
        }
    }
}
impl OrbitCam {
    fn basis(&self) -> ([f32; 3], [f32; 3], [f32; 3]) {
        let (sy, cy) = self.yaw.to_radians().sin_cos();
        let (sp, cp) = self.pitch.to_radians().sin_cos();
        let right = [cy, 0.0, -sy];
        let up = [-sp * sy, cp, -sp * cy];
        let forward = [cp * sy, sp, cp * cy];
        (right, up, forward)
    }
    /// 第 67 轮 · 主界面统一平移：按屏幕像素位移把视点沿相机右 / 上方向挪动（无边界）。
    /// 拖动时画面内容跟着鼠标走：往右拖 = 目标左移，往下拖 = 目标上移。
    pub fn pan_px(&mut self, dx: f32, dy: f32, rect: Rect) {
        let (right, up, _) = self.basis();
        // 透视半高 = tan(30°)·dist；一个屏幕像素对应的世界长度
        let upp = self.dist * 1.154_700_6 / rect.height().max(1.0);
        for k in 0..3 {
            self.target[k] -= right[k] * dx * upp;
            self.target[k] += up[k] * dy * upp;
        }
        if !self.target.iter().all(|v| v.is_finite()) {
            self.target = OrbitCam::default().target;
        }
    }
    /// 第 67 轮 · 主界面统一滚轮缩放：指数缩放、宽范围（0.12 m – 2500 m），不紧夹。
    pub fn wheel_zoom(&mut self, scroll_y: f32) {
        self.dist = crate::viewport_nav::wheel_dist(self.dist, scroll_y, 120.0, 2_500_000.0);
    }
    fn eye(&self) -> [f32; 3] {
        let (_, _, f) = self.basis();
        [
            self.target[0] - f[0] * self.dist,
            self.target[1] - f[1] * self.dist,
            self.target[2] - f[2] * self.dist,
        ]
    }
    fn project(&self, p: [f32; 3], rect: Rect) -> Option<(Pos2, f32)> {
        let (right, up, forward) = self.basis();
        let eye = self.eye();
        let rel = [p[0] - eye[0], p[1] - eye[1], p[2] - eye[2]];
        let depth = rel[0] * forward[0] + rel[1] * forward[1] + rel[2] * forward[2];
        if !depth.is_finite() || depth <= 40.0 {
            return None;
        }
        let aspect = (rect.width() / rect.height().max(1.0)).max(0.1);
        let half_h = depth * 0.577_350_3;
        let x_cam = rel[0] * right[0] + rel[1] * right[1] + rel[2] * right[2];
        let y_cam = rel[0] * up[0] + rel[1] * up[1] + rel[2] * up[2];
        let ndc_x = x_cam / (half_h * aspect);
        let ndc_y = y_cam / half_h;
        Some((
            pos2(
                rect.center().x + ndc_x * rect.width() * 0.5,
                rect.center().y - ndc_y * rect.height() * 0.5,
            ),
            depth,
        ))
    }
}
/// 视口 Gizmo 工具模式：移动 / 旋转 / 缩放（视口右上角工具条切）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GizmoMode {
    Move,
    Rotate,
    Scale,
}
/// Gizmo 拖拽里的一个实体：起始局部 Transform + 父世界线性逆矩阵（世界位移 → 父空间）+ 父世界旋转（局部旋转写回）。
#[derive(Clone)]
struct GizmoItem {
    id: EntityId,
    start_tr: Transform,
    parent_inv: [[f32; 3]; 3],
    /// 父实体世界旋转（四元数 [x, y, z, w]，无父 = 单位）。
    parent_rot: [f32; 4],
    /// 拖拽开始时实体的世界原点 mm（多选整组旋转绕锚点转时算位移用）。
    start_world_pos: [f32; 3],
}
/// 拖拽中的 Gizmo 轴（单选 = 1 项，多选 = 整组各自一项，同一事务）。
#[derive(Clone)]
struct GizmoDrag {
    items: Vec<GizmoItem>,
    axis: usize,
    mode: GizmoMode,
    start_mouse: Pos2,
    /// 移动：轴的屏幕方向；旋转：按下点处旋转环的切线方向。
    dir: egui::Vec2,
    /// 移动：每像素对应多少 mm。
    mm_per_px: f32,
    /// 旋转：世界空间旋转轴（局部模式 = 主选中的世界旋转后的轴）。
    axis_world: [f32; 3],
    /// 旋转：环在屏幕上的平均半径（px），拖切线的像素距离 ÷ 它 ≈ 弧度。
    ring_px: f32,
    /// 缩放：按下点到锚点的屏幕距离（px）。
    start_dist_px: f32,
    /// 锚点屏幕坐标（缩放时算当前到锚点距离）。
    origin_px: Pos2,
    /// 旋转：整组旋转中心（世界 mm）。
    pivot_world: [f32; 3],
    /// 这次拖拽是否吸附（开始拖时工具条吸附开关 或 按住 Ctrl）。
    snap: bool,
}
/// 选中实体的 Gizmo 几何（屏幕坐标，用于画与命中）。多选时锚在多选包围中心。
struct GizmoGeo {
    items: Vec<GizmoItem>,
    /// 多选时的整组个数（1 = 单选）。
    count: usize,
    origin: Pos2,
    origin_world: [f32; 3],
    ends: [Option<Pos2>; 3],
    len_mm: f32,
    /// 三根轴在世界空间的方向（世界模式 = X/Y/Z 单位向量；局部模式 = 主选中的世界旋转轴）。
    axes: [[f32; 3]; 3],
    /// 旋转环屏幕折线：3 个轴各一圈（每点 Option，背后/过近为 None）。
    rings: [Vec<Option<Pos2>>; 3],
}
/// 从底部「资源」页拖进场景的载荷：松手在视口 / 场景树上 → `SpawnRich` 生成实体。
#[derive(Clone, Debug)]
pub struct ResDrag {
    /// 拖拽标签（跟着鼠标走的那行字）。
    pub label: String,
    /// 新实体名前缀。
    pub prefix: String,
    /// `render.asset`（材质 / 外观编号）。
    pub asset: i64,
    /// `render.half_mm` 盒体半尺寸（mm）。
    pub half_mm: [i64; 3],
    /// 拖的是 `.scene` 文件 → 松手直接打开这个场景。
    pub open_scene: Option<PathBuf>,
    /// 拖的是 `assets/prefabs/*.prefab` → 松手用内核 `InstantiatePrefab` 实例化整棵子树。
    pub prefab: Option<Prefab>,
    /// 拖的是预制体时它的文件名（写进实例根的 `prefab.source` 组件，做「从预制体刷新」的链接）。
    pub prefab_file: Option<String>,
}
/// 预制体实例根身上的「链接」组件名：值是 Text(预制体文件名，例如 `crystal-cluster.prefab`)。
/// 它是普通的内核组件（名字符合 `a-z0-9_.-` 规则），随 `.scene` 文本一起存盘 / 撤销，
/// 打开场景后不用额外索引就能从任意实体往上找到所属实例根。
pub const PREFAB_SOURCE_COMP: &str = "prefab.source";
/// 实例根身上的「基线快照」组件名：值是 Text(16 位 hex)，指向 `assets/prefabs/.bases/<stem>@<hash>.base`
/// 里那份「实例化 / 上次刷新时用的旧模板」文本。刷新与覆写清单靠它做三方比对 ——
/// 重开场景 / 撤销重做之后没有会话快照也能分清「用户覆写」和「模板改过的字段」。
/// 同样随 `.scene` 存盘；检视器不把它当普通组件列出来（在「预制体实例」卡里显示）。
pub const PREFAB_BASE_COMP: &str = "prefab.base";
/// `assets/prefabs/*.prefab` 里的一份内核预制体（`trit-prefab 1` 文本，trit-scene `Prefab::from_text` 解析）。
#[derive(Clone)]
pub struct PrefabEntry {
    /// 内核预制体名（`Prefab::name`，也是根实体模板名）。
    pub name: String,
    /// 文件名，例如 `crystal_cluster.prefab`。
    pub file: String,
    pub path: PathBuf,
    /// 含根 + 全部子孙的实体数。
    pub entities: usize,
    /// 模板里带的嵌套预制体实例数（根以外带 `prefab.source` 组件的实体数）——
    /// 拖出来实例化后这些内层实例会被识别成嵌套实例，刷新外层时一并刷新。
    pub nested: usize,
    pub prefab: Prefab,
}
/// 检视器「预制体实例」卡 / 右键「应用覆写回模板」用的一行覆写：
/// `compare` 的对象是「基线快照（实例化 / 上次刷新时的旧模板）」，`template` 是当前磁盘模板里的值。
#[derive(Clone, Debug)]
pub struct PrefabOverrideItem {
    /// 实例里这个实体（基线模板 local id 对应的实体）。
    pub entity: EntityId,
    /// 基线模板里的 local id。
    pub local: u32,
    /// 基线模板里的实体名（拿去当前模板里按名字找同一个实体）。
    pub tmpl_name: String,
    /// 实例里这个实体现在的名字（用户可能给子孙改过名）。
    pub entity_name: String,
    pub component: String,
    /// 实例里的值；`None` = 用户把这个组件删掉了。
    pub instance: Option<ComponentValue>,
    /// 当前磁盘模板里的值；`None` = 模板里没有这个组件 / 没有同名实体。
    pub template: Option<ComponentValue>,
    /// 实例值与基线不同 —— 是不是因为「没有旧模板快照、拿当前模板当基准保守比对」。
    pub conservative: bool,
}
/// 复制缓冲：选中的子树拷成一份独立的 `Scene`，粘贴时整份交给内核 `ComposeScene`。
#[derive(Clone)]
struct Clip {
    scene: Scene,
    /// 一共拷了多少个实体（含子孙）。
    count: usize,
}
/// 场景工作区自己的模态弹窗（打开其它 .scene / 另存为 / 未保存确认）。
pub enum SceneDlg {
    Open {
        input: String,
        error: Option<String>,
        first: bool,
    },
    SaveAs {
        input: String,
        error: Option<String>,
        first: bool,
    },
    /// 有未保存改动时，打开别的 .scene 之前的确认。
    ConfirmOpen {
        target: String,
        error: Option<String>,
    },
    /// 右键「存为预制体…」：给选中的实体（连同子孙）起名字 → 内核 `Prefab::capture` 落盘 `assets/prefabs/<名>.prefab`。
    SavePrefab {
        entity: EntityId,
        input: String,
        error: Option<String>,
        first: bool,
    },
}
/// 内核场景会话：一份真实 `SceneDocument` + 相机 + 编辑缓冲。
pub struct KernelScene {
    pub doc: SceneDocument,
    pub path: PathBuf,
    pub source: PathBuf,
    pub cam: OrbitCam,
    pub search: String,
    pub status: String,
    pub error: Option<String>,
    pub dirty: bool,
    pub saved_once: bool,
    pub spawn_seq: u32,
    /// 每个实体自己的「照片」缩略图（走视口同一套真渲染现拍，见 thumbs.rs）。
    pub thumbs: crate::thumbs::ThumbCache,
    /// 视口真渲染器（CPU 光栅化：真实贴图 + glb 网格 + 光照 + 自发光，见 render3d.rs）。
    pub renderer: crate::render3d::SceneRenderer,
    /// 视口世界轴 Gizmo 正在拖拽的轴（None = 没在拖）。
    gizmo_drag: Option<GizmoDrag>,
    /// 视口 Gizmo 工具：移动 / 旋转 / 缩放。
    gizmo_mode: GizmoMode,
    /// Gizmo 坐标系：false = 世界轴，true = 局部轴（主选中实体的旋转轴）。
    gizmo_local: bool,
    /// Gizmo 吸附开关（位移 50 mm / 旋转 15° / 缩放 0.1；按住 Ctrl 临时吸附）。
    gizmo_snap: bool,
    name_buf: String,
    name_for: Option<EntityId>,
    /// 多选集合：始终包含主选中（`doc.selection()`）；单选时只有 1 个。
    pub multi: BTreeSet<EntityId>,
    /// Shift 连选的锚点（最近一次单选 / 主选中的实体）。
    anchor: Option<EntityId>,
    /// Ctrl+C 的复制缓冲。
    clip: Option<Clip>,
    /// 复制成功后顺手写进系统剪贴板的一句文本：egui-winit 只有系统剪贴板非空时才会把 Ctrl+V 翻成 Event::Paste。
    clip_text: Option<String>,
    /// 场景树拖拽改父子：正在拖的源实体（None = 没在拖）。
    drag_src: Option<EntityId>,
    /// 拖拽时指针位置（画跟着走的标签用）。
    drag_pos: Option<Pos2>,
    /// 内核场景弹窗（打开其它 .scene / 另存为 / 未保存确认）。
    pub dlg: Option<SceneDlg>,
    /// 场景树里折叠（收起子件）的实体集合。
    pub collapsed: BTreeSet<EntityId>,
    /// F2 / 双击重命名：正在改名的实体 + 改名缓冲。
    rename: Option<(EntityId, String)>,
    /// 从资源页拖进场景的载荷（drag_started 时由底部资源页写入，松手时在视口 / 树上落点生成）。
    pub res_drag: Option<ResDrag>,
    /// 视口框选：起点 + 按下那一刻已有的选中（Ctrl 拖动 = 加选）。
    marquee: Option<(Pos2, BTreeSet<EntityId>)>,
    /// 检视器「加组件」输入框缓冲。
    add_comp_buf: String,
    /// PIE 式 ▶ 运行：写临时场景 + 拉起游戏进程 `trit-window`。
    pub pie: PieRun,
    /// `assets/prefabs/*.prefab` 里的内核预制体（打开场景 / 存预制体后刷新）。
    pub prefabs: Vec<PrefabEntry>,
    /// 资源页显示用的预制体目录读取错误（有坏文件时列出，不影响其它预制体）。
    pub prefab_error: Option<String>,
    /// `assets/prefabs/` 目录签名（文件名 + 大小 + mtime）：资源页看到签名变了就自动重扫。
    prefabs_sig: u64,
    /// 会话内的预制体实例 local-id 映射：实例根 → 按（基线）模板 local id 排的实体（`Instantiated.entities` 顺序）。
    /// 刷新实例时靠它识别 / 回放子孙组件覆写；模板增删实体后允许有 `None`（按实体名对不上的 local）。
    /// 打开场景后 / 撤销重做后没有这份映射（按基线模板的实体名重建）。
    prefab_maps: BTreeMap<EntityId, Vec<Option<EntityId>>>,
    /// 会话内每个实例「当时实例化 / 上次刷新用的模板快照」：刷新时做三方比对 ——
    /// 实例值 ≠ 旧模板值 = 用户覆写（保留）；实例值 = 旧模板值 → 跟新模板走。
    /// 跨会话（重开场景 / 撤销重做后）靠根上 `prefab.base` 的 hash 去 `.bases/` 读同一份快照。
    prefab_bases: BTreeMap<EntityId, Prefab>,
    /// 启用插件贡献的组件模板（插件管理器开关变化时由 `EditorApp::sync_plugin_comps` 写入）：
    /// (组件名, 默认值, 说明, 插件显示名)。检视器「＋ 加组件」的芯片和默认值用它。
    pub plugin_comps: Vec<crate::plugins::KernelComp>,
}
/// PIE 运行状态：临时场景文件 + 游戏进程句柄 + 最近一次拉起结果。
#[derive(Default)]
pub struct PieRun {
    pub temp_scene: Option<PathBuf>,
    pub last_msg: Option<String>,
    pub last_ok: bool,
}
/// 场景树右键菜单项。
#[derive(Clone, Copy)]
enum TreeAct {
    Copy,
    PasteInto,
    PasteSibling,
    Detach,
    Delete,
    Focus,
    Rename,
    MoveUp,
    MoveDown,
    ToggleCollapse,
    /// 右键「存为预制体…」→ 弹 SceneDlg::SavePrefab。
    SavePrefab,
    /// 右键预制体实例 →「从预制体刷新实例」（重新读 .prefab，替换这棵子树、回放覆写）。
    RefreshPrefab,
    /// 右键预制体实例 →「断开预制体链接」（去掉根上的 `prefab.source`）。
    UnlinkPrefab,
    /// 右键预制体实例 →「将覆写应用回模板」（把实例上改过的组件值写回 `.prefab`）。
    ApplyPrefabOverrides,
}
impl KernelScene {
    /// 插件管理器开关变化后由 `EditorApp::sync_plugin_comps` 调用：换上启用插件贡献的组件模板。
    pub fn set_plugin_comps(&mut self, comps: Vec<crate::plugins::KernelComp>) {
        self.plugin_comps = comps;
    }
    /// 插件组件（启用插件里声明过的）默认值；没有就 None（调用方退回 `default_comp_value`）。
    fn plugin_comp_value(&self, name: &str) -> Option<ComponentValue> {
        self.plugin_comps
            .iter()
            .find(|c| c.0 == name)
            .map(|c| c.1.clone())
    }
    /// 「＋ 加组件」走插件组件模板：按 plugin.toml 里的默认值给实体加组件（SetComponent，可撤销）。
    pub fn add_plugin_component(&mut self, entity: EntityId, name: &str) -> bool {
        let from_plugin = self.plugin_comp_value(name).is_some();
        let val = self
            .plugin_comp_value(name)
            .unwrap_or_else(|| default_comp_value(name));
        let ok = self.apply(SceneEditCommand::SetComponent {
            entity,
            name: name.to_owned(),
            value: val.clone(),
        });
        if ok {
            self.status = if from_plugin {
                format!(
                    "已给 #{} 加上插件组件 {} = {}（默认值来自插件清单）",
                    entity,
                    name,
                    summarize_value(&val)
                )
            } else {
                format!(
                    "已给 #{} 加上组件 {} = {}",
                    entity,
                    name,
                    summarize_value(&val)
                )
            };
        }
        ok
    }
    /// 默认入口：`assets/scenes/crystal_slice.scene` → 临时目录里的工作副本。
    pub fn open_default() -> Result<Self, String> {
        let assets = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        // TRIT_STUDIO_SCENE 可指定任一真实 .scene（默认工程场景 crystal_slice.scene）。
        let src = std::env::var_os("TRIT_STUDIO_SCENE")
            .map(PathBuf::from)
            .unwrap_or_else(|| assets.join("scenes").join("crystal_slice.scene"));
        let work = std::env::var_os("TRIT_STUDIO_WORK")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                std::env::temp_dir()
                    .join("trit-editor-kernel-work")
                    .join("scene")
            });
        Self::open_work(&src, &work)
    }
    /// 把源 `.scene` 拷一份到 `work_dir` 再打开（每次启动覆盖成干净副本，不碰原资产）。
    pub fn open_work(scene_src: &Path, work_dir: &Path) -> Result<Self, String> {
        std::fs::create_dir_all(work_dir).map_err(|e| format!("创建 work 目录失败：{e}"))?;
        let file_name = scene_src
            .file_name()
            .ok_or_else(|| "场景路径没有文件名".to_owned())?;
        let dst = work_dir.join(file_name);
        std::fs::copy(scene_src, &dst).map_err(|e| format!("准备场景文件失败：{e}"))?;
        let doc = SceneDocument::open(&dst).map_err(|e| e.to_string())?;
        let mut s = Self {
            doc,
            path: dst,
            source: scene_src.to_path_buf(),
            cam: OrbitCam::default(),
            search: String::new(),
            status: "已打开 crystal_slice.scene".to_owned(),
            error: None,
            dirty: false,
            saved_once: false,
            spawn_seq: 0,
            thumbs: crate::thumbs::ThumbCache::new(scene_src),
            renderer: crate::render3d::SceneRenderer::new(
                scene_src.parent().and_then(|p| p.parent()),
            ),
            gizmo_drag: None,
            gizmo_mode: GizmoMode::Move,
            gizmo_local: false,
            gizmo_snap: false,
            name_buf: String::new(),
            name_for: None,
            multi: BTreeSet::new(),
            anchor: None,
            clip: None,
            clip_text: None,
            drag_src: None,
            drag_pos: None,
            dlg: None,
            collapsed: BTreeSet::new(),
            rename: None,
            res_drag: None,
            marquee: None,
            add_comp_buf: String::new(),
            pie: PieRun::default(),
            prefabs: Vec::new(),
            prefab_error: None,
            prefabs_sig: 0,
            prefab_maps: BTreeMap::new(),
            prefab_bases: BTreeMap::new(),
            plugin_comps: Vec::new(),
        };
        s.reload_prefabs();
        // 默认选中 crystal-cluster（和 r13 原型一样「进场景就有东西被选中」）。
        if let Some(first) = s.doc.scene().entities().into_iter().find(|id| {
            s.doc
                .scene()
                .name(*id)
                .map(|n| n == "crystal-cluster")
                .unwrap_or(false)
        }) {
            let _ = s.doc.select(first);
        } else if let Some(root) = s.doc.scene().roots().first().copied() {
            let _ = s.doc.select(root);
        }
        if let Some(sel) = s.doc.selection() {
            s.multi.insert(sel);
            s.anchor = Some(sel);
        }
        Ok(s)
    }
    pub fn file_name(&self) -> String {
        self.path
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "crystal_slice.scene".to_owned())
    }
    pub fn entity_count(&self) -> usize {
        self.doc.scene().entities().len()
    }
    pub fn component_count(&self) -> usize {
        self.doc
            .scene()
            .iter_entities()
            .map(|e| e.components().len())
            .sum()
    }
    pub fn selected(&self) -> Option<EntityId> {
        self.doc.selection()
    }
    pub fn select(&mut self, id: EntityId) {
        self.finish_gesture();
        match self.doc.select(id) {
            Ok(()) => {
                self.multi.clear();
                self.multi.insert(id);
                self.anchor = Some(id);
                self.name_for = None;
                self.error = None;
                let name = self.doc.scene().name(id).unwrap_or("未命名").to_owned();
                self.status = format!("已选中 #{} · {}", id, name);
            }
            Err(e) => self.error = Some(e.to_string()),
        }
    }
    /// Ctrl+点：加选 / 减选（多选集合里切换这个实体）。
    pub fn toggle_select(&mut self, id: EntityId) {
        self.finish_gesture();
        if self.doc.scene().entity(id).is_none() {
            return;
        }
        if self.multi.contains(&id) {
            self.multi.remove(&id);
            if self.doc.selection() == Some(id) {
                // 主选中被减掉：主选中挪到集合里剩下的第一个；集合空了就清空选中
                if let Some(&next) = self.multi.iter().next() {
                    let _ = self.doc.select(next);
                } else {
                    let _ = self.doc.clear_selection();
                }
            }
            if self.multi.is_empty() {
                self.anchor = None;
            }
        } else {
            self.multi.insert(id);
            let _ = self.doc.select(id);
            self.anchor = Some(id);
        }
        self.name_for = None;
        self.status = if self.multi.is_empty() {
            "已取消选中".to_owned()
        } else {
            format!(
                "已选 {} 个实体（Ctrl+点 加选/减选 · Shift+点 连选 · 拖树改父子）",
                self.multi.len()
            )
        };
    }
    /// Shift+点：从锚点（或主选中）到 `id` 在当前场景树顺序里整段连选。
    pub fn range_select(&mut self, id: EntityId) {
        self.finish_gesture();
        let rows: Vec<EntityId> = flatten(self.doc.scene())
            .into_iter()
            .map(|(i, _)| i)
            .collect();
        let Some(to) = rows.iter().position(|x| *x == id) else {
            return;
        };
        let from_id = self
            .anchor
            .filter(|a| rows.contains(a))
            .or(self.doc.selection())
            .unwrap_or(id);
        let from = rows.iter().position(|x| *x == from_id).unwrap_or(to);
        let (a, b) = if from <= to { (from, to) } else { (to, from) };
        self.multi.clear();
        for &r in &rows[a..=b] {
            self.multi.insert(r);
        }
        let _ = self.doc.select(id);
        self.name_for = None;
        self.status = format!(
            "连选 {} 个实体（Shift 区间 · 锚点 #{} → #{}）",
            self.multi.len(),
            from_id,
            id
        );
    }
    /// 取消全部选中（doc.selection + 多选集合一起清）。
    pub fn clear_selection(&mut self) {
        self.finish_gesture();
        self.multi.clear();
        self.anchor = None;
        self.name_for = None;
        let _ = self.doc.clear_selection();
        self.status = "已取消选中".to_owned();
    }
    /// Ctrl+A：全选当前场景的全部实体（主选中 = 第一个根）。
    pub fn select_all(&mut self) {
        self.finish_gesture();
        let rows = flatten(self.doc.scene());
        self.multi = rows.iter().map(|(id, _)| *id).collect();
        if let Some((first, _)) = rows.first() {
            let _ = self.doc.select(*first);
            self.anchor = Some(*first);
        }
        self.name_for = None;
        self.status = format!(
            "已全选 {} 个实体（Ctrl+点 减选 · Del 批量删除 · Ctrl+C 复制）",
            self.multi.len()
        );
    }
    /// 截图 / 测试钩子：按名字多选一批实体（第一个当主选中）。
    pub fn select_by_names(&mut self, names: &[&str]) -> usize {
        self.finish_gesture();
        let mut ids = Vec::new();
        for n in names {
            if let Some(id) = self
                .doc
                .scene()
                .entities()
                .into_iter()
                .find(|id| self.doc.scene().name(*id) == Some(*n))
            {
                ids.push(id);
            }
        }
        if ids.is_empty() {
            return 0;
        }
        self.multi = ids.iter().copied().collect();
        let _ = self.doc.select(ids[0]);
        self.anchor = Some(ids[0]);
        self.name_for = None;
        self.status = format!(
            "已选 {} 个实体（Ctrl+点 加选/减选 · Shift+点 连选 · 拖树改父子）",
            self.multi.len()
        );
        ids.len()
    }
    /// Esc：多选时只留主选中（不算完全取消选中）。
    pub fn escape_multi(&mut self) -> bool {
        if self.multi.len() <= 1 {
            return false;
        }
        let primary = self
            .doc
            .selection()
            .or_else(|| self.multi.iter().next().copied());
        self.multi.clear();
        if let Some(p) = primary {
            self.multi.insert(p);
        }
        self.name_for = None;
        self.status = format!(
            "已退出多选（保留主选中{}）",
            primary.map(|p| format!(" #{}", p)).unwrap_or_default()
        );
        true
    }
    /// 每帧开头对账：剔除已不存在的实体、保证主选中 ∈ 多选集合、失效的拖拽/菜单目标清掉。
    fn sync_multi(&mut self) {
        let alive: BTreeSet<EntityId> = self.doc.scene().entities().into_iter().collect();
        self.multi.retain(|id| alive.contains(id));
        let primary = self.doc.selection().filter(|p| alive.contains(p));
        match primary {
            Some(p) => {
                self.multi.insert(p);
            }
            None => {
                if let Some(&first) = self.multi.iter().next() {
                    let _ = self.doc.select(first);
                }
            }
        }
        if let Some(a) = self.anchor {
            if !alive.contains(&a) {
                self.anchor = None;
            }
        }
        if let Some(s) = self.drag_src {
            if !alive.contains(&s) {
                self.drag_src = None;
                self.drag_pos = None;
            }
        }
    }
    /// 撤销 / 重做之后保留多选：集合里还活着的实体继续选中；主选中没死就保留，死了就挪到集合第一个。
    fn keep_multi_after_history(&mut self) {
        let alive: BTreeSet<EntityId> = self.doc.scene().entities().into_iter().collect();
        self.multi.retain(|id| alive.contains(id));
        self.collapsed.retain(|id| alive.contains(id));
        if let Some(a) = self.anchor {
            if !alive.contains(&a) {
                self.anchor = None;
            }
        }
        let primary = self.doc.selection().filter(|p| alive.contains(p));
        match primary {
            Some(p) => {
                self.multi.insert(p);
                if self.anchor.is_none() {
                    self.anchor = Some(p);
                }
            }
            None => {
                if let Some(&first) = self.multi.iter().next() {
                    let _ = self.doc.select(first);
                    if self.anchor.is_none() {
                        self.anchor = Some(first);
                    }
                } else {
                    let _ = self.doc.clear_selection();
                    self.anchor = None;
                }
            }
        }
    }
    /// 多选集合按场景树顺序排好的列表（含被选中实体的子孙）。
    fn selected_list(&self) -> Vec<EntityId> {
        flatten(self.doc.scene())
            .into_iter()
            .map(|(id, _)| id)
            .filter(|id| self.multi.contains(id))
            .collect()
    }
    /// 多选集合里「最顶层」的那些实体（祖先也在选中集合里的只留祖先，避免对子树重复操作）。
    fn top_selected_roots(&self) -> Vec<EntityId> {
        let scene = self.doc.scene();
        let list: BTreeSet<EntityId> = self
            .multi
            .iter()
            .copied()
            .filter(|id| scene.entity(*id).is_some())
            .collect();
        flatten(scene)
            .into_iter()
            .map(|(id, _)| id)
            .filter(|id| list.contains(id))
            .filter(|id| {
                let mut p = scene.parent(*id);
                let mut guard = 0;
                while let Some(pid) = p {
                    if list.contains(&pid) {
                        return false;
                    }
                    p = scene.parent(pid);
                    guard += 1;
                    if guard > 64 {
                        break;
                    }
                }
                true
            })
            .collect()
    }
    /// 场景树当前的多选个数。
    #[allow(dead_code)]
    pub fn multi_len(&self) -> usize {
        self.multi.len()
    }
    /// 内核弹窗是否开着（开着时全局快捷键 / 视口 Delete 全让路）。
    pub fn dlg_open(&self) -> bool {
        self.dlg.is_some()
    }
    /// Ctrl+C：把选中的实体（各自整棵子树）拷进剪贴板（独立 `Scene`，不改文档）。
    /// 返回拷了多少个实体（0 = 没选中什么）。
    pub fn copy_selected(&mut self) -> usize {
        let roots = self.top_selected_roots();
        if roots.is_empty() {
            self.status = "没有选中实体 · 先在场景树里选要复制的实体".to_owned();
            return 0;
        }
        match build_clip(self.doc.scene(), &roots) {
            Ok((scene, count)) => {
                self.clip = Some(Clip { scene, count });
                self.clip_text = Some(format!("实体剪贴板 · {count} 个实体"));
                self.error = None;
                self.status = format!(
                    "已复制 {} 个实体（{} 个根子树）→ 剪贴板 · Ctrl+V 粘贴 / 右键「粘贴为子实体」",
                    count,
                    roots.len()
                );
                count
            }
            Err(e) => {
                self.error = Some(format!("复制失败：{e}"));
                0
            }
        }
    }
    /// Ctrl+V：粘贴成当前主选中的「兄弟」（同一个父实体）；没选中就放到场景根。
    pub fn paste_clipboard(&mut self) -> bool {
        let parent = self.selected().and_then(|p| self.doc.scene().parent(p));
        self.paste_into(parent)
    }
    /// 粘贴为 `parent` 的子实体（右键「粘贴为子实体」/ 右键「粘贴（同级）」传 None 之外的值用）。
    /// 走内核 `ComposeScene`：整份剪贴板 Scene 带新 id 原子复制进来，1 步撤销。
    pub fn paste_into(&mut self, parent: Option<EntityId>) -> bool {
        self.finish_gesture();
        let Some(clip) = self.clip.clone() else {
            self.status = "剪贴板是空的 · 先选中实体按 Ctrl+C 复制".to_owned();
            return false;
        };
        // ComposeScene + 给根改成「xxx 副本」「xxx 副本 2」…… 合成 1 个事务 = 1 步撤销。
        let res: Result<SceneCommandOutcome, String> = (|| {
            self.doc
                .begin_transaction("粘贴（副本命名）")
                .map_err(|e| e.to_string())?;
            let report = match self.doc.apply(SceneEditCommand::ComposeScene {
                scene: clip.scene,
                parent,
            }) {
                Ok(r) => r,
                Err(e) => {
                    let _ = self.doc.rollback_transaction();
                    return Err(e.to_string());
                }
            };
            if let SceneCommandOutcome::Composed { roots, .. } = &report.outcome {
                for &r in roots {
                    let base = self.doc.scene().name(r).unwrap_or("未命名").to_owned();
                    let new_name = self.copy_name(&base);
                    let _ = self.doc.apply(SceneEditCommand::SetName {
                        entity: r,
                        name: new_name,
                    });
                }
            }
            self.doc.commit_transaction().map_err(|e| e.to_string())?;
            Ok(report.outcome)
        })();
        match res {
            Ok(outcome) => {
                self.dirty = true;
                self.error = None;
                self.name_for = None;
                self.thumbs.invalidate_all();
                if let SceneCommandOutcome::Composed { roots, entities } = outcome {
                    self.multi = roots.iter().copied().collect();
                    if let Some(&first) = roots.first() {
                        let _ = self.doc.select(first);
                        self.anchor = Some(first);
                    }
                    let where_txt = match parent {
                        Some(pid) => format!(
                            "挂到 #{} {} 下面",
                            pid,
                            self.doc.scene().name(pid).unwrap_or("未命名")
                        ),
                        None => "放到场景根".to_owned(),
                    };
                    self.status = format!(
                        "已粘贴 {} 个实体（{} 个根 · {} · 新 id #{}）",
                        entities.len(),
                        roots.len(),
                        where_txt,
                        roots
                            .first()
                            .map(|r| r.to_string())
                            .unwrap_or_else(|| "—".to_owned())
                    );
                }
                true
            }
            Err(e) => {
                self.error = Some(format!("粘贴失败：{e}"));
                false
            }
        }
    }
    // ───────────────────── 预制体（trit-scene Prefab） ─────────────────────
    /// 工程 `assets/prefabs/` 目录（和 scenes / textures 同级）。
    pub fn prefabs_dir(&self) -> PathBuf {
        self.source
            .parent()
            .and_then(|p| p.parent())
            .map(|a| a.join("prefabs"))
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/prefabs")
            })
    }
    /// 重新扫描 `assets/prefabs/*.prefab`（`trit-prefab 1` 文本 → 内核 `Prefab::from_text`，坏文件只记错不拦其它）。
    pub fn reload_prefabs(&mut self) {
        let mut out: Vec<PrefabEntry> = Vec::new();
        let mut errs: Vec<String> = Vec::new();
        if let Ok(rd) = std::fs::read_dir(self.prefabs_dir()) {
            let mut paths: Vec<PathBuf> = rd
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| {
                    p.is_file()
                        && p.extension()
                            .map(|x| x.eq_ignore_ascii_case("prefab"))
                            .unwrap_or(false)
                })
                .collect();
            paths.sort();
            for p in paths {
                let file = p
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                match std::fs::read_to_string(&p)
                    .map_err(|e| e.to_string())
                    .and_then(|t| Prefab::from_text(&t).map_err(|e| e.to_string()))
                {
                    Ok(prefab) => {
                        let nested = prefab
                            .entities()
                            .iter()
                            .skip(1)
                            .filter(|e| e.component(PREFAB_SOURCE_COMP).is_some())
                            .count();
                        out.push(PrefabEntry {
                            name: prefab.name().to_owned(),
                            file,
                            path: p,
                            entities: prefab.len(),
                            nested,
                            prefab,
                        })
                    }
                    Err(e) => errs.push(format!("{file}：{e}")),
                }
            }
        }
        self.prefabs = out;
        self.prefab_error = if errs.is_empty() {
            None
        } else {
            Some(errs.join("；"))
        };
        self.prefabs_sig = prefab_dir_sig(&self.prefabs_dir());
    }
    /// 资源页轮询用：`assets/prefabs/` 目录签名跟上次扫描时不一样（有人外面新建 / 改了 / 删了 .prefab）。
    pub fn prefabs_dir_changed(&self) -> bool {
        prefab_dir_sig(&self.prefabs_dir()) != self.prefabs_sig
    }
    /// 右键「存为预制体…」入口：默认名 = 实体名（重名自动加 `_2`），弹 `SceneDlg::SavePrefab`。
    pub fn begin_save_prefab(&mut self, id: EntityId) {
        self.finish_gesture();
        let ename = self.doc.scene().name(id).unwrap_or("prefab").to_owned();
        let base = sanitize_prefab_stem(&ename);
        let base = if base.is_empty() {
            "prefab".to_owned()
        } else {
            base
        };
        let dir = self.prefabs_dir();
        let mut stem = base.clone();
        let mut n = 2u32;
        while dir.join(format!("{stem}.prefab")).exists() && n < 1000 {
            stem = format!("{base}_{n}");
            n += 1;
        }
        self.dlg = Some(SceneDlg::SavePrefab {
            entity: id,
            input: stem,
            error: None,
            first: true,
        });
        self.status = format!("存为预制体：目标实体 #{} {}（起个名字 → Enter）", id, ename);
    }
    /// 开发 / 截图钩子：把「存为预制体」弹窗的输入直接改成某个名字（看重名警告 + 「覆盖已有」按钮状态）。
    pub fn set_save_prefab_input(&mut self, input: &str) {
        if let Some(SceneDlg::SavePrefab {
            input: inp, error, ..
        }) = &mut self.dlg
        {
            *inp = input.to_owned();
            *error = None;
        }
    }
    /// 「存为预制体」弹窗确认：内核 `SceneDocument::capture_prefab` → `Prefab::try_to_text` → 写
    /// `assets/prefabs/<名字>.prefab`（不占撤销、不改脏）。同名文件已存在时：
    /// `overwrite=false` → 留在弹窗里报错（不悄悄覆盖）；`overwrite=true`（用户在弹窗里点了「覆盖已有」）→ 替换模板，
    /// 之后已放下的实例可右键「从预制体刷新实例」回灌。失败留在弹窗里报错。
    pub fn commit_save_prefab(&mut self, entity: EntityId, input: String, overwrite: bool) {
        self.finish_gesture();
        let keep = |msg: String| SceneDlg::SavePrefab {
            entity,
            input: input.clone(),
            error: Some(msg),
            first: false,
        };
        let name = input.trim().to_owned();
        if name.is_empty() {
            self.dlg = Some(keep("请填写预制体名字".into()));
            return;
        }
        if name.len() > 64 {
            self.dlg = Some(keep(format!(
                "预制体名最多 64 字节（现在 {} 字节）",
                name.len()
            )));
            return;
        }
        if name.chars().any(char::is_control) {
            self.dlg = Some(keep("预制体名不能含控制字符".into()));
            return;
        }
        let Some(ename) = self.doc.scene().name(entity).map(str::to_owned) else {
            self.dlg = Some(keep(format!("实体 #{} 已经不在场景里了", entity)));
            return;
        };
        let stem = sanitize_prefab_stem(&name);
        if stem.is_empty() {
            self.dlg = Some(keep(
                "这个名字里没有能当文件名的字符（\\ / : * ? \" < > | 会被去掉）".into(),
            ));
            return;
        }
        let dir = self.prefabs_dir();
        let path = dir.join(format!("{stem}.prefab"));
        let existed = path.exists();
        if existed && !overwrite {
            self.dlg = Some(keep(format!(                "prefabs/{stem}.prefab 已存在 —— 不覆盖已有预制体；要替换模板请再点一次「覆盖已有」，或换个名字"            )));
            return;
        }
        let mut pf = match self.doc.capture_prefab(entity, &name) {
            Ok(p) => p,
            Err(e) => {
                self.dlg = Some(keep(format!("存为预制体失败：{e}")));
                return;
            }
        };
        // 捕获的根自己若本来是个预制体实例（带 prefab.source / prefab.base）：新模板的根不能带链接组件，
        // 否则实例化出来会被当成「实例的实例」；子孙里内层实例根上的 prefab.source / prefab.base 原样保留（嵌套预制体）。
        if let Some(root_e) = pf.entities.get_mut(0) {
            root_e.components.remove(PREFAB_SOURCE_COMP);
            root_e.components.remove(PREFAB_BASE_COMP);
        }
        let nested = pf
            .entities
            .iter()
            .skip(1)
            .filter(|e| e.components.contains_key(PREFAB_SOURCE_COMP))
            .count();
        let nested_txt = if nested > 0 {
            format!(" · 含 {nested} 个嵌套预制体实例（保留嵌套链接，刷新外层时一并刷新）")
        } else {
            String::new()
        };
        let text = match pf.try_to_text() {
            Ok(t) => t,
            Err(e) => {
                self.dlg = Some(keep(format!("预制体序列化失败：{e}")));
                return;
            }
        };
        if let Err(e) =
            std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&path, text.as_bytes()))
        {
            self.dlg = Some(keep(format!("写盘失败：{e}")));
            return;
        }
        self.reload_prefabs();
        self.dlg = None;
        self.error = None;
        self.status = if existed {
            format!(                "已覆盖预制体 prefabs/{stem}.prefab · 名字「{name}」· {} 个实体 · {} 字节{nested_txt} · 来源 #{} {}（已放下的实例：右键「从预制体刷新实例」回灌 · 不占撤销）",                pf.len(),                text.len(),                entity,                ename            )
        } else {
            format!(                "已存为预制体 prefabs/{stem}.prefab · 名字「{name}」· {} 个实体 · {} 字节{nested_txt} · 来源 #{} {}（不占撤销）",                pf.len(),                text.len(),                entity,                ename            )
        };
    }
    /// 把预制体实例化进场景：内核 `InstantiatePrefab`（整棵子树带新 id 进来，根局部 Transform 覆盖成落点，
    /// 根改名「xxx 副本」；和改名、写 `prefab.source` 链接组件合在 1 个事务 = 1 步撤销）。
    /// `world` = 视口落点；`parent` = 挂在谁下面；`file` = `assets/prefabs/` 里的文件名
    /// （有 → 根上写 `prefab.source` 链接组件，并记下 local-id → EntityId 映射供刷新时回放覆写）。
    pub fn instantiate_prefab(
        &mut self,
        pf: &Prefab,
        world: Option<[f32; 3]>,
        parent: Option<EntityId>,
        file: Option<&str>,
    ) -> bool {
        self.finish_gesture();
        self.spawn_seq += 1;
        let translation: [i64; 3] = match (world, parent) {
            (Some(w), _) => [
                w[0].round() as i64,
                w[1].max(0.0).round() as i64,
                w[2].round() as i64,
            ],
            (None, None) => {
                let o = (self.spawn_seq as i64) * 400;
                [o, 0, o]
            }
            (None, Some(_)) => [0, 0, 0],
        };
        let before = self.entity_count();
        // 基线快照：把这次用的模板文本存到 assets/prefabs/.bases/<stem>@<hash>.base → hash 写进根上的
        // prefab.base 组件（跨会话刷新 / 覆写清单做三方比对用）。
        let base_hash = file.and_then(|f| self.store_base_snapshot(f, &pf.to_text()));
        let res: Result<SceneCommandOutcome, String> = (|| {
            self.doc
                .begin_transaction(
                    "实例化预制体（实例命名 + 链接）",
                )
                .map_err(|e| e.to_string())?;
            let report = match self.doc.apply(SceneEditCommand::InstantiatePrefab {
                prefab: pf.clone(),
                parent,
                root_local_override: Some(Transform::from_translation(translation)),
            }) {
                Ok(r) => r,
                Err(e) => {
                    let _ = self.doc.rollback_transaction();
                    return Err(e.to_string());
                }
            };
            if let SceneCommandOutcome::Instantiated { root, .. } = &report.outcome {
                let base = self.doc.scene().name(*root).unwrap_or(pf.name()).to_owned();
                let new_name = self.copy_name(&base);
                let _ = self.doc.apply(SceneEditCommand::SetName {
                    entity: *root,
                    name: new_name,
                });
                if let Some(f) = file {
                    let _ = self.doc.apply(SceneEditCommand::SetComponent {
                        entity: *root,
                        name: PREFAB_SOURCE_COMP.to_owned(),
                        value: ComponentValue::Text(f.to_owned()),
                    });
                }
                if let Some(h) = &base_hash {
                    let _ = self.doc.apply(SceneEditCommand::SetComponent {
                        entity: *root,
                        name: PREFAB_BASE_COMP.to_owned(),
                        value: ComponentValue::Text(h.clone()),
                    });
                }
            }
            self.doc.commit_transaction().map_err(|e| e.to_string())?;
            Ok(report.outcome)
        })();
        match res {
            Ok(outcome) => {
                self.dirty = true;
                self.error = None;
                self.name_for = None;
                self.thumbs.invalidate_all();
                if let SceneCommandOutcome::Instantiated { root, entities } = outcome {
                    let mut nested_n = 0usize;
                    if file.is_some() {
                        self.prefab_maps
                            .insert(root, entities.iter().map(|e| Some(*e)).collect());
                        self.prefab_bases.insert(root, pf.clone());
                        nested_n = self.register_nested_instances(&entities);
                    }
                    self.multi.clear();
                    self.multi.insert(root);
                    let _ = self.doc.select(root);
                    self.anchor = Some(root);
                    let rname = self.doc.scene().name(root).unwrap_or("未命名").to_owned();
                    let where_txt = match parent {
                        Some(pid) => format!(
                            "挂到 #{} {} 下面",
                            pid,
                            self.doc.scene().name(pid).unwrap_or("未命名")
                        ),
                        None => "放到场景根".to_owned(),
                    };
                    let link_txt = match file {
                        Some(f) => format!(" · 已链接 prefabs/{f}（右键可「从预制体刷新实例」）"),
                        None => String::new(),
                    };
                    let nested_txt = if nested_n > 0 {
                        format!(" · 含 {nested_n} 个嵌套实例（刷新时一并刷新）")
                    } else {
                        String::new()
                    };
                    self.status = format!(                        "已实例化预制体「{}」→ {} · {} 个实体（含子孙）· 新根 #{} · {} · 实体 {} → {}{}{}",                        pf.name(),                        rname,                        entities.len(),                        root,                        where_txt,                        before,                        self.entity_count(),                        link_txt,                        nested_txt                    );
                }
                true
            }
            Err(e) => {
                self.error = Some(format!("实例化预制体失败：{e}"));
                false
            }
        }
    }
    /// 实体自己的 `prefab.source` 组件（= 它是某个预制体的实例根，值 = `.prefab` 文件名）。
    pub fn prefab_source_of(&self, id: EntityId) -> Option<String> {
        match self.doc.scene().entity(id)?.component(PREFAB_SOURCE_COMP) {
            Some(ComponentValue::Text(t)) => Some(t.clone()),
            _ => None,
        }
    }
    /// 实体自己的 `prefab.base` 组件值（基线快照 hash，16 位 hex）。
    pub fn prefab_base_of(&self, id: EntityId) -> Option<String> {
        match self.doc.scene().entity(id)?.component(PREFAB_BASE_COMP) {
            Some(ComponentValue::Text(t)) => Some(t.clone()),
            _ => None,
        }
    }
    /// 模板快照目录：`assets/prefabs/.bases/`（子目录，资源页扫 `*.prefab` 不会把它当预制体）。
    fn bases_dir(&self) -> PathBuf {
        self.prefabs_dir().join(".bases")
    }
    /// 把模板文本存成基线快照 `assets/prefabs/.bases/<stem>@<hash>.base`（同名已存在就跳过），返回 hash。
    fn store_base_snapshot(&self, file: &str, text: &str) -> Option<String> {
        let hash = fnv1a64_hex(text.as_bytes());
        let dir = self.bases_dir();
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(format!("{}@{}.base", prefab_file_stem(file), hash));
        if !path.is_file() {
            let _ = std::fs::write(&path, text.as_bytes());
        }
        Some(hash)
    }
    /// 按 `file + hash` 读回基线快照。
    fn load_base_snapshot(&self, file: &str, hash: &str) -> Option<Prefab> {
        let path = self
            .bases_dir()
            .join(format!("{}@{}.base", prefab_file_stem(file), hash));
        let text = std::fs::read_to_string(path).ok()?;
        Prefab::from_text(&text).ok()
    }
    /// 实例根「实例化 / 上次刷新时用的旧模板」：会话快照优先；其次根上 `prefab.base` 的 hash → `.bases/` 快照。
    /// 都没有（旧版本留下的实例 / 快照被删）→ `None`（刷新退化成保守比对，检视器卡会说明）。
    pub fn prefab_baseline_of(&self, root: EntityId) -> Option<Prefab> {
        if let Some(b) = self.prefab_bases.get(&root) {
            return Some(b.clone());
        }
        let file = self.prefab_source_of(root)?;
        let hash = self.prefab_base_of(root)?;
        self.load_base_snapshot(&file, &hash)
    }
    /// 当前磁盘上的模板：现场读 `assets/prefabs/<file>`（模板在编辑器外面被改过也吃得到）；读不到用资源页缓存。
    pub fn prefab_template_on_disk(&self, file: &str) -> Option<Prefab> {
        let path = self.prefabs_dir().join(file);
        if let Ok(t) = std::fs::read_to_string(&path) {
            if let Ok(p) = Prefab::from_text(&t) {
                return Some(p);
            }
        }
        self.prefabs
            .iter()
            .find(|pe| pe.file == file)
            .map(|pe| pe.prefab.clone())
    }
    /// 实例的 local-id 映射（按 `tmpl` 的 local id 排）：会话映射（长度对得上、实体都还在）优先；
    /// 否则按 `tmpl` 的实体名在实例子树里重建（模板增删实体后对不上的 local 是 `None`）。
    fn prefab_map_for(&self, root: EntityId, tmpl: &Prefab) -> Option<Vec<Option<EntityId>>> {
        if let Some(m) = self.prefab_maps.get(&root) {
            let all_alive = m.iter().all(|x| {
                x.map(|id| self.doc.scene().entity(id).is_some())
                    .unwrap_or(true)
            });
            if m.len() == tmpl.len() && all_alive {
                return Some(m.clone());
            }
        }
        rebuild_prefab_map(self.doc.scene(), root, tmpl)
    }
    /// 实例化 / 刷新出的一批实体里，把「自己就是嵌套实例根」（带 `prefab.source`）的后代也登记上 local 映射
    /// （按内层模板的实体名重建；基线留给根上的 prefab.base 快照）。返回识别到的嵌套实例数。
    fn register_nested_instances(&mut self, entities: &[EntityId]) -> usize {
        let mut n = 0usize;
        for &eid in entities.iter().skip(1) {
            let Some(inner_file) = self.prefab_source_of(eid) else {
                continue;
            };
            n += 1;
            let Some(inner_pf) = self.prefab_template_on_disk(&inner_file) else {
                continue;
            };
            let map = {
                let scene = self.doc.scene();
                rebuild_prefab_map(scene, eid, &inner_pf)
            };
            if let Some(map) = map {
                self.prefab_maps.insert(eid, map);
            }
        }
        n
    }
    /// 开发 / 截图钩子：直接给实体设一个组件（走内核 SetComponent，1 步撤销）。
    pub fn hook_set_component(&mut self, entity: EntityId, name: &str, value: ComponentValue) {
        let _ = self.apply(SceneEditCommand::SetComponent {
            entity,
            name: name.to_owned(),
            value,
        });
    }
    /// 开发 / 截图钩子：按名字找场景里的实体（全场景第一个同名）。
    pub fn hook_find_named(&self, name: &str) -> Option<EntityId> {
        self.doc
            .scene()
            .entities()
            .into_iter()
            .find(|id| self.doc.scene().name(*id) == Some(name))
    }
    /// 开发 / 截图钩子：直接设置当前变换工具（模式 / 世界或局部 / 吸附）。
    pub fn hook_set_gizmo(&mut self, mode: GizmoMode, local: bool, snap: bool) {
        self.gizmo_mode = mode;
        self.gizmo_local = local;
        self.gizmo_snap = snap;
    }
    /// 快捷键 W / E / R：切换移动 / 旋转 / 缩放工具（状态栏给一句反馈）。
    pub fn set_gizmo_mode(&mut self, mode: GizmoMode) {
        if self.gizmo_mode == mode {
            return;
        }
        self.gizmo_mode = mode;
        self.status = format!(
            "变换工具 → {}",
            match mode {
                GizmoMode::Move => "移动",
                GizmoMode::Rotate => "旋转",
                GizmoMode::Scale => "缩放",
            }
        );
    }
    /// 开发 / 截图钩子：按名字找实例子树里的实体（含 root）。
    pub fn hook_subtree_named(&self, root: EntityId, name: &str) -> Option<EntityId> {
        self.find_in_subtree_named(root, name)
    }
    /// 开发 / 截图钩子：找实例子树里第一个嵌套实例根（带 prefab.source 的后代，不含 root 自己）。
    pub fn hook_nested_root(&self, root: EntityId) -> Option<EntityId> {
        let scene = self.doc.scene();
        let mut stack: Vec<EntityId> = scene.children(root).to_vec();
        while let Some(id) = stack.pop() {
            if self.prefab_source_of(id).is_some() {
                return Some(id);
            }
            stack.extend(scene.children(id).iter().copied());
        }
        None
    }
    /// 从任意实体（含根自己 / 子孙 / 挂在实例里的东西）往上找所属的预制体实例根。
    pub fn instance_root_of(&self, id: EntityId) -> Option<EntityId> {
        let scene = self.doc.scene();
        if scene.entity(id).is_none() {
            return None;
        }
        let mut cur = Some(id);
        while let Some(c) = cur {
            if matches!(
                scene
                    .entity(c)
                    .and_then(|e| e.component(PREFAB_SOURCE_COMP)),
                Some(ComponentValue::Text(_))
            ) {
                return Some(c);
            }
            cur = scene.parent(c);
        }
        None
    }
    /// 断开预制体链接：去掉实例根上的 `prefab.source` + `prefab.base`（内核 RemoveComponent(s)，1 步撤销可还原）。
    /// 实体和它的子孙原样保留，只是之后不再随 `.prefab` 刷新。
    pub fn unlink_prefab(&mut self, target: EntityId) -> bool {
        self.finish_gesture();
        let Some(root) = self.instance_root_of(target) else {
            self.error = Some("这个实体不是预制体实例".into());
            return false;
        };
        let file = self.prefab_source_of(root).unwrap_or_default();
        let rname = self.doc.scene().name(root).unwrap_or("未命名").to_owned();
        let has_base = self.prefab_base_of(root).is_some();
        let res = if has_base {
            self.doc.apply(SceneEditCommand::RemoveComponents {
                entity: root,
                names: vec![PREFAB_SOURCE_COMP.to_owned(), PREFAB_BASE_COMP.to_owned()],
            })
        } else {
            self.doc.apply(SceneEditCommand::RemoveComponent {
                entity: root,
                name: PREFAB_SOURCE_COMP.to_owned(),
            })
        };
        match res {
            Ok(_) => {
                self.prefab_maps.remove(&root);
                self.prefab_bases.remove(&root);
                self.dirty = true;
                self.error = None;
                self.name_for = None;
                self.thumbs.invalidate_all();
                self.status = format!(                    "已断开预制体链接 #{} {}（不再随 {file} 刷新 · 实体保留 · 1 步撤销可还原）{}",                    root,                    rname,                    if has_base {
 String::new() }
 else {
 String::new() }
                );
                true
            }
            Err(e) => {
                self.error = Some(format!("断开预制体链接失败：{e}"));
                false
            }
        }
    }
    /// 预制体实例的覆写清单：逐个实体跟「基线快照」比组件 ——
    /// - 实例有、基线没有 / 跟基线不同的组件 = 覆写；当前磁盘模板已经是同一个值的就不算（模板改成了跟实例一样）；
    /// - 基线有、实例里被删掉、当前模板里还有的组件 = 删除型覆写（instance = None）。
    /// 根的 `transform` / `name` 算「摆放」，不算覆写；`prefab.source` / `prefab.base` 是内部链接组件，不算。
    /// 没有基线快照（旧版本实例 / 快照被删）时拿当前模板当基准保守比对（conservative = true）。
    pub fn prefab_overrides_of(&self, target: EntityId) -> Vec<PrefabOverrideItem> {
        let mut out: Vec<PrefabOverrideItem> = Vec::new();
        let Some(root) = self.instance_root_of(target) else {
            return out;
        };
        let Some(file) = self.prefab_source_of(root) else {
            return out;
        };
        let base = self.prefab_baseline_of(root);
        let conservative = base.is_none();
        let cur = self.prefab_template_on_disk(&file);
        let Some(cmp) = base.or_else(|| cur.clone()) else {
            return out;
        };
        let Some(map) = self.prefab_map_for(root, &cmp) else {
            return out;
        };
        let scene = self.doc.scene();
        for local in 0..cmp.len() {
            let Some(eid) = map.get(local).copied().flatten() else {
                continue;
            };
            let Some(ent) = scene.entity(eid) else {
                continue;
            };
            // 嵌套实例子树里的实体归嵌套实例自己的模板管，不算外层的覆写
            if self.instance_root_of(eid) != Some(root) {
                continue;
            }
            let Some(bt) = cmp.entity(local as u32) else {
                continue;
            };
            let bname = bt
                .component("name")
                .and_then(ComponentValue::as_str)
                .unwrap_or("")
                .to_owned();
            let cur_name = ent.name().unwrap_or("").to_owned();
            let ct_ent = cur.as_ref().and_then(|c| tmpl_entity_named(c, &bname));
            for (cname, cval) in ent.components() {
                if skip_prefab_replay(cname, local == 0) {
                    continue;
                }
                if bt.component(cname) != Some(cval) {
                    let tv = ct_ent.and_then(|t| t.component(cname)).cloned();
                    if tv.as_ref() != Some(cval) {
                        out.push(PrefabOverrideItem {
                            entity: eid,
                            local: local as u32,
                            tmpl_name: bname.clone(),
                            entity_name: cur_name.clone(),
                            component: cname.clone(),
                            instance: Some(cval.clone()),
                            template: tv,
                            conservative,
                        });
                    }
                }
            }
            for cname in bt.components().keys() {
                if skip_prefab_replay(cname, local == 0) {
                    continue;
                }
                if ent.component(cname).is_none() {
                    let tv = ct_ent.and_then(|t| t.component(cname)).cloned();
                    if tv.is_some() {
                        out.push(PrefabOverrideItem {
                            entity: eid,
                            local: local as u32,
                            tmpl_name: bname.clone(),
                            entity_name: cur_name.clone(),
                            component: cname.clone(),
                            instance: None,
                            template: tv,
                            conservative,
                        });
                    }
                }
            }
        }
        out
    }
    /// 还原一条覆写：把实例里这个组件恢复成「当前磁盘模板」里的值（模板没有这个组件就删掉）。
    /// 内核 `SetComponent` / `RemoveComponent`，1 步撤销。
    pub fn revert_prefab_override(
        &mut self,
        target: EntityId,
        entity: EntityId,
        component: &str,
    ) -> bool {
        self.finish_gesture();
        let Some(root) = self.instance_root_of(target) else {
            self.error = Some("这个实体不是预制体实例".into());
            return false;
        };
        let Some(file) = self.prefab_source_of(root) else {
            self.error = Some(format!("实体 #{root} 上没有预制体链接"));
            return false;
        };
        let Some(cur) = self.prefab_template_on_disk(&file) else {
            self.error = Some(format!("读不了模板 {file}"));
            return false;
        };
        let Some(cur_name) = self.doc.scene().name(entity).map(str::to_owned) else {
            self.error = Some(format!("实体 #{entity} 已经不在场景里了"));
            return false;
        };
        // 实例实体名可能被用户改过：按「基线模板里的实体名 → 当前模板同名实体」找模板值；
        // 找不到就退一步用实例自己的名字去当前模板里找。
        let base = self.prefab_baseline_of(root);
        let tmpl_name = base
            .as_ref()
            .and_then(|b| {
                let map = self.prefab_map_for(root, b)?;
                let local = map.iter().position(|x| *x == Some(entity))?;
                b.entity(local as u32)
                    .and_then(|t| t.component("name"))
                    .and_then(ComponentValue::as_str)
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| cur_name.clone());
        let tv = tmpl_entity_named(&cur, &tmpl_name)
            .or_else(|| tmpl_entity_named(&cur, &cur_name))
            .and_then(|t| t.component(component))
            .cloned();
        let res = match &tv {
            Some(v) => self.doc.apply(SceneEditCommand::SetComponent {
                entity,
                name: component.to_owned(),
                value: v.clone(),
            }),
            None => self.doc.apply(SceneEditCommand::RemoveComponent {
                entity,
                name: component.to_owned(),
            }),
        };
        match res {
            Ok(_) => {
                self.dirty = true;
                self.error = None;
                self.name_for = None;
                self.thumbs.invalidate_all();
                self.status = match &tv {
                    Some(v) => format!(                        "已还原覆写 #{entity} {cur_name} · {component} → 模板值 {}（1 步撤销）",                        summarize_value(v)                    ),                    None => format!(                        "已还原覆写 #{entity} {cur_name} · {component}（模板没有这个组件 → 已从实例移除 · 1 步撤销）"                    ),                }
;
                true
            }
            Err(e) => {
                self.error = Some(format!("还原覆写失败：{e}"));
                false
            }
        }
    }
    /// 「全部还原」：把当前实例的覆写一次性还原成当前模板值（一个事务 = 1 步撤销）。
    pub fn revert_all_prefab_overrides(&mut self, target: EntityId) -> bool {
        self.finish_gesture();
        let Some(root) = self.instance_root_of(target) else {
            self.error = Some("这个实体不是预制体实例".into());
            return false;
        };
        let items = self.prefab_overrides_of(root);
        if items.is_empty() {
            self.error = None;
            self.status = "没有覆写可还原：实例和模板一致".to_owned();
            return false;
        }
        let n = items.len();
        if let Err(e) = self
            .doc
            .begin_transaction("还原全部预制体覆写")
        {
            self.error = Some(format!("还原覆写失败：{e}"));
            return false;
        }
        for it in &items {
            let res = match &it.template {
                Some(v) => self.doc.apply(SceneEditCommand::SetComponent {
                    entity: it.entity,
                    name: it.component.clone(),
                    value: v.clone(),
                }),
                None => self.doc.apply(SceneEditCommand::RemoveComponent {
                    entity: it.entity,
                    name: it.component.clone(),
                }),
            };
            if let Err(e) = res {
                let _ = self.doc.rollback_transaction();
                self.error = Some(format!("还原覆写失败：{e}"));
                return false;
            }
        }
        if let Err(e) = self.doc.commit_transaction() {
            self.error = Some(format!("还原覆写提交失败：{e}"));
            return false;
        }
        self.dirty = true;
        self.error = None;
        self.name_for = None;
        self.thumbs.invalidate_all();
        let rname = self.doc.scene().name(root).unwrap_or("未命名").to_owned();
        self.status = format!("已还原 {rname} 的全部 {n} 个覆写 → 模板值（1 步撤销）");
        true
    }
    /// 把实例的组件覆写写回模板 `assets/prefabs/<file>`（「应用覆写回模板」）：
    /// 对每条覆写，按基线模板里的实体名在当前模板里找同名实体 → 把实例值写进去（删除型覆写 → 从模板删掉这个组件）。
    /// 根的摆放（名字 / Transform）不写回；写盘不占撤销。之后其它实例右键「从预制体刷新实例」即可回灌。
    pub fn apply_overrides_to_template(&mut self, target: EntityId) -> bool {
        self.finish_gesture();
        let Some(root) = self.instance_root_of(target) else {
            self.error = Some("这个实体不是预制体实例".into());
            return false;
        };
        let Some(file) = self.prefab_source_of(root) else {
            self.error = Some(format!("实体 #{root} 上没有预制体链接"));
            return false;
        };
        let items = self.prefab_overrides_of(root);
        if items.is_empty() {
            self.error = None;
            self.status = format!("{file} 的这个实例没有覆写可应用回模板（实例和模板一致）");
            return false;
        }
        let Some(mut cur) = self.prefab_template_on_disk(&file) else {
            self.error = Some(format!("读不了模板 {file}"));
            return false;
        };
        let mut applied: Vec<String> = Vec::new();
        let mut skipped: Vec<String> = Vec::new();
        for it in &items {
            let Some(ti) = cur.entities.iter().position(|e| {
                e.component("name").and_then(ComponentValue::as_str) == Some(it.tmpl_name.as_str())
            }) else {
                skipped.push(format!("{}.{}", it.tmpl_name, it.component));
                continue;
            };
            match &it.instance {
                Some(v) => {
                    cur.entities[ti]
                        .components
                        .insert(it.component.clone(), v.clone());
                    applied.push(format!(
                        "{}.{}={}",
                        it.tmpl_name,
                        it.component,
                        summarize_value(v)
                    ));
                }
                None => {
                    if cur.entities[ti].components.remove(&it.component).is_some() {
                        applied.push(format!("{}.{} 移除", it.tmpl_name, it.component));
                    }
                }
            }
        }
        if applied.is_empty() {
            self.error = Some(format!(
                "没有覆写能应用回模板：模板里找不到对应实体（{}）",
                skipped.join(" · ")
            ));
            return false;
        }
        let text = match cur.try_to_text() {
            Ok(t) => t,
            Err(e) => {
                self.error = Some(format!("模板序列化失败：{e}"));
                return false;
            }
        };
        let path = self.prefabs_dir().join(&file);
        if let Err(e) = std::fs::write(&path, text.as_bytes()) {
            self.error = Some(format!("写模板失败 {}：{e}", path.display()));
            return false;
        }
        self.reload_prefabs();
        // 实例基线同步到新模板（会话内）；跨会话旧快照里「实例值 = 新模板值」不算覆写也不会被列出来
        if let Some(map) = rebuild_prefab_map(self.doc.scene(), root, &cur) {
            self.prefab_maps.insert(root, map);
        }
        self.prefab_bases.insert(root, cur.clone());
        self.error = None;
        let skip_txt = if skipped.is_empty() {
            String::new()
        } else {
            format!(" · 跳过 {} 条（模板里没有同名实体）", skipped.len())
        };
        self.status = format!(            "已把 {} 个覆写应用回模板 prefabs/{file}（{}）{skip_txt} · 实例基线已同步 · 其它实例右键「从预制体刷新实例」回灌 · 不占撤销",            applied.len(),            applied.join(" · ")        );
        true
    }
    /// 抓 root 子树里所有嵌套实例（自己带 `prefab.source` 的后代）当前的覆写 + 根局部 Transform。
    fn collect_nested_patches(&self, root: EntityId) -> Vec<NestedPatch> {
        let scene = self.doc.scene();
        let mut roots: Vec<EntityId> = Vec::new();
        let mut stack: Vec<EntityId> = scene.children(root).to_vec();
        while let Some(id) = stack.pop() {
            if self.prefab_source_of(id).is_some() {
                roots.push(id);
            }
            stack.extend(scene.children(id).iter().copied());
        }
        roots.sort();
        roots
            .into_iter()
            .map(|nr| {
                let items = self.prefab_overrides_of(nr);
                NestedPatch {
                    root_name: scene.name(nr).unwrap_or("").to_owned(),
                    root_tr: scene
                        .transform(nr)
                        .unwrap_or_else(|_| Transform::from_translation([0, 0, 0])),
                    patches: items
                        .into_iter()
                        .filter_map(|it| it.instance.map(|v| (it.tmpl_name, it.component, v)))
                        .collect(),
                }
            })
            .collect()
    }
    /// 在已经打开的「刷新实例」事务里刷一个实例（不 begin / commit）：读磁盘最新模板 →
    /// 跟基线快照三方比对 → Despawn 旧根 + InstantiatePrefab 新模板 + 回放覆写。
    fn refresh_prefab_one(&mut self, target: EntityId) -> Result<RefreshOne, String> {
        let root = self
            .instance_root_of(target)
            .ok_or_else(|| "这个实体不是预制体实例".to_owned())?;
        let file = self
            .prefab_source_of(root)
            .ok_or_else(|| format!("实体 #{root} 上没有预制体链接"))?;
        let path = self.prefabs_dir().join(&file);
        let text = std::fs::read_to_string(&path)
            .map_err(|e| format!("读不了预制体文件 {}：{e}", path.display()))?;
        let pf = Prefab::from_text(&text)
            .map_err(|e| format!("{file} 解析失败：{e}"))?;
        let old_name = self.doc.scene().name(root).map(str::to_owned);
        let old_parent = self.doc.scene().parent(root);
        let old_tr = self
            .doc
            .scene()
            .transform(root)
            .unwrap_or_else(|_| Transform::from_translation([0, 0, 0]));
        // 旧模板基线：会话快照优先；其次根上 prefab.base 的 hash → .bases/ 快照；
        // 都没有 → 拿新模板自己当基准（保守：跟新模板不同的实例值都当覆写回放）。
        let base = self.prefab_bases.get(&root).cloned().or_else(|| {
            let hash = self.prefab_base_of(root)?;
            self.load_base_snapshot(&file, &hash)
        });
        let had_base = base.is_some();
        let cmp_tmpl: &Prefab = base.as_ref().unwrap_or(&pf);
        let map = self.prefab_map_for(root, cmp_tmpl);
        // 旧 local → 新模板 local（模板增删实体后 local id 会错位，按实体名 + 父约束重新对）
        let new_local: Vec<Option<usize>> = if had_base {
            map_old_to_new(cmp_tmpl, &pf)
        } else {
            (0..pf.len()).map(Some).collect()
        };
        let mut sets: Vec<(usize, String, ComponentValue)> = Vec::new();
        let mut removes: Vec<(usize, String)> = Vec::new();
        if let Some(map) = &map {
            let scene = self.doc.scene();
            for old_local in 0..cmp_tmpl.len() {
                let Some(eid) = map.get(old_local).copied().flatten() else {
                    continue;
                };
                let Some(nlocal) = new_local.get(old_local).copied().flatten() else {
                    continue;
                };
                // 嵌套实例子树归嵌套实例自己的刷新管（外层不回放，免得把内层模板以后改的字段钉死）
                if self.instance_root_of(eid) != Some(root) {
                    continue;
                }
                let (Some(ent), Some(old)) = (scene.entity(eid), cmp_tmpl.entity(old_local as u32))
                else {
                    continue;
                };
                for (cname, cval) in ent.components() {
                    if skip_prefab_replay(cname, old_local == 0) {
                        continue;
                    }
                    if old.component(cname) != Some(cval) {
                        sets.push((nlocal, cname.clone(), cval.clone()));
                    }
                }
                for cname in old.components().keys() {
                    if skip_prefab_replay(cname, old_local == 0) {
                        continue;
                    }
                    if ent.component(cname).is_none()
                        && pf
                            .entity(nlocal as u32)
                            .and_then(|t| t.component(cname))
                            .is_some()
                    {
                        removes.push((nlocal, cname.clone()));
                    }
                }
            }
        }
        let gone = new_local.iter().filter(|x| x.is_none()).count();
        let added = (1..pf.len())
            .filter(|ni| !new_local.contains(&Some(*ni)))
            .count();
        let kept = sets.len() + removes.len();
        // 刷新后新的基线 = 这份新模板：存快照 + 根上 prefab.base 写新 hash
        let new_hash = self.store_base_snapshot(&file, &pf.to_text());
        self.doc
            .apply(SceneEditCommand::Despawn { entity: root })
            .map_err(|e| format!("移除旧实例失败：{e}"))?;
        let report = self
            .doc
            .apply(SceneEditCommand::InstantiatePrefab {
                prefab: pf.clone(),
                parent: old_parent,
                root_local_override: Some(old_tr),
            })
            .map_err(|e| format!("按新模板重建实例失败：{e}"))?;
        let SceneCommandOutcome::Instantiated {
            root: new_root,
            entities,
        } = report.outcome
        else {
            return Err("没有拿到新实例".into());
        };
        if let Some(nm) = &old_name {
            let _ = self.doc.apply(SceneEditCommand::SetName {
                entity: new_root,
                name: nm.clone(),
            });
        }
        let _ = self.doc.apply(SceneEditCommand::SetComponent {
            entity: new_root,
            name: PREFAB_SOURCE_COMP.to_owned(),
            value: ComponentValue::Text(file.clone()),
        });
        if let Some(h) = &new_hash {
            let _ = self.doc.apply(SceneEditCommand::SetComponent {
                entity: new_root,
                name: PREFAB_BASE_COMP.to_owned(),
                value: ComponentValue::Text(h.clone()),
            });
        }
        for (nlocal, cname, cval) in &sets {
            if let Some(eid) = entities.get(*nlocal).copied() {
                let _ = self.doc.apply(SceneEditCommand::SetComponent {
                    entity: eid,
                    name: cname.clone(),
                    value: cval.clone(),
                });
            }
        }
        for (nlocal, cname) in &removes {
            if let Some(eid) = entities.get(*nlocal).copied() {
                let _ = self.doc.apply(SceneEditCommand::RemoveComponent {
                    entity: eid,
                    name: cname.clone(),
                });
            }
        }
        Ok(RefreshOne {
            old_root: root,
            new_root,
            entities,
            file,
            template: pf,
            kept,
            added,
            gone,
            had_base,
        })
    }
    /// 递归刷新：外层实例刷完 → 找出它里面「最顶层」的嵌套实例根（父链上最近的实例根是外层新根）→
    /// 贴回刷新前抓的覆写补丁（根局部 Transform + 组件）→ 递归刷新嵌套实例。
    fn refresh_tx(
        &mut self,
        root: EntityId,
        patches: &[NestedPatch],
        outs: &mut Vec<RefreshOne>,
    ) -> Result<(), String> {
        let outer = self.refresh_prefab_one(root)?;
        let nested_roots: Vec<EntityId> = {
            let scene = self.doc.scene();
            outer
                .entities
                .iter()
                .skip(1)
                .copied()
                .filter(|&e| {
                    if self.prefab_source_of(e).is_none() {
                        return false;
                    }
                    scene.parent(e).and_then(|p| self.instance_root_of(p)) == Some(outer.new_root)
                })
                .collect()
        };
        let n_nested = nested_roots.len();
        for (i, nr) in nested_roots.into_iter().enumerate() {
            let rname = self.doc.scene().name(nr).unwrap_or("").to_owned();
            let patch = patches.iter().find(|p| p.root_name == rname).or_else(|| {
                if patches.len() == n_nested {
                    patches.get(i)
                } else {
                    None
                }
            });
            if let Some(p) = patch {
                let _ = self.doc.apply(SceneEditCommand::SetTransform {
                    entity: nr,
                    transform: p.root_tr,
                });
                for (tname, comp, val) in &p.patches {
                    if let Some(eid) = self.find_in_subtree_named(nr, tname) {
                        let _ = self.doc.apply(SceneEditCommand::SetComponent {
                            entity: eid,
                            name: comp.clone(),
                            value: val.clone(),
                        });
                    }
                }
            }
            self.refresh_tx(nr, patches, outs)?;
        }
        outs.insert(0, outer);
        Ok(())
    }
    /// 在 root 的子树里（含 root 自己）按名字找一个实体（先序，第一个）。
    fn find_in_subtree_named(&self, root: EntityId, name: &str) -> Option<EntityId> {
        let scene = self.doc.scene();
        let mut stack: Vec<EntityId> = vec![root];
        while let Some(id) = stack.pop() {
            if scene.name(id) == Some(name) {
                return Some(id);
            }
            for c in scene.children(id).iter().rev() {
                stack.push(*c);
            }
        }
        None
    }
    /// 从磁盘上的 `.prefab` 重新读模板 → 刷新场景里的这个实例（`Despawn` 旧根 + `InstantiatePrefab` +
    /// 回放覆写，连同嵌套实例一起，全在一个事务里 = 1 步撤销）。保留：
    /// - 根的名字、局部 Transform（位置 / 朝向 / 缩放）、挂在哪个父实体下；
    /// - 覆写（三方比对：会话快照 / 根上 `prefab.base` hash → `.bases/` 快照为基线；没有基线才保守比对）：
    ///   实例值 ≠ 旧模板值 → 当覆写回放（按实体名对新模板的 local，模板增删实体也错不了位）；
    ///   模板里新增的实体随新模板进来，模板删掉的实体跟着消失；
    /// - 嵌套实例：外层刷新时先抓下它们的覆写补丁，重建后贴回再各自按内层模板刷新（内层模板改动能从外层刷进去）。
    pub fn refresh_prefab_instance(&mut self, target: EntityId) -> bool {
        self.finish_gesture();
        let Some(root) = self.instance_root_of(target) else {
            self.error = Some("这个实体不是预制体实例".into());
            return false;
        };
        let patches = self.collect_nested_patches(root);
        let before = self.entity_count();
        let res: Result<Vec<RefreshOne>, String> = (|| {
            self.doc
                .begin_transaction("从预制体刷新实例（重建 + 回放覆写）")
                .map_err(|e| e.to_string())?;
            let mut outs: Vec<RefreshOne> = Vec::new();
            if let Err(e) = self.refresh_tx(root, &patches, &mut outs) {
                let _ = self.doc.rollback_transaction();
                return Err(e);
            }
            self.doc.commit_transaction().map_err(|e| e.to_string())?;
            Ok(outs)
        })();
        match res {
            Ok(mut outs) if !outs.is_empty() => {
                let outer = outs.remove(0);
                let new_root = outer.new_root;
                for o in &outs {
                    self.prefab_maps.remove(&o.old_root);
                    self.prefab_maps
                        .insert(o.new_root, o.entities.iter().map(|e| Some(*e)).collect());
                    self.prefab_bases.remove(&o.old_root);
                    self.prefab_bases.insert(o.new_root, o.template.clone());
                }
                self.prefab_maps.remove(&outer.old_root);
                self.prefab_maps
                    .insert(new_root, outer.entities.iter().map(|e| Some(*e)).collect());
                self.prefab_bases.insert(new_root, outer.template.clone());
                // 清掉已不存在的旧根映射：被整棵 Despawn 掉的旧外层 / 旧嵌套根的实体 id 已不在场景里
                let alive: std::collections::BTreeSet<EntityId> =
                    self.doc.scene().entities().into_iter().collect();
                self.prefab_maps.retain(|k, _| alive.contains(k));
                self.prefab_bases.retain(|k, _| alive.contains(k));
                self.dirty = true;
                self.error = None;
                self.name_for = None;
                self.thumbs.invalidate_all();
                self.multi.clear();
                self.multi.insert(new_root);
                let _ = self.doc.select(new_root);
                self.anchor = Some(new_root);
                let rname = self
                    .doc
                    .scene()
                    .name(new_root)
                    .unwrap_or("未命名")
                    .to_owned();
                let map_txt = if outer.had_base {
                    format!("保留 {} 个覆写", outer.kept)
                } else {
                    format!("保留 {} 个差异（无旧模板快照 → 保守比对）", outer.kept)
                };
                let delta_txt = if outer.added + outer.gone > 0 {
                    format!(" · 模板新增 {} / 移除 {} 个实体", outer.added, outer.gone)
                } else {
                    String::new()
                };
                let nested_txt = if outs.is_empty() {
                    String::new()
                } else {
                    format!(" · 含嵌套 {} 个（已一并刷新）", outs.len())
                };
                self.status = format!(                    "已从预制体 {} 刷新实例 → {rname} · 新根 #{new_root} · {map_txt}{delta_txt}{nested_txt} · 实体 {before} → {} · 1 步撤销",                    outer.file,                    self.entity_count()                );
                true
            }
            Ok(_) => {
                self.error = Some("刷新预制体实例失败：没有结果".into());
                false
            }
            Err(e) => {
                self.error = Some(format!("刷新预制体实例失败：{e}"));
                false
            }
        }
    }
    /// Ctrl+D：原地复制一份（复制 + 粘贴成当前主选中的兄弟）。
    pub fn duplicate_selected(&mut self) -> bool {
        if self.copy_selected() == 0 {
            return false;
        }
        self.paste_clipboard()
    }
    /// 拖树改父子：内核 `SetParent`（多选整组拖时包 1 个事务，只占 1 步撤销）。
    /// 拒绝挂到自己 / 自己的子孙 / 原来的父实体下面。
    pub fn reparent_entities(&mut self, entities: &[EntityId], parent: Option<EntityId>) -> bool {
        self.finish_gesture();
        if entities.is_empty() {
            return false;
        }
        if let Some(why) = reparent_block_reason(self.doc.scene(), entities, parent) {
            let msg = format!("没改父子：{}", why);
            self.status = msg.clone();
            self.error = Some(msg);
            return false;
        }
        let n = entities.len();
        let res: Result<(), String> = if n == 1 {
            self.doc
                .apply(SceneEditCommand::SetParent {
                    entity: entities[0],
                    parent,
                })
                .map(|_| ())
                .map_err(|e| e.to_string())
        } else {
            (|| -> Result<(), String> {
                self.doc
                    .begin_transaction("拖拽改父子（批量）")
                    .map_err(|e| e.to_string())?;
                for &e in entities {
                    if let Err(err) = self
                        .doc
                        .apply(SceneEditCommand::SetParent { entity: e, parent })
                    {
                        let _ = self.doc.rollback_transaction();
                        return Err(err.to_string());
                    }
                }
                self.doc.commit_transaction().map_err(|e| e.to_string())?;
                Ok(())
            })()
        };
        match res {
            Ok(()) => {
                self.dirty = true;
                self.error = None;
                self.name_for = None;
                self.thumbs.invalidate_all();
                let what = match parent {
                    Some(pid) => format!(
                        "已把{} #{} 挂到 #{} {} 下面",
                        if n > 1 {
                            format!(" {} 个实体", n)
                        } else {
                            String::new()
                        },
                        entities.first().map(|e| e.to_string()).unwrap_or_default(),
                        pid,
                        self.doc.scene().name(pid).unwrap_or("未命名")
                    ),
                    None => format!(
                        "已把{} #{} 移到根（取消父子）",
                        if n > 1 {
                            format!(" {} 个实体", n)
                        } else {
                            String::new()
                        },
                        entities.first().map(|e| e.to_string()).unwrap_or_default()
                    ),
                };
                let steps = if n > 1 {
                    " · 批量事务合并为 1 步撤销"
                } else {
                    ""
                };
                self.status = format!(
                    "{}（{} · 撤销 {} 步）",
                    what,
                    steps,
                    self.doc.undo_depth()
                );
                true
            }
            Err(e) => {
                self.error = Some(format!("改父子失败：{e}"));
                false
            }
        }
    }
    fn begin_gesture(&mut self, label: &str) {
        if !self.doc.in_transaction() {
            if let Err(e) = self.doc.begin_transaction(label) {
                self.error = Some(format!("开启事务失败：{e}"));
            }
        }
    }
    fn finish_gesture(&mut self) {
        if !self.doc.in_transaction() {
            return;
        }
        match self.doc.commit_transaction() {
            Ok(Some(label)) => {
                self.error = None;
                self.dirty = true;
                self.thumbs.invalidate_all();
                self.status = format!(
                    "已提交「{}」 · 连续拖动合并为 1 步撤销（共 {} 步）",
                    label,
                    self.doc.undo_depth()
                );
            }
            Ok(None) => {}
            Err(e) => self.error = Some(format!("提交事务失败：{e}")),
        }
    }
    fn apply(&mut self, cmd: SceneEditCommand) -> bool {
        self.finish_gesture();
        let what = cmd.label().to_owned();
        match self.doc.apply(cmd) {
            Ok(report) => {
                self.dirty = true;
                self.name_for = None;
                self.error = None;
                self.thumbs.invalidate_all();
                if let SceneCommandOutcome::Entity(id) = report.outcome {
                    let _ = self.doc.select(id);
                    self.multi.clear();
                    self.multi.insert(id);
                    self.anchor = Some(id);
                    self.status = format!("{} · 已创建实体 #{}", what, id);
                } else if let Some(gone) = report.selection_cleared {
                    self.multi.remove(&gone);
                    if self.doc.selection().is_none() {
                        if let Some(&next) = self.multi.iter().next() {
                            let _ = self.doc.select(next);
                        }
                    }
                    self.status = format!("{} 已完成（选中的 #{} 已随命令移除）", what, gone);
                } else {
                    self.status = format!("{} · 已完成", what);
                }
                true
            }
            Err(e) => {
                self.error = Some(format!("{} 失败：{}", what, e));
                false
            }
        }
    }
    fn next_name(&self, prefix: &str) -> String {
        let scene = self.doc.scene();
        for n in 1..=99_999u32 {
            let cand = format!("{} {}", prefix, n);
            if !scene
                .iter_entities()
                .any(|e| e.name().map(|s| s == cand.as_str()).unwrap_or(false))
            {
                return cand;
            }
        }
        format!("{} {}", prefix, self.spawn_seq + 1)
    }
    /// 粘贴副本命名：「base 副本」，已存在就「base 副本 2」「base 副本 3」……
    fn copy_name(&self, base: &str) -> String {
        let scene = self.doc.scene();
        let exists = |n: &str| {
            scene
                .iter_entities()
                .any(|e| e.name().map(|x| x == n).unwrap_or(false))
        };
        let first = format!("{} 副本", base);
        if !exists(&first) {
            return first;
        }
        for i in 2..=9999u32 {
            let c = format!("{} 副本 {}", base, i);
            if !exists(&c) {
                return c;
            }
        }
        first
    }
    pub fn spawn_new(&mut self, kind: SpawnKind, parent: Option<EntityId>) {
        self.spawn_seq += 1;
        let prefix = match (&kind, parent.is_some()) {
            (SpawnKind::Empty, false) => "新实体",
            (SpawnKind::Empty, true) => "子实体",
            (SpawnKind::Cube, false) => "方块",
            (SpawnKind::Cube, true) => "子方块",
        };
        let name = self.next_name(prefix);
        let offset = (self.spawn_seq as i64) * 400;
        let translation = match (&kind, parent.is_some()) {
            (SpawnKind::Empty, false) => [offset, 300, offset],
            (SpawnKind::Empty, true) => [0, 0, 0],
            (SpawnKind::Cube, false) => [offset, 500, offset],
            (SpawnKind::Cube, true) => [0, 0, 0],
        };
        let mut components = BTreeMap::new();
        if let SpawnKind::Cube = kind {
            components.insert("render.asset".to_owned(), ComponentValue::Int(2));
            components.insert(
                "render.half_mm".to_owned(),
                ComponentValue::Vec3i([500, 500, 500]),
            );
        }
        self.apply(SceneEditCommand::SpawnRich {
            name: Some(name),
            parent,
            transform: Some(Transform::from_translation(translation)),
            components,
        });
    }
    /// Del：删除选中的实体（多选时按「最顶层根」逐个 Despawn，包 1 个事务 → 1 步撤销）。
    pub fn despawn_selected(&mut self) {
        self.finish_gesture();
        let roots = self.top_selected_roots();
        if roots.is_empty() {
            self.status = "没有选中实体".to_owned();
            return;
        }
        let n = roots.len();
        let res: Result<(), String> = if n == 1 {
            self.doc
                .apply(SceneEditCommand::Despawn { entity: roots[0] })
                .map(|_| ())
                .map_err(|e| e.to_string())
        } else {
            (|| -> Result<(), String> {
                self.doc
                    .begin_transaction(&format!("批量删除 {} 个实体", n))
                    .map_err(|e| e.to_string())?;
                for id in &roots {
                    if let Err(err) = self.doc.apply(SceneEditCommand::Despawn { entity: *id }) {
                        let _ = self.doc.rollback_transaction();
                        return Err(err.to_string());
                    }
                }
                self.doc.commit_transaction().map_err(|e| e.to_string())?;
                Ok(())
            })()
        };
        match res {
            Ok(()) => {
                self.dirty = true;
                self.error = None;
                self.name_for = None;
                self.thumbs.invalidate_all();
                for id in &roots {
                    self.multi.remove(id);
                }
                self.multi
                    .retain(|id| self.doc.scene().entity(*id).is_some());
                let primary_alive = self
                    .doc
                    .selection()
                    .map(|p| self.multi.contains(&p))
                    .unwrap_or(false);
                if !primary_alive {
                    if let Some(&next) = self.multi.iter().next() {
                        let _ = self.doc.select(next);
                    } else if let Some(root) = self.doc.scene().roots().first().copied() {
                        let _ = self.doc.select(root);
                        self.multi.insert(root);
                        self.anchor = Some(root);
                    } else {
                        let _ = self.doc.clear_selection();
                        self.anchor = None;
                    }
                }
                self.status = if n == 1 {
                    format!(
                        "已删除实体 #{}（连同子树 · 撤销 {} 步）",
                        roots[0],
                        self.doc.undo_depth()
                    )
                } else {
                    format!(
                        "已批量删除 {} 个实体（含各自子树 · 1 个事务 = 1 步撤销 · 剩余 {} 实体）",
                        n,
                        self.entity_count()
                    )
                };
            }
            Err(e) => {
                self.error = Some(format!("删除失败：{e}"));
            }
        }
    }
    pub fn undo(&mut self) {
        self.finish_gesture();
        match self.doc.undo() {
            Ok(r) => {
                self.dirty = true;
                self.name_for = None;
                self.error = None;
                self.keep_multi_after_history();
                self.thumbs.invalidate_all();
                self.status = format!(
                    "已撤销「{}」· 剩余可撤销 {} 步 / 可重做 {} 步",
                    r.label,
                    self.doc.undo_depth(),
                    self.doc.redo_depth()
                );
            }
            Err(e) => self.error = Some(format!("撤销失败：{e}")),
        }
    }
    pub fn redo(&mut self) {
        self.finish_gesture();
        match self.doc.redo() {
            Ok(r) => {
                self.dirty = true;
                self.name_for = None;
                self.error = None;
                self.keep_multi_after_history();
                self.thumbs.invalidate_all();
                self.status = format!(
                    "已重做「{}」· 剩余可撤销 {} 步 / 可重做 {} 步",
                    r.label,
                    self.doc.undo_depth(),
                    self.doc.redo_depth()
                );
            }
            Err(e) => self.error = Some(format!("重做失败：{e}")),
        }
    }
    /// 保存到工作副本（临时目录，不动工程资产）。
    #[allow(dead_code)]
    pub fn save_work(&mut self) {
        self.finish_gesture();
        match self.doc.save(&self.path) {
            Ok(()) => {
                self.error = None;
                self.dirty = false;
                self.saved_once = true;
                self.status = format!("已保存到 {}", self.path.display());
            }
            Err(e) => self.error = Some(format!("保存失败：{e}")),
        }
    }
    /// Ctrl+S：把内核里的真实场景写回工程 `assets/scenes/*.scene`（同时刷新工作副本）。
    pub fn save_project(&mut self) {
        self.finish_gesture();
        let dest = self.source.clone();
        match self.doc.save(&dest) {
            Ok(()) => {
                let _ = self.doc.save(&self.path);
                self.error = None;
                self.dirty = false;
                self.saved_once = true;
                self.status = format!("已保存到工程 {}", dest.display());
            }
            Err(e) => self.error = Some(format!("保存失败：{e}")),
        }
    }
    // ───────────────────── 打开其它 .scene / 另存为 ─────────────────────
    /// 工程 `assets/scenes/` 目录（当前场景源所在目录）。
    pub fn scenes_dir(&self) -> PathBuf {
        self.source
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/scenes")
            })
    }
    /// `assets/scenes/` 下现有的全部 `.scene` 文件名（打开 / 另存为弹窗里的快捷 chips）。
    fn list_scene_files(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        if let Ok(rd) = std::fs::read_dir(self.scenes_dir()) {
            for e in rd.flatten() {
                let p = e.path();
                if p.extension()
                    .map(|x| x.eq_ignore_ascii_case("scene"))
                    .unwrap_or(false)
                {
                    if let Some(name) = p.file_name() {
                        out.push(name.to_string_lossy().into_owned());
                    }
                }
            }
        }
        out.sort();
        out
    }
    /// 把弹窗里填的输入解析成 `.scene` 路径：
    /// - 绝对路径照用；
    /// - 相对路径相对 `assets/scenes/`（写 `scenes/foo.scene` 则相对 `assets/`）；
    /// - 没写扩展名自动补 `.scene`。
    pub fn resolve_scene_path(&self, input: &str) -> Result<PathBuf, String> {
        resolve_scene_path_in(&self.scenes_dir().display().to_string(), input)
    }
    /// 另存为弹窗的默认文件名：`<当前名>_copy.scene`（重名就 `_copy2`、`_copy3`…）。
    fn suggest_save_as_name(&self) -> String {
        let dir = self.scenes_dir();
        let stem = self
            .source
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "scene".to_owned());
        for n in 1..=999u32 {
            let cand = if n == 1 {
                format!("{}_copy.scene", stem)
            } else {
                format!("{}_copy{}.scene", stem, n)
            };
            if !dir.join(&cand).exists() {
                return cand;
            }
        }
        format!("{}_copy.scene", stem)
    }
    /// 「打开其它 .scene」入口（Ctrl+O / 工具栏「打开…」）。
    pub fn begin_open_other(&mut self) {
        self.drag_src = None;
        self.drag_pos = None;
        self.dlg = Some(SceneDlg::Open {
            input: String::new(),
            error: None,
            first: true,
        });
    }
    /// 「另存为」入口（Ctrl+Shift+S / 工具栏「另存为」）。
    pub fn begin_save_as(&mut self) {
        self.drag_src = None;
        self.drag_pos = None;
        self.dlg = Some(SceneDlg::SaveAs {
            input: self.suggest_save_as_name(),
            error: None,
            first: true,
        });
    }
    /// 带路径的打开请求（右键菜单「打开」/ 资源页把 .scene 拖进视口）：
    /// 文件不存在 → 报错；就是当前源 → 提示；有未保存改动 → 走确认弹窗。
    pub fn request_open_scene(&mut self, path: &Path) {
        let path = path.to_path_buf();
        if !path.is_file() {
            let msg = format!("场景文件不存在：{}", path.display());
            self.error = Some(msg.clone());
            self.status = msg;
            return;
        }
        let same = match (path.canonicalize(), self.source.canonicalize()) {
            (Ok(a), Ok(b)) => a == b,
            _ => path == self.source,
        };
        if same {
            self.status = format!("「{}」就是当前打开的场景", self.file_name());
            return;
        }
        if self.dirty {
            self.dlg = Some(SceneDlg::ConfirmOpen {
                target: path.display().to_string(),
                error: None,
            });
            return;
        }
        self.open_scene(&path);
    }
    /// 用内核 `SceneDocument` 打开另一个 `.scene`（拷进同一个工作目录再打开；全部状态换成新场景）。
    pub fn open_scene(&mut self, src: &Path) -> bool {
        let work_dir = self
            .path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| {
                std::env::temp_dir()
                    .join("trit-editor-kernel-work")
                    .join("scene")
            });
        match KernelScene::open_work(src, &work_dir) {
            Ok(mut fresh) => {
                fresh.status = format!(
                    "已打开场景 {}（{} 个实体 · {} 个组件）",
                    fresh.file_name(),
                    fresh.entity_count(),
                    fresh.component_count()
                );
                fresh.error = None;
                *self = fresh;
                true
            }
            Err(e) => {
                self.error = Some(format!("打开场景失败：{e}"));
                self.status = format!("打开 {} 失败：{e}", src.display());
                false
            }
        }
    }
    /// 「打开」弹窗点确认：校验路径 → 存在且脏就转确认框，否则直接打开。
    fn commit_open_input(&mut self, input: String) {
        let path = match self.resolve_scene_path(&input) {
            Ok(p) => p,
            Err(e) => {
                self.dlg = Some(SceneDlg::Open {
                    input,
                    error: Some(e),
                    first: false,
                });
                return;
            }
        };
        if !path.is_file() {
            self.dlg = Some(SceneDlg::Open {
                input,
                error: Some(format!("文件不存在：{}", path.display())),
                first: false,
            });
            return;
        }
        if path == self.source {
            self.dlg = None;
            self.status = format!("「{}」就是当前打开的场景", self.file_name());
            return;
        }
        if self.dirty {
            self.dlg = Some(SceneDlg::ConfirmOpen {
                target: path.display().to_string(),
                error: None,
            });
            return;
        }
        self.dlg = None;
        self.open_scene(&path);
    }
    /// 「另存为」弹窗点确认：内核 `doc.save(新路径)` 原子落盘 → 当前源 / 工作副本 / 标题都切到新文件。
    fn commit_save_as(&mut self, input: String) {
        let path = match self.resolve_scene_path(&input) {
            Ok(p) => p,
            Err(e) => {
                self.dlg = Some(SceneDlg::SaveAs {
                    input,
                    error: Some(e),
                    first: false,
                });
                return;
            }
        };
        self.finish_gesture();
        match self.doc.save(&path) {
            Ok(()) => {
                self.source = path.clone();
                let work_dir = self
                    .path
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| {
                        std::env::temp_dir()
                            .join("trit-editor-kernel-work")
                            .join("scene")
                    });
                let _ = std::fs::create_dir_all(&work_dir);
                let new_work = work_dir.join(
                    path.file_name()
                        .map(std::ffi::OsStr::to_os_string)
                        .unwrap_or_default(),
                );
                if new_work != self.path && new_work != path {
                    let _ = std::fs::copy(&path, &new_work);
                }
                self.path = new_work;
                self.dirty = false;
                self.saved_once = true;
                self.error = None;
                self.dlg = None;
                self.status = format!(
                    "已另存为 {}（之后的 Ctrl+S 保存到这个文件）",
                    path.display()
                );
            }
            Err(e) => {
                self.dlg = Some(SceneDlg::SaveAs {
                    input,
                    error: Some(format!("保存失败：{e}")),
                    first: false,
                });
            }
        }
    }
    /// 事务内实时写一条内核命令（不提交）；不在事务里就当普通单步命令走 `apply`。
    fn apply_live(&mut self, cmd: SceneEditCommand) {
        if self.doc.in_transaction() {
            let what = cmd.label().to_owned();
            match self.doc.apply(cmd) {
                Ok(_) => {
                    self.dirty = true;
                    self.error = None;
                    self.status = format!("{}（拖动中 · 松开合并为 1 步撤销）", what);
                }
                Err(e) => self.error = Some(format!("{} 失败：{}", what, e)),
            }
        } else {
            self.apply(cmd);
        }
    }
    /// 单个实体的实时 SetTransform（检视器拖 Transform 用；走 [`Self::set_transforms_live`]）。
    fn set_transform_live(&mut self, id: EntityId, tr: Transform) {
        self.set_transforms_live(&[(id, tr)]);
    }
    /// 多选整组拖拽：逐个 SetTransform（同一事务 = 1 步撤销）。
    fn set_transforms_live(&mut self, items: &[(EntityId, Transform)]) {
        for (id, tr) in items {
            match self.doc.apply(SceneEditCommand::SetTransform {
                entity: *id,
                transform: *tr,
            }) {
                Ok(_) => {
                    self.dirty = true;
                    self.error = None;
                }
                Err(e) => self.error = Some(format!("修改变换失败：{e}")),
            }
        }
    }
    /// 选中实体（单选 = 自己；多选 = 多选集合里最顶层各根）的 Gizmo 几何。
    fn selected_gizmo(&self, vp: Rect) -> Option<GizmoGeo> {
        let roots: Vec<EntityId> = if self.multi.len() > 1 {
            self.top_selected_roots()
        } else {
            self.selected().into_iter().collect()
        };
        gizmo_geo(
            self.doc.scene(),
            &self.cam,
            &roots,
            vp,
            self.gizmo_mode,
            self.gizmo_local,
        )
    }
    // ───────────────────── 资源拖入（SpawnRich） ─────────────────────
    /// 从资源页拖进来的东西在 `world`（场景世界坐标 mm）落下 → 内核 `SpawnRich` 生成实体。
    /// 拖的是 `.scene` 文件时改为直接打开那个场景（有未保存改动走确认弹窗）。
    pub fn drop_res(&mut self, drag: ResDrag, world: Option<[f32; 3]>, parent: Option<EntityId>) {
        self.res_drag = None;
        if let Some(scene_path) = drag.open_scene {
            self.request_open_scene(&scene_path);
            return;
        }
        if let Some(pf) = drag.prefab.clone() {
            self.instantiate_prefab(&pf, world, parent, drag.prefab_file.as_deref());
            return;
        }
        self.spawn_from_res(&drag, world, parent);
    }
    /// 用资源载荷生成一个带 `render.asset` / `render.half_mm` 的实体（SpawnRich）。
    fn spawn_from_res(&mut self, d: &ResDrag, world: Option<[f32; 3]>, parent: Option<EntityId>) {
        self.spawn_seq += 1;
        let name = self.next_name(&d.prefix);
        let translation: [i64; 3] = match (world, parent) {
            (Some(w), _) => [
                w[0].round() as i64,
                w[1].max(0.0).round() as i64,
                w[2].round() as i64,
            ],
            (None, None) => {
                let o = (self.spawn_seq as i64) * 400;
                [o, 500, o]
            }
            (None, Some(_)) => [0, 0, 0],
        };
        let mut components = BTreeMap::new();
        components.insert("render.asset".to_owned(), ComponentValue::Int(d.asset));
        components.insert(
            "render.half_mm".to_owned(),
            ComponentValue::Vec3i(d.half_mm),
        );
        let before = self.entity_count();
        let ok = self.apply(SceneEditCommand::SpawnRich {
            name: Some(name.clone()),
            parent,
            transform: Some(Transform::from_translation(translation)),
            components,
        });
        if ok {
            self.status = format!(                "已把「{}」拖进场景 → 生成实体 {} · 实体 {} → {}", d.label, name, before, self.entity_count()            );
        }
    }
    /// 视口里松开资源拖拽时调用：按屏幕位置反投影到地面 y=0（或实体所在高度），得到落点世界坐标。
    fn drop_world_at(&self, vp: Rect, pos: Pos2) -> Option<[f32; 3]> {
        let h = vp.height().max(1.0);
        let ndc_x = (pos.x - vp.center().x) / vp.width() * 2.0;
        let ndc_y = -(pos.y - vp.center().y) / h * 2.0;
        let aspect = (vp.width() / h).max(0.1);
        let tan_half = 0.577_350_3f32;
        let (right, up, forward) = self.cam.basis();
        let eye = self.cam.eye();
        let mut dir = [0.0f32; 3];
        for k in 0..3 {
            dir[k] = forward[k] + right[k] * ndc_x * aspect * tan_half + up[k] * ndc_y * tan_half;
        }
        if dir[1].abs() < 1e-4 {
            return None;
        }
        let t = -eye[1] / dir[1];
        if !t.is_finite() || t <= 0.0 {
            return None;
        }
        Some([eye[0] + dir[0] * t, 0.0, eye[2] + dir[2] * t])
    }
    // ───────────────────── 树：折叠 / 排序 / F2 重命名 ─────────────────────
    fn toggle_collapsed(&mut self, id: EntityId) {
        if !self.collapsed.remove(&id) {
            self.collapsed.insert(id);
        }
    }
    /// 兄弟节点上移 / 下移（`delta = -1` 上移、`+1` 下移）。
    /// 内核没有「重排兄弟」命令：在同一个事务里把该父实体下的兄弟依次 `SetParent` 脱到根、
    /// 再按目标顺序 `SetParent` 挂回去 —— 只改父实体的 `children` 顺序（.scene 文本的 children 行
    /// 按这个顺序存），局部 Transform 原样不动 → 世界变换不变，整段合并为 1 步撤销。
    /// 根实体按 id 排，不能上下移。
    pub fn reorder_sibling(&mut self, id: EntityId, delta: i32) -> bool {
        self.finish_gesture();
        let scene = self.doc.scene();
        let Some(parent) = scene.parent(id) else {
            self.status = "根实体按 id 排序，不能上下移（先拖成某个实体的子件）".to_owned();
            return false;
        };
        let mut sibs: Vec<EntityId> = scene.children(parent).to_vec();
        let Some(i) = sibs.iter().position(|x| *x == id) else {
            return false;
        };
        let j = i as i32 + delta;
        if j < 0 || j >= sibs.len() as i32 {
            return false;
        }
        let j = j as usize;
        sibs.swap(i, j);
        let res: Result<(), String> = (|| {
            self.doc
                .begin_transaction("兄弟上移/下移（重排 children 顺序）")
                .map_err(|e| e.to_string())?;
            for &c in &sibs {
                if let Err(e) = self.doc.apply(SceneEditCommand::SetParent {
                    entity: c,
                    parent: None,
                }) {
                    let _ = self.doc.rollback_transaction();
                    return Err(e.to_string());
                }
            }
            for &c in &sibs {
                if let Err(e) = self.doc.apply(SceneEditCommand::SetParent {
                    entity: c,
                    parent: Some(parent),
                }) {
                    let _ = self.doc.rollback_transaction();
                    return Err(e.to_string());
                }
            }
            self.doc.commit_transaction().map_err(|e| e.to_string())?;
            Ok(())
        })();
        match res {
            Ok(()) => {
                self.dirty = true;
                self.error = None;
                self.name_for = None;
                self.thumbs.invalidate_all();
                let names: Vec<String> = self
                    .doc
                    .scene()
                    .children(parent)
                    .iter()
                    .map(|c| self.doc.scene().name(*c).unwrap_or("?").to_owned())
                    .collect();
                self.status = format!(
                    "已{} #{} {}（重排 {} 个兄弟 · 父 #{} 子件顺序：{} · 撤销 {} 步）",
                    if delta < 0 { "上移" } else { "下移" },
                    id,
                    self.doc.scene().name(id).unwrap_or("?"),
                    sibs.len(),
                    parent,
                    names.join(" → "),
                    self.doc.undo_depth()
                );
                true
            }
            Err(e) => {
                self.error = Some(format!("重排失败：{e}"));
                false
            }
        }
    }
    /// 把实体名改掉（F2 / 双击重命名提交时调用）。
    fn commit_rename(&mut self, id: EntityId, new_name: String) {
        let trimmed = new_name.trim().to_owned();
        self.rename = None;
        let old = self.doc.scene().name(id).unwrap_or("").to_owned();
        if trimmed.is_empty() || trimmed == old {
            return;
        }
        if self.apply(SceneEditCommand::SetName {
            entity: id,
            name: trimmed,
        }) {
            self.status = format!(
                "已重命名 #{}：{} → {}",
                id,
                old,
                self.doc.scene().name(id).unwrap_or("")
            );
        }
    }
    /// 右键菜单「重命名 F2」：进入行内编辑态。
    fn begin_rename(&mut self, id: EntityId) {
        let cur = self.doc.scene().name(id).unwrap_or("").to_owned();
        self.rename = Some((id, cur));
    }
    /// 视口框选：选中世界原点投影落在 `rect` 内的实体（加进 `base`）。
    fn box_select(&mut self, vp: Rect, rect: Rect, base: &BTreeSet<EntityId>) {
        let mut hits: Vec<EntityId> = Vec::new();
        for (id, _) in flatten(self.doc.scene()) {
            let Some(ent) = self.doc.scene().entity(id) else {
                continue;
            };
            if !ent.visible().unwrap_or(true) {
                continue;
            }
            let Ok(aff) = self.doc.scene().world_transform(id) else {
                continue;
            };
            let wp = [
                aff.translation[0] as f32,
                aff.translation[1] as f32,
                aff.translation[2] as f32,
            ];
            if let Some((p, _)) = self.cam.project(wp, vp) {
                if rect.contains(p) {
                    hits.push(id);
                }
            }
        }
        let mut next: BTreeSet<EntityId> = base.clone();
        next.extend(hits.iter().copied());
        if next.is_empty() {
            self.clear_selection();
            self.status = "框选：框里没有实体 · 已取消选中".to_owned();
            return;
        }
        let n = next.len();
        let primary = self
            .doc
            .selection()
            .filter(|p| next.contains(p))
            .or_else(|| hits.first().copied())
            .or_else(|| next.iter().next().copied());
        self.multi = next;
        if let Some(p) = primary {
            let _ = self.doc.select(p);
            self.anchor = Some(p);
        }
        self.name_for = None;
        self.status = if base.is_empty() {
            format!("框选 {} 个实体（Shift 拖动 = 加选 · Ctrl+点 减选）", n)
        } else {
            format!(
                "框选加选 {} 个（本次命中 {} 个 · 合计 {} 个）",
                hits.len(),
                hits.len(),
                n
            )
        };
    }
    // ───────────────────── PIE：▶ 运行当前场景（带未保存编辑） ─────────────────────
    /// 把内核工作副本（含未保存编辑）`doc.save` 到 PIE 临时 `.scene`，返回这个临时场景路径。
    /// 「▶ 运行」和「↻ 重载」共用：重载 = 重新写这份临时场景 + 重启游戏进程。
    pub fn write_pie_scene(&mut self) -> Result<PathBuf, String> {
        self.finish_gesture();
        let dir = std::env::temp_dir().join("trit-editor-pie");
        let _ = std::fs::create_dir_all(&dir);
        let stem = self
            .path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "scene".to_owned());
        let out = dir.join(format!("{}_pie.scene", stem));
        self.doc.save(&out).map_err(|e| e.to_string())?;
        self.pie.temp_scene = Some(out.clone());
        Ok(out)
    }
    /// ▶ 运行：把内核工作副本（含未保存编辑）`doc.save` 到临时 `.scene`，
    /// 再把路径通过 `TRIT_WINDOW_SCENE` 传给游戏进程 `trit-window` 拉起来（UI 进程 ≠ 游戏进程）。
    pub fn run_scene(&mut self) -> bool {
        let out = match self.write_pie_scene() {
            Ok(p) => p,
            Err(e) => {
                let msg = format!("运行前保存场景失败：{e}");
                self.error = Some(msg.clone());
                self.status = msg.clone();
                self.pie.last_msg = Some(msg);
                self.pie.last_ok = false;
                return false;
            }
        };
        match crate::game::GameProc::spawn_with_scene(Some(&out)) {
            Ok(_) => {
                self.error = None;
                let msg = format!(                    "▶ 已运行当前场景（含未保存编辑）· 游戏窗口已启动"                );
                self.status = msg.clone();
                self.pie.last_msg = Some(msg);
                self.pie.last_ok = true;
                true
            }
            Err(e) => {
                let msg = format!("▶ 没拉起游戏进程：{e}");
                self.error = Some(msg.clone());
                self.status = msg.clone();
                self.pie.last_msg = Some(msg);
                self.pie.last_ok = false;
                false
            }
        }
    }
    pub fn focus_selected(&mut self) {
        let Some(id) = self.selected() else {
            self.status = "没有选中实体".to_owned();
            return;
        };
        match self.doc.scene().world_transform(id) {
            Ok(aff) => {
                self.cam.target = [
                    aff.translation[0] as f32,
                    aff.translation[1] as f32,
                    aff.translation[2] as f32,
                ];
                self.status = format!("视角已聚焦实体 #{}", id);
            }
            Err(e) => self.error = Some(format!("聚焦失败：{e}")),
        }
    }
}
pub enum SpawnKind {
    Empty,
    Cube,
}
// ───────────────────────────── 数学 / 数据辅助 ─────────────────────────────
fn yaw_deg_from_q30(q: [i32; 4]) -> f32 {
    let [x, y, z, w] = q.map(|v| v as f64 / Q30_ONE as f64);
    let siny = 2.0 * (w * y + x * z);
    let cosy = 1.0 - 2.0 * (y * y + z * z);
    (siny.atan2(cosy).to_degrees()) as f32
}
fn q30_from_yaw_deg(deg: f32) -> [i32; 4] {
    let half = (deg as f64).to_radians() * 0.5;
    let s = (half.sin() * Q30_ONE as f64).round() as i32;
    let c = (half.cos() * Q30_ONE as f64).round() as i32;
    [0, s, 0, c]
}
fn apply_affine(linear: [[i64; 3]; 3], translation: [i64; 3], p: [f32; 3]) -> [f32; 3] {
    let s = Q30_ONE as f32;
    let mut out = [0.0f32; 3];
    for row in 0..3 {
        let mut v = translation[row] as f32;
        for col in 0..3 {
            v += (linear[row][col] as f32 / s) * p[col];
        }
        out[row] = v;
    }
    out
}
fn component_i64(entity: &trit_scene::Entity, name: &str) -> Option<i64> {
    match entity.component(name) {
        Some(ComponentValue::Int(v)) => Some(*v),
        _ => None,
    }
}
fn component_half_mm(entity: &trit_scene::Entity) -> Option<[f32; 3]> {
    match entity.component("render.half_mm") {
        Some(ComponentValue::Vec3i([x, y, z])) => Some([*x as f32, *y as f32, *z as f32]),
        _ => None,
    }
}
/// 外观卡色块：每档材质给一个可分辨的色点（0 = 无外观，1/2 = 石塔/地板，10..17 = 八色水晶）。
fn asset_swatch(asset: Option<i64>) -> Color32 {
    match asset {
        Some(1) => Color32::from_rgb(0x9D, 0xB7, 0xC4),
        Some(2) => Color32::from_rgb(0x8A, 0x7A, 0x66),
        Some(10) => Color32::from_rgb(0x4F, 0xD1, 0xC5),
        Some(11) => Color32::from_rgb(0xE0, 0x6C, 0xB0),
        Some(12) => Color32::from_rgb(0xF0, 0xA8, 0x3A),
        Some(13) => Color32::from_rgb(0x5F, 0xD0, 0x7A),
        Some(14) => Color32::from_rgb(0xF0, 0x80, 0x3C),
        Some(15) => Color32::from_rgb(0xA4, 0x7B, 0xE8),
        Some(16) => Color32::from_rgb(0x5B, 0x9B, 0xEA),
        Some(17) => Color32::from_rgb(0xD9, 0x48, 0x5F),
        Some(_) => Color32::from_rgb(0xA8, 0x8A, 0x62),
        None => Color32::from_rgb(0x6E, 0x63, 0x57),
    }
}
#[allow(dead_code)]
fn asset_color(asset: Option<i64>) -> Color32 {
    match asset {
        Some(1) => Color32::from_rgb(0x5A, 0x4E, 0x40),
        Some(2) => Color32::from_rgb(0x8A, 0x7A, 0x66),
        Some(10..=17) => Color32::from_rgb(0xE5, 0xA5, 0x4F),
        Some(18..=23) => Color32::from_rgb(0xC9, 0x6A, 0x4A),
        Some(_) => Color32::from_rgb(0xA8, 0x8A, 0x62),
        None => Color32::from_rgb(0x6E, 0x63, 0x57),
    }
}
#[allow(dead_code)]
fn shade(c: Color32, f: f32) -> Color32 {
    let ch = |v: u8| ((v as f32 * f).round()).clamp(0.0, 255.0) as u8;
    Color32::from_rgb(ch(c.r()), ch(c.g()), ch(c.b()))
}
fn flatten(scene: &Scene) -> Vec<(EntityId, usize)> {
    fn walk(
        scene: &Scene,
        id: EntityId,
        depth: usize,
        out: &mut Vec<(EntityId, usize)>,
        seen: &mut BTreeSet<EntityId>,
    ) {
        if !seen.insert(id) {
            return;
        }
        out.push((id, depth));
        for &c in scene.children(id) {
            walk(scene, c, depth + 1, out, seen);
        }
    }
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for r in scene.roots() {
        walk(scene, r, 0, &mut out, &mut seen);
    }
    for id in scene.entities() {
        if !seen.contains(&id) {
            walk(scene, id, 0, &mut out, &mut seen);
        }
    }
    out
}
/// 场景树可见行：和 [`flatten`] 一样的前序遍历，但折叠（`collapsed`）的实体只留自己、不展开子孙。
fn flatten_visible(scene: &Scene, collapsed: &BTreeSet<EntityId>) -> Vec<(EntityId, usize)> {
    /// 折叠节点的全部子孙都要标 seen（不进 out）：否则后面「游离实体兜底」会把它们当根实体再列一遍。
    fn mark_hidden(scene: &Scene, id: EntityId, seen: &mut BTreeSet<EntityId>) {
        for &c in scene.children(id) {
            if seen.insert(c) {
                mark_hidden(scene, c, seen);
            }
        }
    }
    fn walk(
        scene: &Scene,
        id: EntityId,
        depth: usize,
        out: &mut Vec<(EntityId, usize)>,
        seen: &mut BTreeSet<EntityId>,
        collapsed: &BTreeSet<EntityId>,
    ) {
        if !seen.insert(id) {
            return;
        }
        out.push((id, depth));
        if collapsed.contains(&id) {
            mark_hidden(scene, id, seen);
            return;
        }
        for &c in scene.children(id) {
            walk(scene, c, depth + 1, out, seen, collapsed);
        }
    }
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for r in scene.roots() {
        walk(scene, r, 0, &mut out, &mut seen, collapsed);
    }
    for id in scene.entities() {
        if !seen.contains(&id) {
            walk(scene, id, 0, &mut out, &mut seen, collapsed);
        }
    }
    out
}
/// 一组实体里「最顶层」的那些（祖先也在集合里的只留祖先，按场景树顺序）。
fn top_roots_in(scene: &Scene, set: &BTreeSet<EntityId>) -> Vec<EntityId> {
    flatten(scene)
        .into_iter()
        .map(|(id, _)| id)
        .filter(|id| set.contains(id))
        .filter(|id| {
            let mut p = scene.parent(*id);
            let mut guard = 0;
            while let Some(pid) = p {
                if set.contains(&pid) {
                    return false;
                }
                p = scene.parent(pid);
                guard += 1;
                if guard > 64 {
                    break;
                }
            }
            true
        })
        .collect()
}
/// 算出 Gizmo 几何：单选锚在自己世界原点；多选锚在整组世界原点均值（长度取组内最大盒体）。
/// `mode` 决定画面/命中形态（移动箭头 / 旋转环 / 缩放块）；`local` 时三轴取主选中实体的世界旋转轴。
fn gizmo_geo(
    scene: &Scene,
    cam: &OrbitCam,
    roots: &[EntityId],
    vp: Rect,
    mode: GizmoMode,
    local: bool,
) -> Option<GizmoGeo> {
    let mut items: Vec<GizmoItem> = Vec::new();
    let mut origin_sum = [0.0f64; 3];
    let mut max_half = [400.0f32, 400.0, 400.0];
    let world_id = [[1.0f32, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let mut axes = world_id;
    let mut got_axes = false;
    for (idx, &id) in roots.iter().enumerate() {
        let ent = scene.entity(id)?;
        if !ent.visible().unwrap_or(true) {
            continue;
        }
        let Ok(aff) = scene.world_transform(id) else {
            continue;
        };
        let Ok(start_tr) = ent.transform() else {
            continue;
        };
        let mut parent_rot = quat_ident();
        let parent_inv = match scene.parent(id) {
            Some(pid) => {
                let paff = match scene.world_transform(pid) {
                    Ok(a) => a,
                    Err(_) => continue,
                };
                let s = Q30_ONE as f32;
                let mut lin = [[0.0f32; 3]; 3];
                for r in 0..3 {
                    for c in 0..3 {
                        lin[r][c] = paff.linear[r][c] as f32 / s;
                    }
                }
                let rot = orthonorm_cols(lin);
                parent_rot = quat_from_rot_mat(rot);
                match inverse3(lin) {
                    Some(inv) => inv,
                    None => continue,
                }
            }
            None => world_id,
        };
        if local && !got_axes {
            let s = Q30_ONE as f32;
            let mut lin = [[0.0f32; 3]; 3];
            for r in 0..3 {
                for c in 0..3 {
                    lin[r][c] = aff.linear[r][c] as f32 / s;
                }
            }
            let rot = orthonorm_cols(lin);
            axes = [
                [rot[0][0], rot[1][0], rot[2][0]],
                [rot[0][1], rot[1][1], rot[2][1]],
                [rot[0][2], rot[1][2], rot[2][2]],
            ];
            got_axes = true;
        }
        origin_sum[0] += aff.translation[0] as f64;
        origin_sum[1] += aff.translation[1] as f64;
        origin_sum[2] += aff.translation[2] as f64;
        let half = component_half_mm(ent).unwrap_or([400.0, 400.0, 400.0]);
        for k in 0..3 {
            max_half[k] = max_half[k].max(half[k]);
        }
        items.push(GizmoItem {
            id,
            start_tr,
            parent_inv,
            parent_rot,
            start_world_pos: [
                aff.translation[0] as f32,
                aff.translation[1] as f32,
                aff.translation[2] as f32,
            ],
        });
        let _ = idx;
    }
    if items.is_empty() {
        return None;
    }
    let n = items.len() as f64;
    let origin_world = [
        (origin_sum[0] / n) as f32,
        (origin_sum[1] / n) as f32,
        (origin_sum[2] / n) as f32,
    ];
    let mut len_mm = gizmo_len_mm(max_half, cam.dist);
    if items.len() > 1 {
        len_mm *= 1.15;
    }
    let origin = cam.project(origin_world, vp)?.0;
    let mut ends = [None; 3];
    for (i, d) in axes.iter().enumerate() {
        let wp = [
            origin_world[0] + d[0] * len_mm,
            origin_world[1] + d[1] * len_mm,
            origin_world[2] + d[2] * len_mm,
        ];
        ends[i] = cam.project(wp, vp).map(|(p, _)| p);
    }
    let mut rings: [Vec<Option<Pos2>>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    if mode == GizmoMode::Rotate {
        let ring_r = len_mm * 0.82;
        let seg = 48usize;
        for i in 0..3 {
            let u = axes[(i + 1) % 3];
            let v = axes[(i + 2) % 3];
            for k in 0..seg {
                let a = k as f32 / seg as f32 * std::f32::consts::TAU;
                let ca = a.cos();
                let sa = a.sin();
                let wp = [
                    origin_world[0] + (u[0] * ca + v[0] * sa) * ring_r,
                    origin_world[1] + (u[1] * ca + v[1] * sa) * ring_r,
                    origin_world[2] + (u[2] * ca + v[2] * sa) * ring_r,
                ];
                rings[i].push(cam.project(wp, vp).map(|(p, _)| p));
            }
        }
    }
    Some(GizmoGeo {
        items,
        count: roots.len().max(1),
        origin,
        origin_world,
        ends,
        len_mm,
        axes,
        rings,
    })
}
/// 旋转环命中：返回（命中轴，按下点处切线单位方向，环屏幕平均半径 px）。
fn hit_gizmo_ring(geo: &GizmoGeo, pos: Pos2) -> Option<(usize, egui::Vec2, f32)> {
    let mut best: Option<(f32, usize, egui::Vec2)> = None;
    for (i, ring) in geo.rings.iter().enumerate() {
        let n = ring.len();
        if n < 3 {
            continue;
        }
        for k in 0..n {
            let (Some(a), Some(b)) = (ring[k], ring[(k + 1) % n]) else {
                continue;
            };
            let ab = b - a;
            let len2 = ab.length_sq();
            if len2 < 1e-4 {
                continue;
            }
            let t = ((pos - a).dot(ab) / len2).clamp(0.0, 1.0);
            let d = pos.distance(a + ab * t);
            if d <= 9.0 && best.map(|(bd, _, _)| d < bd).unwrap_or(true) {
                best = Some((d, i, ab / len2.sqrt()));
            }
        }
    }
    let (_, axis, dir) = best?;
    let mut sum = 0.0f32;
    let mut cnt = 0u32;
    for p in geo.rings[axis].iter().flatten() {
        sum += (*p - geo.origin).length();
        cnt += 1;
    }
    let ring_px = if cnt > 0 {
        (sum / cnt as f32).max(8.0)
    } else {
        64.0
    };
    Some((axis, dir, ring_px))
}
/// `candidate` 是不是 `ancestor` 的后代（沿 parent 链往上找）。
fn is_descendant(scene: &Scene, candidate: EntityId, ancestor: EntityId) -> bool {
    let mut p = scene.parent(candidate);
    let mut guard = 0;
    while let Some(pid) = p {
        if pid == ancestor {
            return true;
        }
        p = scene.parent(pid);
        guard += 1;
        if guard > 64 {
            break;
        }
    }
    false
}
/// 改父子前的合法性检查：返回 `None` = 可以改；`Some(原因)` = 别改（拖拽预览也会显示这句）。
fn reparent_block_reason(
    scene: &Scene,
    entities: &[EntityId],
    parent: Option<EntityId>,
) -> Option<String> {
    match parent {
        Some(p) => {
            if entities.contains(&p) {
                return Some("不能挂到自己 / 同组里的实体下面".to_owned());
            }
            for &e in entities {
                if is_descendant(scene, p, e) {
                    return Some("不能挂到自己的子孙下面（会成环）".to_owned());
                }
            }
            if entities.iter().all(|e| scene.parent(*e) == Some(p)) {
                return Some("已经在这个父实体下面了".to_owned());
            }
            None
        }
        None => {
            if entities.iter().all(|e| scene.parent(*e).is_none()) {
                return Some("本来就在根上（没有父实体）".to_owned());
            }
            None
        }
    }
}
/// 把 `scene` 里 `roots` 这些子树拷成一份独立的新 `Scene`（父在子前，id 递增）：
/// 组件逐个复制（name / transform / visible / render.* / texture …原样保留），内部父子关系保留，
/// 每个 root 在新 Scene 里都是根（不带原父的变换）。返回 `(剪贴板 Scene, 实体总数)`。
fn build_clip(scene: &Scene, roots: &[EntityId]) -> Result<(Scene, usize), String> {
    fn copy_subtree(
        src: &Scene,
        src_id: EntityId,
        dst: &mut Scene,
        count: &mut usize,
        depth: usize,
    ) -> Result<EntityId, String> {
        if depth > 32 {
            return Err(format!("子树太深（>32 层）：#{}", src_id));
        }
        let ent = src
            .entity(src_id)
            .ok_or_else(|| format!("实体 #{} 不存在", src_id))?;
        let name = ent.name().unwrap_or("未命名").to_owned();
        let new_id = dst.spawn_named(&name).map_err(|e| e.to_string())?;
        for (k, v) in ent.components() {
            if k == "name" {
                continue;
            }
            dst.set_component(new_id, k, v.clone())
                .map_err(|e| format!("复制实体 #{} 的组件 {k} 失败：{e}", src_id))?;
        }
        *count += 1;
        for &c in src.children(src_id) {
            let child = copy_subtree(src, c, dst, count, depth + 1)?;
            dst.set_parent(child, Some(new_id))
                .map_err(|e| format!("复制父子关系 #{} → #{} 失败：{e}", new_id, child))?;
        }
        Ok(new_id)
    }
    let mut clip = Scene::new();
    let mut count = 0usize;
    for &r in roots {
        copy_subtree(scene, r, &mut clip, &mut count, 0)?;
    }
    Ok((clip, count))
}
fn box_corners(h: [f32; 3]) -> [[f32; 3]; 8] {
    let mut out = [[0.0f32; 3]; 8];
    for (i, c) in out.iter_mut().enumerate() {
        c[0] = if i & 1 != 0 { h[0] } else { -h[0] };
        c[1] = if i & 2 != 0 { h[1] } else { -h[1] };
        c[2] = if i & 4 != 0 { h[2] } else { -h[2] };
    }
    out
}
#[allow(dead_code)]
const BOX_FACES: [([usize; 4], f32); 6] = [
    ([0, 1, 3, 2], 0.78),
    ([4, 6, 7, 5], 0.88),
    ([0, 4, 5, 1], 0.55),
    ([2, 3, 7, 6], 1.22),
    ([0, 2, 6, 4], 0.72),
    ([1, 5, 7, 3], 0.96),
];
const BOX_EDGES: [(usize, usize); 12] = [
    (0, 1),
    (2, 3),
    (4, 5),
    (6, 7),
    (0, 2),
    (1, 3),
    (4, 6),
    (5, 7),
    (0, 4),
    (1, 5),
    (2, 6),
    (3, 7),
];
fn summarize_value(v: &ComponentValue) -> String {
    match v {
        ComponentValue::Null => "空".to_owned(),
        ComponentValue::Bool(b) => if *b { "是" } else { "否" }.to_owned(),
        ComponentValue::Int(i) => format!("{}", i),
        ComponentValue::Float(f) => format!("{:.3}", f),
        ComponentValue::Text(t) => {
            let short: String = t.chars().take(16).collect();
            if t.chars().count() > 16 {
                format!("\"{}…\"", short)
            } else {
                format!("\"{}\"", short)
            }
        }
        ComponentValue::Vec3i(a) => format!("({}, {}, {})", a[0], a[1], a[2]),
        ComponentValue::List(l) => format!("{} 项", l.len()),
        ComponentValue::Map(m) => format!("{} 个字段", m.len()),
    }
}
/// `render.asset` 下拉选项：工程 `assets.json` 里的材质编号（0 = 无外观的逻辑节点）。
pub const ASSET_CHOICES: &[(i64, &str)] = &[
    (0, "无 · 逻辑节点"),
    (1, "地板 · 浅蓝石纹"),
    (2, "石塔 · stone"),
    (10, "水晶 · 青"),
    (11, "水晶 · 品红"),
    (12, "水晶 · 琥珀"),
    (13, "水晶 · 翠绿"),
    (14, "水晶 · 橙"),
    (15, "水晶 · 紫"),
    (16, "水晶 · 蓝"),
    (17, "水晶 · 茜红"),
];
fn asset_label(a: i64) -> &'static str {
    ASSET_CHOICES
        .iter()
        .find(|(id, _)| *id == a)
        .map(|(_, n)| *n)
        .unwrap_or("未知材质")
}
fn short_comp_name(n: &str) -> String {
    if n.chars().count() > 14 {
        let s: String = n.chars().take(12).collect();
        format!("{}…", s)
    } else {
        n.to_owned()
    }
}
/// 「加组件」时的默认值（按组件名猜一个合理初值，加完还能在检视器里继续拖）。
fn default_comp_value(name: &str) -> ComponentValue {
    match name {
        "render.asset" => ComponentValue::Int(2),
        "render.half_mm" => ComponentValue::Vec3i([400, 400, 400]),
        "collectible" => ComponentValue::Bool(true),
        "spin.rate_mdeg_s" => ComponentValue::Int(45),
        "patrol.radius_mm" | "patrol.period_ns" => ComponentValue::Int(1000),
        n if n.starts_with("audio.") => ComponentValue::Text("loop".to_owned()),
        _ => ComponentValue::Int(1),
    }
}
// ───────────────────────────── 界面主体 ─────────────────────────────
impl KernelScene {
    /// 三栏 + 视口（在 `EditorApp::show_scene` 里被调用；底部面板仍复用 r13 的）。
    pub fn ui(
        &mut self,
        ctx: &egui::Context,
        theme: &Theme,
        zen: bool,
        shell: &mut crate::insp_pages::ShellCtx,
    ) {
        self.sync_multi();
        // 实体照片：走视口同一套真渲染（真实贴图 + glb 网格 + 光照）现拍 128px 透明底照片。
        self.thumbs.ensure(ctx, self.doc.scene(), &self.renderer);
        // 键盘（弹窗开着 / 输入框聚焦 / 有浮层时全让路）：
        // Ctrl+C 复制 · Ctrl+V 粘贴 · Ctrl+D 原地复制 · Ctrl+A 全选 · Del 删除（支持多选）
        let modal = self.dlg.is_some();
        let keys_ok = !modal && !ctx.wants_keyboard_input() && !ctx.memory(|m| m.any_popup_open());
        if keys_ok {
            // egui-winit 会把 Ctrl+C / Ctrl+V 翻成 Event::Copy / Event::Paste 直接发过来（不再发 Key 事件），
            // 所以先收这两个事件；consume_key 当兜底（不走 winit 翻译时也能用）。
            let (ev_copy, ev_paste) = ctx.input_mut(|i| {
                let mut c = false;
                let mut p = false;
                i.events.retain(|e| match e {
                    egui::Event::Copy => {
                        c = true;
                        false
                    }
                    egui::Event::Paste(_) => {
                        p = true;
                        false
                    }
                    _ => true,
                });
                (c, p)
            });
            if ev_copy || ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::C)) {
                self.copy_selected();
            }
            if ev_paste || ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::V))
            {
                self.paste_clipboard();
            }
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::D)) {
                self.duplicate_selected();
            }
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::A)) {
                self.select_all();
            }
            if ctx.input(|i| i.key_pressed(egui::Key::Delete)) && !self.multi.is_empty() {
                self.despawn_selected();
            }
            // F2 = 重命名主选中；Alt+↑ / Alt+↓ = 在兄弟里上移 / 下移（SetParent 重排，1 步撤销）。
            if ctx.input(|i| i.key_pressed(egui::Key::F2)) && self.rename.is_none() {
                if let Some(p) = self.selected() {
                    self.begin_rename(p);
                }
            }
            if ctx.input(|i| i.modifiers.alt && i.key_pressed(egui::Key::ArrowUp)) {
                if let Some(p) = self.selected() {
                    self.reorder_sibling(p, -1);
                }
            } else if ctx.input(|i| i.modifiers.alt && i.key_pressed(egui::Key::ArrowDown)) {
                if let Some(p) = self.selected() {
                    self.reorder_sibling(p, 1);
                }
            }
        }
        // 复制过东西就把一句占位文本写进系统剪贴板，保证下次 Ctrl+V 一定能收到 Event::Paste。
        if let Some(t) = self.clip_text.take() {
            ctx.copy_text(t);
        }
        if !zen {
            self.left_panel(ctx, theme);
            self.right_panel(ctx, theme, shell);
        }
        self.center(ctx, theme, zen);
        // 拖拽跟手标签（Order::Tooltip，浮在所有面板之上）
        if !zen {
            if let (Some(src), Some(pos)) = (self.drag_src, self.drag_pos) {
                let name = self.doc.scene().name(src).unwrap_or("未命名").to_owned();
                let lp = ctx.layer_painter(egui::LayerId::new(
                    egui::Order::Tooltip,
                    egui::Id::new("scene_tree_drag_label"),
                ));
                let galley = lp.layout_no_wrap(
                    format!("{}  #{}", name, src),
                    FontId::proportional(12.0),
                    Color32::from_rgb(0x1A, 0x12, 0x09),
                );
                let r =
                    Rect::from_min_size(pos + vec2(16.0, 10.0), galley.size() + vec2(14.0, 8.0));
                lp.rect_filled(r, CornerRadius::same(6), ACCENT);
                lp.galley(r.left_top() + vec2(7.0, 4.0), galley, Color32::BLACK);
            }
        }
        // 模态弹窗（打开其它 .scene / 另存为 / 未保存确认）
        self.dialogs(ctx, theme);
    }
    fn left_panel(&mut self, ctx: &egui::Context, theme: &Theme) {
        let mut click: Option<EntityId> = None;
        let mut toggle: Option<EntityId> = None;
        let mut range: Option<EntityId> = None;
        let mut add_empty = false;
        let mut act: Option<(EntityId, TreeAct)> = None;
        let mut drag_start: Option<EntityId> = None;
        let mut drop_row: Option<EntityId> = None;
        let mut drop_root = false;
        let mut bulk_copy = false;
        let mut bulk_paste = false;
        let mut bulk_delete = false;
        let mut collapse_toggle: Option<EntityId> = None;
        let mut rename_start: Option<EntityId> = None;
        let mut rename_done: Option<(EntityId, String)> = None;
        let mut rename_cancel = false;
        let mut res_hover_row: Option<EntityId> = None;
        let mut tree_rect_out: Option<Rect> = None;
        let res_drag_active = self.res_drag.is_some();
        // 拖的是预制体时，树行悬停提示换成预制体专属文案（名字 + 模板实体数）。
        let res_drag_prefab: Option<(String, usize)> = self
            .res_drag
            .as_ref()
            .and_then(|d| d.prefab.as_ref())
            .map(|p| (p.name().to_owned(), p.len()));
        let dragging = self.drag_src;
        let ptr_pos = ctx.input(|i| i.pointer.interact_pos());
        let ptr_released = ctx.input(|i| i.pointer.any_released());
        // 拖拽整组：拖的实体在多选集合里 → 选中集合里所有最顶层根一起挪
        let drag_group: Vec<EntityId> = match dragging {
            Some(src) => {
                if self.multi.contains(&src) {
                    self.top_selected_roots()
                } else {
                    vec![src]
                }
            }
            None => Vec::new(),
        };
        let has_clip = self.clip.is_some();
        let clip_n = self.clip.as_ref().map(|c| c.count).unwrap_or(0);
        egui::SidePanel::left("scene_tree")            .resizable(true)            .default_width(260.0)            .width_range(210.0..=360.0)            .frame(egui::Frame::NONE)            .show(ctx, |ui| {
                let full = ui.max_rect();
                tree_rect_out = Some(full);
                w::paint_panel_bg(ui, theme);
                ui.painter().vline(                    full.right() - 0.5,                    full.y_range(),                    Stroke::new(1.0_f32, theme.colors.line),                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.add_space(10.0);
                    ui.label(                        RichText::new("场景树")                            .size(13.0)                            .strong()                            .color(theme.colors.text_1),                    );
                    ui.label(                        RichText::new(format!("{}", self.entity_count()))                            .size(11.0)                            .color(theme.colors.text_3),                    );
                    
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(8.0);
                        if ui                            .add(Button::new(RichText::new("＋").size(13.0)))                            .on_hover_text("添加空实体")                            .clicked()                        {
                            add_empty = true;
                        }
                    }
);
                }
);
                ui.horizontal(|ui| {
                    ui.add_space(10.0);
                    ui.scope(|ui| {
                        ui.set_width((ui.available_width() - 10.0).max(60.0));
                        w::search_edit(ui, theme, &mut self.search, "搜索实体…");
                    }
);
                }
);
                ui.add_space(4.0);
                // 多选状态条：多选时亮出来（已选几个 + 复制 / 粘贴 / 删除）
                if self.multi.len() > 1 {
                    ui.horizontal(|ui| {
                        ui.add_space(10.0);
                        ui.label(                            RichText::new(format!("已选 {} 个", self.multi.len()))                                .size(11.0)                                .strong()                                .color(theme.colors.accent),                        );
                        if w::chip(ui, theme, "复制", false)                            .on_hover_text("Ctrl+C · 把选中实体（整棵子树）拷进剪贴板")                            .clicked()                        {
                            bulk_copy = true;
                        }
                        if has_clip {
                            if w::chip(ui, theme, "粘贴", false)                                .on_hover_text("Ctrl+V · 粘贴成主选中的兄弟")                                .clicked()                            {
                                bulk_paste = true;
                            }
                        }
                        if w::chip(ui, theme, "删除", false)                            .on_hover_text("Del · 批量删除（1 个事务 = 1 步撤销）")                            .clicked()                        {
                            bulk_delete = true;
                        }
                    }
);
                    ui.add_space(2.0);
                }
                let q = self.search.to_lowercase();
                // 没搜索：按折叠状态给出可见行；搜索时穿透折叠，结果里也显示被折叠的子件。
                let rows = if q.is_empty() {
                    flatten_visible(self.doc.scene(), &self.collapsed)                }
 else {
                    flatten(self.doc.scene())                }
;
                let selected = self.selected();
                let mut shown = 0usize;
                egui::ScrollArea::vertical()                    .auto_shrink([false, false])                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        for (id, depth) in &rows {
                            let Some(ent) = self.doc.scene().entity(*id) else {
                                continue;
                            }
;
                            let name = ent.name().unwrap_or("未命名").to_owned();
                            if !q.is_empty() && !name.to_lowercase().contains(&q) {
                                continue;
                            }
                            shown += 1;
                            let is_sel = self.multi.contains(id);
                            let is_primary = selected == Some(*id);
                            let visible = ent.visible().unwrap_or(true);
                            // 整行自己响应：单击 / Ctrl+点 / Shift+点 / 右键菜单 / 按住拖拽改父子。
                            let (rect, resp) = ui.allocate_exact_size(                                vec2(ui.available_width(), 28.0),                                Sense::click_and_drag(),                            );
                            let painter = ui.painter_at(rect);
                            let cy = rect.center().y;
                            if is_sel {
                                painter.rect_filled(                                    rect.shrink2(vec2(6.0, 1.0)),                                    CornerRadius::same(5),                                    Colors::alpha(                                        theme.colors.accent,                                        if is_primary {
 46 }
 else {
 22 }
,                                    ),                                );
                                painter.rect_filled(                                    Rect::from_min_size(                                        pos2(rect.left() + 6.0, rect.top() + 5.0),                                        vec2(2.0, 18.0),                                    ),                                    CornerRadius::same(1),                                    if is_primary {
                                        theme.colors.accent                                    }
 else {
                                        Colors::alpha(theme.colors.accent, 150)                                    }
,                                );
                            }
 else if resp.hovered() && dragging.is_none() {
                                painter.rect_filled(                                    rect.shrink2(vec2(6.0, 1.0)),                                    CornerRadius::same(5),                                    theme.colors.bg_hover,                                );
                            }
                            let mut x = rect.left() + 8.0 + *depth as f32 * 12.0;
                            // 折叠箭头（只有带子件的实体才画）：点箭头折叠 / 展开，不改变选中。
                            let has_kids = !self.doc.scene().children(*id).is_empty();
                            let is_collapsed = self.collapsed.contains(id);
                            let caret_rect =                                Rect::from_min_size(pos2(x - 2.0, cy - 11.0), vec2(16.0, 22.0));
                            if has_kids {
                                let glyph = if is_collapsed { "＋" } else { "－" };
                                painter.text(                                    caret_rect.center(),                                    Align2::CENTER_CENTER,                                    glyph,                                    FontId::proportional(11.0),                                    if is_sel {
                                        theme.colors.text_1                                    }
 else {
                                        theme.colors.text_3                                    }
,                                );
                            }
                            x += 14.0;
                            // 实体自己的照片（不是通用符号）：真渲染现拍的 128px 缩略图，树里画 24×24。
                            let thumb_tex = self.thumbs.get(*id).map(|t| t.id());
                            let icon_rect =                                Rect::from_min_size(pos2(x, cy - 12.0), vec2(24.0, 24.0));
                            // 图标底托：真渲染照片是透明底，加一块很淡的暖色圆角底把它从面板上托起来
                            painter.rect_filled(                                icon_rect,                                CornerRadius::same(5),                                Color32::from_rgba_unmultiplied(255, 238, 214, 13),                            );
                            if let Some(tid) = thumb_tex {
                                let tint = if visible {
                                    Color32::WHITE                                }
 else {
                                    Color32::from_white_alpha(70)                                }
;
                                painter.image(                                    tid,                                    icon_rect,                                    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),                                    tint,                                );
                            }
                            x += 28.0;
                            // F2 / 双击重命名：行内直接换成输入框（Enter / 失焦提交，Esc 取消）。
                            let mut editing_here = false;
                            if let Some((rid, buf)) = self.rename.as_mut() {
                                if *rid == *id {
                                    editing_here = true;
                                    let er = Rect::from_min_size(                                        pos2(x - 2.0, cy - 11.0),                                        vec2((rect.right() - x - 46.0).max(70.0), 22.0),                                    );
                                    let r = ui.put(                                        er,                                        TextEdit::singleline(buf)                                            .font(FontId::proportional(12.0))                                            .desired_width(f32::INFINITY),                                    );
                                    if !r.has_focus() {
                                        r.request_focus();
                                    }
                                    if r.lost_focus() {
                                        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                                            rename_cancel = true;
                                        }
 else {
                                            rename_done = Some((*id, buf.clone()));
                                        }
                                    }
                                }
                            }
                            if !editing_here {
                                painter.text(                                    pos2(x, cy),                                    Align2::LEFT_CENTER,                                    &name,                                    FontId::proportional(12.0),                                    if is_sel {
                                        theme.colors.text_1                                    }
 else {
                                        theme.colors.text_2                                    }
,                                );
                            }
                            painter.text(                                pos2(rect.right() - 10.0, cy),                                Align2::RIGHT_CENTER,                                format!("#{}", id),                                FontId::monospace(10.0),                                theme.colors.text_3,                            );
                            // 拖拽中：指针落在这一行 → 高亮成「放开就设为它的子实体」（不合法就红框 + 原因）
                            let over_this = dragging.is_some()                                && ptr_pos.map(|p| rect.contains(p)).unwrap_or(false);
                            if over_this {
                                drop_row = Some(*id);
                                let (col, tag) =                                    match reparent_block_reason(self.doc.scene(), &drag_group, Some(*id)) {
                                        None => (                                            theme.colors.accent,                                            format!("放开 → 设为 #{} 的子实体", id),                                        ),                                        Some(why) => (theme.colors.err, why),                                    }
;
                                painter.rect_stroke(                                    rect.shrink2(vec2(3.0, 1.0)),                                    CornerRadius::same(6),                                    Stroke::new(1.6_f32, col),                                    egui::StrokeKind::Inside,                                );
                                let g = painter.layout_no_wrap(tag, FontId::proportional(10.5), col);
                                let tr = Rect::from_min_size(                                    pos2(                                        (rect.right() - g.size().x - 14.0).max(rect.left() + 4.0),                                        cy - g.size().y * 0.5 - 1.0,                                    ),                                    g.size() + vec2(10.0, 2.0),                                );
                                painter.rect_filled(                                    tr,                                    CornerRadius::same(4),                                    Color32::from_rgba_unmultiplied(18, 14, 11, 214),                                );
                                painter.galley(tr.left_top() + vec2(5.0, 1.0), g, col);
                            }
                            // 资源页拖进来的东西悬在这一行上 → 高亮 + 提示「放开挂成子实体」。
                            if res_drag_active && ptr_pos.map(|p| rect.contains(p)).unwrap_or(false) {
                                res_hover_row = Some(*id);
                                painter.rect_stroke(                                    rect.shrink2(vec2(3.0, 1.0)),                                    CornerRadius::same(6),                                    Stroke::new(1.6_f32, theme.colors.accent),                                    egui::StrokeKind::Inside,                                );
                                let tag = match &res_drag_prefab {
                                    Some((_pn, pn_ent)) => format!(                                        "放开 → 实例化预制体到 #{} 下 · {} 实体",                                        id, pn_ent                                    ),                                    None => format!("放开 → 在 #{} {} 下面生成实体", id, name),                                }
;
                                let g = painter.layout_no_wrap(tag, FontId::proportional(10.5), theme.colors.accent);
                                let tr = Rect::from_min_size(                                    pos2(                                        (rect.right() - g.size().x - 14.0).max(rect.left() + 4.0),                                        cy - g.size().y * 0.5 - 1.0,                                    ),                                    g.size() + vec2(10.0, 2.0),                                );
                                painter.rect_filled(                                    tr,                                    CornerRadius::same(4),                                    Color32::from_rgba_unmultiplied(18, 14, 11, 214),                                );
                                painter.galley(tr.left_top() + vec2(5.0, 1.0), g, theme.colors.accent);
                            }
                            if dragging.is_none()                                && self.rename.as_ref().map(|(r, _)| r != id).unwrap_or(true)                            {
                                let mods = ui.input(|i| i.modifiers);
                                if resp.double_clicked() {
                                    rename_start = Some(*id);
                                }
 else if resp.clicked() {
                                    let click_pos = resp.interact_pointer_pos();
                                    if has_kids                                        && click_pos                                            .map(|p| caret_rect.contains(p))                                            .unwrap_or(false)                                    {
                                        collapse_toggle = Some(*id);
                                    }
 else if mods.ctrl || mods.command {
                                        toggle = Some(*id);
                                    }
 else if mods.shift {
                                        range = Some(*id);
                                    }
 else {
                                        click = Some(*id);
                                    }
                                }
                                if resp.drag_started() {
                                    drag_start = Some(*id);
                                }
                                let idv = *id;
                                let name_for_menu = name.clone();
                                resp.clone().context_menu(|ui| {
                                    ui.set_min_width(200.0);
                                    ui.label(                                        RichText::new(format!("#{} {}", idv, name_for_menu))                                            .size(11.0)                                            .color(theme.colors.text_3),                                    );
                                    // 预制体实例：显示链接来源（根自己或祖先带 prefab.source）。
                                    if let Some(pf_root) = self.instance_root_of(idv) {
                                        let pf_file = self                                            .prefab_source_of(pf_root)                                            .unwrap_or_default();
                                        let root_txt = if pf_root == idv {
                                            String::new()                                        }
 else {
                                            format!(                                                " · 根 #{} {}",                                                pf_root,                                                self.doc.scene().name(pf_root).unwrap_or("未命名")                                            )                                        }
;
                                        ui.label(                                            RichText::new(format!("预制体实例 ← {pf_file}{root_txt}"))                                                .size(11.0)                                                .color(theme.colors.accent),                                        );
                                    }
                                    ui.separator();
                                    if ui.button("重命名  F2").clicked() {
                                        act = Some((idv, TreeAct::Rename));
                                        ui.close_menu();
                                    }
                                    if has_kids {
                                        if ui                                            .button(if is_collapsed {
                                                "展开子件"                                            }
 else {
                                                "折叠子件"                                            }
)                                            .clicked()                                        {
                                            act = Some((idv, TreeAct::ToggleCollapse));
                                            ui.close_menu();
                                        }
                                    }
                                    let sib_parent = self.doc.scene().parent(idv);
                                    let sibs: Vec<EntityId> = match sib_parent {
                                        Some(p) => self.doc.scene().children(p).to_vec(),                                        None => self.doc.scene().roots(),                                    }
;
                                    let si = sibs.iter().position(|x| *x == idv).unwrap_or(0);
                                    if ui                                        .add_enabled(                                            sib_parent.is_some() && si > 0,                                            egui::Button::new("上移  Alt+↑"),                                        )                                        .clicked()                                    {
                                        act = Some((idv, TreeAct::MoveUp));
                                        ui.close_menu();
                                    }
                                    if ui                                        .add_enabled(                                            sib_parent.is_some() && si + 1 < sibs.len(),                                            egui::Button::new("下移  Alt+↓"),                                        )                                        .clicked()                                    {
                                        act = Some((idv, TreeAct::MoveDown));
                                        ui.close_menu();
                                    }
                                    ui.separator();
                                    if ui.button("复制  Ctrl+C").clicked() {
                                        act = Some((idv, TreeAct::Copy));
                                        ui.close_menu();
                                    }
                                    if ui                                        .add_enabled(                                            has_clip,                                            egui::Button::new(format!(                                                "粘贴为子实体（{} 个）",                                                clip_n                                            )),                                        )                                        .clicked()                                    {
                                        act = Some((idv, TreeAct::PasteInto));
                                        ui.close_menu();
                                    }
                                    if ui                                        .add_enabled(has_clip, egui::Button::new("粘贴（同级）"))                                        .clicked()                                    {
                                        act = Some((idv, TreeAct::PasteSibling));
                                        ui.close_menu();
                                    }
                                    if ui                                        .add_enabled(                                            self.doc.scene().parent(idv).is_some(),                                            egui::Button::new("移到根（取消父子）"),                                        )                                        .clicked()                                    {
                                        act = Some((idv, TreeAct::Detach));
                                        ui.close_menu();
                                    }
                                    ui.separator();
                                    if ui                                        .button("存为预制体…")                                        .on_hover_text(                                            "把这个实体（连同全部子孙）存成预制体 → assets/prefabs/<名字>.prefab\n不占撤销",                                        )                                        .clicked()                                    {
                                        act = Some((idv, TreeAct::SavePrefab));
                                        ui.close_menu();
                                    }
                                    if self.instance_root_of(idv).is_some() {
                                        let pf_file = self                                            .instance_root_of(idv)                                            .and_then(|r| self.prefab_source_of(r))                                            .unwrap_or_default();
                                        if ui                                            .button("从预制体刷新实例")                                            .on_hover_text(format!(                                                "重新读 assets/prefabs/{pf_file} → 替换这个实例的整棵子树\n保留：根名字 / 位置朝向缩放 / 父实体 + 组件覆写 · 1 个事务 = 1 步撤销"                                            ))                                            .clicked()                                        {
                                            act = Some((idv, TreeAct::RefreshPrefab));
                                            ui.close_menu();
                                        }
                                        if ui                                            .button("断开预制体链接")                                            .on_hover_text(format!(                                                "去掉实体上的预制体链接：实体原样保留，但之后不再随 {pf_file} 刷新（1 步撤销可还原）"                                            ))                                            .clicked()                                        {
                                            act = Some((idv, TreeAct::UnlinkPrefab));
                                            ui.close_menu();
                                        }
                                        let n_ov = self.prefab_overrides_of(idv).len();
                                        if ui                                            .add_enabled(                                                n_ov > 0,                                                egui::Button::new(if n_ov > 0 {
                                                    format!("将 {n_ov} 个覆写应用回模板")                                                }
 else {
                                                    "将覆写应用回模板（无覆写）".to_owned()                                                }
),                                            )                                            .on_hover_text(format!(                                                "把实例上改过的组件值写回 assets/prefabs/{pf_file} → 其它实例右键「从预制体刷新实例」就能吃到\n根的摆放（名字 / 位置）不写回 · 写盘不占撤销"                                            ))                                            .clicked()                                        {
                                            act = Some((idv, TreeAct::ApplyPrefabOverrides));
                                            ui.close_menu();
                                        }
                                    }
                                    if ui.button("聚焦  F").clicked() {
                                        act = Some((idv, TreeAct::Focus));
                                        ui.close_menu();
                                    }
                                    if ui.button("删除  Del").clicked() {
                                        act = Some((idv, TreeAct::Delete));
                                        ui.close_menu();
                                    }
                                }
);
                                // 悬停放大预览：直接看这张实体照片的大图。
                                if resp.hovered() {
                                    if let Some(tid) = thumb_tex {
                                        let tip_name = name.clone();
                                        let name_col = theme.colors.text_1;
                                        resp.on_hover_ui(|ui| {
                                            ui.label(                                                RichText::new(tip_name)                                                    .size(12.0)                                                    .color(name_col),                                            );
                                            ui.add(egui::Image::new(                                                egui::load::SizedTexture::new(                                                    tid,                                                    vec2(132.0, 132.0),                                                ),                                            ));
                                        }
);
                                    }
                                }
                            }
                        }
                        if shown == 0 {
                            ui.add_space(10.0);
                            let cleared = w::empty_steps(                                ui,                                theme,                                "没有匹配的实体",                                &["换个关键词，或清空搜索框"],                                "清空搜索",                            );
                            if cleared {
                                self.search.clear();
                            }
                        }
                        // 拖拽中：底部「移到根」落点（取消父子）
                        if dragging.is_some() {
                            ui.add_space(4.0);
                            let (zr, _) = ui.allocate_exact_size(                                vec2(ui.available_width(), 34.0),                                Sense::hover(),                            );
                            let zrect = zr.shrink2(vec2(8.0, 2.0));
                            let over = ptr_pos.map(|p| zr.contains(p)).unwrap_or(false);
                            let reason = reparent_block_reason(self.doc.scene(), &drag_group, None);
                            let ok = reason.is_none();
                            if over && ok {
                                drop_root = true;
                                ui.painter().rect_filled(                                    zrect,                                    CornerRadius::same(6),                                    Colors::alpha(theme.colors.accent, 36),                                );
                                ui.painter().rect_stroke(                                    zrect,                                    CornerRadius::same(6),                                    Stroke::new(1.6_f32, theme.colors.accent),                                    egui::StrokeKind::Inside,                                );
                            }
 else {
                                ui.painter().rect_stroke(                                    zrect,                                    CornerRadius::same(6),                                    Stroke::new(1.0_f32, Colors::alpha(theme.colors.line, 180)),                                    egui::StrokeKind::Inside,                                );
                            }
                            let (txt, col) = match &reason {
                                None => (                                    if over {
                                        "放开 → 移到根（取消父子）".to_owned()                                    }
 else {
                                        "拖到这里 → 移到根（取消父子）".to_owned()                                    }
,                                    if over {
 theme.colors.accent }
 else {
 theme.colors.text_3 }
,                                ),                                Some(r) => (format!("移到根：{r}"), theme.colors.text_3),                            }
;
                            ui.painter().text(                                zrect.center(),                                Align2::CENTER_CENTER,                                txt,                                FontId::proportional(11.0),                                col,                            );
                        }
                    }
);
            }
);
        if let Some(id) = collapse_toggle {
            self.toggle_collapsed(id);
        }
        if let Some(id) = rename_start {
            self.begin_rename(id);
        }
        if rename_cancel {
            self.rename = None;
        }
        if let Some((id, buf)) = rename_done {
            self.commit_rename(id, buf);
        }
        // 资源页的东西在场景树里松开 → 挂到指针所在行下面（空白处 = 场景根，默认落点）。
        if self.res_drag.is_some() && ptr_released {
            if let (Some(pos), Some(tr)) = (ptr_pos, tree_rect_out) {
                if tr.contains(pos) {
                    if let Some(d) = self.res_drag.take() {
                        self.drop_res(d, None, res_hover_row);
                    }
                }
            }
        }
        if let Some(id) = click {
            self.select(id);
        }
        if let Some(id) = toggle {
            self.toggle_select(id);
        }
        if let Some(id) = range {
            self.range_select(id);
        }
        if add_empty {
            self.spawn_new(SpawnKind::Empty, None);
        }
        if bulk_copy {
            self.copy_selected();
        }
        if bulk_paste {
            self.paste_clipboard();
        }
        if bulk_delete {
            self.despawn_selected();
        }
        if let Some((target, a)) = act {
            self.apply_tree_act(target, a);
        }
        if let Some(d) = drag_start {
            self.drag_src = Some(d);
        }
        if self.drag_src.is_some() {
            self.drag_pos = ptr_pos;
            if ptr_released {
                let src = self.drag_src.unwrap();
                let targets: Vec<EntityId> = if self.multi.contains(&src) {
                    self.top_selected_roots()
                } else {
                    vec![src]
                };
                if let Some(t) = drop_row {
                    if !(targets.len() == 1 && targets[0] == t) {
                        self.reparent_entities(&targets, Some(t));
                    }
                } else if drop_root {
                    self.reparent_entities(&targets, None);
                }
                self.drag_src = None;
                self.drag_pos = None;
            }
        }
    }
    /// 场景树右键菜单选中的动作。
    fn apply_tree_act(&mut self, target: EntityId, act: TreeAct) {
        match act {
            TreeAct::Copy => {
                if !self.multi.contains(&target) {
                    self.select(target);
                }
                self.copy_selected();
            }
            TreeAct::PasteInto => {
                if !self.multi.contains(&target) {
                    self.select(target);
                }
                self.paste_into(Some(target));
            }
            TreeAct::PasteSibling => {
                if !self.multi.contains(&target) {
                    self.select(target);
                }
                self.paste_clipboard();
            }
            TreeAct::Detach => {
                let targets = if self.multi.contains(&target) && self.multi.len() > 1 {
                    self.top_selected_roots()
                } else {
                    vec![target]
                };
                self.reparent_entities(&targets, None);
            }
            TreeAct::Delete => {
                if !self.multi.contains(&target) {
                    self.select(target);
                }
                self.despawn_selected();
            }
            TreeAct::Focus => {
                self.select(target);
                self.focus_selected();
            }
            TreeAct::Rename => {
                if !self.multi.contains(&target) {
                    self.select(target);
                }
                self.begin_rename(target);
            }
            TreeAct::SavePrefab => {
                if !self.multi.contains(&target) {
                    self.select(target);
                }
                self.begin_save_prefab(target);
            }
            TreeAct::RefreshPrefab => {
                let root = self.instance_root_of(target).unwrap_or(target);
                if !self.multi.contains(&root) {
                    self.select(target);
                }
                self.refresh_prefab_instance(root);
            }
            TreeAct::UnlinkPrefab => {
                let root = self.instance_root_of(target).unwrap_or(target);
                if !self.multi.contains(&root) {
                    self.select(target);
                }
                self.unlink_prefab(root);
            }
            TreeAct::ApplyPrefabOverrides => {
                let root = self.instance_root_of(target).unwrap_or(target);
                if !self.multi.contains(&root) {
                    self.select(target);
                }
                self.apply_overrides_to_template(root);
            }
            TreeAct::MoveUp => {
                if !self.multi.contains(&target) {
                    self.select(target);
                }
                self.reorder_sibling(target, -1);
                self.select(target);
                self.status = format!("上移 #{} 完成 · 撤销 {} 步", target, self.doc.undo_depth());
            }
            TreeAct::MoveDown => {
                if !self.multi.contains(&target) {
                    self.select(target);
                }
                self.reorder_sibling(target, 1);
                self.select(target);
                self.status = format!("下移 #{} 完成 · 撤销 {} 步", target, self.doc.undo_depth());
            }
            TreeAct::ToggleCollapse => {
                self.toggle_collapsed(target);
            }
        }
    }
    fn right_panel(
        &mut self,
        ctx: &egui::Context,
        theme: &Theme,
        shell: &mut crate::insp_pages::ShellCtx,
    ) {
        // 多选：右栏换成「多选检视器」（批量复制 / 粘贴 / 删除）
        if self.multi.len() > 1 {
            self.multi_inspector(ctx, theme, shell);
            return;
        }
        let Some(id) = self.selected() else {
            let tabs = crate::insp_pages::SCENE_TABS;
            let (wmin, wdef, wmax) = crate::insp_pages::right_panel_widths(ctx);
            egui::SidePanel::right("scene_inspector_v78b")
                .resizable(true)
                .default_width(wdef)
                .width_range(wmin..=wmax)
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| {
                    ui.set_min_width(ui.available_width()); // 撑满面板宽度，否则 egui 会把记忆宽度塌到 min
                    let full = ui.max_rect();
                    w::paint_panel_bg(ui, theme);
                    ui_kit::inspector::rail(ui, theme, shell.inspector, 0, &tabs, full);
                    let crect = ui_kit::inspector::content_rect(full);
                    let mut child = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(crect)
                            .layout(Layout::top_down(Align::Min)),
                    );
                    let ui = &mut child;
                    match crate::insp_pages::page_of(shell.inspector, 0, tabs.len()) {
                        ui_kit::inspector::Page::Builtin(0) => {
                            w::empty_hint(ui, theme, "没有选中实体", "在左侧场景树里点一个实体");
                        }
                        ui_kit::inspector::Page::Builtin(1) => {
                            crate::insp_pages::draw_rules_page(ui, theme, shell.rules, Some(&*self));
                        }
                        ui_kit::inspector::Page::Builtin(2) => {
                            let _ = crate::insp_pages::draw_map_page(ui, theme);
                        }
                        ui_kit::inspector::Page::Builtin(3) => {
                            crate::insp_pages::draw_libraries_page(ui, theme, &mut *shell.asset_libs);
                        }
                        ui_kit::inspector::Page::Builtin(4) => {
                            let _ = crate::insp_pages::draw_render_page(
                                ui,
                                theme,
                                &mut self.renderer.settings,
                                &self.renderer.hdri_status,
                                &self.renderer.probe_status,
                                self.renderer.pass_ms.get(),
                            );
                        }
                        ui_kit::inspector::Page::Builtin(_) => {
                            crate::insp_pages::draw_libraries_page(ui, theme, &mut *shell.asset_libs);
                        }
                        ui_kit::inspector::Page::Custom(ci) => {
                            ui_kit::inspector::custom_page(ui, theme, shell.inspector, 0, ci);
                        }
                    }
                });
            return;
        };
        let Some(ent) = self.doc.scene().entity(id) else {
            return;
        };
        let name = ent.name().unwrap_or("未命名").to_owned();
        let visible = ent.visible().unwrap_or(true);
        let tr = ent.transform().unwrap_or_else(|_| Transform::identity());
        // 外观（render.asset / render.half_mm）：单独一张「外观」卡编辑，不混进通用组件列表。
        let render_asset: Option<i64> = component_i64(ent, "render.asset");
        let render_half: Option<[i64; 3]> = match ent.component("render.half_mm") {
            Some(ComponentValue::Vec3i(a)) => Some(*a),
            _ => None,
        };
        // 组件克隆一份出来进闭包（值改完通过内核 SetComponent 写回，下一帧这里就是新值）。
        // prefab.source / prefab.base 是内部链接组件，不混在普通组件里显示 —— 在下面「预制体实例」卡里说明。
        let comps: Vec<(String, ComponentValue)> = ent
            .components()
            .iter()
            .filter(|(k, _)| {
                k.as_str() != PREFAB_BASE_COMP
                    && k.as_str() != PREFAB_SOURCE_COMP
                    && k.as_str() != "render.asset"
                    && k.as_str() != "render.half_mm"
            })
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let ancestors = self.doc.scene().parent(id);
        let thumb_id = self.thumbs.get(id).map(|t| t.id());
        // 改名缓冲：切换选中实体时同步一次
        if self.name_for != Some(id) {
            self.name_buf = name.clone();
            self.name_for = Some(id);
        }
        let mut pending: Option<String> = None;
        let mut spawn: Option<(SpawnKind, Option<EntityId>)> = None;
        let mut despawn = false;
        let mut reload = false;
        let mut do_vis: Option<bool> = None;
        let mut open_other = false;
        let mut save_as = false;
        {
            let k = self;
            let (wmin, wdef, wmax) = crate::insp_pages::right_panel_widths(ctx);
            egui::SidePanel::right("scene_inspector_v78b")
                .resizable(true)
                .default_width(wdef)
                .width_range(wmin..=wmax)
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| {
                    ui.set_min_width(ui.available_width()); // 撑满面板宽度，否则 egui 会把记忆宽度塌到 min
                    let full = ui.max_rect();
                    w::paint_panel_bg(ui, theme);
                    ui.painter().vline(
                        full.left() + 0.5,
                        full.y_range(),
                        Stroke::new(1.0_f32, theme.colors.line),
                    );
                    // v0.78.0：Blender 风格右栏（真实内核场景共用）
                    let sel_key: usize = format!("{id}").parse().unwrap_or(0);
                    ui_kit::inspector::follow_selection(shell.inspector, 0, sel_key);
                    let tabs = crate::insp_pages::SCENE_TABS;
                    ui_kit::inspector::rail(ui, theme, shell.inspector, 0, &tabs, full);
                    let crect = ui_kit::inspector::content_rect(full);
                    let mut child = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(crect)
                            .layout(Layout::top_down(Align::Min)),
                    );
                    let ui = &mut child;
                    match crate::insp_pages::page_of(shell.inspector, 0, tabs.len()) {
                        ui_kit::inspector::Page::Builtin(0) => {
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.add_space(12.0);
                        if let Some(tid) = thumb_id {
                            let (ir, _) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::hover());
                            ui.painter().image(                                tid,                                ir,                                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),                                Color32::WHITE,                            );
                        }
                        ui.label(                            RichText::new(&name)                                .size(13.0)                                .strong()                                .color(theme.colors.text_1),                        );
                        ui.label(                            RichText::new(format!("实体 #{:02}", id))                                .size(11.0)                                .color(theme.colors.text_3),                        );
                    }
);
                    ui.horizontal(|ui| {
                        ui.add_space(12.0);
                        let mut pin = shell.inspector.pinned;
                        ui_kit::inspector::pin_button(ui, theme, &mut pin);
                        shell.inspector.pinned = pin;
                        ui.label(w::dim(theme, if pin {
                            "已钉住：切换实体保持当前页"
                        } else {
                            "未钉住：切换实体回到属性页"
                        }));
                    });
                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        ui.add_space(12.0);
                        ui.scope(|ui| {
                            ui.set_width((ui.available_width() - 12.0).max(60.0));
                            let r = ui.add(                                TextEdit::singleline(&mut k.name_buf).desired_width(f32::INFINITY),                            );
                            if r.lost_focus() {
                                let trimmed = k.name_buf.trim().to_owned();
                                if !trimmed.is_empty() && trimmed != name {
                                    pending = Some(trimmed);
                                }
                            }
                        }
);
                    }
);
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.add_space(12.0);
                        let mut v = visible;
                        if ui                            .checkbox(&mut v, RichText::new("可见").size(11.5).color(theme.colors.text_2))                            .changed()                        {
                            do_vis = Some(v);
                        }
                        if let Some(pid) = ancestors {
                            ui.label(                                RichText::new(format!("父实体 #{}", pid))                                    .size(11.0)                                    .color(theme.colors.text_3),                            );
                        }
                    }
);
                    ui.add_space(6.0);
                    egui::ScrollArea::vertical()                        .id_salt("scene_inspector_body")                        .auto_shrink([false, false])                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.add_space(12.0);
                                ui.vertical(|ui| {
                                    ui.set_width((ui.available_width() - 12.0).max(100.0));
                                    // ── Transform（真实内核 transform；拖动走事务合并撤销）
                                    let mut en = true;
                                    let mut began = false;
                                    let mut ended = false;
                                    let mut tr_next: Option<Transform> = None;
                                    w::component_card(ui, theme, "Transform（mm / 度）", &mut en, |ui| {
                                        let mut t = tr.translation_mm;
                                        for (axis, col) in [                                            ("X", Color32::from_rgb(0xE0, 0x6C, 0x5C)),                                            ("Y", Color32::from_rgb(0x7F, 0xD9, 0x8F)),                                            ("Z", Color32::from_rgb(0x6E, 0x9B, 0xE8)),                                        ] {
                                            ui.horizontal(|ui| {
                                                w::prop_label(ui, theme, &format!("位置 {}", axis), 54.0);
                                                ui.label(                                                    RichText::new(axis).size(11.0).strong().color(col),                                                );
                                                let idx = match axis {
                                                    "X" => 0,                                                    "Y" => 1,                                                    _ => 2,                                                }
;
                                                let r = ui.add(                                                    DragValue::new(&mut t[idx])                                                        .speed(10.0)                                                        .range(-200_000..=200_000)                                                        .suffix(" mm"),                                                );
                                                if r.drag_started() {
                                                    began = true;
                                                }
                                                if r.changed() {
                                                    let mut next = tr;
                                                    next.translation_mm = t;
                                                    tr_next = Some(next);
                                                }
                                                if r.drag_stopped() {
                                                    ended = true;
                                                }
                                            }
);
                                        }
                                        let mut yaw = yaw_deg_from_q30(tr.rotation_q30);
                                        ui.horizontal(|ui| {
                                            w::prop_label(ui, theme, "偏航 Y", 54.0);
                                            let r = ui.add(                                                DragValue::new(&mut yaw)                                                    .speed(1.0)                                                    .range(-360.0..=360.0)                                                    .suffix("°"),                                            );
                                            if r.drag_started() {
                                                began = true;
                                            }
                                            if r.changed() {
                                                let mut next = tr;
                                                next.rotation_q30 = q30_from_yaw_deg(yaw);
                                                tr_next = Some(next);
                                            }
                                            if r.drag_stopped() {
                                                ended = true;
                                            }
                                        }
);
                                        let mut scale = tr.scale_q16[0] as f32 / Q16_ONE as f32;
                                        ui.horizontal(|ui| {
                                            w::prop_label(ui, theme, "统一缩放", 54.0);
                                            let r = ui.add(                                                DragValue::new(&mut scale)                                                    .speed(0.01)                                                    .range(0.05..=16.0)                                                    .suffix("×"),                                            );
                                            if r.drag_started() {
                                                began = true;
                                            }
                                            if r.changed() {
                                                let q = ((scale * Q16_ONE as f32).round() as i32).max(1);
                                                let mut next = tr;
                                                next.scale_q16 = [q, q, q];
                                                tr_next = Some(next);
                                            }
                                            if r.drag_stopped() {
                                                ended = true;
                                            }
                                        }
);
                                                                            }
);
                                    if began {
                                        k.begin_gesture("拖动 Transform");
                                    }
                                    if let Some(next) = tr_next {
                                        k.set_transform_live(id, next);
                                    }
                                    if ended {
                                        k.finish_gesture();
                                    }
                                    // ── 预制体实例（内核 prefab.source / prefab.base 链接）：覆写清单 + 还原 / 刷新 / 应用回模板
                                    if let Some(pf_root) = k.instance_root_of(id) {
                                        let pf_file = k.prefab_source_of(pf_root).unwrap_or_default();
                                        let items = k.prefab_overrides_of(pf_root);
                                        let base_hash = k.prefab_base_of(pf_root);
                                        let root_name = k                                            .doc                                            .scene()                                            .name(pf_root)                                            .unwrap_or("未命名")                                            .to_owned();
                                        let sel_name = k                                            .doc                                            .scene()                                            .name(id)                                            .unwrap_or("未命名")                                            .to_owned();
                                        let mut en_pf = true;
                                        let card_title = if items.is_empty() {
                                            "预制体实例 · 无覆写".to_owned()                                        }
 else {
                                            format!("预制体实例 · 覆写 {} 项", items.len())                                        }
;
                                        w::component_card(ui, theme, &card_title, &mut en_pf, |ui| {
                                            ui.label(                                                RichText::new(format!("← prefabs/{pf_file}"))                                                    .size(11.0)                                                    .monospace()                                                    .color(theme.colors.accent),                                            );
                                            let sub = if pf_root == id {
                                                format!("根 #{pf_root} {root_name}")                                            }
 else {
                                                format!("根 #{pf_root} {root_name} · 当前 #{} {sel_name} 是它的子孙", id)                                            }
;
                                            ui.label(w::dim(theme, sub));
                                            ui.label(w::dim(                                                theme,                                                match &base_hash {
                                                    Some(_h) => "根名字 / 位置朝向缩放是摆放，不算覆写".to_owned(),                                                    None => "无旧模板快照 → 下面按当前模板保守比对".to_owned(),                                                }
,                                            ));
                                            if items.is_empty() {
                                                ui.label(w::dim(theme, "实例和模板一致 —— 没有组件覆写"));
                                            }
                                            let mut revert_req: Option<(EntityId, String)> = None;
                                            for it in &items {
                                                let row_id = egui::Id::new(("pf_ov", id, it.local, it.component.as_str()));
                                                ui.push_id(row_id, |ui| {
                                                    // 两行式：第一行「#local 实体名 · 组件」+ 右侧「还原」；第二行缩进放「实例值 ← 模板值」（面板窄，放一行会把模板值挤没）
                                                    ui.horizontal(|ui| {
                                                        ui.label(                                                            RichText::new(format!(                                                                "#{} {} · {}",                                                                it.local,                                                                it.entity_name,                                                                short_comp_name(&it.component)                                                            ))                                                            .size(11.0)                                                            .monospace()                                                            .color(theme.colors.text_2),                                                        )                                                        .on_hover_text(format!(                                                            "模板实体 {} · 组件 {}",                                                            it.tmpl_name, it.component                                                        ));
                                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                            if ui                                                                .add(                                                                    egui::Button::new(                                                                        RichText::new("还原")                                                                            .size(10.5)                                                                            .color(theme.colors.accent),                                                                    )                                                                    .frame(false),                                                                )                                                                .on_hover_text(                                                                    "恢复成当前模板值（1 步撤销）",                                                                )                                                                .clicked()                                                            {
                                                                revert_req = Some((it.entity, it.component.clone()));
                                                            }
                                                        }
);
                                                    }
);
                                                    let val_txt = match (&it.instance, &it.template) {
                                                        (Some(v), Some(t)) => format!(                                                            "{} ← 模板 {}",                                                            summarize_value(v),                                                            summarize_value(t)                                                        ),                                                        (Some(v), None) => {
                                                            format!("{}（模板已无此组件）", summarize_value(v))                                                        }
                                                        (None, Some(t)) => {
                                                            format!("已删除（模板 {}）", summarize_value(t))                                                        }
                                                        (None, None) => "—".to_owned(),                                                    }
;
                                                    ui.horizontal(|ui| {
                                                        ui.add_space(16.0);
                                                        ui.add(                                                            egui::Label::new(                                                                RichText::new(val_txt)                                                                    .size(10.5)                                                                    .monospace()                                                                    .color(theme.colors.warn),                                                            )                                                            .wrap()                                                            .selectable(false),                                                        );
                                                    }
);
                                                    ui.add_space(2.0);
                                                }
);
                                            }
                                            if items.iter().any(|it| it.conservative) {
                                                ui.label(                                                    RichText::new(                                                        "⚠ 无旧模板快照：以上按当前模板保守比对（实例值 ≠ 当前模板即列为覆写）",                                                    )                                                    .size(10.5)                                                    .color(theme.colors.warn),                                                );
                                            }
                                            if let Some((eid, comp)) = revert_req {
                                                let _ = k.revert_prefab_override(pf_root, eid, &comp);
                                            }
                                            ui.add_space(2.0);
                                            ui.horizontal_wrapped(|ui| {
                                                if w::chip(ui, theme, "从预制体刷新实例", false)                                                    .on_hover_text(                                                        "重新读磁盘模板 → 替换这棵子树（含嵌套实例）+ 回放覆写 · 1 步撤销",                                                    )                                                    .clicked()                                                {
                                                    let _ = k.refresh_prefab_instance(pf_root);
                                                }
                                                let n_ov = items.len();
                                                if w::chip(ui, theme, "全部还原", false)                                                    .on_hover_text("把上面列出的覆写一次还原成模板值（1 步撤销）")                                                    .clicked()                                                {
                                                    let _ = k.revert_all_prefab_overrides(pf_root);
                                                }
                                                if w::chip(                                                    ui,                                                    theme,                                                    &format!("应用覆写回模板（{n_ov}）"),                                                    false,                                                )                                                .on_hover_text(                                                    "把实例改过的组件值写回 .prefab（根名字 / 位置不写回）· 写盘不占撤销",                                                )                                                .clicked()                                                {
                                                    let _ = k.apply_overrides_to_template(pf_root);
                                                }
                                                if w::chip(ui, theme, "断开链接", false)                                                    .on_hover_text(                                                        "去掉预制体链接：实体保留，不再随模板刷新（1 步撤销）",                                                    )                                                    .clicked()                                                {
                                                    let _ = k.unlink_prefab(pf_root);
                                                }
                                            }
);
                                        }
);
                                    }
                                    // ── 外观：材质色块 + 材质下拉 + 尺寸三轴（render.asset / render.half_mm 专用卡）
                                    if render_asset.is_some() || render_half.is_some() {
                                        let mut en_ap = true;
                                        w::component_card(ui, theme, "外观", &mut en_ap, |ui| {
                                            ui.spacing_mut().item_spacing.y = 5.0;
                                            if let Some(cur) = render_asset {
                                                ui.horizontal(|ui| {
                                                    w::prop_label(ui, theme, "材质", 46.0);
                                                    let (sw, _) = ui.allocate_exact_size(
                                                        vec2(18.0, 18.0),
                                                        Sense::hover(),
                                                    );
                                                    ui.painter().rect_filled(
                                                        sw,
                                                        CornerRadius::same(4),
                                                        asset_swatch(Some(cur)),
                                                    );
                                                    ui.painter().rect_stroke(
                                                        sw,
                                                        CornerRadius::same(4),
                                                        Stroke::new(1.0_f32, theme.colors.line_strong),
                                                        egui::StrokeKind::Inside,
                                                    );
                                                    let mut next_asset: Option<i64> = None;
                                                    egui::ComboBox::from_id_salt((
                                                        "appearance_asset",
                                                        id,
                                                    ))
                                                    .width(186.0)
                                                    .selected_text(
                                                        RichText::new(format!(
                                                            "{} · {}",
                                                            cur,
                                                            asset_label(cur)
                                                        ))
                                                        .size(11.0),
                                                    )
                                                    .show_ui(ui, |ui| {
                                                        for (a, tone) in ASSET_CHOICES {
                                                            if ui
                                                                .selectable_label(
                                                                    cur == *a,
                                                                    format!("{a} · {tone}"),
                                                                )
                                                                .clicked()
                                                                && cur != *a
                                                            {
                                                                next_asset = Some(*a);
                                                            }
                                                        }
                                                    });
                                                    if let Some(a) = next_asset {
                                                        if k.apply(SceneEditCommand::SetComponent {
                                                            entity: id,
                                                            name: "render.asset".to_owned(),
                                                            value: ComponentValue::Int(a),
                                                        }) {
                                                            k.status = format!(
                                                                "外观材质 → {} · {}",
                                                                a,
                                                                asset_label(a)
                                                            );
                                                        }
                                                    }
                                                });
                                                ui.label(w::dim(
                                                    theme,
                                                    format!(
                                                        "材质编号 {} · 视口与缩略图共用同一材质色",
                                                        cur
                                                    ),
                                                ));
                                            }
                                            if let Some(mut v) = render_half {
                                                let mut began = false;
                                                let mut changed = false;
                                                let mut ended = false;
                                                ui.horizontal(|ui| {
                                                    w::prop_label(ui, theme, "尺寸", 46.0);
                                                    ui.vertical(|ui| {
                                                        ui.spacing_mut().item_spacing.y = 3.0;
                                                        for (i, (ax, col)) in [
                                                            ("X", Color32::from_rgb(0xE0, 0x6C, 0x5C)),
                                                            ("Y", Color32::from_rgb(0x7F, 0xD9, 0x8F)),
                                                            ("Z", Color32::from_rgb(0x6E, 0x9B, 0xE8)),
                                                        ]
                                                        .into_iter()
                                                        .enumerate()
                                                        {
                                                            ui.horizontal(|ui| {
                                                                ui.label(
                                                                    RichText::new(ax)
                                                                        .size(11.0)
                                                                        .strong()
                                                                        .color(col),
                                                                );
                                                                let r = ui.add(
                                                                    DragValue::new(&mut v[i])
                                                                        .speed(10.0)
                                                                        .range(1..=200_000)
                                                                        .suffix(" mm"),
                                                                );
                                                                began |= r.drag_started();
                                                                changed |= r.changed();
                                                                ended |= r.drag_stopped();
                                                            });
                                                        }
                                                    });
                                                });
                                                if began {
                                                    k.begin_gesture("编辑外观尺寸");
                                                }
                                                if changed {
                                                    k.apply_live(SceneEditCommand::SetComponent {
                                                        entity: id,
                                                        name: "render.half_mm".to_owned(),
                                                        value: ComponentValue::Vec3i(v),
                                                    });
                                                }
                                                if ended {
                                                    k.finish_gesture();
                                                }
                                                ui.label(w::dim(
                                                    theme,
                                                    format!(
                                                        "整尺寸 {:.2} × {:.2} × {:.2} m（半尺寸 × 2）",
                                                        v[0] as f32 * 2.0 / 1000.0,
                                                        v[1] as f32 * 2.0 / 1000.0,
                                                        v[2] as f32 * 2.0 / 1000.0
                                                    ),
                                                ));
                                            }
                                        });
                                    }
                                    // ── 真实组件 · 可编辑（每个控件都直接走内核 SetComponent / RemoveComponent，
                    //    拖数值时整段拖动合并成 1 步撤销；改完视口 + 缩略图即刷）
                    let mut en2 = true;
                    w::component_card(                        ui,                        theme,                        &format!(                            "组件 {} · 可编辑", comps.len()                        ),                        &mut en2,                        |ui| {
                            for (cname, cval) in &comps {
                                ui.horizontal(|ui| {
                                    ui.scope(|ui| {
                                        w::prop_label(ui, theme, &short_comp_name(cname), 92.0);
                                    }
)                                    .response                                    .on_hover_text(format!("{}（组件名）", cname));
                                    let is_core = matches!(cname.as_str(), "name" | "transform" | "visible");
                                    match cval {
                                        ComponentValue::Bool(b) => {
                                            let mut v = *b;
                                            let label = RichText::new(if v {
 "true" }
 else {
 "false" }
)                                                .size(11.0)                                                .monospace();
                                            if ui.checkbox(&mut v, label).changed() {
                                                k.apply(SceneEditCommand::SetComponent {
                                                    entity: id,                                                    name: cname.clone(),                                                    value: ComponentValue::Bool(v),                                                }
);
                                            }
                                        }
                                        ComponentValue::Int(iv) if cname == "render.asset" => {
                                            let cur = *iv;
                                            egui::ComboBox::from_id_salt(("asset_combo", id))                                                .width(148.0)                                                .selected_text(                                                    RichText::new(format!("{} · {}", cur, asset_label(cur)))                                                        .size(11.0),                                                )                                                .show_ui(ui, |ui| {
                                                    for (a, tone) in ASSET_CHOICES {
                                                        if ui                                                            .selectable_label(cur == *a, format!("{} · {}", a, tone))                                                            .clicked()                                                            && cur != *a                                                        {
                                                            k.apply(SceneEditCommand::SetComponent {
                                                                entity: id,                                                                name: cname.clone(),                                                                value: ComponentValue::Int(*a),                                                            }
);
                                                        }
                                                    }
                                                }
);
                                        }
                                        ComponentValue::Int(iv) => {
                                            let mut v = *iv;
                                            // 范围给满 i64：之前写死 ±1e9 会把 patrol.period_ns=12000000000 这类大整数
                                            // 一显示就夹成 1e9 再写回内核（打开检视器就把场景数据改坏）
                                            let r = ui.add(                                                DragValue::new(&mut v)                                                    .speed(1.0)                                                    .range(i64::MIN..=i64::MAX)                                                    .suffix(" int"),                                            );
                                            if r.drag_started() {
                                                k.begin_gesture(&format!("编辑组件 {}", cname));
                                            }
                                            if r.changed() {
                                                k.apply_live(SceneEditCommand::SetComponent {
                                                    entity: id,                                                    name: cname.clone(),                                                    value: ComponentValue::Int(v),                                                }
);
                                            }
                                            if r.drag_stopped() {
                                                k.finish_gesture();
                                            }
                                        }
                                        ComponentValue::Float(fv) => {
                                            let mut v = *fv;
                                            let r = ui.add(DragValue::new(&mut v).speed(0.01));
                                            if r.drag_started() {
                                                k.begin_gesture(&format!("编辑组件 {}", cname));
                                            }
                                            if r.changed() && v.is_finite() {
                                                k.apply_live(SceneEditCommand::SetComponent {
                                                    entity: id,                                                    name: cname.clone(),                                                    value: ComponentValue::Float(v),                                                }
);
                                            }
                                            if r.drag_stopped() {
                                                k.finish_gesture();
                                            }
                                        }
                                        ComponentValue::Vec3i(a) => {
                                            let mut v = *a;
                                            let mut began = false;
                                            let mut changed = false;
                                            let mut ended = false;
                                            ui.horizontal(|ui| {
                                                ui.spacing_mut().item_spacing.x = 3.0;
                                                for (i, ax) in ["X", "Y", "Z"].iter().enumerate() {
                                                    let r = ui.add_sized(                                                        [46.0, 20.0],                                                        DragValue::new(&mut v[i])                                                            .speed(10.0)                                                            .prefix(format!("{} ", ax)),                                                    );
                                                    began |= r.drag_started();
                                                    changed |= r.changed();
                                                    ended |= r.drag_stopped();
                                                }
                                            }
);
                                            if began {
                                                k.begin_gesture(&format!("编辑组件 {}", cname));
                                            }
                                            if changed {
                                                k.apply_live(SceneEditCommand::SetComponent {
                                                    entity: id,                                                    name: cname.clone(),                                                    value: ComponentValue::Vec3i(v),                                                }
);
                                            }
                                            if ended {
                                                k.finish_gesture();
                                            }
                                        }
                                        ComponentValue::Text(t) => {
                                            let is_hex32 = t.len() == 32 && t.chars().all(|c| c.is_ascii_hexdigit());
                                            if is_hex32 {
                                                // 贴图 / 模型 GUID（32 位十六进制）：只读短码 + 悬停看全文
                                                ui.label(                                                    RichText::new(format!("{}…{}", &t[..6], &t[28..]))                                                        .size(11.0)                                                        .monospace()                                                        .color(theme.colors.text_2),                                                )                                                .on_hover_text(format!("GUID 32 hex：{}", t));
                                            }
 else {
                                                let mut s = t.clone();
                                                let r = ui.add(                                                    TextEdit::singleline(&mut s)                                                        .font(FontId::monospace(11.0))                                                        .desired_width(142.0),                                                );
                                                if r.lost_focus() && r.changed() {
                                                    k.apply(SceneEditCommand::SetComponent {
                                                        entity: id,                                                        name: cname.clone(),                                                        value: ComponentValue::Text(s),                                                    }
);
                                                }
                                            }
                                        }
                                        other => {
                                            ui.label(                                                RichText::new(summarize_value(other))                                                    .size(11.0)                                                    .monospace()                                                    .color(theme.colors.text_2),                                            );
                                        }
                                    }
                                    if !is_core {
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            if ui                                                .add(                                                    Button::new(                                                        RichText::new("✕")                                                            .size(10.0)                                                            .color(theme.colors.text_3),                                                    )                                                    .frame(false),                                                )                                                .on_hover_text(format!(                                                    "移除组件 {}（可撤销）",                                                    cname                                                ))                                                .clicked()                                            {
                                                k.apply(SceneEditCommand::RemoveComponent {
                                                    entity: id,                                                    name: cname.clone(),                                                }
);
                                            }
                                        }
);
                                    }
                                }
);
                            }
                            ui.add_space(2.0);
ui.horizontal(|ui| {
                                w::prop_label(ui, theme, "＋ 加组件", 92.0);
                                let r = ui.add(
                                    TextEdit::singleline(&mut k.add_comp_buf)
                                        .hint_text("组件名，如 spin.rate_mdeg_s")
                                        .font(FontId::monospace(11.0))
                                        .desired_width(140.0),
                                );
                                let enter =
                                    r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                if w::chip(ui, theme, "加", false).clicked() || enter {
                                    let n = k.add_comp_buf.trim().to_owned();
                                    if !n.is_empty() {
                                        // 插件组件：默认值来自 plugin.toml 的 [[components]]；没有就按组件名猜
                                        let plugin_hit = k.plugin_comp_value(&n).is_some();
                                        let val = k
                                            .plugin_comp_value(&n)
                                            .unwrap_or_else(|| default_comp_value(&n));
                                        if k.apply(SceneEditCommand::SetComponent {
                                            entity: id,
                                            name: n.clone(),
                                            value: val.clone(),
                                        }) {
                                            k.status = format!(
                                                "已给 #{} 加上{}组件 {} = {}",
                                                id,
                                                if plugin_hit { "插件" } else { "" },
                                                n,
                                                summarize_value(&val)
                                            );
                                        }
                                        k.add_comp_buf.clear();
                                    }
                                }
                            });
                            ui.horizontal_wrapped(|ui| {
                                for n in ["collectible", "spin.rate_mdeg_s", "patrol.radius_mm", "render.half_mm"] {
                                    if ui
                                        .add(
                                            Button::new(
                                                RichText::new(format!("＋{}", n))
                                                    .size(10.0)
                                                    .color(theme.colors.text_3),
                                            )
                                            .frame(false),
                                        )
                                        .on_hover_text(format!(
                                            "加组件 {}（默认值 {}）",
                                            n,
                                            summarize_value(&default_comp_value(n))
                                        ))
                                        .clicked()
                                    {
                                        let val = default_comp_value(n);
                                        if k.apply(SceneEditCommand::SetComponent {
                                            entity: id,
                                            name: n.to_owned(),
                                            value: val,
                                        }) {
                                            k.status = format!("已给 #{} 加上组件 {}", id, n);
                                        }
                                    }
                                }
                                // 插件组件（启用插件在 plugin.toml 的 [[components]] 里声明的模板）：
                                // 芯片用强调色区分，加的时候默认值直接来自清单
                                let plugin_chips = k.plugin_comps.clone();
                                for (cname, cdef, csum, cplugin) in &plugin_chips {
                                    let tip = if csum.trim().is_empty() {
                                        format!(
                                            "插件组件（{}）· 默认值 {}",
                                            cplugin,
                                            summarize_value(cdef)
                                        )
                                    } else {
                                        format!(
                                            "插件组件（{}）· {} · 默认值 {}",
                                            cplugin,
                                            csum.trim(),
                                            summarize_value(cdef)
                                        )
                                    };
                                    if ui
                                        .add(
                                            Button::new(
                                                RichText::new(format!("＋{}", cname))
                                                    .size(10.0)
                                                    .color(theme.colors.accent),
                                            )
                                            .frame(false),
                                        )
                                        .on_hover_text(tip)
                                        .clicked()
                                    {
                                        if k.apply(SceneEditCommand::SetComponent {
                                            entity: id,
                                            name: cname.clone(),
                                            value: cdef.clone(),
                                        }) {
                                            k.status = format!(
                                                "已给 #{} 加上插件组件 {} = {}（来自插件 {}）",
                                                id,
                                                cname,
                                                summarize_value(cdef),
                                                cplugin
                                            );
                                        }
                                    }
                                }
                            });
                        }
,                    );
                                    ui.add_space(2.0);
                                    ui.horizontal_wrapped(|ui| {
                                        if w::chip(ui, theme, "＋ 空实体", false)                                            .on_hover_text("新建空实体")                                            .clicked()                                        {
                                            spawn = Some((SpawnKind::Empty, None));
                                        }
                                        if w::chip(ui, theme, "＋ 方块", false)                                            .on_hover_text("新建方块")                                            .clicked()                                        {
                                            spawn = Some((SpawnKind::Cube, None));
                                        }
                                        if w::chip(ui, theme, "＋ 子实体", false)                                            .on_hover_text("挂到当前选中实体下面")                                            .clicked()                                        {
                                            spawn = Some((SpawnKind::Empty, Some(id)));
                                        }
                                        if w::chip(ui, theme, "删除实体", false).clicked() {
                                            despawn = true;
                                        }
                                    }
);
                                    ui.add_space(8.0);
                                    let mut en3 = true;
                                    w::component_card(ui, theme, "场景文件", &mut en3, |ui| {
                                        ui.label(w::body_small(theme, k.file_name()));
                                        ui.label(w::dim(                                            theme,                                            format!(                                                "{} 实体 · {} 组件 · 撤销 {} 步 / 重做 {} 步",                                                k.entity_count(),                                                k.component_count(),                                                k.doc.undo_depth(),                                                k.doc.redo_depth()                                            ),                                        ));
                                        if w::chip(ui, theme, "从源资产重新载入（丢弃改动）", false).clicked() {
                                            reload = true;
                                        }
                                        ui.add_space(4.0);
                                        ui.horizontal_wrapped(|ui| {
                                            if w::chip(ui, theme, "打开其它 .scene…", false)                                                .on_hover_text("Ctrl+O · 打开另一个 .scene")                                                .clicked()                                            {
                                                open_other = true;
                                            }
                                            if w::chip(ui, theme, "另存为…", false)                                                .on_hover_text("Ctrl+Shift+S · 把当前场景写到新的 .scene 文件")                                                .clicked()                                            {
                                                save_as = true;
                                            }
                                        }
);
                                        ui.label(w::dim(                                            theme,                                            format!("源：{}", k.source.display()),                                        ));
                                    }
);
                                    ui.add_space(12.0);
                                }
);
                            }
);
                        }
);
                    if let Some(new_name) = pending {
                        k.apply(SceneEditCommand::SetName {
                            entity: id,                            name: new_name,                        }
);
                    }
                    if let Some(v) = do_vis {
                        k.apply(SceneEditCommand::SetVisible {
                            entity: id,                            visible: v,                        }
);
                    }
                    if let Some((kind, parent)) = spawn {
                        k.spawn_new(kind, parent);
                    }
                    if despawn {
                        k.despawn_selected();
                    }
                    if reload {
                        if let Ok(fresh) = KernelScene::open_work(                            &k.source,                            k.path.parent().unwrap_or(Path::new(".")),                        ) {
                            *k = fresh;
                        }
                    }
                    if open_other {
                        k.begin_open_other();
                    }
                    if save_as {
                        k.begin_save_as();
                    }
                        }
                        ui_kit::inspector::Page::Builtin(1) => {
                            crate::insp_pages::draw_rules_page(ui, theme, shell.rules, Some(&*k));
                        }
                        ui_kit::inspector::Page::Builtin(2) => {
                            let _ = crate::insp_pages::draw_map_page(ui, theme);
                        }
                        ui_kit::inspector::Page::Builtin(3) => {
                            crate::insp_pages::draw_libraries_page(ui, theme, &mut *shell.asset_libs);
                        }
                        ui_kit::inspector::Page::Builtin(4) => {
                            let _ = crate::insp_pages::draw_render_page(
                                ui,
                                theme,
                                &mut k.renderer.settings,
                                &k.renderer.hdri_status,
                                &k.renderer.probe_status,
                                k.renderer.pass_ms.get(),
                            );
                        }
                        ui_kit::inspector::Page::Builtin(_) => {
                            crate::insp_pages::draw_libraries_page(ui, theme, &mut *shell.asset_libs);
                        }
                        ui_kit::inspector::Page::Custom(ci) => {
                            ui_kit::inspector::custom_page(ui, theme, shell.inspector, 0, ci);
                        }
                    }
                }
);
        }
    }
    /// 多选时的右栏：已选列表 + 批量操作（复制 / 粘贴 / 删除 / 取消多选）。
    fn multi_inspector(
        &mut self,
        ctx: &egui::Context,
        theme: &Theme,
        shell: &mut crate::insp_pages::ShellCtx,
    ) {
        let list = self.selected_list();
        let mut click: Option<EntityId> = None;
        let mut do_copy = false;
        let mut do_paste = false;
        let mut do_delete = false;
        let mut do_collapse = false;
        let mut do_clear = false;
        let has_clip = self.clip.is_some();
        let clip_txt = match &self.clip {
            Some(c) => format!("剪贴板：{} 个实体", c.count),
            None => "剪贴板是空的（Ctrl+C 复制选中）".to_owned(),
        };
        let thumbs: Vec<Option<egui::TextureId>> = list
            .iter()
            .map(|id| self.thumbs.get(*id).map(|t| t.id()))
            .collect();
        {
            let k: &mut KernelScene = &mut *self;
            let (wmin, wdef, wmax) = crate::insp_pages::right_panel_widths(ctx);
            egui::SidePanel::right("scene_inspector_v78b")
                .resizable(true)
                .default_width(wdef)
                .width_range(wmin..=wmax)
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| {
                    ui.set_min_width(ui.available_width()); // 撑满面板宽度，否则 egui 会把记忆宽度塌到 min
                    let full = ui.max_rect();
                    w::paint_panel_bg(ui, theme);
                    ui.painter().vline(
                        full.left() + 0.5,
                        full.y_range(),
                        Stroke::new(1.0_f32, theme.colors.line),
                    );
                    ui_kit::inspector::follow_selection(shell.inspector, 0, usize::MAX - 1);
                    let tabs = crate::insp_pages::SCENE_TABS;
                    ui_kit::inspector::rail(ui, theme, shell.inspector, 0, &tabs, full);
                    let crect = ui_kit::inspector::content_rect(full);
                    let mut child = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(crect)
                            .layout(Layout::top_down(Align::Min)),
                    );
                    let ui = &mut child;
                    match crate::insp_pages::page_of(shell.inspector, 0, tabs.len()) {
                        ui_kit::inspector::Page::Builtin(0) => {
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.add_space(12.0);
                        ui.label(                            RichText::new(format!("已选 {} 个实体", list.len()))                                .size(13.0)                                .strong()                                .color(theme.colors.text_1),                        );
                        ui.label(                            RichText::new("多选")                                .size(11.0)                                .color(theme.colors.text_3),                        );
                    }
);
                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        ui.add_space(12.0);
                        ui.label(w::dim(theme, "Ctrl+点 加选/减选 · Shift+点 连选 · Esc 退多选"));
                    }
);
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.add_space(10.0);
                        if w::chip(ui, theme, &format!("复制 {} 个", list.len()), false)                            .on_hover_text("Ctrl+C · 拷贝到剪贴板（含各自子树）")                            .clicked()                        {
                            do_copy = true;
                        }
                        if has_clip {
                            if w::chip(ui, theme, "粘贴", false)                                .on_hover_text("Ctrl+V · 粘贴成主选中的兄弟")                                .clicked()                            {
                                do_paste = true;
                            }
                        }
                        if w::chip(ui, theme, "删除", false)                            .on_hover_text("Del · 批量删除（1 个事务 = 1 步撤销）")                            .clicked()                        {
                            do_delete = true;
                        }
                        if w::chip(ui, theme, "退多选", false)                            .on_hover_text("Esc · 只保留主选中")                            .clicked()                        {
                            do_collapse = true;
                        }
                        if w::chip(ui, theme, "全部取消", false)                            .on_hover_text("清空选中")                            .clicked()                        {
                            do_clear = true;
                        }
                    }
);
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.add_space(12.0);
                        ui.label(RichText::new(&clip_txt).size(11.0).color(theme.colors.text_3));
                    }
);
                    ui.add_space(6.0);
                    ui.separator();
                    egui::ScrollArea::vertical()                        .id_salt("scene_multi_body")                        .auto_shrink([false, false])                        .show(ui, |ui| {
                            ui.add_space(4.0);
                            for (i, id) in list.iter().enumerate() {
                                let ent = k.doc.scene().entity(*id);
                                let name = ent.and_then(|e| e.name()).unwrap_or("未命名").to_owned();
                                let is_primary = k.doc.selection() == Some(*id);
                                let (rect, resp) = ui.allocate_exact_size(                                    vec2(ui.available_width(), 30.0),                                    Sense::click(),                                );
                                let painter = ui.painter_at(rect);
                                let cy = rect.center().y;
                                if is_primary {
                                    painter.rect_filled(                                        rect.shrink2(vec2(6.0, 1.0)),                                        CornerRadius::same(5),                                        Colors::alpha(theme.colors.accent, 40),                                    );
                                }
 else if resp.hovered() {
                                    painter.rect_filled(                                        rect.shrink2(vec2(6.0, 1.0)),                                        CornerRadius::same(5),                                        theme.colors.bg_hover,                                    );
                                }
                                let icon_rect = Rect::from_min_size(                                    pos2(rect.left() + 12.0, cy - 11.0),                                    vec2(22.0, 22.0),                                );
                                painter.rect_filled(                                    icon_rect,                                    CornerRadius::same(5),                                    Color32::from_rgba_unmultiplied(255, 238, 214, 13),                                );
                                if let Some(Some(tid)) = thumbs.get(i) {
                                    painter.image(                                        *tid,                                        icon_rect,                                        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),                                        Color32::WHITE,                                    );
                                }
                                painter.text(                                    pos2(rect.left() + 42.0, cy),                                    Align2::LEFT_CENTER,                                    &name,                                    FontId::proportional(12.0),                                    theme.colors.text_1,                                );
                                painter.text(                                    pos2(rect.right() - 10.0, cy),                                    Align2::RIGHT_CENTER,                                    format!("#{}", id),                                    FontId::monospace(10.0),                                    theme.colors.text_3,                                );
                                if resp.clicked() {
                                    click = Some(*id);
                                }
                            }
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                ui.add_space(12.0);
                                ui.label(w::dim(                                    theme,                                    "拖场景树里的行到另一行 = 改父子；拖到底部「移到根」= 取消父子。",                                ));
                            }
);
                        }
);

                }
                        ui_kit::inspector::Page::Builtin(1) => {
                            crate::insp_pages::draw_rules_page(ui, theme, shell.rules, Some(k));
                        }
                        ui_kit::inspector::Page::Builtin(2) => {
                            let _ = crate::insp_pages::draw_map_page(ui, theme);
                        }
                        ui_kit::inspector::Page::Builtin(3) => {
                            crate::insp_pages::draw_libraries_page(ui, theme, &mut *shell.asset_libs);
                        }
                        ui_kit::inspector::Page::Builtin(4) => {
                            let _ = crate::insp_pages::draw_render_page(
                                ui,
                                theme,
                                &mut k.renderer.settings,
                                &k.renderer.hdri_status,
                                &k.renderer.probe_status,
                                k.renderer.pass_ms.get(),
                            );
                        }
                        ui_kit::inspector::Page::Builtin(_) => {
                            crate::insp_pages::draw_libraries_page(ui, theme, &mut *shell.asset_libs);
                        }
                        ui_kit::inspector::Page::Custom(ci) => {
                            ui_kit::inspector::custom_page(ui, theme, shell.inspector, 0, ci);
                        }
                    }
                }
);
        }
        if let Some(id) = click {
            self.select(id);
        }
        if do_copy {
            self.copy_selected();
        }
        if do_paste {
            self.paste_clipboard();
        }
        if do_delete {
            self.despawn_selected();
        }
        if do_collapse {
            self.escape_multi();
        }
        if do_clear {
            self.clear_selection();
        }
    }
    fn center(&mut self, ctx: &egui::Context, theme: &Theme, zen: bool) {
        let mut act_undo = false;
        let mut act_redo = false;
        let mut act_save = false;
        let mut act_reset = false;
        let mut act_cube = false;
        let mut act_open = false;
        let mut act_save_as = false;
        let mut act_run = false;
        egui::CentralPanel::default()            .frame(egui::Frame::NONE)            .show(ctx, |ui| {
                w::paint_canvas_bg(ui, theme);
                if !zen {
                    ui.allocate_ui_with_layout(                        vec2(ui.available_width(), 30.0),                        Layout::left_to_right(Align::Center),                        |ui| {
                            ui.add_space(8.0);
                            w::chip(ui, theme, &format!("{}   ×", self.file_name()), true);
                            ui.separator();
                            if w::chip(ui, theme, "打开…", false)                                .on_hover_text("Ctrl+O · 打开另一个 .scene")                                .clicked()                            {
                                act_open = true;
                            }
                            if w::chip(ui, theme, "保存", false)                                .on_hover_text("Ctrl+S · 保存到工程 assets/scenes")                                .clicked()                            {
                                act_save = true;
                            }
                            if w::chip(ui, theme, "另存为…", false)                                .on_hover_text("Ctrl+Shift+S · 把当前场景写到新的 .scene 文件")                                .clicked()                            {
                                act_save_as = true;
                            }
                            ui.separator();
                            if w::chip(ui, theme, "撤销", false).clicked() {
                                act_undo = true;
                            }
                            if w::chip(ui, theme, "重做", false).clicked() {
                                act_redo = true;
                            }
                            ui.separator();
                            if w::chip(ui, theme, "＋ 方块", false).clicked() {
                                act_cube = true;
                            }
                            if w::chip(ui, theme, "复位视角", false).clicked() {
                                act_reset = true;
                            }
                            ui.separator();
                            if w::chip(ui, theme, "▶ 运行", false)                                .on_hover_text(                                    "把当前场景（含未保存编辑）交给游戏窗口单独运行（不关编辑器）",                                )                                .clicked()                            {
                                act_run = true;
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.add_space(10.0);
                                let dirty = if self.dirty {
 "● 未保存" }
 else {
 "已保存" }
;
                                let sel_txt = if self.multi.len() > 1 {
                                    format!(" · 已选 {} 个", self.multi.len())                                }
 else {
                                    String::new()                                }
;
                                ui.label(                                    RichText::new(format!("场景{}{}", sel_txt, format!(" · {}", dirty)))                                        .size(11.0)                                        .color(if self.dirty {
                                            theme.colors.warn                                        }
 else {
                                            theme.colors.text_3                                        }
),                                );
                            }
);
                        }
,                    );
                }
                let vp = ui.available_rect_before_wrap();
                let resp = ui.interact(vp, ui.id().with("kernel_viewport"), Sense::click_and_drag());
                // 第 67 轮 · 主界面视角规则统一（与特效视口同一套，见 viewport_nav.rs）：
                //   右键拖动 = 自由旋转（不吸附、不限俯仰）· 中键 / 空格+左键拖动 = 平移（无边界）
                //   滚轮 = 推拉远近 · 中键双击 = 复位
                //   左键点空白 = 不改选中
                let sc_mid = ui.input(|i| i.pointer.button_down(egui::PointerButton::Middle));
                let sc_sec = ui.input(|i| i.pointer.button_down(egui::PointerButton::Secondary));
                let sc_pri = ui.input(|i| i.pointer.button_down(egui::PointerButton::Primary));
                let sc_space = ui.input(|i| i.key_down(egui::Key::Space));
                let sc_delta = ui.input(|i| i.pointer.delta());
                if resp.hovered() {
                    if let Some(g) = crate::viewport_nav::nav_gesture(
                        sc_sec,
                        sc_mid,
                        sc_space && sc_pri,
                        sc_space,
                    ) {
                        match g {
                            crate::viewport_nav::NavGesture::Orbit => {
                                if sc_delta.x != 0.0 || sc_delta.y != 0.0 {
                                    self.cam.yaw = crate::viewport_nav::wrap_yaw(self.cam.yaw + sc_delta.x * 0.28);
                                    self.cam.pitch = (self.cam.pitch + sc_delta.y * 0.22).clamp(-89.0, 89.0);
                                }
                                ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                            }
                            crate::viewport_nav::NavGesture::Pan => {
                                if sc_delta.x != 0.0 || sc_delta.y != 0.0 {
                                    self.cam.pan_px(sc_delta.x, sc_delta.y, vp);
                                }
                                ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                            }
                        }
                    }
                    let scroll = ui.input(|i| i.smooth_scroll_delta.y);
                    if scroll.abs() > 0.05 {
                        self.cam.wheel_zoom(scroll);
                    }
                }
                if resp.double_clicked_by(egui::PointerButton::Middle) {
                    self.cam = OrbitCam::default();
                    self.status = "视角已复位".to_owned();
                }
                // 世界轴 Gizmo：左键按住轴箭头沿世界 X/Y/Z 拖动（单选拖自己；多选整组一起拖，同一事务 1 步撤销）。
                let ptr_pos = ui.input(|i| i.pointer.interact_pos());
                let primary_down = ui.input(|i| i.pointer.primary_down());
                let primary_pressed = ui.input(|i| i.pointer.primary_pressed());
                let primary_released = ui.input(|i| i.pointer.primary_released());
                let mods_now = ui.input(|i| i.modifiers);
                let ctrl_now = mods_now.ctrl || mods_now.command;
                let had_drag = self.gizmo_drag.is_some();
                let mut drag_used = false;
                let gizmo = self.selected_gizmo(vp);
                let snap_on = self.gizmo_snap || ctrl_now;
                if let Some(d) = self.gizmo_drag.clone() {
                    drag_used = true;
                    if let Some(pos) = ptr_pos {
                        let mut next: Vec<(EntityId, Transform)> =
                            Vec::with_capacity(d.items.len());
                        match d.mode {
                            GizmoMode::Move => {
                                let along = (pos - d.start_mouse).dot(d.dir);
                                let mut world_delta = along * d.mm_per_px;
                                if d.snap {
                                    world_delta = (world_delta / 50.0).round() * 50.0;
                                }
                                for it in &d.items {
                                    let mut tr = it.start_tr;
                                    for k in 0..3 {
                                        tr.translation_mm[k] +=
                                            (it.parent_inv[k][d.axis] * world_delta).round() as i64;
                                    }
                                    next.push((it.id, tr));
                                }
                                self.status = if d.items.len() > 1 {
                                    format!(
                                        "整组移动 {} 轴 · {} 个实体 · Δ {:.0} mm{} · 松开提交（1 步撤销）",
                                        ["X", "Y", "Z"][d.axis],
                                        d.items.len(),
                                        world_delta,
                                        if d.snap { " · 吸附 50 mm" } else { "" }
                                    )
                                } else {
                                    format!(
                                        "移动 {} 轴 · Δ {:.0} mm{} · 松开提交（1 步撤销）",
                                        ["X", "Y", "Z"][d.axis],
                                        world_delta,
                                        if d.snap { " · 吸附 50 mm" } else { "" }
                                    )
                                };
                            }
                            GizmoMode::Rotate => {
                                let mut angle =
                                    (pos - d.start_mouse).dot(d.dir) / d.ring_px.max(8.0);
                                if d.snap {
                                    let step = 15f32.to_radians();
                                    angle = (angle / step).round() * step;
                                }
                                let qd = quat_from_axis_angle(d.axis_world, angle);
                                for it in &d.items {
                                    let mut tr = it.start_tr;
                                    let ql = quat_from_q30(it.start_tr.rotation_q30);
                                    let q = quat_mul(
                                        quat_conj(it.parent_rot),
                                        quat_mul(qd, quat_mul(it.parent_rot, ql)),
                                    );
                                    tr.rotation_q30 = quat_to_q30(q);
                                    let rel = [
                                        it.start_world_pos[0] - d.pivot_world[0],
                                        it.start_world_pos[1] - d.pivot_world[1],
                                        it.start_world_pos[2] - d.pivot_world[2],
                                    ];
                                    let rv = quat_rot_vec(qd, rel);
                                    let delta = [rv[0] - rel[0], rv[1] - rel[1], rv[2] - rel[2]];
                                    for k in 0..3 {
                                        tr.translation_mm[k] += (it.parent_inv[k][0] * delta[0]
                                            + it.parent_inv[k][1] * delta[1]
                                            + it.parent_inv[k][2] * delta[2])
                                            .round()
                                            as i64;
                                    }
                                    next.push((it.id, tr));
                                }
                                self.status = format!(
                                    "旋转 {} 轴 · {:.1}°{} · {}",
                                    ["X", "Y", "Z"][d.axis],
                                    angle.to_degrees(),
                                    if d.snap { " · 吸附 15°" } else { "" },
                                    if d.items.len() > 1 {
                                        format!("整组 {} 个实体 · 1 步撤销", d.items.len())
                                    } else {
                                        "松开提交（1 步撤销）".to_owned()
                                    }
                                );
                            }
                            GizmoMode::Scale => {
                                let cur = pos.distance(d.origin_px);
                                let mut factor =
                                    (cur / d.start_dist_px.max(6.0)).clamp(0.05, 16.0);
                                if d.snap {
                                    factor = ((factor / 0.1).round() * 0.1).max(0.1);
                                }
                                for it in &d.items {
                                    let mut tr = it.start_tr;
                                    for k in 0..3 {
                                        let s =
                                            it.start_tr.scale_q16[k] as f32 / Q16_ONE as f32;
                                        tr.scale_q16[k] = ((s * factor).clamp(0.05, 16.0)
                                            * Q16_ONE as f32)
                                            .round() as i32;
                                    }
                                    next.push((it.id, tr));
                                }
                                self.status = format!(
                                    "缩放 ×{:.2}{} · {}",
                                    factor,
                                    if d.snap { " · 吸附 0.1" } else { "" },
                                    if d.items.len() > 1 {
                                        format!("整组 {} 个实体 · 1 步撤销", d.items.len())
                                    } else {
                                        "松开提交（1 步撤销）".to_owned()
                                    }
                                );
                            }
                        }
                        self.set_transforms_live(&next);
                    }
                    if primary_released || !primary_down {
                        self.finish_gesture();
                        self.gizmo_drag = None;
                    }
                } else if primary_pressed && resp.hovered() && !sc_space && !sc_mid && !sc_sec {
                    if let (Some(pos), Some(g)) = (ptr_pos, &gizmo) {
                        match self.gizmo_mode {
                            GizmoMode::Move => {
                                if let Some(axis) = hit_gizmo(g, pos, GizmoMode::Move) {
                                    if let Some(ep) = g.ends[axis] {
                                        let v = ep - g.origin;
                                        let px_len = v.length().max(1.0);
                                        self.gizmo_drag = Some(GizmoDrag {
                                            items: g.items.clone(),
                                            axis,
                                            mode: GizmoMode::Move,
                                            start_mouse: pos,
                                            dir: v / px_len,
                                            mm_per_px: g.len_mm / px_len,
                                            axis_world: g.axes[axis],
                                            ring_px: 0.0,
                                            start_dist_px: 0.0,
                                            origin_px: g.origin,
                                            pivot_world: g.origin_world,
                                            snap: snap_on,
                                        });
                                        self.begin_gesture(if g.count > 1 {
                                            "整组拖拽移动"
                                        } else {
                                            "拖拽移动"
                                        });
                                        self.status = if g.count > 1 {
                                            format!(
                                                "整组移动 {} 轴 · {} 个实体 · 吸附 {}",
                                                ["X", "Y", "Z"][axis],
                                                g.count,
                                                if snap_on { "开" } else { "关（按 Ctrl 临时开）" }
                                            )
                                        } else {
                                            format!(
                                                "移动 {} 轴 · 吸附 {} · 松开提交（1 步撤销）",
                                                ["X", "Y", "Z"][axis],
                                                if snap_on { "开" } else { "关（按 Ctrl 临时开）" }
                                            )
                                        };
                                        drag_used = true;
                                    }
                                }
                            }
                            GizmoMode::Rotate => {
                                if let Some((axis, tdir, ring_px)) = hit_gizmo_ring(g, pos) {
                                    self.gizmo_drag = Some(GizmoDrag {
                                        items: g.items.clone(),
                                        axis,
                                        mode: GizmoMode::Rotate,
                                        start_mouse: pos,
                                        dir: tdir,
                                        mm_per_px: 0.0,
                                        axis_world: g.axes[axis],
                                        ring_px,
                                        start_dist_px: 0.0,
                                        origin_px: g.origin,
                                        pivot_world: g.origin_world,
                                        snap: snap_on,
                                    });
                                    self.begin_gesture(if g.count > 1 {
                                        "整组旋转"
                                    } else {
                                        "拖拽旋转"
                                    });
                                    self.status = format!(
                                        "旋转 {} 轴 · 吸附 {} · 松开提交（1 步撤销）",
                                        ["X", "Y", "Z"][axis],
                                        if snap_on { "开 15°" } else { "关（按 Ctrl 临时开）" }
                                    );
                                    drag_used = true;
                                }
                            }
                            GizmoMode::Scale => {
                                if let Some(axis) = hit_gizmo(g, pos, GizmoMode::Scale) {
                                    self.gizmo_drag = Some(GizmoDrag {
                                        items: g.items.clone(),
                                        axis,
                                        mode: GizmoMode::Scale,
                                        start_mouse: pos,
                                        dir: egui::Vec2::ZERO,
                                        mm_per_px: 0.0,
                                        axis_world: g.axes[axis],
                                        ring_px: 0.0,
                                        start_dist_px: pos.distance(g.origin).max(6.0),
                                        origin_px: g.origin,
                                        pivot_world: g.origin_world,
                                        snap: snap_on,
                                    });
                                    self.begin_gesture(if g.count > 1 {
                                        "整组缩放"
                                    } else {
                                        "拖拽缩放"
                                    });
                                    self.status = format!(
                                        "缩放（拖离/拖近锚点）· 吸附 {} · 松开提交（1 步撤销）",
                                        if snap_on { "开 0.1" } else { "关（按 Ctrl 临时开）" }
                                    );
                                    drag_used = true;
                                }
                            }
                        }
                    }
                }
                // 视口框选：左键在空白（或任意非 Gizmo 轴处）按下拖出矩形，松开选中框内实体；
                // Ctrl / Shift 拖动 = 加选。位移 < 3px 不算框选，仍走 resp.clicked() 的普通点选。
                if !had_drag && !drag_used && self.gizmo_drag.is_none()                    && primary_pressed && resp.hovered() && !sc_space && !sc_mid && !sc_sec                {
                    if let Some(pos) = ptr_pos {
                        let base = if ctrl_now || mods_now.shift {
                            self.multi.clone()                        }
 else {
                            BTreeSet::new()                        }
;
                        self.marquee = Some((pos, base));
                    }
                }
                let mut marquee_rect: Option<Rect> = None;
                if self.marquee.is_some() {
                    if let (Some((start, _)), Some(pos)) = (self.marquee.as_ref().map(|(s, _)| (*s, ())), ptr_pos) {
                        let r = Rect::from_two_pos(start, pos);
                        if r.width() > 3.0 || r.height() > 3.0 {
                            marquee_rect = Some(r);
                        }
                    }
                    if primary_released || !primary_down {
                        if let Some((start, base)) = self.marquee.take() {
                            if let Some(end) = ptr_pos {
                                let r = Rect::from_two_pos(start, end);
                                if r.width() > 3.0 || r.height() > 3.0 {
                                    self.box_select(vp, r, &base);
                                }
                            }
                        }
                    }
                }
                if !had_drag && !drag_used && self.gizmo_drag.is_none() && self.marquee.is_none() && !sc_space && !sc_sec && !sc_mid {
                    if resp.clicked() {
                        if let Some(pos) = resp.interact_pointer_pos() {
                            let mods = ui.input(|i| i.modifiers);
                            let ctrl = mods.ctrl || mods.command;
                            match pick_entity(self.doc.scene(), &self.cam, vp, pos) {
                                Some(hit) => {
                                    if ctrl {
                                        self.toggle_select(hit);
                                    }
 else if mods.shift {
                                        self.range_select(hit);
                                    }
 else {
                                        self.select(hit);
                                    }
                                }
                                None => {
                                    // 第 67 轮：点空白不改选中（空区域起手就能调视角 / 空格拖动）
                                }
                            }
                        }
                    }
                }
                // 资源页拖进来的东西在视口里松开 → 反投影到地面 y=0 处 SpawnRich 生成实体。
                let mut res_drop: Option<(ResDrag, Option<[f32;
 3]>)> = None;
                if let Some(d) = self.res_drag.clone() {
                    if primary_released || ui.input(|i| i.pointer.any_released()) {
                        if let Some(pos) = ptr_pos {
                            if vp.contains(pos) {
                                res_drop = Some((d, self.drop_world_at(vp, pos)));
                            }
                        }
                    }
                }
                if let Some((d, w)) = res_drop {
                    self.drop_res(d, w, None);
                }
                // 光标提示：悬在 Gizmo 手柄上 / 拖拽中变成手型
                if had_drag {
                    ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                } else if resp.hovered() {
                    if let (Some(pos), Some(g)) = (ptr_pos, &gizmo) {
                        if hit_gizmo(g, pos, self.gizmo_mode).is_some() {
                            ctx.set_cursor_icon(egui::CursorIcon::Grab);
                        }
                    }
                }
                let gizmo_hover = if self.gizmo_drag.is_some() {
                    self.gizmo_drag.as_ref().map(|d| d.axis)
                } else {
                    ptr_pos.and_then(|p| {
                        gizmo.as_ref().and_then(|g| {
                            hit_gizmo(g, p, self.gizmo_mode)
                        })
                    })
                };
                let img = self
                    .renderer
                    .paint(ctx, vp, self.doc.scene(), &self.cam);
                let painter = ui.painter_at(vp);
                paint_view(
                    &painter,
                    vp,
                    self.doc.scene(),
                    self.cam,
                    &self.multi,
                    self.selected(),
                    theme,
                    img,
                    self.gizmo_mode,
                    self.gizmo_local,
                    gizmo_hover,
                );
                // 框选矩形（暖铜描边 + 半透明填充）
                if let Some(r) = marquee_rect {
                    painter.rect_filled(r, CornerRadius::same(2), Colors::alpha(ACCENT, 30));
                    painter.rect_stroke(                        r,                        CornerRadius::same(2),                        Stroke::new(1.4_f32, ACCENT),                        egui::StrokeKind::Inside,                    );
                    let g = painter.layout_no_wrap(                        "松开 → 选中框内实体 · Ctrl 加选".to_owned(),                        FontId::proportional(10.5),                        Color32::from_rgb(0x1A, 0x12, 0x09),                    );
                    let tag = Rect::from_min_size(                        pos2(r.right() + 8.0, r.top()),                        g.size() + vec2(12.0, 5.0),                    );
                    painter.rect_filled(tag, CornerRadius::same(5), ACCENT);
                    painter.galley(tag.left_top() + vec2(6.0, 2.5), g, Color32::BLACK);
                }
                // 资源拖进视口：跟手提示「放开 → 在这里生成实体」
                if let Some(d) = &self.res_drag {
                    if let Some(pos) = ptr_pos {
                        if vp.contains(pos) {
                            let txt = if d.open_scene.is_some() {
                                format!("放开 → 打开场景「{}」", d.label)                            }
 else if let Some(pf) = &d.prefab {
                                format!(                                    "放开 → 在落点实例化预制体「{}」· {} 个实体",                                    pf.name(),                                    pf.len()                                )                            }
 else {
                                format!("放开 → 在落点生成实体「{}」", d.label)                            }
;
                            let g = painter.layout_no_wrap(txt, FontId::proportional(11.0), Color32::from_rgb(0x1A, 0x12, 0x09));
                            let tag = Rect::from_min_size(pos + vec2(18.0, 14.0), g.size() + vec2(14.0, 8.0));
                            painter.rect_filled(tag, CornerRadius::same(6), ACCENT);
                            painter.galley(tag.left_top() + vec2(7.0, 4.0), g, Color32::BLACK);
                        }
                    }
                }
                painter.text(                    vp.left_top() + vec2(14.0, 12.0),                    Align2::LEFT_TOP,                    "透视 · 3D",                    FontId::proportional(11.0),                    theme.colors.text_2,                );
                let r = &self.renderer;
                painter.text(                    vp.left_top() + vec2(14.0, 28.0),                    Align2::LEFT_TOP,                    format!(                        "渲染 {}×{} · {} 三角形 · {:.1} ms · {} 实体 · 距离 {:.1} m",                        r.last_size[0],                        r.last_size[1],                        r.last_tris,                        r.last_ms,                        self.entity_count(),                        self.cam.dist / 1000.0                    ),                    FontId::proportional(11.0),                    theme.colors.text_3,                );
                // 底部操作提示加一层深色半透明底（真渲染后地面是亮蓝色，纯灰字会看不清）。
                let hint = "左键选中 · 拖空白框选 · Ctrl/Shift 加选 · 右键拖动旋转 · 中键/空格+左键拖动平移 · 滚轮缩放 · 中键双击复位 · 点空白不取消选中 · 视口右上切 移动/旋转/缩放 · 吸附（Ctrl 临时开） · F2 重命名 · Ctrl+C/V/D · Del · Ctrl+Z/Y · Ctrl+S · Ctrl+O";
                let galley = painter.layout_no_wrap(
                    hint.to_owned(),
                    FontId::proportional(11.0),
                    theme.colors.text_2,
                );
                let hpos = vp.left_bottom() + vec2(14.0, -10.0);
                let hbg = Rect::from_min_size(
                    pos2(hpos.x - 8.0, hpos.y - galley.size().y - 5.0),
                    galley.size() + vec2(16.0, 10.0),
                );
                painter.rect_filled(
                    hbg,
                    CornerRadius::same(6),
                    Color32::from_rgba_unmultiplied(18, 14, 11, 196),
                );
                painter.galley(hbg.left_top() + vec2(8.0, 5.0), galley, Color32::WHITE);
                // 视口右上角 Gizmo 工具条：移动 / 旋转 / 缩放 · 世界/局部 · 吸附
                egui::Area::new(egui::Id::new("scene_gizmo_toolbar"))
                    .order(egui::Order::Foreground)
                    .fixed_pos(pos2((vp.right() - 268.0).max(vp.left() + 8.0), vp.top() + 12.0))
                    .show(ctx, |ui| {
                        egui::Frame::NONE
                            .fill(Color32::from_rgba_unmultiplied(18, 14, 11, 210))
                            .inner_margin(egui::Margin::symmetric(6, 4))
                            .corner_radius(egui::CornerRadius::same(8))
                            .stroke(Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 26)))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 4.0;
                                    for (mode, label, tip) in [
                                        (GizmoMode::Move, "移动", "拖轴箭头沿轴移动（W）· 吸附 50 mm"),
                                        (GizmoMode::Rotate, "旋转", "拖彩色圆环绕轴旋转（E）· 吸附 15°"),
                                        (GizmoMode::Scale, "缩放", "拖轴端方块 / 轴向里外等比缩放（R）· 吸附 0.1"),
                                    ] {
                                        let sel = self.gizmo_mode == mode;
                                        if w::chip(ui, theme, label, sel)
                                            .on_hover_text(tip)
                                            .clicked()
                                            && !sel
                                        {
                                            self.gizmo_mode = mode;
                                            self.status = format!("Gizmo 工具 → {label}");
                                        }
                                    }
                                    ui.separator();
                                    let space_lbl = if self.gizmo_local { "局部" } else { "世界" };
                                    if w::chip(ui, theme, space_lbl, self.gizmo_local)
                                        .on_hover_text("坐标系：世界轴 ↔ 实体自身旋转轴（局部轴取主选中实体的朝向）")
                                        .clicked()
                                    {
                                        self.gizmo_local = !self.gizmo_local;
                                        self.status = format!(
                                            "Gizmo 坐标 → {}",
                                            if self.gizmo_local { "局部轴" } else { "世界轴" }
                                        );
                                    }
                                    if w::chip(ui, theme, "吸附", self.gizmo_snap)
                                        .on_hover_text("吸附开关：位移 50 mm · 旋转 15° · 缩放 0.1（按住 Ctrl 临时吸附）")
                                        .clicked()
                                    {
                                        self.gizmo_snap = !self.gizmo_snap;
                                        self.status = format!(
                                            "Gizmo 吸附 → {}",
                                            if self.gizmo_snap { "开" } else { "关（Ctrl 临时开）" }
                                        );
                                    }
                                });
                            });
                    });
            }
);
        if act_undo {
            self.undo();
        }
        if act_redo {
            self.redo();
        }
        if act_save {
            self.save_project();
        }
        if act_reset {
            self.cam = OrbitCam::default();
            self.status = "视角已复位".to_owned();
        }
        if act_cube {
            self.spawn_new(SpawnKind::Cube, None);
        }
        if act_open {
            self.begin_open_other();
        }
        if act_save_as {
            self.begin_save_as();
        }
        if act_run {
            self.run_scene();
        }
    }
    // ───────────────────── 模态弹窗：打开其它 .scene / 另存为 / 未保存确认 ─────────────────────
    /// 每帧在 `ui()` 末尾画当前打开的内核弹窗（暗幕 + 玻璃面板，Esc / 点暗幕 = 取消）。
    fn dialogs(&mut self, ctx: &egui::Context, theme: &Theme) {
        let Some(mut dlg) = self.dlg.take() else {
            return;
        };
        let esc = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        // 全屏暗幕：吃掉底下的点击；点空白处 = 取消
        let screen = ctx.screen_rect();
        let mut backdrop_click = false;
        egui::Area::new(egui::Id::new("scene_dlg_dim"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let resp = ui.allocate_rect(screen, Sense::click());
                ui.painter().rect_filled(
                    screen,
                    CornerRadius::ZERO,
                    Color32::from_rgba_unmultiplied(0, 0, 0, 132),
                );
                if resp.clicked() {
                    backdrop_click = true;
                }
            });
        if esc || backdrop_click {
            return;
            // dlg 已被 take → 关闭
        }
        // 本帧用户操作
        let mut go_open: Option<String> = None;
        let mut go_save_as: Option<String> = None;
        let mut go_save_prefab: Option<(EntityId, String, bool)> = None;
        let mut confirm_save_and_open = false;
        let mut confirm_discard_open = false;
        let scenes = self.list_scene_files();
        let cur_name = self.file_name();
        let scenes_dir_txt = self.scenes_dir().display().to_string();
        let prefabs_dir_txt = self.prefabs_dir().display().to_string();
        let wpx = 600.0f32.min(screen.width() - 40.0);
        match &mut dlg {
            SceneDlg::Open {
                input,
                error,
                first,
            } => {
                egui::Area::new(egui::Id::new("scene_dlg_open"))
                    .order(egui::Order::Tooltip)
                    .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
                    .show(ctx, |ui| {
                        ui.set_width(wpx);
                        ui_kit::glass::glass_show(
                            ui,
                            theme,
                            ui_kit::glass::glass_frame(theme).inner_margin(egui::Margin::same(18)),
                            |ui| {
                                ui.set_width(wpx - 36.0);
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new("打开其它场景")
                                            .size(14.0)
                                            .strong()
                                            .color(theme.colors.text_1),
                                    );
                                    ui.label(w::dim(
                                        theme,
                                        "打开另一个 .scene（不用重启）",
                                    ));
                                });
                                ui.add_space(6.0);
                                ui.label(w::dim(
                                    theme,
                                    "工程场景目录：assets/scenes/（工程内 · 悬停看绝对路径）",
                                ))
                                .on_hover_text(scenes_dir_txt.clone());
                                ui.add_space(3.0);
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(w::dim(theme, "已有："));
                                    for name in &scenes {
                                        let is_cur = *name == cur_name;
                                        let sel = input.trim() == name.as_str();
                                        let label = if is_cur {
                                            format!("{}（当前）", name)
                                        } else {
                                            name.clone()
                                        };
                                        if w::chip(ui, theme, &label, sel)
                                            .on_hover_text("点一下填进下面的输入框")
                                            .clicked()
                                            && !is_cur
                                        {
                                            *input = name.clone();
                                            *error = None;
                                        }
                                    }
                                });
                                ui.add_space(8.0);
                                ui.label(w::dim(
                                    theme,
                                    "场景文件（文件名相对 assets/scenes，或绝对路径）",
                                ));
                                ui.add_space(3.0);
                                let resp = ui.add(
                                    TextEdit::singleline(input)
                                        .font(FontId::new(12.0, egui::FontFamily::Monospace))
                                        .hint_text(
                                            RichText::new("例如 crystal_run.scene")
                                                .size(12.0)
                                                .color(theme.colors.text_3),
                                        )
                                        .desired_width(f32::INFINITY)
                                        .margin(egui::Margin::symmetric(8, 6)),
                                );
                                if *first {
                                    resp.request_focus();
                                    *first = false;
                                }
                                if resp.changed() {
                                    *error = None;
                                }
                                if resp.lost_focus()
                                    && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                {
                                    go_open = Some(input.clone());
                                }
                                ui.add_space(8.0);
                                if let Some(e) = error.as_ref() {
                                    ui.label(
                                        RichText::new(e.clone()).size(11.0).color(theme.colors.err),
                                    );
                                } else {
                                    match resolve_scene_path_in(&scenes_dir_txt, input) {
                                        Ok(p) => {
                                            if p.is_file() {
                                                ui.label(
                                                    RichText::new(format!(
                                                        "→ 将打开 {}",
                                                        p.display()
                                                    ))
                                                    .size(11.0)
                                                    .color(theme.colors.text_3),
                                                );
                                            } else {
                                                ui.label(
                                                    RichText::new(format!(
                                                        "! 文件不存在：{}",
                                                        p.display()
                                                    ))
                                                    .size(11.0)
                                                    .color(theme.colors.warn),
                                                );
                                            }
                                        }
                                        Err(e) => {
                                            ui.label(w::dim(theme, e));
                                        }
                                    }
                                }
                                ui.add_space(12.0);
                                ui.separator();
                                ui.add_space(8.0);
                                ui.horizontal(|ui| {
                                    w::keycap(ui, theme, "esc");
                                    ui.label(w::dim(theme, "取消（什么都不动）"));
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if w::accent_button(ui, theme, "打开")
                                            .on_hover_text("Enter · 打开")
                                            .clicked()
                                        {
                                            go_open = Some(input.clone());
                                        }
                                    });
                                });
                            },
                        );
                    });
            }
            SceneDlg::SaveAs {
                input,
                error,
                first,
            } => {
                egui::Area::new(egui::Id::new("scene_dlg_saveas"))                    .order(egui::Order::Tooltip)                    .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))                    .show(ctx, |ui| {
                        ui.set_width(wpx);
                        ui_kit::glass::glass_show(                            ui,                            theme,                            ui_kit::glass::glass_frame(theme).inner_margin(egui::Margin::same(18)),                            |ui| {
                                ui.set_width(wpx - 36.0);
                                ui.horizontal(|ui| {
                                    ui.label(                                        RichText::new("场景另存为")                                            .size(14.0)                                            .strong()                                            .color(theme.colors.text_1),                                    );
                                    ui.label(w::dim(                                        theme,                                        "把当前场景保存到新的 .scene，之后 Ctrl+S 跟着走",                                    ));
                                }
);
                                ui.add_space(6.0);
                                ui.label(w::dim(theme, "保存到：assets/scenes/（工程内 · 悬停看绝对路径）"))                                    .on_hover_text(scenes_dir_txt.clone());
                                ui.add_space(3.0);
                                let resp = ui.add(                                    TextEdit::singleline(input)                                        .font(FontId::new(12.0, egui::FontFamily::Monospace))                                        .hint_text(                                            RichText::new("例如 crystal_slice_copy.scene")                                                .size(12.0)                                                .color(theme.colors.text_3),                                        )                                        .desired_width(f32::INFINITY)                                        .margin(egui::Margin::symmetric(8, 6)),                                );
                                if *first {
                                    resp.request_focus();
                                    *first = false;
                                }
                                if resp.changed() {
                                    *error = None;
                                }
                                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                                    go_save_as = Some(input.clone());
                                }
                                ui.add_space(6.0);
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(w::dim(theme, "已有场景（点一下改用这个文件名，会覆盖）："));
                                    for name in &scenes {
                                        if *name == cur_name {
                                            continue;
                                        }
                                        if w::chip(ui, theme, name, input.trim() == name.as_str())                                            .on_hover_text("点一下填进输入框")                                            .clicked()                                        {
                                            *input = name.clone();
                                            *error = None;
                                        }
                                    }
                                }
);
                                ui.add_space(8.0);
                                if let Some(e) = error.as_ref() {
                                    ui.label(                                        RichText::new(e.clone())                                            .size(11.0)                                            .color(theme.colors.err),                                    );
                                }
 else if !input.trim().is_empty() {
                                    match resolve_scene_path_in(&scenes_dir_txt, input) {
                                        Err(e) => {
                                            ui.label(                                                RichText::new(e)                                                    .size(11.0)                                                    .color(theme.colors.warn),                                            );
                                        }
                                        Ok(p) => {
                                            if p.exists() {
                                                ui.label(                                                    RichText::new(format!(                                                        "! 文件已存在：保存会覆盖它 · {}",                                                        p.display()                                                    ))                                                    .size(11.0)                                                    .color(theme.colors.warn),                                                );
                                            }
 else {
                                                ui.label(                                                    RichText::new(format!(                                                        "→ 将另存为 {}",                                                        p.display()                                                    ))                                                    .size(11.0)                                                    .color(theme.colors.text_3),                                                );
                                            }
                                        }
                                    }
                                }
                                ui.add_space(12.0);
                                ui.separator();
                                ui.add_space(8.0);
                                ui.horizontal(|ui| {
                                    w::keycap(ui, theme, "esc");
                                    ui.label(w::dim(theme, "取消（什么都不动）"));
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if w::accent_button(ui, theme, "另存为")                                            .on_hover_text("Enter · 另存为")                                            .clicked()                                        {
                                            go_save_as = Some(input.clone());
                                        }
                                    }
);
                                }
);
                            }
,                        );
                    }
);
            }
            SceneDlg::SavePrefab {
                entity,
                input,
                error,
                first,
            } => {
                let entity = *entity;
                let entity_name = self
                    .doc
                    .scene()
                    .name(entity)
                    .unwrap_or("（已不在场景里）")
                    .to_owned();
                let preview = sanitize_prefab_stem(input);
                let preview_path = self.prefabs_dir().join(format!("{preview}.prefab"));
                let preview_exists = !preview.is_empty() && preview_path.exists();
                let n_ent = count_subtree(self.doc.scene(), entity);
                egui::Area::new(egui::Id::new("scene_dlg_save_prefab"))                    .order(egui::Order::Tooltip)                    .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))                    .show(ctx, |ui| {
                        ui.set_width(wpx);
                        ui_kit::glass::glass_show(                            ui,                            theme,                            ui_kit::glass::glass_frame(theme).inner_margin(egui::Margin::same(18)),                            |ui| {
                                ui.set_width(wpx - 36.0);
                                ui.horizontal(|ui| {
                                    ui.label(                                        RichText::new("存为预制体")                                            .size(14.0)                                            .strong()                                            .color(theme.colors.text_1),                                    );
                                    ui.label(w::dim(                                        theme,                                        "把选中的实体（连同子孙）存成预制体 → assets/prefabs/",                                    ));
                                }
);
                                ui.add_space(6.0);
                                ui.label(                                    RichText::new(format!(                                        "来源：#{} {} · 连同全部子孙共 {} 个实体",                                        entity, entity_name, n_ent                                    ))                                    .size(12.0)                                    .color(theme.colors.text_1),                                );
                                ui.add_space(4.0);
                                ui.label(w::dim(theme, "预制体名（也是文件名）· 保存到 assets/prefabs/"))                                    .on_hover_text(prefabs_dir_txt.clone());
                                ui.add_space(3.0);
                                let resp = ui.add(                                    TextEdit::singleline(input)                                        .font(FontId::new(12.0, egui::FontFamily::Monospace))                                        .hint_text(                                            RichText::new("例如 crystal-cluster")                                                .size(12.0)                                                .color(theme.colors.text_3),                                        )                                        .desired_width(f32::INFINITY)                                        .margin(egui::Margin::symmetric(8, 6)),                                );
                                if *first {
                                    resp.request_focus();
                                    *first = false;
                                }
                                if resp.changed() {
                                    *error = None;
                                }
                                if resp.lost_focus()                                    && ui.input(|i| i.key_pressed(egui::Key::Enter))                                {
                                    // Enter 永远不覆盖：同名时先报「已存在」，要替换得再点「覆盖已有」按钮。
                                    go_save_prefab = Some((entity, input.clone(), false));
                                }
                                ui.add_space(8.0);
                                if let Some(e) = error.as_ref() {
                                    ui.label(                                        RichText::new(e.clone())                                            .size(11.0)                                            .color(theme.colors.err),                                    );
                                }
 else if !input.trim().is_empty() {
                                    if preview_exists {
                                        ui.label(                                            RichText::new(format!(                                                "! prefabs/{}.prefab 已存在 —— 点「覆盖已有」才会替换模板（已放下的实例可右键「从预制体刷新实例」回灌）",                                                preview                                            ))                                            .size(11.0)                                            .color(theme.colors.warn),                                        );
                                    }
 else {
                                        ui.label(                                            RichText::new(format!(                                                "→ 将写入 prefabs/{}.prefab（根实体 = {}）",                                                preview,                                                input.trim()                                            ))                                            .size(11.0)                                            .color(theme.colors.text_3),                                        );
                                    }
                                }
                                ui.add_space(12.0);
                                ui.separator();
                                ui.add_space(8.0);
                                ui.horizontal(|ui| {
                                    w::keycap(ui, theme, "esc");
                                    ui.label(w::dim(theme, "取消（什么都不动）"));
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        let btn_txt = if preview_exists {
                                            format!("覆盖已有 prefabs/{preview}.prefab")                                        }
 else {
                                            "存为预制体".to_owned()                                        }
;
                                        let tip = if preview_exists {
                                            "替换已有模板（重新捕获并写盘）· 不占撤销\n已放下的实例：右键「从预制体刷新实例」回灌"                                        }
 else {
                                            "Enter · 存为预制体（不占撤销）"                                        }
;
                                        if w::accent_button(ui, theme, btn_txt.as_str())                                            .on_hover_text(tip)                                            .clicked()                                        {
                                            go_save_prefab =                                                Some((entity, input.clone(), preview_exists));
                                        }
                                    }
);
                                }
);
                            }
,                        );
                    }
);
            }
            SceneDlg::ConfirmOpen { target, error } => {
                let target_short = Path::new(target.as_str())
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| target.clone());
                let cur = cur_name.clone();
                egui::Area::new(egui::Id::new("scene_dlg_confirm"))                    .order(egui::Order::Tooltip)                    .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))                    .show(ctx, |ui| {
                        ui.set_width(wpx);
                        ui_kit::glass::glass_show(                            ui,                            theme,                            ui_kit::glass::glass_frame(theme).inner_margin(egui::Margin::same(18)),                            |ui| {
                                ui.set_width(wpx - 36.0);
                                ui.label(                                    RichText::new("有未保存的改动")                                        .size(14.0)                                        .strong()                                        .color(theme.colors.warn),                                );
                                ui.add_space(8.0);
                                ui.label(                                    RichText::new(format!(                                        "「{}」改过之后还没保存。要先保存，再打开「{}」吗？",                                        cur, target_short                                    ))                                    .size(12.0)                                    .color(theme.colors.text_1),                                );
                                ui.add_space(4.0);
                                ui.label(w::dim(                                    theme,                                    "不保存直接打开会丢掉当前场景里还没写盘的改动（撤销栈也会重置）。",                                ));
                                if let Some(e) = error.as_ref() {
                                    ui.add_space(8.0);
                                    ui.label(                                        RichText::new(e.clone())                                            .size(11.0)                                            .color(theme.colors.err),                                    );
                                }
                                ui.add_space(14.0);
                                ui.separator();
                                ui.add_space(8.0);
                                ui.horizontal(|ui| {
                                    w::keycap(ui, theme, "esc");
                                    ui.label(w::dim(theme, "取消（什么都不动）"));
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if w::accent_button(ui, theme, "保存并打开")                                            .on_hover_text("先 Ctrl+S 写回当前场景，再打开目标场景")                                            .clicked()                                        {
                                            confirm_save_and_open = true;
                                        }
                                        ui.add_space(2.0);
                                        if ui                                            .add(                                                egui::Button::new(                                                    RichText::new("不保存，直接打开")                                                        .size(12.0)                                                        .color(theme.colors.text_1),                                                )                                                .fill(theme.colors.bg_raised),                                            )                                            .clicked()                                        {
                                            confirm_discard_open = true;
                                        }
                                    }
);
                                }
);
                            }
,                        );
                    }
);
            }
        }
        match dlg {
            SceneDlg::Open {
                input,
                error,
                first,
            } => {
                if let Some(inp) = go_open {
                    self.commit_open_input(inp);
                } else {
                    self.dlg = Some(SceneDlg::Open {
                        input,
                        error,
                        first,
                    });
                }
            }
            SceneDlg::SaveAs {
                input,
                error,
                first,
            } => {
                if let Some(inp) = go_save_as {
                    self.commit_save_as(inp);
                } else {
                    self.dlg = Some(SceneDlg::SaveAs {
                        input,
                        error,
                        first,
                    });
                }
            }
            SceneDlg::SavePrefab {
                entity,
                input,
                error,
                first,
            } => {
                if let Some((ent, inp, ow)) = go_save_prefab {
                    self.commit_save_prefab(ent, inp, ow);
                } else {
                    self.dlg = Some(SceneDlg::SavePrefab {
                        entity,
                        input,
                        error,
                        first,
                    });
                }
            }
            SceneDlg::ConfirmOpen { target, error } => {
                if confirm_save_and_open {
                    // 先保存当前场景（写回当前 source）；失败就留在确认框里报错
                    self.finish_gesture();
                    let dest = self.source.clone();
                    match self.doc.save(&dest) {
                        Ok(()) => {
                            let _ = self.doc.save(&self.path);
                            self.dirty = false;
                            self.saved_once = true;
                            self.error = None;
                            self.dlg = None;
                            self.open_scene(Path::new(&target));
                        }
                        Err(e) => {
                            self.dlg = Some(SceneDlg::ConfirmOpen {
                                target,
                                error: Some(format!("保存失败：{e}")),
                            });
                        }
                    }
                } else if confirm_discard_open {
                    self.dlg = None;
                    self.open_scene(Path::new(&target));
                } else {
                    self.dlg = Some(SceneDlg::ConfirmOpen { target, error });
                }
            }
        }
    }
}
/// 预制体名 → 文件名主干：Windows 禁用字符 `\ / : * ? " < > |`、控制字符和结尾的点/空格换成 `_`，
/// 连续空白压成一个 `_`（保留中文、字母、数字、`-`、`_`、`.`），最长 48 个字符。
fn sanitize_prefab_stem(name: &str) -> String {
    let mut out = String::new();
    let mut prev_us = false;
    for ch in name.trim().chars() {
        let bad =
            ch.is_control() || matches!(ch, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|');
        let ch = if bad || ch.is_whitespace() { '_' } else { ch };
        if ch == '_' {
            if prev_us {
                continue;
            }
            prev_us = true;
        } else {
            prev_us = false;
        }
        out.push(ch);
        if out.chars().count() >= 48 {
            break;
        }
    }
    while out.ends_with('.') || out.ends_with(' ') || out.ends_with('_') {
        out.pop();
    }
    out
}
/// 按模板实体名把实例子树里的实体对回 local id（重开场景 / 撤销重做后没有会话映射时用）。
/// local 0 = 实例根；其余 local 在根的后代里找同名、没被占用的实体 —— 先要求「父实体也对得上」（同名重复子件靠父定位），
/// 再放宽到只按名字找。模板里有、实例里没有的 local 记 `None`（不返回 None 整体放弃：
/// 模板新增了实体时老的 local 照样能对上、覆写照样回放）。
fn rebuild_prefab_map(scene: &Scene, root: EntityId, pf: &Prefab) -> Option<Vec<Option<EntityId>>> {
    if pf.len() == 0 || scene.entity(root).is_none() {
        return None;
    }
    let mut out: Vec<Option<EntityId>> = vec![None; pf.len()];
    out[0] = Some(root);
    // 根的全部后代（先序：父在子前）
    let mut pool: Vec<EntityId> = Vec::new();
    let mut stack: Vec<EntityId> = scene.children(root).iter().rev().copied().collect();
    while let Some(id) = stack.pop() {
        pool.push(id);
        for c in scene.children(id).iter().rev() {
            stack.push(*c);
        }
    }
    let mut used: BTreeSet<EntityId> = BTreeSet::new();
    used.insert(root);
    for pass in 0..2 {
        for local in 1..pf.len() {
            if out[local].is_some() {
                continue;
            }
            let Some(t) = pf.entity(local as u32) else {
                continue;
            };
            let Some(tname) = t.component("name").and_then(ComponentValue::as_str) else {
                continue;
            };
            let want_parent: Option<EntityId> = match t.parent {
                Some(p) if (p as usize) < local => out.get(p as usize).copied().flatten(),
                _ => None,
            };
            if pass == 0 && t.parent.is_some() && want_parent.is_none() {
                continue;
            }
            let hit = pool.iter().copied().find(|id| {
                !used.contains(id)
                    && scene.name(*id) == Some(tname)
                    && (pass == 1 || t.parent.is_none() || scene.parent(*id) == want_parent)
            });
            if let Some(h) = hit {
                used.insert(h);
                out[local] = Some(h);
            }
        }
    }
    Some(out)
}
/// 旧模板 local → 新模板 local（模板改过实体顺序 / 增删实体后 local id 会错位）：
/// 按实体名 + 父约束对上；新模板里没有同名实体的旧 local 记 `None`（这个旧实体被模板删了）。
fn map_old_to_new(old: &Prefab, new: &Prefab) -> Vec<Option<usize>> {
    let mut out: Vec<Option<usize>> = vec![None; old.len()];
    if old.len() == 0 || new.len() == 0 {
        return out;
    }
    out[0] = Some(0);
    let mut used: BTreeSet<usize> = BTreeSet::new();
    used.insert(0);
    for pass in 0..2 {
        for o in 1..old.len() {
            if out[o].is_some() {
                continue;
            }
            let Some(ot) = old.entity(o as u32) else {
                continue;
            };
            let Some(on) = ot.component("name").and_then(ComponentValue::as_str) else {
                continue;
            };
            let want_parent: Option<usize> = match ot.parent {
                Some(p) if (p as usize) < o => out.get(p as usize).copied().flatten(),
                _ => None,
            };
            if pass == 0 && ot.parent.is_some() && want_parent.is_none() {
                continue;
            }
            let hit = (1..new.len()).find(|&ni| {
                if used.contains(&ni) {
                    return false;
                }
                let Some(nt) = new.entity(ni as u32) else {
                    return false;
                };
                if nt.component("name").and_then(ComponentValue::as_str) != Some(on) {
                    return false;
                }
                pass == 1 || ot.parent.is_none() || nt.parent.map(|p| p as usize) == want_parent
            });
            if let Some(ni) = hit {
                used.insert(ni);
                out[o] = Some(ni);
            }
        }
    }
    out
}
/// 模板实体按名字找第一个同名实体（覆写清单 / 还原 / 应用回模板用）。
fn tmpl_entity_named<'a>(pf: &'a Prefab, name: &str) -> Option<&'a PrefabEntity> {
    pf.entities
        .iter()
        .find(|e| e.component("name").and_then(ComponentValue::as_str) == Some(name))
}
/// 刷新回放 / 覆写清单都要跳过的组件：内部链接组件；根的 `transform` / `name` 是「摆放」不算覆写。
fn skip_prefab_replay(cname: &str, is_root: bool) -> bool {
    if cname == PREFAB_SOURCE_COMP || cname == PREFAB_BASE_COMP {
        return true;
    }
    is_root && (cname == "transform" || cname == "name")
}
/// 模板快照 hash：FNV-1a 64 位 → 16 位小写 hex。
fn fnv1a64_hex(bytes: &[u8]) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")
}
/// 预制体文件名去掉 `.prefab` 后缀（`.bases/<stem>@<hash>.base` 的 stem）。
fn prefab_file_stem(file: &str) -> &str {
    if file.len() > 7 && file[file.len() - 7..].eq_ignore_ascii_case(".prefab") {
        &file[..file.len() - 7]
    } else {
        file
    }
}
/// 外层实例刷新前抓下来的「嵌套实例覆写补丁」：外层 `Despawn` 会把嵌套子树一起重建，
/// 刷新完按根名字贴回去（根局部 Transform + 覆写的组件），再让嵌套实例自己的刷新做三方比对。
struct NestedPatch {
    root_name: String,
    root_tr: Transform,
    patches: Vec<(String, String, ComponentValue)>,
}
/// 一次 `refresh_prefab_one` 的结果。
struct RefreshOne {
    old_root: EntityId,
    new_root: EntityId,
    entities: Vec<EntityId>,
    file: String,
    template: Prefab,
    kept: usize,
    added: usize,
    gone: usize,
    had_base: bool,
}
/// 含自己 + 全部子孙的实体数（给「存为预制体」弹窗显示用）。
fn count_subtree(scene: &Scene, id: EntityId) -> usize {
    let mut n = 1;
    for c in scene.children(id) {
        n += count_subtree(scene, *c);
    }
    n
}
/// `assets/prefabs/` 目录签名：`(文件名, 字节数, mtime 毫秒)` 排好序哈希。
/// 资源页拿它轮询 —— 有人在编辑器外面新建 / 修改 / 删了 `.prefab`，签名就变 → 自动 `reload_prefabs`。
fn prefab_dir_sig(dir: &Path) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut rows: Vec<(String, u64, u128)> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.filter_map(|e| e.ok()) {
            let p = e.path();
            if !p.is_file()
                || !p
                    .extension()
                    .map(|x| x.eq_ignore_ascii_case("prefab"))
                    .unwrap_or(false)
            {
                continue;
            }
            let name = p
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let meta = e.metadata().ok();
            let len = meta.as_ref().map(|m| m.len()).unwrap_or(0);
            let mtime = meta
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis())
                .unwrap_or(0);
            rows.push((name, len, mtime));
        }
    }
    rows.sort();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    rows.hash(&mut h);
    h.finish()
}
/// 把弹窗里填的输入解析成 `.scene` 路径（纯字符串规则，不碰文档状态）：
/// - 绝对路径照用；
/// - 相对路径相对 `scenes_dir`（写 `scenes/foo.scene` 则相对 `assets/`）；
/// - 没写扩展名自动补 `.scene`。
fn resolve_scene_path_in(scenes_dir: &str, input: &str) -> Result<PathBuf, String> {
    let t = input.trim().trim_matches('"').trim();
    if t.is_empty() {
        return Err("请填写 .scene 文件名或路径".to_owned());
    }
    let mut p = PathBuf::from(t);
    if p.is_relative() {
        let base = PathBuf::from(scenes_dir);
        let assets = base.parent().map(Path::to_path_buf).unwrap_or_default();
        let first_is_scenes = p
            .components()
            .next()
            .map(|c| {
                c.as_os_str()
                    .to_string_lossy()
                    .eq_ignore_ascii_case("scenes")
            })
            .unwrap_or(false);
        p = if first_is_scenes {
            assets.join(p)
        } else {
            base.join(p)
        };
    }
    if !p
        .extension()
        .map(|e| e.eq_ignore_ascii_case("scene"))
        .unwrap_or(false)
    {
        p.set_extension("scene");
    }
    Ok(p)
}
/// 世界轴 gizmo 长度：至少随相机距离保持约 64 像素，小物件也拖得准。
fn gizmo_len_mm(half: [f32; 3], dist_mm: f32) -> f32 {
    (half[0].max(half[1]).max(half[2]) * 1.7)
        .max(dist_mm * 0.12)
        .clamp(800.0, 40_000.0)
}
fn inverse3(m: [[f32; 3]; 3]) -> Option<[[f32; 3]; 3]> {
    let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    if det.abs() < 1e-12 {
        return None;
    }
    Some([
        [
            (m[1][1] * m[2][2] - m[1][2] * m[2][1]) / det,
            (m[0][2] * m[2][1] - m[0][1] * m[2][2]) / det,
            (m[0][1] * m[1][2] - m[0][2] * m[1][1]) / det,
        ],
        [
            (m[1][2] * m[2][0] - m[1][0] * m[2][2]) / det,
            (m[0][0] * m[2][2] - m[0][2] * m[2][0]) / det,
            (m[0][2] * m[1][0] - m[0][0] * m[1][2]) / det,
        ],
        [
            (m[1][0] * m[2][1] - m[1][1] * m[2][0]) / det,
            (m[0][1] * m[2][0] - m[0][0] * m[2][1]) / det,
            (m[0][0] * m[1][1] - m[0][1] * m[1][0]) / det,
        ],
    ])
}
// ── 四元数 / 旋转矩阵小工具（Gizmo 旋转环与局部坐标写回用；四元数顺序 [x, y, z, w]）
fn quat_ident() -> [f32; 4] {
    [0.0, 0.0, 0.0, 1.0]
}
fn quat_mul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let (ax, ay, az, aw) = (a[0], a[1], a[2], a[3]);
    let (bx, by, bz, bw) = (b[0], b[1], b[2], b[3]);
    [
        aw * bx + ax * bw + ay * bz - az * by,
        aw * by - ax * bz + ay * bw + az * bx,
        aw * bz + ax * by - ay * bx + az * bw,
        aw * bw - ax * bx - ay * by - az * bz,
    ]
}
fn quat_conj(q: [f32; 4]) -> [f32; 4] {
    [-q[0], -q[1], -q[2], q[3]]
}
fn quat_normalize(q: [f32; 4]) -> [f32; 4] {
    let n = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if n < 1e-9 {
        quat_ident()
    } else {
        [q[0] / n, q[1] / n, q[2] / n, q[3] / n]
    }
}
fn quat_rot_vec(q: [f32; 4], v: [f32; 3]) -> [f32; 3] {
    let u = [q[0], q[1], q[2]];
    let w = q[3];
    let uv = [
        u[1] * v[2] - u[2] * v[1],
        u[2] * v[0] - u[0] * v[2],
        u[0] * v[1] - u[1] * v[0],
    ];
    let uuv = [
        u[1] * uv[2] - u[2] * uv[1],
        u[2] * uv[0] - u[0] * uv[2],
        u[0] * uv[1] - u[1] * uv[0],
    ];
    [
        v[0] + 2.0 * (w * uv[0] + uuv[0]),
        v[1] + 2.0 * (w * uv[1] + uuv[1]),
        v[2] + 2.0 * (w * uv[2] + uuv[2]),
    ]
}
fn quat_from_axis_angle(axis: [f32; 3], angle: f32) -> [f32; 4] {
    let len = (axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2]).sqrt();
    if len < 1e-9 {
        return quat_ident();
    }
    let h = angle * 0.5;
    let s = h.sin() / len;
    [axis[0] * s, axis[1] * s, axis[2] * s, h.cos()]
}
fn quat_from_q30(q: [i32; 4]) -> [f32; 4] {
    let s = Q30_ONE as f32;
    quat_normalize([q[0] as f32 / s, q[1] as f32 / s, q[2] as f32 / s, q[3] as f32 / s])
}
fn quat_to_q30(q: [f32; 4]) -> [i32; 4] {
    let q = quat_normalize(q);
    let s = Q30_ONE as f32;
    [
        (q[0] * s).round() as i32,
        (q[1] * s).round() as i32,
        (q[2] * s).round() as i32,
        (q[3] * s).round() as i32,
    ]
}
/// 去掉每列长度 → 纯旋转矩阵（父/实体世界线性里含缩放，取方向用）。
fn orthonorm_cols(m: [[f32; 3]; 3]) -> [[f32; 3]; 3] {
    let mut r = m;
    for c in 0..3 {
        let len = (m[0][c] * m[0][c] + m[1][c] * m[1][c] + m[2][c] * m[2][c]).sqrt();
        if len > 1e-9 {
            for row in 0..3 {
                r[row][c] = m[row][c] / len;
            }
        }
    }
    r
}
/// 纯旋转矩阵（列归一化后）→ 四元数 [x, y, z, w]。
fn quat_from_rot_mat(m: [[f32; 3]; 3]) -> [f32; 4] {
    let tr = m[0][0] + m[1][1] + m[2][2];
    let q = if tr > 0.0 {
        let s = (tr + 1.0).sqrt() * 2.0;
        [
            (m[2][1] - m[1][2]) / s,
            (m[0][2] - m[2][0]) / s,
            (m[1][0] - m[0][1]) / s,
            0.25 * s,
        ]
    } else if m[0][0] > m[1][1] && m[0][0] > m[2][2] {
        let s = (1.0 + m[0][0] - m[1][1] - m[2][2]).sqrt() * 2.0;
        [
            0.25 * s,
            (m[0][1] + m[1][0]) / s,
            (m[0][2] + m[2][0]) / s,
            (m[2][1] - m[1][2]) / s,
        ]
    } else if m[1][1] > m[2][2] {
        let s = (1.0 + m[1][1] - m[0][0] - m[2][2]).sqrt() * 2.0;
        [
            (m[0][1] + m[1][0]) / s,
            0.25 * s,
            (m[1][2] + m[2][1]) / s,
            (m[0][2] - m[2][0]) / s,
        ]
    } else {
        let s = (1.0 + m[2][2] - m[0][0] - m[1][1]).sqrt() * 2.0;
        [
            (m[0][2] + m[2][0]) / s,
            (m[1][2] + m[2][1]) / s,
            0.25 * s,
            (m[1][0] - m[0][1]) / s,
        ]
    };
    quat_normalize(q)
}
fn dist_to_seg(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_sq().max(1e-6)).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}
fn hit_gizmo(geo: &GizmoGeo, pos: Pos2, mode: GizmoMode) -> Option<usize> {
    if mode == GizmoMode::Rotate {
        return hit_gizmo_ring(geo, pos).map(|(axis, _, _)| axis);
    }
    let mut best: Option<(f32, usize)> = None;
    for (i, e) in geo.ends.iter().enumerate() {
        let Some(e) = e else { continue };
        let d = dist_to_seg(pos, geo.origin, *e);
        let reach = if mode == GizmoMode::Scale { 12.0 } else { 11.0 };
        if d <= reach && best.map(|(bd, _)| d < bd).unwrap_or(true) {
            best = Some((d, i));
        }
    }
    best.map(|(_, i)| i)
}
fn pick_entity(scene: &Scene, cam: &OrbitCam, rect: Rect, pos: Pos2) -> Option<EntityId> {
    let mut best: Option<(f32, EntityId)> = None;
    for id in scene.entities() {
        let Some(ent) = scene.entity(id) else {
            continue;
        };
        if !ent.visible().unwrap_or(true) {
            continue;
        }
        if let Some(h) = component_half_mm(ent) {
            // 地面大板不参与点选（从场景树选它）
            if h[0] > 15_000.0 && h[2] > 15_000.0 {
                continue;
            }
        }
        let Ok(aff) = scene.world_transform(id) else {
            continue;
        };
        let wpt = [
            aff.translation[0] as f32,
            aff.translation[1] as f32,
            aff.translation[2] as f32,
        ];
        let Some((p, _)) = cam.project(wpt, rect) else {
            continue;
        };
        if !rect.contains(p) {
            continue;
        }
        let d = p.distance(pos);
        let asset = component_i64(ent, "render.asset");
        let threshold = if matches!(asset, Some(10..=17)) {
            24.0
        } else {
            40.0
        };
        if d <= threshold && best.map(|(bd, _)| d < bd).unwrap_or(true) {
            best = Some((d, id));
        }
    }
    best.map(|(_, id)| id)
}
/// 相机空间近裁剪后的线段投影：世界线段有一端在镜头背后时裁到近平面再投到屏幕（地面网格用）。
fn cam_seg(cam: &OrbitCam, a: [f32; 3], b: [f32; 3], rect: Rect) -> Option<(Pos2, Pos2)> {
    let (right, up, forward) = cam.basis();
    let eye = cam.eye();
    let to_cam = |p: [f32; 3]| -> [f32; 3] {
        let rel = [p[0] - eye[0], p[1] - eye[1], p[2] - eye[2]];
        [
            rel[0] * right[0] + rel[1] * right[1] + rel[2] * right[2],
            rel[0] * up[0] + rel[1] * up[1] + rel[2] * up[2],
            rel[0] * forward[0] + rel[1] * forward[1] + rel[2] * forward[2],
        ]
    };
    let mut ca = to_cam(a);
    let mut cb = to_cam(b);
    let near = 40.0_f32;
    if ca[2] <= near && cb[2] <= near {
        return None;
    }
    if ca[2] < near {
        let t = (near - ca[2]) / (cb[2] - ca[2]);
        ca = [
            ca[0] + (cb[0] - ca[0]) * t,
            ca[1] + (cb[1] - ca[1]) * t,
            near,
        ];
    } else if cb[2] < near {
        let t = (near - cb[2]) / (ca[2] - cb[2]);
        cb = [
            cb[0] + (ca[0] - cb[0]) * t,
            cb[1] + (ca[1] - cb[1]) * t,
            near,
        ];
    }
    let aspect = (rect.width() / rect.height().max(1.0)).max(0.1);
    let screen = |c: [f32; 3]| -> Pos2 {
        let half_h = c[2] * 0.577_350_3;
        let ndc_x = c[0] / (half_h * aspect);
        let ndc_y = c[1] / half_h;
        pos2(
            rect.center().x + ndc_x * rect.width() * 0.5,
            rect.center().y - ndc_y * rect.height() * 0.5,
        )
    };
    Some((screen(ca), screen(cb)))
}
/// 按内核 `Scene` 的 `world_transform` + `render.half_mm` 画真实场景。
fn paint_view(
    painter: &egui::Painter,
    rect: Rect,
    scene: &Scene,
    cam: OrbitCam,
    selected: &BTreeSet<EntityId>,
    primary: Option<EntityId>,
    _theme: &Theme,
    img: Option<egui::TextureId>,
    gizmo_mode: GizmoMode,
    gizmo_local: bool,
    gizmo_hover: Option<usize>,
) {
    // ── 天空 + 地面底 + 大范围网格：像新开的 3D 场景那样，有天空、有远处的地平线、脚下是一大片空地 ──
    // 无穷远水平线的屏幕位置：ndc_y = −tan(pitch) / tan(vfov/2)（垂直 FOV 60° → tan 30° = 0.57735）
    let horizon_y = {
        let ndc = (-cam.pitch.to_radians().tan()) / 0.577_350_3;
        (rect.center().y - ndc * rect.height() * 0.5).clamp(rect.top(), rect.bottom())
    };
    // 天空：顶部深蓝灰 → 近地平线转亮；地平线上方再叠一条暖色雾带
    if horizon_y > rect.top() + 1.0 {
        let sky = Rect::from_min_max(rect.left_top(), pos2(rect.right(), horizon_y));
        ui_kit::widgets::vgradient(
            painter,
            sky,
            Color32::from_rgb(0x1D, 0x28, 0x36),
            Color32::from_rgb(0x66, 0x78, 0x8A),
        );
        let band_h = (horizon_y - rect.top()) * 0.26;
        let band = Rect::from_min_max(pos2(rect.left(), horizon_y - band_h), pos2(rect.right(), horizon_y));
        ui_kit::widgets::vgradient(
            painter,
            band,
            Color32::from_rgba_unmultiplied(238, 222, 200, 0),
            Color32::from_rgba_unmultiplied(238, 222, 200, 54),
        );
    }
    // 地面：地平线处雾灰 → 近处深色，不再是一片纯黑
    if horizon_y < rect.bottom() - 1.0 {
        let ground = Rect::from_min_max(pos2(rect.left(), horizon_y), rect.right_bottom());
        ui_kit::widgets::vgradient(
            painter,
            ground,
            Color32::from_rgb(0x4A, 0x51, 0x59),
            Color32::from_rgb(0x13, 0x12, 0x11),
        );
        // 地平线亮线
        painter.line_segment(
            [pos2(rect.left(), horizon_y), pos2(rect.right(), horizon_y)],
            Stroke::new(1.2_f32, Color32::from_rgba_unmultiplied(232, 224, 210, 76)),
        );
    }
    // 网格：±176 m 大范围，每 20 m 一条主线；离镜头越远越淡，往地平线方向自然收掉
    let grid_n: i32 = 44;
    let step = 4_000.0f32;
    let span = grid_n as f32 * step;
    for i in -grid_n..=grid_n {
        let v = i as f32 * step;
        let fade: f32 = (1.0 - (i.abs() as f32 / grid_n as f32).powf(1.25)).clamp(0.0, 1.0);
        let main = i % 5 == 0;
        let alpha: f32 = if i == 0 {
            66.0
        } else if main {
            16.0 + 42.0 * fade
        } else {
            8.0 + 30.0 * fade
        };
        let col = Color32::from_rgba_unmultiplied(206, 212, 220, alpha.round().clamp(0.0, 255.0) as u8);
        if let Some((a, b)) = cam_seg(&cam, [v, 0.0, -span], [v, 0.0, span], rect) {
            painter.line_segment([a, b], Stroke::new(1.0_f32, col));
        }
        if let Some((a, b)) = cam_seg(&cam, [-span, 0.0, v], [span, 0.0, v], rect) {
            painter.line_segment([a, b], Stroke::new(1.0_f32, col));
        }
    }
    // 真渲染贴图铺在网格之上（背景 alpha=0，空处透出网格）；这里只补逻辑节点标记与选中描边。
    if let Some(tid) = img {
        painter.image(
            tid,
            rect,
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    }
    // 没有 render.asset 的逻辑节点（crystal-cluster / rotated-sculpture）：小菱形标记。
    for id in scene.entities() {
        let Some(ent) = scene.entity(id) else {
            continue;
        };
        if ent.component("render.asset").is_some() {
            continue;
        }
        let Ok(aff) = scene.world_transform(id) else {
            continue;
        };
        let wp = [
            aff.translation[0] as f32,
            aff.translation[1] as f32,
            aff.translation[2] as f32,
        ];
        let Some((p, _)) = cam.project(wp, rect) else {
            continue;
        };
        let r = 6.0;
        let pts = vec![
            p + vec2(0.0, -r),
            p + vec2(r, 0.0),
            p + vec2(0.0, r),
            p + vec2(-r, 0.0),
        ];
        let col = asset_color(component_i64(ent, "render.asset"));
        let stroke = if selected.contains(&id) {
            Stroke::new(2.0_f32, ACCENT)
        } else {
            Stroke::new(1.3_f32, Colors::alpha(col, 230))
        };
        painter.add(egui::Shape::convex_polygon(
            pts,
            Colors::alpha(col, 90),
            stroke,
        ));
    }
    // 选中实体（多选时全部）：half_mm 盒体 12 条棱描成暖铜色；主选中最亮、其余稍淡。
    for &id in selected {
        if let (Some(ent), Ok(aff)) = (scene.entity(id), scene.world_transform(id)) {
            if let Some(half) = component_half_mm(ent) {
                let local = box_corners(half);
                let mut pts = [None; 8];
                for (i, c) in local.iter().enumerate() {
                    pts[i] = cam
                        .project(apply_affine(aff.linear, aff.translation, *c), rect)
                        .map(|(p, _)| p);
                }
                let is_primary = primary == Some(id);
                let lw = if half[0] > 15_000.0 {
                    if is_primary {
                        1.2_f32
                    } else {
                        1.0_f32
                    }
                } else if is_primary {
                    1.6_f32
                } else {
                    1.3_f32
                };
                let a = if is_primary { 235 } else { 150 };
                for (a_i, b_i) in BOX_EDGES {
                    if let (Some(pa), Some(pb)) = (pts[a_i], pts[b_i]) {
                        painter.line_segment([pa, pb], Stroke::new(lw, Colors::alpha(ACCENT, a)));
                    }
                }
            }
        }
    }
    // Gizmo（移动箭头 / 旋转环 / 缩放块）+ 名牌：单选画在自己身上；多选画在整组中心。
    let roots = top_roots_in(scene, selected);
    if let Some(g) = gizmo_geo(scene, &cam, &roots, rect, gizmo_mode, gizmo_local) {
        let colors = [
            Color32::from_rgb(0xE0, 0x6C, 0x5C),
            Color32::from_rgb(0x7F, 0xD9, 0x8F),
            Color32::from_rgb(0x6E, 0x9B, 0xE8),
        ];
        let labels = ["X", "Y", "Z"];
        match gizmo_mode {
            GizmoMode::Move => {
                for i in 0..3 {
                    let col = colors[i];
                    let hov = gizmo_hover == Some(i);
                    if let Some(p) = g.ends[i] {
                        painter.line_segment(
                            [g.origin, p],
                            Stroke::new(if hov { 4.0_f32 } else { 2.6_f32 }, col),
                        );
                        let r = if hov { 7.5 } else { 6.0 };
                        painter.circle_filled(p, r, col);
                        painter.circle_stroke(
                            p,
                            r,
                            Stroke::new(
                                if hov { 1.8_f32 } else { 1.2_f32 },
                                Color32::from_rgba_unmultiplied(0, 0, 0, 130),
                            ),
                        );
                        painter.text(
                            p + vec2(8.0, -8.0),
                            Align2::LEFT_BOTTOM,
                            labels[i],
                            FontId::proportional(11.0),
                            col,
                        );
                    }
                }
            }
            GizmoMode::Scale => {
                for i in 0..3 {
                    let col = colors[i];
                    let hov = gizmo_hover == Some(i);
                    if let Some(p) = g.ends[i] {
                        let mid = g.origin + (p - g.origin) * 0.65;
                        painter.line_segment(
                            [g.origin, mid],
                            Stroke::new(
                                if hov { 3.2_f32 } else { 2.2_f32 },
                                Colors::alpha(col, if hov { 255 } else { 210 }),
                            ),
                        );
                        let half = if hov { 7.0 } else { 5.5 };
                        let sq = Rect::from_center_size(p, vec2(half * 2.0, half * 2.0));
                        painter.rect_filled(sq, CornerRadius::same(2), col);
                        painter.rect_stroke(
                            sq,
                            CornerRadius::same(2),
                            Stroke::new(
                                if hov { 1.8_f32 } else { 1.2_f32 },
                                if hov {
                                    Color32::WHITE
                                } else {
                                    Color32::from_rgba_unmultiplied(0, 0, 0, 140)
                                },
                            ),
                            egui::StrokeKind::Inside,
                        );
                        painter.text(
                            p + vec2(10.0, -10.0),
                            Align2::LEFT_BOTTOM,
                            labels[i],
                            FontId::proportional(11.0),
                            col,
                        );
                    }
                }
            }
            GizmoMode::Rotate => {
                for i in 0..3 {
                    let col = colors[i];
                    let hov = gizmo_hover == Some(i);
                    let ring = &g.rings[i];
                    let n = ring.len();
                    let mut best_label: Option<Pos2> = None;
                    for k in 0..n {
                        let (Some(a), Some(b)) = (ring[k], ring[(k + 1) % n]) else {
                            continue;
                        };
                        painter.line_segment(
                            [a, b],
                            Stroke::new(
                                if hov { 3.6_f32 } else { 2.0_f32 },
                                if hov { Color32::WHITE } else { Colors::alpha(col, 235) },
                            ),
                        );
                        if best_label.map(|p| b.x > p.x + 4.0).unwrap_or(true) {
                            best_label = Some(a);
                        }
                    }
                    if let Some(p) = best_label {
                        painter.text(
                            p + vec2(3.0, 0.0),
                            Align2::LEFT_CENTER,
                            labels[i],
                            FontId::proportional(11.0),
                            col,
                        );
                    }
                }
            }
        }
        painter.circle_filled(g.origin, 3.2, ACCENT);
        let mode_zh = match gizmo_mode {
            GizmoMode::Move => "移动",
            GizmoMode::Rotate => "旋转",
            GizmoMode::Scale => "缩放",
        };
        let space_zh = if gizmo_local { "局部" } else { "世界" };
        let tag_txt = if selected.len() > 1 {
            format!(
                "已选 {} 个实体 · 整组{}（{}轴 · 1 步撤销）",
                selected.len(),
                mode_zh,
                space_zh
            )
        } else {
            match primary.or_else(|| roots.first().copied()) {
                Some(id) => format!(
                    "{}  #{} · {} · {}",
                    scene.name(id).unwrap_or("未命名"),
                    id,
                    mode_zh,
                    space_zh
                ),
                None => String::new(),
            }
        };
        if !tag_txt.is_empty() {
            let galley = painter.layout_no_wrap(
                tag_txt,
                FontId::proportional(11.5),
                Color32::from_rgb(0x1A, 0x12, 0x09),
            );
            let tag = Rect::from_center_size(
                g.origin + vec2(0.0, -26.0),
                galley.size() + vec2(16.0, 8.0),
            );
            painter.rect_filled(tag, CornerRadius::same(8), ACCENT);
            painter.galley(tag.center() - galley.size() * 0.5, galley, Color32::BLACK);
        }
    }
}
// 让编辑器入口引用到（open_default 已在 app.rs 使用；这里给测试留一个显式构造路径）。
#[allow(dead_code)]
pub fn open_for_test(src: &Path) -> Result<KernelScene, String> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let work = std::env::temp_dir().join(format!(
        "trit-editor-kernel-test-{}-{nanos}",
        std::process::id()
    ));
    let s = KernelScene::open_work(src, &work)?;
    let _ = std::fs::remove_dir_all(&work);
    Ok(s)
}
#[cfg(test)]
mod tests {
    use super::*;
    fn src_scene() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/scenes/crystal_slice.scene")
    }
    #[test]
    fn opens_real_kernel_scene_and_edits_roundtrip() {
        let work = std::env::temp_dir().join(format!("trit-editor-k-test-{}", std::process::id()));
        let mut s = KernelScene::open_work(&src_scene(), &work).unwrap();
        assert_eq!(
            s.entity_count(),
            20,
            "真实 crystal_slice.scene 应有 20 个实体"
        );
        let id = s.selected().expect("默认应选中 crystal-cluster");
        assert_eq!(s.doc.scene().name(id), Some("crystal-cluster"));
        // 拖动事务：12 次 SetTransform 合并成 1 步撤销
        let base = s.doc.scene().transform(id).unwrap();
        let undo0 = s.doc.undo_depth();
        s.begin_gesture("拖动 Transform");
        for step in 1..=12i64 {
            let mut tr = base;
            tr.translation_mm = [step * 100, 1600, 0];
            s.set_transform_live(id, tr);
        }
        assert_eq!(s.doc.undo_depth(), undo0);
        s.finish_gesture();
        assert_eq!(s.doc.undo_depth(), undo0 + 1);
        assert!(s.dirty);
        assert!(s.status.contains("合并为 1 步撤销"), "{}", s.status);
        s.undo();
        assert_eq!(
            s.doc.scene().transform(id).unwrap().translation_mm,
            base.translation_mm
        );
        // 新建方块 → 真实内核多一个实体
        let n0 = s.entity_count();
        s.spawn_new(SpawnKind::Cube, None);
        assert_eq!(s.entity_count(), n0 + 1);
        let new_id = s.selected().unwrap();
        assert_eq!(s.doc.scene().name(new_id), Some("方块 1"));
        s.despawn_selected();
        assert_eq!(s.entity_count(), n0);
        // 保存只写工作副本，不碰源资产
        let src_before = std::fs::read(&s.source).unwrap();
        s.save_work();
        assert!(s.path.exists());
        assert_eq!(std::fs::read(&s.source).unwrap(), src_before);
        let _ = std::fs::remove_dir_all(&work);
    }
    #[test]
    fn yaw_q30_roundtrip_and_yaw_only_reads_zero() {
        let q = q30_from_yaw_deg(-45.0);
        assert!((yaw_deg_from_q30(q) + 45.0).abs() < 0.01);
        assert!((yaw_deg_from_q30([0, 0, 0, Q30_ONE]) - 0.0).abs() < 0.001);
    }
    fn find_named(s: &KernelScene, name: &str) -> EntityId {
        s.doc
            .scene()
            .entities()
            .into_iter()
            .find(|id| s.doc.scene().name(*id) == Some(name))
            .unwrap_or_else(|| panic!("找不到实体 {name}"))
    }
    #[test]
    fn multi_select_copy_paste_and_reparent_roundtrip() {
        let work = std::env::temp_dir().join(format!("trit-editor-k2-test-{}", std::process::id()));
        let mut s = KernelScene::open_work(&src_scene(), &work).unwrap();
        let t1 = find_named(&s, "tower-1");
        let t3 = find_named(&s, "tower-3");
        let sc = find_named(&s, "sentinel-c");
        let cc = find_named(&s, "crystal-cluster");
        let c1 = find_named(&s, "crystal-1");
        // 多选：tower-1..4
        assert_eq!(
            s.select_by_names(&["tower-1", "tower-2", "tower-3", "tower-4"]),
            4
        );
        assert_eq!(s.multi_len(), 4);
        assert_eq!(s.selected(), Some(t1), "主选中 = 第一个");
        // Ctrl+点 减选 tower-1（主选中）→ 主选中挪到剩下的第一个
        s.toggle_select(t1);
        assert_eq!(s.multi_len(), 3);
        assert!(s.selected().is_some());
        assert_ne!(s.selected(), Some(t1));
        // Ctrl+点 减选 tower-3（非主选中）→ 主选中不动
        let primary_before = s.selected();
        s.toggle_select(t3);
        assert_eq!(s.multi_len(), 2);
        assert_eq!(s.selected(), primary_before);
        // Ctrl+点 加回 tower-1 / tower-3 → 回到 4 个，最后一次加的当主选中
        s.toggle_select(t1);
        s.toggle_select(t3);
        assert_eq!(s.multi_len(), 4);
        assert_eq!(s.selected(), Some(t3));
        // Shift 连选：锚点 tower-1 → crystal-8，整段都在多选里
        let c8 = find_named(&s, "crystal-8");
        s.select(t1);
        s.range_select(c8);
        assert!(
            s.multi_len() >= 10,
            "tower-1..crystal-8 应连选成一段，实际 {}",
            s.multi_len()
        );
        assert!(s.multi.contains(&t3) && s.multi.contains(&cc) && s.multi.contains(&c8));
        // Esc 退多选：只留主选中
        assert!(s.escape_multi());
        assert_eq!(s.multi_len(), 1);
        assert_eq!(s.selected(), Some(c8));
        // Ctrl+A 全选 / 取消
        s.select_all();
        assert_eq!(s.multi_len(), 20);
        s.clear_selection();
        assert_eq!(s.multi_len(), 0);
        assert!(s.selected().is_none());
        // 复制 4 个塔 → ComposeScene 粘贴：+4 实体、1 步撤销、新副本被选中
        assert_eq!(
            s.select_by_names(&["tower-1", "tower-2", "tower-3", "tower-4"]),
            4
        );
        assert_eq!(s.copy_selected(), 4);
        let n0 = s.entity_count();
        let undo0 = s.doc.undo_depth();
        assert!(s.paste_clipboard());
        assert_eq!(s.entity_count(), n0 + 4);
        assert_eq!(
            s.doc.undo_depth(),
            undo0 + 1,
            "ComposeScene 粘贴只占 1 步撤销"
        );
        assert_eq!(s.multi_len(), 4, "粘贴后选中 4 个新副本根");
        let new_roots = s.selected_list();
        assert_eq!(new_roots.len(), 4);
        for r in &new_roots {
            assert!(![t1, t3].contains(r), "新副本必须是新 id");
            let nm = s.doc.scene().name(*r).unwrap_or("");
            assert!(nm.starts_with("tower-"), "副本保留原名：{nm}");
            assert!(
                s.doc
                    .scene()
                    .entity(*r)
                    .and_then(|e| e.component("render.asset"))
                    .is_some(),
                "副本带着原组件"
            );
        }
        assert!(s.status.contains("已粘贴"), "{}", s.status);
        s.undo();
        assert_eq!(s.entity_count(), n0);
        s.redo();
        assert_eq!(s.entity_count(), n0 + 4);
        // 粘贴为子实体：把剪贴板挂到 rotated-beam 下面
        let beam = find_named(&s, "rotated-beam");
        let kids0 = s.doc.scene().children(beam).len();
        assert!(s.paste_into(Some(beam)));
        assert_eq!(s.doc.scene().children(beam).len(), kids0 + 4);
        assert_eq!(s.entity_count(), n0 + 8);
        // 批量删除：选中那 4 个新子件 → 1 个事务 = 1 步撤销
        let undo1 = s.doc.undo_depth();
        s.select_by_names(&["tower-2", "tower-4"]);
        // 下面会再精确选
        let targets: Vec<EntityId> = s.doc.scene().children(beam).to_vec();
        s.multi = targets.iter().copied().collect();
        let _ = s.doc.select(targets[0]);
        let before_del = s.entity_count();
        s.despawn_selected();
        assert_eq!(s.entity_count(), before_del - 4);
        assert_eq!(s.doc.undo_depth(), undo1 + 1, "批量删除合并为 1 步撤销");
        s.undo();
        assert_eq!(s.entity_count(), before_del);
        s.redo();
        assert_eq!(s.entity_count(), before_del - 4);
        // 拖树改父子：sentinel-c → crystal-cluster（SetParent）
        let u2 = s.doc.undo_depth();
        assert!(s.reparent_entities(&[sc], Some(cc)));
        assert_eq!(s.doc.scene().parent(sc), Some(cc));
        assert!(s.doc.scene().children(cc).contains(&sc));
        assert_eq!(s.doc.undo_depth(), u2 + 1);
        // 拒绝成环：crystal-cluster 不能挂到它的子孙 crystal-1 下面
        assert!(!s.reparent_entities(&[cc], Some(c1)));
        assert_eq!(s.doc.scene().parent(cc), None);
        assert!(
            s.error.as_deref().unwrap_or("").contains("子孙"),
            "{:?}",
            s.error
        );
        // 拒绝挂到原来的父下面
        assert!(!s.reparent_entities(&[sc], Some(cc)));
        // 移到根（取消父子）
        s.error = None;
        assert!(s.reparent_entities(&[sc], None));
        assert_eq!(s.doc.scene().parent(sc), None);
        // 撤销两次 → SetParent 前状态
        s.undo();
        assert_eq!(s.doc.scene().parent(sc), Some(cc));
        s.undo();
        assert_eq!(s.doc.scene().parent(sc), None);
        // 多选整组拖：tower-1 + tower-2 一起挂到 sentinel-a 下面（批量事务 1 步撤销）
        let sa = find_named(&s, "sentinel-a");
        let t2 = find_named(&s, "tower-2");
        let u3 = s.doc.undo_depth();
        assert!(s.reparent_entities(&[t1, t2], Some(sa)));
        assert_eq!(s.doc.scene().parent(t1), Some(sa));
        assert_eq!(s.doc.scene().parent(t2), Some(sa));
        assert_eq!(s.doc.undo_depth(), u3 + 1, "整组拖 = 1 个事务 = 1 步撤销");
        s.undo();
        assert_eq!(s.doc.scene().parent(t1), None);
        assert_eq!(s.doc.scene().parent(t2), None);
        let _ = std::fs::remove_dir_all(&work);
    }
    #[test]
    fn open_other_scene_and_save_as_write_real_files() {
        let work = std::env::temp_dir().join(format!("trit-editor-k3-test-{}", std::process::id()));
        let mut s = KernelScene::open_work(&src_scene(), &work).unwrap();
        // 打开其它 .scene：crystal_run.scene（真实工程场景，走内核 SceneDocument）
        let run = s.scenes_dir().join("crystal_run.scene");
        assert!(run.is_file(), "assets/scenes/crystal_run.scene 应存在");
        assert!(s.open_scene(&run));
        assert_eq!(s.file_name(), "crystal_run.scene");
        assert_eq!(s.source, run);
        assert!(s.entity_count() > 0);
        assert!(s.status.contains("已打开场景"), "{}", s.status);
        let run_entities = s.entity_count();
        // 路径解析规则：相对 → assets/scenes/；scenes/ 前缀 → assets/；自动补 .scene
        assert_eq!(
            s.resolve_scene_path("foo").unwrap(),
            s.scenes_dir().join("foo.scene")
        );
        assert_eq!(
            s.resolve_scene_path("scenes/bar").unwrap(),
            s.scenes_dir()
                .parent()
                .unwrap()
                .join("scenes")
                .join("bar.scene")
        );
        assert!(s.resolve_scene_path("  ").is_err());
        // 打错文件名：留在「打开」弹窗里报错，不换场景
        s.commit_open_input("nope_missing.scene".to_owned());
        match &s.dlg {
            Some(SceneDlg::Open { error: Some(e), .. }) => assert!(e.contains("文件不存在"), "{e}"),
            _ => panic!("应留在打开弹窗并报错"),
        }
        assert_eq!(s.file_name(), "crystal_run.scene");
        // 另存为：写到临时目录（不污染工程资产），文件真实落盘 + 能被内核重新打开
        s.dlg = None;
        let dest = work.join("saved_copy.scene");
        s.commit_save_as(dest.display().to_string());
        assert!(dest.is_file(), "另存为必须真的写出 .scene 文件");
        assert_eq!(s.source, dest, "另存为后当前源切到新文件");
        assert!(!s.dirty && s.dlg.is_none());
        assert!(
            s.path.ends_with("saved_copy.scene"),
            "工作副本跟着换名：{:?}",
            s.path
        );
        assert!(s.status.contains("另存为"), "{}", s.status);
        let reopened = trit_editor::SceneDocument::open(&dest).unwrap();
        assert_eq!(reopened.scene().entities().len(), run_entities);
        // 新路径再保存也是真写盘（Ctrl+S 跟着走）
        let mut tr = s
            .doc
            .scene()
            .transform(find_named(&s, "crystal-cluster"))
            .unwrap();
        tr.translation_mm[0] += 500;
        let cc = find_named(&s, "crystal-cluster");
        s.select(cc);
        s.apply(SceneEditCommand::SetTransform {
            entity: cc,
            transform: tr,
        });
        assert!(s.dirty);
        s.save_project();
        assert!(!s.dirty);
        assert!(s.error.is_none(), "{:?}", s.error);
        let after = trit_editor::SceneDocument::open(&dest).unwrap();
        assert_eq!(
            after.scene().transform(cc).unwrap().translation_mm[0],
            tr.translation_mm[0],
            "Ctrl+S 写到另存为的新文件"
        );
        // 脏了以后点「打开」→ 先弹未保存确认，不直接换场景
        s.dirty = true;
        s.commit_open_input("crystal_slice.scene".to_owned());
        assert!(
            matches!(s.dlg, Some(SceneDlg::ConfirmOpen { .. })),
            "有未保存改动应先确认"
        );
        assert_eq!(s.source, dest);
        let _ = std::fs::remove_dir_all(&work);
    }
    #[test]
    fn prefab_capture_save_and_instantiate_roundtrip() {
        // 在临时目录里搭一份 assets 树（scenes/ + 空 prefabs/），不写脏工程真实 assets/prefabs
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "trit-editor-k4-prefab-{}-{nanos}",
            std::process::id()
        ));
        let assets = root.join("assets");
        let scenes = assets.join("scenes");
        std::fs::create_dir_all(&scenes).unwrap();
        let scene_copy = scenes.join("crystal_slice.scene");
        std::fs::copy(src_scene(), &scene_copy).unwrap();
        let work = root.join("work");
        let mut s = KernelScene::open_work(&scene_copy, &work).unwrap();
        assert!(s.prefabs.is_empty(), "临时 assets 里还没有预制体");
        assert_eq!(s.prefabs_dir(), assets.join("prefabs"));
        assert!(s.error.is_none(), "{:?}", s.error);
        // 文件名清洗：Windows 禁用字符 / 空白 → _，结尾的点和 _ 去掉，中文保留
        assert_eq!(sanitize_prefab_stem("  a/b:c*?\"<>|  d. "), "a_b_c_d");
        assert_eq!(sanitize_prefab_stem("水晶 簇"), "水晶_簇");
        assert_eq!(sanitize_prefab_stem("***"), "");
        let cc = find_named(&s, "crystal-cluster");
        let kids = s.doc.scene().children(cc).len();
        assert!(kids >= 8, "crystal-cluster 应带着水晶子孙，实际 {kids}");
        let n0 = s.entity_count();
        let undo0 = s.doc.undo_depth();
        // 右键「存为预制体…」→ 默认填实体名（不重名）
        s.begin_save_prefab(cc);
        match &s.dlg {
            Some(SceneDlg::SavePrefab {
                entity,
                input,
                error,
                ..
            }) => {
                assert_eq!(*entity, cc);
                assert_eq!(input, "crystal-cluster");
                assert!(error.is_none());
            }
            _ => panic!("应弹出「存为预制体」弹窗"),
        }
        // 空名字：留在弹窗里报错，不写盘
        s.commit_save_prefab(cc, "   ".to_owned(), false);
        match &s.dlg {
            Some(SceneDlg::SavePrefab { error: Some(e), .. }) => {
                assert!(e.contains("请填写"), "{e}")
            }
            _ => panic!("空名字应留在弹窗报错"),
        }
        assert!(!s.prefabs_dir().join("crystal-cluster.prefab").exists());
        // 正式落盘：trit-prefab 1 文本 · 含根 + 全部子孙 · 不占撤销 · 不改脏
        s.commit_save_prefab(cc, "水晶簇".to_owned(), false);
        assert!(s.dlg.is_none(), "成功后弹窗关闭");
        let saved = s.prefabs_dir().join("水晶簇.prefab");
        assert!(saved.is_file(), "assets/prefabs/水晶簇.prefab 应落盘");
        let text = std::fs::read_to_string(&saved).unwrap();
        assert!(
            text.starts_with("trit-prefab 1"),
            "内核 trit-prefab 1 文本：{}",
            &text[..40.min(text.len())]
        );
        assert!(text.contains("name \"水晶簇\""), "{text}");
        let reparsed = Prefab::from_text(&text).unwrap();
        assert_eq!(reparsed.len(), 1 + kids);
        assert_eq!(reparsed.name(), "水晶簇");
        assert_eq!(
            reparsed.root().component("render.asset"),
            s.doc
                .scene()
                .entity(cc)
                .and_then(|e| e.component("render.asset")),
            "根组件原样进预制体"
        );
        assert_eq!(s.doc.undo_depth(), undo0, "存预制体不占撤销");
        assert!(!s.dirty, "存预制体不改脏场景");
        assert_eq!(s.entity_count(), n0, "场景实体数不变");
        assert!(
            s.status.contains("已存为预制体") && s.status.contains("不占撤销"),
            "{}",
            s.status
        );
        assert_eq!(s.prefabs.len(), 1);
        assert_eq!(s.prefabs[0].name, "水晶簇");
        assert_eq!(s.prefabs[0].file, "水晶簇.prefab");
        assert_eq!(s.prefabs[0].entities, 1 + kids);
        // 同名再存：拒绝覆盖
        s.begin_save_prefab(cc);
        let again = match &s.dlg {
            Some(SceneDlg::SavePrefab { input, .. }) => input.clone(),
            _ => panic!("应再弹窗"),
        };
        assert_ne!(again, "水晶簇", "默认名遇到重名自动换一个（_2）");
        s.commit_save_prefab(cc, "水晶簇".to_owned(), false);
        match &s.dlg {
            Some(SceneDlg::SavePrefab { error: Some(e), .. }) => {
                assert!(e.contains("已存在") && e.contains("不覆盖"), "{e}")
            }
            _ => panic!("重名应留在弹窗报错"),
        }
        assert_eq!(
            std::fs::read_to_string(&saved).unwrap(),
            text,
            "已有预制体文件不能被改"
        );
        // 明确 overwrite=true（弹窗里点「覆盖已有」）才会替换模板
        s.commit_save_prefab(cc, "水晶簇".to_owned(), true);
        assert!(s.dlg.is_none(), "覆盖成功弹窗关闭");
        assert!(s.status.contains("已覆盖预制体"), "{}", s.status);
        assert_eq!(s.prefabs.len(), 1);
        assert_eq!(std::fs::read_to_string(&saved).unwrap(), text);
        s.dlg = None;
        // 实例化到场景根（视口落点）：+N 实体、新 id、根改名「xxx 副本」、根位置 = 落点、prefab.source 链接、1 步撤销
        let pf = s.prefabs[0].prefab.clone();
        let before = s.entity_count();
        let undo1 = s.doc.undo_depth();
        let existing: BTreeSet<EntityId> = s.doc.scene().entities().into_iter().collect();
        assert!(s.instantiate_prefab(
            &pf,
            Some([1200.0, 0.0, -800.0]),
            None,
            Some("水晶簇.prefab")
        ));
        assert_eq!(s.source, scene_copy, "不换源文件");
        assert!(s.error.is_none(), "{:?}", s.error);
        assert_eq!(s.entity_count(), before + 1 + kids, "整棵子树都进来了");
        assert_eq!(
            s.doc.undo_depth(),
            undo1 + 1,
            "InstantiatePrefab + 改名 = 1 个事务 = 1 步撤销"
        );
        let new_root = s.selected().expect("实例化后选中新根");
        assert!(!existing.contains(&new_root), "根是新 id");
        assert_eq!(s.multi_len(), 1);
        assert_eq!(s.doc.scene().name(new_root), Some("crystal-cluster 副本"));
        let nt = s.doc.scene().transform(new_root).unwrap();
        assert_eq!(
            nt.translation_mm,
            [1200, 0, -800],
            "根局部 Transform 覆盖成落点"
        );
        assert_eq!(s.doc.scene().parent(new_root), None, "放到场景根");
        assert_eq!(
            s.doc.scene().children(new_root).len(),
            kids,
            "子孙都挂在新根下"
        );
        // 子孙组件原样保留（拿一个水晶对比：都有 render.asset）
        let child_has_asset = s.doc.scene().children(new_root).iter().any(|c| {
            s.doc
                .scene()
                .entity(*c)
                .and_then(|e| e.component("render.asset"))
                .is_some()
        });
        assert!(child_has_asset, "子孙的 render.asset 保留");
        assert!(s.dirty);
        assert!(
            s.status.contains("已实例化预制体") && s.status.contains("放到场景根"),
            "{}",
            s.status
        );
        // 实例链接：根上有 prefab.source 组件（随 .scene 存盘），从子件往上能找回实例根
        assert_eq!(
            s.prefab_source_of(new_root).as_deref(),
            Some("水晶簇.prefab")
        );
        let first_child = s.doc.scene().children(new_root)[0];
        assert_eq!(s.instance_root_of(first_child), Some(new_root));
        assert_eq!(s.prefab_source_of(first_child), None);
        // 撤销一步全撤掉
        s.undo();
        assert_eq!(s.entity_count(), before);
        assert!(s.doc.scene().entity(new_root).is_none());
        s.redo();
        assert_eq!(s.entity_count(), before + 1 + kids);
        // 重做后实体 id 可能变了（旧选中被清掉）：按「新出现且带 prefab.source 的根」找回实例根，
        // 并验证按名字能重建 local 映射
        let new_root = s
            .doc
            .scene()
            .entities()
            .into_iter()
            .find(|id| !existing.contains(id) && s.prefab_source_of(*id).is_some())
            .expect("重做后应有一个带 prefab.source 的新实例根");
        assert_eq!(
            s.prefab_source_of(new_root).as_deref(),
            Some("水晶簇.prefab"),
            "重做后链接组件仍在"
        );
        let map =
            rebuild_prefab_map(s.doc.scene(), new_root, &pf).expect("按模板名重建 local 映射");
        assert_eq!(map.len(), 1 + kids);
        assert_eq!(map[0], Some(new_root));
        let child_a = map[1].expect("local 1 映射到同名子件");
        assert_eq!(
            s.doc.scene().name(child_a),
            Some("crystal-1"),
            "local 1 = 同名子件 crystal-1"
        );
        assert!(map.iter().skip(1).all(|x| x.is_some()), "整棵模板都对上了");
        s.select(new_root);
        // ── 覆写回放 + 改模板回灌 ──
        // 1) 在实例的子件（local 1）上改 render.asset → 这是覆写
        let ov = ComponentValue::Int(777);
        assert!(s.apply(SceneEditCommand::SetComponent {
            entity: child_a,
            name: "render.asset".into(),
            value: ov.clone(),
        }));
        // 2) 改磁盘上的模板：entity 2（crystal-2，local 2）的 render.asset int:11 → int:99
        let mut changed_text = text.clone();
        assert!(
            changed_text.contains("component render.asset int:11"),
            "模板里应有 crystal-2 的 render.asset"
        );
        changed_text = changed_text.replacen(
            "component render.asset int:11",
            "component render.asset int:99",
            1,
        );
        std::fs::write(&saved, changed_text.as_bytes()).unwrap();
        // 3) 刷新实例：Despawn 旧根 + InstantiatePrefab 新模板 + 回放覆写 = 1 个事务
        let undo2 = s.doc.undo_depth();
        let n_before_refresh = s.entity_count();
        assert!(s.refresh_prefab_instance(child_a), "{:?}", s.error);
        assert!(s.error.is_none(), "{:?}", s.error);
        assert_eq!(s.doc.undo_depth(), undo2 + 1, "刷新实例 = 1 步撤销");
        assert_eq!(
            s.entity_count(),
            n_before_refresh,
            "实体数不变（同样 1+kids）"
        );
        let new_root2 = s.selected().expect("刷新后选中新根");
        assert_ne!(new_root2, new_root, "新根是新 id");
        assert_eq!(
            s.doc.scene().name(new_root2),
            Some("crystal-cluster 副本"),
            "根名字保留"
        );
        assert_eq!(
            s.doc.scene().transform(new_root2).unwrap().translation_mm,
            [1200, 0, -800],
            "根位置保留"
        );
        assert_eq!(s.doc.scene().parent(new_root2), None, "父实体保留");
        assert_eq!(
            s.prefab_source_of(new_root2).as_deref(),
            Some("水晶簇.prefab"),
            "链接组件重挂"
        );
        assert_eq!(s.instance_root_of(new_root2), Some(new_root2));
        let m2 = s.prefab_maps.get(&new_root2).expect("刷新后记录新映射");
        assert_eq!(m2.len(), 1 + kids);
        assert_eq!(m2[0], Some(new_root2));
        // local 1：保留了覆写 777（模板里仍是 11）
        assert_eq!(
            s.doc
                .scene()
                .entity(m2[1].unwrap())
                .and_then(|e| e.component("render.asset")),
            Some(&ComponentValue::Int(777))
        );
        // local 2：吃到新模板的 99（crystal-2）
        assert_eq!(
            s.doc
                .scene()
                .entity(m2[2].unwrap())
                .and_then(|e| e.component("render.asset")),
            Some(&ComponentValue::Int(99))
        );
        assert!(
            s.status.contains("已从预制体 水晶簇.prefab 刷新实例")
                && s.status.contains("保留 1 个覆写"),
            "{}",
            s.status
        );
        // 撤销 → 旧实例（含覆写 777 的旧 root）回来，链接组件也还在
        s.undo();
        assert!(s.doc.scene().entity(new_root2).is_none());
        assert!(
            s.doc.scene().entity(new_root).is_some(),
            "撤销刷新 → 旧实例回来"
        );
        assert_eq!(
            s.prefab_source_of(new_root).as_deref(),
            Some("水晶簇.prefab")
        );
        assert_eq!(
            s.doc
                .scene()
                .entity(child_a)
                .and_then(|e| e.component("render.asset")),
            Some(&ov)
        );
        s.redo();
        assert!(
            s.doc.scene().entity(new_root).is_none(),
            "重做刷新 → 新实例"
        );
        let new_root2 = s
            .doc
            .scene()
            .entities()
            .into_iter()
            .find(|id| s.prefab_source_of(*id).as_deref() == Some("水晶簇.prefab"))
            .expect("重做刷新后应有新实例根");
        s.select(new_root2);
        // 断开预制体链接：去掉 prefab.source（1 步撤销可还原），之后不能再「刷新实例」
        let undo3 = s.doc.undo_depth();
        assert!(s.unlink_prefab(new_root2), "{:?}", s.error);
        assert!(s.error.is_none(), "{:?}", s.error);
        assert_eq!(s.prefab_source_of(new_root2), None);
        assert_eq!(s.instance_root_of(new_root2), None);
        assert_eq!(s.doc.undo_depth(), undo3 + 1);
        assert!(s.status.contains("已断开预制体链接"), "{}", s.status);
        assert!(!s.refresh_prefab_instance(new_root2), "断开后刷新应被拒");
        assert!(
            s.error.as_deref().unwrap_or("").contains("不是预制体实例"),
            "{:?}",
            s.error
        );
        s.undo();
        assert_eq!(
            s.prefab_source_of(new_root2).as_deref(),
            Some("水晶簇.prefab"),
            "撤销断开 → 链接回来"
        );
        // 不传落点、不传父：自动错开（spawn_seq * 400）；挂到父下面：局部位置 0
        assert!(s.instantiate_prefab(&pf, None, None, None));
        let r2 = s.selected().unwrap();
        let t2 = s.doc.scene().transform(r2).unwrap().translation_mm;
        assert_ne!(t2, [0, 0, 0], "不传落点要自动错开，避免叠在原点上");
        let parent = find_named(&s, "sentinel-a");
        let kids_before = s.doc.scene().children(parent).len();
        assert!(s.instantiate_prefab(&pf, None, Some(parent), Some("水晶簇.prefab")));
        let r3 = s.selected().unwrap();
        assert_eq!(s.doc.scene().parent(r3), Some(parent));
        assert_eq!(s.doc.scene().children(parent).len(), kids_before + 1);
        assert_eq!(
            s.doc.scene().transform(r3).unwrap().translation_mm,
            [0, 0, 0]
        );
        assert_eq!(s.instance_root_of(r3), Some(r3));
        // 复制出来的根不叫原名（不与模板根撞名）：三个实例名互不相同
        let names: BTreeSet<String> = [new_root2, r2, r3]
            .iter()
            .map(|id| s.doc.scene().name(*id).unwrap_or("").to_owned())
            .collect();
        assert_eq!(names.len(), 3, "实例名互不相同：{names:?}");
        // 坏预制体文件：reload 只记错，不影响其它预制体
        std::fs::write(s.prefabs_dir().join("坏文件.prefab"), "not a prefab").unwrap();
        s.reload_prefabs();
        assert_eq!(s.prefabs.len(), 1, "好文件照样加载");
        assert!(
            s.prefab_error
                .as_deref()
                .unwrap_or("")
                .contains("坏文件.prefab"),
            "{:?}",
            s.prefab_error
        );
        let _ = std::fs::remove_dir_all(&root);
    }
    /// 在临时目录搭一份 assets 树（scenes/crystal_slice.scene 的拷贝 + 空 prefabs/），不写脏工程真实 assets/prefabs。
    fn tmp_assets(tag: &str) -> (PathBuf, PathBuf, KernelScene) {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "trit-editor-k5-{tag}-{}-{nanos}",
            std::process::id()
        ));
        let assets = root.join("assets");
        let scenes = assets.join("scenes");
        std::fs::create_dir_all(&scenes).unwrap();
        let scene_copy = scenes.join("crystal_slice.scene");
        std::fs::copy(src_scene(), &scene_copy).unwrap();
        let work = root.join("work");
        let s = KernelScene::open_work(&scene_copy, &work).unwrap();
        (root, scene_copy, s)
    }
    #[test]
    fn prefab_overrides_list_revert_and_apply_to_template() {
        let (root, _scene_copy, mut s) = tmp_assets("ov");
        let cc = find_named(&s, "crystal-cluster");
        s.commit_save_prefab(cc, "水晶簇".to_owned(), false);
        let pf = s.prefabs[0].prefab.clone();
        assert!(s.instantiate_prefab(&pf, Some([1200.0, 0.0, 0.0]), None, Some("水晶簇.prefab")));
        let r = s.selected().unwrap();
        // 刚实例化：和模板一致 → 无覆写
        assert!(
            s.prefab_overrides_of(r).is_empty(),
            "刚实例化和模板一致 → 无覆写"
        );
        // 根位置 / 名字是摆放，不算覆写
        let mut tr = s.doc.scene().transform(r).unwrap();
        tr.translation_mm = [1500, 0, 100];
        assert!(s.apply(SceneEditCommand::SetTransform {
            entity: r,
            transform: tr
        }));
        assert!(s.prefab_overrides_of(r).is_empty(), "根 transform 不算覆写");
        // 子件改 render.asset + 加新组件 → 2 条覆写
        let c1 = s.hook_subtree_named(r, "crystal-1").unwrap();
        let c2 = s.hook_subtree_named(r, "crystal-2").unwrap();
        assert!(s.apply(SceneEditCommand::SetComponent {
            entity: c1,
            name: "render.asset".into(),
            value: ComponentValue::Int(777),
        }));
        assert!(s.apply(SceneEditCommand::SetComponent {
            entity: c2,
            name: "loot_tier".into(),
            value: ComponentValue::Int(3),
        }));
        let ovs = s.prefab_overrides_of(r);
        assert_eq!(ovs.len(), 2, "{ovs:?}");
        let o1 = ovs
            .iter()
            .find(|o| o.component == "render.asset")
            .expect("render.asset 覆写");
        assert_eq!(o1.entity, c1);
        assert_eq!(o1.entity_name, "crystal-1");
        assert_eq!(o1.local, 1, "crystal-1 是模板 local 1");
        assert_eq!(o1.instance, Some(ComponentValue::Int(777)));
        let tpl_val = o1.template.clone().expect("模板里有原值");
        assert!(
            matches!(tpl_val, ComponentValue::Int(v) if v != 777),
            "{tpl_val:?}"
        );
        assert!(!o1.conservative, "有基线快照 → 非保守比对");
        let o2 = ovs
            .iter()
            .find(|o| o.component == "loot_tier")
            .expect("新增组件算覆写");
        assert_eq!(o2.template, None, "模板里没有 loot_tier");
        assert_eq!(o2.instance, Some(ComponentValue::Int(3)));
        // 选子件也能查到同一个实例根的覆写清单
        assert_eq!(s.prefab_overrides_of(c1).len(), 2, "从子件也能查覆写");
        // 单项还原：只改回 render.asset（1 步撤销）
        let undo0 = s.doc.undo_depth();
        assert!(
            s.revert_prefab_override(r, c1, "render.asset"),
            "{:?}",
            s.error
        );
        assert_eq!(s.doc.undo_depth(), undo0 + 1, "单项还原 = 1 步撤销");
        assert!(s.status.contains("已还原覆写"), "{}", s.status);
        assert_eq!(
            s.doc
                .scene()
                .entity(c1)
                .and_then(|e| e.component("render.asset")),
            Some(&tpl_val),
            "还原成模板值"
        );
        let left = s.prefab_overrides_of(r);
        assert_eq!(left.len(), 1, "只剩 loot_tier：{left:?}");
        assert_eq!(left[0].component, "loot_tier");
        s.undo();
        assert_eq!(
            s.doc
                .scene()
                .entity(c1)
                .and_then(|e| e.component("render.asset")),
            Some(&ComponentValue::Int(777))
        );
        s.redo();
        assert_eq!(
            s.doc
                .scene()
                .entity(c1)
                .and_then(|e| e.component("render.asset")),
            Some(&tpl_val)
        );
        // 删除型覆写：删掉 c2 的 render.asset（模板里有）→ 覆写清单多一条 instance=None / template=Some
        let c2_asset = s
            .doc
            .scene()
            .entity(c2)
            .and_then(|e| e.component("render.asset"))
            .cloned()
            .expect("crystal-2 有 render.asset");
        assert!(s.apply(SceneEditCommand::RemoveComponent {
            entity: c2,
            name: "render.asset".into(),
        }));
        let ovs = s.prefab_overrides_of(r);
        assert_eq!(ovs.len(), 2, "{ovs:?}");
        let del = ovs
            .iter()
            .find(|o| o.component == "render.asset" && o.entity == c2)
            .expect("crystal-2 render.asset 删除型覆写");
        assert_eq!(del.instance, None);
        assert_eq!(del.template, Some(c2_asset.clone()));
        // 单独还原删除型 → 值回来
        assert!(
            s.revert_prefab_override(r, c2, "render.asset"),
            "{:?}",
            s.error
        );
        assert_eq!(
            s.doc
                .scene()
                .entity(c2)
                .and_then(|e| e.component("render.asset")),
            Some(&c2_asset),
            "删除型覆写还原 → 组件回来"
        );
        // 再删一次，留给「全部还原」处理
        assert!(s.apply(SceneEditCommand::RemoveComponent {
            entity: c2,
            name: "render.asset".into(),
        }));
        // 全部还原 → 0 覆写（1 步撤销）
        let undo_all = s.doc.undo_depth();
        assert!(s.revert_all_prefab_overrides(r), "{:?}", s.error);
        assert_eq!(s.doc.undo_depth(), undo_all + 1, "全部还原 = 1 步撤销");
        assert!(s.prefab_overrides_of(r).is_empty(), "全部还原后无覆写");
        assert!(
            s.status.contains("已还原")
                && s.status.contains("的全部 2 个覆写")
                && s.status.contains("1 步撤销"),
            "{}",
            s.status
        );
        assert_eq!(
            s.doc
                .scene()
                .entity(c2)
                .and_then(|e| e.component("render.asset")),
            Some(&c2_asset)
        );
        assert_eq!(
            s.doc
                .scene()
                .entity(c1)
                .and_then(|e| e.component("render.asset")),
            Some(&tpl_val)
        );
        // 无覆写时「应用回模板」：拒绝 + 说清楚
        assert!(!s.apply_overrides_to_template(r));
        assert!(s.status.contains("没有覆写可应用回模板"), "{}", s.status);
        // 再制造 1 个覆写（crystal-1.render.asset=777）→「应用覆写回模板」
        assert!(s.apply(SceneEditCommand::SetComponent {
            entity: c1,
            name: "render.asset".into(),
            value: ComponentValue::Int(777),
        }));
        let undo_ap = s.doc.undo_depth();
        let tpl_path = s.prefabs_dir().join("水晶簇.prefab");
        let before_text = std::fs::read_to_string(&tpl_path).unwrap();
        assert!(s.apply_overrides_to_template(r), "{:?}", s.error);
        assert!(s.error.is_none(), "{:?}", s.error);
        assert_eq!(s.doc.undo_depth(), undo_ap, "写回模板不占撤销");
        assert!(
            s.status.contains("已把 1 个覆写应用回模板") && s.status.contains("水晶簇.prefab"),
            "{}",
            s.status
        );
        assert!(s.status.contains("不占撤销"), "{}", s.status);
        let after_text = std::fs::read_to_string(&tpl_path).unwrap();
        assert_ne!(after_text, before_text, "磁盘模板被改写");
        assert!(
            after_text.contains("component render.asset int:777"),
            "模板写入了 777：\n{after_text}"
        );
        assert_eq!(
            s.prefab_overrides_of(r).len(),
            0,
            "应用后实例基线同步 → 无覆写"
        );
        assert_eq!(
            s.doc
                .scene()
                .entity(c1)
                .and_then(|e| e.component("render.asset")),
            Some(&ComponentValue::Int(777))
        );
        // 磁盘重新载入后模板里也是 777
        s.reload_prefabs();
        let pf_new = s
            .prefabs
            .iter()
            .find(|p| p.file == "水晶簇.prefab")
            .map(|p| p.prefab.clone())
            .unwrap();
        assert_eq!(
            pf_new.entities[1].component("render.asset"),
            Some(&ComponentValue::Int(777)),
            "模板 local 1 = crystal-1 已是 777"
        );
        // 拿旧模板快照 (pf) 实例化的另一个实例：值是旧的，但它和「自己的基线」一致 → 不算覆写（覆写 = 实例 vs 基线）；
        // 模板更新靠「刷新实例」吃进 → 刷新后 crystal-1 变 777
        let old_val = pf.entities[1]
            .component("render.asset")
            .cloned()
            .expect("旧模板 local 1 有 render.asset");
        assert_ne!(old_val, ComponentValue::Int(777));
        assert!(s.instantiate_prefab(&pf, None, None, Some("水晶簇.prefab")));
        let r_other = s.selected().unwrap();
        let oc1 = s.hook_subtree_named(r_other, "crystal-1").unwrap();
        assert_eq!(
            s.doc
                .scene()
                .entity(oc1)
                .and_then(|e| e.component("render.asset")),
            Some(&old_val)
        );
        let ovs_other = s.prefab_overrides_of(r_other);
        assert!(
            ovs_other.is_empty(),
            "旧模板快照实例没被用户改过 → 无覆写：{ovs_other:?}"
        );
        assert!(s.refresh_prefab_instance(r_other), "{:?}", s.error);
        let r_other2 = s.selected().unwrap();
        let oc1b = s.hook_subtree_named(r_other2, "crystal-1").unwrap();
        assert_eq!(
            s.doc
                .scene()
                .entity(oc1b)
                .and_then(|e| e.component("render.asset")),
            Some(&ComponentValue::Int(777)),
            "刷新后吃到模板新值 777"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
    #[test]
    fn prefab_template_add_remove_entity_maps_by_name() {
        let (root, _scene_copy, mut s) = tmp_assets("map");
        let cc = find_named(&s, "crystal-cluster");
        s.commit_save_prefab(cc, "水晶簇".to_owned(), false);
        let pf = s.prefabs[0].prefab.clone();
        let tmpl_n = pf.len();
        assert!(s.instantiate_prefab(&pf, Some([1200.0, 0.0, 0.0]), None, Some("水晶簇.prefab")));
        let inst = s.selected().unwrap();
        // 在实例里给 crystal-3 改一个覆写（模板大改后要按名字保留）
        let c3 = s.hook_subtree_named(inst, "crystal-3").expect("crystal-3");
        assert!(s.apply(SceneEditCommand::SetComponent {
            entity: c3,
            name: "render.asset".into(),
            value: ComponentValue::Int(555),
        }));
        // 改原模板来源实体：删一个叶子子件 + 复制一个子件（多出一个副本）
        let kids: Vec<EntityId> = s.doc.scene().children(cc).to_vec();
        assert!(kids.len() >= 8, "crystal-cluster 应带着水晶子孙");
        let leaf = *kids.last().unwrap();
        let leaf_name = s.doc.scene().name(leaf).unwrap().to_owned();
        let n_before_edit = s.entity_count();
        s.select(leaf);
        s.despawn_selected();
        assert_eq!(s.entity_count(), n_before_edit - 1, "删掉模板里的一个叶子");
        s.select(kids[0]);
        assert!(s.duplicate_selected(), "复制一个子件");
        let dup = s.selected().unwrap();
        assert_ne!(dup, kids[0]);
        let added_name = s.doc.scene().name(dup).unwrap().to_owned();
        // 覆盖已有模板
        s.commit_save_prefab(cc, "水晶簇".to_owned(), true);
        assert!(s.dlg.is_none(), "覆盖成功弹窗关闭");
        let new_tpl = s
            .prefabs
            .iter()
            .find(|p| p.file == "水晶簇.prefab")
            .unwrap()
            .prefab
            .clone();
        assert_eq!(new_tpl.len(), tmpl_n, "模板删 1 加 1 → 实体数不变");
        assert!(
            new_tpl
                .entities
                .iter()
                .skip(1)
                .any(|e| e.component("name") == Some(&ComponentValue::Text(added_name.clone()))),
            "模板里有新副本 {added_name}"
        );
        assert!(
            !new_tpl
                .entities
                .iter()
                .skip(1)
                .any(|e| e.component("name") == Some(&ComponentValue::Text(leaf_name.clone()))),
            "模板里删掉了 {leaf_name}"
        );
        // 刷新旧实例：按名字映射 → 新增 1 / 移除 1 / crystal-3 覆写按名字回放
        let undo = s.doc.undo_depth();
        let n_before = s.entity_count();
        assert!(s.refresh_prefab_instance(inst), "{:?}", s.error);
        assert!(s.error.is_none(), "{:?}", s.error);
        assert_eq!(s.doc.undo_depth(), undo + 1, "刷新 = 1 步撤销");
        assert_eq!(s.entity_count(), n_before, "删 1 加 1 → 场景实体数不变");
        assert!(s.status.contains("保留 1 个覆写"), "{}", s.status);
        assert!(
            s.status.contains("模板新增 1") && s.status.contains("移除 1"),
            "{}",
            s.status
        );
        let inst2 = s.selected().unwrap();
        assert_ne!(inst2, inst);
        assert_eq!(
            s.doc.scene().name(inst2),
            Some("crystal-cluster 副本"),
            "根名字保留"
        );
        assert_eq!(
            s.doc.scene().transform(inst2).unwrap().translation_mm,
            [1200, 0, 0],
            "根位置保留"
        );
        let c3b = s
            .hook_subtree_named(inst2, "crystal-3")
            .expect("crystal-3 按名字还在");
        assert_eq!(
            s.doc
                .scene()
                .entity(c3b)
                .and_then(|e| e.component("render.asset")),
            Some(&ComponentValue::Int(555)),
            "按名字回放 crystal-3 的覆写 555"
        );
        assert!(
            s.hook_subtree_named(inst2, &leaf_name).is_none(),
            "模板删掉的 {leaf_name} 不再出现"
        );
        assert!(
            s.hook_subtree_named(inst2, &added_name).is_some(),
            "模板新增的 {added_name} 进来了"
        );
        let ovs = s.prefab_overrides_of(inst2);
        assert_eq!(ovs.len(), 1, "刷新后仍只有 crystal-3 一项覆写：{ovs:?}");
        assert_eq!(ovs[0].entity_name, "crystal-3");
        assert_eq!(ovs[0].instance, Some(ComponentValue::Int(555)));
        let _ = std::fs::remove_dir_all(&root);
    }
    #[test]
    fn prefab_base_snapshot_survives_reopen() {
        let (root, scene_copy, mut s) = tmp_assets("base");
        let cc = find_named(&s, "crystal-cluster");
        s.commit_save_prefab(cc, "水晶簇".to_owned(), false);
        let pf = s.prefabs[0].prefab.clone();
        assert!(s.instantiate_prefab(&pf, Some([1200.0, 0.0, 0.0]), None, Some("水晶簇.prefab")));
        let r = s.selected().unwrap();
        let c1 = s.hook_subtree_named(r, "crystal-1").unwrap();
        assert!(s.apply(SceneEditCommand::SetComponent {
            entity: c1,
            name: "render.asset".into(),
            value: ComponentValue::Int(777),
        }));
        // 根上带 prefab.base = 快照 hash，.bases/ 里真有这个文件（内容 = 实例化时的模板文本）
        let base_hash = s
            .prefab_base_of(r)
            .expect("实例根带 prefab.base 基线快照 hash");
        assert_eq!(base_hash.len(), 16, "{base_hash}");
        assert!(
            fnv1a64_hex(pf.to_text().as_bytes()) == base_hash,
            "hash = fnv1a64(模板文本)"
        );
        let base_file = s
            .prefabs_dir()
            .join(".bases")
            .join(format!("水晶簇@{base_hash}.base"));
        assert!(base_file.is_file(), "基线快照落盘：{}", base_file.display());
        assert_eq!(
            std::fs::read_to_string(&base_file).unwrap(),
            pf.to_text(),
            "快照内容 = 实例化时的模板文本"
        );
        // 保存场景到磁盘（模拟关掉编辑器）
        let saved_scene = scene_copy.clone();
        s.doc.save(&saved_scene).unwrap();
        drop(s);
        // 改磁盘模板：crystal-2.render.asset → 99
        let tpl = root.join("assets/prefabs/水晶簇.prefab");
        let t = std::fs::read_to_string(&tpl).unwrap();
        let t2 = t.replacen(
            "component render.asset int:11",
            "component render.asset int:99",
            1,
        );
        assert_ne!(t, t2, "模板里应有 crystal-2 的 render.asset int:11");
        std::fs::write(&tpl, t2).unwrap();
        // 新会话重开同一场景：会话内快照表是空的，靠 prefab.base → .bases 找回旧基线 → 仍三方比对
        let work2 = root.join("work2");
        let mut s2 = KernelScene::open_work(&saved_scene, &work2).unwrap();
        assert!(s2.prefab_bases.is_empty(), "新会话没有内存基线");
        let r2 = s2
            .hook_find_named("crystal-cluster 副本")
            .expect("重开后实例根在");
        assert_eq!(
            s2.prefab_base_of(r2).as_deref(),
            Some(base_hash.as_str()),
            "重开后 prefab.base 还在"
        );
        assert_eq!(s2.prefab_source_of(r2).as_deref(), Some("水晶簇.prefab"));
        let base = s2.prefab_baseline_of(r2).expect("从 .bases 读回旧模板快照");
        assert_eq!(base.to_text(), pf.to_text());
        // 快照文件临时挪走 → 没有基线 → 保守比对（实例 ≠ 当前模板即列为覆写，标 conservative）
        let bak = base_file.with_extension("bak");
        std::fs::rename(&base_file, &bak).unwrap();
        let ovs_c = s2.prefab_overrides_of(r2);
        assert_eq!(
            ovs_c.len(),
            2,
            "保守比对：777 和还没刷新的 11 都算覆写：{ovs_c:?}"
        );
        assert!(
            ovs_c.iter().all(|o| o.conservative),
            "无基线 → conservative = true"
        );
        std::fs::rename(&bak, &base_file).unwrap();
        // 挪回来 → 按 .bases 旧基线三方比对：只有 crystal-1 是覆写
        let ovs = s2.prefab_overrides_of(r2);
        assert_eq!(ovs.len(), 1, "{ovs:?}");
        assert_eq!(ovs[0].entity_name, "crystal-1");
        assert_eq!(ovs[0].instance, Some(ComponentValue::Int(777)));
        assert_eq!(
            ovs[0].template,
            pf.entities[1].component("render.asset").cloned()
        );
        assert!(!ovs[0].conservative, "有 .bases 基线 → 非保守");
        // 刷新：吃模板新值 99 + 保留 777
        assert!(s2.refresh_prefab_instance(r2), "{:?}", s2.error);
        assert!(s2.error.is_none(), "{:?}", s2.error);
        assert!(s2.status.contains("保留 1 个覆写"), "{}", s2.status);
        let r3 = s2.selected().unwrap();
        let c1b = s2.hook_subtree_named(r3, "crystal-1").unwrap();
        let c2b = s2.hook_subtree_named(r3, "crystal-2").unwrap();
        assert_eq!(
            s2.doc
                .scene()
                .entity(c1b)
                .and_then(|e| e.component("render.asset")),
            Some(&ComponentValue::Int(777)),
            "覆写保留"
        );
        assert_eq!(
            s2.doc
                .scene()
                .entity(c2b)
                .and_then(|e| e.component("render.asset")),
            Some(&ComponentValue::Int(99)),
            "吃到模板新值 99"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
    #[test]
    fn nested_prefab_capture_refresh_and_override() {
        let (root, _scene_copy, mut s) = tmp_assets("nest");
        let cc = find_named(&s, "crystal-cluster");
        s.commit_save_prefab(cc, "水晶簇".to_owned(), false);
        let pf = s.prefabs[0].prefab.clone();
        let sentinel = find_named(&s, "sentinel-a");
        // 内层实例挂到 sentinel-a 下
        assert!(s.instantiate_prefab(&pf, None, Some(sentinel), Some("水晶簇.prefab")));
        let inner_in_tpl = s.selected().unwrap();
        assert_eq!(s.instance_root_of(inner_in_tpl), Some(inner_in_tpl));
        // 把 sentinel-a 存成外层模板「外层」：根不带链接，子孙里的内层实例根保留 prefab.source / prefab.base
        s.select(sentinel);
        s.commit_save_prefab(sentinel, "外层".to_owned(), false);
        assert!(s.error.is_none(), "{:?}", s.error);
        assert!(s.status.contains("含 1 个嵌套预制体实例"), "{}", s.status);
        let outer_file = s.prefabs_dir().join("外层.prefab");
        let outer_text = std::fs::read_to_string(&outer_file).unwrap();
        let outer_pf = Prefab::from_text(&outer_text).unwrap();
        assert!(
            outer_pf.root().component(PREFAB_SOURCE_COMP).is_none(),
            "外层模板根不带 prefab.source"
        );
        assert!(
            outer_pf.root().component(PREFAB_BASE_COMP).is_none(),
            "外层模板根不带 prefab.base"
        );
        let has_inner = outer_pf.entities.iter().skip(1).any(|e| {
            e.component(PREFAB_SOURCE_COMP)
                == Some(&ComponentValue::Text("水晶簇.prefab".to_owned()))
        });
        assert!(
            has_inner,
            "外层模板子孙保留了内层实例根的 prefab.source：\n{outer_text}"
        );
        let outer_entry = s.prefabs.iter().find(|p| p.file == "外层.prefab").unwrap();
        assert_eq!(
            outer_entry.nested, 1,
            "PrefabEntry.nested 统计模板里的嵌套实例数"
        );
        // 实例化外层：外层实例根 outer 下面的嵌套根 nr 仍带 prefab.source，归属 = 它自己（不是 outer）
        let opf = outer_entry.prefab.clone();
        assert!(s.instantiate_prefab(&opf, Some([-1400.0, 0.0, 0.0]), None, Some("外层.prefab")));
        let outer = s.selected().unwrap();
        assert!(s.status.contains("含 1 个嵌套实例"), "{}", s.status);
        let nr = s.hook_nested_root(outer).expect("外层实例里有嵌套实例根");
        assert_eq!(s.prefab_source_of(nr).as_deref(), Some("水晶簇.prefab"));
        assert_eq!(
            s.instance_root_of(nr),
            Some(nr),
            "嵌套根的实例归属 = 它自己"
        );
        assert_ne!(s.instance_root_of(nr), Some(outer));
        let nc1 = s.hook_subtree_named(nr, "crystal-1").unwrap();
        assert_eq!(s.instance_root_of(nc1), Some(nr), "内层子件归内层根");
        assert!(
            s.prefab_maps.contains_key(&nr),
            "嵌套实例也登记了 local 映射"
        );
        assert_eq!(s.prefab_maps[&nr].len(), pf.len());
        // 外层自己的一处覆写（根上加组件）+ 内层实例里 crystal-1.render.asset = 555
        assert!(s.apply(SceneEditCommand::SetComponent {
            entity: outer,
            name: "marker".into(),
            value: ComponentValue::Int(1),
        }));
        assert!(s.apply(SceneEditCommand::SetComponent {
            entity: nc1,
            name: "render.asset".into(),
            value: ComponentValue::Int(555),
        }));
        // 外层的覆写清单不把嵌套子树的差异算进来；内层自己的清单有 1 项
        let ov_outer = s.prefab_overrides_of(outer);
        assert_eq!(
            ov_outer.len(),
            1,
            "外层只有 marker（嵌套内部的改动不算外层覆写）：{ov_outer:?}"
        );
        assert_eq!(ov_outer[0].component, "marker");
        let ov_inner = s.prefab_overrides_of(nr);
        assert_eq!(ov_inner.len(), 1, "{ov_inner:?}");
        assert!(
            ov_inner
                .iter()
                .any(|o| o.component == "render.asset"
                    && o.instance == Some(ComponentValue::Int(555))),
            "{ov_inner:?}"
        );
        // 改内层磁盘模板：crystal-2.render.asset → 99；刷新外层 → 嵌套实例一并刷新 + 两层覆写都保留
        let inner_tpl = s.prefabs_dir().join("水晶簇.prefab");
        let it = std::fs::read_to_string(&inner_tpl).unwrap();
        let it2 = it.replacen(
            "component render.asset int:11",
            "component render.asset int:99",
            1,
        );
        assert_ne!(it, it2);
        std::fs::write(&inner_tpl, it2).unwrap();
        let undo = s.doc.undo_depth();
        let n_before = s.entity_count();
        assert!(s.refresh_prefab_instance(outer), "{:?}", s.error);
        assert!(s.error.is_none(), "{:?}", s.error);
        assert_eq!(
            s.doc.undo_depth(),
            undo + 1,
            "外层 + 嵌套一并刷新 = 1 步撤销"
        );
        assert_eq!(s.entity_count(), n_before, "实体数不变");
        assert!(
            s.status.contains("含嵌套 1 个") && s.status.contains("已一并刷新"),
            "{}",
            s.status
        );
        assert!(
            s.status.contains("保留 1 个覆写"),
            "外层自己的覆写保留：{}",
            s.status
        );
        let outer2 = s.selected().unwrap();
        assert_ne!(outer2, outer);
        assert_eq!(
            s.doc.scene().transform(outer2).unwrap().translation_mm,
            [-1400, 0, 0],
            "外层根位置保留"
        );
        assert_eq!(
            s.doc
                .scene()
                .entity(outer2)
                .and_then(|e| e.component("marker")),
            Some(&ComponentValue::Int(1)),
            "外层覆写 marker 保留"
        );
        let nr2 = s.hook_nested_root(outer2).expect("刷新后仍有嵌套实例根");
        assert_ne!(nr2, nr, "嵌套根也换了新 id（递归刷新）");
        assert_eq!(s.prefab_source_of(nr2).as_deref(), Some("水晶簇.prefab"));
        assert_eq!(s.instance_root_of(nr2), Some(nr2));
        let nc1b = s.hook_subtree_named(nr2, "crystal-1").unwrap();
        let nc2b = s.hook_subtree_named(nr2, "crystal-2").unwrap();
        assert_eq!(
            s.doc
                .scene()
                .entity(nc1b)
                .and_then(|e| e.component("render.asset")),
            Some(&ComponentValue::Int(555)),
            "内层覆写 555 保留"
        );
        assert_eq!(
            s.doc
                .scene()
                .entity(nc2b)
                .and_then(|e| e.component("render.asset")),
            Some(&ComponentValue::Int(99)),
            "内层模板新值 99 生效"
        );
        assert!(!s.prefab_maps.contains_key(&nr), "旧嵌套根映射清掉");
        assert!(s.prefab_maps.contains_key(&nr2), "新嵌套根映射登记");
        let ov_outer2 = s.prefab_overrides_of(outer2);
        assert!(
            ov_outer2.iter().any(|o| o.component == "marker"),
            "{ov_outer2:?}"
        );
        assert_eq!(ov_outer2.len(), 1, "{ov_outer2:?}");
        let ov_inner2 = s.prefab_overrides_of(nr2);
        assert_eq!(ov_inner2.len(), 1, "{ov_inner2:?}");
        assert_eq!(ov_inner2[0].instance, Some(ComponentValue::Int(555)));
        // 撤销一步全回来
        s.undo();
        assert!(s.doc.scene().entity(outer2).is_none());
        assert!(
            s.doc.scene().entity(outer).is_some(),
            "撤销后旧外层实例回来"
        );
        assert_eq!(s.prefab_source_of(outer).as_deref(), Some("外层.prefab"));
        assert!(s.doc.scene().entity(nc1).is_some(), "旧内层子树回来");
        let _ = std::fs::remove_dir_all(&root);
    }
    #[test]
    fn write_pie_scene_and_scene_events_stream() {
        let (root, _scene_copy, mut s) = tmp_assets("pie");
        let cc = find_named(&s, "crystal-cluster");
        s.commit_save_prefab(cc, "水晶簇".to_owned(), false);
        let pf = s.prefabs[0].prefab.clone();
        let ev0 = s.doc.scene().events().len();
        assert!(s.instantiate_prefab(&pf, Some([1200.0, 0.0, 0.0]), None, Some("水晶簇.prefab")));
        let r = s.selected().unwrap();
        let c1 = s.hook_subtree_named(r, "crystal-1").unwrap();
        assert!(s.apply(SceneEditCommand::SetComponent {
            entity: c1,
            name: "render.asset".into(),
            value: ComponentValue::Int(777),
        }));
        // 内核 SceneEvent 队列：每次 apply 成功都会发（InstantiatePrefab 发 Spawned；SetComponent 发 ComponentSet）
        let evs = s.doc.scene().events();
        assert!(evs.len() > ev0, "事件队列增长");
        let spawned = evs
            .iter()
            .filter(|e| matches!(e, trit_scene::SceneEvent::Spawned { .. }))
            .count();
        assert!(
            spawned >= pf.len(),
            "实例化发了至少 {} 个 Spawned（实际 {spawned}）",
            pf.len()
        );
        assert!(
            evs.iter()
                .any(|e| matches!(e, trit_scene::SceneEvent::ComponentSet {
 entity, component }
 if *entity == c1 && component == "render.asset")),
            "SetComponent 发 ComponentSet"
        );
        let last = evs.last().unwrap();
        assert_eq!(last.kind().name(), "component_set");
        assert_eq!(last.entity(), c1);
        assert_eq!(last.component(), Some("render.asset"));
        // ↻ 重载的后端：write_pie_scene 把当前工作副本（含未保存编辑）doc.save 成临时 .scene
        assert!(s.dirty);
        let out = s.write_pie_scene().expect("写 PIE 临时场景");
        assert!(out.is_file(), "临时场景存在：{}", out.display());
        assert!(
            out.to_string_lossy().contains("trit-editor-pie"),
            "{}",
            out.display()
        );
        assert_eq!(
            s.pie.temp_scene.as_deref(),
            Some(out.as_path()),
            "记下临时场景路径"
        );
        let pie_text = std::fs::read_to_string(&out).unwrap();
        assert!(pie_text.starts_with("trit-scene 1"));
        assert!(
            pie_text.contains("render.asset int:777"),
            "未保存编辑进了临时场景"
        );
        let reparsed = Scene::from_text(&pie_text).expect("临时场景是合法 trit-scene 1");
        assert_eq!(reparsed.len(), s.entity_count());
        // fnv1a64 已知向量
        assert_eq!(fnv1a64_hex(b""), "cbf29ce484222325");
        assert_eq!(fnv1a64_hex(b"a"), "af63dc4c8601ec8c");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn appearance_swatch_colors_are_distinct_per_material() {
        let none = asset_swatch(None);
        assert_ne!(none, asset_swatch(Some(1)));
        assert_ne!(none, asset_swatch(Some(2)));
        let mut palette: Vec<(i64, Color32)> = ASSET_CHOICES
            .iter()
            .map(|&(id, _)| (id, asset_swatch(Some(id))))
            .collect();
        palette.sort_by_key(|(id, _)| *id);
        let n = palette.len();
        palette.dedup_by_key(|(_, c)| *c);
        assert_eq!(palette.len(), n, "每个材质编号应有一一对应的色块颜色");
    }

    #[test]
    fn quat_helpers_rotate_roundtrip_and_orthonormalize() {
        let q = quat_from_axis_angle([0.0, 1.0, 0.0], std::f32::consts::FRAC_PI_2);
        let v = quat_rot_vec(q, [1.0, 0.0, 0.0]);
        assert!((v[0]).abs() < 1e-4 && (v[1]).abs() < 1e-4 && (v[2] + 1.0).abs() < 1e-4, "绕 Y 转 90°：{v:?}");
        // 共轭是逆：q * conj(q) ≈ 单位四元数
        let id = quat_mul(q, quat_conj(q));
        assert!(id[0].abs() < 1e-4 && id[1].abs() < 1e-4 && id[2].abs() < 1e-4 && (id[3] - 1.0).abs() < 1e-4);
        // Q30 往返
        let q30 = quat_to_q30(q);
        let back = quat_from_q30(q30);
        let v2 = quat_rot_vec(back, [1.0, 0.0, 0.0]);
        assert!((v2[2] + 1.0).abs() < 1e-3, "Q30 往返：{v2:?}");
        // 旋转矩阵列还原四元数：单位阵 → 单位四元数
        let cols = orthonorm_cols([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
        let qi = quat_from_rot_mat(cols);
        assert!(qi[0].abs() < 1e-4 && qi[1].abs() < 1e-4 && qi[2].abs() < 1e-4 && (qi[3].abs() - 1.0).abs() < 1e-4);
        // 带缩放的列：正交归一后仍能还原同样的旋转
        let s = 2.5f32;
        let rot = quat_to_q30(q);
        let x = quat_rot_vec(quat_from_q30(rot), [s, 0.0, 0.0]);
        let y = quat_rot_vec(quat_from_q30(rot), [0.0, s, 0.0]);
        let z = quat_rot_vec(quat_from_q30(rot), [0.0, 0.0, s]);
        let cols2 = orthonorm_cols([
            [x[0], y[0], z[0]],
            [x[1], y[1], z[1]],
            [x[2], y[2], z[2]],
        ]);
        let q2 = quat_from_rot_mat(cols2);
        let v3 = quat_rot_vec(q2, [1.0, 0.0, 0.0]);
        assert!((v3[2] + 1.0).abs() < 1e-3, "旋转矩阵还原：{v3:?}");
    }
}
