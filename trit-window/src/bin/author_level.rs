//! Author the demo level through `trit-editor` and export the scene consumed by the app.

use std::path::PathBuf;

use trit_editor::{CommandOutcome, EditCommand, EditorDocument};
use trit_world::World;

const CRYSTALS: [[i64; 2]; 8] = [
    [0, 4_500],
    [4_800, 7_500],
    [-5_200, 9_000],
    [9_500, 2_500],
    [-9_000, 1_000],
    [6_000, -4_000],
    [-6_500, -5_500],
    [0, -9_000],
];

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut world = World::new(1_000);
    world.zone_mut(1);
    let mut doc = EditorDocument::new(world)?;

    doc.execute(EditCommand::AddStatic {
        zone: 1,
        min_mm: [-22_000, -400, -22_000],
        max_mm: [22_000, 0, 22_000],
        asset: 1,
    })?;

    for (index, x) in [-24_000, -18_000, 18_000, 24_000].iter().enumerate() {
        let z = -16_000 + index as i64 * 10_000;
        let height = 4_000 + index as i64 * 900;
        doc.execute(EditCommand::AddStatic {
            zone: 1,
            min_mm: [x - 900, 0, z - 900],
            max_mm: [x + 900, height, z + 900],
            asset: 2,
        })?;
    }

    for (index, [x, z]) in CRYSTALS.iter().enumerate() {
        let outcome = doc
            .execute(EditCommand::SpawnBox {
                zone: 1,
                center_mm: [*x, 1_600, *z],
                half_mm: [180, 180, 180],
                velocity_mm_s: [0, 0, 0],
                mass: 0,
                asset: 10 + index as u64,
            })?
            .outcome;
        if !matches!(outcome, CommandOutcome::Body(_)) {
            return Err("expected a spawned body id".into());
        }
    }

    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../assets/levels/demo.trit");
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    doc.save(&path)?;
    let reopened = EditorDocument::open(&path)?;
    println!(
        "authored level: {}\nbodies={} statics={} dirty={} undo_depth={}",
        path.display(),
        reopened.summary().bodies,
        reopened.summary().statics,
        reopened.is_dirty(),
        reopened.undo_depth()
    );
    Ok(())
}
