//! Inspector metadata as reflection attributes.
//!
//! These live in the runtime crate (not the editor) so game code can annotate
//! its components without depending on the editor. They are plain data read
//! through `bevy_reflect` custom attributes; shipped games simply ignore them.
//!
//! ```ignore
//! /// Hit points. (Doc comments become Inspector tooltips.)
//! #[derive(Component, Reflect, Default)]
//! #[reflect(Component, Default, @ComponentCategory("Gameplay"))]
//! pub struct Health {
//!     #[reflect(@DisplayName("HP"), @InspectorRange::new(0.0, 500.0), @Slider)]
//!     pub current: f32,
//!     #[reflect(@ReadOnly)]
//!     pub last_damage_source: Option<Entity>,
//!     #[reflect(@Category("Regeneration"))]
//!     pub regen_per_second: f32,
//! }
//! ```

use bevy::prelude::*;
use bevy::reflect::TypeInfo;
use bevy::reflect::attributes::CustomAttributes;

/// Label shown instead of the field name.
#[derive(Reflect, Clone, Copy, Debug)]
pub struct DisplayName(pub &'static str);

/// Hover text (doc comments are used automatically when present).
#[derive(Reflect, Clone, Copy, Debug)]
pub struct Tooltip(pub &'static str);

/// Allowed numeric range (and drag step). Values are clamped while editing.
#[derive(Reflect, Clone, Copy, Debug)]
pub struct InspectorRange {
    pub min: f64,
    pub max: f64,
    pub step: f64,
}

impl InspectorRange {
    pub const fn new(min: f64, max: f64) -> Self {
        Self {
            min,
            max,
            step: 0.0,
        }
    }
    pub const fn step(mut self, step: f64) -> Self {
        self.step = step;
        self
    }
}

/// Draw a slider instead of a drag field (needs an [`InspectorRange`]).
#[derive(Reflect, Clone, Copy, Debug, Default)]
pub struct Slider;

/// Not shown in the Inspector (still saved and reflected).
#[derive(Reflect, Clone, Copy, Debug, Default)]
pub struct Hidden;

/// Shown but not editable.
#[derive(Reflect, Clone, Copy, Debug, Default)]
pub struct ReadOnly;

/// The unit shown after a number in the Inspector: `#[reflect(@Unit("m/s"))]`.
/// Without it, Becy reads the unit from the doc comment or the field name.
#[derive(Reflect, Clone, Copy, Debug)]
pub struct Unit(pub &'static str);

/// A `u32` bit mask of collision layers: shown as named layer checkboxes
/// (names from Project Settings › Physics).
#[derive(Reflect, Clone, Copy, Debug, Default)]
pub struct LayerMask;

/// Groups fields under a sub-heading within the component.
#[derive(Reflect, Clone, Copy, Debug)]
pub struct Category(pub &'static str);

/// Type-level: where the component appears in the component library
/// ("Gameplay", "Rendering/Lighting", …). Defaults to a category derived
/// from the crate.
#[derive(Reflect, Clone, Copy, Debug)]
pub struct ComponentCategory(pub &'static str);

/// Type-level custom attributes of structs, tuple structs and enums.
pub fn type_attributes(info: &TypeInfo) -> Option<&CustomAttributes> {
    match info {
        TypeInfo::Struct(s) => Some(s.custom_attributes()),
        TypeInfo::TupleStruct(s) => Some(s.custom_attributes()),
        TypeInfo::Enum(e) => Some(e.custom_attributes()),
        _ => None,
    }
}

/// Library category of a reflected component type.
pub fn component_category(info: &TypeInfo) -> String {
    if let Some(c) = type_attributes(info).and_then(|a| a.get::<ComponentCategory>()) {
        return c.0.to_string();
    }
    let path = info.type_path();
    let krate = path.split("::").next().unwrap_or("");
    let short = info.type_path_table().short_path();
    match krate {
        "bevy_transform" => "Transform",
        "bevy_light" | "bevy_pbr" if short.contains("Light") || short.contains("Shadow") => {
            "Rendering/Lighting"
        }
        "bevy_camera" | "bevy_core_pipeline" | "bevy_render" | "bevy_post_process"
        | "bevy_anti_alias" => "Rendering/Camera",
        "bevy_pbr" | "bevy_mesh" | "bevy_light" | "bevy_material" | "bevy_sprite"
        | "bevy_sprite_render" | "bevy_image" => "Rendering",
        "bevy_ui" | "bevy_ui_widgets" | "bevy_ui_render" | "bevy_text" | "bevy_feathers" => "UI",
        "bevy_audio" => "Audio",
        "bevy_animation" => "Animation",
        "bevy_picking" | "bevy_input" | "bevy_input_focus" | "bevy_gilrs" => "Input",
        "bevy_window" | "bevy_winit" | "bevy_a11y" => "Window",
        "becy_runtime" => "Scene",
        k if k.starts_with("bevy") => "Engine",
        _ => "Gameplay",
    }
    .to_string()
}

/// Name shown for a type: its `@DisplayName` if set, else the short type name.
pub fn display_name(info: &TypeInfo) -> String {
    type_attributes(info)
        .and_then(|a| a.get::<DisplayName>())
        .map(|d| d.0.to_string())
        .unwrap_or_else(|| info.type_path_table().short_path().to_string())
}

/// One-line description from the type's doc comment.
pub fn type_summary(info: &TypeInfo) -> Option<String> {
    let docs = info.docs()?;
    let first = docs.trim().split("\n\n").next()?.trim().replace('\n', " ");
    (!first.is_empty()).then_some(first)
}

/// Registers the attribute types (so they appear in the registry/inspector).
pub fn register(app: &mut App) {
    app.register_type::<DisplayName>()
        .register_type::<Tooltip>()
        .register_type::<InspectorRange>()
        .register_type::<Slider>()
        .register_type::<Hidden>()
        .register_type::<ReadOnly>()
        .register_type::<Category>()
        .register_type::<ComponentCategory>();
}
