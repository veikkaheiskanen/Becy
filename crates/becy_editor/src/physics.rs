//! Physics tools: debug view, collider fitting, joint gizmos, physics
//! presets and the scene's physics settings.
//!
//! * **Debug view** (viewport 👁 menu ▸ Physics): colliders, bodies (axes and
//!   sleep state), contacts, rays and joints, drawn by Avian's debug renderer
//!   on the editor gizmo layer (optionally in the game view too).
//! * **Selected colliders** are always outlined, even with the debug view off.
//! * **Fitting**: a collider added from the Inspector starts fitted to the
//!   object's mesh (or model); *Fit to Mesh* in the component menu refits it.
//! * **Joints** show their anchor, axis and connection while editing.
//! * **Create ▸ Physics** spawns ready-made rigid bodies, a floor, a
//!   character and a sensor.

use crate::camera_preview::EDITOR_GIZMO_LAYER;
use crate::create::CreateRegistry;
use crate::history::{self, SetComponent, SetResource};
use crate::ops::{self, Preset};
use crate::state::*;
use crate::ui::reflect_ui::{ReflectCx, edit_default};
use becy_runtime::avian3d::prelude::{
    Collider, PhysicsDebugPlugin, PhysicsGizmoExt, PhysicsGizmos,
};
use becy_runtime::physics::{JointError, PendingCollider, object_bounds, object_geometry};
use becy_runtime::prelude::*;
use bevy::camera::visibility::RenderLayers;
use bevy::prelude::*;
use bevy_egui::egui::{self, RichText, Ui};
use std::sync::Arc;

/// What the physics debug view draws.
#[derive(Resource, Clone, Debug, PartialEq)]
pub struct PhysicsDebugView {
    pub colliders: bool,
    /// Body axes, and dimmed colours for sleeping bodies.
    pub bodies: bool,
    pub contacts: bool,
    pub rays: bool,
    pub joints: bool,
    pub bounds: bool,
    /// Also draw in the game view (Play mode cameras).
    pub in_game_view: bool,
}

impl Default for PhysicsDebugView {
    fn default() -> Self {
        Self {
            colliders: true,
            bodies: false,
            contacts: true,
            rays: true,
            joints: true,
            bounds: false,
            in_game_view: false,
        }
    }
}

pub struct PhysicsEditorPlugin;

impl Plugin for PhysicsEditorPlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<PhysicsDebugPlugin>() {
            app.add_plugins(PhysicsDebugPlugin);
        }
        app.init_resource::<PhysicsDebugView>()
            .add_systems(PostUpdate, apply_debug_view)
            .add_systems(
                Update,
                (draw_selected_colliders, draw_joints, report_problems),
            );
    }
}

/// Parts of the physics workflow that need no window (also used by tests).
pub(crate) fn register_core(app: &mut App) {
    app.init_resource::<crate::ui::components::ComponentDefaults>();
    app.world_mut()
        .resource_mut::<crate::ui::components::ComponentDefaults>()
        .register::<PhysicsCollider>(|world, e| Some(fitted_collider(world, e, None)));
    app.init_resource::<CreateRegistry>();
    let mut reg = app.world_mut().resource_mut::<CreateRegistry>();
    reg.add(
        "Physics/Rigid Body Cube",
        "A cube that falls and collides (Physics Body + Box collider)",
        Arc::new(|w, p| rigid_preset(w, p, Preset::Cube)),
    );
    reg.add(
        "Physics/Rigid Body Sphere",
        "A ball that falls, rolls and bounces",
        Arc::new(|w, p| rigid_preset(w, p, Preset::Sphere)),
    );
    reg.add(
        "Physics/Static Floor",
        "A large static box to stand on",
        Arc::new(floor_preset),
    );
    reg.add(
        "Physics/Character",
        "A capsule with a Character Body (WASD + Space in Play mode)",
        Arc::new(character_preset),
    );
    reg.add(
        "Physics 2D/Box 2D",
        "A 2D body (moves in the XY plane) with a Rectangle collider",
        Arc::new(|w, p| planar_preset(w, p, false)),
    );
    reg.add(
        "Physics 2D/Circle 2D",
        "A 2D ball with a Circle collider",
        Arc::new(|w, p| planar_preset(w, p, true)),
    );
    reg.add(
        "Physics 2D/Ground 2D",
        "A wide static 2D platform",
        Arc::new(ground_2d_preset),
    );
    reg.add(
        "Physics/Sensor Volume",
        "An invisible trigger area reporting CollisionStart/End messages",
        Arc::new(sensor_preset),
    );
}

