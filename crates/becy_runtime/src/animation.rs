//! Animation: authored clips, a state machine, and Bevy's animation player.
//!
//! * **Clips** (`.anim.ron`, [`ClipDesc`]): tracks of keyframes on any
//!   reflected field of any component of the animated object or its
//!   descendants (`Transform.translation`, `SimpleMaterial.base_color`,
//!   `Health.current`…), plus named events. Values: `f32`, `Vec2`, `Vec3`,
//!   `Vec4`, `Quat`, `Color`; per-key interpolation (linear, step, smooth,
//!   ease in/out).
//! * At runtime each clip is compiled into a real Bevy [`AnimationClip`]
//!   (curves through reflection, see [`ReflectedProperty`]), so authored clips
//!   and glTF skeletal clips play through the same [`AnimationPlayer`] and
//!   [`AnimationGraph`] and blend together.
//! * **[`Animator`]**: a state machine (states, 1D blends, transitions with
//!   conditions and exit times, parameters) authored inline on an object.
//!   [`AnimatorState`] holds the live state and is the scripting API
//!   (`set_float`, `set_bool`, `trigger`).
//! * **Events**: clip events fire [`AnimationMarker`] (observable on the
//!   player entity) and an [`AnimationEventFired`] message.
//!
//! Animators only play while gameplay runs; in Edit mode objects keep their
//! authored values (the editor previews clips itself).

use crate::inspect::{ComponentCategory, Hidden, InspectorRange};
use crate::{AssetFilter, AssetManifest, AssetUuid};
use bevy::animation::animation_curves::{AnimatableCurve, AnimatableProperty, EvaluatorId};
use bevy::animation::graph::{AnimationGraph, AnimationGraphHandle, AnimationNodeIndex};
use bevy::animation::{
    AnimatedBy, AnimationClip, AnimationEvaluationError, AnimationEvent, AnimationPlayer,
    AnimationTargetId, RepeatAnimation,
};
use bevy::asset::{AssetLoader, LoadContext, io::Reader};
use bevy::curve::{Curve, Interval};
use bevy::platform::collections::{HashMap, HashSet};
use bevy::platform::hash::Hashed;
use bevy::prelude::*;
use bevy::reflect::{ParsedPath, ReflectFromPtr};
use serde::{Deserialize, Serialize};
use std::any::TypeId;

pub const CLIP_EXTENSION: &str = "anim.ron";

// ============================================================ clip data

/// How a key blends towards the next one.
#[derive(Reflect, Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq)]
#[reflect(Default, Clone)]
pub enum Interpolation {
    #[default]
    Linear,
    /// Hold the value until the next key.
    Step,
    /// Ease in and out (smoothstep).
    Smooth,
    EaseIn,
    EaseOut,
    /// A custom curve with two tangent handles (CSS-style cubic Bézier from
    /// (0,0) to (1,1)). Handle heights outside 0..1 overshoot or anticipate.
    Bezier {
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
    },
}

impl Interpolation {
    /// The default Bézier (ease in-out).
    pub const BEZIER: Interpolation = Interpolation::Bezier {
        x1: 0.42,
        y1: 0.0,
        x2: 0.58,
        y2: 1.0,
    };
    pub const ALL: [Interpolation; 6] = [
        Interpolation::Linear,
        Interpolation::Step,
        Interpolation::Smooth,
        Interpolation::EaseIn,
        Interpolation::EaseOut,
        Interpolation::BEZIER,
    ];
    /// Same kind (ignoring Bézier handle values).
    pub fn same_kind(self, other: Interpolation) -> bool {
        std::mem::discriminant(&self) == std::mem::discriminant(&other)
    }
    /// Shape the 0..1 progress between two keys.
    pub fn ease(self, s: f32) -> f32 {
        let s = s.clamp(0.0, 1.0);
        match self {
            Interpolation::Linear => s,
            Interpolation::Step => 0.0,
            Interpolation::Smooth => s * s * (3.0 - 2.0 * s),
            Interpolation::EaseIn => s * s,
            Interpolation::EaseOut => 1.0 - (1.0 - s) * (1.0 - s),
            Interpolation::Bezier { x1, y1, x2, y2 } => {
                cubic_bezier(x1.clamp(0.0, 1.0), y1, x2.clamp(0.0, 1.0), y2, s)
            }
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Interpolation::Linear => "Linear",
            Interpolation::Step => "Step",
            Interpolation::Smooth => "Smooth",
            Interpolation::EaseIn => "Ease in",
            Interpolation::EaseOut => "Ease out",
            Interpolation::Bezier { .. } => "Bézier curve",
        }
    }
}

/// y at progress `x` on the cubic Bézier (0,0)-(x1,y1)-(x2,y2)-(1,1):
/// solve x(u) = x (Newton, then bisection), return y(u).
pub fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, x: f32) -> f32 {
    let bez = |a: f32, b: f32, u: f32| {
        3.0 * (1.0 - u) * (1.0 - u) * u * a + 3.0 * (1.0 - u) * u * u * b + u * u * u
    };
    let dbez = |a: f32, b: f32, u: f32| {
        3.0 * (1.0 - u) * (1.0 - u) * a + 6.0 * (1.0 - u) * u * (b - a) + 3.0 * u * u * (1.0 - b)
    };
    let mut u = x;
    for _ in 0..8 {
        let err = bez(x1, x2, u) - x;
        if err.abs() < 1e-6 {
            return bez(y1, y2, u);
        }
        let d = dbez(x1, x2, u);
        if d.abs() < 1e-6 {
            break;
        }
        u = (u - err / d).clamp(0.0, 1.0);
    }
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    u = x;
    for _ in 0..40 {
        let v = bez(x1, x2, u);
        if (v - x).abs() < 1e-6 {
            break;
        }
        if v < x {
            lo = u
        } else {
            hi = u
        }
        u = (lo + hi) * 0.5;
    }
    bez(y1, y2, u)
}

/// A keyframe value. All keys of a track have the same kind.
#[derive(Reflect, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[reflect(Default, Clone)]
pub enum KeyValue {
    F32(f32),
    Vec2(Vec2),
    Vec3(Vec3),
    Vec4(Vec4),
    Quat(Quat),
    Color(Color),
}

impl Default for KeyValue {
    fn default() -> Self {
        KeyValue::F32(0.0)
    }
}

impl KeyValue {
    /// Read an animatable value from a reflected field.
    pub fn read(field: &dyn PartialReflect) -> Option<KeyValue> {
        if let Some(v) = field.try_downcast_ref::<f32>() {
            return Some(KeyValue::F32(*v));
        }
        if let Some(v) = field.try_downcast_ref::<Vec2>() {
            return Some(KeyValue::Vec2(*v));
        }
        if let Some(v) = field.try_downcast_ref::<Vec3>() {
            return Some(KeyValue::Vec3(*v));
        }
        if let Some(v) = field.try_downcast_ref::<Vec4>() {
            return Some(KeyValue::Vec4(*v));
        }
        if let Some(v) = field.try_downcast_ref::<Quat>() {
            return Some(KeyValue::Quat(*v));
        }
        if let Some(v) = field.try_downcast_ref::<Color>() {
            return Some(KeyValue::Color(*v));
        }
        None
    }
    /// Write into a reflected field of the same type.
    pub fn write(&self, field: &mut dyn PartialReflect) -> bool {
        match *self {
            KeyValue::F32(v) => field.try_downcast_mut::<f32>().map(|f| *f = v).is_some(),
            KeyValue::Vec2(v) => field.try_downcast_mut::<Vec2>().map(|f| *f = v).is_some(),
            KeyValue::Vec3(v) => field.try_downcast_mut::<Vec3>().map(|f| *f = v).is_some(),
            KeyValue::Vec4(v) => field.try_downcast_mut::<Vec4>().map(|f| *f = v).is_some(),
            KeyValue::Quat(v) => field.try_downcast_mut::<Quat>().map(|f| *f = v).is_some(),
            KeyValue::Color(v) => field.try_downcast_mut::<Color>().map(|f| *f = v).is_some(),
        }
    }
    pub fn kind(&self) -> &'static str {
        match self {
            KeyValue::F32(_) => "f32",
            KeyValue::Vec2(_) => "Vec2",
            KeyValue::Vec3(_) => "Vec3",
            KeyValue::Vec4(_) => "Vec4",
            KeyValue::Quat(_) => "Quat",
            KeyValue::Color(_) => "Color",
        }
    }
    pub fn same_kind(&self, other: &KeyValue) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
    }
    /// Blend `self → other` by `s` (0..1). Colours blend in linear space,
    /// rotations along the shortest arc.
    pub fn lerp(&self, other: &KeyValue, s: f32) -> KeyValue {
        match (*self, *other) {
            (KeyValue::F32(a), KeyValue::F32(b)) => KeyValue::F32(a + (b - a) * s),
            (KeyValue::Vec2(a), KeyValue::Vec2(b)) => KeyValue::Vec2(a.lerp(b, s)),
            (KeyValue::Vec3(a), KeyValue::Vec3(b)) => KeyValue::Vec3(a.lerp(b, s)),
            (KeyValue::Vec4(a), KeyValue::Vec4(b)) => KeyValue::Vec4(a.lerp(b, s)),
            (KeyValue::Quat(a), KeyValue::Quat(b)) => KeyValue::Quat(a.slerp(b, s)),
            (KeyValue::Color(a), KeyValue::Color(b)) => {
                KeyValue::Color(Color::LinearRgba(a.to_linear().mix(&b.to_linear(), s)))
            }
            (a, _) => a,
        }
    }
    /// Scalar channels for plotting (colour as linear RGBA, rotation as Euler degrees).
    pub fn channels(&self) -> Vec<f32> {
        match *self {
            KeyValue::F32(v) => vec![v],
            KeyValue::Vec2(v) => v.to_array().to_vec(),
            KeyValue::Vec3(v) => v.to_array().to_vec(),
            KeyValue::Vec4(v) => v.to_array().to_vec(),
            KeyValue::Quat(q) => {
                let (x, y, z) = q.to_euler(EulerRot::XYZ);
                vec![x.to_degrees(), y.to_degrees(), z.to_degrees()]
            }
            KeyValue::Color(c) => c.to_linear().to_f32_array().to_vec(),
        }
    }
    pub fn channel_names(&self) -> &'static [&'static str] {
        match self {
            KeyValue::F32(_) => &["value"],
            KeyValue::Vec2(_) => &["x", "y"],
            KeyValue::Vec3(_) | KeyValue::Quat(_) => &["x", "y", "z"],
            KeyValue::Vec4(_) => &["x", "y", "z", "w"],
            KeyValue::Color(_) => &["r", "g", "b", "a"],
        }
    }
}

