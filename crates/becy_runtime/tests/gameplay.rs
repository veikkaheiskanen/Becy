//! Trigger volumes and spawn points.

use becy_runtime::prelude::*;
use bevy::prelude::*;
use bevy::state::app::StatesPlugin;

#[derive(Resource, Default)]
struct Log(Vec<String>);

fn record(
    mut entered: MessageReader<TriggerEntered>,
    mut exited: MessageReader<TriggerExited>,
    names: Query<&Name>,
    mut log: ResMut<Log>,
) {
    for m in entered.read() {
        log.0
            .push(format!("enter {}", names.get(m.activator).unwrap()));
    }
    for m in exited.read() {
        log.0
            .push(format!("exit {}", names.get(m.activator).unwrap()));
    }
}

fn app() -> App {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin::default(),
        TransformPlugin,
        StatesPlugin,
    ))
    .init_asset::<Mesh>()
    .init_asset::<StandardMaterial>()
    .init_asset::<Image>()
    .add_plugins(RuntimePlugin)
    .init_resource::<Log>()
    .add_systems(PostUpdate, record);
    app.insert_state(PlayState::Playing);
    app.finish(); // as App::run does (plugins such as Avian finish setup here)
    app.update();
    app
}

#[test]
fn trigger_reports_enter_and_exit_with_filters() {
    let mut app = app();
    let w = app.world_mut();
    w.spawn((
        Name::new("Gate"),
        TriggerVolume::new(TriggerShape::Box {
            half_extents: Vec3::splat(1.0),
        })
        .with_filter("player"),
        Transform::default(),
    ));
    let player = w
        .spawn((
            Name::new("Player"),
            TriggerActivator {
                tag: "player".into(),
            },
            Transform::from_xyz(5.0, 0.0, 0.0),
        ))
        .id();
    w.spawn((
        Name::new("Enemy"),
        TriggerActivator {
            tag: "enemy".into(),
        },
        Transform::from_xyz(0.0, 0.0, 0.0),
    ));
    app.update();
    assert!(
        app.world().resource::<Log>().0.is_empty(),
        "enemy is filtered out; player is outside"
    );
    app.world_mut()
        .entity_mut(player)
        .insert(Transform::from_xyz(0.5, 0.0, 0.0));
    app.update();
    app.update();
    app.world_mut()
        .entity_mut(player)
        .insert(Transform::from_xyz(3.0, 0.0, 0.0));
    app.update();
    app.update();
    assert_eq!(
        app.world().resource::<Log>().0,
        vec!["enter Player", "exit Player"],
        "one enter, one exit (not every frame)"
    );
}

#[test]
fn sphere_trigger_respects_scale() {
    let t = TriggerVolume::new(TriggerShape::Sphere { radius: 1.0 });
    let gt = GlobalTransform::from(Transform::from_scale(Vec3::splat(2.0)));
    assert!(t.contains_point(&gt, Vec3::new(1.5, 0.0, 0.0)));
    assert!(!t.contains_point(&gt, Vec3::new(2.5, 0.0, 0.0)));
}

#[test]
fn inspector_attributes_are_readable_through_reflection() {
    use becy_runtime::inspect::*;
    use bevy::reflect::{TypeInfo, Typed};
    let TypeInfo::Struct(info) = SimpleMaterial::type_info() else {
        panic!()
    };
    let f = info.field("metallic").unwrap();
    let r = f.get_attribute::<InspectorRange>().unwrap();
    assert_eq!((r.min, r.max), (0.0, 1.0));
    assert!(f.has_attribute::<Slider>());
    assert!(
        f.docs().is_some_and(|d| d.contains("metal")),
        "doc comments are available (reflect_documentation)"
    );
    assert_eq!(component_category(SimpleMaterial::type_info()), "Rendering");
    assert_eq!(component_category(TriggerVolume::type_info()), "Gameplay");
    assert_eq!(component_category(Transform::type_info()), "Transform");
}
