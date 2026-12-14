//! Scene document workflow: an unsaved-changes guard for every action that
//! replaces the open scene (New, Open, Reload, Quit, Edit Prefab, Return),
//! and prefab editing mode (open a prefab as the document, then return).

use crate::ops;
use crate::state::*;
use bevy::prelude::*;
use bevy::window::WindowCloseRequested;
use bevy_egui::egui;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq)]
pub enum SceneAction {
    New,
    Open(PathBuf),
    Reload,
    Quit,
    /// Open a prefab file as the document; remember the scene to return to.
    EditPrefab(PathBuf),
    ReturnFromPrefab,
    /// Close an additive scene.
    Unload(u32),
}

impl SceneAction {
    fn verb(&self) -> &'static str {
        match self {
            SceneAction::New => "creating a new scene",
            SceneAction::Open(_) => "opening another scene",
            SceneAction::Reload => "reloading from disk",
            SceneAction::Quit => "quitting",
            SceneAction::EditPrefab(_) => "editing the prefab",
            SceneAction::ReturnFromPrefab => "returning to the scene",
            SceneAction::Unload(_) => "closing the scene",
        }
    }
}

/// An action waiting for the user's answer in the unsaved-changes dialog.
#[derive(Resource, Default)]
pub struct PendingSceneAction(pub Option<SceneAction>);

/// Set by the window close button; handled by the UI pass.
#[derive(Resource, Default)]
pub struct QuitRequested(pub bool);

pub fn request(world: &mut World, action: SceneAction) {
    let dirty = world.resource::<EditorDocument>().dirty;
    if dirty && ops::is_editing(world) {
        world.resource_mut::<PendingSceneAction>().0 = Some(action);
    } else {
        perform(world, action);
    }
}

pub fn perform(world: &mut World, action: SceneAction) {
    match action {
        SceneAction::New => {
            ops::new_scene(world);
            world.resource_mut::<EditorDocument>().return_to = None;
        }
        SceneAction::Open(path) => {
            ops::open_scene(world, &path);
            world.resource_mut::<EditorDocument>().return_to = None;
            touch_recent(world, &path);
        }
        SceneAction::Reload => {
            let path = world.resource::<EditorDocument>().scene_path.clone();
            ops::open_scene(world, &path);
        }
        SceneAction::Quit => {
            world.write_message(AppExit::Success);
        }
        SceneAction::EditPrefab(path) => {
            let prev = world.resource::<EditorDocument>().scene_path.clone();
            let keep = world.resource::<EditorDocument>().return_to.clone();
            ops::open_scene(world, &path);
            if world.resource::<EditorDocument>().scene_path == path {
                world.resource_mut::<EditorDocument>().return_to = Some(keep.unwrap_or(prev));
            }
        }
        SceneAction::Unload(h) => {
            if let Err(e) = crate::multiscene::unload(world, h) {
                world.resource::<ConsoleLog>().error(e);
            }
        }
        SceneAction::ReturnFromPrefab => {
            if let Some(prev) = world.resource_mut::<EditorDocument>().return_to.take() {
                ops::open_scene(world, &prev);
            }
        }
    }
}

fn touch_recent(world: &mut World, path: &std::path::Path) {
    let rel = world
        .get_resource::<crate::assets::AssetDatabase>()
        .and_then(|db| becy_runtime::assets_rel(&db.root, path));
    if let (Some(rel), Some(mut prefs)) =
        (rel, world.get_resource_mut::<crate::assets::EditorPrefs>())
    {
        prefs.touch_scene(&rel);
    }
}

