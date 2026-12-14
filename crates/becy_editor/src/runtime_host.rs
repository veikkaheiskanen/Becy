//! Becy as the host of game runtimes.
//!
//! ```text
//! RuntimeManager (resource in the editor World)
//!   ├── RuntimeHost #1  Play      · Embedded  → the editor World, isolated by snapshot/restore
//!   ├── RuntimeHost #2  Headless  · World     → its own Bevy App + World on its own thread
//!   └── RuntimeHost #3  Standalone· Process   → the player binary, driven over stdin/stdout
//! ```
//!
//! Every runtime is driven the same way: [`RuntimeCommand`]s in, [`RuntimeEvent`]s
//! out (see `becy_runtime::host`). Play, Simulate, Step and Stop are commands to
//! the *primary* runtime; the debugger inspects any runtime with
//! `ListEntities` / `InspectEntity` / `ListResources`. Bevy runs the game in
//! every case; the host only creates, steers, observes and disposes of it.
//!
//! Backends:
//! * [`Isolation::Embedded`]: the game runs in the editor's World (instant start,
//!   embedded viewport, live inspector edits, separate game window). Isolation is
//!   `runtime_session`'s snapshot/restore. One at a time.
//! * [`Isolation::World`]: a headless Bevy `App` built from `RuntimePlugin` plus
//!   every registered runtime plugin ([`RuntimeAppFactory`]), on its own thread.
//!   Disposable; panics are contained and reported as `Crashed`.
//! * [`Isolation::Process`]: `cargo run -p player` (or a built executable) under
//!   `BECY_RUNTIME_CONTROL=stdio`. Survives editor crashes and vice versa.

use crate::runtime_session::{self as rs, PlaySession, SessionKind};
use crate::state::*;
use becy_runtime::host::{
    self, Isolation, Presentation, RuntimeCommand, RuntimeConfig, RuntimeEvent, RuntimeId,
    RuntimeProfile, RuntimeState,
};
use becy_runtime::host::{EntityDetail, EntitySummary, ReflectedValue};
use becy_runtime::prelude::*;
use becy_runtime::sync::LockExt as _;
use bevy::prelude::*;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};

/// One backend per isolation kind. `world` is the editor World (only the
/// embedded backend touches it).
pub trait RuntimeBackend: Send + Sync + 'static {
    fn send(&mut self, world: &mut World, cmd: RuntimeCommand);
    fn poll(&mut self, world: &mut World) -> Vec<RuntimeEvent>;
    /// Dispose of the runtime (it may finish asynchronously).
    fn shutdown(&mut self, world: &mut World);
}

/// Runtime-side plugins (the game's code) that isolated runtimes are built
/// from. The editor binary registers the game's `Plugin`s here; editor
/// plugins add their runtime halves with `EditorApp::runtime_plugin`.
/// Adds a runtime plugin's systems/resources to a runtime `App`.
pub type RuntimeBuild = Arc<dyn Fn(&mut App) + Send + Sync>;

#[derive(Resource, Default, Clone)]
pub struct RuntimeAppFactory {
    /// (owner, build) in registration order.
    pub builders: Vec<(String, RuntimeBuild)>,
}

impl RuntimeAppFactory {
    pub fn add(
        &mut self,
        owner: impl Into<String>,
        build: impl Fn(&mut App) + Send + Sync + 'static,
    ) {
        self.builders.push((owner.into(), Arc::new(build)));
    }
}

/// First argument that turns an editor binary into a game runtime
/// (`becy --becy-runtime <scene>`; see `becy_runtime::standalone`).
pub const RUNTIME_FLAG: &str = "--becy-runtime";

/// An executable that runs this project's game as a standalone runtime
/// (the editor binary itself, with [`RUNTIME_FLAG`]). Known → Play in a game
/// window is a separate process with its own World; unknown (tests, other
/// front-ends) → it falls back to the embedded runtime.
#[derive(Resource, Clone, Debug)]
pub struct RuntimeExecutable {
    pub path: PathBuf,
    pub args: Vec<String>,
    /// Extra environment for every launch (e.g. `BECY_HEADLESS=1` on CI).
    pub env: Vec<(String, String)>,
}

pub fn set_runtime_executable(app: &mut App, path: Option<PathBuf>) {
    if let Some(path) = path {
        app.insert_resource(RuntimeExecutable {
            path,
            args: vec![RUNTIME_FLAG.to_string()],
            env: Vec::new(),
        });
    }
}

/// The config Play uses: in a game window with a runtime executable, the
/// game runs as its own process (own World, own window, crash-isolated);
/// otherwise in the editor viewport (embedded).
pub fn play_config(world: &World) -> RuntimeConfig {
    let in_window = world
        .get_resource::<crate::game_window::GameWindow>()
        .is_some_and(|w| w.enabled);
    match (in_window, world.get_resource::<RuntimeExecutable>()) {
        (true, Some(exe)) => {
            let name = world
                .get_resource::<becy_runtime::project::ProjectSettings>()
                .map(|p| p.project.name.clone())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| "Game".into());
            RuntimeConfig {
                executable: Some(exe.path.clone()),
                args: exe.args.clone(),
                env: std::iter::once(("BECY_WINDOW_TITLE".to_string(), format!("{name} — Play")))
                    .chain(exe.env.iter().cloned())
                    .collect(),
                ..RuntimeConfig::play_in_window()
            }
        }
        _ => RuntimeConfig::play(),
    }
}

