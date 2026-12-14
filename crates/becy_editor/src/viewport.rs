//! Scene viewport: editor camera navigation, camera switching for Play mode,
//! viewport rect, and passive scene gizmos (grid, selection bounds, icons).
//! Interaction (selection, transform handles, measuring) lives in `tools`.

use crate::state::*;
use becy_runtime::prelude::*;
use bevy::camera::Viewport;
use bevy::camera::primitives::Aabb;
use bevy::input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll};
use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use bevy_egui::input::EguiWantsInput;

/// The editor's own scene camera. Not a [`SceneObject`]; never saved.
#[derive(Component, Clone, Copy, Debug)]
pub struct EditorCamera {
    pub focus: Vec3,
    pub distance: f32,
    pub yaw: f32,
    pub pitch: f32,
    /// Orthographic projection; `distance` is then the visible height.
    pub ortho: bool,
    /// Looking down an axis (Top/Front/…): orbiting returns to perspective.
    pub axis_view: Option<ViewPreset>,
}

impl Default for EditorCamera {
    fn default() -> Self {
        Self {
            focus: Vec3::ZERO,
            distance: 12.0,
            yaw: -0.6,
            pitch: -0.45,
            ortho: false,
            axis_view: None,
        }
    }
}

/// How far an orthographic editor camera sits from its focus (it sees
/// everything in front of its near plane, so this just has to be large).
const ORTHO_STANDOFF: f32 = 1000.0;

/// Standard views (Blender numpad / Unity scene gizmo).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum ViewPreset {
    Perspective,
    Top,
    Bottom,
    Front,
    Back,
    Right,
    Left,
}

impl ViewPreset {
    pub const ALL: [ViewPreset; 7] = [
        Self::Perspective,
        Self::Top,
        Self::Bottom,
        Self::Front,
        Self::Back,
        Self::Right,
        Self::Left,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Perspective => "Perspective",
            Self::Top => "Top",
            Self::Bottom => "Bottom",
            Self::Front => "Front",
            Self::Back => "Back",
            Self::Right => "Right",
            Self::Left => "Left",
        }
    }
    /// (yaw, pitch) of the view. "Front" looks down -Z.
    fn angles(self) -> Option<(f32, f32)> {
        use std::f32::consts::{FRAC_PI_2, PI};
        Some(match self {
            Self::Perspective => return None,
            Self::Top => (0.0, -FRAC_PI_2),
            Self::Bottom => (0.0, FRAC_PI_2),
            Self::Front => (0.0, 0.0),
            Self::Back => (PI, 0.0),
            Self::Right => (FRAC_PI_2, 0.0),
            Self::Left => (-FRAC_PI_2, 0.0),
        })
    }
}

/// A saved editor view (Shift+1…4 to recall, Cmd+Shift+1…4 to save).
#[derive(Clone, Copy, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub struct ViewBookmark {
    pub focus: [f32; 3],
    pub distance: f32,
    pub yaw: f32,
    pub pitch: f32,
    pub ortho: bool,
}