// ---------------------------------------------------------------- presets

fn rigid_preset(world: &mut World, parent: Option<Entity>, p: Preset) -> Entity {
    let e = ops::spawn_preset_raw(world, p, parent);
    let collider = fitted_collider(world, e, None);
    let mut ec = world.entity_mut(e);
    ec.insert((
        PhysicsBody::default(),
        collider,
        Transform::from_xyz(0.0, 3.0, 0.0),
    ));
    if p == Preset::Sphere {
        ec.insert(PhysicsMaterial {
            restitution: 0.6,
            ..default()
        });
        ec.insert(Name::new("Ball"));
    } else {
        ec.insert(Name::new("Crate"));
    }
    e
}

fn planar_preset(world: &mut World, parent: Option<Entity>, circle: bool) -> Entity {
    let e = ops::spawn_preset_raw(
        world,
        if circle { Preset::Sphere } else { Preset::Cube },
        parent,
    );
    let shape = if circle {
        ColliderShape::Circle { radius: 0.5 }
    } else {
        ColliderShape::Rectangle { size: Vec2::ONE }
    };
    world.entity_mut(e).insert((
        PhysicsBody::default(),
        becy_runtime::physics::Physics2D,
        PhysicsCollider::new(shape),
        Transform::from_xyz(0.0, 3.0, 0.0),
        Name::new(if circle { "Ball 2D" } else { "Box 2D" }),
    ));
    e
}

fn ground_2d_preset(world: &mut World, parent: Option<Entity>) -> Entity {
    let e = ops::spawn_preset_raw(world, Preset::Cube, parent);
    world.entity_mut(e).insert((
        PhysicsCollider::new(ColliderShape::Rectangle {
            size: Vec2::new(20.0, 0.5),
        }),
        Transform::from_xyz(0.0, -0.25, 0.0).with_scale(Vec3::new(20.0, 0.5, 1.0)),
        Name::new("Ground 2D"),
    ));
    e
}

fn floor_preset(world: &mut World, parent: Option<Entity>) -> Entity {
    let e = ops::spawn_preset_raw(world, Preset::Cube, parent);
    let size = Vec3::new(20.0, 0.5, 20.0);
    world.entity_mut(e).insert((
        Name::new("Floor"),
        MeshShape::Cuboid { size },
        PhysicsCollider::new(ColliderShape::Box { size }),
        Transform::from_xyz(0.0, -0.25, 0.0),
    ));
    e
}

fn character_preset(world: &mut World, parent: Option<Entity>) -> Entity {
    let e = ops::spawn_preset_raw(world, Preset::Capsule, parent);
    let collider = fitted_collider(world, e, None);
    world.entity_mut(e).insert((
        Name::new("Character"),
        CharacterBody {
            player_input: true,
            ..default()
        },
        collider,
        Transform::from_xyz(0.0, 1.5, 0.0),
    ));
    e
}

fn sensor_preset(world: &mut World, parent: Option<Entity>) -> Entity {
    let e = crate::create::empty_object(world, "Sensor", parent);
    world.entity_mut(e).insert((
        PhysicsCollider::new(ColliderShape::Box {
            size: Vec3::splat(2.0),
        })
        .sensor(),
        Transform::from_xyz(0.0, 1.0, 0.0),
    ));
    e
}

// ---------------------------------------------------------------- fitting

/// The collider shape matching a primitive mesh exactly.
fn shape_for_mesh(shape: &MeshShape) -> (ColliderShape, Vec3) {
    match *shape {
        MeshShape::Cuboid { size } => (ColliderShape::Box { size }, Vec3::ZERO),
        MeshShape::Sphere { radius } => (ColliderShape::Sphere { radius }, Vec3::ZERO),
        MeshShape::Plane { size } => (
            ColliderShape::Box {
                size: Vec3::new(size.x, 0.02, size.y),
            },
            Vec3::new(0.0, -0.01, 0.0),
        ),
        MeshShape::Cylinder { radius, height } => {
            (ColliderShape::Cylinder { radius, height }, Vec3::ZERO)
        }
        MeshShape::Capsule { radius, length } => {
            (ColliderShape::Capsule { radius, length }, Vec3::ZERO)
        }
        MeshShape::Torus { .. } => (ColliderShape::ConvexHull, Vec3::ZERO),
    }
}

