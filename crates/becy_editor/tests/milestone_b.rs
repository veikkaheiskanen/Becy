//! Milestone B: asset database, reconciliation (renames/moves/deletes),
//! importers, dependency resolution, manifest and cache persistence.

use becy_editor::assets::db::*;
use becy_editor::assets::importers::*;
use becy_editor::assets::pipeline::import_all_blocking;
use becy_editor::testing;
use becy_runtime::{AssetManifest, AssetUuid};
use bevy::prelude::*;
use std::path::{Path, PathBuf};

struct TempProject(PathBuf);

impl TempProject {
    fn new(name: &str) -> Self {
        let p =
            std::env::temp_dir().join(format!("becy_test_{name}_{}", AssetUuid::new_v4().short()));
        std::fs::create_dir_all(p.join("assets")).unwrap();
        Self(p)
    }
    fn assets(&self) -> PathBuf {
        self.0.join("assets")
    }
    fn write(&self, rel: &str, bytes: &[u8]) {
        let p = self.assets().join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn rescan(db: &mut AssetDatabase, reg: &ImporterRegistry) -> Vec<AssetChange> {
    let s = scan(&db.root.clone(), &db.hash_cache());
    db.apply_scan(s, reg)
}

fn uuid_of(db: &AssetDatabase, p: &str) -> AssetUuid {
    db.uuid_of(p).unwrap_or_else(|| panic!("{p} not in db"))
}

#[test]
fn new_assets_get_ids_and_meta_files_and_rescan_is_stable() {
    let t = TempProject::new("ids");
    t.write("textures/a.png", &testing::checker_png(16, 16));
    t.write("notes.txt", b"hello");
    let reg = ImporterRegistry::default();
    let mut db = AssetDatabase::new(t.assets());
    let changes = rescan(&mut db, &reg);
    assert_eq!(
        changes
            .iter()
            .filter(|c| matches!(c, AssetChange::Added(_)))
            .count(),
        2
    );
    let id = uuid_of(&db, "textures/a.png");
    let meta = read_meta(&meta_path_for(&t.assets().join("textures/a.png")))
        .unwrap()
        .unwrap();
    assert_eq!(meta.asset_uuid(), id);
    assert_eq!(meta.importer, "texture");
    assert_eq!(db.get(id).unwrap().kind, AssetKind::Texture);
    assert!(db.folders.contains("textures"));
    assert!(
        rescan(&mut db, &reg).is_empty(),
        "a second scan changes nothing (meta files are not assets)"
    );
}

#[test]
fn external_rename_with_meta_keeps_identity() {
    let t = TempProject::new("mv_meta");
    t.write("a.png", &testing::checker_png(8, 8));
    let reg = ImporterRegistry::default();
    let mut db = AssetDatabase::new(t.assets());
    rescan(&mut db, &reg);
    let id = uuid_of(&db, "a.png");
    std::fs::create_dir_all(t.assets().join("sub")).unwrap();
    std::fs::rename(t.assets().join("a.png"), t.assets().join("sub/b.png")).unwrap();
    std::fs::rename(
        t.assets().join("a.png.becy"),
        t.assets().join("sub/b.png.becy"),
    )
    .unwrap();
    let changes = rescan(&mut db, &reg);
    assert_eq!(
        changes,
        vec![AssetChange::Moved {
            uuid: id,
            from: "a.png".into(),
            to: "sub/b.png".into()
        }]
    );
    assert_eq!(uuid_of(&db, "sub/b.png"), id);
}

#[test]
fn external_rename_without_meta_is_matched_by_content() {
    let t = TempProject::new("mv_hash");
    t.write("model.glb", &testing::triangle_glb());
    let reg = ImporterRegistry::default();
    let mut db = AssetDatabase::new(t.assets());
    rescan(&mut db, &reg);
    let id = uuid_of(&db, "model.glb");
    // Renamed in Finder/Explorer: the sidecar stays behind.
    std::fs::rename(t.assets().join("model.glb"), t.assets().join("hero.glb")).unwrap();
    let changes = rescan(&mut db, &reg);
    assert!(
        matches!(changes.as_slice(), [AssetChange::Moved { uuid, .. }] if *uuid == id),
        "{changes:?}"
    );
    assert!(
        !t.assets().join("model.glb.becy").exists(),
        "orphaned sidecar removed"
    );
    assert_eq!(
        read_meta(&t.assets().join("hero.glb.becy"))
            .unwrap()
            .unwrap()
            .asset_uuid(),
        id
    );
}

#[test]
fn modify_and_delete_are_detected() {
    let t = TempProject::new("mod_del");
    t.write("data.ron", b"(a: 1)");
    t.write("gone.txt", b"x");
    let reg = ImporterRegistry::default();
    let mut db = AssetDatabase::new(t.assets());
    rescan(&mut db, &reg);
    let id = uuid_of(&db, "data.ron");
    let gone = uuid_of(&db, "gone.txt");
    db.get_mut(id).unwrap().status = ImportStatus::Imported;
    t.write("data.ron", b"(a: 2, b: 3)");
    std::fs::remove_file(t.assets().join("gone.txt")).unwrap();
    let changes = rescan(&mut db, &reg);
    assert!(changes.contains(&AssetChange::Modified(id)));
    assert!(changes.contains(&AssetChange::Removed {
        uuid: gone,
        path: "gone.txt".into()
    }));
    assert_eq!(
        db.get(id).unwrap().status,
        ImportStatus::Pending,
        "modified assets are re-imported"
    );
}

#[test]
fn same_size_edit_within_one_second_is_detected() {
    let t = TempProject::new("fast_edit");
    t.write("a.ron", b"(max: 100.0)");
    let reg = ImporterRegistry::default();
    let mut db = AssetDatabase::new(t.assets());
    rescan(&mut db, &reg);
    let id = uuid_of(&db, "a.ron");
    t.write("a.ron", b"(max: 300.0)"); // same size, same second
    assert_eq!(rescan(&mut db, &reg), vec![AssetChange::Modified(id)]);
}

#[test]
fn copied_file_with_meta_gets_a_new_identity() {
    let t = TempProject::new("dup_meta");
    t.write("a.txt", b"same");
    let reg = ImporterRegistry::default();
    let mut db = AssetDatabase::new(t.assets());
    rescan(&mut db, &reg);
    let id = uuid_of(&db, "a.txt");
    // Copy both file and sidecar (common when duplicating in a file manager). The
    // copy sorts *before* the original to make sure the original keeps its id.
    std::fs::copy(t.assets().join("a.txt"), t.assets().join("0 copy.txt")).unwrap();
    std::fs::copy(
        t.assets().join("a.txt.becy"),
        t.assets().join("0 copy.txt.becy"),
    )
    .unwrap();
    rescan(&mut db, &reg);
    assert_eq!(uuid_of(&db, "a.txt"), id);
    let copy = uuid_of(&db, "0 copy.txt");
    assert_ne!(copy, id);
    assert_eq!(
        read_meta(&t.assets().join("0 copy.txt.becy"))
            .unwrap()
            .unwrap()
            .asset_uuid(),
        copy
    );
}

#[test]
fn deleted_meta_is_restored_with_the_same_id() {
    let t = TempProject::new("meta_del");
    t.write("a.txt", b"x");
    let reg = ImporterRegistry::default();
    let mut db = AssetDatabase::new(t.assets());
    rescan(&mut db, &reg);
    let id = uuid_of(&db, "a.txt");
    std::fs::remove_file(t.assets().join("a.txt.becy")).unwrap();
    assert!(rescan(&mut db, &reg).is_empty());
    assert_eq!(
        read_meta(&t.assets().join("a.txt.becy"))
            .unwrap()
            .unwrap()
            .asset_uuid(),
        id
    );
}

#[test]
fn editor_rename_folder_move_duplicate_and_trash() {
    let t = TempProject::new("ops");
    t.write("art/a.png", &testing::checker_png(8, 8));
    t.write("art/b.txt", b"b");
    let reg = ImporterRegistry::default();
    let mut db = AssetDatabase::new(t.assets());
    rescan(&mut db, &reg);
    let a = uuid_of(&db, "art/a.png");
    let b = uuid_of(&db, "art/b.txt");

    db.rename(a, "art/hero.png").unwrap();
    assert!(t.assets().join("art/hero.png.becy").exists());
    assert!(
        db.rename(b, "art/hero.png").is_err(),
        "refuses to overwrite"
    );

    db.rename_folder("art", "gfx/art").unwrap();
    assert_eq!(db.get(a).unwrap().path, "gfx/art/hero.png");
    assert!(
        rescan(&mut db, &reg)
            .iter()
            .all(|c| !matches!(c, AssetChange::Removed { .. } | AssetChange::Added(_))),
        "ids survive folder moves"
    );

    let copy = db.duplicate(b).unwrap();
    rescan(&mut db, &reg);
    assert_ne!(uuid_of(&db, &copy), b);

    let trash = t.0.join("Library/Trash");
    let dest = db.trash(a, &trash).unwrap();
    assert!(
        dest.exists() && meta_path_for(&dest).exists(),
        "trash keeps file + sidecar (recoverable)"
    );
    assert!(db.get(a).is_none());
}

#[test]
fn cache_round_trip_avoids_reimport() {
    let t = TempProject::new("cache");
    t.write("a.txt", b"hello");
    let reg = ImporterRegistry::default();
    let registry = bevy::reflect::TypeRegistryArc::default();
    let mut db = AssetDatabase::new(t.assets());
    import_all_blocking(&mut db, &reg, &registry, None);
    let id = uuid_of(&db, "a.txt");
    assert_eq!(db.get(id).unwrap().status, ImportStatus::Imported);
    let cache = t.0.join("Library/asset_db.ron");
    db.save_cache(&cache).unwrap();

    let mut db2 = AssetDatabase::new(t.assets());
    db2.load_cache(&cache).unwrap();
    assert!(rescan(&mut db2, &reg).is_empty());
    let rec = db2.get(id).unwrap();
    assert!(
        !rec.needs_import(reg.by_name(&rec.importer).unwrap().version()),
        "unchanged assets are not re-imported"
    );
    assert_eq!(rec.metadata.get("lines").map(String::as_str), Some("1"));
}

#[test]
fn registry_picks_longest_extension() {
    let reg = ImporterRegistry::default();
    assert_eq!(reg.for_path("scenes/a.scn.ron").name(), "scene");
    assert_eq!(
        reg.for_path("prefabs/b.scn.ron").kind("prefabs/b.scn.ron"),
        AssetKind::Prefab
    );
    assert_eq!(reg.for_path("data/x.ron").name(), "data");
    assert_eq!(reg.for_path("X.PNG").name(), "texture");
    assert_eq!(reg.for_path("weird.xyz").name(), "generic");
}

fn import(rel: &str, bytes: &[u8]) -> Result<ImportOutput, String> {
    let reg = ImporterRegistry::default();
    let registry = bevy::reflect::TypeRegistryArc::default();
    let settings = Default::default();
    reg.for_path(rel).import(&ImportContext {
        rel_path: rel,
        abs_path: Path::new(rel),
        bytes,
        settings: &settings,
        registry: &registry,
        asset_server: None,
    })
}

#[test]
fn texture_importer_reads_size_and_makes_thumbnail() {
    let out = import("a.png", &testing::checker_png(300, 150)).unwrap();
    assert_eq!(out.metadata["width"], "300");
    assert_eq!(out.metadata["height"], "150");
    let thumb = out.thumbnail.unwrap();
    assert_eq!((thumb.width, thumb.height), (128, 64));
    assert_eq!(thumb.rgba.len(), (128 * 64 * 4) as usize);
    assert!(import("bad.png", b"not a png").is_err());
}

#[test]
fn model_importer_counts_geometry_and_finds_dependencies() {
    let out = import("m.glb", &testing::triangle_glb()).unwrap();
    assert_eq!(out.metadata["triangles"], "1");
    assert_eq!(out.metadata["scenes"], "Main");
    let out = import(
        "m.gltf",
        testing::gltf_with_external_refs("m.bin", "tex%20ture.png").as_bytes(),
    )
    .unwrap();
    assert_eq!(
        out.dependency_paths,
        vec!["m.bin".to_string(), "tex ture.png".to_string()]
    );
    assert!(import("bad.glb", b"glTFgarbage").is_err());
}

#[test]
fn dependencies_resolve_relative_to_the_asset() {
    let t = TempProject::new("deps");
    t.write(
        "models/m.gltf",
        testing::gltf_with_external_refs("m.bin", "../textures/t.png").as_bytes(),
    );
    t.write("models/m.bin", &[0, 0, 0, 0]);
    t.write("textures/t.png", &testing::checker_png(4, 4));
    let reg = ImporterRegistry::default();
    let mut db = AssetDatabase::new(t.assets());
    import_all_blocking(&mut db, &reg, &Default::default(), None);
    let m = uuid_of(&db, "models/m.gltf");
    let tex = uuid_of(&db, "textures/t.png");
    let bin = uuid_of(&db, "models/m.bin");
    assert_eq!(db.get(m).unwrap().dependencies.len(), 2);
    assert!(db.get(m).unwrap().dependencies.contains(&tex));
    assert!(db.get(m).unwrap().dependencies.contains(&bin));
    assert_eq!(
        db.dependents(tex),
        vec![m],
        "reverse dependencies ('used by')"
    );
    std::fs::remove_file(t.assets().join("textures/t.png")).unwrap();
    std::fs::write(
        t.assets().join("models/m.gltf"),
        testing::gltf_with_external_refs("m.bin", "../textures/t.png") + " ",
    )
    .unwrap();
    import_all_blocking(&mut db, &reg, &Default::default(), None);
    assert_eq!(
        db.get(m).unwrap().missing_dependencies,
        vec!["../textures/t.png".to_string()]
    );
}

#[test]
fn other_importers() {
    let out = import("s.wav", &testing::silent_wav(1.5)).unwrap();
    assert_eq!(out.metadata["duration"], "1.50 s");
    let out = import(
        "x.wgsl",
        b"#import bevy_pbr::mesh\n@vertex\nfn vs_main() {}\n@fragment fn fs_main() {}\n",
    )
    .unwrap();
    assert_eq!(
        out.metadata["entry_points"],
        "vertex vs_main, fragment fs_main"
    );
    assert_eq!(out.metadata["imports"], "bevy_pbr::mesh");
    let out = import("g.rs", b"#[derive(Component, Reflect)]\npub struct Health;\n\n#[derive(Resource)]\nstruct Score;\nimpl Plugin for GamePlugin {}\n").unwrap();
    assert_eq!(out.metadata["components"], "Health:2");
    assert_eq!(out.metadata["resources"], "Score:5");
    assert_eq!(out.metadata["plugins"], "GamePlugin:6");
    assert!(
        import("bad.ron", b"(a: ").is_err(),
        "invalid RON is reported as an import error"
    );
    assert!(import("f.ttf", b"nope").is_err());
}

#[test]
fn scene_importer_finds_asset_references() {
    // A real app is needed for the reflection registry + asset server.
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin::default(),
        TransformPlugin,
        bevy::state::app::StatesPlugin,
    ));
    app.register_type::<becy_runtime::SceneObject>()
        .register_type::<becy_runtime::EditorId>()
        .register_type::<becy_runtime::ModelInstance>()
        .register_type::<becy_runtime::AssetUuid>();
    let model = AssetUuid::new_v4();
    app.world_mut().spawn((
        becy_runtime::SceneObject,
        Name::new("Hero"),
        becy_runtime::ModelInstance {
            model,
            scene_index: 0,
        },
    ));
    let registry = app.world().resource::<AppTypeRegistry>().clone();
    let text = {
        let w = app.world_mut();
        let ents: Vec<Entity> = w
            .query_filtered::<Entity, With<becy_runtime::SceneObject>>()
            .iter(w)
            .collect();
        let dw = bevy::world_serialization::DynamicWorldBuilder::from_world(w, &registry.read())
            .extract_entities(ents.into_iter())
            .build();
        dw.serialize(&registry.read()).unwrap()
    };
    let server = app.world().resource::<AssetServer>().clone();
    let reg = ImporterRegistry::default();
    let settings = Default::default();
    let out = reg
        .for_path("prefabs/hero.scn.ron")
        .import(&ImportContext {
            rel_path: "prefabs/hero.scn.ron",
            abs_path: Path::new("x"),
            bytes: text.as_bytes(),
            settings: &settings,
            registry: &registry.0,
            asset_server: Some(&server),
        })
        .unwrap();
    assert_eq!(out.dependency_uuids, vec![model]);
    assert_eq!(out.metadata["objects"], "Hero");
    assert_eq!(out.metadata["components"], "ModelInstance×1");
}

