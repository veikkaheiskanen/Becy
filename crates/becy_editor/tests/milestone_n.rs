//! Milestone N: project settings, input actions, build profiles/targets,
//! packaging.

use becy_editor::EditorCorePlugin;
use becy_editor::multiscene;
use becy_editor::packaging::{self, BuildStatus, Stage};
use becy_editor::project_settings::{self as ps, Listening, ProjectSettingsUi};
use becy_editor::state::*;
use becy_runtime::AssetUuid;
use becy_runtime::input::{ActionKind, Binding, Stick};
use becy_runtime::prelude::*;
use becy_runtime::project::{MsaaSetting, PROJECT_FILE};
use bevy::input::gamepad::{Gamepad, GamepadAxis, GamepadButton};
use bevy::prelude::*;
use bevy::state::app::StatesPlugin;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::Duration;

struct Project {
    app: App,
    root: PathBuf,
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn temp_root(tag: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("becy_n_{tag}_{}", AssetUuid::new_v4().short()));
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
    .init_resource::<bevy::audio::GlobalVolume>()
    .init_resource::<ButtonInput<KeyCode>>()
    .init_resource::<ButtonInput<MouseButton>>()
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
    project_at(temp_root("p"))
}

#[test]
fn settings_round_trip_load_and_apply() {
    // RON round trip; missing fields take defaults; invalid files are errors.
    let mut s = ProjectSettings::default();
    s.project.name = "Space Goat".into();
    s.build.profile = BuildProfile::Shipping;
    s.gameplay.values.push(becy_runtime::project::GameValue {
        name: "speed".into(),
        value: becy_runtime::project::SettingValue::Float(7.5),
    });
    let text = s.to_ron().unwrap();
    assert_eq!(ProjectSettings::from_ron(&text).unwrap(), s);
    let partial = ProjectSettings::from_ron("(project: (name: \"Tiny\"))").unwrap();
    assert_eq!(partial.project.name, "Tiny");
    assert_eq!(
        partial.project.startup_scene, "scenes/main.scn.ron",
        "missing fields take defaults"
    );
    assert_eq!(partial.input, InputMap::default());
    assert!(ProjectSettings::from_ron("(project: 5)").is_err());
    assert_eq!(s.gameplay.float("speed"), Some(7.5));
    let defaults = InputMap::default();
    let names: Vec<&str> = defaults.actions.iter().map(|a| a.name.as_str()).collect();
    for n in ["Move", "Jump", "Fire", "Interact", "Pause"] {
        assert!(names.contains(&n), "default action {n}");
    }

    // A project with a settings file: loaded at startup, applied at runtime.
    let root = temp_root("load");
    let mut on_disk = ProjectSettings::default();
    on_disk.project.name = "Loaded".into();
    on_disk.physics.fixed_timestep_hz = 30.0;
    on_disk.audio.master_volume = 0.25;
    on_disk.rendering.msaa = MsaaSetting::Off;
    on_disk.save(&root.join("assets")).unwrap();
    let mut p = project_at(root);
    let w = p.app.world_mut();
    assert_eq!(w.resource::<ProjectSettings>().project.name, "Loaded");
    let cam = w.spawn(GameCamera::default()).id();
    p.app.update();
    let w = p.app.world_mut();
    assert!((w.resource::<Time<Fixed>>().timestep().as_secs_f64() - 1.0 / 30.0).abs() < 1e-6);
    assert!((w.resource::<bevy::audio::GlobalVolume>().volume.to_linear() - 0.25).abs() < 1e-4);
    assert_eq!(w.get::<Msaa>(cam), Some(&Msaa::Off));
    assert_eq!(
        *w.resource::<InputMap>(),
        w.resource::<ProjectSettings>().input
    );

    // The window description.
    let win = w.resource::<ProjectSettings>().window();
    assert_eq!(win.title, "Loaded");
    assert_eq!(win.resolution.width(), 1280.0);

    // An invalid file: defaults, an error, and the file is left alone.
    let root = temp_root("bad");
    std::fs::write(root.join("assets").join(PROJECT_FILE), "(this is not valid").unwrap();
    let mut p = project_at(root);
    let w = p.app.world_mut();
    assert!(w.resource::<ps::SavedSettings>().load_error.is_some());
    let errors = w
        .resource::<ConsoleLog>()
        .0
        .lock()
        .unwrap()
        .iter()
        .filter(|l| l.level == LogLevel::Error && l.message.contains("Project settings"))
        .count();
    assert_eq!(errors, 1);
    std::thread::sleep(Duration::from_millis(600));
    p.app.update();
    p.app.update();
    let text = std::fs::read_to_string(p.root.join("assets").join(PROJECT_FILE)).unwrap();
    assert_eq!(
        text, "(this is not valid",
        "never overwritten without an edit"
    );
}