impl EditorCamera {
    pub fn transform(&self) -> Transform {
        let rot = Quat::from_euler(EulerRot::YXZ, self.yaw, self.pitch, 0.0);
        let standoff = if self.ortho {
            ORTHO_STANDOFF
        } else {
            self.distance
        };
        let pos = self.focus + rot * Vec3::new(0.0, 0.0, standoff);
        Transform::from_translation(pos).with_rotation(rot)
    }
    pub fn projection(&self) -> Projection {
        if self.ortho {
            Projection::Orthographic(OrthographicProjection {
                scaling_mode: bevy::camera::ScalingMode::FixedVertical {
                    viewport_height: self.distance,
                },
                near: 0.0,
                far: ORTHO_STANDOFF * 4.0,
                ..OrthographicProjection::default_3d()
            })
        } else {
            Projection::Perspective(PerspectiveProjection::default())
        }
    }
    pub fn orbit(&mut self, delta: Vec2) {
        if self.axis_view.take().is_some() {
            self.ortho = false;
        }
        self.yaw -= delta.x * 0.005;
        self.pitch = (self.pitch - delta.y * 0.005).clamp(-1.54, 1.54);
    }
    pub fn set_view(&mut self, preset: ViewPreset) {
        match preset.angles() {
            Some((yaw, pitch)) => {
                self.yaw = yaw;
                self.pitch = pitch;
                self.ortho = true;
                self.axis_view = Some(preset);
            }
            None => {
                self.ortho = false;
                self.axis_view = None;
            }
        }
    }
    /// Look through a transform (keeps the current focus distance).
    pub fn look_through(&mut self, t: &Transform, ortho: bool) {
        let (yaw, pitch, _) = t.rotation.to_euler(EulerRot::YXZ);
        self.yaw = yaw;
        self.pitch = pitch.clamp(-1.5707, 1.5707);
        self.ortho = ortho;
        self.axis_view = None;
        if !ortho {
            self.focus = t.translation + t.forward() * self.distance;
        } else {
            self.focus = t.translation + t.forward() * 10.0;
        }
    }
    pub fn bookmark(&self) -> ViewBookmark {
        ViewBookmark {
            focus: self.focus.to_array(),
            distance: self.distance,
            yaw: self.yaw,
            pitch: self.pitch,
            ortho: self.ortho,
        }
    }
    pub fn apply_bookmark(&mut self, b: &ViewBookmark) {
        self.focus = Vec3::from_array(b.focus);
        self.distance = b.distance;
        self.yaw = b.yaw;
        self.pitch = b.pitch;
        self.ortho = b.ortho;
        self.axis_view = None;
    }
    pub fn pan(&mut self, rotation: Quat, delta: Vec2) {
        let k = self.distance * 0.0015;
        self.focus += rotation * Vec3::new(-delta.x * k, delta.y * k, 0.0);
    }
    pub fn zoom(&mut self, scroll: f32) {
        self.distance = (self.distance * (1.0 - scroll * 0.1)).clamp(0.5, 500.0);
    }
}

/// Scene view display options.
#[derive(Resource, Debug, Clone)]
pub struct ViewportSettings {
    /// Render the scene view with the scene's environment (fog, exposure, bloom…).
    pub preview_environment: bool,
    /// Picture-in-picture view through the selected game camera.
    pub camera_preview: bool,
    /// Play mode: view through this camera instead of the highest priority one.
    pub camera_override: Option<EditorId>,
    /// 2D UI view: only the UI, laid out at the game's aspect ratio on a
    /// plain background (no scene).
    pub ui_2d: bool,
}

impl Default for ViewportSettings {
    fn default() -> Self {
        Self {
            preview_environment: true,
            camera_preview: true,
            camera_override: None,
            ui_2d: false,
        }
    }
}

/// Camera navigation runs before tools so tools see this frame's view.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct EditorCameraSet;

pub struct ViewportPlugin;

impl Plugin for ViewportPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ViewportSettings>()
            .add_systems(Startup, spawn_editor_camera)
            .add_systems(
                Update,
                (
                    (
                        editor_camera_controls,
                        sync_editor_projection,
                        choose_active_camera,
                        apply_viewport_rect,
                    )
                        .chain()
                        .in_set(EditorCameraSet),
                    draw_scene_gizmos,
                    draw_gameplay_gizmos,
                ),
            )
            .add_systems(
                PreUpdate,
                update_game_view_focus.after(bevy::input::InputSystems),
            )
            // Again at the end of the frame, after anything that resized the window.
            .add_systems(Last, apply_viewport_rect);
    }
}

fn spawn_editor_camera(mut commands: Commands) {
    let cam = EditorCamera::default();
    commands.spawn((
        Name::new("Editor Camera"),
        crate::runtime_session::EditorOwned,
        cam.transform(),
        cam,
        Camera3d::default(),
        Camera {
            order: 0,
            ..default()
        },
    ));
}

/// Re-create the editor camera if game code despawned it (self-healing).
pub fn ensure_editor_camera(world: &mut World) {
    if world.query::<&EditorCamera>().iter(world).next().is_some() {
        return;
    }
    let cam = EditorCamera::default();
    world.spawn((
        Name::new("Editor Camera"),
        crate::runtime_session::EditorOwned,
        cam.transform(),
        cam,
        Camera3d::default(),
        Camera {
            order: 0,
            ..default()
        },
    ));
    world.resource::<ConsoleLog>().push(
        LogLevel::Warn,
        "runtime",
        "The editor camera was removed during play and has been re-created",
    );
}

