//! Prefab core: instantiation, overrides, resync, nesting, variants, apply.

use becy_runtime::prefab::*;
use becy_runtime::{AssetUuid, EditorId, SceneObject, persistence_filter, write_scene};
use bevy::prelude::*;
use bevy::world_serialization::{DynamicWorld, DynamicWorldBuilder};
use std::collections::HashMap;

#[derive(Component, Reflect, Clone, Default, PartialEq, Debug)]
#[reflect(Component, Default, Clone)]
struct Health {
    current: f32,
    maximum: f32,
}

#[derive(Component, Reflect, Clone, Default, PartialEq, Debug)]
#[reflect(Component, Default, Clone)]
struct Tag(String);

/// Points at another entity; must be remapped into each instance.
#[derive(Component, Reflect, Clone, PartialEq, Debug)]
#[reflect(Component, Clone)]
struct Target {
    #[entities]
    entity: Entity,
}

/// Prefab files kept in memory (id → RON text).
#[derive(Default)]
struct MemSource {
    files: HashMap<AssetUuid, String>,
    server: Option<AssetServer>,
    registry: Option<bevy::reflect::TypeRegistryArc>,
}

impl PrefabSource for MemSource {
    fn load(&mut self, id: AssetUuid) -> Result<DynamicWorld, String> {
        let text = self.files.get(&id).ok_or("missing prefab")?;
        becy_runtime::scene_io::parse_scene(
            text,
            &self.registry.as_ref().unwrap().read(),
            self.server.as_ref().unwrap(),
        )
    }
}

fn app() -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default(), TransformPlugin));
    app.register_type::<SceneObject>()
        .register_type::<EditorId>()
        .register_type::<AssetUuid>()
        .register_type::<PrefabInstance>()
        .register_type::<PrefabLink>()
        .register_type::<NestedLink>()
        .register_type::<PropertyOverride>()
        .register_type::<ComponentRef>()
        .register_type::<Health>()
        .register_type::<Tag>()
        .register_type::<Target>();
    becy_runtime::install_entity_index(app.world_mut());
    app.update();
    app
}

fn source(app: &App) -> MemSource {
    MemSource {
        files: HashMap::new(),
        server: Some(app.world().resource::<AssetServer>().clone()),
        registry: Some(app.world().resource::<AppTypeRegistry>().0.clone()),
    }
}

/// Serialize some entities (a prefab file) from a scratch world.
fn save(app: &App, build: impl FnOnce(&mut World)) -> String {
    let registry = app.world().resource::<AppTypeRegistry>().clone();
    let mut w = World::new();
    w.insert_resource(registry.clone());
    build(&mut w);
    let ents: Vec<Entity> = w
        .query_filtered::<Entity, With<SceneObject>>()
        .iter(&w)
        .collect();
    let dw = DynamicWorldBuilder::from_world(&w, &registry.read())
        .with_component_filter(persistence_filter())
        .deny_all_resources()
        .extract_entities(ents.into_iter())
        .build();
    dw.serialize(&registry.read()).unwrap()
}

fn enemy_prefab(app: &App, max: f32) -> (String, EditorId, EditorId) {
    let (root_id, weapon_id) = (EditorId(1, 1), EditorId(1, 2));
    let text = save(app, |w| {
        let root = w
            .spawn((
                SceneObject,
                root_id,
                Name::new("Enemy"),
                Transform::default(),
                Health {
                    current: 100.0,
                    maximum: max,
                },
            ))
            .id();
        let weapon = w
            .spawn((
                SceneObject,
                weapon_id,
                Name::new("Weapon"),
                Transform::from_xyz(0.5, 0.0, 0.0),
                ChildOf(root),
            ))
            .id();
        w.entity_mut(root).insert(Target { entity: weapon });
    });
    (text, root_id, weapon_id)
}

fn resolve(src: &mut MemSource, id: AssetUuid) -> DynamicWorld {
    let reg = src.registry.clone().unwrap();
    resolve_prefab(src, &reg, id, &mut Vec::new()).unwrap()
}

fn children_named(world: &mut World, root: Entity, name: &str) -> Option<Entity> {
    world
        .get::<Children>(root)?
        .iter()
        .find(|c| world.get::<Name>(*c).is_some_and(|n| n.as_str() == name))
}

