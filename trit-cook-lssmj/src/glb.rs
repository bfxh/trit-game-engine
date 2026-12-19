//! `model.glb` importer: strict binary glTF 2.0 (GLB) validation and metadata.

use lssmj_assets::ModelAsset;
use trit_cook::{Artifact, CookError, ImportInput, ImportOutput, Importer, MAX_ARTIFACT_BYTES};

use crate::ids::{format_id_artifact, parse_setting_id};
use crate::importer_id;

/// Registered name of the GLB importer (`"model.glb"`).
pub const GLB_IMPORTER_NAME: &str = "model.glb";

/// Behavior version of [`GlbImporter`], included in cook cache keys.
pub const GLB_IMPORTER_VERSION: u32 = 1;

/// Label of the validated source GLB artifact (`"glb"`).
pub const GLB_SOURCE_LABEL: &str = "glb";

/// Label of the deterministic text metadata artifact (`"meta"`).
pub const GLB_META_LABEL: &str = "meta";

/// Label of the optional numeric model id artifact (`"model_id"`).
pub const GLB_MODEL_ID_LABEL: &str = "model_id";

/// Header line of the GLB metadata artifact (`trit-model-meta 1`).
pub const GLB_META_HEADER: &str = "trit-model-meta 1";

/// Name of the `format` settings key recognized by [`GlbImporter`] (`"format"`).
pub const GLB_FORMAT_SETTING: &str = "format";

/// The only accepted value of the `format` setting (exact lowercase `"glb"`).
pub const GLB_FORMAT_GLB: &str = "glb";

/// Name of the optional settings key that emits a `model_id` artifact
/// (`"model_id"`).
pub const GLB_MODEL_ID_SETTING: &str = "model_id";

/// Importer that validates binary glTF 2.0 (GLB) sources for LSSMJ.
///
/// The source is parsed strictly with [`ModelAsset::from_glb`] using the
/// default [`lssmj_assets::ModelLimits`]. Only binary GLB 2.0 is accepted;
/// `.gltf` JSON sources with external buffers are not supported.
///
/// # Settings
///
/// - `format` ([`GLB_FORMAT_SETTING`]): optional; when present the value must
///   be exactly the lowercase string `glb` ([`GLB_FORMAT_GLB`]). Any other
///   value (including `GLTF`, `GLB` or `gltf`) is rejected.
/// - `model_id` ([`GLB_MODEL_ID_SETTING`]): optional. When present the value
///   must be a canonical positive decimal `u64`: ASCII digits only, no sign,
///   no leading zeros, no surrounding whitespace, value greater than zero.
///   Invalid values are rejected with a message containing `model_id`.
/// - Every other settings key is rejected as well, so a misspelled key cannot
///   silently disable validation. Settings are visited in sorted key order,
///   so the reported error is deterministic.
///
/// # Artifacts
///
/// - [`GLB_SOURCE_LABEL`] (`"glb"`): the validated source bytes, unchanged
///   (no re-encoding), ready for LSSMJ to load directly.
/// - [`GLB_META_LABEL`] (`"meta"`): UTF-8 text with LF line endings and a
///   trailing LF:
///
///   ```text
///   trit-model-meta 1
///   vertices <n>
///   indices <n>
///   triangles <n>
///   skinned <true|false>
///   joints <n>
///   clips <n>
///   animation_us <u64>
///   ```
///
///   `vertices` is the rest-pose vertex count ([`ModelAsset::vertices`] /
///   [`ModelAsset::rest_vertices`]), `indices` is [`ModelAsset::indices`]
///   length, `triangles` is `indices / 3` (LSSMJ guarantees the index count is
///   a multiple of 3), `skinned` is [`ModelAsset::is_skinned`], `joints` is
///   [`ModelAsset::skin_joint_count`], `clips` is [`ModelAsset::clip_count`]
///   and `animation_us` is the clip-0 duration
///   ([`ModelAsset::animation_seconds`]) in whole microseconds:
///   `(seconds * 1_000_000).round()`, with non-finite or non-positive
///   durations mapped to `0`.
/// - [`GLB_MODEL_ID_LABEL`] (`"model_id"`): emitted only when the optional
///   `model_id` setting is present. Its bytes are the canonical decimal id
///   followed by a single LF (for example `1\n`), linking the cooked model to
///   a numeric LSSMJ model id.
///
/// Empty, truncated, corrupt or unsupported GLB data is rejected with
/// [`CookError::Importer`] (`asset: input.guid`, `importer: "model.glb"`,
/// message prefixed `GLB` and containing the original LSSMJ error text).
/// Artifact order is fixed: `glb`, then `meta`, then `model_id` when present.
#[derive(Clone, Copy, Debug, Default)]
pub struct GlbImporter;

impl GlbImporter {
    /// Creates a GLB importer.
    pub fn new() -> Self {
        Self
    }
}

impl Importer for GlbImporter {
    fn name(&self) -> &str {
        GLB_IMPORTER_NAME
    }

    fn version(&self) -> u32 {
        GLB_IMPORTER_VERSION
    }

