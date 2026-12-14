//! Workflow preferences: theme, UI scale, keyboard shortcuts, layouts and
//! recent commands, saved in `Library/ux_prefs.ron` (per project, so a team
//! can keep a shared Library out of version control and each person keeps
//! their own).
//!
//! Windows: **Edit ▸ Keyboard Shortcuts…** (rebind, add, remove, conflicts,
//! reset) and **Edit ▸ Preferences…** (theme, custom colours, UI scale).

use crate::keymap::{EditorAction, KeyBinding, Keymap, SavedBinding};
use crate::layout::{Layout, LayoutState};
use crate::state::*;
use crate::theme::{ThemeKind, ThemeSettings};
use bevy::prelude::*;
use bevy_egui::egui::{self, RichText};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Resource, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UxPrefs {
    pub theme: ThemeSettings,
    /// egui zoom (1.0 = the OS scale factor). ⌘+ / ⌘− change it too.
    pub ui_zoom: f32,
    /// `None` = default shortcuts.
    pub keymap: Option<Vec<SavedBinding>>,
    /// Custom layouts.
    pub layouts: Vec<Layout>,
    pub current_layout: String,
    /// Most recent first (command ids).
    pub recent_commands: Vec<String>,
    /// The dock arrangement as last left (restored on startup).
    pub docks: Option<crate::dock::DockSpec>,
    /// Onboarding and guidance progress (welcome, workflows, hints).
    pub guide: crate::guide::GuidePrefs,
    /// Toolbar tools show their names next to the icons (when there is room).
    pub tool_labels: bool,
    /// macOS: menus live in the system menu bar instead of a menu row.
    pub native_menu: bool,
    /// macOS: the top bar is drawn in the window's title bar, beside the
    /// close / minimise / zoom buttons (takes effect on restart).
    pub unified_titlebar: bool,
    /// No slides, blooms or wipes; colour and state feedback stay.
    pub reduce_motion: bool,
    /// Render only a few frames a second while in the background and idle
    /// (see `crate::power`).
    pub power_saving: bool,
    /// Focused but idle (no input for a moment): 20 frames a second instead
    /// of the display's full rate (see `crate::power`).
    pub idle_throttle: bool,
}

impl Default for UxPrefs {
    fn default() -> Self {
        Self {
            theme: ThemeSettings::default(),
            ui_zoom: 1.0,
            keymap: None,
            layouts: Vec::new(),
            current_layout: "Default".into(),
            recent_commands: Vec::new(),
            docks: None,
            guide: Default::default(),
            tool_labels: true,
            native_menu: true,
            unified_titlebar: true,
            reduce_motion: false,
            power_saving: true,
            idle_throttle: true,
        }
    }
}

/// Window state (not saved).
#[derive(Resource, Default)]
pub struct UxUi {
    pub shortcuts_open: bool,
    pub preferences_open: bool,
    pub shortcut_filter: String,
    /// Capturing a key for (action, binding being replaced).
    pub capturing: Option<(EditorAction, Option<KeyBinding>)>,
    pub last_message: Option<String>,
    /// The machine default profile was applied (project has no shortcuts).
    pub machine_profile_active: Option<String>,
    /// That profile's keymap (to tell it from project edits without file IO).
    pub machine_keymap: Option<Keymap>,
    pub profile_name: String,
}

/// What was last written/applied (to save and apply only on change).
#[derive(Resource, Default)]
struct Applied {
    saved: Option<UxPrefs>,
    /// The theme and Play-tint amount last applied.
    theme: Option<(ThemeSettings, f32)>,
    /// The Play tint's transition (in with Play's power-on, out with Stop).
    tint: Option<TintFade>,
    zoom: Option<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct TintFade {
    from: f32,
    to: f32,
    t0: f64,
}

impl TintFade {
    fn value(&self, now: f64) -> f32 {
        let dur = if self.to > self.from {
            crate::design::motion::POWER_ON
        } else {
            crate::design::motion::POWER_OFF
        };
        let k = crate::design::motion::ease_out(((now - self.t0) as f32 / dur).clamp(0.0, 1.0));
        self.from + (self.to - self.from) * k
    }
}

pub fn prefs_path(world: &World) -> PathBuf {
    world
        .resource::<EditorDocument>()
        .project_root
        .join("Library")
        .join("ux_prefs.ron")
}

fn tool_ids(world: &World) -> Vec<&'static str> {
    world
        .get_resource::<crate::tools::ToolRegistry>()
        .map(|t| t.list().into_iter().map(|t| t.0).collect())
        .unwrap_or_default()
}

