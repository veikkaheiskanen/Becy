//! Asset browser: folder tree, grid/list views, search, filters, sorting,
//! favorites, recents, context menus and drag & drop.
//!
//! Listings are cached and rebuilt only when the database revision or the
//! view parameters change; grid and list rows are virtualized.

use crate::assets::{
    self, AssetDatabase, AssetKind, AssetPipeline, AssetSelection, EditorPrefs, ImportStatus,
    SortKey, ThumbnailCache, ViewMode,
};
use crate::state::*;
use becy_runtime::AssetUuid;
use bevy::prelude::*;
use bevy_egui::egui::{self, Color32, Ui};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Scope {
    #[default]
    Folder,
    Favorites,
    Recent,
}

/// A folder being dragged in the browser.
#[derive(Clone)]
pub struct FolderPayload(pub String);

#[derive(Resource, Default)]
pub struct AssetBrowserUi {
    pub search: String,
    pub kind: Option<AssetKind>,
    pub scope: Scope,
    pub import_path: String,
    renaming_folder: Option<(String, String)>,
    cache_key: Option<(
        u64,
        String,
        String,
        Option<AssetKind>,
        Scope,
        SortKey,
        bool,
        usize,
        usize,
    )>,
    cached_folders: Vec<String>,
    cached_assets: Vec<AssetUuid>,
}

enum Action {
    Select(AssetUuid),
    Open(AssetUuid),
    Place(AssetUuid),
    Reimport(AssetUuid),
    StartRename(AssetUuid),
    Rename(AssetUuid, String),
    Duplicate(AssetUuid),
    Trash(AssetUuid),
    Favorite(AssetUuid),
    Reveal(std::path::PathBuf),
    EnterFolder(String),
    MoveAsset(AssetUuid, String),
    MoveFolder(String, String),
    NewFolder(String),
    NewScene(String),
    NewMaterial(String),
    NewPhysicsMaterial(String),
    NewShaderGraph(String),
    NewClip(String),
    RenameFolder(String, String),
    Import,
    Rescan,
    EditPrefab(AssetUuid),
    CreateVariant(AssetUuid),
    OpenAdditive(AssetUuid),
}

fn human_size(b: u64) -> String {
    match b {
        b if b >= 1 << 20 => format!("{:.1} MB", b as f64 / (1u64 << 20) as f64),
        b if b >= 1 << 10 => format!("{:.1} KB", b as f64 / 1024.0),
        b => format!("{b} B"),
    }
}

pub fn relative_time(secs: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    match now.saturating_sub(secs) {
        d if d < 60 => "just now".into(),
        d if d < 3600 => format!("{} min ago", d / 60),
        d if d < 86400 => format!("{} h ago", d / 3600),
        d => format!("{} days ago", d / 86400),
    }
}

fn status_badge(status: &ImportStatus, missing: bool) -> Option<(Color32, &'static str)> {
    match status {
        ImportStatus::Failed(_) => Some((crate::theme::error(), "Import failed")),
        ImportStatus::Pending | ImportStatus::Importing => {
            Some((crate::theme::info(), "Importing…"))
        }
        ImportStatus::Imported if missing => {
            Some((crate::theme::warning(), "Missing dependencies"))
        }
        ImportStatus::Imported => None,
    }
}

