//! Editor side of prefabs: creating, instantiating, applying, reverting,
//! unpacking, variants, and propagating prefab file changes into the open
//! scene. The data model and the sync/diff algorithms live in
//! `becy_runtime::prefab` (shared with the player).
//!
//! **Propagation.** When a prefab file changes, each instance's overrides are
//! first recomputed against the version of the prefab the editor saw *last*
//! (kept in [`PrefabCache`]), then instances are rebuilt from the new version.
//! That's what makes "prefab says 100 → 120, instance overrode 150" keep 150
//! while non-overridden instances pick up 120.

use crate::assets::db::{AssetMeta, write_meta};
use crate::assets::{AssetChange, AssetDatabase, AssetKind, AssetPipeline};
use crate::history::{self, CommandResult, EditorCommand, SetComponent};
use crate::state::*;
use becy_runtime::prefab::{self, NestedLink, PrefabInstance, PrefabLink, PrefabSource};
use becy_runtime::sync::LockExt as _;
use becy_runtime::{AssetUuid, EditorId, SceneObject};
use bevy::prelude::*;
use bevy::reflect::TypeRegistryArc;
use bevy::world_serialization::DynamicWorld;
use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub struct PrefabPlugin;

impl Plugin for PrefabPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<PrefabCache>().add_systems(
            Update,
            propagate_changed_prefabs.after(crate::assets::pipeline::drive_imports),
        );
    }
}

// =====================================================================
// Prefab source with a "last seen" cache
// =====================================================================

/// Last-seen text of each prefab file + a generation counter for UI caches.
#[derive(Resource, Default)]
pub struct PrefabCache {
    texts: HashMap<AssetUuid, String>,
    /// Prefabs created this session that the asset database may not know yet.
    pending_paths: HashMap<AssetUuid, PathBuf>,
    pub generation: u64,
    /// Live diff for the Inspector: (key, diff, resolved content).
    pub ui: Option<(
        (u64, u64, EditorId),
        Arc<(prefab::PrefabDiff, DynamicWorld)>,
    )>,
}

impl PrefabCache {
    /// File of a prefab created this session (before the asset scan knows it).
    pub fn pending_path(&self, id: AssetUuid) -> Option<&PathBuf> {
        self.pending_paths.get(&id)
    }
}

pub struct EditorPrefabSource<'a> {
    cache: &'a mut PrefabCache,
    paths: HashMap<AssetUuid, PathBuf>,
    /// Re-read files from disk (true) or prefer the last-seen version (false).
    refresh: bool,
    registry: TypeRegistryArc,
    server: AssetServer,
}

impl PrefabSource for EditorPrefabSource<'_> {
    fn load(&mut self, id: AssetUuid) -> Result<DynamicWorld, String> {
        let cached = self.cache.texts.get(&id).filter(|_| !self.refresh).cloned();
        let text = match cached {
            Some(t) => t,
            None => {
                let path = self
                    .paths
                    .get(&id)
                    .or_else(|| self.cache.pending_paths.get(&id))
                    .ok_or_else(|| format!("prefab asset {} not found", id.short()))?;
                let t = std::fs::read_to_string(path)
                    .map_err(|e| format!("{}: {e}", path.display()))?;
                self.cache.texts.insert(id, t.clone());
                t
            }
        };
        becy_runtime::scene_io::parse_scene(&text, &self.registry.read(), &self.server)
    }
}

/// Run `f` with a prefab source built from the asset database.
pub fn with_source<R>(
    world: &mut World,
    refresh: bool,
    f: impl FnOnce(&mut World, &mut EditorPrefabSource, &TypeRegistryArc) -> R,
) -> R {
    let mut cache = world.remove_resource::<PrefabCache>().unwrap_or_default();
    let paths = match world.get_resource::<AssetDatabase>() {
        Some(db) => db
            .records()
            .map(|r| (r.uuid, db.abs_path(&r.path)))
            .collect(),
        None => HashMap::new(),
    };
    let registry = world.resource::<AppTypeRegistry>().0.clone();
    let server = world.resource::<AssetServer>().clone();
    let r = {
        let mut src = EditorPrefabSource {
            cache: &mut cache,
            paths,
            refresh,
            registry: registry.clone(),
            server,
        };
        f(world, &mut src, &registry)
    };
    world.insert_resource(cache);
    r
}

