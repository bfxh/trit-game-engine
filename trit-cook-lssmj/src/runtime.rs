//! Loads cooked `trit-assets` artifacts into an LSSMJ [`AssetLibrary`] and
//! atomically hot-reloads it.
//!
//! # Loading rules
//!
//! [`build_lssmj_assets`] walks the manifest entries of a verified
//! [`RuntimeAssetLibrary`] in ascending GUID order and turns each recognized
//! cooked asset into its LSSMJ runtime counterpart. Only known artifact labels
//! are read (`rgba8`, `texture_id`, `glb`, `model_id`, `manifest`); artifacts
//! with any other label are ignored, and an empty manifest yields an empty
//! (still valid) library.
//!
//! Every recognized entry is also recorded in a deterministic GUID index
//! ([`LssmjRuntimeAssets::asset_info`]): each source GUID maps to a
//! [`LoadedAssetInfo`] whose [`LoadedAssetKind`] describes the resource(s) it
//! contributed. Entries with only ignored artifacts are not indexed. For each
//! entry the index also carries the sorted, de-duplicated `dependencies`: the
//! source GUIDs that provide the textures and models referenced by a material
//! manifest (declared `textures`/`models` and the `texture`, `normal_texture`
//! and `model` references of each material entry), plus the entry's direct
//! cook-time dependencies, excluding the entry itself. These dependencies
//! drive the reference-counted eviction closure of
//! [`crate::CookedAssetRuntime::unload_unreferenced`].
//!
//! The index also exposes the bidirectional GUID to numeric-id mapping of the
//! loaded resources ([`LssmjRuntimeAssets::texture_id_guid`],
//! [`LssmjRuntimeAssets::model_id_guid`],
//! [`LssmjRuntimeAssets::material_guid`] and their `guid_for_*` aliases).
//!
//! For each manifest entry:
//!
//! 1. **Texture** - when the entry has a `rgba8` artifact, its bytes are
//!    decoded with [`decode_cooked_image`] (failures become
//!    [`LssmjLoadError::InvalidCookedImage`]) and converted to an
//!    [`ImageAsset`]. The entry must also carry a `texture_id` artifact
//!    ([`PNG_TEXTURE_ID_LABEL`]) holding a canonical positive decimal `u64`
//!    with an optional single trailing LF; a missing artifact is
//!    [`LssmjLoadError::MissingTextureId`], a malformed one is
//!    [`LssmjLoadError::InvalidIdArtifact`], a repeated id is
//!    [`LssmjLoadError::DuplicateTextureId`]. The image is inserted with
//!    [`TextureId`]; texture id `0` is never accepted, and library capacity
//!    errors are reported as [`LssmjLoadError::Asset`].
//! 2. **Model** - when the entry has a `glb` artifact, its bytes are parsed
//!    with [`ModelAsset::from_glb`] (failures become
//!    [`LssmjLoadError::InvalidGlb`]). A `model_id` artifact
//!    ([`GLB_MODEL_ID_LABEL`]) with the same canonical positive decimal rules
//!    is mandatory ([`LssmjLoadError::MissingModelId`],
//!    [`LssmjLoadError::InvalidIdArtifact`],
//!    [`LssmjLoadError::DuplicateModelId`]); the model is inserted with
//!    [`ModelId`].
//! 3. **Material manifest** - when the entry has a `manifest` artifact
//!    ([`MATERIAL_MANIFEST_LABEL`], produced by the `material-manifest`
//!    importer), the bytes must be UTF-8 and parse with
//!    [`AssetManifest::from_json`]; both failures are reported as
//!    [`LssmjLoadError::InvalidManifest`]. The parsed manifest is queued so
//!    that all textures and models of the whole manifest have been collected
//!    before any reference is checked.
//!
//! After all entries have been scanned, queued manifests are applied in
//! ascending GUID order (so multiple `manifest` artifacts are allowed and
//! error order is deterministic):
//!
//! - every `manifest.textures` id must exist in the texture library
//!   ([`LssmjLoadError::MissingTexture`]);
//! - every `manifest.models` id must exist in the model library
//!   ([`LssmjLoadError::MissingModel`]);
//! - every `manifest.materials` entry is inserted with
//!   `library.materials.insert(entry.asset, entry.to_material_spec())`; a
//!   material asset id already declared by an earlier manifest (or an earlier
//!   entry) is rejected with [`LssmjLoadError::DuplicateMaterial`];
//! - `entry.model`, when present, is bound with `library.bind_model`.
//!
//! Finally `library.validate()` confirms that every material texture reference
//! and every asset-to-model binding resolves; its errors surface as
//! [`LssmjLoadError::Asset`].
//!
//! # Hot reload
//!
//! [`LssmjAssetHotReload`] wraps [`trit_assets::RuntimeHotReload`] together
//! with the current [`LssmjRuntimeAssets`]. [`LssmjAssetHotReload::new`] fails
//! if either the initial runtime load or the initial LSSMJ conversion fails.
//!
//! [`LssmjAssetHotReload::poll`] delegates to [`RuntimeHotReload::poll`]:
//!
//! - `Ok(None)` (manifest file unchanged) returns `Ok(None)` and keeps
//!   [`last_error`](LssmjAssetHotReload::last_error) untouched.
//! - A runtime-layer failure records `last_error`, keeps the previous
//!   [`LssmjRuntimeAssets`] untouched and returns [`LssmjLoadError::HotReload`].
//! - A successful runtime-layer reload (`Ok(Some(reload))`) triggers a fresh
//!   [`build_lssmj_assets`] on the updated runtime library. On success the new
//!   LSSMJ assets replace the old ones atomically, `last_error` is cleared and
//!   `Ok(Some(LssmjReloadReport))` is returned. On failure the old
//!   [`LssmjRuntimeAssets`] (and therefore the old [`AssetLibrary`]) is kept
//!   unchanged, `last_error` records the conversion error, and the error is
//!   returned.
//!
//! Note that when the LSSMJ conversion fails after a successful runtime-layer
//! reload, [`RuntimeHotReload`] has already accepted the new manifest: polling
//! the same unchanged manifest file again returns `Ok(None)` (keeping
//! `last_error`), so the LSSMJ layer stays atomic while the runtime layer
//! already reflects the new manifest. Recovery happens when the manifest file
//! changes again and the next [`LssmjAssetHotReload::poll`] succeeds, or
//! immediately through [`LssmjAssetHotReload::reload_now`], which forces the
//! runtime layer to re-read and re-verify the current manifest file and then
//! rebuilds the LSSMJ assets (for example after a missing cache artifact was
//! restored). `reload_now` clears `last_error` on success and updates it on
//! failure, keeping the old LSSMJ assets on error.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use lssmj_assets::{
    AssetError, AssetLibrary, AssetManifest, ImageAsset, ModelAsset, ModelId, TextureId,
};
use trit_assets::{AssetLibraryError, ReloadReport, RuntimeAssetLibrary, RuntimeHotReload};
use trit_cook::{AssetGuid, CookError};

