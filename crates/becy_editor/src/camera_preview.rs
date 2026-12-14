//! Camera preview: while a game camera is selected in Edit mode, a small
//! picture-in-picture in the viewport shows what it sees (like Unity's
//! Camera Preview / Godot's camera "Preview" toggle).
//!
//! An editor-owned camera renders into an offscreen image, copying the
//! previewed camera's transform and projection every frame and using the
//! scene environment. The image has the game's aspect ratio (Project
//! Settings › Rendering › resolution). The previewed camera is the selected
//! one, or a camera **pinned** from the preview's header (any of the scene's
//! game cameras), which stays visible while other objects are selected. Editor gizmos live on [`EDITOR_GIZMO_LAYER`], which only
//! the editor camera renders, so neither the preview nor game cameras in Play
//! mode show gizmos.

use crate::state::*;
use crate::viewport::{EditorCamera, ViewportSettings};
use becy_runtime::EnvironmentTarget;
use becy_runtime::prelude::*;
use bevy::camera::RenderTarget;
use bevy::camera::visibility::RenderLayers;
use bevy::prelude::*;
use bevy::render::render_resource::TextureFormat;
use bevy_egui::{EguiTextureHandle, EguiUserTextures, egui};

/// Render layer for editor-only gizmos (scene grid, selection, light reach).
pub const EDITOR_GIZMO_LAYER: usize = 29;
/// Width of the preview image (height follows the game's aspect ratio).
const WIDTH: u32 = 480;

/// Preview image size for a game resolution.
pub fn preview_size(resolution: UVec2) -> UVec2 {
    let aspect = (resolution.x.max(1) as f32 / resolution.y.max(1) as f32).clamp(0.25, 4.0);
    UVec2::new(
        WIDTH,
        ((WIDTH as f32 / aspect).round() as u32).clamp(60, 960),
    )
}

#[derive(Resource)]
pub struct CameraPreview {
    pub image: Handle<Image>,
    pub texture_id: Option<egui::TextureId>,
    camera: Entity,
    /// The game camera being previewed this frame.
    pub target: Option<Entity>,
    /// Camera shown regardless of the selection.
    pub pinned: Option<EditorId>,
    /// Current image size.
    pub size: UVec2,
}

pub struct CameraPreviewPlugin;

impl Plugin for CameraPreviewPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, setup)
            .add_systems(Update, (gizmo_layers, update_preview));
    }
}

fn setup(
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    mut store: ResMut<GizmoConfigStore>,
) {
    let size = preview_size(UVec2::new(1280, 720));
    let image = images.add(Image::new_target_texture(
        size.x,
        size.y,
        TextureFormat::Rgba8Unorm,
        Some(TextureFormat::Rgba8UnormSrgb),
    ));
    let camera = commands
        .spawn((
            Name::new("Camera Preview"),
            crate::runtime_session::EditorOwned,
            EnvironmentTarget,
            Camera3d::default(),
            Camera {
                order: -5,
                is_active: false,
                ..default()
            },
            RenderTarget::Image(image.clone().into()),
            RenderLayers::layer(0),
        ))
        .id();
    commands.insert_resource(CameraPreview {
        image,
        texture_id: None,
        camera,
        target: None,
        pinned: None,
        size,
    });
    let layer = RenderLayers::layer(EDITOR_GIZMO_LAYER);
    store
        .config_mut::<DefaultGizmoConfigGroup>()
        .0
        .render_layers = layer.clone();
    store
        .config_mut::<crate::tools::ToolGizmos>()
        .0
        .render_layers = layer;
}

/// The editor camera sees the scene and the editor gizmo layer.
fn gizmo_layers(
    mut commands: Commands,
    settings: Option<Res<crate::viewport::ViewportSettings>>,
    cams: Query<(Entity, Option<&RenderLayers>), With<EditorCamera>>,
) {
    // (The 2D UI view sets its own layers.)
    if settings.is_some_and(|s| s.ui_2d) {
        return;
    }
    for (e, layers) in &cams {
        if !layers.is_some_and(|l| l.intersects(&RenderLayers::layer(EDITOR_GIZMO_LAYER))) {
            commands
                .entity(e)
                .insert(RenderLayers::from_layers(&[0, EDITOR_GIZMO_LAYER]));
        }
    }
}

