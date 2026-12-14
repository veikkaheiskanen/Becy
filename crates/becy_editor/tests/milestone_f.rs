//! Milestone F: material assets, scene environment, light/camera extensions
//! and editor camera views.

use becy_editor::EditorCorePlugin;
use becy_editor::assets::db::{AssetDatabase, scan};
use becy_editor::assets::importers::ImporterRegistry;
use becy_editor::assets::material;
use becy_editor::assets::pipeline::AssetPipeline;
use becy_editor::history::{self, SetResource};
use becy_editor::multiscene;
use becy_editor::ops;
use becy_editor::state::*;
use becy_editor::viewport::{EditorCamera, ViewPreset};
use becy_runtime::material::AlphaSetting;
use becy_runtime::prelude::*;
use becy_runtime::{AssetUuid, MaterialDesc, MaterialRef, SceneEnvironment, scene_io};
use bevy::prelude::*;
use bevy::state::app::StatesPlugin;
use std::path::PathBuf;

struct Project {
    app: App,
    root: PathBuf,
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl Project {
    fn w(&mut self) -> &mut World {
        self.app.world_mut()
    }
    fn assets(&self) -> PathBuf {
        self.root.join("assets")
    }
}

fn project() -> Project {
    let root = std::env::temp_dir().join(format!("becy_f_{}", AssetUuid::new_v4().short()));
    std::fs::create_dir_all(root.join("assets/scenes")).unwrap();
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin {
            file_path: root.join("assets").display().to_string(),
            ..default()
        },
        TransformPlugin,
        StatesPlugin,
        bevy::world_serialization::WorldSerializationPlugin,
    ))
    .init_asset::<Mesh>()
    .init_asset::<StandardMaterial>()
    .init_asset::<Image>()
    .add_plugins(RuntimePlugin)
    .add_plugins(EditorCorePlugin {
        project_root: root.clone(),
    });
    // The parts of the asset pipeline the material workflow uses.
    app.insert_resource(AssetPipeline::new(&root))
        .insert_resource(AssetDatabase::new(root.join("assets")));
    app.finish(); // as App::run does (plugins such as Avian finish setup here)
    app.update();
    let w = app.world_mut();
    ops::populate_default_scene_raw(w);
    let main = root.join("assets/scenes/main.scn.ron");
    multiscene::reset_to_single(w, &main);
    w.resource_mut::<EditorDocument>().scene_path = main;
    app.update();
    Project { app, root }
}

fn rescan(world: &mut World) {
    let reg = ImporterRegistry::default();
    let mut db = world.resource_mut::<AssetDatabase>();
    let s = scan(&db.root.clone(), &db.hash_cache());
    db.apply_scan(s, &reg);
}

#[test]
fn material_desc_defaults_and_builds() {
    // Files only need the fields they change.
    let d =
        MaterialDesc::from_ron("(metallic: 1.0, alpha: Mask(cutoff: 0.3), uv_scale: (2.0, 2.0))")
            .unwrap();
    assert_eq!(d.metallic, 1.0);
    assert_eq!(d.roughness, MaterialDesc::default().roughness);
    let m = d.build(|_, _| None);
    assert_eq!(m.metallic, 1.0);
    assert!(matches!(m.alpha_mode, AlphaMode::Mask(c) if c == 0.3));
    assert_eq!(m.uv_transform.matrix2.x_axis.x, 2.0);
    // Round trip.
    let again = MaterialDesc::from_ron(&d.to_ron().unwrap()).unwrap();
    assert_eq!(again, d);
    let tex = AssetUuid::new_v4();
    let d = MaterialDesc {
        normal_map: Some(tex),
        alpha: AlphaSetting::Blend,
        ..default()
    };
    assert_eq!(d.textures(), vec![tex]);
}

#[test]
fn material_importer_reports_metadata_and_texture_dependencies() {
    use becy_editor::assets::importers::{AssetImporter, ImportContext, MaterialImporter};
    let tex = AssetUuid::new_v4();
    let text = MaterialDesc {
        base_color_texture: Some(tex),
        ..default()
    }
    .to_ron()
    .unwrap();
    let reg = ImporterRegistry::default();
    assert_eq!(reg.for_path("stone.mat.ron").name(), "material");
    let types = bevy::reflect::TypeRegistryArc::default();
    let settings = Default::default();
    let abs = std::path::Path::new("stone.mat.ron");
    let ctx = ImportContext {
        rel_path: "stone.mat.ron",
        abs_path: abs,
        bytes: text.as_bytes(),
        settings: &settings,
        registry: &types,
        asset_server: None,
    };
    let out = MaterialImporter.import(&ctx).unwrap();
    assert_eq!(out.dependency_uuids, vec![tex]);
    assert!(out.thumbnail.is_some());
    assert!(
        MaterialImporter
            .import(&ImportContext {
                bytes: b"(metallic: ",
                ..ctx
            })
            .is_err()
    );
}

