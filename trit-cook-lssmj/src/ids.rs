//! Canonical positive decimal `u64` ids shared by importers and the loader.
//!
//! Numeric texture/model/material ids in this crate are always canonical
//! unsigned decimal `u64` values greater than zero: ASCII digits only, no sign,
//! no whitespace and no leading zeros (`"0"`, `"01"`, `"-1"`, `" 3"`, `"abc"`
//! are all rejected). Importer settings carry the bare canonical decimal
//! (`"3"`); the emitted id artifacts append a single trailing LF (`"3\n"`).

/// Maximum byte length of the raw artifact text included in diagnostics.
const MAX_DESCRIBED_BYTES: usize = 96;

/// Parses a canonical positive decimal `u64` from an importer setting value.
///
/// The error text names `setting` so callers can surface a message that always
/// mentions the offending setting key.
pub(crate) fn parse_setting_id(setting: &str, value: &str) -> Result<u64, String> {
    parse_canonical_positive(value)
        .map_err(|reason| format!("setting {setting:?} value {value:?} is invalid: {reason}"))
}

/// Formats an id artifact payload: canonical decimal followed by one LF.
pub(crate) fn format_id_artifact(id: u64) -> Vec<u8> {
    format!("{id}\n").into_bytes()
}

/// Parses an id artifact payload: canonical positive decimal `u64` with an
/// optional single trailing LF.
pub(crate) fn parse_id_artifact(bytes: &[u8]) -> Result<u64, String> {
    let body = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    let text = std::str::from_utf8(body).map_err(|_| "artifact is not valid UTF-8".to_string())?;
    parse_canonical_positive(text)
}

/// Renders raw artifact bytes as bounded lossy UTF-8 for error values.
pub(crate) fn describe_artifact_value(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut end = text.len().min(MAX_DESCRIBED_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    if end < text.len() {
        format!("{}...", &text[..end])
    } else {
        text.into_owned()
    }
}

/// Parses a canonical positive decimal `u64`: ASCII digits only, no leading
/// zeros, value greater than zero and fitting in `u64`.
fn parse_canonical_positive(text: &str) -> Result<u64, String> {
    if text.is_empty() {
        return Err("value is empty".to_string());
    }
    if !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err("expected ASCII decimal digits without sign, spaces or newlines".to_string());
    }
    if text.len() > 1 && text.starts_with('0') {
        return Err("leading zeros are not allowed".to_string());
    }
    let value: u64 = text
        .parse()
        .map_err(|_| "value does not fit in a u64".to_string())?;
    if value == 0 {
        return Err("value must be greater than zero".to_string());
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_values_are_accepted() {
        assert_eq!(parse_setting_id("texture_id", "1"), Ok(1));
        assert_eq!(parse_setting_id("texture_id", "42"), Ok(42));
        assert_eq!(
            parse_setting_id("texture_id", "18446744073709551615"),
            Ok(u64::MAX)
        );
        assert_eq!(parse_id_artifact(b"3\n"), Ok(3));
        assert_eq!(parse_id_artifact(b"3"), Ok(3));
        assert_eq!(format_id_artifact(3), b"3\n");
        assert_eq!(format_id_artifact(u64::MAX), b"18446744073709551615\n");
    }

    #[test]
    fn non_canonical_values_are_rejected() {
        for bad in [
            "",
            "0",
            "00",
            "01",
            "-1",
            "+1",
            "abc",
            " 3",
            "3 ",
            "3\n",
            "1.0",
            "18446744073709551616",
        ] {
            let error = parse_setting_id("texture_id", bad)
                .expect_err("non-canonical setting must be rejected");
            assert!(error.contains("texture_id"), "value {bad:?}: {error}");
        }
        for bad in [
            &b""[..],
            b"0",
            b"0\n",
            b"00\n",
            b"01\n",
            b"-1\n",
            b"+1\n",
            b"abc\n",
            b" 3\n",
            b"3 \n",
            b"3\n\n",
            b"3\r\n",
            b"1.0\n",
            b"18446744073709551616\n",
            b"\xff\n",
        ] {
            let error = parse_id_artifact(bad).expect_err("non-canonical artifact is rejected");
            assert!(!error.is_empty(), "artifact {bad:?} needs a reason");
        }
    }
}
