//! Editor-only state. Nothing in here is part of the scene; it lives in
//! resources the scene snapshot never touches.

use becy_runtime::EditorId;
use becy_runtime::EntityIndex;
use becy_runtime::sync::LockExt as _;
use bevy::prelude::*;
use std::any::TypeId;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// The shared selection, used by the hierarchy, viewport, inspector, gizmos
/// and tools. Tracked by stable [`EditorId`] so it survives undo/redo and
/// play-mode restores (which reallocate entity ids). Order matters: the last
/// id is the *primary* (active) object, like Unity's active object.
#[derive(Resource, Default)]
pub struct Selection {
    ids: Vec<EditorId>,
    /// Anchor for shift-click range selection in the hierarchy.
    pub anchor: Option<EditorId>,
}

impl Selection {
    pub fn ids(&self) -> &[EditorId] {
        &self.ids
    }
    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }
    pub fn primary(&self) -> Option<EditorId> {
        self.ids.last().copied()
    }
    pub fn contains(&self, id: EditorId) -> bool {
        self.ids.contains(&id)
    }
    pub fn set(&mut self, id: EditorId) {
        self.ids.clear();
        self.ids.push(id);
        self.anchor = Some(id);
    }
    /// Add (or move to primary) without removing others.
    pub fn add(&mut self, id: EditorId) {
        self.ids.retain(|x| *x != id);
        self.ids.push(id);
    }
    pub fn toggle(&mut self, id: EditorId) {
        if let Some(i) = self.ids.iter().position(|x| *x == id) {
            self.ids.remove(i);
        } else {
            self.ids.push(id);
            self.anchor = Some(id);
        }
    }
    pub fn clear(&mut self) {
        self.ids.clear();
    }
    pub fn set_many(&mut self, ids: Vec<EditorId>) {
        self.anchor = ids.last().copied();
        self.ids = ids;
    }
    /// Apply a click with the standard modifier semantics.
    pub fn click(&mut self, id: Option<EditorId>, mode: SelectMode) {
        match (id, mode) {
            (Some(id), SelectMode::Replace) => self.set(id),
            (Some(id), SelectMode::Add) => self.add(id),
            (Some(id), SelectMode::Toggle) => self.toggle(id),
            (None, SelectMode::Replace) => self.clear(),
            (None, _) => {}
        }
    }
}

/// How a click/box combines with the existing selection.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SelectMode {
    /// Plain click.
    Replace,
    /// Shift.
    Add,
    /// Ctrl / Cmd.
    Toggle,
}

impl SelectMode {
    pub fn from_modifiers(shift: bool, command: bool) -> Self {
        if command {
            SelectMode::Toggle
        } else if shift {
            SelectMode::Add
        } else {
            SelectMode::Replace
        }
    }
}

/// Resolve a stable id to a live entity (O(1) via [`EntityIndex`]).
pub fn find_by_id(world: &World, id: EditorId) -> Option<Entity> {
    world.resource::<EntityIndex>().get(id)
}

pub fn selected_entities(world: &World) -> Vec<Entity> {
    let index = world.resource::<EntityIndex>();
    world
        .resource::<Selection>()
        .ids
        .iter()
        .filter_map(|id| index.get(*id))
        .collect()
}

pub fn primary_entity(world: &World) -> Option<Entity> {
    let id = world.resource::<Selection>().primary()?;
    find_by_id(world, id)
}

/// Information about the open scene/project.
#[derive(Resource)]
pub struct EditorDocument {
    pub project_root: PathBuf,
    pub scene_path: PathBuf,
    pub dirty: bool,
    /// When playing, render through the game's camera instead of the editor camera.
    pub use_game_camera: bool,
    pub scene_path_input: String,
    /// Set while editing a prefab in isolation: the scene to return to.
    pub return_to: Option<PathBuf>,
}

