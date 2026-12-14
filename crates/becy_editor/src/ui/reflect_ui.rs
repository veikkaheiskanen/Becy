//! Generic property editor driven entirely by `bevy_reflect`.
//!
//! Any `#[derive(Reflect)]` type gets an editor for free. Common leaf types
//! (numbers, vectors, colours, entity references…) get dedicated widgets;
//! everything else is walked structurally (struct → fields, enum → variant
//! picker + fields, list → items).

use becy_runtime::inspect::{
    Category, DisplayName, Hidden, InspectorRange, ReadOnly, Slider, Tooltip, Unit,
};
use becy_runtime::{AssetFilter, AssetUuid, EditorId, ObjectRef};
use bevy::prelude::*;
use bevy::reflect::enums::{DynamicEnum, DynamicVariant, Enum, VariantInfo};
use bevy::reflect::structs::DynamicStruct;
use bevy::reflect::tuple::DynamicTuple;
use bevy::reflect::{ReflectMut, TypeInfo, TypeRegistry};
use bevy_egui::egui::{self, Color32, DragValue, Ui};
use std::any::TypeId;

pub struct ReflectCx<'a> {
    pub registry: &'a TypeRegistry,
    /// Scene entities and their display names, for entity-reference pickers.
    pub entities: &'a [(Entity, String)],
    /// Scene objects by stable id, for [`ObjectRef`] pickers.
    pub objects: &'a [(Entity, EditorId, String)],
    /// Known assets, for asset-reference pickers.
    pub assets: &'a [AssetEntry],
    /// Accepted asset kind for the field being drawn (from `#[reflect(@AssetFilter(..))]`).
    pub asset_filter: std::cell::Cell<Option<&'static str>>,
    /// Prefab override paths for the component being drawn (`.current`, `.translation.x`).
    pub overrides: std::cell::RefCell<Vec<String>>,
    /// Reflection path of the field being drawn.
    pub path: std::cell::RefCell<String>,
    /// Revert/apply requested from a field's context menu: (path, action).
    pub field_action: std::cell::RefCell<Option<(String, FieldAction)>>,
    /// Custom inspectors registered by the project / plugins.
    pub custom: Option<&'a super::custom::InspectorRegistry>,
    /// Numeric constraint of the field being drawn (from `@InspectorRange`, `@Slider`).
    pub range: std::cell::Cell<Option<(InspectorRange, bool)>>,
    /// Hover text of the field being drawn (doc comment or `@Tooltip`).
    pub tooltip: std::cell::Cell<Option<&'static str>>,
    /// The field being drawn is a collision layer mask (`@LayerMask`).
    pub layer_mask: std::cell::Cell<bool>,
    /// The project's collision layer names (Project Settings › Physics).
    pub layer_names: &'a [String],
    /// The default value of the component being drawn: fields that differ
    /// show a "changed" dot and a reset button.
    pub defaults: std::cell::RefCell<Option<Box<dyn PartialReflect>>>,
    /// Unit of the numeric field being drawn ("m", "s", "°"…).
    pub unit: std::cell::Cell<Option<&'static str>>,
}

