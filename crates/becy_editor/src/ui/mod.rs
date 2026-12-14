//! Editor shell: menu bar, toolbar, docked panels and status bar.
//!
//! The whole UI runs as one exclusive system with `&mut World`, because an
//! inspector must reach arbitrary components through reflection. Panels never
//! mutate the world while iterating it; they collect actions and apply them
//! after drawing.

pub mod asset_browser;
pub mod asset_inspector;
pub mod chrome;
pub mod components;
pub mod custom;
pub mod debugger;
pub mod empty;
pub mod hierarchy;
pub mod inspector;
pub mod kit;
pub mod panels;
pub mod problems;
pub mod reflect_ui;
pub mod runtimes;
pub mod toasts;
pub mod window;

use crate::state::*;
use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use bevy_egui::egui::{self, LayerId, RichText, Ui, UiBuilder};
use bevy_egui::{EguiContext, PrimaryEguiContext};

pub fn editor_ui(world: &mut World) {
    let ctx = {
        let mut q = world.query_filtered::<&mut EguiContext, With<PrimaryEguiContext>>();
        let Ok(mut c) = q.single_mut(world) else {
            return;
        };
        c.get_mut().clone()
    };
    crate::ux::apply_style(world, &ctx);
    crate::keymap::dispatch(world, &ctx);
    handle_dropped_files(world, &ctx);

    let mut root = Ui::new(
        ctx.clone(),
        "editor_root".into(),
        UiBuilder::new()
            .layer_id(LayerId::background())
            .max_rect(ctx.viewport_rect()),
    );

    // Chrome: top bar (the title bar on macOS), the menu row when menus
    // aren't in the system menu bar, the tool strip and the status bar.
    let unified = crate::unified_titlebar(world);
    let style = ctx.global_style();
    egui::Panel::top("top_bar")
        .exact_size(if unified {
            36.0
        } else {
            crate::design::size::TOP_BAR
        })
        .frame(chrome::chrome_frame(&style, false))
        .show_separator_line(false)
        .show(&mut root, |ui| chrome::top_bar(world, ui));
    if !native_menu_active(world) {
        egui::Panel::top("menu_bar")
            .frame(chrome::chrome_frame(&style, false))
            .show_separator_line(false)
            .show(&mut root, |ui| {
                egui::MenuBar::new().ui(ui, |ui| menu_bar(world, ui));
            });
    }
    // Scene tabs only when several scenes are open (the header names a single one).
    if world
        .resource::<crate::multiscene::OpenScenes>()
        .scenes
        .len()
        > 1
    {
        egui::Panel::top("scene_tabs")
            .frame(chrome::chrome_frame(&style, false))
            .show_separator_line(false)
            .show(&mut root, |ui| crate::multiscene::scene_tabs_ui(world, ui));
    }
    egui::Panel::bottom("status_bar")
        .exact_size(crate::design::size::STATUS_BAR)
        .show_separator_line(false)
        .frame(chrome::chrome_frame(&style, false))
        .show(&mut root, |ui| chrome::status_bar(world, ui));
    // The tool rail, left of everything else.
    egui::Panel::left("tool_rail")
        .exact_size(chrome::RAIL_W)
        .resizable(false)
        .show_separator_line(false)
        .frame(chrome::gutter_frame(&style, chrome::CardSide::Left))
        .show(&mut root, |ui| {
            chrome::card_frame(&style).show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                chrome::tool_rail(world, ui)
            });
        });

    // Docks (see crate::dock): every panel is a tab in the left, right or
    // bottom dock. Panel ids carry the layout generation (crate::layout);
    // sizes are capped relative to the window so the viewport never
    // vanishes on small screens.
    crate::dock::sync_requests(world);
    use crate::dock::DockSide;
    let (show_l, show_r, show_b) = (
        crate::dock::dock_visible(world, DockSide::Left),
        crate::dock::dock_visible(world, DockSide::Right),
        crate::dock::dock_visible(world, DockSide::Bottom),
    );
    let full = ctx.content_rect();
    world
        .resource_mut::<crate::layout::LayoutState>()
        .fit_window(full.width(), full.height());
    let lay = world.resource::<crate::layout::LayoutState>().clone();
    if show_l {
        let r = egui::Panel::left(lay.id("hierarchy"))
            .resizable(true)
            .default_size(lay.left.min(full.width() * 0.22))
            .min_size(140.0)
            .max_size((full.width() * 0.3).max(160.0))
            .show_separator_line(false)
            .frame(chrome::gutter_frame(&style, chrome::CardSide::Left))
            .show(&mut root, |ui| {
                // egui 0.36 stores a panel's content size: fill it so layout sizes stick.
                ui.set_min_width(ui.available_width());
                chrome::card_frame(&style).show(ui, |ui| {
                    ui.set_min_size(ui.available_size());
                    crate::dock::dock_ui(world, ui, DockSide::Left, &mut panel_content);
                });
            });
        world
            .resource_mut::<crate::layout::LayoutState>()
            .measured_left = r.response.rect.width();
    }
    if show_r {
        let r = egui::Panel::right(lay.id("inspector"))
            .resizable(true)
            .default_size(lay.right.min(full.width() * 0.28))
            .min_size(200.0)
            .max_size((full.width() * 0.4).max(220.0))
            .show_separator_line(false)
            .frame(chrome::gutter_frame(&style, chrome::CardSide::Right))
            .show(&mut root, |ui| {
                ui.set_min_width(ui.available_width());
                chrome::card_frame(&style).show(ui, |ui| {
                    ui.set_min_size(ui.available_size());
                    crate::dock::dock_ui(world, ui, DockSide::Right, &mut panel_content);
                });
            });
        world
            .resource_mut::<crate::layout::LayoutState>()
            .measured_right = r.response.rect.width();
    }
    if show_b {
        let r = egui::Panel::bottom(lay.id("bottom_dock"))
            .resizable(true)
            .default_size(lay.bottom.min(full.height() * 0.4))
            .min_size(80.0)
            .max_size((full.height() * 0.6).max(120.0))
            .show_separator_line(false)
            .frame(chrome::gutter_frame(&style, chrome::CardSide::Bottom))
            .show(&mut root, |ui| {
                ui.set_min_height(ui.available_height());
                chrome::card_frame(&style).show(ui, |ui| {
                    ui.set_min_size(ui.available_size());
                    crate::dock::dock_ui(world, ui, DockSide::Bottom, &mut panel_content);
                });
            });
        world
            .resource_mut::<crate::layout::LayoutState>()
            .measured_bottom = r.response.rect.height();
    }

    // Whatever is left is the 3D viewport, a card like the docks.
    let rect = chrome::viewport_card(&ctx, root.available_rect_before_wrap());
    crate::guide::anchor(&ctx, crate::guide::anchors::VIEWPORT, rect);
    viewport_overlay(world, &ctx, rect);
    chrome::viewport_toolbar(world, &ctx, rect);
    chrome::viewport_empty_state(world, &ctx, rect);
    viewport_asset_drop(world, &ctx, rect);
    crate::scene_ops::prefab_mode_banner(world, &ctx, rect);
    crate::scene_ops::unsaved_dialog(world, &ctx);
    crate::recovery::dialog(world, &ctx);
    problems::new_script_dialog(world, &ctx);
    crate::project_settings::windows(world, &ctx);
    crate::plugins::draw_windows(world, &ctx);
    crate::ux::windows(world, &ctx);
    crate::mcp::ui::windows(world, &ctx);
    crate::shader_graph_edit::window(world, &ctx);
    crate::commands::popup_ui(world, &ctx);
    crate::guide::welcome_ui(world, &ctx);
    crate::guide::workflows_window(world, &ctx);
    viewport_component_drop(world, &ctx, rect);
    toasts::show(world, &ctx, rect);
    let ppp = ctx.pixels_per_point();
    let window_scale = world
        .query_filtered::<&Window, With<PrimaryWindow>>()
        .single(world)
        .map(|w| w.scale_factor())
        .unwrap_or(1.0);
    *world.resource_mut::<ViewportRect>() = ViewportRect {
        min: UVec2::new(
            (rect.min.x * ppp).max(0.0) as u32,
            (rect.min.y * ppp).max(0.0) as u32,
        ),
        size: UVec2::new(
            (rect.width() * ppp).max(1.0) as u32,
            (rect.height() * ppp).max(1.0) as u32,
        ),
        logical_min: Vec2::new(rect.min.x, rect.min.y) * (ppp / window_scale),
    };

    // Guidance draws last: every anchor of this frame is known.
    crate::guide::overlay(world, &ctx);

    // Close gesture transactions once the pointer/keyboard interaction ends.
    let busy = ctx.input(|i| i.pointer.any_down()) || ctx.egui_wants_keyboard_input();
    crate::history::end_gesture_if_idle(world, busy);
    crate::power::log_repaint_causes(&ctx);
}

