//! The application chrome: the one-row header, the tool rail, the floating
//! viewport toolbar, the status bar and the viewport's runtime-state
//! treatment.
//!
//! ```text
//! ┌ ●●●  ◆ Becy / game / Main •  save undo redo   [▶ Play | sim ⏸ ⏭ ▾] EDITING   [Search ⌘K] build debug layout ⚙ ┐
//! │rail│ Hierarchy card │ [Global · Pivot · Snap 0.5 m ▾]       viewport           │ Inspector card │
//! └ EDITING · Main.scn · Cube · 42 objects                ⚠ 2  ⛔ 0 · Move: drag an axis… · 60 FPS ┘
//! ```
//!
//! Runtime state is shown four ways, never by colour alone: the transport
//! buttons' state, a labelled pill with an icon (pulsing while live), a
//! coloured rule under the top bar, and a border + caption on the viewport.
//! On macOS the top bar is the window's title bar (see `mac_menu`).

use crate::design::{self, Tip, TipExt, Tone, motion, size, space};
use crate::guide::{self, anchors};
use crate::icons;
use crate::keymap::EditorAction;
use crate::ops;
use crate::state::*;
use becy_runtime::prelude::*;
use becy_runtime::sync::LockExt as _;
use bevy::diagnostic::{DiagnosticsStore, FrameTimeDiagnosticsPlugin};
use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use bevy_egui::egui::{self, Color32, CornerRadius, RichText, Sense, Stroke, StrokeKind, Ui};
use std::sync::atomic::Ordering;

// ================================================================ runtime state

/// What the editor is doing, from the user's point of view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunState {
    Editing,
    Playing,
    Paused,
    Simulating,
    SimulationPaused,
    Compiling,
    Building,
    /// Edit mode, with standalone runtimes attached (Debugger ▸ Runtimes).
    Debugging,
}

impl RunState {
    pub fn label(self) -> &'static str {
        match self {
            RunState::Editing => "EDITING",
            RunState::Playing => "PLAYING",
            RunState::Paused => "PAUSED",
            RunState::Simulating => "SIMULATING",
            RunState::SimulationPaused => "SIM PAUSED",
            RunState::Compiling => "COMPILING",
            RunState::Building => "BUILDING",
            RunState::Debugging => "DEBUGGING",
        }
    }
    pub fn icon(self) -> &'static str {
        match self {
            RunState::Editing => icons::PENCIL_SIMPLE,
            RunState::Playing => icons::PLAY,
            RunState::Paused | RunState::SimulationPaused => icons::PAUSE,
            RunState::Simulating => icons::CUBE_FOCUS,
            RunState::Compiling => icons::CIRCLE_NOTCH,
            RunState::Building => icons::HAMMER,
            RunState::Debugging => icons::BUG,
        }
    }
    pub fn tone(self) -> Tone {
        match self {
            RunState::Editing => Tone::Neutral,
            RunState::Playing | RunState::Simulating => Tone::Live,
            RunState::Paused | RunState::SimulationPaused => Tone::Attention,
            RunState::Compiling | RunState::Building => Tone::Info,
            RunState::Debugging => Tone::Accent,
        }
    }
    /// One sentence: what this state means for the user's edits.
    pub fn description(self) -> &'static str {
        match self {
            RunState::Editing => "Editing the scene. Changes are saved with the scene.",
            RunState::Playing => {
                "The game is running through its camera. Edits made now revert when you press Stop."
            }
            RunState::Paused => {
                "The game is paused. Step advances one frame; edits revert on Stop."
            }
            RunState::Simulating => {
                "Gameplay runs in the scene view with editor tools. Changes revert on Stop."
            }
            RunState::SimulationPaused => {
                "The simulation is paused. Step advances one frame; changes revert on Stop."
            }
            RunState::Compiling => "cargo is compiling your code. You can keep editing.",
            RunState::Building => "A player build is running. You can keep editing.",
            RunState::Debugging => "Standalone runtimes are attached — see Debugger ▸ Runtimes.",
        }
    }
    pub fn is_live(self) -> bool {
        matches!(self, RunState::Playing | RunState::Simulating)
    }
    pub fn is_session(self) -> bool {
        matches!(
            self,
            RunState::Playing
                | RunState::Paused
                | RunState::Simulating
                | RunState::SimulationPaused
        )
    }
}

/// The current state (a session wins over background work).
pub fn run_state(world: &World) -> RunState {
    use becy_runtime::host::RuntimeProfile;
    let transport = crate::runtime_host::transport_state(world);
    let manager = world.resource::<crate::runtime_host::RuntimeManager>();
    let simulate = manager
        .primary_config()
        .is_some_and(|c| c.profile == RuntimeProfile::Simulate);
    match (transport, simulate) {
        (PlayState::Playing, false) => return RunState::Playing,
        (PlayState::Paused, false) => return RunState::Paused,
        (PlayState::Playing, true) => return RunState::Simulating,
        (PlayState::Paused, true) => return RunState::SimulationPaused,
        _ => {}
    }
    if world
        .get_resource::<crate::packaging::BuildStatus>()
        .is_some_and(|b| b.busy.load(Ordering::SeqCst))
    {
        return RunState::Building;
    }
    if world
        .get_resource::<crate::rust::cargo::CargoTasks>()
        .is_some_and(|t| t.running().is_some())
    {
        return RunState::Compiling;
    }
    if !manager.is_empty() {
        return RunState::Debugging;
    }
    RunState::Editing
}

fn shortcut(world: &World, a: EditorAction) -> Option<String> {
    world.resource::<crate::keymap::Keymap>().shortcut(a)
}

// ================================================================ buttons

/// An icon-only button (header utilities, tool rail, transport). Active:
/// solid `tone` fill with dark glyph. Never colour alone: the active state
/// is also a filled shape.
fn icon_btn(
    ui: &mut Ui,
    glyph: &str,
    size: egui::Vec2,
    active: bool,
    enabled: bool,
    tone: Tone,
) -> egui::Response {
    icon_btn_lit(
        ui,
        glyph,
        size,
        if active { 1.0 } else { 0.0 },
        None,
        enabled,
        tone,
    )
}

/// [`icon_btn`] with a partial active state: `on` (0..1) is how much of the
/// solid active fill covers the button. With a `tile` the caller paints that
/// fill (the tool rail slides one tile between its tools) and the glyph is
/// masked by it: dark where the tile covers it, normal elsewhere.
///
/// Feedback: hover fades in, a held press sinks the face by a point, and a
/// click lights the button (an LED that decays over `motion::FLASH`).
fn icon_btn_lit(
    ui: &mut Ui,
    glyph: &str,
    size: egui::Vec2,
    on: f32,
    tile: Option<egui::Rect>,
    enabled: bool,
    tone: Tone,
) -> egui::Response {
    let own_fill = tile.is_none();
    let s = design::surfaces_of(ui);
    let (rect, resp) = ui.allocate_exact_size(
        size,
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    if resp.clicked() {
        motion::trigger(ui.ctx(), resp.id);
    }
    let hovered = resp.hovered() && enabled;
    let ht = motion::hover(ui.ctx(), resp.id, hovered);
    let lit = motion::flash(ui.ctx(), resp.id, motion::FLASH);
    let face = if enabled && resp.is_pointer_button_down_on() {
        rect.shrink(1.0)
    } else {
        rect
    };
    let r = CornerRadius::same(design::radius::MD);
    let p = ui.painter();
    if enabled {
        p.rect_filled(face, r, s.raised.gamma_multiply(ht * (1.0 - on)));
        if own_fill && on > 0.0 {
            p.rect_filled(face, r, tone.color().gamma_multiply(on));
        }
        if lit > 0.0 {
            let light = if on > 0.5 {
                Color32::WHITE.gamma_multiply(0.25 * lit)
            } else {
                tone.color().gamma_multiply(0.35 * lit)
            };
            p.rect_filled(face, r, light);
        }
    }
    let active_fg = if s.dark {
        Color32::from_rgb(24, 18, 10)
    } else {
        Color32::WHITE
    };
    let font = egui::FontId::proportional(16.0);
    let idle_fg = s.text.lerp_to_gamma(s.text_strong, ht);
    let covered = tile.map(|t| face.intersect(t)).filter(|r| r.is_positive());
    match covered {
        Some(inside) if enabled => {
            // Masked by the sliding tile: normal above and below it, dark on it.
            for part in [
                egui::Rect::from_min_max(face.min, egui::pos2(face.max.x, inside.top())),
                egui::Rect::from_min_max(egui::pos2(face.min.x, inside.bottom()), face.max),
            ] {
                if part.is_positive() {
                    p.with_clip_rect(part).text(
                        face.center(),
                        egui::Align2::CENTER_CENTER,
                        glyph,
                        font.clone(),
                        idle_fg,
                    );
                }
            }
            p.with_clip_rect(inside).text(
                face.center(),
                egui::Align2::CENTER_CENTER,
                glyph,
                font,
                active_fg,
            );
        }
        _ => {
            let fg = if enabled {
                idle_fg.lerp_to_gamma(active_fg, if tile.is_some() { 0.0 } else { on })
            } else {
                s.text_weak.gamma_multiply(0.55)
            };
            p.text(face.center(), egui::Align2::CENTER_CENTER, glyph, font, fg);
        }
    }
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// A menu opened from an icon button.
fn icon_menu(ui: &mut Ui, glyph: &str, add: impl FnOnce(&mut Ui)) -> egui::Response {
    let s = design::surfaces_of(ui);
    let btn = egui::Button::new(RichText::new(glyph).size(15.0).color(s.text))
        .frame_when_inactive(false)
        .min_size(egui::vec2(28.0, size::HEADER_BTN));
    let ui = &mut *ui;
    ui.spacing_mut().button_padding = egui::vec2(0.0, 0.0);
    egui::containers::menu::MenuButton::from_button(btn)
        .ui(ui, add)
        .0
}

/// A grouped set of header controls: one rounded well, equal 2 pt gaps,
/// so related buttons read as one unit (document, run, utilities).
fn group<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let s = design::surfaces_of(ui);
    egui::Frame::new()
        .fill(s.panel)
        .stroke(Stroke::new(1.0, s.border))
        .corner_radius(CornerRadius::same(design::radius::LG))
        .inner_margin(egui::Margin::same(2))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            // Every header well is the same height, whatever is in it.
            ui.set_height(size::HEADER_BTN);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), add)
                .inner
        })
        .inner
}

