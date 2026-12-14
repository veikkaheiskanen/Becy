//! Material assets (`.mat.ron`): shareable PBR materials.
//!
//! A [`MaterialDesc`] is plain, reflected data saved as RON. A Bevy
//! [`AssetLoader`] turns it into a `StandardMaterial`, resolving texture
//! references by [`AssetUuid`] through the asset manifest, so materials
//! survive texture renames and hot-reload when the file or a texture changes.
//! Objects use a material asset through [`MaterialRef`] (which takes
//! precedence over an inline [`SimpleMaterial`](crate::SimpleMaterial)).

use crate::inspect::{Category, ComponentCategory, InspectorRange, Slider};
use crate::sync::RwLockExt as _;
use crate::{AssetFilter, AssetManifest, AssetUuid};
use bevy::asset::io::Reader;
use bevy::asset::{AssetLoader, LoadContext};
use bevy::image::ImageLoaderSettings;
use bevy::math::Affine2;
use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, RwLock};

pub const MATERIAL_EXTENSION: &str = "mat.ron";

#[derive(Reflect, Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Default)]
#[reflect(Default, Clone)]
pub enum AlphaSetting {
    #[default]
    Opaque,
    /// Pixels with alpha below the cutoff are discarded (foliage, fences).
    Mask { cutoff: f32 },
    /// Standard transparency (glass, smoke).
    Blend,
    /// Additive (fire, glows).
    Add,
}

/// A PBR material asset. Doc comments are shown as tooltips in the editor.
#[derive(Asset, Reflect, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[reflect(Default, Clone)]
#[serde(default)]
pub struct MaterialDesc {
    /// Surface colour (multiplied with the base colour texture).
    pub base_color: Color,
    #[reflect(@AssetFilter("Texture"))]
    pub base_color_texture: Option<AssetUuid>,
    /// 0 = dielectric, 1 = metal.
    #[reflect(@InspectorRange::new(0.0, 1.0), @Slider)]
    pub metallic: f32,
    /// 0 = mirror, 1 = fully diffuse.
    #[reflect(@InspectorRange::new(0.0, 1.0), @Slider)]
    pub roughness: f32,
    /// Specular intensity for non-metals (0.5 ≈ 4% reflectance, typical).
    #[reflect(@InspectorRange::new(0.0, 1.0), @Slider)]
    pub reflectance: f32,
    /// Blue channel = metallic, green = roughness (glTF convention).
    #[reflect(@AssetFilter("Texture"), @Category("Maps"))]
    pub metallic_roughness_texture: Option<AssetUuid>,
    /// Tangent-space normal map.
    #[reflect(@AssetFilter("Texture"), @Category("Maps"))]
    pub normal_map: Option<AssetUuid>,
    /// For normal maps authored with Y down (DirectX convention).
    #[reflect(@Category("Maps"))]
    pub flip_normal_map_y: bool,
    /// Ambient occlusion (red channel).
    #[reflect(@AssetFilter("Texture"), @Category("Maps"))]
    pub occlusion_texture: Option<AssetUuid>,
    /// Light the surface emits (not affected by lighting).
    #[reflect(@Category("Emission"))]
    pub emissive: Color,
    /// Multiplier for the emissive colour (values > 1 glow with bloom).
    #[reflect(@Category("Emission"), @InspectorRange::new(0.0, 100.0))]
    pub emissive_strength: f32,
    #[reflect(@AssetFilter("Texture"), @Category("Emission"))]
    pub emissive_texture: Option<AssetUuid>,
    /// A thin glossy layer on top (car paint, lacquer).
    #[reflect(@Category("Clearcoat"), @InspectorRange::new(0.0, 1.0), @Slider)]
    pub clearcoat: f32,
    #[reflect(@Category("Clearcoat"), @InspectorRange::new(0.0, 1.0), @Slider)]
    pub clearcoat_roughness: f32,
    #[reflect(@Category("Transparency"))]
    pub alpha: AlphaSetting,
    /// Light passing through, refracted (glass, water). 0 = opaque surface.
    #[reflect(@Category("Transmission"), @InspectorRange::new(0.0, 1.0), @Slider)]
    pub specular_transmission: f32,
    /// Light scattered through thin objects (leaves, paper, wax).
    #[reflect(@Category("Transmission"), @InspectorRange::new(0.0, 1.0), @Slider)]
    pub diffuse_transmission: f32,
    /// Thickness of the volume (world units), for refraction and absorption.
    #[reflect(@Category("Transmission"), @InspectorRange::new(0.0, 10.0))]
    pub thickness: f32,
    /// Index of refraction (air 1.0, water 1.33, glass 1.5, diamond 2.42).
    #[reflect(@Category("Transmission"), @InspectorRange::new(1.0, 3.0))]
    pub ior: f32,
    /// Height map (white = high) for parallax: surfaces look carved in.
    #[reflect(@AssetFilter("Texture"), @Category("Parallax"))]
    pub depth_map: Option<AssetUuid>,
    /// How deep the parallax effect looks.
    #[reflect(@Category("Parallax"), @InspectorRange::new(0.0, 0.3), @Slider)]
    pub parallax_depth_scale: f32,
    /// Quality of parallax (more layers = smoother, slower).
    #[reflect(@Category("Parallax"), @InspectorRange::new(1.0, 64.0))]
    pub parallax_layers: f32,
    /// Stretched highlights (brushed metal, hair, vinyl). 0 = off.
    #[reflect(@Category("Anisotropy"), @InspectorRange::new(0.0, 1.0), @Slider)]
    pub anisotropy_strength: f32,
    /// Direction of the stretch in the surface (degrees).
    #[reflect(@Category("Anisotropy"), @InspectorRange::new(-180.0, 180.0))]
    pub anisotropy_rotation_degrees: f32,
    /// Texture coordinates are scaled by this (tiling).
    #[reflect(@Category("UV"))]
    pub uv_scale: Vec2,
    #[reflect(@Category("UV"))]
    pub uv_offset: Vec2,
    #[reflect(@Category("UV"), @InspectorRange::new(-180.0, 180.0))]
    pub uv_rotation_degrees: f32,
    /// Render back faces too (leaves, cloth, planes seen from below).
    pub double_sided: bool,
    /// Ignore lighting (flat colour).
    pub unlit: bool,
    /// Affected by distance fog.
    pub fog: bool,
}