#[test]
fn spawn_instance_links_everything_and_remaps_entity_references() {
    let mut app = app();
    let mut src = source(&app);
    let id = AssetUuid::new_v4();
    let (text, root_src, weapon_src) = enemy_prefab(&app, 100.0);
    src.files.insert(id, text);
    let content = resolve(&mut src, id);
    let w = app.world_mut();
    let a = spawn_instance(w, id, &content).unwrap();
    let b = spawn_instance(w, id, &content).unwrap();
    for root in [a, b] {
        assert_eq!(w.get::<PrefabLink>(root).unwrap().source, root_src);
        let weapon =
            children_named(w, root, "Weapon").expect("child spawned under the instance root");
        assert_eq!(w.get::<PrefabLink>(weapon).unwrap().source, weapon_src);
        assert_eq!(
            w.get::<Target>(root).unwrap().entity,
            weapon,
            "entity references point inside *this* instance"
        );
        assert_ne!(
            *w.get::<EditorId>(weapon).unwrap(),
            weapon_src,
            "scene ids are fresh, not prefab-local"
        );
    }
    assert_ne!(w.get::<EditorId>(a), w.get::<EditorId>(b));
}

#[test]
fn field_overrides_survive_prefab_changes() {
    let mut app = app();
    let mut src = source(&app);
    let id = AssetUuid::new_v4();
    src.files.insert(id, enemy_prefab(&app, 100.0).0);
    let content = resolve(&mut src, id);
    let w = app.world_mut();
    let root = spawn_instance(w, id, &content).unwrap();
    w.get_mut::<Health>(root).unwrap().current = 150.0;
    w.get_mut::<Transform>(root).unwrap().translation = Vec3::new(5.0, 0.0, 0.0);

    let reg = w.resource::<AppTypeRegistry>().clone();
    let diff = compute_overrides(w, root, &content, &reg.read()).unwrap();
    let paths: Vec<String> = diff
        .overrides
        .iter()
        .map(|o| format!("{}{}", o.component.rsplit("::").next().unwrap(), o.path))
        .collect();
    assert!(paths.contains(&"Health.current".to_string()), "{paths:?}");
    assert!(
        paths.contains(&"Transform.translation.x".to_string()),
        "{paths:?}"
    );
    assert!(
        !paths.iter().any(|p| p.contains("maximum")),
        "unchanged fields are not overrides"
    );
    {
        let mut inst = w.get_mut::<PrefabInstance>(root).unwrap();
        inst.overrides = diff.overrides;
    }

    // The prefab changes: maximum 100 → 250. current stays overridden.
    src.files.insert(id, enemy_prefab(&app, 250.0).0);
    let new_content = resolve(&mut src, id);
    let w = app.world_mut();
    sync_instance(w, root, &new_content, &reg.read()).unwrap();
    assert_eq!(
        *w.get::<Health>(root).unwrap(),
        Health {
            current: 150.0,
            maximum: 250.0
        }
    );
    assert_eq!(w.get::<Transform>(root).unwrap().translation.x, 5.0);
}

#[test]
fn structural_overrides_added_removed_components_and_objects() {
    let mut app = app();
    let mut src = source(&app);
    let id = AssetUuid::new_v4();
    src.files.insert(id, enemy_prefab(&app, 100.0).0);
    let content = resolve(&mut src, id);
    let w = app.world_mut();
    let root = spawn_instance(w, id, &content).unwrap();
    let weapon = children_named(w, root, "Weapon").unwrap();
    // Remove a component, add one, delete the weapon, add a user object.
    w.entity_mut(root).remove::<Health>();
    w.entity_mut(root).insert(Tag("boss".into()));
    w.entity_mut(weapon).despawn();
    let extra = w
        .spawn((
            SceneObject,
            EditorId::default(),
            Name::new("Hat"),
            Transform::default(),
            ChildOf(root),
        ))
        .id();

    let reg = w.resource::<AppTypeRegistry>().clone();
    let diff = compute_overrides(w, root, &content, &reg.read()).unwrap();
    assert_eq!(diff.removed_components.len(), 1);
    assert_eq!(diff.removed_objects.len(), 1);
    assert!(
        diff.overrides
            .iter()
            .any(|o| o.component.ends_with("Tag") && o.path.is_empty()),
        "added component = whole-value override"
    );
    {
        let mut inst = w.get_mut::<PrefabInstance>(root).unwrap();
        inst.overrides = diff.overrides;
        inst.removed_components = diff.removed_components;
        inst.removed_objects = diff.removed_objects;
    }
    sync_instance(w, root, &content, &reg.read()).unwrap();
    assert!(w.get::<Health>(root).is_none());
    assert_eq!(w.get::<Tag>(root).unwrap().0, "boss");
    assert!(
        children_named(w, root, "Weapon").is_none(),
        "removed objects stay removed"
    );
    assert_eq!(
        w.get::<ChildOf>(extra).unwrap().parent(),
        root,
        "user-added objects are kept"
    );
}