#[test]
fn create_assign_edit_and_undo_material() {
    let mut p = project();
    let (rel, id) =
        material::create_material_asset(p.w(), "materials", "Stone", &MaterialDesc::default())
            .unwrap();
    assert!(p.assets().join(&rel).exists());
    assert!(
        p.assets().join(format!("{rel}.becy")).exists(),
        "sidecar written with the id up front"
    );
    assert_eq!(
        p.w().resource::<becy_runtime::AssetManifest>().path(id),
        Some(rel.as_str())
    );
    rescan(p.w());
    assert_eq!(
        p.w().resource::<AssetDatabase>().uuid_of(&rel),
        Some(id),
        "scan keeps the pre-assigned id"
    );

    // Assign (undoable).
    let cube = ops::spawn_preset(p.w(), ops::Preset::Cube, None);
    material::assign_material(p.w(), cube, id);
    assert_eq!(p.w().get::<MaterialRef>(cube).map(|m| m.material), Some(id));
    p.app.update();

    // Edit: two drag frames merge into one undo step; the file changes.
    let dirty = p.w().resource::<EditorDocument>().dirty;
    let n = p.w().resource::<history::EditorHistory>().undo.len();
    let before = MaterialDesc::default();
    material::edit_material(
        p.w(),
        id,
        before.clone(),
        MaterialDesc {
            roughness: 0.6,
            ..before.clone()
        },
    )
    .unwrap();
    material::edit_material(
        p.w(),
        id,
        before.clone(),
        MaterialDesc {
            roughness: 0.9,
            ..before.clone()
        },
    )
    .unwrap();
    history::commit(p.w());
    assert_eq!(p.w().resource::<history::EditorHistory>().undo.len(), n + 1);
    assert_eq!(
        p.w().resource::<EditorDocument>().dirty,
        dirty,
        "asset edits don't dirty the scene"
    );
    let read = |p: &Project| {
        MaterialDesc::from_ron(&std::fs::read_to_string(p.assets().join(&rel)).unwrap()).unwrap()
    };
    assert_eq!(read(&p).roughness, 0.9);
    ops::undo(p.w());
    assert_eq!(read(&p).roughness, before.roughness);
    ops::redo(p.w());
    assert_eq!(read(&p).roughness, 0.9);
}

#[test]
fn extract_material_replaces_inline_material_with_reference() {
    let mut p = project();
    let cube = ops::spawn_preset(p.w(), ops::Preset::Cube, None);
    let inline = SimpleMaterial {
        metallic: 0.7,
        ..default()
    };
    p.w().entity_mut(cube).insert(inline);
    let id = material::extract_material(p.w(), cube, "materials").unwrap();
    assert_eq!(p.w().get::<MaterialRef>(cube).map(|m| m.material), Some(id));
    let rel = p
        .w()
        .resource::<becy_runtime::AssetManifest>()
        .path(id)
        .unwrap()
        .to_string();
    let desc =
        MaterialDesc::from_ron(&std::fs::read_to_string(p.assets().join(rel)).unwrap()).unwrap();
    assert_eq!(desc.metallic, 0.7);
    ops::undo(p.w());
    assert!(
        p.w().get::<MaterialRef>(cube).is_none(),
        "the reference is one undo step"
    );
}

#[test]
fn environment_is_undoable_and_saved_with_the_scene() {
    let mut p = project();
    let env = SceneEnvironment {
        bloom: 0.4,
        fog: Some(Default::default()),
        ..default()
    };
    let cmd = SetResource::new(p.w(), env.clone(), "Edit environment");
    history::execute(p.w(), cmd).unwrap();
    assert_eq!(p.w().resource::<SceneEnvironment>(), &env);
    ops::undo(p.w());
    assert_eq!(
        p.w().resource::<SceneEnvironment>(),
        &SceneEnvironment::default()
    );
    ops::redo(p.w());

    // Game cameras receive it.
    p.app.update();
    let cam = p
        .w()
        .query_filtered::<Entity, With<GameCamera>>()
        .iter(p.w())
        .next()
        .unwrap();
    assert!(p.w().get::<bevy::pbr::DistanceFog>(cam).is_some());
    assert!(p.w().get::<bevy::post_process::bloom::Bloom>(cam).is_some());

    // Saved in the scene file, without the derived camera components.
    multiscene::save_all(p.w()).unwrap();
    let path = p.w().resource::<EditorDocument>().scene_path.clone();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("SceneEnvironment"));
    assert!(
        !text.contains("DistanceFog")
            && !text.contains("Tonemapping\":")
            && !text.contains("bloom::Bloom"),
        "derived camera settings are not saved"
    );
    p.w().insert_resource(SceneEnvironment::default());
    ops::open_scene(p.w(), &path);
    assert_eq!(p.w().resource::<SceneEnvironment>().bloom, 0.4);
}