impl EditorDocument {
    pub fn new(project_root: PathBuf) -> Self {
        // The project's startup scene (Project Settings ▸ Project), when it exists.
        let assets = project_root.join("assets");
        let startup = becy_runtime::project::ProjectSettings::load(&assets)
            .ok()
            .map(|s| assets.join(s.project.startup_scene))
            .filter(|p| p.is_file());
        let scene_path = startup.unwrap_or_else(|| project_root.join("assets/scenes/main.scn.ron"));
        Self {
            scene_path_input: scene_path.display().to_string(),
            project_root,
            scene_path,
            dirty: false,
            use_game_camera: true,
            return_to: None,
        }
    }
    pub fn assets_dir(&self) -> PathBuf {
        self.project_root.join("assets")
    }
}

/// Copied component values (Inspector copy/paste).
#[derive(Resource, Default)]
pub struct ComponentClipboard {
    pub value: Option<(TypeId, Box<dyn PartialReflect>)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LogLevel {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
}

/// Where a log line comes from (the console's category filter).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum LogSource {
    /// The editor itself.
    Editor,
    /// Bevy and other engine crates.
    System,
    /// Asset loading and import.
    Asset,
    /// Game code and the Becy runtime (scripts, physics, AI…).
    Runtime,
    /// Cargo builds and checks.
    Build,
}

impl LogSource {
    pub const ALL: [LogSource; 5] = [
        LogSource::Editor,
        LogSource::System,
        LogSource::Asset,
        LogSource::Runtime,
        LogSource::Build,
    ];
    pub fn label(self) -> &'static str {
        match self {
            LogSource::Editor => "EDITOR",
            LogSource::System => "SYSTEM",
            LogSource::Asset => "ASSET",
            LogSource::Runtime => "RUNTIME",
            LogSource::Build => "BUILD",
        }
    }
    /// Classify a tracing target (crate path) or an editor target name.
    pub fn of_target(target: &str) -> LogSource {
        let krate = target.split("::").next().unwrap_or(target);
        match krate {
            "editor" | "becy_editor" | "bevy_egui" | "egui" => {
                if target.contains("assets") {
                    LogSource::Asset
                } else {
                    LogSource::Editor
                }
            }
            "asset" | "assets" | "bevy_asset" | "bevy_gltf" | "bevy_image" => LogSource::Asset,
            "cargo" | "build" | "rust" => LogSource::Build,
            "runtime" | "becy_runtime" | "game" | "physics" | "animation" => LogSource::Runtime,
            k if k.starts_with("bevy")
                || k.starts_with("wgpu")
                || k.starts_with("naga")
                || k.starts_with("avian")
                || k.starts_with("winit") =>
            {
                LogSource::System
            }
            // Anything else is the project's own code.
            _ => LogSource::Runtime,
        }
    }
}

#[derive(Clone)]
pub struct LogLine {
    pub level: LogLevel,
    pub target: String,
    pub message: String,
    pub source: LogSource,
    /// Seconds since the editor started.
    pub time: f64,
    /// Source file and line that produced the message, when known.
    pub location: Option<(String, u32)>,
    /// How many times this exact message repeated consecutively.
    pub count: u32,
    /// The runtime that produced it (`None` = the editor process itself).
    pub runtime: Option<u32>,
}

/// The console keeps at least this many lines (and up to [`TRIM_BLOCK`] more).
pub const MAX_LINES: usize = 5000;
const TRIM_BLOCK: usize = 500;

static LOG_START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

/// Seconds since the first log line (≈ editor start).
pub fn log_clock() -> f64 {
    LOG_START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_secs_f64()
}

/// Shared sink fed by the tracing layer (engine + game logs) and the editor.
#[derive(Resource, Clone, Default)]
pub struct ConsoleLog(pub Arc<Mutex<Vec<LogLine>>>);

