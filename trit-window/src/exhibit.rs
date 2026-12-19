//! Exhibition hall catalog, selection state and live motion demo for the
//! TRIT Studio "展馆 Exhibits" workspace.
//!
//! The catalog is assembled from engine-owned content plus the live image
//! library: four Liquid Glass materials, six motion presets (three easing
//! curves + three springs), twelve original vector icons, eight Liquid Glass
//! components (with an eight-state matrix), five synthetic audio clips, three
//! 3D showcase arrangements and every scanned image asset. Everything here is
//! CPU-only and deterministic so the studio window, tests and future AI bridge
//! read the same state.

use std::collections::BTreeSet;

use lssmj_glass::{GlassPresetId, MotionEngine, MotionPresetId};
use trit_media::LibraryEntry;

/// Categories shown in the exhibition hall's left column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExhibitCategory {
    /// Every exhibit.
    All,
    /// User-curated favorites.
    Featured,
    /// Liquid Glass material presets.
    Material,
    /// Scanned PNG image assets.
    Image,
    /// Easing curves and spring presets.
    Motion,
    /// 3D showcase stage arrangements.
    Model,
    /// Self-designed vector icon gallery.
    Icon,
    /// Liquid Glass component hall with a state matrix.
    Component,
    /// Synthetic audio exhibits with waveform previews.
    Audio,
    /// Decoded video clips with filmstrip/preview playback.
    Video,
}

impl ExhibitCategory {
    /// Category order in the hall.
    pub const ALL: [ExhibitCategory; 10] = [
        Self::All,
        Self::Featured,
        Self::Icon,
        Self::Material,
        Self::Component,
        Self::Motion,
        Self::Image,
        Self::Audio,
        Self::Video,
        Self::Model,
    ];

    /// Chinese label.
    pub fn label_cn(self) -> &'static str {
        match self {
            Self::All => "全部展品",
            Self::Featured => "精选收藏",
            Self::Material => "玻璃材质",
            Self::Image => "图片素材",
            Self::Motion => "动作动效",
            Self::Model => "3D 展台",
            Self::Icon => "图标馆",
            Self::Component => "组件馆",
            Self::Audio => "音频馆",
            Self::Video => "视频馆",
        }
    }

    /// English label.
    pub fn label_en(self) -> &'static str {
        match self {
            Self::All => "ALL",
            Self::Featured => "FEATURED",
            Self::Material => "MATERIALS",
            Self::Image => "IMAGES",
            Self::Motion => "MOTION",
            Self::Model => "3D STAGE",
            Self::Icon => "ICONS",
            Self::Component => "COMPONENTS",
            Self::Audio => "AUDIO",
            Self::Video => "VIDEO",
        }
    }
}

/// Self-designed vector icons shown in the icon gallery (24×24 design grid).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconId {
    Crystal,
    Shield,
    Bolt,
    Star,
    Heart,
    Lock,
    Search,
    Play,
    Pause,
    Sliders,
    Volume,
    Layers,
}

impl IconId {
    /// Icon order in the icon gallery.
    pub const ALL: [IconId; 12] = [
        Self::Crystal,
        Self::Shield,
        Self::Bolt,
        Self::Star,
        Self::Heart,
        Self::Lock,
        Self::Search,
        Self::Play,
        Self::Pause,
        Self::Sliders,
        Self::Volume,
        Self::Layers,
    ];

    /// Stable exhibit suffix.
    pub fn id(self) -> &'static str {
        match self {
            Self::Crystal => "crystal",
            Self::Shield => "shield",
            Self::Bolt => "bolt",
            Self::Star => "star",
            Self::Heart => "heart",
            Self::Lock => "lock",
            Self::Search => "search",
            Self::Play => "play",
            Self::Pause => "pause",
            Self::Sliders => "sliders",
            Self::Volume => "volume",
            Self::Layers => "layers",
        }
    }

    /// Chinese name.
    pub fn label_cn(self) -> &'static str {
        match self {
            Self::Crystal => "晶体",
            Self::Shield => "护盾",
            Self::Bolt => "闪电",
            Self::Star => "星标",
            Self::Heart => "生命",
            Self::Lock => "锁定",
            Self::Search => "搜索",
            Self::Play => "播放",
            Self::Pause => "暂停",
            Self::Sliders => "调音滑杆",
            Self::Volume => "音量",
            Self::Layers => "图层",
        }
    }

    /// English name.
    pub fn label_en(self) -> &'static str {
        match self {
            Self::Crystal => "Crystal",
            Self::Shield => "Shield",
            Self::Bolt => "Bolt",
            Self::Star => "Star",
            Self::Heart => "Heart",
            Self::Lock => "Lock",
            Self::Search => "Search",
            Self::Play => "Play",
            Self::Pause => "Pause",
            Self::Sliders => "Sliders",
            Self::Volume => "Volume",
            Self::Layers => "Layers",
        }
    }
}

/// Primitive of a vector icon on a 24×24 design grid (stroke/fill painted by
/// the studio UI at any pixel size).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum IconShape {
    /// Straight stroke between two grid points.
    Line(f32, f32, f32, f32),
    /// Circle outline or filled disc.
    Circle {
        cx: f32,
        cy: f32,
        r: f32,
        fill: bool,
    },
    /// Axis-aligned rectangle outline or filled block.
    Rect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        fill: bool,
    },
    /// Polyline / polygon (closed ⇒ connect last point back to first).
    Poly {
        points: &'static [(f32, f32)],
        closed: bool,
        fill: bool,
    },
}

const CRYSTAL_BODY: [(f32, f32); 5] = [
    (12.0, 2.0),
    (20.0, 8.0),
    (17.0, 21.0),
    (7.0, 21.0),
    (4.0, 8.0),
];
const SHIELD_BODY: [(f32, f32); 6] = [
    (12.0, 2.0),
    (21.0, 6.0),
    (19.0, 15.0),
    (12.0, 22.0),
    (5.0, 15.0),
    (3.0, 6.0),
];
const SHIELD_CHECK: [(f32, f32); 3] = [(8.0, 12.0), (11.0, 15.0), (16.5, 9.0)];
const BOLT_BODY: [(f32, f32); 6] = [
    (13.5, 2.0),
    (5.0, 13.0),
    (11.0, 13.0),
    (9.0, 22.0),
    (19.0, 10.0),
    (13.0, 10.0),
];
const STAR_BODY: [(f32, f32); 10] = [
    (12.0, 2.0),
    (14.6, 8.4),
    (21.5, 9.0),
    (16.2, 13.6),
    (17.8, 20.4),
    (12.0, 16.8),
    (6.2, 20.4),
    (7.8, 13.6),
    (2.5, 9.0),
    (9.4, 8.4),
];
const HEART_BODY: [(f32, f32); 10] = [
    (12.0, 21.0),
    (4.0, 13.0),
    (2.5, 8.5),
    (5.0, 5.0),
    (8.5, 5.0),
    (12.0, 8.5),
    (15.5, 5.0),
    (19.0, 5.0),
    (21.5, 8.5),
    (20.0, 13.0),
];
const LOCK_SHACKLE: [(f32, f32); 7] = [
    (7.0, 11.0),
    (7.0, 8.0),
    (8.5, 5.5),
    (12.0, 4.5),
    (15.5, 5.5),
    (17.0, 8.0),
    (17.0, 11.0),
];
const PLAY_BODY: [(f32, f32); 3] = [(7.0, 4.0), (20.0, 12.0), (7.0, 20.0)];
const VOLUME_BODY: [(f32, f32); 6] = [
    (3.0, 9.0),
    (8.0, 9.0),
    (13.0, 4.0),
    (13.0, 20.0),
    (8.0, 15.0),
    (3.0, 15.0),
];
const VOLUME_ARC_SMALL: [(f32, f32); 4] = [(15.5, 8.5), (17.5, 10.5), (17.5, 13.5), (15.5, 15.5)];
const VOLUME_ARC_LARGE: [(f32, f32); 4] = [(18.0, 5.8), (21.2, 9.4), (21.2, 14.6), (18.0, 18.2)];
const LAYERS_TOP: [(f32, f32); 4] = [(12.0, 3.0), (21.0, 8.0), (12.0, 13.0), (3.0, 8.0)];
const LAYERS_MID: [(f32, f32); 3] = [(3.0, 12.0), (12.0, 17.0), (21.0, 12.0)];
const LAYERS_BOTTOM: [(f32, f32); 3] = [(3.0, 16.0), (12.0, 21.0), (21.0, 16.0)];

