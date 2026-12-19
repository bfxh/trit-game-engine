#![forbid(unsafe_code)]
#![deny(missing_docs)]
//! LSSMJ-side importers and runtime loading for the `trit-cook` asset pipeline.
//!
//! This crate connects the strict decoders of [`lssmj_assets`] to the engine's
//! [`trit_cook::Importer`] contract and loads cooked assets from a verified
//! [`trit_assets::RuntimeAssetLibrary`] into an LSSMJ
//! [`lssmj_assets::AssetLibrary`], with atomic hot reload. It adds no
//! third-party dependencies beyond `lssmj-assets`, `trit-assets` and
//! `trit-cook`, and is fully deterministic: the same source bytes, settings
//! and importer version always produce byte-identical artifacts.
//!
//! # Importers
//!
//! | Importer | Name | Version | Source | Artifacts |
//! | --- | --- | --- | --- | --- |
//! | [`PngImporter`] | [`PNG_IMPORTER_NAME`] (`"image.png"`) | [`PNG_IMPORTER_VERSION`] (`1`) | PNG image | `rgba8`, `meta`, optional `texture_id` |
//! | [`GlbImporter`] | [`GLB_IMPORTER_NAME`] (`"model.glb"`) | [`GLB_IMPORTER_VERSION`] (`1`) | binary glTF 2.0 (GLB) | `glb`, `meta`, optional `model_id` |
//!
//! Call [`register_lssmj_importers`] to add both importers to an existing
//! [`trit_cook::ImporterRegistry`], or [`lssmj_registry`] to build a fresh
//! registry containing exactly these two importers. Combine it with
//! [`trit_assets::builtin_registry`] to cook texture, model and material
//! manifests in one project.
//!
//! # `image.png`
//!
//! The source is decoded strictly with [`lssmj_assets::ImageAsset::from_png`]
//! (default [`lssmj_assets::ImageLimits`]: 4096x4096 pixels, 64 MiB decoded
//! RGBA8, CRC and Adler-32 verified, grayscale/palette inputs expanded to
//! RGBA8). Empty, truncated, corrupt or oversized PNG data is rejected.
//!
//! Settings:
//!
//! - `texture_id` ([`PNG_TEXTURE_ID_SETTING`]): optional. The value must be a
//!   canonical positive decimal `u64` (ASCII digits only, no sign, no leading
//!   zeros, no whitespace, value > 0); any other value is rejected with
//!   [`CookError::Importer`] and a message containing `texture_id`. When
//!   present, the importer additionally emits the `texture_id` artifact.
//! - Every other settings key is accepted and ignored (legacy behavior); only
//!   `texture_id` changes the output.
//!
//! Artifacts:
//!
//! - `rgba8`: canonical cooked image payload in the [`COOKED_IMAGE_MAGIC`]
//!   format (see [`encode_cooked_image`] / [`decode_cooked_image`]):
//!   `b"TRITIMG1"` (8 bytes) + `width` (`u32` little-endian) + `height`
//!   (`u32` little-endian) + tightly packed row-major RGBA8 pixels
//!   (`width * height * 4` bytes).
//! - `meta`: UTF-8 text, LF line endings, single trailing LF:
//!
//!   ```text
//!   trit-image-meta 1
//!   width <u32>
//!   height <u32>
//!   pixels <u64>
//!   bytes <usize>
//!   ```
//!
//!   `pixels` is `width * height`; `bytes` is the byte length of the `rgba8`
//!   artifact (header plus pixel payload, i.e. `16 + width * height * 4`).
//! - `texture_id` ([`PNG_TEXTURE_ID_LABEL`]): only when the `texture_id`
//!   setting is present. Canonical decimal id followed by one LF, for example
//!   `3\n`.
//!
//! # `model.glb`
//!
//! The source is parsed strictly with [`lssmj_assets::ModelAsset::from_glb`]
//! (default [`lssmj_assets::ModelLimits`]); only binary GLB 2.0 is accepted.
//! `.gltf` JSON sources with external buffers are not supported by this
//! importer.
//!
//! Settings:
//!
//! - `format` ([`GLB_FORMAT_SETTING`]): optional. When present its value must
//!   be exactly the lowercase string `glb` ([`GLB_FORMAT_GLB`]); any other
//!   value (including `GLB` or `gltf`) is rejected with
//!   [`CookError::Importer`].
//! - `model_id` ([`GLB_MODEL_ID_SETTING`]): optional. When present the value
//!   must be a canonical positive decimal `u64` with the same rules as the PNG
//!   `texture_id` setting; invalid values are rejected with a message
//!   containing `model_id`. When present, the importer additionally emits the
//!   `model_id` artifact.
//! - Any other settings key is rejected with [`CookError::Importer`], so a
//!   misspelled key cannot silently disable validation.
//!
//! Artifacts:
//!
//! - `glb`: the validated source bytes, unchanged (no re-encoding).
//! - `meta`: UTF-8 text, LF line endings, single trailing LF:
//!
//!   ```text
//!   trit-model-meta 1
//!   vertices <n>
//!   indices <n>
//!   triangles <n>
//!   skinned <true|false>
//!   joints <n>
//!   clips <n>
//!   animation_us <u64>
//!   ```
//!
//!   `vertices` is the rest-pose vertex count (`ModelAsset::vertices` /
//!   `rest_vertices`), `indices` is the index count, `triangles` is
//!   `indices / 3` (LSSMJ guarantees the index count is a multiple of 3),
//!   `skinned` is whether the model is skinned, `joints` is
//!   `ModelAsset::skin_joint_count()`, `clips` is `ModelAsset::clip_count()`
//!   and `animation_us` is the clip-0 duration in whole microseconds:
//!   `(animation_seconds() * 1_000_000).round()`, with non-finite or
//!   non-positive durations mapped to `0`.
//! - `model_id` ([`GLB_MODEL_ID_LABEL`]): only when the `model_id` setting is
//!   present. Canonical decimal id followed by one LF, for example `1\n`.
//!
//! # Errors
//!
//! Importer failures are returned as [`CookError::Importer`] with
//! `asset: input.guid`, `importer` set to the importer's registered name and
//! a message prefixed with `PNG` or `GLB` that includes the underlying LSSMJ
//! error text. When an importer is invoked through `trit_cook::cook`, the
//! pipeline wraps the returned error in its own `CookError::Importer` using
//! the asset and importer recorded in the database.
//!
//! # Runtime loading
//!
//! [`build_lssmj_assets`] converts a verified
//! [`trit_assets::RuntimeAssetLibrary`] into [`LssmjRuntimeAssets`] (an
//! [`lssmj_assets::AssetLibrary`] plus the sorted numeric ids that were
//! loaded). Manifest entries are visited in ascending GUID order and only
//! known artifact labels are read; unknown labels are ignored and an empty
//! library is valid. The loader requires every `rgba8` entry to carry a
//! canonical positive decimal `texture_id` artifact and every `glb` entry a
//! `model_id` artifact. Entries with a `manifest` artifact (from the
//! material-manifest importer) are parsed with
//! [`lssmj_assets::AssetManifest::from_json`] and applied after all textures
//! and models have been collected: declared texture/model ids must exist,
//! materials are inserted, `model` references are bound with
//! `AssetLibrary::bind_model`, duplicates are rejected, and the final
//! `AssetLibrary::validate()` confirms every reference resolves.
//!
//! [`LssmjAssetLoader::load_from_paths`] is a convenience wrapper around
//! [`trit_assets::RuntimeAssetLibrary::load`] plus [`build_lssmj_assets`].
//! All failures are reported as [`LssmjLoadError`].
//!
//! # Hot reload
//!
//! [`LssmjAssetHotReload`] combines [`trit_assets::RuntimeHotReload`] with the
//! current [`LssmjRuntimeAssets`]. [`LssmjAssetHotReload::poll`] returns
//! `Ok(None)` while the manifest file is unchanged, `Ok(Some(report))` with an
//! [`LssmjReloadReport`] after a successful runtime reload **and** LSSMJ
//! rebuild (the new assets replace the old ones atomically and `last_error` is
//! cleared), and `Err` when either layer fails. On any failure the previous
//! LSSMJ assets stay active and `last_error` records the error;
//! [`LssmjAssetHotReload::reload_now`] forces a re-read of the current manifest
//! file to retry after an external fix. See [`LssmjAssetHotReload`] and the
//! `runtime` module documentation for the full semantics.
//!
//! # GUID index and scene references
//!
//! [`LssmjRuntimeAssets`] records a deterministic GUID index built by
//! [`build_lssmj_assets`]: every recognized source GUID maps to a
//! [`LoadedAssetInfo`] carrying its [`LoadedAssetKind`] (texture, model or
//! material manifest with the declared material and referenced texture/model
//! ids) and the sorted GUID `dependencies` of the resources it references.
//! Bidirectional lookups (`texture_id_guid`, `model_id_guid`, `material_guid`
//! and the `guid_for_*` aliases) map numeric LSSMJ ids back to source GUIDs.
//!
//! The `refs` module resolves scene component values (`Int` asset ids or
//! `Text` GUIDs/decimal ids) to [`ResolvedSceneAsset`] values via
//! [`resolve_scene_asset_value`], validates a whole scene against those
//! mappings with [`validate_scene_asset_refs`] (returning resolved references
//! and [`SceneAssetIssue`] problems) and provides the reverse lookup
//! [`scene_refs_for_guid`]. Scene rules reuse [`AssetRefRules`] (also exported
//! as [`SceneGuidRules`]).
//!
//! # Cooked runtime, reference counting and unloading
//!
//! [`CookedAssetRuntime`] extends the hot-reload wrapper with reference
//! counting (`acquire`, `release`, `references`, `referenced_guids`,
//! `total_refs`), atomic switching with a backend apply callback
//! (`poll_and_apply`, `reload_and_apply`, `poll_and_apply_to_backend`), a
//! [`SceneWgpuBackend`](lssmj_scene_wgpu::SceneWgpuBackend) application helper
//! (`apply_to_backend`) and reference-counted eviction
//! (`unload_unreferenced`). A failed conversion or apply call keeps the old
//! library, generation and reference counts intact, records `last_error` and
//! leaves the switch pending so `retry` or the next poll can complete it.
//!
//! # External importer helper
//!
//! The binary `trit-cook-lssmj-importer` implements the `TRITIMP1` helper
//! protocol for [`PNG_IMPORTER_NAME`] (`image.png`) and [`GLB_IMPORTER_NAME`]
//! (`model.glb`). [`lssmj_external_importer_specs`] returns the matching
//! `(name, program)` pairs for `trit-assets` CLI
//! `--external-importer <name>=<program>` options, and
//! [`register_lssmj_external_importers`] registers them directly in an
//! [`trit_cook::ImporterRegistry`].
//!
//! # Determinism
//!
//! Importers read nothing from the filesystem and depend only on
//! [`ImportInput::source`] and [`ImportInput::settings`]. Artifact order is
//! fixed (`rgba8`, `meta`, then `texture_id` when set; `glb`, `meta`, then
//! `model_id` when set), equal inputs yield byte-identical outputs, and
//! [`ImportInput::guid`] / [`ImportInput::path`] only appear in error values.

