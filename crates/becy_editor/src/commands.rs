//! Commands, the command palette and Search Everything.
//!
//! * A [`Command`] is a named, runnable editor operation. [`collect`] gathers
//!   them from every source when a popup opens (never per frame): editor
//!   actions (with their shortcuts), File/Project/Window operations, panels
//!   and debug toggles, Create entries, Add Component, layouts, themes,
//!   plugin menu items and windows, and commands plugins register.
//! * One popup, three modes:
//!   * **Search Everything** (⌘K): entities, components, scenes, prefabs,
//!     assets, scripts (declarations in the workspace), commands, project
//!     settings, view bookmarks. Empty query shows recent and favourite items.
//!   * **Command Palette** (⌘⇧K or F1, or type `>`): commands only.
//!   * **Quick Create** (⇧A, or type `+`): Create entries, presets, prefabs.
//! * Matching is fuzzy (subsequence with word-start and contiguity bonuses);
//!   recently run commands rank higher.

use crate::keymap::{EditorAction, Keymap};
use crate::state::*;
use becy_runtime::prelude::*;
use bevy::prelude::*;
use bevy_egui::egui::{self, RichText};
use std::path::PathBuf;
use std::sync::Arc;

pub type CommandFn = Arc<dyn Fn(&mut World) + Send + Sync>;

#[derive(Clone)]
pub struct Command {
    /// Stable id (for recents): "action:Undo", "create:Gameplay/Turret"…
    pub id: String,
    pub label: String,
    pub category: String,
    pub shortcut: Option<String>,
    pub enabled: bool,
    pub run: CommandFn,
}

impl std::fmt::Debug for Command {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.label, self.id)
    }
}