pub fn asset_browser_ui(world: &mut World, ui: &mut Ui) {
    let mut actions: Vec<Action> = Vec::new();
    let mut st = world
        .remove_resource::<AssetBrowserUi>()
        .unwrap_or_default();
    let mut prefs = world.resource::<EditorPrefs>().clone();
    let folder = world.resource::<AssetSelection>().folder.clone();

    // ---------------- toolbar
    ui.horizontal_wrapped(|ui| {
        if ui
            .button(crate::icons::ARROWS_CLOCKWISE)
            .on_hover_text("Rescan the assets folder")
            .clicked()
        {
            actions.push(Action::Rescan);
        }
        ui.menu_button(format!("{}  New", crate::icons::PLUS), |ui| {
            if ui
                .button(format!("{}  Folder", crate::icons::FOLDER))
                .clicked()
            {
                actions.push(Action::NewFolder(folder.clone()));
                ui.close();
            }
            if ui
                .button(format!("{}  Scene", crate::icons::FILM_SLATE))
                .clicked()
            {
                actions.push(Action::NewScene(folder.clone()));
                ui.close();
            }
            if ui
                .button(format!(
                    "{i_palette}  Material",
                    i_palette = crate::icons::PALETTE
                ))
                .clicked()
            {
                actions.push(Action::NewMaterial(folder.clone()));
                ui.close();
            }
            if ui
                .button(format!("{}  Animation Clip", crate::icons::FILM_STRIP))
                .clicked()
            {
                actions.push(Action::NewClip(folder.clone()));
                ui.close();
            }
        });
        ui.separator();
        ui.add(
            egui::TextEdit::singleline(&mut st.search)
                .hint_text(format!(
                    "{}  Search all assets",
                    crate::icons::MAGNIFYING_GLASS
                ))
                .desired_width(140.0),
        );
        egui::ComboBox::from_id_salt("asset_kind_filter")
            .selected_text(st.kind.map(|k| k.label()).unwrap_or("All types"))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut st.kind, None, "All types");
                for k in AssetKind::ALL {
                    ui.selectable_value(
                        &mut st.kind,
                        Some(k),
                        format!("{} {}", k.icon(), k.label()),
                    );
                }
            });
        // Combo boxes don't wrap by themselves.
        if ui.available_size_before_wrap().x < 130.0 {
            ui.end_row();
        }
        egui::ComboBox::from_id_salt("asset_sort")
            .selected_text(format!("Sort: {:?}", prefs.sort))
            .show_ui(ui, |ui| {
                for k in [
                    SortKey::Name,
                    SortKey::Kind,
                    SortKey::Size,
                    SortKey::Modified,
                ] {
                    ui.selectable_value(&mut prefs.sort, k, format!("{k:?}"));
                }
            });
        if ui
            .button(if prefs.sort_descending {
                crate::icons::SORT_DESCENDING
            } else {
                crate::icons::SORT_ASCENDING
            })
            .on_hover_text("Sort direction")
            .clicked()
        {
            prefs.sort_descending = !prefs.sort_descending;
        }
        ui.separator();
        ui.selectable_value(&mut prefs.view, ViewMode::Grid, crate::icons::SQUARES_FOUR)
            .on_hover_text("Grid view");
        ui.selectable_value(&mut prefs.view, ViewMode::List, crate::icons::LIST)
            .on_hover_text("List view");
        if prefs.view == ViewMode::Grid {
            ui.add(egui::Slider::new(&mut prefs.thumb_size, 40.0..=160.0).show_value(false))
                .on_hover_text("Thumbnail size");
        }
        ui.separator();
        ui.add(
            egui::TextEdit::singleline(&mut st.import_path)
                .hint_text("File path…")
                .desired_width((ui.available_size_before_wrap().x - 180.0).clamp(70.0, 150.0)),
        );
        if ui.button("Import").clicked() {
            actions.push(Action::Import);
        }
        let p = world.resource::<AssetPipeline>();
        let (queue, n, warn) = (
            p.queue_len(),
            world.resource::<AssetDatabase>().len(),
            p.watcher_error.clone(),
        );
        // Narrow panels: no room for the count, but imports still show.
        if ui.available_size_before_wrap().x < 80.0 {
            if queue > 0 {
                ui.spinner().on_hover_text(format!("Importing {queue}…"));
            }
            return;
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if queue > 0 {
                ui.spinner();
                ui.label(format!("Importing {queue}…"));
            } else {
                ui.weak(format!("{n} assets"));
            }
            if let Some(w) = warn {
                ui.colored_label(
                    crate::theme::warning(),
                    format!("{} no watcher", crate::icons::WARNING),
                )
                .on_hover_text(w);
            }
        });
    });
    ui.separator();

    // ---------------- folder tree
    egui::Panel::left("asset_folders")
        .resizable(true)
        .default_size(190.0)
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if ui
                        .selectable_label(
                            st.scope == Scope::Favorites,
                            format!(
                                "{}  Favorites ({})",
                                crate::icons::STAR,
                                prefs.favorites.len()
                            ),
                        )
                        .clicked()
                    {
                        st.scope = Scope::Favorites;
                    }
                    if ui
                        .selectable_label(
                            st.scope == Scope::Recent,
                            format!("{}  Recent", crate::icons::CLOCK_COUNTER_CLOCKWISE),
                        )
                        .clicked()
                    {
                        st.scope = Scope::Recent;
                    }
                    ui.separator();
                    let folders: Vec<String> = world
                        .resource::<AssetDatabase>()
                        .folders
                        .iter()
                        .cloned()
                        .collect();
                    folder_tree(
                        ui,
                        "",
                        "assets",
                        &folders,
                        &folder,
                        st.scope,
                        &mut st.renaming_folder,
                        &mut actions,
                    );
                });
        });

    // ---------------- listing (cached)
    let revision = world.resource::<AssetDatabase>().revision;
    let key = (
        revision,
        folder.clone(),
        st.search.clone(),
        st.kind,
        st.scope,
        prefs.sort,
        prefs.sort_descending,
        prefs.favorites.len(),
        prefs.recent_assets.len(),
    );
    if st.cache_key.as_ref() != Some(&key) {
        rebuild_listing(world, &mut st, &prefs, &folder);
        st.cache_key = Some(key);
    }
    let selected = world.resource::<AssetSelection>().selected;
    let renaming = world.resource::<AssetSelection>().renaming.clone();

    // Breadcrumb.
    ui.horizontal(|ui| {
        // Off the folder list's divider, level with the tiles below.
        ui.add_space(crate::design::space::MD);
        match st.scope {
            Scope::Favorites => {
                ui.strong(format!("{}  Favorites", crate::icons::STAR));
            }
            Scope::Recent => {
                ui.strong(format!("{}  Recent", crate::icons::CLOCK_COUNTER_CLOCKWISE));
            }
            Scope::Folder => {
                if ui.link("assets").clicked() {
                    actions.push(Action::EnterFolder(String::new()));
                }
                let mut acc = String::new();
                for part in folder.split('/').filter(|p| !p.is_empty()) {
                    acc = if acc.is_empty() {
                        part.to_string()
                    } else {
                        format!("{acc}/{part}")
                    };
                    ui.label("›");
                    if ui.link(part).clicked() {
                        actions.push(Action::EnterFolder(acc.clone()));
                    }
                }
            }
        }
        if !st.search.is_empty() {
            ui.weak(format!(
                "— {} result(s) for “{}”",
                st.cached_assets.len(),
                st.search
            ));
        }
    });

    let mut thumbs = std::mem::take(&mut *world.resource_mut::<ThumbnailCache>());
    let thumb_dir = world.resource::<AssetPipeline>().library.join("thumbnails");
    let db = world.resource::<AssetDatabase>();
    let ctx = ui.ctx().clone();
    let mut thumb_for =
        |id: AssetUuid| thumbs.get(&ctx, id, &thumb_dir.join(format!("{}.png", id.uuid())));
    let folders = st.cached_folders.clone();
    let assets_list = st.cached_assets.clone();
    let favorites = prefs.favorites.clone();

    let body = egui::ScrollArea::vertical().auto_shrink([false, false]);
    if folders.is_empty() && assets_list.is_empty() {
        // Empty folder / no matches: say why and what to do next.
        use crate::design::{EmptyAction, EmptyState};
        let searching = !st.search.is_empty() || st.kind.is_some();
        let es = if searching {
            EmptyState::new(
                crate::icons::MAGNIFYING_GLASS,
                "No Matches",
                "Nothing here matches the search or type filter.",
            )
            .primary("Clear Search")
        } else {
            EmptyState::new(crate::icons::FOLDER_OPEN, "No Assets Here", "Drag files from Finder into this folder to import them, or create an asset with New.")
                .primary("Show in Finder")
                .hint("Models (glTF, GLB), textures (PNG, JPG, HDR), audio (WAV, OGG, MP3, FLAC), scenes and prefabs.")
        };
        match es.show(ui) {
            Some(EmptyAction::Primary) if searching => {
                st.search.clear();
                st.kind = None;
            }
            Some(EmptyAction::Primary) => {
                let dir = db.abs_path(&folder);
                let dir = if dir.is_dir() { dir } else { db.root.clone() };
                let opener = if cfg!(target_os = "macos") {
                    "open"
                } else if cfg!(windows) {
                    "explorer"
                } else {
                    "xdg-open"
                };
                let _ = std::process::Command::new(opener).arg(dir).spawn();
            }
            _ => {}
        }
    } else {
        match prefs.view {
            ViewMode::Grid => {
                let tile = prefs.thumb_size;
                let cell = egui::vec2(tile + 16.0, tile + 34.0);
                let cols = ((ui.available_width() / (cell.x + 6.0)).floor() as usize).max(1);
                let items = folders.len() + assets_list.len();
                let rows = items.div_ceil(cols);
                body.show_rows(ui, cell.y + 6.0, rows, |ui, range| {
                    for row in range {
                        ui.horizontal_top(|ui| {
                            for col in 0..cols {
                                let i = row * cols + col;
                                if i < folders.len() {
                                    folder_tile(ui, &folders[i], cell, &mut actions);
                                } else if let Some(id) = assets_list.get(i - folders.len()) {
                                    if let Some(rec) = db.get(*id) {
                                        let thumb = if rec.has_thumbnail {
                                            thumb_for(*id)
                                        } else {
                                            None
                                        };
                                        asset_tile(
                                            ui,
                                            rec,
                                            cell,
                                            thumb,
                                            selected == Some(*id),
                                            favorites.contains(id),
                                            renaming.as_ref(),
                                            &mut actions,
                                        );
                                    }
                                }
                            }
                        });
                    }
                });
            }
            ViewMode::List => {
                let items = folders.len() + assets_list.len();
                body.show_rows(ui, 20.0, items, |ui, range| {
                    for i in range {
                        if i < folders.len() {
                            let f = &folders[i];
                            let name = f.rsplit('/').next().unwrap_or(f);
                            let r = ui.add(
                                egui::Button::selectable(
                                    false,
                                    format!("{}  {name}", crate::icons::FOLDER),
                                )
                                .frame_when_inactive(false),
                            );
                            if r.double_clicked() || r.clicked() {
                                actions.push(Action::EnterFolder(f.clone()));
                            }
                            folder_drop_target(&r, f, &mut actions);
                        } else if let Some(rec) = db.get(assets_list[i - folders.len()]) {
                            list_row(
                                ui,
                                rec,
                                selected == Some(rec.uuid),
                                favorites.contains(&rec.uuid),
                                renaming.as_ref(),
                                &mut actions,
                            );
                        }
                    }
                });
            }
        }
    }
    *world.resource_mut::<ThumbnailCache>() = thumbs;

    *world.resource_mut::<EditorPrefs>() = prefs;
    world.insert_resource(st);
    run_actions(world, actions);
}

