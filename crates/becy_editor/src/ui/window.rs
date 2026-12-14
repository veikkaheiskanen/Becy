//! Windows inside the editor: one macOS-style frame for all of them. A
//! title bar with the traffic lights (close, minimise, zoom) on the left and
//! the title in the middle, a large soft shadow, and grey lights while
//! another window is in front.
//!
//! * [`MacWindow`]: a floating window. Drag the title bar to move it,
//!   double-click it to zoom; minimise rolls it up into its title bar, zoom
//!   fills the workspace and goes back. ⌘W / Ctrl+W closes the front one.
//! * [`dialog`]: a modal with the same frame. Lights that don't apply are
//!   grey, as on macOS.
//! * [`title_bar`]: the bar itself, for other surfaces (drawers, Welcome).

use crate::design::{self, Tone, motion, radius, space};
use bevy_egui::egui::{self, Color32, CornerRadius, Rect, Sense, Stroke, StrokeKind, Ui};

/// Title bar height.
pub const BAR: f32 = 32.0;
/// Space a window keeps around its content.
pub const PAD: f32 = space::XL;
const LIGHT: f32 = 12.0;
const LIGHT_GAP: f32 = 8.0;
const LIGHT_X: f32 = 12.0;
/// The lights' share of each end of the bar (the title stays centred between).
const SIDE: f32 = 2.0 * LIGHT_X + 3.0 * LIGHT + 2.0 * LIGHT_GAP;

/// A traffic light.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Light {
    Close,
    Minimise,
    Zoom,
}

impl Light {
    const ALL: [Light; 3] = [Light::Close, Light::Minimise, Light::Zoom];
    fn color(self) -> Color32 {
        match self {
            Light::Close => Color32::from_rgb(255, 95, 87),
            Light::Minimise => Color32::from_rgb(254, 188, 46),
            Light::Zoom => Color32::from_rgb(40, 200, 64),
        }
    }
    fn label(self) -> &'static str {
        match self {
            Light::Close => "Close",
            Light::Minimise => "Minimise",
            Light::Zoom => "Zoom",
        }
    }
    /// Where this light is in a title bar.
    pub fn rect(self, bar: Rect) -> Rect {
        let i = Light::ALL.iter().position(|l| *l == self).unwrap_or(0) as f32;
        Rect::from_center_size(
            egui::pos2(
                bar.left() + LIGHT_X + LIGHT / 2.0 + i * (LIGHT + LIGHT_GAP),
                bar.center().y,
            ),
            egui::Vec2::splat(LIGHT),
        )
    }
}

/// Which lights work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lights {
    pub close: bool,
    pub minimise: bool,
    pub zoom: bool,
}

impl Lights {
    pub const ALL: Lights = Lights {
        close: true,
        minimise: true,
        zoom: true,
    };
    pub const CLOSE: Lights = Lights {
        close: true,
        minimise: false,
        zoom: false,
    };
    pub const NONE: Lights = Lights {
        close: false,
        minimise: false,
        zoom: false,
    };
    fn has(self, l: Light) -> bool {
        match l {
            Light::Close => self.close,
            Light::Minimise => self.minimise,
            Light::Zoom => self.zoom,
        }
    }
}

/// The frame every window has.
pub fn frame(visuals: &egui::Visuals) -> egui::Frame {
    let s = design::surfaces(visuals);
    egui::Frame::new()
        .fill(visuals.window_fill)
        .stroke(Stroke::new(1.0, s.border_strong))
        .corner_radius(CornerRadius::same(radius::WINDOW))
        .shadow(design::Elevation::Overlay.shadow(s.dark))
}

