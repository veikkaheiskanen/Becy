//! Editor plugins: the registry behind [`crate::api::EditorPlugin`].
//!
//! A plugin is a Rust value implementing `EditorPlugin`, added with
//! `app.add_editor_plugin(MyPlugin)`. Its `build` receives an
//! [`EditorApp`] and registers contributions: components, systems,
//! inspectors, windows, tools, importers, menu items, gizmos, Create
//! entries and build steps. Each one is recorded against the plugin, so the
//! Plugins window can show what every plugin adds, and its errors.
//!
//! Plugins are compiled into the project's editor binary (a Cargo
//! dependency of `game_editor` or the `becy` binary): Rust has no stable ABI
//! for loading editor code at runtime. Enabling or disabling one takes
//! effect on restart (Plugins window ▸ Restart), which keeps the ECS free of
//! half-removed systems.
//!
//! Errors are contained:
//! * a panic in `build` marks the plugin Failed (what it registered before
//!   the panic stays);
//! * a panic in a window, menu action or build step is caught, logged, and
//!   that contribution is switched off.

use crate::api::{BuildContext, BuildStage, EDITOR_API_VERSION, PluginInfo};
use crate::state::*;
use bevy::ecs::schedule::IntoScheduleConfigs;
use bevy::ecs::schedule::ScheduleLabel;
use bevy::ecs::system::ScheduleSystem;
use bevy::prelude::*;
use bevy::reflect::{FromReflect, GetTypeRegistration};
use bevy_egui::egui::{self, RichText, Ui};
use std::panic::AssertUnwindSafe;
use std::sync::Arc;

/// What a plugin added.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ContributionKind {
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
    Command,
    /// Code built into isolated game runtimes (`runtime_plugin`).
    RuntimePlugin,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PluginState {
    Active,
    /// Switched off in Project Settings ▸ Plugins (not built).
    Disabled,
    /// Refused or crashed; the message says why.
    Failed(String),
}

#[derive(Clone, Debug)]
pub struct PluginRecord {
    pub info: PluginInfo,
    pub state: PluginState,
    /// Part of the editor itself (can't be switched off).
    pub builtin: bool,
    pub contributions: Vec<(ContributionKind, String)>,
    /// Runtime errors of its contributions (panics caught in windows, menus, steps).
    pub errors: Vec<String>,
}

pub type WindowFn = Arc<dyn Fn(&mut World, &mut Ui) + Send + Sync>;
pub type MenuFn = Arc<dyn Fn(&mut World) + Send + Sync>;
pub type EnabledFn = Arc<dyn Fn(&World) -> bool + Send + Sync>;
pub type BuildStepFn = Arc<dyn Fn(&BuildContext) -> Result<(), String> + Send + Sync>;

#[derive(Clone)]
pub struct PluginWindow {
    pub owner: &'static str,
    pub id: String,
    pub title: String,
    pub open: bool,
    pub draw: WindowFn,
    /// Set when it panicked; the window is then no longer drawn.
    pub failed: bool,
}

#[derive(Clone)]
pub struct PluginMenuItem {
    pub owner: &'static str,
    /// "Tools/Game/Refill Health": first segment is the menu bar entry.
    pub path: String,
    pub action: MenuFn,
    pub enabled: Option<EnabledFn>,
    pub failed: bool,
}

#[derive(Clone)]
pub struct BuildStep {
    pub owner: &'static str,
    pub name: String,
    pub stage: BuildStage,
    pub run: BuildStepFn,
}

/// Every plugin and its contributions.
#[derive(Resource, Default, Clone)]
pub struct PluginRegistry {
    pub plugins: Vec<PluginRecord>,
    pub windows: Vec<PluginWindow>,
    pub menus: Vec<PluginMenuItem>,
    pub build_steps: Vec<BuildStep>,
    /// Plugins whose enabled state changed since startup (restart needed).
    pub restart_needed: bool,
    pub window_open: bool,
}

impl PluginRegistry {
    pub fn get(&self, id: &str) -> Option<&PluginRecord> {
        self.plugins.iter().find(|p| p.info.id == id)
    }
    fn get_mut(&mut self, id: &str) -> Option<&mut PluginRecord> {
        self.plugins.iter_mut().find(|p| p.info.id == id)
    }
    pub fn is_active(&self, id: &str) -> bool {
        self.get(id).is_some_and(|p| p.state == PluginState::Active)
    }
    /// Build steps of active plugins for a stage.
    pub fn steps(&self, stage: BuildStage) -> Vec<BuildStep> {
        self.build_steps
            .iter()
            .filter(|s| s.stage == stage && self.is_active(s.owner))
            .cloned()
            .collect()
    }
    fn record(&mut self, owner: &str, kind: ContributionKind, what: impl Into<String>) {
        if let Some(p) = self.get_mut(owner) {
            p.contributions.push((kind, what.into()));
        }
    }
    pub fn report_error(&mut self, owner: &str, error: String) {
        if let Some(p) = self.get_mut(owner) {
            p.errors.push(error);
        }
    }
}

