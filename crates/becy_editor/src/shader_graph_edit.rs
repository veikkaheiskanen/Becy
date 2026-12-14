//! The shader graph editor: a node canvas for `.shadergraph.ron` assets.
//!
//! * Right-click the canvas to add a node; drag a node by its title.
//! * Drag from a node's output (right dot) onto another node's input (left
//!   dot) to connect; right-click an input to disconnect it.
//! * Constants, colours, textures and noise scales are edited on the node.
//! * Every change is saved at once, so objects using the graph update live;
//!   the graph is compiled as you edit and errors show at the top. Undo /
//!   Redo work inside the editor.

use crate::assets::{AssetDatabase, AssetKind, AssetPipeline};
use crate::history::{self, SetComponent};
use crate::state::*;
use becy_runtime::shader_graph::{self as sg, NodeKind, ShaderGraph};
use becy_runtime::{AssetManifest, AssetUuid};
use bevy::prelude::*;
use bevy_egui::egui::{self, Color32, Pos2, RichText, Stroke, Vec2 as EVec2};

#[derive(Resource)]
pub struct ShaderGraphEditor {
    /// The graph asset being edited.
    pub asset: Option<AssetUuid>,
    pub graph: ShaderGraph,
    pub pan: EVec2,
    undo: Vec<ShaderGraph>,
    redo: Vec<ShaderGraph>,
    /// Dragging a link from this node's output.
    linking: Option<u32>,
    /// Where "add node" was opened (graph space).
    add_at: Option<Pos2>,
    pub status: Result<usize, String>,
    show_source: bool,
}

impl Default for ShaderGraphEditor {
    fn default() -> Self {
        Self {
            asset: None,
            graph: ShaderGraph::default(),
            pan: EVec2::ZERO,
            undo: Vec::new(),
            redo: Vec::new(),
            linking: None,
            add_at: None,
            status: Ok(0),
            show_source: false,
        }
    }
}

/// Create a `.shadergraph.ron` asset (the starter graph).
pub fn create_shader_graph_asset(
    world: &mut World,
    folder: &str,
    stem: &str,
) -> Option<(String, AssetUuid)> {
    let root = world.resource::<AssetPipeline>().assets_dir.clone();
    let rel = crate::assets::unique_path(
        &root,
        folder,
        stem,
        &format!(".{}", sg::SHADER_GRAPH_EXTENSION),
    );
    let abs = root.join(&rel);
    let uuid = uuid::Uuid::new_v4();
    let result = ShaderGraph::default().to_ron().and_then(|text| {
        if let Some(d) = abs.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        becy_runtime::fsio::write_durable(&abs, text).map_err(|e| e.to_string())?;
        crate::assets::db::write_meta(
            &abs,
            &crate::assets::db::AssetMeta {
                uuid,
                importer: "data".into(),
                settings: Default::default(),
            },
        )
    });
    world.resource_mut::<AssetPipeline>().mark_dirty();
    match result {
        Ok(()) => {
            let (a, b) = uuid.as_u64_pair();
            let id = AssetUuid(a, b);
            world
                .resource_mut::<AssetManifest>()
                .paths
                .insert(id, rel.clone());
            Some((rel, id))
        }
        Err(e) => {
            world
                .resource::<ConsoleLog>()
                .error(format!("Create shader graph failed: {e}"));
            None
        }
    }
}

fn graph_path(world: &World, id: AssetUuid) -> Option<std::path::PathBuf> {
    if let Some(db) = world.get_resource::<AssetDatabase>() {
        if let Some(r) = db.get(id) {
            return Some(db.abs_path(&r.path));
        }
    }
    // Just created (not scanned yet): the manifest already knows it.
    let rel = world.get_resource::<AssetManifest>()?.path(id)?.to_string();
    Some(world.get_resource::<AssetPipeline>()?.assets_dir.join(rel))
}

/// Open a graph asset in the editor window.
pub fn open_graph(world: &mut World, id: AssetUuid) -> Result<(), String> {
    let path = graph_path(world, id).ok_or("unknown asset")?;
    let graph = ShaderGraph::from_ron(&std::fs::read_to_string(&path).map_err(|e| e.to_string())?)?;
    let mut ed = world.resource_mut::<ShaderGraphEditor>();
    ed.asset = Some(id);
    ed.status = sg::compile(&graph).map(|c| c.source.lines().count());
    ed.graph = graph;
    ed.undo.clear();
    ed.redo.clear();
    ed.pan = EVec2::ZERO;
    Ok(())
}

