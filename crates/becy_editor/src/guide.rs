//! Visual guidance: anchors, highlights, arrows, callouts, step indicators,
//! guided workflows and the first-run welcome.
//!
//! * **Anchors**: any widget can register its screen rect under a stable id
//!   ([`anchor`]); guidance targets ids, never coordinates, so it follows
//!   docking, pop-outs and resizing. Ids are listed in [`anchors`].
//! * **Workflows** ([`workflows`]): ordered steps, each with an instruction,
//!   a target anchor, a completion check on the editor state and an
//!   optional "Do it" action. Completion is detected, not clicked: the
//!   guide advances when the user actually does the thing. Steps that are
//!   already true (a scene that has a camera) complete at once.
//! * **Overlay** ([`overlay`]): a pulsing focus ring on the target, an arrow
//!   from a floating callout, and a step indicator. Nothing is modal: the
//!   whole editor stays usable, and the callout can be minimised or exited.
//! * **Welcome** ([`welcome_ui`]): five action cards on first run. Dismissal
//!   and finished workflows are remembered in `Library/ux_prefs.ron`
//!   ([`GuidePrefs`]). Help ▸ Welcome / Guided Workflows reopens them.

use crate::design::{self, Tone};
use crate::state::*;
use becy_runtime::prelude::*;
use bevy::prelude::*;
use bevy_egui::egui::{self, Color32, CornerRadius, RichText, Stroke};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

// ================================================================ anchors

/// Stable anchor ids registered by the editor shell.
pub mod anchors {
    pub const SCENE: &str = "topbar.scene";
    pub const SAVE: &str = "topbar.save";
    pub const CREATE: &str = "topbar.create";
    pub const TOOLS: &str = "topbar.tools";
    pub const PLAY: &str = "topbar.play";
    pub const SEARCH: &str = "topbar.search";
    pub const SETTINGS: &str = "topbar.settings";
    pub const BUILD: &str = "topbar.build";
    pub const HIERARCHY: &str = "panel.hierarchy";
    pub const INSPECTOR: &str = "panel.inspector";
    pub const ADD_COMPONENT: &str = "inspector.add_component";
    pub const ASSETS: &str = "panel.assets";
    pub const VIEWPORT: &str = "viewport";
}

fn anchor_id(id: &str) -> egui::Id {
    egui::Id::new(("becy_guide_anchor", id))
}

/// Register `rect` as the current position of anchor `id` (call every frame
/// the widget is drawn).
pub fn anchor(ctx: &egui::Context, id: &'static str, rect: egui::Rect) {
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| d.insert_temp(anchor_id(id), (rect, pass)));
}

/// Where anchor `id` was drawn this frame or the previous one.
pub fn anchor_rect(ctx: &egui::Context, id: &str) -> Option<egui::Rect> {
    let pass = ctx.cumulative_pass_nr();
    ctx.data(|d| d.get_temp::<(egui::Rect, u64)>(anchor_id(id)))
        .filter(|(_, p)| pass.saturating_sub(*p) <= 2)
        .map(|(r, _)| r)
}

// ================================================================ persisted progress

/// Saved with the other UX preferences (per project).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GuidePrefs {
    pub welcome_dismissed: bool,
    /// Ids of finished workflows.
    pub completed: Vec<String>,
    /// Inline hints the user closed ("hint:inspector.multi").
    pub dismissed_hints: Vec<String>,
    /// Hide all inline hints and empty-state tips.
    pub hints_off: bool,
}

impl GuidePrefs {
    pub fn is_completed(&self, id: &str) -> bool {
        self.completed.iter().any(|c| c == id)
    }
    pub fn hint_visible(&self, id: &str) -> bool {
        !self.hints_off && !self.dismissed_hints.iter().any(|h| h == id)
    }
}

// ================================================================ workflows

/// State captured when a step becomes active, so "add an entity" means
/// *another* entity, not one that was already there.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Baseline {
    pub scene: PathBuf,
    pub objects: usize,
    pub ui_nodes: usize,
}

impl Baseline {
    pub fn capture(world: &World) -> Self {
        Self {
            scene: world.resource::<EditorDocument>().scene_path.clone(),
            objects: count::<SceneObject>(world),
            ui_nodes: count_ui_nodes(world),
        }
    }
}

pub type Check = fn(&World, &Baseline) -> bool;
pub type DoIt = fn(&mut World);

