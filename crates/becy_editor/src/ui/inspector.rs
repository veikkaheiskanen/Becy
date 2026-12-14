//! Inspector: lists the selected entity's reflected components and edits them.
//!
//! Edits are made on a *clone* of the component, then written back through
//! `ReflectComponent`. That lets us snapshot the scene for undo *before* the
//! world changes, and propagate only the changed fields to other selected
//! entities (multi-object editing).

use super::reflect_ui::{ReflectCx, default_value, edit};
use crate::history::{self, SetComponent};
use crate::ops;
use crate::state::*;
use becy_runtime::prelude::*;
use bevy::ecs::component::ComponentId;
use bevy::prelude::*;
use bevy::reflect::{ReflectRef, TypeRegistry};
use bevy_egui::egui::{self, RichText, Ui};
use std::any::TypeId;

/// Components the inspector manages itself or that are pure engine plumbing.
fn hidden_types() -> Vec<TypeId> {
    vec![
        TypeId::of::<SceneObject>(),
        TypeId::of::<EditorId>(),
        TypeId::of::<Name>(),
        TypeId::of::<ChildOf>(),
        TypeId::of::<Children>(),
        TypeId::of::<GlobalTransform>(),
        TypeId::of::<InheritedVisibility>(),
        TypeId::of::<ViewVisibility>(),
        TypeId::of::<Visibility>(),
        // Prefab plumbing: presented by the prefab bar instead.
        TypeId::of::<becy_runtime::prefab::PrefabInstance>(),
        TypeId::of::<becy_runtime::prefab::PrefabLink>(),
        TypeId::of::<crate::multiscene::SceneMember>(),
    ]
}

/// Derived/runtime components: shown read-only and greyed when "Show engine
/// components" is ticked, never offered in Add Component.
fn derived_types() -> Vec<TypeId> {
    vec![
        TypeId::of::<Mesh3d>(),
        TypeId::of::<MeshMaterial3d<StandardMaterial>>(),
        TypeId::of::<MeshMaterial3d<becy_runtime::shader_graph::GraphMaterial>>(),
        TypeId::of::<PointLight>(),
        TypeId::of::<DirectionalLight>(),
        TypeId::of::<SpotLight>(),
        TypeId::of::<Camera>(),
        TypeId::of::<Camera3d>(),
        TypeId::of::<Projection>(),
        TypeId::of::<bevy::camera::primitives::Aabb>(),
        TypeId::of::<bevy::camera::visibility::VisibilityClass>(),
        TypeId::of::<bevy::transform::components::TransformTreeChanged>(),
        // Set from the scene environment (edit it in the Scene panel).
        TypeId::of::<bevy::core_pipeline::tonemapping::Tonemapping>(),
        TypeId::of::<bevy::core_pipeline::tonemapping::DebandDither>(),
        TypeId::of::<bevy::render::view::ColorGrading>(),
        TypeId::of::<bevy::camera::Exposure>(),
        TypeId::of::<bevy::camera::Hdr>(),
        TypeId::of::<bevy::pbr::DistanceFog>(),
        TypeId::of::<bevy::post_process::bloom::Bloom>(),
    ]
}

enum Action {
    PrefabRevert(String, String),
    PrefabApply(String, String),
    PrefabApplyAll,
    PrefabRevertAll,
    PrefabUnpack,
    PrefabRestoreObject(EditorId),
    SelectAsset(becy_runtime::AssetUuid),
    SelectAllWith(TypeId),
    OpenSource(String),
    EditPrefab(becy_runtime::AssetUuid),
    Remove(TypeId),
    Reset(TypeId),
    Copy(TypeId),
    Paste(TypeId),
    Add(TypeId),
    ExtractMaterial,
    FitCollider,
    OpenAnimator,
    PreviewAudio,
    StopAudio,
    RestartParticles,
    BakeNav,
}

/// Scene objects with their stable ids, for object-reference pickers.
pub fn scene_objects(world: &mut World) -> Vec<(Entity, EditorId, String)> {
    let mut v: Vec<_> = world
        .query_filtered::<(Entity, &EditorId, Option<&Name>), With<SceneObject>>()
        .iter(world)
        .map(|(e, id, n)| {
            (
                e,
                *id,
                n.map(|n| n.to_string()).unwrap_or_else(|| format!("{e}")),
            )
        })
        .collect();
    v.sort_by(|a, b| a.2.cmp(&b.2));
    v
}

pub fn scene_entity_names(world: &mut World) -> Vec<(Entity, String)> {
    let mut v: Vec<(Entity, String)> = world
        .query_filtered::<(Entity, Option<&Name>), With<SceneObject>>()
        .iter(world)
        .map(|(e, n)| {
            (
                e,
                n.map(|n| n.to_string()).unwrap_or_else(|| format!("{e}")),
            )
        })
        .collect();
    v.sort_by(|a, b| a.1.cmp(&b.1));
    v
}

/// Asset list for asset pickers.
pub fn asset_entries(world: &World) -> Vec<super::reflect_ui::AssetEntry> {
    let Some(db) = world.get_resource::<crate::assets::AssetDatabase>() else {
        return Vec::new();
    };
    let mut v: Vec<_> = db
        .records()
        .map(|r| super::reflect_ui::AssetEntry {
            id: r.uuid,
            name: r.file_name().to_string(),
            path: r.path.clone(),
            kind: r.kind,
        })
        .collect();
    v.sort_by(|a, b| a.path.cmp(&b.path));
    v
}

