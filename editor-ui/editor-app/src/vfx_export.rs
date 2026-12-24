//! 特效导出（第 37 轮）：把视口当前合成画面按设定帧率逐帧截下来，存成 PNG 序列帧和 / 或 GIF 动图。
//!
//! 流程（由 `EditorApp::update` 顶部调用 [`vfx_export_poll`] 驱动）：
//! 1. 开始导出 → 建 [`VfxExportJob`]，把播放头拨到 0 s；
//! 2. 每帧先设 `vfx.time = 第 i 帧时刻`，发 `ViewportCommand::Screenshot`；
//! 3. 下一帧从输入事件里收到 `Event::Screenshot`（整窗 RGBA），按视口矩形（逻辑点 × 像素比）裁出视口那块；
//! 4. PNG 逐帧写盘；GIF 先攒 RGB，最后一帧用固定 256 色板（6×6×6 色立方 + 40 级灰）量化后一次编码。
//!
//! 不依赖截图工具 / 外部命令；GIF 编码用 `gif` crate，PNG 用 `image`（都已在 Cargo.toml 里）。

use eframe::egui;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};

/// 导出格式：0 只出 GIF 动图 · 1 只出 PNG 序列帧 · 2 GIF+PNG · 3 MP4 视频 · 4 WebM 视频。
pub fn format_name(f: u8) -> &'static str {
    match f {
        1 => "PNG 序列帧",
        2 => "GIF + PNG",
        3 => "MP4 视频",
        4 => "WebM 视频",
        _ => "GIF 动图",
    }
}

/// 第 74 轮：视频格式（MP4 / WebM）共用 FFmpeg 管道编码。
pub fn is_video_format(f: u8) -> bool {
    f == 3 || f == 4
}

pub fn video_ext(f: u8) -> &'static str {
    if f == 4 {
        "webm"
    } else {
        "mp4"
    }
}

/// 视频分辨率预设；0 = 视口原始尺寸（再乘尺寸倍数）。
pub fn res_name(r: u8) -> &'static str {
    match r {
        1 => "1080p",
        2 => "720p",
        3 => "竖屏 1080",
        4 => "方形 1080",
        _ => "视口原尺寸",
    }
}

pub fn res_dims(r: u8) -> Option<(usize, usize)> {
    match r {
        1 => Some((1920, 1080)),
        2 => Some((1280, 720)),
        3 => Some((1080, 1920)),
        4 => Some((1080, 1080)),
        _ => None,
    }
}

/// 分辨率预设对应的画幅编号（0 原始 / 1 16:9 / 2 9:16 / 3 1:1）。
pub fn res_aspect(r: u8) -> u8 {
    match r {
        1 | 2 => 1,
        3 => 2,
        4 => 3,
        _ => 0,
    }
}

/// 在候选路径 / PATH 里找 ffmpeg 可执行文件（不启动进程，UI 每帧调用也安全）。
pub fn find_ffmpeg(custom: &str) -> Option<PathBuf> {
    let exe_name = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };
    let custom = custom.trim();
    if !custom.is_empty() {
        let p = PathBuf::from(custom);
        if p.is_file() {
            return Some(p);
        }
    }
    if let Some(v) = std::env::var_os("TRIT_FFMPEG") {
        let p = PathBuf::from(v);
        if p.is_file() {
            return Some(p);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for cand in [
                dir.join(exe_name),
                dir.join("ffmpeg").join(exe_name),
                dir.join("tools").join(exe_name),
            ] {
                if cand.is_file() {
                    return Some(cand);
                }
            }
        }
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let cand = dir.join(exe_name);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

/// 拼 FFmpeg 参数（纯函数，便于单测）：从 stdin 读 rgb24 原始帧，输出 H.264 MP4 或 VP9 WebM。
pub fn ffmpeg_args(
    format: u8,
    w: usize,
    h: usize,
    fps: u32,
    bitrate_kbps: u32,
    out: &Path,
) -> Vec<String> {
    let br = VfxExportCfg::clamp_bitrate(bitrate_kbps);
    let mut a: Vec<String> = vec![
        "-y".into(),
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-nostats".into(),
        "-f".into(),
        "rawvideo".into(),
        "-pix_fmt".into(),
        "rgb24".into(),
        "-s".into(),
        format!("{w}x{h}"),
        "-r".into(),
        fps.max(1).to_string(),
        "-i".into(),
        "pipe:0".into(),
        "-an".into(),
    ];
    let bstr = format!("{br}k");
    let max = format!("{}k", br.saturating_mul(2));
    if format == 4 {
        a.extend(
            [
                "-c:v", "libvpx-vp9", "-deadline", "good", "-cpu-used", "2", "-row-mt", "1",
                "-pix_fmt", "yuv420p", "-b:v", &bstr, "-maxrate", &bstr, "-bufsize", &max,
            ]
            .into_iter()
            .map(String::from),
        );
    } else {
        a.extend(
            [
                "-c:v", "libx264", "-preset", "medium", "-pix_fmt", "yuv420p", "-b:v", &bstr,
                "-maxrate", &bstr, "-bufsize", &max, "-movflags", "+faststart",
            ]
            .into_iter()
            .map(String::from),
        );
    }
    a.push(out.to_string_lossy().to_string());
    a
}

/// 导出画幅：0 原始（整个视口）· 1 16:9 · 2 9:16 · 3 1:1。
pub fn aspect_name(a: u8) -> &'static str {
    match a {
        1 => "16:9",
        2 => "9:16",
        3 => "1:1",
        _ => "原始",
    }
}
/// 画幅对应的宽高比；0（原始）返回 None。
pub fn aspect_ratio(a: u8) -> Option<f32> {
    match a {
        1 => Some(16.0 / 9.0),
        2 => Some(9.0 / 16.0),
        3 => Some(1.0),
        _ => None,
    }
}

/// 导出面板配置（第 40 轮起记忆到数据目录的 `export_cfg.toml`，下次打开沿用）。
#[derive(Clone, Debug)]
pub struct VfxExportCfg {
    pub open: bool,
    pub format: u8,
    pub fps: u32,
    pub seconds: f32,
    /// 输出目录；空 = 数据目录下的 exports/
    pub dir: String,
    /// 第 39 轮：输出画面尺寸倍数（0.5× / 1× / 1.5× / 2×，夹到 0.25–3.0）
    pub scale: f32,
    /// 第 40 轮：画幅预设（0 原始 / 1 16:9 / 2 9:16 / 3 1:1）
    pub aspect: u8,
    /// 第 40 轮：裁剪框中心（视口归一化坐标 0–1，默认正中 0.5, 0.5）
    pub crop_cx: f32,
    pub crop_cy: f32,
    /// 第 74 轮：分辨率预设（0 视口原尺寸 / 1 1080p / 2 720p / 3 竖屏 1080 / 4 方形 1080）
    pub res: u8,
    /// 第 74 轮：视频码率（kbps，500–50000）
    pub bitrate_kbps: u32,
    /// 第 74 轮：自定义 ffmpeg 路径；留空则自动检测 PATH / 程序同目录
    pub ffmpeg: String,
}

impl Default for VfxExportCfg {
    fn default() -> Self {
        Self {
            open: false,
            format: 0,
            fps: 24,
            seconds: 1.2,
            dir: String::new(),
            scale: 1.0,
            aspect: 0,
            crop_cx: 0.5,
            crop_cy: 0.5,
            res: 0,
            bitrate_kbps: 8000,
            ffmpeg: String::new(),
        }
    }
}