fn handle_dropped_files(world: &mut World, ctx: &egui::Context) {
    let dropped: Vec<std::path::PathBuf> = ctx.input(|i| {
        i.raw
            .dropped_files
            .iter()
            .map(|f| f.path().to_path_buf())
            .filter(|p| !p.as_os_str().is_empty())
            .collect()
    });
    if dropped.is_empty() {
        return;
    }
    let folder = world
        .resource::<crate::assets::AssetSelection>()
        .folder
        .clone();
    for p in dropped {
        crate::assets::import_external(world, &p, Some(&folder));
    }
    world.resource_mut::<PanelVisibility>().bottom_tab = BottomTab::Assets;
}

/// Dropping a component from the library into the viewport: onto an object
/// adds it there, onto empty space creates a new object carrying it.
fn viewport_component_drop(world: &mut World, ctx: &egui::Context, rect: egui::Rect) {
    if !egui::DragAndDrop::has_payload_of_type::<components::ComponentDrag>(ctx) {
        return;
    }
    let Some(pos) = ctx.pointer_latest_pos().filter(|p| rect.contains(*p)) else {
        return;
    };
    let painter = ctx.layer_painter(LayerId::new(
        egui::Order::Foreground,
        egui::Id::new("comp_drop_hint"),
    ));
    painter.text(
        pos + egui::vec2(14.0, 14.0),
        egui::Align2::LEFT_TOP,
        "Drop: add to object / create object",
        egui::FontId::proportional(13.0),
        crate::theme::accent(),
    );
    if !ctx.input(|i| i.pointer.any_released()) {
        return;
    }
    let Some(c) = egui::DragAndDrop::take_payload::<components::ComponentDrag>(ctx) else {
        return;
    };
    let hit = crate::tools::viewport_input(world)
        .and_then(|i| i.ray)
        .and_then(|ray| crate::tools::raycast_object(world, ray));
    match hit.and_then(|(e, _)| world.get::<becy_runtime::EditorId>(e).copied()) {
        Some(id) => components::add_to_objects(world, &[id], c.0),
        None => {
            crate::create::perform(world, crate::create::CreateItem::Component(c.0), None);
        }
    }
}

