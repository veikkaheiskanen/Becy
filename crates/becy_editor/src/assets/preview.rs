//! Asset previews.
//!
//! 3D assets (models, prefabs, scenes) render in an isolated "preview studio":
//! a camera that draws into an offscreen image on its own render layer, with
//! its own lights and grid, so previews never appear in (or light) the edited
//! scene. The image is shown in the Inspector through bevy_egui. Textures are
//! displayed directly; audio gets play/stop.
//!
//! The studio only renders while a preview is on screen, or while it bakes
//! **grid thumbnails** for 3D assets (models, prefabs, scenes, materials):
//! one asset at a time, only when the Inspector isn't using the studio, with
//! a fixed camera; the frame is captured into `Library/thumbnails/<uuid>.png`
//! (the same place texture thumbnails go). A thumbnail newer than its asset
//! is reused; a changed asset is re-baked.

use super::{AssetDatabase, AssetKind};
use crate::state::{ConsoleLog, LogLevel};
use becy_runtime::AssetUuid;
use becy_runtime::prelude::*;
use becy_runtime::sync::LockExt as _;
use bevy::app::{HierarchyPropagatePlugin, Propagate};
use bevy::camera::RenderTarget;
use bevy::camera::primitives::Aabb;
use bevy::camera::visibility::RenderLayers;
use bevy::gltf::GltfAssetLabel;
use bevy::prelude::*;
use bevy::render::render_resource::TextureFormat;
use bevy::world_serialization::WorldAssetRoot;
use bevy_egui::{EguiTextureHandle, EguiUserTextures, egui};

pub const PREVIEW_LAYER: usize = 30;
const SIZE: u32 = 512;

#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct PreviewGizmos;

#[derive(Component)]
pub struct PreviewCamera;

#[derive(Component)]
struct PreviewContent;

#[derive(Resource)]
pub struct PreviewStudio {
    pub image: Handle<Image>,
    pub texture_id: Option<egui::TextureId>,
    camera: Entity,
    /// Asset requested by the UI this frame.
    pub wanted: Option<AssetUuid>,
    shown: Option<AssetUuid>,
    root: Option<Entity>,
    /// Frames since content spawned (content is hidden until render layers propagate).
    age: u32,
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
    pub focus: Vec3,
    fitted: bool,
    pub auto_rotate: bool,
    /// Frame counter of the last time the UI displayed the preview.
    pub last_shown_frame: u64,
    frame: u64,
    pub error: Option<String>,
    // 2D textures
    pub texture_preview: Option<(AssetUuid, Handle<Image>, egui::TextureId)>,
    // audio
    pub audio: Option<Entity>,
    /// Mesh used to preview materials.
    pub material_shape: MaterialPreviewShape,
    /// Asset being rendered for a thumbnail (takes the studio while set).
    pub bake: Option<AssetUuid>,
}

/// Grid thumbnails for 3D assets, baked in the background.
#[derive(Resource, Default)]
pub struct ThumbnailBaker {
    pub queue: std::collections::VecDeque<AssetUuid>,
    /// (asset, frames spent on it, frames since the camera was fitted).
    pub current: Option<(AssetUuid, u32, u32)>,
    /// Capture requested; the studio keeps rendering until it arrives.
    capturing: bool,
    /// Assets that couldn't be rendered (not retried until they change).
    pub failed: std::collections::HashSet<AssetUuid>,
    pub baked: usize,
    scan_frame: u32,
    captured: std::sync::Arc<std::sync::Mutex<Vec<AssetUuid>>>,
}

/// Frames to wait after fitting before capturing (materials and textures settle).
const BAKE_SETTLE: u32 = 12;
/// Capture content that never gets bounds after this many frames.
const BAKE_UNFITTED: u32 = 120;
/// Give up on an asset after this many frames (e.g. a model that fails to load).
const BAKE_TIMEOUT: u32 = 600;

fn file_mtime(path: &std::path::Path) -> Option<u64> {
    std::fs::metadata(path)
        .ok()?
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
}