use crate::cooked_image::decode_cooked_image;
use crate::glb::{GLB_MODEL_ID_LABEL, GLB_SOURCE_LABEL};
use crate::ids::{describe_artifact_value, parse_id_artifact};
use crate::png::{PNG_RGBA8_LABEL, PNG_TEXTURE_ID_LABEL};

/// Artifact label of the canonical material manifest produced by the
/// `material-manifest` importer (`"manifest"`).
pub const MATERIAL_MANIFEST_LABEL: &str = "manifest";

/// Errors produced while converting cooked assets into an LSSMJ
/// [`AssetLibrary`] or while hot-reloading it.
#[derive(Debug)]
pub enum LssmjLoadError {
    /// A `trit-assets` runtime library operation failed (manifest loading,
    /// artifact verification, ...).
    AssetLibrary(AssetLibraryError),
    /// An LSSMJ asset operation failed (library capacity limits, manifest
    /// parsing, closure validation, model binding, ...).
    Asset(AssetError),
    /// A `trit-cook` operation failed.
    Cook(CookError),
    /// A cooked image entry (`rgba8` artifact) has no `texture_id` artifact.
    MissingTextureId {
        /// GUID of the manifest entry that lacks the artifact.
        entry: AssetGuid,
    },
    /// A cooked model entry (`glb` artifact) has no `model_id` artifact.
    MissingModelId {
        /// GUID of the manifest entry that lacks the artifact.
        entry: AssetGuid,
    },
    /// An id artifact is not a canonical positive decimal `u64` (optionally
    /// followed by a single LF).
    InvalidIdArtifact {
        /// Artifact label (`"texture_id"` or `"model_id"`).
        label: String,
        /// Bounded lossy text of the offending artifact bytes.
        value: String,
    },
    /// Two cooked texture entries claimed the same numeric texture id.
    DuplicateTextureId(u64),
    /// Two cooked model entries claimed the same numeric model id.
    DuplicateModelId(u64),
    /// Two material entries (within or across manifests) declared the same
    /// material asset id.
    DuplicateMaterial(u64),
    /// A `rgba8` artifact is not a valid cooked image payload.
    InvalidCookedImage(String),
    /// A `glb` artifact failed LSSMJ model parsing.
    InvalidGlb(String),
    /// A material manifest declares a texture id that no cooked texture
    /// provides.
    MissingTexture {
        /// Missing numeric texture id.
        id: u64,
    },
    /// A material manifest declares a model id that no cooked model provides.
    MissingModel {
        /// Missing numeric model id.
        id: u64,
    },
    /// A `manifest` artifact is not valid UTF-8 or not a valid LSSMJ asset
    /// manifest.
    InvalidManifest(String),
    /// A direct filesystem operation failed.
    Io(io::Error),
    /// The `trit_assets` hot-reload watcher reported an error during `poll` or
    /// `reload_now`; the error text is preserved.
    HotReload(String),
    /// A reference-count operation named a GUID that is not loaded in the
    /// current LSSMJ assets.
    UnknownGuid(AssetGuid),
    /// Releasing a GUID whose reference count is already zero.
    RefsUnderflow(AssetGuid),
    /// Acquiring a GUID whose reference count would overflow `u32`.
    RefCountOverflow(AssetGuid),
    /// The LSSMJ render backend rejected an asset library application.
    Backend(String),
}