#[derive(Clone)]
pub struct Step {
    pub title: &'static str,
    /// What to do, in one or two sentences.
    pub instruction: &'static str,
    /// Where to look.
    pub anchor: &'static str,
    pub done: Check,
    /// "Do it for me": the label and the action.
    pub action: Option<(&'static str, DoIt)>,
}

#[derive(Clone)]
pub struct Workflow {
    pub id: &'static str,
    pub icon: &'static str,
    pub title: &'static str,
    pub summary: &'static str,
    pub steps: Vec<Step>,
}

fn count<T: Component>(world: &World) -> usize {
    crate::commands::count_with(world, std::any::TypeId::of::<T>())
}

fn count_ui_nodes(world: &World) -> usize {
    world
        .try_query_filtered::<(), (With<Node>, With<SceneObject>)>()
        .map(|mut q| q.iter(world).count())
        .unwrap_or(0)
}

fn create(world: &mut World, path: &str) {
    if crate::create::create_entry_at(world, path, None, None).is_none() {
        world
            .resource::<ConsoleLog>()
            .warn(format!("Guide: no Create entry \"{path}\""));
    }
}

fn add_component<T: Component>(world: &mut World) {
    if world.resource::<Selection>().is_empty() {
        world
            .resource::<ConsoleLog>()
            .warn("Select an object first, then add the component.");
        return;
    }
    crate::ui::components::add_to_selection(world, std::any::TypeId::of::<T>());
}

fn selected_has<T: Component>(world: &World) -> bool {
    primary_entity(world).is_some_and(|e| world.get::<T>(e).is_some())
}

/// The built-in guided workflows.
pub fn workflows() -> Vec<Workflow> {
    use anchors as a;
    vec![
        Workflow {
            id: "scene",
            icon: crate::icons::FILM_SLATE,
            title: "Create a Scene",
            summary: "A new scene with an object, a camera and a light, saved and running.",
            steps: vec![
                Step {
                    title: "Create Scene",
                    instruction: "Start an empty scene from the scene menu (or File ▸ New Scene).",
                    anchor: a::SCENE,
                    done: |w, b| w.resource::<EditorDocument>().scene_path != b.scene,
                    action: Some(("New Scene", |w| {
                        crate::scene_ops::request(w, crate::scene_ops::SceneAction::New)
                    })),
                },
                Step {
                    title: "Add Entity",
                    instruction: "Use the + button at the bottom of the tool rail to add an object — a cube is a good start.",
                    anchor: a::CREATE,
                    done: |w, b| count::<SceneObject>(w) > b.objects,
                    action: Some(("Add a Cube", |w| create(w, "3D Object/Cube"))),
                },
                Step {
                    title: "Add Camera",
                    instruction: "Play mode looks through a game camera. Create ▸ Camera.",
                    anchor: a::CREATE,
                    done: |w, _| count::<GameCamera>(w) > 0,
                    action: Some(("Add a Camera", |w| create(w, "Camera"))),
                },
                Step {
                    title: "Add Light",
                    instruction: "Light the scene: Create ▸ Light ▸ Directional Light acts as the sun.",
                    anchor: a::CREATE,
                    done: |w, _| count::<LightKind>(w) > 0,
                    action: Some(("Add a Sun", |w| create(w, "Light/Directional Light"))),
                },
                Step {
                    title: "Save Scene",
                    instruction: "Save your work (⌘S). The dot next to the scene name means unsaved changes.",
                    anchor: a::SAVE,
                    done: |w, _| {
                        let d = w.resource::<EditorDocument>();
                        !d.dirty && d.scene_path.exists()
                    },
                    action: Some(("Save", crate::ops::save_scene)),
                },
                Step {
                    title: "Press Play",
                    instruction: "Run the game. Edits made while playing revert when you press Stop.",
                    anchor: a::PLAY,
                    done: |w, _| crate::runtime_host::transport_state(w) != PlayState::Edit,
                    action: Some(("Play", crate::ops::play)),
                },
            ],
        },
        Workflow {
            id: "character",
            icon: crate::icons::PERSON_SIMPLE_RUN,
            title: "Create a Character",
            summary: "A capsule that collides, walks with the keyboard, is followed by the camera and animates.",
            steps: vec![
                Step {
                    title: "Model",
                    instruction: "Create the character's body (a capsule) or drag a model from Assets into the scene, then keep it selected.",
                    anchor: a::CREATE,
                    done: |w, b| count::<SceneObject>(w) > b.objects && primary_entity(w).is_some(),
                    action: Some(("Add a Capsule", |w| create(w, "3D Object/Capsule"))),
                },
                Step {
                    title: "Collider",
                    instruction: "Give it a shape for physics: Inspector ▸ Add Component ▸ Physics Collider.",
                    anchor: a::ADD_COMPONENT,
                    done: |w, _| selected_has::<PhysicsCollider>(w),
                    action: Some(("Add Collider", add_component::<PhysicsCollider>)),
                },
                Step {
                    title: "Character Controller",
                    instruction: "Add a Character Body: it moves with MoveAndSlide and handles slopes and steps.",
                    anchor: a::ADD_COMPONENT,
                    done: |w, _| selected_has::<becy_runtime::physics::CharacterBody>(w),
                    action: Some((
                        "Add Character Body",
                        add_component::<becy_runtime::physics::CharacterBody>,
                    )),
                },
                Step {
                    title: "Input",
                    instruction: "Check which keys drive the character in Project Settings ▸ Input.",
                    anchor: a::SETTINGS,
                    done: |w, _| {
                        w.resource::<crate::project_settings::ProjectSettingsUi>()
                            .open
                    },
                    action: Some(("Open Input Settings", |w| {
                        w.resource_mut::<crate::project_settings::ProjectSettingsUi>()
                            .open = true
                    })),
                },
                Step {
                    title: "Camera",
                    instruction: "Make sure a game camera sees the character (Create ▸ Camera, then Align with View).",
                    anchor: a::CREATE,
                    done: |w, _| count::<GameCamera>(w) > 0,
                    action: Some(("Add a Camera", |w| create(w, "Camera"))),
                },
                Step {
                    title: "Animation",
                    instruction: "Add an Animator to the character and open its state machine in the Animation panel.",
                    anchor: a::ADD_COMPONENT,
                    done: |w, _| count::<becy_runtime::animation::Animator>(w) > 0,
                    action: Some((
                        "Add Animator",
                        add_component::<becy_runtime::animation::Animator>,
                    )),
                },
            ],
        },
        Workflow {
            id: "ui",
            icon: crate::icons::APP_WINDOW,
            title: "Create UI",
            summary: "A HUD: a canvas with a panel, text and a button that your gameplay code reacts to.",
            steps: vec![
                Step {
                    title: "Canvas",
                    instruction: "Every UI starts with a canvas: Create ▸ UI ▸ Canvas.",
                    anchor: a::CREATE,
                    done: |w, _| count::<becy_runtime::ui::UiCanvas>(w) > 0,
                    action: Some(("Add a Canvas", |w| create(w, "UI/Canvas"))),
                },
                Step {
                    title: "Panel",
                    instruction: "With the canvas selected, Create ▸ UI ▸ Panel adds a box inside it.",
                    anchor: a::CREATE,
                    done: |w, b| count_ui_nodes(w) > b.ui_nodes,
                    action: Some(("Add a Panel", |w| create(w, "UI/Panel"))),
                },
                Step {
                    title: "Text / Button",
                    instruction: "Add a Text or a Button. Drag it in the viewport (2D UI view) to place it.",
                    anchor: a::CREATE,
                    done: |w, _| {
                        count::<becy_runtime::ui::UiText>(w)
                            + count::<becy_runtime::ui::UiButton>(w)
                            > 0
                    },
                    action: Some(("Add a Button", |w| create(w, "UI/Button"))),
                },
                Step {
                    title: "Layout",
                    instruction: "Group elements with a Row or Column so they lay themselves out.",
                    anchor: a::CREATE,
                    done: |w, b| count_ui_nodes(w) > b.ui_nodes,
                    action: Some(("Add a Column", |w| create(w, "UI/Column"))),
                },
                Step {
                    title: "Input",
                    instruction: "Buttons send UiEvent::Clicked. Create a gameplay script that reads it.",
                    anchor: a::INSPECTOR,
                    done: |w, _| {
                        w.get_resource::<crate::ui::problems::NewScriptDialog>()
                            .is_some_and(|d| d.open)
                    },
                    action: Some(("New Rust Script…", |w| {
                        w.get_resource_or_init::<crate::ui::problems::NewScriptDialog>()
                            .open = true
                    })),
                },
            ],
        },
    ]
}

pub fn workflow(id: &str) -> Option<Workflow> {
    workflows().into_iter().find(|w| w.id == id)
}

// ================================================================ runtime state

#[derive(Clone, Debug, PartialEq)]
pub struct ActiveWorkflow {
    pub id: &'static str,
    pub step: usize,
    pub done: Vec<bool>,
    pub baseline: Baseline,
    /// Callout collapsed to a chip.
    pub minimized: bool,
}

/// Guidance state for this session (progress is saved in [`GuidePrefs`]).
#[derive(Resource, Default)]
pub struct GuideState {
    pub active: Option<ActiveWorkflow>,
    pub welcome_open: bool,
    pub workflows_open: bool,
    /// A finished workflow's name, shown briefly.
    pub celebrate: Option<(String, f64)>,
}

pub fn start(world: &mut World, id: &str) -> bool {
    let Some(wf) = workflow(id) else { return false };
    let baseline = Baseline::capture(world);
    let mut st = world.resource_mut::<GuideState>();
    st.active = Some(ActiveWorkflow {
        id: wf.id,
        step: 0,
        done: vec![false; wf.steps.len()],
        baseline,
        minimized: false,
    });
    st.welcome_open = false;
    st.workflows_open = false;
    true
}

pub fn exit(world: &mut World) {
    world.resource_mut::<GuideState>().active = None;
}

/// Advance the active workflow: mark the current step done when its check
/// passes, skip ahead through steps that are already true, and remember a
/// finished workflow. Runs every frame (cheap: counts are per archetype).
pub fn update(world: &mut World) {
    let Some(mut a) = world.resource::<GuideState>().active.clone() else {
        return;
    };
    let Some(wf) = workflow(a.id) else { return };
    let mut moved = false;
    while a.step < wf.steps.len() && (wf.steps[a.step].done)(world, &a.baseline) {
        a.done[a.step] = true;
        a.step += 1;
        a.baseline = Baseline::capture(world);
        moved = true;
    }
    if a.step >= wf.steps.len() {
        let t = world
            .get_resource::<Time<Real>>()
            .map(|t| t.elapsed_secs_f64())
            .unwrap_or(0.0);
        let mut st = world.resource_mut::<GuideState>();
        st.active = None;
        st.celebrate = Some((wf.title.to_string(), t));
        let mut prefs = world.resource_mut::<crate::ux::UxPrefs>();
        if !prefs.guide.is_completed(wf.id) {
            prefs.guide.completed.push(wf.id.to_string());
        }
        return;
    }
    if moved {
        a.minimized = false;
        world.resource_mut::<GuideState>().active = Some(a);
    }
}

/// Skip the current step.
pub fn skip(world: &mut World) {
    let baseline = Baseline::capture(world);
    if let Some(a) = world.resource_mut::<GuideState>().active.as_mut() {
        a.step += 1;
        a.baseline = baseline;
    }
}

/// Whether onboarding should appear (never in automated runs).
pub fn first_run_enabled() -> bool {
    std::env::var_os("BECY_SMOKE").is_none() && std::env::var_os("BECY_NO_WELCOME").is_none()
}

// ================================================================ overlay

/// Draw the active workflow's guidance on top of everything. Call once per
/// frame after all panels are drawn (so this frame's anchors are known).
pub fn overlay(world: &mut World, ctx: &egui::Context) {
    update(world);
    celebrate_toast(world, ctx);
    let Some(a) = world.resource::<GuideState>().active.clone() else {
        return;
    };
    let Some(wf) = workflow(a.id) else { return };
    let step = &wf.steps[a.step];
    let target = anchor_rect(ctx, step.anchor);
    let viewport = anchor_rect(ctx, anchors::VIEWPORT).unwrap_or(ctx.content_rect());
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::new("guide_overlay"),
    ));
    let k = design::pulse(ctx);
    if let Some(t) = target
        && !a.minimized
    {
        design::focus_ring(&painter, t, Tone::Accent, k);
    }

    // The callout floats in the viewport's lower-left corner: close enough to
    // the work, never over the panel being pointed at.
    let mut do_it = false;
    let mut skip_step = false;
    let mut quit = false;
    let mut toggle_min = false;
    let pos = egui::pos2(
        viewport.left() + design::space::LG,
        viewport.bottom() - design::space::LG,
    );
    let resp = egui::Area::new(egui::Id::new("guide_callout"))
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::LEFT_BOTTOM)
        .fixed_pos(pos)
        .show(ctx, |ui| {
            let s = design::surfaces_of(ui);
            egui::Frame::popup(ui.style())
                .fill(s.raised)
                .stroke(Stroke::new(1.0, Tone::Accent.color().gamma_multiply(0.6)))
                .corner_radius(CornerRadius::same(design::radius::LG))
                .inner_margin(egui::Margin::same(design::space::LG as i8))
                .show(ui, |ui| {
                    if a.minimized {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(wf.icon));
                            ui.label(RichText::new(format!("{} · {}/{}", wf.title, a.step + 1, wf.steps.len())).strong());
                            if ui.small_button(crate::icons::CARET_UP).on_hover_text("Show the guide").clicked() {
                                toggle_min = true;
                            }
                        });
                        return;
                    }
                    ui.set_width(300.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(wf.icon).size(design::font::TITLE));
                        ui.label(RichText::new(wf.title).strong().size(design::font::EMPHASIS).color(s.text_strong));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button(crate::icons::X).on_hover_text("Exit the guide (progress on this workflow is not kept)").clicked() {
                                quit = true;
                            }
                            if ui.small_button(crate::icons::CARET_DOWN).on_hover_text("Minimise: keep working, the guide keeps tracking").clicked() {
                                toggle_min = true;
                            }
                        });
                    });
                    ui.add_space(design::space::XS);
                    step_indicator(ui, &wf, &a);
                    ui.add_space(design::space::SM);
                    ui.label(RichText::new(format!("Step {} of {} · {}", a.step + 1, wf.steps.len(), step.title)).strong().color(Tone::Accent.color()));
                    ui.label(RichText::new(step.instruction).size(design::font::SMALL + 0.5));
                    if target.is_none() {
                        ui.add_space(design::space::XXS);
                        ui.label(RichText::new("The highlighted control is in a hidden panel — open it from Window.").size(design::font::CAPTION + 0.5).color(Tone::Warning.color()));
                    }
                    ui.add_space(design::space::SM);
                    ui.horizontal(|ui| {
                        if let Some((label, _)) = step.action
                            && design::primary_button(ui, label).on_hover_text("Do this step for me").clicked()
                        {
                            do_it = true;
                        }
                        if design::ghost_button(ui, "Skip").on_hover_text("Mark this step done and continue").clicked() {
                            skip_step = true;
                        }
                    });
                });
        });
    // Connection line from the callout to the target.
    if let Some(t) = target
        && !a.minimized
    {
        let from = resp.response.rect.right_top() + egui::vec2(-24.0, 0.0);
        let to = closest_point(t.expand(6.0), from);
        if from.distance(to) > 40.0 {
            design::guide_arrow(&painter, from, to, Tone::Accent);
            painter.circle_filled(to, 3.0 + 2.0 * k, Tone::Accent.color());
        }
    }
    if toggle_min && let Some(x) = world.resource_mut::<GuideState>().active.as_mut() {
        x.minimized = !x.minimized;
    }
    if do_it && let Some((_, f)) = step.action {
        f(world);
    }
    if skip_step {
        skip(world);
    }
    if quit {
        exit(world);
    }
}

