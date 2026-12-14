//! Empty states for dock panels: what the panel is, why it's empty and
//! the next step, with a primary action. [`tab`] draws one in place of a
//! panel's content when the panel has nothing to show.

use crate::design::{EmptyAction, EmptyState};
use crate::dock::PanelTab;
use crate::state::*;
use becy_runtime::prelude::*;
use becy_runtime::sync::LockExt as _;
use bevy::prelude::*;
use bevy_egui::egui::Ui;

/// The empty state for a tab, if the tab is empty right now (headless-safe:
/// missing resources mean "not empty", so the real panel draws).
pub fn empty_state_for(world: &World, tab: PanelTab) -> Option<EmptyState> {
    let editing = crate::ops::is_editing(world);
    let objects = crate::commands::count_with(world, std::any::TypeId::of::<SceneObject>());
    match tab {
        PanelTab::Hierarchy if editing && objects == 0 => Some(
            EmptyState::new(crate::icons::TREE_STRUCTURE, "Scene is Empty", "The Hierarchy lists every entity in the scene and how they're parented. Create your first entity to begin.")
                .primary("Create Entity")
                .secondary("Guided setup")
                .hint("Tip: drop models and prefabs from Assets here or into the view."),
        ),
        PanelTab::Bottom(BottomTab::Console) if world.get_resource::<ConsoleLog>().is_some_and(|l| l.0.lock_ok().is_empty()) => Some(
            EmptyState::new(crate::icons::TERMINAL_WINDOW, "Console is Clear", "Messages from the editor and your game (info!, warn!, error!) appear here, with their source location.")
                .primary("Play")
                .hint("Errors and warnings are also counted in the status bar."),
        ),
        PanelTab::Bottom(BottomTab::Problems)
            if world.get_resource::<crate::rust::cargo::CargoTasks>().is_some_and(|t| t.last.is_empty() && t.running().is_none()) =>
        {
            Some(
                EmptyState::new(crate::icons::CHECK_CIRCLE, "No Problems Reported", "Compiler errors and warnings from cargo and rust-analyzer appear here, linked to the line that caused them. Nothing has been checked yet.")
                    .primary("Run cargo check")
                    .secondary("New Rust Script…"),
            )
        }
        PanelTab::Bottom(BottomTab::Profiler) if world.get_resource::<crate::profiler::Profiler>().is_some_and(|p| !p.enabled) => Some(
            EmptyState::new(crate::icons::CHART_LINE, "Profiler is Off", "Record frame times, per-system costs, a timeline and memory use — in Edit mode or while playing.").primary("Start Recording"),
        ),
        PanelTab::Bottom(BottomTab::Animation) if primary_entity(world).is_none() && world.get_resource::<crate::animation::AnimationPreview>().is_some_and(|p| p.root.is_none()) => Some(
            EmptyState::new(crate::icons::FILM_STRIP, "Nothing to Animate", "Select an object to edit its clips on the timeline, or its Animator's state machine.")
                .primary(if objects > 0 { "Select Entity" } else { "Create Entity" })
                .hint("Clips are keyed relative to the object with the Animator."),
        ),
        _ => None,
    }
}

/// Draw `tab`'s empty state if it has one. True when drawn (skip the panel).
pub fn tab(world: &mut World, ui: &mut Ui, tab: PanelTab) -> bool {
    let Some(es) = empty_state_for(world, tab) else {
        return false;
    };
    let Some(action) = es.show(ui) else {
        return true;
    };
    run(world, tab, action);
    true
}

fn run(world: &mut World, tab: PanelTab, action: EmptyAction) {
    use crate::keymap::{EditorAction, run_action};
    match (tab, action) {
        (PanelTab::Hierarchy, EmptyAction::Primary) => run_action(world, EditorAction::QuickCreate),
        (PanelTab::Hierarchy, EmptyAction::Secondary) => {
            crate::guide::start(world, "scene");
        }
        (PanelTab::Bottom(BottomTab::Console), _) => crate::ops::play(world),
        (PanelTab::Bottom(BottomTab::Problems), EmptyAction::Primary) => {
            crate::rust::cargo::run(world, crate::rust::cargo::CargoCommand::Check)
        }
        (PanelTab::Bottom(BottomTab::Problems), EmptyAction::Secondary) => {
            world
                .resource_mut::<crate::ui::problems::NewScriptDialog>()
                .open = true
        }
        (PanelTab::Bottom(BottomTab::Profiler), _) => {
            world.resource_mut::<crate::profiler::Profiler>().enabled = true
        }
        (PanelTab::Bottom(BottomTab::Animation), _) => {
            if !select_first(world) {
                run_action(world, EditorAction::QuickCreate);
            }
        }
        _ => {}
    }
}

/// Select an entity to show something useful: one with an Animator if any,
/// else the first scene object. False when the scene is empty.
pub fn select_first(world: &mut World) -> bool {
    let animated = world
        .query_filtered::<&EditorId, With<becy_runtime::animation::Animator>>()
        .iter(world)
        .next()
        .copied();
    let any = world
        .query_filtered::<&EditorId, With<SceneObject>>()
        .iter(world)
        .next()
        .copied();
    match animated.or(any) {
        Some(id) => {
            world.resource_mut::<Selection>().set(id);
            true
        }
        None => false,
    }
}