// ================================================================ header

/// The one-row header: identity and document on the left, run controls in
/// the center, search and utilities on the right. On macOS it is also the
/// title bar (drag to move, double-click to zoom).
pub fn top_bar(world: &mut World, ui: &mut Ui) {
    let unified = crate::unified_titlebar(world);
    let bg = unified.then(|| {
        ui.interact(
            ui.max_rect(),
            ui.id().with("titlebar_drag"),
            Sense::click_and_drag(),
        )
    });
    let state = run_state(world);
    ui.horizontal_centered(|ui| {
        ui.spacing_mut().item_spacing.x = space::SM;
        ui.add_space(if unified {
            size::MAC_TRAFFIC_LIGHTS - space::SM
        } else {
            space::SM
        });
        logo(ui).on_hover_text(format!("Becy {}", env!("CARGO_PKG_VERSION")));
        ui.label(
            RichText::new("Becy")
                .strong()
                .size(design::font::EMPHASIS)
                .color(design::surfaces_of(ui).text_strong),
        );
        breadcrumb(world, ui);
        ui.add_space(space::SM);
        group(ui, |ui| document_actions(world, ui));

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = space::SM;
            ui.add_space(space::SM);
            // Fixed size so it lays out left to right inside the right-to-left row.
            let w = 4.0 * 28.0 + 3.0 * 2.0 + 6.0;
            ui.allocate_ui_with_layout(
                egui::vec2(w, size::HEADER_BTN + 6.0),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| group(ui, |ui| utilities(world, ui)),
            );
            search_field(world, ui);
            let mid = ui.available_rect_before_wrap();
            // The pill only when the whole group fits; the status bar always
            // shows the state too. (Widths are last frame's, measured below.)
            let (core_w, pill_w): (f32, f32) = ui.ctx().data(|d| {
                (
                    d.get_temp(egui::Id::new("transport_core_w"))
                        .unwrap_or(250.0),
                    d.get_temp(egui::Id::new("transport_pill_w"))
                        .unwrap_or(110.0),
                )
            });
            let show_pill = mid.width() >= core_w + space::SM + pill_w + space::LG;
            let w = core_w + if show_pill { space::SM + pill_w } else { 0.0 };
            // The run controls are centered in the window on their own (the
            // pill hangs off their right), so a pill that grows while playing,
            // or Play turning into Stop, never moves the button under the
            // pointer. Near the edges the group stays inside the gap.
            let window_mid = ui.ctx().content_rect().center().x;
            let x0 =
                (window_mid - core_w / 2.0).clamp(mid.left(), (mid.right() - w).max(mid.left()));
            let r = egui::Rect::from_min_size(
                egui::pos2(x0, mid.top()),
                egui::vec2(w.min(mid.width()), mid.height()),
            );
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(r)
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
                |ui| {
                    ui.spacing_mut().item_spacing.x = space::SM;
                    transport(world, ui, state, show_pill);
                },
            );
        });
    });
    run_state_rule(ui, state);
    if let Some(bg) = bg {
        if bg.drag_started()
            && let Ok(mut w) = world
                .query_filtered::<&mut Window, With<PrimaryWindow>>()
                .single_mut(world)
        {
            w.start_drag_move();
        }
        if bg.double_clicked() {
            let id = egui::Id::new("becy_window_zoomed");
            let zoomed = !ui.ctx().data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
            ui.ctx().data_mut(|d| d.insert_temp(id, zoomed));
            if let Ok(mut w) = world
                .query_filtered::<&mut Window, With<PrimaryWindow>>()
                .single_mut(world)
            {
                w.set_maximized(zoomed);
            }
        }
    }
}

/// The rule under the top bar while not editing. Play powers it on: it
/// spreads from the transport to both window edges (`motion::POWER_ON`);
/// Stop pulls it back in, faster. Live states pulse gently.
fn run_state_rule(ui: &mut Ui, state: RunState) {
    let ctx = ui.ctx().clone();
    let prev_id = egui::Id::new("run_state_prev");
    let tone_id = egui::Id::new("run_state_rule_tone");
    let prev: Option<RunState> = ctx.data(|d| d.get_temp(prev_id));
    if let Some(p) = prev
        && p.is_session() != state.is_session()
    {
        motion::trigger(
            &ctx,
            egui::Id::new(if state.is_session() {
                "power_on"
            } else {
                "power_off"
            }),
        );
    }
    if prev != Some(state) {
        let tone = if state == RunState::Editing {
            prev.map(|p| p.tone()).unwrap_or(Tone::Neutral)
        } else {
            state.tone()
        };
        ctx.data_mut(|d| {
            d.insert_temp(prev_id, state);
            d.insert_temp(tone_id, tone);
        });
    }
    let r = ui.max_rect();
    let cx: f32 = ctx
        .data(|d| d.get_temp(egui::Id::new("transport_cx")))
        .unwrap_or(r.center().x)
        .clamp(r.left(), r.right());
    let span = (cx - r.left()).max(r.right() - cx);
    let (half, tone, alpha) = if state != RunState::Editing {
        let k = if state.is_live() {
            0.7 + 0.3 * design::pulse(&ctx)
        } else {
            1.0
        };
        (
            span * motion::progress(&ctx, egui::Id::new("power_on"), motion::POWER_ON),
            state.tone(),
            k,
        )
    } else {
        let q = motion::progress(&ctx, egui::Id::new("power_off"), motion::POWER_OFF);
        let tone: Tone = ctx.data(|d| d.get_temp(tone_id)).unwrap_or(Tone::Neutral);
        (span * (1.0 - q), tone, 1.0 - q)
    };
    if half > 0.5 && alpha > 0.01 {
        let x = egui::Rangef::new((cx - half).max(r.left()), (cx + half).min(r.right()));
        ui.painter().hline(
            x,
            r.bottom() - 1.0,
            Stroke::new(2.0, tone.color().gamma_multiply(alpha)),
        );
    }
}

/// `text` cut to `max` characters with an ellipsis (characters, not bytes,
/// so accents, CJK and emoji are never split).
pub fn ellipsize(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    text.chars().take(max.saturating_sub(1)).collect::<String>() + "…"
}

/// Becy's mark: an amber diamond (painted, so it never depends on a font).
fn logo(ui: &mut Ui) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), Sense::hover());
    let c = rect.center();
    let r = 6.5;
    let pts = vec![
        c + egui::vec2(0.0, -r),
        c + egui::vec2(r, 0.0),
        c + egui::vec2(0.0, r),
        c + egui::vec2(-r, 0.0),
    ];
    ui.painter().add(egui::Shape::convex_polygon(
        pts,
        Tone::Accent.color(),
        Stroke::NONE,
    ));
    ui.painter()
        .circle_filled(c, 2.0, design::surfaces_of(ui).chrome);
    resp
}

/// `project / scenes / Main •` — the scene part opens the scene menu.
fn breadcrumb(world: &mut World, ui: &mut Ui) {
    let (project, folder, name, dirty, prefab, full) = {
        let doc = world.resource::<EditorDocument>();
        let project = doc
            .project_root
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let folder = doc
            .scene_path
            .parent()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let name = doc
            .scene_path
            .file_name()
            .map(|n| {
                n.to_string_lossy()
                    .trim_end_matches(".scn.ron")
                    .trim_end_matches(".prefab.ron")
                    .to_string()
            })
            .unwrap_or_else(|| "Untitled".into());
        (
            project,
            folder,
            name,
            doc.dirty,
            doc.return_to.is_some(),
            doc.scene_path.display().to_string(),
        )
    };
    let s = design::surfaces_of(ui);
    let sep = |ui: &mut Ui| ui.label(RichText::new("/").color(s.text_weak.gamma_multiply(0.6)));
    ui.spacing_mut().item_spacing.x = space::XS + 1.0;
    sep(ui);
    if !project.is_empty() && ui.available_width() > 900.0 {
        ui.label(RichText::new(&project).color(s.text_weak));
        sep(ui);
        if !folder.is_empty() && folder != "assets" {
            ui.label(RichText::new(&folder).color(s.text_weak));
            sep(ui);
        }
    }
    let glyph = if prefab {
        icons::PACKAGE
    } else {
        icons::FILM_SLATE
    };
    // Long names are cut (the tooltip has the full path), so the header's
    // document actions and the transport keep their place.
    let shown = ellipsize(&name, if ui.available_width() > 900.0 { 40 } else { 22 });
    let text = RichText::new(format!("{glyph} {shown}")).color(s.text_strong);
    let btn = egui::Button::new(text)
        .frame_when_inactive(false)
        .min_size(egui::vec2(0.0, size::BUTTON));
    let r = egui::containers::menu::MenuButton::from_button(btn)
        .ui(ui, |ui| scene_menu(world, ui))
        .0;
    guide::anchor(ui.ctx(), anchors::SCENE, r.rect);
    if dirty {
        let (dot, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), Sense::hover());
        ui.painter()
            .circle_filled(dot.center(), 3.5, Tone::Accent.color());
    }
    r.tip(
        Tip::new(if prefab { "Prefab" } else { "Scene" })
            .desc(if dirty {
                "Unsaved changes (the dot). Click for New, Open Recent, Revert and Save As."
            } else {
                "Saved. Click for New, Open Recent, Revert and Save As."
            })
            .context(full),
    );
    ui.spacing_mut().item_spacing.x = space::SM;
}

