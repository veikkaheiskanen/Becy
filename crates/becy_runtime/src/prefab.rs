//! Prefabs: reusable object hierarchies with per-instance overrides.
//!
//! **Data model** (all plain reflected components, saved with the scene):
//! - A prefab asset is any scene file (`.scn.ron`) with exactly one root.
//!   Entities inside it have *prefab-local* [`EditorId`]s.
//! - An instance root carries [`PrefabInstance`] (which prefab + overrides).
//! - Every entity that came from the prefab carries [`PrefabLink`]: the
//!   instance root's id and the *source* (prefab-local) id it mirrors.
//!   Objects the user adds under an instance have no link.
//!
//! **Truth = prefab + overrides.** An override is a reflection path into a
//! component plus the value serialized as RON (so any reflected type works).
//! [`sync_instance`] rebuilds an instance *in place* from the prefab content
//! and the overrides — entity ids and `EditorId`s are kept, so selection,
//! undo history and entity references survive prefab changes.
//! [`compute_overrides`] derives the overrides by diffing an instance against
//! its prefab.
//!
//! **Nesting / variants.** Prefab files may contain instances of other
//! prefabs; [`resolve_prefab`] expands them recursively (cycle-checked) in a
//! scratch world. A *variant* is simply a prefab whose root is an instance of
//! another prefab.
//!
//! Expanded instance entities are also written to scene files, so a scene
//! still loads if a prefab file goes missing; [`sync_all`] refreshes
//! instances from current prefab files (the editor on open, the player on load).

use crate::{AssetManifest, AssetUuid, EditorId, SceneObject, persistence_filter, write_scene};
use bevy::ecs::entity::EntityHashMap;
use bevy::ecs::relationship::RelationshipHookMode;
use bevy::prelude::*;
use bevy::reflect::ReflectPath;
use bevy::reflect::serde::{TypedReflectDeserializer, TypedReflectSerializer};
use bevy::reflect::{FromReflect, ReflectRef, TypeRegistry, TypeRegistryArc};
use bevy::world_serialization::{DynamicEntity, DynamicWorld, DynamicWorldBuilder};
use serde::de::DeserializeSeed;
use std::any::TypeId;
use std::collections::{HashMap, HashSet};

// =====================================================================
// Components
// =====================================================================

/// On an instance root: which prefab, and how this instance differs from it.
#[derive(Component, Reflect, Clone, Default, Debug, PartialEq)]
#[reflect(Component, Default, Clone)]
pub struct PrefabInstance {
    #[reflect(@crate::AssetFilter("Prefab"))]
    pub prefab: AssetUuid,
    pub overrides: Vec<PropertyOverride>,
    pub removed_components: Vec<ComponentRef>,
    /// Prefab objects (by source id) deleted from this instance.
    pub removed_objects: Vec<EditorId>,
    /// Prefab objects moved under another object of the same instance.
    #[reflect(default)]
    pub reparented: Vec<ReparentOverride>,
}

/// A prefab object (`source`) that this instance keeps under another of its
/// objects (`parent`, also by prefab source id).
#[derive(Reflect, Clone, Copy, Default, Debug, PartialEq)]
#[reflect(Default, Clone)]
pub struct ReparentOverride {
    pub source: EditorId,
    pub parent: EditorId,
}

/// One overridden property. `path` is a reflection path inside the component
/// (`.current`, `.translation.x`); empty = the whole component (also used for
/// components *added* to an instance object).
#[derive(Reflect, Clone, Default, Debug, PartialEq)]
#[reflect(Default, Clone)]
pub struct PropertyOverride {
    pub source: EditorId,
    pub component: String,
    pub path: String,
    /// The value as RON (via the type registry).
    pub value: String,
}

#[derive(Reflect, Clone, Default, Debug, PartialEq, Eq, Hash)]
#[reflect(Default, Clone)]
pub struct ComponentRef {
    pub source: EditorId,
    pub component: String,
}

/// On every entity that mirrors an object in a prefab.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Clone)]
pub struct PrefabLink {
    /// `EditorId` of the (outermost) instance root this entity belongs to.
    pub instance: EditorId,
    /// `EditorId` of the corresponding object inside that prefab file.
    pub source: EditorId,
    /// Links to prefabs nested *inside* that prefab, outermost first, in the
    /// id space of the enclosing prefab file. Needed to write the instance
    /// back ("Apply") without losing nested prefab links.
    pub nested: Vec<NestedLink>,
}

#[derive(Reflect, Clone, Copy, Default, Debug, PartialEq)]
#[reflect(Default, Clone)]
pub struct NestedLink {
    pub instance: EditorId,
    pub source: EditorId,
}

/// The result of diffing an instance against its prefab.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct PrefabDiff {
    pub overrides: Vec<PropertyOverride>,
    pub removed_components: Vec<ComponentRef>,
    pub removed_objects: Vec<EditorId>,
    pub reparented: Vec<ReparentOverride>,
}

impl PrefabDiff {
    pub fn is_empty(&self) -> bool {
        self.overrides.is_empty()
            && self.removed_components.is_empty()
            && self.removed_objects.is_empty()
            && self.reparented.is_empty()
    }
    pub fn count(&self) -> usize {
        self.overrides.len()
            + self.removed_components.len()
            + self.removed_objects.len()
            + self.reparented.len()
    }
}

