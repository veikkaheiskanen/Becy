//! Editing paths ([`PathShape`] + [`PathPoint`] children, see
//! `becy_runtime::path`).
//!
//! Points are ordinary scene objects, so selecting, moving (the Move tool),
//! deleting, duplicating and undo already work. This module adds:
//!
//! * drawing: the line through every path's points (closed or open), its
//!   width band, and a marker on each point; the selected path is bright;
//! * Create ▸ Path (an open path with three points) and Create ▸ Closed Path;
//! * commands (Command Palette, Edit ▸ Path): **Add Point** (after the
//!   selected point, or at the end of the selected path), **Insert Point
//!   Before**, **Reverse Path**, **Select Path Points**.

use crate::history::{self, SetSiblingIndex, SpawnObjects};
use crate::state::*;
use crate::viewport::EditorCamera;
use becy_runtime::path::{PathPoint, PathShape, point_entities};
use becy_runtime::prelude::*;
use bevy::prelude::*;
use std::sync::Arc;

pub struct PathEditPlugin;

impl Plugin for PathEditPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, draw_paths);
        let mut create = app
            .world_mut()
            .resource_mut::<crate::create::CreateRegistry>();
        create.add("Path/Path", "A line through control points (roads, rivers, fences, routes); move the points with the Move tool", Arc::new(|w, parent| new_path(w, parent, false)));
        create.add(
            "Path/Closed Path",
            "An outline through control points (a lake shore, an area)",
            Arc::new(|w, parent| new_path(w, parent, true)),
        );
    }
}

fn new_path(world: &mut World, parent: Option<Entity>, closed: bool) -> Entity {
    let e = crate::create::empty_object(world, if closed { "Closed Path" } else { "Path" }, parent);
    world.entity_mut(e).insert(PathShape {
        closed,
        ..default()
    });
    let pts: &[Vec3] = if closed {
        &[
            Vec3::new(-2.0, 0.0, -2.0),
            Vec3::new(2.0, 0.0, -2.0),
            Vec3::new(2.0, 0.0, 2.0),
            Vec3::new(-2.0, 0.0, 2.0),
        ]
    } else {
        &[
            Vec3::new(-3.0, 0.0, 0.0),
            Vec3::ZERO,
            Vec3::new(3.0, 0.0, 0.0),
        ]
    };
    for (i, p) in pts.iter().enumerate() {
        spawn_point(world, e, *p, i);
    }
    e
}

fn spawn_point(world: &mut World, path: Entity, local: Vec3, n: usize) -> Entity {
    let p = crate::create::empty_object(world, &format!("Point {n}"), Some(path));
    world
        .entity_mut(p)
        .insert((PathPoint, Transform::from_translation(local)));
    p
}

/// The path a selection refers to: the selected path, or the path of the
/// selected point. Returns (path, selected point if any).
pub fn selected_path(world: &World) -> Option<(Entity, Option<Entity>)> {
    let e = primary_entity(world)?;
    if world.get::<PathShape>(e).is_some() {
        return Some((e, None));
    }
    if world.get::<PathPoint>(e).is_some() {
        let parent = world.get::<ChildOf>(e)?.parent();
        return world
            .get::<PathShape>(parent)
            .is_some()
            .then_some((parent, Some(e)));
    }
    None
}

/// Add a point after the selected one (between it and the next, or past the
/// end), or at the end of the selected path. One undo step; the new point
/// is selected so you can drag it right away.
pub fn add_point(world: &mut World, before: bool) {
    let Some((path, sel)) = selected_path(world) else {
        return;
    };
    let points = point_entities(world, path);
    let local = |w: &World, e: Entity| {
        w.get::<Transform>(e)
            .map(|t| t.translation)
            .unwrap_or_default()
    };
    let closed = world.get::<PathShape>(path).is_some_and(|p| p.closed);
    // Where in the list, and where in space.
    let (index_in_points, pos) = match (
        sel.and_then(|s| points.iter().position(|p| *p == s)),
        points.len(),
    ) {
        (_, 0) => (0, Vec3::ZERO),
        (None, n) => {
            let last = local(world, points[n - 1]);
            let dir = if n > 1 {
                (last - local(world, points[n - 2])).normalize_or(Vec3::X)
            } else {
                Vec3::X
            };
            let step = if n > 1 {
                last.distance(local(world, points[n - 2])).max(1.0)
            } else {
                2.0
            };
            (n, last + dir * step)
        }
        (Some(i), n) => {
            let here = local(world, points[i]);
            let other = if before {
                (i > 0 || closed).then(|| local(world, points[(i + n - 1) % n]))
            } else {
                (i + 1 < n || closed).then(|| local(world, points[(i + 1) % n]))
            };
            let pos = match other {
                Some(o) => (here + o) * 0.5,
                None => {
                    // Past an end: continue the line.
                    let prev = if before {
                        points.get(1)
                    } else {
                        i.checked_sub(1).and_then(|j| points.get(j))
                    };
                    let dir = prev
                        .map(|p| (here - local(world, *p)).normalize_or(Vec3::X))
                        .unwrap_or(Vec3::X);
                    here + dir
                        * prev
                            .map(|p| here.distance(local(world, *p)))
                            .unwrap_or(2.0)
                            .max(1.0)
                }
            };
            (if before { i } else { i + 1 }, pos)
        }
    };
    history::begin(world, "Add Path Point");
    let p = spawn_point(world, path, pos, points.len());
    let cmd = SpawnObjects::capture(world, "Add Path Point", &[p]);
    history::record(world, cmd);
    // Children may hold non-point objects too: place the new one right
    // after (or before) its neighbour among all children.
    let anchor = if index_in_points < points.len() {
        Some(points[index_in_points])
    } else {
        None
    };
    if let (Some(anchor), Some(id)) = (anchor, world.get::<EditorId>(p).copied()) {
        if let Some(i) = history::sibling_index(world, anchor) {
            let _ = history::execute(world, SetSiblingIndex::new(id, i));
        }
    }
    if let Some(id) = world.get::<EditorId>(p).copied() {
        world.resource_mut::<Selection>().set(id);
    }
    history::commit(world);
}

