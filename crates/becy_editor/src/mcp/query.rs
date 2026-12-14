//! Becy's world model as the AI sees it: addressing entities by id, name or
//! hierarchy path, compact summaries, component type lookup, filtering,
//! spatial and relationship queries. Scene objects are identified by their
//! stable `EditorId` (a UUID string); runtime-only entities by `e:<bits>`.

use super::ToolError;
use becy_runtime::prefab::{PrefabInstance, PrefabLink};
use becy_runtime::prelude::*;
use becy_runtime::{EditorId, EntityIndex, ObjectRef, SceneObject, Tags};
use bevy::prelude::*;
use bevy::reflect::{PartialReflect, ReflectRef};
use serde_json::{Value, json};
use std::any::TypeId;

// ---------------------------------------------------------------- ids

pub fn id_string(id: EditorId) -> String {
    id.uuid().to_string()
}

/// The id clients use for `e`.
pub fn entity_id(world: &World, e: Entity) -> String {
    match world.get::<EditorId>(e) {
        Some(id) => id_string(*id),
        None => format!("e:{}", e.to_bits()),
    }
}

pub fn name_of(world: &World, e: Entity) -> String {
    world
        .get::<Name>(e)
        .map(|n| n.as_str().to_string())
        .unwrap_or_else(|| format!("Entity {}", e.index()))
}

/// `{ id, name }` for an EditorId (or just the id if it no longer exists).
pub fn id_label(world: &World, id: EditorId) -> Value {
    match world.get_resource::<EntityIndex>().and_then(|i| i.get(id)) {
        Some(e) => json!({ "id": id_string(id), "name": name_of(world, e) }),
        None => json!({ "id": id_string(id) }),
    }
}

/// `Parent/Child/Grandchild`.
pub fn path_of(world: &World, e: Entity) -> String {
    let mut parts = vec![name_of(world, e)];
    let mut cur = e;
    while let Some(p) = world.get::<ChildOf>(cur) {
        cur = p.parent();
        parts.push(name_of(world, cur));
    }
    parts.reverse();
    parts.join("/")
}

fn parse_editor_id(s: &str) -> Option<EditorId> {
    let u = uuid::Uuid::parse_str(s.trim()).ok()?;
    let (a, b) = u.as_u64_pair();
    Some(EditorId(a, b))
}

/// Scene objects (authored). In Play mode, runtime spawns are included
/// when `runtime` is set.
pub fn scene_entities(world: &mut World, runtime: bool) -> Vec<Entity> {
    let mut out: Vec<Entity> = world
        .query_filtered::<Entity, With<SceneObject>>()
        .iter(world)
        .collect();
    if runtime && !crate::ops::is_editing(world) {
        let extra = crate::runtime_session::runtime_spawned(world);
        out.extend(
            extra
                .into_iter()
                .filter(|e| world.get::<SceneObject>(*e).is_none()),
        );
    }
    out.sort_by_key(|e| e.index());
    out
}