impl fmt::Display for LssmjLoadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AssetLibrary(error) => write!(formatter, "runtime asset library error: {error}"),
            Self::Asset(error) => write!(formatter, "LSSMJ asset error: {error}"),
            Self::Cook(error) => write!(formatter, "cook error: {error}"),
            Self::MissingTextureId { entry } => write!(
                formatter,
                "cooked image asset {entry} has no {PNG_TEXTURE_ID_LABEL:?} artifact"
            ),
            Self::MissingModelId { entry } => write!(
                formatter,
                "cooked model asset {entry} has no {GLB_MODEL_ID_LABEL:?} artifact"
            ),
            Self::InvalidIdArtifact { label, value } => write!(
                formatter,
                "artifact {label:?} is not a canonical positive decimal u64 (found {value:?})"
            ),
            Self::DuplicateTextureId(id) => write!(formatter, "duplicate texture id {id}"),
            Self::DuplicateModelId(id) => write!(formatter, "duplicate model id {id}"),
            Self::DuplicateMaterial(id) => write!(formatter, "duplicate material asset id {id}"),
            Self::InvalidCookedImage(message) => {
                write!(formatter, "invalid cooked rgba8 image: {message}")
            }
            Self::InvalidGlb(message) => write!(formatter, "invalid GLB model: {message}"),
            Self::MissingTexture { id } => write!(
                formatter,
                "material manifest references texture id {id} that was not cooked"
            ),
            Self::MissingModel { id } => write!(
                formatter,
                "material manifest references model id {id} that was not cooked"
            ),
            Self::InvalidManifest(message) => {
                write!(formatter, "invalid material manifest artifact: {message}")
            }
            Self::Io(error) => write!(formatter, "I/O error: {error}"),
            Self::HotReload(message) => write!(formatter, "hot reload failed: {message}"),
            Self::UnknownGuid(guid) => {
                write!(
                    formatter,
                    "asset GUID {guid} is not loaded in the current assets"
                )
            }
            Self::RefsUnderflow(guid) => {
                write!(formatter, "asset GUID {guid} has no outstanding references")
            }
            Self::RefCountOverflow(guid) => {
                write!(formatter, "reference count overflow for asset GUID {guid}")
            }
            Self::Backend(message) => {
                write!(formatter, "LSSMJ backend rejected asset library: {message}")
            }
        }
    }
}

impl std::error::Error for LssmjLoadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::AssetLibrary(error) => Some(error),
            Self::Asset(error) => Some(error),
            Self::Cook(error) => Some(error),
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<AssetLibraryError> for LssmjLoadError {
    fn from(error: AssetLibraryError) -> Self {
        Self::AssetLibrary(error)
    }
}

impl From<AssetError> for LssmjLoadError {
    fn from(error: AssetError) -> Self {
        Self::Asset(error)
    }
}

impl From<CookError> for LssmjLoadError {
    fn from(error: CookError) -> Self {
        Self::Cook(error)
    }
}