fn rebuild_listing(world: &World, st: &mut AssetBrowserUi, prefs: &EditorPrefs, folder: &str) {
    let db = world.resource::<AssetDatabase>();
    let q = st.search.to_lowercase();
    let kind_ok = |k: AssetKind| st.kind.is_none_or(|f| f == k);
    let mut recs: Vec<&assets::AssetRecord> = match st.scope {
        Scope::Favorites => prefs
            .favorites
            .iter()
            .filter_map(|id| db.get(*id))
            .collect(),
        Scope::Recent => prefs
            .recent_assets
            .iter()
            .filter_map(|id| db.get(*id))
            .collect(),
        // Searching looks through every folder ("search everything" for assets).
        Scope::Folder if !q.is_empty() => db.records().collect(),
        Scope::Folder => db.records().filter(|r| r.folder() == folder).collect(),
    };
    recs.retain(|r| {
        kind_ok(r.kind)
            && (q.is_empty()
                || r.path.to_lowercase().contains(&q)
                || r.metadata.values().any(|v| v.to_lowercase().contains(&q)))
    });
    if st.scope != Scope::Recent {
        match prefs.sort {
            SortKey::Name => recs.sort_by(|a, b| {
                a.file_name()
                    .to_lowercase()
                    .cmp(&b.file_name().to_lowercase())
            }),
            SortKey::Kind => {
                recs.sort_by(|a, b| (a.kind, a.file_name()).cmp(&(b.kind, b.file_name())))
            }
            SortKey::Size => recs.sort_by_key(|r| r.size),
            SortKey::Modified => recs.sort_by_key(|r| r.modified),
        }
        if prefs.sort_descending {
            recs.reverse();
        }
    }
    st.cached_assets = recs.iter().map(|r| r.uuid).collect();
    st.cached_folders = if st.scope == Scope::Folder && q.is_empty() && st.kind.is_none() {
        db.folders
            .iter()
            .filter(|f| {
                f.rsplit_once('/').map(|(p, _)| p).unwrap_or("") == folder && f.as_str() != folder
            })
            .cloned()
            .collect()
    } else {
        Vec::new()
    };
}

