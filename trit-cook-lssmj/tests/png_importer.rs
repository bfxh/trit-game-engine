//! Tests for the `image.png` importer.

mod common;

use std::collections::BTreeMap;

use lssmj_assets::ImageAsset;
use trit_cook::{Importer, ImporterId};
use trit_cook_lssmj::{
    COOKED_IMAGE_HEADER_LEN, PNG_IMPORTER_NAME, PNG_IMPORTER_VERSION, PNG_META_HEADER,
    PNG_META_LABEL, PNG_RGBA8_LABEL, PNG_TEXTURE_ID_LABEL, PNG_TEXTURE_ID_SETTING, PngImporter,
    decode_cooked_image,
};

use common::{
    artifact, assert_importer_error, expected_png_meta, import_default, import_with, labels,
    meta_fields, read_fixture, settings, test_guid,
};

#[test]
fn png_importer_identity_matches_contract() {
    let importer = PngImporter::new();
    assert_eq!(importer.name(), "image.png");
    assert_eq!(importer.name(), PNG_IMPORTER_NAME);
    assert_eq!(importer.version(), 1);
    assert_eq!(importer.version(), PNG_IMPORTER_VERSION);
    assert_eq!(PNG_RGBA8_LABEL, "rgba8");
    assert_eq!(PNG_META_LABEL, "meta");
    assert_eq!(PNG_META_HEADER, "trit-image-meta 1");
    assert_eq!(
        ImporterId::new(PNG_IMPORTER_NAME)
            .expect("valid importer id")
            .as_str(),
        "image.png"
    );
}

#[test]
fn white_png_imports_to_cooked_rgba8_and_meta() {
    let source = read_fixture("textures/white.png");
    let direct = ImageAsset::from_png(&source).expect("fixture decodes with lssmj-assets");
    assert_eq!((direct.width, direct.height), (8, 8));

    let output = import_default(&PngImporter::new(), &source).expect("png import succeeds");
    assert_eq!(output.artifacts.len(), 2);
    assert_eq!(labels(&output), vec!["meta", "rgba8"]);

    let rgba = artifact(&output, "rgba8");
    let meta = artifact(&output, "meta");
    let cooked = decode_cooked_image(rgba).expect("cooked payload decodes");
    assert_eq!((cooked.width, cooked.height), (8, 8));
    assert_eq!(cooked.rgba8, direct.rgba8);
    assert_eq!(cooked.rgba8.len(), 8 * 8 * 4);
    assert_eq!(rgba.len(), COOKED_IMAGE_HEADER_LEN + 8 * 8 * 4);
    assert_eq!(&cooked.rgba8[..4], &[255, 255, 255, 255]);
    assert!(cooked.rgba8.iter().all(|&byte| byte == 255));

    let meta_text = std::str::from_utf8(meta).expect("meta is UTF-8");
    assert_eq!(meta_text, expected_png_meta(8, 8, rgba.len()));
    let (header, fields) = meta_fields(meta);
    assert_eq!(header, PNG_META_HEADER);
    assert_eq!(fields["width"], "8");
    assert_eq!(fields["height"], "8");
    assert_eq!(fields["pixels"], "64");
    assert_eq!(fields["bytes"], rgba.len().to_string());
}

#[test]
fn floor_png_imports_and_differs_from_white() {
    let white = read_fixture("textures/white.png");
    let floor = read_fixture("textures/floor.png");
    let direct = ImageAsset::from_png(&floor).expect("floor fixture decodes");
    assert_eq!((direct.width, direct.height), (128, 128));
    assert_eq!(&direct.rgba8[..4], &[55, 99, 123, 255]);

    let importer = PngImporter::new();
    let floor_output = import_default(&importer, &floor).expect("floor import succeeds");
    let white_output = import_default(&importer, &white).expect("white import succeeds");

    let floor_rgba = artifact(&floor_output, "rgba8");
    let cooked = decode_cooked_image(floor_rgba).expect("cooked floor payload decodes");
    assert_eq!((cooked.width, cooked.height), (128, 128));
    assert_eq!(cooked.rgba8, direct.rgba8);
    assert_eq!(cooked.rgba8.len(), 128 * 128 * 4);
    assert_eq!(
        std::str::from_utf8(artifact(&floor_output, "meta")).expect("meta is UTF-8"),
        expected_png_meta(128, 128, floor_rgba.len())
    );

    // Different dimensions and pixels produce different artifacts.
    assert_ne!(
        artifact(&floor_output, "rgba8"),
        artifact(&white_output, "rgba8")
    );
    assert_ne!(
        artifact(&floor_output, "meta"),
        artifact(&white_output, "meta")
    );
}

#[test]
fn png_import_is_deterministic_and_independent_of_guid_and_path() {
    let source = read_fixture("textures/floor.png");
    let importer = PngImporter::new();
    let empty = BTreeMap::new();

    let first =
        import_with(&importer, test_guid(1), "a/floor.png", &empty, &source).expect("first import");
    let second = import_with(&importer, test_guid(1), "a/floor.png", &empty, &source)
        .expect("second import");
    let moved = import_with(
        &importer,
        test_guid(9),
        "elsewhere/renamed.png",
        &empty,
        &source,
    )
    .expect("renamed import");
    assert_eq!(first, second);
    assert_eq!(first, moved);

    // The PNG importer defines no settings; an unrelated settings map is ignored.
    let with_settings = import_with(
        &importer,
        test_guid(3),
        "a/floor.png",
        &settings(&[("anything", "value")]),
        &source,
    )
    .expect("import with settings");
    assert_eq!(first, with_settings);
}