impl<'a> ReflectCx<'a> {
    /// A context with no prefab overrides or custom inspectors.
    pub fn new(
        registry: &'a TypeRegistry,
        entities: &'a [(Entity, String)],
        assets: &'a [AssetEntry],
    ) -> Self {
        Self {
            registry,
            entities,
            objects: &[],
            assets,
            asset_filter: Default::default(),
            overrides: Default::default(),
            path: Default::default(),
            field_action: Default::default(),
            custom: None,
            range: Default::default(),
            tooltip: Default::default(),
            layer_mask: Default::default(),
            layer_names: &[],
            defaults: Default::default(),
            unit: Default::default(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FieldAction {
    Revert,
    Apply,
}

impl ReflectCx<'_> {
    fn is_overridden(&self) -> bool {
        let p = self.path.borrow();
        let prefix = format!("{p}.");
        self.overrides
            .borrow()
            .iter()
            .any(|o| *o == *p || o.starts_with(&prefix) || o.is_empty())
    }
    /// Run `f` with `seg` appended to the current path.
    fn with_segment<R>(&self, seg: &str, f: impl FnOnce() -> R) -> R {
        let len = self.path.borrow().len();
        self.path.borrow_mut().push_str(seg);
        let r = f();
        self.path.borrow_mut().truncate(len);
        r
    }
}

pub const OVERRIDE_COLOR: Color32 = Color32::from_rgb(110, 170, 255);

#[derive(Clone)]
pub struct AssetEntry {
    pub id: AssetUuid,
    pub name: String,
    pub path: String,
    pub kind: crate::assets::AssetKind,
}

pub fn pretty(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for (i, part) in name.split('_').filter(|p| !p.is_empty()).enumerate() {
        if i > 0 {
            out.push(' ');
        }
        let mut chars = part.chars();
        if let Some(c) = chars.next() {
            if i == 0 {
                out.extend(c.to_uppercase())
            } else {
                out.push(c)
            }
            out.push_str(chars.as_str());
        }
    }
    if out.is_empty() {
        name.to_string()
    } else {
        out
    }
}

fn type_id_of(value: &dyn PartialReflect) -> Option<TypeId> {
    value.get_represented_type_info().map(|i| i.type_id())
}

/// Types drawn on a single line next to their label.
fn is_inline(value: &dyn PartialReflect) -> bool {
    let Some(t) = type_id_of(value) else {
        return false;
    };
    let inline = [
        TypeId::of::<f32>(),
        TypeId::of::<f64>(),
        TypeId::of::<bool>(),
        TypeId::of::<String>(),
        TypeId::of::<i8>(),
        TypeId::of::<i16>(),
        TypeId::of::<i32>(),
        TypeId::of::<i64>(),
        TypeId::of::<u8>(),
        TypeId::of::<u16>(),
        TypeId::of::<u32>(),
        TypeId::of::<u64>(),
        TypeId::of::<usize>(),
        TypeId::of::<isize>(),
        TypeId::of::<Vec2>(),
        TypeId::of::<Vec3>(),
        TypeId::of::<Vec4>(),
        TypeId::of::<Quat>(),
        TypeId::of::<Color>(),
        TypeId::of::<Entity>(),
        TypeId::of::<Name>(),
        TypeId::of::<AssetUuid>(),
        TypeId::of::<IVec2>(),
        TypeId::of::<IVec3>(),
        TypeId::of::<UVec2>(),
    ];
    if inline.contains(&t) {
        return true;
    }
    match value.reflect_ref() {
        bevy::reflect::ReflectRef::Opaque(_) => true,
        bevy::reflect::ReflectRef::Enum(e) => {
            // Unit enums and Option<leaf> / single-field tuple variants render
            // inline (must match `enum_editor`, which lays out named fields below).
            e.field_len() == 0
                || (e.field_len() == 1
                    && e.name_at(0).is_none()
                    && e.field_at(0).is_some_and(is_inline))
        }
        _ => false,
    }
}

/// Build a default value for `type_id` using registry type data.
pub fn default_value(registry: &TypeRegistry, type_id: TypeId) -> Option<Box<dyn PartialReflect>> {
    if type_id == TypeId::of::<Entity>() {
        return Some(Box::new(Entity::PLACEHOLDER));
    }
    let reg = registry.get(type_id)?;
    if let Some(d) = reg.data::<ReflectDefault>() {
        return Some(d.default().into_partial_reflect());
    }
    // Fall back to structural defaults (e.g. Option<T> → None, structs of defaultable fields).
    match reg.type_info() {
        TypeInfo::Enum(info) => {
            let unit = info.iter().find(|v| matches!(v, VariantInfo::Unit(_)))?;
            let mut de = DynamicEnum::new(unit.name(), DynamicVariant::Unit);
            de.set_represented_type(Some(reg.type_info()));
            Some(Box::new(de))
        }
        TypeInfo::Struct(info) => {
            let mut ds = DynamicStruct::default();
            for f in info.iter() {
                ds.insert_boxed(f.name(), default_value(registry, f.type_id())?);
            }
            ds.set_represented_type(Some(reg.type_info()));
            Some(Box::new(ds))
        }
        _ => None,
    }
}

fn variant_default(registry: &TypeRegistry, variant: &VariantInfo) -> Option<DynamicVariant> {
    Some(match variant {
        VariantInfo::Unit(_) => DynamicVariant::Unit,
        VariantInfo::Struct(s) => {
            let mut ds = DynamicStruct::default();
            for f in s.iter() {
                ds.insert_boxed(f.name(), default_value(registry, f.type_id())?);
            }
            DynamicVariant::Struct(ds)
        }
        VariantInfo::Tuple(t) => {
            let mut dt = DynamicTuple::default();
            for f in t.iter() {
                dt.insert_boxed(default_value(registry, f.type_id())?);
            }
            DynamicVariant::Tuple(dt)
        }
    })
}

/// The room left on this row for a widget that would like `want`.
fn row_room(ui: &Ui, want: f32) -> f32 {
    let left = ui
        .available_size_before_wrap()
        .x
        .min(ui.clip_rect().right() - 4.0 - ui.cursor().left());
    // Too little to be useful: take a new line (wrapped rows) instead.
    if left < 56.0 {
        want.min(120.0)
    } else {
        want.min(left)
    }
}

/// The width of each of `n` fields sharing the rest of the row evenly.
fn axis_w(ui: &Ui, n: usize) -> f32 {
    ((ui.available_width() - ui.spacing().item_spacing.x * (n as f32 - 1.0)) / n as f32)
        .floor()
        .clamp(52.0, 110.0)
}

/// One axis of a vector: a coloured axis tag joined to a frameless number
/// field in a sunken well (`[X| 0.00]`). Drag the field to scrub.
fn axis_drag<T: egui::emath::Numeric>(
    ui: &mut Ui,
    v: &mut T,
    label: &str,
    color: Color32,
    speed: f64,
    w: f32,
) -> bool {
    let s = crate::design::surfaces_of(ui);
    let mut changed = false;
    egui::Frame::new()
        .fill(s.sunken)
        .stroke(egui::Stroke::new(1.0, s.border))
        .corner_radius(egui::CornerRadius::same(crate::design::radius::SM))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            // The field is exactly a row high, so fields in a row line up.
            ui.spacing_mut().interact_size.y = 20.0;
            ui.spacing_mut().button_padding = egui::vec2(2.0, 1.0);
            ui.horizontal(|ui| {
                let (tag, _) = ui.allocate_exact_size(egui::vec2(16.0, 20.0), egui::Sense::hover());
                ui.painter().rect_filled(
                    tag,
                    egui::CornerRadius {
                        nw: 3,
                        sw: 3,
                        ne: 0,
                        se: 0,
                    },
                    color.gamma_multiply(if s.dark { 0.10 } else { 0.18 }),
                );
                ui.painter().text(
                    tag.center(),
                    egui::Align2::CENTER_CENTER,
                    label,
                    egui::FontId::proportional(10.5),
                    color,
                );
                ui.scope(|ui| {
                    let states = &mut ui.visuals_mut().widgets;
                    for st in [
                        &mut states.inactive,
                        &mut states.hovered,
                        &mut states.active,
                    ] {
                        st.weak_bg_fill = Color32::TRANSPARENT;
                        st.bg_fill = Color32::TRANSPARENT;
                        st.bg_stroke = egui::Stroke::NONE;
                    }
                    ui.spacing_mut().interact_size.x = w - 18.0;
                    if w < 64.0 {
                        ui.style_mut().override_font_id = Some(egui::FontId::proportional(11.5));
                    }
                    changed = ui
                        .add(DragValue::new(v).speed(speed).max_decimals(3))
                        .changed();
                });
            });
        });
    changed
}

const RED: Color32 = Color32::from_rgb(230, 90, 90);
const GREEN: Color32 = Color32::from_rgb(110, 200, 110);
const BLUE: Color32 = Color32::from_rgb(100, 150, 240);
const GREY: Color32 = Color32::from_rgb(170, 170, 170);

/// Draws an editor for `value`. Returns true if it changed.
pub fn edit(ui: &mut Ui, value: &mut dyn PartialReflect, cx: &ReflectCx, id: egui::Id) -> bool {
    // ---- custom inspectors registered for this type
    if let (Some(custom), Some(t)) = (cx.custom, type_id_of(value)) {
        if let Some(f) = custom.get(t) {
            return f(ui, value, cx, id);
        }
    }
    edit_default(ui, value, cx, id)
}

/// The built-in editor for `value`, bypassing custom inspectors for this
/// value (custom inspectors call this to draw parts of their type).
pub fn edit_default(
    ui: &mut Ui,
    value: &mut dyn PartialReflect,
    cx: &ReflectCx,
    id: egui::Id,
) -> bool {
    // ---- leaf types with dedicated widgets
    if cx.layer_mask.take() {
        if let Some(v) = value.try_downcast_mut::<u32>() {
            return layer_mask_widget(ui, v, cx.layer_names, id);
        }
    }
    let range = cx.range.take();
    let suffix = cx
        .unit
        .take()
        .map(|u| {
            if u == "°" {
                u.to_string()
            } else {
                format!(" {u}")
            }
        })
        .unwrap_or_default();
    macro_rules! num {
        ($($t:ty => $speed:expr),*) => {$(
            if let Some(v) = value.try_downcast_mut::<$t>() {
                return match range {
                    Some((r, true)) => {
                        let mut s = egui::Slider::new(v, (r.min as $t)..=(r.max as $t)).suffix(suffix.clone());
                        if r.step > 0.0 { s = s.step_by(r.step) }
                        ui.add(s).changed()
                    }
                    Some((r, false)) => {
                        let speed = if r.step > 0.0 { r.step } else { $speed };
                        ui.add(DragValue::new(v).speed(speed).range((r.min as $t)..=(r.max as $t)).suffix(suffix.clone())).changed()
                    }
                    None => ui.add(DragValue::new(v).speed($speed).suffix(suffix.clone())).changed(),
                };
            }
        )*};
    }
    num!(f32 => 0.02, f64 => 0.02, i8 => 0.2, i16 => 0.2, i32 => 0.2, i64 => 0.2,
         u8 => 0.2, u16 => 0.2, u32 => 0.2, u64 => 0.2, usize => 0.2, isize => 0.2);

    if let Some(v) = value.try_downcast_mut::<bool>() {
        return crate::design::toggle(ui, v).changed();
    }
    if let Some(v) = value.try_downcast_mut::<String>() {
        return ui
            .add(egui::TextEdit::singleline(v).desired_width(row_room(ui, 280.0)))
            .changed();
    }
    if let Some(n) = value.try_downcast_mut::<Name>() {
        let mut s = n.as_str().to_string();
        if ui
            .add(egui::TextEdit::singleline(&mut s).desired_width(row_room(ui, 280.0)))
            .changed()
        {
            n.set(s);
            return true;
        }
        return false;
    }
    if let Some(v) = value.try_downcast_mut::<Vec2>() {
        return ui
            .horizontal(|ui| {
                let w = axis_w(ui, 2);
                axis_drag(ui, &mut v.x, "X", RED, 0.02, w)
                    | axis_drag(ui, &mut v.y, "Y", GREEN, 0.02, w)
            })
            .inner;
    }
    if let Some(v) = value.try_downcast_mut::<Vec3>() {
        return ui
            .horizontal(|ui| {
                let w = axis_w(ui, 3);
                axis_drag(ui, &mut v.x, "X", RED, 0.02, w)
                    | axis_drag(ui, &mut v.y, "Y", GREEN, 0.02, w)
                    | axis_drag(ui, &mut v.z, "Z", BLUE, 0.02, w)
            })
            .inner;
    }
    if let Some(v) = value.try_downcast_mut::<Vec4>() {
        return ui
            .horizontal(|ui| {
                let w = axis_w(ui, 4);
                axis_drag(ui, &mut v.x, "X", RED, 0.02, w)
                    | axis_drag(ui, &mut v.y, "Y", GREEN, 0.02, w)
                    | axis_drag(ui, &mut v.z, "Z", BLUE, 0.02, w)
                    | axis_drag(ui, &mut v.w, "W", GREY, 0.02, w)
            })
            .inner;
    }
    if let Some(v) = value.try_downcast_mut::<IVec3>() {
        return ui
            .horizontal(|ui| {
                let w = axis_w(ui, 3);
                axis_drag(ui, &mut v.x, "X", RED, 0.1, w)
                    | axis_drag(ui, &mut v.y, "Y", GREEN, 0.1, w)
                    | axis_drag(ui, &mut v.z, "Z", BLUE, 0.1, w)
            })
            .inner;
    }
    if let Some(q) = value.try_downcast_mut::<Quat>() {
        // Euler angles in degrees. Cache the euler triple so values don't jump
        // between equivalent representations while dragging.
        let cached: Option<(Quat, Vec3)> = ui.data(|d| d.get_temp(id));
        let mut euler = match cached {
            Some((cq, e)) if cq.abs_diff_eq(*q, 1e-5) => e,
            _ => {
                let (x, y, z) = q.to_euler(EulerRot::XYZ);
                Vec3::new(x.to_degrees(), y.to_degrees(), z.to_degrees())
            }
        };
        let changed = ui
            .horizontal(|ui| {
                let w = axis_w(ui, 3);
                axis_drag(ui, &mut euler.x, "X", RED, 0.5, w)
                    | axis_drag(ui, &mut euler.y, "Y", GREEN, 0.5, w)
                    | axis_drag(ui, &mut euler.z, "Z", BLUE, 0.5, w)
            })
            .inner;
        if changed {
            *q = Quat::from_euler(
                EulerRot::XYZ,
                euler.x.to_radians(),
                euler.y.to_radians(),
                euler.z.to_radians(),
            );
        }
        ui.data_mut(|d| d.insert_temp(id, (*q, euler)));
        return changed;
    }
    if let Some(c) = value.try_downcast_mut::<Color>() {
        let s = c.to_srgba();
        let mut rgba = [s.red, s.green, s.blue, s.alpha];
        let mut changed = false;
        ui.horizontal(|ui| {
            if ui.color_edit_button_rgba_unmultiplied(&mut rgba).changed() {
                *c = Color::srgba(rgba[0], rgba[1], rgba[2], rgba[3]);
                changed = true;
            }
            // Editable hex (#RRGGBB or #RRGGBBAA); applied when valid.
            let hex_id = id.with("hex");
            let current = c.to_srgba().to_hex();
            let mut text: String = ui
                .data(|d| d.get_temp::<(String, String)>(hex_id))
                .filter(|(src, _)| *src == current)
                .map(|(_, t)| t)
                .unwrap_or_else(|| current.clone());
            let r = ui.add(
                egui::TextEdit::singleline(&mut text)
                    .font(egui::TextStyle::Monospace)
                    .desired_width(78.0),
            );
            if r.changed()
                && let Ok(parsed) = Srgba::hex(text.trim())
            {
                *c = Color::Srgba(parsed);
                changed = true;
            }
            // (Read focus before taking egui's data lock.)
            let now = c.to_srgba().to_hex();
            let keep = if r.has_focus() { text } else { now.clone() };
            ui.data_mut(|d| d.insert_temp(hex_id, (now, keep)));
        });
        return changed;
    }
    if let Some(e) = value.try_downcast_mut::<Entity>() {
        return entity_picker(ui, e, cx, id);
    }
    if let Some(a) = value.try_downcast_mut::<AssetUuid>() {
        return asset_picker(ui, a, cx, id);
    }
    if let Some(r) = value.try_downcast_mut::<ObjectRef>() {
        return object_picker(ui, r, cx, id);
    }

    // ---- structural
    let mut changed = false;
    match value.reflect_mut() {
        ReflectMut::Struct(s) => {
            let info = s.get_represented_struct_info();
            // Fields without a @Category first, then one group per category.
            let category = |i: usize| {
                info.and_then(|inf| inf.field_at(i))
                    .and_then(|f| f.get_attribute::<Category>())
                    .map(|c| c.0)
            };
            let mut groups: Vec<Option<&'static str>> = vec![None];
            for i in 0..s.field_len() {
                if let Some(c) = category(i) {
                    if !groups.contains(&Some(c)) {
                        groups.push(Some(c));
                    }
                }
            }
            for group in groups {
                let mut draw = |ui: &mut Ui| {
                    let mut changed = false;
                    for i in (0..s.field_len()).filter(|i| category(*i) == group) {
                        let field_info = info.and_then(|inf| inf.field_at(i));
                        if field_info.is_some_and(|f| f.has_attribute::<Hidden>()) {
                            continue;
                        }
                        let raw = s.name_at(i).unwrap_or("?").to_string();
                        let name = field_info
                            .and_then(|f| f.get_attribute::<DisplayName>())
                            .map(|d| d.0.to_string())
                            .unwrap_or_else(|| pretty(&raw));
                        let filter = field_info
                            .and_then(|f| f.get_attribute::<AssetFilter>())
                            .map(|f| f.0);
                        let range = field_info
                            .and_then(|f| f.get_attribute::<InspectorRange>())
                            .map(|r| (*r, field_info.is_some_and(|f| f.has_attribute::<Slider>())));
                        let tooltip = field_info.and_then(|f| {
                            f.get_attribute::<Tooltip>()
                                .map(|t| t.0)
                                .or_else(|| f.docs())
                        });
                        let read_only = field_info.is_some_and(|f| f.has_attribute::<ReadOnly>());
                        let mask = field_info
                            .is_some_and(|f| f.has_attribute::<becy_runtime::inspect::LayerMask>());
                        let prev = cx.asset_filter.replace(filter);
                        let seg = format!(".{raw}");
                        let field = s.field_at_mut(i).unwrap();
                        let numeric = field.try_downcast_ref::<f32>().is_some()
                            || field.try_downcast_ref::<f64>().is_some();
                        let unit = field_info
                            .and_then(|f| f.get_attribute::<Unit>())
                            .map(|u| u.0)
                            .or_else(|| {
                                if numeric {
                                    crate::design::unit_for(&raw, field_info.and_then(|f| f.docs()))
                                } else {
                                    None
                                }
                            });
                        ui.add_enabled_ui(!read_only, |ui| {
                            cx.range.set(range);
                            cx.tooltip.set(tooltip);
                            cx.layer_mask.set(mask);
                            cx.unit.set(unit);
                            changed |=
                                cx.with_segment(&seg, || labeled(ui, &name, field, cx, id.with(i)));
                            cx.range.set(None);
                            cx.tooltip.set(None);
                            cx.layer_mask.set(false);
                            cx.unit.set(None);
                        });
                        cx.asset_filter.set(prev);
                    }
                    changed
                };
                match group {
                    None => changed |= draw(ui),
                    Some(c) => {
                        changed |=
                            egui::CollapsingHeader::new(egui::RichText::new(c).small().strong())
                                .id_salt(id.with(("category", c)))
                                .default_open(true)
                                .show(ui, |ui| draw(ui))
                                .body_returned
                                .unwrap_or(false);
                    }
                }
            }
        }
        ReflectMut::TupleStruct(s) => {
            if s.field_len() == 1 {
                return cx.with_segment(".0", || edit(ui, s.field_mut(0).unwrap(), cx, id.with(0)));
            }
            for i in 0..s.field_len() {
                let seg = format!(".{i}");
                changed |= cx.with_segment(&seg, || {
                    labeled(ui, &i.to_string(), s.field_mut(i).unwrap(), cx, id.with(i))
                });
            }
        }
        ReflectMut::Tuple(t) => {
            for i in 0..t.field_len() {
                let seg = format!(".{i}");
                changed |= cx.with_segment(&seg, || {
                    labeled(ui, &i.to_string(), t.field_mut(i).unwrap(), cx, id.with(i))
                });
            }
        }
        ReflectMut::Enum(en) => {
            changed |= enum_editor(ui, en, cx, id);
        }
        ReflectMut::List(list) => {
            let item_type = list.get_represented_list_info().map(|i| i.item_ty().id());
            // Keyframe lists ({t, color} / {t, number}) get a preview above them.
            match keyframes(list) {
                Some(Keys::Gradient(stops)) if !stops.is_empty() => {
                    crate::design::gradient_strip(ui, &stops)
                        .on_hover_text("Gradient over the lifetime (0 → 1)");
                }
                Some(Keys::Curve(keys)) if !keys.is_empty() => {
                    crate::design::curve_preview(ui, &keys)
                        .on_hover_text("Value over the lifetime (0 → 1)");
                }
                _ => {}
            }
            let mut remove = None;
            for i in 0..list.len() {
                ui.horizontal(|ui| {
                    if ui
                        .small_button(crate::icons::TRASH)
                        .on_hover_text("Remove element")
                        .clicked()
                    {
                        remove = Some(i);
                    }
                    let item = list.get_mut(i).unwrap();
                    if is_inline(item) {
                        ui.add_sized([24.0, 20.0], egui::Label::new(format!("[{i}]")));
                        changed |= edit(ui, item, cx, id.with(i));
                    } else {
                        ui.vertical(|ui| {
                            ui.add_sized([24.0, 20.0], egui::Label::new(format!("[{i}]")));
                            changed |= edit(ui, item, cx, id.with(i));
                        });
                    }
                });
            }
            if let Some(i) = remove {
                list.remove(i);
                changed = true;
            }
            ui.horizontal(|ui| {
                ui.weak(format!("{} element(s)", list.len()));
                let default = item_type.and_then(|t| default_value(cx.registry, t));
                if ui
                    .add_enabled(
                        default.is_some(),
                        egui::Button::new(format!("{} Add", crate::icons::PLUS)).small(),
                    )
                    .clicked()
                {
                    list.push(default.unwrap());
                    changed = true;
                }
            });
        }
        ReflectMut::Array(arr) => {
            for i in 0..arr.len() {
                changed |= labeled(
                    ui,
                    &format!("[{i}]"),
                    arr.get_mut(i).unwrap(),
                    cx,
                    id.with(i),
                );
            }
        }
        ReflectMut::Map(map) => {
            changed |= map_editor(ui, map, cx, id);
        }
        ReflectMut::Set(set) => {
            changed |= set_editor(ui, set, cx, id);
        }
        _ => {
            // Opaque values without a widget (no reflection inside to edit).
            ui.add(
                egui::Label::new(egui::RichText::new(format!("{value:?}")).monospace().weak())
                    .truncate(),
            );
        }
    }
    changed
}

/// The open project's collision layer names (empty without settings).
pub fn project_layer_names(world: &World) -> Vec<String> {
    world
        .get_resource::<becy_runtime::project::ProjectSettings>()
        .map(|p| p.physics.layer_names.clone())
        .unwrap_or_default()
}

/// Collision layers as named checkboxes ("Default, Player" / "Everything").
pub fn layer_mask_widget(ui: &mut Ui, mask: &mut u32, names: &[String], id: egui::Id) -> bool {
    let name = |i: usize| {
        names
            .get(i)
            .filter(|n| !n.is_empty())
            .cloned()
            .unwrap_or_else(|| format!("Layer {i}"))
    };
    let summary = match *mask {
        0 => "Nothing".to_string(),
        u32::MAX => "Everything".to_string(),
        m => {
            let on: Vec<String> = (0..32).filter(|i| m & (1 << i) != 0).map(name).collect();
            if on.len() > 3 {
                format!("{}, … ({} layers)", on[..2].join(", "), on.len())
            } else {
                on.join(", ")
            }
        }
    };
    let mut changed = false;
    let shown = names
        .len()
        .max(1)
        .max(32 - mask.leading_zeros() as usize)
        .min(32);
    egui::ComboBox::from_id_salt(id.with("layer_mask"))
        .selected_text(summary)
        .show_ui(ui, |ui| {
            ui.horizontal(|ui| {
                if ui.small_button("Everything").clicked() {
                    *mask = u32::MAX;
                    changed = true;
                }
                if ui.small_button("Nothing").clicked() {
                    *mask = 0;
                    changed = true;
                }
            });
            for i in 0..shown {
                let mut on = *mask & (1 << i) != 0;
                if ui.checkbox(&mut on, format!("{i}: {}", name(i))).changed() {
                    if on {
                        *mask |= 1 << i
                    } else {
                        *mask &= !(1 << i)
                    }
                    changed = true;
                }
            }
        });
    changed
}

fn sort_key(v: &dyn PartialReflect) -> String {
    format!("{v:?}")
}

/// Maps: each entry's key and value are editable; entries can be removed and
/// added (default key and value). Entries are shown sorted by key. The map is
/// rebuilt from the edited entries; a key edited into an existing one is
/// reported instead of silently merging.
fn map_editor(
    ui: &mut Ui,
    map: &mut dyn bevy::reflect::map::Map,
    cx: &ReflectCx,
    id: egui::Id,
) -> bool {
    let info = map.get_represented_map_info();
    let (key_ty, value_ty) = (
        info.map(|i| i.key_ty().id()),
        info.map(|i| i.value_ty().id()),
    );
    let mut entries = map.drain();
    entries.sort_by_key(|(k, _)| sort_key(k.as_ref()));
    let mut changed = false;
    let mut remove = None;
    for (i, (k, v)) in entries.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            if ui
                .small_button(crate::icons::TRASH)
                .on_hover_text("Remove entry")
                .clicked()
            {
                remove = Some(i);
            }
            let before = sort_key(k.as_ref());
            if edit(ui, k.as_mut(), cx, id.with(("key", i))) && sort_key(k.as_ref()) != before {
                changed = true;
            }
            ui.label("→");
            if is_inline(v.as_ref()) {
                changed |= edit(ui, v.as_mut(), cx, id.with(("value", i)));
            } else {
                ui.vertical(|ui| changed |= edit(ui, v.as_mut(), cx, id.with(("value", i))));
            }
        });
    }
    if let Some(i) = remove {
        entries.remove(i);
        changed = true;
    }
    let keys: Vec<String> = entries.iter().map(|(k, _)| sort_key(k.as_ref())).collect();
    let duplicates = keys.iter().enumerate().any(|(i, k)| keys[..i].contains(k));
    let default_key = key_ty.and_then(|t| default_value(cx.registry, t));
    let default_value_ = value_ty.and_then(|t| default_value(cx.registry, t));
    let can_add = default_key
        .as_ref()
        .is_some_and(|k| !keys.contains(&sort_key(k.as_ref())))
        && default_value_.is_some();
    ui.horizontal(|ui| {
        ui.weak(format!(
            "{} entr{}",
            entries.len(),
            if entries.len() == 1 { "y" } else { "ies" }
        ));
        let r = ui.add_enabled(
            can_add,
            egui::Button::new(format!("{i_plus}  Add", i_plus = crate::icons::PLUS)).small(),
        );
        let r = if can_add {
            r
        } else {
            r.on_disabled_hover_text("Change the existing default key first (keys must be unique)")
        };
        if r.clicked() {
            entries.push((default_key.unwrap(), default_value_.unwrap()));
            changed = true;
        }
    });
    if duplicates {
        ui.colored_label(
            crate::theme::warning(),
            format!(
                "{i_warning}  Two entries have the same key; only one is kept",
                i_warning = crate::icons::WARNING
            ),
        );
    }
    for (k, v) in entries {
        map.insert_boxed(k, v);
    }
    changed
}