/// Resolve an entity reference: an id (UUID or `e:<bits>`), a hierarchy
/// path (`Player/Camera`) or a unique name.
pub fn resolve(world: &mut World, reference: &str) -> Result<Entity, ToolError> {
    let r = reference.trim();
    if r.is_empty() {
        return Err(ToolError::invalid("empty entity reference"));
    }
    if let Some(id) = parse_editor_id(r) {
        return world.resource::<EntityIndex>().get(id).ok_or_else(|| {
            ToolError::new("ENTITY_NOT_FOUND", format!("No object with id {r}")).hint("It may have been deleted or the scene reloaded. Use find_entities to look it up by name.").detail("entity", r)
        });
    }
    if let Some(bits) = r.strip_prefix("e:") {
        let e = bits
            .parse::<u64>()
            .ok()
            .and_then(Entity::try_from_bits)
            .ok_or_else(|| ToolError::invalid(format!("bad runtime entity id '{r}'")))?;
        if world.get_entity(e).is_err() {
            return Err(ToolError::new("ENTITY_NOT_FOUND", format!("Runtime entity {r} no longer exists")).hint("Runtime entities are temporary; query again with find_entities (include_runtime: true)."));
        }
        return Ok(e);
    }
    let all = scene_entities(world, true);
    let matches: Vec<Entity> = if r.contains('/') {
        all.iter()
            .copied()
            .filter(|e| path_of(world, *e) == r)
            .collect()
    } else {
        all.iter()
            .copied()
            .filter(|e| world.get::<Name>(*e).is_some_and(|n| n.as_str() == r))
            .collect()
    };
    match matches.len() {
        1 => Ok(matches[0]),
        0 => {
            // Case-insensitive, then fuzzy suggestions.
            let ci: Vec<Entity> = all
                .iter()
                .copied()
                .filter(|e| name_of(world, *e).eq_ignore_ascii_case(r))
                .collect();
            if ci.len() == 1 {
                return Ok(ci[0]);
            }
            let mut scored: Vec<(i32, Entity)> = all
                .iter()
                .filter_map(|e| {
                    crate::commands::fuzzy_score(r, &name_of(world, *e)).map(|s| (s, *e))
                })
                .collect();
            scored.sort_by(|a, b| b.0.cmp(&a.0));
            let similar: Vec<Value> = scored
                .iter()
                .take(5)
                .map(|(_, e)| json!({ "id": entity_id(world, *e), "path": path_of(world, *e) }))
                .collect();
            let mut err = ToolError::new(
                "ENTITY_NOT_FOUND",
                format!("No object named '{r}' in the open scene(s)"),
            )
            .detail("entity", r);
            if !similar.is_empty() {
                err = err
                    .hint("Similar objects are listed in details.similar; pass one of their ids.")
                    .detail("similar", similar);
            } else {
                err = err.hint("Use find_entities or inspect_scene to see what exists.");
            }
            Err(err)
        }
        n => Err(
            ToolError::new("AMBIGUOUS_ENTITY", format!("{n} objects are named '{r}'"))
                .hint("Pass an id (details.candidates) or a hierarchy path like 'Parent/Child'.")
                .detail(
                    "candidates",
                    matches
                        .iter()
                        .take(20)
                        .map(|e| json!({ "id": entity_id(world, *e), "path": path_of(world, *e) }))
                        .collect::<Vec<_>>(),
                ),
        ),
    }
}

/// Resolve and require an editable scene object (not a locked scene, not editor infrastructure).
pub fn resolve_editable(
    world: &mut World,
    reference: &str,
) -> Result<(Entity, EditorId), ToolError> {
    let e = resolve(world, reference)?;
    let Some(id) = world.get::<EditorId>(e).copied() else {
        return Err(ToolError::new("NOT_A_SCENE_OBJECT", format!("'{reference}' is a runtime entity, not part of the authored scene")).hint("Runtime entities can be inspected and watched, but scene edits must target authored objects."));
    };
    if !crate::multiscene::is_editable(world, e) {
        return Err(ToolError::new(
            "SCENE_LOCKED",
            format!(
                "'{}' belongs to a locked or hidden scene",
                name_of(world, e)
            ),
        )
        .hint("Ask the user to unlock that scene's tab first."));
    }
    Ok((e, id))
}

// ---------------------------------------------------------------- components

pub fn type_short_name(world: &World, tid: TypeId) -> String {
    let registry = world.resource::<AppTypeRegistry>().read();
    registry
        .get(tid)
        .map(|r| r.type_info().type_path_table().short_path().to_string())
        .unwrap_or_else(|| "?".into())
}

/// Reflected components on `e`: (type id, short name, authored = saved with the scene).
pub fn components_of(world: &World, e: Entity) -> Vec<(TypeId, String, bool)> {
    let Ok(entity) = world.get_entity(e) else {
        return Vec::new();
    };
    let registry = world.resource::<AppTypeRegistry>().read();
    let filter = becy_runtime::persistence_filter();
    let mut out = Vec::new();
    for cid in entity.archetype().components() {
        let Some(tid) = world.components().get_info(*cid).and_then(|i| i.type_id()) else {
            continue;
        };
        let Some(reg) = registry.get(tid) else {
            continue;
        };
        if reg.data::<ReflectComponent>().is_none() {
            continue;
        }
        let short = reg.type_info().type_path_table().short_path().to_string();
        out.push((tid, short, filter.is_allowed_by_id(tid)));
    }
    out.sort_by(|a, b| a.1.cmp(&b.1));
    out
}

/// Components hidden from summaries (bookkeeping, not meaningful to authors).
pub fn is_noise(short: &str) -> bool {
    matches!(
        short,
        "EditorId"
            | "SceneObject"
            | "SceneMember"
            | "ChildOf"
            | "Children"
            | "GlobalTransform"
            | "InheritedVisibility"
            | "ViewVisibility"
            | "TransformTreeChanged"
            | "VisibilityClass"
            | "Aabb"
            | "PrefabLink"
    )
}

