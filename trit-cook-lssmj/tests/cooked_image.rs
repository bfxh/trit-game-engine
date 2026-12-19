//! Tests for the cooked RGBA8 image payload format.

use trit_cook_lssmj::{
    COOKED_IMAGE_HEADER_LEN, COOKED_IMAGE_MAGIC, CookedImage, decode_cooked_image,
    encode_cooked_image,
};

#[test]
fn cooked_image_roundtrip_uses_documented_layout() {
    let pixels: Vec<u8> = (0..24u8).map(|value| value.wrapping_mul(11)).collect();
    let encoded = encode_cooked_image(2, 3, &pixels).expect("encode 2x3");
    assert_eq!(COOKED_IMAGE_HEADER_LEN, 16);
    assert_eq!(COOKED_IMAGE_MAGIC, b"TRITIMG1");
    assert_eq!(encoded.len(), COOKED_IMAGE_HEADER_LEN + 2 * 3 * 4);
    assert_eq!(&encoded[..8], b"TRITIMG1");
    assert_eq!(&encoded[8..12], &2u32.to_le_bytes());
    assert_eq!(&encoded[12..16], &3u32.to_le_bytes());
    assert_eq!(&encoded[16..], &pixels[..]);

    let decoded = decode_cooked_image(&encoded).expect("decode");
    assert_eq!(
        decoded,
        CookedImage {
            width: 2,
            height: 3,
            rgba8: pixels.clone(),
        }
    );
    assert_eq!(decoded.width, 2);
    assert_eq!(decoded.height, 3);
    assert_eq!(decoded.rgba8, pixels);
    assert_eq!(
        encode_cooked_image(2, 3, &decoded.rgba8).expect("re-encode"),
        encoded
    );

    let single = encode_cooked_image(1, 1, &[7, 8, 9, 10]).expect("encode 1x1");
    assert_eq!(single.len(), 20);
    let single_decoded = decode_cooked_image(&single).expect("decode 1x1");
    assert_eq!((single_decoded.width, single_decoded.height), (1, 1));
    assert_eq!(single_decoded.rgba8, vec![7, 8, 9, 10]);

    // Different dimensions or pixels produce different payloads.
    let zeros = encode_cooked_image(2, 3, &[0u8; 24]).expect("encode zeros");
    assert_ne!(encoded, zeros);
    let transposed = encode_cooked_image(3, 2, &pixels).expect("encode 3x2");
    assert_eq!(&transposed[8..12], &3u32.to_le_bytes());
    assert_eq!(&transposed[12..16], &2u32.to_le_bytes());
    assert_ne!(encoded, transposed);
}

#[test]
fn cooked_image_rejects_invalid_dimensions_lengths_and_headers() {
    // Encoder rejections.
    let zero_width = encode_cooked_image(0, 1, &[]).expect_err("zero width");
    assert!(zero_width.contains("non-zero"), "message: {zero_width}");
    let zero_height = encode_cooked_image(1, 0, &[]).expect_err("zero height");
    assert!(zero_height.contains("non-zero"), "message: {zero_height}");
    let mismatch = encode_cooked_image(2, 2, &[0u8; 15]).expect_err("short buffer");
    assert!(mismatch.contains("does not match"), "message: {mismatch}");
    let overflow = encode_cooked_image(u32::MAX, u32::MAX, &[]).expect_err("overflow");
    assert!(overflow.contains("overflow"), "message: {overflow}");

    // Decoder rejections.
    assert!(
        decode_cooked_image(&[])
            .expect_err("empty")
            .contains("shorter")
    );
    assert!(
        decode_cooked_image(&[0u8; COOKED_IMAGE_HEADER_LEN - 1])
            .expect_err("short header")
            .contains("shorter")
    );

    let valid = encode_cooked_image(2, 2, &[1u8; 16]).expect("encode 2x2");

    let mut bad_magic = valid.clone();
    bad_magic[0] = b'X';
    assert!(
        decode_cooked_image(&bad_magic)
            .expect_err("bad magic")
            .contains("magic")
    );

    let mut zero_width = valid.clone();
    zero_width[8..12].copy_from_slice(&0u32.to_le_bytes());
    assert!(
        decode_cooked_image(&zero_width)
            .expect_err("zero width")
            .contains("non-zero")
    );

    let mut zero_height = valid.clone();
    zero_height[12..16].copy_from_slice(&0u32.to_le_bytes());
    assert!(
        decode_cooked_image(&zero_height)
            .expect_err("zero height")
            .contains("non-zero")
    );

    let truncated = &valid[..valid.len() - 1];
    let truncated_error = decode_cooked_image(truncated).expect_err("truncated payload");
    assert!(
        truncated_error.contains("expected 16"),
        "message: {truncated_error}"
    );

    let mut trailing = valid.clone();
    trailing.push(0xaa);
    let trailing_error = decode_cooked_image(&trailing).expect_err("trailing byte");
    assert!(
        trailing_error.contains("expected 16"),
        "message: {trailing_error}"
    );

    let mut wrong_size = valid.clone();
    wrong_size[8..12].copy_from_slice(&4u32.to_le_bytes());
    let wrong_size_error = decode_cooked_image(&wrong_size).expect_err("size mismatch");
    assert!(
        wrong_size_error.contains("expected 32"),
        "message: {wrong_size_error}"
    );

    let mut overflow = Vec::new();
    overflow.extend_from_slice(COOKED_IMAGE_MAGIC);
    overflow.extend_from_slice(&u32::MAX.to_le_bytes());
    overflow.extend_from_slice(&u32::MAX.to_le_bytes());
    let overflow_error = decode_cooked_image(&overflow).expect_err("overflow dimensions");
    assert!(
        overflow_error.contains("overflow"),
        "message: {overflow_error}"
    );
}