/// Commands registered by plugins (`EditorApp::command`).
#[derive(Resource, Default, Clone)]
pub struct CommandRegistry {
    pub commands: Vec<(&'static str, String, String, CommandFn)>,
}

fn cmd(
    id: impl Into<String>,
    label: impl Into<String>,
    category: &str,
    run: impl Fn(&mut World) + Send + Sync + 'static,
) -> Command {
    Command {
        id: id.into(),
        label: label.into(),
        category: category.into(),
        shortcut: None,
        enabled: true,
        run: Arc::new(run),
    }
}

/// Every command available now.
pub fn collect(world: &World) -> Vec<Command> {
    let mut out: Vec<Command> = Vec::new();
    let editing = crate::ops::is_editing(world);
    let has_selection = primary_entity(world).is_some();
    let keymap = world.get_resource::<Keymap>().cloned().unwrap_or_default();
    let tools: Vec<&'static str> = world
        .get_resource::<crate::tools::ToolRegistry>()
        .map(|t| t.list().into_iter().map(|t| t.0).collect())
        .unwrap_or_default();

    // Editor actions (the same ones shortcuts run).
    for a in EditorAction::all(&tools) {
        if matches!(
            a,
            EditorAction::CommandPalette
                | EditorAction::SearchEverything
                | EditorAction::QuickCreate
        ) {
            continue;
        }
        let enabled = match a {
            EditorAction::Focus
            | EditorAction::Duplicate
            | EditorAction::Delete
            | EditorAction::AlignViewToSelected
            | EditorAction::AlignSelectedToView => has_selection,
            _ => true,
        };
        out.push(Command {
            id: format!("action:{}", a.id()),
            label: a.label(),
            category: a.category().into(),
            shortcut: keymap.shortcut(a),
            enabled,
            run: Arc::new(move |w| crate::keymap::run_action(w, a)),
        });
    }

    // File.
    out.push(cmd("file:new", "New Scene", "File", |w| {
        crate::scene_ops::request(w, crate::scene_ops::SceneAction::New)
    }));
    out.push(cmd("file:reload", "Reload Scene from Disk", "File", |w| {
        crate::scene_ops::request(w, crate::scene_ops::SceneAction::Reload)
    }));
    if let Some(db) = world.get_resource::<crate::assets::AssetDatabase>() {
        let mut scenes: Vec<String> = db
            .records()
            .filter(|r| r.kind == crate::assets::AssetKind::Scene)
            .map(|r| r.path.clone())
            .collect();
        scenes.sort();
        for rel in scenes {
            let r2 = rel.clone();
            out.push(cmd(
                format!("open:{rel}"),
                format!("Open Scene: {rel}"),
                "File",
                move |w| open_scene(w, &r2),
            ));
        }
    }

    // Project & build.
    out.push(cmd(
        "project:settings",
        "Project Settings",
        "Project",
        |w| {
            w.resource_mut::<crate::project_settings::ProjectSettingsUi>()
                .open = true
        },
    ));
    out.push(cmd(
        "project:build_settings",
        "Build Settings",
        "Project",
        |w| {
            let mut u = w.resource_mut::<crate::project_settings::ProjectSettingsUi>();
            u.build_open = true;
            u.toolchain = None;
        },
    ));
    let busy = world
        .get_resource::<crate::packaging::BuildStatus>()
        .is_some_and(|s| s.busy.load(std::sync::atomic::Ordering::SeqCst));
    out.push(Command {
        enabled: !busy,
        ..cmd("project:build", "Build Project", "Project", |w| {
            crate::project_settings::start(w, false);
            w.resource_mut::<crate::project_settings::ProjectSettingsUi>()
                .build_open = true;
        })
    });
    out.push(Command {
        enabled: !busy,
        ..cmd("project:build_run", "Build & Run", "Project", |w| {
            crate::project_settings::start(w, true);
            w.resource_mut::<crate::project_settings::ProjectSettingsUi>()
                .build_open = true;
        })
    });
    out.push(cmd("project:plugins", "Plugins", "Window", |w| {
        if let Some(mut r) = w.get_resource_mut::<crate::plugins::PluginRegistry>() {
            r.window_open = true;
        }
    }));
    out.push(cmd("edit:shortcuts", "Keyboard Shortcuts", "Edit", |w| {
        w.resource_mut::<crate::ux::UxUi>().shortcuts_open = true
    }));
    out.push(cmd(
        "edit:preferences",
        "Preferences (Theme, UI Scale)",
        "Edit",
        |w| w.resource_mut::<crate::ux::UxUi>().preferences_open = true,
    ));
    for c in [
        crate::rust::cargo::CargoCommand::Check,
        crate::rust::cargo::CargoCommand::Build,
        crate::rust::cargo::CargoCommand::Run,
        crate::rust::cargo::CargoCommand::Test,
        crate::rust::cargo::CargoCommand::Clippy,
        crate::rust::cargo::CargoCommand::Fmt,
    ] {
        out.push(cmd(
            format!("rust:{}", c.label()),
            format!("cargo {}", c.label()),
            "Rust",
            move |w| crate::rust::cargo::run(w, c),
        ));
    }
    out.push(cmd("rust:new_script", "New Rust Script", "Rust", |w| {
        w.resource_mut::<crate::ui::problems::NewScriptDialog>()
            .open = true
    }));

    // Paths.
    out.extend(crate::path_edit::commands(world));

    // Panels and tabs.
    for tab in BottomTab::ALL {
        out.push(cmd(
            format!("tab:{}", tab.name()),
            format!("Open {}", tab.name()),
            "Window",
            move |w| {
                let mut v = w.resource_mut::<PanelVisibility>();
                v.bottom = true;
                v.bottom_tab = tab;
            },
        ));
    }
    out.push(cmd(
        "panel:hierarchy",
        "Toggle Hierarchy Panel",
        "Window",
        |w| {
            let mut v = w.resource_mut::<PanelVisibility>();
            v.hierarchy = !v.hierarchy;
        },
    ));
    out.push(cmd(
        "panel:inspector",
        "Toggle Inspector Panel",
        "Window",
        |w| {
            let mut v = w.resource_mut::<PanelVisibility>();
            v.inspector = !v.inspector;
        },
    ));
    out.push(cmd("panel:bottom", "Toggle Bottom Panel", "Window", |w| {
        let mut v = w.resource_mut::<PanelVisibility>();
        v.bottom = !v.bottom;
    }));

    // Debug views (disabled when the feature isn't loaded, e.g. headless).
    fn toggle<
        R: Resource + bevy::ecs::component::Component<Mutability = bevy::ecs::component::Mutable>,
    >(
        world: &World,
        id: &str,
        label: &str,
        f: fn(&mut R),
    ) -> Command {
        Command {
            enabled: world.contains_resource::<R>(),
            ..cmd(id, label, "View", move |w| {
                if let Some(mut r) = w.get_resource_mut::<R>() {
                    f(&mut r);
                }
            })
        }
    }
    out.push(toggle::<crate::physics::PhysicsDebugView>(
        world,
        "toggle:physics_debug",
        "Toggle Physics Debug",
        |v| v.colliders = !v.colliders,
    ));
    out.push(toggle::<crate::nav_edit::NavDebugView>(
        world,
        "toggle:nav_debug",
        "Toggle Navigation Debug",
        |v| v.nav_mesh = !v.nav_mesh,
    ));
    out.push(toggle::<crate::viewport::ViewportSettings>(
        world,
        "toggle:environment",
        "Toggle Environment Preview",
        |v| v.preview_environment = !v.preview_environment,
    ));
    out.push(toggle::<crate::viewport::ViewportSettings>(
        world,
        "toggle:camera_preview",
        "Toggle Camera Preview",
        |v| v.camera_preview = !v.camera_preview,
    ));

    // Layouts and themes.
    for l in crate::layout::all(world) {
        let n = l.name.clone();
        out.push(cmd(
            format!("layout:{n}"),
            format!("Layout: {n}"),
            "Window",
            move |w| {
                crate::layout::apply_named(w, &n);
            },
        ));
    }
    for t in crate::theme::ThemeKind::ALL {
        out.push(cmd(
            format!("theme:{t:?}"),
            format!("Theme: {t:?}"),
            "Window",
            move |w| w.resource_mut::<crate::ux::UxPrefs>().theme.kind = t,
        ));
    }

    // Create entries (also the Quick Create popup).
    out.extend(create_commands(world, editing));

    // Add Component to the selection.
    if editing && has_selection {
        for c in crate::ui::components::library(world) {
            let tid = c.type_id;
            out.push(cmd(
                format!("add:{}", c.name),
                format!("Add Component: {}", c.name),
                "Component",
                move |w| crate::ui::components::add_to_selection(w, tid),
            ));
        }
    }

    // Plugins: menu items, windows, registered commands.
    if let Some(reg) = world.get_resource::<crate::plugins::PluginRegistry>() {
        for m in reg
            .menus
            .iter()
            .filter(|m| reg.is_active(m.owner) && !m.failed)
        {
            let path = m.path.clone();
            let enabled = m.enabled.as_ref().is_none_or(|f| f(world));
            out.push(Command {
                enabled,
                ..cmd(
                    format!("menu:{path}"),
                    path.replace('/', " › "),
                    "Plugin",
                    move |w| {
                        crate::plugins::run_menu_path(w, &path);
                    },
                )
            });
        }
        for win in reg
            .windows
            .iter()
            .filter(|x| reg.is_active(x.owner) && !x.failed)
        {
            let id = win.id.clone();
            out.push(cmd(
                format!("window:{id}"),
                format!("Open Window: {}", win.title),
                "Plugin",
                move |w| {
                    if let Some(x) = w
                        .resource_mut::<crate::plugins::PluginRegistry>()
                        .windows
                        .iter_mut()
                        .find(|x| x.id == id)
                    {
                        x.open = true;
                    }
                },
            ));
        }
        if let Some(cr) = world.get_resource::<CommandRegistry>() {
            for (owner, id, label, run) in &cr.commands {
                if reg.is_active(owner) {
                    let run = run.clone();
                    out.push(Command {
                        id: format!("plugin:{id}"),
                        label: label.clone(),
                        category: "Plugin".into(),
                        shortcut: None,
                        enabled: true,
                        run,
                    });
                }
            }
        }
    }
    out
}

fn create_commands(world: &World, editing: bool) -> Vec<Command> {
    let mut out = Vec::new();
    if !editing {
        return out;
    }
    if let Some(reg) = world.get_resource::<crate::create::CreateRegistry>() {
        for e in &reg.entries {
            let path = e.path.clone();
            out.push(cmd(
                format!("create:{path}"),
                format!("Create: {}", path.replace('/', " › ")),
                "Create",
                move |w| {
                    crate::create::create_entry_at(w, &path, None, None);
                },
            ));
        }
    }
    if let Some(db) = world.get_resource::<crate::assets::AssetDatabase>() {
        for r in db
            .records()
            .filter(|r| r.kind == crate::assets::AssetKind::Prefab)
        {
            let id = r.uuid;
            out.push(cmd(
                format!("create:prefab:{}", r.path),
                format!("Create: Prefab › {}", r.path),
                "Create",
                move |w| {
                    crate::create::perform(w, crate::create::CreateItem::Prefab(id), None);
                },
            ));
        }
    }
    out
}

fn open_scene(world: &mut World, rel: &str) {
    let abs = world
        .resource::<crate::assets::AssetDatabase>()
        .abs_path(rel);
    crate::scene_ops::request(world, crate::scene_ops::SceneAction::Open(abs));
}

/// Run a command by id (tests, plugins, smoke). False if unknown or disabled.
pub fn run_command(world: &mut World, id: &str) -> bool {
    match collect(world).into_iter().find(|c| c.id == id && c.enabled) {
        Some(c) => {
            remember(world, &c.id);
            (c.run)(world);
            true
        }
        None => false,
    }
}

fn remember(world: &mut World, id: &str) {
    if let Some(mut p) = world.get_resource_mut::<crate::ux::UxPrefs>() {
        p.recent_commands.retain(|c| c != id);
        p.recent_commands.insert(0, id.to_string());
        p.recent_commands.truncate(20);
    }
}

// ================================================================ fuzzy matching

/// Score `text` against `query`: `None` when some query word doesn't match.
/// Each whitespace-separated word must appear as a subsequence; contiguous
/// runs, word starts and an exact prefix score higher. Case-insensitive.
pub fn fuzzy_score(query: &str, text: &str) -> Option<i32> {
    let t: Vec<char> = text.to_lowercase().chars().collect();
    let mut total = 0;
    for word in query.to_lowercase().split_whitespace() {
        let q: Vec<char> = word.chars().collect();
        if let Some(pos) = find_sub(&t, &q) {
            // Substring: strong, stronger at a word start or the beginning.
            let start_bonus = if pos == 0 {
                30
            } else if !t[pos - 1].is_alphanumeric() {
                20
            } else {
                0
            };
            total += 100 + q.len() as i32 * 4 + start_bonus;
            continue;
        }
        let mut ti = 0;
        let mut score = 0;
        let mut prev: Option<usize> = None;
        for qc in &q {
            let found = (ti..t.len()).find(|i| t[*i] == *qc)?;
            score += 4;
            if prev == Some(found.wrapping_sub(1)) {
                score += 6;
            }
            if found == 0 || !t[found - 1].is_alphanumeric() {
                score += 8;
            }
            prev = Some(found);
            ti = found + 1;
        }
        total += score - (t.len() as i32 / 8);
    }
    Some(total)
}

fn find_sub(t: &[char], q: &[char]) -> Option<usize> {
    if q.is_empty() || q.len() > t.len() {
        return None;
    }
    (0..=t.len() - q.len()).find(|i| t[*i..*i + q.len()] == *q)
}

// ================================================================ search index

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SearchKind {
    Command,
    Entity,
    Component,
    Scene,
    Prefab,
    Asset,
    Script,
    Setting,
    Bookmark,
    /// A line of Rust source (`#` search).
    Text,
}

impl SearchKind {
    pub fn label(self) -> &'static str {
        match self {
            SearchKind::Command => "Command",
            SearchKind::Entity => "Entity",
            SearchKind::Component => "Component",
            SearchKind::Scene => "Scene",
            SearchKind::Prefab => "Prefab",
            SearchKind::Asset => "Asset",
            SearchKind::Script => "Script",
            SearchKind::Setting => "Setting",
            SearchKind::Bookmark => "Bookmark",
            SearchKind::Text => "Code",
        }
    }
}

