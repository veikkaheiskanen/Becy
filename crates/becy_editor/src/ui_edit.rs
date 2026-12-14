//! UI authoring: create widgets, place them with anchor presets, select,
//! move and resize them in the viewport.
//!
//! * **Create ▸ UI**: Canvas, Panel, Text, Button, Image, Slider, Progress
//!   Bar, Text Input, Row, Column, Scroll View, and a HUD example. New
//!   elements go under the selected UI element, else the first canvas
//!   (created when needed).
//! * **Anchors**: the `Node` inspector starts with Unity-style anchor presets
//!   (3×3 + stretch). A preset makes the node absolutely positioned at that
//!   corner/edge/centre and keeps its offset and size.
//! * **Viewport**: the game UI is drawn over the scene view while editing.
//!   Clicking a visible UI element selects it (before 3D objects). The
//!   selected element is outlined; absolutely positioned ones can be dragged
//!   and resized with the corner handle, as undoable edits of `Node`.

use crate::create::CreateRegistry;
use crate::history::{self, SetComponent};
use crate::state::*;
use crate::ui::reflect_ui::{ReflectCx, edit_default};
use becy_runtime::prelude::*;
use becy_runtime::ui::{UiCameraCandidate, UiPart};
use bevy::prelude::*;
use bevy::ui::{ComputedNode, ComputedUiTargetCamera, UiGlobalTransform, UiScale, UiStack};
use bevy_egui::egui::{self, Color32, Ui};
use std::sync::Arc;

pub struct UiEditPlugin;

impl Plugin for UiEditPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, (editor_camera_shows_ui, ui_2d_view));
    }
}

/// Render layer with nothing on it: the 2D UI view hides the scene.
pub const UI_2D_LAYER: usize = 30;

/// The 2D UI view: the editor camera renders no scene (only the UI and the
/// editor's handles) on a plain background.
fn ui_2d_view(
    settings: Res<crate::viewport::ViewportSettings>,
    mut commands: Commands,
    mut cams: Query<
        (
            Entity,
            &mut Camera,
            Option<&bevy::camera::visibility::RenderLayers>,
        ),
        With<crate::viewport::EditorCamera>,
    >,
) {
    use bevy::camera::visibility::RenderLayers;
    let gizmo = crate::camera_preview::EDITOR_GIZMO_LAYER;
    for (e, mut cam, layers) in &mut cams {
        // The 2D UI view: nothing of the scene, not even its overlays (grid,
        // nav mesh, physics debug), only the UI (and egui's handles on top).
        let want = if settings.ui_2d {
            RenderLayers::layer(UI_2D_LAYER)
        } else {
            RenderLayers::from_layers(&[0, gizmo])
        };
        if layers != Some(&want) {
            commands.entity(e).insert(want);
        }
        let clear = if settings.ui_2d {
            ClearColorConfig::Custom(Color::srgb(0.16, 0.17, 0.19))
        } else {
            ClearColorConfig::Default
        };
        if format!("{:?}", cam.clear_color) != format!("{clear:?}") {
            cam.clear_color = clear;
        }
    }
}

/// Where a dragged element lands among its siblings: `others` are the
/// siblings' centres along the layout axis (in order, without the dragged
/// one); the result is the index in the final list.
pub fn drop_index(others: &[f32], cursor: f32) -> usize {
    others.iter().filter(|c| **c < cursor).count()
}

/// Rotation (radians, clockwise on screen) for a rotate handle dragged to
/// `cursor` around `center` (handle straight above = 0); `snap` = 15° steps.
pub fn handle_rotation(center: Vec2, cursor: Vec2, snap: bool) -> f32 {
    let d = cursor - center;
    let a = d.y.atan2(d.x) + std::f32::consts::FRAC_PI_2;
    let a = if snap {
        (a / 15f32.to_radians()).round() * 15f32.to_radians()
    } else {
        a
    };
    // Keep it in (-π, π].
    let tau = std::f32::consts::TAU;
    let mut a = a.rem_euclid(tau);
    if a > std::f32::consts::PI {
        a -= tau;
    }
    a
}

/// The scene camera shows the game UI while editing.
fn editor_camera_shows_ui(
    mut commands: Commands,
    cams: Query<
        Entity,
        (
            With<crate::viewport::EditorCamera>,
            Without<UiCameraCandidate>,
        ),
    >,
) {
    for e in &cams {
        commands.entity(e).insert(UiCameraCandidate);
    }
}

