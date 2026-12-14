//! Navigation and AI tools: baking, the walkable-surface overlay, path /
//! agent / AI debug drawing, state labels and presets.
//!
//! * **Bake** in the Nav Mesh Surface header bakes now (stats in the console).
//!   With *Show nav mesh* on, surfaces without data bake automatically, and
//!   edits to a surface re-bake it.
//! * **Overlay**: walkable cells as a translucent mesh, one colour per
//!   connected region (islands stand out), only in the scene view.
//! * **Gizmos**: bake bounds of selected surfaces; agent radius and current
//!   path; AI detection radius, field of view, lose radius and the line to
//!   its target; patrol routes.
//! * **Labels**: each AI's mode and decision ("chasing (3.2 m)") above it.
//! * **Create ▸ Navigation**: Nav Mesh Surface, Agent, Enemy AI (with a
//!   three-waypoint patrol route), Waypoint.

use crate::camera_preview::EDITOR_GIZMO_LAYER;
use crate::runtime_session::EditorOwned;
use crate::state::*;
use becy_runtime::navigation::{NavMesh, bake_all};
use becy_runtime::prelude::*;
use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::{NoFrustumCulling, RenderLayers};
use bevy::light::NotShadowCaster;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use bevy_egui::egui;
use std::sync::Arc;

/// What the navigation debug view draws.
#[derive(Resource, Clone, Debug, PartialEq)]
pub struct NavDebugView {
    pub nav_mesh: bool,
    pub paths: bool,
    pub ai: bool,
}

impl Default for NavDebugView {
    fn default() -> Self {
        Self {
            nav_mesh: true,
            paths: true,
            ai: true,
        }
    }
}

/// The overlay mesh entity per surface.
#[derive(Component)]
pub struct NavOverlay(pub Entity);

/// On an overlay: the surface it shows (removed with it).
#[derive(Component)]
pub struct OverlayFor(pub Entity);

pub struct NavEditPlugin;

impl Plugin for NavEditPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            Update,
            (draw_nav_gizmos.after(update_overlays), draw_nav_extras),
        );
    }
}

pub(crate) fn register_core(app: &mut App) {
    app.init_resource::<NavDebugView>()
        .add_systems(Update, (auto_bake, update_overlays).chain());
    app.init_resource::<crate::create::CreateRegistry>();
    let mut reg = app
        .world_mut()
        .resource_mut::<crate::create::CreateRegistry>();
    reg.add(
        "Navigation/Nav Mesh Surface",
        "Bakes the walkable area of the level (box around the object)",
        Arc::new(|w, p| {
            let e = crate::create::empty_object(w, "Nav Mesh", p);
            w.entity_mut(e).insert(NavMeshSurface::default());
            e
        }),
    );
    reg.add(
        "Navigation/Agent",
        "A capsule that walks to destinations set by game code",
        Arc::new(|w, p| {
            let e = crate::ops::spawn_preset_raw(w, crate::ops::Preset::Capsule, p);
            w.entity_mut(e).insert((
                Name::new("Agent"),
                NavAgent {
                    base_offset: 1.0,
                    ..default()
                },
                Transform::from_xyz(0.0, 1.0, 0.0),
            ));
            e
        }),
    );
    reg.add(
        "Navigation/Waypoint",
        "A point for patrol routes",
        Arc::new(|w, p| crate::create::empty_object(w, "Waypoint", p)),
    );
    reg.add(
        "Navigation/Nav Area",
        "A box that makes walking more expensive (or forbidden) when baking",
        Arc::new(|w, p| {
            let e = crate::create::empty_object(w, "Nav Area", p);
            w.entity_mut(e)
                .insert(becy_runtime::navigation::NavArea::default());
            e
        }),
    );
    reg.add(
        "Navigation/Nav Link",
        "An off-mesh connection (jump, ladder): agents can travel from here to its end",
        Arc::new(|w, p| {
            let e = crate::create::empty_object(w, "Nav Link", p);
            w.entity_mut(e)
                .insert(becy_runtime::navigation::NavLink::default());
            e
        }),
    );
    reg.add(
        "Navigation/Nav Obstacle",
        "Blocks the nav mesh at runtime (moving crates, doors) without re-baking",
        Arc::new(|w, p| {
            let e = crate::ops::spawn_preset_raw(w, crate::ops::Preset::Cube, p);
            w.entity_mut(e).insert((
                Name::new("Nav Obstacle"),
                becy_runtime::navigation::NavObstacle::default(),
                becy_runtime::navigation::NavIgnore,
            ));
            e
        }),
    );
    reg.add(
        "Navigation/Enemy AI",
        "An agent that patrols three waypoints and chases objects tagged \"player\"",
        Arc::new(|w, p| {
            let e = crate::ops::spawn_preset_raw(w, crate::ops::Preset::Capsule, p);
            w.entity_mut(e)
                .insert((Name::new("Enemy AI"), Transform::from_xyz(0.0, 1.0, 0.0)));
            let mut route = PatrolRoute {
                wait: 1.0,
                ..default()
            };
            for (i, at) in [
                Vec3::new(-4.0, 0.0, -4.0),
                Vec3::new(4.0, 0.0, -4.0),
                Vec3::new(0.0, 0.0, 4.0),
            ]
            .into_iter()
            .enumerate()
            {
                let wp = crate::create::empty_object(w, &format!("Waypoint {}", i + 1), None);
                w.entity_mut(wp).insert(Transform::from_translation(at));
                route
                    .waypoints
                    .push(ObjectRef::to(*w.get::<EditorId>(wp).unwrap()));
            }
            w.entity_mut(e).insert((
                NavAgent {
                    base_offset: 1.0,
                    ..default()
                },
                AiController::default(),
                route,
            ));
            e
        }),
    );
}

