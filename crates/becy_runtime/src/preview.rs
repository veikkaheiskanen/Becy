//! Edit-mode previews of what the game builds.
//!
//! Some games build their world in code from authored data: terrain from a
//! heightmap and a few lakes, roads from control points, towns from lots and
//! rows. In the editor you want to see that world while you edit the data,
//! not only in Play. This module gives game code a sanctioned way to do so:
//!
//! * systems in [`EditPreviewSet`] run in the editor while you edit (never in
//!   Play, never in the shipped game);
//! * entities they spawn carry [`PreviewContent`]: the editor never saves them,
//!   never selects them (a click goes through to the scene object behind),
//!   hides them from the Hierarchy and does not count them as the game's
//!   runtime objects. The game clears them itself at `GameStart` (or keeps
//!   them, if the preview *is* the world) and rebuilds them after `GameStop`.
//!
//! The editor inserts [`EditPreviewEnabled`] (View ▸ Game Preview turns it
//! off); without it the set never runs.

use bevy::prelude::*;

/// Spawned by an Edit-mode preview. Not saved, not selectable, not listed.
/// Descendants count too.
#[derive(Component, Reflect, Clone, Copy, Default, Debug)]
#[reflect(Component, Default, Clone)]
pub struct PreviewContent;

/// Present (and `true`) when an editor hosts the runtime and wants previews.
#[derive(Resource, Clone, Copy, Debug)]
pub struct EditPreviewEnabled(pub bool);

impl Default for EditPreviewEnabled {
    fn default() -> Self {
        Self(true)
    }
}

/// Systems that build Edit-mode previews. Runs in `Update` only while editing.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct EditPreviewSet;

/// The run condition of [`EditPreviewSet`]: an editor wants previews and the
/// game isn't running (or about to).
pub fn preview_should_run(
    enabled: Option<Res<EditPreviewEnabled>>,
    state: Res<State<crate::PlayState>>,
    next: Res<NextState<crate::PlayState>>,
) -> bool {
    enabled.is_some_and(|e| e.0)
        && *state.get() == crate::PlayState::Edit
        && !matches!(*next, NextState::Pending(s) if s != crate::PlayState::Edit)
}

/// Is `e` (or an ancestor) preview content?
pub fn is_preview(world: &World, mut e: Entity) -> bool {
    loop {
        if world.get::<PreviewContent>(e).is_some() {
            return true;
        }
        match world.get::<ChildOf>(e) {
            Some(p) => e = p.parent(),
            None => return false,
        }
    }
}

pub(crate) fn plugin(app: &mut App) {
    app.register_type::<PreviewContent>()
        .configure_sets(Update, EditPreviewSet.run_if(preview_should_run));
}