#[derive(Clone)]
pub struct SearchItem {
    pub kind: SearchKind,
    pub label: String,
    pub detail: String,
    /// Extra text matched but not shown (component docs, setting fields).
    pub keywords: String,
    pub enabled: bool,
    /// Recent/favourite items get a boost and show on an empty query.
    pub boost: i32,
    pub run: CommandFn,
}

impl std::fmt::Debug for SearchItem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?} {} ({})", self.kind, self.label, self.detail)
    }
}

/// Build the Search Everything index (once per popup opening).
pub fn search_index(world: &World) -> Vec<SearchItem> {
    let mut out: Vec<SearchItem> = Vec::new();
    let recent_cmds = world
        .get_resource::<crate::ux::UxPrefs>()
        .map(|p| p.recent_commands.clone())
        .unwrap_or_default();
    for c in collect(world) {
        let boost = recent_cmds
            .iter()
            .position(|r| *r == c.id)
            .map(|i| 40 - i as i32)
            .unwrap_or(0);
        let detail = match &c.shortcut {
            Some(s) => format!("{} · {s}", c.category),
            None => c.category.clone(),
        };
        out.push(SearchItem {
            kind: SearchKind::Command,
            label: c.label,
            detail,
            keywords: c.id,
            enabled: c.enabled,
            boost,
            run: c.run,
        });
    }

    // Entities (scene objects).
    let mut q = world
        .try_query_filtered::<(Entity, &EditorId, Option<&Name>), With<SceneObject>>()
        .unwrap();
    for (e, id, name) in q.iter(world) {
        let id = *id;
        let label = name
            .map(|n| n.to_string())
            .unwrap_or_else(|| format!("Entity {e}"));
        let parent = world
            .get::<ChildOf>(e)
            .and_then(|c| world.get::<Name>(c.parent()))
            .map(|n| format!(" · in {n}"))
            .unwrap_or_default();
        out.push(SearchItem {
            kind: SearchKind::Entity,
            label,
            detail: format!("{}{parent}", &id.uuid().simple().to_string()[..8]),
            keywords: String::new(),
            enabled: true,
            boost: 5,
            run: Arc::new(move |w| {
                w.resource_mut::<Selection>().set(id);
                if let Some(e) = find_entity(w, id) {
                    if w.query::<&crate::viewport::EditorCamera>()
                        .iter(w)
                        .next()
                        .is_some()
                    {
                        crate::viewport::focus_on(w, e);
                    }
                }
            }),
        });
    }

    // Components in the scene (select every object that has one).
    for c in crate::ui::components::library(world) {
        let n = count_with(world, c.type_id);
        if n == 0 {
            continue;
        }
        let tid = c.type_id;
        out.push(SearchItem {
            kind: SearchKind::Component,
            label: c.name.clone(),
            detail: format!("{} · on {n} object(s)", c.category),
            keywords: c.summary.clone().unwrap_or_default(),
            enabled: true,
            boost: 0,
            run: Arc::new(move |w| crate::ui::components::select_all_with(w, tid)),
        });
    }

    // Assets: scenes, prefabs, everything else.
    if let Some(db) = world.get_resource::<crate::assets::AssetDatabase>() {
        let prefs = world
            .get_resource::<crate::assets::EditorPrefs>()
            .cloned()
            .unwrap_or_default();
        for r in db.records() {
            let (kind, rel, id) = (r.kind, r.path.clone(), r.uuid);
            let boost = if prefs.favorites.contains(&id) { 30 } else { 0 }
                + prefs
                    .recent_assets
                    .iter()
                    .position(|x| *x == id)
                    .map(|i| 20 - i as i32)
                    .unwrap_or(0)
                + prefs
                    .recent_scenes
                    .iter()
                    .position(|x| *x == rel)
                    .map(|i| 25 - i as i32)
                    .unwrap_or(0);
            let search_kind = match kind {
                crate::assets::AssetKind::Scene => SearchKind::Scene,
                crate::assets::AssetKind::Prefab => SearchKind::Prefab,
                _ => SearchKind::Asset,
            };
            let name = rel.rsplit('/').next().unwrap_or(&rel).to_string();
            let fav = if prefs.favorites.contains(&id) {
                format!("{}  ", crate::icons::STAR)
            } else {
                String::new()
            };
            let run: CommandFn = if search_kind == SearchKind::Scene {
                let rel = rel.clone();
                Arc::new(move |w| open_scene(w, &rel))
            } else {
                Arc::new(move |w| reveal_asset(w, id))
            };
            out.push(SearchItem {
                kind: search_kind,
                label: format!("{fav}{name}"),
                detail: format!("{} · {rel}", kind.label()),
                keywords: rel,
                enabled: true,
                boost,
                run,
            });
        }
    }

    // Scripts: declarations in the workspace's Rust sources.
    if let Some(index) = world.get_resource::<crate::rust::SourceIndex>() {
        // One entry per declaration (the index also keys nested items by bare name).
        let mut decls: Vec<(&(String, String), &(PathBuf, usize))> = index.items().collect();
        decls.sort_by_key(|((_, n), _)| std::cmp::Reverse(n.len()));
        let mut seen = std::collections::HashSet::new();
        for ((krate, name), (file, line)) in decls {
            if !seen.insert((file.clone(), *line)) {
                continue;
            }
            let (file, line) = (file.clone(), *line);
            let short = file
                .file_name()
                .map(|f| f.to_string_lossy().to_string())
                .unwrap_or_default();
            out.push(SearchItem {
                kind: SearchKind::Script,
                label: name.clone(),
                detail: format!("{krate} · {short}:{line}"),
                keywords: String::new(),
                enabled: true,
                boost: 0,
                run: Arc::new(move |w| crate::rust::open_in_editor(w, &file, line, 1)),
            });
        }
    }

    // Code lines for `#` full-text search.
    if let Some(text) = world.get_resource::<SourceText>() {
        for (file, lines) in &text.files {
            let short = file
                .file_name()
                .map(|f| f.to_string_lossy().to_string())
                .unwrap_or_default();
            for (n, line) in lines.iter().enumerate() {
                let t = line.trim();
                if t.is_empty() {
                    continue;
                }
                let (file, line_no) = (file.clone(), n + 1);
                out.push(SearchItem {
                    kind: SearchKind::Text,
                    label: t.chars().take(100).collect(),
                    detail: format!("{short}:{line_no}"),
                    keywords: t.to_lowercase(),
                    enabled: true,
                    boost: 0,
                    run: Arc::new(move |w| crate::rust::open_in_editor(w, &file, line_no, 1)),
                });
            }
        }
    }

    // Project settings: categories and their fields.
    for (cat, fields) in setting_fields(world) {
        let c = cat;
        out.push(SearchItem {
            kind: SearchKind::Setting,
            label: format!("Project Settings › {c:?}"),
            detail: fields.join(", "),
            keywords: fields.join(" "),
            enabled: true,
            boost: 0,
            run: Arc::new(move |w| {
                let mut u = w.resource_mut::<crate::project_settings::ProjectSettingsUi>();
                u.open = true;
                u.category = c;
            }),
        });
    }

    // Scene-view bookmarks.
    if let Some(prefs) = world.get_resource::<crate::assets::EditorPrefs>() {
        for (i, b) in prefs
            .bookmarks_for(&crate::viewport::bookmark_scene_key(world))
            .iter()
            .enumerate()
        {
            if b.is_some() && i > 0 {
                let slot = i as u8;
                out.push(SearchItem {
                    kind: SearchKind::Bookmark,
                    label: format!("View Bookmark {slot}"),
                    detail: format!("Alt+{slot}"),
                    keywords: "camera view".into(),
                    enabled: true,
                    boost: 0,
                    run: Arc::new(move |w| crate::viewport::recall_bookmark(w, slot)),
                });
            }
        }
    }
    out
}

