//! Milestone V: the interaction kit, toasts, and the grouped palette.

use becy_editor::assets::db::AssetDatabase;
use becy_editor::assets::pipeline::AssetPipeline;
use becy_editor::commands::{
    CommandPopup, PopupMode, SearchItem, SearchKind, grouped, open_popup, popup_ui, results,
};
use becy_editor::design::{Tone, surfaces};
use becy_editor::history::EditorHistory;
use becy_editor::state::*;
use becy_editor::theme::{ThemeKind, ThemeSettings, visuals};
use becy_editor::ui::kit;
use becy_editor::ui::toasts::{self, ToastAction, Toasts};
use becy_editor::{EditorCorePlugin, feedback, icons, multiscene, ops};
use becy_runtime::AssetUuid;
use becy_runtime::prelude::*;
use bevy::prelude::*;
use bevy::state::app::StatesPlugin;
use bevy_egui::egui;
use std::path::PathBuf;

struct Project {
    app: App,
    root: PathBuf,
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl Project {
    fn w(&mut self) -> &mut World {
        self.app.world_mut()
    }
}

fn project() -> Project {
    // SAFETY: tests in this binary only read this variable.
    unsafe { std::env::set_var("BECY_NO_WELCOME", "1") };
    let root = std::env::temp_dir().join(format!("becy_v_{}", AssetUuid::new_v4().short()));
    std::fs::create_dir_all(root.join("assets/scenes")).unwrap();
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin {
            file_path: root.join("assets").display().to_string(),
            ..default()
        },
        TransformPlugin,
        StatesPlugin,
        bevy::world_serialization::WorldSerializationPlugin,
    ))
    .init_asset::<Mesh>()
    .init_asset::<StandardMaterial>()
    .init_asset::<Image>()
    .init_resource::<ButtonInput<KeyCode>>()
    .add_plugins(RuntimePlugin)
    .add_plugins(EditorCorePlugin {
        project_root: root.clone(),
    });
    app.insert_resource(AssetPipeline::new(&root))
        .insert_resource(AssetDatabase::new(root.join("assets")));
    app.finish();
    app.update();
    let w = app.world_mut();
    let main = root.join("assets/scenes/main.scn.ron");
    multiscene::reset_to_single(w, &main);
    w.resource_mut::<EditorDocument>().scene_path = main;
    ops::populate_default_scene_raw(w);
    app.update();
    Project { app, root }
}

/// Run one egui frame (textures are discarded: there's no renderer).
fn frame(ctx: &egui::Context, f: impl FnMut(&mut egui::Ui)) {
    let mut out = ctx.run_ui(egui::RawInput::default(), f);
    out.textures_delta.clear();
}

fn objects(w: &mut World) -> usize {
    w.query_filtered::<(), With<SceneObject>>().iter(w).count()
}

fn select_one(w: &mut World) {
    let id = *w
        .query_filtered::<&EditorId, With<SceneObject>>()
        .iter(w)
        .next()
        .unwrap();
    w.resource_mut::<Selection>().set(id);
}

fn undo_toast(w: &World) -> Option<ToastAction> {
    w.resource::<Toasts>()
        .list
        .iter()
        .find_map(|t| t.action.filter(|a| matches!(a, ToastAction::Undo { .. })))
}

#[test]
fn deleting_offers_an_undo_for_that_step_only() {
    let mut p = project();
    let before = objects(p.w());
    select_one(p.w());
    ops::delete_selected(p.w());
    assert!(objects(p.w()) < before);
    let Some(ToastAction::Undo { revision }) = undo_toast(p.w()) else {
        panic!("no undo offered")
    };
    assert_eq!(
        revision,
        p.w().resource::<EditorHistory>().revision,
        "it names the step just made"
    );
    toasts::tick(p.w(), 0.1, false);
    assert!(
        undo_toast(p.w()).is_some(),
        "stays while the history hasn't moved"
    );
    // Something else happens: the offer must go, not undo the wrong thing.
    select_one(p.w());
    ops::duplicate_selected(p.w());
    assert_ne!(revision, p.w().resource::<EditorHistory>().revision);
    toasts::tick(p.w(), 0.1, false);
    toasts::tick(p.w(), 1.0, false);
    assert!(undo_toast(p.w()).is_none());
}

