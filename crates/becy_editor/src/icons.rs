//! Editor icons: the Phosphor icon font (MIT), installed into egui's fonts
//! once, so every icon renders the same everywhere (no emoji / font luck).
//!
//! * `icons::PLAY`, `icons::CUBE`… are the regular (outline) glyphs, usable
//!   inside any text: `format!("{} Play", icons::PLAY)`.
//! * [`filled`] renders a glyph from the filled variant (the Play button).
//! * [`tool`], [`entity`], [`component`] and [`asset`] map editor concepts
//!   to an icon and an identifying colour, so the same thing looks the same
//!   in the tool rail, Hierarchy, Inspector and Assets.

pub use egui_phosphor::regular::*;

use crate::design::Tone;
use bevy_egui::egui::{self, Color32, FontFamily, RichText};

const FILL_FAMILY: &str = "phosphor-fill";
const BOLD_FAMILY: &str = "becy-bold";

/// Install the icon fonts into `ctx` once (cheap to call every frame).
pub fn ensure(ctx: &egui::Context) {
    let id = egui::Id::new("becy_icons_installed");
    if ctx.data(|d| d.get_temp::<u64>(id)).is_none() {
        install(ctx);
        let pass = ctx.cumulative_pass_nr();
        ctx.data_mut(|d| d.insert_temp(id, pass));
    }
}

/// Fonts set with `set_fonts` apply from the next pass: until then the
/// named fill family doesn't exist and must not be used.
fn fill_ready(ctx: &egui::Context) -> bool {
    let pass = ctx.cumulative_pass_nr();
    ctx.data(|d| d.get_temp::<u64>(egui::Id::new("becy_icons_installed")))
        .is_some_and(|p| pass > p)
}

/// The font for a filled glyph (the regular font until the fill font is live).
pub fn fill_font(ctx: &egui::Context, size: f32) -> egui::FontId {
    if fill_ready(ctx) {
        egui::FontId::new(size, FontFamily::Name(FILL_FAMILY.into()))
    } else {
        egui::FontId::proportional(size)
    }
}

/// The bold face, for titles (regular until the fonts are live).
pub fn bold_font(ctx: &egui::Context, size: f32) -> egui::FontId {
    if fill_ready(ctx) {
        egui::FontId::new(size, FontFamily::Name(BOLD_FAMILY.into()))
    } else {
        egui::FontId::proportional(size)
    }
}

/// Add the interface and icon fonts to egui.
pub fn install(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    egui_phosphor::add_font_bytes_as_family(
        &mut fonts,
        FILL_FAMILY,
        egui_phosphor::Variant::Fill.font_bytes(),
    );
    // The interface is set in Fira Sans / Fira Mono (OFL, assets/fonts): egui's
    // own face is a light weight that washes out at these sizes.
    for (name, bytes, family) in [
        (
            "fira-sans",
            include_bytes!("../assets/fonts/FiraSans-Regular.ttf").as_slice(),
            FontFamily::Proportional,
        ),
        (
            "fira-mono",
            include_bytes!("../assets/fonts/FiraMono-Medium.ttf").as_slice(),
            FontFamily::Monospace,
        ),
    ] {
        fonts.font_data.insert(
            name.into(),
            std::sync::Arc::new(egui::FontData::from_static(bytes)),
        );
        fonts
            .families
            .entry(family)
            .or_default()
            .insert(0, name.into());
    }
    add_system_fallbacks(&mut fonts);
    fonts.font_data.insert(
        "fira-sans-bold".into(),
        std::sync::Arc::new(egui::FontData::from_static(include_bytes!(
            "../assets/fonts/FiraSans-Bold.ttf"
        ))),
    );
    let mut bold = vec!["fira-sans-bold".to_string()];
    bold.extend(
        fonts
            .families
            .get(&FontFamily::Proportional)
            .cloned()
            .unwrap_or_default(),
    );
    fonts
        .families
        .insert(FontFamily::Name(BOLD_FAMILY.into()), bold);
    ctx.set_fonts(fonts);
}

