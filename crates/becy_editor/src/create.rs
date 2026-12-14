//! Data-driven "Create" menu: Unity's GameObject menu / Godot's "Add Child
//! Node", built from a registry instead of hard-coded buttons.
//!
//! Sources, in menu order:
//! 1. registered entries (`CreateRegistry`): built-ins + project/plugins via
//!    `EditorAppExt::register_create_entry`;
//! 2. **Prefabs** and **Models** from the asset database;
//! 3. **From Component**: any reflected component — an object carrying it.

use crate::history::{self, SpawnObjects};
use crate::ops::{self, Preset};
use crate::state::*;
use becy_runtime::AssetUuid;
use becy_runtime::prelude::*;
use bevy::prelude::*;
use bevy_egui::egui::{self, Ui};
use std::any::TypeId;
use std::sync::Arc;

pub type BuildFn = Arc<dyn Fn(&mut World, Option<Entity>) -> Entity + Send + Sync>;

#[derive(Clone)]
pub struct CreateEntry {
    /// Menu path, `/`-separated: "3D Object/Cube".
    pub path: String,
    pub tooltip: String,
    pub build: BuildFn,
}

#[derive(Resource, Clone)]
pub struct CreateRegistry {
    pub entries: Vec<CreateEntry>,
}

/// A bare scene object (identity, name, transform, visibility).
pub fn empty_object(world: &mut World, name: &str, parent: Option<Entity>) -> Entity {
    let e = ops::spawn_preset_raw(world, Preset::Empty, parent);
    world.entity_mut(e).insert(Name::new(name.to_string()));
    e
}

fn preset(p: Preset) -> BuildFn {
    Arc::new(move |w, parent| ops::spawn_preset_raw(w, p, parent))
}

impl Default for CreateRegistry {
    fn default() -> Self {
        let mut r = Self {
            entries: Vec::new(),
        };
        r.add(
            "Empty",
            "An object with only a transform (group things under it)",
            preset(Preset::Empty),
        );
        for p in Preset::MESHES {
            r.add(
                &format!("3D Object/{}", p.label()),
                "A primitive mesh with a material",
                preset(p),
            );
        }
        r.add(
            "3D Object/Terrain",
            "Ground from a heightmap image (pick one in Terrain › Heightmap), with a matching heightfield collider",
            Arc::new(|w, parent| {
                let e = empty_object(w, "Terrain", parent);
                let t = becy_runtime::physics::Terrain::default();
                w.entity_mut(e).insert((
                    becy_runtime::physics::PhysicsCollider::new(becy_runtime::physics::ColliderShape::Heightfield { heightmap: t.heightmap, size: t.size, height: t.height }),
                    t,
                    SimpleMaterial { base_color: Color::srgb(0.35, 0.5, 0.3), roughness: 0.9, ..default() },
                ));
                e
            }),
        );
        for p in Preset::LIGHTS {
            r.add(&format!("Light/{}", p.label()), "", preset(p));
        }
        r.add(
            "Camera",
            "A game camera (used in Play mode)",
            preset(Preset::Camera),
        );
        r.add(
            "Gameplay/Spawn Point",
            "A tagged location your game code looks up at runtime",
            Arc::new(|w, parent| {
                let e = empty_object(w, "Spawn Point", parent);
                w.entity_mut(e).insert(SpawnPoint {
                    tag: "player".into(),
                });
                e
            }),
        );
        r.add(
            "Gameplay/Interactable",
            "Something the player uses with the Interact action (E / pad West): doors, levers, NPCs",
            Arc::new(|w, parent| {
                let e = ops::spawn_preset_raw(w, Preset::Cube, parent);
                w.entity_mut(e).insert((Name::new("Interactable"), becy_runtime::interaction::Interactable { prompt: "Use".into(), ..default() }));
                e
            }),
        );
        r.add(
            "Gameplay/Pickup",
            "An item collected into the player's Inventory on touch (or with Interact)",
            Arc::new(|w, parent| {
                let e = ops::spawn_preset_raw(w, Preset::Sphere, parent);
                w.entity_mut(e).insert((
                    Name::new("Pickup"),
                    Transform::from_xyz(0.0, 0.5, 0.0).with_scale(Vec3::splat(0.4)),
                    SimpleMaterial {
                        base_color: Color::srgb(1.0, 0.8, 0.2),
                        metallic: 0.9,
                        roughness: 0.3,
                        ..default()
                    },
                    becy_runtime::interaction::Pickup::default(),
                ));
                e
            }),
        );
        r.add(
            "Gameplay/Chest",
            "An interactable with an Inventory: the player collects its items",
            Arc::new(|w, parent| {
                let e = ops::spawn_preset_raw(w, Preset::Cube, parent);
                w.entity_mut(e).insert((
                    Name::new("Chest"),
                    Transform::from_xyz(0.0, 0.4, 0.0).with_scale(Vec3::new(1.0, 0.8, 0.6)),
                    SimpleMaterial {
                        base_color: Color::srgb(0.55, 0.35, 0.2),
                        ..default()
                    },
                    becy_runtime::interaction::Interactable {
                        prompt: "Open chest".into(),
                        once: true,
                        ..default()
                    },
                    becy_runtime::interaction::Inventory {
                        items: vec![becy_runtime::interaction::ItemStack {
                            item: "coin".into(),
                            count: 10,
                        }],
                        slots: 0,
                    },
                ));
                e
            }),
        );
        r.add(
            "Gameplay/Trigger Volume",
            "Reports TriggerEntered/TriggerExited messages for TriggerActivator entities",
            Arc::new(|w, parent| {
                let e = empty_object(w, "Trigger", parent);
                w.entity_mut(e)
                    .insert((TriggerVolume::default(), Transform::from_xyz(0.0, 1.0, 0.0)));
                e
            }),
        );
        r
    }
}