/// What the Inspector's pickers offer. Building it copies and sorts the name
/// of everything in the scene and project, so it is kept between frames: until
/// the object count, the selection or the asset database changes, and at most
/// a quarter of a second (renames).
#[derive(Resource)]
struct PickerCache(std::sync::Arc<PickerLists>);

struct PickerLists {
    key: (usize, Option<EditorId>, u64),
    at: std::time::Instant,
    names: Vec<(Entity, String)>,
    objects: Vec<(Entity, EditorId, String)>,
    assets: Vec<super::reflect_ui::AssetEntry>,
}

fn picker_lists(world: &mut World) -> std::sync::Arc<PickerLists> {
    let key = (
        crate::commands::count_with(world, TypeId::of::<SceneObject>()),
        world.resource::<Selection>().primary(),
        world
            .get_resource::<crate::assets::AssetDatabase>()
            .map_or(0, |db| db.revision),
    );
    if let Some(c) = world.get_resource::<PickerCache>()
        && c.0.key == key
        && c.0.at.elapsed() < std::time::Duration::from_millis(250)
        // Undo and Stop respawn objects: same count, other entities.
        && c.0.names.first().is_none_or(|(e, _)| world.get_entity(*e).is_ok())
    {
        return c.0.clone();
    }
    let lists = std::sync::Arc::new(PickerLists {
        key,
        at: std::time::Instant::now(),
        names: scene_entity_names(world),
        objects: scene_objects(world),
        assets: asset_entries(world),
    });
    world.insert_resource(PickerCache(lists.clone()));
    lists
}

