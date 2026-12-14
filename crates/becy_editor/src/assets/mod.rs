//! Asset database, import pipeline, file operations and previews.
//!
//! The submodules follow the pipeline: discovery, import, database, then preview.

pub mod animation;
pub mod db;
pub mod importers;
pub mod material;
pub mod model_settings;
pub mod pipeline;
pub mod preview;
pub mod texture_settings;

pub use db::{AssetChange, AssetDatabase, AssetKind, AssetRecord, ImportStatus};
pub use importers::{AssetImporter, ImporterRegistry};
pub use pipeline::AssetPipeline;

use crate::history::{self, SetComponent, SpawnObjects};
use crate::state::*;
use becy_runtime::prelude::*;
use becy_runtime::{AssetManifest, AssetUuid, ModelInstance};
use bevy::prelude::*;
use bevy_egui::egui;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub struct EditorAssetsPlugin;

impl Plugin for EditorAssetsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ImporterRegistry>()
            .init_resource::<ThumbnailCache>()
            .init_resource::<AssetSelection>()
            .add_systems(PreStartup, (pipeline::setup, load_prefs).chain())
            .add_systems(
                Update,
                (
                    pipeline::poll_watcher,
                    pipeline::drive_scans,
                    pipeline::drive_imports,
                    save_prefs_if_changed,
                )
                    .chain(),
            )
            .add_plugins(preview::PreviewPlugin);
    }
}

// ---------------------------------------------------------------- selection

/// The asset shown in the Inspector. Selecting a scene object takes the
/// Inspector back (detected by comparing against `entity_selection_seen`).
#[derive(Resource, Default)]
pub struct AssetSelection {
    pub selected: Option<AssetUuid>,
    pub inspect: bool,
    pub entity_selection_seen: Vec<EditorId>,
    pub renaming: Option<(AssetUuid, String)>,
    pub folder: String,
}

impl AssetSelection {
    pub fn select(&mut self, id: AssetUuid, current_entities: &[EditorId]) {
        self.selected = Some(id);
        self.inspect = true;
        self.entity_selection_seen = current_entities.to_vec();
    }
}

// ---------------------------------------------------------------- preferences

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, Debug)]
pub enum ViewMode {
    #[default]
    Grid,
    List,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, Debug)]
pub enum SortKey {
    #[default]
    Name,
    Kind,
    Size,
    Modified,
}

/// Per-project editor preferences, persisted in `Library/editor_prefs.ron`.
#[derive(Resource, Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(default)]
pub struct EditorPrefs {
    /// Command to open source files; `{file}`, `{line}`, `{col}` are replaced.
    /// Empty = auto-detect (VS Code, Zed, Sublime, RustRover, else the OS).
    pub code_editor: Option<String>,
    pub favorites: Vec<AssetUuid>,
    pub recent_assets: Vec<AssetUuid>,
    pub recent_scenes: Vec<String>,
    pub view: ViewMode,
    pub sort: SortKey,
    pub sort_descending: bool,
    pub thumb_size: f32,
    /// Saved scene-view cameras before they became per scene (fallback).
    pub view_bookmarks: Vec<Option<crate::viewport::ViewBookmark>>,
    /// Saved scene-view cameras (Alt+1…4) per scene (path relative to the project).
    pub scene_bookmarks:
        std::collections::BTreeMap<String, Vec<Option<crate::viewport::ViewBookmark>>>,
}

impl EditorPrefs {
    /// The bookmark slots of a scene (the old project-wide ones if it has none).
    pub fn bookmarks_for(&self, scene: &str) -> &[Option<crate::viewport::ViewBookmark>] {
        self.scene_bookmarks
            .get(scene)
            .map(|v| v.as_slice())
            .unwrap_or(&self.view_bookmarks)
    }
    pub fn bookmark(&self, scene: &str, slot: u8) -> Option<crate::viewport::ViewBookmark> {
        self.bookmarks_for(scene)
            .get(slot as usize)
            .copied()
            .flatten()
    }
    pub fn set_bookmark(&mut self, scene: &str, slot: u8, b: crate::viewport::ViewBookmark) {
        let fallback = self.view_bookmarks.clone();
        let v = self
            .scene_bookmarks
            .entry(scene.to_string())
            .or_insert(fallback);
        if v.len() <= slot as usize {
            v.resize(slot as usize + 1, None);
        }
        v[slot as usize] = Some(b);
    }
}

