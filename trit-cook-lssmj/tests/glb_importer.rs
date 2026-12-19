//! Tests for the `model.glb` importer.

mod common;

use std::collections::BTreeMap;

use lssmj_assets::ModelAsset;
use trit_cook::{Importer, ImporterId};
use trit_cook_lssmj::{
    GLB_FORMAT_GLB, GLB_FORMAT_SETTING, GLB_IMPORTER_NAME, GLB_IMPORTER_VERSION, GLB_META_HEADER,
    GLB_META_LABEL, GLB_MODEL_ID_LABEL, GLB_MODEL_ID_SETTING, GLB_SOURCE_LABEL, GlbImporter,
};

use common::{
    artifact, assert_importer_error, expected_model_meta, import_default, import_with, labels,
    meta_fields, read_fixture, settings, test_guid,
};

#[test]
fn glb_importer_identity_matches_contract() {
    let importer = GlbImporter::new();
    assert_eq!(importer.name(), "model.glb");
    assert_eq!(importer.name(), GLB_IMPORTER_NAME);
    assert_eq!(importer.version(), 1);
    assert_eq!(importer.version(), GLB_IMPORTER_VERSION);
    assert_eq!(GLB_SOURCE_LABEL, "glb");
    assert_eq!(GLB_META_LABEL, "meta");
    assert_eq!(GLB_META_HEADER, "trit-model-meta 1");
    assert_eq!(GLB_FORMAT_SETTING, "format");
    assert_eq!(GLB_FORMAT_GLB, "glb");
    assert_eq!(
        ImporterId::new(GLB_IMPORTER_NAME)
            .expect("valid importer id")
            .as_str(),
        "model.glb"
    );
}

#[test]
fn crystal_sentinel_imports_with_meta_matching_model_asset() {
    let source = read_fixture("models/crystal_sentinel.glb");
    let direct = ModelAsset::from_glb(&source).expect("fixture decodes with lssmj-assets");

    let output = import_default(&GlbImporter::new(), &source).expect("glb import succeeds");
    assert_eq!(output.artifacts.len(), 2);
    assert_eq!(labels(&output), vec!["glb", "meta"]);
    assert_eq!(artifact(&output, "glb"), &source[..]);

    let meta_bytes = artifact(&output, "meta");
    let meta_text = std::str::from_utf8(meta_bytes).expect("meta is UTF-8");
    assert_eq!(meta_text, expected_model_meta(&direct));
    let (header, fields) = meta_fields(meta_bytes);
    assert_eq!(header, GLB_META_HEADER);

    // Metadata matches the direct LSSMJ parse of the same bytes.
    assert_eq!(direct.vertices().len(), direct.rest_vertices().len());
    assert_eq!(direct.indices().len() % 3, 0);
    assert_eq!(fields["vertices"], direct.vertices().len().to_string());
    assert_eq!(fields["indices"], direct.indices().len().to_string());
    assert_eq!(
        fields["triangles"],
        (direct.indices().len() / 3).to_string()
    );
    assert_eq!(fields["skinned"], direct.is_skinned().to_string());
    assert_eq!(fields["joints"], direct.skin_joint_count().to_string());
    assert_eq!(fields["clips"], direct.clip_count().to_string());

    // Stable facts of the checked-in `assets/models/crystal_sentinel.glb`.
    assert_eq!(fields["vertices"], "6");
    assert_eq!(fields["indices"], "24");
    assert_eq!(fields["triangles"], "8");
    assert_eq!(fields["skinned"], "true");
    assert_eq!(fields["joints"], "3");
    assert_eq!(fields["clips"], "1");
    assert_eq!(fields["animation_us"], "2000000");
    assert!(direct.is_skinned());
    assert_eq!(direct.skin_joint_count(), 3);
    assert_eq!(direct.clip_count(), 1);
    assert_eq!(direct.animation_seconds(), 2.0);
}

