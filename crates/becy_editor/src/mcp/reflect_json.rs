//! Reflection ↔ JSON for AI clients.
//!
//! Output is friendly and compact: vectors as `[x, y, z]`, colours as
//! `{ "hex": "#rrggbb", "srgba": [...] }`, rotations with Euler degrees,
//! asset references as project paths, object references as ids + names.
//!
//! Input is applied *partially* and *leniently*: a JSON object only changes
//! the fields it names (the rest keep their values), vectors may be arrays
//! or `{x,y,z}`, colours hex strings, rotations `{ "euler_deg": [...] }`,
//! asset fields take a path, object references an entity name or id.

use super::ToolError;
use becy_runtime::{AssetUuid, EditorId, ObjectRef};
use bevy::prelude::*;
use bevy::reflect::serde::{TypedReflectDeserializer, TypedReflectSerializer};
use bevy::reflect::{PartialReflect, ReflectMut, ReflectRef, TypeInfo, TypeRegistry};
use serde::de::DeserializeSeed;
use serde_json::{Map, Value, json};
use std::any::TypeId;

const MAX_LIST: usize = 64;
const MAX_DEPTH: usize = 10;

fn r4(x: f32) -> Value {
    json!(((x as f64) * 10_000.0).round() / 10_000.0)
}

/// Reflected value → friendly JSON.
pub fn to_json(world: &World, registry: &TypeRegistry, v: &dyn PartialReflect) -> Value {
    to_json_inner(world, registry, v, 0)
}

/// Convenience for a concrete value.
pub fn to_json_simple(world: &World, v: &dyn PartialReflect) -> Value {
    let registry = world.resource::<AppTypeRegistry>().read();
    to_json(world, &registry, v)
}