pub(crate) fn register_core(app: &mut App) {
    app.init_resource::<crate::ui::custom::InspectorRegistry>();
    app.world_mut()
        .resource_mut::<crate::ui::custom::InspectorRegistry>()
        .register::<Node>(node_inspector);
    app.init_resource::<CreateRegistry>();
    let mut reg = app.world_mut().resource_mut::<CreateRegistry>();
    let entries: [(&str, &str, fn(&mut World, Option<Entity>) -> Entity); 12] = [
        (
            "UI/Canvas",
            "Root of a UI (HUD, menu): fills the game view and scales with the screen",
            |w, _| canvas(w),
        ),
        ("UI/Panel", "A coloured box with rounded corners", |w, p| {
            panel(w, p)
        }),
        ("UI/Text", "A text label", |w, p| {
            text(w, p, "New Text", 28.0)
        }),
        (
            "UI/Button",
            "A button with a label; clicking sends UiEvent::Clicked",
            |w, p| button(w, p, "Button", "click"),
        ),
        ("UI/Image", "A texture", |w, p| image(w, p)),
        (
            "UI/Slider",
            "A draggable value; sends UiEvent::ValueChanged",
            |w, p| slider(w, p),
        ),
        (
            "UI/Progress Bar",
            "A bar showing a 0..1 value (health, loading…)",
            |w, p| progress(w, p, 0.75, Color::srgb(0.3, 0.8, 0.4)),
        ),
        (
            "UI/Text Input",
            "A text field; Enter sends UiEvent::Submitted",
            |w, p| text_input(w, p),
        ),
        ("UI/Row", "Lays children out left to right", |w, p| {
            container(w, p, "Row", FlexDirection::Row)
        }),
        ("UI/Column", "Lays children out top to bottom", |w, p| {
            container(w, p, "Column", FlexDirection::Column)
        }),
        (
            "UI/Scroll View",
            "Clips its content and scrolls it with the mouse wheel",
            |w, p| scroll_view(w, p),
        ),
        (
            "UI/HUD (example)",
            "A canvas with a health bar, ammo counter, crosshair and pause button",
            |w, _| hud_example(w),
        ),
    ];
    for (path, tip, f) in entries {
        reg.add(path, tip, Arc::new(move |w, p| f(w, p)));
    }
}

// ================================================================ creation

/// A UI scene object (no 3D transform).
pub fn ui_object(world: &mut World, name: &str, parent: Option<Entity>, node: Node) -> Entity {
    let e = world
        .spawn((
            SceneObject,
            EditorId::default(),
            Name::new(name.to_string()),
            node,
        ))
        .id();
    if let Some(p) = parent {
        world.entity_mut(e).insert(ChildOf(p));
        if let Some(h) = crate::multiscene::scene_of(world, p) {
            world
                .entity_mut(e)
                .insert(crate::multiscene::SceneMember(h));
        }
    }
    e
}

/// Where a new element goes: the given parent if it's a UI node, else the
/// first canvas (created if there is none).
pub fn ui_parent(world: &mut World, parent: Option<Entity>) -> Entity {
    if let Some(p) = parent.filter(|p| world.get::<Node>(*p).is_some()) {
        return p;
    }
    let first = world
        .query_filtered::<Entity, (With<UiCanvas>, With<SceneObject>)>()
        .iter(world)
        .next();
    first.unwrap_or_else(|| canvas(world))
}

pub fn canvas(world: &mut World) -> Entity {
    let e = ui_object(
        world,
        "Canvas",
        None,
        Node {
            width: Val::Percent(100.0),
            height: Val::Percent(100.0),
            position_type: PositionType::Absolute,
            ..default()
        },
    );
    world.entity_mut(e).insert(UiCanvas::default());
    e
}

fn absolute(left: f32, top: f32, width: f32, height: f32) -> Node {
    Node {
        position_type: PositionType::Absolute,
        left: Val::Px(left),
        top: Val::Px(top),
        width: Val::Px(width),
        height: Val::Px(height),
        ..default()
    }
}

pub fn panel(world: &mut World, parent: Option<Entity>) -> Entity {
    let p = ui_parent(world, parent);
    let e = ui_object(
        world,
        "Panel",
        Some(p),
        Node {
            padding: UiRect::all(Val::Px(12.0)),
            border_radius: BorderRadius::all(Val::Px(8.0)),
            ..absolute(40.0, 40.0, 320.0, 200.0)
        },
    );
    world
        .entity_mut(e)
        .insert(BackgroundColor(Color::srgba(0.1, 0.11, 0.14, 0.85)));
    e
}

pub fn text(world: &mut World, parent: Option<Entity>, label: &str, size: f32) -> Entity {
    let p = ui_parent(world, parent);
    let in_flow = world.get::<UiCanvas>(p).is_none();
    let node = if in_flow {
        Node::default()
    } else {
        Node {
            position_type: PositionType::Absolute,
            left: Val::Px(40.0),
            top: Val::Px(40.0),
            ..default()
        }
    };
    let e = ui_object(world, "Text", Some(p), node);
    world.entity_mut(e).insert(UiText::new(label, size));
    e
}