impl Default for EditorPrefs {
    fn default() -> Self {
        Self {
            code_editor: None,
            favorites: Vec::new(),
            recent_assets: Vec::new(),
            recent_scenes: Vec::new(),
            view: ViewMode::Grid,
            sort: SortKey::Name,
            sort_descending: false,
            thumb_size: 72.0,
            view_bookmarks: Vec::new(),
            scene_bookmarks: Default::default(),
        }
    }
}

impl EditorPrefs {
    pub fn touch_asset(&mut self, id: AssetUuid) {
        self.recent_assets.retain(|x| *x != id);
        self.recent_assets.insert(0, id);
        self.recent_assets.truncate(20);
    }
    pub fn touch_scene(&mut self, rel: &str) {
        self.recent_scenes.retain(|x| x != rel);
        self.recent_scenes.insert(0, rel.to_string());
        self.recent_scenes.truncate(10);
    }
    pub fn toggle_favorite(&mut self, id: AssetUuid) {
        if let Some(i) = self.favorites.iter().position(|x| *x == id) {
            self.favorites.remove(i);
        } else {
            self.favorites.push(id);
        }
    }
}

#[derive(Resource, Default)]
struct SavedPrefs(Option<EditorPrefs>);

fn prefs_path(world: &World) -> PathBuf {
    world
        .resource::<AssetPipeline>()
        .library
        .join("editor_prefs.ron")
}

fn load_prefs(world: &mut World) {
    let prefs: EditorPrefs = std::fs::read_to_string(prefs_path(world))
        .ok()
        .and_then(|t| ron::from_str(&t).ok())
        .unwrap_or_default();
    world.insert_resource(SavedPrefs(Some(prefs.clone())));
    world.insert_resource(prefs);
}

fn save_prefs_if_changed(world: &mut World) {
    let prefs = world.resource::<EditorPrefs>().clone();
    if world.resource::<SavedPrefs>().0.as_ref() == Some(&prefs) {
        return;
    }
    let path = prefs_path(world);
    let result = ron::ser::to_string_pretty(&prefs, ron::ser::PrettyConfig::default())
        .map_err(|e| e.to_string())
        .and_then(|t| {
            if let Some(d) = path.parent() {
                std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
            }
            becy_runtime::fsio::write_atomic(&path, t).map_err(|e| e.to_string())
        });
    if let Err(e) = result {
        world.resource::<ConsoleLog>().push(
            LogLevel::Warn,
            "editor",
            format!("Could not save preferences: {e}"),
        );
    }
    world.resource_mut::<SavedPrefs>().0 = Some(prefs);
}

// ---------------------------------------------------------------- thumbnails

/// egui textures for asset thumbnails, loaded lazily from `Library/thumbnails`.
#[derive(Resource, Default)]
pub struct ThumbnailCache {
    textures: HashMap<AssetUuid, Option<egui::TextureHandle>>,
}

impl ThumbnailCache {
    pub fn invalidate(&mut self, id: AssetUuid) {
        self.textures.remove(&id);
    }
    pub fn get(
        &mut self,
        ctx: &egui::Context,
        id: AssetUuid,
        path: &Path,
    ) -> Option<egui::TextureHandle> {
        self.textures
            .entry(id)
            .or_insert_with(|| {
                let img = image::open(path).ok()?.to_rgba8();
                let size = [img.width() as usize, img.height() as usize];
                let color = egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw());
                Some(ctx.load_texture(
                    format!("thumb-{}", id.uuid()),
                    color,
                    egui::TextureOptions::LINEAR,
                ))
            })
            .clone()
    }
}

// ---------------------------------------------------------------- file operations