fn pointer_in_viewport(window: &Window, rect: &ViewportRect) -> bool {
    let Some(cursor) = window.cursor_position() else {
        return false;
    };
    let local = cursor - rect.logical_min;
    let size = rect.size.as_vec2() / window.scale_factor();
    local.x >= 0.0 && local.y >= 0.0 && local.x < size.x && local.y < size.y
}

/// Tell the game whether the pointer is over its picture (and not over a
/// panel), so a game that grabs the mouse on click leaves editor clicks alone.
/// With Play in a game window the game has its own window: always focused.
fn update_game_view_focus(
    egui_input: Res<EguiWantsInput>,
    window: Option<Single<&Window, With<PrimaryWindow>>>,
    rect: Res<ViewportRect>,
    settings: Option<Res<ProjectSettings>>,
    game_window: Option<Res<crate::game_window::GameWindow>>,
    focus: Option<ResMut<becy_runtime::game_view::GameViewFocus>>,
) {
    let Some(mut focus) = focus else { return };
    let Some(window) = window else { return };
    let own_window = game_window.is_some_and(|g| g.enabled);
    let over =
        own_window || pointer_in_viewport(&window, &rect) && !egui_input.is_pointer_over_area();
    // The game's frame: the viewport letterboxed to the project's resolution,
    // as `apply_viewport_rect` sizes the game cameras.
    let scale = window.scale_factor().max(0.01);
    let win = UVec2::new(window.physical_width(), window.physical_height());
    let (cursor, size) = match clamp_viewport(*rect, Some(win)) {
        Some(vp) if !own_window => {
            let vp = settings
                .as_ref()
                .map(|s| s.rendering.resolution)
                .map(|r| letterbox(&vp, r.x as f32 / r.y.max(1) as f32))
                .unwrap_or(vp);
            let min = vp.physical_position.as_vec2() / scale;
            (
                window.cursor_position().map(|c| c - min),
                vp.physical_size.as_vec2() / scale,
            )
        }
        _ => (
            window.cursor_position(),
            Vec2::new(window.width(), window.height()),
        ),
    };
    if focus.pointer_over != over
        || focus.cursor != cursor
        || focus.size != size
        || !focus.host_managed
    {
        focus.pointer_over = over;
        focus.cursor = cursor;
        focus.size = size;
        focus.host_managed = true;
    }
}

/// Always-available navigation, independent of the active tool:
/// RMB / Alt+LMB orbit, MMB / Shift+RMB pan, wheel zoom, RMB+WASDQE fly.
#[allow(clippy::too_many_arguments)]
fn editor_camera_controls(
    mut q: Query<(&mut EditorCamera, &mut Transform)>,
    mouse: Res<ButtonInput<MouseButton>>,
    keys: Res<ButtonInput<KeyCode>>,
    motion: Res<AccumulatedMouseMotion>,
    scroll: Res<AccumulatedMouseScroll>,
    egui_input: Res<EguiWantsInput>,
    window: Single<&Window, With<PrimaryWindow>>,
    rect: Res<ViewportRect>,
    time: Res<Time<Real>>,
    mut grabbed: Local<bool>,
) {
    let Ok((mut cam, mut transform)) = q.single_mut() else {
        return;
    };
    let over = pointer_in_viewport(&window, &rect) && !egui_input.is_pointer_over_area();
    let shift = keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight);
    let alt = keys.pressed(KeyCode::AltLeft) || keys.pressed(KeyCode::AltRight);
    let any = mouse.pressed(MouseButton::Right)
        || mouse.pressed(MouseButton::Middle)
        || (alt && mouse.pressed(MouseButton::Left));
    // A navigation drag that started in the viewport keeps working outside it.
    if mouse.any_just_pressed([MouseButton::Right, MouseButton::Middle, MouseButton::Left]) {
        *grabbed = over && any;
    }
    if !any {
        *grabbed = false;
    }
    if *grabbed {
        let orbit = (mouse.pressed(MouseButton::Right) && !shift)
            || (alt && mouse.pressed(MouseButton::Left));
        let pan =
            mouse.pressed(MouseButton::Middle) || (shift && mouse.pressed(MouseButton::Right));
        let rot = transform.rotation;
        if pan {
            cam.pan(rot, motion.delta);
        } else if orbit {
            cam.orbit(motion.delta);
        }
        if mouse.pressed(MouseButton::Right) {
            let mut v = Vec3::ZERO;
            for (k, d) in [
                (KeyCode::KeyW, rot * Vec3::NEG_Z),
                (KeyCode::KeyS, rot * Vec3::Z),
                (KeyCode::KeyA, rot * Vec3::NEG_X),
                (KeyCode::KeyD, rot * Vec3::X),
                (KeyCode::KeyE, Vec3::Y),
                (KeyCode::KeyQ, Vec3::NEG_Y),
            ] {
                if keys.pressed(k) {
                    v += d;
                }
            }
            let speed = (cam.distance * 0.8).max(2.0);
            cam.focus += v * time.delta_secs() * speed;
        }
    }
    if over && scroll.delta.y != 0.0 {
        cam.zoom(scroll.delta.y);
    }
    *transform = cam.transform();
}

