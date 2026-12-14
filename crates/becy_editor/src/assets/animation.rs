//! Editor side of animation clips (`.anim.ron`, [`ClipDesc`]).
//!
//! * **Create**: Asset Browser ▸ New ▸ Animation Clip, or *New clip* in the
//!   Animation panel.
//! * **Edit**: every change goes through [`WriteClip`], an undoable command
//!   (consecutive edits of one clip, e.g. dragging a key, merge into one
//!   step). It writes the file and replaces the loaded clip asset, so a
//!   running animator picks the change up immediately.

use super::{AssetDatabase, AssetPipeline, db};
use crate::history::{self, CommandResult, EditorCommand};
use crate::state::*;
use becy_runtime::animation::ClipDesc;
use becy_runtime::{AssetManifest, AssetUuid};
use bevy::prelude::*;
use std::any::Any;

/// Write a new clip in `folder` (sidecar up front, so its id is known at once).
pub fn create_clip_asset(
    world: &mut World,
    folder: &str,
    stem: &str,
    desc: &ClipDesc,
) -> Option<(String, AssetUuid)> {
    let root = world.resource::<AssetPipeline>().assets_dir.clone();
    let rel = super::unique_path(&root, folder, stem, ".anim.ron");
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
                importer: "animation".into(),
                settings: Default::default(),
            },
        )
    });
    world.resource_mut::<AssetPipeline>().mark_dirty();
    match result {
        Ok(()) => {
            let (a, b) = uuid.as_u64_pair();
            let id = AssetUuid(a, b);
            world
                .resource_mut::<AssetManifest>()
                .paths
                .insert(id, rel.clone());
            Some((rel, id))
        }
        Err(e) => {
            world
                .resource::<ConsoleLog>()
                .error(format!("Create animation clip failed: {e}"));
            None
        }
    }
}

/// Path of a clip asset (assets-relative).
pub fn clip_path(world: &World, id: AssetUuid) -> Option<String> {
    world
        .resource::<AssetManifest>()
        .path(id)
        .map(str::to_string)
}

/// Read a clip from disk.
pub fn read_clip(world: &World, id: AssetUuid) -> Result<ClipDesc, String> {
    let rel = clip_path(world, id).ok_or("unknown clip asset")?;
    let abs = world.resource::<AssetPipeline>().assets_dir.join(&rel);
    let text = std::fs::read_to_string(&abs).map_err(|e| format!("{}: {e}", abs.display()))?;
    ClipDesc::from_ron(&text)
}

/// Undoable edit of a clip file.
pub struct WriteClip {
    pub asset: AssetUuid,
    pub before: ClipDesc,
    pub after: ClipDesc,
    pub label: String,
}

impl WriteClip {
    fn write(&self, world: &mut World, desc: &ClipDesc) -> CommandResult {
        let rel = clip_path(world, self.asset).ok_or("the clip asset no longer exists")?;
        let abs = world.resource::<AssetPipeline>().assets_dir.join(&rel);
        becy_runtime::fsio::write_atomic(&abs, desc.to_ron()?)
            .map_err(|e| format!("{}: {e}", abs.display()))?;
        // Live: replace the loaded clip (recompiled for running animators).
        let server = world.resource::<AssetServer>().clone();
        if let Some(h) = server.get_handle::<ClipDesc>(rel.clone()) {
            let _ = world
                .resource_mut::<Assets<ClipDesc>>()
                .insert(h.id(), desc.clone());
        }
        let hash = record_hash(world, self.asset);
        world
            .get_resource_or_insert_with(ClipCache::default)
            .0
            .insert(self.asset, (hash, desc.clone()));
        world.resource_mut::<AssetPipeline>().mark_dirty();
        Ok(())
    }
}

impl EditorCommand for WriteClip {
    fn label(&self) -> String {
        self.label.clone()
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
        match next.as_any().downcast_ref::<WriteClip>() {
            Some(n) if n.asset == self.asset && n.label == self.label => {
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

/// Clips as last read or written by the editor, with the database hash seen
/// at that time; a different hash means the file changed on disk.
#[derive(Resource, Default)]
pub struct ClipCache(pub std::collections::HashMap<AssetUuid, (u64, ClipDesc)>);

fn record_hash(world: &World, id: AssetUuid) -> u64 {
    world
        .get_resource::<AssetDatabase>()
        .and_then(|db| db.get(id))
        .map(|r| r.hash)
        .unwrap_or(0)
}

/// The editor's view of a clip (cached; re-read when the file changed on disk).
pub fn clip(world: &mut World, id: AssetUuid) -> Result<ClipDesc, String> {
    let hash = record_hash(world, id);
    if let Some((h, c)) = world.get_resource::<ClipCache>().and_then(|c| c.0.get(&id)) {
        if *h == hash {
            return Ok(c.clone());
        }
    }
    let desc = read_clip(world, id)?;
    world
        .get_resource_or_insert_with(ClipCache::default)
        .0
        .insert(id, (hash, desc.clone()));
    Ok(desc)
}

/// Edit a clip (undoable). `gesture` merges continuous edits (dragging keys)
/// into one step. Asset edits don't make the open scene dirty.
pub fn edit_clip(
    world: &mut World,
    asset: AssetUuid,
    before: ClipDesc,
    after: ClipDesc,
    label: &str,
    gesture: bool,
) -> CommandResult {
    if before == after {
        return Ok(());
    }
    let dirty = world.get_resource::<EditorDocument>().map(|d| d.dirty);
    let cmd = WriteClip {
        asset,
        before,
        after,
        label: label.to_string(),
    };
    let r = if gesture {
        history::execute_gesture(world, cmd)
    } else {
        history::execute(world, cmd)
    };
    if let (Some(d), Some(mut doc)) = (dirty, world.get_resource_mut::<EditorDocument>()) {
        doc.dirty = d;
    }
    r
}
