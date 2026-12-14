//! Viewport tool system.
//!
//! A tool is a value implementing [`EditorTool`], registered in the
//! [`ToolRegistry`]. Exactly one tool is active. Every frame the tool runner
//! builds a [`ViewportInput`] (cursor, ray, buttons, modifiers, camera) and
//! hands it to the active tool, which may select, open transactions and issue
//! commands. Camera navigation (RMB/MMB/Alt) is handled outside tools, so
//! every tool gets it for free.
//!
//! Plugins can add tools with `ToolRegistry::register`.

pub mod collider_tool;
pub mod gizmo;
mod tools;

pub use gizmo::{GizmoMode, GizmoSettings, PivotMode, Space};
pub use tools::*;

use crate::state::*;
use crate::viewport::EditorCamera;
use becy_runtime::prelude::*;
use bevy::ecs::system::SystemState;
use bevy::picking::mesh_picking::ray_cast::{MeshRayCast, MeshRayCastSettings};
use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use bevy_egui::input::EguiWantsInput;

/// Gizmo lines drawn on top of scene geometry.
#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct ToolGizmos;

/// Everything a tool needs to know about the pointer this frame.
/// All 2D positions are **window logical pixels** (Bevy's convention for
/// `Camera::viewport_to_world` / `world_to_viewport`).
#[derive(Clone)]
pub struct ViewportInput {
    pub cursor: Option<Vec2>,
    pub ray: Option<Ray3d>,
    /// Pointer is over the 3D viewport and not over a UI panel.
    pub hovered: bool,
    pub pressed: bool,
    pub just_pressed: bool,
    pub just_released: bool,
    pub shift: bool,
    pub command: bool,
    pub alt: bool,
    /// Camera navigation in progress (RMB/MMB/Alt): tools should ignore input.
    pub navigating: bool,
    pub camera: Camera,
    pub camera_transform: GlobalTransform,
    pub fov: f32,
    /// Visible world height for an orthographic camera.
    pub ortho_height: Option<f32>,
    pub viewport_height: f32,
    pub delta: Vec2,
}

impl ViewportInput {
    pub fn to_screen(&self, p: Vec3) -> Option<Vec2> {
        self.camera
            .world_to_viewport(&self.camera_transform, p)
            .ok()
    }
    /// World units per screen pixel at `p`, for screen-constant gizmo sizes.
    pub fn world_per_pixel(&self, p: Vec3) -> f32 {
        if let Some(h) = self.ortho_height {
            return h / self.viewport_height.max(1.0);
        }
        let dist = (p - self.camera_transform.translation())
            .dot(*self.camera_transform.forward())
            .max(0.01);
        2.0 * dist * (self.fov * 0.5).tan() / self.viewport_height.max(1.0)
    }
    pub fn select_mode(&self) -> SelectMode {
        SelectMode::from_modifiers(self.shift, self.command)
    }
}

/// A viewport tool. All methods receive `&mut World` so tools can use any
/// editor API (selection, history, raycasts) without bespoke plumbing.
pub trait EditorTool: Send + Sync + 'static {
    /// Stable id used by shortcuts and menus ("Move").
    fn id(&self) -> &'static str;
    fn icon(&self) -> &'static str;
    fn tooltip(&self) -> &'static str {
        ""
    }
    fn activate(&mut self, _world: &mut World) {}
    fn deactivate(&mut self, world: &mut World) {
        self.cancel(world);
    }
    /// Handle input. Return `true` if the pointer was captured this frame.
    fn update(&mut self, world: &mut World, input: &ViewportInput) -> bool;
    /// Draw 3D handles. Tools cache whatever they need during `update`, so
    /// drawing never touches the World.
    fn draw_gizmos(&self, _input: &ViewportInput, _gizmos: &mut Gizmos<ToolGizmos>) {}
    /// Abort an in-progress interaction. Return `true` if something was cancelled.
    fn cancel(&mut self, _world: &mut World) -> bool {
        false
    }
}

#[derive(Resource)]
pub struct ToolRegistry {
    tools: Vec<Box<dyn EditorTool>>,
    active: usize,
}

impl Default for ToolRegistry {
    fn default() -> Self {
        let mut r = Self {
            tools: Vec::new(),
            active: 0,
        };
        r.register(SelectTool::default());
        r.register(TransformTool::new(
            "Move",
            "Move",
            GizmoMode::Translate,
            "Move objects along axes or planes (W)",
        ));
        r.register(TransformTool::new(
            "Rotate",
            "Rotate",
            GizmoMode::Rotate,
            "Rotate around axes (E)",
        ));
        r.register(TransformTool::new(
            "Scale",
            "Scale",
            GizmoMode::Scale,
            "Scale along local axes (R)",
        ));
        r.register(TransformTool::new(
            "Universal",
            "Universal",
            GizmoMode::Universal,
            "Move, rotate and scale (T)",
        ));
        r.register(PanTool);
        r.register(OrbitTool);
        r.register(MeasureTool::default());
        r.register(collider_tool::ColliderTool::default());
        r.active = 1; // Move, like most engines after selecting
        r
    }
}

