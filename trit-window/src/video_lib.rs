//! Decoded video library for the editor timeline and exhibit hall.
//!
//! Files under `<assets>/videos` (`.avi`, `.gif`, `.apng`, `.y4m`) are decoded
//! through the headless `trit-video` crate and kept as bounded RGBA frame
//! sets with cached fit/fill thumbnails. The library never decodes on the
//! render thread; imports happen on explicit user actions (startup scan,
//! drag-and-drop, or the built-in demo fallback).

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use trit_video::{
    DecodedVideo, MAX_VIDEO_INPUT_BYTES, VideoError, VideoFrame, VideoInfo, VideoThumb,
};

/// Subdirectory under the asset root scanned for videos.
pub const VIDEO_DIR: &str = "videos";
/// File extensions handled by [`is_video_path`].
pub const VIDEO_EXTENSIONS: [&str; 4] = ["avi", "gif", "apng", "y4m"];

/// Whether `path` has a supported video extension.
pub fn is_video_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            VIDEO_EXTENSIONS
                .iter()
                .any(|candidate| candidate.eq_ignore_ascii_case(ext))
        })
}

/// Lightweight metadata snapshot of an imported video.
#[derive(Clone, Debug, PartialEq)]
pub struct VideoSummary {
    /// Stable library id (used by timeline `video` clips).
    pub id: String,
    /// Display name (file stem).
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
    /// Codec label (`gif`/`apng`/`mjpeg`/`raw_rgb`/`y4m`).
    pub codec: &'static str,
    /// Container label (`gif`/`png`/`avi`/`y4m`).
    pub container: &'static str,
    /// True when frames carry transparency.
    pub has_alpha: bool,
    /// True when the source loops indefinitely.
    pub looped: bool,
    /// Source path (empty for the built-in demo).
    pub source: String,
}

/// One decoded video asset with cached thumbnails.
pub struct VideoAsset {
    /// Stable library id.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Source file path, when imported from disk.
    pub path: Option<PathBuf>,
    video: DecodedVideo,
    thumbnails: RefCell<HashMap<(usize, u32, u32, bool), VideoThumb>>,
}

impl std::fmt::Debug for VideoAsset {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VideoAsset")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("path", &self.path)
            .field("info", self.video.info())
            .finish()
    }
}

impl Clone for VideoAsset {
    fn clone(&self) -> Self {
        Self {
            id: self.id.clone(),
            name: self.name.clone(),
            path: self.path.clone(),
            video: self.video.clone(),
            thumbnails: RefCell::new(self.thumbnails.borrow().clone()),
        }
    }
}

impl VideoAsset {
    /// Decoded metadata.
    pub fn info(&self) -> &VideoInfo {
        self.video.info()
    }

    /// Summary snapshot for UI catalogs and status lines.
    pub fn summary(&self) -> VideoSummary {
        let info = self.video.info();
        VideoSummary {
            id: self.id.clone(),
            name: self.name.clone(),
            width: info.width,
            height: info.height,
            frame_count: info.frame_count,
            fps: info.fps,
            duration_s: info.duration_s,
            codec: info.codec.label(),
            container: info.container.label(),
            has_alpha: info.has_alpha,
            looped: info.looped,
            source: self
                .path
                .as_ref()
                .map(|path| path.display().to_string())
                .unwrap_or_else(|| "内置演示".to_owned()),
        }
    }

    /// Decoded video access (random access frames and metadata).
    pub fn video(&self) -> &DecodedVideo {
        &self.video
    }

    /// Frame displayed at source-relative `time_s` (clamped to range).
    pub fn frame_at(&self, time_s: f32) -> Option<&VideoFrame> {
        self.video.frame_at(time_s)
    }

