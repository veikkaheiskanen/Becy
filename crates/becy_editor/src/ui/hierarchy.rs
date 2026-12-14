//! Hierarchy panel: the scene's entity tree, built from Bevy's own
//! `ChildOf`/`Children` relationship — there is no separate editor tree.

use crate::ops;
use crate::state::*;
use crate::viewport::focus_on;
use becy_runtime::prelude::*;
use bevy::prelude::*;
use bevy_egui::egui::{self, RichText, Ui};

enum Action {
    /// (id, shift, command)
    Select(EditorId, bool, bool),
    Focus(Entity),
    Create(crate::create::CreateItem, Option<Entity>),
    /// Component dropped onto a row.
    AddComponent(EditorId, std::any::TypeId),
    Reparent(Entity, Option<Entity>),
    Duplicate,
    Delete,
    SavePrefab(Entity),
    Prefab(Entity, PrefabOp),
    InspectRuntime(Entity),
    /// (scene, true = hide toggle / false = lock toggle)
    SceneToggle(u32, bool),
    SceneActive(u32),
    SceneMoveSelection(u32),
    SceneUnload(u32),
}

enum PrefabOp {
    ApplyAll,
    RevertAll,
    Edit,
    Unpack,
}

#[derive(Clone, Copy, PartialEq)]
enum PrefabRole {
    None,
    /// Root of an (outermost) prefab instance.
    Root,
    /// Object that mirrors an object in the prefab.
    Linked,
    /// Object added under an instance (not in the prefab).
    Added,
}

