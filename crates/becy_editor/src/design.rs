//! Becy's design system: the one place every panel takes its sizes,
//! spacing, type scale, surfaces, states and reusable widgets from.
//!
//! * **Tokens** ([`space`], [`radius`], [`size`], [`font`], [`motion`]) are
//!   plain constants, so a panel never invents its own paddings.
//! * **Surfaces and tones** come from the active theme ([`surfaces`],
//!   [`Tone::color`]), so Dark / Light / Custom all stay readable.
//! * **Widgets**: rich tooltips ([`Tip`]), tool buttons, primary / secondary
//!   / ghost / danger buttons, badges, status pills, key caps, panel and
//!   section headers, empty states and inline callouts.
//!
//! Hierarchy, from loudest to quietest: the *application* chrome (top bar,
//! status bar) sits on the darkest surface; *workspace* docks on the panel
//! surface; *sections* on a raised surface with a header rule; *controls*
//! on the input surface; *values* in monospace where they are numbers.
//! Only one control per area is "primary" (accent fill), e.g. ▶ Play.

use bevy_egui::egui::{
    self, Color32, CornerRadius, FontId, Margin, Rect, Response, RichText, Sense, Stroke,
    StrokeKind, Ui, Vec2,
};

// ================================================================ tokens

/// Spacing scale (points). Use these instead of literal `add_space` values.
pub mod space {
    pub const XXS: f32 = 2.0;
    pub const XS: f32 = 4.0;
    pub const SM: f32 = 6.0;
    pub const MD: f32 = 8.0;
    pub const LG: f32 = 12.0;
    pub const XL: f32 = 16.0;
    pub const XXL: f32 = 24.0;
    pub const XXXL: f32 = 32.0;
}

/// Corner radii: **one curve for the whole interface**. Buttons, inputs,
/// tools, header wells, component cards, dock cards, the viewport, menus
/// and windows all share it, so the UI reads as one object. Only pills and
/// toggle tracks are fully round (a different shape, not a bigger curve).
/// The three names remain so call sites keep saying what they are.
pub mod radius {
    /// The one corner radius.
    pub const CORNER: u8 = 4;
    pub const NONE: u8 = 0;
    pub const SM: u8 = CORNER;
    pub const MD: u8 = CORNER;
    pub const LG: u8 = CORNER;
    /// Windows, dialogs and drawers (macOS).
    pub const WINDOW: u8 = 10;
    /// Fully round: only the toggle switch's track (a different shape).
    pub const PILL: u8 = 255;
}

/// Control and chrome heights.
pub mod size {
    /// Application header (top bar). On macOS it is also the title bar.
    pub const TOP_BAR: f32 = 40.0;
    pub const STATUS_BAR: f32 = 26.0;
    pub const PANEL_HEADER: f32 = 26.0;
    pub const ROW: f32 = 22.0;
    pub const BUTTON: f32 = 24.0;
    pub const BUTTON_LG: f32 = 28.0;
    /// Buttons inside the header's grouped wells (well = this + 4).
    pub const HEADER_BTN: f32 = 22.0;
    pub const INPUT: f32 = 22.0;
    pub const ICON: f32 = 14.0;
    pub const ICON_LG: f32 = 18.0;
    pub const ICON_XL: f32 = 32.0;
    /// Room left for the macOS window buttons (close / minimise / zoom).
    pub const MAC_TRAFFIC_LIGHTS: f32 = 78.0;
    /// Width of a labelled toolbar tool.
    pub const TOOL_MIN_W: f32 = 30.0;
}

/// Type scale (points).
pub mod font {
    pub const CAPTION: f32 = 10.5;
    pub const SMALL: f32 = 11.5;
    pub const BODY: f32 = 13.0;
    pub const EMPHASIS: f32 = 13.5;
    pub const TITLE: f32 = 15.0;
    pub const HEADING: f32 = 18.0;
    pub const DISPLAY: f32 = 22.0;
}

/// Motion: short and purposeful. Nothing loops except "live" indicators.
///
/// Every animation in the editor explains something: a press lights the
/// control it hit (an LED, like a hardware sequencer), a selection *moves*
/// to where it went (the active tool, the active tab), a result reports
/// itself once in the status bar, and Play powers the transport on. With
/// **Reduce motion** (Preferences) nothing slides or blooms; colour and
/// state changes stay, so feedback is never lost.
pub mod motion {
    use bevy_egui::egui;
    use std::sync::atomic::{AtomicBool, Ordering};

    pub const FAST: f32 = 0.08;
    pub const NORMAL: f32 = 0.16;
    pub const SLOW: f32 = 0.30;
    /// Hover before a tooltip opens (no tooltip spam while sweeping the mouse).
    pub const TOOLTIP_DELAY: f32 = 0.45;
    /// Moving to a neighbour within this time shows its tooltip at once.
    pub const TOOLTIP_GRACE: f32 = 0.30;
    /// Period of the "live" pulse (Playing, recording, attention cues).
    pub const PULSE_PERIOD: f64 = 1.6;
    /// Hover fills fade in this fast (and out at the same rate).
    pub const HOVER: f32 = 0.09;
    /// A press lights its control, then the light decays over this.
    pub const FLASH: f32 = 0.28;
    /// Shared-element moves: the active tool tile, a tab's underline.
    pub const SLIDE: f32 = 0.18;
    /// A switched tab's content fades in.
    pub const REVEAL: f32 = 0.12;
    /// Play: the transport's bloom and the run-state rule spreading out.
    pub const POWER_ON: f32 = 0.42;
    /// Stop: the rule pulls back in (exits are faster than entrances).
    pub const POWER_OFF: f32 = 0.2;
    /// A status-bar report: its tint decays over `REPORT_FLASH`, the text
    /// stays for `REPORT_HOLD`, then fades over `REPORT_FADE`.
    pub const REPORT_FLASH: f64 = 0.9;
    pub const REPORT_HOLD: f64 = 3.6;
    pub const REPORT_FADE: f64 = 0.5;

