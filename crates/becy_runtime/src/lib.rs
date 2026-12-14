//! Becy runtime: the data model shared by the editor and shipped games.
//!
//! Everything the editor authors is plain, reflected ECS data. The editor never
//! owns a parallel object model — a "GameObject" is just an entity carrying a
//! [`SceneObject`] marker plus a stable [`EditorId`].
//!
//! *Authoring components* ([`MeshShape`], [`SimpleMaterial`], [`LightKind`]) are
//! small serializable descriptions. The [`RuntimePlugin`] turns them into
//! Bevy's render-facing components (`Mesh3d`, `MeshMaterial3d`, lights), which
//! hold asset handles that are not meaningful on disk. This keeps scene files
//! stable and human-readable.

use bevy::prelude::*;
use bevy::world_serialization::{DynamicWorld, DynamicWorldBuilder, WorldFilter};
use serde::{Deserialize, Serialize};

pub mod animation;
pub mod assets;
pub mod audio;
pub mod audio_fx;
pub mod environment;
pub mod fsio;
pub mod game_view;
pub mod gameplay;
pub mod host;
pub mod input;
pub mod inspect;
pub mod interaction;
pub mod material;
pub mod message_log;
pub mod navigation;
pub mod path;
pub mod physics;
pub mod prefab;
pub mod preview;
pub mod project;
pub mod scene_io;
pub mod shader_graph;
pub mod standalone;
pub mod sync;
pub mod ui;
pub mod ui_extras;
pub mod vfx;

pub use assets::{AssetFilter, AssetManifest, AssetUuid, ModelContent, ModelInstance};
pub use audio::AudioMixer;
/// The physics engine, for gameplay code (`becy_runtime::avian3d::prelude::*`).
pub use avian3d;
pub use environment::{EnvironmentTarget, SceneEnvironment};
pub use material::{CustomMaterial, MaterialDesc, MaterialRef};
pub use physics::PhysicsSettings;

/// O(1) lookup from stable [`EditorId`] to the live [`Entity`]. Kept in sync
/// by component lifecycle observers, so nothing ever scans the world to
/// resolve an id.
///
/// An id can briefly be held by two entities (e.g. a copy is spawned with the
/// original's ids before being given fresh ones), so every holder is tracked
/// and the earliest is returned.
#[derive(Resource, Default, Debug)]
pub struct EntityIndex {
    map: bevy::platform::collections::HashMap<EditorId, Vec<Entity>>,
}

