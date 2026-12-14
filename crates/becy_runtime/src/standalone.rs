//! The game as a standalone Bevy app: the one entry point every out-of-editor
//! runtime uses.
//!
//! * the shipped game (`player`): `standalone::run(None, |app| app.add_plugins(GamePlugin))`
//! * the editor's own binary started as a runtime (`becy --becy-runtime <scene>`):
//!   Play in a game window, with no extra build, in its own process and World
//! * headless servers / automated checks (`BECY_HEADLESS=1`)
//!
//! Environment:
//! * `BECY_RUNTIME_CONTROL=stdio`: driven by a Becy host (commands on stdin,
//!   events on stdout); gameplay waits for `Start`.
//! * `BECY_HEADLESS=1`: no window, no renderer.
//! * `BECY_ASSETS_DIR`: the assets folder, when the scene file isn't inside it.
//! * `BECY_WINDOW_TITLE`: override the window title.
//! * `BECY_PLAYER_EXIT_AFTER=N`: run N frames, print `BECY_PLAYER_OK`, exit.
//!
//! Nothing here depends on the editor.

use crate::host;
use crate::prelude::*;
use crate::project::ProjectSettings;
use bevy::prelude::*;
use std::path::PathBuf;

/// Where a standalone runtime finds its scene and assets.
pub struct Launch {
    pub scene: PathBuf,
    pub assets_dir: PathBuf,
    pub settings: ProjectSettings,
}

/// Resolve scene + assets: `scene_arg`, else `startup_scene.txt` next to the
/// exe (written by the editor's build), else the project's startup scene.
pub fn resolve(scene_arg: Option<PathBuf>) -> Launch {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|p| p.to_path_buf()))
        .unwrap_or_default();
    // macOS bundles keep the game's files in Contents/Resources (next to MacOS/).
    let bundle_res = exe_dir
        .parent()
        .map(|c| c.join("Resources"))
        .filter(|r| r.join("assets").is_dir());
    let exe_dir = bundle_res.unwrap_or(exe_dir);
    // `cargo run -p player` in a project: the executable sits in target/, the
    // assets are in the working directory.
    let exe_dir = if exe_dir.join("assets").is_dir() {
        exe_dir
    } else {
        std::env::current_dir()
            .ok()
            .filter(|d| {
                d.join("assets")
                    .join(crate::project::PROJECT_FILE)
                    .is_file()
            })
            .unwrap_or(exe_dir)
    };
    let packaged_settings = ProjectSettings::load(&exe_dir.join("assets")).unwrap_or_default();
    let scene = scene_arg.unwrap_or_else(|| {
        let rel = std::fs::read_to_string(exe_dir.join("startup_scene.txt"))
            .unwrap_or_else(|_| packaged_settings.project.startup_scene.clone());
        exe_dir.join("assets").join(rel.trim())
    });
    // The assets root: BECY_ASSETS_DIR, else the nearest ancestor of the
    // scene named `assets` (works for `dist/` builds and `cargo run -p player -- assets/...`).
    let scene = std::fs::canonicalize(&scene).unwrap_or(scene);
    let assets_dir = std::env::var_os(host::ASSETS_DIR_ENV)
        .map(PathBuf::from)
        .filter(|d| d.is_dir())
        .or_else(|| {
            scene
                .ancestors()
                .find(|p| p.file_name().is_some_and(|n| n == "assets"))
                .map(|p| p.to_path_buf())
        })
        .unwrap_or_else(|| exe_dir.join("assets"));
    let settings = match ProjectSettings::load(&assets_dir) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("project settings: {e} (using defaults)");
            ProjectSettings::default()
        }
    };
    Launch {
        scene,
        assets_dir,
        settings,
    }
}