fn find_entity(world: &mut World, id: EditorId) -> Option<Entity> {
    world
        .query::<(Entity, &EditorId)>()
        .iter(world)
        .find(|(_, i)| **i == id)
        .map(|(e, _)| e)
}

/// Entities with a component, summed over archetypes (no entity scan).
pub fn count_with(world: &World, tid: std::any::TypeId) -> usize {
    let Some(cid) = world.components().get_id(tid) else {
        return 0;
    };
    world
        .archetypes()
        .iter()
        .filter(|a| a.contains(cid))
        .map(|a| a.len() as usize)
        .sum()
}

/// Select an asset in the browser (and its folder), and record it as recent.
pub fn reveal_asset(world: &mut World, id: becy_runtime::AssetUuid) {
    let Some(rel) = world
        .resource::<crate::assets::AssetDatabase>()
        .get(id)
        .map(|r| r.path.clone())
    else {
        return;
    };
    let ents = world.resource::<Selection>().ids().to_vec();
    {
        let mut sel = world.resource_mut::<crate::assets::AssetSelection>();
        sel.select(id, &ents);
        sel.folder = rel
            .rsplit_once('/')
            .map(|(d, _)| d.to_string())
            .unwrap_or_default();
    }
    world
        .resource_mut::<crate::assets::EditorPrefs>()
        .touch_asset(id);
    let mut v = world.resource_mut::<PanelVisibility>();
    v.bottom = true;
    v.bottom_tab = BottomTab::Assets;
}

