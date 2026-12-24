//! ui-kit —— 编辑器与 UI 展览馆共用的主题、组件与玻璃材质。
//!
//! 对应设计文档第 9/10/11 章：一份 theme.toml 管全部；玻璃只给浮层。

pub mod backdrop;
pub mod glass;
pub mod inspector;
pub mod motion;
pub mod theme;
pub mod widgets;

pub use theme::Theme;

use egui::{FontData, FontDefinitions, FontFamily};
use std::sync::Arc;

/// 找一个系统里的中文字体并装进 egui。
/// 按 Linux / Windows / macOS 的常见路径依次尝试；找不到也不 panic，只是中文会变方块。
pub fn install_cjk_font(ctx: &egui::Context) {
    // (路径, ttc 里的字体索引)。Noto Sans CJK 的 ttc：0=JP 1=KR 2=SC 3=TC 4=HK。
    let candidates: &[(&str, u32)] = &[
        ("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", 2),
        ("/usr/share/fonts/opentype/noto/NotoSansCJKsc-Regular.otf", 0),
        ("/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc", 2),
        ("/usr/share/fonts/wqy-microhei/wqy-microhei.ttc", 0),
        ("C:\\Windows\\Fonts\\msyh.ttc", 0),
        ("C:\\Windows\\Fonts\\simhei.ttf", 0),
        ("/System/Library/Fonts/PingFang.ttc", 0),
    ];

    let mut found: Option<(Vec<u8>, u32)> = None;
    for (path, index) in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            found = Some((bytes, *index));
            break;
        }
    }
    let Some((bytes, index)) = found else { return };

    let mut fonts = FontDefinitions::default();
    let mut data = FontData::from_owned(bytes);
    data.index = index;
    fonts
        .font_data
        .insert("cjk".to_owned(), Arc::new(data));
    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, "cjk".to_owned());
    fonts
        .families
        .entry(FontFamily::Monospace)
        .or_default()
        .push("cjk".to_owned());
    ctx.set_fonts(fonts);
}