#[derive(Reflect, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default)]
#[reflect(Default, Clone)]
pub struct Keyframe {
    pub time: f32,
    pub value: KeyValue,
    /// Interpolation towards the next key.
    #[serde(default)]
    pub interpolation: Interpolation,
}

/// Keyframes for one property of one object.
#[derive(Reflect, Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[reflect(Default, Clone)]
pub struct Track {
    /// Object path below the animated root, by name (`""` = the root itself,
    /// `"Arm/Hand"` = its child `Arm`'s child `Hand`).
    #[serde(default)]
    pub target: String,
    /// Full type path of the component (e.g. `bevy_transform::components::transform::Transform`).
    pub component: String,
    /// Field path inside the component (e.g. `translation`, `color.alpha`);
    /// empty = the component itself.
    #[serde(default)]
    pub field: String,
    pub keys: Vec<Keyframe>,
}

impl Track {
    /// Short label: `Arm/Hand · Transform.rotation`.
    pub fn label(&self) -> String {
        let comp = self
            .component
            .rsplit("::")
            .next()
            .unwrap_or(&self.component);
        let prop = if self.field.is_empty() {
            comp.to_string()
        } else {
            format!("{comp}.{}", self.field)
        };
        if self.target.is_empty() {
            prop
        } else {
            format!("{} · {prop}", self.target)
        }
    }
    /// Keep keys sorted by time.
    pub fn sort(&mut self) {
        self.keys.sort_by(|a, b| a.time.total_cmp(&b.time));
    }
    /// The value at `t` (clamped to the first/last key).
    pub fn sample(&self, t: f32) -> Option<KeyValue> {
        sample_keys(
            &self.keys,
            t,
            |k| (k.time, k.value, k.interpolation),
            |a, b, s| a.lerp(&b, s),
        )
    }
    pub fn key_at(&self, t: f32, tolerance: f32) -> Option<usize> {
        self.keys
            .iter()
            .position(|k| (k.time - t).abs() <= tolerance)
    }
}

/// Shared keyframe sampling (used by the editor preview and the runtime curves).
fn sample_keys<K, V: Copy>(
    keys: &[K],
    t: f32,
    get: impl Fn(&K) -> (f32, V, Interpolation),
    lerp: impl Fn(V, V, f32) -> V,
) -> Option<V> {
    let first = get(keys.first()?);
    if t <= first.0 || keys.len() == 1 {
        return Some(first.1);
    }
    let last = get(keys.last()?);
    if t >= last.0 {
        return Some(last.1);
    }
    let i = keys.partition_point(|k| get(k).0 <= t).max(1) - 1;
    let (t0, a, interp) = get(&keys[i]);
    let (t1, b, _) = get(&keys[i + 1]);
    let s = if t1 > t0 { (t - t0) / (t1 - t0) } else { 1.0 };
    Some(lerp(a, b, interp.ease(s)))
}

/// A named moment in a clip (footstep, hit frame…).
#[derive(Reflect, Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[reflect(Default, Clone)]
pub struct ClipEvent {
    pub time: f32,
    pub name: String,
}

/// An authored animation clip (`.anim.ron`).
#[derive(Asset, Reflect, Serialize, Deserialize, Clone, Debug, PartialEq)]
#[reflect(Default, Clone)]
#[serde(default)]
pub struct ClipDesc {
    /// Length in seconds.
    pub duration: f32,
    pub tracks: Vec<Track>,
    pub events: Vec<ClipEvent>,
}

impl Default for ClipDesc {
    fn default() -> Self {
        Self {
            duration: 1.0,
            tracks: Vec::new(),
            events: Vec::new(),
        }
    }
}

impl ClipDesc {
    pub fn from_ron(text: &str) -> Result<Self, String> {
        ron::from_str(text).map_err(|e| e.to_string())
    }
    pub fn to_ron(&self) -> Result<String, String> {
        ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default())
            .map_err(|e| e.to_string())
    }
    pub fn find_track(&self, target: &str, component: &str, field: &str) -> Option<usize> {
        self.tracks
            .iter()
            .position(|t| t.target == target && t.component == component && t.field == field)
    }
    /// Set (or insert) a key at `time` on the track, creating the track.
    pub fn set_key(
        &mut self,
        target: &str,
        component: &str,
        field: &str,
        time: f32,
        value: KeyValue,
    ) -> Result<(), String> {
        let i = match self.find_track(target, component, field) {
            Some(i) => i,
            None => {
                self.tracks.push(Track {
                    target: target.into(),
                    component: component.into(),
                    field: field.into(),
                    keys: Vec::new(),
                });
                self.tracks.len() - 1
            }
        };
        let track = &mut self.tracks[i];
        if track
            .keys
            .first()
            .is_some_and(|k| !k.value.same_kind(&value))
        {
            return Err(format!(
                "track {} holds {} values, not {}",
                track.label(),
                track.keys[0].value.kind(),
                value.kind()
            ));
        }
        match track.key_at(time, 1e-4) {
            Some(k) => track.keys[k].value = value,
            None => {
                let interpolation = track
                    .keys
                    .last()
                    .map(|k| k.interpolation)
                    .unwrap_or_default();
                track.keys.push(Keyframe {
                    time,
                    value,
                    interpolation,
                });
                track.sort();
            }
        }
        self.duration = self.duration.max(time);
        Ok(())
    }
}

// ============================================================ loader

#[derive(Default, TypePath)]
pub struct ClipLoader;

#[derive(Debug)]
pub enum ClipLoaderError {
    Io(std::io::Error),
    Parse(String),
}

impl std::fmt::Display for ClipLoaderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "could not read animation clip: {e}"),
            Self::Parse(e) => write!(f, "invalid animation clip: {e}"),
        }
    }
}

impl std::error::Error for ClipLoaderError {}

impl From<std::io::Error> for ClipLoaderError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

impl AssetLoader for ClipLoader {
    type Asset = ClipDesc;
    type Settings = ();
    type Error = ClipLoaderError;

    async fn load(
        &self,
        reader: &mut dyn Reader,
        _settings: &(),
        _cx: &mut LoadContext<'_>,
    ) -> Result<ClipDesc, ClipLoaderError> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        let text =
            std::str::from_utf8(&bytes).map_err(|e| ClipLoaderError::Parse(e.to_string()))?;
        ClipDesc::from_ron(text).map_err(ClipLoaderError::Parse)
    }

    fn extensions(&self) -> &[&str] {
        &[CLIP_EXTENSION]
    }
}

// ============================================================ Bevy curves

/// Keyframes of one value type, as a Bevy [`Curve`].
#[derive(Reflect, Clone, Debug)]
#[reflect(opaque, Clone, Debug)]
pub struct KeyCurve<T: Clone + std::fmt::Debug + Send + Sync + TypePath + 'static> {
    keys: Vec<(f32, T, Interpolation)>,
    duration: f32,
    #[reflect(ignore)]
    lerp: fn(&T, &T, f32) -> T,
}

impl<T: Clone + std::fmt::Debug + Send + Sync + TypePath + 'static> Curve<T> for KeyCurve<T> {
    fn domain(&self) -> Interval {
        Interval::new(0.0, self.duration.max(1e-4)).unwrap_or(Interval::UNIT)
    }
    fn sample_unchecked(&self, t: f32) -> T {
        let keys = &self.keys;
        if keys.len() == 1 || t <= keys[0].0 {
            return keys[0].1.clone();
        }
        let last = &keys[keys.len() - 1];
        if t >= last.0 {
            return last.1.clone();
        }
        let i = keys.partition_point(|k| k.0 <= t).max(1) - 1;
        let (t0, a, interp) = &keys[i];
        let (t1, b, _) = &keys[i + 1];
        let s = if t1 > t0 { (t - t0) / (t1 - t0) } else { 1.0 };
        (self.lerp)(a, b, interp.ease(s))
    }
}

