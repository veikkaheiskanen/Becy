//! The editor's theme: one place for colours and styling.
//!
//! * [`ThemeSettings`] (Dark / Light / Custom, plus custom colours) lives in
//!   [`crate::ux::UxPrefs`] and is applied to egui whenever it changes.
//! * Status colours (error, warning, success, accent…) come from the active
//!   [`Palette`] through [`error()`], [`warning()`] etc., so panels never
//!   hard-code them and a Light theme gets readable variants.
//! * The Play-mode tint is part of the theme: applied on top of the base
//!   visuals while a session runs.

use becy_runtime::sync::RwLockExt as _;
use bevy_egui::egui::{self, Color32};
use serde::{Deserialize, Serialize};
use std::sync::RwLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ThemeKind {
    #[default]
    Dark,
    Light,
    Custom,
}

impl ThemeKind {
    pub const ALL: [ThemeKind; 3] = [ThemeKind::Dark, ThemeKind::Light, ThemeKind::Custom];
}

/// A user theme: built on Dark or Light, with its own colours.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomTheme {
    pub dark: bool,
    pub accent: [u8; 3],
    pub panel: [u8; 3],
    pub window: [u8; 3],
    pub text: [u8; 3],
    pub corner_radius: u8,
}

impl Default for CustomTheme {
    fn default() -> Self {
        Self {
            dark: true,
            accent: [250, 160, 80],
            panel: [30, 32, 38],
            window: [36, 38, 46],
            text: [220, 222, 228],
            corner_radius: 4,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ThemeSettings {
    pub kind: ThemeKind,
    pub custom: CustomTheme,
}

/// Semantic colours of the active theme.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub error: Color32,
    pub warning: Color32,
    pub success: Color32,
    pub info: Color32,
    pub accent: Color32,
    pub muted: Color32,
    /// Highlight for "waiting for input" states (listening, restart needed).
    pub attention: Color32,
}

impl Palette {
    pub const DARK: Palette = Palette {
        error: Color32::from_rgb(240, 95, 90),
        warning: Color32::from_rgb(240, 170, 70),
        success: Color32::from_rgb(110, 200, 120),
        info: Color32::from_rgb(120, 170, 240),
        accent: Color32::from_rgb(250, 160, 80),
        muted: Color32::from_rgb(140, 140, 150),
        attention: Color32::from_rgb(240, 200, 90),
    };
    pub const LIGHT: Palette = Palette {
        error: Color32::from_rgb(190, 40, 35),
        warning: Color32::from_rgb(170, 100, 0),
        success: Color32::from_rgb(30, 130, 55),
        info: Color32::from_rgb(30, 90, 190),
        accent: Color32::from_rgb(200, 100, 20),
        muted: Color32::from_rgb(110, 110, 120),
        attention: Color32::from_rgb(160, 110, 0),
    };
}

static ACTIVE: RwLock<Palette> = RwLock::new(Palette::DARK);

/// The active palette.
pub fn palette() -> Palette {
    *ACTIVE.read_ok()
}
pub fn error() -> Color32 {
    palette().error
}
pub fn warning() -> Color32 {
    palette().warning
}
pub fn success() -> Color32 {
    palette().success
}
pub fn info() -> Color32 {
    palette().info
}
pub fn accent() -> Color32 {
    palette().accent
}
pub fn muted() -> Color32 {
    palette().muted
}
pub fn attention() -> Color32 {
    palette().attention
}

fn rgb(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

/// The palette a theme uses.
pub fn palette_for(s: &ThemeSettings) -> Palette {
    match s.kind {
        ThemeKind::Dark => Palette::DARK,
        ThemeKind::Light => Palette::LIGHT,
        ThemeKind::Custom => {
            let base = if s.custom.dark {
                Palette::DARK
            } else {
                Palette::LIGHT
            };
            Palette {
                accent: rgb(s.custom.accent),
                ..base
            }
        }
    }
}

/// egui visuals for a theme (without the Play tint).
pub fn visuals(s: &ThemeSettings) -> egui::Visuals {
    let p = palette_for(s);
    let mut v = match s.kind {
        ThemeKind::Dark => becy_dark(),
        ThemeKind::Light => becy_light(),
        ThemeKind::Custom => {
            let c = &s.custom;
            let mut v = if c.dark {
                egui::Visuals::dark()
            } else {
                egui::Visuals::light()
            };
            v.panel_fill = rgb(c.panel);
            v.window_fill = rgb(c.window);
            v.override_text_color = Some(rgb(c.text));
            let r = egui::CornerRadius::same(c.corner_radius);
            v.window_corner_radius = r;
            v.menu_corner_radius = r;
            for w in [
                &mut v.widgets.inactive,
                &mut v.widgets.hovered,
                &mut v.widgets.active,
                &mut v.widgets.open,
                &mut v.widgets.noninteractive,
            ] {
                w.corner_radius = r;
            }
            v
        }
    };
    // Selection is a quiet accent tint with accent-coloured text, so the
    // solid accent stays reserved for the active tool and the one primary
    // action. (Tabs, filters and toggles no longer shout.)
    v.selection.bg_fill = blend(
        v.panel_fill,
        p.accent,
        if v.dark_mode { 0.20 } else { 0.18 },
    );
    v.selection.stroke.color = if v.dark_mode {
        blend(p.accent, Color32::WHITE, 0.35)
    } else {
        blend(p.accent, Color32::BLACK, 0.25)
    };
    v.hyperlink_color = p.info;
    v.warn_fg_color = p.warning;
    v.error_fg_color = p.error;
    v
}

/// Becy Dark: graphite surfaces with an amber accent. Three clear levels
/// (chrome < panel < raised) and sunken inputs, so hierarchy reads without
/// borders everywhere.
fn becy_dark() -> egui::Visuals {
    let mut v = egui::Visuals::dark();
    let c = Color32::from_rgb;
    // Cards / panels; the app chrome and gutters are darker (design::surfaces).
    v.panel_fill = c(26, 28, 33);
    v.window_fill = c(30, 32, 38);
    v.weak_text_color = Some(c(143, 148, 160));
    v.extreme_bg_color = c(17, 18, 22);
    v.faint_bg_color = c(31, 33, 39);
    v.code_bg_color = c(17, 18, 22);
    v.window_stroke = egui::Stroke::new(1.0, c(46, 49, 58));
    v.widgets.noninteractive.bg_fill = c(26, 28, 33);
    v.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0, c(38, 41, 49));
    v.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0, c(190, 194, 203));
    v.widgets.inactive.bg_fill = c(38, 41, 49);
    v.widgets.inactive.weak_bg_fill = c(34, 37, 44);
    v.widgets.inactive.bg_stroke = egui::Stroke::NONE;
    v.widgets.inactive.fg_stroke = egui::Stroke::new(1.0, c(201, 204, 211));
    v.widgets.hovered.bg_fill = c(48, 52, 61);
    v.widgets.hovered.weak_bg_fill = c(44, 48, 57);
    v.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, c(70, 75, 88));
    v.widgets.hovered.fg_stroke = egui::Stroke::new(1.5, c(236, 238, 242));
    v.widgets.active.bg_fill = c(56, 60, 70);
    v.widgets.active.weak_bg_fill = c(54, 58, 68);
    v.widgets.active.bg_stroke = egui::Stroke::new(1.0, c(90, 96, 110));
    v.widgets.open.weak_bg_fill = c(44, 48, 57);
    v.widgets.open.bg_stroke = egui::Stroke::new(1.0, c(70, 75, 88));
    v
}

