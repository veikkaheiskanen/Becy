//! Component library: every component a user can add, discovered from the
//! type registry (no manual lists), grouped by category
//! (`@ComponentCategory` or derived from the crate), described by the
//! type's doc comment, and linked to its source code when known.

use super::reflect_ui::default_value;
use crate::state::*;
use becy_runtime::inspect::{component_category, type_summary};
use bevy::prelude::*;
use bevy_egui::egui::{self, RichText, Ui};
use std::any::TypeId;

/// Drag payload: a component type (drop on an object, the Inspector or the viewport).
#[derive(Clone, Copy, Debug)]
pub struct ComponentDrag(pub TypeId);

#[derive(Clone, Debug)]
pub struct ComponentInfo {
    pub type_id: TypeId,
    pub name: String,
    pub path: String,
    pub category: String,
    pub summary: Option<String>,
    pub docs: Option<String>,
}

/// Editor plumbing that must never be added by hand.
fn excluded(world: &World, tid: TypeId) -> bool {
    use becy_runtime::prefab::{PrefabInstance, PrefabLink};
    let plumbing = [
        TypeId::of::<becy_runtime::SceneObject>(),
        TypeId::of::<becy_runtime::EditorId>(),
        TypeId::of::<PrefabInstance>(),
        TypeId::of::<PrefabLink>(),
        TypeId::of::<crate::multiscene::SceneMember>(),
        TypeId::of::<ChildOf>(),
        TypeId::of::<Children>(),
        TypeId::of::<Name>(),
        TypeId::of::<Visibility>(),
        TypeId::of::<GlobalTransform>(),
        TypeId::of::<InheritedVisibility>(),
        TypeId::of::<ViewVisibility>(),
    ];
    let _ = world;
    plumbing.contains(&tid) || !becy_runtime::persistence_filter().is_allowed_by_id(tid)
}

/// All addable components (reflected, constructible, not plumbing).
pub fn library(world: &World) -> Vec<ComponentInfo> {
    let registry = world.resource::<AppTypeRegistry>().read();
    let mut v: Vec<ComponentInfo> = registry
        .iter()
        // Resources are components on resource entities in Bevy 0.20 (and register
        // ReflectComponent too); they belong in the Resources panel, not here.
        .filter(|r| {
            r.data::<ReflectComponent>().is_some()
                && r.data::<ReflectResource>().is_none()
                && !excluded(world, r.type_id())
        })
        .filter(|r| default_value(&registry, r.type_id()).is_some())
        .map(|r| {
            let info = r.type_info();
            ComponentInfo {
                type_id: r.type_id(),
                name: becy_runtime::inspect::display_name(info),
                path: info.type_path().to_string(),
                category: component_category(info),
                summary: type_summary(info),
                docs: info.docs().map(|d| {
                    d.trim()
                        .replace("[`", "")
                        .replace("`]", "")
                        .replace('`', "")
                }),
            }
        })
        .collect();
    // Game first, then scene/rendering, engine last.
    let rank = |c: &str| match c.split('/').next().unwrap_or("") {
        "Gameplay" => 0,
        "Scene" | "Rendering" | "Transform" => 1,
        "Engine" | "Window" => 3,
        _ => 2,
    };
    v.sort_by(|a, b| {
        (rank(&a.category), &a.category, &a.name).cmp(&(rank(&b.category), &b.category, &b.name))
    });
    v
}

#[derive(Resource, Default)]
struct LibraryUi {
    search: String,
    selected: Option<TypeId>,
}

enum Action {
    AddToSelection(TypeId),
    CreateObject(TypeId),
    SelectAllWith(TypeId),
    OpenSource(String),
}

