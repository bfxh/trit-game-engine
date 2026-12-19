//! TRIT engine editor — a single 3D-first workspace with a Liquid Glass UI.
//!
//! The whole window is the 3D game view. Liquid Glass is the visual language
//! of the editor chrome (top search bar, left asset sidebar, contextual actor
//! card and bottom status bar are all real `lssmj-glass` panels drawn over the
//! live 3D scene). There are no separate "glass", "2D" or "exhibit" apps:
//!
//! * left sidebar = all supplies/items (characters, looks, actions, textures,
//!   3D showcase stages) with one-click apply/spawn;
//! * top bar = global search (keyboard input) + `编辑 / 展台` mode switch;
//! * center = live 3D scene; click a character to select it, drag to move,
//!   wheel to scale, `Q/E` to rotate, `Del` to delete;
//! * right card = contextual controls for the selected actor, or the motion
//!   showcase (timeline scrub, curve graph, spring tuning) in showcase mode.

use std::path::{Path, PathBuf};

use lssmj_assets::{AssetLibrary, MaterialSpec, ModelAsset, ModelId};
use lssmj_glass::{
    GlassAccessibility, GlassCanvas, GlassPresetId, GlassQuality, GlassStyle, GlassSurface,
    MotionPresetId, sample_motion,
};
use lssmj_scene_wgpu::UiImage;
use lssmj_ui::{FontFace, UiCanvas};
use trit_kernel::prelude::{FrameId, Vec3Mm, WorldPos};
use trit_media::{LibraryEntry, MediaError};
use trit_view_adapter::{InstanceSpec, ShapeSpec, shape_hint};

use crate::asset_editor::AssetEditorState;
use crate::editor_protocol::{ViewportActor, ViewportCamera};
use crate::exhibit::{
    ComponentId, ComponentState, ExhibitCategory, ExhibitKind, ExhibitState, IconShape, MotionDemo,
    VideoExhibitInfo, icon_shapes,
};
use crate::studio_ui::{
    ACCENT, EDITOR_ACCENT, EDITOR_DIM, EDITOR_TEXT, PaintCtx, TEXT, TEXT_DIM, ValueFormat,
    motion_label, rect_contains, wrap_text,
};
use crate::video_lib::{VIDEO_DIR, VideoLibrary, VideoSummary};

const TAN_HALF_FOV: f32 = 0.577_350_3;
const Q30_ONE: f64 = 1_073_741_824.0;
const APPEARANCE_ASSETS: [u64; 8] = [10, 11, 12, 13, 14, 15, 16, 17];
/// Degrees of camera rotation per mouse pixel (matches `build_runtime`).
pub const CAMERA_SENSITIVITY_DEG_PER_PX: f32 = 0.12;
const MODEL_FILE_LIMIT_BYTES: u64 = 64 * 1024 * 1024;

/// Editor interaction mode shown in the top bar. There is one workspace; the
/// mode only switches what the right card edits and whether actors can be
/// dragged (`Edit`) or the 3D stage showcases motion (`Showcase`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditorMode {
    /// 3D character/prop editing.
    Edit,
    /// Hall of exhibits (icons, components, materials, motion, audio, images).
    Exhibit,
    /// 3D showcase / motion exhibit.
    Showcase,
}

impl EditorMode {
    fn label(self, has_font: bool) -> &'static str {
        match (self, has_font) {
            (Self::Edit, true) => "编辑",
            (Self::Edit, false) => "EDIT",
            (Self::Exhibit, true) => "展馆",
            (Self::Exhibit, false) => "HALL",
            (Self::Showcase, true) => "展台",
            (Self::Showcase, false) => "STAGE",
        }
    }
}

/// Output of one editor frame: Liquid Glass panels plus RGBA8 overlay images
/// (texture thumbnails in the asset sidebar).
#[derive(Clone, Debug)]
pub struct StudioFrame {
    /// Glass panels for `SceneWgpuBackend::set_glass_ui`.
    pub glass: GlassCanvas,
    /// Foreground images for `SceneWgpuBackend::set_ui_foreground_images`.
    pub images: Vec<UiImage>,
}

/// Pointer state handed to [`StudioState::paint`] for one frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StudioInput {
    /// Pointer position in physical pixels (top-left origin).
    pub pointer: [f32; 2],
    /// Fresh press edge this frame.
    pub pressed: bool,
    /// Button currently held.
    pub down: bool,
    /// Release edge this frame.
    pub released: bool,
    /// Wheel delta this frame.
    pub wheel: f32,
    /// Focus was lost this frame; cancels drags.
    pub focus_lost: bool,
    /// Right mouse button press edge this frame.
    pub right_pressed: bool,
    /// Right mouse button currently held (camera orbit drag).
    pub right_down: bool,
    /// Right mouse button release edge this frame.
    pub right_released: bool,
    /// Middle mouse button press edge this frame.
    pub middle_pressed: bool,
    /// Middle mouse button currently held (camera pan drag).
    pub middle_down: bool,
    /// Middle mouse button release edge this frame.
    pub middle_released: bool,
    /// Control key held this frame (Ctrl+wheel zooms the camera).
    pub ctrl_down: bool,
    /// Shift key held this frame (additive keyframe selection / marquee).
    pub shift_down: bool,
}

/// Floating Liquid Glass layout: top bar, left asset sidebar, right actor card
/// and bottom status strip all hover over the full-window 3D scene.
#[derive(Clone, Copy, Debug)]
pub(crate) struct StageLayout {
    pub width: f32,
    pub height: f32,
    pub scale: f32,
    pub top_bar: [f32; 4],
    pub left: [f32; 4],
    pub right: [f32; 4],
    pub bottom: [f32; 4],
}

pub(crate) fn stage_layout(width: f32, height: f32) -> StageLayout {
    let s = (height / 600.0).min(width / 800.0).clamp(0.72, 2.0);
    let gap = 8.0 * s;
    let top_h = 40.0 * s;
    let bottom_h = 24.0 * s;
    let left_w = (216.0 * s).min((width * 0.34).max(150.0 * s));
    let right_w = (248.0 * s).min((width * 0.38).max(170.0 * s));
    let top_bar = [gap, gap, (width - 2.0 * gap).max(1.0), top_h];
    let bottom = [
        gap,
        height - gap - bottom_h,
        (width - 2.0 * gap).max(1.0),
        bottom_h,
    ];
    let mid_y = gap + top_h + gap;
    let mid_h = (height - gap - bottom_h - gap - mid_y).max(80.0);
    let left = [gap, mid_y, left_w, mid_h];
    let right = [width - gap - right_w, mid_y, right_w, mid_h];
    StageLayout {
        width,
        height,
        scale: s,
        top_bar,
        left,
        right,
        bottom,
    }
}

pub(crate) fn search_box_rect(layout: &StageLayout) -> [f32; 4] {
    let s = layout.scale;
    let [x, y, w, h] = layout.top_bar;
    let modes_x = x + if layout.width < 1000.0 { 98.0 } else { 132.0 } * s;
    let mode_w = 46.0 * s;
    let sx = modes_x + 3.0 * mode_w + 2.0 * 3.0 * s + 10.0 * s;
    let low_w = 58.0 * s;
    let sw = (x + w - 8.0 * s - low_w - 10.0 * s - sx).max(80.0 * s);
    let box_h = (26.0 * s).max(22.0);
    [sx, y + (h - box_h) * 0.5, sw, box_h]
}

pub(crate) fn sidebar_list_rect(layout: &StageLayout) -> [f32; 4] {
    let s = layout.scale;
    let [px, py, pw, ph] = layout.left;
    let pad = 12.0 * s;
    let ix = px + pad;
    let iw = pw - 2.0 * pad;
    let ly = py + pad + 22.0 * s + 1.0 * s + 7.0 * s;
    [ix, ly, iw, (py + ph - pad - ly).max(10.0 * s)]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AssetCategory {
    Actor,
    Model,
    Appearance,
    Action,
    Texture,
    Stage,
}

impl AssetCategory {
    const ALL: [AssetCategory; 6] = [
        Self::Actor,
        Self::Model,
        Self::Appearance,
        Self::Action,
        Self::Texture,
        Self::Stage,
    ];

    fn label_cn(self) -> &'static str {
        match self {
            Self::Actor => "角色 Character",
            Self::Model => "模型 Models",
            Self::Appearance => "外观 Appearance",
            Self::Action => "动作 Action",
            Self::Texture => "贴图 Texture",
            Self::Stage => "展台 3D Stage",
        }
    }

    fn label_en(self) -> &'static str {
        match self {
            Self::Actor => "CHARACTERS",
            Self::Model => "MODELS",
            Self::Appearance => "APPEARANCE",
            Self::Action => "ACTIONS",
            Self::Texture => "TEXTURES",
            Self::Stage => "3D STAGES",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StageKind {
    Sentinels,
    Orbit,
    Duo,
}

impl StageKind {
    const ALL: [StageKind; 3] = [Self::Sentinels, Self::Orbit, Self::Duo];

    fn id(self) -> &'static str {
        match self {
            Self::Sentinels => "stage.sentinels",
            Self::Orbit => "stage.orbit",
            Self::Duo => "stage.duo",
        }
    }

    fn label_cn(self) -> &'static str {
        match self {
            Self::Sentinels => "经典展台",
            Self::Orbit => "环形轨道",
            Self::Duo => "双星聚焦",
        }
    }

    fn label_en(self) -> &'static str {
        match self {
            Self::Sentinels => "Sentinels",
            Self::Orbit => "Orbit",
            Self::Duo => "Duo",
        }
    }
}

/// Reference to a model used by an `AssetKind::Model` catalog entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ModelRef {
    /// Built-in cooked model id 1 (`crystal_sentinel.glb`), already bound to
    /// the cooked appearance materials 10..=17.
    Builtin,
    /// Runtime-imported GLB, indexed into `StudioState::imported_models`.
    Imported(usize),
}

/// Parsed metadata of a GLB model (shown in the sidebar and actor card).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModelStats {
    pub vertices: usize,
    pub triangles: usize,
    pub skinned: bool,
    pub joints: usize,
    pub clips: Vec<(String, f32)>,
    pub duration_s: f32,
    pub bounds_size_m: [f32; 3],
    pub file: String,
}

/// A runtime-imported GLB model plus the 8 appearance material assets created
/// for it (one per `APPEARANCE_ASSETS` color, all bound to `model_id`).
#[derive(Clone, Debug)]
pub(crate) struct ImportedModel {
    pub catalog_id: String,
    pub name: String,
    pub file_name: String,
    pub source_path: Option<PathBuf>,
    pub model_id: u64,
    pub material_ids: [u64; 8],
    pub asset: ModelAsset,
    pub stats: ModelStats,
}

/// Orbit camera around a pivot: right-drag orbits, middle-drag pans and
/// Ctrl+wheel (or plain wheel in showcase) zooms the distance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct OrbitCamera {
    pub target_mm: [f32; 3],
    pub yaw_deg: f32,
    pub pitch_deg: f32,
    pub distance_mm: f32,
}

impl Default for OrbitCamera {
    fn default() -> Self {
        Self {
            target_mm: [0.0, 1600.0, -6800.0],
            yaw_deg: 0.0,
            pitch_deg: 0.0,
            distance_mm: 5200.0,
        }
    }
}

impl OrbitCamera {
    fn basis(&self) -> ([f32; 3], [f32; 3], [f32; 3]) {
        camera_basis(self.yaw_deg, self.pitch_deg)
    }

    fn eye_mm(&self) -> [f32; 3] {
        let (_, _, forward) = self.basis();
        [
            self.target_mm[0] - forward[0] * self.distance_mm,
            self.target_mm[1] - forward[1] * self.distance_mm,
            self.target_mm[2] - forward[2] * self.distance_mm,
        ]
    }
}

fn camera_basis(yaw_deg: f32, pitch_deg: f32) -> ([f32; 3], [f32; 3], [f32; 3]) {
    let yaw = if yaw_deg.is_finite() {
        yaw_deg.to_radians()
    } else {
        0.0
    };
    let pitch = if pitch_deg.is_finite() {
        pitch_deg.to_radians()
    } else {
        0.0
    };
    let (sin_yaw, cos_yaw) = yaw.sin_cos();
    let (sin_pitch, cos_pitch) = pitch.sin_cos();
    (
        [cos_yaw, 0.0, -sin_yaw],
        [-sin_pitch * sin_yaw, cos_pitch, -sin_pitch * cos_yaw],
        [cos_pitch * sin_yaw, sin_pitch, cos_pitch * cos_yaw],
    )
}

fn wrap_deg(deg: f32) -> f32 {
    let wrapped = (deg + 180.0).rem_euclid(360.0) - 180.0;
    if wrapped == 180.0 { -180.0 } else { wrapped }
}

fn model_stats_from_asset(asset: &ModelAsset, file: &str) -> ModelStats {
    ModelStats {
        vertices: asset.vertices().len(),
        triangles: asset.indices().len() / 3,
        skinned: asset.is_skinned(),
        joints: asset.skin_joint_count(),
        clips: asset
            .clips()
            .iter()
            .map(|clip| (clip.name.clone(), clip.duration))
            .collect(),
        duration_s: asset.animation_seconds(),
        bounds_size_m: asset.bounds().size(),
        file: file.to_owned(),
    }
}

fn model_subtitle(stats: &ModelStats) -> String {
    if stats.skinned && stats.duration_s > 0.0 {
        format!("骨骼{}关节 · 动画 {:.1}s", stats.joints, stats.duration_s)
    } else if stats.skinned {
        format!("骨骼{}关节 · 静态姿势", stats.joints)
    } else {
        format!("静态模型 · {} 顶点", stats.vertices)
    }
}

fn look_index(asset: u64) -> usize {
    APPEARANCE_ASSETS
        .iter()
        .position(|candidate| *candidate == asset)
        .unwrap_or(6)
}

fn imported_material_ids(model_id: u64) -> [u64; 8] {
    let base = 1000 + (model_id.saturating_sub(2)) * 16 + 1;
    std::array::from_fn(|index| base + index as u64)
}

fn resolve_actor_asset(look: u64, imported_model: Option<usize>, models: &[ImportedModel]) -> u64 {
    match imported_model {
        Some(index) if index < models.len() => models[index].material_ids[look_index(look)],
        _ => look,
    }
}

#[derive(Clone, Debug, PartialEq)]
enum AssetKind {
    ActorTemplate {
        asset: u64,
        half_mm: [i32; 3],
        scale: f32,
    },
    Model {
        model_ref: ModelRef,
        stats: Box<ModelStats>,
    },
    Appearance {
        asset: u64,
    },
    Action(MotionPresetId),
    Texture {
        asset_id: String,
        material_asset: u64,
        half_mm: [i32; 3],
    },
    Stage(StageKind),
}

#[derive(Clone, Debug)]
pub(crate) struct AssetItem {
    id: String,
    name_cn: String,
    name_en: String,
    category: AssetCategory,
    tags: Vec<String>,
    subtitle_cn: String,
    desc_cn: String,
    kind: AssetKind,
}

fn material_color(asset: u64) -> [f32; 4] {
    match asset {
        10 => [0.15, 0.90, 1.0, 1.0],
        11 => [0.95, 0.25, 0.75, 1.0],
        12 => [1.0, 0.75, 0.20, 1.0],
        13 => [0.35, 1.0, 0.50, 1.0],
        14 => [1.0, 0.42, 0.18, 1.0],
        15 => [0.62, 0.35, 1.0, 1.0],
        16 => [0.20, 0.48, 1.0, 1.0],
        17 => [1.0, 0.35, 0.55, 1.0],
        _ => [0.70, 0.76, 0.86, 1.0],
    }
}

fn material_name(asset: u64) -> &'static str {
    match asset {
        10 => "冰蓝",
        11 => "玫红",
        12 => "琥珀",
        13 => "翠绿",
        14 => "橙红",
        15 => "紫罗兰",
        16 => "宝石蓝",
        17 => "珊瑚",
        _ => "默认",
    }
}

fn texture_material(stem: &str) -> (u64, [i32; 3]) {
    let lower = stem.to_ascii_lowercase();
    if lower.contains("crystal") {
        (10, [520, 520, 520])
    } else if lower.contains("floor") {
        (1, [760, 140, 760])
    } else if lower.contains("stone") {
        (2, [420, 900, 420])
    } else if lower.contains("white") {
        (2, [420, 420, 420])
    } else {
        (11, [480, 480, 480])
    }
}

type ActorTemplateSpec = (u64, [i32; 3], f32, &'static str, &'static str, &'static str);

fn build_catalog(
    entries: &[LibraryEntry],
    builtin_model: Option<&ModelStats>,
    imported_models: &[ImportedModel],
) -> Vec<AssetItem> {
    let mut items = Vec::new();
    let actors: [ActorTemplateSpec; 4] = [
        (
            16,
            [620, 620, 620],
            1.35,
            "主角 · 宝石蓝晶体哨兵",
            "主角",
            "hero",
        ),
        (
            12,
            [500, 500, 500],
            1.0,
            "伙伴 · 琥珀晶体哨兵",
            "伙伴",
            "amber",
        ),
        (
            13,
            [500, 500, 500],
            1.0,
            "伙伴 · 翠绿晶体哨兵",
            "伙伴",
            "emerald",
        ),
        (
            15,
            [420, 420, 420],
            1.0,
            "道具 · 紫晶魔方",
            "道具",
            "violet",
        ),
    ];
    for (asset, half_mm, scale, name, role, slug) in actors {
        items.push(AssetItem {
            id: format!("actor.{slug}"),
            name_cn: name.to_owned(),
            name_en: format!("Actor · {slug}"),
            category: AssetCategory::Actor,
            tags: vec![
                "角色".to_owned(),
                "物资".to_owned(),
                role.to_owned(),
                "actor".to_owned(),
                "character".to_owned(),
                slug.to_owned(),
            ],
            subtitle_cn: format!("3D {role} · 点击一步放入并选中"),
            desc_cn: "点击即在 3D 场景放置并选中该角色；可直接拖动、滚轮缩放、Q/E 旋转。"
                .to_owned(),
            kind: AssetKind::ActorTemplate {
                asset,
                half_mm,
                scale,
            },
        });
    }
    if let Some(stats) = builtin_model {
        items.push(AssetItem {
            id: "model.crystal_sentinel".to_owned(),
            name_cn: "模型 · 晶体哨兵".to_owned(),
            name_en: "Model · crystal_sentinel.glb".to_owned(),
            category: AssetCategory::Model,
            tags: vec![
                "模型".to_owned(),
                "model".to_owned(),
                "骨骼".to_owned(),
                "skinned".to_owned(),
                "crystal_sentinel".to_owned(),
            ],
            subtitle_cn: model_subtitle(stats),
            desc_cn: "内置骨骼蒙皮模型（model id 1）。点击一步放入 3D 场景并选中；右侧角色卡可播放/暂停/拖动骨骼动画时间轴。".to_owned(),
            kind: AssetKind::Model {
                model_ref: ModelRef::Builtin,
                stats: Box::new(stats.clone()),
            },
        });
    }
    for (index, model) in imported_models.iter().enumerate() {
        items.push(AssetItem {
            id: model.catalog_id.clone(),
            name_cn: format!("模型 · {}", model.name),
            name_en: format!("Model · {}", model.file_name),
            category: AssetCategory::Model,
            tags: vec![
                "模型".to_owned(),
                "model".to_owned(),
                "导入".to_owned(),
                "imported".to_owned(),
                model.name.to_lowercase(),
            ],
            subtitle_cn: model_subtitle(&model.stats),
            desc_cn: format!(
                "运行时导入的 GLB 模型（{}）。自动生成 8 套外观材质并绑定骨骼动画；点击一步放入场景，右侧可换色、缩放、旋转并控制动画时间轴。",
                model.file_name
            ),
            kind: AssetKind::Model {
                model_ref: ModelRef::Imported(index),
                stats: Box::new(model.stats.clone()),
            },
        });
    }
    for asset in APPEARANCE_ASSETS {
        let name = material_name(asset);
        items.push(AssetItem {
            id: format!("look.{asset}"),
            name_cn: format!("外观 · {name}"),
            name_en: format!("Look · {name}"),
            category: AssetCategory::Appearance,
            tags: vec![
                "外观".to_owned(),
                "材质".to_owned(),
                "颜色".to_owned(),
                "appearance".to_owned(),
                "material".to_owned(),
                name.to_owned(),
            ],
            subtitle_cn: format!("3D 外观 #{asset} · 点击一步应用"),
            desc_cn: "一键替换当前选中角色的发光外观；也可在右侧角色卡片里快速切换。".to_owned(),
            kind: AssetKind::Appearance { asset },
        });
    }
    for preset in MotionPresetId::ALL {
        let spec = preset.spec();
        let cn = match preset {
            MotionPresetId::Quick => "快速响应 Quick",
            MotionPresetId::Standard => "标准过渡 Standard",
            MotionPresetId::Emphasized => "强调进场 Emphasized",
            MotionPresetId::Snappy => "弹性利落 Snappy",
            MotionPresetId::Gentle => "柔和弹簧 Gentle",
            MotionPresetId::Bouncy => "弹跳弹簧 Bouncy",
        };
        let is_spring = preset.is_spring();
        items.push(AssetItem {
            id: format!("motion.{}", preset.label().to_ascii_lowercase()),
            name_cn: cn.to_owned(),
            name_en: format!("Action · {}", preset.label()),
            category: AssetCategory::Action,
            tags: vec![
                "动作".to_owned(),
                "动效".to_owned(),
                "motion".to_owned(),
                "action".to_owned(),
                preset.label().to_ascii_lowercase(),
            ],
            subtitle_cn: if is_spring {
                format!(
                    "弹簧 {:.2}s · 阻尼 {:.2} · 点击绑定",
                    spec.response_s, spec.damping_fraction
                )
            } else {
                format!("曲线 {:.0}ms · 点击绑定", spec.duration_ms)
            },
            desc_cn: "编辑模式下点击会立即绑定并播放到当前 3D 角色；展台模式下可在右侧拖动时间轴并调弹簧参数。"
                .to_owned(),
            kind: AssetKind::Action(preset),
        });
    }
    for entry in entries {
        let (material_asset, half_mm) = texture_material(&entry.name);
        items.push(AssetItem {
            id: format!("texture:{}", entry.id),
            name_cn: format!("贴图 · {}", entry.name),
            name_en: format!("Texture · {}", entry.id),
            category: AssetCategory::Texture,
            tags: std::iter::once("贴图".to_owned())
                .chain(std::iter::once("texture".to_owned()))
                .chain(entry.tags.iter().cloned())
                .collect(),
            subtitle_cn: format!("{}×{} · 点击生成 3D 道具", entry.width, entry.height),
            desc_cn: "把素材库贴图映射为 3D 物体并放入场景，选中后可移动到任意位置或替换外观。"
                .to_owned(),
            kind: AssetKind::Texture {
                asset_id: entry.id.clone(),
                material_asset,
                half_mm,
            },
        });
    }
    for stage in StageKind::ALL {
        items.push(AssetItem {
            id: stage.id().to_owned(),
            name_cn: format!("展台 · {}", stage.label_cn()),
            name_en: format!("3D Stage · {}", stage.label_en()),
            category: AssetCategory::Stage,
            tags: vec![
                "展台".to_owned(),
                "陈列".to_owned(),
                "stage".to_owned(),
                "showcase".to_owned(),
            ],
            subtitle_cn: format!("展陈构图 · 点击进入展台（{}）", stage.label_cn()),
            desc_cn: "一键把 3D 场景布置成展台构图并进入展台模式；再点左侧动作即可播放 3D 动效。"
                .to_owned(),
            kind: AssetKind::Stage(stage),
        });
    }
    items
}

#[derive(Clone, Debug)]
pub(crate) struct StageActor {
    id: u64,
    name: String,
    asset: u64,
    look: Option<u64>,
    imported_model: Option<usize>,
    uses_model: bool,
    half_mm: [i32; 3],
    position_mm: [f32; 3],
    yaw_deg: f32,
    scale: f32,
    action: Option<MotionDemo>,
    ambient: bool,
}

impl StageActor {
    #[allow(clippy::too_many_arguments)]
    fn new(
        id: u64,
        name: &str,
        asset: u64,
        half_mm: [i32; 3],
        position_mm: [f32; 3],
        yaw_deg: f32,
        scale: f32,
        ambient: bool,
    ) -> Self {
        let look = if APPEARANCE_ASSETS.contains(&asset) {
            Some(asset)
        } else {
            None
        };
        Self {
            id,
            name: name.to_owned(),
            asset,
            look,
            imported_model: None,
            uses_model: look.is_some(),
            half_mm,
            position_mm,
            yaw_deg,
            scale,
            action: None,
            ambient,
        }
    }

    fn apply_action(&mut self, preset: MotionPresetId) {
        let mut demo = MotionDemo::with_preset(preset);
        demo.set_loop(true);
        demo.set_speed(1.0);
        demo.trigger();
        self.action = Some(demo);
    }
}

#[derive(Clone, Copy, Debug)]
struct DragState {
    actor_id: u64,
    last_pointer: [f32; 2],
}

enum SidebarRow {
    Header(AssetCategory),
    Item(AssetItem),
}

fn stage_placements(kind: StageKind) -> Vec<(u64, f32, f32, f32, f32)> {
    // (asset, x_mm, y_mm, z_mm, scale) — arranged inside the open centre strip
    // between the Liquid Glass side panels.
    match kind {
        StageKind::Sentinels => vec![
            (10, -1150.0, 2307.0, -5200.0, 0.92),
            (11, 788.0, 2413.0, -5600.0, 0.92),
            (14, 954.0, 1242.0, -5800.0, 0.90),
            (12, -812.0, 838.0, -5400.0, 0.90),
            (13, 0.0, 1600.0, -4400.0, 1.00),
        ],
        StageKind::Orbit => vec![
            (10, -1400.0, 1802.0, -5000.0, 0.90),
            (14, -507.0, 2590.0, -5400.0, 0.90),
            (11, 941.0, 2307.0, -5200.0, 0.90),
            (12, 1219.0, 1143.0, -5400.0, 0.90),
            (13, -195.0, 640.0, -5600.0, 0.90),
            (15, -1553.0, 935.0, -4800.0, 0.95),
        ],
        StageKind::Duo => vec![
            (16, -763.0, 2029.0, -5800.0, 1.15),
            (12, 739.0, 1392.0, -6000.0, 1.05),
            (11, 388.0, 2763.0, -4800.0, 0.80),
            (14, 1479.0, 2369.0, -4600.0, 0.80),
            (13, -1570.0, 852.0, -4800.0, 0.85),
        ],
    }
}

fn build_scene(kind: StageKind, next_id: &mut u64) -> Vec<StageActor> {
    let mut actors = Vec::new();
    for (index, (asset, x, y, z, scale)) in stage_placements(kind).into_iter().enumerate() {
        let id = *next_id;
        *next_id += 1;
        actors.push(StageActor::new(
            id,
            &format!("展台展品 {} · {}", index + 1, material_name(asset)),
            asset,
            [500, 500, 500],
            [x, y, z],
            (index as f32) * 31.0 - 45.0,
            scale,
            false,
        ));
    }
    // Soft color fields behind the Liquid Glass side panels.
    let ambient = [
        ("背景氛围 · 玫红", 11, [-4700.0, 2500.0, -4200.0], 0.80),
        ("背景氛围 · 橙红", 14, [4900.0, 950.0, -3800.0], 0.80),
        ("背景氛围 · 琥珀", 12, [0.0, 5600.0, -4200.0], 0.70),
    ];
    for (name, asset, pos, scale) in ambient {
        let id = *next_id;
        *next_id += 1;
        actors.push(StageActor::new(
            id,
            name,
            asset,
            [450, 450, 450],
            pos,
            0.0,
            scale,
            true,
        ));
    }
    actors
}

fn default_scene(next_id: &mut u64) -> Vec<StageActor> {
    let hero_id = *next_id;
    *next_id += 1;
    let mut actors = vec![StageActor::new(
        hero_id,
        "主角 · 宝石蓝晶体哨兵",
        16,
        [620, 620, 620],
        [0.0, 1600.0, -6800.0],
        -18.0,
        1.5,
        false,
    )];
    let ambient = [
        ("背景氛围 · 玫红", 11, [-4700.0, 2500.0, -4200.0], 0.80),
        ("背景氛围 · 橙红", 14, [4900.0, 950.0, -3800.0], 0.80),
        ("背景氛围 · 琥珀", 12, [0.0, 5600.0, -4200.0], 0.70),
    ];
    for (name, asset, pos, scale) in ambient {
        let id = *next_id;
        *next_id += 1;
        actors.push(StageActor::new(
            id,
            name,
            asset,
            [450, 450, 450],
            pos,
            0.0,
            scale,
            true,
        ));
    }
    actors
}

const SPAWN_SLOTS: [[f32; 3]; 6] = [
    [-950.0, 1600.0, -6900.0],
    [950.0, 1600.0, -6900.0],
    [-1150.0, 1950.0, -7700.0],
    [1150.0, 1950.0, -7700.0],
    [0.0, 2150.0, -8200.0],
    [-1650.0, 1500.0, -7500.0],
];

fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn project_point(
    camera: &OrbitCamera,
    pos: [f32; 3],
    width: f32,
    height: f32,
) -> Option<([f32; 2], f32)> {
    let basis = camera.basis();
    let eye = camera.eye_mm();
    let rel = [pos[0] - eye[0], pos[1] - eye[1], pos[2] - eye[2]];
    let depth = dot3(rel, basis.2);
    if !depth.is_finite() || depth <= 50.0 {
        return None;
    }
    let aspect = (width / height.max(1.0)).max(0.1);
    let half_h = depth * TAN_HALF_FOV;
    let ndc_x = dot3(rel, basis.0) / (half_h * aspect);
    let ndc_y = dot3(rel, basis.1) / half_h;
    let x = (ndc_x + 1.0) * 0.5 * width;
    let y = (1.0 - ndc_y) * 0.5 * height;
    Some(([x, y], depth))
}

fn actor_screen_geometry(
    actor: &StageActor,
    camera: &OrbitCamera,
    layout: &StageLayout,
) -> Option<([f32; 2], f32, f32)> {
    let (center, depth) = project_point(camera, actor.position_mm, layout.width, layout.height)?;
    let px_per_mm = layout.height / (2.0 * depth * TAN_HALF_FOV);
    let extent = actor.half_mm[0].max(actor.half_mm[1]).max(1) as f32 * actor.scale;
    let radius = (extent * px_per_mm).max(16.0 * layout.scale);
    Some((center, radius, depth))
}

/// Dual-clip skeletal clock blend currently driven by the sequencer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnimClockBlend {
    /// Actor whose skinned model receives the blended pose.
    pub actor_id: u64,
    /// Clip A clock in seconds (dominant pose summary).
    pub time_a_s: f32,
    /// Clip B clock in seconds (second pose summary).
    pub time_b_s: f32,
    /// Blend weight of clip B (`0..=1`, normalized across the active poses).
    pub weight_b: f32,
    /// Per-pose clocks for up to four overlapping skeleton clips.
    pub times_s: [f32; 4],
    /// Per-pose normalized weights matching `times_s`.
    pub weights: [f32; 4],
    /// Number of blended poses (`0` = inactive slots).
    pub pose_count: u8,
}

/// Live editor state: 3D actors, unified asset catalog, global search, mode,
/// Liquid Glass style/accessibility and input capture.
#[derive(Clone, Debug)]
pub struct StudioState {
    mode: EditorMode,
    hall: ExhibitState,
    video_library: VideoLibrary,
    video_add_request: Option<String>,
    assets: AssetEditorState,
    catalog: Vec<AssetItem>,
    search_query: String,
    search_focused: bool,
    sidebar_scroll: f32,
    selected_asset: Option<String>,
    actors: Vec<StageActor>,
    selected_actor: Option<u64>,
    next_actor_id: u64,
    spawn_serial: u32,
    drag: Option<DragState>,
    showcase_motion: MotionDemo,
    showcase_action: Option<MotionPresetId>,
    style: GlassStyle,
    preset: GlassPresetId,
    quality: GlassQuality,
    accessibility: GlassAccessibility,
    active: Option<u32>,
    changed_events: u64,
    time_s: f32,
    status: String,
    viewport: [f32; 2],
    asset_root: Option<PathBuf>,
    imported_models: Vec<ImportedModel>,
    builtin_model: Option<ModelStats>,
    import_revision: u64,
    next_import_model_id: u64,
    anim_time_s: f32,
    anim_blend: Option<AnimClockBlend>,
    anim_playing: bool,
    anim_speed: f32,
    anim_scrub: Option<f32>,
    camera: OrbitCamera,
    orbit_anchor: Option<[f32; 2]>,
    pan_anchor: Option<[f32; 2]>,
    /// Whether the actor card paints inline skeletal playback controls
    /// (`true` for the standalone editor tests; the host process turns this
    /// off because its animation sequencer owns playback).
    pub(crate) inline_animation_controls: bool,
}

impl Default for StudioState {
    fn default() -> Self {
        Self::new()
    }
}

impl StudioState {
    /// Creates an editor with the default 3D scene (hero character + ambient
    /// color fields) and a catalog without scanned textures.
    pub fn new() -> Self {
        let assets = AssetEditorState::empty();
        let catalog = build_catalog(assets.entries(), None, &[]);
        let hall = ExhibitState::new(assets.entries());
        let mut next_actor_id = 1;
        let actors = default_scene(&mut next_actor_id);
        let selected_actor = actors.first().map(|actor| actor.id);
        Self {
            mode: EditorMode::Edit,
            hall,
            video_library: VideoLibrary::new(),
            video_add_request: None,
            assets,
            catalog,
            search_query: String::new(),
            search_focused: false,
            sidebar_scroll: 0.0,
            selected_asset: None,
            actors,
            selected_actor,
            next_actor_id,
            spawn_serial: 0,
            drag: None,
            showcase_motion: MotionDemo::with_preset(MotionPresetId::Snappy),
            showcase_action: None,
            style: GlassPresetId::Regular.style(),
            preset: GlassPresetId::Regular,
            quality: GlassQuality::High,
            accessibility: GlassAccessibility::default(),
            active: None,
            changed_events: 0,
            time_s: 0.0,
            status: "已选中主角 · 拖动移动 / 滚轮缩放 / Q E 旋转 · 右键环绕镜头".to_owned(),
            viewport: [800.0, 600.0],
            asset_root: None,
            imported_models: Vec::new(),
            builtin_model: None,
            import_revision: 0,
            next_import_model_id: 2,
            anim_time_s: 0.0,
            anim_blend: None,
            anim_playing: true,
            anim_speed: 1.0,
            anim_scrub: None,
            camera: OrbitCamera::default(),
            orbit_anchor: None,
            pan_anchor: None,
            inline_animation_controls: true,
        }
    }

    /// Creates an editor bound to the PNG + GLB library under `root`; scanned
    /// images become one-click 3D texture supplies and `models/*.glb` +
    /// `imported_models/*.glb` become model supplies (the built-in
    /// `crystal_sentinel.glb` maps to cooked model id 1; every other GLB is
    /// imported with 8 generated appearance materials).
    pub fn with_asset_root(root: std::path::PathBuf) -> Result<Self, MediaError> {
        let root_copy = root.clone();
        let assets = AssetEditorState::with_root(root)?;
        let mut state = Self {
            assets,
            asset_root: Some(root_copy),
            ..Self::new()
        };
        state.rebuild_catalog();
        let videos = state.scan_videos();
        if videos > 0 {
            state.status = format!("已扫描 {} 个视频素材", videos);
        }
        let (added, error) = state.scan_model_files();
        if added > 0 || error.is_some() {
            let models = state.model_count();
            state.status = match error {
                Some(err) => format!("模型扫描: {err}"),
                None => format!("模型扫描完成 · 新增 {added} 个 · 共 {models} 个模型"),
            };
        }
        Ok(state)
    }

    /// Latest single-line editor status message.
    pub fn status(&self) -> &str {
        &self.status
    }

    /// Sets the single-line bottom status message.
    pub fn set_status(&mut self, status: impl Into<String>) {
        self.status = status.into();
    }

    /// Revision counter bumped whenever imported GLB models change; hosts
    /// re-apply [`Self::apply_imports_to_library`] to the backend when it moves.
    pub fn import_revision(&self) -> u64 {
        self.import_revision
    }

    /// Number of models registered in the sidebar (built-in + imported).
    pub fn model_count(&self) -> usize {
        self.imported_models.len() + usize::from(self.builtin_model.is_some())
    }

    #[cfg(test)]
    pub(crate) fn imported_models(&self) -> &[ImportedModel] {
        &self.imported_models
    }

    #[cfg(test)]
    pub(crate) fn builtin_model_stats(&self) -> Option<&ModelStats> {
        self.builtin_model.as_ref()
    }

    #[cfg(test)]
    pub(crate) fn camera(&self) -> OrbitCamera {
        self.camera
    }

    fn rebuild_catalog(&mut self) {
        self.catalog = build_catalog(
            self.assets.entries(),
            self.builtin_model.as_ref(),
            &self.imported_models,
        );
        self.hall.sync(self.assets.entries());
        self.sync_hall_videos();
    }

    fn sync_hall_videos(&mut self) {
        let infos: Vec<VideoExhibitInfo> = self
            .video_library
            .summaries()
            .into_iter()
            .map(|summary| VideoExhibitInfo {
                id: summary.id,
                name: summary.name,
                width: summary.width,
                height: summary.height,
                frame_count: summary.frame_count,
                fps: summary.fps,
                duration_s: summary.duration_s,
                codec: summary.codec.to_owned(),
                container: summary.container.to_owned(),
                looped: summary.looped,
            })
            .collect();
        self.hall.sync_videos(&infos);
    }

    /// Decoded video library backing timeline video clips and the video hall.
    pub fn video_library(&self) -> &VideoLibrary {
        &self.video_library
    }

    /// Mutable access to the decoded video library (tests / import helpers).
    pub fn video_library_mut(&mut self) -> &mut VideoLibrary {
        &mut self.video_library
    }

    /// Scans `<assets>/videos` for `avi`/`gif`/`apng`/`y4m` files.
    pub fn scan_videos(&mut self) -> usize {
        let Some(root) = self.asset_root.clone() else {
            return 0;
        };
        let added = self.video_library.scan_dir(&root.join(VIDEO_DIR));
        self.sync_hall_videos();
        added
    }

    /// Imports (decodes) a video file into the library and refreshes the hall.
    pub fn import_video_path(&mut self, path: &Path) -> Result<VideoSummary, String> {
        let summary = self.video_library.import_file(path)?;
        self.sync_hall_videos();
        self.changed_events += 1;
        self.status = format!(
            "已导入视频 {} · {}×{} · {} 帧 · {:.2}s · {}/{}",
            summary.name,
            summary.width,
            summary.height,
            summary.frame_count,
            summary.duration_s,
            summary.container,
            summary.codec
        );
        Ok(summary)
    }

    /// Decodes video bytes under `name` into the library and refreshes the hall.
    pub fn import_video_bytes(&mut self, name: &str, bytes: &[u8]) -> Result<VideoSummary, String> {
        let summary = self.video_library.import_bytes(name, bytes)?;
        self.sync_hall_videos();
        self.changed_events += 1;
        self.status = format!(
            "已导入视频 {} · {}×{} · {} 帧 · {:.2}s",
            summary.name, summary.width, summary.height, summary.frame_count, summary.duration_s
        );
        Ok(summary)
    }

