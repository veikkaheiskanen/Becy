//! Stable asset references.
//!
//! Scenes never store file paths. They store an [`AssetUuid`], which the
//! editor's asset database assigns when an asset is first seen and keeps in
//! the asset's `.meta` sidecar file. The [`AssetManifest`] (written by the
//! editor to `assets/asset_manifest.ron` and shipped with builds) maps UUIDs
//! to current paths, so renaming or moving an asset never breaks a scene.

use bevy::gltf::GltfAssetLabel;
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bevy::world_serialization::WorldAssetRoot;
use serde::{Deserialize, Serialize};

/// Stable identity of an asset file (two u64 halves: RON has no u128).
#[derive(
    Reflect,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    Default,
    Debug,
    Serialize,
    Deserialize,
)]
#[reflect(Default, Clone, PartialEq, Hash)]
pub struct AssetUuid(pub u64, pub u64);

impl AssetUuid {
    pub fn new_v4() -> Self {
        let (a, b) = uuid::Uuid::new_v4().as_u64_pair();
        Self(a, b)
    }
    pub fn is_nil(&self) -> bool {
        self.0 == 0 && self.1 == 0
    }
    pub fn uuid(&self) -> uuid::Uuid {
        uuid::Uuid::from_u64_pair(self.0, self.1)
    }
    pub fn short(&self) -> String {
        self.uuid().to_string()[..8].to_string()
    }
}

/// UUID → asset path (relative to the assets folder, `/`-separated).
#[derive(Resource, Default, Clone, Debug, PartialEq)]
pub struct AssetManifest {
    pub paths: HashMap<AssetUuid, String>,
}

pub const MANIFEST_FILE: &str = "asset_manifest.ron";

impl AssetManifest {
    pub fn path(&self, id: AssetUuid) -> Option<&str> {
        self.paths.get(&id).map(String::as_str)
    }
    pub fn save(&self, assets_dir: &std::path::Path) -> Result<(), String> {
        // Sorted output keeps the file diff-friendly.
        let sorted: std::collections::BTreeMap<String, String> = self
            .paths
            .iter()
            .map(|(k, v)| (k.uuid().to_string(), v.clone()))
            .collect();
        let text = ron::ser::to_string_pretty(
            &ManifestFile { assets: sorted },
            ron::ser::PrettyConfig::default(),
        )
        .map_err(|e| e.to_string())?;
        crate::fsio::write_atomic(assets_dir.join(MANIFEST_FILE), text).map_err(|e| e.to_string())
    }
}

#[derive(Serialize, Deserialize)]
struct ManifestFile {
    assets: std::collections::BTreeMap<String, String>,
}

impl<'de> Deserialize<'de> for ManifestShim {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let f = ManifestFile::deserialize(d)?;
        let mut paths = HashMap::default();
        for (k, v) in f.assets {
            let u = uuid::Uuid::parse_str(&k).map_err(serde::de::Error::custom)?;
            let (a, b) = u.as_u64_pair();
            paths.insert(AssetUuid(a, b), v);
        }
        Ok(ManifestShim(AssetManifest { paths }))
    }
}

struct ManifestShim(AssetManifest);

/// Parse the on-disk manifest format.
pub fn parse_manifest(text: &str) -> Result<AssetManifest, String> {
    ron::from_str::<ManifestShim>(text)
        .map(|s| s.0)
        .map_err(|e| e.to_string())
}

/// Load the manifest from `<assets>/asset_manifest.ron` (empty if missing).
pub fn load_manifest(assets_dir: &std::path::Path) -> AssetManifest {
    std::fs::read_to_string(assets_dir.join(MANIFEST_FILE))
        .ok()
        .and_then(|t| parse_manifest(&t).ok())
        .unwrap_or_default()
}

/// Reflect attribute telling editors which asset kind a field accepts:
/// `#[reflect(@AssetFilter("Texture"))] pub tex: Option<AssetUuid>`.
/// The string matches the editor's asset kind label (Texture, Model, Prefab…).
#[derive(Reflect, Clone, Copy, Debug)]
pub struct AssetFilter(pub &'static str);

/// Places an imported model (glTF/GLB scene) under this entity.
#[derive(Component, Reflect, Clone, Default, PartialEq)]
#[reflect(Component, Default, Clone, @crate::inspect::ComponentCategory("Rendering"))]
pub struct ModelInstance {
    #[reflect(@AssetFilter("Model"))]
    pub model: AssetUuid,
    /// Which glTF scene to spawn (usually 0).
    pub scene_index: usize,
}

/// Marks entities spawned *by* a [`ModelInstance`] (the glTF hierarchy).
/// They are derived data: never selected as scene objects, never saved.
#[derive(Component)]
pub struct ModelContent;

pub(crate) fn resolve_models(
    mut commands: Commands,
    manifest: Res<AssetManifest>,
    asset_server: Res<AssetServer>,
    all: Query<(Entity, &ModelInstance)>,
    changed: Query<Entity, Changed<ModelInstance>>,
    mut removed: RemovedComponents<ModelInstance>,
) {
    let refresh_all = manifest.is_changed();
    for (e, m) in &all {
        if !refresh_all && !changed.contains(e) {
            continue;
        }
        match manifest.path(m.model) {
            Some(path) => {
                let handle = asset_server
                    .load(GltfAssetLabel::Scene(m.scene_index).from_asset(path.to_string()));
                commands.entity(e).insert(WorldAssetRoot(handle));
            }
            None => {
                if !m.model.is_nil() {
                    warn!("ModelInstance on {e}: unknown asset {}", m.model.short());
                }
                commands.entity(e).remove::<WorldAssetRoot>();
            }
        }
    }
    for e in removed.read() {
        if let Ok(mut ec) = commands.get_entity(e) {
            ec.remove::<WorldAssetRoot>();
        }
    }
}

/// Tag glTF-spawned descendants so editors and snapshots can skip them.
pub(crate) fn tag_model_content(
    mut commands: Commands,
    new: Query<
        Entity,
        (
            Added<ChildOf>,
            Without<crate::SceneObject>,
            Without<ModelContent>,
        ),
    >,
    parents: Query<&ChildOf>,
    models: Query<(), With<ModelInstance>>,
) {
    for e in &new {
        // Walk up: content if the nearest scene object above is a ModelInstance.
        let mut cur = e;
        while let Ok(p) = parents.get(cur) {
            cur = p.parent();
            if models.contains(cur) {
                commands.entity(e).insert(ModelContent);
                break;
            }
        }
    }
}
