//! Project Settings and Build Settings windows (Project menu).
//!
//! * The settings live in [`ProjectSettings`] (`assets/project.ron`), loaded
//!   when the editor starts and saved shortly after every change. Edits go
//!   through [`SetResource`], so they're undoable. They don't mark the scene
//!   dirty.
//! * Categories: Project, Rendering, Input, Audio, Physics, Gameplay, Build,
//!   Plugins. Most are drawn by the reflection inspector. Input has its own
//!   editor with **Listen** rebinding: the next key or gamepad button (or
//!   stick/trigger push) becomes the binding.
//! * Build Settings: pick a target and a profile, then Build or Build & Run,
//!   with stage, progress, the current crate and errors (see
//!   [`crate::packaging`]).

use crate::history::{self, SetResource};
use crate::packaging::{self, BuildStatus, Stage};
use crate::state::*;
use crate::ui::reflect_ui::{ReflectCx, edit_default};
use becy_runtime::input::{ActionKind, Binding, InputAction, InputMap, Stick};
use becy_runtime::project::{BuildProfile, BuildTarget, ProjectSettings};
use bevy::input::gamepad::{Gamepad, GamepadAxis};
use bevy::prelude::*;
use bevy_egui::egui::{self, RichText, Ui};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::Ordering;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Category {
    #[default]
    Project,
    Rendering,
    Input,
    Audio,
    Physics,
    Gameplay,
    Build,
    Plugins,
}

impl Category {
    pub const ALL: [Category; 8] = [
        Category::Project,
        Category::Rendering,
        Category::Input,
        Category::Audio,
        Category::Physics,
        Category::Gameplay,
        Category::Build,
        Category::Plugins,
    ];
    fn icon(self) -> &'static str {
        use crate::icons as i;
        match self {
            Category::Project => i::CUBE,
            Category::Rendering => i::MONITOR,
            Category::Input => i::GAME_CONTROLLER,
            Category::Audio => i::SPEAKER_HIGH,
            Category::Physics => i::ATOM,
            Category::Gameplay => i::SLIDERS,
            Category::Build => i::HAMMER,
            Category::Plugins => i::PUZZLE_PIECE,
        }
    }
}

/// Where a captured binding goes.
#[derive(Clone, Debug, PartialEq)]
pub struct Listening {
    pub action: usize,
    /// `None` = add a new binding.
    pub binding: Option<usize>,
    /// Frames since listening started (inputs pressed while starting are ignored).
    pub frames: u32,
}

#[derive(Resource, Default)]
pub struct ProjectSettingsUi {
    pub open: bool,
    pub category: Category,
    pub listening: Option<Listening>,
    pub build_open: bool,
    /// Installed rustup targets and whether wasm-bindgen exists (checked when Build Settings opens).
    pub toolchain: Option<(HashSet<String>, bool)>,
}

/// What is on disk (to know when to save).
#[derive(Resource, Default)]
pub struct SavedSettings {
    pub settings: Option<ProjectSettings>,
    /// Real time of the last unsaved change.
    pub changed_at: Option<f64>,
    /// The file couldn't be read: don't overwrite it until the user edits.
    pub load_error: Option<String>,
}

pub fn assets_dir(world: &World) -> PathBuf {
    world
        .resource::<EditorDocument>()
        .project_root
        .join("assets")
}

/// Load `assets/project.ron` into the world (startup, and "Reload").
pub fn load(world: &mut World) {
    let dir = assets_dir(world);
    match ProjectSettings::load(&dir) {
        Ok(s) => {
            world.insert_resource(s.clone());
            *world.resource_mut::<SavedSettings>() = SavedSettings {
                settings: Some(s),
                changed_at: None,
                load_error: None,
            };
        }
        Err(e) => {
            world.resource::<ConsoleLog>().error(format!("Project settings: {e} (using defaults; the file is left untouched until you change a setting)"));
            let s = world
                .get_resource::<ProjectSettings>()
                .cloned()
                .unwrap_or_default();
            *world.resource_mut::<SavedSettings>() = SavedSettings {
                settings: Some(s),
                changed_at: None,
                load_error: Some(e),
            };
        }
    }
}