impl VfxExportCfg {
    pub fn config_path() -> PathBuf {
        crate::persist::data_dir().join("export_cfg.toml")
    }
    /// 序列化成简单的 `key = value` 文本（写入 `export_cfg.toml`）。
    pub fn to_text(&self) -> String {
        let dir: String = self
            .dir
            .chars()
            .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
            .collect();
        let ffmpeg: String = self
            .ffmpeg
            .chars()
            .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
            .collect();
        format!(
            "format = {}\nfps = {}\nseconds = {:.3}\ndir = {}\nscale = {:.3}\naspect = {}\ncrop_cx = {:.4}\ncrop_cy = {:.4}\nres = {}\nbitrate_kbps = {}\nffmpeg = {}\n",
            self.format.min(4),
            Self::clamp_fps(self.fps),
            Self::clamp_seconds(self.seconds),
            dir.trim(),
            Self::clamp_scale(self.scale),
            self.aspect.min(3),
            Self::clamp_crop(self.crop_cx),
            Self::clamp_crop(self.crop_cy),
            self.res.min(4),
            Self::clamp_bitrate(self.bitrate_kbps),
            ffmpeg.trim(),
        )
    }
    /// 从文本解析（缺字段 / 非法值回默认，不因坏档报错）。
    pub fn from_text(text: &str) -> Self {
        let mut c = Self::default();
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let k = k.trim();
            let v = v.trim();
            match k {
                "format" => {
                    if let Ok(n) = v.parse::<u8>() {
                        c.format = n.min(4);
                    }
                }
                "fps" => {
                    if let Ok(n) = v.parse::<u32>() {
                        c.fps = Self::clamp_fps(n);
                    }
                }
                "seconds" => {
                    if let Ok(n) = v.parse::<f32>() {
                        c.seconds = Self::clamp_seconds(n);
                    }
                }
                "dir" => c.dir = v.to_string(),
                "scale" => {
                    if let Ok(n) = v.parse::<f32>() {
                        c.scale = Self::clamp_scale(n);
                    }
                }
                "aspect" => {
                    if let Ok(n) = v.parse::<u8>() {
                        c.aspect = n.min(3);
                    }
                }
                "crop_cx" => {
                    if let Ok(n) = v.parse::<f32>() {
                        c.crop_cx = Self::clamp_crop(n);
                    }
                }
                "crop_cy" => {
                    if let Ok(n) = v.parse::<f32>() {
                        c.crop_cy = Self::clamp_crop(n);
                    }
                }
                "res" => {
                    if let Ok(n) = v.parse::<u8>() {
                        c.res = n.min(4);
                    }
                }
                "bitrate_kbps" => {
                    if let Ok(n) = v.parse::<u32>() {
                        c.bitrate_kbps = Self::clamp_bitrate(n);
                    }
                }
                "ffmpeg" => c.ffmpeg = v.to_string(),
                _ => {}
            }
        }
        c
    }
    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(p) = path.parent() {
            let _ = std::fs::create_dir_all(p);
        }
        std::fs::write(path, self.to_text().as_bytes())
    }
    pub fn load_from(path: &Path) -> Self {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::from_text(&text),
            Err(_) => Self::default(),
        }
    }
    /// 从数据目录读上次的导出设置（没有文件 → 默认值）。
    pub fn load() -> Self {
        Self::load_from(&Self::config_path())
    }
    pub fn save(&self) {
        let _ = self.save_to(&Self::config_path());
    }
    /// 裁剪框中心归一化夹到 0–1，非有限值回 0.5。
    pub fn clamp_crop(v: f32) -> f32 {
        if v.is_finite() {
            v.clamp(0.0, 1.0)
        } else {
            0.5
        }
    }
    pub fn clamp_fps(fps: u32) -> u32 {
        fps.clamp(6, 30)
    }
    pub fn clamp_seconds(s: f32) -> f32 {
        if s.is_finite() {
            ((s.clamp(0.2, 30.0)) * 100.0).round() / 100.0
        } else {
            1.2
        }
    }
    /// 输出尺寸倍数夹到 0.25–3.0，非有限值回 1×。
    pub fn clamp_scale(s: f32) -> f32 {
        if s.is_finite() {
            s.clamp(0.25, 3.0)
        } else {
            1.0
        }
    }
    /// 视频码率夹到 500–50000 kbps，0 回默认 8000。
    pub fn clamp_bitrate(kbps: u32) -> u32 {
        if kbps == 0 {
            8000
        } else {
            kbps.clamp(500, 50_000)
        }
    }
    pub fn frame_count(&self) -> usize {
        let s = Self::clamp_seconds(self.seconds);
        ((s * Self::clamp_fps(self.fps) as f32).round() as usize).clamp(1, 240)
    }
    /// 实际输出目录。
    pub fn out_dir(&self) -> PathBuf {
        let d = self.dir.trim();
        if d.is_empty() {
            crate::persist::data_dir().join("exports")
        } else {
            PathBuf::from(d)
        }
    }
}

/// 最近一次导出的产物（导出面板里显示完成提示 +「打开所在文件夹 / 复制路径」）。
#[derive(Clone, Debug)]
pub struct ExportDone {
    pub summary: String,
    /// 「打开所在文件夹」打开的目录
    pub open_dir: PathBuf,
    /// 「复制路径」复制的路径（GIF 文件或 PNG 帧目录）
    pub copy_path: PathBuf,
}

/// 第 40 轮：导出文件名带尺寸与帧率（`fire_804x448_24fps`），换尺寸 / 帧率不会互相覆盖。
pub fn export_stem(base: &str, w: usize, h: usize, fps: u32) -> String {
    format!("{}_{}x{}_{}fps", base, w, h, fps)
}

/// 第 74 轮：FFmpeg 管道编码器（MP4 / WebM）。
pub struct VideoPipe {
    child: Child,
    stdin: Option<ChildStdin>,
    path: PathBuf,
}

impl VideoPipe {
    pub fn spawn(
        ffmpeg: &Path,
        format: u8,
        w: usize,
        h: usize,
        fps: u32,
        bitrate_kbps: u32,
        path: &Path,
    ) -> Result<Self, String> {
        if let Some(p) = path.parent() {
            std::fs::create_dir_all(p).map_err(|e| format!("建导出目录失败：{e}"))?;
        }
        let args = ffmpeg_args(format, w, h, fps, bitrate_kbps, path);
        let mut child = Command::new(ffmpeg)
            .args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("启动 ffmpeg 失败（{}）：{e}", ffmpeg.display()))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "ffmpeg 没有 stdin 管道".to_string())?;
        Ok(Self {
            child,
            stdin: Some(stdin),
            path: path.to_path_buf(),
        })
    }
    pub fn write_frame(&mut self, rgb: &[u8]) -> Result<(), String> {
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| "ffmpeg stdin 已关闭".to_string())?;
        stdin
            .write_all(rgb)
            .map_err(|e| format!("写帧到 ffmpeg 失败：{e}"))
    }
    pub fn finish(mut self) -> Result<u64, String> {
        drop(self.stdin.take());
        let out = self
            .child
            .wait_with_output()
            .map_err(|e| format!("等待 ffmpeg 结束失败：{e}"))?;
        if !out.status.success() {
            let _ = std::fs::remove_file(&self.path);
            let err = String::from_utf8_lossy(&out.stderr);
            let tail: String = err.trim().chars().rev().take(220).collect::<String>().chars().rev().collect();
            return Err(format!("ffmpeg 编码失败（{}）：{}", out.status, tail));
        }
        std::fs::metadata(&self.path)
            .map(|m| m.len())
            .map_err(|e| {
                let _ = std::fs::remove_file(&self.path);
                format!("视频文件未生成：{e}")
            })
    }
    /// 取消 / 出错：杀掉 ffmpeg 并删掉半成品。
    pub fn abort(mut self) {
        drop(self.stdin.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_file(&self.path);
    }
}

/// 正在跑的导出任务。
pub struct VfxExportJob {
    pub format: u8,
    pub fps: u32,
    pub total: usize,
    pub done: usize,
    /// 已发出截屏请求，等下一帧的 `Event::Screenshot`
    pub pending: bool,
    /// 截到一帧后空等几帧再发下一次请求（让新时间点的画面先画出来）
    pub wait: u8,
    pub dir: PathBuf,
    /// 基础名（`fire`）；截到第一帧后 `stem` 变成 `fire_宽x高_fpsfps`
    pub base_stem: String,
    pub stem: String,
    /// 第 39 轮：输出画面尺寸倍数
    pub scale: f32,
    /// 第 40 轮：画幅 + 裁剪框中心 + 起始时间（循环区间入点；默认 0）
    pub aspect: u8,
    pub crop_cx: f32,
    pub crop_cy: f32,
    pub t0: f32,
    /// 第 74 轮：分辨率预设 / 视频码率 / 已解析的 ffmpeg 路径
    pub res: u8,
    pub bitrate_kbps: u32,
    pub ffmpeg: PathBuf,
    /// 视频格式的 FFmpeg 管道（第一帧出来后启动）
    pub video: Option<VideoPipe>,
    /// 已截到的帧（RGB，裁剪后的视口区域；仅 GIF 需要）
    pub frames_rgb: Vec<Vec<u8>>,
    pub fw: usize,
    pub fh: usize,
}

impl VfxExportJob {
    pub fn frame_time(&self, i: usize) -> f32 {
        self.t0 + i as f32 / self.fps.max(1) as f32
    }
    pub fn progress_text(&self) -> String {
        format!(
            "正在导出 {} / {} 帧（{:.0} fps · {}）",
            self.done,
            self.total,
            self.fps,
            format_name(self.format)
        )
    }
    pub fn png_dir(&self) -> PathBuf {
        self.dir.join(format!("{}_frames", self.stem))
    }
    pub fn gif_path(&self) -> PathBuf {
        self.dir.join(format!("{}.gif", self.stem))
    }
    pub fn video_path(&self) -> PathBuf {
        self.dir
            .join(format!("{}.{}", self.stem, video_ext(self.format)))
    }
    pub fn abort_video(&mut self) {
        if let Some(v) = self.video.take() {
            v.abort();
        }
    }
}