/// Save, Undo, Redo as quiet icon buttons.
fn document_actions(world: &mut World, ui: &mut Ui) {
    let dirty = world.resource::<EditorDocument>().dirty;
    let b = egui::vec2(28.0, size::HEADER_BTN);
    // Saving, undoing or redoing from the keyboard (or a menu, the palette,
    // an MCP client) lights the matching button too, so the shortcut has a
    // visible effect where the action lives.
    let ctx = ui.ctx().clone();
    let (serial, icon) = world
        .get_resource::<crate::feedback::Feedback>()
        .map(|f| (f.serial, f.report.as_ref().map(|r| r.icon)))
        .unwrap_or_default();
    let seen_id = egui::Id::new("doc_actions_report_seen");
    let fresh = ctx.data(|d| d.get_temp::<u64>(seen_id)) != Some(serial);
    ctx.data_mut(|d| d.insert_temp(seen_id, serial));
    let echo = |resp: &egui::Response, glyph: &str| {
        if fresh && icon == Some(glyph) && motion::since(&ctx, resp.id).is_none_or(|t| t > 0.15) {
            motion::trigger(&ctx, resp.id);
        }
    };
    let save = icon_btn(ui, icons::FLOPPY_DISK, b, false, true, Tone::Accent).tip(
        Tip::new("Save Scene")
            .desc(if dirty {
                "Write your changes to disk."
            } else {
                "Nothing to save — the scene matches the file."
            })
            .shortcut_opt(shortcut(world, EditorAction::Save)),
    );
    echo(&save, icons::CHECK_CIRCLE);
    guide::anchor(ui.ctx(), anchors::SAVE, save.rect);
    if save.clicked() {
        ops::save_scene(world);
    }
    let (undo, redo) = {
        let h = world.resource::<crate::history::EditorHistory>();
        (
            h.undo_label().map(str::to_string),
            h.redo_label().map(str::to_string),
        )
    };
    let u = icon_btn(
        ui,
        icons::ARROW_U_UP_LEFT,
        b,
        false,
        undo.is_some(),
        Tone::Accent,
    );
    echo(&u, icons::ARROW_U_UP_LEFT);
    if u.tip(
        Tip::new(
            undo.as_ref()
                .map(|l| format!("Undo {l}"))
                .unwrap_or_else(|| "Undo".into()),
        )
        .shortcut_opt(shortcut(world, EditorAction::Undo))
        .desc(if undo.is_some() {
            "Every edit is one undo step."
        } else {
            "Nothing to undo yet."
        }),
    )
    .clicked()
    {
        ops::undo(world);
    }
    let r = icon_btn(
        ui,
        icons::ARROW_U_UP_RIGHT,
        b,
        false,
        redo.is_some(),
        Tone::Accent,
    );
    echo(&r, icons::ARROW_U_UP_RIGHT);
    if r.tip(
        Tip::new(
            redo.as_ref()
                .map(|l| format!("Redo {l}"))
                .unwrap_or_else(|| "Redo".into()),
        )
        .shortcut_opt(shortcut(world, EditorAction::Redo)),
    )
    .clicked()
    {
        ops::redo(world);
    }
}

fn scene_menu(world: &mut World, ui: &mut Ui) {
    if ui.button("New Scene").clicked() {
        crate::scene_ops::request(world, crate::scene_ops::SceneAction::New);
        ui.close();
    }
    let recent = world
        .resource::<crate::assets::EditorPrefs>()
        .recent_scenes
        .clone();
    ui.add_enabled_ui(!recent.is_empty(), |ui| {
        ui.menu_button("Open Recent", |ui| {
            for rel in recent {
                if ui.button(&rel).clicked() {
                    let abs = world
                        .resource::<crate::assets::AssetDatabase>()
                        .abs_path(&rel);
                    crate::scene_ops::request(world, crate::scene_ops::SceneAction::Open(abs));
                    ui.close();
                }
            }
        });
    });
    if ui
        .button("Revert to Saved")
        .on_hover_text("Reload the scene from disk (asks about unsaved changes)")
        .clicked()
    {
        crate::scene_ops::request(world, crate::scene_ops::SceneAction::Reload);
        ui.close();
    }
    ui.separator();
    ui.label(RichText::new("Save as").small().weak());
    let mut path = world.resource::<EditorDocument>().scene_path_input.clone();
    ui.add(egui::TextEdit::singleline(&mut path).desired_width(300.0));
    world.resource_mut::<EditorDocument>().scene_path_input = path.clone();
    ui.horizontal(|ui| {
        if ui.button("Save As").clicked() {
            world.resource_mut::<EditorDocument>().scene_path = path.clone().into();
            ops::save_scene(world);
            ui.close();
        }
        if ui.button("Open").clicked() {
            crate::scene_ops::request(
                world,
                crate::scene_ops::SceneAction::Open(path.clone().into()),
            );
            ui.close();
        }
        if ui
            .button("Open Additive")
            .on_hover_text("Open alongside the current scenes")
            .clicked()
        {
            if let Err(e) = crate::multiscene::open_additive(world, std::path::Path::new(&path)) {
                world.resource::<ConsoleLog>().error(e);
            }
            ui.close();
        }
    });
}