const CRYSTAL_SHAPES: [IconShape; 6] = [
    IconShape::Poly {
        points: &CRYSTAL_BODY,
        closed: true,
        fill: false,
    },
    IconShape::Line(4.0, 8.0, 20.0, 8.0),
    IconShape::Line(12.0, 2.0, 9.0, 13.0),
    IconShape::Line(20.0, 8.0, 15.0, 13.0),
    IconShape::Line(9.0, 13.0, 15.0, 13.0),
    IconShape::Line(9.0, 13.0, 7.0, 21.0),
];
const SHIELD_SHAPES: [IconShape; 2] = [
    IconShape::Poly {
        points: &SHIELD_BODY,
        closed: true,
        fill: false,
    },
    IconShape::Poly {
        points: &SHIELD_CHECK,
        closed: false,
        fill: false,
    },
];
const BOLT_SHAPES: [IconShape; 1] = [IconShape::Poly {
    points: &BOLT_BODY,
    closed: true,
    fill: true,
}];
const STAR_SHAPES: [IconShape; 1] = [IconShape::Poly {
    points: &STAR_BODY,
    closed: true,
    fill: true,
}];
const HEART_SHAPES: [IconShape; 1] = [IconShape::Poly {
    points: &HEART_BODY,
    closed: true,
    fill: true,
}];
const LOCK_SHAPES: [IconShape; 3] = [
    IconShape::Rect {
        x: 5.0,
        y: 11.0,
        w: 14.0,
        h: 10.0,
        fill: false,
    },
    IconShape::Poly {
        points: &LOCK_SHACKLE,
        closed: false,
        fill: false,
    },
    IconShape::Circle {
        cx: 12.0,
        cy: 16.0,
        r: 1.6,
        fill: true,
    },
];
const SEARCH_SHAPES: [IconShape; 2] = [
    IconShape::Circle {
        cx: 10.5,
        cy: 10.5,
        r: 6.5,
        fill: false,
    },
    IconShape::Line(15.5, 15.5, 21.0, 21.0),
];
const PLAY_SHAPES: [IconShape; 1] = [IconShape::Poly {
    points: &PLAY_BODY,
    closed: true,
    fill: true,
}];
const PAUSE_SHAPES: [IconShape; 2] = [
    IconShape::Rect {
        x: 6.0,
        y: 4.0,
        w: 4.0,
        h: 16.0,
        fill: true,
    },
    IconShape::Rect {
        x: 14.0,
        y: 4.0,
        w: 4.0,
        h: 16.0,
        fill: true,
    },
];
const SLIDERS_SHAPES: [IconShape; 6] = [
    IconShape::Line(4.0, 7.0, 20.0, 7.0),
    IconShape::Circle {
        cx: 8.0,
        cy: 7.0,
        r: 2.4,
        fill: true,
    },
    IconShape::Line(4.0, 12.0, 20.0, 12.0),
    IconShape::Circle {
        cx: 15.0,
        cy: 12.0,
        r: 2.4,
        fill: true,
    },
    IconShape::Line(4.0, 17.0, 20.0, 17.0),
    IconShape::Circle {
        cx: 10.0,
        cy: 17.0,
        r: 2.4,
        fill: true,
    },
];
const VOLUME_SHAPES: [IconShape; 3] = [
    IconShape::Poly {
        points: &VOLUME_BODY,
        closed: true,
        fill: true,
    },
    IconShape::Poly {
        points: &VOLUME_ARC_SMALL,
        closed: false,
        fill: false,
    },
    IconShape::Poly {
        points: &VOLUME_ARC_LARGE,
        closed: false,
        fill: false,
    },
];
const LAYERS_SHAPES: [IconShape; 3] = [
    IconShape::Poly {
        points: &LAYERS_TOP,
        closed: true,
        fill: false,
    },
    IconShape::Poly {
        points: &LAYERS_MID,
        closed: false,
        fill: false,
    },
    IconShape::Poly {
        points: &LAYERS_BOTTOM,
        closed: false,
        fill: false,
    },
];

/// Vector primitives of `icon` (24×24 grid, top-left origin).
pub fn icon_shapes(icon: IconId) -> &'static [IconShape] {
    match icon {
        IconId::Crystal => &CRYSTAL_SHAPES,
        IconId::Shield => &SHIELD_SHAPES,
        IconId::Bolt => &BOLT_SHAPES,
        IconId::Star => &STAR_SHAPES,
        IconId::Heart => &HEART_SHAPES,
        IconId::Lock => &LOCK_SHAPES,
        IconId::Search => &SEARCH_SHAPES,
        IconId::Play => &PLAY_SHAPES,
        IconId::Pause => &PAUSE_SHAPES,
        IconId::Sliders => &SLIDERS_SHAPES,
        IconId::Volume => &VOLUME_SHAPES,
        IconId::Layers => &LAYERS_SHAPES,
    }
}

/// Component families demonstrated in the component hall state matrix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComponentId {
    Button,
    Toggle,
    Slider,
    Input,
    Segmented,
    Card,
    Progress,
    Toast,
}

impl ComponentId {
    /// Component order in the catalog.
    pub const ALL: [ComponentId; 8] = [
        Self::Button,
        Self::Toggle,
        Self::Slider,
        Self::Input,
        Self::Segmented,
        Self::Card,
        Self::Progress,
        Self::Toast,
    ];

    /// Stable exhibit suffix.
    pub fn id(self) -> &'static str {
        match self {
            Self::Button => "button",
            Self::Toggle => "toggle",
            Self::Slider => "slider",
            Self::Input => "input",
            Self::Segmented => "segmented",
            Self::Card => "card",
            Self::Progress => "progress",
            Self::Toast => "toast",
        }
    }

    /// Chinese name.
    pub fn label_cn(self) -> &'static str {
        match self {
            Self::Button => "按钮 Button",
            Self::Toggle => "开关 Toggle",
            Self::Slider => "滑条 Slider",
            Self::Input => "输入框 Input",
            Self::Segmented => "分段控件 Segmented",
            Self::Card => "卡片 Card",
            Self::Progress => "进度条 Progress",
            Self::Toast => "提示条 Toast",
        }
    }

    /// English name.
    pub fn label_en(self) -> &'static str {
        match self {
            Self::Button => "Button",
            Self::Toggle => "Toggle",
            Self::Slider => "Slider",
            Self::Input => "Input",
            Self::Segmented => "Segmented",
            Self::Card => "Card",
            Self::Progress => "Progress",
            Self::Toast => "Toast",
        }
    }

    /// Short Chinese description.
    pub fn description_cn(self) -> &'static str {
        match self {
            Self::Button => "主要操作按钮：玻璃胶囊、顶部高光、按下缩放与聚焦光环。",
            Self::Toggle => "开关：轨道与滑块，开态使用强调色发光。",
            Self::Slider => "滑条：连续数值输入，带填充轨道与玻璃旋钮。",
            Self::Input => "输入框：单行文本，聚焦时描边变亮并显示插入符。",
            Self::Segmented => "分段控件：多选一，选中段带玻璃高亮底。",
            Self::Card => "卡片容器：圆角玻璃面，承载标题、正文与操作。",
            Self::Progress => "进度条：确定/不确定进度与完成态高亮。",
            Self::Toast => "提示条：信息/成功/错误状态，带图标与关闭键。",
        }
    }
}

/// Interaction states shown in the component hall state matrix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComponentState {
    Default,
    Hover,
    Pressed,
    Focus,
    Disabled,
    Loading,
    Error,
    Selected,
}

impl ComponentState {
    /// Matrix order (row-major for the 4×2 grid).
    pub const ALL: [ComponentState; 8] = [
        Self::Default,
        Self::Hover,
        Self::Pressed,
        Self::Focus,
        Self::Disabled,
        Self::Loading,
        Self::Error,
        Self::Selected,
    ];

    /// Chinese state label.
    pub fn label_cn(self) -> &'static str {
        match self {
            Self::Default => "默认",
            Self::Hover => "悬停",
            Self::Pressed => "按下",
            Self::Focus => "聚焦",
            Self::Disabled => "禁用",
            Self::Loading => "加载",
            Self::Error => "错误",
            Self::Selected => "选中",
        }
    }

    /// English state label.
    pub fn label_en(self) -> &'static str {
        match self {
            Self::Default => "DEFAULT",
            Self::Hover => "HOVER",
            Self::Pressed => "PRESSED",
            Self::Focus => "FOCUS",
            Self::Disabled => "DISABLED",
            Self::Loading => "LOADING",
            Self::Error => "ERROR",
            Self::Selected => "SELECTED",
        }
    }

    /// One-line description of the state styling.
    pub fn description_cn(self) -> &'static str {
        match self {
            Self::Default => "静息玻璃表面，1px 冷色描边。",
            Self::Hover => "表面提亮并出现外发光环。",
            Self::Pressed => "表面压暗并轻微内缩，模拟按压。",
            Self::Focus => "强调色描边 + 焦点环，键盘可达。",
            Self::Disabled => "降低对比度与透明度，不响应输入。",
            Self::Loading => "显示旋转进度指示，内容保持占位宽度。",
            Self::Error => "红色描边与错误提示，仍可重试。",
            Self::Selected => "强调色填充底 + 左侧选中指示条。",
        }
    }
}

/// Built-in synthetic audio clips shown in the audio gallery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioClipId {
    SentinelHum,
    Collect,
    Pulse,
    Win,
    Lose,
}

impl AudioClipId {
    /// Audio exhibit order.
    pub const ALL: [AudioClipId; 5] = [
        Self::SentinelHum,
        Self::Collect,
        Self::Pulse,
        Self::Win,
        Self::Lose,
    ];