struct Row {
    entity: Entity,
    id: EditorId,
    name: String,
    prefab: PrefabRole,
    icon: (&'static str, egui::Color32),
    children: Vec<Entity>,
}

fn prefab_role(world: &World, e: Entity) -> PrefabRole {
    use becy_runtime::prefab::{PrefabLink, is_active_root};
    if is_active_root(world, e) {
        return PrefabRole::Root;
    }
    if world.get::<PrefabLink>(e).is_some() {
        return PrefabRole::Linked;
    }
    let mut cur = e;
    while let Some(p) = world.get::<ChildOf>(cur) {
        cur = p.parent();
        if world.get::<PrefabLink>(cur).is_some() || is_active_root(world, cur) {
            return PrefabRole::Added;
        }
    }
    PrefabRole::None
}

fn icon(world: &World, e: Entity) -> (&'static str, egui::Color32) {
    crate::icons::entity(world, e).icon()
}

fn row(world: &World, e: Entity) -> Option<Row> {
    let id = *world.get::<EditorId>(e)?;
    Some(Row {
        entity: e,
        id,
        name: world
            .get::<Name>(e)
            .map(|n| n.to_string())
            .unwrap_or_else(|| format!("Entity {e}")),
        icon: icon(world, e),
        prefab: prefab_role(world, e),
        children: world
            .get::<Children>(e)
            .map(|c| {
                c.iter()
                    .filter(|c| world.get::<SceneObject>(*c).is_some())
                    .collect()
            })
            .unwrap_or_default(),
    })
}

pub fn hierarchy_ui(world: &mut World, ui: &mut Ui) {
    let mut actions: Vec<Action> = Vec::new();
    let filter_id = egui::Id::new("hierarchy_filter");
    let mut filter: String = ui.data(|d| d.get_temp(filter_id)).unwrap_or_default();

    ui.horizontal(|ui| {
        let mut creates = Vec::new();
        ui.menu_button(RichText::new(crate::icons::PLUS).size(15.0), |ui| {
            crate::create::create_menu(ui, world, None, &mut creates)
        })
        .response
        .on_hover_text("Create an object");
        actions.extend(creates.into_iter().map(|(p, par)| Action::Create(p, par)));
        ui.add(
            egui::TextEdit::singleline(&mut filter)
                .hint_text(format!(
                    "{}  Filter objects",
                    crate::icons::MAGNIFYING_GLASS
                ))
                .desired_width(f32::INFINITY),
        );
    });
    ui.data_mut(|d| d.insert_temp(filter_id, filter.clone()));
    ui.separator();

    let mut roots: Vec<Entity> = world
        .query_filtered::<Entity, (With<SceneObject>, Without<ChildOf>)>()
        .iter(world)
        .collect();
    roots.sort_by_key(|e| e.index());
    let selection: Vec<EditorId> = world.resource::<Selection>().ids().to_vec();
    let mut order: Vec<EditorId> = Vec::new();

    // Entities the game spawned during the current session (removed on Stop).
    // Finding them walks every entity, and a game can have a hundred thousand:
    // refreshed twice a second, not every frame.
    let runtime: Vec<(Entity, String)> = {
        let stale = world.get_resource::<RuntimeListCache>().is_none_or(|c| {
            c.at.elapsed() > std::time::Duration::from_millis(500)
                || c.session != world.contains_resource::<crate::runtime_session::PlaySession>()
        });
        if stale {
            let all: Vec<Entity> = crate::runtime_session::runtime_spawned(world);
            // A set: a game can spawn tens of thousands of entities.
            let set: bevy::ecs::entity::EntityHashSet = all.iter().copied().collect();
            let v: Vec<Entity> = all
                .iter()
                .copied()
                .filter(|e| {
                    world
                        .get::<ChildOf>(*e)
                        .is_none_or(|p| !set.contains(&p.parent()))
                })
                .collect();
            let list = v
                .into_iter()
                .map(|e| {
                    (
                        e,
                        world
                            .get::<Name>(e)
                            .map(|n| n.to_string())
                            .unwrap_or_else(|| format!("Entity {e}")),
                    )
                })
                .collect();
            let session = world.contains_resource::<crate::runtime_session::PlaySession>();
            world.insert_resource(RuntimeListCache {
                at: std::time::Instant::now(),
                session,
                list,
            });
        }
        // (entities despawned since the last refresh drop out)
        world
            .resource::<RuntimeListCache>()
            .list
            .iter()
            .filter(|(e, _)| world.get_entity(*e).is_ok())
            .cloned()
            .collect()
    };
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if !runtime.is_empty() {
                let orange = crate::theme::warning();
                egui::CollapsingHeader::new(
                    RichText::new(format!("Runtime objects ({})", runtime.len())).color(orange),
                )
                .default_open(true)
                .show(ui, |ui| {
                    for (e, name) in runtime.iter().take(500) {
                        let r = ui.add(
                            egui::Button::selectable(
                                false,
                                RichText::new(format!("· {name}")).italics().color(orange),
                            )
                            .frame_when_inactive(false),
                        );
                        if r.on_hover_text(
                            "Spawned by the game during this session; removed on Stop",
                        )
                        .clicked()
                        {
                            actions.push(Action::InspectRuntime(*e));
                        }
                    }
                    if runtime.len() > 500 {
                        ui.weak(format!(
                            "… and {} more (see the Debugger tab)",
                            runtime.len() - 500
                        ));
                    }
                });
                ui.separator();
            }
            if filter.is_empty() {
                // One group per open scene (Unity-style scene headers).
                let scenes = world
                    .resource::<crate::multiscene::OpenScenes>()
                    .scenes
                    .clone();
                let (active, primary) = {
                    let s = world.resource::<crate::multiscene::OpenScenes>();
                    (s.active, s.primary())
                };
                for sc in &scenes {
                    let mine: Vec<Entity> = roots
                        .iter()
                        .copied()
                        .filter(|r| {
                            crate::multiscene::scene_of(world, *r).unwrap_or(primary) == sc.handle
                        })
                        .collect();
                    let header_id = ui.make_persistent_id(("scene_group", sc.handle));
                    let disabled = sc.hidden || sc.locked;
                    egui::collapsing_header::CollapsingState::load_with_default_open(
                        ui.ctx(),
                        header_id,
                        true,
                    )
                    .show_header(ui, |ui| {
                        let mut title =
                            RichText::new(format!("{}  {}", crate::icons::FILM_SLATE, sc.name()))
                                .strong();
                        if sc.handle == active && scenes.len() > 1 {
                            // (an underline would break at the icon)
                            title = title.color(crate::theme::accent());
                        }
                        let r = ui.label(title).on_hover_text(format!(
                            "{}{}\n{} root objects",
                            sc.path.display(),
                            if sc.handle == active {
                                "\n(active: new objects go here)"
                            } else {
                                ""
                            },
                            mine.len()
                        ));
                        if ui
                            .add(
                                egui::Button::new(if sc.hidden {
                                    crate::icons::EYE_SLASH
                                } else {
                                    crate::icons::EYE
                                })
                                .frame_when_inactive(false)
                                .small(),
                            )
                            .on_hover_text(if sc.hidden {
                                "Show this scene"
                            } else {
                                "Hide this scene"
                            })
                            .clicked()
                        {
                            actions.push(Action::SceneToggle(sc.handle, true));
                        }
                        if ui
                            .add(
                                egui::Button::new(if sc.locked {
                                    crate::icons::LOCK
                                } else {
                                    crate::icons::LOCK_OPEN
                                })
                                .frame_when_inactive(false)
                                .small(),
                            )
                            .on_hover_text(if sc.locked {
                                "Unlock this scene"
                            } else {
                                "Lock this scene"
                            })
                            .clicked()
                        {
                            actions.push(Action::SceneToggle(sc.handle, false));
                        }
                        r.context_menu(|ui| {
                            if ui
                                .add_enabled(
                                    sc.handle != active,
                                    egui::Button::new("Set Active Scene"),
                                )
                                .clicked()
                            {
                                actions.push(Action::SceneActive(sc.handle));
                                ui.close();
                            }
                            if ui.button("Move Selection Here").clicked() {
                                actions.push(Action::SceneMoveSelection(sc.handle));
                                ui.close();
                            }
                            if sc.handle != primary && ui.button("Unload Scene").clicked() {
                                actions.push(Action::SceneUnload(sc.handle));
                                ui.close();
                            }
                        });
                    })
                    .body(|ui| {
                        ui.add_enabled_ui(!disabled, |ui| {
                            for r in &mine {
                                draw_tree(world, ui, *r, &selection, &mut actions, 0, &mut order);
                            }
                            if mine.is_empty() {
                                ui.weak("(empty)");
                            }
                        });
                    });
                }
            } else {
                // Flat search results.
                let lower = filter.to_lowercase();
                let mut matches: Vec<Entity> = world
                    .query_filtered::<(Entity, &Name), With<SceneObject>>()
                    .iter(world)
                    .filter(|(_, n)| n.to_lowercase().contains(&lower))
                    .map(|(e, _)| e)
                    .collect();
                matches.sort_by_key(|e| e.index());
                for e in matches {
                    if skip_offscreen(world, ui, e, false, &mut order) {
                        continue;
                    }
                    if let Some(r) = row(world, e) {
                        draw_leaf(world, ui, &r, &selection, &mut actions, &mut order);
                    }
                }
            }
            // Empty area: drop here to unparent, right-click to create.
            let rest = ui.allocate_response(
                ui.available_size().max(egui::vec2(0.0, 40.0)),
                egui::Sense::click(),
            );
            if let Some(dragged) = rest.dnd_release_payload::<Entity>() {
                actions.push(Action::Reparent(*dragged, None));
            }
            if rest.clicked() {
                world.resource_mut::<Selection>().clear();
            }
            rest.context_menu(|ui| {
                let mut creates = Vec::new();
                crate::create::create_menu(ui, world, None, &mut creates);
                actions.extend(creates.into_iter().map(|(p, par)| Action::Create(p, par)));
            });
        });

    for a in actions {
        match a {
            Action::Select(id, shift, command) => {
                let mut sel = world.resource_mut::<Selection>();
                if command {
                    sel.toggle(id);
                } else if shift {
                    // Range select between the anchor and the clicked row, in visible order.
                    let anchor = sel.anchor;
                    let range = anchor.and_then(|a| {
                        let i = order.iter().position(|x| *x == a)?;
                        let j = order.iter().position(|x| *x == id)?;
                        Some(order[i.min(j)..=i.max(j)].to_vec())
                    });
                    match range {
                        Some(r) => {
                            let mut ids = r;
                            // Keep the clicked row as the active (primary) object.
                            ids.retain(|x| *x != id);
                            ids.push(id);
                            sel.set_many(ids);
                            sel.anchor = anchor;
                        }
                        None => sel.set(id),
                    }
                } else {
                    sel.set(id);
                }
            }
            Action::Focus(e) => focus_on(world, e),
            Action::Create(item, parent) => {
                crate::create::perform(world, item, parent);
            }
            Action::AddComponent(id, tid) => super::components::add_to_objects(world, &[id], tid),
            Action::Reparent(child, parent) => ops::reparent(world, child, parent),
            Action::Duplicate => ops::duplicate_selected(world),
            Action::Delete => ops::delete_selected(world),
            Action::InspectRuntime(e) => crate::runtime_session::inspect_entity(world, e),
            Action::SceneToggle(h, hide) => {
                let mut s = world.resource_mut::<crate::multiscene::OpenScenes>();
                if let Some(sc) = s.get_mut(h) {
                    if hide {
                        sc.hidden = !sc.hidden
                    } else {
                        sc.locked = !sc.locked
                    }
                }
                // Hidden/locked objects can't stay selected.
                let sel: Vec<EditorId> = world.resource::<Selection>().ids().to_vec();
                let keep: Vec<EditorId> = sel
                    .into_iter()
                    .filter(|id| {
                        find_by_id(world, *id)
                            .is_some_and(|e| crate::multiscene::is_editable(world, e))
                    })
                    .collect();
                world.resource_mut::<Selection>().set_many(keep);
            }
            Action::SceneActive(h) => {
                world.resource_mut::<crate::multiscene::OpenScenes>().active = h
            }
            Action::SceneMoveSelection(h) => {
                let ents = crate::ops::top_level(world, &selected_entities(world));
                crate::multiscene::move_to_scene(world, &ents, h);
            }
            Action::SceneUnload(h) => {
                crate::scene_ops::request(world, crate::scene_ops::SceneAction::Unload(h))
            }
            Action::SavePrefab(e) => {
                let path = crate::prefabs::default_prefab_path(world, e);
                ops::save_prefab(world, e, &path);
            }
            Action::Prefab(e, op) => {
                let r = match op {
                    PrefabOp::ApplyAll => crate::prefabs::apply_all(world, e),
                    PrefabOp::RevertAll => crate::prefabs::revert_all(world, e),
                    PrefabOp::Unpack => crate::prefabs::unpack(world, e),
                    PrefabOp::Edit => {
                        let path = crate::prefabs::instance_root(world, e)
                            .and_then(|root| {
                                world
                                    .get::<becy_runtime::prefab::PrefabInstance>(root)
                                    .map(|i| i.prefab)
                            })
                            .and_then(|id| {
                                world
                                    .get_resource::<crate::assets::AssetDatabase>()
                                    .and_then(|db| db.get(id).map(|r| db.abs_path(&r.path)))
                            });
                        match path {
                            Some(p) => {
                                crate::scene_ops::request(
                                    world,
                                    crate::scene_ops::SceneAction::EditPrefab(p),
                                );
                                Ok(())
                            }
                            None => Err("prefab asset not found".into()),
                        }
                    }
                };
                if let Err(e) = r {
                    world.resource::<ConsoleLog>().error(e);
                }
            }
        }
    }
}