/// The run controls as one segmented control: a solid Play, then Simulate,
/// Pause, Step, Stop and play options, followed by the state pill.
fn transport(world: &mut World, ui: &mut Ui, state: RunState, show_pill: bool) {
    let editing = !state.is_session();
    let playing = matches!(state, RunState::Playing | RunState::Paused);
    let simulating = matches!(state, RunState::Simulating | RunState::SimulationPaused);
    let paused = matches!(state, RunState::Paused | RunState::SimulationPaused);
    let s = design::surfaces_of(ui);
    let frame = egui::Frame::new()
        .fill(s.panel)
        .stroke(Stroke::new(1.0, s.border))
        .corner_radius(CornerRadius::same(design::radius::LG))
        .inner_margin(egui::Margin::same(2));
    let mut actions: Vec<fn(&mut World)> = Vec::new();
    let core = frame.show(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        ui.set_height(size::HEADER_BTN);
        // ▶ Play: the one solid primary action in the header. It powers on
        // like hardware: green crossfades to Stop's red, and a bloom rings
        // out from the button as the run-state rule spreads (run_state_rule).
        let ctx = ui.ctx().clone();
        let green = Tone::Live.color();
        let label = if playing { "Stop" } else { "Play" };
        let glyph = if playing { icons::STOP } else { icons::PLAY };
        let font = egui::FontId::proportional(design::font::BODY);
        let g = ui.painter().layout_no_wrap(label.to_string(), font.clone(), Color32::WHITE);
        // One width for Play and Stop (the wider label), so it never resizes.
        let label_w = ["Play", "Stop"].iter().map(|l| ui.painter().layout_no_wrap(l.to_string(), font.clone(), Color32::WHITE).size().x).fold(0.0, f32::max);
        let (rect, play) = ui.allocate_exact_size(egui::vec2(label_w + 36.0, size::HEADER_BTN), Sense::click());
        if play.clicked() {
            motion::trigger(&ctx, play.id);
        }
        let hovered = play.hovered();
        let ht = motion::hover(&ctx, play.id, hovered);
        // The colour switches at once, like an LED (a green→red crossfade
        // passes through mud); the bloom and the rule carry the transition.
        let red_k = if playing { 1.0 } else { 0.0 };
        let base = green.lerp_to_gamma(Tone::Error.color(), red_k);
        let fill = crate::theme::blend(base, Color32::WHITE, 0.12 * ht);
        let fg_play = if s.dark { Color32::from_rgb(10, 30, 16) } else { Color32::WHITE };
        let fg = fg_play.lerp_to_gamma(if s.dark { Color32::from_rgb(40, 10, 10) } else { Color32::WHITE }, red_k);
        let face = if play.is_pointer_button_down_on() { rect.shrink(1.0) } else { rect };
        let p = ui.painter();
        p.rect_filled(face, CornerRadius::same(design::radius::MD), fill);
        let lit = motion::flash(&ctx, play.id, motion::FLASH);
        if lit > 0.0 {
            p.rect_filled(face, CornerRadius::same(design::radius::MD), Color32::WHITE.gamma_multiply(0.28 * lit));
        }
        if !motion::reduced()
            && let Some(dt) = motion::since(&ctx, egui::Id::new("power_on")).filter(|dt| *dt < motion::POWER_ON as f64)
        {
            let e = motion::ease_out(dt as f32 / motion::POWER_ON);
            let ring = state.tone().color().gamma_multiply(0.75 * (1.0 - e));
            p.rect_stroke(face.expand(1.0 + 9.0 * e), CornerRadius::same(design::radius::MD + (6.0 * e) as u8), Stroke::new(1.0 + 2.0 * (1.0 - e), ring), StrokeKind::Outside);
            ctx.request_repaint();
        }
        p.text(face.left_center() + egui::vec2(9.0, 0.0), egui::Align2::LEFT_CENTER, glyph, icons::fill_font(&ctx, 12.0), fg);
        p.galley(face.left_center() + egui::vec2(25.0, -g.size().y / 2.0), g, fg);
        if hovered {
            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        ctx.data_mut(|d| d.insert_temp(egui::Id::new("transport_cx"), rect.center().x));
        guide::anchor(&ctx, anchors::PLAY, rect);
        if play
            .tip(Tip::new(if playing { "Stop Playing" } else { "Play" }).desc(if playing { "End the session; edits made while playing revert." } else { "Run the game through its camera, right here." }).shortcut_opt(shortcut(world, EditorAction::TogglePlay)))
            .clicked()
        {
            actions.push(if playing { ops::stop } else { ops::play });
        }
        let b = egui::vec2(28.0, size::HEADER_BTN);
        if icon_btn(ui, icons::CUBE_FOCUS, b, simulating, true, Tone::Live)
            .tip(Tip::new(if simulating { "Stop Simulating" } else { "Simulate" }).desc("Run gameplay in the scene view and keep the editor tools. Changes revert on Stop.").shortcut_opt(shortcut(world, EditorAction::ToggleSimulate)))
            .clicked()
        {
            actions.push(if simulating { ops::stop } else { ops::simulate });
        }
        let t = Tip::new(if paused { "Resume" } else { "Pause" }).shortcut_opt(shortcut(world, EditorAction::TogglePause));
        let t = if editing { t.disabled("Nothing is running — press Play first.") } else { t.desc("Freeze game time; inspect and Step frame by frame.") };
        if icon_btn(ui, icons::PAUSE, b, paused, !editing, Tone::Attention).tip(t).clicked() {
            actions.push(ops::pause);
        }
        let step_ms = world.resource::<becy_runtime::PlayClock>().step.as_secs_f64() * 1000.0;
        if icon_btn(ui, icons::SKIP_FORWARD, b, false, true, Tone::Neutral)
            .tip(Tip::new("Step").desc(format!("Advance exactly one tick ({step_ms:.1} ms of game time).")).shortcut_opt(shortcut(world, EditorAction::Step)))
            .clicked()
        {
            actions.push(ops::step);
        }
        if simulating {
            let t = Tip::new("Stop").desc("End the simulation and restore the scene.");
            if icon_btn(ui, icons::STOP, b, false, true, Tone::Error).tip(t).clicked() {
                actions.push(ops::stop);
            }
        }
        ui.spacing_mut().button_padding = egui::vec2(0.0, 0.0);
        let btn = egui::Button::new(RichText::new(icons::CARET_DOWN).size(12.0).color(s.text)).frame_when_inactive(false).min_size(egui::vec2(20.0, size::HEADER_BTN));
        egui::containers::menu::MenuButton::from_button(btn).ui(ui, |ui| play_options(world, ui)).0.on_hover_text("Play options: camera, window, time scale");
    });
    ui.ctx().data_mut(|d| {
        d.insert_temp(
            egui::Id::new("transport_core_w"),
            core.response.rect.width(),
        )
    });
    for a in actions {
        a(world);
    }
    if show_pill {
        let pill = state_pill(world, ui, state);
        ui.ctx()
            .data_mut(|d| d.insert_temp(egui::Id::new("transport_pill_w"), pill.rect.width()));
    }
}

/// The labelled runtime badge (icon + word + pulse); hover explains it.
pub fn state_pill(world: &World, ui: &mut Ui, state: RunState) -> egui::Response {
    let mut text = state.label().to_string();
    if state.is_session()
        && let Some(s) = world.get_resource::<crate::runtime_session::PlaySession>()
    {
        let t = world
            .resource::<Time<Virtual>>()
            .elapsed()
            .saturating_sub(s.virtual_start)
            .as_secs_f32();
        text = format!("{text}  {t:.1}s");
    }
    if state == RunState::Compiling
        && let Some((c, d)) = world
            .get_resource::<crate::rust::cargo::CargoTasks>()
            .and_then(|t| t.running())
    {
        text = format!("cargo {} {:.0}s", c.label(), d.as_secs_f32());
    }
    let busy = matches!(state, RunState::Compiling | RunState::Building);
    let r = design::pill(
        ui,
        state.icon(),
        &text,
        state.tone(),
        state.is_live() || busy,
    );
    if busy {
        crate::ui::kit::border_beam(ui, r.rect, state.tone().color());
    }
    r.tip(
        Tip::new(state.label())
            .desc(state.description())
            .tone(state.tone()),
    )
}

/// The state at status-bar size.
fn state_pill_compact(world: &World, ui: &mut Ui, state: RunState) -> egui::Response {
    let _ = world;
    let busy = matches!(state, RunState::Compiling | RunState::Building);
    design::pill_compact(
        ui,
        state.icon(),
        state.label(),
        state.tone(),
        state.is_live() || busy,
    )
    .tip(
        Tip::new(state.label())
            .desc(state.description())
            .tone(state.tone()),
    )
}

/// The search field (opens Search Everything).
fn search_field(world: &mut World, ui: &mut Ui) {
    let sc = shortcut(world, EditorAction::SearchEverything).unwrap_or_default();
    let pal = shortcut(world, EditorAction::CommandPalette);
    let s = design::surfaces_of(ui);
    let w = if ui.available_width() > 900.0 {
        220.0
    } else {
        140.0
    };
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(w, size::HEADER_BTN + 6.0), Sense::click());
    let hovered = resp.hovered();
    ui.painter().rect(
        rect,
        CornerRadius::same(design::radius::LG),
        s.panel,
        Stroke::new(1.0, if hovered { s.border_strong } else { s.border }),
        StrokeKind::Inside,
    );
    ui.painter().text(
        rect.left_center() + egui::vec2(10.0, 0.0),
        egui::Align2::LEFT_CENTER,
        format!("{}   Search", icons::MAGNIFYING_GLASS),
        egui::FontId::proportional(design::font::SMALL + 0.5),
        s.text_weak,
    );
    if !sc.is_empty() {
        let g = ui.painter().layout_no_wrap(
            sc.clone(),
            egui::FontId::monospace(design::font::CAPTION + 0.5),
            s.text_weak,
        );
        let k = egui::Rect::from_min_size(
            rect.right_center() - egui::vec2(g.size().x + 14.0, 9.0),
            egui::vec2(g.size().x + 8.0, 18.0),
        );
        ui.painter().rect(
            k,
            CornerRadius::same(design::radius::SM),
            s.raised,
            Stroke::NONE,
            StrokeKind::Inside,
        );
        ui.painter().galley(
            k.min + egui::vec2(4.0, (18.0 - g.size().y) / 2.0),
            g,
            s.text_weak,
        );
    }
    guide::anchor(ui.ctx(), anchors::SEARCH, rect);
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
    }
    if resp
        .tip(Tip::new("Search Everything").desc("Entities, components, scenes, prefabs, assets, scripts, commands and settings.").shortcut(sc).context(pal.map(|p| format!("Commands only: {p}")).unwrap_or_default()))
        .clicked()
    {
        crate::keymap::run_action(world, EditorAction::SearchEverything);
    }
}

