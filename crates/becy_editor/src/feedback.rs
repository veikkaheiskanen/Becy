//! Action reports: the one line in the status bar that confirms what just
//! happened ("Saved Main", "Undo Move", "Deleted 3 objects"), the way a
//! DCC's info bar does. A report lights up when it arrives, stays a few
//! seconds and fades; the next report replaces it. Errors stay longer.
//!
//! Reports are written by the operations themselves (save, undo / redo,
//! duplicate, delete, create), so keyboard shortcuts, menus, the command
//! palette and MCP clients all get the same confirmation.

use crate::design::Tone;
use bevy::prelude::*;

/// The latest report.
#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub icon: &'static str,
    pub text: String,
    pub tone: Tone,
    /// `Time<Real>` seconds when it was reported.
    pub at: f64,
}

#[derive(Resource, Default, Clone, Debug)]
pub struct Feedback {
    pub report: Option<Report>,
    /// Bumped on every report (so a repeat of the same text flashes again).
    pub serial: u64,
}

fn now(world: &World) -> f64 {
    world
        .get_resource::<Time<Real>>()
        .map(|t| t.elapsed_secs_f64())
        .unwrap_or(0.0)
}

/// Report an action's result in the status bar.
pub fn report(world: &mut World, tone: Tone, icon: &'static str, text: impl Into<String>) {
    let text = text.into();
    // Problems also come up as a toast: the status bar is easy to miss.
    if matches!(tone, Tone::Warning | Tone::Error) {
        let action = (tone == Tone::Error).then_some(crate::ui::toasts::ToastAction::Console);
        crate::ui::toasts::push(world, tone, icon, text.clone(), action);
    }
    let at = now(world);
    if let Some(mut f) = world.get_resource_mut::<Feedback>() {
        f.report = Some(Report {
            icon,
            text,
            tone,
            at,
        });
        f.serial += 1;
    }
}

/// How long a report stays before fading (errors stay twice as long).
pub fn hold(tone: Tone) -> f64 {
    crate::design::motion::REPORT_HOLD * if tone == Tone::Error { 2.0 } else { 1.0 }
}

/// The current report and its age in seconds, while it is still showing.
pub fn current(world: &World) -> Option<(Report, f64)> {
    let r = world.get_resource::<Feedback>()?.report.clone()?;
    let age = now(world) - r.at;
    (age < hold(r.tone) + crate::design::motion::REPORT_FADE).then_some((r, age))
}

/// "3 objects" / "Cube".
pub fn objects_phrase(world: &World, ids: &[becy_runtime::EditorId]) -> String {
    if ids.len() == 1
        && let Ok(e) = crate::history::entity_of(world, ids[0])
        && let Some(n) = world.get::<Name>(e)
    {
        return n.as_str().to_string();
    }
    format!("{} objects", ids.len())
}