pub fn components_ui(world: &mut World, ui: &mut Ui) {
    world.init_resource::<LibraryUi>();
    let mut st = world.remove_resource::<LibraryUi>().unwrap();
    let lib = library(world);
    let q = st.search.to_lowercase();
    let mut actions = Vec::new();
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut st.search)
                .hint_text(format!(
                    "{}  Search components",
                    crate::icons::MAGNIFYING_GLASS
                ))
                .desired_width(260.0),
        );
        ui.weak(format!(
            "{} components · drag one onto an object, the Inspector or the viewport",
            lib.len()
        ));
    });
    ui.separator();
    let filtered: Vec<&ComponentInfo> = lib
        .iter()
        .filter(|c| {
            q.is_empty()
                || c.name.to_lowercase().contains(&q)
                || c.category.to_lowercase().contains(&q)
                || c.docs
                    .as_ref()
                    .is_some_and(|d| d.to_lowercase().contains(&q))
        })
        .collect();
    let selected = st.selected;
    egui::Panel::right("component_details")
        .resizable(true)
        .default_size(320.0)
        .show(ui, |ui| {
            let Some(c) = selected.and_then(|t| lib.iter().find(|c| c.type_id == t)) else {
                ui.weak("Select a component to see its documentation.");
                return;
            };
            ui.heading(&c.name);
            ui.weak(format!("{} · {}", c.category, c.path));
            ui.separator();
            egui::ScrollArea::vertical()
                .max_height(180.0)
                .show(ui, |ui| match &c.docs {
                    Some(d) => {
                        ui.label(d);
                    }
                    None => {
                        ui.weak("No documentation. Add a /// doc comment to the type.");
                    }
                });
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        !world.resource::<Selection>().is_empty(),
                        egui::Button::new("Add to selected"),
                    )
                    .clicked()
                {
                    actions.push(Action::AddToSelection(c.type_id));
                }
                if ui.button("Create object").clicked() {
                    actions.push(Action::CreateObject(c.type_id));
                }
                if ui.button("Select all with it").clicked() {
                    actions.push(Action::SelectAllWith(c.type_id));
                }
                if crate::rust::source_location(world, &c.path).is_some()
                    && ui.button("Open source").clicked()
                {
                    actions.push(Action::OpenSource(c.path.clone()));
                }
            });
        });
    // Group by category (the library is already sorted by category).
    let mut groups: Vec<(&str, Vec<&ComponentInfo>)> = Vec::new();
    for c in &filtered {
        match groups.last_mut() {
            Some((cat, v)) if *cat == c.category => v.push(c),
            _ => groups.push((&c.category, vec![c])),
        }
    }
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for (cat, items) in groups {
                let engine = cat.starts_with("Engine") || cat.starts_with("Window");
                egui::CollapsingHeader::new(
                    RichText::new(format!("{cat} ({})", items.len())).strong(),
                )
                .id_salt(("lib_cat", cat))
                .default_open(!engine)
                .open(if q.is_empty() { None } else { Some(true) })
                .show(ui, |ui| {
                    for c in items {
                        ui.horizontal(|ui| {
                            let r = ui
                                .dnd_drag_source(
                                    egui::Id::new(("comp_drag", c.type_id)),
                                    ComponentDrag(c.type_id),
                                    |ui| {
                                        ui.add(
                                            egui::Button::selectable(
                                                selected == Some(c.type_id),
                                                &c.name,
                                            )
                                            .frame_when_inactive(false),
                                        )
                                    },
                                )
                                .inner;
                            if r.clicked() {
                                st.selected = Some(c.type_id);
                            }
                            if r.double_clicked() {
                                actions.push(Action::AddToSelection(c.type_id));
                            }
                            if let Some(s) = &c.summary {
                                ui.label(RichText::new(s).small().color(crate::theme::muted()));
                            }
                        });
                    }
                });
            }
        });
    world.insert_resource(st);
    for a in actions {
        match a {
            Action::AddToSelection(t) => add_to_selection(world, t),
            Action::CreateObject(t) => {
                crate::create::perform(world, crate::create::CreateItem::Component(t), None);
            }
            Action::SelectAllWith(t) => select_all_with(world, t),
            Action::OpenSource(p) => crate::rust::open_type_source(world, &p),
        }
    }
}

/// Initial value of a component when the user adds it to an object, for types
/// whose good default depends on the object (e.g. a collider fitted to the
/// mesh). Types without a hook use their reflected `Default`.
pub type ComponentDefaultFn =
    std::sync::Arc<dyn Fn(&mut World, Entity) -> Option<Box<dyn PartialReflect>> + Send + Sync>;

#[derive(Resource, Default, Clone)]
pub struct ComponentDefaults(std::collections::HashMap<TypeId, ComponentDefaultFn>);

impl ComponentDefaults {
    pub fn register<T: Reflect>(
        &mut self,
        f: impl Fn(&mut World, Entity) -> Option<T> + Send + Sync + 'static,
    ) {
        self.0.insert(
            TypeId::of::<T>(),
            std::sync::Arc::new(move |w, e| {
                f(w, e).map(|v| Box::new(v) as Box<dyn PartialReflect>)
            }),
        );
    }
}

/// The value to add for `tid` on `entity`: the registered hook's, else the reflected default.
pub fn initial_value(
    world: &mut World,
    tid: TypeId,
    entity: Option<Entity>,
) -> Option<Box<dyn PartialReflect>> {
    let hook = world
        .get_resource::<ComponentDefaults>()
        .and_then(|d| d.0.get(&tid).cloned());
    if let (Some(hook), Some(e)) = (hook, entity) {
        if let Some(v) = hook(world, e) {
            return Some(v);
        }
    }
    let reg = world.resource::<AppTypeRegistry>().read();
    default_value(&reg, tid)
}

/// Add a default component to every selected object (one undo step).
pub fn add_to_selection(world: &mut World, tid: TypeId) {
    let ids = world.resource::<Selection>().ids().to_vec();
    add_to_objects(world, &ids, tid);
}

pub fn add_to_objects(world: &mut World, ids: &[becy_runtime::EditorId], tid: TypeId) {
    if initial_value(world, tid, None).is_none() {
        return;
    }
    crate::history::begin(world, "Add component");
    for id in ids {
        let entity = find_by_id(world, *id);
        let has = entity
            .and_then(|e| crate::history::read_component(world, e, tid))
            .is_some();
        if has {
            continue;
        }
        let Some(value) = initial_value(world, tid, entity) else {
            continue;
        };
        match crate::history::SetComponent::new(world, *id, tid, Some(value)) {
            Ok(c) => {
                let _ = crate::history::execute(world, c);
            }
            Err(e) => world.resource::<ConsoleLog>().error(e),
        }
    }
    crate::history::commit(world);
}

/// Code → scene navigation: select every object that has the component.
pub fn select_all_with(world: &mut World, tid: TypeId) {
    let Some(cid) = world.components().get_id(tid) else {
        world.resource_mut::<Selection>().clear();
        return;
    };
    let ids: Vec<becy_runtime::EditorId> = world
        .query_filtered::<(Entity, &becy_runtime::EditorId), With<becy_runtime::SceneObject>>()
        .iter(world)
        .filter(|(e, _)| world.entity(*e).contains_id(cid))
        .map(|(_, id)| *id)
        .collect();
    let n = ids.len();
    world.resource_mut::<Selection>().set_many(ids);
    world
        .resource::<ConsoleLog>()
        .info(format!("Selected {n} object(s)"));
}