// ================================================================ per-machine shortcut profiles

/// Becy's per-user config folder (shortcut profiles), or `BECY_CONFIG_DIR`.
pub fn user_config_dir() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("BECY_CONFIG_DIR") {
        return Some(PathBuf::from(d));
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if cfg!(target_os = "macos") {
        home.map(|h| h.join("Library/Application Support/Becy"))
    } else if cfg!(windows) {
        std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("Becy"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or(home.map(|h| h.join(".config")))
            .map(|c| c.join("becy"))
    }
}

fn profiles_dir() -> Option<PathBuf> {
    user_config_dir().map(|d| d.join("keymaps"))
}

/// Names of saved shortcut profiles.
pub fn keymap_profiles() -> Vec<String> {
    let Some(dir) = profiles_dir() else {
        return Vec::new();
    };
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            e.file_name()
                .to_string_lossy()
                .strip_suffix(".ron")
                .map(String::from)
        })
        .collect();
    v.sort();
    v
}

fn safe_profile_name(name: &str) -> Option<String> {
    let n: String = name
        .trim()
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
        .collect();
    (!n.trim().is_empty()).then(|| n.trim().to_string())
}

pub fn save_keymap_profile(name: &str, keymap: &Keymap) -> Result<(), String> {
    let name = safe_profile_name(name).ok_or("a profile needs a name")?;
    let dir = profiles_dir().ok_or("no user config folder")?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let text = ron::ser::to_string_pretty(&keymap.to_saved(), ron::ser::PrettyConfig::default())
        .map_err(|e| e.to_string())?;
    becy_runtime::fsio::write_atomic(dir.join(format!("{name}.ron")), text)
        .map_err(|e| e.to_string())
}

