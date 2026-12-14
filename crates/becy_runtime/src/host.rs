//! The editor ↔ runtime boundary.
//!
//! Becy is the *host*; a Bevy app running the game is a *runtime*. This
//! module holds everything both sides must agree on, so it lives in the
//! shipped crate and has no editor dependencies:
//!
//! * [`RuntimeConfig`]: what a runtime is (profile, scene, presentation, isolation, …).
//! * [`RuntimeCommand`] / [`RuntimeEvent`]: the only way a host talks to a runtime
//!   and a runtime reports back. Plain serde data, so the same messages travel
//!   over an in-process channel (a runtime in its own World/thread) or over
//!   stdin/stdout (a runtime in its own process, e.g. the player).
//! * [`RuntimeControlPlugin`]: the runtime side of that link. Add it to any
//!   Bevy app that runs the game and it obeys the commands with plain Bevy
//!   (states, schedules, reflection). It never re-implements the engine.
//! * [`headless_runtime_plugins`] and [`RuntimeBoot`]: build a runtime app without
//!   a window/renderer (tests, servers, isolated previews) and load its scene.
//!
//! The editor-side half (RuntimeManager / RuntimeHost / backends) lives in
//! `becy_editor::runtime_host`.

use crate::sync::LockExt as _;
use crate::{GameStart, GameStop, PlayClock, PlayClockSystems, PlayState, StepRequest};
use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender, TryRecvError};

// ------------------------------------------------------------------ config

/// Identifies one runtime managed by a host.
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
    Reflect,
)]
pub struct RuntimeId(pub u32);

impl std::fmt::Display for RuntimeId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "#{}", self.0)
    }
}

/// Lifecycle state of a runtime, as the host sees it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum RuntimeState {
    /// Created; not initialized yet (process starting, app building).
    #[default]
    Created,
    /// Scene loaded, waiting for `Start`.
    Ready,
    Running,
    Paused,
    /// Stopped cleanly (GameStop ran). The runtime can be destroyed.
    Stopped,
    /// The runtime panicked or its process died.
    Crashed(String),
    /// The runtime could not be built or its scene could not be loaded.
    Failed(String),
}

impl RuntimeState {
    pub fn label(&self) -> &'static str {
        match self {
            RuntimeState::Created => "Starting",
            RuntimeState::Ready => "Ready",
            RuntimeState::Running => "Running",
            RuntimeState::Paused => "Paused",
            RuntimeState::Stopped => "Stopped",
            RuntimeState::Crashed(_) => "Crashed",
            RuntimeState::Failed(_) => "Failed",
        }
    }
    /// Running or paused (gameplay exists and can be inspected).
    pub fn is_live(&self) -> bool {
        matches!(self, RuntimeState::Running | RuntimeState::Paused)
    }
    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            RuntimeState::Stopped | RuntimeState::Crashed(_) | RuntimeState::Failed(_)
        )
    }
}

/// What a runtime is for. Each profile is just a preset of [`RuntimeConfig`]
/// fields: code asks the config ("does input reach the game?"), never the profile.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, Reflect)]
pub enum RuntimeProfile {
    /// Editor-side preview of gameplay (e.g. an animation/particle preview).
    EditorPreview,
    /// Play: the game seen through its own camera.
    #[default]
    Play,
    /// Simulate: gameplay runs, the editor keeps its scene view and tools.
    Simulate,
    /// A development runtime outside the editor World (own World or process).
    StandaloneDevelopment,
    /// A packaged debug build.
    DebugBuild,
    /// A packaged release/shipping build.
    ReleaseBuild,
}

impl RuntimeProfile {
    pub fn label(self) -> &'static str {
        match self {
            RuntimeProfile::EditorPreview => "Editor Preview",
            RuntimeProfile::Play => "Play",
            RuntimeProfile::Simulate => "Simulate",
            RuntimeProfile::StandaloneDevelopment => "Standalone (dev)",
            RuntimeProfile::DebugBuild => "Debug Build",
            RuntimeProfile::ReleaseBuild => "Release Build",
        }
    }
}

/// Where the runtime's World lives.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, Reflect)]
pub enum Isolation {
    /// Inside the editor's World, isolated by snapshot/restore (instant start,
    /// embedded viewport, live inspector editing). Used by Play and Simulate.
    #[default]
    Embedded,
    /// Its own Bevy `App` + `World` on its own thread, in the editor process.
    /// Fully disposable; a panic is contained. Headless (no renderer).
    World,
    /// Its own OS process (the player binary). Survives editor crashes and
    /// vice versa.
    Process,
}

impl Isolation {
    pub fn label(self) -> &'static str {
        match self {
            Isolation::Embedded => "Editor World",
            Isolation::World => "Isolated World",
            Isolation::Process => "Process",
        }
    }
}