pub fn button(world: &mut World, parent: Option<Entity>, label: &str, action: &str) -> Entity {
    let p = ui_parent(world, parent);
    let in_flow = world.get::<UiCanvas>(p).is_none();
    let base = Node {
        width: Val::Px(180.0),
        height: Val::Px(48.0),
        justify_content: JustifyContent::Center,
        align_items: AlignItems::Center,
        border_radius: BorderRadius::all(Val::Px(6.0)),
        ..default()
    };
    let node = if in_flow {
        base
    } else {
        Node {
            position_type: PositionType::Absolute,
            left: Val::Px(40.0),
            top: Val::Px(40.0),
            ..base
        }
    };
    let e = ui_object(world, "Button", Some(p), node);
    world.entity_mut(e).insert(UiButton {
        action: action.into(),
        ..default()
    });
    let t = ui_object(world, "Label", Some(e), Node::default());
    world.entity_mut(t).insert(UiText {
        text: label.into(),
        size: 22.0,
        align: TextAlign::Center,
        ..default()
    });
    e
}

pub fn image(world: &mut World, parent: Option<Entity>) -> Entity {
    let p = ui_parent(world, parent);
    let e = ui_object(world, "Image", Some(p), absolute(40.0, 40.0, 128.0, 128.0));
    world.entity_mut(e).insert(UiImage::default());
    e
}

pub fn slider(world: &mut World, parent: Option<Entity>) -> Entity {
    let p = ui_parent(world, parent);
    let e = ui_object(
        world,
        "Slider",
        Some(p),
        Node {
            border_radius: BorderRadius::all(Val::Px(4.0)),
            ..absolute(40.0, 40.0, 240.0, 10.0)
        },
    );
    world.entity_mut(e).insert(UiSlider::default());
    e
}

pub fn progress(world: &mut World, parent: Option<Entity>, value: f32, fill: Color) -> Entity {
    let p = ui_parent(world, parent);
    let e = ui_object(
        world,
        "Progress Bar",
        Some(p),
        Node {
            border_radius: BorderRadius::all(Val::Px(4.0)),
            overflow: Overflow::clip(),
            ..absolute(40.0, 40.0, 260.0, 22.0)
        },
    );
    world.entity_mut(e).insert(UiProgressBar {
        value,
        fill,
        ..default()
    });
    e
}

pub fn text_input(world: &mut World, parent: Option<Entity>) -> Entity {
    let p = ui_parent(world, parent);
    let e = ui_object(
        world,
        "Text Input",
        Some(p),
        Node {
            padding: UiRect::axes(Val::Px(8.0), Val::Px(6.0)),
            border: UiRect::all(Val::Px(1.0)),
            border_radius: BorderRadius::all(Val::Px(4.0)),
            ..absolute(40.0, 40.0, 260.0, 36.0)
        },
    );
    world.entity_mut(e).insert((
        UiTextInput::default(),
        BackgroundColor(Color::srgb(0.08, 0.09, 0.11)),
        BorderColor::all(Color::srgb(0.35, 0.38, 0.45)),
    ));
    e
}

pub fn container(
    world: &mut World,
    parent: Option<Entity>,
    name: &str,
    dir: FlexDirection,
) -> Entity {
    let p = ui_parent(world, parent);
    ui_object(
        world,
        name,
        Some(p),
        Node {
            flex_direction: dir,
            column_gap: Val::Px(8.0),
            row_gap: Val::Px(8.0),
            padding: UiRect::all(Val::Px(8.0)),
            ..absolute(40.0, 40.0, 320.0, 120.0)
        },
    )
}

pub fn scroll_view(world: &mut World, parent: Option<Entity>) -> Entity {
    let p = ui_parent(world, parent);
    let e = ui_object(
        world,
        "Scroll View",
        Some(p),
        Node {
            flex_direction: FlexDirection::Column,
            row_gap: Val::Px(6.0),
            padding: UiRect::all(Val::Px(8.0)),
            ..absolute(40.0, 40.0, 280.0, 220.0)
        },
    );
    world.entity_mut(e).insert((
        UiScrollView::default(),
        BackgroundColor(Color::srgba(0.1, 0.11, 0.14, 0.85)),
    ));
    for i in 1..=12 {
        let t = ui_object(world, &format!("Item {i}"), Some(e), Node::default());
        world
            .entity_mut(t)
            .insert(UiText::new(format!("Item {i}"), 20.0));
    }
    e
}