/// Queue 3D assets without an up-to-date thumbnail (checked twice a second:
/// a walk over the asset records, not the world).
fn queue_thumbnails(world: &mut World) {
    let tick = {
        let mut b = world.resource_mut::<ThumbnailBaker>();
        b.scan_frame = b.scan_frame.wrapping_add(1);
        b.scan_frame
    };
    if tick % 30 != 1 {
        return;
    }
    scan_thumbnails(world);
}

/// Queue (or adopt existing files for) assets missing a thumbnail.
pub fn scan_thumbnails(world: &mut World) {
    let pipeline_lib = world.resource::<super::AssetPipeline>().library.clone();
    let todo: Vec<(AssetUuid, bool)> = world
        .resource::<AssetDatabase>()
        .records()
        .filter(|r| has_3d_preview(r.kind) && !r.has_thumbnail)
        .map(|r| {
            let path = pipeline_lib
                .join("thumbnails")
                .join(format!("{}.png", r.uuid.uuid()));
            let fresh = file_mtime(&path).is_some_and(|t| t >= r.modified);
            (r.uuid, fresh)
        })
        .collect();
    let mut reuse = Vec::new();
    {
        let mut baker = world.resource_mut::<ThumbnailBaker>();
        for (id, fresh) in todo {
            if fresh {
                reuse.push(id);
            } else if !baker.queue.contains(&id)
                && baker.current.map(|c| c.0) != Some(id)
                && !baker.failed.contains(&id)
            {
                baker.queue.push_back(id);
            }
        }
    }
    if !reuse.is_empty() {
        let mut db = world.resource_mut::<AssetDatabase>();
        for id in reuse {
            if let Some(r) = db.get_mut(id) {
                r.has_thumbnail = true;
            }
        }
    }
}

/// Save what the Inspector's 3D preview shows now as the asset's grid
/// thumbnail (pick the angle by orbiting the preview first).
pub fn capture_preview_as_thumbnail(world: &mut World, id: AssetUuid) {
    let image = world.resource::<PreviewStudio>().image.clone();
    let path = world.resource::<super::AssetPipeline>().thumbnail_path(id);
    let captured = world.resource::<ThumbnailBaker>().captured.clone();
    let log = world.resource::<ConsoleLog>().clone();
    world
        .spawn(bevy::render::view::screenshot::Screenshot::image(image))
        .observe(
            move |ev: On<bevy::render::view::screenshot::ScreenshotCaptured>| {
                let result = ev
                    .image
                    .clone()
                    .try_into_dynamic()
                    .map_err(|e| e.to_string())
                    .and_then(|img| {
                        if let Some(d) = path.parent() {
                            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
                        }
                        img.thumbnail(256, 256)
                            .to_rgb8()
                            .save(&path)
                            .map_err(|e| e.to_string())
                    });
                match result {
                    Ok(()) => {
                        captured.lock_ok().push(id);
                        log.push(
                            LogLevel::Info,
                            "asset",
                            "Thumbnail updated from the preview",
                        );
                    }
                    Err(e) => log.push(LogLevel::Warn, "asset", format!("Thumbnail: {e}")),
                }
            },
        );
}