/// The primary runtime as a transport state for the toolbar and status
/// bar: Edit (no runtime), Playing or Paused — whatever its isolation.
pub fn transport_state(world: &World) -> PlayState {
    match primary_state(world) {
        Some(RuntimeState::Running) => PlayState::Playing,
        Some(RuntimeState::Paused | RuntimeState::Ready | RuntimeState::Created) => {
            PlayState::Paused
        }
        _ => PlayState::Edit,
    }
}

/// The primary runtime's lifecycle state (`None` = no runtime: Edit).
pub fn primary_state(world: &World) -> Option<RuntimeState> {
    world
        .resource::<RuntimeManager>()
        .primary()
        .map(|h| h.state.clone())
}

/// `app.register_runtime_plugin("game", |app| { app.add_plugins(GamePlugin); })`.
pub trait RuntimeAppExt {
    fn register_runtime_plugin(
        &mut self,
        owner: &str,
        build: impl Fn(&mut App) + Send + Sync + 'static,
    ) -> &mut Self;
}

impl RuntimeAppExt for App {
    fn register_runtime_plugin(
        &mut self,
        owner: &str,
        build: impl Fn(&mut App) + Send + Sync + 'static,
    ) -> &mut Self {
        self.world_mut()
            .get_resource_or_insert_with(RuntimeAppFactory::default)
            .add(owner, build);
        self
    }
}

/// Written for every event a runtime reports.
#[derive(Message, Clone, Debug)]
pub struct RuntimeEventMessage {
    pub runtime: RuntimeId,
    pub event: RuntimeEvent,
}

/// One runtime and what the host knows about it.
pub struct RuntimeHost {
    pub id: RuntimeId,
    pub config: RuntimeConfig,
    pub state: RuntimeState,
    /// Latest reported gameplay frame.
    pub frame: u64,
    /// Recent events (newest last).
    pub events: VecDeque<RuntimeEvent>,
    /// Latest replies to inspection commands.
    pub entities: Vec<EntitySummary>,
    pub inspected: Option<EntityDetail>,
    pub resources: Vec<ReflectedValue>,
    /// Latest performance sample: fps, entity count, resource count.
    pub performance: Option<(f32, usize, usize)>,
    /// Diagnostics: a fresh id per runtime instance (never reused, unlike
    /// slots), the runtime's World id, and when it was created/started.
    pub session: u64,
    pub world_id: Option<String>,
    pub created_at: std::time::Instant,
    pub started_at: Option<std::time::Instant>,
    backend: Box<dyn RuntimeBackend>,
}

const EVENT_HISTORY: usize = 256;

impl RuntimeHost {
    fn record(&mut self, ev: &RuntimeEvent) {
        if let Some(next) = ev.state_change() {
            // A crash/failure is final; a later `Exited` doesn't hide it.
            if !matches!(
                self.state,
                RuntimeState::Crashed(_) | RuntimeState::Failed(_)
            ) {
                self.state = next;
            }
        }
        match ev {
            RuntimeEvent::Stepped { frame } | RuntimeEvent::Performance { frame, .. } => {
                self.frame = *frame
            }
            _ => {}
        }
        match ev {
            RuntimeEvent::Entities(list) => self.entities = list.clone(),
            RuntimeEvent::EntityInfo(d) => self.inspected = Some(d.clone()),
            RuntimeEvent::Resources(r) => self.resources = r.clone(),
            RuntimeEvent::Performance {
                fps,
                entities,
                resources,
                ..
            } => self.performance = Some((*fps, *entities, *resources)),
            RuntimeEvent::Initialized { world } => self.world_id = Some(world.clone()),
            RuntimeEvent::Started => self.started_at = Some(std::time::Instant::now()),
            _ => {}
        }
        // Inspection replies and performance samples are state, not history.
        if !matches!(
            ev,
            RuntimeEvent::Entities(_)
                | RuntimeEvent::EntityInfo(_)
                | RuntimeEvent::Resources(_)
                | RuntimeEvent::Performance { .. }
        ) {
            if self.events.len() == EVENT_HISTORY {
                self.events.pop_front();
            }
            self.events.push_back(ev.clone());
        }
    }
    pub fn isolation(&self) -> Isolation {
        self.config.isolation
    }
}

/// All runtimes of this editor. The *primary* runtime is the one Play /
/// Simulate / Pause / Step / Stop act on.
#[derive(Resource, Default)]
pub struct RuntimeManager {
    hosts: Vec<RuntimeHost>,
    next_id: u32,
    pub primary: Option<RuntimeId>,
    /// Crashes and failed starts (kept after the runtime is destroyed; newest last).
    pub failures: VecDeque<(RuntimeId, String)>,
}