fn has_scene_children(world: &World, e: Entity) -> bool {
    world
        .get::<Children>(e)
        .is_some_and(|c| c.iter().any(|c| world.get::<SceneObject>(c).is_some()))
}

/// The height one-line rows turned out to have: leaves, and collapsed parents.
fn row_height_id(parent: bool) -> egui::Id {
    egui::Id::new(("hierarchy_row_height", parent))
}

/// A leaf or collapsed parent scrolled out of view takes its space without being built (a
/// scene can have thousands of them). It stays in `order`, for range selection.
fn skip_offscreen(
    world: &World,
    ui: &mut Ui,
    e: Entity,
    parent: bool,
    order: &mut Vec<EditorId>,
) -> bool {
    let Some(height) = ui.data(|d| d.get_temp::<f32>(row_height_id(parent))) else {
        return false;
    };
    let top = ui.cursor().top();
    let clip = ui.clip_rect();
    // A margin keeps the neighbours of the view real.
    let margin = height * 2.0;
    if top + height >= clip.top() - margin && top <= clip.bottom() + margin {
        return false;
    }
    let Some(id) = world.get::<EditorId>(e) else {
        return false;
    };
    // The row being dragged must stay real, or the drag would end.
    if ui.ctx().is_being_dragged(drag_id(*id)) {
        return false;
    }
    order.push(*id);
    // `allocate_space` uses up one automatic id, as a drawn row does, so the
    // ids of the rows in view don't change while scrolling.
    ui.allocate_space(egui::vec2(ui.available_width(), height));
    true
}