#[test]
fn empty_corrupt_and_truncated_png_are_importer_errors() {
    let white = read_fixture("textures/white.png");
    let importer = PngImporter::new();
    let guid = test_guid(7);
    let empty = BTreeMap::new();

    let mut bad_header_crc = white.clone();
    bad_header_crc[20] ^= 0xff; // inside IHDR -> CRC mismatch
    let mut bad_payload = white.clone();
    bad_payload[45] ^= 0x5a; // inside the IDAT compressed stream
    let mut bad_idat_crc = white.clone();
    bad_idat_crc[56] ^= 0xff; // inside the IDAT CRC
    let cases: [(&str, Vec<u8>); 5] = [
        ("empty", Vec::new()),
        ("garbage", b"this is definitely not a png file".to_vec()),
        ("truncated", white[..white.len() / 2].to_vec()),
        ("bad IHDR CRC", bad_header_crc),
        ("corrupt IDAT", bad_payload),
    ];
    let mut all_cases = cases.to_vec();
    all_cases.push(("bad IDAT CRC", bad_idat_crc));

    for (name, bytes) in &all_cases {
        let direct = ImageAsset::from_png(bytes).expect_err("lssmj must reject the input");
        let direct_text = direct.to_string();
        let path = format!("textures/{name}.png");
        let message = assert_importer_error(
            import_with(&importer, guid, &path, &empty, bytes),
            guid,
            PNG_IMPORTER_NAME,
        );
        assert!(message.contains("PNG"), "{name}: message: {message}");
        assert!(
            message.contains(&direct_text),
            "{name}: message {message:?} must contain the LSSMJ error {direct_text:?}"
        );
    }
}

#[test]
fn png_texture_id_setting_emits_canonical_id_artifact() {
    assert_eq!(PNG_TEXTURE_ID_LABEL, "texture_id");
    assert_eq!(PNG_TEXTURE_ID_SETTING, "texture_id");
    let source = read_fixture("textures/floor.png");
    let importer = PngImporter::new();
    let default = import_default(&importer, &source).expect("default import");

    let tagged = import_with(
        &importer,
        test_guid(1),
        "textures/floor.png",
        &settings(&[("texture_id", "3")]),
        &source,
    )
    .expect("texture_id=3 import");
    assert_eq!(tagged.artifacts.len(), 3);
    assert_eq!(labels(&tagged), vec!["meta", "rgba8", "texture_id"]);
    let order: Vec<&str> = tagged
        .artifacts
        .iter()
        .map(|artifact| artifact.label.as_str())
        .collect();
    assert_eq!(order, vec!["rgba8", "meta", "texture_id"]);
    assert_eq!(artifact(&tagged, "texture_id"), b"3\n");
    assert_eq!(artifact(&tagged, "rgba8"), artifact(&default, "rgba8"));
    assert_eq!(artifact(&tagged, "meta"), artifact(&default, "meta"));

    // The maximum u64 is accepted; other settings keys remain ignored.
    let max = import_with(
        &importer,
        test_guid(2),
        "textures/floor.png",
        &settings(&[
            ("texture_id", "18446744073709551615"),
            ("anything", "value"),
        ]),
        &source,
    )
    .expect("max texture_id import");
    assert_eq!(labels(&max), vec!["meta", "rgba8", "texture_id"]);
    assert_eq!(artifact(&max, "texture_id"), b"18446744073709551615\n");
    assert_eq!(artifact(&max, "rgba8"), artifact(&default, "rgba8"));

    // Without `texture_id`, arbitrary settings do not change the outputs.
    let ignored = import_with(
        &importer,
        test_guid(3),
        "textures/floor.png",
        &settings(&[("anything", "value")]),
        &source,
    )
    .expect("ignored setting import");
    assert_eq!(ignored, default);
}

#[test]
fn png_texture_id_setting_rejects_non_canonical_values() {
    let source = read_fixture("textures/white.png");
    let importer = PngImporter::new();
    let guid = test_guid(8);
    for value in [
        "0",
        "-1",
        "+1",
        "abc",
        "01",
        "00",
        " 3",
        "3 ",
        "",
        "3\n",
        "1.0",
        "18446744073709551616",
    ] {
        let message = assert_importer_error(
            import_with(
                &importer,
                guid,
                "textures/white.png",
                &settings(&[("texture_id", value)]),
                &source,
            ),
            guid,
            PNG_IMPORTER_NAME,
        );
        assert!(message.contains("PNG"), "texture_id={value:?}: {message}");
        assert!(
            message.contains("texture_id"),
            "texture_id={value:?}: {message}"
        );
    }

    // Settings are validated before the PNG source is decoded.
    let message = assert_importer_error(
        import_with(
            &importer,
            guid,
            "textures/bad.png",
            &settings(&[("texture_id", "0")]),
            b"not a png",
        ),
        guid,
        PNG_IMPORTER_NAME,
    );
    assert!(message.contains("texture_id"), "message: {message}");
}