/// Where the runtime presents its frames.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, Reflect)]
pub enum Presentation {
    /// In the editor's viewport.
    #[default]
    EditorViewport,
    /// In its own OS window (Project Settings › Rendering).
    Window,
    /// No window and no renderer (servers, tests, automated checks).
    Headless,
}

/// Debugging options of a runtime.
#[derive(Clone, Debug, Serialize, Deserialize, Reflect)]
pub struct RuntimeDebug {
    /// Send a [`RuntimeEvent::Performance`] every N frames (0 = never).
    pub performance_every: u32,
    /// Log filter for runtimes that own their logger (process runtimes).
    pub log_level: String,
}

impl Default for RuntimeDebug {
    fn default() -> Self {
        Self {
            performance_every: 60,
            log_level: "info".into(),
        }
    }
}

/// Everything that describes one runtime. Presets: [`RuntimeConfig::play`],
/// [`RuntimeConfig::simulate`], [`RuntimeConfig::editor_preview`],
/// [`RuntimeConfig::standalone`], [`RuntimeConfig::headless`],
/// [`RuntimeConfig::debug_build`], [`RuntimeConfig::release_build`].
#[derive(Clone, Debug, Serialize, Deserialize, Reflect)]
pub struct RuntimeConfig {
    pub profile: RuntimeProfile,
    pub isolation: Isolation,
    pub presentation: Presentation,
    /// Scene to load (absolute, or relative to `assets_dir`). `None` = the
    /// scene that is open in the editor (embedded) / the project's startup scene.
    pub scene: Option<PathBuf>,
    /// The project's `assets/` folder (isolated runtimes load from it).
    pub assets_dir: Option<PathBuf>,
    /// Input reaches gameplay (Simulate starts with this off).
    pub game_input: bool,
    /// Render through the game's camera rather than the editor camera.
    pub use_game_camera: bool,
    /// Enter `Running` as soon as the scene is loaded.
    pub autostart: bool,
    /// Fixed simulation step in seconds (`None` = real time). Isolated
    /// runtimes with a fixed step run as fast as they can (tests, servers).
    pub fixed_step: Option<f32>,
    /// Frame cap for isolated runtimes (`None` = uncapped).
    pub max_fps: Option<f32>,
    pub debug: RuntimeDebug,
    /// Cargo features to enable when the runtime is a built binary.
    pub features: Vec<String>,
    /// Extra environment variables for process runtimes.
    pub env: Vec<(String, String)>,
    /// Cargo profile for process runtimes (`dev`, `development`, `release`, `shipping`).
    pub build_profile: String,
    /// Prebuilt executable for process runtimes (`None` = `cargo run -p player`).
    pub executable: Option<PathBuf>,
    /// Arguments before the scene path (e.g. `--becy-runtime` for the editor's own binary).
    pub args: Vec<String>,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self::play()
    }
}

impl RuntimeConfig {
    pub fn play() -> Self {
        Self {
            profile: RuntimeProfile::Play,
            isolation: Isolation::Embedded,
            presentation: Presentation::EditorViewport,
            scene: None,
            assets_dir: None,
            game_input: true,
            use_game_camera: true,
            autostart: true,
            fixed_step: None,
            max_fps: None,
            debug: RuntimeDebug::default(),
            features: Vec::new(),
            env: Vec::new(),
            build_profile: "dev".into(),
            executable: None,
            args: Vec::new(),
        }
    }
    pub fn simulate() -> Self {
        Self {
            profile: RuntimeProfile::Simulate,
            game_input: false,
            use_game_camera: false,
            ..Self::play()
        }
    }
    pub fn editor_preview() -> Self {
        Self {
            profile: RuntimeProfile::EditorPreview,
            game_input: false,
            use_game_camera: false,
            ..Self::play()
        }
    }
    /// A development runtime in its own OS process with its own window.
    pub fn standalone() -> Self {
        Self {
            profile: RuntimeProfile::StandaloneDevelopment,
            isolation: Isolation::Process,
            presentation: Presentation::Window,
            ..Self::play()
        }
    }
    /// Play in a game window: the game in its own process, World and window.
    pub fn play_in_window() -> Self {
        Self {
            isolation: Isolation::Process,
            presentation: Presentation::Window,
            ..Self::play()
        }
    }
    /// A disposable runtime in its own World/thread, without a renderer.
    pub fn headless() -> Self {
        Self {
            profile: RuntimeProfile::StandaloneDevelopment,
            isolation: Isolation::World,
            presentation: Presentation::Headless,
            use_game_camera: false,
            max_fps: Some(60.0),
            ..Self::play()
        }
    }
    pub fn debug_build() -> Self {
        Self {
            profile: RuntimeProfile::DebugBuild,
            ..Self::standalone()
        }
    }
    pub fn release_build() -> Self {
        Self {
            profile: RuntimeProfile::ReleaseBuild,
            build_profile: "release".into(),
            ..Self::standalone()
        }
    }
    pub fn with_scene(mut self, scene: impl Into<PathBuf>) -> Self {
        self.scene = Some(scene.into());
        self
    }
    pub fn with_assets_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.assets_dir = Some(dir.into());
        self
    }
    pub fn with_fixed_step(mut self, seconds: f32) -> Self {
        self.fixed_step = Some(seconds);
        self.max_fps = None;
        self
    }
    /// Short description for UIs ("Play · Editor World").
    pub fn describe(&self) -> String {
        format!("{} · {}", self.profile.label(), self.isolation.label())
    }
}

