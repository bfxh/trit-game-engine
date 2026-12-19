//! Scene asset-reference resolution between LSSMJ runtime assets and scenes.
//!
//! A scene component listed in [`AssetRefRules`] (re-exported here as
//! [`SceneGuidRules`]) holds either a positive integer asset id
//! ([`AssetRefValue::Int`]) or non-empty text ([`AssetRefValue::Text`]).
//! [`resolve_scene_asset_value`] maps such a value to the LSSMJ runtime
//! resource it names:
//!
//! - **Integers** (`Int(id)` with `id > 0`): the numeric id is looked up as a
//!   material asset id first (`material_guid`), then as a texture id
//!   (`texture_id_guid`), then as a model id (`model_id_guid`). A material id
//!   also reports its model binding (`AssetLibrary::model_id_for_asset`) and
//!   its base-colour (or else normal) texture reference from the loaded
//!   material library. Zero and negative integers resolve to `None`.
//! - **Text**: text that parses as an [`AssetGuid`] resolves only when the GUID
//!   is present in the loaded index; the resolved resource information is
//!   taken from its [`LoadedAssetKind`] (for a
//!   [`LoadedAssetKind::MaterialManifest`] the first sorted id of each list is
//!   reported). Text that is not a GUID must be a canonical positive decimal
//!   `u64` (ASCII digits only, no leading zeros, no sign) and resolves like
//!   the equivalent integer; any other text resolves to `None`.
//!
//! [`validate_scene_asset_refs`] scans the scene with
//! [`trit_editor::scan_scene_asset_refs`] (which only yields positive
//! integers and non-empty text) and splits the references into resolved
//! references and [`SceneAssetIssue`] values. Because the scanner ignores every
//! other component value (zero/negative integers, empty text, floats, booleans,
//! vectors, lists, maps), such values never produce a resolution or an issue.
//! Both lists follow the scan order: ascending entity id, then ascending
//! component name. [`scene_refs_for_guid`] is the reverse lookup returning
//! every resolved reference pointing at one GUID.

use std::fmt;

pub use trit_editor::AssetRefRules;
use trit_editor::{AssetRefValue, scan_scene_asset_refs};
use trit_scene::{EntityId, Scene, SceneError};

use trit_cook::AssetGuid;

use crate::runtime::{LoadedAssetInfo, LoadedAssetKind, LssmjLoadError, LssmjRuntimeAssets};

/// Alias of [`AssetRefRules`] naming the component rules used for scene GUID
/// validation.
pub type SceneGuidRules = AssetRefRules;

/// A scene asset reference resolved to one loaded LSSMJ resource.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedSceneAsset {
    /// Source GUID of the loaded resource (texture, model or material
    /// manifest entry).
    pub guid: AssetGuid,
    /// Material asset id when the reference resolved to a material.
    pub material_id: Option<u64>,
    /// Model id when the reference resolved to a model, or the model bound to
    /// a resolved material (or the first model id referenced by a resolved
    /// material manifest GUID).
    pub model_id: Option<u64>,
    /// Texture id when the reference resolved to a texture, or the texture
    /// referenced by a resolved material (or the first texture id referenced by
    /// a resolved material manifest GUID).
    pub texture_id: Option<u64>,
}

/// One scanned scene reference together with its successful resolution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedSceneRef {
    /// Entity carrying the reference component.
    pub entity: EntityId,
    /// Component name (one of the configured rule components).
    pub component: String,
    /// Reference value as stored in the scene.
    pub value: AssetRefValue,
    /// Resolved LSSMJ resource.
    pub resolved: ResolvedSceneAsset,
}

/// What is wrong with one scanned asset reference.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SceneAssetProblem {
    /// A positive numeric reference (or canonical decimal text) has no
    /// material, texture or model mapping in the loaded assets.
    UnknownAsset {
        /// The unknown numeric id.
        id: u64,
    },
    /// A GUID-shaped text reference names a GUID that is not loaded.
    UnknownGuid {
        /// The unknown GUID.
        guid: AssetGuid,
    },
    /// Text is neither a valid GUID nor a canonical unsigned decimal id.
    InvalidText {
        /// The rejected text.
        text: String,
    },
    /// A numeric reference was zero (negative integers are filtered out by the
    /// scanner before validation).
    NonPositive {
        /// The offending value.
        value: i64,
    },
}