/// An animatable field reached through reflection: component (by id) + field
/// path. This lets clips animate any reflected component, not only fields
/// known at compile time.
#[derive(Clone)]
pub struct ReflectedProperty<T> {
    component: bevy::ecs::component::ComponentId,
    component_type: TypeId,
    cast: fn(*mut ()) -> *mut dyn Reflect,
    path: Option<ParsedPath>,
    field: fn(&mut dyn PartialReflect) -> Option<&mut T>,
    evaluator: Hashed<(TypeId, usize)>,
}

impl<T: bevy::animation::animatable::Animatable + Clone + Send + Sync + 'static> AnimatableProperty
    for ReflectedProperty<T>
{
    type Property = T;

    fn get_mut<'a>(
        &self,
        entity: &'a mut bevy::animation::AnimationEntityMut,
    ) -> Result<&'a mut T, AnimationEvaluationError> {
        let component = entity
            .get_mut_by_id::<bevy::ecs::component::ComponentId>(self.component)
            .ok_or(AnimationEvaluationError::ComponentNotPresent(
                self.component_type,
            ))?;
        let ptr = component.into_inner();
        // SAFETY: `component` is the id of `component_type`, and `cast` comes
        // from that type's `ReflectFromPtr` (checked in `compile_clip`).
        let value: &'a mut dyn Reflect = unsafe { &mut *(self.cast)(ptr.as_ptr().cast::<()>()) };
        let field: &'a mut dyn PartialReflect = match &self.path {
            Some(path) => value
                .reflect_path_mut(path)
                .map_err(|_| AnimationEvaluationError::PropertyNotPresent(TypeId::of::<T>()))?,
            None => value.as_partial_reflect_mut(),
        };
        (self.field)(field).ok_or(AnimationEvaluationError::PropertyNotPresent(
            TypeId::of::<T>(),
        ))
    }

    fn evaluator_id(&self) -> EvaluatorId<'_> {
        EvaluatorId::ComponentField(&self.evaluator)
    }
}

fn field_as<T: Reflect>(f: &mut dyn PartialReflect) -> Option<&mut T> {
    f.try_downcast_mut::<T>()
}

/// Colours animate as linear RGBA: the field is switched to that
/// representation (same colour) so the curve can write into it.
fn field_as_linear(f: &mut dyn PartialReflect) -> Option<&mut LinearRgba> {
    let c = f.try_downcast_mut::<Color>()?;
    if !matches!(c, Color::LinearRgba(_)) {
        *c = Color::LinearRgba(c.to_linear());
    }
    match c {
        Color::LinearRgba(l) => Some(l),
        _ => None,
    }
}

/// The animation target id for an object path below the animated root.
pub fn target_id(path: &str) -> AnimationTargetId {
    let names: Vec<Name> = path
        .split('/')
        .filter(|s| !s.is_empty())
        .map(|s| Name::new(s.to_string()))
        .collect();
    AnimationTargetId::from_names(names.iter())
}

/// Fired when playback passes a clip event. Observe it on the animated
/// object (`On<AnimationMarker>`) or read [`AnimationEventFired`] messages.
#[derive(AnimationEvent, Reflect, Clone, Debug)]
pub struct AnimationMarker {
    pub name: String,
}

#[derive(Message, Clone, Debug, PartialEq)]
pub struct AnimationEventFired {
    /// The animated object (the [`Animator`]).
    pub entity: Entity,
    pub name: String,
}

/// Compile an authored clip into a Bevy clip. Problems with single tracks
/// are reported, and those tracks skipped.
pub fn compile_clip(world: &mut World, desc: &ClipDesc) -> (AnimationClip, Vec<String>) {
    let mut clip = AnimationClip::default();
    let mut problems = Vec::new();
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    for track in &desc.tracks {
        let Some(first) = track.keys.first() else {
            continue;
        };
        if track.keys.iter().any(|k| !k.value.same_kind(&first.value)) {
            problems.push(format!("{}: keys have mixed value types", track.label()));
            continue;
        }
        let Some(reg) = registry.get_with_type_path(&track.component) else {
            problems.push(format!(
                "{}: unknown component type {}",
                track.label(),
                track.component
            ));
            continue;
        };
        let (Some(rc), Some(from_ptr)) =
            (reg.data::<ReflectComponent>(), reg.data::<ReflectFromPtr>())
        else {
            problems.push(format!(
                "{}: {} is not a reflected component",
                track.label(),
                track.component
            ));
            continue;
        };
        if from_ptr.type_id() != reg.type_id() {
            problems.push(format!("{}: inconsistent reflection data", track.label()));
            continue;
        }
        let component = rc.register_component(world);
        let path = if track.field.is_empty() {
            None
        } else {
            match ParsedPath::parse(&track.field) {
                Ok(p) => Some(p),
                Err(e) => {
                    problems.push(format!("{}: bad field path: {e}", track.label()));
                    continue;
                }
            }
        };
        let evaluator = Hashed::new((reg.type_id(), {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            track.field.hash(&mut h);
            h.finish() as usize
        }));
        let target = target_id(&track.target);
        macro_rules! add {
            ($t:ty, $variant:ident, $conv:expr, $field:expr, $lerp:expr) => {{
                let keys: Vec<(f32, $t, Interpolation)> = track
                    .keys
                    .iter()
                    .filter_map(|k| match k.value {
                        KeyValue::$variant(v) => Some((k.time, $conv(v), k.interpolation)),
                        _ => None,
                    })
                    .collect();
                let property = ReflectedProperty::<$t> {
                    component,
                    component_type: reg.type_id(),
                    cast: from_ptr.raw_pointer_cast(),
                    path,
                    field: $field,
                    evaluator,
                };
                clip.add_curve_to_target(
                    target,
                    AnimatableCurve::new(
                        property,
                        KeyCurve {
                            keys,
                            duration: desc.duration,
                            lerp: $lerp,
                        },
                    ),
                );
            }};
        }
        match first.value {
            KeyValue::F32(_) => add!(f32, F32, |v| v, field_as::<f32>, |a: &f32, b: &f32, s| a
                + (b - a) * s),
            KeyValue::Vec2(_) => add!(
                Vec2,
                Vec2,
                |v| v,
                field_as::<Vec2>,
                |a: &Vec2, b: &Vec2, s| a.lerp(*b, s)
            ),
            KeyValue::Vec3(_) => add!(
                Vec3,
                Vec3,
                |v| v,
                field_as::<Vec3>,
                |a: &Vec3, b: &Vec3, s| a.lerp(*b, s)
            ),
            KeyValue::Vec4(_) => add!(
                Vec4,
                Vec4,
                |v| v,
                field_as::<Vec4>,
                |a: &Vec4, b: &Vec4, s| a.lerp(*b, s)
            ),
            KeyValue::Quat(_) => add!(
                Quat,
                Quat,
                |v| v,
                field_as::<Quat>,
                |a: &Quat, b: &Quat, s| a.slerp(*b, s)
            ),
            KeyValue::Color(_) => add!(
                LinearRgba,
                Color,
                |v: Color| v.to_linear(),
                field_as_linear,
                |a: &LinearRgba, b: &LinearRgba, s| a.mix(b, s)
            ),
        }
    }
    for ev in &desc.events {
        clip.add_event(
            ev.time.clamp(0.0, desc.duration),
            AnimationMarker {
                name: ev.name.clone(),
            },
        );
    }
    clip.set_duration(desc.duration.max(1e-4));
    (clip, problems)
}

/// Compiled clips, one Bevy clip per authored clip asset. Handles are stable:
/// editing a clip replaces the compiled content in place.
#[derive(Resource, Default)]
pub struct ClipLibrary {
    compiled: HashMap<AssetId<ClipDesc>, Handle<AnimationClip>>,
    /// Keeps authored clips loaded while referenced by animators.
    sources: HashMap<String, Handle<ClipDesc>>,
    /// Problems found when compiling, per clip.
    pub problems: HashMap<AssetId<ClipDesc>, Vec<String>>,
}

impl ClipLibrary {
    pub fn compiled(&self, id: AssetId<ClipDesc>) -> Option<Handle<AnimationClip>> {
        self.compiled.get(&id).cloned()
    }
}