// ------------------------------------------------------------------ protocol

/// Host → runtime. Entities are addressed by `Entity::to_bits()` of the
/// runtime's World (ids are only meaningful inside that World).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum RuntimeCommand {
    /// Run `GameStart` and enter Running.
    Start,
    Pause,
    Resume,
    /// Advance exactly `n` gameplay frames (pauses first).
    Step(u32),
    /// Advance by exactly one fixed timestep, `n` times: each runs
    /// `FixedUpdate` (physics) exactly once.
    StepFixed(u32),
    /// Run `GameStop` and freeze. The host destroys the runtime afterwards.
    Stop,
    /// Reload the scene and start again (same as Stop + LoadScene + Start).
    Reset,
    /// Replace the runtime's scene with a scene file.
    LoadScene(PathBuf),
    SpawnEntity {
        name: String,
        translation: [f32; 3],
    },
    DestroyEntity(u64),
    /// Reply with [`RuntimeEvent::Entities`].
    ListEntities,
    /// Reply with [`RuntimeEvent::EntityInfo`].
    InspectEntity(u64),
    /// Reply with [`RuntimeEvent::Resources`] (game resources, reflected).
    ListResources,
    /// `time_scale` = f32, `fixed_step` = seconds.
    SetProperty {
        key: String,
        value: String,
    },
    /// Save a screenshot of the runtime's window (windowed runtimes only).
    RequestScreenshot(PathBuf),
    /// Exit the runtime app.
    Shutdown,
}

/// One entity, as listed by the runtime.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EntitySummary {
    /// The runtime's entity (`Entity::to_bits`), only meaningful in its World.
    pub entity: u64,
    /// Scene identity (`EditorId`): the bridge between a runtime entity and
    /// the authored object it was instantiated from. `None` = spawned by the game.
    #[serde(default)]
    pub scene_id: Option<(u64, u64)>,
    pub name: Option<String>,
    /// Authored scene object (has `SceneObject`).
    pub scene_object: bool,
    pub parent: Option<u64>,
    pub components: usize,
}

/// A reflected value rendered for display (`{:?}` of the reflected data).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReflectedValue {
    pub type_path: String,
    pub value: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EntityDetail {
    pub summary: EntitySummary,
    pub components: Vec<ReflectedValue>,
}

/// Runtime → host.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum RuntimeEvent {
    /// The runtime's App is built (its World exists). `world` is its World id
    /// (diagnostics: an embedded runtime reports the editor's World).
    Initialized {
        world: String,
    },
    /// Built and scene loaded; waiting for Start (or starting, with autostart).
    Ready {
        scene: Option<PathBuf>,
    },
    Started,
    Paused,
    Resumed,
    /// One gameplay tick ran while paused.
    Stepped {
        frame: u64,
    },
    Stopped,
    SceneLoaded {
        path: PathBuf,
        entities: usize,
    },
    EntityCreated(u64),
    EntityDestroyed(u64),
    Entities(Vec<EntitySummary>),
    EntityInfo(EntityDetail),
    Resources(Vec<ReflectedValue>),
    Performance {
        frame: u64,
        fps: f32,
        entities: usize,
        resources: usize,
    },
    ScreenshotSaved(PathBuf),
    /// A command or system failed; the runtime keeps running.
    Error(String),
    AssetError {
        path: String,
        error: String,
    },
    /// The runtime panicked; it is gone.
    Panic(String),
    /// The runtime could not be built or booted; it is gone.
    InitFailed(String),
    /// The runtime's app or process ended (`code` for processes).
    Exited {
        code: Option<i32>,
    },
}