/// Dragging an asset from the browser into the 3D viewport places it at the
/// surface under the cursor (or on the ground plane).
fn viewport_asset_drop(world: &mut World, ctx: &egui::Context, rect: egui::Rect) {
    if !egui::DragAndDrop::has_payload_of_type::<becy_runtime::AssetUuid>(ctx) {
        return;
    }
    let Some(pos) = ctx.pointer_latest_pos().filter(|p| rect.contains(*p)) else {
        return;
    };
    let painter = ctx.layer_painter(LayerId::new(
        egui::Order::Foreground,
        egui::Id::new("drop_hint"),
    ));
    painter.rect_stroke(
        rect,
        crate::design::radius::LG,
        (2.0, crate::theme::accent()),
        egui::StrokeKind::Inside,
    );
    painter.text(
        pos + egui::vec2(14.0, 14.0),
        egui::Align2::LEFT_TOP,
        "Drop to place",
        egui::FontId::proportional(13.0),
        crate::theme::accent(),
    );
    if !ctx.input(|i| i.pointer.any_released()) {
        return;
    }
    let Some(id) = egui::DragAndDrop::take_payload::<becy_runtime::AssetUuid>(ctx) else {
        return;
    };
    let hit = crate::tools::viewport_input(world)
        .and_then(|input| input.ray)
        .map(|ray| match crate::tools::raycast_object(world, ray) {
            Some((e, p)) => (p, Some(e)),
            None => (
                crate::tools::gizmo::ray_plane(ray, Vec3::ZERO, Vec3::Y)
                    .unwrap_or(ray.get_point(10.0)),
                None,
            ),
        });
    crate::assets::place_asset(world, *id, hit);
}