/// Draw a title bar in `bar` and report the light clicked. `rolled`: nothing
/// below it (all four corners are round). `front`: the window has the focus.
pub fn title_bar(
    ui: &mut Ui,
    id: egui::Id,
    bar: Rect,
    title: &str,
    front: bool,
    rolled: bool,
    lights: Lights,
) -> Option<Light> {
    let s = design::surfaces_of(ui);
    let r = radius::WINDOW - 1;
    let corners = if rolled {
        CornerRadius::same(r)
    } else {
        CornerRadius {
            nw: r,
            ne: r,
            sw: 0,
            se: 0,
        }
    };
    let p = ui.painter();
    let fill = if s.dark {
        crate::theme::blend(
            ui.visuals().window_fill,
            Color32::WHITE,
            if front { 0.055 } else { 0.02 },
        )
    } else {
        crate::theme::blend(
            ui.visuals().window_fill,
            Color32::BLACK,
            if front { 0.055 } else { 0.025 },
        )
    };
    p.rect_filled(bar, corners, fill);
    if !rolled {
        p.hline(
            bar.x_range(),
            bar.bottom() - 0.5,
            Stroke::new(1.0, s.border),
        );
    }
    // The title, centred on the window and kept off the lights.
    let font = crate::icons::bold_font(ui.ctx(), design::font::BODY);
    let color = if front { s.text_strong } else { s.text_weak };
    let mut job = egui::text::LayoutJob::simple_singleline(title.to_string(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width((bar.width() - 2.0 * SIDE).max(24.0));
    let g = p.layout_job(job);
    p.galley(bar.center() - g.size() / 2.0, g, color);
    // The signs show on all three lights when the pointer is over any.
    let group = Light::Close
        .rect(bar)
        .union(Light::Zoom.rect(bar))
        .expand(4.0);
    let over = ui.rect_contains_pointer(group);
    let mut clicked = None;
    for l in Light::ALL {
        let rect = l.rect(bar);
        let on = lights.has(l);
        if on {
            let resp = ui.interact(
                rect.expand2(egui::vec2(LIGHT_GAP / 2.0, 6.0)),
                id.with(("light", l.label())),
                Sense::click(),
            );
            resp.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, l.label())
            });
            let focused = resp.has_focus();
            let down = resp.is_pointer_button_down_on();
            let resp = resp.on_hover_text(match l {
                Light::Close => {
                    if cfg!(target_os = "macos") {
                        "Close (⌘W)"
                    } else {
                        "Close (Ctrl+W)"
                    }
                }
                _ => l.label(),
            });
            if resp.clicked() {
                clicked = Some(l);
            }
            let mut c = if front || over {
                l.color()
            } else {
                s.border_strong
            };
            if down {
                c = crate::theme::blend(c, Color32::BLACK, 0.25);
            }
            let p = ui.painter();
            p.circle(
                rect.center(),
                LIGHT / 2.0,
                c,
                Stroke::new(0.5, crate::theme::blend(c, Color32::BLACK, 0.22)),
            );
            if over || focused {
                let ink = Stroke::new(1.2, crate::theme::blend(l.color(), Color32::BLACK, 0.62));
                let (o, k) = (rect.center(), 2.6);
                match l {
                    Light::Close => {
                        p.line_segment(
                            [o + egui::vec2(-k, -k) * 0.9, o + egui::vec2(k, k) * 0.9],
                            ink,
                        );
                        p.line_segment(
                            [o + egui::vec2(k, -k) * 0.9, o + egui::vec2(-k, k) * 0.9],
                            ink,
                        );
                    }
                    Light::Minimise => {
                        p.line_segment(
                            [o - egui::vec2(k + 0.6, 0.0), o + egui::vec2(k + 0.6, 0.0)],
                            ink,
                        );
                    }
                    Light::Zoom => {
                        p.line_segment(
                            [o - egui::vec2(k + 0.4, 0.0), o + egui::vec2(k + 0.4, 0.0)],
                            ink,
                        );
                        p.line_segment(
                            [o - egui::vec2(0.0, k + 0.4), o + egui::vec2(0.0, k + 0.4)],
                            ink,
                        );
                    }
                }
            }
            if focused {
                p.circle_stroke(
                    rect.center(),
                    LIGHT / 2.0 + 2.0,
                    Stroke::new(1.5, Tone::Accent.color()),
                );
            }
        } else {
            ui.painter().circle_filled(
                rect.center(),
                LIGHT / 2.0,
                s.border_strong.gamma_multiply(0.7),
            );
        }
    }
    clicked
}

/// The part of the window windows live in: below the header, above the
/// status bar.
pub fn workspace(ctx: &egui::Context) -> Rect {
    let full = ctx.content_rect();
    let top = crate::guide::anchor_rect(ctx, crate::guide::anchors::VIEWPORT)
        .map(|r| r.top())
        .unwrap_or(full.top() + design::size::TOP_BAR + space::XS);
    let g = crate::ui::chrome::GUTTER as f32;
    Rect::from_min_max(
        egui::pos2(full.left() + g, top.min(full.bottom() - 80.0)),
        egui::pos2(
            full.right() - g,
            full.bottom() - design::size::STATUS_BAR - space::XS,
        ),
    )
}

/// A floating window with the macOS frame.
pub struct MacWindow<'a> {
    id: egui::Id,
    title: &'a str,
    size: egui::Vec2,
    resizable: bool,
    scroll: bool,
    pad: f32,
}

