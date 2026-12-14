//! Workspace layouts: which panels are visible, their sizes, the bottom
//! tab, and (for some presets) the scene view. Presets: Default, 3D, 2D,
//! Scripting, Animation, Debugging. Users save their own (Custom) layouts.
//! The current layout and custom ones persist in `Library/ux_prefs.ron`.
//!
//! egui keeps resized panel widths in its memory per panel id. Applying a
//! layout bumps a generation that is part of the panel ids, so the panels
//! start over at the layout's sizes; afterwards the user can resize freely
//! and [`capture`] reads the live sizes back.

use crate::state::*;
use crate::viewport::ViewPreset;
use bevy::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    pub name: String,
    pub hierarchy: bool,
    pub inspector: bool,
    pub bottom: bool,
    /// Bottom tab name (see [`BottomTab::name`]).
    pub bottom_tab: String,
    /// Panel sizes in points.
    pub left: f32,
    pub right: f32,
    pub bottom_size: f32,
    /// Scene view to switch to ("Front", "Top"…); `None` keeps the current one.
    pub view: Option<String>,
    /// Floating windows to open: "Project Settings", "Build Settings",
    /// "Plugins", or a plugin window id.
    pub windows: Vec<String>,
    /// Which panel tabs live in which dock (`None` = the default docks).
    pub docks: Option<crate::dock::DockSpec>,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            name: "Default".into(),
            hierarchy: true,
            inspector: true,
            bottom: true,
            bottom_tab: "Assets".into(),
            left: 240.0,
            right: 340.0,
            bottom_size: 260.0,
            view: None,
            windows: Vec::new(),
            docks: None,
        }
    }
}

pub const PRESET_NAMES: [&str; 6] = ["Default", "3D", "2D", "Scripting", "Animation", "Debugging"];

/// Built-in layouts.
pub fn presets() -> Vec<Layout> {
    let d = Layout::default();
    vec![
        d.clone(),
        Layout {
            name: "3D".into(),
            bottom: false,
            left: 260.0,
            right: 360.0,
            view: Some("Perspective".into()),
            ..d.clone()
        },
        Layout {
            name: "2D".into(),
            left: 220.0,
            right: 320.0,
            view: Some("Front".into()),
            ..d.clone()
        },
        Layout {
            name: "Scripting".into(),
            hierarchy: false,
            bottom_tab: "Problems".into(),
            bottom_size: 320.0,
            right: 380.0,
            ..d.clone()
        },
        Layout {
            name: "Animation".into(),
            bottom_tab: "Animation".into(),
            bottom_size: 340.0,
            ..d.clone()
        },
        Layout {
            name: "Debugging".into(),
            bottom_tab: "Debugger".into(),
            bottom_size: 320.0,
            right: 380.0,
            ..d
        },
    ]
}

/// Live panel sizes (measured every frame) and the id generation.
#[derive(Resource, Debug, Clone)]
pub struct LayoutState {
    pub generation: u32,
    pub current: String,
    /// Sizes the panels start at after the last apply.
    pub left: f32,
    pub right: f32,
    pub bottom: f32,
    /// Measured this frame (points).
    pub measured_left: f32,
    pub measured_right: f32,
    pub measured_bottom: f32,
    /// Content size (points) seen last frame, to react to window resizes.
    pub window: (f32, f32),
}

impl Default for LayoutState {
    fn default() -> Self {
        let d = Layout::default();
        Self {
            generation: 0,
            current: d.name,
            left: d.left,
            right: d.right,
            bottom: d.bottom_size,
            measured_left: d.left,
            measured_right: d.right,
            measured_bottom: d.bottom_size,
            window: (0.0, 0.0),
        }
    }
}