fn compile_changed_clips(
    world: &mut World,
    mut reader: Local<Option<bevy::ecs::message::MessageCursor<AssetEvent<ClipDesc>>>>,
) {
    let messages = world.resource::<Messages<AssetEvent<ClipDesc>>>();
    let cursor = reader.get_or_insert_with(|| messages.get_cursor());
    let changed: Vec<AssetId<ClipDesc>> = cursor
        .read(messages)
        .filter_map(|e| match e {
            AssetEvent::Added { id }
            | AssetEvent::Modified { id }
            | AssetEvent::LoadedWithDependencies { id } => Some(*id),
            _ => None,
        })
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    for id in changed {
        let Some(desc) = world.resource::<Assets<ClipDesc>>().get(id).cloned() else {
            continue;
        };
        let (clip, problems) = compile_clip(world, &desc);
        for p in &problems {
            warn!("Animation clip: {p}");
        }
        let existing = world.resource::<ClipLibrary>().compiled.get(&id).cloned();
        let handle = match existing {
            Some(h) => {
                let _ = world
                    .resource_mut::<Assets<AnimationClip>>()
                    .insert(h.id(), clip);
                h
            }
            None => world.resource_mut::<Assets<AnimationClip>>().add(clip),
        };
        let mut lib = world.resource_mut::<ClipLibrary>();
        lib.compiled.insert(id, handle);
        lib.problems.insert(id, problems);
    }
}

// ============================================================ animator

/// A clip to play: an authored clip asset, or animation `index` of a model.
#[derive(Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(Default, Clone)]
pub struct ClipRef {
    #[reflect(@AssetFilter("Animation|Model"))]
    pub clip: Option<AssetUuid>,
    /// For models: which of the file's animations.
    pub index: u32,
}

impl ClipRef {
    pub fn to(clip: AssetUuid) -> Self {
        Self {
            clip: Some(clip),
            index: 0,
        }
    }
}

#[derive(Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(Default, Clone)]
pub struct BlendPoint {
    /// Parameter value at which this clip plays fully.
    pub at: f32,
    pub motion: ClipRef,
}

/// A clip placed in a 2D blend space.
#[derive(Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(Default, Clone)]
pub struct BlendPoint2D {
    /// Parameter values (x, y) at which this clip plays fully.
    pub at: Vec2,
    pub motion: ClipRef,
}

#[derive(Reflect, Clone, Debug, PartialEq)]
#[reflect(Default, Clone)]
pub enum Motion {
    Clip(ClipRef),
    /// Blend between clips by a float parameter (e.g. speed: idle → walk → run).
    Blend1D {
        parameter: String,
        points: Vec<BlendPoint>,
    },
    /// Blend by two float parameters (e.g. move x / move y: idle, walk
    /// forward/back, strafe left/right). Clips nearer the point weigh more.
    Blend2D {
        x_parameter: String,
        y_parameter: String,
        points: Vec<BlendPoint2D>,
    },
}

impl Default for Motion {
    fn default() -> Self {
        Motion::Clip(ClipRef::default())
    }
}

impl Motion {
    pub fn clips(&self) -> Vec<&ClipRef> {
        match self {
            Motion::Clip(c) => vec![c],
            Motion::Blend1D { points, .. } => points.iter().map(|p| &p.motion).collect(),
            Motion::Blend2D { points, .. } => points.iter().map(|p| &p.motion).collect(),
        }
    }
}

#[derive(Reflect, Clone, Debug, PartialEq)]
#[reflect(Default, Clone)]
pub struct AnimState {
    pub name: String,
    pub motion: Motion,
    #[reflect(@InspectorRange::new(-10.0, 10.0))]
    pub speed: f32,
    pub looping: bool,
    /// Position in the state machine editor.
    #[reflect(@Hidden)]
    pub editor_position: Vec2,
}

impl Default for AnimState {
    fn default() -> Self {
        Self {
            name: "State".into(),
            motion: Motion::default(),
            speed: 1.0,
            looping: true,
            editor_position: Vec2::ZERO,
        }
    }
}

#[derive(Reflect, Clone, Copy, Debug, PartialEq)]
#[reflect(Default, Clone)]
pub enum ParamValue {
    Float(f32),
    Bool(bool),
    /// A one-shot flag, cleared when a transition uses it.
    Trigger,
}

impl Default for ParamValue {
    fn default() -> Self {
        ParamValue::Float(0.0)
    }
}

#[derive(Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(Default, Clone)]
pub struct AnimParam {
    pub name: String,
    /// Kind and starting value.
    pub default: ParamValue,
}

#[derive(Reflect, Clone, Copy, Debug, PartialEq)]
#[reflect(Default, Clone)]
pub enum Test {
    Greater(f32),
    Less(f32),
    IsTrue,
    IsFalse,
    /// The trigger is set (consumed by the transition).
    Triggered,
}

impl Default for Test {
    fn default() -> Self {
        Test::IsTrue
    }
}

#[derive(Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(Default, Clone)]
pub struct Condition {
    pub parameter: String,
    pub test: Test,
}

/// The "from" state name that matches every state.
pub const ANY_STATE: &str = "*";

#[derive(Reflect, Clone, Debug, PartialEq)]
#[reflect(Default, Clone)]
pub struct Transition {
    /// Source state name, or `*` for any state.
    pub from: String,
    pub to: String,
    /// Cross-fade length in seconds.
    #[reflect(@InspectorRange::new(0.0, 10.0))]
    pub duration: f32,
    /// Only leave after this much of the source state's clip has played
    /// (normalized, 1 = one full play).
    pub exit_time: Option<f32>,
    /// All must hold (none = leave as soon as the exit time allows).
    pub conditions: Vec<Condition>,
}

impl Default for Transition {
    fn default() -> Self {
        Self {
            from: String::new(),
            to: String::new(),
            duration: 0.25,
            exit_time: None,
            conditions: Vec::new(),
        }
    }
}

/// How a layer combines with the layers below it.
#[derive(Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[reflect(Default, Clone)]
pub enum LayerBlend {
    /// Replace the animation of the masked objects (by the layer's weight).
    #[default]
    Override,
    /// Add the layer's values on top (author its clips as offsets: a
    /// translation of 0 and a rotation of identity change nothing).
    Additive,
}

/// An animation layer: its own state machine, limited to part of the
/// hierarchy by a mask (e.g. an upper-body "Wave" over the base "Walk").
#[derive(Reflect, Clone, Debug, PartialEq)]
#[reflect(Default, Clone)]
pub struct AnimLayer {
    pub name: String,
    #[reflect(@InspectorRange::new(0.0, 1.0), @crate::inspect::Slider)]
    pub weight: f32,
    /// A float parameter that drives the weight (empty = use `weight`).
    pub weight_parameter: String,
    /// Object paths below the animated root (each with its descendants), e.g.
    /// `Armature/Hips/Spine`. Empty = the whole hierarchy.
    pub mask: Vec<String>,
    pub blend: LayerBlend,
    pub states: Vec<AnimState>,
    pub transitions: Vec<Transition>,
    pub default_state: String,
}

impl Default for AnimLayer {
    fn default() -> Self {
        Self {
            name: "Layer".into(),
            weight: 1.0,
            weight_parameter: String::new(),
            mask: Vec::new(),
            blend: LayerBlend::Override,
            states: Vec::new(),
            transitions: Vec::new(),
            default_state: String::new(),
        }
    }
}

impl AnimLayer {
    /// Does the mask include the object at `path`?
    pub fn includes(&self, path: &str) -> bool {
        self.mask.is_empty()
            || self
                .mask
                .iter()
                .any(|m| m.is_empty() || path == m || path.starts_with(&format!("{m}/")))
    }
}

/// Plays animations through a state machine (Unity Animator Controller /
/// Godot AnimationTree). Scripts drive it through [`AnimatorState`].
#[derive(Component, Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(Component, Default, Clone, @ComponentCategory("Animation"))]
pub struct Animator {
    /// A shared controller asset (`.controller.ron`): its states,
    /// transitions and parameters replace the ones below (kept in sync), so
    /// several objects use one state machine.
    #[reflect(default, @AssetFilter(".controller.ron"))]
    pub controller: Option<AssetUuid>,
    pub states: Vec<AnimState>,
    pub transitions: Vec<Transition>,
    pub parameters: Vec<AnimParam>,
    /// Start state (empty = the first state).
    pub default_state: String,
    /// Layers on top of the base machine (masks, override / additive).
    #[reflect(default)]
    pub layers: Vec<AnimLayer>,
    /// Root motion: path of the bone whose horizontal movement moves the
    /// object itself (while the game runs); empty = off.
    #[reflect(default)]
    pub root_motion: String,
}

impl Animator {
    /// A single looping clip.
    pub fn single(clip: AssetUuid) -> Self {
        Self {
            states: vec![AnimState {
                name: "Play".into(),
                motion: Motion::Clip(ClipRef::to(clip)),
                ..default()
            }],
            ..default()
        }
    }
    pub fn state_index(&self, name: &str) -> Option<usize> {
        self.states.iter().position(|s| s.name == name)
    }
    pub fn default_index(&self) -> Option<usize> {
        if self.states.is_empty() {
            return None;
        }
        Some(self.state_index(&self.default_state).unwrap_or(0))
    }
}

/// Parameter values of an animator.
#[derive(Default, Debug, Clone)]
pub struct Params {
    floats: HashMap<String, f32>,
    bools: HashMap<String, bool>,
    triggers: HashSet<String>,
}