impl RuntimeManager {
    pub fn hosts(&self) -> &[RuntimeHost] {
        &self.hosts
    }
    pub fn get(&self, id: RuntimeId) -> Option<&RuntimeHost> {
        self.hosts.iter().find(|h| h.id == id)
    }
    pub fn get_mut(&mut self, id: RuntimeId) -> Option<&mut RuntimeHost> {
        self.hosts.iter_mut().find(|h| h.id == id)
    }
    pub fn primary(&self) -> Option<&RuntimeHost> {
        self.primary.and_then(|id| self.get(id))
    }
    /// The primary runtime's config: the one place editor code asks "what is
    /// the game doing?" (instead of checking Play vs Simulate itself).
    pub fn primary_config(&self) -> Option<&RuntimeConfig> {
        self.primary().map(|h| &h.config)
    }
    /// The primary runtime runs with this profile.
    pub fn primary_is(&self, profile: RuntimeProfile) -> bool {
        self.primary_config().is_some_and(|c| c.profile == profile)
    }
    /// The game should be seen through its own camera (Play), not the editor
    /// camera (Edit, Simulate). `user_allows` = the toolbar's "Game camera".
    pub fn shows_game_camera(&self, user_allows: bool) -> bool {
        user_allows
            && self
                .primary_config()
                .is_some_and(|c| c.use_game_camera && c.presentation != Presentation::Headless)
    }
    /// Keyboard/mouse/gamepad reach gameplay (always outside a runtime, so
    /// the editor's own input actions keep working).
    pub fn game_input(&self) -> bool {
        self.primary_config().is_none_or(|c| c.game_input)
    }
    /// Editor tools (select/move/…) act in the viewport while the game runs
    /// in the editor view (Simulate) — not while it shows the game camera.
    pub fn editor_view(&self) -> bool {
        self.primary_config().is_none_or(|c| !c.use_game_camera)
    }
    pub fn len(&self) -> usize {
        self.hosts.len()
    }
    pub fn is_empty(&self) -> bool {
        self.hosts.is_empty()
    }
}

pub fn plugin(app: &mut App) {
    app.init_resource::<RuntimeManager>()
        .init_resource::<RuntimeAppFactory>()
        .add_message::<RuntimeEventMessage>()
        .add_systems(Update, poll_runtimes);
}

// ------------------------------------------------------------------ lifecycle API

/// Create a runtime from a config. It initializes (loads its scene) and, with
/// `config.autostart`, starts. Returns its id.
pub fn create(world: &mut World, config: RuntimeConfig) -> Result<RuntimeId, String> {
    let id = RuntimeId(world.resource::<RuntimeManager>().next_id + 1);
    let backend: Box<dyn RuntimeBackend> = match config.isolation {
        Isolation::Embedded => {
            let busy = world
                .resource::<RuntimeManager>()
                .hosts
                .iter()
                .any(|h| h.isolation() == Isolation::Embedded);
            if busy || world.contains_resource::<PlaySession>() {
                return Err("The editor World already hosts a runtime (Stop it first)".into());
            }
            Box::new(EmbeddedBackend::new(&config, format!("{:?}", world.id())))
        }
        Isolation::World => Box::new(WorldBackend::spawn(world, id, &config)?),
        Isolation::Process => Box::new(ProcessBackend::spawn(world, id, &config)?),
    };
    let session = {
        let (hi, lo) = uuid::Uuid::new_v4().as_u64_pair();
        hi ^ lo
    };
    let mut mgr = world.resource_mut::<RuntimeManager>();
    mgr.next_id = id.0;
    mgr.hosts.push(RuntimeHost {
        session,
        world_id: None,
        created_at: std::time::Instant::now(),
        started_at: None,
        id,
        state: RuntimeState::Created,
        frame: 0,
        events: VecDeque::new(),
        entities: Vec::new(),
        inspected: None,
        resources: Vec::new(),
        performance: None,
        backend,
        config: config.clone(),
    });
    log(world).push(
        LogLevel::Info,
        "runtime",
        format!(
            "Runtime {id} Created — {} · session {session:016x}",
            config.describe()
        ),
    );
    if config.autostart {
        command(world, id, RuntimeCommand::Start);
    }
    Ok(id)
}

/// Send a command to a runtime.
pub fn command(world: &mut World, id: RuntimeId, cmd: RuntimeCommand) {
    with_host(world, id, |world, host| host.backend.send(world, cmd));
    // Embedded runtimes answer synchronously: make the reply visible now.
    poll(world, Some(id));
}

/// Stop (GameStop) and dispose of a runtime. The editor stays as it was.
pub fn destroy(world: &mut World, id: RuntimeId) {
    let Some(idx) = world
        .resource::<RuntimeManager>()
        .hosts
        .iter()
        .position(|h| h.id == id)
    else {
        return;
    };
    let mut host = world.resource_mut::<RuntimeManager>().hosts.remove(idx);
    host.backend.shutdown(world);
    let mut mgr = world.resource_mut::<RuntimeManager>();
    if mgr.primary == Some(id) {
        mgr.primary = None;
    }
    log(world).push(LogLevel::Info, "runtime", format!("Runtime {id} Destroyed"));
}

/// Stop a runtime (it runs `GameStop`) and dispose of it now. Embedded
/// runtimes restore the editor World synchronously; isolated ones finish
/// shutting down on their own thread/process.
pub fn stop_and_destroy(world: &mut World, id: RuntimeId) {
    command(world, id, RuntimeCommand::Stop);
    destroy(world, id);
}

/// Destroy every runtime (editor shutdown, project switch).
pub fn destroy_all(world: &mut World) {
    let ids: Vec<RuntimeId> = world
        .resource::<RuntimeManager>()
        .hosts
        .iter()
        .map(|h| h.id)
        .collect();
    for id in ids {
        destroy(world, id);
    }
}

/// The primary runtime's id, if one exists.
pub fn primary(world: &World) -> Option<RuntimeId> {
    world.resource::<RuntimeManager>().primary
}

/// Create the primary runtime (Play / Simulate / Step from Edit).
pub fn create_primary(world: &mut World, config: RuntimeConfig) -> Result<RuntimeId, String> {
    let id = create(world, config)?;
    world.resource_mut::<RuntimeManager>().primary = Some(id);
    Ok(id)
}

/// Let input reach the primary runtime's gameplay (Simulate's 🎮 toggle).
pub fn set_primary_game_input(world: &mut World, on: bool) {
    let Some(id) = primary(world) else { return };
    if let Some(h) = world.resource_mut::<RuntimeManager>().get_mut(id) {
        h.config.game_input = on;
    }
    if let Some(mut s) = world.get_resource_mut::<PlaySession>() {
        s.game_input = on;
    }
}