/// Save now. Returns the error, also logged.
pub fn save(world: &mut World) -> Result<(), String> {
    let s = world.resource::<ProjectSettings>().clone();
    let r = s.save(&assets_dir(world));
    match &r {
        Ok(()) => {
            let mut saved = world.resource_mut::<SavedSettings>();
            saved.settings = Some(s);
            saved.changed_at = None;
            saved.load_error = None;
        }
        Err(e) => world
            .resource::<ConsoleLog>()
            .error(format!("Could not save project settings: {e}")),
    }
    r
}

/// Save half a second after the last change.
fn autosave(world: &mut World) {
    let Some(current) = world.get_resource::<ProjectSettings>() else {
        return;
    };
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    let saved = world.resource::<SavedSettings>();
    if saved.settings.as_ref() == Some(current) {
        if saved.changed_at.is_some() {
            world.resource_mut::<SavedSettings>().changed_at = None;
        }
        return;
    }
    match saved.changed_at {
        None => world.resource_mut::<SavedSettings>().changed_at = Some(now),
        Some(t) if now - t > 0.5 => {
            let _ = save(world);
        }
        _ => {}
    }
}

/// Undoable settings edit that leaves the scene's dirty flag alone.
pub fn apply_edit(world: &mut World, after: ProjectSettings, label: &str, gesture: bool) {
    let before = world.resource::<ProjectSettings>().clone();
    if before == after {
        return;
    }
    let dirty = world.resource::<EditorDocument>().dirty;
    let cmd = SetResource {
        before,
        after,
        label: label.into(),
    };
    let _ = if gesture {
        history::execute_gesture(world, cmd)
    } else {
        history::execute(world, cmd)
    };
    world.resource_mut::<EditorDocument>().dirty = dirty;
}

// ================================================================ rebinding

const AXES: [GamepadAxis; 6] = [
    GamepadAxis::LeftStickX,
    GamepadAxis::LeftStickY,
    GamepadAxis::LeftZ,
    GamepadAxis::RightStickX,
    GamepadAxis::RightStickY,
    GamepadAxis::RightZ,
];

/// The binding the player is pressing right now, if any: a key just
/// pressed, a gamepad button just pressed, or an axis pushed past 0.6.
pub fn capture_binding(
    keys: Option<&ButtonInput<KeyCode>>,
    gamepads: &[&Gamepad],
    kind: ActionKind,
) -> Option<Binding> {
    if let Some(k) = keys.and_then(|k| k.get_just_pressed().next()) {
        return Some(Binding::Key(*k));
    }
    for pad in gamepads {
        if let Some(b) = pad.get_just_pressed().next() {
            return Some(Binding::GamepadButton(*b));
        }
        for axis in AXES {
            let v = pad.get(axis).unwrap_or(0.0);
            if v.abs() > 0.6 {
                return Some(match (kind, axis) {
                    (ActionKind::Axis2D, GamepadAxis::LeftStickX | GamepadAxis::LeftStickY) => {
                        Binding::Stick(Stick::Left)
                    }
                    (ActionKind::Axis2D, GamepadAxis::RightStickX | GamepadAxis::RightStickY) => {
                        Binding::Stick(Stick::Right)
                    }
                    _ => Binding::GamepadAxis {
                        axis,
                        positive: v > 0.0,
                    },
                });
            }
        }
    }
    None
}

/// Put a captured binding where [`Listening`] points.
pub fn assign_binding(map: &mut InputMap, target: &Listening, binding: Binding) {
    let Some(action) = map.actions.get_mut(target.action) else {
        return;
    };
    match target.binding.and_then(|i| action.bindings.get_mut(i)) {
        Some(slot) => *slot = binding,
        None => {
            if !action.bindings.contains(&binding) {
                action.bindings.push(binding);
            }
        }
    }
}