impl ToolRegistry {
    pub fn register(&mut self, tool: impl EditorTool) {
        self.tools.push(Box::new(tool));
    }
    pub fn active_id(&self) -> &'static str {
        self.tools.get(self.active).map(|t| t.id()).unwrap_or("")
    }
    pub fn list(&self) -> Vec<(&'static str, &'static str, &'static str)> {
        self.tools
            .iter()
            .map(|t| (t.id(), t.icon(), t.tooltip()))
            .collect()
    }
}

/// 2D overlay produced by tools (box-select rectangle, measurement labels),
/// painted by the UI pass.
#[derive(Resource, Default)]
pub struct ToolOverlay {
    pub rect: Option<(Vec2, Vec2)>,
    pub labels: Vec<(Vec2, String)>,
    /// A hint beside the cursor (gizmo hover: what will happen; drag: how much changed).
    pub cursor_hint: Option<(Vec2, String)>,
}

pub fn activate_tool(world: &mut World, id: &str) {
    let mut reg = world.remove_resource::<ToolRegistry>().unwrap_or_default();
    if let Some(idx) = reg.tools.iter().position(|t| t.id() == id) {
        if idx != reg.active {
            let old = reg.active;
            reg.tools[old].deactivate(world);
            reg.active = idx;
            reg.tools[idx].activate(world);
        }
    }
    world.insert_resource(reg);
}

pub fn cancel_active_tool(world: &mut World) -> bool {
    let Some(mut reg) = world.remove_resource::<ToolRegistry>() else {
        return false;
    };
    let active = reg.active;
    let r = reg.tools[active].cancel(world);
    world.insert_resource(reg);
    r
}

pub struct ToolsPlugin;

impl Plugin for ToolsPlugin {
    fn build(&self, app: &mut App) {
        app.init_gizmo_group::<ToolGizmos>()
            .init_resource::<ToolRegistry>()
            .init_resource::<GizmoSettings>()
            .init_resource::<ToolOverlay>()
            .add_systems(Startup, configure_gizmos)
            .add_systems(Update, run_tools.after(crate::viewport::EditorCameraSet));
    }
}

fn configure_gizmos(mut store: ResMut<GizmoConfigStore>) {
    let (cfg, _) = store.config_mut::<ToolGizmos>();
    cfg.depth_bias = -1.0; // always on top
    cfg.line.width = 2.5;
}

/// Build this frame's [`ViewportInput`] from the editor camera.
pub fn viewport_input(world: &mut World) -> Option<ViewportInput> {
    let (camera, camera_transform, projection) = {
        let mut q = world
            .query_filtered::<(&Camera, &GlobalTransform, Option<&Projection>), With<EditorCamera>>(
            );
        let (c, t, p) = q.single(world).ok()?;
        if !c.is_active {
            return None;
        }
        (c.clone(), *t, p.cloned())
    };
    let window = world
        .query_filtered::<&Window, With<PrimaryWindow>>()
        .single(world)
        .ok()?
        .clone();
    let mouse = world.resource::<ButtonInput<MouseButton>>();
    let keys = world.resource::<ButtonInput<KeyCode>>();
    let egui = world.resource::<EguiWantsInput>();
    let rect = *world.resource::<ViewportRect>();
    let cursor = window.cursor_position();
    let scale = window.scale_factor();
    let in_rect = cursor.is_some_and(|c| {
        let local = c - rect.logical_min;
        let size = rect.size.as_vec2() / scale;
        local.x >= 0.0 && local.y >= 0.0 && local.x < size.x && local.y < size.y
    });
    let alt = keys.pressed(KeyCode::AltLeft) || keys.pressed(KeyCode::AltRight);
    let fov = match &projection {
        Some(Projection::Perspective(p)) => p.fov,
        _ => std::f32::consts::FRAC_PI_4,
    };
    let ortho_height = match &projection {
        Some(Projection::Orthographic(o)) => Some(o.area.height()),
        _ => None,
    };
    let ray = cursor.and_then(|c| camera.viewport_to_world(&camera_transform, c).ok());
    let delta = world
        .resource::<bevy::input::mouse::AccumulatedMouseMotion>()
        .delta;
    Some(ViewportInput {
        cursor,
        ray,
        hovered: in_rect && !egui.is_pointer_over_area(),
        pressed: mouse.pressed(MouseButton::Left),
        just_pressed: mouse.just_pressed(MouseButton::Left),
        just_released: mouse.just_released(MouseButton::Left),
        shift: keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight),
        command: keys.any_pressed([
            KeyCode::ControlLeft,
            KeyCode::ControlRight,
            KeyCode::SuperLeft,
            KeyCode::SuperRight,
        ]),
        alt,
        navigating: mouse.pressed(MouseButton::Right) || mouse.pressed(MouseButton::Middle) || alt,
        camera,
        camera_transform,
        fov,
        ortho_height,
        viewport_height: rect.size.y as f32 / scale,
        delta,
    })
}

