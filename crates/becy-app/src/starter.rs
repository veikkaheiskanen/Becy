//! The neutral Starter project shipped with the editor.
//!
//! It has no game code and no third-party assets: a ground plane, a sun, a
//! camera and a cube. The scene is written by the editor's own serializer, so
//! it is a real Becy scene, not a hand-written fixture.

use becy_editor::state::EditorDocument;
use becy_editor::{EditorCorePlugin, multiscene, ops};
use becy_runtime::RuntimePlugin;
use becy_runtime::project::ProjectSettings;
use bevy::prelude::*;
use std::path::Path;

pub fn make(root: &Path) -> Result<(), String> {
    let assets = root.join("assets");
    std::fs::create_dir_all(assets.join("scenes")).map_err(|e| e.to_string())?;

    let mut settings = ProjectSettings::default();
    settings.project.name = "Starter".into();
    settings.project.version = "1.0.0".into();
    settings.project.startup_scene = "scenes/starter.scn.ron".into();
    settings.project.game_crate = String::new();
    settings.project.editor_package = "becy-app".into();
    settings.project.player_package = String::new();
    settings.save(&assets)?;

    let scene_path = assets.join("scenes/starter.scn.ron");
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin {
            file_path: assets.display().to_string(),
            ..default()
        },
        TransformPlugin,
        bevy::state::app::StatesPlugin,
        bevy::world_serialization::WorldSerializationPlugin,
    ))
    .init_asset::<Mesh>()
    .init_asset::<StandardMaterial>()
    .init_asset::<Image>()
    .add_plugins(RuntimePlugin)
    .add_plugins(EditorCorePlugin {
        project_root: root.to_path_buf(),
    });
    app.finish();
    app.update();

    let world = app.world_mut();
    ops::populate_default_scene_raw(world);
    multiscene::reset_to_single(world, &scene_path);
    world.resource_mut::<EditorDocument>().scene_path = scene_path.clone();
    ops::save_scene(world);

    if !scene_path.is_file() {
        return Err(format!(
            "the scene was not written to {}",
            scene_path.display()
        ));
    }
    println!("Starter project: {}", root.display());
    Ok(())
}
