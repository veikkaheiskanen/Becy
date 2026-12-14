//! Collider tool (C): drag handles on the selected object's collider to
//! resize it in the viewport.
//!
//! * Box: one handle per face. Dragging moves that face only; the opposite
//!   face stays put (the collider's offset shifts by half the change).
//! * Sphere: a radius handle. Capsule and cylinder: a radius handle and
//!   top/bottom handles for the length/height (one-sided, like boxes).
//! * One drag = one undo step (`SetComponent` inside a transaction).
//! Other shapes (hulls, meshes, heightfields) follow the mesh: use Fit to
//! Mesh or the Inspector.

use super::{EditorTool, ToolGizmos, ViewportInput};
use crate::history::{self, SetComponent};
use crate::state::*;
use becy_runtime::physics::{ColliderShape, PhysicsCollider};
use becy_runtime::prelude::*;
use bevy::prelude::*;

/// What a handle changes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HandleKind {
    /// Box face: axis 0..3 and side ±1.
    BoxFace { axis: usize, side: f32 },
    /// Radius along the local X axis.
    Radius,
    /// Capsule length / cylinder height end, side ±1 (along local Y).
    End { side: f32 },
}

#[derive(Clone, Copy, Debug)]
pub struct Handle {
    pub kind: HandleKind,
    /// Local-space position (collider space, offset included).
    pub local: Vec3,
    /// Local-space drag direction.
    pub dir: Vec3,
}

/// The handles of a collider (local space).
pub fn handles(pc: &PhysicsCollider) -> Vec<Handle> {
    let o = pc.offset;
    match pc.shape {
        ColliderShape::Box { size } => {
            let mut v = Vec::new();
            for axis in 0..3 {
                for side in [-1.0f32, 1.0] {
                    let mut dir = Vec3::ZERO;
                    dir[axis] = side;
                    v.push(Handle {
                        kind: HandleKind::BoxFace { axis, side },
                        local: o + dir * size[axis] * 0.5,
                        dir,
                    });
                }
            }
            v
        }
        ColliderShape::Sphere { radius } => vec![Handle {
            kind: HandleKind::Radius,
            local: o + Vec3::X * radius,
            dir: Vec3::X,
        }],
        ColliderShape::Capsule { radius, length } => vec![
            Handle {
                kind: HandleKind::Radius,
                local: o + Vec3::X * radius,
                dir: Vec3::X,
            },
            Handle {
                kind: HandleKind::End { side: 1.0 },
                local: o + Vec3::Y * (length * 0.5 + radius),
                dir: Vec3::Y,
            },
            Handle {
                kind: HandleKind::End { side: -1.0 },
                local: o - Vec3::Y * (length * 0.5 + radius),
                dir: Vec3::NEG_Y,
            },
        ],
        ColliderShape::Cylinder { radius, height } => vec![
            Handle {
                kind: HandleKind::Radius,
                local: o + Vec3::X * radius,
                dir: Vec3::X,
            },
            Handle {
                kind: HandleKind::End { side: 1.0 },
                local: o + Vec3::Y * height * 0.5,
                dir: Vec3::Y,
            },
            Handle {
                kind: HandleKind::End { side: -1.0 },
                local: o - Vec3::Y * height * 0.5,
                dir: Vec3::NEG_Y,
            },
        ],
        _ => Vec::new(),
    }
}

/// The collider after dragging a handle `delta` local units along its direction.
pub fn apply_drag(start: &PhysicsCollider, kind: HandleKind, delta: f32) -> PhysicsCollider {
    let mut pc = start.clone();
    match (&mut pc.shape, kind) {
        (ColliderShape::Box { size }, HandleKind::BoxFace { axis, side }) => {
            let new = (size[axis] + delta).max(0.01);
            let grown = new - size[axis];
            size[axis] = new;
            pc.offset[axis] += side * grown * 0.5;
        }
        (
            ColliderShape::Sphere { radius }
            | ColliderShape::Capsule { radius, .. }
            | ColliderShape::Cylinder { radius, .. },
            HandleKind::Radius,
        ) => {
            *radius = (*radius + delta).max(0.01);
        }
        (ColliderShape::Capsule { length, .. }, HandleKind::End { side }) => {
            let new = (*length + delta).max(0.0);
            pc.offset.y += side * (new - *length) * 0.5;
            *length = new;
        }
        (ColliderShape::Cylinder { height, .. }, HandleKind::End { side }) => {
            let new = (*height + delta).max(0.01);
            pc.offset.y += side * (new - *height) * 0.5;
            *height = new;
        }
        _ => {}
    }
    pc
}

struct Drag {
    target: EditorId,
    kind: HandleKind,
    start: PhysicsCollider,
    /// World-space drag line.
    origin: Vec3,
    dir: Vec3,
    /// Local units per world unit along the drag direction.
    scale: f32,
    start_t: f32,
}

