//! Multi-scene editing: several scene files open at once (additive), like
//! Unity's multi-scene setup or Godot's sub-scenes — e.g. `Level` +
//! `Lighting` + `Gameplay` edited together, saved to separate files.
//!
//! Every scene object carries an editor-only [`SceneMember`] (a session
//! handle, not saved to files) saying which open scene it belongs to.
//! New objects go into the *active* scene. Scenes can be hidden (not drawn,
//! not pickable) or locked (not pickable or editable) without changing their
//! data. The first scene is the *primary* document (`EditorDocument`).

use crate::state::*;
use becy_runtime::prelude::*;
use becy_runtime::{SceneMetadata, SceneObject, persistence_filter, scene_io};
use bevy::camera::visibility::{ViewVisibility, VisibilitySystems};
use bevy::prelude::*;
use bevy::world_serialization::{DynamicWorld, DynamicWorldBuilder};
use std::path::{Path, PathBuf};

/// Which open scene an object belongs to (editor session handle).
#[derive(Component, Reflect, Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
#[reflect(Component, Default, Clone)]
pub struct SceneMember(pub u32);

#[derive(Clone, Debug, PartialEq)]
pub struct OpenScene {
    pub handle: u32,
    pub path: PathBuf,
    pub hidden: bool,
    pub locked: bool,
}

impl OpenScene {
    pub fn name(&self) -> String {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().trim_end_matches(".scn.ron").to_string())
            .unwrap_or_default()
    }
}

#[derive(Resource, Debug)]
pub struct OpenScenes {
    /// `scenes[0]` is the primary document.
    pub scenes: Vec<OpenScene>,
    pub active: u32,
    next: u32,
}

impl Default for OpenScenes {
    fn default() -> Self {
        Self {
            scenes: vec![OpenScene {
                handle: 1,
                path: PathBuf::new(),
                hidden: false,
                locked: false,
            }],
            active: 1,
            next: 2,
        }
    }
}

impl OpenScenes {
    pub fn primary(&self) -> u32 {
        self.scenes[0].handle
    }
    pub fn get(&self, h: u32) -> Option<&OpenScene> {
        self.scenes.iter().find(|s| s.handle == h)
    }
    pub fn get_mut(&mut self, h: u32) -> Option<&mut OpenScene> {
        self.scenes.iter_mut().find(|s| s.handle == h)
    }
    pub fn is_hidden(&self, h: u32) -> bool {
        self.get(h).is_some_and(|s| s.hidden)
    }
    pub fn is_locked(&self, h: u32) -> bool {
        self.get(h).is_some_and(|s| s.locked)
    }
    /// Does `path` belong to an open scene?
    pub fn by_path(&self, path: &Path) -> Option<u32> {
        self.scenes
            .iter()
            .find(|s| s.path == path)
            .map(|s| s.handle)
    }
}

pub struct MultiScenePlugin;

impl Plugin for MultiScenePlugin {
    fn build(&self, app: &mut App) {
        app.register_type::<SceneMember>()
            .init_resource::<OpenScenes>();
        app.world_mut().add_observer(assign_new_objects);
        app.add_systems(
            PostUpdate,
            hide_hidden_scenes.after(VisibilitySystems::CheckVisibility),
        );
    }
}

/// New scene objects join the active scene.
fn assign_new_objects(
    ev: On<Add<SceneObject>>,
    members: Query<(), With<SceneMember>>,
    scenes: Res<OpenScenes>,
    mut commands: Commands,
) {
    if !members.contains(ev.entity) {
        let active = scenes.active;
        commands
            .entity(ev.entity)
            .try_insert_if_new(SceneMember(active));
    }
}

/// The scene an entity belongs to (walks up through glTF content etc.).
pub fn scene_of(world: &World, mut e: Entity) -> Option<u32> {
    loop {
        if let Some(m) = world.get::<SceneMember>(e) {
            return Some(m.0);
        }
        e = world.get::<ChildOf>(e)?.parent();
    }
}

/// Hidden scenes stay in the World but aren't drawn.
fn hide_hidden_scenes(
    scenes: Res<OpenScenes>,
    mut q: Query<(Entity, &mut ViewVisibility)>,
    members: Query<&SceneMember>,
    parents: Query<&ChildOf>,
) {
    if !scenes.scenes.iter().any(|s| s.hidden) {
        return;
    }
    for (e, mut vv) in &mut q {
        let mut cur = e;
        let member = loop {
            if let Ok(m) = members.get(cur) {
                break Some(m.0);
            }
            match parents.get(cur) {
                Ok(p) => cur = p.parent(),
                Err(_) => break None,
            }
        };
        if member.is_some_and(|m| scenes.is_hidden(m)) {
            *vv = ViewVisibility::HIDDEN;
        }
    }
}

