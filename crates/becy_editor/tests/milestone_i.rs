//! Milestone I: UI authoring (widgets, anchors, events, scaling, saving).

use becy_editor::EditorCorePlugin;
use becy_editor::create::{self, CreateItem, CreateRegistry};
use becy_editor::multiscene;
use becy_editor::ops;
use becy_editor::state::*;
use becy_editor::ui_edit::{self, Anchor, apply_anchor};
use becy_runtime::AssetUuid;
use becy_runtime::prelude::*;
use becy_runtime::ui::{UiPart, click_button, set_slider_fraction, type_into};
use bevy::input::keyboard::Key;
use bevy::prelude::*;
use bevy::state::app::StatesPlugin;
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
    fn named(&mut self, name: &str) -> Entity {
        self.w()
            .query::<(Entity, &Name)>()
            .iter(self.w())
            .find(|(_, n)| n.as_str() == name)
            .map(|(e, _)| e)
            .unwrap_or_else(|| panic!("no {name}"))
    }
    fn events(&mut self) -> Vec<UiEventKind> {
        let mut out = Vec::new();
        let msgs = self.w().resource::<Messages<UiEvent>>();
        let mut c = msgs.get_cursor();
        for m in c.read(msgs) {
            out.push(m.kind.clone());
        }
        out
    }
}

fn project() -> Project {
    let root = std::env::temp_dir().join(format!("becy_i_{}", AssetUuid::new_v4().short()));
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
    .add_plugins(RuntimePlugin)
    .add_plugins(EditorCorePlugin {
        project_root: root.clone(),
    });
    app.finish();
    app.update();
    let w = app.world_mut();
    let main = root.join("assets/scenes/main.scn.ron");
    multiscene::reset_to_single(w, &main);
    w.resource_mut::<EditorDocument>().scene_path = main;
    app.update();
    Project { app, root }
}

fn create(p: &mut Project, path: &str, parent: Option<Entity>) -> Entity {
    let i = p
        .w()
        .resource::<CreateRegistry>()
        .entries
        .iter()
        .position(|e| e.path == path)
        .unwrap_or_else(|| panic!("no create entry {path}"));
    create::perform(p.w(), CreateItem::Entry(i), parent).unwrap()
}

#[test]
fn hud_example_is_plain_scene_data() {
    let mut p = project();
    let hud = create(&mut p, "UI/HUD (example)", None);
    p.frames(2);
    assert!(p.w().get::<UiCanvas>(hud).is_some());
    for name in ["HealthBar", "Ammo", "Crosshair", "PauseButton"] {
        let e = p.named(name);
        assert_eq!(
            p.w().get::<ChildOf>(e).map(|c| c.parent()),
            Some(hud),
            "{name} under the HUD canvas"
        );
    }
    // Saved: authored UI data only — no layout results, text pipeline state or generated parts.
    let snap = becy_runtime::snapshot_scene(p.w());
    let reg = p.w().resource::<AppTypeRegistry>().clone();
    let text = snap.serialize(&reg.read()).unwrap();
    for must in [
        "bevy_ui::ui_node::Node",
        "BackgroundColor",
        "UiProgressBar",
        "UiText",
        "UiButton",
        "UiCanvas",
        "\"30 / 90\"",
    ] {
        assert!(text.contains(must), "missing {must}");
    }
    for never in [
        "ComputedNode",
        "bevy_text::",
        "bevy_ui::widget::text::Text\"",
        "ImageNode",
        "IsDefaultUiCamera",
        "UiGlobalTransform",
        "\"fill\"",
    ] {
        assert!(
            !text.contains(never),
            "{never} leaked into the scene:\n{text}"
        );
    }
    assert!(!becy_runtime::persistence_filter().is_allowed::<bevy::ui::ComputedNode>());
    assert!(becy_runtime::persistence_filter().is_allowed::<Node>());
}

