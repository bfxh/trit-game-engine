//! 统一命令表 —— 命令面板、菜单栏、右键菜单、悬停快捷键提示、快捷键一览 全部从这一张表来。
//! 加一条命令 = 在 `Cmd` 加一个变体 + `spec()` 填一行 + `run()` 接一个分支，四处同时生效。

use crate::anim::Interp;
use crate::anim_ui::Act;
use crate::app::{EditorApp, LayoutPreset, Workspace};
use eframe::egui::{
    self, Align, Align2, Color32, Context, CornerRadius, FontId, Frame, Key, Layout, Margin,
    Modifiers, Pos2, RichText, Sense, Stroke, Ui,
};
use ui_kit::theme::Theme;
use ui_kit::widgets as w;

/// 第 40 轮：winit 0.30 / egui-winit 0.31 在 Windows 上「Shift+方向键」那一帧会把修饰状态刷回 NONE，
/// 导致 `Shift+←/→` 被当成裸方向键微移。这里直接问系统 Shift 是否按着，保证跳 0.5 s 稳定生效。
#[cfg(target_os = "windows")]
fn shift_held_os() -> bool {
    #[link(name = "user32")]
    extern "system" {
        fn GetAsyncKeyState(v_key: i32) -> i16;
    }
    unsafe { (GetAsyncKeyState(0x10) & 0x8000u16 as i16) != 0 }
}
#[cfg(not(target_os = "windows"))]
fn shift_held_os() -> bool {
    false
}

// ───────────────────────────── 命令枚举 ─────────────────────────────

#[derive(Clone, Copy, PartialEq)]
pub enum Cmd {
    // 文件
    FileSave,
    FileSaveAs,
    FileOpen,
    FileLoadDemo,
    FileExport,
    FileQuit,
    // 编辑
    EditUndo,
    EditRedo,
    EditPalette,
    EditPlugins,
    // 视图
    ViewZen,
    ViewDiag,
    ViewHelp,
    ViewCycleTheme,
    ViewReduceMotion,
    ViewCollapseLeft,
    ViewCollapseRight,
    ViewToggleBottom,
    Layout(LayoutPreset),
    // 构建
    Build,
    BuildAndRun,
    // 工作区
    Ws(Workspace),
    // 场景
    SceneRun,
    SceneReload,
    SceneStop,
    SceneFocus,
    Tool(usize),
    ToggleAdvanced,
    // 特效
    VfxPlayPause,
    VfxRewind,
    VfxToggleLoop,
    VfxResetParams,
    // 动画
    AnimPlayPause,
    AnimRewind,
    AnimAddKey,
    AnimDelSel,
    AnimSnap,
    AnimSpeed(f32),
    AnimTrim,
    AnimAlignAll,
    AnimFixLoop,
    AnimClearWarps,
    AnimSetIn,
    AnimSetOut,
    AnimClearRange,
    AnimInterp(Interp),
    AnimToggleLoop,
    AnimToggleThumbs,
    AnimToggleOnion,
    AnimToggleTrail,
    AnimToggleSnap,
    AnimTogglePlaybackLoop,
    AnimZoomIn,
    AnimZoomOut,
    AnimZoomFit,
    AnimCurve,
    AnimPinCurve,
    AnimSeqLeft,
    AnimSeqRight,
    // 第九轮：3D 舞台镜头
    AnimCamPersp,
    AnimCamFront,
    AnimCamSide,
    AnimCamTop,
    AnimCamBack,
    AnimCamSpin,
    // 第十轮：骨架模板切换（人形剑士 / 四臂魔像 / 突击坦克）
    RigHumanoid,
    RigFourArm,
    RigVehicle,
    // 第十一轮：自定义骨架（复制当前骨架为自定义 / 导入 glTF / 加骨 / 删选中骨）
    RigCustom,
    RigImportGltf,
    RigExportGltf,
    RigAddBone,
    RigDelBone,
    // 体检修复（只出现在体检抽屉里，不进菜单 / 命令面板）
    FixFov,
    FixLight,
    FixHp,
    FixVfxBudget,
    FixVfxLifetime,
    FixVfxBrightness,
    FixVfxPositive,
    // 帮助
    HelpAbout,
    /// 把当前运行的程序复制到桌面「引擎编辑器.exe」（第 31 轮）
    HelpUpdateDesktop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Menu {
    File,
    Edit,
    View,
    Scene,
    Vfx,
    Anim,
    Build,
    Plugins,
    Help,
}

impl Menu {
    // 第 70 轮：顶栏菜单只列全局 6 项；场景 / 特效 / 动画 由顶部工作区切换器承担，
    // 菜单枚举仍保留对应项供命令面板 / 快捷键定位（不再在顶栏重复出现）。
    pub fn label(self) -> &'static str {
        match self {
            Menu::File => "文件",
            Menu::Edit => "编辑",
            Menu::View => "视图",
            Menu::Scene => "场景",
            Menu::Vfx => "特效",
            Menu::Anim => "动画",
            Menu::Build => "构建",
            Menu::Plugins => "插件",
            Menu::Help => "帮助",
        }
    }
}

/// 插件清单 `[[commands]] kind = "builtin"` 可以引用的内建命令 id 表（`cmd` 字段写左边的字符串）。
/// 只收「无参数、点一下就能跑」的命令；`Cmd::Layout(..)` / `AnimSpeed(..)` 这类带参数的没有稳定 id。
pub fn by_id(id: &str) -> Option<Cmd> {
    use Cmd::*;
    Some(match id.trim() {
        "file.save" => FileSave,
        "file.save_as" => FileSaveAs,
        "file.open" => FileOpen,
        "file.load_demo" => FileLoadDemo,
        "file.export" => FileExport,
        "file.quit" => FileQuit,
        "edit.undo" => EditUndo,
        "edit.redo" => EditRedo,
        "edit.palette" => EditPalette,
        "edit.plugins" => EditPlugins,
        "view.zen" => ViewZen,
        "view.diag" => ViewDiag,
        "view.help" => ViewHelp,
        "view.cycle_theme" => ViewCycleTheme,
        "view.reduce_motion" => ViewReduceMotion,
        "view.collapse_left" => ViewCollapseLeft,
        "view.collapse_right" => ViewCollapseRight,
        "view.toggle_bottom" => ViewToggleBottom,
        "build" => Build,
        "build_and_run" => BuildAndRun,
        "ws.scene" => Ws(Workspace::Scene),
        "ws.vfx" => Ws(Workspace::Vfx),
        "ws.anim" => Ws(Workspace::Anim),
        "scene.run" => SceneRun,
        "scene.reload" => SceneReload,
        "scene.stop" => SceneStop,
        "scene.focus" => SceneFocus,
        "scene.toggle_advanced" => ToggleAdvanced,
        "vfx.play_pause" => VfxPlayPause,
        "vfx.rewind" => VfxRewind,
        "vfx.toggle_loop" => VfxToggleLoop,
        "vfx.reset_params" => VfxResetParams,
        "anim.play_pause" => AnimPlayPause,
        "anim.rewind" => AnimRewind,
        "anim.add_key" => AnimAddKey,
        "anim.del_sel" => AnimDelSel,
        "anim.snap" => AnimSnap,
        "anim.trim" => AnimTrim,
        "anim.toggle_loop" => AnimToggleLoop,
        "anim.toggle_thumbs" => AnimToggleThumbs,
        "anim.toggle_onion" => AnimToggleOnion,
        "anim.toggle_trail" => AnimToggleTrail,
        "anim.curve" => AnimCurve,
        "anim.zoom_in" => AnimZoomIn,
        "anim.zoom_out" => AnimZoomOut,
        "anim.zoom_fit" => AnimZoomFit,
        "rig.humanoid" => RigHumanoid,
        "rig.four_arm" => RigFourArm,
        "rig.vehicle" => RigVehicle,
        "rig.custom" => RigCustom,
        "rig.import_gltf" => RigImportGltf,
        "rig.export_gltf" => RigExportGltf,
        "help.about" => HelpAbout,
        "help.update_desktop" => HelpUpdateDesktop,
        _ => return None,
    })
}

pub struct Spec {
    pub menu: Menu,
    pub group: &'static str,
    pub title: &'static str,
    pub key: &'static str,
    pub keywords: &'static str,
    /// 是否出现在顶部菜单栏的下拉里（命令面板 / 快捷键一览不受此限）
    pub in_menu: bool,
}

/// 全部命令（不含体检修复），顺序 = 命令面板 / 快捷键一览的展示顺序。
pub const ALL: &[Cmd] = &[
    // 工作区
    Cmd::Ws(Workspace::Scene),
    Cmd::Ws(Workspace::Vfx),
    Cmd::Ws(Workspace::Anim),
    // 编辑
    Cmd::EditPalette,
    Cmd::EditPlugins,
    Cmd::EditUndo,
    Cmd::EditRedo,
    // 视图
    Cmd::ViewZen,
    Cmd::ViewDiag,
    Cmd::ViewHelp,
    Cmd::ViewCycleTheme,
    Cmd::ViewReduceMotion,
    Cmd::ViewCollapseLeft,
    Cmd::ViewCollapseRight,
    Cmd::ViewToggleBottom,
    Cmd::Layout(LayoutPreset::Default),
    Cmd::Layout(LayoutPreset::Level),
    Cmd::Layout(LayoutPreset::Animation),
    Cmd::Layout(LayoutPreset::Debug),
    Cmd::Layout(LayoutPreset::Zen),
    // 文件
    Cmd::FileSave,
    Cmd::FileSaveAs,
    Cmd::FileOpen,
    Cmd::FileLoadDemo,
    Cmd::FileExport,
    Cmd::FileQuit,
    // 场景
    Cmd::SceneRun,
    Cmd::SceneReload,
    Cmd::SceneStop,
    Cmd::Tool(0),
    Cmd::Tool(1),
    Cmd::Tool(2),
    Cmd::Tool(3),
    Cmd::SceneFocus,
    Cmd::ToggleAdvanced,
    // 特效
    Cmd::VfxPlayPause,
    Cmd::VfxRewind,
    Cmd::VfxToggleLoop,
    Cmd::VfxResetParams,
    // 动画
    Cmd::AnimPlayPause,
    Cmd::AnimRewind,
    Cmd::AnimAddKey,
    Cmd::AnimDelSel,
    Cmd::AnimSnap,
    Cmd::AnimSetIn,
    Cmd::AnimSetOut,
    Cmd::AnimClearRange,
    Cmd::AnimTrim,
    Cmd::AnimSpeed(0.5),
    Cmd::AnimSpeed(0.75),
    Cmd::AnimSpeed(1.25),
    Cmd::AnimSpeed(1.5),
    Cmd::AnimSpeed(2.0),
    Cmd::AnimClearWarps,
    Cmd::AnimInterp(Interp::Step),
    Cmd::AnimInterp(Interp::Linear),
    Cmd::AnimInterp(Interp::Smooth),
    Cmd::AnimAlignAll,
    Cmd::AnimFixLoop,
    Cmd::AnimToggleLoop,
    Cmd::AnimToggleThumbs,
    Cmd::AnimToggleOnion,
    Cmd::AnimToggleTrail,
    Cmd::AnimToggleSnap,
    Cmd::AnimTogglePlaybackLoop,
    Cmd::AnimZoomIn,
    Cmd::AnimZoomOut,
    Cmd::AnimZoomFit,
    Cmd::AnimCurve,
    Cmd::AnimPinCurve,
    Cmd::AnimSeqLeft,
    Cmd::AnimSeqRight,
    Cmd::AnimCamPersp,
    Cmd::AnimCamFront,
    Cmd::AnimCamSide,
    Cmd::AnimCamTop,
    Cmd::AnimCamBack,
    Cmd::AnimCamSpin,
    Cmd::RigHumanoid,
    Cmd::RigFourArm,
    Cmd::RigVehicle,
    Cmd::RigCustom,
    Cmd::RigImportGltf,
    Cmd::RigExportGltf,
    Cmd::RigAddBone,
    Cmd::RigDelBone,
    // 构建
    Cmd::Build,
    Cmd::BuildAndRun,
    // 帮助
    Cmd::HelpAbout,
    Cmd::HelpUpdateDesktop,
];

/// 体检「一键修」命令：只从体检抽屉里发。
pub const FIXES: &[Cmd] = &[
    Cmd::FixFov,
    Cmd::FixLight,
    Cmd::FixHp,
    Cmd::FixVfxBudget,
    Cmd::FixVfxLifetime,
    Cmd::FixVfxBrightness,
    Cmd::FixVfxPositive,
];