#[test]
fn undoing_by_shortcut_withdraws_the_offer() {
    let mut p = project();
    select_one(p.w());
    ops::delete_selected(p.w());
    assert!(undo_toast(p.w()).is_some());
    becy_editor::history::undo(p.w());
    toasts::tick(p.w(), 0.1, false);
    toasts::tick(p.w(), 1.0, false);
    assert!(undo_toast(p.w()).is_none());
}

#[test]
fn toasts_expire_wait_while_hovered_count_repeats_and_are_capped() {
    let mut p = project();
    let n = |w: &World| w.resource::<Toasts>().list.len();
    toasts::push(p.w(), Tone::Success, icons::CHECK_CIRCLE, "one", None);
    toasts::push(p.w(), Tone::Success, icons::CHECK_CIRCLE, "one", None);
    assert_eq!(n(p.w()), 1);
    assert_eq!(
        p.w().resource::<Toasts>().list[0].count,
        2,
        "the same message counts up"
    );
    for _ in 0..60 {
        toasts::tick(p.w(), 1.0, true);
    }
    assert_eq!(n(p.w()), 1, "hovering stops the clock");
    for _ in 0..8 {
        toasts::tick(p.w(), 1.0, false);
    }
    assert_eq!(n(p.w()), 0);
    for i in 0..10 {
        toasts::push(p.w(), Tone::Info, icons::INFO, format!("t{i}"), None);
    }
    toasts::tick(p.w(), 1.0, true);
    toasts::tick(p.w(), 1.0, true);
    assert_eq!(n(p.w()), 4, "the oldest make room");
    assert_eq!(p.w().resource::<Toasts>().list.last().unwrap().text, "t9");
}

#[test]
fn only_problems_are_toasted_from_reports() {
    let mut p = project();
    feedback::report(p.w(), Tone::Success, icons::CHECK_CIRCLE, "Saved");
    assert!(
        p.w().resource::<Toasts>().list.is_empty(),
        "routine confirmations stay in the status bar"
    );
    feedback::report(p.w(), Tone::Error, icons::X_CIRCLE, "Save failed");
    assert_eq!(
        p.w().resource::<Toasts>().list[0].action,
        Some(ToastAction::Console)
    );
}

#[test]
fn the_palette_groups_by_kind_and_lists_a_chosen_mode() {
    let item = |kind, label: &str| SearchItem {
        kind,
        label: label.into(),
        detail: String::new(),
        keywords: String::new(),
        enabled: true,
        boost: 0,
        run: std::sync::Arc::new(|_| {}),
    };
    use SearchKind::*;
    let g = grouped(
        vec![
            item(Entity, "a"),
            item(Command, "b"),
            item(Entity, "c"),
            item(Command, "d"),
        ],
        false,
    );
    assert_eq!(
        g.iter().map(|i| i.label.as_str()).collect::<String>(),
        "acbd",
        "grouped, best group first, order kept"
    );
    let many: Vec<_> = (0..20).map(|i| item(Entity, &i.to_string())).collect();
    assert_eq!(grouped(many.clone(), true).len(), 6);
    assert_eq!(grouped(many, false).len(), 20);
    let mut p = project();
    open_popup(p.w(), PopupMode::Commands);
    let idx = p.w().resource::<CommandPopup>().index.clone();
    assert!(
        results(&idx, "> ", 80).len() > 20,
        "> alone lists the commands"
    );
}