/// Reverse the order of the selected path's points.
pub fn reverse_path(world: &mut World) {
    let Some((path, _)) = selected_path(world) else {
        return;
    };
    let points = point_entities(world, path);
    let indices: Vec<usize> = points
        .iter()
        .filter_map(|p| history::sibling_index(world, *p))
        .collect();
    if indices.len() != points.len() {
        return;
    }
    history::begin(world, "Reverse Path");
    for (k, p) in points.iter().rev().enumerate() {
        if let Some(id) = world.get::<EditorId>(*p).copied() {
            let _ = history::execute(world, SetSiblingIndex::new(id, indices[k]));
        }
    }
    history::commit(world);
}

/// Select every point of the selected path (move them together).
pub fn select_points(world: &mut World) {
    let Some((path, _)) = selected_path(world) else {
        return;
    };
    let ids: Vec<EditorId> = point_entities(world, path)
        .into_iter()
        .filter_map(|p| world.get::<EditorId>(p).copied())
        .collect();
    world.resource_mut::<Selection>().set_many(ids);
}

/// Commands for the palette and menus.
pub fn commands(world: &World) -> Vec<crate::commands::Command> {
    let on = selected_path(world).is_some() && crate::ops::is_editing(world);
    let mk = |id: &str, label: &str, run: fn(&mut World)| crate::commands::Command {
        id: id.into(),
        label: label.into(),
        category: "Path".into(),
        shortcut: None,
        enabled: on,
        run: Arc::new(run),
    };
    vec![
        mk("path:add_point", "Path: Add Point", |w| add_point(w, false)),
        mk("path:insert_point", "Path: Insert Point Before", |w| {
            add_point(w, true)
        }),
        mk("path:reverse", "Path: Reverse", reverse_path),
        mk(
            "path:select_points",
            "Path: Select All Points",
            select_points,
        ),
    ]
}

#[allow(clippy::type_complexity)]
fn draw_paths(
    mut gizmos: Gizmos,
    selection: Res<Selection>,
    paths: Query<(&EditorId, &PathShape, &GlobalTransform, Option<&Children>)>,
    points: Query<(&EditorId, &GlobalTransform), With<PathPoint>>,
    editor_cam: Query<(&Camera, &GlobalTransform), With<EditorCamera>>,
) {
    let Ok((cam, cam_t)) = editor_cam.single() else {
        return;
    };
    if !cam.is_active {
        return;
    }
    let eye = cam_t.translation();
    for (id, path, _gt, children) in &paths {
        let pts: Vec<(EditorId, Vec3)> = children
            .map(|c| {
                c.iter()
                    .filter_map(|c| points.get(c).ok().map(|(i, g)| (*i, g.translation())))
                    .collect()
            })
            .unwrap_or_default();
        let selected = selection.contains(*id) || pts.iter().any(|(i, _)| selection.contains(*i));
        let base = path.color.to_srgba();
        let color = if selected {
            Color::Srgba(base)
        } else {
            Color::Srgba(base.with_alpha(base.alpha * 0.45))
        };
        let line: Vec<Vec3> = pts.iter().map(|(_, p)| *p).collect();
        if line.len() >= 2 {
            gizmos.linestrip(
                line.iter().copied().chain(path.closed.then(|| line[0])),
                color,
            );
            if path.width > 0.0 {
                // The band each side, offset across the line in plan.
                for side in [-0.5f32, 0.5] {
                    let n = line.len();
                    let band: Vec<Vec3> = (0..n)
                        .map(|i| {
                            let a = line[if i == 0 {
                                if path.closed { n - 1 } else { 0 }
                            } else {
                                i - 1
                            }];
                            let b = line[if i + 1 == n {
                                if path.closed { 0 } else { n - 1 }
                            } else {
                                i + 1
                            }];
                            let d = (b - a).with_y(0.0).normalize_or(Vec3::X);
                            line[i] + Vec3::new(-d.z, 0.0, d.x) * path.width * side
                        })
                        .collect();
                    gizmos.linestrip(
                        band.iter().copied().chain(path.closed.then(|| band[0])),
                        color.with_alpha(color.alpha() * 0.5),
                    );
                }
            }
        }
        if selected {
            for (pid, p) in &pts {
                // Constant on screen: about half a degree.
                let r = (p.distance(eye) * 0.006).max(0.08);
                let c = if selection.contains(*pid) {
                    Color::WHITE
                } else {
                    color
                };
                gizmos.sphere(Isometry3d::from_translation(*p), r, c);
            }
            if let Some((_, first)) = pts.first() {
                let r = (first.distance(eye) * 0.012).max(0.15);
                gizmos.circle(
                    Isometry3d::new(*first, Quat::from_rotation_x(std::f32::consts::FRAC_PI_2)),
                    r,
                    color,
                );
            }
        }
    }
}
