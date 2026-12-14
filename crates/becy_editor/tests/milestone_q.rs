//! Milestone Q: the promised-feature audit. Area lights, interaction and
//! inventory, map/set inspection, scene tabs, cargo build/run,
//! rust-analyzer setup, clip previews, shader variants, docking, 3D
//! thumbnails, texture import settings.

use becy_editor::EditorCorePlugin;
use becy_editor::assets::db::{AssetDatabase, is_ignored, scan};
use becy_editor::assets::importers::ImporterRegistry;
use becy_editor::assets::texture_settings::{
    self as tex, ColorSpace, Filter, TextureSettings, Wrap,
};
use becy_editor::dock::{DockSide, DockSpec, Docks, PanelTab};
use becy_editor::multiscene::{self, OpenScenes, TabAction};
use becy_editor::ops::{self, Preset, spawn_preset_raw};
use becy_editor::rust::analyzer::{self, AnalyzerStatus};
use becy_editor::rust::cargo::CargoCommand;
use becy_editor::state::*;
use becy_runtime::AssetUuid;
use becy_runtime::interaction::*;
use becy_runtime::prelude::*;
use bevy::prelude::*;
use bevy::state::app::StatesPlugin;
use bevy_egui::egui;
use std::collections::{HashMap, HashSet};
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
}

fn temp_root() -> PathBuf {
    let root = std::env::temp_dir().join(format!("becy_q_{}", AssetUuid::new_v4().short()));
    std::fs::create_dir_all(root.join("assets/scenes")).unwrap();
    root
}

fn project_at(root: PathBuf) -> Project {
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
    .init_resource::<ButtonInput<KeyCode>>()
    .add_plugins(RuntimePlugin)
    .add_plugins(EditorCorePlugin {
        project_root: root.clone(),
    });
    app.finish();
    app.update();
    let w = app.world_mut();
    let main = root.join("assets/scenes/main.scn.ron");
    multiscene::reset_to_single(w, &main);
    w.resource_mut::<EditorDocument>().scene_path = main;
    app.update();
    Project { app, root }
}

fn project() -> Project {
    project_at(temp_root())
}

#[test]
fn area_lights() {
    let mut p = project();
    let w = p.w();
    let e = spawn_preset_raw(w, Preset::AreaLight, None);
    p.app.update();
    let w = p.w();
    let rect = w
        .get::<bevy::light::RectLight>(e)
        .expect("resolved to a Bevy RectLight");
    assert_eq!((rect.width, rect.height), (2.0, 1.0));
    assert!(Preset::LIGHTS.contains(&Preset::AreaLight));
    // Switching kind replaces the Bevy light.
    w.entity_mut(e).insert(LightKind::default());
    p.app.update();
    let w = p.w();
    assert!(w.get::<bevy::light::RectLight>(e).is_none() && w.get::<PointLight>(e).is_some());
    // The derived RectLight is never saved (only the LightKind is).
    let filter = becy_runtime::persistence_filter();
    assert!(!filter.is_allowed::<bevy::light::RectLight>());
    assert!(filter.is_allowed::<LightKind>());
    let mut area = LightKind::Area {
        color: Color::WHITE,
        intensity: 1.0,
        range: 1.0,
        width: 1.0,
        height: 1.0,
    };
    area.set_color(Color::srgb(1.0, 0.0, 0.0));
    assert_eq!(area.color(), Color::srgb(1.0, 0.0, 0.0));
}

#[test]
fn inventory_rules() {
    let mut inv = Inventory {
        items: vec![],
        slots: 2,
    };
    assert!(inv.add("coin", 3));
    assert!(inv.add("coin", 2), "stacks");
    assert!(inv.add("key", 1));
    assert!(!inv.add("gem", 1), "two slots");
    assert_eq!(inv.count("coin"), 5);
    assert!(!inv.remove("coin", 9), "not enough");
    assert!(inv.remove("key", 1));
    assert_eq!(inv.items.len(), 1, "empty stacks are removed");
    assert!(inv.has("coin", 5));
}