#[test]
fn editing_settings_is_undoable_and_autosaved() {
    let mut p = project();
    let w = p.app.world_mut();
    w.resource_mut::<EditorDocument>().dirty = false;
    let mut after = w.resource::<ProjectSettings>().clone();
    after.physics.fixed_timestep_hz = 50.0;
    ps::apply_edit(w, after, "Edit Physics settings", false);
    assert!(
        !w.resource::<EditorDocument>().dirty,
        "settings edits don't dirty the scene"
    );
    p.app.update();
    std::thread::sleep(Duration::from_millis(600));
    p.app.update();
    let file = p.root.join("assets").join(PROJECT_FILE);
    let saved = ProjectSettings::load(&p.root.join("assets")).unwrap();
    assert!(file.exists());
    assert_eq!(
        saved.physics.fixed_timestep_hz, 50.0,
        "autosaved after the change settles"
    );
    let w = p.app.world_mut();
    becy_editor::history::undo(w);
    assert_eq!(
        w.resource::<ProjectSettings>().physics.fixed_timestep_hz,
        64.0
    );
}

fn press(app: &mut App, keys: &[KeyCode]) {
    let mut input = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
    input.reset_all();
    for k in keys {
        input.press(*k);
    }
}

#[test]
fn input_actions_keyboard_gamepad_and_rebinding() {
    let mut p = project();
    press(&mut p.app, &[KeyCode::KeyW, KeyCode::Space]);
    p.app.update();
    let a = p.app.world().resource::<ActionState>();
    assert_eq!(a.axis2("Move"), Vec2::Y);
    assert!(a.just_pressed("Jump") && a.pressed("Jump"));
    assert!(!a.pressed("Fire"));
    p.app.update();
    let a = p.app.world().resource::<ActionState>();
    assert!(
        a.pressed("Jump") && !a.just_pressed("Jump"),
        "held, not just pressed"
    );

    // Diagonals are normalized; releasing reports just_released.
    press(&mut p.app, &[KeyCode::KeyW, KeyCode::KeyD]);
    p.app.update();
    let a = p.app.world().resource::<ActionState>();
    assert!((a.axis2("Move").length() - 1.0).abs() < 1e-5);
    assert!(a.just_released("Jump"));

    // Mouse button → Fire.
    press(&mut p.app, &[]);
    p.app
        .world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .press(MouseButton::Left);
    p.app.update();
    assert!(p.app.world().resource::<ActionState>().pressed("Fire"));
    p.app
        .world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .reset_all();

    // Gamepad: South → Jump, left stick → Move (dead zone respected).
    let pad = p.app.world_mut().spawn(Gamepad::default()).id();
    {
        let mut e = p.app.world_mut().entity_mut(pad);
        let mut g = e.get_mut::<Gamepad>().unwrap();
        g.digital_mut().press(GamepadButton::South);
        g.analog_mut().set(GamepadAxis::LeftStickX, 0.8);
        g.analog_mut().set(GamepadAxis::LeftStickY, 0.0);
    }
    p.app.update();
    let a = p.app.world().resource::<ActionState>();
    assert!(a.pressed("Jump"));
    assert!(
        (a.axis2("Move").x - 0.8).abs() < 1e-4,
        "{:?}",
        a.axis2("Move")
    );
    {
        let mut e = p.app.world_mut().entity_mut(pad);
        let mut g = e.get_mut::<Gamepad>().unwrap();
        g.digital_mut().reset_all();
        g.analog_mut().set(GamepadAxis::LeftStickX, 0.1);
    }
    p.app.update();
    assert_eq!(
        p.app.world().resource::<ActionState>().axis2("Move"),
        Vec2::ZERO,
        "inside the dead zone"
    );

    // Capturing bindings.
    let mut keys = ButtonInput::<KeyCode>::default();
    keys.press(KeyCode::KeyK);
    assert_eq!(
        ps::capture_binding(Some(&keys), &[], ActionKind::Button),
        Some(Binding::Key(KeyCode::KeyK))
    );
    let mut g = Gamepad::default();
    g.analog_mut().set(GamepadAxis::RightZ, 0.9);
    assert_eq!(
        ps::capture_binding(None, &[&g], ActionKind::Button),
        Some(Binding::GamepadAxis {
            axis: GamepadAxis::RightZ,
            positive: true
        })
    );
    let mut g = Gamepad::default();
    g.analog_mut().set(GamepadAxis::LeftStickY, -0.9);
    assert_eq!(
        ps::capture_binding(None, &[&g], ActionKind::Axis2D),
        Some(Binding::Stick(Stick::Left))
    );
    assert_eq!(ps::capture_binding(None, &[], ActionKind::Button), None);

    // Listen: rebind Jump's first binding to J (Space no longer jumps).
    let w = p.app.world_mut();
    let jump = w
        .resource::<ProjectSettings>()
        .input
        .actions
        .iter()
        .position(|a| a.name == "Jump")
        .unwrap();
    w.resource_mut::<ProjectSettingsUi>().listening = Some(Listening {
        action: jump,
        binding: Some(0),
        frames: 0,
    });
    press(&mut p.app, &[KeyCode::KeyJ]);
    for _ in 0..3 {
        p.app.update();
    }
    let w = p.app.world();
    assert!(
        w.resource::<ProjectSettingsUi>().listening.is_none(),
        "captured"
    );
    assert_eq!(
        w.resource::<ProjectSettings>().input.actions[jump].bindings[0],
        Binding::Key(KeyCode::KeyJ)
    );
    p.app.update();
    assert!(
        p.app.world().resource::<ActionState>().pressed("Jump"),
        "J now jumps"
    );
    press(&mut p.app, &[KeyCode::Space]);
    p.app.update();
    assert!(
        !p.app.world().resource::<ActionState>().pressed("Jump"),
        "Space no longer does"
    );
    // Undo restores Space.
    becy_editor::history::undo(p.app.world_mut());
    p.app.update();
    assert!(p.app.world().resource::<ActionState>().pressed("Jump"));
}

