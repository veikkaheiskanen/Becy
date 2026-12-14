//! Popped-out panels: any dock tab can move into its own OS window (drag it
//! to another monitor). Each window has an egui context with its own
//! schedule (`PopoutPass(n)`), drawing the same panel code as the docks.
//! Closing the window puts the panel back in the dock it came from.

use crate::dock::{DockSide, Docks, PanelTab};
use crate::state::*;
use bevy::camera::visibility::RenderLayers;
use bevy::camera::{CameraOutputMode, RenderTarget};
use bevy::ecs::schedule::ScheduleLabel;
use bevy::prelude::*;
use bevy::render::render_resource::BlendState;
use bevy::window::{WindowCloseRequested, WindowRef, WindowResolution};
use bevy_egui::{EguiContext, EguiSchedule, egui};

/// Egui pass of popout window `n`.
#[derive(ScheduleLabel, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PopoutPass(pub u32);

#[derive(Clone, Debug)]
pub struct Popout {
    pub id: u32,
    pub tab: PanelTab,
    /// The dock it came from (and returns to).
    pub from: DockSide,
    pub window: Entity,
    pub camera: Entity,
}

#[derive(Resource, Default)]
pub struct Popouts {
    pub open: Vec<Popout>,
    next: u32,
    /// Schedules already given a drawing system.
    registered: Vec<u32>,
}