/// Keep the editor camera's projection in step with its ortho setting / zoom.
fn sync_editor_projection(mut q: Query<(&EditorCamera, &mut Projection), Changed<EditorCamera>>) {
    for (cam, mut proj) in &mut q {
        let want = cam.projection();
        let same = match (&*proj, &want) {
            (Projection::Perspective(_), Projection::Perspective(_)) => true,
            (Projection::Orthographic(a), Projection::Orthographic(b)) => matches!(
                (a.scaling_mode, b.scaling_mode),
                (bevy::camera::ScalingMode::FixedVertical { viewport_height: x }, bevy::camera::ScalingMode::FixedVertical { viewport_height: y }) if x == y
            ),
            _ => false,
        };
        if !same {
            *proj = want;
        }
    }
}

fn with_editor_camera<R>(world: &mut World, f: impl FnOnce(&mut EditorCamera) -> R) -> Option<R> {
    let mut q = world.query::<&mut EditorCamera>();
    q.single_mut(world).ok().map(|mut c| f(&mut c))
}

pub fn set_view(world: &mut World, preset: ViewPreset) {
    with_editor_camera(world, |c| c.set_view(preset));
}

pub fn toggle_ortho(world: &mut World) {
    with_editor_camera(world, |c| {
        c.ortho = !c.ortho;
        if !c.ortho {
            c.axis_view = None;
        }
    });
}

/// The editor camera's perspective transform (ortho views stand far back;
/// for placing objects use the point of view at `distance`).
pub fn editor_view_transform(world: &mut World) -> Option<Transform> {
    with_editor_camera(world, |c| {
        let mut p = EditorCamera { ortho: false, ..*c };
        p.axis_view = None;
        p.transform()
    })
}

/// Look through the selected camera (or any selected object).
pub fn align_view_to_selected(world: &mut World) {
    let Some(e) = primary_entity(world) else {
        return world
            .resource::<ConsoleLog>()
            .warn("Select a camera (or object) to look through");
    };
    let Some(gt) = world.get::<GlobalTransform>(e).copied() else {
        return;
    };
    let ortho = world.get::<GameCamera>(e).is_some_and(|c| c.orthographic);
    let t = gt.compute_transform();
    with_editor_camera(world, |c| c.look_through(&t, ortho));
}

/// Move the selected object to the current view (undoable).
pub fn align_selected_to_view(world: &mut World) {
    let Some(e) = primary_entity(world) else {
        return world
            .resource::<ConsoleLog>()
            .warn("Select a camera (or object) to move to the view");
    };
    let Some(view) = editor_view_transform(world) else {
        return;
    };
    let Some(id) = world.get::<EditorId>(e).copied() else {
        return;
    };
    // Convert the world-space view into the object's parent space.
    let parent = world
        .get::<ChildOf>(e)
        .and_then(|p| world.get::<GlobalTransform>(p.parent()).copied());
    let local = match parent {
        Some(p) => GlobalTransform::from(view).reparented_to(&p),
        None => view,
    };
    let scale = world
        .get::<Transform>(e)
        .map(|t| t.scale)
        .unwrap_or(Vec3::ONE);
    let t = Transform { scale, ..local };
    match crate::history::SetComponent::typed(world, id, t) {
        Ok(mut cmd) => {
            cmd.label = "Align to view".into();
            let _ = crate::history::execute(world, cmd);
        }
        Err(err) => world.resource::<ConsoleLog>().error(err),
    }
}

