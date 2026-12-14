//! Milestone O: the plugin system and the stable editor API.

use becy_editor::EditorCorePlugin;
use becy_editor::api::*;
use becy_editor::multiscene;
use becy_editor::packaging::{self, BuildStatus, Stage};
use becy_editor::plugins;
use becy_editor::state::{ConsoleLog as Log, EditorDocument as Doc, LogLevel as Level};
use becy_runtime::AssetUuid;
use becy_runtime::prelude::*;
use bevy::prelude::*;
use bevy::state::app::StatesPlugin;
use bevy_egui::egui;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

#[derive(Component, Reflect, Default, Clone)]
#[reflect(Component, Default)]
struct Door {
    open: bool,
}

#[derive(Resource, Reflect, Default)]
#[reflect(Resource, Default)]
struct DoorStats {
    editor_ticks: u32,
    game_ticks: u32,
}

struct DoorTool;
impl EditorTool for DoorTool {
    fn id(&self) -> &'static str {
        "Door"
    }
    fn icon(&self) -> &'static str {
        "Door"
    }
    fn update(&mut self, _world: &mut World, _input: &ViewportInput) -> bool {
        false
    }
}

struct DoorImporter;
impl AssetImporter for DoorImporter {
    fn name(&self) -> &'static str {
        "door"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["door"]
    }
    fn kind(&self, _: &str) -> AssetKind {
        AssetKind::Data
    }
    fn import(&self, _ctx: &ImportContext) -> Result<ImportOutput, String> {
        Ok(ImportOutput::default())
    }
}

/// Uses every extension point.
struct DoorPlugin {
    menu_runs: Arc<AtomicUsize>,
}

impl EditorPlugin for DoorPlugin {
    fn info(&self) -> PluginInfo {
        PluginInfo::new("test.doors", "Door Tools")
            .version("1.2.3")
            .author("Tests")
            .description("Everything a plugin can add")
    }
    fn build(&self, editor: &mut EditorApp) {
        let runs = self.menu_runs.clone();
        editor
            .register_component::<Door>()
            .init_resource::<DoorStats>()
            .add_systems(Update, |mut s: ResMut<DoorStats>| s.editor_ticks += 1)
            .add_game_systems(|mut s: ResMut<DoorStats>| s.game_ticks += 1)
            .inspector::<Door>(|ui, door, cx, id| edit_default(ui, door, cx, id))
            .window("test.doors.window", "Doors", |world, ui| {
                ui.label(format!(
                    "{} doors",
                    world
                        .iter_entities()
                        .filter(|e| e.contains::<Door>())
                        .count()
                ));
            })
            .tool(DoorTool)
            .importer(DoorImporter)
            .menu_item("Tools/Doors/Open All", move |world| {
                runs.fetch_add(1, Ordering::SeqCst);
                let mut q = world.query::<&mut Door>();
                for mut d in q.iter_mut(world) {
                    d.open = true;
                }
            })
            .menu_item_when("Edit/Close All Doors", |_| false, |_| {})
            .gizmo::<Door>(|gizmos, gt, _door, _sel| {
                gizmos.sphere(
                    Isometry3d::from_translation(gt.translation()),
                    0.2,
                    Color::WHITE,
                );
            })
            .create_entry("Doors/Door", "A door", |world, parent| {
                let e = empty_object(world, "Door", parent);
                world.entity_mut(e).insert(Door::default());
                e
            })
            .build_step("Count doors", BuildStage::BeforeCompile, |_| Ok(()))
            .build_step("Stamp", BuildStage::AfterPackage, |ctx| {
                std::fs::write(ctx.package_dir.as_ref().unwrap().join("doors.txt"), "ok")
                    .map_err(|e| e.to_string())
            });
    }
}

struct Simple {
    id: &'static str,
    deps: &'static [&'static str],
    api: u32,
    panics: bool,
}

impl EditorPlugin for Simple {
    fn info(&self) -> PluginInfo {
        PluginInfo::new(self.id, self.id)
            .depends_on(self.deps)
            .requires_api(self.api)
    }
    fn build(&self, editor: &mut EditorApp) {
        editor.menu_item(&format!("Plugins/{}", self.id), |_| {});
        if self.panics {
            panic!("boom in {}", self.id);
        }
        editor.menu_item("Plugins/Crash", |_| panic!("menu crash"));
        editor.window(
            &format!("{}.w", self.id),
            &format!("{} window", self.id),
            |_, _| panic!("window crash"),
        );
    }
}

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