/// Is `e` the root of an *outermost* instance (not nested inside another one)?
pub fn is_active_root(world: &World, e: Entity) -> bool {
    world.get::<PrefabInstance>(e).is_some()
        && match (world.get::<PrefabLink>(e), world.get::<EditorId>(e)) {
            (Some(link), Some(id)) => link.instance == *id,
            _ => true,
        }
}

/// The instance root an entity belongs to (itself if it is a root).
pub fn instance_root_of(world: &World, e: Entity) -> Option<EditorId> {
    if is_active_root(world, e) {
        return world.get::<EditorId>(e).copied();
    }
    world.get::<PrefabLink>(e).map(|l| l.instance)
}

// =====================================================================
// Reflection helpers
// =====================================================================

/// Components never compared or copied by prefab logic (identity, links,
/// hierarchy plumbing).
fn structural(tid: TypeId) -> bool {
    tid == TypeId::of::<EditorId>()
        || tid == TypeId::of::<PrefabLink>()
        || tid == TypeId::of::<PrefabInstance>()
        || tid == TypeId::of::<SceneObject>()
        || tid == TypeId::of::<Children>()
        || tid == TypeId::of::<ChildOf>()
}

fn type_of(v: &dyn PartialReflect) -> Option<(TypeId, &'static str)> {
    v.get_represented_type_info()
        .map(|t| (t.type_id(), t.type_path()))
}

pub fn to_ron(v: &dyn PartialReflect, registry: &TypeRegistry) -> Result<String, String> {
    ron::to_string(&TypedReflectSerializer::new(v, registry)).map_err(|e| e.to_string())
}

pub fn from_ron(
    text: &str,
    type_id: TypeId,
    registry: &TypeRegistry,
) -> Result<Box<dyn PartialReflect>, String> {
    let reg = registry.get(type_id).ok_or("type not registered")?;
    let mut de = ron::de::Deserializer::from_str(text).map_err(|e| e.to_string())?;
    TypedReflectDeserializer::new(reg, registry)
        .deserialize(&mut de)
        .map_err(|e| e.to_string())
}

fn clone_value(v: &dyn PartialReflect) -> Box<dyn PartialReflect> {
    v.reflect_clone()
        .map(|b| b.into_partial_reflect())
        .or_else(|_| v.to_dynamic())
        .expect("value is not clonable")
}

fn element<'a>(root: &'a dyn PartialReflect, path: &str) -> Option<&'a dyn PartialReflect> {
    if path.is_empty() {
        Some(root)
    } else {
        path.reflect_element(root).ok()
    }
}

/// Write an override value into `component` at `path`.
pub fn apply_override(
    component: &mut Box<dyn PartialReflect>,
    path: &str,
    value: &str,
    registry: &TypeRegistry,
) -> Result<(), String> {
    if path.is_empty() {
        let tid = type_of(component.as_ref()).ok_or("untyped value")?.0;
        *component = from_ron(value, tid, registry)?;
        return Ok(());
    }
    let field = path
        .reflect_element_mut(component.as_mut())
        .map_err(|e| format!("{path}: {e}"))?;
    let tid = type_of(field).ok_or("untyped field")?.0;
    let parsed = from_ron(value, tid, registry)?;
    field.try_apply(parsed.as_ref()).map_err(|e| e.to_string())
}

fn floats_close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-5 * a.abs().max(b.abs()).max(1.0)
}

fn leaf_eq(a: &dyn PartialReflect, b: &dyn PartialReflect, registry: &TypeRegistry) -> bool {
    if let (Some(x), Some(y)) = (a.try_downcast_ref::<f32>(), b.try_downcast_ref::<f32>()) {
        return floats_close(*x as f64, *y as f64);
    }
    if let (Some(x), Some(y)) = (a.try_downcast_ref::<f64>(), b.try_downcast_ref::<f64>()) {
        return floats_close(*x, *y);
    }
    if let Some(eq) = a.reflect_partial_eq(b) {
        return eq;
    }
    match (to_ron(a, registry), to_ron(b, registry)) {
        (Ok(x), Ok(y)) => x == y,
        // Neither comparable nor serializable (e.g. `Hashed<Cow<str>>` inside
        // `Name`): fall back to the debug representation, never "equal by default".
        _ => format!("{a:?}") == format!("{b:?}"),
    }
}

/// Collect paths where `b` differs from `a`. Structs and tuples recurse to
/// fields; enums, lists, maps and opaque values compare as a whole.
pub fn diff_paths(
    a: &dyn PartialReflect,
    b: &dyn PartialReflect,
    registry: &TypeRegistry,
    path: &mut String,
    out: &mut Vec<String>,
) {
    let before = out.len();
    diff_fields(a, b, registry, path, out);
    // Types can hide data from reflection (ignored fields, e.g. `HashedStr` has
    // none visible). If recursion saw nothing but the type's own equality says
    // "different", the whole value is the difference.
    if out.len() == before && a.reflect_partial_eq(b) == Some(false) {
        out.push(path.clone());
    }
}

