//! Particle tools: live preview of selected systems in Edit mode, a restart
//! button, particle counts, emit-shape gizmos and effect presets.
//!
//! * **Preview**: like Unity's scene view, a selected Particle System
//!   simulates on real time while editing (nothing else moves). Deselecting
//!   clears it. Every edit restarts it, so tuning gives instant feedback.
//! * **↺** in the component header restarts the system.
//! * **Gizmos**: the emit shape (cone, sphere, box, circle) of selected systems,
//!   and the live particle count next to them.
//! * **Create ▸ Effects**: Fire, Smoke, Sparks, Explosion, Magic Trail, Rain.

use crate::state::*;
use becy_runtime::prelude::*;
use becy_runtime::vfx::{EmitShape, ParticleState, PreviewParticles, Range};
use bevy::prelude::*;
use bevy_egui::egui;
use std::sync::Arc;

pub struct VfxEditPlugin;

impl Plugin for VfxEditPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, draw_shape_gizmos);
    }
}

pub(crate) fn register_core(app: &mut App) {
    app.add_systems(Update, preview_selected);
    app.init_resource::<crate::ui::custom::InspectorRegistry>();
    {
        let mut inspectors = app
            .world_mut()
            .resource_mut::<crate::ui::custom::InspectorRegistry>();
        inspectors.register::<Vec<becy_runtime::vfx::ColorKey>>(|ui, keys, _cx, id| {
            gradient_editor(ui, keys, id)
        });
        inspectors.register::<Vec<becy_runtime::vfx::SizeKey>>(|ui, keys, _cx, id| {
            size_curve_editor(ui, keys, id)
        });
    }
    app.init_resource::<crate::create::CreateRegistry>();
    let mut reg = app
        .world_mut()
        .resource_mut::<crate::create::CreateRegistry>();
    for (name, tip, make) in PRESETS {
        reg.add(
            &format!("Effects/{name}"),
            tip,
            Arc::new(move |w, p| {
                let e = crate::create::empty_object(w, name, p);
                w.entity_mut(e)
                    .insert((make(), Transform::from_xyz(0.0, 0.5, 0.0)));
                e
            }),
        );
    }
}

/// Effect presets (also a reference for tuning).
pub const PRESETS: [(&str, &str, fn() -> ParticleEmitter); 6] = [
    ("Fire", "Rising flames", fire),
    ("Smoke", "Slow, growing puffs that drift and fade", smoke),
    ("Sparks", "Fast streaks that fall with gravity", sparks),
    (
        "Explosion",
        "One burst outwards, then nothing (not looping)",
        explosion,
    ),
    (
        "Magic Trail",
        "Glowing particles leaving ribbons",
        magic_trail,
    ),
    ("Rain", "Streaks falling in a box", rain),
];

fn key(t: f32, c: Color) -> ColorKey {
    ColorKey { t, color: c }
}

fn size(t: f32, s: f32) -> SizeKey {
    SizeKey { t, size: s }
}

pub fn fire() -> ParticleEmitter {
    ParticleEmitter {
        rate: 60.0,
        shape: EmitShape::Cone {
            angle_degrees: 12.0,
            radius: 0.25,
        },
        lifetime: Range::new(0.6, 1.1),
        speed: Range::new(1.2, 2.0),
        size: Range::new(0.35, 0.6),
        spin: Range::new(-90.0, 90.0),
        gravity: -0.15,
        color_over_life: vec![
            key(0.0, Color::srgba(1.0, 0.9, 0.5, 0.9)),
            key(0.4, Color::srgba(1.0, 0.45, 0.1, 0.8)),
            key(1.0, Color::srgba(0.6, 0.1, 0.05, 0.0)),
        ],
        size_over_life: vec![size(0.0, 0.6), size(0.3, 1.0), size(1.0, 0.2)],
        // Alpha blending stays visible over bright scenes (additive would wash out to white).
        blend: ParticleBlend::Alpha,
        ..default()
    }
}

