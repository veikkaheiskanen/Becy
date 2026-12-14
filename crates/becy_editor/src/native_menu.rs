//! The application menu as data: what goes in the macOS menu bar.
//!
//! Every item is a command id from [`crate::commands::collect`] (so labels,
//! availability and plugin menus stay in sync with the command palette), or
//! one of the few app-level ids in [`special`]. [`build`] is pure data and
//! testable headless; `mac_menu` turns it into an `NSMenu` and routes clicks
//! back through [`activate`].

use crate::commands::Command;
use crate::state::*;
use becy_runtime::prelude::PlayState;
use bevy::prelude::*;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};

/// App-level ids that aren't commands.
pub mod special {
    pub const QUIT: &str = "app:quit";
    pub const ABOUT: &str = "app:about";
    pub const PREFERENCES: &str = "app:preferences";
    pub const SEARCH: &str = "palette:search";
    pub const COMMANDS: &str = "palette:commands";
    pub const QUICK_CREATE: &str = "palette:create";
    pub const WELCOME: &str = "help:welcome";
    pub const WORKFLOWS: &str = "help:workflows";
    /// `guide:<workflow id>` starts a workflow.
    pub const GUIDE_PREFIX: &str = "guide:";
}

/// Standard macOS items, provided by the system (`PredefinedMenuItem`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum System {
    Services,
    Hide,
    HideOthers,
    ShowAll,
    Minimize,
    Zoom,
    Fullscreen,
    BringAllToFront,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum MenuNode {
    Item {
        id: String,
        label: String,
        enabled: bool,
        shortcut: Option<String>,
    },
    Check {
        id: String,
        label: String,
        enabled: bool,
        checked: bool,
    },
    Sub {
        label: String,
        items: Vec<MenuNode>,
    },
    System(System),
    Separator,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TopMenu {
    pub label: String,
    pub items: Vec<MenuNode>,
}

struct Ctx {
    cmds: HashMap<String, Command>,
}

impl Ctx {
    /// A command item, or nothing when the command doesn't exist here.
    fn item(&self, id: &str) -> Option<MenuNode> {
        self.cmds.get(id).map(|c| MenuNode::Item {
            id: c.id.clone(),
            label: c.label.clone(),
            enabled: c.enabled,
            shortcut: c.shortcut.clone(),
        })
    }
    fn item_as(&self, id: &str, label: &str) -> Option<MenuNode> {
        self.cmds.get(id).map(|c| MenuNode::Item {
            id: c.id.clone(),
            label: label.to_string(),
            enabled: c.enabled,
            shortcut: c.shortcut.clone(),
        })
    }
    fn prefixed(&self, prefix: &str, strip: &str) -> Vec<MenuNode> {
        let mut v: Vec<&Command> = self
            .cmds
            .values()
            .filter(|c| c.id.starts_with(prefix))
            .collect();
        v.sort_by(|a, b| a.label.cmp(&b.label));
        v.into_iter()
            .map(|c| MenuNode::Item {
                id: c.id.clone(),
                label: c.label.trim_start_matches(strip).to_string(),
                enabled: c.enabled,
                shortcut: c.shortcut.clone(),
            })
            .collect()
    }
}

fn app_item(id: &str, label: &str) -> MenuNode {
    MenuNode::Item {
        id: id.into(),
        label: label.into(),
        enabled: true,
        shortcut: None,
    }
}

fn push(v: &mut Vec<MenuNode>, n: Option<MenuNode>) {
    if let Some(n) = n {
        v.push(n);
    }
}

/// Collapse leading, trailing and doubled separators.
fn tidy(items: Vec<MenuNode>) -> Vec<MenuNode> {
    let mut out: Vec<MenuNode> = Vec::new();
    for n in items {
        let n = match n {
            MenuNode::Sub { label, items } => {
                let items = tidy(items);
                if items.is_empty() {
                    continue;
                }
                MenuNode::Sub { label, items }
            }
            other => other,
        };
        if n == MenuNode::Separator && out.last().is_none_or(|l| *l == MenuNode::Separator) {
            continue;
        }
        out.push(n);
    }
    while out.last() == Some(&MenuNode::Separator) {
        out.pop();
    }
    out
}

/// Nest `create:A/B/C` entries into submenus by path.
fn create_tree(cmds: &[&Command]) -> Vec<MenuNode> {
    #[derive(Default)]
    struct Dir {
        order: Vec<String>,
        dirs: HashMap<String, Dir>,
        items: Vec<MenuNode>,
    }
    fn insert(d: &mut Dir, parts: &[&str], node: MenuNode) {
        if parts.len() <= 1 {
            d.items.push(node);
            return;
        }
        if !d.dirs.contains_key(parts[0]) {
            d.order.push(parts[0].to_string());
        }
        insert(
            d.dirs.entry(parts[0].to_string()).or_default(),
            &parts[1..],
            node,
        );
    }
    fn emit(d: Dir) -> Vec<MenuNode> {
        let Dir {
            order,
            mut dirs,
            items,
        } = d;
        let mut out: Vec<MenuNode> = items;
        for k in order {
            if let Some(sub) = dirs.remove(&k) {
                out.push(MenuNode::Sub {
                    label: k,
                    items: emit(sub),
                });
            }
        }
        out
    }
    let mut root = Dir::default();
    for c in cmds {
        let path = c.id.trim_start_matches("create:");
        let parts: Vec<&str> = path.split('/').collect();
        let leaf = parts.last().copied().unwrap_or(path).to_string();
        insert(
            &mut root,
            &parts,
            MenuNode::Item {
                id: c.id.clone(),
                label: leaf,
                enabled: c.enabled,
                shortcut: None,
            },
        );
    }
    emit(root)
}

/// The whole menu bar for the current editor state.
pub fn build(world: &World) -> Vec<TopMenu> {
    let all = crate::commands::collect(world);
    let order: Vec<String> = all.iter().map(|c| c.id.clone()).collect();
    let cx = Ctx {
        cmds: all.into_iter().map(|c| (c.id.clone(), c)).collect(),
    };
    let mut menus = Vec::new();

    // Becy (application menu).
    let mut m = vec![
        app_item(special::ABOUT, "About Becy"),
        MenuNode::Separator,
        app_item(special::PREFERENCES, "Settings…"),
    ];
    push(&mut m, cx.item_as("edit:shortcuts", "Keyboard Shortcuts…"));
    m.extend([
        MenuNode::Separator,
        MenuNode::System(System::Services),
        MenuNode::Separator,
        MenuNode::System(System::Hide),
        MenuNode::System(System::HideOthers),
        MenuNode::System(System::ShowAll),
        MenuNode::Separator,
    ]);
    m.push(app_item(special::QUIT, "Quit Becy"));
    menus.push(TopMenu {
        label: "Becy".into(),
        items: m,
    });

    // File.
    let mut m = Vec::new();
    push(&mut m, cx.item_as("file:new", "New Scene"));
    let recent = world
        .get_resource::<crate::assets::EditorPrefs>()
        .map(|p| p.recent_scenes.clone())
        .unwrap_or_default();
    let recent: Vec<MenuNode> = recent
        .iter()
        .filter_map(|r| cx.item_as(&format!("open:{r}"), r))
        .collect();
    m.push(MenuNode::Sub {
        label: "Open Recent".into(),
        items: recent,
    });
    m.push(MenuNode::Sub {
        label: "Open Scene".into(),
        items: cx.prefixed("open:", "Open Scene: "),
    });
    m.push(MenuNode::Separator);
    push(&mut m, cx.item("action:Save"));
    push(&mut m, cx.item_as("file:reload", "Revert to Saved"));
    m.push(MenuNode::Separator);
    push(&mut m, cx.item_as("project:settings", "Project Settings…"));
    push(
        &mut m,
        cx.item_as("project:build_settings", "Build Settings…"),
    );
    menus.push(TopMenu {
        label: "File".into(),
        items: m,
    });

    // Edit.
    let mut m = Vec::new();
    let (undo, redo) = world
        .get_resource::<crate::history::EditorHistory>()
        .map(|h| {
            (
                h.undo_label().map(|l| format!("Undo {l}")),
                h.redo_label().map(|l| format!("Redo {l}")),
            )
        })
        .unwrap_or_default();
    m.push(MenuNode::Item {
        id: "action:Undo".into(),
        label: undo.clone().unwrap_or_else(|| "Undo".into()),
        enabled: undo.is_some(),
        shortcut: cx.cmds.get("action:Undo").and_then(|c| c.shortcut.clone()),
    });
    m.push(MenuNode::Item {
        id: "action:Redo".into(),
        label: redo.clone().unwrap_or_else(|| "Redo".into()),
        enabled: redo.is_some(),
        shortcut: cx.cmds.get("action:Redo").and_then(|c| c.shortcut.clone()),
    });
    m.push(MenuNode::Separator);
    for id in [
        "action:Duplicate",
        "action:Delete",
        "action:SelectAll",
        "action:Cancel",
    ] {
        push(&mut m, cx.item(id));
    }
    m.push(MenuNode::Separator);
    m.push(app_item(special::SEARCH, "Search Everything…"));
    m.push(app_item(special::COMMANDS, "Command Palette…"));
    menus.push(TopMenu {
        label: "Edit".into(),
        items: m,
    });

    // Create.
    let mut creates: Vec<&Command> = order
        .iter()
        .filter_map(|id| cx.cmds.get(id))
        .filter(|c| c.id.starts_with("create:") && !c.id.starts_with("create:prefab:"))
        .collect();
    creates.dedup_by(|a, b| a.id == b.id);
    let mut m = vec![
        app_item(special::QUICK_CREATE, "Quick Create…"),
        MenuNode::Separator,
    ];
    m.extend(create_tree(&creates));
    let prefabs = cx.prefixed("create:prefab:", "Create: Prefab › ");
    if !prefabs.is_empty() {
        m.push(MenuNode::Separator);
        m.push(MenuNode::Sub {
            label: "Prefab".into(),
            items: prefabs,
        });
    }
    menus.push(TopMenu {
        label: "Create".into(),
        items: m,
    });

    // Run.
    let state = crate::runtime_host::transport_state(world);
    let mut m = Vec::new();
    push(
        &mut m,
        cx.item_as(
            "action:TogglePlay",
            if state == PlayState::Edit {
                "Play"
            } else {
                "Stop"
            },
        ),
    );
    push(&mut m, cx.item_as("action:ToggleSimulate", "Simulate"));
    push(
        &mut m,
        cx.item_as(
            "action:TogglePause",
            if state == PlayState::Paused {
                "Resume"
            } else {
                "Pause"
            },
        ),
    );
    push(&mut m, cx.item_as("action:Step", "Step One Frame"));
    m.push(MenuNode::Separator);
    push(&mut m, cx.item("project:build"));
    push(&mut m, cx.item("project:build_run"));
    menus.push(TopMenu {
        label: "Run".into(),
        items: m,
    });

    // Tools.
    let mut m = cx.prefixed("action:Tool:", "");
    m.push(MenuNode::Separator);
    for id in [
        "action:ToggleSpace",
        "action:TogglePivot",
        "action:ToggleSnap",
    ] {
        push(&mut m, cx.item(id));
    }
    menus.push(TopMenu {
        label: "Tools".into(),
        items: m,
    });

    // View.
    let mut m = Vec::new();
    push(&mut m, cx.item("action:Focus"));
    m.push(MenuNode::Sub {
        label: "Camera".into(),
        items: cx.prefixed("action:View:", ""),
    });
    push(&mut m, cx.item("action:ToggleOrtho"));
    push(&mut m, cx.item("action:AlignViewToSelected"));
    push(&mut m, cx.item("action:AlignSelectedToView"));
    m.push(MenuNode::Separator);
    if let Some(v) = world.get_resource::<crate::physics::PhysicsDebugView>() {
        m.push(MenuNode::Check {
            id: "toggle:physics_debug".into(),
            label: "Physics Debug".into(),
            enabled: true,
            checked: v.colliders,
        });
    }
    if let Some(v) = world.get_resource::<crate::nav_edit::NavDebugView>() {
        m.push(MenuNode::Check {
            id: "toggle:nav_debug".into(),
            label: "Navigation Debug".into(),
            enabled: true,
            checked: v.nav_mesh,
        });
    }
    if let Some(v) = world.get_resource::<crate::viewport::ViewportSettings>() {
        m.push(MenuNode::Check {
            id: "toggle:environment".into(),
            label: "Environment Preview".into(),
            enabled: true,
            checked: v.preview_environment,
        });
        m.push(MenuNode::Check {
            id: "toggle:camera_preview".into(),
            label: "Camera Preview".into(),
            enabled: true,
            checked: v.camera_preview,
        });
    }
    m.push(MenuNode::Separator);
    m.push(MenuNode::Sub {
        label: "Theme".into(),
        items: cx.prefixed("theme:", "Theme: "),
    });
    menus.push(TopMenu {
        label: "View".into(),
        items: m,
    });

    // Rust.
    let mut m = Vec::new();
    push(&mut m, cx.item_as("rust:new_script", "New Rust Script…"));
    m.push(MenuNode::Separator);
    m.extend(
        cx.prefixed("rust:", "")
            .into_iter()
            .filter(|n| !matches!(n, MenuNode::Item { id, .. } if id == "rust:new_script")),
    );
    menus.push(TopMenu {
        label: "Rust".into(),
        items: m,
    });

    // Window.
    let mut m = vec![
        MenuNode::System(System::Minimize),
        MenuNode::System(System::Zoom),
        MenuNode::System(System::Fullscreen),
        MenuNode::Separator,
    ];
    if let Some(v) = world.get_resource::<PanelVisibility>() {
        m.push(MenuNode::Check {
            id: "panel:hierarchy".into(),
            label: "Left Dock (Hierarchy)".into(),
            enabled: true,
            checked: v.hierarchy,
        });
        m.push(MenuNode::Check {
            id: "panel:inspector".into(),
            label: "Right Dock (Inspector)".into(),
            enabled: true,
            checked: v.inspector,
        });
        m.push(MenuNode::Check {
            id: "panel:bottom".into(),
            label: "Bottom Dock".into(),
            enabled: true,
            checked: v.bottom,
        });
    }
    m.push(MenuNode::Sub {
        label: "Panels".into(),
        items: cx.prefixed("tab:", "Open "),
    });
    m.push(MenuNode::Sub {
        label: "Layout".into(),
        items: cx.prefixed("layout:", "Layout: "),
    });
    push(&mut m, cx.item_as("project:plugins", "Plugins…"));
    let plugin_windows = cx.prefixed("window:", "Open Window: ");
    if !plugin_windows.is_empty() {
        m.push(MenuNode::Separator);
        m.extend(plugin_windows);
    }
    m.push(MenuNode::Separator);
    m.push(MenuNode::System(System::BringAllToFront));
    menus.push(TopMenu {
        label: "Window".into(),
        items: m,
    });

    // Plugin menu items: "File/Export…" goes under File; new top-level names get their own menu.
    let mut plugin_items: Vec<&Command> = cx
        .cmds
        .values()
        .filter(|c| c.id.starts_with("menu:"))
        .collect();
    plugin_items.sort_by(|a, b| a.id.cmp(&b.id));
    let mut separated = std::collections::HashSet::new();
    for c in plugin_items {
        let path = c.id.trim_start_matches("menu:");
        let (top, rest) = path.split_once('/').unwrap_or(("Plugins", path));
        let top = if top == "GameObject" { "Create" } else { top };
        let node = MenuNode::Item {
            id: c.id.clone(),
            label: rest.replace('/', " › "),
            enabled: c.enabled,
            shortcut: None,
        };
        match menus.iter_mut().find(|m| m.label == top) {
            Some(m) => {
                if separated.insert(top.to_string()) {
                    m.items.push(MenuNode::Separator);
                }
                m.items.push(node);
            }
            None => menus.push(TopMenu {
                label: top.to_string(),
                items: vec![node],
            }),
        }
    }

    // Help (last, so macOS adds its search field).
    let mut m = vec![
        app_item(special::WELCOME, "Welcome to Becy"),
        MenuNode::Sub {
            label: "Guided Workflows".into(),
            items: crate::guide::workflows()
                .into_iter()
                .map(|w| app_item(&format!("{}{}", special::GUIDE_PREFIX, w.id), w.title))
                .collect(),
        },
    ];
    m.push(app_item(special::WORKFLOWS, "All Workflows…"));
    m.push(MenuNode::Separator);
    push(&mut m, cx.item_as("edit:shortcuts", "Keyboard Shortcuts"));
    m.push(app_item(special::COMMANDS, "Command Palette…"));
    menus.push(TopMenu {
        label: "Help".into(),
        items: m,
    });

    for m in &mut menus {
        m.items = tidy(std::mem::take(&mut m.items));
    }
    menus
}

/// A hash of the menu, to rebuild the native one only when it changed.
pub fn signature(menus: &[TopMenu]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    menus.hash(&mut h);
    h.finish()
}

/// Every item id in the menu (tests).
pub fn item_ids(menus: &[TopMenu]) -> Vec<String> {
    fn walk(items: &[MenuNode], out: &mut Vec<String>) {
        for n in items {
            match n {
                MenuNode::Item { id, .. } | MenuNode::Check { id, .. } => out.push(id.clone()),
                MenuNode::Sub { items, .. } => walk(items, out),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    for m in menus {
        walk(&m.items, &mut out);
    }
    out
}

/// Run a menu item. False if the id is unknown or disabled.
pub fn activate(world: &mut World, id: &str) -> bool {
    use crate::keymap::{EditorAction, run_action};
    match id {
        special::QUIT => world.resource_mut::<crate::scene_ops::QuitRequested>().0 = true,
        special::ABOUT => world.resource::<ConsoleLog>().info(format!(
            "Becy {} — a visual game editor for Bevy",
            env!("CARGO_PKG_VERSION")
        )),
        special::PREFERENCES => world.resource_mut::<crate::ux::UxUi>().preferences_open = true,
        special::SEARCH => run_action(world, EditorAction::SearchEverything),
        special::COMMANDS => run_action(world, EditorAction::CommandPalette),
        special::QUICK_CREATE => run_action(world, EditorAction::QuickCreate),
        special::WELCOME => {
            world
                .resource_mut::<crate::guide::GuideState>()
                .welcome_open = true
        }
        special::WORKFLOWS => {
            world
                .resource_mut::<crate::guide::GuideState>()
                .workflows_open = true
        }
        other => {
            if let Some(w) = other.strip_prefix(special::GUIDE_PREFIX) {
                return crate::guide::start(world, w);
            }
            return crate::commands::run_command(world, other);
        }
    }
    true
}