/// The key bookmarks are stored under: the open scene, relative to the project.
pub fn bookmark_scene_key(world: &World) -> String {
    let doc = world.resource::<EditorDocument>();
    doc.scene_path
        .strip_prefix(&doc.project_root)
        .unwrap_or(&doc.scene_path)
        .to_string_lossy()
        .replace('\\', "/")
}

pub fn save_bookmark(world: &mut World, slot: u8) {
    let Some(b) = with_editor_camera(world, |c| c.bookmark()) else {
        return;
    };
    let key = bookmark_scene_key(world);
    world
        .resource_mut::<crate::assets::EditorPrefs>()
        .set_bookmark(&key, slot, b);
    world
        .resource::<ConsoleLog>()
        .info(format!("Saved view {slot} for {key}"));
}

pub fn recall_bookmark(world: &mut World, slot: u8) {
    let key = bookmark_scene_key(world);
    let b = world
        .get_resource::<crate::assets::EditorPrefs>()
        .and_then(|p| p.bookmark(&key, slot));
    match b {
        Some(b) => {
            with_editor_camera(world, |c| c.apply_bookmark(&b));
        }
        None => world.resource::<ConsoleLog>().warn(format!(
            "View {slot} is empty (save it with Cmd/Ctrl+Alt+{slot})"
        )),
    }
}

/// Focus the editor camera on an entity (F key / double-click in hierarchy).
pub fn focus_on(world: &mut World, e: Entity) {
    let Some(gt) = world.get::<GlobalTransform>(e).copied() else {
        return;
    };
    let radius = world
        .get::<Aabb>(e)
        .map(|a| (Vec3::from(a.half_extents) * gt.compute_transform().scale).length())
        .unwrap_or(1.0);
    let mut q = world.query::<&mut EditorCamera>();
    if let Ok(mut cam) = q.single_mut(world) {
        cam.focus = gt.translation();
        cam.distance = (radius * 3.0).max(2.0);
    }
}

/// In Edit mode (or when the user unticks "Game camera") the editor camera
/// renders; in Play mode the highest-priority [`GameCamera`] takes over.
fn choose_active_camera(
    state: Res<State<PlayState>>,
    doc: Res<EditorDocument>,
    runtimes: Res<crate::runtime_host::RuntimeManager>,
    settings: Res<ViewportSettings>,
    game_window: Option<Res<crate::game_window::GameWindow>>,
    mut editor: Query<&mut Camera, With<EditorCamera>>,
    mut game: Query<(&GameCamera, Option<&EditorId>, &mut Camera), Without<EditorCamera>>,
    game_views: Query<
        (),
        (
            With<becy_runtime::game_view::GameView>,
            Without<EditorCamera>,
        ),
    >,
) {
    let playing =
        *state.get() != PlayState::Edit && runtimes.shows_game_camera(doc.use_game_camera);
    // A camera picked in the toolbar wins (if it still exists).
    let forced = settings
        .camera_override
        .filter(|o| game.iter().any(|(_, id, _)| id == Some(o)));
    let best = game
        .iter()
        .map(|(g, _, _)| g.priority)
        .max()
        .filter(|_| playing);
    let mut chosen = false;
    for (g, id, mut cam) in &mut game {
        let pick = match forced {
            Some(f) => id == Some(&f),
            None => best == Some(g.priority),
        };
        let active = playing && pick && !chosen;
        chosen |= active;
        if cam.is_active != active {
            cam.is_active = active;
        }
    }
    // A game that built its own cameras shows its picture through them.
    chosen |= playing && !game_views.is_empty();
    // Playing in a game window: the viewport keeps the editor camera.
    let editor_active = !chosen || game_window.is_some_and(|g| g.enabled);
    if let Ok(mut cam) = editor.single_mut() {
        if cam.is_active != editor_active {
            cam.is_active = editor_active;
        }
    }
}

/// The camera viewport for a UI rect inside a window of `window` pixels
/// (`None` when nothing of it is visible).
pub fn clamp_viewport(rect: ViewportRect, window: Option<UVec2>) -> Option<Viewport> {
    let (mut min, mut size) = (rect.min, rect.size);
    if let Some(win) = window {
        min = min.min(win.saturating_sub(UVec2::ONE));
        size = size.min(win.saturating_sub(min));
    }
    (size.x > 0 && size.y > 0).then(|| Viewport {
        physical_position: min,
        physical_size: size,
        ..default()
    })
}