pub fn smoke() -> ParticleEmitter {
    ParticleEmitter {
        rate: 12.0,
        shape: EmitShape::Cone {
            angle_degrees: 15.0,
            radius: 0.3,
        },
        lifetime: Range::new(3.0, 4.5),
        speed: Range::new(0.5, 0.9),
        size: Range::new(0.5, 0.8),
        spin: Range::new(-30.0, 30.0),
        velocity: Vec3::new(0.3, 0.0, 0.0),
        drag: 0.2,
        color: Color::srgb(0.55, 0.55, 0.58),
        color_over_life: vec![
            key(0.0, Color::WHITE.with_alpha(0.0)),
            key(0.15, Color::WHITE.with_alpha(0.6)),
            key(1.0, Color::WHITE.with_alpha(0.0)),
        ],
        size_over_life: vec![size(0.0, 0.6), size(1.0, 2.5)],
        ..default()
    }
}

pub fn sparks() -> ParticleEmitter {
    ParticleEmitter {
        rate: 0.0,
        duration: 1.0,
        bursts: vec![Burst {
            time: 0.0,
            count: 40,
        }],
        shape: EmitShape::Sphere { radius: 0.05 },
        lifetime: Range::new(0.5, 1.0),
        speed: Range::new(3.0, 7.0),
        size: Range::new(0.04, 0.07),
        rotation: Range::fixed(0.0),
        gravity: 1.0,
        color_over_life: vec![
            key(0.0, Color::srgb(1.0, 0.95, 0.6)),
            key(1.0, Color::srgba(1.0, 0.4, 0.1, 0.0)),
        ],
        render: ParticleRender::Stretched { length_scale: 0.05 },
        blend: ParticleBlend::Additive,
        ..default()
    }
}

pub fn explosion() -> ParticleEmitter {
    ParticleEmitter {
        looping: false,
        duration: 2.0,
        rate: 0.0,
        bursts: vec![Burst {
            time: 0.0,
            count: 120,
        }],
        shape: EmitShape::Sphere { radius: 0.3 },
        lifetime: Range::new(0.6, 1.4),
        speed: Range::new(2.0, 6.0),
        size: Range::new(0.3, 0.7),
        drag: 2.0,
        color_over_life: vec![
            key(0.0, Color::srgb(1.0, 0.9, 0.6)),
            key(0.3, Color::srgb(1.0, 0.4, 0.1)),
            key(1.0, Color::srgba(0.2, 0.2, 0.2, 0.0)),
        ],
        size_over_life: vec![size(0.0, 0.5), size(1.0, 1.5)],
        blend: ParticleBlend::Additive,
        ..default()
    }
}

pub fn magic_trail() -> ParticleEmitter {
    ParticleEmitter {
        rate: 8.0,
        shape: EmitShape::Sphere { radius: 0.2 },
        lifetime: Range::new(1.5, 2.5),
        speed: Range::new(1.0, 2.0),
        size: Range::new(0.06, 0.1),
        gravity: -0.05,
        color: Color::srgb(0.5, 0.8, 1.0),
        color_over_life: vec![
            key(0.0, Color::WHITE),
            key(1.0, Color::WHITE.with_alpha(0.0)),
        ],
        render: ParticleRender::Trail {
            length_seconds: 0.5,
        },
        blend: ParticleBlend::Additive,
        ..default()
    }
}

pub fn rain() -> ParticleEmitter {
    ParticleEmitter {
        rate: 300.0,
        max_particles: 3000,
        shape: EmitShape::Box {
            size: Vec3::new(10.0, 0.1, 10.0),
        },
        lifetime: Range::fixed(1.2),
        speed: Range::fixed(0.0),
        size: Range::fixed(0.02),
        rotation: Range::fixed(0.0),
        velocity: Vec3::new(0.0, -8.0, 0.0),
        color: Color::srgba(0.7, 0.8, 1.0, 0.5),
        color_over_life: vec![key(0.0, Color::WHITE)],
        render: ParticleRender::Stretched { length_scale: 0.04 },
        ..default()
    }
}

// ================================================================ preview

