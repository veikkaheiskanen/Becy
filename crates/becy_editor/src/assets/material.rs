//! Editor side of material assets (`.mat.ron`, see [`becy_runtime::MaterialDesc`]).
//!
//! * **Create** — Asset Browser ▸ New Material, or *Extract to Material Asset*
//!   from an object's inline `SimpleMaterial`.
//! * **Edit** — the Asset Inspector edits the file through [`WriteMaterial`],
//!   an undoable command (slider drags merge into one step). Every edit is
//!   applied to the loaded `StandardMaterial` immediately, so the preview and
//!   every object using the material update live, then saved to disk.
//! * **Assign** — drop a material on an object (adds/sets [`MaterialRef`]).

use super::{AssetDatabase, AssetPipeline, db};
use crate::history::{self, CommandResult, EditorCommand, SetComponent};
use crate::state::*;
use becy_runtime::prelude::*;
use becy_runtime::{AssetManifest, AssetUuid, MaterialDesc, MaterialRef};
use bevy::image::ImageLoaderSettings;
use bevy::prelude::*;
use std::any::Any;
use std::path::PathBuf;

fn log(world: &World) -> ConsoleLog {
    world.resource::<ConsoleLog>().clone()
}

/// Write `desc` to a new file in `folder`. The sidecar is written up front
/// so the asset's id is known immediately (before the next scan).
pub fn create_material_asset(
    world: &mut World,
    folder: &str,
    stem: &str,
    desc: &MaterialDesc,
) -> Option<(String, AssetUuid)> {
    let root = world.resource::<AssetPipeline>().assets_dir.clone();
    let rel = super::unique_path(&root, folder, stem, ".mat.ron");
    let abs = root.join(&rel);
    let uuid = uuid::Uuid::new_v4();
    let result = desc.to_ron().and_then(|text| {
        if let Some(d) = abs.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        becy_runtime::fsio::write_durable(&abs, text).map_err(|e| e.to_string())?;
        db::write_meta(
            &abs,
            &db::AssetMeta {
                uuid,
                importer: "material".into(),
                settings: Default::default(),
            },
        )
    });
    world.resource_mut::<AssetPipeline>().mark_dirty();
    match result {
        Ok(()) => {
            let (a, b) = uuid.as_u64_pair();
            let id = AssetUuid(a, b);
            // Make the reference resolvable right away.
            world
                .resource_mut::<AssetManifest>()
                .paths
                .insert(id, rel.clone());
            Some((rel, id))
        }
        Err(e) => {
            log(world).error(format!("Create material failed: {e}"));
            None
        }
    }
}

/// The inline material of an object as a material asset description.
pub fn desc_from_simple(m: &SimpleMaterial) -> MaterialDesc {
    MaterialDesc {
        base_color: m.base_color,
        base_color_texture: m.base_color_texture,
        metallic: m.metallic,
        roughness: m.roughness,
        emissive: m.emissive,
        unlit: m.unlit,
        ..default()
    }
}

/// Use a material asset on an object (undoable).
pub fn assign_material(world: &mut World, target: Entity, material: AssetUuid) {
    let Some(id) = world.get::<EditorId>(target).copied() else {
        return;
    };
    match SetComponent::typed(world, id, MaterialRef { material }) {
        Ok(mut cmd) => {
            cmd.label = "Assign material".into();
            let _ = history::execute(world, cmd);
        }
        Err(e) => log(world).error(e),
    }
}

/// Turn an object's inline material into a shared asset and reference it.
/// The file is created on disk (not undone); the reference is one undo step.
pub fn extract_material(world: &mut World, target: Entity, folder: &str) -> Option<AssetUuid> {
    let Some(simple) = world.get::<SimpleMaterial>(target).cloned() else {
        log(world).error("The object has no inline material to extract");
        return None;
    };
    let name = world
        .get::<Name>(target)
        .map(|n| n.as_str().to_string())
        .unwrap_or_else(|| "Material".into());
    let (rel, id) = create_material_asset(world, folder, &name, &desc_from_simple(&simple))?;
    assign_material(world, target, id);
    log(world).info(format!("Extracted material to {rel}"));
    Some(id)
}