#[derive(Resource, Default)]
struct Seen(Vec<Interacted>, Vec<ItemCollected>);

#[test]
fn interact_and_pick_up() {
    let mut p = project();
    p.app.init_resource::<Seen>().add_systems(
        Last,
        |mut s: ResMut<Seen>,
         mut a: MessageReader<Interacted>,
         mut b: MessageReader<ItemCollected>| {
            s.0.extend(a.read().cloned());
            s.1.extend(b.read().cloned());
        },
    );
    let w = p.w();
    let player = w
        .spawn((
            Name::new("Player"),
            Transform::from_xyz(0.0, 0.0, 0.0),
            Interactor::default(),
            Inventory::default(),
        ))
        .id();
    let lever = w
        .spawn((
            Transform::from_xyz(1.0, 0.0, 0.0),
            Interactable {
                prompt: "Pull lever".into(),
                radius: 1.5,
                enabled: true,
                once: true,
                ..Default::default()
            },
        ))
        .id();
    let chest = w
        .spawn((
            Transform::from_xyz(-3.0, 0.0, 0.0),
            Interactable {
                prompt: "Open chest".into(),
                radius: 1.0,
                ..default()
            },
            Inventory {
                items: vec![ItemStack {
                    item: "gem".into(),
                    count: 2,
                }],
                slots: 0,
            },
        ))
        .id();
    let coin = w
        .spawn((Transform::from_xyz(0.3, 0.0, 0.3), Pickup::default()))
        .id();
    let far_coin = w
        .spawn((Transform::from_xyz(10.0, 0.0, 0.0), Pickup::default()))
        .id();
    ops::play(p.w());
    p.app.update();
    p.app.update();
    p.app.update();
    let w = p.w();
    // Touch pickup: collected and removed; the far one stays.
    assert_eq!(w.get::<Inventory>(player).unwrap().count("coin"), 1);
    assert!(w.get_entity(coin).is_err() && w.get_entity(far_coin).is_ok());
    // Focus: the lever is in range, the chest isn't.
    let focus = w.get::<InteractionFocus>(player).unwrap().clone();
    assert_eq!(
        (focus.target, focus.prompt.as_str()),
        (Some(lever), "Pull lever")
    );
    // Press E (the default Interact binding).
    w.resource_mut::<ButtonInput<KeyCode>>()
        .press(KeyCode::KeyE);
    p.app.update();
    let w = p.w();
    assert_eq!(
        w.resource::<Seen>().0,
        vec![Interacted {
            interactor: player,
            target: lever
        }]
    );
    assert!(
        !w.get::<Interactable>(lever).unwrap().enabled,
        "once: disabled after use"
    );
    w.resource_mut::<ButtonInput<KeyCode>>().reset_all();
    // Walk to the chest, interact from code: its items move over.
    w.get_mut::<Transform>(player).unwrap().translation = Vec3::new(-2.5, 0.0, 0.0);
    p.app.update();
    p.app.update(); // positions propagate at the end of a frame
    let w = p.w();
    assert_eq!(
        w.get::<InteractionFocus>(player).unwrap().target,
        Some(chest)
    );
    becy_runtime::interaction::request_interaction(w, player);
    p.app.update();
    let w = p.w();
    assert_eq!(w.get::<Inventory>(player).unwrap().count("gem"), 2);
    assert!(w.get::<Inventory>(chest).unwrap().items.is_empty());
    assert!(
        w.resource::<Seen>()
            .1
            .iter()
            .any(|c| c.item == "gem" && c.count == 2)
    );
    // Authoring components are saved; the focus is runtime-only (not reflected).
    let reg = w.resource::<AppTypeRegistry>().read();
    for t in [
        std::any::TypeId::of::<Interactable>(),
        std::any::TypeId::of::<Inventory>(),
        std::any::TypeId::of::<Pickup>(),
        std::any::TypeId::of::<Interactor>(),
    ] {
        assert!(reg.get(t).is_some());
    }
    assert!(
        reg.get(std::any::TypeId::of::<InteractionFocus>())
            .is_none()
    );
    drop(reg);
    // Create entries.
    let paths: Vec<String> = w
        .resource::<becy_editor::create::CreateRegistry>()
        .entries
        .iter()
        .map(|e| e.path.clone())
        .collect();
    for p in ["Gameplay/Interactable", "Gameplay/Pickup", "Gameplay/Chest"] {
        assert!(paths.iter().any(|x| x == p), "{p}");
    }
}