    /// Frame index for a timeline media position: wraps around the source
    /// cycle when `source_in_s` or `local_s` exceeds the clip's source range.
    pub fn timeline_frame_index(
        &self,
        source_in_s: f32,
        local_s: f32,
        source_duration_s: f32,
    ) -> usize {
        let info = self.video.info();
        let duration = info.duration_s.max(0.01);
        let cycle = if source_duration_s.is_finite() && source_duration_s > 0.0 {
            source_duration_s.max(0.01)
        } else {
            duration
        };
        let position = (source_in_s + local_s).rem_euclid(cycle);
        let frame_time = position * (duration / cycle);
        self.video.frame_index_at(frame_time)
    }

    /// Aspect-fit thumbnail at `max_w` x `max_h` (cached).
    pub fn thumbnail_fit(&self, frame_index: usize, max_w: u32, max_h: u32) -> Option<VideoThumb> {
        self.cached_thumb(frame_index, max_w, max_h, false)
    }

    /// Aspect-fill (centre-cropped) thumbnail of exact `width` x `height`
    /// (cached) for filmstrips and icon bricks.
    pub fn thumbnail_fill(
        &self,
        frame_index: usize,
        width: u32,
        height: u32,
    ) -> Option<VideoThumb> {
        self.cached_thumb(frame_index, width, height, true)
    }

    fn cached_thumb(
        &self,
        frame_index: usize,
        width: u32,
        height: u32,
        fill: bool,
    ) -> Option<VideoThumb> {
        if width == 0 || height == 0 || frame_index >= self.video.frames().len() {
            return None;
        }
        let key = (frame_index, width, height, fill);
        if let Some(hit) = self.thumbnails.borrow().get(&key) {
            return Some(hit.clone());
        }
        let computed = if fill {
            self.video.thumbnail_fill(frame_index, width, height)?
        } else {
            self.video.thumbnail_fit(frame_index, width, height)?
        };
        self.thumbnails.borrow_mut().insert(key, computed.clone());
        Some(computed)
    }
}

/// Decoded video asset collection used by the editor.
#[derive(Clone, Default)]
pub struct VideoLibrary {
    assets: Vec<VideoAsset>,
    errors: Vec<String>,
    next_serial: u32,
}

impl std::fmt::Debug for VideoLibrary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VideoLibrary")
            .field("assets", &self.assets)
            .field("errors", &self.errors)
            .finish()
    }
}

impl VideoLibrary {
    /// Empty library.
    pub fn new() -> Self {
        Self::default()
    }

    /// All imported videos in stable import/scan order.
    pub fn assets(&self) -> &[VideoAsset] {
        &self.assets
    }

    /// Import failures recorded during the last directory scan.
    pub fn errors(&self) -> &[String] {
        &self.errors
    }

    /// Number of imported videos.
    pub fn len(&self) -> usize {
        self.assets.len()
    }

    /// Whether no videos are loaded.
    pub fn is_empty(&self) -> bool {
        self.assets.is_empty()
    }

    /// Looks up a video by library id.
    pub fn get(&self, id: &str) -> Option<&VideoAsset> {
        self.assets.iter().find(|asset| asset.id == id)
    }

    /// Looks up by id, display name, or source file stem.
    pub fn find(&self, name: &str) -> Option<&VideoAsset> {
        self.get(name).or_else(|| {
            self.assets
                .iter()
                .find(|asset| asset.name == name || asset.name.eq_ignore_ascii_case(name))
        })
    }

    /// Summaries for catalogs.
    pub fn summaries(&self) -> Vec<VideoSummary> {
        self.assets.iter().map(VideoAsset::summary).collect()
    }