/// Build, Debug, Layout, Settings as icon menus (left to right).
fn utilities(world: &mut World, ui: &mut Ui) {
    let busy = world
        .resource::<crate::packaging::BuildStatus>()
        .busy
        .load(Ordering::SeqCst);
    let (target, profile) = {
        let s = world.resource::<ProjectSettings>();
        (s.build.target, s.build.profile)
    };
    let r = icon_menu(
        ui,
        if busy {
            icons::CIRCLE_NOTCH
        } else {
            icons::HAMMER
        },
        |ui| {
            if ui
                .add_enabled(
                    !busy,
                    egui::Button::new(format!(
                        "{}  Build ({}, {profile:?})",
                        icons::HAMMER,
                        target.label()
                    )),
                )
                .clicked()
            {
                crate::project_settings::start(world, false);
                world
                    .resource_mut::<crate::project_settings::ProjectSettingsUi>()
                    .build_open = true;
                ui.close();
            }
            if ui
                .add_enabled(
                    !busy && target != BuildTarget::Web,
                    egui::Button::new(format!("{}  Build and Run", icons::ROCKET_LAUNCH)),
                )
                .clicked()
            {
                crate::project_settings::start(world, true);
                world
                    .resource_mut::<crate::project_settings::ProjectSettingsUi>()
                    .build_open = true;
                ui.close();
            }
            if ui
                .button(format!("{}  Build Settings…", icons::SLIDERS))
                .clicked()
            {
                let mut u = world.resource_mut::<crate::project_settings::ProjectSettingsUi>();
                u.build_open = true;
                u.toolchain = None;
                ui.close();
            }
            ui.separator();
            for c in [
                crate::rust::cargo::CargoCommand::Check,
                crate::rust::cargo::CargoCommand::Build,
                crate::rust::cargo::CargoCommand::Test,
                crate::rust::cargo::CargoCommand::Clippy,
            ] {
                if ui
                    .button(format!("{}  cargo {}", icons::CODE, c.label()))
                    .clicked()
                {
                    crate::rust::cargo::run(world, c);
                    world.resource_mut::<PanelVisibility>().bottom_tab = BottomTab::Problems;
                    ui.close();
                }
            }
        },
    );
    guide::anchor(ui.ctx(), anchors::BUILD, r.rect);
    r.tip(
        Tip::new(if busy { "Building…" } else { "Build" })
            .desc("Package the player, or run cargo on your code.")
            .context(format!("Target: {} · {profile:?}", target.label())),
    );

    let live_runtimes = world
        .resource::<crate::runtime_host::RuntimeManager>()
        .len();
    let r = icon_menu(ui, icons::BUG, |ui| {
        for (glyph, label, tab) in [
            (icons::BUG, "Debugger", BottomTab::Debugger),
            (icons::CHART_LINE, "Profiler", BottomTab::Profiler),
            (icons::TERMINAL_WINDOW, "Console", BottomTab::Console),
            (icons::WARNING, "Problems", BottomTab::Problems),
            (icons::GRAPH, "Resources / ECS", BottomTab::Systems),
        ] {
            if ui.button(format!("{glyph}  {label}")).clicked() {
                let mut v = world.resource_mut::<PanelVisibility>();
                v.bottom = true;
                v.bottom_tab = tab;
                ui.close();
            }
        }
        ui.separator();
        if ui
            .button(format!("{}  Quick Run in Player", icons::ROCKET_LAUNCH))
            .on_hover_text("Debug build of the player on the open scene, attached as a runtime")
            .clicked()
        {
            match crate::runtime_host::create(
                world,
                becy_runtime::host::RuntimeConfig::standalone(),
            ) {
                Ok(_) => world
                    .resource::<ConsoleLog>()
                    .info("Starting the player (cargo run -p player)…"),
                Err(e) => world
                    .resource::<ConsoleLog>()
                    .error(format!("Could not start the player: {e}")),
            }
            world.resource_mut::<PanelVisibility>().bottom_tab = BottomTab::Console;
            ui.close();
        }
    });
    if live_runtimes > 0 {
        ui.painter().circle_filled(
            r.rect.right_top() + egui::vec2(-6.0, 6.0),
            3.0,
            Tone::Live.color(),
        );
    }
    r.tip(
        Tip::new("Debug")
            .desc("Debugger, profiler, console and standalone runtimes.")
            .context(format!("{live_runtimes} runtime(s) running")),
    );

    let layout_name = world
        .resource::<crate::layout::LayoutState>()
        .current
        .clone();
    icon_menu(ui, icons::SQUARES_FOUR, |ui| {
        crate::layout::layout_menu(world, ui);
        ui.separator();
        let mut v = world.resource_mut::<PanelVisibility>();
        ui.checkbox(&mut v.hierarchy, "Left dock");
        ui.checkbox(&mut v.inspector, "Right dock");
        ui.checkbox(&mut v.bottom, "Bottom dock");
        if ui.button("Reset docks").clicked() {
            world.insert_resource(crate::dock::Docks::default());
            ui.close();
        }
    })
    .tip(
        Tip::new("Layout")
            .desc("Switch or save panel layouts; show or hide docks.")
            .context(format!("Current: {layout_name}")),
    );

    let r = icon_menu(ui, icons::GEAR_SIX, |ui| {
        if ui
            .button(format!("{}  Preferences…", icons::SLIDERS))
            .clicked()
        {
            world.resource_mut::<crate::ux::UxUi>().preferences_open = true;
            ui.close();
        }
        if ui
            .button(format!("{}  Keyboard Shortcuts…", icons::KEYBOARD))
            .clicked()
        {
            world.resource_mut::<crate::ux::UxUi>().shortcuts_open = true;
            ui.close();
        }
        if ui
            .button(format!("{}  Project Settings…", icons::WRENCH))
            .clicked()
        {
            world
                .resource_mut::<crate::project_settings::ProjectSettingsUi>()
                .open = true;
            ui.close();
        }
        if ui
            .button(format!("{}  MCP / AI Integration…", icons::PLUGS_CONNECTED))
            .on_hover_text("Connect Claude Desktop, Codex or other MCP clients to this editor")
            .clicked()
        {
            world.resource_mut::<crate::mcp::McpState>().ui_open = true;
            ui.close();
        }
        ui.separator();
        ui.menu_button("Theme", |ui| {
            let mut kind = world.resource::<crate::ux::UxPrefs>().theme.kind;
            for k in crate::theme::ThemeKind::ALL {
                ui.radio_value(&mut kind, k, format!("{k:?}"));
            }
            if kind != world.resource::<crate::ux::UxPrefs>().theme.kind {
                world.resource_mut::<crate::ux::UxPrefs>().theme.kind = kind;
            }
        });
        ui.separator();
        if ui
            .button(format!("{}  Welcome…", icons::HAND_WAVING))
            .clicked()
        {
            world
                .resource_mut::<crate::guide::GuideState>()
                .welcome_open = true;
            ui.close();
        }
        if ui
            .button(format!("{}  Guided Workflows…", icons::PATH))
            .clicked()
        {
            world
                .resource_mut::<crate::guide::GuideState>()
                .workflows_open = true;
            ui.close();
        }
    });
    guide::anchor(ui.ctx(), anchors::SETTINGS, r.rect);
    r.tip(
        Tip::new("Settings")
            .desc("Preferences, shortcuts, project settings, theme and guided workflows."),
    );
}

// ================================================================ tool rail

/// Rich-tooltip descriptions for the built-in tools.
fn tool_description(id: &str) -> Option<&'static str> {
    Some(match id {
        "Select" => "Click to select; drag a box to select many. Shift adds, Ctrl/⌘ toggles.",
        "Move" => {
            "Translate selected entities along world or local axes. Drag a plane square to move on two axes."
        }
        "Rotate" => "Rotate around an axis ring. Hold Shift for 15° steps.",
        "Scale" => "Scale along an axis, or uniformly from the center cube.",
        "Universal" | "Transform" => "Move, rotate and scale handles together.",
        "Pan" => "Drag to pan the view.",
        "Orbit" => "Drag to orbit around the focus point.",
        "Measure" => "Click two points to measure the distance between them. Esc clears.",
        "Collider" => "Drag the selected collider's handles to resize it.",
        _ => return None,
    })
}

/// Width of the tool rail.
pub const RAIL_W: f32 = 44.0;