#[test]
fn glb_import_is_deterministic_and_independent_of_guid_and_path() {
    let source = read_fixture("models/crystal_sentinel.glb");
    let importer = GlbImporter::new();
    let empty = BTreeMap::new();

    let first = import_with(
        &importer,
        test_guid(1),
        "models/crystal_sentinel.glb",
        &empty,
        &source,
    )
    .expect("first import");
    let second = import_with(
        &importer,
        test_guid(1),
        "models/crystal_sentinel.glb",
        &empty,
        &source,
    )
    .expect("second import");
    let moved = import_with(
        &importer,
        test_guid(4),
        "renamed/elsewhere.glb",
        &empty,
        &source,
    )
    .expect("renamed import");
    assert_eq!(first, second);
    assert_eq!(first, moved);

    // Explicit `format = glb` produces the same artifacts as no settings.
    let explicit = import_with(
        &importer,
        test_guid(1),
        "models/crystal_sentinel.glb",
        &settings(&[(GLB_FORMAT_SETTING, GLB_FORMAT_GLB)]),
        &source,
    )
    .expect("format=glb import");
    assert_eq!(first, explicit);
}

#[test]
fn glb_settings_accept_only_exact_lowercase_glb_format() {
    let source = read_fixture("models/crystal_sentinel.glb");
    let importer = GlbImporter::new();
    let guid = test_guid(5);

    let accepted = import_with(
        &importer,
        guid,
        "models/crystal_sentinel.glb",
        &settings(&[(GLB_FORMAT_SETTING, GLB_FORMAT_GLB)]),
        &source,
    )
    .expect("format=glb is accepted");
    assert_eq!(labels(&accepted), vec!["glb", "meta"]);

    for value in ["gltf", "GLB", "Glb", "glb ", "", "gltf+bin"] {
        let message = assert_importer_error(
            import_with(
                &importer,
                guid,
                "models/crystal_sentinel.glb",
                &settings(&[(GLB_FORMAT_SETTING, value)]),
                &source,
            ),
            guid,
            GLB_IMPORTER_NAME,
        );
        assert!(message.contains("GLB"), "format={value:?}: {message}");
        assert!(
            message.contains("only exact lowercase"),
            "format={value:?}: {message}"
        );
        if value == "gltf" {
            assert!(message.contains("gltf"), "format=gltf: {message}");
            assert!(message.contains(".gltf"), "format=gltf: {message}");
        }
    }

    // Unknown settings keys are rejected, never silently ignored.
    let message = assert_importer_error(
        import_with(
            &importer,
            guid,
            "models/crystal_sentinel.glb",
            &settings(&[("mesh", "0")]),
            &source,
        ),
        guid,
        GLB_IMPORTER_NAME,
    );
    assert!(message.contains("GLB"), "message: {message}");
    assert!(message.contains("mesh"), "message: {message}");
    assert!(message.contains("format"), "message: {message}");

    let mixed = settings(&[("format", "glb"), ("unknown", "1")]);
    let message = assert_importer_error(
        import_with(
            &importer,
            guid,
            "models/crystal_sentinel.glb",
            &mixed,
            &source,
        ),
        guid,
        GLB_IMPORTER_NAME,
    );
    assert!(message.contains("unknown"), "message: {message}");
}

#[test]
fn empty_corrupt_and_truncated_glb_are_importer_errors() {
    let source = read_fixture("models/crystal_sentinel.glb");
    let importer = GlbImporter::new();
    let guid = test_guid(6);
    let empty_settings = BTreeMap::new();

    let message = assert_importer_error(
        import_with(&importer, guid, "models/empty.glb", &empty_settings, &[]),
        guid,
        GLB_IMPORTER_NAME,
    );
    assert!(message.contains("GLB"), "message: {message}");
    assert!(message.contains("empty"), "message: {message}");

    let mut bad_magic = source.clone();
    bad_magic[0] = b'X';
    let mut truncated = source.clone();
    truncated.truncate(source.len() / 2);
    let mut declared_too_large = source.clone();
    let length = u32::try_from(source.len() + 8).expect("fixture length fits u32");
    declared_too_large[8..12].copy_from_slice(&length.to_le_bytes());
    let mut trailing = source.clone();
    trailing.extend_from_slice(b"trailing");

    let cases: [(&str, Vec<u8>); 5] = [
        ("garbage", b"not a glb file at all".to_vec()),
        ("bad magic", bad_magic),
        ("truncated", truncated),
        ("declared length", declared_too_large),
        ("trailing bytes", trailing),
    ];
    for (name, bytes) in &cases {
        let direct = ModelAsset::from_glb(bytes)
            .expect_err("lssmj must reject the input")
            .to_string();
        let path = format!("models/{name}.glb");
        let message = assert_importer_error(
            import_with(&importer, guid, &path, &empty_settings, bytes),
            guid,
            GLB_IMPORTER_NAME,
        );
        assert!(message.contains("GLB"), "{name}: {message}");
        assert!(
            message.contains(&direct),
            "{name}: message {message:?} must contain the LSSMJ error {direct:?}"
        );
    }
}