/// Bake now (Nav Mesh Surface header button).
pub fn bake_now(world: &mut World) {
    let stats = bake_all(world);
    let log = world.resource::<ConsoleLog>().clone();
    if stats.is_empty() {
        log.warn("Nothing to bake: add a Nav Mesh Surface (Create › Navigation)");
    }
    for (e, (cells, tris, ms)) in stats {
        let name = world
            .get::<Name>(e)
            .map(|n| n.as_str().to_string())
            .unwrap_or_default();
        log.info(format!(
            "Baked '{name}': {cells} walkable cells from {tris} triangles in {ms:.1} ms"
        ));
    }
}

/// Keep the overlay current: bake surfaces that changed or have no data.
fn auto_bake(world: &mut World) {
    if !world.resource::<NavDebugView>().nav_mesh || !crate::ops::is_editing(world) {
        return;
    }
    let mut stale = false;
    let mut q = world.query_filtered::<(Ref<NavMeshSurface>, Has<NavMesh>), ()>();
    for (s, has) in q.iter(world) {
        if !has || s.is_changed() {
            stale = true;
        }
    }
    // Wait until meshes exist (a fresh scene resolves them in PostUpdate).
    if stale
        && world.contains_resource::<Assets<Mesh>>()
        && world.query::<&Mesh3d>().iter(world).next().is_some()
    {
        bake_all(world);
    }
}

fn region_color(r: u32) -> [f32; 4] {
    let hue = (r as f32 * 0.137).fract() * 360.0;
    let c = Color::hsla(hue, 0.6, 0.55, 0.45).to_linear();
    [c.red, c.green, c.blue, c.alpha]
}

/// The translucent walkable-cell mesh of a baked surface.
pub fn overlay_mesh(m: &NavMesh) -> Mesh {
    let mut pos = Vec::new();
    let mut col = Vec::new();
    let mut idx: Vec<u32> = Vec::new();
    let inset = m.cell * 0.04;
    for z in 0..m.rows() {
        for x in 0..m.width {
            let Some(h) = m.height((x, z)) else { continue };
            let pz = z % m.depth.max(1);
            let (x0, z0) = (
                m.origin.x + x as f32 * m.cell + inset,
                m.origin.y + pz as f32 * m.cell + inset,
            );
            let (x1, z1) = (x0 + m.cell - 2.0 * inset, z0 + m.cell - 2.0 * inset);
            let y = h + 0.03;
            let b = pos.len() as u32;
            pos.extend_from_slice(&[[x0, y, z0], [x1, y, z0], [x1, y, z1], [x0, y, z1]]);
            let c = region_color(m.regions[m.index((x, z))]);
            col.extend_from_slice(&[c, c, c, c]);
            idx.extend_from_slice(&[b, b + 2, b + 1, b, b + 3, b + 2]);
        }
    }
    let n = pos.len();
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, pos);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.0, 1.0, 0.0]; n]);
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, col);
    mesh.insert_indices(Indices::U32(idx));
    mesh
}

