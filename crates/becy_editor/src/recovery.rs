//! Crash recovery: a copy of unsaved work, and the offer to bring it back.
//!
//! While there are unsaved changes, the open scenes are copied to
//! `Library/recovery/` about once a minute. The copy is taken between edits,
//! never during one, and serialized and written on a background thread, so
//! editing doesn't stutter. Saving, discarding or quitting normally removes it:
//! if it is there when the editor starts, the last session ended abruptly, and
//! Becy offers to restore it. Restored work is unsaved work: the scene file
//! only changes when the user saves.
//!
//! A lock file keeps a second editor on the same project from touching (or
//! offering) the first one's copy.

use crate::multiscene::{self, OpenScenes};
use crate::session::{SavedScene, SessionState};
use crate::state::*;
use becy_runtime::fsio::write_durable;
use becy_runtime::sync::LockExt as _;
use bevy::ecs::change_detection::Tick;
use bevy::prelude::*;
use bevy::world_serialization::DynamicWorld;
use bevy_egui::egui;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

/// Unsaved changes are copied this often.
pub const INTERVAL: Duration = Duration::from_secs(60);
/// No input for this long counts as between edits…
const QUIET: f64 = 1.0;
/// …but continuous editing doesn't postpone a copy by more than this.
const MAX_WAIT: Duration = Duration::from_secs(120);

#[derive(Default)]
struct Writer {
    busy: bool,
    error: Option<String>,
}

#[derive(Resource)]
pub struct Recovery {
    dir: PathBuf,
    /// Held while this editor runs; `None`: another editor owns the folder.
    lock: Option<std::fs::File>,
    /// Found at startup and not answered yet.
    pub offer: Option<Offer>,
    /// When the current unsaved changes began, or were last copied.
    since: Option<Instant>,
    /// The document's change tick at the last copy.
    copied: Option<Tick>,
    serial: u64,
    writer: Arc<Mutex<Writer>>,
    /// A failure is reported once, not every minute.
    reported: bool,
}

/// Unsaved work of a session that ended abruptly.
#[derive(Clone, Debug, PartialEq)]
pub struct Offer {
    pub state: SessionState,
    pub written: Option<SystemTime>,
}

impl Offer {
    fn scene_names(&self) -> String {
        self.state
            .scenes
            .iter()
            .map(|s| {
                s.path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default()
            })
            .collect::<Vec<_>>()
            .join(", ")
    }
    /// The scene was changed on disk after the copy was taken.
    fn outdated(&self) -> bool {
        let newer = |p: &Path| {
            std::fs::metadata(p)
                .and_then(|m| m.modified())
                .ok()
                .zip(self.written)
                .is_some_and(|(m, w)| m > w)
        };
        self.state.scenes.iter().any(|s| newer(&s.path))
    }
}

fn session_path(dir: &Path) -> PathBuf {
    dir.join("session.ron")
}

impl Recovery {
    /// Take the folder and look for work left behind.
    pub fn open(dir: PathBuf) -> Self {
        let lock = std::fs::create_dir_all(&dir)
            .and_then(|_| {
                std::fs::OpenOptions::new()
                    .create(true)
                    .truncate(false)
                    .write(true)
                    .open(dir.join("lock"))
            })
            .ok()
            .filter(|f| f.try_lock().is_ok());
        let offer = lock.as_ref().and_then(|_| read_offer(&dir));
        // Continue after the names already there.
        let serial = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        Self {
            dir,
            lock,
            offer,
            since: None,
            copied: None,
            serial,
            writer: default(),
            reported: false,
        }
    }
    pub fn owns_folder(&self) -> bool {
        self.lock.is_some()
    }
    /// A copy is being written right now.
    pub fn busy(&self) -> bool {
        self.writer.lock_ok().busy
    }
    /// Remove the copy (saved, discarded or quit normally).
    fn clear(&mut self) {
        self.since = None;
        self.copied = None;
        if self.lock.is_some() {
            remove_copies(&self.dir, None);
        }
    }
}

fn read_offer(dir: &Path) -> Option<Offer> {
    let path = session_path(dir);
    let state: SessionState = ron::from_str(&std::fs::read_to_string(&path).ok()?).ok()?;
    let complete = !state.scenes.is_empty() && state.scenes.iter().all(|s| s.autosave.is_file());
    complete.then(|| Offer {
        state,
        written: std::fs::metadata(&path).and_then(|m| m.modified()).ok(),
    })
}