/// Drive the bake: start the next asset when the studio is free, capture
/// when the content is fitted and settled, record finished captures.
fn bake_thumbnails(world: &mut World) {
    // Captures finished on the render side.
    let done: Vec<AssetUuid> =
        std::mem::take(&mut *world.resource::<ThumbnailBaker>().captured.lock_ok());
    for id in &done {
        if let Some(r) = world.resource_mut::<AssetDatabase>().get_mut(*id) {
            r.has_thumbnail = true;
        }
        world
            .resource_mut::<super::ThumbnailCache>()
            .invalidate(*id);
        world.resource_mut::<ThumbnailBaker>().baked += 1;
    }
    let Some(mut st) = world.remove_resource::<PreviewStudio>() else {
        return;
    };
    let inspector_busy = st.wanted.is_some() && st.last_shown_frame + 2 >= st.frame;
    let mut baker = world.remove_resource::<ThumbnailBaker>().unwrap();
    match baker.current {
        // Waiting for the capture: keep the studio on this asset until it lands.
        Some((id, frames, _)) if baker.capturing => {
            if done.contains(&id) || frames > BAKE_TIMEOUT {
                baker.current = None;
                baker.capturing = false;
                st.bake = None;
            } else {
                baker.current = Some((id, frames + 1, 0));
            }
        }
        Some((id, _, _)) if inspector_busy => {
            // The Inspector needs the studio: put the asset back and wait.
            baker.queue.push_front(id);
            baker.current = None;
            st.bake = None;
        }
        Some((id, frames, settled)) => {
            let frames = frames + 1;
            // Content without meshes (a lights-only scene) has no bounds to
            // fit; after BAKE_UNFITTED frames it's captured with the default view.
            let ready = st.shown == Some(id) && (st.fitted || frames > BAKE_UNFITTED);
            let settled = if ready { settled + 1 } else { 0 };
            if settled >= BAKE_SETTLE {
                let path = world.resource::<super::AssetPipeline>().thumbnail_path(id);
                let captured = baker.captured.clone();
                let log = world.resource::<ConsoleLog>().clone();
                world
                    .spawn(bevy::render::view::screenshot::Screenshot::image(
                        st.image.clone(),
                    ))
                    .observe(
                        move |ev: On<bevy::render::view::screenshot::ScreenshotCaptured>| {
                            let result = ev
                                .image
                                .clone()
                                .try_into_dynamic()
                                .map_err(|e| e.to_string())
                                .and_then(|img| {
                                    if let Some(d) = path.parent() {
                                        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
                                    }
                                    img.thumbnail(256, 256)
                                        .to_rgb8()
                                        .save(&path)
                                        .map_err(|e| e.to_string())
                                });
                            match result {
                                Ok(()) => captured.lock_ok().push(id),
                                Err(e) => log.push(
                                    LogLevel::Warn,
                                    "asset",
                                    format!("Thumbnail for {}: {e}", path.display()),
                                ),
                            }
                        },
                    );
                baker.capturing = true;
                baker.current = Some((id, frames, settled));
            } else if frames > BAKE_TIMEOUT || st.error.is_some() && st.shown == Some(id) {
                world.resource::<ConsoleLog>().push(
                    LogLevel::Debug,
                    "asset",
                    format!(
                        "No thumbnail for asset {} ({})",
                        id.short(),
                        st.error.clone().unwrap_or_else(|| "timed out".into())
                    ),
                );
                baker.failed.insert(id);
                baker.current = None;
                st.bake = None;
            } else {
                baker.current = Some((id, frames, settled));
            }
        }
        None if !inspector_busy => {
            if let Some(id) = baker.queue.pop_front() {
                baker.current = Some((id, 0, 0));
                st.bake = Some(id);
            }
        }
        None => {}
    }
    world.insert_resource(baker);
    world.insert_resource(st);
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum MaterialPreviewShape {
    #[default]
    Sphere,
    Cube,
    Plane,
}

impl MaterialPreviewShape {
    pub const ALL: [Self; 3] = [Self::Sphere, Self::Cube, Self::Plane];
    pub fn label(self) -> &'static str {
        match self {
            Self::Sphere => "Sphere",
            Self::Cube => "Cube",
            Self::Plane => "Plane",
        }
    }
}

pub struct PreviewPlugin;

impl Plugin for PreviewPlugin {
    fn build(&self, app: &mut App) {
        app.init_gizmo_group::<PreviewGizmos>()
            .add_plugins(HierarchyPropagatePlugin::<RenderLayers>::new(PostUpdate))
            .add_systems(Startup, setup)
            .init_resource::<ThumbnailBaker>()
            .add_systems(
                Update,
                (queue_thumbnails, bake_thumbnails, update_studio).chain(),
            );
    }
}