// ================================================================ EditorApp

/// What a plugin's `build` receives: the registration surface of the editor.
/// Everything a plugin adds goes through here, so it is attributed to it.
pub struct EditorApp<'a> {
    app: &'a mut App,
    owner: &'static str,
}

impl<'a> EditorApp<'a> {
    fn registry(&mut self) -> Mut<'_, PluginRegistry> {
        self.app.world_mut().resource_mut::<PluginRegistry>()
    }
    fn note(&mut self, kind: ContributionKind, what: impl Into<String>) {
        let owner = self.owner;
        self.registry().record(owner, kind, what);
    }
    /// The plugin's id.
    pub fn id(&self) -> &'static str {
        self.owner
    }
    /// The project's settings (read-only during build).
    pub fn settings(&self) -> Option<&becy_runtime::project::ProjectSettings> {
        self.app.world().get_resource()
    }

    // ---------------------------------------------------------- data & logic

    /// A reflected component type: listed under Add Component, inspected,
    /// saved in scenes. Game components must also be registered by the
    /// game's runtime plugin, or the shipped player can't load the scenes.
    pub fn register_component<T: Component + GetTypeRegistration>(&mut self) -> &mut Self {
        self.app.register_type::<T>();
        self.note(ContributionKind::Component, short_type_name::<T>());
        self
    }
    /// A reflected resource, initialized if missing.
    pub fn init_resource<R: Resource + FromWorld + GetTypeRegistration>(&mut self) -> &mut Self {
        self.app.register_type::<R>().init_resource::<R>();
        self.note(ContributionKind::Resource, short_type_name::<R>());
        self
    }
    /// Systems in any schedule (editor tooling runs in Edit and Play).
    pub fn add_systems<M>(
        &mut self,
        schedule: impl ScheduleLabel,
        systems: impl IntoScheduleConfigs<ScheduleSystem, M>,
    ) -> &mut Self {
        let label = format!("{:?}", schedule);
        self.app.add_systems(schedule, systems);
        self.note(ContributionKind::System, label);
        self
    }
    /// Gameplay systems: `Update`, only while the game runs (Play / Simulate,
    /// and in the player).
    pub fn add_game_systems<M>(
        &mut self,
        systems: impl IntoScheduleConfigs<ScheduleSystem, M>,
    ) -> &mut Self {
        self.app
            .add_systems(Update, systems.in_set(becy_runtime::GameplaySet));
        self.note(ContributionKind::System, "Update (gameplay)");
        self
    }

    // ---------------------------------------------------------- editor UI

    /// Custom Inspector UI for a type (component, resource or field type).
    pub fn inspector<T: Reflect + FromReflect>(
        &mut self,
        f: impl Fn(&mut Ui, &mut T, &crate::ui::reflect_ui::ReflectCx, egui::Id) -> bool
        + Send
        + Sync
        + 'static,
    ) -> &mut Self {
        self.app
            .init_resource::<crate::ui::custom::InspectorRegistry>();
        self.app
            .world_mut()
            .resource_mut::<crate::ui::custom::InspectorRegistry>()
            .register::<T>(f);
        self.note(ContributionKind::Inspector, short_type_name::<T>());
        self
    }
    /// A floating window, listed in the Window menu. `id` must be unique.
    pub fn window(
        &mut self,
        id: &str,
        title: &str,
        draw: impl Fn(&mut World, &mut Ui) + Send + Sync + 'static,
    ) -> &mut Self {
        let owner = self.owner;
        let w = PluginWindow {
            owner,
            id: id.into(),
            title: title.into(),
            open: false,
            draw: Arc::new(draw),
            failed: false,
        };
        let mut reg = self.registry();
        if reg.windows.iter().any(|x| x.id == id) {
            reg.report_error(owner, format!("Window id '{id}' is already taken"));
            return self;
        }
        reg.windows.push(w);
        self.note(ContributionKind::Window, title);
        self
    }
    /// A viewport tool (toolbar button).
    pub fn tool(&mut self, tool: impl crate::tools::EditorTool) -> &mut Self {
        let id = tool.id();
        self.app.init_resource::<crate::tools::ToolRegistry>();
        self.app
            .world_mut()
            .resource_mut::<crate::tools::ToolRegistry>()
            .register(tool);
        self.note(ContributionKind::Tool, id);
        self
    }
    /// An asset importer for new file types.
    pub fn importer(&mut self, importer: impl crate::assets::AssetImporter) -> &mut Self {
        let what = format!(
            "{} (.{})",
            importer.name(),
            importer.extensions().join(", .")
        );
        self.app.init_resource::<crate::assets::ImporterRegistry>();
        self.app
            .world_mut()
            .resource_mut::<crate::assets::ImporterRegistry>()
            .register(importer);
        self.note(ContributionKind::Importer, what);
        self
    }
    /// A menu item: `path` is "Menu/Submenu/Item". The first segment can be an
    /// existing menu (File, Edit, GameObject, Project, Rust, Window) or a new one.
    pub fn menu_item(
        &mut self,
        path: &str,
        action: impl Fn(&mut World) + Send + Sync + 'static,
    ) -> &mut Self {
        self.menu_item_when(path, |_| true, action)
    }
    /// A menu item that is greyed out unless `enabled` returns true.
    pub fn menu_item_when(
        &mut self,
        path: &str,
        enabled: impl Fn(&World) -> bool + Send + Sync + 'static,
        action: impl Fn(&mut World) + Send + Sync + 'static,
    ) -> &mut Self {
        let owner = self.owner;
        if path.split('/').filter(|s| !s.is_empty()).count() < 2 {
            self.registry().report_error(
                owner,
                format!("Menu path '{path}' needs a menu and an item (\"Menu/Item\")"),
            );
            return self;
        }
        self.registry().menus.push(PluginMenuItem {
            owner,
            path: path.into(),
            action: Arc::new(action),
            enabled: Some(Arc::new(enabled)),
            failed: false,
        });
        self.note(ContributionKind::Menu, path);
        self
    }
    /// Viewport gizmos for every entity with `T` (Edit and Play, in the Scene
    /// view): `draw(gizmos, transform, component, selected)`.
    pub fn gizmo<T: Component>(
        &mut self,
        draw: impl Fn(&mut Gizmos, &GlobalTransform, &T, bool) + Send + Sync + 'static,
    ) -> &mut Self {
        let owner = self.owner;
        let system =
            move |mut gizmos: Gizmos,
                  q: Query<(&GlobalTransform, &T, Option<&becy_runtime::EditorId>)>,
                  selection: Option<Res<Selection>>,
                  cams: Query<&Camera, With<crate::viewport::EditorCamera>>| {
                if !cams.iter().any(|c| c.is_active) {
                    return;
                }
                for (gt, c, id) in &q {
                    let selected = id
                        .zip(selection.as_deref())
                        .is_some_and(|(id, s)| s.contains(*id));
                    draw(&mut gizmos, gt, c, selected);
                }
            };
        self.app.add_systems(
            Update,
            system
                .run_if(resource_exists::<GizmoConfigStore>)
                .run_if(move |reg: Res<PluginRegistry>| reg.is_active(owner)),
        );
        self.note(ContributionKind::Gizmo, short_type_name::<T>());
        self
    }
    /// An entry in the Create menus ("Gameplay/Enemy").
    pub fn create_entry(
        &mut self,
        path: &str,
        tooltip: &str,
        build: impl Fn(&mut World, Option<Entity>) -> Entity + Send + Sync + 'static,
    ) -> &mut Self {
        self.app.init_resource::<crate::create::CreateRegistry>();
        self.app
            .world_mut()
            .resource_mut::<crate::create::CreateRegistry>()
            .add(path, tooltip, Arc::new(build));
        self.note(ContributionKind::CreateEntry, path);
        self
    }
    /// A step of the build pipeline (runs on the build thread).
    pub fn build_step(
        &mut self,
        name: &str,
        stage: BuildStage,
        run: impl Fn(&BuildContext) -> Result<(), String> + Send + Sync + 'static,
    ) -> &mut Self {
        let owner = self.owner;
        self.registry().build_steps.push(BuildStep {
            owner,
            name: name.into(),
            stage,
            run: Arc::new(run),
        });
        self.note(ContributionKind::BuildStep, format!("{name} ({stage:?})"));
        self
    }
    /// A command for the command palette and Search Everything.
    pub fn command(
        &mut self,
        id: &str,
        label: &str,
        run: impl Fn(&mut World) + Send + Sync + 'static,
    ) -> &mut Self {
        let owner = self.owner;
        self.app.init_resource::<crate::commands::CommandRegistry>();
        self.app
            .world_mut()
            .resource_mut::<crate::commands::CommandRegistry>()
            .commands
            .push((owner, id.to_string(), label.to_string(), Arc::new(run)));
        self.note(ContributionKind::Command, label);
        self
    }
    /// The plugin's *runtime half*: game code that every runtime needs. It is
    /// applied to this (editor) app now, so embedded Play sees it, and to every
    /// isolated runtime (own World / thread) the editor creates later.
    /// Shipped games add the same code to their own `App`.
    pub fn runtime_plugin(
        &mut self,
        name: &str,
        build: impl Fn(&mut App) + Send + Sync + 'static,
    ) -> &mut Self {
        build(self.app);
        let owner = self.owner;
        self.app
            .world_mut()
            .get_resource_or_insert_with(crate::runtime_host::RuntimeAppFactory::default)
            .add(owner, build);
        self.note(ContributionKind::RuntimePlugin, name);
        self
    }
    /// Escape hatch: the Bevy `App`. What's added here is still attributed:
    /// the registry diffs types, resources and systems around `build`.
    pub fn app(&mut self) -> &mut App {
        self.app
    }
}