fn project_with(settings: Option<ProjectSettings>, add: impl FnOnce(&mut App)) -> Project {
    let root = std::env::temp_dir().join(format!("becy_o_{}", AssetUuid::new_v4().short()));
    std::fs::create_dir_all(root.join("assets/scenes")).unwrap();
    if let Some(s) = settings {
        s.save(&root.join("assets")).unwrap();
    }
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
    add(&mut app);
    app.finish();
    app.update();
    let w = app.world_mut();
    let main = root.join("assets/scenes/main.scn.ron");
    multiscene::reset_to_single(w, &main);
    w.resource_mut::<Doc>().scene_path = main;
    app.update();
    Project { app, root }
}

fn errors(w: &World) -> Vec<String> {
    w.resource::<Log>()
        .0
        .lock()
        .unwrap()
        .iter()
        .filter(|l| l.level == Level::Error)
        .map(|l| l.message.clone())
        .collect()
}

#[test]
fn a_plugin_contributes_everything_and_is_listed() {
    let runs = Arc::new(AtomicUsize::new(0));
    let r = runs.clone();
    let mut p = project_with(None, move |app| {
        app.add_editor_plugin(DoorPlugin { menu_runs: r });
    });
    let w = p.w();
    let reg = w.resource::<PluginRegistry>();
    let rec = reg.get("test.doors").unwrap();
    assert_eq!(rec.state, PluginState::Active);
    assert_eq!(rec.info.version, "1.2.3");
    use ContributionKind::*;
    for kind in [
        Component,
        Resource,
        System,
        Inspector,
        Window,
        Tool,
        Importer,
        Menu,
        Gizmo,
        CreateEntry,
        BuildStep,
    ] {
        assert!(
            rec.contributions.iter().any(|(k, _)| *k == kind),
            "{kind:?} recorded: {:?}",
            rec.contributions
        );
    }
    assert!(rec.contributions.contains(&(Component, "Door".into())));
    assert!(
        reg.plugins.iter().filter(|p| p.builtin).count() >= 8,
        "built-in modules are listed too"
    );

    // Each contribution really landed in its editor registry.
    assert!(
        w.resource::<AppTypeRegistry>()
            .read()
            .get(std::any::TypeId::of::<Door>())
            .is_some()
    );
    assert!(
        w.resource::<becy_editor::ui::custom::InspectorRegistry>()
            .get(std::any::TypeId::of::<Door>())
            .is_some()
    );
    assert!(
        w.resource::<becy_editor::tools::ToolRegistry>()
            .list()
            .iter()
            .any(|(id, ..)| *id == "Door")
    );
    assert!(
        w.resource::<becy_editor::assets::ImporterRegistry>()
            .for_path("level.door")
            .name()
            == "door"
    );
    assert!(
        w.resource::<becy_editor::create::CreateRegistry>()
            .entries
            .iter()
            .any(|e| e.path == "Doors/Door")
    );
    assert_eq!(
        w.resource::<PluginRegistry>()
            .steps(BuildStage::AfterPackage)
            .len(),
        1
    );

    // Systems: editor systems always run; game systems only while playing.
    let before = w.resource::<DoorStats>().editor_ticks;
    p.app.update();
    let s = p.w().resource::<DoorStats>();
    assert!(s.editor_ticks > before);
    assert_eq!(s.game_ticks, 0, "game systems wait for Play");
    becy_editor::ops::play(p.w());
    p.app.update();
    p.app.update();
    assert!(
        p.w().resource::<DoorStats>().game_ticks > 0,
        "and run in Play"
    );
    becy_editor::ops::stop(p.w());
    p.app.update();

    // Create entry + menu item (by path, as the menu bar would).
    let w = p.w();
    let door = create_entry_at(w, "Doors/Door", Some(Vec3::new(2.0, 0.0, 3.0)), None).unwrap();
    assert_eq!(
        w.get::<Transform>(door).unwrap().translation,
        Vec3::new(2.0, 0.0, 3.0)
    );
    assert!(
        w.resource::<becy_editor::history::EditorHistory>()
            .can_undo()
    );
    assert!(plugins::run_menu_path(w, "Tools/Doors/Open All"));
    assert_eq!(runs.load(Ordering::SeqCst), 1);
    assert!(w.get::<Door>(door).unwrap().open);
    assert_eq!(
        plugins::extra_menus(w),
        vec!["Tools".to_string()],
        "Edit is a built-in menu; Tools is new"
    );

    // UI: menus, windows and the Plugins window draw headlessly.
    w.resource_mut::<PluginRegistry>().windows[0].open = true;
    w.resource_mut::<PluginRegistry>().window_open = true;
    let ctx = egui::Context::default();
    for _ in 0..2 {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            plugins::menu_items(w, ui, "Tools");
            plugins::menu_items(w, ui, "Edit");
            plugins::window_toggles(w, ui);
            plugins::plugins_ui(w, ui);
        });
        out.textures_delta.clear();
        let ctx2 = ctx.clone();
        let mut out = ctx.run_ui(egui::RawInput::default(), |_| {
            plugins::draw_windows(w, &ctx2)
        });
        out.textures_delta.clear();
    }
    assert!(errors(w).is_empty(), "{:?}", errors(w));
}