fn to_json_inner(
    world: &World,
    registry: &TypeRegistry,
    v: &dyn PartialReflect,
    depth: usize,
) -> Value {
    if depth > MAX_DEPTH {
        return json!("…");
    }
    // Friendly forms of common types.
    if let Some(x) = v.try_downcast_ref::<f32>() {
        return r4(*x);
    }
    if let Some(x) = v.try_downcast_ref::<Vec3>() {
        return json!([r4(x.x), r4(x.y), r4(x.z)]);
    }
    if let Some(x) = v.try_downcast_ref::<Vec2>() {
        return json!([r4(x.x), r4(x.y)]);
    }
    if let Some(x) = v.try_downcast_ref::<Vec4>() {
        return json!([r4(x.x), r4(x.y), r4(x.z), r4(x.w)]);
    }
    if let Some(q) = v.try_downcast_ref::<Quat>() {
        let (a, b, c) = q.to_euler(EulerRot::YXZ);
        return json!({ "quat": [r4(q.x), r4(q.y), r4(q.z), r4(q.w)], "euler_deg": [r4(b.to_degrees()), r4(a.to_degrees()), r4(c.to_degrees())] });
    }
    if let Some(c) = v.try_downcast_ref::<Color>() {
        let s = c.to_srgba();
        return json!({ "hex": s.to_hex(), "srgba": [r4(s.red), r4(s.green), r4(s.blue), r4(s.alpha)] });
    }
    if let Some(id) = v.try_downcast_ref::<AssetUuid>() {
        return super::query::asset_path(world, *id);
    }
    if let Some(r) = v.try_downcast_ref::<ObjectRef>() {
        return match r.0 {
            Some(id) => super::query::id_label(world, id),
            None => Value::Null,
        };
    }
    if let Some(id) = v.try_downcast_ref::<EditorId>() {
        return json!(super::query::id_string(*id));
    }
    if let Some(e) = v.try_downcast_ref::<Entity>() {
        return json!(super::query::entity_id(world, *e));
    }
    if let Some(t) = v.try_downcast_ref::<Transform>() {
        return transform_json(t);
    }
    match v.reflect_ref() {
        ReflectRef::Struct(s) => {
            let mut m = Map::new();
            for i in 0..s.field_len() {
                if let (Some(name), Some(f)) = (s.name_at(i), s.field_at(i)) {
                    m.insert(
                        name.to_string(),
                        to_json_inner(world, registry, f, depth + 1),
                    );
                }
            }
            Value::Object(m)
        }
        ReflectRef::TupleStruct(s) => {
            if s.field_len() == 1 {
                return to_json_inner(world, registry, s.field(0).unwrap(), depth + 1);
            }
            Value::Array(
                (0..s.field_len())
                    .filter_map(|i| s.field(i))
                    .map(|f| to_json_inner(world, registry, f, depth + 1))
                    .collect(),
            )
        }
        ReflectRef::Tuple(s) => Value::Array(
            (0..s.field_len())
                .filter_map(|i| s.field(i))
                .map(|f| to_json_inner(world, registry, f, depth + 1))
                .collect(),
        ),
        ReflectRef::List(l) => list_json(world, registry, l.iter(), l.len(), depth),
        ReflectRef::Array(l) => list_json(world, registry, l.iter(), l.len(), depth),
        ReflectRef::Set(s) => list_json(world, registry, s.iter(), s.len(), depth),
        ReflectRef::Map(m) => {
            let mut out = Map::new();
            for (k, val) in m.iter().take(MAX_LIST) {
                let key = match to_json_inner(world, registry, k, depth + 1) {
                    Value::String(s) => s,
                    other => other.to_string(),
                };
                out.insert(key, to_json_inner(world, registry, val, depth + 1));
            }
            Value::Object(out)
        }
        ReflectRef::Enum(e) => {
            // Option<T> reads as the value or null.
            let is_option = v
                .get_represented_type_info()
                .is_some_and(|i| i.type_path().starts_with("core::option::Option"));
            if is_option {
                return match e.variant_name() {
                    "Some" => e
                        .field_at(0)
                        .map(|f| to_json_inner(world, registry, f, depth + 1))
                        .unwrap_or(Value::Null),
                    _ => Value::Null,
                };
            }
            let name = e.variant_name().to_string();
            match e.variant_type() {
                bevy::reflect::enums::VariantType::Unit => json!(name),
                bevy::reflect::enums::VariantType::Tuple => {
                    let fields: Vec<Value> = (0..e.field_len())
                        .filter_map(|i| e.field_at(i))
                        .map(|f| to_json_inner(world, registry, f, depth + 1))
                        .collect();
                    let inner = if fields.len() == 1 {
                        fields.into_iter().next().unwrap()
                    } else {
                        Value::Array(fields)
                    };
                    json!({ name: inner })
                }
                bevy::reflect::enums::VariantType::Struct => {
                    let mut m = Map::new();
                    for i in 0..e.field_len() {
                        if let (Some(n), Some(f)) = (e.name_at(i), e.field_at(i)) {
                            m.insert(n.to_string(), to_json_inner(world, registry, f, depth + 1));
                        }
                    }
                    json!({ name: Value::Object(m) })
                }
            }
        }
        ReflectRef::Opaque(_) => opaque_json(registry, v),
        #[allow(unreachable_patterns)]
        _ => opaque_json(registry, v),
    }
}

fn list_json<'a>(
    world: &World,
    registry: &TypeRegistry,
    iter: impl Iterator<Item = &'a dyn PartialReflect>,
    len: usize,
    depth: usize,
) -> Value {
    let mut out: Vec<Value> = iter
        .take(MAX_LIST)
        .map(|f| to_json_inner(world, registry, f, depth + 1))
        .collect();
    if len > MAX_LIST {
        out.push(json!(format!("… {} more", len - MAX_LIST)));
    }
    Value::Array(out)
}

fn opaque_json(registry: &TypeRegistry, v: &dyn PartialReflect) -> Value {
    // Handles: the asset path is what matters.
    let type_path = v.reflect_type_path();
    if type_path.contains("Handle<") {
        return json!(format!("<{}>", super::super::introspect::short(type_path)));
    }
    match serde_json::to_value(TypedReflectSerializer::new(v, registry)) {
        Ok(val) => val,
        Err(_) => {
            let s = format!("{v:?}");
            json!(if s.len() > 200 {
                format!("{}…", &s[..200])
            } else {
                s
            })
        }
    }
}