#[test]
fn scenes_saved_before_new_light_and_camera_fields_still_load() {
    let mut p = project();
    let e = p
        .w()
        .spawn((
            SceneObject,
            EditorId::default(),
            Transform::default(),
            LightKind::default(),
        ))
        .id();
    p.w().entity_mut(e).insert(LightKind::Spot {
        color: Color::WHITE,
        intensity: 1e5,
        range: 10.0,
        outer_angle: 0.5,
        shadows: false,
        inner_angle: 0.3,
        radius: 0.1,
    });
    multiscene::save_all(p.w()).unwrap();
    let path = p.w().resource::<EditorDocument>().scene_path.clone();
    // Simulate an older file: drop the fields added in Milestone F.
    let old: String = std::fs::read_to_string(&path)
        .unwrap()
        .lines()
        .filter(|l| {
            ![
                "radius:",
                "inner_angle:",
                "near:",
                "far:",
                "orthographic:",
                "ortho_height:",
            ]
            .iter()
            .any(|f| l.trim_start().starts_with(f))
        })
        .map(|l| format!("{l}\n"))
        .collect();
    assert!(!old.contains("inner_angle"));
    std::fs::write(&path, old).unwrap();
    let scene = scene_io::read_scene(p.w(), &path).expect("old scene parses");
    assert!(!scene.entities.is_empty());
    ops::open_scene(p.w(), &path);
    let spot = p
        .w()
        .query::<&LightKind>()
        .iter(p.w())
        .find_map(|l| match *l {
            LightKind::Spot {
                inner_angle,
                radius,
                outer_angle,
                ..
            } => Some((inner_angle, radius, outer_angle)),
            _ => None,
        });
    assert_eq!(
        spot,
        Some((0.0, 0.0, 0.5)),
        "missing fields take their defaults"
    );
    let cam = p
        .w()
        .query::<&GameCamera>()
        .iter(p.w())
        .next()
        .cloned()
        .unwrap();
    assert_eq!(
        (cam.near, cam.far, cam.orthographic, cam.ortho_height),
        (0.1, 1000.0, false, 10.0)
    );
}

#[test]
fn editor_camera_views_and_bookmarks() {
    let mut cam = EditorCamera::default();
    cam.set_view(ViewPreset::Top);
    assert!(cam.ortho);
    assert!(matches!(cam.projection(), Projection::Orthographic(_)));
    // Looking straight down.
    assert!(cam.transform().forward().dot(Vec3::NEG_Y) > 0.999);
    // Orbiting out of an axis view returns to perspective.
    cam.orbit(Vec2::new(10.0, 0.0));
    assert!(!cam.ortho && cam.axis_view.is_none());

    let t = Transform::from_xyz(1.0, 2.0, 3.0).looking_at(Vec3::new(0.0, 0.0, -5.0), Vec3::Y);
    cam.look_through(&t, false);
    let view = cam.transform();
    assert!(view.translation.distance(t.translation) < 1e-3, "{view:?}");
    assert!(view.forward().dot(*t.forward()) > 0.9999);

    let b = cam.bookmark();
    let mut other = EditorCamera::default();
    other.apply_bookmark(&b);
    assert_eq!(other.transform().translation, cam.transform().translation);
}

#[test]
fn custom_material_marker_takes_over_from_simple_material() {
    let mut p = project();
    let cube = ops::spawn_preset(p.w(), ops::Preset::Cube, None);
    p.app.update();
    assert!(
        p.w()
            .get::<MeshMaterial3d<StandardMaterial>>(cube)
            .is_some()
    );
    p.w().entity_mut(cube).insert(becy_runtime::CustomMaterial);
    p.app.update();
    assert!(
        p.w()
            .get::<MeshMaterial3d<StandardMaterial>>(cube)
            .is_none(),
        "custom shader replaces the standard material"
    );
    p.w()
        .entity_mut(cube)
        .remove::<becy_runtime::CustomMaterial>();
    p.app.update();
    p.app.update();
    assert!(
        p.w()
            .get::<MeshMaterial3d<StandardMaterial>>(cube)
            .is_some(),
        "standard material comes back"
    );
}