pub fn spec(c: Cmd) -> Spec {
    use Cmd::*;
    let s = |menu, group, title, key, keywords, in_menu| Spec {
        menu,
        group,
        title,
        key,
        keywords,
        in_menu,
    };
    match c {
        FileSave => s(Menu::File, "文件", "保存工程（场景 + 特效 + 动画键帧）", "Ctrl+S", "save baocun gongcheng", true),
        FileSaveAs => s(Menu::File, "文件", "另存为…（存到新文件，之后 Ctrl+S 跟着走）", "Ctrl+Shift+S", "save as lingcunwei lingcun gongcheng xinwenjian", true),
        FileOpen => s(Menu::File, "文件", "打开工程（重新读当前工程文件）", "Ctrl+O", "open load dakai jiazai gongcheng", true),
        FileLoadDemo => s(Menu::File, "文件", "载入示例工程（重置为内置演示数据）", "", "demo example sample reset load shili jiaocheng gongcheng chongzhi zhongzhi", true),
        FileExport => s(Menu::File, "文件", "导出当前资源（动作 / 特效 / 场景）", "Ctrl+E", "export daochu", true),
        FileQuit => s(Menu::File, "文件", "退出编辑器", "Ctrl+Q", "quit exit tuichu", true),
        EditUndo => s(Menu::Edit, "编辑", "撤销", "Ctrl+Z", "undo chexiao", true),
        EditRedo => s(Menu::Edit, "编辑", "重做", "Ctrl+Shift+Z", "redo chongzuo", true),
        EditPalette => s(Menu::Edit, "编辑", "打开命令面板", "Ctrl+K", "palette command mingling", true),
        EditPlugins => s(Menu::Edit, "编辑", "插件管理器…（启用 / 停用 / 重新扫描）", "", "plugin chajian guanliqi zhuce ceshi kuozhan", true),
        ViewZen => s(Menu::View, "视图", "专注模式（隐藏全部面板）", "Tab", "zen focus zhuanzhu", true),
        ViewDiag => s(Menu::View, "视图", "打开 / 关闭体检面板", "Ctrl+Shift+D", "diag tijian check", true),
        ViewHelp => s(Menu::View, "视图", "快捷键一览", "F1 / ?", "help shortcut kuaijie", true),
        ViewCycleTheme => s(Menu::View, "视图", "切换界面主题（暖铜 → 高对比 → 色弱）", "Ctrl+Shift+T", "theme zhuti nuantong gaoduibi seuruo", false),
        ViewReduceMotion => s(Menu::View, "视图", "减少动效（过渡时长归零）", "", "motion dongxiao reduce", true),
        ViewCollapseLeft => s(Menu::View, "视图", "折叠 / 展开左栏（动画区）", "[", "collapse left zuolan", true),
        ViewCollapseRight => s(Menu::View, "视图", "折叠 / 展开右栏（动画区）", "]", "collapse right youlan", true),
        ViewToggleBottom => s(Menu::View, "视图", "折叠 / 展开场景底部面板", "Ctrl+`", "bottom dibu panel", true),
        Layout(p) => s(Menu::View, "视图", p.title(), "", "layout buju yushe", false),
        Build => s(Menu::Build, "构建", "构建项目", "Ctrl+Shift+B", "build goujian", true),
        BuildAndRun => s(Menu::Build, "构建", "构建并运行", "", "build run yunxing", true),
        Ws(Workspace::Scene) => s(Menu::View, "工作区", "切换到「场景」工作区", "Ctrl+1", "workspace scene changjing", false),
        Ws(Workspace::Vfx) => s(Menu::View, "工作区", "切换到「特效」工作区", "Ctrl+2", "workspace vfx texiao", false),
        Ws(Workspace::Anim) => s(Menu::View, "工作区", "切换到「动画」工作区", "Ctrl+3", "workspace anim donghua", false),
        SceneRun => s(Menu::Scene, "场景", "运行场景", "F5", "run yunxing play", true),
        SceneReload => s(Menu::Scene, "场景", "重载场景（重写临时场景 + 重启游戏进程）", "", "reload chongzai", true),
        SceneStop => s(Menu::Scene, "场景", "停止运行", "", "stop tingzhi", true),
        SceneFocus => s(Menu::Scene, "场景", "聚焦选中实体", "F", "focus jujiao frame", true),
        Tool(0) => s(Menu::Scene, "场景", "选择工具", "Q", "tool select xuanze", true),
        Tool(1) => s(Menu::Scene, "场景", "移动工具", "W", "tool move yidong", true),
        Tool(2) => s(Menu::Scene, "场景", "旋转工具", "E", "tool rotate xuanzhuan", true),
        Tool(_) => s(Menu::Scene, "场景", "缩放工具", "R", "tool scale suofang", true),
        ToggleAdvanced => s(Menu::Scene, "场景", "切换高级参数（检视器）", "", "advanced gaoji canshu", true),
        VfxPlayPause => s(Menu::Vfx, "特效", "播放 / 暂停特效预览", "Space", "vfx play pause bofang zanting", true),
        VfxRewind => s(Menu::Vfx, "特效", "从头播放特效", "", "vfx rewind chongtou", true),
        VfxToggleLoop => s(Menu::Vfx, "特效", "循环预览特效", "", "vfx loop xunhuan", true),
        VfxResetParams => s(Menu::Vfx, "特效", "重置特效参数为默认值", "", "vfx reset chongzhi moren", true),
        AnimPlayPause => s(Menu::Anim, "动画", "播放 / 暂停", "Space", "play pause bofang zanting", true),
        AnimRewind => s(Menu::Anim, "动画", "回到开头（第 0 帧）", "Home", "rewind home kaitou", true),
        AnimAddKey => s(Menu::Anim, "动画", "打关键帧：在播放头给当前通道打帧", "K", "key add dajianzhen dafang", true),
        AnimDelSel => s(Menu::Anim, "动画", "删除选中的关键帧", "Del", "delete shanchu", true),
        AnimSnap => s(Menu::Anim, "动画", "卡帧：亚帧关键帧吸回整帧", "", "snap kazhen", true),
        AnimSpeed(f) => s(
            Menu::Anim,
            "动画",
            match f {
                0.5 => "无损变速 0.5×（慢放）",
                0.75 => "无损变速 0.75×",
                1.25 => "无损变速 1.25×",
                1.5 => "无损变速 1.5×",
                _ => "无损变速 2×（快放）",
            },
            "",
            "speed biansu wusun",
            false,
        ),
        AnimTrim => s(Menu::Anim, "动画", "裁剪到入点~出点（剪口补帧保姿势）", "", "trim caijian", true),
        AnimAlignAll => s(Menu::Anim, "动画", "对齐全部剪辑衔接（动作一致性）", "", "align duiqi xianjie", true),
        AnimFixLoop => s(Menu::Anim, "动画", "修复循环接缝（首尾姿势对齐）", "", "loop seam xiufu xunhuan", true),
        AnimClearWarps => s(Menu::Anim, "动画", "清除当前动作的全部变速段", "", "clear warps qingchu", true),
        AnimSetIn => s(Menu::Anim, "动画", "入点 = 当前帧", "", "in point rudian", false),
        AnimSetOut => s(Menu::Anim, "动画", "出点 = 当前帧", "", "out point chudian", false),
        AnimClearRange => s(Menu::Anim, "动画", "清除区间", "", "clear range qujian", false),
        AnimInterp(Interp::Step) => s(Menu::Anim, "动画", "选中关键帧缓动：阶梯 Step", "", "interp easing huanong jieti", false),
        AnimInterp(Interp::Linear) => s(Menu::Anim, "动画", "选中关键帧缓动：线性 Linear", "", "interp easing huanong xianxing", false),
        AnimInterp(Interp::Smooth) => s(Menu::Anim, "动画", "选中关键帧缓动：平滑 Smooth", "", "interp easing huanong pinghua", false),
        AnimToggleLoop => s(Menu::Anim, "动画", "循环动作（影响一致性检查的「循环接缝」）", "", "loop dongzuo xunhuan", true),
        AnimToggleThumbs => s(Menu::Anim, "动画", "缩略图带 开 / 关", "", "thumbs suolvetu", true),
        AnimToggleOnion => s(Menu::Anim, "动画", "洋葱皮 开 / 关", "", "onion yangcongpi", true),
        AnimToggleTrail => s(Menu::Anim, "动画", "运动轨迹 开 / 关", "", "trail guiji", false),
        AnimToggleSnap => s(Menu::Anim, "动画", "关键帧吸附整帧 开 / 关", "", "snap xifu", false),
        AnimTogglePlaybackLoop => s(Menu::Anim, "动画", "循环预览 开 / 关", "", "loop preview yulan", false),
        AnimZoomIn => s(Menu::View, "视图", "时间轴放大（以播放头为中心）", "Ctrl+=", "zoom in fangda shijianzhou", true),
        AnimZoomOut => s(Menu::View, "视图", "时间轴缩小", "Ctrl+-", "zoom out suoxiao shijianzhou", true),
        AnimZoomFit => s(Menu::View, "视图", "时间轴适应全片（回到 1.0×）", "Ctrl+0", "zoom fit shiying quangpian", true),
        AnimCurve => s(Menu::View, "视图", "曲线编辑器 开 / 关（动画时间轴）", "", "curve quxian bianjiqi easing huanong", true),
        AnimPinCurve => s(Menu::View, "视图", "曲线带：固定 / 取消固定当前通道（多通道叠加对比）", "", "curve pin fuding diejia duibi duotongdao", true),
        AnimSeqLeft => s(Menu::Edit, "编辑", "剪辑序列：选中段左移一位", "Alt+←", "seq xulie left zuoyi yidong paixu", true),
        AnimSeqRight => s(Menu::Edit, "编辑", "剪辑序列：选中段右移一位", "Alt+→", "seq xulie right youyi yidong paixu", true),
        AnimCamPersp => s(Menu::View, "视图", "3D 镜头：透视 3/4（默认视角，等同双击舞台）", "", "cam camera 3d jingtou toushi persp reset fuyuan", true),
        AnimCamFront => s(Menu::View, "视图", "3D 镜头：正面", "", "cam camera 3d jingtou zhengmian front", true),
        AnimCamSide => s(Menu::View, "视图", "3D 镜头：侧面", "", "cam camera 3d jingtou cemian side", true),
        AnimCamTop => s(Menu::View, "视图", "3D 镜头：俯视", "", "cam camera 3d jingtou fushi top", true),
        AnimCamBack => s(Menu::View, "视图", "3D 镜头：背面", "", "cam camera 3d jingtou beimian back", true),
        AnimCamSpin => s(Menu::View, "视图", "3D 镜头：转台自动环绕 开 / 关", "", "cam camera 3d jingtou zhuantai huanrao spin orbit", true),
        RigHumanoid => s(Menu::View, "视图", "骨架：切换为人形剑士（25 通道 · 20 根骨）", "", "rig skeleton gujia renti humanoid jianshi jiaose", true),
        RigFourArm => s(Menu::View, "视图", "骨架：切换为四臂魔像（32 通道 · 28 根骨 · 多肢体）", "", "rig skeleton gujia fourarm si bi mo xiang duo zhi ti", true),
        RigVehicle => s(Menu::View, "视图", "骨架：切换为突击坦克（16 通道 · 9 根骨 · 载具 / 车轮自转）", "", "rig skeleton gujia tank vehicle zaiju tanke chelun", true),
        RigCustom => s(Menu::View, "视图", "骨架：复制当前骨架为自定义（之后能在右侧改骨 / 加骨 / 删骨）", "", "rig skeleton gujia custom zidingyi bianji gaigu jiagu", true),
        RigImportGltf => s(Menu::View, "视图", "骨架：导入 glTF / GLB 骨架…", "", "rig skeleton gujia import gltf glb daoru waibu", true),
        RigExportGltf => s(Menu::View, "视图", "骨架：导出 glTF 骨架…（当前骨架按静止姿势写成 .gltf）", "", "rig skeleton gujia export gltf daochu daochu baocun daochu gegu", true),
        RigAddBone => s(Menu::View, "视图", "骨架：给选中骨加一根子骨（自动配一个摆角通道）", "", "rig skeleton gujia add bone jiagu zigujia tiaojia", true),
        RigDelBone => s(Menu::View, "视图", "骨架：删掉选中骨（连带移除它独占的通道）", "", "rig skeleton gujia delete remove bone shangu", true),
        FixFov => s(Menu::Scene, "体检", "修复：摄像机视野夹回 40°–100°", "", "fix fov", false),
        FixLight => s(Menu::Scene, "体检", "修复：主光强度夹回 0.5–4.0", "", "fix light", false),
        FixHp => s(Menu::Scene, "体检", "修复：敌人生命值拉回 10", "", "fix hp", false),
        FixVfxBudget => s(Menu::Vfx, "体检", "修复：压低数量让发射预算 ≤ 12000 粒/秒", "", "fix vfx budget", false),
        FixVfxLifetime => s(Menu::Vfx, "体检", "修复：生命周期夹回 0.05–3.0 s", "", "fix vfx lifetime", false),
        FixVfxBrightness => s(Menu::Vfx, "体检", "修复：亮度夹回 0.05–2.0", "", "fix vfx brightness", false),
        FixVfxPositive => s(Menu::Vfx, "体检", "修复：半径 / 尺寸 / 发射率 回到正值", "", "fix vfx positive", false),
        HelpAbout => s(Menu::Help, "帮助", "关于编辑器", "", "about guanyu", true),
        HelpUpdateDesktop => s(
            Menu::Help,
            "帮助",
            "把当前版本更新到桌面（引擎编辑器.exe）",
            "",
            "desktop zhuomian gengxin exe daochu",
            true,
        ),
    }
}

impl LayoutPreset {
    pub fn title(self) -> &'static str {
        match self {
            LayoutPreset::Default => "布局：默认",
            LayoutPreset::Level => "布局：关卡设计",
            LayoutPreset::Animation => "布局：动画",
            LayoutPreset::Debug => "布局：调试",
            LayoutPreset::Zen => "布局：纯视口",
        }
    }
}

/// 悬停提示统一格式：`播放 / 暂停（Space）`；没快捷键就只有标题。
pub fn tip(c: Cmd) -> String {
    let s = spec(c);
    if s.key.is_empty() {
        format!("{}", s.title)
    } else {
        format!("{}（{}）", s.title, s.key)
    }
}

/// 菜单项前面的勾：只给「开关 / 互斥选项」用。
pub fn checked(app: &EditorApp, c: Cmd) -> Option<bool> {
    use Cmd::*;
    match c {
        Layout(p) => Some(app.layout == p),
        Ws(ws) => Some(app.workspace == ws),
        ViewZen => Some(app.zen),
        ViewDiag => Some(app.diag_open),
        ViewReduceMotion => Some(app.reduce_motion),
        ViewCollapseLeft => Some(app.anim_left_collapsed),
        ViewCollapseRight => Some(app.anim_right_collapsed),
        ViewToggleBottom => Some(app.scene.bottom_open),
        ToggleAdvanced => Some(app.scene.advanced),
        VfxToggleLoop => Some(app.vfx.looping),
        AnimToggleLoop => Some(app.anim.clip().looped),
        AnimToggleThumbs => Some(app.anim.show_thumbs),
        AnimToggleOnion => Some(app.anim.onion),
        AnimToggleTrail => Some(app.anim.trail),
        AnimToggleSnap => Some(app.anim.snap),
        AnimTogglePlaybackLoop => Some(app.anim.looping),
        AnimCurve => Some(app.anim.show_curve),
        AnimPinCurve => app.anim.active_channel.map(|c| app.anim.curve_pins[c]),
        AnimCamPersp => Some(!app.anim.cam_spin && app.anim.cam.same_dir(&crate::anim::CAM_DEFAULT)),
        AnimCamFront => Some(!app.anim.cam_spin && app.anim.cam.same_dir(&crate::anim::CAM_FRONT)),
        AnimCamSide => Some(!app.anim.cam_spin && app.anim.cam.same_dir(&crate::anim::CAM_SIDE)),
        AnimCamTop => Some(!app.anim.cam_spin && app.anim.cam.same_dir(&crate::anim::CAM_TOP)),
        AnimCamBack => Some(!app.anim.cam_spin && app.anim.cam.same_dir(&crate::anim::CAM_BACK)),
        AnimCamSpin => Some(app.anim.cam_spin),
        RigHumanoid => Some(app.anim.rig == crate::skeleton::RigId::Humanoid),
        RigFourArm => Some(app.anim.rig == crate::skeleton::RigId::FourArm),
        RigVehicle => Some(app.anim.rig == crate::skeleton::RigId::Vehicle),
        RigCustom => Some(app.anim.is_custom()),
        RigImportGltf => None,
        RigExportGltf => None,
        RigAddBone | RigDelBone => None,
        _ => None,
    }
}