#[allow(clippy::too_many_arguments)]
fn folder_tree(
    ui: &mut Ui,
    path: &str,
    label: &str,
    all: &[String],
    current: &str,
    scope: Scope,
    renaming: &mut Option<(String, String)>,
    actions: &mut Vec<Action>,
) {
    let children: Vec<&String> = all
        .iter()
        .filter(|f| f.rsplit_once('/').map(|(p, _)| p).unwrap_or("") == path && !f.is_empty())
        .collect();
    let selected = scope == Scope::Folder && current == path;
    let id = ui.make_persistent_id(("folder", path));
    let draw_label =
        |ui: &mut Ui, actions: &mut Vec<Action>, renaming: &mut Option<(String, String)>| {
            if let Some((p, text)) = renaming.as_mut().filter(|(p, _)| p == path) {
                let r = ui.text_edit_singleline(text);
                if r.lost_focus() {
                    if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        actions.push(Action::RenameFolder(p.clone(), text.clone()));
                    }
                    *renaming = None;
                } else {
                    r.request_focus();
                }
                return;
            }
            let payload = FolderPayload(path.to_string());
            let r = if path.is_empty() {
                ui.selectable_label(selected, format!("{}  {label}", crate::icons::FOLDER))
            } else {
                ui.dnd_drag_source(egui::Id::new(("folder_drag", path)), payload, |ui| {
                    ui.selectable_label(selected, format!("{}  {label}", crate::icons::FOLDER))
                })
                .inner
            };
            if r.clicked() {
                actions.push(Action::EnterFolder(path.to_string()));
            }
            folder_drop_target(&r, path, actions);
            r.context_menu(|ui| {
                if ui.button("New Folder").clicked() {
                    actions.push(Action::NewFolder(path.to_string()));
                    ui.close();
                }
                if ui.button("New Scene").clicked() {
                    actions.push(Action::NewScene(path.to_string()));
                    ui.close();
                }
                if ui.button("New Material").clicked() {
                    actions.push(Action::NewMaterial(path.to_string()));
                    ui.close();
                }
                if ui.button("New Shader Graph").clicked() {
                    actions.push(Action::NewShaderGraph(path.to_string()));
                    ui.close();
                }
                if ui.button("New Physics Material").clicked() {
                    actions.push(Action::NewPhysicsMaterial(path.to_string()));
                    ui.close();
                }
                if ui.button("New Animation Clip").clicked() {
                    actions.push(Action::NewClip(path.to_string()));
                    ui.close();
                }
                if !path.is_empty() && ui.button("Rename").clicked() {
                    *renaming = Some((path.to_string(), label.to_string()));
                    ui.close();
                }
                if ui.button("Reveal in file manager").clicked() {
                    actions.push(Action::Reveal(std::path::PathBuf::from(path)));
                    ui.close();
                }
            });
        };
    if children.is_empty() {
        ui.horizontal(|ui| {
            ui.add_space(18.0);
            draw_label(ui, actions, renaming);
        });
    } else {
        egui::collapsing_header::CollapsingState::load_with_default_open(
            ui.ctx(),
            id,
            path.is_empty(),
        )
        .show_header(ui, |ui| draw_label(ui, actions, renaming))
        .body(|ui| {
            for c in children {
                let name = c.rsplit('/').next().unwrap_or(c);
                folder_tree(ui, c, name, all, current, scope, renaming, actions);
            }
        });
    }
}