fn diff_fields(
    a: &dyn PartialReflect,
    b: &dyn PartialReflect,
    registry: &TypeRegistry,
    path: &mut String,
    out: &mut Vec<String>,
) {
    let same_type = type_of(a).map(|t| t.0) == type_of(b).map(|t| t.0);
    match (a.reflect_ref(), b.reflect_ref()) {
        (ReflectRef::Struct(sa), ReflectRef::Struct(sb)) if same_type && sa.field_len() > 0 => {
            for i in 0..sa.field_len() {
                let name = sa.name_at(i).unwrap_or_default().to_string();
                let (Some(fa), Some(fb)) = (sa.field_at(i), sb.field(&name)) else {
                    continue;
                };
                let len = path.len();
                path.push('.');
                path.push_str(&name);
                diff_paths(fa, fb, registry, path, out);
                path.truncate(len);
            }
        }
        (ReflectRef::TupleStruct(sa), ReflectRef::TupleStruct(sb))
            if same_type && sa.field_len() == sb.field_len() && sa.field_len() > 0 =>
        {
            for i in 0..sa.field_len() {
                let len = path.len();
                path.push_str(&format!(".{i}"));
                diff_paths(
                    sa.field(i).unwrap(),
                    sb.field(i).unwrap(),
                    registry,
                    path,
                    out,
                );
                path.truncate(len);
            }
        }
        // Lists and arrays of the same length: per element (`.items[2]`);
        // a length change is a whole-list difference.
        (ReflectRef::List(la), ReflectRef::List(lb)) if la.len() == lb.len() && la.len() > 0 => {
            for i in 0..la.len() {
                let len = path.len();
                path.push_str(&format!("[{i}]"));
                diff_paths(la.get(i).unwrap(), lb.get(i).unwrap(), registry, path, out);
                path.truncate(len);
            }
        }
        (ReflectRef::Array(la), ReflectRef::Array(lb)) if la.len() == lb.len() && la.len() > 0 => {
            for i in 0..la.len() {
                let len = path.len();
                path.push_str(&format!("[{i}]"));
                diff_paths(la.get(i).unwrap(), lb.get(i).unwrap(), registry, path, out);
                path.truncate(len);
            }
        }
        (ReflectRef::Tuple(sa), ReflectRef::Tuple(sb))
            if sa.field_len() == sb.field_len() && sa.field_len() > 0 =>
        {
            for i in 0..sa.field_len() {
                let len = path.len();
                path.push_str(&format!(".{i}"));
                diff_paths(
                    sa.field(i).unwrap(),
                    sb.field(i).unwrap(),
                    registry,
                    path,
                    out,
                );
                path.truncate(len);
            }
        }
        _ => {
            if !leaf_eq(a, b, registry) {
                out.push(path.clone());
            }
        }
    }
}

// =====================================================================
// Content helpers (prefab content = DynamicWorld)
// =====================================================================

struct ContentEntity<'a> {
    key: Entity,
    source: EditorId,
    parent: Option<Entity>,
    entity: &'a DynamicEntity,
}

fn component_of<'a, T: 'static>(e: &'a DynamicEntity) -> Option<&'a dyn PartialReflect> {
    e.components
        .iter()
        .map(|c| c.as_ref())
        .find(|c| type_of(*c).map(|t| t.0) == Some(TypeId::of::<T>()))
}

fn read_editor_id(v: &dyn PartialReflect) -> Option<EditorId> {
    if let Some(id) = v.try_downcast_ref::<EditorId>() {
        return Some(*id);
    }
    if let ReflectRef::TupleStruct(t) = v.reflect_ref() {
        let a = t.field(0)?.try_downcast_ref::<u64>()?;
        let b = t.field(1)?.try_downcast_ref::<u64>()?;
        return Some(EditorId(*a, *b));
    }
    None
}

fn read_parent(v: &dyn PartialReflect) -> Option<Entity> {
    if let Some(c) = v.try_downcast_ref::<ChildOf>() {
        return Some(c.parent());
    }
    if let ReflectRef::TupleStruct(t) = v.reflect_ref() {
        return t.field(0)?.try_downcast_ref::<Entity>().copied();
    }
    None
}

fn read_link(v: &dyn PartialReflect) -> Option<PrefabLink> {
    if let Some(l) = v.try_downcast_ref::<PrefabLink>() {
        return Some(l.clone());
    }
    PrefabLink::from_reflect(v)
}

/// The prefab-content value of component `type_id` on the object with `source` id.
pub fn content_component(
    content: &DynamicWorld,
    source: EditorId,
    type_id: TypeId,
) -> Option<&dyn PartialReflect> {
    let e = content
        .entities
        .iter()
        .find(|e| component_of::<EditorId>(e).and_then(read_editor_id) == Some(source))?;
    e.components
        .iter()
        .map(|c| c.as_ref())
        .find(|c| type_of(*c).map(|t| t.0) == Some(type_id))
}

/// Type paths of the components the prefab object `source` has.
pub fn content_component_types(content: &DynamicWorld, source: EditorId) -> Vec<String> {
    content
        .entities
        .iter()
        .find(|e| component_of::<EditorId>(e).and_then(read_editor_id) == Some(source))
        .map(|e| {
            e.components
                .iter()
                .filter_map(|c| type_of(c.as_ref()).map(|t| t.1.to_string()))
                .collect()
        })
        .unwrap_or_default()
}

/// Name of the content object with `source` id (for UI lists).
pub fn content_name(content: &DynamicWorld, source: EditorId) -> Option<String> {
    let e = content
        .entities
        .iter()
        .find(|e| component_of::<EditorId>(e).and_then(read_editor_id) == Some(source))?;
    let n = component_of::<Name>(e)?;
    n.try_downcast_ref::<Name>()
        .map(|n| n.to_string())
        .or_else(|| Name::from_reflect(n).map(|n| n.to_string()))
}

fn content_entities(content: &DynamicWorld) -> Result<Vec<ContentEntity<'_>>, String> {
    content
        .entities
        .iter()
        .map(|e| {
            let source = component_of::<EditorId>(e)
                .and_then(read_editor_id)
                .ok_or("prefab object without EditorId")?;
            Ok(ContentEntity {
                key: e.entity,
                source,
                parent: component_of::<ChildOf>(e).and_then(read_parent),
                entity: e,
            })
        })
        .collect()
}