// ───────────────────────────── 执行 ─────────────────────────────

/// 「▶ 运行 / 构建并运行」：拉起独立游戏进程 trit-window.exe（UI 进程 ≠ 游戏进程）。
fn start_game(app: &mut EditorApp) {
    if let Some(g) = app.game.as_mut() {
        if g.alive() {
            let pid = g.pid;
            app.running = true;
            app.toast(format!("游戏进程已在运行（PID {}）· 点 ■ 停止 先关掉", pid));
            return;
        }
    }
    // 内核场景：先把当前工作副本（含未保存编辑）doc.save 到 PIE 临时 .scene，游戏按它启动。
    let scene = app.kernel.as_mut().and_then(|k| match k.write_pie_scene() {
        Ok(p) => Some(p),
        Err(e) => {
            k.error = Some(format!("运行前保存场景失败：{e}"));
            None
        }
    });
    match crate::game::GameProc::spawn_with_scene(scene.as_deref()) {
        Ok(g) => {
            let pid = g.pid;
            let msg = match &scene {
                Some(_p) => format!("已启动游戏窗口（PID {}）· 当前场景（含未保存编辑）已生效 · 编辑器不渲染游戏画面", pid),
                None => format!(
                    "已启动游戏窗口（PID {}）· 独立窗口运行，编辑器不渲染游戏画面",
                    pid
                ),
            };
            app.game = Some(g);
            app.running = true;
            app.toast(msg);
        }
        Err(e) => {
            app.game = None;
            app.running = false;
            app.toast(format!("运行失败：{}", e));
        }
    }
}

pub fn run(app: &mut EditorApp, c: Cmd) {
    use Cmd::*;
    match c {
        FileSave => {
            if app.workspace == Workspace::Scene && app.kernel.is_some() {
                if let Some(k) = app.kernel.as_mut() {
                    k.save_project();
                    let msg = k
                        .error
                        .clone()
                        .map(|e| format!("保存失败：{}", e))
                        .unwrap_or_else(|| k.status.clone());
                    app.toast(msg);
                }
                return;
            }
            match crate::persist::save_project(app) {
            Ok((path, bytes)) => {
                let kb = (bytes as f32 / 1024.0).max(0.1);
                app.toast(format!(
                    "已保存 → {}（{:.1} KB · 场景/特效/动画）",
                    path.display(),
                    kb
                ));
            }
            Err(e) => app.toast(format!("保存失败：{}", e)),
            }
        }
        FileSaveAs => {
            // 场景工作区 + 内核会话：在内核场景弹窗里「另存为 .scene」（不是原型工程 toml）
            if app.workspace == Workspace::Scene && app.kernel.is_some() {
                if let Some(k) = app.kernel.as_mut() {
                    k.begin_save_as();
                }
                return;
            }
            crate::dialog::open_save_as(app);
        }
        // 打开 / 载入示例 / 退出：有未保存改动先弹确认框，不脏就直接做
        FileOpen => {
            // 场景工作区 + 内核会话：在内核场景弹窗里打开其它 .scene（不是重新读工程 toml）
            if app.workspace == Workspace::Scene && app.kernel.is_some() {
                if let Some(k) = app.kernel.as_mut() {
                    k.begin_open_other();
                }
                return;
            }
            crate::dialog::request(app, crate::dialog::PendingAction::Open);
        }
        FileLoadDemo => crate::dialog::request(app, crate::dialog::PendingAction::LoadDemo),
        FileExport => match app.workspace {
            Workspace::Scene => app.toast("已导出 关卡_01.scene"),
            Workspace::Vfx => app.toast("已导出 fire.effect"),
            Workspace::Anim => {
                let n = app.anim.clip().name;
                app.toast(format!("已导出 {}.anim", n));
            }
        },
        FileQuit => crate::dialog::request(app, crate::dialog::PendingAction::Quit),
        EditUndo => {
            if app.workspace == Workspace::Scene && app.kernel.is_some() {
                if let Some(k) = app.kernel.as_mut() {
                    k.undo();
                    let msg = k
                        .error
                        .clone()
                        .unwrap_or_else(|| k.status.clone());
                    app.toast(msg);
                }
                return;
            }
            if app.workspace == Workspace::Vfx {
                let m = app.vfx.undo();
                app.toast(m);
                return;
            }
            if app.workspace == Workspace::Anim {
                app.apply_anim_act(Act::Undo);
            } else {
                app.toast("撤销栈在「动画」工作区（切过去按 Ctrl+Z 试试）");
            }
        }
        EditRedo => {
            if app.workspace == Workspace::Scene && app.kernel.is_some() {
                if let Some(k) = app.kernel.as_mut() {
                    k.redo();
                    let msg = k
                        .error
                        .clone()
                        .unwrap_or_else(|| k.status.clone());
                    app.toast(msg);
                }
                return;
            }
            if app.workspace == Workspace::Vfx {
                let m = app.vfx.redo();
                app.toast(m);
                return;
            }
            if app.workspace == Workspace::Anim {
                app.apply_anim_act(Act::Redo);
            } else {
                app.toast("重做栈在「动画」工作区（切过去按 Ctrl+Shift+Z）");
            }
        }
        EditPalette => crate::command::open(app),
        EditPlugins => {
            app.plugins.open = !app.plugins.open;
        }
        ViewZen => app.toggle_zen(),
        ViewDiag => app.diag_open = !app.diag_open,
        ViewHelp => {
            app.help_open = !app.help_open;
            if app.help_open {
                // 第 61 轮：打开就聚焦搜索框并清空上次查询
                app.help_search.clear();
                app.help_focus = true;
            }
        }
        ViewCycleTheme => {
            app.theme_variant = app.theme_variant.next();
            let label = app.theme_variant.label();
            app.toast(format!(
                "界面主题：{}（{}）",
                label,
                match label {
                    "高对比" => "暖黑底更暗、文字和描边更亮",
                    "色弱" => "通道五色换成 Okabe-Ito 调色板",
                    _ => "暖中性底 + 铜橙强调；轴色仍 X 红 / Y 绿 / Z 蓝",
                }
            ));
        }
        ViewReduceMotion => {
            app.reduce_motion = !app.reduce_motion;
            app.toast(if app.reduce_motion {
                "已开启减少动效：过渡时长归零"
            } else {
                "已关闭减少动效：恢复 90 / 140 / 200 ms 三档过渡"
            });
        }
        ViewCollapseLeft => {
            if app.workspace == Workspace::Anim {
                app.anim_left_collapsed = !app.anim_left_collapsed;
            } else {
                app.toast("左栏折叠在「动画」工作区（Ctrl+3 切过去试试）");
            }
        }
        ViewCollapseRight => {
            if app.workspace == Workspace::Anim {
                app.anim_right_collapsed = !app.anim_right_collapsed;
            } else {
                app.toast("右栏折叠在「动画」工作区（Ctrl+3 切过去试试）");
            }
        }
        ViewToggleBottom => {
            app.scene.bottom_open = !app.scene.bottom_open;
            app.toast(if app.scene.bottom_open {
                "底部面板：展开"
            } else {
                "底部面板：收起（Ctrl+` 再打开）"
            });
        }
        Layout(p) => {
            app.layout = p;
            app.apply_preset(p);
        }
        Build => {
            app.run_build();
        }
        BuildAndRun => {
            // 先真的构建（trit-assets 管线全过才拉起游戏进程）
            if app.run_build() {
                start_game(app);
            }
        }
        Ws(ws) => {
            app.workspace = ws;
            app.toast(match ws {
                Workspace::Scene => "已切换到「场景」工作区",
                Workspace::Vfx => "已切换到「特效」工作区",
                Workspace::Anim => "已切换到「动画」工作区",
            });
        }
        SceneRun => {
            app.workspace = Workspace::Scene;
            start_game(app);
        }
        SceneReload => {
            // ↻ 重载：停掉旧进程 → 重新把当前内核工作副本（含未保存编辑）写成临时场景 → 重新拉起
            app.workspace = Workspace::Scene;
            let was_running = app.running;
            if let Some(mut g) = app.game.take() {
                g.stop();
            }
            app.running = false;
            let scene = app.kernel.as_mut().and_then(|k| match k.write_pie_scene() {
                Ok(p) => Some(p),
                Err(e) => {
                    k.error = Some(format!("运行前保存场景失败：{e}"));
                    None
                }
            });
            match crate::game::GameProc::spawn_with_scene(scene.as_deref()) {
                Ok(g) => {
                    let pid = g.pid;
                    app.game = Some(g);
                    app.running = true;
                    let msg = match &scene {
                        Some(_p) => format!(
                            "↻ 已重载：游戏窗口已重启（PID {pid} · {}）", if was_running { "旧进程已停" } else { "之前没在运行" }
                        ),
                        None => format!(
                            "↻ 已重载：游戏窗口已重启（PID {pid}）· 使用游戏自带场景"
                        ),
                    };
                    app.toast(msg);
                }
                Err(e) => {
                    app.game = None;
                    app.running = false;
                    app.toast(format!("重载失败：{e}"));
                }
            }
        }
        SceneStop => {
            if let Some(mut g) = app.game.take() {
                g.stop();
            }
            app.running = false;
            app.toast("已停止游戏进程 · 编辑器回到编辑态");
        }
        SceneFocus => {
            if app.kernel.is_some() {
                if let Some(k) = app.kernel.as_mut() {
                    k.focus_selected();
                    let msg = k.error.clone().unwrap_or_else(|| k.status.clone());
                    app.toast(msg);
                }
                return;
            }
            let name = app
                .scene
                .entities
                .get(app.scene.selected)
                .map(|e| e.name)
                .unwrap_or("场景");
            app.toast(format!("已聚焦：{}", name));
        }
        Tool(t) => {
            app.workspace = Workspace::Scene;
            app.scene.tool = t;
        }
        ToggleAdvanced => {
            app.scene.advanced = !app.scene.advanced;
            app.vfx.basic = !app.scene.advanced;
            app.toast(if app.scene.advanced {
                "已显示高级参数"
            } else {
                "已隐藏高级参数"
            });
        }
        VfxPlayPause => {
            app.workspace = Workspace::Vfx;
            app.vfx.playing = !app.vfx.playing;
        }
        VfxRewind => {
            app.workspace = Workspace::Vfx;
            app.vfx.time = 0.0;
            app.vfx.playing = true;
        }
        VfxToggleLoop => {
            app.vfx.looping = !app.vfx.looping;
            let on = app.vfx.looping;
            app.toast(if on { "特效预览：循环" } else { "特效预览：播完停住" });
        }
        VfxResetParams => {
            app.vfx.reset_params();
            app.toast("已把发射器 / 粒子 / 材质参数重置为默认值");
        }
        AnimPlayPause => {
            app.workspace = Workspace::Anim;
            app.apply_anim_act(Act::PlayPause);
        }
        AnimRewind => {
            app.workspace = Workspace::Anim;
            app.apply_anim_act(Act::Rewind);
        }
        AnimAddKey => {
            app.workspace = Workspace::Anim;
            app.apply_anim_act(Act::AddKey);
        }
        AnimDelSel => {
            app.workspace = Workspace::Anim;
            app.apply_anim_act(Act::DelSel);
        }
        AnimSnap => {
            app.workspace = Workspace::Anim;
            app.apply_anim_act(Act::Snap);
        }
        AnimSpeed(f) => {
            app.workspace = Workspace::Anim;
            app.apply_anim_act(Act::Speed(f));
        }
        AnimTrim => {
            app.workspace = Workspace::Anim;
            app.apply_anim_act(Act::Trim);
        }
        AnimAlignAll => {
            app.workspace = Workspace::Anim;
            app.apply_anim_act(Act::AlignAll);
        }
        AnimFixLoop => {
            app.workspace = Workspace::Anim;
            app.apply_anim_act(Act::FixLoop);
        }
        AnimClearWarps => {
            app.workspace = Workspace::Anim;
            app.apply_anim_act(Act::ClearWarps);
        }
        AnimSetIn => {
            app.workspace = Workspace::Anim;
            app.apply_anim_act(Act::SetIn);
        }
        AnimSetOut => {
            app.workspace = Workspace::Anim;
            app.apply_anim_act(Act::SetOut);
        }
        AnimClearRange => {
            app.workspace = Workspace::Anim;
            app.apply_anim_act(Act::ClearRange);
        }
        AnimInterp(it) => {
            app.workspace = Workspace::Anim;
            app.apply_anim_act(Act::SetInterpSelected(it));
        }
        AnimToggleLoop => {
            app.workspace = Workspace::Anim;
            app.apply_anim_act(Act::ToggleLoop);
        }
        AnimToggleThumbs => {
            app.workspace = Workspace::Anim;
            app.apply_anim_act(Act::ToggleThumbs);
        }
        AnimToggleOnion => {
            app.workspace = Workspace::Anim;
            app.apply_anim_act(Act::ToggleOnion);
        }
        AnimToggleTrail => {
            app.workspace = Workspace::Anim;
            app.apply_anim_act(Act::ToggleTrail);
        }
        AnimToggleSnap => {
            app.workspace = Workspace::Anim;
            app.apply_anim_act(Act::ToggleSnap);
        }
        AnimTogglePlaybackLoop => {
            app.workspace = Workspace::Anim;
            app.apply_anim_act(Act::TogglePlaybackLoop);
        }
        AnimZoomIn => {
            app.workspace = Workspace::Anim;
            app.apply_anim_act(Act::ZoomIn);
        }
        AnimZoomOut => {
            app.workspace = Workspace::Anim;
            app.apply_anim_act(Act::ZoomOut);
        }
        AnimZoomFit => {
            app.workspace = Workspace::Anim;
            app.apply_anim_act(Act::ZoomFit);
        }
        AnimCurve => {
            app.workspace = Workspace::Anim;
            app.apply_anim_act(Act::ToggleCurve);
        }
        AnimPinCurve => {
            app.workspace = Workspace::Anim;
            if let Some(ch) = app.anim.active_channel {
                app.apply_anim_act(Act::PinCurve(ch));
            }
        }
        AnimSeqLeft => {
            app.workspace = Workspace::Anim;
            if let Some(i) = app.anim.seq_sel {
                app.apply_anim_act(Act::MoveSeqBy(i, -1));
            }
        }
        AnimSeqRight => {
            app.workspace = Workspace::Anim;
            if let Some(i) = app.anim.seq_sel {
                app.apply_anim_act(Act::MoveSeqBy(i, 1));
            }
        }
        AnimCamPersp => {
            app.workspace = Workspace::Anim;
            app.anim.cam = crate::anim::CAM_DEFAULT;
            app.anim.cam_spin = false;
        }
        AnimCamFront => {
            app.workspace = Workspace::Anim;
            app.anim.cam = crate::anim::CAM_FRONT;
            app.anim.cam_spin = false;
        }
        AnimCamSide => {
            app.workspace = Workspace::Anim;
            app.anim.cam = crate::anim::CAM_SIDE;
            app.anim.cam_spin = false;
        }
        AnimCamTop => {
            app.workspace = Workspace::Anim;
            app.anim.cam = crate::anim::CAM_TOP;
            app.anim.cam_spin = false;
        }
        AnimCamBack => {
            app.workspace = Workspace::Anim;
            app.anim.cam = crate::anim::CAM_BACK;
            app.anim.cam_spin = false;
        }
        AnimCamSpin => {
            app.workspace = Workspace::Anim;
            app.anim.cam_spin = !app.anim.cam_spin;
            let on = app.anim.cam_spin;
            app.toast(if on {
                "3D 镜头：转台环绕 开（预览时镜头绕着人偶匀速转）"
            } else {
                "3D 镜头：转台环绕 关"
            });
        }
        RigHumanoid | RigFourArm | RigVehicle => {
            let rig = match c {
                RigFourArm => crate::skeleton::RigId::FourArm,
                RigVehicle => crate::skeleton::RigId::Vehicle,
                _ => crate::skeleton::RigId::Humanoid,
            };
            app.workspace = Workspace::Anim;
            let m = app.anim.switch_rig(rig);
            if !m.is_empty() {
                app.toast(m);
            }
        }
        RigCustom => {
            app.workspace = Workspace::Anim;
            let m = app.anim.switch_to_custom();
            if !m.is_empty() {
                app.toast(m);
            }
        }
        RigImportGltf => {
            app.workspace = Workspace::Anim;
            crate::dialog::open_import(app);
        }
        RigExportGltf => {
            app.workspace = Workspace::Anim;
            crate::dialog::open_export(app);
        }
        RigAddBone => {
            app.workspace = Workspace::Anim;
            let m = match app.anim.active_channel {
                Some(ch) => match app.anim.skeleton().bone_of_channel(ch) {
                    Some(b) => {
                        app.rig_tree_open = true;
                        app.anim.add_bone(b)
                    }
                    None => "先选中一根骨的通道（左侧骨骼树 / 时间轴都行），再加子骨".into(),
                },
                None => {
                    let b = app.anim.skeleton().bones.len().saturating_sub(1);
                    app.rig_tree_open = true;
                    app.anim.add_bone(b)
                }
            };
            app.toast(m);
        }
        RigDelBone => {
            app.workspace = Workspace::Anim;
            let sel = app.anim.active_channel.and_then(|ch| app.anim.skeleton().bone_of_channel(ch));
            let m = match sel {
                Some(b) => app.anim.remove_bone(b),
                None => "先选中一根骨的通道（左侧骨骼树点一下），再删骨".into(),
            };
            app.toast(m);
        }
        FixFov => {
            app.scene.fov = app.scene.fov.clamp(40.0, 100.0);
            let v = app.scene.fov;
            app.toast(format!("已修复：摄像机 FOV → {:.0}°", v));
        }
        FixLight => {
            app.scene.light_intensity = app.scene.light_intensity.clamp(0.5, 4.0);
            let v = app.scene.light_intensity;
            app.toast(format!("已修复：主光强度 → {:.2}", v));
        }
        FixHp => {
            if app.scene.hp <= 0.0 {
                app.scene.hp = 10.0;
            }
            app.toast("已修复：敌人生命值 → 10");
        }
        FixVfxBudget => {
            let rate = app.vfx.rate.max(1.0);
            let per = (12000.0 / rate).floor().max(1.0);
            if app.vfx.count > per {
                app.vfx.count = per;
            }
            let c = app.vfx.count;
            app.toast(format!("已修复：粒子数量 → {:.0}（预算内）", c));
        }
        FixVfxLifetime => {
            app.vfx.lifetime = app.vfx.lifetime.clamp(0.05, 3.0);
            let v = app.vfx.lifetime;
            app.toast(format!("已修复：生命周期 → {:.2} s", v));
        }
        FixVfxBrightness => {
            app.vfx.brightness = app.vfx.brightness.clamp(0.05, 2.0);
            let v = app.vfx.brightness;
            app.toast(format!("已修复：亮度 → {:.2}", v));
        }
        FixVfxPositive => {
            if app.vfx.radius <= 0.0 {
                app.vfx.radius = 0.35;
            }
            if app.vfx.size <= 0.0 {
                app.vfx.size = 0.12;
            }
            if app.vfx.rate <= 0.0 {
                app.vfx.rate = 60.0;
            }
            app.toast(format!(
                "已修复：半径 {:.2} · 尺寸 {:.2} · 发射率 {:.0}",
                app.vfx.radius, app.vfx.size, app.vfx.rate
            ));
        }
        HelpAbout => app.toast("引擎编辑器 · 场景 / 特效 / 动画"),
        HelpUpdateDesktop => match crate::app::update_desktop_exe() {
            Ok(m) => app.toast(m),
            Err(e) => app.toast(e),
        },
    }
}