#[test]
fn prefab_structure_changes_propagate() {
    let mut app = app();
    let mut src = source(&app);
    let id = AssetUuid::new_v4();
    src.files.insert(id, enemy_prefab(&app, 100.0).0);
    let content = resolve(&mut src, id);
    let w = app.world_mut();
    let root = spawn_instance(w, id, &content).unwrap();
    let root_eid = *w.get::<EditorId>(root).unwrap();
    let weapon = children_named(w, root, "Weapon").unwrap();
    let weapon_eid = *w.get::<EditorId>(weapon).unwrap();

    // New prefab version: weapon renamed, a shield added.
    let text = save(&app, |w| {
        let r = w
            .spawn((
                SceneObject,
                EditorId(1, 1),
                Name::new("Enemy"),
                Transform::default(),
                Health {
                    current: 100.0,
                    maximum: 100.0,
                },
            ))
            .id();
        w.spawn((
            SceneObject,
            EditorId(1, 2),
            Name::new("Sword"),
            Transform::default(),
            ChildOf(r),
        ));
        w.spawn((
            SceneObject,
            EditorId(1, 3),
            Name::new("Shield"),
            Transform::default(),
            ChildOf(r),
        ));
    });
    src.files.insert(id, text);
    let content2 = resolve(&mut src, id);
    let w = app.world_mut();
    let reg = w.resource::<AppTypeRegistry>().clone();
    sync_instance(w, root, &content2, &reg.read()).unwrap();
    assert_eq!(
        *w.get::<EditorId>(root).unwrap(),
        root_eid,
        "root keeps its scene id"
    );
    assert_eq!(
        w.get::<Name>(weapon).unwrap().as_str(),
        "Sword",
        "updated in place (same entity)"
    );
    assert_eq!(*w.get::<EditorId>(weapon).unwrap(), weapon_eid);
    assert!(
        children_named(w, root, "Shield").is_some(),
        "new prefab objects appear"
    );
    assert!(
        w.get::<Target>(root).is_none(),
        "components removed from the prefab are removed"
    );
}

#[test]
fn nested_prefabs_and_variants_propagate() {
    let mut app = app();
    let mut src = source(&app);
    let base = AssetUuid::new_v4();
    src.files.insert(base, enemy_prefab(&app, 100.0).0);
    let base_content = resolve(&mut src, base);

    // Variant = a prefab whose root is an instance of `base` with current = 30.
    let reg = app.world().resource::<AppTypeRegistry>().0.clone();
    let variant_text = {
        let mut w = World::new();
        w.insert_resource(AppTypeRegistry(reg.clone()));
        let r = spawn_instance(&mut w, base, &base_content).unwrap();
        w.get_mut::<Health>(r).unwrap().current = 30.0;
        w.entity_mut(r).insert(Name::new("Weak Enemy"));
        let diff = compute_overrides(&mut w, r, &base_content, &reg.read()).unwrap();
        assert!(
            diff.overrides
                .iter()
                .any(|o| o.component.ends_with("Name") && o.path.is_empty()),
            "Name override stored as a whole value"
        );
        w.get_mut::<PrefabInstance>(r).unwrap().overrides = diff.overrides;
        let ents: Vec<Entity> = w
            .query_filtered::<Entity, With<SceneObject>>()
            .iter(&w)
            .collect();
        DynamicWorldBuilder::from_world(&w, &reg.read())
            .with_component_filter(persistence_filter())
            .deny_all_resources()
            .extract_entities(ents.into_iter())
            .build()
            .serialize(&reg.read())
            .unwrap()
    };
    let variant = AssetUuid::new_v4();
    src.files.insert(variant, variant_text);

    // Outer prefab containing an instance of the variant as a child ("Squad").
    let variant_content = resolve(&mut src, variant);
    let squad_text = {
        let mut w = World::new();
        w.insert_resource(AppTypeRegistry(reg.clone()));
        let squad = w
            .spawn((
                SceneObject,
                EditorId(9, 9),
                Name::new("Squad"),
                Transform::default(),
            ))
            .id();
        let member = spawn_instance(&mut w, variant, &variant_content).unwrap();
        w.entity_mut(member).insert(ChildOf(squad));
        let ents: Vec<Entity> = w
            .query_filtered::<Entity, With<SceneObject>>()
            .iter(&w)
            .collect();
        DynamicWorldBuilder::from_world(&w, &reg.read())
            .with_component_filter(persistence_filter())
            .deny_all_resources()
            .extract_entities(ents.into_iter())
            .build()
            .serialize(&reg.read())
            .unwrap()
    };
    let squad = AssetUuid::new_v4();
    src.files.insert(squad, squad_text);

    let squad_content = resolve(&mut src, squad);
    let w = app.world_mut();
    let root = spawn_instance(w, squad, &squad_content).unwrap();
    let member = children_named(w, root, "Weak Enemy").expect("nested variant instance expanded");
    assert_eq!(
        *w.get::<Health>(member).unwrap(),
        Health {
            current: 30.0,
            maximum: 100.0
        }
    );
    // Squad → (variant instance inside Squad) → (base instance = the variant's root).
    assert_eq!(
        w.get::<PrefabLink>(member).unwrap().nested.len(),
        2,
        "link chain records both nested levels"
    );
    let weapon = children_named(w, member, "Weapon").unwrap();
    assert_eq!(w.get::<PrefabLink>(weapon).unwrap().nested.len(), 2);

    // Change the *base*: maximum 100 → 500. Variant override (current = 30) is kept.
    src.files.insert(base, enemy_prefab(&app, 500.0).0);
    let fresh = resolve(&mut src, squad);
    let w = app.world_mut();
    sync_instance(w, root, &fresh, &reg.read()).unwrap();
    assert_eq!(
        *w.get::<Health>(member).unwrap(),
        Health {
            current: 30.0,
            maximum: 500.0
        },
        "base → variant → nested → scene"
    );
}