/// Can the user pick / edit this entity? (Not in a hidden or locked scene.)
pub fn is_editable(world: &World, e: Entity) -> bool {
    let Some(scenes) = world.get_resource::<OpenScenes>() else {
        return true;
    };
    scene_of(world, e).is_none_or(|h| !scenes.is_hidden(h) && !scenes.is_locked(h))
}

/// After opening a single scene: everything belongs to the primary scene.
pub fn reset_to_single(world: &mut World, path: &Path) {
    let mut scenes = OpenScenes::default();
    scenes.scenes[0].path = path.to_path_buf();
    let primary = scenes.primary();
    world.insert_resource(scenes);
    let ents: Vec<Entity> = world
        .query_filtered::<Entity, With<SceneObject>>()
        .iter(world)
        .collect();
    for e in ents {
        world.entity_mut(e).insert(SceneMember(primary));
    }
}

fn log(world: &World) -> ConsoleLog {
    world.resource::<ConsoleLog>().clone()
}

/// Open another scene file next to the ones already open.
pub fn open_additive(world: &mut World, path: &Path) -> Result<u32, String> {
    if world.resource::<OpenScenes>().by_path(path).is_some() {
        return Err(format!("{} is already open", path.display()));
    }
    if !crate::ops::is_editing(world) {
        return Err("stop Play mode before opening scenes".into());
    }
    let scene = scene_io::read_scene(world, path)?;
    let handle = {
        let mut s = world.resource_mut::<OpenScenes>();
        let h = s.next;
        s.next += 1;
        s.scenes.push(OpenScene {
            handle: h,
            path: path.to_path_buf(),
            hidden: false,
            locked: false,
        });
        h
    };
    // Spawned objects join the new scene (set before the observer's deferred insert).
    let previous_active = std::mem::replace(&mut world.resource_mut::<OpenScenes>().active, handle);
    let spawned = becy_runtime::write_scene(world, &scene);
    world.flush();
    world.resource_mut::<OpenScenes>().active = previous_active;
    let spawned = spawned?;
    for e in &spawned {
        if world.get::<SceneObject>(*e).is_some() {
            world.entity_mut(*e).insert(SceneMember(handle));
        }
    }
    if world.contains_resource::<crate::prefabs::PrefabCache>()
        && world.contains_resource::<AssetServer>()
    {
        crate::prefabs::resync_all(world, true);
    }
    log(world).info(format!("Opened {} (additive)", path.display()));
    Ok(handle)
}

/// Close an additive scene (its objects leave the World). Not undoable.
pub fn unload(world: &mut World, handle: u32) -> Result<(), String> {
    let primary = world.resource::<OpenScenes>().primary();
    if handle == primary {
        return Err("the primary scene can't be unloaded (open another scene instead)".into());
    }
    let members: Vec<Entity> = world
        .query::<(Entity, &SceneMember)>()
        .iter(world)
        .filter(|(_, m)| m.0 == handle)
        .map(|(e, _)| e)
        .collect();
    for e in members {
        if let Ok(ec) = world.get_entity_mut(e) {
            ec.despawn();
        }
    }
    let mut s = world.resource_mut::<OpenScenes>();
    s.scenes.retain(|x| x.handle != handle);
    if s.active == handle {
        s.active = s.primary();
    }
    world.resource_mut::<Selection>().clear();
    crate::history::clear(world);
    Ok(())
}

/// The file content for one open scene: its members, without editor-only data.
pub fn scene_content(world: &mut World, handle: u32, with_metadata: bool) -> DynamicWorld {
    let mut dw = scene_extract(world, handle, with_metadata);
    let registry = world.resource::<AppTypeRegistry>().clone();
    scene_io::strip_unserializable(&mut dw, &registry.read());
    dw
}