impl From<io::Error> for LssmjLoadError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// How a cooked manifest entry contributes to the LSSMJ runtime library.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoadedAssetKind {
    /// The entry contributed one LSSMJ texture with this numeric texture id.
    Texture {
        /// Numeric LSSMJ texture id.
        texture_id: u64,
    },
    /// The entry contributed one LSSMJ model with this numeric model id.
    Model {
        /// Numeric LSSMJ model id.
        model_id: u64,
    },
    /// The entry contributed a material manifest and/or several resource kinds.
    ///
    /// `material_ids` are the material asset ids declared by this entry's
    /// material manifest (empty when the entry declares no materials).
    /// `texture_ids` and `model_ids` are the texture/model ids contributed by
    /// the entry or referenced by its material manifest (declared
    /// `textures`/`models` plus the `texture`, `normal_texture` and `model`
    /// references of every material entry). All three lists are sorted
    /// ascending with duplicates removed.
    MaterialManifest {
        /// Sorted material asset ids declared by this entry.
        material_ids: Vec<u64>,
        /// Sorted texture ids contributed by or referenced from this entry.
        texture_ids: Vec<u64>,
        /// Sorted model ids contributed by or referenced from this entry.
        model_ids: Vec<u64>,
    },
}

/// Index entry describing what one cooked source GUID contributed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadedAssetInfo {
    /// Source GUID (the manifest key).
    pub guid: AssetGuid,
    /// Resource kind(s) contributed by this entry.
    pub kind: LoadedAssetKind,
    /// Sorted, de-duplicated GUIDs of the cooked assets this entry depends on:
    /// the source GUIDs that provide the texture/model ids referenced by its
    /// material manifest plus its direct cook-time dependencies, excluding the
    /// entry itself. Used for the reference-counted eviction closure.
    pub dependencies: Vec<AssetGuid>,
}

/// An LSSMJ runtime [`AssetLibrary`] built from cooked `trit-assets` artifacts.
///
/// Besides the library itself it keeps the sorted numeric ids that were loaded
/// (textures, models, materials), the GUIDs of the manifest entries that
/// contributed assets, a deterministic GUID index and the bidirectional
/// GUID to numeric-id maps, so callers can inspect what a load produced
/// without walking the library.
#[derive(Clone, Debug)]
pub struct LssmjRuntimeAssets {
    library: AssetLibrary,
    texture_ids: Vec<u64>,
    model_ids: Vec<u64>,
    material_ids: Vec<u64>,
    source_guids: Vec<AssetGuid>,
    asset_infos: BTreeMap<AssetGuid, LoadedAssetInfo>,
    texture_guids: BTreeMap<u64, AssetGuid>,
    model_guids: BTreeMap<u64, AssetGuid>,
    material_guids: BTreeMap<u64, AssetGuid>,
}

impl LssmjRuntimeAssets {
    /// The loaded LSSMJ runtime library.
    pub fn library(&self) -> &AssetLibrary {
        &self.library
    }

    /// Consumes this wrapper and returns the loaded LSSMJ library.
    pub fn into_library(self) -> AssetLibrary {
        self.library
    }

    /// Numeric texture ids loaded into the library, sorted ascending.
    pub fn texture_ids(&self) -> &[u64] {
        &self.texture_ids
    }

    /// Numeric model ids loaded into the library, sorted ascending.
    pub fn model_ids(&self) -> &[u64] {
        &self.model_ids
    }

    /// Material asset ids loaded into the library, sorted ascending.
    pub fn material_ids(&self) -> &[u64] {
        &self.material_ids
    }

    /// Ascending GUIDs of the manifest entries that contributed at least one
    /// recognized asset (`rgba8`, `glb` or `manifest` artifact).
    pub fn source_guids(&self) -> &[AssetGuid] {
        &self.source_guids
    }

    /// Index entry of `guid`, or `None` when the GUID is not loaded (unknown
    /// or ignored-only manifest entries are not indexed).
    pub fn asset_info(&self, guid: AssetGuid) -> Option<&LoadedAssetInfo> {
        self.asset_infos.get(&guid)
    }

    /// All index entries in ascending GUID order.
    pub fn asset_infos(&self) -> impl Iterator<Item = &LoadedAssetInfo> + '_ {
        self.asset_infos.values()
    }

    /// Source GUID that provided `texture_id`, if any.
    pub fn texture_id_guid(&self, texture_id: u64) -> Option<AssetGuid> {
        self.texture_guids.get(&texture_id).copied()
    }

    /// Alias of [`LssmjRuntimeAssets::texture_id_guid`].
    pub fn guid_for_texture(&self, texture_id: u64) -> Option<AssetGuid> {
        self.texture_id_guid(texture_id)
    }

    /// Source GUID that provided `model_id`, if any.
    pub fn model_id_guid(&self, model_id: u64) -> Option<AssetGuid> {
        self.model_guids.get(&model_id).copied()
    }

    /// Alias of [`LssmjRuntimeAssets::model_id_guid`].
    pub fn guid_for_model(&self, model_id: u64) -> Option<AssetGuid> {
        self.model_id_guid(model_id)
    }

    /// Source GUID whose material manifest declared material `asset_id`, if any.
    pub fn material_guid(&self, asset_id: u64) -> Option<AssetGuid> {
        self.material_guids.get(&asset_id).copied()
    }

    /// Alias of [`LssmjRuntimeAssets::material_guid`].
    pub fn guid_for_material(&self, asset_id: u64) -> Option<AssetGuid> {
        self.material_guid(asset_id)
    }

    /// Sorted material asset ids that map back to a source GUID (the same ids
    /// as [`LssmjRuntimeAssets::material_ids`]).
    pub fn numeric_material_ids(&self) -> Vec<u64> {
        self.material_guids.keys().copied().collect()
    }

    /// Number of textures in the loaded library.
    pub fn texture_count(&self) -> usize {
        self.texture_ids.len()
    }

    /// Number of models in the loaded library.
    pub fn model_count(&self) -> usize {
        self.model_ids.len()
    }

    /// Number of materials in the loaded library.
    pub fn material_count(&self) -> usize {
        self.material_ids.len()
    }

    /// Whether the loaded library contains no texture, model or material.
    pub fn is_empty(&self) -> bool {
        self.texture_ids.is_empty() && self.model_ids.is_empty() && self.material_ids.is_empty()
    }
}

