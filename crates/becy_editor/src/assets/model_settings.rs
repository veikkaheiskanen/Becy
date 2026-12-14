//! Model (glTF) import settings: which parts of the file to import, and
//! texture filtering. Stored in the `.becy` sidecar and applied the Bevy way:
//! a `<model>.meta` with `GltfLoaderSettings` (read by the editor and the
//! shipped game). Defaults remove the file.

use super::AssetDatabase;
use crate::state::*;
use becy_runtime::AssetUuid;
use bevy::asset::meta::{AssetAction, AssetMeta, AssetMetaDyn};
use bevy::gltf::{GltfLoader, GltfLoaderSettings};
use bevy::image::{ImageFilterMode, ImageSamplerDescriptor};
use bevy::prelude::*;
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModelSettings {
    /// Spawn the file's cameras.
    pub cameras: bool,
    /// Spawn the file's lights.
    pub lights: bool,
    /// Load animation clips (and animation players).
    pub animations: bool,
    /// Crisp, unfiltered textures (pixel art / low-poly look).
    pub nearest_filtering: bool,
}

impl Default for ModelSettings {
    fn default() -> Self {
        Self {
            cameras: true,
            lights: true,
            animations: true,
            nearest_filtering: false,
        }
    }
}

impl ModelSettings {
    pub fn from_map(m: &BTreeMap<String, String>) -> Self {
        let off = |k: &str| m.get(k).map(String::as_str) == Some("false");
        Self {
            cameras: !off("cameras"),
            lights: !off("lights"),
            animations: !off("animations"),
            nearest_filtering: m.get("filter").map(String::as_str) == Some("nearest"),
        }
    }
    pub fn write_map(&self, m: &mut BTreeMap<String, String>) {
        for k in ["cameras", "lights", "animations", "filter"] {
            m.remove(k);
        }
        for (k, v) in [
            ("cameras", self.cameras),
            ("lights", self.lights),
            ("animations", self.animations),
        ] {
            if !v {
                m.insert(k.into(), "false".into());
            }
        }
        if self.nearest_filtering {
            m.insert("filter".into(), "nearest".into());
        }
    }
    pub fn loader_settings(&self) -> GltfLoaderSettings {
        let mut s = GltfLoaderSettings {
            load_cameras: self.cameras,
            load_lights: self.lights,
            load_animations: self.animations,
            ..default()
        };
        if self.nearest_filtering {
            s.override_sampler = true;
            s.default_sampler = Some(ImageSamplerDescriptor {
                mag_filter: ImageFilterMode::Nearest,
                min_filter: ImageFilterMode::Nearest,
                mipmap_filter: ImageFilterMode::Nearest,
                ..default()
            });
        }
        s
    }
}

pub fn bevy_meta_bytes(settings: &ModelSettings) -> Vec<u8> {
    AssetMeta::<GltfLoader, ()>::new(AssetAction::Load {
        loader: std::any::type_name::<GltfLoader>().to_string(),
        settings: settings.loader_settings(),
    })
    .serialize()
}

pub fn write_bevy_meta(asset_abs: &Path, settings: &ModelSettings) -> Result<(), String> {
    let path = super::texture_settings::bevy_meta_path(asset_abs);
    if *settings == ModelSettings::default() {
        return match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        };
    }
    becy_runtime::fsio::write_durable(&path, bevy_meta_bytes(settings))
        .map_err(|e| format!("{}: {e}", path.display()))
}

pub fn apply(world: &mut World, id: AssetUuid, settings: ModelSettings) -> Result<(), String> {
    let (rel, abs, mut map, importer) = {
        let db = world.resource::<AssetDatabase>();
        let rec = db.get(id).ok_or("unknown asset")?;
        (
            rec.path.clone(),
            db.abs_path(&rec.path),
            rec.settings.clone(),
            rec.importer.clone(),
        )
    };
    settings.write_map(&mut map);
    super::db::write_meta(
        &abs,
        &super::db::AssetMeta {
            uuid: id.uuid(),
            importer,
            settings: map.clone(),
        },
    )?;
    write_bevy_meta(&abs, &settings)?;
    if let Some(r) = world.resource_mut::<AssetDatabase>().get_mut(id) {
        r.settings = map;
    }
    world.resource::<AssetServer>().reload(rel.clone());
    world.resource::<ConsoleLog>().push(
        LogLevel::Info,
        "asset",
        format!("{rel}: import settings applied"),
    );
    Ok(())
}

pub fn settings_ui(world: &mut World, ui: &mut bevy_egui::egui::Ui, id: AssetUuid) {
    use bevy_egui::egui;
    let Some(current) = world
        .resource::<AssetDatabase>()
        .get(id)
        .map(|r| ModelSettings::from_map(&r.settings))
    else {
        return;
    };
    let mut s = current;
    egui::CollapsingHeader::new(egui::RichText::new("Import settings").strong())
        .default_open(true)
        .show(ui, |ui| {
            ui.checkbox(&mut s.cameras, "Import cameras");
            ui.checkbox(&mut s.lights, "Import lights");
            ui.checkbox(&mut s.animations, "Import animations");
            ui.checkbox(
                &mut s.nearest_filtering,
                "Nearest texture filtering (pixel art)",
            );
        });
    if s != current {
        if let Err(e) = apply(world, id, s) {
            world
                .resource::<ConsoleLog>()
                .error(format!("Import settings: {e}"));
        }
    }
}
