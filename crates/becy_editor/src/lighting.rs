//! Lighting and environment tools.
//!
//! * **Environment** — the Scene panel (Inspector with nothing selected) edits
//!   the scene's [`SceneEnvironment`] (ambient, background, fog, tonemapping,
//!   exposure, bloom) through the undoable [`SetResource`] command. The scene
//!   view previews it when *Preview environment* is on.
//! * **Light inspector** — the built-in `LightKind` inspector adds a colour
//!   temperature (Kelvin) control on top of the reflected fields.
//! * **Light gizmos** — selected lights show their reach: a range sphere for
//!   point lights, inner/outer cones for spot lights, parallel rays for the sun.

use crate::history::{self, SetResource};
use crate::state::*;
use crate::ui::reflect_ui::{ReflectCx, edit_default};
use crate::viewport::{EditorCamera, ViewportSettings};
use becy_runtime::prelude::*;
use becy_runtime::{EnvironmentTarget, SceneEnvironment, color_from_temperature};
use bevy::prelude::*;
use bevy_egui::egui::{self, RichText, Ui};

pub struct LightingPlugin;

impl Plugin for LightingPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<crate::ui::custom::InspectorRegistry>();
        app.world_mut()
            .resource_mut::<crate::ui::custom::InspectorRegistry>()
            .register::<LightKind>(light_inspector);
        app.add_systems(Update, (sync_environment_preview, draw_light_gizmos))
            .add_systems(Last, no_fog_in_ortho_views);
    }
}

/// Light colour by temperature, on top of the normal fields.
fn light_inspector(ui: &mut Ui, light: &mut LightKind, cx: &ReflectCx, id: egui::Id) -> bool {
    let mut changed = edit_default(ui, light, cx, id);
    let kelvin_id = id.with("kelvin");
    let mut kelvin: f32 = ui.data(|d| d.get_temp(kelvin_id)).unwrap_or(6500.0);
    ui.horizontal(|ui| {
        ui.label("Temperature").on_hover_text("Set the colour from a black-body temperature (1900 K candle … 6500 K daylight … 10000 K sky)");
        let r = ui.add(egui::Slider::new(&mut kelvin, 1000.0..=12000.0).suffix(" K").step_by(50.0));
        ui.data_mut(|d| d.insert_temp(kelvin_id, kelvin));
        if r.changed() {
            light.set_color(color_from_temperature(kelvin));
            changed = true;
        }
        for (label, k) in [("Candle", 1900.0), ("Tungsten", 3200.0), ("Day", 6500.0)] {
            if ui.small_button(label).clicked() {
                ui.data_mut(|d| d.insert_temp(kelvin_id, k));
                light.set_color(color_from_temperature(k));
                changed = true;
            }
        }
    });
    changed
}

/// Environment section of the Scene panel.
pub fn environment_ui(world: &mut World, ui: &mut Ui) {
    let before = world
        .get_resource::<SceneEnvironment>()
        .cloned()
        .unwrap_or_default();
    let mut edited = before.clone();
    let registry_arc = world.resource::<AppTypeRegistry>().clone();
    let mut preview = world.resource::<ViewportSettings>().preview_environment;
    let mut reset = false;
    let changed = egui::CollapsingHeader::new(RichText::new("Environment").strong())
        .default_open(true)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.checkbox(&mut preview, "Preview in Scene view").on_hover_text("Render the scene view with this environment (fog, exposure, bloom…). Game cameras always use it.");
                if ui.small_button("Reset").clicked() {
                    reset = true;
                }
            });
            let registry = registry_arc.read();
            let cx = ReflectCx::new(&registry, &[], &[]);
            edit_default(ui, &mut edited, &cx, egui::Id::new("scene_environment"))
        })
        .body_returned
        .unwrap_or(false);
    if preview != world.resource::<ViewportSettings>().preview_environment {
        world.resource_mut::<ViewportSettings>().preview_environment = preview;
    }
    if reset {
        let _ = history::execute(
            world,
            SetResource {
                before: before.clone(),
                after: SceneEnvironment::default(),
                label: "Reset environment".into(),
            },
        );
    } else if changed && edited != before {
        let _ = history::execute_gesture(
            world,
            SetResource {
                before,
                after: edited,
                label: "Edit environment".into(),
            },
        );
    }
}