pub fn load_keymap_profile(
    name: &str,
    tools: &[&'static str],
) -> Result<(Keymap, Vec<String>), String> {
    let dir = profiles_dir().ok_or("no user config folder")?;
    let text = std::fs::read_to_string(dir.join(format!("{name}.ron")))
        .map_err(|e| format!("{name}: {e}"))?;
    let saved: Vec<SavedBinding> = ron::from_str(&text).map_err(|e| format!("{name}: {e}"))?;
    Ok(Keymap::from_saved(&saved, tools))
}

pub fn delete_keymap_profile(name: &str) {
    if let Some(dir) = profiles_dir() {
        let _ = std::fs::remove_file(dir.join(format!("{name}.ron")));
    }
}

/// The profile used by projects without their own shortcuts.
pub fn machine_default_profile() -> Option<String> {
    let p = user_config_dir()?.join("default_keymap.txt");
    std::fs::read_to_string(p)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn set_machine_default_profile(name: Option<&str>) -> Result<(), String> {
    let dir = user_config_dir().ok_or("no user config folder")?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join("default_keymap.txt");
    match name {
        Some(n) => becy_runtime::fsio::write_atomic(path, n).map_err(|e| e.to_string()),
        None => {
            let _ = std::fs::remove_file(path);
            Ok(())
        }
    }
}

/// Read a project's prefs without a World (window setup, before plugins).
pub fn peek_prefs(project_root: &std::path::Path) -> UxPrefs {
    std::fs::read_to_string(project_root.join("Library").join("ux_prefs.ron"))
        .ok()
        .and_then(|t| ron::from_str(&t).ok())
        .unwrap_or_default()
}

/// Load prefs from disk (missing → defaults; invalid → defaults + warning).
pub fn load(world: &mut World) {
    let path = prefs_path(world);
    let prefs = match std::fs::read_to_string(&path) {
        Ok(t) => match ron::from_str::<UxPrefs>(&t) {
            Ok(p) => p,
            Err(e) => {
                world.resource::<ConsoleLog>().warn(format!(
                    "{}: {e} (using default preferences)",
                    path.display()
                ));
                UxPrefs::default()
            }
        },
        Err(_) => UxPrefs::default(),
    };
    world.resource_mut::<Applied>().saved = Some(prefs.clone());
    world.insert_resource(prefs);
}

/// Apply the saved keymap and layout (after tools and plugins registered).
fn apply_loaded(world: &mut World) {
    let prefs = world.resource::<UxPrefs>().clone();
    if let Some(saved) = &prefs.keymap {
        let (keymap, warnings) = Keymap::from_saved(saved, &tool_ids(world));
        for w in warnings {
            world
                .resource::<ConsoleLog>()
                .warn(format!("Shortcuts: {w}"));
        }
        world.insert_resource(keymap);
    } else if let Some(profile) = machine_default_profile() {
        // No project shortcuts: this machine's default profile.
        match load_keymap_profile(&profile, &tool_ids(world)) {
            Ok((keymap, _)) => {
                world.insert_resource(keymap.clone());
                world.resource_mut::<UxUi>().machine_keymap = Some(keymap);
                // Not a project change: remember it as the saved state.
                let mut applied = world.resource_mut::<Applied>();
                if let Some(saved) = applied.saved.as_mut() {
                    saved.keymap = None;
                }
                world.resource_mut::<UxUi>().machine_profile_active = Some(profile);
            }
            Err(e) => world
                .resource::<ConsoleLog>()
                .warn(format!("Shortcut profile: {e}")),
        }
    }
    if !crate::layout::apply_named(world, &prefs.current_layout) {
        crate::layout::apply_named(world, "Default");
    }
    if let Some(spec) = &prefs.docks {
        world.insert_resource(crate::dock::Docks::from_spec(spec));
    }
}

/// Keep `UxPrefs.keymap` in step with the live keymap, and save on change.
fn persist(world: &mut World) {
    let keymap = world.resource::<Keymap>();
    // A machine profile applied at startup isn't a project setting (until edited).
    let from_machine = world.resource::<UxUi>().machine_keymap.as_ref() == Some(keymap);
    let saved = if *keymap == Keymap::default() || from_machine {
        None
    } else {
        Some(keymap.to_saved())
    };
    if world.resource::<UxPrefs>().keymap != saved {
        world.resource_mut::<UxPrefs>().keymap = saved;
    }
    let docks = world
        .get_resource::<crate::dock::Docks>()
        .filter(|d| **d != crate::dock::Docks::default())
        .map(|d| d.to_spec());
    if world.resource::<UxPrefs>().docks != docks {
        world.resource_mut::<UxPrefs>().docks = docks;
    }
    let prefs = world.resource::<UxPrefs>().clone();
    if world.resource::<Applied>().saved.as_ref() == Some(&prefs) {
        return;
    }
    let path = prefs_path(world);
    let r = ron::ser::to_string_pretty(&prefs, ron::ser::PrettyConfig::default())
        .map_err(|e| e.to_string())
        .and_then(|t| {
            if let Some(d) = path.parent() {
                std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
            }
            becy_runtime::fsio::write_atomic(&path, t).map_err(|e| e.to_string())
        });
    if let Err(e) = r {
        world
            .resource::<ConsoleLog>()
            .warn(format!("Could not save preferences: {e}"));
    }
    world.resource_mut::<Applied>().saved = Some(prefs);
}

/// Apply theme and zoom to egui when they change (called by the UI pass).
pub fn apply_style(world: &mut World, ctx: &egui::Context) {
    crate::icons::ensure(ctx);
    let live = !crate::ops::is_editing(world);
    let prefs = world.resource::<UxPrefs>();
    let (theme, zoom) = (prefs.theme, prefs.ui_zoom.clamp(0.5, 3.0));
    let reduce = prefs.reduce_motion;
    if crate::design::motion::reduced() != reduce
        || ctx.global_style().animation_time
            != if reduce {
                0.0
            } else {
                crate::design::motion::NORMAL
            }
    {
        crate::design::motion::set_reduced(reduce);
        ctx.all_styles_mut(|s| {
            s.animation_time = if reduce {
                0.0
            } else {
                crate::design::motion::NORMAL
            }
        });
    }
    let mut applied = world.resource_mut::<Applied>();
    // The Play tint fades with the run-state rule instead of snapping.
    let now = ctx.input(|i| i.time);
    let to = if live { 1.0 } else { 0.0 };
    let fade = applied.tint.get_or_insert(TintFade {
        from: to,
        to,
        t0: now - 10.0,
    });
    if fade.to != to {
        *fade = TintFade {
            from: fade.value(now),
            to,
            t0: now,
        };
    }
    let k = if reduce { to } else { fade.value(now) };
    if k != to {
        ctx.request_repaint();
    }
    if applied.theme != Some((theme, k)) {
        crate::theme::apply_mix(ctx, &theme, k);
        applied.theme = Some((theme, k));
    }
    // ⌘+/⌘− change egui's zoom directly: adopt it as the preference.
    let current = ctx.zoom_factor();
    match applied.zoom {
        Some(z) if (z - zoom).abs() > 1e-3 => {
            ctx.set_zoom_factor(zoom);
            applied.zoom = Some(zoom);
        }
        Some(z) if (current - z).abs() > 1e-3 => {
            applied.zoom = Some(current);
            world.resource_mut::<UxPrefs>().ui_zoom = current;
        }
        None => {
            ctx.set_zoom_factor(zoom);
            applied.zoom = Some(zoom);
        }
        _ => {}
    }
}

/// Style a secondary window's context (pop-outs) like the main one.
pub fn style_secondary(world: &World, ctx: &egui::Context) {
    crate::icons::ensure(ctx);
    let live = !crate::ops::is_editing(world);
    let theme = world.resource::<UxPrefs>().theme;
    let id = egui::Id::new("becy_secondary_theme");
    if ctx.data(|d| d.get_temp::<(ThemeSettings, bool)>(id)) != Some((theme, live)) {
        crate::theme::apply(ctx, &theme, live);
        ctx.data_mut(|d| d.insert_temp(id, (theme, live)));
    }
}

pub fn capturing_keys(world: &World) -> bool {
    world
        .get_resource::<UxUi>()
        .is_some_and(|u| u.capturing.is_some())
}

// ================================================================ windows

pub fn windows(world: &mut World, ctx: &egui::Context) {
    // Side by side when both are open; only one is if the window is too narrow.
    const PREFS_W: f32 = 420.0;
    let prefs_open = world.resource::<UxUi>().preferences_open;
    let escape = !capturing_keys(world);
    let mut open = world.resource::<UxUi>().shortcuts_open;
    let was = open;
    let inset = if prefs_open && ctx.content_rect().width() > 1060.0 {
        PREFS_W + 12.0
    } else {
        0.0
    };
    let inset = crate::design::motion::slide(ctx, egui::Id::new("shortcuts_inset"), inset);
    crate::ui::kit::drawer(
        ctx,
        "shortcuts",
        "Keyboard Shortcuts",
        &mut open,
        560.0,
        inset,
        escape && !prefs_open,
        |ui| shortcuts_ui(world, ui),
    );
    if was && !open {
        let mut u = world.resource_mut::<UxUi>();
        u.shortcuts_open = false;
        u.capturing = None;
    }
    let mut open = prefs_open;
    crate::ui::kit::drawer(
        ctx,
        "preferences",
        "Preferences",
        &mut open,
        PREFS_W,
        0.0,
        escape,
        |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| preferences_ui(world, ui));
        },
    );
    if prefs_open && !open {
        world.resource_mut::<UxUi>().preferences_open = false;
    }
    capture_key(world, ctx);
}

