//! Becy Editor — a visual editor built *on* Bevy's ECS, reflection and
//! scene serialization rather than beside them.
//!
//! The editor is a library so tests and other front-ends can build it:
//! [`EditorCorePlugin`] holds the window-independent core (state, history,
//! selection, tools), [`EditorPlugin`] adds the egui shell and viewport.

pub mod animation;
pub mod api;
pub mod assets;
pub mod audio_edit;
pub mod camera_preview;
pub mod commands;
pub mod create;
pub mod design;
pub mod dock;
pub mod feedback;
pub mod game_window;
pub mod guide;
pub mod history;
pub mod icons;
pub mod introspect;
pub mod keymap;
pub mod layout;
pub mod lighting;
#[cfg(target_os = "macos")]
pub mod mac_menu;
pub mod mcp;
pub mod multiscene;
pub mod native_menu;
pub mod nav_edit;
pub mod ops;
pub mod packaging;
pub mod path_edit;
pub mod physics;
pub mod plugin_installer;
pub mod plugins;
pub mod popout;
pub mod power;
pub mod prefabs;
pub mod profiler;
pub mod project_settings;
pub mod recovery;
pub mod runtime_host;
pub mod runtime_session;
pub mod rust;
pub mod scene_ops;
pub mod selection_outline;
pub mod session;
pub mod shader_graph_edit;
pub mod state;
pub mod testing;
pub mod theme;
pub mod toolchain;
pub mod tools;
pub mod ui;
pub mod ui_edit;
pub mod ux;
pub mod vfx_edit;
pub mod viewport;

use bevy::camera::{CameraOutputMode, visibility::RenderLayers};
use bevy::diagnostic::FrameTimeDiagnosticsPlugin;
use bevy::log::{BoxedLayer, LogPlugin, tracing_subscriber::Layer};
use bevy::prelude::*;
use bevy::render::render_resource::BlendState;
use bevy_egui::{EguiGlobalSettings, EguiPlugin, EguiPrimaryContextPass, PrimaryEguiContext};
use state::*;
use std::path::PathBuf;

/// Forwards `tracing` events (engine, game scripts, editor) into the Console panel.
pub struct ConsoleLayer(pub ConsoleLog);

#[derive(Default)]
struct MessageVisitor(String);

impl tracing::field::Visit for MessageVisitor {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.0 = format!("{value:?}");
        } else if self.0.is_empty() {
            self.0 = format!("{} = {value:?}", field.name());
        }
    }
}

impl<S: tracing::Subscriber> Layer<S> for ConsoleLayer {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: bevy::log::tracing_subscriber::layer::Context<'_, S>,
    ) {
        let meta = event.metadata();
        let level = match *meta.level() {
            tracing::Level::ERROR => LogLevel::Error,
            tracing::Level::WARN => LogLevel::Warn,
            tracing::Level::INFO => LogLevel::Info,
            tracing::Level::DEBUG => LogLevel::Debug,
            tracing::Level::TRACE => LogLevel::Trace,
        };
        let mut v = MessageVisitor::default();
        event.record(&mut v);
        let location = meta
            .file()
            .map(|f| (f.to_string(), meta.line().unwrap_or(0)));
        self.0.push_at(level, meta.target(), v.0, location);
    }
}

/// The editor's tracing layers: the console (log events) and the profiler
/// (system span timings).
pub fn console_layer(app: &mut App) -> Option<BoxedLayer> {
    let log = ConsoleLog::default();
    app.insert_resource(log.clone());
    let timings = profiler::SpanTimings::default();
    app.insert_resource(timings.clone());
    Some(Box::new(
        ConsoleLayer(log).and_then(profiler::ProfilerLayer(timings)),
    ))
}

/// Window-independent editor core: resources, history, selection, keymap.
/// Usable headless (see `tests/`).
pub struct EditorCorePlugin {
    pub project_root: PathBuf,
}

impl Plugin for EditorCorePlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(EditorDocument::new(self.project_root.clone()))
            .init_resource::<ConsoleLog>()
            .init_resource::<feedback::Feedback>()
            .init_resource::<ui::toasts::Toasts>()
            .init_resource::<Selection>()
            .init_resource::<history::EditorHistory>()
            .init_resource::<ComponentClipboard>()
            .init_resource::<ViewportRect>()
            .init_resource::<PanelVisibility>()
            .init_resource::<keymap::Keymap>()
            .init_resource::<prefabs::PrefabCache>()
            .init_resource::<scene_ops::PendingSceneAction>()
            .init_resource::<scene_ops::QuitRequested>()
            .add_plugins(multiscene::MultiScenePlugin)
            .init_resource::<create::CreateRegistry>()
            .init_resource::<ui::custom::InspectorRegistry>()
            .init_resource::<session::ReloadState>()
            .init_resource::<packaging::BuildStatus>()
            .add_systems(
                PreUpdate,
                runtime_session::route_game_input.before(becy_runtime::input::update_actions),
            )
            .init_resource::<ui::asset_browser::AssetBrowserUi>();
        physics::register_core(app);
        animation::register_core(app);
        app.init_resource::<shader_graph_edit::ShaderGraphEditor>();
        ui_edit::register_core(app);
        audio_edit::register_core(app);
        vfx_edit::register_core(app);
        nav_edit::register_core(app);
        profiler::register_core(app);
        introspect::register_core(app);
        project_settings::register_core(app);
        plugins::register_builtins(app);
        runtime_host::plugin(app);
        ux::register_core(app);
        mcp::register_core(app);
    }
}

/// The full interactive editor (requires `DefaultPlugins`).
pub struct EditorPlugin {
    pub project_root: PathBuf,
}

