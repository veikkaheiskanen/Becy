//! Frame pacing: render only the frames someone needs.
//!
//! Bevy's default renders continuously while focused and at 60 Hz while in
//! the background, so an idle editor left open behind other windows kept a
//! core busy. Becy now:
//!
//! * **focused**: renders continuously while you work (any input in the last
//!   1.5 s, a held key or button, a particle / animation / audio preview, or
//!   anything live below). Idle, it drops to 20 frames a second instead of
//!   stopping, so whatever animates on its own (shaders that use time, the
//!   camera preview) keeps moving, only less smoothly. Editor animations
//!   (hovers, presses, slides) ask egui for frames and are always smooth;
//!   any input wakes it at once;
//! * **in the background**: wakes ~4 times a second (and on any window event
//!   or repaint request), *unless* something is live: a Play / Simulate
//!   session, attached runtimes, a build, cargo, asset imports, or an MCP
//!   client that was active in the last few seconds. Then it keeps full rate,
//!   so a game you watch while typing elsewhere stays smooth and AI clients
//!   driving the editor from another window aren't slowed down.
//!
//! Preferences ▸ Interface: "Lower the frame rate when idle" (focused) and
//! "Save power in the background" turn each part off.

use bevy::prelude::*;
use bevy::winit::{UpdateMode, WinitSettings};
use std::sync::atomic::Ordering;
use std::time::Duration;

/// How often an idle editor in the background wakes up.
pub const BACKGROUND_TICK: Duration = Duration::from_millis(250);
/// The frame interval of a focused editor that has been idle a while.
pub const FOCUSED_IDLE_TICK: Duration = Duration::from_millis(50);
/// The focused, idle update mode.
pub fn idle_focused_mode() -> UpdateMode {
    UpdateMode::Reactive {
        wait: FOCUSED_IDLE_TICK,
        react_to_device_events: false,
        react_to_user_events: true,
        react_to_window_events: true,
    }
}
/// No input for this long (seconds) counts as idle.
pub const IDLE_AFTER: f64 = 1.5;

/// When the user last touched the keyboard, mouse or trackpad.
#[derive(Resource, Default)]
pub struct Activity {
    pub last_input: f64,
}

/// Input this frame, or a key / button still held (flying with WASD, a
/// drag): those produce no new events, but the view is still moving.
fn input_now(world: &World) -> bool {
    use bevy::input::keyboard::KeyboardInput;
    use bevy::input::mouse::{MouseButtonInput, MouseMotion, MouseWheel};
    use bevy::window::CursorMoved;
    let any = |n: Option<usize>| n.unwrap_or(0) > 0;
    world
        .get_resource::<ButtonInput<KeyCode>>()
        .is_some_and(|k| k.get_pressed().next().is_some())
        || world
            .get_resource::<ButtonInput<MouseButton>>()
            .is_some_and(|m| m.get_pressed().next().is_some())
        || any(world
            .get_resource::<Messages<CursorMoved>>()
            .map(|m| m.len()))
        || any(world
            .get_resource::<Messages<MouseMotion>>()
            .map(|m| m.len()))
        || any(world
            .get_resource::<Messages<MouseWheel>>()
            .map(|m| m.len()))
        || any(world
            .get_resource::<Messages<MouseButtonInput>>()
            .map(|m| m.len()))
        || any(world
            .get_resource::<Messages<KeyboardInput>>()
            .map(|m| m.len()))
}

/// A preview that animates on its own is running in the scene view.
pub fn previews_running(world: &mut World) -> bool {
    world
        .get_resource::<crate::animation::AnimationEditor>()
        .is_some_and(|a| a.playing)
        || world
            .get_resource::<crate::audio_edit::AudioPreview>()
            .is_some_and(|a| a.source.is_some())
        || world
            .query_filtered::<(), With<becy_runtime::vfx::PreviewParticles>>()
            .iter(world)
            .next()
            .is_some()
}
/// An MCP client counts as active for this long after its last request.
pub const MCP_GRACE: Duration = Duration::from_secs(3);