/// A ready-made HUD: health bar, ammo counter, crosshair, pause button.
pub fn hud_example(world: &mut World) -> Entity {
    let c = canvas(world);
    world.entity_mut(c).insert(Name::new("HUD"));
    // Health bar, top-left.
    let hp = progress(world, Some(c), 0.8, Color::srgb(0.85, 0.25, 0.25));
    world.entity_mut(hp).insert((
        Name::new("HealthBar"),
        Node {
            border_radius: BorderRadius::all(Val::Px(4.0)),
            overflow: Overflow::clip(),
            ..absolute(24.0, 24.0, 280.0, 22.0)
        },
    ));
    // Ammo, bottom-right.
    let ammo = text(world, Some(c), "30 / 90", 36.0);
    world.entity_mut(ammo).insert((
        Name::new("Ammo"),
        Node {
            position_type: PositionType::Absolute,
            right: Val::Px(32.0),
            bottom: Val::Px(24.0),
            ..default()
        },
    ));
    // Crosshair, centre.
    let cross = ui_object(
        world,
        "Crosshair",
        Some(c),
        Node {
            left: Val::Percent(50.0),
            top: Val::Percent(50.0),
            margin: UiRect {
                left: Val::Px(-4.0),
                top: Val::Px(-4.0),
                ..default()
            },
            border_radius: BorderRadius::MAX,
            ..absolute(0.0, 0.0, 8.0, 8.0)
        },
    );
    world
        .entity_mut(cross)
        .insert(BackgroundColor(Color::WHITE));
    // Pause button, top-right.
    let pause = button(world, Some(c), "Pause", "pause");
    world.entity_mut(pause).insert((
        Name::new("PauseButton"),
        Node {
            position_type: PositionType::Absolute,
            right: Val::Px(24.0),
            top: Val::Px(24.0),
            width: Val::Px(120.0),
            height: Val::Px(44.0),
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            border_radius: BorderRadius::all(Val::Px(6.0)),
            ..default()
        },
    ));
    c
}

// ================================================================ anchors

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Anchor {
    Start,
    Center,
    End,
    Stretch,
}

fn px(v: Val) -> Option<f32> {
    match v {
        Val::Px(p) => Some(p),
        _ => None,
    }
}

/// Anchor `node` horizontally and vertically (absolute positioning). Keeps
/// pixel offsets and sizes where they exist.
pub fn apply_anchor(node: &mut Node, h: Anchor, v: Anchor) {
    node.position_type = PositionType::Absolute;
    fn axis(start: &mut Val, end: &mut Val, size: &mut Val, margin_start: &mut Val, a: Anchor) {
        let offset = px(*start).or(px(*end)).unwrap_or(0.0);
        let len = px(*size);
        *margin_start = Val::Px(0.0);
        match a {
            Anchor::Start => {
                *start = Val::Px(offset);
                *end = Val::Auto;
            }
            Anchor::End => {
                *start = Val::Auto;
                *end = Val::Px(offset);
            }
            Anchor::Center => {
                *start = Val::Percent(50.0);
                *end = Val::Auto;
                *margin_start = Val::Px(-len.unwrap_or(0.0) / 2.0);
            }
            Anchor::Stretch => {
                *start = Val::Px(0.0);
                *end = Val::Px(0.0);
                *size = Val::Auto;
            }
        }
    }
    let (mut ml, mut mt) = (node.margin.left, node.margin.top);
    axis(&mut node.left, &mut node.right, &mut node.width, &mut ml, h);
    axis(
        &mut node.top,
        &mut node.bottom,
        &mut node.height,
        &mut mt,
        v,
    );
    node.margin.left = ml;
    node.margin.top = mt;
}

/// Current anchor of an axis (for highlighting the preset).
fn anchor_of(start: Val, end: Val) -> Option<Anchor> {
    match (start, end) {
        (Val::Px(_), Val::Px(_)) => Some(Anchor::Stretch),
        (Val::Percent(p), _) if (p - 50.0).abs() < 1e-3 => Some(Anchor::Center),
        (Val::Px(_), _) => Some(Anchor::Start),
        (_, Val::Px(_)) => Some(Anchor::End),
        _ => None,
    }
}