    /// Stable exhibit suffix.
    pub fn id(self) -> &'static str {
        match self {
            Self::SentinelHum => "sentinel-hum",
            Self::Collect => "collect",
            Self::Pulse => "pulse",
            Self::Win => "win",
            Self::Lose => "lose",
        }
    }

    /// Built-in synthetic clip name registered by `slice_audio`.
    pub fn clip_name(self) -> &'static str {
        match self {
            Self::SentinelHum => crate::slice_audio::SENTINEL_HUM_CLIP,
            Self::Collect => crate::slice_audio::COLLECT_CLIP,
            Self::Pulse => crate::slice_audio::PULSE_CLIP,
            Self::Win => crate::slice_audio::WIN_CLIP,
            Self::Lose => crate::slice_audio::LOSE_CLIP,
        }
    }

    /// Source clip duration in seconds.
    pub fn duration_s(self) -> f32 {
        match self {
            Self::SentinelHum => 1.0,
            Self::Collect => 0.30,
            Self::Pulse => 0.10,
            Self::Win | Self::Lose => 1.5,
        }
    }

    /// Whether the clip loops by default (ambient sentinel hum).
    pub fn looping(self) -> bool {
        matches!(self, Self::SentinelHum)
    }

    /// Whether the clip is spatialized in the game slice.
    pub fn spatial(self) -> bool {
        matches!(self, Self::SentinelHum | Self::Collect)
    }

    /// Waveform envelope buckets `[0, 1]` for the clip.
    pub fn peaks(self) -> Vec<f32> {
        crate::slice_audio::waveform_peaks(self.clip_name()).unwrap_or_default()
    }

    /// Chinese display name.
    pub fn label_cn(self) -> &'static str {
        match self {
            Self::SentinelHum => "哨兵低鸣 Sentinel Hum",
            Self::Collect => "晶体拾取 Collect",
            Self::Pulse => "环境脉冲 Pulse",
            Self::Win => "任务完成 Win",
            Self::Lose => "时间耗尽 Lose",
        }
    }

    /// English display name.
    pub fn label_en(self) -> &'static str {
        match self {
            Self::SentinelHum => "Sentinel Hum",
            Self::Collect => "Crystal Collect",
            Self::Pulse => "Ambient Pulse",
            Self::Win => "Mission Win",
            Self::Lose => "Out of Time",
        }
    }

    /// Chinese description.
    pub fn description_cn(self) -> &'static str {
        match self {
            Self::SentinelHum => {
                "110Hz + 220Hz 整周期合成低频循环，空间化定位在哨兵实体上，可无缝循环。"
            }
            Self::Collect => "880→1760Hz 上扫短音，晶体拾取时按位置空间化播放。",
            Self::Pulse => "440→330Hz 柔和下扫提示音，每 2 秒一次环境脉冲。",
            Self::Win => "C-E-G 大三和弦任务完成提示音，1.5 秒衰减。",
            Self::Lose => "G-Eb-C 下行和弦倒计时耗尽提示音，1.5 秒衰减。",
        }
    }
}

/// Icon lab knobs (preview size, stroke width, filled rendering).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IconLab {
    /// Preview edge length in pixels.
    pub size: u32,
    /// Stroke width in design-grid units (`0.75..=3.0`).
    pub stroke_px: f32,
    /// Draw filled shapes (catalog icons still keep their authored fills).
    pub filled: bool,
}

impl Default for IconLab {
    fn default() -> Self {
        Self {
            size: 48,
            stroke_px: 1.8,
            filled: false,
        }
    }
}

impl IconLab {
    /// Selectable preview sizes.
    pub const SIZES: [u32; 5] = [24, 32, 48, 64, 96];

    /// Cycles the preview size through [`IconLab::SIZES`].
    pub fn cycle_size(&mut self, delta: i32) {
        let current = Self::SIZES
            .iter()
            .position(|size| *size == self.size)
            .unwrap_or(2) as i32;
        let len = Self::SIZES.len() as i32;
        let next = ((current + delta) % len + len) % len;
        self.size = Self::SIZES[next as usize];
    }

    /// Adjusts the stroke width clamped to `0.75..=3.0`.
    pub fn adjust_stroke(&mut self, delta: f32) {
        if delta.is_finite() {
            self.stroke_px = (self.stroke_px + delta).clamp(0.75, 3.0);
        }
    }

    /// Toggles filled rendering.
    pub fn toggle_filled(&mut self) {
        self.filled = !self.filled;
    }
}

/// 3D showcase stage arrangements in the exhibition hall.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelStageId {
    /// Five emissive sentinels around the center stage.
    Sentinels,
    /// Six objects arranged in an orbit.
    Orbit,
    /// Two large focus objects plus three satellites.
    Duo,
}

impl ModelStageId {
    /// Stage order in the catalog.
    pub const ALL: [ModelStageId; 3] = [Self::Sentinels, Self::Orbit, Self::Duo];

    /// Stable exhibit suffix.
    pub fn id(self) -> &'static str {
        match self {
            Self::Sentinels => "sentinels",
            Self::Orbit => "orbit",
            Self::Duo => "duo",
        }
    }

    /// Chinese name.
    pub fn label_cn(self) -> &'static str {
        match self {
            Self::Sentinels => "经典展示台",
            Self::Orbit => "环形轨道",
            Self::Duo => "双星聚焦",
        }
    }

    /// English name.
    pub fn label_en(self) -> &'static str {
        match self {
            Self::Sentinels => "Sentinels",
            Self::Orbit => "Orbit",
            Self::Duo => "Duo",
        }
    }

    /// Short Chinese description.
    pub fn description_cn(self) -> &'static str {
        match self {
            Self::Sentinels => "5 个发光展示体散布在纯黑展台上，最适合观察玻璃面板后方的柔和色彩。",
            Self::Orbit => "6 个展示体围成环形轨道并缓慢旋转，适合观察材质折射与边缘高光。",
            Self::Duo => "2 个主展示体加 3 个小伴星，形成聚焦构图，适合动作展品与卡片动效。",
        }
    }
}

/// What an exhibit item previews on the center stage.
#[derive(Clone, Debug, PartialEq)]
pub enum ExhibitKind {
    /// A Liquid Glass material preset.
    Material(GlassPresetId),
    /// A scanned PNG asset from the image library.
    Image {
        /// Asset library id (for example `textures/crystal.png`).
        asset_id: String,
        /// Source pixel width.
        width: u32,
        /// Source pixel height.
        height: u32,
    },
    /// A motion preset (curve or spring).
    Motion(MotionPresetId),
    /// A 3D showcase arrangement.
    Model(ModelStageId),
    /// A self-designed vector icon.
    Icon(IconId),
    /// A Liquid Glass component shown in the state matrix.
    Component(ComponentId),
    /// A synthetic audio clip with waveform preview.
    Audio(AudioClipId),
    /// A decoded video asset from the editor video library.
    Video {
        /// Stable video library id.
        asset_id: String,
        /// Display name.
        name: String,
        /// Frame width in pixels.
        width: u32,
        /// Frame height in pixels.
        height: u32,
        /// Number of decoded frames.
        frame_count: usize,
        /// Average frames per second.
        fps: f32,
        /// Total duration in seconds.
        duration_s: f32,
        /// Codec label.
        codec: String,
        /// Container label.
        container: String,
        /// Whether the source loops indefinitely.
        looped: bool,
    },
}

/// Dynamic video exhibit metadata supplied by the editor's video library.
#[derive(Clone, Debug, PartialEq)]
pub struct VideoExhibitInfo {
    /// Stable video library id.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Frame width in pixels.
    pub width: u32,
    /// Frame height in pixels.
    pub height: u32,
    /// Number of decoded frames.
    pub frame_count: usize,
    /// Average frames per second.
    pub fps: f32,
    /// Total duration in seconds.
    pub duration_s: f32,
    /// Codec label.
    pub codec: String,
    /// Container label.
    pub container: String,
    /// Whether the source loops indefinitely.
    pub looped: bool,
}

impl ExhibitKind {
    /// Category this kind belongs to.
    pub fn category(&self) -> ExhibitCategory {
        match self {
            Self::Material(_) => ExhibitCategory::Material,
            Self::Image { .. } => ExhibitCategory::Image,
            Self::Motion(_) => ExhibitCategory::Motion,
            Self::Model(_) => ExhibitCategory::Model,
            Self::Icon(_) => ExhibitCategory::Icon,
            Self::Component(_) => ExhibitCategory::Component,
            Self::Audio(_) => ExhibitCategory::Audio,
            Self::Video { .. } => ExhibitCategory::Video,
        }
    }

    /// Label of the primary inspector action button.
    pub fn action_label_cn(&self) -> &'static str {
        match self {
            Self::Material(_) => "在玻璃编辑器中打开",
            Self::Image { .. } => "在图片编辑中打开",
            Self::Motion(_) => "播放 / 重播动效",
            Self::Model(_) => "切换 3D 展台",
            Self::Icon(_) => "在图标实验室调整",
            Self::Component(_) => "查看组件状态矩阵",
            Self::Audio(_) => "播放 / 触发音频",
            Self::Video { .. } => "添加到时间线视频轨",
        }
    }

    /// Label of the primary inspector action button (ASCII fallback).
    pub fn action_label_en(&self) -> &'static str {
        match self {
            Self::Material(_) => "OPEN GLASS EDITOR",
            Self::Image { .. } => "OPEN IMAGE EDITOR",
            Self::Motion(_) => "PLAY MOTION",
            Self::Model(_) => "CYCLE 3D STAGE",
            Self::Icon(_) => "TUNE IN ICON LAB",
            Self::Component(_) => "VIEW STATE MATRIX",
            Self::Audio(_) => "PLAY AUDIO",
            Self::Video { .. } => "ADD TO TIMELINE",
        }
    }
}