/// Move a dock tab into its own window.
pub fn pop_out(world: &mut World, tab: PanelTab) {
    if world
        .resource::<Popouts>()
        .open
        .iter()
        .any(|p| p.tab == tab)
    {
        return;
    }
    let Some(from) = world.resource::<Docks>().side_of(tab) else {
        return;
    };
    // Take it out of its dock.
    {
        let mut d = world.resource_mut::<Docks>();
        let a = d.area_mut(from);
        if let Some(i) = a.tabs.iter().position(|t| *t == tab) {
            a.tabs.remove(i);
            a.active = a.active.min(a.tabs.len().saturating_sub(1));
        }
    }
    let id = {
        let mut p = world.resource_mut::<Popouts>();
        p.next += 1;
        p.next
    };
    let window = world
        .spawn(Window {
            title: format!("Becy: {}", tab.name()),
            resolution: WindowResolution::new(720, 520),
            // The panel's bar is the title bar, beside the window's own buttons.
            titlebar_transparent: cfg!(target_os = "macos"),
            titlebar_show_title: !cfg!(target_os = "macos"),
            fullsize_content_view: cfg!(target_os = "macos"),
            ..default()
        })
        .id();
    let camera = world
        .spawn((
            Name::new(format!("Popout {} camera", tab.name())),
            crate::runtime_session::EditorOwned,
            Camera2d,
            RenderLayers::none(),
            Camera {
                order: 200 + id as isize,
                output_mode: CameraOutputMode::Write {
                    blend_state: Some(BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    clear_color: ClearColorConfig::Default,
                },
                clear_color: ClearColorConfig::Custom(Color::srgb(0.11, 0.11, 0.12)),
                ..default()
            },
            RenderTarget::Window(WindowRef::Entity(window)),
            EguiSchedule::new(PopoutPass(id)),
            PopoutCamera(id),
        ))
        .id();
    // One drawing system per popout schedule.
    let first_time = !world.resource::<Popouts>().registered.contains(&id);
    if first_time {
        world
            .resource_mut::<Schedules>()
            .add_systems(PopoutPass(id), move |w: &mut World| draw_popout(w, id));
        world.resource_mut::<Popouts>().registered.push(id);
    }
    world.resource_mut::<Popouts>().open.push(Popout {
        id,
        tab,
        from,
        window,
        camera,
    });
    world
        .resource::<ConsoleLog>()
        .info(format!("{} opened in its own window", tab.name()));
}

/// Return a popped-out tab to its dock and close its window.
pub fn dock_back(world: &mut World, id: u32) {
    let Some(i) = world
        .resource::<Popouts>()
        .open
        .iter()
        .position(|p| p.id == id)
    else {
        return;
    };
    let p = world.resource_mut::<Popouts>().open.remove(i);
    for e in [p.camera, p.window] {
        if let Ok(ec) = world.get_entity_mut(e) {
            ec.despawn();
        }
    }
    let mut d = world.resource_mut::<Docks>();
    if d.side_of(p.tab).is_none() {
        let a = d.area_mut(p.from);
        a.tabs.push(p.tab);
        a.active = a.tabs.len() - 1;
    }
}

#[derive(Component)]
pub struct PopoutCamera(pub u32);

fn draw_popout(world: &mut World, id: u32) {
    let Some(tab) = world
        .resource::<Popouts>()
        .open
        .iter()
        .find(|p| p.id == id)
        .map(|p| p.tab)
    else {
        return;
    };
    let ctx = {
        let mut q = world.query::<(&PopoutCamera, &mut EguiContext)>();
        let Some((_, mut c)) = q.iter_mut(world).find(|(p, _)| p.0 == id) else {
            return;
        };
        c.get_mut().clone()
    };
    crate::ux::style_secondary(world, &ctx);
    let mut dock = false;
    let mut root = egui::Ui::new(
        ctx.clone(),
        egui::Id::new(("popout_root", id)),
        egui::UiBuilder::new()
            .layer_id(egui::LayerId::background())
            .max_rect(ctx.viewport_rect()),
    );
    use crate::design::{self, space};
    let style = ctx.global_style();
    let s = design::surfaces(&style.visuals);
    let mac = cfg!(target_os = "macos");
    let mut drag = false;
    let mut zoom = false;
    egui::Panel::top(egui::Id::new(("popout_bar", id)))
        .exact_size(36.0)
        .show_separator_line(false)
        .frame(crate::ui::chrome::chrome_frame(&style, false))
        .show(&mut root, |ui| {
            let bar = ui.max_rect();
            let bg = ui.interact(
                bar,
                ui.id().with("popout_drag"),
                egui::Sense::click_and_drag(),
            );
            drag = mac && bg.drag_started();
            zoom = mac && bg.double_clicked();
            // Where it leads: centred, as macOS titles are.
            let look = crate::dock::tab_look(world, tab);
            ui.painter().text(
                bar.center(),
                egui::Align2::CENTER_CENTER,
                format!("{}  {}", look.icon, look.name),
                crate::icons::bold_font(ui.ctx(), design::font::BODY),
                s.text_strong,
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(space::XS);
                if design::button(
                    ui,
                    design::ButtonKind::Secondary,
                    format!("{}  Dock", crate::icons::ARROW_SQUARE_IN),
                )
                .on_hover_text("Return this panel to the main window")
                .clicked()
                {
                    dock = true;
                }
            });
        });
    // The panel as a card on the same gutter as the main window's.
    let g = crate::ui::chrome::GUTTER as f32;
    let outer = root.available_rect_before_wrap();
    root.painter().rect_filled(outer, 0.0, s.chrome);
    let card =
        egui::Rect::from_min_max(outer.min + egui::vec2(g, 0.0), outer.max - egui::vec2(g, g));
    root.painter().rect(
        card,
        egui::CornerRadius::same(design::radius::LG),
        s.panel,
        egui::Stroke::new(1.0, s.border),
        egui::StrokeKind::Inside,
    );
    let inside = card.shrink(space::MD + 1.0);
    let mut content = root.new_child(
        egui::UiBuilder::new()
            .id_salt(("popout_body", tab))
            .max_rect(inside)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    content.set_clip_rect(inside.expand(4.0));
    crate::ui::panel_content(world, &mut content, tab);
    if let Some(w) = world
        .resource::<Popouts>()
        .open
        .iter()
        .find(|p| p.id == id)
        .map(|p| p.window)
        && (drag || zoom)
        && let Some(mut w) = world.get_mut::<Window>(w)
    {
        if drag {
            w.start_drag_move();
        }
        if zoom {
            let k = egui::Id::new(("popout_zoomed", id));
            let to = !ctx.data(|d| d.get_temp::<bool>(k)).unwrap_or(false);
            ctx.data_mut(|d| d.insert_temp(k, to));
            w.set_maximized(to);
        }
    }
    if dock {
        dock_back(world, id);
    }
}

/// Closing a popout window docks its panel back.
fn handle_close(
    mut msgs: MessageReader<WindowCloseRequested>,
    mut commands: Commands,
    popouts: Res<Popouts>,
) {
    for m in msgs.read() {
        if let Some(p) = popouts.open.iter().find(|p| p.window == m.window) {
            let id = p.id;
            commands.queue(move |w: &mut World| dock_back(w, id));
        }
    }
}

pub struct PopoutPlugin;

impl Plugin for PopoutPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Popouts>()
            .add_systems(Update, handle_close);
    }
}