impl fmt::Display for SceneAssetProblem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownAsset { id } => write!(formatter, "unknown asset id {id}"),
            Self::UnknownGuid { guid } => write!(formatter, "unknown asset GUID {guid}"),
            Self::InvalidText { text } => write!(
                formatter,
                "invalid asset reference {text:?} (expected a GUID or canonical decimal asset id)"
            ),
            Self::NonPositive { value } => {
                write!(formatter, "asset id {value} must be positive")
            }
        }
    }
}

/// One scanned scene reference that did not resolve.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneAssetIssue {
    /// Entity carrying the offending component.
    pub entity: EntityId,
    /// Component name.
    pub component: String,
    /// Reference value as stored in the scene.
    pub value: AssetRefValue,
    /// Why the value did not resolve.
    pub problem: SceneAssetProblem,
}

impl fmt::Display for SceneAssetIssue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "entity={} component={} value={} problem={}",
            self.entity, self.component, self.value, self.problem
        )
    }
}

/// Result of validating the asset references of one scene.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SceneAssetValidation {
    /// Resolved references, in scan order (ascending entity id, then component
    /// name).
    pub resolved: Vec<ResolvedSceneRef>,
    /// Unresolved references, in scan order.
    pub issues: Vec<SceneAssetIssue>,
}

impl SceneAssetValidation {
    /// Whether every scanned reference resolved.
    pub fn is_ok(&self) -> bool {
        self.issues.is_empty()
    }
}

/// Resolves one scanned reference value against the loaded LSSMJ assets.
///
/// See the [module documentation](self) for the exact lookup order. Returns
/// `Ok(None)` when the value names nothing (non-positive integer, zero decimal
/// text, unknown GUID, unmapped id or non-GUID/non-decimal text); the
/// `Result` is kept for API symmetry with fallible callers and currently always
/// carries `Ok`.
pub fn resolve_scene_asset_value(
    value: &AssetRefValue,
    assets: &LssmjRuntimeAssets,
) -> Result<Option<ResolvedSceneAsset>, LssmjLoadError> {
    Ok(match value {
        AssetRefValue::Int(number) => match u64::try_from(*number) {
            Ok(id) if *number > 0 => resolve_numeric_id(id, assets),
            _ => None,
        },
        AssetRefValue::Text(text) => resolve_text(text, assets),
    })
}

fn resolve_text(text: &str, assets: &LssmjRuntimeAssets) -> Option<ResolvedSceneAsset> {
    if let Ok(guid) = text.parse::<AssetGuid>() {
        return assets.asset_info(guid).map(resolved_from_info);
    }
    let id = parse_canonical_decimal(text)?;
    if id == 0 {
        return None;
    }
    resolve_numeric_id(id, assets)
}

fn resolve_numeric_id(id: u64, assets: &LssmjRuntimeAssets) -> Option<ResolvedSceneAsset> {
    if id == 0 {
        return None;
    }
    if let Some(guid) = assets.material_guid(id) {
        let library = assets.library();
        let model_id = library.model_id_for_asset(id).map(|model| model.0);
        let texture_id = library
            .materials
            .get(id)
            .and_then(|spec| spec.base_color_texture.or(spec.normal_texture))
            .map(|texture| texture.0);
        return Some(ResolvedSceneAsset {
            guid,
            material_id: Some(id),
            model_id,
            texture_id,
        });
    }
    if let Some(guid) = assets.texture_id_guid(id) {
        return Some(ResolvedSceneAsset {
            guid,
            material_id: None,
            model_id: None,
            texture_id: Some(id),
        });
    }
    if let Some(guid) = assets.model_id_guid(id) {
        return Some(ResolvedSceneAsset {
            guid,
            material_id: None,
            model_id: Some(id),
            texture_id: None,
        });
    }
    None
}

