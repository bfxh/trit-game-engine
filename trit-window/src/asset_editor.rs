//! Asset library + multi-layer image/effect clip editor workspace.
//!
//! Uses `trit_media` for PNG scanning/decoding, per-layer crop + effect stack,
//! multi-layer compositing (blend modes, placement, linear/radial masks),
//! bounded undo/redo history and export. Paints the asset workspace chrome
//! into an `lssmj_ui` canvas and emits `UiImage` overlays (library thumbnails
//! and the live preview) for the engine's RGBA8 image overlay layer.

use std::path::PathBuf;

use lssmj_scene_wgpu::UiImage;
use trit_media::{
    BlendMode, BrushDoc, CompositeCache, CompositeDocument, CropRect, EffectKind, EffectPreset,
    ImageDocument, ImageLibrary, LayerFit, LayerPlacement, LibraryEntry, MAX_LAYERS, MaskKind,
    MaskStroke, MediaError, ParamUnit, RgbaImage, UndoStack, effect_presets,
};

#[cfg(test)]
use trit_media::EditorStateDoc;

use crate::studio_ui::{
    ACCENT, ACCENT_FILL, EDITOR_ACCENT, EDITOR_ACCENT_FILL, EDITOR_BORDER, EDITOR_DIM, EDITOR_TEXT,
    EDITOR_VIEWPORT, EditorShellLayout, OUTLINE, PaintCtx, SURFACE, SURFACE_HOVER, TEXT, TEXT_DIM,
    ValueFormat, draw_editor_panel, paint_console_panel, rect_contains,
};

const HISTORY_CAPACITY: usize = 32;
const LAYER_ROWS: usize = 4;
const PAINT_ACTIVE_ID: u32 = 0xFFFF_FF00;