/// The vertical tool rail: transform tools, view tools, then the rest, and
/// Create at the bottom. Active tool = solid accent tile.
pub fn tool_rail(world: &mut World, ui: &mut Ui) {
    let (list, active) = {
        let reg = world.resource::<crate::tools::ToolRegistry>();
        (reg.list(), reg.active_id())
    };
    let snap = world.resource::<crate::tools::GizmoSettings>().clone();
    let groups: [&[&str]; 2] = [
        &[
            "Select",
            "Move",
            "Rotate",
            "Scale",
            "Universal",
            "Transform",
        ],
        &["Pan", "Orbit"],
    ];
    let mut ordered: Vec<Vec<(&'static str, &'static str)>> =
        vec![Vec::new(), Vec::new(), Vec::new()];
    for (id, _icon, tip) in &list {
        let g = groups.iter().position(|g| g.contains(id)).unwrap_or(2);
        ordered[g].push((id, tip));
    }
    let mut clicked = None;
    let mut all = egui::Rect::NOTHING;
    // One accent tile slides between tools (last frame's button rects say
    // where each tool sits); each glyph darkens as the tile covers it.
    let ctx = ui.ctx().clone();
    let rects_id = egui::Id::new("tool_rail_rects");
    let prev: std::collections::HashMap<String, egui::Rect> =
        ctx.data(|d| d.get_temp(rects_id)).unwrap_or_default();
    let tile = prev.get(active).map(|r| {
        let y = motion::slide(&ctx, egui::Id::new("tool_rail_tile"), r.center().y);
        egui::Rect::from_center_size(egui::pos2(r.center().x, y), r.size())
    });
    let tile_slot = ui.painter().add(egui::Shape::Noop);
    let mut rects = std::collections::HashMap::new();
    ui.vertical_centered(|ui| {
        ui.spacing_mut().item_spacing.y = space::XS;
        ui.add_space(space::SM);
        for (gi, group) in ordered.iter().enumerate() {
            if group.is_empty() {
                continue;
            }
            if gi > 0 {
                ui.add_space(space::XXS);
                let r = ui
                    .allocate_exact_size(egui::vec2(20.0, 1.0), Sense::hover())
                    .0;
                // Hidden while the sliding tile passes over it.
                if !tile.is_some_and(|t| t.expand(1.0).intersects(r)) {
                    ui.painter().hline(
                        r.x_range(),
                        r.center().y,
                        Stroke::new(1.0, design::surfaces_of(ui).border_strong),
                    );
                }
                ui.add_space(space::XXS);
            }
            for (id, tip) in group {
                // How much of this button the tile covers (no hover fill under it).
                let on = match (tile, prev.get(*id)) {
                    (Some(t), Some(b)) => {
                        let i = t.intersect(*b);
                        if i.is_positive() {
                            (i.area() / b.area()).clamp(0.0, 1.0)
                        } else {
                            0.0
                        }
                    }
                    _ => (*id == active) as u8 as f32,
                };
                let r = icon_btn_lit(
                    ui,
                    icons::tool(id),
                    egui::vec2(32.0, 30.0),
                    on,
                    tile,
                    true,
                    Tone::Accent,
                );
                rects.insert(id.to_string(), r.rect);
                all = all.union(r.rect);
                let mut t = Tip::new(format!("{id} Tool"))
                    .desc(tool_description(id).unwrap_or(tip))
                    .shortcut_opt(shortcut(world, EditorAction::Tool(id)));
                if matches!(*id, "Move" | "Rotate" | "Scale" | "Universal") && snap.snap {
                    t = t.context(format!(
                        "Snapping on: {} m · {}° · ×{}",
                        snap.translate_snap, snap.rotate_snap_degrees, snap.scale_snap
                    ));
                }
                if r.tip(t).clicked() {
                    clicked = Some(*id);
                }
            }
        }
        // Create, pinned to the bottom of the rail, below a rule.
        let room = ui.available_height() - (30.0 + 2.0 * space::SM + 1.0 + space::XS);
        if room > 0.0 {
            ui.add_space(room);
        }
        let r = ui
            .allocate_exact_size(egui::vec2(20.0, 1.0), Sense::hover())
            .0;
        ui.painter().hline(
            r.x_range(),
            r.center().y,
            Stroke::new(1.0, design::surfaces_of(ui).border_strong),
        );
        ui.add_space(space::XS);
        let editing = ops::is_editing(world);
        let s = design::surfaces_of(ui);
        let btn = egui::Button::new(
            RichText::new(icons::PLUS)
                .size(16.0)
                .color(Tone::Accent.color()),
        )
        .fill(Tone::Accent.fill(s.dark))
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(design::radius::MD))
        .min_size(egui::vec2(32.0, 30.0));
        let r = ui
            .add_enabled_ui(editing, |ui| {
                egui::containers::menu::MenuButton::from_button(btn)
                    .ui(ui, |ui| {
                        let mut creates = Vec::new();
                        let parent = primary_entity(world);
                        crate::create::create_menu(ui, world, None, &mut creates);
                        if let Some(p) = parent {
                            ui.separator();
                            ui.menu_button("As child of selection", |ui| {
                                crate::create::create_menu(ui, world, Some(p), &mut creates)
                            });
                        }
                        for (item, par) in creates {
                            crate::create::perform(world, item, par);
                        }
                        ui.separator();
                        if ui
                            .button(format!("{}  Quick Create…", icons::MAGNIFYING_GLASS))
                            .clicked()
                        {
                            crate::keymap::run_action(world, EditorAction::QuickCreate);
                            ui.close();
                        }
                    })
                    .0
            })
            .inner;
        guide::anchor(ui.ctx(), anchors::CREATE, r.rect);
        let tip = Tip::new("Create")
            .desc("Add objects, lights, cameras, UI, physics, effects and prefabs.")
            .shortcut_opt(
                shortcut(world, EditorAction::QuickCreate).map(|s| format!("{s} (search)")),
            );
        r.tip(if editing {
            tip
        } else {
            tip.disabled("Stop the session to create objects.")
        });
    });
    if let Some(t) = tile {
        ui.painter().set(
            tile_slot,
            egui::Shape::rect_filled(
                t,
                CornerRadius::same(design::radius::MD),
                Tone::Accent.color(),
            ),
        );
    }
    ctx.data_mut(|d| d.insert_temp(rects_id, rects));
    guide::anchor(ui.ctx(), anchors::TOOLS, all);
    if let Some(id) = clicked {
        crate::tools::activate_tool(world, id);
    }
}

// ================================================================ viewport toolbar

/// Floating transform settings in the viewport's top-left corner:
/// orientation, pivot, snapping (with its step) and snap options.
pub fn viewport_toolbar(world: &mut World, ctx: &egui::Context, rect: egui::Rect) {
    use crate::tools::{PivotMode, Space};
    let editor_active = world
        .query_filtered::<&Camera, With<crate::viewport::EditorCamera>>()
        .iter(world)
        .next()
        .is_some_and(|c| c.is_active);
    if !editor_active {
        return;
    }
    let mut s = world.resource::<crate::tools::GizmoSettings>().clone();
    let (sc_space, sc_pivot, sc_snap) = (
        shortcut(world, EditorAction::ToggleSpace),
        shortcut(world, EditorAction::TogglePivot),
        shortcut(world, EditorAction::ToggleSnap),
    );
    // Names next to the icons when the preference says so and the view is
    // wide enough not to run into the view menu on the right.
    let labels = world.resource::<crate::ux::UxPrefs>().tool_labels && rect.width() >= 640.0;
    let lbl = |l: &'static str| labels.then_some(l);
    egui::Area::new(egui::Id::new("viewport_toolbar"))
        .order(egui::Order::Middle)
        .fixed_pos(rect.left_top() + egui::vec2(space::MD, space::MD))
        .show(ctx, |ui| {
            overlay_frame(ui).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    let world_space = s.space == Space::World;
                    if design::tool_button(ui, if world_space { icons::GLOBE_SIMPLE } else { icons::CUBE }, lbl(if world_space { "Global" } else { "Local" }), false, true)
                        .tip(Tip::new("Gizmo Orientation").desc(if world_space { "Handles follow the world axes. Click for the object's own axes." } else { "Handles follow the object's own axes. Click for world axes." }).shortcut_opt(sc_space.clone()))
                        .clicked()
                    {
                        s.space = if world_space { Space::Local } else { Space::World };
                    }
                    let pivot = s.pivot == PivotMode::Pivot;
                    if design::tool_button(ui, if pivot { icons::CROSSHAIR_SIMPLE } else { icons::FRAME_CORNERS }, lbl(if pivot { "Pivot" } else { "Center" }), false, true)
                        .tip(Tip::new("Gizmo Position").desc(if pivot { "At the active object's pivot. Click to use the selection's center." } else { "At the selection's center. Click to use the active object's pivot." }).shortcut_opt(sc_pivot.clone()))
                        .clicked()
                    {
                        s.pivot = if pivot { PivotMode::Center } else { PivotMode::Pivot };
                    }
                    let snap_label = if s.snap { format!("{} m", s.translate_snap) } else { "Snap".into() };
                    if design::tool_button(ui, icons::MAGNET, (labels || s.snap).then_some(snap_label.as_str()), s.snap, true)
                        .tip(
                            Tip::new("Snap")
                                .desc("Snap moves, rotations and scales to steps.")
                                .context("Hold Ctrl/⌘ while dragging to temporarily invert snapping.")
                                .context(format!("Grid: {} m · Rotate: {}° · Scale: ×{}", s.translate_snap, s.rotate_snap_degrees, s.scale_snap))
                                .shortcut_opt(sc_snap.clone()),
                        )
                        .clicked()
                    {
                        s.snap = !s.snap;
                    }
                    let btn = egui::Button::new(RichText::new(icons::CARET_DOWN).size(12.0)).frame_when_inactive(false).min_size(egui::vec2(18.0, size::BUTTON_LG - 2.0));
                    egui::containers::menu::MenuButton::from_button(btn)
                        .ui(ui, |ui| {
                            design::section_header(ui, "Snapping");
                            egui::Grid::new("snap_grid").num_columns(2).spacing(egui::vec2(space::MD, space::XS)).show(ui, |ui| {
                                ui.label("Move step");
                                ui.add(egui::DragValue::new(&mut s.translate_snap).speed(0.01).range(0.001..=100.0).suffix(" m"));
                                ui.end_row();
                                ui.label("Rotate step");
                                ui.add(egui::DragValue::new(&mut s.rotate_snap_degrees).speed(0.5).range(0.1..=180.0).suffix("°"));
                                ui.end_row();
                                ui.label("Scale step");
                                ui.add(egui::DragValue::new(&mut s.scale_snap).speed(0.01).range(0.001..=10.0).prefix("×"));
                                ui.end_row();
                                ui.label("Grid snap");
                                ui.checkbox(&mut s.grid_snap, "absolute positions").on_hover_text("Snap to world grid lines instead of steps from the start position");
                                ui.end_row();
                            });
                            design::section_header(ui, "Gizmo");
                            ui.horizontal(|ui| {
                                ui.label("Size");
                                ui.add(egui::DragValue::new(&mut s.size_px).range(30.0..=300.0).suffix(" px"));
                            });
                        })
                        .0
                        .on_hover_text("Snapping steps and gizmo size");
                });
            });
        });
    if format!("{:?}", world.resource::<crate::tools::GizmoSettings>()) != format!("{s:?}") {
        *world.resource_mut::<crate::tools::GizmoSettings>() = s;
    }
}

/// The translucent frame shared by viewport overlays.
pub fn overlay_frame(ui: &Ui) -> egui::Frame {
    let s = design::surfaces_of(ui);
    egui::Frame::new()
        .fill(if s.dark {
            s.chrome.gamma_multiply(0.92)
        } else {
            s.panel
        })
        .stroke(Stroke::new(1.0, s.border_strong))
        .corner_radius(CornerRadius::same(design::radius::LG))
        .inner_margin(egui::Margin::same(3))
}