    /// Ensures the library has at least one video (decoding the built-in demo
    /// Y4M clip when empty) and refreshes the hall.
    pub fn ensure_demo_video(&mut self) -> Result<VideoSummary, String> {
        let summary = self.video_library.ensure_demo()?;
        self.sync_hall_videos();
        Ok(summary)
    }

    /// Takes the pending "add video to timeline" request emitted by the hall
    /// video inspector action, if any.
    pub fn take_video_add_request(&mut self) -> Option<String> {
        self.video_add_request.take()
    }

    /// Exhibition hall state (catalog, filters, icon lab, component matrix,
    /// audio audition and motion demo).
    pub fn hall(&self) -> &ExhibitState {
        &self.hall
    }

    /// Mutable exhibition hall state (used by the UI and tests).
    pub fn hall_mut(&mut self) -> &mut ExhibitState {
        &mut self.hall
    }

    /// Applies a Liquid Glass material preset to the whole editor UI.
    pub fn apply_glass_preset(&mut self, preset: GlassPresetId) {
        self.preset = preset;
        self.style = preset.style();
        self.changed_events += 1;
        self.status = format!("已应用玻璃预设 · {}", preset.label());
    }

    fn unique_model_stem(&self, base: &str) -> String {
        let mut stem = base.to_owned();
        let mut serial = 2;
        loop {
            let candidate = format!("model:{stem}");
            if !self.catalog.iter().any(|item| item.id == candidate)
                && !self
                    .imported_models
                    .iter()
                    .any(|model| model.catalog_id == candidate)
            {
                return stem;
            }
            stem = format!("{base}_{serial}");
            serial += 1;
        }
    }