fn closest_point(r: egui::Rect, p: egui::Pos2) -> egui::Pos2 {
    egui::pos2(
        p.x.clamp(r.left(), r.right()),
        p.y.clamp(r.top(), r.bottom()),
    )
}

/// Numbered dots joined by a line: done ✔, current (accent ring), upcoming.
pub fn step_indicator(ui: &mut egui::Ui, wf: &Workflow, a: &ActiveWorkflow) {
    let s = design::surfaces_of(ui);
    let n = wf.steps.len();
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 18.0), egui::Sense::hover());
    let p = ui.painter();
    let gap = if n > 1 {
        (w - 16.0) / (n as f32 - 1.0)
    } else {
        0.0
    };
    let y = rect.center().y;
    p.hline(
        rect.left() + 8.0..=rect.right() - 8.0,
        y,
        Stroke::new(1.5, s.border_strong),
    );
    for i in 0..n {
        let c = egui::pos2(rect.left() + 8.0 + gap * i as f32, y);
        if a.done.get(i).copied().unwrap_or(false) || i < a.step {
            p.circle_filled(c, 6.0, Tone::Success.color());
            p.text(
                c,
                egui::Align2::CENTER_CENTER,
                crate::icons::CHECK,
                egui::FontId::proportional(9.0),
                Color32::BLACK,
            );
        } else if i == a.step {
            p.circle_filled(c, 7.0, Tone::Accent.color());
            p.text(
                c,
                egui::Align2::CENTER_CENTER,
                format!("{}", i + 1),
                egui::FontId::proportional(9.0),
                Color32::BLACK,
            );
        } else {
            p.circle_filled(c, 6.0, s.sunken);
            p.circle_stroke(c, 6.0, Stroke::new(1.0, s.border_strong));
            p.text(
                c,
                egui::Align2::CENTER_CENTER,
                format!("{}", i + 1),
                egui::FontId::proportional(8.5),
                s.text_weak,
            );
        }
    }
    // Hover: list the steps.
    let titles: Vec<String> = wf
        .steps
        .iter()
        .enumerate()
        .map(|(i, st)| {
            format!(
                "{}{}. {}",
                if i < a.step {
                    format!("{}  ", crate::icons::CHECK)
                } else if i == a.step {
                    format!("{}  ", crate::icons::CARET_RIGHT)
                } else {
                    "     ".to_string()
                },
                i + 1,
                st.title
            )
        })
        .collect();
    ui.interact(rect, ui.id().with("steps"), egui::Sense::hover())
        .on_hover_text(titles.join("\n"));
}