/// Modal "Save changes?" dialog. Call every frame from the UI pass.
pub fn unsaved_dialog(world: &mut World, ctx: &egui::Context) {
    if std::mem::take(&mut world.resource_mut::<QuitRequested>().0) {
        request(world, SceneAction::Quit);
    }
    let Some(action) = world.resource::<PendingSceneAction>().0.clone() else {
        return;
    };
    let name = {
        let doc = world.resource::<EditorDocument>();
        doc.scene_path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default()
    };
    let mut choice: Option<u8> = None;
    use crate::design;
    let dismissed = crate::ui::window::dialog(
        ctx,
        "unsaved_changes",
        "Unsaved Changes",
        400.0,
        true,
        |ui| {
            let s = design::surfaces_of(ui);
            ui.label(
                egui::RichText::new(format!("Save the changes to \u{201c}{name}\u{201d}?"))
                    .font(crate::icons::bold_font(ui.ctx(), design::font::TITLE))
                    .color(s.text_strong),
            );
            ui.label(
                egui::RichText::new(format!(
                    "Your changes are lost if you don't save them before {}.",
                    action.verb()
                ))
                .color(s.text_weak),
            );
            crate::ui::window::dialog_buttons(ui, |ui| {
                if design::primary_button(ui, "Save").clicked() {
                    choice = Some(0);
                }
                if design::secondary_button(ui, "Cancel").clicked() {
                    choice = Some(2);
                }
                // Apart from the others: it throws work away.
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    if design::button(ui, design::ButtonKind::Danger, "Don't Save").clicked() {
                        choice = Some(1);
                    }
                });
            });
            if ui.memory(|m| m.focused().is_none()) && ui.input(|i| i.key_pressed(egui::Key::Enter))
            {
                choice = Some(0);
            }
        },
    );
    if dismissed {
        choice = Some(2);
    }
    match choice {
        Some(0) => {
            world.resource_mut::<PendingSceneAction>().0 = None;
            ops::save_scene(world);
            if !world.resource::<EditorDocument>().dirty {
                perform(world, action);
            }
        }
        Some(1) => {
            world.resource_mut::<PendingSceneAction>().0 = None;
            perform(world, action);
        }
        Some(_) => world.resource_mut::<PendingSceneAction>().0 = None,
        None => {}
    }
}

/// Closing the main window asks to quit (other windows, like popped-out
/// panels, handle their own close).
pub fn watch_close_requests(
    mut msgs: MessageReader<WindowCloseRequested>,
    primary: Query<(), With<bevy::window::PrimaryWindow>>,
    mut quit: ResMut<QuitRequested>,
) {
    if msgs.read().any(|m| primary.contains(m.window)) {
        quit.0 = true;
    }
}

/// Banner shown while editing a prefab in isolation.
pub fn prefab_mode_banner(world: &mut World, ctx: &egui::Context, rect: egui::Rect) {
    let Some(ret) = world.resource::<EditorDocument>().return_to.clone() else {
        return;
    };
    let (name, roots) = {
        let doc = world.resource::<EditorDocument>();
        let n = doc
            .scene_path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let roots = world
            .try_query_filtered::<(), (With<becy_runtime::SceneObject>, Without<ChildOf>)>()
            .map(|mut q| q.iter(world).count())
            .unwrap_or(0);
        (n, roots)
    };
    let mut back = false;
    egui::Area::new(egui::Id::new("prefab_mode"))
        .fixed_pos(rect.center_top() + egui::vec2(-220.0, 8.0))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style())
                .fill(crate::theme::blend(
                    ui.visuals().window_fill,
                    crate::theme::info(),
                    0.18,
                ))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(format!("Editing prefab: {name}")).strong());
                        let scene = ret
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_default();
                        if ui
                            .button(format!(
                                "{i_caret_left}  Back to {scene}",
                                i_caret_left = crate::icons::CARET_LEFT
                            ))
                            .on_hover_text("Changes are applied to all instances when you save")
                            .clicked()
                        {
                            back = true;
                        }
                    });
                    if roots != 1 {
                        ui.colored_label(
                            crate::theme::warning(),
                            format!(
                                "{i_warning}  A prefab needs exactly one root object (now {roots})",
                                i_warning = crate::icons::WARNING
                            ),
                        );
                    }
                });
        });
    if back {
        request(world, SceneAction::ReturnFromPrefab);
    }
}