/// Selected systems simulate while editing; deselected ones are cleared.
fn preview_selected(
    mut commands: Commands,
    selection: Res<Selection>,
    emitters: Query<(Entity, &EditorId, &ParticleEmitter, Has<PreviewParticles>)>,
    state: Res<State<PlayState>>,
) {
    let editing = *state.get() == PlayState::Edit;
    for (e, id, em, previewing) in &emitters {
        let want = editing && selection.contains(*id);
        if want && !previewing {
            commands
                .entity(e)
                .insert((PreviewParticles, ParticleState::new(em.seed)));
        } else if !want && previewing {
            commands.entity(e).remove::<PreviewParticles>();
            if editing {
                commands.entity(e).insert(ParticleState::new(em.seed));
            }
        }
    }
}

/// Restart a system (↺ in the component header).
pub fn restart(world: &mut World, e: Entity) {
    becy_runtime::vfx::restart(world, e);
}

/// Live particle counts next to selected systems (scene view).
pub fn overlay(world: &mut World, ctx: &egui::Context) {
    let Some((camera, cam_gt)) = world
        .query_filtered::<(&Camera, &GlobalTransform), With<crate::viewport::EditorCamera>>()
        .iter(world)
        .next()
        .map(|(c, g)| (c.clone(), *g))
    else {
        return;
    };
    if !camera.is_active {
        return;
    }
    let items: Vec<(Vec3, String, bool)> = selected_entities(world)
        .into_iter()
        .filter_map(|e| {
            let st = world.get::<ParticleState>(e)?;
            let em = world.get::<becy_runtime::vfx::ParticleEmitter>(e)?;
            // GPU systems live in the shader: show the steady-state estimate.
            let label = if em.gpu {
                let alive = (em.rate * (em.lifetime.min + em.lifetime.max) * 0.5)
                    .min(em.max_particles as f32)
                    .min(em.rate * st.time);
                format!("≈{} particles (GPU)", alive.max(0.0) as usize)
            } else {
                format!("{} particles", st.alive())
            };
            Some((
                world.get::<GlobalTransform>(e)?.translation(),
                label,
                st.emitting,
            ))
        })
        .collect();
    for (i, (pos, n, emitting)) in items.into_iter().enumerate() {
        let Ok(p) = camera.world_to_viewport(&cam_gt, pos) else {
            continue;
        };
        // world_to_viewport gives window coordinates here (as the tool overlay uses).
        let at = egui::pos2(p.x + 14.0, p.y - 8.0);
        egui::Area::new(egui::Id::new(("particle_count", i)))
            .order(egui::Order::Foreground)
            .interactable(false)
            .fixed_pos(at)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style())
                    .inner_margin(egui::Margin::symmetric(5, 2))
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(format!(
                                    "{n}{}",
                                    if emitting { "" } else { " · done" }
                                ))
                                .small(),
                            )
                            .extend(),
                        );
                    });
            });
    }
}

fn draw_shape_gizmos(
    mut gizmos: Gizmos,
    selection: Res<Selection>,
    emitters: Query<(&EditorId, &GlobalTransform, &ParticleEmitter)>,
    cams: Query<&Camera, With<crate::viewport::EditorCamera>>,
) {
    if !cams.iter().next().is_some_and(|c| c.is_active) {
        return;
    }
    let color = Color::srgb(0.6, 0.9, 1.0);
    for (id, gt, em) in &emitters {
        if !selection.contains(*id) {
            continue;
        }
        let (_, rot, pos) = gt.to_scale_rotation_translation();
        match em.shape {
            EmitShape::Point => {
                gizmos.sphere(Isometry3d::from_translation(pos), 0.05, color);
            }
            EmitShape::Sphere { radius } => {
                gizmos.sphere(Isometry3d::new(pos, rot), radius.max(0.02), color);
            }
            EmitShape::Circle { radius } => {
                gizmos.circle(
                    Isometry3d::new(
                        pos,
                        rot * Quat::from_rotation_x(std::f32::consts::FRAC_PI_2),
                    ),
                    radius.max(0.02),
                    color,
                );
            }
            EmitShape::Box { size } => {
                gizmos.cube(
                    Transform::from_translation(pos)
                        .with_rotation(rot)
                        .with_scale(size.max(Vec3::splat(0.01))),
                    color,
                );
            }
            EmitShape::Cone {
                angle_degrees,
                radius,
            } => {
                let flat = Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
                let h = 1.0;
                let top_r = radius + h * angle_degrees.to_radians().tan().min(20.0);
                gizmos.circle(Isometry3d::new(pos, rot * flat), radius.max(0.01), color);
                gizmos.circle(
                    Isometry3d::new(pos + rot * Vec3::Y * h, rot * flat),
                    top_r,
                    color.with_alpha(0.5),
                );
                for k in 0..4 {
                    let a = k as f32 * std::f32::consts::FRAC_PI_2;
                    let d = Vec3::new(a.cos(), 0.0, a.sin());
                    gizmos.line(
                        pos + rot * (d * radius),
                        pos + rot * (d * top_r + Vec3::Y * h),
                        color.with_alpha(0.6),
                    );
                }
            }
        }
    }
}

