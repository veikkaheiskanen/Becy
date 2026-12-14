//! Physics authoring on top of [Avian](https://github.com/Jondolf/avian).
//!
//! Like meshes and materials, physics is authored with small reflected
//! components that are saved in scenes; the runtime turns them into Avian's
//! components, which are never saved:
//!
//! | Authoring            | Avian                                               |
//! |----------------------|-----------------------------------------------------|
//! | [`PhysicsBody`]      | `RigidBody`, damping, gravity scale, locks, mass, CCD |
//! | [`PhysicsCollider`]  | `Collider`, `Sensor`, `CollisionLayers`, events      |
//! | [`PhysicsMaterial`]  | `Friction`, `Restitution`, `ColliderDensity`         |
//! | [`CharacterBody`]    | kinematic body moved with `MoveAndSlide`             |
//! | [`PhysicsJoint`]     | `FixedJoint` / `RevoluteJoint` / … on a link entity   |
//! | [`PhysicsRay`]       | `RayCaster` (hits in Avian's `RayHits`)              |
//! | [`PhysicsSettings`]  | `Gravity`, `SubstepCount` (saved with the scene)     |
//!
//! The simulation runs in `FixedPostUpdate`, which only advances while the game
//! clock runs (Play, Simulate, Step), so nothing moves while editing. Joints are
//! created when gameplay starts, from the bodies' positions at that moment.
//!
//! Collisions are reported with Avian's `CollisionStart` / `CollisionEnd`
//! messages for colliders that are sensors or have `report_collisions` on.

use crate::inspect::{Category, ComponentCategory, InspectorRange};
use crate::sync::RwLockExt as _;
use crate::{AssetFilter, AssetManifest, AssetUuid, EditorId, EntityIndex, ObjectRef};
use avian3d::character_controller::move_and_slide::{
    MoveAndSlide, MoveAndSlideConfig, MoveAndSlideHitResponse,
};
use avian3d::prelude::*;
use bevy::prelude::*;
use std::any::TypeId;
use std::collections::HashSet;
use std::sync::{OnceLock, RwLock};

// ---------------------------------------------------------------- components

#[derive(Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[reflect(Default, Clone)]
pub enum BodyType {
    /// Moved by forces, gravity and collisions.
    #[default]
    Dynamic,
    /// Never moves (floors, walls). Colliders without a body are static too.
    Static,
    /// Moved only by code (platforms, doors); pushes dynamic bodies.
    Kinematic,
}

#[derive(Reflect, Clone, Copy, Debug, Default, PartialEq)]
#[reflect(Default, Clone)]
pub struct AxisLock {
    pub x: bool,
    pub y: bool,
    pub z: bool,
}

/// Depth (Z) of 2D collider shapes.
pub const DEPTH_2D: f32 = 1.0;

/// 2D physics for this body: it moves in the XY plane and turns only around
/// Z (Project Settings › Physics › 2D mode does this for every body).
#[derive(Component, Reflect, Clone, Copy, Debug, Default, PartialEq)]
#[reflect(Component, Default, Clone, @ComponentCategory("Physics"))]
pub struct Physics2D;

/// Is `e` simulated in 2D (its own marker or the project's 2D mode)?
pub fn is_2d(has_marker: bool, project: Option<&crate::project::ProjectSettings>) -> bool {
    has_marker || project.is_some_and(|p| p.physics.mode_2d)
}

/// Makes the object a rigid body. Its colliders (on itself and on child
/// objects without a body of their own) give it shape and mass.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Clone, @ComponentCategory("Physics"))]
pub struct PhysicsBody {
    pub body_type: BodyType,
    /// Mass in kg. 0 = computed from the colliders' volume and density.
    #[reflect(@InspectorRange::new(0.0, 100000.0))]
    pub mass: f32,
    /// Multiplier for gravity (0 = floats).
    #[reflect(@InspectorRange::new(-10.0, 10.0))]
    pub gravity_scale: f32,
    /// Slows movement down over time (air resistance).
    #[reflect(@InspectorRange::new(0.0, 100.0))]
    pub linear_damping: f32,
    /// Slows rotation down over time.
    #[reflect(@InspectorRange::new(0.0, 100.0))]
    pub angular_damping: f32,
    /// Freeze movement along world axes.
    #[reflect(@Category("Constraints"))]
    pub lock_position: AxisLock,
    /// Freeze rotation around world axes (lock all three to keep it upright).
    #[reflect(@Category("Constraints"))]
    pub lock_rotation: AxisLock,
    /// Velocity when the game starts (m/s).
    #[reflect(@Category("Motion"))]
    pub initial_velocity: Vec3,
    /// Spin when the game starts (rad/s).
    #[reflect(@Category("Motion"))]
    pub initial_angular_velocity: Vec3,
    /// Prevent fast bodies from tunnelling through thin geometry (costs more).
    #[reflect(@Category("Motion"))]
    pub continuous_collision: bool,
    /// Let the body sleep when it comes to rest (saves CPU).
    #[reflect(@Category("Motion"))]
    pub can_sleep: bool,
}

impl Default for PhysicsBody {
    fn default() -> Self {
        Self {
            body_type: BodyType::Dynamic,
            mass: 0.0,
            gravity_scale: 1.0,
            linear_damping: 0.0,
            angular_damping: 0.05,
            lock_position: default(),
            lock_rotation: default(),
            initial_velocity: Vec3::ZERO,
            initial_angular_velocity: Vec3::ZERO,
            continuous_collision: false,
            can_sleep: true,
        }
    }
}

impl PhysicsBody {
    pub fn new(body_type: BodyType) -> Self {
        Self {
            body_type,
            ..default()
        }
    }
}

#[derive(Reflect, Clone, Debug, PartialEq)]
#[reflect(Default, Clone)]
pub enum ColliderShape {
    Box {
        size: Vec3,
    },
    Sphere {
        radius: f32,
    },
    /// Upright capsule: `length` is the straight part between the two caps.
    Capsule {
        radius: f32,
        length: f32,
    },
    Cylinder {
        radius: f32,
        height: f32,
    },
    /// Convex hull around the object's mesh (or its model's meshes).
    /// Cheap and works on dynamic bodies.
    ConvexHull,
    /// The exact triangles of the object's mesh (or model). Best for static
    /// level geometry; hollow, so avoid it on dynamic bodies.
    Mesh,
    /// The mesh split into convex pieces (V-HACD): concave shapes (a chair,
    /// a cup) that work on dynamic bodies. Slower to build than a hull.
    ConvexDecomposition,
    /// 2D: a rectangle in the XY plane (extruded 1 m along Z).
    Rectangle {
        size: Vec2,
    },
    /// 2D: a circle in the XY plane (a 1 m deep disc).
    Circle {
        radius: f32,
    },
    /// Terrain from a greyscale image (white = high), centred on the object.
    Heightfield {
        #[reflect(@AssetFilter("Texture"))]
        heightmap: Option<AssetUuid>,
        /// Size on the ground (X, Z) in metres.
        size: Vec2,
        /// Height of white pixels.
        height: f32,
    },
}

impl Default for ColliderShape {
    fn default() -> Self {
        ColliderShape::Box { size: Vec3::ONE }
    }
}

impl ColliderShape {
    pub fn needs_mesh(&self) -> bool {
        matches!(
            self,
            ColliderShape::ConvexHull | ColliderShape::Mesh | ColliderShape::ConvexDecomposition
        )
    }
    pub fn label(&self) -> &'static str {
        match self {
            ColliderShape::Box { .. } => "Box",
            ColliderShape::Sphere { .. } => "Sphere",
            ColliderShape::Capsule { .. } => "Capsule",
            ColliderShape::Cylinder { .. } => "Cylinder",
            ColliderShape::ConvexHull => "Convex Hull",
            ColliderShape::Mesh => "Mesh",
            ColliderShape::ConvexDecomposition => "Convex Decomposition",
            ColliderShape::Rectangle { .. } => "Rectangle (2D)",
            ColliderShape::Circle { .. } => "Circle (2D)",
            ColliderShape::Heightfield { .. } => "Heightfield",
        }
    }
}