/// One catalog entry in the exhibition hall.
#[derive(Clone, Debug, PartialEq)]
pub struct ExhibitItem {
    /// Stable id (`material.regular`, `image:textures/crystal.png`, ...).
    pub id: String,
    /// Chinese display name.
    pub name_cn: String,
    /// English display name.
    pub name_en: String,
    /// Owning category (never `All`/`Featured`).
    pub category: ExhibitCategory,
    /// Search/filter tags.
    pub tags: Vec<String>,
    /// Chinese description.
    pub desc_cn: String,
    /// English description.
    pub desc_en: String,
    /// Short subtitle shown in the catalog list.
    pub subtitle_cn: String,
    /// Preview payload.
    pub kind: ExhibitKind,
}

/// Live motion demo state used by the action exhibits.
#[derive(Clone, Debug)]
pub struct MotionDemo {
    engine: MotionEngine,
    preset: MotionPresetId,
    speed: f32,
    loop_enabled: bool,
    scrub: Option<f32>,
    response_s: f32,
    damping_fraction: f32,
}

impl MotionDemo {
    /// Creates a demo for `preset` with default tuning, loop on, 1x speed.
    pub fn with_preset(preset: MotionPresetId) -> Self {
        let spec = preset.spec();
        Self {
            engine: MotionEngine::new(preset),
            preset,
            speed: 1.0,
            loop_enabled: true,
            scrub: None,
            response_s: spec.response_s,
            damping_fraction: spec.damping_fraction,
        }
    }

    /// Active motion preset.
    pub fn preset(&self) -> MotionPresetId {
        self.preset
    }

    /// Switches the demo preset and resets motion/tuning.
    pub fn set_preset(&mut self, preset: MotionPresetId) {
        *self = Self::with_preset(preset);
    }

    /// Underlying engine (stats, target, progress).
    pub fn engine(&self) -> &MotionEngine {
        &self.engine
    }

    /// Value shown on stage: scrubbed timeline value or live engine value.
    pub fn value(&self) -> f32 {
        match self.scrub {
            Some(progress) => self.engine.sample(progress),
            None => self.engine.value(),
        }
    }

    /// Display progress (`0..=1`): scrub position or live engine progress.
    pub fn progress(&self) -> f32 {
        match self.scrub {
            Some(progress) => progress,
            None => self.engine.progress(),
        }
    }

    /// Whether the loop toggle is enabled.
    pub fn loop_enabled(&self) -> bool {
        self.loop_enabled
    }

    /// Enables/disables ping-pong looping (ignored under reduced motion).
    pub fn set_loop(&mut self, on: bool) {
        self.loop_enabled = on;
    }

    /// Time scale multiplier.
    pub fn speed(&self) -> f32 {
        self.speed
    }

    /// Sets time scale (clamped `0.25..=4.0` by the engine).
    pub fn set_speed(&mut self, speed: f32) {
        if speed.is_finite() {
            self.speed = speed.clamp(0.25, 4.0);
            self.engine.set_time_scale(self.speed);
        }
    }

    /// Current timeline scrub position, if any.
    pub fn scrub(&self) -> Option<f32> {
        self.scrub
    }

    /// Scrubs the timeline to normalized `progress` (pauses live playback).
    pub fn set_scrub(&mut self, progress: f32) {
        if progress.is_finite() {
            self.scrub = Some(progress.clamp(0.0, 1.0));
        }
    }

    /// Clears timeline scrubbing and resumes live playback.
    pub fn clear_scrub(&mut self) {
        self.scrub = None;
    }

    /// Active spring tuning `(response_s, damping_fraction)`.
    pub fn tuning(&self) -> (f32, f32) {
        (self.response_s, self.damping_fraction)
    }

    /// Overrides spring tuning and mirrors it into the live engine.
    pub fn set_tuning(&mut self, response_s: f32, damping_fraction: f32) {
        let spec = self.preset.spec();
        let response = if response_s.is_finite() {
            response_s.clamp(0.08, 1.5)
        } else {
            spec.response_s
        };
        let damping = if damping_fraction.is_finite() {
            damping_fraction.clamp(0.1, 1.5)
        } else {
            spec.damping_fraction
        };
        self.response_s = response;
        self.damping_fraction = damping;
        self.engine.set_spring_tuning(response, damping);
    }

    /// Restores preset default tuning.
    pub fn reset_tuning(&mut self) {
        let spec = self.preset.spec();
        self.set_tuning(spec.response_s, spec.damping_fraction);
    }

    /// Restarts a fresh `0 -> 1` cycle (also clears scrubbing).
    pub fn trigger(&mut self) {
        self.scrub = None;
        self.engine.set_paused(false);
        self.engine.set_time_scale(self.speed);
        self.engine.restart();
    }

    /// Advances live playback; scrubbing pauses the engine, reduced motion
    /// disables looping and jumps to the target.
    pub fn update(&mut self, dt_s: f32, reduce_motion: bool) {
        self.engine.set_time_scale(self.speed);
        self.engine
            .set_looped(self.loop_enabled && !reduce_motion && self.scrub.is_none());
        self.engine.set_reduce_motion(reduce_motion);
        self.engine.set_paused(self.scrub.is_some());
        if self.scrub.is_none() {
            self.engine.update(dt_s);
        }
    }
}

/// Exhibition hall state: catalog, category filter, selection, favorites and
/// the motion demo.
#[derive(Clone, Debug)]
pub struct ExhibitState {
    items: Vec<ExhibitItem>,
    entries: Vec<LibraryEntry>,
    videos: Vec<VideoExhibitInfo>,
    category: ExhibitCategory,
    selected_id: String,
    favorites: BTreeSet<String>,
    /// Live motion demo shared by all motion exhibits.
    pub motion: MotionDemo,
    /// Icon lab knobs shared by all icon exhibits.
    pub icon_lab: IconLab,
    /// Highlighted state cell in the component hall state matrix.
    pub component_state: ComponentState,
    audio_playing: bool,
    audio_progress: f32,
    audio_looping: bool,
    audio_spatial: bool,
    audio_triggers: u32,
    audio_peak: f32,
    audio_peaks: Vec<f32>,
    video_playing: bool,
    video_progress: f32,
    video_looping: bool,
    /// Latest hall status line for the console.
    pub status: String,
    /// Catalog scroll offset (rows), managed by the UI.
    pub scroll: usize,
}

impl ExhibitState {
    /// Builds the hall from the current image library entries.
    pub fn new(entries: &[LibraryEntry]) -> Self {
        let items = build_items(entries, &[]);
        let selected_id = items
            .iter()
            .find(|item| item.id == "material.regular")
            .or_else(|| items.first())
            .map(|item| item.id.clone())
            .unwrap_or_default();
        let mut hall = Self {
            items,
            entries: entries.to_vec(),
            videos: Vec::new(),
            category: ExhibitCategory::All,
            selected_id,
            favorites: BTreeSet::new(),
            motion: MotionDemo::with_preset(MotionPresetId::Snappy),
            icon_lab: IconLab::default(),
            component_state: ComponentState::Default,
            audio_playing: false,
            audio_progress: 0.0,
            audio_looping: false,
            audio_spatial: false,
            audio_triggers: 0,
            audio_peak: 0.0,
            audio_peaks: Vec::new(),
            video_playing: false,
            video_progress: 0.0,
            video_looping: true,
            status: String::new(),
            scroll: 0,
        };
        hall.reset_audio_for_selection();
        hall.reset_video_for_selection();
        hall
    }

    /// Rebuilds dynamic image exhibits while preserving filter, favorites and
    /// selection when possible.
    pub fn sync(&mut self, entries: &[LibraryEntry]) {
        self.entries = entries.to_vec();
        self.rebuild_from_sources();
    }

    /// Rebuilds dynamic video exhibits from the editor video library while
    /// preserving filter, favorites and selection when possible.
    pub fn sync_videos(&mut self, videos: &[VideoExhibitInfo]) {
        self.videos = videos.to_vec();
        self.rebuild_from_sources();
    }

    fn rebuild_from_sources(&mut self) {
        self.items = build_items(&self.entries, &self.videos);
        if !self.items.iter().any(|item| item.id == self.selected_id) {
            let fallback = self
                .visible_items()
                .first()
                .map(|item| item.id.clone())
                .or_else(|| self.items.first().map(|item| item.id.clone()))
                .unwrap_or_default();
            if !fallback.is_empty() {
                self.select(&fallback);
            } else {
                self.selected_id.clear();
            }
        }
        if self.selected_video_id().is_none() {
            self.video_playing = false;
            self.video_progress = 0.0;
        }
    }

    /// Full catalog in display order.
    pub fn items(&self) -> &[ExhibitItem] {
        &self.items
    }

    /// Active category filter.
    pub fn category(&self) -> ExhibitCategory {
        self.category
    }

    /// Selected exhibit id.
    pub fn selected_id(&self) -> &str {
        &self.selected_id
    }

    /// Looks up an item by id.
    pub fn item(&self, id: &str) -> Option<&ExhibitItem> {
        self.items.iter().find(|item| item.id == id)
    }

    /// Currently selected item.
    pub fn selected_item(&self) -> Option<&ExhibitItem> {
        self.item(&self.selected_id)
    }

    /// Whether `id` is in the featured favorites.
    pub fn is_favorite(&self, id: &str) -> bool {
        self.favorites.contains(id)
    }