/// Something is running that must keep rendering at full rate.
pub fn is_live(world: &World) -> bool {
    !crate::ops::is_editing(world)
        || world
            .get_resource::<crate::runtime_host::RuntimeManager>()
            .is_some_and(|m| !m.is_empty())
        || world
            .get_resource::<crate::packaging::BuildStatus>()
            .is_some_and(|b| b.busy.load(Ordering::Relaxed))
        || world
            .get_resource::<crate::rust::cargo::CargoTasks>()
            .is_some_and(|t| t.running().is_some())
        || world
            .get_resource::<crate::assets::AssetPipeline>()
            .is_some_and(|p| p.is_busy())
        || world
            .get_resource::<crate::mcp::McpState>()
            .is_some_and(|m| m.recently_active(MCP_GRACE))
}

/// The update modes for the current state: (focused, unfocused).
pub fn modes(world: &mut World) -> (UpdateMode, UpdateMode) {
    let now = world
        .get_resource::<Time<Real>>()
        .map(|t| t.elapsed_secs_f64())
        .unwrap_or(0.0);
    if input_now(world) {
        world
            .get_resource_or_insert_with(Activity::default)
            .last_input = now;
    }
    // No input yet: count from launch.
    let recent = world
        .get_resource::<Activity>()
        .map_or(now < IDLE_AFTER, |a| now - a.last_input < IDLE_AFTER);
    let (background_saving, idle_throttle) = world
        .get_resource::<crate::ux::UxPrefs>()
        .map(|p| (p.power_saving, p.idle_throttle))
        .unwrap_or((true, true));
    let live = is_live(world);
    let busy = live || previews_running(world);
    // Idle: woken by window events (cursor, clicks, keys, resize) and repaint
    // requests, not raw device events (the OS streams those even when nothing
    // is happening in this window).
    let focused = if !idle_throttle || busy || recent {
        UpdateMode::Continuous
    } else {
        idle_focused_mode()
    };
    let background = if !background_saving || live {
        UpdateMode::Continuous
    } else {
        UpdateMode::reactive_low_power(BACKGROUND_TICK)
    };
    (focused, background)
}

/// Windows the OS reports as fully covered.
#[derive(Resource, Default)]
pub struct Occluded(pub bevy::ecs::entity::EntityHashSet);

pub fn track_occlusion(
    mut msgs: MessageReader<bevy::window::WindowOccluded>,
    mut occluded: ResMut<Occluded>,
) {
    for m in msgs.read() {
        if m.occluded {
            occluded.0.insert(m.window);
        } else {
            occluded.0.remove(&m.window);
        }
    }
}

/// The shortest frame while no window can be seen (60 Hz).
const COVERED_FRAME: Duration = Duration::from_micros(16_666);

/// The shortest frame allowed right now. Normally presenting to the display
/// sets the pace, but the OS doesn't hold back windows it isn't showing: a
/// covered editor ran as fast as it could, and on Metal ran out of the GPU's
/// few timing buffers, which loses the device. Nobody sees those frames. (The
/// display's own rate is never limited.)
pub fn min_frame(world: &mut World) -> Option<Duration> {
    let windows: Vec<Entity> = world
        .query_filtered::<Entity, With<Window>>()
        .iter(world)
        .collect();
    let covered = !windows.is_empty()
        && world
            .get_resource::<Occluded>()
            .is_some_and(|o| windows.iter().all(|w| o.0.contains(w)));
    if covered {
        return Some(COVERED_FRAME);
    }
    // Not reported as covered: never much faster than the fastest display.
    let vsync = world.query::<&Window>().iter(world).all(|w| {
        matches!(
            w.present_mode,
            bevy::window::PresentMode::Fifo | bevy::window::PresentMode::AutoVsync
        )
    });
    let hz = world
        .query::<&bevy::window::Monitor>()
        .iter(world)
        .filter_map(|m| m.refresh_rate_millihertz)
        .max()? as f64
        / 1000.0;
    (vsync && hz > 1.0).then(|| Duration::from_secs_f64(1.0 / (hz * 1.15)))
}

/// Last: wait out the rest of a frame that came too early.
pub fn limit(world: &mut World) {
    let min = min_frame(world);
    let mut last = world.get_resource_or_insert_with(|| FrameStart(std::time::Instant::now()));
    if let Some(rest) = min.and_then(|m| m.checked_sub(last.0.elapsed())) {
        std::thread::sleep(rest);
    }
    last.0 = std::time::Instant::now();
}

#[derive(Resource)]
struct FrameStart(std::time::Instant);