fn content_root<'a>(ents: &'a [ContentEntity<'a>]) -> Result<&'a ContentEntity<'a>, String> {
    let roots: Vec<&ContentEntity> = ents
        .iter()
        .filter(|e| e.parent.is_none_or(|p| !ents.iter().any(|x| x.key == p)))
        .collect();
    match roots.as_slice() {
        [r] => Ok(*r),
        [] => Err("prefab is empty".into()),
        _ => Err(format!(
            "prefab has {} root objects; a prefab must have exactly one root",
            roots.len()
        )),
    }
}

/// Source ids removed from the instance, expanded to their descendants.
fn removed_closure(ents: &[ContentEntity], removed: &[EditorId]) -> HashSet<Entity> {
    let mut out: HashSet<Entity> = ents
        .iter()
        .filter(|e| removed.contains(&e.source))
        .map(|e| e.key)
        .collect();
    loop {
        let before = out.len();
        for e in ents {
            if e.parent.is_some_and(|p| out.contains(&p)) {
                out.insert(e.key);
            }
        }
        if out.len() == before {
            return out;
        }
    }
}

/// Entities linked to the instance `root_id`, by source id.
fn linked(world: &mut World, root_id: EditorId) -> HashMap<EditorId, Entity> {
    world
        .query::<(Entity, &PrefabLink)>()
        .iter(world)
        .filter(|(_, l)| l.instance == root_id)
        .map(|(e, l)| (l.source, e))
        .collect()
}

fn persistable(world: &World, tid: TypeId) -> bool {
    let _ = world;
    persistence_filter().is_allowed_by_id(tid) && !structural(tid)
}

/// Reflected, persistable components on an entity: (type id, type path, value).
fn instance_components(
    world: &World,
    e: Entity,
    registry: &TypeRegistry,
) -> Vec<(TypeId, &'static str, Box<dyn PartialReflect>)> {
    let Ok(infos) = world.inspect_entity(e) else {
        return Vec::new();
    };
    let tids: Vec<TypeId> = infos.filter_map(|(_, i)| i.type_id()).collect();
    tids.into_iter()
        .filter(|t| persistable(world, *t))
        .filter_map(|t| {
            let reg = registry.get(t)?;
            let rc = reg.data::<ReflectComponent>()?;
            let v = rc.reflect(world.entity(e))?;
            Some((
                t,
                reg.type_info().type_path(),
                clone_value(v.as_partial_reflect()),
            ))
        })
        .collect()
}

// =====================================================================
// Diff
// =====================================================================