#[test]
fn bad_plugins_are_refused_or_contained() {
    let mut p = project_with(None, |app| {
        app.add_editor_plugin(Simple {
            id: "a",
            deps: &[],
            api: 1,
            panics: false,
        })
        .add_editor_plugin(Simple {
            id: "a",
            deps: &[],
            api: 1,
            panics: false,
        })
        .add_editor_plugin(Simple {
            id: "future",
            deps: &[],
            api: EDITOR_API_VERSION + 1,
            panics: false,
        })
        .add_editor_plugin(Simple {
            id: "needs_x",
            deps: &["x"],
            api: 1,
            panics: false,
        })
        .add_editor_plugin(Simple {
            id: "needs_a",
            deps: &["a"],
            api: 1,
            panics: false,
        })
        .add_editor_plugin(Simple {
            id: "crashy",
            deps: &[],
            api: 1,
            panics: true,
        });
    });
    let w = p.w();
    let reg = w.resource::<PluginRegistry>().clone();
    assert_eq!(
        reg.plugins.iter().filter(|p| p.info.id == "a").count(),
        1,
        "duplicate id refused"
    );
    assert_eq!(reg.get("a").unwrap().state, PluginState::Active);
    assert!(
        matches!(&reg.get("future").unwrap().state, PluginState::Failed(e) if e.contains("API v2"))
    );
    assert!(
        matches!(&reg.get("needs_x").unwrap().state, PluginState::Failed(e) if e.contains("'x'"))
    );
    assert_eq!(
        reg.get("needs_a").unwrap().state,
        PluginState::Active,
        "dependency satisfied"
    );
    assert!(
        matches!(&reg.get("crashy").unwrap().state, PluginState::Failed(e) if e.contains("boom in crashy"))
    );
    let errs = errors(w);
    assert!(
        errs.iter().any(|e| e.contains("already uses the id 'a'")),
        "{errs:?}"
    );
    assert!(errs.iter().any(|e| e.contains("boom in crashy")));
    // Failed plugins contribute nothing visible.
    assert!(!reg.menus.iter().any(|m| m.owner == "future"));
    let items_of_crashy = reg.menus.iter().filter(|m| m.owner == "crashy").count();
    assert_eq!(
        items_of_crashy, 1,
        "what it registered before panicking stays recorded…"
    );
    assert!(!reg.is_active("crashy"), "…but isn't shown (inactive)");

    // A panicking menu action and window are caught and switched off.
    assert!(plugins::run_menu_path(w, "Plugins/Crash"));
    let reg = w.resource::<PluginRegistry>();
    assert!(
        reg.menus
            .iter()
            .find(|m| m.path == "Plugins/Crash")
            .unwrap()
            .failed
    );
    assert!(
        reg.get("a")
            .unwrap()
            .errors
            .iter()
            .any(|e| e.contains("menu crash"))
    );
    let i = reg.windows.iter().position(|x| x.id == "a.w").unwrap();
    w.resource_mut::<PluginRegistry>().windows[i].open = true;
    let ctx = egui::Context::default();
    let ctx2 = ctx.clone();
    let mut out = ctx.run_ui(egui::RawInput::default(), |_| {
        plugins::draw_windows(w, &ctx2)
    });
    out.textures_delta.clear();
    assert!(w.resource::<PluginRegistry>().windows[i].failed);
    assert!(errors(w).iter().any(|e| e.contains("window crash")));
    p.app.update(); // the editor keeps running
}