#[derive(Component, Reflect, Default, Clone, PartialEq, Debug)]
#[reflect(Component, Default)]
struct Loot {
    weights: HashMap<String, f32>,
    tags: HashSet<String>,
}

#[test]
fn maps_and_sets_are_editable_without_loss() {
    let mut p = project();
    let w = p.w();
    w.resource::<AppTypeRegistry>().write().register::<Loot>();
    let mut loot = Loot::default();
    loot.weights.insert("gold".into(), 0.5);
    loot.weights.insert("sword".into(), 0.1);
    loot.tags.extend(["rare".to_string(), "boss".to_string()]);
    let before = loot.clone();
    let reg = w.resource::<AppTypeRegistry>().clone();
    let reg = reg.read();
    let cx = becy_editor::ui::reflect_ui::ReflectCx::new(&reg, &[], &[]);
    let ctx = egui::Context::default();
    let mut changed = false;
    for _ in 0..3 {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            changed |= becy_editor::ui::reflect_ui::edit_default(
                ui,
                &mut loot,
                &cx,
                egui::Id::new("loot"),
            );
        });
        out.textures_delta.clear();
    }
    assert!(!changed, "drawing alone changes nothing");
    assert_eq!(loot, before, "entries survive the drain/re-insert");
}

#[test]
fn scene_tabs() {
    let mut p = project();
    let extra = p.root.join("assets/scenes/extra.scn.ron");
    let reg = p.w().resource::<AppTypeRegistry>().clone();
    std::fs::write(
        &extra,
        bevy::world_serialization::DynamicWorld::default()
            .serialize(&reg.read())
            .unwrap(),
    )
    .unwrap();
    let w = p.w();
    multiscene::apply_tab_action(w, TabAction::OpenAdditive(extra.clone()));
    let h = w
        .resource::<OpenScenes>()
        .by_path(&extra)
        .expect("opened additively");
    multiscene::apply_tab_action(w, TabAction::Activate(h));
    assert_eq!(w.resource::<OpenScenes>().active, h);
    multiscene::apply_tab_action(w, TabAction::ToggleHidden(h));
    multiscene::apply_tab_action(w, TabAction::ToggleLocked(h));
    assert!(w.resource::<OpenScenes>().is_hidden(h) && w.resource::<OpenScenes>().is_locked(h));
    let ctx = egui::Context::default();
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        multiscene::scene_tabs_ui(w, ui)
    });
    out.textures_delta.clear();
    let primary = w.resource::<OpenScenes>().primary();
    multiscene::apply_tab_action(w, TabAction::Unload(primary));
    assert!(
        w.resource::<ConsoleLog>()
            .0
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.level == LogLevel::Error && l.message.contains("primary")),
        "the primary can't be unloaded, visibly"
    );
    multiscene::apply_tab_action(w, TabAction::Unload(h));
    assert!(w.resource::<OpenScenes>().get(h).is_none());
    assert_eq!(w.resource::<OpenScenes>().active, primary);
}