pub fn transform_json(t: &Transform) -> Value {
    let (y, x, z) = t.rotation.to_euler(EulerRot::YXZ);
    json!({
        "translation": [r4(t.translation.x), r4(t.translation.y), r4(t.translation.z)],
        "rotation_euler_deg": [r4(x.to_degrees()), r4(y.to_degrees()), r4(z.to_degrees())],
        "rotation_quat": [r4(t.rotation.x), r4(t.rotation.y), r4(t.rotation.z), r4(t.rotation.w)],
        "scale": [r4(t.scale.x), r4(t.scale.y), r4(t.scale.z)],
    })
}

// =====================================================================
// Input
// =====================================================================

fn nums(v: &Value, keys: &[&str]) -> Option<Vec<f32>> {
    match v {
        Value::Array(a) if a.len() == keys.len() => {
            a.iter().map(|x| x.as_f64().map(|f| f as f32)).collect()
        }
        Value::Object(m) => keys
            .iter()
            .map(|k| m.get(*k).and_then(|x| x.as_f64()).map(|f| f as f32))
            .collect(),
        Value::Number(n) if keys.len() == 1 => n.as_f64().map(|f| vec![f as f32]),
        _ => None,
    }
}

pub fn parse_vec3(v: &Value) -> Option<Vec3> {
    nums(v, &["x", "y", "z"]).map(|n| Vec3::new(n[0], n[1], n[2]))
}

/// A rotation: `{ "euler_deg": [x, y, z] }` (applied Y, then X, then Z),
/// `[x, y, z, w]`, `{ "quat": [...] }`, or `{ "x","y","z","w" }`.
pub fn parse_quat(v: &Value) -> Option<Quat> {
    if let Some(e) = v.get("euler_deg").or_else(|| v.get("euler")) {
        let n = nums(e, &["x", "y", "z"])?;
        return Some(Quat::from_euler(
            EulerRot::YXZ,
            n[1].to_radians(),
            n[0].to_radians(),
            n[2].to_radians(),
        ));
    }
    if let Some(q) = v.get("quat") {
        return parse_quat(q);
    }
    let n = nums(v, &["x", "y", "z", "w"])?;
    Some(Quat::from_xyzw(n[0], n[1], n[2], n[3]).normalize())
}

/// `"#rrggbb[aa]"`, `[r, g, b(, a)]` (0–1 sRGB), `{ hex }`, `{ srgba }`, `{ r, g, b, a }`.
pub fn parse_color(v: &Value) -> Option<Color> {
    match v {
        Value::String(s) => Srgba::hex(s.trim())
            .ok()
            .map(Color::Srgba)
            .or_else(|| named_color(s)),
        Value::Array(a) if a.len() == 3 || a.len() == 4 => {
            let n: Option<Vec<f32>> = a.iter().map(|x| x.as_f64().map(|f| f as f32)).collect();
            let n = n?;
            Some(Color::srgba(n[0], n[1], n[2], *n.get(3).unwrap_or(&1.0)))
        }
        Value::Object(m) => {
            if let Some(h) = m.get("hex") {
                return parse_color(h);
            }
            if let Some(s) = m.get("srgba") {
                return parse_color(s);
            }
            let g = |k: &str| m.get(k).and_then(|x| x.as_f64()).map(|f| f as f32);
            Some(Color::srgba(
                g("r")?,
                g("g")?,
                g("b")?,
                g("a").unwrap_or(1.0),
            ))
        }
        _ => None,
    }
}

fn named_color(s: &str) -> Option<Color> {
    Some(match s.trim().to_lowercase().as_str() {
        "white" => Color::WHITE,
        "black" => Color::BLACK,
        "red" => Color::srgb(1.0, 0.0, 0.0),
        "green" => Color::srgb(0.0, 1.0, 0.0),
        "blue" => Color::srgb(0.0, 0.0, 1.0),
        "yellow" => Color::srgb(1.0, 1.0, 0.0),
        "orange" => Color::srgb(1.0, 0.55, 0.0),
        "gray" | "grey" => Color::srgb(0.5, 0.5, 0.5),
        _ => return None,
    })
}