/// Sets: each element is editable and removable; add inserts the default.
fn set_editor(
    ui: &mut Ui,
    set: &mut dyn bevy::reflect::set::Set,
    cx: &ReflectCx,
    id: egui::Id,
) -> bool {
    let value_ty = match set.get_represented_type_info() {
        Some(bevy::reflect::TypeInfo::Set(i)) => Some(i.value_ty().id()),
        _ => None,
    };
    let mut values = set.drain();
    values.sort_by_key(|v| sort_key(v.as_ref()));
    let mut changed = false;
    let mut remove = None;
    for (i, v) in values.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            if ui
                .small_button(crate::icons::TRASH)
                .on_hover_text("Remove")
                .clicked()
            {
                remove = Some(i);
            }
            changed |= edit(ui, v.as_mut(), cx, id.with(i));
        });
    }
    if let Some(i) = remove {
        values.remove(i);
        changed = true;
    }
    let shown: Vec<String> = values.iter().map(|v| sort_key(v.as_ref())).collect();
    let default = value_ty.and_then(|t| default_value(cx.registry, t));
    let can_add = default
        .as_ref()
        .is_some_and(|d| !shown.contains(&sort_key(d.as_ref())));
    ui.horizontal(|ui| {
        ui.weak(format!("{} element(s)", values.len()));
        if ui
            .add_enabled(
                can_add,
                egui::Button::new(format!("{i_plus}  Add", i_plus = crate::icons::PLUS)).small(),
            )
            .clicked()
        {
            values.push(default.unwrap());
            changed = true;
        }
    });
    for v in values {
        set.insert_boxed(v);
    }
    changed
}

