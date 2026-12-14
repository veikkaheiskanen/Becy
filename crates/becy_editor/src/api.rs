//! The editor's public, stable extension API.
//!
//! Extend Becy with an [`EditorPlugin`]. Everything it adds goes through
//! [`EditorApp`], so the Plugins window can list it:
//!
//! ```ignore
//! use becy_editor::api::*;
//!
//! pub struct MyPlugin;
//! impl EditorPlugin for MyPlugin {
//!     fn info(&self) -> PluginInfo {
//!         PluginInfo::new("studio.my_plugin", "My Plugin").version("1.0.0").description("Tools for doors")
//!     }
//!     fn build(&self, editor: &mut EditorApp) {
//!         editor
//!             .register_component::<Door>()
//!             .add_game_systems(open_doors)
//!             .inspector::<Door>(|ui, door, cx, id| edit_default(ui, door, cx, id))
//!             .window("doors", "Doors", |world, ui| { /* … */ })
//!             .menu_item("Tools/Doors/Open All", |world| { /* … */ })
//!             .gizmo::<Door>(|gizmos, transform, door, selected| { /* … */ })
//!             .build_step("Check doors", BuildStage::BeforeCompile, |ctx| Ok(()));
//!     }
//! }
//! // In the project's editor binary:
//! app.add_editor_plugin(MyPlugin);
//! ```
//!
//! Only the items in this module are the stable API. Editor modules may
//! change between versions; [`EDITOR_API_VERSION`] changes when this module
//! does in a breaking way, and plugins can require a minimum version.

pub use crate::assets::importers::{ImportContext, ImportOutput};
pub use crate::assets::{AssetImporter, AssetKind};
pub use crate::create::{create_entry_at, empty_object};
pub use crate::history::{EditorCommand, SetComponent, SetResource};
pub use crate::plugins::{ContributionKind, EditorApp, PluginRecord, PluginRegistry, PluginState};
pub use crate::state::{ConsoleLog, EditorDocument, LogLevel, Selection};
pub use crate::tools::{EditorTool, ToolGizmos, ViewportInput, raycast_object, surface_point};
pub use crate::ui::reflect_ui::{ReflectCx, edit_default};

/// Version of this API. Bumped on breaking changes.
pub const EDITOR_API_VERSION: u32 = 1;

/// Identity of a plugin.
#[derive(Clone, Debug, PartialEq)]
pub struct PluginInfo {
    /// Unique, stable id ("studio.door_tools"). Used to enable/disable it.
    pub id: &'static str,
    pub name: &'static str,
    pub version: &'static str,
    pub author: &'static str,
    pub description: &'static str,
    /// Lowest [`EDITOR_API_VERSION`] the plugin works with.
    pub requires_api: u32,
    /// Ids of plugins that must be added (and active) before this one.
    pub dependencies: &'static [&'static str],
    /// Where the plugin runs: editor only, game runtime only, or both.
    /// A runtime half is added with [`EditorApp::runtime_plugin`] and is built
    /// into every isolated runtime; shipped games add it themselves.
    pub target: PluginTarget,
}

/// Where a plugin's code runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PluginTarget {
    /// Editor integration only (inspectors, windows, tools, menus…).
    #[default]
    Editor,
    /// Game runtime only (systems, components the game uses).
    Runtime,
    /// Both: an editor integration plus a runtime half.
    Both,
}

impl PluginTarget {
    pub fn label(self) -> &'static str {
        match self {
            PluginTarget::Editor => "editor",
            PluginTarget::Runtime => "runtime",
            PluginTarget::Both => "editor + runtime",
        }
    }
}

impl PluginInfo {
    pub fn new(id: &'static str, name: &'static str) -> Self {
        Self {
            id,
            name,
            version: "0.1.0",
            author: "",
            description: "",
            requires_api: 1,
            dependencies: &[],
            target: PluginTarget::Editor,
        }
    }
    pub fn version(mut self, v: &'static str) -> Self {
        self.version = v;
        self
    }
    pub fn author(mut self, a: &'static str) -> Self {
        self.author = a;
        self
    }
    pub fn description(mut self, d: &'static str) -> Self {
        self.description = d;
        self
    }
    pub fn requires_api(mut self, v: u32) -> Self {
        self.requires_api = v;
        self
    }
    pub fn depends_on(mut self, ids: &'static [&'static str]) -> Self {
        self.dependencies = ids;
        self
    }
    pub fn target(mut self, target: PluginTarget) -> Self {
        self.target = target;
        self
    }
}