impl RuntimeEvent {
    /// The state a host should switch to on this event, if any.
    pub fn state_change(&self) -> Option<RuntimeState> {
        Some(match self {
            RuntimeEvent::Ready { .. } => RuntimeState::Ready,
            RuntimeEvent::Started | RuntimeEvent::Resumed => RuntimeState::Running,
            RuntimeEvent::Paused | RuntimeEvent::Stepped { .. } => RuntimeState::Paused,
            RuntimeEvent::Stopped => RuntimeState::Stopped,
            RuntimeEvent::Panic(m) => RuntimeState::Crashed(m.clone()),
            RuntimeEvent::InitFailed(m) => RuntimeState::Failed(m.clone()),
            RuntimeEvent::Exited { code: Some(c) } if *c != 0 => {
                RuntimeState::Crashed(format!("exited with code {c}"))
            }
            RuntimeEvent::Exited { .. } => RuntimeState::Stopped,
            _ => return None,
        })
    }
}

/// Prefix of protocol lines on a process runtime's stdout.
pub const EVENT_LINE_PREFIX: &str = "BECY_EVENT ";
/// Environment variable that puts the player under host control (`stdio`).
pub const CONTROL_ENV: &str = "BECY_RUNTIME_CONTROL";
/// Environment variable overriding the player's assets folder (when the
/// scene file lives outside it, e.g. the editor's unsaved-scene hand-off).
pub const ASSETS_DIR_ENV: &str = "BECY_ASSETS_DIR";
/// Environment variable that makes the player headless (no window/renderer).
pub const HEADLESS_ENV: &str = "BECY_HEADLESS";

pub fn encode_command(cmd: &RuntimeCommand) -> String {
    ron::to_string(cmd).unwrap_or_default()
}
pub fn decode_command(line: &str) -> Result<RuntimeCommand, String> {
    ron::from_str(line.trim()).map_err(|e| e.to_string())
}
pub fn encode_event(ev: &RuntimeEvent) -> String {
    format!(
        "{EVENT_LINE_PREFIX}{}",
        ron::to_string(ev).unwrap_or_default()
    )
}
/// Parse a stdout line; `None` if it isn't a protocol line.
pub fn decode_event_line(line: &str) -> Option<Result<RuntimeEvent, String>> {
    line.strip_prefix(EVENT_LINE_PREFIX)
        .map(|rest| ron::from_str(rest.trim()).map_err(|e| e.to_string()))
}

// ------------------------------------------------------------------ inspection (shared)

/// Summaries of entities in a World (any runtime: embedded, isolated, process).
pub fn entity_summaries(world: &World, filter: impl Fn(Entity) -> bool) -> Vec<EntitySummary> {
    world
        .iter_entities()
        .map(|e| e.id())
        .filter(|e| filter(*e))
        .filter(|e| world.get::<bevy::ecs::resource::IsResource>(*e).is_none())
        .map(|e| summarize(world, e))
        .collect()
}

pub fn summarize(world: &World, e: Entity) -> EntitySummary {
    EntitySummary {
        entity: e.to_bits(),
        scene_id: world
            .get::<crate::EditorId>(e)
            .filter(|_| world.get::<crate::SceneObject>(e).is_some())
            .map(|id| (id.0, id.1)),
        name: world.get::<Name>(e).map(|n| n.as_str().to_string()),
        scene_object: world.get::<crate::SceneObject>(e).is_some(),
        parent: world.get::<ChildOf>(e).map(|p| p.parent().to_bits()),
        components: world.inspect_entity(e).map(|it| it.count()).unwrap_or(0),
    }
}

/// Every component of an entity, with reflected values where available.
pub fn entity_detail(world: &World, e: Entity) -> Option<EntityDetail> {
    let infos: Vec<_> = world
        .inspect_entity(e)
        .ok()?
        .map(|(_, info)| (info.name().to_string(), info.type_id()))
        .collect();
    let registry = world.resource::<AppTypeRegistry>().read();
    let entity_ref = world.entity(e);
    let components = infos
        .into_iter()
        .map(|(name, tid)| {
            let reg = tid.and_then(|t| registry.get(t));
            // Reflected type path: available without Bevy's `debug` feature
            // (shipped builds), unlike component names.
            let type_path = reg
                .map(|r| r.type_info().type_path().to_string())
                .unwrap_or(name);
            let value = reg
                .and_then(|r| r.data::<ReflectComponent>())
                .and_then(|rc| rc.reflect(entity_ref))
                .map(|v| format!("{:?}", v.as_partial_reflect()));
            ReflectedValue { type_path, value }
        })
        .collect();
    Some(EntityDetail {
        summary: summarize(world, e),
        components,
    })
}

/// Crates whose types belong to the engine/editor rather than the game.
pub fn is_engine_type(type_path: &str) -> bool {
    let krate = type_path.split("::").next().unwrap_or("");
    krate.starts_with("bevy")
        || krate.starts_with("becy_")
        || krate.contains("egui")
        || matches!(krate, "core" | "alloc" | "std" | "glam")
}