/// Fit `kind` (or the best shape when `None`) to bounds `lo..hi`.
pub fn fit_to_bounds(kind: Option<&ColliderShape>, lo: Vec3, hi: Vec3) -> (ColliderShape, Vec3) {
    let size = (hi - lo).max(Vec3::splat(1e-3));
    let center = (lo + hi) * 0.5;
    let half = size * 0.5;
    let radial = half.x.max(half.z);
    let shape = match kind {
        None | Some(ColliderShape::Box { .. }) => ColliderShape::Box { size },
        Some(ColliderShape::Sphere { .. }) => ColliderShape::Sphere {
            radius: half.max_element(),
        },
        Some(ColliderShape::Capsule { .. }) => ColliderShape::Capsule {
            radius: radial,
            length: (size.y - 2.0 * radial).max(0.0),
        },
        Some(ColliderShape::Cylinder { .. }) => ColliderShape::Cylinder {
            radius: radial,
            height: size.y,
        },
        Some(other) => return (other.clone(), Vec3::ZERO),
    };
    (shape, center)
}

/// Mesh bounds of an object (own mesh or its model's meshes), local space.
pub fn mesh_bounds(world: &mut World, e: Entity) -> Option<(Vec3, Vec3)> {
    let gt = *world.get::<GlobalTransform>(e)?;
    let own = world.get::<Mesh3d>(e).cloned();
    let mut descendants: Vec<(Entity, Mesh3d, GlobalTransform)> = Vec::new();
    if own.is_none() {
        let mut stack = vec![e];
        while let Some(x) = stack.pop() {
            if let Some(ch) = world.get::<Children>(x) {
                stack.extend(ch.iter());
            }
            if x != e {
                if let (Some(m), Some(g)) =
                    (world.get::<Mesh3d>(x), world.get::<GlobalTransform>(x))
                {
                    descendants.push((x, m.clone(), *g));
                }
            }
        }
    }
    let refs: Vec<(Entity, &Mesh3d, &GlobalTransform)> =
        descendants.iter().map(|(x, m, g)| (*x, m, g)).collect();
    let (verts, _) = object_geometry(
        world.resource::<Assets<Mesh>>(),
        e,
        own.as_ref(),
        &gt,
        &refs,
    )?;
    object_bounds(&verts)
}

/// A collider for `e` fitted to its mesh. `current` keeps its shape kind and
/// settings (sensor, layers); otherwise the best-matching shape is chosen.
pub fn fitted_collider(
    world: &mut World,
    e: Entity,
    current: Option<&PhysicsCollider>,
) -> PhysicsCollider {
    let mut out = current.cloned().unwrap_or_default();
    let kind = current.map(|c| &c.shape);
    if let Some(mesh_shape) = world.get::<MeshShape>(e).cloned() {
        let (exact, offset) = shape_for_mesh(&mesh_shape);
        // The exact primitive when the kind matches (or none was chosen).
        if kind.is_none_or(|k| std::mem::discriminant(k) == std::mem::discriminant(&exact)) {
            out.shape = exact;
            out.offset = offset;
            return out;
        }
        let m = mesh_shape.to_mesh();
        if let Some(positions) = m
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .and_then(|a| a.as_float3())
        {
            let verts: Vec<Vec3> = positions.iter().map(|p| Vec3::from(*p)).collect();
            if let Some((lo, hi)) = object_bounds(&verts) {
                (out.shape, out.offset) = fit_to_bounds(kind, lo, hi);
            }
        }
        return out;
    }
    match mesh_bounds(world, e) {
        Some((lo, hi)) => (out.shape, out.offset) = fit_to_bounds(kind, lo, hi),
        None if current.is_none() && world.get::<becy_runtime::ModelInstance>(e).is_some() => {
            // Model still loading: hull it once its meshes arrive.
            out.shape = ColliderShape::ConvexHull;
        }
        None => {}
    }
    out
}