#[test]
fn widgets_resolve_to_bevy_ui() {
    let mut p = project();
    let t = create(&mut p, "UI/Text", None);
    let bar = create(&mut p, "UI/Progress Bar", None);
    let slider = create(&mut p, "UI/Slider", None);
    let field = create(&mut p, "UI/Text Input", None);
    p.frames(2);
    assert_eq!(
        p.w().get::<Text>(t).map(|t| t.0.clone()).as_deref(),
        Some("New Text")
    );
    p.w().get_mut::<UiText>(t).unwrap().text = "Score: 10".into();
    p.frames(1);
    assert_eq!(
        p.w().get::<Text>(t).map(|t| t.0.clone()).as_deref(),
        Some("Score: 10"),
        "text follows the authoring component"
    );

    let fill = |p: &mut Project, e: Entity| {
        let kids: Vec<Entity> = p.w().get::<Children>(e).unwrap().iter().collect();
        kids.into_iter()
            .find(|c| p.w().get::<UiPart>(*c) == Some(&UiPart::Fill))
            .map(|c| p.w().get::<Node>(c).unwrap().width)
            .unwrap()
    };
    assert_eq!(fill(&mut p, bar), Val::Percent(75.0));
    p.w().get_mut::<UiProgressBar>(bar).unwrap().value = 0.25;
    p.frames(1);
    assert_eq!(
        fill(&mut p, bar),
        Val::Percent(25.0),
        "fill follows the value"
    );
    assert_eq!(fill(&mut p, slider), Val::Percent(50.0));
    assert_eq!(
        p.w().get::<Text>(field).map(|t| t.0.clone()).as_deref(),
        Some("Type here"),
        "placeholder"
    );
    let part = p.w().get::<Children>(bar).unwrap()[0];
    assert!(
        p.w().get::<SceneObject>(part).is_none(),
        "parts are not scene objects"
    );
}

#[test]
fn widget_interaction_sends_events() {
    let mut p = project();
    let button = create(&mut p, "UI/Button", None);
    let slider = create(&mut p, "UI/Slider", None);
    let field = create(&mut p, "UI/Text Input", None);
    p.frames(1);
    p.w().get_mut::<UiButton>(button).unwrap().action = "start".into();
    click_button(p.w(), button);
    p.w().get_mut::<UiSlider>(slider).unwrap().step = 0.25;
    set_slider_fraction(p.w(), slider, 0.8);
    assert_eq!(
        p.w().get::<UiSlider>(slider).unwrap().value,
        0.75,
        "stepped"
    );
    let n_before = p.events().len();
    set_slider_fraction(p.w(), slider, 0.74);
    assert_eq!(
        p.events().len(),
        n_before,
        "no event when the stepped value doesn't change"
    );
    p.w().get_mut::<UiTextInput>(field).unwrap().max_length = 3;
    for k in [
        Key::Character("a".into()),
        Key::Character("b".into()),
        Key::Backspace,
        Key::Character("cd".into()),
        Key::Character("e".into()),
        Key::Enter,
    ] {
        type_into(p.w(), field, &k);
    }
    assert_eq!(
        p.w().get::<UiTextInput>(field).unwrap().text,
        "acd",
        "backspace + max length"
    );
    let ev = p.events();
    assert_eq!(ev.first(), Some(&UiEventKind::Clicked("start".into())));
    assert!(ev.contains(&UiEventKind::ValueChanged(0.75)));
    assert_eq!(ev.last(), Some(&UiEventKind::Submitted("acd".into())));

    p.w().get_mut::<UiButton>(button).unwrap().disabled = true;
    let n = p.events().len();
    click_button(p.w(), button);
    assert_eq!(p.events().len(), n, "disabled buttons don't click");
}