/// Resolve an asset reference (path relative to `assets/`, or UUID).
pub fn parse_asset(world: &World, v: &Value) -> Result<AssetUuid, ToolError> {
    match v {
        Value::Null => Ok(AssetUuid::default()),
        Value::String(s) if s.is_empty() => Ok(AssetUuid::default()),
        Value::String(s) => {
            let db = world
                .get_resource::<crate::assets::AssetDatabase>()
                .ok_or_else(|| ToolError::new("UNAVAILABLE", "the asset database is not loaded"))?;
            if let Ok(u) = uuid::Uuid::parse_str(s) {
                let (a, b) = u.as_u64_pair();
                let id = AssetUuid(a, b);
                if db.get(id).is_some() {
                    return Ok(id);
                }
            }
            let rel = crate::assets::db::normalize(s.trim_start_matches("assets/"));
            db.uuid_of(&rel).ok_or_else(|| {
                ToolError::new("ASSET_NOT_FOUND", format!("No asset at '{s}'")).hint("Use search_assets to find existing assets; paths are relative to the assets folder, e.g. 'materials/stone.mat.ron'.")
            })
        }
        Value::Object(m) if m.contains_key("asset") => parse_asset(world, &m["asset"]),
        _ => Err(ToolError::invalid(
            "asset references are path strings (or null to clear)",
        )),
    }
}

/// Resolve an object reference (id, name or path; null clears).
pub fn parse_object_ref(world: &mut World, v: &Value) -> Result<ObjectRef, ToolError> {
    match v {
        Value::Null => Ok(ObjectRef(None)),
        Value::String(s) if s.is_empty() => Ok(ObjectRef(None)),
        Value::String(s) => {
            let e = super::query::resolve(world, s)?;
            let id = world.get::<EditorId>(e).copied().ok_or_else(|| {
                ToolError::new(
                    "NOT_A_SCENE_OBJECT",
                    "object references must point at scene objects",
                )
            })?;
            Ok(ObjectRef(Some(id)))
        }
        Value::Object(m) if m.contains_key("id") => parse_object_ref(world, &m["id"]),
        _ => Err(ToolError::invalid(
            "object references are entity ids/names (or null)",
        )),
    }
}

/// A special-cased conversion for `type_id`, if the JSON fits one.
fn coerce(
    world: &mut World,
    type_id: TypeId,
    v: &Value,
) -> Result<Option<Box<dyn PartialReflect>>, ToolError> {
    let bad = |what: &str| ToolError::invalid(format!("expected {what}, got {v}"));
    Ok(Some(if type_id == TypeId::of::<Vec3>() {
        Box::new(parse_vec3(v).ok_or_else(|| bad("a vector [x, y, z]"))?)
    } else if type_id == TypeId::of::<Vec2>() {
        let n = nums(v, &["x", "y"]).ok_or_else(|| bad("a vector [x, y]"))?;
        Box::new(Vec2::new(n[0], n[1]))
    } else if type_id == TypeId::of::<Vec4>() {
        let n = nums(v, &["x", "y", "z", "w"]).ok_or_else(|| bad("a vector [x, y, z, w]"))?;
        Box::new(Vec4::new(n[0], n[1], n[2], n[3]))
    } else if type_id == TypeId::of::<Quat>() {
        Box::new(parse_quat(v).ok_or_else(|| {
            bad("a rotation {\"euler_deg\": [x, y, z]} or quaternion [x, y, z, w]")
        })?)
    } else if type_id == TypeId::of::<Color>() {
        match parse_color(v) {
            Some(c) => Box::new(c),
            None => return Ok(None), // maybe the native enum form
        }
    } else if type_id == TypeId::of::<AssetUuid>() {
        Box::new(parse_asset(world, v)?)
    } else if type_id == TypeId::of::<ObjectRef>() {
        Box::new(parse_object_ref(world, v)?)
    } else {
        return Ok(None);
    }))
}