mod cooked_image;
mod cooked_runtime;
mod glb;
mod ids;
mod png;
mod refs;
mod runtime;

pub use cooked_image::{
    COOKED_IMAGE_HEADER_LEN, COOKED_IMAGE_MAGIC, CookedImage, decode_cooked_image,
    encode_cooked_image,
};
pub use cooked_runtime::{
    CookedApplyReport, CookedAssetChange, CookedAssetChangeKind, CookedAssetRuntime, UnloadReport,
};
pub use glb::{
    GLB_FORMAT_GLB, GLB_FORMAT_SETTING, GLB_IMPORTER_NAME, GLB_IMPORTER_VERSION, GLB_META_HEADER,
    GLB_META_LABEL, GLB_MODEL_ID_LABEL, GLB_MODEL_ID_SETTING, GLB_SOURCE_LABEL, GlbImporter,
};
pub use png::{
    PNG_IMPORTER_NAME, PNG_IMPORTER_VERSION, PNG_META_HEADER, PNG_META_LABEL, PNG_RGBA8_LABEL,
    PNG_TEXTURE_ID_LABEL, PNG_TEXTURE_ID_SETTING, PngImporter,
};
pub use refs::{
    AssetRefRules, ResolvedSceneAsset, ResolvedSceneRef, SceneAssetIssue, SceneAssetProblem,
    SceneAssetValidation, SceneGuidRules, resolve_scene_asset_value, scene_refs_for_guid,
    validate_scene_asset_refs,
};
pub use runtime::{
    LoadedAssetInfo, LoadedAssetKind, LssmjAssetHotReload, LssmjAssetLoader, LssmjLoadError,
    LssmjReloadReport, LssmjRuntimeAssets, MATERIAL_MANIFEST_LABEL, build_lssmj_assets,
};