#[test]
fn canvas_scaling() {
    let c = UiCanvas::default(); // 1280×720, scale with screen, match 0.5
    assert!((c.scale_for(Vec2::new(1280.0, 720.0)) - 1.0).abs() < 1e-4);
    assert!((c.scale_for(Vec2::new(2560.0, 1440.0)) - 2.0).abs() < 1e-4);
    assert!(
        (c.scale_for(Vec2::new(1280.0, 1440.0)) - 2f32.sqrt()).abs() < 1e-3,
        "log blend between width and height"
    );
    let w = UiCanvas {
        match_width_or_height: 0.0,
        ..default()
    };
    assert!(
        (w.scale_for(Vec2::new(640.0, 2000.0)) - 0.5).abs() < 1e-4,
        "match width"
    );
    let fixed = UiCanvas {
        scale_mode: UiScaleMode::ConstantPixelSize,
        scale: 1.5,
        ..default()
    };
    assert_eq!(fixed.scale_for(Vec2::new(4000.0, 100.0)), 1.5);
}

#[test]
fn anchor_presets() {
    let base = Node {
        position_type: PositionType::Absolute,
        left: Val::Px(40.0),
        top: Val::Px(30.0),
        width: Val::Px(100.0),
        height: Val::Px(20.0),
        ..default()
    };
    let mut n = base.clone();
    apply_anchor(&mut n, Anchor::End, Anchor::End);
    assert_eq!(
        (n.left, n.right, n.top, n.bottom),
        (Val::Auto, Val::Px(40.0), Val::Auto, Val::Px(30.0)),
        "bottom-right keeps the offsets"
    );
    apply_anchor(&mut n, Anchor::Center, Anchor::Start);
    assert_eq!(
        (n.left, n.margin.left, n.top),
        (Val::Percent(50.0), Val::Px(-50.0), Val::Px(30.0)),
        "centred by half its width"
    );
    let mut s = base.clone();
    apply_anchor(&mut s, Anchor::Stretch, Anchor::Stretch);
    assert_eq!(
        (s.left, s.right, s.width, s.height),
        (Val::Px(0.0), Val::Px(0.0), Val::Auto, Val::Auto)
    );
    let mut r = Node::default();
    apply_anchor(&mut r, Anchor::Start, Anchor::Start);
    assert_eq!(r.position_type, PositionType::Absolute);
}

#[test]
fn new_elements_nest_under_ui_and_survive_save_load() {
    let mut p = project();
    let button = create(&mut p, "UI/Button", None);
    let canvas = p.w().get::<ChildOf>(button).map(|c| c.parent()).unwrap();
    assert!(
        p.w().get::<UiCanvas>(canvas).is_some(),
        "a canvas was created for the first element"
    );
    let panel = create(&mut p, "UI/Panel", None);
    assert_eq!(
        p.w().get::<ChildOf>(panel).map(|c| c.parent()),
        Some(canvas),
        "reuses the canvas"
    );
    let label = create(&mut p, "UI/Text", Some(panel));
    assert_eq!(
        p.w().get::<ChildOf>(label).map(|c| c.parent()),
        Some(panel),
        "nests under a selected UI element"
    );
    assert_eq!(
        p.w().get::<Node>(label).unwrap().position_type,
        PositionType::Relative,
        "in a panel: layout flow"
    );
    p.w().get_mut::<UiText>(label).unwrap().text = "Saved!".into();
    p.w()
        .entity_mut(panel)
        .insert(BackgroundColor(Color::srgb(0.2, 0.4, 0.6)));
    let mut n = p.w().get::<Node>(panel).unwrap().clone();
    apply_anchor(&mut n, Anchor::End, Anchor::Start);
    p.w().entity_mut(panel).insert(n.clone());
    p.frames(2);
    multiscene::save_all(p.w()).unwrap();
    let path = p.w().resource::<EditorDocument>().scene_path.clone();
    ops::open_scene(p.w(), &path);
    p.frames(2);
    let panel = p.named("Panel");
    assert_eq!(p.w().get::<Node>(panel), Some(&n), "layout round-trips");
    assert_eq!(
        p.w().get::<BackgroundColor>(panel).map(|b| b.0),
        Some(Color::srgb(0.2, 0.4, 0.6))
    );
    let label = p.named("Text");
    assert_eq!(
        p.w().get::<Text>(label).map(|t| t.0.clone()).as_deref(),
        Some("Saved!"),
        "text rebuilt after load"
    );
    let button = p.named("Button");
    assert!(
        p.w()
            .get::<becy_runtime::ui::UiWidgetState>(button)
            .is_some(),
        "widget runtime state rebuilt"
    );
}