fn short_type_name<T: ?Sized>() -> String {
    crate::introspect::short(std::any::type_name::<T>())
}

pub(crate) fn panic_message(e: &(dyn std::any::Any + Send)) -> String {
    e.downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| e.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "panic".into())
}

/// Add a plugin (see [`crate::api::EditorPluginAppExt`]).
pub fn add_plugin(app: &mut App, plugin: &dyn crate::api::EditorPlugin) {
    app.init_resource::<PluginRegistry>();
    let info = plugin.info();
    let log = app
        .world()
        .get_resource::<ConsoleLog>()
        .cloned()
        .unwrap_or_default();
    let settings = app
        .world()
        .get_resource::<becy_runtime::project::ProjectSettings>()
        .map(|s| s.plugins.clone())
        .unwrap_or_default();
    let reg = app.world().resource::<PluginRegistry>();
    let state = if reg.get(info.id).is_some() {
        PluginState::Failed(format!("Another plugin already uses the id '{}'", info.id))
    } else if info.requires_api > EDITOR_API_VERSION {
        PluginState::Failed(format!(
            "Needs editor API v{} (this editor has v{EDITOR_API_VERSION})",
            info.requires_api
        ))
    } else if let Some(missing) = info.dependencies.iter().find(|d| !reg.is_active(d)) {
        PluginState::Failed(format!(
            "Depends on '{missing}', which isn't loaded (add it before this plugin)"
        ))
    } else if !settings.editor_extensions || settings.disabled.iter().any(|d| d == info.id) {
        PluginState::Disabled
    } else {
        PluginState::Active
    };
    let duplicate = reg.get(info.id).is_some();
    let record = PluginRecord {
        info: info.clone(),
        state: state.clone(),
        builtin: false,
        contributions: Vec::new(),
        errors: Vec::new(),
    };
    if duplicate {
        log.error(format!(
            "Plugin '{}': {}",
            info.name,
            match &state {
                PluginState::Failed(e) => e.as_str(),
                _ => "",
            }
        ));
        return;
    }
    app.world_mut()
        .resource_mut::<PluginRegistry>()
        .plugins
        .push(record);
    match state {
        PluginState::Active => {
            let before = AppSnapshot::take(app);
            let mut editor = EditorApp {
                app,
                owner: info.id,
            };
            let built = std::panic::catch_unwind(AssertUnwindSafe(|| plugin.build(&mut editor)));
            attribute_escape_hatch(app, info.id, &before);
            if let Err(e) = built {
                let msg = format!("build panicked: {}", panic_message(e.as_ref()));
                log.error(format!("Plugin '{}' {msg}", info.name));
                if let Some(p) = app
                    .world_mut()
                    .resource_mut::<PluginRegistry>()
                    .get_mut(info.id)
                {
                    p.state = PluginState::Failed(msg);
                }
            } else {
                log.info(format!("Plugin '{}' {} loaded", info.name, info.version));
            }
        }
        PluginState::Disabled => log.info(format!("Plugin '{}' is disabled", info.name)),
        PluginState::Failed(e) => log.error(format!("Plugin '{}' not loaded: {e}", info.name)),
    }
}