    static REDUCED: AtomicBool = AtomicBool::new(false);

    /// Reduce motion (Preferences ▸ Interface): no slides, blooms or wipes.
    pub fn reduced() -> bool {
        REDUCED.load(Ordering::Relaxed)
    }
    pub fn set_reduced(on: bool) {
        REDUCED.store(on, Ordering::Relaxed);
    }

    /// Confident arrival: fast start, long soft landing (expo-like, but a
    /// quartic so it actually lands on 1).
    pub fn ease_out(t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        1.0 - (1.0 - t).powi(4)
    }

    fn now(ctx: &egui::Context) -> f64 {
        ctx.input(|i| i.time)
    }

    /// Hover amount 0..1 for `id`, faded over [`HOVER`] (instant when
    /// motion is reduced).
    pub fn hover(ctx: &egui::Context, id: egui::Id, hovered: bool) -> f32 {
        ctx.animate_bool_with_time(
            id.with("hover_t"),
            hovered,
            if reduced() { 0.0 } else { HOVER },
        )
    }

    /// Light `id` now (a press, a result). Read it back with [`flash`].
    pub fn trigger(ctx: &egui::Context, id: egui::Id) {
        let t = now(ctx);
        ctx.data_mut(|d| d.insert_temp(id.with("flash_t0"), t));
        ctx.request_repaint();
    }

    /// Seconds since `id` was last triggered.
    pub fn since(ctx: &egui::Context, id: egui::Id) -> Option<f64> {
        ctx.data(|d| d.get_temp::<f64>(id.with("flash_t0")))
            .map(|t0| now(ctx) - t0)
    }

    /// The light of a [`trigger`]ed control: 1 at the press, decaying to 0
    /// over `dur`. Requests repaints only while it is lit. Reduced motion
    /// keeps the light but halves its life.
    pub fn flash(ctx: &egui::Context, id: egui::Id, dur: f32) -> f32 {
        let dur = if reduced() { dur * 0.5 } else { dur };
        match since(ctx, id) {
            Some(dt) if dt < dur as f64 => {
                ctx.request_repaint();
                let k = 1.0 - (dt as f32 / dur);
                k * k
            }
            _ => 0.0,
        }
    }

    /// Progress 0..1 of a transition that started at the last [`trigger`]
    /// of `id`, eased; 1 when it never ran or motion is reduced.
    pub fn progress(ctx: &egui::Context, id: egui::Id, dur: f32) -> f32 {
        if reduced() {
            return 1.0;
        }
        match since(ctx, id) {
            Some(dt) if dt < dur as f64 => {
                ctx.request_repaint();
                ease_out(dt as f32 / dur)
            }
            _ => 1.0,
        }
    }

    #[derive(Clone, Copy)]
    struct Slide {
        from: f32,
        to: f32,
        t0: f64,
    }

    /// A value that glides to `target` over [`SLIDE`] whenever the target
    /// changes (the active tool tile, a tab underline). The first frame
    /// lands immediately, so nothing flies in on startup.
    pub fn slide(ctx: &egui::Context, id: egui::Id, target: f32) -> f32 {
        let id = id.with("slide");
        let t = now(ctx);
        let s = ctx.data(|d| d.get_temp::<Slide>(id));
        let value = |s: Slide| {
            let k = ((t - s.t0) as f32 / SLIDE).clamp(0.0, 1.0);
            egui::lerp(s.from..=s.to, ease_out(k))
        };
        let s = match s {
            None => Slide {
                from: target,
                to: target,
                t0: t - 1.0,
            },
            Some(s) if (s.to - target).abs() > 0.25 => Slide {
                from: if reduced() { target } else { value(s) },
                to: target,
                t0: t,
            },
            Some(s) => s,
        };
        ctx.data_mut(|d| d.insert_temp(id, s));
        let v = value(s);
        if (v - s.to).abs() > 0.01 {
            ctx.request_repaint();
        }
        v
    }
}

/// Elevation: flat panels, raised cards, floating popups / overlays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Elevation {
    Flat,
    Raised,
    Floating,
    Overlay,
}

impl Elevation {
    pub fn shadow(self, dark: bool) -> egui::Shadow {
        let a = if dark { 1.0 } else { 0.45 };
        let c = |alpha: f32| Color32::from_black_alpha((alpha * a * 255.0) as u8);
        match self {
            Elevation::Flat => egui::Shadow::NONE,
            Elevation::Raised => egui::Shadow {
                offset: [0, 1],
                blur: 4,
                spread: 0,
                color: c(0.25),
            },
            Elevation::Floating => egui::Shadow {
                offset: [0, 4],
                blur: 14,
                spread: 0,
                color: c(0.35),
            },
            Elevation::Overlay => egui::Shadow {
                offset: [0, 8],
                blur: 28,
                spread: 2,
                color: c(0.45),
            },
        }
    }
}

// ================================================================ surfaces & tones

/// The surfaces of the active theme, derived from egui's visuals so Custom
/// themes stay coherent.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Surfaces {
    /// Application chrome (top bar, status bar): the deepest surface.
    pub chrome: Color32,
    /// Docked panels.
    pub panel: Color32,
    /// Sections, cards, component headers.
    pub raised: Color32,
    /// Inputs, wells, code.
    pub sunken: Color32,
    pub border: Color32,
    pub border_strong: Color32,
    pub text: Color32,
    pub text_strong: Color32,
    pub text_weak: Color32,
    pub dark: bool,
}

pub fn surfaces(v: &egui::Visuals) -> Surfaces {
    let shade = |c: Color32, d: i16| {
        let f = |x: u8| (x as i16 + d).clamp(0, 255) as u8;
        Color32::from_rgb(f(c.r()), f(c.g()), f(c.b()))
    };
    let dark = v.dark_mode;
    let s = if dark { 1 } else { -1 };
    Surfaces {
        // The chrome is the deepest surface in both themes: in Light, panels
        // are white cards on a grey desk.
        chrome: shade(v.panel_fill, if dark { -11 } else { -15 }),
        panel: v.panel_fill,
        raised: shade(v.panel_fill, 6 * s),
        sunken: v.extreme_bg_color,
        border: shade(v.panel_fill, if dark { 12 } else { -24 }),
        border_strong: shade(v.panel_fill, if dark { 26 } else { -44 }),
        text: v.text_color(),
        text_strong: v.strong_text_color(),
        text_weak: v.weak_text_color(),
        dark,
    }
}

