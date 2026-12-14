//! Built-in viewport tools.

use super::gizmo::{
    self, DragDelta, DragStart, GizmoFrame, GizmoHandle, GizmoMode, GizmoSettings, PivotMode, Space,
};
use super::{ClickSelect, EditorTool, ToolGizmos, ToolOverlay, ViewportInput, raycast_object};
use crate::history::{self, SetComponent};
use crate::ops::top_level;
use crate::state::*;
use crate::viewport::EditorCamera;
use becy_runtime::prelude::*;
use bevy::prelude::*;

// ================================================================ Select

/// Click / box selection only (Q).
#[derive(Default)]
pub struct SelectTool {
    click: ClickSelect,
}

impl EditorTool for SelectTool {
    fn id(&self) -> &'static str {
        "Select"
    }
    fn icon(&self) -> &'static str {
        "Select"
    }
    fn tooltip(&self) -> &'static str {
        "Click or drag a box to select (Q). Shift adds, Ctrl/⌘ toggles."
    }
    fn update(&mut self, world: &mut World, input: &ViewportInput) -> bool {
        self.click.update(world, input)
    }
    fn cancel(&mut self, world: &mut World) -> bool {
        self.click.cancel(world)
    }
}

// ================================================================ Transform

struct DragTarget {
    id: EditorId,
    start_world: Transform,
    parent: GlobalTransform,
    about: Vec3,
}

struct ActiveDrag {
    start: DragStart,
    targets: Vec<DragTarget>,
    last: Option<DragDelta>,
}

/// Move / Rotate / Scale / Universal: one tool type, four gizmo modes.
pub struct TransformTool {
    id: &'static str,
    icon: &'static str,
    tip: &'static str,
    mode: GizmoMode,
    click: ClickSelect,
    hot: Option<GizmoHandle>,
    frame: Option<GizmoFrame>,
    drag: Option<ActiveDrag>,
}

impl TransformTool {
    pub fn new(id: &'static str, icon: &'static str, mode: GizmoMode, tip: &'static str) -> Self {
        Self {
            id,
            icon,
            tip,
            mode,
            click: ClickSelect::default(),
            hot: None,
            frame: None,
            drag: None,
        }
    }
}

/// The selection's top-level objects and the gizmo frame for them.
pub fn selection_frame(
    world: &World,
    input: &ViewportInput,
    settings: &GizmoSettings,
    mode: GizmoMode,
) -> Option<(GizmoFrame, Vec<Entity>)> {
    let entities: Vec<Entity> = top_level(world, &selected_entities(world))
        .into_iter()
        .filter(|e| {
            world.get::<GlobalTransform>(*e).is_some() && world.get::<SceneObject>(*e).is_some()
        })
        .collect();
    if entities.is_empty() {
        return None;
    }
    let primary = primary_entity(world)
        .filter(|p| entities.contains(p))
        .unwrap_or(*entities.last().unwrap());
    let primary_gt = world.get::<GlobalTransform>(primary)?.compute_transform();
    let origin = match settings.pivot {
        PivotMode::Pivot => primary_gt.translation,
        PivotMode::Center => {
            entities
                .iter()
                .filter_map(|e| world.get::<GlobalTransform>(*e))
                .map(|g| g.translation())
                .sum::<Vec3>()
                / entities.len() as f32
        }
    };
    let local = settings.space == Space::Local || mode == GizmoMode::Scale;
    let rotation = if local {
        primary_gt.rotation
    } else {
        Quat::IDENTITY
    };
    let size = settings.size_px * input.world_per_pixel(origin);
    Some((
        GizmoFrame {
            origin,
            rotation,
            size,
        },
        entities,
    ))
}