/// Keyframes found in a list: colour stops or numeric keys over `t`.
enum Keys {
    Gradient(Vec<(f32, Color32)>),
    Curve(Vec<(f32, f32)>),
}

/// Recognise `[{ t: f32, color: Color }]` and `[{ t: f32, <number>: f32 }]`.
fn keyframes(list: &dyn bevy::reflect::list::List) -> Option<Keys> {
    use bevy::reflect::ReflectRef;
    let mut stops = Vec::new();
    let mut keys = Vec::new();
    for i in 0..list.len() {
        let ReflectRef::Struct(s) = list.get(i)?.reflect_ref() else {
            return None;
        };
        let t = *s.field("t")?.try_downcast_ref::<f32>()?;
        if let Some(c) = s.field("color").and_then(|c| c.try_downcast_ref::<Color>()) {
            let c = c.to_srgba();
            stops.push((
                t,
                Color32::from_rgba_unmultiplied(
                    (c.red * 255.0) as u8,
                    (c.green * 255.0) as u8,
                    (c.blue * 255.0) as u8,
                    (c.alpha * 255.0) as u8,
                ),
            ));
            continue;
        }
        let v = (0..s.field_len())
            .filter(|j| s.name_at(*j) != Some("t"))
            .find_map(|j| s.field_at(j)?.try_downcast_ref::<f32>().copied())?;
        keys.push((t, v));
    }
    if !stops.is_empty() && keys.is_empty() {
        Some(Keys::Gradient(stops))
    } else if !keys.is_empty() && stops.is_empty() {
        Some(Keys::Curve(keys))
    } else {
        None
    }
}