/// While listening, take the next input as the binding.
fn listen(world: &mut World) {
    let Some(mut target) = world.resource::<ProjectSettingsUi>().listening.clone() else {
        return;
    };
    target.frames += 1;
    if target.frames < 3 {
        world.resource_mut::<ProjectSettingsUi>().listening = Some(target);
        return;
    }
    let kind = world
        .resource::<ProjectSettings>()
        .input
        .actions
        .get(target.action)
        .map(|a| a.kind)
        .unwrap_or_default();
    let captured = {
        let mut q = world.query::<&Gamepad>();
        let pads: Vec<&Gamepad> = q.iter(world).collect();
        capture_binding(world.get_resource::<ButtonInput<KeyCode>>(), &pads, kind)
    };
    let Some(binding) = captured else {
        world.resource_mut::<ProjectSettingsUi>().listening = Some(target);
        return;
    };
    let mut after = world.resource::<ProjectSettings>().clone();
    assign_binding(&mut after.input, &target, binding);
    world.resource_mut::<ProjectSettingsUi>().listening = None;
    apply_edit(world, after, "Rebind input", false);
    world
        .resource::<ConsoleLog>()
        .info(format!("Bound {}", binding.label()));
}

pub fn is_listening(world: &World) -> bool {
    world
        .get_resource::<ProjectSettingsUi>()
        .is_some_and(|u| u.listening.is_some())
}

// ================================================================ windows

pub fn windows(world: &mut World, ctx: &egui::Context) {
    if world.resource::<ProjectSettingsUi>().open {
        project_settings_window(world, ctx);
    }
    if world.resource::<ProjectSettingsUi>().build_open {
        build_settings_window(world, ctx);
    }
}

fn project_settings_window(world: &mut World, ctx: &egui::Context) {
    let mut open = true;
    crate::ui::window::MacWindow::new("project_settings_window", "Project Settings")
        .size(760.0, 540.0)
        .pad(0.0)
        .show(ctx, &mut open, |ui| project_settings_ui(world, ui));
    if !open {
        let mut u = world.resource_mut::<ProjectSettingsUi>();
        u.open = false;
        u.listening = None;
    }
}