/// 右键菜单 / 体检「去看」用的执行目标：静态命令 + 带下标的动态项。
#[derive(Clone, Copy)]
pub enum Exec {
    Cmd(Cmd),
    OpenClip(usize),
    AppendClip(usize),
    SelectEntity(usize),
    OpenEffect(usize),
    /// 右键通道行：固定 / 取消固定曲线带叠加
    PinCurve(usize),
    /// 右键剪辑序列块：把第 i 段左 / 右挪一位
    MoveSeqBy(usize, i8),
    /// 插件命令：(插件下标, 命令下标) —— 见 `plugins::run_command`。
    PluginCmd(usize, usize),
    // ── 特效工作区：组件拆分 / 合成时间线 ───────────────────────
    /// 在时间线上选中 (特效, 组件层)
    VfxLayerSelect(usize, usize),
    /// 第 72 轮：在时间线上选中第 i 个片段（整套特效片段不经过 select_layer）
    VfxClipSelect(usize),
    /// 第 72 轮：把选中的整套特效片段显式拆成 N 个独立图层片段
    VfxWholeExplode,
    /// 添加 (特效, 组件层) 到播放头
    VfxAddComponent(usize, usize),
    /// 添加 (特效, 组件层) 到 0.00 s
    VfxAddComponentAt0(usize, usize),
    /// 删除 (特效, 组件层) 在时间线上的全部片段
    VfxLayerDelete(usize, usize),
    /// 删除选中的组件片段
    VfxClipDelete,
    /// 在播放头分割选中的组件片段
    VfxClipSplit,
    /// 第 55 轮：在时间 t 秒切开第 i 段（右键「在此处切开」）
    VfxClipSplitAt(usize, f32),
    /// 第 55 轮：一刀切开播放头下的全部组件（Shift+S）
    VfxClipSplitAll,
    /// 复制选中的组件片段到播放头
    VfxClipDuplicate,
    /// 把选中的组件片段移到播放头
    VfxClipToPlayhead,
    /// 复制 N 份阵列：一排 / 纵列 / 环形
    VfxClipArrayRow,
    VfxClipArrayColumn,
    VfxClipArrayRing,
    /// 全选时间线片段（Ctrl+A）
    VfxClipSelectAll,
    /// 复制选中片段到剪贴板（Ctrl+C）
    VfxClipCopy,
    /// 把剪贴板片段粘到播放头（Ctrl+V）
    VfxClipPaste,
    /// 调整选中片段的层叠顺序：上移一层 / 下移一层 / 置顶 / 置底（Ctrl+] / Ctrl+[ 等）
    VfxClipOrder(crate::vfx::LayerOrder),
    /// 清除选中片段的淡入淡出（第 33 轮）
    VfxClipFadeClear,
    /// 把选中片段的速度归 1.00×（第 34 轮）
    VfxClipSpeedReset,
    /// 第 36 轮：倒放开关（对选中片段）
    VfxClipReverse,
    /// 第 36 轮：恢复原速 · 匀速 · 正向（对选中片段）
    VfxClipMotionReset,
    /// 第 40 轮：打组 / 取消打组 / 锁定解锁
    VfxClipGroup,
    VfxClipUngroup,
    VfxClipLock(bool),
    /// 清空时间线
    VfxClearTimeline,
    /// 分类栏：开始重命名第 i 个分类 / 删除第 i 个分类
    VfxCatRename(usize),
    VfxCatDelete(usize),
    /// 把组件 (特效, 层) 归入 / 移出第 i 个分类
    VfxCompCatToggle(usize, usize, usize),
    /// 把整套特效 k 归入 / 移出第 i 个分类
    VfxEffectCatToggle(usize, usize),
    /// 第 67 轮 · 内容拆分：只留左/右/上/下半（0/1/2/3）
    VfxContentCrop(u8),
    /// 第 67 轮 · 内容拆分：还原整张材质
    VfxContentRestore,
    /// 第 67 轮 · 只保留该组件层（隐藏同特效其他层）
    VfxClipOnly(usize, usize),
    /// 第 76 轮 · 恢复被隐藏 / 孤立的全部组件
    VfxShowAllComponents,
    /// 第 78 轮 · 换贴图：打开 PNG 选择弹窗 / 还原原贴图
    VfxTexPick,
    VfxTexRestore,
}

pub fn run_exec(app: &mut EditorApp, ex: Exec) {
    match ex {
        Exec::Cmd(c) => run(app, c),
        Exec::OpenClip(i) => {
            if i < app.anim.clips.len() {
                app.workspace = Workspace::Anim;
                app.anim.select_clip(i);
                let n = app.anim.clips[i].name;
                app.toast(format!("已打开动作：{}", n));
            }
        }
        Exec::AppendClip(i) => {
            if i < app.anim.clips.len() {
                app.workspace = Workspace::Anim;
                let m = app.anim.append_seq(i);
                app.toast(m);
            }
        }
        Exec::SelectEntity(i) => {
            if i < app.scene.entities.len() {
                app.workspace = Workspace::Scene;
                app.scene.selected = i;
                let n = app.scene.entities[i].name;
                app.toast(format!("已选中：{}", n));
            }
        }
        Exec::OpenEffect(i) => {
            if i < app.vfx.effects.len() {
                app.workspace = Workspace::Vfx;
                app.vfx.select(i);
                let n = app.vfx.effects[i].display_name(app.vfx.name_en);
                app.toast(format!("已打开特效：{}", n));
            }
        }
        Exec::PinCurve(ch) => {
            app.workspace = Workspace::Anim;
            app.apply_anim_act(Act::PinCurve(ch));
        }
        Exec::MoveSeqBy(i, d) => {
            app.workspace = Workspace::Anim;
            app.apply_anim_act(Act::MoveSeqBy(i, d));
        }
        Exec::PluginCmd(pi, ci) => crate::plugins::run_command(app, pi, ci),
        Exec::VfxLayerSelect(k, l) => {
            app.workspace = Workspace::Vfx;
            if let Some(msg) = app.vfx.select_layer(k, l) {
                app.toast(msg);
            }
        }
        Exec::VfxClipSelect(i) => {
            app.workspace = Workspace::Vfx;
            if i < app.vfx.clips.len() {
                let (name, s, e) = {
                    let c = &app.vfx.clips[i];
                    (c.layer_name(app.vfx.name_en), c.start, c.end())
                };
                app.vfx.select_only(i);
                let t = app.vfx.time;
                if t <= s + 0.05 || t >= e - 0.05 {
                    app.vfx.time = crate::vfx::snap_t((s + e) * 0.5);
                    app.toast(format!(
                        "已选中片段：{name} · 播放头移到 {:.2} s",
                        app.vfx.time
                    ));
                } else {
                    app.toast(format!("已选中片段：{name}"));
                }
            }
        }
        Exec::VfxWholeExplode => match app.vfx.explode_selected_whole() {
            Ok(msg) => app.toast(msg),
            Err(e) => app.toast(e),
        },
        Exec::VfxAddComponent(k, l) => {
            app.workspace = Workspace::Vfx;
            let at = app.vfx.time;
            let i = app.vfx.add_component(k, l, at);
            if let Some(c) = app.vfx.clips.get(i) {
                let msg = format!("已添加组件：{} @ {:.2} s", c.layer_name(app.vfx.name_en), c.start);
                app.toast(msg);
            }
        }
        Exec::VfxAddComponentAt0(k, l) => {
            app.workspace = Workspace::Vfx;
            let i = app.vfx.add_component(k, l, 0.0);
            if let Some(c) = app.vfx.clips.get(i) {
                let msg = format!("已添加组件：{} @ 0.00 s", c.layer_name(app.vfx.name_en));
                app.toast(msg);
            }
        }
        Exec::VfxLayerDelete(k, l) => {
            let n = app.vfx.delete_layer(k, l);
            if n > 0 {
                let nm = crate::paint::layer_def(k, l).map(|d| d.name).unwrap_or("组件");
                app.toast(format!("已删除整层「{nm}」· {n} 段"));
            }
        }
        Exec::VfxClipDelete => match app.vfx.delete_selected() {
            Ok(m) => app.toast(m),
            Err(e) => app.toast(e),
        },
        Exec::VfxClipSplit => match app.vfx.split_selected() {
            Ok(m) => app.toast(m),
            Err(e) => app.toast(e),
        },
        Exec::VfxClipSplitAt(i, t) => match app.vfx.split_clip_at(i, t) {
            Ok(m) => app.toast(m),
            Err(e) => app.toast(e),
        },
        Exec::VfxClipSplitAll => match app.vfx.split_all_at_playhead() {
            Ok(m) => app.toast(m),
            Err(e) => app.toast(e),
        },
        Exec::VfxClipDuplicate => match app.vfx.duplicate_selected() {
            Ok(m) => app.toast(m),
            Err(e) => app.toast(e),
        },
        Exec::VfxClipToPlayhead => match app.vfx.move_selected_to_playhead() {
            Ok(m) => app.toast(m),
            Err(e) => app.toast(e),
        },
        Exec::VfxClipArrayRow | Exec::VfxClipArrayColumn | Exec::VfxClipArrayRing => {
            let layout = match ex {
                Exec::VfxClipArrayRow => crate::vfx::ArrayLayout::Row,
                Exec::VfxClipArrayColumn => crate::vfx::ArrayLayout::Column,
                _ => crate::vfx::ArrayLayout::Ring,
            };
            let n = app.vfx.dup_count.round().clamp(1.0, 12.0) as usize;
            let stagger = if app.vfx.dup_stagger.is_finite() {
                app.vfx.dup_stagger.clamp(0.0, 2.0)
            } else {
                0.0
            };
            match app.vfx.duplicate_array(n, layout, stagger) {
                Ok(m) => app.toast(m),
                Err(e) => app.toast(e),
            }
        }
        Exec::VfxClipCopy => match app.vfx.copy_selected() {
            Ok(m) => app.toast(m),
            Err(e) => app.toast(e),
        },
        Exec::VfxClipPaste => match app.vfx.paste_clipboard() {
            Ok(m) => app.toast(m),
            Err(e) => app.toast(e),
        },
        Exec::VfxClipOrder(how) => match app.vfx.reorder_selected(how) {
            Ok(m) => app.toast(m),
            Err(e) => app.toast(e),
        },
        Exec::VfxClipFadeClear => match app.vfx.clear_selected_fades() {
            Ok(m) => app.toast(m),
            Err(e) => app.toast(e),
        },
        Exec::VfxClipSpeedReset => match app.vfx.reset_selected_speeds() {
            Ok(m) => app.toast(m),
            Err(e) => app.toast(e),
        },
        Exec::VfxClipReverse => {
            let cur = app
                .vfx
                .selected_clip
                .and_then(|i| app.vfx.clips.get(i))
                .map(|c| c.reverse)
                .unwrap_or(false);
            match app.vfx.set_selected_reverse(!cur) {
                Ok(m) => app.toast(m),
                Err(e) => app.toast(e),
            }
        }
        Exec::VfxClipMotionReset => match app.vfx.reset_selected_motion() {
            Ok(m) => app.toast(m),
            Err(e) => app.toast(e),
        },
        Exec::VfxClipGroup => match app.vfx.group_selected() {
            Ok(m) => app.toast(m),
            Err(e) => app.toast(e),
        },
        Exec::VfxClipUngroup => match app.vfx.ungroup_selected() {
            Ok(m) => app.toast(m),
            Err(e) => app.toast(e),
        },
        Exec::VfxClipLock(want) => match app.vfx.set_selected_locked(want) {
            Ok(m) => app.toast(m),
            Err(e) => app.toast(e),
        },
        Exec::VfxClipSelectAll => {
            let n = app.vfx.select_all();
            if n > 0 {
                app.toast(format!("已全选 {n} 个片段 · Delete 一起删 / 拖动一起移 / Ctrl+点 取消某一个"));
            }
        }
        Exec::VfxClearTimeline => {
            let n = app.vfx.clear_timeline();
            app.toast(format!("已清空时间线 · {} 个组件", n));
        }
        Exec::VfxCatRename(ci) => {
            if let Some(c) = app.vfx.categories.get(ci) {
                let buf = c.name.clone();
                app.vfx.cat_edit = Some(crate::vfx::CatEdit {
                    index: Some(ci),
                    buf,
                    fresh: true,
                });
            }
        }
        Exec::VfxCatDelete(ci) => match app.vfx.delete_category(ci) {
            Ok(m) => {
                let _ = app.vfx.save_categories();
                app.toast(m);
            }
            Err(e) => app.toast(e),
        },
        Exec::VfxCompCatToggle(ci, k, l) => match app.vfx.toggle_comp_cat(ci, k, l) {
            Ok(m) => {
                let _ = app.vfx.save_categories();
                app.toast(m);
            }
            Err(e) => app.toast(e),
        },
        Exec::VfxEffectCatToggle(ci, k) => match app.vfx.toggle_effect_cat(ci, k) {
            Ok(m) => {
                let _ = app.vfx.save_categories();
                app.toast(m);
            }
            Err(e) => app.toast(e),
        },
        Exec::VfxContentCrop(mode) => {
            let m = match mode {
                0 => crate::vfx::CropMode::KeepLeft,
                1 => crate::vfx::CropMode::KeepRight,
                2 => crate::vfx::CropMode::KeepTop,
                _ => crate::vfx::CropMode::KeepBottom,
            };
            match app.vfx.crop_selected_content(m) {
                Ok(msg) => app.toast(msg),
                Err(e) => app.toast(e),
            }
        }
        Exec::VfxContentRestore => match app.vfx.restore_selected_content() {
            Ok(msg) => app.toast(msg),
            Err(e) => app.toast(e),
        },
        Exec::VfxClipOnly(k, l) => {
            // 只保留该组件层：先把同特效其他层全部设为隐藏，再确保这一层显示
            let _ = app.vfx.isolate_layer_only(k, l);
            app.toast("只保留此组件 · 其他层已隐藏（点顶部「显示全部组件」或按 Esc 恢复）");
        }
        Exec::VfxShowAllComponents => {
            let had = app.vfx.clear_layer_view_filter();
            app.toast(if had {
                "已恢复显示全部组件"
            } else {
                "当前已是全部显示"
            });
        }
        Exec::VfxTexPick => {
            if let Err(e) = app.vfx.open_tex_dialog() {
                app.toast(e);
            }
        }
        Exec::VfxTexRestore => match app.vfx.restore_tex_override() {
            Ok(m) => app.toast(m),
            Err(e) => app.toast(e),
        },
    }
}