pub fn inspector_ui(world: &mut World, ui: &mut Ui) {
    let Some(entity) = primary_entity(world) else {
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| scene_panel(world, ui));
        return;
    };
    let others: Vec<Entity> = selected_entities(world)
        .into_iter()
        .filter(|e| *e != entity)
        .collect();
    let registry_arc = world.resource::<AppTypeRegistry>().clone();
    let registry = registry_arc.read();
    let lists = picker_lists(world);
    let PickerLists {
        names,
        objects,
        assets,
        ..
    } = &*lists;
    let custom = world
        .get_resource::<super::custom::InspectorRegistry>()
        .cloned();
    let layers = super::reflect_ui::project_layer_names(world);
    let cx = ReflectCx {
        custom: custom.as_ref(),
        objects,
        layer_names: &layers,
        ..ReflectCx::new(&registry, names, assets)
    };
    let id_base = egui::Id::new(("inspector", entity));

    // ---------- header: active, name, id
    ui.horizontal(|ui| {
        let visible = world
            .get::<Visibility>(entity)
            .is_none_or(|v| *v != Visibility::Hidden);
        let mut active = visible;
        if ui
            .scope(|ui| {
                // Its slot is as wide as the box, so it starts at the panel's edge.
                ui.spacing_mut().interact_size = egui::Vec2::splat(ui.spacing().icon_width);
                ui.add(egui::Checkbox::without_text(&mut active))
            })
            .inner
            .on_hover_text("Visible")
            .changed()
        {
            let v = if active {
                Visibility::Inherited
            } else {
                Visibility::Hidden
            };
            history::begin(world, "Toggle visibility");
            for e in std::iter::once(entity).chain(others.iter().copied()) {
                set_value(world, e, TypeId::of::<Visibility>(), Box::new(v), false);
            }
            history::commit(world);
        }
        let mut name = world
            .get::<Name>(entity)
            .map(|n| n.to_string())
            .unwrap_or_default();
        let resp = ui.add(
            egui::TextEdit::singleline(&mut name)
                .font(egui::TextStyle::Heading)
                .desired_width(f32::INFINITY),
        );
        if resp.changed() {
            set_value(
                world,
                entity,
                TypeId::of::<Name>(),
                Box::new(Name::new(name)),
                true,
            );
        }
    });
    if let Some(id) = world.get::<EditorId>(entity) {
        let uuid = id.uuid();
        ui.horizontal(|ui| {
            ui.weak(format!("ID {}", &uuid.to_string()[..8]))
                .on_hover_text(uuid.to_string());
            if !others.is_empty() {
                ui.label(
                    RichText::new(format!("+{} more selected", others.len()))
                        .color(crate::theme::info()),
                );
            }
            if !ops::is_editing(world) {
                ui.label(
                    RichText::new("LIVE: changes revert on Stop").color(crate::theme::warning()),
                );
            }
        });
    }
    if let Some(mut tags) = world.get::<Tags>(entity).map(|t| t.0.clone()) {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("{}  Tags", crate::icons::TAG))
                    .color(crate::design::surfaces_of(ui).text_weak),
            )
            .on_hover_text("Gameplay code finds objects by tag (e.g. AI targets use \"player\")");
            if crate::design::tag_chips(ui, &mut tags, egui::Id::new(("tags", entity))) {
                set_value(
                    world,
                    entity,
                    TypeId::of::<Tags>(),
                    Box::new(Tags(tags)),
                    true,
                );
            }
        });
    }

    if !crate::multiscene::is_editable(world, entity) {
        ui.colored_label(
            crate::theme::warning(),
            format!(
                "{i_lock}  This object's scene is locked or hidden",
                i_lock = crate::icons::LOCK
            ),
        );
        return;
    }
    // ---------- prefab instance bar
    let mut actions = Vec::new();
    let prefab = prefab_bar(world, ui, entity, &mut actions);

    // ---------- search + options
    let search_id = id_base.with("search");
    let mut search: String = ui
        .data(|d| d.get_temp(egui::Id::new("inspector_search")))
        .unwrap_or_default();
    let mut show_engine: bool = ui
        .data(|d| d.get_temp(egui::Id::new("inspector_engine")))
        .unwrap_or(false);
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut search)
                .hint_text(format!(
                    "{i_magnifying_glass}  Filter components",
                    i_magnifying_glass = crate::icons::MAGNIFYING_GLASS
                ))
                .id(search_id)
                .desired_width(150.0),
        );
        ui.checkbox(&mut show_engine, "Engine")
            .on_hover_text("Show derived/engine components");
    });
    ui.data_mut(|d| {
        d.insert_temp(egui::Id::new("inspector_search"), search.clone());
        d.insert_temp(egui::Id::new("inspector_engine"), show_engine);
    });
    ui.separator();

    // ---------- components
    let hidden = hidden_types();
    let derived = derived_types();
    let components: Vec<(ComponentId, Option<TypeId>, String, bool)> =
        match world.inspect_entity(entity) {
            Ok(it) => it
                .map(|(cid, info)| (cid, info.type_id(), info.name().to_string(), info.mutable()))
                .collect(),
            Err(_) => return,
        };
    let mut unreflected = Vec::new();

    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        // Order: Transform first, then authoring components, then the rest.
        let mut sorted = components.clone();
        sorted.sort_by_key(|(_, t, name, _)| {
            let rank = if *t == Some(TypeId::of::<Transform>()) { 0 } else if name.starts_with("becy_runtime") { 1 } else if name.starts_with("bevy") { 3 } else { 2 };
            (rank, name.rsplit("::").next().unwrap_or("").to_string())
        });
        for (_cid, type_id, type_name, mutable) in sorted {
            let Some(type_id) = type_id else { continue };
            if hidden.contains(&type_id) {
                continue;
            }
            let is_derived = derived.contains(&type_id);
            let Some(reg) = registry.get(type_id) else {
                unreflected.push(type_name);
                continue;
            };
            let Some(rc) = reg.data::<ReflectComponent>() else {
                unreflected.push(type_name);
                continue;
            };
            let short = becy_runtime::inspect::display_name(reg.type_info());
            // Components Bevy derives every frame (not saved with the scene) are
            // plumbing; shown only with the "Engine" toggle.
            let engine = !becy_runtime::persistence_filter().is_allowed_by_id(type_id);
            if (is_derived || engine) && !show_engine {
                continue;
            }
            if !search.is_empty() && !short.to_lowercase().contains(&search.to_lowercase()) {
                continue;
            }
            let Some(current) = rc.reflect(world.entity(entity)) else { continue };
            let Ok(mut edited) = current.reflect_clone() else {
                ui.collapsing(&short, |ui| { ui.weak("(not clonable — read only)"); ui.label(format!("{current:?}")); });
                continue;
            };
            let original = current.reflect_clone().ok();
            let header_id = id_base.with(type_id);
            let mut changed = false;
            // Prefab overrides on this component (paths), and whether it was added.
            let type_path = reg.type_info().type_path().to_string();
            let paths: Vec<String> = prefab
                .as_ref()
                .map(|p| p.overrides.iter().filter(|o| o.source == p.source && o.component == type_path).map(|o| o.path.clone()).collect())
                .unwrap_or_default();
            let added = prefab.as_ref().is_some_and(|p| !p.content_has(&type_path)) && paths.iter().any(|p| p.is_empty());
            *cx.overrides.borrow_mut() = paths.clone();
            cx.path.borrow_mut().clear();
            // The component's default: changed fields get a dot and a reset.
            *cx.defaults.borrow_mut() = default_value(&registry, type_id);
            let header = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), header_id, true);
            let (comp_icon, comp_hue) = crate::icons::component(&type_path, None);
            let sf = crate::design::surfaces_of(ui);
            // Each component is a card: icon + title + inline actions, body below.
            egui::Frame::new()
                .fill(sf.raised)
                .stroke(egui::Stroke::new(1.0, sf.border))
                .corner_radius(egui::CornerRadius::same(crate::design::radius::MD))
                .inner_margin(egui::Margin::symmetric(8, 6))
                .show(ui, |ui| {
            ui.set_width(ui.available_width());
            header
                .show_header(ui, |ui| {
                    ui.label(RichText::new(comp_icon).color(if is_derived { sf.text_weak } else { comp_hue }).size(15.0));
                    let mut title = if is_derived { RichText::new(&short).weak() } else { RichText::new(&short).strong() };
                    if !paths.is_empty() {
                        title = title.color(super::reflect_ui::OVERRIDE_COLOR);
                    }
                    if added {
                        ui.label(RichText::new("+").color(super::reflect_ui::OVERRIDE_COLOR).strong()).on_hover_text("Added on this prefab instance");
                    }
                    // The title gives way to the inline actions on the right
                    // (cut with "…" in a narrow Inspector, full name on hover).
                    // (The actions' width is last frame's measurement.)
                    let actions_w_id = header_id.with("actions_w");
                    let actions_w: f32 = ui.ctx().data(|d| d.get_temp(actions_w_id)).unwrap_or(140.0);
                    ui.scope(|ui| {
                        ui.set_max_width((ui.available_width() - actions_w - 8.0).max(40.0));
                        ui.add(egui::Label::new(title).truncate()).on_hover_text(&type_name);
                    });
                    let actions_rect = ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        // Quiet until pointed at: four boxes on every card outshout the values.
                        ui.spacing_mut().item_spacing.x = 2.0;
                        ui.spacing_mut().button_padding.x = 4.0;
                        ui.visuals_mut().widgets.inactive.weak_bg_fill = egui::Color32::TRANSPARENT;
                        if type_id == TypeId::of::<becy_runtime::navigation::NavMeshSurface>() && ui.small_button("Bake").on_hover_text("Bake the walkable area now").clicked() {
                            actions.push(Action::BakeNav);
                        }
                        if type_id == TypeId::of::<becy_runtime::vfx::ParticleEmitter>() && ui.small_button(crate::icons::ARROW_COUNTER_CLOCKWISE).on_hover_text("Restart the particle system").clicked() {
                            actions.push(Action::RestartParticles);
                        }
                        if type_id == TypeId::of::<becy_runtime::audio::AudioEmitter>() {
                            let playing = crate::audio_edit::previewing(world) == world.get::<EditorId>(entity).map(|id| crate::audio_edit::PreviewSource::Object(*id));
                            if playing {
                                if ui.small_button(crate::icons::STOP).on_hover_text("Stop preview").clicked() { actions.push(Action::StopAudio); }
                            } else if ui.small_button(crate::icons::PLAY).on_hover_text("Preview this sound (volume, pitch, loop and bus as set; 2D)").clicked() {
                                actions.push(Action::PreviewAudio);
                            }
                        }
                        // Common actions inline (no context menu needed).
                        if !is_derived {
                            use crate::design::{Tip, TipExt};
                            if ui.small_button(crate::icons::CLIPBOARD).tip(Tip::new("Paste Values").desc(format!("Replace this {short}'s values with the copied ones."))).clicked() {
                                actions.push(Action::Paste(type_id));
                            }
                            if ui.small_button(crate::icons::COPY).tip(Tip::new("Copy Values").desc(format!("Copy this {short} to paste onto another object."))).clicked() {
                                actions.push(Action::Copy(type_id));
                            }
                            if ui.small_button(crate::icons::ARROW_COUNTER_CLOCKWISE).tip(Tip::new("Reset").desc(format!("Set every {short} field back to its default (undoable)."))).clicked() {
                                actions.push(Action::Reset(type_id));
                            }
                        }
                        ui.menu_button(crate::icons::DOTS_THREE_VERTICAL, |ui| {
                            if !paths.is_empty() {
                                let what = if added { "Remove (revert to prefab)" } else { "Revert component to prefab" };
                                if ui.button(what).clicked() { actions.push(Action::PrefabRevert(type_path.clone(), String::new())); ui.close(); }
                                if ui.button("Apply component to prefab").clicked() { actions.push(Action::PrefabApply(type_path.clone(), String::new())); ui.close(); }
                                ui.separator();
                            }
                            if type_id == TypeId::of::<SimpleMaterial>() && ui.button("Extract to Material Asset").on_hover_text("Save this material as a .mat.ron asset and use it from there (shareable)").clicked() { actions.push(Action::ExtractMaterial); ui.close(); }
                            if type_id == TypeId::of::<becy_runtime::MaterialRef>() {
                                if let Some(m) = world.get::<becy_runtime::MaterialRef>(entity).filter(|m| !m.material.is_nil()) {
                                    if ui.button("Edit material asset").clicked() { actions.push(Action::SelectAsset(m.material)); ui.close(); }
                                }
                            }
                            if type_id == TypeId::of::<becy_runtime::animation::Animator>() && ui.button("Open state machine").clicked() { actions.push(Action::OpenAnimator); ui.close(); }
                            if type_id == TypeId::of::<becy_runtime::prelude::PhysicsCollider>() && ui.button("Fit to Mesh").on_hover_text("Size the collider to the object's mesh (or model)").clicked() { actions.push(Action::FitCollider); ui.close(); }
                            if ui.button("Reset to default").clicked() { actions.push(Action::Reset(type_id)); ui.close(); }
                            if ui.button("Copy values").clicked() { actions.push(Action::Copy(type_id)); ui.close(); }
                            if ui.button("Paste values").clicked() { actions.push(Action::Paste(type_id)); ui.close(); }
                            ui.separator();
                            if ui.button("Remove component").clicked() { actions.push(Action::Remove(type_id)); ui.close(); }
                            ui.separator();
                            if ui.button("Select all with this component").clicked() { actions.push(Action::SelectAllWith(type_id)); ui.close(); }
                            if crate::rust::source_location(world, &type_path).is_some() && ui.button("Open source").clicked() { actions.push(Action::OpenSource(type_path.clone())); ui.close(); }
                        });
                    });
                    ui.ctx().data_mut(|d| d.insert_temp(actions_w_id, actions_rect.response.rect.width()));
                })
                // Unindented: the card already frames it, and both sides stay even.
                .body_unindented(|ui| {
                    // As wide as the card, whatever is in it: a row that doesn't
                    // fit is cut instead of pushing the card out of the panel.
                    let room = ui.available_rect_before_wrap();
                    let mut body = ui.new_child(egui::UiBuilder::new().id_salt("card_body").max_rect(room).layout(egui::Layout::top_down(egui::Align::Min)));
                    let clip = body.clip_rect();
                    body.set_clip_rect(egui::Rect::from_x_y_ranges((room.left() - 6.0)..=(room.right() + 4.0), clip.y_range()).intersect(clip));
                    body.add_enabled_ui(!is_derived, |ui| {
                        changed = edit(ui, edited.as_partial_reflect_mut(), &cx, header_id);
                    });
                    ui.allocate_space(egui::vec2(room.width(), body.min_rect().height()));
                });
                });
            ui.add_space(crate::design::space::SM);
            if let Some((path, act)) = cx.field_action.borrow_mut().take() {
                actions.push(match act {
                    super::reflect_ui::FieldAction::Revert => Action::PrefabRevert(type_path.clone(), path),
                    super::reflect_ui::FieldAction::Apply => Action::PrefabApply(type_path.clone(), path),
                });
            }
            if changed {
                let _ = (rc, mutable, &short);
                // Multi-object editing: other objects receive only the fields
                // that changed, computed before anything is written.
                let mut others_values = Vec::new();
                if let Some(original) = &original {
                    for other in &others {
                        if let Some(v) = changed_fields_applied(world, *other, type_id, original.as_partial_reflect(), edited.as_partial_reflect()) {
                            others_values.push((*other, v));
                        }
                    }
                }
                set_value(world, entity, type_id, edited.into_partial_reflect(), true);
                for (other, v) in others_values {
                    set_value(world, other, type_id, v, true);
                }
            }
        }

        // Components the prefab has but this instance object removed.
        if let Some(p) = &prefab {
            for rc in p.removed_components.iter().filter(|c| c.source == p.source) {
                ui.horizontal(|ui| {
                    let short = rc.component.rsplit("::").next().unwrap_or(&rc.component);
                    ui.label(RichText::new(format!("− {short}")).color(super::reflect_ui::OVERRIDE_COLOR).strikethrough())
                        .on_hover_text("Removed on this prefab instance");
                    if ui.small_button("Restore").clicked() {
                        actions.push(Action::PrefabRevert(rc.component.clone(), String::new()));
                    }
                });
            }
        }

        if !unreflected.is_empty() && show_engine {
            ui.separator();
            ui.weak("Not reflected (read-only):");
            for n in &unreflected {
                ui.weak(format!("  {}", n.rsplit("::").next().unwrap_or(n)));
            }
        }

        ui.add_space(8.0);
        ui.vertical_centered(|ui| add_component_menu(ui, world, &registry, &components, &mut actions));
        // Drop a component from the library anywhere below to add it.
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 60.0_f32.max(ui.available_height())), egui::Sense::hover());
        if let Some(c) = resp.dnd_release_payload::<super::components::ComponentDrag>() {
            actions.push(Action::Add(c.0));
        }
        if resp.dnd_hover_payload::<super::components::ComponentDrag>().is_some() {
            ui.painter().rect_stroke(rect.shrink(4.0), 4.0, (1.5, crate::theme::accent()), egui::StrokeKind::Inside);
            ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, "Drop to add component", egui::FontId::proportional(13.0), crate::theme::accent());
        }
    });

    drop(cx);
    for action in actions {
        run_action(world, entity, &others, action, &registry);
    }
}