/// Converts a verified [`RuntimeAssetLibrary`] into an LSSMJ runtime library.
///
/// See the [module documentation](self) for the exact per-entry rules, the
/// order in which references are checked and the error mapping. The returned
/// library has passed `AssetLibrary::validate`, so every material texture
/// reference and every asset-to-model binding resolves.
///
/// # Errors
///
/// Returns an [`LssmjLoadError`] describing the first violation in ascending
/// manifest GUID order (and, within one asset, payload parsing before id
/// parsing before duplicate detection before insertion). An empty manifest is
/// valid and produces an empty library.
pub fn build_lssmj_assets(
    source: &RuntimeAssetLibrary,
) -> Result<LssmjRuntimeAssets, LssmjLoadError> {
    struct PendingManifest {
        guid: AssetGuid,
        manifest: AssetManifest,
    }
    struct EntryRecord {
        guid: AssetGuid,
        texture_id: Option<u64>,
        model_id: Option<u64>,
    }

    let mut library = AssetLibrary::new();
    let mut texture_ids: BTreeSet<u64> = BTreeSet::new();
    let mut model_ids: BTreeSet<u64> = BTreeSet::new();
    let mut material_ids: BTreeSet<u64> = BTreeSet::new();
    let mut source_guids: Vec<AssetGuid> = Vec::new();
    let mut texture_guids: BTreeMap<u64, AssetGuid> = BTreeMap::new();
    let mut model_guids: BTreeMap<u64, AssetGuid> = BTreeMap::new();
    let mut material_guids: BTreeMap<u64, AssetGuid> = BTreeMap::new();
    let mut manifests: Vec<PendingManifest> = Vec::new();
    let mut records: Vec<EntryRecord> = Vec::new();

    for entry in source.manifest().entries() {
        let guid = entry.guid;
        let mut own_texture: Option<u64> = None;
        let mut own_model: Option<u64> = None;
        let mut contributed = false;

        if let Some(bytes) = source.artifact(guid, PNG_RGBA8_LABEL)? {
            contributed = true;
            let cooked = decode_cooked_image(&bytes).map_err(|message| {
                LssmjLoadError::InvalidCookedImage(format!("asset {guid}: {message}"))
            })?;
            let image = ImageAsset::new_rgba(cooked.width, cooked.height, cooked.rgba8)?;
            let id = require_id_artifact(source, guid, PNG_TEXTURE_ID_LABEL)?
                .ok_or(LssmjLoadError::MissingTextureId { entry: guid })?;
            if !texture_ids.insert(id) {
                return Err(LssmjLoadError::DuplicateTextureId(id));
            }
            library.textures.insert(TextureId(id), image)?;
            texture_guids.insert(id, guid);
            own_texture = Some(id);
        }

        if let Some(bytes) = source.artifact(guid, GLB_SOURCE_LABEL)? {
            contributed = true;
            let model = ModelAsset::from_glb(&bytes)
                .map_err(|error| LssmjLoadError::InvalidGlb(format!("asset {guid}: {error}")))?;
            let id = require_id_artifact(source, guid, GLB_MODEL_ID_LABEL)?
                .ok_or(LssmjLoadError::MissingModelId { entry: guid })?;
            if !model_ids.insert(id) {
                return Err(LssmjLoadError::DuplicateModelId(id));
            }
            library.models.insert(ModelId(id), model)?;
            model_guids.insert(id, guid);
            own_model = Some(id);
        }

        if let Some(bytes) = source.artifact(guid, MATERIAL_MANIFEST_LABEL)? {
            contributed = true;
            let text = std::str::from_utf8(&bytes).map_err(|error| {
                LssmjLoadError::InvalidManifest(format!(
                    "asset {guid}: material manifest artifact is not valid UTF-8: {error}"
                ))
            })?;
            let manifest = AssetManifest::from_json(text).map_err(|error| {
                LssmjLoadError::InvalidManifest(format!("asset {guid}: {error}"))
            })?;
            manifests.push(PendingManifest { guid, manifest });
        }

        if contributed {
            source_guids.push(guid);
            records.push(EntryRecord {
                guid,
                texture_id: own_texture,
                model_id: own_model,
            });
        }
    }

    let mut manifest_materials: BTreeMap<AssetGuid, Vec<u64>> = BTreeMap::new();
    let mut manifest_textures: BTreeMap<AssetGuid, Vec<u64>> = BTreeMap::new();
    let mut manifest_models: BTreeMap<AssetGuid, Vec<u64>> = BTreeMap::new();

    for pending in &manifests {
        let guid = pending.guid;
        let manifest = &pending.manifest;
        for texture in &manifest.textures {
            if library.textures.get(TextureId(texture.id)).is_none() {
                return Err(LssmjLoadError::MissingTexture { id: texture.id });
            }
            manifest_textures.entry(guid).or_default().push(texture.id);
        }
        for model in &manifest.models {
            if library.models.get(ModelId(model.id)).is_none() {
                return Err(LssmjLoadError::MissingModel { id: model.id });
            }
            manifest_models.entry(guid).or_default().push(model.id);
        }
        for entry in &manifest.materials {
            if !material_ids.insert(entry.asset) {
                return Err(LssmjLoadError::DuplicateMaterial(entry.asset));
            }
            library
                .materials
                .insert(entry.asset, entry.to_material_spec())
                .map_err(|error| match error {
                    AssetError::MaterialExists(asset) => LssmjLoadError::DuplicateMaterial(asset),
                    other => LssmjLoadError::Asset(other),
                })?;
            if let Some(model) = entry.model {
                library.bind_model(entry.asset, ModelId(model))?;
                manifest_models.entry(guid).or_default().push(model);
            }
            material_guids.insert(entry.asset, guid);
            manifest_materials
                .entry(guid)
                .or_default()
                .push(entry.asset);
            if let Some(texture) = entry.texture {
                manifest_textures.entry(guid).or_default().push(texture);
            }
            if let Some(texture) = entry.normal_texture {
                manifest_textures.entry(guid).or_default().push(texture);
            }
        }
    }

    library.validate()?;

    let mut asset_infos: BTreeMap<AssetGuid, LoadedAssetInfo> = BTreeMap::new();
    for record in &records {
        let guid = record.guid;
        let declared_materials = manifest_materials.remove(&guid).unwrap_or_default();
        let referenced_textures = manifest_textures.remove(&guid).unwrap_or_default();
        let referenced_models = manifest_models.remove(&guid).unwrap_or_default();
        let has_manifest = manifests.iter().any(|pending| pending.guid == guid);
        let mut dependency_texture_ids = referenced_textures.clone();
        let mut dependency_model_ids = referenced_models.clone();
        let kind = match (has_manifest, record.texture_id, record.model_id) {
            (false, Some(texture_id), None) => LoadedAssetKind::Texture { texture_id },
            (false, None, Some(model_id)) => LoadedAssetKind::Model { model_id },
            (_, texture_id, model_id) => {
                let mut textures = referenced_textures;
                if let Some(texture_id) = texture_id {
                    textures.push(texture_id);
                }
                let mut models = referenced_models;
                if let Some(model_id) = model_id {
                    models.push(model_id);
                }
                LoadedAssetKind::MaterialManifest {
                    material_ids: sorted_unique(declared_materials),
                    texture_ids: sorted_unique(textures),
                    model_ids: sorted_unique(models),
                }
            }
        };
        if let Some(texture_id) = record.texture_id {
            dependency_texture_ids.push(texture_id);
        }
        if let Some(model_id) = record.model_id {
            dependency_model_ids.push(model_id);
        }
        let mut dependencies: BTreeSet<AssetGuid> = BTreeSet::new();
        for texture_id in &dependency_texture_ids {
            if let Some(dependency) = texture_guids.get(texture_id)
                && *dependency != guid
            {
                dependencies.insert(*dependency);
            }
        }
        for model_id in &dependency_model_ids {
            if let Some(dependency) = model_guids.get(model_id)
                && *dependency != guid
            {
                dependencies.insert(*dependency);
            }
        }
        if let Some(entry) = source.entry(guid) {
            for dependency in &entry.dependencies {
                if *dependency != guid {
                    dependencies.insert(*dependency);
                }
            }
        }
        asset_infos.insert(
            guid,
            LoadedAssetInfo {
                guid,
                kind,
                dependencies: dependencies.into_iter().collect(),
            },
        );
    }

    Ok(LssmjRuntimeAssets {
        library,
        texture_ids: texture_ids.into_iter().collect(),
        model_ids: model_ids.into_iter().collect(),
        material_ids: material_ids.into_iter().collect(),
        source_guids,
        asset_infos,
        texture_guids,
        model_guids,
        material_guids,
    })
}