/// Becy Light: white cards on a grey desk, with the same structure as Dark:
/// hairline borders, sunken inputs, quiet buttons.
fn becy_light() -> egui::Visuals {
    let mut v = egui::Visuals::light();
    let c = Color32::from_rgb;
    let line = |g| egui::Stroke::new(1.0, g);
    v.panel_fill = c(252, 252, 253);
    v.window_fill = c(255, 255, 255);
    v.weak_text_color = Some(c(96, 100, 112));
    v.extreme_bg_color = c(241, 242, 245);
    v.faint_bg_color = c(246, 247, 249);
    v.code_bg_color = c(241, 242, 245);
    v.window_stroke = line(c(214, 216, 222));
    v.widgets.noninteractive.bg_fill = c(252, 252, 253);
    v.widgets.noninteractive.bg_stroke = line(c(226, 228, 233));
    v.widgets.noninteractive.fg_stroke = line(c(58, 61, 70));
    v.widgets.inactive.bg_fill = c(228, 230, 235);
    v.widgets.inactive.weak_bg_fill = c(239, 240, 244);
    v.widgets.inactive.bg_stroke = egui::Stroke::NONE;
    v.widgets.inactive.fg_stroke = line(c(52, 55, 64));
    v.widgets.hovered.bg_fill = c(218, 221, 228);
    v.widgets.hovered.weak_bg_fill = c(229, 231, 237);
    v.widgets.hovered.bg_stroke = line(c(196, 200, 209));
    v.widgets.hovered.fg_stroke = egui::Stroke::new(1.5, c(22, 24, 30));
    v.widgets.active.bg_fill = c(206, 210, 219);
    v.widgets.active.weak_bg_fill = c(217, 220, 228);
    v.widgets.active.bg_stroke = line(c(176, 181, 192));
    v.widgets.active.fg_stroke = egui::Stroke::new(1.5, c(16, 18, 24));
    v.widgets.open.weak_bg_fill = c(229, 231, 237);
    v.widgets.open.bg_stroke = line(c(196, 200, 209));
    v
}