    /// Scans `<dir>` for supported video files in sorted filename order.
    /// Returns the number of newly imported videos; failures are collected in
    /// [`Self::errors`].
    pub fn scan_dir(&mut self, dir: &Path) -> usize {
        self.errors.clear();
        let Ok(entries) = std::fs::read_dir(dir) else {
            return 0;
        };
        let mut paths: Vec<PathBuf> = entries
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| path.is_file() && is_video_path(path))
            .collect();
        paths.sort();
        let mut added = 0;
        for path in paths {
            let stem = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or("video");
            if self
                .assets
                .iter()
                .any(|asset| asset.path.as_ref() == Some(&path))
            {
                continue;
            }
            match self.import_file(&path) {
                Ok(_) => added += 1,
                Err(error) => self.errors.push(format!("{stem}: {error}")),
            }
        }
        added
    }

    /// Reads and decodes a video file.
    pub fn import_file(&mut self, path: &Path) -> Result<VideoSummary, String> {
        let metadata = std::fs::metadata(path)
            .map_err(|error| format!("无法读取 {}: {error}", path.display()))?;
        if metadata.len() as usize > MAX_VIDEO_INPUT_BYTES {
            return Err(format!(
                "文件 {} 字节超过视频上限 {} 字节",
                metadata.len(),
                MAX_VIDEO_INPUT_BYTES
            ));
        }
        let bytes =
            std::fs::read(path).map_err(|error| format!("无法读取 {}: {error}", path.display()))?;
        let stem = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("video");
        let video = DecodedVideo::decode(&bytes).map_err(format_video_error)?;
        Ok(self.insert(stem, Some(path.to_path_buf()), video))
    }

    /// Decodes video bytes under a display name.
    pub fn import_bytes(&mut self, name: &str, bytes: &[u8]) -> Result<VideoSummary, String> {
        let video = DecodedVideo::decode(bytes).map_err(format_video_error)?;
        Ok(self.insert(name, None, video))
    }

    /// Adds an already decoded video under a display name.
    pub fn add_decoded(
        &mut self,
        name: &str,
        path: Option<PathBuf>,
        video: DecodedVideo,
    ) -> VideoSummary {
        self.insert(name, path, video)
    }

    fn insert(
        &mut self,
        raw_stem: &str,
        path: Option<PathBuf>,
        video: DecodedVideo,
    ) -> VideoSummary {
        let name = if raw_stem.trim().is_empty() {
            "video".to_owned()
        } else {
            raw_stem.trim().to_owned()
        };
        let slug: String = name
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() {
                    ch.to_ascii_lowercase()
                } else {
                    '_'
                }
            })
            .collect();
        let base = if slug.trim_matches('_').is_empty() {
            "video".to_owned()
        } else {
            slug
        };
        let id = if !self.assets.iter().any(|asset| asset.id == base) {
            base
        } else {
            self.next_serial = self.next_serial.saturating_add(1);
            loop {
                let candidate = format!("{base}_{}", self.next_serial);
                if !self.assets.iter().any(|asset| asset.id == candidate) {
                    break candidate;
                }
                self.next_serial = self.next_serial.saturating_add(1);
            }
        };
        let asset = VideoAsset {
            id: id.clone(),
            name: name.clone(),
            path,
            video,
            thumbnails: RefCell::new(HashMap::new()),
        };
        let summary = asset.summary();
        self.assets.push(asset);
        summary
    }

    /// Ensures at least one video is available: returns the first existing
    /// asset summary, or decodes the built-in procedural Y4M demo clip.
    pub fn ensure_demo(&mut self) -> Result<VideoSummary, String> {
        if let Some(first) = self.assets.first() {
            return Ok(first.summary());
        }
        let bytes = demo_y4m_bytes();
        self.import_bytes("sentinel_demo", &bytes)
    }

    /// Removes all videos.
    pub fn clear(&mut self) {
        self.assets.clear();
        self.errors.clear();
    }
}

fn format_video_error(error: VideoError) -> String {
    match error {
        VideoError::Empty => "视频文件为空".to_owned(),
        VideoError::Unsupported(message) => format!("不支持的视频: {message}"),
        VideoError::Invalid(message) => format!("视频损坏: {message}"),
        VideoError::TooLarge(message) => format!("视频过大: {message}"),
    }
}