/// [`scene_content`] before components that can't be saved are dropped (the
/// slow part, which needs no world).
pub fn scene_extract(world: &mut World, handle: u32, with_metadata: bool) -> DynamicWorld {
    let ents: Vec<Entity> = world
        .query::<(Entity, &SceneMember, &SceneObject)>()
        .iter(world)
        .filter(|(_, m, _)| m.0 == handle)
        .map(|(e, _, _)| e)
        .collect();
    let registry = world.resource::<AppTypeRegistry>().clone();
    let reg = registry.read();
    let mut dw = DynamicWorldBuilder::from_world(world, &reg)
        .with_component_filter(persistence_filter().deny::<SceneMember>())
        .deny_all_resources()
        .extract_entities(ents.into_iter())
        .build();
    becy_runtime::order_by_hierarchy(world, &mut dw);
    // Children parented to an object of another scene become roots in this file.
    let in_file: std::collections::HashSet<Entity> = dw.entities.iter().map(|d| d.entity).collect();
    for d in &mut dw.entities {
        if world
            .get::<ChildOf>(d.entity)
            .is_some_and(|p| !in_file.contains(&p.parent()))
        {
            d.components.retain(|c| {
                c.get_represented_type_info().map(|t| t.type_id())
                    != Some(std::any::TypeId::of::<ChildOf>())
            });
        }
    }
    if with_metadata {
        if let Some(meta) = world.get_resource::<SceneMetadata>() {
            let mut meta = meta.clone();
            meta.editor_version = env!("CARGO_PKG_VERSION").to_string();
            dw.resources.push(Box::new(meta));
        }
        // The primary scene carries the environment (lighting, fog, post-processing).
        if let Some(env) = world.get_resource::<becy_runtime::SceneEnvironment>() {
            dw.resources.push(Box::new(env.clone()));
        }
        if let Some(physics) = world.get_resource::<becy_runtime::PhysicsSettings>() {
            dw.resources.push(Box::new(physics.clone()));
        }
        if let Some(mixer) = world.get_resource::<becy_runtime::AudioMixer>() {
            dw.resources.push(Box::new(mixer.clone()));
        }
    }
    dw
}

/// Save every open scene to its own file. The primary scene's path comes
/// from `EditorDocument::scene_path` (so "Save As" works).
pub fn save_all(world: &mut World) -> Result<usize, String> {
    // Never save a previewed pose.
    crate::animation::end_preview(world);
    let primary_path = world.resource::<EditorDocument>().scene_path.clone();
    {
        let mut s = world.resource_mut::<OpenScenes>();
        s.scenes[0].path = primary_path;
    }
    let scenes: Vec<OpenScene> = world.resource::<OpenScenes>().scenes.clone();
    let registry = world.resource::<AppTypeRegistry>().clone();
    for (i, sc) in scenes.iter().enumerate() {
        let dw = scene_content(world, sc.handle, i == 0);
        let text = dw
            .serialize(&registry.read())
            .map_err(|e| format!("{}: {e}", sc.path.display()))?;
        if let Some(dir) = sc.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        becy_runtime::fsio::write_durable(&sc.path, text)
            .map_err(|e| format!("{}: {e}", sc.path.display()))?;
    }
    Ok(scenes.len())
}

/// Move objects (with descendants) into another open scene (undoable).
pub fn move_to_scene(world: &mut World, entities: &[Entity], handle: u32) {
    crate::history::begin(world, "Move to scene");
    for root in entities {
        let mut subtree = Vec::new();
        crate::ops::descendants(world, *root, &mut subtree);
        for e in subtree {
            let Some(id) = world.get::<EditorId>(e).copied() else {
                continue;
            };
            if world.get::<SceneObject>(e).is_none() {
                continue;
            }
            // A moved root leaves its parent if that parent stays behind.
            if e == *root {
                if let Some(parent) = world.get::<ChildOf>(e).map(|p| p.parent()) {
                    if scene_of(world, parent) != Some(handle) {
                        let _ =
                            crate::history::execute(world, crate::history::Reparent::new(id, None));
                    }
                }
            }
            if let Ok(cmd) = crate::history::SetComponent::typed(world, id, SceneMember(handle)) {
                let _ = crate::history::execute(world, cmd);
            }
        }
    }
    crate::history::commit(world);
}

/// What the scene tab strip asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum TabAction {
    Activate(u32),
    ToggleHidden(u32),
    ToggleLocked(u32),
    Unload(u32),
    OpenAdditive(PathBuf),
}