fn folder_drop_target(r: &egui::Response, folder: &str, actions: &mut Vec<Action>) {
    if let Some(id) = r.dnd_release_payload::<AssetUuid>() {
        actions.push(Action::MoveAsset(*id, folder.to_string()));
    }
    if let Some(f) = r.dnd_release_payload::<FolderPayload>() {
        if f.0 != folder {
            actions.push(Action::MoveFolder(f.0.clone(), folder.to_string()));
        }
    }
    if r.dnd_hover_payload::<AssetUuid>().is_some()
        || r.dnd_hover_payload::<FolderPayload>().is_some()
    {
        r.ctx.debug_painter().rect_stroke(
            r.rect,
            3.0,
            (1.5, crate::theme::accent()),
            egui::StrokeKind::Outside,
        );
    }
}

fn folder_tile(ui: &mut Ui, folder: &str, cell: egui::Vec2, actions: &mut Vec<Action>) {
    let name = folder.rsplit('/').next().unwrap_or(folder);
    let (rect, r) = ui.allocate_exact_size(cell, egui::Sense::click());
    let painter = ui.painter_at(rect);
    if r.hovered() {
        painter.rect_filled(
            rect,
            crate::design::radius::CORNER as f32,
            ui.visuals().widgets.hovered.weak_bg_fill,
        );
    }
    painter.text(
        rect.center_top() + egui::vec2(0.0, (cell.y - 34.0) * 0.5 + 4.0),
        egui::Align2::CENTER_CENTER,
        crate::icons::FOLDER_SIMPLE,
        egui::FontId::proportional((cell.y - 34.0) * 0.6),
        Color32::from_rgb(230, 190, 90),
    );
    painter.text(
        rect.center_bottom() - egui::vec2(0.0, 14.0),
        egui::Align2::CENTER_CENTER,
        truncate(name, cell.x),
        egui::FontId::proportional(12.0),
        ui.visuals().text_color(),
    );
    if r.double_clicked() {
        actions.push(Action::EnterFolder(folder.to_string()));
    }
    folder_drop_target(&r, folder, actions);
}

fn truncate(s: &str, width: f32) -> String {
    let max = ((width / 7.0) as usize).max(4);
    if s.chars().count() > max {
        format!("{}…", s.chars().take(max - 1).collect::<String>())
    } else {
        s.to_string()
    }
}

