//! The interaction kit: native egui versions of patterns from the web's
//! component libraries. Becy has no DOM, so these are ports of the *behaviour*
//! (timing, stacking, dismissal, keyboard handling), drawn with the tokens in
//! [`crate::design`]. docs/milestone-v.md maps each one to its source.
//!
//! Every effect stops when nothing is happening (see [`crate::power`]) and
//! holds still with Reduce motion.

use crate::design::{self, Surfaces, Tone, font, motion, radius, space};
use bevy_egui::egui::{
    self, Color32, CornerRadius, FontId, Margin, Pos2, Rect, Response, RichText, Sense, Stroke,
    StrokeKind, Ui,
};

/// How long a digit takes to roll to its new value.
const ROLL: f32 = 0.32;
/// A drawer's slide.
const DRAWER: f32 = 0.30;

// ================================================================ numbers

/// A whole number whose digits roll to their new value (NumberFlow). For
/// counts that change because of something the user did; not for readouts
/// that change every frame, which would never come to rest.
pub fn number(ui: &mut Ui, id: egui::Id, value: usize, size: f32, color: Color32) -> Response {
    let fid = FontId::proportional(size);
    // One cell width for every digit, so nothing jitters while they roll.
    let digits: Vec<_> = (0..10)
        .map(|d| {
            ui.painter()
                .layout_no_wrap(d.to_string(), fid.clone(), color)
        })
        .collect();
    let cell = digits.iter().map(|g| g.size().x).fold(0.0, f32::max);
    let h = digits[0].size().y;
    let text = value.to_string();
    let w = motion::slide(ui.ctx(), id.with("w"), cell * text.len() as f32);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, h), Sense::hover());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &text));
    if ui.is_rect_visible(rect) {
        let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        for (place, c) in text.chars().rev().enumerate() {
            let d = c.to_digit(10).unwrap_or(0) as f32;
            // Keyed by place from the right: the ones stay the ones.
            let v = ui.ctx().animate_value_with_time(
                id.with(place),
                d,
                if motion::reduced() { 0.0 } else { ROLL },
            );
            let x = rect.right() - cell * (place as f32 + 1.0);
            let low = v.floor().clamp(0.0, 9.0) as usize;
            for (n, g) in [
                (low, &digits[low]),
                ((low + 1).min(9), &digits[(low + 1).min(9)]),
            ] {
                let off = n as f32 - v;
                if off.abs() < 1.0 {
                    let at = egui::pos2(x + (cell - g.size().x) / 2.0, rect.top() + off * h);
                    p.galley_with_override_text_color(
                        at,
                        g.clone(),
                        color.gamma_multiply(1.0 - off.abs() * 0.6),
                    );
                }
            }
        }
    }
    resp
}

// ================================================================ light

/// A soft light that follows the pointer across a card (Aceternity's
/// spotlight). `k` = how lit it is, 0..1.
pub fn spotlight(ui: &Ui, rect: Rect, pointer: Pos2, color: Color32, k: f32) {
    if k <= 0.0 || motion::reduced() {
        return;
    }
    let r = rect.width().max(rect.height()) * 0.85;
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(pointer, color.gamma_multiply(0.22 * k));
    const N: u32 = 40;
    for i in 0..=N {
        let a = i as f32 / N as f32 * std::f32::consts::TAU;
        mesh.colored_vertex(
            pointer + r * egui::vec2(a.cos(), a.sin()),
            Color32::TRANSPARENT,
        );
        if i > 0 {
            mesh.add_triangle(0, i, i + 1);
        }
    }
    ui.painter()
        .with_clip_rect(rect.shrink(1.0).intersect(ui.clip_rect()))
        .add(mesh);
}

/// A dot grid fading out towards the bottom (Magic UI's dot pattern).
pub fn dot_pattern(ui: &Ui, rect: Rect, color: Color32) {
    const GAP: f32 = 14.0;
    let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let mut y = rect.top() + GAP / 2.0;
    while y < rect.bottom() {
        let k = 1.0 - (y - rect.top()) / rect.height();
        let mut x = rect.left() + GAP / 2.0;
        while x < rect.right() {
            p.circle_filled(egui::pos2(x, y), 0.8, color.gamma_multiply(k * k));
            x += GAP;
        }
        y += GAP;
    }
}