/// Apply a tab action (errors go to the console).
pub fn apply_tab_action(world: &mut World, action: TabAction) {
    let result = match action {
        TabAction::Activate(h) => {
            world.resource_mut::<OpenScenes>().active = h;
            Ok(())
        }
        TabAction::ToggleHidden(h) => {
            if let Some(s) = world.resource_mut::<OpenScenes>().get_mut(h) {
                s.hidden = !s.hidden;
            }
            Ok(())
        }
        TabAction::ToggleLocked(h) => {
            if let Some(s) = world.resource_mut::<OpenScenes>().get_mut(h) {
                s.locked = !s.locked;
            }
            Ok(())
        }
        // Route through the document guard: an additive scene can hold unsaved edits.
        TabAction::Unload(h) => {
            crate::scene_ops::request(world, crate::scene_ops::SceneAction::Unload(h));
            Ok(())
        }
        TabAction::OpenAdditive(p) => open_additive(world, &p).map(|_| ()),
    };
    if let Err(e) = result {
        world.resource::<ConsoleLog>().error(e);
    }
}

/// Scene tabs: one per open scene (the active one highlighted). Click to
/// make it active (new objects go there), ✖ to unload an additive scene,
/// right-click for visibility and locking, + to open a scene additively.
pub fn scene_tabs_ui(world: &mut World, ui: &mut bevy_egui::egui::Ui) {
    use bevy_egui::egui;
    let (scenes, active, primary) = {
        let s = world.resource::<OpenScenes>();
        (s.scenes.clone(), s.active, s.primary())
    };
    let dirty = world.resource::<EditorDocument>().dirty;
    let mut action = None;
    ui.horizontal_wrapped(|ui| {
        for sc in &scenes {
            let mut label = sc.name();
            if label.is_empty() {
                label = "Untitled".into();
            }
            if sc.handle == primary && dirty {
                label.push_str(" •");
            }
            let mut text = egui::RichText::new(format!("{}  {label}", crate::icons::FILM_SLATE));
            if sc.hidden {
                text = text.color(crate::theme::muted()).italics();
            }
            if sc.locked {
                text = egui::RichText::new(format!("{}  {label}", crate::icons::LOCK));
            }
            let r = ui
                .selectable_label(sc.handle == active, text)
                .on_hover_text(format!(
                    "{}{}{}\nClick: make active (new objects go here) · right-click: more",
                    sc.path.display(),
                    if sc.handle == primary {
                        "\nPrimary scene"
                    } else {
                        "\nAdditive scene"
                    },
                    if sc.hidden { " · hidden" } else { "" }
                ));
            if r.clicked() {
                action = Some(TabAction::Activate(sc.handle));
            }
            r.context_menu(|ui| {
                if ui.button("Set active").clicked() {
                    action = Some(TabAction::Activate(sc.handle));
                    ui.close();
                }
                if ui.button(if sc.hidden { "Show" } else { "Hide" }).clicked() {
                    action = Some(TabAction::ToggleHidden(sc.handle));
                    ui.close();
                }
                if ui
                    .button(if sc.locked { "Unlock" } else { "Lock" })
                    .clicked()
                {
                    action = Some(TabAction::ToggleLocked(sc.handle));
                    ui.close();
                }
                if sc.handle != primary && ui.button("Unload").clicked() {
                    action = Some(TabAction::Unload(sc.handle));
                    ui.close();
                }
            });
            if sc.handle != primary
                && ui
                    .small_button(crate::icons::X)
                    .on_hover_text("Unload this scene")
                    .clicked()
            {
                action = Some(TabAction::Unload(sc.handle));
            }
            ui.separator();
        }
        let open: Vec<PathBuf> = scenes.iter().map(|s| s.path.clone()).collect();
        let candidates: Vec<(String, PathBuf)> = world
            .get_resource::<crate::assets::AssetDatabase>()
            .map(|db| {
                let mut v: Vec<(String, PathBuf)> = db
                    .records()
                    .filter(|r| r.kind == crate::assets::AssetKind::Scene)
                    .map(|r| (r.path.clone(), db.abs_path(&r.path)))
                    .filter(|(_, p)| !open.contains(p))
                    .collect();
                v.sort();
                v
            })
            .unwrap_or_default();
        ui.menu_button(crate::icons::PLUS, |ui| {
            if candidates.is_empty() {
                ui.label(egui::RichText::new("No other scenes in the project").weak());
            }
            for (rel, abs) in &candidates {
                if ui.button(rel).clicked() {
                    action = Some(TabAction::OpenAdditive(abs.clone()));
                    ui.close();
                }
            }
        })
        .response
        .on_hover_text("Open a scene additively");
    });
    if let Some(a) = action {
        apply_tab_action(world, a);
    }
}
