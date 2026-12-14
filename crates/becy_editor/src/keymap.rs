//! Central action/shortcut system. Widgets never check keys themselves: a key
//! press is resolved to an [`EditorAction`] through the [`Keymap`], and
//! actions are executed in one place ([`run_action`]). Toolbars and menus use
//! the same actions, so a shortcut and its button can never diverge.

use crate::ops;
use crate::state::*;
use crate::tools::{GizmoSettings, PivotMode, Space};
use bevy::prelude::*;
use bevy_egui::egui::{self, Key};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum EditorAction {
    Undo,
    Redo,
    Save,
    Duplicate,
    Delete,
    SelectAll,
    Cancel,
    Focus,
    TogglePlay,
    ToggleSimulate,
    TogglePause,
    Step,
    Tool(&'static str),
    ToggleSpace,
    TogglePivot,
    ToggleSnap,
    View(crate::viewport::ViewPreset),
    ToggleOrtho,
    /// Look through the selected camera (or object).
    AlignViewToSelected,
    /// Move the selected camera (or object) to the current view.
    AlignSelectedToView,
    SaveBookmark(u8),
    RecallBookmark(u8),
    /// Command palette (search commands only).
    CommandPalette,
    /// Search entities, components, scenes, prefabs, assets, scripts, commands, settings.
    SearchEverything,
    /// Create menu as a searchable popup.
    QuickCreate,
    /// Edit → Play; while running → pause/resume.
    PlayPause,
}

impl EditorAction {
    pub fn label(&self) -> String {
        match self {
            EditorAction::Undo => "Undo".into(),
            EditorAction::Redo => "Redo".into(),
            EditorAction::Save => "Save Scene".into(),
            EditorAction::Duplicate => "Duplicate".into(),
            EditorAction::Delete => "Delete".into(),
            EditorAction::SelectAll => "Select All".into(),
            EditorAction::Cancel => "Cancel / Deselect".into(),
            EditorAction::Focus => "Focus Selected".into(),
            EditorAction::TogglePlay => "Play / Stop".into(),
            EditorAction::ToggleSimulate => "Simulate / Stop".into(),
            EditorAction::TogglePause => "Pause".into(),
            EditorAction::Step => "Step Frame".into(),
            EditorAction::Tool(id) => format!("{id} Tool"),
            EditorAction::ToggleSpace => "Toggle World/Local".into(),
            EditorAction::TogglePivot => "Toggle Pivot/Center".into(),
            EditorAction::ToggleSnap => "Toggle Snapping".into(),
            EditorAction::View(v) => format!("{} View", v.label()),
            EditorAction::ToggleOrtho => "Toggle Orthographic".into(),
            EditorAction::AlignViewToSelected => "Align View to Selected".into(),
            EditorAction::AlignSelectedToView => "Align Selected to View".into(),
            EditorAction::SaveBookmark(i) => format!("Save View {i}"),
            EditorAction::RecallBookmark(i) => format!("Recall View {i}"),
            EditorAction::CommandPalette => "Command Palette".into(),
            EditorAction::SearchEverything => "Search Everything".into(),
            EditorAction::QuickCreate => "Quick Create".into(),
            EditorAction::PlayPause => "Play / Pause".into(),
        }
    }

    /// Stable id for saving shortcuts ("Undo", "Tool:Move", "View:Front", "RecallBookmark:2").
    pub fn id(&self) -> String {
        match self {
            EditorAction::Tool(t) => format!("Tool:{t}"),
            EditorAction::View(v) => format!("View:{}", v.label()),
            EditorAction::SaveBookmark(i) => format!("SaveBookmark:{i}"),
            EditorAction::RecallBookmark(i) => format!("RecallBookmark:{i}"),
            other => format!("{other:?}"),
        }
    }

    /// Parse an [`id`](Self::id). Tool ids must name a registered tool.
    pub fn from_id(id: &str, tools: &[&'static str]) -> Option<EditorAction> {
        use crate::viewport::ViewPreset;
        if let Some((kind, arg)) = id.split_once(':') {
            return match kind {
                "Tool" => tools
                    .iter()
                    .find(|t| **t == arg)
                    .map(|t| EditorAction::Tool(t)),
                "View" => ViewPreset::ALL
                    .into_iter()
                    .find(|v| v.label() == arg)
                    .map(EditorAction::View),
                "SaveBookmark" => arg.parse().ok().map(EditorAction::SaveBookmark),
                "RecallBookmark" => arg.parse().ok().map(EditorAction::RecallBookmark),
                _ => None,
            };
        }
        Self::simple().into_iter().find(|a| a.id() == id)
    }

    fn simple() -> Vec<EditorAction> {
        use EditorAction as A;
        vec![
            A::Undo,
            A::Redo,
            A::Save,
            A::Duplicate,
            A::Delete,
            A::SelectAll,
            A::Cancel,
            A::Focus,
            A::TogglePlay,
            A::ToggleSimulate,
            A::TogglePause,
            A::Step,
            A::ToggleSpace,
            A::TogglePivot,
            A::ToggleSnap,
            A::ToggleOrtho,
            A::AlignViewToSelected,
            A::AlignSelectedToView,
            A::CommandPalette,
            A::SearchEverything,
            A::QuickCreate,
            A::PlayPause,
        ]
    }

    /// Every action (for the shortcut editor and the command palette).
    pub fn all(tools: &[&'static str]) -> Vec<EditorAction> {
        let mut v = Self::simple();
        v.extend(tools.iter().map(|t| EditorAction::Tool(t)));
        v.extend(
            crate::viewport::ViewPreset::ALL
                .into_iter()
                .map(EditorAction::View),
        );
        for i in 1..=4 {
            v.push(EditorAction::RecallBookmark(i));
            v.push(EditorAction::SaveBookmark(i));
        }
        v
    }

    /// Group shown in the shortcut editor and palette.
    pub fn category(&self) -> &'static str {
        use EditorAction as A;
        match self {
            A::Undo | A::Redo | A::Duplicate | A::Delete | A::SelectAll | A::Cancel => "Edit",
            A::Save => "File",
            A::TogglePlay | A::ToggleSimulate | A::TogglePause | A::Step | A::PlayPause => "Play",
            A::Tool(_) | A::ToggleSpace | A::TogglePivot | A::ToggleSnap => "Tools",
            A::Focus
            | A::View(_)
            | A::ToggleOrtho
            | A::AlignViewToSelected
            | A::AlignSelectedToView
            | A::SaveBookmark(_)
            | A::RecallBookmark(_) => "View",
            A::CommandPalette | A::SearchEverything | A::QuickCreate => "Navigate",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct KeyBinding {
    pub key: Key,
    pub command: bool,
    pub shift: bool,
    pub alt: bool,
}

impl KeyBinding {
    pub const fn key(key: Key) -> Self {
        Self {
            key,
            command: false,
            shift: false,
            alt: false,
        }
    }
    pub const fn cmd(key: Key) -> Self {
        Self {
            key,
            command: true,
            shift: false,
            alt: false,
        }
    }
    pub const fn cmd_shift(key: Key) -> Self {
        Self {
            key,
            command: true,
            shift: true,
            alt: false,
        }
    }
    pub fn matches(&self, key: Key, m: egui::Modifiers) -> bool {
        self.key == key && self.command == m.command && self.shift == m.shift && self.alt == m.alt
    }
    pub fn describe(&self) -> String {
        let mut s = String::new();
        if self.command {
            s.push_str(if cfg!(target_os = "macos") {
                "⌘"
            } else {
                "Ctrl+"
            });
        }
        if self.shift {
            s.push_str("Shift+");
        }
        if self.alt {
            s.push_str("Alt+");
        }
        s.push_str(self.key.name());
        s
    }
}

/// A binding as saved in `Library/ux_prefs.ron`.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SavedBinding {
    pub action: String,
    pub key: String,
    #[serde(default)]
    pub command: bool,
    #[serde(default)]
    pub shift: bool,
    #[serde(default)]
    pub alt: bool,
}

/// Configurable bindings. Several bindings may map to one action.
#[derive(Resource, Clone, PartialEq, Debug)]
pub struct Keymap {
    pub bindings: Vec<(EditorAction, KeyBinding)>,
}

impl Default for Keymap {
    fn default() -> Self {
        use crate::viewport::ViewPreset;
        use EditorAction as A;
        use KeyBinding as K;
        Self {
            bindings: vec![
                (A::Undo, K::cmd(Key::Z)),
                (A::Redo, K::cmd_shift(Key::Z)),
                (A::Redo, K::cmd(Key::Y)),
                (A::Save, K::cmd(Key::S)),
                (A::Duplicate, K::cmd(Key::D)),
                (A::Delete, K::key(Key::Delete)),
                (A::Delete, K::key(Key::Backspace)),
                (A::SelectAll, K::cmd(Key::A)),
                (A::Cancel, K::key(Key::Escape)),
                (A::Focus, K::key(Key::F)),
                (A::TogglePlay, K::cmd(Key::P)),
                (A::TogglePause, K::cmd_shift(Key::P)),
                (
                    A::ToggleSimulate,
                    K {
                        key: Key::P,
                        command: true,
                        shift: false,
                        alt: true,
                    },
                ),
                (A::Step, K::cmd(Key::Period)),
                (A::Tool("Select"), K::key(Key::Q)),
                (A::Tool("Move"), K::key(Key::W)),
                (A::Tool("Rotate"), K::key(Key::E)),
                (A::Tool("Scale"), K::key(Key::R)),
                (A::Tool("Universal"), K::key(Key::T)),
                (A::Tool("Pan"), K::key(Key::H)),
                (A::Tool("Orbit"), K::key(Key::O)),
                (A::Tool("Measure"), K::key(Key::M)),
                (A::Tool("Collider"), K::key(Key::C)),
                (A::ToggleSpace, K::key(Key::X)),
                (A::TogglePivot, K::key(Key::Z)),
                (A::ToggleSnap, K::key(Key::G)),
                // Blender-style view keys (top row or numpad digits).
                (A::View(ViewPreset::Front), K::key(Key::Num1)),
                (A::View(ViewPreset::Back), K::cmd(Key::Num1)),
                (A::View(ViewPreset::Right), K::key(Key::Num3)),
                (A::View(ViewPreset::Left), K::cmd(Key::Num3)),
                (A::View(ViewPreset::Top), K::key(Key::Num7)),
                (A::View(ViewPreset::Bottom), K::cmd(Key::Num7)),
                (A::ToggleOrtho, K::key(Key::Num5)),
                (A::AlignViewToSelected, K::key(Key::Num0)),
                (
                    A::AlignSelectedToView,
                    K {
                        key: Key::Num0,
                        command: true,
                        shift: false,
                        alt: true,
                    },
                ),
                (
                    A::RecallBookmark(1),
                    K {
                        key: Key::Num1,
                        command: false,
                        shift: false,
                        alt: true,
                    },
                ),
                (
                    A::RecallBookmark(2),
                    K {
                        key: Key::Num2,
                        command: false,
                        shift: false,
                        alt: true,
                    },
                ),
                (
                    A::RecallBookmark(3),
                    K {
                        key: Key::Num3,
                        command: false,
                        shift: false,
                        alt: true,
                    },
                ),
                (
                    A::RecallBookmark(4),
                    K {
                        key: Key::Num4,
                        command: false,
                        shift: false,
                        alt: true,
                    },
                ),
                (
                    A::SaveBookmark(1),
                    K {
                        key: Key::Num1,
                        command: true,
                        shift: false,
                        alt: true,
                    },
                ),
                (
                    A::SaveBookmark(2),
                    K {
                        key: Key::Num2,
                        command: true,
                        shift: false,
                        alt: true,
                    },
                ),
                (
                    A::SaveBookmark(3),
                    K {
                        key: Key::Num3,
                        command: true,
                        shift: false,
                        alt: true,
                    },
                ),
                (
                    A::SaveBookmark(4),
                    K {
                        key: Key::Num4,
                        command: true,
                        shift: false,
                        alt: true,
                    },
                ),
                (A::CommandPalette, K::cmd_shift(Key::K)),
                (A::CommandPalette, K::key(Key::F1)),
                (A::SearchEverything, K::cmd(Key::K)),
                (
                    A::QuickCreate,
                    K {
                        key: Key::A,
                        command: false,
                        shift: true,
                        alt: false,
                    },
                ),
                (A::PlayPause, K::key(Key::Space)),
            ],
        }
    }
}

impl Keymap {
    pub fn shortcut(&self, action: EditorAction) -> Option<String> {
        self.bindings
            .iter()
            .find(|(a, _)| *a == action)
            .map(|(_, b)| b.describe())
    }
    pub fn resolve(&self, key: Key, m: egui::Modifiers) -> Option<EditorAction> {
        self.bindings
            .iter()
            .find(|(_, b)| b.matches(key, m))
            .map(|(a, _)| *a)
    }
    pub fn bindings_of(&self, action: EditorAction) -> Vec<KeyBinding> {
        self.bindings
            .iter()
            .filter(|(a, _)| *a == action)
            .map(|(_, b)| *b)
            .collect()
    }
    /// Replace `old` (or add when `None`) for an action. Any other action
    /// using the same keys loses them, so a shortcut always means one thing.
    pub fn rebind(
        &mut self,
        action: EditorAction,
        old: Option<KeyBinding>,
        new: KeyBinding,
    ) -> Vec<EditorAction> {
        let taken: Vec<EditorAction> = self
            .bindings
            .iter()
            .filter(|(a, b)| *b == new && *a != action)
            .map(|(a, _)| *a)
            .collect();
        self.bindings.retain(|(a, b)| *b != new || *a == action);
        match old.and_then(|o| {
            self.bindings
                .iter_mut()
                .find(|(a, b)| *a == action && *b == o)
        }) {
            Some(slot) => slot.1 = new,
            None => {
                if !self.bindings.contains(&(action, new)) {
                    self.bindings.push((action, new));
                }
            }
        }
        taken
    }
    pub fn unbind(&mut self, action: EditorAction, binding: KeyBinding) {
        self.bindings
            .retain(|(a, b)| !(*a == action && *b == binding));
    }
    /// Bindings that trigger more than one action.
    pub fn conflicts(&self) -> Vec<(KeyBinding, Vec<EditorAction>)> {
        let mut out: Vec<(KeyBinding, Vec<EditorAction>)> = Vec::new();
        for (a, b) in &self.bindings {
            match out.iter_mut().find(|(k, _)| k == b) {
                Some((_, acts)) => {
                    if !acts.contains(a) {
                        acts.push(*a)
                    }
                }
                None => out.push((*b, vec![*a])),
            }
        }
        out.retain(|(_, a)| a.len() > 1);
        out
    }
    pub fn to_saved(&self) -> Vec<SavedBinding> {
        self.bindings
            .iter()
            .map(|(a, b)| SavedBinding {
                action: a.id(),
                key: b.key.name().to_string(),
                command: b.command,
                shift: b.shift,
                alt: b.alt,
            })
            .collect()
    }
    /// Rebuild from saved bindings; unknown actions/keys are returned as warnings.
    pub fn from_saved(saved: &[SavedBinding], tools: &[&'static str]) -> (Self, Vec<String>) {
        let mut warnings = Vec::new();
        let mut bindings = Vec::new();
        for s in saved {
            match (
                EditorAction::from_id(&s.action, tools),
                Key::from_name(&s.key),
            ) {
                (Some(a), Some(key)) => bindings.push((
                    a,
                    KeyBinding {
                        key,
                        command: s.command,
                        shift: s.shift,
                        alt: s.alt,
                    },
                )),
                (None, _) => warnings.push(format!("unknown action '{}'", s.action)),
                (_, None) => warnings.push(format!("unknown key '{}' for {}", s.key, s.action)),
            }
        }
        (Self { bindings }, warnings)
    }
}

/// Translate this frame's key presses into actions and run them.
pub fn dispatch(world: &mut World, ctx: &egui::Context) {
    if ctx.egui_wants_keyboard_input()
        || crate::project_settings::is_listening(world)
        || crate::ux::capturing_keys(world)
    {
        return;
    }
    let flying = ctx.input(|i| i.pointer.secondary_down());
    // While the game runs and gets the input, plain keys are the game's
    // (WASD, Q, F, Tab…); shortcuts with Cmd/Ctrl still reach the editor.
    let game_keys = !ops::is_editing(world)
        && world
            .get_resource::<crate::runtime_host::RuntimeManager>()
            .is_some_and(|r| r.game_input());
    let presses: Vec<(Key, egui::Modifiers)> = ctx.input(|i| {
        i.events
            .iter()
            .filter_map(|e| match e {
                egui::Event::Key {
                    key,
                    pressed: true,
                    repeat: false,
                    modifiers,
                    ..
                } => Some((*key, *modifiers)),
                _ => None,
            })
            .collect()
    });
    for (key, m) in presses {
        let Some(action) = world.resource::<Keymap>().resolve(key, m) else {
            continue;
        };
        // While flying (RMB held) WASDQE move the camera, so letter shortcuts are off.
        if (flying || game_keys) && !m.command {
            continue;
        }
        run_action(world, action);
    }
}

pub fn run_action(world: &mut World, action: EditorAction) {
    match action {
        EditorAction::Undo => ops::undo(world),
        EditorAction::Redo => ops::redo(world),
        EditorAction::Save => ops::save_scene(world),
        EditorAction::Duplicate => ops::duplicate_selected(world),
        EditorAction::Delete => {
            if ops::is_editing(world) {
                ops::delete_selected(world)
            }
        }
        EditorAction::SelectAll => {
            let ids = world
                .query_filtered::<&becy_runtime::EditorId, With<becy_runtime::SceneObject>>()
                .iter(world)
                .copied()
                .collect();
            world.resource_mut::<Selection>().set_many(ids);
        }
        EditorAction::Cancel => {
            let consumed = crate::tools::cancel_active_tool(world);
            if !consumed {
                world.resource_mut::<Selection>().clear();
            }
        }
        EditorAction::Focus => {
            if let Some(e) = primary_entity(world) {
                crate::viewport::focus_on(world, e);
            }
        }
        EditorAction::TogglePlay => {
            if crate::runtime_host::primary(world).is_none() {
                ops::play(world)
            } else {
                ops::stop(world)
            }
        }
        EditorAction::ToggleSimulate => {
            if crate::runtime_host::primary(world).is_none() {
                ops::simulate(world)
            } else {
                ops::stop(world)
            }
        }
        EditorAction::TogglePause => ops::pause(world),
        EditorAction::Step => ops::step(world),
        EditorAction::Tool(id) => crate::tools::activate_tool(world, id),
        EditorAction::ToggleSpace => {
            let mut s = world.resource_mut::<GizmoSettings>();
            s.space = if s.space == Space::World {
                Space::Local
            } else {
                Space::World
            };
        }
        EditorAction::TogglePivot => {
            let mut s = world.resource_mut::<GizmoSettings>();
            s.pivot = if s.pivot == PivotMode::Pivot {
                PivotMode::Center
            } else {
                PivotMode::Pivot
            };
        }
        EditorAction::ToggleSnap => {
            let mut s = world.resource_mut::<GizmoSettings>();
            s.snap = !s.snap;
        }
        EditorAction::View(v) => crate::viewport::set_view(world, v),
        EditorAction::ToggleOrtho => crate::viewport::toggle_ortho(world),
        EditorAction::AlignViewToSelected => crate::viewport::align_view_to_selected(world),
        EditorAction::AlignSelectedToView => crate::viewport::align_selected_to_view(world),
        EditorAction::SaveBookmark(i) => crate::viewport::save_bookmark(world, i),
        EditorAction::RecallBookmark(i) => crate::viewport::recall_bookmark(world, i),
        EditorAction::CommandPalette => {
            crate::commands::open_popup(world, crate::commands::PopupMode::Commands)
        }
        EditorAction::SearchEverything => {
            crate::commands::open_popup(world, crate::commands::PopupMode::Everything)
        }
        EditorAction::QuickCreate => {
            crate::commands::open_popup(world, crate::commands::PopupMode::Create)
        }
        EditorAction::PlayPause => {
            if crate::runtime_host::primary(world).is_none() {
                ops::play(world)
            } else {
                ops::pause(world)
            }
        }
    }
}
