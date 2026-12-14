//! Docking: every panel is a tab living in one of three docks (left, right,
//! bottom). Drag a tab onto another dock's tab strip to move it there, or
//! use its context menu. Each dock shows its active tab.
//!
//! * `PanelVisibility.hierarchy / inspector / bottom` are the visibility of
//!   the **left / right / bottom docks** (named after their default content).
//! * Setting `PanelVisibility.bottom_tab` (commands, "Open Console"…) focuses
//!   that tab in whichever dock holds it, and shows that dock.
//! * The arrangement is part of layouts ([`crate::layout::Layout::docks`])
//!   and is remembered across restarts (`UxPrefs.docks`).

use crate::state::*;
use bevy::prelude::*;
use bevy_egui::egui::{self, Ui};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum PanelTab {
    Hierarchy,
    Inspector,
    Bottom(BottomTab),
}

impl PanelTab {
    pub fn all() -> Vec<PanelTab> {
        let mut v = vec![PanelTab::Hierarchy, PanelTab::Inspector];
        v.extend(BottomTab::ALL.into_iter().map(PanelTab::Bottom));
        v
    }
    pub fn name(self) -> &'static str {
        match self {
            PanelTab::Hierarchy => "Hierarchy",
            PanelTab::Inspector => "Inspector",
            PanelTab::Bottom(t) => t.name(),
        }
    }
    pub fn from_name(n: &str) -> Option<PanelTab> {
        Self::all().into_iter().find(|t| t.name() == n)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DockSide {
    Left,
    Right,
    Bottom,
}

impl DockSide {
    pub const ALL: [DockSide; 3] = [DockSide::Left, DockSide::Right, DockSide::Bottom];
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct DockArea {
    pub tabs: Vec<PanelTab>,
    pub active: usize,
}

impl DockArea {
    pub fn active_tab(&self) -> Option<PanelTab> {
        self.tabs
            .get(self.active.min(self.tabs.len().saturating_sub(1)))
            .copied()
    }
}

/// Saved form (tab names per dock, active tab names).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct DockSpec {
    pub left: Vec<String>,
    pub right: Vec<String>,
    pub bottom: Vec<String>,
    pub active: Vec<String>,
}

#[derive(Resource, Clone, Debug, PartialEq)]
pub struct Docks {
    pub left: DockArea,
    pub right: DockArea,
    pub bottom: DockArea,
    /// `PanelVisibility.bottom_tab` seen last frame (to react to changes).
    pub last_requested: BottomTab,
}

impl Default for Docks {
    fn default() -> Self {
        Self {
            left: DockArea {
                tabs: vec![PanelTab::Hierarchy],
                active: 0,
            },
            right: DockArea {
                tabs: vec![PanelTab::Inspector],
                active: 0,
            },
            bottom: DockArea {
                tabs: BottomTab::ALL.into_iter().map(PanelTab::Bottom).collect(),
                active: 0,
            },
            last_requested: BottomTab::Assets,
        }
    }
}

impl Docks {
    pub fn area(&self, side: DockSide) -> &DockArea {
        match side {
            DockSide::Left => &self.left,
            DockSide::Right => &self.right,
            DockSide::Bottom => &self.bottom,
        }
    }
    pub fn area_mut(&mut self, side: DockSide) -> &mut DockArea {
        match side {
            DockSide::Left => &mut self.left,
            DockSide::Right => &mut self.right,
            DockSide::Bottom => &mut self.bottom,
        }
    }
    pub fn side_of(&self, tab: PanelTab) -> Option<DockSide> {
        DockSide::ALL
            .into_iter()
            .find(|s| self.area(*s).tabs.contains(&tab))
    }
    /// Make `tab` active in its dock; returns that dock.
    pub fn activate(&mut self, tab: PanelTab) -> Option<DockSide> {
        let side = self.side_of(tab)?;
        let a = self.area_mut(side);
        a.active = a.tabs.iter().position(|t| *t == tab).unwrap_or(0);
        Some(side)
    }
    /// Move `tab` to `to` (appended, made active there).
    pub fn move_tab(&mut self, tab: PanelTab, to: DockSide) {
        if let Some(from) = self.side_of(tab) {
            let a = self.area_mut(from);
            let i = a.tabs.iter().position(|t| *t == tab).unwrap();
            let was_active = a.active_tab() == Some(tab);
            a.tabs.remove(i);
            if i < a.active || (was_active && a.active >= a.tabs.len()) {
                a.active = a.active.saturating_sub(1);
            }
        }
        let a = self.area_mut(to);
        a.tabs.push(tab);
        a.active = a.tabs.len() - 1;
    }
    pub fn to_spec(&self) -> DockSpec {
        let names = |a: &DockArea| a.tabs.iter().map(|t| t.name().to_string()).collect();
        DockSpec {
            left: names(&self.left),
            right: names(&self.right),
            bottom: names(&self.bottom),
            active: DockSide::ALL
                .iter()
                .filter_map(|s| self.area(*s).active_tab())
                .map(|t| t.name().to_string())
                .collect(),
        }
    }
    /// Rebuild from a spec: unknown names are skipped, duplicates dropped,
    /// and tabs the spec doesn't mention go back to their default dock.
    pub fn from_spec(spec: &DockSpec) -> Docks {
        let mut d = Docks {
            left: DockArea::default(),
            right: DockArea::default(),
            bottom: DockArea::default(),
            last_requested: BottomTab::Assets,
        };
        let mut seen = Vec::new();
        for (side, names) in [
            (DockSide::Left, &spec.left),
            (DockSide::Right, &spec.right),
            (DockSide::Bottom, &spec.bottom),
        ] {
            for n in names {
                if let Some(t) = PanelTab::from_name(n).filter(|t| !seen.contains(t)) {
                    seen.push(t);
                    d.area_mut(side).tabs.push(t);
                }
            }
        }
        let default = Docks::default();
        for t in PanelTab::all() {
            if !seen.contains(&t) {
                let side = default.side_of(t).unwrap();
                d.area_mut(side).tabs.push(t);
            }
        }
        for n in &spec.active {
            if let Some(t) = PanelTab::from_name(n) {
                d.activate(t);
            }
        }
        d
    }
}

fn set_dock_visible(world: &mut World, side: DockSide, on: bool) {
    let mut v = world.resource_mut::<PanelVisibility>();
    match side {
        DockSide::Left => v.hierarchy = on,
        DockSide::Right => v.inspector = on,
        DockSide::Bottom => v.bottom = on,
    }
}

pub fn dock_visible(world: &World, side: DockSide) -> bool {
    let v = world.resource::<PanelVisibility>();
    let on = match side {
        DockSide::Left => v.hierarchy,
        DockSide::Right => v.inspector,
        DockSide::Bottom => v.bottom,
    };
    on && !world.resource::<Docks>().area(side).tabs.is_empty()
}

/// React to `PanelVisibility.bottom_tab` requests (once per frame, before drawing).
pub fn sync_requests(world: &mut World) {
    let requested = world.resource::<PanelVisibility>().bottom_tab;
    if world.resource::<Docks>().last_requested == requested {
        return;
    }
    let side = {
        let mut d = world.resource_mut::<Docks>();
        d.last_requested = requested;
        d.activate(PanelTab::Bottom(requested))
    };
    if let Some(side) = side {
        set_dock_visible(world, side, true);
    }
}

/// A tab's look: icon, name, an optional count badge and its tone.
pub struct TabLook {
    pub icon: &'static str,
    pub name: &'static str,
    pub badge: Option<(String, crate::design::Tone)>,
}

pub fn tab_look(world: &World, tab: PanelTab) -> TabLook {
    use crate::design::Tone;
    use crate::icons as i;
    let look = |icon, name| TabLook {
        icon,
        name,
        badge: None,
    };
    match tab {
        PanelTab::Hierarchy => look(i::TREE_STRUCTURE, "Hierarchy"),
        PanelTab::Inspector => look(i::SLIDERS, "Inspector"),
        PanelTab::Bottom(BottomTab::Assets) => look(i::FOLDER, "Assets"),
        PanelTab::Bottom(BottomTab::Console) => {
            let (e, w) = crate::ui::chrome::console_counts(world);
            TabLook {
                icon: i::TERMINAL_WINDOW,
                name: "Console",
                badge: if e > 0 {
                    Some((e.to_string(), Tone::Error))
                } else if w > 0 {
                    Some((w.to_string(), Tone::Warning))
                } else {
                    None
                },
            }
        }
        PanelTab::Bottom(BottomTab::Systems) => look(i::GRAPH, "ECS"),
        PanelTab::Bottom(BottomTab::Debugger) => TabLook {
            icon: i::BUG,
            name: "Debugger",
            badge: (!crate::ops::is_editing(world)).then(|| ("live".to_string(), Tone::Live)),
        },
        PanelTab::Bottom(BottomTab::Components) => look(i::PUZZLE_PIECE, "Components"),
        PanelTab::Bottom(BottomTab::Animation) => look(i::FILM_STRIP, "Animation"),
        PanelTab::Bottom(BottomTab::Profiler) => look(i::CHART_LINE, "Profiler"),
        PanelTab::Bottom(BottomTab::Problems) => {
            let badge = world
                .get_resource::<crate::rust::cargo::CargoTasks>()
                .and_then(|tasks| match (tasks.running(), tasks.problems()) {
                    (Some(_), _) => Some(("…".to_string(), Tone::Info)),
                    (None, Some(r)) if r.count(crate::rust::cargo::Severity::Error) > 0 => Some((
                        r.count(crate::rust::cargo::Severity::Error).to_string(),
                        Tone::Error,
                    )),
                    (None, Some(r)) if r.count(crate::rust::cargo::Severity::Warning) > 0 => {
                        Some((
                            r.count(crate::rust::cargo::Severity::Warning).to_string(),
                            Tone::Warning,
                        ))
                    }
                    _ => None,
                });
            TabLook {
                icon: i::WARNING,
                name: "Problems",
                badge,
            }
        }
    }
}

const TAB_H: f32 = 30.0;

fn tab_text(look: &TabLook, compact: bool) -> String {
    if compact {
        look.icon.to_string()
    } else {
        format!("{}  {}", look.icon, look.name)
    }
}

/// A tab's width (icon-only when `compact`).
fn tab_width(ui: &Ui, look: &TabLook, compact: bool) -> f32 {
    use crate::design;
    let text = ui.painter().layout_no_wrap(
        tab_text(look, compact),
        egui::FontId::proportional(design::font::SMALL + 1.0),
        egui::Color32::WHITE,
    );
    let badge = look.badge.as_ref().map(|(b, _)| {
        ui.painter()
            .layout_no_wrap(
                b.clone(),
                egui::FontId::proportional(design::font::CAPTION),
                egui::Color32::WHITE,
            )
            .size()
            .x
            + 14.0
    });
    text.size().x + badge.unwrap_or(0.0) + 16.0
}

/// One tab: icon + name (+ badge), or the icon alone when the strip is
/// short of room (inactive tabs only; the name is then in the tooltip).
/// Active = strong text; the dock paints the sliding accent underline.
fn tab_widget(ui: &mut Ui, look: &TabLook, active: bool, compact: bool) -> egui::Response {
    use crate::design;
    let s = design::surfaces_of(ui);
    let font = egui::FontId::proportional(design::font::SMALL + 1.0);
    let text = ui
        .painter()
        .layout_no_wrap(tab_text(look, compact), font, s.text);
    let badge = look.badge.as_ref().map(|(b, t)| {
        (
            ui.painter().layout_no_wrap(
                b.clone(),
                egui::FontId::proportional(design::font::CAPTION),
                t.color(),
            ),
            *t,
        )
    });
    let w = tab_width(ui, look, compact);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, TAB_H), egui::Sense::click_and_drag());
    let ht = design::motion::hover(ui.ctx(), resp.id, resp.hovered() && !active);
    let p = ui.painter();
    let fg = if active {
        s.text_strong
    } else {
        s.text_weak.lerp_to_gamma(s.text, ht)
    };
    p.galley_with_override_text_color(
        egui::pos2(rect.left() + 8.0, rect.center().y - text.size().y / 2.0),
        text.clone(),
        fg,
    );
    if let Some((g, t)) = badge {
        let x = rect.left() + 8.0 + text.size().x + 6.0;
        let r = egui::Rect::from_min_size(
            egui::pos2(x, rect.center().y - 8.0),
            egui::vec2(g.size().x + 8.0, 16.0),
        );
        p.rect_filled(
            r,
            egui::CornerRadius::same(design::radius::CORNER),
            t.fill(s.dark),
        );
        p.galley(
            egui::pos2(r.left() + 4.0, r.center().y - g.size().y / 2.0),
            g,
            t.color(),
        );
    }
    resp
}