/// Sorts `values` ascending and removes duplicates.
fn sorted_unique(mut values: Vec<u64>) -> Vec<u64> {
    values.sort_unstable();
    values.dedup();
    values
}

/// Reads and parses an optional id artifact of `guid`.
///
/// Returns `Ok(None)` when the entry has no artifact with `label`, and
/// [`LssmjLoadError::InvalidIdArtifact`] when the bytes are not a canonical
/// positive decimal `u64` (with an optional single trailing LF).
fn require_id_artifact(
    source: &RuntimeAssetLibrary,
    guid: AssetGuid,
    label: &str,
) -> Result<Option<u64>, LssmjLoadError> {
    let Some(bytes) = source.artifact(guid, label)? else {
        return Ok(None);
    };
    parse_id_artifact(&bytes)
        .map(Some)
        .map_err(|_| LssmjLoadError::InvalidIdArtifact {
            label: label.to_string(),
            value: describe_artifact_value(&bytes),
        })
}

/// Convenience loader that reads a manifest file and builds LSSMJ runtime
/// assets in one step.
#[derive(Clone, Copy, Debug, Default)]
pub struct LssmjAssetLoader;

impl LssmjAssetLoader {
    /// Creates a loader.
    pub fn new() -> Self {
        Self
    }

    /// Loads `manifest_path` against `cache_root` with
    /// [`RuntimeAssetLibrary::load`] and converts the verified library with
    /// [`build_lssmj_assets`].
    ///
    /// # Errors
    ///
    /// Returns [`LssmjLoadError::AssetLibrary`] when the manifest file cannot
    /// be read, parsed or verified against the cache, and any error of
    /// [`build_lssmj_assets`] when the cooked assets cannot be converted.
    pub fn load_from_paths(
        cache_root: impl Into<PathBuf>,
        manifest_path: impl AsRef<Path>,
    ) -> Result<LssmjRuntimeAssets, LssmjLoadError> {
        let runtime = RuntimeAssetLibrary::load(cache_root, manifest_path.as_ref())?;
        build_lssmj_assets(&runtime)
    }

