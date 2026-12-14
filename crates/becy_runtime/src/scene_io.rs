//! Scene file I/O (`.scn.ron`), built on Bevy's reflection serializer.

use bevy::prelude::*;
use bevy::reflect::{TypeRegistry, serde::TypedReflectSerializer};
use bevy::world_serialization::{DynamicWorld, serde::WorldDeserializer};
use serde::de::DeserializeSeed;
use std::path::Path;

/// Drop components that cannot be written to disk (e.g. engine-internal
/// required components without serde support). Returns their type paths.
pub fn strip_unserializable(world: &mut DynamicWorld, registry: &TypeRegistry) -> Vec<String> {
    struct Discard;
    impl std::fmt::Write for Discard {
        fn write_str(&mut self, _: &str) -> std::fmt::Result {
            Ok(())
        }
    }
    let options = ron::Options::default();
    let mut dropped = Vec::new();
    for entity in &mut world.entities {
        entity.components.retain(|c| {
            // Only whether it serializes matters: no text is built.
            let ok = options
                .to_writer(Discard, &TypedReflectSerializer::new(c.as_ref(), registry))
                .is_ok();
            if !ok {
                dropped.push(c.reflect_type_path().to_string());
            }
            ok
        });
    }
    dropped.sort();
    dropped.dedup();
    dropped
}

/// Serialize the current scene to RON text.
pub fn scene_to_ron(world: &mut World) -> Result<(String, Vec<String>), String> {
    let mut snapshot = crate::snapshot_scene(world);
    if let Some(meta) = world.get_resource::<crate::SceneMetadata>() {
        let mut meta = meta.clone();
        meta.editor_version = env!("CARGO_PKG_VERSION").to_string();
        snapshot.resources.push(Box::new(meta));
    }
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let dropped = strip_unserializable(&mut snapshot, &registry);
    let text = snapshot.serialize(&registry).map_err(|e| e.to_string())?;
    Ok((text, dropped))
}

pub fn save_scene(world: &mut World, path: &Path) -> Result<(), String> {
    let (text, dropped) = scene_to_ron(world)?;
    if !dropped.is_empty() {
        debug!("Not saved (no serde support): {}", dropped.join(", "));
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    crate::fsio::write_durable(path, text).map_err(|e| e.to_string())
}

pub fn read_scene(world: &World, path: &Path) -> Result<DynamicWorld, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    parse_scene(&text, &registry, world.resource::<AssetServer>())
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// Parse scene RON text. Thread-safe: needs only the registry and an asset server.
pub fn parse_scene(
    text: &str,
    registry: &TypeRegistry,
    asset_server: &AssetServer,
) -> Result<DynamicWorld, String> {
    let mut server = asset_server.clone();
    let mut de = ron::de::Deserializer::from_str(text).map_err(|e| e.to_string())?;
    WorldDeserializer {
        type_registry: registry,
        load_from_path: &mut server,
    }
    .deserialize(&mut de)
    .map_err(|e| e.to_string())
}

pub fn load_scene(world: &mut World, path: &Path) -> Result<(), String> {
    let scene = read_scene(world, path)?;
    crate::restore_scene(world, &scene)
}