fn celebrate_toast(world: &mut World, ctx: &egui::Context) {
    let Some((name, t0)) = world.resource::<GuideState>().celebrate.clone() else {
        return;
    };
    let now = world
        .get_resource::<Time<Real>>()
        .map(|t| t.elapsed_secs_f64())
        .unwrap_or(0.0);
    if now - t0 > 4.0 {
        world.resource_mut::<GuideState>().celebrate = None;
        return;
    }
    // Once per celebration; the toast keeps its own time.
    let seen = egui::Id::new("guide_celebrated");
    if ctx.data(|d| d.get_temp::<f64>(seen)) != Some(t0) {
        ctx.data_mut(|d| d.insert_temp(seen, t0));
        crate::ui::toasts::push(
            world,
            Tone::Success,
            crate::icons::CHECK_CIRCLE,
            format!("{name}: done"),
            None,
        );
    }
    ctx.request_repaint_after(std::time::Duration::from_millis(200));
}

// ================================================================ welcome & workflow picker

/// Cards in the welcome: icon, title, description, what it does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WelcomeAction {
    CreateScene,
    ImportAssets,
    AddEntities,
    BuildGameplay,
    RunGame,
}

impl WelcomeAction {
    pub const ALL: [WelcomeAction; 5] = [
        WelcomeAction::CreateScene,
        WelcomeAction::ImportAssets,
        WelcomeAction::AddEntities,
        WelcomeAction::BuildGameplay,
        WelcomeAction::RunGame,
    ];
    pub fn card(self) -> (&'static str, &'static str, &'static str) {
        match self {
            WelcomeAction::CreateScene => (
                crate::icons::FILM_SLATE,
                "Create a scene",
                "Guided: entity, camera, light, save, play.",
            ),
            WelcomeAction::ImportAssets => (
                crate::icons::DOWNLOAD_SIMPLE,
                "Import assets",
                "Drag files from Finder into Assets, or browse.",
            ),
            WelcomeAction::AddEntities => (
                crate::icons::PLUS_CIRCLE,
                "Add entities",
                "Search everything you can create.",
            ),
            WelcomeAction::BuildGameplay => (
                crate::icons::PERSON_SIMPLE_RUN,
                "Build gameplay",
                "Guided: a character with physics and input.",
            ),
            WelcomeAction::RunGame => (
                crate::icons::PLAY,
                "Run your game",
                "Play the open scene right here.",
            ),
        }
    }
    pub fn run(self, world: &mut World) {
        match self {
            WelcomeAction::CreateScene => {
                start(world, "scene");
            }
            WelcomeAction::ImportAssets => {
                let mut v = world.resource_mut::<PanelVisibility>();
                v.bottom = true;
                v.bottom_tab = BottomTab::Assets;
                world.resource_mut::<GuideState>().welcome_open = false;
                world
                    .resource::<ConsoleLog>()
                    .info("Drag files from Finder onto the Assets panel to import them.");
            }
            WelcomeAction::AddEntities => {
                world.resource_mut::<GuideState>().welcome_open = false;
                crate::keymap::run_action(world, crate::keymap::EditorAction::QuickCreate);
            }
            WelcomeAction::BuildGameplay => {
                start(world, "character");
            }
            WelcomeAction::RunGame => {
                world.resource_mut::<GuideState>().welcome_open = false;
                crate::ops::play(world);
            }
        }
    }
}