/// Look up a reflected component type by short name, full path or display
/// name (case-insensitive).
pub fn resolve_component(world: &World, name: &str) -> Result<(TypeId, String), ToolError> {
    let registry = world.resource::<AppTypeRegistry>().read();
    let wanted = name.trim();
    let mut exact = Vec::new();
    let mut ci = Vec::new();
    for reg in registry.iter() {
        if reg.data::<ReflectComponent>().is_none() {
            continue;
        }
        let info = reg.type_info();
        let short = info.type_path_table().short_path();
        let full = info.type_path();
        let display = becy_runtime::inspect::display_name(info);
        if short == wanted || full == wanted {
            exact.push((reg.type_id(), short.to_string(), full.to_string()));
        } else if short.eq_ignore_ascii_case(wanted) || display.eq_ignore_ascii_case(wanted) {
            ci.push((reg.type_id(), short.to_string(), full.to_string()));
        }
    }
    let list = if exact.is_empty() { ci } else { exact };
    match list.len() {
        1 => Ok((list[0].0, list[0].1.clone())),
        0 => {
            let mut scored: Vec<(i32, String)> = registry
                .iter()
                .filter(|r| r.data::<ReflectComponent>().is_some())
                .filter_map(|r| {
                    let s = r.type_info().type_path_table().short_path().to_string();
                    crate::commands::fuzzy_score(wanted, &s).map(|x| (x, s))
                })
                .collect();
            scored.sort_by(|a, b| b.0.cmp(&a.0));
            Err(ToolError::new("UNKNOWN_COMPONENT_TYPE", format!("No reflected component type '{wanted}'"))
                .hint("Use list_component_types to browse the catalog (game components must be registered with app.register_type).")
                .detail("similar", scored.into_iter().take(6).map(|(_, s)| s).collect::<Vec<_>>()))
        }
        _ => Err(ToolError::new(
            "AMBIGUOUS_COMPONENT_TYPE",
            format!("Several component types are called '{wanted}'"),
        )
        .hint("Pass the full type path.")
        .detail(
            "candidates",
            list.iter().map(|l| l.2.clone()).collect::<Vec<_>>(),
        )),
    }
}

// ---------------------------------------------------------------- summaries

/// One line of an entity listing.
pub fn summary(world: &World, e: Entity) -> Value {
    let comps: Vec<String> = components_of(world, e)
        .into_iter()
        .filter(|(_, s, _)| !is_noise(s))
        .map(|(_, s, _)| s)
        .collect();
    let mut v = json!({
        "id": entity_id(world, e),
        "name": name_of(world, e),
        "path": path_of(world, e),
        "components": comps,
    });
    if let Some(gt) = world.get::<GlobalTransform>(e) {
        v["position"] = vec3(gt.translation());
    }
    if let Some(c) = world.get::<Children>(e) {
        v["children"] = json!(c.len());
    }
    if let Some(p) = world.get::<PrefabInstance>(e) {
        v["prefab"] = json!(asset_path(world, p.prefab));
    }
    if world.get::<EditorId>(e).is_none() {
        v["runtime_only"] = json!(true);
    }
    v
}

pub fn vec3(v: Vec3) -> Value {
    json!([round(v.x), round(v.y), round(v.z)])
}

pub fn round(x: f32) -> f64 {
    ((x as f64) * 10_000.0).round() / 10_000.0
}

pub fn asset_path(world: &World, id: becy_runtime::AssetUuid) -> Value {
    if id.is_nil() {
        return Value::Null;
    }
    if let Some(r) = world
        .get_resource::<crate::assets::AssetDatabase>()
        .and_then(|db| db.get(id))
    {
        return json!(r.path);
    }
    // A prefab created this session, not scanned yet.
    if let Some(p) = world
        .get_resource::<crate::prefabs::PrefabCache>()
        .and_then(|c| c.pending_path(id))
    {
        let assets = world
            .resource::<crate::state::EditorDocument>()
            .assets_dir();
        return json!(
            becy_runtime::assets_rel(&assets, p).unwrap_or_else(|| p.display().to_string())
        );
    }
    json!(format!("missing:{}", id.uuid()))
}

/// The scene an entity belongs to (multi-scene editing).
pub fn scene_name(world: &World, e: Entity) -> Option<String> {
    let h = crate::multiscene::scene_of(world, e)?;
    world
        .get_resource::<crate::multiscene::OpenScenes>()?
        .get(h)
        .map(|s| s.name())
}

// ---------------------------------------------------------------- filtering

/// Entity filter shared by find_entities, inspect_scene and spatial queries.
#[derive(Default, Debug, Clone)]
pub struct Filter {
    pub name: Option<String>,
    pub component: Option<TypeId>,
    pub tag: Option<String>,
    pub asset: Option<String>,
    pub prefab: Option<String>,
    pub under: Option<Entity>,
}