impl LayoutState {
    /// The window (content area, points) is now `w`×`h`. When it shrinks,
    /// panels give up space so the viewport keeps at least about half the
    /// width; growing keeps the user's sizes. Returns true if panels changed.
    pub fn fit_window(&mut self, w: f32, h: f32) -> bool {
        let (pw, ph) = self.window;
        self.window = (w, h);
        if pw == 0.0 || (w >= pw - 1.0 && h >= ph - 1.0) {
            return false;
        }
        let left = self.measured_left.min(w * 0.22).max(140.0);
        let right = self.measured_right.min(w * 0.28).max(200.0);
        let bottom = self.measured_bottom.min(h * 0.4).max(80.0);
        if (left, right, bottom)
            == (
                self.measured_left,
                self.measured_right,
                self.measured_bottom,
            )
        {
            return false;
        }
        (self.left, self.right, self.bottom) = (left, right, bottom);
        (
            self.measured_left,
            self.measured_right,
            self.measured_bottom,
        ) = (left, right, bottom);
        self.generation += 1;
        true
    }
    /// Panel id with the current generation.
    pub fn id(&self, panel: &str) -> String {
        format!("{panel}#{}", self.generation)
    }
}

/// Find a layout by name: custom ones first, then presets.
pub fn find(world: &World, name: &str) -> Option<Layout> {
    let custom = world
        .get_resource::<crate::ux::UxPrefs>()
        .map(|p| p.layouts.clone())
        .unwrap_or_default();
    custom.into_iter().chain(presets()).find(|l| l.name == name)
}

/// Every layout (presets, then custom).
pub fn all(world: &World) -> Vec<Layout> {
    let mut v = presets();
    if let Some(p) = world.get_resource::<crate::ux::UxPrefs>() {
        for l in &p.layouts {
            v.retain(|x| x.name != l.name);
            v.push(l.clone());
        }
    }
    v
}

/// Apply a layout now.
pub fn apply(world: &mut World, layout: &Layout) {
    {
        let mut v = world.resource_mut::<PanelVisibility>();
        v.hierarchy = layout.hierarchy;
        v.inspector = layout.inspector;
        v.bottom = layout.bottom;
        if let Some(t) = BottomTab::from_name(&layout.bottom_tab) {
            v.bottom_tab = t;
        }
    }
    {
        let mut s = world.resource_mut::<LayoutState>();
        s.generation += 1;
        s.current = layout.name.clone();
        (s.left, s.right, s.bottom) = (
            layout.left.max(120.0),
            layout.right.max(160.0),
            layout.bottom_size.max(80.0),
        );
        (s.measured_left, s.measured_right, s.measured_bottom) = (s.left, s.right, s.bottom);
    }
    let docks = layout
        .docks
        .as_ref()
        .map(crate::dock::Docks::from_spec)
        .unwrap_or_default();
    world.insert_resource(docks);
    if let Some(view) = layout
        .view
        .as_deref()
        .and_then(|n| ViewPreset::ALL.into_iter().find(|v| v.label() == n))
    {
        if world
            .query::<&crate::viewport::EditorCamera>()
            .iter(world)
            .next()
            .is_some()
        {
            crate::viewport::set_view(world, view);
        }
    }
    for w in &layout.windows {
        set_window_open(world, w, true);
    }
    if let Some(mut p) = world.get_resource_mut::<crate::ux::UxPrefs>() {
        p.current_layout = layout.name.clone();
    }
}

/// Apply by name; false if unknown.
pub fn apply_named(world: &mut World, name: &str) -> bool {
    match find(world, name) {
        Some(l) => {
            apply(world, &l);
            true
        }
        None => false,
    }
}

fn set_window_open(world: &mut World, name: &str, open: bool) {
    match name {
        "Project Settings" => {
            world
                .resource_mut::<crate::project_settings::ProjectSettingsUi>()
                .open = open
        }
        "Build Settings" => {
            world
                .resource_mut::<crate::project_settings::ProjectSettingsUi>()
                .build_open = open
        }
        "Plugins" => {
            if let Some(mut r) = world.get_resource_mut::<crate::plugins::PluginRegistry>() {
                r.window_open = open;
            }
        }
        id => {
            if let Some(mut r) = world.get_resource_mut::<crate::plugins::PluginRegistry>() {
                if let Some(w) = r.windows.iter_mut().find(|w| w.id == id) {
                    w.open = open;
                }
            }
        }
    }
}

