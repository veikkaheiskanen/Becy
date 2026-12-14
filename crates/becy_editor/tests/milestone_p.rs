//! Milestone P: command palette, Search Everything, shortcuts, layouts,
//! theming, UI scale.

use becy_editor::EditorCorePlugin;
use becy_editor::commands::{self, CommandPopup, PopupMode, SearchKind, fuzzy_score, results};
use becy_editor::keymap::{EditorAction, KeyBinding, Keymap};
use becy_editor::layout::{self, LayoutState};
use becy_editor::multiscene;
use becy_editor::ops::{Preset, spawn_preset_raw};
use becy_editor::state::*;
use becy_editor::theme::{self, Palette, ThemeKind, ThemeSettings};
use becy_editor::ux::{self, UxPrefs, UxUi};
use becy_runtime::AssetUuid;
use becy_runtime::prelude::*;
use bevy::prelude::*;
use bevy::state::app::StatesPlugin;
use bevy_egui::egui;
use std::path::PathBuf;

struct Project {
    app: App,
    root: PathBuf,
    keep: bool,
}

impl Drop for Project {
    fn drop(&mut self) {
        if !self.keep {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
}

impl Project {
    fn w(&mut self) -> &mut World {
        self.app.world_mut()
    }
}

fn project_at(root: PathBuf) -> Project {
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
    Project {
        app,
        root,
        keep: false,
    }
}

fn temp_root() -> PathBuf {
    std::env::temp_dir().join(format!("becy_p_{}", AssetUuid::new_v4().short()))
}

#[test]
fn fuzzy_matching() {
    assert!(fuzzy_score("console", "Open Console").is_some());
    assert!(
        fuzzy_score("tpd", "Toggle Physics Debug").is_some(),
        "initials"
    );
    assert!(fuzzy_score("xyz", "Toggle Physics Debug").is_none());
    assert!(
        fuzzy_score("phys deb", "Toggle Physics Debug").is_some(),
        "every word must match"
    );
    assert!(fuzzy_score("phys zzz", "Toggle Physics Debug").is_none());
    let sub = fuzzy_score("save", "Save Scene").unwrap();
    let scattered = fuzzy_score("save", "Show All Vertex Edges").unwrap_or(i32::MIN);
    assert!(sub > scattered, "substring beats scattered letters");
    assert!(
        fuzzy_score("sav", "Save Scene").unwrap() > fuzzy_score("sav", "Unsaved Values").unwrap(),
        "word start wins"
    );
    assert!(
        fuzzy_score("SAVE", "save scene").is_some(),
        "case-insensitive"
    );
}

#[test]
fn commands_cover_the_editor() {
    let mut p = project_at(temp_root());
    let w = p.w();
    let cube = spawn_preset_raw(w, Preset::Cube, None);
    w.entity_mut(cube).insert(Name::new("Crate"));
    let all = commands::collect(w);
    assert!(
        !all.iter()
            .find(|c| c.id == "toggle:physics_debug")
            .unwrap()
            .enabled,
        "no physics editor loaded: disabled, not a crash"
    );
    w.init_resource::<becy_editor::physics::PhysicsDebugView>();
    let all = commands::collect(w);
    let ids: Vec<&str> = all.iter().map(|c| c.id.as_str()).collect();
    // The spec's examples (Add Component needs a selection, below).
    for id in [
        "action:Save",
        "action:Focus",
        "toggle:physics_debug",
        "project:build",
        "tab:Console",
        "file:new",
        "project:settings",
        "layout:Animation",
        "theme:Light",
        "action:PlayPause",
    ] {
        assert!(ids.contains(&id), "{id}");
    }
    assert!(
        ids.iter().any(|i| i.starts_with("create:")),
        "Create entries"
    );
    let save = all.iter().find(|c| c.id == "action:Save").unwrap();
    assert_eq!(
        save.shortcut.as_deref(),
        Keymap::default().shortcut(EditorAction::Save).as_deref(),
        "shortcuts shown"
    );
    assert!(
        !all.iter().find(|c| c.id == "action:Focus").unwrap().enabled,
        "Focus needs a selection"
    );
    assert!(!ids.iter().any(|i| i.starts_with("add:")));

    // Running commands.
    assert!(
        !commands::run_command(w, "action:Focus"),
        "disabled commands don't run"
    );
    assert!(commands::run_command(w, "tab:Console"));
    assert_eq!(
        w.resource::<PanelVisibility>().bottom_tab,
        BottomTab::Console
    );
    let before = w
        .resource::<becy_editor::physics::PhysicsDebugView>()
        .colliders;
    assert!(commands::run_command(w, "toggle:physics_debug"));
    assert_ne!(
        w.resource::<becy_editor::physics::PhysicsDebugView>()
            .colliders,
        before
    );
    assert_eq!(
        w.resource::<UxPrefs>().recent_commands[..2],
        [
            "toggle:physics_debug".to_string(),
            "tab:Console".to_string()
        ]
    );

    // With a selection: Add Component commands, applied to the selection.
    let id = *w.get::<EditorId>(cube).unwrap();
    w.resource_mut::<Selection>().set(id);
    let all = commands::collect(w);
    assert!(all.iter().any(|c| c.id == "action:Focus" && c.enabled));
    assert!(
        commands::run_command(w, "add:TriggerVolume"),
        "{:?}",
        all.iter()
            .filter(|c| c.id.starts_with("add:"))
            .take(5)
            .collect::<Vec<_>>()
    );
    assert!(w.get::<TriggerVolume>(cube).is_some());
    assert!(
        w.resource::<becy_editor::history::EditorHistory>()
            .can_undo()
    );

    // Create command: one undo step, selected.
    let n = w.query::<&SceneObject>().iter(w).count();
    assert!(commands::run_command(w, "create:Gameplay/Trigger Volume"));
    assert_eq!(w.query::<&SceneObject>().iter(w).count(), n + 1);
}

#[test]
fn search_everything() {
    let mut p = project_at(temp_root());
    let w = p.w();
    let a = spawn_preset_raw(w, Preset::Cube, None);
    w.entity_mut(a)
        .insert((Name::new("Treasure Chest"), TriggerVolume::default()));
    let b = spawn_preset_raw(w, Preset::Sphere, None);
    w.entity_mut(b).insert(Name::new("Boulder"));
    let index = commands::search_index(w);

    let r = results(&index, "treasure", 10);
    assert_eq!(r[0].kind, SearchKind::Entity);
    assert_eq!(r[0].label, "Treasure Chest");
    let r = results(&index, "triggervol", 10);
    let comp = r
        .iter()
        .find(|i| i.kind == SearchKind::Component)
        .expect("components in the scene");
    assert!(comp.detail.contains("on 1 object"), "{}", comp.detail);
    let r = results(&index, "fixed timestep", 10);
    assert_eq!(r[0].kind, SearchKind::Setting, "{r:?}");
    assert!(r[0].label.ends_with("Physics"));
    let r = results(&index, "jump", 10);
    assert!(
        r.iter()
            .any(|i| i.kind == SearchKind::Setting && i.label.ends_with("Input")),
        "input actions are searchable: {r:?}"
    );

    // Prefixes: > commands, + create, @ entities.
    assert!(results(&index, "> boulder", 10).is_empty());
    assert!(
        results(&index, ">console", 10)
            .iter()
            .all(|i| i.kind == SearchKind::Command)
    );
    assert!(
        results(&index, "@b", 10)
            .iter()
            .all(|i| i.kind == SearchKind::Entity)
    );
    let created = results(&index, "+ trigger", 10);
    assert!(
        !created.is_empty() && created.iter().all(|i| i.label.starts_with("Create")),
        "{created:?}"
    );
    assert!(
        results(&index, "+", 50)
            .iter()
            .all(|i| i.label.starts_with("Create"))
    );

    // Acting on results.
    let boulder = results(&index, "boulder", 1).remove(0);
    (boulder.run)(w);
    assert_eq!(
        w.resource::<Selection>().ids(),
        &[*w.get::<EditorId>(b).unwrap()]
    );
    (comp.run)(w);
    assert_eq!(
        w.resource::<Selection>().ids(),
        &[*w.get::<EditorId>(a).unwrap()],
        "component result selects its objects"
    );
    let setting = results(&index, "fixed timestep", 1).remove(0);
    (setting.run)(w);
    let ui = w.resource::<becy_editor::project_settings::ProjectSettingsUi>();
    assert!(ui.open && ui.category == becy_editor::project_settings::Category::Physics);

    // Empty query: recent commands.
    commands::run_command(w, "tab:Profiler");
    let index = commands::search_index(w);
    let r = results(&index, "", 10);
    assert_eq!(r[0].keywords, "tab:Profiler", "recently run first");
}

fn key_event(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

#[test]
fn popup_typing_and_enter_runs_the_top_result() {
    let mut p = project_at(temp_root());
    let w = p.w();
    commands::open_popup(w, PopupMode::Commands);
    assert_eq!(w.resource::<CommandPopup>().query, "> ");
    let ctx = egui::Context::default();
    let frame = |w: &mut World, events: Vec<egui::Event>| {
        let input = egui::RawInput {
            events,
            ..Default::default()
        };
        let c2 = ctx.clone();
        let mut out = ctx.run_ui(input, |_| commands::popup_ui(w, &c2));
        out.textures_delta.clear();
    };
    frame(w, vec![]);
    frame(w, vec![egui::Event::Text("open console".into())]);
    assert_eq!(w.resource::<CommandPopup>().query, "> open console");
    frame(w, vec![key_event(egui::Key::Enter, egui::Modifiers::NONE)]);
    assert!(!w.resource::<CommandPopup>().open, "closed after running");
    assert_eq!(
        w.resource::<PanelVisibility>().bottom_tab,
        BottomTab::Console
    );
    // Escape closes without running.
    commands::open_popup(w, PopupMode::Everything);
    frame(w, vec![]);
    frame(w, vec![key_event(egui::Key::Escape, egui::Modifiers::NONE)]);
    assert!(!w.resource::<CommandPopup>().open);
}

#[test]
fn shortcuts_rebind_conflict_and_persist() {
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
    // Ids round-trip for every action.
    for a in EditorAction::all(&tools) {
        assert_eq!(
            EditorAction::from_id(&a.id(), &tools),
            Some(a),
            "{}",
            a.id()
        );
    }
    let mut km = Keymap::default();
    assert!(
        km.conflicts().is_empty(),
        "defaults have no conflicts: {:?}",
        km.conflicts()
    );
    assert_eq!(
        km.resolve(egui::Key::Space, egui::Modifiers::NONE),
        Some(EditorAction::PlayPause),
        "Space = Play/Pause"
    );
    assert_eq!(
        km.resolve(egui::Key::K, egui::Modifiers::COMMAND),
        Some(EditorAction::SearchEverything)
    );
    // Rebinding to a used key takes it from the other action.
    let w_key = KeyBinding::key(egui::Key::W);
    let taken = km.rebind(EditorAction::Focus, None, w_key);
    assert_eq!(taken, vec![EditorAction::Tool("Move")]);
    assert_eq!(
        km.resolve(egui::Key::W, egui::Modifiers::NONE),
        Some(EditorAction::Focus)
    );
    assert!(km.conflicts().is_empty());
    // Replace a specific binding.
    let f = KeyBinding::key(egui::Key::F);
    km.rebind(EditorAction::Focus, Some(f), KeyBinding::key(egui::Key::J));
    assert!(km.resolve(egui::Key::F, egui::Modifiers::NONE).is_none());
    km.unbind(EditorAction::Focus, w_key);
    assert_eq!(
        km.bindings_of(EditorAction::Focus),
        vec![KeyBinding::key(egui::Key::J)]
    );
    // Hand-made conflict is reported.
    km.bindings
        .push((EditorAction::Save, KeyBinding::key(egui::Key::J)));
    assert_eq!(km.conflicts().len(), 1);
    // Saved form round-trips; unknown entries become warnings.
    let mut saved = km.to_saved();
    let (back, warnings) = Keymap::from_saved(&saved, &tools);
    assert_eq!(back, km);
    assert!(warnings.is_empty());
    saved.push(becy_editor::keymap::SavedBinding {
        action: "Tool:Nope".into(),
        key: "Q".into(),
        command: false,
        shift: false,
        alt: false,
    });
    assert_eq!(Keymap::from_saved(&saved, &tools).1.len(), 1);

    // In the editor: assign through the UI path, persisted to Library/ux_prefs.ron, restored on restart.
    let root = temp_root();
    let mut p = project_at(root.clone());
    p.keep = true;
    let w = p.w();
    ux::assign_shortcut(w, EditorAction::Focus, None, KeyBinding::cmd(egui::Key::L));
    assert!(
        w.resource::<UxUi>()
            .last_message
            .as_ref()
            .unwrap()
            .contains("Focus Selected")
    );
    p.app.update();
    assert!(ux::prefs_path(p.w()).exists());
    drop(p);
    let mut p = project_at(root);
    assert_eq!(
        p.w()
            .resource::<Keymap>()
            .resolve(egui::Key::L, egui::Modifiers::COMMAND),
        Some(EditorAction::Focus),
        "restored after restart"
    );
    // Reset clears the saved keymap.
    p.w().insert_resource(Keymap::default());
    p.app.update();
    assert!(p.w().resource::<UxPrefs>().keymap.is_none());
}

#[test]
fn layouts_apply_save_and_restore() {
    let root = temp_root();
    let mut p = project_at(root.clone());
    p.keep = true;
    let w = p.w();
    let names: Vec<String> = layout::all(w).into_iter().map(|l| l.name).collect();
    for n in layout::PRESET_NAMES {
        assert!(names.contains(&n.to_string()), "{n}");
    }
    let generation0 = w.resource::<LayoutState>().generation;
    assert!(layout::apply_named(w, "Animation"));
    let s = w.resource::<LayoutState>();
    assert_eq!(
        s.generation,
        generation0 + 1,
        "panel ids change so sizes reset"
    );
    assert_eq!((s.current.as_str(), s.bottom), ("Animation", 340.0));
    assert_eq!(
        w.resource::<PanelVisibility>().bottom_tab,
        BottomTab::Animation
    );
    layout::apply_named(w, "Scripting");
    assert!(!w.resource::<PanelVisibility>().hierarchy);
    assert_eq!(
        w.resource::<PanelVisibility>().bottom_tab,
        BottomTab::Problems
    );

    // Custom: the live workspace (sizes as measured, open windows).
    w.resource_mut::<LayoutState>().measured_right = 412.0;
    w.resource_mut::<becy_editor::project_settings::ProjectSettingsUi>()
        .open = true;
    assert!(
        layout::save_current_as(w, "3D").is_err(),
        "built-in names are reserved"
    );
    layout::save_current_as(w, "Mine").unwrap();
    let mine = layout::find(w, "Mine").unwrap();
    assert_eq!(mine.right, 412.0);
    assert!(mine.windows.contains(&"Project Settings".to_string()));
    layout::apply_named(w, "Default");
    w.resource_mut::<becy_editor::project_settings::ProjectSettingsUi>()
        .open = false;
    layout::apply_named(w, "Mine");
    assert!(
        w.resource::<becy_editor::project_settings::ProjectSettingsUi>()
            .open
    );
    p.app.update();
    drop(p);
    // Restart: custom layout and the current one come back.
    let mut p = project_at(root.clone());
    let w = p.w();
    assert_eq!(w.resource::<LayoutState>().current, "Mine");
    assert_eq!(w.resource::<LayoutState>().right, 412.0);
    assert!(
        !w.resource::<PanelVisibility>().hierarchy,
        "Mine was saved from Scripting"
    );
    layout::delete_custom(w, "Mine");
    assert!(layout::find(w, "Mine").is_none());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn themes_and_ui_scale() {
    let dark = ThemeSettings::default();
    let light = ThemeSettings {
        kind: ThemeKind::Light,
        ..Default::default()
    };
    assert!(theme::visuals(&dark).dark_mode && !theme::visuals(&light).dark_mode);
    assert_eq!(theme::palette_for(&light), Palette::LIGHT);
    let mut custom = ThemeSettings {
        kind: ThemeKind::Custom,
        ..Default::default()
    };
    custom.custom.accent = [10, 200, 30];
    custom.custom.panel = [1, 2, 3];
    assert_eq!(
        theme::palette_for(&custom).accent,
        egui::Color32::from_rgb(10, 200, 30)
    );
    assert_eq!(
        theme::visuals(&custom).panel_fill,
        egui::Color32::from_rgb(1, 2, 3)
    );
    assert_ne!(
        theme::play_tint(theme::visuals(&dark)).panel_fill,
        theme::visuals(&dark).panel_fill,
        "Play mode is tinted"
    );

    let mut p = project_at(temp_root());
    let w = p.w();
    let ctx = egui::Context::default();
    let run = |w: &mut World| {
        let c2 = ctx.clone();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            ux::apply_style(w, &c2);
            ux::shortcuts_ui(w, ui);
            ux::preferences_ui(w, ui);
        });
        out.textures_delta.clear();
    };
    run(w);
    assert_eq!(theme::error(), Palette::DARK.error);
    w.resource_mut::<UxPrefs>().theme.kind = ThemeKind::Light;
    w.resource_mut::<UxPrefs>().ui_zoom = 1.25;
    run(w);
    run(w); // egui applies a new zoom at the start of the next pass
    assert_eq!(
        theme::error(),
        Palette::LIGHT.error,
        "status colours follow the theme"
    );
    assert!(!ctx.global_style().visuals.dark_mode);
    assert!((ctx.zoom_factor() - 1.25).abs() < 1e-4);
    // ⌘+/⌘− zoom (egui-side) is adopted as the preference.
    ctx.set_zoom_factor(1.5);
    run(w);
    run(w);
    assert!((w.resource::<UxPrefs>().ui_zoom - 1.5).abs() < 1e-4);
    w.resource_mut::<UxPrefs>().theme.kind = ThemeKind::Dark;
    run(w);
    assert_eq!(theme::error(), Palette::DARK.error);
}

#[test]
fn viewport_is_clamped_to_a_shrinking_window() {
    use becy_editor::viewport::clamp_viewport;
    // The UI rect is a frame old after the window shrinks from 3200x1920 to 2200x1400.
    let rect = ViewportRect {
        min: UVec2::new(480, 92),
        size: UVec2::new(2040, 1382),
        logical_min: Vec2::ZERO,
    };
    let vp = clamp_viewport(rect, Some(UVec2::new(2200, 1400))).unwrap();
    assert!(
        vp.physical_position.x + vp.physical_size.x <= 2200
            && vp.physical_position.y + vp.physical_size.y <= 1400,
        "{vp:?}"
    );
    assert_eq!(
        clamp_viewport(rect, None).unwrap().physical_size,
        rect.size,
        "no window: unchanged"
    );
    let off = ViewportRect {
        min: UVec2::new(3000, 10),
        size: UVec2::new(100, 100),
        logical_min: Vec2::ZERO,
    };
    assert!(
        clamp_viewport(off, Some(UVec2::new(2200, 1400)))
            .is_none_or(|v| v.physical_position.x + v.physical_size.x <= 2200)
    );
    assert!(
        clamp_viewport(
            ViewportRect {
                size: UVec2::ZERO,
                ..rect
            },
            None
        )
        .is_none()
    );
}

#[test]
fn panels_shrink_with_the_window() {
    let mut s = LayoutState::default();
    assert!(
        !s.fit_window(1600.0, 960.0),
        "first frame just records the size"
    );
    let g = s.generation;
    assert!(s.fit_window(880.0, 560.0), "a laptop-sized window");
    assert_eq!(s.generation, g + 1);
    assert!(s.left <= 880.0 * 0.22 + 0.01 && s.right <= 880.0 * 0.28 + 0.01);
    assert!(
        880.0 - s.left - s.right >= 880.0 * 0.45,
        "viewport keeps about half"
    );
    let (l, r) = (s.left, s.right);
    assert!(
        !s.fit_window(1600.0, 960.0),
        "growing keeps the user's sizes"
    );
    assert_eq!((s.left, s.right), (l, r));
}