/// This field's value in the component's default, when known.
fn default_of(cx: &ReflectCx) -> Option<Box<dyn PartialReflect>> {
    let path = cx.path.borrow().clone();
    if path.is_empty() {
        return None;
    }
    let defaults = cx.defaults.borrow();
    let root = defaults.as_ref()?;
    let parsed = bevy::reflect::ParsedPath::parse(&path).ok()?;
    let v = parsed.reflect_element(root.as_ref()).ok()?;
    v.reflect_clone().ok().map(|b| b.into_partial_reflect())
}

/// A short text form of a default value for tooltips.
fn short_value(v: &dyn PartialReflect) -> String {
    let s = if let Some(f) = v.try_downcast_ref::<f32>() {
        format!("{f}")
    } else {
        format!("{v:?}")
    };
    if s.chars().count() > 40 {
        s.chars().take(39).collect::<String>() + "…"
    } else {
        s
    }
}

fn labeled(
    ui: &mut Ui,
    name: &str,
    field: &mut dyn PartialReflect,
    cx: &ReflectCx,
    id: egui::Id,
) -> bool {
    // Changed from the component's default: a dot on the label, a reset
    // button at the end of the row, and the default in the tooltip.
    let default = if is_inline(field) {
        default_of(cx)
    } else {
        None
    };
    let modified = default
        .as_ref()
        .is_some_and(|d| field.reflect_partial_eq(d.as_ref()) == Some(false));
    let unit = cx.unit.get();
    // Prefab overrides: bold blue label + a margin bar, with revert/apply menu.
    let overridden = cx.is_overridden();
    let tooltip = cx.tooltip.take();
    let sf = crate::design::surfaces_of(ui);
    let text = if overridden {
        egui::RichText::new(name).color(OVERRIDE_COLOR).strong()
    } else if modified {
        egui::RichText::new(name).color(sf.text_strong)
    } else {
        egui::RichText::new(name).color(sf.text_weak)
    };
    let tip = {
        let mut t = crate::design::Tip::new(name);
        if let Some(d) = tooltip {
            t = t.desc(d.trim());
        }
        if let Some(u) = unit {
            t = t.context(format!("Unit: {u}"));
        }
        if modified && let Some(d) = &default {
            t = t.context(format!("Default: {}", short_value(d.as_ref())));
        }
        t
    };
    let mut reset = false;
    let menu = |resp: &egui::Response| {
        if overridden {
            let path = cx.path.borrow().clone();
            resp.clone()
                .on_hover_text(
                    "Overridden on this prefab instance (right-click to revert or apply)",
                )
                .context_menu(|ui| {
                    if ui.button("Revert to prefab value").clicked() {
                        *cx.field_action.borrow_mut() = Some((path.clone(), FieldAction::Revert));
                        ui.close();
                    }
                    if ui.button("Apply to prefab").clicked() {
                        *cx.field_action.borrow_mut() = Some((path.clone(), FieldAction::Apply));
                        ui.close();
                    }
                });
        }
    };
    let bar = |ui: &Ui, rect: egui::Rect| {
        if overridden {
            ui.painter()
                .vline(rect.left() - 4.0, rect.y_range(), (2.0, OVERRIDE_COLOR));
        }
    };
    // Narrow panels stack the label above the value (so the Inspector can
    // shrink on small screens); wider ones use a label column.
    // (not what an earlier row that didn't fit may have stretched it to)
    let width = ui
        .available_width()
        .min(ui.clip_rect().right() - 4.0 - ui.cursor().left())
        .max(60.0);
    // Several fields side by side need more room than one.
    let vector = field.try_downcast_ref::<Vec3>().is_some()
        || field.try_downcast_ref::<Vec4>().is_some()
        || field.try_downcast_ref::<Quat>().is_some()
        || field.try_downcast_ref::<IVec3>().is_some();
    if is_inline(field) && width < if vector { 290.0 } else { 220.0 } {
        return ui
            .vertical(|ui| {
                // The reset sits with the label: the value keeps the whole width.
                let r = ui
                    .horizontal(|ui| {
                        ui.spacing_mut().interact_size.y = 16.0;
                        let r = ui.add(
                            egui::Label::new(text.small())
                                .truncate()
                                .sense(egui::Sense::click()),
                        );
                        if modified {
                            let b = ui.add(
                                egui::Button::new(
                                    egui::RichText::new(crate::icons::ARROW_COUNTER_CLOCKWISE)
                                        .size(11.0)
                                        .color(sf.text_weak),
                                )
                                .frame(false)
                                .small(),
                            );
                            reset = b.on_hover_text("Reset to default").clicked();
                        }
                        r
                    })
                    .inner;
                let r = crate::design::TipExt::tip(r, tip.clone());
                bar(ui, r.rect);
                menu(&r);
                let c = ui.horizontal_wrapped(|ui| edit(ui, field, cx, id)).inner;
                c
            })
            .inner
            | apply_reset(reset, field, &default);
    }
    if is_inline(field) {
        let c = ui
            .horizontal(|ui| {
                ui.set_max_width(width);
                // Label column: left-aligned, quieter than the value; a dot
                // marks values changed from the default.
                let label_w = (width * 0.36).clamp(78.0, 130.0);
                let r = ui
                    .allocate_ui_with_layout(
                        egui::vec2(label_w, 20.0),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.set_min_width(label_w);
                            // Changed from the default: a dot before the name, which is
                            // also the reset (it turns into the arrow under the pointer).
                            // Always in the same place, so values keep their whole row.
                            let (dot, dr) = ui.allocate_exact_size(
                                egui::vec2(12.0, 20.0),
                                if modified {
                                    egui::Sense::click()
                                } else {
                                    egui::Sense::hover()
                                },
                            );
                            if modified {
                                dr.widget_info(|| {
                                    egui::WidgetInfo::labeled(
                                        egui::WidgetType::Button,
                                        true,
                                        format!("Reset {name}"),
                                    )
                                });
                                if dr.hovered() || dr.has_focus() {
                                    ui.painter().text(
                                        dot.center(),
                                        egui::Align2::CENTER_CENTER,
                                        crate::icons::ARROW_COUNTER_CLOCKWISE,
                                        egui::FontId::proportional(12.0),
                                        crate::design::Tone::Accent.color(),
                                    );
                                } else if !overridden {
                                    ui.painter().circle_filled(
                                        dot.center(),
                                        2.5,
                                        crate::design::Tone::Accent.color(),
                                    );
                                }
                                if crate::design::TipExt::tip(
                                    dr,
                                    crate::design::Tip::new("Reset to default").context(
                                        default
                                            .as_ref()
                                            .map(|d| short_value(d.as_ref()))
                                            .unwrap_or_default(),
                                    ),
                                )
                                .clicked()
                                {
                                    reset = true;
                                }
                            }
                            ui.add(
                                egui::Label::new(text)
                                    .truncate()
                                    .sense(egui::Sense::click()),
                            )
                        },
                    )
                    .inner;
                let r = crate::design::TipExt::tip(r, tip.clone());
                bar(ui, r.rect);
                menu(&r);
                // Wraps under itself when the row is too narrow for it.
                ui.horizontal_wrapped(|ui| edit(ui, field, cx, id)).inner
            })
            .inner;
        c | apply_reset(reset, field, &default)
    } else {
        let resp = egui::CollapsingHeader::new(text)
            .id_salt(id)
            .default_open(true)
            .show(ui, |ui| edit(ui, field, cx, id));
        let _ = (&tip, &mut reset);
        bar(ui, resp.header_response.rect);
        menu(&resp.header_response);
        resp.body_returned.unwrap_or(false)
    }
}