#[test]
fn cargo_build_and_run_and_rust_analyzer() {
    let root = temp_root();
    let project = becy_editor::rust::RustProject {
        workspace: root.clone(),
        game_crate: root.join("crates/game"),
        editor_package: "becy".into(),
        player_package: "player".into(),
        available: true,
    };
    let build = CargoCommand::Build.args(&project);
    assert_eq!(build[..2], ["build", "--workspace"]);
    let mut s = ProjectSettings::default();
    s.project.startup_scene = "scenes/level1.scn.ron".into();
    s.save(&root.join("assets")).unwrap();
    let run = CargoCommand::Run.args(&project);
    assert_eq!(run[..3], ["run", "-p", "player"]);
    assert!(
        run.last()
            .unwrap()
            .ends_with("assets/scenes/level1.scn.ron"),
        "runs the startup scene: {run:?}"
    );
    assert_eq!(CargoCommand::Run.label(), "run");

    // rust-analyzer: status parsing, config, folder command.
    assert!(
        matches!(analyzer::parse_status(true, "rust-analyzer 1.95.0 (abc 2026-01-01)\n", ""), AnalyzerStatus::Installed(v) if v.starts_with("rust-analyzer 1.95"))
    );
    let AnalyzerStatus::Missing(m) = analyzer::parse_status(
        false,
        "",
        "error: Unknown binary 'rust-analyzer' in official toolchain",
    ) else {
        panic!()
    };
    assert!(m.contains("rustup component add rust-analyzer"));
    assert!(matches!(
        analyzer::parse_status(false, "", ""),
        AnalyzerStatus::Missing(_)
    ));
    let (path, written) = analyzer::ensure_config(&root).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(
        written
            && text.contains("check.command = \"clippy\"")
            && text.contains("cargo.targetDir = true")
    );
    std::fs::write(&path, "# mine").unwrap();
    assert!(
        !analyzer::ensure_config(&root).unwrap().1,
        "never overwrites the user's config"
    );
    assert_eq!(
        becy_editor::rust::folder_command("code -g {file}:{line}:{col}"),
        "code {file}"
    );
    assert_eq!(
        becy_editor::rust::folder_command("rustrover --line {line} {file}"),
        "rustrover {file}"
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn clip_preview_and_shader_variants() {
    use becy_runtime::animation::{ClipDesc, ClipEvent, KeyValue, Keyframe, Track};
    let clip = ClipDesc {
        duration: 2.0,
        tracks: vec![Track {
            target: "Door".into(),
            component: "bevy_transform::components::transform::Transform".into(),
            field: "translation".into(),
            keys: vec![
                Keyframe {
                    time: 0.0,
                    value: KeyValue::Vec3(Vec3::ZERO),
                    interpolation: Default::default(),
                },
                Keyframe {
                    time: 2.0,
                    value: KeyValue::Vec3(Vec3::new(0.0, 3.0, 0.0)),
                    interpolation: Default::default(),
                },
            ],
        }],
        events: vec![ClipEvent {
            time: 1.0,
            name: "creak".into(),
        }],
    };
    let summary = becy_editor::animation::clip_summary(&clip);
    assert_eq!(summary[0].0, "Door · Transform.translation");
    assert_eq!(summary[0].1, 2);
    assert_eq!(summary[0].2, Some((0.0, 3.0)));
    let ctx = egui::Context::default();
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        becy_editor::animation::clip_preview_ui(ui, &clip, egui::Id::new("c"))
    });
    out.textures_delta.clear();

    use becy_editor::rust::templates::{ScriptKind, render, render_shader};
    let rs = render(ScriptKind::ShaderMaterial, "Glow");
    assert!(
        rs.contains("#[bind_group_data(GlowKey)]")
            && rs.contains("fn specialize(")
            && rs.contains("\"SCANLINES\"")
            && rs.contains("pub enum GlowStyle")
    );
    assert!(
        rs.contains("let Some(fragment) = descriptor.fragment.as_mut() else"),
        "prepass/shadow pipelines have no fragment stage"
    );
    let wesl = render_shader("Glow");
    assert!(wesl.contains("@if(SCANLINES)") && wesl.contains("@if(FRESNEL)"));
}