// ───────────────────────────── 右键菜单 ─────────────────────────────

#[derive(Clone)]
pub struct CtxItem {
    pub label: String,
    pub key: &'static str,
    pub exec: Exec,
    pub checked: bool,
}

impl CtxItem {
    pub fn new(label: impl Into<String>, exec: Exec) -> Self {
        Self {
            label: label.into(),
            key: "",
            exec,
            checked: false,
        }
    }
    pub fn key(mut self, k: &'static str) -> Self {
        self.key = k;
        self
    }
    pub fn checked(mut self, c: bool) -> Self {
        self.checked = c;
        self
    }
}

#[derive(Default)]
pub struct CtxMenu {
    pub open: bool,
    pub pos: Pos2,
    pub title: String,
    pub items: Vec<CtxItem>,
    /// 第 64 轮：菜单刚打开的这一帧不接收任何点击（右键松手不会立刻点到菜单项 / 被挡板当成点外面关掉）。
    pub fresh: bool,
}

impl CtxMenu {
    pub fn open_at(&mut self, pos: Pos2, title: impl Into<String>, items: Vec<CtxItem>) {
        self.open = true;
        self.fresh = true;
        self.pos = pos;
        self.title = title.into();
        self.items = items;
    }
    pub fn close(&mut self) {
        self.open = false;
        self.fresh = false;
        self.items.clear();
    }
}

/// 第 81 轮：按可用宽度估算截断文本（CJK 按字号宽、ASCII 按 0.56 字号宽），超出补「…」。
pub fn elide_text(s: &str, max_w: f32, size: f32) -> String {
    let mut w = 0.0f32;
    let mut out = String::new();
    for ch in s.chars() {
        let cw = if ch.is_ascii() { size * 0.56 } else { size };
        if w + cw > max_w - size {
            out.push('…');
            break;
        }
        w += cw;
        out.push(ch);
    }
    out
}

/// 画右键菜单（玻璃浮层 · 白名单）：自绘的，不依赖 egui 自带弹层，键盘门禁由 `handle_keys` 统一管。
pub fn show_ctx(app: &mut EditorApp, ctx: &Context, theme: &Theme) {
    if !app.ctx_menu.open {
        return;
    }
    let screen = ctx.screen_rect();
    let items = app.ctx_menu.items.clone();
    let title = app.ctx_menu.title.clone();
    // 打开当帧：右键刚松手，这帧的点击是「打开菜单」的那一下，不能当成选菜单项或点外面
    let fresh = app.ctx_menu.fresh;
    app.ctx_menu.fresh = false;
    let menu_w = 244.0f32.min((screen.width() - 16.0).max(160.0));
    let max_h = (screen.height() - 24.0).max(120.0);
    let est_h = (30.0 + items.len() as f32 * 28.0 + 8.0).min(max_h);
    let mut pos = app.ctx_menu.pos;
    pos.x = pos.x.min(screen.right() - menu_w - 8.0).max(screen.left() + 8.0);
    pos.y = pos.y.min(screen.bottom() - est_h - 8.0).max(screen.top() + 8.0);

    // 挡板：点外面 / 右键外面 → 关闭，同时吞掉这一下点击（不穿透到时间轴）
    let mut close = false;
    egui::Area::new(egui::Id::new("ctxmenu_backdrop"))
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let resp = ui.allocate_rect(screen, Sense::click());
            if !fresh && (resp.clicked() || resp.secondary_clicked()) {
                close = true;
            }
        });

    let mut exec: Option<Exec> = None;
    egui::Area::new(egui::Id::new("ctxmenu"))
        .order(egui::Order::Tooltip)
        .fixed_pos(pos)
        .show(ctx, |ui| {
            ui.set_width(menu_w);
            // 右键菜单用不透明深底：半透明玻璃浮层压在大列表 / 卡片文字上会透出底层内容，选项看不清
            Frame::new()
                .fill(theme.colors.bg_panel_top)
                .stroke(Stroke::new(
                    1.0_f32,
                    ui_kit::theme::Colors::alpha(Color32::WHITE, 30),
                ))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::symmetric(6, 6))
                .shadow(egui::epaint::Shadow {
                    offset: [0, 10],
                    blur: 28,
                    spread: 0,
                    color: Color32::from_rgba_unmultiplied(0, 0, 0, 150),
                })
                .show(ui, |ui| {
                    ui.set_width(menu_w - 12.0);
                    ui.horizontal(|ui| {
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(&title)
                                .size(11.0)
                                .color(theme.colors.text_3),
                        );
                    });
                    ui.add_space(2.0);
                    // 第 81 轮：右键菜单限高 + 可滚动，条目再多也不超出窗口
                    let list_h = (est_h - 38.0).max(40.0);
                    let mut scroll_clicked: Option<Exec> = None;
                    egui::ScrollArea::vertical()
                        .id_salt("ctxmenu_scroll")
                        .max_height(list_h)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                    for it in &items {
                        let (rect, resp) = ui.allocate_exact_size(
                            egui::vec2(ui.available_width(), 28.0),
                            Sense::click(),
                        );
                        if resp.hovered() {
                            ui.painter().rect_filled(
                                rect,
                                CornerRadius::same(6),
                                theme.colors.bg_hover,
                            );
                        }
                        if it.checked {
                            ui.painter().text(
                                egui::pos2(rect.left() + 12.0, rect.center().y),
                                Align2::LEFT_CENTER,
                                "√",
                                FontId::proportional(11.0),
                                theme.colors.accent,
                            );
                        }
                        // 超长菜单文字按可用宽度截断，避免横向溢出菜单框
                        let right_reserve = if it.key.is_empty() { 10.0 } else { 64.0 };
                        let max_w = (rect.width() - 28.0 - right_reserve).max(40.0);
                        let label = elide_text(&it.label, max_w, 12.0);
                        ui.painter().text(
                            egui::pos2(rect.left() + 28.0, rect.center().y),
                            Align2::LEFT_CENTER,
                            &label,
                            FontId::proportional(12.0),
                            theme.colors.text_1,
                        );
                        if !it.key.is_empty() {
                            ui.painter().text(
                                egui::pos2(rect.right() - 10.0, rect.center().y),
                                Align2::RIGHT_CENTER,
                                it.key,
                                FontId::monospace(11.0),
                                theme.colors.text_3,
                            );
                        }
                        if !fresh && resp.clicked() {
                            scroll_clicked = Some(it.exec);
                        }
                    }
                        });
                    if scroll_clicked.is_some() {
                        exec = scroll_clicked;
                    }
                });
        });

    if let Some(ex) = exec {
        app.ctx_menu.close();
        let was_vfx_copy = matches!(ex, Exec::VfxClipCopy);
        run_exec(app, ex);
        if was_vfx_copy {
            // 菜单复制后也往系统剪贴板写一句占位文本，保证接下来的 Ctrl+V 能收到 Event::Paste
            ctx.copy_text("特效片段已复制 · 把播放头放到目标时间按 Ctrl+V 粘贴".to_string());
        }
    } else if close {
        app.ctx_menu.close();
    }
}

// ───────────────────────────── 顶部菜单栏 ─────────────────────────────

/// 把「文件 / 编辑 / 视图 / 场景 / 特效 / 动画 / 构建 / 帮助」接到统一命令表上（以前的占位菜单）。
pub fn menu_bar(app: &mut EditorApp, ui: &mut Ui, theme: &Theme) {
    // 第 70 轮：顶部菜单栏只保留全局菜单；场景/特效/动画命令继续留在 ⌘K 命令面板与快捷键里，
    // 不再和右侧「场景 | 特效 | 动画」工作区切换重复出现两套同名入口。
    const BAR_MENUS: [Menu; 6] = [
        Menu::File,
        Menu::Edit,
        Menu::View,
        Menu::Build,
        Menu::Plugins,
        Menu::Help,
    ];
    for menu in BAR_MENUS {
        let label = menu.label();
        ui.menu_button(
            RichText::new(label).size(12.0).color(theme.colors.text_2),
            |ui| {
                ui.set_min_width(286.0);
                egui::Grid::new(("menu_grid", menu as u8))
                    .num_columns(2)
                    .spacing([16.0, 2.0])
                    .show(ui, |ui| {
                        for c in ALL.iter().copied().filter(|c| {
                            let s = spec(*c);
                            s.menu == menu && s.in_menu
                        }) {
                            let s = spec(c);
                            let chk = checked(app, c);
                            let title = match chk {
                                Some(true) => format!("√  {}", s.title),
                                Some(false) => format!("     {}", s.title),
                                None => format!("     {}", s.title),
                            };
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(title).size(12.0).color(theme.colors.text_1),
                                    )
                                    .frame(false),
                                )
                                .clicked()
                            {
                                ui.close_menu();
                                run(app, c);
                            }
                            ui.label(
                                RichText::new(s.key)
                                    .size(11.0)
                                    .color(theme.colors.text_3)
                                    .monospace(),
                            );
                            ui.end_row();
                        }
                    });
                match menu {
                    Menu::Scene => {
                        ui.separator();
                        if ui.button("    选中实体：玩家").clicked() {
                            ui.close_menu();
                            run_exec(app, Exec::SelectEntity(3));
                        }
                        if ui.button("    选中实体：摄像机").clicked() {
                            ui.close_menu();
                            run_exec(app, Exec::SelectEntity(4));
                        }
                        if ui.button("    选中实体：灯光 · 主光").clicked() {
                            ui.close_menu();
                            run_exec(app, Exec::SelectEntity(8));
                        }
                    }
                    Menu::Vfx => {
                        ui.separator();
                        let names: Vec<String> = app
                            .vfx
                            .effects
                            .iter()
                            .take(5)
                            .map(|e| e.display_name(app.vfx.name_en).to_string())
                            .collect();
                        for (i, name) in names.iter().enumerate() {
                            if ui.button(format!("    打开特效：{}", name)).clicked() {
                                ui.close_menu();
                                run_exec(app, Exec::OpenEffect(i));
                            }
                        }
                    }
                    Menu::Anim => {
                        ui.separator();
                        let cur = app.anim.cur;
                        let names: Vec<String> =
                            app.anim.clips.iter().map(|c| c.name.to_string()).collect();
                        for (i, name) in names.iter().enumerate() {
                            let mark = if i == cur { "√ " } else { "   " };
                            if ui.button(format!("    {}打开动作：{}", mark, name)).clicked() {
                                ui.close_menu();
                                run_exec(app, Exec::OpenClip(i));
                            }
                        }
                    }
                    Menu::Plugins => {
                        // 插件菜单：已启用插件贡献的命令 + 插件管理器 / 重新扫描
                        let cmds = app.plugins.enabled_command_list();
                        if cmds.is_empty() {
                            ui.label(
                                RichText::new("    没有已启用的插件命令")
                                    .size(11.0)
                                    .color(theme.colors.text_3),
                            );
                        }
                        let mut run_pc: Option<(usize, usize)> = None;
                        for (pi, ci, title, tip, pname) in &cmds {
                            let r = ui.button(format!("    {}  ·  {}", title, pname));
                            let r = if tip.is_empty() {
                                r.on_hover_text(format!("{} 的命令", pname))
                            } else {
                                r.on_hover_text(tip)
                            };
                            if r.clicked() {
                                run_pc = Some((*pi, *ci));
                            }
                        }
                        if let Some((pi, ci)) = run_pc {
                            ui.close_menu();
                            crate::plugins::run_command(app, pi, ci);
                        }
                        ui.separator();
                        if ui.button("    插件管理器…").clicked() {
                            ui.close_menu();
                            app.plugins.open = true;
                        }
                        if ui.button("    重新扫描插件").clicked() {
                            ui.close_menu();
                            crate::plugins::rescan(app);
                        }
                    }
                    _ => {}
                }
            },
        );
    }
}