/// Field names per settings category, from reflection.
fn setting_fields(world: &World) -> Vec<(crate::project_settings::Category, Vec<String>)> {
    use crate::project_settings::Category;
    use bevy::reflect::{ReflectRef, structs::Struct};
    let Some(s) = world.get_resource::<ProjectSettings>() else {
        return Vec::new();
    };
    let names = |v: &dyn Struct| {
        (0..v.field_len())
            .filter_map(|i| v.name_at(i).map(crate::ui::reflect_ui::pretty))
            .collect::<Vec<_>>()
    };
    let mut out = Vec::new();
    for c in Category::ALL {
        let value: &dyn PartialReflect = match c {
            Category::Project => &s.project,
            Category::Rendering => &s.rendering,
            Category::Input => &s.input,
            Category::Audio => &s.audio,
            Category::Physics => &s.physics,
            Category::Gameplay => &s.gameplay,
            Category::Build => &s.build,
            Category::Plugins => &s.plugins,
        };
        let mut fields = match value.reflect_ref() {
            ReflectRef::Struct(st) => names(st),
            _ => Vec::new(),
        };
        if c == Category::Input {
            fields.extend(s.input.actions.iter().map(|a| a.name.clone()));
        }
        out.push((c, fields));
    }
    out
}

// ================================================================ popup

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PopupMode {
    #[default]
    Everything,
    Commands,
    Create,
}

#[derive(Resource, Default)]
pub struct CommandPopup {
    pub open: bool,
    pub query: String,
    pub selected: usize,
    pub index: Vec<SearchItem>,
    /// Focus the text field on the next draw.
    focus: bool,
    /// Bumped each time it opens (its entrance plays once per opening).
    opened: u64,
}

/// The workspace's Rust sources, line by line (for `#` search).
#[derive(Resource, Default)]
pub struct SourceText {
    pub files: Vec<(PathBuf, Vec<String>)>,
    built: Option<std::time::Instant>,
}

/// Re-read the workspace's `.rs` files (at most every 5 s; capped in size).
pub fn refresh_source_text(world: &mut World) {
    let stale = world
        .get_resource::<SourceText>()
        .and_then(|t| t.built)
        .is_none_or(|t| t.elapsed() > std::time::Duration::from_secs(5));
    if !stale {
        return;
    }
    let Some(project) = world.get_resource::<crate::rust::RustProject>().cloned() else {
        return;
    };
    let mut files = Vec::new();
    let mut total = 0usize;
    'outer: for src in project.source_dirs() {
        for entry in walkdir::WalkDir::new(&src)
            .into_iter()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "rs"))
        {
            let Ok(text) = std::fs::read_to_string(entry.path()) else {
                continue;
            };
            total += text.len();
            files.push((
                entry.path().to_path_buf(),
                text.lines().map(String::from).collect(),
            ));
            if files.len() >= 3000 || total > 32 << 20 {
                break 'outer;
            }
        }
    }
    world.insert_resource(SourceText {
        files,
        built: Some(std::time::Instant::now()),
    });
}

/// Open the popup in a mode (`>` and `+` prefixes switch modes too).
pub fn open_popup(world: &mut World, mode: PopupMode) {
    refresh_source_text(world);
    let index = search_index(world);
    let mut p = world.resource_mut::<CommandPopup>();
    p.open = true;
    p.selected = 0;
    p.focus = true;
    p.opened += 1;
    p.index = index;
    p.query = match mode {
        PopupMode::Everything => String::new(),
        PopupMode::Commands => "> ".into(),
        PopupMode::Create => "+ ".into(),
    };
}

/// Ranked results for a query (`>` = commands, `+` = create, `@` = entities).
pub fn results(index: &[SearchItem], query: &str, limit: usize) -> Vec<SearchItem> {
    let q = query.trim_start();
    let (filter, q): (Box<dyn Fn(&SearchItem) -> bool>, &str) = if let Some(r) = q.strip_prefix('>')
    {
        (
            Box::new(|i: &SearchItem| {
                i.kind == SearchKind::Command && i.detail.split(" · ").next() != Some("Create")
            }),
            r,
        )
    } else if let Some(r) = q.strip_prefix('+') {
        (
            Box::new(|i: &SearchItem| {
                i.kind == SearchKind::Command && i.detail.starts_with("Create")
            }),
            r,
        )
    } else if let Some(r) = q.strip_prefix('@') {
        (Box::new(|i: &SearchItem| i.kind == SearchKind::Entity), r)
    } else if let Some(r) = q.strip_prefix('#') {
        // Full-text code search: plain case-insensitive substring, in file order.
        let needle = r.trim().to_lowercase();
        if needle.len() < 2 {
            return Vec::new();
        }
        return index
            .iter()
            .filter(|i| i.kind == SearchKind::Text && i.keywords.contains(&needle))
            .take(limit)
            .cloned()
            .collect();
    } else {
        (Box::new(|i: &SearchItem| i.kind != SearchKind::Text), q)
    };
    let q = q.trim();
    let narrowed = query.trim_start().starts_with(['>', '+', '@']);
    let mut scored: Vec<(i32, &SearchItem)> = index
        .iter()
        .filter(|i| filter(i))
        .filter_map(|i| {
            if q.is_empty() {
                // A chosen mode lists everything in it; recents first.
                return (i.boost > 0 || narrowed).then_some((i.boost, i));
            }
            let s = fuzzy_score(q, &i.label)
                .map(|s| s + 20)
                .or_else(|| fuzzy_score(q, &i.keywords).map(|s| s / 2))
                .or_else(|| fuzzy_score(q, &i.detail).map(|s| s / 3))?;
            Some((s + i.boost + if i.enabled { 0 } else { -50 }, i))
        })
        .collect();
    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.label.len().cmp(&b.1.label.len()))
    });
    scored
        .into_iter()
        .take(limit)
        .map(|(_, i)| i.clone())
        .collect()
}