impl Params {
    pub fn float(&self, name: &str) -> f32 {
        self.floats.get(name).copied().unwrap_or(0.0)
    }
    pub fn bool(&self, name: &str) -> bool {
        self.bools.get(name).copied().unwrap_or(false)
    }
    pub fn is_triggered(&self, name: &str) -> bool {
        self.triggers.contains(name)
    }
}

type StateNodes = Vec<Vec<Option<(AnimationNodeIndex, AssetId<AnimationClip>)>>>;

/// Runtime state of one state machine (the base, or a layer).
#[derive(Default, Debug, Clone)]
struct MachineRun {
    current: Option<usize>,
    state_time: f32,
    fade: Option<Fade>,
    started: bool,
    /// Graph node per resolved clip (per state, per motion point).
    state_nodes: StateNodes,
}

/// A state machine definition (borrowed from an animator or a layer).
struct Machine<'a> {
    states: &'a [AnimState],
    transitions: &'a [Transition],
    default_state: &'a str,
}

impl Machine<'_> {
    fn state_index(&self, name: &str) -> Option<usize> {
        self.states.iter().position(|s| s.name == name)
    }
    fn default_index(&self) -> Option<usize> {
        if self.states.is_empty() {
            return None;
        }
        Some(self.state_index(self.default_state).unwrap_or(0))
    }
}

/// Live state of an [`Animator`] (not saved). Also the scripting API.
#[derive(Component, Default, Debug)]
pub struct AnimatorState {
    /// Current base state (mirrors the base machine).
    pub current: Option<usize>,
    /// Seconds in the current base state.
    pub state_time: f32,
    base: MachineRun,
    layers: Vec<MachineRun>,
    params: Params,
    // Binding
    player: Option<Entity>,
    all_nodes: Vec<AnimationNodeIndex>,
    bound: bool,
    /// The graph was rebuilt: restart the current state's clips at its time.
    resync: bool,
    /// Why the animator can't play (missing clips…).
    pub problems: Vec<String>,
}

#[derive(Debug, Clone, Copy)]
struct Fade {
    from: usize,
    from_time: f32,
    elapsed: f32,
    duration: f32,
}

impl AnimatorState {
    pub fn set_float(&mut self, name: &str, v: f32) {
        self.params.floats.insert(name.to_string(), v);
    }
    pub fn set_bool(&mut self, name: &str, v: bool) {
        self.params.bools.insert(name.to_string(), v);
    }
    pub fn trigger(&mut self, name: &str) {
        self.params.triggers.insert(name.to_string());
    }
    pub fn float(&self, name: &str) -> f32 {
        self.params.float(name)
    }
    pub fn bool(&self, name: &str) -> bool {
        self.params.bool(name)
    }
    pub fn is_triggered(&self, name: &str) -> bool {
        self.params.is_triggered(name)
    }
    /// Name of the current state.
    pub fn current_name<'a>(&self, animator: &'a Animator) -> Option<&'a str> {
        self.current
            .and_then(|i| animator.states.get(i))
            .map(|s| s.name.as_str())
    }
    /// Current state of layer `i` (by name).
    pub fn layer_state<'a>(&self, animator: &'a Animator, i: usize) -> Option<&'a str> {
        let run = self.layers.get(i)?;
        animator
            .layers
            .get(i)?
            .states
            .get(run.current?)
            .map(|s| s.name.as_str())
    }
    /// 0..1 progress of the cross-fade into the current state (1 = done).
    pub fn fade_progress(&self) -> f32 {
        self.base
            .fade
            .map(|f| (f.elapsed / f.duration.max(1e-4)).min(1.0))
            .unwrap_or(1.0)
    }
    pub fn player(&self) -> Option<Entity> {
        self.player
    }
    fn reset_params(&mut self, animator: &Animator) {
        let keep_f = std::mem::take(&mut self.params.floats);
        let keep_b = std::mem::take(&mut self.params.bools);
        for p in &animator.parameters {
            match p.default {
                ParamValue::Float(v) => {
                    self.params
                        .floats
                        .insert(p.name.clone(), keep_f.get(&p.name).copied().unwrap_or(v));
                }
                ParamValue::Bool(v) => {
                    self.params
                        .bools
                        .insert(p.name.clone(), keep_b.get(&p.name).copied().unwrap_or(v));
                }
                ParamValue::Trigger => {}
            }
        }
    }
}

/// Resolve a clip reference to a playable Bevy clip handle.
fn resolve_clip(
    r: &ClipRef,
    manifest: &AssetManifest,
    server: &AssetServer,
    library: &mut ClipLibrary,
) -> Result<Option<Handle<AnimationClip>>, String> {
    let Some(id) = r.clip else {
        return Err("a state has no clip".into());
    };
    let Some(path) = manifest.path(id) else {
        return Err(format!("unknown clip asset {}", id.short()));
    };
    if path.ends_with(CLIP_EXTENSION) {
        let source = library
            .sources
            .entry(path.to_string())
            .or_insert_with(|| server.load::<ClipDesc>(path.to_string()))
            .clone();
        if server.load_state(&source).is_failed() {
            return Err(format!("{path} failed to load"));
        }
        Ok(library.compiled(source.id()))
    } else {
        Ok(Some(server.load::<AnimationClip>(format!(
            "{path}#Animation{}",
            r.index
        ))))
    }
}

/// Name path of `e` below `root` (`""` for the root).
pub fn path_below(
    names: &Query<&Name>,
    parents: &Query<&ChildOf>,
    root: Entity,
    e: Entity,
) -> Option<String> {
    let mut parts = Vec::new();
    let mut cur = e;
    while cur != root {
        parts.push(names.get(cur).ok()?.as_str().to_string());
        cur = parents.get(cur).ok()?.parent();
    }
    parts.reverse();
    Some(parts.join("/"))
}

/// Mark animators for (re)binding when they change, their clips load, or
/// their own subtree changes (names, parenting, a model's player appearing).
#[allow(clippy::type_complexity)]
fn invalidate_animators(
    mut states: Query<&mut AnimatorState>,
    changed: Query<Entity, (With<Animator>, Changed<Animator>)>,
    hierarchy_changed: Query<Entity, Or<(Changed<Name>, Changed<ChildOf>, Added<AnimationPlayer>)>>,
    parents: Query<&ChildOf>,
    animators: Query<(), With<Animator>>,
    mut clip_events: MessageReader<AssetEvent<AnimationClip>>,
    library: Res<ClipLibrary>,
) {
    let mut dirty: HashSet<Entity> = changed.iter().collect();
    for e in &hierarchy_changed {
        // The animators above (or at) a changed entity.
        let mut cur = Some(e);
        while let Some(x) = cur {
            if animators.contains(x) {
                dirty.insert(x);
            }
            cur = parents.get(x).ok().map(|p| p.parent());
        }
    }
    let any_clip = clip_events.read().count() > 0 || library.is_changed();
    for e in dirty {
        if let Ok(mut st) = states.get_mut(e) {
            st.bound = false;
        }
    }
    if any_clip {
        for mut st in &mut states {
            if !st.bound || !st.problems.is_empty() {
                st.bound = false;
            }
        }
    }
}

/// A copy of `clip` with its curve targets renamed by `map` (`None` when
/// nothing needs renaming).
pub fn retarget_clip(
    clip: &AnimationClip,
    map: &HashMap<AnimationTargetId, AnimationTargetId>,
) -> Option<AnimationClip> {
    if !clip
        .curves()
        .keys()
        .any(|k| map.get(k).is_some_and(|v| v != k))
    {
        return None;
    }
    let mut out = clip.clone();
    let old: Vec<AnimationTargetId> = out.curves().keys().copied().collect();
    for id in old {
        if let Some(new) = map.get(&id).filter(|n| **n != id) {
            if let Some(curves) = out.curves_mut().remove(&id) {
                out.curves_mut().entry(*new).or_default().extend(curves);
            }
        }
    }
    Some(out)
}