/// Record the editor's own modules as built-in plugins (for the Plugins window).
pub(crate) fn register_builtins(app: &mut App) {
    app.init_resource::<PluginRegistry>();
    let builtins: [(&'static str, &'static str, &'static str); 10] = [
        (
            "becy.core",
            "Editor Core",
            "Scenes, hierarchy, inspector, undo/redo, tools, gizmos, prefabs",
        ),
        (
            "becy.assets",
            "Asset Database",
            "Import, UUIDs, watcher, previews",
        ),
        (
            "becy.physics",
            "Physics",
            "Avian 3D authoring, debug view, collider fitting",
        ),
        (
            "becy.animation",
            "Animation",
            "Clips, timeline, state machines",
        ),
        ("becy.ui", "UI Authoring", "Canvases, widgets, anchors"),
        ("becy.audio", "Audio", "Sources, listener, mixer"),
        ("becy.vfx", "Particles", "CPU particle systems"),
        (
            "becy.navigation",
            "Navigation & AI",
            "Nav mesh bake, agents, AI controller",
        ),
        (
            "becy.profiler",
            "Debugging & Profiling",
            "Console, profiler, debuggers",
        ),
        (
            "becy.build",
            "Build & Settings",
            "Project settings, input actions, build pipeline",
        ),
    ];
    let mut reg = app.world_mut().resource_mut::<PluginRegistry>();
    for (id, name, description) in builtins {
        if reg.get(id).is_none() {
            let info = PluginInfo::new(id, name)
                .version(env!("CARGO_PKG_VERSION"))
                .author("Becy")
                .description(description);
            reg.plugins.push(PluginRecord {
                info,
                state: PluginState::Active,
                builtin: true,
                contributions: Vec::new(),
                errors: Vec::new(),
            });
        }
    }
}

// ================================================================ UI integration

/// Draw open plugin windows (panics are caught and switch the window off).
pub fn draw_windows(world: &mut World, ctx: &egui::Context) {
    let Some(reg) = world.get_resource::<PluginRegistry>() else {
        return;
    };
    let windows: Vec<(usize, PluginWindow)> = reg
        .windows
        .iter()
        .cloned()
        .enumerate()
        .filter(|(_, w)| w.open && !w.failed && reg.is_active(w.owner))
        .collect();
    if reg.window_open {
        plugins_window(world, ctx);
    }
    for (i, w) in windows {
        let mut open = true;
        let mut failure = None;
        crate::ui::window::MacWindow::new(("plugin_window", &w.id), &w.title)
            .size(380.0, 320.0)
            .scroll()
            .show(ctx, &mut open, |ui| {
                if let Err(e) = std::panic::catch_unwind(AssertUnwindSafe(|| (w.draw)(world, ui))) {
                    failure = Some(panic_message(e.as_ref()));
                }
            });
        let mut reg = world.resource_mut::<PluginRegistry>();
        reg.windows[i].open = open;
        if let Some(msg) = failure {
            reg.windows[i].failed = true;
            let err = format!("Window '{}' panicked: {msg}", w.title);
            reg.report_error(w.owner, err.clone());
            world
                .resource::<ConsoleLog>()
                .error(format!("Plugin {}: {err}", w.owner));
        }
    }
}

/// Run a plugin menu action now (panics caught).
pub fn run_menu_item(world: &mut World, index: usize) {
    let Some(item) = world.resource::<PluginRegistry>().menus.get(index).cloned() else {
        return;
    };
    if let Err(e) = std::panic::catch_unwind(AssertUnwindSafe(|| (item.action)(world))) {
        let err = format!(
            "Menu '{}' panicked: {}",
            item.path,
            panic_message(e.as_ref())
        );
        let mut reg = world.resource_mut::<PluginRegistry>();
        reg.menus[index].failed = true;
        reg.report_error(item.owner, err.clone());
        world
            .resource::<ConsoleLog>()
            .error(format!("Plugin {}: {err}", item.owner));
    }
}

/// Run a plugin menu item by its path (command palette, tests).
pub fn run_menu_path(world: &mut World, path: &str) -> bool {
    let i = world
        .resource::<PluginRegistry>()
        .menus
        .iter()
        .position(|m| m.path == path);
    match i {
        Some(i) => {
            run_menu_item(world, i);
            true
        }
        None => false,
    }
}

/// Top-level menus plugins add beyond the built-in ones.
pub fn extra_menus(world: &World) -> Vec<String> {
    const BUILTIN: [&str; 6] = ["File", "Edit", "GameObject", "Project", "Rust", "Window"];
    let Some(reg) = world.get_resource::<PluginRegistry>() else {
        return Vec::new();
    };
    let mut tops: Vec<String> = Vec::new();
    for m in reg.menus.iter().filter(|m| reg.is_active(m.owner)) {
        let top = m.path.split('/').next().unwrap_or("").to_string();
        if !BUILTIN.contains(&top.as_str()) && !tops.contains(&top) {
            tops.push(top);
        }
    }
    tops
}

/// Plugin items under `menu` (a top-level menu): appended to built-in menus,
/// or the whole content of a plugin-added one.
pub fn menu_items(world: &mut World, ui: &mut Ui, menu: &str) {
    let Some(reg) = world.get_resource::<PluginRegistry>() else {
        return;
    };
    let items: Vec<(usize, Vec<String>, bool)> = reg
        .menus
        .iter()
        .enumerate()
        .filter(|(_, m)| reg.is_active(m.owner) && m.path.split('/').next() == Some(menu))
        .map(|(i, m)| {
            (
                i,
                m.path
                    .split('/')
                    .skip(1)
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .collect(),
                m.failed || !m.enabled.as_ref().is_none_or(|f| f(world)),
            )
        })
        .collect();
    if items.is_empty() {
        return;
    }
    let builtin = !extra_menus(world).iter().any(|m| m == menu);
    if builtin {
        ui.separator();
    }
    let mut clicked = None;
    menu_level(ui, &items, &[], &mut clicked);
    if let Some(i) = clicked {
        ui.close();
        run_menu_item(world, i);
    }
}

fn menu_level(
    ui: &mut Ui,
    items: &[(usize, Vec<String>, bool)],
    prefix: &[String],
    clicked: &mut Option<usize>,
) {
    let mut seen_sub: Vec<String> = Vec::new();
    for (i, segs, disabled) in items {
        if !segs.starts_with(prefix) || segs.len() <= prefix.len() {
            continue;
        }
        let name = &segs[prefix.len()];
        if segs.len() == prefix.len() + 1 {
            if ui.add_enabled(!disabled, egui::Button::new(name)).clicked() {
                *clicked = Some(*i);
            }
        } else if !seen_sub.contains(name) {
            seen_sub.push(name.clone());
            let mut p = prefix.to_vec();
            p.push(name.clone());
            ui.menu_button(name, |ui| menu_level(ui, items, &p, clicked));
        }
    }
}

/// Window-menu checkboxes for plugin windows.
pub fn window_toggles(world: &mut World, ui: &mut Ui) {
    let Some(mut reg) = world.get_resource_mut::<PluginRegistry>() else {
        return;
    };
    let active: Vec<bool> = reg
        .windows
        .iter()
        .map(|w| reg.is_active(w.owner) && !w.failed)
        .collect();
    if active.iter().any(|a| *a) {
        ui.separator();
    }
    for (w, active) in reg.windows.iter_mut().zip(active) {
        if active {
            ui.checkbox(&mut w.open, &w.title);
        }
    }
    ui.separator();
    if ui.button("Plugins…").clicked() {
        reg.window_open = true;
        ui.close();
    }
}

fn plugins_window(world: &mut World, ctx: &egui::Context) {
    let mut open = true;
    crate::ui::window::MacWindow::new("plugins_window", "Plugins")
        .size(600.0, 540.0)
        .show(ctx, &mut open, |ui| plugins_ui(world, ui));
    if !open {
        world.resource_mut::<PluginRegistry>().window_open = false;
    }
}

/// The Plugins window contents (also drawn headlessly by tests).
pub fn plugins_ui(world: &mut World, ui: &mut Ui) {
    let reg = world.resource::<PluginRegistry>().clone();
    let settings = world
        .get_resource::<becy_runtime::project::ProjectSettings>()
        .cloned()
        .unwrap_or_default();
    let mut toggle: Option<(String, bool)> = None;
    let mut open_window: Option<usize> = None;
    let mut master = settings.plugins.editor_extensions;
    ui.horizontal(|ui| {
        ui.checkbox(&mut master, "Load project plugins")
            .on_hover_text("Project Settings › Plugins › Editor extensions");
        ui.label(RichText::new(format!("Editor API v{EDITOR_API_VERSION}")).weak());
    });
    if reg.restart_needed {
        ui.horizontal(|ui| {
            ui.colored_label(
                crate::theme::attention(),
                "Changes apply when the editor restarts.",
            );
            if ui
                .button("Rebuild & Restart")
                .on_hover_text("Saves the session, rebuilds the editor and restarts it")
                .clicked()
            {
                crate::session::request_reload(world);
            }
        });
    }
    crate::plugin_installer::installer_ui(world, ui);
    egui::ScrollArea::vertical().id_salt("plugins_scroll").auto_shrink([false, false]).show(ui, |ui| {
        // Clear of the scroll bar.
        ui.set_max_width(ui.available_width() - crate::design::space::LG);
        for builtin in [false, true] {
            crate::design::section_header(ui, if builtin { "Built-in" } else { "Project plugins" });
            let list: Vec<&PluginRecord> = reg.plugins.iter().filter(|p| p.builtin == builtin).collect();
            if list.is_empty() {
                ui.label(RichText::new("None. Add one with app.add_editor_plugin(MyPlugin) in the project's editor.").weak());
            }
            for p in list {
                crate::design::card(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        if !p.builtin {
                            let mut on = !settings.plugins.disabled.iter().any(|d| d == p.info.id);
                            let tick = ui.scope(|ui| {
                                ui.spacing_mut().interact_size = egui::Vec2::splat(ui.spacing().icon_width);
                                ui.add(egui::Checkbox::without_text(&mut on))
                            });
                            if tick.inner.on_hover_text("Enable (applies on restart)").changed() {
                                toggle = Some((p.info.id.to_string(), on));
                            }
                        }
                        ui.label(RichText::new(p.info.name).strong());
                        ui.label(RichText::new(p.info.version).weak());
                        let text = match &p.state {
                            PluginState::Active => "Active",
                            PluginState::Disabled => "Disabled",
                            PluginState::Failed(_) => "Failed",
                        };
                        let tone = match &p.state {
                            PluginState::Active => crate::design::Tone::Success,
                            PluginState::Disabled => crate::design::Tone::Neutral,
                            PluginState::Failed(_) => crate::design::Tone::Error,
                        };
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| crate::design::badge(ui, text, tone));
                    });
                    let mut line = format!("{} · {}", p.info.id, p.info.target.label());
                    if !p.info.author.is_empty() {
                        line += &format!(" · {}", p.info.author);
                    }
                    if !p.info.dependencies.is_empty() {
                        line += &format!(" · needs {}", p.info.dependencies.join(", "));
                    }
                    ui.label(RichText::new(line).small().weak());
                    if !p.info.description.is_empty() {
                        ui.label(p.info.description);
                    }
                    if let PluginState::Failed(e) = &p.state {
                        ui.colored_label(crate::theme::error(), format!("{i_warning}  {e}", i_warning = crate::icons::WARNING));
                    }
                    for e in &p.errors {
                        ui.colored_label(crate::theme::warning(), format!("{i_warning}  {e}", i_warning = crate::icons::WARNING));
                    }
                    if !p.contributions.is_empty() {
                        egui::CollapsingHeader::new(format!("{} contributions", p.contributions.len())).id_salt(("contrib", p.info.id)).show(ui, |ui| {
                            let mut c = p.contributions.clone();
                            c.sort();
                            for (kind, what) in c {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(format!("{kind:?}")).small().monospace());
                                    ui.label(&what);
                                    if kind == ContributionKind::Window {
                                        if let Some(i) = reg.windows.iter().position(|w| w.owner == p.info.id && w.title == what) {
                                            if ui.small_button("Open").clicked() {
                                                open_window = Some(i);
                                            }
                                        }
                                    }
                                });
                            }
                        });
                    }
                });
            }
            ui.add_space(8.0);
        }
    });
    if let Some(i) = open_window {
        world.resource_mut::<PluginRegistry>().windows[i].open = true;
    }
    if toggle.is_some() || master != settings.plugins.editor_extensions {
        set_enabled(world, toggle, master);
    }
}