    /// Converts an already verified [`RuntimeAssetLibrary`], equivalent to
    /// [`build_lssmj_assets`].
    pub fn load_from_runtime(
        source: &RuntimeAssetLibrary,
    ) -> Result<LssmjRuntimeAssets, LssmjLoadError> {
        build_lssmj_assets(source)
    }
}

/// Result of a successful LSSMJ-level hot reload.
///
/// `reload` is the report returned by the underlying
/// [`trit_assets::RuntimeHotReload`] (manifest diff and verification
/// counters); the three counts describe the rebuilt LSSMJ library.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LssmjReloadReport {
    /// Diff and verification counters of the runtime manifest reload.
    pub reload: ReloadReport,
    /// Number of textures in the rebuilt LSSMJ library.
    pub textures: usize,
    /// Number of models in the rebuilt LSSMJ library.
    pub models: usize,
    /// Number of materials in the rebuilt LSSMJ library.
    pub materials: usize,
}

/// Watches a cook manifest file and atomically hot-swaps the LSSMJ runtime
/// assets built from it.
///
/// See the [module documentation](self) for the exact polling, error and
/// recovery semantics. In short: the LSSMJ library is replaced only after both
/// the runtime-layer reload and the LSSMJ conversion succeed; any failure
/// keeps the previous [`LssmjRuntimeAssets`] intact, records
/// [`last_error`](Self::last_error) and is returned to the caller.
#[derive(Debug)]
pub struct LssmjAssetHotReload {
    runtime: RuntimeHotReload,
    assets: LssmjRuntimeAssets,
    last_error: Option<String>,
}