fn log(world: &World) -> ConsoleLog {
    world.resource::<ConsoleLog>().clone()
}

fn report(world: &World, what: &str, r: Result<(), String>) -> bool {
    match r {
        Ok(()) => true,
        Err(e) => {
            log(world).push(LogLevel::Error, "asset", format!("{what} failed: {e}"));
            false
        }
    }
}

/// Write the manifest now (after editor-side renames/moves/deletes) so asset
/// references resolve immediately, then let the watcher-driven scan confirm.
pub fn sync_manifest(world: &mut World) {
    let manifest = world.resource::<AssetDatabase>().manifest();
    let dir = world.resource::<AssetPipeline>().assets_dir.clone();
    if let Err(e) = manifest.save(&dir) {
        log(world).push(
            LogLevel::Error,
            "asset",
            format!("Could not write asset manifest: {e}"),
        );
    }
    world.insert_resource::<AssetManifest>(manifest);
    world.resource_mut::<AssetPipeline>().mark_dirty();
}

pub fn unique_path(root: &Path, folder: &str, stem: &str, ext: &str) -> String {
    let mut n = 0;
    loop {
        let name = if n == 0 {
            format!("{stem}{ext}")
        } else {
            format!("{stem} {n}{ext}")
        };
        let rel = if folder.is_empty() {
            name
        } else {
            format!("{folder}/{name}")
        };
        if !root.join(&rel).exists() {
            return rel;
        }
        n += 1;
    }
}

/// Create a `.physmat.ron` physics material asset.
pub fn create_physics_material_asset(
    world: &mut World,
    folder: &str,
    stem: &str,
    desc: &becy_runtime::physics::PhysicsMaterialAsset,
) -> Option<(String, AssetUuid)> {
    let root = world.resource::<AssetPipeline>().assets_dir.clone();
    let rel = unique_path(
        &root,
        folder,
        stem,
        &format!(".{}", becy_runtime::physics::PHYSICS_MATERIAL_EXTENSION),
    );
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
                importer: "data".into(),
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
            log(world).error(format!("Create physics material failed: {e}"));
            None
        }
    }
}

/// Inspector editor for a `.physmat.ron` asset (writes the file on change;
/// Bevy's hot reload updates every collider using it).
pub fn physics_material_editor_ui(world: &mut World, ui: &mut egui::Ui, id: AssetUuid) {
    let Some(rel) = world
        .resource::<AssetDatabase>()
        .get(id)
        .map(|r| r.path.clone())
    else {
        return;
    };
    let abs = world.resource::<AssetDatabase>().abs_path(&rel);
    let current = std::fs::read_to_string(&abs)
        .map_err(|e| e.to_string())
        .and_then(|t| becy_runtime::physics::PhysicsMaterialAsset::from_ron(&t));
    let mut desc = match current {
        Ok(d) => d,
        Err(e) => {
            ui.colored_label(
                crate::theme::error(),
                format!("Can't read this physics material: {e}"),
            );
            return;
        }
    };
    let before = desc.clone();
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let cx = crate::ui::reflect_ui::ReflectCx::new(&registry, &[], &[]);
    ui.label(egui::RichText::new("Physics material").strong());
    crate::ui::reflect_ui::edit_default(ui, &mut desc, &cx, egui::Id::new(("physmat", id.uuid())));
    drop(registry);
    if desc != before {
        if let Err(e) = desc
            .to_ron()
            .and_then(|t| becy_runtime::fsio::write_atomic(&abs, t).map_err(|e| e.to_string()))
        {
            log(world).error(format!("Saving {rel} failed: {e}"));
        }
    }
}

pub fn create_folder(world: &mut World, parent: &str) -> Option<String> {
    let root = world.resource::<AssetPipeline>().assets_dir.clone();
    let rel = unique_path(&root, parent, "New Folder", "");
    let ok = report(
        world,
        "Create folder",
        std::fs::create_dir_all(root.join(&rel)).map_err(|e| e.to_string()),
    );
    world.resource_mut::<AssetPipeline>().mark_dirty();
    ok.then_some(rel)
}