fn setup(
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    mut gizmo_store: ResMut<GizmoConfigStore>,
) {
    let image = images.add(Image::new_target_texture(
        SIZE,
        SIZE,
        TextureFormat::Rgba8Unorm,
        Some(TextureFormat::Rgba8UnormSrgb),
    ));
    let layer = RenderLayers::layer(PREVIEW_LAYER);
    let camera = commands
        .spawn((
            Name::new("Preview Camera"),
            PreviewCamera,
            crate::runtime_session::EditorOwned,
            Camera3d::default(),
            Camera {
                order: -10,
                is_active: false,
                clear_color: ClearColorConfig::Custom(Color::srgb(0.13, 0.14, 0.16)),
                ..default()
            },
            RenderTarget::Image(image.clone().into()),
            Transform::from_xyz(2.0, 2.0, 4.0).looking_at(Vec3::ZERO, Vec3::Y),
            layer.clone(),
        ))
        .id();
    commands.spawn((
        Name::new("Preview Key Light"),
        crate::runtime_session::EditorOwned,
        DirectionalLight {
            illuminance: 6000.0,
            shadow_maps_enabled: false,
            ..default()
        },
        Transform::from_xyz(3.0, 6.0, 4.0).looking_at(Vec3::ZERO, Vec3::Y),
        layer.clone(),
    ));
    commands.spawn((
        Name::new("Preview Fill Light"),
        crate::runtime_session::EditorOwned,
        DirectionalLight {
            illuminance: 1500.0,
            color: Color::srgb(0.7, 0.8, 1.0),
            shadow_maps_enabled: false,
            ..default()
        },
        Transform::from_xyz(-4.0, 2.0, -3.0).looking_at(Vec3::ZERO, Vec3::Y),
        layer.clone(),
    ));
    let (cfg, _) = gizmo_store.config_mut::<PreviewGizmos>();
    cfg.render_layers = layer;
    commands.insert_resource(PreviewStudio {
        image,
        texture_id: None,
        camera,
        wanted: None,
        shown: None,
        root: None,
        age: 0,
        yaw: 0.6,
        pitch: -0.35,
        distance: 4.0,
        focus: Vec3::ZERO,
        fitted: false,
        auto_rotate: true,
        last_shown_frame: 0,
        frame: 0,
        error: None,
        texture_preview: None,
        audio: None,
        material_shape: MaterialPreviewShape::Sphere,
        bake: None,
    });
}

/// Which kinds get a live 3D preview.
pub fn has_3d_preview(kind: AssetKind) -> bool {
    matches!(
        kind,
        AssetKind::Model | AssetKind::Prefab | AssetKind::Scene | AssetKind::Material
    )
}

fn update_studio(world: &mut World) {
    let Some(mut st) = world.remove_resource::<PreviewStudio>() else {
        return;
    };
    st.frame += 1;
    let baking = st.bake.is_some();
    let visible = baking || st.last_shown_frame + 2 >= st.frame;
    let wanted = st.bake.or(st.wanted.filter(|_| visible));

    // Swap content when the requested asset changes.
    if wanted != st.shown {
        if let Some(root) = st.root.take() {
            if let Ok(e) = world.get_entity_mut(root) {
                e.despawn();
            }
        }
        st.shown = wanted;
        st.error = None;
        st.fitted = false;
        st.age = 0;
        st.focus = Vec3::ZERO;
        st.distance = 4.0;
        if let Some(id) = wanted {
            match spawn_content(world, id, st.material_shape) {
                Ok(root) => st.root = root,
                Err(e) => st.error = Some(e),
            }
        }
    }
    let active = st.root.is_some() && visible;
    if let Some(mut cam) = world.get_mut::<Camera>(st.camera) {
        if cam.is_active != active {
            cam.is_active = active;
        }
    }
    if !active {
        world.insert_resource(st);
        return;
    }
    st.age += 1;
    // Reveal after render layers have propagated (avoids a one-frame flash in the main view).
    if st.age == 3 {
        if let Some(root) = st.root {
            world.entity_mut(root).insert(Visibility::Inherited);
        }
    }
    // Auto-fit the camera to the content's bounds once it has loaded.
    if !st.fitted && st.age > 3 {
        if let Some((center, radius)) = st.root.and_then(|r| bounds(world, r)) {
            st.focus = center;
            st.distance = (radius * 2.6).max(0.5);
            st.fitted = true;
        }
    }
    if baking {
        // Thumbnails: the same three-quarter view every time.
        (st.yaw, st.pitch) = (0.6, -0.35);
    } else if st.auto_rotate {
        st.yaw += 0.006;
    }
    let rot = Quat::from_euler(EulerRot::YXZ, st.yaw, st.pitch, 0.0);
    let t = Transform::from_translation(st.focus + rot * Vec3::new(0.0, 0.0, st.distance))
        .with_rotation(rot);
    world.entity_mut(st.camera).insert(t);

    // Ground grid sized to the content.
    let mut gizmos = bevy::ecs::system::SystemState::<Gizmos<PreviewGizmos>>::new(world);
    if let Ok(mut g) = gizmos.get_mut(world) {
        let step = (st.distance / 8.0).max(0.05);
        let y = st.focus.y - st.distance / 2.6;
        for i in -10..=10 {
            let f = i as f32 * step;
            let c = Color::srgba(0.6, 0.6, 0.6, if i == 0 { 0.5 } else { 0.18 });
            g.line(
                Vec3::new(f, y, -10.0 * step) + st.focus.with_y(0.0),
                Vec3::new(f, y, 10.0 * step) + st.focus.with_y(0.0),
                c,
            );
            g.line(
                Vec3::new(-10.0 * step, y, f) + st.focus.with_y(0.0),
                Vec3::new(10.0 * step, y, f) + st.focus.with_y(0.0),
                c,
            );
        }
    }
    gizmos.apply(world);
    world.insert_resource(st);
}