/// The Project Settings contents (also used headlessly by tests).
pub fn project_settings_ui(world: &mut World, ui: &mut Ui) {
    let mut category = world.resource::<ProjectSettingsUi>().category;
    use crate::design::{self, space};
    let s = design::surfaces_of(ui);
    let inside = ui.available_rect_before_wrap();
    const SIDE: f32 = 176.0;
    // The sidebar runs the full height, on its own surface (System Settings).
    let side = egui::Rect::from_min_max(
        inside.min,
        egui::pos2(inside.left() + SIDE, inside.bottom()),
    );
    let r = design::radius::WINDOW - 1;
    ui.painter().rect_filled(
        side,
        egui::CornerRadius {
            nw: 0,
            ne: 0,
            sw: r,
            se: 0,
        },
        if s.dark {
            s.chrome.gamma_multiply(0.6)
        } else {
            s.chrome.gamma_multiply(0.7)
        },
    );
    ui.painter().vline(
        side.right(),
        side.y_range(),
        egui::Stroke::new(1.0, s.border),
    );
    {
        let ui = &mut ui.new_child(
            egui::UiBuilder::new()
                .id_salt("settings_side")
                .max_rect(side.shrink(space::MD))
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        {
            ui.spacing_mut().item_spacing.y = 2.0;
            for c in Category::ALL {
                if crate::ui::window::sidebar_item(ui, c.icon(), &format!("{c:?}"), category == c)
                    .clicked()
                {
                    category = c;
                }
            }
            ui.spacing_mut().item_spacing.y = space::SM;
            ui.add_space(space::MD);
            let unsaved = world.resource::<SavedSettings>().changed_at.is_some();
            if ui
                .add_enabled(unsaved, egui::Button::new("Save now"))
                .clicked()
            {
                let _ = save(world);
            }
            if ui
                .button("Reload")
                .on_hover_text("Re-read assets/project.ron")
                .clicked()
            {
                load(world);
            }
            if let Some(e) = world.resource::<SavedSettings>().load_error.clone() {
                ui.label(
                    RichText::new(format!(
                        "{i_warning}  project.ron is invalid",
                        i_warning = crate::icons::WARNING
                    ))
                    .color(crate::theme::error()),
                )
                .on_hover_text(e);
            }
        }
    }
    let main = egui::Rect::from_min_max(
        egui::pos2(side.right() + space::XL, inside.top() + space::LG),
        inside.max - egui::vec2(space::SM, space::SM),
    );
    let mut body = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("settings_main")
            .max_rect(main)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    body.set_clip_rect(main.expand(2.0).intersect(ui.clip_rect()));
    egui::ScrollArea::vertical()
        .id_salt(("settings_scroll", category as u8))
        .auto_shrink([false, false])
        .show(&mut body, |ui| {
            ui.set_max_width((ui.available_width() - space::LG).min(640.0));
            category_ui(world, ui, category);
            ui.add_space(space::XL);
        });
    ui.advance_cursor_after_rect(inside);
    world.resource_mut::<ProjectSettingsUi>().category = category;
}

fn category_ui(world: &mut World, ui: &mut Ui, category: Category) {
    let before = world.resource::<ProjectSettings>().clone();
    let mut s = before.clone();
    ui.label(
        RichText::new(format!("{category:?}"))
            .font(crate::icons::bold_font(
                ui.ctx(),
                crate::design::font::HEADING,
            ))
            .color(crate::design::surfaces_of(ui).text_strong),
    );
    ui.add_space(crate::design::space::SM);
    let registry_arc = world.resource::<AppTypeRegistry>().clone();
    let registry = registry_arc.read();
    let cx = ReflectCx::new(&registry, &[], &[]);
    let id = egui::Id::new("project_settings").with(category as u8);
    let changed = match category {
        Category::Project => {
            let mut c = edit_default(ui, &mut s.project, &cx, id);
            let scene = world.resource::<EditorDocument>().scene_path.clone();
            if let Ok(rel) = scene.strip_prefix(assets_dir(world)) {
                let rel = rel.to_string_lossy().replace('\\', "/");
                if rel != s.project.startup_scene
                    && ui
                        .button(format!("Start with the open scene ({rel})"))
                        .clicked()
                {
                    s.project.startup_scene = rel;
                    c = true;
                }
            }
            if !assets_dir(world).join(&s.project.startup_scene).exists() {
                ui.colored_label(
                    crate::theme::warning(),
                    format!(
                        "{i_warning}  The startup scene doesn't exist (save it first).",
                        i_warning = crate::icons::WARNING
                    ),
                );
            }
            c
        }
        Category::Rendering => edit_default(ui, &mut s.rendering, &cx, id),
        Category::Input => {
            drop(registry);
            return input_ui(world, ui);
        }
        Category::Audio => edit_default(ui, &mut s.audio, &cx, id),
        Category::Physics => {
            let mut c = edit_default(ui, &mut s.physics, &cx, id);
            c |= layer_matrix_ui(ui, &mut s.physics);
            c
        }
        Category::Gameplay => {
            ui.label(RichText::new("Named values your game reads with ProjectSettings::gameplay.float(\"name\") etc.").weak());
            edit_default(ui, &mut s.gameplay, &cx, id)
        }
        Category::Build => {
            let c = edit_default(ui, &mut s.build, &cx, id);
            if ui.button("Open Build Settings…").clicked() {
                world.resource_mut::<ProjectSettingsUi>().build_open = true;
            }
            c
        }
        Category::Plugins => {
            let c = edit_default(ui, &mut s.plugins, &cx, id);
            ui.label(
                RichText::new("Editor extensions take effect the next time the editor starts.")
                    .weak(),
            );
            c
        }
    };
    drop(registry);
    if changed && s != before {
        apply_edit(world, s, &format!("Edit {category:?} settings"), true);
    }
}

/// Layer collision matrix (like Unity's): a triangle of checkboxes.
pub fn layer_matrix_ui(ui: &mut Ui, p: &mut becy_runtime::project::PhysicsProjectSettings) -> bool {
    let names: Vec<String> = p.layer_names.iter().take(32).cloned().collect();
    if names.is_empty() {
        return false;
    }
    let mut changed = false;
    ui.add_space(6.0);
    ui.label(RichText::new("Layer collision matrix").strong())
        .on_hover_text("Unchecked pairs never collide (on top of each collider's own masks)");
    egui::Grid::new("layer_matrix")
        .spacing([2.0, 2.0])
        .show(ui, |ui| {
            // One narrow column per layer, its number centred over its boxes.
            ui.spacing_mut().interact_size.x = 24.0;
            ui.label("");
            for j in (0..names.len()).rev() {
                ui.add_sized(
                    [24.0, 16.0],
                    egui::Label::new(RichText::new(j.to_string()).small().weak()),
                )
                .on_hover_text(&names[j]);
            }
            ui.end_row();
            for i in 0..names.len() {
                ui.label(RichText::new(format!("{i} {}", names[i])).small());
                for j in (0..names.len()).rev() {
                    if j < i {
                        ui.label("");
                        continue;
                    }
                    let mut on = p.collides(i, j);
                    if ui
                        .add(egui::Checkbox::without_text(&mut on))
                        .on_hover_text(format!("{} × {}", names[i], names[j]))
                        .changed()
                    {
                        p.set_collides(i, j, on);
                        changed = true;
                    }
                }
                ui.end_row();
            }
        });
    changed
}

fn input_ui(world: &mut World, ui: &mut Ui) {
    let before = world.resource::<ProjectSettings>().clone();
    let mut map = before.input.clone();
    let listening = world.resource::<ProjectSettingsUi>().listening.clone();
    let mut listen_to: Option<Option<Listening>> = None;
    let mut remove_action = None;
    ui.label(
        RichText::new(
            "Game code reads actions: ActionState::just_pressed(\"Jump\"), axis2(\"Move\").",
        )
        .weak(),
    );
    for (ai, action) in map.actions.iter_mut().enumerate() {
        crate::design::card(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut action.name).desired_width(120.0));
                egui::ComboBox::from_id_salt(("kind", ai))
                    .selected_text(format!("{:?}", action.kind))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut action.kind, ActionKind::Button, "Button");
                        ui.selectable_value(&mut action.kind, ActionKind::Axis2D, "Axis2D");
                    });
                ui.add(
                    egui::DragValue::new(&mut action.dead_zone)
                        .range(0.0..=0.95)
                        .speed(0.01)
                        .prefix("dead zone "),
                );
                if ui.small_button("Remove").clicked() {
                    remove_action = Some(ai);
                }
            });
            let mut remove = None;
            for (bi, b) in action.bindings.iter().enumerate() {
                ui.horizontal(|ui| {
                    let here = listening
                        .as_ref()
                        .is_some_and(|l| l.action == ai && l.binding == Some(bi));
                    let text = if here {
                        RichText::new("Press a key or button…")
                            .italics()
                            .color(crate::theme::attention())
                    } else {
                        RichText::new(b.label())
                    };
                    if ui
                        .add(egui::Button::new(text).min_size(egui::vec2(180.0, 0.0)))
                        .on_hover_text("Click, then press the new key or gamepad button")
                        .clicked()
                    {
                        listen_to = Some(if here {
                            None
                        } else {
                            Some(Listening {
                                action: ai,
                                binding: Some(bi),
                                frames: 0,
                            })
                        });
                    }
                    if ui
                        .small_button(crate::icons::X)
                        .on_hover_text("Remove binding")
                        .clicked()
                    {
                        remove = Some(bi);
                    }
                });
            }
            if let Some(bi) = remove {
                action.bindings.remove(bi);
            }
            ui.horizontal(|ui| {
                let adding = listening
                    .as_ref()
                    .is_some_and(|l| l.action == ai && l.binding.is_none());
                if ui
                    .button(if adding {
                        "Listening… (click to cancel)"
                    } else {
                        "Listen…"
                    })
                    .clicked()
                {
                    listen_to = Some(if adding {
                        None
                    } else {
                        Some(Listening {
                            action: ai,
                            binding: None,
                            frames: 0,
                        })
                    });
                }
                ui.menu_button("Add", |ui| {
                    let mut add = |b: Binding| {
                        if !action.bindings.contains(&b) {
                            action.bindings.push(b);
                        }
                    };
                    for m in [MouseButton::Left, MouseButton::Right, MouseButton::Middle] {
                        if ui.button(format!("Mouse {m:?}")).clicked() {
                            add(Binding::Mouse(m));
                        }
                    }
                    ui.separator();
                    let presets = [
                        (
                            "WASD",
                            Binding::Keys2D {
                                up: KeyCode::KeyW,
                                down: KeyCode::KeyS,
                                left: KeyCode::KeyA,
                                right: KeyCode::KeyD,
                            },
                        ),
                        (
                            "Arrow keys",
                            Binding::Keys2D {
                                up: KeyCode::ArrowUp,
                                down: KeyCode::ArrowDown,
                                left: KeyCode::ArrowLeft,
                                right: KeyCode::ArrowRight,
                            },
                        ),
                        ("Left stick", Binding::Stick(Stick::Left)),
                        ("Right stick", Binding::Stick(Stick::Right)),
                        ("Mouse motion", Binding::MouseMotion),
                        ("Touch", Binding::Touch),
                        (
                            "Touch stick (left half)",
                            Binding::VirtualStick {
                                right_half: false,
                                radius: 80.0,
                            },
                        ),
                        (
                            "Touch stick (right half)",
                            Binding::VirtualStick {
                                right_half: true,
                                radius: 80.0,
                            },
                        ),
                    ];
                    for (label, b) in presets {
                        if ui.button(label).clicked() {
                            add(b);
                        }
                    }
                });
            });
        });
    }
    if let Some(ai) = remove_action {
        map.actions.remove(ai);
        listen_to = Some(None);
    }
    ui.horizontal(|ui| {
        if ui
            .button(format!("{}  Action", crate::icons::PLUS))
            .clicked()
        {
            let n = (1..)
                .map(|i| format!("Action{i}"))
                .find(|n| map.action(n).is_none())
                .unwrap();
            map.actions.push(InputAction {
                name: n,
                kind: ActionKind::Button,
                bindings: Vec::new(),
                dead_zone: 0.15,
            });
        }
        if ui.button("Reset to defaults").clicked() {
            map = InputMap::default();
            listen_to = Some(None);
        }
    });
    if let Some(l) = listen_to {
        world.resource_mut::<ProjectSettingsUi>().listening = l;
    }
    if map != before.input {
        let mut after = before;
        after.input = map;
        apply_edit(world, after, "Edit input actions", true);
    }
}