/// Diff an instance against prefab `content` (resolved, prefab-local ids).
pub fn compute_overrides(
    world: &mut World,
    root: Entity,
    content: &DynamicWorld,
    registry: &TypeRegistry,
) -> Result<PrefabDiff, String> {
    let root_id = *world
        .get::<EditorId>(root)
        .ok_or("instance root has no EditorId")?;
    let ents = content_entities(content)?;
    let croot = content_root(&ents)?.key;
    let existing = linked(world, root_id);
    let mut diff = PrefabDiff::default();
    let mut removed_keys: HashSet<Entity> = HashSet::new();

    for ce in &ents {
        let target = if ce.key == croot {
            Some(root)
        } else {
            existing.get(&ce.source).copied()
        };
        let Some(target) = target.filter(|t| world.get_entity(*t).is_ok()) else {
            // Deleted from the instance: record only the top-most removed object.
            if !ce.parent.is_some_and(|p| removed_keys.contains(&p)) {
                diff.removed_objects.push(ce.source);
            }
            removed_keys.insert(ce.key);
            continue;
        };
        if ce.parent.is_some_and(|p| removed_keys.contains(&p)) {
            removed_keys.insert(ce.key);
            continue;
        }
        // Moved under another object of this instance?
        if ce.key != croot {
            let content_parent = ce
                .parent
                .and_then(|p| ents.iter().find(|x| x.key == p))
                .map(|x| x.source);
            let actual_parent = world.get::<ChildOf>(target).map(|c| c.parent());
            let actual_source = actual_parent.and_then(|p| {
                if p == root {
                    ents.iter().find(|x| x.key == croot).map(|x| x.source)
                } else {
                    world
                        .get::<PrefabLink>(p)
                        .filter(|l| l.instance == root_id)
                        .map(|l| l.source)
                }
            });
            if let (Some(now), Some(was)) = (actual_source, content_parent) {
                if now != was {
                    diff.reparented.push(ReparentOverride {
                        source: ce.source,
                        parent: now,
                    });
                }
            }
        }
        let actual = instance_components(world, target, registry);
        let mut seen: HashSet<TypeId> = HashSet::new();
        for c in &ce.entity.components {
            let Some((tid, tpath)) = type_of(c.as_ref()) else {
                continue;
            };
            if structural(tid) || !persistable(world, tid) {
                continue;
            }
            seen.insert(tid);
            match actual.iter().find(|(t, _, _)| *t == tid) {
                None => diff.removed_components.push(ComponentRef {
                    source: ce.source,
                    component: tpath.to_string(),
                }),
                Some((_, _, value)) => {
                    let mut paths = Vec::new();
                    diff_paths(
                        c.as_ref(),
                        value.as_ref(),
                        registry,
                        &mut String::new(),
                        &mut paths,
                    );
                    let mut stored: Vec<String> = Vec::new();
                    for p in paths {
                        // Store the deepest serializable value: walk up the path until
                        // the value can be written (e.g. `Name.0` → whole `Name`).
                        let mut path = p.as_str();
                        let (path, text) = loop {
                            let v = element(value.as_ref(), path)
                                .ok_or_else(|| format!("bad path {path}"))?;
                            match to_ron(v, registry) {
                                Ok(t) => break (path.to_string(), t),
                                Err(e) if path.is_empty() => {
                                    return Err(format!("{tpath} cannot be serialized: {e}"));
                                }
                                Err(_) => path = &path[..path.rfind(['.', '[']).unwrap_or(0)],
                            }
                        };
                        // A parent path already stored covers this one.
                        let under = |child: &str, parent: &str| {
                            child.starts_with(&format!("{parent}."))
                                || child.starts_with(&format!("{parent}["))
                        };
                        if stored
                            .iter()
                            .any(|s| s.is_empty() || path == *s || under(&path, s))
                        {
                            continue;
                        }
                        stored.retain(|s| !under(s, &path) && !(path.is_empty()));
                        diff.overrides.retain(|o| {
                            !(o.source == ce.source
                                && o.component == tpath
                                && (path.is_empty() || under(&o.path, &path)))
                        });
                        stored.push(path.clone());
                        diff.overrides.push(PropertyOverride {
                            source: ce.source,
                            component: tpath.to_string(),
                            path,
                            value: text,
                        });
                    }
                }
            }
        }
        for (tid, tpath, value) in &actual {
            if !seen.contains(tid) {
                diff.overrides.push(PropertyOverride {
                    source: ce.source,
                    component: tpath.to_string(),
                    path: String::new(),
                    value: to_ron(value.as_ref(), registry)?,
                });
            }
        }
    }
    Ok(diff)
}

// =====================================================================
// Sync (prefab + overrides → instance)
// =====================================================================

fn component_info(
    world: &World,
    registry: &TypeRegistry,
    tid: TypeId,
) -> Option<(ReflectComponent, bool)> {
    let rc = registry.get(tid)?.data::<ReflectComponent>()?.clone();
    let mutable = world
        .components()
        .get_id(tid)
        .and_then(|c| world.components().get_info(c))
        .map(|i| i.mutable())
        .unwrap_or(true);
    Some((rc, mutable))
}

fn write_component(
    world: &mut World,
    target: Entity,
    value: &dyn PartialReflect,
    registry: &TypeRegistry,
    map: &mut EntityHashMap<Entity>,
) -> Result<(), String> {
    let (tid, tpath) = type_of(value).ok_or("untyped component")?;
    let (rc, mutable) = component_info(world, registry, tid)
        .ok_or_else(|| format!("{tpath} is not a reflected component"))?;
    let mut ewm = world.entity_mut(target);
    if mutable {
        rc.apply_or_insert_mapped(&mut ewm, value, registry, map, RelationshipHookMode::Run);
    } else {
        // Immutable components can't be patched in place: replace them.
        rc.remove(&mut ewm);
        rc.insert(&mut ewm, value, registry);
    }
    Ok(())
}

