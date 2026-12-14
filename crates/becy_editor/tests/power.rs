//! Frame pacing (`becy_editor::power`): when the editor renders at full rate.

use becy_editor::power::{self, Activity};
use bevy::prelude::*;
use bevy::winit::UpdateMode;

fn idle_world() -> World {
    let mut w = World::new();
    w.insert_resource(Time::<Real>::default());
    w.insert_resource(becy_editor::ux::UxPrefs::default());
    // Last input long ago.
    w.insert_resource(Activity { last_input: -10.0 });
    w
}

#[test]
fn idle_focused_editor_drops_to_the_idle_rate() {
    let mut w = idle_world();
    let (focused, _) = power::modes(&mut w);
    assert_eq!(focused, power::idle_focused_mode());
}

#[test]
fn an_untouched_editor_counts_as_idle() {
    let mut w = idle_world();
    w.remove_resource::<Activity>();
    // Launched long ago, no input since.
    w.resource_mut::<Time<Real>>()
        .update_with_instant(std::time::Instant::now() + std::time::Duration::from_secs(5));
    w.resource_mut::<Time<Real>>()
        .update_with_instant(std::time::Instant::now() + std::time::Duration::from_secs(10));
    assert_eq!(power::modes(&mut w).0, power::idle_focused_mode());
}

#[test]
fn recent_input_keeps_full_rate() {
    let mut w = idle_world();
    w.insert_resource(Activity { last_input: 0.0 });
    assert_eq!(power::modes(&mut w).0, UpdateMode::Continuous);
}

#[test]
fn a_held_key_keeps_full_rate() {
    let mut w = idle_world();
    let mut keys = ButtonInput::<KeyCode>::default();
    keys.press(KeyCode::KeyW);
    w.insert_resource(keys);
    assert_eq!(power::modes(&mut w).0, UpdateMode::Continuous);
}

#[test]
fn a_particle_preview_keeps_full_rate() {
    let mut w = idle_world();
    w.spawn(becy_runtime::vfx::PreviewParticles);
    assert_eq!(power::modes(&mut w).0, UpdateMode::Continuous);
}

#[test]
fn the_preference_turns_idle_throttling_off() {
    let mut w = idle_world();
    w.resource_mut::<becy_editor::ux::UxPrefs>().idle_throttle = false;
    assert_eq!(power::modes(&mut w).0, UpdateMode::Continuous);
}

#[test]
fn idle_in_the_background_wakes_a_few_times_a_second() {
    let mut w = idle_world();
    assert_eq!(
        power::modes(&mut w).1,
        UpdateMode::reactive_low_power(power::BACKGROUND_TICK)
    );
}

#[test]
fn covered_windows_are_held_to_60_hz_and_visible_ones_to_their_display() {
    let mut w = idle_world();
    assert_eq!(power::min_frame(&mut w), None, "no display known: no limit");
    let a = w.spawn(Window::default()).id();
    let b = w.spawn(Window::default()).id();
    let mut o = power::Occluded::default();
    o.0.insert(a);
    w.insert_resource(o);
    assert_eq!(
        power::min_frame(&mut w),
        None,
        "one window is still visible"
    );
    w.resource_mut::<power::Occluded>().0.insert(b);
    assert!(power::min_frame(&mut w).unwrap().as_millis() >= 16);
}