impl Filter {
    pub fn from_args(world: &mut World, a: &Value) -> Result<Self, ToolError> {
        let s = |k: &str| {
            a.get(k)
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .filter(|s| !s.is_empty())
        };
        let component = match s("component") {
            Some(c) => Some(resolve_component(world, &c)?.0),
            None => None,
        };
        let under = match s("under") {
            Some(u) => Some(resolve(world, &u)?),
            None => None,
        };
        Ok(Self {
            name: s("name"),
            component,
            tag: s("tag"),
            asset: s("asset"),
            prefab: s("prefab"),
            under,
        })
    }
    pub fn is_empty(&self) -> bool {
        self.name.is_none()
            && self.component.is_none()
            && self.tag.is_none()
            && self.asset.is_none()
            && self.prefab.is_none()
            && self.under.is_none()
    }
    pub fn matches(&self, world: &World, e: Entity) -> bool {
        if let Some(n) = &self.name {
            let name = name_of(world, e).to_lowercase();
            let n = n.to_lowercase();
            let ok = if let Some(p) = n.strip_suffix('*') {
                name.starts_with(p)
            } else {
                name.contains(&n)
            };
            if !ok {
                return false;
            }
        }
        if let Some(t) = self.component {
            let Some(cid) = world.components().get_id(t) else {
                return false;
            };
            if !world.get_entity(e).is_ok_and(|r| r.contains_id(cid)) {
                return false;
            }
        }
        if let Some(tag) = &self.tag {
            if !world
                .get::<Tags>(e)
                .is_some_and(|t| t.0.iter().any(|x| x.eq_ignore_ascii_case(tag)))
            {
                return false;
            }
        }
        if let Some(asset) = &self.asset {
            let a = asset.to_lowercase();
            if !crate::introspect::entity_assets(world, e)
                .iter()
                .any(|(_, p)| p.to_lowercase().contains(&a))
            {
                return false;
            }
        }
        if let Some(prefab) = &self.prefab {
            let p = prefab.to_lowercase();
            let root = becy_runtime::prefab::instance_root_of(world, e)
                .and_then(|id| world.resource::<EntityIndex>().get(id));
            let path = root.and_then(|r| world.get::<PrefabInstance>(r)).map(|i| {
                asset_path(world, i.prefab)
                    .as_str()
                    .unwrap_or("")
                    .to_lowercase()
            });
            if !path.is_some_and(|x| x.contains(&p)) {
                return false;
            }
        }
        if let Some(root) = self.under {
            let mut cur = e;
            let mut found = false;
            while let Some(p) = world.get::<ChildOf>(cur) {
                cur = p.parent();
                if cur == root {
                    found = true;
                    break;
                }
            }
            if !found {
                return false;
            }
        }
        true
    }
}

// ---------------------------------------------------------------- spatial

/// World-space bounds of an entity: from its `Aabb` when it has one, else a point.
pub fn world_bounds(world: &World, e: Entity) -> Option<(Vec3, Vec3)> {
    let gt = world.get::<GlobalTransform>(e)?;
    if let Some(aabb) = world.get::<bevy::camera::primitives::Aabb>(e) {
        let c = Vec3::from(aabb.center);
        let h = Vec3::from(aabb.half_extents);
        let affine = gt.affine();
        let mut lo = Vec3::splat(f32::MAX);
        let mut hi = Vec3::splat(f32::MIN);
        for i in 0..8 {
            let corner = c + h * Vec3::new(
                if i & 1 == 0 { -1.0 } else { 1.0 },
                if i & 2 == 0 { -1.0 } else { 1.0 },
                if i & 4 == 0 { -1.0 } else { 1.0 },
            );
            let p = affine.transform_point3(corner);
            lo = lo.min(p);
            hi = hi.max(p);
        }
        return Some((lo, hi));
    }
    // No render bounds yet (headless, or not computed this frame): derive
    // them from the primitive shape.
    if let Some(shape) = world.get::<becy_runtime::MeshShape>(e) {
        let mesh = shape.to_mesh();
        let local = match mesh.attribute(Mesh::ATTRIBUTE_POSITION) {
            Some(bevy::mesh::VertexAttributeValues::Float32x3(v)) if !v.is_empty() => {
                Some(v.iter().fold(
                    (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)),
                    |(lo, hi), p| (lo.min(Vec3::from(*p)), hi.max(Vec3::from(*p))),
                ))
            }
            _ => None,
        };
        if let Some((mn, mx)) = local {
            let c = (mn + mx) / 2.0;
            let h = (mx - mn) / 2.0;
            let affine = gt.affine();
            let mut lo = Vec3::splat(f32::MAX);
            let mut hi = Vec3::splat(f32::MIN);
            for i in 0..8 {
                let corner = c + h * Vec3::new(
                    if i & 1 == 0 { -1.0 } else { 1.0 },
                    if i & 2 == 0 { -1.0 } else { 1.0 },
                    if i & 4 == 0 { -1.0 } else { 1.0 },
                );
                let p = affine.transform_point3(corner);
                lo = lo.min(p);
                hi = hi.max(p);
            }
            return Some((lo, hi));
        }
    }
    let p = gt.translation();
    Some((p, p))
}