/// 从整窗截图里按视口矩形裁出视口，返回 (宽, 高, RGB)。矩形为空 / 越界时退化为整张图。
pub fn crop_viewport(
    img: &egui::ColorImage,
    vp_rect: egui::Rect,
    pixels_per_point: f32,
) -> (usize, usize, Vec<u8>) {
    let iw = img.size[0];
    let ih = img.size[1];
    let ppp = if pixels_per_point.is_finite() && pixels_per_point > 0.0 {
        pixels_per_point
    } else {
        1.0
    };
    let raw = img.as_raw();
    let (x0, y0, x1, y1) = if vp_rect.is_positive() {
        let x0 = ((vp_rect.min.x * ppp).floor().max(0.0) as usize).min(iw);
        let y0 = ((vp_rect.min.y * ppp).floor().max(0.0) as usize).min(ih);
        let x1 = ((vp_rect.max.x * ppp).ceil().max(0.0) as usize).min(iw);
        let y1 = ((vp_rect.max.y * ppp).ceil().max(0.0) as usize).min(ih);
        if x1 > x0 + 1 && y1 > y0 + 1 {
            (x0, y0, x1, y1)
        } else {
            (0, 0, iw, ih)
        }
    } else {
        (0, 0, iw, ih)
    };
    let w = x1 - x0;
    let h = y1 - y0;
    let mut rgb = Vec::with_capacity(w * h * 3);
    for y in y0..y1 {
        let row = y * iw;
        for x in x0..x1 {
            let p = (row + x) * 4;
            rgb.push(raw[p]);
            rgb.push(raw[p + 1]);
            rgb.push(raw[p + 2]);
        }
    }
    (w, h, rgb)
}

/// 第 40 轮：按画幅与中心算像素裁剪矩形 (x, y, w, h)。aspect=0 → 整图。
pub fn aspect_crop_rect(w: usize, h: usize, aspect: u8, cx: f32, cy: f32) -> (usize, usize, usize, usize) {
    if w == 0 || h == 0 {
        return (0, 0, 0, 0);
    }
    let Some(r) = aspect_ratio(aspect) else {
        return (0, 0, w, h);
    };
    let (nw, nh) = if (w as f32 / h as f32) > r {
        // 图比目标更宽：高度撑满，左右裁
        let nw = ((h as f32 * r).round() as usize).clamp(1, w);
        (nw, h)
    } else {
        let nh = ((w as f32 / r).round() as usize).clamp(1, h);
        (w, nh)
    };
    let cx = VfxExportCfg::clamp_crop(cx);
    let cy = VfxExportCfg::clamp_crop(cy);
    let max_x = w - nw;
    let max_y = h - nh;
    let x = ((cx * w as f32 - nw as f32 * 0.5).round() as i64).clamp(0, max_x as i64) as usize;
    let y = ((cy * h as f32 - nh as f32 * 0.5).round() as i64).clamp(0, max_y as i64) as usize;
    (x, y, nw, nh)
}

/// 第 40 轮：按画幅从 RGB 帧里裁出目标区域（居中 / 按 crop_cx, crop_cy 偏移）。
pub fn crop_aspect_rgb(
    rgb: &[u8],
    w: usize,
    h: usize,
    aspect: u8,
    cx: f32,
    cy: f32,
) -> (usize, usize, Vec<u8>) {
    if w == 0 || h == 0 || rgb.len() < w * h * 3 {
        return (0, 0, Vec::new());
    }
    let (x0, y0, nw, nh) = aspect_crop_rect(w, h, aspect, cx, cy);
    if x0 == 0 && y0 == 0 && nw == w && nh == h {
        return (w, h, rgb[..w * h * 3].to_vec());
    }
    let mut out = Vec::with_capacity(nw * nh * 3);
    for y in y0..y0 + nh {
        let row = (y * w + x0) * 3;
        out.extend_from_slice(&rgb[row..row + nw * 3]);
    }
    (nw, nh, out)
}

/// 第 40 轮：视口里的裁剪框（逻辑坐标），与导出用同一套画幅 / 中心算法。
pub fn aspect_rect_in_vp(vp: egui::Rect, aspect: u8, cx: f32, cy: f32) -> egui::Rect {
    let w = vp.width().max(1.0);
    let h = vp.height().max(1.0);
    let (x0, y0, nw, nh) = aspect_crop_rect(
        w.round().max(1.0) as usize,
        h.round().max(1.0) as usize,
        aspect,
        cx,
        cy,
    );
    let bw = w * (nw as f32 / w.round().max(1.0));
    let bh = h * (nh as f32 / h.round().max(1.0));
    let bx = vp.left() + w * (x0 as f32 / w.round().max(1.0));
    let by = vp.top() + h * (y0 as f32 / h.round().max(1.0));
    egui::Rect::from_min_size(egui::pos2(bx, by), egui::vec2(bw.max(4.0), bh.max(4.0)))
}

/// 固定 256 色板：0..216 是 6×6×6 色立方（每通道 0/51/102/153/204/255），216..256 是 40 级灰。
pub fn make_palette() -> Vec<[u8; 3]> {
    let mut pal = Vec::with_capacity(256);
    let lv = [0u8, 51, 102, 153, 204, 255];
    for &r in &lv {
        for &g in &lv {
            for &b in &lv {
                pal.push([r, g, b]);
            }
        }
    }
    for i in 0..40u32 {
        let v = (i * 255 / 39) as u8;
        pal.push([v, v, v]);
    }
    pal
}

/// 单个像素映射到固定色板：返回 (色板索引, 该索引对应的 RGB)。
/// 近灰像素（max−min < 14）走 40 级灰阶，其余走 6×6×6 色立方。
#[cfg_attr(not(test), allow(dead_code))]
pub fn quantize_pixel(r: u8, g: u8, b: u8) -> (u8, [u8; 3]) {
    let mx = r.max(g).max(b);
    let mn = r.min(g).min(b);
    if mx - mn < 14 {
        let lum = (r as u32 * 30 + g as u32 * 59 + b as u32 * 11) / 100;
        let gi = ((lum * 39 + 127) / 255).min(39) as u8;
        let v = (gi as u32 * 255 / 39) as u8;
        (216 + gi, [v, v, v])
    } else {
        let ri = ((r as u32 * 5 + 127) / 255) as u8;
        let gi = ((g as u32 * 5 + 127) / 255) as u8;
        let bi = ((b as u32 * 5 + 127) / 255) as u8;
        (ri * 36 + gi * 6 + bi, [ri * 51, gi * 51, bi * 51])
    }
}

/// 把 RGB 像素量化到固定色板（不抖动；逐像素查色板）。
#[cfg_attr(not(test), allow(dead_code))]
pub fn quantize(rgb: &[u8], pal: &[[u8; 3]]) -> Vec<u8> {
    let _ = pal;
    let mut out = Vec::with_capacity(rgb.len() / 3);
    let n = rgb.len() / 3;
    for i in 0..n {
        out.push(quantize_pixel(rgb[i * 3], rgb[i * 3 + 1], rgb[i * 3 + 2]).0);
    }
    out
}

/// 第 39 轮：带 Floyd–Steinberg 误差扩散的色板量化（写 GIF 用）——
/// 把每像素的量化误差按 7/16、3/16、5/16、1/16 摊给右 / 左下 / 下 / 右下，
/// 火焰、光晕这类连续渐变的色带明显变顺。输入必须是 w×h×3。
#[cfg_attr(not(test), allow(dead_code))]
pub fn quantize_dither(rgb: &[u8], w: usize, h: usize) -> Vec<u8> {
    if w == 0 || h == 0 || rgb.len() < w * h * 3 {
        return Vec::new();
    }
    let mut buf: Vec<f32> = rgb[..w * h * 3].iter().map(|&v| v as f32).collect();
    let mut out = vec![0u8; w * h];
    for y in 0..h {
        for x in 0..w {
            let p = (y * w + x) * 3;
            let r = buf[p].clamp(0.0, 255.0).round() as u8;
            let g = buf[p + 1].clamp(0.0, 255.0).round() as u8;
            let b = buf[p + 2].clamp(0.0, 255.0).round() as u8;
            let (idx, q) = quantize_pixel(r, g, b);
            out[y * w + x] = idx;
            let er = buf[p] - q[0] as f32;
            let eg = buf[p + 1] - q[1] as f32;
            let eb = buf[p + 2] - q[2] as f32;
            let mut spill = |nx: usize, ny: usize, k: f32| {
                if nx < w && ny < h {
                    let q = (ny * w + nx) * 3;
                    buf[q] += er * k;
                    buf[q + 1] += eg * k;
                    buf[q + 2] += eb * k;
                }
            };
            if x + 1 < w {
                spill(x + 1, y, 7.0 / 16.0);
            }
            if y + 1 < h {
                if x > 0 {
                    spill(x - 1, y + 1, 3.0 / 16.0);
                }
                spill(x, y + 1, 5.0 / 16.0);
                if x + 1 < w {
                    spill(x + 1, y + 1, 1.0 / 16.0);
                }
            }
        }
    }
    out
}