/// A light travelling around a border while work runs (Magic UI's border
/// beam). Call only while busy: it asks for frames.
pub fn border_beam(ui: &Ui, rect: Rect, color: Color32) {
    if motion::reduced() {
        return;
    }
    let (w, h) = (rect.width(), rect.height());
    let per = 2.0 * (w + h);
    if per <= 0.0 {
        return;
    }
    let at = |d: f32| {
        let d = d.rem_euclid(per);
        if d < w {
            rect.left_top() + egui::vec2(d, 0.0)
        } else if d < w + h {
            rect.right_top() + egui::vec2(0.0, d - w)
        } else if d < 2.0 * w + h {
            rect.right_bottom() - egui::vec2(d - w - h, 0.0)
        } else {
            rect.left_bottom() - egui::vec2(0.0, d - 2.0 * w - h)
        }
    };
    let head = (ui.input(|i| i.time) * 0.55).fract() as f32 * per;
    let tail = (per * 0.28).min(90.0);
    const N: usize = 18;
    for i in 0..N {
        let (a, b) = (i as f32 / N as f32, (i + 1) as f32 / N as f32);
        ui.painter().line_segment(
            [at(head - tail * a), at(head - tail * b)],
            Stroke::new(1.5, color.gamma_multiply((1.0 - a).powi(2))),
        );
    }
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(33));
}

/// Text with a band of light passing over it: work in progress (Beautiful
/// UI's thinking state).
pub fn shimmer(
    ui: &Ui,
    text: &str,
    size: f32,
    base: Color32,
    lit: Color32,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let n = text.chars().count().max(1) as f32;
    let head = if motion::reduced() {
        -10.0
    } else {
        (ui.input(|i| i.time) * 0.7).fract() as f32 * (n + 12.0) - 6.0
    };
    for (i, c) in text.chars().enumerate() {
        let k = (1.0 - (i as f32 - head).abs() / 4.0).clamp(0.0, 1.0);
        job.append(
            &c.to_string(),
            0.0,
            egui::TextFormat::simple(FontId::proportional(size), base.lerp_to_gamma(lit, k)),
        );
    }
    if !motion::reduced() {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(33));
    }
    job
}

// ================================================================ controls

/// The keyboard focus ring (Radix / Base UI focus-visible).
pub fn focus_visible(ui: &Ui, resp: &Response, rect: Rect) {
    if resp.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(2.0),
            CornerRadius::same(radius::CORNER + 2),
            Stroke::new(1.5, Tone::Accent.color()),
            StrokeKind::Outside,
        );
    }
}

/// One choice of a few, as a segmented control whose thumb glides to the
/// choice (21st.dev's animated tabs on Base UI's toggle group). The arrow keys
/// move it while focused.
pub fn segmented<T: Copy + PartialEq>(
    ui: &mut Ui,
    id: egui::Id,
    value: &mut T,
    options: &[(T, &str)],
) -> bool {
    let s = design::surfaces_of(ui);
    let fid = FontId::proportional(font::SMALL + 0.5);
    let cell = options
        .iter()
        .map(|(_, l)| {
            ui.painter()
                .layout_no_wrap(l.to_string(), fid.clone(), s.text)
                .size()
                .x
        })
        .fold(0.0, f32::max)
        + 24.0;
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(cell * options.len() as f32 + 4.0, 26.0),
        Sense::hover(),
    );
    ui.painter().rect(
        rect,
        CornerRadius::same(radius::CORNER),
        s.sunken,
        Stroke::new(1.0, s.border),
        StrokeKind::Inside,
    );
    let inner = rect.shrink(2.0);
    let cur = options.iter().position(|(v, _)| v == value);
    if let Some(i) = cur {
        // Relative to the control, so moving the panel doesn't animate it.
        let x = inner.left() + motion::slide(ui.ctx(), id, cell * i as f32);
        let thumb =
            Rect::from_min_size(egui::pos2(x, inner.top()), egui::vec2(cell, inner.height()));
        ui.painter().rect(
            thumb,
            CornerRadius::same(radius::CORNER - 1),
            if s.dark { s.border_strong } else { s.panel },
            Stroke::new(1.0, s.border_strong),
            StrokeKind::Inside,
        );
    }
    let mut pick = None;
    for (i, (_, label)) in options.iter().enumerate() {
        let r = Rect::from_min_size(
            egui::pos2(inner.left() + cell * i as f32, inner.top()),
            egui::vec2(cell, inner.height()),
        );
        let resp = ui.interact(r, id.with(i), Sense::click());
        resp.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, cur == Some(i), *label)
        });
        let ht = motion::hover(ui.ctx(), resp.id, resp.hovered());
        let fg = if cur == Some(i) {
            s.text_strong
        } else {
            s.text_weak.lerp_to_gamma(s.text_strong, ht)
        };
        ui.painter().text(
            r.center(),
            egui::Align2::CENTER_CENTER,
            label,
            fid.clone(),
            fg,
        );
        focus_visible(ui, &resp, r);
        if resp.clicked() {
            pick = Some(i);
        }
        if resp.has_focus() {
            let step = ui.input(|x| {
                x.key_pressed(egui::Key::ArrowRight) as i32
                    - x.key_pressed(egui::Key::ArrowLeft) as i32
            });
            let to = i as i32 + step;
            if step != 0 && to >= 0 && (to as usize) < options.len() {
                pick = Some(to as usize);
                ui.memory_mut(|m| m.request_focus(id.with(to as usize)));
            }
        }
    }
    match pick {
        Some(i) if options[i].0 != *value => {
            *value = options[i].0;
            true
        }
        _ => false,
    }
}