/// A painted anchor icon (a box with the anchored edge/corner marked), like
/// Unity's anchor presets. Painted because the UI font lacks arrow glyphs.
fn anchor_button(ui: &mut Ui, h: Anchor, v: Anchor, selected: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(24.0, 22.0), egui::Sense::click());
    let visuals = ui.style().interact_selectable(&resp, selected);
    ui.painter().rect_filled(
        rect,
        crate::design::radius::CORNER as f32,
        if selected {
            visuals.bg_fill
        } else {
            visuals.weak_bg_fill
        },
    );
    let inner = rect.shrink(5.0);
    let line = egui::Stroke::new(1.0, visuals.fg_stroke.color.gamma_multiply(0.6));
    ui.painter()
        .rect_stroke(inner, 1.0, line, egui::StrokeKind::Inside);
    let mark = egui::Stroke::new(
        2.0,
        if selected {
            Color32::WHITE
        } else {
            Color32::from_rgb(240, 120, 90)
        },
    );
    let span = |a: Anchor, lo: f32, hi: f32| -> (f32, f32) {
        match a {
            Anchor::Start => (lo, lo),
            Anchor::Center => ((lo + hi) / 2.0, (lo + hi) / 2.0),
            Anchor::End => (hi, hi),
            Anchor::Stretch => (lo, hi),
        }
    };
    let (x0, x1) = span(h, inner.left(), inner.right());
    let (y0, y1) = span(v, inner.top(), inner.bottom());
    if x0 == x1 && y0 == y1 {
        ui.painter()
            .circle_filled(egui::pos2(x0, y0), 2.2, mark.color);
    } else {
        // Stretch: a bar along the stretched axis (both: a filled box).
        if x0 != x1 && y0 != y1 {
            ui.painter().rect_stroke(
                egui::Rect::from_min_max(egui::pos2(x0, y0), egui::pos2(x1, y1)),
                0.0,
                mark,
                egui::StrokeKind::Inside,
            );
        } else {
            ui.painter()
                .line_segment([egui::pos2(x0, y0), egui::pos2(x1, y1)], mark);
        }
    }
    resp
}

/// Node inspector: anchor presets, then the normal fields.
fn node_inspector(ui: &mut Ui, node: &mut Node, cx: &ReflectCx, id: egui::Id) -> bool {
    let mut changed = false;
    let absolute = node.position_type == PositionType::Absolute;
    let cur = absolute.then(|| {
        (
            anchor_of(node.left, node.right),
            anchor_of(node.top, node.bottom),
        )
    });
    egui::CollapsingHeader::new("Anchor")
        .id_salt(id.with("anchor"))
        .default_open(true)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                egui::Grid::new(id.with("anchor_grid"))
                    .spacing([2.0, 2.0])
                    .show(ui, |ui| {
                        let anchors = [Anchor::Start, Anchor::Center, Anchor::End, Anchor::Stretch];
                        for va in anchors {
                            for ha in anchors {
                                let selected = cur == Some((Some(ha), Some(va)));
                                let tip = format!("Anchor: {ha:?} horizontally, {va:?} vertically");
                                if anchor_button(ui, ha, va, selected)
                                    .on_hover_text(tip)
                                    .clicked()
                                {
                                    apply_anchor(node, ha, va);
                                    changed = true;
                                }
                            }
                            ui.end_row();
                        }
                    });
                ui.vertical(|ui| {
                    ui.weak(if absolute {
                        "Positioned by anchor (absolute)."
                    } else {
                        "In layout flow. Pick an anchor to place freely."
                    });
                    if absolute && ui.small_button("Back to layout flow").clicked() {
                        node.position_type = PositionType::Relative;
                        node.left = Val::Auto;
                        node.right = Val::Auto;
                        node.top = Val::Auto;
                        node.bottom = Val::Auto;
                        changed = true;
                    }
                });
            });
        });
    changed |= edit_default(ui, node, cx, id);
    changed
}

// ================================================================ viewport

/// Window-logical rectangle of a UI node, if laid out.
pub fn ui_rect(world: &World, e: Entity) -> Option<egui::Rect> {
    let node = world.get::<ComputedNode>(e)?;
    let gt = world.get::<UiGlobalTransform>(e)?;
    let cam = world
        .get::<ComputedUiTargetCamera>(e)
        .and_then(|c| c.get())?;
    let camera = world.get::<Camera>(cam)?;
    // The target's UI scale factor includes `UiScale`; positions are physical pixels.
    let ui_scale = world
        .get_resource::<UiScale>()
        .map(|s| s.0)
        .unwrap_or(1.0)
        .max(1e-3);
    let sf = (world
        .get::<bevy::ui::ComputedUiRenderTargetInfo>(e)
        .map(|t| t.scale_factor())
        .unwrap_or(1.0)
        / ui_scale)
        .max(1e-3);
    let offset = camera
        .viewport
        .as_ref()
        .map(|v| v.physical_position.as_vec2())
        .unwrap_or(Vec2::ZERO);
    let center = gt.affine().translation + offset;
    let half = node.size * 0.5;
    let (min, max) = ((center - half) / sf, (center + half) / sf);
    Some(egui::Rect::from_min_max(
        egui::pos2(min.x, min.y),
        egui::pos2(max.x, max.y),
    ))
}

/// Is a node visible content (not just an invisible layout box)?
fn is_visual(world: &World, e: Entity) -> bool {
    world.get::<UiText>(e).is_some()
        || world.get::<UiImage>(e).is_some()
        || world.get::<UiButton>(e).is_some()
        || world.get::<UiSlider>(e).is_some()
        || world.get::<UiProgressBar>(e).is_some()
        || world.get::<UiTextInput>(e).is_some()
        || world
            .get::<BackgroundColor>(e)
            .is_some_and(|b| b.0.alpha() > 0.01)
}