pub fn surfaces_of(ui: &Ui) -> Surfaces {
    surfaces(ui.visuals())
}

/// Semantic tones. Never rely on colour alone: every tone used for state is
/// paired with an icon or word by the widgets below.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tone {
    Neutral,
    Accent,
    Info,
    Success,
    Warning,
    Error,
    /// A running game (Playing / Simulating).
    Live,
    /// Waiting for the user (paused, needs restart, listening).
    Attention,
}

impl Tone {
    pub fn color(self) -> Color32 {
        let p = crate::theme::palette();
        match self {
            Tone::Neutral => p.muted,
            Tone::Accent => p.accent,
            Tone::Info => p.info,
            Tone::Success | Tone::Live => p.success,
            Tone::Warning => p.warning,
            Tone::Error => p.error,
            Tone::Attention => p.attention,
        }
    }
    /// A translucent fill for backgrounds of badges, callouts and pills.
    pub fn fill(self, dark: bool) -> Color32 {
        self.color().gamma_multiply(if dark { 0.09 } else { 0.17 })
    }
    pub fn icon(self) -> &'static str {
        match self {
            Tone::Neutral => crate::icons::CIRCLE,
            Tone::Accent => crate::icons::STAR,
            Tone::Info => crate::icons::INFO,
            Tone::Success => crate::icons::CHECK_CIRCLE,
            Tone::Warning => crate::icons::WARNING,
            Tone::Error => crate::icons::X_CIRCLE,
            Tone::Live => crate::icons::PLAY,
            Tone::Attention => crate::icons::PAUSE,
        }
    }
}

// ================================================================ global style

/// Apply the spacing / sizing / timing tokens to an egui style. Called by
/// [`crate::theme::apply`] after the visuals are set.
pub fn apply_tokens(style: &mut egui::Style) {
    let sp = &mut style.spacing;
    sp.item_spacing = egui::vec2(space::MD, space::XS + 1.0);
    sp.button_padding = egui::vec2(space::MD, space::XS);
    sp.interact_size = egui::vec2(40.0, size::ROW);
    sp.menu_margin = Margin::same(space::MD as i8);
    sp.window_margin = Margin::same(space::LG as i8);
    sp.indent = 16.0;
    sp.icon_width = size::ICON;
    sp.icon_spacing = space::SM;
    style.interaction.tooltip_delay = motion::TOOLTIP_DELAY;
    style.interaction.tooltip_grace_time = motion::TOOLTIP_GRACE;
    style.interaction.show_tooltips_only_when_still = true;
    style.animation_time = if motion::reduced() {
        0.0
    } else {
        motion::NORMAL
    };
    let dark = style.visuals.dark_mode;
    // Text blends in linear light (egui.wesl): light-on-dark would gain weight
    // from egui's usual boost, and dark-on-light needs a little.
    style.visuals.text_options.color_transfer_function = if dark {
        egui::epaint::FontColorTransferFunction::Off
    } else {
        egui::epaint::FontColorTransferFunction::Gamma(0.75)
    };
    // egui fades in the window's colour, not the card's: a visible block.
    style.spacing.scroll.fade.strength = 0.0;
    style.visuals.window_shadow = Elevation::Overlay.shadow(dark);
    style.visuals.popup_shadow = Elevation::Floating.shadow(dark);
    style.visuals.window_corner_radius = CornerRadius::same(radius::LG);
    style.visuals.menu_corner_radius = CornerRadius::same(radius::MD);
    for w in [
        &mut style.visuals.widgets.noninteractive,
        &mut style.visuals.widgets.inactive,
        &mut style.visuals.widgets.hovered,
        &mut style.visuals.widgets.active,
        &mut style.visuals.widgets.open,
    ] {
        if w.corner_radius == CornerRadius::same(2) || w.corner_radius == CornerRadius::ZERO {
            w.corner_radius = CornerRadius::same(radius::SM);
        }
    }
    // Focus is always visible (keyboard users): a strong accent ring.
    style.visuals.selection.stroke.width = 1.5;
    use egui::{FontFamily, TextStyle};
    style.text_styles.insert(
        TextStyle::Small,
        FontId::new(font::CAPTION, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Body,
        FontId::new(font::BODY, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Button,
        FontId::new(font::BODY, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Heading,
        FontId::new(font::HEADING, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Monospace,
        FontId::new(font::SMALL + 0.5, FontFamily::Monospace),
    );
}

// ================================================================ rich tooltips

/// A structured tooltip: name, description, shortcut, context, and (when the
/// control is disabled) why.
///
/// ```ignore
/// ui.button("✥").tip(Tip::new("Move Tool").desc("Translate selected entities along world or local axes.").shortcut("W"));
/// ```
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tip {
    pub title: String,
    pub desc: Option<String>,
    pub shortcut: Option<String>,
    pub context: Vec<String>,
    pub disabled_reason: Option<String>,
    pub tone: Option<Tone>,
}

impl Tip {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            ..Default::default()
        }
    }
    pub fn desc(mut self, d: impl Into<String>) -> Self {
        self.desc = Some(d.into());
        self
    }
    pub fn shortcut(mut self, s: impl Into<String>) -> Self {
        let s = s.into();
        self.shortcut = (!s.is_empty()).then_some(s);
        self
    }
    pub fn shortcut_opt(mut self, s: Option<String>) -> Self {
        self.shortcut = s.filter(|s| !s.is_empty());
        self
    }
    pub fn context(mut self, c: impl Into<String>) -> Self {
        self.context.push(c.into());
        self
    }
    pub fn disabled(mut self, why: impl Into<String>) -> Self {
        self.disabled_reason = Some(why.into());
        self
    }
    pub fn tone(mut self, t: Tone) -> Self {
        self.tone = Some(t);
        self
    }

    /// Plain text (tests, accessibility, the native menu).
    pub fn plain(&self) -> String {
        let mut s = self.title.clone();
        if let Some(d) = &self.desc {
            s += &format!("\n{d}");
        }
        for c in &self.context {
            s += &format!("\n{c}");
        }
        if let Some(k) = &self.shortcut {
            s += &format!("\nShortcut: {k}");
        }
        if let Some(w) = &self.disabled_reason {
            s += &format!("\nUnavailable: {w}");
        }
        s
    }

    pub fn show(&self, ui: &mut Ui) {
        ui.set_max_width(300.0);
        let s = surfaces_of(ui);
        ui.horizontal(|ui| {
            if let Some(t) = self.tone {
                ui.label(RichText::new(t.icon()).color(t.color()));
            }
            ui.label(
                RichText::new(&self.title)
                    .strong()
                    .size(font::EMPHASIS)
                    .color(s.text_strong),
            );
            if let Some(k) = &self.shortcut {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    kbd(ui, k)
                });
            }
        });
        if let Some(d) = &self.desc {
            ui.add_space(space::XXS);
            ui.label(RichText::new(d).size(font::SMALL + 0.5).color(s.text));
        }
        if !self.context.is_empty() {
            ui.add_space(space::XS);
            for c in &self.context {
                ui.label(RichText::new(c).size(font::SMALL).color(s.text_weak));
            }
        }
        if let Some(w) = &self.disabled_reason {
            ui.add_space(space::XS);
            ui.label(
                RichText::new(format!("{} {w}", crate::icons::WARNING))
                    .size(font::SMALL)
                    .color(Tone::Warning.color()),
            );
        }
    }
}