/// A setting: name and one line of explanation, with a switch on the right
/// (shadcn's field). Clicking anywhere on the row flips it.
pub fn switch_row(ui: &mut Ui, label: &str, desc: &str, on: &mut bool) -> bool {
    let s = design::surfaces_of(ui);
    let before = *on;
    ui.horizontal(|ui| {
        let w = ui.available_width() - 44.0;
        let col = ui.allocate_ui_with_layout(
            egui::vec2(w, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_width(w);
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.add(
                    egui::Label::new(RichText::new(label).color(s.text_strong)).selectable(false),
                );
                if !desc.is_empty() {
                    ui.add(
                        egui::Label::new(RichText::new(desc).size(font::SMALL).color(s.text_weak))
                            .selectable(false),
                    );
                }
            },
        );
        let text = ui.interact(
            col.response.rect,
            ui.id().with(("switch_row", label)),
            Sense::CLICK,
        );
        if text.clicked() {
            *on = !*on;
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let r = design::toggle(ui, on);
            r.widget_info(|| {
                egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, *on, label)
            });
        });
    });
    ui.add_space(space::XS);
    *on != before
}

// ================================================================ drawer

/// A panel that slides in from the window's right edge (Vaul). It doesn't
/// dim or block the editor, so a setting's effect is visible as it changes.
/// Closed by its close light, Escape, or dragging its handle to the right. `inset` leaves
/// room for another drawer.
pub fn drawer(
    ctx: &egui::Context,
    name: &str,
    title: &str,
    open: &mut bool,
    width: f32,
    inset: f32,
    escape: bool,
    add: impl FnOnce(&mut Ui),
) {
    let id = egui::Id::new(("drawer", name));
    let t = ctx.animate_bool_with_time(
        id.with("t"),
        *open,
        if motion::reduced() { 0.0 } else { DRAWER },
    );
    let drag_id = id.with("drag");
    if t <= 0.0 {
        ctx.data_mut(|d| d.remove::<f32>(drag_id));
        return;
    }
    // Same curve both ways, read from the end that is moving.
    let k = if *open {
        motion::ease_out(t)
    } else {
        t.powi(3)
    };
    let dragged: f32 = ctx.data(|d| d.get_temp(drag_id)).unwrap_or(0.0);
    let held = ctx.dragged_id() == Some(id.with("handle"));
    let pull = ctx.animate_value_with_time(
        id.with("pull"),
        dragged,
        if held || motion::reduced() { 0.0 } else { 0.18 },
    );
    let full = ctx.content_rect();
    let width = width.min(full.width() - 40.0);
    let gap = space::MD;
    // Level with the workspace, so the header and menu row stay reachable.
    let top = crate::guide::anchor_rect(ctx, crate::guide::anchors::VIEWPORT)
        .map(|r| r.top())
        .unwrap_or(full.top() + design::size::TOP_BAR + space::XS);
    let edge = crate::ui::chrome::GUTTER as f32;
    let bottom = full.bottom() - design::size::STATUS_BAR - space::XS;
    let height = (bottom - top).max(160.0);
    let x = full.right() - width - edge - inset + (1.0 - k) * (width + gap + inset) + pull;
    egui::Area::new(id)
        .order(egui::Order::Middle)
        .constrain(false)
        .fixed_pos(egui::pos2(x, top))
        .show(ctx, |ui| {
            let s = design::surfaces_of(ui);
            crate::ui::window::frame(ui.visuals()).show(ui, |ui| {
                ui.set_width(width - 2.0);
                ui.set_height(height - 2.0);
                ui.spacing_mut().item_spacing.y = 0.0;
                let (bar, _) = ui.allocate_exact_size(
                    egui::vec2(width - 2.0, crate::ui::window::BAR),
                    Sense::hover(),
                );
                let front = ui.ctx().top_layer_id() == Some(ui.layer_id());
                if crate::ui::window::title_bar(
                    ui,
                    id,
                    bar,
                    title,
                    front,
                    false,
                    crate::ui::window::Lights::CLOSE,
                )
                .is_some()
                    || (front
                        && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::W)))
                {
                    *open = false;
                }
                egui::Frame::new()
                    .inner_margin(Margin::symmetric(24, 16))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = space::XS + 1.0;
                        add(ui);
                    });
            });
            // The grab handle, down the left edge.
            let outer = Rect::from_min_size(egui::pos2(x, top), egui::vec2(width, height));
            let grab = Rect::from_min_max(
                outer.left_top() + egui::vec2(0.0, crate::ui::window::BAR),
                outer.left_bottom() + egui::vec2(16.0, 0.0),
            );
            let h = ui.interact(grab, id.with("handle"), Sense::drag());
            let ht = motion::hover(ui.ctx(), h.id, h.hovered() || h.dragged());
            let bar = Rect::from_center_size(
                egui::pos2(grab.left() + 9.0, grab.center().y),
                egui::vec2(4.0, 40.0),
            );
            ui.painter().rect_filled(
                bar,
                CornerRadius::same(2),
                s.border_strong.lerp_to_gamma(s.text_weak, ht),
            );
            if h.hovered() || h.dragged() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            }
            if h.dragged() {
                // Pulling the wrong way resists.
                let d = dragged + h.drag_delta().x;
                ui.data_mut(|m| m.insert_temp(drag_id, d.max(-12.0)));
            }
            if h.drag_stopped() {
                let flick = ui.input(|i| i.pointer.velocity().x) > 500.0;
                if dragged > width * 0.3 || (flick && dragged > 8.0) {
                    *open = false;
                } else {
                    ui.data_mut(|m| m.insert_temp(drag_id, 0.0f32));
                }
            }
        });
    if *open
        && escape
        && ctx.input(|i| i.key_pressed(egui::Key::Escape))
        && ctx.memory(|m| m.focused().is_none())
    {
        *open = false;
    }
    if t < 1.0 {
        ctx.request_repaint();
    }
}