/// The topmost visible UI element under the cursor (window logical px).
pub fn ui_object_at(world: &mut World, cursor: Vec2) -> Option<Entity> {
    let editor_cam = world
        .query_filtered::<Entity, With<crate::viewport::EditorCamera>>()
        .iter(world)
        .next()?;
    let order: Vec<Entity> = world.get_resource::<UiStack>()?.uinodes.clone();
    for e in order.into_iter().rev() {
        if world.get::<ComputedUiTargetCamera>(e).and_then(|c| c.get()) != Some(editor_cam) {
            continue;
        }
        if world
            .get::<InheritedVisibility>(e)
            .is_some_and(|v| !v.get())
        {
            continue;
        }
        // Parts belong to their widget.
        let target = if world.get::<UiPart>(e).is_some() {
            world.get::<ChildOf>(e).map(|c| c.parent()).unwrap_or(e)
        } else {
            e
        };
        if world.get::<SceneObject>(target).is_none()
            || world.get::<UiCanvas>(target).is_some()
            || !is_visual(world, target)
        {
            continue;
        }
        if !crate::multiscene::is_editable(world, target) {
            continue;
        }
        if ui_rect(world, e).is_some_and(|r| r.contains(egui::pos2(cursor.x, cursor.y))) {
            return Some(target);
        }
    }
    None
}

#[derive(Default)]
struct DragState {
    target: Option<EditorId>,
    resize: bool,
}

/// Outline, move and resize the selected UI elements (drawn over the viewport).
pub fn overlay(world: &mut World, ctx: &egui::Context) {
    if !crate::ops::is_editing(world) {
        return;
    }
    let selected: Vec<Entity> = selected_entities(world)
        .into_iter()
        .filter(|e| world.get::<Node>(*e).is_some() && world.get::<UiCanvas>(*e).is_none())
        .collect();
    let ui_scale = world
        .get_resource::<UiScale>()
        .map(|s| s.0)
        .unwrap_or(1.0)
        .max(0.01);
    let drag_id = egui::Id::new("ui_edit_drag");
    for e in selected {
        let Some(rect) = ui_rect(world, e) else {
            continue;
        };
        let Some(id) = world.get::<EditorId>(e).copied() else {
            continue;
        };
        let accent = Color32::from_rgb(90, 170, 255);
        let node = world.get::<Node>(e).cloned().unwrap_or_default();
        let name = world
            .get::<Name>(e)
            .map(|n| n.as_str().to_string())
            .unwrap_or_default();
        // Outline + label (a non-interactive area sized to cover both).
        let label_pos = rect.left_top() - egui::vec2(0.0, 18.0);
        egui::Area::new(egui::Id::new(("ui_outline", id.0, id.1)))
            .order(egui::Order::Foreground)
            .interactable(false)
            .fixed_pos(label_pos - egui::vec2(4.0, 4.0))
            .show(ctx, |ui| {
                // Size the area to cover label + outline, so nothing is clipped.
                ui.allocate_space(egui::vec2(rect.width() + 8.0, rect.height() + 26.0));
                let painter = ui.painter();
                painter.rect_stroke(
                    rect,
                    0.0,
                    egui::Stroke::new(1.5, accent),
                    egui::StrokeKind::Outside,
                );
                painter.text(
                    rect.left_top() - egui::vec2(0.0, 3.0),
                    egui::Align2::LEFT_BOTTOM,
                    format!(
                        "{name}  {:.0}×{:.0}",
                        rect.width() / ui_scale,
                        rect.height() / ui_scale
                    ),
                    egui::FontId::proportional(11.0),
                    accent,
                );
            });
        transform_handles(world, ctx, e, id, rect);
        if node.position_type != PositionType::Absolute {
            reorder_drag(world, ctx, e, id, rect);
            continue;
        }
        // Move: drag the body. Resize: the bottom-right handle.
        let handle = egui::Rect::from_center_size(rect.right_bottom(), egui::vec2(10.0, 10.0));
        let mut state: DragState = ctx
            .data(|d| d.get_temp::<(Option<EditorId>, bool)>(drag_id))
            .map(|(t, r)| DragState {
                target: t,
                resize: r,
            })
            .unwrap_or_default();
        let body = egui::Area::new(egui::Id::new(("ui_body", id.0, id.1)))
            .order(egui::Order::Middle)
            .fixed_pos(rect.min)
            .show(ctx, |ui| {
                ui.allocate_response(rect.size().max(egui::vec2(4.0, 4.0)), egui::Sense::drag())
                    .on_hover_cursor(egui::CursorIcon::Move)
            });
        let grip = egui::Area::new(egui::Id::new(("ui_grip", id.0, id.1)))
            .order(egui::Order::Foreground)
            .fixed_pos(handle.min)
            .show(ctx, |ui| {
                let r = ui
                    .allocate_response(handle.size(), egui::Sense::drag())
                    .on_hover_cursor(egui::CursorIcon::ResizeNwSe);
                ui.painter().rect_filled(r.rect, 2.0, accent);
                r
            });
        let (resp, resize) = if grip.inner.dragged() || grip.inner.drag_started() {
            (grip.inner, true)
        } else {
            (body.inner, false)
        };
        if resp.drag_started() {
            state = DragState {
                target: Some(id),
                resize,
            };
        }
        if resp.dragged() && state.target == Some(id) {
            let d = resp.drag_delta() / ui_scale;
            let mut n = node.clone();
            if state.resize {
                if let Val::Px(w) = n.width {
                    n.width = Val::Px((w + d.x).max(1.0));
                }
                if let Val::Px(h) = n.height {
                    n.height = Val::Px((h + d.y).max(1.0));
                }
            } else {
                nudge(&mut n.left, &mut n.right, d.x);
                nudge(&mut n.top, &mut n.bottom, d.y);
            }
            if n != node {
                match SetComponent::typed(world, id, n) {
                    Ok(mut cmd) => {
                        cmd.label = if state.resize {
                            "Resize UI element".into()
                        } else {
                            "Move UI element".into()
                        };
                        let _ = history::execute_gesture(world, cmd);
                    }
                    Err(err) => world.resource::<ConsoleLog>().error(err),
                }
            }
        }
        if resp.drag_stopped() {
            state = DragState::default();
            history::commit_gesture(world);
        }
        ctx.data_mut(|d| d.insert_temp(drag_id, (state.target, state.resize)));
    }
}