/// The game's own reflected resources and their values.
pub fn game_resources(world: &World) -> Vec<ReflectedValue> {
    let registry = world.resource::<AppTypeRegistry>().read();
    let mut out: Vec<ReflectedValue> = world
        .resource_entities()
        .iter()
        .filter_map(|(cid, entity)| {
            let info = world.components().get_info(cid)?;
            let reg = registry.get(info.type_id()?)?;
            let name = reg.type_info().type_path().to_string();
            if is_engine_type(&name) {
                return None;
            }
            let rc = reg.data::<ReflectComponent>()?;
            let value = rc
                .reflect(world.entity(entity))
                .map(|v| format!("{:?}", v.as_partial_reflect()));
            Some(ReflectedValue {
                type_path: name,
                value,
            })
        })
        .collect();
    out.sort_by(|a, b| a.type_path.cmp(&b.type_path));
    out
}

// ------------------------------------------------------------------ runtime side

/// The runtime's end of the host link.
#[derive(Resource)]
pub struct RuntimeLink {
    inbox: Mutex<Receiver<RuntimeCommand>>,
    outbox: Sender<RuntimeEvent>,
}

impl RuntimeLink {
    pub fn new(inbox: Receiver<RuntimeCommand>, outbox: Sender<RuntimeEvent>) -> Self {
        Self {
            inbox: Mutex::new(inbox),
            outbox,
        }
    }
    /// Commands from stdin, events to stdout (one RON value per line).
    /// Panics are reported as [`RuntimeEvent::Panic`] before the process dies.
    pub fn stdio() -> Self {
        let (cmd_tx, cmd_rx) = std::sync::mpsc::channel();
        let (evt_tx, evt_rx) = std::sync::mpsc::channel::<RuntimeEvent>();
        std::thread::spawn(move || {
            use std::io::BufRead;
            for line in std::io::stdin().lock().lines() {
                let Ok(line) = line else { break };
                if line.trim().is_empty() {
                    continue;
                }
                match decode_command(&line) {
                    Ok(cmd) => {
                        if cmd_tx.send(cmd).is_err() {
                            break;
                        }
                    }
                    Err(e) => eprintln!("becy runtime: bad command {line:?}: {e}"),
                }
            }
            // Host closed stdin: the host is gone, so is the reason to run.
            let _ = cmd_tx.send(RuntimeCommand::Shutdown);
        });
        std::thread::spawn(move || {
            use std::io::Write;
            for ev in evt_rx {
                let mut out = std::io::stdout().lock();
                let _ = writeln!(out, "{}", encode_event(&ev));
                let _ = out.flush();
            }
        });
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            println!("{}", encode_event(&RuntimeEvent::Panic(info.to_string())));
            previous(info);
        }));
        Self::new(cmd_rx, evt_tx)
    }
    pub fn send(&self, ev: RuntimeEvent) {
        let _ = self.outbox.send(ev);
    }
}

/// What an isolated runtime loads on startup.
#[derive(Resource, Clone, Debug, Default)]
pub struct RuntimeBoot {
    pub scene: Option<PathBuf>,
    /// Scene RON to load instead of `scene` (the editor's current, possibly
    /// unsaved scene). `scene` then only names it.
    pub scene_text: Option<String>,
    pub assets_dir: PathBuf,
    /// Start gameplay right after loading (the shipped player does).
    pub autostart: bool,
}

/// Runtime-side bookkeeping.
#[derive(Resource, Default, Debug)]
pub struct RuntimeStatus {
    pub started: bool,
    pub frame: u64,
    pending_steps: u32,
    stepping: bool,
    /// The frame step to restore after fixed steps.
    restore_step: Option<std::time::Duration>,
}

/// The `Startup` system that loads the [`RuntimeBoot`] scene.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct RuntimeBootSystems;

/// Obey [`RuntimeCommand`]s from a [`RuntimeLink`] (if one is inserted) and
/// load the [`RuntimeBoot`] scene (if one is inserted). Works in any app
/// with `RuntimePlugin`: windowed, headless, own thread or own process.
pub struct RuntimeControlPlugin;

impl Plugin for RuntimeControlPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<RuntimeStatus>()
            .add_systems(Startup, boot.in_set(RuntimeBootSystems))
            .add_systems(First, apply_commands.before(PlayClockSystems))
            .add_systems(
                Last,
                (
                    report_frame,
                    report_asset_failures::<Image>,
                    report_asset_failures::<Mesh>,
                    report_asset_failures::<StandardMaterial>,
                ),
            );
    }
}