#[test]
fn manifest_round_trip() {
    let t = TempProject::new("manifest");
    let mut m = AssetManifest::default();
    let id = AssetUuid::new_v4();
    m.paths.insert(id, "models/hero.glb".into());
    m.save(&t.assets()).unwrap();
    let loaded = becy_runtime::assets::load_manifest(&t.assets());
    assert_eq!(loaded, m);
    assert!(
        std::fs::read_to_string(t.assets().join("asset_manifest.ron"))
            .unwrap()
            .contains(&id.uuid().to_string()),
        "human-readable UUIDs"
    );
}

#[test]
fn write_scene_rebuilds_children() {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, TransformPlugin));
    app.register_type::<becy_runtime::SceneObject>();
    let w = app.world_mut();
    let parent = w
        .spawn((becy_runtime::SceneObject, Transform::default()))
        .id();
    w.spawn((
        becy_runtime::SceneObject,
        Transform::default(),
        ChildOf(parent),
    ));
    let registry = w.resource::<AppTypeRegistry>().clone();
    let ents: Vec<Entity> = w
        .query_filtered::<Entity, With<becy_runtime::SceneObject>>()
        .iter(w)
        .collect();
    let dw = bevy::world_serialization::DynamicWorldBuilder::from_world(w, &registry.read())
        .with_component_filter(becy_runtime::persistence_filter())
        .extract_entities(ents.into_iter())
        .build();
    let spawned = becy_runtime::write_scene(w, &dw).unwrap();
    let new_parent = spawned
        .iter()
        .copied()
        .find(|e| {
            w.get::<ChildOf>(*e).is_none()
                && !w.get::<becy_runtime::SceneObject>(*e).is_none()
                && *e != parent
        })
        .unwrap();
    assert_eq!(
        w.get::<Children>(new_parent).map(|c| c.len()),
        Some(1),
        "Children rebuilt from ChildOf"
    );
}