pub fn resolve(world: &mut World, id: AssetUuid) -> Result<DynamicWorld, String> {
    with_source(world, false, |_, src, reg| {
        prefab::resolve_prefab(src, reg, id, &mut Vec::new())
    })
}

fn log(world: &World) -> ConsoleLog {
    world.resource::<ConsoleLog>().clone()
}

fn prefab_name(world: &World, id: AssetUuid) -> String {
    world
        .get_resource::<AssetDatabase>()
        .and_then(|db| db.get(id).map(|r| r.file_name().to_string()))
        .unwrap_or_else(|| format!("prefab {}", id.short()))
}

// =====================================================================
// Queries
// =====================================================================

/// The outermost instance root (entity) that `e` belongs to.
pub fn instance_root(world: &World, e: Entity) -> Option<Entity> {
    let id = prefab::instance_root_of(world, e)?;
    find_by_id(world, id)
}

/// Live overrides for the instance containing `e` (cached per history revision).
pub fn instance_status(
    world: &mut World,
    e: Entity,
) -> Option<Arc<(prefab::PrefabDiff, DynamicWorld)>> {
    let root = instance_root(world, e)?;
    let root_id = *world.get::<EditorId>(root)?;
    let prefab_id = world.get::<PrefabInstance>(root)?.prefab;
    let key = (
        world.resource::<history::EditorHistory>().revision,
        world.resource::<PrefabCache>().generation,
        root_id,
    );
    if let Some((k, v)) = &world.resource::<PrefabCache>().ui {
        if *k == key {
            return Some(v.clone());
        }
    }
    let registry = world.resource::<AppTypeRegistry>().0.clone();
    let result = resolve(world, prefab_id).and_then(|content| {
        prefab::compute_overrides(world, root, &content, &registry.read()).map(|d| (d, content))
    });
    let (diff, content) = match result {
        Ok(v) => v,
        Err(e) => {
            // Report once per revision (the result is cached below as an error-free miss).
            let msg = format!("prefab instance: {e}");
            let log = log(world);
            if log.0.lock_ok().last().is_none_or(|l| l.message != msg) {
                log.push(LogLevel::Warn, "prefab", msg);
            }
            return None;
        }
    };
    let v = Arc::new((diff, content));
    world.resource_mut::<PrefabCache>().ui = Some((key, v.clone()));
    Some(v)
}

// =====================================================================
// Subtree snapshot command (Revert All, restore object)
// =====================================================================

/// Replaces an object's whole subtree with a before/after snapshot.
pub struct ReplaceSubtree {
    pub label: String,
    pub root: EditorId,
    pub parent: Option<EditorId>,
    pub before: DynamicWorld,
    pub after: DynamicWorld,
}

fn swap_subtree(
    world: &mut World,
    root: EditorId,
    parent: Option<EditorId>,
    with: &DynamicWorld,
) -> CommandResult {
    if let Some(e) = find_by_id(world, root) {
        world.entity_mut(e).despawn();
    }
    history::spawn_template(world, with)?;
    if let (Some(e), Some(p)) = (
        find_by_id(world, root),
        parent.and_then(|p| find_by_id(world, p)),
    ) {
        world.entity_mut(e).insert(ChildOf(p));
    }
    Ok(())
}