#[derive(Clone, Debug)]
enum MaskPaintState {
    Brush {
        layer: usize,
    },
    Lasso {
        layer: usize,
        points: Vec<[f32; 2]>,
        before: MaskKind,
        feather: f32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AssetLibraryTab {
    Images,
    Presets,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AssetInspectorTab {
    Crop,
    Effects,
    Layers,
    Mask,
}

#[derive(Clone, Debug)]
struct HistorySnapshot {
    composite: CompositeDocument,
    selected_layer: usize,
    selected_effect: Option<usize>,
}

#[derive(Clone, Debug, Default)]
struct PendingActions {
    click_select: Option<String>,
    click_add_layer: Option<String>,
    click_preset: Option<String>,
    add_effect: Option<EffectKind>,
    toggle_effect: Option<usize>,
    remove_effect: Option<usize>,
    select_effect: Option<usize>,
    select_layer: Option<usize>,
    set_layer_visible: Option<(usize, bool)>,
    move_layer_up: bool,
    move_layer_down: bool,
    remove_layer: bool,
    set_blend: Option<BlendMode>,
    set_fit: Option<LayerFit>,
    mask_kind: Option<MaskKind>,
    toggle_mask_invert: bool,
    quick_crop: Option<CropRect>,
    assign_layer_group: Option<Option<usize>>,
    add_group_and_assign: bool,
    export_clicked: bool,
}

/// Editor-side state for the asset/image workspace.
#[derive(Clone, Debug)]
pub(crate) struct AssetEditorState {
    library: Option<ImageLibrary>,
    presets: Vec<EffectPreset>,
    thumbs: Vec<(String, RgbaImage)>,
    selected_id: Option<String>,
    composite: CompositeDocument,
    baked: Option<RgbaImage>,
    dirty: bool,
    selected_layer: usize,
    selected_effect: Option<usize>,
    library_tab: AssetLibraryTab,
    inspector_tab: AssetInspectorTab,
    library_scroll: usize,
    effect_scroll: usize,
    layer_scroll: usize,
    composite_cache: CompositeCache,
    brush: BrushDoc,
    mask_paint: Option<MaskPaintState>,
    /// True while the beginner-friendly Inspector is active (default).
    pub(crate) beginner: bool,
    history: UndoStack<HistorySnapshot>,
    status: String,
}

impl AssetEditorState {
    /// Empty state for tests or hosts without an asset root.
    pub(crate) fn empty() -> Self {
        Self {
            library: None,
            presets: effect_presets(),
            thumbs: Vec::new(),
            selected_id: None,
            composite: CompositeDocument::new(),
            baked: None,
            dirty: false,
            selected_layer: 0,
            selected_effect: None,
            library_tab: AssetLibraryTab::Images,
            inspector_tab: AssetInspectorTab::Crop,
            library_scroll: 0,
            effect_scroll: 0,
            layer_scroll: 0,
            composite_cache: CompositeCache::new(),
            brush: BrushDoc::default(),
            mask_paint: None,
            beginner: true,
            history: UndoStack::new(HISTORY_CAPACITY),
            status: String::new(),
        }
    }

    /// Scans `root` for PNG assets and selects the first image as the base
    /// layer.
    pub(crate) fn with_root(root: PathBuf) -> Result<Self, MediaError> {
        let library = ImageLibrary::scan(&root)?;
        let mut state = Self {
            library: Some(library),
            ..Self::empty()
        };
        state.refresh_thumbs();
        state.select_first_if_needed();
        Ok(state)
    }

    pub(crate) fn entry_count(&self) -> usize {
        self.library.as_ref().map_or(0, ImageLibrary::len)
    }

    pub(crate) fn entries(&self) -> &[LibraryEntry] {
        self.library.as_ref().map_or(&[], ImageLibrary::entries)
    }

    /// 64px thumbnail for an asset id (used by the exhibition hall list).
    pub(crate) fn thumbnail(&self, id: &str) -> Option<&RgbaImage> {
        self.thumbs
            .iter()
            .find(|(thumb_id, _)| thumb_id == id)
            .map(|(_, image)| image)
    }

    /// Decodes an arbitrary library image for exhibition previews.
    pub(crate) fn load_image_by_id(&self, id: &str) -> Option<RgbaImage> {
        self.library
            .as_ref()
            .and_then(|library| library.load_image(id).ok())
    }

    #[cfg(test)]
    pub(crate) fn selected_id(&self) -> Option<&str> {
        self.selected_id.as_deref()
    }

    #[cfg(test)]
    pub(crate) fn composite(&self) -> &CompositeDocument {
        &self.composite
    }

    #[cfg(test)]
    pub(crate) fn selected_layer_index(&self) -> usize {
        self.selected_layer
    }

    #[cfg(test)]
    pub(crate) fn selected_edits(&self) -> Option<&ImageDocument> {
        self.selected_layer().map(|layer| &layer.edits)
    }

    #[cfg(test)]
    pub(crate) fn source(&self) -> Option<&RgbaImage> {
        self.composite.layers.first().map(|layer| &layer.source)
    }

    #[cfg(test)]
    pub(crate) fn baked(&self) -> Option<&RgbaImage> {
        self.baked.as_ref()
    }

    #[cfg(test)]
    pub(crate) fn status(&self) -> &str {
        &self.status
    }

    #[cfg(test)]
    pub(crate) fn selected_effect(&self) -> Option<usize> {
        self.selected_effect
    }

    #[cfg(test)]
    pub(crate) fn library_tab(&self) -> AssetLibraryTab {
        self.library_tab
    }

    #[cfg(test)]
    pub(crate) fn inspector_tab(&self) -> AssetInspectorTab {
        self.inspector_tab
    }

    #[cfg(test)]
    pub(crate) fn undo_len(&self) -> usize {
        self.history.undo_len()
    }

    #[cfg(test)]
    pub(crate) fn cache_stats(&self) -> trit_media::CacheStats {
        self.composite_cache.stats()
    }

    pub(crate) fn can_undo(&self) -> bool {
        self.history.can_undo()
    }

    pub(crate) fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    fn snapshot(&self) -> HistorySnapshot {
        HistorySnapshot {
            composite: self.composite.clone(),
            selected_layer: self.selected_layer,
            selected_effect: self.selected_effect,
        }
    }

    fn push_history(&mut self) {
        let snapshot = self.snapshot();
        self.history.record(snapshot);
    }

    fn restore_snapshot(&mut self, snapshot: HistorySnapshot) {
        self.composite = snapshot.composite;
        let max_layer = self.composite.layers.len().saturating_sub(1);
        self.selected_layer = snapshot.selected_layer.min(max_layer);
        let effect_count = self
            .selected_layer()
            .map_or(0, |layer| layer.edits.effects.len());
        self.selected_effect = snapshot
            .selected_effect
            .filter(|index| *index < effect_count);
        self.layer_scroll = self.layer_scroll.min(max_layer);
        self.effect_scroll = 0;
        self.mask_paint = None;
        self.dirty = true;
    }

    /// Undoes the last document change. Returns false when history is empty.
    pub(crate) fn undo(&mut self) -> bool {
        let mut current = self.snapshot();
        if self.history.undo(&mut current) {
            self.restore_snapshot(current);
            self.status = "已撤销".to_owned();
            true
        } else {
            false
        }
    }

    /// Re-applies the last undone change. Returns false when redo is empty.
    pub(crate) fn redo(&mut self) -> bool {
        let mut current = self.snapshot();
        if self.history.redo(&mut current) {
            self.restore_snapshot(current);
            self.status = "已重做".to_owned();
            true
        } else {
            false
        }
    }

    fn selected_layer(&self) -> Option<&trit_media::CompositeLayer> {
        self.composite.layers.get(self.selected_layer)
    }

    fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    fn refresh_thumbs(&mut self) {
        self.thumbs.clear();
        let Some(library) = self.library.as_ref() else {
            return;
        };
        let entries: Vec<String> = library
            .entries()
            .iter()
            .map(|entry| entry.id.clone())
            .collect();
        for id in entries {
            if let Ok(image) = library.load_image(&id)
                && let Ok(thumb) = image.thumbnail(64)
            {
                self.thumbs.push((id, thumb));
            }
        }
    }

    fn select_first_if_needed(&mut self) {
        let Some(library) = self.library.as_ref() else {
            return;
        };
        let needs = match self.selected_id.as_deref() {
            Some(id) => library.entry(id).is_none(),
            None => true,
        };
        if needs {
            let first = library.entries().first().map(|entry| entry.id.clone());
            if let Some(id) = first {
                self.select_image(&id);
            }
        }
    }

    /// Loads the library entry `id` as a new single-layer base document and
    /// resets undo history.
    pub(crate) fn select_image(&mut self, id: &str) {
        let loaded = match self.library.as_ref() {
            Some(library) => library
                .entry(id)
                .cloned()
                .ok_or_else(|| MediaError::AssetNotFound(id.to_owned()))
                .and_then(|entry| library.load_image(id).map(|image| (entry.name, image))),
            None => Err(MediaError::AssetNotFound(id.to_owned())),
        };
        match loaded {
            Ok((name, image)) => {
                self.selected_id = Some(id.to_owned());
                self.composite = CompositeDocument::single(name, image);
                if let Some(layer) = self.composite.layers.first_mut() {
                    layer.asset = Some(id.to_owned());
                }
                self.selected_layer = 0;
                self.selected_effect = None;
                self.inspector_tab = AssetInspectorTab::Crop;
                self.effect_scroll = 0;
                self.layer_scroll = 0;
                self.composite_cache.clear();
                self.mask_paint = None;
                self.history.clear();
                self.dirty = true;
                self.status = format!("已载入 {id}");
            }
            Err(error) => {
                self.status = format!("载入失败: {error}");
            }
        }
    }

    /// Loads `id` from the library and appends it as a new top layer in the
    /// current composite (or loads it as base when the document is empty).
    pub(crate) fn add_layer_from_library(&mut self, id: &str) {
        let loaded = match self.library.as_ref() {
            Some(library) => library
                .entry(id)
                .cloned()
                .ok_or_else(|| MediaError::AssetNotFound(id.to_owned()))
                .and_then(|entry| library.load_image(id).map(|image| (entry.name, image))),
            None => Err(MediaError::AssetNotFound(id.to_owned())),
        };
        let (name, image) = match loaded {
            Ok(value) => value,
            Err(error) => {
                self.status = format!("载入图层失败: {error}");
                return;
            }
        };
        if self.composite.layers.is_empty() {
            self.select_image(id);
            return;
        }
        if self.composite.layers.len() >= MAX_LAYERS {
            self.status = format!("图层已达上限 ({MAX_LAYERS})");
            return;
        }
        self.push_history();
        match self.composite.add_layer(name, image) {
            Ok(index) => {
                if let Some(layer) = self.composite.layers.get_mut(index) {
                    layer.asset = Some(id.to_owned());
                }
                self.selected_layer = index;
                self.selected_effect = None;
                self.inspector_tab = AssetInspectorTab::Layers;
                self.layer_scroll = 0;
                self.mask_paint = None;
                self.mark_dirty();
                self.status = format!("已添加图层 {id}");
            }
            Err(error) => {
                self.status = format!("添加图层失败: {error}");
            }
        }
    }

    pub(crate) fn select_layer(&mut self, index: usize) {
        if index < self.composite.layers.len() && self.selected_layer != index {
            self.selected_layer = index;
            self.selected_effect = None;
            self.effect_scroll = 0;
            self.mask_paint = None;
        }
    }

    /// Reloads the asset library from disk and refreshes thumbnails.
    pub(crate) fn reload_library(&mut self) -> Result<(), MediaError> {
        if let Some(library) = self.library.as_mut() {
            library.reload()?;
        }
        self.refresh_thumbs();
        self.select_first_if_needed();
        Ok(())
    }

    /// Recomputes the baked composite preview when the document changed.
    pub(crate) fn ensure_baked(&mut self) {
        if !self.dirty {
            return;
        }
        match self.composite.bake_with_cache(&mut self.composite_cache) {
            Ok(baked) => {
                self.baked = Some(baked);
                if self.status.starts_with("预览失败") {
                    self.status.clear();
                }
            }
            Err(error) => {
                self.baked = None;
                self.status = format!("预览失败: {error}");
            }
        }
        self.dirty = false;
    }

    /// Adds a default effect clip to the selected layer's edit document.
    pub(crate) fn add_effect(&mut self, kind: EffectKind) {
        let Some(layer) = self.selected_layer() else {
            return;
        };
        if layer.edits.effects.len() >= ImageDocument::MAX_EFFECTS {
            self.status = format!("特效已达上限 ({})", ImageDocument::MAX_EFFECTS);
            return;
        }
        self.push_history();
        let Some(layer) = self.composite.layers.get_mut(self.selected_layer) else {
            return;
        };
        match layer.edits.add_effect(kind) {
            Ok(index) => {
                self.selected_effect = Some(index);
                self.inspector_tab = AssetInspectorTab::Effects;
                self.reveal_effect(index);
                self.mark_dirty();
                self.status = format!("已添加 {}", effect_label(kind, true));
            }
            Err(error) => self.status = format!("无法添加效果: {error}"),
        }
    }

    pub(crate) fn toggle_effect(&mut self, index: usize) {
        let valid = self
            .selected_layer()
            .is_some_and(|layer| index < layer.edits.effects.len());
        if !valid {
            return;
        }
        self.push_history();
        if let Some(layer) = self.composite.layers.get_mut(self.selected_layer)
            && let Some(clip) = layer.edits.effects.get_mut(index)
        {
            clip.enabled = !clip.enabled;
            self.mark_dirty();
        }
    }

    pub(crate) fn remove_effect(&mut self, index: usize) {
        let valid = self
            .selected_layer()
            .is_some_and(|layer| index < layer.edits.effects.len());
        if !valid {
            return;
        }
        self.push_history();
        if let Some(layer) = self.composite.layers.get_mut(self.selected_layer)
            && layer.edits.remove_effect(index).is_ok()
        {
            self.selected_effect = match self.selected_effect {
                Some(selected) if selected == index => {
                    if layer.edits.effects.is_empty() {
                        None
                    } else {
                        Some(selected.min(layer.edits.effects.len() - 1))
                    }
                }
                Some(selected) if selected > index => Some(selected - 1),
                other => other,
            };
            self.mark_dirty();
        }
    }

    /// Replaces the selected layer's effect stack from a preset id.
    pub(crate) fn apply_preset_by_id(&mut self, id: &str) -> bool {
        let Some(preset) = self.presets.iter().find(|preset| preset.id == id).cloned() else {
            return false;
        };
        if self.composite.layers.is_empty() {
            return false;
        }
        self.push_history();
        if let Some(layer) = self.composite.layers.get_mut(self.selected_layer) {
            layer.edits.apply_preset(&preset);
            self.selected_effect = if layer.edits.effects.is_empty() {
                None
            } else {
                Some(0)
            };
            self.effect_scroll = 0;
            self.inspector_tab = AssetInspectorTab::Effects;
            self.mark_dirty();
            self.status = format!("已应用预设 {}", preset_cn(&preset, true));
            true
        } else {
            false
        }
    }

    /// Records undo history before a slider interaction begins on `rect`.
    fn record_before_slider(&mut self, ctx: &PaintCtx<'_>, rect: [f32; 4]) {
        if ctx.pressed && !ctx.claimed && ctx.active.is_none() && rect_contains(rect, ctx.pointer) {
            self.push_history();
        }
    }

    /// Applies a quick crop preset to the selected layer (undoable).
    pub(crate) fn apply_quick_crop(&mut self, crop: CropRect) {
        if self.selected_layer().is_none() {
            return;
        }
        self.push_history();
        if let Some(layer) = self.composite.layers.get_mut(self.selected_layer) {
            layer.edits.crop = crop.clamped();
            self.mark_dirty();
        }
    }

    /// Sets layer blend mode (undoable).
    pub(crate) fn set_layer_blend(&mut self, mode: BlendMode) {
        let Some(layer) = self.selected_layer() else {
            return;
        };
        if layer.blend == mode {
            return;
        }
        self.push_history();
        if let Some(layer) = self.composite.layers.get_mut(self.selected_layer) {
            layer.blend = mode;
            self.mark_dirty();
        }
    }

    /// Sets layer fit mode (undoable).
    pub(crate) fn set_layer_fit(&mut self, fit: LayerFit) {
        let Some(layer) = self.selected_layer() else {
            return;
        };
        if layer.placement.fit == fit {
            return;
        }
        self.push_history();
        if let Some(layer) = self.composite.layers.get_mut(self.selected_layer) {
            layer.placement.fit = fit;
            self.mark_dirty();
        }
    }

    /// Sets a layer's visibility (undoable).
    pub(crate) fn set_layer_visible(&mut self, index: usize, visible: bool) {
        let Some(layer) = self.composite.layers.get(index) else {
            return;
        };
        if layer.visible == visible {
            return;
        }
        self.push_history();
        if let Some(layer) = self.composite.layers.get_mut(index) {
            layer.visible = visible;
            self.mark_dirty();
        }
    }

    /// Removes the selected layer (the last layer cannot be removed; undoable).
    pub(crate) fn remove_selected_layer(&mut self) {
        if self.composite.layers.len() <= 1 {
            self.status = "至少保留一个图层".to_owned();
            return;
        }
        self.push_history();
        if self.composite.remove_layer(self.selected_layer).is_ok() {
            let max_layer = self.composite.layers.len().saturating_sub(1);
            self.selected_layer = self.selected_layer.min(max_layer);
            let effect_count = self
                .selected_layer()
                .map_or(0, |layer| layer.edits.effects.len());
            self.selected_effect = self.selected_effect.filter(|index| *index < effect_count);
            self.layer_scroll = 0;
            self.mark_dirty();
            self.status = "已删除图层".to_owned();
        }
    }

    fn move_selected_layer(&mut self, delta: i32) {
        let len = self.composite.layers.len();
        if len <= 1 {
            return;
        }
        let Some(target) = self.selected_layer.checked_add_signed(delta as isize) else {
            return;
        };
        if target >= len {
            return;
        }
        self.push_history();
        if self
            .composite
            .move_layer(self.selected_layer, target)
            .is_ok()
        {
            self.selected_layer = target;
            self.layer_scroll = 0;
            self.mark_dirty();
            self.status = if delta > 0 {
                "图层上移".to_owned()
            } else {
                "图层下移".to_owned()
            };
        }
    }

    /// Changes the selected layer's mask kind (undoable).
    pub(crate) fn set_mask_kind(&mut self, kind: MaskKind) {
        let Some(layer) = self.selected_layer() else {
            return;
        };
        if layer.mask.kind == kind {
            return;
        }
        self.push_history();
        if let Some(layer) = self.composite.layers.get_mut(self.selected_layer) {
            layer.mask.kind = kind.clamped();
            if matches!(kind, MaskKind::None) {
                layer.mask.invert = false;
            }
            self.mark_dirty();
        }
    }

    /// Toggles inversion of the selected layer's mask (undoable).
    pub(crate) fn toggle_mask_invert(&mut self) {
        let Some(layer) = self.selected_layer() else {
            return;
        };
        if matches!(layer.mask.kind, MaskKind::None) {
            return;
        }
        self.push_history();
        if let Some(layer) = self.composite.layers.get_mut(self.selected_layer) {
            layer.mask.invert = !layer.mask.invert;
            self.mark_dirty();
        }
    }

    /// Assigns the selected layer to `group` (or ungroups with `None`), undoable.
    pub(crate) fn assign_selected_layer_group(&mut self, group: Option<usize>) {
        if self.composite.layers.is_empty() {
            return;
        }
        let layer = self.selected_layer.min(self.composite.layers.len() - 1);
        if self.composite.layers[layer].group == group {
            return;
        }
        if let Some(index) = group
            && index >= self.composite.groups.len()
        {
            return;
        }
        self.push_history();
        if self.composite.assign_layer_to_group(layer, group).is_ok() {
            self.mark_dirty();
            self.mask_paint = None;
            self.status = match group {
                Some(index) => format!("已加入组 G{}", index + 1),
                None => "已移出图层组".to_owned(),
            };
        }
    }

    /// Creates a new group (if below the limit) and moves the selected layer
    /// into it.
    pub(crate) fn create_group_for_selected(&mut self) {
        if self.composite.layers.is_empty() {
            return;
        }
        if self.composite.groups.len() >= CompositeDocument::MAX_GROUPS {
            self.status = format!("图层组已达上限 ({})", CompositeDocument::MAX_GROUPS);
            return;
        }
        let layer = self.selected_layer.min(self.composite.layers.len() - 1);
        self.push_history();
        let name = format!("G{}", self.composite.groups.len() + 1);
        match self.composite.add_group(name) {
            Ok(index) => {
                let _ = self.composite.assign_layer_to_group(layer, Some(index));
                self.mark_dirty();
                self.mask_paint = None;
                self.status = format!("已新建并加入组 G{}", index + 1);
            }
            Err(error) => self.status = format!("无法新建图层组: {error}"),
        }
    }

    /// Clears all strokes of the selected layer's brush mask (undoable).
    pub(crate) fn clear_selected_brush(&mut self) {
        let is_brush = self
            .selected_layer()
            .is_some_and(|layer| matches!(layer.mask.kind, MaskKind::Brush { .. }));
        if !is_brush {
            return;
        }
        self.push_history();
        if let Some(layer) = self.composite.layers.get_mut(self.selected_layer)
            && let MaskKind::Brush { strokes } = &mut layer.mask.kind
        {
            strokes.clear();
            self.mark_dirty();
            self.mask_paint = None;
            self.status = "已清除画笔笔画".to_owned();
        }
    }

    /// Clears all points of the selected layer's lasso mask (undoable).
    pub(crate) fn clear_selected_lasso(&mut self) {
        let is_lasso = self
            .selected_layer()
            .is_some_and(|layer| matches!(layer.mask.kind, MaskKind::Lasso { .. }));
        if !is_lasso {
            return;
        }
        self.push_history();
        if let Some(layer) = self.composite.layers.get_mut(self.selected_layer)
            && let MaskKind::Lasso { points, .. } = &mut layer.mask.kind
        {
            points.clear();
            self.mark_dirty();
            self.mask_paint = None;
            self.status = "已清除套索".to_owned();
        }
    }

    /// Captures the current workspace into the versioned AI JSON contract.
    #[cfg(test)]
    pub(crate) fn to_state_doc(&self) -> EditorStateDoc {
        EditorStateDoc::from_workspace(self.selected_id.as_deref(), &self.composite, self.brush)
    }

    /// Loads a versioned AI JSON state document against the bound library.
    #[cfg(test)]
    pub(crate) fn load_state_doc(&mut self, doc: &EditorStateDoc) -> Result<(), MediaError> {
        let library = self
            .library
            .as_ref()
            .ok_or_else(|| MediaError::InvalidEdit("asset library is not loaded".to_owned()))?;
        let (selected, composite, brush) = doc.to_composite(library)?;
        self.selected_id = selected.or_else(|| {
            composite
                .layers
                .first()
                .and_then(|layer| layer.asset.clone())
        });
        self.composite = composite;
        self.brush = brush;
        self.selected_layer = 0;
        self.selected_effect = None;
        self.library_tab = AssetLibraryTab::Images;
        self.inspector_tab = AssetInspectorTab::Crop;
        self.library_scroll = 0;
        self.effect_scroll = 0;
        self.layer_scroll = 0;
        self.composite_cache.clear();
        self.mask_paint = None;
        self.history.clear();
        self.dirty = true;
        self.status = "已载入状态 JSON".to_owned();
        Ok(())
    }

    /// Bakes, exports to the library and stores a console status message.
    pub(crate) fn export_and_report(&mut self) {
        match self.export_current() {
            Ok(entry) => self.status = format!("已导出 {}", entry.id),
            Err(error) => self.status = format!("导出失败: {error}"),
        }
    }

    /// Bakes and exports the composite to `<root>/generated/`, then rescans
    /// the library so the new PNG appears in the asset list.
    pub(crate) fn export_current(&mut self) -> Result<LibraryEntry, MediaError> {
        self.ensure_baked();
        if self.composite.layers.is_empty() {
            return Err(MediaError::InvalidEdit("no image loaded".to_owned()));
        }
        let baked = self
            .baked
            .as_ref()
            .ok_or_else(|| MediaError::InvalidEdit("no baked preview to export".to_owned()))?;
        let hint = self
            .selected_id
            .as_deref()
            .and_then(|id| id.rsplit('/').next())
            .and_then(|name| name.strip_suffix(".png").or(Some(name)))
            .unwrap_or("image");
        let library = self
            .library
            .as_ref()
            .ok_or_else(|| MediaError::InvalidEdit("asset library is not loaded".to_owned()))?;
        let entry = library.export_png(hint, baked)?;
        self.reload_library()?;
        self.status = format!("已导出 {}", entry.id);
        Ok(entry)
    }

    fn reveal_effect(&mut self, index: usize) {
        if index < self.effect_scroll {
            self.effect_scroll = index;
        } else if index >= self.effect_scroll + 4 {
            self.effect_scroll = index + 1 - 4;
        }
    }

    /// Content rectangle of the live preview image inside the Scene viewport,
    /// preserving the baked image aspect ratio.
    pub(crate) fn preview_content_rect(&self, layout: &EditorShellLayout) -> Option<[f32; 4]> {
        let baked = self.baked.as_ref()?;
        let s = layout.scale;
        let [vx, vy, vw, vh] = layout.viewport;
        let area_x = vx + 10.0 * s;
        let area_y = vy + 22.0 * s + 10.0 * s;
        let area_w = (vw - 20.0 * s).max(24.0 * s);
        let area_h = (vh - 22.0 * s - 10.0 * s - 26.0 * s).max(24.0 * s);
        let aspect = baked.width as f32 / baked.height.max(1) as f32;
        let (w, h) = if area_w / area_h.max(1.0) > aspect {
            (area_h * aspect, area_h)
        } else {
            (area_w, area_w / aspect.max(0.01))
        };
        let w = w.max(16.0 * s);
        let h = h.max(16.0 * s);
        let x = area_x + (area_w - w) * 0.5;
        let y = area_y + (area_h - h) * 0.5;
        Some([x, y, w, h])
    }

    /// Paints the media editor workspace into the docked engine-editor panels
    /// and appends preview/thumbnail overlay images.
    pub(crate) fn paint(
        &mut self,
        ctx: &mut PaintCtx<'_>,
        layout: &EditorShellLayout,
        images: &mut Vec<UiImage>,
    ) {
        self.ensure_baked();
        let mut pending = PendingActions::default();
        self.paint_hierarchy(ctx, layout, &mut pending);
        self.paint_project(ctx, layout, images, &mut pending);
        self.handle_mask_pointer(ctx, layout);
        self.ensure_baked();
        self.paint_viewport(ctx, layout, images);
        self.paint_inspector(ctx, layout, &mut pending);
        self.paint_console(ctx, layout);
        self.apply_pending(pending);
    }

    fn apply_pending(&mut self, pending: PendingActions) {
        if let Some(id) = pending.click_select {
            self.select_image(&id);
            return;
        }
        if let Some(id) = pending.click_add_layer {
            self.add_layer_from_library(&id);
        }
        if let Some(id) = pending.click_preset {
            self.apply_preset_by_id(&id);
        }
        if let Some(kind) = pending.add_effect {
            self.add_effect(kind);
        }
        if let Some(index) = pending.select_effect {
            self.selected_effect = Some(index);
        }
        if let Some(index) = pending.toggle_effect {
            self.toggle_effect(index);
        }
        if let Some(index) = pending.remove_effect {
            self.remove_effect(index);
        }
        if let Some(index) = pending.select_layer {
            self.select_layer(index);
        }
        if let Some((index, visible)) = pending.set_layer_visible {
            self.set_layer_visible(index, visible);
        }
        if pending.move_layer_up {
            self.move_selected_layer(1);
        }
        if pending.move_layer_down {
            self.move_selected_layer(-1);
        }
        if pending.remove_layer {
            self.remove_selected_layer();
        }
        if let Some(mode) = pending.set_blend {
            self.set_layer_blend(mode);
        }
        if let Some(fit) = pending.set_fit {
            self.set_layer_fit(fit);
        }
        if let Some(kind) = pending.mask_kind {
            self.set_mask_kind(kind);
        }
        if pending.toggle_mask_invert {
            self.toggle_mask_invert();
        }
        if let Some(crop) = pending.quick_crop {
            self.apply_quick_crop(crop);
        }
        if let Some(group) = pending.assign_layer_group {
            self.assign_selected_layer_group(group);
        }
        if pending.add_group_and_assign {
            self.create_group_for_selected();
        }
        if pending.export_clicked {
            self.export_and_report();
        }
    }

    /// Handles brush strokes and freehand lasso drawing on the preview image
    /// when the Mask tab is active.
    fn handle_mask_pointer(&mut self, ctx: &mut PaintCtx<'_>, layout: &EditorShellLayout) {
        let Some(preview_rect) = self.preview_content_rect(layout) else {
            return;
        };
        let normalize = |pointer: [f32; 2]| {
            [
                ((pointer[0] - preview_rect[0]) / preview_rect[2].max(1.0)).clamp(0.0, 1.0),
                ((pointer[1] - preview_rect[1]) / preview_rect[3].max(1.0)).clamp(0.0, 1.0),
            ]
        };
        if self.mask_paint.is_none() {
            if !(ctx.pressed
                && !ctx.claimed
                && ctx.active.is_none()
                && rect_contains(preview_rect, ctx.pointer))
            {
                return;
            }
            if self.inspector_tab != AssetInspectorTab::Mask || self.composite.layers.is_empty() {
                return;
            }
            let layer_index = self.selected_layer.min(self.composite.layers.len() - 1);
            let Some(layer) = self.composite.layers.get(layer_index) else {
                return;
            };
            let kind = layer.mask.kind.clone();
            let point = normalize(ctx.pointer);
            match kind {
                MaskKind::Brush { .. } => {
                    self.push_history();
                    let brush = self.brush.clamped();
                    let Some(layer) = self.composite.layers.get_mut(layer_index) else {
                        return;
                    };
                    if let MaskKind::Brush { strokes } = &mut layer.mask.kind {
                        strokes.push(MaskStroke {
                            points: vec![point],
                            radius: brush.radius,
                            softness: brush.softness,
                            erase: brush.eraser,
                        });
                        let limit = trit_media::MAX_BRUSH_STROKES;
                        if strokes.len() > limit {
                            let excess = strokes.len() - limit;
                            strokes.drain(0..excess);
                        }
                    }
                    self.mask_paint = Some(MaskPaintState::Brush { layer: layer_index });
                    self.mark_dirty();
                    ctx.claimed = true;
                    ctx.active = Some(PAINT_ACTIVE_ID);
                    self.status = "画笔绘制中：在预览图上拖动".to_owned();
                }
                MaskKind::Lasso { feather, .. } => {
                    self.push_history();
                    self.mask_paint = Some(MaskPaintState::Lasso {
                        layer: layer_index,
                        points: vec![point],
                        before: kind,
                        feather,
                    });
                    ctx.claimed = true;
                    ctx.active = Some(PAINT_ACTIVE_ID);
                    self.status = "套索绘制中：在预览图上圈选".to_owned();
                }
                _ => {}
            }
            return;
        }

        ctx.claimed = true;
        ctx.active = Some(PAINT_ACTIVE_ID);
        let point = normalize(ctx.pointer);
        let down = ctx.down || ctx.pressed;
        let Some(state) = self.mask_paint.take() else {
            return;
        };
        match state {
            MaskPaintState::Brush { layer } => {
                if down {
                    if let Some(layer_ref) = self.composite.layers.get_mut(layer)
                        && let MaskKind::Brush { strokes } = &mut layer_ref.mask.kind
                        && let Some(stroke) = strokes.last_mut()
                    {
                        let last = stroke.points.last().copied().unwrap_or(point);
                        let distance =
                            ((last[0] - point[0]).powi(2) + (last[1] - point[1]).powi(2)).sqrt();
                        if distance > 0.004 {
                            if stroke.points.len() < trit_media::MAX_MASK_POINTS {
                                stroke.points.push(point);
                            } else if let Some(end) = stroke.points.last_mut() {
                                *end = point;
                            }
                            self.mark_dirty();
                        }
                    }
                    self.mask_paint = Some(MaskPaintState::Brush { layer });
                } else {
                    self.mark_dirty();
                    self.status = "画笔笔画完成".to_owned();
                }
            }
            MaskPaintState::Lasso {
                layer,
                mut points,
                before,
                feather,
            } => {
                if down {
                    let last = points.last().copied().unwrap_or(point);
                    let distance =
                        ((last[0] - point[0]).powi(2) + (last[1] - point[1]).powi(2)).sqrt();
                    if distance > 0.012 && points.len() < trit_media::MAX_MASK_POINTS {
                        points.push(point);
                    }
                    if points.len() >= 3
                        && let Some(layer_ref) = self.composite.layers.get_mut(layer)
                    {
                        layer_ref.mask.kind = MaskKind::Lasso {
                            points: points.clone(),
                            feather,
                        };
                        self.mark_dirty();
                    }
                    self.mask_paint = Some(MaskPaintState::Lasso {
                        layer,
                        points,
                        before,
                        feather,
                    });
                } else if points.len() >= 3 {
                    if let Some(layer_ref) = self.composite.layers.get_mut(layer) {
                        layer_ref.mask.kind = MaskKind::Lasso { points, feather };
                        self.mark_dirty();
                    }
                    self.status = "套索蒙版完成".to_owned();
                } else {
                    if let Some(layer_ref) = self.composite.layers.get_mut(layer) {
                        layer_ref.mask.kind = before;
                    }
                    self.status = "套索点数不足，已取消".to_owned();
                }
            }
        }
    }

    fn paint_hierarchy(
        &mut self,
        ctx: &mut PaintCtx<'_>,
        layout: &EditorShellLayout,
        pending: &mut PendingActions,
    ) {
        let s = layout.scale;
        let has_font = ctx.has_font;
        let panel = layout.hierarchy;
        let content = draw_editor_panel(
            ctx,
            panel,
            if has_font {
                "层级 Hierarchy"
            } else {
                "HIERARCHY"
            },
            s,
        );
        let [ix, cy0, iw, ch] = content;
        let len = self.composite.layers.len();
        if len == 0 {
            ctx.draw_text(
                ix,
                cy0 + 4.0 * s,
                11.0 * s,
                EDITOR_DIM,
                if has_font {
                    "暂无图层：在下方「项目」选图片"
                } else {
                    "NO LAYERS: PICK AN IMAGE IN PROJECT"
                },
            );
            return;
        }
        self.selected_layer = self.selected_layer.min(len - 1);
        let action_gap = 3.0 * s;
        let action_w = (iw - 2.0 * action_gap) / 3.0;
        let action_h = 22.0 * s;
        let list_h = (ch - action_h - 4.0 * s).max(20.0 * s);
        let row_h = 22.0 * s;
        let visible_rows = ((list_h / row_h).floor() as usize).max(1);
        let list_rect = [ix, cy0, iw, list_h];
        let max_scroll = len.saturating_sub(visible_rows);
        let selected_slot = len.saturating_sub(1 + self.selected_layer);
        if selected_slot < self.layer_scroll {
            self.layer_scroll = selected_slot;
        } else if selected_slot >= self.layer_scroll + visible_rows {
            self.layer_scroll = selected_slot + 1 - visible_rows;
        }
        if ctx.wheel != 0.0 && rect_contains(list_rect, ctx.pointer) && len > visible_rows {
            if ctx.wheel < 0.0 {
                self.layer_scroll = (self.layer_scroll + 1).min(max_scroll);
            } else {
                self.layer_scroll = self.layer_scroll.saturating_sub(1);
            }
        }
        self.layer_scroll = self.layer_scroll.min(max_scroll);
        let rows: Vec<(usize, String, bool, BlendMode, f32, Option<usize>)> = (0..visible_rows)
            .filter_map(|visible_index| {
                let slot = self.layer_scroll + visible_index;
                let index = len.checked_sub(1 + slot)?;
                let layer = self.composite.layers.get(index)?;
                Some((
                    index,
                    layer.name.clone(),
                    layer.visible,
                    layer.blend,
                    layer.opacity,
                    layer.group,
                ))
            })
            .collect();
        for (visible_index, (index, name, visible, blend, opacity, group)) in
            rows.iter().enumerate()
        {
            let row_rect = [ix, cy0 + visible_index as f32 * row_h, iw, row_h - 1.0 * s];
            let eye_rect = [
                row_rect[0] + 3.0 * s,
                row_rect[1] + (row_rect[3] - 11.0 * s) * 0.5,
                11.0 * s,
                11.0 * s,
            ];
            let eye_hover = rect_contains(eye_rect, ctx.pointer);
            let row_hover = rect_contains(row_rect, ctx.pointer) && !eye_hover;
            let selected = *index == self.selected_layer;
            let base = 0xA000 + visible_index as u32 * 2;
            if ctx.try_press(base + 1, eye_hover) {
                pending.set_layer_visible = Some((*index, !*visible));
            } else if ctx.try_press(base, row_hover) {
                pending.select_layer = Some(*index);
            }
            ctx.ui.rect(
                row_rect,
                if selected {
                    EDITOR_ACCENT_FILL
                } else if row_hover {
                    SURFACE_HOVER
                } else {
                    [1.0, 1.0, 1.0, 0.025]
                },
            );
            ctx.ui.outline(
                row_rect,
                if selected {
                    EDITOR_ACCENT
                } else {
                    [0.0, 0.0, 0.0, 0.0]
                },
            );
            ctx.ui.rect(
                eye_rect,
                if *visible {
                    EDITOR_ACCENT
                } else {
                    [1.0, 1.0, 1.0, 0.07]
                },
            );
            ctx.ui
                .outline(eye_rect, if *visible { EDITOR_ACCENT } else { OUTLINE });
            let summary = format!("{} {:.0}%", blend_cn(*blend, has_font), opacity * 100.0);
            let summary_w = ctx.measure(&summary, 8.8 * s);
            ctx.draw_text(
                row_rect[0] + row_rect[2] - summary_w - 4.0 * s,
                row_rect[1] + (row_rect[3] - 11.0 * s * 1.25) * 0.5,
                8.8 * s,
                EDITOR_DIM,
                &summary,
            );
            let label = if let Some(group) = group {
                format!("[G{}] {}", group + 1, name)
            } else {
                name.clone()
            };
            let clip = [
                row_rect[0] + 17.0 * s,
                row_rect[1],
                (row_rect[2] - 17.0 * s - summary_w - 8.0 * s).max(12.0 * s),
                row_rect[3],
            ];
            ctx.ui.push_clip(clip);
            ctx.draw_text(
                row_rect[0] + 17.0 * s,
                row_rect[1] + (row_rect[3] - 11.5 * s * 1.25) * 0.5,
                11.5 * s,
                if *visible { EDITOR_TEXT } else { EDITOR_DIM },
                &label,
            );
            ctx.ui.pop_clip();
        }
        if len > visible_rows {
            let hint = format!("{}/{}", self.layer_scroll + visible_rows.min(len), len);
            let hint_w = ctx.measure(&hint, 8.5 * s);
            ctx.draw_text(
                ix + iw - hint_w - 2.0 * s,
                cy0 + list_h - 10.0 * s,
                8.5 * s,
                EDITOR_DIM,
                &hint,
            );
        }
        let action_y = cy0 + ch - action_h;
        if ctx.button(
            0xA100,
            [ix, action_y, action_w, action_h],
            if has_font { "上移" } else { "UP" },
            false,
            10.5 * s,
        ) {
            pending.move_layer_up = true;
        }
        if ctx.button(
            0xA101,
            [ix + action_w + action_gap, action_y, action_w, action_h],
            if has_font { "下移" } else { "DOWN" },
            false,
            10.5 * s,
        ) {
            pending.move_layer_down = true;
        }
        if ctx.button(
            0xA102,
            [
                ix + 2.0 * (action_w + action_gap),
                action_y,
                action_w,
                action_h,
            ],
            if has_font { "删除" } else { "DEL" },
            false,
            10.5 * s,
        ) {
            pending.remove_layer = true;
        }
    }

    fn paint_project(
        &mut self,
        ctx: &mut PaintCtx<'_>,
        layout: &EditorShellLayout,
        images: &mut Vec<UiImage>,
        pending: &mut PendingActions,
    ) {
        let s = layout.scale;
        let has_font = ctx.has_font;
        let panel = layout.project;
        let content = draw_editor_panel(
            ctx,
            panel,
            if has_font {
                "项目 Project · 素材库"
            } else {
                "PROJECT / ASSETS"
            },
            s,
        );
        let [ix, cy0, iw, ch] = content;
        let bottom = cy0 + ch;
        let mut cy = cy0;
        let tab_gap = 3.0 * s;
        let tab_w = (iw - tab_gap) * 0.5;
        let tab_h = 23.0 * s;
        if ctx.button(
            0xC00,
            [ix, cy, tab_w, tab_h],
            if has_font { "图片" } else { "IMAGES" },
            self.library_tab == AssetLibraryTab::Images,
            11.0 * s,
        ) {
            self.library_tab = AssetLibraryTab::Images;
        }
        if ctx.button(
            0xC01,
            [ix + tab_w + tab_gap, cy, tab_w, tab_h],
            if has_font { "特效预设" } else { "PRESETS" },
            self.library_tab == AssetLibraryTab::Presets,
            11.0 * s,
        ) {
            self.library_tab = AssetLibraryTab::Presets;
        }
        cy += tab_h + 6.0 * s;
        let content_h = (bottom - cy).max(16.0 * s);
        match self.library_tab {
            AssetLibraryTab::Images => {
                let row_h = 50.0 * s;
                let visible = ((content_h / row_h).floor() as usize).max(1);
                let len = self.entry_count();
                if ctx.wheel != 0.0 && rect_contains(panel, ctx.pointer) {
                    if ctx.wheel < 0.0 {
                        self.library_scroll =
                            (self.library_scroll + 1).min(len.saturating_sub(visible));
                    } else {
                        self.library_scroll = self.library_scroll.saturating_sub(1);
                    }
                }
                self.library_scroll = self.library_scroll.min(len.saturating_sub(visible));
                if len == 0 {
                    ctx.draw_text(
                        ix,
                        cy + 6.0 * s,
                        11.0 * s,
                        EDITOR_DIM,
                        if has_font {
                            "暂无图片素材"
                        } else {
                            "NO IMAGES"
                        },
                    );
                }
                let entries: Vec<LibraryEntry> = self
                    .entries()
                    .iter()
                    .skip(self.library_scroll)
                    .take(visible)
                    .cloned()
                    .collect();
                let thumb_side = 36.0 * s;
                for (row_index, entry) in entries.iter().enumerate() {
                    let row_rect = [ix, cy + row_index as f32 * row_h, iw, row_h - 3.0 * s];
                    let plus_rect = [
                        row_rect[0] + row_rect[2] - 22.0 * s,
                        row_rect[1] + (row_rect[3] - 20.0 * s) * 0.5,
                        20.0 * s,
                        20.0 * s,
                    ];
                    let plus_hovered = rect_contains(plus_rect, ctx.pointer);
                    let hovered = rect_contains(row_rect, ctx.pointer) && !plus_hovered;
                    let selected = self.selected_id.as_deref() == Some(entry.id.as_str());
                    if ctx.try_press(0xA80 + row_index as u32, plus_hovered) {
                        pending.click_add_layer = Some(entry.id.clone());
                    } else if ctx.try_press(0xA00 + row_index as u32, hovered) {
                        pending.click_select = Some(entry.id.clone());
                    }
                    ctx.ui.rect(
                        row_rect,
                        if selected {
                            EDITOR_ACCENT_FILL
                        } else if hovered {
                            SURFACE_HOVER
                        } else {
                            [1.0, 1.0, 1.0, 0.025]
                        },
                    );
                    ctx.ui.outline(
                        row_rect,
                        if selected {
                            EDITOR_ACCENT
                        } else {
                            [0.0, 0.0, 0.0, 0.0]
                        },
                    );
                    let thumb_rect = [
                        row_rect[0] + 5.0 * s,
                        row_rect[1] + (row_rect[3] - thumb_side) * 0.5,
                        thumb_side,
                        thumb_side,
                    ];
                    ctx.ui.rect(thumb_rect, [0.0, 0.0, 0.0, 0.35]);
                    ctx.ui.outline(thumb_rect, OUTLINE);
                    if let Some((_, thumb)) = self
                        .thumbs
                        .iter()
                        .find(|(thumb_id, _)| thumb_id == &entry.id)
                    {
                        images.push(UiImage {
                            rect_px: thumb_rect,
                            corner_radius_px: 3.0 * s,
                            width: thumb.width,
                            height: thumb.height,
                            rgba8: thumb.pixels.clone(),
                        });
                    }
                    ctx.ui.rect(
                        plus_rect,
                        if plus_hovered {
                            EDITOR_ACCENT_FILL
                        } else {
                            [1.0, 1.0, 1.0, 0.07]
                        },
                    );
                    ctx.ui.outline(
                        plus_rect,
                        if plus_hovered { EDITOR_ACCENT } else { OUTLINE },
                    );
                    let plus_w = ctx.measure("+", 13.0 * s);
                    ctx.draw_text(
                        plus_rect[0] + (plus_rect[2] - plus_w) * 0.5,
                        plus_rect[1] + (plus_rect[3] - 13.0 * s * 1.25) * 0.5,
                        13.0 * s,
                        if plus_hovered {
                            EDITOR_ACCENT
                        } else {
                            EDITOR_TEXT
                        },
                        "+",
                    );
                    let text_x = thumb_rect[0] + thumb_side + 6.0 * s;
                    let clip = [
                        text_x,
                        row_rect[1],
                        (plus_rect[0] - text_x - 3.0 * s).max(10.0 * s),
                        row_rect[3],
                    ];
                    ctx.ui.push_clip(clip);
                    ctx.draw_text(
                        text_x,
                        row_rect[1] + 4.0 * s,
                        11.5 * s,
                        EDITOR_TEXT,
                        &entry.name,
                    );
                    let tags = if entry.tags.is_empty() {
                        String::new()
                    } else {
                        format!(" · /{}", entry.tags.join("/"))
                    };
                    ctx.draw_text(
                        text_x,
                        row_rect[1] + 21.0 * s,
                        9.5 * s,
                        EDITOR_DIM,
                        &format!("{}×{}{}", entry.width, entry.height, tags),
                    );
                    ctx.ui.pop_clip();
                }
            }
            AssetLibraryTab::Presets => {
                let row_h = 36.0 * s;
                for (index, preset) in self.presets.iter().enumerate() {
                    let row_rect = [ix, cy + index as f32 * row_h, iw, row_h - 3.0 * s];
                    if row_rect[1] + row_rect[3] > bottom {
                        break;
                    }
                    let hovered = rect_contains(row_rect, ctx.pointer);
                    let active_effects = self.selected_layer().map(|layer| &layer.edits.effects);
                    let selected =
                        active_effects == Some(&preset.effects) && !preset.effects.is_empty();
                    if ctx.try_press(0xB00 + index as u32, hovered) {
                        pending.click_preset = Some(preset.id.to_owned());
                    }
                    ctx.ui.rect(
                        row_rect,
                        if selected {
                            EDITOR_ACCENT_FILL
                        } else if hovered {
                            SURFACE_HOVER
                        } else {
                            [1.0, 1.0, 1.0, 0.025]
                        },
                    );
                    ctx.ui.outline(
                        row_rect,
                        if selected {
                            EDITOR_ACCENT
                        } else {
                            [0.0, 0.0, 0.0, 0.0]
                        },
                    );
                    ctx.ui.push_clip(row_rect);
                    ctx.draw_text(
                        row_rect[0] + 6.0 * s,
                        row_rect[1] + 3.0 * s,
                        11.5 * s,
                        EDITOR_TEXT,
                        preset_cn(preset, has_font),
                    );
                    ctx.draw_text(
                        row_rect[0] + 6.0 * s,
                        row_rect[1] + 18.0 * s,
                        9.0 * s,
                        EDITOR_DIM,
                        preset_desc_cn(preset.id, has_font),
                    );
                    ctx.ui.pop_clip();
                }
            }
        }
    }

    fn paint_viewport(
        &self,
        ctx: &mut PaintCtx<'_>,
        layout: &EditorShellLayout,
        images: &mut Vec<UiImage>,
    ) {
        let s = layout.scale;
        let has_font = ctx.has_font;
        let content = draw_editor_panel(
            ctx,
            layout.viewport,
            if has_font {
                "场景 Scene · 预览"
            } else {
                "SCENE VIEW"
            },
            s,
        );
        let [ix, cy, iw, ch] = content;
        ctx.ui.rect(content, EDITOR_VIEWPORT);
        let grid_step = 24.0 * s;
        let grid_color = [1.0, 1.0, 1.0, 0.028];
        let mut gx = ix + grid_step;
        while gx < ix + iw {
            ctx.ui.rect([gx, cy, 1.0, ch], grid_color);
            gx += grid_step;
        }
        let mut gy = cy + grid_step;
        while gy < cy + ch {
            ctx.ui.rect([ix, gy, iw, 1.0], grid_color);
            gy += grid_step;
        }
        let name = self.selected_id.as_deref().unwrap_or("-");
        ctx.draw_text_clipped(
            ix + 4.0 * s,
            cy + 3.0 * s,
            9.5 * s,
            EDITOR_DIM,
            &format!("{} · {name}", if has_font { "预览" } else { "PREVIEW" }),
            content,
        );
        let Some(rect) = self.preview_content_rect(layout) else {
            let hint = if has_font {
                "在左下「项目」选择一张图片开始编辑"
            } else {
                "PICK AN IMAGE IN PROJECT TO START"
            };
            let hint_w = ctx.measure(hint, 11.5 * s);
            ctx.draw_text_clipped(
                ix + (iw - hint_w) * 0.5,
                cy + ch * 0.45,
                11.5 * s,
                EDITOR_DIM,
                hint,
                content,
            );
            return;
        };
        if let Some(baked) = self.baked.as_ref() {
            images.push(UiImage {
                rect_px: rect,
                corner_radius_px: 4.0 * s,
                width: baked.width,
                height: baked.height,
                rgba8: baked.pixels.clone(),
            });
            let enabled = self.selected_layer().map_or(0, |layer| {
                layer
                    .edits
                    .effects
                    .iter()
                    .filter(|clip| clip.enabled)
                    .count()
            });
            let info = format!(
                "{}×{} · {} 图层 · 选中层 {} 个效果",
                baked.width,
                baked.height,
                self.composite.layers.len(),
                enabled
            );
            let strip_y = cy + ch - 20.0 * s;
            ctx.ui
                .rect([ix, strip_y, iw, 20.0 * s], [0.0, 0.0, 0.0, 0.55]);
            ctx.draw_text_clipped(
                ix + 6.0 * s,
                strip_y + 3.0 * s,
                9.5 * s,
                EDITOR_DIM,
                &info,
                [ix, strip_y, iw, 20.0 * s],
            );
            if self.inspector_tab == AssetInspectorTab::Mask
                && self
                    .selected_layer()
                    .is_some_and(|layer| layer.mask.needs_raster())
            {
                let tip = if has_font {
                    "蒙版工具：在预览图上按住拖动"
                } else {
                    "MASK TOOL: DRAG ON IMAGE"
                };
                let tip_w = ctx.measure(tip, 9.5 * s);
                ctx.draw_text_clipped(
                    ix + iw - tip_w - 6.0 * s,
                    strip_y + 3.0 * s,
                    9.5 * s,
                    EDITOR_ACCENT,
                    tip,
                    [ix, strip_y, iw, 20.0 * s],
                );
            }
        }
    }

    fn paint_inspector(
        &mut self,
        ctx: &mut PaintCtx<'_>,
        layout: &EditorShellLayout,
        pending: &mut PendingActions,
    ) {
        let s = layout.scale;
        let has_font = ctx.has_font;
        let content = draw_editor_panel(
            ctx,
            layout.inspector,
            if has_font {
                "检查器 Inspector"
            } else {
                "INSPECTOR"
            },
            s,
        );
        let [ix, cy0, iw, ch] = content;
        if self.composite.layers.is_empty() {
            ctx.draw_text(
                ix,
                cy0 + 4.0 * s,
                11.5 * s,
                EDITOR_DIM,
                if has_font {
                    "未选择对象：在左侧项目选择图片"
                } else {
                    "NOTHING SELECTED"
                },
            );
            return;
        }
        if self.beginner {
            self.paint_beginner_inspector(ctx, ix, cy0, iw, ch, s, pending);
            return;
        }
        let tab_gap = 3.0 * s;
        let tab_w = (iw - 3.0 * tab_gap) / 4.0;
        let tab_h = 25.0 * s;
        let tabs: [(AssetInspectorTab, &str, &str); 4] = [
            (AssetInspectorTab::Crop, "裁剪", "CROP"),
            (AssetInspectorTab::Effects, "特效", "FX"),
            (AssetInspectorTab::Layers, "图层", "LAYERS"),
            (AssetInspectorTab::Mask, "蒙版", "MASK"),
        ];
        for (index, (tab, cn, en)) in tabs.into_iter().enumerate() {
            let label = if has_font { cn } else { en };
            if ctx.button(
                0xC10 + index as u32,
                [ix + index as f32 * (tab_w + tab_gap), cy0, tab_w, tab_h],
                label,
                self.inspector_tab == tab,
                11.0 * s,
            ) {
                self.inspector_tab = tab;
            }
        }
        let cy = cy0 + tab_h + 8.0 * s;
        let content_bottom = cy0 + ch;
        match self.inspector_tab {
            AssetInspectorTab::Crop => {
                self.paint_crop_tab(ctx, ix, iw, cy, content_bottom, s, pending)
            }
            AssetInspectorTab::Effects => {
                self.paint_effects_tab(ctx, ix, iw, cy, content_bottom, s, pending)
            }
            AssetInspectorTab::Layers => {
                self.paint_layers_tab(ctx, ix, iw, cy, content_bottom, s, pending)
            }
            AssetInspectorTab::Mask => {
                self.paint_mask_tab(ctx, ix, iw, cy, content_bottom, s, pending)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_beginner_inspector(
        &mut self,
        ctx: &mut PaintCtx<'_>,
        ix: f32,
        cy0: f32,
        iw: f32,
        ch: f32,
        s: f32,
        pending: &mut PendingActions,
    ) {
        let has_font = ctx.has_font;
        let Some(layer) = self.selected_layer() else {
            return;
        };
        let layer_name = layer.name.clone();
        let asset_label = layer
            .asset
            .clone()
            .or_else(|| self.selected_id.clone())
            .unwrap_or_default();
        let layer_index = self.selected_layer;
        let layer_count = self.composite.layers.len();
        let mut opacity = layer.opacity;
        let mut scale = layer.placement.scale;
        let blend = layer.blend;
        let mask_selected = matches!(layer.mask.kind, MaskKind::None);
        let radial_selected = matches!(layer.mask.kind, MaskKind::Radial { .. });
        let linear_selected = matches!(layer.mask.kind, MaskKind::Linear { .. });
        let mut cy = cy0;
        ctx.draw_text(ix, cy, 14.5 * s, EDITOR_TEXT, &layer_name);
        cy += 19.0 * s;
        ctx.draw_text(
            ix,
            cy,
            9.5 * s,
            EDITOR_ACCENT,
            &format!("图层 {}/{} · {asset_label}", layer_index + 1, layer_count),
        );
        cy += 17.0 * s;
        let opacity_rect = [ix, cy, iw, 26.0 * s];
        self.record_before_slider(ctx, opacity_rect);
        if ctx.slider_row(
            0xF50,
            opacity_rect,
            "不透明度 Opacity",
            &mut opacity,
            0.0,
            1.0,
            ValueFormat::Percent,
            s,
        ) && let Some(layer) = self.composite.layers.get_mut(self.selected_layer)
        {
            layer.opacity = opacity.clamp(0.0, 1.0);
            self.mark_dirty();
        }
        cy += 26.0 * s;
        let scale_rect = [ix, cy, iw, 26.0 * s];
        self.record_before_slider(ctx, scale_rect);
        if ctx.slider_row(
            0xF60,
            scale_rect,
            "缩放 Scale",
            &mut scale,
            0.1,
            4.0,
            ValueFormat::Float2,
            s,
        ) && let Some(layer) = self.composite.layers.get_mut(self.selected_layer)
        {
            layer.placement = LayerPlacement {
                scale,
                ..layer.placement
            }
            .clamped();
            self.mark_dirty();
        }
        cy += 26.0 * s + 7.0 * s;

        ctx.draw_text(
            ix,
            cy,
            10.5 * s,
            EDITOR_DIM,
            if has_font { "混合 Blend" } else { "BLEND" },
        );
        cy += 14.0 * s;
        let gap = 3.0 * s;
        let bw = (iw - 2.0 * gap) / 3.0;
        let bh = 23.0 * s;
        for (index, mode) in [BlendMode::Normal, BlendMode::Multiply, BlendMode::Screen]
            .into_iter()
            .enumerate()
        {
            if ctx.button(
                0xF70 + index as u32,
                [ix + index as f32 * (bw + gap), cy, bw, bh],
                blend_cn(mode, has_font),
                blend == mode,
                10.5 * s,
            ) {
                pending.set_blend = Some(mode);
            }
        }
        cy += bh + 7.0 * s;

        ctx.draw_text(
            ix,
            cy,
            10.5 * s,
            EDITOR_DIM,
            if has_font {
                "一键风格 Presets"
            } else {
                "QUICK PRESETS"
            },
        );
        cy += 14.0 * s;
        let pgap = 3.0 * s;
        let pw = (iw - pgap) * 0.5;
        let ph = 24.0 * s;
        let preset_count = self.presets.len().min(6);
        for index in 0..preset_count {
            let preset = &self.presets[index];
            let active = self
                .selected_layer()
                .is_some_and(|layer| layer.edits.effects == preset.effects);
            let col = index % 2;
            let row = index / 2;
            if ctx.button(
                0xB80 + index as u32,
                [
                    ix + col as f32 * (pw + pgap),
                    cy + row as f32 * (ph + pgap),
                    pw,
                    ph,
                ],
                preset_cn(preset, has_font),
                active,
                10.5 * s,
            ) {
                pending.click_preset = Some(preset.id.to_owned());
            }
        }
        cy += 3.0 * (ph + pgap) + 6.0 * s;

        ctx.draw_text(
            ix,
            cy,
            10.5 * s,
            EDITOR_DIM,
            if has_font { "蒙版 Mask" } else { "MASK" },
        );
        cy += 14.0 * s;
        let mbw = (iw - 2.0 * gap) / 3.0;
        let mask_buttons: [(&str, &str, bool, MaskKind); 3] = [
            ("无", "NONE", mask_selected, MaskKind::None),
            ("径向", "RADIAL", radial_selected, MaskKind::radial()),
            ("线性", "LINEAR", linear_selected, MaskKind::linear()),
        ];
        for (index, (cn, en, selected, kind)) in mask_buttons.into_iter().enumerate() {
            if ctx.button(
                0xC60 + index as u32,
                [ix + index as f32 * (mbw + gap), cy, mbw, bh],
                if has_font { cn } else { en },
                selected,
                10.5 * s,
            ) {
                pending.mask_kind = Some(kind);
            }
        }
        cy += bh + 8.0 * s;

        let help_top = cy;
        let help_h = (cy0 + ch - help_top).max(0.0);
        if help_h > 30.0 * s {
            let help_rect = [ix, help_top, iw, help_h];
            ctx.ui.rect(help_rect, [0.0, 0.0, 0.0, 0.22]);
            ctx.ui.outline(help_rect, EDITOR_BORDER);
            let px = 9.8 * s;
            let mut hy = help_top + 5.0 * s;
            let lines: &[&str] = if has_font {
                &[
                    "新手步骤",
                    "1. 左下「项目」选择图片或点 + 添加图层",
                    "2. 左上「层级」选中要修改的图层",
                    "3. 在这里调不透明度/风格/蒙版",
                    "4. 右上角「导出 PNG」保存到素材库",
                    "画笔/套索/多图层混合：点右上「专业」",
                ]
            } else {
                &[
                    "BEGINNER STEPS",
                    "1. PROJECT: pick image or + layer",
                    "2. HIERARCHY: select a layer",
                    "3. TUNE opacity / preset / mask",
                    "4. EXPORT PNG in the top toolbar",
                    "Paint/lasso/compositing: switch PRO",
                ]
            };
            for (line_index, line) in lines.iter().enumerate() {
                if hy + px > help_top + help_h {
                    break;
                }
                let color = if line_index == 0 {
                    EDITOR_ACCENT
                } else {
                    EDITOR_DIM
                };
                ctx.draw_text_clipped(help_rect[0] + 7.0 * s, hy, px, color, line, help_rect);
                hy += px * 1.5;
            }
        }
    }

    fn paint_console(&self, ctx: &mut PaintCtx<'_>, layout: &EditorShellLayout) {
        let s = layout.scale;
        let has_font = ctx.has_font;
        let stats = self.composite_cache.stats();
        let mode = if self.beginner {
            if has_font { "新手" } else { "EASY" }
        } else if has_font {
            "专业"
        } else {
            "PRO"
        };
        let first = if self.status.is_empty() {
            if has_font {
                format!("就绪 · {mode}模式 · 点击左侧项目开始编辑")
            } else {
                format!("READY · {mode} MODE")
            }
        } else {
            self.status.clone()
        };
        let second = if has_font {
            format!(
                "图层 {}/{} · 组 {}/{} · 选中 {} · 缓存 编辑 {}/{} 蒙版 {}/{} 组 {}/{}",
                self.composite.layers.len(),
                MAX_LAYERS,
                self.composite.groups.len(),
                CompositeDocument::MAX_GROUPS,
                self.selected_id.as_deref().unwrap_or("-"),
                stats.edited_hits,
                stats.edited_misses,
                stats.mask_hits,
                stats.mask_misses,
                stats.group_hits,
                stats.group_misses
            )
        } else {
            format!(
                "layers {}/{} groups {}/{} selected {} cache L{}/{} M{}/{} G{}/{}",
                self.composite.layers.len(),
                MAX_LAYERS,
                self.composite.groups.len(),
                CompositeDocument::MAX_GROUPS,
                self.selected_id.as_deref().unwrap_or("-"),
                stats.edited_hits,
                stats.edited_misses,
                stats.mask_hits,
                stats.mask_misses,
                stats.group_hits,
                stats.group_misses
            )
        };
        let third = if has_font {
            format!(
                "{} · Ctrl+Z 撤销 · Ctrl+Y 重做 · 专业模式: 裁剪/特效/图层组/蒙版",
                if self.beginner {
                    "新手模式：项目 → 层级 → 检查器 → 导出"
                } else {
                    "专业模式：完整属性面板"
                }
            )
        } else {
            "Ctrl+Z UNDO  Ctrl+Y REDO  PRO: CROP/FX/LAYERS/MASK".to_owned()
        };
        paint_console_panel(ctx, layout.console, s, &[first, second, third]);
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_crop_tab(
        &mut self,
        ctx: &mut PaintCtx<'_>,
        ix: f32,
        iw: f32,
        mut cy: f32,
        content_bottom: f32,
        s: f32,
        pending: &mut PendingActions,
    ) {
        let has_font = ctx.has_font;
        let Some(layer) = self.selected_layer() else {
            return;
        };
        let (source_w, source_h) = (layer.source.width, layer.source.height);
        let (_, _, out_w, out_h) = layer.edits.crop.pixel_rect(source_w, source_h);
        let info = format!("源 {source_w}×{source_h} · 输出 {out_w}×{out_h}");
        ctx.draw_text(ix, cy, 10.5 * s, TEXT_DIM, &info);
        cy += 19.0 * s;
        let row_h = 32.0 * s;
        let mut crop = layer.edits.crop;
        let mut changed = false;
        let max_x: f32 = (1.0_f32 - crop.width).max(0.0);
        let max_y: f32 = (1.0_f32 - crop.height).max(0.0);
        let rect_x = [ix, cy, iw, row_h];
        self.record_before_slider(ctx, rect_x);
        changed |= ctx.slider_row(
            0x700,
            rect_x,
            "左 X",
            &mut crop.x,
            0.0,
            max_x,
            ValueFormat::Percent,
            s,
        );
        cy += row_h;
        let rect_y = [ix, cy, iw, row_h];
        self.record_before_slider(ctx, rect_y);
        changed |= ctx.slider_row(
            0x701,
            rect_y,
            "上 Y",
            &mut crop.y,
            0.0,
            max_y,
            ValueFormat::Percent,
            s,
        );
        cy += row_h;
        let rect_w = [ix, cy, iw, row_h];
        self.record_before_slider(ctx, rect_w);
        changed |= ctx.slider_row(
            0x702,
            rect_w,
            "宽 Width",
            &mut crop.width,
            0.1,
            1.0,
            ValueFormat::Percent,
            s,
        );
        cy += row_h;
        let rect_h = [ix, cy, iw, row_h];
        self.record_before_slider(ctx, rect_h);
        changed |= ctx.slider_row(
            0x703,
            rect_h,
            "高 Height",
            &mut crop.height,
            0.1,
            1.0,
            ValueFormat::Percent,
            s,
        );
        cy += row_h + 6.0 * s;
        if changed && let Some(layer) = self.composite.layers.get_mut(self.selected_layer) {
            layer.edits.crop = crop.clamped();
            self.mark_dirty();
        }
        if cy + 26.0 * s <= content_bottom {
            ctx.draw_text(
                ix,
                cy,
                11.5 * s,
                TEXT_DIM,
                if has_font {
                    "快捷裁剪"
                } else {
                    "QUICK CROP"
                },
            );
            cy += 16.0 * s;
            let gap = 4.0 * s;
            let bw = (iw - 3.0 * gap) / 4.0;
            let bh = 26.0 * s;
            let buttons: [(&str, CropRect); 4] = [
                (if has_font { "原始" } else { "FULL" }, CropRect::full()),
                (
                    if has_font { "方形" } else { "1:1" },
                    CropRect::centered_aspect(1.0),
                ),
                ("4:3", CropRect::centered_aspect(4.0 / 3.0)),
                ("16:9", CropRect::centered_aspect(16.0 / 9.0)),
            ];
            for (index, (label, crop_value)) in buttons.into_iter().enumerate() {
                if ctx.button(
                    0xC20 + index as u32,
                    [ix + index as f32 * (bw + gap), cy, bw, bh],
                    label,
                    false,
                    11.0 * s,
                ) {
                    pending.quick_crop = Some(crop_value);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_effects_tab(
        &mut self,
        ctx: &mut PaintCtx<'_>,
        ix: f32,
        iw: f32,
        mut cy: f32,
        content_bottom: f32,
        s: f32,
        pending: &mut PendingActions,
    ) {
        let has_font = ctx.has_font;
        ctx.draw_text(
            ix,
            cy,
            11.5 * s,
            TEXT_DIM,
            if has_font {
                "添加效果"
            } else {
                "ADD EFFECT"
            },
        );
        cy += 16.0 * s;
        let gap = 4.0 * s;
        let bw = (iw - 3.0 * gap) / 4.0;
        let bh = 25.0 * s;
        let palette = EffectKind::palette();
        for (index, kind) in palette.into_iter().enumerate() {
            let col = index % 4;
            let row = index / 4;
            let rect = [
                ix + col as f32 * (bw + gap),
                cy + row as f32 * (bh + gap),
                bw,
                bh,
            ];
            if ctx.button(
                0xC30 + index as u32,
                rect,
                effect_short_cn(kind, has_font),
                false,
                11.0 * s,
            ) {
                pending.add_effect = Some(kind);
            }
        }
        cy += 2.0 * bh + gap + 10.0 * s;
        let effects_len = self
            .selected_layer()
            .map_or(0, |layer| layer.edits.effects.len());
        let count = format!("{effects_len}/{}", ImageDocument::MAX_EFFECTS);
        ctx.draw_text(
            ix,
            cy,
            11.5 * s,
            TEXT_DIM,
            &format!(
                "{} {count}",
                if has_font {
                    "特效栈"
                } else {
                    "EFFECT STACK"
                }
            ),
        );
        cy += 16.0 * s;
        let list_rows = 4usize;
        let row_h = 24.0 * s;
        let list_rect = [ix, cy, iw, list_rows as f32 * row_h];
        if ctx.wheel != 0.0 && rect_contains(list_rect, ctx.pointer) && effects_len > list_rows {
            if ctx.wheel < 0.0 {
                self.effect_scroll = (self.effect_scroll + 1).min(effects_len - list_rows);
            } else {
                self.effect_scroll = self.effect_scroll.saturating_sub(1);
            }
        }
        self.effect_scroll = self
            .effect_scroll
            .min(effects_len.saturating_sub(list_rows));
        if let Some(selected) = self.selected_effect
            && selected < effects_len
        {
            self.reveal_effect(selected);
        }
        if effects_len == 0 {
            ctx.draw_text(
                ix + 2.0 * s,
                cy + 8.0 * s,
                11.0 * s,
                TEXT_DIM,
                if has_font {
                    "尚未添加效果，点击上方按钮添加"
                } else {
                    "NO EFFECTS YET"
                },
            );
        }
        let visible = effects_len
            .saturating_sub(self.effect_scroll)
            .min(list_rows);
        for visible_index in 0..visible {
            let index = self.effect_scroll + visible_index;
            let Some(layer) = self.selected_layer() else {
                break;
            };
            let Some(clip) = layer.edits.effects.get(index) else {
                break;
            };
            let kind = clip.kind;
            let enabled = clip.enabled;
            let selected = self.selected_effect == Some(index);
            let row_rect = [ix, cy + visible_index as f32 * row_h, iw, row_h - 2.0 * s];
            let check_rect = [
                row_rect[0] + 5.0 * s,
                row_rect[1] + (row_rect[3] - 12.0 * s) * 0.5,
                12.0 * s,
                12.0 * s,
            ];
            let remove_rect = [
                row_rect[0] + row_rect[2] - 24.0 * s,
                row_rect[1] + (row_rect[3] - 18.0 * s) * 0.5,
                19.0 * s,
                18.0 * s,
            ];
            let check_hover = rect_contains(check_rect, ctx.pointer);
            let remove_hover = rect_contains(remove_rect, ctx.pointer);
            let row_hover = rect_contains(row_rect, ctx.pointer) && !check_hover && !remove_hover;
            let base = 0xE00 + visible_index as u32 * 3;
            if ctx.try_press(base + 2, remove_hover) {
                pending.remove_effect = Some(index);
            } else if ctx.try_press(base + 1, check_hover) {
                pending.toggle_effect = Some(index);
            } else if ctx.try_press(base, row_hover) {
                pending.select_effect = Some(index);
            }
            ctx.ui.rect(
                row_rect,
                if selected {
                    ACCENT_FILL
                } else if row_hover {
                    SURFACE_HOVER
                } else {
                    SURFACE
                },
            );
            ctx.ui.outline(
                row_rect,
                if selected {
                    ACCENT
                } else {
                    [1.0, 1.0, 1.0, 0.10]
                },
            );
            ctx.ui.rect(
                check_rect,
                if enabled {
                    ACCENT
                } else {
                    [1.0, 1.0, 1.0, 0.07]
                },
            );
            ctx.ui
                .outline(check_rect, if enabled { ACCENT } else { OUTLINE });
            ctx.draw_text(
                row_rect[0] + 23.0 * s,
                row_rect[1] + (row_rect[3] - 12.0 * s * 1.25) * 0.5,
                12.0 * s,
                if enabled { TEXT } else { TEXT_DIM },
                effect_label(kind, has_font),
            );
            let x_color = if remove_hover {
                [1.0, 0.45, 0.42, 1.0]
            } else {
                TEXT_DIM
            };
            let x_w = ctx.measure("×", 13.0 * s);
            ctx.draw_text(
                remove_rect[0] + (remove_rect[2] - x_w) * 0.5,
                remove_rect[1] + (remove_rect[3] - 13.0 * s * 1.25) * 0.5,
                13.0 * s,
                x_color,
                "×",
            );
        }
        cy += list_rows as f32 * row_h + 8.0 * s;
        if effects_len > list_rows {
            let hint = format!(
                "滚轮滚动 · {}/{}",
                self.effect_scroll + visible,
                effects_len
            );
            ctx.draw_text(ix + 2.0 * s, cy - 4.0 * s, 9.5 * s, TEXT_DIM, &hint);
        }
        if cy < content_bottom {
            if let Some(index) = self.selected_effect {
                let Some(layer) = self.selected_layer() else {
                    return;
                };
                if let Some(clip) = layer.edits.effects.get(index) {
                    let mut kind = clip.kind;
                    let title = format!(
                        "{} · {}",
                        effect_label(kind, has_font),
                        if has_font { "参数" } else { "PARAMS" }
                    );
                    ctx.draw_text(ix, cy, 12.0 * s, ACCENT, &title);
                    cy += 17.0 * s;
                    let params = kind.params();
                    let row_h = 30.0 * s;
                    let mut changed = false;
                    for (param_index, param) in params.iter().enumerate() {
                        if cy + row_h > content_bottom + 4.0 * s {
                            break;
                        }
                        let mut value = param.value;
                        let label = effect_param_label(kind, param_index, has_font);
                        let format = match param.unit {
                            ParamUnit::Scalar => ValueFormat::Float2,
                            ParamUnit::Percent => ValueFormat::Percent,
                            ParamUnit::SignedPercent => ValueFormat::SignedPercent,
                            ParamUnit::Pixel => ValueFormat::Px,
                            ParamUnit::Degree => ValueFormat::Degree,
                        };
                        let rect = [ix, cy, iw, row_h];
                        self.record_before_slider(ctx, rect);
                        if ctx.slider_row(
                            0xD10 + param_index as u32,
                            rect,
                            label,
                            &mut value,
                            param.min,
                            param.max,
                            format,
                            s,
                        ) {
                            kind = kind.set_param(param_index, value);
                            changed = true;
                        }
                        cy += row_h;
                    }
                    if changed
                        && let Some(layer) = self.composite.layers.get_mut(self.selected_layer)
                        && let Some(clip) = layer.edits.effects.get_mut(index)
                    {
                        clip.kind = kind.clamped();
                        self.mark_dirty();
                    }
                }
            } else {
                ctx.draw_text(
                    ix,
                    cy + 2.0 * s,
                    11.0 * s,
                    TEXT_DIM,
                    if has_font {
                        "选择一个特效层进行调参"
                    } else {
                        "SELECT A CLIP TO EDIT"
                    },
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_layers_tab(
        &mut self,
        ctx: &mut PaintCtx<'_>,
        ix: f32,
        iw: f32,
        mut cy: f32,
        _content_bottom: f32,
        s: f32,
        pending: &mut PendingActions,
    ) {
        let has_font = ctx.has_font;
        let len = self.composite.layers.len();
        if len == 0 {
            return;
        }
        self.selected_layer = self.selected_layer.min(len - 1);
        ctx.draw_text(
            ix,
            cy,
            11.5 * s,
            TEXT_DIM,
            if has_font {
                "图层（上层在前）"
            } else {
                "LAYERS (TOP FIRST)"
            },
        );
        let count = format!("{len}/{MAX_LAYERS}");
        let count_w = ctx.measure(&count, 10.0 * s);
        ctx.draw_text(ix + iw - count_w, cy + 1.0 * s, 10.0 * s, TEXT_DIM, &count);
        cy += 15.0 * s;
        let row_h = 23.0 * s;
        let list_rect = [ix, cy, iw, LAYER_ROWS as f32 * row_h];
        let max_scroll = len.saturating_sub(LAYER_ROWS);
        let selected_slot = len.saturating_sub(1 + self.selected_layer);
        if selected_slot < self.layer_scroll {
            self.layer_scroll = selected_slot;
        } else if selected_slot >= self.layer_scroll + LAYER_ROWS {
            self.layer_scroll = selected_slot + 1 - LAYER_ROWS;
        }
        if ctx.wheel != 0.0 && rect_contains(list_rect, ctx.pointer) && len > LAYER_ROWS {
            if ctx.wheel < 0.0 {
                self.layer_scroll = (self.layer_scroll + 1).min(max_scroll);
            } else {
                self.layer_scroll = self.layer_scroll.saturating_sub(1);
            }
        }
        self.layer_scroll = self.layer_scroll.min(max_scroll);
        let rows: Vec<(usize, String, bool, BlendMode, f32)> = (0..LAYER_ROWS)
            .filter_map(|visible_index| {
                let slot = self.layer_scroll + visible_index;
                let index = len.checked_sub(1 + slot)?;
                let layer = self.composite.layers.get(index)?;
                Some((
                    index,
                    layer.name.clone(),
                    layer.visible,
                    layer.blend,
                    layer.opacity,
                ))
            })
            .collect();
        for (visible_index, (index, name, visible, blend, opacity)) in rows.iter().enumerate() {
            let row_rect = [ix, cy + visible_index as f32 * row_h, iw, row_h - 2.0 * s];
            let eye_rect = [
                row_rect[0] + 5.0 * s,
                row_rect[1] + (row_rect[3] - 12.0 * s) * 0.5,
                12.0 * s,
                12.0 * s,
            ];
            let eye_hover = rect_contains(eye_rect, ctx.pointer);
            let row_hover = rect_contains(row_rect, ctx.pointer) && !eye_hover;
            let selected = *index == self.selected_layer;
            let base = 0xF00 + visible_index as u32 * 2;
            if ctx.try_press(base + 1, eye_hover) {
                pending.set_layer_visible = Some((*index, !*visible));
            } else if ctx.try_press(base, row_hover) {
                pending.select_layer = Some(*index);
            }
            ctx.ui.rect(
                row_rect,
                if selected {
                    ACCENT_FILL
                } else if row_hover {
                    SURFACE_HOVER
                } else {
                    SURFACE
                },
            );
            ctx.ui.outline(
                row_rect,
                if selected {
                    ACCENT
                } else {
                    [1.0, 1.0, 1.0, 0.10]
                },
            );
            ctx.ui.rect(
                eye_rect,
                if *visible {
                    ACCENT
                } else {
                    [1.0, 1.0, 1.0, 0.07]
                },
            );
            ctx.ui
                .outline(eye_rect, if *visible { ACCENT } else { OUTLINE });
            let summary = format!("{} {:.0}%", blend_cn(*blend, has_font), opacity * 100.0);
            let summary_w = ctx.measure(&summary, 9.0 * s);
            ctx.draw_text(
                row_rect[0] + row_rect[2] - summary_w - 5.0 * s,
                row_rect[1] + (row_rect[3] - 11.5 * s * 1.25) * 0.5,
                9.0 * s,
                TEXT_DIM,
                &summary,
            );
            let clip = [
                row_rect[0] + 21.0 * s,
                row_rect[1],
                (row_rect[2] - 21.0 * s - summary_w - 10.0 * s).max(10.0 * s),
                row_rect[3],
            ];
            ctx.ui.push_clip(clip);
            ctx.draw_text(
                row_rect[0] + 21.0 * s,
                row_rect[1] + (row_rect[3] - 12.0 * s * 1.25) * 0.5,
                12.0 * s,
                if *visible { TEXT } else { TEXT_DIM },
                name,
            );
            ctx.ui.pop_clip();
        }
        cy += LAYER_ROWS as f32 * row_h + 4.0 * s;
        let action_gap = 4.0 * s;
        let action_w = (iw - 2.0 * action_gap) / 3.0;
        let action_h = 23.0 * s;
        if ctx.button(
            0xF40,
            [ix, cy, action_w, action_h],
            if has_font { "上移" } else { "UP" },
            false,
            11.0 * s,
        ) {
            pending.move_layer_up = true;
        }
        if ctx.button(
            0xF41,
            [ix + action_w + action_gap, cy, action_w, action_h],
            if has_font { "下移" } else { "DOWN" },
            false,
            11.0 * s,
        ) {
            pending.move_layer_down = true;
        }
        if ctx.button(
            0xF42,
            [ix + 2.0 * (action_w + action_gap), cy, action_w, action_h],
            if has_font { "删除" } else { "DELETE" },
            false,
            11.0 * s,
        ) {
            pending.remove_layer = true;
        }
        cy += action_h + 5.0 * s;

        // Group assignment chips: [No group] [G1] ... [G4] [+]
        let Some(layer_group) = self
            .composite
            .layers
            .get(self.selected_layer)
            .map(|l| l.group)
        else {
            return;
        };
        let group_count = self.composite.groups.len();
        let chip_count = group_count + 2;
        let chip_gap = 3.0 * s;
        let chip_w = (iw - (chip_count - 1) as f32 * chip_gap) / chip_count as f32;
        let chip_h = 21.0 * s;
        for slot in 0..chip_count {
            let rect = [ix + slot as f32 * (chip_w + chip_gap), cy, chip_w, chip_h];
            let (label, selected, action_id) = if slot == 0 {
                (
                    if has_font { "无组" } else { "NO G" }.to_owned(),
                    layer_group.is_none(),
                    0xFB0u32,
                )
            } else if slot == group_count + 1 {
                ("+".to_owned(), false, 0xFC0u32 + slot as u32)
            } else {
                (
                    format!("G{slot}"),
                    layer_group == Some(slot - 1),
                    0xFB0u32 + slot as u32,
                )
            };
            if ctx.button(action_id, rect, &label, selected, 10.5 * s) {
                if slot == 0 {
                    pending.assign_layer_group = Some(None);
                } else if slot == group_count + 1 {
                    pending.add_group_and_assign = true;
                } else {
                    pending.assign_layer_group = Some(Some(slot - 1));
                }
            }
        }
        cy += chip_h + 5.0 * s;

        let Some(layer) = self.selected_layer() else {
            return;
        };
        let mut opacity = layer.opacity;
        let mut placement = layer.placement;
        let blend = layer.blend;
        let opacity_rect = [ix, cy, iw, 25.0 * s];
        self.record_before_slider(ctx, opacity_rect);
        if ctx.slider_row(
            0xF50,
            opacity_rect,
            "不透明度 Opacity",
            &mut opacity,
            0.0,
            1.0,
            ValueFormat::Percent,
            s,
        ) && let Some(layer) = self.composite.layers.get_mut(self.selected_layer)
        {
            layer.opacity = opacity.clamp(0.0, 1.0);
            self.mark_dirty();
        }
        cy += 25.0 * s;

        let placement_specs: [(&str, usize, f32, f32, ValueFormat); 3] = [
            ("缩放 Scale", 0, 0.1, 4.0, ValueFormat::Float2),
            ("水平 Offset X", 1, -1.0, 1.0, ValueFormat::SignedPercent),
            ("垂直 Offset Y", 2, -1.0, 1.0, ValueFormat::SignedPercent),
        ];
        for (label, slot, min, max, format) in placement_specs {
            let rect = [ix, cy, iw, 25.0 * s];
            let mut value = match slot {
                0 => placement.scale,
                1 => placement.offset_x,
                _ => placement.offset_y,
            };
            self.record_before_slider(ctx, rect);
            if ctx.slider_row(
                0xF60 + slot as u32,
                rect,
                label,
                &mut value,
                min,
                max,
                format,
                s,
            ) {
                placement = match slot {
                    0 => LayerPlacement {
                        scale: value,
                        ..placement
                    },
                    1 => LayerPlacement {
                        offset_x: value,
                        ..placement
                    },
                    _ => LayerPlacement {
                        offset_y: value,
                        ..placement
                    },
                }
                .clamped();
                if let Some(layer) = self.composite.layers.get_mut(self.selected_layer) {
                    layer.placement = placement;
                    self.mark_dirty();
                }
            }
            cy += 25.0 * s;
        }
        cy += 3.0 * s;
        ctx.draw_text(
            ix,
            cy,
            10.5 * s,
            TEXT_DIM,
            if has_font {
                "混合模式 Blend"
            } else {
                "BLEND MODE"
            },
        );
        cy += 14.0 * s;
        let bgap = 4.0 * s;
        let bw = (iw - 3.0 * bgap) / 4.0;
        let bh = 21.0 * s;
        for (index, mode) in BlendMode::ALL.into_iter().enumerate() {
            let col = index % 4;
            let row = index / 4;
            if ctx.button(
                0xF70 + index as u32,
                [
                    ix + col as f32 * (bw + bgap),
                    cy + row as f32 * (bh + bgap),
                    bw,
                    bh,
                ],
                blend_cn(mode, has_font),
                blend == mode,
                10.5 * s,
            ) {
                pending.set_blend = Some(mode);
            }
        }
        cy += 2.0 * bh + bgap + 4.0 * s;
        let fw = (iw - bgap) * 0.5;
        for (index, fit) in LayerFit::ALL.into_iter().enumerate() {
            if ctx.button(
                0xFA0 + index as u32,
                [ix + index as f32 * (fw + bgap), cy, fw, 21.0 * s],
                fit_cn(fit, has_font),
                placement.fit == fit,
                10.5 * s,
            ) {
                pending.set_fit = Some(fit);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_mask_tab(
        &mut self,
        ctx: &mut PaintCtx<'_>,
        ix: f32,
        iw: f32,
        mut cy: f32,
        content_bottom: f32,
        s: f32,
        pending: &mut PendingActions,
    ) {
        let has_font = ctx.has_font;
        let Some(layer) = self.selected_layer() else {
            return;
        };
        let name = layer.name.clone();
        let mut mask = layer.mask.clone();
        ctx.draw_text(
            ix,
            cy,
            12.0 * s,
            ACCENT,
            &format!("{} · {}", if has_font { "蒙版" } else { "MASK" }, name),
        );
        cy += 18.0 * s;
        let gap = 3.0 * s;
        let bw = (iw - 4.0 * gap) / 5.0;
        let bh = 26.0 * s;
        let kinds: [(MaskKind, &str, &str); 5] = [
            (MaskKind::None, "无", "NONE"),
            (MaskKind::linear(), "线性", "LINEAR"),
            (MaskKind::radial(), "径向", "RADIAL"),
            (MaskKind::brush(), "画笔", "BRUSH"),
            (MaskKind::lasso(), "套索", "LASSO"),
        ];
        let current_kind = mask.kind.clone();
        for (index, (kind, cn, en)) in kinds.into_iter().enumerate() {
            let selected = matches!(
                (&current_kind, &kind),
                (MaskKind::None, MaskKind::None)
                    | (MaskKind::Linear { .. }, MaskKind::Linear { .. })
                    | (MaskKind::Radial { .. }, MaskKind::Radial { .. })
                    | (MaskKind::Brush { .. }, MaskKind::Brush { .. })
                    | (MaskKind::Lasso { .. }, MaskKind::Lasso { .. })
            );
            if ctx.button(
                0xFC0 + index as u32,
                [ix + index as f32 * (bw + gap), cy, bw, bh],
                if has_font { cn } else { en },
                selected,
                11.0 * s,
            ) {
                pending.mask_kind = Some(kind);
            }
        }
        cy += bh + 8.0 * s;
        if !matches!(current_kind, MaskKind::None) {
            let invert_rect = [ix, cy, iw * 0.5 - 2.0 * s, 24.0 * s];
            let mut invert = mask.invert;
            if ctx.toggle_chip(
                0xFD0,
                invert_rect,
                if has_font { "反转" } else { "INVERT" },
                &mut invert,
                11.0 * s,
            ) {
                pending.toggle_mask_invert = true;
            }
            cy += 24.0 * s + 8.0 * s;
            let mut changed = false;
            let row_h = 30.0 * s;
            match current_kind {
                MaskKind::None => {}
                MaskKind::Linear {
                    angle_deg,
                    start,
                    end,
                } => {
                    let mut angle = angle_deg;
                    let mut start_v = start;
                    let mut end_v = end;
                    let rect = [ix, cy, iw, row_h];
                    self.record_before_slider(ctx, rect);
                    changed |= ctx.slider_row(
                        0xFE0,
                        rect,
                        "角度 Angle",
                        &mut angle,
                        -180.0,
                        180.0,
                        ValueFormat::Degree,
                        s,
                    );
                    cy += row_h;
                    let rect = [ix, cy, iw, row_h];
                    self.record_before_slider(ctx, rect);
                    changed |= ctx.slider_row(
                        0xFE1,
                        rect,
                        "起始 Start",
                        &mut start_v,
                        0.0,
                        1.0,
                        ValueFormat::Percent,
                        s,
                    );
                    cy += row_h;
                    let rect = [ix, cy, iw, row_h];
                    self.record_before_slider(ctx, rect);
                    changed |= ctx.slider_row(
                        0xFE2,
                        rect,
                        "结束 End",
                        &mut end_v,
                        0.0,
                        1.0,
                        ValueFormat::Percent,
                        s,
                    );
                    if changed {
                        mask.kind = MaskKind::Linear {
                            angle_deg: angle,
                            start: start_v,
                            end: end_v,
                        }
                        .clamped();
                    }
                }
                MaskKind::Radial {
                    center_x,
                    center_y,
                    radius_x,
                    radius_y,
                    feather,
                } => {
                    let mut cx_v = center_x;
                    let mut cy_v = center_y;
                    let mut rx = radius_x;
                    let mut ry = radius_y;
                    let mut feather_v = feather;
                    let rect = [ix, cy, iw, row_h];
                    self.record_before_slider(ctx, rect);
                    changed |= ctx.slider_row(
                        0xFE0,
                        rect,
                        "中心 X",
                        &mut cx_v,
                        0.0,
                        1.0,
                        ValueFormat::Percent,
                        s,
                    );
                    cy += row_h;
                    let rect = [ix, cy, iw, row_h];
                    self.record_before_slider(ctx, rect);
                    changed |= ctx.slider_row(
                        0xFE1,
                        rect,
                        "中心 Y",
                        &mut cy_v,
                        0.0,
                        1.0,
                        ValueFormat::Percent,
                        s,
                    );
                    cy += row_h;
                    let rect = [ix, cy, iw, row_h];
                    self.record_before_slider(ctx, rect);
                    changed |= ctx.slider_row(
                        0xFE2,
                        rect,
                        "半径 X",
                        &mut rx,
                        0.05,
                        2.0,
                        ValueFormat::Float2,
                        s,
                    );
                    cy += row_h;
                    let rect = [ix, cy, iw, row_h];
                    self.record_before_slider(ctx, rect);
                    changed |= ctx.slider_row(
                        0xFE3,
                        rect,
                        "半径 Y",
                        &mut ry,
                        0.05,
                        2.0,
                        ValueFormat::Float2,
                        s,
                    );
                    cy += row_h;
                    let rect = [ix, cy, iw, row_h];
                    self.record_before_slider(ctx, rect);
                    changed |= ctx.slider_row(
                        0xFE4,
                        rect,
                        "羽化 Feather",
                        &mut feather_v,
                        0.0,
                        1.0,
                        ValueFormat::Percent,
                        s,
                    );
                    if changed {
                        mask.kind = MaskKind::Radial {
                            center_x: cx_v,
                            center_y: cy_v,
                            radius_x: rx,
                            radius_y: ry,
                            feather: feather_v,
                        }
                        .clamped();
                    }
                }
                MaskKind::Brush { ref strokes } => {
                    let stroke_count = strokes.len();
                    ctx.draw_text(
                        ix,
                        cy,
                        10.5 * s,
                        TEXT_DIM,
                        if has_font {
                            "在预览图上按住拖动绘制 / 橡皮擦除"
                        } else {
                            "DRAG ON PREVIEW TO PAINT"
                        },
                    );
                    cy += 16.0 * s;
                    let mut brush = self.brush;
                    let rect = [ix, cy, iw, row_h];
                    if ctx.slider_row(
                        0xFE0,
                        rect,
                        "笔刷大小 Size",
                        &mut brush.radius,
                        0.01,
                        0.4,
                        ValueFormat::Float2,
                        s,
                    ) {
                        brush = brush.clamped();
                        self.brush = brush;
                    }
                    cy += row_h;
                    let rect = [ix, cy, iw, row_h];
                    if ctx.slider_row(
                        0xFE1,
                        rect,
                        "边缘柔化 Softness",
                        &mut brush.softness,
                        0.0,
                        1.0,
                        ValueFormat::Percent,
                        s,
                    ) {
                        brush = brush.clamped();
                        self.brush = brush;
                    }
                    cy += row_h;
                    let mut eraser = self.brush.eraser;
                    if ctx.toggle_chip(
                        0xFD1,
                        [ix, cy, iw * 0.5 - 2.0 * s, 24.0 * s],
                        if has_font { "橡皮擦除" } else { "ERASER" },
                        &mut eraser,
                        11.0 * s,
                    ) {
                        self.brush.eraser = eraser;
                    }
                    cy += 24.0 * s + 8.0 * s;
                    let clear_label = format!(
                        "{} ({stroke_count})",
                        if has_font {
                            "清除画笔笔画"
                        } else {
                            "CLEAR STROKES"
                        }
                    );
                    if ctx.button(0xFD2, [ix, cy, iw, 26.0 * s], &clear_label, false, 11.0 * s) {
                        self.clear_selected_brush();
                    }
                }
                MaskKind::Lasso {
                    ref points,
                    feather: lasso_feather,
                } => {
                    let point_count = points.len();
                    ctx.draw_text(
                        ix,
                        cy,
                        10.5 * s,
                        TEXT_DIM,
                        if has_font {
                            "在预览图上按住拖动圈选封闭区域"
                        } else {
                            "DRAG A CLOSED LOOP ON PREVIEW"
                        },
                    );
                    cy += 16.0 * s;
                    let mut feather_v = lasso_feather;
                    let rect = [ix, cy, iw, row_h];
                    self.record_before_slider(ctx, rect);
                    if ctx.slider_row(
                        0xFE0,
                        rect,
                        "羽化 Feather",
                        &mut feather_v,
                        0.0,
                        1.0,
                        ValueFormat::Percent,
                        s,
                    ) {
                        mask.kind = MaskKind::Lasso {
                            points: points.clone(),
                            feather: feather_v,
                        }
                        .clamped();
                    }
                    cy += row_h;
                    let clear_label = format!(
                        "{} ({point_count})",
                        if has_font {
                            "清除套索轮廓"
                        } else {
                            "CLEAR LASSO"
                        }
                    );
                    if ctx.button(0xFD3, [ix, cy, iw, 26.0 * s], &clear_label, false, 11.0 * s) {
                        self.clear_selected_lasso();
                    }
                }
            }
            if changed && let Some(layer) = self.composite.layers.get_mut(self.selected_layer) {
                layer.mask.kind = mask.kind;
                self.mark_dirty();
            }
        } else if cy + 18.0 * s <= content_bottom {
            ctx.draw_text(
                ix,
                cy,
                10.5 * s,
                TEXT_DIM,
                if has_font {
                    "无蒙版：整个图层可见"
                } else {
                    "NO MASK: FULL LAYER"
                },
            );
        }
    }
}

fn blend_cn(mode: BlendMode, has_font: bool) -> &'static str {
    if has_font {
        match mode {
            BlendMode::Normal => "正常",
            BlendMode::Multiply => "叠底",
            BlendMode::Screen => "滤色",
            BlendMode::Overlay => "叠加",
            BlendMode::Darken => "变暗",
            BlendMode::Lighten => "变亮",
            BlendMode::Add => "相加",
        }
    } else {
        match mode {
            BlendMode::Normal => "NORMAL",
            BlendMode::Multiply => "MULTIPLY",
            BlendMode::Screen => "SCREEN",
            BlendMode::Overlay => "OVERLAY",
            BlendMode::Darken => "DARKEN",
            BlendMode::Lighten => "LIGHTEN",
            BlendMode::Add => "ADD",
        }
    }
}

fn fit_cn(fit: LayerFit, has_font: bool) -> &'static str {
    if has_font {
        match fit {
            LayerFit::Contain => "适应 Contain",
            LayerFit::Stretch => "拉伸 Stretch",
        }
    } else {
        match fit {
            LayerFit::Contain => "CONTAIN",
            LayerFit::Stretch => "STRETCH",
        }
    }
}

fn preset_cn(preset: &EffectPreset, has_font: bool) -> &'static str {
    if has_font {
        match preset.id {
            "original" => "原始 Original",
            "warm" => "暖阳 Warm",
            "cool" => "冷调 Cool",
            "mono" => "黑白 Mono",
            "soft" => "柔焦 Soft",
            "film" => "胶片 Film",
            "neon" => "霓虹 Neon",
            "sunset" => "日落 Sunset",
            _ => "预设 Preset",
        }
    } else {
        match preset.id {
            "original" => "ORIGINAL",
            "warm" => "WARM",
            "cool" => "COOL",
            "mono" => "MONO",
            "soft" => "SOFT",
            "film" => "FILM",
            "neon" => "NEON",
            "sunset" => "SUNSET",
            _ => "PRESET",
        }
    }
}

fn preset_desc_cn(id: &str, has_font: bool) -> &'static str {
    if has_font {
        match id {
            "original" => "无效果，仅裁剪原图",
            "warm" => "暖色光照与轻微提对比",
            "cool" => "冷蓝色调与轻柔提亮",
            "mono" => "黑白灰阶与清晰对比",
            "soft" => "柔焦模糊、柔光与轻暗角",
            "film" => "低饱和、颗粒与暗角",
            "neon" => "高饱和紫霓虹色调",
            "sunset" => "橙色着色、暖调与暗角",
            _ => "",
        }
    } else {
        match id {
            "original" => "NO EFFECTS; CROP ONLY",
            "warm" => "WARM LIGHT AND CONTRAST",
            "cool" => "COOL BLUE GRADE",
            "mono" => "GREYSCALE AND CONTRAST",
            "soft" => "BLUR, GLOW AND VIGNETTE",
            "film" => "MUTED, GRAIN, VIGNETTE",
            "neon" => "HIGH SATURATION VIOLET",
            "sunset" => "ORANGE TINT AND VIGNETTE",
            _ => "",
        }
    }
}

fn effect_short_cn(kind: EffectKind, has_font: bool) -> &'static str {
    if has_font {
        match kind {
            EffectKind::Brightness { .. } => "亮度",
            EffectKind::Contrast { .. } => "对比",
            EffectKind::Saturation { .. } => "饱和",
            EffectKind::HueShift { .. } => "色相",
            EffectKind::Blur { .. } => "模糊",
            EffectKind::Tint { .. } => "着色",
            EffectKind::Vignette { .. } => "暗角",
            EffectKind::Grain { .. } => "颗粒",
        }
    } else {
        match kind {
            EffectKind::Brightness { .. } => "BRIGHT",
            EffectKind::Contrast { .. } => "CONTRAST",
            EffectKind::Saturation { .. } => "SAT",
            EffectKind::HueShift { .. } => "HUE",
            EffectKind::Blur { .. } => "BLUR",
            EffectKind::Tint { .. } => "TINT",
            EffectKind::Vignette { .. } => "VIGNETTE",
            EffectKind::Grain { .. } => "GRAIN",
        }
    }
}

fn effect_label(kind: EffectKind, has_font: bool) -> &'static str {
    if has_font {
        match kind {
            EffectKind::Brightness { .. } => "亮度 Brightness",
            EffectKind::Contrast { .. } => "对比 Contrast",
            EffectKind::Saturation { .. } => "饱和度 Saturation",
            EffectKind::HueShift { .. } => "色相 Hue",
            EffectKind::Blur { .. } => "模糊 Blur",
            EffectKind::Tint { .. } => "着色 Tint",
            EffectKind::Vignette { .. } => "暗角 Vignette",
            EffectKind::Grain { .. } => "颗粒 Grain",
        }
    } else {
        match kind {
            EffectKind::Brightness { .. } => "BRIGHTNESS",
            EffectKind::Contrast { .. } => "CONTRAST",
            EffectKind::Saturation { .. } => "SATURATION",
            EffectKind::HueShift { .. } => "HUE SHIFT",
            EffectKind::Blur { .. } => "BLUR",
            EffectKind::Tint { .. } => "TINT",
            EffectKind::Vignette { .. } => "VIGNETTE",
            EffectKind::Grain { .. } => "GRAIN",
        }
    }
}

fn effect_param_label(kind: EffectKind, index: usize, has_font: bool) -> &'static str {
    match (kind, index) {
        (EffectKind::Brightness { .. }, 0) => {
            if has_font {
                "亮度 Brightness"
            } else {
                "BRIGHTNESS"
            }
        }
        (EffectKind::Contrast { .. }, 0) => {
            if has_font {
                "对比度 Contrast"
            } else {
                "CONTRAST"
            }
        }
        (EffectKind::Saturation { .. }, 0) => {
            if has_font {
                "饱和度 Saturation"
            } else {
                "SATURATION"
            }
        }
        (EffectKind::HueShift { .. }, 0) => {
            if has_font {
                "色相旋转 Hue"
            } else {
                "HUE SHIFT"
            }
        }
        (EffectKind::Blur { .. }, 0) => {
            if has_font {
                "模糊半径 Blur"
            } else {
                "RADIUS"
            }
        }
        (EffectKind::Tint { .. }, 0) => {
            if has_font {
                "着色色相 Hue"
            } else {
                "TINT HUE"
            }
        }
        (EffectKind::Tint { .. }, 1) => {
            if has_font {
                "着色强度 Strength"
            } else {
                "TINT STRENGTH"
            }
        }
        (EffectKind::Vignette { .. }, 0) => {
            if has_font {
                "暗角强度 Strength"
            } else {
                "VIGNETTE STRENGTH"
            }
        }
        (EffectKind::Vignette { .. }, 1) => {
            if has_font {
                "起始半径 Radius"
            } else {
                "VIGNETTE RADIUS"
            }
        }
        (EffectKind::Grain { .. }, 0) => {
            if has_font {
                "颗粒强度 Grain"
            } else {
                "GRAIN AMOUNT"
            }
        }
        _ => "Param",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    fn temp_root() -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "trit-asset-editor-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(path.join("textures")).unwrap();
        path
    }

    fn gradient(width: u32, height: u32) -> RgbaImage {
        let mut pixels = Vec::new();
        for y in 0..height {
            for x in 0..width {
                pixels.extend_from_slice(&[
                    (x * 255 / width.max(1)) as u8,
                    (y * 255 / height.max(1)) as u8,
                    128,
                    255,
                ]);
            }
        }
        RgbaImage::new(width, height, pixels).unwrap()
    }

    fn make_editor() -> (AssetEditorState, PathBuf, RgbaImage) {
        let root = temp_root();
        let image = gradient(16, 16);
        image.save_png(root.join("textures/sample.png")).unwrap();
        let overlay = RgbaImage::filled(8, 8, [240, 60, 30, 255]).unwrap();
        overlay.save_png(root.join("textures/overlay.png")).unwrap();
        let state = AssetEditorState::with_root(root.clone()).unwrap();
        (state, root, image)
    }

    fn paint_ctx<'a>(
        ui: &'a mut lssmj_ui::UiCanvas,
        pointer: [f32; 2],
        pressed: bool,
        down: bool,
        released: bool,
    ) -> PaintCtx<'a> {
        PaintCtx {
            ui,
            font: None,
            has_font: false,
            pointer,
            pressed,
            down,
            released,
            wheel: 0.0,
            active: None,
            claimed: false,
            shaped: std::collections::HashMap::new(),
        }
    }

    fn paint(ctx: &mut PaintCtx<'_>, state: &mut AssetEditorState) -> Vec<UiImage> {
        let layout = crate::studio_ui::editor_shell_layout(800.0, 600.0);
        let mut images = Vec::new();
        state.paint(ctx, &layout, &mut images);
        images
    }

    #[test]
    fn library_scan_loads_first_image_and_bakes_preview() {
        let (mut state, root, source) = make_editor();
        assert_eq!(state.entry_count(), 2);
        assert_eq!(state.selected_id(), Some("textures/overlay.png"));
        state.select_image("textures/sample.png");
        assert_eq!(state.selected_id(), Some("textures/sample.png"));
        assert_eq!(state.source().unwrap(), &source);
        assert_eq!(state.composite().layers.len(), 1);
        state.ensure_baked();
        assert_eq!(state.baked().unwrap(), &source);
        let mut ui = lssmj_ui::UiCanvas::new(800, 600);
        let mut ctx = paint_ctx(&mut ui, [0.0, 0.0], false, false, false);
        let images = paint(&mut ctx, &mut state);
        assert_eq!(images.len(), 3, "two thumbnails + preview");
        assert_eq!(images[2].width, 16);
        assert_eq!(images[2].height, 16);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn effects_crop_presets_and_export_update_baked_and_library() {
        let (mut state, root, _) = make_editor();
        state.select_image("textures/sample.png");
        state.add_effect(EffectKind::Brightness { amount: 0.25 });
        assert_eq!(state.selected_edits().unwrap().effects.len(), 1);
        assert_eq!(state.selected_effect(), Some(0));
        state.ensure_baked();
        assert_ne!(state.baked().unwrap(), state.source().unwrap());
        state.toggle_effect(0);
        state.ensure_baked();
        assert_eq!(state.baked().unwrap(), state.source().unwrap());
        state.toggle_effect(0);
        assert!(state.apply_preset_by_id("mono"));
        assert!(!state.apply_preset_by_id("nope"));
        assert_eq!(state.selected_edits().unwrap().effects.len(), 2);
        state.ensure_baked();
        let mono = state.baked().unwrap();
        let p = mono.pixel(0, 0);
        assert_eq!(p[0], p[1]);
        state.apply_quick_crop(CropRect {
            x: 0.25,
            y: 0.25,
            width: 0.5,
            height: 0.5,
        });
        state.ensure_baked();
        assert_eq!(
            (state.baked().unwrap().width, state.baked().unwrap().height),
            (8, 8)
        );
        let entry = state.export_current().unwrap();
        assert_eq!(entry.id, "generated/sample_edit.png");
        assert_eq!(state.entry_count(), 3);
        assert!(root.join("generated/sample_edit.png").exists());
        assert!(state.status().contains("generated/sample_edit.png"));
        let decoded = RgbaImage::from_png_file(root.join("generated/sample_edit.png")).unwrap();
        assert_eq!((decoded.width, decoded.height), (8, 8));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn multi_layer_blend_mask_and_layer_operations() {
        let (mut state, root, _) = make_editor();
        state.select_image("textures/sample.png");
        state.add_layer_from_library("textures/overlay.png");
        assert_eq!(state.composite().layers.len(), 2);
        assert_eq!(state.selected_layer_index(), 1);
        assert_eq!(state.inspector_tab(), AssetInspectorTab::Layers);
        state.ensure_baked();
        let top = state.baked().unwrap().pixel(0, 0);
        assert!(
            top[0] > 200 && top[1] < 100,
            "top layer covers base: {top:?}"
        );
        // Opacity 50% normal blend mixes with base gradient pixel (0,0) = [0,0,128].
        if let Some(layer) = state.composite.layers.get_mut(1) {
            layer.opacity = 0.5;
        }
        state.dirty = true;
        state.ensure_baked();
        let mix = state.baked().unwrap().pixel(0, 0);
        assert!(mix[0] > 90 && mix[0] < 150 && mix[2] > 60, "mix={mix:?}");
        // Multiply blend darkens red over base.
        if let Some(layer) = state.composite.layers.get_mut(1) {
            layer.opacity = 1.0;
            layer.blend = BlendMode::Multiply;
        }
        state.dirty = true;
        state.ensure_baked();
        let mult = state.baked().unwrap().pixel(8, 0);
        assert!(mult[0] < 200, "multiply={mult:?}");
        // Linear mask hides left side of top layer.
        if let Some(layer) = state.composite.layers.get_mut(1) {
            layer.blend = BlendMode::Normal;
        }
        state.set_mask_kind(MaskKind::Linear {
            angle_deg: 0.0,
            start: 0.1,
            end: 0.9,
        });
        state.ensure_baked();
        let masked = state.baked().unwrap();
        assert!(
            masked.pixel(0, 8)[0] < 120,
            "masked left={:?}",
            masked.pixel(0, 8)
        );
        assert!(
            masked.pixel(15, 8)[0] > 180,
            "masked right={:?}",
            masked.pixel(15, 8)
        );
        // Radial mask + invert toggles.
        state.set_mask_kind(MaskKind::radial());
        state.ensure_baked();
        let before_invert = state.baked.clone();
        state.toggle_mask_invert();
        state.ensure_baked();
        assert_ne!(before_invert, state.baked.clone());
        state.set_layer_visible(1, false);
        state.ensure_baked();
        assert_eq!(state.baked().unwrap(), state.source().unwrap());
        state.select_layer(1);
        state.move_selected_layer(-1);
        assert_eq!(state.selected_layer_index(), 0);
        state.move_selected_layer(1);
        assert_eq!(state.selected_layer_index(), 1);
        state.remove_selected_layer();
        assert_eq!(state.composite().layers.len(), 1);
        state.remove_selected_layer();
        assert_eq!(state.composite().layers.len(), 1, "last layer kept");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn undo_redo_covers_effects_layers_masks_and_slider_drags() {
        let (mut state, root, _) = make_editor();
        state.select_image("textures/sample.png");
        assert_eq!(state.undo_len(), 0);
        assert!(!state.undo());
        state.add_effect(EffectKind::Contrast { amount: 1.5 });
        assert_eq!(state.selected_edits().unwrap().effects.len(), 1);
        assert!(state.can_undo());
        assert!(state.undo());
        assert_eq!(state.selected_edits().unwrap().effects.len(), 0);
        assert!(state.can_redo());
        assert!(state.redo());
        assert_eq!(state.selected_edits().unwrap().effects.len(), 1);
        assert!(state.undo());
        state.set_layer_blend(BlendMode::Screen);
        assert!(!state.can_redo());
        assert!(state.undo());
        assert_eq!(state.composite().layers[0].blend, BlendMode::Normal);
        state.add_layer_from_library("textures/overlay.png");
        assert_eq!(state.composite().layers.len(), 2);
        state.set_mask_kind(MaskKind::radial());
        state.toggle_mask_invert();
        state.select_layer(1);
        state.set_layer_blend(BlendMode::Screen);
        assert_eq!(state.composite().layers[1].blend, BlendMode::Screen);
        assert!(state.undo());
        assert_eq!(state.composite().layers[1].blend, BlendMode::Normal);
        assert!(state.undo());
        assert!(!state.composite().layers[1].mask.invert);
        assert!(state.undo());
        assert!(matches!(
            state.composite().layers[1].mask.kind,
            MaskKind::None
        ));
        assert!(state.undo());
        assert_eq!(state.composite().layers.len(), 1);
        // Slider drag records exactly one undo step for the whole drag.
        let layout = crate::studio_ui::editor_shell_layout(800.0, 600.0);
        state.beginner = false;
        state.inspector_tab = AssetInspectorTab::Layers;
        state.select_layer(0);
        let s = layout.scale;
        let insp = layout.inspector;
        let ix = insp[0] + 10.0 * s;
        let iw = insp[2] - 20.0 * s;
        let cy = insp[1]
            + 28.0 * s
            + 25.0 * s
            + 8.0 * s
            + 15.0 * s
            + 4.0 * 23.0 * s
            + 4.0 * s
            + 23.0 * s
            + 5.0 * s
            + 21.0 * s
            + 5.0 * s;
        let slider = [ix, cy, iw, 25.0 * s];
        let before_undo = state.undo_len();
        let mut ui = lssmj_ui::UiCanvas::new(800, 600);
        let press = [slider[0] + slider[2] * 0.8, slider[1] + 10.0 * s];
        {
            let mut ctx = paint_ctx(&mut ui, press, true, true, false);
            paint(&mut ctx, &mut state);
        }
        let drag = [slider[0] + slider[2] * 0.3, slider[1] + 10.0 * s];
        {
            let mut ctx = paint_ctx(&mut ui, drag, false, true, false);
            paint(&mut ctx, &mut state);
        }
        {
            let mut ctx = paint_ctx(&mut ui, drag, false, false, true);
            paint(&mut ctx, &mut state);
        }
        assert_eq!(state.undo_len(), before_undo + 1, "one snapshot per drag");
        let dragged_opacity = state.composite().layers[0].opacity;
        assert!(dragged_opacity < 0.98, "opacity dragged: {dragged_opacity}");
        assert!(state.undo());
        assert!((state.composite().layers[0].opacity - 1.0).abs() < 1.0e-6);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn library_click_tabs_layers_and_mask_buttons_are_hit_testable() {
        let (mut state, root, _) = make_editor();
        state.select_image("textures/sample.png");
        let layout = crate::studio_ui::editor_shell_layout(800.0, 600.0);
        let s = layout.scale;
        let project = layout.project;
        let ix = project[0] + 10.0 * s;
        let iw = project[2] - 20.0 * s;
        let cy0 = project[1] + 28.0 * s;
        let mut ui = lssmj_ui::UiCanvas::new(800, 600);

        // Project tabs: switch to effect presets and click "Mono" (index 3).
        let tab_gap = 3.0 * s;
        let tab_w = (iw - tab_gap) * 0.5;
        let tab_h = 23.0 * s;
        let presets_tab = [ix + tab_w + tab_gap + tab_w * 0.5, cy0 + tab_h * 0.5];
        {
            let mut ctx = paint_ctx(&mut ui, presets_tab, true, true, false);
            paint(&mut ctx, &mut state);
        }
        assert_eq!(state.library_tab(), AssetLibraryTab::Presets);
        {
            let mut ctx = paint_ctx(&mut ui, presets_tab, false, false, true);
            paint(&mut ctx, &mut state);
        }
        let list_y = cy0 + tab_h + 6.0 * s;
        let row_click = [ix + 20.0 * s, list_y + 3.0 * 36.0 * s + 12.0 * s];
        {
            let mut ctx = paint_ctx(&mut ui, row_click, true, true, false);
            paint(&mut ctx, &mut state);
        }
        assert_eq!(state.selected_edits().unwrap().effects.len(), 2);
        assert_eq!(state.inspector_tab(), AssetInspectorTab::Effects);
        {
            let mut ctx = paint_ctx(&mut ui, row_click, false, false, true);
            paint(&mut ctx, &mut state);
        }

        // Back to images; click "+" on the overlay row (index 1).
        let images_tab = [ix + tab_w * 0.5, cy0 + tab_h * 0.5];
        for (pointer, pressed, down, released) in [
            (images_tab, true, true, false),
            (images_tab, false, false, true),
        ] {
            let mut ctx = paint_ctx(&mut ui, pointer, pressed, down, released);
            paint(&mut ctx, &mut state);
        }
        let row_h = 50.0 * s;
        let plus = [ix + iw - 12.0 * s, list_y + row_h + 23.5 * s];
        for (pointer, pressed, down, released) in
            [(plus, true, true, false), (plus, false, false, true)]
        {
            let mut ctx = paint_ctx(&mut ui, pointer, pressed, down, released);
            paint(&mut ctx, &mut state);
        }
        assert_eq!(state.composite().layers.len(), 2);
        assert_eq!(state.inspector_tab(), AssetInspectorTab::Layers);

        // Switch the Inspector to Pro and open the Mask tab.
        state.beginner = false;
        let insp = layout.inspector;
        let iix = insp[0] + 10.0 * s;
        let iiw = insp[2] - 20.0 * s;
        let icy0 = insp[1] + 28.0 * s;
        let itab_w = (iiw - 3.0 * 3.0 * s) / 4.0;
        let mask_tab = [
            iix + 3.0 * (itab_w + 3.0 * s) + itab_w * 0.5,
            icy0 + 12.5 * s,
        ];
        for (pointer, pressed, down, released) in [
            (mask_tab, true, true, false),
            (mask_tab, false, false, true),
        ] {
            let mut ctx = paint_ctx(&mut ui, pointer, pressed, down, released);
            paint(&mut ctx, &mut state);
        }
        assert_eq!(state.inspector_tab(), AssetInspectorTab::Mask);
        let mgap = 3.0 * s;
        let mbw = (iiw - 4.0 * mgap) / 5.0;
        let mask_y = icy0 + 25.0 * s + 8.0 * s + 18.0 * s + 13.0 * s;
        let radial_btn = [iix + 2.0 * (mbw + mgap) + mbw * 0.5, mask_y];
        for (pointer, pressed, down, released) in [
            (radial_btn, true, true, false),
            (radial_btn, false, false, true),
        ] {
            let mut ctx = paint_ctx(&mut ui, pointer, pressed, down, released);
            paint(&mut ctx, &mut state);
        }
        assert!(matches!(
            state.composite().layers[1].mask.kind,
            MaskKind::Radial { .. }
        ));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn brush_and_lasso_pointer_drawing_on_preview() {
        let (mut state, root, _) = make_editor();
        state.select_image("textures/sample.png");
        state.ensure_baked();
        let layout = crate::studio_ui::editor_shell_layout(800.0, 600.0);
        let rect = state.preview_content_rect(&layout).expect("preview rect");
        state.inspector_tab = AssetInspectorTab::Mask;
        state.set_mask_kind(MaskKind::brush());
        state.brush = BrushDoc {
            radius: 0.15,
            softness: 0.0,
            eraser: false,
        };
        let mut ui = lssmj_ui::UiCanvas::new(800, 600);
        let p0 = [rect[0] + rect[2] * 0.25, rect[1] + rect[3] * 0.5];
        let p1 = [rect[0] + rect[2] * 0.75, rect[1] + rect[3] * 0.5];
        {
            let mut ctx = paint_ctx(&mut ui, p0, true, true, false);
            paint(&mut ctx, &mut state);
        }
        {
            let mut ctx = paint_ctx(&mut ui, p1, false, true, false);
            paint(&mut ctx, &mut state);
        }
        {
            let mut ctx = paint_ctx(&mut ui, p1, false, false, true);
            paint(&mut ctx, &mut state);
        }
        let strokes = match &state.composite.layers[0].mask.kind {
            MaskKind::Brush { strokes } => strokes.clone(),
            other => panic!("expected brush mask, got {other:?}"),
        };
        assert_eq!(strokes.len(), 1, "one stroke per drag");
        assert!(strokes[0].points.len() >= 2, "drag sampled multiple points");
        assert!(!strokes[0].erase);
        // Base layer masked by brush: centre visible, corner transparent.
        state.ensure_baked();
        let baked = state.baked().unwrap();
        assert!(baked.pixel(8, 8)[3] > 0, "painted centre visible");
        assert_eq!(baked.pixel(0, 0)[3], 0, "unpainted corner masked out");
        // Undo/redo the stroke.
        assert!(state.undo());
        assert!(matches!(
            &state.composite.layers[0].mask.kind,
            MaskKind::Brush { strokes } if strokes.is_empty()
        ));
        assert!(state.redo());
        assert!(matches!(
            &state.composite.layers[0].mask.kind,
            MaskKind::Brush { strokes } if strokes.len() == 1
        ));

        // Lasso drawing: press + drag around a square, release closes polygon.
        state.set_mask_kind(MaskKind::lasso());
        let q0 = [rect[0] + rect[2] * 0.2, rect[1] + rect[3] * 0.2];
        let q1 = [rect[0] + rect[2] * 0.8, rect[1] + rect[3] * 0.2];
        let q2 = [rect[0] + rect[2] * 0.8, rect[1] + rect[3] * 0.8];
        let q3 = [rect[0] + rect[2] * 0.2, rect[1] + rect[3] * 0.8];
        let frames = [
            (q0, true, true, false),
            (q1, false, true, false),
            (q2, false, true, false),
            (q3, false, true, false),
            (q3, false, false, true),
        ];
        for (pointer, pressed, down, released) in frames {
            let mut ctx = paint_ctx(&mut ui, pointer, pressed, down, released);
            paint(&mut ctx, &mut state);
        }
        let points = match &state.composite.layers[0].mask.kind {
            MaskKind::Lasso { points, .. } => points.clone(),
            other => panic!("expected lasso mask, got {other:?}"),
        };
        assert!(points.len() >= 4, "lasso captured polygon: {points:?}");
        state.ensure_baked();
        let lasso_baked = state.baked().unwrap();
        assert!(lasso_baked.pixel(8, 8)[3] > 0, "inside lasso visible");
        assert_eq!(lasso_baked.pixel(0, 0)[3], 0, "outside lasso hidden");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn groups_cache_and_state_doc_roundtrip() {
        let (mut state, root, _) = make_editor();
        state.select_image("textures/sample.png");
        state.add_layer_from_library("textures/overlay.png");
        assert_eq!(state.selected_layer_index(), 1);
        state.create_group_for_selected();
        assert_eq!(state.composite.groups.len(), 1);
        assert_eq!(state.composite.layers[1].group, Some(0));
        // Group opacity affects composite; assignment is undoable.
        if let Some(layer) = state.composite.layers.get_mut(1) {
            layer.mask.kind = MaskKind::brush();
            if let MaskKind::Brush { strokes } = &mut layer.mask.kind {
                strokes.push(MaskStroke {
                    points: vec![[0.25, 0.5], [0.75, 0.5]],
                    radius: 0.2,
                    softness: 0.2,
                    erase: false,
                });
            }
        }
        state.composite.groups[0].opacity = 0.6;
        state.composite_cache.clear();
        state.dirty = true;
        state.ensure_baked();
        let first = state.cache_stats();
        assert_eq!(first.group_misses, 1);
        assert_eq!(first.mask_misses, 1);
        assert!(first.edited_misses >= 2);
        state.dirty = true;
        state.ensure_baked();
        let second = state.cache_stats();
        assert_eq!(second.group_hits, 1, "unchanged group composite cached");
        assert!(second.mask_hits >= 1 || second.edited_hits >= 1);
        // Brush raster cache for a non-grouped layer.
        state.assign_selected_layer_group(None);
        assert_eq!(state.composite.layers[1].group, None);
        state.composite_cache.clear();
        state.dirty = true;
        state.ensure_baked();
        assert_eq!(state.cache_stats().mask_misses, 1);
        state.dirty = true;
        state.ensure_baked();
        assert_eq!(state.cache_stats().mask_hits, 1, "brush mask raster cached");
        assert!(state.undo(), "ungroup undoable");
        assert_eq!(state.composite.layers[1].group, Some(0));

        // State JSON contract roundtrip against the bound library.
        state.create_group_for_selected();
        state.add_effect(EffectKind::Grain { amount: 0.08 });
        state.brush.radius = 0.2;
        let doc = state.to_state_doc();
        let library = state.library.as_ref().expect("library");
        doc.validate(Some(library)).unwrap();
        let json = doc.to_json().unwrap();
        let parsed = EditorStateDoc::from_json(&json).unwrap();
        assert_eq!(parsed, doc);
        let mut restored = AssetEditorState::with_root(root.clone()).unwrap();
        restored.load_state_doc(&parsed).unwrap();
        assert_eq!(
            restored.composite.layers.len(),
            state.composite.layers.len()
        );
        assert_eq!(
            restored.composite.groups.len(),
            state.composite.groups.len()
        );
        for (left, right) in restored
            .composite
            .layers
            .iter()
            .zip(state.composite.layers.iter())
        {
            assert_eq!(left.asset, right.asset);
            assert_eq!(left.name, right.name);
            assert_eq!(left.blend, right.blend);
            assert!((left.opacity - right.opacity).abs() < 1e-6);
            assert_eq!(left.mask, right.mask);
            assert_eq!(left.edits, right.edits);
            assert_eq!(left.group, right.group);
        }
        assert_eq!(restored.brush, state.brush);
        assert_eq!(restored.selected_id(), state.selected_id());
        let _ = fs::remove_dir_all(root);
    }
}
