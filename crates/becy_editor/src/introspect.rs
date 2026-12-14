//! ECS introspection for the debuggers: what each system accesses and how
//! it is ordered, which systems touch an entity, and which assets it uses.

use bevy::ecs::component::ComponentId;
use bevy::ecs::query::ComponentAccessKind;
use bevy::ecs::schedule::graph::Direction;
use bevy::ecs::schedule::{NodeId, Schedules};
use bevy::ecs::system::SystemAccess;
use bevy::prelude::*;
use std::collections::HashSet;

/// One system as the system debugger shows it.
#[derive(Clone, Debug, Default)]
pub struct SystemInfo {
    pub schedule: String,
    pub name: String,
    /// Components/resources read (shared access).
    pub reads: Vec<ComponentId>,
    /// Components/resources written (exclusive access).
    pub writes: Vec<ComponentId>,
    /// Needs the whole world (`&mut World` systems).
    pub exclusive: bool,
    /// Reads or writes every component (e.g. `EntityRef` queries).
    pub unbounded: bool,
    /// Ordering: what must run first / afterwards (systems and sets).
    pub after: Vec<String>,
    pub before: Vec<String>,
}

impl SystemInfo {
    /// Does this system access component `c` (read or write)?
    pub fn touches(&self, c: ComponentId) -> bool {
        self.exclusive || self.unbounded || self.reads.contains(&c) || self.writes.contains(&c)
    }
    pub fn writes_component(&self, c: ComponentId) -> bool {
        self.exclusive || self.writes.contains(&c)
    }
}

/// Every system of every (initialized) schedule currently in `Schedules`.
///
/// A running schedule is taken out of `Schedules` while it runs, so calling
/// this from a system misses that schedule; use [`SystemCatalog`] for a
/// complete list.
pub fn system_infos(world: &World) -> Vec<SystemInfo> {
    system_infos_where(world, |_| true)
}

fn system_infos_where(world: &World, keep: impl Fn(&str) -> bool) -> Vec<SystemInfo> {
    let Some(schedules) = world.get_resource::<Schedules>() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (label, schedule) in schedules.iter() {
        if !keep(&format!("{label:?}")) {
            continue;
        }
        let Ok(systems) = schedule.systems_with_access() else {
            continue;
        };
        let systems: Vec<_> = systems.collect();
        let graph = schedule.graph();
        let name_of = |id: NodeId| -> String {
            match id {
                NodeId::System(k) => systems
                    .iter()
                    .find(|(key, _)| *key == k)
                    .map(|(_, s)| short(&s.system().name().to_string()))
                    .unwrap_or_else(|| "?".into()),
                NodeId::Set(k) => graph
                    .system_sets
                    .get(k)
                    .map(|s| format!("set {s:?}"))
                    .unwrap_or_else(|| "set ?".into()),
            }
        };
        for (key, sys) in &systems {
            let mut info = SystemInfo {
                schedule: format!("{label:?}"),
                name: sys.system().name().to_string(),
                ..default()
            };
            match sys.access() {
                SystemAccess::Exclusive => info.exclusive = true,
                SystemAccess::None => {}
                SystemAccess::Shared(set) => match set.combined_access().try_iter_access() {
                    Ok(iter) => {
                        for a in iter {
                            match a {
                                ComponentAccessKind::Shared(c) => info.reads.push(c),
                                ComponentAccessKind::Exclusive(c) => info.writes.push(c),
                                ComponentAccessKind::Archetypal(_) => {}
                            }
                        }
                    }
                    Err(_) => info.unbounded = true,
                },
            }
            let dep = graph.dependency().graph();
            let node = NodeId::System(*key);
            info.after = dep
                .neighbors_directed(node, Direction::Incoming)
                .map(name_of)
                .collect();
            info.before = dep
                .neighbors_directed(node, Direction::Outgoing)
                .map(name_of)
                .collect();
            out.push(info);
        }
    }
    out
}

/// The systems that read or write any of `e`'s components.
pub fn systems_touching(
    world: &World,
    e: Entity,
    systems: &[SystemInfo],
) -> Vec<(SystemInfo, bool)> {
    let Ok(entity) = world.get_entity(e) else {
        return Vec::new();
    };
    let comps: HashSet<ComponentId> = entity.archetype().components().iter().copied().collect();
    systems
        .iter()
        .filter(|s| !s.exclusive && !s.unbounded && comps.iter().any(|c| s.touches(*c)))
        .map(|s| (s.clone(), comps.iter().any(|c| s.writes_component(*c))))
        .collect()
}

/// Systems that can touch *any* entity: exclusive (`&mut World`) systems and
/// ones with unbounded access (e.g. `EntityRef` / `EntityMut` queries).
pub fn systems_touching_everything(systems: &[SystemInfo]) -> Vec<SystemInfo> {
    systems
        .iter()
        .filter(|s| s.exclusive || s.unbounded)
        .cloned()
        .collect()
}