fn update_preview(world: &mut World) {
    let Some(mut st) = world.remove_resource::<CameraPreview>() else {
        return;
    };
    let enabled =
        world.resource::<ViewportSettings>().camera_preview && crate::ops::is_editing(world);
    let editor_active = world
        .query_filtered::<&Camera, With<EditorCamera>>()
        .iter(world)
        .next()
        .is_some_and(|c| c.is_active);
    // Match the game's aspect ratio.
    let wanted = preview_size(
        world
            .get_resource::<ProjectSettings>()
            .map(|s| s.rendering.resolution)
            .unwrap_or(UVec2::new(1280, 720)),
    );
    if wanted != st.size {
        if let Some(mut img) = world.resource_mut::<Assets<Image>>().get_mut(&st.image) {
            img.resize(bevy::render::render_resource::Extent3d {
                width: wanted.x,
                height: wanted.y,
                depth_or_array_layers: 1,
            });
        }
        st.size = wanted;
    }
    let pinned = st
        .pinned
        .and_then(|id| find_by_id(world, id))
        .filter(|e| world.get::<GameCamera>(*e).is_some());
    if st.pinned.is_some() && pinned.is_none() {
        st.pinned = None; // the camera was deleted
    }
    let selected = primary_entity(world).filter(|e| world.get::<GameCamera>(*e).is_some());
    st.target = selected.or(pinned).filter(|_| enabled && editor_active);
    let active = st.target.is_some();
    if let Some(target) = st.target {
        let gt = world
            .get::<GlobalTransform>(target)
            .copied()
            .unwrap_or_default();
        let projection = world
            .get::<GameCamera>(target)
            .map(|c| c.projection())
            .unwrap_or_default();
        world
            .entity_mut(st.camera)
            .insert((gt.compute_transform(), projection));
    }
    if let Some(mut cam) = world.get_mut::<Camera>(st.camera) {
        if cam.is_active != active {
            cam.is_active = active;
        }
    }
    world.insert_resource(st);
}

/// Draw the picture-in-picture in the viewport's corner (called by the UI).
pub fn overlay(world: &mut World, ctx: &egui::Context, viewport: egui::Rect) {
    let Some(target) = world.get_resource::<CameraPreview>().and_then(|p| p.target) else {
        return;
    };
    let tex = match world.resource::<CameraPreview>().texture_id {
        Some(t) => t,
        None => {
            let image = world.resource::<CameraPreview>().image.clone();
            let t = world
                .resource_mut::<EguiUserTextures>()
                .add_image(EguiTextureHandle::Strong(image));
            world.resource_mut::<CameraPreview>().texture_id = Some(t);
            t
        }
    };
    let name = world
        .get::<Name>(target)
        .map(|n| n.as_str().to_string())
        .unwrap_or_else(|| "Camera".into());
    let px = world.resource::<CameraPreview>().size;
    let width = (viewport.width() * 0.3).clamp(160.0, 360.0);
    let size = egui::vec2(width, width * px.y as f32 / px.x as f32);
    let mut align = false;
    let target_id = world.get::<EditorId>(target).copied();
    let mut pinned = world.resource::<CameraPreview>().pinned;
    let cameras: Vec<(EditorId, String)> = world
        .query::<(&EditorId, &GameCamera, Option<&Name>)>()
        .iter(world)
        .map(|(id, _, n)| {
            (
                *id,
                n.map(|n| n.to_string()).unwrap_or_else(|| "Camera".into()),
            )
        })
        .collect();
    egui::Area::new(egui::Id::new("camera_preview_pip"))
        .order(egui::Order::Foreground)
        .fixed_pos(viewport.right_bottom() - size - egui::vec2(12.0, 34.0))
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style())
                .inner_margin(4.0)
                .show(ui, |ui| {
                    ui.set_width(size.x);
                    ui.horizontal(|ui| {
                        ui.menu_button(
                            egui::RichText::new(format!(
                                "{i_video_camera}  {name}",
                                i_video_camera = crate::icons::VIDEO_CAMERA
                            ))
                            .small()
                            .strong(),
                            |ui| {
                                for (id, n) in &cameras {
                                    if ui
                                        .selectable_label(Some(*id) == target_id, n)
                                        .on_hover_text("Preview (and pin) this camera")
                                        .clicked()
                                    {
                                        pinned = Some(*id);
                                        ui.close();
                                    }
                                }
                            },
                        );
                        let is_pinned = pinned.is_some() && pinned == target_id;
                        if ui
                            .selectable_label(
                                is_pinned,
                                egui::RichText::new(crate::icons::PUSH_PIN).small(),
                            )
                            .on_hover_text(
                                "Keep previewing this camera when other objects are selected",
                            )
                            .clicked()
                        {
                            pinned = if is_pinned { None } else { target_id };
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .small_button("Look through")
                                .on_hover_text("Align the scene view to this camera (0)")
                                .clicked()
                            {
                                align = true;
                            }
                        });
                    });
                    ui.image((tex, size));
                });
        });
    world.resource_mut::<CameraPreview>().pinned = pinned;
    if align {
        // Look through the previewed camera (it may be pinned, not selected).
        if let Some(id) = target_id {
            world.resource_mut::<Selection>().set(id);
        }
        crate::viewport::align_view_to_selected(world);
    }
}