#[test]
fn build_commands_targets_and_toolchain_checks() {
    let args = packaging::cargo_args(BuildProfile::Shipping, BuildTarget::Web);
    assert_eq!(
        args[..5],
        ["build", "-p", "player", "--profile", "shipping"]
    );
    assert!(
        args.windows(2)
            .any(|w| w == ["--target", "wasm32-unknown-unknown"])
    );
    let debug = packaging::cargo_args(BuildProfile::Debug, BuildTarget::Host);
    assert!(debug.contains(&"dev".to_string()) && !debug.contains(&"--target".to_string()));
    let ws = Path::new("/ws");
    assert_eq!(
        packaging::artifact_path(ws, BuildProfile::Debug, BuildTarget::Host),
        ws.join("target/debug")
            .join(BuildTarget::Host.executable(cfg!(windows)))
    );
    assert_eq!(
        packaging::artifact_path(ws, BuildProfile::Release, BuildTarget::WindowsX64),
        ws.join("target/x86_64-pc-windows-msvc/release/player.exe")
    );
    assert_eq!(
        packaging::package_name(BuildTarget::LinuxX64, BuildProfile::Development),
        "linux-x64-development"
    );

    let installed =
        packaging::parse_installed_targets("aarch64-apple-darwin\nwasm32-unknown-unknown\n\n");
    assert_eq!(installed.len(), 2);
    assert!(
        packaging::missing_requirements(BuildTarget::Host, &Default::default(), false).is_none()
    );
    let none = Default::default();
    let web = packaging::missing_requirements(BuildTarget::Web, &none, false).unwrap();
    assert!(
        web.contains("rustup target add wasm32-unknown-unknown"),
        "{web}"
    );
    let web = packaging::missing_requirements(BuildTarget::Web, &installed, false).unwrap();
    assert!(web.contains("wasm-bindgen"), "{web}");
    assert!(packaging::missing_requirements(BuildTarget::Web, &installed, true).is_none());
    let host = packaging::host_triple();
    let host_target = BuildTarget::ALL
        .into_iter()
        .find(|t| t.triple() == Some(host.as_str()));
    if let Some(t) = host_target {
        assert!(
            packaging::missing_requirements(t, &none, false).is_none(),
            "the host's own triple needs nothing"
        );
    }
}