/// 第 40 轮：自适应调色板 —— 从所有帧里均匀采样像素，中位切分（median cut）到最多 256 色。
/// 火焰 / 烟雾这类以少数色相为主的画面比固定色立方配色准得多，渐变过渡更顺、GIF 体积也更小。
pub fn build_adaptive_palette(frames: &[Vec<u8>], w: usize, h: usize) -> Vec<[u8; 3]> {
    let total_px: usize = frames.iter().map(|f| (f.len() / 3).min(w * h)).sum();
    if w == 0 || h == 0 || total_px == 0 {
        return make_palette();
    }
    let stride = (total_px / 40000).max(1);
    let mut samples: Vec<[u8; 3]> = Vec::with_capacity(42000);
    let mut seen = 0usize;
    'outer: for f in frames {
        let n = (f.len() / 3).min(w * h);
        for i in 0..n {
            if seen % stride == 0 {
                samples.push([f[i * 3], f[i * 3 + 1], f[i * 3 + 2]]);
                if samples.len() >= 48000 {
                    break 'outer;
                }
            }
            seen += 1;
        }
    }
    if samples.is_empty() {
        samples.push([0, 0, 0]);
    }
    let mut boxes: Vec<Vec<[u8; 3]>> = vec![samples];
    while boxes.len() < 256 {
        // 找「像素数 × 最大通道跨度」最大的可切分盒子
        let mut best: Option<(usize, u64, u8)> = None;
        for (bi, bx) in boxes.iter().enumerate() {
            if bx.len() < 2 {
                continue;
            }
            let (mut lo, mut hi) = ([255u8; 3], [0u8; 3]);
            for p in bx {
                for c in 0..3 {
                    lo[c] = lo[c].min(p[c]);
                    hi[c] = hi[c].max(p[c]);
                }
            }
            let mut span = [0u8; 3];
            for c in 0..3 {
                span[c] = hi[c] - lo[c];
            }
            let axis: u8 = if span[0] >= span[1] && span[0] >= span[2] {
                0
            } else if span[1] >= span[2] {
                1
            } else {
                2
            };
            let score = bx.len() as u64 * (span[axis as usize] as u64 + 1);
            if best.map_or(true, |(_, bs, _)| score > bs) {
                best = Some((bi, score, axis));
            }
        }
        let Some((bi, _, axis)) = best else { break };
        let mut bx = boxes.swap_remove(bi);
        bx.sort_by_key(|p| p[axis as usize]);
        let mid = bx.len() / 2;
        let right = bx.split_off(mid);
        boxes.push(bx);
        boxes.push(right);
    }
    let mut pal: Vec<[u8; 3]> = Vec::with_capacity(256);
    for bx in &boxes {
        if bx.is_empty() {
            continue;
        }
        let mut sum = [0u64; 3];
        for p in bx {
            for c in 0..3 {
                sum[c] += p[c] as u64;
            }
        }
        let n = bx.len() as f64;
        pal.push([
            ((sum[0] as f64) / n).round() as u8,
            ((sum[1] as f64) / n).round() as u8,
            ((sum[2] as f64) / n).round() as u8,
        ]);
    }
    while pal.len() < 256 {
        pal.push([0, 0, 0]);
    }
    pal.truncate(256);
    pal
}

/// 第 40 轮：调色板查表（5 bit/通道 32768 格缓存最近色），大量帧量化时不至于每像素都扫 256 色。
pub struct PalMap {
    pub pal: Vec<[u8; 3]>,
    lut: Vec<i16>,
}

impl PalMap {
    pub fn new(pal: Vec<[u8; 3]>) -> Self {
        Self {
            pal,
            lut: vec![-1; 32768],
        }
    }
    pub fn nearest(&mut self, r: u8, g: u8, b: u8) -> u8 {
        if self.pal.is_empty() {
            return 0;
        }
        let key = (((r >> 3) as usize) << 10) | (((g >> 3) as usize) << 5) | ((b >> 3) as usize);
        let c = self.lut[key];
        if c >= 0 {
            return c as u8;
        }
        let cr = ((r & 0xF8) | 4) as i32;
        let cg = ((g & 0xF8) | 4) as i32;
        let cb = ((b & 0xF8) | 4) as i32;
        let mut best = 0usize;
        let mut bd = i32::MAX;
        for (i, p) in self.pal.iter().enumerate() {
            let dr = cr - p[0] as i32;
            let dg = cg - p[1] as i32;
            let db = cb - p[2] as i32;
            let d = dr * dr + dg * dg + db * db;
            if d < bd {
                bd = d;
                best = i;
            }
        }
        let best = best.min(255);
        self.lut[key] = best as i16;
        best as u8
    }
}

/// 第 40 轮：用自适应调色板 + Floyd–Steinberg 抖动量化一帧。
pub fn quantize_dither_pal(rgb: &[u8], w: usize, h: usize, map: &mut PalMap) -> Vec<u8> {
    if w == 0 || h == 0 || rgb.len() < w * h * 3 {
        return Vec::new();
    }
    let mut buf: Vec<f32> = rgb[..w * h * 3].iter().map(|&v| v as f32).collect();
    let mut out = vec![0u8; w * h];
    for y in 0..h {
        for x in 0..w {
            let p = (y * w + x) * 3;
            let r = buf[p].clamp(0.0, 255.0).round() as u8;
            let g = buf[p + 1].clamp(0.0, 255.0).round() as u8;
            let b = buf[p + 2].clamp(0.0, 255.0).round() as u8;
            let idx = map.nearest(r, g, b);
            out[y * w + x] = idx;
            let q = map.pal[idx as usize];
            let er = buf[p] - q[0] as f32;
            let eg = buf[p + 1] - q[1] as f32;
            let eb = buf[p + 2] - q[2] as f32;
            let mut spill = |nx: usize, ny: usize, k: f32| {
                if nx < w && ny < h {
                    let q = (ny * w + nx) * 3;
                    buf[q] += er * k;
                    buf[q + 1] += eg * k;
                    buf[q + 2] += eb * k;
                }
            };
            if x + 1 < w {
                spill(x + 1, y, 7.0 / 16.0);
            }
            if y + 1 < h {
                if x > 0 {
                    spill(x - 1, y + 1, 3.0 / 16.0);
                }
                spill(x, y + 1, 5.0 / 16.0);
                if x + 1 < w {
                    spill(x + 1, y + 1, 1.0 / 16.0);
                }
            }
        }
    }
    out
}

/// 第 40 轮：在系统文件管理器里打开目录 / 文件（失败时静默忽略，不崩）。
pub fn reveal_in_explorer(path: &Path) {
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("explorer.exe").arg(path).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(path).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(path).spawn();
    }
}

/// 第 39 轮：把一帧 RGB 按倍数缩放输出尺寸（三角滤波，放大 / 缩小都平滑）。
/// 目标边长夹在 1–4096 像素；倍数非法按 1×。
pub fn scale_rgb(rgb: &[u8], w: usize, h: usize, scale: f32) -> (usize, usize, Vec<u8>) {
    let s = VfxExportCfg::clamp_scale(scale);
    if w == 0 || h == 0 || rgb.len() < w * h * 3 {
        return (0, 0, Vec::new());
    }
    let nw = ((w as f32 * s).round() as usize).clamp(1, 4096);
    let nh = ((h as f32 * s).round() as usize).clamp(1, 4096);
    if nw == w && nh == h {
        return (w, h, rgb[..w * h * 3].to_vec());
    }
    let src = image::RgbImage::from_raw(w as u32, h as u32, rgb[..w * h * 3].to_vec())
        .expect("帧尺寸与像素数对不上");
    let dst = image::imageops::resize(&src, nw as u32, nh as u32, image::imageops::FilterType::Triangle);
    (nw, nh, dst.into_raw())
}

/// 第 74 轮：把一帧 RGB 精确缩放到目标分辨率（视频分辨率预设用）。
pub fn resize_rgb_exact(
    rgb: &[u8],
    w: usize,
    h: usize,
    nw: usize,
    nh: usize,
) -> (usize, usize, Vec<u8>) {
    if w == 0 || h == 0 || nw == 0 || nh == 0 || rgb.len() < w * h * 3 {
        return (0, 0, Vec::new());
    }
    let nw = nw.clamp(1, 4096);
    let nh = nh.clamp(1, 4096);
    if nw == w && nh == h {
        return (w, h, rgb[..w * h * 3].to_vec());
    }
    let src = image::RgbImage::from_raw(w as u32, h as u32, rgb[..w * h * 3].to_vec())
        .expect("帧尺寸与像素数对不上");
    let dst = image::imageops::resize(&src, nw as u32, nh as u32, image::imageops::FilterType::Triangle);
    (nw, nh, dst.into_raw())
}