/// Switch the primary embedded runtime between Play and Simulate live.
pub fn set_primary_profile(world: &mut World, config: RuntimeConfig) {
    let Some(id) = primary(world) else { return };
    if let Some(h) = world.resource_mut::<RuntimeManager>().get_mut(id) {
        h.config.profile = config.profile;
        h.config.game_input = config.game_input;
        h.config.use_game_camera = config.use_game_camera;
    }
    if let Some(mut s) = world.get_resource_mut::<PlaySession>() {
        s.kind = session_kind(&config);
    }
}

fn with_host(world: &mut World, id: RuntimeId, f: impl FnOnce(&mut World, &mut RuntimeHost)) {
    let Some(idx) = world
        .resource::<RuntimeManager>()
        .hosts
        .iter()
        .position(|h| h.id == id)
    else {
        return;
    };
    // Take the host out so the backend can borrow the World mutably.
    let mut host = world.resource_mut::<RuntimeManager>().hosts.remove(idx);
    f(world, &mut host);
    let mut mgr = world.resource_mut::<RuntimeManager>();
    let idx = idx.min(mgr.hosts.len());
    mgr.hosts.insert(idx, host);
}

fn log(world: &World) -> ConsoleLog {
    world.resource::<ConsoleLog>().clone()
}

/// Drain events from every runtime (each frame).
pub fn poll_runtimes(world: &mut World) {
    poll(world, None);
}

fn poll(world: &mut World, only: Option<RuntimeId>) {
    let ids: Vec<RuntimeId> = world
        .resource::<RuntimeManager>()
        .hosts
        .iter()
        .map(|h| h.id)
        .filter(|id| only.is_none_or(|o| o == *id))
        .collect();
    for id in ids {
        let mut events = Vec::new();
        let mut ended_embedded = false;
        let mut ended_primary = false;
        let is_primary = world.resource::<RuntimeManager>().primary == Some(id);
        with_host(world, id, |world, host| {
            events = host.backend.poll(world);
            for ev in &events {
                host.record(ev);
            }
            ended_embedded = host.isolation() == Isolation::Embedded && host.state.is_terminal();
            // The primary runtime's window closed, it exited or crashed: the
            // editor is back in Edit. (Other runtimes stay listed so their
            // state can be read.)
            ended_primary = is_primary
                && host.state.is_terminal()
                && events.iter().any(|e| {
                    matches!(
                        e,
                        RuntimeEvent::Exited { .. }
                            | RuntimeEvent::Panic(_)
                            | RuntimeEvent::InitFailed(_)
                    )
                });
        });
        let log = log(world);
        for ev in &events {
            match ev {
                RuntimeEvent::Panic(m) => log.error(format!("Runtime {id} crashed: {m}")),
                RuntimeEvent::InitFailed(m) => {
                    log.error(format!("Runtime {id} failed to start: {m}"))
                }
                RuntimeEvent::Exited { code: Some(c) } if *c != 0 => {
                    log.error(format!("Runtime {id} exited with code {c}"))
                }
                RuntimeEvent::Error(m) => log.warn(format!("Runtime {id}: {m}")),
                RuntimeEvent::AssetError { path, error } => {
                    log.warn(format!("Runtime {id}: asset {path}: {error}"))
                }
                RuntimeEvent::Entities(_)
                | RuntimeEvent::EntityInfo(_)
                | RuntimeEvent::Resources(_)
                | RuntimeEvent::Performance { .. } => {}
                other => match lifecycle_label(other) {
                    Some(label) => {
                        log.push(LogLevel::Info, "runtime", format!("Runtime {id} {label}"))
                    }
                    None => log.push(
                        LogLevel::Debug,
                        "runtime",
                        format!("Runtime {id}: {other:?}"),
                    ),
                },
            }
        }
        let failures: Vec<String> = events
            .iter()
            .filter_map(|e| match e {
                RuntimeEvent::Panic(m) => Some(format!("crashed: {m}")),
                RuntimeEvent::InitFailed(m) => Some(format!("failed to start: {m}")),
                RuntimeEvent::Exited { code: Some(c) } if *c != 0 => {
                    Some(format!("exited with code {c}"))
                }
                _ => None,
            })
            .collect();
        if !failures.is_empty() {
            let mut mgr = world.resource_mut::<RuntimeManager>();
            for f in failures {
                if mgr.failures.len() == 32 {
                    mgr.failures.pop_front();
                }
                mgr.failures.push_back((id, f));
            }
        }
        if !events.is_empty() {
            world.write_message_batch(
                events
                    .into_iter()
                    .map(|event| RuntimeEventMessage { runtime: id, event }),
            );
        }
        // An embedded session that ended (Stop, or ended by other code) is
        // gone: the editor World is the editor's again.
        if ended_embedded || ended_primary {
            destroy(world, id);
        }
    }
}

/// Lifecycle events as log lines ("Runtime #1 Started").
fn lifecycle_label(ev: &RuntimeEvent) -> Option<String> {
    Some(match ev {
        RuntimeEvent::Initialized { world } => format!("Initialized (World {world})"),
        RuntimeEvent::SceneLoaded { path, entities } => {
            format!("Scene Loaded: {} ({entities} objects)", path.display())
        }
        RuntimeEvent::Ready { .. } => "Ready".into(),
        RuntimeEvent::Started => "Started".into(),
        RuntimeEvent::Paused => "Paused".into(),
        RuntimeEvent::Resumed => "Resumed".into(),
        RuntimeEvent::Stepped { frame } => format!("Stepped (frame {frame})"),
        RuntimeEvent::Stopped => "Stopped".into(),
        RuntimeEvent::Exited { code } => format!(
            "Exited ({})",
            code.map(|c| c.to_string()).unwrap_or_else(|| "ok".into())
        ),
        _ => return None,
    })
}

