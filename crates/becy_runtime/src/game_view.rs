//! Games that build their own cameras.
//!
//! Most scenes render through an authored [`GameCamera`](crate::GameCamera). A
//! bigger game often builds its whole camera stack in code instead: a 3D
//! camera drawing into a low-resolution render target, a 2D camera that shows
//! that picture full-screen with the HUD on top, a picture-in-picture camera
//! for a phone or a map. Mark those cameras with [`GameView`] and the host
//! treats them as the game's picture:
//!
//! * in the editor, while the game runs, every `GameView` camera that draws to
//!   the window is fitted to the game view (letterboxed to the project's
//!   resolution), the editor camera is switched off, and Becy's automatic
//!   UI-camera choice stands aside, so the game's own `IsDefaultUiCamera`
//!   stays where the game put it;
//! * in the player no fallback camera is spawned.
//!
//! [`GameViewFocus`] tells the game whether the pointer is over its picture,
//! so it only grabs the mouse when the click was meant for it (in the editor
//! a click on a panel is not).

use bevy::prelude::*;

/// A camera the game spawned itself, part of what it shows the player.
/// The game keeps control of `is_active`, `order` and render targets; the
/// host only sets the viewport of window-targeted ones.
#[derive(Component, Reflect, Clone, Copy, Default, Debug)]
#[reflect(Component, Default, Clone, @crate::inspect::ComponentCategory("Rendering/Camera"))]
pub struct GameView;

/// Where the game's picture is, from the game's point of view.
///
/// In the shipped game it is the whole window. In the editor the game view
/// is a rectangle inside the editor window, so reading `Window::cursor_position`
/// or `Window::width` would be off by the panels around it; read these
/// instead and the same code works in both.
#[derive(Resource, Clone, Copy, Debug)]
pub struct GameViewFocus {
    /// The pointer is over the game's picture (not over an editor panel), so
    /// a click is meant for the game (e.g. to grab the mouse).
    pub pointer_over: bool,
    /// The cursor in the game view, in logical pixels from its top-left corner.
    pub cursor: Option<Vec2>,
    /// Logical size of the game view.
    pub size: Vec2,
    /// An editor hosts the game and keeps these up to date; otherwise the
    /// runtime fills them from the primary window.
    pub host_managed: bool,
}

impl Default for GameViewFocus {
    fn default() -> Self {
        Self {
            pointer_over: true,
            cursor: None,
            size: Vec2::new(1280.0, 720.0),
            host_managed: false,
        }
    }
}

/// The shipped game: the game view is the primary window.
fn focus_from_window(
    mut focus: ResMut<GameViewFocus>,
    window: Query<&Window, With<bevy::window::PrimaryWindow>>,
) {
    if focus.host_managed {
        return;
    }
    let Ok(w) = window.single() else { return };
    let (cursor, size) = (w.cursor_position(), Vec2::new(w.width(), w.height()));
    if focus.cursor != cursor || focus.size != size || !focus.pointer_over {
        focus.cursor = cursor;
        focus.size = size;
        focus.pointer_over = true;
    }
}

/// Is any [`GameView`] camera present (a game that builds its own cameras)?
pub fn has_game_view(views: Query<(), With<GameView>>) -> bool {
    !views.is_empty()
}

pub(crate) fn plugin(app: &mut App) {
    app.register_type::<GameView>()
        .init_resource::<GameViewFocus>()
        .add_systems(
            PreUpdate,
            focus_from_window.after(bevy::input::InputSystems),
        );
}