#[test]
fn packaging_layout() {
    let root = temp_root("pkg");
    let assets = root.join("assets");
    std::fs::write(assets.join("scenes/main.scn.ron"), "()").unwrap();
    std::fs::write(assets.join("scenes/main.scn.ron.becy"), "meta").unwrap();
    std::fs::create_dir_all(assets.join("textures")).unwrap();
    std::fs::write(assets.join("textures/wood.png"), [0u8; 4]).unwrap();
    let exe = root.join("player");
    std::fs::write(&exe, b"#!fake").unwrap();
    let mut s = ProjectSettings::default();
    s.project.startup_scene = "scenes/main.scn.ron".into();
    let log = ConsoleLog::default();
    let out = root.join("dist");
    let dir = packaging::package(
        &assets,
        &s,
        &exe,
        &out,
        BuildTarget::LinuxX64,
        BuildProfile::Release,
        &log,
    )
    .unwrap();
    assert_eq!(dir, out.join("linux-x64-release"));
    assert!(dir.join("player").exists());
    assert!(dir.join("assets/scenes/main.scn.ron").exists());
    assert!(dir.join("assets/textures/wood.png").exists());
    assert!(
        !dir.join("assets/scenes/main.scn.ron.becy").exists(),
        "editor files stripped"
    );
    assert_eq!(
        ProjectSettings::load(&dir.join("assets")).unwrap(),
        s,
        "settings shipped"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("startup_scene.txt")).unwrap(),
        "scenes/main.scn.ron"
    );
    // Without stripping, and repackaging replaces the old folder.
    s.build.strip_editor_files = false;
    std::fs::write(dir.join("stale.txt"), "x").unwrap();
    let dir = packaging::package(
        &assets,
        &s,
        &exe,
        &out,
        BuildTarget::LinuxX64,
        BuildProfile::Release,
        &log,
    )
    .unwrap();
    assert!(dir.join("assets/scenes/main.scn.ron.becy").exists());
    assert!(!dir.join("stale.txt").exists());
    // Missing executable: a visible error.
    let err = packaging::package(
        &assets,
        &s,
        &root.join("nope"),
        &out,
        BuildTarget::LinuxX64,
        BuildProfile::Debug,
        &log,
    )
    .unwrap_err();
    assert!(err.contains("nope"), "{err}");
    let _ = std::fs::remove_dir_all(&root);
}