/// Move along one axis, whichever side the element is anchored to.
fn nudge(start: &mut Val, end: &mut Val, d: f32) {
    match (*start, *end) {
        (Val::Px(a), Val::Px(b)) => {
            *start = Val::Px(a + d);
            *end = Val::Px(b - d);
        }
        (Val::Px(a), _) => *start = Val::Px(a + d),
        (_, Val::Px(b)) => *end = Val::Px(b - d),
        _ => {}
    }
}

fn to_vec2(p: egui::Pos2) -> Vec2 {
    Vec2::new(p.x, p.y)
}

/// Rotate (circle above) and scale (square at the bottom-left) handles,
/// editing the element's `UiTransform` (one undo step per drag).
fn transform_handles(
    world: &mut World,
    ctx: &egui::Context,
    e: Entity,
    id: EditorId,
    rect: egui::Rect,
) {
    let accent = Color32::from_rgb(255, 190, 80);
    let Some(tf) = world.get::<bevy::ui::UiTransform>(e).copied() else {
        return;
    };
    let center = rect.center();
    let rot_pos = rect.center_top() - egui::vec2(0.0, 22.0);
    let scale_rect = egui::Rect::from_center_size(rect.left_bottom(), egui::vec2(10.0, 10.0));
    let key = egui::Id::new(("ui_tf_drag", id.0, id.1));
    let rot = egui::Area::new(egui::Id::new(("ui_rot", id.0, id.1)))
        .order(egui::Order::Foreground)
        .fixed_pos(rot_pos - egui::vec2(6.0, 6.0))
        .show(ctx, |ui| {
            let r = ui
                .allocate_response(egui::vec2(12.0, 12.0), egui::Sense::drag())
                .on_hover_text("Rotate (Shift: 15° steps)")
                .on_hover_cursor(egui::CursorIcon::Grab);
            ui.painter().circle(
                r.rect.center(),
                5.0,
                accent,
                egui::Stroke::new(1.0, Color32::BLACK),
            );
            ui.painter().line_segment(
                [
                    r.rect.center() + egui::vec2(0.0, 6.0),
                    center.min(rect.center_top()),
                ],
                egui::Stroke::new(1.0, accent),
            );
            r
        });
    let sc = egui::Area::new(egui::Id::new(("ui_scale", id.0, id.1)))
        .order(egui::Order::Foreground)
        .fixed_pos(scale_rect.min)
        .show(ctx, |ui| {
            let r = ui
                .allocate_response(scale_rect.size(), egui::Sense::drag())
                .on_hover_text("Scale")
                .on_hover_cursor(egui::CursorIcon::ResizeNeSw);
            ui.painter().rect_filled(r.rect, 1.0, accent);
            r
        });
    let shift = ctx.input(|i| i.modifiers.shift);
    for (resp, is_rot) in [(rot.inner, true), (sc.inner, false)] {
        if resp.drag_started() {
            let start = resp
                .interact_pointer_pos()
                .map(|p| (p - center).length())
                .unwrap_or(1.0)
                .max(1.0);
            ctx.data_mut(|d| d.insert_temp(key, (tf.scale.x, tf.scale.y, start)));
        }
        if resp.dragged() {
            let Some(p) = resp.interact_pointer_pos() else {
                continue;
            };
            let mut next = tf;
            if is_rot {
                next.rotation = Rot2::radians(handle_rotation(to_vec2(center), to_vec2(p), shift));
            } else if let Some((sx, sy, start)) = ctx.data(|d| d.get_temp::<(f32, f32, f32)>(key)) {
                let k = ((p - center).length() / start).max(0.05);
                next.scale = Vec2::new(sx, sy) * k;
            }
            if next != tf {
                match SetComponent::typed(world, id, next) {
                    Ok(mut cmd) => {
                        cmd.label = if is_rot {
                            "Rotate UI element".into()
                        } else {
                            "Scale UI element".into()
                        };
                        let _ = history::execute_gesture(world, cmd);
                    }
                    Err(err) => world.resource::<ConsoleLog>().error(err),
                }
            }
        }
        if resp.drag_stopped() {
            history::commit_gesture(world);
        }
    }
}