// ───────────────────────────── 快捷键一览（F1 / ?）─────────────────────────────

// ───────────────────────────── 帮助面板数据（第 60 轮） ─────────────────────────────

/// 鼠标 / 单键 / 时间线操作（帮助面板左列）：(分组标题, [(操作, 键位 / 手法)])。
const HELP_MOUSE_COL1: &[(&str, &[(&str, &str)])] = &[
    (
        "视口",
        &[
            ("平移视角（场景 / 特效同一套，无边界）", "中键拖动 / 按住空格 + 左键拖"),
            ("旋转视角（自由旋转，不吸附）", "右键拖动"),
            ("推拉远近（宽范围）", "滚轮"),
            ("视角复位", "中键双击"),
            ("拖动选中的组件", "在特效本体上拖动（点空白不拖）"),
            ("缩放选中的组件", "拖右下角方块 / Ctrl + 滚轮"),
            ("旋转选中的组件", "拖顶部圆点 / Shift + 滚轮"),
            ("旋转 15° 吸附", "拖圆点时按住 Shift"),
            ("位置、大小、旋转复位", "特效本体上双击"),
            ("内容拆分（只留左 / 右 / 上 / 下半）", "右键点特效 / 右栏按钮"),
            ("还原整张材质", "右栏「还原整张」"),
            ("只保留某个组件层", "右键点特效 → 只保留此组件"),
        ],
    ),
    (
        "分层拆分",
        &[
            ("开分层（底部出层名条）", "按住 Alt"),
            ("悬停高亮某一层", "悬停层名 / 层体"),
            ("选中并孤立该层", "左键层名 / 层体"),
            ("隐藏 / 显示该层", "右键层名（滑过可批量）"),
            ("切开孤立层", "S"),
            ("退出分层", "Esc"),
        ],
    ),
    (
        "时间线鼠标",
        &[
            ("移动播放头", "拖刻度尺 / 按住空格 + 左键拖"),
            ("移动片段（吸附对齐）", "拖片段"),
            ("在任意位置切开", "双击片段上要切的位置"),
            ("裁剪片段", "拖片段左右边缘"),
            ("框选多个片段", "空白拖动 / Ctrl + 拖"),
            ("加选 / 减选", "Ctrl + 点击"),
            ("平移 / 缩放时间线", "滚轮 / Ctrl + 滚轮"),
            ("地面动效触发点", "拖绿色菱形"),
        ],
    ),
];

/// 鼠标 / 单键 / 时间线操作（帮助面板右列）。
const HELP_MOUSE_COL2: &[(&str, &[(&str, &str)])] = &[
    (
        "播放与循环",
        &[
            ("播放 / 暂停（按住拖动 = 平移 / 拖播放头）", "空格"),
            ("倒放 / 暂停 / 正放", "J / K / L"),
            ("逐帧（1/24 s）", ", / ."),
            ("循环入点 / 出点", "I / O"),
            ("播放头 ±0.5 s", "Shift + ← / →"),
        ],
    ),
    (
        "片段编辑快捷键",
        &[
            ("智能分割（选中段 / 单段）", "S（或直接双击片段）"),
            ("一刀切开播放头下全部", "Shift + S"),
            ("刀片模式（点哪切哪）", "B"),
            ("当前特效分层菜单", "X"),
            ("删除选中片段", "Del / Backspace"),
            ("微移片段 0.05 / 0.25 s", "← → / Ctrl + ← →"),
            ("复制 / 粘贴到播放头", "Ctrl + C / V"),
            ("上移 / 下移一层", "Ctrl + ] / ["),
            ("置顶 / 置底", "Ctrl+Shift + ] / ["),
            ("全选片段", "Ctrl + A"),
            ("时间线放大 / 缩小 / 适配", "Ctrl + = / - / 0"),
            ("聚焦搜索框", "Ctrl + F"),
        ],
    ),
];

/// 特效工作区全部右键菜单（帮助面板「右键菜单」页）：(菜单标题, 说明 / 菜单项)。
const HELP_CTX_GROUPS: &[(&str, &[&str])] = &[
    (
        "左栏 · 组件卡片",
        &[
            "左键：加到播放头（右键只开菜单，不会误加特效）",
            "右键：添加到播放头 · 添加到开头（0.00 s）· 归入 / 移出「自定义分类」",
        ],
    ),
    (
        "左栏 · 整套特效卡片",
        &[
            "左键：打开整套（时间线重建为它的全部分层）",
            "右键：选中组件（各层）· 删除选中组件 · 删除整层全部段 · 归入 / 移出「分类」· 清空时间线",
        ],
    ),
    (
        "左栏 · 分类标签",
        &[
            "右键：重命名「…」· 删除分类「…」",
            "点「＋」新建分类；右键卡片可把特效 / 组件归入分类",
        ],
    ),
    (
        "时间线 · 片段",
        &[
            "切分：双击片段上要切的位置 · 在此处切开（右键落点）· 在播放头分割 (S) · 一刀切开全部 (Shift+S)",
            "复制：复制一份到播放头 · 移到播放头 · 复制 / 粘贴 (Ctrl+C / V) · 阵列（一排 / 纵列 / 环形）",
            "整理：打组 / 取消打组 · 锁定 / 解锁 · 上移 / 下移 / 置顶 / 置底",
            "动效：清除淡入淡出 · 速度归 1× · 倒放 · 恢复原速 · 匀速 · 正向",
            "其它：选中此组件 · 删除 (Del) · 全选 (Ctrl+A) · 清空时间线",
        ],
    ),
    (
        "视口 · 分层层名条",
        &[
            "左键层名：选中并孤立 · 右键层名：隐藏 / 显示（按住右键滑过多层批量隐藏）",
            "选中层后底部按钮：「切开 (S)」·「隐藏」· 点空白：恢复显示全部",
        ],
    ),
];

/// 第 61 轮：帮助搜索关键词拆分（空白分隔、全小写，多个词须全部命中）。
fn help_query_tokens(q: &str) -> Vec<String> {
    // 键位组合里的「 + 」先收紧：`Ctrl + C` 与 `Ctrl+C` 拆成同一个词。
    q.replace(" + ", "+")
        .split_whitespace()
        .map(|s| s.to_lowercase())
        .collect()
}

/// 同义词：用户搜「切片」也应命中「切分 / 切开 / 分割」等写法。
fn help_synonyms(tok: &str) -> &'static [&'static str] {
    match tok {
        "切片" | "切开" | "切分" | "分割" => &["切分", "切开", "分割", "切片", "split"],
        "改键" | "键位" => &["快捷键", "键位"],
        _ => &[],
    }
}

/// 一条帮助文本是否命中的所有关键词：忽略大小写 / 空格（`Ctrl+C` 也能命中 `Ctrl + C`），并支持少量同义词。
fn help_matches(tokens: &[String], text: &str) -> bool {
    if tokens.is_empty() {
        return false;
    }
    let hay = text.to_lowercase();
    let hay_ns: String = hay.chars().filter(|c| !c.is_whitespace()).collect();
    tokens.iter().all(|t| {
        if hay.contains(t) {
            return true;
        }
        let tn: String = t.chars().filter(|c| !c.is_whitespace()).collect();
        if !tn.is_empty() && hay_ns.contains(&tn) {
            return true;
        }
        help_synonyms(t).iter().any(|a| hay.contains(a))
    })
}