    fn import(&self, input: &ImportInput<'_>) -> Result<ImportOutput, CookError> {
        let model_id = parse_settings(input)?;
        if input.source.is_empty() {
            return Err(glb_error(input, "GLB input is empty".to_string()));
        }
        let model = ModelAsset::from_glb(input.source)
            .map_err(|error| glb_error(input, format!("GLB parse failed: {error}")))?;
        if input.source.len() > MAX_ARTIFACT_BYTES {
            return Err(glb_error(
                input,
                format!(
                    "GLB source artifact is {} bytes (limit {MAX_ARTIFACT_BYTES})",
                    input.source.len()
                ),
            ));
        }
        let summary = ModelSummary::from_model(&model);
        let meta = summary.to_meta_text();
        let mut artifacts = vec![
            Artifact {
                label: GLB_SOURCE_LABEL.to_string(),
                bytes: input.source.to_vec(),
            },
            Artifact {
                label: GLB_META_LABEL.to_string(),
                bytes: meta.into_bytes(),
            },
        ];
        if let Some(id) = model_id {
            artifacts.push(Artifact {
                label: GLB_MODEL_ID_LABEL.to_string(),
                bytes: format_id_artifact(id),
            });
        }
        Ok(ImportOutput { artifacts })
    }
}

/// Counts and durations rendered into the model metadata artifact.
struct ModelSummary {
    vertices: usize,
    indices: usize,
    triangles: usize,
    skinned: bool,
    joints: usize,
    clips: usize,
    animation_us: u64,
}

impl ModelSummary {
    fn from_model(model: &ModelAsset) -> Self {
        let vertices = model.vertices().len();
        let indices = model.indices().len();
        Self {
            vertices,
            indices,
            // `ModelAsset::indices` is always a multiple of 3 (LSSMJ invariant).
            triangles: indices / 3,
            skinned: model.is_skinned(),
            joints: model.skin_joint_count(),
            clips: model.clip_count(),
            animation_us: animation_micros(model.animation_seconds()),
        }
    }

    fn to_meta_text(&self) -> String {
        let Self {
            vertices,
            indices,
            triangles,
            skinned,
            joints,
            clips,
            animation_us,
        } = self;
        format!(
            "{GLB_META_HEADER}\nvertices {vertices}\nindices {indices}\ntriangles {triangles}\nskinned {skinned}\njoints {joints}\nclips {clips}\nanimation_us {animation_us}\n"
        )
    }
}

/// Validates the importer settings map and returns the optional `model_id`.
///
/// Only `format = glb` (exact, lowercase) and `model_id = <canonical positive
/// decimal u64>` are accepted; unknown keys and other values are rejected in
/// ascending key order. `model_id` value errors mention `model_id`.
fn parse_settings(input: &ImportInput<'_>) -> Result<Option<u64>, CookError> {
    let mut model_id = None;
    for (key, value) in input.settings {
        if key == GLB_FORMAT_SETTING {
            if value != GLB_FORMAT_GLB {
                return Err(glb_error(
                    input,
                    format!(
                        "unsupported GLB format {value:?}: only exact lowercase {GLB_FORMAT_GLB:?} (binary GLB) is supported; .gltf external-buffer sources are out of scope"
                    ),
                ));
            }
        } else if key == GLB_MODEL_ID_SETTING {
            let id = parse_setting_id(GLB_MODEL_ID_SETTING, value)
                .map_err(|message| glb_error(input, format!("GLB setting rejected: {message}")))?;
            model_id = Some(id);
        } else {
            return Err(glb_error(
                input,
                format!(
                    "unsupported GLB setting {key:?}: only {GLB_FORMAT_SETTING:?} and {GLB_MODEL_ID_SETTING:?} are recognized"
                ),
            ));
        }
    }
    Ok(model_id)
}

/// Converts a clip duration in seconds into whole microseconds.
///
/// Non-finite and non-positive values map to `0`. Finite positive values are
/// multiplied by 1,000,000, rounded half away from zero and saturated at
/// `u64::MAX`.
fn animation_micros(seconds: f32) -> u64 {
    if !seconds.is_finite() || seconds <= 0.0 {
        return 0;
    }
    let micros = (f64::from(seconds) * 1_000_000.0).round();
    if micros >= u64::MAX as f64 {
        u64::MAX
    } else {
        micros as u64
    }
}

/// Builds a [`CookError::Importer`] attributed to this importer and asset.
fn glb_error(input: &ImportInput<'_>, message: String) -> CookError {
    CookError::Importer {
        asset: input.guid,
        importer: importer_id(GLB_IMPORTER_NAME),
        message,
    }
}

#[cfg(test)]
mod tests {
    use super::animation_micros;

    #[test]
    fn animation_micros_maps_invalid_durations_to_zero() {
        assert_eq!(animation_micros(f32::NAN), 0);
        assert_eq!(animation_micros(f32::INFINITY), 0);
        assert_eq!(animation_micros(f32::NEG_INFINITY), 0);
        assert_eq!(animation_micros(-1.5), 0);
        assert_eq!(animation_micros(-0.0), 0);
        assert_eq!(animation_micros(0.0), 0);
    }

    #[test]
    fn animation_micros_rounds_and_saturates() {
        assert_eq!(animation_micros(0.25), 250_000);
        assert_eq!(animation_micros(1.0 / 3.0), 333_333);
        assert_eq!(animation_micros(2.0), 2_000_000);
        assert_eq!(animation_micros(f32::MAX), u64::MAX);
    }
}