/// Refit the object's collider to its mesh (undoable).
pub fn fit_collider(world: &mut World, e: Entity) {
    let Some(current) = world.get::<PhysicsCollider>(e).cloned() else {
        return;
    };
    let Some(id) = world.get::<EditorId>(e).copied() else {
        return;
    };
    let fitted = fitted_collider(world, e, Some(&current));
    if fitted == current {
        world
            .resource::<ConsoleLog>()
            .info("Collider already fits the mesh");
        return;
    }
    match SetComponent::typed(world, id, fitted) {
        Ok(mut cmd) => {
            cmd.label = "Fit collider".into();
            let _ = history::execute(world, cmd);
        }
        Err(err) => world.resource::<ConsoleLog>().error(err),
    }
}

// ---------------------------------------------------------------- debug view

fn apply_debug_view(
    view: Res<PhysicsDebugView>,
    mut store: ResMut<GizmoConfigStore>,
    mut done: Local<bool>,
) {
    if *done && !view.is_changed() {
        return;
    }
    *done = true;
    let (config, gizmos) = store.config_mut::<PhysicsGizmos>();
    config.enabled = true;
    config.render_layers = if view.in_game_view {
        RenderLayers::from_layers(&[0, EDITOR_GIZMO_LAYER])
    } else {
        RenderLayers::layer(EDITOR_GIZMO_LAYER)
    };
    let all = PhysicsGizmos::default();
    let mut g = PhysicsGizmos::none();
    if view.colliders {
        g.collider_color = Some(Color::srgb(1.0, 0.6, 0.1));
        g.sleeping_color_multiplier = all.sleeping_color_multiplier;
        g.fast_body_color = all.fast_body_color;
    }
    if view.bodies {
        g.axis_lengths = all.axis_lengths;
        g.sleeping_color_multiplier = all.sleeping_color_multiplier;
    }
    if view.contacts {
        g.contact_point_color = Some(Color::srgb(1.0, 0.2, 0.2));
        g.contact_normal_color = Some(Color::srgb(1.0, 1.0, 0.2));
    }
    if view.rays {
        g.raycast_color = all.raycast_color;
        g.raycast_point_color = all.raycast_point_color;
        g.raycast_normal_color = all.raycast_normal_color;
        g.shapecast_color = all.shapecast_color;
        g.shapecast_shape_color = all.shapecast_shape_color;
        g.shapecast_point_color = all.shapecast_point_color;
        g.shapecast_normal_color = all.shapecast_normal_color;
    }
    if view.joints {
        g.joint_anchor_color = all.joint_anchor_color;
        g.joint_separation_color = all.joint_separation_color;
    }
    if view.bounds {
        g.aabb_color = Some(Color::srgba(0.6, 0.6, 1.0, 0.6));
    }
    *gizmos = g;
}

/// The Physics section of the viewport's view menu.
pub fn debug_menu(ui: &mut Ui, view: &mut PhysicsDebugView) {
    ui.menu_button("Physics", |ui| {
        ui.checkbox(&mut view.colliders, "Show colliders");
        ui.checkbox(&mut view.bodies, "Show rigid bodies")
            .on_hover_text("Body axes; sleeping bodies are dimmed");
        ui.checkbox(&mut view.contacts, "Show contacts")
            .on_hover_text("Contact points and normals (while simulating)");
        ui.checkbox(&mut view.rays, "Show rays")
            .on_hover_text("Physics Ray components and shape casts");
        ui.checkbox(&mut view.joints, "Show joints");
        ui.checkbox(&mut view.bounds, "Show bounds (AABB)");
        ui.separator();
        ui.checkbox(&mut view.in_game_view, "Also in game view");
    });
}

fn editor_view_active(cams: &Query<&Camera, With<crate::viewport::EditorCamera>>) -> bool {
    cams.iter().next().is_some_and(|c| c.is_active)
}

/// Outline the selected objects' colliders.
fn draw_selected_colliders(
    // Avian's shape drawing lives on its own gizmo group (always enabled; see `apply_debug_view`).
    mut gizmos: Gizmos<PhysicsGizmos>,
    selection: Res<Selection>,
    colliders: Query<(&EditorId, &Collider, &GlobalTransform)>,
    cams: Query<&Camera, With<crate::viewport::EditorCamera>>,
) {
    if selection.is_empty() || !editor_view_active(&cams) {
        return;
    }
    for (id, c, gt) in &colliders {
        if selection.contains(*id) {
            let (_, rot, pos) = gt.to_scale_rotation_translation();
            gizmos.draw_collider(c, pos, rot, Color::srgb(0.3, 1.0, 0.5));
        }
    }
}