/// Mask groups for the layers: one group per distinct combination of layer
/// memberships (so overlapping masks work), plus group 63 for objects in no
/// mask. Returns (group per target, graph mask per layer: the groups its
/// nodes must not affect).
pub fn layer_masks(
    layers: &[AnimLayer],
    targets: &[(String, AnimationTargetId)],
) -> Result<(Vec<(AnimationTargetId, u32)>, Vec<u64>), String> {
    const OUTSIDE: u32 = 63;
    if layers.iter().all(|l| l.mask.is_empty()) {
        return Ok((Vec::new(), vec![0; layers.len()]));
    }
    let mut combos: Vec<u64> = Vec::new();
    let mut groups = Vec::new();
    for (path, id) in targets {
        let bits: u64 = layers
            .iter()
            .enumerate()
            .filter(|(_, l)| l.includes(path))
            .fold(0, |b, (i, _)| b | (1 << i));
        let g = if bits == 0 {
            OUTSIDE
        } else {
            match combos.iter().position(|c| *c == bits) {
                Some(i) => i as u32,
                None => {
                    if combos.len() >= OUTSIDE as usize {
                        return Err(
                            "too many overlapping layer masks (63 combinations at most)".into()
                        );
                    }
                    combos.push(bits);
                    combos.len() as u32 - 1
                }
            }
        };
        groups.push((*id, g));
    }
    let masks = (0..layers.len())
        .map(|i| {
            let mut m: u64 = 1 << OUTSIDE;
            for (g, c) in combos.iter().enumerate() {
                if c & (1 << i) == 0 {
                    m |= 1 << g;
                }
            }
            if layers[i].mask.is_empty() { 0 } else { m }
        })
        .collect();
    Ok((groups, masks))
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn bind_animators(
    mut commands: Commands,
    mut animators: Query<(
        Entity,
        &Animator,
        Option<&mut AnimatorState>,
        Has<crate::ModelInstance>,
    )>,
    manifest: Res<AssetManifest>,
    server: Res<AssetServer>,
    mut library: ResMut<ClipLibrary>,
    mut graphs: ResMut<Assets<AnimationGraph>>,
    mut clip_assets: ResMut<Assets<AnimationClip>>,
    children: Query<&Children>,
    players: Query<(), With<AnimationPlayer>>,
    names: Query<&Name>,
    nested: Query<(), With<Animator>>,
    existing_targets: Query<&AnimationTargetId>,
) {
    for (e, animator, state, is_model) in &mut animators {
        let Some(mut st) = state else {
            let mut st = AnimatorState::default();
            st.reset_params(animator);
            commands.entity(e).insert(st);
            continue;
        };
        if st.bound {
            continue;
        }
        st.reset_params(animator);
        st.problems.clear();
        // Player: a model's own (glTF) player, otherwise one on the object.
        let player = if is_model {
            children.iter_descendants(e).find(|d| players.contains(*d))
        } else {
            Some(e)
        };
        let Some(player) = player else {
            st.problems.push("waiting for the model to spawn".into());
            continue;
        };
        // The hierarchy below the animator (named objects, stopping at nested animators).
        let mut objects: Vec<(Entity, String)> = Vec::new();
        let mut stack = vec![(e, String::new())];
        while let Some((x, path)) = stack.pop() {
            objects.push((x, path.clone()));
            for c in children
                .get(x)
                .map(|c| c.iter().collect::<Vec<_>>())
                .unwrap_or_default()
            {
                if nested.contains(c) {
                    continue;
                }
                if let Ok(n) = names.get(c) {
                    let p = if path.is_empty() {
                        n.as_str().to_string()
                    } else {
                        format!("{path}/{}", n.as_str())
                    };
                    stack.push((c, p));
                }
            }
        }
        // Targets. Models keep their glTF target ids (bones); authored clips,
        // which address objects by path below the animator, are retargeted.
        let mut retarget: HashMap<AnimationTargetId, AnimationTargetId> = HashMap::default();
        let mut targets: Vec<(String, AnimationTargetId)> = Vec::new();
        for (x, path) in &objects {
            let ours = target_id(path);
            match existing_targets.get(*x).ok().filter(|_| is_model) {
                Some(gltf) => {
                    retarget.insert(ours, *gltf);
                    targets.push((path.clone(), *gltf));
                }
                None => {
                    commands.entity(*x).insert((ours, AnimatedBy(player)));
                    targets.push((path.clone(), ours));
                }
            }
        }
        let (groups, layer_masks) = match layer_masks(&animator.layers, &targets) {
            Ok(m) => m,
            Err(err) => {
                st.problems.push(err);
                continue;
            }
        };
        let mut graph = AnimationGraph::new();
        for (id, g) in &groups {
            graph.add_target_to_mask_group(*id, *g);
        }
        // Additive layers need an Add node whose first child is the rest.
        let has_additive = animator
            .layers
            .iter()
            .any(|l| l.blend == LayerBlend::Additive);
        let (base_parent, add_parent) = if has_additive {
            let add = graph.add_additive_blend(1.0, graph.root);
            (graph.add_blend(1.0, add), Some(add))
        } else {
            (graph.root, None)
        };
        let mut by_clip: HashMap<(usize, AssetId<AnimationClip>), AnimationNodeIndex> =
            HashMap::default();
        let mut retargeted: HashMap<AssetId<AnimationClip>, Handle<AnimationClip>> =
            HashMap::default();
        let mut pending = false;
        let mut machines: Vec<StateNodes> = Vec::new();
        // Machine 0 = base, 1.. = layers.
        let defs: Vec<(&[AnimState], u64, NodeIndexParent)> =
            std::iter::once((animator.states.as_slice(), 0u64, NodeIndexParent::Base))
                .chain(animator.layers.iter().enumerate().map(|(i, l)| {
                    (
                        l.states.as_slice(),
                        layer_masks[i],
                        if l.blend == LayerBlend::Additive {
                            NodeIndexParent::Add
                        } else {
                            NodeIndexParent::Base
                        },
                    )
                }))
                .collect();
        for (mi, (states, mask, parent_kind)) in defs.into_iter().enumerate() {
            let parent = match parent_kind {
                NodeIndexParent::Add => add_parent.unwrap_or(graph.root),
                NodeIndexParent::Base => base_parent,
            };
            let mut state_nodes = Vec::new();
            for s in states {
                let mut nodes = Vec::new();
                for r in s.motion.clips() {
                    match resolve_clip(r, &manifest, &server, &mut library) {
                        Ok(Some(mut h)) => {
                            if is_model && !retarget.is_empty() {
                                if let Some(done) = retargeted.get(&h.id()) {
                                    h = done.clone();
                                } else if let Some(clip) = clip_assets.get(&h) {
                                    if let Some(copy) = retarget_clip(clip, &retarget) {
                                        let new = clip_assets.add(copy);
                                        retargeted.insert(h.id(), new.clone());
                                        h = new;
                                    }
                                } else {
                                    pending = true;
                                }
                            }
                            let id = h.id();
                            let node = *by_clip
                                .entry((mi, id))
                                .or_insert_with(|| graph.add_clip_with_mask(h, mask, 1.0, parent));
                            nodes.push(Some((node, id)));
                        }
                        Ok(None) => {
                            pending = true;
                            nodes.push(None);
                        }
                        Err(err) => {
                            st.problems.push(format!("{}: {err}", s.name));
                            nodes.push(None);
                        }
                    }
                }
                state_nodes.push(nodes);
            }
            machines.push(state_nodes);
        }
        if pending {
            st.problems.push("waiting for clips to load".into());
            continue;
        }
        st.all_nodes = by_clip.values().copied().collect();
        let mut machines = machines.into_iter();
        st.base.state_nodes = machines.next().unwrap_or_default();
        st.layers
            .resize_with(animator.layers.len(), MachineRun::default);
        for (run, nodes) in st.layers.iter_mut().zip(machines) {
            run.state_nodes = nodes;
            if run.current.is_some_and(|c| c >= run.state_nodes.len()) {
                run.started = false;
            }
            run.fade = None;
        }
        st.player = Some(player);
        let graph = graphs.add(graph);
        commands.entity(player).insert(AnimationGraphHandle(graph));
        if player == e && !players.contains(e) {
            commands.entity(e).insert(AnimationPlayer::default());
        }
        // Keep playing the current state on the new graph (resynced next frame).
        if st.base.current.is_some_and(|c| c >= animator.states.len()) {
            st.base.started = false;
        }
        st.base.fade = None;
        st.resync = true;
        st.bound = true;
    }
}

#[derive(Clone, Copy)]
enum NodeIndexParent {
    Base,
    Add,
}

fn condition_holds(c: &Condition, st: &Params) -> bool {
    match c.test {
        Test::Greater(v) => st.float(&c.parameter) > v,
        Test::Less(v) => st.float(&c.parameter) < v,
        Test::IsTrue => st.bool(&c.parameter),
        Test::IsFalse => !st.bool(&c.parameter),
        Test::Triggered => st.is_triggered(&c.parameter),
    }
}

/// Weights of a state's clips (motion-local, summing to 1).
fn motion_weights(motion: &Motion, st: &Params) -> Vec<f32> {
    match motion {
        Motion::Clip(_) => vec![1.0],
        Motion::Blend1D { parameter, points } => {
            let v = st.float(parameter);
            let mut w = vec![0.0; points.len()];
            if points.is_empty() {
                return w;
            }
            let mut order: Vec<usize> = (0..points.len()).collect();
            order.sort_by(|a, b| points[*a].at.total_cmp(&points[*b].at));
            if v <= points[order[0]].at {
                w[order[0]] = 1.0;
            } else if v >= points[*order.last().unwrap()].at {
                w[*order.last().unwrap()] = 1.0;
            } else {
                for pair in order.windows(2) {
                    let (a, b) = (pair[0], pair[1]);
                    if v >= points[a].at && v <= points[b].at {
                        let span = (points[b].at - points[a].at).max(1e-6);
                        let s = (v - points[a].at) / span;
                        w[a] = 1.0 - s;
                        w[b] = s;
                        break;
                    }
                }
            }
            w
        }
        Motion::Blend2D {
            x_parameter,
            y_parameter,
            points,
        } => blend2d_weights(
            Vec2::new(st.float(x_parameter), st.float(y_parameter)),
            &points.iter().map(|p| p.at).collect::<Vec<_>>(),
        ),
    }
}

/// Weights of 2D blend points for parameter value `v`: inverse squared
/// distance, normalized; a point exactly at `v` gets everything.
pub fn blend2d_weights(v: Vec2, points: &[Vec2]) -> Vec<f32> {
    let mut w = vec![0.0; points.len()];
    if points.is_empty() {
        return w;
    }
    if let Some(i) = points.iter().position(|p| p.distance_squared(v) < 1e-8) {
        w[i] = 1.0;
        return w;
    }
    for (i, p) in points.iter().enumerate() {
        w[i] = 1.0 / p.distance_squared(v);
    }
    let sum: f32 = w.iter().sum();
    w.iter_mut().for_each(|x| *x /= sum);
    w
}

/// Advance one state machine (transitions, cross-fades); returns the state
/// entered this frame, if any.
fn step_machine(
    m: &Machine,
    run: &mut MachineRun,
    params: &mut Params,
    dt: f32,
    clips: &Assets<AnimationClip>,
) -> Option<usize> {
    let mut entered = None;
    if !run.started {
        run.started = true;
        run.current = m.default_index();
        run.state_time = 0.0;
        run.fade = None;
        entered = run.current;
    } else {
        run.state_time += dt;
    }
    let cur = run.current.filter(|c| *c < m.states.len())?;
    if entered.is_none() {
        let cur_state = &m.states[cur];
        let duration = run
            .state_nodes
            .get(cur)
            .and_then(|n| n.iter().flatten().next())
            .and_then(|(_, id)| clips.get(*id))
            .map(|c| c.duration())
            .unwrap_or(0.0);
        let normalized = if duration > 0.0 {
            run.state_time * cur_state.speed.abs() / duration
        } else {
            f32::INFINITY
        };
        let chosen = m.transitions.iter().find(|t| {
            let from_ok =
                t.from == cur_state.name || (t.from == ANY_STATE && t.to != cur_state.name);
            from_ok
                && m.state_index(&t.to).is_some()
                && t.exit_time.is_none_or(|e| normalized >= e)
                && t.conditions.iter().all(|c| condition_holds(c, params))
        });
        if let Some(t) = chosen.cloned() {
            for c in &t.conditions {
                if c.test == Test::Triggered {
                    params.triggers.remove(&c.parameter);
                }
            }
            let to = m.state_index(&t.to).unwrap();
            run.fade = (t.duration > 0.0).then_some(Fade {
                from: cur,
                from_time: run.state_time,
                elapsed: 0.0,
                duration: t.duration,
            });
            run.current = Some(to);
            run.state_time = 0.0;
            entered = Some(to);
        }
    }
    if let Some(f) = run.fade.as_mut() {
        f.elapsed += if entered.is_some() { 0.0 } else { dt };
        f.from_time += dt;
        if f.elapsed >= f.duration {
            run.fade = None;
        }
    }
    entered
}

/// Per graph node: (weight, speed, looping, state time).
type NodeWeights = HashMap<AnimationNodeIndex, (f32, f32, bool, f32)>;

/// Add a machine's node weights (scaled by `scale`).
fn machine_weights(
    m: &Machine,
    run: &MachineRun,
    params: &Params,
    scale: f32,
    out: &mut NodeWeights,
) {
    let Some(cur) = run.current.filter(|c| *c < m.states.len()) else {
        return;
    };
    let w_cur = run
        .fade
        .map(|f| (f.elapsed / f.duration.max(1e-4)).min(1.0))
        .unwrap_or(1.0);
    let mut add = |si: usize, sw: f32, t: f32| {
        let s = &m.states[si];
        let mw = motion_weights(&s.motion, params);
        if let Some(nodes) = run.state_nodes.get(si) {
            for (k, node) in nodes.iter().enumerate() {
                if let Some((n, _)) = node {
                    let e = out.entry(*n).or_insert((0.0, s.speed, s.looping, t));
                    e.0 += scale * sw * mw.get(k).copied().unwrap_or(0.0);
                }
            }
        }
    };
    add(cur, w_cur, run.state_time);
    if let Some(f) = run.fade {
        if f.from < m.states.len() {
            add(f.from, 1.0 - w_cur, f.from_time);
        }
    }
}

/// Graph weight of a layer's nodes: override layers lerp against the base
/// (whose weights sum to 1), so weight w needs w/(1-w); additive layers add.
pub fn layer_scale(blend: LayerBlend, weight: f32) -> f32 {
    let w = weight.clamp(0.0, 1.0);
    match blend {
        LayerBlend::Override => {
            if w <= 0.0 {
                0.0
            } else {
                (w / (1.0 - w).max(1e-3)).min(1000.0)
            }
        }
        LayerBlend::Additive => w,
    }
}

/// The state machines: transitions, cross-fades, blend weights, layers → player.
fn run_animators(
    time: Res<Time>,
    mut animators: Query<(&Animator, &mut AnimatorState)>,
    mut players: Query<&mut AnimationPlayer>,
    clips: Res<Assets<AnimationClip>>,
) {
    let dt = time.delta_secs();
    for (animator, mut st) in &mut animators {
        if !st.bound {
            continue;
        }
        let Some(player_e) = st.player else { continue };
        let Ok(mut player) = players.get_mut(player_e) else {
            continue;
        };
        let st = &mut *st;
        let resync = std::mem::take(&mut st.resync);
        if resync || !st.base.started {
            player.stop_all();
        }
        let mut restart: HashSet<AnimationNodeIndex> = HashSet::default();
        let mut weights: NodeWeights = HashMap::default();
        let base = Machine {
            states: &animator.states,
            transitions: &animator.transitions,
            default_state: &animator.default_state,
        };
        if let Some(en) = step_machine(&base, &mut st.base, &mut st.params, dt, &clips) {
            restart.extend(
                st.base
                    .state_nodes
                    .get(en)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|(n, _)| *n),
            );
        }
        st.current = st.base.current;
        st.state_time = st.base.state_time;
        machine_weights(&base, &st.base, &st.params, 1.0, &mut weights);
        st.layers
            .resize_with(animator.layers.len(), MachineRun::default);
        for (layer, run) in animator.layers.iter().zip(st.layers.iter_mut()) {
            let m = Machine {
                states: &layer.states,
                transitions: &layer.transitions,
                default_state: &layer.default_state,
            };
            if let Some(en) = step_machine(&m, run, &mut st.params, dt, &clips) {
                restart.extend(
                    run.state_nodes
                        .get(en)
                        .into_iter()
                        .flatten()
                        .flatten()
                        .map(|(n, _)| *n),
                );
            }
            let w = if layer.weight_parameter.is_empty() {
                layer.weight
            } else {
                st.params.float(&layer.weight_parameter)
            };
            machine_weights(
                &m,
                run,
                &st.params,
                layer_scale(layer.blend, w),
                &mut weights,
            );
        }
        for node in st.all_nodes.clone() {
            match weights.get(&node) {
                Some((w, speed, looping, state_time)) if *w > 0.0 => {
                    let fresh = !player.is_playing_animation(node);
                    let active = player.play(node);
                    if restart.contains(&node) || (fresh && !resync) {
                        active.replay();
                    } else if fresh {
                        // Rebound mid-state: continue where the state was.
                        active.replay();
                        active.seek_to(state_time * speed.abs());
                    }
                    active
                        .set_weight(*w)
                        .set_speed(*speed)
                        .set_repeat(if *looping {
                            RepeatAnimation::Forever
                        } else {
                            RepeatAnimation::Never
                        });
                }
                _ => {
                    if player.is_playing_animation(node) {
                        player.stop(node);
                    }
                }
            }
        }
    }
}