#[test]
fn disabling_plugins_from_settings() {
    let mut settings = ProjectSettings::default();
    settings.plugins.disabled = vec!["test.doors".into()];
    let mut p = project_with(Some(settings), |app| {
        app.add_editor_plugin(DoorPlugin {
            menu_runs: Default::default(),
        });
    });
    let w = p.w();
    let reg = w.resource::<PluginRegistry>();
    assert_eq!(reg.get("test.doors").unwrap().state, PluginState::Disabled);
    assert!(
        reg.get("test.doors").unwrap().contributions.is_empty(),
        "not built"
    );
    assert!(
        !w.get_resource::<becy_editor::tools::ToolRegistry>()
            .is_some_and(|t| t.list().iter().any(|(id, ..)| *id == "Door"))
    );
    assert!(w.get_resource::<DoorStats>().is_none());

    // Re-enabling is saved and flagged for restart.
    plugins::set_plugin_enabled(w, "test.doors", true);
    assert!(w.resource::<ProjectSettings>().plugins.disabled.is_empty());
    assert!(w.resource::<PluginRegistry>().restart_needed);

    // The master switch disables every project plugin.
    let mut settings = ProjectSettings::default();
    settings.plugins.editor_extensions = false;
    let mut p = project_with(Some(settings), |app| {
        app.add_editor_plugin(Simple {
            id: "a",
            deps: &[],
            api: 1,
            panics: false,
        });
    });
    assert_eq!(
        p.w().resource::<PluginRegistry>().get("a").unwrap().state,
        PluginState::Disabled
    );
    assert_eq!(
        p.w()
            .resource::<PluginRegistry>()
            .get("becy.core")
            .unwrap()
            .state,
        PluginState::Active,
        "built-ins stay"
    );
}

#[test]
fn build_steps_run_in_the_pipeline() {
    let mut p = project_with(None, |app| {
        app.add_editor_plugin(DoorPlugin {
            menu_runs: Default::default(),
        });
    });
    let reg = p.w().resource::<PluginRegistry>().clone();
    let log = Log::default();
    let pkg = p.root.join("pkg");
    std::fs::create_dir_all(&pkg).unwrap();
    let ctx = BuildContext {
        workspace: p.root.clone(),
        assets_dir: p.root.join("assets"),
        package_dir: Some(pkg.clone()),
        profile: BuildProfile::Debug,
        target: BuildTarget::Host,
        settings: ProjectSettings::default(),
        log: log.clone(),
    };
    let steps = [
        reg.steps(BuildStage::BeforeCompile),
        reg.steps(BuildStage::AfterPackage),
    ]
    .concat();
    packaging::run_steps(&steps, BuildStage::AfterPackage, &ctx).unwrap();
    assert_eq!(
        std::fs::read_to_string(pkg.join("doors.txt")).unwrap(),
        "ok"
    );
    assert!(
        log.0
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.message.contains("Build step: Stamp (test.doors)"))
    );

    // A failing step stops the build before cargo runs, with its name.
    let failing = plugins::BuildStep {
        owner: "test.doors",
        name: "Validate".into(),
        stage: BuildStage::BeforeCompile,
        run: Arc::new(|_| Err("2 doors have no hinge".into())),
    };
    let panicking = plugins::BuildStep {
        owner: "test.doors",
        name: "Oops".into(),
        stage: BuildStage::BeforeCompile,
        run: Arc::new(|_| panic!("x")),
    };
    assert!(
        packaging::run_steps(
            std::slice::from_ref(&panicking),
            BuildStage::BeforeCompile,
            &ctx
        )
        .unwrap_err()
        .contains("'Oops' (test.doors) panicked")
    );
    let status = BuildStatus::default();
    packaging::start_build_with_steps(
        log.clone(),
        status.clone(),
        p.root.clone(),
        p.root.join("assets"),
        ProjectSettings::default(),
        false,
        vec![failing],
    );
    let start = std::time::Instant::now();
    while status.busy.load(Ordering::SeqCst) {
        assert!(start.elapsed().as_secs() < 30);
        std::thread::sleep(Duration::from_millis(50));
    }
    let job = status.job().unwrap();
    assert_eq!(job.stage, Stage::Failed);
    assert!(
        job.message
            .contains("Build step 'Validate' (test.doors) failed: 2 doors have no hinge"),
        "{}",
        job.message
    );
    assert_eq!(job.crates_compiled, 0, "cargo never ran");
}