impl EditorTool for TransformTool {
    fn id(&self) -> &'static str {
        self.id
    }
    fn icon(&self) -> &'static str {
        self.icon
    }
    fn tooltip(&self) -> &'static str {
        self.tip
    }

    fn update(&mut self, world: &mut World, input: &ViewportInput) -> bool {
        let settings = world.resource::<GizmoSettings>().clone();
        let snapping = settings.snap ^ input.command;

        // ---- an active drag owns the pointer until release
        if let Some(drag) = self.drag.as_mut() {
            if !input.pressed {
                history::commit(world);
                self.drag = None;
                return true;
            }
            let (Some(ray), Some(cursor)) = (input.ray, input.cursor) else {
                return true;
            };
            let Some(delta) = gizmo::drag_delta(&drag.start, ray, cursor, &settings, snapping)
            else {
                return true;
            };
            // Live readout next to the cursor (what changed, in units).
            world.resource_mut::<ToolOverlay>().cursor_hint = Some((
                cursor,
                gizmo::delta_readout(drag.start.handle, delta, snapping),
            ));
            if drag.last == Some(delta) {
                return true;
            }
            drag.last = Some(delta);
            let frame_rot = drag.start.frame.rotation;
            let writes: Vec<(EditorId, Transform)> = drag
                .targets
                .iter()
                .map(|t| {
                    let world_t = gizmo::apply_delta(
                        t.start_world,
                        delta,
                        frame_rot,
                        t.about,
                        &settings,
                        snapping,
                    );
                    (
                        t.id,
                        GlobalTransform::from(world_t).reparented_to(&t.parent),
                    )
                })
                .collect();
            for (id, local) in writes {
                match SetComponent::typed(world, id, local) {
                    Ok(cmd) => {
                        let _ = history::execute(world, cmd);
                    }
                    Err(e) => world.resource::<ConsoleLog>().error(e),
                }
            }
            // Move the drawn gizmo with the objects.
            let mut f = drag.start.frame;
            match delta {
                DragDelta::Translate(d) => f.origin += d,
                DragDelta::Rotate(q) if settings.space == Space::Local => {
                    f.rotation = q * f.rotation
                }
                _ => {}
            }
            f.size = settings.size_px * input.world_per_pixel(f.origin);
            self.frame = Some(f);
            return true;
        }

        let selection = selection_frame(world, input, &settings, self.mode);
        self.frame = selection.as_ref().map(|(f, _)| *f);
        if input.navigating || self.click.is_active() {
            self.hot = None;
            return self.click.update(world, input);
        }
        self.hot = match (&self.frame, input.hovered) {
            (Some(f), true) => gizmo::hit_test(self.mode, f, input),
            _ => None,
        };
        // Say what the hovered handle will do.
        if let (Some(h), Some(cursor)) = (self.hot, input.cursor) {
            world.resource_mut::<ToolOverlay>().cursor_hint =
                Some((cursor, gizmo::handle_hint(h, settings.space)));
        }

        // ---- grab a handle
        if input.just_pressed && input.hovered {
            if let (Some(handle), Some((frame, entities)), Some(ray), Some(cursor)) =
                (self.hot, selection, input.ray, input.cursor)
            {
                let view_dir = *input.camera_transform.forward();
                if let Some(start) = DragStart::new(handle, frame, ray, cursor, view_dir) {
                    let targets = entities
                        .iter()
                        .filter_map(|e| {
                            let id = *world.get::<EditorId>(*e)?;
                            let start_world = world.get::<GlobalTransform>(*e)?.compute_transform();
                            let parent = world
                                .get::<ChildOf>(*e)
                                .and_then(|p| world.get::<GlobalTransform>(p.parent()).copied())
                                .unwrap_or_default();
                            let about = if settings.pivot == PivotMode::Pivot {
                                start_world.translation
                            } else {
                                frame.origin
                            };
                            Some(DragTarget {
                                id,
                                start_world,
                                parent,
                                about,
                            })
                        })
                        .collect();
                    let label = match self.mode {
                        _ if matches!(handle, GizmoHandle::Ring(_)) => "Rotate",
                        _ if matches!(
                            handle,
                            GizmoHandle::ScaleAxis(_) | GizmoHandle::ScaleUniform
                        ) =>
                        {
                            "Scale"
                        }
                        _ => "Move",
                    };
                    history::begin(world, label);
                    self.drag = Some(ActiveDrag {
                        start,
                        targets,
                        last: None,
                    });
                    return true;
                }
            }
        }
        self.click.update(world, input)
    }

    fn draw_gizmos(&self, input: &ViewportInput, gizmos: &mut Gizmos<ToolGizmos>) {
        let Some(frame) = self.frame else { return };
        let hot = self.drag.as_ref().map(|d| d.start.handle).or(self.hot);
        let active = self
            .drag
            .as_ref()
            .and_then(|d| d.last.map(|l| (&d.start, l)));
        gizmo::draw(gizmos, self.mode, &frame, hot, input, active);
    }

    fn cancel(&mut self, world: &mut World) -> bool {
        if self.drag.take().is_some() {
            history::cancel(world);
            return true;
        }
        self.click.cancel(world)
    }
}