/// Issue a [`SetComponent`] command. `gesture` merges continuous edits
/// (slider drags, typing) into one undo step.
fn set_value(
    world: &mut World,
    entity: Entity,
    type_id: TypeId,
    value: Box<dyn PartialReflect>,
    gesture: bool,
) {
    let Some(id) = world.get::<EditorId>(entity).copied() else {
        return;
    };
    match SetComponent::new(world, id, type_id, Some(value)) {
        Ok(cmd) => {
            let _ = if gesture {
                history::execute_gesture(world, cmd)
            } else {
                history::execute(world, cmd)
            };
        }
        Err(e) => world.resource::<ConsoleLog>().error(e),
    }
}

/// For multi-edit: take `target`'s current value and copy over only the
/// top-level fields that differ between `original` and `edited`.
fn changed_fields_applied(
    world: &World,
    target: Entity,
    type_id: TypeId,
    original: &dyn PartialReflect,
    edited: &dyn PartialReflect,
) -> Option<Box<dyn PartialReflect>> {
    let mut value = history::read_component(world, target, type_id)?;
    let (ReflectRef::Struct(orig), ReflectRef::Struct(new)) =
        (original.reflect_ref(), edited.reflect_ref())
    else {
        // Not a struct: the whole value is the "field".
        return edited
            .reflect_clone()
            .ok()
            .map(|v| v.into_partial_reflect());
    };
    if let bevy::reflect::ReflectMut::Struct(target_struct) = value.reflect_mut() {
        for i in 0..new.field_len() {
            let (Some(a), Some(b)) = (orig.field_at(i), new.field_at(i)) else {
                continue;
            };
            if a.reflect_partial_eq(b) != Some(true) {
                if let Some(f) = target_struct.field_at_mut(i) {
                    let _ = f.try_apply(b);
                }
            }
        }
    }
    Some(value)
}