/// System fonts tried, in order, as fallbacks after egui's own fonts, so
/// names and text in Chinese, Japanese, Korean and common symbols (✓ → ★)
/// render instead of empty boxes. Only files that exist are loaded. (Korean
/// on macOS would need AppleSDGothicNeo, 55 MB, so it is left out there.)
const SYSTEM_FALLBACKS: &[&str] = &[
    // macOS
    "/System/Library/Fonts/Hiragino Sans GB.ttc",
    "/System/Library/Fonts/Apple Symbols.ttf",
    // Windows
    "C:\\Windows\\Fonts\\msyh.ttc",
    "C:\\Windows\\Fonts\\YuGothR.ttc",
    "C:\\Windows\\Fonts\\malgun.ttf",
    "C:\\Windows\\Fonts\\seguisym.ttf",
    // Linux
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
];

fn add_system_fallbacks(fonts: &mut egui::FontDefinitions) {
    // Read once per process (pop-out windows install fonts into their own contexts).
    static LOADED: std::sync::OnceLock<Vec<(String, std::sync::Arc<egui::FontData>)>> =
        std::sync::OnceLock::new();
    let loaded = LOADED.get_or_init(|| {
        SYSTEM_FALLBACKS
            .iter()
            .enumerate()
            .filter_map(|(i, path)| {
                std::fs::read(path).ok().map(|bytes| {
                    (
                        format!("system-fallback-{i}"),
                        std::sync::Arc::new(egui::FontData::from_owned(bytes)),
                    )
                })
            })
            .collect()
    });
    for (name, data) in loaded {
        fonts.font_data.insert(name.clone(), data.clone());
        for family in [FontFamily::Proportional, FontFamily::Monospace] {
            fonts.families.entry(family).or_default().push(name.clone());
        }
    }
}

/// A glyph from the filled variant.
pub fn filled(ctx: &egui::Context, icon: &str, size: f32) -> RichText {
    RichText::new(icon).font(fill_font(ctx, size))
}

/// Category colours (identity, not state): shared by Hierarchy, Inspector
/// and Assets.
pub mod hue {
    use bevy_egui::egui::Color32;
    pub const CAMERA: Color32 = Color32::from_rgb(106, 168, 240);
    pub const LIGHT: Color32 = Color32::from_rgb(232, 192, 90);
    pub const MESH: Color32 = Color32::from_rgb(150, 156, 168);
    pub const PHYSICS: Color32 = Color32::from_rgb(94, 194, 154);
    pub const UI: Color32 = Color32::from_rgb(180, 139, 232);
    pub const AUDIO: Color32 = Color32::from_rgb(232, 128, 170);
    pub const FX: Color32 = Color32::from_rgb(240, 140, 90);
    pub const LOGIC: Color32 = Color32::from_rgb(120, 200, 220);
    pub const PREFAB: Color32 = Color32::from_rgb(195, 168, 245);
    pub const TRANSFORM: Color32 = Color32::from_rgb(106, 168, 240);
}

/// The icon of a built-in tool (plugins' tools fall back to a wrench).
pub fn tool(id: &str) -> &'static str {
    match id {
        "Select" => CURSOR,
        "Move" => ARROWS_OUT_CARDINAL,
        "Rotate" => ARROW_CLOCKWISE,
        "Scale" => ARROWS_OUT,
        "Universal" | "Transform" => BOUNDING_BOX,
        "Pan" => HAND,
        "Orbit" => PLANET,
        "Measure" => RULER,
        "Collider" => CUBE_TRANSPARENT,
        "Stamp" => STACK,
        _ => WRENCH,
    }
}