use std::path::PathBuf;

use trit_assets::external::register_external_importers;

use trit_cook::{CookError, ImporterId, ImporterRegistry};

/// Registers [`PngImporter`] and [`GlbImporter`] in `registry`.
///
/// Both names ([`PNG_IMPORTER_NAME`], [`GLB_IMPORTER_NAME`]) are checked
/// before anything is registered, so a name conflict leaves `registry`
/// unchanged and returns [`CookError::DuplicateImporter`] naming the first
/// conflicting importer (`image.png` before `model.glb`).
pub fn register_lssmj_importers(registry: &mut ImporterRegistry) -> Result<(), CookError> {
    for name in [PNG_IMPORTER_NAME, GLB_IMPORTER_NAME] {
        if registry.get(name).is_some() {
            return Err(CookError::DuplicateImporter {
                name: name.to_string(),
            });
        }
    }
    registry.register(Box::new(PngImporter::new()))?;
    registry.register(Box::new(GlbImporter::new()))?;
    Ok(())
}

/// Creates a new registry containing [`PngImporter`] and [`GlbImporter`].
///
/// Registration cannot conflict on a fresh registry, so this only returns
/// `Err` if the engine rejects one of the importer names.
pub fn lssmj_registry() -> Result<ImporterRegistry, CookError> {
    let mut registry = ImporterRegistry::new();
    register_lssmj_importers(&mut registry)?;
    Ok(registry)
}

