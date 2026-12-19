//! Author the generic `trit-scene` demo scene consumed by the app.

use trit_window::scene_mode::{SceneDemo, build_demo_scene, demo_scene_path};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = demo_scene_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut document = build_demo_scene()?;
    document.save(&path)?;
    let reopened = SceneDemo::load(&path)?;
    let summary = reopened.summary();
    println!(
        "authored generic scene: {}\nentities={} roots={} collectibles={} components={} dirty={} history={}",
        path.display(),
        summary.entities,
        summary.roots,
        reopened.total_collectibles(),
        summary.components,
        summary.dirty,
        summary.undo_depth
    );
    Ok(())
}