/// Create an empty scene file in `folder`.
pub fn create_scene_asset(world: &mut World, folder: &str) -> Option<String> {
    let root = world.resource::<AssetPipeline>().assets_dir.clone();
    let rel = unique_path(&root, folder, "New Scene", ".scn.ron");
    let registry = world.resource::<AppTypeRegistry>().clone();
    let text = bevy::world_serialization::DynamicWorld::default()
        .serialize(&registry.read())
        .map_err(|e| e.to_string());
    let ok = report(
        world,
        "Create scene",
        text.and_then(|t| {
            becy_runtime::fsio::write_durable(root.join(&rel), t).map_err(|e| e.to_string())
        }),
    );
    world.resource_mut::<AssetPipeline>().mark_dirty();
    ok.then_some(rel)
}

pub fn rename_asset(world: &mut World, id: AssetUuid, new_file_name: &str) -> bool {
    let Some(rec) = world.resource::<AssetDatabase>().get(id).cloned() else {
        return false;
    };
    if new_file_name.contains('/') || new_file_name.trim().is_empty() {
        return report(
            world,
            "Rename",
            Err("names cannot be empty or contain '/'".into()),
        );
    }
    let folder = rec.folder();
    let new_rel = if folder.is_empty() {
        new_file_name.to_string()
    } else {
        format!("{folder}/{new_file_name}")
    };
    move_asset_to(world, id, &new_rel)
}

pub fn move_asset_to(world: &mut World, id: AssetUuid, new_rel: &str) -> bool {
    let old_abs = world
        .resource::<AssetDatabase>()
        .get(id)
        .map(|r| world.resource::<AssetDatabase>().abs_path(&r.path));
    let r = world.resource_mut::<AssetDatabase>().rename(id, new_rel);
    let ok = report(world, "Move", r);
    if ok {
        // If the open scene file was moved, keep editing it at its new location.
        let new_abs = world
            .resource::<AssetDatabase>()
            .abs_path(&db::normalize(new_rel));
        let mut doc = world.resource_mut::<EditorDocument>();
        if old_abs.as_ref() == Some(&doc.scene_path) {
            doc.scene_path = new_abs;
            doc.scene_path_input = doc.scene_path.display().to_string();
        }
        sync_manifest(world);
    }
    ok
}

pub fn move_asset_into_folder(world: &mut World, id: AssetUuid, folder: &str) -> bool {
    let Some(name) = world
        .resource::<AssetDatabase>()
        .get(id)
        .map(|r| r.file_name().to_string())
    else {
        return false;
    };
    let target = if folder.is_empty() {
        name
    } else {
        format!("{folder}/{name}")
    };
    if world
        .resource::<AssetDatabase>()
        .get(id)
        .is_some_and(|r| r.path == target)
    {
        return true;
    }
    move_asset_to(world, id, &target)
}

pub fn move_folder(world: &mut World, from: &str, to: &str) -> bool {
    let r = world
        .resource_mut::<AssetDatabase>()
        .rename_folder(from, to);
    let ok = report(world, "Move folder", r);
    if ok {
        sync_manifest(world);
    }
    ok
}

pub fn duplicate_asset(world: &mut World, id: AssetUuid) -> Option<String> {
    let r = world.resource_mut::<AssetDatabase>().duplicate(id);
    world.resource_mut::<AssetPipeline>().mark_dirty();
    match r {
        Ok(p) => Some(p),
        Err(e) => {
            report(world, "Duplicate", Err(e));
            None
        }
    }
}