/// Show a different mesh for the material preview (respawns the content).
pub fn set_material_shape(world: &mut World, shape: MaterialPreviewShape) {
    let root = {
        let mut st = world.resource_mut::<PreviewStudio>();
        if st.material_shape == shape {
            return;
        }
        st.material_shape = shape;
        st.shown = None;
        st.root.take()
    };
    if let Some(Ok(e)) = root.map(|r| world.get_entity_mut(r)) {
        e.despawn();
    }
}

fn spawn_content(
    world: &mut World,
    id: AssetUuid,
    shape: MaterialPreviewShape,
) -> Result<Option<Entity>, String> {
    let rec = world
        .resource::<AssetDatabase>()
        .get(id)
        .cloned()
        .ok_or("unknown asset")?;
    if !has_3d_preview(rec.kind) {
        return Ok(None);
    }
    let root = world
        .spawn((
            Name::new("Preview Root"),
            PreviewContent,
            crate::runtime_session::EditorOwned,
            Transform::default(),
            Visibility::Hidden,
            RenderLayers::layer(PREVIEW_LAYER),
            Propagate(RenderLayers::layer(PREVIEW_LAYER)),
        ))
        .id();
    match rec.kind {
        AssetKind::Material => {
            let mesh = match shape {
                MaterialPreviewShape::Sphere => Mesh::from(Sphere::new(0.8).mesh().uv(64, 32)),
                MaterialPreviewShape::Cube => Mesh::from(Cuboid::from_length(1.2)),
                MaterialPreviewShape::Plane => Mesh::from(Plane3d::default().mesh().size(2.0, 2.0)),
            };
            let mesh = world.resource_mut::<Assets<Mesh>>().add(
                mesh.with_generated_tangents()
                    .unwrap_or_else(|_| Mesh::from(Sphere::new(0.8))),
            );
            let material: Handle<StandardMaterial> =
                world.resource::<AssetServer>().load(rec.path.clone());
            world.spawn((
                Mesh3d(mesh),
                MeshMaterial3d(material),
                Transform::default(),
                ChildOf(root),
            ));
        }
        AssetKind::Model => {
            let handle = world
                .resource::<AssetServer>()
                .load(GltfAssetLabel::Scene(0).from_asset(rec.path.clone()));
            world.entity_mut(root).insert(WorldAssetRoot(handle));
        }
        AssetKind::Prefab | AssetKind::Scene => {
            let abs = world.resource::<AssetDatabase>().abs_path(&rec.path);
            let mut template = becy_runtime::scene_io::read_scene(world, &abs)?;
            // Preview copies are not scene objects. Strip identity *before* spawning
            // so they never enter the hierarchy, selection, snapshots or the id index
            // (previewing the open scene would otherwise collide with live ids).
            let strip = [
                std::any::TypeId::of::<SceneObject>(),
                std::any::TypeId::of::<EditorId>(),
                std::any::TypeId::of::<GameCamera>(),
            ];
            for e in &mut template.entities {
                e.components.retain(|c| {
                    c.get_represented_type_info()
                        .is_none_or(|t| !strip.contains(&t.type_id()))
                });
            }
            let spawned = becy_runtime::write_scene(world, &template)?;
            for e in &spawned {
                let mut ec = world.entity_mut(*e);
                if ec.get::<ChildOf>().is_none() {
                    ec.insert(ChildOf(root));
                }
            }
        }
        _ => {}
    }
    Ok(Some(root))
}