fn drag_id(id: EditorId) -> egui::Id {
    egui::Id::new(("hier_drag", id))
}

fn draw_leaf(
    world: &World,
    ui: &mut Ui,
    r: &Row,
    selection: &[EditorId],
    actions: &mut Vec<Action>,
    order: &mut Vec<EditorId>,
) {
    let top = ui.cursor().top();
    draw_row(world, ui, r, selection, actions, false, order);
    let height = ui.cursor().top() - top - ui.spacing().item_spacing.y;
    if height > 0.0 {
        ui.data_mut(|d| d.insert_temp(row_height_id(false), height));
    }
}

fn draw_tree(
    world: &World,
    ui: &mut Ui,
    e: Entity,
    selection: &[EditorId],
    actions: &mut Vec<Action>,
    depth: usize,
    order: &mut Vec<EditorId>,
) {
    if !has_scene_children(world, e) {
        if !skip_offscreen(world, ui, e, false, order)
            && let Some(r) = row(world, e)
        {
            // Past the place of a parent's triangle, so siblings line up.
            let indent = ui.spacing().indent;
            let gap = ui.spacing().item_spacing.x;
            let top = ui.cursor().top();
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.add_space(indent);
                ui.spacing_mut().item_spacing.x = gap;
                // Left-aligned: a wide button centers its label in a row layout.
                ui.vertical(|ui| draw_row(world, ui, &r, selection, actions, false, order));
            });
            let height = ui.cursor().top() - top - ui.spacing().item_spacing.y;
            if height > 0.0 {
                ui.data_mut(|d| d.insert_temp(row_height_id(false), height));
            }
        }
        return;
    }
    let Some(eid) = world.get::<EditorId>(e).copied() else {
        return;
    };
    let id = ui.make_persistent_id(("hier", eid));
    let state =
        egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, depth < 2);
    let collapsed = !state.is_open() && state.openness(ui.ctx()) <= 0.0;
    if collapsed && skip_offscreen(world, ui, e, true, order) {
        return;
    }
    let Some(r) = row(world, e) else { return };
    let top = ui.cursor().top();
    let header = state.show_header(ui, |ui| {
        draw_row(world, ui, &r, selection, actions, true, order)
    });
    header.body(|ui| {
        for c in &r.children {
            draw_tree(world, ui, *c, selection, actions, depth + 1, order);
        }
    });
    if collapsed {
        let height = ui.cursor().top() - top - ui.spacing().item_spacing.y;
        // (clicked open this frame: the children were drawn as well)
        if height > 0.0
            && height < 48.0
            && !egui::collapsing_header::CollapsingState::load_with_default_open(
                ui.ctx(),
                id,
                depth < 2,
            )
            .is_open()
        {
            ui.data_mut(|d| d.insert_temp(row_height_id(true), height));
        }
    }
}