/// Apply `v` onto `target` (partially for objects). `path` is for error messages.
pub fn apply_json(
    world: &mut World,
    target: &mut dyn PartialReflect,
    v: &Value,
    path: &str,
) -> Result<(), ToolError> {
    let type_id = target.get_represented_type_info().map(|i| i.type_id());
    if let Some(tid) = type_id {
        if let Some(value) = coerce(world, tid, v).map_err(|e| e.detail("path", path))? {
            return target
                .try_apply(value.as_ref())
                .map_err(|e| ToolError::invalid(format!("{path}: {e}")));
        }
        if tid == TypeId::of::<Transform>() {
            if let Value::Object(m) = v {
                let mut t = target
                    .try_downcast_ref::<Transform>()
                    .copied()
                    .unwrap_or_default();
                for (k, x) in m {
                    match k.as_str() {
                        "translation" | "position" => {
                            t.translation = parse_vec3(x).ok_or_else(|| {
                                ToolError::invalid(format!("{path}.{k}: expected [x, y, z]"))
                            })?
                        }
                        "rotation" | "rotation_quat" => {
                            t.rotation = parse_quat(x).ok_or_else(|| {
                                ToolError::invalid(format!("{path}.{k}: expected a rotation"))
                            })?
                        }
                        "rotation_euler_deg" | "euler_deg" => {
                            t.rotation =
                                parse_quat(&json!({ "euler_deg": x })).ok_or_else(|| {
                                    ToolError::invalid(format!(
                                        "{path}.{k}: expected [x, y, z] degrees"
                                    ))
                                })?
                        }
                        "scale" => {
                            t.scale = match x.as_f64() {
                                Some(s) => Vec3::splat(s as f32),
                                None => parse_vec3(x).ok_or_else(|| {
                                    ToolError::invalid(format!(
                                        "{path}.scale: expected [x, y, z] or a number"
                                    ))
                                })?,
                            }
                        }
                        other => {
                            return Err(ToolError::new(
                                "FIELD_NOT_FOUND",
                                format!("Transform has no field '{other}'"),
                            )
                            .hint(
                                "Fields: translation, rotation (or rotation_euler_deg), scale.",
                            ));
                        }
                    }
                }
                return target
                    .try_apply(&t)
                    .map_err(|e| ToolError::invalid(format!("{path}: {e}")));
            }
        }
    }
    // Options: null clears, anything else sets Some(value).
    let is_option = target
        .get_represented_type_info()
        .is_some_and(|i| i.type_path().starts_with("core::option::Option"));
    if is_option && !v.is_null() {
        if let ReflectMut::Enum(e) = target.reflect_mut() {
            if e.variant_name() == "Some" {
                if let Some(inner) = e.field_at_mut(0) {
                    return apply_json(world, inner, v, path);
                }
            }
        }
    }
    match (target.reflect_mut(), v) {
        (ReflectMut::Struct(s), Value::Object(m)) => {
            for (k, x) in m {
                let Some(field) = s.field_mut(k) else {
                    let names: Vec<String> = (0..s.field_len())
                        .filter_map(|i| s.name_at(i).map(str::to_string))
                        .collect();
                    return Err(ToolError::new(
                        "FIELD_NOT_FOUND",
                        format!("{path} has no field '{k}'"),
                    )
                    .detail("fields", names));
                };
                apply_json(world, field, x, &format!("{path}.{k}"))?;
            }
            return Ok(());
        }
        (ReflectMut::TupleStruct(s), _) if s.field_len() == 1 && !matches!(v, Value::Array(_)) => {
            let field = s.field_mut(0).unwrap();
            return apply_json(world, field, v, path);
        }
        (ReflectMut::Enum(e), Value::Object(m)) if m.len() == 1 => {
            // Same variant: edit its fields in place (partial update).
            let (name, inner) = m.iter().next().unwrap();
            if e.variant_name() == name {
                match (e.variant_type(), inner) {
                    (bevy::reflect::enums::VariantType::Struct, Value::Object(fields)) => {
                        for (k, x) in fields {
                            let Some(field) = e.field_mut(k) else {
                                return Err(ToolError::new(
                                    "FIELD_NOT_FOUND",
                                    format!("{path}::{name} has no field '{k}'"),
                                ));
                            };
                            apply_json(world, field, x, &format!("{path}.{k}"))?;
                        }
                        return Ok(());
                    }
                    (bevy::reflect::enums::VariantType::Tuple, _) if e.field_len() == 1 => {
                        let field = e.field_at_mut(0).unwrap();
                        return apply_json(world, field, inner, path);
                    }
                    _ => {}
                }
            }
        }
        (ReflectMut::List(l), Value::Array(a)) if l.len() == a.len() => {
            for (i, x) in a.iter().enumerate() {
                apply_json(world, l.get_mut(i).unwrap(), x, &format!("{path}[{i}]"))?;
            }
            return Ok(());
        }
        (ReflectMut::Array(l), Value::Array(a)) if l.len() == a.len() => {
            for (i, x) in a.iter().enumerate() {
                apply_json(world, l.get_mut(i).unwrap(), x, &format!("{path}[{i}]"))?;
            }
            return Ok(());
        }
        _ => {}
    }
    // Everything else: the type's own serde form, through the registry.
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let tid = type_id.ok_or_else(|| {
        ToolError::invalid(format!(
            "{path}: the field's type is not known to reflection"
        ))
    })?;
    let reg = registry.get(tid).ok_or_else(|| {
        ToolError::invalid(format!(
            "{path}: type {} is not registered",
            target.reflect_type_path()
        ))
    })?;
    let enum_hint = enum_variants(reg.type_info());
    let value = TypedReflectDeserializer::new(reg, &registry)
        .deserialize(normalize_for_serde(v, reg.type_info()))
        .map_err(|e| {
            let mut err = ToolError::new("INVALID_VALUE", format!("{path}: {e}")).detail(
                "expected_type",
                reg.type_info().type_path_table().short_path(),
            );
            if let Some(vs) = &enum_hint {
                err = err
                    .hint(
                        "Enum values are a variant name (\"Variant\") or {\"Variant\": {fields}}.",
                    )
                    .detail("variants", vs.clone());
            }
            err
        })?;
    target
        .try_apply(value.as_ref())
        .map_err(|e| ToolError::invalid(format!("{path}: {e}")))
}