#[test]
fn docking_moves_tabs_and_persists() {
    let mut d = Docks::default();
    assert_eq!(d.side_of(PanelTab::Hierarchy), Some(DockSide::Left));
    d.move_tab(PanelTab::Bottom(BottomTab::Console), DockSide::Right);
    assert_eq!(
        d.side_of(PanelTab::Bottom(BottomTab::Console)),
        Some(DockSide::Right)
    );
    assert_eq!(
        d.right.active_tab(),
        Some(PanelTab::Bottom(BottomTab::Console)),
        "moved tab is shown"
    );
    d.move_tab(PanelTab::Hierarchy, DockSide::Right);
    assert!(d.left.tabs.is_empty(), "the left dock is empty (hidden)");
    let spec = d.to_spec();
    assert_eq!(
        Docks::from_spec(&spec),
        Docks {
            last_requested: d.last_requested,
            ..d.clone()
        }
    );
    // Unknown names are dropped; missing tabs return to their default dock.
    let partial = Docks::from_spec(&DockSpec {
        left: vec!["Inspector".into(), "Nope".into(), "Inspector".into()],
        ..Default::default()
    });
    assert_eq!(
        partial.left.tabs,
        vec![PanelTab::Inspector, PanelTab::Hierarchy],
        "Hierarchy wasn't in the spec: back to its default dock"
    );
    assert_eq!(partial.bottom.tabs.len(), BottomTab::ALL.len());

    // In the editor: "Open Console" focuses the tab wherever it lives.
    let root = temp_root();
    let mut p = project_at(root.clone());
    let w = p.w();
    w.resource_mut::<Docks>()
        .move_tab(PanelTab::Bottom(BottomTab::Console), DockSide::Left);
    w.resource_mut::<PanelVisibility>().hierarchy = false;
    becy_editor::commands::run_command(w, "tab:Profiler");
    becy_editor::commands::run_command(w, "tab:Console");
    becy_editor::dock::sync_requests(w);
    assert_eq!(
        w.resource::<Docks>().left.active_tab(),
        Some(PanelTab::Bottom(BottomTab::Console))
    );
    assert!(
        becy_editor::dock::dock_visible(w, DockSide::Left),
        "its dock is shown"
    );
    // Draw docks headlessly (the right dock's Inspector needs window-only
    // plugins; the real-window smoke test covers it).
    w.resource_mut::<Docks>()
        .activate(PanelTab::Bottom(BottomTab::Profiler));
    let ctx = egui::Context::default();
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        for side in [DockSide::Left, DockSide::Bottom] {
            becy_editor::dock::dock_ui(w, ui, side, &mut |w, ui, tab| {
                becy_editor::ui::panel_content(w, ui, tab)
            });
        }
    });
    out.textures_delta.clear();
    // Layouts capture docks; the arrangement survives a restart.
    let saved = becy_editor::layout::capture(w, "x");
    assert_eq!(
        saved.docks.as_ref().unwrap().left,
        vec!["Hierarchy".to_string(), "Console".to_string()]
    );
    p.app.update();
    std::mem::forget(p); // keep the folder for the restart
    let mut p = project_at(root);
    assert_eq!(
        p.w()
            .resource::<Docks>()
            .side_of(PanelTab::Bottom(BottomTab::Console)),
        Some(DockSide::Left),
        "restored"
    );
    becy_editor::layout::apply_named(p.w(), "Default");
    let d = p.w().resource::<Docks>().clone();
    assert_eq!(
        d,
        Docks {
            last_requested: d.last_requested,
            ..Docks::default()
        },
        "presets use the default docks"
    );
}

fn png_bytes() -> Vec<u8> {
    let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([200, 100, 50, 255]));
    let mut buf = std::io::Cursor::new(Vec::new());
    img.write_to(&mut buf, image::ImageFormat::Png).unwrap();
    buf.into_inner()
}