/// 写一张 PNG（RGB）。
pub fn write_png(path: &Path, rgb: &[u8], w: usize, h: usize) -> Result<(), String> {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p).map_err(|e| format!("建目录失败：{e}"))?;
    }
    let buf = image::RgbImage::from_raw(w as u32, h as u32, rgb.to_vec())
        .ok_or_else(|| "帧尺寸与像素数对不上".to_string())?;
    buf.save(path).map_err(|e| format!("写 PNG 失败：{e}"))
}

/// 把所有帧编码成循环播放的 GIF89a；返回写出的字节数。
pub fn write_gif(
    path: &Path,
    frames_rgb: &[Vec<u8>],
    w: usize,
    h: usize,
    delay_cs: u16,
) -> Result<u64, String> {
    if frames_rgb.is_empty() || w == 0 || h == 0 {
        return Err("没有可编码的帧".into());
    }
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p).map_err(|e| format!("建目录失败：{e}"))?;
    }
    // 第 40 轮：自适应 256 色调色板（从整段画面采样中位切分）+ 每帧 Floyd–Steinberg 抖动
    let pal = build_adaptive_palette(frames_rgb, w, h);
    let flat: Vec<u8> = pal.iter().flat_map(|c| c.iter().copied()).collect();
    let mut pmap = PalMap::new(pal);
    let f = std::fs::File::create(path).map_err(|e| format!("建 GIF 文件失败：{e}"))?;
    let mut enc = gif::Encoder::new(std::io::BufWriter::new(f), w as u16, h as u16, &flat)
        .map_err(|e| format!("GIF 编码器初始化失败：{e}"))?;
    enc.set_repeat(gif::Repeat::Infinite)
        .map_err(|e| format!("写循环标记失败：{e}"))?;
    for rgb in frames_rgb {
        if rgb.len() != w * h * 3 {
            return Err("帧尺寸不一致".into());
        }
        let idx = quantize_dither_pal(rgb, w, h, &mut pmap);
        if idx.len() != w * h {
            return Err("帧尺寸不一致".into());
        }
        let mut frame = gif::Frame::from_indexed_pixels(w as u16, h as u16, idx, None);
        frame.delay = delay_cs.max(2);
        frame.dispose = gif::DisposalMethod::Background;
        enc.write_frame(&frame)
            .map_err(|e| format!("写 GIF 帧失败：{e}"))?;
    }
    drop(enc);
    let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    Ok(size)
}

/// 在 `EditorApp::update` 顶部调用：推进导出任务（发截屏请求 / 收帧 / 写盘 / 完成提示）。
pub fn vfx_export_poll(app: &mut crate::app::EditorApp, ctx: &egui::Context) {
    let Some(job) = app.vfx.export_job.as_mut() else {
        return;
    };
    if job.pending {
        // 收这一帧：整窗截图 → 裁视口
        let shot = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        let Some(img) = shot else {
            ctx.request_repaint();
            return;
        };
        let ppp = ctx.pixels_per_point();
        let rect = app.vfx.vp_rect;
        let (cw, ch, crgb) = crop_viewport(&img, rect, ppp);
        // 第 40 轮：按画幅预设 + 裁剪框中心裁出目标画幅
        let (cw, ch, crgb) = crop_aspect_rgb(&crgb, cw, ch, job.aspect, job.crop_cx, job.crop_cy);
        // 第 74 轮：分辨率预设精确缩放；否则沿用第 39 轮尺寸倍数
        let (fw, fh, rgb) = match res_dims(job.res) {
            Some((rw, rh)) => resize_rgb_exact(&crgb, cw, ch, rw, rh),
            None if (job.scale - 1.0).abs() > 1e-3 => scale_rgb(&crgb, cw, ch, job.scale),
            None => (cw, ch, crgb),
        };
        job.pending = false;
        job.fw = fw;
        job.fh = fh;
        let idx = job.done;
        // 第 40 轮：第一帧出来后才知道实际输出宽高 → 文件名带尺寸与帧率
        if idx == 0 {
            job.stem = export_stem(&job.base_stem, fw, fh, job.fps);
        }
        let mut fail: Option<String> = None;
        // 第 74 轮：MP4 / WebM —— 第一帧出来后启动 ffmpeg，后续帧直接写 stdin
        if is_video_format(job.format) {
            if job.video.is_none() {
                let path = job.video_path();
                match VideoPipe::spawn(
                    &job.ffmpeg,
                    job.format,
                    fw,
                    fh,
                    job.fps,
                    job.bitrate_kbps,
                    &path,
                ) {
                    Ok(v) => job.video = Some(v),
                    Err(e) => fail = Some(e),
                }
            }
            if fail.is_none() {
                if let Some(v) = job.video.as_mut() {
                    if let Err(e) = v.write_frame(&rgb) {
                        fail = Some(e);
                    }
                }
            }
        }
        // PNG 序列帧：边截边写，不等全部截完
        if fail.is_none() && (job.format == 1 || job.format == 2) {
            let path = job.png_dir().join(format!("frame_{:04}.png", idx + 1));
            if let Err(e) = write_png(&path, &rgb, fw, fh) {
                fail = Some(e);
            }
        }
        if fail.is_none() && (job.format == 0 || job.format == 2) {
            job.frames_rgb.push(rgb);
        }
        if let Some(e) = fail {
            let stem = job.stem.clone();
            if let Some(mut j) = app.vfx.export_job.take() {
                j.abort_video();
            }
            app.toast(format!("导出失败（{stem}）：{e}"));
            return;
        }
        job.done += 1;
        if job.done >= job.total {
            // 收尾：写 GIF / 收视频 / 汇总提示
            let msg;
            let stem = job.stem.clone();
            let total = job.total;
            let fmt = job.format;
            let fps = job.fps;
            let (fw, fh) = (job.fw, job.fh);
            let bitrate = job.bitrate_kbps;
            let video_path = job.video_path();
            let mut gif_info = String::new();
            let mut video_info = String::new();
            let mut err: Option<String> = None;
            if fmt == 0 || fmt == 2 {
                let delay = ((100.0 / fps.max(1) as f32).round() as u16).max(2);
                let frames = std::mem::take(&mut job.frames_rgb);
                match write_gif(&job.gif_path(), &frames, fw, fh, delay) {
                    Ok(bytes) => {
                        gif_info = format!(
                            "{}（{}×{} · {} 帧 · {:.0} fps · {:.1} KB）",
                            job.gif_path().display(),
                            fw,
                            fh,
                            total,
                            fps,
                            bytes as f32 / 1024.0
                        );
                    }
                    Err(e) => err = Some(e),
                }
            }
            if is_video_format(fmt) {
                match job.video.take() {
                    Some(v) => match v.finish() {
                        Ok(bytes) => {
                            video_info = format!(
                                "{}（{}×{} · {} 帧 · {:.0} fps · {:.1} Mbps · {:.1} MB）",
                                video_path.display(),
                                fw,
                                fh,
                                total,
                                fps,
                                bitrate as f32 / 1000.0,
                                bytes as f32 / 1_048_576.0
                            );
                        }
                        Err(e) => err = Some(e),
                    },
                    None => err = Some("视频编码没有启动".into()),
                }
            }
            let png_dir = job.png_dir();
            let gif_path = job.gif_path();
            let dir_done = job.dir.clone();
            app.vfx.export_job = None;
            if let Some(e) = err {
                app.toast(format!("导出失败（{stem}）：{e}"));
                return;
            }
            let copy_path = if is_video_format(fmt) {
                video_path.clone()
            } else if fmt == 0 || fmt == 2 {
                gif_path.clone()
            } else {
                png_dir.clone()
            };
            msg = match fmt {
                0 => format!("已导出 GIF 动图 → {gif_info}"),
                1 => format!(
                    "已导出 {} 张 PNG 序列帧（{}×{} · {:.0} fps）→ {}",
                    total,
                    fw,
                    fh,
                    fps,
                    png_dir.display()
                ),
                2 => format!(
                    "已导出 GIF 动图 + {} 张 PNG 序列帧 → {} ｜ PNG 在 {}",
                    total,
                    gif_info,
                    png_dir.display()
                ),
                3 => format!("已导出 MP4 视频 → {video_info}"),
                _ => format!("已导出 WebM 视频 → {video_info}"),
            };
            app.vfx.last_export = Some(ExportDone {
                summary: msg.clone(),
                open_dir: dir_done,
                copy_path,
            });
            app.toast(format!("{msg} · 导出面板可打开文件夹 / 复制路径"));
            ctx.request_repaint();
            return;
        }
        // 下一帧：等 1 帧让新时间点的画面先画出来，再由 poll 发下一次截屏
        job.wait = 1;
        let t = job.frame_time(job.done);
        app.vfx.time = t;
        ctx.request_repaint();
        return;
    }
    if job.wait > 0 {
        job.wait -= 1;
        ctx.request_repaint();
        return;
    }
    // 第 48 轮：贴图改由后台线程解码——还有贴图没解好就先等它（预约重绘），
    // 否则这一帧截出来会少几层（比如刚选中多层引擎特效就立刻点导出）。
    if crate::tex_cache::pending_count() > 0 {
        ctx.request_repaint();
        return;
    }
    // 发截屏请求（这一帧 UI 已按当前 time 画好）
    job.pending = true;
    ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
    ctx.request_repaint();
}