/// Replace the edited graph (undoable inside the editor) and save it.
pub fn edit_graph(world: &mut World, next: ShaderGraph) -> Result<(), String> {
    let Some(id) = world.resource::<ShaderGraphEditor>().asset else {
        return Err("no graph open".into());
    };
    {
        let mut ed = world.resource_mut::<ShaderGraphEditor>();
        if ed.graph == next {
            return Ok(());
        }
        let prev = std::mem::replace(&mut ed.graph, next);
        ed.undo.push(prev);
        ed.redo.clear();
    }
    save(world, id)
}

fn save(world: &mut World, id: AssetUuid) -> Result<(), String> {
    let path = graph_path(world, id).ok_or("unknown asset")?;
    let graph = world.resource::<ShaderGraphEditor>().graph.clone();
    becy_runtime::fsio::write_atomic(&path, graph.to_ron()?).map_err(|e| e.to_string())?;
    world.resource_mut::<ShaderGraphEditor>().status =
        sg::compile(&graph).map(|c| c.source.lines().count());
    Ok(())
}

pub fn undo(world: &mut World) {
    let Some(id) = world.resource::<ShaderGraphEditor>().asset else {
        return;
    };
    let mut ed = world.resource_mut::<ShaderGraphEditor>();
    if let Some(prev) = ed.undo.pop() {
        let cur = std::mem::replace(&mut ed.graph, prev);
        ed.redo.push(cur);
        let _ = save(world, id);
    }
}

pub fn redo(world: &mut World) {
    let Some(id) = world.resource::<ShaderGraphEditor>().asset else {
        return;
    };
    let mut ed = world.resource_mut::<ShaderGraphEditor>();
    if let Some(next) = ed.redo.pop() {
        let cur = std::mem::replace(&mut ed.graph, next);
        ed.undo.push(cur);
        let _ = save(world, id);
    }
}

/// Use the open graph on the selected objects (one undo step).
pub fn assign_to_selection(world: &mut World) {
    let Some(id) = world.resource::<ShaderGraphEditor>().asset else {
        return;
    };
    let targets = world.resource::<Selection>().ids().to_vec();
    if targets.is_empty() {
        return;
    }
    history::begin(world, "Use shader graph");
    for t in targets {
        match SetComponent::typed(
            world,
            t,
            becy_runtime::shader_graph::ShaderGraphRef { graph: Some(id) },
        ) {
            Ok(cmd) => {
                let _ = history::execute(world, cmd);
            }
            Err(e) => world.resource::<ConsoleLog>().error(e),
        }
    }
    history::commit(world);
}

const NODE_W: f32 = 170.0;
const ROW: f32 = 20.0;

fn node_height(kind: &NodeKind) -> f32 {
    let params = match kind {
        NodeKind::Color(_) | NodeKind::Float(_) | NodeKind::Noise(_) | NodeKind::Texture(_) => 1.0,
        NodeKind::Vector(_) => 1.0,
        _ => 0.0,
    };
    24.0 + (kind.inputs().len().max(1) as f32 + params) * ROW + 6.0
}

fn input_pos(origin: Pos2, i: usize) -> Pos2 {
    origin + EVec2::new(0.0, 24.0 + (i as f32 + 0.5) * ROW)
}

fn output_pos(origin: Pos2) -> Pos2 {
    origin + EVec2::new(NODE_W, 24.0 + 0.5 * ROW)
}