/// Elements in layout flow: drag to another place among the siblings.
fn reorder_drag(world: &mut World, ctx: &egui::Context, e: Entity, id: EditorId, rect: egui::Rect) {
    let Some(parent) = world.get::<ChildOf>(e).map(|c| c.parent()) else {
        return;
    };
    let horizontal = world.get::<Node>(parent).is_some_and(|n| {
        matches!(
            n.flex_direction,
            FlexDirection::Row | FlexDirection::RowReverse
        )
    });
    let body = egui::Area::new(egui::Id::new(("ui_flow", id.0, id.1)))
        .order(egui::Order::Middle)
        .fixed_pos(rect.min)
        .show(ctx, |ui| {
            ui.allocate_response(rect.size().max(egui::vec2(4.0, 4.0)), egui::Sense::drag())
                .on_hover_text("Drag to reorder")
                .on_hover_cursor(egui::CursorIcon::Grab)
        });
    let resp = body.inner;
    if !(resp.dragged() || resp.drag_stopped()) {
        return;
    }
    let Some(cursor) = resp.interact_pointer_pos() else {
        return;
    };
    let siblings: Vec<(Entity, egui::Rect)> = world
        .get::<Children>(parent)
        .map(|c| c.iter().collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .filter(|s| {
            *s != e
                && world
                    .get::<Node>(*s)
                    .is_some_and(|n| n.position_type != PositionType::Absolute)
        })
        .filter_map(|s| ui_rect(world, s).map(|r| (s, r)))
        .collect();
    let centers: Vec<f32> = siblings
        .iter()
        .map(|(_, r)| {
            if horizontal {
                r.center().x
            } else {
                r.center().y
            }
        })
        .collect();
    let at = if horizontal { cursor.x } else { cursor.y };
    let slot = drop_index(&centers, at);
    // Insertion marker.
    let marker = match (siblings.get(slot.wrapping_sub(1)), siblings.get(slot)) {
        (_, Some((_, r))) => {
            if horizontal {
                [
                    r.left_top() - egui::vec2(2.0, 0.0),
                    r.left_bottom() - egui::vec2(2.0, 0.0),
                ]
            } else {
                [
                    r.left_top() - egui::vec2(0.0, 2.0),
                    r.right_top() - egui::vec2(0.0, 2.0),
                ]
            }
        }
        (Some((_, r)), None) => {
            if horizontal {
                [
                    r.right_top() + egui::vec2(2.0, 0.0),
                    r.right_bottom() + egui::vec2(2.0, 0.0),
                ]
            } else {
                [
                    r.left_bottom() + egui::vec2(0.0, 2.0),
                    r.right_bottom() + egui::vec2(0.0, 2.0),
                ]
            }
        }
        _ => return,
    };
    ctx.layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::new("ui_reorder"),
    ))
    .line_segment(
        marker,
        egui::Stroke::new(3.0, Color32::from_rgb(90, 170, 255)),
    );
    // Map the slot (among the flow siblings) to an index among all children.
    if resp.drag_stopped() {
        let all: Vec<Entity> = world
            .get::<Children>(parent)
            .map(|c| c.iter().filter(|c| *c != e).collect())
            .unwrap_or_default();
        let index = match siblings.get(slot) {
            Some((s, _)) => all.iter().position(|c| c == s).unwrap_or(all.len()),
            None => siblings
                .last()
                .and_then(|(s, _)| all.iter().position(|c| c == s))
                .map(|i| i + 1)
                .unwrap_or(all.len()),
        };
        if crate::history::sibling_index(world, e) != Some(index) {
            if let Err(err) =
                history::execute(world, crate::history::SetSiblingIndex::new(id, index))
            {
                world.resource::<ConsoleLog>().error(err);
            }
        }
    }
}
