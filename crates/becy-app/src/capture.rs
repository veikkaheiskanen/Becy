//! `BECY_CAPTURE=<dir> cargo run -p becy-app -- <project>` draws the real editor
//! without opening a window: every bottom panel in the Dark and Light themes,
//! the floating surfaces (palette, drawers, toasts, Welcome) in both, and (when
//! there is one) the recovery question, as PNGs.
//!
//! winit isn't started, so there is no surface to draw to: while a frame is
//! extracted for rendering, everything aimed at the window goes to an image of
//! the window's size instead.

use becy_editor::recovery::Recovery;
use becy_editor::state::*;
use becy_editor::theme::ThemeKind;
use bevy::app::{AppExit, PluginGroupBuilder, ScheduleRunnerPlugin};
use bevy::camera::RenderTarget;
use bevy::prelude::*;
use bevy::render::render_resource::TextureFormat;
use bevy::render::view::screenshot::{Screenshot, save_to_disk};
use bevy::window::WindowRef;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const SIZE: UVec2 = UVec2::new(1600, 960);
/// Frames for a panel to settle (fades, thumbnails) before its picture.
const SETTLE: u32 = 30;

pub fn requested() -> Option<PathBuf> {
    std::env::var_os("BECY_CAPTURE").map(PathBuf::from)
}

pub fn plugins(p: PluginGroupBuilder) -> PluginGroupBuilder {
    // GPU timestamp diagnostics can lose the Metal device on some Apple
    // GPUs while a headless capture is running. They are not needed for the
    // pictures.
    p.disable::<bevy::winit::WinitPlugin>()
        .set(bevy::render::RenderPlugin {
            render_creation: bevy::render::settings::RenderCreation::Automatic(Box::new(
                bevy::render::settings::WgpuSettings {
                    disabled_features: Some(bevy::render::settings::WgpuFeatures::TIMESTAMP_QUERY),
                    ..default()
                },
            )),
            ..default()
        })
}

#[derive(Resource)]
struct Target(Handle<Image>);

/// Cameras whose window target is swapped during extraction.
#[derive(Component)]
struct Swapped;

#[derive(Resource)]
struct Capture {
    out: PathBuf,
    step: usize,
    frame: u32,
    started: Instant,
    pending: Option<PathBuf>,
}

pub fn add(app: &mut App, out: PathBuf) {
    let _ = std::fs::create_dir_all(&out);
    app.add_plugins(ScheduleRunnerPlugin::run_loop(Duration::from_millis(16)));
    let image = app
        .world_mut()
        .resource_mut::<Assets<Image>>()
        .add(Image::new_target_texture(
            SIZE.x,
            SIZE.y,
            TextureFormat::Rgba8UnormSrgb,
            None,
        ));
    app.insert_resource(Target(image))
        .insert_resource(Capture {
            out,
            step: 0,
            frame: 0,
            started: Instant::now(),
            pending: None,
        })
        .add_systems(First, to_window)
        .add_systems(Update, run)
        .add_systems(Last, to_image);
}

fn to_image(
    mut q: Query<(Entity, &mut RenderTarget)>,
    target: Res<Target>,
    mut commands: Commands,
) {
    for (e, mut t) in &mut q {
        if matches!(*t, RenderTarget::Window(WindowRef::Primary)) {
            *t.bypass_change_detection() = RenderTarget::Image(target.0.clone().into());
            commands.entity(e).insert(Swapped);
        }
    }
}

fn to_window(mut q: Query<(Entity, &mut RenderTarget), With<Swapped>>, mut commands: Commands) {
    for (e, mut t) in &mut q {
        *t.bypass_change_detection() = RenderTarget::Window(WindowRef::Primary);
        commands.entity(e).remove::<Swapped>();
    }
}

/// Floating surfaces pictured after the panels.
const OVERLAYS: [&str; 17] = [
    "palette",
    "palette_query",
    "palette_none",
    "drawers",
    "toasts",
    "welcome",
    "win_project",
    "win_input",
    "win_physics",
    "win_build",
    "win_plugins",
    "win_mcp",
    "win_workflows",
    "win_graph",
    "win_two",
    "dlg_unsaved",
    "dlg_script",
];

fn steps() -> Vec<(Option<ThemeKind>, Option<BottomTab>, Option<&'static str>)> {
    let mut v = vec![(None, None, None)];
    for theme in [ThemeKind::Dark, ThemeKind::Light] {
        v.extend(
            BottomTab::ALL
                .into_iter()
                .map(|t| (Some(theme), Some(t), None)),
        );
    }
    for theme in [ThemeKind::Dark, ThemeKind::Light] {
        v.extend(OVERLAYS.into_iter().map(|o| (Some(theme), None, Some(o))));
    }
    v
}