/// Returns the external importer `(name, program)` specifications that route
/// [`PNG_IMPORTER_NAME`] and [`GLB_IMPORTER_NAME`] through the
/// `trit-cook-lssmj-importer` helper binary at `program`.
///
/// The returned vector is ordered `[("image.png", program), ("model.glb",
/// program)]` and can be passed to
/// [`trit_assets::register_external_importers`] or to the `trit-cook` CLI as
/// repeated `--external-importer <name>=<program>` options.
pub fn lssmj_external_importer_specs(program: impl Into<PathBuf>) -> Vec<(String, PathBuf)> {
    let program = program.into();
    vec![
        (PNG_IMPORTER_NAME.to_string(), program.clone()),
        (GLB_IMPORTER_NAME.to_string(), program),
    ]
}

/// Registers [`PNG_IMPORTER_NAME`] and [`GLB_IMPORTER_NAME`] as external
/// `TRITIMP1` importers backed by the helper program at `program`.
///
/// Equivalent to
/// `register_external_importers(registry, &lssmj_external_importer_specs(program))`;
/// validation and duplicate detection are atomic, leaving `registry` unchanged
/// on error. Typical use is registering a `trit-cook` CLI registry or a custom
/// registry with the `trit-cook-lssmj-importer` binary path.
pub fn register_lssmj_external_importers(
    registry: &mut ImporterRegistry,
    program: impl Into<PathBuf>,
) -> Result<(), CookError> {
    let specs = lssmj_external_importer_specs(program);
    register_external_importers(registry, &specs)
}

/// Returns the validated [`ImporterId`] for a static importer name constant.
pub(crate) fn importer_id(name: &str) -> ImporterId {
    ImporterId::new(name).expect("static importer name constants are valid importer ids")
}