/// The in-window menu row (Windows, Linux, and macOS with the system menu
/// bar turned off). It is built from the same model as the macOS menu bar
/// (`crate::native_menu`), so every platform has the same menus, labels,
/// availability and current shortcuts.
fn menu_bar(world: &mut World, ui: &mut Ui) {
    use crate::native_menu::{self, TopMenu};
    let ctx = ui.ctx().clone();
    let id = egui::Id::new("menu_bar_model");
    let now = ctx.input(|i| i.time);
    // Rebuilt every frame while a menu is open (live labels), else a few
    // times a second (the closed row only shows top-level names).
    let cached: Option<(f64, Vec<TopMenu>)> = ctx.data(|d| d.get_temp(id));
    let menus = match cached {
        Some((t, m)) if now - t < 0.3 && !egui::Popup::is_any_open(&ctx) => m,
        _ => {
            let m = native_menu::build(world);
            ctx.data_mut(|d| d.insert_temp(id, (now, m.clone())));
            m
        }
    };
    let mut clicked = None;
    for m in &menus {
        ui.menu_button(&m.label, |ui| {
            ui.set_min_width(220.0);
            menu_items(ui, &m.items, &mut clicked);
            if m.label == "Rust" {
                rust_menu_extras(world, ui);
            }
        });
    }
    if let Some(id) = clicked {
        native_menu::activate(world, &id);
    }
}

/// One level of a model menu. System items (macOS-only) are skipped, and
/// separators are only drawn between visible items.
fn menu_items(ui: &mut Ui, nodes: &[crate::native_menu::MenuNode], clicked: &mut Option<String>) {
    use crate::native_menu::MenuNode;
    let (mut any, mut sep) = (false, false);
    for n in nodes {
        match n {
            MenuNode::Separator => {
                sep = any;
                continue;
            }
            MenuNode::System(_) => continue,
            _ => {}
        }
        if std::mem::take(&mut sep) {
            ui.separator();
        }
        any = true;
        match n {
            MenuNode::Item {
                id,
                label,
                enabled,
                shortcut,
            } => {
                let mut b = egui::Button::new(label.as_str());
                if let Some(k) = shortcut.as_deref().filter(|k| !k.is_empty()) {
                    b = b.shortcut_text(k);
                }
                if ui.add_enabled(*enabled, b).clicked() {
                    *clicked = Some(id.clone());
                    ui.close();
                }
            }
            MenuNode::Check {
                id,
                label,
                enabled,
                checked,
            } => {
                let mut c = *checked;
                if ui
                    .add_enabled(*enabled, egui::Checkbox::new(&mut c, label.as_str()))
                    .clicked()
                {
                    *clicked = Some(id.clone());
                }
            }
            MenuNode::Sub { label, items } => {
                ui.menu_button(label.as_str(), |ui| menu_items(ui, items, clicked));
            }
            _ => {}
        }
    }
}

/// Rust-menu settings that are widgets rather than commands.
fn rust_menu_extras(world: &mut World, ui: &mut Ui) {
    ui.separator();
    if ui.button("Reload Editor with New Code").clicked() {
        crate::session::request_reload(world);
        world.resource_mut::<PanelVisibility>().bottom_tab = BottomTab::Problems;
        ui.close();
    }
    ui.separator();
    ui.label(
        RichText::new("Code editor command ({file} {line} {col})")
            .small()
            .weak(),
    );
    let mut cmd = world
        .resource::<crate::assets::EditorPrefs>()
        .code_editor
        .clone()
        .unwrap_or_default();
    let r = ui.add(
        egui::TextEdit::singleline(&mut cmd)
            .hint_text(crate::rust::editor_command(world))
            .desired_width(280.0),
    );
    if r.changed() {
        world
            .resource_mut::<crate::assets::EditorPrefs>()
            .code_editor = Some(cmd).filter(|c| !c.trim().is_empty());
    }
    ui.separator();
    crate::rust::analyzer::menu_ui(world, ui);
    crate::toolchain::menu_ui(world, ui);
}