fn bounds(world: &mut World, root: Entity) -> Option<(Vec3, f32)> {
    let mut stack = vec![root];
    let (mut min, mut max) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
    let mut any = false;
    while let Some(e) = stack.pop() {
        if let (Some(aabb), Some(gt)) = (world.get::<Aabb>(e), world.get::<GlobalTransform>(e)) {
            let (c, h) = (Vec3::from(aabb.center), Vec3::from(aabb.half_extents));
            for corner in [-1.0f32, 1.0]
                .iter()
                .flat_map(|x| [-1.0f32, 1.0].map(move |y| (x, y)))
                .flat_map(|(x, y)| [-1.0f32, 1.0].map(move |z| Vec3::new(*x, y, z)))
            {
                let p = gt.transform_point(c + h * corner);
                min = min.min(p);
                max = max.max(p);
                any = true;
            }
        }
        if let Some(children) = world.get::<Children>(e) {
            stack.extend(children.iter());
        }
    }
    any.then(|| ((min + max) * 0.5, ((max - min).length() * 0.5).max(0.05)))
}

// ---------------------------------------------------------------- UI

/// Draw the preview for `id` (call from the Inspector). Handles orbit/zoom input.
pub fn preview_ui(world: &mut World, ui: &mut egui::Ui, id: AssetUuid, kind: AssetKind) {
    if let Some(req) = ui
        .ctx()
        .data_mut(|d| d.remove_temp::<AssetUuid>(egui::Id::new("thumb_from_preview")))
    {
        capture_preview_as_thumbnail(world, req);
    }
    let width = ui.available_width().min(360.0);
    match kind {
        k if has_3d_preview(k) => {
            let image = world.resource::<PreviewStudio>().image.clone();
            let tex = match world.resource::<PreviewStudio>().texture_id {
                Some(t) => t,
                None => {
                    let t = world
                        .resource_mut::<EguiUserTextures>()
                        .add_image(EguiTextureHandle::Strong(image));
                    world.resource_mut::<PreviewStudio>().texture_id = Some(t);
                    t
                }
            };
            let mut st = world.resource_mut::<PreviewStudio>();
            st.wanted = Some(id);
            st.last_shown_frame = st.frame;
            let resp = ui.add(
                egui::Image::new((tex, egui::vec2(width, width)))
                    .sense(egui::Sense::click_and_drag()),
            );
            if resp.dragged() {
                let d = resp.drag_delta();
                st.yaw -= d.x * 0.01;
                st.pitch = (st.pitch - d.y * 0.01).clamp(-1.5, 1.5);
                st.auto_rotate = false;
            }
            if resp.hovered() {
                let scroll = ui.input(|i| i.smooth_scroll_delta.y);
                if scroll != 0.0 {
                    st.distance = (st.distance * (1.0 - scroll * 0.002)).max(0.05);
                }
            }
            if resp.double_clicked() {
                st.fitted = false;
            }
            let err = st.error.clone();
            let mut use_view = false;
            ui.horizontal(|ui| {
                ui.checkbox(&mut st.auto_rotate, "Auto-rotate");
                use_view = ui
                    .small_button(format!("{}  Use as thumbnail", crate::icons::CAMERA))
                    .on_hover_text("Save this view as the asset's thumbnail in the Assets grid")
                    .clicked();
                ui.add(
                    egui::Label::new(
                        egui::RichText::new("drag: orbit · wheel: zoom · double-click: refit")
                            .weak(),
                    )
                    .truncate(),
                );
            });
            if use_view {
                ui.ctx()
                    .data_mut(|d| d.insert_temp(egui::Id::new("thumb_from_preview"), id));
            }
            if let Some(e) = err {
                ui.colored_label(crate::theme::error(), e);
            }
        }
        AssetKind::Texture => {
            let Some(rec) = world.resource::<AssetDatabase>().get(id).cloned() else {
                return;
            };
            let current = world
                .resource::<PreviewStudio>()
                .texture_preview
                .as_ref()
                .map(|t| t.0);
            if current != Some(id) {
                if let Some((_, old, _)) =
                    world.resource_mut::<PreviewStudio>().texture_preview.take()
                {
                    world.resource_mut::<EguiUserTextures>().remove_image(&old);
                }
                let handle: Handle<Image> = world.resource::<AssetServer>().load(rec.path.clone());
                let tex = world
                    .resource_mut::<EguiUserTextures>()
                    .add_image(EguiTextureHandle::Strong(handle.clone()));
                world.resource_mut::<PreviewStudio>().texture_preview = Some((id, handle, tex));
            }
            let (w, h) = (
                rec.metadata
                    .get("width")
                    .and_then(|v| v.parse::<f32>().ok())
                    .unwrap_or(1.0),
                rec.metadata
                    .get("height")
                    .and_then(|v| v.parse::<f32>().ok())
                    .unwrap_or(1.0),
            );
            let tex = world
                .resource::<PreviewStudio>()
                .texture_preview
                .as_ref()
                .unwrap()
                .2;
            let size = if w >= h {
                egui::vec2(width, width * h / w)
            } else {
                egui::vec2(width * w / h, width)
            };
            // Checkerboard behind transparent pixels.
            let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
            let painter = ui.painter_at(rect);
            let cell = 8.0;
            for yi in 0..(rect.height() / cell).ceil() as i32 {
                for xi in 0..(rect.width() / cell).ceil() as i32 {
                    let c = if (xi + yi) % 2 == 0 {
                        egui::Color32::from_gray(70)
                    } else {
                        egui::Color32::from_gray(50)
                    };
                    let r = egui::Rect::from_min_size(
                        rect.min + egui::vec2(xi as f32 * cell, yi as f32 * cell),
                        egui::vec2(cell, cell),
                    )
                    .intersect(rect);
                    painter.rect_filled(r, 0.0, c);
                }
            }
            painter.image(
                tex,
                rect,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
        }
        AssetKind::Audio => crate::audio_edit::asset_preview_ui(world, ui, id),
        AssetKind::Animation
            if world
                .resource::<AssetDatabase>()
                .get(id)
                .is_some_and(|r| r.path.ends_with(".anim.ron")) =>
        {
            let rel = world
                .resource::<AssetDatabase>()
                .get(id)
                .map(|r| r.path.clone())
                .unwrap_or_default();
            let abs = world.resource::<AssetDatabase>().abs_path(&rel);
            match std::fs::read_to_string(&abs)
                .map_err(|e| e.to_string())
                .and_then(|t| becy_runtime::animation::ClipDesc::from_ron(&t))
            {
                Ok(clip) => crate::animation::clip_preview_ui(
                    ui,
                    &clip,
                    egui::Id::new(("clip_preview", id)),
                ),
                Err(e) => {
                    ui.colored_label(
                        crate::theme::error(),
                        format!("Can't preview this clip: {e}"),
                    );
                }
            }
        }
        AssetKind::Animation => {
            ui.label(egui::RichText::new("Clip inside a model: play it with an Animator (Animation panel) on the placed model.").weak());
        }
        _ => {}
    }
}
