//! Play in a game window: with **🗗 Window** on, Play opens a separate OS
//! window made from Project Settings › Rendering (resolution, window mode,
//! vsync, resizable) and the game camera renders there, exactly as the
//! shipped game would. Changing those settings during Play updates the
//! window live. The editor viewport keeps showing the scene (the editor
//! camera), so you can watch and inspect while the game runs. Closing the
//! game window stops Play.

use crate::state::*;
use becy_runtime::prelude::*;
use becy_runtime::project::ProjectSettings;
use bevy::camera::RenderTarget;
use bevy::prelude::*;
use bevy::window::{WindowCloseRequested, WindowRef};

#[derive(Resource, Default, Debug)]
pub struct GameWindow {
    /// Play in a separate window (toolbar toggle).
    pub enabled: bool,
    /// The open game window.
    pub window: Option<Entity>,
}

/// Marks the game window.
#[derive(Component)]
pub struct GameWindowMarker;

/// The window for the current settings (title marks it as the editor's Play window).
pub fn game_window_for(settings: &ProjectSettings) -> Window {
    let mut w = settings.window();
    w.title = format!(
        "{} — Play",
        if settings.project.name.is_empty() {
            "Game"
        } else {
            &settings.project.name
        }
    );
    w
}

fn playing_in_game(world: &World) -> bool {
    let state = *world.resource::<State<PlayState>>().get();
    state != PlayState::Edit
        && world
            .resource::<crate::runtime_host::RuntimeManager>()
            .shows_game_camera(world.resource::<EditorDocument>().use_game_camera)
}

/// Open / close the window and point the active game camera at it.
pub fn sync_game_window(world: &mut World) {
    let want = world.resource::<GameWindow>().enabled && playing_in_game(world);
    let settings = world
        .get_resource::<ProjectSettings>()
        .cloned()
        .unwrap_or_default();
    let current = world
        .resource::<GameWindow>()
        .window
        .filter(|w| world.get_entity(*w).is_ok());
    let window = match (want, current) {
        (true, None) => {
            let w = world
                .spawn((
                    game_window_for(&settings),
                    GameWindowMarker,
                    Name::new("Game Window"),
                ))
                .id();
            world.resource_mut::<GameWindow>().window = Some(w);
            Some(w)
        }
        (true, Some(w)) => {
            // Live settings.
            if world.is_resource_changed::<ProjectSettings>() {
                let next = game_window_for(&settings);
                if let Some(mut win) = world.get_mut::<Window>(w) {
                    if win.resolution.physical_size() != next.resolution.physical_size()
                        && win.mode == bevy::window::WindowMode::Windowed
                    {
                        win.resolution = next.resolution.clone();
                    }
                    win.mode = next.mode;
                    win.present_mode = next.present_mode;
                    win.resizable = next.resizable;
                    win.title = next.title;
                }
            }
            Some(w)
        }
        (false, Some(w)) => {
            world.despawn(w);
            world.resource_mut::<GameWindow>().window = None;
            None
        }
        (false, None) => None,
    };
    // Game cameras: the active one renders into the game window; the others
    // (and all of them when not in a window) target the primary window.
    let mut q =
        world.query_filtered::<(Entity, &Camera, Option<&RenderTarget>), With<GameCamera>>();
    // (Key of a target: None = primary window, Some(entity) = another window.)
    let key = |t: Option<&RenderTarget>| match t {
        Some(RenderTarget::Window(WindowRef::Entity(e))) => Some(*e),
        _ => None,
    };
    let cams: Vec<(Entity, bool, Option<Entity>)> = q
        .iter(world)
        .map(|(e, c, t)| (e, c.is_active, key(t)))
        .collect();
    // A camera retargeted before its new window exists can miss the window's
    // creation: re-check its target until the sizes agree.
    if let Some(w) = window {
        let size = world
            .get::<Window>(w)
            .map(|w| UVec2::new(w.physical_width(), w.physical_height()));
        let mut q2 = world.query_filtered::<(&Camera, &mut Projection), With<GameCamera>>();
        for (cam, mut proj) in q2.iter_mut(world) {
            if cam.is_active
                && size.is_some_and(|s| s.x > 0 && cam.physical_target_size() != Some(s))
            {
                proj.set_changed();
            }
        }
    }
    for (e, active, target) in cams {
        let next = match window {
            Some(w) if active => RenderTarget::Window(WindowRef::Entity(w)),
            _ => RenderTarget::Window(WindowRef::Primary),
        };
        if target != key(Some(&next)) {
            world.entity_mut(e).insert(next.clone());
            if let Some(mut cam) = world.get_mut::<Camera>(e) {
                if matches!(next, RenderTarget::Window(WindowRef::Entity(_))) {
                    cam.viewport = None; // the whole game window
                }
            }
        }
    }
}

/// Closing the game window stops Play.
pub fn close_stops_play(
    mut reader: MessageReader<WindowCloseRequested>,
    gw: Res<GameWindow>,
    mut commands: Commands,
) {
    let Some(w) = gw.window else {
        reader.clear();
        return;
    };
    if reader.read().any(|m| m.window == w) {
        commands.queue(move |world: &mut World| {
            world.resource_mut::<GameWindow>().window = None;
            if world.get_entity(w).is_ok() {
                world.despawn(w);
            }
            crate::ops::stop(world);
        });
    }
}

pub struct GameWindowPlugin;

impl Plugin for GameWindowPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<GameWindow>()
            .add_message::<WindowCloseRequested>()
            .add_systems(
                PostUpdate,
                (close_stops_play, sync_game_window)
                    .chain()
                    .before(bevy::camera::CameraUpdateSystems),
            );
    }
}
