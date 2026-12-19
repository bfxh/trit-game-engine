//! Author the vertical-slice assets: cook `assets/cook.project` and save the
//! slice scene `assets/scenes/crystal_slice.scene`, verifying every scene asset
//! reference against the cooked runtime.

use trit_window::assets;
use trit_window::slice::{
    SliceSession, build_slice_scene, load_slice_scene, slice_scene_path, slice_scene_summary,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let report = assets::cook_demo_assets()?;
    println!(
        "cooked demo assets: manifest_entries={} cooked={} reused={} artifacts_written={} bytes_written={} manifest={}",
        report.manifest.len(),
        report.cooked.len(),
        report.reused.len(),
        report.artifacts_written,
        report.bytes_written,
        assets::cooked_manifest_path().display()
    );
    let path = slice_scene_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut document = build_slice_scene()?;
    document.save(&path)?;
    let reopened = load_slice_scene(&path)?;
    let summary = slice_scene_summary(&reopened);
    let mut cooked = assets::load_cooked_runtime()?;
    let mut session = SliceSession::new(reopened.scene().clone())?;
    let issues = session.sync_asset_refs(&mut cooked)?;
    if !issues.is_empty() {
        let lines: Vec<String> = issues.iter().map(ToString::to_string).collect();
        return Err(format!(
            "slice scene has unresolved asset references: {}",
            lines.join("; ")
        )
        .into());
    }
    println!(
        "authored slice scene: {}\nentities={} roots={} collectibles={} refs={} cooked_generation={} textures={} models={} materials={}",
        path.display(),
        summary.entities,
        summary.roots,
        session.total_collectibles(),
        session.asset_ref_count(),
        cooked.generation(),
        cooked.assets().texture_count(),
        cooked.assets().model_count(),
        cooked.assets().material_count()
    );
    Ok(())
}