#[test]
fn glb_model_id_setting_emits_canonical_id_artifact() {
    assert_eq!(GLB_MODEL_ID_LABEL, "model_id");
    assert_eq!(GLB_MODEL_ID_SETTING, "model_id");
    let source = read_fixture("models/crystal_sentinel.glb");
    let importer = GlbImporter::new();
    let default = import_default(&importer, &source).expect("default glb import");

    let tagged = import_with(
        &importer,
        test_guid(1),
        "models/crystal_sentinel.glb",
        &settings(&[("model_id", "1")]),
        &source,
    )
    .expect("model_id=1 import");
    assert_eq!(tagged.artifacts.len(), 3);
    assert_eq!(labels(&tagged), vec!["glb", "meta", "model_id"]);
    let order: Vec<&str> = tagged
        .artifacts
        .iter()
        .map(|artifact| artifact.label.as_str())
        .collect();
    assert_eq!(order, vec!["glb", "meta", "model_id"]);
    assert_eq!(artifact(&tagged, "model_id"), b"1\n");
    assert_eq!(artifact(&tagged, "glb"), artifact(&default, "glb"));
    assert_eq!(artifact(&tagged, "meta"), artifact(&default, "meta"));

    let full = import_with(
        &importer,
        test_guid(1),
        "models/crystal_sentinel.glb",
        &settings(&[("format", "glb"), ("model_id", "18446744073709551615")]),
        &source,
    )
    .expect("format=glb with max model_id");
    assert_eq!(labels(&full), vec!["glb", "meta", "model_id"]);
    assert_eq!(artifact(&full, "model_id"), b"18446744073709551615\n");
    assert_eq!(artifact(&full, "glb"), artifact(&default, "glb"));
    assert_eq!(artifact(&full, "meta"), artifact(&default, "meta"));
}

#[test]
fn glb_model_id_setting_rejects_non_canonical_values_and_unknown_keys() {
    let source = read_fixture("models/crystal_sentinel.glb");
    let importer = GlbImporter::new();
    let guid = test_guid(9);
    for value in [
        "0",
        "-1",
        "+1",
        "abc",
        "01",
        "00",
        " 1",
        "1 ",
        "",
        "1\n",
        "1.0",
        "18446744073709551616",
    ] {
        let message = assert_importer_error(
            import_with(
                &importer,
                guid,
                "models/crystal_sentinel.glb",
                &settings(&[("model_id", value)]),
                &source,
            ),
            guid,
            GLB_IMPORTER_NAME,
        );
        assert!(message.contains("GLB"), "model_id={value:?}: {message}");
        assert!(
            message.contains("model_id"),
            "model_id={value:?}: {message}"
        );
    }

    // Other settings keys stay rejected even next to a valid model_id.
    let message = assert_importer_error(
        import_with(
            &importer,
            guid,
            "models/crystal_sentinel.glb",
            &settings(&[("format", "glb"), ("model_id", "2"), ("mesh", "0")]),
            &source,
        ),
        guid,
        GLB_IMPORTER_NAME,
    );
    assert!(message.contains("mesh"), "message: {message}");
    assert!(message.contains("format"), "message: {message}");
    assert!(message.contains("model_id"), "message: {message}");
}