/// Delete recovery copies, except the scenes of copy `keep`. The session file
/// goes first: without it, the scene files mean nothing.
fn remove_copies(dir: &Path, keep: Option<u64>) {
    if keep.is_none() {
        let _ = std::fs::remove_file(session_path(dir));
    }
    let kept = keep.map(|k| format!("scene_{k}_"));
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with("scene_")
            && name.ends_with(".scn.ron")
            && kept.as_ref().is_none_or(|k| !name.starts_with(k))
        {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Take a copy now. The world is read here; everything else happens on a
/// background thread.
pub fn copy_now(world: &mut World) {
    let tick = world.resource_ref::<EditorDocument>().last_changed();
    let (dir, serial, writer) = {
        let mut r = world.resource_mut::<Recovery>();
        if r.lock.is_none() || r.offer.is_some() || r.busy() {
            return;
        }
        r.serial += 1;
        r.since = Some(Instant::now());
        r.copied = Some(tick);
        r.writer.lock_ok().busy = true;
        (r.dir.clone(), r.serial, r.writer.clone())
    };
    let open = world.resource::<OpenScenes>().scenes.clone();
    let mut contents: Vec<(PathBuf, DynamicWorld)> = Vec::new();
    for (i, sc) in open.iter().enumerate() {
        let content = multiscene::scene_extract(world, sc.handle, i == 0);
        contents.push((dir.join(format!("scene_{serial}_{i}.scn.ron")), content));
    }
    let mut state = crate::session::capture(world, Vec::new());
    let active = world.resource::<OpenScenes>().active;
    for (i, sc) in open.iter().enumerate() {
        // The primary scene's path is the document's ("Save As").
        let path = if i == 0 {
            world.resource::<EditorDocument>().scene_path.clone()
        } else {
            sc.path.clone()
        };
        state.scenes.push(SavedScene {
            path,
            autosave: contents[i].0.clone(),
            hidden: sc.hidden,
            locked: sc.locked,
            active: sc.handle == active,
        });
    }
    let registry = world.resource::<AppTypeRegistry>().clone();
    std::thread::spawn(move || {
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            write_copy(&dir, serial, contents, &state, &registry)
        }));
        let mut w = writer.lock_ok();
        w.busy = false;
        w.error = match r {
            Ok(r) => r.err(),
            Err(_) => Some("the scene could not be serialized".into()),
        };
    });
}

fn write_copy(
    dir: &Path,
    serial: u64,
    contents: Vec<(PathBuf, DynamicWorld)>,
    state: &SessionState,
    registry: &AppTypeRegistry,
) -> Result<(), String> {
    for (path, mut content) in contents {
        // The registry is only held per scene: the editor needs it every frame.
        let reg = registry.read();
        becy_runtime::scene_io::strip_unserializable(&mut content, &reg);
        let text = content.serialize(&reg).map_err(|e| e.to_string())?;
        drop(reg);
        write_durable(&path, text).map_err(|e| e.to_string())?;
    }
    let text = ron::ser::to_string_pretty(state, ron::ser::PrettyConfig::default())
        .map_err(|e| e.to_string())?;
    // Switches to the new copy in one step; only then do the old files go.
    write_durable(session_path(dir), text).map_err(|e| e.to_string())?;
    remove_copies(dir, Some(serial));
    Ok(())
}

/// Update: copy unsaved work when due, remove the copy when there is none.
pub fn tick(world: &mut World) {
    let Some(r) = world.get_resource::<Recovery>() else {
        return;
    };
    if r.lock.is_none() || r.offer.is_some() {
        return;
    }
    let (busy, error) = {
        let mut w = r.writer.lock_ok();
        (w.busy, w.error.take())
    };
    if let Some(e) = error
        && !std::mem::replace(&mut world.resource_mut::<Recovery>().reported, true)
    {
        world.resource::<ConsoleLog>().warn(format!(
            "Could not keep a recovery copy of unsaved changes: {e}"
        ));
    }
    if busy {
        return;
    }
    if !world.resource::<EditorDocument>().dirty {
        // (a check first: this runs every frame)
        let r = world.resource::<Recovery>();
        if r.since.is_some() || r.copied.is_some() {
            world.resource_mut::<Recovery>().clear();
        }
        return;
    }
    let tick = world.resource_ref::<EditorDocument>().last_changed();
    let r = world.resource::<Recovery>();
    let Some(since) = r.since else {
        world.resource_mut::<Recovery>().since = Some(Instant::now());
        return;
    };
    if since.elapsed() < INTERVAL || r.copied == Some(tick) {
        return;
    }
    // Only the authored scene: not a running game, not a previewed pose.
    let previewing = world
        .get_resource::<crate::animation::AnimationPreview>()
        .is_some_and(|p| p.root.is_some());
    if !crate::ops::is_editing(world) || crate::runtime_host::primary(world).is_some() || previewing
    {
        return;
    }
    let now = world
        .get_resource::<Time<Real>>()
        .map_or(0.0, |t| t.elapsed_secs_f64());
    let quiet = world
        .get_resource::<crate::power::Activity>()
        .is_none_or(|a| now - a.last_input > QUIET);
    if quiet || since.elapsed() > MAX_WAIT {
        copy_now(world);
    }
}