impl<'a> MacWindow<'a> {
    pub fn new(id: impl std::hash::Hash + std::fmt::Debug, title: &'a str) -> Self {
        Self {
            id: egui::Id::new(id),
            title,
            size: egui::vec2(520.0, 420.0),
            resizable: true,
            scroll: false,
            pad: PAD,
        }
    }
    /// The size it opens at (smaller if the workspace is).
    pub fn size(mut self, w: f32, h: f32) -> Self {
        self.size = egui::vec2(w, h);
        self
    }
    /// As tall as its content; no resizing or zooming.
    pub fn fixed(mut self) -> Self {
        self.resizable = false;
        self
    }
    /// Scroll the whole content (windows without a scroll area of their own).
    pub fn scroll(mut self) -> Self {
        self.scroll = true;
        self
    }
    /// Space around the content (0 for canvases).
    pub fn pad(mut self, pad: f32) -> Self {
        self.pad = pad;
        self
    }

    pub fn show(self, ctx: &egui::Context, open: &mut bool, add: impl FnOnce(&mut Ui)) {
        let id = self.id;
        let work = workspace(ctx);
        let zoom_id = id.with("zoomed_from");
        let restore_id = id.with("restore_to");
        let mut zoomed: Option<Rect> = ctx.data(|d| d.get_temp(zoom_id));
        let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(
            ctx,
            id.with("collapsing"),
            true,
        );
        let rolled = !state.is_open();
        let visuals = ctx.global_style().visuals.clone();
        // egui's own bar moves the window and stays empty; ours is drawn over
        // it. Its text keeps the window's accessible name.
        let text_h =
            ctx.fonts_mut(|f| f.row_height(&egui::FontId::proportional(design::font::BODY)));
        let bar_margin = egui::Margin {
            left: SIDE as i8,
            right: SIDE as i8,
            top: ((BAR - text_h) / 2.0).floor() as i8,
            bottom: (BAR - text_h - ((BAR - text_h) / 2.0).floor()).ceil() as i8,
        };
        let size = self
            .size
            .min(work.size() - egui::vec2(24.0, 24.0))
            .max(egui::vec2(240.0, 120.0));
        // Windows cascade instead of opening exactly on top of each other.
        let step = (id.value() % 4) as f32 * 22.0 - 33.0;
        let mut w = egui::Window::new(
            egui::RichText::new(self.title)
                .size(design::font::BODY)
                .color(Color32::TRANSPARENT),
        )
        .id(id)
        .collapsible(false)
        .frame(frame(&visuals).inner_margin(egui::Margin::same(self.pad as i8)))
        .title_frame(
            egui::Frame::new()
                .corner_radius(CornerRadius {
                    nw: radius::WINDOW,
                    ne: radius::WINDOW,
                    sw: 0,
                    se: 0,
                })
                .inner_margin(bar_margin),
        )
        .constrain_to(work)
        .default_pos(work.center() - size / 2.0 + egui::vec2(step, step))
        .default_size(size)
        .min_size(egui::vec2(240.0, 80.0))
        .resizable(self.resizable)
        .vscroll(self.scroll);
        if !self.resizable {
            w = w.max_width(size.x).min_width(size.x);
        }
        if rolled {
            // (a rolled-up window is moved by its bar like any other)
        } else if zoomed.is_some() {
            w = w.fixed_rect(work);
        } else if let Some((r, n)) = ctx.data(|d| d.get_temp::<(Rect, u8)>(restore_id)) {
            // A few frames: egui keeps a window on screen by the size it had
            // last frame, which is still the zoomed one at first.
            ctx.data_mut(|d| {
                if n == 0 {
                    d.remove::<(Rect, u8)>(restore_id);
                } else {
                    d.insert_temp(restore_id, (r, n - 1));
                }
            });
            ctx.request_repaint();
            // (moving by the bar would keep the zoomed position)
            w = w
                .drag_area(egui::containers::WindowDrag::Off)
                .current_pos(r.min)
                .min_size(r.size())
                .max_size(r.size());
        }
        let fill = self.resizable;
        let Some(shown) = w.show(ctx, |ui| {
            if fill && !self.scroll {
                // The content decides nothing about the window's size.
                let inside = ui.available_rect_before_wrap();
                let mut body = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(inside)
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                );
                body.set_clip_rect(inside.expand(4.0).intersect(ui.clip_rect()));
                add(&mut body);
                ui.advance_cursor_after_rect(inside);
            } else {
                ui.set_width(ui.available_width());
                add(ui);
            }
        }) else {
            return;
        };
        let outer = shown.response.rect;
        let layer = shown.response.layer_id;
        let front = ctx.top_layer_id() == Some(layer);
        let bar = Rect::from_min_size(
            outer.min + egui::vec2(1.0, 1.0),
            egui::vec2(outer.width() - 2.0, BAR),
        );
        let mut top = Ui::new(
            ctx.clone(),
            id.with("title_bar"),
            egui::UiBuilder::new().layer_id(layer).max_rect(bar),
        );
        let lights = Lights {
            close: true,
            minimise: true,
            zoom: self.resizable,
        };
        let mut hit = title_bar(&mut top, id, bar, self.title, front, rolled, lights);
        let double = ctx.input(|i| {
            i.pointer
                .button_double_clicked(egui::PointerButton::Primary)
        }) && ctx
            .input(|i| i.pointer.interact_pos())
            .is_some_and(|p| bar.with_min_x(bar.left() + SIDE).contains(p))
            && ctx.layer_id_at(ctx.input(|i| i.pointer.interact_pos()).unwrap_or_default())
                == Some(layer);
        if double {
            hit = Some(if self.resizable {
                Light::Zoom
            } else {
                Light::Minimise
            });
        }
        if front && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::W)) {
            hit = Some(Light::Close);
        }
        match hit {
            Some(Light::Close) => {
                *open = false;
                // It opens again as a window, not as a bar.
                state.set_open(true);
                state.store(ctx);
            }
            Some(Light::Minimise) => {
                state.toggle(&top);
                state.store(ctx);
            }
            Some(Light::Zoom) => {
                match zoomed.take() {
                    Some(r) => ctx.data_mut(|d| {
                        d.remove::<Rect>(zoom_id);
                        d.insert_temp(restore_id, (r, 2u8));
                    }),
                    None => ctx.data_mut(|d| {
                        d.insert_temp(zoom_id, outer);
                    }),
                }
                state.set_open(true);
                state.store(ctx);
                ctx.request_repaint();
            }
            None => {}
        }
    }
}