// ------------------------------------------------------------ root motion

/// Root-motion bookkeeping (runtime only).
#[derive(Component, Debug, Clone)]
pub struct RootMotionState {
    pub bone: Entity,
    /// The bone's horizontal rest position (kept while its motion moves the object).
    pub rest: Vec2,
    last: Option<Vec2>,
    /// Average per-frame movement, to tell loop wraps from steps.
    typical: Vec2,
}

/// Horizontal (XZ) movement of the root bone this frame, given its previous
/// and current animated positions. A jump far beyond the typical step is a
/// loop wrapping back to the start: the average step is used instead.
pub fn root_motion_step(prev: Vec2, now: Vec2, typical: Vec2) -> (Vec2, bool) {
    let d = now - prev;
    if typical.length() > 1e-5 && d.length() > typical.length() * 8.0 + 0.05 {
        (typical, true)
    } else {
        (d, false)
    }
}

/// Move objects by their root bone's horizontal animation (while the game
/// runs), keeping the bone in place horizontally.
#[allow(clippy::type_complexity)]
fn apply_root_motion(
    mut commands: Commands,
    running: Option<Res<crate::audio::GameRunning>>,
    animators: Query<(Entity, &Animator, Option<&RootMotionState>)>,
    mut transforms: Query<&mut Transform>,
    children: Query<&Children>,
    names: Query<&Name>,
) {
    let running = running.is_some_and(|r| r.0);
    for (e, animator, rm) in &animators {
        if animator.root_motion.is_empty() {
            if rm.is_some() {
                commands.entity(e).remove::<RootMotionState>();
            }
            continue;
        }
        // Find the bone by path below the animator.
        let bone = rm
            .map(|r| r.bone)
            .filter(|b| transforms.contains(*b))
            .or_else(|| {
                let mut cur = e;
                for part in animator.root_motion.split('/').filter(|p| !p.is_empty()) {
                    cur = children
                        .get(cur)
                        .ok()?
                        .iter()
                        .find(|c| names.get(*c).is_ok_and(|n| n.as_str() == part))?;
                }
                Some(cur)
            });
        let Some(bone) = bone.filter(|b| *b != e) else {
            continue;
        };
        let Ok(bt) = transforms.get(bone) else {
            continue;
        };
        let now = bt.translation.xz();
        let mut st = rm
            .cloned()
            .filter(|r| r.bone == bone)
            .unwrap_or(RootMotionState {
                bone,
                rest: now,
                last: None,
                typical: Vec2::ZERO,
            });
        if !running {
            st.last = None;
            commands.entity(e).insert(st);
            continue;
        }
        if let Some(prev) = st.last {
            let (step, wrapped) = root_motion_step(prev, now, st.typical);
            if !wrapped {
                st.typical = if st.typical == Vec2::ZERO {
                    step
                } else {
                    st.typical * 0.9 + step * 0.1
                };
            }
            if let Ok(mut root) = transforms.get_mut(e) {
                let world_step = root.rotation * (Vec3::new(step.x, 0.0, step.y) * root.scale);
                root.translation += world_step;
            }
        }
        st.last = Some(now);
        if let Ok(mut b) = transforms.get_mut(bone) {
            b.translation.x = st.rest.x;
            b.translation.z = st.rest.y;
        }
        commands.entity(e).insert(st);
    }
}