#[test]
fn ui_inspectors_draw() {
    let mut p = project();
    create(&mut p, "UI/HUD (example)", None);
    let w = p.w();
    let registry = w.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let custom = w
        .resource::<becy_editor::ui::custom::InspectorRegistry>()
        .clone();
    let node_inspector = custom
        .get(std::any::TypeId::of::<Node>())
        .expect("Node has the anchor inspector")
        .clone();
    let ctx = bevy_egui::egui::Context::default();
    let mut values: Vec<Box<dyn PartialReflect>> = vec![
        Box::new(Node::default()),
        Box::new(UiCanvas::default()),
        Box::new(UiText::default()),
        Box::new(UiButton::default()),
        Box::new(UiSlider::default()),
        Box::new(UiProgressBar::default()),
        Box::new(UiTextInput::default()),
        Box::new(UiImage::default()),
    ];
    for _ in 0..2 {
        let mut out = ctx.run_ui(bevy_egui::egui::RawInput::default(), |ui| {
            let cx = becy_editor::ui::reflect_ui::ReflectCx {
                custom: Some(&custom),
                ..becy_editor::ui::reflect_ui::ReflectCx::new(&registry, &[], &[])
            };
            assert!(!node_inspector(
                ui,
                values[0].as_mut(),
                &cx,
                bevy_egui::egui::Id::new("node")
            ));
            for (i, v) in values.iter_mut().enumerate().skip(1) {
                assert!(!becy_editor::ui::reflect_ui::edit_default(
                    ui,
                    v.as_mut(),
                    &cx,
                    bevy_egui::egui::Id::new(("ui", i))
                ));
            }
        });
        out.textures_delta.clear();
    }
}

/// Sibling order (UI layout order, Hierarchy order) survives Play/Stop,
/// delete + undo and save/open, even when it differs from entity-id order.
#[test]
fn sibling_order_survives_snapshots_and_files() {
    let mut p = project();
    let column = create(&mut p, "UI/Column", None);
    let mut kids = Vec::new();
    for name in ["A", "B", "C"] {
        let e = ui_edit::ui_object(p.w(), name, Some(column), Node::default());
        kids.push(e);
    }
    // Move A to the end: order B, C, A (ids still A < B < C).
    p.w().entity_mut(kids[0]).remove::<ChildOf>();
    p.w().entity_mut(kids[0]).insert(ChildOf(column));
    let order = |p: &mut Project| -> Vec<String> {
        let col = p.named("Column");
        let kids: Vec<Entity> = p
            .w()
            .get::<Children>(col)
            .map(|c| c.iter().collect())
            .unwrap_or_default();
        kids.into_iter()
            .filter_map(|k| p.w().get::<Name>(k).map(|n| n.as_str().to_string()))
            .collect()
    };
    assert_eq!(order(&mut p), ["B", "C", "A"]);
    ops::play(p.w());
    p.frames(2);
    ops::stop(p.w());
    p.frames(1);
    assert_eq!(order(&mut p), ["B", "C", "A"], "after Play/Stop");
    let col = p.named("Column");
    let id = *p.w().get::<EditorId>(col).unwrap();
    p.w().resource_mut::<Selection>().set(id);
    ops::delete_selected(p.w());
    becy_editor::history::undo(p.w());
    assert_eq!(order(&mut p), ["B", "C", "A"], "after delete + undo");
    multiscene::save_all(p.w()).unwrap();
    let path = p.w().resource::<EditorDocument>().scene_path.clone();
    ops::open_scene(p.w(), &path);
    assert_eq!(order(&mut p), ["B", "C", "A"], "after save + open");
}