fn build_settings_window(world: &mut World, ctx: &egui::Context) {
    let mut open = true;
    crate::ui::window::MacWindow::new("build_settings_window", "Build Settings")
        .size(560.0, 560.0)
        .scroll()
        .show(ctx, &mut open, |ui| build_settings_ui(world, ui));
    if !open {
        world.resource_mut::<ProjectSettingsUi>().build_open = false;
    }
}

/// Check rustup targets and wasm-bindgen (once per Build Settings opening).
pub fn refresh_toolchain(world: &mut World) {
    let installed = std::process::Command::new("rustup")
        .args(["target", "list", "--installed"])
        .output()
        .map(|o| packaging::parse_installed_targets(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_default();
    let wasm = std::process::Command::new("wasm-bindgen")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success());
    world.resource_mut::<ProjectSettingsUi>().toolchain = Some((installed, wasm));
}

pub fn build_settings_ui(world: &mut World, ui: &mut Ui) {
    if world.resource::<ProjectSettingsUi>().toolchain.is_none() {
        refresh_toolchain(world);
    }
    let (installed, wasm) = world
        .resource::<ProjectSettingsUi>()
        .toolchain
        .clone()
        .unwrap_or_default();
    let before = world.resource::<ProjectSettings>().clone();
    let mut s = before.clone();
    let status = world.resource::<BuildStatus>().clone();
    let busy = status.busy.load(Ordering::SeqCst);

    crate::design::section_header(ui, "Target");
    for t in BuildTarget::ALL {
        let missing = packaging::missing_requirements(t, &installed, wasm);
        ui.horizontal(|ui| {
            ui.radio_value(&mut s.build.target, t, t.label());
            match &missing {
                None => ui.label(
                    RichText::new("ready")
                        .color(crate::theme::success())
                        .small(),
                ),
                Some(m) => ui
                    .label(
                        RichText::new("setup needed")
                            .color(crate::theme::warning())
                            .small(),
                    )
                    .on_hover_text(m),
            };
        });
    }
    if let Some(m) = packaging::missing_requirements(s.build.target, &installed, wasm) {
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(crate::theme::warning(), format!("{i_warning}  {m}", i_warning = crate::icons::WARNING));
            if ui.small_button("Copy command").clicked() {
                if let Some(cmd) = m.split("Run: ").nth(1) {
                    ui.ctx().copy_text(cmd.to_string());
                }
            }
            if ui.small_button("Re-check").clicked() {
                world.resource_mut::<ProjectSettingsUi>().toolchain = None;
            }
            if s.build.target == BuildTarget::Web {
                let installs = world.resource::<crate::toolchain::ToolInstalls>().clone();
                if ui.add_enabled(!installs.busy(), egui::Button::new("Install Web toolchain").small()).on_hover_text("rustup target add wasm32-unknown-unknown, then wasm-bindgen-cli at the Cargo.lock version").clicked() {
                    crate::toolchain::start_install(world, crate::toolchain::Tool::Web);
                }
                match installs.state() {
                    Some(crate::toolchain::InstallState::Running(_, cmd)) => {
                        ui.spinner();
                        ui.label(RichText::new(cmd).small());
                    }
                    Some(crate::toolchain::InstallState::Done(_)) => {
                        world.resource_mut::<ProjectSettingsUi>().toolchain = None;
                    }
                    Some(crate::toolchain::InstallState::Failed(_, e)) => {
                        ui.colored_label(crate::theme::error(), e);
                    }
                    None => {}
                }
            }
        });
    }
    ui.add_space(crate::design::space::MD);
    crate::design::section_header(ui, "Profile");
    let options: Vec<(BuildProfile, String)> = BuildProfile::ALL
        .iter()
        .map(|p| (*p, format!("{p:?}")))
        .collect();
    let options: Vec<(BuildProfile, &str)> =
        options.iter().map(|(p, l)| (*p, l.as_str())).collect();
    crate::ui::kit::segmented(
        ui,
        egui::Id::new("build_profile"),
        &mut s.build.profile,
        &options,
    );
    ui.label(RichText::new(profile_help(s.build.profile)).weak());
    ui.horizontal(|ui| {
        ui.label("Output folder");
        ui.text_edit_singleline(&mut s.build.output_dir);
    });
    ui.checkbox(
        &mut s.build.strip_editor_files,
        "Leave out editor-only files (.becy metadata)",
    );
    ui.collapsing("Distribution", |ui| {
        if packaging::is_macos(s.build.target) {
            ui.checkbox(&mut s.build.macos_app_bundle, "macOS app bundle (.app)");
        }
        ui.checkbox(&mut s.build.sign, "Code-sign").on_hover_text("macOS: codesign · Windows: signtool");
        if s.build.sign {
            ui.horizontal(|ui| {
                ui.label("Identity");
                ui.text_edit_singleline(&mut s.build.sign_identity).on_hover_text("macOS: \"Developer ID Application: …\" or - for ad-hoc. Windows: certificate subject (empty = automatic)");
            });
            if packaging::is_macos(s.build.target) {
                ui.horizontal(|ui| {
                    ui.label("Notary profile");
                    ui.text_edit_singleline(&mut s.build.notary_profile).on_hover_text("A notarytool keychain profile (xcrun notarytool store-credentials …). Empty = don't notarize. Needs a Developer ID identity.");
                });
            }
        }
        ui.checkbox(&mut s.build.archive, "Also create a .zip of the package");
    });
    ui.label(format!("Startup scene: {}", s.project.startup_scene));
    if s != before {
        apply_edit(world, s.clone(), "Edit build settings", false);
    }
    ui.separator();

    ui.horizontal(|ui| {
        if ui
            .add_enabled(
                !busy,
                egui::Button::new(
                    RichText::new(format!("{}  Build", crate::icons::HAMMER))
                        .strong()
                        .color(if crate::design::surfaces_of(ui).dark {
                            egui::Color32::from_rgb(24, 20, 16)
                        } else {
                            egui::Color32::WHITE
                        }),
                )
                .fill(crate::theme::accent()),
            )
            .clicked()
        {
            start(world, false);
        }
        let native = s.build.target != BuildTarget::Web;
        if ui
            .add_enabled(!busy && native, egui::Button::new("Build & Run"))
            .clicked()
        {
            start(world, true);
        }
        let out = world
            .resource::<EditorDocument>()
            .project_root
            .join(&s.build.output_dir)
            .join(packaging::package_name(s.build.target, s.build.profile));
        if ui
            .add_enabled(!busy && out.exists(), egui::Button::new("Clean"))
            .on_hover_text(format!("Delete {}", out.display()))
            .clicked()
        {
            match std::fs::remove_dir_all(&out) {
                Ok(()) => world
                    .resource::<ConsoleLog>()
                    .info(format!("Removed {}", out.display())),
                Err(e) => world
                    .resource::<ConsoleLog>()
                    .error(format!("Could not remove {}: {e}", out.display())),
            }
        }
        if ui
            .add_enabled(out.exists(), egui::Button::new("Show in folder"))
            .clicked()
        {
            crate::assets::reveal_in_file_manager(&out);
        }
    });
    job_ui(ui, &status);
}