/// Accept a bare string for unit variants written as `{ "Variant": null }`, etc.
fn normalize_for_serde(v: &Value, info: &TypeInfo) -> Value {
    if let (TypeInfo::Enum(_), Value::Object(m)) = (info, v) {
        if m.len() == 1 {
            let (k, inner) = m.iter().next().unwrap();
            if inner.is_null() {
                return json!(k);
            }
        }
    }
    v.clone()
}

fn enum_variants(info: &TypeInfo) -> Option<Vec<String>> {
    match info {
        TypeInfo::Enum(e) => Some(e.iter().map(|v| v.name().to_string()).collect()),
        _ => None,
    }
}

/// Set one property (reflection path like `translation.y`, `color`, `shape.radius`;
/// empty = the whole value) on an owned component value.
pub fn set_path(
    world: &mut World,
    root: &mut dyn PartialReflect,
    path: &str,
    v: &Value,
) -> Result<(), ToolError> {
    let path = path.trim().trim_start_matches('.');
    if path.is_empty() {
        return apply_json(world, root, v, "value");
    }
    use bevy::reflect::ReflectPath;
    let root_type = root.reflect_short_type_path().to_string();
    let field = path.reflect_element_mut(root).map_err(|e| {
        ToolError::new(
            "FIELD_NOT_FOUND",
            format!("'{path}' is not a property of {root_type}: {e}"),
        )
        .hint("Use inspect_entity or describe_component_type to see the field names.")
    })?;
    apply_json(world, field, v, path)
}

// =====================================================================
// Type descriptions (what is editable)
// =====================================================================