fn wait(status: &BuildStatus, secs: u64) {
    let start = std::time::Instant::now();
    while status.busy.load(Ordering::SeqCst) {
        assert!(start.elapsed().as_secs() < secs, "build timed out");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn missing_toolchain_fails_visibly() {
    let has_wasm_target = std::process::Command::new("rustup")
        .args(["target", "list", "--installed"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains("wasm32-unknown-unknown"))
        .unwrap_or(true);
    if has_wasm_target {
        eprintln!("wasm32 is installed here; skipping the missing-target check");
        return;
    }
    let root = temp_root("tool");
    let mut s = ProjectSettings::default();
    s.build.target = BuildTarget::Web;
    let log = ConsoleLog::default();
    let status = BuildStatus::default();
    packaging::start_build(
        log.clone(),
        status.clone(),
        root.clone(),
        root.join("assets"),
        s,
        false,
    );
    wait(&status, 30);
    let job = status.job().unwrap();
    assert_eq!(job.stage, Stage::Failed);
    assert!(
        job.message
            .contains("rustup target add wasm32-unknown-unknown"),
        "{}",
        job.message
    );
    assert!(
        log.0
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.level == LogLevel::Error && l.message.contains("rustup"))
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn settings_windows_draw() {
    let mut p = project();
    let w = p.app.world_mut();
    let ctx = bevy_egui::egui::Context::default();
    for c in ps::Category::ALL {
        w.resource_mut::<ProjectSettingsUi>().category = c;
        let mut out = ctx.run_ui(bevy_egui::egui::RawInput::default(), |ui| {
            ps::project_settings_ui(w, ui);
        });
        out.textures_delta.clear();
    }
    let mut out = ctx.run_ui(bevy_egui::egui::RawInput::default(), |ui| {
        ps::build_settings_ui(w, ui)
    });
    out.textures_delta.clear();
    assert!(
        w.resource::<ProjectSettingsUi>().toolchain.is_some(),
        "toolchain checked"
    );
}

/// Builds the real player (Debug), packages it with a scene and runs it.
/// Slow: `cargo test -p becy_editor --test milestone_n -- --ignored`.
#[test]
#[ignore]
fn build_package_and_run_player() {
    let mut p = project();
    let w = p.app.world_mut();
    becy_editor::ops::spawn_preset_raw(w, becy_editor::ops::Preset::Cube, None);
    becy_editor::ops::save_scene(w);
    let mut s = w.resource::<ProjectSettings>().clone();
    s.project.name = "Becy N Test".into();
    s.build.profile = BuildProfile::Debug;
    s.build.output_dir = p.root.join("dist").display().to_string();
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let log = ConsoleLog::default();
    let status = BuildStatus::default();
    packaging::start_build(
        log.clone(),
        status.clone(),
        workspace,
        p.root.join("assets"),
        s,
        false,
    );
    wait(&status, 1800);
    let job = status.job().unwrap();
    assert_eq!(job.stage, Stage::Done, "{} {:?}", job.message, job.errors);
    assert!(job.crates_compiled > 0);
    let dir = job.output.unwrap();
    let settings = ProjectSettings::load(&p.root.join("assets")).unwrap_or_default();
    let mut settings = settings;
    settings.project.name = "Becy N Test".into();
    let exe = packaging::packaged_executable(&dir, &settings, BuildTarget::Host);
    let (_, res) = packaging::package_layout(&dir, &settings, BuildTarget::Host);
    assert!(
        exe.exists() && res.join("assets/project.ron").exists(),
        "{}",
        exe.display()
    );
    let out = std::process::Command::new(&exe)
        .current_dir(exe.parent().unwrap())
        .env("BECY_PLAYER_EXIT_AFTER", "20")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        stdout.contains("BECY_PLAYER_OK") && stdout.contains("Becy N Test"),
        "{stdout}"
    );
}