fn run_tools(world: &mut World, gizmos: &mut SystemState<Gizmos<ToolGizmos>>) {
    world.resource_mut::<ToolOverlay>().labels.clear();
    world.resource_mut::<ToolOverlay>().cursor_hint = None;
    let Some(input) = viewport_input(world) else {
        return;
    };
    let Some(mut reg) = world.remove_resource::<ToolRegistry>() else {
        return;
    };
    let active = reg.active;
    let editor_view = world
        .resource::<crate::runtime_host::RuntimeManager>()
        .editor_view();
    let tools_live = crate::ops::is_editing(world)
        || editor_view
        || *world.resource::<State<PlayState>>().get() == PlayState::Paused;
    if tools_live {
        reg.tools[active].update(world, &input);
    }
    update_hover(world, &input, tools_live);
    {
        if let Ok(mut g) = gizmos.get_mut(world) {
            reg.tools[active].draw_gizmos(&input, &mut g);
        }
    }
    gizmos.apply(world);
    world.insert_resource(reg);
}

/// Pre-highlight: the object a click would pick (re-cast only when the
/// cursor or camera moved; cleared over a gizmo handle, while dragging or
/// navigating, or outside the viewport).
fn update_hover(world: &mut World, input: &ViewportInput, live: bool) {
    if !world.contains_resource::<crate::selection_outline::HoveredObject>() {
        return;
    }
    let over_gizmo = world.resource::<ToolOverlay>().cursor_hint.is_some();
    let key = (
        input.cursor,
        input.camera_transform.translation(),
        input.camera_transform.rotation(),
    );
    let wanted = live && input.hovered && !input.pressed && !input.navigating && !over_gizmo;
    let cached = world.get_resource::<HoverCache>().map(|c| c.0);
    let hovered = if !wanted {
        None
    } else if cached.is_some_and(|c| c.0 == key) {
        cached.and_then(|c| c.1)
    } else {
        let hit = input
            .ray
            .and_then(|r| raycast_object(world, r))
            .map(|(e, _)| e);
        world.insert_resource(HoverCache((key, hit)));
        hit
    };
    if world
        .resource::<crate::selection_outline::HoveredObject>()
        .0
        != hovered
    {
        world
            .resource_mut::<crate::selection_outline::HoveredObject>()
            .0 = hovered;
    }
}

#[derive(Resource)]
struct HoverCache(((Option<Vec2>, Vec3, Quat), Option<Entity>));

// ---------------------------------------------------------------- picking

/// Nearest scene object under the ray: meshes via Bevy's `MeshRayCast`, plus
/// icon spheres for mesh-less objects (lights, cameras, empties).
pub fn raycast_object(world: &mut World, ray: Ray3d) -> Option<(Entity, Vec3)> {
    let mut best: Option<(Entity, f32, Vec3)> = None;
    {
        let mut state = SystemState::<MeshRayCast>::new(world);
        // Objects in hidden or locked scenes can't be picked.
        let blocked: std::collections::HashSet<Entity> = {
            let all: Vec<Entity> = world
                .query_filtered::<Entity, With<Mesh3d>>()
                .iter(world)
                .collect();
            // Outline proxies are drawing aids, never pickable; Edit-mode
            // previews (a generated world) let the click through.
            all.into_iter()
                .filter(|e| {
                    !crate::multiscene::is_editable(world, *e)
                        || crate::selection_outline::is_proxy(world, *e)
                        || becy_runtime::preview::is_preview(world, *e)
                })
                .collect()
        };
        if let Ok(mut rc) = state.get_mut(world) {
            let filter = |e: Entity| !blocked.contains(&e);
            let settings = MeshRayCastSettings::default().with_filter(&filter);
            if let Some((e, hit)) = rc.cast_ray(ray, &settings).first() {
                best = Some((*e, hit.distance, hit.point));
            }
        }
    }
    let mut icons =
        world.query_filtered::<(Entity, &GlobalTransform), (With<SceneObject>, Without<Mesh3d>)>();
    let icons: Vec<(Entity, GlobalTransform)> = icons.iter(world).map(|(e, g)| (e, *g)).collect();
    for (e, gt) in icons {
        if !crate::multiscene::is_editable(world, e) {
            continue;
        }
        // About a degree across, at least 0.3 m: an icon stays clickable
        // however far away it is (map markers seen from a kilometre up).
        let radius = (gt.translation().distance(ray.origin) * 0.012).max(0.3);
        if let Some(d) = ray_sphere(ray, gt.translation(), radius) {
            if best.is_none_or(|b| d < b.1) {
                best = Some((e, d, ray.get_point(d)));
            }
        }
    }
    let (hit, _, point) = best?;
    // Walk up to the nearest scene object.
    let mut cur = hit;
    loop {
        if world.get::<EditorId>(cur).is_some() {
            return Some((cur, point));
        }
        cur = world.get::<ChildOf>(cur)?.parent();
    }
}