    /// Toggles the featured favorite flag for `id`.
    pub fn toggle_favorite(&mut self, id: &str) {
        if !self.favorites.remove(id) {
            self.favorites.insert(id.to_owned());
        }
    }

    /// Number of items shown under `category`.
    pub fn category_count(&self, category: ExhibitCategory) -> usize {
        match category {
            ExhibitCategory::All => self.items.len(),
            ExhibitCategory::Featured => self
                .items
                .iter()
                .filter(|item| self.favorites.contains(&item.id))
                .count(),
            other => self
                .items
                .iter()
                .filter(|item| item.category == other)
                .count(),
        }
    }

    /// Items passing the active category filter in stable catalog order.
    pub fn visible_items(&self) -> Vec<&ExhibitItem> {
        self.items
            .iter()
            .filter(|item| self.matches_category(item))
            .collect()
    }

    /// Whether `item` passes the active category filter.
    pub fn matches_category(&self, item: &ExhibitItem) -> bool {
        match self.category {
            ExhibitCategory::All => true,
            ExhibitCategory::Featured => self.favorites.contains(&item.id),
            other => item.category == other,
        }
    }

    /// Switches the category filter; selects the first visible item when the
    /// current selection is filtered out.
    pub fn set_category(&mut self, category: ExhibitCategory) {
        self.category = category;
        self.scroll = 0;
        let visible = self.matches_selected();
        if !visible {
            let next = self
                .visible_items()
                .first()
                .map(|item| item.id.clone())
                .unwrap_or_default();
            if !next.is_empty() {
                self.select(&next);
            }
        }
    }

    fn matches_selected(&self) -> bool {
        self.selected_item()
            .is_some_and(|item| self.matches_category(item))
    }

    /// Selects an exhibit by id. Selecting a motion exhibit also switches the
    /// motion demo preset.
    pub fn select(&mut self, id: &str) -> bool {
        let Some(item) = self.item(id).cloned() else {
            return false;
        };
        if let ExhibitKind::Motion(preset) = item.kind
            && self.motion.preset() != preset
        {
            self.motion.set_preset(preset);
        }
        let selection_changed = self.selected_id != item.id;
        self.selected_id = item.id.clone();
        if selection_changed {
            self.reset_audio_for_selection();
            self.reset_video_for_selection();
        }
        self.status = format!("已选择 {} · {}", item.name_cn, item.category.label_cn());
        true
    }

    fn reset_video_for_selection(&mut self) {
        self.video_playing = false;
        self.video_progress = 0.0;
        let looped = match self.selected_kind() {
            Some(ExhibitKind::Video { looped, .. }) => Some(*looped),
            _ => None,
        };
        self.video_looping = looped.unwrap_or(true);
    }

    /// Selected video library id, when the current exhibit is a video.
    pub fn selected_video_id(&self) -> Option<&str> {
        match self.selected_kind()? {
            ExhibitKind::Video { asset_id, .. } => Some(asset_id.as_str()),
            _ => None,
        }
    }

    /// Whether the selected video exhibit is playing.
    pub fn video_playing(&self) -> bool {
        self.video_playing
    }

    /// Playback progress of the selected video (`0..=1`).
    pub fn video_progress(&self) -> f32 {
        self.video_progress
    }

    /// Loop toggle for video preview playback.
    pub fn video_loop_enabled(&self) -> bool {
        self.video_looping
    }

    /// Starts (or restarts) the selected video preview from 0.
    pub fn video_trigger(&mut self) -> bool {
        let Some(ExhibitKind::Video { name, .. }) = self.selected_kind() else {
            return false;
        };
        let name = name.clone();
        self.video_playing = true;
        self.video_progress = 0.0;
        self.status = format!("播放视频展品 · {name}");
        true
    }

    /// Pauses the selected video preview.
    pub fn video_stop(&mut self) -> bool {
        let Some(ExhibitKind::Video { name, .. }) = self.selected_kind() else {
            return false;
        };
        let name = name.clone();
        self.video_playing = false;
        self.status = format!(
            "暂停视频展品 · {name} @ {:.0}%",
            self.video_progress * 100.0
        );
        true
    }

    /// Toggles play/pause on the selected video exhibit.
    pub fn video_toggle_play(&mut self) -> bool {
        if self.video_playing {
            self.video_stop()
        } else {
            self.video_trigger()
        }
    }

    /// Toggles looping for video preview playback.
    pub fn video_toggle_loop(&mut self) -> bool {
        if self.selected_video_id().is_none() {
            return false;
        }
        self.video_looping = !self.video_looping;
        self.status = format!("视频循环: {}", if self.video_looping { "开" } else { "关" });
        true
    }

    /// Seeks the selected video preview to normalized `progress`.
    pub fn video_seek(&mut self, progress: f32) -> bool {
        if self.selected_video_id().is_none() || !progress.is_finite() {
            return false;
        }
        self.video_progress = progress.clamp(0.0, 1.0);
        true
    }

    fn reset_audio_for_selection(&mut self) {
        self.audio_playing = false;
        self.audio_progress = 0.0;
        self.audio_triggers = 0;
        self.audio_peak = 0.0;
        self.audio_peaks.clear();
        if let Some(ExhibitKind::Audio(clip)) = self.selected_kind() {
            let clip = *clip;
            self.audio_looping = clip.looping();
            self.audio_spatial = clip.spatial();
            self.audio_peaks = clip.peaks();
        } else {
            self.audio_looping = false;
            self.audio_spatial = false;
        }
    }

    /// Selected audio clip, when the current exhibit is an audio item.
    pub fn selected_audio(&self) -> Option<AudioClipId> {
        match self.selected_kind()? {
            ExhibitKind::Audio(clip) => Some(*clip),
            _ => None,
        }
    }

    /// Selected icon, when the current exhibit is an icon item.
    pub fn selected_icon(&self) -> Option<IconId> {
        match self.selected_kind()? {
            ExhibitKind::Icon(icon) => Some(*icon),
            _ => None,
        }
    }

    /// Selected component family, when the current exhibit is a component.
    pub fn selected_component(&self) -> Option<ComponentId> {
        match self.selected_kind()? {
            ExhibitKind::Component(component) => Some(*component),
            _ => None,
        }
    }

    /// Whether the selected audio exhibit is currently auditioning.
    pub fn audio_playing(&self) -> bool {
        self.audio_playing
    }

    /// Audition progress of the selected clip (`0..=1`).
    pub fn audio_progress(&self) -> f32 {
        self.audio_progress
    }

    /// Loop toggle for the audio audition.
    pub fn audio_loop_enabled(&self) -> bool {
        self.audio_looping
    }

    /// Spatial toggle for the audio audition (shows a pan indicator).
    pub fn audio_spatial_enabled(&self) -> bool {
        self.audio_spatial
    }

    /// Number of triggers fired for the currently selected audio exhibit.
    pub fn audio_triggers(&self) -> u32 {
        self.audio_triggers
    }

    /// Envelope amplitude at the current audition progress (`0..=1`).
    pub fn audio_peak(&self) -> f32 {
        self.audio_peak
    }

    /// Waveform envelope buckets of the selected audio clip.
    pub fn audio_peaks(&self) -> &[f32] {
        &self.audio_peaks
    }

    /// Starts (or restarts) the selected audio exhibit from 0.
    pub fn audio_trigger(&mut self) -> bool {
        let Some(clip) = self.selected_audio() else {
            return false;
        };
        if self.audio_peaks.is_empty() {
            self.audio_peaks = clip.peaks();
        }
        self.audio_playing = true;
        self.audio_progress = 0.0;
        self.audio_triggers = self.audio_triggers.saturating_add(1);
        self.audio_peak = self.audio_peaks.first().copied().unwrap_or(0.0);
        self.status = format!("播放音频展品 · {}", clip.label_cn());
        true
    }

    /// Stops the current audio audition and rewinds it to 0.
    pub fn audio_stop(&mut self) -> bool {
        let Some(clip) = self.selected_audio() else {
            return false;
        };
        self.audio_playing = false;
        self.audio_progress = 0.0;
        self.audio_peak = 0.0;
        self.status = format!("已停止音频展品 · {}", clip.label_cn());
        true
    }

    /// Toggles looping for the audio audition.
    pub fn audio_toggle_loop(&mut self) -> bool {
        if self.selected_audio().is_none() {
            return false;
        }
        self.audio_looping = !self.audio_looping;
        self.status = format!("音频循环: {}", if self.audio_looping { "开" } else { "关" });
        true
    }

    /// Toggles spatial pan simulation for the audio audition.
    pub fn audio_toggle_spatial(&mut self) -> bool {
        if self.selected_audio().is_none() {
            return false;
        }
        self.audio_spatial = !self.audio_spatial;
        self.status = format!("空间环绕: {}", if self.audio_spatial { "开" } else { "关" });
        true
    }

    /// Cycles the highlighted state cell in the component matrix.
    pub fn cycle_component_state(&mut self, delta: i32) {
        let current = ComponentState::ALL
            .iter()
            .position(|state| *state == self.component_state)
            .unwrap_or(0) as i32;
        let len = ComponentState::ALL.len() as i32;
        let next = ((current + delta) % len + len) % len;
        self.component_state = ComponentState::ALL[next as usize];
        self.status = format!(
            "组件状态 · {} — {}",
            self.component_state.label_cn(),
            self.component_state.description_cn()
        );
    }