#[derive(Default)]
pub struct ColliderTool {
    /// (world position, handle) of the selection's handles this frame.
    shown: Vec<(Vec3, Handle)>,
    transform: Option<GlobalTransform>,
    hot: Option<usize>,
    drag: Option<Drag>,
    collider: Option<PhysicsCollider>,
}

impl EditorTool for ColliderTool {
    fn id(&self) -> &'static str {
        "Collider"
    }
    fn icon(&self) -> &'static str {
        "Collider"
    }
    fn tooltip(&self) -> &'static str {
        "Drag the selected collider's handles to resize it (C)"
    }
    fn update(&mut self, world: &mut World, input: &ViewportInput) -> bool {
        // An active drag owns the pointer.
        if let Some(d) = &self.drag {
            if !input.pressed {
                history::commit(world);
                self.drag = None;
                return true;
            }
            let Some(ray) = input.ray else { return true };
            if let Some(t) = super::gizmo::closest_param_on_line(ray, d.origin, d.dir) {
                let next = apply_drag(&d.start, d.kind, (t - d.start_t) * d.scale);
                if let Some(e) = find_by_id(world, d.target) {
                    if world.get::<PhysicsCollider>(e) != Some(&next) {
                        match SetComponent::typed(world, d.target, next.clone()) {
                            Ok(cmd) => {
                                let _ = history::execute(world, cmd);
                            }
                            Err(e) => world.resource::<ConsoleLog>().error(e),
                        }
                    }
                }
                self.collider = Some(next);
            }
            return true;
        }
        // The selected object's collider handles.
        self.shown.clear();
        self.hot = None;
        let Some(e) = primary_entity(world) else {
            return false;
        };
        let (Some(pc), Some(gt), Some(id)) = (
            world.get::<PhysicsCollider>(e).cloned(),
            world.get::<GlobalTransform>(e).copied(),
            world.get::<EditorId>(e).copied(),
        ) else {
            self.collider = None;
            return false;
        };
        self.transform = Some(gt);
        self.shown = handles(&pc)
            .into_iter()
            .map(|h| (gt.transform_point(h.local), h))
            .collect();
        self.collider = Some(pc.clone());
        if input.navigating || !input.hovered {
            return false;
        }
        let Some(cursor) = input.cursor else {
            return false;
        };
        self.hot = self
            .shown
            .iter()
            .enumerate()
            .filter_map(|(i, (p, _))| input.to_screen(*p).map(|s| (i, s.distance(cursor))))
            .filter(|(_, d)| *d < 10.0)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i);
        if input.just_pressed {
            if let (Some(i), Some(ray)) = (self.hot, input.ray) {
                let (p, h) = self.shown[i];
                let dir_world = gt.affine().transform_vector3(h.dir);
                let len = dir_world.length().max(1e-6);
                let dir = dir_world / len;
                if let Some(start_t) = super::gizmo::closest_param_on_line(ray, p, dir) {
                    history::begin(world, "Resize collider");
                    self.drag = Some(Drag {
                        target: id,
                        kind: h.kind,
                        start: pc,
                        origin: p,
                        dir,
                        scale: 1.0 / len,
                        start_t,
                    });
                    return true;
                }
            }
        }
        false
    }
    fn draw_gizmos(&self, input: &ViewportInput, gizmos: &mut Gizmos<ToolGizmos>) {
        let (Some(gt), Some(pc)) = (self.transform, self.collider.as_ref()) else {
            return;
        };
        let color = Color::srgb(0.3, 1.0, 0.5);
        // Outline of the shape.
        let (_, rot, _) = gt.to_scale_rotation_translation();
        let center = gt.transform_point(pc.offset);
        match pc.shape {
            ColliderShape::Box { size } => {
                let t = Transform::from_translation(center)
                    .with_rotation(rot)
                    .with_scale(gt.compute_transform().scale * size);
                gizmos.cube(t, color);
            }
            ColliderShape::Sphere { radius } => {
                gizmos.sphere(
                    Isometry3d::new(center, rot),
                    radius * gt.compute_transform().scale.max_element(),
                    color,
                );
            }
            _ => {}
        }
        let handles: Vec<(Vec3, Handle)> = match &self.drag {
            Some(_) => handles(pc)
                .into_iter()
                .map(|h| (gt.transform_point(h.local), h))
                .collect(),
            None => self.shown.clone(),
        };
        for (i, (p, _)) in handles.iter().enumerate() {
            let hot = self.hot == Some(i)
                || self
                    .drag
                    .as_ref()
                    .is_some_and(|d| handles.get(i).is_some_and(|(_, h)| h.kind == d.kind));
            let r = input.world_per_pixel(*p) * if hot { 7.0 } else { 5.0 };
            gizmos.sphere(
                Isometry3d::from_translation(*p),
                r,
                if hot {
                    Color::srgb(1.0, 0.9, 0.2)
                } else {
                    color
                },
            );
        }
    }
    fn cancel(&mut self, world: &mut World) -> bool {
        if self.drag.take().is_some() {
            history::cancel(world);
            return true;
        }
        false
    }
}