/// Rebuild an instance from prefab `content` + the overrides stored on its
/// [`PrefabInstance`]. Entities are updated in place (ids are preserved).
pub fn sync_instance(
    world: &mut World,
    root: Entity,
    content: &DynamicWorld,
    registry: &TypeRegistry,
) -> Result<(), String> {
    let inst = world
        .get::<PrefabInstance>(root)
        .cloned()
        .ok_or("not a prefab instance root")?;
    let root_id = *world
        .get::<EditorId>(root)
        .ok_or("instance root has no EditorId")?;
    let ents = content_entities(content)?;
    let croot = content_root(&ents)?;
    let removed = removed_closure(&ents, &inst.removed_objects);
    let mut existing = linked(world, root_id);
    existing.insert(croot.source, root);

    // Map content entities → instance entities (creating new ones as needed).
    let mut map: EntityHashMap<Entity> = EntityHashMap::default();
    for ce in ents.iter().filter(|e| !removed.contains(&e.key)) {
        let target = match existing
            .get(&ce.source)
            .copied()
            .filter(|e| world.get_entity(*e).is_ok())
        {
            Some(e) => e,
            None => world.spawn((SceneObject, EditorId::default())).id(),
        };
        // Keep the nested chain: the content's own link (if this object came from
        // a prefab nested in this prefab) becomes the next level.
        let nested = component_of::<PrefabLink>(ce.entity)
            .and_then(read_link)
            .map(|l| {
                let mut v = vec![NestedLink {
                    instance: l.instance,
                    source: l.source,
                }];
                v.extend(l.nested);
                v
            });
        world.entity_mut(target).insert(PrefabLink {
            instance: root_id,
            source: ce.source,
            nested: nested.unwrap_or_default(),
        });
        map.insert(ce.key, target);
    }

    let mut overrides: HashMap<(EditorId, &str), Vec<&PropertyOverride>> = HashMap::new();
    for o in &inst.overrides {
        overrides
            .entry((o.source, o.component.as_str()))
            .or_default()
            .push(o);
    }
    let removed_components: HashSet<(EditorId, &str)> = inst
        .removed_components
        .iter()
        .map(|c| (c.source, c.component.as_str()))
        .collect();
    let mut errors = Vec::new();

    for ce in ents.iter().filter(|e| !removed.contains(&e.key)) {
        let target = map[&ce.key];
        let is_root = ce.key == croot.key;
        let mut in_content: HashSet<TypeId> = HashSet::new();
        for c in &ce.entity.components {
            let Some((tid, tpath)) = type_of(c.as_ref()) else {
                continue;
            };
            // The root keeps its own parent; ChildOf of other objects is remapped.
            if tid == TypeId::of::<ChildOf>() {
                // ChildOf is an immutable relationship component: insert it
                // directly with the parent remapped into this instance.
                if !is_root {
                    let moved = inst
                        .reparented
                        .iter()
                        .find(|r| r.source == ce.source)
                        .and_then(|r| ents.iter().find(|x| x.source == r.parent))
                        .and_then(|x| map.get(&x.key).copied());
                    if let Some(parent) =
                        moved.or_else(|| read_parent(c.as_ref()).and_then(|p| map.get(&p).copied()))
                    {
                        if world.get::<ChildOf>(target).map(|c| c.parent()) != Some(parent) {
                            world.entity_mut(target).insert(ChildOf(parent));
                        }
                    }
                }
                continue;
            }
            if structural(tid) && !(tid == TypeId::of::<PrefabInstance>() && !is_root) {
                continue;
            }
            in_content.insert(tid);
            if removed_components.contains(&(ce.source, tpath)) {
                if let Some((rc, _)) = component_info(world, registry, tid) {
                    rc.remove(&mut world.entity_mut(target));
                }
                continue;
            }
            let mut value = clone_value(c.as_ref());
            for o in overrides.get(&(ce.source, tpath)).into_iter().flatten() {
                if let Err(e) = apply_override(&mut value, &o.path, &o.value, registry) {
                    errors.push(format!("override {}{}: {e}", o.component, o.path));
                }
            }
            write_component(world, target, value.as_ref(), registry, &mut map)?;
        }
        // Components added on the instance (whole-component overrides).
        for o in overrides
            .iter()
            .filter(|((s, _), _)| *s == ce.source)
            .flat_map(|(_, v)| v.iter())
        {
            let Some(reg) = registry.get_with_type_path(&o.component) else {
                errors.push(format!("unknown component {}", o.component));
                continue;
            };
            let tid = reg.type_id();
            if in_content.contains(&tid) || !o.path.is_empty() {
                continue;
            }
            in_content.insert(tid);
            match from_ron(&o.value, tid, registry) {
                Ok(v) => write_component(world, target, v.as_ref(), registry, &mut map)?,
                Err(e) => errors.push(format!("added {}: {e}", o.component)),
            }
        }
        // Components the prefab no longer has.
        for (tid, _, _) in instance_components(world, target, registry) {
            if !in_content.contains(&tid) {
                if let Some((rc, _)) = component_info(world, registry, tid) {
                    rc.remove(&mut world.entity_mut(target));
                }
            }
        }
    }

    // Instance objects whose prefab object no longer exists (or was removed).
    let keep: HashSet<Entity> = map.values().copied().collect();
    for (_, e) in existing {
        if keep.contains(&e) || world.get_entity(e).is_err() {
            continue;
        }
        // Rescue objects the user added under it before despawning.
        let children: Vec<Entity> = world
            .get::<Children>(e)
            .map(|c| c.iter().collect())
            .unwrap_or_default();
        for c in children {
            if world.get::<PrefabLink>(c).is_none() {
                world.entity_mut(c).insert(ChildOf(root));
            }
        }
        world.entity_mut(e).despawn();
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

// =====================================================================
// Loading & resolution
// =====================================================================

/// Where prefab files come from (editor: asset database; player: manifest).
pub trait PrefabSource {
    fn load(&mut self, id: AssetUuid) -> Result<DynamicWorld, String>;
}

/// Loads prefab files through the [`AssetManifest`].
pub struct FilePrefabSource {
    pub assets_dir: std::path::PathBuf,
    pub manifest: AssetManifest,
    pub registry: TypeRegistryArc,
    pub asset_server: AssetServer,
}

impl PrefabSource for FilePrefabSource {
    fn load(&mut self, id: AssetUuid) -> Result<DynamicWorld, String> {
        let rel = self
            .manifest
            .path(id)
            .ok_or_else(|| format!("prefab {} is not in the asset manifest", id.short()))?;
        let text = std::fs::read_to_string(self.assets_dir.join(rel))
            .map_err(|e| format!("{rel}: {e}"))?;
        crate::scene_io::parse_scene(&text, &self.registry.read(), &self.asset_server)
            .map_err(|e| format!("{rel}: {e}"))
    }
}

/// Load a prefab and expand nested prefab instances inside it (recursively).
/// `chain` detects cycles (A contains B contains A).
pub fn resolve_prefab(
    src: &mut dyn PrefabSource,
    registry: &TypeRegistryArc,
    id: AssetUuid,
    chain: &mut Vec<AssetUuid>,
) -> Result<DynamicWorld, String> {
    if chain.contains(&id) || chain.len() > 16 {
        return Err(format!(
            "prefab cycle: {}",
            chain
                .iter()
                .chain([&id])
                .map(|u| u.short())
                .collect::<Vec<_>>()
                .join(" → ")
        ));
    }
    let dw = src.load(id)?;
    let nested = dw
        .entities
        .iter()
        .any(|e| component_of::<PrefabInstance>(e).is_some());
    if !nested {
        return Ok(dw);
    }
    chain.push(id);
    let r = transform_content(&dw, registry, |scratch| {
        sync_all(scratch, src, registry, chain)
            .map(|_| ())
            .map_err(|e| e.join("; "))
    });
    chain.pop();
    r
}

/// Refresh every outermost instance in `world` from its prefab.
pub fn sync_all(
    world: &mut World,
    src: &mut dyn PrefabSource,
    registry: &TypeRegistryArc,
    chain: &mut Vec<AssetUuid>,
) -> Result<usize, Vec<String>> {
    let roots: Vec<Entity> = world
        .query_filtered::<Entity, With<PrefabInstance>>()
        .iter(world)
        .collect();
    let roots: Vec<Entity> = roots
        .into_iter()
        .filter(|r| is_active_root(world, *r))
        .collect();
    let mut errors = Vec::new();
    let mut n = 0;
    for root in roots {
        let prefab = world.get::<PrefabInstance>(root).unwrap().prefab;
        let result = resolve_prefab(src, registry, prefab, chain)
            .and_then(|content| sync_instance(world, root, &content, &registry.read()));
        match result {
            Ok(()) => n += 1,
            Err(e) => errors.push(format!(
                "{}: {e}",
                world
                    .get::<Name>(root)
                    .map(|n| n.as_str())
                    .unwrap_or("instance")
            )),
        }
    }
    if errors.is_empty() {
        Ok(n)
    } else {
        Err(errors)
    }
}

/// Convenience for the player: refresh instances using the manifest + files.
pub fn sync_all_from_files(
    world: &mut World,
    assets_dir: &std::path::Path,
) -> Result<usize, Vec<String>> {
    let registry = world.resource::<AppTypeRegistry>().0.clone();
    let mut src = FilePrefabSource {
        assets_dir: assets_dir.to_path_buf(),
        manifest: world
            .get_resource::<AssetManifest>()
            .cloned()
            .unwrap_or_default(),
        registry: registry.clone(),
        asset_server: world.resource::<AssetServer>().clone(),
    };
    sync_all(world, &mut src, &registry, &mut Vec::new())
}

// =====================================================================
// Instantiation
// =====================================================================

/// Spawn a new instance of `prefab` from resolved `content`. Every object
/// gets a fresh scene `EditorId` and a [`PrefabLink`]. Returns the root.
pub fn spawn_instance(
    world: &mut World,
    prefab: AssetUuid,
    content: &DynamicWorld,
) -> Result<Entity, String> {
    let ents = content_entities(content)?;
    let croot = content_root(&ents)?;
    let root_id = EditorId::default();
    let root = world
        .spawn((
            SceneObject,
            root_id,
            PrefabInstance {
                prefab,
                ..default()
            },
        ))
        .id();
    let registry = world.resource::<AppTypeRegistry>().0.clone();
    // Sync fills everything in: it creates the other objects and copies the
    // root's components. Seed the root's link first so it maps to the content root.
    world.entity_mut(root).insert(PrefabLink {
        instance: root_id,
        source: croot.source,
        nested: Vec::new(),
    });
    sync_instance(world, root, content, &registry.read())?;
    Ok(root)
}

/// Convert an instance's current state into prefab file content ("Apply").
///
/// Scene ids become source ids; unlinked (added) objects become new prefab
/// objects; links drop one nesting level; the root loses its scene parent.
/// `root_data`: the prefab file's own root `PrefabInstance` (present when the
/// prefab is a *variant*), restored on the root. Call [`normalize_overrides`]
/// on the result (via a scratch world) so nested overrides are recomputed.
pub fn instance_to_prefab_content(
    world: &mut World,
    root: Entity,
    root_transform: Option<Transform>,
    root_data: Option<PrefabInstance>,
) -> Result<DynamicWorld, String> {
    let root_id = *world.get::<EditorId>(root).ok_or("no EditorId")?;
    let mut subtree = Vec::new();
    let mut stack = vec![root];
    while let Some(e) = stack.pop() {
        subtree.push(e);
        if let Some(c) = world.get::<Children>(e) {
            stack.extend(c.iter().filter(|c| world.get::<SceneObject>(*c).is_some()));
        }
    }
    let registry = world.resource::<AppTypeRegistry>().0.clone();
    let reg = registry.read();
    let mut dw = DynamicWorldBuilder::from_world(world, &reg)
        .with_component_filter(persistence_filter())
        .deny_all_resources()
        .extract_entities(subtree.iter().copied())
        .build();
    crate::order_by_hierarchy(world, &mut dw);
    for d in &mut dw.entities {
        let e = d.entity;
        let link = world
            .get::<PrefabLink>(e)
            .filter(|l| l.instance == root_id)
            .cloned();
        let source = match &link {
            Some(l) => l.source,
            None => {
                // An object added on the instance becomes a prefab object: give it a
                // source id and link the scene object to it.
                let s = EditorId::default();
                world.entity_mut(e).insert(PrefabLink {
                    instance: root_id,
                    source: s,
                    nested: Vec::new(),
                });
                s
            }
        };
        let strip = |tid: Option<TypeId>| {
            tid == Some(TypeId::of::<EditorId>())
                || tid == Some(TypeId::of::<PrefabLink>())
                || (e == root
                    && (tid == Some(TypeId::of::<ChildOf>())
                        || tid == Some(TypeId::of::<PrefabInstance>())))
                || (e == root && root_transform.is_some() && tid == Some(TypeId::of::<Transform>()))
        };
        d.components
            .retain(|c| !strip(type_of(c.as_ref()).map(|t| t.0)));
        d.components.push(Box::new(source));
        // Drop one nesting level of the link chain.
        if let Some(l) = &link {
            if let Some((first, rest)) = l.nested.split_first() {
                d.components.push(Box::new(PrefabLink {
                    instance: first.instance,
                    source: first.source,
                    nested: rest.to_vec(),
                }));
            }
        }
        if e == root {
            if let Some(t) = root_transform {
                d.components.push(Box::new(t));
            }
            if let Some(data) = &root_data {
                d.components.push(Box::new(data.clone()));
            }
        }
    }
    Ok(dw)
}

/// Recompute the stored overrides of every outermost instance in `world`
/// by diffing against its prefab.
pub fn normalize_overrides(
    world: &mut World,
    src: &mut dyn PrefabSource,
    registry: &TypeRegistryArc,
) -> Result<usize, Vec<String>> {
    let roots: Vec<Entity> = world
        .query_filtered::<Entity, With<PrefabInstance>>()
        .iter(world)
        .collect();
    let roots: Vec<Entity> = roots
        .into_iter()
        .filter(|r| is_active_root(world, *r))
        .collect();
    let mut errors = Vec::new();
    for root in &roots {
        let prefab = world.get::<PrefabInstance>(*root).unwrap().prefab;
        let r = resolve_prefab(src, registry, prefab, &mut Vec::new())
            .and_then(|content| compute_overrides(world, *root, &content, &registry.read()));
        match r {
            Ok(diff) => {
                let mut inst = world.get_mut::<PrefabInstance>(*root).unwrap();
                if inst.overrides != diff.overrides
                    || inst.removed_components != diff.removed_components
                    || inst.removed_objects != diff.removed_objects
                    || inst.reparented != diff.reparented
                {
                    inst.overrides = diff.overrides;
                    inst.removed_components = diff.removed_components;
                    inst.removed_objects = diff.removed_objects;
                    inst.reparented = diff.reparented;
                }
            }
            Err(e) => errors.push(e),
        }
    }
    if errors.is_empty() {
        Ok(roots.len())
    } else {
        Err(errors)
    }
}

/// Run `f` on a scratch world holding `content` and extract the result.
pub fn transform_content(
    content: &DynamicWorld,
    registry: &TypeRegistryArc,
    f: impl FnOnce(&mut World) -> Result<(), String>,
) -> Result<DynamicWorld, String> {
    let mut scratch = World::new();
    scratch.insert_resource(AppTypeRegistry(registry.clone()));
    write_scene(&mut scratch, content)?;
    f(&mut scratch)?;
    let ents: Vec<Entity> = scratch
        .query_filtered::<Entity, With<SceneObject>>()
        .iter(&scratch)
        .collect();
    let reg = registry.read();
    let mut dw = DynamicWorldBuilder::from_world(&scratch, &reg)
        .with_component_filter(persistence_filter())
        .deny_all_resources()
        .extract_entities(ents.into_iter())
        .build();
    crate::order_by_hierarchy(&scratch, &mut dw);
    Ok(dw)
}

pub fn register(app: &mut App) {
    app.register_type::<PrefabInstance>()
        .register_type::<ReparentOverride>()
        .register_type::<PrefabLink>()
        .register_type::<NestedLink>()
        .register_type::<PropertyOverride>()
        .register_type::<ComponentRef>();
}