impl CreateRegistry {
    pub fn add(&mut self, path: &str, tooltip: &str, build: BuildFn) {
        self.entries.push(CreateEntry {
            path: path.to_string(),
            tooltip: tooltip.to_string(),
            build,
        });
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum CreateItem {
    Entry(usize),
    Prefab(AssetUuid),
    Model(AssetUuid),
    Component(TypeId),
}

/// Create an item as one undo step and select it.
pub fn perform(world: &mut World, item: CreateItem, parent: Option<Entity>) -> Option<Entity> {
    let e = match item {
        CreateItem::Entry(i) => {
            let entry = world.resource::<CreateRegistry>().entries.get(i)?.clone();
            let e = (entry.build)(world, parent);
            let name = entry
                .path
                .rsplit('/')
                .next()
                .unwrap_or(&entry.path)
                .to_string();
            record(world, e, &format!("Create {name}"));
            e
        }
        CreateItem::Component(tid) => {
            let registry = world.resource::<AppTypeRegistry>().clone();
            let (short, value, rc) = {
                let reg = registry.read();
                let r = reg.get(tid)?;
                let rc = r.data::<ReflectComponent>()?.clone();
                let value = crate::ui::reflect_ui::default_value(&reg, tid)?;
                (
                    r.type_info().type_path_table().short_path().to_string(),
                    value,
                    rc,
                )
            };
            let e = empty_object(world, &short, parent);
            rc.insert(&mut world.entity_mut(e), value.as_ref(), &registry.read());
            record(world, e, &format!("Create {short}"));
            e
        }
        CreateItem::Prefab(id) => {
            let root = crate::prefabs::instantiate(world, id).ok()?;
            if let Some(p) = parent {
                let (rid, pid) = (
                    world.get::<EditorId>(root).copied()?,
                    world.get::<EditorId>(p).copied()?,
                );
                let _ = history::execute(world, history::Reparent::new(rid, Some(pid)));
            }
            root
        }
        CreateItem::Model(id) => {
            crate::assets::place_asset(world, id, None);
            primary_entity(world)?
        }
    };
    let name = world
        .get::<Name>(e)
        .map(|n| n.as_str().to_string())
        .unwrap_or_else(|| "object".into());
    crate::feedback::report(
        world,
        crate::design::Tone::Success,
        crate::icons::PLUS_CIRCLE,
        format!("Created {name}"),
    );
    Some(e)
}

/// Run a Create entry by path ("Gameplay/Turret") as one undo step, placed
/// at `position` when given, and select it.
pub fn create_entry_at(
    world: &mut World,
    path: &str,
    position: Option<Vec3>,
    parent: Option<Entity>,
) -> Option<Entity> {
    let entry = world
        .resource::<CreateRegistry>()
        .entries
        .iter()
        .find(|e| e.path == path)?
        .clone();
    let e = (entry.build)(world, parent);
    if let (Some(p), Some(mut t)) = (position, world.get_mut::<Transform>(e)) {
        // Keep the entry's height above the surface (objects rest on it).
        t.translation = p + Vec3::Y * t.translation.y;
    }
    let name = entry
        .path
        .rsplit('/')
        .next()
        .unwrap_or(&entry.path)
        .to_string();
    record(world, e, &format!("Create {name}"));
    Some(e)
}

fn record(world: &mut World, e: Entity, label: &str) {
    if let Some(id) = world.get::<EditorId>(e).copied() {
        world.resource_mut::<Selection>().set(id);
    }
    let cmd = SpawnObjects::capture(world, label, &[e]);
    history::record(world, cmd);
}

/// Draw the Create menu (nested by path). Chosen items are pushed to `out`.
pub fn create_menu(
    ui: &mut Ui,
    world: &World,
    parent: Option<Entity>,
    out: &mut Vec<(CreateItem, Option<Entity>)>,
) {
    let entries = world.resource::<CreateRegistry>().entries.clone();
    let items: Vec<(String, String, CreateItem)> = entries
        .iter()
        .enumerate()
        .map(|(i, e)| (e.path.clone(), e.tooltip.clone(), CreateItem::Entry(i)))
        .collect();
    menu_level(ui, &items, "", parent, out);

    // Assets: prefabs and models from the database.
    if let Some(db) = world.get_resource::<crate::assets::AssetDatabase>() {
        let mut prefabs: Vec<(String, AssetUuid)> = db
            .records()
            .filter(|r| r.kind == crate::assets::AssetKind::Prefab)
            .map(|r| (r.path.clone(), r.uuid))
            .collect();
        let mut models: Vec<(String, AssetUuid)> = db
            .records()
            .filter(|r| r.kind == crate::assets::AssetKind::Model)
            .map(|r| (r.path.clone(), r.uuid))
            .collect();
        prefabs.sort();
        models.sort();
        if !prefabs.is_empty() || !models.is_empty() {
            ui.separator();
        }
        if !prefabs.is_empty() {
            ui.menu_button("Prefab", |ui| {
                for (p, id) in prefabs {
                    if ui.button(p).clicked() {
                        out.push((CreateItem::Prefab(id), parent));
                        ui.close();
                    }
                }
            });
        }
        if !models.is_empty() {
            ui.menu_button("Model", |ui| {
                for (p, id) in models {
                    if ui.button(p).clicked() {
                        out.push((CreateItem::Model(id), parent));
                        ui.close();
                    }
                }
            });
        }
    }
    // Any component, by library category.
    ui.separator();
    ui.menu_button("From Component", |ui| {
        let lib = crate::ui::components::library(world);
        let items: Vec<(String, String, CreateItem)> = lib
            .into_iter()
            .map(|c| {
                (
                    format!("{}/{}", c.category, c.name),
                    c.summary.unwrap_or_default(),
                    CreateItem::Component(c.type_id),
                )
            })
            .collect();
        egui::ScrollArea::vertical()
            .max_height(360.0)
            .show(ui, |ui| menu_level(ui, &items, "", parent, out));
    });
}

/// One level of a path-based menu.
fn menu_level(
    ui: &mut Ui,
    items: &[(String, String, CreateItem)],
    prefix: &str,
    parent: Option<Entity>,
    out: &mut Vec<(CreateItem, Option<Entity>)>,
) {
    let mut subs: Vec<String> = Vec::new();
    for (path, tip, item) in items {
        let Some(rest) = path.strip_prefix(prefix) else {
            continue;
        };
        match rest.split_once('/') {
            Some((dir, _)) => {
                if !subs.iter().any(|s| s == dir) {
                    subs.push(dir.to_string());
                }
            }
            None => {
                let mut r = ui.button(rest);
                if !tip.is_empty() {
                    r = r.on_hover_text(tip);
                }
                if r.clicked() {
                    out.push((item.clone(), parent));
                    ui.close();
                }
            }
        }
    }
    for dir in subs {
        let p = format!("{prefix}{dir}/");
        ui.menu_button(&dir, |ui| menu_level(ui, items, &p, parent, out));
    }
}