fn update_overlays(
    mut commands: Commands,
    view: Res<NavDebugView>,
    surfaces: Query<(Entity, Ref<NavMesh>, Option<&NavOverlay>)>,
    orphans: Query<(Entity, &OverlayFor)>,
    mut overlays: Query<(&Mesh3d, &mut Visibility)>,
    meshes: Option<ResMut<Assets<Mesh>>>,
    materials: Option<ResMut<Assets<StandardMaterial>>>,
) {
    // Windowless/minimal apps may have no mesh assets: nothing to draw.
    let (Some(mut meshes), Some(mut materials)) = (meshes, materials) else {
        return;
    };
    // Overlays of deleted surfaces (or of the pre-Play scene) go away.
    for (o, OverlayFor(s)) in &orphans {
        if !surfaces.contains(*s) {
            commands.entity(o).despawn();
        }
    }
    for (e, nav, overlay) in &surfaces {
        match overlay.and_then(|o| overlays.get_mut(o.0).ok()) {
            Some((m, mut vis)) => {
                let want = if view.nav_mesh {
                    Visibility::Visible
                } else {
                    Visibility::Hidden
                };
                if *vis != want {
                    *vis = want;
                }
                if nav.is_changed() {
                    if let Some(mut mesh) = meshes.get_mut(&m.0) {
                        *mesh = overlay_mesh(&nav);
                    }
                }
            }
            None => {
                let o = commands
                    .spawn((
                        Name::new("Nav mesh overlay"),
                        EditorOwned,
                        OverlayFor(e),
                        Mesh3d(meshes.add(overlay_mesh(&nav))),
                        MeshMaterial3d(materials.add(StandardMaterial {
                            base_color: Color::WHITE,
                            unlit: true,
                            alpha_mode: AlphaMode::Blend,
                            double_sided: true,
                            cull_mode: None,
                            ..default()
                        })),
                        Transform::default(),
                        if view.nav_mesh {
                            Visibility::Visible
                        } else {
                            Visibility::Hidden
                        },
                        RenderLayers::layer(EDITOR_GIZMO_LAYER),
                        NoFrustumCulling,
                        NotShadowCaster,
                    ))
                    .id();
                commands.entity(e).insert(NavOverlay(o));
            }
        }
    }
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn draw_nav_gizmos(
    mut gizmos: Gizmos,
    view: Res<NavDebugView>,
    selection: Res<Selection>,
    surfaces: Query<(&EditorId, &GlobalTransform, &NavMeshSurface)>,
    agents: Query<(
        &EditorId,
        &GlobalTransform,
        &NavAgent,
        Option<&NavAgentState>,
        Option<&AiController>,
        Option<&AiState>,
        Option<&PatrolRoute>,
    )>,
    transforms: Query<&GlobalTransform>,
    index: Res<EntityIndex>,
    cams: Query<&Camera, With<crate::viewport::EditorCamera>>,
) {
    if !cams.iter().next().is_some_and(|c| c.is_active) {
        return;
    }
    for (id, gt, s) in &surfaces {
        if selection.contains(*id) {
            gizmos.cube(
                Transform::from_translation(gt.translation()).with_scale(s.size),
                Color::srgba(0.4, 1.0, 0.6, 0.6),
            );
        }
    }
    let flat = Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
    for (id, gt, agent, nav, ai, ai_st, route) in &agents {
        let selected = selection.contains(*id);
        let feet = gt.translation() - Vec3::Y * agent.base_offset + Vec3::Y * 0.05;
        if view.paths {
            gizmos.circle(Isometry3d::new(feet, flat), 0.4, Color::srgb(0.3, 0.8, 1.0));
            if let Some(nav) = nav {
                let mut prev = feet;
                for p in &nav.path {
                    let q = *p + Vec3::Y * 0.05;
                    gizmos.line(prev, q, Color::srgb(1.0, 0.85, 0.2));
                    gizmos.sphere(
                        Isometry3d::from_translation(q),
                        0.06,
                        Color::srgb(1.0, 0.85, 0.2),
                    );
                    prev = q;
                }
            }
        }
        if let (Some(route), true) = (route, view.paths || selected) {
            let pts: Vec<Vec3> = route
                .waypoints
                .iter()
                .filter_map(|w| w.resolve(&index))
                .filter_map(|w| transforms.get(w).ok())
                .map(|g| g.translation() + Vec3::Y * 0.1)
                .collect();
            for (i, p) in pts.iter().enumerate() {
                gizmos.sphere(
                    Isometry3d::from_translation(*p),
                    0.15,
                    Color::srgb(0.9, 0.5, 1.0),
                );
                if i + 1 < pts.len() || (!route.ping_pong && pts.len() > 2) {
                    gizmos.line(
                        *p,
                        pts[(i + 1) % pts.len()],
                        Color::srgba(0.9, 0.5, 1.0, 0.7),
                    );
                }
            }
        }
        if let (Some(ai), true) = (ai, view.ai || selected) {
            let fwd = Vec3::new(gt.forward().x, 0.0, gt.forward().z).normalize_or(Vec3::NEG_Z);
            let chasing = ai_st.is_some_and(|s| matches!(s.mode, AiMode::Chase | AiMode::Attack));
            let c = if chasing {
                Color::srgb(1.0, 0.35, 0.3)
            } else {
                Color::srgb(1.0, 0.8, 0.3)
            };
            gizmos.circle(
                Isometry3d::new(feet, flat),
                ai.detection_radius,
                c.with_alpha(0.5),
            );
            gizmos.circle(
                Isometry3d::new(feet, flat),
                ai.lose_radius,
                c.with_alpha(0.15),
            );
            gizmos.circle(
                Isometry3d::new(feet, flat),
                ai.attack_range,
                Color::srgba(1.0, 0.2, 0.2, 0.6),
            );
            if ai.field_of_view < 360.0 {
                let half = (ai.field_of_view * 0.5).to_radians();
                for a in [-half, half] {
                    gizmos.line(
                        feet,
                        feet + Quat::from_rotation_y(a) * fwd * ai.detection_radius,
                        c,
                    );
                }
            }
            if let Some(t) = ai_st
                .and_then(|s| s.target)
                .and_then(|t| transforms.get(t).ok())
            {
                gizmos.line(
                    gt.translation(),
                    t.translation(),
                    Color::srgb(1.0, 0.2, 0.2),
                );
            }
        }
    }
}

/// AI state labels above agents, clipped to the viewport and drawn under
/// the viewport toolbars (so they never cover the header or the menus).
pub fn overlay(world: &mut World, ctx: &egui::Context, viewport: egui::Rect) {
    if !world.resource::<NavDebugView>().ai {
        return;
    }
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
    let items: Vec<(Vec3, String)> = world
        .query::<(
            &GlobalTransform,
            &AiController,
            Option<&AiState>,
            Option<&Name>,
        )>()
        .iter(world)
        .map(|(g, _, s, n)| {
            let name = n.map(|n| n.as_str().to_string()).unwrap_or_default();
            let text = match s {
                Some(s) if !s.decision.is_empty() => {
                    format!("{name}: {:?} · {}", s.mode, s.decision)
                }
                _ => format!("{name}: AI (starts in Play)"),
            };
            (g.translation() + Vec3::Y * 1.3, text)
        })
        .collect();
    let sf = crate::design::surfaces(&ctx.global_style().visuals);
    let painter = ctx
        .layer_painter(egui::LayerId::background())
        .with_clip_rect(viewport);
    let font = egui::FontId::proportional(crate::design::font::CAPTION + 0.5);
    for (pos, text) in items {
        let Ok(p) = camera.world_to_viewport(&cam_gt, pos) else {
            continue;
        };
        let p = egui::pos2(p.x, p.y);
        if !viewport.contains(p) {
            continue;
        }
        let g = painter.layout_no_wrap(text, font.clone(), sf.text_strong);
        let r = egui::Rect::from_center_size(
            p - egui::vec2(0.0, g.size().y / 2.0 + 4.0),
            g.size() + egui::vec2(12.0, 5.0),
        );
        painter.rect(
            r,
            crate::design::radius::SM,
            sf.chrome.gamma_multiply(0.9),
            egui::Stroke::new(1.0, sf.border_strong),
            egui::StrokeKind::Inside,
        );
        painter.galley(r.min + egui::vec2(6.0, 2.5), g, sf.text_strong);
    }
}

/// The Navigation section of the viewport's view menu.
pub fn debug_menu(ui: &mut egui::Ui, view: &mut NavDebugView) {
    ui.menu_button("Navigation", |ui| {
        ui.checkbox(&mut view.nav_mesh, "Show nav mesh")
            .on_hover_text("Walkable area (colour = connected region); bakes automatically");
        ui.checkbox(&mut view.paths, "Show paths & routes");
        ui.checkbox(&mut view.ai, "Show AI senses & state");
    });
}

/// Areas (box, tinted by cost), links (arcs with arrows), obstacles (box).
fn draw_nav_extras(
    mut gizmos: Gizmos,
    view: Res<NavDebugView>,
    areas: Query<(&GlobalTransform, &becy_runtime::navigation::NavArea)>,
    links: Query<(&GlobalTransform, &becy_runtime::navigation::NavLink)>,
    obstacles: Query<(&GlobalTransform, &becy_runtime::navigation::NavObstacle)>,
    editor_cam: Query<&Camera, With<crate::viewport::EditorCamera>>,
) {
    if !view.nav_mesh || !editor_cam.single().map(|c| c.is_active).unwrap_or(false) {
        return;
    }
    for (gt, a) in &areas {
        let (_, rot, pos) = gt.to_scale_rotation_translation();
        let color = if a.blocked {
            Color::srgba(1.0, 0.2, 0.2, 0.8)
        } else if a.cost > 1.0 {
            Color::srgba(1.0, 0.7, 0.2, 0.8)
        } else {
            Color::srgba(0.3, 0.9, 0.4, 0.8)
        };
        gizmos.cube(
            Transform::from_translation(pos)
                .with_rotation(rot)
                .with_scale(a.size * gt.compute_transform().scale),
            color,
        );
    }
    for (gt, l) in &links {
        let a = gt.translation();
        let b = gt.transform_point(l.end);
        let mid = (a + b) * 0.5 + Vec3::Y * (a.distance(b) * 0.25 + 0.3);
        let pts: Vec<Vec3> = (0..=16)
            .map(|i| i as f32 / 16.0)
            .map(|t| a.lerp(mid, t).lerp(mid.lerp(b, t), t))
            .collect();
        gizmos.linestrip(pts.clone(), Color::srgb(0.4, 0.8, 1.0));
        gizmos.arrow(pts[14], b, Color::srgb(0.4, 0.8, 1.0));
        if l.bidirectional {
            gizmos.arrow(pts[2], a, Color::srgb(0.4, 0.8, 1.0));
        }
        gizmos.sphere(
            Isometry3d::from_translation(a),
            0.15,
            Color::srgb(0.4, 0.8, 1.0),
        );
        gizmos.sphere(
            Isometry3d::from_translation(b),
            0.15,
            Color::srgb(0.4, 0.8, 1.0),
        );
    }
    for (gt, o) in &obstacles {
        let (_, rot, pos) = gt.to_scale_rotation_translation();
        gizmos.cube(
            Transform::from_translation(pos)
                .with_rotation(rot)
                .with_scale(o.half_extents * 2.0),
            Color::srgba(1.0, 0.3, 0.3, 0.9),
        );
    }
}