/// Apply a field reset (to the component default). True when it changed.
fn apply_reset(
    reset: bool,
    field: &mut dyn PartialReflect,
    default: &Option<Box<dyn PartialReflect>>,
) -> bool {
    match (reset, default) {
        (true, Some(d)) => field.try_apply(d.as_ref()).is_ok(),
        _ => false,
    }
}

fn enum_editor(ui: &mut Ui, en: &mut dyn Enum, cx: &ReflectCx, id: egui::Id) -> bool {
    let mut changed = false;
    let current = en.variant_name().to_string();
    let info = en.get_represented_enum_info();

    let mut switch_to: Option<DynamicVariant> = None;
    let mut switch_name = String::new();
    ui.horizontal(|ui| {
        egui::ComboBox::from_id_salt(id.with("variant"))
            // An Option's two words are short; its value gets the room.
            .width(if matches!(current.as_str(), "Some" | "None") {
                64.0
            } else {
                100.0
            })
            .selected_text(&current)
            .show_ui(ui, |ui| {
                if let Some(info) = info {
                    for v in info.iter() {
                        let dv = variant_default(cx.registry, v);
                        let enabled = dv.is_some();
                        let resp = ui.add_enabled(
                            enabled,
                            egui::Button::selectable(current == v.name(), v.name()),
                        );
                        if resp.clicked() && current != v.name() {
                            switch_to = dv;
                            switch_name = v.name().to_string();
                        }
                    }
                }
            });
        // Option<leaf> and single-field tuple variants: edit inline.
        if en.field_len() == 1 && en.name_at(0).is_none() {
            let f = en.field_at_mut(0).unwrap();
            if is_inline(f) {
                changed |= edit(ui, f, cx, id.with("v0"));
            }
        }
    });
    if let Some(variant) = switch_to {
        let mut de = DynamicEnum::new(switch_name, variant);
        if let Some(info) = info {
            de.set_represented_type(cx.registry.get_type_info(info.type_id()));
        }
        en.apply(&de);
        return true;
    }
    let inline_single =
        en.field_len() == 1 && en.name_at(0).is_none() && en.field_at(0).is_some_and(is_inline);
    if !inline_single && en.field_len() > 0 {
        ui.indent(id.with("fields"), |ui| {
            for i in 0..en.field_len() {
                let name = en.name_at(i).map(pretty).unwrap_or_else(|| i.to_string());
                let f = en.field_at_mut(i).unwrap();
                changed |= labeled(ui, &name, f, cx, id.with(("f", i)));
            }
        });
    }
    changed
}