// ------------------------------------------------------------------ embedded backend

fn session_kind(config: &RuntimeConfig) -> SessionKind {
    match config.profile {
        RuntimeProfile::Simulate | RuntimeProfile::EditorPreview => SessionKind::Simulate,
        _ => SessionKind::Play,
    }
}

/// The game in the editor's World. Isolation = `runtime_session`
/// (snapshot of the scene, of game resources and of the entity set; virtual
/// time; GameStart/GameStop), exactly as Play has always worked.
struct EmbeddedBackend {
    kind: SessionKind,
    game_input: bool,
    pending: Vec<RuntimeEvent>,
    steps_left: u32,
    began: bool,
    /// Frame step to restore after a fixed step.
    restore_step: Option<std::time::Duration>,
    last_perf: u64,
}

impl EmbeddedBackend {
    fn new(config: &RuntimeConfig, editor_world: String) -> Self {
        Self {
            kind: session_kind(config),
            game_input: config.game_input,
            pending: vec![
                RuntimeEvent::Initialized {
                    world: editor_world,
                },
                RuntimeEvent::Ready {
                    scene: config.scene.clone(),
                },
            ],
            steps_left: 0,
            began: false,
            restore_step: None,
            last_perf: 0,
        }
    }
    fn begin(&mut self, world: &mut World, kind: SessionKind) {
        if !world.contains_resource::<PlaySession>() {
            rs::begin(world, kind);
            if kind == SessionKind::Simulate {
                world.resource_mut::<PlaySession>().game_input = self.game_input;
            }
            self.began = true;
            self.pending.push(RuntimeEvent::Started);
        }
    }
    fn end(&mut self, world: &mut World) {
        if world.contains_resource::<PlaySession>()
            && let Err(e) = rs::end(world)
        {
            log(world).error(format!("Failed to restore scene after play: {e}"));
            self.pending
                .push(RuntimeEvent::Error(format!("restore: {e}")));
        }
        world
            .resource_mut::<NextState<PlayState>>()
            .set(PlayState::Edit);
        self.steps_left = 0;
        if self.began {
            self.began = false;
            self.pending.push(RuntimeEvent::Stopped);
        }
    }
    fn frame(world: &World) -> u64 {
        world
            .get_resource::<PlaySession>()
            .map(|s| s.frames)
            .unwrap_or(0)
    }
}

impl RuntimeBackend for EmbeddedBackend {
    fn send(&mut self, world: &mut World, cmd: RuntimeCommand) {
        match cmd {
            RuntimeCommand::Start => {
                let was_running = world.contains_resource::<PlaySession>();
                self.begin(world, self.kind);
                world
                    .resource_mut::<NextState<PlayState>>()
                    .set(PlayState::Playing);
                if was_running {
                    self.pending.push(RuntimeEvent::Resumed);
                }
            }
            RuntimeCommand::Resume => {
                if world.contains_resource::<PlaySession>() {
                    world
                        .resource_mut::<NextState<PlayState>>()
                        .set(PlayState::Playing);
                    self.pending.push(RuntimeEvent::Resumed);
                }
            }
            RuntimeCommand::Pause => {
                if world.contains_resource::<PlaySession>() {
                    world
                        .resource_mut::<NextState<PlayState>>()
                        .set(PlayState::Paused);
                    self.pending.push(RuntimeEvent::Paused);
                }
            }
            RuntimeCommand::Step(n) => {
                // Step from Edit enters Play, paused.
                self.begin(world, SessionKind::Play);
                world
                    .resource_mut::<NextState<PlayState>>()
                    .set(PlayState::Paused);
                world.resource_mut::<StepRequest>().request();
                self.steps_left = n.max(1) - 1;
                let frame = Self::frame(world) + 1;
                self.pending.push(RuntimeEvent::Stepped { frame });
            }
            RuntimeCommand::StepFixed(n) => {
                let fixed = world.resource::<Time<Fixed>>().timestep();
                let previous = world.resource::<PlayClock>().step;
                self.restore_step.get_or_insert(previous);
                world.resource_mut::<PlayClock>().step = fixed;
                self.send(world, RuntimeCommand::Step(n));
            }
            RuntimeCommand::Stop | RuntimeCommand::Shutdown => {
                if let Some(step) = self.restore_step.take() {
                    world.resource_mut::<PlayClock>().step = step;
                }
                self.end(world)
            }
            RuntimeCommand::Reset => {
                self.end(world);
                self.begin(world, self.kind);
                world
                    .resource_mut::<NextState<PlayState>>()
                    .set(PlayState::Playing);
            }
            RuntimeCommand::LoadScene(path) => {
                // The editor World's scene is the authored scene; open it from the editor instead.
                self.pending.push(RuntimeEvent::Error(format!(
                    "cannot load {} into the editor World during play",
                    path.display()
                )));
            }
            RuntimeCommand::SpawnEntity { name, translation } => {
                // A runtime spawn: removed on Stop like any game spawn.
                let e = world
                    .spawn((
                        Name::new(name),
                        Transform::from_translation(Vec3::from_array(translation)),
                        Visibility::default(),
                    ))
                    .id();
                self.pending.push(RuntimeEvent::EntityCreated(e.to_bits()));
            }
            RuntimeCommand::DestroyEntity(bits) => match Entity::try_from_bits(bits)
                .filter(|e| rs::categorize(world, *e) == rs::EntityCategory::Runtime)
            {
                Some(e) => {
                    world.despawn(e);
                    self.pending.push(RuntimeEvent::EntityDestroyed(bits));
                }
                None => self.pending.push(RuntimeEvent::Error(format!(
                    "{bits} is not a runtime entity"
                ))),
            },
            RuntimeCommand::ListEntities => {
                let list = runtime_view(world);
                self.pending.push(RuntimeEvent::Entities(list));
            }
            RuntimeCommand::InspectEntity(bits) => match Entity::try_from_bits(bits)
                .filter(|e| world.get_entity(*e).is_ok())
                .and_then(|e| host::entity_detail(world, e))
            {
                Some(d) => self.pending.push(RuntimeEvent::EntityInfo(d)),
                None => self
                    .pending
                    .push(RuntimeEvent::Error(format!("no entity {bits}"))),
            },
            RuntimeCommand::ListResources => {
                let r = host::game_resources(world);
                self.pending.push(RuntimeEvent::Resources(r));
            }
            RuntimeCommand::SetProperty { key, value } => {
                match (key.as_str(), value.trim().parse::<f32>()) {
                    ("time_scale", Ok(v)) => {
                        world.resource_mut::<PlayClock>().time_scale = v.max(0.0)
                    }
                    ("fixed_step", Ok(v)) if v > 0.0 => {
                        world.resource_mut::<PlayClock>().step =
                            std::time::Duration::from_secs_f32(v)
                    }
                    _ => self
                        .pending
                        .push(RuntimeEvent::Error(format!("cannot set {key} = {value}"))),
                }
            }
            RuntimeCommand::RequestScreenshot(_) => {
                self.pending.push(RuntimeEvent::Error("screenshots of the embedded runtime: use Play in a game window or a process runtime".into()));
            }
        }
    }