/// Move to `Library/Trash` (recoverable), warning about dependents.
pub fn trash_asset(world: &mut World, id: AssetUuid) -> bool {
    let trash = world.resource::<AssetPipeline>().trash_dir();
    let dependents = world.resource::<AssetDatabase>().dependents(id).len();
    let r = world.resource_mut::<AssetDatabase>().trash(id, &trash);
    match r {
        Ok(dest) => {
            log(world).push(
                LogLevel::Info,
                "asset",
                format!("Moved to trash: {}", dest.display()),
            );
            if dependents > 0 {
                log(world).push(
                    LogLevel::Warn,
                    "asset",
                    format!("{dependents} asset(s) referenced the deleted asset"),
                );
            }
            let mut sel = world.resource_mut::<AssetSelection>();
            if sel.selected == Some(id) {
                sel.selected = None;
                sel.inspect = false;
            }
            world
                .resource_mut::<EditorPrefs>()
                .favorites
                .retain(|x| *x != id);
            sync_manifest(world);
            true
        }
        Err(e) => report(world, "Delete", Err(e)),
    }
}

/// Copy an external file into the project (into `folder`, or a per-type default).
pub fn import_external(world: &mut World, src: &Path, folder: Option<&str>) -> Option<String> {
    let Some(name) = src.file_name().map(|n| n.to_string_lossy().to_string()) else {
        report(world, "Import", Err("invalid path".into()));
        return None;
    };
    if !src.is_file() {
        report(
            world,
            "Import",
            Err(format!("{} is not a file", src.display())),
        );
        return None;
    }
    let registry = world.resource::<ImporterRegistry>().clone();
    let kind = db::Classifier::classify(&registry, &name).0;
    let default_folder = match kind {
        AssetKind::Texture => "textures",
        AssetKind::Model => "models",
        AssetKind::Audio => "audio",
        AssetKind::Shader => "shaders",
        AssetKind::Font => "fonts",
        AssetKind::Scene => "scenes",
        AssetKind::Prefab => "prefabs",
        AssetKind::Script => "scripts",
        _ => "misc",
    };
    let folder = folder.filter(|f| !f.is_empty()).unwrap_or(default_folder);
    let root = world.resource::<AssetPipeline>().assets_dir.clone();
    let (stem, ext) = db::split_name(&name);
    let rel = unique_path(&root, folder, stem, ext);
    let dest = root.join(&rel);
    let r = std::fs::create_dir_all(dest.parent().unwrap())
        .and_then(|_| std::fs::copy(src, &dest))
        .map(|_| ())
        .map_err(|e| e.to_string());
    let ok = report(world, "Import", r);
    if ok {
        log(world).push(
            LogLevel::Info,
            "asset",
            format!("Imported {} → {rel}", src.display()),
        );
        world.resource_mut::<AssetPipeline>().mark_dirty();
    }
    ok.then_some(rel)
}

pub fn reveal_in_file_manager(path: &Path) {
    let r = if cfg!(target_os = "macos") {
        std::process::Command::new("open")
            .arg("-R")
            .arg(path)
            .spawn()
    } else if cfg!(windows) {
        std::process::Command::new("explorer")
            .arg(format!("/select,{}", path.display()))
            .spawn()
    } else {
        std::process::Command::new("xdg-open")
            .arg(path.parent().unwrap_or(path))
            .spawn()
    };
    if let Err(e) = r {
        error!("Could not open file manager: {e}");
    }
}