fn send(world: &World, ev: RuntimeEvent) {
    if let Some(link) = world.get_resource::<RuntimeLink>() {
        link.send(ev);
    }
}

/// Load scene RON text into this World (replacing the current scene).
pub fn load_scene_text(
    world: &mut World,
    text: &str,
    assets_dir: &std::path::Path,
) -> Result<usize, String> {
    let scene = {
        let registry = world.resource::<AppTypeRegistry>().clone();
        let registry = registry.read();
        crate::scene_io::parse_scene(text, &registry, world.resource::<AssetServer>())?
    };
    crate::clear_scene(world);
    crate::restore_scene(world, &scene)?;
    if let Err(errors) = crate::prefab::sync_all_from_files(world, assets_dir) {
        errors.iter().for_each(|e| warn!("prefab: {e}"));
    }
    let mut q = world.query_filtered::<(), With<crate::SceneObject>>();
    Ok(q.iter(world).count())
}

/// Load a scene file into this World (replacing the current scene) and
/// refresh prefab instances from their files.
pub fn load_scene_file(
    world: &mut World,
    path: &std::path::Path,
    assets_dir: &std::path::Path,
) -> Result<usize, String> {
    crate::clear_scene(world);
    crate::scene_io::load_scene(world, path)?;
    match crate::prefab::sync_all_from_files(world, assets_dir) {
        Ok(n) if n > 0 => info!("Synced {n} prefab instance(s)"),
        Ok(_) => {}
        Err(errors) => errors.iter().for_each(|e| warn!("prefab: {e}")),
    }
    let mut q = world.query_filtered::<(), With<crate::SceneObject>>();
    Ok(q.iter(world).count())
}

fn boot(world: &mut World) {
    send(
        world,
        RuntimeEvent::Initialized {
            world: format!("{:?}", world.id()),
        },
    );
    let Some(boot) = world.get_resource::<RuntimeBoot>().cloned() else {
        send(world, RuntimeEvent::Ready { scene: None });
        return;
    };
    if let Some(text) = &boot.scene_text {
        let path = boot
            .scene
            .clone()
            .unwrap_or_else(|| PathBuf::from("<editor scene>"));
        match load_scene_text(world, text, &boot.assets_dir) {
            Ok(n) => send(world, RuntimeEvent::SceneLoaded { path, entities: n }),
            Err(e) => send(
                world,
                RuntimeEvent::Error(format!("scene {}: {e}", path.display())),
            ),
        }
    } else if let Some(scene) = &boot.scene {
        let path = if scene.is_absolute() {
            scene.clone()
        } else {
            boot.assets_dir.join(scene)
        };
        match load_scene_file(world, &path, &boot.assets_dir) {
            Ok(n) => {
                info!("Loaded {}", path.display());
                send(
                    world,
                    RuntimeEvent::SceneLoaded {
                        path: path.clone(),
                        entities: n,
                    },
                );
            }
            Err(e) => {
                error!("Could not load scene {}: {e}", path.display());
                send(
                    world,
                    RuntimeEvent::Error(format!("scene {}: {e}", path.display())),
                );
            }
        }
    }
    send(
        world,
        RuntimeEvent::Ready {
            scene: boot.scene.clone(),
        },
    );
    if boot.autostart {
        start(world);
    }
}

/// Run `GameStart` (once) and switch to Playing.
pub fn start(world: &mut World) {
    let mut status = world.resource_mut::<RuntimeStatus>();
    let first = !std::mem::replace(&mut status.started, true);
    if first {
        world.try_run_schedule(GameStart).ok();
    }
    set_state(world, PlayState::Playing);
    send(
        world,
        if first {
            RuntimeEvent::Started
        } else {
            RuntimeEvent::Resumed
        },
    );
}

fn set_state(world: &mut World, s: PlayState) {
    // Takes effect for gameplay this frame (gates read NextState too).
    world.resource_mut::<NextState<PlayState>>().set(s);
}

fn apply_commands(world: &mut World) {
    let mut commands = Vec::new();
    if let Some(link) = world.get_resource::<RuntimeLink>() {
        let rx = link.inbox.lock_ok();
        loop {
            match rx.try_recv() {
                Ok(c) => commands.push(c),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    commands.push(RuntimeCommand::Shutdown);
                    break;
                }
            }
        }
    }
    // Multi-tick steps: one tick per frame.
    {
        let mut st = world.resource_mut::<RuntimeStatus>();
        if st.pending_steps > 0 && !st.stepping {
            st.pending_steps -= 1;
            st.stepping = true;
            world.resource_mut::<StepRequest>().request();
        }
    }
    for cmd in commands {
        apply(world, cmd);
    }
}