/// The floating editor window.
pub fn window(world: &mut World, ctx: &egui::Context) {
    if world.resource::<ShaderGraphEditor>().asset.is_none() {
        return;
    }
    let mut open = true;
    let mut next = world.resource::<ShaderGraphEditor>().graph.clone();
    let mut actions: Vec<&'static str> = Vec::new();
    let textures: Vec<(AssetUuid, String)> = world
        .get_resource::<AssetDatabase>()
        .map(|db| {
            db.records()
                .filter(|r| r.kind == AssetKind::Texture)
                .map(|r| (r.uuid, r.path.clone()))
                .collect()
        })
        .unwrap_or_default();
    let name = world
        .resource::<ShaderGraphEditor>()
        .asset
        .and_then(|id| {
            world
                .get_resource::<AssetDatabase>()
                .and_then(|db| db.get(id).map(|r| r.path.clone()))
        })
        .unwrap_or_default();
    let runtime_err = world
        .resource::<ShaderGraphEditor>()
        .asset
        .and_then(|id| {
            world
                .get_resource::<sg::GraphStatus>()
                .and_then(|s| s.0.get(&id).cloned())
        })
        .and_then(|r| r.err());
    let title = format!("Shader Graph: {}", name.rsplit('/').next().unwrap_or(&name));
    crate::ui::window::MacWindow::new("shader_graph_window", &title).size(900.0, 540.0).pad(0.0).show(ctx, &mut open, |ui| {
        let mut ed = world.resource_mut::<ShaderGraphEditor>();
        egui::Frame::new().inner_margin(egui::Margin::symmetric(12, 8)).show(ui, |ui| ui.horizontal(|ui| {
            if ui.add_enabled(!ed.undo.is_empty(), egui::Button::new(format!("{}  Undo", crate::icons::ARROW_U_UP_LEFT))).clicked() {
                actions.push("undo");
            }
            if ui.add_enabled(!ed.redo.is_empty(), egui::Button::new(format!("{}  Redo", crate::icons::ARROW_U_UP_RIGHT))).clicked() {
                actions.push("redo");
            }
            if ui.button("Use on selection").on_hover_text("Add a Shader Graph component pointing at this graph to the selected objects").clicked() {
                actions.push("assign");
            }
            ui.checkbox(&mut ed.show_source, "Show WESL");
            match (&ed.status, &runtime_err) {
                (Ok(n), None) => ui.label(RichText::new(format!("{i_check}  compiled · {n} lines", i_check = crate::icons::CHECK)).color(crate::theme::success())),
                (Err(e), _) | (_, Some(e)) => ui.label(RichText::new(format!("{i_x}  {e}", i_x = crate::icons::X)).color(crate::theme::error())),
            };
        }));
        if ed.show_source {
            if let Ok(c) = sg::compile(&next) {
                egui::ScrollArea::vertical().id_salt("sg_src").max_height(160.0).show(ui, |ui| {
                    ui.label(RichText::new(c.source).monospace().small());
                });
            }
        }
        // ---- canvas
        let sf = crate::design::surfaces_of(ui);
        let (resp, painter) = ui.allocate_painter(ui.available_size(), egui::Sense::click_and_drag());
        let rect = resp.rect;
        let round = crate::design::radius::WINDOW - 1;
        painter.rect_filled(rect, egui::CornerRadius { nw: 0, ne: 0, sw: round, se: round }, sf.sunken);
        painter.hline(rect.x_range(), rect.top(), Stroke::new(1.0, sf.border));
        // A dot grid that pans with the graph.
        let step = 24.0;
        let first = rect.min + EVec2::new(ed.pan.x.rem_euclid(step), ed.pan.y.rem_euclid(step));
        let mut y = first.y;
        while y < rect.bottom() - 6.0 {
            let mut x = first.x;
            while x < rect.right() - 6.0 {
                painter.circle_filled(Pos2::new(x, y), 1.0, sf.border_strong.gamma_multiply(0.6));
                x += step;
            }
            y += step;
        }
        if resp.dragged_by(egui::PointerButton::Middle) || (resp.dragged_by(egui::PointerButton::Primary) && ui.input(|i| i.modifiers.alt)) {
            ed.pan += resp.drag_delta();
        }
        let origin = rect.min + ed.pan;
        let pointer = ui.input(|i| i.pointer.hover_pos());
        // Links.
        for l in &next.links {
            let (Some(a), Some(b)) = (next.node(l.from), next.node(l.to)) else { continue };
            let p0 = output_pos(origin + EVec2::from(a.pos));
            let p1 = input_pos(origin + EVec2::from(b.pos), l.input as usize);
            let c = (p1.x - p0.x).abs().max(40.0) * 0.5;
            painter.add(egui::epaint::CubicBezierShape::from_points_stroke([p0, p0 + EVec2::new(c, 0.0), p1 - EVec2::new(c, 0.0), p1], false, Color32::TRANSPARENT, Stroke::new(2.0, Color32::from_rgb(150, 200, 255))));
        }
        let mut connect: Option<(u32, u32, u8)> = None;
        let mut disconnect: Option<(u32, u8)> = None;
        let mut remove: Option<u32> = None;
        let linking = ed.linking;
        let n_nodes = next.nodes.len();
        for k in 0..n_nodes {
            let node = next.nodes[k].clone();
            let o = origin + EVec2::from(node.pos);
            let nrect = egui::Rect::from_min_size(o, EVec2::new(NODE_W, node_height(&node.kind)));
            painter.rect_filled(nrect, crate::design::radius::CORNER as f32, sf.raised);
            painter.rect_stroke(nrect, crate::design::radius::CORNER as f32, Stroke::new(1.0, sf.border_strong), egui::StrokeKind::Inside);
            let title = egui::Rect::from_min_size(o, EVec2::new(NODE_W, 22.0));
            painter.rect_filled(title, egui::CornerRadius { nw: crate::design::radius::CORNER, ne: crate::design::radius::CORNER, sw: 0, se: 0 }, if node.kind == NodeKind::Output { Color32::from_rgb(120, 70, 40) } else { Color32::from_rgb(60, 80, 120) });
            painter.text(title.left_center() + EVec2::new(8.0, 0.0), egui::Align2::LEFT_CENTER, node.kind.label(), egui::FontId::proportional(13.0), Color32::WHITE);
            let tr = ui.interact(title, egui::Id::new(("sg_title", node.id)), egui::Sense::click_and_drag());
            if tr.dragged() {
                let d = tr.drag_delta();
                next.nodes[k].pos = [node.pos[0] + d.x, node.pos[1] + d.y];
            }
            tr.context_menu(|ui| {
                if node.kind != NodeKind::Output && ui.button("Delete node").clicked() {
                    remove = Some(node.id);
                    ui.close();
                }
            });
            // Inputs.
            for (i, label) in node.kind.inputs().iter().enumerate() {
                let p = input_pos(o, i);
                let connected = next.links.iter().any(|l| l.to == node.id && l.input as usize == i);
                painter.circle(p, 5.0, if connected { Color32::from_rgb(150, 200, 255) } else { Color32::from_gray(120) }, Stroke::new(1.0, Color32::BLACK));
                painter.text(p + EVec2::new(10.0, 0.0), egui::Align2::LEFT_CENTER, *label, egui::FontId::proportional(12.0), sf.text);
                let ir = ui.interact(egui::Rect::from_center_size(p, EVec2::splat(14.0)), egui::Id::new(("sg_in", node.id, i)), egui::Sense::click());
                if ir.secondary_clicked() {
                    disconnect = Some((node.id, i as u8));
                }
                // Drop a link here.
                if let (Some(from), Some(ptr)) = (linking, pointer) {
                    if ui.input(|i| i.pointer.any_released()) && ir.rect.expand(4.0).contains(ptr) {
                        connect = Some((from, node.id, i as u8));
                    }
                }
            }
            // Output.
            if node.kind.has_output() {
                let p = output_pos(o);
                painter.circle(p, 5.0, Color32::from_rgb(255, 200, 120), Stroke::new(1.0, Color32::BLACK));
                let or = ui.interact(egui::Rect::from_center_size(p, EVec2::splat(14.0)), egui::Id::new(("sg_out", node.id)), egui::Sense::drag());
                if or.drag_started() {
                    ed.linking = Some(node.id);
                }
            }
            // Parameters.
            let prow = egui::Rect::from_min_size(o + EVec2::new(8.0, 24.0 + node.kind.inputs().len().max(1) as f32 * ROW), EVec2::new(NODE_W - 16.0, ROW));
            let mut kind = node.kind.clone();
            ui.scope_builder(egui::UiBuilder::new().max_rect(prow), |ui| {
                ui.horizontal(|ui| match &mut kind {
                    NodeKind::Color(c) => {
                        ui.color_edit_button_rgba_unmultiplied(c);
                    }
                    NodeKind::Float(v) => {
                        ui.add(egui::DragValue::new(v).speed(0.01));
                    }
                    NodeKind::Noise(v) => {
                        ui.label("scale");
                        ui.add(egui::DragValue::new(v).speed(0.1));
                    }
                    NodeKind::Vector(v) => {
                        for c in v.iter_mut() {
                            ui.add(egui::DragValue::new(c).speed(0.01));
                        }
                    }
                    NodeKind::Texture(t) => {
                        let current = t.and_then(|id| textures.iter().find(|(u, _)| *u == id)).map(|(_, p)| p.rsplit('/').next().unwrap_or(p).to_string()).unwrap_or_else(|| "(none)".into());
                        egui::ComboBox::from_id_salt(("sg_tex", node.id)).selected_text(current).width(NODE_W - 24.0).show_ui(ui, |ui| {
                            ui.selectable_value(t, None, "(none)");
                            for (u, p) in &textures {
                                ui.selectable_value(t, Some(*u), p.as_str());
                            }
                        });
                    }
                    _ => {}
                });
            });
            if kind != node.kind {
                next.nodes[k].kind = kind;
            }
        }
        // Link being dragged.
        if let (Some(from), Some(ptr)) = (linking, pointer) {
            if let Some(a) = next.node(from) {
                painter.line_segment([output_pos(origin + EVec2::from(a.pos)), ptr], Stroke::new(2.0, Color32::from_rgb(255, 200, 120)));
            }
        }
        if ui.input(|i| i.pointer.any_released()) {
            ed.linking = None;
        }
        // Add node.
        if resp.secondary_clicked() {
            ed.add_at = resp.interact_pointer_pos().map(|p| (p - origin).to_pos2());
        }
        let add_at = ed.add_at;
        resp.context_menu(|ui| {
            ui.label(RichText::new("Add node").strong());
            egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                for kind in NodeKind::palette() {
                    if ui.button(kind.label()).clicked() {
                        let id = next.next_id();
                        let at = add_at.unwrap_or(Pos2::new(40.0, 40.0));
                        next.nodes.push(sg::GraphNode { id, kind, pos: [at.x, at.y] });
                        ui.close();
                    }
                }
            });
        });
        if let Some((from, to, input)) = connect {
            if let Err(e) = next.connect(from, to, input) {
                ed.status = Err(e);
            }
        }
        if let Some((to, input)) = disconnect {
            next.links.retain(|l| !(l.to == to && l.input == input));
        }
        if let Some(id) = remove {
            next.remove_node(id);
        }
    });
    if !open {
        world.resource_mut::<ShaderGraphEditor>().asset = None;
        return;
    }
    if next != world.resource::<ShaderGraphEditor>().graph {
        if let Err(e) = edit_graph(world, next) {
            world
                .resource::<ConsoleLog>()
                .error(format!("Shader graph: {e}"));
        }
    }
    for a in actions {
        match a {
            "undo" => undo(world),
            "redo" => redo(world),
            "assign" => assign_to_selection(world),
            _ => {}
        }
    }
}

/// Asset Inspector section for a graph asset.
pub fn inspector_ui(world: &mut World, ui: &mut egui::Ui, id: AssetUuid) {
    ui.label(RichText::new("Shader graph").strong());
    let compiled = graph_path(world, id)
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|t| {
            ShaderGraph::from_ron(&t)
                .and_then(|g| sg::compile(&g).map(|c| (g.nodes.len(), c.source.lines().count())))
        });
    match compiled {
        Some(Ok((nodes, lines))) => {
            ui.label(format!("{nodes} nodes · compiles to {lines} lines of WESL"));
        }
        Some(Err(e)) => {
            ui.colored_label(crate::theme::error(), e);
        }
        None => {
            ui.weak("Can't read the graph file");
        }
    }
    ui.horizontal(|ui| {
        if ui.button("Open graph editor").clicked() {
            if let Err(e) = open_graph(world, id) {
                world.resource::<ConsoleLog>().error(e);
            }
        }
        if ui.button("Use on selection").clicked() {
            if open_graph(world, id).is_ok() {
                assign_to_selection(world);
            }
        }
    });
}
