//! Texture import settings: colour space, filtering and wrapping.
//!
//! * Stored with the asset's other import settings in its `.becy` sidecar
//!   (`settings` map), shown in the Inspector for textures.
//! * Applied the Bevy-native way: a `<texture>.meta` file next to the image
//!   with `ImageLoaderSettings`, which Bevy's loader reads (the editor and the
//!   shipped player alike; packages keep `.meta` files). Default settings
//!   remove the file.
//! * Changing a setting reloads the texture, so materials update at once.
//!
//! Colour space matters: colour textures are sRGB, but data textures
//! (normal, roughness/metallic, occlusion maps) must be **Linear**.

use super::AssetDatabase;
use crate::state::*;
use becy_runtime::AssetUuid;
use bevy::asset::meta::{AssetAction, AssetMeta, AssetMetaDyn};
use bevy::image::{
    ImageAddressMode, ImageFilterMode, ImageLoader, ImageLoaderSettings, ImageSampler,
    ImageSamplerDescriptor,
};
use bevy::prelude::*;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ColorSpace {
    /// Colour textures (albedo, emission, UI).
    #[default]
    Srgb,
    /// Data textures (normal, roughness/metallic, occlusion, masks).
    Linear,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Filter {
    #[default]
    Linear,
    /// Crisp pixels (pixel art).
    Nearest,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Wrap {
    /// Engine default (clamp to edge).
    #[default]
    Clamp,
    Repeat,
    Mirror,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct TextureSettings {
    pub color_space: ColorSpace,
    pub filter: Filter,
    pub wrap: Wrap,
}

impl TextureSettings {
    pub fn from_map(m: &BTreeMap<String, String>) -> Self {
        let get = |k: &str| m.get(k).map(String::as_str);
        Self {
            color_space: if get("color_space") == Some("linear") {
                ColorSpace::Linear
            } else {
                ColorSpace::Srgb
            },
            filter: if get("filter") == Some("nearest") {
                Filter::Nearest
            } else {
                Filter::Linear
            },
            wrap: match get("wrap") {
                Some("repeat") => Wrap::Repeat,
                Some("mirror") => Wrap::Mirror,
                _ => Wrap::Clamp,
            },
        }
    }
    /// Write into an import-settings map (default values are left out).
    pub fn write_map(&self, m: &mut BTreeMap<String, String>) {
        for k in ["color_space", "filter", "wrap"] {
            m.remove(k);
        }
        if self.color_space == ColorSpace::Linear {
            m.insert("color_space".into(), "linear".into());
        }
        if self.filter == Filter::Nearest {
            m.insert("filter".into(), "nearest".into());
        }
        match self.wrap {
            Wrap::Repeat => {
                m.insert("wrap".into(), "repeat".into());
            }
            Wrap::Mirror => {
                m.insert("wrap".into(), "mirror".into());
            }
            Wrap::Clamp => {}
        }
    }
    /// Bevy loader settings for these import settings.
    pub fn loader_settings(&self) -> ImageLoaderSettings {
        let filter = match self.filter {
            Filter::Linear => ImageFilterMode::Linear,
            Filter::Nearest => ImageFilterMode::Nearest,
        };
        let address = match self.wrap {
            Wrap::Clamp => ImageAddressMode::ClampToEdge,
            Wrap::Repeat => ImageAddressMode::Repeat,
            Wrap::Mirror => ImageAddressMode::MirrorRepeat,
        };
        let sampler = if self.filter == Filter::Linear && self.wrap == Wrap::Clamp {
            ImageSampler::Default
        } else {
            ImageSampler::Descriptor(ImageSamplerDescriptor {
                mag_filter: filter,
                min_filter: filter,
                mipmap_filter: filter,
                address_mode_u: address,
                address_mode_v: address,
                address_mode_w: address,
                ..default()
            })
        };
        ImageLoaderSettings {
            is_srgb: self.color_space == ColorSpace::Srgb,
            sampler,
            ..default()
        }
    }
}

/// `<texture>.meta`, read by Bevy's asset server.
pub fn bevy_meta_path(asset_abs: &Path) -> PathBuf {
    let mut s = asset_abs.as_os_str().to_owned();
    s.push(".meta");
    PathBuf::from(s)
}

/// The `.meta` file content for these settings.
pub fn bevy_meta_bytes(settings: &TextureSettings) -> Vec<u8> {
    let meta = AssetMeta::<ImageLoader, ()>::new(AssetAction::Load {
        loader: std::any::type_name::<ImageLoader>().to_string(),
        settings: settings.loader_settings(),
    });
    meta.serialize()
}

/// Write (or, for defaults, remove) the Bevy `.meta` file.
pub fn write_bevy_meta(asset_abs: &Path, settings: &TextureSettings) -> Result<(), String> {
    let path = bevy_meta_path(asset_abs);
    if *settings == TextureSettings::default() {
        return match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        };
    }
    becy_runtime::fsio::write_durable(&path, bevy_meta_bytes(settings))
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// Change a texture's import settings: sidecar, Bevy `.meta`, reload.
pub fn apply(world: &mut World, id: AssetUuid, settings: TextureSettings) -> Result<(), String> {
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
        format!(
            "{rel}: import settings applied ({:?}, {:?}, {:?})",
            settings.color_space, settings.filter, settings.wrap
        ),
    );
    Ok(())
}

/// Inspector section for a texture's import settings.
pub fn settings_ui(world: &mut World, ui: &mut bevy_egui::egui::Ui, id: AssetUuid) {
    use bevy_egui::egui;
    let Some(current) = world
        .resource::<AssetDatabase>()
        .get(id)
        .map(|r| TextureSettings::from_map(&r.settings))
    else {
        return;
    };
    let mut s = current;
    egui::CollapsingHeader::new(egui::RichText::new("Import settings").strong()).default_open(true).show(ui, |ui| {
        egui::Grid::new(("tex_settings", id.uuid())).num_columns(2).show(ui, |ui| {
            ui.label("Color space").on_hover_text("sRGB for colour textures; Linear for normal, roughness, metallic and mask textures");
            ui.horizontal(|ui| {
                ui.selectable_value(&mut s.color_space, ColorSpace::Srgb, "sRGB (color)");
                ui.selectable_value(&mut s.color_space, ColorSpace::Linear, "Linear (data)");
            });
            ui.end_row();
            ui.label("Filter");
            ui.horizontal(|ui| {
                ui.selectable_value(&mut s.filter, Filter::Linear, "Linear");
                ui.selectable_value(&mut s.filter, Filter::Nearest, "Nearest (pixel art)");
            });
            ui.end_row();
            ui.label("Wrap");
            ui.horizontal(|ui| {
                ui.selectable_value(&mut s.wrap, Wrap::Clamp, "Clamp");
                ui.selectable_value(&mut s.wrap, Wrap::Repeat, "Repeat");
                ui.selectable_value(&mut s.wrap, Wrap::Mirror, "Mirror");
            });
            ui.end_row();
        });
    });
    if s != current {
        if let Err(e) = apply(world, id, s) {
            world
                .resource::<ConsoleLog>()
                .error(format!("Import settings: {e}"));
        }
    }
}