/// `response.tip(Tip)`: attaches the rich tooltip for both enabled and
/// disabled states.
pub trait TipExt {
    fn tip(self, tip: Tip) -> Self;
}

impl TipExt for Response {
    fn tip(self, tip: Tip) -> Self {
        let t2 = tip.clone();
        self.on_hover_ui(move |ui| tip.show(ui))
            .on_disabled_hover_ui(move |ui| t2.show(ui))
    }
}

// ================================================================ small widgets

/// A key cap: `⌘K`, `W`, `Shift+F`.
pub fn kbd(ui: &mut Ui, keys: &str) -> Response {
    let s = surfaces_of(ui);
    egui::Frame::new()
        .fill(s.sunken)
        .stroke(Stroke::new(1.0, s.border_strong))
        .corner_radius(CornerRadius::same(radius::SM))
        .inner_margin(Margin::symmetric(4, 0))
        .show(ui, |ui| {
            ui.label(
                RichText::new(keys)
                    .monospace()
                    .size(font::CAPTION + 0.5)
                    .color(s.text),
            )
        })
        .response
}

/// A compact label with a tinted background: "Prefab", "3 errors", "Override".
pub fn badge(ui: &mut Ui, text: impl Into<String>, tone: Tone) -> Response {
    let dark = ui.visuals().dark_mode;
    egui::Frame::new()
        .fill(tone.fill(dark))
        .stroke(Stroke::new(1.0, tone.color().gamma_multiply(0.45)))
        .corner_radius(CornerRadius::same(radius::SM))
        .inner_margin(Margin::symmetric(5, 0))
        .show(ui, |ui| {
            ui.label(
                RichText::new(text.into())
                    .size(font::CAPTION + 0.5)
                    .strong()
                    .color(tone.color()),
            )
        })
        .response
}

/// A status pill: icon + text + shape, optionally pulsing (live states).
/// State is never communicated by colour alone.
pub fn pill(ui: &mut Ui, icon: &str, text: &str, tone: Tone, pulse: bool) -> Response {
    pill_sized(ui, icon, text, tone, pulse, false)
}

/// The pill at status-bar size (no outline, tighter).
pub fn pill_compact(ui: &mut Ui, icon: &str, text: &str, tone: Tone, pulse: bool) -> Response {
    pill_sized(ui, icon, text, tone, pulse, true)
}

fn pill_sized(
    ui: &mut Ui,
    icon: &str,
    text: &str,
    tone: Tone,
    pulse: bool,
    compact: bool,
) -> Response {
    let dark = ui.visuals().dark_mode;
    let t = ui.input(|i| i.time);
    // The live pulse is an ambient loop: Reduce motion holds it steady.
    let pulse = pulse && !motion::reduced();
    let k = if pulse {
        0.55 + 0.45
            * (((t / motion::PULSE_PERIOD) * std::f64::consts::TAU).sin() as f32 * 0.5 + 0.5)
    } else {
        1.0
    };
    if pulse {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(50));
    }
    egui::Frame::new()
        .fill(tone.fill(dark))
        .stroke(if compact {
            Stroke::NONE
        } else {
            Stroke::new(1.0, tone.color().gamma_multiply(0.6))
        })
        .corner_radius(CornerRadius::same(radius::CORNER))
        .inner_margin(if compact {
            Margin::symmetric(7, 0)
        } else {
            Margin::symmetric(9, 2)
        })
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = space::XS + 1.0;
                let sz = if compact {
                    font::CAPTION + 0.5
                } else {
                    font::SMALL + 0.5
                };
                ui.label(
                    RichText::new(icon)
                        .color(tone.color().gamma_multiply(k))
                        .size(sz + 1.0),
                );
                // Work in progress shimmers; a running game only pulses.
                if pulse && tone == Tone::Info {
                    let s = surfaces_of(ui);
                    let job = crate::ui::kit::shimmer(ui, text, sz, tone.color(), s.text_strong);
                    ui.label(job);
                } else {
                    ui.label(RichText::new(text).strong().size(sz).color(tone.color()));
                }
            });
        })
        .response
}

/// Button weight. Only one `Primary` per area.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonKind {
    Primary,
    Secondary,
    Ghost,
    Danger,
}