fn apply(world: &mut World, cmd: RuntimeCommand) {
    match cmd {
        RuntimeCommand::Start => start(world),
        RuntimeCommand::Resume => start(world),
        RuntimeCommand::Pause => {
            set_state(world, PlayState::Paused);
            send(world, RuntimeEvent::Paused);
        }
        RuntimeCommand::Step(n) => {
            if !world.resource::<RuntimeStatus>().started {
                world.resource_mut::<RuntimeStatus>().started = true;
                world.try_run_schedule(GameStart).ok();
            }
            set_state(world, PlayState::Paused);
            let mut st = world.resource_mut::<RuntimeStatus>();
            st.pending_steps += n.max(1) - 1;
            st.stepping = true;
            world.resource_mut::<StepRequest>().request();
        }
        RuntimeCommand::StepFixed(n) => {
            let fixed = world.resource::<Time<Fixed>>().timestep();
            let previous = world.resource::<PlayClock>().step;
            world
                .resource_mut::<RuntimeStatus>()
                .restore_step
                .get_or_insert(previous);
            world.resource_mut::<PlayClock>().step = fixed;
            apply(world, RuntimeCommand::Step(n));
        }
        RuntimeCommand::Stop => {
            if world.resource::<RuntimeStatus>().started {
                world.try_run_schedule(GameStop).ok();
            }
            world.resource_mut::<RuntimeStatus>().started = false;
            set_state(world, PlayState::Edit);
            send(world, RuntimeEvent::Stopped);
        }
        RuntimeCommand::Reset => {
            let boot = world.get_resource::<RuntimeBoot>().cloned();
            apply(world, RuntimeCommand::Stop);
            match boot {
                Some(RuntimeBoot {
                    scene_text: Some(text),
                    scene,
                    assets_dir,
                    ..
                }) => {
                    let path = scene.unwrap_or_else(|| PathBuf::from("<editor scene>"));
                    match load_scene_text(world, &text, &assets_dir) {
                        Ok(n) => send(world, RuntimeEvent::SceneLoaded { path, entities: n }),
                        Err(e) => send(world, RuntimeEvent::Error(format!("scene: {e}"))),
                    }
                }
                Some(RuntimeBoot {
                    scene: Some(scene), ..
                }) => apply(world, RuntimeCommand::LoadScene(scene)),
                _ => {}
            }
            start(world);
        }
        RuntimeCommand::LoadScene(path) => {
            let assets_dir = world
                .get_resource::<RuntimeBoot>()
                .map(|b| b.assets_dir.clone())
                .unwrap_or_default();
            let path = if path.is_absolute() {
                path
            } else {
                assets_dir.join(path)
            };
            match load_scene_file(world, &path, &assets_dir) {
                Ok(n) => send(world, RuntimeEvent::SceneLoaded { path, entities: n }),
                Err(e) => send(
                    world,
                    RuntimeEvent::Error(format!("scene {}: {e}", path.display())),
                ),
            }
        }
        RuntimeCommand::SpawnEntity { name, translation } => {
            let e = world
                .spawn((
                    Name::new(name),
                    Transform::from_translation(Vec3::from_array(translation)),
                    Visibility::default(),
                ))
                .id();
            send(world, RuntimeEvent::EntityCreated(e.to_bits()));
        }
        RuntimeCommand::DestroyEntity(bits) => {
            match Entity::try_from_bits(bits).and_then(|e| world.get_entity_mut(e).ok()) {
                Some(ec) => {
                    ec.despawn();
                    send(world, RuntimeEvent::EntityDestroyed(bits));
                }
                None => send(world, RuntimeEvent::Error(format!("no entity {bits}"))),
            }
        }
        RuntimeCommand::ListEntities => {
            let list = entity_summaries(world, |_| true);
            send(world, RuntimeEvent::Entities(list));
        }
        RuntimeCommand::InspectEntity(bits) => match Entity::try_from_bits(bits)
            .filter(|e| world.get_entity(*e).is_ok())
            .and_then(|e| entity_detail(world, e))
        {
            Some(d) => send(world, RuntimeEvent::EntityInfo(d)),
            None => send(world, RuntimeEvent::Error(format!("no entity {bits}"))),
        },
        RuntimeCommand::ListResources => {
            let r = game_resources(world);
            send(world, RuntimeEvent::Resources(r));
        }
        RuntimeCommand::SetProperty { key, value } => {
            let parsed = value.trim().parse::<f32>();
            match (key.as_str(), parsed) {
                ("time_scale", Ok(v)) => world.resource_mut::<PlayClock>().time_scale = v.max(0.0),
                ("fixed_step", Ok(v)) if v > 0.0 => {
                    world.insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
                        std::time::Duration::from_secs_f32(v),
                    ));
                    world.resource_mut::<PlayClock>().step = std::time::Duration::from_secs_f32(v);
                }
                _ => send(
                    world,
                    RuntimeEvent::Error(format!("cannot set {key} = {value}")),
                ),
            }
        }
        RuntimeCommand::RequestScreenshot(path) => screenshot(world, path),
        RuntimeCommand::Shutdown => {
            world.write_message(AppExit::Success);
        }
    }
}