    fn register_model_asset(
        &mut self,
        raw_name: &str,
        file_name: String,
        source_path: Option<PathBuf>,
        asset: ModelAsset,
    ) -> Result<String, String> {
        let cleaned: String = raw_name
            .trim()
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
                    ch
                } else {
                    '_'
                }
            })
            .collect();
        let base = if cleaned.is_empty() {
            "model".to_owned()
        } else {
            cleaned
        };
        let name = self.unique_model_stem(&base);
        let model_id = self.next_import_model_id.max(2);
        self.next_import_model_id = model_id + 1;
        let material_ids = imported_material_ids(model_id);
        let stats = model_stats_from_asset(&asset, &file_name);
        let catalog_id = format!("model:{name}");
        self.imported_models.push(ImportedModel {
            catalog_id: catalog_id.clone(),
            name,
            file_name,
            source_path,
            model_id,
            material_ids,
            asset,
            stats,
        });
        self.import_revision = self.import_revision.wrapping_add(1);
        self.rebuild_catalog();
        Ok(catalog_id)
    }

    /// Rescans `<root>/models/*.glb` and `<root>/imported_models/*.glb`.
    /// `crystal_sentinel.glb` in `models/` is recognized as the built-in
    /// cooked model id 1; every other new GLB becomes an imported model.
    pub fn scan_model_files(&mut self) -> (usize, Option<String>) {
        let Some(root) = self.asset_root.clone() else {
            return (0, Some("未绑定素材目录".to_owned()));
        };
        let mut paths: Vec<(PathBuf, bool)> = Vec::new();
        for (dir, builtin_dir) in [
            (root.join("models"), true),
            (root.join("imported_models"), false),
        ] {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let is_glb = path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("glb"));
                if is_glb && path.is_file() {
                    paths.push((path, builtin_dir));
                }
            }
        }
        paths.sort_by(|a, b| a.0.cmp(&b.0));
        let mut added = 0usize;
        let mut last_error = None;
        let mut builtin_changed = false;
        for (path, in_models_dir) in paths {
            let file_name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("model.glb")
                .to_owned();
            let stem = path
                .file_stem()
                .and_then(|name| name.to_str())
                .unwrap_or("model")
                .to_owned();
            if in_models_dir && stem.eq_ignore_ascii_case("crystal_sentinel") {
                match std::fs::read(&path)
                    .map_err(|error| error.to_string())
                    .and_then(|bytes| ModelAsset::from_glb(&bytes).map_err(|e| e.to_string()))
                {
                    Ok(asset) => {
                        let stats = model_stats_from_asset(&asset, "models/crystal_sentinel.glb");
                        if self.builtin_model.as_ref() != Some(&stats) {
                            self.builtin_model = Some(stats);
                            builtin_changed = true;
                        }
                    }
                    Err(error) => last_error = Some(format!("crystal_sentinel.glb: {error}")),
                }
                continue;
            }
            if self
                .imported_models
                .iter()
                .any(|model| model.source_path.as_deref() == Some(path.as_path()))
            {
                continue;
            }
            let result = std::fs::read(&path)
                .map_err(|error| error.to_string())
                .and_then(|bytes| {
                    if bytes.len() as u64 > MODEL_FILE_LIMIT_BYTES {
                        return Err(format!("{file_name}: 文件超过 64 MiB 上限"));
                    }
                    let asset = ModelAsset::from_glb(&bytes).map_err(|e| e.to_string())?;
                    self.register_model_asset(&stem, file_name.clone(), Some(path.clone()), asset)
                });
            match result {
                Ok(_) => added += 1,
                Err(error) => last_error = Some(error),
            }
        }
        if builtin_changed || added > 0 {
            self.rebuild_catalog();
        }
        (added, last_error)
    }

    /// Validates and imports a GLB from raw bytes. When the editor is bound to
    /// an asset root the file is also persisted to `imported_models/` so it
    /// survives restarts; otherwise it stays in memory.
    pub fn import_model_bytes(&mut self, file_name: &str, bytes: &[u8]) -> Result<String, String> {
        if bytes.len() as u64 > MODEL_FILE_LIMIT_BYTES {
            return Err("GLB 文件超过 64 MiB 上限".to_owned());
        }
        let asset = ModelAsset::from_glb(bytes).map_err(|error| error.to_string())?;
        let clean_name = file_name
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(file_name)
            .to_owned();
        let raw_stem = Path::new(&clean_name)
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("model");
        let safe_stem: String = raw_stem
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
                    ch
                } else {
                    '_'
                }
            })
            .collect();
        let safe_stem = if safe_stem.is_empty() {
            "model".to_owned()
        } else {
            safe_stem
        };
        if let Some(root) = self.asset_root.clone() {
            let dir = root.join("imported_models");
            std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
            let mut saved_name = format!("{safe_stem}.glb");
            let mut serial = 2;
            while dir.join(&saved_name).exists() {
                saved_name = format!("{safe_stem}_{serial}.glb");
                serial += 1;
            }
            let path = dir.join(&saved_name);
            std::fs::write(&path, bytes).map_err(|error| error.to_string())?;
            self.register_model_asset(&safe_stem, saved_name, Some(path), asset)
        } else {
            self.register_model_asset(&safe_stem, format!("{safe_stem}.glb"), None, asset)
        }
    }

    /// Imports a GLB from an arbitrary path (window drag-and-drop / AI ops).
    /// Files outside the asset root are copied into `imported_models/`.
    pub fn import_model_path(&mut self, path: &Path) -> Result<String, String> {
        let metadata = std::fs::metadata(path).map_err(|error| error.to_string())?;
        if metadata.len() > MODEL_FILE_LIMIT_BYTES {
            return Err("GLB 文件超过 64 MiB 上限".to_owned());
        }
        let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
        let asset = ModelAsset::from_glb(&bytes).map_err(|error| error.to_string())?;
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("model.glb")
            .to_owned();
        let stem = path
            .file_stem()
            .and_then(|name| name.to_str())
            .unwrap_or("model")
            .to_owned();
        let canonical_path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if let Some(existing) = self
            .imported_models
            .iter()
            .find(|model| model.source_path.as_deref() == Some(canonical_path.as_path()))
        {
            return Ok(existing.catalog_id.clone());
        }
        if let Some(root) = self.asset_root.clone() {
            let canonical_root = std::fs::canonicalize(&root).unwrap_or(root.clone());
            let models_dir = canonical_root.join("models");
            let imported_dir = canonical_root.join("imported_models");
            let parent = canonical_path.parent();
            let in_models = parent == Some(models_dir.as_path());
            let in_imported = parent == Some(imported_dir.as_path());
            if in_models && stem.eq_ignore_ascii_case("crystal_sentinel") {
                return Ok("model.crystal_sentinel".to_owned());
            }
            if in_models || in_imported {
                return self.register_model_asset(&stem, file_name, Some(canonical_path), asset);
            }
        }
        self.import_model_bytes(&file_name, &bytes)
    }

    /// Inserts every imported model + its 8 generated appearance materials
    /// into `library` (a clone of the cooked asset library) and binds each
    /// material asset to its model id. Returns the number of materials added.
    pub fn apply_imports_to_library(&self, library: &mut AssetLibrary) -> Result<usize, String> {
        let mut added = 0usize;
        for model in &self.imported_models {
            let model_id = ModelId(model.model_id);
            library
                .models
                .insert(model_id, model.asset.clone())
                .map_err(|error| error.to_string())?;
            for (index, &asset_id) in model.material_ids.iter().enumerate() {
                let color = material_color(APPEARANCE_ASSETS[index]);
                let spec = MaterialSpec {
                    base_color: [color[0], color[1], color[2], 1.0],
                    metallic: 0.2,
                    roughness: 0.38,
                    emissive: [color[0] * 0.65, color[1] * 0.65, color[2] * 0.65],
                    emissive_strength: 0.9,
                    alpha: 1.0,
                    ..MaterialSpec::default()
                };
                library
                    .materials
                    .insert(asset_id, spec)
                    .map_err(|error| error.to_string())?;
                library
                    .bind_model(asset_id, model_id)
                    .map_err(|error| error.to_string())?;
                added += 1;
            }
        }
        library.validate().map_err(|error| error.to_string())?;
        Ok(added)
    }

    /// Global skeletal animation clock in seconds (fed to the renderer's GPU
    /// skinning palettes).
    pub fn animation_time_seconds(&self) -> f32 {
        self.anim_time_s
    }

    /// Dual-clip skeletal pose blend currently active from the sequencer
    /// (`None` = single-clip sampling at [`Self::animation_time_seconds`]).
    pub fn animation_blend(&self) -> Option<AnimClockBlend> {
        self.anim_blend
    }

    /// Whether the skeletal animation clock is playing.
    pub fn animation_playing(&self) -> bool {
        self.anim_playing
    }

    /// Playback speed multiplier.
    pub fn animation_speed(&self) -> f32 {
        self.anim_speed
    }

    /// Current timeline scrub position `0..=1`, if paused on a frame.
    pub fn animation_scrub(&self) -> Option<f32> {
        self.anim_scrub
    }

    /// Toggles play/pause for the skeletal animation clock; resuming from a
    /// scrubbed frame clears the scrub.
    pub fn toggle_animation_play(&mut self) {
        self.anim_playing = !self.anim_playing;
        if self.anim_playing {
            self.anim_scrub = None;
        }
        self.status = if self.anim_playing {
            "骨骼动画: 播放".to_owned()
        } else {
            "骨骼动画: 暂停".to_owned()
        };
    }

    /// Sets animation playback speed (clamped `0.25..=4.0`).
    pub fn set_animation_speed(&mut self, speed: f32) {
        if speed.is_finite() {
            self.anim_speed = speed.clamp(0.25, 4.0);
            self.changed_events += 1;
            self.status = format!("骨骼动画速度 {:.2}x", self.anim_speed);
        }
    }

    /// Scrubs the skeletal animation timeline to `progress` of `duration_s`
    /// and pauses live playback on that exact frame.
    pub fn scrub_animation(&mut self, progress: f32, duration_s: f32) {
        if !progress.is_finite() || !duration_s.is_finite() || duration_s <= 0.0 {
            return;
        }
        let progress = progress.clamp(0.0, 1.0);
        self.anim_playing = false;
        self.anim_scrub = Some(progress);
        self.anim_time_s = progress * duration_s;
        self.changed_events += 1;
        self.status = format!(
            "骨骼动画轴 {:.0}% · {:.2}s / {:.2}s",
            progress * 100.0,
            self.anim_time_s,
            duration_s
        );
    }

    fn animation_progress(&self, duration_s: f32) -> f32 {
        if let Some(progress) = self.anim_scrub {
            return progress;
        }
        if duration_s > 0.0 {
            (self.anim_time_s.rem_euclid(duration_s)) / duration_s
        } else {
            0.0
        }
    }

    /// Camera eye position in world millimetres for the current orbit state.
    pub fn camera_eye_mm(&self) -> [f32; 3] {
        self.camera.eye_mm()
    }

    /// Mouse-pixel delta needed to synchronize the runtime `CameraDrive` pose
    /// with this editor's orbit yaw/pitch; `None` when already aligned.
    pub fn camera_sync_delta(
        &self,
        drive_yaw_deg: f32,
        drive_pitch_deg: f32,
    ) -> Option<(f32, f32)> {
        let dyaw = wrap_deg(self.camera.yaw_deg - drive_yaw_deg);
        let dpitch = self.camera.pitch_deg - drive_pitch_deg;
        if dyaw.abs() < 0.002 && dpitch.abs() < 0.002 {
            return None;
        }
        Some((
            (dyaw / CAMERA_SENSITIVITY_DEG_PER_PX).clamp(-2000.0, 2000.0),
            (-dpitch / CAMERA_SENSITIVITY_DEG_PER_PX).clamp(-2000.0, 2000.0),
        ))
    }

    /// Resets the orbit camera to the default hero framing.
    pub fn reset_camera(&mut self) {
        self.camera = OrbitCamera::default();
        self.orbit_anchor = None;
        self.pan_anchor = None;
        self.changed_events += 1;
        self.status = "镜头已复位 · 右键拖动环绕 / 中键拖动平移 / Ctrl+滚轮缩放".to_owned();
    }

    /// Frames the selected actor: orbit pivot to the actor and fit distance.
    pub fn focus_selected_actor(&mut self) -> bool {
        let Some(actor) = self.selected_actor_ref() else {
            return false;
        };
        let target = actor.position_mm;
        let name = actor.name.clone();
        let extent = actor.half_mm[0].max(actor.half_mm[1]).max(1) as f32 * actor.scale;
        self.camera.target_mm = target;
        self.camera.distance_mm = (extent * 5.5).clamp(1600.0, 9000.0);
        self.changed_events += 1;
        self.status = format!("镜头聚焦 {name}");
        true
    }

    /// Active mode (`Edit`, `Exhibit` or `Showcase`).
    pub fn mode(&self) -> EditorMode {
        self.mode
    }

    /// Switches between 3D editing, the exhibit hall and the 3D showcase.
    pub fn set_mode(&mut self, mode: EditorMode) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        self.drag = None;
        self.orbit_anchor = None;
        self.pan_anchor = None;
        match mode {
            EditorMode::Showcase => {
                if self.selected_actor.is_none() {
                    self.selected_actor = self
                        .actors
                        .iter()
                        .find(|actor| !actor.ambient)
                        .or_else(|| self.actors.first())
                        .map(|actor| actor.id);
                }
                if let Some(preset) = self.showcase_action {
                    self.showcase_motion.set_preset(preset);
                    self.showcase_motion.set_loop(true);
                    self.showcase_motion.trigger();
                }
                self.status =
                    "展台模式 · 左侧点「动作」播放 3D 动效，点「展台」切换陈列".to_owned();
            }
            EditorMode::Edit => {
                self.status =
                    "编辑模式 · 点 3D 角色选中，拖动移动 / 滚轮缩放 / Q E 旋转".to_owned();
            }
            EditorMode::Exhibit => {
                let name = self
                    .hall
                    .selected_item()
                    .map(|item| item.name_cn.clone())
                    .unwrap_or_else(|| "展馆".to_owned());
                self.status = format!("展馆模式 · 已选 {name} · 左侧选展品，中间预览，右侧调参");
            }
        }
    }

    /// Toggles between editing and the 3D showcase.
    pub fn toggle_mode(&mut self) {
        let next = match self.mode {
            EditorMode::Edit | EditorMode::Exhibit => EditorMode::Showcase,
            EditorMode::Showcase => EditorMode::Edit,
        };
        self.set_mode(next);
    }

    /// Active Liquid Glass material preset for the whole editor UI.
    pub fn preset(&self) -> GlassPresetId {
        self.preset
    }

    /// Currently edited Liquid Glass style.
    pub fn style(&self) -> &GlassStyle {
        &self.style
    }

    /// Active quality tier.
    pub fn quality(&self) -> GlassQuality {
        self.quality
    }

    /// Active accessibility overrides.
    pub fn accessibility(&self) -> GlassAccessibility {
        self.accessibility
    }

    /// Number of user edits since launch.
    pub fn changed_events(&self) -> u64 {
        self.changed_events
    }

    /// Current search query.
    pub fn search_query(&self) -> &str {
        &self.search_query
    }

    /// Whether the top search box has keyboard focus.
    pub fn search_focused(&self) -> bool {
        self.search_focused
    }

    /// Sets keyboard focus for the search box.
    pub fn set_search_focus(&mut self, focused: bool) {
        self.search_focused = focused;
    }

    /// Appends typed characters to the search box.
    pub fn search_push_str(&mut self, text: &str) {
        for ch in text.chars() {
            if !ch.is_control() {
                self.search_query.push(ch);
            }
        }
        self.sidebar_scroll = 0.0;
    }

    /// Removes the last search character; returns whether anything changed.
    pub fn search_backspace(&mut self) -> bool {
        let changed = self.search_query.pop().is_some();
        if changed {
            self.sidebar_scroll = 0.0;
        }
        changed
    }

    /// Clears the search query.
    pub fn search_clear(&mut self) {
        self.search_query.clear();
        self.sidebar_scroll = 0.0;
    }

    /// Escape handling: clears search first, then deselects the actor.
    /// Returns `true` when something was consumed (the app exits otherwise).
    pub fn handle_escape(&mut self) -> bool {
        if !self.search_query.is_empty() || self.search_focused {
            self.search_query.clear();
            self.search_focused = false;
            self.sidebar_scroll = 0.0;
            true
        } else if self.selected_actor.take().is_some() {
            self.status = "已取消选择 · 点击 3D 角色或左侧物资".to_owned();
            true
        } else {
            false
        }
    }

    /// Sets the orbit camera from a viewport camera snapshot.
    pub fn set_camera_viewport(&mut self, camera: ViewportCamera) {
        self.camera = OrbitCamera {
            target_mm: camera.target_mm,
            yaw_deg: wrap_deg(camera.yaw_deg),
            pitch_deg: camera.pitch_deg.clamp(-75.0, 70.0),
            distance_mm: camera.distance_mm.clamp(1400.0, 18_000.0),
        };
    }

    /// Camera snapshot for the viewport protocol.
    pub fn camera_viewport(&self) -> ViewportCamera {
        ViewportCamera {
            target_mm: self.camera.target_mm,
            yaw_deg: self.camera.yaw_deg,
            pitch_deg: self.camera.pitch_deg,
            distance_mm: self.camera.distance_mm,
        }
    }

    /// Selected actor id (public accessor for the host process).
    pub fn selected_actor_id(&self) -> Option<u64> {
        self.selected_actor
    }

    /// Selects (or clears) the actor by id; returns whether the id exists.
    pub fn select_actor_by_id(&mut self, id: Option<u64>) -> bool {
        match id {
            Some(id) if self.actors.iter().any(|actor| actor.id == id) => {
                self.selected_actor = Some(id);
                if let Some(actor) = self.selected_actor_ref() {
                    let name = actor.name.clone();
                    self.status = format!("已选中 {name} · 拖动移动 / 滚轮缩放 / Q E 旋转");
                }
                true
            }
            None => {
                self.selected_actor = None;
                true
            }
            _ => false,
        }
    }

    /// Moves an actor to a new world position (viewport drag).
    pub fn set_actor_position(&mut self, id: u64, position_mm: [f32; 3]) -> bool {
        if !position_mm.iter().all(|value| value.is_finite()) {
            return false;
        }
        let Some(actor) = self.actors.iter_mut().find(|actor| actor.id == id) else {
            return false;
        };
        actor.position_mm[0] = position_mm[0].clamp(-6500.0, 6500.0);
        actor.position_mm[1] = position_mm[1].clamp(200.0, 4200.0);
        actor.position_mm[2] = position_mm[2].clamp(-9500.0, -2500.0);
        self.changed_events += 1;
        true
    }

    /// Sets an actor's full transform (animation sequencer sampling).
    pub fn set_actor_transform(
        &mut self,
        id: u64,
        position_mm: [f32; 3],
        yaw_deg: f32,
        scale: f32,
    ) -> bool {
        if !position_mm.iter().all(|value| value.is_finite())
            || !yaw_deg.is_finite()
            || !scale.is_finite()
        {
            return false;
        }
        let Some(actor) = self.actors.iter_mut().find(|actor| actor.id == id) else {
            return false;
        };
        actor.position_mm[0] = position_mm[0].clamp(-6500.0, 6500.0);
        actor.position_mm[1] = position_mm[1].clamp(200.0, 4200.0);
        actor.position_mm[2] = position_mm[2].clamp(-9500.0, -2500.0);
        actor.yaw_deg = yaw_deg;
        actor.scale = scale.clamp(0.1, 6.0);
        self.changed_events += 1;
        true
    }

    /// Display name of an actor.
    pub fn actor_name(&self, id: u64) -> Option<&str> {
        self.actors
            .iter()
            .find(|actor| actor.id == id)
            .map(|actor| actor.name.as_str())
    }

    /// Current transform `(position_mm, yaw_deg, scale)` of an actor.
    pub fn actor_transform(&self, id: u64) -> Option<([f32; 3], f32, f32)> {
        self.actors
            .iter()
            .find(|actor| actor.id == id)
            .map(|actor| (actor.position_mm, actor.yaw_deg, actor.scale))
    }

    /// Model metadata of an actor (for timeline track creation).
    pub fn actor_model(&self, id: u64) -> Option<ModelStats> {
        let actor = self.actors.iter().find(|actor| actor.id == id)?;
        if !actor.uses_model {
            return None;
        }
        if let Some(index) = actor.imported_model {
            return self
                .imported_models
                .get(index)
                .map(|model| model.stats.clone());
        }
        self.builtin_model.clone()
    }

    /// Sets the global skeletal animation clock directly (sequencer sampling)
    /// and clears any dual-clip pose blend.
    pub fn set_animation_clock(&mut self, time_s: f32) {
        if time_s.is_finite() {
            self.anim_time_s = time_s.max(0.0);
            self.anim_blend = None;
            self.anim_scrub = None;
            self.anim_playing = false;
        }
    }

    /// Sets a dual-clip skeletal pose blend for `actor_id`: clip A at
    /// `time_a_s` and clip B at `time_b_s` weighted by `weight_b`.
    pub fn set_animation_blend(
        &mut self,
        actor_id: u64,
        time_a_s: f32,
        time_b_s: f32,
        weight_b: f32,
    ) {
        if actor_id == 0 || !time_a_s.is_finite() || !time_b_s.is_finite() || !weight_b.is_finite()
        {
            return;
        }
        let time_a_s = time_a_s.max(0.0);
        let time_b_s = time_b_s.max(0.0);
        let weight_b = weight_b.clamp(0.0, 1.0);
        self.anim_time_s = time_a_s;
        self.anim_blend = Some(AnimClockBlend {
            actor_id,
            time_a_s,
            time_b_s,
            weight_b,
            times_s: [time_a_s, time_b_s, time_a_s, time_a_s],
            weights: [1.0 - weight_b, weight_b, 0.0, 0.0],
            pose_count: 2,
        });
        self.anim_scrub = None;
        self.anim_playing = false;
    }

    /// Sets a multi-pose skeletal blend for `actor_id`: up to four clip clocks
    /// with weights (normalized across the active slots). Non-finite clocks
    /// become `0`, non-finite or negative weights drop; fewer than two active
    /// weights fall back to a single pose at `times_s[0]`.
    pub fn set_animation_blend_poses(
        &mut self,
        actor_id: u64,
        times_s: [f32; 4],
        weights: [f32; 4],
        pose_count: usize,
    ) {
        if actor_id == 0 {
            return;
        }
        let limit = pose_count.clamp(2, 4);
        let mut clean_times = [0.0f32; 4];
        let mut raw_weights = [0.0f32; 4];
        for slot in 0..limit {
            clean_times[slot] = if times_s[slot].is_finite() {
                times_s[slot].max(0.0)
            } else {
                0.0
            };
            raw_weights[slot] = if weights[slot].is_finite() {
                weights[slot].max(0.0)
            } else {
                0.0
            };
        }
        let total: f32 = raw_weights.iter().sum();
        if total <= 1.0e-6 {
            self.set_animation_clock(clean_times[0]);
            return;
        }
        let mut clean_weights = [0.0f32; 4];
        for slot in 0..limit {
            clean_weights[slot] = raw_weights[slot] / total;
        }
        let active = (0..limit)
            .filter(|slot| clean_weights[*slot] > 1.0e-6)
            .count();
        self.anim_time_s = clean_times[0];
        self.anim_blend = Some(AnimClockBlend {
            actor_id,
            time_a_s: clean_times[0],
            time_b_s: clean_times[1],
            weight_b: clean_weights[1],
            times_s: clean_times,
            weights: clean_weights,
            pose_count: active as u8,
        });
        self.anim_scrub = None;
        self.anim_playing = false;
    }

    /// Advances ambient/showcase/actor action motion without touching the
    /// skeletal animation clock (the host sequencer owns that clock).
    pub fn advance_actions(&mut self, dt_s: f32) {
        if !dt_s.is_finite() || dt_s <= 0.0 {
            return;
        }
        self.time_s += dt_s.min(0.1);
        let reduce = self.accessibility.reduce_motion;
        for actor in &mut self.actors {
            if let Some(demo) = actor.action.as_mut() {
                demo.update(dt_s, reduce);
            }
        }
        self.showcase_motion.update(dt_s, reduce);
        self.hall.advance(dt_s, reduce);
    }

    /// Posed actors for the viewport protocol (final position/yaw/scale with
    /// action bounce, lift and ambient/showcase turning applied).
    pub fn viewport_actors(&self, elapsed_s: f32) -> Vec<ViewportActor> {
        let t = if elapsed_s.is_finite() {
            elapsed_s
        } else {
            0.0
        };
        let mut out = Vec::with_capacity(self.actors.len());
        for (index, actor) in self.actors.iter().enumerate() {
            let mut scale = actor.scale;
            let mut y = actor.position_mm[1];
            let mut yaw = actor.yaw_deg;
            if let Some(v) = self.actor_action_value(actor) {
                let v = if v.is_finite() {
                    v.clamp(-0.25, 1.4)
                } else {
                    1.0
                };
                scale *= (0.78 + 0.22 * v).clamp(0.5, 1.28);
                y += (1.0 - v) * -140.0;
                yaw += (1.0 - v) * 24.0;
            }
            if self.mode == EditorMode::Showcase && !actor.ambient {
                yaw += t * 10.0 + index as f32 * 19.0;
            } else if actor.ambient {
                yaw += t * 6.0 + actor.id as f32 * 17.0;
            }
            out.push(ViewportActor {
                id: actor.id,
                asset: actor.asset,
                position_mm: [
                    actor.position_mm[0].clamp(-6500.0, 6500.0),
                    y.clamp(200.0, 4400.0),
                    actor.position_mm[2].clamp(-9500.0, -2500.0),
                ],
                yaw_deg: yaw,
                scale: scale.clamp(0.05, 16.0),
                half_mm: actor.half_mm,
                ambient: actor.ambient,
            });
        }
        out
    }

    /// Host-process paint wrapper: top bar, asset sidebar and contextual
    /// inspector card rendered into host-supplied panel rectangles.
    pub(crate) fn paint_host_chrome(
        &mut self,
        ctx: &mut PaintCtx<'_>,
        layout: &StageLayout,
        images: &mut Vec<UiImage>,
        input: &StudioInput,
    ) {
        if self.mode == EditorMode::Exhibit
            && rect_contains(layout.left, input.pointer)
            && input.wheel.abs() > 1.0e-4
        {
            let direction: i32 = if input.wheel > 0.0 { -2 } else { 2 };
            self.hall.scroll = (self.hall.scroll as i32 + direction).max(0) as usize;
        }
        self.paint_top_bar(ctx, layout);
        match self.mode {
            EditorMode::Edit => {
                self.paint_sidebar(ctx, layout, images);
                self.paint_actor_card(ctx, layout);
            }
            EditorMode::Showcase => {
                self.paint_sidebar(ctx, layout, images);
                self.paint_showcase_card(ctx, layout);
            }
            EditorMode::Exhibit => {
                self.paint_hall_sidebar(ctx, layout, images);
                self.paint_hall_inspector(ctx, layout);
            }
        }
    }

    /// Rotates the selected actor by `delta_deg` (Q/E shortcuts).
    pub fn rotate_selected_actor(&mut self, delta_deg: f32) {
        if let Some(actor) = self.selected_actor_mut() {
            let mut yaw = actor.yaw_deg + delta_deg;
            while yaw > 180.0 {
                yaw -= 360.0;
            }
            while yaw < -180.0 {
                yaw += 360.0;
            }
            actor.yaw_deg = yaw;
            let name = actor.name.clone();
            let yaw_now = actor.yaw_deg;
            self.changed_events += 1;
            self.status = format!("{name} · 朝向 {yaw_now:.0}°");
        }
    }

    /// Scales the selected actor by `factor` (mouse wheel).
    pub fn scale_selected_actor(&mut self, factor: f32) {
        if let Some(actor) = self.selected_actor_mut() {
            actor.scale = (actor.scale * factor).clamp(0.4, 2.5);
            let name = actor.name.clone();
            let scale_now = actor.scale;
            self.changed_events += 1;
            self.status = format!("{name} · 缩放 {scale_now:.2}x");
        }
    }

    /// Deletes the selected actor.
    pub fn delete_selected_actor(&mut self) -> bool {
        let Some(id) = self.selected_actor else {
            return false;
        };
        let Some(index) = self.actors.iter().position(|actor| actor.id == id) else {
            return false;
        };
        let removed = self.actors.remove(index);
        self.selected_actor = self
            .actors
            .get(index)
            .or_else(|| self.actors.get(index.saturating_sub(1)))
            .map(|actor| actor.id);
        self.drag = None;
        self.changed_events += 1;
        self.status = format!("已删除 {}", removed.name);
        true
    }

    /// Duplicates the selected actor next to itself and selects the copy.
    pub fn duplicate_selected_actor(&mut self) -> bool {
        let Some(actor) = self
            .selected_actor
            .and_then(|id| self.actors.iter().find(|actor| actor.id == id).cloned())
        else {
            return false;
        };
        let id = self.next_actor_id;
        self.next_actor_id += 1;
        let mut copy = actor;
        copy.id = id;
        copy.name = format!("{} 副本", copy.name);
        copy.position_mm[0] = (copy.position_mm[0] + 420.0).clamp(-6500.0, 6500.0);
        copy.position_mm[2] = (copy.position_mm[2] - 200.0).min(-4200.0);
        if let Some(demo) = copy.action.as_mut() {
            demo.trigger();
        }
        self.actors.push(copy);
        self.selected_actor = Some(id);
        self.changed_events += 1;
        self.status = "已复制角色并选中副本".to_owned();
        true
    }

    /// Undo is reserved for future actor edit history.
    pub fn undo(&mut self) -> bool {
        false
    }

    /// Redo is reserved for future actor edit history.
    pub fn redo(&mut self) -> bool {
        false
    }

    /// Advances actor actions and the showcase motion demo by `dt_s` seconds.
    pub fn advance(&mut self, dt_s: f32) {
        if !dt_s.is_finite() || dt_s <= 0.0 {
            return;
        }
        self.time_s += dt_s.min(0.1);
        if self.anim_playing && self.anim_scrub.is_none() {
            self.anim_time_s += dt_s.min(0.1) * self.anim_speed;
            if self.anim_time_s > 10_000.0 {
                self.anim_time_s %= 1000.0;
            }
        }
        let reduce = self.accessibility.reduce_motion;
        for actor in &mut self.actors {
            if let Some(demo) = actor.action.as_mut() {
                demo.update(dt_s, reduce);
            }
        }
        self.showcase_motion.update(dt_s, reduce);
        self.hall.advance(dt_s, reduce);
    }

    /// Selects an asset item by id (tests / future AI ops).
    pub fn select_asset(&mut self, id: &str) -> bool {
        if self.catalog.iter().any(|item| item.id == id) {
            self.activate_item(id);
            true
        } else {
            false
        }
    }

    #[cfg(test)]
    pub(crate) fn actors(&self) -> &[StageActor] {
        &self.actors
    }

    #[cfg(test)]
    pub(crate) fn selected_actor(&self) -> Option<u64> {
        self.selected_actor
    }

    #[cfg(test)]
    pub(crate) fn catalog(&self) -> &[AssetItem] {
        &self.catalog
    }

    #[cfg(test)]
    pub(crate) fn showcase_action(&self) -> Option<MotionPresetId> {
        self.showcase_action
    }

    #[cfg(test)]
    pub(crate) fn showcase_motion(&self) -> &MotionDemo {
        &self.showcase_motion
    }

    #[cfg(test)]
    pub(crate) fn showcase_motion_mut_for_test(&mut self) -> &mut MotionDemo {
        &mut self.showcase_motion
    }

    fn selected_actor_mut(&mut self) -> Option<&mut StageActor> {
        let id = self.selected_actor?;
        self.actors.iter_mut().find(|actor| actor.id == id)
    }

    fn selected_actor_ref(&self) -> Option<&StageActor> {
        let id = self.selected_actor?;
        self.actors.iter().find(|actor| actor.id == id)
    }

    fn actor_model_stats(&self, actor_idx: usize) -> Option<ModelStats> {
        let actor = self.actors.get(actor_idx)?;
        if !actor.uses_model {
            return None;
        }
        if let Some(index) = actor.imported_model {
            return self
                .imported_models
                .get(index)
                .map(|model| model.stats.clone());
        }
        self.builtin_model.clone()
    }

    fn showcase_actor_id(&self) -> Option<u64> {
        self.selected_actor.or_else(|| {
            self.actors
                .iter()
                .find(|actor| !actor.ambient)
                .or_else(|| self.actors.first())
                .map(|actor| actor.id)
        })
    }

    fn item_matches_query(item: &AssetItem, query: &str) -> bool {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return true;
        }
        item.name_cn.to_lowercase().contains(&query)
            || item.name_en.to_lowercase().contains(&query)
            || item.subtitle_cn.to_lowercase().contains(&query)
            || item
                .tags
                .iter()
                .any(|tag| tag.to_lowercase().contains(&query))
    }

    fn sidebar_rows(&self) -> Vec<SidebarRow> {
        let query = self.search_query.trim();
        if query.is_empty() {
            let mut rows = Vec::new();
            for category in AssetCategory::ALL {
                let mut items = self
                    .catalog
                    .iter()
                    .filter(|item| item.category == category)
                    .cloned()
                    .peekable();
                if items.peek().is_some() {
                    rows.push(SidebarRow::Header(category));
                    rows.extend(items.map(SidebarRow::Item));
                }
            }
            rows
        } else {
            self.catalog
                .iter()
                .filter(|item| Self::item_matches_query(item, query))
                .cloned()
                .map(SidebarRow::Item)
                .collect()
        }
    }

    fn activate_item(&mut self, id: &str) {
        let Some(item) = self.catalog.iter().find(|item| item.id == id).cloned() else {
            return;
        };
        self.selected_asset = Some(item.id.clone());
        match &item.kind {
            AssetKind::ActorTemplate {
                asset,
                half_mm,
                scale,
            } => {
                let slot = SPAWN_SLOTS[(self.spawn_serial as usize) % SPAWN_SLOTS.len()];
                self.spawn_serial = self.spawn_serial.wrapping_add(1);
                let actor_id = self.next_actor_id;
                self.next_actor_id += 1;
                let name = item
                    .name_cn
                    .split('·')
                    .next_back()
                    .map(str::trim)
                    .unwrap_or(&item.name_cn)
                    .to_owned();
                self.actors.push(StageActor::new(
                    actor_id, &name, *asset, *half_mm, slot, -15.0, *scale, false,
                ));
                self.selected_actor = Some(actor_id);
                self.changed_events += 1;
                self.status = format!("已添加 {name} 并选中 · 拖动移动 / 滚轮缩放 / Q E 旋转");
            }
            AssetKind::Model { model_ref, stats } => {
                let slot = SPAWN_SLOTS[(self.spawn_serial as usize) % SPAWN_SLOTS.len()];
                self.spawn_serial = self.spawn_serial.wrapping_add(1);
                let actor_id = self.next_actor_id;
                self.next_actor_id += 1;
                let size = stats.bounds_size_m;
                let max_dim = size[0].max(size[1]).max(size[2]).max(0.02);
                match model_ref {
                    ModelRef::Builtin => {
                        let half = ((max_dim * 500.0).round() as i32).clamp(120, 1600);
                        let mut actor = StageActor::new(
                            actor_id,
                            "模型 · 晶体哨兵",
                            16,
                            [half; 3],
                            slot,
                            -12.0,
                            1.0,
                            false,
                        );
                        actor.look = Some(16);
                        actor.uses_model = true;
                        self.actors.push(actor);
                        self.selected_actor = Some(actor_id);
                        self.changed_events += 1;
                        self.status = format!(
                            "已放入内置骨骼模型 crystal_sentinel · {} 顶点 · {} 关节 · 右侧可播放动画",
                            stats.vertices, stats.joints
                        );
                    }
                    ModelRef::Imported(index) => {
                        let Some((name, material_ids, bounds)) =
                            self.imported_models.get(*index).map(|model| {
                                (
                                    model.name.clone(),
                                    model.material_ids,
                                    model.stats.bounds_size_m,
                                )
                            })
                        else {
                            return;
                        };
                        let _ = material_ids;
                        let max_dim = bounds[0].max(bounds[1]).max(bounds[2]).max(0.02);
                        let scale = (0.9 / max_dim).clamp(0.08, 6.0);
                        let half = ((max_dim * 500.0).round() as i32).clamp(80, 2400);
                        let asset = resolve_actor_asset(16, Some(*index), &self.imported_models);
                        let mut actor = StageActor::new(
                            actor_id,
                            &format!("模型 · {name}"),
                            asset,
                            [half; 3],
                            slot,
                            -12.0,
                            scale,
                            false,
                        );
                        actor.look = Some(16);
                        actor.imported_model = Some(*index);
                        actor.uses_model = true;
                        self.actors.push(actor);
                        self.selected_actor = Some(actor_id);
                        self.changed_events += 1;
                        self.status = format!(
                            "已导入模型 {name} · {} 顶点 · {} 关节 · 自动适配缩放 {:.2}x",
                            stats.vertices, stats.joints, scale
                        );
                    }
                }
            }
            AssetKind::Appearance { asset } => {
                if let Some(actor_idx) = self
                    .selected_actor
                    .and_then(|id| self.actors.iter().position(|actor| actor.id == id))
                {
                    let imported = self.actors[actor_idx].imported_model;
                    let resolved = resolve_actor_asset(*asset, imported, &self.imported_models);
                    let actor = &mut self.actors[actor_idx];
                    actor.look = Some(*asset);
                    actor.asset = resolved;
                    actor.uses_model =
                        actor.imported_model.is_some() || APPEARANCE_ASSETS.contains(asset);
                    let name = actor.name.clone();
                    self.changed_events += 1;
                    self.status = format!("已将外观 {} 应用到 {name}", material_name(*asset));
                } else {
                    self.status = "先点击 3D 角色或左侧角色物资，再应用外观".to_owned();
                }
            }
            AssetKind::Action(preset) => {
                if self.mode == EditorMode::Showcase {
                    self.showcase_motion.set_preset(*preset);
                    self.showcase_motion.set_loop(true);
                    self.showcase_motion.set_speed(1.0);
                    self.showcase_motion.trigger();
                    self.showcase_action = Some(*preset);
                    self.status = format!("展台动效 · {} · 右侧可拖时间轴/调弹簧", preset.label());
                } else if let Some(actor) = self.selected_actor_mut() {
                    actor.apply_action(*preset);
                    let name = actor.name.clone();
                    self.changed_events += 1;
                    self.status = format!("已将动作 {} 绑定到 {name}", preset.label());
                } else {
                    self.status = "先选中一个角色，再点击左侧动作一步绑定".to_owned();
                }
            }
            AssetKind::Texture {
                asset_id,
                material_asset,
                half_mm,
            } => {
                let slot = SPAWN_SLOTS[(self.spawn_serial as usize) % SPAWN_SLOTS.len()];
                self.spawn_serial = self.spawn_serial.wrapping_add(1);
                let actor_id = self.next_actor_id;
                self.next_actor_id += 1;
                let name = format!("贴图道具 · {}", item.name_cn.trim_start_matches("贴图 · "));
                let mut actor = StageActor::new(
                    actor_id,
                    &name,
                    *material_asset,
                    *half_mm,
                    slot,
                    10.0,
                    1.0,
                    false,
                );
                actor.look = None;
                actor.uses_model = false;
                self.actors.push(actor);
                self.selected_actor = Some(actor_id);
                self.changed_events += 1;
                self.status = format!("已从贴图 {asset_id} 生成 3D 道具并选中");
            }
            AssetKind::Stage(kind) => {
                self.actors = build_scene(*kind, &mut self.next_actor_id);
                self.selected_actor = self
                    .actors
                    .iter()
                    .find(|actor| !actor.ambient)
                    .map(|actor| actor.id);
                self.showcase_action = None;
                self.drag = None;
                self.set_mode(EditorMode::Showcase);
                self.status = format!("已载入展台 {} · 点左侧动作播放动效", kind.label_cn());
            }
        }
    }

    fn actor_action_value(&self, actor: &StageActor) -> Option<f32> {
        if self.mode == EditorMode::Showcase
            && self.showcase_action.is_some()
            && Some(actor.id) == self.showcase_actor_id()
        {
            return Some(self.showcase_motion.value());
        }
        actor.action.as_ref().map(|demo| demo.value())
    }

    /// Builds the 3D instances for the next frame from [`Self::viewport_actors`].
    pub fn frame_instances(&self, frame: FrameId, elapsed_s: f32) -> Vec<InstanceSpec> {
        self.viewport_actors(elapsed_s)
            .into_iter()
            .map(|pose| {
                let half = [
                    ((pose.half_mm[0] as f32) * pose.scale).round() as i64,
                    ((pose.half_mm[1] as f32) * pose.scale).round() as i64,
                    ((pose.half_mm[2] as f32) * pose.scale).round() as i64,
                ];
                InstanceSpec {
                    id: pose.id,
                    asset: pose.asset,
                    position: WorldPos::new(
                        frame,
                        Vec3Mm::new(
                            pose.position_mm[0].round() as i64,
                            pose.position_mm[1].round() as i64,
                            pose.position_mm[2].round() as i64,
                        ),
                    ),
                    prev_position: None,
                    rotation_q30: Some(yaw_q30(pose.yaw_deg)),
                    prev_rotation_q30: None,
                    shape: Some(ShapeSpec::Box { half_mm: half }),
                    flags: shape_hint::with_model_scale(0, pose.scale),
                }
            })
            .collect()
    }

    fn over_ui(layout: &StageLayout, pointer: [f32; 2]) -> bool {
        rect_contains(layout.top_bar, pointer)
            || rect_contains(layout.left, pointer)
            || rect_contains(layout.right, pointer)
            || rect_contains(layout.bottom, pointer)
    }

    fn hit_test_actor(&self, layout: &StageLayout, pointer: [f32; 2]) -> Option<&StageActor> {
        let mut best: Option<(&StageActor, f32)> = None;
        for actor in &self.actors {
            if actor.ambient {
                continue;
            }
            let Some((center, radius, dist)) = actor_screen_geometry(actor, &self.camera, layout)
            else {
                continue;
            };
            let dx = pointer[0] - center[0];
            let dy = pointer[1] - center[1];
            if dx * dx + dy * dy <= (radius * 1.12) * (radius * 1.12)
                && best.is_none_or(|(_, best_dist)| dist < best_dist)
            {
                best = Some((actor, dist));
            }
        }
        best.map(|(actor, _)| actor)
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_stage_input(
        &mut self,
        layout: &StageLayout,
        pointer: [f32; 2],
        pressed: bool,
        down: bool,
        released: bool,
        focus_lost: bool,
    ) {
        if self.mode == EditorMode::Exhibit {
            self.drag = None;
            return;
        }
        if focus_lost {
            self.drag = None;
            return;
        }
        let over_ui = Self::over_ui(layout, pointer);
        if pressed && !over_ui {
            let hit_id = self.hit_test_actor(layout, pointer).map(|actor| actor.id);
            self.selected_actor = hit_id;
            if let Some(id) = hit_id {
                let name = self
                    .actors
                    .iter()
                    .find(|actor| actor.id == id)
                    .map(|actor| actor.name.clone())
                    .unwrap_or_default();
                if self.mode == EditorMode::Edit {
                    self.drag = Some(DragState {
                        actor_id: id,
                        last_pointer: pointer,
                    });
                    self.status = format!("已选中 {name} · 拖动移动 / 滚轮缩放 / Q E 旋转");
                } else {
                    self.status = format!("展台选中 {name}");
                }
            } else {
                self.drag = None;
                self.status = if self.mode == EditorMode::Edit {
                    "点击 3D 角色选中 · 左侧点物资一步加入场景".to_owned()
                } else {
                    "展台模式 · 左侧点动作/展台切换展陈".to_owned()
                };
            }
        }
        if down
            && self.mode == EditorMode::Edit
            && let Some(drag) = self.drag
        {
            let dx = pointer[0] - drag.last_pointer[0];
            let dy = pointer[1] - drag.last_pointer[1];
            if dx != 0.0 || dy != 0.0 {
                let actor_pos = self
                    .actors
                    .iter()
                    .find(|actor| actor.id == drag.actor_id)
                    .map(|actor| actor.position_mm);
                if let Some(pos) = actor_pos
                    && let Some((_, depth)) =
                        project_point(&self.camera, pos, layout.width, layout.height)
                {
                    let (right, up, _) = camera_basis(self.camera.yaw_deg, self.camera.pitch_deg);
                    let mm_per_px = 2.0 * depth * TAN_HALF_FOV / layout.height.max(1.0);
                    if let Some(actor) = self
                        .actors
                        .iter_mut()
                        .find(|actor| actor.id == drag.actor_id)
                    {
                        for axis in 0..3 {
                            actor.position_mm[axis] +=
                                right[axis] * dx * mm_per_px - up[axis] * dy * mm_per_px;
                        }
                        actor.position_mm[0] = actor.position_mm[0].clamp(-6500.0, 6500.0);
                        actor.position_mm[1] = actor.position_mm[1].clamp(200.0, 4200.0);
                        actor.position_mm[2] = actor.position_mm[2].clamp(-9500.0, -2500.0);
                        self.changed_events += 1;
                    }
                    if let Some(drag) = self.drag.as_mut() {
                        drag.last_pointer = pointer;
                    }
                }
            }
        }
        if released {
            self.drag = None;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_camera_input(
        &mut self,
        layout: &StageLayout,
        pointer: [f32; 2],
        right_pressed: bool,
        right_down: bool,
        right_released: bool,
        middle_pressed: bool,
        middle_down: bool,
        middle_released: bool,
        wheel: f32,
        ctrl_down: bool,
    ) {
        if self.mode == EditorMode::Exhibit {
            return;
        }
        let over_ui = Self::over_ui(layout, pointer);
        if right_pressed && !over_ui {
            self.orbit_anchor = Some(pointer);
        }
        if right_down && let Some(anchor) = self.orbit_anchor {
            let dx = pointer[0] - anchor[0];
            let dy = pointer[1] - anchor[1];
            if dx != 0.0 || dy != 0.0 {
                self.camera.yaw_deg = wrap_deg(self.camera.yaw_deg + dx * 0.30);
                self.camera.pitch_deg = (self.camera.pitch_deg + dy * 0.22).clamp(-75.0, 70.0);
                self.orbit_anchor = Some(pointer);
                self.changed_events += 1;
            }
        }
        if right_released {
            self.orbit_anchor = None;
        }
        if middle_pressed && !over_ui {
            self.pan_anchor = Some(pointer);
        }
        if middle_down && let Some(anchor) = self.pan_anchor {
            let dx = pointer[0] - anchor[0];
            let dy = pointer[1] - anchor[1];
            if dx != 0.0 || dy != 0.0 {
                let (right, up, _) = camera_basis(self.camera.yaw_deg, self.camera.pitch_deg);
                let mm_per_px =
                    2.0 * self.camera.distance_mm * TAN_HALF_FOV / layout.height.max(1.0);
                for axis in 0..3 {
                    self.camera.target_mm[axis] +=
                        -right[axis] * dx * mm_per_px + up[axis] * dy * mm_per_px;
                }
                self.camera.target_mm[0] = self.camera.target_mm[0].clamp(-8000.0, 8000.0);
                self.camera.target_mm[1] = self.camera.target_mm[1].clamp(-1000.0, 6000.0);
                self.camera.target_mm[2] = self.camera.target_mm[2].clamp(-11000.0, 4000.0);
                self.pan_anchor = Some(pointer);
                self.changed_events += 1;
            }
        }
        if middle_released {
            self.pan_anchor = None;
        }
        if wheel != 0.0 && !over_ui {
            let zoom_camera =
                ctrl_down || self.mode == EditorMode::Showcase || self.selected_actor.is_none();
            if zoom_camera {
                let factor = (1.0 - wheel * 0.0025).clamp(0.5, 2.0);
                self.camera.distance_mm =
                    (self.camera.distance_mm * factor).clamp(1400.0, 18_000.0);
                self.changed_events += 1;
                self.status = format!("镜头距离 {:.0} mm", self.camera.distance_mm);
            } else if !self.search_focused {
                self.scale_selected_actor(1.0 + wheel * 0.0009);
            }
        }
    }

    /// Paints one editor frame: updates `hud`, returns the Liquid Glass panels
    /// (top bar, sidebar, contextual card, status bar) and texture thumbnails.
    pub fn paint(
        &mut self,
        width: u32,
        height: u32,
        hud: &mut UiCanvas,
        font: Option<&mut FontFace>,
        input: StudioInput,
    ) -> StudioFrame {
        if hud.width() != width as f32 || hud.height() != height as f32 {
            hud.resize(width, height);
        } else {
            hud.clear();
        }
        let width_f = width as f32;
        let height_f = height as f32;
        self.viewport = [width_f, height_f];
        let layout = stage_layout(width_f, height_f);
        let s = layout.scale;
        let search_rect = search_box_rect(&layout);
        if input.focus_lost {
            self.drag = None;
            self.orbit_anchor = None;
            self.pan_anchor = None;
        }
        if input.pressed {
            self.search_focused = rect_contains(search_rect, input.pointer);
        }
        if self.mode == EditorMode::Exhibit
            && rect_contains(layout.left, input.pointer)
            && input.wheel.abs() > 1.0e-4
        {
            let direction: i32 = if input.wheel > 0.0 { -2 } else { 2 };
            self.hall.scroll = (self.hall.scroll as i32 + direction).max(0) as usize;
        }
        self.handle_stage_input(
            &layout,
            input.pointer,
            input.pressed,
            input.down,
            input.released,
            input.focus_lost,
        );
        self.handle_camera_input(
            &layout,
            input.pointer,
            input.right_pressed,
            input.right_down,
            input.right_released,
            input.middle_pressed,
            input.middle_down,
            input.middle_released,
            input.wheel,
            input.ctrl_down,
        );

        let mut glass = GlassCanvas::new(width, height);
        glass.set_quality(self.quality);
        glass.set_accessibility(self.accessibility);
        let style_for = |radius: f32| {
            let mut style = self.style;
            style.corner_radius_px = radius;
            style
        };
        glass.push(GlassSurface {
            id: 1,
            rect_px: layout.top_bar,
            style: style_for((18.0 * s).clamp(12.0, 32.0)),
            z: 0,
        });
        glass.push(GlassSurface {
            id: 2,
            rect_px: layout.left,
            style: style_for((22.0 * s).clamp(14.0, 38.0)),
            z: 1,
        });
        glass.push(GlassSurface {
            id: 3,
            rect_px: layout.right,
            style: style_for((22.0 * s).clamp(14.0, 38.0)),
            z: 2,
        });
        glass.push(GlassSurface {
            id: 4,
            rect_px: layout.bottom,
            style: style_for((14.0 * s).clamp(10.0, 24.0)),
            z: 3,
        });

        let mut images = Vec::new();
        let mut ctx = PaintCtx {
            ui: hud,
            font,
            has_font: false,
            pointer: input.pointer,
            pressed: input.pressed,
            down: input.down,
            released: input.released,
            wheel: input.wheel,
            active: self.active,
            claimed: false,
            shaped: std::collections::HashMap::new(),
        };
        ctx.has_font = ctx.font.is_some();

        self.paint_top_bar(&mut ctx, &layout);
        match self.mode {
            EditorMode::Edit => {
                self.paint_sidebar(&mut ctx, &layout, &mut images);
                self.paint_actor_card(&mut ctx, &layout);
            }
            EditorMode::Showcase => {
                self.paint_sidebar(&mut ctx, &layout, &mut images);
                self.paint_showcase_card(&mut ctx, &layout);
            }
            EditorMode::Exhibit => {
                self.paint_hall_sidebar(&mut ctx, &layout, &mut images);
                self.paint_hall_inspector(&mut ctx, &layout);
                let gap = 8.0 * s;
                let stage = [
                    layout.left[0] + layout.left[2] + gap,
                    layout.top_bar[1] + layout.top_bar[3] + gap,
                    (layout.right[0] - gap - (layout.left[0] + layout.left[2] + gap)).max(120.0),
                    (layout.bottom[1] - gap - (layout.top_bar[1] + layout.top_bar[3] + gap))
                        .max(120.0),
                ];
                self.paint_hall_stage(&mut ctx, stage, &input, &mut images);
            }
        }
        self.paint_bottom_bar(&mut ctx, &layout);
        self.paint_stage_overlay(&mut ctx, &layout);

        if input.released || input.focus_lost {
            ctx.active = None;
        }
        self.active = ctx.active;
        StudioFrame { glass, images }
    }

    pub(crate) fn paint_panel_backdrop(ctx: &mut PaintCtx<'_>, rect: [f32; 4], s: f32) {
        // The GPU glass pass already owns the rounded shape, refraction, rim
        // and shadow. Inside it we only add a soft smoked gradient (darker
        // toward the bottom for text legibility, nearly clear at the top so
        // the blurred aurora backdrop shines through) - no second square
        // outline, which made every panel read as a box inside a box.
        let inset = 1.5 * s;
        let inner = [
            rect[0] + inset,
            rect[1] + inset,
            (rect[2] - inset * 2.0).max(1.0),
            (rect[3] - inset * 2.0).max(1.0),
        ];
        let radius = (25.0 * s - inset).clamp(15.0, 32.0);
        ctx.ui.rounded_rect_gradient(
            inner,
            radius,
            [0.015, 0.025, 0.060, 0.10],
            [0.010, 0.015, 0.040, 0.46],
        );
        // A thin spectral glint running along the top edge, kept clear of the
        // rounded corners so it reads as light on the rim, not a border.
        let glint_inset = radius * 0.85;
        ctx.ui.rounded_rect_gradient(
            [
                rect[0] + glint_inset,
                rect[1] + 1.3,
                (rect[2] - glint_inset * 2.0).max(1.0),
                1.4,
            ],
            0.7,
            [0.86, 0.95, 1.0, 0.24],
            [0.55, 0.72, 1.0, 0.03],
        );
    }

    fn paint_top_bar(&mut self, ctx: &mut PaintCtx<'_>, layout: &StageLayout) {
        let s = layout.scale;
        let has_font = ctx.has_font;
        let rect = layout.top_bar;
        let [x, y, w, h] = rect;
        Self::paint_panel_backdrop(ctx, rect, s);
        let narrow = layout.width < 1000.0;
        // Glowing spectrum mark + brand wordmark.
        let mark = 22.0 * s;
        let mark_rect = [x + 14.0 * s, y + (h - mark) * 0.5, mark, mark];
        ctx.ui
            .rounded_shadow(mark_rect, 8.0 * s, 6.0 * s, 1.5, [0.30, 0.64, 1.0, 0.42]);
        ctx.ui.rounded_rect_gradient(
            mark_rect,
            8.0 * s,
            [0.58, 0.88, 1.0, 1.0],
            [0.24, 0.36, 0.98, 1.0],
        );
        ctx.ui.rounded_outline_gradient(
            mark_rect,
            8.0 * s,
            1.0,
            [0.95, 0.99, 1.0, 0.85],
            [0.44, 0.70, 1.0, 0.35],
        );
        let triangle = 4.4 * s;
        let mc = [mark_rect[0] + mark * 0.5, mark_rect[1] + mark * 0.5];
        ctx.ui.triangle(
            [mc[0] - triangle * 0.72, mc[1] + triangle * 0.85],
            [mc[0] + triangle, mc[1]],
            [mc[0] - triangle * 0.72, mc[1] - triangle * 0.85],
            [1.0, 1.0, 1.0, 0.96],
        );
        let brand_px = 15.0 * s;
        ctx.draw_text(
            x + 42.0 * s,
            y + (h - brand_px * 1.25) * 0.5 - 1.0 * s,
            brand_px,
            [0.98, 0.99, 1.0, 1.0],
            "TRIT",
        );
        if !narrow {
            let brand_w = ctx.measure("TRIT", brand_px);
            ctx.draw_text_clipped(
                x + 42.0 * s + brand_w + 6.0 * s,
                y + (h - 9.5 * s * 1.25) * 0.5 + 1.5 * s,
                9.5 * s,
                [0.68, 0.78, 0.94, 1.0],
                if has_font { "3D 引擎" } else { "3D ENGINE" },
                rect,
            );
        }

        let modes_x = x + if narrow { 98.0 } else { 132.0 } * s;
        let mode_w = 46.0 * s;
        let mode_h = (26.0 * s).max(22.0);
        let my = y + (h - mode_h) * 0.5;
        if ctx.button(
            0x10,
            [modes_x, my, mode_w, mode_h],
            EditorMode::Edit.label(has_font),
            self.mode == EditorMode::Edit,
            11.5 * s,
        ) {
            self.set_mode(EditorMode::Edit);
        }
        if ctx.button(
            0x11,
            [modes_x + mode_w + 3.0 * s, my, mode_w, mode_h],
            EditorMode::Showcase.label(has_font),
            self.mode == EditorMode::Showcase,
            11.5 * s,
        ) {
            self.set_mode(EditorMode::Showcase);
        }
        if ctx.button(
            0x12,
            [modes_x + 2.0 * (mode_w + 3.0 * s), my, mode_w, mode_h],
            EditorMode::Exhibit.label(has_font),
            self.mode == EditorMode::Exhibit,
            11.5 * s,
        ) {
            self.set_mode(EditorMode::Exhibit);
        }

        // Search field: frosted capsule with a drawn magnifier icon.
        let sr = search_box_rect(layout);
        let sr_radius = PaintCtx::capsule(sr);
        let search_hover = rect_contains(sr, ctx.pointer);
        if self.search_focused {
            ctx.ui
                .rounded_shadow(sr, sr_radius, 7.0, 1.5, [0.26, 0.62, 1.0, 0.32]);
        }
        ctx.ui.rounded_rect_gradient(
            sr,
            sr_radius,
            if self.search_focused {
                [0.05, 0.09, 0.19, 0.62]
            } else {
                [0.03, 0.05, 0.12, 0.52]
            },
            if self.search_focused {
                [0.03, 0.06, 0.14, 0.54]
            } else {
                [0.02, 0.03, 0.09, 0.44]
            },
        );
        ctx.ui.rounded_outline_gradient(
            sr,
            sr_radius,
            1.1,
            if self.search_focused {
                [0.62, 0.88, 1.0, 0.92]
            } else if search_hover {
                [1.0, 1.0, 1.0, 0.62]
            } else {
                [1.0, 1.0, 1.0, 0.34]
            },
            if self.search_focused {
                [0.28, 0.58, 1.0, 0.48]
            } else {
                [1.0, 1.0, 1.0, 0.10]
            },
        );
        let icon_c = [sr[0] + 14.0 * s, sr[1] + sr[3] * 0.5 - 1.0 * s];
        let icon_r = 4.6 * s;
        ctx.ui.circle(
            icon_c,
            icon_r + 1.1 * s,
            if self.search_focused {
                [0.36, 0.72, 1.0, 0.35]
            } else {
                [0.66, 0.78, 0.96, 0.42]
            },
        );
        ctx.ui.circle(
            icon_c,
            icon_r,
            if self.search_focused {
                [0.36, 0.72, 1.0, 0.95]
            } else {
                [0.66, 0.78, 0.96, 0.85]
            },
        );
        ctx.ui
            .circle(icon_c, icon_r - 1.3 * s, [0.035, 0.06, 0.13, 1.0]);
        let handle = [
            icon_c[0] + icon_r * 0.72,
            icon_c[1] + icon_r * 0.72,
            icon_c[0] + icon_r * 1.45 + 1.2 * s,
            icon_c[1] + icon_r * 1.45 + 1.2 * s,
        ];
        ctx.ui.rounded_rect(
            [
                handle[0],
                handle[1],
                (handle[2] - handle[0]).max(1.5 * s),
                (handle[3] - handle[1]).max(1.5 * s),
            ],
            1.2 * s,
            if self.search_focused {
                [0.52, 0.82, 1.0, 0.95]
            } else {
                [0.72, 0.82, 0.97, 0.80]
            },
        );
        let text_x = sr[0] + 26.0 * s;
        let text_px = 12.0 * s;
        let text_y = sr[1] + (sr[3] - text_px * 1.25) * 0.5;
        if self.search_query.is_empty() {
            ctx.draw_text_clipped(
                text_x,
                text_y,
                text_px,
                [0.70, 0.78, 0.92, 1.0],
                if has_font {
                    "搜索物资、角色、模型、动作、贴图、展台…"
                } else {
                    "SEARCH ASSETS, ACTORS, MODELS..."
                },
                sr,
            );
        } else {
            ctx.draw_text_clipped(text_x, text_y, text_px, TEXT, &self.search_query, sr);
            if self.search_focused && (self.time_s * 2.0).fract() < 0.55 {
                let tw = ctx.measure(&self.search_query, text_px);
                let cx = (text_x + tw + 2.0 * s).min(sr[0] + sr[2] - 34.0 * s);
                ctx.ui.rounded_rect(
                    [cx, sr[1] + 7.0 * s, 1.8 * s, sr[3] - 14.0 * s],
                    0.9 * s,
                    ACCENT,
                );
            }
        }
        if !self.search_query.is_empty() {
            let clear_rect = [
                sr[0] + sr[2] - 26.0 * s,
                sr[1] + 4.0 * s,
                18.0 * s,
                sr[3] - 8.0 * s,
            ];
            let clear_hover = rect_contains(clear_rect, ctx.pointer);
            let clear_clicked = ctx.try_press(0x13, clear_hover);
            if clear_hover {
                ctx.ui.rounded_rect(
                    clear_rect,
                    PaintCtx::capsule(clear_rect),
                    [1.0, 1.0, 1.0, 0.18],
                );
            }
            let cw = ctx.measure("×", 12.0 * s);
            ctx.draw_text(
                clear_rect[0] + (clear_rect[2] - cw) * 0.5,
                clear_rect[1] + (clear_rect[3] - 12.0 * s * 1.25) * 0.5,
                12.0 * s,
                if clear_hover { TEXT } else { TEXT_DIM },
                "×",
            );
            if clear_clicked {
                self.search_query.clear();
                self.search_focused = true;
                self.sidebar_scroll = 0.0;
            }
        }

        let low_w = 58.0 * s;
        let low_rect = [x + w - 8.0 * s - low_w, my, low_w, mode_h];
        let reduce = self.accessibility.reduce_motion;
        if ctx.button(
            0x14,
            low_rect,
            if has_font { "低动效" } else { "REDUCE" },
            reduce,
            10.5 * s,
        ) {
            self.accessibility.reduce_motion = !reduce;
            self.changed_events += 1;
            self.status = if self.accessibility.reduce_motion {
                "低动效已开启 · 动效立即跳到终值且停止循环".to_owned()
            } else {
                "低动效已关闭 · 动效恢复弹簧/曲线过渡".to_owned()
            };
        }
    }

    fn paint_sidebar(
        &mut self,
        ctx: &mut PaintCtx<'_>,
        layout: &StageLayout,
        images: &mut Vec<UiImage>,
    ) {
        let s = layout.scale;
        let has_font = ctx.has_font;
        let panel = layout.left;
        Self::paint_panel_backdrop(ctx, panel, s);
        let [px, py, pw, _ph] = panel;
        let pad = 14.0 * s;
        let ix = px + pad;
        let iw = pw - 2.0 * pad;
        let mut hy = py + pad;
        // Accent dot + section title.
        ctx.ui.circle([ix + 4.0 * s, hy + 8.5 * s], 3.2 * s, ACCENT);
        ctx.ui.circle(
            [ix + 4.0 * s, hy + 8.5 * s],
            6.2 * s,
            [ACCENT[0], ACCENT[1], ACCENT[2], 0.22],
        );
        ctx.draw_text(
            ix + 14.0 * s,
            hy,
            13.0 * s,
            [0.98, 0.99, 1.0, 1.0],
            if has_font { "物资 Assets" } else { "ASSETS" },
        );
        let scan_w = 58.0 * s;
        let scan_rect = [ix + iw - scan_w, hy - 4.0 * s, scan_w, 22.0 * s];
        if ctx.button(
            0x1F,
            scan_rect,
            if has_font { "扫描模型" } else { "SCAN" },
            false,
            9.5 * s,
        ) {
            let (added, error) = self.scan_model_files();
            let total = self.model_count();
            self.status = match error {
                Some(err) => format!("模型扫描: {err}"),
                None => format!("模型扫描完成 · 新增 {added} 个 · 共 {total} 个模型"),
            };
        }
        let shown = self
            .catalog
            .iter()
            .filter(|item| Self::item_matches_query(item, &self.search_query))
            .count();
        let count_text = if self.search_query.trim().is_empty() {
            format!("{shown}")
        } else {
            format!("{shown}/{}", self.catalog.len())
        };
        let count_w = ctx.measure(&count_text, 10.0 * s);
        ctx.draw_text(
            scan_rect[0] - count_w - 7.0 * s,
            hy + 2.5 * s,
            10.0 * s,
            [0.68, 0.77, 0.92, 1.0],
            &count_text,
        );
        hy += 22.0 * s;
        ctx.ui.rounded_rect_gradient(
            [ix, hy, iw, 1.0],
            0.5,
            [1.0, 1.0, 1.0, 0.18],
            [1.0, 1.0, 1.0, 0.02],
        );

        let list_rect = sidebar_list_rect(layout);
        let rows = self.sidebar_rows();
        let compact = layout.width < 1000.0;
        let header_h = (21.0 * s).max(18.0);
        let item_h = (42.0 * s).max(36.0);
        let total_h: f32 = rows
            .iter()
            .map(|row| match row {
                SidebarRow::Header(_) => header_h,
                SidebarRow::Item(_) => item_h,
            })
            .sum();
        let max_scroll = (total_h - list_rect[3]).max(0.0);
        if ctx.wheel != 0.0 && rect_contains(panel, ctx.pointer) {
            self.sidebar_scroll =
                (self.sidebar_scroll - ctx.wheel * 2.0 * s).clamp(0.0, max_scroll);
        }
        let scroll = self.sidebar_scroll.clamp(0.0, max_scroll);

        ctx.ui.push_clip(list_rect);
        let mut row_y = list_rect[1] - scroll;
        let mut clicked_item: Option<String> = None;
        if rows.is_empty() {
            ctx.draw_text_clipped(
                list_rect[0],
                list_rect[1] + 4.0 * s,
                11.0 * s,
                EDITOR_DIM,
                if has_font {
                    "没有匹配的物资 · 试试 crystal / 动作 / 展台"
                } else {
                    "NO MATCH · TRY CRYSTAL / ACTION / STAGE"
                },
                list_rect,
            );
        }
        for (row_index, row) in rows.iter().enumerate() {
            match row {
                SidebarRow::Header(category) => {
                    if row_y + header_h > list_rect[1] && row_y < list_rect[1] + list_rect[3] {
                        ctx.ui.rounded_rect(
                            [list_rect[0] + 1.0 * s, row_y + 5.0 * s, 2.4 * s, 10.0 * s],
                            1.2 * s,
                            [ACCENT[0], ACCENT[1], ACCENT[2], 0.85],
                        );
                        ctx.draw_text(
                            list_rect[0] + 8.0 * s,
                            row_y + 3.5 * s,
                            10.0 * s,
                            [0.62, 0.86, 1.0, 1.0],
                            if has_font {
                                category.label_cn()
                            } else {
                                category.label_en()
                            },
                        );
                    }
                    row_y += header_h;
                }
                SidebarRow::Item(item) => {
                    let row_fully_inside =
                        row_y + (item_h - 4.0 * s) <= list_rect[1] + list_rect[3] + 0.5;
                    if row_fully_inside
                        && row_y + item_h > list_rect[1]
                        && row_y < list_rect[1] + list_rect[3]
                    {
                        let row_rect = [list_rect[0], row_y, list_rect[2], item_h - 4.0 * s];
                        let row_radius = 12.0 * s;
                        let selected = self.selected_asset.as_deref() == Some(item.id.as_str());
                        let hovered = rect_contains(row_rect, ctx.pointer);
                        if ctx.try_press(0x200 + row_index as u32, hovered) {
                            clicked_item = Some(item.id.clone());
                        }
                        if selected {
                            ctx.ui.rounded_shadow(
                                row_rect,
                                row_radius,
                                6.0 * s,
                                1.5,
                                [0.22, 0.58, 1.0, 0.30],
                            );
                            ctx.ui.rounded_rect_gradient(
                                row_rect,
                                row_radius,
                                [0.045, 0.26, 1.0, 0.66],
                                [0.008, 0.085, 0.74, 0.46],
                            );
                            ctx.ui.rounded_outline_gradient(
                                row_rect,
                                row_radius,
                                1.1,
                                [0.84, 0.96, 1.0, 0.86],
                                [0.30, 0.60, 1.0, 0.36],
                            );
                        } else if hovered {
                            ctx.ui.rounded_rect_gradient(
                                row_rect,
                                row_radius,
                                [1.0, 1.0, 1.0, 0.15],
                                [1.0, 1.0, 1.0, 0.05],
                            );
                            ctx.ui.rounded_outline_gradient(
                                row_rect,
                                row_radius,
                                1.0,
                                [1.0, 1.0, 1.0, 0.38],
                                [1.0, 1.0, 1.0, 0.10],
                            );
                        }
                        let side = 28.0 * s;
                        let icon = [
                            row_rect[0] + 5.0 * s,
                            row_rect[1] + (row_rect[3] - side) * 0.5,
                            side,
                            side,
                        ];
                        let icon_r = 8.0 * s;
                        match &item.kind {
                            AssetKind::ActorTemplate { asset, .. }
                            | AssetKind::Appearance { asset } => {
                                let color = material_color(*asset);
                                ctx.ui.rounded_shadow(
                                    icon,
                                    icon_r,
                                    4.0 * s,
                                    1.0,
                                    [0.0, 0.0, 0.0, 0.32],
                                );
                                ctx.ui.rounded_rect_gradient(
                                    icon,
                                    icon_r,
                                    [
                                        (color[0] * 1.25 + 0.10).min(1.0),
                                        (color[1] * 1.25 + 0.10).min(1.0),
                                        (color[2] * 1.25 + 0.10).min(1.0),
                                        color[3],
                                    ],
                                    [color[0] * 0.68, color[1] * 0.68, color[2] * 0.68, color[3]],
                                );
                                // Glassy top highlight and rim.
                                ctx.ui.rounded_rect_gradient(
                                    [
                                        icon[0] + 3.0 * s,
                                        icon[1] + 1.6 * s,
                                        icon[2] - 6.0 * s,
                                        icon[3] * 0.42,
                                    ],
                                    icon_r * 0.55,
                                    [1.0, 1.0, 1.0, 0.42],
                                    [1.0, 1.0, 1.0, 0.0],
                                );
                                ctx.ui.rounded_outline_gradient(
                                    icon,
                                    icon_r,
                                    1.0,
                                    [1.0, 1.0, 1.0, 0.68],
                                    [1.0, 1.0, 1.0, 0.16],
                                );
                            }
                            AssetKind::Model { stats, .. } => {
                                ctx.ui.rounded_rect_gradient(
                                    icon,
                                    icon_r,
                                    [0.06, 0.09, 0.16, 0.72],
                                    [0.02, 0.03, 0.07, 0.62],
                                );
                                ctx.ui.rounded_outline_gradient(
                                    icon,
                                    icon_r,
                                    1.0,
                                    [1.0, 1.0, 1.0, 0.46],
                                    [1.0, 1.0, 1.0, 0.12],
                                );
                                let c = 3.4 * s;
                                let cube = [
                                    [icon[0] + 14.0 * s, icon[1] + 5.0 * s],
                                    [icon[0] + 20.0 * s, icon[1] + 8.5 * s],
                                    [icon[0] + 20.0 * s, icon[1] + 17.0 * s],
                                    [icon[0] + 14.0 * s, icon[1] + 21.0 * s],
                                    [icon[0] + 8.0 * s, icon[1] + 17.0 * s],
                                    [icon[0] + 8.0 * s, icon[1] + 8.5 * s],
                                ];
                                let tint = if stats.skinned {
                                    [0.46, 0.82, 1.0, 0.95]
                                } else {
                                    [0.82, 0.87, 0.96, 0.86]
                                };
                                for point in cube {
                                    ctx.ui.circle(point, c * 0.72, tint);
                                }
                                ctx.ui.circle(
                                    [icon[0] + 14.0 * s, icon[1] + 13.0 * s],
                                    2.2 * s,
                                    [1.0, 1.0, 1.0, 0.96],
                                );
                            }
                            AssetKind::Action(preset) => {
                                ctx.ui.rounded_rect_gradient(
                                    icon,
                                    icon_r,
                                    [0.06, 0.09, 0.16, 0.72],
                                    [0.02, 0.03, 0.07, 0.62],
                                );
                                ctx.ui.rounded_outline_gradient(
                                    icon,
                                    icon_r,
                                    1.0,
                                    [1.0, 1.0, 1.0, 0.46],
                                    [1.0, 1.0, 1.0, 0.12],
                                );
                                let baseline = icon[1] + icon[3] - 5.0 * s;
                                let span = (icon[3] - 10.0 * s).max(4.0 * s);
                                for bar in 0..5 {
                                    let t = bar as f32 / 4.0;
                                    let v = sample_motion(*preset, t).clamp(0.0, 1.25) / 1.25;
                                    let bh = (v * span).max(2.0 * s);
                                    let bx = icon[0]
                                        + 5.0 * s
                                        + bar as f32 * ((icon[2] - 10.0 * s) / 4.4);
                                    ctx.ui.rounded_rect_gradient(
                                        [bx, baseline - bh, 2.6 * s, bh],
                                        1.3 * s,
                                        [0.62, 0.90, 1.0, 0.98],
                                        [0.26, 0.58, 1.0, 0.92],
                                    );
                                }
                            }
                            AssetKind::Texture { asset_id, .. } => {
                                ctx.ui.rounded_rect_gradient(
                                    icon,
                                    icon_r,
                                    [0.06, 0.09, 0.16, 0.72],
                                    [0.02, 0.03, 0.07, 0.62],
                                );
                                if let Some(thumb) = self.assets.thumbnail(asset_id) {
                                    images.push(UiImage {
                                        rect_px: icon,
                                        corner_radius_px: icon_r,
                                        width: thumb.width,
                                        height: thumb.height,
                                        rgba8: thumb.pixels.clone(),
                                    });
                                }
                                ctx.ui.rounded_outline_gradient(
                                    icon,
                                    icon_r,
                                    1.0,
                                    [1.0, 1.0, 1.0, 0.52],
                                    [1.0, 1.0, 1.0, 0.14],
                                );
                            }
                            AssetKind::Stage(_) => {
                                ctx.ui.rounded_rect_gradient(
                                    icon,
                                    icon_r,
                                    [0.07, 0.10, 0.18, 0.78],
                                    [0.02, 0.04, 0.09, 0.62],
                                );
                                ctx.ui.rounded_outline_gradient(
                                    icon,
                                    icon_r,
                                    1.0,
                                    [1.0, 1.0, 1.0, 0.46],
                                    [1.0, 1.0, 1.0, 0.12],
                                );
                                let orbs = [
                                    (icon[0] + 10.0 * s, icon[1] + 9.5 * s, [0.42, 0.76, 1.0]),
                                    (icon[0] + 19.0 * s, icon[1] + 13.0 * s, [1.0, 0.76, 0.36]),
                                    (icon[0] + 12.0 * s, icon[1] + 19.5 * s, [0.56, 0.94, 0.70]),
                                ];
                                for (ox, oy, color) in orbs {
                                    ctx.ui.circle(
                                        [ox, oy],
                                        4.6 * s,
                                        [color[0], color[1], color[2], 0.24],
                                    );
                                    ctx.ui.circle_gradient(
                                        [ox, oy],
                                        2.9 * s,
                                        [
                                            (color[0] + 0.25).min(1.0),
                                            (color[1] + 0.25).min(1.0),
                                            (color[2] + 0.25).min(1.0),
                                            1.0,
                                        ],
                                        [color[0], color[1], color[2], 1.0],
                                    );
                                }
                            }
                        }
                        let text_x = icon[0] + side + 7.0 * s;
                        let text_w = (row_rect[0] + row_rect[2] - text_x - 4.0 * s).max(8.0 * s);
                        let clip = [text_x, row_rect[1], text_w, row_rect[3]];
                        let name_px = (12.0 * s).max(10.5);
                        let sub_px = (9.5 * s).max(9.0);
                        let name_text =
                            crate::studio_ui::ellipsize(ctx, &item.name_cn, name_px, text_w);
                        let sub_raw = if compact {
                            item.subtitle_cn
                                .split(" · ")
                                .next()
                                .unwrap_or(item.subtitle_cn.as_str())
                        } else {
                            item.subtitle_cn.as_str()
                        };
                        let sub_text = crate::studio_ui::ellipsize(ctx, sub_raw, sub_px, text_w);
                        ctx.ui.push_clip(clip);
                        ctx.draw_text(
                            text_x,
                            row_rect[1] + 3.5 * s,
                            name_px,
                            if selected {
                                [1.0, 1.0, 1.0, 1.0]
                            } else {
                                [0.93, 0.95, 1.0, 1.0]
                            },
                            &name_text,
                        );
                        ctx.draw_text(
                            text_x,
                            row_rect[1] + 21.0 * s,
                            sub_px,
                            if selected {
                                [0.86, 0.93, 1.0, 1.0]
                            } else {
                                [0.70, 0.77, 0.90, 1.0]
                            },
                            &sub_text,
                        );
                        ctx.ui.pop_clip();
                    }
                    row_y += item_h;
                }
            }
        }
        ctx.ui.pop_clip();
        if max_scroll > 0.0 {
            let fade_h = 24.0 * s;
            let fade = [
                list_rect[0],
                list_rect[1] + list_rect[3] - fade_h,
                list_rect[2] - 6.0 * s,
                fade_h,
            ];
            ctx.ui.rounded_rect_gradient(
                fade,
                4.0 * s,
                [0.010, 0.016, 0.040, 0.0],
                [0.006, 0.010, 0.026, 0.70],
            );
        }

        if total_h > list_rect[3] && max_scroll > 0.0 {
            let track_x = list_rect[0] + list_rect[2] - 2.5 * s;
            let track = [
                track_x,
                list_rect[1] + 2.0 * s,
                3.0 * s,
                list_rect[3] - 4.0 * s,
            ];
            ctx.ui.rounded_rect(track, 1.5 * s, [1.0, 1.0, 1.0, 0.10]);
            let frac = list_rect[3] / total_h;
            let thumb_h = (list_rect[3] * frac).max(20.0 * s);
            let ty =
                list_rect[1] + 2.0 * s + (list_rect[3] - 4.0 * s - thumb_h) * (scroll / max_scroll);
            ctx.ui.rounded_rect_gradient(
                [track_x, ty, 3.0 * s, thumb_h],
                1.5 * s,
                [1.0, 1.0, 1.0, 0.58],
                [0.72, 0.84, 1.0, 0.34],
            );
        }
        if let Some(id) = clicked_item {
            self.activate_item(&id);
        }
    }

    fn paint_actor_card(&mut self, ctx: &mut PaintCtx<'_>, layout: &StageLayout) {
        let base_s = layout.scale;
        let has_font = ctx.has_font;
        let panel = layout.right;
        Self::paint_panel_backdrop(ctx, panel, base_s);
        let [px, py, pw, ph] = panel;
        // Shrink the whole card uniformly when the glass card is shorter than
        // its content budget (wide-short windows), keeping footer buttons and
        // text inside the rounded glass instead of spilling past the bottom.
        let compact = ph < 360.0;
        let avail = (ph - 24.0 * base_s).max(1.0);
        let fit = (avail / (329.0 * base_s)).clamp(0.78, 1.0);
        let s = base_s * fit;
        let pad = 12.0 * s;
        let ix = px + pad;
        let iw = pw - 2.0 * pad;
        let bottom = py + ph - pad;
        let mut cy = py + pad;
        let Some(actor_idx) = self
            .selected_actor
            .and_then(|id| self.actors.iter().position(|actor| actor.id == id))
        else {
            ctx.draw_text(
                ix,
                cy,
                12.0 * s,
                EDITOR_ACCENT,
                if has_font {
                    "角色 Character"
                } else {
                    "CHARACTER"
                },
            );
            cy += 20.0 * s;
            let hint = if has_font {
                "点击 3D 画面里的角色即可聚焦编辑；左侧点角色/贴图一步放入场景。"
            } else {
                "CLICK A 3D ACTOR TO FOCUS IT"
            };
            for line in wrap_text(ctx, hint, 11.0 * s, iw, 3) {
                ctx.draw_text_clipped(ix, cy, 11.0 * s, EDITOR_DIM, &line, panel);
                cy += 17.0 * s;
            }
            return;
        };
        let name = self.actors[actor_idx].name.clone();
        let asset = self.actors[actor_idx].asset;
        let ambient = self.actors[actor_idx].ambient;
        let look = self.actors[actor_idx].look;
        let uses_model = self.actors[actor_idx].uses_model;
        let imported_model = self.actors[actor_idx].imported_model;
        ctx.ui
            .rounded_rect([ix, cy + 1.0 * s, 2.6 * s, 11.0 * s], 1.3 * s, ACCENT);
        ctx.draw_text(
            ix + 8.0 * s,
            cy,
            10.2 * s,
            [0.70, 0.90, 1.0, 1.0],
            if has_font {
                if ambient {
                    "背景氛围 · Scene"
                } else {
                    "角色编辑 · Character"
                }
            } else {
                "CHARACTER EDIT"
            },
        );
        cy += 16.0 * s;
        ctx.draw_text_clipped(
            ix,
            cy,
            16.0 * s,
            [0.99, 0.995, 1.0, 1.0],
            &name,
            [ix, cy, iw, 21.0 * s],
        );
        cy += 22.0 * s;
        let kind_label = if ambient {
            "背景氛围"
        } else if imported_model.is_some() {
            "导入模型"
        } else if uses_model {
            "3D 角色"
        } else {
            "3D 道具"
        };
        let look_label = look.map(material_name).unwrap_or("贴图材质");
        ctx.draw_text_clipped(
            ix,
            cy,
            10.0 * s,
            [0.76, 0.83, 0.95, 1.0],
            &format!("{kind_label} · 外观 {look_label} #{asset}"),
            [ix, cy, iw, 14.0 * s],
        );
        cy += 16.0 * s;
        ctx.ui.rounded_rect_gradient(
            [ix, cy, iw, 1.0],
            0.5,
            [1.0, 1.0, 1.0, 0.18],
            [1.0, 1.0, 1.0, 0.02],
        );
        cy += 8.0 * s;

        let row_h = (26.0 * s).max(23.0);
        let mut pos_x = self.actors[actor_idx].position_mm[0];
        if ctx.slider_row(
            0x300,
            [ix, cy, iw, row_h],
            if has_font { "位置 X" } else { "POS X" },
            &mut pos_x,
            -6000.0,
            6000.0,
            ValueFormat::Mm,
            s,
        ) {
            self.actors[actor_idx].position_mm[0] = pos_x;
            self.changed_events += 1;
        }
        cy += row_h;
        let mut pos_y = self.actors[actor_idx].position_mm[1];
        if ctx.slider_row(
            0x301,
            [ix, cy, iw, row_h],
            if has_font { "高度 Y" } else { "POS Y" },
            &mut pos_y,
            400.0,
            3600.0,
            ValueFormat::Mm,
            s,
        ) {
            self.actors[actor_idx].position_mm[1] = pos_y;
            self.changed_events += 1;
        }
        cy += row_h;
        let mut scale = self.actors[actor_idx].scale;
        if ctx.slider_row(
            0x302,
            [ix, cy, iw, row_h],
            if has_font { "缩放 Size" } else { "SCALE" },
            &mut scale,
            0.1,
            6.0,
            ValueFormat::Float2,
            s,
        ) {
            self.actors[actor_idx].scale = scale;
            self.changed_events += 1;
        }
        cy += row_h;
        let mut yaw = self.actors[actor_idx].yaw_deg;
        if ctx.slider_row(
            0x303,
            [ix, cy, iw, row_h],
            if has_font { "朝向 Yaw" } else { "YAW" },
            &mut yaw,
            -180.0,
            180.0,
            ValueFormat::Degree,
            s,
        ) {
            self.actors[actor_idx].yaw_deg = yaw;
            self.changed_events += 1;
        }
        cy += row_h + 6.0 * s;

        // Appearance swatches: one click recolors the focused actor.
        ctx.draw_text(
            ix,
            cy,
            10.0 * s,
            EDITOR_DIM,
            if has_font {
                "外观 Appearance"
            } else {
                "APPEARANCE"
            },
        );
        cy += 15.0 * s;
        let gap = 3.0 * s;
        let side = ((iw - 7.0 * gap) / 8.0).max(10.0 * s);
        let mut current_look = look;
        for (index, swatch_asset) in APPEARANCE_ASSETS.into_iter().enumerate() {
            let rect = [ix + index as f32 * (side + gap), cy, side, side];
            let hovered = rect_contains(rect, ctx.pointer);
            if ctx.try_press(0x320 + index as u32, hovered) {
                current_look = Some(swatch_asset);
                let resolved =
                    resolve_actor_asset(swatch_asset, imported_model, &self.imported_models);
                let actor = &mut self.actors[actor_idx];
                actor.look = Some(swatch_asset);
                actor.asset = resolved;
                actor.uses_model =
                    imported_model.is_some() || APPEARANCE_ASSETS.contains(&swatch_asset);
                self.changed_events += 1;
                self.status = format!("已切换外观 {}", material_name(swatch_asset));
            }
            let color = material_color(swatch_asset);
            let radius = 8.5 * s;
            let active = current_look == Some(swatch_asset);
            if active || hovered {
                ctx.ui.rounded_shadow(
                    rect,
                    radius,
                    5.0 * s,
                    1.2,
                    if active {
                        [0.30, 0.66, 1.0, 0.45]
                    } else {
                        [0.0, 0.0, 0.0, 0.30]
                    },
                );
            }
            ctx.ui.rounded_rect_gradient(
                rect,
                radius,
                [
                    (color[0] * 1.22 + 0.12).min(1.0),
                    (color[1] * 1.22 + 0.12).min(1.0),
                    (color[2] * 1.22 + 0.12).min(1.0),
                    1.0,
                ],
                [color[0] * 0.66, color[1] * 0.66, color[2] * 0.66, 1.0],
            );
            ctx.ui.rounded_rect_gradient(
                [
                    rect[0] + 3.0 * s,
                    rect[1] + 1.6 * s,
                    (rect[2] - 6.0 * s).max(1.0),
                    (rect[3] * 0.40).max(1.0),
                ],
                radius * 0.5,
                [1.0, 1.0, 1.0, 0.42],
                [1.0, 1.0, 1.0, 0.0],
            );
            ctx.ui.rounded_outline_gradient(
                rect,
                radius,
                if active { 1.6 * s } else { 1.0 },
                if active {
                    [1.0, 1.0, 1.0, 0.95]
                } else if hovered {
                    [1.0, 1.0, 1.0, 0.72]
                } else {
                    [1.0, 1.0, 1.0, 0.34]
                },
                if active {
                    [0.72, 0.88, 1.0, 0.65]
                } else {
                    [1.0, 1.0, 1.0, 0.10]
                },
            );
            if active {
                let cc = [rect[0] + side * 0.5, rect[1] + side * 0.5];
                ctx.ui.circle(cc, 6.6 * s, [1.0, 1.0, 1.0, 0.95]);
                ctx.ui.circle_gradient(
                    cc,
                    4.6 * s,
                    [0.22, 0.62, 1.0, 1.0],
                    [0.12, 0.42, 0.92, 1.0],
                );
            }
        }
        cy += side + 8.0 * s;

        // Action binding.
        let action_preset = self.actors[actor_idx].action.as_ref().map(|d| d.preset());
        let action_loop = self.actors[actor_idx]
            .action
            .as_ref()
            .is_some_and(|d| d.loop_enabled());
        ctx.draw_text(
            ix,
            cy,
            10.0 * s,
            EDITOR_DIM,
            if has_font { "动作 Action" } else { "ACTION" },
        );
        if let Some(preset) = action_preset {
            let label = format!("{} {}", motion_label(preset, has_font), preset.label());
            let lw = ctx.measure(&label, 10.0 * s);
            ctx.draw_text(ix + iw - lw, cy, 10.0 * s, EDITOR_ACCENT, &label);
        } else {
            let hint = if has_font {
                "点击左侧动作一步绑定"
            } else {
                "PICK ACTION"
            };
            let lw = ctx.measure(hint, 9.5 * s);
            ctx.draw_text(ix + iw - lw, cy, 9.5 * s, EDITOR_DIM, hint);
        }
        cy += 15.0 * s;
        let btn_h = (23.0 * s).max(19.0);
        let bgap = 4.0 * s;
        let replay_w = (iw - 2.0 * bgap) * 0.40;
        let loop_w = (iw - 2.0 * bgap) * 0.30;
        let clear_w = iw - 2.0 * bgap - replay_w - loop_w;
        if ctx.button(
            0x340,
            [ix, cy, replay_w, btn_h],
            if has_font { "重播" } else { "PLAY" },
            false,
            10.5 * s,
        ) && let Some(actor) = self.actors.get_mut(actor_idx)
            && let Some(demo) = actor.action.as_mut()
        {
            demo.trigger();
            self.status = format!("重播 {} 动作", actor.name);
        }
        if ctx.button(
            0x341,
            [ix + replay_w + bgap, cy, loop_w, btn_h],
            if has_font { "循环" } else { "LOOP" },
            action_loop,
            10.5 * s,
        ) && let Some(actor) = self.actors.get_mut(actor_idx)
            && let Some(demo) = actor.action.as_mut()
        {
            demo.set_loop(!action_loop);
        }
        if ctx.button(
            0x342,
            [ix + replay_w + loop_w + 2.0 * bgap, cy, clear_w, btn_h],
            if has_font { "清除" } else { "CLEAR" },
            false,
            10.5 * s,
        ) {
            self.actors[actor_idx].action = None;
            self.changed_events += 1;
            self.status = "已清除角色动作".to_owned();
        }
        cy += btn_h
            + if self.inline_animation_controls {
                7.0 * s
            } else {
                4.0 * s
            };

        // Model + skeletal animation playback (global GPU skin clock).
        // Compact windows skip this secondary block so the footer buttons
        // never collide with the content above.
        if compact {
            // kept free: the bottom sequencer panel owns animation playback
        } else if let Some(stats) = self.actor_model_stats(actor_idx) {
            let animated = stats.skinned && stats.duration_s > 0.0;
            ctx.draw_text(
                ix,
                cy,
                10.0 * s,
                EDITOR_DIM,
                if has_font {
                    if animated {
                        "骨骼动画 Skeletal"
                    } else {
                        "模型 Model"
                    }
                } else if animated {
                    "SKELETAL ANIMATION"
                } else {
                    "MODEL"
                },
            );
            cy += if self.inline_animation_controls {
                14.0 * s
            } else {
                12.0 * s
            };
            if animated {
                let clip_name = stats
                    .clips
                    .first()
                    .map(|(name, _)| name.as_str())
                    .unwrap_or("clip0");
                let info = format!(
                    "{} · {:.2}s · {} 关节 · {} 顶点",
                    clip_name, stats.duration_s, stats.joints, stats.vertices
                );
                ctx.draw_text_clipped(
                    ix,
                    cy,
                    9.0 * s,
                    EDITOR_ACCENT,
                    &info,
                    [ix, cy, iw, 12.0 * s],
                );
                cy += if self.inline_animation_controls {
                    13.0 * s
                } else {
                    11.0 * s
                };
                if self.inline_animation_controls {
                    let ah = 21.0 * s;
                    let agap = 3.0 * s;
                    let play_w = (iw - 3.0 * agap) * 0.34;
                    let sp_w = (iw - 3.0 * agap - play_w) / 3.0;
                    let playing = self.anim_playing;
                    let play_label = if has_font {
                        if playing { "暂停" } else { "播放" }
                    } else if playing {
                        "PAUSE"
                    } else {
                        "PLAY"
                    };
                    if ctx.button(0x360, [ix, cy, play_w, ah], play_label, playing, 9.8 * s) {
                        self.toggle_animation_play();
                    }
                    let speed_now = self.anim_speed;
                    for (index, speed) in [0.5_f32, 1.0, 2.0].into_iter().enumerate() {
                        let bx = ix + play_w + agap + index as f32 * (sp_w + agap);
                        let label = format!("{speed:.1}x");
                        if ctx.button(
                            0x361 + index as u32,
                            [bx, cy, sp_w, ah],
                            &label,
                            (speed_now - speed).abs() < 0.01,
                            9.8 * s,
                        ) {
                            self.set_animation_speed(speed);
                        }
                    }
                    cy += ah + 4.0 * s;
                    let mut progress = self.animation_progress(stats.duration_s);
                    if ctx.slider_row(
                        0x370,
                        [ix, cy, iw, 25.0 * s],
                        if has_font {
                            "动画轴 Anim"
                        } else {
                            "ANIM TIMELINE"
                        },
                        &mut progress,
                        0.0,
                        1.0,
                        ValueFormat::Percent,
                        s,
                    ) {
                        self.scrub_animation(progress, stats.duration_s);
                    }
                    cy += 25.0 * s;
                    let current = self
                        .anim_scrub
                        .map(|p| p * stats.duration_s)
                        .unwrap_or(self.anim_time_s.rem_euclid(stats.duration_s));
                    let state_label = if self.anim_playing {
                        if has_font { "播放" } else { "PLAY" }
                    } else if has_font {
                        "暂停"
                    } else {
                        "PAUSE"
                    };
                    let readout = format!(
                        "{:.2}s / {:.2}s · {:.2}x · {}",
                        current, stats.duration_s, self.anim_speed, state_label
                    );
                    ctx.draw_text_clipped(
                        ix,
                        cy,
                        9.2 * s,
                        EDITOR_DIM,
                        &readout,
                        [ix, cy, iw, 12.0 * s],
                    );
                    cy += 15.0 * s;
                } else {
                    ctx.draw_text_clipped(
                        ix,
                        cy,
                        9.2 * s,
                        EDITOR_DIM,
                        if has_font {
                            "在底部动画组时间线编辑"
                        } else {
                            "EDIT TIMELINE BELOW"
                        },
                        [ix, cy, iw, 13.0 * s],
                    );
                    cy += if self.inline_animation_controls {
                        16.0 * s
                    } else {
                        13.0 * s
                    };
                }
            } else {
                let info = format!(
                    "静态模型 · {} 顶点 · {} 三角面 · 无骨骼动画",
                    stats.vertices, stats.triangles
                );
                ctx.draw_text_clipped(ix, cy, 9.2 * s, EDITOR_DIM, &info, [ix, cy, iw, 13.0 * s]);
                cy += if self.inline_animation_controls {
                    16.0 * s
                } else {
                    13.0 * s
                };
            }
        } else {
            ctx.draw_text(
                ix,
                cy,
                10.0 * s,
                EDITOR_DIM,
                if has_font { "模型 Model" } else { "MODEL" },
            );
            cy += if self.inline_animation_controls {
                14.0 * s
            } else {
                12.0 * s
            };
            ctx.draw_text_clipped(
                ix,
                cy,
                9.2 * s,
                EDITOR_DIM,
                if has_font {
                    "程序化方块 / 贴图道具 · 无骨骼动画"
                } else {
                    "PROCEDURAL BOX · NO SKELETON"
                },
                [ix, cy, iw, 13.0 * s],
            );
            cy += if self.inline_animation_controls {
                17.0 * s
            } else {
                13.0 * s
            };
        }

        let foot_h = if self.inline_animation_controls {
            (24.0 * s).max(19.0)
        } else {
            (22.0 * s).max(19.0)
        };
        // Keep the footer and help box inside the rounded glass card even on
        // short/narrow windows: content above is clipped to the card, the help
        // box shrinks and is hidden when there is not enough room.
        let half_w = (iw - bgap) * 0.5;
        if ctx.button(
            0x350,
            [ix, cy, half_w, foot_h],
            if has_font {
                "复制角色"
            } else {
                "DUPLICATE"
            },
            false,
            10.5 * s,
        ) {
            self.duplicate_selected_actor();
            return;
        }
        if ctx.button(
            0x351,
            [ix + half_w + bgap, cy, half_w, foot_h],
            if has_font { "删除角色" } else { "DELETE" },
            false,
            10.5 * s,
        ) {
            self.delete_selected_actor();
            return;
        }
        cy += foot_h + 8.0 * s;

        let help_top = cy + 2.0 * s;
        let help_h = (bottom - help_top - 6.0 * s).max(0.0).min(92.0 * s);
        if help_h > 44.0 * s {
            let help = [ix, help_top, iw, help_h];
            ctx.paint_inset(help, 12.0 * s);
            let px = 9.6 * s;
            let lines: &[&str] = if has_font {
                &[
                    "一步操作",
                    "· 拖动移动 · 滚轮缩放 · Q/E 旋转 · Del 删除",
                    "· 右键环绕镜头 · 中键平移画面",
                    "· Ctrl+滚轮缩放镜头 · F 聚焦 · R 复位",
                    "· 空格 播放/暂停骨骼动画",
                    "· 拖入 .glb 或点「扫描模型」导入模型",
                ]
            } else {
                &[
                    "ONE-STEP CONTROLS",
                    "RMB ORBIT / MMB PAN / CTRL+WHEEL ZOOM",
                    "F FOCUS / R RESET CAMERA / SPACE ANIMATION",
                    "DROP GLB TO IMPORT A MODEL",
                ]
            };
            let mut h_y = help_top + 5.0 * s;
            for (index, line) in lines.iter().enumerate() {
                if h_y + px > help_top + help_h {
                    break;
                }
                ctx.draw_text_clipped(
                    help[0] + 9.0 * s,
                    h_y,
                    px,
                    if index == 0 {
                        [0.70, 0.90, 1.0, 1.0]
                    } else {
                        [0.80, 0.86, 0.96, 1.0]
                    },
                    line,
                    help,
                );
                h_y += px * 1.5;
            }
        }
    }

    fn paint_hall_sidebar(
        &mut self,
        ctx: &mut PaintCtx<'_>,
        layout: &StageLayout,
        _images: &mut Vec<UiImage>,
    ) {
        let s = layout.scale;
        let has_font = ctx.has_font;
        Self::paint_panel_backdrop(ctx, layout.left, s);
        let [px, py, pw, ph] = layout.left;
        let pad = 12.0 * s;
        let hx = px + pad;
        let mut y = py + pad;
        ctx.ui.circle([hx + 4.0 * s, y + 8.5 * s], 3.2 * s, ACCENT);
        ctx.ui.circle(
            [hx + 4.0 * s, y + 8.5 * s],
            6.2 * s,
            [ACCENT[0], ACCENT[1], ACCENT[2], 0.22],
        );
        ctx.draw_text_clipped(
            hx + 14.0 * s,
            y,
            13.0 * s,
            [0.98, 0.99, 1.0, 1.0],
            if has_font {
                "展馆 Exhibits"
            } else {
                "EXHIBIT HALL"
            },
            [hx + 14.0 * s, y, pw - pad * 2.0 - 58.0 * s, 17.0 * s],
        );
        let total = self.hall.items().len();
        let count_label = format!("{total} 件");
        let cw_count = ctx.measure(&count_label, 9.0 * s);
        let count_rect = [
            hx + pw - pad * 2.0 - cw_count - 12.0 * s,
            y - 0.5 * s,
            cw_count + 12.0 * s,
            17.0 * s,
        ];
        ctx.paint_inset(count_rect, 8.5 * s);
        ctx.draw_text(
            count_rect[0] + 6.0 * s,
            count_rect[1] + (count_rect[3] - 9.0 * s * 1.25) * 0.5,
            9.0 * s,
            [0.82, 0.90, 1.0, 1.0],
            &count_label,
        );
        y += 21.0 * s;
        // Category chips in a two-column grid.
        let compact = layout.width < 1000.0;
        let cols = 2usize;
        let gap = 3.0 * s;
        let chip_h = (19.5 * s).max(17.0);
        let cw = (pw - 2.0 * pad - gap) / cols as f32;
        let cat_rows = ExhibitCategory::ALL.len().div_ceil(cols);
        for (index, category) in ExhibitCategory::ALL.iter().enumerate() {
            let col = index % cols;
            let row = index / cols;
            let rect = [
                hx + col as f32 * (cw + gap),
                y + row as f32 * (chip_h + gap),
                cw,
                chip_h,
            ];
            let count = self.hall.category_count(*category);
            let label = if has_font {
                format!("{} {count}", category.label_cn())
            } else {
                category.label_en().to_owned()
            };
            if ctx.button(
                0x2000 + index as u32,
                rect,
                &label,
                self.hall.category() == *category,
                (9.1 * s).max(9.0),
            ) {
                self.hall.set_category(*category);
                self.hall.scroll = 0;
                self.status = format!("展馆分类 · {}", category.label_cn());
            }
        }
        y += cat_rows as f32 * (chip_h + gap) + 4.0 * s;
        let list_rect = [
            px + pad * 0.5,
            y,
            pw - pad,
            (py + ph - pad * 0.5 - y).max(10.0 * s),
        ];
        ctx.paint_inset(list_rect, 13.0 * s);
        // Filter visible hall items by the global search box.
        let query = self.search_query.trim().to_lowercase();
        let items: Vec<crate::exhibit::ExhibitItem> = self
            .hall
            .visible_items()
            .into_iter()
            .filter(|item| {
                query.is_empty()
                    || item.name_cn.to_lowercase().contains(&query)
                    || item.name_en.to_lowercase().contains(&query)
                    || item
                        .tags
                        .iter()
                        .any(|tag| tag.to_lowercase().contains(&query))
            })
            .cloned()
            .collect();
        let row_h = (30.0 * s).max(33.0);
        let visible_rows = ((list_rect[3] / (row_h + 2.0 * s)).floor() as usize).max(1);
        if self.hall.scroll >= items.len() {
            self.hall.scroll = items.len().saturating_sub(1);
        }
        let max_scroll = items.len().saturating_sub(visible_rows);
        if self.hall.scroll > max_scroll {
            self.hall.scroll = max_scroll;
        }
        ctx.ui.push_clip(list_rect);
        let mut selected_update: Option<String> = None;
        let mut favorite_update: Option<String> = None;
        for (row, item) in items
            .iter()
            .enumerate()
            .skip(self.hall.scroll)
            .take(visible_rows)
        {
            let rect = [
                list_rect[0] + 4.0 * s,
                list_rect[1] + 4.0 * s + (row - self.hall.scroll) as f32 * (row_h + 2.0 * s),
                list_rect[2] - 8.0 * s,
                row_h,
            ];
            let selected = item.id == self.hall.selected_id();
            let hovered = rect_contains(rect, ctx.pointer);
            let fav_rect = [
                rect[0] + rect[2] - 20.0 * s,
                rect[1] + (rect[3] - 18.0 * s) * 0.5,
                18.0 * s,
                18.0 * s,
            ];
            let fav_hover = hovered && rect_contains(fav_rect, ctx.pointer);
            let row_clicked = ctx.try_press(0x2500 + row as u32, hovered && !fav_hover);
            let fav_clicked = ctx.try_press(0x2700 + row as u32, fav_hover);
            let row_radius = 9.0 * s;
            if selected {
                ctx.ui
                    .rounded_shadow(rect, row_radius, 5.0 * s, 1.2, [0.22, 0.58, 1.0, 0.30]);
                ctx.ui.rounded_rect_gradient(
                    rect,
                    row_radius,
                    [0.045, 0.26, 1.0, 0.62],
                    [0.008, 0.085, 0.74, 0.42],
                );
                ctx.ui.rounded_outline_gradient(
                    rect,
                    row_radius,
                    1.0,
                    [0.62, 0.84, 1.0, 0.80],
                    [0.10, 0.34, 1.0, 0.32],
                );
            } else if hovered {
                ctx.ui.rounded_rect_gradient(
                    rect,
                    row_radius,
                    [1.0, 1.0, 1.0, 0.16],
                    [1.0, 1.0, 1.0, 0.05],
                );
                ctx.ui.rounded_outline_gradient(
                    rect,
                    row_radius,
                    1.0,
                    [1.0, 1.0, 1.0, 0.34],
                    [1.0, 1.0, 1.0, 0.08],
                );
            }
            let swatch = [
                rect[0] + 5.0 * s,
                rect[1] + (rect[3] - 21.0 * s) * 0.5,
                21.0 * s,
                21.0 * s,
            ];
            ctx.ui.rounded_rect_gradient(
                swatch,
                6.5 * s,
                [0.10, 0.14, 0.24, 0.72],
                [0.03, 0.05, 0.10, 0.66],
            );
            ctx.ui.rounded_outline_gradient(
                swatch,
                6.5 * s,
                1.0,
                [1.0, 1.0, 1.0, 0.42],
                [1.0, 1.0, 1.0, 0.10],
            );
            match &item.kind {
                ExhibitKind::Icon(icon) => draw_icon_shapes(
                    ctx,
                    icon_shapes(*icon),
                    [
                        swatch[0] + 3.0 * s,
                        swatch[1] + 3.0 * s,
                        swatch[2] - 6.0 * s,
                        swatch[3] - 6.0 * s,
                    ],
                    [0.86, 0.94, 1.0, 0.98],
                    1.9,
                    true,
                ),
                ExhibitKind::Material(preset) => {
                    let (body, glow) = preset_palette(*preset);
                    let well = [
                        swatch[0] + 2.5 * s,
                        swatch[1] + 2.5 * s,
                        swatch[2] - 5.0 * s,
                        swatch[3] - 5.0 * s,
                    ];
                    ctx.ui.rounded_rect_gradient(
                        well,
                        4.5 * s,
                        [
                            (body[0] * 1.25 + glow[0] * 0.25).min(1.0),
                            (body[1] * 1.25 + glow[1] * 0.25).min(1.0),
                            (body[2] * 1.25 + glow[2] * 0.25).min(1.0),
                            1.0,
                        ],
                        [body[0] * 0.62, body[1] * 0.62, body[2] * 0.72, 1.0],
                    );
                    ctx.ui.rounded_rect_gradient(
                        [
                            well[0] + 1.5 * s,
                            well[1] + 1.2 * s,
                            well[2] - 3.0 * s,
                            well[3] * 0.42,
                        ],
                        2.4 * s,
                        [glow[0], glow[1], glow[2], 0.80],
                        [glow[0], glow[1], glow[2], 0.0],
                    );
                }
                ExhibitKind::Motion(_) => {
                    let baseline = swatch[1] + swatch[3] - 4.0 * s;
                    for bar in 0..4 {
                        let t = bar as f32 / 3.0;
                        let hgt = (4.0 + (t * 3.0).sin().abs() * 9.0) * s;
                        ctx.ui.rounded_rect(
                            [
                                swatch[0] + (4.0 + bar as f32 * 3.2) * s,
                                baseline - hgt,
                                2.2 * s,
                                hgt,
                            ],
                            1.1 * s,
                            [0.64, 0.90, 1.0, 0.95],
                        );
                    }
                }
                ExhibitKind::Model(_) => {
                    for (dx, dy, color) in [
                        (7.0, 7.0, [0.45, 0.78, 1.0, 1.0]),
                        (14.0, 11.0, [1.0, 0.80, 0.42, 1.0]),
                        (8.5, 15.0, [0.65, 0.95, 0.72, 1.0]),
                    ] {
                        let center = [swatch[0] + dx * s, swatch[1] + dy * s];
                        ctx.ui
                            .circle(center, 4.4 * s, [color[0], color[1], color[2], 0.24]);
                        ctx.ui.circle_gradient(
                            center,
                            2.9 * s,
                            [
                                (color[0] + 0.22).min(1.0),
                                (color[1] + 0.22).min(1.0),
                                (color[2] + 0.22).min(1.0),
                                1.0,
                            ],
                            color,
                        );
                    }
                }
                ExhibitKind::Image { .. } => {
                    let pic = [
                        swatch[0] + 3.5 * s,
                        swatch[1] + 3.5 * s,
                        swatch[2] - 7.0 * s,
                        swatch[3] - 7.0 * s,
                    ];
                    ctx.ui.rounded_rect_gradient(
                        pic,
                        3.5 * s,
                        [0.32, 0.56, 0.88, 0.95],
                        [0.24, 0.30, 0.62, 0.95],
                    );
                    ctx.ui.circle(
                        [pic[0] + pic[2] * 0.72, pic[1] + pic[3] * 0.30],
                        2.1 * s,
                        [1.0, 0.92, 0.70, 0.96],
                    );
                    ctx.ui.triangle(
                        [pic[0] + 1.5 * s, pic[1] + pic[3] - 1.0 * s],
                        [pic[0] + pic[2] * 0.48, pic[1] + pic[3] * 0.46],
                        [pic[0] + pic[2] * 0.80, pic[1] + pic[3] - 1.0 * s],
                        [0.82, 0.94, 1.0, 0.82],
                    );
                }
                ExhibitKind::Component(_) => {
                    let pill = [
                        swatch[0] + 3.5 * s,
                        swatch[1] + 7.0 * s,
                        swatch[2] - 7.0 * s,
                        7.0 * s,
                    ];
                    ctx.ui.rounded_rect_gradient(
                        pill,
                        3.5 * s,
                        [0.44, 0.78, 1.0, 0.75],
                        [0.18, 0.46, 0.95, 0.62],
                    );
                    ctx.ui
                        .rounded_outline(pill, 3.5 * s, 1.0, [0.80, 0.94, 1.0, 0.85]);
                }
                ExhibitKind::Audio(clip) => {
                    let peaks = clip.peaks();
                    let bars = 7usize;
                    for bar in 0..bars {
                        let u = (bar as f32 + 0.5) / bars as f32;
                        let idx =
                            ((u * peaks.len() as f32) as usize).min(peaks.len().saturating_sub(1));
                        let amp = peaks.get(idx).copied().unwrap_or(0.35).clamp(0.15, 1.0);
                        let hgt = amp * (swatch[3] - 6.0 * s);
                        ctx.ui.rounded_rect(
                            [
                                swatch[0] + 3.2 * s + bar as f32 * 2.0 * s,
                                swatch[1] + (swatch[3] - hgt) * 0.5,
                                1.6 * s,
                                hgt,
                            ],
                            0.8 * s,
                            [0.66, 0.98, 0.88, 0.92],
                        );
                    }
                }
                ExhibitKind::Video { .. } => {
                    // Mini filmstrip with a play triangle.
                    let frames = [
                        [
                            swatch[0] + 2.0 * s,
                            swatch[1] + 4.0 * s,
                            6.0 * s,
                            swatch[3] - 8.0 * s,
                        ],
                        [
                            swatch[0] + 9.5 * s,
                            swatch[1] + 4.0 * s,
                            8.0 * s,
                            swatch[3] - 8.0 * s,
                        ],
                    ];
                    for (index, frame) in frames.into_iter().enumerate() {
                        ctx.ui.rounded_rect_gradient(
                            frame,
                            2.8 * s,
                            if index == 0 {
                                [0.34, 0.68, 0.98, 0.95]
                            } else {
                                [0.68, 0.50, 0.96, 0.95]
                            },
                            if index == 0 {
                                [0.16, 0.42, 0.82, 0.95]
                            } else {
                                [0.42, 0.28, 0.78, 0.95]
                            },
                        );
                    }
                    let cx = swatch[0] + 14.0 * s;
                    let cy = swatch[1] + swatch[3] * 0.5;
                    ctx.ui.circle([cx, cy], 5.2 * s, [0.0, 0.0, 0.0, 0.35]);
                    ctx.ui.triangle(
                        [cx - 2.4 * s, cy - 3.2 * s],
                        [cx + 3.2 * s, cy],
                        [cx - 2.4 * s, cy + 3.2 * s],
                        [1.0, 1.0, 1.0, 0.98],
                    );
                }
            }
            let text_clip = [
                rect[0] + 28.0 * s,
                rect[1],
                (rect[2] - 52.0 * s).max(10.0 * s),
                rect[3],
            ];
            let hname_px = (10.0 * s).max(9.5);
            let hsub_px = (8.1 * s).max(9.0);
            let hname = crate::studio_ui::ellipsize(ctx, &item.name_cn, hname_px, text_clip[2]);
            let sub_raw = if compact {
                item.subtitle_cn
                    .split(" · ")
                    .take(2)
                    .collect::<Vec<_>>()
                    .join(" · ")
            } else {
                item.subtitle_cn.clone()
            };
            let hsub = crate::studio_ui::ellipsize(ctx, &sub_raw, hsub_px, text_clip[2]);
            ctx.draw_text_clipped(
                text_clip[0],
                rect[1] + 2.0 * s,
                hname_px,
                if selected || hovered {
                    [1.0, 1.0, 1.0, 1.0]
                } else {
                    [0.92, 0.95, 1.0, 1.0]
                },
                &hname,
                [text_clip[0], text_clip[1], text_clip[2], 14.5 * s.max(0.95)],
            );
            ctx.draw_text_clipped(
                text_clip[0],
                rect[1] + 15.0 * s,
                hsub_px,
                [0.72, 0.80, 0.93, 1.0],
                &hsub,
                [
                    text_clip[0],
                    text_clip[1] + 13.5 * s,
                    text_clip[2],
                    12.5 * s.max(0.95),
                ],
            );
            let fav = self.hall.is_favorite(&item.id);
            let fav_glyph = if has_font {
                if fav { "★" } else { "☆" }
            } else if fav {
                "*"
            } else {
                "+"
            };
            if fav_hover {
                ctx.ui
                    .rounded_rect(fav_rect, 7.0 * s, [1.0, 1.0, 1.0, 0.16]);
            }
            let fw = ctx.measure(fav_glyph, 11.5 * s);
            ctx.draw_text(
                fav_rect[0] + (fav_rect[2] - fw) * 0.5,
                fav_rect[1] + (fav_rect[3] - 11.5 * s * 1.25) * 0.5,
                11.5 * s,
                if fav {
                    [1.0, 0.82, 0.32, 1.0]
                } else if fav_hover {
                    TEXT
                } else {
                    TEXT_DIM
                },
                fav_glyph,
            );
            if fav_clicked {
                favorite_update = Some(item.id.clone());
            } else if row_clicked {
                selected_update = Some(item.id.clone());
            }
        }
        ctx.ui.pop_clip();
        if items.len() > visible_rows {
            let fade_h = 22.0 * s;
            let fade = [
                list_rect[0] + 3.0 * s,
                list_rect[1] + list_rect[3] - fade_h,
                list_rect[2] - 6.0 * s,
                fade_h,
            ];
            ctx.ui.rounded_rect_gradient(
                fade,
                4.0 * s,
                [0.010, 0.016, 0.040, 0.0],
                [0.006, 0.010, 0.026, 0.62],
            );
        }
        if let Some(id) = favorite_update {
            self.hall.toggle_favorite(&id);
            let fav = self.hall.is_favorite(&id);
            self.status = format!("{} · {}", if fav { "已收藏" } else { "取消收藏" }, id);
        }
        if let Some(id) = selected_update {
            self.hall.select(&id);
            self.status = self.hall.status.clone();
        }
        if items.is_empty() {
            ctx.draw_text_clipped(
                list_rect[0] + 8.0 * s,
                list_rect[1] + 8.0 * s,
                9.6 * s,
                EDITOR_DIM,
                if has_font {
                    "没有匹配的展品"
                } else {
                    "NO MATCHING EXHIBITS"
                },
                list_rect,
            );
        } else if items.len() > visible_rows {
            let track_h = list_rect[3] - 6.0 * s;
            let thumb_h = (track_h * visible_rows as f32 / items.len() as f32).max(14.0 * s);
            let offset = track_h * self.hall.scroll as f32 / items.len() as f32;
            ctx.ui.rounded_rect(
                [
                    list_rect[0] + list_rect[2] - 4.5 * s,
                    list_rect[1] + 4.0 * s + offset,
                    3.0 * s,
                    thumb_h,
                ],
                1.5 * s,
                [1.0, 1.0, 1.0, 0.36],
            );
        }
    }

    fn paint_hall_inspector(&mut self, ctx: &mut PaintCtx<'_>, layout: &StageLayout) {
        let s = layout.scale;
        let has_font = ctx.has_font;
        Self::paint_panel_backdrop(ctx, layout.right, s);
        let [px, py, pw, ph] = layout.right;
        let pad = 12.0 * s;
        let inner = [px + pad, py + pad, pw - 2.0 * pad, ph - 2.0 * pad];
        ctx.ui.push_clip(inner);
        let Some(item) = self.hall.selected_item().cloned() else {
            ctx.draw_text_clipped(
                inner[0],
                inner[1],
                10.5 * s,
                EDITOR_DIM,
                if has_font {
                    "展馆为空 · 左侧选择分类"
                } else {
                    "HALL EMPTY"
                },
                inner,
            );
            ctx.ui.pop_clip();
            return;
        };
        let mut cy = inner[1];
        // Title + favorite chip on the same row.
        let fav_label = if has_font {
            if self.hall.is_favorite(&item.id) {
                "★"
            } else {
                "☆"
            }
        } else if self.hall.is_favorite(&item.id) {
            "*"
        } else {
            "+"
        };
        let fav_btn = [inner[0] + inner[2] - 28.0 * s, cy, 28.0 * s, 22.0 * s];
        if ctx.button(
            0x2800,
            fav_btn,
            fav_label,
            self.hall.is_favorite(&item.id),
            11.5 * s,
        ) {
            self.hall.toggle_favorite(&item.id);
            let fav = self.hall.is_favorite(&item.id);
            self.status = format!(
                "{} · {}",
                if fav { "已收藏" } else { "取消收藏" },
                item.name_cn
            );
        }
        ctx.draw_text_clipped(
            inner[0],
            cy - 1.0 * s,
            16.0 * s,
            [0.99, 0.995, 1.0, 1.0],
            &item.name_cn,
            [inner[0], cy - 2.0 * s, inner[2] - 32.0 * s, 22.0 * s],
        );
        cy += 22.0 * s;
        ctx.draw_text_clipped(
            inner[0],
            cy,
            9.8 * s,
            [0.72, 0.80, 0.94, 1.0],
            &item.name_en,
            [inner[0], cy, inner[2], 14.0 * s],
        );
        cy += 14.5 * s;
        let subtitle = format!("{} · {}", item.category.label_cn(), item.subtitle_cn);
        ctx.draw_text_clipped(
            inner[0],
            cy,
            10.6 * s,
            [0.62, 0.86, 1.0, 1.0],
            &subtitle,
            [inner[0], cy, inner[2], 14.0 * s],
        );
        cy += 15.5 * s;
        let tags = item
            .tags
            .iter()
            .take(3)
            .cloned()
            .collect::<Vec<_>>()
            .join(" · ");
        ctx.draw_text_clipped(
            inner[0],
            cy,
            9.8 * s,
            [0.72, 0.79, 0.92, 1.0],
            &tags,
            [inner[0], cy, inner[2], 12.5 * s],
        );
        cy += 15.0 * s;
        // Wrapped description.
        let desc = if has_font {
            item.desc_cn.clone()
        } else {
            item.desc_en.clone()
        };
        let max_lines = if inner[3] > 380.0 * s {
            4
        } else if inner[3] > 290.0 * s {
            3
        } else {
            2
        };
        let lines = wrap_text(ctx, &desc, 9.8 * s, inner[2], max_lines);
        for line in &lines {
            ctx.draw_text_clipped(
                inner[0],
                cy,
                9.8 * s,
                [0.86, 0.90, 0.98, 1.0],
                line,
                [inner[0], cy, inner[2], 14.0 * s],
            );
            cy += 13.4 * s;
        }
        cy += 4.0 * s;
        ctx.ui.rounded_rect_gradient(
            [inner[0], cy, inner[2], 1.0],
            0.5,
            [1.0, 1.0, 1.0, 0.20],
            [1.0, 1.0, 1.0, 0.03],
        );
        cy += 9.2 * s;
        // Primary action button (toggles audio playback for audio exhibits).
        let action_label = if has_font {
            match &item.kind {
                ExhibitKind::Audio(_) if self.hall.audio_playing() => "停止音频",
                ExhibitKind::Audio(_) => "播放 / 触发音频",
                other => other.action_label_cn(),
            }
        } else {
            match &item.kind {
                ExhibitKind::Audio(_) if self.hall.audio_playing() => "STOP AUDIO",
                ExhibitKind::Audio(_) => "PLAY AUDIO",
                other => other.action_label_en(),
            }
        };
        let action_rect = [inner[0], cy, inner[2], 28.0 * s];
        let action_active = matches!(item.kind, ExhibitKind::Audio(_)) && self.hall.audio_playing();
        if ctx.button(0x2810, action_rect, action_label, action_active, 10.8 * s) {
            match &item.kind {
                ExhibitKind::Material(preset) => self.apply_glass_preset(*preset),
                ExhibitKind::Image { asset_id, .. } => {
                    self.status =
                        format!("图片 {asset_id} · 可在素材编辑器里裁剪、加特效与多图层合成");
                }
                ExhibitKind::Motion(_) => {
                    self.hall.motion.trigger();
                    self.status = format!("播放动效 · {}", self.hall.motion.preset().label());
                }
                ExhibitKind::Model(_) => {
                    self.hall.cycle_model_stage();
                    self.status = self.hall.status.clone();
                }
                ExhibitKind::Icon(_) => {
                    self.status = "图标实验室 · 在下方调整尺寸、线宽与填充".to_owned();
                }
                ExhibitKind::Component(_) => {
                    self.hall.cycle_component_state(1);
                    self.status = self.hall.status.clone();
                }
                ExhibitKind::Audio(_) => {
                    if self.hall.audio_playing() {
                        self.hall.audio_stop();
                    } else {
                        self.hall.audio_trigger();
                    }
                    self.status = self.hall.status.clone();
                }
                ExhibitKind::Video { asset_id, name, .. } => {
                    self.video_add_request = Some(asset_id.clone());
                    self.status = format!("已请求添加视频 {name} 到时间线视频轨");
                }
            }
        }
        cy += 35.0 * s;
        match &item.kind {
            ExhibitKind::Icon(_) => {
                ctx.draw_text_clipped(
                    inner[0],
                    cy,
                    10.2 * s,
                    EDITOR_DIM,
                    if has_font {
                        "图标实验室 Icon Lab"
                    } else {
                        "ICON LAB"
                    },
                    [inner[0], cy, inner[2], 12.0 * s],
                );
                cy += 14.0 * s;
                // Size stepper.
                let stepper = |ctx: &mut PaintCtx<'_>,
                               y: f32,
                               label: &str,
                               value: &str,
                               minus_id: u32,
                               plus_id: u32|
                 -> (bool, bool) {
                    ctx.draw_text_clipped(
                        inner[0],
                        y + 4.0 * s,
                        9.8 * s,
                        TEXT_DIM,
                        label,
                        [inner[0], y, inner[2] - 92.0 * s, 18.0 * s],
                    );
                    let minus = [inner[0] + inner[2] - 90.0 * s, y, 22.0 * s, 19.0 * s];
                    let val = [inner[0] + inner[2] - 66.0 * s, y, 40.0 * s, 19.0 * s];
                    let plus = [inner[0] + inner[2] - 24.0 * s, y, 24.0 * s, 19.0 * s];
                    let m = ctx.button(minus_id, minus, "-", false, 10.0 * s);
                    ctx.paint_inset(val, 6.0 * s);
                    let vw = ctx.measure(value, 9.8 * s);
                    ctx.draw_text_clipped(
                        val[0] + (val[2] - vw).max(0.0) * 0.5,
                        y + (19.0 * s - 9.8 * s * 1.25) * 0.5,
                        9.8 * s,
                        EDITOR_TEXT,
                        value,
                        val,
                    );
                    let p = ctx.button(plus_id, plus, "+", false, 10.0 * s);
                    (m, p)
                };
                let size_text = format!("{}px", self.hall.icon_lab.size);
                let (m, p) = stepper(
                    ctx,
                    cy,
                    if has_font { "预览尺寸" } else { "SIZE" },
                    &size_text,
                    0x2820,
                    0x2821,
                );
                if m {
                    self.hall.icon_lab.cycle_size(-1);
                    self.status = format!("图标尺寸 {}px", self.hall.icon_lab.size);
                }
                if p {
                    self.hall.icon_lab.cycle_size(1);
                    self.status = format!("图标尺寸 {}px", self.hall.icon_lab.size);
                }
                cy += 23.0 * s;
                let stroke_text = format!("{:.1}", self.hall.icon_lab.stroke_px);
                let (m, p) = stepper(
                    ctx,
                    cy,
                    if has_font { "线宽" } else { "STROKE" },
                    &stroke_text,
                    0x2822,
                    0x2823,
                );
                if m {
                    self.hall.icon_lab.adjust_stroke(-0.3);
                    self.status = format!("图标线宽 {:.1}", self.hall.icon_lab.stroke_px);
                }
                if p {
                    self.hall.icon_lab.adjust_stroke(0.3);
                    self.status = format!("图标线宽 {:.1}", self.hall.icon_lab.stroke_px);
                }
                cy += 23.0 * s;
                let half = (inner[2] - 3.0 * s) * 0.5;
                let fill_label = if has_font {
                    if self.hall.icon_lab.filled {
                        "填充 开"
                    } else {
                        "填充 关"
                    }
                } else if self.hall.icon_lab.filled {
                    "FILL ON"
                } else {
                    "FILL OFF"
                };
                if ctx.button(
                    0x2824,
                    [inner[0], cy, half, 20.0 * s],
                    fill_label,
                    self.hall.icon_lab.filled,
                    9.8 * s,
                ) {
                    self.hall.icon_lab.toggle_filled();
                    self.status = format!(
                        "图标填充: {}",
                        if self.hall.icon_lab.filled {
                            "开"
                        } else {
                            "关"
                        }
                    );
                }
                if ctx.button(
                    0x2825,
                    [inner[0] + half + 3.0 * s, cy, half, 20.0 * s],
                    if has_font { "重置" } else { "RESET" },
                    false,
                    9.8 * s,
                ) {
                    self.hall.icon_lab = crate::exhibit::IconLab::default();
                    self.status = "图标实验室已重置".to_owned();
                }
                cy += 24.0 * s;
                ctx.draw_text_clipped(
                    inner[0],
                    cy,
                    9.3 * s,
                    EDITOR_DIM,
                    if has_font {
                        "24×24 网格 · 光学居中 · 自有矢量"
                    } else {
                        "24x24 GRID · ORIGINAL VECTOR"
                    },
                    [inner[0], cy, inner[2], 11.0 * s],
                );
            }
            ExhibitKind::Component(component) => {
                ctx.draw_text_clipped(
                    inner[0],
                    cy,
                    10.0 * s,
                    EDITOR_DIM,
                    if has_font {
                        "状态矩阵 · 点击切换高亮状态"
                    } else {
                        "STATE MATRIX · CLICK CELL"
                    },
                    [inner[0], cy, inner[2], 12.0 * s],
                );
                cy += 14.0 * s;
                let cols = 2usize;
                let gap = 3.0 * s;
                let chip_w = (inner[2] - gap) / cols as f32;
                let chip_h = 17.0 * s;
                for (index, state) in ComponentState::ALL.iter().enumerate() {
                    let col = index % cols;
                    let row = index / cols;
                    let rect = [
                        inner[0] + col as f32 * (chip_w + gap),
                        cy + row as f32 * (chip_h + gap),
                        chip_w,
                        chip_h,
                    ];
                    let label = if has_font {
                        state.label_cn()
                    } else {
                        state.label_en()
                    };
                    if ctx.button(
                        0x2830 + index as u32,
                        rect,
                        label,
                        *state == self.hall.component_state,
                        9.3 * s,
                    ) {
                        self.hall.component_state = *state;
                        self.status = format!(
                            "组件状态 · {} — {}",
                            state.label_cn(),
                            state.description_cn()
                        );
                    }
                }
                cy += 4.0 * (chip_h + gap) + 4.0 * s;
                let note = format!(
                    "{}: {} · {}",
                    if has_font { "当前" } else { "NOW" },
                    self.hall.component_state.label_cn(),
                    self.hall.component_state.description_cn()
                );
                for line in wrap_text(ctx, &note, 9.4 * s, inner[2], 2) {
                    ctx.draw_text_clipped(
                        inner[0],
                        cy,
                        9.4 * s,
                        TEXT_DIM,
                        &line,
                        [inner[0], cy, inner[2], 11.0 * s],
                    );
                    cy += 10.8 * s;
                }
                ctx.draw_text_clipped(
                    inner[0],
                    cy + 2.0 * s,
                    9.2 * s,
                    EDITOR_DIM,
                    &format!("{} · {}", component.label_en(), component.id()),
                    [inner[0], cy, inner[2], 10.0 * s],
                );
            }
            ExhibitKind::Audio(clip) => {
                ctx.draw_text_clipped(
                    inner[0],
                    cy,
                    10.0 * s,
                    EDITOR_DIM,
                    if has_font {
                        "音频展品 · 触发与空间模拟"
                    } else {
                        "AUDIO EXHIBIT · TRIGGER / SPATIAL"
                    },
                    [inner[0], cy, inner[2], 12.0 * s],
                );
                cy += 14.0 * s;
                let half = (inner[2] - 3.0 * s) * 0.5;
                let loop_label = if has_font {
                    if self.hall.audio_loop_enabled() {
                        "循环 开"
                    } else {
                        "循环 关"
                    }
                } else if self.hall.audio_loop_enabled() {
                    "LOOP ON"
                } else {
                    "LOOP OFF"
                };
                if ctx.button(
                    0x2841,
                    [inner[0], cy, half, 20.0 * s],
                    loop_label,
                    self.hall.audio_loop_enabled(),
                    9.6 * s,
                ) {
                    self.hall.audio_toggle_loop();
                    self.status = self.hall.status.clone();
                }
                let spatial_label = if has_font {
                    if self.hall.audio_spatial_enabled() {
                        "空间 开"
                    } else {
                        "空间 关"
                    }
                } else if self.hall.audio_spatial_enabled() {
                    "SPATIAL ON"
                } else {
                    "SPATIAL OFF"
                };
                if ctx.button(
                    0x2842,
                    [inner[0] + half + 3.0 * s, cy, half, 20.0 * s],
                    spatial_label,
                    self.hall.audio_spatial_enabled(),
                    9.6 * s,
                ) {
                    self.hall.audio_toggle_spatial();
                    self.status = self.hall.status.clone();
                }
                cy += 25.0 * s;
                let info = format!(
                    "{} · {:.2}s · {}",
                    clip.clip_name(),
                    clip.duration_s(),
                    if clip.looping() {
                        "默认循环"
                    } else {
                        "单次"
                    }
                );
                ctx.draw_text_clipped(
                    inner[0],
                    cy,
                    9.4 * s,
                    TEXT_DIM,
                    &info,
                    [inner[0], cy, inner[2], 11.0 * s],
                );
                cy += 12.0 * s;
                let stats = format!(
                    "触发 {} 次 · 进度 {:.0}% · 峰值 {:.2}",
                    self.hall.audio_triggers(),
                    self.hall.audio_progress() * 100.0,
                    self.hall.audio_peak()
                );
                ctx.draw_text_clipped(
                    inner[0],
                    cy,
                    9.4 * s,
                    TEXT_DIM,
                    &stats,
                    [inner[0], cy, inner[2], 11.0 * s],
                );
                cy += 13.0 * s;
                // Peak meter.
                let meter = [inner[0], cy, inner[2], 7.0 * s];
                ctx.ui.rounded_rect(meter, 3.5 * s, [0.0, 0.0, 0.0, 0.38]);
                ctx.ui.rounded_outline_gradient(
                    meter,
                    3.5 * s,
                    1.0,
                    [0.0, 0.0, 0.0, 0.45],
                    [1.0, 1.0, 1.0, 0.20],
                );
                let peak = self.hall.audio_peak().clamp(0.0, 1.0);
                let (c_top, c_bottom) = if peak > 0.85 {
                    ([1.0, 0.62, 0.52, 1.0], [1.0, 0.36, 0.34, 1.0])
                } else {
                    ([0.62, 1.0, 0.90, 1.0], [0.30, 0.80, 0.70, 1.0])
                };
                if peak > 0.01 {
                    ctx.ui.push_clip(meter);
                    ctx.ui.rounded_rect_gradient(
                        [
                            meter[0],
                            meter[1],
                            (meter[2] * peak).max(meter[3]),
                            meter[3],
                        ],
                        3.5 * s,
                        c_top,
                        c_bottom,
                    );
                    ctx.ui.pop_clip();
                }
                cy += 14.0 * s;
                let pan = if self.hall.audio_spatial_enabled() {
                    (self.hall.audio_progress() * std::f32::consts::TAU).sin() * 0.75
                } else {
                    0.0
                };
                let pan_label = if self.hall.audio_spatial_enabled() {
                    format!("空间声像 L {:+.2}  R {:+.2}", -pan, pan)
                } else {
                    "非空间 · 居中直出".to_owned()
                };
                ctx.draw_text_clipped(
                    inner[0],
                    cy,
                    9.3 * s,
                    EDITOR_DIM,
                    &pan_label,
                    [inner[0], cy, inner[2], 11.0 * s],
                );
            }
            ExhibitKind::Video {
                asset_id,
                width,
                height,
                frame_count,
                fps,
                duration_s,
                codec,
                container,
                ..
            } => {
                ctx.draw_text_clipped(
                    inner[0],
                    cy,
                    10.0 * s,
                    EDITOR_DIM,
                    if has_font {
                        "视频展品 · 播放 / 逐帧 / 循环"
                    } else {
                        "VIDEO · PLAY / STEP / LOOP"
                    },
                    [inner[0], cy, inner[2], 12.0 * s],
                );
                cy += 14.0 * s;
                let half = (inner[2] - 3.0 * s) * 0.5;
                let playing = self.hall.video_playing();
                let play_label = if has_font {
                    if playing { "暂停" } else { "播放" }
                } else if playing {
                    "PAUSE"
                } else {
                    "PLAY"
                };
                if ctx.button(
                    0x2860,
                    [inner[0], cy, half, 20.0 * s],
                    play_label,
                    playing,
                    9.8 * s,
                ) {
                    self.hall.video_toggle_play();
                    self.status = self.hall.status.clone();
                }
                let loop_label = if has_font {
                    if self.hall.video_loop_enabled() {
                        "循环 开"
                    } else {
                        "循环 关"
                    }
                } else if self.hall.video_loop_enabled() {
                    "LOOP ON"
                } else {
                    "LOOP OFF"
                };
                if ctx.button(
                    0x2861,
                    [inner[0] + half + 3.0 * s, cy, half, 20.0 * s],
                    loop_label,
                    self.hall.video_loop_enabled(),
                    9.8 * s,
                ) {
                    self.hall.video_toggle_loop();
                    self.status = self.hall.status.clone();
                }
                cy += 24.0 * s;
                let frame_count = (*frame_count).max(1);
                let last_frame = frame_count.saturating_sub(1).max(1);
                let current_frame = ((self.hall.video_progress() * last_frame as f32).round()
                    as usize)
                    .min(frame_count - 1);
                if ctx.button(
                    0x2862,
                    [inner[0], cy, half, 19.0 * s],
                    if has_font { "上一帧" } else { "PREV FRAME" },
                    false,
                    9.6 * s,
                ) {
                    let next = current_frame.saturating_sub(1);
                    self.hall.video_seek(next as f32 / last_frame as f32);
                    self.status = format!("视频帧 {}/{}", next + 1, frame_count);
                }
                if ctx.button(
                    0x2863,
                    [inner[0] + half + 3.0 * s, cy, half, 19.0 * s],
                    if has_font { "下一帧" } else { "NEXT FRAME" },
                    false,
                    9.6 * s,
                ) {
                    let next = (current_frame + 1).min(frame_count - 1);
                    self.hall.video_seek(next as f32 / last_frame as f32);
                    self.status = format!("视频帧 {}/{}", next + 1, frame_count);
                }
                cy += 16.0 * s;
                // Progress / frame scrub bar.
                let bar = [inner[0], cy, inner[2], 6.0 * s];
                ctx.paint_capsule_track(bar, false);
                let progress = self.hall.video_progress().clamp(0.0, 1.0);
                if progress > 0.005 {
                    ctx.ui.push_clip(bar);
                    ctx.ui.rounded_rect_gradient(
                        [bar[0], bar[1], (bar[2] * progress).max(bar[3]), bar[3]],
                        3.0 * s,
                        [0.58, 0.88, 1.0, 1.0],
                        [0.20, 0.54, 1.0, 1.0],
                    );
                    ctx.ui.pop_clip();
                }
                let head_x =
                    (bar[0] + bar[2] * progress).clamp(bar[0] + 4.0 * s, bar[0] + bar[2] - 4.0 * s);
                ctx.ui.circle_gradient(
                    [head_x, bar[1] + 3.0 * s],
                    6.0 * s,
                    [1.0; 4],
                    [0.82, 0.88, 0.97, 1.0],
                );
                cy += 17.0 * s;
                for line in [
                    asset_id.to_string(),
                    format!(
                        "{width}×{height} · {frame_count} 帧 @ {fps:.1} fps · {duration_s:.2}s"
                    ),
                    format!(
                        "{container} / {codec} · 第 {}/{} 帧",
                        current_frame + 1,
                        frame_count
                    ),
                    format!(
                        "循环: {} · 进度 {:.0}%",
                        if self.hall.video_loop_enabled() {
                            "开"
                        } else {
                            "关"
                        },
                        progress * 100.0
                    ),
                ] {
                    ctx.draw_text_clipped(
                        inner[0],
                        cy,
                        9.4 * s,
                        TEXT_DIM,
                        &line,
                        [inner[0], cy, inner[2], 11.0 * s],
                    );
                    cy += 11.5 * s;
                }
            }
            ExhibitKind::Motion(_) => {
                ctx.draw_text_clipped(
                    inner[0],
                    cy,
                    10.0 * s,
                    EDITOR_DIM,
                    if has_font {
                        "动效展品 · 播放 / 循环 / 倍率"
                    } else {
                        "MOTION · PLAY / LOOP / SPEED"
                    },
                    [inner[0], cy, inner[2], 12.0 * s],
                );
                cy += 14.0 * s;
                let half = (inner[2] - 3.0 * s) * 0.5;
                if ctx.button(
                    0x2850,
                    [inner[0], cy, half, 20.0 * s],
                    if has_font { "重播" } else { "REPLAY" },
                    false,
                    9.8 * s,
                ) {
                    self.hall.motion.trigger();
                    self.status = format!("播放动效 · {}", self.hall.motion.preset().label());
                }
                let loop_label = if has_font {
                    if self.hall.motion.loop_enabled() {
                        "循环 开"
                    } else {
                        "循环 关"
                    }
                } else if self.hall.motion.loop_enabled() {
                    "LOOP ON"
                } else {
                    "LOOP OFF"
                };
                let loop_on = self.hall.motion.loop_enabled();
                if ctx.button(
                    0x2851,
                    [inner[0] + half + 3.0 * s, cy, half, 20.0 * s],
                    loop_label,
                    loop_on,
                    9.8 * s,
                ) {
                    self.hall.motion.set_loop(!loop_on);
                    self.status = format!("动效循环: {}", if !loop_on { "开" } else { "关" });
                }
                cy += 24.0 * s;
                let speed_now = self.hall.motion.speed();
                let third = (inner[2] - 2.0 * 3.0 * s) / 3.0;
                for (index, speed) in [0.5_f32, 1.0, 2.0].into_iter().enumerate() {
                    let label = format!("{speed:.1}x");
                    if ctx.button(
                        0x2852 + index as u32,
                        [
                            inner[0] + index as f32 * (third + 3.0 * s),
                            cy,
                            third,
                            19.0 * s,
                        ],
                        &label,
                        (speed_now - speed).abs() < 0.01,
                        9.6 * s,
                    ) {
                        self.hall.motion.set_speed(speed);
                        self.status = format!("动效倍率 {speed:.1}x");
                    }
                }
                cy += 24.0 * s;
                let value = self.hall.motion.value();
                let progress = self.hall.motion.progress();
                let info = format!(
                    "{} · value {:.2} · progress {:.0}%",
                    self.hall.motion.preset().label(),
                    value,
                    progress * 100.0
                );
                ctx.draw_text_clipped(
                    inner[0],
                    cy,
                    9.4 * s,
                    TEXT_DIM,
                    &info,
                    [inner[0], cy, inner[2], 11.0 * s],
                );
                cy += 12.0 * s;
                let (response, damping) = self.hall.motion.tuning();
                let tuning = format!("弹簧响应 {:.2}s · 阻尼 {:.2}", response, damping);
                ctx.draw_text_clipped(
                    inner[0],
                    cy,
                    9.3 * s,
                    EDITOR_DIM,
                    &tuning,
                    [inner[0], cy, inner[2], 11.0 * s],
                );
            }
            ExhibitKind::Material(preset) => {
                let style = preset.style();
                ctx.draw_text_clipped(
                    inner[0],
                    cy,
                    10.0 * s,
                    EDITOR_DIM,
                    if has_font {
                        "玻璃材质参数"
                    } else {
                        "GLASS PARAMETERS"
                    },
                    [inner[0], cy, inner[2], 12.0 * s],
                );
                cy += 14.0 * s;
                let rows = [
                    format!(
                        "模糊半径 {:.0}px · 圆角 {:.0}px",
                        style.blur.radius_px, style.corner_radius_px
                    ),
                    format!(
                        "折射厚度 {:.2} · IOR {:.2}",
                        style.lens.thickness, style.lens.ior
                    ),
                    format!(
                        "描边 {:.1}px · 强度 {:.2}",
                        style.rim.width_px, style.rim.intensity
                    ),
                    format!(
                        "着色强度 {:.2} · 不透明度 {:.2}",
                        style.tint.tint_strength, style.opacity
                    ),
                ];
                for row in &rows {
                    ctx.draw_text_clipped(
                        inner[0],
                        cy,
                        9.4 * s,
                        TEXT_DIM,
                        row,
                        [inner[0], cy, inner[2], 11.0 * s],
                    );
                    cy += 11.5 * s;
                }
                cy += 2.0 * s;
                let applied = self.preset == *preset;
                let label = if has_font {
                    if applied {
                        "当前界面正在使用该预设"
                    } else {
                        "点击上方按钮应用预设到界面"
                    }
                } else if applied {
                    "PRESET ACTIVE"
                } else {
                    "PRESS ACTION TO APPLY"
                };
                ctx.draw_text_clipped(
                    inner[0],
                    cy,
                    9.3 * s,
                    if applied { EDITOR_ACCENT } else { EDITOR_DIM },
                    label,
                    [inner[0], cy, inner[2], 11.0 * s],
                );
            }
            ExhibitKind::Image {
                asset_id,
                width,
                height,
            } => {
                ctx.draw_text_clipped(
                    inner[0],
                    cy,
                    10.0 * s,
                    EDITOR_DIM,
                    if has_font {
                        "图片素材"
                    } else {
                        "IMAGE ASSET"
                    },
                    [inner[0], cy, inner[2], 12.0 * s],
                );
                cy += 14.0 * s;
                for line in [asset_id.clone(), format!("{width} × {height} px · PNG")] {
                    ctx.draw_text_clipped(
                        inner[0],
                        cy,
                        9.4 * s,
                        TEXT_DIM,
                        &line,
                        [inner[0], cy, inner[2], 11.0 * s],
                    );
                    cy += 11.5 * s;
                }
            }
            ExhibitKind::Model(stage) => {
                ctx.draw_text_clipped(
                    inner[0],
                    cy,
                    10.0 * s,
                    EDITOR_DIM,
                    if has_font { "3D 展台" } else { "3D STAGE" },
                    [inner[0], cy, inner[2], 12.0 * s],
                );
                cy += 14.0 * s;
                let info = format!("{} · {}", stage.label_cn(), stage.label_en());
                ctx.draw_text_clipped(
                    inner[0],
                    cy,
                    9.8 * s,
                    TEXT_DIM,
                    &info,
                    [inner[0], cy, inner[2], 11.0 * s],
                );
                cy += 12.0 * s;
                for line in wrap_text(ctx, stage.description_cn(), 9.4 * s, inner[2], 3) {
                    ctx.draw_text_clipped(
                        inner[0],
                        cy,
                        9.4 * s,
                        EDITOR_DIM,
                        &line,
                        [inner[0], cy, inner[2], 11.0 * s],
                    );
                    cy += 11.0 * s;
                }
            }
        }
        ctx.ui.pop_clip();
    }

    /// Paints the exhibition hall preview stage inside `rect` (center area of
    /// the editor; replaces the 3D viewport while in `EditorMode::Exhibit`).
    pub(crate) fn paint_hall_stage(
        &mut self,
        ctx: &mut PaintCtx<'_>,
        rect: [f32; 4],
        input: &StudioInput,
        images: &mut Vec<UiImage>,
    ) {
        let s = (rect[3] / 360.0).clamp(0.55, 1.9);
        let has_font = ctx.has_font;
        let _ = input;
        ctx.ui.push_clip(rect);
        let well_radius = (18.0 * s).clamp(10.0, 30.0);
        ctx.ui
            .rounded_shadow(rect, well_radius, 10.0 * s, 2.0 * s, [0.0, 0.0, 0.0, 0.32]);
        ctx.ui.rounded_rect_gradient(
            rect,
            well_radius,
            [0.045, 0.065, 0.125, 0.80],
            [0.014, 0.020, 0.050, 0.88],
        );
        ctx.ui.rounded_outline_gradient(
            rect,
            well_radius,
            1.2,
            [0.80, 0.92, 1.0, 0.42],
            [0.40, 0.55, 0.85, 0.14],
        );
        let Some(item) = self.hall.selected_item().cloned() else {
            ctx.ui.pop_clip();
            return;
        };
        // Stage header line.
        let header_h = 27.0 * s;
        ctx.ui.circle(
            [rect[0] + 17.0 * s, rect[1] + header_h * 0.5 + 0.5 * s],
            3.4 * s,
            ACCENT,
        );
        ctx.ui.circle(
            [rect[0] + 17.0 * s, rect[1] + header_h * 0.5 + 0.5 * s],
            6.8 * s,
            [ACCENT[0], ACCENT[1], ACCENT[2], 0.20],
        );
        ctx.draw_text_clipped(
            rect[0] + 27.0 * s,
            rect[1] + (header_h - 13.5 * s * 1.25) * 0.5,
            13.5 * s,
            [0.99, 0.995, 1.0, 1.0],
            &item.name_cn,
            [rect[0] + 27.0 * s, rect[1], rect[2] * 0.54, header_h],
        );
        let sub = format!("{} · {}", item.category.label_cn(), item.name_en);
        let sub_w = ctx.measure(&sub, 9.6 * s);
        ctx.draw_text_clipped(
            rect[0] + rect[2] - sub_w - 14.0 * s,
            rect[1] + (header_h - 9.6 * s * 1.25) * 0.5,
            9.6 * s,
            [0.76, 0.84, 0.96, 1.0],
            &sub,
            [
                rect[0] + rect[2] * 0.5,
                rect[1],
                rect[2] * 0.5 - 14.0 * s,
                header_h,
            ],
        );
        let content = [
            rect[0] + 14.0 * s,
            rect[1] + header_h + 4.0 * s,
            rect[2] - 28.0 * s,
            rect[3] - header_h - 22.0 * s,
        ];
        match &item.kind {
            ExhibitKind::Icon(icon) => {
                // Big glass tile with the icon at the lab size.
                let tile_side = (content[2] * 0.42).min(content[3] * 0.62).max(64.0 * s);
                let tile = [
                    content[0] + (content[2] - tile_side) * 0.5,
                    content[1] + content[3] * 0.04,
                    tile_side,
                    tile_side,
                ];
                let tile_r = 20.0 * s;
                ctx.ui
                    .rounded_shadow(tile, tile_r, 14.0 * s, 5.0 * s, [0.0, 0.0, 0.0, 0.45]);
                ctx.ui.rounded_rect_gradient(
                    tile,
                    tile_r,
                    [0.14, 0.20, 0.34, 0.94],
                    [0.035, 0.055, 0.11, 0.96],
                );
                ctx.ui.rounded_rect_gradient(
                    [
                        tile[0] + tile_r * 0.55,
                        tile[1] + 2.0 * s,
                        tile[2] - tile_r * 1.1,
                        tile[3] * 0.44,
                    ],
                    12.0 * s,
                    [1.0, 1.0, 1.0, 0.16],
                    [1.0, 1.0, 1.0, 0.0],
                );
                ctx.ui.rounded_outline_gradient(
                    tile,
                    tile_r,
                    1.5,
                    [0.84, 0.95, 1.0, 0.72],
                    [0.36, 0.58, 1.0, 0.24],
                );
                let display =
                    (self.hall.icon_lab.size as f32 * s).clamp(24.0 * s, tile_side * 0.66);
                let tile_center = [tile[0] + tile[2] * 0.5, tile[1] + tile[3] * 0.5];
                ctx.ui.circle_gradient(
                    tile_center,
                    tile_side * 0.36,
                    [0.14, 0.36, 0.95, 0.34],
                    [0.06, 0.18, 0.60, 0.0],
                );
                let icon_rect = [
                    tile[0] + (tile[2] - display) * 0.5,
                    tile[1] + (tile[3] - display) * 0.5,
                    display,
                    display,
                ];
                draw_icon_shapes(
                    ctx,
                    icon_shapes(*icon),
                    icon_rect,
                    [0.92, 0.97, 1.0, 1.0],
                    self.hall.icon_lab.stroke_px,
                    self.hall.icon_lab.filled,
                );
                // Optical-centering guides.
                let guide = [1.0, 1.0, 1.0, 0.10];
                ctx.ui.rounded_rect(
                    [
                        tile[0] + 12.0 * s,
                        tile[1] + tile[3] * 0.5,
                        tile[2] - 24.0 * s,
                        1.0,
                    ],
                    0.5,
                    guide,
                );
                ctx.ui.rounded_rect(
                    [
                        tile[0] + tile[2] * 0.5,
                        tile[1] + 12.0 * s,
                        1.0,
                        tile[3] - 24.0 * s,
                    ],
                    0.5,
                    guide,
                );
                // Size bricks row.
                let sizes = crate::exhibit::IconLab::SIZES;
                let gap = 6.0 * s;
                let brick_w = ((content[2] - gap * (sizes.len() as f32 - 1.0))
                    / sizes.len() as f32)
                    .max(30.0 * s);
                let brick_y = content[1] + content[3] - 70.0 * s;
                let mut message = None;
                for (index, size) in sizes.iter().enumerate() {
                    let brick = [
                        content[0] + index as f32 * (brick_w + gap),
                        brick_y,
                        brick_w,
                        52.0 * s,
                    ];
                    let active = self.hall.icon_lab.size == *size;
                    let hovered = rect_contains(brick, ctx.pointer);
                    let clicked = ctx.try_press(0x2900 + index as u32, hovered);
                    let brick_r = 13.0 * s;
                    if active {
                        ctx.ui.rounded_shadow(
                            brick,
                            brick_r,
                            7.0 * s,
                            2.0,
                            [0.22, 0.58, 1.0, 0.36],
                        );
                        ctx.ui.rounded_rect_gradient(
                            brick,
                            brick_r,
                            [0.40, 0.72, 1.0, 0.50],
                            [0.16, 0.40, 0.92, 0.30],
                        );
                        ctx.ui.rounded_outline_gradient(
                            brick,
                            brick_r,
                            1.2,
                            [0.88, 0.97, 1.0, 0.86],
                            [0.34, 0.64, 1.0, 0.34],
                        );
                    } else {
                        ctx.ui.rounded_rect_gradient(
                            brick,
                            brick_r,
                            if hovered {
                                [1.0, 1.0, 1.0, 0.19]
                            } else {
                                [1.0, 1.0, 1.0, 0.11]
                            },
                            if hovered {
                                [1.0, 1.0, 1.0, 0.06]
                            } else {
                                [1.0, 1.0, 1.0, 0.025]
                            },
                        );
                        ctx.ui.rounded_outline_gradient(
                            brick,
                            brick_r,
                            1.0,
                            [1.0, 1.0, 1.0, if hovered { 0.55 } else { 0.38 }],
                            [1.0, 1.0, 1.0, 0.10],
                        );
                    }
                    let side = (*size as f32 * s).min(brick_w - 8.0 * s).min(38.0 * s);
                    let icon_box = [
                        brick[0] + (brick[2] - side) * 0.5,
                        brick[1] + 5.0 * s,
                        side,
                        side,
                    ];
                    draw_icon_shapes(
                        ctx,
                        icon_shapes(*icon),
                        icon_box,
                        [0.90, 0.96, 1.0, 0.98],
                        self.hall.icon_lab.stroke_px,
                        self.hall.icon_lab.filled,
                    );
                    let label = format!("{size}");
                    let lw = ctx.measure(&label, 9.0 * s);
                    ctx.draw_text_clipped(
                        brick[0] + (brick[2] - lw).max(0.0) * 0.5,
                        brick[1] + brick[3] - 14.0 * s,
                        9.0 * s,
                        if active { EDITOR_TEXT } else { EDITOR_DIM },
                        &label,
                        brick,
                    );
                    if clicked {
                        message = Some(*size);
                    }
                }
                if let Some(size) = message {
                    self.hall.icon_lab.size = size;
                    self.status = format!("图标尺寸 {size}px");
                }
                let note = format!(
                    "{} · 线宽 {:.1} · {} · {}",
                    icon.label_en(),
                    self.hall.icon_lab.stroke_px,
                    if self.hall.icon_lab.filled {
                        "填充"
                    } else {
                        "描边"
                    },
                    if has_font {
                        "点击下方玻璃砖切换尺寸"
                    } else {
                        "CLICK BRICK FOR SIZE"
                    }
                );
                ctx.draw_text_clipped(
                    content[0],
                    content[1] + content[3] - 11.5 * s,
                    9.4 * s,
                    [0.82, 0.88, 0.98, 1.0],
                    &note,
                    [
                        content[0],
                        content[1] + content[3] - 15.0 * s,
                        content[2],
                        15.0 * s,
                    ],
                );
            }
            ExhibitKind::Material(preset) => {
                let style = preset.style();
                let (body, glow) = preset_palette(*preset);
                let compact = content[2] < 430.0;
                let card_w = if compact {
                    content[2]
                } else {
                    (content[2] * 0.54).max(120.0 * s)
                };
                let card = [content[0], content[1], card_w, content[3]];
                // Background swatch panel showing the glass body over black.
                let card_r = 18.0 * s;
                ctx.ui
                    .rounded_shadow(card, card_r, 10.0 * s, 3.0 * s, [0.0, 0.0, 0.0, 0.35]);
                ctx.ui.rounded_rect_gradient(
                    card,
                    card_r,
                    [
                        body[0] * 0.34 + 0.03,
                        body[1] * 0.34 + 0.03,
                        body[2] * 0.38 + 0.04,
                        0.94,
                    ],
                    [
                        body[0] * 0.12 + 0.01,
                        body[1] * 0.12 + 0.01,
                        body[2] * 0.16 + 0.02,
                        0.94,
                    ],
                );
                ctx.ui.rounded_outline_gradient(
                    card,
                    card_r,
                    1.2,
                    [glow[0], glow[1], glow[2], 0.68],
                    [glow[0] * 0.5, glow[1] * 0.5, glow[2] * 0.6, 0.24],
                );
                let panel = [
                    card[0] + 16.0 * s,
                    card[1] + 22.0 * s,
                    card[2] - 32.0 * s,
                    (card[3] * 0.40).max(56.0 * s),
                ];
                let panel_r = 16.0 * s;
                ctx.ui
                    .rounded_shadow(panel, panel_r, 14.0 * s, 5.0 * s, [0.0, 0.0, 0.0, 0.42]);
                ctx.ui.rounded_rect_gradient(
                    panel,
                    panel_r,
                    [body[0] * 0.62, body[1] * 0.62, body[2] * 0.68, 0.72],
                    [body[0] * 0.26, body[1] * 0.26, body[2] * 0.34, 0.66],
                );
                ctx.ui.rounded_rect_gradient(
                    [
                        panel[0] + panel_r * 0.5,
                        panel[1] + 2.0 * s,
                        panel[2] - panel_r,
                        panel[3] * 0.42,
                    ],
                    10.0 * s,
                    [glow[0], glow[1], glow[2], 0.26],
                    [glow[0], glow[1], glow[2], 0.0],
                );
                ctx.ui.rounded_outline_gradient(
                    panel,
                    panel_r,
                    1.5,
                    [glow[0] + 0.20, glow[1] + 0.20, glow[2] + 0.10, 0.92],
                    [glow[0], glow[1], glow[2], 0.32],
                );
                ctx.ui.circle(
                    [panel[0] + panel_r + 6.0 * s, panel[1] + 5.0 * s],
                    10.0 * s,
                    [glow[0], glow[1], glow[2], 0.18],
                );
                ctx.draw_text_clipped(
                    panel[0] + 12.0 * s,
                    panel[1] + 12.0 * s,
                    12.5 * s,
                    [0.97, 0.99, 1.0, 0.98],
                    &format!("Aa  {} ", preset.label()),
                    panel,
                );
                ctx.draw_text_clipped(
                    panel[0] + 12.0 * s,
                    panel[1] + 30.0 * s,
                    8.8 * s,
                    [0.86, 0.92, 1.0, 0.86],
                    if has_font {
                        "液态玻璃面板示例 · Liquid Glass"
                    } else {
                        "LIQUID GLASS SAMPLE"
                    },
                    panel,
                );
                // Small button/toggle samples inside the swatch.
                let sample_btn = [
                    panel[0] + 12.0 * s,
                    panel[1] + panel[3] - 30.0 * s,
                    74.0 * s,
                    19.0 * s,
                ];
                let btn_r = PaintCtx::capsule(sample_btn);
                ctx.ui.rounded_shadow(
                    sample_btn,
                    btn_r,
                    6.0 * s,
                    1.5,
                    [glow[0], glow[1], glow[2], 0.38],
                );
                ctx.ui.rounded_rect_gradient(
                    sample_btn,
                    btn_r,
                    [
                        glow[0] * 0.85 + 0.16,
                        glow[1] * 0.85 + 0.16,
                        glow[2] * 0.85 + 0.12,
                        0.72,
                    ],
                    [glow[0] * 0.60, glow[1] * 0.60, glow[2] * 0.66, 0.60],
                );
                ctx.ui.rounded_outline_gradient(
                    sample_btn,
                    btn_r,
                    1.2,
                    [1.0, 1.0, 1.0, 0.86],
                    [glow[0], glow[1], glow[2], 0.48],
                );
                let ok = if has_font { "确认" } else { "OK" };
                let ok_w = ctx.measure(ok, 9.4 * s);
                ctx.draw_text(
                    sample_btn[0] + (sample_btn[2] - ok_w) * 0.5,
                    sample_btn[1] + (sample_btn[3] - 9.4 * s * 1.25) * 0.5,
                    9.4 * s,
                    [1.0, 1.0, 1.0, 0.98],
                    ok,
                );
                let sample_toggle = [
                    panel[0] + 96.0 * s,
                    panel[1] + panel[3] - 28.0 * s,
                    38.0 * s,
                    16.0 * s,
                ];
                let tg_r = PaintCtx::capsule(sample_toggle);
                ctx.ui.rounded_rect_gradient(
                    sample_toggle,
                    tg_r,
                    [
                        glow[0] * 0.9 + 0.10,
                        glow[1] * 0.9 + 0.10,
                        glow[2] * 0.9 + 0.10,
                        0.80,
                    ],
                    [glow[0] * 0.55, glow[1] * 0.55, glow[2] * 0.65, 0.72],
                );
                ctx.ui.rounded_outline_gradient(
                    sample_toggle,
                    tg_r,
                    1.1,
                    [1.0, 1.0, 1.0, 0.86],
                    [glow[0], glow[1], glow[2], 0.42],
                );
                let knob_r = 5.6 * s;
                ctx.ui.circle(
                    [
                        sample_toggle[0] + sample_toggle[2] - knob_r - 2.2 * s,
                        sample_toggle[1] + 8.0 * s + 0.8 * s,
                    ],
                    knob_r + 0.5 * s,
                    [0.0, 0.0, 0.0, 0.30],
                );
                ctx.ui.circle_gradient(
                    [
                        sample_toggle[0] + sample_toggle[2] - knob_r - 2.2 * s,
                        sample_toggle[1] + 8.0 * s,
                    ],
                    knob_r,
                    [1.0; 4],
                    [0.82, 0.88, 0.97, 1.0],
                );
                // Right parameter column (hidden on compact stages; the
                // right-hand inspector carries the full values there).
                if !compact {
                    let info_x = content[0] + card_w + 14.0 * s;
                    let info_w = (content[0] + content[2] - info_x).max(40.0 * s);
                    let mut iy = content[1] + 2.0 * s;
                    ctx.ui.rounded_rect(
                        [info_x, iy + 1.5 * s, 2.6 * s, 10.0 * s],
                        1.3 * s,
                        [glow[0], glow[1], glow[2], 0.95],
                    );
                    ctx.draw_text_clipped(
                        info_x + 8.0 * s,
                        iy,
                        10.4 * s,
                        [0.86, 0.94, 1.0, 1.0],
                        if has_font {
                            "简介 Overview"
                        } else {
                            "OVERVIEW"
                        },
                        [info_x, iy, info_w, 15.0 * s],
                    );
                    iy += 17.0 * s;
                    for line in wrap_text(ctx, &item.desc_cn, 9.4 * s, info_w, 3) {
                        ctx.draw_text_clipped(
                            info_x,
                            iy,
                            9.4 * s,
                            [0.84, 0.89, 0.97, 1.0],
                            &line,
                            [info_x, iy, info_w, 13.0 * s],
                        );
                        iy += 12.6 * s;
                    }
                    iy += 5.0 * s;
                    let params = [
                        ("模糊半径", format!("{:.0} px", style.blur.radius_px)),
                        ("圆角", format!("{:.0} px", style.corner_radius_px)),
                        ("折射厚度", format!("{:.2}", style.lens.thickness)),
                        ("折射率 IOR", format!("{:.2}", style.lens.ior)),
                        ("描边宽度", format!("{:.1} px", style.rim.width_px)),
                        ("描边强度", format!("{:.2}", style.rim.intensity)),
                        ("着色强度", format!("{:.2}", style.tint.tint_strength)),
                        ("不透明度", format!("{:.2}", style.opacity)),
                    ];
                    for (index, (name, value)) in params.iter().enumerate() {
                        if iy + 18.0 * s > content[1] + content[3] {
                            break;
                        }
                        let row_bg = [info_x, iy, info_w, 18.0 * s];
                        ctx.ui.rounded_rect(
                            row_bg,
                            6.0 * s,
                            if index % 2 == 0 {
                                [1.0, 1.0, 1.0, 0.065]
                            } else {
                                [0.0, 0.0, 0.0, 0.18]
                            },
                        );
                        ctx.draw_text_clipped(
                            info_x + 6.0 * s,
                            iy + 3.5 * s,
                            9.2 * s,
                            [0.82, 0.88, 0.97, 1.0],
                            name,
                            [info_x, iy, info_w * 0.56, 16.0 * s],
                        );
                        let vw = ctx.measure(value, 9.2 * s);
                        ctx.draw_text_clipped(
                            info_x + info_w - vw - 6.0 * s,
                            iy + 3.5 * s,
                            9.2 * s,
                            [
                                (glow[0] + 0.25).min(1.0),
                                (glow[1] + 0.20).min(1.0),
                                (glow[2] + 0.10).min(1.0),
                                1.0,
                            ],
                            value,
                            [info_x + info_w * 0.4, iy, info_w * 0.6, 16.0 * s],
                        );
                        iy += 20.5 * s;
                    }
                }
            }
            ExhibitKind::Component(component) => {
                let cols = if content[2] >= 430.0 * s {
                    4usize
                } else {
                    2usize
                };
                let rows = ComponentState::ALL.len().div_ceil(cols);
                let gap = 6.0 * s;
                let cell_w = (content[2] - gap * (cols as f32 - 1.0)) / cols as f32;
                let cell_h = (content[3] - gap * (rows as f32 - 1.0)) / rows as f32;
                let phase = self.time_s * 1.6;
                for (index, state) in ComponentState::ALL.iter().enumerate() {
                    let col = index % cols;
                    let row = index / cols;
                    let cell = [
                        content[0] + col as f32 * (cell_w + gap),
                        content[1] + row as f32 * (cell_h + gap),
                        cell_w,
                        cell_h,
                    ];
                    let active = *state == self.hall.component_state;
                    let hovered = rect_contains(cell, ctx.pointer);
                    let clicked = ctx.try_press(0x2A00 + index as u32, hovered);
                    let cell_r = 13.0 * s;
                    if active {
                        ctx.ui
                            .rounded_shadow(cell, cell_r, 7.0 * s, 2.0, [0.22, 0.58, 1.0, 0.34]);
                        ctx.ui.rounded_rect_gradient(
                            cell,
                            cell_r,
                            [0.055, 0.16, 0.42, 0.86],
                            [0.014, 0.045, 0.16, 0.86],
                        );
                        ctx.ui.rounded_outline_gradient(
                            cell,
                            cell_r,
                            1.3,
                            [0.66, 0.86, 1.0, 0.92],
                            [0.12, 0.38, 1.0, 0.44],
                        );
                        ctx.ui.rounded_rect(
                            [
                                cell[0] + 1.5 * s,
                                cell[1] + 5.0 * s,
                                3.0 * s,
                                (cell[3] - 10.0 * s).max(2.0),
                            ],
                            1.5 * s,
                            ACCENT,
                        );
                    } else {
                        ctx.ui.rounded_rect_gradient(
                            cell,
                            cell_r,
                            if hovered {
                                [0.13, 0.18, 0.28, 0.86]
                            } else {
                                [0.085, 0.115, 0.185, 0.84]
                            },
                            [0.030, 0.042, 0.078, 0.84],
                        );
                        ctx.ui.rounded_outline_gradient(
                            cell,
                            cell_r,
                            1.0,
                            [1.0, 1.0, 1.0, if hovered { 0.56 } else { 0.34 }],
                            [1.0, 1.0, 1.0, 0.10],
                        );
                    }
                    let label = if has_font {
                        state.label_cn()
                    } else {
                        state.label_en()
                    };
                    ctx.draw_text_clipped(
                        cell[0] + (if active { 9.0 } else { 8.0 }) * s,
                        cell[1] + 4.5 * s,
                        9.8 * s,
                        if active {
                            [1.0, 1.0, 1.0, 1.0]
                        } else {
                            [0.82, 0.88, 0.97, 1.0]
                        },
                        label,
                        [cell[0] + 6.0 * s, cell[1], cell[2] - 12.0 * s, 15.0 * s],
                    );
                    let widget = [
                        cell[0] + 6.0 * s,
                        cell[1] + 19.0 * s,
                        cell[2] - 12.0 * s,
                        (cell[3] - 25.0 * s).max(16.0 * s),
                    ];
                    if widget[3] > 12.0 * s {
                        paint_hall_component_widget(
                            ctx,
                            widget,
                            *component,
                            *state,
                            s,
                            has_font,
                            phase + index as f32 * 0.13,
                        );
                    }
                    if clicked {
                        self.hall.component_state = *state;
                        self.status = format!(
                            "组件状态 · {} — {}",
                            state.label_cn(),
                            state.description_cn()
                        );
                    }
                }
                ctx.draw_text_clipped(
                    content[0],
                    content[1] + content[3] + 1.0 * s,
                    9.4 * s,
                    [0.82, 0.88, 0.98, 1.0],
                    &format!(
                        "{} 组件 · 8 状态矩阵 · {}",
                        component.label_en(),
                        self.hall.component_state.description_cn()
                    ),
                    [content[0], content[1] + content[3], content[2], 15.0 * s],
                );
            }
            ExhibitKind::Audio(clip) => {
                let graph = [
                    content[0],
                    content[1] + 4.0 * s,
                    content[2],
                    (content[3] * 0.46).max(56.0 * s),
                ];
                ctx.paint_inset(graph, 16.0 * s);
                paint_hall_waveform(
                    ctx,
                    [
                        graph[0] + 8.0 * s,
                        graph[1] + 8.0 * s,
                        graph[2] - 16.0 * s,
                        graph[3] - 16.0 * s,
                    ],
                    self.hall.audio_peaks(),
                    self.hall.audio_progress(),
                    s,
                );
                // Spatial pan stage + peak meter.
                let info_y = graph[1] + graph[3] + 10.0 * s;
                let playing = self.hall.audio_playing();
                let status_text = if playing {
                    format!(
                        "{:.2}s / {:.2}s · 峰值 {:.2} · 触发 {} 次",
                        self.hall.audio_progress() * clip.duration_s(),
                        clip.duration_s(),
                        self.hall.audio_peak(),
                        self.hall.audio_triggers()
                    )
                } else {
                    format!(
                        "{:.2}s · {} · 触发 {} 次 · 点击右侧播放",
                        clip.duration_s(),
                        if self.hall.audio_loop_enabled() {
                            "循环"
                        } else {
                            "单次"
                        },
                        self.hall.audio_triggers()
                    )
                };
                ctx.draw_text_clipped(
                    content[0],
                    info_y,
                    10.2 * s,
                    if playing {
                        [1.0, 1.0, 1.0, 1.0]
                    } else {
                        [0.82, 0.88, 0.97, 1.0]
                    },
                    &status_text,
                    [content[0], info_y, content[2], 14.0 * s],
                );
                let meter_y = info_y + 20.0 * s;
                let meter = [content[0], meter_y, content[2], 9.0 * s];
                ctx.ui.rounded_rect_gradient(
                    meter,
                    4.5 * s,
                    [0.0, 0.0, 0.0, 0.44],
                    [0.0, 0.0, 0.0, 0.26],
                );
                ctx.ui.rounded_outline_gradient(
                    meter,
                    4.5 * s,
                    1.0,
                    [0.0, 0.0, 0.0, 0.45],
                    [1.0, 1.0, 1.0, 0.22],
                );
                let peak = self.hall.audio_peak().clamp(0.0, 1.0);
                let (peak_top, peak_bottom) = if peak > 0.85 {
                    ([1.0, 0.62, 0.52, 1.0], [1.0, 0.36, 0.34, 1.0])
                } else {
                    ([0.64, 1.0, 0.90, 1.0], [0.30, 0.80, 0.70, 1.0])
                };
                if peak > 0.01 {
                    ctx.ui.push_clip(meter);
                    ctx.ui.rounded_rect_gradient(
                        [
                            meter[0],
                            meter[1],
                            (meter[2] * peak).max(meter[3]),
                            meter[3],
                        ],
                        4.5 * s,
                        peak_top,
                        peak_bottom,
                    );
                    ctx.ui.pop_clip();
                }
                // Spatial response: stereo bars + panning dot.
                let stereo_y = meter_y + 20.0 * s;
                let stereo_h = (content[1] + content[3] - stereo_y - 4.0 * s).max(28.0 * s);
                let pan = if self.hall.audio_spatial_enabled() {
                    (self.hall.audio_progress() * std::f32::consts::TAU).sin() * 0.75
                } else {
                    0.0
                };
                let (left_gain, right_gain) = if self.hall.audio_spatial_enabled() {
                    (
                        ((1.0 - pan) * 0.5 * 1.6).clamp(0.05, 1.0) * peak,
                        ((1.0 + pan) * 0.5 * 1.6).clamp(0.05, 1.0) * peak,
                    )
                } else {
                    (peak * 0.85, peak * 0.85)
                };
                let bar_h = (stereo_h * 0.74).clamp(30.0 * s, 92.0 * s);
                let bar_w = (26.0 * s).clamp(18.0, 44.0);
                let left_rect = [content[0], stereo_y, bar_w, bar_h];
                let right_rect = [content[0] + bar_w + 6.0 * s, stereo_y, bar_w, bar_h];
                for (rect, gain, label) in
                    [(left_rect, left_gain, "L"), (right_rect, right_gain, "R")]
                {
                    let bar_r = (rect[2] * 0.34).clamp(6.0 * s, 14.0 * s);
                    ctx.ui.rounded_rect_gradient(
                        rect,
                        bar_r,
                        [0.0, 0.0, 0.0, 0.44],
                        [0.0, 0.0, 0.0, 0.26],
                    );
                    let gh = (rect[3] * gain.clamp(0.0, 1.0)).max(0.0);
                    ctx.ui.push_clip(rect);
                    if gh > 0.5 {
                        ctx.ui.rounded_rect_gradient(
                            [
                                rect[0] + 3.0 * s,
                                rect[1] + rect[3] - gh + 1.0 * s,
                                rect[2] - 6.0 * s,
                                (gh - 2.0 * s).max(2.0 * s),
                            ],
                            bar_r - 1.5 * s,
                            [0.66, 1.0, 0.90, 0.95],
                            [0.26, 0.78, 0.68, 0.92],
                        );
                    }
                    ctx.ui.pop_clip();
                    ctx.ui.rounded_outline_gradient(
                        rect,
                        bar_r,
                        1.0,
                        [0.0, 0.0, 0.0, 0.42],
                        [1.0, 1.0, 1.0, 0.24],
                    );
                    let lw = ctx.measure(label, 8.8 * s);
                    ctx.draw_text(
                        rect[0] + (rect[2] - lw).max(0.0) * 0.5,
                        rect[1] + rect[3] + 3.0 * s,
                        8.8 * s,
                        EDITOR_TEXT,
                        label,
                    );
                }
                // Pan rail to the right of the stereo meters.
                let rail_x = right_rect[0] + right_rect[2] + 16.0 * s;
                let rail_w = (content[0] + content[2] - rail_x).max(30.0 * s);
                let rail = [rail_x, stereo_y + bar_h * 0.5 - 3.5 * s, rail_w, 7.0 * s];
                ctx.ui.rounded_rect_gradient(
                    rail,
                    3.5 * s,
                    [0.0, 0.0, 0.0, 0.44],
                    [0.0, 0.0, 0.0, 0.26],
                );
                ctx.ui.rounded_outline_gradient(
                    rail,
                    3.5 * s,
                    1.0,
                    [0.0, 0.0, 0.0, 0.42],
                    [1.0, 1.0, 1.0, 0.24],
                );
                ctx.draw_text_clipped(
                    rail_x,
                    stereo_y,
                    9.2 * s,
                    [0.80, 0.88, 0.98, 1.0],
                    if self.hall.audio_spatial_enabled() {
                        "空间声像 SPATIAL PAN"
                    } else {
                        "居中 CENTER"
                    },
                    [rail_x, stereo_y, rail_w, 13.0 * s],
                );
                let pan_r = 6.6 * s;
                let pan_cx =
                    (rail[0] + rail[2] * 0.5 + pan.clamp(-1.0, 1.0) * (rail[2] * 0.5 - pan_r))
                        .clamp(rail[0] + pan_r, rail[0] + rail[2] - pan_r);
                let pan_cy = rail[1] + rail[3] * 0.5;
                if self.hall.audio_spatial_enabled() {
                    ctx.ui.circle(
                        [pan_cx, pan_cy],
                        pan_r + 4.5 * s,
                        [ACCENT[0], ACCENT[1], ACCENT[2], 0.24],
                    );
                }
                ctx.ui.circle(
                    [pan_cx, pan_cy + 1.0 * s],
                    pan_r + 0.4 * s,
                    [0.0, 0.0, 0.0, 0.35],
                );
                ctx.ui.circle_gradient(
                    [pan_cx, pan_cy],
                    pan_r,
                    if self.hall.audio_spatial_enabled() {
                        [0.94, 0.98, 1.0, 1.0]
                    } else {
                        [0.94, 0.96, 1.0, 1.0]
                    },
                    if self.hall.audio_spatial_enabled() {
                        [0.34, 0.68, 1.0, 1.0]
                    } else {
                        [0.62, 0.68, 0.78, 1.0]
                    },
                );
                ctx.draw_text_clipped(
                    rail_x,
                    rail[1] + 16.0 * s,
                    9.0 * s,
                    [0.74, 0.82, 0.95, 1.0],
                    &format!(
                        "{} · 波形 {} 段包络",
                        clip.clip_name(),
                        self.hall.audio_peaks().len()
                    ),
                    [rail_x, rail[1] + 13.0 * s, rail_w, 13.0 * s],
                );
            }
            ExhibitKind::Motion(_) => {
                let graph = [
                    content[0],
                    content[1] + 4.0 * s,
                    content[2],
                    (content[3] * 0.48).max(60.0 * s),
                ];
                ctx.paint_inset(graph, 16.0 * s);
                // Baseline + sampled curve.
                let base_y = graph[1] + graph[3] - 10.0 * s;
                let top_y = graph[1] + 10.0 * s;
                ctx.ui.rounded_rect_gradient(
                    [graph[0] + 14.0 * s, base_y, graph[2] - 28.0 * s, 1.2],
                    0.6,
                    [1.0, 1.0, 1.0, 0.24],
                    [1.0, 1.0, 1.0, 0.08],
                );
                let samples = 72usize;
                let mut previous: Option<[f32; 2]> = None;
                for step in 0..=samples {
                    let t = step as f32 / samples as f32;
                    let value = self.hall.motion.engine().sample(t).clamp(-0.4, 1.45);
                    let x = graph[0] + 10.0 * s + t * (graph[2] - 20.0 * s);
                    let y = base_y - value * (base_y - top_y) * 0.82;
                    if let Some(prev) = previous {
                        draw_rect_line(ctx, prev, [x, y], 2.6 * s, [0.58, 0.88, 1.0, 0.98]);
                    }
                    previous = Some([x, y]);
                }
                let progress = self.hall.motion.progress().clamp(0.0, 1.0);
                let play_x = graph[0] + 10.0 * s + progress * (graph[2] - 20.0 * s);
                ctx.ui.rounded_rect(
                    [
                        play_x - 3.0 * s,
                        graph[1] + 4.0 * s,
                        6.0 * s,
                        graph[3] - 8.0 * s,
                    ],
                    3.0 * s,
                    [1.0, 0.84, 0.36, 0.18],
                );
                ctx.ui.rounded_rect_gradient(
                    [
                        play_x - 1.2 * s,
                        graph[1] + 5.0 * s,
                        2.4 * s,
                        graph[3] - 10.0 * s,
                    ],
                    1.2 * s,
                    [1.0, 0.94, 0.62, 1.0],
                    [1.0, 0.76, 0.28, 0.96],
                );
                // Moving exhibit card follows the live motion value.
                let value = self.hall.motion.value().clamp(-0.35, 1.45);
                let stage_y = graph[1] + graph[3] + 26.0 * s;
                let stage_h = (content[1] + content[3] - stage_y).max(42.0 * s);
                let track_x = content[0] + 8.0 * s;
                let track_w = content[2] - 16.0 * s;
                let track = [track_x, stage_y + stage_h * 0.5 - 2.0 * s, track_w, 4.0 * s];
                ctx.ui.rounded_rect_gradient(
                    track,
                    2.0 * s,
                    [0.0, 0.0, 0.0, 0.46],
                    [0.0, 0.0, 0.0, 0.28],
                );
                ctx.ui.rounded_outline_gradient(
                    track,
                    2.0 * s,
                    1.0,
                    [0.0, 0.0, 0.0, 0.42],
                    [1.0, 1.0, 1.0, 0.22],
                );
                let card_w = 58.0 * s;
                let card_h = (stage_h - 10.0 * s).clamp(28.0 * s, 58.0 * s);
                let cx = track_x
                    + (value.clamp(0.0, 1.0) * (track_w - card_w))
                    + (value - value.clamp(0.0, 1.0)) * track_w * 0.3;
                let card = [
                    cx.clamp(track_x, track_x + track_w - card_w),
                    stage_y + (stage_h - card_h) * 0.5,
                    card_w,
                    card_h,
                ];
                let card_r = 12.0 * s;
                ctx.ui
                    .rounded_shadow(card, card_r, 8.0 * s, 3.0 * s, [0.0, 0.0, 0.0, 0.42]);
                ctx.ui.rounded_rect_gradient(
                    card,
                    card_r,
                    [0.44, 0.76, 1.0, 0.80],
                    [0.16, 0.42, 0.94, 0.78],
                );
                ctx.ui.rounded_outline_gradient(
                    card,
                    card_r,
                    1.3,
                    [0.95, 0.99, 1.0, 0.92],
                    [0.42, 0.72, 1.0, 0.48],
                );
                ctx.ui.rounded_rect_gradient(
                    [
                        card[0] + card_r * 0.55,
                        card[1] + 2.0 * s,
                        (card[2] - card_r * 1.1).max(1.0),
                        (card[3] * 0.42).max(1.0),
                    ],
                    card_r * 0.4,
                    [1.0, 1.0, 1.0, 0.28],
                    [1.0, 1.0, 1.0, 0.0],
                );
                ctx.ui.rounded_rect(
                    [
                        card[0] + 6.0 * s,
                        card[1] + 7.0 * s,
                        (card[2] - 12.0 * s) * 0.62,
                        2.4 * s,
                    ],
                    1.2 * s,
                    [1.0, 1.0, 1.0, 0.78],
                );
                ctx.ui.rounded_rect(
                    [
                        card[0] + 6.0 * s,
                        card[1] + 14.0 * s,
                        (card[2] - 12.0 * s) * 0.42,
                        2.2 * s,
                    ],
                    1.1 * s,
                    [1.0, 1.0, 1.0, 0.48],
                );
                let info = format!(
                    "{} · value {:.3} · progress {:.0}% · speed {:.1}x",
                    self.hall.motion.preset().label(),
                    value,
                    progress * 100.0,
                    self.hall.motion.speed()
                );
                ctx.draw_text_clipped(
                    content[0],
                    content[1] + content[3] - 10.0 * s,
                    9.4 * s,
                    [0.78, 0.85, 0.96, 1.0],
                    &info,
                    [
                        content[0],
                        content[1] + content[3] - 14.0 * s,
                        content[2],
                        14.0 * s,
                    ],
                );
            }
            ExhibitKind::Image {
                asset_id,
                width,
                height,
            } => {
                let frame = [
                    content[0] + content[2] * 0.08,
                    content[1] + content[3] * 0.04,
                    content[2] * 0.84,
                    (content[3] * 0.72).max(60.0 * s),
                ];
                let frame_r = 18.0 * s;
                ctx.ui
                    .rounded_shadow(frame, frame_r, 10.0 * s, 3.0 * s, [0.0, 0.0, 0.0, 0.40]);
                ctx.ui.rounded_rect_gradient(
                    frame,
                    frame_r,
                    [0.075, 0.095, 0.15, 0.95],
                    [0.025, 0.032, 0.06, 0.95],
                );
                ctx.ui.rounded_outline_gradient(
                    frame,
                    frame_r,
                    1.2,
                    [0.86, 0.94, 1.0, 0.50],
                    [0.50, 0.62, 0.90, 0.16],
                );
                let aspect = (*width as f32 / (*height).max(1) as f32).clamp(0.25, 4.0);
                let pad = 12.0 * s;
                let avail_w = (frame[2] - 2.0 * pad).max(10.0 * s);
                let avail_h = (frame[3] - 2.0 * pad).max(10.0 * s);
                let (img_w, img_h) = if avail_w / avail_h > aspect {
                    (avail_h * aspect, avail_h)
                } else {
                    (avail_w, avail_w / aspect)
                };
                let thumb_rect = [
                    frame[0] + (frame[2] - img_w) * 0.5,
                    frame[1] + (frame[3] - img_h) * 0.5,
                    img_w,
                    img_h,
                ];
                let thumbnail = self.assets.thumbnail(asset_id).cloned();
                if let Some(thumb) = thumbnail {
                    images.push(UiImage {
                        rect_px: thumb_rect,
                        corner_radius_px: 11.0 * s,
                        width: thumb.width,
                        height: thumb.height,
                        rgba8: thumb.pixels,
                    });
                    ctx.ui.rounded_outline_gradient(
                        thumb_rect,
                        11.0 * s,
                        1.2,
                        [1.0, 1.0, 1.0, 0.52],
                        [1.0, 1.0, 1.0, 0.14],
                    );
                } else {
                    ctx.ui.rounded_rect_gradient(
                        thumb_rect,
                        11.0 * s,
                        [0.16, 0.24, 0.38, 0.95],
                        [0.08, 0.11, 0.20, 0.95],
                    );
                    ctx.ui.rounded_outline(
                        thumb_rect,
                        11.0 * s,
                        1.2,
                        [ACCENT[0], ACCENT[1], ACCENT[2], 0.55],
                    );
                    ctx.draw_text_clipped(
                        thumb_rect[0] + 8.0 * s,
                        thumb_rect[1] + 8.0 * s,
                        8.8 * s,
                        TEXT_DIM,
                        asset_id,
                        thumb_rect,
                    );
                }
                let caption = format!("{asset_id} · {width} × {height} px");
                ctx.draw_text_clipped(
                    content[0],
                    frame[1] + frame[3] + 7.0 * s,
                    9.6 * s,
                    [0.78, 0.85, 0.96, 1.0],
                    &caption,
                    [
                        content[0],
                        frame[1] + frame[3] + 4.0 * s,
                        content[2],
                        12.0 * s,
                    ],
                );
            }
            ExhibitKind::Video {
                asset_id,
                frame_count,
                duration_s,
                codec,
                container,
                ..
            } => {
                let progress = self.hall.video_progress().clamp(0.0, 1.0);
                let frame_count = (*frame_count).max(1);
                let last_frame = frame_count.saturating_sub(1).max(1);
                let frame_idx =
                    ((progress * last_frame as f32).round() as usize).min(frame_count - 1);
                let preview_area = [
                    content[0],
                    content[1],
                    content[2],
                    (content[3] * 0.64).max(60.0 * s),
                ];
                ctx.paint_inset(preview_area, 16.0 * s);
                let pad = 8.0 * s;
                let mut drew_frame = false;
                if let Some(asset) = self.video_library.get(asset_id)
                    && let Some(thumb) = asset.thumbnail_fit(frame_idx, 640, 360)
                {
                    let avail_w = (preview_area[2] - 2.0 * pad).max(10.0 * s);
                    let avail_h = (preview_area[3] - 2.0 * pad).max(10.0 * s);
                    let scale = (avail_w / thumb.width as f32)
                        .min(avail_h / thumb.height as f32)
                        .max(0.01);
                    let img_w = thumb.width as f32 * scale;
                    let img_h = thumb.height as f32 * scale;
                    let img_rect = [
                        preview_area[0] + (preview_area[2] - img_w) * 0.5,
                        preview_area[1] + (preview_area[3] - img_h) * 0.5,
                        img_w,
                        img_h,
                    ];
                    images.push(UiImage {
                        rect_px: img_rect,
                        corner_radius_px: 10.0 * s,
                        width: thumb.width,
                        height: thumb.height,
                        rgba8: thumb.rgba8,
                    });
                    ctx.ui.rounded_outline_gradient(
                        img_rect,
                        10.0 * s,
                        1.2,
                        [0.88, 0.96, 1.0, 0.68],
                        [0.42, 0.68, 1.0, 0.22],
                    );
                    drew_frame = true;
                }
                if !drew_frame {
                    let missing = if self.video_library.get(asset_id).is_some() {
                        format!("视频 {asset_id} 无法生成预览")
                    } else {
                        format!("缺失视频素材 {asset_id} · 导入同名视频后自动恢复画面")
                    };
                    ctx.draw_text_clipped(
                        preview_area[0] + 12.0 * s,
                        preview_area[1] + preview_area[3] * 0.5 - 6.0 * s,
                        9.6 * s,
                        EDITOR_DIM,
                        &missing,
                        preview_area,
                    );
                }
                // Corner badges: frame counter and codec info.
                let badge = format!(
                    "{}/{} · {:.2}s · {}/{}",
                    frame_idx + 1,
                    frame_count,
                    duration_s,
                    container,
                    codec
                );
                let badge_w = ctx.measure(&badge, 9.0 * s) + 16.0 * s;
                let badge_rect = [
                    preview_area[0] + preview_area[2] - badge_w - 8.0 * s,
                    preview_area[1] + 8.0 * s,
                    badge_w,
                    18.0 * s,
                ];
                ctx.ui.rounded_rect_gradient(
                    badge_rect,
                    9.0 * s,
                    [0.10, 0.08, 0.03, 0.78],
                    [0.04, 0.03, 0.01, 0.78],
                );
                ctx.ui.rounded_outline_gradient(
                    badge_rect,
                    9.0 * s,
                    1.0,
                    [1.0, 0.90, 0.58, 0.72],
                    [1.0, 0.74, 0.30, 0.28],
                );
                ctx.draw_text_clipped(
                    badge_rect[0] + 8.0 * s,
                    badge_rect[1] + (badge_rect[3] - 9.0 * s * 1.25) * 0.5,
                    9.0 * s,
                    [1.0, 0.94, 0.72, 1.0],
                    &badge,
                    badge_rect,
                );
                // Transport bar under the preview.
                let bar = [
                    content[0],
                    preview_area[1] + preview_area[3] + 8.0 * s,
                    content[2],
                    6.0 * s,
                ];
                ctx.ui.rounded_rect(bar, 3.0 * s, [0.0, 0.0, 0.0, 0.46]);
                ctx.ui.rounded_outline_gradient(
                    bar,
                    3.0 * s,
                    1.0,
                    [0.0, 0.0, 0.0, 0.45],
                    [1.0, 1.0, 1.0, 0.22],
                );
                if progress > 0.005 {
                    ctx.ui.push_clip(bar);
                    ctx.ui.rounded_rect_gradient(
                        [bar[0], bar[1], (bar[2] * progress).max(bar[3]), bar[3]],
                        3.0 * s,
                        [0.60, 0.90, 1.0, 1.0],
                        [0.20, 0.54, 1.0, 1.0],
                    );
                    ctx.ui.pop_clip();
                }
                let head_x =
                    (bar[0] + bar[2] * progress).clamp(bar[0] + 4.5 * s, bar[0] + bar[2] - 4.5 * s);
                ctx.ui.circle(
                    [head_x, bar[1] + 3.0 * s + 1.0 * s],
                    5.4 * s,
                    [0.0, 0.0, 0.0, 0.35],
                );
                ctx.ui.circle_gradient(
                    [head_x, bar[1] + 3.0 * s],
                    6.0 * s,
                    [1.0; 4],
                    [0.80, 0.87, 0.97, 1.0],
                );
                // Clickable filmstrip beneath the preview.
                let strip_y = bar[1] + bar[3] + 8.0 * s;
                let strip_h = (content[1] + content[3] - strip_y).max(30.0 * s);
                let tiles = 6usize;
                let gap = 4.0 * s;
                let tile_w =
                    ((content[2] - gap * (tiles as f32 - 1.0)) / tiles as f32).max(16.0 * s);
                let thumb_h = (strip_h - 12.0 * s).max(12.0 * s);
                let mut seek_target: Option<f32> = None;
                for tile in 0..tiles {
                    let sample = if tiles <= 1 {
                        0
                    } else {
                        ((tile as f32 / (tiles as f32 - 1.0)) * last_frame as f32).round() as usize
                    };
                    let rect = [
                        content[0] + tile as f32 * (tile_w + gap),
                        strip_y,
                        tile_w,
                        thumb_h,
                    ];
                    let selected_bucket = {
                        let current_bucket = ((frame_idx as f32 / last_frame as f32)
                            * (tiles as f32 - 1.0))
                            .round() as usize;
                        tile == current_bucket
                    };
                    let hovered = rect_contains(rect, ctx.pointer);
                    let clicked = ctx.try_press(0x2B00 + tile as u32, hovered);
                    let tile_r = 9.0 * s;
                    if selected_bucket {
                        ctx.ui
                            .rounded_shadow(rect, tile_r, 6.0 * s, 2.0, [0.22, 0.58, 1.0, 0.38]);
                    }
                    ctx.ui.rounded_rect(rect, tile_r, [0.0, 0.0, 0.0, 0.36]);
                    if let Some(asset) = self.video_library.get(asset_id) {
                        let target_w = (tile_w.round() as u32).clamp(16, 160);
                        let target_h = (thumb_h.round() as u32).clamp(9, 120);
                        if let Some(thumb) = asset.thumbnail_fill(sample, target_w, target_h) {
                            images.push(UiImage {
                                rect_px: rect,
                                corner_radius_px: tile_r,
                                width: thumb.width,
                                height: thumb.height,
                                rgba8: thumb.rgba8,
                            });
                        }
                    }
                    if selected_bucket {
                        ctx.ui.rounded_outline(rect, tile_r, 1.8, ACCENT);
                    } else {
                        ctx.ui.rounded_outline_gradient(
                            rect,
                            tile_r,
                            1.0,
                            [1.0, 1.0, 1.0, if hovered { 0.72 } else { 0.42 }],
                            [1.0, 1.0, 1.0, 0.12],
                        );
                    }
                    let label = format!("{}", sample + 1);
                    ctx.draw_text_clipped(
                        rect[0] + 5.0 * s,
                        rect[1] + rect[3] - 13.0 * s,
                        8.4 * s,
                        [0.98, 0.99, 1.0, 1.0],
                        &label,
                        rect,
                    );
                    if clicked {
                        seek_target = Some(tile as f32 / (tiles as f32 - 1.0));
                    }
                }
                if let Some(progress) = seek_target {
                    self.hall.video_seek(progress);
                    self.status = format!("视频拖动到 {:.0}%", progress * 100.0);
                }
            }
            ExhibitKind::Model(stage) => {
                // Stylised 3D showcase: floor grid + orbiting emissive bodies.
                let center = [
                    content[0] + content[2] * 0.5,
                    content[1] + content[3] * 0.52,
                ];
                let radius_x = content[2] * 0.30;
                let radius_y = content[3] * 0.20;
                for ring in 0..4 {
                    let t = ring as f32 / 3.0;
                    let rr = 0.35 + t * 0.65;
                    let y = center[1] + radius_y * 0.9 * rr;
                    ctx.ui.rounded_rect_gradient(
                        [center[0] - radius_x * rr, y, radius_x * 2.0 * rr, 1.2],
                        0.6,
                        [1.0, 1.0, 1.0, 0.20 - t * 0.04],
                        [1.0, 1.0, 1.0, 0.02],
                    );
                }
                let spin = self.time_s * 0.35;
                let bodies: Vec<(f32, f32, f32, [f32; 3])> = match stage {
                    crate::exhibit::ModelStageId::Sentinels => (0..5)
                        .map(|index| {
                            let angle = spin + index as f32 * std::f32::consts::TAU / 5.0;
                            (
                                angle.cos() * 0.78,
                                angle.sin() * 0.62,
                                12.0,
                                [0.45, 0.80, 1.0],
                            )
                        })
                        .collect(),
                    crate::exhibit::ModelStageId::Orbit => (0..6)
                        .map(|index| {
                            let angle = spin * 1.4 + index as f32 * std::f32::consts::TAU / 6.0;
                            (
                                angle.cos() * 0.86,
                                angle.sin() * 0.70,
                                10.0,
                                if index % 2 == 0 {
                                    [1.0, 0.80, 0.42]
                                } else {
                                    [0.66, 0.56, 1.0]
                                },
                            )
                        })
                        .collect(),
                    crate::exhibit::ModelStageId::Duo => vec![
                        (-0.42 + spin.sin() * 0.06, 0.08, 20.0, [0.45, 0.80, 1.0]),
                        (0.40 - spin.sin() * 0.06, 0.14, 18.0, [1.0, 0.80, 0.42]),
                        (
                            (spin + 0.4).cos() * 0.78,
                            (spin + 0.4).sin() * 0.62,
                            8.0,
                            [0.66, 0.56, 1.0],
                        ),
                        (
                            (spin + 2.4).cos() * 0.80,
                            (spin + 2.4).sin() * 0.64,
                            7.0,
                            [0.50, 0.94, 0.72],
                        ),
                        (
                            (spin + 4.5).cos() * 0.74,
                            (spin + 4.5).sin() * 0.60,
                            7.0,
                            [1.0, 0.56, 0.72],
                        ),
                    ],
                };
                for (bx, by, size, color) in bodies {
                    let x = center[0] + bx * radius_x;
                    let y = center[1] + by * radius_y - 6.0 * s;
                    let extent = size * 2.2 * s;
                    ctx.ui
                        .circle([x, y], extent * 1.55, [color[0], color[1], color[2], 0.08]);
                    ctx.ui
                        .circle([x, y], extent * 1.05, [color[0], color[1], color[2], 0.16]);
                    ctx.ui
                        .circle([x, y], extent * 0.62, [color[0], color[1], color[2], 0.34]);
                    ctx.ui
                        .circle([x, y + extent * 0.12], extent * 0.36, [0.0, 0.0, 0.0, 0.32]);
                    ctx.ui.circle_gradient(
                        [x, y],
                        extent * 0.36,
                        [
                            (color[0] * 0.55 + 0.45).min(1.0),
                            (color[1] * 0.55 + 0.45).min(1.0),
                            (color[2] * 0.55 + 0.45).min(1.0),
                            1.0,
                        ],
                        [color[0] * 0.72, color[1] * 0.72, color[2] * 0.78, 1.0],
                    );
                }
                let title = format!("{} · {}", stage.label_cn(), stage.label_en());
                ctx.draw_text_clipped(
                    content[0],
                    content[1] + content[3] - 36.0 * s,
                    10.4 * s,
                    [0.99, 0.995, 1.0, 1.0],
                    &title,
                    [
                        content[0],
                        content[1] + content[3] - 38.0 * s,
                        content[2],
                        14.0 * s,
                    ],
                );
                let mut line_y = content[1] + content[3] - 20.0 * s;
                for line in wrap_text(ctx, stage.description_cn(), 9.2 * s, content[2], 2) {
                    ctx.draw_text_clipped(
                        content[0],
                        line_y,
                        9.2 * s,
                        [0.80, 0.87, 0.97, 1.0],
                        &line,
                        [content[0], line_y, content[2], 12.0 * s],
                    );
                    line_y += 11.5 * s;
                }
            }
        }
        ctx.ui.pop_clip();
    }

    fn paint_showcase_card(&mut self, ctx: &mut PaintCtx<'_>, layout: &StageLayout) {
        let panel = layout.right;
        let s = layout.scale;
        Self::paint_panel_backdrop(ctx, panel, s);
        if self.showcase_action.is_some() {
            self.paint_motion_panel(ctx, layout);
        } else {
            self.paint_showcase_overview(ctx, layout);
        }
        let _ = panel;
    }

    fn paint_showcase_overview(&mut self, ctx: &mut PaintCtx<'_>, layout: &StageLayout) {
        let s = layout.scale;
        let has_font = ctx.has_font;
        let panel = layout.right;
        let [px, py, pw, ph] = panel;
        let pad = 12.0 * s;
        let ix = px + pad;
        let iw = pw - 2.0 * pad;
        let bottom = py + ph - pad;
        let mut cy = py + pad;
        ctx.draw_text(
            ix,
            cy,
            10.0 * s,
            EDITOR_ACCENT,
            if has_font {
                "展台 Showcase"
            } else {
                "SHOWCASE"
            },
        );
        cy += 15.0 * s;
        let selected_item = self
            .selected_asset
            .as_deref()
            .and_then(|id| self.catalog.iter().find(|item| item.id == id))
            .cloned();
        let title = selected_item
            .as_ref()
            .map(|item| item.name_cn.as_str())
            .unwrap_or("3D 展台");
        ctx.draw_text_clipped(ix, cy, 14.5 * s, EDITOR_TEXT, title, [ix, cy, iw, 19.0 * s]);
        cy += 20.0 * s;
        let subtitle = selected_item
            .as_ref()
            .map(|item| item.subtitle_cn.clone())
            .unwrap_or_else(|| "3D 纯黑展台 · 实时展示".to_owned());
        ctx.draw_text_clipped(
            ix,
            cy,
            9.5 * s,
            EDITOR_DIM,
            &subtitle,
            [ix, cy, iw, 13.0 * s],
        );
        cy += 15.0 * s;
        ctx.ui.rect([ix, cy, iw, 1.0], [1.0, 1.0, 1.0, 0.12]);
        cy += 8.0 * s;
        if let Some(item) = &selected_item {
            for line in wrap_text(ctx, &item.desc_cn, 10.5 * s, iw, 4) {
                ctx.draw_text_clipped(ix, cy, 10.5 * s, EDITOR_DIM, &line, panel);
                cy += 15.0 * s;
            }
            cy += 6.0 * s;
        }
        ctx.draw_text(
            ix,
            cy,
            10.0 * s,
            EDITOR_DIM,
            if has_font {
                "展台操作"
            } else {
                "STAGE CONTROLS"
            },
        );
        cy += 15.0 * s;
        let lines: &[&str] = if has_font {
            &[
                "· 左侧点「动作」一步播放 3D 动效并打开时间轴",
                "· 时间轴逐帧 / 循环 / 倍速 / 弹簧响应阻尼",
                "· 左侧点「展台」一步切换 3D 展陈构图",
                "· 顶部切回「编辑」拖动/旋转/缩放角色",
            ]
        } else {
            &[
                "PICK ACTION TO PLAY 3D MOTION",
                "PICK STAGE TO SWITCH 3D LINEUP",
                "TOGGLE EDIT TO MOVE ACTORS",
            ]
        };
        for line in lines {
            ctx.draw_text_clipped(ix, cy, 10.0 * s, EDITOR_DIM, line, panel);
            cy += 15.0 * s;
        }
        let help_top = cy + 4.0 * s;
        let help_h = 46.0 * s;
        if help_top + help_h <= bottom {
            let help = [ix, help_top, iw, help_h];
            ctx.ui.rect(help, [0.0, 0.0, 0.0, 0.18]);
            ctx.ui.outline(help, [1.0, 1.0, 1.0, 0.14]);
            let px = 9.5 * s;
            let lines: [String; 2] = if has_font {
                [
                    format!(
                        "3D 物体 {} · 动作展台 {}",
                        self.actors.len(),
                        self.showcase_motion.preset().label()
                    ),
                    "纯黑舞台实时渲染 · 低动效遵守无障碍".to_owned(),
                ]
            } else {
                [
                    format!("3D OBJECTS {}", self.actors.len()),
                    "LIVE 3D STAGE".to_owned(),
                ]
            };
            let mut ly = help_top + 6.0 * s;
            for (index, line) in lines.iter().enumerate() {
                ctx.draw_text_clipped(
                    help[0] + 7.0 * s,
                    ly,
                    px,
                    if index == 0 {
                        EDITOR_ACCENT
                    } else {
                        EDITOR_DIM
                    },
                    line,
                    help,
                );
                ly += px * 1.55;
            }
        }
    }

    fn paint_motion_panel(&mut self, ctx: &mut PaintCtx<'_>, layout: &StageLayout) {
        let base_s = layout.scale;
        let has_font = ctx.has_font;
        let panel = layout.right;
        let [px, py, pw, ph] = panel;
        let avail = (ph - 24.0 * base_s).max(1.0);
        let fit = (avail / (310.0 * base_s)).clamp(0.78, 1.0);
        let s = base_s * fit;
        let pad = 12.0 * s;
        let ix = px + pad;
        let iw = pw - 2.0 * pad;
        let bottom = py + ph - pad;
        let mut cy = py + pad;
        ctx.draw_text(
            ix,
            cy,
            10.0 * s,
            EDITOR_ACCENT,
            if has_font {
                "动作展台 · 3D Motion"
            } else {
                "3D MOTION STAGE"
            },
        );
        cy += 15.0 * s;
        let mut active_preset = self.showcase_motion.preset();
        let title = format!(
            "{} {}",
            motion_label(active_preset, has_font),
            active_preset.label()
        );
        ctx.draw_text_clipped(
            ix,
            cy,
            14.5 * s,
            EDITOR_TEXT,
            &title,
            [ix, cy, iw, 19.0 * s],
        );
        cy += 20.0 * s;
        ctx.draw_text_clipped(
            ix,
            cy,
            9.5 * s,
            EDITOR_DIM,
            if has_font {
                "时间轴逐帧 · 弹簧保留速度可中断/反向"
            } else {
                "TIMELINE SCRUB · INTERRUPTIBLE SPRINGS"
            },
            [ix, cy, iw, 13.0 * s],
        );
        cy += 15.0 * s;
        ctx.ui.rect([ix, cy, iw, 1.0], [1.0, 1.0, 1.0, 0.12]);
        cy += 7.0 * s;

        let pgap = 3.0 * s;
        let bw = (iw - 2.0 * pgap) / 3.0;
        let bh = 22.0 * s;
        for (index, preset) in MotionPresetId::ALL.into_iter().enumerate() {
            let col = index % 3;
            let row = index / 3;
            let rect = [
                ix + col as f32 * (bw + pgap),
                cy + row as f32 * (bh + pgap),
                bw,
                bh,
            ];
            if ctx.button(
                0x400 + index as u32,
                rect,
                motion_label(preset, has_font),
                active_preset == preset,
                10.5 * s,
            ) {
                self.showcase_motion.set_preset(preset);
                self.showcase_motion.set_loop(true);
                self.showcase_motion.trigger();
                self.showcase_action = Some(preset);
                self.selected_asset =
                    Some(format!("motion.{}", preset.label().to_ascii_lowercase()));
                self.status = format!("展台动效 · {}", preset.label());
                active_preset = preset;
            }
        }
        cy += 2.0 * (bh + pgap) + 4.0 * s;

        let ctrl_h = 23.0 * s;
        let cgap = 4.0 * s;
        let loop_w = 56.0 * s;
        let reset_w = 42.0 * s;
        let speed_w = ((iw - loop_w - reset_w - 4.0 * cgap) / 3.0).max(18.0 * s);
        let mut bx = ix;
        let loop_on = self.showcase_motion.loop_enabled();
        let loop_label = if has_font {
            if loop_on { "循环 开" } else { "循环 关" }
        } else {
            "LOOP"
        };
        if ctx.button(
            0x410,
            [bx, cy, loop_w, ctrl_h],
            loop_label,
            loop_on,
            10.5 * s,
        ) {
            self.showcase_motion.set_loop(!loop_on);
        }
        bx += loop_w + cgap;
        let speed_now = self.showcase_motion.speed();
        for (index, speed) in [0.5_f32, 1.0, 2.0].into_iter().enumerate() {
            let label = format!("{speed:.1}x");
            if ctx.button(
                0x411 + index as u32,
                [bx, cy, speed_w, ctrl_h],
                &label,
                (speed_now - speed).abs() < 0.01,
                10.5 * s,
            ) {
                self.showcase_motion.set_speed(speed);
            }
            bx += speed_w + cgap;
        }
        if ctx.button(
            0x414,
            [bx, cy, reset_w, ctrl_h],
            if has_font { "重播" } else { "RESET" },
            false,
            10.5 * s,
        ) {
            self.showcase_motion.reset_tuning();
            self.showcase_motion.set_speed(1.0);
            self.showcase_motion.set_loop(true);
            self.showcase_motion.trigger();
            self.status = "动效已还原并重播".to_owned();
        }
        cy += ctrl_h + 7.0 * s;

        let mut progress = self.showcase_motion.progress();
        if ctx.slider_row(
            0x420,
            [ix, cy, iw, 27.0 * s],
            if has_font {
                "时间轴 Timeline"
            } else {
                "TIMELINE"
            },
            &mut progress,
            0.0,
            1.0,
            ValueFormat::Percent,
            s,
        ) {
            self.showcase_motion.set_scrub(progress);
        }
        cy += 27.0 * s;

        let graph = [ix, cy, iw, 52.0 * s];
        ctx.ui.rect(graph, [0.0, 0.0, 0.0, 0.26]);
        ctx.ui.outline(graph, [1.0, 1.0, 1.0, 0.18]);
        let max_v = 1.25_f32;
        let baseline = graph[1] + graph[3] - 4.0 * s;
        let span = (graph[3] - 8.0 * s).max(4.0 * s);
        let y_one = baseline - (1.0 / max_v) * span;
        ctx.ui.rect(
            [graph[0] + 2.0 * s, y_one, graph[2] - 4.0 * s, 1.0],
            [1.0, 1.0, 1.0, 0.16],
        );
        let samples = 36;
        let bar_step = (graph[2] - 8.0 * s) / samples as f32;
        let engine = self.showcase_motion.engine();
        for sample_index in 0..samples {
            let t = sample_index as f32 / (samples - 1) as f32;
            let v = engine.sample(t).clamp(0.0, max_v);
            let bar_h = (v / max_v) * span;
            let bx = graph[0] + 4.0 * s + sample_index as f32 * bar_step;
            ctx.ui.rect(
                [bx, baseline - bar_h, (bar_step * 0.65).max(1.0), bar_h],
                [ACCENT[0], ACCENT[1], ACCENT[2], 0.55],
            );
        }
        let head = self.showcase_motion.progress().clamp(0.0, 1.0);
        let hx = graph[0] + 4.0 * s + head * (graph[2] - 8.0 * s);
        ctx.ui.rect(
            [hx - s, graph[1] + 2.0 * s, 2.0 * s, graph[3] - 4.0 * s],
            EDITOR_TEXT,
        );
        cy += graph[3] + 6.0 * s;

        if active_preset.is_spring() {
            let (mut response, mut damping) = self.showcase_motion.tuning();
            let row_h = 26.0 * s;
            if ctx.slider_row(
                0x430,
                [ix, cy, iw, row_h],
                if has_font {
                    "响应 Response"
                } else {
                    "RESPONSE"
                },
                &mut response,
                0.08,
                1.5,
                ValueFormat::Float2,
                s,
            ) {
                self.showcase_motion.set_tuning(response, damping);
            }
            cy += row_h;
            if ctx.slider_row(
                0x431,
                [ix, cy, iw, row_h],
                if has_font {
                    "阻尼 Damping"
                } else {
                    "DAMPING"
                },
                &mut damping,
                0.1,
                1.5,
                ValueFormat::Float2,
                s,
            ) {
                self.showcase_motion.set_tuning(response, damping);
            }
            cy += row_h;
        } else {
            ctx.draw_text_clipped(
                ix,
                cy,
                10.0 * s,
                EDITOR_DIM,
                if has_font {
                    "曲线缓动无弹簧参数；切弹簧预设可调响应/阻尼"
                } else {
                    "CURVE PRESET: NO SPRING TUNING"
                },
                [ix, cy, iw, 22.0 * s],
            );
            cy += 24.0 * s;
        }
        cy += 2.0 * s;
        let value = self.showcase_motion.value();
        let engine = self.showcase_motion.engine();
        let mode_note = if self.showcase_motion.scrub().is_some() {
            if has_font { "时间轴预览" } else { "SCRUB" }
        } else if self.accessibility.reduce_motion {
            if has_font {
                "低动效: 立即跳转"
            } else {
                "REDUCED"
            }
        } else if self.showcase_motion.loop_enabled() {
            if has_font { "循环" } else { "LOOP" }
        } else if has_font {
            "单次"
        } else {
            "ONCE"
        };
        let readout = if has_font {
            format!(
                "值 {:.2} · 速度 {:+.2} · 进度 {:.0}% · {}",
                value,
                engine.velocity(),
                self.showcase_motion.progress() * 100.0,
                mode_note
            )
        } else {
            format!(
                "VAL {:.2}  VEL {:+.2}  {:.0}%  {}",
                value,
                engine.velocity(),
                self.showcase_motion.progress() * 100.0,
                mode_note
            )
        };
        ctx.draw_text_clipped(
            ix,
            cy,
            10.0 * s,
            EDITOR_ACCENT,
            &readout,
            [ix, cy, iw, 14.0 * s],
        );
        cy += 16.0 * s;
        if cy + 14.0 * s <= bottom {
            ctx.draw_text_clipped(
                ix,
                cy,
                9.5 * s,
                EDITOR_DIM,
                if has_font {
                    "低动效开启时立即到终值并停止循环"
                } else {
                    "REDUCED MOTION JUMPS TO TARGET"
                },
                [ix, cy, iw, 14.0 * s],
            );
        }
    }

    fn paint_bottom_bar(&self, ctx: &mut PaintCtx<'_>, layout: &StageLayout) {
        let s = layout.scale;
        let has_font = ctx.has_font;
        let rect = layout.bottom;
        Self::paint_panel_backdrop(ctx, rect, s);
        let [x, y, w, h] = rect;
        let px = 10.5 * s;
        let text_y = y + (h - px * 1.25) * 0.5;
        let right = if has_font {
            format!(
                "3D 物体 {} · {} · 低动效 {}",
                self.actors.len(),
                self.mode.label(true),
                if self.accessibility.reduce_motion {
                    "开"
                } else {
                    "关"
                }
            )
        } else {
            format!("3D OBJECTS {}", self.actors.len())
        };
        let right_w = ctx.measure(&right, 9.5 * s);
        ctx.draw_text(
            x + w - right_w - 10.0 * s,
            y + (h - 9.5 * s * 1.25) * 0.5,
            9.5 * s,
            EDITOR_DIM,
            &right,
        );
        let clip = [x + 6.0 * s, y, (w - right_w - 28.0 * s).max(20.0 * s), h];
        let status = if self.status.is_empty() {
            "就绪 · 点击 3D 角色选中，左侧点物资一步应用"
        } else {
            self.status.as_str()
        };
        ctx.draw_text_clipped(x + 10.0 * s, text_y, px, EDITOR_TEXT, status, clip);
    }

    fn paint_stage_overlay(&self, ctx: &mut PaintCtx<'_>, layout: &StageLayout) {
        let s = layout.scale;
        let has_font = ctx.has_font;
        let target = match self.mode {
            EditorMode::Edit => self.selected_actor_ref(),
            EditorMode::Showcase if self.showcase_action.is_some() => {
                self.selected_actor_ref().or_else(|| {
                    self.actors
                        .iter()
                        .find(|actor| Some(actor.id) == self.showcase_actor_id())
                })
            }
            EditorMode::Showcase | EditorMode::Exhibit => None,
        };
        let Some(actor) = target else {
            return;
        };
        let Some((center, radius, _dist)) = actor_screen_geometry(actor, &self.camera, layout)
        else {
            return;
        };
        if Self::over_ui(layout, center) {
            return;
        }
        let [cx, cy] = center;
        let th = 2.0 * s;
        let arm = (radius * 0.34).clamp(8.0 * s, 18.0 * s);
        let corners = [
            (cx - radius, cy - radius, 1.0, 1.0),
            (cx + radius, cy - radius, -1.0, 1.0),
            (cx - radius, cy + radius, 1.0, -1.0),
            (cx + radius, cy + radius, -1.0, -1.0),
        ];
        for (x, y, sx, sy) in corners {
            let hx = if sx > 0.0 { x } else { x - arm };
            let vy = if sy > 0.0 { y } else { y - arm };
            ctx.ui.rect([hx, y - th * 0.5, arm, th], ACCENT);
            ctx.ui.rect([x - th * 0.5, vy, th, arm], ACCENT);
        }
        if self.mode == EditorMode::Edit {
            let axis_x = (radius * 0.95).clamp(26.0 * s, 56.0 * s);
            let axis_y = (radius * 0.95).clamp(26.0 * s, 56.0 * s);
            ctx.ui
                .rect([cx, cy - th * 0.5, axis_x, th], [1.0, 0.42, 0.42, 0.95]);
            ctx.ui.rect(
                [cx + axis_x - 3.0 * s, cy - 3.0 * s, 6.0 * s, 6.0 * s],
                [1.0, 0.42, 0.42, 1.0],
            );
            ctx.ui.rect(
                [cx - th * 0.5, cy - axis_y, th, axis_y],
                [0.45, 1.0, 0.58, 0.95],
            );
            ctx.ui.rect(
                [cx - 3.0 * s, cy - axis_y - 3.0 * s, 6.0 * s, 6.0 * s],
                [0.45, 1.0, 0.58, 1.0],
            );
        }
        let chip = if self.mode == EditorMode::Showcase {
            format!(
                "展台 · {} · v={:.2}",
                self.showcase_motion.preset().label(),
                self.showcase_motion.value()
            )
        } else if has_font {
            format!(
                "{} · x {:.0} y {:.0} · {:.2}x · {:.0}°",
                actor.name, actor.position_mm[0], actor.position_mm[1], actor.scale, actor.yaw_deg
            )
        } else {
            format!("{} · {:.2}x", actor.name, actor.scale)
        };
        let px = 9.5 * s;
        let tw = ctx.measure(&chip, px);
        let chip_w = tw + 12.0 * s;
        let chip_y = (cy - radius - 24.0 * s).max(layout.top_bar[1] + layout.top_bar[3] + 4.0 * s);
        let open_left = layout.left[0] + layout.left[2] + 4.0 * s;
        let open_right = layout.right[0] - 4.0 * s;
        let chip_x = (cx - chip_w * 0.5).clamp(open_left, (open_right - chip_w).max(open_left));
        let chip_rect = [chip_x, chip_y, chip_w, 19.0 * s];
        ctx.ui.rect(chip_rect, [0.0, 0.0, 0.0, 0.62]);
        ctx.ui
            .outline(chip_rect, [ACCENT[0], ACCENT[1], ACCENT[2], 0.65]);
        ctx.draw_text_clipped(
            chip_rect[0] + 6.0 * s,
            chip_rect[1] + (chip_rect[3] - px * 1.25) * 0.5,
            px,
            EDITOR_TEXT,
            &chip,
            chip_rect,
        );
    }
}

fn draw_rect_line(
    ctx: &mut PaintCtx<'_>,
    a: [f32; 2],
    b: [f32; 2],
    thickness: f32,
    color: [f32; 4],
) {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let length = (dx * dx + dy * dy).sqrt();
    let thickness = thickness.max(1.0);
    if length < 0.2 {
        ctx.ui.rect(
            [
                a[0] - thickness * 0.5,
                a[1] - thickness * 0.5,
                thickness,
                thickness,
            ],
            color,
        );
        return;
    }
    let steps = ((length / (thickness * 0.45).max(1.0)).ceil() as usize).clamp(1, 220);
    for step in 0..=steps {
        let u = step as f32 / steps as f32;
        let x = a[0] + dx * u;
        let y = a[1] + dy * u;
        ctx.ui.rect(
            [
                x - thickness * 0.5,
                y - thickness * 0.5,
                thickness,
                thickness,
            ],
            color,
        );
    }
}

fn fill_polygon(ctx: &mut PaintCtx<'_>, points: &[[f32; 2]], color: [f32; 4]) {
    if points.len() < 3 {
        return;
    }
    let min_y = points.iter().map(|p| p[1]).fold(f32::INFINITY, f32::min);
    let max_y = points
        .iter()
        .map(|p| p[1])
        .fold(f32::NEG_INFINITY, f32::max);
    let mut y = min_y;
    let mut guard = 0usize;
    while y <= max_y && guard < 400 {
        let mut xs: Vec<f32> = Vec::new();
        for index in 0..points.len() {
            let a = points[index];
            let b = points[(index + 1) % points.len()];
            let crosses = (a[1] <= y && b[1] > y) || (b[1] <= y && a[1] > y);
            if crosses {
                let t = (y - a[1]) / (b[1] - a[1]);
                xs.push(a[0] + (b[0] - a[0]) * t);
            }
        }
        xs.sort_by(f32::total_cmp);
        for pair in xs.as_chunks::<2>().0 {
            let width = pair[1] - pair[0];
            if width > 0.2 {
                ctx.ui.rect([pair[0], y, width, 1.15], color);
            }
        }
        y += 1.0;
        guard += 1;
    }
}

/// Paints primitives from the shared 24×24 icon grid into `rect`.
fn draw_icon_shapes(
    ctx: &mut PaintCtx<'_>,
    shapes: &[IconShape],
    rect: [f32; 4],
    color: [f32; 4],
    stroke_design: f32,
    filled: bool,
) {
    let side = rect[2].min(rect[3]);
    if side < 2.0 {
        return;
    }
    let ox = rect[0] + (rect[2] - side) * 0.5;
    let oy = rect[1] + (rect[3] - side) * 0.5;
    let unit = side / 24.0;
    let map = |x: f32, y: f32| -> [f32; 2] { [ox + x * unit, oy + y * unit] };
    let thickness = (stroke_design * unit).max(1.0);
    for shape in shapes {
        match *shape {
            IconShape::Line(x0, y0, x1, y1) => {
                draw_rect_line(ctx, map(x0, y0), map(x1, y1), thickness, color);
            }
            IconShape::Circle { cx, cy, r, fill } => {
                let c = map(cx, cy);
                let radius = r * unit;
                if fill || filled {
                    let mut dy = -radius;
                    let mut guard = 0usize;
                    while dy <= radius && guard < 300 {
                        let half = (radius * radius - dy * dy).max(0.0).sqrt();
                        if half > 0.2 {
                            ctx.ui
                                .rect([c[0] - half, c[1] + dy, half * 2.0, 1.1], color);
                        }
                        dy += 1.0;
                        guard += 1;
                    }
                } else {
                    let circumference = std::f32::consts::TAU * radius;
                    let segments = ((circumference / (thickness * 0.45).max(1.0)).ceil() as usize)
                        .clamp(18, 160);
                    for step in 0..segments {
                        let angle = std::f32::consts::TAU * step as f32 / segments as f32;
                        let x = c[0] + angle.cos() * radius;
                        let y = c[1] + angle.sin() * radius;
                        ctx.ui.rect(
                            [
                                x - thickness * 0.5,
                                y - thickness * 0.5,
                                thickness,
                                thickness,
                            ],
                            color,
                        );
                    }
                }
            }
            IconShape::Rect { x, y, w, h, fill } => {
                let a = map(x, y);
                let b = map(x + w, y + h);
                if fill || filled {
                    ctx.ui.rect([a[0], a[1], b[0] - a[0], b[1] - a[1]], color);
                } else {
                    let corners = [a, [b[0], a[1]], b, [a[0], b[1]]];
                    for index in 0..4 {
                        draw_rect_line(
                            ctx,
                            corners[index],
                            corners[(index + 1) % 4],
                            thickness,
                            color,
                        );
                    }
                }
            }
            IconShape::Poly {
                points,
                closed,
                fill,
            } => {
                let mapped: Vec<[f32; 2]> = points.iter().map(|&(x, y)| map(x, y)).collect();
                if (fill || filled) && closed {
                    fill_polygon(ctx, &mapped, color);
                }
                let edges = if closed {
                    mapped.len()
                } else {
                    mapped.len().saturating_sub(1)
                };
                for index in 0..edges {
                    draw_rect_line(
                        ctx,
                        mapped[index],
                        mapped[(index + 1) % mapped.len()],
                        thickness,
                        color,
                    );
                }
            }
        }
    }
}

/// Material preset accent palette `(body, highlight)` used by hall previews.
fn preset_palette(preset: GlassPresetId) -> ([f32; 3], [f32; 3]) {
    match preset {
        GlassPresetId::Regular => ([0.20, 0.46, 0.86], [0.52, 0.80, 1.0]),
        GlassPresetId::Clear => ([0.24, 0.64, 0.78], [0.76, 0.96, 1.0]),
        GlassPresetId::Tinted => ([0.62, 0.26, 0.78], [0.94, 0.62, 1.0]),
        GlassPresetId::HighContrast => ([0.82, 0.52, 0.12], [1.0, 0.84, 0.42]),
    }
}

/// Draws a compact representative preview of a component in one state.
#[allow(clippy::too_many_arguments)]
fn paint_hall_component_widget(
    ctx: &mut PaintCtx<'_>,
    rect: [f32; 4],
    component: ComponentId,
    state: ComponentState,
    s: f32,
    has_font: bool,
    phase: f32,
) {
    let (fill, outline, content_alpha) = match state {
        ComponentState::Default => ([1.0, 1.0, 1.0, 0.085], [1.0, 1.0, 1.0, 0.27], 0.92),
        ComponentState::Hover => ([1.0, 1.0, 1.0, 0.17], [0.72, 0.90, 1.0, 0.85], 1.0),
        ComponentState::Pressed => (
            [0.0, 0.0, 0.0, 0.34],
            [ACCENT[0], ACCENT[1], ACCENT[2], 0.75],
            0.95,
        ),
        ComponentState::Focus => (
            [0.08, 0.16, 0.28, 0.55],
            [ACCENT[0], ACCENT[1], ACCENT[2], 1.0],
            1.0,
        ),
        ComponentState::Disabled => ([1.0, 1.0, 1.0, 0.035], [1.0, 1.0, 1.0, 0.10], 0.38),
        ComponentState::Loading => ([0.10, 0.18, 0.28, 0.50], [0.62, 0.82, 1.0, 0.62], 0.90),
        ComponentState::Error => ([0.30, 0.07, 0.08, 0.50], [1.0, 0.42, 0.42, 0.95], 0.95),
        ComponentState::Selected => ([ACCENT[0], ACCENT[1], ACCENT[2], 0.30], ACCENT, 1.0),
    };
    let lift = |color: [f32; 4], amount: f32| -> [f32; 4] {
        [
            (color[0] + amount).min(1.0),
            (color[1] + amount).min(1.0),
            (color[2] + amount).min(1.0),
            color[3],
        ]
    };
    let dim_color = |color: [f32; 4]| -> [f32; 4] {
        [color[0] * 0.62, color[1] * 0.62, color[2] * 0.70, color[3]]
    };
    let pad_x = (rect[2] * 0.14).max(6.0 * s);
    let inner_x = rect[0] + pad_x;
    let inner_w = (rect[2] - 2.0 * pad_x).max(12.0 * s);
    let inner_y = rect[1] + rect[3] * 0.18;
    let inner_h = (rect[3] * 0.64).max(10.0 * s);
    let pressed_dy = if state == ComponentState::Pressed {
        1.2 * s
    } else {
        0.0
    };
    let content = [0.96, 0.98, 1.0, content_alpha];
    let dim = [0.80, 0.86, 0.95, content_alpha * 0.85];
    if state == ComponentState::Focus {
        let ring = [
            inner_x - 4.0 * s,
            inner_y - 4.0 * s,
            inner_w + 8.0 * s,
            inner_h + 8.0 * s,
        ];
        ctx.ui
            .rounded_rect(ring, 12.0 * s, [ACCENT[0], ACCENT[1], ACCENT[2], 0.12]);
        ctx.ui.rounded_outline(
            ring,
            12.0 * s,
            1.6 * s,
            [ACCENT[0], ACCENT[1], ACCENT[2], 0.72],
        );
    }
    match component {
        ComponentId::Button => {
            let w = inner_w * 0.82;
            let h = (inner_h * 0.62).max(12.0 * s);
            let b = [
                inner_x + (inner_w - w) * 0.5,
                inner_y + (inner_h - h) * 0.5 + pressed_dy,
                w,
                h,
            ];
            let r = h * 0.44;
            if state != ComponentState::Disabled {
                let glow = if state == ComponentState::Selected || state == ComponentState::Focus {
                    [ACCENT[0], ACCENT[1], ACCENT[2], 0.36]
                } else {
                    [0.0, 0.0, 0.0, 0.32]
                };
                ctx.ui.rounded_shadow(
                    b,
                    r,
                    if state == ComponentState::Pressed {
                        3.0 * s
                    } else {
                        6.0 * s
                    },
                    if state == ComponentState::Pressed {
                        0.6
                    } else {
                        1.8 * s
                    },
                    glow,
                );
            }
            ctx.ui
                .rounded_rect_gradient(b, r, lift(fill, 0.09), dim_color(fill));
            ctx.ui.rounded_rect_gradient(
                [
                    b[0] + r * 0.55,
                    b[1] + 1.0 * s,
                    (b[2] - r * 1.1).max(1.0),
                    (b[3] * 0.42).max(1.0),
                ],
                r * 0.55,
                [
                    1.0,
                    1.0,
                    1.0,
                    if state == ComponentState::Disabled {
                        0.03
                    } else {
                        0.20
                    },
                ],
                [1.0, 1.0, 1.0, 0.0],
            );
            ctx.ui
                .rounded_outline_gradient(b, r, 1.2 * s, lift(outline, 0.18), dim_color(outline));
            let label = if has_font { "确认操作" } else { "ACTION" };
            let tw = ctx.measure(label, 10.4 * s);
            ctx.draw_text_clipped(
                b[0] + (b[2] - tw).max(0.0) * 0.5,
                b[1] + (b[3] - 10.4 * s * 1.25) * 0.5,
                10.4 * s,
                content,
                label,
                b,
            );
        }
        ComponentId::Toggle => {
            let w = inner_w * 0.58;
            let h = (inner_h * 0.46).max(11.0 * s);
            let track = [
                inner_x + (inner_w - w) * 0.5,
                inner_y + (inner_h - h) * 0.5 + pressed_dy,
                w,
                h,
            ];
            let on = matches!(
                state,
                ComponentState::Selected | ComponentState::Focus | ComponentState::Hover
            );
            let r = h * 0.5;
            if on {
                ctx.ui.rounded_shadow(
                    track,
                    r,
                    5.0 * s,
                    1.2,
                    [ACCENT[0], ACCENT[1], ACCENT[2], 0.34],
                );
                ctx.ui.rounded_rect_gradient(
                    track,
                    r,
                    [0.54, 0.86, 1.0, 0.96],
                    [0.18, 0.50, 1.0, 0.94],
                );
            } else {
                ctx.ui
                    .rounded_rect_gradient(track, r, lift(fill, 0.04), dim_color(fill));
            }
            ctx.ui.rounded_outline_gradient(
                track,
                r,
                1.1 * s,
                lift(outline, 0.16),
                dim_color(outline),
            );
            let knob = h * 0.76;
            let kx = if on {
                track[0] + w - knob - h * 0.12
            } else {
                track[0] + h * 0.12
            };
            let center = [kx + knob * 0.5, track[1] + h * 0.5];
            ctx.ui.circle(
                [center[0], center[1] + 1.0 * s],
                knob * 0.5 + 0.3 * s,
                [0.0, 0.0, 0.0, 0.34],
            );
            ctx.ui.circle_gradient(
                center,
                knob * 0.5,
                [1.0, 1.0, 1.0, content_alpha.max(0.5)],
                [0.80, 0.86, 0.96, content_alpha.max(0.5)],
            );
        }
        ComponentId::Slider => {
            let track_y = inner_y + inner_h * 0.5 + pressed_dy;
            let track_h = 4.6 * s;
            let track = [inner_x, track_y - track_h * 0.5, inner_w, track_h];
            let tr = track_h * 0.5;
            ctx.ui
                .rounded_rect_gradient(track, tr, [0.0, 0.0, 0.0, 0.46], [0.0, 0.0, 0.0, 0.26]);
            ctx.ui.rounded_outline_gradient(
                track,
                tr,
                1.0,
                [0.0, 0.0, 0.0, 0.42],
                [1.0, 1.0, 1.0, 0.22],
            );
            let fraction = match state {
                ComponentState::Error => 0.28,
                ComponentState::Selected => 1.0,
                _ => 0.62,
            };
            let (top, bottom) = if state == ComponentState::Error {
                ([1.0, 0.62, 0.56, 1.0], [1.0, 0.32, 0.32, 1.0])
            } else {
                (
                    [outline[0] * 0.6 + 0.35, outline[1] * 0.6 + 0.30, 1.0, 1.0],
                    [outline[0] * 0.82, outline[1] * 0.82, outline[2], 1.0],
                )
            };
            if fraction > 0.01 {
                ctx.ui.push_clip(track);
                ctx.ui.rounded_rect_gradient(
                    [
                        track[0],
                        track[1],
                        (inner_w * fraction).max(track_h),
                        track_h,
                    ],
                    tr,
                    top,
                    bottom,
                );
                ctx.ui.pop_clip();
            }
            let knob = (inner_h * 0.46).clamp(8.0 * s, 16.0 * s);
            let kx = (inner_x + inner_w * fraction)
                .clamp(track[0] + knob * 0.5, track[0] + inner_w - knob * 0.5);
            let center = [kx, track_y];
            ctx.ui.circle(
                [center[0], center[1] + 1.2 * s],
                knob * 0.5 + 0.4 * s,
                [0.0, 0.0, 0.0, 0.38],
            );
            ctx.ui.circle_gradient(
                center,
                knob * 0.5,
                [1.0, 1.0, 1.0, content_alpha.max(0.45)],
                [0.80, 0.86, 0.96, content_alpha.max(0.45)],
            );
            if state == ComponentState::Focus {
                ctx.ui.circle(
                    center,
                    knob * 0.5 + 3.2 * s,
                    [ACCENT[0], ACCENT[1], ACCENT[2], 0.24],
                );
            }
        }
        ComponentId::Input => {
            let box_rect = [inner_x, inner_y + pressed_dy, inner_w, inner_h];
            let r = (inner_h * 0.30).clamp(6.0 * s, 11.0 * s);
            ctx.ui
                .rounded_rect_gradient(box_rect, r, lift(fill, 0.04), dim_color(fill));
            ctx.ui.rounded_outline_gradient(
                box_rect,
                r,
                1.2 * s,
                lift(outline, 0.16),
                dim_color(outline),
            );
            let label = if state == ComponentState::Error {
                if has_font { "格式错误" } else { "INVALID" }
            } else if has_font {
                "输入内容…"
            } else {
                "TEXT INPUT"
            };
            ctx.draw_text_clipped(
                box_rect[0] + 7.0 * s,
                box_rect[1] + (box_rect[3] - 10.2 * s * 1.25) * 0.5,
                10.2 * s,
                if state == ComponentState::Error {
                    [1.0, 0.76, 0.76, 1.0]
                } else {
                    dim
                },
                label,
                box_rect,
            );
            if state == ComponentState::Focus {
                let tw = ctx.measure(label, 10.2 * s);
                let cx =
                    (box_rect[0] + 9.0 * s + tw + 2.0 * s).min(box_rect[0] + box_rect[2] - 7.0 * s);
                ctx.ui.rounded_rect(
                    [cx, box_rect[1] + 4.0 * s, 1.6 * s, box_rect[3] - 8.0 * s],
                    0.8 * s,
                    ACCENT,
                );
            }
        }
        ComponentId::Segmented => {
            let container = [inner_x, inner_y + pressed_dy, inner_w, inner_h];
            let r = (inner_h * 0.32).clamp(6.0 * s, 11.0 * s);
            ctx.ui.rounded_rect_gradient(
                container,
                r,
                [0.0, 0.0, 0.0, 0.36],
                [0.0, 0.0, 0.0, 0.20],
            );
            ctx.ui.rounded_outline_gradient(
                container,
                r,
                1.0,
                [0.0, 0.0, 0.0, 0.42],
                [1.0, 1.0, 1.0, 0.22],
            );
            let pad = 2.0 * s;
            let seg_w = (inner_w - pad * 2.0) / 3.0;
            let active = match state {
                ComponentState::Selected => 2,
                ComponentState::Error => 0,
                _ => 1,
            };
            for index in 0..3 {
                let seg = [
                    inner_x + pad + index as f32 * seg_w,
                    inner_y + pad + pressed_dy,
                    seg_w,
                    (inner_h - pad * 2.0).max(4.0),
                ];
                let seg_r = (seg[3] * 0.45).max(2.0 * s);
                if index == active && state != ComponentState::Disabled {
                    ctx.ui
                        .rounded_rect_gradient(seg, seg_r, lift(fill, 0.14), dim_color(fill));
                    ctx.ui.rounded_outline_gradient(
                        seg,
                        seg_r,
                        1.0,
                        lift(outline, 0.16),
                        dim_color(outline),
                    );
                }
                let label = ["A", "B", "C"][index];
                let tw = ctx.measure(label, 9.6 * s);
                ctx.draw_text_clipped(
                    seg[0] + (seg[2] - tw).max(0.0) * 0.5,
                    seg[1] + (seg[3] - 9.6 * s * 1.25) * 0.5,
                    9.6 * s,
                    if index == active { content } else { dim },
                    label,
                    seg,
                );
            }
        }
        ComponentId::Card => {
            let card = [inner_x, inner_y + pressed_dy, inner_w, inner_h];
            let r = (inner_h * 0.26).clamp(7.0 * s, 13.0 * s);
            ctx.ui
                .rounded_shadow(card, r, 5.0 * s, 1.8 * s, [0.0, 0.0, 0.0, 0.30]);
            ctx.ui
                .rounded_rect_gradient(card, r, lift(fill, 0.06), dim_color(fill));
            ctx.ui.rounded_outline_gradient(
                card,
                r,
                1.1 * s,
                lift(outline, 0.14),
                dim_color(outline),
            );
            ctx.ui.rounded_rect_gradient(
                [
                    card[0] + 7.0 * s,
                    card[1] + 7.0 * s,
                    card[2] * 0.42,
                    3.4 * s,
                ],
                1.7 * s,
                [content[0], content[1], content[2], content_alpha],
                [content[0], content[1], content[2], content_alpha * 0.42],
            );
            ctx.ui.rounded_rect(
                [
                    card[0] + 7.0 * s,
                    card[1] + 14.0 * s,
                    card[2] * 0.66,
                    2.4 * s,
                ],
                1.2 * s,
                dim,
            );
            ctx.ui.rounded_rect(
                [
                    card[0] + 7.0 * s,
                    card[1] + 19.0 * s,
                    card[2] * 0.50,
                    2.2 * s,
                ],
                1.1 * s,
                [dim[0], dim[1], dim[2], dim[3] * 0.7],
            );
            let dot = 7.4 * s;
            let dot_c = [
                card[0] + card[2] - dot * 0.5 - 8.0 * s,
                card[1] + 8.0 * s + dot * 0.5,
            ];
            ctx.ui.circle(
                [dot_c[0], dot_c[1] + 0.8 * s],
                dot * 0.5 + 0.2 * s,
                [0.0, 0.0, 0.0, 0.30],
            );
            ctx.ui.circle_gradient(
                dot_c,
                dot * 0.5,
                lift(outline, 0.25),
                [outline[0], outline[1], outline[2], outline[3]],
            );
        }
        ComponentId::Progress => {
            let bar_h = (inner_h * 0.38).max(8.0 * s);
            let bar_y = inner_y + (inner_h - bar_h) * 0.5 + pressed_dy;
            let track = [inner_x, bar_y, inner_w, bar_h];
            let r = bar_h * 0.5;
            ctx.ui
                .rounded_rect_gradient(track, r, [0.0, 0.0, 0.0, 0.46], [0.0, 0.0, 0.0, 0.26]);
            ctx.ui.rounded_outline_gradient(
                track,
                r,
                1.0,
                [0.0, 0.0, 0.0, 0.42],
                [1.0, 1.0, 1.0, 0.24],
            );
            if state == ComponentState::Loading {
                let seg = inner_w * 0.32;
                let start = (phase.fract()) * (inner_w + seg) - seg;
                ctx.ui.push_clip(track);
                ctx.ui.rounded_rect_gradient(
                    [inner_x + start, bar_y, seg, bar_h],
                    r,
                    [0.64, 0.90, 1.0, 1.0],
                    [0.20, 0.54, 1.0, 1.0],
                );
                ctx.ui.pop_clip();
            } else {
                let fraction = match state {
                    ComponentState::Error => 0.35,
                    ComponentState::Selected => 1.0,
                    ComponentState::Disabled => 0.45,
                    _ => 0.68,
                };
                let (top, bottom) = if state == ComponentState::Error {
                    ([1.0, 0.62, 0.56, 1.0], [1.0, 0.32, 0.32, 0.96])
                } else {
                    (
                        [outline[0] * 0.6 + 0.35, outline[1] * 0.6 + 0.28, 1.0, 1.0],
                        [outline[0] * 0.82, outline[1] * 0.82, outline[2], 0.98],
                    )
                };
                ctx.ui.push_clip(track);
                ctx.ui.rounded_rect_gradient(
                    [inner_x, bar_y, (inner_w * fraction).max(bar_h), bar_h],
                    r,
                    top,
                    bottom,
                );
                ctx.ui.pop_clip();
            }
        }
        ComponentId::Toast => {
            let toast = [inner_x, inner_y + pressed_dy, inner_w, inner_h];
            let r = (inner_h * 0.30).clamp(7.0 * s, 12.0 * s);
            ctx.ui
                .rounded_shadow(toast, r, 5.0 * s, 1.8 * s, [0.0, 0.0, 0.0, 0.32]);
            ctx.ui
                .rounded_rect_gradient(toast, r, lift(fill, 0.05), dim_color(fill));
            ctx.ui.rounded_outline_gradient(
                toast,
                r,
                1.1 * s,
                lift(outline, 0.14),
                dim_color(outline),
            );
            let dot = (toast[3] * 0.44).clamp(6.0 * s, 11.0 * s);
            let dot_color = match state {
                ComponentState::Error => [1.0, 0.42, 0.42, 1.0],
                ComponentState::Selected => ACCENT,
                _ => [0.45, 0.92, 0.68, 1.0],
            };
            let dc = [
                toast[0] + 7.0 * s + dot * 0.5,
                toast[1] + (toast[3] - dot) * 0.5 + dot * 0.5,
            ];
            ctx.ui.circle(
                dc,
                dot * 0.5 + 2.4 * s,
                [dot_color[0], dot_color[1], dot_color[2], 0.22],
            );
            ctx.ui.circle_gradient(
                dc,
                dot * 0.5,
                [
                    (dot_color[0] + 0.25).min(1.0),
                    (dot_color[1] + 0.25).min(1.0),
                    (dot_color[2] + 0.25).min(1.0),
                    1.0,
                ],
                dot_color,
            );
            let bar_x = dc[0] + dot * 0.5 + 6.0 * s;
            let bar_w = (toast[0] + toast[2] - bar_x - 22.0 * s).max(8.0 * s);
            ctx.ui.rounded_rect(
                [bar_x, toast[1] + toast[3] * 0.36, bar_w, 3.0 * s],
                1.5 * s,
                [content[0], content[1], content[2], content_alpha * 0.92],
            );
            ctx.ui.rounded_rect(
                [bar_x, toast[1] + toast[3] * 0.60, bar_w * 0.62, 2.4 * s],
                1.2 * s,
                [dim[0], dim[1], dim[2], dim[3] * 0.72],
            );
        }
    }
    if state == ComponentState::Loading {
        let spin = phase.fract() * std::f32::consts::TAU;
        if component == ComponentId::Progress {
            // The sliding bar already communicates progress.
        } else {
            let r = 5.4 * s;
            let center = [rect[0] + rect[2] - pad_x - r, rect[1] + rect[3] * 0.22];
            ctx.ui
                .circle(center, r, [ACCENT[0], ACCENT[1], ACCENT[2], 0.22]);
            ctx.ui.circle(
                [
                    center[0] + spin.cos() * r * 0.9,
                    center[1] + spin.sin() * r * 0.9,
                ],
                r * 0.42,
                [ACCENT[0] + 0.22, ACCENT[1] + 0.12, 1.0, 0.98],
            );
        }
    }
}

fn paint_hall_waveform(
    ctx: &mut PaintCtx<'_>,
    rect: [f32; 4],
    peaks: &[f32],
    progress: f32,
    s: f32,
) {
    let mid = rect[1] + rect[3] * 0.5;
    let half = rect[3] * 0.30;
    ctx.ui.rounded_rect_gradient(
        [rect[0], mid - 1.0, rect[2], 2.0],
        1.0,
        [1.0, 1.0, 1.0, 0.22],
        [1.0, 1.0, 1.0, 0.06],
    );
    if peaks.is_empty() {
        return;
    }
    let count = ((rect[2] / (5.6 * s)).floor() as usize).clamp(12, 110);
    let slot = rect[2] / count as f32;
    let bar_w = (slot * 0.50).max(1.8 * s);
    for step in 0..count {
        let u = (step as f32 + 0.5) / count as f32;
        let index = ((u * peaks.len() as f32) as usize).min(peaks.len() - 1);
        let raw = peaks.get(index).copied().unwrap_or(0.0).clamp(0.02, 1.0);
        // Mild shaping and slightly tapered ends keep a constant-amplitude
        // hum from reading as a solid rectangle.
        let edge = (u * 14.0).min(1.0) * ((1.0 - u) * 14.0).min(1.0);
        let amplitude = ((0.10 + raw * 0.90) * (0.35 + 0.65 * edge)).min(1.0);
        let hgt = (amplitude * half * 2.0).max(2.2 * s);
        let played = progress > 0.0 && u <= progress;
        let x = rect[0] + u * rect[2] - bar_w * 0.5;
        let bar = [x, mid - hgt * 0.5, bar_w, hgt];
        let r = (bar_w * 0.5).min(3.0 * s);
        if played {
            ctx.ui
                .rounded_rect_gradient(bar, r, [0.20, 0.56, 1.0, 1.0], [0.025, 0.20, 0.90, 0.98]);
        } else {
            ctx.ui.rounded_rect_gradient(
                bar,
                r,
                [0.16, 0.38, 0.92, 0.62],
                [0.045, 0.16, 0.62, 0.46],
            );
        }
    }
    if progress > 0.0 {
        let px = rect[0] + progress.clamp(0.0, 1.0) * rect[2];
        ctx.ui.rounded_rect_gradient(
            [px - 1.4 * s, rect[1], 2.8 * s, rect[3]],
            1.4 * s,
            [1.0, 0.86, 0.46, 1.0],
            [1.0, 0.62, 0.16, 0.96],
        );
    }
}

fn yaw_q30(yaw_deg: f32) -> [i32; 4] {
    let half = (yaw_deg as f64).to_radians() * 0.5;
    [
        0,
        (half.sin() * Q30_ONE).round() as i32,
        0,
        (half.cos() * Q30_ONE).round() as i32,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use lssmj_ui::UiCanvas;
    use trit_media::RgbaImage;

    fn temp_root(tag: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!(
            "trit-engine-editor-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("textures")).unwrap();
        RgbaImage::filled(16, 12, [40, 120, 220, 255])
            .unwrap()
            .save_png(root.join("textures/sample_floor.png"))
            .unwrap();
        root
    }

    fn press(state: &mut StudioState, pointer: [f32; 2]) -> StudioFrame {
        let mut hud = UiCanvas::new(800, 600);
        state.paint(
            800,
            600,
            &mut hud,
            None,
            StudioInput {
                pointer,
                pressed: true,
                down: true,
                ..StudioInput::default()
            },
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn frame(
        state: &mut StudioState,
        pointer: [f32; 2],
        pressed: bool,
        down: bool,
        released: bool,
        wheel: f32,
    ) -> StudioFrame {
        let mut hud = UiCanvas::new(800, 600);
        state.paint(
            800,
            600,
            &mut hud,
            None,
            StudioInput {
                pointer,
                pressed,
                down,
                released,
                wheel,
                focus_lost: false,
                ..StudioInput::default()
            },
        )
    }

    #[test]
    fn layout_uses_liquid_glass_all_over_and_fits_windows() {
        for (w, h) in [(800.0, 600.0), (1024.0, 768.0), (1280.0, 720.0)] {
            let layout = stage_layout(w, h);
            for rect in [layout.top_bar, layout.left, layout.right, layout.bottom] {
                assert!(rect[0] >= 0.0 && rect[1] >= 0.0);
                assert!(rect[0] + rect[2] <= w + 0.01, "right overflow {rect:?}");
                assert!(rect[1] + rect[3] <= h + 0.01, "bottom overflow {rect:?}");
                assert!(rect[2] > 0.0 && rect[3] > 0.0);
            }
            assert!(layout.left[0] + layout.left[2] < layout.right[0]);
            assert!(layout.top_bar[1] + layout.top_bar[3] < layout.left[1]);
            assert!(layout.left[1] + layout.left[3] < layout.bottom[1]);
            assert!(rect_contains(
                search_box_rect(&layout),
                [
                    layout.top_bar[0] + layout.top_bar[2] * 0.5,
                    layout.top_bar[1] + layout.top_bar[3] * 0.5
                ]
            ));
        }
        let mut state = StudioState::new();
        let mut hud = UiCanvas::new(800, 600);
        let frame = state.paint(800, 600, &mut hud, None, StudioInput::default());
        assert_eq!(
            frame.glass.surfaces().len(),
            4,
            "top/left/right/bottom glass"
        );
        let ids: Vec<u64> = frame
            .glass
            .surfaces()
            .iter()
            .map(|surface| surface.id)
            .collect();
        assert_eq!(ids, vec![1, 2, 3, 4]);
        assert!(!hud.vertices().is_empty());
        assert_eq!(state.preset(), GlassPresetId::Regular);
        assert_eq!(state.style().surface.grain, 0.0, "clean glass style");
    }

    #[test]
    fn catalog_search_and_keyboard_filter_sidebar() {
        let root = temp_root("search");
        let mut state = StudioState::with_asset_root(root.clone()).unwrap();
        assert_eq!(state.catalog().len(), 4 + 8 + 6 + 1 + 3);
        assert_eq!(
            state
                .catalog()
                .iter()
                .filter(|item| item.category == AssetCategory::Actor)
                .count(),
            4
        );
        assert_eq!(
            state
                .catalog()
                .iter()
                .filter(|item| item.category == AssetCategory::Texture)
                .count(),
            1
        );

        state.search_push_str("floor");
        let rows = state.sidebar_rows();
        assert_eq!(rows.len(), 1, "one matching texture");
        match &rows[0] {
            SidebarRow::Item(item) => assert_eq!(item.id, "texture:textures/sample_floor.png"),
            _ => panic!("expected item row"),
        }
        state.search_clear();
        state.search_push_str("弹跳");
        let rows = state.sidebar_rows();
        assert!(
            rows.iter()
                .any(|row| matches!(row, SidebarRow::Item(item) if item.id == "motion.bouncy"))
        );
        state.search_clear();
        state.search_push_str("展台");
        assert!(state.sidebar_rows().len() >= 3);
        state.search_push_str("zzz-no-match");
        assert!(state.sidebar_rows().is_empty());
        assert!(state.search_backspace());
        state.search_clear();
        assert!(state.sidebar_rows().len() > 10);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn search_box_focus_typing_and_row_click_are_hit_testable() {
        let root = temp_root("search-ui");
        let mut state = StudioState::with_asset_root(root.clone()).unwrap();
        let layout = stage_layout(800.0, 600.0);
        let search = search_box_rect(&layout);
        let _ = frame(
            &mut state,
            [search[0] + search[2] * 0.5, search[1] + search[3] * 0.5],
            true,
            true,
            false,
            0.0,
        );
        assert!(state.search_focused(), "clicking search box focuses it");
        let _ = frame(
            &mut state,
            [search[0] + search[2] * 0.5, search[1] + search[3] * 0.5],
            false,
            false,
            true,
            0.0,
        );
        state.search_push_str("sample");
        // Paint filtered list: only the texture row; click it.
        let _ = frame(&mut state, [0.0, 0.0], false, false, false, 0.0);
        let list = sidebar_list_rect(&layout);
        let row_center = [list[0] + 40.0, list[1] + 20.0];
        let painted = frame(&mut state, row_center, true, true, false, 0.0);
        assert!(!painted.images.is_empty(), "texture thumbnail overlay");
        assert!(
            state.actors().len() > 4,
            "clicking texture spawns a 3D prop"
        );
        assert!(
            state
                .selected_actor()
                .and_then(|id| state.actors().iter().find(|actor| actor.id == id))
                .is_some_and(|actor| actor.name.starts_with("贴图道具")),
            "new prop is selected"
        );
        let _ = frame(&mut state, row_center, false, false, true, 0.0);
        // Clicking outside the search box blurs it.
        let _ = press(&mut state, [400.0, 300.0]);
        assert!(!state.search_focused());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn sidebar_clicks_spawn_actor_and_apply_look_and_action() {
        let mut state = StudioState::new();
        let layout = stage_layout(800.0, 600.0);
        let list = sidebar_list_rect(&layout);
        let initial_count = state.actors().len();
        // Row 0 = header "角色 Character" (20px), row 1 = first actor item.
        let first_actor_row = [list[0] + 40.0, list[1] + 20.0 + 20.0];
        let _ = frame(&mut state, first_actor_row, true, true, false, 0.0);
        let _ = frame(&mut state, first_actor_row, false, false, true, 0.0);
        assert_eq!(state.actors().len(), initial_count + 1);
        assert!(state.selected_actor().is_some());
        let selected = state.selected_actor().unwrap();

        // One-click appearance.
        assert!(state.select_asset("look.11"));
        let actor = state
            .actors()
            .iter()
            .find(|actor| actor.id == selected)
            .unwrap();
        assert_eq!(actor.asset, 11);

        // One-click action binds and plays a motion on the selected actor.
        assert!(state.select_asset("motion.snappy"));
        let actor = state
            .actors()
            .iter()
            .find(|actor| actor.id == selected)
            .unwrap();
        assert_eq!(
            actor.action.as_ref().map(|demo| demo.preset()),
            Some(MotionPresetId::Snappy)
        );
        state.advance(0.08);
        let actor = state
            .actors()
            .iter()
            .find(|actor| actor.id == selected)
            .unwrap();
        let value = actor.action.as_ref().unwrap().value();
        assert!(value > 0.0 && value <= 1.3, "actor action plays: {value}");
    }

    #[test]
    fn actor_select_drag_wheel_rotate_delete_duplicate_in_3d() {
        let mut state = StudioState::new();
        let layout = stage_layout(800.0, 600.0);
        let hero_id = state.selected_actor().unwrap();
        let hero = state
            .actors()
            .iter()
            .find(|actor| actor.id == hero_id)
            .unwrap();
        let (center, radius, _) = actor_screen_geometry(hero, &state.camera, &layout).unwrap();
        assert!(radius > 20.0);
        assert!(
            !StudioState::over_ui(&layout, center),
            "hero sits in open 3D view"
        );
        let start_x = hero.position_mm[0];
        let start_y = hero.position_mm[1];

        // Press on hero, drag right/up, release.
        let _ = frame(&mut state, center, true, true, false, 0.0);
        assert_eq!(state.selected_actor(), Some(hero_id));
        let moved = [center[0] + 40.0, center[1] - 20.0];
        let _ = frame(&mut state, moved, false, true, false, 0.0);
        let _ = frame(&mut state, moved, false, false, true, 0.0);
        let hero = state
            .actors()
            .iter()
            .find(|actor| actor.id == hero_id)
            .unwrap();
        assert!(
            hero.position_mm[0] > start_x + 100.0,
            "drag moves actor on X"
        );
        assert!(
            hero.position_mm[1] > start_y + 50.0,
            "drag up raises actor on Y"
        );
        assert!(state.changed_events() > 0);

        // Wheel over the open 3D view scales the selected actor.
        let scale_before = hero.scale;
        let _ = frame(&mut state, center, false, false, false, 20.0);
        let hero = state
            .actors()
            .iter()
            .find(|actor| actor.id == hero_id)
            .unwrap();
        assert!(hero.scale > scale_before);

        // Keyboard rotation and duplicate/delete.
        state.rotate_selected_actor(30.0);
        let hero = state
            .actors()
            .iter()
            .find(|actor| actor.id == hero_id)
            .unwrap();
        assert!((hero.yaw_deg - 12.0).abs() < 1e-3, "yaw -18 + 30 = 12");
        let count = state.actors().len();
        assert!(state.duplicate_selected_actor());
        assert_eq!(state.actors().len(), count + 1);
        assert_ne!(state.selected_actor(), Some(hero_id));
        assert!(state.delete_selected_actor());
        assert_eq!(state.actors().len(), count);

        // Clicking empty 3D space deselects.
        let _ = frame(&mut state, [400.0, 540.0], true, true, false, 0.0);
        let _ = frame(&mut state, [400.0, 540.0], false, false, true, 0.0);
        assert_eq!(state.selected_actor(), None);
    }

    #[test]
    fn stage_click_loads_showcase_and_motion_plays_on_3d_actor() {
        let mut state = StudioState::new();
        assert!(state.select_asset("stage.orbit"));
        assert_eq!(state.mode(), EditorMode::Showcase);
        // 6 stage exhibits + 3 ambient color fields.
        assert_eq!(state.actors().len(), 9);
        assert_eq!(
            state.actors().iter().filter(|actor| !actor.ambient).count(),
            6
        );
        assert_eq!(state.frame_instances(FrameId::new(1), 0.0).len(), 9);

        assert!(state.select_asset("motion.bouncy"));
        assert_eq!(state.showcase_action(), Some(MotionPresetId::Bouncy));
        assert_eq!(state.showcase_motion().preset(), MotionPresetId::Bouncy);
        let before: Vec<f32> = state
            .frame_instances(FrameId::new(1), 0.0)
            .iter()
            .map(|instance| match &instance.shape {
                Some(ShapeSpec::Box { half_mm }) => half_mm[0] as f32,
                _ => 0.0,
            })
            .collect();
        state.advance(0.08);
        let value = state.showcase_motion().value();
        assert!(
            value > 0.05 && value <= 1.3,
            "showcase motion runs: {value}"
        );
        let after: Vec<f32> = state
            .frame_instances(FrameId::new(2), 0.1)
            .iter()
            .map(|instance| match &instance.shape {
                Some(ShapeSpec::Box { half_mm }) => half_mm[0] as f32,
                _ => 0.0,
            })
            .collect();
        assert_ne!(before, after, "3D actor follows the showcase motion");

        // Scrub freezes the sampled value; reduced motion jumps to target.
        state.showcase_motion_mut_for_test().set_scrub(0.5);
        let expected = state.showcase_motion().engine().sample(0.5);
        assert!((state.showcase_motion().value() - expected).abs() < 1e-6);
        state.advance(0.1);
        assert!((state.showcase_motion().value() - expected).abs() < 1e-6);
        state.showcase_motion_mut_for_test().trigger();
        state.accessibility.reduce_motion = true;
        state.advance(0.016);
        assert_eq!(
            state.showcase_motion().value(),
            state.showcase_motion().engine().target()
        );
        assert_eq!(state.showcase_motion().engine().velocity(), 0.0);

        let mut hud = UiCanvas::new(800, 600);
        let frame = state.paint(800, 600, &mut hud, None, StudioInput::default());
        assert_eq!(frame.glass.surfaces().len(), 4);
        // Back to editing keeps all actors; dragging works again.
        state.set_mode(EditorMode::Edit);
        let hero = state
            .actors()
            .iter()
            .find(|actor| !actor.ambient)
            .unwrap()
            .id;
        state.selected_actor = Some(hero);
        assert!(state.selected_actor().is_some());
    }

    #[test]
    fn top_bar_mode_and_low_motion_clicks_work() {
        let mut state = StudioState::new();
        let layout = stage_layout(800.0, 600.0);
        let s = layout.scale;
        let [x, y, w, h] = layout.top_bar;
        let mode_h = (26.0 * s).max(22.0);
        let my = y + (h - mode_h) * 0.5;
        let modes_x = x + if layout.width < 1000.0 { 98.0 } else { 132.0 } * s;
        let showcase_btn = [modes_x + 46.0 * s + 3.0 * s + 23.0 * s, my + mode_h * 0.5];
        let _ = frame(&mut state, showcase_btn, true, true, false, 0.0);
        let _ = frame(&mut state, showcase_btn, false, false, true, 0.0);
        assert_eq!(state.mode(), EditorMode::Showcase);
        let edit_btn = [modes_x + 23.0 * s, my + mode_h * 0.5];
        let _ = frame(&mut state, edit_btn, true, true, false, 0.0);
        let _ = frame(&mut state, edit_btn, false, false, true, 0.0);
        assert_eq!(state.mode(), EditorMode::Edit);

        let low_btn = [x + w - 8.0 * s - 29.0 * s, my + mode_h * 0.5];
        let _ = frame(&mut state, low_btn, true, true, false, 0.0);
        let _ = frame(&mut state, low_btn, false, false, true, 0.0);
        assert!(state.accessibility().reduce_motion);
        // Escape clears selection/search first and is consumed.
        assert!(state.handle_escape());
        assert_eq!(state.selected_actor(), None);
        assert!(!state.handle_escape());
    }

    fn send_input(state: &mut StudioState, input: StudioInput) -> StudioFrame {
        let mut hud = UiCanvas::new(800, 600);
        state.paint(800, 600, &mut hud, None, input)
    }

    fn workspace_model_bytes() -> Vec<u8> {
        let path =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../assets/models/crystal_sentinel.glb");
        std::fs::read(&path).expect("workspace crystal_sentinel.glb")
    }

    #[test]
    fn camera_orbits_pans_zooms_focuses_and_resets() {
        let mut state = StudioState::new();
        let layout = stage_layout(800.0, 600.0);
        assert_eq!(state.camera_eye_mm(), [0.0, 1600.0, -12000.0]);
        assert!(state.camera_sync_delta(0.0, 0.0).is_none());

        // Right-drag orbits around the pivot; hero (the pivot) stays centred.
        let _ = send_input(
            &mut state,
            StudioInput {
                pointer: [400.0, 300.0],
                right_pressed: true,
                right_down: true,
                ..StudioInput::default()
            },
        );
        let _ = send_input(
            &mut state,
            StudioInput {
                pointer: [450.0, 280.0],
                right_down: true,
                ..StudioInput::default()
            },
        );
        let _ = send_input(
            &mut state,
            StudioInput {
                pointer: [450.0, 280.0],
                right_released: true,
                ..StudioInput::default()
            },
        );
        let cam = state.camera();
        assert!((cam.yaw_deg - 15.0).abs() < 0.01, "yaw={}", cam.yaw_deg);
        assert!(
            (cam.pitch_deg + 4.4).abs() < 0.01,
            "pitch={}",
            cam.pitch_deg
        );
        assert_ne!(state.camera_eye_mm(), [0.0, 1600.0, -12000.0]);
        let hero = state
            .actors()
            .iter()
            .find(|actor| Some(actor.id) == state.selected_actor())
            .unwrap();
        let (center, _, _) = actor_screen_geometry(hero, &state.camera, &layout).unwrap();
        assert!(
            (center[0] - 400.0).abs() < 1.0 && (center[1] - 300.0).abs() < 1.0,
            "pivot stays centred: {center:?}"
        );
        let (dx, dy) = state.camera_sync_delta(0.0, 0.0).unwrap();
        assert!((dx * CAMERA_SENSITIVITY_DEG_PER_PX - 15.0).abs() < 0.01);
        assert!((-dy * CAMERA_SENSITIVITY_DEG_PER_PX + 4.4).abs() < 0.01);
        assert!(
            state
                .camera_sync_delta(cam.yaw_deg, cam.pitch_deg)
                .is_none()
        );

        // Middle-drag pans the pivot; Ctrl+wheel zooms distance.
        let _ = send_input(
            &mut state,
            StudioInput {
                pointer: [400.0, 300.0],
                middle_pressed: true,
                middle_down: true,
                ..StudioInput::default()
            },
        );
        let _ = send_input(
            &mut state,
            StudioInput {
                pointer: [440.0, 330.0],
                middle_down: true,
                ..StudioInput::default()
            },
        );
        let _ = send_input(
            &mut state,
            StudioInput {
                pointer: [440.0, 330.0],
                middle_released: true,
                ..StudioInput::default()
            },
        );
        let panned = state.camera();
        assert!(
            panned.target_mm[0] < -200.0,
            "pan moves target X: {panned:?}"
        );
        assert_ne!(panned.target_mm[1], 1600.0, "pan moves target Y");
        let distance_before = panned.distance_mm;
        let _ = send_input(
            &mut state,
            StudioInput {
                pointer: [400.0, 300.0],
                wheel: 20.0,
                ctrl_down: true,
                ..StudioInput::default()
            },
        );
        assert!(
            state.camera().distance_mm < distance_before - 100.0,
            "Ctrl+wheel zooms camera"
        );
        // Plain wheel still scales the selected actor, not the camera.
        let zoomed_distance = state.camera().distance_mm;
        let hero_scale = state
            .actors()
            .iter()
            .find(|actor| Some(actor.id) == state.selected_actor())
            .unwrap()
            .scale;
        let _ = send_input(
            &mut state,
            StudioInput {
                pointer: [400.0, 300.0],
                wheel: 20.0,
                ..StudioInput::default()
            },
        );
        assert!((state.camera().distance_mm - zoomed_distance).abs() < 1e-3);
        let hero_after = state
            .actors()
            .iter()
            .find(|actor| Some(actor.id) == state.selected_actor())
            .unwrap()
            .scale;
        assert!(hero_after > hero_scale, "wheel scales selected actor");

        // F focuses the selected actor; R resets the camera.
        assert!(state.focus_selected_actor());
        let hero_pos = state
            .actors()
            .iter()
            .find(|actor| Some(actor.id) == state.selected_actor())
            .unwrap()
            .position_mm;
        assert_eq!(state.camera().target_mm, hero_pos);
        state.reset_camera();
        assert_eq!(state.camera(), OrbitCamera::default());
        assert_eq!(state.camera_eye_mm(), [0.0, 1600.0, -12000.0]);
    }

    #[test]
    fn builtin_skinned_model_animation_playback_and_scrub() {
        let root = temp_root("builtin-anim");
        std::fs::create_dir_all(root.join("models")).unwrap();
        std::fs::write(
            root.join("models/crystal_sentinel.glb"),
            workspace_model_bytes(),
        )
        .unwrap();
        let mut state = StudioState::with_asset_root(root.clone()).unwrap();
        let stats = state.builtin_model_stats().expect("builtin stats");
        assert!(stats.skinned);
        assert_eq!(stats.joints, 3);
        assert_eq!(stats.vertices, 6);
        assert!((stats.duration_s - 2.0).abs() < 1e-4);
        assert_eq!(
            stats.clips.first().map(|(name, _)| name.as_str()),
            Some("SentinelSway")
        );
        assert_eq!(state.model_count(), 1);
        assert!(
            state
                .catalog()
                .iter()
                .any(|item| item.id == "model.crystal_sentinel")
        );
        assert_eq!(
            state.import_revision(),
            0,
            "builtin model needs no import apply"
        );

        // Click the model supply -> one-step actor spawn with model 1 materials.
        let before = state.actors().len();
        assert!(state.select_asset("model.crystal_sentinel"));
        assert_eq!(state.actors().len(), before + 1);
        let selected = state
            .actors()
            .iter()
            .find(|actor| Some(actor.id) == state.selected_actor())
            .unwrap();
        assert!(selected.uses_model);
        assert!(selected.imported_model.is_none());
        assert_eq!(selected.asset, 16);
        assert_eq!(selected.look, Some(16));

        // Global skeletal animation clock: play / pause / speed / scrub.
        assert!(state.animation_playing());
        state.advance(0.1);
        assert!((state.animation_time_seconds() - 0.1).abs() < 1e-4);
        state.toggle_animation_play();
        assert!(!state.animation_playing());
        state.advance(0.5);
        assert!((state.animation_time_seconds() - 0.1).abs() < 1e-4);
        state.toggle_animation_play();
        assert!(state.animation_playing() && state.animation_scrub().is_none());
        state.set_animation_speed(2.0);
        state.advance(0.1);
        assert!((state.animation_time_seconds() - 0.3).abs() < 1e-4);
        state.scrub_animation(0.25, 2.0);
        assert!(!state.animation_playing());
        assert_eq!(state.animation_scrub(), Some(0.25));
        assert!((state.animation_time_seconds() - 0.5).abs() < 1e-4);
        state.advance(0.5);
        assert!(
            (state.animation_time_seconds() - 0.5).abs() < 1e-4,
            "scrub pauses"
        );
        state.toggle_animation_play();
        assert!(state.animation_playing() && state.animation_scrub().is_none());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn glb_import_registers_catalog_materials_and_spawns_model_actor() {
        let root = temp_root("import-model");
        let mut state = StudioState::with_asset_root(root.clone()).unwrap();
        let bytes = workspace_model_bytes();
        let revision_before = state.import_revision();
        let id = state.import_model_bytes("my_hero.glb", &bytes).unwrap();
        assert_eq!(id, "model:my_hero");
        assert_eq!(state.imported_models().len(), 1);
        assert_eq!(state.import_revision(), revision_before + 1);
        assert!(root.join("imported_models/my_hero.glb").is_file());
        let (imported_model_id, imported_materials, imported_skinned, imported_joints) = {
            let imported = &state.imported_models()[0];
            (
                imported.model_id,
                imported.material_ids,
                imported.stats.skinned,
                imported.stats.joints,
            )
        };
        assert_eq!(imported_model_id, 2);
        assert_eq!(imported_materials.len(), 8);
        assert!(imported_skinned);
        assert_eq!(imported_joints, 3);
        assert!(
            state
                .catalog()
                .iter()
                .any(|item| item.id == "model:my_hero")
        );

        // One click spawns an actor bound to the imported model's materials.
        assert!(state.select_asset("model:my_hero"));
        let actor_idx = state
            .actors()
            .iter()
            .position(|actor| Some(actor.id) == state.selected_actor())
            .unwrap();
        let actor = &state.actors()[actor_idx];
        assert!(actor.uses_model);
        assert_eq!(actor.imported_model, Some(0));
        assert_eq!(actor.look, Some(16));
        assert_eq!(actor.asset, imported_materials[look_index(16)]);
        assert!(actor.scale > 0.1, "auto-fit scale: {}", actor.scale);

        // Appearance changes resolve through the imported model's material set.
        assert!(state.select_asset("look.12"));
        let actor = &state.actors()[actor_idx];
        assert_eq!(actor.look, Some(12));
        assert_eq!(actor.asset, imported_materials[look_index(12)]);
        let other_look_asset = actor.asset;
        assert_ne!(other_look_asset, imported_materials[look_index(16)]);

        // Imported GLB + 8 generated materials apply cleanly to an AssetLibrary.
        let mut library = AssetLibrary::new();
        let added = state.apply_imports_to_library(&mut library).unwrap();
        assert_eq!(added, 8);
        assert!(library.models.get(ModelId(2)).is_some());
        for &material_id in &imported_materials {
            assert!(library.materials.get(material_id).is_some());
            assert_eq!(library.model_id_for_asset(material_id), Some(ModelId(2)));
        }
        assert!(library.validate().is_ok());

        // Invalid GLB is rejected with zero side effects.
        let imported_before = state.imported_models().len();
        let revision = state.import_revision();
        assert!(
            state
                .import_model_bytes("broken.glb", b"not a glb")
                .is_err()
        );
        assert_eq!(state.imported_models().len(), imported_before);
        assert_eq!(state.import_revision(), revision);

        // A new GLB placed in models/ is picked up by the scan button path.
        std::fs::create_dir_all(root.join("models")).unwrap();
        std::fs::write(root.join("models/extra_hero.GLB"), &bytes).unwrap();
        let (added, error) = state.scan_model_files();
        assert_eq!(added, 1, "error={error:?}");
        assert!(
            state
                .catalog()
                .iter()
                .any(|item| item.id == "model:extra_hero")
        );

        // Drag-and-drop path: an external .glb is copied into imported_models/.
        let drop_dir = std::env::temp_dir().join(format!(
            "trit-drop-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        std::fs::create_dir_all(&drop_dir).unwrap();
        let external = drop_dir.join("drop_hero.glb");
        std::fs::write(&external, &bytes).unwrap();
        let dropped = state.import_model_path(&external).unwrap();
        assert_eq!(dropped, "model:drop_hero");
        assert!(root.join("imported_models/drop_hero.glb").is_file());
        assert!(
            state
                .catalog()
                .iter()
                .any(|item| item.id == "model:drop_hero")
        );
        let _ = std::fs::remove_dir_all(&drop_dir);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn video_library_scans_imports_previews_and_plays_in_the_hall() {
        let root = temp_root("video-lib");
        std::fs::create_dir_all(root.join("videos")).unwrap();
        std::fs::write(
            root.join("videos/demo.y4m"),
            crate::video_lib::demo_y4m_bytes(),
        )
        .unwrap();
        std::fs::write(root.join("videos/broken.gif"), b"GIF89a-broken").unwrap();
        let mut state = StudioState::with_asset_root(root.clone()).unwrap();
        assert_eq!(state.video_library().len(), 1);
        assert_eq!(state.video_library().errors().len(), 1);
        assert_eq!(
            state
                .hall()
                .category_count(crate::exhibit::ExhibitCategory::Video),
            1
        );
        let avi_path = crate::assets::asset_root().join("videos/sentinel_scan.avi");
        assert!(avi_path.is_file(), "missing {}", avi_path.display());
        let summary = state.import_video_path(&avi_path).expect("import AVI");
        assert_eq!(summary.codec, "mjpeg");
        assert_eq!(summary.frame_count, 24);
        assert_eq!(
            state
                .hall()
                .category_count(crate::exhibit::ExhibitCategory::Video),
            2
        );
        let avi_id = summary.id.clone();
        assert!(state.hall_mut().select(&format!("video:{avi_id}")));
        assert_eq!(state.hall().selected_video_id(), Some(avi_id.as_str()));
        assert!(state.hall_mut().video_trigger());
        state.advance_actions(0.05);
        assert!(state.hall().video_progress() > 0.0);
        assert!(state.hall_mut().video_seek(0.5));
        assert!((state.hall().video_progress() - 0.5).abs() < 1e-4);
        // Unknown / malformed video imports fail with readable errors.
        let bad = root.join("videos/not_video.avi");
        std::fs::write(&bad, b"RIFF broken").unwrap();
        let error = state.import_video_path(&bad).unwrap_err();
        assert!(error.contains("视频"), "{error}");
        let _ = std::fs::remove_dir_all(root);
    }
}