/// The palette's order: results grouped by kind, groups in the order of their
/// best match (cmdk). With nothing typed, entities are a short sample so that
/// recent commands aren't buried.
pub fn grouped(found: Vec<SearchItem>, sample_entities: bool) -> Vec<SearchItem> {
    let mut groups: Vec<Vec<SearchItem>> = Vec::new();
    for item in found {
        match groups.iter_mut().find(|g| g[0].kind == item.kind) {
            Some(g) => {
                if !(sample_entities && item.kind == SearchKind::Entity && g.len() >= 6) {
                    g.push(item);
                }
            }
            None => groups.push(vec![item]),
        }
    }
    groups.into_iter().flatten().collect()
}

impl SearchKind {
    fn heading(self) -> &'static str {
        match self {
            SearchKind::Command => "Commands",
            SearchKind::Entity => "Objects",
            SearchKind::Component => "Components",
            SearchKind::Scene => "Scenes",
            SearchKind::Prefab => "Prefabs",
            SearchKind::Asset => "Assets",
            SearchKind::Script => "Scripts",
            SearchKind::Setting => "Settings",
            SearchKind::Bookmark => "Bookmarks",
            SearchKind::Text => "Text in code",
        }
    }
    fn icon(self) -> &'static str {
        use crate::icons as i;
        match self {
            SearchKind::Command => i::TERMINAL_WINDOW,
            SearchKind::Entity => i::CUBE,
            SearchKind::Component => i::PUZZLE_PIECE,
            SearchKind::Scene => i::FILM_SLATE,
            SearchKind::Prefab => i::PACKAGE,
            SearchKind::Asset => i::FILE,
            SearchKind::Script => i::CODE,
            SearchKind::Setting => i::GEAR_SIX,
            SearchKind::Bookmark => i::BOOKMARK_SIMPLE,
            SearchKind::Text => i::TEXT_AA,
        }
    }
}

const MODES: [(&str, &str, char); 4] = [
    ("Commands", crate::icons::TERMINAL_WINDOW, '>'),
    ("Create", crate::icons::PLUS, '+'),
    ("Objects", crate::icons::CUBE, '@'),
    ("Code", crate::icons::CODE, '#'),
];
const ROW_H: f32 = 34.0;
const HEADING_H: f32 = 28.0;

/// A label with the part that was typed picked out.
fn match_job(
    label: &str,
    query: &str,
    color: egui::Color32,
    hit: egui::Color32,
) -> egui::text::LayoutJob {
    let font = egui::FontId::proportional(crate::design::font::BODY);
    let mut job = egui::text::LayoutJob::default();
    let q: Vec<char> = query.to_lowercase().chars().collect();
    let chars: Vec<char> = label.chars().collect();
    // Case folding can change lengths; compare one character at a time.
    let same = |a: char, b: char| a.to_lowercase().next() == Some(b);
    let at = if q.is_empty() {
        None
    } else {
        chars
            .windows(q.len())
            .position(|w| w.iter().zip(&q).all(|(a, b)| same(*a, *b)))
    };
    let (a, b) = at.map(|a| (a, a + q.len())).unwrap_or((0, 0));
    for (part, c) in [
        (&chars[..a], color),
        (&chars[a..b], hit),
        (&chars[b..], color),
    ] {
        if !part.is_empty() {
            job.append(
                &part.iter().collect::<String>(),
                0.0,
                egui::TextFormat::simple(font.clone(), c),
            );
        }
    }
    job.wrap = egui::text::TextWrapping::truncate_at_width(f32::INFINITY);
    job
}