/// Draw one dock: tab strip (drop zone) + the active tab.
pub fn dock_ui(
    world: &mut World,
    ui: &mut Ui,
    side: DockSide,
    content: &mut dyn FnMut(&mut World, &mut Ui, PanelTab),
) {
    let area = world.resource::<Docks>().area(side).clone();
    let Some(active) = area.active_tab() else {
        return;
    };
    let mut clicked = None;
    let mut moves: Vec<(PanelTab, DockSide)> = Vec::new();
    let mut popouts: Vec<PanelTab> = Vec::new();
    let looks: Vec<TabLook> = area.tabs.iter().map(|t| tab_look(world, *t)).collect();
    let header = egui::Frame::new().inner_margin(egui::Margin {
        left: 2,
        right: 2,
        top: 0,
        bottom: 0,
    });
    // One row, always: when the names don't fit, inactive tabs show their
    // icon alone (the active tab keeps its name), instead of wrapping.
    let full: f32 = area
        .tabs
        .iter()
        .zip(&looks)
        .map(|(_, l)| tab_width(ui, l, false))
        .sum();
    let compact = full > ui.available_width() - 8.0;
    let mut active_rect = None;
    // The strip is the drop zone for tabs dragged from another dock. (Not
    // egui's dnd_drop_zone: it paints a square block behind the tabs.)
    let strip = header.show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            for (tab, look) in area.tabs.iter().zip(looks) {
                let is_active = *tab == active;
                let r = tab_widget(ui, &look, is_active, compact && !is_active);
                if is_active {
                    active_rect = Some(r.rect);
                }
                if r.drag_started() {
                    r.dnd_set_drag_payload(*tab);
                }
                if r.clicked() {
                    clicked = Some(*tab);
                }
                let hint =
                    "Click to show · drag onto another dock's tabs to move · right-click for more";
                let r = if compact && !is_active {
                    r.on_hover_text(format!("{}\n{hint}", look.name))
                } else {
                    r.on_hover_text(hint)
                };
                r.context_menu(|ui| {
                    if ui
                        .button("Pop out to a window")
                        .on_hover_text(
                            "Its own OS window (move it to another monitor); close it to dock back",
                        )
                        .clicked()
                    {
                        popouts.push(*tab);
                        ui.close();
                    }
                    for to in DockSide::ALL {
                        if to != side && ui.button(format!("Move to {to:?} dock")).clicked() {
                            moves.push((*tab, to));
                            ui.close();
                        }
                    }
                });
            }
        });
    });
    let strip_rect = egui::Rect::from_min_max(
        egui::pos2(ui.max_rect().left(), strip.response.rect.top()),
        egui::pos2(ui.max_rect().right(), strip.response.rect.bottom()),
    );
    let foreign = |t: &PanelTab| world.resource::<Docks>().side_of(*t) != Some(side);
    let over = ui.rect_contains_pointer(strip_rect);
    if over && egui::DragAndDrop::payload::<PanelTab>(ui.ctx()).is_some_and(|t| foreign(&t)) {
        let accent = crate::design::Tone::Accent.color();
        let c = egui::CornerRadius {
            nw: crate::design::radius::LG,
            ne: crate::design::radius::LG,
            sw: 0,
            se: 0,
        };
        ui.painter().rect(
            strip_rect,
            c,
            accent.gamma_multiply(0.12),
            egui::Stroke::new(1.0, accent.gamma_multiply(0.6)),
            egui::StrokeKind::Inside,
        );
        if ui.input(|i| i.pointer.any_released())
            && let Some(t) = egui::DragAndDrop::take_payload::<PanelTab>(ui.ctx())
        {
            moves.push((*t, side));
        }
    }
    // Hairline under the tab strip, edge to edge of the card, and the
    // active tab's accent underline, which glides to a newly chosen tab.
    use crate::design::motion;
    let y = ui.cursor().top();
    let full = ui.max_rect();
    ui.painter().hline(
        full.x_range(),
        y,
        egui::Stroke::new(1.0, crate::design::surfaces_of(ui).border),
    );
    let ctx = ui.ctx().clone();
    let dock_id = egui::Id::new(("dock_tabs", side as u8));
    if let Some(r) = active_rect {
        let l = motion::slide(&ctx, dock_id.with("bar_l"), r.left() + 6.0);
        let rr = motion::slide(&ctx, dock_id.with("bar_r"), r.right() - 6.0);
        let bar = egui::Rect::from_min_max(egui::pos2(l, y - 2.0), egui::pos2(rr.max(l + 4.0), y));
        ui.painter().rect_filled(
            bar,
            egui::CornerRadius::same(1),
            crate::design::Tone::Accent.color(),
        );
    }
    // A newly shown tab's content fades in (no movement: panels stay put).
    let prev: Option<PanelTab> = ctx.data(|d| d.get_temp(dock_id.with("active")));
    if prev.is_some_and(|p| p != active) {
        motion::trigger(&ctx, dock_id.with("reveal"));
    }
    ctx.data_mut(|d| d.insert_temp(dock_id.with("active"), active));
    let reveal = motion::progress(&ctx, dock_id.with("reveal"), motion::REVEAL);
    ui.add_space(1.0);
    egui::Frame::new()
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            if reveal < 1.0 {
                ui.multiply_opacity(0.35 + 0.65 * reveal);
            }
            // Exactly the card's inside: content that doesn't fit is cut there
            // instead of pushing the card's border under its neighbour.
            let inside = ui.available_rect_before_wrap();
            let mut body = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt(("dock_body", active))
                    .max_rect(inside)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            body.set_clip_rect(inside.expand(4.0).intersect(ui.clip_rect()));
            content(world, &mut body, active);
            ui.advance_cursor_after_rect(inside);
        });
    if let Some(t) = clicked {
        world.resource_mut::<Docks>().activate(t);
        if let PanelTab::Bottom(b) = t {
            let mut v = world.resource_mut::<PanelVisibility>();
            v.bottom_tab = b;
            world.resource_mut::<Docks>().last_requested = b;
        }
    }
    for (t, to) in moves {
        world.resource_mut::<Docks>().move_tab(t, to);
        set_dock_visible(world, to, true);
    }
    for t in popouts {
        if world.contains_resource::<crate::popout::Popouts>() {
            crate::popout::pop_out(world, t);
        }
    }
}
