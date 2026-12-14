//! Milestone T: the premium GUI/UX layer — design tokens, rich tooltips,
//! empty states, the guidance system (anchors, workflows, welcome), the
//! runtime state model, the redesigned chrome and the macOS menu model.

use becy_editor::assets::db::AssetDatabase;
use becy_editor::assets::pipeline::AssetPipeline;
use becy_editor::design::{self, EmptyState, Tip, Tone};
use becy_editor::dock::PanelTab;
use becy_editor::guide::{self, GuidePrefs, GuideState};
use becy_editor::native_menu::{self, MenuNode};
use becy_editor::state::*;
use becy_editor::ui::chrome::{self, RunState};
use becy_editor::{EditorCorePlugin, multiscene, ops};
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
    fn frames(&mut self, n: usize) {
        for _ in 0..n {
            self.app.update();
        }
    }
}

fn project() -> Project {
    // SAFETY: tests in this binary only read this variable.
    unsafe { std::env::set_var("BECY_NO_WELCOME", "1") };
    let root = std::env::temp_dir().join(format!("becy_t_{}", AssetUuid::new_v4().short()));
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

// ================================================================ design system

#[test]
fn tokens_form_ordered_scales() {
    use design::{font, radius, size, space};
    let spaces = [
        space::XXS,
        space::XS,
        space::SM,
        space::MD,
        space::LG,
        space::XL,
        space::XXL,
        space::XXXL,
    ];
    assert!(
        spaces.windows(2).all(|w| w[0] < w[1]),
        "spacing scale increases"
    );
    let fonts = [
        font::CAPTION,
        font::SMALL,
        font::BODY,
        font::EMPHASIS,
        font::TITLE,
        font::HEADING,
        font::DISPLAY,
    ];
    assert!(
        fonts.windows(2).all(|w| w[0] < w[1]),
        "type scale increases"
    );
    assert!(
        radius::SM == radius::CORNER
            && radius::MD == radius::CORNER
            && radius::LG == radius::CORNER,
        "one corner radius for the whole UI"
    );
    assert!(
        size::ROW <= size::BUTTON && size::BUTTON < size::BUTTON_LG,
        "control heights are consistent"
    );
    assert!(radius::LG <= 8, "not over-rounded");
}

#[test]
fn theme_applies_tokens_and_tones_are_distinct() {
    let ctx = egui::Context::default();
    becy_editor::theme::apply(&ctx, &Default::default(), false);
    let style = ctx.global_style();
    assert_eq!(
        style.interaction.tooltip_delay,
        design::motion::TOOLTIP_DELAY,
        "tooltips wait before opening (no spam)"
    );
    assert!(style.interaction.show_tooltips_only_when_still);
    assert_eq!(
        style.spacing.item_spacing,
        egui::vec2(design::space::MD, design::space::XS + 1.0)
    );
    let tones = [
        Tone::Info,
        Tone::Success,
        Tone::Warning,
        Tone::Error,
        Tone::Accent,
    ];
    for (i, a) in tones.iter().enumerate() {
        for b in &tones[i + 1..] {
            assert_ne!(a.color(), b.color(), "{a:?} and {b:?} must differ");
            assert_ne!(
                a.icon(),
                b.icon(),
                "{a:?} and {b:?} must differ by icon too, not only colour"
            );
        }
    }
    // Surfaces keep a visible hierarchy: chrome < panel < raised (dark).
    let s = design::surfaces(&style.visuals);
    let lum = |c: egui::Color32| c.r() as u32 + c.g() as u32 + c.b() as u32;
    assert!(lum(s.chrome) < lum(s.panel) && lum(s.panel) < lum(s.raised));
}

#[test]
fn tips_carry_name_description_shortcut_and_context() {
    let t = Tip::new("Move Tool")
        .desc("Translate selected entities along world or local axes.")
        .shortcut("W")
        .context("Grid: 0.5 m");
    let p = t.plain();
    assert!(p.starts_with("Move Tool"));
    assert!(p.contains("Translate selected"));
    assert!(p.contains("Shortcut: W"));
    assert!(p.contains("Grid: 0.5 m"));
    assert!(
        Tip::new("x").shortcut("").shortcut.is_none(),
        "empty shortcuts are dropped"
    );
    assert!(
        Tip::new("Stop")
            .disabled("Nothing is running.")
            .plain()
            .contains("Unavailable: Nothing is running.")
    );
}

#[test]
fn empty_state_renders_and_reports_actions() {
    let ctx = egui::Context::default();
    let es = EmptyState::new("🎬", "Scene is Empty", "Create your first entity.")
        .primary("＋ Create Entity")
        .secondary("Guided setup");
    let mut got = None;
    frame(&ctx, |ui| got = es.show(ui));
    assert_eq!(got, None, "no click, no action");
}

// ================================================================ empty states

#[test]
fn panels_have_empty_states_only_when_empty() {
    let mut p = project();
    assert!(
        becy_editor::ui::empty::empty_state_for(p.w(), PanelTab::Hierarchy).is_none(),
        "the default scene has objects"
    );
    becy_runtime::clear_scene(p.w());
    p.frames(1);
    let es = becy_editor::ui::empty::empty_state_for(p.w(), PanelTab::Hierarchy)
        .expect("an empty scene explains itself");
    assert_eq!(es.title, "Scene is Empty");
    assert!(es.primary.is_some(), "with a next step");
    // Headless: panels whose systems aren't loaded draw normally.
    assert!(
        becy_editor::ui::empty::empty_state_for(p.w(), PanelTab::Bottom(BottomTab::Profiler))
            .is_none()
    );
}

// ================================================================ runtime state

#[test]
fn run_state_follows_the_session() {
    let mut p = project();
    assert_eq!(chrome::run_state(p.w()), RunState::Editing);
    ops::play(p.w());
    p.frames(3);
    assert_eq!(chrome::run_state(p.w()), RunState::Playing);
    ops::pause(p.w());
    p.frames(2);
    assert_eq!(chrome::run_state(p.w()), RunState::Paused);
    ops::stop(p.w());
    p.frames(2);
    assert_eq!(chrome::run_state(p.w()), RunState::Editing);
    ops::simulate(p.w());
    p.frames(3);
    assert_eq!(chrome::run_state(p.w()), RunState::Simulating);
    ops::stop(p.w());
    p.frames(2);
    // Every state is described by an icon and a word, not only a colour.
    for s in [
        RunState::Editing,
        RunState::Playing,
        RunState::Paused,
        RunState::Simulating,
        RunState::SimulationPaused,
        RunState::Compiling,
        RunState::Building,
        RunState::Debugging,
    ] {
        assert!(!s.icon().is_empty() && !s.label().is_empty() && !s.description().is_empty());
    }
}

// ================================================================ guidance

#[test]
fn scene_workflow_advances_as_the_user_works() {
    let mut p = project();
    assert!(guide::start(p.w(), "scene"));
    guide::update(p.w());
    assert_eq!(
        p.w().resource::<GuideState>().active.as_ref().unwrap().step,
        0,
        "Create Scene waits for a new scene"
    );
    becy_editor::scene_ops::request(p.w(), becy_editor::scene_ops::SceneAction::New);
    p.frames(1);
    guide::update(p.w());
    let a = p.w().resource::<GuideState>().active.clone().unwrap();
    assert_eq!(a.step, 1, "→ Add Entity");
    assert!(a.done[0]);
    // Add Entity needs a *new* object (the new scene already has some).
    guide::update(p.w());
    assert_eq!(
        p.w().resource::<GuideState>().active.as_ref().unwrap().step,
        1
    );
    ops::spawn_preset(p.w(), ops::Preset::Cube, None);
    guide::update(p.w());
    // Camera and light already exist in a new scene: those steps complete at once.
    assert_eq!(
        p.w().resource::<GuideState>().active.as_ref().unwrap().step,
        4,
        "→ Save Scene"
    );
    ops::save_scene(p.w());
    guide::update(p.w());
    assert_eq!(
        p.w().resource::<GuideState>().active.as_ref().unwrap().step,
        5,
        "→ Press Play"
    );
    ops::play(p.w());
    p.frames(3);
    guide::update(p.w());
    assert!(p.w().resource::<GuideState>().active.is_none(), "finished");
    assert!(
        p.w()
            .resource::<becy_editor::ux::UxPrefs>()
            .guide
            .is_completed("scene"),
        "completion is remembered"
    );
    assert!(p.w().resource::<GuideState>().celebrate.is_some());
    ops::stop(p.w());
}

#[test]
fn workflow_actions_run_and_skip_exit_work() {
    let mut p = project();
    for wf in guide::workflows() {
        assert!(!wf.steps.is_empty());
        for (i, st) in wf.steps.iter().enumerate() {
            assert!(
                !st.instruction.is_empty() && !st.anchor.is_empty(),
                "{}/{i} explains itself and points somewhere",
                wf.id
            );
            if let Some((label, f)) = st.action {
                assert!(!label.is_empty());
                // Give component steps something selected.
                let first = p
                    .w()
                    .query_filtered::<&EditorId, With<SceneObject>>()
                    .iter(p.w())
                    .next()
                    .copied()
                    .unwrap();
                p.w().resource_mut::<Selection>().set(first);
                f(p.w());
                p.frames(1);
            }
        }
    }
    // The character workflow's component steps added real components.
    assert!(p.w().query::<&PhysicsCollider>().iter(p.w()).count() > 0);
    assert!(
        p.w()
            .query::<&becy_runtime::ui::UiCanvas>()
            .iter(p.w())
            .count()
            > 0
    );
    ops::stop(p.w());
    p.frames(2);
    assert!(guide::start(p.w(), "ui"));
    guide::skip(p.w());
    assert_eq!(
        p.w().resource::<GuideState>().active.as_ref().unwrap().step,
        1
    );
    guide::exit(p.w());
    assert!(p.w().resource::<GuideState>().active.is_none());
    assert!(!guide::start(p.w(), "no-such-workflow"));
}

#[test]
fn guide_prefs_persist_and_old_prefs_still_load() {
    let prefs = GuidePrefs {
        welcome_dismissed: true,
        completed: vec!["scene".into()],
        dismissed_hints: vec!["hint:a".into()],
        hints_off: false,
    };
    let text = ron::to_string(&prefs).unwrap();
    assert_eq!(ron::from_str::<GuidePrefs>(&text).unwrap(), prefs);
    assert!(!prefs.hint_visible("hint:a") && prefs.hint_visible("hint:b"));
    // A ux_prefs.ron from before this milestone has none of the new fields.
    let old: becy_editor::ux::UxPrefs = ron::from_str("(ui_zoom: 1.25)").unwrap();
    assert_eq!(old.ui_zoom, 1.25);
    assert!(
        !old.guide.welcome_dismissed && old.tool_labels && old.native_menu && old.unified_titlebar
    );
}

#[test]
fn anchors_are_found_this_frame_and_expire() {
    let ctx = egui::Context::default();
    let r = egui::Rect::from_min_size(egui::pos2(10.0, 10.0), egui::vec2(40.0, 20.0));
    frame(&ctx, |ui| guide::anchor(ui.ctx(), "test.anchor", r));
    frame(&ctx, |ui| {
        assert_eq!(guide::anchor_rect(ui.ctx(), "test.anchor"), Some(r))
    });
    for _ in 0..4 {
        frame(&ctx, |_| {});
    }
    frame(&ctx, |ui| {
        assert_eq!(
            guide::anchor_rect(ui.ctx(), "test.anchor"),
            None,
            "a hidden widget's anchor goes stale"
        )
    });
}

#[test]
fn guidance_overlay_and_welcome_draw_without_blocking() {
    let mut p = project();
    let ctx = egui::Context::default();
    guide::start(p.w(), "character");
    p.w().resource_mut::<GuideState>().welcome_open = true;
    for _ in 0..3 {
        frame(&ctx, |ui| {
            guide::anchor(
                ui.ctx(),
                guide::anchors::CREATE,
                egui::Rect::from_min_size(egui::pos2(100.0, 40.0), egui::vec2(80.0, 24.0)),
            );
            guide::welcome_ui(p.w(), ui.ctx());
            guide::overlay(p.w(), ui.ctx());
        });
    }
    assert!(
        p.w().resource::<GuideState>().active.is_some(),
        "drawing alone doesn't advance or close the guide"
    );
    assert!(p.w().resource::<GuideState>().welcome_open);
}

// ================================================================ native menu

#[test]
fn native_menu_is_built_from_commands() {
    let mut p = project();
    let menus = native_menu::build(p.w());
    let labels: Vec<&str> = menus.iter().map(|m| m.label.as_str()).collect();
    for want in [
        "Becy", "File", "Edit", "Create", "Run", "Tools", "View", "Window", "Help",
    ] {
        assert!(labels.contains(&want), "missing menu {want}: {labels:?}");
    }
    assert_eq!(labels[0], "Becy", "the application menu comes first");
    assert_eq!(*labels.last().unwrap(), "Help", "Help comes last");
    // Every item can be run: it's a command or an app-level id.
    let commands: Vec<String> = becy_editor::commands::collect(p.w())
        .into_iter()
        .map(|c| c.id)
        .collect();
    for id in native_menu::item_ids(&menus) {
        let special = id.starts_with("app:")
            || id.starts_with("palette:")
            || id.starts_with("help:")
            || id.starts_with("guide:");
        assert!(
            special || commands.contains(&id),
            "menu item {id} isn't a command"
        );
    }
    // Create entries are nested by path.
    let create = menus.iter().find(|m| m.label == "Create").unwrap();
    let nested = create.items.iter().any(|n| matches!(n, MenuNode::Sub { label, items } if label == "3D Object" && items.iter().any(|i| matches!(i, MenuNode::Item { label, .. } if label == "Cube"))));
    assert!(nested, "Create › 3D Object › Cube");
    // No dangling separators.
    for m in &menus {
        assert_ne!(m.items.first(), Some(&MenuNode::Separator), "{}", m.label);
        assert_ne!(m.items.last(), Some(&MenuNode::Separator), "{}", m.label);
    }
    // The signature changes with state (Run › Play becomes Stop).
    let before = native_menu::signature(&menus);
    ops::play(p.w());
    p.frames(3);
    assert_ne!(native_menu::signature(&native_menu::build(p.w())), before);
    ops::stop(p.w());
    p.frames(2);
}

#[test]
fn native_menu_items_activate() {
    let mut p = project();
    assert!(native_menu::activate(
        p.w(),
        native_menu::special::QUICK_CREATE
    ));
    assert!(native_menu::activate(p.w(), "guide:ui"));
    assert_eq!(
        p.w().resource::<GuideState>().active.as_ref().unwrap().id,
        "ui"
    );
    assert!(native_menu::activate(p.w(), native_menu::special::WELCOME));
    assert!(p.w().resource::<GuideState>().welcome_open);
    let before = objects(p.w());
    assert!(native_menu::activate(p.w(), "create:3D Object/Cube"));
    assert_eq!(
        objects(p.w()),
        before + 1,
        "Create › 3D Object › Cube creates a cube"
    );
    assert!(!native_menu::activate(p.w(), "nope:unknown"));
    assert!(native_menu::activate(p.w(), native_menu::special::QUIT));
    assert!(
        p.w().resource::<becy_editor::scene_ops::QuitRequested>().0,
        "Quit goes through the unsaved-changes check"
    );
}

// ================================================================ icons

#[test]
fn icons_are_distinct_and_cover_every_kind() {
    use becy_editor::icons;
    let tools = [
        "Select",
        "Move",
        "Rotate",
        "Scale",
        "Universal",
        "Pan",
        "Orbit",
        "Measure",
        "Collider",
    ];
    let glyphs: Vec<&str> = tools.iter().map(|t| icons::tool(t)).collect();
    for (i, a) in glyphs.iter().enumerate() {
        assert!(!glyphs[i + 1..].contains(a), "{} shares its icon", tools[i]);
    }
    assert_eq!(
        icons::tool("Some Plugin Tool"),
        icons::WRENCH,
        "unknown tools get a fallback"
    );
    for k in becy_editor::assets::AssetKind::ALL {
        assert!(!icons::asset(k).0.is_empty());
    }
    assert_eq!(
        icons::component("bevy_transform::components::transform::Transform", None).0,
        icons::ARROWS_OUT_CARDINAL
    );
    assert_eq!(
        icons::component("becy_runtime::GameCamera", None).0,
        icons::VIDEO_CAMERA
    );
    assert_eq!(
        icons::component("becy_runtime::physics::PhysicsCollider", None).0,
        icons::SHAPES
    );
    // The icon font installs into a context and the fill font waits a pass.
    let ctx = egui::Context::default();
    frame(&ctx, |ui| icons::ensure(ui.ctx()));
    frame(&ctx, |ui| {
        ui.label(icons::filled(ui.ctx(), icons::PLAY, 14.0));
        ui.label(icons::PLAY);
    });
}

#[test]
fn dock_tabs_carry_icons_and_problem_badges() {
    let mut p = project();
    let look = becy_editor::dock::tab_look(p.w(), PanelTab::Bottom(BottomTab::Console));
    assert_eq!(look.name, "Console");
    assert!(look.badge.is_none(), "a clear console has no badge");
    p.w().resource::<ConsoleLog>().error("boom");
    let look = becy_editor::dock::tab_look(p.w(), PanelTab::Bottom(BottomTab::Console));
    assert_eq!(
        look.badge.map(|b| b.1),
        Some(Tone::Error),
        "errors show as a red count on the tab"
    );
}

// ================================================================ gizmo feedback

#[test]
fn gizmo_says_what_a_handle_does_and_how_much_changed() {
    use becy_editor::tools::gizmo::{DragDelta, GizmoHandle, Space, delta_readout, handle_hint};
    assert_eq!(
        handle_hint(GizmoHandle::Axis(0), Space::World),
        "Move along X"
    );
    assert_eq!(
        handle_hint(GizmoHandle::Axis(1), Space::Local),
        "Move along Y (local)"
    );
    assert_eq!(
        handle_hint(GizmoHandle::Plane(1), Space::World),
        "Move on the XZ plane"
    );
    assert_eq!(
        handle_hint(GizmoHandle::Ring(2), Space::World),
        "Rotate around Z"
    );
    assert_eq!(
        handle_hint(GizmoHandle::ScaleUniform, Space::World),
        "Scale uniformly"
    );
    assert_eq!(
        delta_readout(
            GizmoHandle::Axis(0),
            DragDelta::Translate(Vec3::new(1.25, 0.0, 0.0)),
            false
        ),
        "Δ 1.250 m"
    );
    assert_eq!(
        delta_readout(
            GizmoHandle::Axis(0),
            DragDelta::Translate(Vec3::new(-0.5, 0.0, 0.0)),
            true
        ),
        "Δ -0.500 m  · snap"
    );
    assert_eq!(
        delta_readout(
            GizmoHandle::Ring(1),
            DragDelta::Rotate(Quat::from_rotation_y(45f32.to_radians())),
            false
        ),
        "45.0°"
    );
    assert_eq!(
        delta_readout(
            GizmoHandle::ScaleAxis(2),
            DragDelta::Scale(Vec3::new(1.0, 1.0, 1.2)),
            false
        ),
        "× 1.200"
    );
}

// ================================================================ selection outline

#[test]
fn outlines_follow_selection_and_hover() {
    use becy_editor::selection_outline::{HoveredObject, OutlineKind, wanted_outlines};
    let mut p = project();
    let cube = ops::spawn_preset(p.w(), ops::Preset::Cube, None);
    let sphere = ops::spawn_preset(p.w(), ops::Preset::Sphere, None);
    p.frames(2);
    p.w().resource_mut::<Selection>().clear(); // creating selects the new object
    assert!(
        wanted_outlines(p.w()).is_empty(),
        "nothing selected, nothing hovered"
    );
    let (cid, sid) = (
        *p.w().get::<EditorId>(cube).unwrap(),
        *p.w().get::<EditorId>(sphere).unwrap(),
    );
    p.w().resource_mut::<Selection>().set_many(vec![sid, cid]);
    let want = wanted_outlines(p.w());
    let primary = becy_editor::state::primary_entity(p.w()).unwrap();
    let other = if primary == cube { sphere } else { cube };
    assert_eq!(
        want.get(&primary),
        Some(&OutlineKind::Active),
        "the active object is outlined in the accent colour"
    );
    assert_eq!(want.get(&other), Some(&OutlineKind::Selected));
    // Hover adds a pre-highlight but never downgrades a selected object.
    p.w().insert_resource(HoveredObject(Some(other)));
    assert_eq!(
        wanted_outlines(p.w()).get(&other),
        Some(&OutlineKind::Selected)
    );
    p.w().resource_mut::<Selection>().clear();
    assert_eq!(
        wanted_outlines(p.w()).get(&other),
        Some(&OutlineKind::Hover)
    );
    assert_eq!(wanted_outlines(p.w()).len(), 1);
}

// ================================================================ property editors

#[test]
fn units_come_from_docs_then_names() {
    use becy_editor::design::unit_for;
    assert_eq!(
        unit_for("outer_angle", Some("Half-angle of the cone (radians).")),
        Some("rad")
    );
    assert_eq!(
        unit_for(
            "field_of_view",
            Some("Field of view (degrees, 360 = all around).")
        ),
        Some("°")
    );
    assert_eq!(
        unit_for("intensity", Some("Luminous power in lumens.")),
        Some("lm")
    );
    assert_eq!(
        unit_for(
            "fade",
            Some("Distance in metres the sound fades over 2 seconds")
        ),
        Some("m"),
        "the first unit mentioned wins"
    );
    assert_eq!(
        unit_for("rate", Some("Particles emitted per second.")),
        Some("/s"),
        "a rate is per second, not seconds"
    );
    assert_eq!(unit_for("detection_radius", None), Some("m"));
    assert_eq!(unit_for("chase_speed", None), Some("m/s"));
    assert_eq!(unit_for("turn_speed", None), Some("°/s"));
    assert_eq!(unit_for("attack_cooldown", None), Some("s"));
    assert_eq!(unit_for("forget_after", None), Some("s"));
    assert_eq!(
        unit_for("pitch", Some("Playback speed multiplier.")),
        None,
        "unknown fields get no unit rather than a wrong one"
    );
    assert_eq!(unit_for("gravity_scale", None), None);
}

#[test]
fn property_editors_draw_defaults_units_and_keyframes() {
    use becy_editor::ui::reflect_ui::{ReflectCx, default_value, edit};
    use bevy::reflect::PartialReflect;
    let mut p = project();
    let registry = p.w().resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let ctx = egui::Context::default();
    let cx = ReflectCx::new(&registry, &[], &[]);
    // A moved Transform: differs from its default (reset path is drawn).
    *cx.defaults.borrow_mut() = default_value(&registry, std::any::TypeId::of::<Transform>());
    let mut t = Transform::from_xyz(1.0, 2.0, 3.0);
    let mut changed = false;
    frame(&ctx, |ui| {
        changed |= edit(ui, t.as_partial_reflect_mut(), &cx, egui::Id::new("t"))
    });
    assert!(!changed, "drawing alone changes nothing");
    // A particle emitter: colour and size keys get gradient / curve previews.
    let mut em = becy_runtime::vfx::ParticleEmitter::default();
    *cx.defaults.borrow_mut() = default_value(
        &registry,
        std::any::TypeId::of::<becy_runtime::vfx::ParticleEmitter>(),
    );
    frame(&ctx, |ui| {
        changed |= edit(ui, em.as_partial_reflect_mut(), &cx, egui::Id::new("em"))
    });
    assert!(!changed);
    // Toggles flip on click (and report it).
    let mut on = false;
    let ctx2 = egui::Context::default();
    let mut rect = egui::Rect::NOTHING;
    frame(&ctx2, |ui| {
        rect = becy_editor::design::toggle(ui, &mut on).rect
    });
    let click = |pressed| egui::Event::PointerButton {
        pos: rect.center(),
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    for ev in [
        vec![egui::Event::PointerMoved(rect.center())],
        vec![click(true)],
        vec![click(false)],
    ] {
        let mut out = ctx2.run_ui(
            egui::RawInput {
                events: ev,
                ..Default::default()
            },
            |ui| {
                becy_editor::design::toggle(ui, &mut on);
            },
        );
        out.textures_delta.clear();
    }
    assert!(on, "a click turns the toggle on");
}