fn open_windows(world: &World) -> Vec<String> {
    let mut v = Vec::new();
    let ps = world.resource::<crate::project_settings::ProjectSettingsUi>();
    if ps.open {
        v.push("Project Settings".into());
    }
    if ps.build_open {
        v.push("Build Settings".into());
    }
    if let Some(r) = world.get_resource::<crate::plugins::PluginRegistry>() {
        if r.window_open {
            v.push("Plugins".into());
        }
        v.extend(r.windows.iter().filter(|w| w.open).map(|w| w.id.clone()));
    }
    v
}

/// The current workspace as a layout called `name`.
pub fn capture(world: &World, name: &str) -> Layout {
    let v = world.resource::<PanelVisibility>();
    let s = world.resource::<LayoutState>();
    Layout {
        name: name.into(),
        hierarchy: v.hierarchy,
        inspector: v.inspector,
        bottom: v.bottom,
        bottom_tab: v.bottom_tab.name().into(),
        left: s.measured_left,
        right: s.measured_right,
        bottom_size: s.measured_bottom,
        view: None,
        windows: open_windows(world),
        docks: world
            .get_resource::<crate::dock::Docks>()
            .map(|d| d.to_spec()),
    }
}

/// Save the current workspace as a custom layout (replacing one of that name).
pub fn save_current_as(world: &mut World, name: &str) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("A layout needs a name".into());
    }
    if PRESET_NAMES.contains(&name) {
        return Err(format!("'{name}' is a built-in layout; pick another name"));
    }
    let layout = capture(world, name);
    let mut p = world.resource_mut::<crate::ux::UxPrefs>();
    p.layouts.retain(|l| l.name != name);
    p.layouts.push(layout);
    p.current_layout = name.to_string();
    world.resource_mut::<LayoutState>().current = name.to_string();
    Ok(())
}

pub fn delete_custom(world: &mut World, name: &str) {
    world
        .resource_mut::<crate::ux::UxPrefs>()
        .layouts
        .retain(|l| l.name != name);
}

/// Layout menu (Window ▸ Layout).
pub fn layout_menu(world: &mut World, ui: &mut bevy_egui::egui::Ui) {
    use bevy_egui::egui;
    let current = world.resource::<LayoutState>().current.clone();
    let layouts = all(world);
    let mut choose = None;
    let mut delete = None;
    for l in &layouts {
        ui.horizontal(|ui| {
            if ui.selectable_label(l.name == current, &l.name).clicked() {
                choose = Some(l.clone());
            }
            if !PRESET_NAMES.contains(&l.name.as_str())
                && ui
                    .small_button(crate::icons::X)
                    .on_hover_text("Delete this layout")
                    .clicked()
            {
                delete = Some(l.name.clone());
            }
        });
    }
    ui.separator();
    let id = egui::Id::new("save_layout_name");
    let mut name: String = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut name)
                .hint_text("Layout name")
                .desired_width(120.0),
        );
        if ui
            .add_enabled(!name.trim().is_empty(), egui::Button::new("Save current"))
            .clicked()
        {
            match save_current_as(world, &name) {
                Ok(()) => {
                    world
                        .resource::<ConsoleLog>()
                        .info(format!("Saved layout '{}'", name.trim()));
                    name.clear();
                }
                Err(e) => world.resource::<ConsoleLog>().warn(e),
            }
        }
    });
    ui.data_mut(|d| d.insert_temp(id, name));
    if let Some(l) = choose {
        apply(world, &l);
        ui.close();
    }
    if let Some(n) = delete {
        delete_custom(world, &n);
    }
}