/// Open the welcome on first run (once per project).
pub fn maybe_open_welcome(world: &mut World) {
    if first_run_enabled()
        && !world
            .resource::<crate::ux::UxPrefs>()
            .guide
            .welcome_dismissed
    {
        world.resource_mut::<GuideState>().welcome_open = true;
    }
}

pub fn welcome_ui(world: &mut World, ctx: &egui::Context) {
    if !world.resource::<GuideState>().welcome_open {
        return;
    }
    // One question at a time: unsaved work comes first.
    if world
        .get_resource::<crate::recovery::Recovery>()
        .is_some_and(|r| r.offer.is_some())
    {
        return;
    }
    let completed = world
        .resource::<crate::ux::UxPrefs>()
        .guide
        .completed
        .clone();
    let rect = anchor_rect(ctx, anchors::VIEWPORT).unwrap_or(ctx.content_rect());
    let mut chosen = None;
    let mut close = false;
    let mut dont_show = false;
    let mut open_workflow = None;
    egui::Area::new(egui::Id::new("becy_welcome")).order(egui::Order::Foreground).pivot(egui::Align2::CENTER_CENTER).fixed_pos(rect.center()).show(ctx, |ui| {
        let s = design::surfaces_of(ui);
        let width = 644.0_f32.min(rect.width() - 24.0);
        crate::ui::window::frame(ui.visuals()).show(ui, |ui| {
            ui.set_width(width);
            let gap = ui.spacing().item_spacing.y;
            ui.spacing_mut().item_spacing.y = 0.0;
            let (bar, _) = ui.allocate_exact_size(egui::vec2(width, crate::ui::window::BAR), egui::Sense::hover());
            close = crate::ui::window::title_bar(ui, egui::Id::new("becy_welcome"), bar, "Welcome", true, false, crate::ui::window::Lights::CLOSE).is_some();
            let hero = egui::Rect::from_min_size(bar.left_bottom(), egui::vec2(width, 86.0));
            crate::ui::kit::dot_pattern(ui, hero, s.text_weak.gamma_multiply(0.45));
            egui::Frame::new().inner_margin(egui::Margin::same(design::space::XL as i8)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = gap;
                ui.label(RichText::new("Welcome to Becy").font(crate::icons::bold_font(ui.ctx(), design::font::DISPLAY)).color(s.text_strong));
                ui.label(RichText::new("Pick where to start. Everything here is also in the menus — close this any time.").color(s.text_weak));
                ui.add_space(design::space::LG);
                let cols = if ui.available_width() > 600.0 { 5 } else if ui.available_width() > 370.0 { 3 } else { 2 };
                egui::Grid::new("welcome_cards").num_columns(cols).spacing(egui::vec2(design::space::MD, design::space::MD)).show(ui, |ui| {
                    for (i, a) in WelcomeAction::ALL.iter().enumerate() {
                        let (icon, title, desc) = a.card();
                        if welcome_card(ui, icon, title, desc).clicked() {
                            chosen = Some(*a);
                        }
                        if (i + 1) % cols == 0 {
                            ui.end_row();
                        }
                    }
                });
                ui.add_space(design::space::LG);
                design::section_header(ui, "Guided workflows");
                // Rows as tall as their button, so the text centers on it.
                ui.spacing_mut().interact_size.y = design::size::BUTTON_LG;
                for wf in workflows() {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(wf.icon));
                        ui.label(RichText::new(wf.title).strong());
                        if completed.iter().any(|c| c == wf.id) {
                            design::badge(ui, "Done", Tone::Success);
                        }
                        // The button first, so the summary gets what is left (and
                        // ends in "…" instead of running under it).
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if design::secondary_button(ui, "Start").clicked() {
                                open_workflow = Some(wf.id);
                            }
                            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                ui.add(egui::Label::new(RichText::new(wf.summary).size(design::font::SMALL).color(s.text_weak)).truncate()).on_hover_text(wf.summary);
                            });
                        });
                    });
                }
                ui.add_space(design::space::MD);
                ui.horizontal(|ui| {
                    if ui.link("Don't show this again").clicked() {
                        dont_show = true;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if design::ghost_button(ui, "Explore on my own").clicked() {
                            dont_show = true;
                        }
                    });
                });
            });
        });
    });
    if let Some(a) = chosen {
        world
            .resource_mut::<crate::ux::UxPrefs>()
            .guide
            .welcome_dismissed = true;
        a.run(world);
        world.resource_mut::<GuideState>().welcome_open = false;
    }
    if let Some(id) = open_workflow {
        world
            .resource_mut::<crate::ux::UxPrefs>()
            .guide
            .welcome_dismissed = true;
        start(world, id);
    }
    if close {
        world.resource_mut::<GuideState>().welcome_open = false;
    }
    if dont_show {
        world
            .resource_mut::<crate::ux::UxPrefs>()
            .guide
            .welcome_dismissed = true;
        world.resource_mut::<GuideState>().welcome_open = false;
    }
}