/// An editor extension.
pub trait EditorPlugin: Send + Sync + 'static {
    fn info(&self) -> PluginInfo;
    fn build(&self, editor: &mut EditorApp);
}

/// `app.add_editor_plugin(MyPlugin)`: after `EditorPlugin`/`EditorCorePlugin`.
pub trait EditorPluginAppExt {
    fn add_editor_plugin(&mut self, plugin: impl EditorPlugin) -> &mut Self;
}

impl EditorPluginAppExt for App {
    fn add_editor_plugin(&mut self, plugin: impl EditorPlugin) -> &mut Self {
        crate::plugins::add_plugin(self, &plugin);
        self
    }
}

/// When a build step runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum BuildStage {
    /// After the toolchain check, before `cargo build` (validate, generate files).
    BeforeCompile,
    /// After the package folder is complete (add files, compress, upload…).
    AfterPackage,
}

/// What a build step can see. Runs on the build thread, not in the World.
#[derive(Clone)]
pub struct BuildContext {
    pub workspace: std::path::PathBuf,
    pub assets_dir: std::path::PathBuf,
    /// The package folder (`AfterPackage` only).
    pub package_dir: Option<std::path::PathBuf>,
    pub profile: becy_runtime::project::BuildProfile,
    pub target: becy_runtime::project::BuildTarget,
    pub settings: becy_runtime::project::ProjectSettings,
    pub log: ConsoleLog,
}

// ---------------------------------------------------------------- one-off registration

use crate::assets::ImporterRegistry;
use crate::create::CreateRegistry;
use crate::tools::ToolRegistry;
use crate::ui::custom::InspectorRegistry;
use bevy::prelude::*;
use bevy::reflect::FromReflect;
use bevy_egui::egui;
use std::sync::Arc;

/// Direct registration without a plugin (not attributed in the Plugins window).
pub trait EditorAppExt {
    /// Custom Inspector UI for a component/resource/field type.
    fn register_inspector<T: Reflect + FromReflect>(
        &mut self,
        f: impl Fn(&mut egui::Ui, &mut T, &ReflectCx, egui::Id) -> bool + Send + Sync + 'static,
    ) -> &mut Self;
    /// An entry in the Create menus (`path` like "Gameplay/Enemy").
    fn register_create_entry(
        &mut self,
        path: &str,
        tooltip: &str,
        build: impl Fn(&mut World, Option<Entity>) -> Entity + Send + Sync + 'static,
    ) -> &mut Self;
    /// A viewport tool (appears in the toolbar).
    fn register_tool(&mut self, tool: impl EditorTool) -> &mut Self;
    /// An asset importer for new file types.
    fn register_importer(&mut self, importer: impl AssetImporter) -> &mut Self;
}

impl EditorAppExt for App {
    fn register_inspector<T: Reflect + FromReflect>(
        &mut self,
        f: impl Fn(&mut egui::Ui, &mut T, &ReflectCx, egui::Id) -> bool + Send + Sync + 'static,
    ) -> &mut Self {
        self.init_resource::<InspectorRegistry>();
        self.world_mut()
            .resource_mut::<InspectorRegistry>()
            .register::<T>(f);
        self
    }
    fn register_create_entry(
        &mut self,
        path: &str,
        tooltip: &str,
        build: impl Fn(&mut World, Option<Entity>) -> Entity + Send + Sync + 'static,
    ) -> &mut Self {
        self.init_resource::<CreateRegistry>();
        self.world_mut()
            .resource_mut::<CreateRegistry>()
            .add(path, tooltip, Arc::new(build));
        self
    }
    fn register_tool(&mut self, tool: impl EditorTool) -> &mut Self {
        self.init_resource::<ToolRegistry>();
        self.world_mut()
            .resource_mut::<ToolRegistry>()
            .register(tool);
        self
    }
    fn register_importer(&mut self, importer: impl AssetImporter) -> &mut Self {
        self.init_resource::<ImporterRegistry>();
        self.world_mut()
            .resource_mut::<ImporterRegistry>()
            .register(importer);
        self
    }
}