/// Collision shape. Without a [`PhysicsBody`] on the object or an ancestor
/// the collider is a static body (sensors stay standalone).
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Clone, @ComponentCategory("Physics"))]
pub struct PhysicsCollider {
    pub shape: ColliderShape,
    /// Shift of the shape from the object's origin (local space).
    pub offset: Vec3,
    /// A sensor detects overlaps (collision messages) but doesn't block.
    pub sensor: bool,
    /// Send `CollisionStart` / `CollisionEnd` messages (always on for sensors).
    pub report_collisions: bool,
    /// Layers this collider is on.
    #[reflect(@Category("Layers"), @crate::inspect::LayerMask)]
    pub layers: u32,
    /// Layers this collider collides with (also limited by the project's
    /// layer matrix, Project Settings › Physics).
    #[reflect(@Category("Layers"), @crate::inspect::LayerMask)]
    pub collides_with: u32,
}

impl Default for PhysicsCollider {
    fn default() -> Self {
        Self {
            shape: ColliderShape::default(),
            offset: Vec3::ZERO,
            sensor: false,
            report_collisions: false,
            layers: 1,
            collides_with: u32::MAX,
        }
    }
}

impl PhysicsCollider {
    pub fn new(shape: ColliderShape) -> Self {
        Self { shape, ..default() }
    }
    pub fn sensor(mut self) -> Self {
        self.sensor = true;
        self
    }
}

/// A reusable physics material asset (`.physmat.ron`): ice, rubber, metal…
#[derive(Asset, Reflect, Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[reflect(Default, Clone)]
#[serde(default)]
pub struct PhysicsMaterialAsset {
    /// 0 = ice, 1 = rubber on concrete.
    #[reflect(@InspectorRange::new(0.0, 2.0))]
    pub friction: f32,
    /// Bounciness: 0 = no bounce, 1 = perfectly elastic.
    #[reflect(@InspectorRange::new(0.0, 1.0))]
    pub restitution: f32,
    /// kg/m³ (water = 1000).
    #[reflect(@InspectorRange::new(0.001, 100000.0))]
    pub density: f32,
}

impl Default for PhysicsMaterialAsset {
    fn default() -> Self {
        Self {
            friction: 0.5,
            restitution: 0.0,
            density: 1.0,
        }
    }
}

pub const PHYSICS_MATERIAL_EXTENSION: &str = "physmat.ron";

impl PhysicsMaterialAsset {
    pub fn from_ron(text: &str) -> Result<Self, String> {
        ron::from_str(text).map_err(|e| e.to_string())
    }
    pub fn to_ron(&self) -> Result<String, String> {
        ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default())
            .map_err(|e| e.to_string())
    }
}

#[derive(Default, TypePath)]
struct PhysicsMaterialLoader;

impl bevy::asset::AssetLoader for PhysicsMaterialLoader {
    type Asset = PhysicsMaterialAsset;
    type Settings = ();
    type Error = std::io::Error;
    async fn load(
        &self,
        reader: &mut dyn bevy::asset::io::Reader,
        _: &(),
        _: &mut bevy::asset::LoadContext<'_>,
    ) -> Result<PhysicsMaterialAsset, std::io::Error> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        let text = std::str::from_utf8(&bytes)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        PhysicsMaterialAsset::from_ron(text)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
    }
    fn extensions(&self) -> &[&str] {
        &[PHYSICS_MATERIAL_EXTENSION]
    }
}

/// The loaded material asset a `PhysicsMaterial` points to.
#[derive(Component, Clone, Debug)]
pub struct PhysicsMaterialSource(pub Handle<PhysicsMaterialAsset>);

/// Load referenced material assets; refresh colliders when one (re)loads.
fn resolve_physics_material_assets(
    mut commands: Commands,
    manifest: Res<AssetManifest>,
    server: Res<AssetServer>,
    mut materials: Query<(Entity, Ref<PhysicsMaterial>, Option<&PhysicsMaterialSource>)>,
    mut events: MessageReader<AssetEvent<PhysicsMaterialAsset>>,
) {
    let changed: HashSet<AssetId<PhysicsMaterialAsset>> = events
        .read()
        .filter_map(|e| match e {
            AssetEvent::LoadedWithDependencies { id }
            | AssetEvent::Modified { id }
            | AssetEvent::Added { id } => Some(*id),
            _ => None,
        })
        .collect();
    for (e, m, source) in &mut materials {
        if m.is_changed() || manifest.is_changed() {
            match m
                .asset
                .and_then(|id| manifest.path(id).map(|p| p.to_string()))
            {
                Some(path) => {
                    let h: Handle<PhysicsMaterialAsset> = server.load(path);
                    if source.is_none_or(|s| s.0 != h) {
                        commands.entity(e).insert(PhysicsMaterialSource(h));
                    }
                }
                None => {
                    if source.is_some() {
                        commands.entity(e).remove::<PhysicsMaterialSource>();
                    }
                }
            }
        }
        if source.is_some_and(|s| changed.contains(&s.0.id())) {
            // Re-apply the asset's values (resolve_colliders reads them).
            commands.entity(e).insert(PendingCollider);
        }
    }
}

/// Surface properties of the object's collider.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Clone, @ComponentCategory("Physics"))]
pub struct PhysicsMaterial {
    /// Use a physics material asset (its values replace the ones below).
    #[reflect(default, @AssetFilter(".physmat.ron"))]
    pub asset: Option<AssetUuid>,
    /// 0 = ice, 1 = rubber on concrete.
    #[reflect(@InspectorRange::new(0.0, 2.0))]
    pub friction: f32,
    /// Bounciness: 0 = no bounce, 1 = perfectly elastic.
    #[reflect(@InspectorRange::new(0.0, 1.0))]
    pub restitution: f32,
    /// kg/m³ (water = 1000). Used when the body's mass is 0.
    #[reflect(@InspectorRange::new(0.001, 100000.0))]
    pub density: f32,
}

impl Default for PhysicsMaterial {
    fn default() -> Self {
        Self {
            asset: None,
            friction: 0.5,
            restitution: 0.0,
            density: 1.0,
        }
    }
}

/// A kinematic character controller ("move and slide"): walks, slides along
/// walls, climbs slopes up to `max_slope_degrees`, falls and jumps. Needs a
/// [`PhysicsCollider`] (a capsule is typical). Use it on root objects.
///
/// Drive it from a script by setting `input` (world-space direction, length
/// ≤ 1) and `jump`, or turn on `player_input` for WASD/arrows + Space
/// relative to the active camera.
#[derive(Component, Reflect, Clone, Debug)]
#[reflect(Component, Default, Clone, @ComponentCategory("Physics"))]
pub struct CharacterBody {
    #[reflect(@InspectorRange::new(0.0, 100.0))]
    pub move_speed: f32,
    #[reflect(@InspectorRange::new(0.0, 100.0))]
    pub jump_speed: f32,
    #[reflect(@InspectorRange::new(0.0, 200.0))]
    pub gravity: f32,
    #[reflect(@InspectorRange::new(0.0, 89.0))]
    pub max_slope_degrees: f32,
    /// Read WASD/arrow keys and Space.
    pub player_input: bool,
    /// Desired movement direction (world space, length ≤ 1). Set by scripts.
    #[reflect(ignore)]
    pub input: Vec3,
    /// Jump when grounded. Set by scripts.
    #[reflect(ignore)]
    pub jump: bool,
    /// Current velocity (read-only for scripts).
    #[reflect(ignore)]
    pub velocity: Vec3,
    /// Standing on walkable ground (read-only for scripts).
    #[reflect(ignore)]
    pub grounded: bool,
}

impl Default for CharacterBody {
    fn default() -> Self {
        Self {
            move_speed: 5.0,
            jump_speed: 6.0,
            gravity: 20.0,
            max_slope_degrees: 45.0,
            player_input: false,
            input: Vec3::ZERO,
            jump: false,
            velocity: Vec3::ZERO,
            grounded: false,
        }
    }
}

