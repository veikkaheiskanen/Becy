//! Reusable transform-gizmo framework: handle geometry, hit testing, drag
//! math, snapping and drawing. The math is pure (no World access) so it can
//! be unit-tested; [`super::TransformTool`] wires it to selection + commands.

use super::{ToolGizmos, ViewportInput};
use bevy::prelude::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Space {
    World,
    Local,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PivotMode {
    /// Gizmo on the active object; each object rotates/scales about its own origin.
    Pivot,
    /// Gizmo at the selection's centre; objects rotate/scale about it.
    Center,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GizmoMode {
    Translate,
    Rotate,
    Scale,
    Universal,
}

#[derive(Resource, Clone, Debug)]
pub struct GizmoSettings {
    pub space: Space,
    pub pivot: PivotMode,
    /// Incremental snapping (hold Ctrl/Cmd to invert while dragging).
    pub snap: bool,
    pub translate_snap: f32,
    pub rotate_snap_degrees: f32,
    pub scale_snap: f32,
    /// Snap final positions to the world grid instead of moving in increments.
    pub grid_snap: bool,
    /// GizmoHandle length in screen pixels.
    pub size_px: f32,
}

impl Default for GizmoSettings {
    fn default() -> Self {
        Self {
            space: Space::World,
            pivot: PivotMode::Pivot,
            snap: false,
            translate_snap: 0.5,
            rotate_snap_degrees: 15.0,
            scale_snap: 0.1,
            grid_snap: false,
            size_px: 90.0,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GizmoHandle {
    Axis(usize),
    /// Plane handle; the index is the plane's *normal* axis.
    Plane(usize),
    /// Free move in the camera plane.
    ViewPlane,
    Ring(usize),
    ScaleAxis(usize),
    ScaleUniform,
}

/// Where the gizmo is and how it is oriented.
#[derive(Clone, Copy, Debug)]
pub struct GizmoFrame {
    pub origin: Vec3,
    pub rotation: Quat,
    /// World-space handle length.
    pub size: f32,
}

impl GizmoFrame {
    pub fn axis(&self, i: usize) -> Vec3 {
        self.rotation * [Vec3::X, Vec3::Y, Vec3::Z][i]
    }
}

pub const AXIS_COLORS: [Color; 3] = [
    Color::srgb(0.93, 0.25, 0.3),
    Color::srgb(0.45, 0.85, 0.2),
    Color::srgb(0.2, 0.5, 0.95),
];
pub const HOT: Color = Color::srgb(1.0, 0.85, 0.15);
const RING_RADIUS: f32 = 1.0;
const UNIVERSAL_RING_RADIUS: f32 = 1.3;
const PLANE_MIN: f32 = 0.22;
const PLANE_MAX: f32 = 0.42;

fn ring_radius(mode: GizmoMode) -> f32 {
    if mode == GizmoMode::Universal {
        UNIVERSAL_RING_RADIUS
    } else {
        RING_RADIUS
    }
}

pub fn handles_for(mode: GizmoMode) -> Vec<GizmoHandle> {
    let mut v = Vec::new();
    match mode {
        GizmoMode::Translate => {
            v.push(GizmoHandle::ViewPlane);
            v.extend((0..3).map(GizmoHandle::Plane));
            v.extend((0..3).map(GizmoHandle::Axis));
        }
        GizmoMode::Rotate => v.extend((0..3).map(GizmoHandle::Ring)),
        GizmoMode::Scale => {
            v.push(GizmoHandle::ScaleUniform);
            v.extend((0..3).map(GizmoHandle::ScaleAxis));
        }
        GizmoMode::Universal => {
            v.push(GizmoHandle::ScaleUniform);
            v.extend((0..3).map(GizmoHandle::Plane));
            v.extend((0..3).map(GizmoHandle::Axis));
            v.extend((0..3).map(GizmoHandle::Ring));
        }
    }
    v
}

// ---------------------------------------------------------------- geometry helpers

pub fn dist_to_segment(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_squared().max(1e-6)).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

/// Parameter `t` along the line `origin + t*dir` closest to the ray.
pub fn closest_param_on_line(ray: Ray3d, origin: Vec3, dir: Vec3) -> Option<f32> {
    let d1 = *ray.direction;
    let r = ray.origin - origin;
    let a = dir.dot(dir);
    let b = dir.dot(d1);
    let e = d1.dot(d1);
    let denom = a * e - b * b;
    if denom.abs() < 1e-6 {
        return None; // ray parallel to the axis
    }
    let c = dir.dot(r);
    let f = d1.dot(r);
    Some((c * e - b * f) / denom)
}

pub fn ray_plane(ray: Ray3d, origin: Vec3, normal: Vec3) -> Option<Vec3> {
    let n = Dir3::new(normal).ok()?;
    let d = ray.intersect_plane(origin, InfinitePlane3d::new(n))?;
    Some(ray.get_point(d))
}

pub fn snap(value: f32, step: f32) -> f32 {
    if step <= 0.0 {
        value
    } else {
        (value / step).round() * step
    }
}

/// Signed angle from `a` to `b` around `axis`.
pub fn signed_angle(a: Vec3, b: Vec3, axis: Vec3) -> f32 {
    a.cross(b).dot(axis).atan2(a.dot(b))
}

/// Normal used for a translate plane drag: either the handle's plane
/// normal, or the camera's view direction.
pub fn drag_plane_normal(handle: GizmoHandle, frame: &GizmoFrame, view_dir: Vec3) -> Vec3 {
    match handle {
        GizmoHandle::Plane(i) => frame.axis(i),
        GizmoHandle::Ring(i) => frame.axis(i),
        _ => view_dir,
    }
}

// ---------------------------------------------------------------- hit testing

/// Find the handle under the cursor (screen-space distances, in pixels).
pub fn hit_test(mode: GizmoMode, frame: &GizmoFrame, input: &ViewportInput) -> Option<GizmoHandle> {
    let cursor = input.cursor?;
    let ray = input.ray?;
    let o = input.to_screen(frame.origin)?;
    let mut best: Option<(GizmoHandle, f32)> = None;
    let mut consider = |h: GizmoHandle, d: f32, threshold: f32| {
        if d <= threshold && best.is_none_or(|(_, bd)| d < bd) {
            best = Some((h, d));
        }
    };
    for h in handles_for(mode) {
        match h {
            GizmoHandle::ViewPlane | GizmoHandle::ScaleUniform => {
                consider(h, cursor.distance(o) * 0.5, 6.0)
            }
            GizmoHandle::Axis(i) => {
                let Some(end) = input.to_screen(frame.origin + frame.axis(i) * frame.size) else {
                    continue;
                };
                let Some(start) = input.to_screen(frame.origin + frame.axis(i) * frame.size * 0.15)
                else {
                    continue;
                };
                consider(h, dist_to_segment(cursor, start, end), 8.0);
            }
            GizmoHandle::ScaleAxis(i) => {
                let Some(end) = input.to_screen(frame.origin + frame.axis(i) * frame.size) else {
                    continue;
                };
                consider(
                    h,
                    dist_to_segment(cursor, o, end).min(cursor.distance(end) * 0.6),
                    8.0,
                );
            }
            GizmoHandle::Plane(i) => {
                let (j, k) = ((i + 1) % 3, (i + 2) % 3);
                if let Some(p) = ray_plane(ray, frame.origin, frame.axis(i)) {
                    let local = p - frame.origin;
                    let (u, v) = (
                        local.dot(frame.axis(j)) / frame.size,
                        local.dot(frame.axis(k)) / frame.size,
                    );
                    if (PLANE_MIN..=PLANE_MAX).contains(&u) && (PLANE_MIN..=PLANE_MAX).contains(&v)
                    {
                        consider(h, 0.0, 1.0); // planes win when the cursor is inside them
                    }
                }
            }
            GizmoHandle::Ring(i) => {
                let r = frame.size * ring_radius(mode);
                let (j, k) = ((i + 1) % 3, (i + 2) % 3);
                let pts: Vec<Vec2> = (0..=48)
                    .filter_map(|n| {
                        let a = n as f32 / 48.0 * std::f32::consts::TAU;
                        input.to_screen(
                            frame.origin + (frame.axis(j) * a.cos() + frame.axis(k) * a.sin()) * r,
                        )
                    })
                    .collect();
                let d = pts
                    .windows(2)
                    .map(|w| dist_to_segment(cursor, w[0], w[1]))
                    .fold(f32::INFINITY, f32::min);
                consider(h, d, 7.0);
            }
        }
    }
    best.map(|(h, _)| h)
}

// ---------------------------------------------------------------- drag math

/// State captured when a handle is grabbed.
#[derive(Clone, Copy, Debug)]
pub struct DragStart {
    pub handle: GizmoHandle,
    pub frame: GizmoFrame,
    pub cursor: Vec2,
    /// Axis parameter (axis handles) — `t` at grab time.
    pub param: f32,
    /// Plane/ring hit point at grab time.
    pub point: Vec3,
    pub view_dir: Vec3,
}

impl DragStart {
    pub fn new(
        handle: GizmoHandle,
        frame: GizmoFrame,
        ray: Ray3d,
        cursor: Vec2,
        view_dir: Vec3,
    ) -> Option<Self> {
        let mut s = Self {
            handle,
            frame,
            cursor,
            param: 0.0,
            point: frame.origin,
            view_dir,
        };
        match handle {
            GizmoHandle::Axis(i) | GizmoHandle::ScaleAxis(i) => {
                s.param = closest_param_on_line(ray, frame.origin, frame.axis(i))?
            }
            GizmoHandle::Plane(_) | GizmoHandle::ViewPlane | GizmoHandle::Ring(_) => {
                s.point = ray_plane(
                    ray,
                    frame.origin,
                    drag_plane_normal(handle, &frame, view_dir),
                )?;
            }
            GizmoHandle::ScaleUniform => {}
        }
        Some(s)
    }
}

/// The transformation a drag produces, expressed around the gizmo frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DragDelta {
    Translate(Vec3),
    Rotate(Quat),
    /// Per-axis factors in the gizmo frame.
    Scale(Vec3),
}

pub fn drag_delta(
    start: &DragStart,
    ray: Ray3d,
    cursor: Vec2,
    settings: &GizmoSettings,
    snapping: bool,
) -> Option<DragDelta> {
    let f = &start.frame;
    Some(match start.handle {
        GizmoHandle::Axis(i) => {
            let t = closest_param_on_line(ray, f.origin, f.axis(i))?;
            let mut d = t - start.param;
            if snapping && !settings.grid_snap {
                d = snap(d, settings.translate_snap);
            }
            DragDelta::Translate(f.axis(i) * d)
        }
        GizmoHandle::Plane(_) | GizmoHandle::ViewPlane => {
            let p = ray_plane(
                ray,
                f.origin,
                drag_plane_normal(start.handle, f, start.view_dir),
            )?;
            let mut d = p - start.point;
            if snapping && !settings.grid_snap {
                let local = f.rotation.inverse() * d;
                d = f.rotation
                    * Vec3::new(
                        snap(local.x, settings.translate_snap),
                        snap(local.y, settings.translate_snap),
                        snap(local.z, settings.translate_snap),
                    );
            }
            DragDelta::Translate(d)
        }
        GizmoHandle::Ring(i) => {
            let p = ray_plane(ray, f.origin, f.axis(i))?;
            let (a, b) = (
                (start.point - f.origin).normalize_or_zero(),
                (p - f.origin).normalize_or_zero(),
            );
            let mut angle = signed_angle(a, b, f.axis(i));
            if snapping {
                angle = snap(angle, settings.rotate_snap_degrees.to_radians());
            }
            DragDelta::Rotate(Quat::from_axis_angle(f.axis(i), angle))
        }
        GizmoHandle::ScaleAxis(i) => {
            let t = closest_param_on_line(ray, f.origin, f.axis(i))?;
            let mut factor = if start.param.abs() > 1e-4 {
                t / start.param
            } else {
                1.0
            };
            if snapping {
                factor = 1.0 + snap(factor - 1.0, settings.scale_snap);
            }
            let mut s = Vec3::ONE;
            s[i] = factor;
            DragDelta::Scale(s)
        }
        GizmoHandle::ScaleUniform => {
            let mut factor = (1.0 + (start.cursor.y - cursor.y) * 0.01).max(0.01);
            if snapping {
                factor = 1.0 + snap(factor - 1.0, settings.scale_snap);
            }
            DragDelta::Scale(Vec3::splat(factor))
        }
    })
}

/// Apply a drag to one object's *starting world transform*.
/// `about` is the point rotations/scales pivot around.
pub fn apply_delta(
    start: Transform,
    delta: DragDelta,
    frame_rotation: Quat,
    about: Vec3,
    settings: &GizmoSettings,
    snapping: bool,
) -> Transform {
    let mut t = start;
    match delta {
        DragDelta::Translate(d) => {
            t.translation += d;
            if snapping && settings.grid_snap {
                let s = settings.translate_snap;
                t.translation = Vec3::new(
                    snap(t.translation.x, s),
                    snap(t.translation.y, s),
                    snap(t.translation.z, s),
                );
            }
        }
        DragDelta::Rotate(q) => {
            t.translation = about + q * (start.translation - about);
            t.rotation = (q * start.rotation).normalize();
        }
        DragDelta::Scale(s) => {
            // Scale factors apply to each object's local axes (the scale gizmo
            // is always oriented to the active object, as in Unity/Godot).
            let local_factor = s;
            t.scale = start.scale * local_factor;
            let offset = frame_rotation.inverse() * (start.translation - about);
            t.translation = about + frame_rotation * (offset * s);
        }
    }
    t
}

// ---------------------------------------------------------------- feedback

const AXIS_NAMES: [&str; 3] = ["X", "Y", "Z"];

/// What grabbing `handle` will do, in words (shown next to the cursor on
/// hover): "Move along X", "Rotate around Y", "Move on the XZ plane"…
pub fn handle_hint(handle: GizmoHandle, space: Space) -> String {
    let sp = if space == Space::Local {
        " (local)"
    } else {
        ""
    };
    match handle {
        GizmoHandle::Axis(i) => format!("Move along {}{sp}", AXIS_NAMES[i]),
        GizmoHandle::Plane(i) => {
            let (j, k) = ((i + 1) % 3, (i + 2) % 3);
            let (a, b) = (j.min(k), j.max(k));
            format!("Move on the {}{} plane{sp}", AXIS_NAMES[a], AXIS_NAMES[b])
        }
        GizmoHandle::ViewPlane => "Move freely (view plane)".into(),
        GizmoHandle::Ring(i) => format!("Rotate around {}{sp}", AXIS_NAMES[i]),
        GizmoHandle::ScaleAxis(i) => format!("Scale along {}", AXIS_NAMES[i]),
        GizmoHandle::ScaleUniform => "Scale uniformly".into(),
    }
}

/// The live readout while dragging: how much changed, in units.
pub fn delta_readout(handle: GizmoHandle, delta: DragDelta, snapping: bool) -> String {
    let snap = if snapping { "  · snap" } else { "" };
    match delta {
        DragDelta::Translate(d) => match handle {
            GizmoHandle::Axis(_) => {
                format!("Δ {:.3} m{snap}", d.length() * d.dot(Vec3::ONE).signum())
            }
            _ => format!("Δ X {:.2}  Y {:.2}  Z {:.2} m{snap}", d.x, d.y, d.z),
        },
        DragDelta::Rotate(q) => {
            let (axis, angle) = q.to_axis_angle();
            let sign = if axis.dot(Vec3::ONE) < 0.0 { -1.0 } else { 1.0 };
            format!("{:.1}°{snap}", angle.to_degrees() * sign)
        }
        DragDelta::Scale(v) => match handle {
            GizmoHandle::ScaleAxis(i) => format!("× {:.3}{snap}", v[i]),
            _ => format!("× {:.3}{snap}", v.x),
        },
    }
}

// ---------------------------------------------------------------- drawing

pub fn draw(
    gizmos: &mut Gizmos<ToolGizmos>,
    mode: GizmoMode,
    frame: &GizmoFrame,
    hot: Option<GizmoHandle>,
    input: &ViewportInput,
    active_drag: Option<(&DragStart, DragDelta)>,
) {
    let color = |h: GizmoHandle, base: Color| if Some(h) == hot { HOT } else { base };
    let o = frame.origin;
    let s = frame.size;
    let cam_rot = input.camera_transform.compute_transform().rotation;
    for h in handles_for(mode) {
        match h {
            GizmoHandle::Axis(i) => {
                gizmos.arrow(
                    o + frame.axis(i) * s * 0.15,
                    o + frame.axis(i) * s,
                    color(h, AXIS_COLORS[i]),
                );
            }
            GizmoHandle::Plane(i) => {
                let (j, k) = ((i + 1) % 3, (i + 2) % 3);
                let (a, b) = (frame.axis(j) * s, frame.axis(k) * s);
                let c = color(h, AXIS_COLORS[i].with_alpha(0.9));
                gizmos.linestrip(
                    [
                        o + a * PLANE_MIN + b * PLANE_MIN,
                        o + a * PLANE_MAX + b * PLANE_MIN,
                        o + a * PLANE_MAX + b * PLANE_MAX,
                        o + a * PLANE_MIN + b * PLANE_MAX,
                        o + a * PLANE_MIN + b * PLANE_MIN,
                    ],
                    c,
                );
            }
            GizmoHandle::ViewPlane => {
                gizmos.circle(
                    Isometry3d::new(o, cam_rot),
                    s * 0.07,
                    color(h, Color::WHITE),
                );
            }
            GizmoHandle::Ring(i) => {
                let rot = Quat::from_rotation_arc(Vec3::Z, frame.axis(i));
                gizmos
                    .circle(
                        Isometry3d::new(o, rot),
                        s * ring_radius(mode),
                        color(h, AXIS_COLORS[i]),
                    )
                    .resolution(64);
            }
            GizmoHandle::ScaleAxis(i) => {
                let end = o + frame.axis(i) * s;
                gizmos.line(o, end, color(h, AXIS_COLORS[i]));
                gizmos.cube(
                    Transform::from_translation(end)
                        .with_rotation(frame.rotation)
                        .with_scale(Vec3::splat(s * 0.1)),
                    color(h, AXIS_COLORS[i]),
                );
            }
            GizmoHandle::ScaleUniform => {
                gizmos.cube(
                    Transform::from_translation(o)
                        .with_rotation(frame.rotation)
                        .with_scale(Vec3::splat(s * 0.12)),
                    color(h, Color::WHITE),
                );
            }
        }
    }
    // Constraint guides while dragging: the full axis line (or both axes of
    // a plane) so it's obvious what the motion is locked to.
    if let Some((start, _)) = active_drag {
        let guide = |gizmos: &mut Gizmos<ToolGizmos>, i: usize| {
            let a = start.frame.axis(i) * s * 40.0;
            gizmos.line(o - a, o + a, AXIS_COLORS[i].with_alpha(0.55));
        };
        match start.handle {
            GizmoHandle::Axis(i) | GizmoHandle::ScaleAxis(i) => guide(gizmos, i),
            GizmoHandle::Plane(i) => {
                guide(gizmos, (i + 1) % 3);
                guide(gizmos, (i + 2) % 3);
            }
            _ => {}
        }
    }
    // Feedback while rotating: wedge from the grab point to the current angle.
    if let Some((start, DragDelta::Rotate(q))) = active_drag {
        if let GizmoHandle::Ring(_) = start.handle {
            let r = s * ring_radius(mode);
            let a = (start.point - start.frame.origin).normalize_or_zero() * r;
            gizmos.line(o, o + a, HOT);
            gizmos.line(o, o + q * a, HOT);
        }
    }
}
