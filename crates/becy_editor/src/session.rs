//! Reloading game code: rebuild the editor binary, then restart into it
//! with the session handed over.
//!
//! Rust code can't be swapped safely inside a running process (`TypeId`s,
//! vtables and static state change between builds; Bevy has no stable dylib
//! ABI). So the reload is a *process* restart with state transfer, the same
//! idea as Unity's domain reload:
//!
//! 1. `cargo build -p <editor package>` in the background (editor stays usable);
//! 2. on success, save the session: every open scene — **including unsaved
//!    changes** — to `Library/autosave/`, plus selection, camera, active
//!    scene, hidden/locked flags and prefab-edit mode, to `Library/session.ron`;
//! 3. start the new binary with `--restore-session` and exit;
//! 4. the new process restores everything; unsaved changes stay unsaved.

use crate::multiscene::{self, OpenScenes};
use crate::state::*;
use crate::viewport::EditorCamera;
use becy_runtime::EditorId;
use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const RESTORE_FLAG: &str = "--restore-session";

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct SavedScene {
    pub path: PathBuf,
    pub autosave: PathBuf,
    pub hidden: bool,
    pub locked: bool,
    pub active: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct SessionState {
    pub scenes: Vec<SavedScene>,
    pub dirty: bool,
    pub selection: Vec<(u64, u64)>,
    pub camera: Option<(Vec3, f32, f32, f32)>,
    pub return_to: Option<PathBuf>,
}

pub fn session_file(library: &Path) -> PathBuf {
    library.join("session.ron")
}

fn library(world: &World) -> PathBuf {
    crate::assets::pipeline::library_dir(&world.resource::<EditorDocument>().project_root)
}

/// Capture the session (writes scene autosaves). Must be in Edit mode.
pub fn save_session(world: &mut World) -> Result<PathBuf, String> {
    if !crate::ops::is_editing(world) || crate::runtime_host::primary(world).is_some() {
        crate::ops::stop(world);
    }
    let lib = library(world);
    let autosave = lib.join("autosave");
    std::fs::create_dir_all(&autosave).map_err(|e| e.to_string())?;
    // Keep the primary path in sync with the document.
    let primary_path = world.resource::<EditorDocument>().scene_path.clone();
    world.resource_mut::<OpenScenes>().scenes[0].path = primary_path;
    let open = world.resource::<OpenScenes>().scenes.clone();
    let active = world.resource::<OpenScenes>().active;
    let registry = world.resource::<AppTypeRegistry>().clone();
    let mut scenes = Vec::new();
    for (i, sc) in open.iter().enumerate() {
        let dw = multiscene::scene_content(world, sc.handle, i == 0);
        let file = autosave.join(format!("scene_{i}.scn.ron"));
        let text = dw.serialize(&registry.read()).map_err(|e| e.to_string())?;
        becy_runtime::fsio::write_atomic(&file, text).map_err(|e| e.to_string())?;
        scenes.push(SavedScene {
            path: sc.path.clone(),
            autosave: file,
            hidden: sc.hidden,
            locked: sc.locked,
            active: sc.handle == active,
        });
    }
    let state = capture(world, scenes);
    let path = session_file(&lib);
    let text = ron::ser::to_string_pretty(&state, ron::ser::PrettyConfig::default())
        .map_err(|e| e.to_string())?;
    becy_runtime::fsio::write_atomic(&path, text).map_err(|e| e.to_string())?;
    Ok(path)
}

/// The session around `scenes`: selection, camera and document state.
pub fn capture(world: &mut World, scenes: Vec<SavedScene>) -> SessionState {
    let camera = world
        .query::<&EditorCamera>()
        .iter(world)
        .next()
        .map(|c| (c.focus, c.distance, c.yaw, c.pitch));
    SessionState {
        scenes,
        dirty: world.resource::<EditorDocument>().dirty,
        selection: world
            .resource::<Selection>()
            .ids()
            .iter()
            .map(|i| (i.0, i.1))
            .collect(),
        camera,
        return_to: world.resource::<EditorDocument>().return_to.clone(),
    }
}

/// Restore a session saved by [`save_session`] (consumes the file).
pub fn restore_session(world: &mut World) -> Result<(), String> {
    let path = session_file(&library(world));
    let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let state: SessionState = ron::from_str(&text).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&path);
    apply(world, &state)?;
    world
        .resource::<ConsoleLog>()
        .info("Reloaded with the new game code — session restored");
    Ok(())
}