/// Last: a normal exit leaves nothing to recover.
pub fn on_exit(mut exits: MessageReader<AppExit>, recovery: Option<ResMut<Recovery>>) {
    let normal = exits.read().any(|e| matches!(e, AppExit::Success));
    let Some(mut r) = recovery.filter(|_| normal) else {
        return;
    };
    if r.offer.is_some() {
        return; // Unanswered: ask again next time.
    }
    // A copy being written must not land after the removal.
    let deadline = Instant::now() + Duration::from_secs(5);
    while r.busy() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    r.clear();
}

/// The graphics device failed. Bevy's default is to quit; keep unsaved work
/// first (the main world is intact), then do exactly that.
pub fn on_render_error(
    error: &bevy::render::error_handler::RenderError,
    world: &mut World,
    render_world: &mut World,
) -> bevy::render::error_handler::RenderErrorPolicy {
    emergency_copy(world);
    (bevy::render::error_handler::RenderErrorHandler::default().0)(error, world, render_world)
}

/// Copy unsaved work now and wait until it is on disk.
pub fn emergency_copy(world: &mut World) {
    let wanted = world.contains_resource::<Recovery>()
        && world.resource::<EditorDocument>().dirty
        && crate::ops::is_editing(world)
        && crate::runtime_host::primary(world).is_none();
    if !wanted {
        return; // During Play the copy from before Play stays.
    }
    crate::animation::end_preview(world);
    wait(world);
    copy_now(world);
    wait(world);
}

fn wait(world: &World) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while world.resource::<Recovery>().busy() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Bring the offered work back as unsaved changes.
pub fn restore(world: &mut World) -> Result<(), String> {
    let Some(offer) = world.resource::<Recovery>().offer.clone() else {
        return Err("nothing to recover".into());
    };
    crate::session::apply(world, &offer.state)?;
    world.resource_mut::<EditorDocument>().dirty = true;
    let mut r = world.resource_mut::<Recovery>();
    r.offer = None;
    // The files stay until these changes are copied again or saved.
    r.since = Some(Instant::now());
    Ok(())
}

pub fn discard(world: &mut World) {
    let mut r = world.resource_mut::<Recovery>();
    r.offer = None;
    r.clear();
}

/// "Recover unsaved changes?" Call every frame from the UI pass.
pub fn dialog(world: &mut World, ctx: &egui::Context) {
    let Some(offer) = world
        .get_resource::<Recovery>()
        .and_then(|r| r.offer.clone())
    else {
        return;
    };
    let mut choice = None;
    // It has to be answered: no close light.
    crate::ui::window::dialog(
        ctx,
        "recover_changes",
        "Recover Unsaved Changes",
        420.0,
        false,
        |ui| {
            let age = offer
                .written
                .and_then(|w| w.elapsed().ok())
                .map(|d| format!(" from {}", describe_age(d)))
                .unwrap_or_default();
            ui.label(format!(
                "Becy closed unexpectedly. A copy of your unsaved changes to {}{age} is available.",
                offer.scene_names()
            ));
            ui.weak("Recovering doesn't change the file on disk until you save.");
            if offer.outdated() {
                crate::design::callout(
                    ui,
                    crate::design::Tone::Warning,
                    "The scene file was changed after this copy was taken.",
                    None,
                );
            }
            crate::ui::window::dialog_buttons(ui, |ui| {
                if crate::design::primary_button(ui, "Recover").clicked() {
                    choice = Some(true);
                }
                if crate::design::secondary_button(ui, "Discard")
                    .on_hover_text("Delete the recovered copy. This can't be undone.")
                    .clicked()
                {
                    choice = Some(false);
                }
            });
        },
    );
    match choice {
        Some(true) => match restore(world) {
            Ok(()) => crate::feedback::report(
                world,
                crate::design::Tone::Success,
                crate::icons::CHECK_CIRCLE,
                "Recovered unsaved changes",
            ),
            Err(e) => {
                // Keep the files, stop asking for now: the user can retry by restarting.
                world.resource_mut::<Recovery>().offer = None;
                world.resource_mut::<Recovery>().lock = None;
                world.resource::<ConsoleLog>().error(format!("Could not recover the unsaved changes (the copy is kept in Library/recovery): {e}"));
            }
        },
        Some(false) => discard(world),
        None => {}
    }
}

fn describe_age(d: Duration) -> String {
    match d.as_secs() {
        s if s < 90 => "a minute ago".into(),
        s if s < 90 * 60 => format!("{} minutes ago", s.div_ceil(60)),
        s if s < 36 * 3600 => format!("{} hours ago", (s + 1800) / 3600),
        s => format!("{} days ago", (s + 43_200) / 86_400),
    }
}

/// Startup: take the recovery folder of the project.
pub fn start(world: &mut World) {
    let root = world.resource::<EditorDocument>().project_root.clone();
    let mut r = Recovery::open(crate::assets::pipeline::library_dir(&root).join("recovery"));
    // A reload hands its session over itself.
    if crate::session::restore_requested() {
        r.offer = None;
    }
    world.insert_resource(r);
}