/// Bounds of an object including its descendants.
pub fn subtree_bounds(world: &World, e: Entity) -> Option<(Vec3, Vec3)> {
    let mut all = Vec::new();
    crate::ops::descendants(world, e, &mut all);
    let mut acc: Option<(Vec3, Vec3)> = None;
    for x in all {
        if let Some((lo, hi)) = world_bounds(world, x) {
            acc = Some(match acc {
                Some((a, b)) => (a.min(lo), b.max(hi)),
                None => (lo, hi),
            });
        }
    }
    acc
}

// ---------------------------------------------------------------- relationships

/// Every `ObjectRef` inside `e`'s components: (component, target id).
pub fn object_refs(world: &World, e: Entity) -> Vec<(String, EditorId)> {
    let mut out = Vec::new();
    let Ok(entity) = world.get_entity(e) else {
        return out;
    };
    let registry = world.resource::<AppTypeRegistry>().read();
    for cid in entity.archetype().components() {
        let Some(tid) = world.components().get_info(*cid).and_then(|i| i.type_id()) else {
            continue;
        };
        if tid == TypeId::of::<EditorId>()
            || tid == TypeId::of::<PrefabLink>()
            || tid == TypeId::of::<PrefabInstance>()
        {
            continue;
        }
        let Some(reg) = registry.get(tid) else {
            continue;
        };
        let Some(rc) = reg.data::<ReflectComponent>() else {
            continue;
        };
        let Some(value) = rc.reflect(entity) else {
            continue;
        };
        let comp = reg.type_info().type_path_table().short_path().to_string();
        walk_refs(value.as_partial_reflect(), 0, &mut |id| {
            out.push((comp.clone(), id))
        });
    }
    out
}

fn walk_refs(v: &dyn PartialReflect, depth: usize, f: &mut dyn FnMut(EditorId)) {
    if depth > 8 {
        return;
    }
    if let Some(r) = v.try_downcast_ref::<ObjectRef>() {
        if let Some(id) = r.0 {
            f(id);
        }
        return;
    }
    if let Some(id) = v.try_downcast_ref::<EditorId>() {
        f(*id);
        return;
    }
    match v.reflect_ref() {
        ReflectRef::Struct(s) => (0..s.field_len())
            .filter_map(|i| s.field_at(i))
            .for_each(|x| walk_refs(x, depth + 1, f)),
        ReflectRef::TupleStruct(s) => (0..s.field_len())
            .filter_map(|i| s.field(i))
            .for_each(|x| walk_refs(x, depth + 1, f)),
        ReflectRef::Tuple(s) => (0..s.field_len())
            .filter_map(|i| s.field(i))
            .for_each(|x| walk_refs(x, depth + 1, f)),
        ReflectRef::List(l) => l.iter().take(256).for_each(|x| walk_refs(x, depth + 1, f)),
        ReflectRef::Array(l) => l.iter().take(256).for_each(|x| walk_refs(x, depth + 1, f)),
        ReflectRef::Enum(en) => (0..en.field_len())
            .filter_map(|i| en.field_at(i))
            .for_each(|x| walk_refs(x, depth + 1, f)),
        _ => {}
    }
}

/// Other scene objects that reference `id` through an `ObjectRef`.
pub fn referenced_by(world: &mut World, id: EditorId) -> Vec<(Entity, String)> {
    let all = scene_entities(world, false);
    let mut out = Vec::new();
    for e in all {
        for (comp, target) in object_refs(world, e) {
            if target == id {
                out.push((e, comp));
            }
        }
    }
    out
}

pub fn light_summary(world: &World, e: Entity) -> Option<Value> {
    let l = world.get::<LightKind>(e)?;
    let gt = world.get::<GlobalTransform>(e).copied().unwrap_or_default();
    Some(json!({
        "id": entity_id(world, e),
        "name": name_of(world, e),
        "kind": super::reflect_json::to_json_simple(world, l),
        "position": vec3(gt.translation()),
        "forward": vec3(gt.forward().as_vec3()),
        "visible": world.get::<Visibility>(e).is_none_or(|v| *v != Visibility::Hidden),
    }))
}
