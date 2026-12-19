//! Deterministic fuzz/mutation checks for the LSSMJ asset bridge: cooked RGBA8
//! payloads, PNG/GLB importers, and the `TRITIMP1` external-importer protocol.

mod common;

use std::collections::BTreeMap;

use trit_assets::external::{
    ExternalImportRequest, ExternalImportResponse, decode_import_request, decode_import_response,
    encode_import_request, encode_import_response,
};
use trit_cook::{Artifact, ImportInput, Importer, validate_import_output};
use trit_cook_lssmj::{
    COOKED_IMAGE_HEADER_LEN, GlbImporter, PngImporter, decode_cooked_image, encode_cooked_image,
};

use common::{guid, importer_id, read_fixture};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, limit: usize) -> usize {
        if limit == 0 {
            0
        } else {
            (self.next() % limit as u64) as usize
        }
    }
}

fn mutate(rng: &mut Rng, base: &[u8]) -> Vec<u8> {
    let mut bytes = base.to_vec();
    match rng.below(6) {
        0 => {
            let flips = 1 + rng.below(8);
            for _ in 0..flips {
                if bytes.is_empty() {
                    break;
                }
                let index = rng.below(bytes.len());
                bytes[index] ^= 1u8 << rng.below(8);
            }
        }
        1 => {
            let keep = rng.below(bytes.len() + 1);
            bytes.truncate(keep);
        }
        2 => {
            if !bytes.is_empty() {
                let at = rng.below(bytes.len());
                let len = 1 + rng.below((bytes.len() - at).min(12));
                bytes.drain(at..(at + len).min(bytes.len()));
            }
        }
        3 => {
            let at = rng.below(bytes.len() + 1);
            let len = 1 + rng.below(6);
            let mut extra = Vec::with_capacity(len);
            for _ in 0..len {
                extra.push((rng.next() & 0xff) as u8);
            }
            bytes.splice(at..at, extra);
        }
        4 => {
            if !bytes.is_empty() {
                let index = rng.below(bytes.len());
                bytes[index] = (rng.next() & 0xff) as u8;
            }
        }
        _ => {
            let len = 1 + rng.below(6);
            for _ in 0..len {
                bytes.push((rng.next() & 0xff) as u8);
            }
        }
    }
    bytes
}

fn header_mutation(rng: &mut Rng, base: &[u8]) -> Vec<u8> {
    let mut bytes = base.to_vec();
    if bytes.is_empty() {
        return bytes;
    }
    // Bias towards the header (magic, dimensions, chunk lengths) by mutating
    // inside the first 64 bytes.
    let window = bytes.len().min(64);
    match rng.below(4) {
        0 => {
            let index = rng.below(window);
            bytes[index] ^= 0xff;
        }
        1 => {
            let index = rng.below(window);
            bytes[index] = (rng.next() & 0xff) as u8;
        }
        2 => {
            let index = rng.below(window);
            bytes.insert(index, (rng.next() & 0xff) as u8);
        }
        _ => {
            let index = rng.below(window);
            bytes.remove(index);
        }
    }
    bytes
}