/// Only scene cameras follow the viewport rect (not the UI or preview cameras).
/// The rect is clamped to the window's current size: when the window shrinks,
/// the UI's rect is a frame old, and a viewport outside the render target is
/// a wgpu validation error that ends the app.
fn apply_viewport_rect(
    rect: Res<ViewportRect>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    settings: Option<Res<ProjectSettings>>,
    view: Option<Res<ViewportSettings>>,
    mut cams: Query<
        (
            &mut Camera,
            (Has<GameCamera>, Has<becy_runtime::game_view::GameView>),
            Option<&bevy::camera::RenderTarget>,
        ),
        Or<(
            With<EditorCamera>,
            With<GameCamera>,
            With<becy_runtime::game_view::GameView>,
        )>,
    >,
) {
    let window = windows
        .single()
        .ok()
        .map(|w| UVec2::new(w.physical_width(), w.physical_height()));
    let Some(vp) = clamp_viewport(*rect, window) else {
        return;
    };
    // Game cameras show the game's aspect ratio (letterboxed), like the shipped game.
    let game_vp = settings
        .map(|s| s.rendering.resolution)
        .map(|r| letterbox(&vp, r.x as f32 / r.y.max(1) as f32))
        .unwrap_or_else(|| vp.clone());
    for (mut cam, (authored_game, game_view), target) in &mut cams {
        let is_game = authored_game || game_view;
        // Cameras rendering into another window (Play in window) use all of it.
        // So do cameras drawing into an image (a game's low-res render target).
        if matches!(
            target,
            Some(bevy::camera::RenderTarget::Window(
                bevy::window::WindowRef::Entity(_)
            )) | Some(bevy::camera::RenderTarget::Image(_))
                | Some(bevy::camera::RenderTarget::TextureView(_))
        ) {
            continue;
        }
        // The 2D UI view shows the game's frame too.
        let ui_2d = view.as_ref().is_some_and(|v| v.ui_2d);
        let want = if is_game || ui_2d { &game_vp } else { &vp };
        if cam
            .viewport
            .as_ref()
            .map(|v| (v.physical_position, v.physical_size))
            != Some((want.physical_position, want.physical_size))
        {
            cam.viewport = Some(want.clone());
        }
    }
}

/// The largest centred sub-rectangle of `vp` with the given aspect ratio.
pub fn letterbox(vp: &Viewport, aspect: f32) -> Viewport {
    let size = vp.physical_size.as_vec2();
    if aspect <= 0.0 || size.x < 1.0 || size.y < 1.0 {
        return vp.clone();
    }
    let fit = if size.x / size.y > aspect {
        Vec2::new(size.y * aspect, size.y)
    } else {
        Vec2::new(size.x, size.x / aspect)
    };
    let fit = fit.max(Vec2::ONE).floor();
    let offset = ((size - fit) * 0.5).floor();
    Viewport {
        physical_position: vp.physical_position + offset.as_uvec2(),
        physical_size: fit.as_uvec2(),
        ..vp.clone()
    }
}