/// Last: apply the pacing for the next frame (written only when it changes).
pub fn pace(world: &mut World) {
    if tracing::enabled!(tracing::Level::DEBUG) {
        // Once a second: frames rendered and whether the window has focus.
        let t = world.resource::<Time<Real>>().elapsed_secs_f64();
        let frame = world.resource::<bevy::diagnostic::FrameCount>().0;
        let focused = world.query::<&Window>().iter(world).any(|w| w.focused);
        let redraws = world
            .get_resource::<Messages<bevy::window::RequestRedraw>>()
            .map(|m| m.len())
            .unwrap_or(0);
        if world
            .get_resource::<PaceLog>()
            .is_some_and(|l| t - l.t >= 1.0)
        {
            let mut q = world.query::<(Entity, &mut bevy_egui::EguiContext, Option<&Name>)>();
            for (e, mut c, n) in q.iter_mut(world) {
                let ctx = c.get_mut();
                debug!(
                    "egui context {e} {:?}: repaint {} {:?}",
                    n.map(|n| n.as_str()),
                    ctx.has_requested_repaint(),
                    ctx.repaint_causes()
                );
            }
        }
        let why = if world
            .get_resource::<PaceLog>()
            .is_some_and(|l| t - l.t >= 1.0)
        {
            why_awake(world)
        } else {
            String::new()
        };
        let mut last = world.get_resource_or_insert_with(|| PaceLog { t, frame });
        if t - last.t >= 1.0 {
            debug!(
                "frame pacing: {:.0} frames/s, focused {focused}, RequestRedraw queued {redraws}, why awake: {why}",
                (frame - last.frame) as f64 / (t - last.t)
            );
            *last = PaceLog { t, frame };
        }
    }
    let (focused_mode, unfocused_mode) = modes(world);
    if let Some(mut w) = world.get_resource_mut::<WinitSettings>()
        && (w.focused_mode != focused_mode || w.unfocused_mode != unfocused_mode)
    {
        debug!("frame pacing: focused {focused_mode:?}, background {unfocused_mode:?}");
        w.focused_mode = focused_mode;
        w.unfocused_mode = unfocused_mode;
    }
}

#[derive(Resource)]
struct PaceLog {
    t: f64,
    frame: u32,
}

/// Debug aid (`RUST_LOG=becy_editor::power=debug`): once a second, log why
/// egui asked for a repaint, i.e. what is keeping a paced editor awake.
pub fn log_repaint_causes(ctx: &bevy_egui::egui::Context) {
    if !tracing::enabled!(tracing::Level::DEBUG) {
        return;
    }
    let id = bevy_egui::egui::Id::new("power_log_t");
    let now = ctx.input(|i| i.time);
    if ctx
        .data(|d| d.get_temp::<f64>(id))
        .is_some_and(|t| now - t < 1.0)
    {
        return;
    }
    ctx.data_mut(|d| d.insert_temp(id, now));
    debug!(
        "egui repaint requested {}: {:?}",
        ctx.has_requested_repaint(),
        ctx.repaint_causes()
    );
}

/// Which conditions are holding full rate (debug log).
fn why_awake(world: &mut World) -> String {
    let mut v = Vec::new();
    if !crate::ops::is_editing(world) {
        v.push("session");
    }
    if world
        .get_resource::<crate::runtime_host::RuntimeManager>()
        .is_some_and(|m| !m.is_empty())
    {
        v.push("runtimes");
    }
    if world
        .get_resource::<crate::packaging::BuildStatus>()
        .is_some_and(|b| b.busy.load(Ordering::Relaxed))
    {
        v.push("build");
    }
    if world
        .get_resource::<crate::rust::cargo::CargoTasks>()
        .is_some_and(|t| t.running().is_some())
    {
        v.push("cargo");
    }
    if world
        .get_resource::<crate::assets::AssetPipeline>()
        .is_some_and(|p| p.is_busy())
    {
        v.push("imports");
    }
    if world
        .get_resource::<crate::mcp::McpState>()
        .is_some_and(|m| m.recently_active(MCP_GRACE))
    {
        v.push("mcp");
    }
    if previews_running(world) {
        v.push("preview");
    }
    if input_now(world) {
        v.push("input");
    }
    v.join(",")
}