fn profile_help(p: BuildProfile) -> &'static str {
    match p {
        BuildProfile::Debug => "Unoptimized, full debug info. Fastest to compile; slow to run.",
        BuildProfile::Development => {
            "Optimized, with line tables for profiling and crash locations."
        }
        BuildProfile::Release => "Optimized. What you test before shipping.",
        BuildProfile::Shipping => {
            "Fully optimized (LTO, one codegen unit), symbols stripped. Slowest to compile."
        }
    }
}

/// Save the scene and settings, then start the build.
pub fn start(world: &mut World, run_after: bool) {
    crate::ops::save_scene(world);
    let _ = save(world);
    let settings = world.resource::<ProjectSettings>().clone();
    let root = world.resource::<EditorDocument>().project_root.clone();
    let log = world.resource::<ConsoleLog>().clone();
    let status = world.resource::<BuildStatus>().clone();
    let steps = world
        .get_resource::<crate::plugins::PluginRegistry>()
        .map(|r| {
            [
                r.steps(crate::api::BuildStage::BeforeCompile),
                r.steps(crate::api::BuildStage::AfterPackage),
            ]
            .concat()
        })
        .unwrap_or_default();
    packaging::start_build_with_steps(
        log,
        status,
        root.clone(),
        root.join("assets"),
        settings,
        run_after,
        steps,
    );
}