/// Linear mix of two colours (`t` = share of `b`).
pub fn blend(a: Color32, b: Color32, t: f32) -> Color32 {
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}

/// Tint visuals while a Play/Simulate session runs (edits revert on Stop).
pub fn play_tint(mut v: egui::Visuals) -> egui::Visuals {
    let tint = |c: Color32| {
        if v.dark_mode {
            Color32::from_rgb(
                c.r().saturating_sub(4),
                c.g().saturating_add(6),
                c.b().saturating_add(14),
            )
        } else {
            Color32::from_rgb(c.r().saturating_sub(18), c.g().saturating_sub(6), c.b())
        }
    };
    v.panel_fill = tint(v.panel_fill);
    v.window_fill = tint(v.window_fill);
    v.extreme_bg_color = tint(v.extreme_bg_color);
    v
}

/// Apply a theme to egui and make its palette active.
pub fn apply(ctx: &egui::Context, s: &ThemeSettings, live: bool) {
    apply_mix(ctx, s, if live { 1.0 } else { 0.0 });
}

/// Visuals `k` of the way (0..1) from the theme to its Play tint.
pub fn play_tint_mix(v: egui::Visuals, k: f32) -> egui::Visuals {
    if k <= 0.0 {
        return v;
    }
    let t = play_tint(v.clone());
    if k >= 1.0 {
        return t;
    }
    let mut out = v;
    out.panel_fill = blend(out.panel_fill, t.panel_fill, k);
    out.window_fill = blend(out.window_fill, t.window_fill, k);
    out.extreme_bg_color = blend(out.extreme_bg_color, t.extreme_bg_color, k);
    out
}

/// Apply a theme with the Play tint at `k` (the tint fades in with Play's
/// power-on and out with Stop, see `ux::apply_style`).
pub fn apply_mix(ctx: &egui::Context, s: &ThemeSettings, k: f32) {
    *ACTIVE.write_ok() = palette_for(s);
    ctx.set_visuals(play_tint_mix(visuals(s), k));
    ctx.all_styles_mut(crate::design::apply_tokens);
}