/// Clip events reach scripts as messages too.
fn forward_markers(ev: On<AnimationMarker>, mut out: MessageWriter<AnimationEventFired>) {
    out.write(AnimationEventFired {
        entity: ev.trigger().target,
        name: ev.event().name.clone(),
    });
}

// ============================================================ shared controllers

pub const CONTROLLER_EXTENSION: &str = "controller.ron";

/// A shared Animator Controller: the state machine of an [`Animator`].
#[derive(Asset, TypePath, Clone, Debug, PartialEq)]
pub struct AnimatorControllerAsset(pub Animator);

impl Animator {
    /// Same state machine (ignoring which controller asset it came from).
    pub fn same_machine(&self, other: &Animator) -> bool {
        self.states == other.states
            && self.transitions == other.transitions
            && self.parameters == other.parameters
            && self.default_state == other.default_state
            && self.layers == other.layers
    }
    /// Take the state machine of `other`, keeping this animator's controller reference.
    pub fn copy_machine(&mut self, other: &Animator) {
        self.states = other.states.clone();
        self.transitions = other.transitions.clone();
        self.parameters = other.parameters.clone();
        self.default_state = other.default_state.clone();
        self.layers = other.layers.clone();
    }
}

/// Write a controller (the animator's state machine) as RON, via reflection.
pub fn controller_to_ron(
    animator: &Animator,
    registry: &bevy::reflect::TypeRegistry,
) -> Result<String, String> {
    let mut machine = animator.clone();
    machine.controller = None;
    let ser = bevy::reflect::serde::TypedReflectSerializer::new(&machine, registry);
    ron::ser::to_string_pretty(&ser, ron::ser::PrettyConfig::default()).map_err(|e| e.to_string())
}

/// Read a controller written by [`controller_to_ron`].
pub fn controller_from_ron(
    text: &str,
    registry: &bevy::reflect::TypeRegistry,
) -> Result<Animator, String> {
    use serde::de::DeserializeSeed;
    let reg = registry
        .get(TypeId::of::<Animator>())
        .ok_or("Animator isn't registered")?;
    let mut de = ron::Deserializer::from_str(text).map_err(|e| e.to_string())?;
    let value = bevy::reflect::serde::TypedReflectDeserializer::new(reg, registry)
        .deserialize(&mut de)
        .map_err(|e| e.to_string())?;
    Animator::from_reflect(value.as_partial_reflect()).ok_or_else(|| "not an Animator".to_string())
}

#[derive(TypePath)]
struct ControllerLoader(bevy::ecs::reflect::AppTypeRegistry);

impl FromWorld for ControllerLoader {
    fn from_world(world: &mut World) -> Self {
        ControllerLoader(
            world
                .resource::<bevy::ecs::reflect::AppTypeRegistry>()
                .clone(),
        )
    }
}

impl AssetLoader for ControllerLoader {
    type Asset = AnimatorControllerAsset;
    type Settings = ();
    type Error = std::io::Error;
    async fn load(
        &self,
        reader: &mut dyn Reader,
        _: &(),
        _: &mut LoadContext<'_>,
    ) -> Result<AnimatorControllerAsset, std::io::Error> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        let text = std::str::from_utf8(&bytes)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        let registry = self.0.read();
        controller_from_ron(text, &registry)
            .map(AnimatorControllerAsset)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
    }
    fn extensions(&self) -> &[&str] {
        &[CONTROLLER_EXTENSION]
    }
}

/// The loaded controller an animator uses.
#[derive(Component, Clone, Debug)]
pub struct ControllerSource(pub Handle<AnimatorControllerAsset>);

/// Load referenced controllers and copy their state machine into the
/// animators that use them (on load and whenever the asset changes).
fn sync_controllers(
    mut commands: Commands,
    manifest: Res<AssetManifest>,
    server: Res<AssetServer>,
    assets: Res<Assets<AnimatorControllerAsset>>,
    mut animators: Query<(Entity, Ref<Animator>, Option<&ControllerSource>)>,
    mut events: MessageReader<AssetEvent<AnimatorControllerAsset>>,
) {
    let changed: HashSet<AssetId<AnimatorControllerAsset>> = events
        .read()
        .filter_map(|e| match e {
            AssetEvent::LoadedWithDependencies { id }
            | AssetEvent::Modified { id }
            | AssetEvent::Added { id } => Some(*id),
            _ => None,
        })
        .collect();
    for (e, a, source) in &mut animators {
        if a.is_changed() || manifest.is_changed() {
            match a
                .controller
                .and_then(|id| manifest.path(id).map(|p| p.to_string()))
            {
                Some(path) => {
                    let h: Handle<AnimatorControllerAsset> = server.load(path);
                    if source.is_none_or(|s| s.0 != h) {
                        commands.entity(e).insert(ControllerSource(h));
                    }
                }
                None if source.is_some() => {
                    commands.entity(e).remove::<ControllerSource>();
                }
                None => {}
            }
        }
        let Some(source) = source else { continue };
        if !changed.contains(&source.0.id()) && !a.is_added() {
            continue;
        }
        if let Some(asset) = assets.get(&source.0) {
            if !a.same_machine(&asset.0) {
                let mut next: Animator = (*a).clone();
                next.copy_machine(&asset.0);
                commands.entity(e).insert(next);
            }
        }
    }
}

pub(crate) fn plugin(app: &mut App) {
    if !app.is_plugin_added::<bevy::animation::AnimationPlugin>() {
        app.add_plugins(bevy::animation::AnimationPlugin);
    }
    app.init_asset::<ClipDesc>()
        .register_asset_loader(ClipLoader)
        .init_asset::<AnimatorControllerAsset>()
        .init_asset_loader::<ControllerLoader>()
        .add_systems(PreUpdate, sync_controllers)
        .init_resource::<ClipLibrary>()
        .add_message::<AnimationEventFired>()
        .add_observer(forward_markers)
        .register_type::<Interpolation>()
        .register_type::<KeyValue>()
        .register_type::<Keyframe>()
        .register_type::<Track>()
        .register_type::<ClipEvent>()
        .register_type::<ClipDesc>()
        .register_type::<ClipRef>()
        .register_type::<BlendPoint>()
        .register_type::<BlendPoint2D>()
        .register_type::<Motion>()
        .register_type::<AnimState>()
        .register_type::<ParamValue>()
        .register_type::<AnimParam>()
        .register_type::<Test>()
        .register_type::<Condition>()
        .register_type::<Transition>()
        .register_type::<Animator>()
        .register_type::<AnimLayer>()
        .register_type::<LayerBlend>()
        .add_systems(
            PostUpdate,
            apply_root_motion
                .after(bevy::app::AnimationSystems)
                .before(bevy::transform::TransformSystems::Propagate),
        )
        .register_type::<AnimationMarker>()
        .add_systems(PreUpdate, compile_changed_clips)
        .add_systems(
            Update,
            (invalidate_animators, bind_animators)
                .chain()
                .before(crate::GameplaySet),
        )
        .add_systems(
            Update,
            run_animators
                .after(crate::GameplaySet)
                .run_if(crate::gameplay_should_run),
        );
}