#[derive(Reflect, Clone, Debug, PartialEq)]
#[reflect(Default, Clone)]
pub enum JointType {
    /// Glues the bodies together.
    Fixed,
    /// Rotation around one axis (doors, wheels). Limits in degrees.
    Hinge {
        axis: Vec3,
        limit_degrees: Option<Vec2>,
    },
    /// Free rotation around the anchor (ragdoll shoulders, pendulums).
    Ball { swing_limit_degrees: Option<f32> },
    /// Movement along one axis (drawers, pistons). Limits in metres.
    Slider { axis: Vec3, limits: Option<Vec2> },
    /// Keeps the anchors between `min` and `max` metres apart (ropes).
    Distance { min: f32, max: f32 },
}

impl Default for JointType {
    fn default() -> Self {
        JointType::Hinge {
            axis: Vec3::X,
            limit_degrees: None,
        }
    }
}

/// Drives a hinge (rotation) or slider (movement) joint.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Default)]
#[reflect(Default, Clone)]
pub enum JointMotor {
    #[default]
    Off,
    /// Keep turning/moving at `speed` (degrees/s for hinges, m/s for sliders).
    Velocity { speed: f32, max_force: f32 },
    /// Go to `target` (degrees / metres) like a spring (servo).
    Position {
        target: f32,
        max_force: f32,
        stiffness_hz: f32,
    },
}

/// Connects this body to another (or to the world). Both need a
/// [`PhysicsBody`]. The joint is created when the game starts, so the bodies'
/// placement in the editor is the joint's rest pose.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Clone, @ComponentCategory("Physics"))]
pub struct PhysicsJoint {
    pub joint: JointType,
    /// The other body (empty = a fixed point in the world).
    pub connected: ObjectRef,
    /// Joint point relative to this object (local space).
    pub anchor: Vec3,
    /// Softness (0 = rigid). Inverse stiffness.
    #[reflect(@InspectorRange::new(0.0, 1.0))]
    pub compliance: f32,
    /// Motor for Hinge and Slider joints.
    #[reflect(default, @Category("Motor"))]
    pub motor: JointMotor,
    /// Break when the joint force exceeds this (newtons; 0 = unbreakable).
    #[reflect(default, @Category("Breaking"), @InspectorRange::new(0.0, 1000000.0))]
    pub break_force: f32,
    /// Break when the joint torque exceeds this (N·m; 0 = unbreakable).
    #[reflect(default, @Category("Breaking"), @InspectorRange::new(0.0, 1000000.0))]
    pub break_torque: f32,
}

impl Default for PhysicsJoint {
    fn default() -> Self {
        Self {
            joint: JointType::default(),
            connected: ObjectRef::default(),
            anchor: Vec3::ZERO,
            compliance: 0.0,
            motor: JointMotor::Off,
            break_force: 0.0,
            break_torque: 0.0,
        }
    }
}

/// Casts a ray from the object every physics step. Read the hits from
/// Avian's `RayHits` component on the same entity.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Clone, @ComponentCategory("Physics"))]
pub struct PhysicsRay {
    /// Direction in the object's local space.
    pub direction: Vec3,
    #[reflect(@InspectorRange::new(0.0, 10000.0))]
    pub max_distance: f32,
    /// How many hits to report (closest first).
    pub max_hits: u32,
}

impl Default for PhysicsRay {
    fn default() -> Self {
        Self {
            direction: Vec3::NEG_Y,
            max_distance: 10.0,
            max_hits: 1,
        }
    }
}

/// Scene-wide physics settings (saved with the primary scene).
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
#[reflect(Resource, Default, Clone)]
pub struct PhysicsSettings {
    /// m/s². Earth = (0, -9.81, 0).
    pub gravity: Vec3,
    /// Solver substeps per physics step. More = stiffer stacks and joints.
    #[reflect(@InspectorRange::new(1.0, 50.0))]
    pub substeps: u32,
}

impl Default for PhysicsSettings {
    fn default() -> Self {
        Self {
            gravity: Vec3::new(0.0, -9.81, 0.0),
            substeps: 6,
        }
    }
}

// ---------------------------------------------------------------- runtime state

/// The collider couldn't be built yet (mesh or heightmap still loading).
#[derive(Component)]
pub struct PendingCollider;

/// A static body added for a collider that has no body on itself or an
/// ancestor (Avian only collides colliders that belong to a body).
#[derive(Component)]
pub struct ImplicitStaticBody;

/// Keeps a heightfield's image loaded.
#[derive(Component)]
struct HeightmapSource(Handle<Image>);

/// Entities created for a [`PhysicsJoint`] (the Avian joint, plus a static
/// anchor for world joints). Despawned with the owner.
#[derive(Component)]
#[relationship(relationship_target = JointParts)]
pub struct JointPartOf(pub Entity);

#[derive(Component, Default)]
#[relationship_target(relationship = JointPartOf, linked_spawn)]
pub struct JointParts(Vec<Entity>);

impl JointParts {
    pub fn entities(&self) -> &[Entity] {
        &self.0
    }
}

/// Why a joint couldn't be created (shown by the editor).
#[derive(Component, Clone, Debug)]
pub struct JointError(pub String);

// ---------------------------------------------------------------- persistence

fn derived_types() -> &'static RwLock<HashSet<TypeId>> {
    static SET: OnceLock<RwLock<HashSet<TypeId>>> = OnceLock::new();
    SET.get_or_init(Default::default)
}

/// Avian's (reflected) components, which must never be saved: they are
/// regenerated from the authoring components.
pub fn engine_types() -> Vec<TypeId> {
    derived_types()
        .read()
        .map(|s| s.iter().copied().collect())
        .unwrap_or_default()
}

/// Crates whose components are runtime state derived from authoring data
/// (physics, animation playback, UI layout/text/picking state).
const ENGINE_CRATES: [&str; 10] = [
    "bevy_audio::",
    "avian3d::",
    "bevy_transform_interpolation::",
    "bevy_heavy::",
    "bevy_animation::",
    "bevy_ui::",
    "bevy_ui_render::",
    "bevy_text::",
    "bevy_picking::",
    "bevy_input_focus::",
];

fn collect_engine_types(app: &mut App) {
    let registry = app.world().resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let mut set = derived_types().write_ok();
    for reg in registry.iter() {
        let path = reg.type_info().type_path();
        // UI layout and style components are authored data and stay saved.
        if ENGINE_CRATES.iter().any(|c| path.starts_with(c))
            && !crate::ui::SAVED_UI_TYPES.contains(&path)
        {
            set.insert(reg.type_id());
        }
    }
}

// ---------------------------------------------------------------- resolvers

/// Avian axis locks for a body (2D bodies: Z position and X/Y rotation too).
pub fn locked_axes_for(body: &PhysicsBody, planar: bool) -> LockedAxes {
    let mut l = locked_axes(body);
    if planar {
        l = l.lock_translation_z().lock_rotation_x().lock_rotation_y();
    }
    l
}

fn locked_axes(body: &PhysicsBody) -> LockedAxes {
    let mut l = LockedAxes::new();
    if body.lock_position.x {
        l = l.lock_translation_x();
    }
    if body.lock_position.y {
        l = l.lock_translation_y();
    }
    if body.lock_position.z {
        l = l.lock_translation_z();
    }
    if body.lock_rotation.x {
        l = l.lock_rotation_x();
    }
    if body.lock_rotation.y {
        l = l.lock_rotation_y();
    }
    if body.lock_rotation.z {
        l = l.lock_rotation_z();
    }
    l
}

type BodyParts = (
    RigidBody,
    GravityScale,
    LinearDamping,
    AngularDamping,
    LockedAxes,
    Mass,
    SweptCcd,
    SleepingDisabled,
);

/// 2D bodies: no velocity out of the plane (axis locks stop forces and
/// contacts from adding any; this also removes velocity set by scripts).
#[allow(clippy::type_complexity)]
fn enforce_planar(
    project: Option<Res<crate::project::ProjectSettings>>,
    mut bodies: Query<
        (&mut LinearVelocity, &mut AngularVelocity, Has<Physics2D>),
        With<PhysicsBody>,
    >,
) {
    let all = project.as_ref().is_some_and(|p| p.physics.mode_2d);
    for (mut v, mut w, marker) in &mut bodies {
        if all || marker {
            if v.z != 0.0 {
                v.z = 0.0;
            }
            if w.x != 0.0 || w.y != 0.0 {
                w.x = 0.0;
                w.y = 0.0;
            }
        }
    }
}