/// A modal with the macOS frame. Returns true when it was dismissed (the
/// close light or Escape), which only happens when `closable`.
pub fn dialog(
    ctx: &egui::Context,
    id: &str,
    title: &str,
    width: f32,
    closable: bool,
    add: impl FnOnce(&mut Ui),
) -> bool {
    let id = egui::Id::new(id);
    let visuals = ctx.global_style().visuals.clone();
    let mut dismissed = false;
    egui::Modal::new(id)
        .frame(frame(&visuals))
        .backdrop_color(Color32::from_black_alpha(110))
        .show(ctx, |ui| {
            let width = width.min(ctx.content_rect().width() - 40.0);
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 0.0;
            let (bar, _) = ui.allocate_exact_size(egui::vec2(width, BAR), Sense::hover());
            let lights = if closable {
                Lights::CLOSE
            } else {
                Lights::NONE
            };
            dismissed = title_bar(ui, id, bar, title, true, false, lights) == Some(Light::Close);
            egui::Frame::new()
                .inner_margin(egui::Margin::same(PAD as i8 + 4))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = space::MD;
                    add(ui);
                });
        });
    dismissed |= closable && ctx.input(|i| i.key_pressed(egui::Key::Escape));
    dismissed
}

/// A dialog's buttons: right-aligned, the last one added is leftmost
/// (so the default action comes first in code and ends up at the right).
pub fn dialog_buttons(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    ui.add_space(space::SM);
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), design::size::BUTTON_LG),
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = space::MD;
            add(ui);
        },
    );
}

/// One entry of a window's sidebar (macOS System Settings): icon and name,
/// a filled rounded row when chosen.
pub fn sidebar_item(ui: &mut Ui, icon: &str, label: &str, selected: bool) -> egui::Response {
    let s = design::surfaces_of(ui);
    let (rect, resp) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), design::size::BUTTON_LG),
        Sense::click(),
    );
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, selected, label)
    });
    let ht = motion::hover(ui.ctx(), resp.id, resp.hovered() && !selected);
    let c = CornerRadius::same(radius::CORNER + 2);
    let p = ui.painter();
    if selected {
        p.rect_filled(rect, c, ui.visuals().selection.bg_fill);
    } else if ht > 0.0 {
        p.rect_filled(rect, c, s.border.gamma_multiply(ht));
    }
    let fg = if selected { s.text_strong } else { s.text };
    p.text(
        egui::pos2(rect.left() + 18.0, rect.center().y),
        egui::Align2::CENTER_CENTER,
        icon,
        egui::FontId::proportional(design::font::TITLE),
        if selected {
            Tone::Accent.color()
        } else {
            s.text_weak
        },
    );
    p.text(
        egui::pos2(rect.left() + 34.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(design::font::BODY),
        fg,
    );
    if resp.has_focus() {
        p.rect_stroke(
            rect,
            c,
            Stroke::new(1.5, Tone::Accent.color()),
            StrokeKind::Inside,
        );
    }
    resp
}