/// Icon + colour for a component, from its type path / category.
pub fn component(type_path: &str, category: Option<&str>) -> (&'static str, Color32) {
    let short = type_path.rsplit("::").next().unwrap_or(type_path);
    let cat = category.unwrap_or("").to_lowercase();
    let t = short.to_lowercase();
    if t == "transform" {
        return (ARROWS_OUT_CARDINAL, hue::TRANSFORM);
    }
    if t.contains("camera") {
        return (VIDEO_CAMERA, hue::CAMERA);
    }
    if t.contains("light") || cat.contains("light") {
        return (LIGHTBULB, hue::LIGHT);
    }
    if t.contains("character") {
        return (PERSON_SIMPLE_RUN, hue::PHYSICS);
    }
    if t.contains("collider")
        || t.contains("physics")
        || t.contains("body")
        || cat.contains("physics")
    {
        return (SHAPES, hue::PHYSICS);
    }
    if t.contains("animat") || cat.contains("animation") {
        return (FILM_STRIP, hue::FX);
    }
    if t.contains("audio") || t.contains("sound") || cat.contains("audio") {
        return (SPEAKER_HIGH, hue::AUDIO);
    }
    if t.contains("particle") || t.contains("emitter") || cat.contains("effect") {
        return (SPARKLE, hue::FX);
    }
    if t.starts_with("ui") || cat.starts_with("ui") {
        return (APP_WINDOW, hue::UI);
    }
    if t.contains("nav") || cat.contains("navigation") {
        return (PATH, hue::LOGIC);
    }
    if t.contains("material")
        || t.contains("mesh")
        || t.contains("model")
        || cat.contains("rendering")
    {
        return (CUBE, hue::MESH);
    }
    if t.contains("ai") || t.contains("controller") {
        return (ROBOT, hue::LOGIC);
    }
    (PUZZLE_PIECE, hue::LOGIC)
}

/// What kind of object an entity is (Hierarchy rows).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntityKind {
    Camera,
    Light,
    Ui,
    Audio,
    Effect,
    Physics,
    Prefab,
    Mesh,
    Empty,
}

impl EntityKind {
    pub fn icon(self) -> (&'static str, Color32) {
        match self {
            EntityKind::Camera => (VIDEO_CAMERA, hue::CAMERA),
            EntityKind::Light => (LIGHTBULB, hue::LIGHT),
            EntityKind::Ui => (APP_WINDOW, hue::UI),
            EntityKind::Audio => (SPEAKER_HIGH, hue::AUDIO),
            EntityKind::Effect => (SPARKLE, hue::FX),
            EntityKind::Physics => (SHAPES, hue::PHYSICS),
            EntityKind::Prefab => (PACKAGE, hue::PREFAB),
            EntityKind::Mesh => (CUBE, hue::MESH),
            EntityKind::Empty => (CROSSHAIR_SIMPLE, Tone::Neutral.color()),
        }
    }
}

/// Classify an entity for its Hierarchy icon.
pub fn entity(world: &bevy::prelude::World, e: bevy::prelude::Entity) -> EntityKind {
    use becy_runtime::prelude::*;
    let has = |tid: std::any::TypeId| {
        world
            .components()
            .get_id(tid)
            .is_some_and(|c| world.entity(e).contains_id(c))
    };
    use std::any::TypeId as T;
    if has(T::of::<GameCamera>()) {
        EntityKind::Camera
    } else if has(T::of::<LightKind>()) {
        EntityKind::Light
    } else if has(T::of::<becy_runtime::prefab::PrefabInstance>()) {
        EntityKind::Prefab
    } else if has(T::of::<bevy::prelude::Node>()) {
        EntityKind::Ui
    } else if has(T::of::<becy_runtime::audio::AudioEmitter>()) {
        EntityKind::Audio
    } else if has(T::of::<becy_runtime::vfx::ParticleEmitter>()) {
        EntityKind::Effect
    } else if has(T::of::<PhysicsBody>()) || has(T::of::<becy_runtime::physics::CharacterBody>()) {
        EntityKind::Physics
    } else if has(T::of::<bevy::prelude::Mesh3d>())
        || has(T::of::<becy_runtime::assets::ModelInstance>())
    {
        EntityKind::Mesh
    } else {
        EntityKind::Empty
    }
}

/// Icon + colour for an asset kind.
pub fn asset(kind: crate::assets::AssetKind) -> (&'static str, Color32) {
    use crate::assets::AssetKind as K;
    match kind {
        K::Scene => (FILM_SLATE, Tone::Accent.color()),
        K::Prefab => (PACKAGE, hue::PREFAB),
        K::Model => (CUBE, hue::CAMERA),
        K::Texture => (IMAGE, hue::PHYSICS),
        K::Material => (CIRCLE_HALF, hue::FX),
        K::Shader => (CODE, hue::UI),
        K::Audio => (WAVEFORM, hue::AUDIO),
        K::Font => (TEXT_T, hue::MESH),
        K::Animation => (FILM_STRIP, hue::FX),
        K::Script => (FILE_CODE, hue::LOGIC),
        K::Data => (FILE_TEXT, hue::MESH),
        K::Other => (FILE, hue::MESH),
    }
}