/// Play options (from the transport's caret).
fn play_options(world: &mut World, ui: &mut Ui) {
    design::section_header(ui, "View");
    let mut use_game_cam = world.resource::<EditorDocument>().use_game_camera;
    if ui
        .checkbox(
            &mut use_game_cam,
            format!("{}  Play through the game camera", icons::VIDEO_CAMERA),
        )
        .changed()
    {
        world.resource_mut::<EditorDocument>().use_game_camera = use_game_cam;
    }
    let mut in_window = world.resource::<crate::game_window::GameWindow>().enabled;
    if ui.checkbox(&mut in_window, format!("{}  Play in a separate window", icons::APP_WINDOW)).on_hover_text("Built from Project Settings › Rendering (resolution, mode, vsync). The viewport keeps the scene view.").changed() {
        world.resource_mut::<crate::game_window::GameWindow>().enabled = in_window;
    }
    let cams: Vec<(EditorId, String)> = world
        .query::<(&EditorId, &GameCamera, Option<&Name>)>()
        .iter(world)
        .map(|(id, g, n)| {
            (
                *id,
                format!(
                    "{} (priority {})",
                    n.map(|n| n.as_str()).unwrap_or("Camera"),
                    g.priority
                ),
            )
        })
        .collect();
    if use_game_cam && cams.len() > 1 {
        let mut over = world
            .resource::<crate::viewport::ViewportSettings>()
            .camera_override;
        ui.label("Camera");
        for (id, name) in std::iter::once((None, "Auto (highest priority)".to_string()))
            .chain(cams.iter().map(|(i, n)| (Some(*i), n.clone())))
        {
            ui.radio_value(&mut over, id, name);
        }
        if over
            != world
                .resource::<crate::viewport::ViewportSettings>()
                .camera_override
        {
            world
                .resource_mut::<crate::viewport::ViewportSettings>()
                .camera_override = over;
        }
    }
    if world
        .resource::<crate::runtime_host::RuntimeManager>()
        .primary_is(becy_runtime::host::RuntimeProfile::Simulate)
    {
        let mut gi = world
            .resource::<crate::runtime_host::RuntimeManager>()
            .game_input();
        if ui.checkbox(&mut gi, format!("{}  Pass input to the game", icons::GAME_CONTROLLER)).on_hover_text("Simulate: keyboard, mouse and gamepad go to the game. Off: keys drive editor tools only.").changed() {
            crate::runtime_host::set_primary_game_input(world, gi);
        }
    }
    design::section_header(ui, "Time scale");
    let mut scale = world.resource::<becy_runtime::PlayClock>().time_scale;
    ui.horizontal(|ui| {
        for v in [0.1f32, 0.25, 0.5, 1.0, 2.0, 4.0] {
            ui.selectable_value(&mut scale, v, format!("{v}×"));
        }
    });
    if scale != world.resource::<becy_runtime::PlayClock>().time_scale {
        world.resource_mut::<becy_runtime::PlayClock>().time_scale = scale;
    }
    if let Some(s) = world.get_resource::<crate::runtime_session::PlaySession>() {
        ui.label(
            RichText::new(format!("{} frames this session", s.frames))
                .small()
                .weak(),
        );
    }
}

// ================================================================ status bar

/// Console error / warning counts (cheap enough per frame; capped scan).
pub fn console_counts(world: &World) -> (usize, usize) {
    let log = world.resource::<ConsoleLog>();
    let lines = log.0.lock_ok();
    let mut e = 0;
    let mut w = 0;
    for l in lines.iter().rev().take(5000) {
        match l.level {
            LogLevel::Error => e += l.count.max(1) as usize,
            LogLevel::Warn => w += l.count.max(1) as usize,
            _ => {}
        }
    }
    (e, w)
}

pub fn status_bar(world: &mut World, ui: &mut Ui) {
    let fps = world
        .get_resource::<DiagnosticsStore>()
        .and_then(|d| d.get(&FrameTimeDiagnosticsPlugin::FPS))
        .and_then(|d| d.smoothed())
        .unwrap_or(0.0);
    let count = crate::commands::count_with(world, std::any::TypeId::of::<SceneObject>());
    let state = run_state(world);
    let (scene, scene_full, dirty) = {
        let doc = world.resource::<EditorDocument>();
        // Relative to the project; a scene outside it shows its file name
        // (the full path is in the tooltip).
        let shown = match doc.scene_path.strip_prefix(&doc.project_root) {
            Ok(rel) => rel.display().to_string(),
            Err(_) => doc
                .scene_path
                .file_name()
                .map(|f| f.to_string_lossy().to_string())
                .unwrap_or_else(|| "Untitled".into()),
        };
        (shown, doc.scene_path.display().to_string(), doc.dirty)
    };
    let save_key = shortcut(world, EditorAction::Save);
    let report = crate::feedback::current(world);
    let selection = {
        let ids = world.resource::<Selection>().ids().len();
        match (ids, primary_entity(world)) {
            (0, _) => "Nothing selected".to_string(),
            (1, Some(e)) => format!(
                "{}  {}",
                icons::CURSOR,
                ellipsize(
                    world.get::<Name>(e).map(|n| n.as_str()).unwrap_or("Object"),
                    32
                )
            ),
            (n, _) => format!("{}  {n} selected", icons::CURSOR),
        }
    };
    let (errors, warnings) = console_counts(world);
    let tool_hint = {
        let reg = world.resource::<crate::tools::ToolRegistry>();
        let id = reg.active_id();
        tool_description(id).map(|d| format!("{id}: {d}"))
    };
    let s = design::surfaces_of(ui);
    let small = |t: String| RichText::new(t).size(design::font::SMALL).color(s.text);
    ui.horizontal_centered(|ui| {
        ui.spacing_mut().item_spacing.x = space::MD;
        ui.add_space(space::XS);
        state_pill_compact(world, ui, state);
        design::divider(ui);
        ui.label(small(format!("{}  {scene}", icons::FILM_SLATE)))
            .on_hover_text(format!("Open scene\n{scene_full}"));
        if dirty {
            design::badge(ui, "UNSAVED", Tone::Accent).on_hover_text(
                save_key
                    .as_ref()
                    .map(|k| format!("Unsaved changes. Save with {k}"))
                    .unwrap_or_else(|| "Unsaved changes".into()),
            );
        }
        design::divider(ui);
        ui.label(small(selection));
        design::divider(ui);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::XS;
            crate::ui::kit::number(
                ui,
                egui::Id::new("status_objects"),
                count,
                design::font::SMALL,
                s.text,
            );
            ui.label(small(if count == 1 {
                "object".into()
            } else {
                "objects".into()
            }));
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = space::SM;
            // An idle editor lowers its frame rate on purpose (crate::power):
            // that isn't a performance problem.
            let paced = world
                .get_resource::<bevy::winit::WinitSettings>()
                .is_some_and(|w| !matches!(w.focused_mode, bevy::winit::UpdateMode::Continuous));
            let fps_tone = if paced || fps >= 55.0 {
                Tone::Neutral
            } else if fps >= 30.0 {
                Tone::Warning
            } else {
                Tone::Error
            };
            ui.label(
                RichText::new(format!("{fps:.0} FPS"))
                    .monospace()
                    .size(design::font::CAPTION + 0.5)
                    .color(fps_tone.color()),
            );
            design::divider(ui);
            let problems = ui
                .horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = space::XS;
                    for (icon, n, tone) in [
                        (icons::WARNING, warnings, Tone::Warning),
                        (icons::X_CIRCLE, errors, Tone::Error),
                    ] {
                        let c = if n > 0 { tone.color() } else { s.text_weak };
                        // This row runs right to left: the number first, then its icon.
                        crate::ui::kit::number(
                            ui,
                            egui::Id::new(("status_count", icon)),
                            n,
                            design::font::SMALL,
                            c,
                        );
                        ui.label(RichText::new(icon).size(design::font::SMALL).color(c));
                        ui.add_space(space::XS);
                    }
                })
                .response
                .interact(Sense::click());
            if problems
                .on_hover_text("Errors and warnings in the Console — click to open it")
                .clicked()
            {
                let mut v = world.resource_mut::<PanelVisibility>();
                v.bottom = true;
                v.bottom_tab = BottomTab::Console;
            }
            // Problems are already up as a toast.
            if let Some((r, age)) = report
                .as_ref()
                .filter(|(r, _)| !matches!(r.tone, Tone::Warning | Tone::Error))
            {
                design::divider(ui);
                report_chip(ui, r, *age);
            } else if let Some(h) = tool_hint.filter(|_| ui.available_width() > 420.0) {
                design::divider(ui);
                let mut h = h;
                let max = ((ui.available_width() - 20.0) / 6.5) as usize;
                if h.chars().count() > max {
                    h = h.chars().take(max.saturating_sub(1)).collect::<String>() + "…";
                }
                ui.label(
                    RichText::new(h)
                        .size(design::font::SMALL)
                        .color(s.text_weak),
                );
            }
        });
    });
}