fn entity_picker(ui: &mut Ui, e: &mut Entity, cx: &ReflectCx, id: egui::Id) -> bool {
    let current = cx
        .entities
        .iter()
        .find(|(x, _)| x == e)
        .map(|(_, n)| n.clone())
        .unwrap_or_else(|| {
            if *e == Entity::PLACEHOLDER {
                "‹none›".into()
            } else {
                format!("{e}")
            }
        });
    let mut changed = false;
    egui::ComboBox::from_id_salt(id.with("entity"))
        .selected_text(format!("{i_link}  {current}", i_link = crate::icons::LINK))
        .show_ui(ui, |ui| {
            for (cand, name) in cx.entities {
                if ui.selectable_label(cand == e, name).clicked() && cand != e {
                    *e = *cand;
                    changed = true;
                }
            }
        });
    // Accept drops from the hierarchy.
    if let Some(payload) = ui.response().dnd_release_payload::<Entity>() {
        *e = *payload;
        changed = true;
    }
    changed
}

/// Picker for a saved object reference (by stable id). Accepts hierarchy drops.
fn object_picker(ui: &mut Ui, r: &mut ObjectRef, cx: &ReflectCx, id: egui::Id) -> bool {
    let current = match r.0 {
        None => "‹none›".to_string(),
        Some(oid) => cx
            .objects
            .iter()
            .find(|(_, x, _)| *x == oid)
            .map(|(_, _, n)| n.clone())
            .unwrap_or_else(|| "‹missing›".into()),
    };
    let mut changed = false;
    let resp = egui::ComboBox::from_id_salt(id.with("object"))
        .selected_text(format!("{i_link}  {current}", i_link = crate::icons::LINK))
        .show_ui(ui, |ui| {
            if ui.selectable_label(r.0.is_none(), "‹none›").clicked() && r.0.is_some() {
                r.0 = None;
                changed = true;
            }
            for (_, oid, name) in cx.objects {
                if ui.selectable_label(r.0 == Some(*oid), name).clicked() && r.0 != Some(*oid) {
                    r.0 = Some(*oid);
                    changed = true;
                }
            }
        })
        .response;
    if let Some(payload) = resp.dnd_release_payload::<Entity>() {
        if let Some((_, oid, _)) = cx.objects.iter().find(|(e, _, _)| *e == *payload) {
            r.0 = Some(*oid);
            changed = true;
        }
    }
    changed
}