/// Open a captured session's scenes and put its state back.
pub fn apply(world: &mut World, state: &SessionState) -> Result<(), String> {
    let Some((first, rest)) = state.scenes.split_first() else {
        return Err("empty session".into());
    };
    crate::ops::open_scene(world, &first.autosave);
    if world.resource::<EditorDocument>().scene_path != first.autosave {
        // Not opened (the reason is in the console): the open document must
        // not take over the session's path, or a save would overwrite it.
        return Err(format!("{} could not be opened", first.autosave.display()));
    }
    // The document is the original file, not the autosave.
    {
        let mut doc = world.resource_mut::<EditorDocument>();
        doc.scene_path = first.path.clone();
        doc.scene_path_input = first.path.display().to_string();
        doc.return_to = state.return_to.clone();
    }
    world.resource_mut::<OpenScenes>().scenes[0].path = first.path.clone();
    let mut handles = vec![world.resource::<OpenScenes>().primary()];
    for sc in rest {
        let h = multiscene::open_additive(world, &sc.autosave)?;
        world.resource_mut::<OpenScenes>().get_mut(h).unwrap().path = sc.path.clone();
        handles.push(h);
    }
    for (sc, h) in state.scenes.iter().zip(&handles) {
        let mut scenes = world.resource_mut::<OpenScenes>();
        if let Some(s) = scenes.get_mut(*h) {
            s.hidden = sc.hidden;
            s.locked = sc.locked;
        }
        if sc.active {
            scenes.active = *h;
        }
    }
    world.resource_mut::<Selection>().set_many(
        state
            .selection
            .iter()
            .map(|(a, b)| EditorId(*a, *b))
            .collect(),
    );
    if let Some((focus, distance, yaw, pitch)) = state.camera {
        if let Some(mut cam) = world.query::<&mut EditorCamera>().iter_mut(world).next() {
            *cam = EditorCamera {
                focus,
                distance,
                yaw,
                pitch,
                ..default()
            };
        }
    }
    world.resource_mut::<EditorDocument>().dirty = state.dirty;
    crate::history::clear(world);
    Ok(())
}

/// Is this process a restart that should restore a session?
pub fn restore_requested() -> bool {
    std::env::args().any(|a| a == RESTORE_FLAG)
}

/// Start the reload: build the editor package; continues in [`on_editor_built`].
pub fn request_reload(world: &mut World) {
    world.resource_mut::<ReloadState>().pending = true;
    crate::rust::cargo::run(world, crate::rust::cargo::CargoCommand::BuildEditor);
}

#[derive(Resource, Default)]
pub struct ReloadState {
    pub pending: bool,
    /// Set by tests: save the session but don't actually restart.
    pub dry_run: bool,
}

/// The editor binary was rebuilt successfully.
pub fn on_editor_built(world: &mut World) {
    if !std::mem::take(&mut world.resource_mut::<ReloadState>().pending) {
        return;
    }
    if let Some(mut ev) = world.get_resource_mut::<crate::rust::cargo::SourceEvents>() {
        ev.code_changed = false;
    }
    match save_session(world) {
        Ok(_) if world.resource::<ReloadState>().dry_run => {}
        Ok(_) => {
            let exe = std::env::current_exe().map_err(|e| e.to_string());
            let root = world.resource::<EditorDocument>().project_root.clone();
            match exe.and_then(|exe| {
                std::process::Command::new(exe)
                    .arg(&root)
                    .arg(RESTORE_FLAG)
                    .spawn()
                    .map_err(|e| e.to_string())
            }) {
                Ok(_) => {
                    world.write_message(AppExit::Success);
                }
                Err(e) => world
                    .resource::<ConsoleLog>()
                    .error(format!("Could not restart the editor: {e}")),
            }
        }
        Err(e) => world
            .resource::<ConsoleLog>()
            .error(format!("Could not save the session for reload: {e}")),
    }
}