pub fn button(ui: &mut Ui, kind: ButtonKind, text: impl Into<String>) -> Response {
    let s = surfaces_of(ui);
    let text = text.into();
    let (fill, fg, stroke) = match kind {
        ButtonKind::Primary => (
            Tone::Accent.color(),
            if s.dark {
                Color32::from_rgb(24, 20, 16)
            } else {
                Color32::WHITE
            },
            Stroke::NONE,
        ),
        ButtonKind::Secondary => (s.raised, s.text_strong, Stroke::new(1.0, s.border_strong)),
        ButtonKind::Ghost => (Color32::TRANSPARENT, s.text, Stroke::NONE),
        ButtonKind::Danger => (
            Tone::Error.fill(s.dark),
            Tone::Error.color(),
            Stroke::new(1.0, Tone::Error.color().gamma_multiply(0.5)),
        ),
    };
    let rt = RichText::new(text).color(fg);
    let rt = if kind == ButtonKind::Primary {
        rt.font(crate::icons::bold_font(ui.ctx(), font::BODY))
    } else {
        rt
    };
    ui.add(
        egui::Button::new(rt)
            .fill(fill)
            .stroke(stroke)
            .corner_radius(CornerRadius::same(radius::SM))
            .min_size(egui::vec2(0.0, size::BUTTON)),
    )
}

pub fn primary_button(ui: &mut Ui, text: impl Into<String>) -> Response {
    button(ui, ButtonKind::Primary, text)
}
pub fn secondary_button(ui: &mut Ui, text: impl Into<String>) -> Response {
    button(ui, ButtonKind::Secondary, text)
}
pub fn ghost_button(ui: &mut Ui, text: impl Into<String>) -> Response {
    button(ui, ButtonKind::Ghost, text)
}

/// A toolbar tool: icon (+ label when there is room), a clear active state
/// (accent fill + underline) and an unavailable state.
pub fn tool_button(
    ui: &mut Ui,
    icon: &str,
    label: Option<&str>,
    active: bool,
    enabled: bool,
) -> Response {
    let s = surfaces_of(ui);
    let icon_font = FontId::proportional(font::TITLE);
    let label_font = FontId::proportional(font::SMALL + 0.5);
    let icon_g = ui
        .painter()
        .layout_no_wrap(icon.to_string(), icon_font, s.text);
    let label_g = label.map(|l| {
        ui.painter()
            .layout_no_wrap(l.to_string(), label_font, s.text)
    });
    let w = (icon_g.size().x
        + label_g
            .as_ref()
            .map(|g| g.size().x + space::SM)
            .unwrap_or(0.0)
        + 2.0 * space::MD)
        .max(size::TOOL_MIN_W);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, size::BUTTON_LG - 2.0), sense);
    if resp.clicked() {
        motion::trigger(ui.ctx(), resp.id);
    }
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let hovered = resp.hovered() && enabled;
        let accent = Tone::Accent.color();
        let ht = motion::hover(ui.ctx(), resp.id, hovered);
        let lit = motion::flash(ui.ctx(), resp.id, motion::FLASH);
        // Held down: the face sinks by a point (tactile, like a hardware key).
        let face = if resp.is_pointer_button_down_on() {
            rect.shrink(1.0)
        } else {
            rect
        };
        let fill = if active {
            accent.gamma_multiply(if s.dark { 0.24 } else { 0.18 })
        } else {
            s.raised.gamma_multiply(ht)
        };
        p.rect_filled(face, CornerRadius::same(radius::SM), fill);
        if lit > 0.0 {
            p.rect_filled(
                face,
                CornerRadius::same(radius::SM),
                accent.gamma_multiply(0.30 * lit),
            );
        }
        if active {
            // Tint + full outline: the state reads by shape as well as colour.
            p.rect_stroke(
                face,
                CornerRadius::same(radius::SM),
                Stroke::new(1.0, accent.gamma_multiply(0.7)),
                StrokeKind::Inside,
            );
        }
        let fg = if !enabled {
            s.text_weak.gamma_multiply(0.6)
        } else if active {
            accent
        } else {
            s.text.lerp_to_gamma(s.text_strong, ht)
        };
        let total = icon_g.size().x
            + label_g
                .as_ref()
                .map(|g| g.size().x + space::SM)
                .unwrap_or(0.0);
        let mut x = rect.center().x - total / 2.0;
        p.galley_with_override_text_color(
            egui::pos2(x, rect.center().y - icon_g.size().y / 2.0),
            icon_g.clone(),
            fg,
        );
        if let Some(g) = label_g {
            x += icon_g.size().x + space::SM;
            p.galley_with_override_text_color(
                egui::pos2(x, rect.center().y - g.size().y / 2.0),
                g,
                fg,
            );
        }
    }
    if enabled && resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// A thin vertical divider between toolbar groups.
pub fn divider(ui: &mut Ui) {
    let s = surfaces_of(ui);
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(space::MD + 1.0, size::BUTTON), Sense::hover());
    ui.painter().vline(
        rect.center().x,
        rect.y_range().shrink(3.0),
        Stroke::new(1.0, s.border_strong),
    );
}

/// A small, upper-case group caption inside toolbars and panels.
pub fn caption(ui: &mut Ui, text: &str) -> Response {
    let s = surfaces_of(ui);
    ui.label(
        RichText::new(text.to_uppercase())
            .size(font::CAPTION)
            .color(s.text_weak)
            .strong(),
    )
}

/// A panel header row: icon, title, optional subtitle, and right-aligned
/// actions. Gives every panel the same top.
pub fn panel_header<R>(
    ui: &mut Ui,
    icon: &str,
    title: &str,
    subtitle: Option<&str>,
    actions: impl FnOnce(&mut Ui) -> R,
) -> R {
    let s = surfaces_of(ui);
    let mut out = None;
    ui.horizontal(|ui| {
        ui.set_min_height(size::PANEL_HEADER);
        if !icon.is_empty() {
            ui.label(
                RichText::new(icon)
                    .size(font::TITLE)
                    .color(Tone::Accent.color()),
            );
        }
        ui.label(
            RichText::new(title)
                .strong()
                .size(font::EMPHASIS)
                .color(s.text_strong),
        );
        if let Some(sub) = subtitle {
            ui.label(RichText::new(sub).size(font::SMALL).color(s.text_weak));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            out = Some(actions(ui))
        });
    });
    out.unwrap()
}