/// Re-resolve bodies when 2D mode changes (project setting or marker).
fn touch_bodies_for_2d(
    project: Option<Res<crate::project::ProjectSettings>>,
    mut last: Local<Option<bool>>,
    mut bodies: Query<&mut PhysicsBody>,
    added: Query<Entity, Added<Physics2D>>,
    mut removed: RemovedComponents<Physics2D>,
) {
    let mode = project.as_ref().is_some_and(|p| p.physics.mode_2d);
    if last.is_some_and(|l| l != mode) {
        for mut b in &mut bodies {
            b.set_changed();
        }
    }
    *last = Some(mode);
    for e in added.iter().chain(removed.read()) {
        if let Ok(mut b) = bodies.get_mut(e) {
            b.set_changed();
        }
    }
}

#[allow(clippy::type_complexity)]
fn resolve_bodies(
    mut commands: Commands,
    mut bodies: ParamSet<(
        Query<
            (Entity, Ref<PhysicsBody>, Has<CharacterBody>, Has<Physics2D>),
            Or<(Changed<PhysicsBody>, Added<CharacterBody>)>,
        >,
        Query<&mut PhysicsBody>,
    )>,
    project: Option<Res<crate::project::ProjectSettings>>,
    characters: Query<(Entity, Has<PhysicsBody>), Added<CharacterBody>>,
    mut removed: RemovedComponents<PhysicsBody>,
    mut removed_chars: RemovedComponents<CharacterBody>,
    mut colliders: Query<&mut PhysicsCollider>,
) {
    // A body that stops being a character goes back to its own body type.
    let uncharactered: Vec<Entity> = removed_chars.read().collect();
    for e in &uncharactered {
        if let Ok(mut b) = bodies.p1().get_mut(*e) {
            b.set_changed();
        } else if let Ok(mut ec) = commands.get_entity(*e) {
            ec.try_remove::<RigidBody>();
        }
    }
    for (e, body, is_character, marker) in &bodies.p0() {
        let mut ec = commands.entity(e);
        let rb = if is_character {
            RigidBody::Kinematic
        } else {
            match body.body_type {
                BodyType::Dynamic => RigidBody::Dynamic,
                BodyType::Static => RigidBody::Static,
                BodyType::Kinematic => RigidBody::Kinematic,
            }
        };
        ec.remove::<ImplicitStaticBody>();
        ec.insert((
            rb,
            GravityScale(body.gravity_scale),
            LinearDamping(body.linear_damping),
            AngularDamping(body.angular_damping),
            locked_axes_for(&body, is_2d(marker, project.as_deref())),
        ));
        if body.mass > 0.0 {
            ec.insert(Mass(body.mass));
        } else {
            ec.remove::<Mass>();
        }
        if body.continuous_collision {
            ec.insert(SweptCcd::default());
        } else {
            ec.remove::<SweptCcd>();
        }
        if body.can_sleep {
            ec.remove::<SleepingDisabled>();
        } else {
            ec.insert(SleepingDisabled);
        }
        // Start velocities apply to new bodies only, not to edits mid-game.
        if body.is_added() && !is_character {
            let (mut v, mut w) = (body.initial_velocity, body.initial_angular_velocity);
            if is_2d(marker, project.as_deref()) {
                v.z = 0.0;
                w.x = 0.0;
                w.y = 0.0;
            }
            ec.insert((LinearVelocity(v), AngularVelocity(w)));
        }
    }
    // A character without a PhysicsBody is still a kinematic body.
    for (e, has_body) in &characters {
        if !has_body {
            commands
                .entity(e)
                .remove::<ImplicitStaticBody>()
                .insert(RigidBody::Kinematic);
        }
    }
    for e in removed.read() {
        if let Ok(mut ec) = commands.get_entity(e) {
            ec.try_remove::<BodyParts>();
            ec.try_remove::<(LinearVelocity, AngularVelocity)>();
        }
        // A collider left without a body becomes static again.
        if let Ok(mut c) = colliders.get_mut(e) {
            c.set_changed();
        }
    }
}

/// Vertices and triangles of `mesh`, transformed by `affine`.
fn mesh_geometry(
    mesh: &Mesh,
    affine: &bevy::math::Affine3A,
    verts: &mut Vec<Vec3>,
    tris: &mut Vec<[u32; 3]>,
) -> bool {
    let Some(positions) = mesh
        .attribute(Mesh::ATTRIBUTE_POSITION)
        .and_then(|a| a.as_float3())
    else {
        return false;
    };
    let base = verts.len() as u32;
    verts.extend(
        positions
            .iter()
            .map(|p| affine.transform_point3(Vec3::from(*p))),
    );
    match mesh.indices() {
        Some(idx) => {
            let idx: Vec<u32> = idx.iter().map(|i| i as u32).collect();
            tris.extend(
                idx.chunks_exact(3)
                    .map(|c| [base + c[0], base + c[1], base + c[2]]),
            );
        }
        None => {
            let n = positions.len() as u32 / 3;
            tris.extend((0..n).map(|i| [base + i * 3, base + i * 3 + 1, base + i * 3 + 2]));
        }
    }
    true
}

/// The meshes that make up an object: its own, or its model's (descendants),
/// in the object's local space (scale excluded; Avian applies it).
pub fn object_geometry(
    world_meshes: &Assets<Mesh>,
    entity: Entity,
    own: Option<&Mesh3d>,
    gt: &GlobalTransform,
    descendants: &[(Entity, &Mesh3d, &GlobalTransform)],
) -> Option<(Vec<Vec3>, Vec<[u32; 3]>)> {
    let mut verts = Vec::new();
    let mut tris = Vec::new();
    let (scale, rot, pos) = gt.to_scale_rotation_translation();
    if let Some(m) = own {
        let mesh = world_meshes.get(&m.0)?;
        mesh_geometry(mesh, &bevy::math::Affine3A::IDENTITY, &mut verts, &mut tris);
    } else {
        // Local space of the object without its scale (Avian scales the collider).
        let inv =
            bevy::math::Affine3A::from_scale_rotation_translation(Vec3::ONE, rot, pos).inverse();
        let _ = scale;
        let mut any = false;
        for (e, m, cgt) in descendants {
            if *e == entity {
                continue;
            }
            let mesh = world_meshes.get(&m.0)?;
            any |= mesh_geometry(mesh, &(inv * cgt.affine()), &mut verts, &mut tris);
        }
        if !any {
            return None;
        }
    }
    (!verts.is_empty()).then_some((verts, tris))
}

/// Object-space bounds of an object's meshes (for fitting colliders).
pub fn object_bounds(verts: &[Vec3]) -> Option<(Vec3, Vec3)> {
    let first = *verts.first()?;
    Some(
        verts
            .iter()
            .fold((first, first), |(lo, hi), v| (lo.min(*v), hi.max(*v))),
    )
}

/// Heights (0..1) sampled from a greyscale image, as Avian expects them:
/// `heights[row][col]`, rows along X and columns along Z.
pub fn heightfield_heights(image: &Image, max: u32) -> Vec<Vec<f32>> {
    let (w, h) = (image.width().max(1), image.height().max(1));
    let (cols, rows) = (w.min(max).max(2), h.min(max).max(2));
    (0..rows)
        .map(|r| {
            (0..cols)
                .map(|c| {
                    let x = c * (w - 1) / (cols - 1).max(1);
                    let y = r * (h - 1) / (rows - 1).max(1);
                    let l = image
                        .get_color_at(x, y)
                        .map(|c| c.to_linear())
                        .unwrap_or(LinearRgba::BLACK);
                    (0.2126 * l.red + 0.7152 * l.green + 0.0722 * l.blue).clamp(0.0, 1.0)
                })
                .collect()
        })
        .collect()
}

fn heightfield(image: &Image, size: Vec2, height: f32) -> Collider {
    Collider::heightfield(
        heightfield_heights(image, 128),
        Vec3::new(size.x, height, size.y),
    )
}