pub fn show_help(app: &mut EditorApp, ctx: &Context, theme: &Theme) {
    if !app.help_open {
        return;
    }
    let screen = ctx.screen_rect();
    let tab = app.help_tab.min(2);
    let mut close = false;
    egui::Area::new(egui::Id::new("help_dim"))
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
                close = true;
            }
        });
    let wpx = 760.0f32.min(screen.width() - 40.0);
    egui::Area::new(egui::Id::new("help_panel"))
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
                    let search_active = !app.help_search.trim().is_empty();
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("快捷键与操作")
                                .size(13.0)
                                .strong()
                                .color(theme.colors.text_1),
                        );
                        ui.label(w::dim(
                            theme,
                            if search_active {
                                "跨三页搜索：菜单 / 鼠标单键 / 右键菜单"
                            } else {
                                match tab {
                                    0 => "菜单栏与命令面板（Ctrl+K）的全部命令",
                                    1 => "视口 / 分层 / 时间线 / 播放 / 片段编辑",
                                    _ => "在对应位置点右键 · 常用项有单键直达",
                                }
                            },
                        ));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            w::keycap(ui, theme, "esc");
                            ui.label(w::dim(
                                theme,
                                if search_active { "清空 / 关闭" } else { "关闭" },
                            ));
                        });
                    });
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        for (i, name) in ["菜单快捷键", "鼠标与单键", "右键菜单"].iter().enumerate() {
                            // 搜索中三页混排：页签不高亮；点任意页签 = 清空搜索并回到该页
                            if w::chip(ui, theme, name, !search_active && tab == i).clicked() {
                                app.help_tab = i;
                                app.help_search.clear();
                                app.help_focus = false;
                            }
                        }
                        // 第 61 轮：跨三页搜索框（打开面板自动聚焦）。
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.scope(|ui| {
                                ui.set_width(196.0);
                                let sr = w::search_edit(
                                    ui,
                                    theme,
                                    &mut app.help_search,
                                    "搜索操作 / 快捷键…",
                                );
                                if app.help_focus {
                                    sr.request_focus();
                                    app.help_focus = false;
                                }
                                sr.on_hover_text(
                                    "跨三页搜索 · 空格分关键词 · 忽略大小写 / 空格（Ctrl+C）· 同义词（切片）· Esc 清空",
                                );
                            });
                        });
                    });
                    ui.add_space(4.0);
                    ui.separator();
                    ui.add_space(2.0);
                    let hrow = |ui: &mut egui::Ui, label: &str, key: &str| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(label)
                                    .size(12.0)
                                    .color(theme.colors.text_2),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                w::keycap(ui, theme, key);
                            });
                        });
                    };
                    let max_h = (screen.height() * 0.60).max(200.0);
                    let query = app.help_search.clone();
                    let tokens = help_query_tokens(&query);
                    let mut jump: Option<usize> = None;
                    // 居中 Area 的首帧可用高度只有半屏，光 max_height 会被它按住；
                    // min_scrolled_height 把滚动视口直接钉到 max_h，两列高度也重新配平。
                    egui::ScrollArea::vertical()
                        .id_salt(("help_scroll", tab, !tokens.is_empty()))
                        .max_height(max_h)
                        .min_scrolled_height(max_h)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            if !tokens.is_empty() {
                                // 第 61 轮：跨三页搜索。菜单快捷键 / 鼠标与单键 / 右键菜单一起筛，
                                // 每段标题带「去这一页」；空格分关键词、忽略大小写和键位里的空格。
                                let menu_rows: Vec<(String, Spec)> = ALL
                                    .iter()
                                    .copied()
                                    .filter_map(|cmd| {
                                        let s = spec(cmd);
                                        if s.key.is_empty() {
                                            return None;
                                        }
                                        let hay = format!(
                                            "{} {} {} {} {}",
                                            s.menu.label(),
                                            s.group,
                                            s.title,
                                            s.key,
                                            s.keywords
                                        );
                                        if help_matches(&tokens, &hay) {
                                            Some((s.menu.label().to_string(), s))
                                        } else {
                                            None
                                        }
                                    })
                                    .collect();
                                let mut mouse_hits: Vec<(&str, Vec<(&str, &str)>)> = Vec::new();
                                for groups in [HELP_MOUSE_COL1, HELP_MOUSE_COL2] {
                                    for (g, rows) in groups.iter() {
                                        let gh = help_matches(&tokens, g);
                                        let m: Vec<(&str, &str)> = rows
                                            .iter()
                                            .copied()
                                            .filter(|(l, k)| {
                                                gh || help_matches(&tokens, &format!("{g} {l} {k}"))
                                            })
                                            .collect();
                                        if !m.is_empty() {
                                            mouse_hits.push((*g, m));
                                        }
                                    }
                                }
                                let mut ctx_hits: Vec<(&str, Vec<&str>)> = Vec::new();
                                for (g, lines) in HELP_CTX_GROUPS.iter() {
                                    let gh = help_matches(&tokens, g);
                                    let m: Vec<&str> = lines
                                        .iter()
                                        .copied()
                                        .filter(|l| gh || help_matches(&tokens, &format!("{g} {l}")))
                                        .collect();
                                    if !m.is_empty() {
                                        ctx_hits.push((*g, m));
                                    }
                                }
                                let n_menu = menu_rows.len();
                                let n_mouse: usize = mouse_hits.iter().map(|(_, r)| r.len()).sum();
                                let n_ctx: usize = ctx_hits.iter().map(|(_, l)| l.len()).sum();
                                let total = n_menu + n_mouse + n_ctx;
                                if total == 0 {
                                    ui.add_space(26.0);
                                    ui.vertical_centered(|ui| {
                                        ui.label(
                                            RichText::new(format!("没有找到「{}」", query.trim()))
                                                .size(13.0)
                                                .color(theme.colors.text_2),
                                        );
                                        ui.add_space(4.0);
                                        ui.label(w::dim(
                                            theme,
                                            "试试：中键 / 切片 / 锁定 / 右键 / Ctrl+S",
                                        ));
                                        ui.add_space(2.0);
                                        ui.label(w::dim(theme, "Esc 清空搜索，再按一次关闭面板"));
                                    });
                                } else {
                                    let section_header = |ui: &mut egui::Ui,
                                                              title: &str,
                                                              count: usize,
                                                              target: usize,
                                                              jump: &mut Option<usize>| {
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(format!("{title} · {count} 项"))
                                                    .size(11.5)
                                                    .strong()
                                                    .color(theme.colors.text_3),
                                            );
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    if w::chip(ui, theme, "去这一页", false)
                                                        .on_hover_text("清空搜索并打开该页签")
                                                        .clicked()
                                                    {
                                                        *jump = Some(target);
                                                    }
                                                },
                                            );
                                        });
                                        ui.add_space(2.0);
                                    };
                                    if n_menu > 0 {
                                        section_header(ui, "菜单快捷键", n_menu, 0, &mut jump);
                                        for (menu, s) in &menu_rows {
                                            hrow(ui, &format!("{menu} · {}", s.title), s.key);
                                        }
                                        ui.add_space(8.0);
                                    }
                                    if n_mouse > 0 {
                                        section_header(ui, "鼠标与单键", n_mouse, 1, &mut jump);
                                        for (g, rows) in &mouse_hits {
                                            ui.add_space(3.0);
                                            ui.label(
                                                RichText::new(*g)
                                                    .size(11.0)
                                                    .strong()
                                                    .color(theme.colors.text_3),
                                            );
                                            ui.add_space(1.0);
                                            for (label, key) in rows {
                                                hrow(ui, label, key);
                                            }
                                        }
                                        ui.add_space(8.0);
                                    }
                                    if n_ctx > 0 {
                                        section_header(ui, "右键菜单", n_ctx, 2, &mut jump);
                                        for (g, lines) in &ctx_hits {
                                            ui.add_space(3.0);
                                            ui.label(
                                                RichText::new(*g)
                                                    .size(11.5)
                                                    .strong()
                                                    .color(theme.colors.text_3),
                                            );
                                            ui.add_space(2.0);
                                            for line in lines {
                                                ui.horizontal(|ui| {
                                                    ui.label(
                                                        RichText::new("·")
                                                            .size(12.0)
                                                            .color(theme.colors.text_3),
                                                    );
                                                    ui.label(
                                                        RichText::new(*line)
                                                            .size(12.0)
                                                            .color(theme.colors.text_2),
                                                    );
                                                });
                                                ui.add_space(1.0);
                                            }
                                        }
                                        ui.add_space(6.0);
                                    }
                                    ui.add_space(2.0);
                                    ui.label(w::dim(theme, "Esc 清空搜索 · 再按一次关闭面板"));
                                }
                            } else {
                            match tab {
                                0 => {
                                    let cols: [[Menu; 4]; 2] = [
                                        [Menu::Edit, Menu::View, Menu::File, Menu::Help],
                                        [Menu::Scene, Menu::Anim, Menu::Vfx, Menu::Build],
                                    ];
                                    ui.columns(2, |c| {
                                        for (ci, menus) in cols.iter().enumerate() {
                                            for m in menus {
                                                let rows: Vec<Cmd> = ALL
                                                    .iter()
                                                    .copied()
                                                    .filter(|cmd| {
                                                        let s = spec(*cmd);
                                                        s.menu == *m && !s.key.is_empty()
                                                    })
                                                    .collect();
                                                if rows.is_empty() {
                                                    continue;
                                                }
                                                c[ci].add_space(4.0);
                                                c[ci].label(
                                                    RichText::new(m.label())
                                                        .size(11.0)
                                                        .strong()
                                                        .color(theme.colors.text_3),
                                                );
                                                c[ci].add_space(2.0);
                                                for cmd in rows {
                                                    let s = spec(cmd);
                                                    hrow(&mut c[ci], s.title, s.key);
                                                }
                                                c[ci].add_space(6.0);
                                            }
                                        }
                                        c[0].label(
                                            w::dim(
                                                theme,
                                                "左栏计数行右侧：排序（默认 → 名称 → 来源）；左栏固定为缩略图网格",
                                            ),
                                        );
                                        c[0].add_space(4.0);
                                        c[0].label(w::dim(
                                            theme,
                                            "鼠标、单键、右键菜单见上方另外两个页签",
                                        ));
                                    });
                                }
                                1 => {
                                    ui.columns(2, |c| {
                                        for (ci, groups) in
                                            [HELP_MOUSE_COL1, HELP_MOUSE_COL2].iter().enumerate()
                                        {
                                            for (title, rows) in groups.iter() {
                                                c[ci].add_space(4.0);
                                                c[ci].label(
                                                    RichText::new(*title)
                                                        .size(11.0)
                                                        .strong()
                                                        .color(theme.colors.text_3),
                                                );
                                                c[ci].add_space(2.0);
                                                for (label, key) in rows.iter() {
                                                    hrow(&mut c[ci], label, key);
                                                }
                                                c[ci].add_space(6.0);
                                            }
                                        }
                                    });
                                }
                                _ => {
                                    for (title, lines) in HELP_CTX_GROUPS {
                                        ui.add_space(5.0);
                                        ui.label(
                                            RichText::new(*title)
                                                .size(11.5)
                                                .strong()
                                                .color(theme.colors.text_3),
                                        );
                                        ui.add_space(2.0);
                                        for line in lines.iter() {
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new("·")
                                                        .size(12.0)
                                                        .color(theme.colors.text_3),
                                                );
                                                ui.label(
                                                    RichText::new(*line)
                                                        .size(12.0)
                                                        .color(theme.colors.text_2),
                                                );
                                            });
                                            ui.add_space(1.0);
                                        }
                                        ui.add_space(4.0);
                                    }
                                }
                            }
                            }
                        });
                    if let Some(j) = jump {
                        app.help_tab = j;
                        app.help_search.clear();
                        app.help_focus = false;
                    }
                },
            );
        });
    if close {
        app.help_open = false;
        app.help_search.clear();
        app.help_focus = false;
    }
}

// ───────────────────────────── 键盘：一处收口 ─────────────────────────────