/// A section divider with a title: "Position", "Snapping", "Physics".
pub fn section_header(ui: &mut Ui, title: &str) {
    let s = surfaces_of(ui);
    ui.add_space(space::XS);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(title)
                .strong()
                .size(font::SMALL + 0.5)
                .color(s.text_strong),
        );
        let r = ui.available_rect_before_wrap();
        ui.painter()
            .hline(r.x_range(), r.center().y, Stroke::new(1.0, s.border));
    });
}

/// A raised card (sections, onboarding, empty states).
pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> egui::InnerResponse<R> {
    let s = surfaces_of(ui);
    egui::Frame::new()
        .fill(s.raised)
        .stroke(Stroke::new(1.0, s.border))
        .corner_radius(CornerRadius::same(radius::MD))
        .inner_margin(Margin::same(space::LG as i8))
        .shadow(Elevation::Raised.shadow(s.dark))
        .show(ui, add)
}

/// An inline hint or problem: tone icon + text, optional action.
/// Returns true when the action was clicked.
pub fn callout(ui: &mut Ui, tone: Tone, text: &str, action: Option<&str>) -> bool {
    let dark = ui.visuals().dark_mode;
    let mut clicked = false;
    egui::Frame::new()
        .fill(tone.fill(dark))
        .stroke(Stroke::new(1.0, tone.color().gamma_multiply(0.4)))
        .corner_radius(CornerRadius::same(radius::SM))
        .inner_margin(Margin::symmetric(8, 5))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(tone.icon()).color(tone.color()));
                ui.label(RichText::new(text).size(font::SMALL + 0.5));
                if let Some(a) = action {
                    clicked = ui.link(a).clicked();
                }
            });
        });
    clicked
}

// ================================================================ empty states

/// A deliberate empty state: what this is, why it is empty, what to do next.
#[derive(Clone, Debug, PartialEq)]
pub struct EmptyState {
    pub icon: &'static str,
    pub title: String,
    /// Why it's empty and what the panel is for.
    pub body: String,
    pub primary: Option<String>,
    pub secondary: Option<String>,
    /// A one-line tip under the actions ("Tip: drag files from Finder").
    pub hint: Option<String>,
}

/// Which of an empty state's actions was clicked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmptyAction {
    Primary,
    Secondary,
}

impl EmptyState {
    pub fn new(icon: &'static str, title: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            icon,
            title: title.into(),
            body: body.into(),
            primary: None,
            secondary: None,
            hint: None,
        }
    }
    pub fn primary(mut self, a: impl Into<String>) -> Self {
        self.primary = Some(a.into());
        self
    }
    pub fn secondary(mut self, a: impl Into<String>) -> Self {
        self.secondary = Some(a.into());
        self
    }
    pub fn hint(mut self, h: impl Into<String>) -> Self {
        self.hint = Some(h.into());
        self
    }

    /// Centered in the available space (compact when the panel is short).
    pub fn show(&self, ui: &mut Ui) -> Option<EmptyAction> {
        let s = surfaces_of(ui);
        let mut out = None;
        let avail = ui.available_size();
        let compact = avail.y < 150.0;
        let width = avail.x.clamp(120.0, 340.0);
        ui.vertical_centered(|ui| {
            if !compact {
                ui.add_space(((avail.y - 190.0) * 0.3).clamp(space::MD, 80.0));
                ui.label(
                    RichText::new(self.icon)
                        .size(size::ICON_XL)
                        .color(s.text_weak.gamma_multiply(0.8)),
                );
                ui.add_space(space::SM);
            } else {
                ui.add_space(space::MD);
            }
            ui.label(
                RichText::new(&self.title)
                    .font(crate::icons::bold_font(ui.ctx(), font::TITLE))
                    .color(s.text_strong),
            );
            ui.add_space(space::XS);
            ui.scope(|ui| {
                ui.set_max_width(width);
                ui.label(
                    RichText::new(&self.body)
                        .size(font::SMALL + 0.5)
                        .color(s.text_weak),
                );
            });
            if self.primary.is_some() || self.secondary.is_some() {
                ui.add_space(space::MD);
                ui.horizontal(|ui| {
                    // Center the button row.
                    let w: f32 = [&self.primary, &self.secondary]
                        .iter()
                        .filter_map(|a| a.as_ref())
                        .map(|a| a.chars().count() as f32 * 7.2 + 20.0)
                        .sum::<f32>()
                        + space::SM;
                    ui.add_space(((ui.available_width() - w) / 2.0).max(0.0));
                    if let Some(p) = &self.primary
                        && primary_button(ui, p).clicked()
                    {
                        out = Some(EmptyAction::Primary);
                    }
                    if let Some(sec) = &self.secondary
                        && secondary_button(ui, sec).clicked()
                    {
                        out = Some(EmptyAction::Secondary);
                    }
                });
            }
            if let Some(h) = &self.hint {
                ui.add_space(space::SM);
                ui.scope(|ui| {
                    ui.set_max_width(width);
                    ui.label(
                        RichText::new(h)
                            .size(font::CAPTION + 0.5)
                            .italics()
                            .color(s.text_weak.gamma_multiply(0.85)),
                    );
                });
            }
        });
        out
    }
}

/// Animated attention value in 0..1 (for pulsing rings and arrows). Held
/// at 1 when motion is reduced (no ambient loops).
pub fn pulse(ctx: &egui::Context) -> f32 {
    if motion::reduced() {
        return 1.0;
    }
    let t = ctx.input(|i| i.time);
    ctx.request_repaint_after(std::time::Duration::from_millis(33));
    (((t / motion::PULSE_PERIOD) * std::f64::consts::TAU).sin() as f32) * 0.5 + 0.5
}