/// Draw the popup (Search Everything / Command Palette / Quick Create).
pub fn popup_ui(world: &mut World, ctx: &egui::Context) {
    use crate::design::{self, Tone, font, motion, radius, space};
    if !world.resource::<CommandPopup>().open {
        return;
    }
    let (mut query, mut selected, focus, opened) = {
        let p = world.resource::<CommandPopup>();
        (p.query.clone(), p.selected, p.focus, p.opened)
    };
    let anim = egui::Id::new(("palette", opened));
    if motion::since(ctx, anim).is_none() {
        motion::trigger(ctx, anim);
    }
    let enter = motion::progress(ctx, anim, 0.18);
    let mode = query
        .trim_start()
        .chars()
        .next()
        .filter(|c| MODES.iter().any(|m| m.2 == *c));
    let typed = if mode.is_some() {
        query.trim_start()[1..].trim().to_string()
    } else {
        query.trim().to_string()
    };
    let found = grouped(
        results(&world.resource::<CommandPopup>().index, &query, 80),
        query.trim().is_empty(),
    );
    let (up, down, home, end, enter_key, escape) = ctx.input(|i| {
        let k = |k| i.key_pressed(k);
        (
            k(egui::Key::ArrowUp),
            k(egui::Key::ArrowDown),
            i.modifiers.command && k(egui::Key::ArrowUp),
            i.modifiers.command && k(egui::Key::ArrowDown),
            k(egui::Key::Enter),
            k(egui::Key::Escape),
        )
    });
    let last = found.len().saturating_sub(1);
    if home {
        selected = 0;
    } else if end {
        selected = last;
    } else if down {
        // Past an end comes back around.
        selected = if selected >= last { 0 } else { selected + 1 };
    } else if up {
        selected = if selected == 0 { last } else { selected - 1 };
    }
    selected = selected.min(last);
    let moved_by_key = up || down;
    let mut run: Option<SearchItem> = if enter_key {
        found.get(selected).cloned().filter(|i| i.enabled)
    } else {
        None
    };
    let mut close = escape || run.is_some();
    let screen = ctx.content_rect();
    let width = (screen.width() * 0.5)
        .clamp(380.0, 660.0)
        .min(screen.width() - 24.0);
    let list_h = (screen.height() - 240.0).clamp(120.0, 400.0);
    let set_mode = |query: &mut String, c: char| {
        *query = if mode == Some(c) {
            typed.clone()
        } else {
            format!("{c} {typed}")
        }
    };
    let mut refocus = focus;
    // The editor steps back behind it.
    let scrim = egui::Area::new(egui::Id::new("palette_scrim"))
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min)
        .constrain(false)
        .show(ctx, |ui| {
            ui.allocate_response(screen.size(), egui::Sense::CLICK);
            ui.painter().rect_filled(
                screen,
                0.0,
                egui::Color32::from_black_alpha((90.0 * enter) as u8),
            );
        });
    let area = egui::Area::new(egui::Id::new("command_popup"))
        .order(egui::Order::Foreground)
        .anchor(
            egui::Align2::CENTER_TOP,
            egui::vec2(0.0, 78.0 - 8.0 * (1.0 - enter)),
        )
        .show(ctx, |ui| {
            ui.multiply_opacity(0.3 + 0.7 * enter);
            let s = design::surfaces_of(ui);
            let frame = egui::Frame::new()
                .fill(ui.visuals().window_fill)
                .stroke(egui::Stroke::new(1.0, s.border_strong))
                .corner_radius(egui::CornerRadius::same(radius::LG + 4))
                .shadow(design::Elevation::Overlay.shadow(s.dark));
            frame.show(ui, |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing = egui::vec2(space::SM, 0.0);
                // ---------- input
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(14, 11))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(crate::icons::MAGNIFYING_GLASS)
                                    .size(font::HEADING)
                                    .color(s.text_weak),
                            );
                            let hint = match mode {
                                Some('>') => "Run a command…",
                                Some('+') => "Create…",
                                Some('@') => "Find an object…",
                                Some('#') => "Search the code…",
                                _ => "Search objects, assets, commands and settings…",
                            };
                            let r = ui.add(
                                egui::TextEdit::singleline(&mut query)
                                    .hint_text(hint)
                                    .frame(egui::Frame::NONE)
                                    .desired_width(f32::INFINITY)
                                    .font(egui::FontId::proportional(font::TITLE + 1.0)),
                            );
                            if r.changed() {
                                selected = 0;
                            }
                            if refocus {
                                r.request_focus();
                            }
                        });
                    });
                let line = |ui: &mut egui::Ui| {
                    let r = ui.available_rect_before_wrap();
                    ui.painter()
                        .hline(r.x_range(), r.top(), egui::Stroke::new(1.0, s.border));
                };
                line(ui);
                // ---------- results
                if found.is_empty() {
                    ui.vertical_centered(|ui| {
                        ui.add_space(space::XXXL);
                        ui.label(
                            RichText::new(if typed.is_empty() {
                                crate::icons::MAGNIFYING_GLASS
                            } else {
                                crate::icons::QUESTION
                            })
                            .size(design::size::ICON_XL)
                            .color(s.text_weak),
                        );
                        ui.add_space(space::MD);
                        ui.label(
                            RichText::new(if typed.is_empty() {
                                "Type to search".to_string()
                            } else {
                                format!("Nothing matches \u{201c}{typed}\u{201d}")
                            })
                            .color(s.text_strong),
                        );
                        ui.add_space(space::XS);
                        ui.label(
                            RichText::new("Try another word, or narrow the search below.")
                                .size(font::SMALL)
                                .color(s.text_weak),
                        );
                        ui.add_space(space::XXXL);
                    });
                } else {
                    // Every row's place is known up front: the highlight glides between them.
                    let mut ys = Vec::with_capacity(found.len());
                    let mut y = 4.0;
                    for (i, item) in found.iter().enumerate() {
                        if i == 0 || found[i - 1].kind != item.kind {
                            y += HEADING_H;
                        }
                        ys.push(y);
                        y += ROW_H;
                    }
                    let total = y + 6.0;
                    let pointer_moved = ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO);
                    egui::ScrollArea::vertical()
                        .id_salt("palette_list")
                        .max_height(list_h)
                        .show(ui, |ui| {
                            let (content, _) = ui.allocate_exact_size(
                                egui::vec2(ui.available_width(), total),
                                egui::Sense::hover(),
                            );
                            let left = content.left() + 6.0;
                            let right = content.right() - 6.0;
                            let hl_y = motion::slide(ui.ctx(), anim.with("row"), ys[selected]);
                            let hl = egui::Rect::from_min_max(
                                egui::pos2(left, content.top() + hl_y),
                                egui::pos2(right, content.top() + hl_y + ROW_H),
                            );
                            let c = egui::CornerRadius::same(radius::CORNER + 1);
                            ui.painter()
                                .rect_filled(hl, c, ui.visuals().selection.bg_fill);
                            ui.painter().rect_filled(
                                egui::Rect::from_min_size(
                                    hl.min + egui::vec2(0.0, 9.0),
                                    egui::vec2(2.5, ROW_H - 18.0),
                                ),
                                egui::CornerRadius::same(1),
                                Tone::Accent.color(),
                            );
                            for (i, item) in found.iter().enumerate() {
                                let top = content.top() + ys[i];
                                if i == 0 || found[i - 1].kind != item.kind {
                                    ui.painter().text(
                                        egui::pos2(left + 8.0, top - 9.0),
                                        egui::Align2::LEFT_CENTER,
                                        item.kind.heading(),
                                        egui::FontId::proportional(font::SMALL),
                                        s.text_weak,
                                    );
                                }
                                let r = egui::Rect::from_min_max(
                                    egui::pos2(left, top),
                                    egui::pos2(right, top + ROW_H),
                                );
                                if i == selected && moved_by_key {
                                    // Bring the group's name along with its first row.
                                    ui.scroll_to_rect(
                                        if i == 0 {
                                            r.expand2(egui::vec2(0.0, HEADING_H))
                                        } else {
                                            r
                                        },
                                        None,
                                    );
                                }
                                if !ui.is_rect_visible(r) {
                                    continue;
                                }
                                let resp =
                                    ui.interact(r, anim.with(("item", i)), egui::Sense::CLICK);
                                resp.widget_info(|| {
                                    egui::WidgetInfo::selected(
                                        egui::WidgetType::Button,
                                        item.enabled,
                                        i == selected,
                                        &item.label,
                                    )
                                });
                                if resp.hovered() {
                                    if pointer_moved {
                                        selected = i;
                                    }
                                    ui.ctx().set_cursor_icon(if item.enabled {
                                        egui::CursorIcon::PointingHand
                                    } else {
                                        egui::CursorIcon::NotAllowed
                                    });
                                }
                                let p = ui.painter();
                                let dim = if item.enabled { 1.0 } else { 0.45 };
                                let cy = r.center().y;
                                let icon_c = if i == selected {
                                    Tone::Accent.color()
                                } else {
                                    s.text_weak
                                };
                                p.text(
                                    egui::pos2(left + 18.0, cy),
                                    egui::Align2::CENTER_CENTER,
                                    item.kind.icon(),
                                    egui::FontId::proportional(font::TITLE),
                                    icon_c.gamma_multiply(dim),
                                );
                                // A command's shortcut is the end of its detail; show it as key caps.
                                let (detail, keys) = match item.detail.split_once(" · ") {
                                    Some((d, k)) if item.kind == SearchKind::Command => {
                                        (d, Some(k))
                                    }
                                    _ => (item.detail.as_str(), None),
                                };
                                let mut edge = r.right() - 10.0;
                                if let Some(k) = keys {
                                    let g = p.layout_no_wrap(
                                        k.to_string(),
                                        egui::FontId::monospace(font::CAPTION + 0.5),
                                        s.text,
                                    );
                                    let k = egui::Rect::from_min_max(
                                        egui::pos2(edge - g.size().x - 10.0, cy - 9.0),
                                        egui::pos2(edge, cy + 9.0),
                                    );
                                    p.rect(
                                        k,
                                        egui::CornerRadius::same(radius::CORNER),
                                        s.sunken,
                                        egui::Stroke::new(1.0, s.border_strong),
                                        egui::StrokeKind::Inside,
                                    );
                                    p.galley(k.center() - g.size() / 2.0, g, s.text);
                                    edge = k.left() - 8.0;
                                }
                                let mut job = match_job(
                                    &item.label,
                                    &typed,
                                    s.text_strong.gamma_multiply(dim),
                                    Tone::Accent.color(),
                                );
                                job.wrap.max_width = (edge - left - 40.0).max(40.0);
                                let g = p.layout_job(job);
                                let x = left + 36.0;
                                let label_end = x + g.size().x;
                                p.galley(egui::pos2(x, cy - g.size().y / 2.0), g, s.text_strong);
                                let room = edge - label_end - 16.0;
                                if room > 40.0 && !detail.is_empty() {
                                    let mut job = egui::text::LayoutJob::simple_singleline(
                                        detail.to_string(),
                                        egui::FontId::proportional(font::SMALL),
                                        s.text_weak,
                                    );
                                    job.wrap = egui::text::TextWrapping::truncate_at_width(room);
                                    let g = p.layout_job(job);
                                    p.galley(
                                        egui::pos2(edge - g.size().x, cy - g.size().y / 2.0),
                                        g,
                                        s.text_weak,
                                    );
                                }
                                if resp.clicked() && item.enabled {
                                    run = Some(item.clone());
                                    close = true;
                                }
                            }
                        });
                }
                // ---------- footer: what to search, and the keys
                line(ui);
                egui::Frame::new()
                    .fill(s.chrome.gamma_multiply(0.6))
                    .corner_radius(egui::CornerRadius {
                        nw: 0,
                        ne: 0,
                        sw: radius::LG + 4,
                        se: radius::LG + 4,
                    })
                    .inner_margin(egui::Margin {
                        left: 6,
                        right: 14,
                        top: 7,
                        bottom: 7,
                    })
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            for (label, icon, c) in MODES {
                                let on = mode == Some(c);
                                let text = RichText::new(format!("{icon} {label}"))
                                    .size(font::SMALL)
                                    .color(if on { Tone::Accent.color() } else { s.text });
                                let b = egui::Button::new(text)
                                    .fill(if on {
                                        Tone::Accent.fill(s.dark)
                                    } else {
                                        egui::Color32::TRANSPARENT
                                    })
                                    .frame_when_inactive(on);
                                if ui
                                    .add(b)
                                    .on_hover_text(format!("Or start with {c}"))
                                    .clicked()
                                {
                                    set_mode(&mut query, c);
                                    selected = 0;
                                    refocus = true;
                                }
                            }
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    for (what, keys) in
                                        [("close", "Esc"), ("open", "Enter"), ("move", "↑↓")]
                                    {
                                        if ui.available_width() < 70.0 {
                                            break;
                                        }
                                        ui.label(
                                            RichText::new(what)
                                                .size(font::SMALL)
                                                .color(s.text_weak),
                                        );
                                        design::kbd(ui, keys);
                                    }
                                },
                            );
                        });
                    });
            });
        });
    // Over the viewport's toolbars, which are in the same layer order.
    ctx.move_to_top(scrim.response.layer_id);
    ctx.move_to_top(area.response.layer_id);
    // Click outside closes.
    if ctx.input(|i| i.pointer.any_pressed()) && !area.response.contains_pointer() && !focus {
        close = true;
    }
    {
        let mut p = world.resource_mut::<CommandPopup>();
        p.query = query;
        p.selected = selected;
        p.focus = refocus && !focus;
        if close {
            p.open = false;
            p.index.clear();
        }
    }
    if let Some(item) = run {
        if item.kind == SearchKind::Command {
            remember(world, &item.keywords);
        }
        (item.run)(world);
    }
}
