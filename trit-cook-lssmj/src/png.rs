//! `image.png` importer: strict PNG decoding to a cooked RGBA8 artifact.

use lssmj_assets::ImageAsset;
use trit_cook::{Artifact, CookError, ImportInput, ImportOutput, Importer, MAX_ARTIFACT_BYTES};

use crate::cooked_image::{COOKED_IMAGE_HEADER_LEN, encode_cooked_image};
use crate::ids::{format_id_artifact, parse_setting_id};
use crate::importer_id;

/// Registered name of the PNG importer (`"image.png"`).
pub const PNG_IMPORTER_NAME: &str = "image.png";

/// Behavior version of [`PngImporter`], included in cook cache keys.
pub const PNG_IMPORTER_VERSION: u32 = 1;

/// Label of the cooked RGBA8 image artifact (`"rgba8"`).
pub const PNG_RGBA8_LABEL: &str = "rgba8";

/// Label of the deterministic text metadata artifact (`"meta"`).
pub const PNG_META_LABEL: &str = "meta";

/// Label of the optional numeric texture id artifact (`"texture_id"`).
pub const PNG_TEXTURE_ID_LABEL: &str = "texture_id";

/// Name of the optional settings key that emits a `texture_id` artifact
/// (`"texture_id"`).
pub const PNG_TEXTURE_ID_SETTING: &str = "texture_id";

/// Header line of the PNG metadata artifact (`trit-image-meta 1`).
pub const PNG_META_HEADER: &str = "trit-image-meta 1";

/// Importer that decodes PNG sources into LSSMJ cooked artifacts.
///
/// The source is decoded strictly with [`ImageAsset::from_png`] using the
/// default [`lssmj_assets::ImageLimits`] (4096x4096 pixels, 64 MiB decoded
/// RGBA8). It produces two mandatory artifacts and one optional artifact:
///
/// - [`PNG_RGBA8_LABEL`] (`"rgba8"`): canonical cooked image payload
///   ([`crate::encode_cooked_image`]): 8-byte magic [`crate::COOKED_IMAGE_MAGIC`],
///   little-endian `u32` width, little-endian `u32` height, then tightly
///   packed RGBA8 pixels.
/// - [`PNG_META_LABEL`] (`"meta"`): UTF-8 text with LF line endings and a
///   trailing LF:
///
///   ```text
///   trit-image-meta 1
///   width <u32>
///   height <u32>
///   pixels <u64>
///   bytes <usize>
///   ```
///
///   `pixels` is `width * height` and `bytes` is the byte length of the
///   `rgba8` artifact (`16 + width * height * 4`).
/// - [`PNG_TEXTURE_ID_LABEL`] (`"texture_id"`): emitted only when the optional
///   [`PNG_TEXTURE_ID_SETTING`] (`"texture_id"`) setting is present. Its bytes
///   are the canonical decimal id followed by a single LF (for example `3\n`),
///   linking the cooked image to a numeric LSSMJ texture id.
///
/// # Settings
///
/// - `texture_id` ([`PNG_TEXTURE_ID_SETTING`]): optional. The value must be a
///   canonical positive decimal `u64`: ASCII digits only, no sign, no leading
///   zeros, no surrounding whitespace, value greater than zero. Any other
///   value is rejected with [`CookError::Importer`] and a message containing
///   `texture_id`.
/// - Every other settings key is accepted and ignored (the legacy behavior of
///   this importer); only `texture_id` changes the output.
///
/// Empty, truncated, corrupt or oversized PNG data is rejected with
/// [`CookError::Importer`] (`asset: input.guid`, `importer: "image.png"`,
/// message prefixed `PNG` and containing the original LSSMJ error text).
/// Settings are validated before the source is decoded.
#[derive(Clone, Copy, Debug, Default)]
pub struct PngImporter;

impl PngImporter {
    /// Creates a PNG importer.
    pub fn new() -> Self {
        Self
    }
}

impl Importer for PngImporter {
    fn name(&self) -> &str {
        PNG_IMPORTER_NAME
    }

    fn version(&self) -> u32 {
        PNG_IMPORTER_VERSION
    }

    fn import(&self, input: &ImportInput<'_>) -> Result<ImportOutput, CookError> {
        let texture_id = parse_texture_id_setting(input)?;
        let image = ImageAsset::from_png(input.source)
            .map_err(|error| png_error(input, format!("PNG decode failed: {error}")))?;

        let payload_len = (COOKED_IMAGE_HEADER_LEN as u64).saturating_add(image.byte_len() as u64);
        if payload_len > MAX_ARTIFACT_BYTES as u64 {
            return Err(png_error(
                input,
                format!(
                    "PNG cooked rgba8 artifact would be {payload_len} bytes (limit {MAX_ARTIFACT_BYTES})"
                ),
            ));
        }

        let encoded =
            encode_cooked_image(image.width, image.height, &image.rgba8).map_err(|message| {
                png_error(
                    input,
                    format!("PNG cooked payload encoding failed: {message}"),
                )
            })?;
        let meta = image_meta_text(
            image.width,
            image.height,
            image.pixel_count(),
            encoded.len(),
        );
        let mut artifacts = vec![
            Artifact {
                label: PNG_RGBA8_LABEL.to_string(),
                bytes: encoded,
            },
            Artifact {
                label: PNG_META_LABEL.to_string(),
                bytes: meta.into_bytes(),
            },
        ];
        if let Some(id) = texture_id {
            artifacts.push(Artifact {
                label: PNG_TEXTURE_ID_LABEL.to_string(),
                bytes: format_id_artifact(id),
            });
        }
        Ok(ImportOutput { artifacts })
    }
}

/// Reads and validates the optional `texture_id` setting.
///
/// Missing key yields `Ok(None)`; every other settings key is ignored.
fn parse_texture_id_setting(input: &ImportInput<'_>) -> Result<Option<u64>, CookError> {
    match input.settings.get(PNG_TEXTURE_ID_SETTING) {
        None => Ok(None),
        Some(value) => parse_setting_id(PNG_TEXTURE_ID_SETTING, value)
            .map(Some)
            .map_err(|message| png_error(input, format!("PNG setting rejected: {message}"))),
    }
}

/// Renders the deterministic PNG metadata text.
fn image_meta_text(width: u32, height: u32, pixels: u64, bytes: usize) -> String {
    format!("{PNG_META_HEADER}\nwidth {width}\nheight {height}\npixels {pixels}\nbytes {bytes}\n")
}

/// Builds a [`CookError::Importer`] attributed to this importer and asset.
fn png_error(input: &ImportInput<'_>, message: String) -> CookError {
    CookError::Importer {
        asset: input.guid,
        importer: importer_id(PNG_IMPORTER_NAME),
        message,
    }
}