#[test]
fn texture_import_settings_reach_bevys_loader() {
    // Settings ↔ sidecar map.
    let s = TextureSettings {
        color_space: ColorSpace::Linear,
        filter: Filter::Nearest,
        wrap: Wrap::Repeat,
    };
    let mut m = Default::default();
    s.write_map(&mut m);
    assert_eq!(TextureSettings::from_map(&m), s);
    TextureSettings::default().write_map(&mut m);
    assert!(m.is_empty(), "defaults aren't stored");
    assert!(
        is_ignored("textures/wood.png.meta"),
        ".meta files aren't assets"
    );

    // The .meta file Bevy reads, through Bevy's real image loader.
    let root = temp_root();
    std::fs::create_dir_all(root.join("assets/textures")).unwrap();
    let png = root.join("assets/textures/pixel.png");
    std::fs::write(&png, png_bytes()).unwrap();
    tex::write_bevy_meta(&png, &s).unwrap();
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin {
            file_path: root.join("assets").display().to_string(),
            ..default()
        },
        bevy::image::ImagePlugin::default(),
    ));
    // Headless: the render plugin normally registers the image loader.
    app.register_asset_loader(bevy::image::ImageLoader::new(
        bevy::image::CompressedImageFormats::empty(),
    ));
    app.finish();
    let handle: Handle<Image> = app
        .world()
        .resource::<AssetServer>()
        .load("textures/pixel.png");
    for _ in 0..400 {
        app.update();
        if app
            .world()
            .resource::<Assets<Image>>()
            .get(&handle)
            .is_some()
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let state = app.world().resource::<AssetServer>().load_state(&handle);
    let img = app
        .world()
        .resource::<Assets<Image>>()
        .get(&handle)
        .unwrap_or_else(|| panic!("loaded with the .meta settings: {state:?}"));
    assert!(
        !img.texture_descriptor.format.is_srgb(),
        "Linear colour space: {:?}",
        img.texture_descriptor.format
    );
    match &img.sampler {
        bevy::image::ImageSampler::Descriptor(d) => {
            assert_eq!(d.mag_filter, bevy::image::ImageFilterMode::Nearest);
            assert_eq!(d.address_mode_u, bevy::image::ImageAddressMode::Repeat);
        }
        other => panic!("expected a sampler descriptor: {other:?}"),
    }
    // Back to defaults: the .meta file goes away.
    tex::write_bevy_meta(&png, &TextureSettings::default()).unwrap();
    assert!(!tex::bevy_meta_path(&png).exists());

    // The asset database ignores the .meta next to an asset.
    tex::write_bevy_meta(&png, &s).unwrap();
    let mut db = AssetDatabase::new(root.join("assets"));
    let reg = ImporterRegistry::default();
    db.apply_scan(scan(&db.root.clone(), &db.hash_cache()), &reg);
    assert!(db.records().all(|r| !r.path.ends_with(".meta")));
    assert!(db.by_path("textures/pixel.png").is_some());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn thumbnails_queue_and_reuse_fresh_files() {
    use becy_editor::assets::preview::{ThumbnailBaker, scan_thumbnails};
    let mut p = project();
    let assets = p.root.join("assets");
    std::fs::write(
        assets.join("scenes/a.scn.ron"),
        "(resources: {}, entities: {})",
    )
    .unwrap();
    std::fs::write(
        assets.join("scenes/b.scn.ron"),
        "(resources: {}, entities: {})",
    )
    .unwrap();
    let mut db = AssetDatabase::new(assets.clone());
    let reg = ImporterRegistry::default();
    db.apply_scan(scan(&db.root.clone(), &db.hash_cache()), &reg);
    let a = db.by_path("scenes/a.scn.ron").unwrap().uuid;
    let b = db.by_path("scenes/b.scn.ron").unwrap().uuid;
    let pipeline = becy_editor::assets::AssetPipeline::new(&p.root);
    // A fresh thumbnail for `a` already exists (e.g. from a previous session).
    let thumb = pipeline.thumbnail_path(a);
    std::fs::create_dir_all(thumb.parent().unwrap()).unwrap();
    std::fs::write(&thumb, png_bytes()).unwrap();
    let w = p.w();
    w.insert_resource(db);
    w.insert_resource(pipeline);
    w.init_resource::<ThumbnailBaker>();
    scan_thumbnails(w);
    assert!(
        w.resource::<AssetDatabase>().get(a).unwrap().has_thumbnail,
        "fresh file reused"
    );
    let baker = w.resource::<ThumbnailBaker>();
    assert!(
        baker.queue.contains(&b) && !baker.queue.contains(&a),
        "{:?}",
        baker.queue
    );
    scan_thumbnails(w);
    assert_eq!(
        w.resource::<ThumbnailBaker>()
            .queue
            .iter()
            .filter(|x| **x == b)
            .count(),
        1,
        "queued once"
    );
}