#[test]
fn cooked_image_decoder_survives_mutations_and_is_canonical() {
    let mut rng = Rng(0x0bad_5eed_cafe_1234);
    let rgba: Vec<u8> = (0..(4u32 * 4 * 4)).map(|value| (value * 7) as u8).collect();
    let valid = encode_cooked_image(4, 4, &rgba).expect("encode cooked image");
    assert_eq!(&valid[..8], b"TRITIMG1");
    assert_eq!(valid.len(), COOKED_IMAGE_HEADER_LEN + rgba.len());
    let decoded = decode_cooked_image(&valid).expect("decode valid");
    assert_eq!((decoded.width, decoded.height), (4, 4));
    assert_eq!(decoded.rgba8, rgba);
    assert_eq!(
        encode_cooked_image(decoded.width, decoded.height, &decoded.rgba8).unwrap(),
        valid
    );

    let mut accepted = 0usize;
    for _ in 0..2_000 {
        let mutated = if rng.below(2) == 0 {
            mutate(&mut rng, &valid)
        } else {
            header_mutation(&mut rng, &valid)
        };
        if let Ok(image) = decode_cooked_image(&mutated) {
            accepted += 1;
            assert!(image.width > 0 && image.height > 0);
            assert_eq!(
                image.rgba8.len() as u64,
                u64::from(image.width) * u64::from(image.height) * 4
            );
            // Strict canonical format: accepted bytes re-encode identically.
            assert_eq!(
                encode_cooked_image(image.width, image.height, &image.rgba8).unwrap(),
                mutated
            );
        }
    }
    // Dimension header mutations (e.g. flipping a byte of width/height) still
    // decode whenever the payload length happens to match.
    let mut huge_header = valid.clone();
    huge_header[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(decode_cooked_image(&huge_header).is_err());
    let mut zero = valid.clone();
    zero[8..12].copy_from_slice(&0u32.to_le_bytes());
    assert!(decode_cooked_image(&zero).is_err());
    let _ = accepted;
}

#[test]
fn png_and_glb_importers_survive_mutations() {
    let mut rng = Rng(0xdead_beef_1234_5678);
    let png_source = read_fixture("textures/white.png");
    let glb_source = read_fixture("models/crystal_sentinel.glb");
    let png = PngImporter;
    let glb = GlbImporter;
    let empty = BTreeMap::new();
    let png_id = importer_id("image.png");
    let glb_id = importer_id("model.glb");
    let png_guid = guid("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
    let glb_guid = guid("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb");

    // Valid sources import cleanly and produce valid cook outputs.
    let png_output = png
        .import(&ImportInput {
            guid: png_guid,
            path: "white.png",
            settings: &empty,
            source: &png_source,
        })
        .expect("valid png imports");
    validate_import_output(png_guid, &png_id, &png_output).expect("valid png output");
    let rgba = png_output
        .artifacts
        .iter()
        .find(|artifact| artifact.label == "rgba8")
        .expect("rgba8 artifact");
    let image = decode_cooked_image(&rgba.bytes).expect("png rgba8 is cooked image");
    assert_eq!(
        encode_cooked_image(image.width, image.height, &image.rgba8).unwrap(),
        rgba.bytes
    );
    let glb_output = glb
        .import(&ImportInput {
            guid: glb_guid,
            path: "model.glb",
            settings: &empty,
            source: &glb_source,
        })
        .expect("valid glb imports");
    validate_import_output(glb_guid, &glb_id, &glb_output).expect("valid glb output");

    let mut png_accepted = 0usize;
    let mut glb_accepted = 0usize;
    for iteration in 0..600 {
        let mutated_png = if iteration % 2 == 0 {
            header_mutation(&mut rng, &png_source)
        } else {
            mutate(&mut rng, &png_source)
        };
        if let Ok(output) = png.import(&ImportInput {
            guid: png_guid,
            path: "mutated.png",
            settings: &empty,
            source: &mutated_png,
        }) {
            png_accepted += 1;
            validate_import_output(png_guid, &png_id, &output).expect("accepted png output valid");
            let rgba = output
                .artifacts
                .iter()
                .find(|artifact| artifact.label == "rgba8")
                .expect("rgba8 artifact");
            let image = decode_cooked_image(&rgba.bytes).expect("accepted png rgba8 valid");
            assert_eq!(
                image.rgba8.len(),
                (image.width as usize) * (image.height as usize) * 4
            );
        }

        let mutated_glb = if iteration % 3 == 0 {
            header_mutation(&mut rng, &glb_source)
        } else {
            mutate(&mut rng, &glb_source)
        };
        if let Ok(output) = glb.import(&ImportInput {
            guid: glb_guid,
            path: "mutated.glb",
            settings: &empty,
            source: &mutated_glb,
        }) {
            glb_accepted += 1;
            validate_import_output(glb_guid, &glb_id, &output).expect("accepted glb output valid");
            assert!(
                output
                    .artifacts
                    .iter()
                    .any(|artifact| artifact.label == "glb")
            );
            assert!(
                output
                    .artifacts
                    .iter()
                    .any(|artifact| artifact.label == "meta")
            );
        }
    }
    // Most mutations (truncations, header/CRC flips) are rejected; harmless
    // trailing-byte edits may still import cleanly and are checked above.
    assert!(png_accepted < 600, "all PNG mutations were accepted");
    assert!(glb_accepted < 600, "all GLB mutations were accepted");
}

#[test]
fn external_importer_protocol_codecs_survive_mutations() {
    let mut rng = Rng(0xfeed_face_0bad_f00d);
    let request = ExternalImportRequest {
        guid: guid("cccccccccccccccccccccccccccccccc"),
        importer: "image.png".to_owned(),
        path: "textures/hero.png".to_owned(),
        settings: [("texture_id".to_owned(), "7".to_owned())]
            .into_iter()
            .collect(),
        source: read_fixture("textures/white.png"),
    };
    let valid_request = encode_import_request(&request).expect("encode request");
    let response = ExternalImportResponse::Ok {
        artifacts: vec![
            Artifact {
                label: "meta".to_owned(),
                bytes: b"trit-image-meta 1\n".to_vec(),
            },
            Artifact {
                label: "rgba8".to_owned(),
                bytes: vec![1, 2, 3, 4, 5, 6],
            },
        ],
    };
    let valid_response = encode_import_response(&response).expect("encode response");

    let mut accepted_requests = 0usize;
    let mut accepted_responses = 0usize;
    for iteration in 0..1_500 {
        // Focus mutations on the header often (magic, version, lengths).
        let mutated_request = if iteration % 2 == 0 {
            header_mutation(&mut rng, &valid_request)
        } else {
            mutate(&mut rng, &valid_request)
        };
        if let Ok(decoded) = decode_import_request(&mutated_request) {
            accepted_requests += 1;
            let again = encode_import_request(&decoded).expect("decoded request encodes");
            assert_eq!(
                decode_import_request(&again).expect("canonical request decodes"),
                decoded
            );
        }
        let mutated_response = if iteration % 2 == 0 {
            header_mutation(&mut rng, &valid_response)
        } else {
            mutate(&mut rng, &valid_response)
        };
        if let Ok(decoded) = decode_import_response(&mutated_response) {
            accepted_responses += 1;
            let again = encode_import_response(&decoded).expect("decoded response encodes");
            assert_eq!(
                decode_import_response(&again).expect("canonical response decodes"),
                decoded
            );
        }
    }
    assert!(accepted_requests + accepted_responses > 0);
}