/// Apply a description to the loaded material asset now (live preview).
pub fn apply_live(world: &mut World, rel_path: &str, desc: &MaterialDesc) {
    let server = world.resource::<AssetServer>().clone();
    let Some(handle) = server.get_handle::<StandardMaterial>(rel_path.to_string()) else {
        return;
    };
    let manifest = world.resource::<AssetManifest>().clone();
    let mat = desc.build(|t, srgb| {
        let path = manifest.path(t)?.to_string();
        Some(
            server
                .load_builder()
                .with_settings(move |s: &mut ImageLoaderSettings| s.is_srgb = srgb)
                .load(path),
        )
    });
    let _ = world
        .resource_mut::<Assets<StandardMaterial>>()
        .insert(handle.id(), mat);
}

/// Undoable edit of a material file.
pub struct WriteMaterial {
    pub asset: AssetUuid,
    pub before: MaterialDesc,
    pub after: MaterialDesc,
}

impl WriteMaterial {
    fn write(&self, world: &mut World, desc: &MaterialDesc) -> CommandResult {
        let rel = world
            .resource::<AssetDatabase>()
            .get(self.asset)
            .map(|r| r.path.clone())
            .ok_or("the material asset no longer exists")?;
        let abs: PathBuf = world.resource::<AssetDatabase>().abs_path(&rel);
        becy_runtime::fsio::write_atomic(&abs, desc.to_ron()?)
            .map_err(|e| format!("{}: {e}", abs.display()))?;
        apply_live(world, &rel, desc);
        if let Some(mut st) = world.get_resource_mut::<MaterialEditorState>() {
            if st.asset == Some(self.asset) {
                st.desc = Some(desc.clone());
            }
        }
        world.resource_mut::<AssetPipeline>().mark_dirty();
        Ok(())
    }
}

impl EditorCommand for WriteMaterial {
    fn label(&self) -> String {
        "Edit material".into()
    }
    fn execute(&mut self, world: &mut World) -> CommandResult {
        let after = self.after.clone();
        self.write(world, &after)
    }
    fn undo(&mut self, world: &mut World) -> CommandResult {
        let before = self.before.clone();
        self.write(world, &before)
    }
    fn try_merge(&mut self, next: &dyn EditorCommand) -> bool {
        match next.as_any().downcast_ref::<WriteMaterial>() {
            Some(n) if n.asset == self.asset => {
                self.after = n.after.clone();
                true
            }
            _ => false,
        }
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// Edit a material file (undoable; continuous edits merge into one step).
/// Asset edits don't make the open scene dirty.
pub fn edit_material(
    world: &mut World,
    asset: AssetUuid,
    before: MaterialDesc,
    after: MaterialDesc,
) -> CommandResult {
    let dirty = world.get_resource::<EditorDocument>().map(|d| d.dirty);
    let r = history::execute_gesture(
        world,
        WriteMaterial {
            asset,
            before,
            after,
        },
    );
    if let (Some(d), Some(mut doc)) = (dirty, world.get_resource_mut::<EditorDocument>()) {
        doc.dirty = d;
    }
    r
}

/// The material being edited in the Asset Inspector (parsed file, cached).
#[derive(Resource, Default)]
pub struct MaterialEditorState {
    pub asset: Option<AssetUuid>,
    pub desc: Option<MaterialDesc>,
    /// Content hash the cached description was read from.
    hash: u64,
    pub error: Option<String>,
}

impl MaterialEditorState {
    /// (Re)load from disk when the selection or the file changed.
    pub fn sync(world: &mut World, asset: AssetUuid) {
        let Some(rec) = world.resource::<AssetDatabase>().get(asset).cloned() else {
            return;
        };
        let mut st = world
            .remove_resource::<MaterialEditorState>()
            .unwrap_or_default();
        if st.asset != Some(asset)
            || (st.hash != rec.hash && st.desc.is_none())
            || st.asset.is_none()
        {
            let abs = world.resource::<AssetDatabase>().abs_path(&rec.path);
            st.asset = Some(asset);
            st.hash = rec.hash;
            match std::fs::read_to_string(&abs)
                .map_err(|e| e.to_string())
                .and_then(|t| MaterialDesc::from_ron(&t))
            {
                Ok(d) => {
                    st.desc = Some(d);
                    st.error = None;
                }
                Err(e) => {
                    st.desc = None;
                    st.error = Some(e);
                }
            }
        } else if st.hash != rec.hash {
            // Changed on disk by someone else (or by us; then it parses the same).
            st.hash = rec.hash;
            let abs = world.resource::<AssetDatabase>().abs_path(&rec.path);
            if let Ok(d) = std::fs::read_to_string(&abs)
                .map_err(|e| e.to_string())
                .and_then(|t| MaterialDesc::from_ron(&t))
            {
                st.desc = Some(d);
                st.error = None;
            }
        }
        world.insert_resource(st);
    }
}
