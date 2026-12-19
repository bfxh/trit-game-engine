//! Self-describing cooked RGBA8 image payload (`TRITIMG1`).
//!
//! Layout (all integers little-endian):
//!
//! | Offset | Size | Field |
//! | --- | --- | --- |
//! | 0 | 8 | magic [`COOKED_IMAGE_MAGIC`] (`b"TRITIMG1"`) |
//! | 8 | 4 | `width` (`u32`) |
//! | 12 | 4 | `height` (`u32`) |
//! | 16 | `width * height * 4` | tightly packed row-major RGBA8 pixels |
//!
//! The magic is exactly the 8 ASCII bytes `TRITIMG1` (no trailing NUL: the
//! `b"TRITIMG1\0"` literal would be 9 bytes and cannot fit the 8-byte magic
//! field). The encoding is canonical: exactly one byte sequence is valid for a
//! given image, so equal images always produce equal payloads. This format is
//! the stable contract between the `rgba8` artifact produced by the PNG
//! importer and LSSMJ runtime loaders; [`decode_cooked_image`] validates it
//! strictly.

use std::fmt;

/// Magic bytes at the start of every cooked RGBA8 image payload: the 8 ASCII
/// bytes `TRITIMG1`.
pub const COOKED_IMAGE_MAGIC: &[u8; 8] = b"TRITIMG1";

/// Length in bytes of the fixed header preceding the pixel data
/// (8-byte magic + `u32` width + `u32` height).
pub const COOKED_IMAGE_HEADER_LEN: usize = 16;

/// A decoded cooked RGBA8 image payload.
///
/// `Debug` prints only the dimensions and payload length, never the pixels.
#[derive(Clone, PartialEq, Eq)]
pub struct CookedImage {
    /// Pixel width (always non-zero).
    pub width: u32,
    /// Pixel height (always non-zero).
    pub height: u32,
    /// Tightly packed row-major RGBA8 pixels, exactly `width * height * 4`
    /// bytes long.
    pub rgba8: Vec<u8>,
}

impl fmt::Debug for CookedImage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CookedImage")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("bytes", &self.rgba8.len())
            .finish()
    }
}

/// Encodes an RGBA8 image into the canonical cooked payload format.
///
/// The result is `COOKED_IMAGE_MAGIC` followed by `width` and `height` as
/// little-endian `u32` values and then `rgba8` verbatim
/// (`16 + width * height * 4` bytes in total).
///
/// # Errors
///
/// Returns plain descriptive text when `width` or `height` is zero, when
/// `width * height * 4` overflows, or when `rgba8.len()` is not exactly
/// `width * height * 4`.
pub fn encode_cooked_image(width: u32, height: u32, rgba8: &[u8]) -> Result<Vec<u8>, String> {
    if width == 0 || height == 0 {
        return Err(format!(
            "cooked image dimensions {width}x{height} must be non-zero"
        ));
    }
    let expected = expected_rgba_len(width, height)?;
    if rgba8.len() != expected {
        return Err(format!(
            "cooked image rgba8 length {} does not match {expected} for {width}x{height}",
            rgba8.len()
        ));
    }
    let mut out = Vec::with_capacity(COOKED_IMAGE_HEADER_LEN + expected);
    out.extend_from_slice(COOKED_IMAGE_MAGIC);
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.extend_from_slice(rgba8);
    Ok(out)
}

/// Decodes and strictly validates a cooked RGBA8 image payload produced by
/// [`encode_cooked_image`].
///
/// The input must be at least [`COOKED_IMAGE_HEADER_LEN`] bytes, start with
/// [`COOKED_IMAGE_MAGIC`], declare non-zero `width` and `height`, and contain
/// exactly `width * height * 4` payload bytes with no trailing data.
///
/// # Errors
///
/// Returns plain deterministic text describing the first violated rule.
pub fn decode_cooked_image(bytes: &[u8]) -> Result<CookedImage, String> {
    if bytes.len() < COOKED_IMAGE_HEADER_LEN {
        return Err(format!(
            "cooked image is {} bytes, shorter than the {COOKED_IMAGE_HEADER_LEN}-byte header",
            bytes.len()
        ));
    }
    if &bytes[..8] != COOKED_IMAGE_MAGIC {
        return Err("cooked image has an invalid magic (expected TRITIMG1)".to_string());
    }
    let width = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    let height = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
    if width == 0 || height == 0 {
        return Err(format!(
            "cooked image dimensions {width}x{height} must be non-zero"
        ));
    }
    let expected = expected_rgba_len(width, height)?;
    let payload = &bytes[COOKED_IMAGE_HEADER_LEN..];
    if payload.len() != expected {
        return Err(format!(
            "cooked image payload is {} bytes, expected {expected} for {width}x{height}",
            payload.len()
        ));
    }
    Ok(CookedImage {
        width,
        height,
        rgba8: payload.to_vec(),
    })
}

/// Computes `width * height * 4` without overflow.
fn expected_rgba_len(width: u32, height: u32) -> Result<usize, String> {
    let pixels = u64::from(width) * u64::from(height);
    let bytes = pixels.checked_mul(4).ok_or_else(|| {
        format!("cooked image dimensions {width}x{height} overflow the RGBA8 byte count")
    })?;
    usize::try_from(bytes)
        .map_err(|_| format!("cooked image dimensions {width}x{height} exceed addressable memory"))
}