/// Save a plugin's enabled state (applies on restart).
pub fn set_plugin_enabled(world: &mut World, id: &str, enabled: bool) {
    let master = world
        .get_resource::<becy_runtime::project::ProjectSettings>()
        .map(|s| s.plugins.editor_extensions)
        .unwrap_or(true);
    set_enabled(world, Some((id.to_string(), enabled)), master);
}

fn set_enabled(world: &mut World, toggle: Option<(String, bool)>, master: bool) {
    let mut s = world
        .resource::<becy_runtime::project::ProjectSettings>()
        .clone();
    s.plugins.editor_extensions = master;
    if let Some((id, on)) = toggle {
        s.plugins.disabled.retain(|d| *d != id);
        if !on {
            s.plugins.disabled.push(id);
        }
    }
    crate::project_settings::apply_edit(world, s, "Toggle plugin", false);
    world.resource_mut::<PluginRegistry>().restart_needed = true;
}

// ================================================================ escape-hatch attribution

/// Registered types, resources and systems at one moment.
#[derive(Default, Debug, Clone)]
pub struct AppSnapshot {
    pub types: std::collections::HashSet<std::any::TypeId>,
    pub resources: std::collections::HashSet<String>,
    pub systems: std::collections::HashSet<String>,
    /// ECS-registered components (reflected types may be auto-registered
    /// before any plugin runs, so this catches `register_component` etc.).
    pub components: std::collections::HashSet<String>,
}