// ================================================================ gradient & curve editors

/// Colour over lifetime: a gradient bar with draggable keys. Click a key to
/// edit its colour, double-click the bar to add one, right-click a key to
/// remove it.
pub fn gradient_editor(
    ui: &mut egui::Ui,
    keys: &mut Vec<becy_runtime::vfx::ColorKey>,
    id: egui::Id,
) -> bool {
    use becy_runtime::vfx::{ColorKey, color_at};
    let mut changed = false;
    let sel_id = id.with("selected");
    let mut selected: Option<usize> = ui.data(|d| d.get_temp(sel_id));
    let width = ui.available_width().clamp(120.0, 320.0);
    let (rect, bar) = ui.allocate_exact_size(egui::vec2(width, 22.0), egui::Sense::click());
    let painter = ui.painter_at(rect.expand(8.0));
    // Checkerboard under the gradient (alpha).
    for i in 0..(width / 8.0) as i32 {
        for j in 0..3 {
            let c = if (i + j) % 2 == 0 {
                egui::Color32::from_gray(90)
            } else {
                egui::Color32::from_gray(60)
            };
            painter.rect_filled(
                egui::Rect::from_min_size(
                    rect.min + egui::vec2(i as f32 * 8.0, j as f32 * 8.0),
                    egui::vec2(8.0, 8.0),
                )
                .intersect(rect),
                0.0,
                c,
            );
        }
    }
    let steps = 48;
    for i in 0..steps {
        let t = (i as f32 + 0.5) / steps as f32;
        let c = color_at(keys, t);
        let col = egui::Color32::from_rgba_unmultiplied(
            (c.red.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0) as u8,
            (c.green.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0) as u8,
            (c.blue.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0) as u8,
            (c.alpha.clamp(0.0, 1.0) * 255.0) as u8,
        );
        let x0 = rect.left() + rect.width() * i as f32 / steps as f32;
        painter.rect_filled(
            egui::Rect::from_min_max(
                egui::pos2(x0, rect.top()),
                egui::pos2(x0 + rect.width() / steps as f32 + 0.5, rect.bottom()),
            ),
            0.0,
            col,
        );
    }
    if bar.double_clicked() {
        if let Some(p) = bar.interact_pointer_pos() {
            let t = ((p.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
            let c = color_at(keys, t);
            keys.push(ColorKey {
                t,
                color: Color::LinearRgba(c),
            });
            selected = Some(keys.len() - 1);
            changed = true;
        }
    }
    // Key markers.
    let (strip, _) = ui.allocate_exact_size(egui::vec2(width, 12.0), egui::Sense::hover());
    let mut remove = None;
    for (i, k) in keys.iter_mut().enumerate() {
        let x = rect.left() + k.t.clamp(0.0, 1.0) * rect.width();
        let r =
            egui::Rect::from_center_size(egui::pos2(x, strip.center().y), egui::vec2(10.0, 12.0));
        let resp = ui.interact(r, id.with(("key", i)), egui::Sense::click_and_drag());
        if resp.dragged() {
            k.t = (k.t + resp.drag_delta().x / rect.width()).clamp(0.0, 1.0);
            changed = true;
        }
        if resp.clicked() || resp.drag_started() {
            selected = Some(i);
        }
        if resp.secondary_clicked() {
            remove = Some(i);
        }
        let fill = if selected == Some(i) {
            crate::theme::accent()
        } else {
            ui.visuals().text_color()
        };
        painter.add(egui::Shape::convex_polygon(
            vec![
                egui::pos2(x, strip.top()),
                egui::pos2(x + 5.0, strip.bottom()),
                egui::pos2(x - 5.0, strip.bottom()),
            ],
            fill,
            egui::Stroke::new(1.0, egui::Color32::BLACK),
        ));
    }
    if let Some(i) = remove.filter(|_| keys.len() > 1) {
        keys.remove(i);
        selected = None;
        changed = true;
    }
    if let Some(k) = selected.and_then(|i| keys.get_mut(i)) {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(format!("key at {:.0} %", k.t * 100.0)).small());
            let s = k.color.to_srgba();
            let mut rgba = [s.red, s.green, s.blue, s.alpha];
            if ui.color_edit_button_rgba_unmultiplied(&mut rgba).changed() {
                k.color = Color::srgba(rgba[0], rgba[1], rgba[2], rgba[3]);
                changed = true;
            }
        });
    }
    ui.label(
        egui::RichText::new("double-click: add key · drag: move · right-click: remove")
            .small()
            .weak(),
    );
    ui.data_mut(|d| d.insert_temp(sel_id, selected));
    changed
}