/// Joint anchors, axes and connections (while editing; Avian draws the live
/// joints while simulating).
fn draw_joints(
    mut gizmos: Gizmos,
    view: Res<PhysicsDebugView>,
    selection: Res<Selection>,
    joints: Query<(&EditorId, &PhysicsJoint, &GlobalTransform)>,
    targets: Query<&GlobalTransform>,
    index: Res<EntityIndex>,
    state: Res<State<PlayState>>,
    cams: Query<&Camera, With<crate::viewport::EditorCamera>>,
) {
    if *state.get() != PlayState::Edit || !editor_view_active(&cams) {
        return;
    }
    for (id, joint, gt) in &joints {
        let selected = selection.contains(*id);
        if !view.joints && !selected {
            continue;
        }
        let color = if selected {
            Color::srgb(1.0, 0.45, 0.85)
        } else {
            Color::srgba(1.0, 0.45, 0.85, 0.6)
        };
        let anchor = gt.transform_point(joint.anchor);
        let (_, rot, _) = gt.to_scale_rotation_translation();
        gizmos.sphere(Isometry3d::from_translation(anchor), 0.08, color);
        match joint
            .connected
            .resolve(&index)
            .and_then(|o| targets.get(o).ok())
        {
            Some(other) => {
                gizmos.line(anchor, other.translation(), color);
            }
            None => {
                // Pinned to the world: a small cross under the anchor.
                gizmos.line(anchor, anchor - Vec3::Y * 0.3, color);
                gizmos.line(
                    anchor - Vec3::new(0.2, 0.3, 0.0),
                    anchor + Vec3::new(0.2, -0.3, 0.0),
                    color,
                );
                gizmos.line(
                    anchor - Vec3::new(0.0, 0.3, 0.2),
                    anchor + Vec3::new(0.0, -0.3, 0.2),
                    color,
                );
            }
        }
        match &joint.joint {
            JointType::Hinge { axis, .. } | JointType::Slider { axis, .. } => {
                let dir = rot * axis.try_normalize().unwrap_or(Vec3::X) * 0.6;
                gizmos.arrow(anchor - dir, anchor + dir, color);
            }
            _ => {}
        }
    }
}

/// Surface physics problems in the console once.
fn report_problems(
    log: Res<ConsoleLog>,
    joints: Query<(&JointError, Option<&Name>), Added<JointError>>,
    pending: Query<Option<&Name>, Added<PendingCollider>>,
    state: Res<State<PlayState>>,
) {
    for (err, name) in &joints {
        log.warn(format!(
            "Joint on '{}' not created: {}",
            name.map(|n| n.as_str()).unwrap_or("object"),
            err.0
        ));
    }
    // Pending colliders are normal while assets load; only worth a debug note.
    if *state.get() != PlayState::Edit {
        for name in &pending {
            log.push(
                LogLevel::Debug,
                "physics",
                format!(
                    "Collider on '{}' waits for its mesh to load",
                    name.map(|n| n.as_str()).unwrap_or("object")
                ),
            );
        }
    }
}

// ---------------------------------------------------------------- scene panel

/// Physics section of the Scene panel (gravity, substeps).
pub fn settings_ui(world: &mut World, ui: &mut Ui) {
    let before = world
        .get_resource::<PhysicsSettings>()
        .cloned()
        .unwrap_or_default();
    let mut edited = before.clone();
    let registry_arc = world.resource::<AppTypeRegistry>().clone();
    let mut reset = false;
    let changed = egui::CollapsingHeader::new(RichText::new("Physics").strong())
        .default_open(false)
        .show(ui, |ui| {
            if ui.small_button("Reset").clicked() {
                reset = true;
            }
            let registry = registry_arc.read();
            let cx = ReflectCx::new(&registry, &[], &[]);
            edit_default(ui, &mut edited, &cx, egui::Id::new("physics_settings"))
        })
        .body_returned
        .unwrap_or(false);
    if reset {
        let _ = history::execute(
            world,
            SetResource {
                before,
                after: PhysicsSettings::default(),
                label: "Reset physics settings".into(),
            },
        );
    } else if changed && edited != before {
        let _ = history::execute_gesture(
            world,
            SetResource {
                before,
                after: edited,
                label: "Edit physics settings".into(),
            },
        );
    }
}