impl Default for MaterialDesc {
    fn default() -> Self {
        Self {
            base_color: Color::srgb(0.8, 0.8, 0.8),
            base_color_texture: None,
            metallic: 0.0,
            roughness: 0.5,
            reflectance: 0.5,
            metallic_roughness_texture: None,
            normal_map: None,
            flip_normal_map_y: false,
            occlusion_texture: None,
            emissive: Color::BLACK,
            emissive_strength: 1.0,
            emissive_texture: None,
            clearcoat: 0.0,
            clearcoat_roughness: 0.5,
            alpha: AlphaSetting::Opaque,
            specular_transmission: 0.0,
            diffuse_transmission: 0.0,
            thickness: 0.0,
            ior: 1.5,
            depth_map: None,
            parallax_depth_scale: 0.1,
            parallax_layers: 16.0,
            anisotropy_strength: 0.0,
            anisotropy_rotation_degrees: 0.0,
            uv_scale: Vec2::ONE,
            uv_offset: Vec2::ZERO,
            uv_rotation_degrees: 0.0,
            double_sided: false,
            unlit: false,
            fog: true,
        }
    }
}

impl MaterialDesc {
    pub fn from_ron(text: &str) -> Result<Self, String> {
        ron::from_str(text).map_err(|e| e.to_string())
    }
    pub fn to_ron(&self) -> Result<String, String> {
        ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default())
            .map_err(|e| e.to_string())
    }
    /// Texture references (for dependency tracking).
    pub fn textures(&self) -> Vec<AssetUuid> {
        [
            self.base_color_texture,
            self.metallic_roughness_texture,
            self.normal_map,
            self.occlusion_texture,
            self.emissive_texture,
            self.depth_map,
        ]
        .into_iter()
        .flatten()
        .collect()
    }
    /// Build the `StandardMaterial`; `texture` resolves a reference to a handle.
    pub fn build(
        &self,
        mut texture: impl FnMut(AssetUuid, bool) -> Option<Handle<Image>>,
    ) -> StandardMaterial {
        let alpha_mode = match self.alpha {
            AlphaSetting::Opaque => AlphaMode::Opaque,
            AlphaSetting::Mask { cutoff } => AlphaMode::Mask(cutoff),
            AlphaSetting::Blend => AlphaMode::Blend,
            AlphaSetting::Add => AlphaMode::Add,
        };
        StandardMaterial {
            base_color: self.base_color,
            base_color_texture: self.base_color_texture.and_then(|t| texture(t, true)),
            metallic: self.metallic,
            perceptual_roughness: self.roughness,
            reflectance: self.reflectance,
            metallic_roughness_texture: self
                .metallic_roughness_texture
                .and_then(|t| texture(t, false)),
            normal_map_texture: self.normal_map.and_then(|t| texture(t, false)),
            flip_normal_map_y: self.flip_normal_map_y,
            occlusion_texture: self.occlusion_texture.and_then(|t| texture(t, false)),
            emissive: self.emissive.to_linear() * self.emissive_strength,
            emissive_texture: self.emissive_texture.and_then(|t| texture(t, true)),
            clearcoat: self.clearcoat,
            clearcoat_perceptual_roughness: self.clearcoat_roughness,
            alpha_mode,
            specular_transmission: self.specular_transmission,
            diffuse_transmission: self.diffuse_transmission,
            thickness: self.thickness,
            ior: self.ior.max(1.0),
            depth_map: self.depth_map.and_then(|t| texture(t, false)),
            parallax_depth_scale: self.parallax_depth_scale,
            max_parallax_layer_count: self.parallax_layers.max(1.0),
            anisotropy_strength: self.anisotropy_strength,
            anisotropy_rotation: self.anisotropy_rotation_degrees.to_radians(),
            double_sided: self.double_sided,
            cull_mode: if self.double_sided {
                None
            } else {
                Some(bevy::render::render_resource::Face::Back)
            },
            unlit: self.unlit,
            fog_enabled: self.fog,
            uv_transform: Affine2::from_scale_angle_translation(
                self.uv_scale,
                self.uv_rotation_degrees.to_radians(),
                self.uv_offset,
            ),
            ..default()
        }
    }
}