fn add_component_menu(
    ui: &mut Ui,
    world: &World,
    _registry: &TypeRegistry,
    present: &[(ComponentId, Option<TypeId>, String, bool)],
    actions: &mut Vec<Action>,
) {
    let present: Vec<TypeId> = present.iter().filter_map(|c| c.1).collect();
    let add_resp = ui.menu_button(
        RichText::new(format!("{}  Add Component", crate::icons::PLUS)).strong(),
        |ui| {
            let filter_id = egui::Id::new("add_component_filter");
            let mut filter: String = ui.data(|d| d.get_temp(filter_id)).unwrap_or_default();
            ui.add(
                egui::TextEdit::singleline(&mut filter).hint_text("Search name, category or docs…"),
            );
            ui.data_mut(|d| d.insert_temp(filter_id, filter.clone()));
            let q = filter.to_lowercase();
            // The same catalog as the Components panel (categories + doc summaries).
            let lib: Vec<super::components::ComponentInfo> = super::components::library(world)
                .into_iter()
                .filter(|c| !present.contains(&c.type_id))
                .filter(|c| {
                    q.is_empty()
                        || c.name.to_lowercase().contains(&q)
                        || c.category.to_lowercase().contains(&q)
                        || c.docs
                            .as_ref()
                            .is_some_and(|d| d.to_lowercase().contains(&q))
                })
                .collect();
            egui::ScrollArea::vertical()
                .max_height(360.0)
                .show(ui, |ui| {
                    let mut last_cat = String::new();
                    for c in lib {
                        if c.category != last_cat {
                            ui.label(RichText::new(&c.category).small().weak());
                            last_cat = c.category.clone();
                        }
                        let mut r = ui.button(&c.name);
                        if let Some(s) = &c.summary {
                            r = r.on_hover_text(s);
                        }
                        if r.clicked() {
                            actions.push(Action::Add(c.type_id));
                            ui.close();
                        }
                    }
                });
        },
    );
    crate::guide::anchor(
        ui.ctx(),
        crate::guide::anchors::ADD_COMPONENT,
        add_resp.response.rect,
    );
}