fn context_menu(ui: &mut Ui, rec: &assets::AssetRecord, fav: bool, actions: &mut Vec<Action>) {
    let id = rec.uuid;
    let open_label = match rec.kind {
        AssetKind::Scene => Some("Open scene"),
        AssetKind::Animation if rec.path.ends_with(".anim.ron") => Some("Edit in Animation panel"),
        AssetKind::Script | AssetKind::Shader | AssetKind::Data => Some("Open in external editor"),
        _ => None,
    };
    if let Some(l) = open_label {
        if ui.button(l).clicked() {
            actions.push(Action::Open(id));
            ui.close();
        }
    }
    if rec.kind == AssetKind::Scene
        && ui
            .button("Open Additively")
            .on_hover_text("Open alongside the current scene(s)")
            .clicked()
    {
        actions.push(Action::OpenAdditive(id));
        ui.close();
    }
    if rec.kind == AssetKind::Prefab {
        if ui.button("Edit Prefab").clicked() {
            actions.push(Action::EditPrefab(id));
            ui.close();
        }
        if ui
            .button("Create Variant")
            .on_hover_text("A new prefab that inherits from this one")
            .clicked()
        {
            actions.push(Action::CreateVariant(id));
            ui.close();
        }
    }
    if matches!(
        rec.kind,
        AssetKind::Prefab | AssetKind::Model | AssetKind::Scene
    ) && ui.button("Place in scene").clicked()
    {
        actions.push(Action::Place(id));
        ui.close();
    }
    if rec.kind == AssetKind::Texture && ui.button("Assign to selected object").clicked() {
        actions.push(Action::Place(id));
        ui.close();
    }
    ui.separator();
    if ui.button("Rename").clicked() {
        actions.push(Action::StartRename(id));
        ui.close();
    }
    if ui.button("Duplicate").clicked() {
        actions.push(Action::Duplicate(id));
        ui.close();
    }
    if ui.button("Delete (move to Library/Trash)").clicked() {
        actions.push(Action::Trash(id));
        ui.close();
    }
    ui.separator();
    if ui
        .button(if fav {
            format!("{}  Remove from favorites", crate::icons::STAR)
        } else {
            format!("{}  Add to favorites", crate::icons::STAR)
        })
        .clicked()
    {
        actions.push(Action::Favorite(id));
        ui.close();
    }
    if ui.button("Reimport").clicked() {
        actions.push(Action::Reimport(id));
        ui.close();
    }
    if ui.button("Reveal in file manager").clicked() {
        actions.push(Action::Reveal(std::path::PathBuf::from(&rec.path)));
        ui.close();
    }
    if ui.button("Copy path").clicked() {
        ui.ctx().copy_text(rec.path.clone());
        ui.close();
    }
    if ui.button("Copy UUID").clicked() {
        ui.ctx().copy_text(rec.uuid.uuid().to_string());
        ui.close();
    }
}

fn rename_field(ui: &mut Ui, id: AssetUuid, text: &str, width: f32, actions: &mut Vec<Action>) {
    let mut t = text.to_string();
    let r = ui.add(egui::TextEdit::singleline(&mut t).desired_width(width));
    if r.changed() {
        actions.push(Action::StartRename(id)); // keep state; text updated below
    }
    if r.lost_focus() {
        if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            actions.push(Action::Rename(id, t.clone()));
        } else {
            actions.push(Action::Rename(id, String::new())); // cancel
        }
    } else {
        r.request_focus();
    }
    ui.data_mut(|d| d.insert_temp(egui::Id::new(("rename_text", id)), t));
}