impl EditorCommand for ReplaceSubtree {
    fn label(&self) -> String {
        self.label.clone()
    }
    fn execute(&mut self, world: &mut World) -> CommandResult {
        swap_subtree(world, self.root, self.parent, &self.after)
    }
    fn undo(&mut self, world: &mut World) -> CommandResult {
        swap_subtree(world, self.root, self.parent, &self.before)
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// Mutate an instance in place and record the change as one undo step.
pub fn record_subtree_change(
    world: &mut World,
    root: Entity,
    label: &str,
    f: impl FnOnce(&mut World) -> Result<(), String>,
) {
    let Some(root_id) = world.get::<EditorId>(root).copied() else {
        return;
    };
    let parent = world
        .get::<ChildOf>(root)
        .and_then(|p| world.get::<EditorId>(p.parent()).copied());
    let before = history::extract_subtrees(world, &[root]);
    if let Err(e) = f(world) {
        log(world).error(format!("{label}: {e}"));
    }
    let Some(root) = find_by_id(world, root_id) else {
        return;
    };
    let after = history::extract_subtrees(world, &[root]);
    history::record(
        world,
        ReplaceSubtree {
            label: label.into(),
            root: root_id,
            parent,
            before,
            after,
        },
    );
}

// =====================================================================
// Operations
// =====================================================================

/// Instantiate prefab asset `id` (linked) as one undo step. Returns the root.
pub fn instantiate(world: &mut World, id: AssetUuid) -> Result<Entity, String> {
    let content = resolve(world, id)?;
    let root = prefab::spawn_instance(world, id, &content)?;
    let name = prefab_name(world, id);
    if let Some(rid) = world.get::<EditorId>(root).copied() {
        world.resource_mut::<Selection>().set(rid);
    }
    let cmd = history::SpawnObjects::capture(world, format!("Instantiate {name}"), &[root]);
    history::record(world, cmd);
    Ok(root)
}

/// Save an object (and its children) as a new prefab file and turn the
/// object into an instance of it. Nested instances inside it stay linked;
/// if the object is itself an instance, the new prefab is a *variant*.
pub fn create_prefab(world: &mut World, root: Entity, path: &Path) -> Result<AssetUuid, String> {
    if path.exists() {
        return Err(format!("{} already exists", path.display()));
    }
    let root_id = *world.get::<EditorId>(root).ok_or("not a scene object")?;
    // File content: the subtree as-is (scene ids become prefab-local ids).
    let mut dw = history::extract_subtrees(world, &[root]);
    let registry = world.resource::<AppTypeRegistry>().0.clone();
    becy_runtime::scene_io::strip_unserializable(&mut dw, &registry.read());
    let text = dw.serialize(&registry.read()).map_err(|e| e.to_string())?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    becy_runtime::fsio::write_durable(path, &text).map_err(|e| e.to_string())?;
    // Pre-assign the asset id so the scene can reference it before the scan runs.
    let id = AssetUuid::new_v4();
    write_meta(
        path,
        &AssetMeta {
            uuid: id.uuid(),
            importer: "scene".into(),
            settings: Default::default(),
        },
    )?;
    {
        let mut cache = world.resource_mut::<PrefabCache>();
        cache.texts.insert(id, text);
        cache.pending_paths.insert(id, path.to_path_buf());
    }
    if let Some(mut p) = world.get_resource_mut::<AssetPipeline>() {
        p.mark_dirty();
    }

    // Link the scene objects (undoable).
    let mut subtree = Vec::new();
    crate::ops::descendants(world, root, &mut subtree);
    history::begin(world, "Create Prefab");
    for e in subtree {
        let Some(eid) = world.get::<EditorId>(e).copied() else {
            continue;
        };
        if world.get::<SceneObject>(e).is_none() {
            continue;
        }
        // Existing links become the nested part of the new chain.
        let nested = world
            .get::<PrefabLink>(e)
            .map(|l| {
                let mut v = vec![NestedLink {
                    instance: l.instance,
                    source: l.source,
                }];
                v.extend(l.nested.iter().copied());
                v
            })
            .unwrap_or_default();
        let link = PrefabLink {
            instance: root_id,
            source: eid,
            nested,
        };
        if let Ok(cmd) = SetComponent::typed(world, eid, link) {
            let _ = history::execute(world, cmd);
        }
    }
    let inst = PrefabInstance {
        prefab: id,
        ..default()
    };
    if let Ok(cmd) = SetComponent::typed(world, root_id, inst) {
        let _ = history::execute(world, cmd);
    }
    history::commit(world);
    log(world).info(format!("Created prefab {}", path.display()));
    Ok(id)
}

/// Create `<name> Variant.scn.ron`: a prefab whose root is an instance of `base`.
pub fn create_variant(world: &mut World, base: AssetUuid) -> Result<PathBuf, String> {
    let rel = world
        .resource::<AssetDatabase>()
        .get(base)
        .map(|r| r.path.clone())
        .ok_or("unknown prefab")?;
    let abs = world.resource::<AssetDatabase>().abs_path(&rel);
    let (stem, _) =
        crate::assets::db::split_name(abs.file_name().unwrap().to_str().unwrap_or("Prefab"));
    let mut n = 0;
    let path = loop {
        let name = if n == 0 {
            format!("{stem} Variant.scn.ron")
        } else {
            format!("{stem} Variant {n}.scn.ron")
        };
        let p = abs.with_file_name(name);
        if !p.exists() {
            break p;
        }
        n += 1;
    };
    let content = resolve(world, base)?;
    let registry = world.resource::<AppTypeRegistry>().0.clone();
    let mut scratch = World::new();
    scratch.insert_resource(AppTypeRegistry(registry.clone()));
    let root = prefab::spawn_instance(&mut scratch, base, &content)?;
    let variant_name = format!("{stem} Variant");
    scratch.entity_mut(root).insert(Name::new(variant_name));
    // Record the rename as the variant's first override.
    let diff = prefab::compute_overrides(&mut scratch, root, &content, &registry.read())?;
    scratch.get_mut::<PrefabInstance>(root).unwrap().overrides = diff.overrides;
    let ents: Vec<Entity> = scratch
        .query_filtered::<Entity, With<SceneObject>>()
        .iter(&scratch)
        .collect();
    let mut dw =
        bevy::world_serialization::DynamicWorldBuilder::from_world(&scratch, &registry.read())
            .with_component_filter(becy_runtime::persistence_filter())
            .deny_all_resources()
            .extract_entities(ents.into_iter())
            .build();
    becy_runtime::order_by_hierarchy(&scratch, &mut dw);
    let text = dw.serialize(&registry.read()).map_err(|e| e.to_string())?;
    becy_runtime::fsio::write_durable(&path, &text).map_err(|e| e.to_string())?;
    let id = AssetUuid::new_v4();
    write_meta(
        &path,
        &AssetMeta {
            uuid: id.uuid(),
            importer: "scene".into(),
            settings: Default::default(),
        },
    )?;
    let mut cache = world.resource_mut::<PrefabCache>();
    cache.texts.insert(id, text);
    cache.pending_paths.insert(id, path.clone());
    if let Some(mut p) = world.get_resource_mut::<AssetPipeline>() {
        p.mark_dirty();
    }
    log(world).info(format!("Created variant {}", path.display()));
    Ok(path)
}

fn prefab_path(world: &World, id: AssetUuid) -> Option<PathBuf> {
    world
        .get_resource::<AssetDatabase>()
        .and_then(|db| db.get(id).map(|r| db.abs_path(&r.path)))
        .or_else(|| {
            world
                .resource::<PrefabCache>()
                .pending_paths
                .get(&id)
                .cloned()
        })
}

/// Write new prefab content to disk and propagate it to every instance.
fn write_prefab(world: &mut World, id: AssetUuid, content: DynamicWorld) -> Result<(), String> {
    let path = prefab_path(world, id).ok_or("prefab file not found")?;
    let registry = world.resource::<AppTypeRegistry>().0.clone();
    // Nested instances inside the new content get overrides vs their own prefabs.
    let content = with_source(world, false, |_, src, reg| {
        prefab::transform_content(&content, reg, |scratch| {
            prefab::normalize_overrides(scratch, src, reg)
                .map(|_| ())
                .map_err(|e| e.join("; "))
        })
    })?;
    let mut content = content;
    becy_runtime::scene_io::strip_unserializable(&mut content, &registry.read());
    let text = content
        .serialize(&registry.read())
        .map_err(|e| e.to_string())?;
    // Capture overrides against the *old* version, then switch to the new one.
    with_source(world, false, |w, src, reg| {
        prefab::normalize_overrides(w, src, reg)
    })
    .map_err(|e| e.join("; "))?;
    becy_runtime::fsio::write_durable(&path, &text).map_err(|e| e.to_string())?;
    world.resource_mut::<PrefabCache>().texts.insert(id, text);
    resync_all(world, false);
    if let Some(mut p) = world.get_resource_mut::<AssetPipeline>() {
        p.mark_dirty();
    }
    Ok(())
}

/// Rebuild every instance from (cached or fresh) prefabs, then refresh the
/// stored overrides. Not recorded in undo history.
pub fn resync_all(world: &mut World, refresh: bool) {
    let result = with_source(world, refresh, |w, src, reg| {
        prefab::sync_all(w, src, reg, &mut Vec::new())
    });
    if let Err(errors) = result {
        for e in errors {
            log(world).push(LogLevel::Warn, "prefab", e);
        }
    }
    let _ = with_source(world, false, |w, src, reg| {
        prefab::normalize_overrides(w, src, reg)
    });
    world.resource_mut::<PrefabCache>().generation += 1;
}

/// Apply all of an instance's overrides to its prefab asset.
pub fn apply_all(world: &mut World, e: Entity) -> Result<(), String> {
    let root = instance_root(world, e).ok_or("not part of a prefab instance")?;
    let id = world.get::<PrefabInstance>(root).unwrap().prefab;
    // Keep the prefab's own root transform and (for variants) its base link.
    let raw = with_source(world, false, |_, src, _| src.load(id))?;
    let ents = prefab_root_info(&raw);
    let content = prefab::instance_to_prefab_content(world, root, ents.0, ents.1)?;
    write_prefab(world, id, content)?;
    log(world).info(format!("Applied overrides to {}", prefab_name(world, id)));
    Ok(())
}

fn prefab_root_info(raw: &DynamicWorld) -> (Option<Transform>, Option<PrefabInstance>) {
    let child_of = TypeId::of::<ChildOf>();
    let root = raw.entities.iter().find(|e| {
        !e.components
            .iter()
            .any(|c| c.get_represented_type_info().map(|t| t.type_id()) == Some(child_of))
    });
    let Some(root) = root else {
        return (None, None);
    };
    let get = |tid: TypeId| {
        root.components
            .iter()
            .find(|c| c.get_represented_type_info().map(|t| t.type_id()) == Some(tid))
    };
    let t = get(TypeId::of::<Transform>())
        .and_then(|c| <Transform as FromReflect>::from_reflect(c.as_ref()));
    let i = get(TypeId::of::<PrefabInstance>())
        .and_then(|c| <PrefabInstance as FromReflect>::from_reflect(c.as_ref()));
    (Some(t.unwrap_or_default()), i)
}

/// Apply one property (or a whole component when `path` is empty) to the prefab.
pub fn apply_property(
    world: &mut World,
    e: Entity,
    component: &str,
    path: &str,
) -> Result<(), String> {
    let root = instance_root(world, e).ok_or("not part of a prefab instance")?;
    let id = world.get::<PrefabInstance>(root).unwrap().prefab;
    let source = world
        .get::<PrefabLink>(e)
        .map(|l| l.source)
        .ok_or("object is not linked to the prefab")?;
    let registry = world.resource::<AppTypeRegistry>().0.clone();
    let tid = registry
        .read()
        .get_with_type_path(component)
        .map(|r| r.type_id())
        .ok_or("unknown component")?;
    let value = history::read_component(world, e, tid).ok_or("component missing")?;
    let raw = with_source(world, false, |_, src, _| src.load(id))?;
    let path = path.to_string();
    let nested = world
        .get::<PrefabLink>(e)
        .and_then(|l| l.nested.first().copied());
    let new_content = prefab::transform_content(&raw, &registry, |scratch| {
        let target = scratch
            .query::<(Entity, &EditorId)>()
            .iter(scratch)
            .find(|(_, i)| **i == source)
            .map(|(e, _)| e);
        let Some(target) = target else {
            // The object comes from a prefab nested in this one: store the value
            // as an override of that nested instance inside this prefab.
            let n = nested.ok_or("the object isn't in this prefab")?;
            let inst_e = scratch
                .query::<(Entity, &EditorId)>()
                .iter(scratch)
                .find(|(_, i)| **i == n.instance)
                .map(|(e, _)| e)
                .ok_or("the nested instance isn't in this prefab")?;
            let reg = registry.read();
            let text = if path.is_empty() {
                becy_runtime::prefab::to_ron(value.as_ref(), &reg)?
            } else {
                becy_runtime::prefab::to_ron(
                    bevy::reflect::ReflectPath::reflect_element(path.as_str(), value.as_ref())
                        .map_err(|e| e.to_string())?,
                    &reg,
                )?
            };
            let mut inst = scratch
                .get_mut::<PrefabInstance>(inst_e)
                .ok_or("the nested instance has no PrefabInstance")?;
            let under = |child: &str, parent: &str| {
                parent.is_empty()
                    || child.starts_with(&format!("{parent}."))
                    || child.starts_with(&format!("{parent}["))
            };
            inst.overrides.retain(|o| {
                !(o.source == n.source
                    && o.component == component
                    && (o.path == path || under(&o.path, &path)))
            });
            inst.overrides.push(becy_runtime::prefab::PropertyOverride {
                source: n.source,
                component: component.to_string(),
                path: path.clone(),
                value: text,
            });
            return Ok(());
        };
        let reg = registry.read();
        let rc = reg
            .get(tid)
            .and_then(|r| r.data::<ReflectComponent>())
            .ok_or("not a component")?
            .clone();
        let mut current = match rc.reflect(scratch.entity(target)) {
            Some(v) if !path.is_empty() => {
                history::clone_value(v.as_partial_reflect()).ok_or("not clonable")?
            }
            _ => history::clone_value(value.as_ref()).ok_or("not clonable")?,
        };
        if !path.is_empty() {
            let new_field = becy_runtime::prefab::to_ron(
                bevy::reflect::ReflectPath::reflect_element(path.as_str(), value.as_ref())
                    .map_err(|e| e.to_string())?,
                &reg,
            )?;
            prefab::apply_override(&mut current, &path, &new_field, &reg)?;
        }
        rc.insert(&mut scratch.entity_mut(target), current.as_ref(), &reg);
        Ok(())
    })?;
    write_prefab(world, id, new_content)?;
    log(world).info(format!(
        "Applied {}{} to {}",
        component.rsplit("::").next().unwrap_or(component),
        path,
        prefab_name(world, id)
    ));
    Ok(())
}

/// Revert one property (or whole component) of an instance object to the prefab value.
pub fn revert_property(
    world: &mut World,
    e: Entity,
    component: &str,
    path: &str,
) -> Result<(), String> {
    let status = instance_status(world, e).ok_or("not part of a prefab instance")?;
    let source = world
        .get::<PrefabLink>(e)
        .map(|l| l.source)
        .ok_or("object is not linked")?;
    let eid = *world.get::<EditorId>(e).unwrap();
    let registry = world.resource::<AppTypeRegistry>().0.clone();
    let reg = registry.read();
    let tid = reg
        .get_with_type_path(component)
        .map(|r| r.type_id())
        .ok_or("unknown component")?;
    // Prefab value for this component.
    let prefab_value = prefab::content_component(&status.1, source, tid);
    let new_value: Option<Box<dyn PartialReflect>> = match (prefab_value, path.is_empty()) {
        (None, _) => None, // added component → revert = remove
        (Some(pv), true) => history::clone_value(pv),
        (Some(pv), false) => {
            let mut current = history::read_component(world, e, tid).ok_or("component missing")?;
            let field =
                bevy::reflect::ReflectPath::reflect_element(path, pv).map_err(|e| e.to_string())?;
            prefab::apply_override(&mut current, path, &prefab::to_ron(field, &reg)?, &reg)?;
            Some(current)
        }
    };
    drop(reg);
    let mut cmd = SetComponent::new(world, eid, tid, new_value)?;
    cmd.label = "Revert to prefab".into();
    history::execute(world, cmd)
}

/// Discard all overrides (the root keeps its position, as in other engines).
pub fn revert_all(world: &mut World, e: Entity) -> Result<(), String> {
    let root = instance_root(world, e).ok_or("not part of a prefab instance")?;
    let id = world.get::<PrefabInstance>(root).unwrap().prefab;
    record_subtree_change(world, root, "Revert prefab instance", |world| {
        let transform_type = std::any::type_name::<Transform>();
        let content = resolve(world, id)?;
        let registry = world.resource::<AppTypeRegistry>().0.clone();
        let root_source = world.get::<PrefabLink>(root).map(|l| l.source);
        let diff = prefab::compute_overrides(world, root, &content, &registry.read())?;
        let keep = diff
            .overrides
            .into_iter()
            .filter(|o| {
                Some(o.source) == root_source
                    && (o.component.ends_with("Transform") || o.component == transform_type)
                    && o.path.starts_with(".translation")
            })
            .collect();
        {
            let mut inst = world.get_mut::<PrefabInstance>(root).unwrap();
            inst.overrides = keep;
            inst.removed_components.clear();
            inst.removed_objects.clear();
            inst.reparented.clear();
        }
        prefab::sync_instance(world, root, &content, &registry.read())
    });
    Ok(())
}

/// Restore a prefab object that was deleted from the instance.
pub fn restore_object(world: &mut World, e: Entity, source: EditorId) -> Result<(), String> {
    let root = instance_root(world, e).ok_or("not part of a prefab instance")?;
    let id = world.get::<PrefabInstance>(root).unwrap().prefab;
    record_subtree_change(world, root, "Restore prefab object", |world| {
        let content = resolve(world, id)?;
        let registry = world.resource::<AppTypeRegistry>().0.clone();
        let diff = prefab::compute_overrides(world, root, &content, &registry.read())?;
        {
            let mut inst = world.get_mut::<PrefabInstance>(root).unwrap();
            inst.overrides = diff.overrides;
            inst.removed_components = diff.removed_components;
            inst.removed_objects = diff
                .removed_objects
                .into_iter()
                .filter(|s| *s != source)
                .collect();
            inst.reparented = diff.reparented;
        }
        prefab::sync_instance(world, root, &content, &registry.read())
    });
    Ok(())
}

/// Turn an instance back into plain objects (one level: nested instances
/// inside it become outermost instances).
pub fn unpack(world: &mut World, e: Entity) -> Result<(), String> {
    let root = instance_root(world, e).ok_or("not part of a prefab instance")?;
    let root_id = *world.get::<EditorId>(root).unwrap();
    let mut subtree = Vec::new();
    crate::ops::descendants(world, root, &mut subtree);
    // file-local id → scene id, to re-target nested links.
    let local_to_scene: HashMap<EditorId, EditorId> = subtree
        .iter()
        .filter_map(|e| {
            Some((
                world
                    .get::<PrefabLink>(*e)
                    .filter(|l| l.instance == root_id)?
                    .source,
                *world.get::<EditorId>(*e)?,
            ))
        })
        .collect();
    history::begin(world, "Unpack Prefab");
    for e in subtree {
        let Some(eid) = world.get::<EditorId>(e).copied() else {
            continue;
        };
        let Some(link) = world
            .get::<PrefabLink>(e)
            .filter(|l| l.instance == root_id)
            .cloned()
        else {
            continue;
        };
        let new_link = link.nested.split_first().and_then(|(first, rest)| {
            Some(PrefabLink {
                instance: *local_to_scene.get(&first.instance)?,
                source: first.source,
                nested: rest.to_vec(),
            })
        });
        let cmd = match new_link {
            Some(l) => SetComponent::typed(world, eid, l),
            None => SetComponent::new(world, eid, TypeId::of::<PrefabLink>(), None),
        };
        if let Ok(cmd) = cmd {
            let _ = history::execute(world, cmd);
        }
    }
    let is_nested_root = world.get::<PrefabLink>(root).is_some();
    if !is_nested_root {
        if let Ok(cmd) = SetComponent::new(world, root_id, TypeId::of::<PrefabInstance>(), None) {
            let _ = history::execute(world, cmd);
        }
    }
    history::commit(world);
    Ok(())
}

// =====================================================================
// Propagation of external changes
// =====================================================================

/// Watch the asset pipeline: when a prefab used by the open scene changes on
/// disk (saved in prefab mode, edited externally, pulled from git…),
/// propagate it.
fn propagate_changed_prefabs(world: &mut World, mut seen_scans: Local<u64>) {
    let Some(pipeline) = world.get_resource::<AssetPipeline>() else {
        return;
    };
    if pipeline.scans_completed == *seen_scans {
        return;
    }
    *seen_scans = pipeline.scans_completed;
    let changed: Vec<AssetUuid> = pipeline
        .last_changes
        .iter()
        .filter_map(|c| match c {
            AssetChange::Modified(u) => Some(*u),
            _ => None,
        })
        .collect();
    if changed.is_empty() {
        return;
    }
    let db = world.resource::<AssetDatabase>();
    let any_prefab = changed.iter().any(|u| {
        db.get(*u)
            .is_some_and(|r| matches!(r.kind, AssetKind::Prefab | AssetKind::Scene))
    });
    if !any_prefab || !crate::ops::is_editing(world) {
        return;
    }
    let used = world.query::<&PrefabInstance>().iter(world).count() > 0;
    // Ignore our own writes: the cache already holds exactly this text.
    let stale: Vec<AssetUuid> = changed
        .into_iter()
        .filter(|u| {
            let cache = world.resource::<PrefabCache>();
            let path = world
                .resource::<AssetDatabase>()
                .get(*u)
                .map(|r| world.resource::<AssetDatabase>().abs_path(&r.path));
            match (
                cache.texts.get(u),
                path.and_then(|p| std::fs::read_to_string(p).ok()),
            ) {
                (Some(old), Some(new)) => *old != new,
                (None, _) => false, // never used by this session
                _ => true,
            }
        })
        .collect();
    if !used || stale.is_empty() {
        return;
    }
    propagate_file_changes(world, &stale);
}

/// Prefab files `changed` were modified on disk: record every instance's
/// overrides against the versions the editor saw last, then rebuild the
/// instances from the new files.
pub fn propagate_file_changes(world: &mut World, changed: &[AssetUuid]) {
    let _ = with_source(world, false, |w, src, reg| {
        prefab::normalize_overrides(w, src, reg)
    });
    for u in changed {
        world.resource_mut::<PrefabCache>().texts.remove(u);
    }
    resync_all(world, true);
    log(world).push(
        LogLevel::Info,
        "prefab",
        format!("Updated instances of {} changed prefab(s)", changed.len()),
    );
}

/// Default path for a new prefab made from `e`.
pub fn default_prefab_path(world: &World, e: Entity) -> PathBuf {
    let name = world
        .get::<Name>(e)
        .map(|n| n.to_string())
        .unwrap_or_else(|| "Prefab".into());
    let safe: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '_' || c == '-' || c == ' ' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let dir = world
        .resource::<EditorDocument>()
        .assets_dir()
        .join("prefabs");
    let mut n = 0;
    loop {
        let p = dir.join(if n == 0 {
            format!("{safe}.scn.ron")
        } else {
            format!("{safe} {n}.scn.ron")
        });
        if !p.exists() {
            return p;
        }
        n += 1;
    }
}