/// While capturing, the next key press (with modifiers) becomes the binding.
fn capture_key(world: &mut World, ctx: &egui::Context) {
    let Some((action, old)) = world.resource::<UxUi>().capturing else {
        return;
    };
    let pressed = ctx.input(|i| {
        i.events.iter().find_map(|e| match e {
            egui::Event::Key {
                key,
                pressed: true,
                repeat: false,
                modifiers,
                ..
            } => Some(KeyBinding {
                key: *key,
                command: modifiers.command,
                shift: modifiers.shift,
                alt: modifiers.alt,
            }),
            _ => None,
        })
    });
    if let Some(b) = pressed {
        assign_shortcut(world, action, old, b);
    }
}

/// Bind `binding` to `action` (replacing `old`), reporting what it took over.
pub fn assign_shortcut(
    world: &mut World,
    action: EditorAction,
    old: Option<KeyBinding>,
    binding: KeyBinding,
) {
    let taken = world.resource_mut::<Keymap>().rebind(action, old, binding);
    let msg = if taken.is_empty() {
        format!("{} → {}", action.label(), binding.describe())
    } else {
        format!(
            "{} → {} (removed from {})",
            action.label(),
            binding.describe(),
            taken
                .iter()
                .map(|a| a.label())
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    let mut u = world.resource_mut::<UxUi>();
    u.capturing = None;
    u.last_message = Some(msg);
}

pub fn shortcuts_ui(world: &mut World, ui: &mut egui::Ui) {
    let tools = tool_ids(world);
    let keymap = world.resource::<Keymap>().clone();
    let capturing = world.resource::<UxUi>().capturing;
    let mut filter = world.resource::<UxUi>().shortcut_filter.clone();
    let conflicts = keymap.conflicts();
    let mut start: Option<(EditorAction, Option<KeyBinding>)> = None;
    let mut remove: Option<(EditorAction, KeyBinding)> = None;
    let mut reset = false;
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut filter)
                .hint_text("Filter actions or keys…")
                .desired_width(220.0),
        );
        if ui.button("Reset all to defaults").clicked() {
            reset = true;
        }
    });
    if let Some(m) = world.resource::<UxUi>().last_message.clone() {
        ui.label(RichText::new(m).small().color(crate::theme::info()));
    }
    // Profiles (per machine).
    let profiles = keymap_profiles();
    let machine_default = machine_default_profile();
    let mut profile_name = world.resource::<UxUi>().profile_name.clone();
    let mut load_profile: Option<String> = None;
    ui.horizontal_wrapped(|ui| {
        ui.label("Profile");
        egui::ComboBox::from_id_salt("keymap_profiles")
            .selected_text(if profiles.is_empty() {
                "none saved".to_string()
            } else {
                "Load…".to_string()
            })
            .show_ui(ui, |ui| {
                for p in &profiles {
                    let star = if machine_default.as_deref() == Some(p.as_str()) {
                        format!(" {}", crate::icons::STAR)
                    } else {
                        String::new()
                    };
                    if ui.button(format!("{p}{star}")).clicked() {
                        load_profile = Some(p.clone());
                    }
                }
            });
        ui.add(
            egui::TextEdit::singleline(&mut profile_name)
                .hint_text("name")
                .desired_width(100.0),
        );
        if ui
            .add_enabled(
                !profile_name.trim().is_empty(),
                egui::Button::new("Save as profile"),
            )
            .clicked()
        {
            let msg = match save_keymap_profile(&profile_name, &keymap) {
                Ok(()) => format!("Saved profile '{}'", profile_name.trim()),
                Err(e) => format!("Couldn't save the profile: {e}"),
            };
            world.resource_mut::<UxUi>().last_message = Some(msg);
        }
        if ui
            .add_enabled(
                profiles.iter().any(|p| *p == profile_name.trim()),
                egui::Button::new(format!(
                    "{i_star}  Default on this machine",
                    i_star = crate::icons::STAR
                )),
            )
            .on_hover_text("Projects without their own shortcuts use this profile")
            .clicked()
        {
            let _ = set_machine_default_profile(Some(profile_name.trim()));
        }
        if machine_default.is_some() && ui.small_button("Clear machine default").clicked() {
            let _ = set_machine_default_profile(None);
        }
        if ui
            .add_enabled(
                profiles.iter().any(|p| *p == profile_name.trim()),
                egui::Button::new("Delete profile"),
            )
            .clicked()
        {
            delete_keymap_profile(profile_name.trim());
        }
    });
    world.resource_mut::<UxUi>().profile_name = profile_name;
    if let Some(p) = load_profile {
        match load_keymap_profile(&p, &tools) {
            Ok((k, warnings)) => {
                world.insert_resource(k);
                let mut u = world.resource_mut::<UxUi>();
                u.last_message = Some(if warnings.is_empty() {
                    format!("Loaded profile '{p}'")
                } else {
                    format!("Loaded '{p}' ({} unknown entries skipped)", warnings.len())
                });
                u.profile_name = p;
                u.machine_profile_active = None;
                u.machine_keymap = None;
            }
            Err(e) => world.resource_mut::<UxUi>().last_message = Some(e),
        }
        return;
    }
    if capturing.is_some() {
        ui.horizontal(|ui| {
            ui.colored_label(
                crate::theme::attention(),
                "Press the new shortcut (with ⌘/Ctrl, Shift, Alt as needed)…",
            );
            if ui.button("Cancel").clicked() {
                world.resource_mut::<UxUi>().capturing = None;
            }
        });
    }
    if !conflicts.is_empty() {
        ui.colored_label(
            crate::theme::warning(),
            format!(
                "{i_warning}  {} shortcut(s) trigger more than one action",
                conflicts.len(),
                i_warning = crate::icons::WARNING
            ),
        );
    }
    ui.separator();
    let f = filter.to_lowercase();
    egui::ScrollArea::vertical()
        .id_salt("shortcuts_scroll")
        .show(ui, |ui| {
            let mut last_cat = "";
            let half = (ui.available_width() - 8.0) / 2.0;
            egui::Grid::new("shortcuts_grid")
                .num_columns(2)
                .min_col_width(half)
                .striped(true)
                .show(ui, |ui| {
                    let mut actions = EditorAction::all(&tools);
                    actions.sort_by_key(|a| a.category());
                    for a in actions {
                        let binds = keymap.bindings_of(a);
                        let text = format!(
                            "{} {} {}",
                            a.label(),
                            a.category(),
                            binds
                                .iter()
                                .map(|b| b.describe())
                                .collect::<Vec<_>>()
                                .join(" ")
                        );
                        if !f.is_empty() && !text.to_lowercase().contains(&f) {
                            continue;
                        }
                        if a.category() != last_cat {
                            ui.label(RichText::new(a.category()).strong());
                            ui.end_row();
                            last_cat = a.category();
                        }
                        ui.label(a.label());
                        ui.horizontal(|ui| {
                            for b in &binds {
                                let here = capturing == Some((a, Some(*b)));
                                let conflict = conflicts.iter().any(|(k, _)| k == b);
                                let mut t = RichText::new(if here {
                                    "…".to_string()
                                } else {
                                    b.describe()
                                })
                                .monospace();
                                if conflict {
                                    t = t.color(crate::theme::warning());
                                }
                                if ui.button(t).on_hover_text("Click to change").clicked() {
                                    start = Some((a, Some(*b)));
                                }
                                if ui
                                    .small_button(crate::icons::X)
                                    .on_hover_text("Remove this shortcut")
                                    .clicked()
                                {
                                    remove = Some((a, *b));
                                }
                            }
                            let adding = capturing == Some((a, None));
                            if ui
                                .small_button(if adding { "…" } else { "+" })
                                .on_hover_text("Add a shortcut")
                                .clicked()
                            {
                                start = Some((a, None));
                            }
                        });
                        ui.end_row();
                    }
                });
        });
    let mut u = world.resource_mut::<UxUi>();
    u.shortcut_filter = filter;
    if let Some(s) = start {
        u.capturing = Some(s);
        u.last_message = None;
    }
    if let Some((a, b)) = remove {
        world.resource_mut::<Keymap>().unbind(a, b);
    }
    if reset {
        world.insert_resource(Keymap::default());
        world.resource_mut::<UxUi>().last_message = Some("Shortcuts reset to defaults".into());
    }
}