/// Use a material asset on this object (overrides `SimpleMaterial`).
#[derive(Component, Reflect, Clone, Default, PartialEq, Debug)]
#[reflect(Component, Default, Clone, @ComponentCategory("Rendering"))]
pub struct MaterialRef {
    #[reflect(@AssetFilter("Material"))]
    pub material: AssetUuid,
}

/// Marks an object rendered with a game-defined shader material
/// (`MeshMaterial3d<YourMaterial>`). The built-in material resolvers leave
/// such objects alone; removing the marker restores `SimpleMaterial` /
/// `MaterialRef`. Inserted by the code that owns the custom material (see
/// the *Shader Material* script template); never saved.
#[derive(Component, Default, Clone, Copy, Debug)]
pub struct CustomMaterial;

/// Custom materials replace the standard one while present.
pub(crate) fn custom_material_overrides(
    mut commands: Commands,
    added: Query<
        Entity,
        (
            Added<CustomMaterial>,
            With<MeshMaterial3d<StandardMaterial>>,
        ),
    >,
    mut removed: RemovedComponents<CustomMaterial>,
    mut simple: Query<&mut crate::SimpleMaterial>,
    mut refs: Query<&mut MaterialRef>,
) {
    for e in &added {
        commands
            .entity(e)
            .remove::<MeshMaterial3d<StandardMaterial>>();
    }
    for e in removed.read() {
        if let Ok(mut r) = refs.get_mut(e) {
            r.set_changed();
        } else if let Ok(mut m) = simple.get_mut(e) {
            m.set_changed();
        }
    }
}