/// Size over lifetime: a curve with draggable points (time → multiplier).
/// Double-click to add a point, right-click a point to remove it.
pub fn size_curve_editor(
    ui: &mut egui::Ui,
    keys: &mut Vec<becy_runtime::vfx::SizeKey>,
    id: egui::Id,
) -> bool {
    use becy_runtime::vfx::{SizeKey, size_at};
    let mut changed = false;
    let width = ui.available_width().clamp(120.0, 320.0);
    let (rect, area) = ui.allocate_exact_size(egui::vec2(width, 70.0), egui::Sense::click());
    let painter = ui.painter_at(rect.expand(6.0));
    painter.rect_filled(
        rect,
        crate::design::radius::CORNER as f32,
        ui.visuals().extreme_bg_color,
    );
    let top = keys.iter().map(|k| k.size).fold(1.0f32, f32::max) * 1.2;
    let to = |t: f32, v: f32| {
        egui::pos2(
            rect.left() + t * rect.width(),
            rect.bottom() - (v / top).clamp(0.0, 1.0) * rect.height(),
        )
    };
    let from = |p: egui::Pos2| {
        (
            ((p.x - rect.left()) / rect.width()).clamp(0.0, 1.0),
            ((rect.bottom() - p.y) / rect.height()).clamp(0.0, 1.0) * top,
        )
    };
    painter.line_segment(
        [to(0.0, 1.0), to(1.0, 1.0)],
        egui::Stroke::new(1.0, ui.visuals().faint_bg_color.gamma_multiply(2.0)),
    );
    let pts: Vec<egui::Pos2> = (0..=40)
        .map(|i| i as f32 / 40.0)
        .map(|t| to(t, size_at(keys, t)))
        .collect();
    painter.add(egui::Shape::line(
        pts,
        egui::Stroke::new(2.0, crate::theme::accent()),
    ));
    if area.double_clicked() {
        if let Some(p) = area.interact_pointer_pos() {
            let (t, v) = from(p);
            keys.push(SizeKey { t, size: v });
            changed = true;
        }
    }
    let mut remove = None;
    for (i, k) in keys.iter_mut().enumerate() {
        let p = to(k.t, k.size);
        let resp = ui.interact(
            egui::Rect::from_center_size(p, egui::vec2(12.0, 12.0)),
            id.with(("pt", i)),
            egui::Sense::click_and_drag(),
        );
        if resp.dragged() {
            if let Some(ptr) = resp.interact_pointer_pos() {
                (k.t, k.size) = from(ptr);
                changed = true;
            }
        }
        if resp.secondary_clicked() {
            remove = Some(i);
        }
        painter.circle_filled(
            p,
            if resp.hovered() { 5.0 } else { 4.0 },
            crate::theme::info(),
        );
    }
    if let Some(i) = remove.filter(|_| keys.len() > 1) {
        keys.remove(i);
        changed = true;
    }
    ui.label(
        egui::RichText::new(format!(
            "size × (top {top:.1}) · double-click: add · drag · right-click: remove"
        ))
        .small()
        .weak(),
    );
    changed
}