    /// Advances the live motion demo and the audio audition simulation.
    pub fn advance(&mut self, dt_s: f32, reduce_motion: bool) {
        if !dt_s.is_finite() || dt_s <= 0.0 {
            return;
        }
        self.motion.update(dt_s, reduce_motion);
        if self.video_playing {
            let duration = match self.selected_kind() {
                Some(ExhibitKind::Video { duration_s, .. }) => (*duration_s).max(0.01),
                _ => 0.0,
            };
            if duration <= 0.0 {
                self.video_playing = false;
            } else {
                self.video_progress += dt_s.min(0.1) / duration;
                if self.video_progress >= 1.0 {
                    if self.video_looping && !reduce_motion {
                        self.video_progress = self.video_progress.fract();
                    } else {
                        self.video_progress = 1.0;
                        self.video_playing = false;
                    }
                }
            }
        }
        if !self.audio_playing {
            return;
        }
        let Some(clip) = self.selected_audio() else {
            self.audio_playing = false;
            return;
        };
        let duration = clip.duration_s().max(0.01);
        self.audio_progress += dt_s.min(0.1) / duration;
        if self.audio_progress >= 1.0 {
            if self.audio_looping && !reduce_motion {
                self.audio_progress = self.audio_progress.fract();
            } else {
                self.audio_progress = 1.0;
                self.audio_playing = false;
            }
        }
        let last = self.audio_peaks.len().saturating_sub(1);
        let index =
            ((self.audio_progress.clamp(0.0, 1.0) * last as f32).round() as usize).min(last);
        let envelope = self.audio_peaks.get(index).copied().unwrap_or(0.0);
        self.audio_peak = if self.audio_playing || self.audio_progress >= 1.0 {
            envelope
        } else {
            0.0
        };
        if !self.audio_playing && self.audio_progress >= 1.0 {
            self.audio_peak = 0.0;
        }
    }

    /// Selects the next/previous item within the active filter.
    pub fn select_step(&mut self, delta: i32) {
        let visible = self.visible_items();
        if visible.is_empty() {
            return;
        }
        let current = visible
            .iter()
            .position(|item| item.id == self.selected_id)
            .unwrap_or(0);
        let len = visible.len() as i32;
        let next = ((current as i32 + delta) % len + len) % len;
        let id = visible[next as usize].id.clone();
        self.select(&id);
    }

    /// Asset id when the selected exhibit is an image.
    pub fn selected_image_id(&self) -> Option<&str> {
        match self.selected_kind()? {
            ExhibitKind::Image { asset_id, .. } => Some(asset_id.as_str()),
            _ => None,
        }
    }

    /// Kind of the selected exhibit.
    pub fn selected_kind(&self) -> Option<&ExhibitKind> {
        self.selected_item().map(|item| &item.kind)
    }

    /// Cycles the 3D stage model exhibits (used by the Model inspector action).
    pub fn cycle_model_stage(&mut self) {
        let Some(current) = self.selected_item().map(|item| item.kind.clone()) else {
            return;
        };
        if let ExhibitKind::Model(stage) = current {
            let index = ModelStageId::ALL
                .iter()
                .position(|candidate| *candidate == stage)
                .unwrap_or(0);
            let next = ModelStageId::ALL[(index + 1) % ModelStageId::ALL.len()];
            let id = format!("model.{}", next.id());
            self.select(&id);
        }
    }
}