/// Asset handles held by an entity's components (mesh, materials, images, audio, clips…).
pub fn entity_assets(world: &World, e: Entity) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let server = world.get_resource::<AssetServer>();
    let path_of = |id: bevy::asset::UntypedAssetId| {
        server
            .and_then(|s| s.get_path(id))
            .map(|p| p.to_string())
            .unwrap_or_else(|| "(generated)".into())
    };
    if let Some(m) = world.get::<Mesh3d>(e) {
        out.push(("Mesh".into(), path_of(m.0.id().untyped())));
    }
    if let Some(m) = world.get::<MeshMaterial3d<StandardMaterial>>(e) {
        out.push(("Material".into(), path_of(m.0.id().untyped())));
    }
    if let Some(i) = world.get::<ImageNode>(e) {
        out.push(("UI image".into(), path_of(i.image.id().untyped())));
    }
    if let Some(a) = world.get::<AudioPlayer>(e) {
        out.push(("Audio".into(), path_of(a.0.id().untyped())));
    }
    if let Some(g) = world.get::<bevy::animation::graph::AnimationGraphHandle>(e) {
        out.push(("Animation graph".into(), path_of(g.0.id().untyped())));
    }
    // Asset references of authored components (by id, through reflection).
    let registry = world.resource::<AppTypeRegistry>().read();
    let manifest = world.get_resource::<becy_runtime::AssetManifest>();
    if let Ok(entity) = world.get_entity(e) {
        for cid in entity.archetype().components() {
            let Some(tid) = world.components().get_info(*cid).and_then(|i| i.type_id()) else {
                continue;
            };
            let Some(rc) = registry.get(tid).and_then(|r| r.data::<ReflectComponent>()) else {
                continue;
            };
            let Some(value) = rc.reflect(entity) else {
                continue;
            };
            let comp = registry
                .get(tid)
                .map(|r| r.type_info().type_path_table().short_path().to_string())
                .unwrap_or_default();
            find_asset_ids(value.as_partial_reflect(), &mut |id| {
                let path = manifest
                    .and_then(|m| m.path(id))
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("missing {}", id.short()));
                out.push((comp.clone(), path));
            });
        }
    }
    out
}

fn find_asset_ids(v: &dyn PartialReflect, f: &mut dyn FnMut(becy_runtime::AssetUuid)) {
    if let Some(id) = v.try_downcast_ref::<becy_runtime::AssetUuid>() {
        if !id.is_nil() {
            f(*id);
        }
        return;
    }
    use bevy::reflect::ReflectRef;
    match v.reflect_ref() {
        ReflectRef::Struct(s) => (0..s.field_len())
            .filter_map(|i| s.field_at(i))
            .for_each(|x| find_asset_ids(x, f)),
        ReflectRef::TupleStruct(s) => (0..s.field_len())
            .filter_map(|i| s.field(i))
            .for_each(|x| find_asset_ids(x, f)),
        ReflectRef::Tuple(s) => (0..s.field_len())
            .filter_map(|i| s.field(i))
            .for_each(|x| find_asset_ids(x, f)),
        ReflectRef::List(l) => l.iter().for_each(|x| find_asset_ids(x, f)),
        ReflectRef::Array(l) => l.iter().for_each(|x| find_asset_ids(x, f)),
        ReflectRef::Enum(e) => (0..e.field_len())
            .filter_map(|i| e.field_at(i))
            .for_each(|x| find_asset_ids(x, f)),
        _ => {}
    }
}

/// Component name for an id.
pub fn component_name(world: &World, c: ComponentId) -> String {
    world
        .components()
        .get_info(c)
        .map(|i| short(&i.name().to_string()))
        .unwrap_or_else(|| format!("#{}", c.index()))
}

/// `a::b::Type<c::D>` → `Type<D>`.
pub fn short(path: &str) -> String {
    // Drop module paths, including inside generics.
    let mut out = String::with_capacity(path.len());
    let mut seg = String::new();
    for ch in path.chars() {
        match ch {
            '<' | '>' | ',' | ' ' | '(' | ')' | '[' | ']' | ';' | '&' => {
                out.push_str(seg.rsplit("::").next().unwrap_or(&seg));
                seg.clear();
                out.push(ch);
            }
            _ => seg.push(ch),
        }
    }
    out.push_str(seg.rsplit("::").next().unwrap_or(&seg));
    out
}

/// A complete system list, collected across a frame: everything but `First`
/// at the start of a frame, then `First` at its end (each schedule is only
/// visible while it isn't running).
#[derive(Resource, Default)]
pub struct SystemCatalog {
    pub infos: Option<Vec<SystemInfo>>,
    requested: bool,
    pending: Option<Vec<SystemInfo>>,
}

impl SystemCatalog {
    /// Ask for a fresh list (ready after the next frame).
    pub fn refresh(&mut self) {
        self.requested = true;
    }
}

fn catalog_first(world: &mut World) {
    if !world
        .get_resource::<SystemCatalog>()
        .is_some_and(|c| c.requested || c.infos.is_none())
    {
        return;
    }
    let infos = system_infos_where(world, |l| l != "First");
    let mut c = world.resource_mut::<SystemCatalog>();
    c.pending = Some(infos);
    c.requested = false;
}

fn catalog_last(world: &mut World) {
    if !world
        .get_resource::<SystemCatalog>()
        .is_some_and(|c| c.pending.is_some())
    {
        return;
    }
    let first = system_infos_where(world, |l| l == "First");
    let mut c = world.resource_mut::<SystemCatalog>();
    let mut all = c.pending.take().unwrap_or_default();
    all.extend(first);
    c.infos = Some(all);
}

pub(crate) fn register_core(app: &mut App) {
    app.init_resource::<SystemCatalog>()
        .add_systems(First, catalog_first)
        .add_systems(Last, catalog_last);
}