    fn poll(&mut self, world: &mut World) -> Vec<RuntimeEvent> {
        // Multi-tick steps: one tick per frame.
        if self.steps_left > 0
            && world.contains_resource::<PlaySession>()
            && !world.resource::<StepRequest>().requested
        {
            self.steps_left -= 1;
            world.resource_mut::<StepRequest>().request();
            let frame = Self::frame(world) + 1;
            self.pending.push(RuntimeEvent::Stepped { frame });
        }
        // Fixed steps done: back to the normal frame step.
        if self.steps_left == 0
            && self.restore_step.is_some()
            && !world.resource::<StepRequest>().requested
        {
            world.resource_mut::<PlayClock>().step = self.restore_step.take().unwrap();
        }
        // Performance samples, like isolated runtimes send.
        if let Some(s) = world.get_resource::<PlaySession>()
            && s.frames >= self.last_perf + 60
        {
            self.last_perf = s.frames;
            let fps = world.resource::<Time<Real>>().delta_secs();
            let resources = world.resource_entities().iter().count();
            self.pending.push(RuntimeEvent::Performance {
                frame: s.frames,
                fps: if fps > 0.0 { 1.0 / fps } else { 0.0 },
                entities: runtime_view_count(world),
                resources,
            });
        }
        // The session was ended by other code (e.g. a scene reload): report it.
        if self.began && !world.contains_resource::<PlaySession>() {
            self.began = false;
            self.pending.push(RuntimeEvent::Stopped);
        }
        std::mem::take(&mut self.pending)
    }

    fn shutdown(&mut self, world: &mut World) {
        self.end(world);
    }
}

fn runtime_view_count(world: &World) -> usize {
    world
        .iter_entities()
        .filter(|e| {
            matches!(
                rs::categorize(world, e.id()),
                rs::EntityCategory::Scene | rs::EntityCategory::Runtime
            )
        })
        .count()
}

/// What the game sees of the editor World: scene objects + runtime spawns.
fn runtime_view(world: &mut World) -> Vec<EntitySummary> {
    let ids: Vec<Entity> = world.iter_entities().map(|e| e.id()).collect();
    let keep: std::collections::HashSet<Entity> = ids
        .into_iter()
        .filter(|e| {
            matches!(
                rs::categorize(world, *e),
                rs::EntityCategory::Scene | rs::EntityCategory::Runtime
            )
        })
        .collect();
    host::entity_summaries(world, |e| keep.contains(&e))
}

// ------------------------------------------------------------------ isolated World backend

/// Thread-name prefix of isolated World runtimes (`becy-runtime-<id>`).
pub const RUNTIME_THREAD_PREFIX: &str = "becy-runtime-";

/// A headless Bevy app with its own World on its own thread.
struct WorldBackend {
    cmd_tx: Option<Sender<RuntimeCommand>>,
    evt_rx: Mutex<Receiver<RuntimeEvent>>,
    thread: Option<std::thread::JoinHandle<()>>,
    exited: bool,
}

fn assets_dir(world: &World, config: &RuntimeConfig) -> PathBuf {
    config.assets_dir.clone().unwrap_or_else(|| {
        world
            .resource::<EditorDocument>()
            .project_root
            .join("assets")
    })
}

fn scene_for(world: &World, config: &RuntimeConfig) -> Option<PathBuf> {
    config.scene.clone().or_else(|| {
        Some(world.resource::<EditorDocument>().scene_path.clone()).filter(|p| p.exists())
    })
}