impl ConsoleLog {
    /// Add a line; the caller's source location is recorded.
    #[track_caller]
    pub fn push(&self, level: LogLevel, target: &str, message: impl Into<String>) {
        let loc = std::panic::Location::caller();
        self.push_at(
            level,
            target,
            message,
            Some((loc.file().to_string(), loc.line())),
        );
    }
    /// Add a line with an explicit source location (tracing events, cargo diagnostics).
    pub fn push_at(
        &self,
        level: LogLevel,
        target: &str,
        message: impl Into<String>,
        location: Option<(String, u32)>,
    ) {
        // Isolated World runtimes run on their own named thread.
        let runtime = std::thread::current()
            .name()
            .and_then(|n| n.strip_prefix(crate::runtime_host::RUNTIME_THREAD_PREFIX))
            .and_then(|id| id.parse().ok());
        self.push_line(level, target, message.into(), location, runtime);
    }
    /// A line from a runtime (e.g. a runtime process's output).
    pub fn push_runtime(
        &self,
        runtime: u32,
        level: LogLevel,
        target: &str,
        message: impl Into<String>,
    ) {
        self.push_line(level, target, message.into(), None, Some(runtime));
    }
    fn push_line(
        &self,
        level: LogLevel,
        target: &str,
        message: String,
        location: Option<(String, u32)>,
        runtime: Option<u32>,
    ) {
        let time = log_clock();
        let mut v = self.0.lock_ok();
        // Repeats of the previous line collapse into a counter.
        if let Some(last) = v.last_mut() {
            if last.level == level
                && last.target == target
                && last.message == message
                && last.runtime == runtime
            {
                last.count += 1;
                last.time = time;
                return;
            }
        }
        v.push(LogLine {
            level,
            target: target.to_string(),
            source: if runtime.is_some() {
                LogSource::Runtime
            } else {
                LogSource::of_target(target)
            },
            message,
            time,
            location,
            count: 1,
            runtime,
        });
        // Trimmed in blocks: dropping one line per line would move the whole
        // list for every message once it is full.
        let len = v.len();
        if len >= MAX_LINES + TRIM_BLOCK {
            v.drain(..len - MAX_LINES);
        }
    }
    #[track_caller]
    pub fn info(&self, msg: impl Into<String>) {
        self.push(LogLevel::Info, "editor", msg);
    }
    #[track_caller]
    pub fn error(&self, msg: impl Into<String>) {
        self.push(LogLevel::Error, "editor", msg);
    }
    #[track_caller]
    pub fn warn(&self, msg: impl Into<String>) {
        self.push(LogLevel::Warn, "editor", msg);
    }
    #[track_caller]
    pub fn debug(&self, msg: impl Into<String>) {
        self.push(LogLevel::Debug, "editor", msg);
    }
}

/// Central viewport rectangle in physical pixels, computed by the UI each frame.
#[derive(Resource, Default, Clone, Copy)]
pub struct ViewportRect {
    pub min: UVec2,
    pub size: UVec2,
    /// Logical-pixel origin, for converting cursor positions.
    pub logical_min: Vec2,
}

/// Panels the user can toggle from the Window menu.
#[derive(Resource)]
pub struct PanelVisibility {
    pub hierarchy: bool,
    pub inspector: bool,
    pub bottom: bool,
    pub bottom_tab: BottomTab,
}

impl Default for PanelVisibility {
    fn default() -> Self {
        Self {
            hierarchy: true,
            inspector: true,
            bottom: true,
            bottom_tab: BottomTab::Assets,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum BottomTab {
    Assets,
    Console,
    Systems,
    Debugger,
    Components,
    Problems,
    Animation,
    Profiler,
}

impl BottomTab {
    pub const ALL: [BottomTab; 8] = [
        BottomTab::Assets,
        BottomTab::Console,
        BottomTab::Systems,
        BottomTab::Debugger,
        BottomTab::Components,
        BottomTab::Problems,
        BottomTab::Animation,
        BottomTab::Profiler,
    ];
    pub fn name(self) -> &'static str {
        match self {
            BottomTab::Assets => "Assets",
            BottomTab::Console => "Console",
            BottomTab::Systems => "Resources",
            BottomTab::Debugger => "Debugger",
            BottomTab::Components => "Components",
            BottomTab::Problems => "Problems",
            BottomTab::Animation => "Animation",
            BottomTab::Profiler => "Profiler",
        }
    }
    pub fn from_name(n: &str) -> Option<BottomTab> {
        Self::ALL.into_iter().find(|t| t.name() == n)
    }
}