/// The latest action report (`crate::feedback`), Blender-style: it arrives
/// lit in its tone and slides in a few points, the light decays, the text
/// holds, then fades. It replaces the tool hint while it shows.
fn report_chip(ui: &mut Ui, r: &crate::feedback::Report, age: f64) {
    let s = design::surfaces_of(ui);
    let hold = crate::feedback::hold(r.tone);
    let light = (1.0 - (age / motion::REPORT_FLASH) as f32)
        .clamp(0.0, 1.0)
        .powi(2);
    let fade = 1.0 - (((age - hold) / motion::REPORT_FADE) as f32).clamp(0.0, 1.0);
    let enter = if motion::reduced() {
        1.0
    } else {
        motion::ease_out((age / 0.2) as f32)
    };
    let color = if r.tone == Tone::Neutral {
        s.text_strong
    } else {
        r.tone.color()
    };
    let font = egui::FontId::proportional(design::font::SMALL);
    let max_w = (ui.available_width() - 40.0).max(60.0);
    let mut text = r.text.clone();
    let mut g = ui
        .painter()
        .layout_no_wrap(text.clone(), font.clone(), color);
    while g.size().x > max_w && text.chars().count() > 4 {
        text = text
            .chars()
            .take(text.chars().count() - 4)
            .collect::<String>()
            + "…";
        g = ui
            .painter()
            .layout_no_wrap(text.clone(), font.clone(), color);
    }
    let icon = ui.painter().layout_no_wrap(
        r.icon.to_string(),
        egui::FontId::proportional(design::font::SMALL + 1.0),
        color,
    );
    let w = icon.size().x + g.size().x + 6.0 + 16.0;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 18.0), Sense::hover());
    let rect = rect.translate(egui::vec2(10.0 * (1.0 - enter), 0.0));
    let p = ui.painter();
    let tint = if r.tone == Tone::Neutral {
        Tone::Accent.color()
    } else {
        r.tone.color()
    };
    // The tint carries the arrival; the text is legible from the first frame.
    p.rect_filled(
        rect,
        CornerRadius::same(design::radius::CORNER),
        tint.gamma_multiply((0.12 + 0.20 * light) * fade),
    );
    let fg = color.gamma_multiply(fade);
    p.galley_with_override_text_color(
        egui::pos2(rect.left() + 8.0, rect.center().y - icon.size().y / 2.0),
        icon.clone(),
        fg,
    );
    p.galley_with_override_text_color(
        egui::pos2(
            rect.left() + 8.0 + icon.size().x + 6.0,
            rect.center().y - g.size().y / 2.0,
        ),
        g,
        fg,
    );
    if text != r.text {
        resp.on_hover_text(&r.text);
    }
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(
            if light > 0.0 || fade < 1.0 || enter < 1.0 {
                16
            } else {
                250
            },
        ));
}

// ================================================================ viewport treatment

/// Border, caption and dimming for non-edit states (workspace treatment).
pub fn viewport_state(world: &World, ctx: &egui::Context, rect: egui::Rect) {
    let state = run_state(world);
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::new("viewport_overlay"),
    ));
    if !state.is_session() {
        // Stop: the border fades with the rule pulling back (power off).
        let q = motion::progress(ctx, egui::Id::new("power_off"), motion::POWER_OFF);
        if q < 1.0 {
            let tone: Tone = ctx
                .data(|d| d.get_temp(egui::Id::new("run_state_rule_tone")))
                .unwrap_or(Tone::Live);
            painter.rect_stroke(
                rect,
                CornerRadius::same(design::radius::LG),
                Stroke::new(2.0, tone.color().gamma_multiply(1.0 - q)),
                StrokeKind::Inside,
            );
        }
        return;
    }
    let embedded = world.contains_resource::<crate::runtime_session::PlaySession>();
    let tone = state.tone();
    // Play: border and caption arrive with the rule (power on), not before it.
    let on = motion::progress(ctx, egui::Id::new("power_on"), motion::POWER_ON);
    let k = (if state.is_live() {
        0.65 + 0.35 * design::pulse(ctx)
    } else {
        1.0
    }) * on;
    painter.rect_stroke(
        rect,
        CornerRadius::same(design::radius::LG),
        Stroke::new(2.0, tone.color().gamma_multiply(k)),
        StrokeKind::Inside,
    );
    let text = match (embedded, state.is_live()) {
        (true, true) => format!("{} {} — edits revert on Stop", state.icon(), state.label()),
        (true, false) => format!(
            "{} {} — Step advances one frame",
            state.icon(),
            state.label()
        ),
        (false, true) => format!(
            "{} {} in the game window — this scene stays editable (changes apply next Play)",
            state.icon(),
            state.label()
        ),
        (false, false) => format!("{} {} in the game window", state.icon(), state.label()),
    };
    let galley = painter.layout_no_wrap(
        text,
        egui::FontId::proportional(design::font::SMALL + 0.5),
        Color32::WHITE,
    );
    let pill = egui::Rect::from_center_size(
        rect.center_top() + egui::vec2(0.0, 18.0),
        galley.size() + egui::vec2(20.0, 8.0),
    );
    painter.rect(
        pill,
        CornerRadius::same(design::radius::CORNER),
        tone.color().gamma_multiply(0.85 * on),
        Stroke::NONE,
        StrokeKind::Inside,
    );
    painter.galley_with_override_text_color(
        pill.min + egui::vec2(10.0, 4.0),
        galley,
        Color32::from_rgb(14, 18, 14).gamma_multiply(on),
    );
}

/// "Scene is Empty" in the viewport when there's nothing to look at.
pub fn viewport_empty_state(world: &mut World, ctx: &egui::Context, rect: egui::Rect) {
    if !ops::is_editing(world)
        || crate::commands::count_with(world, std::any::TypeId::of::<SceneObject>()) > 0
        || world.resource::<crate::viewport::ViewportSettings>().ui_2d
    {
        return;
    }
    let mut act = None;
    egui::Area::new(egui::Id::new("viewport_empty")).order(egui::Order::Middle).pivot(egui::Align2::CENTER_CENTER).fixed_pos(rect.center()).show(ctx, |ui| {
        design::card(ui, |ui| {
            ui.set_width(320.0);
            act = design::EmptyState::new(icons::FILM_SLATE, "Scene is Empty", "Create your first entity to begin building the scene — a shape, a light, a camera or a character.")
                .primary(format!("{}  Create Entity", icons::PLUS))
                .secondary("Guided setup")
                .hint("Tip: drag a model or prefab from Assets straight into the view.")
                .show(ui);
        });
    });
    match act {
        Some(design::EmptyAction::Primary) => {
            crate::keymap::run_action(world, EditorAction::QuickCreate)
        }
        Some(design::EmptyAction::Secondary) => {
            crate::guide::start(world, "scene");
        }
        None => {}
    }
}

/// The frame used for the header and status bar: the app's deepest surface,
/// no borders (the gutter around the cards separates them).
pub fn chrome_frame(ui_style: &egui::Style, raised: bool) -> egui::Frame {
    let s = design::surfaces(&ui_style.visuals);
    egui::Frame::new()
        .fill(if raised { s.panel } else { s.chrome })
        .inner_margin(egui::Margin::symmetric(space::SM as i8, 2))
}

/// The one gap in the workspace: between any two cards (the tool rail, the
/// docks, the viewport) and between a card and the window's chrome.
pub const GUTTER: i8 = 6;

/// Where a card sits, for its gutter. Each card owns the gap on its outer
/// sides and on the side facing the viewport is left to the viewport card,
/// so every gap is exactly one `GUTTER` (never two added together).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardSide {
    /// The tool rail and the left dock: the viewport (or the next card) owns their right gap.
    Left,
    Right,
    /// The bottom dock: the viewport above owns the gap between them.
    Bottom,
}

/// A card's outer frame: the chrome colour around it (the gutter).
pub fn gutter_frame(ui_style: &egui::Style, side: CardSide) -> egui::Frame {
    let s = design::surfaces(&ui_style.visuals);
    let g = GUTTER;
    let m = match side {
        CardSide::Left => egui::Margin {
            left: g,
            right: 0,
            top: g,
            bottom: g,
        },
        CardSide::Right => egui::Margin {
            left: 0,
            right: g,
            top: g,
            bottom: g,
        },
        CardSide::Bottom => egui::Margin {
            left: g,
            right: g,
            top: 0,
            bottom: g,
        },
    };
    egui::Frame::new().fill(s.chrome).inner_margin(m)
}

/// The viewport as a card like the others: inset one gutter from what the
/// docks leave, with the same rounded corners and hairline. The 3D view is
/// drawn under egui, so the gutter band and the corners are painted over it
/// in the chrome colour. Returns the viewport's rect.
pub fn viewport_card(ctx: &egui::Context, outer: egui::Rect) -> egui::Rect {
    let s = design::surfaces(&ctx.global_style().visuals);
    let g = GUTTER as f32;
    let vp = outer.shrink(g);
    let p = ctx.layer_painter(egui::LayerId::background());
    // A ring whose inner edge is the rounded viewport masks its square corners
    // (the bands then cover its outer edge).
    let r = design::radius::LG as f32;
    p.rect_stroke(
        vp.expand(g / 2.0),
        CornerRadius::same((r + g / 2.0) as u8),
        Stroke::new(g, s.chrome),
        StrokeKind::Middle,
    );
    for band in [
        egui::Rect::from_min_max(outer.min, egui::pos2(outer.max.x, vp.min.y)),
        egui::Rect::from_min_max(egui::pos2(outer.min.x, vp.max.y), outer.max),
        egui::Rect::from_min_max(
            egui::pos2(outer.min.x, vp.min.y),
            egui::pos2(vp.min.x, vp.max.y),
        ),
        egui::Rect::from_min_max(
            egui::pos2(vp.max.x, vp.min.y),
            egui::pos2(outer.max.x, vp.max.y),
        ),
    ] {
        p.rect_filled(band, 0.0, s.chrome);
    }
    p.rect_stroke(
        vp,
        CornerRadius::same(design::radius::LG),
        Stroke::new(1.0, s.border),
        StrokeKind::Inside,
    );
    vp
}

/// A panel card: rounded, hairline border, on the gutter.
pub fn card_frame(ui_style: &egui::Style) -> egui::Frame {
    let s = design::surfaces(&ui_style.visuals);
    egui::Frame::new()
        .fill(s.panel)
        .stroke(Stroke::new(1.0, s.border))
        .corner_radius(CornerRadius::same(design::radius::LG))
}
