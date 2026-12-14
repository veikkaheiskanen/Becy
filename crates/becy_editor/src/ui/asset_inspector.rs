//! Inspector view for a selected asset: preview, identity, import status,
//! metadata and dependency graph (dependencies + "used by").

use super::asset_browser::relative_time;
use crate::assets::{
    self, AssetDatabase, AssetKind, AssetPipeline, AssetSelection, EditorPrefs, ImportStatus,
};
use crate::state::*;
use becy_runtime::AssetUuid;
use bevy::prelude::*;
use bevy_egui::egui::{self, RichText, Ui};

pub fn asset_inspector_ui(world: &mut World, ui: &mut Ui, id: AssetUuid) {
    let Some(rec) = world.resource::<AssetDatabase>().get(id).cloned() else {
        ui.weak("The selected asset no longer exists.");
        world.resource_mut::<AssetSelection>().inspect = false;
        return;
    };
    let fav = world.resource::<EditorPrefs>().favorites.contains(&id);
    let mut select: Option<AssetUuid> = None;

    ui.horizontal(|ui| {
        if !world.resource::<Selection>().is_empty()
            && ui
                .small_button("Back to object")
                .on_hover_text("Back to the selected scene object")
                .clicked()
        {
            world.resource_mut::<AssetSelection>().inspect = false;
        }
        ui.label(RichText::new(rec.kind.icon()).size(20.0));
        ui.heading(rec.file_name());
        if ui
            .selectable_label(
                fav,
                if fav {
                    crate::icons::filled(ui.ctx(), crate::icons::STAR, 14.0)
                        .color(crate::theme::accent())
                } else {
                    egui::RichText::new(crate::icons::STAR)
                },
            )
            .on_hover_text("Favorite")
            .clicked()
        {
            world.resource_mut::<EditorPrefs>().toggle_favorite(id);
        }
    });
    ui.weak(format!("{} asset · {}", rec.kind.label(), rec.path));
    ui.separator();

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            assets::preview::preview_ui(world, ui, id, rec.kind);
            ui.add_space(4.0);
            if rec.kind == AssetKind::Material {
                material_editor_ui(world, ui, id);
            }
            if rec.kind == AssetKind::Texture {
                assets::texture_settings::settings_ui(world, ui, id);
            }
            if rec.kind == AssetKind::Model
                && (rec.path.ends_with(".glb") || rec.path.ends_with(".gltf"))
            {
                assets::model_settings::settings_ui(world, ui, id);
            }
            if rec.path.ends_with(&format!(
                ".{}",
                becy_runtime::shader_graph::SHADER_GRAPH_EXTENSION
            )) {
                crate::shader_graph_edit::inspector_ui(world, ui, id);
            }
            if rec.path.ends_with(&format!(
                ".{}",
                becy_runtime::physics::PHYSICS_MATERIAL_EXTENSION
            )) {
                assets::physics_material_editor_ui(world, ui, id);
            }

            // ---- actions
            ui.horizontal_wrapped(|ui| {
                match rec.kind {
                    AssetKind::Scene => {
                        if ui.button("Open scene").clicked() {
                            assets::open_asset(world, id);
                        }
                        if ui.button("Place as prefab").clicked() {
                            assets::place_asset(world, id, None);
                        }
                    }
                    AssetKind::Prefab => {
                        if ui.button("Place in scene").clicked() {
                            assets::place_asset(world, id, None);
                        }
                        if ui.button("Edit Prefab").clicked() {
                            let p = world.resource::<AssetDatabase>().abs_path(&rec.path);
                            crate::scene_ops::request(
                                world,
                                crate::scene_ops::SceneAction::EditPrefab(p),
                            );
                        }
                        if ui.button("Create Variant").clicked() {
                            if let Err(e) = crate::prefabs::create_variant(world, id) {
                                world
                                    .resource::<ConsoleLog>()
                                    .error(format!("Create variant failed: {e}"));
                            }
                        }
                    }
                    AssetKind::Model => {
                        if ui.button("Place in scene").clicked() {
                            assets::place_asset(world, id, None);
                        }
                    }
                    AssetKind::Texture => {
                        if ui
                            .add_enabled(
                                primary_entity(world).is_some(),
                                egui::Button::new("Assign to selected"),
                            )
                            .clicked()
                        {
                            assets::place_asset(world, id, None);
                        }
                    }
                    AssetKind::Script | AssetKind::Shader | AssetKind::Data => {
                        if ui.button("Open in editor").clicked() {
                            assets::open_asset(world, id);
                        }
                    }
                    _ => {}
                }
                if ui.button("Reimport").clicked() {
                    if let Some(r) = world.resource_mut::<AssetDatabase>().get_mut(id) {
                        r.status = ImportStatus::Pending;
                    }
                    world.resource_mut::<AssetPipeline>().reimport(id);
                }
                if ui.button("Reveal").clicked() {
                    assets::reveal_in_file_manager(
                        &world.resource::<AssetDatabase>().abs_path(&rec.path),
                    );
                }
            });
            ui.separator();

            // ---- status
            match &rec.status {
                ImportStatus::Failed(e) => {
                    ui.colored_label(
                        crate::theme::error(),
                        format!("{}  Import failed: {e}", crate::icons::X_CIRCLE),
                    );
                }
                ImportStatus::Pending | ImportStatus::Importing => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Importing…");
                    });
                }
                ImportStatus::Imported => {}
            }

            egui::Grid::new("asset_props")
                .num_columns(2)
                .striped(true)
                .show(ui, |ui| {
                    ui.weak("UUID");
                    if ui
                        .link(rec.uuid.uuid().to_string())
                        .on_hover_text("Click to copy")
                        .clicked()
                    {
                        ui.ctx().copy_text(rec.uuid.uuid().to_string());
                    }
                    ui.end_row();
                    ui.weak("Importer");
                    ui.label(format!("{} (v{})", rec.importer, rec.importer_version));
                    ui.end_row();
                    ui.weak("Size");
                    ui.label(format!("{} bytes", rec.size));
                    ui.end_row();
                    ui.weak("Modified");
                    ui.label(relative_time(rec.modified));
                    ui.end_row();
                    ui.weak("Content hash");
                    ui.monospace(format!("{:016x}", rec.hash));
                    ui.end_row();
                });

            if !rec.metadata.is_empty() {
                egui::CollapsingHeader::new("Metadata")
                    .default_open(true)
                    .show(ui, |ui| {
                        egui::Grid::new("asset_meta")
                            .num_columns(2)
                            .striped(true)
                            .show(ui, |ui| {
                                for (k, v) in &rec.metadata {
                                    ui.weak(super::reflect_ui::pretty(k));
                                    ui.add(egui::Label::new(v).wrap());
                                    ui.end_row();
                                }
                            });
                    });
            }

            let db = world.resource::<AssetDatabase>();
            let link = |ui: &mut Ui, other: AssetUuid, select: &mut Option<AssetUuid>| match db
                .get(other)
            {
                Some(r) => {
                    if ui.link(format!("{} {}", r.kind.icon(), r.path)).clicked() {
                        *select = Some(other);
                    }
                }
                None => {
                    ui.colored_label(crate::theme::error(), format!("missing {}", other.short()));
                }
            };
            egui::CollapsingHeader::new(format!(
                "Dependencies ({})",
                rec.dependencies.len() + rec.missing_dependencies.len()
            ))
            .default_open(true)
            .show(ui, |ui| {
                for d in &rec.dependencies {
                    link(ui, *d, &mut select);
                }
                for m in &rec.missing_dependencies {
                    ui.colored_label(
                        crate::theme::warning(),
                        format!("{}  Missing: {m}", crate::icons::WARNING),
                    );
                }
                if rec.dependencies.is_empty() && rec.missing_dependencies.is_empty() {
                    ui.weak("none");
                }
            });
            let used_by = db.dependents(id);
            egui::CollapsingHeader::new(format!("Used by ({})", used_by.len()))
                .default_open(true)
                .show(ui, |ui| {
                    for d in &used_by {
                        link(ui, *d, &mut select);
                    }
                    if used_by.is_empty() {
                        ui.weak("not referenced by other assets");
                    }
                });
        });

    if let Some(other) = select {
        let ents = world.resource::<Selection>().ids().to_vec();
        world.resource_mut::<AssetSelection>().select(other, &ents);
    }
}