/// 所有键盘入口（全局快捷键 + 弹层让路规则）只在这里判一次：
/// - egui 的 ComboBox / 菜单弹层开着（`any_popup_open`）：Esc 留给 egui 关弹层，别的单键全让路；
/// - 我们自己的浮层（命令面板 / 快捷键一览 / 体检抽屉 / 右键菜单）开着：Esc 逐层关，单键全让路；
/// - 正在输入框里打字（`wants_keyboard_input`）：单键全让路。
pub fn handle_keys(app: &mut EditorApp, ctx: &Context) {
    // 模态对话框开着（未保存确认 / 另存为）：Esc / Enter 由 dialog::show 自己消费，全局快捷键全让路
    if app.confirm.is_some() || app.save_as.is_some() || app.import_gltf.is_some() || app.export_gltf.is_some() {
        return;
    }
    // 内核场景弹窗开着（打开其它 .scene / 另存为 / 未保存确认）：Esc / Enter 由 KernelScene::dialogs 自己消费
    if app.kernel.as_ref().map(|k| k.dlg_open()).unwrap_or(false) {
        return;
    }
    let popup_open = ctx.memory(|m| m.any_popup_open());

    // Ctrl+K 永远最优先
    if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::K)) {
        if !app.help_open && !app.settings_open && !app.plugins.open {
            crate::command::toggle(app);
        }
    }

    // Esc：按「最上层先关」的顺序
    if !popup_open && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
        if app.settings_open {
            app.settings_open = false;
        } else if app.help_open {
            // 第 61 轮：搜索框有内容时 Esc 先清空搜索；空时再关面板
            if !app.help_search.is_empty() {
                app.help_search.clear();
                app.help_focus = true;
            } else {
                app.help_open = false;
            }
        } else if app.plugins.open {
            app.plugins.open = false;
        } else if app.ctx_menu.open {
            app.ctx_menu.close();
        } else if app.diag_open {
            app.diag_open = false;
        } else if app.workspace == Workspace::Vfx && !app.vfx.search.is_empty() {
            // 特效工作区：左栏搜索框有内容时，Esc 先清空搜索
            app.vfx.search.clear();
            app.vfx.focus_search = true;
        } else if app.workspace == Workspace::Vfx
            && (app.vfx.layer_mode
                || app.vfx.isolate_layer.is_some()
                || !app.vfx.hidden_layers.is_empty())
        {
            // 第 56 轮：主界面分层 Esc 退出 + 恢复显示全部组件
            app.vfx.layer_mode = false;
            app.vfx.clear_layer_view_filter();
            app.toast("已退出分层 · 显示全部组件");
        } else if app.workspace == Workspace::Vfx && app.vfx.blade {
            // 第 55 轮：刀片模式 Esc 退出
            app.vfx.blade = false;
            app.toast("已退出刀片模式");
        } else if app.workspace == Workspace::Scene && app.kernel.is_some() {
            // 场景工作区：Esc = 退出多选，只保留主选中
            if let Some(k) = app.kernel.as_mut() {
                k.escape_multi();
            }
        } else {
            app.palette.open = false;
        }
    }

    let typing = ctx.wants_keyboard_input();
    let modal = app.palette.open
        || app.help_open
        || app.settings_open
        || app.plugins.open
        || app.ctx_menu.open
        || app.diag_open;
    if popup_open || typing || modal {
        return;
    }

    // ── 带 Ctrl 的
    if ctx.input_mut(|i| {
        i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z)
            || i.consume_key(Modifiers::COMMAND, Key::Y)
    }) {
        run(app, Cmd::EditRedo);
    } else if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Z)) {
        run(app, Cmd::EditUndo);
    }
    if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::S)) {
        run(app, Cmd::FileSaveAs);
    }
    if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::S)) {
        run(app, Cmd::FileSave);
    }
    if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::O)) {
        run(app, Cmd::FileOpen);
    }
    if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::E)) {
        run(app, Cmd::FileExport);
    }
    if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Q)) {
        run(app, Cmd::FileQuit);
    }
    if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::T)) {
        run(app, Cmd::ViewCycleTheme);
    }
    if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::D)) {
        run(app, Cmd::ViewDiag);
    }
    if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::B)) {
        run(app, Cmd::Build);
    }
    if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::B)) {
        run(app, Cmd::ViewToggleBottom);
    }
    if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Num1)) {
        run(app, Cmd::Ws(Workspace::Scene));
    }
    if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Num2)) {
        run(app, Cmd::Ws(Workspace::Vfx));
    }
    if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Num3)) {
        run(app, Cmd::Ws(Workspace::Anim));
    }
    // 特效时间线：Ctrl+A 全选 · Ctrl+= / Ctrl+- / Ctrl+0 缩放（Ctrl+滚轮 也在时间线面板里）
    if app.workspace == Workspace::Vfx {
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F)) {
            // Ctrl+F：聚焦左栏搜索框（搜索框悬停提示里写了）
            app.vfx.focus_search = true;
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::A)) {
            run_exec(app, Exec::VfxClipSelectAll);
        }
        if ctx.input_mut(|i| {
            i.consume_key(Modifiers::COMMAND, Key::Equals)
                || i.consume_key(Modifiers::COMMAND, Key::Plus)
                || i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Plus)
        }) {
            app.vfx.tl_zoom_by(1.25, None);
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Minus)) {
            app.vfx.tl_zoom_by(0.8, None);
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Num0)) {
            app.vfx.tl_zoom_fit();
        }
        // 片段复制 / 粘贴到播放头：egui-winit 把 Ctrl+C / Ctrl+V 翻成 Event::Copy / Event::Paste（不发 Key 事件），
        // 所以先收这两个事件；consume_key 当兜底。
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
        if ev_copy || ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::C)) {
            match app.vfx.copy_selected() {
                Ok(m) => {
                    app.toast(m.clone());
                    // 写一句占位文本进系统剪贴板：egui-winit 只有剪贴板非空才会把下一次 Ctrl+V 翻成 Event::Paste
                    ctx.copy_text(m);
                }
                Err(e) => app.toast(e),
            }
        }
        if ev_paste || ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::V)) {
            match app.vfx.paste_clipboard() {
                Ok(m) => app.toast(m),
                Err(e) => app.toast(e),
            }
        }
        // 层叠顺序：Ctrl+] 上移一层 · Ctrl+[ 下移一层 · 加 Shift 置顶 / 置底
        // （Windows 上 Shift+] 的逻辑键是 CloseCurlyBracket，所以要连花括号键一起认）
        if ctx.input_mut(|i| {
            i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::CloseBracket)
                || i.consume_key(Modifiers::COMMAND, Key::CloseCurlyBracket)
        }) {
            run_exec(app, Exec::VfxClipOrder(crate::vfx::LayerOrder::Top));
        } else if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::CloseBracket)) {
            run_exec(app, Exec::VfxClipOrder(crate::vfx::LayerOrder::Up));
        }
        if ctx.input_mut(|i| {
            i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::OpenBracket)
                || i.consume_key(Modifiers::COMMAND, Key::OpenCurlyBracket)
        }) {
            run_exec(app, Exec::VfxClipOrder(crate::vfx::LayerOrder::Bottom));
        } else if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::OpenBracket)) {
            run_exec(app, Exec::VfxClipOrder(crate::vfx::LayerOrder::Down));
        }
    }
    // 动画时间轴的缩放（Ctrl+= / Ctrl+- / Ctrl+0），只在动画工作区响应
    if app.workspace == Workspace::Anim {
        if ctx.input_mut(|i| {
            i.consume_key(Modifiers::COMMAND, Key::Equals)
                || i.consume_key(Modifiers::COMMAND, Key::Plus)
                || i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Plus)
        }) {
            run(app, Cmd::AnimZoomIn);
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Minus)) {
            run(app, Cmd::AnimZoomOut);
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Num0)) {
            run(app, Cmd::AnimZoomFit);
        }
        // 剪辑序列：Alt+← / Alt+→ 挪动键盘选中的那一段
        if ctx.input_mut(|i| i.consume_key(Modifiers::ALT, Key::ArrowLeft)) {
            run(app, Cmd::AnimSeqLeft);
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::ALT, Key::ArrowRight)) {
            run(app, Cmd::AnimSeqRight);
        }
    }

    // ── 不带修饰键的
    // 场景工作区 W / E / R：移动 / 旋转 / 缩放工具（输入框里打字时不触发——上面 typing 已让路）
    if app.workspace == Workspace::Scene && app.kernel.is_some() {
        let mode = if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::W)) {
            Some(crate::kernel_scene::GizmoMode::Move)
        } else if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::E)) {
            Some(crate::kernel_scene::GizmoMode::Rotate)
        } else if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::R)) {
            Some(crate::kernel_scene::GizmoMode::Scale)
        } else {
            None
        };
        if let (Some(mode), Some(k)) = (mode, app.kernel.as_mut()) {
            k.set_gizmo_mode(mode);
        }
    }
    if ctx.input(|i| i.key_pressed(Key::Questionmark))
        || ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F1))
    {
        run(app, Cmd::ViewHelp);
    }
    if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Tab)) {
        run(app, Cmd::ViewZen);
    }
    if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::OpenBracket)) {
        run(app, Cmd::ViewCollapseLeft);
    }
    if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::CloseBracket)) {
        run(app, Cmd::ViewCollapseRight);
    }
    if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F5)) {
        run(app, Cmd::SceneRun);
    }

    match app.workspace {
        Workspace::Scene => {
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Q)) {
                run(app, Cmd::Tool(0));
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::W)) {
                run(app, Cmd::Tool(1));
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::E)) {
                run(app, Cmd::Tool(2));
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::R)) {
                run(app, Cmd::Tool(3));
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F)) {
                run(app, Cmd::SceneFocus);
            }
        }
        Workspace::Vfx => {
            // 第 64 轮：空格改成「按住 + 左键拖动」调视野 / 拖播放头；轻轻按一下松手才播放 / 暂停。
            // 按下时只清标记，松手时没被拖拽用过才切换播放（否则会打断空格拖动）。
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Space)) {
                app.vfx.space_used = false;
            }
            if ctx.input(|i| i.key_released(Key::Space)) && !app.vfx.space_used {
                run(app, Cmd::VfxPlayPause);
            }
            // X：当前特效的分层菜单（选组件 / 删组件）· S：在播放头分割 · Shift+S：一刀切开全部
            // B：刀片模式（点片段任意位置就切开）· Del/Backspace：删除选中组件
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::X)) {
                app.vfx_open_layer_menu(ctx);
            }
            // 带修饰键的要排在 NONE 前面判：egui 的 Modifiers 匹配是包含语义
            if ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::S)) {
                match app.vfx.split_all_at_playhead() {
                    Ok(m) => app.toast(m),
                    Err(e) => app.toast(e),
                }
            } else if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::S)) {
                match app.vfx.split_smart() {
                    Ok(m) => app.toast(m),
                    Err(e) => app.toast(e),
                }
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::B)) {
                app.vfx.blade = !app.vfx.blade;
                let on = app.vfx.blade;
                app.toast(if on {
                    "刀片模式：点片段任意位置就切开 · 再按 B 或 Esc 退出"
                } else {
                    "已退出刀片模式"
                });
            }
            if ctx.input_mut(|i| {
                i.consume_key(Modifiers::NONE, Key::Delete)
                    || i.consume_key(Modifiers::NONE, Key::Backspace)
            }) {
                run_exec(app, Exec::VfxClipDelete);
            }
            // ← / → 微移选中片段 0.05 s，加 Ctrl 0.25 s（大步）；第 40 轮：Shift+←/→ 播放头 ±0.5 s。
            // 注意：带修饰键的要在前面判——egui 的 Modifiers 匹配是「包含」语义，NONE 也会命中带修饰键的按键。
            let dur_now = app.vfx.timeline_duration();
            let shift_jump = ctx.input_mut(|i| {
                if i.consume_key(Modifiers::COMMAND, Key::ArrowLeft) {
                    Some(-1i8)
                } else if i.consume_key(Modifiers::COMMAND, Key::ArrowRight) {
                    Some(1i8)
                } else if i.consume_key(Modifiers::SHIFT, Key::ArrowLeft) {
                    Some(-2i8)
                } else if i.consume_key(Modifiers::SHIFT, Key::ArrowRight) {
                    Some(2i8)
                } else {
                    None
                }
            });
            if let Some(sd) = shift_jump {
                if sd.abs() == 2 {
                    let dir = if sd < 0 { -1.0 } else { 1.0 };
                    app.vfx.time = (app.vfx.time + dir * 0.5).clamp(0.0, dur_now);
                    app.vfx.playing = false;
                    app.toast(format!("播放头 {:.2} s", app.vfx.time));
                } else {
                    match app.vfx.nudge_selected(sd, 0.25) {
                        Ok(m) => app.toast(m),
                        Err(e) => app.toast(e),
                    }
                }
            }
            let nudge = ctx.input_mut(|i| {
                if i.consume_key(Modifiers::NONE, Key::ArrowLeft) {
                    Some((-1i8, 0.05f32))
                } else if i.consume_key(Modifiers::NONE, Key::ArrowRight) {
                    Some((1i8, 0.05f32))
                } else {
                    None
                }
            });
            if let Some((dir, step)) = nudge {
                // 第 40 轮：Shift+←/→ 跳 0.5 s。egui 没带上 Shift 修饰时，直接看系统按键状态兜底。
                if shift_held_os() {
                    app.vfx.time = (app.vfx.time + dir as f32 * 0.5).clamp(0.0, dur_now);
                    app.vfx.playing = false;
                    app.toast(format!("播放头 {:.2} s", app.vfx.time));
                } else {
                    match app.vfx.nudge_selected(dir, step) {
                        Ok(m) => app.toast(m),
                        Err(e) => app.toast(e),
                    }
                }
            }
            // 第 40 轮：J / K / L 倒放 · 暂停 · 正放；`,` / `.` 逐帧（1/24 s）；I / O 设循环入点 / 出点
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::J)) {
                app.vfx.reverse_play = true;
                app.vfx.playing = true;
                app.toast("倒放 ▶◀（J）");
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::K)) {
                app.vfx.playing = false;
                app.toast("暂停（K）");
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::L)) {
                app.vfx.reverse_play = false;
                app.vfx.playing = true;
                app.toast("正放 ▶（L）");
            }
            let step_f = ctx.input_mut(|i| {
                let a = i.consume_key(Modifiers::NONE, Key::Comma);
                let b = i.consume_key(Modifiers::NONE, Key::Period);
                match (a, b) {
                    (true, false) => Some(-1i8),
                    (false, true) => Some(1i8),
                    _ => None,
                }
            });
            if let Some(d) = step_f {
                app.vfx.playing = false;
                let dt = 1.0 / 24.0;
                app.vfx.time = (app.vfx.time + d as f32 * dt).clamp(0.0, dur_now);
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::I)) {
                let m = app.vfx.set_loop_in();
                app.toast(m);
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::O)) {
                let m = app.vfx.set_loop_out();
                app.toast(m);
            }
        }
        Workspace::Anim => {
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Space)) {
                run(app, Cmd::AnimPlayPause);
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowLeft)) {
                app.anim.step_frame(-1.0);
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowRight)) {
                app.anim.step_frame(1.0);
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Home)) {
                app.anim.playing = false;
                app.anim.time = 0.0;
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::K)) {
                run(app, Cmd::AnimAddKey);
            }
            if ctx.input_mut(|i| {
                i.consume_key(Modifiers::NONE, Key::Delete)
                    || i.consume_key(Modifiers::NONE, Key::Backspace)
            }) {
                run(app, Cmd::AnimDelSel);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn s60_help_lists_mouse_keys_and_context_menus() {
        // 第 60 轮：帮助面板除了菜单快捷键，还覆盖鼠标 / 单键与全部右键菜单。
        let rows: Vec<(&str, &str)> = HELP_MOUSE_COL1
            .iter()
            .chain(HELP_MOUSE_COL2.iter())
            .flat_map(|(_, r)| r.iter().copied())
            .collect();
        let keys: Vec<&str> = rows.iter().map(|(_, k)| *k).collect();
        let labels: Vec<&str> = rows.iter().map(|(l, _)| *l).collect();
        for need in [
            "中键拖动",
            "右键拖动",
            "滚轮",
            "Ctrl + 滚轮",
            "中键双击",
            "按住 Alt",
            "拖绿色菱形",
        ] {
            assert!(keys.iter().any(|k| k.contains(need)), "帮助面板缺鼠标操作：{need}");
        }
        for need in [
            "平移视角",
            "旋转视角",
            "选中并孤立该层",
            "框选多个片段",
            "循环入点 / 出点",
            "智能分割",
            "内容拆分",
            "还原整张材质",
        ] {
            assert!(labels.iter().any(|l| l.contains(need)), "帮助面板缺操作说明：{need}");
        }
        for key in [
            "S",
            "Shift + S",
            "B",
            "空格",
            "J / K / L",
            "I / O",
            "Del / Backspace",
            "Ctrl + C / V",
            "Ctrl + ] / [",
            "Ctrl + A",
            "Ctrl + F",
        ] {
            assert!(keys.iter().any(|k| *k == key), "帮助面板缺单键：{key}");
        }
        let groups: Vec<&str> = HELP_MOUSE_COL1
            .iter()
            .chain(HELP_MOUSE_COL2.iter())
            .map(|(t, _)| *t)
            .collect();
        for g in ["视口", "分层拆分", "时间线鼠标", "播放与循环", "片段编辑快捷键"] {
            assert!(groups.contains(&g), "帮助面板缺分组：{g}");
        }

        let ctx: String = HELP_CTX_GROUPS
            .iter()
            .flat_map(|(t, lines)| std::iter::once(*t).chain(lines.iter().copied()))
            .collect::<Vec<_>>()
            .join("\n");
        for need in [
            "组件卡片",
            "整套特效卡片",
            "分类标签",
            "时间线 · 片段",
            "分层层名条",
            "在此处切开",
            "在播放头分割",
            "锁定 / 解锁",
            "阵列",
            "清除淡入淡出",
            "清空时间线",
        ] {
            assert!(ctx.contains(need), "帮助面板右键菜单缺项：{need}");
        }

        // 菜单快捷键页签仍直接来自统一命令表，不会和菜单栏 / 命令面板漂移。
        let menu_keys = ALL
            .iter()
            .filter(|cmd| {
                let s = spec(**cmd);
                !s.key.is_empty()
            })
            .count();
        assert!(menu_keys >= 15, "命令表带快捷键的命令太少：{menu_keys}");
    }

    #[test]
    fn s61_help_search_matches_across_tabs_and_synonyms() {
        // 第 61 轮：帮助面板搜索跨三页筛选，空格分词（AND）、忽略大小写和键位空格、支持同义词。
        let menu_hits = |q: &str| -> usize {
            let t = help_query_tokens(q);
            ALL.iter()
                .copied()
                .filter(|cmd| {
                    let s = spec(*cmd);
                    !s.key.is_empty()
                        && help_matches(
                            &t,
                            &format!(
                                "{} {} {} {} {}",
                                s.menu.label(),
                                s.group,
                                s.title,
                                s.key,
                                s.keywords
                            ),
                        )
                })
                .count()
        };
        let mouse_hits = |q: &str| -> usize {
            let t = help_query_tokens(q);
            let mut n = 0;
            for groups in [HELP_MOUSE_COL1, HELP_MOUSE_COL2] {
                for (g, rows) in groups.iter() {
                    let gh = help_matches(&t, g);
                    n += rows
                        .iter()
                        .filter(|(l, k)| gh || help_matches(&t, &format!("{g} {l} {k}")))
                        .count();
                }
            }
            n
        };
        let ctx_hits = |q: &str| -> usize {
            let t = help_query_tokens(q);
            let mut n = 0;
            for (g, lines) in HELP_CTX_GROUPS.iter() {
                let gh = help_matches(&t, g);
                n += lines
                    .iter()
                    .filter(|l| gh || help_matches(&t, &format!("{g} {l}")))
                    .count();
            }
            n
        };

        assert!(mouse_hits("中键") >= 2, "「中键」应命中多条鼠标操作");
        assert!(ctx_hits("锁定") >= 1, "「锁定」应命中右键菜单");
        assert!(
            mouse_hits("右键") >= 1 && ctx_hits("右键") >= 1,
            "「右键」应同时在鼠标与右键菜单里命中"
        );
        // 同义词：搜「切片」也能找到「切分 / 切开 / 分割」
        assert!(mouse_hits("切片") >= 1, "「切片」应经同义词命中切分组");
        assert!(ctx_hits("切片") >= 1, "「切片」应经同义词命中右键切分项");
        // 忽略键位空格
        assert_eq!(mouse_hits("Ctrl+C"), mouse_hits("Ctrl + C"));
        assert!(mouse_hits("Ctrl+C") >= 1, "Ctrl+C 应忽略空格命中 Ctrl + C");
        // 多词 AND，结果不多于单词
        assert!(mouse_hits("右键 旋转") >= 1);
        assert!(mouse_hits("右键 旋转") <= mouse_hits("右键"));
        // 分组标题命中整组
        assert!(mouse_hits("视口") >= 3, "搜分组名应命中该组全部操作");
        // 菜单命令：中文标题与快捷键都能搜
        assert!(menu_hits("保存") >= 1, "「保存」应命中菜单命令");
        assert!(menu_hits("Ctrl+S") >= 1, "「Ctrl+S」应命中菜单快捷键");
        // 无结果 / 空查询
        assert_eq!(
            menu_hits("绝不存在的操作xyz") + mouse_hits("绝不存在的操作xyz") + ctx_hits("绝不存在的操作xyz"),
            0
        );
        assert!(!help_matches(&help_query_tokens("   "), "任意"));
    }

    #[test]
    fn s81_elide_text_keeps_short_and_truncates_long() {
        assert_eq!(elide_text("保存", 200.0, 12.0), "保存");
        let long = "一个特别特别特别特别特别特别特别长到根本放不下的右键菜单标签";
        let cut = elide_text(long, 120.0, 12.0);
        assert!(cut.ends_with('…'), "超宽应截断并补省略号：{cut}");
        assert!(cut.chars().count() < long.chars().count());
        // 粗略宽度（中文 1em、ASCII 0.56em）不超过预算
        let w: f32 = cut.chars().map(|c| if c.is_ascii() { 12.0 * 0.56 } else { 12.0 }).sum();
        assert!(w <= 120.0, "截断后宽度 {w} 应 <= 120");
    }
}