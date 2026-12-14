//! Toasts (Sonner): results that need attention or offer a next step, stacked
//! in the viewport's corner. Routine confirmations stay in the status bar
//! ([`crate::feedback`]); a toast is for a problem, a finished background
//! task, or something you may want to take back.
//!
//! The newest is in front; hovering spreads the stack and stops the clock;
//! drag one to the right, or click ✕, to dismiss it.

use crate::design::{self, Tone, font, motion, radius, space};
use crate::state::*;
use bevy::prelude::*;
use bevy_egui::egui::{self, CornerRadius, FontId, Rect, Sense, Stroke, StrokeKind};

/// What a toast's button does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastAction {
    /// Undo the step the history was at. The toast leaves as soon as the
    /// history moves on, so it can never undo something else.
    Undo {
        revision: u64,
    },
    Console,
    Problems,
}

impl ToastAction {
    fn label(self) -> &'static str {
        match self {
            ToastAction::Undo { .. } => "Undo",
            ToastAction::Console => "Open Console",
            ToastAction::Problems => "View Problems",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Toast {
    pub id: u64,
    pub tone: Tone,
    pub icon: &'static str,
    pub text: String,
    pub action: Option<ToastAction>,
    /// The same message again raises this instead of stacking a copy.
    pub count: u32,
    /// Seconds left on screen.
    left: f64,
    leaving: Option<f64>,
}

#[derive(Resource, Default)]
pub struct Toasts {
    pub list: Vec<Toast>,
    next: u64,
    last_t: Option<f64>,
}

const MAX: usize = 4;
/// How many show while the stack is closed.
const PEEK: usize = 3;
const W: f32 = 348.0;
const H: f32 = 48.0;
const EXIT: f64 = 0.2;

fn life(tone: Tone) -> f64 {
    match tone {
        Tone::Error => 9.0,
        Tone::Warning => 7.0,
        _ => 5.0,
    }
}

/// Show a toast (or count up one that already says this).
pub fn push(
    world: &mut World,
    tone: Tone,
    icon: &'static str,
    text: impl Into<String>,
    action: Option<ToastAction>,
) {
    let text = text.into();
    let Some(mut t) = world.get_resource_mut::<Toasts>() else {
        return;
    };
    if let Some(same) = t
        .list
        .iter_mut()
        .find(|x| x.leaving.is_none() && x.text == text && x.tone == tone)
    {
        same.count += 1;
        same.left = life(tone);
        same.action = action;
        return;
    }
    let id = t.next;
    t.next += 1;
    t.list.push(Toast {
        id,
        tone,
        icon,
        text,
        action,
        count: 1,
        left: life(tone),
        leaving: None,
    });
    let extra = t
        .list
        .iter()
        .filter(|x| x.leaving.is_none())
        .count()
        .saturating_sub(MAX);
    for old in t
        .list
        .iter_mut()
        .filter(|x| x.leaving.is_none())
        .take(extra)
    {
        old.leaving = Some(0.0);
    }
}

/// Advance the clock by `dt`. `hovered` stops it, as does a hovered stack.
pub fn tick(world: &mut World, dt: f64, hovered: bool) {
    let revision = world
        .get_resource::<crate::history::EditorHistory>()
        .map(|h| h.revision);
    let Some(mut t) = world.get_resource_mut::<Toasts>() else {
        return;
    };
    for x in &mut t.list {
        if let Some(l) = &mut x.leaving {
            *l += dt;
            continue;
        }
        if let Some(ToastAction::Undo { revision: r }) = x.action
            && revision != Some(r)
        {
            x.leaving = Some(0.0);
            continue;
        }
        if !hovered {
            x.left -= dt;
            if x.left <= 0.0 {
                x.leaving = Some(0.0);
            }
        }
    }
    let exit = if motion::reduced() { 0.0 } else { EXIT };
    t.list.retain(|x| x.leaving.is_none_or(|l| l < exit));
}

fn run(world: &mut World, a: ToastAction) {
    let tab = match a {
        ToastAction::Undo { revision } => {
            if world.resource::<crate::history::EditorHistory>().revision == revision {
                crate::history::undo(world);
            }
            return;
        }
        ToastAction::Console => BottomTab::Console,
        ToastAction::Problems => BottomTab::Problems,
    };
    let mut v = world.resource_mut::<PanelVisibility>();
    v.bottom = true;
    v.bottom_tab = tab;
}

pub fn show(world: &mut World, ctx: &egui::Context, viewport: Rect) {
    let now = ctx.input(|i| i.time);
    let dt = {
        let Some(mut t) = world.get_resource_mut::<Toasts>() else {
            return;
        };
        let dt = t.last_t.map(|l| (now - l).clamp(0.0, 1.0)).unwrap_or(0.0);
        t.last_t = Some(now);
        dt
    };
    let hover_id = egui::Id::new("toasts_hovered");
    let hovered = ctx.data(|d| d.get_temp::<bool>(hover_id)).unwrap_or(false);
    tick(world, dt, hovered);
    let list = world.resource::<Toasts>().list.clone();
    if list.is_empty() {
        ctx.data_mut(|d| d.insert_temp(hover_id, false));
        return;
    }
    let spread = ctx.animate_bool_with_time(
        egui::Id::new("toasts_spread"),
        hovered,
        if motion::reduced() {
            0.0
        } else {
            motion::SLIDE
        },
    );
    let e = motion::ease_out(spread);
    let n = list.len();
    let shown = list.len().min(MAX);
    let closed_h = H + 10.0 * (shown.min(PEEK) - 1) as f32;
    let open_h = H * shown as f32 + space::MD * (shown - 1) as f32;
    let size = egui::vec2(
        W.min(viewport.width() - 24.0),
        egui::lerp(closed_h..=open_h, e),
    );
    let mut acted = None;
    let mut dismiss = None;
    let area = egui::Area::new(egui::Id::new("becy_toasts"))
        .order(egui::Order::Foreground)
        .constrain(false)
        .fixed_pos(viewport.right_bottom() - size - egui::vec2(12.0, 12.0))
        .show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            let s = design::surfaces_of(ui);
            for (i, t) in list.iter().enumerate() {
                let depth = (n - 1 - i) as f32;
                let id = egui::Id::new(("toast", t.id));
                // Closed: peeking out behind the front one, a little narrower
                // each. Open: a column.
                let y = egui::lerp(
                    -(depth.min(PEEK as f32 - 1.0) * 10.0)..=-(depth * (H + space::MD)),
                    e,
                );
                let y = motion::slide(ui.ctx(), id.with("y"), y.round());
                let inset = (1.0 - e) * depth.min(PEEK as f32) * 10.0;
                let enter = {
                    if motion::since(ui.ctx(), id).is_none() {
                        motion::trigger(ui.ctx(), id);
                    }
                    motion::progress(ui.ctx(), id, 0.30)
                };
                let exit = t
                    .leaving
                    .map(|l| (l / EXIT).clamp(0.0, 1.0) as f32)
                    .unwrap_or(0.0);
                let drag: f32 = ui.data(|d| d.get_temp(id.with("drag"))).unwrap_or(0.0);
                let hidden = (1.0 - e) * if depth >= PEEK as f32 { 1.0 } else { 0.0 };
                let alpha =
                    enter * (1.0 - exit) * (1.0 - hidden) * (1.0 - (drag / W).clamp(0.0, 1.0));
                if alpha <= 0.01 {
                    continue;
                }
                let r = Rect::from_min_max(
                    egui::pos2(rect.left() + inset, rect.bottom() - H),
                    egui::pos2(rect.right() - inset, rect.bottom()),
                )
                .translate(egui::vec2(drag + exit * 24.0, y + (1.0 - enter) * 24.0));
                // Before its children, so the buttons are on top of it.
                let body = ui.interact(r, id.with("body"), Sense::drag());
                let mut p = ui.painter().clone();
                p.multiply_opacity(alpha);
                let c = CornerRadius::same(radius::CORNER + 4);
                p.add(design::Elevation::Floating.shadow(s.dark).as_shape(r, c));
                p.rect(
                    r,
                    c,
                    ui.visuals().window_fill,
                    Stroke::new(1.0, s.border_strong),
                    StrokeKind::Inside,
                );
                // Only the front one is readable while the stack is closed.
                let content = if depth == 0.0 { 1.0 } else { e };
                p.multiply_opacity(content);
                if content > 0.01 {
                    let color = if t.tone == Tone::Neutral {
                        s.text
                    } else {
                        t.tone.color()
                    };
                    p.text(
                        egui::pos2(r.left() + 16.0, r.center().y),
                        egui::Align2::LEFT_CENTER,
                        t.icon,
                        FontId::proportional(font::HEADING),
                        color,
                    );
                    let close = Rect::from_center_size(
                        egui::pos2(r.right() - 18.0, r.center().y),
                        egui::vec2(22.0, 22.0),
                    );
                    let x = ui.interact(close, id.with("close"), Sense::click());
                    let xt = motion::hover(ui.ctx(), x.id, x.hovered());
                    p.rect_filled(
                        close,
                        CornerRadius::same(radius::CORNER),
                        s.border.gamma_multiply(xt),
                    );
                    p.text(
                        close.center(),
                        egui::Align2::CENTER_CENTER,
                        crate::icons::X,
                        FontId::proportional(font::SMALL),
                        s.text_weak.lerp_to_gamma(s.text_strong, xt),
                    );
                    crate::ui::kit::focus_visible(ui, &x, close);
                    if x.on_hover_text("Dismiss").clicked() {
                        dismiss = Some(t.id);
                    }
                    let mut right = close.left() - 6.0;
                    if let Some(a) = t.action {
                        let g = p.layout_no_wrap(
                            a.label().into(),
                            FontId::proportional(font::SMALL + 0.5),
                            s.panel,
                        );
                        let b = Rect::from_min_max(
                            egui::pos2(right - g.size().x - 18.0, r.center().y - 12.0),
                            egui::pos2(right, r.center().y + 12.0),
                        );
                        let resp = ui.interact(b, id.with("action"), Sense::click());
                        resp.widget_info(|| {
                            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, a.label())
                        });
                        let ht = motion::hover(ui.ctx(), resp.id, resp.hovered());
                        p.rect_filled(
                            b,
                            CornerRadius::same(radius::CORNER),
                            s.text_strong.gamma_multiply(0.88 + 0.12 * ht),
                        );
                        p.galley_with_override_text_color(b.center() - g.size() / 2.0, g, s.panel);
                        crate::ui::kit::focus_visible(ui, &resp, b);
                        if resp.clicked() {
                            acted = Some((t.id, a));
                        }
                        right = b.left() - 8.0;
                    }
                    let text = if t.count > 1 {
                        format!("{}  ×{}", t.text, t.count)
                    } else {
                        t.text.clone()
                    };
                    let mut job = egui::text::LayoutJob::simple(
                        text,
                        FontId::proportional(font::BODY),
                        s.text_strong,
                        right - r.left() - 44.0,
                    );
                    job.wrap.max_rows = 2;
                    let g = p.layout_job(job);
                    let cut = g.elided;
                    p.galley(
                        egui::pos2(r.left() + 44.0, r.center().y - g.size().y / 2.0),
                        g,
                        s.text_strong,
                    );
                    if cut {
                        body.clone().on_hover_text(&t.text);
                    }
                }
                if body.dragged() {
                    // Read first: the delta needs the lock `data_mut` holds.
                    let to = (drag + body.drag_delta().x).max(0.0);
                    ui.data_mut(|d| d.insert_temp(id.with("drag"), to));
                }
                if body.drag_stopped() {
                    if drag > 70.0 || (drag > 8.0 && ui.input(|i| i.pointer.velocity().x) > 500.0) {
                        dismiss = Some(t.id);
                    } else {
                        ui.data_mut(|d| d.insert_temp(id.with("drag"), 0.0f32));
                    }
                }
            }
            ui.rect_contains_pointer(rect)
        });
    ctx.data_mut(|d| d.insert_temp(hover_id, area.inner));
    if let Some((id, a)) = acted {
        dismiss = Some(id);
        run(world, a);
    }
    if let Some(id) = dismiss
        && let Some(t) = world
            .resource_mut::<Toasts>()
            .list
            .iter_mut()
            .find(|t| t.id == id)
        && t.leaving.is_none()
    {
        t.leaving = Some(0.0);
    }
    let busy = list.iter().any(|t| t.leaving.is_some());
    ctx.request_repaint_after(std::time::Duration::from_millis(if busy {
        16
    } else {
        200
    }));
}