/// Edit a material asset in place (undoable, live preview).
fn material_editor_ui(world: &mut World, ui: &mut Ui, id: AssetUuid) {
    use assets::material::{MaterialEditorState, edit_material};
    use assets::preview::{MaterialPreviewShape, PreviewStudio, set_material_shape};
    let shape = world.resource::<PreviewStudio>().material_shape;
    let mut new_shape = shape;
    ui.horizontal(|ui| {
        ui.weak("Preview on");
        for s in MaterialPreviewShape::ALL {
            ui.selectable_value(&mut new_shape, s, s.label());
        }
    });
    if new_shape != shape {
        set_material_shape(world, new_shape);
    }
    MaterialEditorState::sync(world, id);
    let (desc, err) = {
        let st = world.resource::<MaterialEditorState>();
        (st.desc.clone(), st.error.clone())
    };
    if let Some(e) = err {
        ui.colored_label(
            crate::theme::error(),
            format!(
                "{i_x}  This material file can't be read: {e}",
                i_x = crate::icons::X_CIRCLE
            ),
        );
        ui.weak("Fix the file in a text editor; it reloads automatically.");
        return;
    }
    let Some(before) = desc else { return };
    let mut edited = before.clone();
    let registry_arc = world.resource::<AppTypeRegistry>().clone();
    let changed = {
        let registry = registry_arc.read();
        let assets = super::inspector::asset_entries(world);
        let cx = super::reflect_ui::ReflectCx::new(&registry, &[], &assets);
        egui::CollapsingHeader::new(RichText::new("Material").strong())
            .default_open(true)
            .show(ui, |ui| {
                super::reflect_ui::edit_default(
                    ui,
                    edited.as_partial_reflect_mut(),
                    &cx,
                    egui::Id::new(("material_editor", id)),
                )
            })
            .body_returned
            .unwrap_or(false)
    };
    if changed && edited != before {
        let _ = edit_material(world, id, before, edited);
    }
    ui.separator();
}