/// Open a file with the system's default application (scripts, shaders, data).
pub fn open_external(path: &Path) -> Result<(), String> {
    let r = if cfg!(target_os = "macos") {
        std::process::Command::new("open").arg(path).spawn()
    } else if cfg!(windows) {
        std::process::Command::new("cmd")
            .args(["/C", "start", ""])
            .arg(path)
            .spawn()
    } else {
        std::process::Command::new("xdg-open").arg(path).spawn()
    };
    r.map(|_| ()).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------- using assets in scenes

/// Double-click / "Open" behaviour per asset kind.
pub fn open_asset(world: &mut World, id: AssetUuid) {
    let Some(rec) = world.resource::<AssetDatabase>().get(id).cloned() else {
        return;
    };
    let abs = world.resource::<AssetDatabase>().abs_path(&rec.path);
    world.resource_mut::<EditorPrefs>().touch_asset(id);
    match rec.kind {
        AssetKind::Scene => {
            crate::scene_ops::request(world, crate::scene_ops::SceneAction::Open(abs));
        }
        AssetKind::Prefab | AssetKind::Model => {
            place_asset(world, id, None);
        }
        AssetKind::Animation if rec.path.ends_with(".anim.ron") => {
            crate::animation::open_clip(world, id);
        }
        AssetKind::Script | AssetKind::Shader | AssetKind::Data => {
            if let Err(e) = open_external(&abs) {
                log(world).error(format!("Could not open {}: {e}", rec.path));
            }
        }
        _ => {
            world.resource_mut::<AssetSelection>().inspect = true;
        }
    }
}

/// Use an asset in the scene: prefabs/scenes are instantiated, models get a
/// [`ModelInstance`] object, textures are assigned to the target's material
/// (`target` = object under the cursor for drag & drop, else the selection).
pub fn place_asset(world: &mut World, id: AssetUuid, at: Option<(Vec3, Option<Entity>)>) {
    if !crate::ops::is_editing(world) {
        return log(world).error("Stop Play mode before adding assets to the scene");
    }
    let Some(rec) = world.resource::<AssetDatabase>().get(id).cloned() else {
        return;
    };
    let abs = world.resource::<AssetDatabase>().abs_path(&rec.path);
    world.resource_mut::<EditorPrefs>().touch_asset(id);
    let position = at.map(|(p, _)| p);
    match rec.kind {
        AssetKind::Prefab | AssetKind::Scene => {
            // Instantiate + move to the drop point = one undo step.
            history::begin(world, format!("Place {}", rec.file_name()));
            let roots = crate::ops::instantiate_prefab(world, &abs);
            if let Some(p) = position {
                for r in roots {
                    let Some(rid) = world.get::<EditorId>(r).copied() else {
                        continue;
                    };
                    let t = world
                        .get::<Transform>(r)
                        .copied()
                        .unwrap_or_default()
                        .with_translation(p);
                    if let Ok(cmd) = SetComponent::typed(world, rid, t) {
                        let _ = history::execute(world, cmd);
                    }
                }
            }
            history::commit(world);
        }
        AssetKind::Model => {
            let name = db::split_name(rec.file_name()).0.to_string();
            let e = world
                .spawn((
                    SceneObject,
                    EditorId::default(),
                    Name::new(name.clone()),
                    Visibility::default(),
                    Transform::from_translation(position.unwrap_or(Vec3::ZERO)),
                    ModelInstance {
                        model: id,
                        scene_index: 0,
                    },
                ))
                .id();
            let eid = *world.get::<EditorId>(e).unwrap();
            world.resource_mut::<Selection>().set(eid);
            let cmd = SpawnObjects::capture(world, format!("Place {name}"), &[e]);
            history::record(world, cmd);
        }
        AssetKind::Texture => {
            let target = at.and_then(|(_, e)| e).or_else(|| primary_entity(world));
            let Some(target) = target else {
                return log(world)
                    .error("Drop the texture onto an object (or select one) to assign it");
            };
            assign_texture(world, target, id);
        }
        AssetKind::Material => {
            let target = at.and_then(|(_, e)| e).or_else(|| primary_entity(world));
            let Some(target) = target else {
                return log(world)
                    .error("Drop the material onto an object (or select one) to assign it");
            };
            material::assign_material(world, target, id);
        }
        AssetKind::Audio => {
            crate::audio_edit::place_audio(world, id, position);
        }
        other => log(world).error(format!(
            "{} assets can't be placed in the scene yet",
            other.label()
        )),
    }
}

/// AssignAsset: set a texture on an object's material (adds a material if needed).
pub fn assign_texture(world: &mut World, target: Entity, texture: AssetUuid) {
    let Some(id) = world.get::<EditorId>(target).copied() else {
        return;
    };
    let mut mat = world
        .get::<SimpleMaterial>(target)
        .cloned()
        .unwrap_or_default();
    mat.base_color_texture = Some(texture);
    match SetComponent::typed(world, id, mat) {
        Ok(mut cmd) => {
            cmd.label = "Assign texture".into();
            let _ = history::execute(world, cmd);
        }
        Err(e) => log(world).error(e),
    }
}