/// Build and run the game. `add_game` adds the game's plugins (the same ones
/// the editor registers as runtime plugins).
pub fn run(scene_arg: Option<PathBuf>, add_game: impl FnOnce(&mut App)) -> AppExit {
    let Launch {
        scene,
        assets_dir,
        settings,
    } = resolve(scene_arg);
    let exit_after = std::env::var("BECY_PLAYER_EXIT_AFTER")
        .ok()
        .and_then(|v| v.parse::<u32>().ok());
    let controlled = std::env::var(host::CONTROL_ENV).is_ok_and(|v| v == "stdio");
    let headless = std::env::var(host::HEADLESS_ENV).is_ok_and(|v| v == "1");
    let log = bevy::log::LogPlugin {
        filter: format!("{},wgpu=error,naga=warn", settings.plugins.game_log_level),
        ..default()
    };

    let mut app = App::new();
    if headless {
        host::headless_runtime_plugins(&mut app, &assets_dir);
        app.add_plugins(log);
    } else {
        let mut window = settings.window();
        if let Ok(title) = std::env::var("BECY_WINDOW_TITLE") {
            window.title = title;
        }
        app.add_plugins(
            DefaultPlugins
                .set(WindowPlugin {
                    primary_window: Some(window),
                    ..default()
                })
                .set(AssetPlugin {
                    file_path: assets_dir.display().to_string(),
                    ..default()
                })
                .set(log),
        );
    }
    // Inserted before RuntimePlugin so it doesn't fall back to defaults.
    app.insert_resource(settings)
        .insert_resource(crate::assets::load_manifest(&assets_dir))
        .add_plugins(RuntimePlugin);
    add_game(&mut app);
    app.add_plugins(host::RuntimeControlPlugin)
        .insert_resource(host::RuntimeBoot {
            scene: Some(scene),
            scene_text: None,
            assets_dir,
            autostart: !controlled,
        })
        .insert_resource(host::RuntimeReporting {
            performance_every: if controlled { 60 } else { 0 },
        })
        .add_systems(Startup, ambient_light.after(host::RuntimeBootSystems))
        .add_systems(Update, activate_camera);
    if controlled {
        app.insert_resource(host::RuntimeLink::stdio());
    }
    if let Some(frames) = exit_after {
        // Automated checks: run N frames, report, exit.
        app.add_systems(
            Last,
            move |mut n: Local<u32>,
                  mut exit: MessageWriter<AppExit>,
                  settings: Res<ProjectSettings>,
                  actions: Res<ActionState>,
                  windows: Query<&Window>| {
                *n += 1;
                if *n == frames {
                    let title = windows
                        .iter()
                        .next()
                        .map(|w| w.title.clone())
                        .unwrap_or_default();
                    println!(
                        "BECY_PLAYER_OK frames={frames} title={title:?} actions={} jump={}",
                        settings.input.actions.len(),
                        actions.pressed("Jump")
                    );
                    exit.write(AppExit::Success);
                }
            },
        );
    }
    app.run()
}

fn ambient_light(world: &mut World) {
    world.insert_resource(GlobalAmbientLight {
        brightness: 300.0,
        ..default()
    });
}

/// The camera spawned when a scene has none.
#[derive(Component)]
struct FallbackCamera;

/// Activate the highest-priority GameCamera; fall back to a default camera.
fn activate_camera(
    mut commands: Commands,
    authored: Query<&GameCamera>,
    mut cams: Query<(&GameCamera, &mut Camera)>,
    game_views: Query<(), With<crate::game_view::GameView>>,
    fallback: Query<Entity, With<FallbackCamera>>,
    mut spawned_fallback: Local<bool>,
) {
    // The game builds its own cameras: no fallback (and drop one spawned
    // before the game's cameras appeared).
    if !game_views.is_empty() {
        *spawned_fallback = true;
        for e in &fallback {
            commands.entity(e).despawn();
        }
        return;
    }
    let best = authored.iter().map(|g| g.priority).max();
    match best {
        Some(best) => {
            let mut done = false;
            for (g, mut c) in &mut cams {
                let active = g.priority == best && !done;
                done |= active;
                if c.is_active != active {
                    c.is_active = active;
                }
            }
        }
        None if !*spawned_fallback => {
            *spawned_fallback = true;
            commands.spawn((
                Camera3d::default(),
                FallbackCamera,
                Transform::from_xyz(0.0, 4.0, 10.0).looking_at(Vec3::ZERO, Vec3::Y),
            ));
        }
        None => {}
    }
}