fn run(world: &mut World) {
    let mut c = world.remove_resource::<Capture>().unwrap();
    c.frame += 1;
    let steps = steps();
    if c.step == 0 && c.frame == 1 {
        if let Ok(mut w) = world
            .query_filtered::<&mut Window, With<bevy::window::PrimaryWindow>>()
            .single_mut(world)
        {
            w.resolution =
                bevy::window::WindowResolution::new(SIZE.x, SIZE.y).with_scale_factor_override(1.0);
        }
        // The menu row is drawn in the window, as on Windows and Linux.
        world.resource_mut::<becy_editor::ux::UxPrefs>().native_menu = false;
        // No OS window to talk to about text input.
        for mut e in world
            .query::<&mut bevy_egui::EguiContextSettings>()
            .iter_mut(world)
        {
            e.enable_ime = false;
        }
    }
    if let Some(p) = c.pending.clone() {
        if p.is_file() {
            println!("CAPTURE {}", p.display());
            c.pending = None;
            c.step += 1;
            c.frame = 0;
        } else if c.frame > 600 {
            println!("CAPTURE FAIL: no picture for {}", p.display());
            world.write_message(AppExit::error());
        }
    } else if c.step >= steps.len() {
        println!("CAPTURE done in {:.1} s", c.started.elapsed().as_secs_f32());
        world.write_message(AppExit::Success);
    } else {
        let (theme, tab, overlay) = steps[c.step];
        if c.frame == 2 {
            apply(world, theme, tab);
            show_overlay(world, overlay);
        }
        // The first picture waits for the project (scene, imports, world preview).
        let loading = c.step == 0 && c.started.elapsed() < Duration::from_secs(15);
        if c.frame > SETTLE && !loading {
            let recovery = world
                .get_resource::<Recovery>()
                .is_some_and(|r| r.offer.is_some());
            let name = match (theme, tab) {
                (Some(th), _) if overlay.is_some() => {
                    format!("{th:?}_{}", overlay.unwrap()).to_lowercase()
                }
                (Some(th), Some(t)) => format!("{th:?}_{}", t.name()).to_lowercase(),
                _ if recovery => "recovery".into(),
                _ => "welcome".into(),
            };
            let path = c.out.join(format!("{:02}_{name}.png", c.step));
            let _ = std::fs::remove_file(&path);
            let target = world.resource::<Target>().0.clone();
            world
                .spawn(Screenshot::image(target))
                .observe(save_to_disk(path.clone()));
            c.pending = Some(path);
            c.frame = 0;
        }
    }
    world.insert_resource(c);
}

fn show_overlay(world: &mut World, overlay: Option<&str>) {
    use becy_editor::commands::{CommandPopup, PopupMode, open_popup};
    use becy_editor::design::Tone;
    use becy_editor::ui::toasts::{self, ToastAction};
    world.resource_mut::<CommandPopup>().open = false;
    let mut u = world.resource_mut::<becy_editor::ux::UxUi>();
    u.preferences_open = overlay == Some("drawers");
    u.shortcuts_open = overlay == Some("drawers");
    world
        .resource_mut::<becy_editor::guide::GuideState>()
        .welcome_open = overlay == Some("welcome");
    world.resource_mut::<toasts::Toasts>().list.clear();
    {
        use becy_editor::project_settings::{Category, ProjectSettingsUi};
        let mut p = world.resource_mut::<ProjectSettingsUi>();
        p.open = matches!(
            overlay,
            Some("win_project" | "win_input" | "win_physics" | "win_two")
        );
        p.build_open = matches!(overlay, Some("win_build" | "win_two"));
        p.category = match overlay {
            Some("win_input") => Category::Input,
            Some("win_physics") => Category::Physics,
            _ => Category::Project,
        };
    }
    world
        .resource_mut::<becy_editor::plugins::PluginRegistry>()
        .window_open = overlay == Some("win_plugins");
    world.resource_mut::<becy_editor::mcp::McpState>().ui_open = overlay == Some("win_mcp");
    world
        .resource_mut::<becy_editor::guide::GuideState>()
        .workflows_open = overlay == Some("win_workflows");
    {
        let mut g = world.resource_mut::<becy_editor::shader_graph_edit::ShaderGraphEditor>();
        g.asset = (overlay == Some("win_graph")).then(becy_runtime::AssetUuid::new_v4);
    }
    world
        .resource_mut::<becy_editor::scene_ops::PendingSceneAction>()
        .0 = (overlay == Some("dlg_unsaved")).then_some(becy_editor::scene_ops::SceneAction::New);
    world.init_resource::<becy_editor::ui::problems::NewScriptDialog>();
    world
        .resource_mut::<becy_editor::ui::problems::NewScriptDialog>()
        .open = overlay == Some("dlg_script");
    match overlay {
        Some("palette") => open_popup(world, PopupMode::Commands),
        Some("palette_query") | Some("palette_none") => {
            open_popup(world, PopupMode::Everything);
            world.resource_mut::<CommandPopup>().query = if overlay == Some("palette_none") {
                "zzqqx"
            } else {
                "light"
            }
            .into();
        }
        Some("toasts") => {
            toasts::push(
                world,
                Tone::Success,
                becy_editor::icons::CHECK_CIRCLE,
                "cargo check finished",
                None,
            );
            toasts::push(
                world,
                Tone::Neutral,
                becy_editor::icons::TRASH,
                "Deleted 3 objects",
                None,
            );
            toasts::push(
                world,
                Tone::Error,
                becy_editor::icons::X_CIRCLE,
                "cargo check found 2 errors",
                Some(ToastAction::Problems),
            );
        }
        _ => {}
    }
}

fn apply(world: &mut World, theme: Option<ThemeKind>, tab: Option<BottomTab>) {
    if let Some(th) = theme {
        // Step aside for the pictures, leaving the recovery copy as it is.
        world.remove_resource::<Recovery>();
        world
            .resource_mut::<becy_editor::guide::GuideState>()
            .welcome_open = false;
        world.resource_mut::<becy_editor::ux::UxPrefs>().theme.kind = th;
    }
    if let Some(t) = tab {
        world.resource_mut::<PanelVisibility>().bottom_tab = t;
        // Something selected, so the Inspector shows its widgets.
        let first = world
            .query_filtered::<&becy_runtime::EditorId, With<becy_runtime::path::PathShape>>()
            .iter(world)
            .next()
            .copied();
        if let Some(id) = first {
            world.resource_mut::<Selection>().set(id);
        }
    }
}