fn resolved_from_info(info: &LoadedAssetInfo) -> ResolvedSceneAsset {
    match &info.kind {
        LoadedAssetKind::Texture { texture_id } => ResolvedSceneAsset {
            guid: info.guid,
            material_id: None,
            model_id: None,
            texture_id: Some(*texture_id),
        },
        LoadedAssetKind::Model { model_id } => ResolvedSceneAsset {
            guid: info.guid,
            material_id: None,
            model_id: Some(*model_id),
            texture_id: None,
        },
        LoadedAssetKind::MaterialManifest {
            material_ids,
            texture_ids,
            model_ids,
        } => ResolvedSceneAsset {
            guid: info.guid,
            material_id: material_ids.first().copied(),
            model_id: model_ids.first().copied(),
            texture_id: texture_ids.first().copied(),
        },
    }
}

/// Parses canonical unsigned decimal `u64` text: ASCII digits only, no sign,
/// no leading zeros except `0` itself.
fn parse_canonical_decimal(text: &str) -> Option<u64> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let value: u64 = text.parse().ok()?;
    if value.to_string() != text {
        return None;
    }
    Some(value)
}

/// Scans `scene` with `rules` and resolves every reference against `assets`.
///
/// References that resolve are collected in [`SceneAssetValidation::resolved`],
/// the others in [`SceneAssetValidation::issues`]; both are ordered by entity
/// id and then component name (the order of
/// [`trit_editor::scan_scene_asset_refs`]). Invalid rule component names
/// are rejected with [`SceneError::InvalidComponentName`].
pub fn validate_scene_asset_refs(
    scene: &Scene,
    rules: &AssetRefRules,
    assets: &LssmjRuntimeAssets,
) -> Result<SceneAssetValidation, SceneError> {
    let mut validation = SceneAssetValidation::default();
    for reference in scan_scene_asset_refs(scene, rules)? {
        match resolve_scene_asset_value(&reference.value, assets)
            .ok()
            .flatten()
        {
            Some(resolved) => validation.resolved.push(ResolvedSceneRef {
                entity: reference.entity,
                component: reference.component,
                value: reference.value,
                resolved,
            }),
            None => {
                let problem = classify_problem(&reference.value, assets);
                validation.issues.push(SceneAssetIssue {
                    entity: reference.entity,
                    component: reference.component,
                    value: reference.value,
                    problem,
                });
            }
        }
    }
    Ok(validation)
}

fn classify_problem(value: &AssetRefValue, assets: &LssmjRuntimeAssets) -> SceneAssetProblem {
    match value {
        AssetRefValue::Int(number) => {
            if *number <= 0 {
                SceneAssetProblem::NonPositive { value: *number }
            } else {
                SceneAssetProblem::UnknownAsset { id: *number as u64 }
            }
        }
        AssetRefValue::Text(text) => {
            if let Ok(guid) = text.parse::<AssetGuid>() {
                let _ = assets.asset_info(guid);
                SceneAssetProblem::UnknownGuid { guid }
            } else if let Some(id) = parse_canonical_decimal(text) {
                if id == 0 {
                    SceneAssetProblem::NonPositive { value: 0 }
                } else {
                    SceneAssetProblem::UnknownAsset { id }
                }
            } else {
                SceneAssetProblem::InvalidText { text: text.clone() }
            }
        }
    }
}

/// Returns every resolved reference in `scene` that points at `guid`.
///
/// The scene is scanned with `rules` and every resolved reference whose
/// [`ResolvedSceneAsset::guid`] equals `guid` is returned in scan order
/// (ascending entity id, then component name). Unresolved references are
/// ignored; invalid rules are rejected with [`SceneError::InvalidComponentName`].
pub fn scene_refs_for_guid(
    scene: &Scene,
    rules: &AssetRefRules,
    assets: &LssmjRuntimeAssets,
    guid: AssetGuid,
) -> Result<Vec<ResolvedSceneRef>, SceneError> {
    let mut out = Vec::new();
    for reference in scan_scene_asset_refs(scene, rules)? {
        if let Some(resolved) = resolve_scene_asset_value(&reference.value, assets)
            .ok()
            .flatten()
            && resolved.guid == guid
        {
            out.push(ResolvedSceneRef {
                entity: reference.entity,
                component: reference.component,
                value: reference.value,
                resolved,
            });
        }
    }
    Ok(out)
}
