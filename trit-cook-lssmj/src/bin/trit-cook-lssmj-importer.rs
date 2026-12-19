//! External importer helper implementing the `TRITIMP1` protocol for the
//! LSSMJ-side importers.
//!
//! Usage: `trit-cook-lssmj-importer <importer-name>`
//!
//! One encoded request is read from standard input (bounded to
//! `MAX_EXTERNAL_REQUEST_BYTES + 1` bytes), one encoded response is written to
//! standard output, and the process exits with code `0`. A missing or extra
//! command-line argument, an unreadable stdin or an unencodable response exits
//! with code `2` and prints a diagnostic to standard error.
//!
//! The invoked `importer-name` must equal the `importer` field of the request
//! and must be one of:
//!
//! - `image.png`: delegates to [`trit_cook_lssmj::PngImporter`];
//! - `model.glb`: delegates to [`trit_cook_lssmj::GlbImporter`].
//!
//! Malformed requests, importer-name mismatches, unknown importer names and
//! importer failures are answered with a protocol error response
//! (`ExternalImportResponse::Error`) and exit code `0`. Successful imports
//! return the importer's artifacts unchanged in `ExternalImportResponse::Ok`.
//! The helper reads nothing from the filesystem and is deterministic: equal
//! requests produce byte-identical responses.

use std::io::{Read, Write};
use std::process::ExitCode;

use trit_assets::external::{
    ExternalImportRequest, ExternalImportResponse, MAX_EXTERNAL_REQUEST_BYTES,
    decode_import_request, encode_import_response,
};
use trit_cook::{ImportInput, Importer};
use trit_cook_lssmj::{GLB_IMPORTER_NAME, GlbImporter, PNG_IMPORTER_NAME, PngImporter};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() != 1 {
        eprintln!("usage: trit-cook-lssmj-importer <importer-name>");
        return ExitCode::from(2);
    }
    let invoked_name = &args[0];

    let mut input = Vec::new();
    let mut stdin = std::io::stdin().lock();
    if let Err(error) = stdin
        .by_ref()
        .take((MAX_EXTERNAL_REQUEST_BYTES as u64) + 1)
        .read_to_end(&mut input)
    {
        eprintln!("trit-cook-lssmj-importer: failed to read stdin: {error}");
        return ExitCode::from(2);
    }
    let response = if input.len() > MAX_EXTERNAL_REQUEST_BYTES {
        ExternalImportResponse::Error {
            message: format!(
                "invalid request: request is {} bytes (limit {MAX_EXTERNAL_REQUEST_BYTES})",
                input.len()
            ),
        }
    } else {
        match decode_import_request(&input) {
            Ok(request) => handle(invoked_name, &request),
            Err(error) => ExternalImportResponse::Error {
                message: format!("invalid request: {error}"),
            },
        }
    };
    let bytes = match encode_import_response(&response) {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!("trit-cook-lssmj-importer: failed to encode response: {error}");
            return ExitCode::from(2);
        }
    };
    let mut stdout = std::io::stdout().lock();
    match stdout.write_all(&bytes).and_then(|()| stdout.flush()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::from(2),
    }
}

fn handle(invoked_name: &str, request: &ExternalImportRequest) -> ExternalImportResponse {
    if request.importer != invoked_name {
        return ExternalImportResponse::Error {
            message: format!(
                "importer name mismatch: invoked as {invoked_name:?} but request names {:?}",
                request.importer
            ),
        };
    }
    let input = ImportInput {
        guid: request.guid,
        path: &request.path,
        settings: &request.settings,
        source: &request.source,
    };
    let result = match invoked_name {
        PNG_IMPORTER_NAME => PngImporter::new().import(&input),
        GLB_IMPORTER_NAME => GlbImporter::new().import(&input),
        other => {
            return ExternalImportResponse::Error {
                message: format!(
                    "unknown LSSMJ importer {other:?} (supported: {PNG_IMPORTER_NAME:?}, {GLB_IMPORTER_NAME:?})"
                ),
            };
        }
    };
    match result {
        Ok(output) => ExternalImportResponse::Ok {
            artifacts: output.artifacts,
        },
        Err(error) => ExternalImportResponse::Error {
            message: error.to_string(),
        },
    }
}