/// Shown when nothing is selected: the open scene's metadata and stats.
fn scene_panel(world: &mut World, ui: &mut Ui) {
    let (path, dirty, prefab_mode) = {
        let d = world.resource::<EditorDocument>();
        (d.scene_path.clone(), d.dirty, d.return_to.is_some())
    };
    // Nothing selected: say so first, then show the scene's own settings.
    {
        let objects = world
            .query_filtered::<(), With<SceneObject>>()
            .iter(world)
            .count();
        let mut select = false;
        crate::design::card(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(crate::icons::CURSOR_CLICK).size(crate::design::font::HEADING).color(crate::design::Tone::Neutral.color()));
                ui.vertical(|ui| {
                    ui.label(RichText::new("Nothing Selected").strong().size(crate::design::font::EMPHASIS));
                    ui.label(
                        RichText::new("Select an entity in the Scene or Hierarchy to inspect its components and properties. Below: this scene's settings.")
                            .size(crate::design::font::SMALL)
                            .color(crate::design::surfaces_of(ui).text_weak),
                    );
                    if objects > 0 && crate::design::secondary_button(ui, "Select Entity").clicked() {
                        select = true;
                    }
                });
            });
        });
        if select {
            crate::ui::empty::select_first(world);
        }
        ui.add_space(crate::design::space::SM);
    }
    ui.label(
        RichText::new(if prefab_mode {
            "Prefab".to_string()
        } else {
            format!(
                "{i_film_slate}  Scene",
                i_film_slate = crate::icons::FILM_SLATE
            )
        })
        .strong(),
    );
    ui.weak(format!(
        "{}{}",
        path.file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default(),
        if dirty { " • unsaved" } else { "" }
    ));
    ui.separator();
    let mut meta = world
        .get_resource::<becy_runtime::SceneMetadata>()
        .cloned()
        .unwrap_or_default();
    let mut changed = false;
    egui::Grid::new("scene_meta").num_columns(2).show(ui, |ui| {
        ui.label("Title");
        changed |= ui.text_edit_singleline(&mut meta.title).changed();
        ui.end_row();
        ui.label("Description");
        changed |= ui
            .add(egui::TextEdit::multiline(&mut meta.description).desired_rows(3))
            .changed();
        ui.end_row();
        if !meta.editor_version.is_empty() {
            ui.label("Saved by");
            ui.weak(format!("Becy {}", meta.editor_version));
            ui.end_row();
        }
    });
    if changed {
        world.insert_resource(meta);
        world.resource_mut::<EditorDocument>().dirty = true;
    }
    ui.separator();
    crate::lighting::environment_ui(world, ui);
    crate::physics::settings_ui(world, ui);
    crate::audio_edit::mixer_ui(world, ui);
    ui.separator();
    let objects = world
        .query_filtered::<(), With<SceneObject>>()
        .iter(world)
        .count();
    let instances = world
        .query_filtered::<Entity, With<becy_runtime::prefab::PrefabInstance>>()
        .iter(world)
        .filter(|e| becy_runtime::prefab::is_active_root(world, *e))
        .count();
    ui.label(format!("{objects} objects · {instances} prefab instances"));
}

