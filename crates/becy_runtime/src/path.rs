//! Paths: polylines and outlines authored as scene objects.
//!
//! A [`PathShape`] is an object whose children marked [`PathPoint`] are its control
//! points, in hierarchy order. Because every point is an ordinary scene
//! object, the editor's Move tool, undo, copy/paste, prefabs and the Hierarchy
//! all work on them with no special code; the editor adds the drawing (the
//! line through the points, closed or open), Create ▸ Path, and commands to
//! add, insert and remove points.
//!
//! Games read a path with [`path_points`] (world positions) or
//! [`path_points_local`] and turn it into whatever they need: a road, a
//! river, a fence, a lake shore, a patrol route, a camera rail.

use crate::inspect::{ComponentCategory, InspectorRange};
use bevy::prelude::*;

/// A polyline (or closed outline) through the [`PathPoint`] children of this
/// object, in their Hierarchy order.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Clone, @ComponentCategory("Gameplay"))]
pub struct PathShape {
    /// Join the last point back to the first (a lake shore, a field edge).
    pub closed: bool,
    /// Colour of the line in the editor.
    pub color: Color,
    /// Width shown around the line in the editor (0 = just the line), e.g. a road's width.
    #[reflect(@InspectorRange::new(0.0, 100.0))]
    pub width: f32,
}

impl Default for PathShape {
    fn default() -> Self {
        Self {
            closed: false,
            color: Color::srgb(1.0, 0.75, 0.2),
            width: 0.0,
        }
    }
}

/// A control point of the parent [`PathShape`].
#[derive(Component, Reflect, Clone, Copy, Default, Debug, PartialEq)]
#[reflect(Component, Default, Clone, @ComponentCategory("Gameplay"))]
pub struct PathPoint;

/// The path's control points in world space, in order. Works on a `World`
/// directly (editor tools, exporters, one-off builds).
pub fn path_points(world: &World, path: Entity) -> Vec<Vec3> {
    point_entities(world, path)
        .into_iter()
        .filter_map(|e| {
            world
                .get::<GlobalTransform>(e)
                .map(|g| g.translation())
                .or_else(|| world.get::<Transform>(e).map(|t| world_of(world, e, t)))
        })
        .collect()
}

/// The path's control points relative to the path object (its `Transform`
/// is not applied).
pub fn path_points_local(world: &World, path: Entity) -> Vec<Vec3> {
    point_entities(world, path)
        .into_iter()
        .filter_map(|e| world.get::<Transform>(e).map(|t| t.translation))
        .collect()
}

/// The point entities of a path, in order.
pub fn point_entities(world: &World, path: Entity) -> Vec<Entity> {
    world
        .get::<Children>(path)
        .map(|c| {
            c.iter()
                .filter(|e| world.get::<PathPoint>(*e).is_some())
                .collect()
        })
        .unwrap_or_default()
}

/// World position from the authored transforms up the hierarchy (for points
/// whose `GlobalTransform` hasn't been propagated yet, e.g. just spawned).
fn world_of(world: &World, e: Entity, t: &Transform) -> Vec3 {
    let mut m = t.to_matrix();
    let mut cur = e;
    while let Some(parent) = world.get::<ChildOf>(cur).map(|c| c.parent()) {
        if let Some(pt) = world.get::<Transform>(parent) {
            m = pt.to_matrix() * m;
        }
        cur = parent;
    }
    m.transform_point3(Vec3::ZERO)
}

pub(crate) fn plugin(app: &mut App) {
    app.register_type::<PathShape>()
        .register_type::<PathPoint>();
}