fn asset_picker(ui: &mut Ui, a: &mut AssetUuid, cx: &ReflectCx, id: egui::Id) -> bool {
    let filter = cx.asset_filter.get();
    // A filter lists kinds and/or file extensions: "Animation|Model", ".physmat.ron".
    let accepts = |e: &AssetEntry| {
        filter.is_none_or(|f| {
            f.split('|').any(|x| {
                if x.starts_with('.') {
                    e.path.ends_with(x)
                } else {
                    x == e.kind.label()
                }
            })
        })
    };
    let current = cx.assets.iter().find(|e| e.id == *a);
    let text = match current {
        Some(e) => format!("{} {}", e.kind.icon(), e.name),
        None if a.is_nil() => "‹none›".into(),
        None => format!("‹missing {}›", a.short()),
    };
    let mut changed = false;
    let resp = egui::ComboBox::from_id_salt(id.with("asset"))
        .selected_text(text)
        .truncate()
        .width(row_room(ui, 180.0))
        .show_ui(ui, |ui| {
            let search_id = id.with("asset_search");
            let mut q: String = ui.data(|d| d.get_temp(search_id)).unwrap_or_default();
            ui.add(
                egui::TextEdit::singleline(&mut q)
                    .hint_text(format!("Search {}", filter.unwrap_or("assets"))),
            );
            ui.data_mut(|d| d.insert_temp(search_id, q.clone()));
            let ql = q.to_lowercase();
            egui::ScrollArea::vertical()
                .max_height(260.0)
                .show(ui, |ui| {
                    for e in cx.assets.iter().filter(|e| {
                        accepts(e) && (ql.is_empty() || e.path.to_lowercase().contains(&ql))
                    }) {
                        if ui
                            .selectable_label(e.id == *a, format!("{} {}", e.kind.icon(), e.path))
                            .clicked()
                            && e.id != *a
                        {
                            *a = e.id;
                            changed = true;
                        }
                    }
                });
        })
        .response;
    let tooltip = match (current, filter) {
        (Some(e), _) => format!("{}\n{}", e.path, e.id.uuid()),
        (None, Some(f)) => format!("Pick a {f} asset, or drag one here from the Assets panel"),
        (None, None) => "Pick an asset, or drag one here".into(),
    };
    let resp = resp.on_hover_text(tooltip);
    if let Some(payload) = resp.dnd_release_payload::<AssetUuid>() {
        if let Some(e) = cx.assets.iter().find(|e| e.id == *payload) {
            if accepts(e) {
                *a = e.id;
                changed = true;
            }
        }
    }
    changed
}