#[allow(clippy::too_many_arguments)]
fn asset_tile(
    ui: &mut Ui,
    rec: &assets::AssetRecord,
    cell: egui::Vec2,
    thumb: Option<egui::TextureHandle>,
    selected: bool,
    fav: bool,
    renaming: Option<&(AssetUuid, String)>,
    actions: &mut Vec<Action>,
) {
    let id = rec.uuid;
    if let Some((rid, text)) = renaming.filter(|(r, _)| *r == id) {
        ui.vertical(|ui| {
            ui.set_width(cell.x);
            ui.add_space(cell.y - 30.0);
            let current: String = ui
                .data(|d| d.get_temp(egui::Id::new(("rename_text", *rid))))
                .unwrap_or_else(|| text.clone());
            rename_field(ui, *rid, &current, cell.x, actions);
        });
        return;
    }
    let inner = ui.dnd_drag_source(egui::Id::new(("asset_drag", id)), id, |ui| {
        let (rect, r) = ui.allocate_exact_size(cell, egui::Sense::click());
        let painter = ui.painter_at(rect);
        let visuals = ui.visuals();
        if selected {
            painter.rect_filled(
                rect,
                crate::design::radius::CORNER as f32,
                visuals.selection.bg_fill.gamma_multiply(0.6),
            );
        } else if r.hovered() {
            painter.rect_filled(
                rect,
                crate::design::radius::CORNER as f32,
                visuals.widgets.hovered.weak_bg_fill,
            );
        }
        let img_rect = egui::Rect::from_center_size(
            rect.center_top() + egui::vec2(0.0, 6.0 + (cell.y - 34.0) * 0.5),
            egui::vec2(cell.y - 34.0, cell.y - 34.0),
        );
        match thumb {
            Some(t) => {
                let s = t.size_vec2();
                let scale = (img_rect.width() / s.x).min(img_rect.height() / s.y);
                let r2 = egui::Rect::from_center_size(img_rect.center(), s * scale);
                painter.image(
                    t.id(),
                    r2,
                    egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
            None => {
                painter.text(
                    img_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    rec.kind.icon(),
                    egui::FontId::proportional(img_rect.height() * 0.5),
                    crate::icons::asset(rec.kind).1,
                );
            }
        }
        painter.text(
            rect.center_bottom() - egui::vec2(0.0, 14.0),
            egui::Align2::CENTER_CENTER,
            truncate(rec.file_name(), cell.x),
            egui::FontId::proportional(12.0),
            visuals.text_color(),
        );
        if let Some((c, _)) = status_badge(&rec.status, !rec.missing_dependencies.is_empty()) {
            painter.circle_filled(rect.right_top() + egui::vec2(-8.0, 8.0), 4.5, c);
        }
        if fav {
            painter.text(
                rect.left_top() + egui::vec2(8.0, 8.0),
                egui::Align2::CENTER_CENTER,
                crate::icons::STAR,
                egui::FontId::proportional(11.0),
                Color32::from_rgb(250, 200, 60),
            );
        }
        r
    });
    item_interactions(&inner.inner, rec, fav, actions);
}

fn list_row(
    ui: &mut Ui,
    rec: &assets::AssetRecord,
    selected: bool,
    fav: bool,
    renaming: Option<&(AssetUuid, String)>,
    actions: &mut Vec<Action>,
) {
    let id = rec.uuid;
    if let Some((rid, text)) = renaming.filter(|(r, _)| *r == id) {
        let current: String = ui
            .data(|d| d.get_temp(egui::Id::new(("rename_text", *rid))))
            .unwrap_or_else(|| text.clone());
        rename_field(ui, *rid, &current, 240.0, actions);
        return;
    }
    let inner = ui.dnd_drag_source(egui::Id::new(("asset_drag", id)), id, |ui| {
        ui.horizontal(|ui| {
            let r = ui.add_sized(
                [280.0, 18.0],
                egui::Button::selectable(
                    selected,
                    format!(
                        "{} {}{}",
                        rec.kind.icon(),
                        if fav { "\u{E46A} " } else { "" },
                        rec.file_name()
                    ),
                )
                .frame_when_inactive(false),
            );
            ui.add_sized([80.0, 18.0], egui::Label::new(rec.kind.label()));
            ui.add_sized([70.0, 18.0], egui::Label::new(human_size(rec.size)));
            ui.add_sized([90.0, 18.0], egui::Label::new(relative_time(rec.modified)));
            if let Some((c, text)) = status_badge(&rec.status, !rec.missing_dependencies.is_empty())
            {
                ui.colored_label(c, text);
            }
            r
        })
        .inner
    });
    item_interactions(&inner.inner, rec, fav, actions);
}

fn item_interactions(
    r: &egui::Response,
    rec: &assets::AssetRecord,
    fav: bool,
    actions: &mut Vec<Action>,
) {
    let r = r.clone().on_hover_text(format!(
        "{}\n{} · {}",
        rec.path,
        rec.kind.label(),
        human_size(rec.size)
    ));
    if r.clicked() {
        actions.push(Action::Select(rec.uuid));
    }
    if r.double_clicked() {
        actions.push(Action::Open(rec.uuid));
    }
    if r.hovered() && r.ctx.input(|i| i.key_pressed(egui::Key::F2)) {
        actions.push(Action::StartRename(rec.uuid));
    }
    r.context_menu(|ui| context_menu(ui, rec, fav, actions));
}

fn run_actions(world: &mut World, actions: Vec<Action>) {
    for a in actions {
        match a {
            Action::Select(id) => {
                let ents = world.resource::<Selection>().ids().to_vec();
                world.resource_mut::<AssetSelection>().select(id, &ents);
                world.resource_mut::<EditorPrefs>().touch_asset(id);
            }
            Action::Open(id) => assets::open_asset(world, id),
            Action::Place(id) => assets::place_asset(world, id, None),
            Action::Reimport(id) => {
                if let Some(r) = world.resource_mut::<AssetDatabase>().get_mut(id) {
                    r.status = ImportStatus::Pending;
                }
                world.resource_mut::<AssetPipeline>().reimport(id);
            }
            Action::StartRename(id) => {
                let name = world
                    .resource::<AssetDatabase>()
                    .get(id)
                    .map(|r| r.file_name().to_string())
                    .unwrap_or_default();
                let mut sel = world.resource_mut::<AssetSelection>();
                if sel.renaming.as_ref().is_none_or(|(r, _)| *r != id) {
                    sel.renaming = Some((id, name));
                }
            }
            Action::Rename(id, name) => {
                world.resource_mut::<AssetSelection>().renaming = None;
                if !name.is_empty() {
                    assets::rename_asset(world, id, &name);
                }
            }
            Action::Duplicate(id) => {
                assets::duplicate_asset(world, id);
            }
            Action::Trash(id) => {
                assets::trash_asset(world, id);
            }
            Action::Favorite(id) => world.resource_mut::<EditorPrefs>().toggle_favorite(id),
            Action::Reveal(rel) => {
                let abs = world.resource::<AssetDatabase>().root.join(rel);
                assets::reveal_in_file_manager(&abs);
            }
            Action::EnterFolder(f) => {
                world.resource_mut::<AssetSelection>().folder = f;
                if let Some(mut st) = world.get_resource_mut::<AssetBrowserUi>() {
                    st.scope = Scope::Folder;
                    st.search.clear();
                }
            }
            Action::MoveAsset(id, folder) => {
                assets::move_asset_into_folder(world, id, &folder);
            }
            Action::MoveFolder(from, to_parent) => {
                let name = from.rsplit('/').next().unwrap_or(&from).to_string();
                let to = if to_parent.is_empty() {
                    name
                } else {
                    format!("{to_parent}/{name}")
                };
                assets::move_folder(world, &from, &to);
            }
            Action::NewFolder(parent) => {
                if let Some(rel) = assets::create_folder(world, &parent) {
                    let name = rel.rsplit('/').next().unwrap_or(&rel).to_string();
                    if let Some(mut st) = world.get_resource_mut::<AssetBrowserUi>() {
                        st.renaming_folder = Some((rel, name));
                    }
                }
            }
            Action::NewScene(folder) => {
                assets::create_scene_asset(world, &folder);
            }
            Action::NewClip(folder) => {
                if let Some((_, id)) = assets::animation::create_clip_asset(
                    world,
                    &folder,
                    "New Clip",
                    &Default::default(),
                ) {
                    crate::animation::open_clip(world, id);
                }
            }
            Action::NewShaderGraph(folder) => {
                if let Some((_, id)) = crate::shader_graph_edit::create_shader_graph_asset(
                    world,
                    &folder,
                    "New Shader Graph",
                ) {
                    let _ = crate::shader_graph_edit::open_graph(world, id);
                }
            }
            Action::NewPhysicsMaterial(folder) => {
                if let Some((_, id)) = assets::create_physics_material_asset(
                    world,
                    &folder,
                    "New Physics Material",
                    &Default::default(),
                ) {
                    let ents = world.resource::<Selection>().ids().to_vec();
                    world.resource_mut::<AssetSelection>().select(id, &ents);
                }
            }
            Action::NewMaterial(folder) => {
                if let Some((_, id)) = assets::material::create_material_asset(
                    world,
                    &folder,
                    "New Material",
                    &Default::default(),
                ) {
                    let ents = world.resource::<Selection>().ids().to_vec();
                    world.resource_mut::<AssetSelection>().select(id, &ents);
                }
            }
            Action::RenameFolder(from, new_name) => {
                if new_name.contains('/') || new_name.trim().is_empty() {
                    world
                        .resource::<ConsoleLog>()
                        .error("Folder names cannot be empty or contain '/'");
                    continue;
                }
                let parent = from
                    .rsplit_once('/')
                    .map(|(p, _)| p.to_string())
                    .unwrap_or_default();
                let to = if parent.is_empty() {
                    new_name
                } else {
                    format!("{parent}/{new_name}")
                };
                if to != from && assets::move_folder(world, &from, &to) {
                    let mut sel = world.resource_mut::<AssetSelection>();
                    if sel.folder == from || sel.folder.starts_with(&format!("{from}/")) {
                        sel.folder = format!("{to}{}", &sel.folder[from.len()..]);
                    }
                }
            }
            Action::Import => {
                let p = world
                    .resource::<AssetBrowserUi>()
                    .import_path
                    .trim()
                    .to_string();
                let folder = world.resource::<AssetSelection>().folder.clone();
                if assets::import_external(world, std::path::Path::new(&p), Some(&folder)).is_some()
                {
                    world.resource_mut::<AssetBrowserUi>().import_path.clear();
                }
            }
            Action::Rescan => world.resource_mut::<AssetPipeline>().mark_dirty(),
            Action::EditPrefab(id) => {
                if let Some(p) = world
                    .resource::<AssetDatabase>()
                    .get(id)
                    .map(|r| world.resource::<AssetDatabase>().abs_path(&r.path))
                {
                    crate::scene_ops::request(world, crate::scene_ops::SceneAction::EditPrefab(p));
                }
            }
            Action::OpenAdditive(id) => {
                if let Some(p) = world
                    .resource::<AssetDatabase>()
                    .get(id)
                    .map(|r| world.resource::<AssetDatabase>().abs_path(&r.path))
                {
                    if let Err(e) = crate::multiscene::open_additive(world, &p) {
                        world.resource::<ConsoleLog>().error(e);
                    }
                }
            }
            Action::CreateVariant(id) => {
                if let Err(e) = crate::prefabs::create_variant(world, id) {
                    world
                        .resource::<ConsoleLog>()
                        .error(format!("Create variant failed: {e}"));
                }
            }
        }
    }
}