/// 单测用：把一帧 RGBA 缓冲区（w×h）裁成 viewport 的 RGB。
#[cfg(test)]
pub fn crop_rgba_rect(
    raw: &[u8],
    iw: usize,
    ih: usize,
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
) -> (usize, usize, Vec<u8>) {
    let x1 = x1.min(iw);
    let y1 = y1.min(ih);
    let w = x1.saturating_sub(x0);
    let h = y1.saturating_sub(y0);
    let mut rgb = Vec::with_capacity(w * h * 3);
    for y in y0..y1 {
        for x in x0..x1 {
            let p = (y * iw + x) * 4;
            if p + 2 < raw.len() {
                rgb.push(raw[p]);
                rgb.push(raw[p + 1]);
                rgb.push(raw[p + 2]);
            }
        }
    }
    (w, h, rgb)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_quantize_crop_and_gif_writer_roundtrip() {
        // 256 色板：216 色立方 + 40 灰
        let pal = make_palette();
        assert_eq!(pal.len(), 256);
        assert_eq!(pal[0], [0, 0, 0]);
        assert_eq!(pal[180], [255, 0, 0]);
        assert_eq!(pal[216], [0, 0, 0]);
        assert_eq!(pal[255], [255, 255, 255]);
        // 量化：黑 / 白走灰阶，纯红走色立方，长度 = 像素数
        let rgb = vec![0u8, 0, 0, 255, 255, 255, 255, 0, 0, 250, 246, 240];
        let idx = quantize(&rgb, &pal);
        assert_eq!(idx.len(), 4);
        assert_eq!(idx[0], 216);
        assert_eq!(idx[1], 255);
        assert_eq!(idx[2], 180);
        // 近灰像素走灰阶（r/g/b 相差 < 14）
        assert!(idx[3] >= 216);

        // 裁剪：5×4 整窗图里裁 (1,1)-(4,3) → 3×2，像素原样
        let mut raw = Vec::new();
        for y in 0..4u8 {
            for x in 0..5u8 {
                raw.extend_from_slice(&[x * 10, y * 10, 7, 255]);
            }
        }
        let (w, h, out) = crop_rgba_rect(&raw, 5, 4, 1, 1, 4, 3);
        assert_eq!((w, h), (3, 2));
        assert_eq!(out.len(), 3 * 2 * 3);
        assert_eq!(&out[0..3], &[10, 10, 7]);
        assert_eq!(&out[(1 * 3 + 2) * 3..(1 * 3 + 2) * 3 + 3], &[30, 20, 7]);
        // 越界裁剪自动夹回
        let (w2, h2, _) = crop_rgba_rect(&raw, 5, 4, 4, 3, 99, 99);
        assert_eq!((w2, h2), (1, 1));

        // ColorImage → crop_viewport（像素比 1.0 / 2.0）
        let img = egui::ColorImage::new([4, 4], egui::Color32::from_rgb(9, 8, 7));
        let rect = egui::Rect::from_min_size(egui::pos2(1.0, 1.0), egui::vec2(2.0, 2.0));
        let (vw, vh, vrgb) = crop_viewport(&img, rect, 1.0);
        assert_eq!((vw, vh), (2, 2));
        assert_eq!(&vrgb[0..3], &[9, 8, 7]);
        // 像素比 2.0：4×4 物理像素里取 (2,2)-(6,6) → 夹到 2×2
        let (vw2, vh2, _) = crop_viewport(&img, rect, 2.0);
        assert_eq!((vw2, vh2), (2, 2));
        // 空矩形退化为整图
        let (vw3, vh3, _) = crop_viewport(&img, egui::Rect::NOTHING, 1.0);
        assert_eq!((vw3, vh3), (4, 4));

        // PNG 写盘 → 读回尺寸一致
        let dir = std::env::temp_dir().join(format!("trit-vfx-export-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (fw, fh) = (8usize, 6usize);
        let f0: Vec<u8> = (0..fw * fh * 3).map(|i| (i * 7 % 256) as u8).collect();
        let png = dir.join("frames/frame_0001.png");
        write_png(&png, &f0, fw, fh).unwrap();
        let back = image::open(&png).unwrap().to_rgb8();
        assert_eq!(back.dimensions(), (8, 6));

        // GIF 写盘 → 用 gif 解码器读回：2 帧、尺寸一致、循环标记存在
        let f1: Vec<u8> = (0..fw * fh * 3).map(|i| 255 - (i * 5 % 256) as u8).collect();
        let gifp = dir.join("fire.gif");
        let bytes = write_gif(&gifp, &[f0.clone(), f1.clone()], fw, fh, 8).unwrap();
        assert!(bytes > 30, "gif 太小：{bytes}");
        let head = std::fs::read(&gifp).unwrap();
        assert_eq!(&head[0..6], b"GIF89a");
        let mut opts = gif::DecodeOptions::new();
        opts.set_color_output(gif::ColorOutput::Indexed);
        let mut dec = opts.read_info(std::io::Cursor::new(head.clone())).unwrap();
        let mut n = 0;
        while let Some(frame) = dec.read_next_frame().unwrap() {
            assert_eq!((frame.width, frame.height, frame.delay), (8, 6, 8));
            n += 1;
        }
        assert_eq!(n, 2);
        // 空帧 → 报错而不是崩
        assert!(write_gif(&dir.join("empty.gif"), &[], fw, fh, 8).is_err());

        // 配置夹紧：时长 0.05→0.2、60→30；帧率 3→6、99→30；帧数上限 240
        let mut c = VfxExportCfg::default();
        c.seconds = 0.05;
        assert!((VfxExportCfg::clamp_seconds(c.seconds) - 0.2).abs() < 1e-6);
        c.seconds = 60.0;
        c.fps = 99;
        assert_eq!(VfxExportCfg::clamp_fps(c.fps), 30);
        assert_eq!(c.frame_count(), 240);
        c.fps = 3;
        c.seconds = 1.0;
        assert_eq!(VfxExportCfg::clamp_fps(c.fps), 6);
        assert_eq!(c.frame_count(), 6);
        c.fps = 12;
        c.seconds = 1.0;
        assert_eq!(c.frame_count(), 12);
        c.seconds = f32::NAN;
        assert!((VfxExportCfg::clamp_seconds(c.seconds) - 1.2).abs() < 1e-6);
        // 输出目录：空 → 数据目录/exports；填了 → 原样
        c.dir = String::new();
        assert!(c.out_dir().ends_with("exports"));
        c.dir = "D:/tmp/xx".into();
        assert_eq!(c.out_dir(), PathBuf::from("D:/tmp/xx"));

        // 第 39 轮：GIF 抖动量化 —— 长度 = 像素数、索引合法、同一输入结果确定、渐变上覆盖多档
        let grad: Vec<u8> = (0..48u32)
            .flat_map(|i| {
                let v = (i * 5) as u8;
                [v, 0, 0]
            })
            .collect();
        let idx_d = quantize_dither(&grad, 48, 1);
        assert_eq!(idx_d.len(), 48);
        assert!(idx_d.iter().all(|&i| (i as usize) < 256));
        let uniq: std::collections::BTreeSet<u8> = idx_d.iter().copied().collect();
        assert!(uniq.len() >= 3, "抖动后应有多个色阶：{uniq:?}");
        assert_eq!(idx_d, quantize_dither(&grad, 48, 1));
        assert!(quantize_dither(&[], 0, 0).is_empty());

        // 第 39 轮：尺寸倍数 —— 2× / 0.5× 尺寸正确、1× 原样、非法按 1×、倍数夹紧
        let (sw, sh, s2) = scale_rgb(&f0, 8, 6, 2.0);
        assert_eq!((sw, sh), (16, 12));
        assert_eq!(s2.len(), 16 * 12 * 3);
        let (sw, sh, _) = scale_rgb(&f0, 8, 6, 0.5);
        assert_eq!((sw, sh), (4, 3));
        let (_, _, same) = scale_rgb(&f0, 8, 6, 1.0);
        assert_eq!(same, f0);
        let (sw, sh, _) = scale_rgb(&f0, 8, 6, f32::NAN);
        assert_eq!((sw, sh), (8, 6));
        assert!((VfxExportCfg::clamp_scale(99.0) - 3.0).abs() < 1e-6);
        assert!((VfxExportCfg::clamp_scale(0.01) - 0.25).abs() < 1e-6);
        assert!((VfxExportCfg::clamp_scale(f32::NAN) - 1.0).abs() < 1e-6);
        assert!((VfxExportCfg::default().scale - 1.0).abs() < 1e-6);
        assert!((c.scale - 1.0).abs() < 1e-6);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn s40_export_stem_cfg_crop_and_adaptive_palette() {
        // 文件名带尺寸 / 帧率，避免不同设置互相重名覆盖
        assert_eq!(export_stem("fire", 804, 448, 24), "fire_804x448_24fps");
        assert_eq!(export_stem("vfx", 640, 640, 12), "vfx_640x640_12fps");
        assert_ne!(
            export_stem("fire", 640, 360, 12),
            export_stem("fire", 640, 360, 24)
        );

        // 导出配置落盘往返；坏档回落默认
        let dir = std::env::temp_dir().join(format!("trit-vfx-s40-export-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cfg_path = dir.join("nested/export_cfg.toml");
        let mut c = VfxExportCfg::default();
        c.open = true;
        c.format = 2;
        c.fps = 24;
        c.seconds = 1.25;
        c.scale = 1.5;
        c.dir = "D:/tmp/s40-out".into();
        c.aspect = 2; // 9:16
        c.crop_cx = 0.62;
        c.crop_cy = 0.37;
        c.res = 1; // 1080p
        c.bitrate_kbps = 16000;
        c.ffmpeg = "C:/tools/ffmpeg.exe".into();
        c.save_to(&cfg_path).unwrap();
        let text = std::fs::read_to_string(&cfg_path).unwrap();
        assert!(
            text.contains("aspect")
                && text.contains("crop_cx")
                && text.contains("res = 1")
                && text.contains("bitrate_kbps = 16000")
                && text.contains("ffmpeg = C:/tools/ffmpeg.exe"),
            "配置应写出画幅/裁剪/分辨率/码率/ffmpeg：{text}"
        );
        let back = VfxExportCfg::load_from(&cfg_path);
        assert!(!back.open, "面板开合态不落盘，启动时默认收起");
        assert_eq!(back.format, 2);
        assert_eq!(back.fps, 24);
        assert!((back.seconds - 1.25).abs() < 1e-5);
        assert!((back.scale - 1.5).abs() < 1e-5);
        assert_eq!(back.dir, "D:/tmp/s40-out");
        assert_eq!(back.aspect, 2);
        assert!((back.crop_cx - 0.62).abs() < 1e-5);
        assert!((back.crop_cy - 0.37).abs() < 1e-5);
        assert_eq!(back.res, 1);
        assert_eq!(back.bitrate_kbps, 16000);
        assert_eq!(back.ffmpeg, "C:/tools/ffmpeg.exe");
        assert_eq!(c.to_text(), back.to_text(), "配置文本往返应稳定");
        // 越界 / 乱写的值夹回合法范围，不崩
        let dirty = "format = 99\nfps = 999\nseconds = -5\nscale = 99\naspect = 77\ncrop_cx = 9\ncrop_cy = -4\nres = 88\nbitrate_kbps = 1\n";
        let d = VfxExportCfg::from_text(dirty);
        assert_eq!(d.format, 4);
        assert_eq!(d.fps, 30);
        assert!((d.seconds - 0.2).abs() < 1e-5);
        assert!((d.scale - 3.0).abs() < 1e-5);
        assert!(d.aspect <= 3, "画幅编号应夹到 0..=3：{}", d.aspect);
        assert_eq!((d.crop_cx, d.crop_cy), (1.0, 0.0), "越界裁剪中心应夹到 0–1");
        assert_eq!(d.res, 4);
        assert_eq!(d.bitrate_kbps, 500);
        // 非数字裁剪中心回落居中；缺省新字段回默认
        let d2 = VfxExportCfg::from_text("crop_cx = abc\ncrop_cy = NaN\n");
        assert_eq!((d2.crop_cx, d2.crop_cy), (0.5, 0.5));
        assert_eq!((d2.res, d2.bitrate_kbps, d2.ffmpeg.as_str()), (0, 8000, ""));
        // 分辨率预设：名称 / 精确尺寸 / 锁定画幅
        assert_eq!(res_dims(0), None);
        assert_eq!(res_dims(1), Some((1920, 1080)));
        assert_eq!(res_dims(2), Some((1280, 720)));
        assert_eq!(res_dims(3), Some((1080, 1920)));
        assert_eq!(res_dims(4), Some((1080, 1080)));
        assert_eq!((res_aspect(1), res_aspect(2), res_aspect(3), res_aspect(4)), (1, 1, 2, 3));
        assert_eq!(VfxExportCfg::clamp_bitrate(0), 8000);
        assert_eq!(VfxExportCfg::clamp_bitrate(999_999), 50_000);
        // 精确缩放：目标尺寸准确、像素数正确
        let f0: Vec<u8> = (0..8 * 6 * 3).map(|i| (i * 7) as u8).collect();
        let (rw, rh, rpx) = resize_rgb_exact(&f0, 8, 6, 64, 48);
        assert_eq!((rw, rh, rpx.len()), (64, 48, 64 * 48 * 3));
        let (rw, rh, same) = resize_rgb_exact(&f0, 8, 6, 8, 6);
        assert_eq!((rw, rh), (8, 6));
        assert_eq!(same, f0);
        // FFmpeg 参数：MP4 用 libx264，WebM 用 libvpx-vp9，都从 stdin 读 rgb24 且带码率
        let mp4_args = ffmpeg_args(3, 1920, 1080, 30, 8000, Path::new("D:/out/a.mp4"));
        let s = mp4_args.join(" ");
        assert!(s.contains("rawvideo") && s.contains("rgb24") && s.contains("1920x1080"), "{s}");
        assert!(s.contains("libx264") && s.contains("-b:v 8000k") && s.contains("+faststart"), "{s}");
        let webm_args = ffmpeg_args(4, 1280, 720, 24, 16000, Path::new("D:/out/a.webm"));
        let s2 = webm_args.join(" ");
        assert!(s2.contains("libvpx-vp9") && s2.contains("-b:v 16000k") && s2.contains("a.webm"), "{s2}");
        assert!(!s2.contains("libx264"), "{s2}");
        // ffmpeg 查找：手填存在的文件优先；乱填不存在路径不会命中
        let fake_ff = dir.join("my-ffmpeg.exe");
        std::fs::write(&fake_ff, b"fake").unwrap();
        assert_eq!(find_ffmpeg(fake_ff.to_str().unwrap()), Some(fake_ff.clone()));
        assert_ne!(find_ffmpeg("Z:/nope/ffmpeg-nope.exe"), Some(PathBuf::from("Z:/nope/ffmpeg-nope.exe")));
        let _ = &fake_ff;
        // 缺文件 → 默认
        let missing = VfxExportCfg::load_from(&dir.join("no-such.toml"));
        assert!(!missing.open);
        assert_eq!(missing.fps, 24);
        assert_eq!(missing.aspect, 0);
        assert!((missing.crop_cx - 0.5).abs() < 1e-6);
        assert!((missing.crop_cy - 0.5).abs() < 1e-6);
        assert_eq!(VfxExportCfg::clamp_crop(f32::NAN), 0.5);
        assert_eq!(VfxExportCfg::clamp_crop(2.0), 1.0);
        assert_eq!(VfxExportCfg::clamp_crop(-1.0), 0.0);

        // 画幅裁剪矩形：16:9 / 9:16 / 1:1 / 原始 / 偏移中心
        assert_eq!(aspect_crop_rect(800, 600, 1, 0.5, 0.5), (0, 75, 800, 450));
        assert_eq!(aspect_crop_rect(800, 600, 2, 0.5, 0.5), (231, 0, 338, 600));
        // 裁剪中心是「框中心在画面里的位置」，靠近边缘时框被夹在画面内
        assert_eq!(aspect_crop_rect(800, 600, 3, 0.5, 0.5), (100, 0, 600, 600));
        assert_eq!(aspect_crop_rect(800, 600, 3, 0.75, 0.5), (200, 0, 600, 600));
        assert_eq!(aspect_crop_rect(800, 600, 3, 0.25, 0.5), (0, 0, 600, 600));
        assert_eq!(aspect_crop_rect(800, 600, 2, 0.75, 0.5), (431, 0, 338, 600));
        assert_eq!(aspect_crop_rect(800, 600, 0, 0.2, 0.8), (0, 0, 800, 600));
        assert_eq!(aspect_crop_rect(800, 600, 1, 0.5, 0.0), (0, 0, 800, 450));
        assert_eq!(aspect_crop_rect(800, 600, 1, 0.5, 1.0), (0, 150, 800, 450));
        assert_eq!(aspect_crop_rect(0, 600, 1, 0.5, 0.5), (0, 0, 0, 0));
        // 裁剪中心越界自动夹紧
        assert_eq!(aspect_crop_rect(800, 600, 3, 5.0, -2.0), (200, 0, 600, 600));

        // 像素裁剪：6×4 每像素编码 (x,y,7)
        let mut raw = Vec::new();
        for y in 0..4usize {
            for x in 0..6usize {
                raw.extend_from_slice(&[x as u8 * 10, y as u8 * 10, 7]);
            }
        }
        let (cw, ch, cout) = crop_aspect_rgb(&raw, 6, 4, 3, 0.0, 0.5);
        assert_eq!((cw, ch), (4, 4));
        assert_eq!(cout.len(), 4 * 4 * 3);
        assert_eq!(&cout[0..3], &[0, 0, 7]);
        assert_eq!(&cout[(3 * 4 + 3) * 3..(3 * 4 + 3) * 3 + 3], &[30, 30, 7]);
        let (cw2, ch2, cout2) = crop_aspect_rgb(&raw, 6, 4, 3, 1.0, 0.5);
        assert_eq!((cw2, ch2), (4, 4));
        assert_eq!(&cout2[0..3], &[20, 0, 7], "右对齐裁剪应从 x=2 起");
        // 原始画幅原样返回
        let (ow, oh, same) = crop_aspect_rgb(&raw, 6, 4, 0, 0.1, 0.9);
        assert_eq!((ow, oh), (6, 4));
        assert_eq!(same, raw);
        // 空输入不崩
        assert_eq!(crop_aspect_rgb(&[], 0, 0, 1, 0.5, 0.5), (0, 0, Vec::new()));

        // 视口裁剪框与像素算法一致
        let vp = egui::Rect::from_min_size(egui::pos2(100.0, 40.0), egui::vec2(800.0, 600.0));
        let r1 = aspect_rect_in_vp(vp, 1, 0.5, 0.5);
        assert!((r1.left() - 100.0).abs() < 1e-3 && r1.right() - 900.0 < 1e-3);
        assert!((r1.top() - 115.0).abs() < 1e-3 && (r1.height() - 450.0).abs() < 1e-3);
        let r2 = aspect_rect_in_vp(vp, 2, 0.5, 0.5);
        assert!((r2.left() - 331.0).abs() < 0.6, "9:16 左边界 {}", r2.left());
        assert!((r2.width() - 338.0).abs() < 0.6, "9:16 宽 {}", r2.width());
        assert!((r2.top() - 40.0).abs() < 1e-3 && (r2.height() - 600.0).abs() < 1e-3);
        let r3 = aspect_rect_in_vp(vp, 3, 0.75, 0.5);
        assert!((r3.left() - 300.0).abs() < 0.6, "1:1 靠右边时左边界 {}", r3.left());
        assert!((r3.width() - 600.0).abs() < 0.6);

        // 自适应 256 色调色板：红 / 蓝两块主色都能找到近色，数量固定 256
        let (pw, ph) = (12usize, 8usize);
        let mut frames = Vec::new();
        for f in 0..4 {
            let mut fr = Vec::with_capacity(pw * ph * 3);
            for y in 0..ph {
                for x in 0..pw {
                    if x < pw / 2 {
                        fr.extend_from_slice(&[
                            (210 - f * 4) as u8,
                            (40 + y * 2) as u8,
                            30u8,
                        ]);
                    } else {
                        fr.extend_from_slice(&[
                            25u8,
                            (50 + f * 3) as u8,
                            (200 - y * 3) as u8,
                        ]);
                    }
                }
            }
            frames.push(fr);
        }
        let pal = build_adaptive_palette(&frames, pw, ph);
        assert_eq!(pal.len(), 256, "调色板必须正好 256 色");
        let near = |t: [u8; 3]| {
            pal.iter()
                .map(|p| {
                    (p[0] as i32 - t[0] as i32).pow(2)
                        + (p[1] as i32 - t[1] as i32).pow(2)
                        + (p[2] as i32 - t[2] as i32).pow(2)
                })
                .min()
                .unwrap()
        };
        assert!(near([200, 50, 30]) < 900, "调色板应贴近左半红块，最近距离平方 {}", near([200, 50, 30]));
        assert!(near([25, 56, 190]) < 900, "调色板应贴近右半蓝块，最近距离平方 {}", near([25, 56, 190]));
        assert!(near([230, 230, 230]) > 900, "没出现过的颜色没必要占位");
        assert_eq!(build_adaptive_palette(&[], pw, ph).len(), 256, "空输入回落固定色板仍 256 色");

        // 查表 + 抖动量化：输出长度正确、索引合法、深色块归到近色、结果确定
        let mut map = PalMap::new(pal.clone());
        let i = map.nearest(200, 50, 30) as usize;
        assert!(i < 256);
        let p = pal[i];
        assert!(p[0] > 140 && p[2] < 100, "红块最近色不应偏成别的颜色：{p:?}");
        let q = quantize_dither_pal(&frames[0], pw, ph, &mut map);
        assert_eq!(q.len(), pw * ph);
        assert!(q.iter().all(|&i| (i as usize) < pal.len()));
        let mut map2 = PalMap::new(pal.clone());
        let q2 = quantize_dither_pal(&frames[0], pw, ph, &mut map2);
        assert_eq!(q, q2, "同一输入 + 调色板结果应确定");
        let left_red = q[0] as usize;
        let right_blue = q[pw - 1] as usize;
        assert!(pal[left_red][0] > pal[left_red][2], "左半应更红：{:?}", pal[left_red]);
        assert!(pal[right_blue][2] > pal[right_blue][0], "右半应更蓝：{:?}", pal[right_blue]);
        // 空 / 非法尺寸返回空
        assert!(quantize_dither_pal(&[], 0, 0, &mut map).is_empty());

        // 第 40 轮动画 GIF 用自适应调色板写盘后仍能被解码、帧数正确
        let f0 = frames[0].clone();
        let f1 = frames[1].clone();
        let gifp = dir.join("fire_12x8_12fps.gif");
        let n = write_gif(&gifp, &[f0.clone(), f1.clone()], pw, ph, 8).unwrap();
        assert!(n > 30, "自适应 GIF 太小：{n}");
        let bytes = std::fs::read(&gifp).unwrap();
        assert_eq!(&bytes[0..6], b"GIF89a");
        let mut opts = gif::DecodeOptions::new();
        opts.set_color_output(gif::ColorOutput::Indexed);
        let mut dec = opts.read_info(std::io::Cursor::new(bytes)).unwrap();
        let mut cnt = 0;
        while let Some(frame) = dec.read_next_frame().unwrap() {
            assert_eq!((frame.width, frame.height), (pw as u16, ph as u16));
            cnt += 1;
        }
        assert_eq!(cnt, 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn s74_video_export_pipe_mp4_webm() {
        let Some(ff) = find_ffmpeg("") else {
            eprintln!("[s74] 跳过真实编码测试：系统没有 ffmpeg");
            return;
        };
        let dir = std::env::temp_dir().join(format!("trit-vfx-s74-video-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (w, h, n) = (64usize, 48usize, 6usize);
        let mut frames = Vec::new();
        for i in 0..n {
            let mut fr = Vec::with_capacity(w * h * 3);
            for y in 0..h {
                for x in 0..w {
                    fr.extend_from_slice(&[
                        ((x + i * 7) * 255 / w) as u8,
                        ((y + i * 5) * 255 / h) as u8,
                        ((i * 40) % 255) as u8,
                    ]);
                }
            }
            frames.push(fr);
        }
        for (fmt, ext, magic) in [
            (3u8, "mp4", b"ftyp".as_slice()),
            (4u8, "webm", b"\x1A\x45\xDF\xA3".as_slice()),
        ] {
            let path = dir.join(format!("test.{ext}"));
            let mut pipe = VideoPipe::spawn(&ff, fmt, w, h, 24, 4000, &path).unwrap();
            for fr in &frames {
                pipe.write_frame(fr).unwrap();
            }
            let bytes = pipe.finish().unwrap();
            assert!(bytes > 200, "{ext} 文件太小：{bytes}");
            let data = std::fs::read(&path).unwrap();
            let at = if fmt == 3 { 4 } else { 0 };
            assert_eq!(&data[at..at + magic.len()], magic, "{ext} 文件头不对");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}