/// The scene a runtime without `config.scene` gets: the editor's *current*
/// scene (all open scenes, unsaved edits included), as RON. Nothing is
/// written to the user's scene files.
fn editor_scene_text(world: &mut World, config: &RuntimeConfig) -> Result<Option<String>, String> {
    if config.scene.is_some() {
        return Ok(None);
    }
    runtime_scene_text(world).map(Some)
}

/// Editor crates' types (`becy_editor`, `*_editor`) never ship, so a runtime
/// doesn't have them registered.
pub fn is_editor_type(type_path: &str) -> bool {
    let krate = type_path.split("::").next().unwrap_or("");
    krate == "becy_editor" || krate.ends_with("_editor")
}

/// The editor's current scene as a runtime sees it: every scene object,
/// minus editor-only components (scene membership, …), as RON.
pub fn runtime_scene_text(world: &mut World) -> Result<String, String> {
    let mut snapshot = becy_runtime::snapshot_scene(world);
    if let Some(meta) = world.get_resource::<becy_runtime::SceneMetadata>() {
        snapshot.resources.push(Box::new(meta.clone()));
    }
    for e in &mut snapshot.entities {
        e.components
            .retain(|c| !is_editor_type(c.reflect_type_path()));
    }
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    becy_runtime::scene_io::strip_unserializable(&mut snapshot, &registry);
    snapshot.serialize(&registry).map_err(|e| e.to_string())
}

impl WorldBackend {
    fn spawn(world: &mut World, id: RuntimeId, config: &RuntimeConfig) -> Result<Self, String> {
        let factory = world
            .get_resource::<RuntimeAppFactory>()
            .cloned()
            .unwrap_or_default();
        let assets_dir = assets_dir(world, config);
        let scene_text = editor_scene_text(world, config)?;
        let scene = scene_for(world, config);
        let config = config.clone();
        let (cmd_tx, cmd_rx) = std::sync::mpsc::channel();
        let (evt_tx, evt_rx) = std::sync::mpsc::channel();
        let thread = std::thread::Builder::new()
            // The name tags this runtime's log lines in the Console.
            .name(format!("{RUNTIME_THREAD_PREFIX}{}", id.0))
            .spawn(move || {
                let report = evt_tx.clone();
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    run_world_runtime(
                        config, factory, assets_dir, scene, scene_text, cmd_rx, evt_tx,
                    )
                }));
                if let Err(p) = result {
                    let _ = report.send(RuntimeEvent::Panic(crate::plugins::panic_message(
                        p.as_ref(),
                    )));
                }
                let _ = report.send(RuntimeEvent::Exited { code: None });
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            cmd_tx: Some(cmd_tx),
            evt_rx: Mutex::new(evt_rx),
            thread: Some(thread),
            exited: false,
        })
    }
}

fn run_world_runtime(
    config: RuntimeConfig,
    factory: RuntimeAppFactory,
    assets_dir: PathBuf,
    scene: Option<PathBuf>,
    scene_text: Option<String>,
    cmd_rx: Receiver<RuntimeCommand>,
    evt_tx: Sender<RuntimeEvent>,
) {
    let mut app = App::new();
    host::headless_runtime_plugins(&mut app, &assets_dir);
    // Project settings before RuntimePlugin, so it doesn't fall back to defaults.
    if let Ok(settings) = becy_runtime::project::ProjectSettings::load(&assets_dir) {
        app.insert_resource(settings);
    }
    app.insert_resource(becy_runtime::assets::load_manifest(&assets_dir))
        .add_plugins(becy_runtime::RuntimePlugin);
    for (_, build) in &factory.builders {
        build(&mut app);
    }
    app.add_plugins(host::RuntimeControlPlugin)
        .insert_resource(host::RuntimeLink::new(cmd_rx, evt_tx))
        // The host sends Start itself (config.autostart), like for processes.
        .insert_resource(host::RuntimeBoot {
            scene,
            scene_text,
            assets_dir,
            autostart: false,
        });
    host::apply_config(&mut app, &config);
    app.finish();
    app.cleanup();
    // Run every system on this runtime's own thread: deterministic, and its
    // logs are attributable (the multi-threaded executor would share the
    // editor's task pools).
    for (_, schedule) in app
        .world_mut()
        .resource_mut::<bevy::ecs::schedule::Schedules>()
        .iter_mut()
    {
        schedule.set_executor(bevy::ecs::schedule::SingleThreadedExecutor::new());
    }
    let frame_time = config
        .max_fps
        .filter(|f| *f > 0.0)
        .map(|f| std::time::Duration::from_secs_f32(1.0 / f));
    loop {
        let t = std::time::Instant::now();
        app.update();
        if app.should_exit().is_some() {
            break;
        }
        let running = *app.world().resource::<State<PlayState>>().get() == PlayState::Playing;
        match frame_time {
            Some(ft) => std::thread::sleep(ft.saturating_sub(t.elapsed())),
            // Uncapped: idle politely while nothing simulates.
            None if !running => std::thread::sleep(std::time::Duration::from_millis(2)),
            None => {}
        }
    }
}