fn job_ui(ui: &mut Ui, status: &BuildStatus) {
    let Some(job) = status.job() else {
        ui.label(RichText::new("No build yet.").weak());
        return;
    };
    ui.separator();
    let color = match job.stage {
        Stage::Done => crate::theme::success(),
        Stage::Failed => crate::theme::error(),
        _ => crate::theme::info(),
    };
    let elapsed = job
        .elapsed
        .unwrap_or_else(|| job.started.elapsed())
        .as_secs_f32();
    ui.horizontal(|ui| {
        ui.colored_label(color, RichText::new(job.stage.label()).strong());
        ui.label(format!(
            "{} · {:?} · {elapsed:.0}s",
            job.target.label(),
            job.profile
        ));
    });
    let text = match job.stage {
        Stage::Compiling => format!(
            "{} crates{} {}",
            job.crates_compiled,
            job.expected_crates
                .map(|n| format!(" of ~{n}"))
                .unwrap_or_default(),
            job.current
        ),
        _ => job.message.clone(),
    };
    match job.progress() {
        Some(p) => ui.add(egui::ProgressBar::new(p).text(text)),
        None if matches!(job.stage, Stage::Failed) => ui.colored_label(color, text),
        None => ui.add(egui::ProgressBar::new(0.0).animate(true).text(text)),
    };
    if job.warnings > 0 {
        ui.label(RichText::new(format!("{} warnings", job.warnings)).weak());
    }
    if !job.errors.is_empty() {
        egui::CollapsingHeader::new(
            RichText::new(format!("{} errors", job.errors.len())).color(crate::theme::error()),
        )
        .default_open(true)
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .max_height(160.0)
                .show(ui, |ui| {
                    for e in &job.errors {
                        ui.label(RichText::new(e).monospace().small());
                    }
                });
        });
    }
    if let Some(out) = &job.output {
        ui.label(format!("Output: {}", out.display()));
    }
    if !matches!(job.stage, Stage::Done | Stage::Failed) {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(250));
    }
}

pub(crate) fn register_core(app: &mut App) {
    app.init_resource::<ProjectSettingsUi>()
        .init_resource::<SavedSettings>()
        .add_systems(Update, (autosave, listen));
    // Load now so everything that starts up sees the project's settings.
    if !app.world().contains_resource::<ProjectSettings>() {
        app.init_resource::<ProjectSettings>();
    }
    load(app.world_mut());
}