fn native_menu_active(world: &World) -> bool {
    #[cfg(target_os = "macos")]
    return crate::mac_menu::native_menu_active(world);
    #[cfg(not(target_os = "macos"))]
    return {
        let _ = world;
        false
    };
}

/// The content of a dock tab.
pub fn panel_content(world: &mut World, ui: &mut Ui, tab: crate::dock::PanelTab) {
    use crate::dock::PanelTab;
    // Panel anchors for guidance (the whole content area).
    match tab {
        PanelTab::Hierarchy => {
            crate::guide::anchor(ui.ctx(), crate::guide::anchors::HIERARCHY, ui.max_rect())
        }
        PanelTab::Inspector => {
            crate::guide::anchor(ui.ctx(), crate::guide::anchors::INSPECTOR, ui.max_rect())
        }
        PanelTab::Bottom(BottomTab::Assets) => {
            crate::guide::anchor(ui.ctx(), crate::guide::anchors::ASSETS, ui.max_rect())
        }
        _ => {}
    }
    if empty::tab(world, ui, tab) {
        return;
    }
    match tab {
        PanelTab::Hierarchy => hierarchy::hierarchy_ui(world, ui),
        PanelTab::Inspector => inspector_panel(world, ui),
        PanelTab::Bottom(t) => match t {
            BottomTab::Assets => asset_browser::asset_browser_ui(world, ui),
            BottomTab::Console => panels::console_ui(world, ui),
            BottomTab::Systems => panels::resources_ui(world, ui),
            BottomTab::Debugger => debugger::debugger_ui(world, ui),
            BottomTab::Components => components::components_ui(world, ui),
            BottomTab::Problems => problems::problems_ui(world, ui),
            BottomTab::Animation => crate::animation::panel_ui(world, ui),
            BottomTab::Profiler => crate::profiler::profiler_ui(world, ui),
        },
    }
}

/// The Inspector shows either the selected asset or the selected object.
fn inspector_panel(world: &mut World, ui: &mut Ui) {
    let ents = world.resource::<Selection>().ids().to_vec();
    let (asset, inspect, seen) = {
        let a = world.resource::<crate::assets::AssetSelection>();
        (a.selected, a.inspect, a.entity_selection_seen.clone())
    };
    if inspect && !ents.is_empty() && ents != seen {
        world
            .resource_mut::<crate::assets::AssetSelection>()
            .inspect = false;
    }
    match asset.filter(|_| world.resource::<crate::assets::AssetSelection>().inspect) {
        Some(id) => asset_inspector::asset_inspector_ui(world, ui, id),
        None => inspector::inspector_ui(world, ui),
    }
}

fn viewport_overlay(world: &mut World, ctx: &egui::Context, rect: egui::Rect) {
    // Tool overlay: box selection and measurement labels (window logical px == egui points here).
    {
        let overlay = world.resource::<crate::tools::ToolOverlay>();
        let painter = ctx.layer_painter(LayerId::new(
            egui::Order::Foreground,
            egui::Id::new("tool_overlay"),
        ));
        if let Some((a, b)) = overlay.rect {
            let r = egui::Rect::from_two_pos(egui::pos2(a.x, a.y), egui::pos2(b.x, b.y));
            painter.rect_filled(r, 0.0, crate::theme::info().gamma_multiply(0.16));
            painter.rect_stroke(
                r,
                0.0,
                (1.0, crate::theme::info()),
                egui::StrokeKind::Inside,
            );
        }
        let sf = crate::design::surfaces(&ctx.global_style().visuals);
        let chip = |pos: egui::Pos2, text: &str, anchored: bool| {
            let galley = painter.layout_no_wrap(
                text.to_string(),
                egui::FontId::proportional(crate::design::font::SMALL + 0.5),
                sf.text_strong,
            );
            let size = galley.size() + egui::vec2(16.0, 8.0);
            let bg = if anchored {
                egui::Rect::from_min_size(pos + egui::vec2(18.0, 18.0), size)
            } else {
                egui::Rect::from_center_size(pos, size)
            };
            painter.rect(
                bg,
                crate::design::radius::MD,
                sf.chrome.gamma_multiply(0.94),
                egui::Stroke::new(1.0, sf.border_strong),
                egui::StrokeKind::Inside,
            );
            painter.galley(bg.min + egui::vec2(8.0, 4.0), galley, sf.text_strong);
        };
        for (p, text) in &overlay.labels {
            chip(egui::pos2(p.x, p.y), text, false);
        }
        if let Some((p, text)) = &overlay.cursor_hint {
            chip(egui::pos2(p.x, p.y), text, true);
        }
    }
    crate::camera_preview::overlay(world, ctx, rect);
    crate::ui_edit::overlay(world, ctx);
    crate::vfx_edit::overlay(world, ctx);
    crate::nav_edit::overlay(world, ctx, rect);
    view_menu(world, ctx, rect);
    chrome::viewport_state(world, ctx, rect);
}