/// What the Inspector needs to know about the selected object's prefab instance.
struct PrefabView {
    source: EditorId,
    overrides: Vec<becy_runtime::prefab::PropertyOverride>,
    removed_components: Vec<becy_runtime::prefab::ComponentRef>,
    content_components: Vec<String>,
}

impl PrefabView {
    fn content_has(&self, type_path: &str) -> bool {
        self.content_components.iter().any(|c| c == type_path)
    }
}

fn prefab_bar(
    world: &mut World,
    ui: &mut Ui,
    entity: Entity,
    actions: &mut Vec<Action>,
) -> Option<PrefabView> {
    use becy_runtime::prefab::{PrefabInstance, PrefabLink, content_name};
    let root = crate::prefabs::instance_root(world, entity)?;
    let prefab_id = world.get::<PrefabInstance>(root)?.prefab;
    let source = world.get::<PrefabLink>(entity).map(|l| l.source);
    let status = crate::prefabs::instance_status(world, entity);
    let name = world
        .get_resource::<crate::assets::AssetDatabase>()
        .and_then(|db| db.get(prefab_id).map(|r| r.file_name().to_string()))
        .unwrap_or_else(|| format!("missing prefab {}", prefab_id.short()));
    let blue = super::reflect_ui::OVERRIDE_COLOR;
    egui::Frame::group(ui.style()).stroke((1.0, blue.gamma_multiply(0.6))).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Prefab").color(blue).small());
            if ui.link(RichText::new(&name).color(blue).strong()).on_hover_text("Select the prefab asset").clicked() {
                actions.push(Action::SelectAsset(prefab_id));
            }
            if root != entity {
                ui.weak("(part of instance)");
            }
            if source.is_none() {
                ui.label(RichText::new("+ added object").color(blue)).on_hover_text("Added on this instance; Apply All adds it to the prefab");
            }
        });
        ui.horizontal_wrapped(|ui| {
            match &status {
                Some(st) => {
                    let diff = &st.0;
                    ui.menu_button(format!("Overrides ({})", diff.count()), |ui| {
                        if diff.is_empty() {
                            ui.weak("No overrides — this instance matches the prefab.");
                        }
                        egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                            for o in &diff.overrides {
                                let obj = content_name(&st.1, o.source).unwrap_or_else(|| "?".into());
                                let comp = o.component.rsplit("::").next().unwrap_or(&o.component);
                                ui.horizontal(|ui| {
                                    ui.label(format!("{obj} · {comp}{}", if o.path.is_empty() { String::new() } else { o.path.clone() }));
                                    ui.weak(truncate(&o.value, 28));
                                });
                            }
                            for c in &diff.removed_components {
                                let obj = content_name(&st.1, c.source).unwrap_or_else(|| "?".into());
                                ui.label(format!("− {obj} · {}", c.component.rsplit("::").next().unwrap_or(&c.component)));
                            }
                            for r in &diff.reparented {
                                ui.label(format!("↳ {} moved under {}", content_name(&st.1, r.source).unwrap_or_else(|| "?".into()), content_name(&st.1, r.parent).unwrap_or_else(|| "?".into())));
                            }
                            for r in &diff.removed_objects {
                                ui.horizontal(|ui| {
                                    ui.label(format!("− object {}", content_name(&st.1, *r).unwrap_or_else(|| r.uuid().to_string()[..8].to_string())));
                                    if ui.small_button("Restore").clicked() {
                                        actions.push(Action::PrefabRestoreObject(*r));
                                        ui.close();
                                    }
                                });
                            }
                        });
                    });
                    if ui.add_enabled(!diff.is_empty(), egui::Button::new("Apply All")).on_hover_text("Write this instance's changes into the prefab (affects all instances)").clicked() {
                        actions.push(Action::PrefabApplyAll);
                    }
                    if ui.add_enabled(!diff.is_empty(), egui::Button::new("Revert All")).clicked() {
                        actions.push(Action::PrefabRevertAll);
                    }
                }
                None => {
                    ui.colored_label(crate::theme::warning(), format!("{i_warning}  prefab could not be loaded", i_warning = crate::icons::WARNING));
                }
            }
            if ui.button("Edit Prefab").clicked() {
                actions.push(Action::EditPrefab(prefab_id));
            }
            if ui.button("Unpack").on_hover_text("Turn this instance into ordinary objects").clicked() {
                actions.push(Action::PrefabUnpack);
            }
        });
    });
    let st = status?;
    let source = source?;
    let content_components = becy_runtime::prefab::content_component_types(&st.1, source);
    Some(PrefabView {
        source,
        overrides: st.0.overrides.clone(),
        removed_components: st.0.removed_components.clone(),
        content_components,
    })
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() > n {
        format!("{}…", s.chars().take(n).collect::<String>())
    } else {
        s.to_string()
    }
}

