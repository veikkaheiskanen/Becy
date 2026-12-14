//! macOS integration: Becy's menus in the system menu bar, and the top bar
//! drawn in the window's title bar beside the close / minimise / zoom
//! buttons.
//!
//! The menu is built from [`crate::native_menu::build`] (the command
//! registry), rebuilt only when its contents change, and clicks are routed
//! back through [`crate::native_menu::activate`]. Shortcuts are not bound
//! as menu key equivalents: Becy's keymap stays the single owner of keys
//! (an `NSMenu` key equivalent would steal ⌘Z from a focused text field).
//! Menu titles show the shortcut so it stays discoverable.

use crate::native_menu::{self, MenuNode, System};
use bevy::prelude::*;
use muda::{CheckMenuItem, IsMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};

/// The installed `NSMenu` (main thread only).
struct InstalledMenu {
    _menu: Menu,
    signature: u64,
}

#[derive(Resource, Default)]
pub struct MacMenuState {
    frames: u32,
    /// The native menu is active (the in-window menu row is hidden).
    pub installed: bool,
}

pub struct MacMenuPlugin;

impl Plugin for MacMenuPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<MacMenuState>()
            .add_systems(Update, sync_menu);
    }
}

/// Whether the native menu bar is showing Becy's menus (the egui menu row
/// is hidden then).
pub fn native_menu_active(world: &World) -> bool {
    world
        .get_resource::<MacMenuState>()
        .is_some_and(|s| s.installed)
}

fn label_with_shortcut(label: &str, shortcut: &Option<String>) -> String {
    // `&` is a mnemonic marker for muda: escape it.
    let l = label.replace('&', "&&");
    match shortcut {
        Some(s) if !s.is_empty() => format!("{l}    {s}"),
        _ => l,
    }
}

fn append_nodes(parent: &Submenu, nodes: &[MenuNode]) {
    for n in nodes {
        let r = match n {
            MenuNode::Item {
                id,
                label,
                enabled,
                shortcut,
            } => {
                let accel = (id == native_menu::special::QUIT)
                    .then(|| "Cmd+Q".parse().ok())
                    .flatten();
                let text = if accel.is_some() {
                    label.replace('&', "&&")
                } else {
                    label_with_shortcut(label, shortcut)
                };
                parent.append(&MenuItem::with_id(id.as_str(), text, *enabled, accel))
            }
            MenuNode::Check {
                id,
                label,
                enabled,
                checked,
            } => parent.append(&CheckMenuItem::with_id(
                id.as_str(),
                label.replace('&', "&&"),
                *enabled,
                *checked,
                None,
            )),
            MenuNode::Sub { label, items } => {
                let sub = Submenu::new(label.replace('&', "&&"), true);
                append_nodes(&sub, items);
                parent.append(&sub)
            }
            MenuNode::Separator => parent.append(&PredefinedMenuItem::separator()),
            MenuNode::System(s) => {
                let item: PredefinedMenuItem = match s {
                    System::Services => PredefinedMenuItem::services(None),
                    System::Hide => PredefinedMenuItem::hide(Some("Hide Becy")),
                    System::HideOthers => PredefinedMenuItem::hide_others(None),
                    System::ShowAll => PredefinedMenuItem::show_all(None),
                    System::Minimize => PredefinedMenuItem::minimize(None),
                    System::Zoom => PredefinedMenuItem::maximize(Some("Zoom")),
                    System::Fullscreen => PredefinedMenuItem::fullscreen(None),
                    System::BringAllToFront => PredefinedMenuItem::bring_all_to_front(None),
                };
                parent.append(&item as &dyn IsMenuItem)
            }
        };
        if let Err(e) = r {
            warn!("macOS menu: {e}");
        }
    }
}

fn install(menus: &[native_menu::TopMenu]) -> Option<Menu> {
    let menu = Menu::new();
    let mut window_menu = None;
    let mut help_menu = None;
    for m in menus {
        let sub = Submenu::new(m.label.replace('&', "&&"), true);
        append_nodes(&sub, &m.items);
        if let Err(e) = menu.append(&sub) {
            warn!("macOS menu: {e}");
            return None;
        }
        match m.label.as_str() {
            "Window" => window_menu = Some(sub),
            "Help" => help_menu = Some(sub),
            _ => {}
        }
    }
    menu.init_for_nsapp();
    if let Some(w) = window_menu {
        w.set_as_windows_menu_for_nsapp();
    }
    if let Some(h) = help_menu {
        h.set_as_help_menu_for_nsapp();
    }
    Some(menu)
}

/// Exclusive (main-thread) system: install / refresh the menu and run
/// clicked items.
fn sync_menu(world: &mut World) {
    if objc2::MainThreadMarker::new().is_none() {
        return;
    }
    let wanted = world
        .get_resource::<crate::ux::UxPrefs>()
        .is_none_or(|p| p.native_menu);
    let frames = {
        let mut st = world.resource_mut::<MacMenuState>();
        st.frames = st.frames.wrapping_add(1);
        st.frames
    };
    // NSApp finishes launching (and installs winit's default menu) during
    // the first frames: install after that, then refresh twice a second.
    if frames < 3 {
        return;
    }
    if !wanted {
        if let Some(m) = world.remove_non_send::<InstalledMenu>() {
            m._menu.remove_for_nsapp();
            world.resource_mut::<MacMenuState>().installed = false;
        }
        return;
    }
    let installed = world.contains_non_send::<InstalledMenu>();
    if !installed || frames % 30 == 0 {
        let menus = native_menu::build(world);
        let sig = native_menu::signature(&menus);
        if world
            .get_non_send::<InstalledMenu>()
            .is_none_or(|m| m.signature != sig)
            && let Some(menu) = install(&menus)
        {
            world.insert_non_send(InstalledMenu {
                _menu: menu,
                signature: sig,
            });
            world.resource_mut::<MacMenuState>().installed = true;
        }
    }
    let ids: Vec<String> = MenuEvent::receiver().try_iter().map(|e| e.id.0).collect();
    for id in ids {
        if !native_menu::activate(world, &id) {
            world
                .resource::<crate::state::ConsoleLog>()
                .warn(format!("Menu item unavailable: {id}"));
        }
    }
}