fn build_items(entries: &[LibraryEntry], videos: &[VideoExhibitInfo]) -> Vec<ExhibitItem> {
    let mut items = Vec::new();
    for preset in GlassPresetId::ALL {
        let (name_cn, desc_cn, desc_en, subtitle) = match preset {
            GlassPresetId::Regular => (
                "常规玻璃 Regular",
                "标准烟色玻璃：均衡模糊、细腻折射与高光边缘，适合面板和检查器。",
                "Standard smoked glass with balanced blur, refraction and rim.",
                "模糊 16px · 圆角 22px",
            ),
            GlassPresetId::Clear => (
                "清透玻璃 Clear",
                "更薄的着色与更轻的模糊，让背景清晰透出。",
                "Clear glass with thinner tint and lighter blur.",
                "模糊 10px · 圆角 24px",
            ),
            GlassPresetId::Tinted => (
                "着色玻璃 Tinted",
                "更深的彩色玻璃体，增强与内容的分离。",
                "Deeper tinted glass body for stronger separation.",
                "模糊 20px · 着色加强",
            ),
            GlassPresetId::HighContrast => (
                "高对比玻璃 High Contrast",
                "严格可读性的深色玻璃体，适合无障碍场景。",
                "High-contrast dark body for strict readability.",
                "模糊 12px · 高对比",
            ),
        };
        items.push(ExhibitItem {
            id: format!(
                "material.{}",
                preset.label().to_ascii_lowercase().replace(' ', "-")
            ),
            name_cn: name_cn.to_owned(),
            name_en: format!("Material · {}", preset.label()),
            category: ExhibitCategory::Material,
            tags: vec![
                "玻璃".to_owned(),
                "材质".to_owned(),
                preset.label().to_owned(),
            ],
            desc_cn: desc_cn.to_owned(),
            desc_en: desc_en.to_owned(),
            subtitle_cn: subtitle.to_owned(),
            kind: ExhibitKind::Material(preset),
        });
    }
    for preset in MotionPresetId::ALL {
        let (name_cn, desc_cn, desc_en, subtitle) = match preset {
            MotionPresetId::Quick => (
                "快速响应 Quick",
                "140ms ease-out 曲线，适合悬停与按压反馈。",
                "140 ms ease-out curve for hover and press feedback.",
                "曲线 140ms · Ease Out",
            ),
            MotionPresetId::Standard => (
                "标准过渡 Standard",
                "240ms ease-in-out 曲线，适合常规状态切换。",
                "240 ms ease-in-out curve for standard transitions.",
                "曲线 240ms · Ease In-Out",
            ),
            MotionPresetId::Emphasized => (
                "强调进场 Emphasized",
                "420ms ease-out 曲线，适合面板进场与较大表面。",
                "420 ms ease-out curve for entrances and larger surfaces.",
                "曲线 420ms · Ease Out",
            ),
            MotionPresetId::Snappy => (
                "弹性利落 Snappy",
                "低过冲弹簧，响应快、干净利落，可中断与反向。",
                "Snappy low-overshoot spring; interruptible and reversible.",
                "弹簧 0.22s · 阻尼 0.72",
            ),
            MotionPresetId::Gentle => (
                "柔和弹簧 Gentle",
                "接近临界阻尼，动作柔和收敛，稳定不弹跳。",
                "Near critically damped spring with a soft settle.",
                "弹簧 0.45s · 阻尼 0.90",
            ),
            MotionPresetId::Bouncy => (
                "弹跳弹簧 Bouncy",
                "欠阻尼弹簧，到达终点后有明显回弹过冲。",
                "Underdamped spring with visible overshoot.",
                "弹簧 0.55s · 阻尼 0.50",
            ),
        };
        items.push(ExhibitItem {
            id: format!("motion.{}", preset.label().to_ascii_lowercase()),
            name_cn: name_cn.to_owned(),
            name_en: format!("Motion · {}", preset.label()),
            category: ExhibitCategory::Motion,
            tags: vec![
                "动效".to_owned(),
                "弹簧".to_owned(),
                preset.label().to_owned(),
            ],
            desc_cn: desc_cn.to_owned(),
            desc_en: desc_en.to_owned(),
            subtitle_cn: subtitle.to_owned(),
            kind: ExhibitKind::Motion(preset),
        });
    }
    for icon in IconId::ALL {
        items.push(ExhibitItem {
            id: format!("icon.{}", icon.id()),
            name_cn: format!("{}图标 {}", icon.label_cn(), icon.label_en()),
            name_en: format!("Icon · {}", icon.label_en()),
            category: ExhibitCategory::Icon,
            tags: vec![
                "图标".to_owned(),
                "矢量".to_owned(),
                icon.label_en().to_ascii_lowercase(),
            ],
            desc_cn: format!(
                "自有 24×24 矢量图标「{}」：线宽、圆角与填充可在图标实验室实时调整，并支持多尺寸玻璃砖预览。",
                icon.label_cn()
            ),
            desc_en: format!(
                "Original 24×24 vector icon {} with adjustable stroke and preview sizes.",
                icon.label_en()
            ),
            subtitle_cn: format!("图标 · 24×24 矢量 · {}", icon.label_cn()),
            kind: ExhibitKind::Icon(icon),
        });
    }
    for component in ComponentId::ALL {
        items.push(ExhibitItem {
            id: format!("component.{}", component.id()),
            name_cn: component.label_cn().to_owned(),
            name_en: format!("Component · {}", component.label_en()),
            category: ExhibitCategory::Component,
            tags: vec![
                "组件".to_owned(),
                "状态矩阵".to_owned(),
                component.label_en().to_ascii_lowercase(),
            ],
            desc_cn: component.description_cn().to_owned(),
            desc_en: format!(
                "Liquid Glass {} with an eight-state preview matrix.",
                component.label_en()
            ),
            subtitle_cn: "组件 · 8 状态矩阵".to_owned(),
            kind: ExhibitKind::Component(component),
        });
    }
    for clip in AudioClipId::ALL {
        items.push(ExhibitItem {
            id: format!("audio.{}", clip.id()),
            name_cn: clip.label_cn().to_owned(),
            name_en: format!("Audio · {}", clip.label_en()),
            category: ExhibitCategory::Audio,
            tags: vec![
                "音频".to_owned(),
                "波形".to_owned(),
                if clip.looping() {
                    "循环".to_owned()
                } else {
                    "单次".to_owned()
                },
            ],
            desc_cn: clip.description_cn().to_owned(),
            desc_en: format!(
                "Synthetic {} clip ({:.2} s) with waveform and audition preview.",
                clip.label_en(),
                clip.duration_s()
            ),
            subtitle_cn: format!(
                "音频 · {:.2}s · {}",
                clip.duration_s(),
                if clip.spatial() {
                    "空间"
                } else {
                    "非空间"
                }
            ),
            kind: ExhibitKind::Audio(clip),
        });
    }
    for video in videos {
        items.push(ExhibitItem {
            id: format!("video:{}", video.id),
            name_cn: video.name.clone(),
            name_en: format!("Video · {}", video.id),
            category: ExhibitCategory::Video,
            tags: vec![
                "视频".to_owned(),
                "解码".to_owned(),
                video.codec.clone(),
                video.container.clone(),
            ],
            desc_cn: format!(
                "已解码视频 {}：{}×{}，{} 帧 @ {:.1} fps，{:.2} 秒，{} / {}。可实时预览、逐帧拖动并一键加入时间线视频轨。",
                video.name,
                video.width,
                video.height,
                video.frame_count,
                video.fps,
                video.duration_s,
                video.container,
                video.codec
            ),
            desc_en: format!(
                "Decoded video {}: {}x{}, {} frames @ {:.1} fps, {:.2}s ({}/{}).",
                video.name,
                video.width,
                video.height,
                video.frame_count,
                video.fps,
                video.duration_s,
                video.container,
                video.codec
            ),
            subtitle_cn: format!(
                "视频 · {}×{} · {:.2}s · {} 帧 · {}",
                video.width, video.height, video.duration_s, video.frame_count, video.codec
            ),
            kind: ExhibitKind::Video {
                asset_id: video.id.clone(),
                name: video.name.clone(),
                width: video.width,
                height: video.height,
                frame_count: video.frame_count,
                fps: video.fps,
                duration_s: video.duration_s,
                codec: video.codec.clone(),
                container: video.container.clone(),
                looped: video.looped,
            },
        });
    }
    for stage in ModelStageId::ALL {
        items.push(ExhibitItem {
            id: format!("model.{}", stage.id()),
            name_cn: format!("{} {}", stage.label_cn(), stage.label_en()),
            name_en: format!("3D Stage · {}", stage.label_en()),
            category: ExhibitCategory::Model,
            tags: vec!["3D".to_owned(), "展台".to_owned(), "展示体".to_owned()],
            desc_cn: stage.description_cn().to_owned(),
            desc_en: "Procedural emissive showcase stage rendered by the engine.".to_owned(),
            subtitle_cn: "3D 展台 · 发光展示体".to_owned(),
            kind: ExhibitKind::Model(stage),
        });
    }
    for entry in entries {
        items.push(ExhibitItem {
            id: format!("image:{}", entry.id),
            name_cn: entry.name.clone(),
            name_en: entry.id.clone(),
            category: ExhibitCategory::Image,
            tags: std::iter::once("图片".to_owned())
                .chain(entry.tags.iter().cloned())
                .collect(),
            desc_cn: format!(
                "图片素材 {}×{} 像素，来自 {}。可在图片编辑器中继续裁剪、加特效与多图层合成。",
                entry.width, entry.height, entry.relative_path
            ),
            desc_en: format!(
                "PNG image {}×{} from {}.",
                entry.width, entry.height, entry.relative_path
            ),
            subtitle_cn: format!(
                "图片 · {}×{} · {}",
                entry.width,
                entry.height,
                entry.tags.join("/")
            ),
            kind: ExhibitKind::Image {
                asset_id: entry.id.clone(),
                width: entry.width,
                height: entry.height,
            },
        });
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, name: &str, width: u32, height: u32, tag: &str) -> LibraryEntry {
        LibraryEntry {
            id: id.to_owned(),
            name: name.to_owned(),
            relative_path: id.to_owned(),
            width,
            height,
            bytes: 128,
            tags: vec![tag.to_owned()],
        }
    }

    fn entries() -> Vec<LibraryEntry> {
        vec![
            entry("textures/sample.png", "sample", 16, 16, "textures"),
            entry("images/icon.png", "icon", 32, 24, "images"),
        ]
    }

    #[test]
    fn catalog_contains_all_kinds_and_counts() {
        let hall = ExhibitState::new(&entries());
        assert_eq!(hall.items().len(), 4 + 6 + 3 + 2 + 12 + 8 + 5);
        assert_eq!(hall.category_count(ExhibitCategory::Material), 4);
        assert_eq!(hall.category_count(ExhibitCategory::Motion), 6);
        assert_eq!(hall.category_count(ExhibitCategory::Model), 3);
        assert_eq!(hall.category_count(ExhibitCategory::Image), 2);
        assert_eq!(hall.category_count(ExhibitCategory::Icon), 12);
        assert_eq!(hall.category_count(ExhibitCategory::Component), 8);
        assert_eq!(hall.category_count(ExhibitCategory::Audio), 5);
        assert_eq!(hall.category_count(ExhibitCategory::Featured), 0);
        assert_eq!(hall.selected_id(), "material.regular");
        assert!(matches!(
            hall.selected_kind(),
            Some(ExhibitKind::Material(GlassPresetId::Regular))
        ));
        assert!(hall.item("image:textures/sample.png").is_some());
        assert!(hall.item("icon.crystal").is_some());
        assert!(hall.item("component.button").is_some());
        assert!(hall.item("audio.sentinel-hum").is_some());
        assert!(hall.selected_image_id().is_none());
        assert!(hall.selected_icon().is_none());
        assert!(hall.selected_component().is_none());
        assert!(hall.selected_audio().is_none());
    }

    #[test]
    fn category_filter_favorites_and_selection_work() {
        let mut hall = ExhibitState::new(&entries());
        hall.set_category(ExhibitCategory::Motion);
        assert_eq!(hall.visible_items().len(), 6);
        assert_eq!(hall.selected_id(), "motion.quick");
        assert_eq!(hall.motion.preset(), MotionPresetId::Quick);
        hall.select("motion.bouncy");
        assert_eq!(hall.motion.preset(), MotionPresetId::Bouncy);

        hall.set_category(ExhibitCategory::Image);
        assert_eq!(hall.visible_items().len(), 2);
        assert_eq!(hall.selected_image_id(), Some("textures/sample.png"));
        hall.toggle_favorite("image:textures/sample.png");
        hall.toggle_favorite("material.clear");
        hall.set_category(ExhibitCategory::Featured);
        assert_eq!(hall.visible_items().len(), 2);
        assert_eq!(hall.category_count(ExhibitCategory::Featured), 2);
        hall.set_category(ExhibitCategory::Model);
        assert_eq!(hall.visible_items().len(), 3);
        assert!(matches!(hall.selected_kind(), Some(ExhibitKind::Model(_))));
        hall.select_step(1);
        hall.select_step(-1);
        assert!(hall.selected_kind().is_some());
    }

    #[test]
    fn sync_preserves_selection_and_drops_removed_images() {
        let mut hall = ExhibitState::new(&entries());
        hall.select("image:images/icon.png");
        assert_eq!(hall.selected_image_id(), Some("images/icon.png"));
        hall.sync(&entries());
        assert_eq!(hall.selected_image_id(), Some("images/icon.png"));
        let fewer = vec![entry("textures/sample.png", "sample", 16, 16, "textures")];
        hall.sync(&fewer);
        assert_eq!(hall.category_count(ExhibitCategory::Image), 1);
        assert!(hall.selected_item().is_some());
        assert_ne!(hall.selected_id(), "image:images/icon.png");
    }

    #[test]
    fn motion_demo_trigger_scrub_loop_and_reduced_motion() {
        let mut demo = MotionDemo::with_preset(MotionPresetId::Snappy);
        assert_eq!(demo.preset(), MotionPresetId::Snappy);
        demo.update(0.1, false);
        let first = demo.value();
        assert!(first > 0.0 && first < 1.0);
        assert!(demo.progress() > 0.0);
        demo.set_scrub(0.5);
        let expected = demo.engine().sample(0.5);
        assert!((demo.value() - expected).abs() < 1e-6);
        assert_eq!(demo.progress(), 0.5);
        demo.update(0.1, false);
        assert!((demo.value() - expected).abs() < 1e-6, "scrub pauses live");
        demo.trigger();
        assert!(demo.scrub().is_none());
        assert_eq!(demo.value(), 0.0);
        assert_eq!(demo.engine().target(), 1.0);
        demo.set_loop(true);
        demo.set_speed(2.0);
        let mut reversed = false;
        for _ in 0..120 {
            let before = demo.engine().target();
            demo.update(0.016, false);
            if demo.engine().target() < before {
                reversed = true;
                break;
            }
        }
        assert!(reversed, "loop ping-pongs back to 0");
        demo.set_tuning(0.6, 0.9);
        assert_eq!(demo.tuning(), (0.6, 0.9));
        demo.reset_tuning();
        let spec = MotionPresetId::Snappy.spec();
        assert!((demo.tuning().0 - spec.response_s).abs() < 1e-6);
        assert!((demo.tuning().1 - spec.damping_fraction).abs() < 1e-6);
        let mut reduced = MotionDemo::with_preset(MotionPresetId::Bouncy);
        reduced.set_loop(true);
        reduced.update(0.016, true);
        assert_eq!(reduced.value(), 1.0);
        assert_eq!(reduced.engine().velocity(), 0.0);
    }

    #[test]
    fn icon_component_and_audio_exhibits_preview_and_audition() {
        let mut hall = ExhibitState::new(&entries());
        // Icon gallery: 12 original 24×24 icons with bounded primitives.
        hall.set_category(ExhibitCategory::Icon);
        assert_eq!(hall.visible_items().len(), 12);
        assert_eq!(hall.selected_id(), "icon.crystal");
        assert_eq!(hall.selected_icon(), Some(IconId::Crystal));
        for icon in IconId::ALL {
            assert!(hall.select(&format!("icon.{}", icon.id())));
            assert_eq!(hall.selected_icon(), Some(icon));
            let shapes = icon_shapes(icon);
            assert!(!shapes.is_empty(), "icon {} has no shapes", icon.id());
            for shape in shapes {
                match *shape {
                    IconShape::Line(x0, y0, x1, y1) => {
                        assert!((0.0..=24.0).contains(&x0) && (0.0..=24.0).contains(&y0));
                        assert!((0.0..=24.0).contains(&x1) && (0.0..=24.0).contains(&y1));
                    }
                    IconShape::Circle { cx, cy, r, .. } => {
                        assert!(
                            cx - r >= -0.01
                                && cx + r <= 24.01
                                && cy - r >= -0.01
                                && cy + r <= 24.01
                        );
                    }
                    IconShape::Rect { x, y, w, h, .. } => {
                        assert!(x >= 0.0 && y >= 0.0 && x + w <= 24.0 && y + h <= 24.0);
                    }
                    IconShape::Poly { points, .. } => {
                        assert!(points.len() >= 3);
                        for &(x, y) in points {
                            assert!((0.0..=24.0).contains(&x) && (0.0..=24.0).contains(&y));
                        }
                    }
                }
            }
        }
        let mut lab = IconLab::default();
        assert_eq!(lab.size, 48);
        lab.cycle_size(1);
        assert_eq!(lab.size, 64);
        lab.cycle_size(-2);
        assert_eq!(lab.size, 32);
        lab.adjust_stroke(0.4);
        assert!((lab.stroke_px - 2.2).abs() < 1e-5);
        lab.adjust_stroke(99.0);
        assert_eq!(lab.stroke_px, 3.0);
        assert!(!lab.filled);
        lab.toggle_filled();
        assert!(lab.filled);

        // Component hall: 8 families, 8 matrix states each.
        hall.set_category(ExhibitCategory::Component);
        assert_eq!(hall.visible_items().len(), 8);
        assert_eq!(hall.selected_id(), "component.button");
        assert_eq!(hall.selected_component(), Some(ComponentId::Button));
        assert_eq!(hall.component_state, ComponentState::Default);
        hall.cycle_component_state(1);
        assert_eq!(hall.component_state, ComponentState::Hover);
        assert!(hall.status.contains("悬停"), "{}", hall.status);
        hall.cycle_component_state(-1);
        assert_eq!(hall.component_state, ComponentState::Default);
        assert!(hall.select("component.toast"));
        assert_eq!(hall.selected_component(), Some(ComponentId::Toast));
        for component in ComponentId::ALL {
            assert!(!component.description_cn().is_empty());
        }

        // Audio gallery: waveform envelopes, trigger, loop, spatial, stop.
        hall.set_category(ExhibitCategory::Audio);
        assert_eq!(hall.visible_items().len(), 5);
        assert_eq!(hall.selected_id(), "audio.sentinel-hum");
        assert_eq!(hall.selected_audio(), Some(AudioClipId::SentinelHum));
        assert!(hall.audio_loop_enabled(), "hum loops by default");
        assert!(hall.audio_spatial_enabled());
        assert_eq!(
            hall.audio_peaks().len(),
            crate::slice_audio::WAVEFORM_BUCKETS
        );
        assert!(!hall.audio_playing());
        assert!(hall.audio_trigger());
        assert!(hall.audio_playing());
        assert_eq!(hall.audio_triggers(), 1);
        assert!(
            hall.audio_peak() > 0.5,
            "hum envelope peak={}",
            hall.audio_peak()
        );
        // Loop advances and wraps instead of stopping.
        for _ in 0..15 {
            hall.advance(0.1, false);
        }
        assert!(hall.audio_playing(), "looping hum keeps playing");
        assert!(hall.audio_progress() < 1.0);
        assert!(hall.audio_toggle_loop());
        assert!(!hall.audio_loop_enabled());
        assert!(hall.audio_stop());
        assert!(!hall.audio_playing());
        assert_eq!(hall.audio_progress(), 0.0);
        assert_eq!(hall.audio_peak(), 0.0);

        // Collect is a one-shot spatial sweep: finishes without looping.
        assert!(hall.select("audio.collect"));
        assert_eq!(hall.selected_audio(), Some(AudioClipId::Collect));
        assert!(!hall.audio_loop_enabled());
        assert!(hall.audio_spatial_enabled());
        assert_eq!(hall.audio_triggers(), 0);
        assert!(hall.audio_trigger());
        for _ in 0..6 {
            hall.advance(0.1, false);
        }
        assert!(!hall.audio_playing(), "one-shot finishes");
        assert!((hall.audio_progress() - 1.0).abs() < 1e-4);
        assert_eq!(hall.audio_peak(), 0.0);
        // Reduced motion stops looping playback too.
        assert!(hall.audio_toggle_loop());
        assert!(hall.audio_trigger());
        for _ in 0..4 {
            hall.advance(0.1, true);
        }
        assert!(!hall.audio_playing(), "reduced motion disables looping");
        assert!(hall.audio_toggle_spatial());
        assert!(!hall.audio_spatial_enabled());
        // Switching away resets audio audition state.
        assert!(hall.select("audio.win"));
        assert_eq!(hall.audio_triggers(), 0);
        assert!(!hall.audio_playing());
    }

    #[test]
    fn video_exhibits_sync_play_seek_and_loop() {
        let mut hall = ExhibitState::new(&entries());
        assert_eq!(hall.category_count(ExhibitCategory::Video), 0);
        hall.sync_videos(&[VideoExhibitInfo {
            id: "sentinel_scan".to_owned(),
            name: "sentinel_scan".to_owned(),
            width: 320,
            height: 180,
            frame_count: 24,
            fps: 12.0,
            duration_s: 2.0,
            codec: "mjpeg".to_owned(),
            container: "avi".to_owned(),
            looped: false,
        }]);
        assert_eq!(hall.category_count(ExhibitCategory::Video), 1);
        assert_eq!(hall.items().len(), 4 + 6 + 3 + 2 + 12 + 8 + 5 + 1);
        hall.set_category(ExhibitCategory::Video);
        assert_eq!(hall.visible_items().len(), 1);
        assert_eq!(hall.selected_id(), "video:sentinel_scan");
        assert_eq!(hall.selected_video_id(), Some("sentinel_scan"));
        assert!(
            !hall.video_loop_enabled(),
            "AVI clips do not loop by source"
        );
        assert!(!hall.video_playing());
        assert!(hall.video_trigger());
        assert!(hall.video_playing());
        hall.advance(0.05, false);
        assert!(hall.video_progress() > 0.0 && hall.video_progress() < 1.0);
        // One-shot playback stops at the end when looping is disabled.
        for _ in 0..30 {
            hall.advance(0.1, false);
        }
        assert!(!hall.video_playing());
        assert!((hall.video_progress() - 1.0).abs() < 1e-4);
        assert!(hall.video_seek(0.25));
        assert!((hall.video_progress() - 0.25).abs() < 1e-4);
        // Enabling loop wraps progress and keeps playing.
        assert!(hall.video_toggle_loop());
        assert!(hall.video_loop_enabled());
        assert!(hall.video_trigger());
        for _ in 0..25 {
            hall.advance(0.1, false);
        }
        assert!(hall.video_playing());
        assert!(hall.video_progress() < 1.0);
        // Pause keeps the current progress; reduced motion stops at the end.
        assert!(hall.video_toggle_play());
        assert!(!hall.video_playing());
        assert!(hall.video_trigger());
        for _ in 0..25 {
            hall.advance(0.1, true);
        }
        assert!(!hall.video_playing());
        // Removing the source drops the exhibit and resets playback state.
        hall.sync_videos(&[]);
        assert_eq!(hall.category_count(ExhibitCategory::Video), 0);
        assert!(hall.selected_video_id().is_none());
        assert!(!hall.video_playing());
        let _ = hall.video_stop();
    }

    #[test]
    fn cycling_model_stage_advances_catalog() {
        let mut hall = ExhibitState::new(&entries());
        hall.select("model.sentinels");
        hall.cycle_model_stage();
        assert_eq!(hall.selected_id(), "model.orbit");
        hall.cycle_model_stage();
        assert_eq!(hall.selected_id(), "model.duo");
        hall.cycle_model_stage();
        assert_eq!(hall.selected_id(), "model.sentinels");
    }
}