/// Procedural built-in Y4M demo clip (192×108, 24 frames at 12 fps): a
/// glowing crystal with orbiting satellites and a sweeping scanline, matching
/// the bundled `assets/videos/sentinel_scan.avi` demo theme.
pub fn demo_y4m_bytes() -> Vec<u8> {
    const WIDTH: usize = 192;
    const HEIGHT: usize = 108;
    const FRAMES: usize = 24;
    const FPS: u32 = 12;
    let mut out = format!("YUV4MPEG2 W{WIDTH} H{HEIGHT} F{FPS}:1 Ip A1:1 C420jpeg\n").into_bytes();
    let chroma_w = WIDTH / 2;
    let chroma_h = HEIGHT / 2;
    for frame in 0..FRAMES {
        let t = frame as f32 / FRAMES as f32;
        let mut rgb = vec![0u8; WIDTH * HEIGHT * 3];
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let mut color = [4.0f32, 7.0, 14.0];
                if x % 24 == 0 || y % 24 == 0 {
                    color = [10.0, 16.0, 28.0];
                }
                let fx = x as f32;
                let fy = y as f32;
                let cx = WIDTH as f32 * 0.5
                    + (t * std::f32::consts::TAU * 0.5).sin() * WIDTH as f32 * 0.2;
                let cy = HEIGHT as f32 * 0.5
                    + (t * std::f32::consts::TAU * 0.9).sin() * HEIGHT as f32 * 0.08;
                let dx = fx - cx;
                let dy = fy - cy;
                // Rings around the crystal.
                let radius = (dx * dx + dy * dy).sqrt();
                let ring = 16.0 + 3.0 * (t * std::f32::consts::TAU).sin();
                if (radius - ring).abs() < 1.6 {
                    color = [48.0, 120.0, 168.0];
                }
                if (radius - (ring + 7.0)).abs() < 1.2 {
                    color = [30.0, 82.0, 126.0];
                }
                // Crystal diamond.
                if dx.abs() / 10.0 + dy.abs() / 14.0 < 1.0 {
                    color = [112.0, 206.0, 255.0];
                    if dx.abs() < 1.0 || dy.abs() < 1.0 {
                        color = [206.0, 242.0, 255.0];
                    }
                }
                // Orbiting satellites.
                for (k, tint) in [
                    [255.0, 196.0, 96.0],
                    [150.0, 130.0, 255.0],
                    [120.0, 240.0, 180.0],
                ]
                .iter()
                .enumerate()
                {
                    let angle = t * std::f32::consts::TAU + k as f32 * std::f32::consts::TAU / 3.0;
                    let sx = WIDTH as f32 * 0.5 + angle.cos() * WIDTH as f32 * 0.34;
                    let sy = HEIGHT as f32 * 0.5 + angle.sin() * HEIGHT as f32 * 0.28;
                    if (fx - sx) * (fx - sx) + (fy - sy) * (fy - sy) < 10.0 {
                        color = *tint;
                    }
                }
                // Scanline sweep.
                let scan = ((t.fract()) * HEIGHT as f32) as usize;
                if y == scan || y == scan + 1 {
                    color = [42.0, 128.0, 178.0];
                }
                let offset = (y * WIDTH + x) * 3;
                rgb[offset] = color[0].clamp(0.0, 255.0) as u8;
                rgb[offset + 1] = color[1].clamp(0.0, 255.0) as u8;
                rgb[offset + 2] = color[2].clamp(0.0, 255.0) as u8;
            }
        }
        let mut y_plane = Vec::with_capacity(WIDTH * HEIGHT);
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let o = (y * WIDTH + x) * 3;
                let (r, g, b) = (rgb[o] as f32, rgb[o + 1] as f32, rgb[o + 2] as f32);
                let luma = (16.0 + 0.257 * r + 0.504 * g + 0.098 * b).round();
                y_plane.push(luma.clamp(16.0, 235.0) as u8);
            }
        }
        let mut u_plane = Vec::with_capacity(chroma_w * chroma_h);
        let mut v_plane = Vec::with_capacity(chroma_w * chroma_h);
        for y in (0..HEIGHT).step_by(2) {
            for x in (0..WIDTH).step_by(2) {
                let mut r = 0.0f32;
                let mut g = 0.0f32;
                let mut b = 0.0f32;
                for dy in 0..2 {
                    for dx in 0..2 {
                        let o = ((y + dy) * WIDTH + x + dx) * 3;
                        r += rgb[o] as f32;
                        g += rgb[o + 1] as f32;
                        b += rgb[o + 2] as f32;
                    }
                }
                r /= 4.0;
                g /= 4.0;
                b /= 4.0;
                let u = (128.0 - 0.148 * r - 0.291 * g + 0.439 * b).round();
                let v = (128.0 + 0.439 * r - 0.368 * g - 0.071 * b).round();
                u_plane.push(u.clamp(16.0, 240.0) as u8);
                v_plane.push(v.clamp(16.0, 240.0) as u8);
            }
        }
        out.extend_from_slice(b"FRAME\n");
        out.extend_from_slice(&y_plane);
        out.extend_from_slice(&u_plane);
        out.extend_from_slice(&v_plane);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_and_assets_import_decode_and_cache_thumbnails() {
        let mut library = VideoLibrary::new();
        assert!(library.is_empty());
        let demo = library.ensure_demo().expect("demo video");
        assert_eq!(demo.id, "sentinel_demo");
        assert_eq!((demo.width, demo.height), (192, 108));
        assert_eq!(demo.frame_count, 24);
        assert_eq!(demo.codec, "y4m");
        assert!((demo.fps - 12.0).abs() < 0.01);
        let asset = library.get("sentinel_demo").expect("asset");
        let frame = asset.frame_at(0.2).expect("frame");
        assert_eq!(frame.rgba8.len(), 192 * 108 * 4);
        let idx = asset.timeline_frame_index(0.0, 0.2, 2.0);
        assert!(idx < 24);
        let fill = asset.thumbnail_fill(0, 48, 24).expect("fill");
        assert_eq!((fill.width, fill.height), (48, 24));
        let again = asset.thumbnail_fill(0, 48, 24).expect("cached");
        assert_eq!(fill, again);
        // Second ensure returns the existing library entry.
        let again_summary = library.ensure_demo().expect("existing");
        assert_eq!(again_summary.id, "sentinel_demo");
        assert_eq!(library.len(), 1);
        // Importing raw bytes under the same name gets a unique id.
        let second = library
            .import_bytes("sentinel_demo", &demo_y4m_bytes())
            .expect("second demo");
        assert_ne!(second.id, "sentinel_demo");
        assert!(library.get(&second.id).is_some());
        // Import errors are mapped to readable messages.
        let error = library.import_bytes("bad", b"not a video").unwrap_err();
        assert!(error.contains("不支持的视频"), "{error}");
        // Extension routing.
        assert!(is_video_path(Path::new("clip.AVI")));
        assert!(is_video_path(Path::new("loop.gif")));
        assert!(is_video_path(Path::new("anim.apng")));
        assert!(is_video_path(Path::new("raw.y4m")));
        assert!(!is_video_path(Path::new("model.glb")));
    }

    #[test]
    fn scan_dir_imports_supported_files_and_collects_errors() {
        let dir = std::env::temp_dir().join(format!("trit-video-lib-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("demo.y4m"), demo_y4m_bytes()).unwrap();
        std::fs::write(dir.join("broken.gif"), b"GIF89a-broken").unwrap();
        std::fs::write(dir.join("notes.txt"), b"ignore me").unwrap();
        let mut library = VideoLibrary::new();
        let added = library.scan_dir(&dir);
        assert_eq!(added, 1);
        assert_eq!(library.len(), 1);
        assert_eq!(library.assets()[0].name, "demo");
        assert_eq!(library.errors().len(), 1, "{:?}", library.errors());
        // Second scan skips the already imported path.
        assert_eq!(library.scan_dir(&dir), 0);
        assert_eq!(library.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