fn draw_row(
    world: &World,
    ui: &mut Ui,
    r: &Row,
    selection: &[EditorId],
    actions: &mut Vec<Action>,
    has_children: bool,
    order: &mut Vec<EditorId>,
) {
    order.push(r.id);
    let selected = selection.contains(&r.id);
    let drag_id = drag_id(r.id);
    let blue = super::reflect_ui::OVERRIDE_COLOR;
    // Coloured type icon + name (prefab rows keep the override blue).
    let (glyph, hue) = r.icon;
    let text_color = match r.prefab {
        PrefabRole::Root | PrefabRole::Linked => Some(blue),
        _ if selected => Some(ui.visuals().selection.stroke.color),
        _ => None,
    };
    let mut job = egui::text::LayoutJob::default();
    let font = egui::TextStyle::Body.resolve(ui.style());
    let base = text_color.unwrap_or(ui.visuals().text_color());
    if r.prefab == PrefabRole::Added {
        job.append(
            "+ ",
            0.0,
            egui::TextFormat::simple(font.clone(), crate::design::Tone::Success.color()),
        );
    }
    job.append(
        glyph,
        0.0,
        egui::TextFormat::simple(font.clone(), if selected { base } else { hue }),
    );
    let mut name_fmt = egui::TextFormat::simple(font, base);
    if r.prefab == PrefabRole::Root {
        name_fmt.font_id.size += 0.5;
    }
    job.append(&format!("  {}", r.name), 0.0, name_fmt);
    let inner = ui.dnd_drag_source(drag_id, r.entity, |ui| {
        // Leaf rows fill the width (easy to hit); rows with children sit in a
        // collapsing header, where a wide button would center its label.
        let w = if has_children {
            0.0
        } else {
            ui.available_width()
        };
        // One line per row: long names end in "…" (full name in the tooltip).
        ui.add(
            egui::Button::selectable(selected, job)
                .frame_when_inactive(false)
                .truncate()
                .min_size(egui::vec2(w, 20.0)),
        )
    });
    let resp = if r.name.chars().count() > 24 {
        inner.inner.on_hover_text(&r.name)
    } else {
        inner.inner
    };
    if resp.clicked() {
        let (shift, command) = ui.input(|i| (i.modifiers.shift, i.modifiers.command));
        actions.push(Action::Select(r.id, shift, command));
    }
    if resp.double_clicked() {
        actions.push(Action::Focus(r.entity));
    }
    // Drop another row onto this one → make it a child.
    let drop_zone = inner.response.union(resp.clone());
    if let Some(dragged) = drop_zone.dnd_hover_payload::<Entity>() {
        if *dragged != r.entity {
            ui.painter().rect_stroke(
                drop_zone.rect,
                2.0,
                (1.5, crate::theme::accent()),
                egui::StrokeKind::Outside,
            );
        }
    }
    if let Some(c) = drop_zone.dnd_release_payload::<super::components::ComponentDrag>() {
        actions.push(Action::AddComponent(r.id, c.0));
    }
    if let Some(dragged) = drop_zone.dnd_release_payload::<Entity>() {
        if *dragged != r.entity {
            actions.push(Action::Reparent(*dragged, Some(r.entity)));
        }
    }
    resp.context_menu(|ui| {
        if !selected {
            actions.push(Action::Select(r.id, false, false));
        }
        ui.menu_button("Create Child", |ui| {
            let mut creates = Vec::new();
            crate::create::create_menu(ui, world, Some(r.entity), &mut creates);
            actions.extend(creates.into_iter().map(|(p, par)| Action::Create(p, par)));
        });
        // The current shortcuts, not the default ones.
        let item = |text: &str, action: crate::keymap::EditorAction| {
            egui::Button::new(text).shortcut_text(
                world
                    .get_resource::<crate::keymap::Keymap>()
                    .and_then(|k| k.shortcut(action))
                    .map(|s| s.to_string())
                    .unwrap_or_default(),
            )
        };
        if ui
            .add(item("Duplicate", crate::keymap::EditorAction::Duplicate))
            .clicked()
        {
            actions.push(Action::Duplicate);
            ui.close();
        }
        if ui
            .add(item("Delete", crate::keymap::EditorAction::Delete))
            .clicked()
        {
            actions.push(Action::Delete);
            ui.close();
        }
        if ui.button("Unparent").clicked() {
            actions.push(Action::Reparent(r.entity, None));
            ui.close();
        }
        ui.separator();
        if ui
            .add(item("Focus", crate::keymap::EditorAction::Focus))
            .clicked()
        {
            actions.push(Action::Focus(r.entity));
            ui.close();
        }
        if r.prefab == PrefabRole::None || r.prefab == PrefabRole::Added {
            if ui
                .button("Create Prefab")
                .on_hover_text("Save as a prefab asset and link this object to it")
                .clicked()
            {
                actions.push(Action::SavePrefab(r.entity));
                ui.close();
            }
        } else {
            ui.label(RichText::new("Prefab").weak());
            if ui.button("Apply All Overrides").clicked() {
                actions.push(Action::Prefab(r.entity, PrefabOp::ApplyAll));
                ui.close();
            }
            if ui.button("Revert All Overrides").clicked() {
                actions.push(Action::Prefab(r.entity, PrefabOp::RevertAll));
                ui.close();
            }
            if ui.button("Edit Prefab").clicked() {
                actions.push(Action::Prefab(r.entity, PrefabOp::Edit));
                ui.close();
            }
            if ui
                .button("Create Variant from Instance")
                .on_hover_text("New prefab based on this instance (keeps the link to the original)")
                .clicked()
            {
                actions.push(Action::SavePrefab(r.entity));
                ui.close();
            }
            if ui.button("Unpack").clicked() {
                actions.push(Action::Prefab(r.entity, PrefabOp::Unpack));
                ui.close();
            }
        }
    });
}