fn screenshot(world: &mut World, path: PathBuf) {
    let has_window = world
        .query_filtered::<(), With<bevy::window::PrimaryWindow>>()
        .iter(world)
        .next()
        .is_some();
    if !has_window || !world.contains_resource::<bevy::render::renderer::RenderDevice>() {
        send(
            world,
            RuntimeEvent::Error("screenshots need a windowed runtime".into()),
        );
        return;
    }
    let reply = path.clone();
    world
        .spawn(bevy::render::view::screenshot::Screenshot::primary_window())
        .observe(bevy::render::view::screenshot::save_to_disk(path))
        .observe(
            move |_: On<bevy::render::view::screenshot::ScreenshotCaptured>,
                  link: Option<Res<RuntimeLink>>| {
                if let Some(link) = link {
                    link.send(RuntimeEvent::ScreenshotSaved(reply.clone()));
                }
            },
        );
}

fn report_frame(world: &mut World) {
    let stepping;
    {
        let state = *world.resource::<State<PlayState>>().get();
        let mut st = world.resource_mut::<RuntimeStatus>();
        stepping = std::mem::take(&mut st.stepping);
        if state == PlayState::Playing || stepping {
            st.frame += 1;
        }
    }
    let frame = world.resource::<RuntimeStatus>().frame;
    if stepping {
        send(world, RuntimeEvent::Stepped { frame });
        let mut st = world.resource_mut::<RuntimeStatus>();
        if st.pending_steps == 0
            && let Some(step) = st.restore_step.take()
        {
            world.resource_mut::<PlayClock>().step = step;
        }
    }
    let every = world
        .get_resource::<RuntimeReporting>()
        .map(|r| r.performance_every)
        .unwrap_or(0);
    if every > 0
        && frame > 0
        && frame.is_multiple_of(every as u64)
        && !stepping
        && *world.resource::<State<PlayState>>().get() == PlayState::Playing
    {
        let dt = world.resource::<Time<Real>>().delta_secs();
        let entities = world.entities().count_spawned() as usize;
        let resources = world.resource_entities().iter().count();
        send(
            world,
            RuntimeEvent::Performance {
                frame,
                fps: if dt > 0.0 { 1.0 / dt } else { 0.0 },
                entities,
                resources,
            },
        );
    }
}

/// How often the runtime reports performance (from [`RuntimeDebug`]).
#[derive(Resource, Clone, Copy, Debug, Default)]
pub struct RuntimeReporting {
    pub performance_every: u32,
}

fn report_asset_failures<A: Asset>(
    mut failed: MessageReader<bevy::asset::AssetLoadFailedEvent<A>>,
    link: Option<Res<RuntimeLink>>,
) {
    for f in failed.read() {
        if let Some(link) = &link {
            link.send(RuntimeEvent::AssetError {
                path: f.path.to_string(),
                error: f.error.to_string(),
            });
        }
    }
}

/// The engine plugins a runtime needs without a window or renderer
/// (servers, tests, isolated runtimes). Add `RuntimePlugin` + the game after.
pub fn headless_runtime_plugins(app: &mut App, assets_dir: &std::path::Path) {
    app.add_plugins((
        // 60 Hz when run with `App::run` (headless player); hosts that drive
        // `App::update` themselves ignore the runner.
        MinimalPlugins.set(bevy::app::ScheduleRunnerPlugin::run_loop(
            std::time::Duration::from_secs_f64(1.0 / 60.0),
        )),
        AssetPlugin {
            file_path: assets_dir.display().to_string(),
            ..default()
        },
        TransformPlugin,
        bevy::state::app::StatesPlugin,
        bevy::input::InputPlugin,
        bevy::world_serialization::WorldSerializationPlugin,
    ))
    .init_asset::<Mesh>()
    .init_asset::<StandardMaterial>()
    .init_asset::<Image>();
}

/// Apply a config's runtime-side options (clock, reporting) to an app.
pub fn apply_config(app: &mut App, config: &RuntimeConfig) {
    app.insert_resource(RuntimeReporting {
        performance_every: config.debug.performance_every,
    });
    if let Some(step) = config.fixed_step.filter(|s| *s > 0.0) {
        let d = std::time::Duration::from_secs_f32(step);
        app.insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(d));
        app.world_mut().resource_mut::<PlayClock>().step = d;
    }
}