#[test]
fn palette_and_kit_draw_with_any_text() {
    let mut p = project();
    let ctx = egui::Context::default();
    open_popup(p.w(), PopupMode::Everything);
    for q in [
        "",
        ">",
        "> und",
        "é",
        "İ",
        "@ ß",
        "#",
        "# x",
        "no such thing",
    ] {
        p.w().resource_mut::<CommandPopup>().query = q.into();
        for _ in 0..2 {
            frame(&ctx, |ui| popup_ui(p.app.world_mut(), &ui.ctx().clone()));
        }
        assert!(p.w().resource::<CommandPopup>().open);
    }
    toasts::push(
        p.w(),
        Tone::Error,
        icons::X_CIRCLE,
        "A very long message ".repeat(20),
        Some(ToastAction::Problems),
    );
    let mut choice = 1;
    for n in [0, 9, 10, 99, 1000, usize::MAX] {
        let (mut open, mut on) = (true, false);
        frame(&ctx, |ui| {
            kit::number(ui, egui::Id::new("n"), n, 12.0, egui::Color32::WHITE);
            kit::segmented(ui, egui::Id::new("s"), &mut choice, &[(0, "A"), (1, "B")]);
            kit::switch_row(ui, "Label", "Why", &mut on);
            kit::drawer(
                &ui.ctx().clone(),
                "t",
                "T",
                &mut open,
                300.0,
                0.0,
                true,
                |ui| {
                    ui.label("x");
                },
            );
            toasts::show(
                p.app.world_mut(),
                &ui.ctx().clone(),
                egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(200.0, 100.0)),
            );
        });
        assert!(open && !on, "drawing changes nothing");
    }
}