/// Paint a focus ring around `rect` (guidance, keyboard focus, drop targets).
pub fn focus_ring(painter: &egui::Painter, rect: Rect, tone: Tone, strength: f32) {
    let c = tone.color();
    let grow = 2.0 + 3.0 * strength;
    painter.rect_stroke(
        rect.expand(grow),
        CornerRadius::same(radius::MD),
        Stroke::new(2.0, c.gamma_multiply(0.4 + 0.6 * strength)),
        StrokeKind::Outside,
    );
    painter.rect_stroke(
        rect.expand(grow + 3.0),
        CornerRadius::same(radius::LG),
        Stroke::new(3.0, c.gamma_multiply(0.15 * strength)),
        StrokeKind::Outside,
    );
}

/// Paint an arrow with a soft halo from `from` to `to`.
pub fn guide_arrow(painter: &egui::Painter, from: egui::Pos2, to: egui::Pos2, tone: Tone) {
    let c = tone.color();
    let v = to - from;
    painter.arrow(from, v, Stroke::new(5.0, Color32::from_black_alpha(90)));
    painter.arrow(from, v, Stroke::new(2.5, c));
}

/// The size a string takes in a font (layout helpers).
pub fn text_width(ui: &Ui, text: &str, size: f32) -> f32 {
    ui.painter()
        .layout_no_wrap(text.to_string(), FontId::proportional(size), Color32::WHITE)
        .size()
        .x
}

/// Format a shortcut list for tooltips: `"W"` or `None`.
pub fn shortcut_text(s: Option<String>) -> Option<String> {
    s.filter(|s| !s.is_empty())
}

/// Margin from tokens (i8, as egui wants).
pub fn margin(h: f32, v: f32) -> Margin {
    Margin::symmetric(h as i8, v as i8)
}

/// Spacing helper.
pub fn gap(ui: &mut Ui, s: f32) {
    ui.add_space(s);
}

/// Size helper for fixed-size widgets.
pub fn vec(w: f32, h: f32) -> Vec2 {
    egui::vec2(w, h)
}

// ================================================================ property widgets

/// A toggle switch (booleans in the Inspector): a pill track with a knob,
/// accent when on. Shape and position say the state, not only colour.
pub fn toggle(ui: &mut Ui, on: &mut bool) -> Response {
    let s = surfaces_of(ui);
    let size = egui::vec2(28.0, 16.0);
    let (rect, mut resp) = ui.allocate_exact_size(size, Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool_responsive(resp.id, *on);
    let track = if *on {
        Tone::Accent.color()
    } else {
        s.border_strong
    };
    let p = ui.painter();
    p.rect(
        rect,
        CornerRadius::same(radius::PILL),
        track.gamma_multiply(if *on { 0.9 } else { 1.0 }),
        Stroke::NONE,
        StrokeKind::Inside,
    );
    let x = egui::lerp(rect.left() + 8.0..=rect.right() - 8.0, t);
    p.circle_filled(
        egui::pos2(x, rect.center().y),
        6.0,
        if *on { Color32::WHITE } else { s.text },
    );
    crate::ui::kit::focus_visible(ui, &resp, rect);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, ui.is_enabled(), *on, "")
    });
    resp
}

/// Tags as removable chips plus an "add" field (Enter adds). Returns true
/// when the list changed.
pub fn tag_chips(ui: &mut Ui, tags: &mut Vec<String>, id: egui::Id) -> bool {
    let s = surfaces_of(ui);
    let mut changed = false;
    let mut remove = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(space::XS, space::XS);
        for (i, t) in tags.iter().enumerate() {
            egui::Frame::new()
                .fill(s.raised)
                .stroke(Stroke::new(1.0, s.border_strong))
                .corner_radius(CornerRadius::same(radius::CORNER))
                .inner_margin(Margin {
                    left: 8,
                    right: 3,
                    top: 1,
                    bottom: 1,
                })
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(t).size(font::SMALL + 0.5));
                        let x = ui.add(
                            egui::Button::new(RichText::new(crate::icons::X).size(font::CAPTION))
                                .frame(false)
                                .small(),
                        );
                        if x.on_hover_text(format!("Remove tag \"{t}\"")).clicked() {
                            remove = Some(i);
                        }
                    });
                });
        }
        let mut draft: String = ui.data(|d| d.get_temp(id)).unwrap_or_default();
        let r = ui.add(
            egui::TextEdit::singleline(&mut draft)
                .hint_text(format!("{} Add tag", crate::icons::PLUS))
                .desired_width(80.0),
        );
        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            let t = draft.trim().to_string();
            if !t.is_empty() && !tags.contains(&t) {
                tags.push(t);
                changed = true;
            }
            draft.clear();
            r.request_focus();
        }
        ui.data_mut(|d| d.insert_temp(id, draft));
    });
    if let Some(i) = remove {
        tags.remove(i);
        changed = true;
    }
    changed
}