/// The manifest, shared with the (asynchronous) material loader.
#[derive(Resource, Clone, Default)]
pub struct SharedManifest(pub Arc<RwLock<AssetManifest>>);

#[derive(TypePath)]
pub struct MaterialLoader {
    manifest: SharedManifest,
}

#[derive(Debug)]
pub enum MaterialLoaderError {
    Io(std::io::Error),
    Parse(String),
}

impl std::fmt::Display for MaterialLoaderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "could not read material: {e}"),
            Self::Parse(e) => write!(f, "invalid material: {e}"),
        }
    }
}

impl std::error::Error for MaterialLoaderError {}

impl From<std::io::Error> for MaterialLoaderError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

impl AssetLoader for MaterialLoader {
    type Asset = StandardMaterial;
    type Settings = ();
    type Error = MaterialLoaderError;

    async fn load(
        &self,
        reader: &mut dyn Reader,
        _settings: &(),
        load_context: &mut LoadContext<'_>,
    ) -> Result<StandardMaterial, MaterialLoaderError> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        let text =
            std::str::from_utf8(&bytes).map_err(|e| MaterialLoaderError::Parse(e.to_string()))?;
        let desc = MaterialDesc::from_ron(text).map_err(MaterialLoaderError::Parse)?;
        let manifest = self.manifest.0.read_ok().clone();
        Ok(desc.build(|id, srgb| {
            let path = manifest.path(id)?.to_string();
            Some(
                load_context
                    .load_builder()
                    .with_settings(move |s: &mut ImageLoaderSettings| s.is_srgb = srgb)
                    .load(path),
            )
        }))
    }

    fn extensions(&self) -> &[&str] {
        &[MATERIAL_EXTENSION]
    }
}

pub(crate) fn sync_shared_manifest(manifest: Res<AssetManifest>, shared: Res<SharedManifest>) {
    if manifest.is_changed() {
        *shared.0.write_ok() = manifest.clone();
    }
}

pub(crate) fn resolve_material_refs(
    mut commands: Commands,
    manifest: Res<AssetManifest>,
    server: Res<AssetServer>,
    all: Query<(Entity, Ref<MaterialRef>), Without<CustomMaterial>>,
    mut removed: RemovedComponents<MaterialRef>,
    mut inline: Query<&mut crate::SimpleMaterial>,
) {
    for (e, r) in &all {
        if !r.is_changed() && !manifest.is_changed() {
            continue;
        }
        match manifest.path(r.material) {
            Some(path) => {
                commands
                    .entity(e)
                    .insert(MeshMaterial3d::<StandardMaterial>(
                        server.load(path.to_string()),
                    ));
            }
            None => {
                if !r.material.is_nil() {
                    warn!(
                        "MaterialRef on {e}: unknown material {}",
                        r.material.short()
                    );
                }
            }
        }
    }
    // Removing the reference falls back to the inline material (if any).
    // Drop the handle first: it points at the *shared* asset, which the inline
    // resolver must never write into.
    for e in removed.read() {
        if let Ok(mut ec) = commands.get_entity(e) {
            ec.remove::<MeshMaterial3d<StandardMaterial>>();
        }
        if let Ok(mut m) = inline.get_mut(e) {
            m.set_changed();
        }
    }
}

pub(crate) fn plugin(app: &mut App) {
    let shared = SharedManifest::default();
    app.register_type::<MaterialDesc>()
        .register_type::<AlphaSetting>()
        .register_type::<MaterialRef>()
        .insert_resource(shared.clone())
        .register_asset_loader(MaterialLoader { manifest: shared })
        .add_systems(PreUpdate, sync_shared_manifest);
}