/// A render mesh matching a heightfield collider of the same image, size and
/// height (vertices on the same grid; Avian centres the field on the origin).
pub fn terrain_mesh(heights: &[Vec<f32>], size: Vec2, height: f32) -> Mesh {
    let rows = heights.len().max(2);
    let cols = heights.first().map(|r| r.len()).unwrap_or(2).max(2);
    let mut positions = Vec::with_capacity(rows * cols);
    let mut uvs = Vec::with_capacity(rows * cols);
    for r in 0..rows {
        for c in 0..cols {
            let (u, v) = (r as f32 / (rows - 1) as f32, c as f32 / (cols - 1) as f32);
            let y = heights
                .get(r)
                .and_then(|row| row.get(c))
                .copied()
                .unwrap_or(0.0)
                * height;
            positions.push([(u - 0.5) * size.x, y, (v - 0.5) * size.y]);
            uvs.push([v, u]);
        }
    }
    let mut indices = Vec::with_capacity((rows - 1) * (cols - 1) * 6);
    for r in 0..rows - 1 {
        for c in 0..cols - 1 {
            let i = (r * cols + c) as u32;
            let (right, down) = (i + 1, i + cols as u32);
            indices.extend_from_slice(&[i, right, down, right, down + 1, down]);
        }
    }
    let mut mesh = Mesh::new(
        bevy::mesh::PrimitiveTopology::TriangleList,
        bevy::asset::RenderAssetUsages::default(),
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
    .with_inserted_indices(bevy::mesh::Indices::U32(indices));
    mesh.compute_smooth_normals();
    mesh
}

/// Visible terrain from a heightmap image (white = high). Add a Heightfield
/// collider with the same settings (Create › 3D Object › Terrain does) and it
/// is kept in sync with the terrain.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Clone, @ComponentCategory("Rendering"))]
pub struct Terrain {
    #[reflect(@AssetFilter("Texture"))]
    pub heightmap: Option<AssetUuid>,
    /// Width (X) and depth (Z) in world units.
    pub size: Vec2,
    /// Height of white pixels.
    #[reflect(@InspectorRange::new(0.0, 500.0))]
    pub height: f32,
    /// Grid points per side (up to; the image may have fewer).
    #[reflect(@InspectorRange::new(2.0, 512.0))]
    pub resolution: u32,
}

impl Default for Terrain {
    fn default() -> Self {
        Self {
            heightmap: None,
            size: Vec2::splat(50.0),
            height: 5.0,
            resolution: 128,
        }
    }
}

#[derive(Component)]
struct TerrainSource(Handle<Image>, bool);

#[allow(clippy::type_complexity)]
fn resolve_terrain(
    mut commands: Commands,
    mut terrains: Query<(
        Entity,
        Ref<Terrain>,
        Option<&mut TerrainSource>,
        Option<&mut PhysicsCollider>,
    )>,
    manifest: Res<AssetManifest>,
    server: Res<AssetServer>,
    images: Res<Assets<Image>>,
    mut meshes: ResMut<Assets<Mesh>>,
) {
    for (e, t, source, collider) in &mut terrains {
        if t.is_changed() || manifest.is_changed() {
            // Keep a heightfield collider on the same object in step.
            if let Some(mut pc) = collider {
                let want = ColliderShape::Heightfield {
                    heightmap: t.heightmap,
                    size: t.size,
                    height: t.height,
                };
                if matches!(pc.shape, ColliderShape::Heightfield { .. }) && pc.shape != want {
                    pc.shape = want;
                }
            }
            let handle = t
                .heightmap
                .and_then(|id| manifest.path(id))
                .map(|p| server.load::<Image>(p.to_string()));
            match handle {
                Some(h) => {
                    commands.entity(e).insert(TerrainSource(h, false));
                }
                None => {
                    // No image yet: a flat terrain of the right size.
                    commands
                        .entity(e)
                        .remove::<TerrainSource>()
                        .insert(Mesh3d(meshes.add(terrain_mesh(
                            &[vec![0.0; 2], vec![0.0; 2]],
                            t.size,
                            t.height,
                        ))));
                }
            }
            continue;
        }
        let Some(mut source) = source else { continue };
        if source.1 {
            continue;
        }
        if let Some(img) = images.get(&source.0) {
            let heights = heightfield_heights(img, t.resolution.clamp(2, 512));
            commands
                .entity(e)
                .insert(Mesh3d(meshes.add(terrain_mesh(&heights, t.size, t.height))));
            source.1 = true;
        }
    }
}

/// Build the Avian collider for a shape. `None` while data is loading.
pub fn build_collider(
    shape: &ColliderShape,
    offset: Vec3,
    geometry: impl FnOnce() -> Option<(Vec<Vec3>, Vec<[u32; 3]>)>,
    heightmap: Option<&Image>,
) -> Result<Option<Collider>, String> {
    let c = match shape {
        ColliderShape::Box { size } => Collider::cuboid(
            size.x.abs().max(1e-3),
            size.y.abs().max(1e-3),
            size.z.abs().max(1e-3),
        ),
        ColliderShape::Sphere { radius } => Collider::sphere(radius.abs().max(1e-3)),
        ColliderShape::Capsule { radius, length } => {
            Collider::capsule(radius.abs().max(1e-3), length.abs())
        }
        ColliderShape::Cylinder { radius, height } => {
            Collider::cylinder(radius.abs().max(1e-3), height.abs().max(1e-3))
        }
        ColliderShape::ConvexHull => {
            let Some((v, _)) = geometry() else {
                return Ok(None);
            };
            Collider::convex_hull(&v)
                .ok_or("couldn't build a convex hull from the mesh (flat or degenerate?)")?
        }
        ColliderShape::Mesh => {
            let Some((v, t)) = geometry() else {
                return Ok(None);
            };
            if t.is_empty() {
                return Err("the mesh has no triangles".into());
            }
            Collider::trimesh(v, t)
        }
        ColliderShape::ConvexDecomposition => {
            let Some((v, t)) = geometry() else {
                return Ok(None);
            };
            if t.is_empty() {
                return Err("the mesh has no triangles".into());
            }
            Collider::convex_decomposition(&v, &t)
        }
        ColliderShape::Rectangle { size } => {
            Collider::cuboid(size.x.abs().max(1e-3), size.y.abs().max(1e-3), DEPTH_2D)
        }
        ColliderShape::Circle { radius } => Collider::compound(vec![(
            Vec3::ZERO,
            Quat::from_rotation_x(std::f32::consts::FRAC_PI_2),
            Collider::cylinder(radius.abs().max(1e-3), DEPTH_2D),
        )]),
        ColliderShape::Heightfield {
            heightmap: map,
            size,
            height,
        } => match (map, heightmap) {
            (None, _) => {
                Collider::heightfield(vec![vec![0.0; 2]; 2], Vec3::new(size.x, *height, size.y))
            }
            (Some(_), None) => return Ok(None),
            (Some(_), Some(img)) => heightfield(img, *size, *height),
        },
    };
    Ok(Some(if offset != Vec3::ZERO {
        Collider::compound(vec![(offset, Quat::IDENTITY, c)])
    } else {
        c
    }))
}

/// A collider's Avian layers: its own masks, limited by the project matrix.
pub fn collision_layers(
    pc: &PhysicsCollider,
    project: Option<&crate::project::ProjectSettings>,
) -> CollisionLayers {
    let matrix = project
        .map(|p| p.physics.filter_for(pc.layers))
        .unwrap_or(u32::MAX);
    CollisionLayers::new(LayerMask(pc.layers), LayerMask(pc.collides_with & matrix))
}

/// Re-apply layers when the project's names or matrix change.
fn apply_layer_settings(
    mut commands: Commands,
    project: Option<Res<crate::project::ProjectSettings>>,
    colliders: Query<(Entity, &PhysicsCollider, &CollisionLayers)>,
) {
    let Some(project) = project else { return };
    if !project.is_changed() {
        return;
    }
    // CollisionLayers is immutable in Avian: re-insert changed ones.
    for (e, pc, layers) in &colliders {
        let next = collision_layers(pc, Some(&project));
        if *layers != next {
            commands.entity(e).insert(next);
        }
    }
}

/// Whether a collider needs an implicit static body depends on bodies above
/// it. Re-evaluate the affected colliders when that can change: reparenting,
/// unparenting, or a body added to / removed from an ancestor.
#[allow(clippy::too_many_arguments)]
fn refresh_implicit_bodies(
    mut colliders: Query<&mut PhysicsCollider>,
    reparented: Query<Entity, Changed<ChildOf>>,
    mut unparented: RemovedComponents<ChildOf>,
    new_bodies: Query<Entity, Or<(Added<PhysicsBody>, Added<CharacterBody>)>>,
    mut removed_bodies: RemovedComponents<PhysicsBody>,
    mut removed_characters: RemovedComponents<CharacterBody>,
    children: Query<&Children>,
) {
    let roots: Vec<Entity> = reparented
        .iter()
        .chain(unparented.read())
        .chain(new_bodies.iter())
        .chain(removed_bodies.read())
        .chain(removed_characters.read())
        .collect();
    for root in roots {
        for e in std::iter::once(root).chain(children.iter_descendants(root)) {
            if let Ok(mut c) = colliders.get_mut(e) {
                if !c.is_changed() {
                    c.set_changed();
                }
            }
        }
    }
}

type ColliderParts = (
    Collider,
    Sensor,
    CollisionLayers,
    CollisionEventsEnabled,
    Friction,
    Restitution,
    ColliderDensity,
);

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn resolve_colliders(
    mut commands: Commands,
    colliders: Query<(
        Entity,
        Ref<PhysicsCollider>,
        Option<Ref<PhysicsMaterial>>,
        Option<&Mesh3d>,
        &GlobalTransform,
        Has<PendingCollider>,
        Option<&HeightmapSource>,
        Option<&PhysicsMaterialSource>,
    )>,
    material_assets: Option<Res<Assets<PhysicsMaterialAsset>>>,
    meshes: Res<Assets<Mesh>>,
    images: Res<Assets<Image>>,
    children: Query<&Children>,
    mesh_query: Query<(&Mesh3d, &GlobalTransform)>,
    changed_meshes: Query<(), Changed<Mesh3d>>,
    manifest: Res<AssetManifest>,
    server: Res<AssetServer>,
    mut removed: RemovedComponents<PhysicsCollider>,
    mut removed_materials: RemovedComponents<PhysicsMaterial>,
    parents: Query<&ChildOf>,
    authored_bodies: Query<(), Or<(With<PhysicsBody>, With<CharacterBody>)>>,
    implicit: Query<(), With<ImplicitStaticBody>>,
    project: Option<Res<crate::project::ProjectSettings>>,
) {
    let material_removed: HashSet<Entity> = removed_materials.read().collect();
    for (e, pc, mat, own_mesh, gt, pending, hm_source, mat_source) in &colliders {
        let mesh_changed = pc.shape.needs_mesh() && changed_meshes.contains(e);
        let material_changed =
            mat.as_ref().is_some_and(|m| m.is_changed()) || material_removed.contains(&e);
        if !(pc.is_changed() || pending || mesh_changed || material_changed) {
            continue;
        }
        let mut ec = commands.entity(e);
        // No body on the object or above it: make it a static body.
        // (Sensors stay standalone colliders, which is how Avian detects overlaps.)
        let has_body = authored_bodies.contains(e)
            || parents
                .iter_ancestors(e)
                .any(|a| authored_bodies.contains(a));
        let wants_implicit = !has_body && !pc.sensor;
        if wants_implicit && !implicit.contains(e) {
            ec.insert((RigidBody::Static, ImplicitStaticBody));
        } else if !wants_implicit && implicit.contains(e) {
            ec.remove::<ImplicitStaticBody>();
            if !has_body {
                ec.try_remove::<RigidBody>();
            }
        }
        // Heightmap image (kept loaded by a handle on the entity).
        let mut hm_image = None;
        if let ColliderShape::Heightfield {
            heightmap: Some(id),
            ..
        } = &pc.shape
        {
            match manifest.path(*id) {
                Some(path) => {
                    let handle = server.load::<Image>(path.to_string());
                    if hm_source.is_none_or(|h| h.0 != handle) {
                        ec.insert(HeightmapSource(handle.clone()));
                    }
                    hm_image = images.get(&handle);
                    if hm_image.is_none() && server.load_state(&handle).is_failed() {
                        warn!("Heightfield on {e}: the heightmap failed to load");
                        ec.remove::<PendingCollider>();
                        continue;
                    }
                }
                None => warn!("Heightfield on {e}: unknown heightmap asset {}", id.short()),
            }
        } else if hm_source.is_some() {
            ec.remove::<HeightmapSource>();
        }
        let geometry = || {
            let mut descendants = Vec::new();
            for d in children.iter_descendants(e) {
                if let Ok((m, cgt)) = mesh_query.get(d) {
                    descendants.push((d, m, cgt));
                }
            }
            object_geometry(&meshes, e, own_mesh, gt, &descendants)
        };
        match build_collider(&pc.shape, pc.offset, geometry, hm_image) {
            Ok(Some(collider)) => {
                // Avian caches layers / sensor / event flags when the Collider is
                // inserted, so everything else goes in first and the Collider last.
                ec.remove::<PendingCollider>()
                    .insert(collision_layers(&pc, project.as_deref()));
                if pc.sensor {
                    ec.insert(Sensor);
                } else {
                    ec.remove::<Sensor>();
                }
                if pc.sensor || pc.report_collisions {
                    ec.insert(CollisionEventsEnabled);
                } else {
                    ec.remove::<CollisionEventsEnabled>();
                }
                let mut m = mat.map(|m| (*m).clone()).unwrap_or_default();
                if let Some(a) = mat_source.and_then(|s| {
                    material_assets
                        .as_deref()
                        .and_then(|assets| assets.get(&s.0))
                }) {
                    (m.friction, m.restitution, m.density) = (a.friction, a.restitution, a.density);
                }
                ec.insert((
                    Friction::new(m.friction),
                    Restitution::new(m.restitution),
                    ColliderDensity(m.density.max(1e-4)),
                ));
                ec.insert(collider);
            }
            Ok(None) => {
                if !pending {
                    ec.insert(PendingCollider);
                }
            }
            Err(err) => {
                warn!("Collider on {e}: {err}");
                ec.remove::<PendingCollider>();
                ec.try_remove::<Collider>();
            }
        }
    }
    for e in removed.read() {
        if let Ok(mut ec) = commands.get_entity(e) {
            ec.try_remove::<ColliderParts>();
            ec.try_remove::<(PendingCollider, HeightmapSource)>();
            if implicit.contains(e) {
                ec.try_remove::<(RigidBody, ImplicitStaticBody)>();
            }
        }
    }
}

fn resolve_rays(
    mut commands: Commands,
    rays: Query<(Entity, &PhysicsRay), Changed<PhysicsRay>>,
    mut removed: RemovedComponents<PhysicsRay>,
) {
    for (e, ray) in &rays {
        let dir = Dir3::new(ray.direction).unwrap_or(Dir3::NEG_Y);
        commands.entity(e).insert(
            RayCaster::new(Vec3::ZERO, dir)
                .with_max_distance(ray.max_distance.max(0.0))
                .with_max_hits(ray.max_hits.max(1))
                .with_query_filter(SpatialQueryFilter::from_excluded_entities([e])),
        );
    }
    for e in removed.read() {
        if let Ok(mut ec) = commands.get_entity(e) {
            ec.try_remove::<(RayCaster, RayHits)>();
        }
    }
}

/// Avian scales colliders inside its step, which doesn't run while editing;
/// keep edited colliders at their object's scale so the debug view is right.
fn edit_mode_collider_scale(
    mut colliders: Query<
        (&GlobalTransform, &mut Collider),
        Or<(Changed<GlobalTransform>, Added<Collider>)>,
    >,
) {
    for (gt, mut c) in &mut colliders {
        let scale = gt.scale();
        if scale != c.scale() {
            c.set_scale(scale, 10);
        }
    }
}

/// Physics follows the gameplay gate exactly. Virtual time is paused one
/// frame late on Stop (it has already advanced in `First`), and without this
/// the restored scene would get one physics step.
fn gate_physics_clock(
    state: Res<State<crate::PlayState>>,
    next: Res<NextState<crate::PlayState>>,
    step: Res<crate::StepRequest>,
    mut time: ResMut<Time<Physics>>,
) {
    let run = crate::gameplay_should_run(state, next, step);
    if run && time.is_paused() {
        time.unpause();
    } else if !run && !time.is_paused() {
        time.pause();
        // Avian zeroes a paused clock's delta only after its next run, which
        // would still step once with the last delta. Zero it now.
        time.advance_by(std::time::Duration::ZERO);
    }
}

fn sync_settings(
    settings: Res<PhysicsSettings>,
    mut gravity: ResMut<Gravity>,
    mut substeps: ResMut<SubstepCount>,
) {
    if settings.is_changed() {
        gravity.0 = settings.gravity;
        substeps.0 = settings.substeps.max(1);
    }
}

// ---------------------------------------------------------------- joints

/// The Avian joint for `joint` between `owner` and `other` (posed now).
/// (velocity, position, max force/torque, model) of a motor; angles in radians.
pub fn motor_params(m: JointMotor, angular: bool) -> Option<(f32, f32, f32, MotorModel)> {
    let unit = |v: f32| if angular { v.to_radians() } else { v };
    let max = |f: f32| if f > 0.0 { f } else { f32::MAX };
    match m {
        JointMotor::Off => None,
        JointMotor::Velocity { speed, max_force } => Some((
            unit(speed),
            0.0,
            max(max_force),
            MotorModel::AccelerationBased {
                stiffness: 0.0,
                damping: 10.0,
            },
        )),
        JointMotor::Position {
            target,
            max_force,
            stiffness_hz,
        } => Some((
            0.0,
            unit(target),
            max(max_force),
            MotorModel::SpringDamper {
                frequency: stiffness_hz.max(0.1),
                damping_ratio: 1.0,
            },
        )),
    }
}

/// Spawn a joint part; breakable joints also measure their forces.
fn spawn_joint(commands: &mut Commands, joint: &PhysicsJoint, part: JointPartOf, j: impl Bundle) {
    let mut ec = commands.spawn((Name::new("Joint"), part, j));
    if joint.break_force > 0.0 || joint.break_torque > 0.0 {
        ec.insert(JointForces::new());
    }
}

/// A breakable joint whose force or torque exceeded its limit.
#[derive(Component, Clone, Copy, Debug)]
pub struct JointBroken;

/// Sent when a joint breaks (the entity with the `PhysicsJoint`).
#[derive(Message, Clone, Copy, Debug, PartialEq, Eq)]
pub struct JointBroke(pub Entity);

fn break_joints(
    mut commands: Commands,
    parts: Query<(Entity, &JointPartOf, &JointForces), Without<JointDisabled>>,
    joints: Query<&PhysicsJoint, Without<JointBroken>>,
    mut broke: MessageWriter<JointBroke>,
) {
    for (part, owner, forces) in &parts {
        let Ok(j) = joints.get(owner.0) else { continue };
        let over_force = j.break_force > 0.0 && forces.force().length() > j.break_force;
        let over_torque = j.break_torque > 0.0 && forces.torque().length() > j.break_torque;
        if over_force || over_torque {
            commands.entity(part).insert(JointDisabled);
            commands.entity(owner.0).insert(JointBroken);
            broke.write(JointBroke(owner.0));
        }
    }
}

fn build_joint(
    commands: &mut Commands,
    owner: Entity,
    owner_gt: &GlobalTransform,
    joint: &PhysicsJoint,
    other: Entity,
    other_gt: &GlobalTransform,
) {
    let (_, rot, _) = owner_gt.to_scale_rotation_translation();
    let anchor = owner_gt.transform_point(joint.anchor);
    let frame = JointFrame::global(Isometry3d::new(anchor, rot));
    let c = joint.compliance.max(0.0);
    let part = JointPartOf(owner);
    match &joint.joint {
        JointType::Fixed => {
            let mut j = FixedJoint::new(owner, other);
            j.frame1 = frame;
            j.frame2 = frame;
            j.point_compliance = c;
            j.angle_compliance = c;
            spawn_joint(commands, joint, part, j);
        }
        JointType::Hinge {
            axis,
            limit_degrees,
        } => {
            let mut j = RevoluteJoint::new(owner, other)
                .with_hinge_axis(axis.try_normalize().unwrap_or(Vec3::X));
            j.frame1 = frame;
            j.frame2 = frame;
            j.point_compliance = c;
            j.align_compliance = c;
            j.angle_limit =
                limit_degrees.map(|l| AngleLimit::new(l.x.to_radians(), l.y.to_radians()));
            if let Some((velocity, position, max, model)) = motor_params(joint.motor, true) {
                j.motor = AngularMotor {
                    enabled: true,
                    target_velocity: velocity,
                    target_position: position,
                    max_torque: max,
                    motor_model: model,
                };
            }
            spawn_joint(commands, joint, part, j);
        }
        JointType::Ball {
            swing_limit_degrees,
        } => {
            let mut j = SphericalJoint::new(owner, other);
            j.frame1 = frame;
            j.frame2 = frame;
            j.point_compliance = c;
            j.swing_limit =
                swing_limit_degrees.map(|d| AngleLimit::new(-d.to_radians(), d.to_radians()));
            spawn_joint(commands, joint, part, j);
        }
        JointType::Slider { axis, limits } => {
            let mut j = PrismaticJoint::new(owner, other);
            j.slider_axis = axis.try_normalize().unwrap_or(Vec3::X);
            j.frame1 = frame;
            j.frame2 = frame;
            j.align_compliance = c;
            j.limits = limits.map(|l| DistanceLimit::new(l.x.min(l.y), l.x.max(l.y)));
            if let Some((velocity, position, max, model)) = motor_params(joint.motor, false) {
                j.motor = LinearMotor {
                    enabled: true,
                    target_velocity: velocity,
                    target_position: position,
                    max_force: max,
                    motor_model: model,
                };
            }
            spawn_joint(commands, joint, part, j);
        }
        JointType::Distance { min, max } => {
            let mut j = DistanceJoint::new(owner, other);
            j.anchor1 = JointAnchor::FromGlobal(anchor);
            j.anchor2 = JointAnchor::FromGlobal(other_gt.translation());
            j.limits = DistanceLimit::new(min.min(*max).max(0.0), max.max(*min).max(0.0));
            j.compliance = c;
            spawn_joint(commands, joint, part, j);
        }
    }
}

/// Create Avian joints while gameplay runs (from the current poses).
#[allow(clippy::type_complexity)]
fn resolve_joints(
    mut commands: Commands,
    joints: Query<(
        Entity,
        Ref<PhysicsJoint>,
        &GlobalTransform,
        Option<&JointParts>,
        Has<JointError>,
        Has<JointBroken>,
    )>,
    bodies: Query<&GlobalTransform, With<RigidBody>>,
    has_body: Query<(), With<RigidBody>>,
    index: Res<EntityIndex>,
) {
    for (e, joint, gt, parts, has_error, broken) in &joints {
        let built = parts.is_some_and(|p| !p.0.is_empty());
        if built && !joint.is_changed() {
            continue;
        }
        if broken {
            if !joint.is_changed() {
                continue;
            }
            // Editing a broken joint re-arms it.
            commands.entity(e).remove::<JointBroken>();
        }
        if has_error && !joint.is_changed() {
            continue;
        }
        if let Some(p) = parts {
            for part in p.0.iter() {
                commands.entity(*part).despawn();
            }
        }
        if !has_body.contains(e) {
            // The body may still be resolving this frame; report if it stays so.
            if joint.is_added() {
                continue;
            }
            commands
                .entity(e)
                .insert(JointError("this object has no Physics Body".into()));
            continue;
        }
        let other = match joint.connected.0 {
            None => {
                let anchor = commands
                    .spawn((
                        Name::new("Joint anchor"),
                        JointPartOf(e),
                        RigidBody::Static,
                        Transform::from_translation(gt.transform_point(joint.anchor)),
                    ))
                    .id();
                Some((
                    anchor,
                    GlobalTransform::from_translation(gt.transform_point(joint.anchor)),
                ))
            }
            Some(id) => index
                .get(id)
                .and_then(|o| bodies.get(o).ok().map(|g| (o, *g))),
        };
        match other {
            Some((o, ogt)) if o != e => {
                build_joint(&mut commands, e, gt, &joint, o, &ogt);
                commands.entity(e).remove::<JointError>();
            }
            Some(_) => {
                commands.entity(e).insert(JointError(
                    "a joint can't connect an object to itself".into(),
                ));
            }
            None => {
                commands.entity(e).insert(JointError(
                    "the connected object is missing or has no Physics Body".into(),
                ));
            }
        }
    }
}

// ---------------------------------------------------------------- character controller

/// Camera-relative WASD/arrows direction (world space, on the ground plane).
/// WASD/arrows as a direction (fallback when the project has no "Move" action).
fn keys_direction(keys: &ButtonInput<KeyCode>) -> Vec2 {
    let mut v = Vec2::ZERO;
    if keys.any_pressed([KeyCode::KeyW, KeyCode::ArrowUp]) {
        v.y += 1.0;
    }
    if keys.any_pressed([KeyCode::KeyS, KeyCode::ArrowDown]) {
        v.y -= 1.0;
    }
    if keys.any_pressed([KeyCode::KeyD, KeyCode::ArrowRight]) {
        v.x += 1.0;
    }
    if keys.any_pressed([KeyCode::KeyA, KeyCode::ArrowLeft]) {
        v.x -= 1.0;
    }
    v
}

/// A 2D input direction (x right, y forward) relative to the camera, on the ground.
fn player_direction(v: Vec2, camera: Option<&GlobalTransform>) -> Vec3 {
    let (fwd, right) = match camera {
        Some(c) => {
            let f = Vec3::new(c.forward().x, 0.0, c.forward().z)
                .try_normalize()
                .unwrap_or(Vec3::NEG_Z);
            (f, Vec3::new(-f.z, 0.0, f.x))
        }
        None => (Vec3::NEG_Z, Vec3::X),
    };
    (fwd * v.y + right * v.x).clamp_length_max(1.0)
}

#[allow(clippy::type_complexity)]
fn move_characters(
    mut characters: Query<(
        Entity,
        &Collider,
        &mut CharacterBody,
        &mut Transform,
        Option<&ChildOf>,
        Has<Physics2D>,
    )>,
    project: Option<Res<crate::project::ProjectSettings>>,
    globals: Query<&GlobalTransform>,
    move_and_slide: MoveAndSlide,
    time: Res<Time>,
    keys: Option<Res<ButtonInput<KeyCode>>>,
    actions: Option<Res<crate::input::ActionState>>,
    map: Option<Res<crate::input::InputMap>>,
    game_input: Option<Res<crate::input::GameInput>>,
    cameras: Query<(&Camera, &GlobalTransform), With<crate::GameCamera>>,
) {
    let input_on = game_input.is_none_or(|g| g.0);
    let dt = time.delta();
    if dt.is_zero() {
        return;
    }
    let camera = cameras
        .iter()
        .filter(|(c, _)| c.is_active)
        .max_by_key(|(c, _)| c.order)
        .map(|(_, g)| g);
    for (e, collider, mut cb, mut transform, parent, marker) in &mut characters {
        let planar = is_2d(marker, project.as_deref());
        // Move in world space; a parented character converts back into its
        // parent's space afterwards (so it can ride platforms, vehicles…).
        let parent_gt = parent.and_then(|p| globals.get(p.parent()).ok()).copied();
        let (world_pos, world_rot) = match parent_gt {
            Some(pg) => (
                pg.transform_point(transform.translation),
                pg.rotation() * transform.rotation,
            ),
            None => (transform.translation, transform.rotation),
        };
        if cb.player_input {
            // The project's "Move"/"Jump" actions (rebindable); raw keys otherwise.
            let mapped = map
                .as_deref()
                .is_some_and(|m| m.action("Move").is_some() && m.action("Jump").is_some());
            match (mapped, actions.as_deref(), keys.as_deref()) {
                (true, Some(a), _) => {
                    cb.input = player_direction(a.axis2("Move"), camera);
                    cb.jump = a.pressed("Jump");
                }
                (_, _, Some(keys)) if input_on => {
                    cb.input = player_direction(keys_direction(keys), camera);
                    cb.jump = keys.pressed(KeyCode::Space);
                }
                (_, _, Some(_)) => {
                    cb.input = Vec3::ZERO;
                    cb.jump = false;
                }
                _ => {}
            }
        }
        if planar {
            // 2D: left/right along X only, whatever the camera.
            cb.input = Vec3::new(cb.input.x, 0.0, 0.0);
        }
        let horizontal =
            Vec3::new(cb.input.x, 0.0, cb.input.z).clamp_length_max(1.0) * cb.move_speed;
        let mut vy = cb.velocity.y;
        if cb.grounded {
            vy = vy.max(0.0);
            if cb.jump {
                vy = cb.jump_speed;
            }
        }
        vy -= cb.gravity * dt.as_secs_f32();
        let velocity = Vec3::new(horizontal.x, vy, horizontal.z);
        let min_ground_y = cb.max_slope_degrees.to_radians().cos();
        let mut grounded = false;
        let out = move_and_slide.move_and_slide(
            collider,
            world_pos,
            world_rot,
            velocity,
            dt,
            &MoveAndSlideConfig::default(),
            &SpatialQueryFilter::from_excluded_entities([e]),
            |hit| {
                if hit.normal.y >= min_ground_y {
                    grounded = true;
                }
                MoveAndSlideHitResponse::Accept
            },
        );
        let mut position = out.position;
        if planar {
            position.z = world_pos.z; // stay in the character's plane
        }
        transform.translation = match parent_gt {
            Some(pg) => pg.affine().inverse().transform_point3(position),
            None => position,
        };
        cb.velocity = out.projected_velocity;
        cb.grounded = grounded;
        if grounded && cb.velocity.y < 0.0 {
            cb.velocity.y = 0.0;
        }
    }
}

// ---------------------------------------------------------------- plugin

/// Collision layer bit for layer index `i` (0..32).
pub const fn layer(i: u32) -> u32 {
    1 << i
}

pub(crate) struct BecyPhysicsPlugin;

impl Plugin for BecyPhysicsPlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<PhysicsSchedulePlugin>() {
            app.add_plugins(PhysicsPlugins::default());
        }
        app.register_type::<BodyType>()
            .register_type::<AxisLock>()
            .register_type::<Physics2D>()
            .add_systems(FixedUpdate, enforce_planar)
            .register_type::<PhysicsBody>()
            .register_type::<ColliderShape>()
            .register_type::<PhysicsCollider>()
            .register_type::<PhysicsMaterial>()
            .register_type::<CharacterBody>()
            .register_type::<JointType>()
            .register_type::<PhysicsJoint>()
            .register_type::<PhysicsRay>()
            .register_type::<PhysicsSettings>()
            .register_type::<JointMotor>()
            .register_type::<Terrain>()
            .register_type::<PhysicsMaterialAsset>()
            .init_asset::<PhysicsMaterialAsset>()
            .register_asset_loader(PhysicsMaterialLoader)
            .add_message::<JointBroke>()
            .init_resource::<PhysicsSettings>()
            .add_systems(
                PostUpdate,
                (
                    touch_bodies_for_2d,
                    resolve_bodies,
                    resolve_terrain,
                    resolve_physics_material_assets,
                    apply_layer_settings,
                    refresh_implicit_bodies,
                    resolve_colliders,
                    edit_mode_collider_scale.run_if(not(crate::gameplay_should_run)),
                    resolve_rays,
                    sync_settings,
                    resolve_joints.run_if(crate::gameplay_should_run),
                    break_joints.run_if(crate::gameplay_should_run),
                )
                    .chain()
                    .after(TransformSystems::Propagate),
            )
            .add_systems(First, gate_physics_clock.after(crate::play_clock_systems()))
            .add_systems(
                FixedUpdate,
                move_characters
                    .in_set(crate::GameplaySet)
                    .run_if(crate::gameplay_should_run),
            );
    }

    fn finish(&self, app: &mut App) {
        collect_engine_types(app);
    }
}

/// Is `id` an object that exists (for joint pickers etc.)?
pub fn object_exists(world: &World, id: EditorId) -> bool {
    world
        .get_resource::<EntityIndex>()
        .is_some_and(|i| i.get(id).is_some())
}