/// Passive scene gizmos: ground grid, selection bounds, light/camera icons.
fn draw_scene_gizmos(
    mut gizmos: Gizmos,
    selection: Res<Selection>,
    objects: Query<(
        &EditorId,
        &GlobalTransform,
        Option<&Aabb>,
        Option<&LightKind>,
        Option<&GameCamera>,
        Has<Mesh3d>,
        Has<becy_runtime::ModelInstance>,
    )>,
    editor_cam: Query<(&Camera, &GlobalTransform), With<EditorCamera>>,
) {
    let Ok((cam, cam_t)) = editor_cam.single() else {
        return;
    };
    if !cam.is_active {
        return;
    }
    let grid_color = Color::srgba(0.6, 0.6, 0.6, 0.25);
    for i in -20..=20 {
        let f = i as f32;
        let c = if i == 0 {
            Color::srgba(0.8, 0.8, 0.8, 0.5)
        } else {
            grid_color
        };
        gizmos.line(Vec3::new(f, 0.0, -20.0), Vec3::new(f, 0.0, 20.0), c);
        gizmos.line(Vec3::new(-20.0, 0.0, f), Vec3::new(20.0, 0.0, f), c);
    }
    let primary = selection.primary();
    for (id, gt, aabb, light, camera, has_mesh, is_model) in &objects {
        let selected = selection.contains(*id);
        if light.is_some() {
            let c = if selected {
                Color::srgb(1.0, 0.85, 0.2)
            } else {
                Color::srgb(0.9, 0.8, 0.4)
            };
            gizmos.sphere(Isometry3d::from_translation(gt.translation()), 0.25, c);
            gizmos.arrow(gt.translation(), gt.translation() + *gt.forward(), c);
        }
        if camera.is_some() {
            let c = if selected {
                Color::srgb(0.3, 0.8, 1.0)
            } else {
                Color::srgb(0.5, 0.6, 0.7)
            };
            let t = gt.compute_transform();
            gizmos.cube(
                Transform::from_translation(t.translation)
                    .with_rotation(t.rotation)
                    .with_scale(Vec3::new(0.5, 0.35, 0.6)),
                c,
            );
            gizmos.arrow(t.translation, t.translation + *gt.forward() * 1.2, c);
        }
        if !selected {
            continue;
        }
        // Pivot marker: where the object's origin is (rotate / scale happen
        // about it in Pivot mode). Constant size on screen.
        let p = gt.translation();
        let r = (cam_t.translation() - p).length().max(0.1) * 0.012;
        let pc = if Some(*id) == primary {
            Color::srgb(1.0, 0.62, 0.22)
        } else {
            Color::srgb(0.85, 0.52, 0.22)
        };
        gizmos
            .sphere(Isometry3d::from_translation(p), r, pc)
            .resolution(12);
        // Meshes and models get a real outline (selection_outline.rs); the
        // box stays for things without a surface.
        if has_mesh || is_model {
            continue;
        }
        if let Some(aabb) = aabb {
            let t = gt.compute_transform();
            let center = gt.transform_point(Vec3::from(aabb.center));
            let size = Vec3::from(aabb.half_extents) * 2.0 * t.scale * 1.02;
            // Active object: bright orange; other selected objects: dimmer.
            let c = if Some(*id) == primary {
                Color::srgb(1.0, 0.6, 0.1)
            } else {
                Color::srgb(0.85, 0.5, 0.2).with_alpha(0.7)
            };
            gizmos.cube(
                Transform::from_translation(center)
                    .with_rotation(t.rotation)
                    .with_scale(size),
                c,
            );
        }
    }
}

/// Invisible gameplay objects need a visual in the scene view: trigger
/// volumes as wireframes (green when occupied), spawn points as markers.
fn draw_gameplay_gizmos(
    mut gizmos: Gizmos,
    selection: Res<Selection>,
    triggers: Query<(&EditorId, &GlobalTransform, &TriggerVolume)>,
    spawns: Query<(&EditorId, &GlobalTransform, &SpawnPoint)>,
    editor_cam: Query<&Camera, With<EditorCamera>>,
) {
    if !editor_cam.single().map(|c| c.is_active).unwrap_or(false) {
        return;
    }
    for (id, gt, t) in &triggers {
        let occupied = t.occupants().next().is_some();
        let mut c = if occupied {
            Color::srgb(0.3, 1.0, 0.4)
        } else {
            Color::srgb(0.2, 0.8, 0.9)
        };
        if !selection.contains(*id) {
            c = c.with_alpha(0.6);
        }
        let tr = gt.compute_transform();
        match t.shape {
            TriggerShape::Box { half_extents } => {
                gizmos.cube(
                    Transform::from_translation(tr.translation)
                        .with_rotation(tr.rotation)
                        .with_scale(half_extents * 2.0 * tr.scale),
                    c,
                );
            }
            TriggerShape::Sphere { radius } => {
                gizmos.sphere(
                    Isometry3d::new(tr.translation, tr.rotation),
                    radius * tr.scale.max_element(),
                    c,
                );
            }
        }
    }
    for (id, gt, _) in &spawns {
        let c = if selection.contains(*id) {
            Color::srgb(1.0, 0.5, 1.0)
        } else {
            Color::srgb(0.85, 0.4, 0.85)
        };
        let p = gt.translation();
        gizmos.circle(
            Isometry3d::new(p, Quat::from_rotation_x(std::f32::consts::FRAC_PI_2)),
            0.4,
            c,
        );
        gizmos.line(p, p + Vec3::Y * 1.6, c);
        gizmos.arrow(
            p + Vec3::Y * 0.1,
            p + Vec3::Y * 0.1 + *gt.forward() * 0.8,
            c,
        );
    }
}