fn welcome_card(ui: &mut egui::Ui, icon: &str, title: &str, desc: &str) -> egui::Response {
    let s = design::surfaces_of(ui);
    let size = egui::vec2(116.0, 138.0);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, title));
    let hovered = resp.hovered();
    let k = design::motion::hover(ui.ctx(), resp.id, hovered || resp.has_focus());
    let c = CornerRadius::same(design::radius::MD + 2);
    let accent = Tone::Accent.color();
    ui.painter()
        .rect_filled(rect, c, if s.dark { s.chrome } else { s.raised });
    if let Some(at) = ui.input(|i| i.pointer.hover_pos()) {
        crate::ui::kit::spotlight(ui, rect, at, accent, if hovered { k } else { 0.0 });
    }
    let p = ui.painter();
    p.rect_stroke(
        rect,
        c,
        Stroke::new(1.0, s.border_strong.lerp_to_gamma(accent, k)),
        egui::StrokeKind::Inside,
    );
    let x = rect.left() + 12.0;
    p.text(
        egui::pos2(x, rect.top() + 26.0),
        egui::Align2::LEFT_CENTER,
        icon,
        egui::FontId::proportional(22.0),
        s.text.lerp_to_gamma(accent, k),
    );
    p.text(
        egui::pos2(x, rect.top() + 56.0),
        egui::Align2::LEFT_CENTER,
        title,
        crate::icons::bold_font(ui.ctx(), design::font::SMALL + 0.5),
        s.text_strong,
    );
    let g = p.layout(
        desc.to_string(),
        egui::FontId::proportional(design::font::SMALL),
        s.text_weak,
        rect.width() - 22.0,
    );
    p.galley(egui::pos2(x, rect.top() + 69.0), g, s.text_weak);
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// Help ▸ Guided Workflows: a small window listing workflows.
pub fn workflows_window(world: &mut World, ctx: &egui::Context) {
    if !world.resource::<GuideState>().workflows_open {
        return;
    }
    let completed = world
        .resource::<crate::ux::UxPrefs>()
        .guide
        .completed
        .clone();
    let mut open = true;
    let mut start_id = None;
    crate::ui::window::MacWindow::new("guided_workflows", "Guided Workflows").size(500.0, 320.0).fixed().show(ctx, &mut open, |ui| {
        let s = design::surfaces_of(ui);
        ui.label(RichText::new("The guide highlights where to click and advances when you do it. The editor stays fully usable.").color(s.text_weak));
        ui.add_space(design::space::SM);
        for wf in workflows() {
            design::card(ui, |ui| {
                ui.set_width(ui.available_width());
                let icon_w = 30.0;
                let button_w = 64.0;
                let row = ui.available_width();
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.allocate_ui_with_layout(egui::vec2(icon_w, 24.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.set_min_width(icon_w);
                        ui.label(RichText::new(wf.icon).size(design::font::HEADING));
                    });
                    // The text has its own column: it wraps before the button.
                    ui.vertical(|ui| {
                        ui.set_width(row - icon_w - button_w);
                        ui.spacing_mut().item_spacing = egui::vec2(design::space::MD, design::space::XXS);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(wf.title).strong().size(design::font::EMPHASIS));
                            if completed.iter().any(|c| c == wf.id) {
                                design::badge(ui, "Done", Tone::Success);
                            }
                        });
                        ui.label(RichText::new(wf.summary).size(design::font::SMALL).color(s.text_weak));
                        ui.label(RichText::new(wf.steps.iter().map(|s| s.title).collect::<Vec<_>>().join(" → ")).size(design::font::CAPTION).color(s.text_weak));
                    });
                    ui.allocate_ui_with_layout(egui::vec2(button_w, 28.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if design::primary_button(ui, "Start").clicked() {
                            start_id = Some(wf.id);
                        }
                    });
                });
            });
            ui.add_space(design::space::SM);
        }
    });
    if !open {
        world.resource_mut::<GuideState>().workflows_open = false;
    }
    if let Some(id) = start_id {
        start(world, id);
    }
}

/// An inline, dismissible hint (remembered per project). Returns nothing;
/// draws nothing when hints are off or this one was closed.
pub fn inline_hint(world: &mut World, ui: &mut egui::Ui, id: &str, text: &str) {
    if !world
        .resource::<crate::ux::UxPrefs>()
        .guide
        .hint_visible(id)
    {
        return;
    }
    if design::callout(ui, Tone::Info, text, Some("Got it")) {
        world
            .resource_mut::<crate::ux::UxPrefs>()
            .guide
            .dismissed_hints
            .push(id.to_string());
    }
}