/// Field schema of a type, for `describe_component_type` and `inspect_entity`.
pub fn describe_type(registry: &TypeRegistry, info: &TypeInfo, depth: usize) -> Value {
    use becy_runtime::inspect::{Hidden, InspectorRange, ReadOnly, Unit};
    let field_json = |name: &str,
                      ty_id: TypeId,
                      ty_path: &str,
                      docs: Option<&str>,
                      attrs: &bevy::reflect::attributes::CustomAttributes| {
        let mut f = json!({ "name": name, "type": super::super::introspect::short(ty_path) });
        if let Some(d) = docs.map(str::trim).filter(|d| !d.is_empty()) {
            f["doc"] = json!(d.split("\n\n").next().unwrap_or(d).replace('\n', " "));
        }
        if attrs.contains::<ReadOnly>() {
            f["editable"] = json!(false);
        }
        if attrs.contains::<Hidden>() {
            f["hidden"] = json!(true);
        }
        if let Some(r) = attrs.get::<InspectorRange>() {
            f["range"] = json!([r.min, r.max]);
        }
        if let Some(u) = attrs.get::<Unit>() {
            f["unit"] = json!(u.0);
        }
        if let Some(a) = attrs.get::<becy_runtime::AssetFilter>() {
            f["asset_kind"] = json!(format!("{a:?}"));
        }
        if let Some(reg) = registry.get(ty_id) {
            let inner = reg.type_info();
            if let Some(vs) = enum_variants(inner) {
                f["variants"] = json!(vs);
            }
            if depth > 0 && matches!(inner, TypeInfo::Struct(_)) && !is_leaf(ty_id) {
                f["fields"] = describe_type(registry, inner, depth - 1)["fields"].clone();
            }
        }
        f
    };
    let mut out = json!({ "type": info.type_path_table().short_path(), "path": info.type_path() });
    if let Some(d) = becy_runtime::inspect::type_summary(info) {
        out["doc"] = json!(d);
    }
    match info {
        TypeInfo::Struct(s) => {
            out["kind"] = json!("struct");
            out["fields"] = Value::Array(
                s.iter()
                    .map(|f| {
                        field_json(
                            f.name(),
                            f.type_id(),
                            f.type_path(),
                            f.docs(),
                            f.custom_attributes(),
                        )
                    })
                    .collect(),
            );
        }
        TypeInfo::TupleStruct(s) => {
            out["kind"] = json!("tuple_struct");
            out["fields"] = Value::Array(
                s.iter()
                    .map(|f| {
                        field_json(
                            &f.index().to_string(),
                            f.type_id(),
                            f.type_path(),
                            f.docs(),
                            f.custom_attributes(),
                        )
                    })
                    .collect(),
            );
        }
        TypeInfo::Enum(e) => {
            out["kind"] = json!("enum");
            out["variants"] = Value::Array(
                e.iter()
                    .map(|v| match v {
                        bevy::reflect::enums::VariantInfo::Struct(s) => json!({ "name": s.name(), "fields": s.iter().map(|f| json!({ "name": f.name(), "type": super::super::introspect::short(f.type_path()) })).collect::<Vec<_>>() }),
                        bevy::reflect::enums::VariantInfo::Tuple(t) => json!({ "name": t.name(), "fields": t.iter().map(|f| json!({ "type": super::super::introspect::short(f.type_path()) })).collect::<Vec<_>>() }),
                        bevy::reflect::enums::VariantInfo::Unit(u) => json!({ "name": u.name() }),
                    })
                    .collect(),
            );
        }
        _ => {
            out["kind"] = json!("value");
        }
    }
    out
}

fn is_leaf(t: TypeId) -> bool {
    t == TypeId::of::<Vec3>()
        || t == TypeId::of::<Vec2>()
        || t == TypeId::of::<Vec4>()
        || t == TypeId::of::<Quat>()
        || t == TypeId::of::<Color>()
        || t == TypeId::of::<AssetUuid>()
        || t == TypeId::of::<ObjectRef>()
        || t == TypeId::of::<Transform>()
}

/// A default instance of a reflected type (for add_component).
pub fn default_value(
    world: &mut World,
    type_id: TypeId,
) -> Result<Box<dyn PartialReflect>, ToolError> {
    let registry = world.resource::<AppTypeRegistry>().clone();
    let (default, from_world, name) = {
        let r = registry.read();
        let reg = r
            .get(type_id)
            .ok_or_else(|| ToolError::new("UNKNOWN_COMPONENT_TYPE", "type is not registered"))?;
        (
            reg.data::<ReflectDefault>().cloned(),
            reg.data::<ReflectFromWorld>().cloned(),
            reg.type_info().type_path_table().short_path().to_string(),
        )
    };
    if let Some(d) = default {
        return Ok(d.default().into_partial_reflect());
    }
    if let Some(f) = from_world {
        return Ok(f.from_world(world).into_partial_reflect());
    }
    Err(ToolError::new("NO_DEFAULT", format!("{name} has no default value"))
        .hint("Pass the complete value in 'value' (see describe_component_type), or add #[reflect(Default)] to the type."))
}