impl EntityIndex {
    pub fn get(&self, id: EditorId) -> Option<Entity> {
        self.map.get(&id).and_then(|v| v.first().copied())
    }
    pub fn len(&self) -> usize {
        self.map.len()
    }
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

fn index_on_insert(
    ev: On<bevy::ecs::lifecycle::Insert<EditorId>>,
    ids: Query<&EditorId>,
    mut index: ResMut<EntityIndex>,
) {
    if let Ok(id) = ids.get(ev.entity) {
        let holders = index.map.entry(*id).or_default();
        if !holders.contains(&ev.entity) {
            holders.push(ev.entity);
        }
    }
}

fn index_on_discard(
    ev: On<bevy::ecs::lifecycle::Discard<EditorId>>,
    ids: Query<&EditorId>,
    mut index: ResMut<EntityIndex>,
) {
    if let Ok(id) = ids.get(ev.entity) {
        if let Some(holders) = index.map.get_mut(id) {
            holders.retain(|e| *e != ev.entity);
            if holders.is_empty() {
                index.map.remove(id);
            }
        }
    }
}

/// Install the [`EntityIndex`] on any world (used by [`RuntimePlugin`] and tests).
pub fn install_entity_index(world: &mut World) {
    world.init_resource::<EntityIndex>();
    world.add_observer(index_on_insert);
    world.add_observer(index_on_discard);
}

/// Marks an entity as part of the authored scene (as opposed to editor
/// infrastructure such as the editor camera or gizmo helpers).
#[derive(Component, Reflect, Default, Clone, Copy)]
#[reflect(Component, Default, Clone)]
pub struct SceneObject;

/// Stable identity for a scene object. Survives save/load, play-mode
/// snapshots and undo/redo, unlike [`Entity`] ids which are reallocated.
/// Stored as two u64 halves because RON cannot encode u128.
#[derive(Component, Reflect, Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[reflect(Component, Clone)]
pub struct EditorId(pub u64, pub u64);

impl Default for EditorId {
    fn default() -> Self {
        let (hi, lo) = uuid::Uuid::new_v4().as_u64_pair();
        Self(hi, lo)
    }
}

impl EditorId {
    pub fn uuid(&self) -> uuid::Uuid {
        uuid::Uuid::from_u64_pair(self.0, self.1)
    }
}

/// A saved reference to another scene object, by its stable [`EditorId`]
/// (entity ids change on every load). Resolve with [`EntityIndex::get`].
#[derive(Reflect, Clone, Copy, Default, Debug, PartialEq, Eq, Hash)]
#[reflect(Default, Clone)]
pub struct ObjectRef(pub Option<EditorId>);

impl ObjectRef {
    pub fn to(id: EditorId) -> Self {
        Self(Some(id))
    }
    /// The live entity, if the object exists.
    pub fn resolve(&self, index: &EntityIndex) -> Option<Entity> {
        self.0.and_then(|id| index.get(id))
    }
}

/// Free-form tags, à la Unity tags / Godot groups.
#[derive(Component, Reflect, Default, Clone)]
#[reflect(Component, Default, Clone)]
pub struct Tags(pub Vec<String>);

/// Primitive mesh description. Resolved to a `Mesh3d` by [`RuntimePlugin`].
#[derive(Component, Reflect, Clone, PartialEq, Serialize, Deserialize)]
#[reflect(Component, Default, Clone, @inspect::ComponentCategory("Rendering"))]
pub enum MeshShape {
    Cuboid {
        size: Vec3,
    },
    Sphere {
        radius: f32,
    },
    Plane {
        size: Vec2,
    },
    Cylinder {
        radius: f32,
        height: f32,
    },
    Capsule {
        radius: f32,
        length: f32,
    },
    Torus {
        minor_radius: f32,
        major_radius: f32,
    },
}

impl Default for MeshShape {
    fn default() -> Self {
        MeshShape::Cuboid { size: Vec3::ONE }
    }
}

impl MeshShape {
    pub fn to_mesh(&self) -> Mesh {
        match *self {
            MeshShape::Cuboid { size } => Cuboid::from_size(size.max(Vec3::splat(0.001))).into(),
            MeshShape::Sphere { radius } => Sphere::new(radius.max(0.001)).mesh().ico(4).unwrap(),
            MeshShape::Plane { size } => Plane3d::default().mesh().size(size.x, size.y).into(),
            MeshShape::Cylinder { radius, height } => Cylinder::new(radius, height).into(),
            MeshShape::Capsule { radius, length } => Capsule3d::new(radius, length).into(),
            MeshShape::Torus {
                minor_radius,
                major_radius,
            } => Torus::new(minor_radius, major_radius).into(),
        }
    }
}

/// A minimal PBR material description. Resolved to `MeshMaterial3d<StandardMaterial>`.
#[derive(Component, Reflect, Clone, PartialEq)]
#[reflect(Component, Default, Clone, @inspect::ComponentCategory("Rendering"))]
pub struct SimpleMaterial {
    pub base_color: Color,
    /// Optional texture, referenced by stable asset id (see [`AssetManifest`]).
    #[reflect(default, @assets::AssetFilter("Texture"))]
    pub base_color_texture: Option<AssetUuid>,
    pub emissive: Color,
    /// 0 = dielectric (plastic, wood), 1 = metal.
    #[reflect(@inspect::InspectorRange::new(0.0, 1.0), @inspect::Slider)]
    pub metallic: f32,
    /// 0 = mirror-like, 1 = completely diffuse.
    #[reflect(@inspect::InspectorRange::new(0.0, 1.0), @inspect::Slider)]
    pub roughness: f32,
    /// Ignore lighting (flat colour).
    pub unlit: bool,
}

impl Default for SimpleMaterial {
    fn default() -> Self {
        Self {
            base_color: Color::srgb(0.8, 0.8, 0.8),
            base_color_texture: None,
            emissive: Color::BLACK,
            metallic: 0.0,
            roughness: 0.5,
            unlit: false,
        }
    }
}

/// Authoring description of a light. Resolved to Bevy light components.
#[derive(Component, Reflect, Clone, PartialEq)]
#[reflect(Component, Default, Clone, @inspect::ComponentCategory("Rendering/Lighting"))]
pub enum LightKind {
    /// Shines in all directions from a point (bulbs, torches).
    Point {
        color: Color,
        /// Luminous power in lumens.
        intensity: f32,
        /// Distance where the light stops affecting surfaces.
        range: f32,
        shadows: bool,
        /// Size of the light source; larger = softer shadows and highlights.
        #[reflect(default)]
        radius: f32,
    },
    /// Parallel rays from infinitely far away (the sun).
    Directional {
        color: Color,
        illuminance: f32,
        shadows: bool,
    },
    /// A cone of light (flashlights, stage lights).
    Spot {
        color: Color,
        intensity: f32,
        range: f32,
        /// Half-angle of the cone (radians).
        outer_angle: f32,
        shadows: bool,
        /// Half-angle where the falloff starts (radians, ≤ outer). 0 = 80% of outer.
        #[reflect(default)]
        inner_angle: f32,
        #[reflect(default)]
        radius: f32,
    },
    /// A glowing rectangle (windows, panels, soft boxes): soft, realistic
    /// light from a surface. Faces the object's forward (−Z). No shadows
    /// (Bevy's rect lights don't cast them yet).
    Area {
        color: Color,
        /// Luminous power in lumens.
        intensity: f32,
        range: f32,
        width: f32,
        height: f32,
    },
}

impl Default for LightKind {
    fn default() -> Self {
        LightKind::Point {
            color: Color::WHITE,
            intensity: 1_000_000.0,
            range: 20.0,
            shadows: true,
            radius: 0.0,
        }
    }
}

impl LightKind {
    pub fn color(&self) -> Color {
        match *self {
            LightKind::Point { color, .. }
            | LightKind::Directional { color, .. }
            | LightKind::Spot { color, .. }
            | LightKind::Area { color, .. } => color,
        }
    }
    pub fn set_color(&mut self, c: Color) {
        match self {
            LightKind::Point { color, .. }
            | LightKind::Directional { color, .. }
            | LightKind::Spot { color, .. }
            | LightKind::Area { color, .. } => *color = c,
        }
    }
}

/// Approximate colour of a black-body radiator at `kelvin` (1000–40000 K).
/// Candle ≈ 1900 K, incandescent ≈ 2700 K, daylight ≈ 6500 K, overcast ≈ 7500 K.
pub fn color_from_temperature(kelvin: f32) -> Color {
    let t = (kelvin.clamp(1000.0, 40000.0) / 100.0) as f64;
    let r = if t <= 66.0 {
        255.0
    } else {
        329.698727446 * (t - 60.0).powf(-0.1332047592)
    };
    let g = if t <= 66.0 {
        99.4708025861 * t.ln() - 161.1195681661
    } else {
        288.1221695283 * (t - 60.0).powf(-0.0755148492)
    };
    let b = if t >= 66.0 {
        255.0
    } else if t <= 19.0 {
        0.0
    } else {
        138.5177312231 * (t - 10.0).ln() - 305.0447927307
    };
    let c = |v: f64| (v.clamp(0.0, 255.0) / 255.0) as f32;
    Color::srgb(c(r), c(g), c(b))
}

/// Marks a scene camera (the one used when the game runs).
#[derive(Component, Reflect, Clone)]
#[reflect(Component, Default, Clone, @inspect::ComponentCategory("Rendering/Camera"))]
pub struct GameCamera {
    /// Vertical field of view (perspective cameras).
    #[reflect(@inspect::DisplayName("Field of view (°)"), @inspect::InspectorRange::new(10.0, 120.0), @inspect::Slider)]
    pub fov_degrees: f32,
    /// Higher priority cameras win when several are present.
    pub priority: isize,
    /// Parallel projection (no perspective): strategy, 2.5D, UI-like views.
    #[reflect(default, @inspect::Category("Projection"))]
    pub orthographic: bool,
    /// Visible height in world units (orthographic cameras).
    #[reflect(default = "default_ortho_height", @inspect::Category("Projection"), @inspect::InspectorRange::new(0.1, 1000.0))]
    pub ortho_height: f32,
    /// Nearest visible distance.
    #[reflect(default = "default_near", @inspect::Category("Clipping"), @inspect::InspectorRange::new(0.001, 100.0))]
    pub near: f32,
    /// Farthest visible distance.
    #[reflect(default = "default_far", @inspect::Category("Clipping"), @inspect::InspectorRange::new(1.0, 100000.0))]
    pub far: f32,
}

fn default_ortho_height() -> f32 {
    10.0
}
fn default_near() -> f32 {
    0.1
}
fn default_far() -> f32 {
    1000.0
}

impl Default for GameCamera {
    fn default() -> Self {
        Self {
            fov_degrees: 60.0,
            priority: 0,
            orthographic: false,
            ortho_height: default_ortho_height(),
            near: default_near(),
            far: default_far(),
        }
    }
}

impl GameCamera {
    pub fn projection(&self) -> Projection {
        if self.orthographic {
            Projection::Orthographic(OrthographicProjection {
                near: self.near.min(0.0) - self.far,
                far: self.far,
                scaling_mode: bevy::camera::ScalingMode::FixedVertical {
                    viewport_height: self.ortho_height.max(0.01),
                },
                ..OrthographicProjection::default_3d()
            })
        } else {
            Projection::Perspective(PerspectiveProjection {
                fov: self.fov_degrees.to_radians(),
                near: self.near.max(0.0001),
                far: self.far.max(self.near + 0.01),
                ..default()
            })
        }
    }
}

/// Per-scene metadata, saved in the scene file (as a resource).
#[derive(Resource, Reflect, Clone, Default, Debug, PartialEq)]
#[reflect(Resource, Default, Clone)]
pub struct SceneMetadata {
    pub title: String,
    pub description: String,
    /// Editor version that last saved the scene.
    pub editor_version: String,
}

/// Simulation state. In a shipped game this is permanently `Playing`.
#[derive(States, Default, Debug, Clone, Copy, PartialEq, Eq, Hash, Reflect)]
pub enum PlayState {
    #[default]
    Edit,
    Playing,
    Paused,
}

/// Runs once when gameplay starts: on Play/Simulate/Step-from-Edit in the
/// editor, and after the startup scene is loaded in the player. Put spawn and
/// setup logic here instead of `Startup` (which runs once per *process*).
#[derive(bevy::ecs::schedule::ScheduleLabel, Debug, Clone, PartialEq, Eq, Hash)]
pub struct GameStart;

/// Runs once when the editor stops Play mode, before the scene is restored.
#[derive(bevy::ecs::schedule::ScheduleLabel, Debug, Clone, PartialEq, Eq, Hash)]
pub struct GameStop;

/// Game clock control. Gameplay uses `Res<Time>` (= virtual time), which is
/// paused outside Play, scaled by `time_scale`, and advanced by exactly
/// `step` seconds per Step.
#[derive(Resource, Clone, Debug)]
pub struct PlayClock {
    pub time_scale: f32,
    pub step: std::time::Duration,
}

impl Default for PlayClock {
    fn default() -> Self {
        Self {
            time_scale: 1.0,
            step: std::time::Duration::from_secs_f64(1.0 / 60.0),
        }
    }
}

/// Bevy clears message buffers only after a fixed-timestep update has run
/// (so `FixedUpdate` readers never miss a message). While game time is
/// paused (Edit mode, Pause) no fixed update runs, so without this every
/// buffer (cursor moves, keys, window events, redraw requests) would grow for
/// the whole session, and the window would keep redrawing for stale
/// `RequestRedraw`s. Nothing fixed-step can be waiting while time is paused,
/// so it is safe to let the buffers swap every frame.
fn keep_messages_flowing(
    virt: Res<Time<Virtual>>,
    registry: Option<ResMut<bevy::ecs::message::MessageRegistry>>,
) {
    if virt.is_paused()
        && let Some(mut r) = registry
        && r.should_update == bevy::ecs::message::ShouldUpdateMessages::Waiting
    {
        r.should_update = bevy::ecs::message::ShouldUpdateMessages::Ready;
    }
}

fn play_clock(
    state: Res<State<PlayState>>,
    next: Res<NextState<PlayState>>,
    step: Res<StepRequest>,
    clock: Res<PlayClock>,
    mut virt: ResMut<Time<Virtual>>,
    mut time: ResMut<Time>,
) {
    // A queued Stop/Pause takes effect on the clock immediately (the state
    // itself switches later in the frame).
    let playing = match &*next {
        NextState::Pending(s) => *s == PlayState::Playing,
        _ => *state.get() == PlayState::Playing,
    };
    if playing && virt.is_paused() {
        virt.unpause();
    } else if !playing && !virt.is_paused() {
        virt.pause();
    }
    if virt.relative_speed() != clock.time_scale {
        virt.set_relative_speed(clock.time_scale.max(0.0));
    }
    // Step: advance paused virtual time by exactly one tick so `delta_secs()`
    // is deterministic, independent of how long the editor frame took.
    // (Also on the frame Step is pressed in Edit mode: the switch to Paused
    // happens later in that frame, but the tick must still be one step long.)
    if step.active && !playing {
        virt.advance_by(clock.step);
        *time = virt.as_generic();
    }
}

/// The systems in `First` that advance/pause the game clock and promote step requests.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct PlayClockSystems;

pub(crate) fn play_clock_systems() -> PlayClockSystems {
    PlayClockSystems
}

/// Put gameplay systems ("scripts") in this set; it runs only while the game
/// is simulating, or for exactly one tick when the editor requests a step.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct GameplaySet;

/// Requests a single simulation tick while paused. Set `requested` from
/// anywhere; it is promoted to `active` at the start of the next frame so the
/// tick always covers one whole frame regardless of when it was requested.
#[derive(Resource, Default)]
pub struct StepRequest {
    pub requested: bool,
    active: bool,
}

impl StepRequest {
    pub fn request(&mut self) {
        self.requested = true;
    }
}

pub(crate) fn gameplay_should_run(
    state: Res<State<PlayState>>,
    next: Res<NextState<PlayState>>,
    step: Res<StepRequest>,
) -> bool {
    // A queued switch to Edit (Stop) halts gameplay immediately: Stop restores
    // the scene right away, and an extra tick would modify the restored scene.
    if matches!(*next, NextState::Pending(PlayState::Edit)) {
        return false;
    }
    *state.get() == PlayState::Playing || (*state.get() == PlayState::Paused && step.active)
}

fn begin_step(mut step: ResMut<StepRequest>) {
    step.active = std::mem::take(&mut step.requested);
}

fn end_step(mut step: ResMut<StepRequest>) {
    step.active = false;
}

/// Shared runtime: type registration, authoring→render resolution and the
/// gameplay gate. Used by both the editor and the standalone player.
pub struct RuntimePlugin;

impl Plugin for RuntimePlugin {
    fn build(&self, app: &mut App) {
        install_entity_index(app.world_mut());
        prefab::register(app);
        inspect::register(app);
        gameplay::plugin(app);
        game_view::plugin(app);
        path::plugin(app);
        preview::plugin(app);
        interaction::plugin(app);
        material::plugin(app);
        environment::plugin(app);
        app.add_plugins(physics::BecyPhysicsPlugin);
        animation::plugin(app);
        ui::plugin(app);
        ui_extras::plugin(app);
        audio::plugin(app);
        vfx::plugin(app);
        shader_graph::plugin(app);
        navigation::plugin(app);
        input::plugin(app);
        project::plugin(app);
        message_log::plugin(app);
        if !app.world().contains_resource::<AssetManifest>() {
            app.init_resource::<AssetManifest>();
        }
        app.register_type::<SceneObject>()
            .register_type::<AssetUuid>()
            .register_type::<ModelInstance>()
            .register_type::<SceneMetadata>()
            .init_resource::<SceneMetadata>()
            .register_type::<EditorId>()
            .register_type::<Tags>()
            .register_type::<ObjectRef>()
            .register_type::<MeshShape>()
            .register_type::<SimpleMaterial>()
            .register_type::<LightKind>()
            .register_type::<GameCamera>()
            .init_state::<PlayState>()
            .init_resource::<StepRequest>()
            .configure_sets(Update, GameplaySet.run_if(gameplay_should_run))
            .init_resource::<PlayClock>()
            .init_schedule(GameStart)
            .init_schedule(GameStop)
            .add_systems(
                First,
                (begin_step, play_clock.after(bevy::time::TimeSystems))
                    .chain()
                    .in_set(PlayClockSystems),
            )
            .add_systems(Last, (end_step, keep_messages_flowing))
            .add_systems(
                PostUpdate,
                (
                    resolve_meshes,
                    material::custom_material_overrides.before(resolve_materials),
                    resolve_materials,
                    material::resolve_material_refs.after(resolve_materials),
                    resolve_lights,
                    resolve_cameras,
                    assets::resolve_models,
                    assets::tag_model_content,
                )
                    .before(TransformSystems::Propagate),
            );
    }
}

fn resolve_meshes(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    changed: Query<(Entity, &MeshShape), Changed<MeshShape>>,
    mut removed: RemovedComponents<MeshShape>,
) {
    for (e, shape) in &changed {
        commands
            .entity(e)
            .insert(Mesh3d(meshes.add(shape.to_mesh())));
    }
    for e in removed.read() {
        if let Ok(mut ec) = commands.get_entity(e) {
            ec.remove::<Mesh3d>();
        }
    }
}

fn resolve_materials(
    mut commands: Commands,
    mut materials: ResMut<Assets<StandardMaterial>>,
    manifest: Res<AssetManifest>,
    asset_server: Res<AssetServer>,
    all: Query<
        (
            Entity,
            Ref<SimpleMaterial>,
            Option<&MeshMaterial3d<StandardMaterial>>,
        ),
        (
            Without<material::MaterialRef>,
            Without<material::CustomMaterial>,
        ),
    >,
    mut removed: RemovedComponents<SimpleMaterial>,
) {
    let refresh_all = manifest.is_changed();
    for (e, m, existing) in &all {
        if !refresh_all && !m.is_changed() {
            continue;
        }
        let texture = m.base_color_texture.and_then(|id| {
            let path = manifest.path(id);
            if path.is_none() {
                warn!(
                    "SimpleMaterial on {e}: unknown texture asset {}",
                    id.short()
                );
            }
            path.map(|p| asset_server.load::<Image>(p.to_string()))
        });
        let mat = StandardMaterial {
            base_color: m.base_color,
            base_color_texture: texture,
            emissive: m.emissive.to_linear(),
            metallic: m.metallic,
            perceptual_roughness: m.roughness,
            unlit: m.unlit,
            ..default()
        };
        // Reuse the existing asset slot so editing a slider doesn't leak materials.
        if let Some(mut handle) = existing.and_then(|h| materials.get_mut(&h.0)) {
            *handle = mat;
        } else {
            commands
                .entity(e)
                .insert(MeshMaterial3d(materials.add(mat)));
        }
    }
    for e in removed.read() {
        if let Ok(mut ec) = commands.get_entity(e) {
            ec.remove::<MeshMaterial3d<StandardMaterial>>();
        }
    }
}

fn resolve_lights(
    mut commands: Commands,
    changed: Query<(Entity, &LightKind), Changed<LightKind>>,
    mut removed: RemovedComponents<LightKind>,
) {
    for (e, kind) in &changed {
        let mut ec = commands.entity(e);
        ec.remove::<(
            PointLight,
            DirectionalLight,
            SpotLight,
            bevy::light::RectLight,
        )>();
        match *kind {
            LightKind::Point {
                color,
                intensity,
                range,
                shadows,
                radius,
            } => {
                ec.insert(PointLight {
                    color,
                    intensity,
                    range,
                    radius,
                    shadow_maps_enabled: shadows,
                    ..default()
                });
            }
            LightKind::Directional {
                color,
                illuminance,
                shadows,
            } => {
                ec.insert(DirectionalLight {
                    color,
                    illuminance,
                    shadow_maps_enabled: shadows,
                    ..default()
                });
            }
            LightKind::Spot {
                color,
                intensity,
                range,
                outer_angle,
                shadows,
                inner_angle,
                radius,
            } => {
                let inner = if inner_angle > 0.0 {
                    inner_angle.min(outer_angle)
                } else {
                    outer_angle * 0.8
                };
                ec.insert(SpotLight {
                    color,
                    intensity,
                    range,
                    radius,
                    outer_angle,
                    inner_angle: inner,
                    shadow_maps_enabled: shadows,
                    ..default()
                });
            }
            LightKind::Area {
                color,
                intensity,
                range,
                width,
                height,
            } => {
                ec.insert(bevy::light::RectLight {
                    color,
                    intensity,
                    range,
                    width: width.max(0.01),
                    height: height.max(0.01),
                    ..default()
                });
            }
        }
    }
    for e in removed.read() {
        if let Ok(mut ec) = commands.get_entity(e) {
            ec.remove::<(
                PointLight,
                DirectionalLight,
                SpotLight,
                bevy::light::RectLight,
            )>();
        }
    }
}

/// Game cameras are spawned *inactive*; whoever hosts the runtime (editor or
/// player) decides which camera renders. We only keep projection in sync.
fn resolve_cameras(
    mut commands: Commands,
    changed: Query<(Entity, &GameCamera, Option<&Camera>), Changed<GameCamera>>,
) {
    for (e, cam, existing) in &changed {
        let projection = cam.projection();
        if existing.is_some() {
            commands.entity(e).insert(projection);
        } else {
            commands.entity(e).insert((
                Camera3d::default(),
                Camera {
                    is_active: false,
                    order: cam.priority,
                    ..default()
                },
                projection,
            ));
        }
    }
}

/// Components that are derived at runtime and must never be persisted.
/// Persisting them would duplicate state that the resolvers regenerate.
pub fn persistence_filter() -> WorldFilter {
    let filter = WorldFilter::allow_all()
        .deny::<Mesh3d>()
        .deny::<MeshMaterial3d<StandardMaterial>>()
        .deny::<MeshMaterial3d<shader_graph::GraphMaterial>>()
        .deny::<GlobalTransform>()
        .deny::<InheritedVisibility>()
        .deny::<ViewVisibility>()
        // `Children` is derived from `ChildOf`; it is rebuilt by [`relink_hierarchy`]
        // after writing (keeping it would also capture non-scene children such as
        // glTF content, whose entities are not in the snapshot).
        .deny::<Children>()
        .deny::<bevy::world_serialization::WorldAssetRoot>()
        .deny::<PointLight>()
        .deny::<DirectionalLight>()
        .deny::<SpotLight>()
        .deny::<bevy::light::RectLight>()
        .deny::<Camera>()
        .deny::<Camera3d>()
        .deny::<Projection>()
        .deny::<bevy::camera::visibility::VisibilityClass>()
        .deny::<bevy::camera::primitives::Aabb>()
        // Derived by Bevy from cameras/lights every frame:
        .deny::<bevy::camera::primitives::Frustum>()
        .deny::<bevy::camera::primitives::CubemapFrusta>()
        .deny::<bevy::camera::primitives::CascadesFrusta>()
        .deny::<bevy::camera::visibility::VisibleEntities>()
        .deny::<bevy::camera::visibility::VisibleMeshEntities>()
        .deny::<bevy::camera::visibility::CubemapVisibleEntities>()
        .deny::<bevy::camera::visibility::CascadesVisibleEntities>()
        .deny::<bevy::light::Cascades>()
        .deny::<bevy::transform::components::TransformTreeChanged>()
        // Camera rendering settings, derived from `SceneEnvironment`:
        .deny::<bevy::core_pipeline::tonemapping::Tonemapping>()
        .deny::<bevy::core_pipeline::tonemapping::DebandDither>()
        .deny::<bevy::render::view::ColorGrading>()
        .deny::<bevy::camera::Exposure>()
        .deny::<bevy::camera::Hdr>()
        .deny::<bevy::pbr::DistanceFog>()
        .deny::<bevy::post_process::bloom::Bloom>()
        .deny::<bevy::pbr::AtmosphereSettings>()
        .deny::<bevy::light::AtmosphereEnvironmentMapLight>()
        .deny::<bevy::light::Atmosphere>();
    // Physics engine state (bodies, colliders, contacts…), rebuilt from the
    // physics authoring components.
    physics::engine_types()
        .into_iter()
        .fold(filter, |f, t| f.deny_by_id(t))
}

/// Capture every [`SceneObject`] into a [`DynamicWorld`] using reflection.
/// This is the single primitive behind save, undo snapshots and play mode.
pub fn snapshot_scene(world: &mut World) -> DynamicWorld {
    let entities: Vec<Entity> = world
        .query_filtered::<Entity, With<SceneObject>>()
        .iter(world)
        .collect();
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let mut dw = DynamicWorldBuilder::from_world(world, &registry)
        .with_component_filter(persistence_filter())
        .deny_all_resources()
        .extract_entities(entities.into_iter())
        .build();
    order_by_hierarchy(world, &mut dw);
    dw
}

/// Sort a captured world's entities depth-first in `Children` order (roots
/// in their current order). Bevy's builder sorts by entity id, which would
/// lose sibling order (UI layout order, Hierarchy order) on save/restore;
/// [`write_scene`] re-links children in this order.
pub fn order_by_hierarchy(world: &World, dw: &mut DynamicWorld) {
    let in_dw: std::collections::HashSet<Entity> = dw.entities.iter().map(|d| d.entity).collect();
    let mut rank: std::collections::HashMap<Entity, usize> = std::collections::HashMap::new();
    let mut roots: Vec<Entity> = dw
        .entities
        .iter()
        .map(|d| d.entity)
        .filter(|e| {
            world
                .get::<ChildOf>(*e)
                .is_none_or(|p| !in_dw.contains(&p.parent()))
        })
        .collect();
    roots.sort();
    let mut stack: Vec<Entity> = roots.into_iter().rev().collect();
    while let Some(e) = stack.pop() {
        if rank.contains_key(&e) {
            continue;
        }
        rank.insert(e, rank.len());
        if let Some(children) = world.get::<Children>(e) {
            for c in children.iter().rev().filter(|c| in_dw.contains(c)) {
                stack.push(c);
            }
        }
    }
    dw.entities
        .sort_by_key(|d| rank.get(&d.entity).copied().unwrap_or(usize::MAX));
}

/// Path of `abs` relative to the assets folder `root`, `/`-separated.
pub fn assets_rel(root: &std::path::Path, abs: &std::path::Path) -> Option<String> {
    let rel = abs.strip_prefix(root).ok()?;
    Some(
        rel.components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/"),
    )
}

/// Despawn every scene object (the editor's own entities are untouched).
/// glTF content under model instances goes with its parent.
pub fn clear_scene(world: &mut World) {
    let roots: Vec<Entity> = world
        .query_filtered::<Entity, With<SceneObject>>()
        .iter(world)
        .collect();
    for e in roots {
        if let Ok(ec) = world.get_entity_mut(e) {
            ec.despawn();
        }
    }
}

/// Replace the current scene with `snapshot`.
pub fn restore_scene(world: &mut World, snapshot: &DynamicWorld) -> Result<(), String> {
    clear_scene(world);
    write_scene(world, snapshot).map(|_| ())
}

/// Write a [`DynamicWorld`] into `world` and rebuild hierarchy links.
/// Returns the spawned entities.
pub fn write_scene(world: &mut World, scene: &DynamicWorld) -> Result<Vec<Entity>, String> {
    let mut map: bevy::ecs::entity::EntityHashMap<Entity> = Default::default();
    scene
        .write_to_world(world, &mut map)
        .map_err(|e| e.to_string())?;
    // In the scene's order, so children keep their sibling order.
    let spawned: Vec<Entity> = scene
        .entities
        .iter()
        .filter_map(|d| map.get(&d.entity).copied())
        .collect();
    relink_hierarchy(world, &spawned);
    Ok(spawned)
}

/// The world writer inserts `ChildOf` without running relationship hooks, so
/// parents end up without `Children`. Re-inserting `ChildOf` runs the hooks
/// and rebuilds `Children` in spawn order.
pub fn relink_hierarchy(world: &mut World, entities: &[Entity]) {
    for e in entities {
        if let Some(parent) = world.get::<ChildOf>(*e).map(|c| c.parent()) {
            world.entity_mut(*e).insert(ChildOf(parent));
        }
    }
}

pub mod prelude {
    pub use crate::{
        EditorId, EntityIndex, GameCamera, GameStart, GameStop, GameplaySet, LightKind, MeshShape,
        ObjectRef, PlayClock, PlayState, RuntimePlugin, SceneObject, SimpleMaterial, StepRequest,
        Tags,
        animation::{
            AnimState, AnimationEventFired, AnimationMarker, Animator, AnimatorState, ClipDesc,
            ClipRef, Motion, ParamValue, Test, Transition,
        },
        audio::{AudioBus, AudioCommand, AudioEmitter, AudioListener, AudioMixer, Rolloff},
        environment::{EnvironmentTarget, FogMode, FogSettings, SceneEnvironment, ToneMapper},
        game_view::{GameView, GameViewFocus},
        gameplay::{
            SpawnPoint, TriggerActivator, TriggerEntered, TriggerExited, TriggerShape,
            TriggerVolume,
        },
        input::{ActionKind, ActionState, Binding, InputAction, InputMap},
        interaction::{
            Interactable, Interacted, InteractionFocus, Interactor, Inventory, ItemCollected,
            ItemStack, Pickup,
        },
        material::{AlphaSetting, CustomMaterial, MaterialDesc, MaterialRef},
        navigation::{
            AiController, AiEvent, AiMode, AiState, NavAgent, NavAgentState, NavIgnore,
            NavMeshSurface, NavStatus, PatrolRoute,
        },
        path::{PathPoint, PathShape},
        physics::{
            AxisLock, BodyType, CharacterBody, ColliderShape, JointType, PhysicsBody,
            PhysicsCollider, PhysicsJoint, PhysicsMaterial, PhysicsRay, PhysicsSettings,
        },
        prefab::{PrefabInstance, PrefabLink},
        preview::{EditPreviewSet, PreviewContent},
        project::{BuildProfile, BuildTarget, ProjectSettings},
        ui::{
            TextAlign, UiButton, UiCanvas, UiEvent, UiEventKind, UiImage, UiProgressBar,
            UiScaleMode, UiScrollView, UiSlider, UiText, UiTextInput,
        },
        vfx::{
            Burst, ColorKey, EmitShape, ParticleBlend, ParticleEmitter, ParticleRender,
            SimulationSpace, SizeKey,
        },
    };
}