impl LssmjAssetHotReload {
    /// Performs the initial load.
    ///
    /// Creates the [`RuntimeHotReload`] watcher (which verifies every artifact
    /// of the manifest file against `cache_root`) and builds the initial
    /// [`LssmjRuntimeAssets`]. A missing, unreadable, malformed, unverifiable
    /// or unconvertible initial manifest is returned as an error and no
    /// watcher is created.
    pub fn new(
        cache_root: impl Into<PathBuf>,
        manifest_path: impl Into<PathBuf>,
    ) -> Result<Self, LssmjLoadError> {
        let runtime = RuntimeHotReload::new(cache_root, manifest_path)?;
        let assets = build_lssmj_assets(runtime.library())?;
        Ok(Self {
            runtime,
            assets,
            last_error: None,
        })
    }

    /// The current LSSMJ runtime library.
    pub fn library(&self) -> &AssetLibrary {
        self.assets.library()
    }

    /// The current LSSMJ runtime assets (library plus loaded ids and source
    /// GUIDs).
    pub fn assets(&self) -> &LssmjRuntimeAssets {
        &self.assets
    }

    /// The underlying `trit-assets` watcher.
    pub fn runtime_hot_reload(&self) -> &RuntimeHotReload {
        &self.runtime
    }

    /// The current runtime library owned by the underlying watcher.
    ///
    /// After an LSSMJ conversion failure this library may already reflect a
    /// newer manifest than [`library`](Self::library), which keeps the last
    /// successfully converted assets.
    pub fn runtime_library(&self) -> &RuntimeAssetLibrary {
        self.runtime.library()
    }

    /// The manifest file being watched.
    pub fn manifest_path(&self) -> &Path {
        self.runtime.manifest_path()
    }

    /// Error recorded by the most recent failed [`poll`](Self::poll) or
    /// [`reload_now`](Self::reload_now), cleared by the next successful
    /// reload. Polling an unchanged bad manifest keeps the recorded error even
    /// though `poll` returns `Ok(None)`.
    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// Re-reads the manifest file when its content fingerprint changed and
    /// swaps the LSSMJ assets on success.
    ///
    /// - `Ok(None)`: the manifest file content is unchanged; `last_error` is
    ///   kept as is.
    /// - `Ok(Some(report))`: both the runtime reload and the LSSMJ rebuild
    ///   succeeded; the new assets replaced the old ones and `last_error` is
    ///   cleared.
    /// - `Err(LssmjLoadError::HotReload(_))`: the runtime-layer poll failed;
    ///   old assets are kept and `last_error` is recorded.
    /// - `Err(other)`: the runtime layer accepted a new manifest but the LSSMJ
    ///   conversion failed; old assets are kept, `last_error` is recorded, and
    ///   the runtime layer keeps its new manifest (retry with
    ///   [`reload_now`](Self::reload_now) or wait for the next manifest
    ///   change).
    pub fn poll(&mut self) -> Result<Option<LssmjReloadReport>, LssmjLoadError> {
        let outcome = self.runtime.poll();
        match outcome {
            Ok(None) => Ok(None),
            Err(error) => Err(self.record_failure(LssmjLoadError::HotReload(error.to_string()))),
            Ok(Some(reload)) => self.apply_reload(reload).map(Some),
        }
    }

    /// Forces the runtime layer to re-read, verify and reload the current
    /// manifest file even when its content fingerprint is unchanged, then
    /// rebuilds the LSSMJ assets.
    ///
    /// Useful to retry after an external fix (for example restoring a missing
    /// cache artifact) without touching the manifest file. On success the new
    /// assets replace the old ones, `last_error` is cleared and the report is
    /// returned (an unchanged manifest yields empty `added`/`updated`/`removed`
    /// lists). On failure the old assets are kept, `last_error` is recorded
    /// and the error is returned.
    pub fn reload_now(&mut self) -> Result<LssmjReloadReport, LssmjLoadError> {
        let outcome = self.runtime.reload_now();
        match outcome {
            Ok(reload) => self.apply_reload(reload),
            Err(error) => Err(self.record_failure(LssmjLoadError::HotReload(error.to_string()))),
        }
    }

    /// Records `error` as the current `last_error` and returns it unchanged.
    fn record_failure(&mut self, error: LssmjLoadError) -> LssmjLoadError {
        self.last_error = Some(error.to_string());
        error
    }

    /// Rebuilds the LSSMJ assets from the current runtime library and swaps
    /// them in only when the conversion succeeds.
    fn apply_reload(&mut self, reload: ReloadReport) -> Result<LssmjReloadReport, LssmjLoadError> {
        match build_lssmj_assets(self.runtime.library()) {
            Ok(assets) => {
                let report = LssmjReloadReport {
                    reload,
                    textures: assets.texture_count(),
                    models: assets.model_count(),
                    materials: assets.material_count(),
                };
                self.assets = assets;
                self.last_error = None;
                Ok(report)
            }
            Err(error) => Err(self.record_failure(error)),
        }
    }
}