impl RuntimeBackend for WorldBackend {
    fn send(&mut self, _world: &mut World, cmd: RuntimeCommand) {
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.send(cmd);
        }
    }
    fn poll(&mut self, _world: &mut World) -> Vec<RuntimeEvent> {
        let rx = self.evt_rx.lock_ok();
        let mut out = Vec::new();
        loop {
            match rx.try_recv() {
                Ok(ev) => out.push(ev),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if !self.exited {
                        self.exited = true;
                    }
                    break;
                }
            }
        }
        out
    }
    fn shutdown(&mut self, _world: &mut World) {
        if let Some(tx) = self.cmd_tx.take() {
            let _ = tx.send(RuntimeCommand::Stop);
            let _ = tx.send(RuntimeCommand::Shutdown);
        }
        // Not joined: a runaway game must not freeze the editor. The thread
        // ends at its next frame (Shutdown, or the dropped channel).
        self.thread.take();
    }
}

// ------------------------------------------------------------------ process backend

/// The player binary under host control.
struct ProcessBackend {
    stdin: Option<std::process::ChildStdin>,
    child: Arc<Mutex<std::process::Child>>,
    evt_rx: Mutex<Receiver<RuntimeEvent>>,
}

impl ProcessBackend {
    fn spawn(world: &mut World, id: RuntimeId, config: &RuntimeConfig) -> Result<Self, String> {
        use std::process::{Command, Stdio};
        let root = world.resource::<EditorDocument>().project_root.clone();
        let assets = assets_dir(world, config);
        // The editor's current scene goes to Library/runtime/ (not to the
        // user's scene file); the player is told where the assets are.
        let mut temp_scene = None;
        let scene = match editor_scene_text(world, config)? {
            Some(text) => {
                let dir = root.join("Library/runtime");
                std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
                let path = dir.join(format!("runtime_{}.scn.ron", id.0));
                std::fs::write(&path, text).map_err(|e| e.to_string())?;
                temp_scene = Some(path.clone());
                path
            }
            None => scene_for(world, config).ok_or("No scene to run")?,
        };
        let mut cmd = match &config.executable {
            Some(exe) => {
                let mut c = Command::new(exe);
                c.args(&config.args);
                c
            }
            None => {
                let mut c = Command::new("cargo");
                c.args(["run", "-q", "-p", "player"]);
                if config.build_profile != "dev" && !config.build_profile.is_empty() {
                    c.args(["--profile", &config.build_profile]);
                }
                if !config.features.is_empty() {
                    c.args(["--features", &config.features.join(",")]);
                }
                c.arg("--");
                c
            }
        };
        cmd.arg(&scene)
            .current_dir(&root)
            .env(host::CONTROL_ENV, "stdio")
            .env(host::ASSETS_DIR_ENV, &assets)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if config.presentation == Presentation::Headless {
            cmd.env(host::HEADLESS_ENV, "1");
        }
        for (k, v) in &config.env {
            cmd.env(k, v);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("could not start the player: {e}"))?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let (evt_tx, evt_rx) = std::sync::mpsc::channel();
        let log = world.resource::<ConsoleLog>().clone();
        if let Some(out) = stdout {
            let (tx, log) = (evt_tx.clone(), log.clone());
            std::thread::spawn(move || {
                use std::io::BufRead;
                for line in std::io::BufReader::new(out).lines().map_while(Result::ok) {
                    match host::decode_event_line(&line) {
                        Some(Ok(ev)) => {
                            let _ = tx.send(ev);
                        }
                        Some(Err(e)) => log.warn(format!("runtime protocol: {e}: {line}")),
                        None => log.push_runtime(id.0, LogLevel::Info, "game", line),
                    }
                }
            });
        }
        if let Some(err) = stderr {
            std::thread::spawn(move || {
                use std::io::BufRead;
                for line in std::io::BufReader::new(err).lines().map_while(Result::ok) {
                    let level = if line.contains("ERROR") || line.contains("panicked") {
                        LogLevel::Error
                    } else if line.contains("WARN") {
                        LogLevel::Warn
                    } else {
                        LogLevel::Info
                    };
                    log.push_runtime(id.0, level, "game", line);
                }
            });
        }
        let child = Arc::new(Mutex::new(child));
        {
            let child = child.clone();
            std::thread::spawn(move || {
                loop {
                    let status = child.lock_ok().try_wait();
                    match status {
                        Ok(Some(s)) => {
                            let _ = evt_tx.send(RuntimeEvent::Exited { code: s.code() });
                            break;
                        }
                        Ok(None) => std::thread::sleep(std::time::Duration::from_millis(50)),
                        Err(_) => break,
                    }
                }
                // The hand-off scene was read at startup; it's ours to remove.
                if let Some(p) = temp_scene {
                    let _ = std::fs::remove_file(p);
                }
            });
        }
        Ok(Self {
            stdin,
            child,
            evt_rx: Mutex::new(evt_rx),
        })
    }
}

impl RuntimeBackend for ProcessBackend {
    fn send(&mut self, _world: &mut World, cmd: RuntimeCommand) {
        use std::io::Write;
        if let Some(stdin) = &mut self.stdin {
            let _ = writeln!(stdin, "{}", host::encode_command(&cmd)).and_then(|_| stdin.flush());
        }
    }
    fn poll(&mut self, _world: &mut World) -> Vec<RuntimeEvent> {
        let rx = self.evt_rx.lock_ok();
        std::iter::from_fn(|| rx.try_recv().ok()).collect()
    }
    fn shutdown(&mut self, world: &mut World) {
        self.send(world, RuntimeCommand::Stop);
        self.send(world, RuntimeCommand::Shutdown);
        self.stdin.take(); // EOF also shuts it down
        let child = self.child.clone();
        std::thread::spawn(move || {
            // Give it a moment to exit cleanly, then make sure it's gone.
            for _ in 0..40 {
                if child.lock_ok().try_wait().ok().flatten().is_some() {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            let _ = child.lock_ok().kill();
        });
    }
}