/// Mark the editor camera as an environment target while previewing.
fn sync_environment_preview(
    mut commands: Commands,
    settings: Res<ViewportSettings>,
    cams: Query<(Entity, Has<EnvironmentTarget>), With<EditorCamera>>,
) {
    for (e, has) in &cams {
        if settings.preview_environment && !has {
            commands.entity(e).insert(EnvironmentTarget);
        } else if !settings.preview_environment && has {
            commands.entity(e).remove::<EnvironmentTarget>();
        }
    }
}

/// Reach of the selected lights.
fn draw_light_gizmos(
    mut gizmos: Gizmos,
    selection: Res<Selection>,
    lights: Query<(&EditorId, &GlobalTransform, &LightKind)>,
    editor_cam: Query<&Camera, With<EditorCamera>>,
) {
    if !editor_cam.single().map(|c| c.is_active).unwrap_or(false) {
        return;
    }
    for (id, gt, light) in &lights {
        if !selection.contains(*id) {
            continue;
        }
        let base = light.color().to_srgba();
        let color = Color::srgba(
            base.red.max(0.4),
            base.green.max(0.4),
            base.blue.max(0.2),
            0.8,
        );
        let dim = color.with_alpha(0.35);
        let (_, rotation, pos) = gt.to_scale_rotation_translation();
        match *light {
            LightKind::Point { range, radius, .. } => {
                gizmos.sphere(Isometry3d::from_translation(pos), range, dim);
                if radius > 0.0 {
                    gizmos.sphere(Isometry3d::from_translation(pos), radius, color);
                }
            }
            LightKind::Spot {
                range,
                outer_angle,
                inner_angle,
                ..
            } => {
                let inner = if inner_angle <= 0.0 {
                    outer_angle * 0.8
                } else {
                    inner_angle.min(outer_angle)
                };
                for (angle, c) in [(outer_angle, color), (inner, dim)] {
                    let r = range * angle.tan().min(50.0);
                    let center = pos + rotation * Vec3::NEG_Z * range;
                    gizmos.circle(Isometry3d::new(center, rotation), r, c);
                    for k in 0..4 {
                        let a = k as f32 * std::f32::consts::FRAC_PI_2;
                        let rim = center + rotation * Vec3::new(a.cos() * r, a.sin() * r, 0.0);
                        gizmos.line(pos, rim, c);
                    }
                }
            }
            LightKind::Area {
                width,
                height,
                range,
                ..
            } => {
                // The emitting rectangle, its facing, and the reach.
                gizmos.rect(
                    Isometry3d::new(pos, rotation),
                    Vec2::new(width, height),
                    color,
                );
                let dir = rotation * Vec3::NEG_Z;
                gizmos.arrow(pos, pos + dir * (0.5 + width.max(height) * 0.5), color);
                let center = pos + dir * range;
                gizmos.rect(
                    Isometry3d::new(center, rotation),
                    Vec2::new(width, height) + Vec2::splat(range * 0.6),
                    dim,
                );
            }
            LightKind::Directional { .. } => {
                let dir = rotation * Vec3::NEG_Z;
                for k in 0..4 {
                    let a = k as f32 * std::f32::consts::FRAC_PI_2;
                    let o = pos + rotation * Vec3::new(a.cos() * 0.6, a.sin() * 0.6, 0.0);
                    gizmos.arrow(o, o + dir * 2.0, color);
                }
            }
        }
    }
}

/// Orthographic editor views look from far away (the camera stands back so
/// nothing is clipped); distance fog would wash them out completely.
fn no_fog_in_ortho_views(
    mut commands: Commands,
    env: Res<SceneEnvironment>,
    cams: Query<(Entity, &EditorCamera, Has<bevy::pbr::DistanceFog>), With<EnvironmentTarget>>,
) {
    for (e, cam, has_fog) in &cams {
        match (&env.fog, cam.ortho, has_fog) {
            (_, true, true) => {
                commands.entity(e).remove::<bevy::pbr::DistanceFog>();
            }
            // Back to perspective: the fog returns.
            (Some(f), false, false) => {
                commands
                    .entity(e)
                    .insert(becy_runtime::environment::fog_component(f));
            }
            _ => {}
        }
    }
}