/// A colour gradient preview from (t, colour) stops, t in 0..1.
pub fn gradient_strip(ui: &mut Ui, stops: &[(f32, Color32)]) -> Response {
    let s = surfaces_of(ui);
    let w = ui.available_width().max(40.0);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 16.0), Sense::hover());
    let p = ui.painter();
    // Checkerboard under it, so transparency reads.
    let cell = 8.0;
    let mut x = rect.left();
    let mut flip = false;
    while x < rect.right() {
        let c = if flip {
            Color32::from_gray(90)
        } else {
            Color32::from_gray(140)
        };
        p.rect_filled(
            egui::Rect::from_min_max(
                egui::pos2(x, rect.top()),
                egui::pos2((x + cell).min(rect.right()), rect.center().y),
            ),
            0.0,
            c,
        );
        p.rect_filled(
            egui::Rect::from_min_max(
                egui::pos2(x, rect.center().y),
                egui::pos2((x + cell).min(rect.right()), rect.bottom()),
            ),
            0.0,
            if flip {
                Color32::from_gray(140)
            } else {
                Color32::from_gray(90)
            },
        );
        x += cell;
        flip = !flip;
    }
    let mut sorted: Vec<(f32, Color32)> = stops.to_vec();
    sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
    let sample = |t: f32| -> Color32 {
        match sorted.iter().position(|(st, _)| *st >= t) {
            None => sorted.last().map(|s| s.1).unwrap_or(Color32::TRANSPARENT),
            Some(0) => sorted[0].1,
            Some(i) => {
                let (a, b) = (sorted[i - 1], sorted[i]);
                let k = ((t - a.0) / (b.0 - a.0).max(1e-6)).clamp(0.0, 1.0);
                a.1.lerp_to_gamma(b.1, k)
            }
        }
    };
    let n = 64;
    for i in 0..n {
        let t0 = i as f32 / n as f32;
        let r = egui::Rect::from_min_max(
            egui::pos2(egui::lerp(rect.x_range(), t0), rect.top()),
            egui::pos2(
                egui::lerp(rect.x_range(), (i + 1) as f32 / n as f32) + 0.5,
                rect.bottom(),
            ),
        );
        p.rect_filled(r, 0.0, sample(t0 + 0.5 / n as f32));
    }
    p.rect_stroke(
        rect,
        CornerRadius::same(radius::SM),
        Stroke::new(1.0, s.border_strong),
        StrokeKind::Inside,
    );
    for (t, _) in &sorted {
        let x = egui::lerp(rect.x_range(), t.clamp(0.0, 1.0));
        p.add(egui::Shape::convex_polygon(
            vec![
                egui::pos2(x, rect.bottom() - 5.0),
                egui::pos2(x + 4.0, rect.bottom() + 1.0),
                egui::pos2(x - 4.0, rect.bottom() + 1.0),
            ],
            Color32::WHITE,
            Stroke::new(1.0, Color32::BLACK),
        ));
    }
    resp
}

/// A small curve preview from (t, value) keys, t in 0..1.
pub fn curve_preview(ui: &mut Ui, keys: &[(f32, f32)]) -> Response {
    let s = surfaces_of(ui);
    let w = ui.available_width().max(40.0);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 36.0), Sense::hover());
    let p = ui.painter();
    p.rect(
        rect,
        CornerRadius::same(radius::SM),
        s.sunken,
        Stroke::new(1.0, s.border),
        StrokeKind::Inside,
    );
    let mut k: Vec<(f32, f32)> = keys.to_vec();
    k.sort_by(|a, b| a.0.total_cmp(&b.0));
    if k.is_empty() {
        return resp;
    }
    let (lo, hi) = k.iter().fold((f32::MAX, f32::MIN), |(lo, hi), (_, v)| {
        (lo.min(*v), hi.max(*v))
    });
    let (lo, hi) = if (hi - lo).abs() < 1e-6 {
        (lo - 1.0, hi + 1.0)
    } else {
        (lo, hi)
    };
    let inner = rect.shrink2(egui::vec2(4.0, 5.0));
    let to = |t: f32, v: f32| {
        egui::pos2(
            egui::lerp(inner.x_range(), t.clamp(0.0, 1.0)),
            egui::lerp(inner.bottom()..=inner.top(), (v - lo) / (hi - lo)),
        )
    };
    let mut pts = vec![to(0.0, k[0].1)];
    pts.extend(k.iter().map(|(t, v)| to(*t, *v)));
    pts.push(to(1.0, k.last().unwrap().1));
    p.add(egui::Shape::line(
        pts,
        Stroke::new(1.5, Tone::Accent.color()),
    ));
    for (t, v) in &k {
        p.circle_filled(to(*t, *v), 3.0, Tone::Accent.color());
    }
    p.text(
        rect.right_top() + egui::vec2(-4.0, 2.0),
        egui::Align2::RIGHT_TOP,
        format!("{hi:.2}"),
        egui::FontId::proportional(font::CAPTION),
        s.text_weak,
    );
    p.text(
        rect.right_bottom() + egui::vec2(-4.0, -2.0),
        egui::Align2::RIGHT_BOTTOM,
        format!("{lo:.2}"),
        egui::FontId::proportional(font::CAPTION),
        s.text_weak,
    );
    resp
}

/// The unit of a numeric field (`@Unit` wins over this). The doc comment is
/// read first ("(radians)", "in lumens"…), then the field name; unknown
/// fields get no unit rather than a wrong one.
pub fn unit_for(field: &str, docs: Option<&str>) -> Option<&'static str> {
    if let Some(d) = docs.map(|d| d.to_lowercase()) {
        let d = d.as_str();
        if let Some(unit) = [
            ("radian", "rad"),
            ("degree", "°"),
            ("lumen", "lm"),
            ("lux", "lx"),
            ("per second", "/s"),
            ("m/s", "m/s"),
            ("metres per second", "m/s"),
            ("meters per second", "m/s"),
            ("second", "s"),
            ("metre", "m"),
            ("meter", "m"),
            ("kilogram", "kg"),
            ("decibel", "dB"),
            ("pixel", "px"),
        ]
        .into_iter()
        .filter_map(|(needle, unit)| d.find(needle).map(|at| (at, unit)))
        .min_by_key(|(at, _)| *at)
        {
            return Some(unit.1);
        }
    }
    let f = field.to_lowercase();
    let has = |s: &str| f.contains(s);
    Some(
        if has("turn_speed") || has("angular_speed") || has("angular_velocity") {
            "°/s"
        } else if has("field_of_view") || has("degrees") {
            "°"
        } else if has("speed") || has("velocity") {
            "m/s"
        } else if has("radius")
            || has("range")
            || has("distance")
            || has("height")
            || has("length")
            || has("offset")
            || has("depth")
        {
            "m"
        } else if has("cooldown")
            || has("duration")
            || has("delay")
            || has("lifetime")
            || has("_secs")
            || has("seconds")
            || f.ends_with("_after")
            || f == "after"
            || has("interval")
        {
            "s"
        } else if has("mass") {
            "kg"
        } else if has("illuminance") {
            "lx"
        } else {
            return None;
        },
    )
}