/// The Hierarchy's list of runtime objects, refreshed twice a second.
#[derive(Resource)]
struct RuntimeListCache {
    at: std::time::Instant,
    session: bool,
    list: Vec<(Entity, String)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A row that is skipped must use up as many automatic ids as a drawn one,
    /// or the widgets in view would change identity (and lose hover, presses
    /// and drags) whenever the list scrolls.
    #[test]
    fn skipped_and_drawn_rows_use_the_same_ids() {
        let ctx = egui::Context::default();
        let draw: [fn(&mut Ui); 3] = [
            |ui| {
                ui.allocate_space(egui::vec2(10.0, 20.0));
            },
            |ui| {
                ui.dnd_drag_source(egui::Id::new("leaf"), 1u8, |ui| {
                    ui.add(egui::Button::selectable(false, "leaf").truncate())
                });
            },
            |ui| {
                let state = egui::collapsing_header::CollapsingState::load_with_default_open(
                    ui.ctx(),
                    egui::Id::new("parent"),
                    false,
                );
                state
                    .show_header(ui, |ui| {
                        ui.dnd_drag_source(egui::Id::new("p"), 1u8, |ui| ui.button("parent"))
                    })
                    .body(|ui| {
                        ui.label("child");
                    });
            },
        ];
        let mut after = Vec::new();
        for f in draw {
            let mut out = ctx.run_ui(Default::default(), |ui| {
                ui.scope_builder(egui::UiBuilder::new().id(egui::Id::new("list")), |ui| {
                    f(ui);
                    after.push(ui.next_auto_id());
                });
            });
            out.textures_delta.clear();
        }
        assert!(after.windows(2).all(|w| w[0] == w[1]), "{after:?}");
    }
}