/// Scene view options in the viewport's top-right corner: standard views,
/// projection, camera alignment, bookmarks and preview toggles.
fn view_menu(world: &mut World, ctx: &egui::Context, rect: egui::Rect) {
    use crate::keymap::EditorAction as A;
    use crate::viewport::{EditorCamera, ViewPreset, ViewportSettings};
    let Some(cam) = world.query::<&EditorCamera>().iter(world).next().copied() else {
        return;
    };
    let editor_active = world
        .query_filtered::<&Camera, With<EditorCamera>>()
        .iter(world)
        .next()
        .is_some_and(|c| c.is_active);
    if !editor_active {
        return;
    }
    let mut actions: Vec<A> = Vec::new();
    let mut settings = world.resource::<ViewportSettings>().clone();
    let mut physics_view = world.resource::<crate::physics::PhysicsDebugView>().clone();
    let mut nav_view = world.resource::<crate::nav_edit::NavDebugView>().clone();
    let keymap_hint = |world: &World, a: A| {
        world
            .resource::<crate::keymap::Keymap>()
            .shortcut(a)
            .map(|s| format!("  {s}"))
            .unwrap_or_default()
    };
    let label = match cam.axis_view {
        Some(v) => v.label().to_string(),
        None if cam.ortho => "Orthographic".into(),
        None => "Perspective".into(),
    };
    let hints: Vec<(ViewPreset, String)> = ViewPreset::ALL
        .iter()
        .map(|v| (*v, keymap_hint(world, A::View(*v))))
        .collect();
    let ortho_hint = keymap_hint(world, A::ToggleOrtho);
    let align_hint = keymap_hint(world, A::AlignViewToSelected);
    let align2_hint = keymap_hint(world, A::AlignSelectedToView);
    let has_selection = primary_entity(world).is_some();
    let bookmarks: Vec<bool> = (1..=4u8)
        .map(|i| {
            world
                .resource::<crate::assets::EditorPrefs>()
                .bookmark(&crate::viewport::bookmark_scene_key(world), i)
                .is_some()
        })
        .collect();
    egui::Area::new(egui::Id::new("view_menu"))
        .order(egui::Order::Middle)
        .pivot(egui::Align2::RIGHT_TOP)
        .fixed_pos(
            rect.right_top() + egui::vec2(-crate::design::space::MD, crate::design::space::MD),
        )
        .show(ctx, |ui| {
            chrome::overlay_frame(ui).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    // Narrow views: icons only, so this never runs into the
                    // transform toolbar on the left (the label is in the tooltip).
                    let narrow = rect.width() < 640.0;
                    let view_text = if narrow {
                        format!("{}  {}", crate::icons::EYE, crate::icons::CARET_DOWN)
                    } else {
                        format!(
                            "{}  {label}  {}",
                            crate::icons::EYE,
                            crate::icons::CARET_DOWN
                        )
                    };
                    let view_btn = egui::Button::new(view_text)
                        .frame_when_inactive(false)
                        .min_size(egui::vec2(0.0, crate::design::size::BUTTON_LG - 2.0));
                    let view_resp =
                        egui::containers::menu::MenuButton::from_button(view_btn).ui(ui, |ui| {
                            for (v, hint) in &hints {
                                if ui.button(format!("{}{hint}", v.label())).clicked() {
                                    actions.push(A::View(*v));
                                    ui.close();
                                }
                            }
                            ui.separator();
                            if ui
                                .button(format!("Toggle orthographic{ortho_hint}"))
                                .clicked()
                            {
                                actions.push(A::ToggleOrtho);
                                ui.close();
                            }
                            ui.separator();
                            if ui
                                .add_enabled(
                                    has_selection,
                                    egui::Button::new(format!(
                                        "Align view to selected{align_hint}"
                                    )),
                                )
                                .clicked()
                            {
                                actions.push(A::AlignViewToSelected);
                                ui.close();
                            }
                            if ui
                                .add_enabled(
                                    has_selection,
                                    egui::Button::new(format!(
                                        "Align selected to view{align2_hint}"
                                    )),
                                )
                                .clicked()
                            {
                                actions.push(A::AlignSelectedToView);
                                ui.close();
                            }
                            ui.separator();
                            ui.menu_button("Bookmarks", |ui| {
                                for (k, set) in bookmarks.iter().enumerate() {
                                    let i = k as u8 + 1;
                                    ui.horizontal(|ui| {
                                        if ui
                                            .add_enabled(
                                                *set,
                                                egui::Button::new(format!("Go to view {i}")),
                                            )
                                            .on_hover_text(format!("Alt+{i}"))
                                            .clicked()
                                        {
                                            actions.push(A::RecallBookmark(i));
                                        }
                                        if ui
                                            .small_button("Save")
                                            .on_hover_text(format!("Cmd/Ctrl+Alt+{i}"))
                                            .clicked()
                                        {
                                            actions.push(A::SaveBookmark(i));
                                        }
                                    });
                                }
                            });
                            ui.separator();
                            ui.checkbox(&mut settings.preview_environment, "Preview environment");
                            ui.checkbox(&mut settings.camera_preview, "Camera preview");
                            crate::physics::debug_menu(ui, &mut physics_view);
                            crate::nav_edit::debug_menu(ui, &mut nav_view);
                        });
                    if narrow {
                        view_resp.0.on_hover_text(format!("View: {label}"));
                    }
                    use crate::design::{Tip, TipExt};
                    if crate::design::tool_button(
                        ui,
                        crate::icons::APP_WINDOW,
                        (!narrow).then_some("2D UI"),
                        settings.ui_2d,
                        true,
                    )
                    .tip(
                        Tip::new("2D UI View")
                            .desc("Edit the UI alone, at the game's aspect ratio (no scene)."),
                    )
                    .clicked()
                    {
                        settings.ui_2d = !settings.ui_2d;
                    }
                    let glyph = if cam.ortho {
                        crate::icons::SQUARE
                    } else {
                        crate::icons::CUBE
                    };
                    if crate::design::tool_button(ui, glyph, None, cam.ortho, true)
                        .tip(
                            Tip::new(if cam.ortho {
                                "Orthographic"
                            } else {
                                "Perspective"
                            })
                            .desc("Click to switch projection.")
                            .shortcut_opt(Some(ortho_hint.trim().to_string())),
                        )
                        .clicked()
                    {
                        actions.push(A::ToggleOrtho);
                    }
                });
            });
        });
    if settings.preview_environment != world.resource::<ViewportSettings>().preview_environment
        || settings.camera_preview != world.resource::<ViewportSettings>().camera_preview
        || settings.ui_2d != world.resource::<ViewportSettings>().ui_2d
    {
        *world.resource_mut::<ViewportSettings>() = settings;
    }
    if nav_view != *world.resource::<crate::nav_edit::NavDebugView>() {
        world.insert_resource(nav_view);
    }
    if physics_view != *world.resource::<crate::physics::PhysicsDebugView>() {
        world.insert_resource(physics_view);
    }
    for a in actions {
        crate::keymap::run_action(world, a);
    }
}