// ================================================================ Pan / Orbit

fn drag_camera(
    world: &mut World,
    input: &ViewportInput,
    f: impl FnOnce(&mut EditorCamera, Quat, Vec2),
) -> bool {
    if !input.pressed || input.navigating || (!input.hovered && input.just_pressed) {
        return false;
    }
    let mut q = world.query::<(&mut EditorCamera, &Transform)>();
    if let Ok((mut cam, t)) = q.single_mut(world) {
        f(&mut cam, t.rotation, input.delta);
    }
    true
}

/// Left-drag pans the view (H).
pub struct PanTool;

impl EditorTool for PanTool {
    fn id(&self) -> &'static str {
        "Pan"
    }
    fn icon(&self) -> &'static str {
        "Pan"
    }
    fn tooltip(&self) -> &'static str {
        "Drag to pan the view (H)"
    }
    fn update(&mut self, world: &mut World, input: &ViewportInput) -> bool {
        drag_camera(world, input, |cam, rot, d| cam.pan(rot, d))
    }
}

/// Left-drag orbits the view (O).
pub struct OrbitTool;

impl EditorTool for OrbitTool {
    fn id(&self) -> &'static str {
        "Orbit"
    }
    fn icon(&self) -> &'static str {
        "Orbit"
    }
    fn tooltip(&self) -> &'static str {
        "Drag to orbit the view (O)"
    }
    fn update(&mut self, world: &mut World, input: &ViewportInput) -> bool {
        drag_camera(world, input, |cam, _, d| cam.orbit(d))
    }
}

// ================================================================ Measure

/// Click two points (surfaces or the ground plane) to measure distance (M).
#[derive(Default)]
pub struct MeasureTool {
    points: Vec<Vec3>,
    hover: Option<Vec3>,
}

/// Where a ray meets the scene (objects first, then the ground plane).
pub fn surface_point(world: &mut World, ray: Ray3d) -> Option<Vec3> {
    raycast_object(world, ray)
        .map(|(_, p)| p)
        .or_else(|| gizmo::ray_plane(ray, Vec3::ZERO, Vec3::Y))
}

impl EditorTool for MeasureTool {
    fn id(&self) -> &'static str {
        "Measure"
    }
    fn icon(&self) -> &'static str {
        "Measure"
    }
    fn tooltip(&self) -> &'static str {
        "Click two points to measure distance (M). Esc clears."
    }
    fn update(&mut self, world: &mut World, input: &ViewportInput) -> bool {
        self.hover = None;
        if input.navigating || !input.hovered {
            return false;
        }
        let Some(ray) = input.ray else { return false };
        self.hover = surface_point(world, ray);
        if input.just_pressed {
            if let Some(p) = self.hover {
                if self.points.len() >= 2 {
                    self.points.clear();
                }
                self.points.push(p);
            }
        }
        let end = if self.points.len() == 2 {
            Some(self.points[1])
        } else {
            self.hover
        };
        if let (Some(a), Some(b)) = (self.points.first().copied(), end) {
            if let Some(mid) = input.to_screen((a + b) * 0.5) {
                let d = a.distance(b);
                let delta = b - a;
                world.resource_mut::<ToolOverlay>().labels.push((
                    mid,
                    format!(
                        "{d:.3} m  (Δx {:.2}  Δy {:.2}  Δz {:.2})",
                        delta.x, delta.y, delta.z
                    ),
                ));
            }
        }
        input.just_pressed
    }
    fn draw_gizmos(&self, _input: &ViewportInput, gizmos: &mut Gizmos<ToolGizmos>) {
        let c = Color::srgb(1.0, 0.85, 0.15);
        for p in &self.points {
            gizmos.sphere(Isometry3d::from_translation(*p), 0.05, c);
        }
        let end = if self.points.len() == 2 {
            Some(self.points[1])
        } else {
            self.hover
        };
        if let (Some(a), Some(b)) = (self.points.first(), end) {
            gizmos.line(*a, b, c);
        }
        if let Some(h) = self.hover {
            gizmos.sphere(Isometry3d::from_translation(h), 0.03, c.with_alpha(0.6));
        }
    }
    fn cancel(&mut self, _world: &mut World) -> bool {
        let had = !self.points.is_empty();
        self.points.clear();
        had
    }
}