/// WCAG contrast of two opaque colours.
fn contrast(a: egui::Color32, b: egui::Color32) -> f32 {
    let lum = |c: egui::Color32| {
        let f = |x: u8| {
            let x = x as f32 / 255.0;
            if x <= 0.04045 {
                x / 12.92
            } else {
                ((x + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * f(c.r()) + 0.7152 * f(c.g()) + 0.0722 * f(c.b())
    };
    let (x, y) = (lum(a).max(lum(b)), lum(a).min(lum(b)));
    (x + 0.05) / (y + 0.05)
}

#[test]
fn text_is_readable_on_every_surface_in_both_themes() {
    for kind in [ThemeKind::Dark, ThemeKind::Light] {
        let s = surfaces(&visuals(&ThemeSettings {
            kind,
            ..Default::default()
        }));
        for (name, bg) in [
            ("chrome", s.chrome),
            ("panel", s.panel),
            ("raised", s.raised),
            ("sunken", s.sunken),
        ] {
            for (what, fg) in [
                ("text", s.text),
                ("strong", s.text_strong),
                ("weak", s.text_weak),
            ] {
                let c = contrast(fg, bg);
                assert!(c >= 4.5, "{kind:?}: {what} on {name} is {c:.2}:1");
            }
        }
        let lum = |c: egui::Color32| c.r() as u32 + c.g() as u32 + c.b() as u32;
        assert!(
            lum(s.chrome) < lum(s.panel),
            "{kind:?}: panels are raised off the chrome"
        );
    }
}

// ---------------------------------------------------------------- input

/// Frames with input: the pointer, keys and the clock are the test's.
struct Hands {
    ctx: egui::Context,
    t: f64,
}

impl Hands {
    fn new() -> Self {
        Self {
            ctx: egui::Context::default(),
            t: 0.0,
        }
    }
    fn step(&mut self, events: Vec<egui::Event>, mut f: impl FnMut(&egui::Context)) {
        self.t += 1.0 / 60.0;
        let input = egui::RawInput {
            events,
            time: Some(self.t),
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            focused: true,
            ..Default::default()
        };
        let mut out = self.ctx.run_ui(input, |ui| f(&ui.ctx().clone()));
        out.textures_delta.clear();
    }
    fn settle(&mut self, mut f: impl FnMut(&egui::Context)) {
        for _ in 0..40 {
            self.step(vec![], &mut f);
        }
    }
    fn button(at: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        }
    }
    fn click(&mut self, at: egui::Pos2, mut f: impl FnMut(&egui::Context)) {
        self.step(vec![egui::Event::PointerMoved(at)], &mut f);
        self.step(vec![], &mut f);
        self.step(vec![Self::button(at, true)], &mut f);
        self.step(vec![Self::button(at, false)], &mut f);
    }
    fn drag(&mut self, from: egui::Pos2, dx: f32, mut f: impl FnMut(&egui::Context)) {
        self.step(vec![egui::Event::PointerMoved(from)], &mut f);
        self.step(vec![], &mut f);
        self.step(vec![Self::button(from, true)], &mut f);
        for i in 1..=10 {
            self.step(
                vec![egui::Event::PointerMoved(
                    from + egui::vec2(dx * i as f32 / 10.0, 0.0),
                )],
                &mut f,
            );
        }
        // Held still before letting go: a drag, not a flick.
        for _ in 0..20 {
            self.step(vec![], &mut f);
        }
        self.step(
            vec![Self::button(from + egui::vec2(dx, 0.0), false)],
            &mut f,
        );
    }
    fn key(&mut self, key: egui::Key, mut f: impl FnMut(&egui::Context)) {
        for pressed in [true, false] {
            self.step(
                vec![egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: Default::default(),
                }],
                &mut f,
            );
        }
    }
}

const VIEW: egui::Rect = egui::Rect {
    min: egui::pos2(0.0, 0.0),
    max: egui::pos2(1200.0, 800.0),
};

#[test]
fn clicking_undo_on_a_toast_restores_the_object() {
    let mut p = project();
    let before = objects(p.w());
    select_one(p.w());
    ops::delete_selected(p.w());
    let mut h = Hands::new();
    h.settle(|c| toasts::show(p.app.world_mut(), c, VIEW));
    // The action sits left of ✕ in the front toast, at the bottom right.
    h.click(
        egui::pos2(VIEW.right() - 12.0 - 62.0, VIEW.bottom() - 12.0 - 24.0),
        |c| toasts::show(p.app.world_mut(), c, VIEW),
    );
    assert_eq!(objects(p.w()), before);
    h.settle(|c| toasts::show(p.app.world_mut(), c, VIEW));
    assert!(
        p.w().resource::<Toasts>().list.is_empty(),
        "and the toast leaves"
    );
}

#[test]
fn toasts_close_and_swipe_away() {
    let mut p = project();
    let y = VIEW.bottom() - 12.0 - 24.0;
    for swipe in [false, true] {
        toasts::push(p.w(), Tone::Error, icons::X_CIRCLE, "x", None);
        let mut h = Hands::new();
        h.settle(|c| toasts::show(p.app.world_mut(), c, VIEW));
        if swipe {
            h.drag(egui::pos2(VIEW.right() - 250.0, y), 20.0, |c| {
                toasts::show(p.app.world_mut(), c, VIEW)
            });
            h.settle(|c| toasts::show(p.app.world_mut(), c, VIEW));
            assert_eq!(
                p.w().resource::<Toasts>().list.len(),
                1,
                "a short pull springs back"
            );
            h.drag(egui::pos2(VIEW.right() - 250.0, y), 120.0, |c| {
                toasts::show(p.app.world_mut(), c, VIEW)
            });
        } else {
            h.click(egui::pos2(VIEW.right() - 12.0 - 18.0, y), |c| {
                toasts::show(p.app.world_mut(), c, VIEW)
            });
        }
        h.settle(|c| toasts::show(p.app.world_mut(), c, VIEW));
        assert!(p.w().resource::<Toasts>().list.is_empty(), "swipe={swipe}");
    }
}

#[test]
fn drawers_close_with_escape_or_a_pull() {
    let mut open = true;
    let mut h = Hands::new();
    fn draw(c: &egui::Context, open: &mut bool) {
        kit::drawer(c, "t", "T", open, 400.0, 0.0, true, |ui| {
            ui.label("x");
        });
    }
    h.settle(|c| draw(c, &mut open));
    h.key(egui::Key::Escape, |c| draw(c, &mut open));
    assert!(!open);
    h.settle(|c| draw(c, &mut open));
    open = true;
    h.settle(|c| draw(c, &mut open));
    let handle = egui::pos2(1200.0 - 8.0 - 400.0 + 6.0, 400.0);
    h.drag(handle, 60.0, |c| draw(c, &mut open));
    assert!(open, "a short pull springs back");
    h.settle(|c| draw(c, &mut open));
    h.drag(handle, 200.0, |c| draw(c, &mut open));
    assert!(!open);
}

#[test]
fn the_palette_runs_what_the_arrows_choose() {
    let mut p = project();
    open_popup(p.w(), PopupMode::Commands);
    p.w().resource_mut::<CommandPopup>().query = "> theme: light".into();
    let mut h = Hands::new();
    h.settle(|c| popup_ui(p.app.world_mut(), c));
    let first = p.w().resource::<CommandPopup>().selected;
    h.key(egui::Key::ArrowUp, |c| popup_ui(p.app.world_mut(), c));
    h.key(egui::Key::ArrowDown, |c| popup_ui(p.app.world_mut(), c));
    assert_eq!(
        p.w().resource::<CommandPopup>().selected,
        first,
        "up from the top wraps, down comes back"
    );
    h.key(egui::Key::Enter, |c| popup_ui(p.app.world_mut(), c));
    assert!(!p.w().resource::<CommandPopup>().open);
    assert_eq!(
        p.w().resource::<becy_editor::ux::UxPrefs>().theme.kind,
        ThemeKind::Light
    );
    // Escape and a click outside close it.
    open_popup(p.w(), PopupMode::Everything);
    h.settle(|c| popup_ui(p.app.world_mut(), c));
    h.key(egui::Key::Escape, |c| popup_ui(p.app.world_mut(), c));
    assert!(!p.w().resource::<CommandPopup>().open);
    open_popup(p.w(), PopupMode::Everything);
    h.settle(|c| popup_ui(p.app.world_mut(), c));
    h.click(egui::pos2(20.0, 780.0), |c| popup_ui(p.app.world_mut(), c));
    assert!(!p.w().resource::<CommandPopup>().open);
}

#[test]
fn a_segment_and_a_setting_change_by_click() {
    let (mut v, mut on) = (0, false);
    let mut h = Hands::new();
    let mut rects = (egui::Rect::NOTHING, egui::Rect::NOTHING);
    let mut draw = |c: &egui::Context| {
        egui::Area::new(egui::Id::new("a"))
            .fixed_pos(egui::pos2(10.0, 10.0))
            .show(c, |ui| {
                ui.set_width(300.0);
                rects.0 = ui
                    .scope(|ui| {
                        kit::segmented(ui, egui::Id::new("s"), &mut v, &[(0, "One"), (1, "Two")])
                    })
                    .response
                    .rect;
                rects.1 = ui
                    .scope(|ui| kit::switch_row(ui, "Label", "Why", &mut on))
                    .response
                    .rect;
            });
    };
    h.settle(&mut draw);
    h.click(egui::pos2(40.0, 60.0), &mut draw);
    h.click(egui::pos2(75.0, 22.0), &mut draw);
    assert!(on, "the row's text flips the switch {rects:?}");
    assert_eq!(v, 1, "{rects:?}");
}

// ---------------------------------------------------------------- windows

use becy_editor::ui::window::{self, Light, MacWindow};

/// Where the window `id` is (its egui area).
fn window_rect(ctx: &egui::Context, id: &str) -> egui::Rect {
    ctx.memory(|m| m.area_rect(egui::Id::new(id))).unwrap()
}

fn bar_of(r: egui::Rect) -> egui::Rect {
    egui::Rect::from_min_size(
        r.min + egui::vec2(1.0, 1.0),
        egui::vec2(r.width() - 2.0, window::BAR),
    )
}

fn draw_window(c: &egui::Context, open: &mut bool) {
    MacWindow::new("mw", "Test")
        .size(400.0, 300.0)
        .show(c, open, |ui| {
            ui.label("content");
        });
}

#[test]
fn the_traffic_lights_close_minimise_and_zoom() {
    let mut open = true;
    let mut h = Hands::new();
    h.settle(|c| draw_window(c, &mut open));
    let first = window_rect(&h.ctx, "mw");
    assert!(
        (first.width() - 400.0).abs() < 2.0 && (first.height() - 300.0).abs() < 2.0,
        "{first:?}"
    );

    // Minimise rolls it up into the bar, and back.
    h.click(Light::Minimise.rect(bar_of(first)).center(), |c| {
        draw_window(c, &mut open)
    });
    h.settle(|c| draw_window(c, &mut open));
    let rolled = window_rect(&h.ctx, "mw");
    assert!(rolled.height() < window::BAR + 8.0, "{rolled:?}");
    h.click(Light::Minimise.rect(bar_of(rolled)).center(), |c| {
        draw_window(c, &mut open)
    });
    h.settle(|c| draw_window(c, &mut open));
    assert!((window_rect(&h.ctx, "mw").height() - 300.0).abs() < 2.0);

    // Zoom fills the workspace; again restores size and place.
    let before = window_rect(&h.ctx, "mw");
    h.click(Light::Zoom.rect(bar_of(before)).center(), |c| {
        draw_window(c, &mut open)
    });
    h.settle(|c| draw_window(c, &mut open));
    let zoomed = window_rect(&h.ctx, "mw");
    assert!(
        (zoomed.size() - window::workspace(&h.ctx).size()).length() < 4.0,
        "{zoomed:?}"
    );
    h.click(Light::Zoom.rect(bar_of(zoomed)).center(), |c| {
        draw_window(c, &mut open)
    });
    h.settle(|c| draw_window(c, &mut open));
    let back = window_rect(&h.ctx, "mw");
    assert!(
        (back.min - before.min).length() < 2.0 && (back.size() - before.size()).length() < 4.0,
        "{before:?} -> {back:?}"
    );

    h.click(Light::Close.rect(bar_of(back)).center(), |c| {
        draw_window(c, &mut open)
    });
    assert!(!open);
}

#[test]
fn windows_move_by_their_bar_only_and_close_with_the_shortcut() {
    let mut open = true;
    let mut h = Hands::new();
    h.settle(|c| draw_window(c, &mut open));
    let r = window_rect(&h.ctx, "mw");
    h.drag(r.center() + egui::vec2(0.0, 60.0), 50.0, |c| {
        draw_window(c, &mut open)
    });
    assert_eq!(
        window_rect(&h.ctx, "mw").min,
        r.min,
        "the content doesn't drag the window"
    );
    h.drag(bar_of(r).center(), 50.0, |c| draw_window(c, &mut open));
    h.settle(|c| draw_window(c, &mut open));
    let moved = window_rect(&h.ctx, "mw");
    assert!(
        (moved.left() - r.left() - 50.0).abs() < 6.0,
        "{r:?} -> {moved:?}"
    );
    let m = egui::Modifiers::COMMAND;
    h.step(
        vec![
            egui::Event::ModifiersChanged(m),
            egui::Event::Key {
                key: egui::Key::W,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: m,
            },
        ],
        |c| draw_window(c, &mut open),
    );
    assert!(!open);
}

#[test]
fn the_shortcut_closes_only_the_front_window() {
    let (mut a, mut b) = (true, true);
    let mut h = Hands::new();
    let draw = |c: &egui::Context, a: &mut bool, b: &mut bool| {
        MacWindow::new("wa", "A")
            .size(300.0, 200.0)
            .show(c, a, |ui| drop(ui.label("a")));
        MacWindow::new("wb", "B")
            .size(300.0, 200.0)
            .show(c, b, |ui| drop(ui.label("b")));
    };
    h.settle(|c| draw(c, &mut a, &mut b));
    let m = egui::Modifiers::COMMAND;
    h.step(
        vec![egui::Event::Key {
            key: egui::Key::W,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: m,
        }],
        |c| draw(c, &mut a, &mut b),
    );
    assert_eq!([a, b].iter().filter(|x| **x).count(), 1, "one of the two");
}

#[test]
fn dialogs_close_only_when_they_may() {
    for closable in [true, false] {
        let mut gone = false;
        let mut h = Hands::new();
        h.settle(|c| {
            gone |= window::dialog(c, "dlg", "T", 300.0, closable, |ui| drop(ui.label("x")))
        });
        assert!(!gone);
        h.key(egui::Key::Escape, |c| {
            gone |= window::dialog(c, "dlg", "T", 300.0, closable, |ui| drop(ui.label("x")))
        });
        assert_eq!(gone, closable);
    }
}