impl Plugin for EditorPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(EditorCorePlugin {
            project_root: self.project_root.clone(),
        })
        .add_plugins((EguiPlugin::default(), FrameTimeDiagnosticsPlugin::default()));
        // See the note at the top of egui.wesl.
        if let Some(mut shaders) = app
            .world_mut()
            .get_resource_mut::<Assets<bevy::shader::Shader>>()
        {
            let fixed = bevy::shader::Shader::from_wesl(
                include_str!("egui.wesl"),
                "becy_editor/src/egui.wesl",
            );
            let _ = shaders.insert(bevy_egui::render::EGUI_SHADER_HANDLE.id(), fixed);
        }
        app.add_plugins((
            viewport::ViewportPlugin,
            tools::ToolsPlugin,
            assets::EditorAssetsPlugin,
            prefabs::PrefabPlugin,
            rust::RustPlugin,
            lighting::LightingPlugin,
            camera_preview::CameraPreviewPlugin,
            physics::PhysicsEditorPlugin,
            animation::AnimationEditorPlugin,
            ui_edit::UiEditPlugin,
            audio_edit::AudioEditPlugin,
            vfx_edit::VfxEditPlugin,
            nav_edit::NavEditPlugin,
            profiler::ProfilerPlugin,
            popout::PopoutPlugin,
        ))
        .add_plugins((game_window::GameWindowPlugin, path_edit::PathEditPlugin))
        // Games may show what they build while you edit (becy_runtime::preview).
        .init_resource::<becy_runtime::preview::EditPreviewEnabled>()
        .init_resource::<toolchain::ToolInstalls>()
        .add_plugins(mac_integration())
        .add_plugins(selection_outline::SelectionOutlinePlugin)
        .add_systems(PostStartup, restore_session_on_start)
        .insert_resource(ClearColor(Color::srgb_u8(15, 17, 22)))
        .add_systems(
            Startup,
            (setup_egui_camera, load_startup_scene, recovery::start),
        )
        .add_systems(
            Update,
            (
                scene_ops::watch_close_requests,
                runtime_session::tick_session,
                recovery::tick,
            ),
        )
        .init_resource::<power::Occluded>()
        // The default reaction (quit), after saving unsaved work.
        .insert_resource(bevy::render::error_handler::RenderErrorHandler(
            recovery::on_render_error,
        ))
        .add_systems(EguiPrimaryContextPass, ui::editor_ui)
        .add_systems(
            Last,
            (
                power::track_occlusion,
                power::pace,
                power::limit,
                recovery::on_exit,
            )
                .chain(),
        );
    }
}

/// The macOS menu bar (a no-op plugin elsewhere).
fn mac_integration() -> impl Plugin {
    #[cfg(target_os = "macos")]
    return mac_menu::MacMenuPlugin;
    #[cfg(not(target_os = "macos"))]
    return |_: &mut App| {};
}

/// The editor's main window. On macOS (unless turned off in Preferences)
/// the content extends under a transparent title bar, so Becy's top bar
/// sits beside the window buttons like a native app's toolbar.
pub fn editor_window(project_root: &std::path::Path) -> Window {
    let unified = cfg!(target_os = "macos") && ux::peek_prefs(project_root).unified_titlebar;
    Window {
        title: "Becy Editor".into(),
        resolution: (1600, 960).into(),
        titlebar_transparent: unified,
        titlebar_show_title: !unified,
        fullsize_content_view: unified,
        ..default()
    }
}

/// Whether the top bar shares the title bar with the macOS window buttons.
pub fn unified_titlebar(world: &World) -> bool {
    world
        .try_query_filtered::<&Window, With<bevy::window::PrimaryWindow>>()
        .and_then(|mut q| {
            q.iter(world)
                .next()
                .map(|w| w.fullsize_content_view && w.titlebar_transparent)
        })
        .unwrap_or(false)
}

/// Default plugins configured for the editor window and project assets.
pub fn default_plugins(project_root: &std::path::Path) -> bevy::app::PluginGroupBuilder {
    DefaultPlugins
        .set(WindowPlugin {
            primary_window: Some(editor_window(project_root)),
            // The editor asks about unsaved changes before closing.
            close_when_requested: false,
            ..default()
        })
        .set(AssetPlugin {
            file_path: project_root.join("assets").display().to_string(),
            ..default()
        })
        .set(LogPlugin {
            custom_layer: console_layer,
            ..default()
        })
}

/// egui gets its own overlay camera so scene cameras can be resized to the
/// viewport rect (and swapped in Play mode) without affecting the UI.
fn setup_egui_camera(mut commands: Commands, mut settings: ResMut<EguiGlobalSettings>) {
    settings.auto_create_primary_context = false;
    commands.spawn((
        Name::new("Editor UI Camera"),
        runtime_session::EditorOwned,
        PrimaryEguiContext,
        Camera2d,
        RenderLayers::none(),
        Camera {
            order: 100,
            output_mode: CameraOutputMode::Write {
                // egui's output is premultiplied: plain alpha blending would apply it twice.
                blend_state: Some(BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                clear_color: ClearColorConfig::None,
            },
            clear_color: ClearColorConfig::Custom(Color::NONE),
            ..default()
        },
    ));
}

fn restore_session_on_start(world: &mut World) {
    if session::restore_requested() {
        if let Err(e) = session::restore_session(world) {
            world
                .resource::<ConsoleLog>()
                .error(format!("Could not restore the previous session: {e}"));
        }
    }
}

fn load_startup_scene(world: &mut World) {
    let path = world.resource::<EditorDocument>().scene_path.clone();
    if path.exists() {
        ops::open_scene(world, &path);
    } else {
        ops::populate_default_scene_raw(world);
        multiscene::reset_to_single(world, &path);
        world
            .resource::<ConsoleLog>()
            .info("New project: created a default scene. Save with ⌘S.");
    }
}