impl AppSnapshot {
    pub fn take(app: &App) -> Self {
        let world = app.world();
        let types = world
            .get_resource::<AppTypeRegistry>()
            .map(|r| r.read().iter().map(|t| t.type_id()).collect())
            .unwrap_or_default();
        let resources = world
            .iter_resources()
            .map(|(_, info, _)| info.name().to_string())
            .collect();
        let systems = world
            .get_resource::<Schedules>()
            .map(|s| {
                s.iter()
                    .flat_map(|(label, sched)| {
                        sched
                            .graph()
                            .systems
                            .iter()
                            .map(move |(_, sys, _)| format!("{label:?}: {}", sys.name()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let resource_names: std::collections::HashSet<String> = world
            .iter_resources()
            .map(|(_, info, _)| info.name().to_string())
            .collect();
        let components = world
            .components()
            .iter_registered()
            .map(|(_, i)| i.name().to_string())
            .filter(|n| !resource_names.contains(n))
            .collect();
        Self {
            types,
            resources,
            systems,
            components,
        }
    }
}

/// Contributions made through `EditorApp::app()` (anything new since `before`
/// that the plugin didn't register through the API), recorded as "(via app())".
pub fn attribute_escape_hatch(app: &mut App, owner: &str, before: &AppSnapshot) {
    let after = AppSnapshot::take(app);
    let known: Vec<String> = app
        .world()
        .resource::<PluginRegistry>()
        .get(owner)
        .map(|p| p.contributions.iter().map(|(_, w)| w.clone()).collect())
        .unwrap_or_default();
    let listed = |name: &str| {
        known.iter().any(|k| {
            !k.is_empty() && (name.ends_with(k.as_str()) || name.contains(&format!("::{k}")))
        })
    };
    let mut found: Vec<(ContributionKind, String)> = Vec::new();
    if let Some(reg) = app.world().get_resource::<AppTypeRegistry>() {
        let reg = reg.read();
        for t in after.types.difference(&before.types) {
            let Some(r) = reg.get(*t) else { continue };
            let path = r.type_info().type_path_table().short_path().to_string();
            let kind = if r.data::<ReflectComponent>().is_some() {
                ContributionKind::Component
            } else if r.data::<ReflectResource>().is_some() {
                ContributionKind::Resource
            } else {
                continue;
            };
            if !listed(&path) {
                found.push((kind, format!("{path} (via app())")));
            }
        }
    }
    for c in after.components.difference(&before.components) {
        let short = crate::introspect::short(c);
        if !listed(&short)
            && !found
                .iter()
                .any(|(_, w)| w.starts_with(&format!("{short} ")))
        {
            found.push((ContributionKind::Component, format!("{short} (via app())")));
        }
    }
    for r in after.resources.difference(&before.resources) {
        let short = crate::introspect::short(r);
        if !listed(&short)
            && !found
                .iter()
                .any(|(_, w)| w.starts_with(&format!("{short} ")))
        {
            found.push((ContributionKind::Resource, format!("{short} (via app())")));
        }
    }
    for sys in after.systems.difference(&before.systems) {
        let name = sys.split(": ").nth(1).unwrap_or(sys);
        if !listed(name) && !listed(&crate::introspect::short(name)) {
            found.push((
                ContributionKind::System,
                format!("{} (via app())", crate::introspect::short(sys)),
            ));
        }
    }
    found.sort_by(|a, b| a.1.cmp(&b.1));
    let mut reg = app.world_mut().resource_mut::<PluginRegistry>();
    for (k, w) in found {
        reg.record(owner, k, w);
    }
}