pub fn ray_sphere(ray: Ray3d, center: Vec3, radius: f32) -> Option<f32> {
    let oc = ray.origin - center;
    let b = oc.dot(*ray.direction);
    let c = oc.length_squared() - radius * radius;
    let disc = b * b - c;
    if disc < 0.0 {
        return None;
    }
    let t = -b - disc.sqrt();
    (t > 0.0).then_some(t)
}

/// Scene objects whose origin projects inside the screen rectangle.
pub fn objects_in_rect(
    world: &mut World,
    input: &ViewportInput,
    a: Vec2,
    b: Vec2,
) -> Vec<EditorId> {
    let (min, max) = (a.min(b), a.max(b));
    let mut q = world.query_filtered::<(Entity, &EditorId, &GlobalTransform, &InheritedVisibility), With<SceneObject>>();
    let hits: Vec<(Entity, EditorId)> = q
        .iter(world)
        .filter(|(_, _, _, vis)| vis.get())
        .filter_map(|(e, id, gt, _)| {
            let p = input.to_screen(gt.translation())?;
            (p.cmpge(min).all() && p.cmple(max).all()).then_some((e, *id))
        })
        .collect();
    hits.into_iter()
        .filter(|(e, _)| crate::multiscene::is_editable(world, *e))
        .map(|(_, id)| id)
        .collect()
}

/// Shared click / box-select behaviour, embedded by every selecting tool.
#[derive(Default)]
pub struct ClickSelect {
    press: Option<Vec2>,
    boxing: bool,
}

impl ClickSelect {
    pub const DRAG_THRESHOLD: f32 = 4.0;

    pub fn is_active(&self) -> bool {
        self.press.is_some()
    }

    pub fn update(&mut self, world: &mut World, input: &ViewportInput) -> bool {
        let Some(cursor) = input.cursor else {
            return false;
        };
        if input.just_pressed && input.hovered && !input.navigating {
            self.press = Some(cursor);
            self.boxing = false;
        }
        let Some(start) = self.press else {
            return false;
        };
        if input.pressed {
            if !self.boxing && start.distance(cursor) > Self::DRAG_THRESHOLD {
                self.boxing = true;
            }
            if self.boxing {
                world.resource_mut::<ToolOverlay>().rect = Some((start, cursor));
            }
            return true;
        }
        // Released.
        self.press = None;
        world.resource_mut::<ToolOverlay>().rect = None;
        let mode = input.select_mode();
        if self.boxing {
            let ids = objects_in_rect(world, input, start, cursor);
            let mut sel = world.resource_mut::<Selection>();
            match mode {
                SelectMode::Replace => sel.set_many(ids),
                SelectMode::Add => ids.into_iter().for_each(|id| sel.add(id)),
                SelectMode::Toggle => ids.into_iter().for_each(|id| sel.toggle(id)),
            }
        } else if let Some(ray) = input.ray {
            // Game UI drawn over the scene is picked first.
            let ui_hit = crate::ui_edit::ui_object_at(world, cursor);
            let hit = ui_hit
                .or_else(|| raycast_object(world, ray).map(|(e, _)| e))
                .and_then(|e| world.get::<EditorId>(e).copied());
            world.resource_mut::<Selection>().click(hit, mode);
        }
        true
    }

    pub fn cancel(&mut self, world: &mut World) -> bool {
        let was = self.press.take().is_some();
        world.resource_mut::<ToolOverlay>().rect = None;
        was
    }
}