fn run_action(
    world: &mut World,
    entity: Entity,
    others: &[Entity],
    action: Action,
    registry: &TypeRegistry,
) {
    let report = |world: &World, r: Result<(), String>| {
        if let Err(e) = r {
            world.resource::<ConsoleLog>().error(e);
        }
    };
    match &action {
        Action::PrefabRevert(c, p) => {
            let r = crate::prefabs::revert_property(world, entity, c, p);
            return report(world, r);
        }
        Action::PrefabApply(c, p) => {
            let r = crate::prefabs::apply_property(world, entity, c, p);
            return report(world, r);
        }
        Action::PrefabApplyAll => {
            let r = crate::prefabs::apply_all(world, entity);
            return report(world, r);
        }
        Action::PrefabRevertAll => {
            let r = crate::prefabs::revert_all(world, entity);
            return report(world, r);
        }
        Action::PrefabUnpack => {
            let r = crate::prefabs::unpack(world, entity);
            return report(world, r);
        }
        Action::PrefabRestoreObject(s) => {
            let r = crate::prefabs::restore_object(world, entity, *s);
            return report(world, r);
        }
        Action::SelectAllWith(t) => return super::components::select_all_with(world, *t),
        Action::OpenSource(p) => return crate::rust::open_type_source(world, p),
        Action::ExtractMaterial => {
            let folder = world
                .resource::<crate::assets::AssetSelection>()
                .folder
                .clone();
            let folder = if folder.is_empty() {
                "materials".to_string()
            } else {
                folder
            };
            crate::assets::material::extract_material(world, entity, &folder);
            return;
        }
        Action::FitCollider => return crate::physics::fit_collider(world, entity),
        Action::PreviewAudio => return crate::audio_edit::preview_object(world, entity),
        Action::RestartParticles => return crate::vfx_edit::restart(world, entity),
        Action::BakeNav => return crate::nav_edit::bake_now(world),
        Action::StopAudio => return crate::audio_edit::stop_preview(world),
        Action::OpenAnimator => {
            world
                .resource_mut::<crate::animation::AnimationEditor>()
                .mode = crate::animation::PanelMode::StateMachine;
            world.resource_mut::<PanelVisibility>().bottom_tab = BottomTab::Animation;
            return;
        }
        Action::SelectAsset(id) => {
            let ents = world.resource::<Selection>().ids().to_vec();
            world
                .resource_mut::<crate::assets::AssetSelection>()
                .select(*id, &ents);
            return;
        }
        Action::EditPrefab(id) => {
            let path = world
                .get_resource::<crate::assets::AssetDatabase>()
                .and_then(|db| db.get(*id).map(|r| db.abs_path(&r.path)));
            if let Some(p) = path {
                crate::scene_ops::request(world, crate::scene_ops::SceneAction::EditPrefab(p));
            }
            return;
        }
        _ => {}
    }
    let targets: Vec<EditorId> = std::iter::once(entity)
        .chain(others.iter().copied())
        .filter_map(|e| world.get::<EditorId>(e).copied())
        .collect();
    let mut commands: Vec<SetComponent> = Vec::new();
    let mut label = String::new();
    match action {
        Action::PrefabRevert(..)
        | Action::PrefabApply(..)
        | Action::PrefabApplyAll
        | Action::PrefabRevertAll
        | Action::PrefabUnpack
        | Action::PrefabRestoreObject(_)
        | Action::SelectAsset(_)
        | Action::ExtractMaterial
        | Action::FitCollider
        | Action::OpenAnimator
        | Action::PreviewAudio
        | Action::RestartParticles
        | Action::BakeNav
        | Action::StopAudio
        | Action::SelectAllWith(_)
        | Action::OpenSource(_)
        | Action::EditPrefab(_) => unreachable!("handled above"),
        Action::Add(tid) | Action::Reset(tid) => {
            let Some(value) = default_value(registry, tid) else {
                return;
            };
            let reset = matches!(action, Action::Reset(_));
            label = if reset {
                "Reset component".into()
            } else {
                "Add component".into()
            };
            let ids = if reset { &targets[..1] } else { &targets[..] };
            for id in ids {
                // Added components may get an object-specific start value (fitted colliders…).
                let initial = if reset {
                    None
                } else {
                    find_by_id(world, *id)
                        .and_then(|e| super::components::initial_value(world, tid, Some(e)))
                };
                let value = initial.or_else(|| history::clone_value(value.as_ref()));
                match SetComponent::new(world, *id, tid, value) {
                    Ok(c) => commands.push(c),
                    Err(e) => world.resource::<ConsoleLog>().error(e),
                }
            }
        }
        Action::Remove(tid) => {
            label = "Remove component".into();
            for id in &targets {
                if let Ok(c) = SetComponent::new(world, *id, tid, None) {
                    commands.push(c);
                }
            }
        }
        Action::Copy(tid) => {
            if let Some(v) = history::read_component(world, entity, tid) {
                world.resource_mut::<ComponentClipboard>().value = Some((tid, v));
            }
        }
        Action::Paste(tid) => {
            let value = world
                .resource::<ComponentClipboard>()
                .value
                .as_ref()
                .filter(|(t, _)| *t == tid)
                .and_then(|(_, v)| history::clone_value(v.as_ref()));
            let Some(value) = value else {
                world
                    .resource::<ConsoleLog>()
                    .error("Clipboard does not hold this component type");
                return;
            };
            label = "Paste component".into();
            for id in &targets {
                if let Ok(c) =
                    SetComponent::new(world, *id, tid, history::clone_value(value.as_ref()))
                {
                    commands.push(c);
                }
            }
        }
    }
    if commands.is_empty() {
        return;
    }
    history::begin(world, label);
    for c in commands {
        let _ = history::execute(world, c);
    }
    history::commit(world);
}