#[test]
fn apply_writes_instance_back_into_the_prefab() {
    let mut app = app();
    let mut src = source(&app);
    let id = AssetUuid::new_v4();
    src.files.insert(id, enemy_prefab(&app, 100.0).0);
    let content = resolve(&mut src, id);
    let w = app.world_mut();
    let root = spawn_instance(w, id, &content).unwrap();
    w.get_mut::<Transform>(root).unwrap().translation = Vec3::new(7.0, 0.0, 0.0);
    w.get_mut::<Health>(root).unwrap().maximum = 999.0;
    w.spawn((
        SceneObject,
        EditorId::default(),
        Name::new("Hat"),
        Transform::default(),
        ChildOf(root),
    ));

    // Apply (keeping the prefab's own root transform), then resync.
    let new_content =
        instance_to_prefab_content(w, root, Some(Transform::default()), None).unwrap();
    let reg = w.resource::<AppTypeRegistry>().0.clone();
    let text = new_content.serialize(&reg.read()).unwrap();
    src.files.insert(id, text);
    let applied = resolve(&mut src, id);
    let w = app.world_mut();
    let diff = compute_overrides(w, root, &applied, &reg.read()).unwrap();
    let left: Vec<&str> = diff.overrides.iter().map(|o| o.path.as_str()).collect();
    assert_eq!(
        left,
        vec![".translation.x"],
        "only the root position remains an override after Apply"
    );
    assert!(diff.removed_objects.is_empty());
    // The added Hat is now part of the prefab: a fresh instance has it.
    let w = app.world_mut();
    let other = spawn_instance(w, id, &applied).unwrap();
    assert!(children_named(w, other, "Hat").is_some());
    assert_eq!(w.get::<Health>(other).unwrap().maximum, 999.0);
}

#[test]
fn cycles_are_reported() {
    let mut app = app();
    let mut src = source(&app);
    let a = AssetUuid::new_v4();
    let reg = app.world().resource::<AppTypeRegistry>().0.clone();
    // A prefab whose root is an instance of itself.
    let text = save(&app, |w| {
        let id = EditorId(5, 5);
        w.spawn((
            SceneObject,
            id,
            Name::new("Loop"),
            Transform::default(),
            PrefabInstance {
                prefab: a,
                ..default()
            },
            PrefabLink {
                instance: id,
                source: id,
                nested: vec![],
            },
        ));
    });
    src.files.insert(a, text);
    let Err(err) = resolve_prefab(&mut src, &reg, a, &mut Vec::new()) else {
        panic!("cycle not detected")
    };
    assert!(err.contains("cycle"), "{err}");
    let _ = app.world_mut();
    let _ = write_scene;
}