pub fn preferences_ui(world: &mut World, ui: &mut egui::Ui) {
    use crate::design::{self, space};
    use crate::ui::kit;
    let mut p = world.resource::<UxPrefs>().clone();
    let section = |ui: &mut egui::Ui, title: &str| {
        ui.add_space(space::LG);
        design::section_header(ui, title);
        ui.add_space(space::SM);
    };
    design::section_header(ui, "Theme");
    ui.add_space(space::SM);
    ui.horizontal(|ui| {
        for k in ThemeKind::ALL {
            let s = ThemeSettings {
                kind: k,
                custom: p.theme.custom,
            };
            if kit::theme_card(
                ui,
                &format!("{k:?}"),
                &crate::theme::visuals(&s),
                crate::theme::palette_for(&s).accent,
                p.theme.kind == k,
            )
            .clicked()
            {
                p.theme.kind = k;
            }
        }
    });
    if p.theme.kind == ThemeKind::Custom {
        ui.add_space(space::SM);
        let c = &mut p.theme.custom;
        egui::Grid::new("custom_theme")
            .num_columns(2)
            .spacing(egui::vec2(space::XXL, space::MD))
            .show(ui, |ui| {
                ui.label("Base");
                kit::segmented(
                    ui,
                    egui::Id::new("custom_theme_base"),
                    &mut c.dark,
                    &[(true, "Dark"), (false, "Light")],
                );
                ui.end_row();
                for (label, col) in [
                    ("Accent", &mut c.accent),
                    ("Panels", &mut c.panel),
                    ("Windows", &mut c.window),
                    ("Text", &mut c.text),
                ] {
                    ui.label(label);
                    ui.color_edit_button_srgb(col);
                    ui.end_row();
                }
                ui.label("Corner radius");
                ui.add(egui::Slider::new(&mut c.corner_radius, 0..=12));
                ui.end_row();
            });
        let pal = crate::theme::palette();
        ui.horizontal(|ui| {
            ui.colored_label(pal.error, "error");
            ui.colored_label(pal.warning, "warning");
            ui.colored_label(pal.success, "success");
            ui.colored_label(pal.info, "info");
            ui.colored_label(pal.accent, "accent");
        });
    }
    section(ui, "UI scale");
    ui.horizontal(|ui| {
        let mut pct = (p.ui_zoom * 100.0).round();
        if ui
            .add(
                egui::Slider::new(&mut pct, 50.0..=250.0)
                    .suffix(" %")
                    .step_by(5.0),
            )
            .changed()
        {
            p.ui_zoom = pct / 100.0;
        }
        if ui
            .add_enabled((p.ui_zoom - 1.0).abs() > 1e-3, egui::Button::new("Reset"))
            .clicked()
        {
            p.ui_zoom = 1.0;
        }
    });
    let ppp = ui.ctx().pixels_per_point();
    ui.label(
        RichText::new(format!(
            "On top of the display's scale. Now {ppp:.2} pixels per point. ⌘+ / ⌘− also zoom."
        ))
        .small()
        .weak(),
    );
    section(ui, "Interface");
    kit::switch_row(
        ui,
        "Tool names",
        "Show names next to the toolbar icons. Off: names appear in tooltips.",
        &mut p.tool_labels,
    );
    kit::switch_row(
        ui,
        "Reduce motion",
        "No slides, blooms or wipes. Presses, results and states still change colour.",
        &mut p.reduce_motion,
    );
    if cfg!(target_os = "macos") {
        kit::switch_row(
            ui,
            "macOS menu bar",
            "File, Edit, Create, Run… in the system menu bar instead of a row in the window.",
            &mut p.native_menu,
        );
        kit::switch_row(
            ui,
            "Top bar in the title bar",
            "Draw the top bar beside the window buttons. Applies on next launch.",
            &mut p.unified_titlebar,
        );
    }
    section(ui, "Performance");
    kit::switch_row(
        ui,
        "Lower the frame rate when idle",
        "20 frames a second after a moment without input. Input, Play and previews bring full speed back. Turn off if an animated shader should stay perfectly smooth.",
        &mut p.idle_throttle,
    );
    kit::switch_row(
        ui,
        "Save power in the background",
        "Redraw a few times a second while another app is in front and nothing runs. Play, builds, imports and MCP clients keep full speed.",
        &mut p.power_saving,
    );
    section(ui, "Guidance");
    let mut hints = !p.guide.hints_off;
    if kit::switch_row(
        ui,
        "Inline hints",
        "Tips in empty panels and contextual callouts.",
        &mut hints,
    ) {
        p.guide.hints_off = !hints;
    }
    ui.horizontal(|ui| {
        if ui
            .button("Reset hints")
            .on_hover_text("Show closed hints again")
            .clicked()
        {
            p.guide.dismissed_hints.clear();
        }
        if ui.button("Show welcome").clicked() {
            p.guide.welcome_dismissed = false;
            world
                .resource_mut::<crate::guide::GuideState>()
                .welcome_open = true;
        }
    });
    if !p.guide.completed.is_empty() {
        ui.label(
            RichText::new(format!(
                "Finished workflows: {}",
                p.guide.completed.join(", ")
            ))
            .small()
            .weak(),
        );
    }
    section(ui, "Layout");
    ui.label(format!(
        "Current: {}",
        world.resource::<LayoutState>().current
    ));
    ui.label(
        RichText::new("Window › Layout to switch or save layouts.")
            .small()
            .weak(),
    );
    ui.add_space(space::LG);
    if p != *world.resource::<UxPrefs>() {
        world.insert_resource(p);
    }
}

pub(crate) fn register_core(app: &mut App) {
    app.init_resource::<Applied>()
        .init_resource::<UxUi>()
        .init_resource::<crate::guide::GuideState>()
        .init_resource::<LayoutState>()
        .init_resource::<crate::dock::Docks>()
        .init_resource::<crate::commands::CommandPopup>()
        .init_resource::<crate::commands::CommandRegistry>()
        .add_systems(
            Startup,
            (apply_loaded, crate::guide::maybe_open_welcome).chain(),
        )
        .add_systems(Last, persist);
    load(app.world_mut());
}