/// A miniature of the editor in a theme's colours, for picking it.
pub fn theme_card(
    ui: &mut Ui,
    label: &str,
    v: &egui::Visuals,
    accent: Color32,
    selected: bool,
) -> Response {
    let s = design::surfaces_of(ui);
    let t: Surfaces = design::surfaces(v);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(108.0, 92.0), Sense::click());
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, selected, label)
    });
    let ht = motion::hover(ui.ctx(), resp.id, resp.hovered());
    let c = CornerRadius::same(radius::CORNER);
    let pic = Rect::from_min_size(rect.min, egui::vec2(rect.width(), 70.0));
    let p = ui.painter();
    p.rect_filled(pic, c, t.chrome);
    let block = |a: f32, b: f32, w: f32, h: f32, col: Color32| {
        p.rect_filled(
            Rect::from_min_size(pic.min + egui::vec2(a, b), egui::vec2(w, h)),
            CornerRadius::same(2),
            col,
        );
    };
    block(5.0, 12.0, 24.0, 53.0, t.panel);
    block(32.0, 12.0, 44.0, 34.0, t.sunken);
    block(32.0, 49.0, 44.0, 16.0, t.panel);
    block(79.0, 12.0, 24.0, 53.0, t.panel);
    block(48.0, 4.0, 14.0, 5.0, crate::theme::palette().success);
    for i in 0..4 {
        block(
            8.0,
            17.0 + 9.0 * i as f32,
            if i % 2 == 0 { 18.0 } else { 13.0 },
            3.0,
            if i == 1 { accent } else { t.border_strong },
        );
        block(82.0, 17.0 + 9.0 * i as f32, 18.0, 3.0, t.border_strong);
    }
    let edge = if selected {
        Stroke::new(2.0, Tone::Accent.color())
    } else {
        Stroke::new(1.0, s.border.lerp_to_gamma(s.text_weak, ht))
    };
    p.rect_stroke(pic, c, edge, StrokeKind::Inside);
    let name = if selected {
        format!("{}  {label}", crate::icons::CHECK)
    } else {
        label.to_string()
    };
    p.text(
        egui::pos2(rect.center().x, rect.bottom() - 10.0),
        egui::Align2::CENTER_CENTER,
        name,
        FontId::proportional(font::SMALL + 0.5),
        if selected { s.text_strong } else { s.text },
    );
    focus_visible(ui, &resp, pic);
    resp
}
