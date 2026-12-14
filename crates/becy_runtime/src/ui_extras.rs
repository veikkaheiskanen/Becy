//! UI: data binding, keyboard/gamepad navigation and rich-text markup.
//!
//! * [`UiBinding`]: show a reflected field of any object in a widget, e.g. a
//!   progress bar ↔ `Health.current / Health.maximum`, a text ↔ `Score.value`
//!   ("Score: {}"), a slider ↔ `AudioSettings.volume` (two-way). Runs in the
//!   editor too, so bound widgets preview real values.
//! * Navigation: arrow keys / D-pad move the focus between buttons, sliders
//!   and text fields (nearest in that direction), Tab cycles; Enter / Space
//!   / pad South activates; Left/Right adjust a focused slider. The focused
//!   widget shows its hover look.
//! * Rich text: `UiText::rich` enables `[color=#ff8800]…[/color]` and
//!   `[size=32]…[/size]` markup (nestable), rendered as Bevy text spans.

use crate::inspect::{ComponentCategory, InspectorRange};
use crate::ui::{UiButton, UiFocus, UiProgressBar, UiSlider, UiText, UiTextInput, UiWidgetState};
use crate::{EntityIndex, ObjectRef};
use bevy::prelude::*;
use bevy::reflect::GetPath;

// ============================================================ binding

/// Drive a widget from a field of another object (or this one).
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Clone, @ComponentCategory("UI"))]
pub struct UiBinding {
    /// Object to read (empty = this object).
    pub source: ObjectRef,
    /// Component type: short name ("Health") or full type path.
    pub component: String,
    /// Field path inside the component ("current", "stats.hp").
    pub field: String,
    /// Progress bars: field holding the maximum ("maximum"); empty = the value is already 0..1.
    pub max_field: String,
    /// Text: `{}` is replaced by the value ("HP {}").
    pub format: String,
    /// Decimals for numbers shown as text.
    #[reflect(@InspectorRange::new(0.0, 6.0))]
    pub decimals: u32,
    /// Sliders and text fields write the user's changes back to the source.
    pub two_way: bool,
}

impl Default for UiBinding {
    fn default() -> Self {
        Self {
            source: ObjectRef::default(),
            component: String::new(),
            field: String::new(),
            max_field: String::new(),
            format: "{}".into(),
            decimals: 0,
            two_way: false,
        }
    }
}

/// A bound value read from a field.
#[derive(Clone, Debug, PartialEq)]
pub enum BoundValue {
    Number(f64),
    Text(String),
    Bool(bool),
}

impl BoundValue {
    fn read(v: &dyn PartialReflect) -> Option<BoundValue> {
        macro_rules! num { ($($t:ty),*) => {$( if let Some(x) = v.try_downcast_ref::<$t>() { return Some(BoundValue::Number(*x as f64)); } )*} }
        num!(f32, f64, i8, i16, i32, i64, u8, u16, u32, u64, usize, isize);
        if let Some(s) = v.try_downcast_ref::<String>() {
            return Some(BoundValue::Text(s.clone()));
        }
        if let Some(b) = v.try_downcast_ref::<bool>() {
            return Some(BoundValue::Bool(*b));
        }
        None
    }
    pub fn as_f32(&self) -> Option<f32> {
        match self {
            BoundValue::Number(n) => Some(*n as f32),
            BoundValue::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
            BoundValue::Text(t) => t.trim().parse().ok(),
        }
    }
    pub fn display(&self, decimals: u32) -> String {
        match self {
            BoundValue::Number(n) => format!("{:.*}", decimals as usize, n),
            BoundValue::Text(t) => t.clone(),
            BoundValue::Bool(b) => b.to_string(),
        }
    }
}

/// Write a number into a reflected field of a matching numeric type.
fn write_number(field: &mut dyn PartialReflect, v: f64) -> bool {
    macro_rules! num { ($($t:ty),*) => {$( if let Some(x) = field.try_downcast_mut::<$t>() { *x = v as $t; return true; } )*} }
    num!(f32, f64, i8, i16, i32, i64, u8, u16, u32, u64, usize, isize);
    false
}

/// Find a component's registration by short name or full path.
fn component_registration<'a>(
    registry: &'a bevy::reflect::TypeRegistry,
    name: &str,
) -> Option<&'a bevy::reflect::TypeRegistration> {
    let name = name.trim();
    registry
        .get_with_type_path(name)
        .or_else(|| registry.get_with_short_type_path(name))
        .filter(|r| r.data::<ReflectComponent>().is_some())
}

/// Read `component.field` of `entity`.
pub fn read_bound(
    world: &World,
    entity: Entity,
    component: &str,
    field: &str,
) -> Result<BoundValue, String> {
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let reg = component_registration(&registry, component)
        .ok_or_else(|| format!("unknown component '{component}'"))?;
    let rc = reg.data::<ReflectComponent>().unwrap();
    let c = rc
        .reflect(world.entity(entity))
        .ok_or_else(|| format!("the object has no {component}"))?;
    let v = if field.is_empty() {
        c.as_partial_reflect()
    } else {
        c.reflect_path(field)
            .map_err(|e| format!("{component}.{field}: {e}"))?
    };
    BoundValue::read(v).ok_or_else(|| format!("{component}.{field} isn't a number, text or bool"))
}

fn write_bound(
    world: &mut World,
    entity: Entity,
    component: &str,
    field: &str,
    value: &BoundValue,
) -> Result<(), String> {
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let reg = component_registration(&registry, component)
        .ok_or_else(|| format!("unknown component '{component}'"))?;
    let rc = reg.data::<ReflectComponent>().unwrap();
    let mut entity_mut = world.entity_mut(entity);
    let mut c = rc
        .reflect_mut(&mut entity_mut)
        .ok_or_else(|| format!("the object has no {component}"))?;
    let f = c
        .reflect_path_mut(field)
        .map_err(|e| format!("{component}.{field}: {e}"))?;
    let ok = match value {
        BoundValue::Number(n) => write_number(f, *n),
        BoundValue::Text(t) => {
            f.try_downcast_mut::<String>()
                .map(|s| *s = t.clone())
                .is_some()
                || t.trim().parse::<f64>().is_ok_and(|n| write_number(f, n))
        }
        BoundValue::Bool(b) => f.try_downcast_mut::<bool>().map(|x| *x = *b).is_some(),
    };
    if ok {
        Ok(())
    } else {
        Err(format!("{component}.{field}: can't write {value:?}"))
    }
}

/// Last value seen by a two-way binding (to tell user edits from source changes).
#[derive(Component, Clone, Debug, PartialEq, Default)]
pub struct UiBindingState {
    pub last_widget: Option<BoundValue>,
    pub error: Option<String>,
}

/// Apply bindings: source → widget, and (two-way) widget → source.
pub fn apply_bindings(world: &mut World) {
    let bindings: Vec<(Entity, UiBinding, Option<UiBindingState>)> = world
        .query::<(Entity, &UiBinding, Option<&UiBindingState>)>()
        .iter(world)
        .filter(|(_, b, _)| !b.component.is_empty())
        .map(|(e, b, s)| (e, b.clone(), s.cloned()))
        .collect();
    for (e, b, state) in bindings {
        let source = match b.source.0 {
            None => Some(e),
            Some(id) => world.get_resource::<EntityIndex>().and_then(|i| i.get(id)),
        };
        let mut st = state.unwrap_or_default();
        let Some(source) = source.filter(|s| world.get_entity(*s).is_ok()) else {
            st.error = Some("the source object is missing".into());
            world.entity_mut(e).insert(st);
            continue;
        };
        // Two-way: the user moved the widget since we last set it → write back.
        if b.two_way {
            let widget = widget_value(world, e);
            if let (Some(w), Some(last)) = (&widget, &st.last_widget) {
                if w != last {
                    let r = write_bound(world, source, &b.component, &b.field, w);
                    st.error = r.err();
                    st.last_widget = widget;
                    world.entity_mut(e).insert(st);
                    continue;
                }
            }
        }
        match read_bound(world, source, &b.component, &b.field) {
            Ok(v) => {
                let max = if b.max_field.is_empty() {
                    None
                } else {
                    read_bound(world, source, &b.component, &b.max_field)
                        .ok()
                        .and_then(|m| m.as_f32())
                };
                set_widget(world, e, &b, &v, max);
                st.error = None;
                st.last_widget = widget_value(world, e);
            }
            Err(err) => st.error = Some(err),
        }
        if world.get::<UiBindingState>(e) != Some(&st) {
            world.entity_mut(e).insert(st);
        }
    }
}

fn widget_value(world: &World, e: Entity) -> Option<BoundValue> {
    if let Some(s) = world.get::<UiSlider>(e) {
        return Some(BoundValue::Number(s.value as f64));
    }
    if let Some(t) = world.get::<UiTextInput>(e) {
        return Some(BoundValue::Text(t.text.clone()));
    }
    None
}

fn set_widget(world: &mut World, e: Entity, b: &UiBinding, v: &BoundValue, max: Option<f32>) {
    if let Some(mut bar) = world.get_mut::<UiProgressBar>(e) {
        let x = v.as_f32().unwrap_or(0.0);
        let f = match max {
            Some(m) if m.abs() > 1e-6 => x / m,
            _ => x,
        };
        if (bar.value - f).abs() > 1e-6 {
            bar.value = f;
        }
    } else if let Some(mut s) = world.get_mut::<UiSlider>(e) {
        if let Some(x) = v.as_f32() {
            if (s.value - x).abs() > 1e-6 {
                s.value = x;
            }
        }
    } else if let Some(mut t) = world.get_mut::<UiTextInput>(e) {
        let text = v.display(b.decimals);
        if t.text != text {
            t.text = text;
        }
    } else if let Some(mut t) = world.get_mut::<UiText>(e) {
        let text = if b.format.contains("{}") {
            b.format.replacen("{}", &v.display(b.decimals), 1)
        } else {
            format!("{}{}", b.format, v.display(b.decimals))
        };
        if t.text != text {
            t.text = text;
        }
    }
}

// ============================================================ navigation

/// The widget focused by keyboard / gamepad navigation.
#[derive(Resource, Default, Debug)]
pub struct UiNavFocus(pub Option<Entity>);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NavInput {
    Dir(Vec2),
    Next,
    Activate,
    Adjust(f32),
}

/// Nearest candidate from `from` in direction `dir` (screen space, y down):
/// within 60° of the direction, distance plus a sideways penalty.
pub fn nav_pick(from: Vec2, dir: Vec2, candidates: &[(Entity, Vec2)]) -> Option<Entity> {
    candidates
        .iter()
        .filter_map(|(e, p)| {
            let d = *p - from;
            let len = d.length();
            if len < 1.0 {
                return None;
            }
            let along = d.dot(dir) / len;
            (along > 0.5).then(|| (*e, len * (2.0 - along)))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(e, _)| e)
}

fn ui_navigation(world: &mut World) {
    if world
        .get_resource::<crate::input::GameInput>()
        .is_some_and(|g| !g.0)
    {
        return;
    }
    // Inputs this frame.
    let mut inputs: Vec<NavInput> = Vec::new();
    if let Some(keys) = world.get_resource::<ButtonInput<KeyCode>>() {
        let typing = world
            .get_resource::<UiFocus>()
            .is_some_and(|f| f.0.is_some());
        let pairs = [
            (KeyCode::ArrowUp, Vec2::NEG_Y),
            (KeyCode::ArrowDown, Vec2::Y),
            (KeyCode::ArrowLeft, Vec2::NEG_X),
            (KeyCode::ArrowRight, Vec2::X),
        ];
        if !typing {
            for (k, d) in pairs {
                if keys.just_pressed(k) {
                    inputs.push(NavInput::Dir(d));
                }
            }
            if keys.just_pressed(KeyCode::Enter) || keys.just_pressed(KeyCode::NumpadEnter) {
                inputs.push(NavInput::Activate);
            }
        }
        if keys.just_pressed(KeyCode::Tab) {
            inputs.push(NavInput::Next);
        }
    }
    let mut pads = world.query::<&bevy::input::gamepad::Gamepad>();
    for pad in pads.iter(world) {
        use bevy::input::gamepad::GamepadButton as B;
        for (b, d) in [
            (B::DPadUp, Vec2::NEG_Y),
            (B::DPadDown, Vec2::Y),
            (B::DPadLeft, Vec2::NEG_X),
            (B::DPadRight, Vec2::X),
        ] {
            if pad.just_pressed(b) {
                inputs.push(NavInput::Dir(d));
            }
        }
        if pad.just_pressed(B::South) {
            inputs.push(NavInput::Activate);
        }
    }
    if inputs.is_empty() {
        return;
    }
    // Candidates: visible interactive widgets.
    let mut q = world.query::<(
        Entity,
        &UiGlobalTransform,
        &ComputedNode,
        &InheritedVisibility,
        Option<&UiButton>,
        Has<UiSlider>,
        Has<UiTextInput>,
    )>();
    let candidates: Vec<(Entity, Vec2)> = q
        .iter(world)
        .filter(|(_, _, n, v, b, slider, input)| {
            v.get()
                && n.size().min_element() > 0.0
                && (b.is_some_and(|b| !b.disabled) || *slider || *input)
        })
        .map(|(e, t, ..)| (e, t.translation))
        .collect();
    if candidates.is_empty() {
        return;
    }
    let mut focus = world
        .resource::<UiNavFocus>()
        .0
        .filter(|f| candidates.iter().any(|(e, _)| e == f));
    for input in inputs {
        let current = focus.and_then(|f| candidates.iter().find(|(e, _)| *e == f).map(|c| c.1));
        match (input, focus, current) {
            (NavInput::Dir(d), Some(f), Some(pos)) => {
                // Left/Right on a slider adjusts it instead of moving.
                if d.y == 0.0 && world.get::<UiSlider>(f).is_some() {
                    let s = world.get::<UiSlider>(f).unwrap().clone();
                    let step = if s.step > 0.0 {
                        s.step
                    } else {
                        (s.max - s.min) * 0.05
                    };
                    let frac = ((s.value + d.x * step - s.min) / (s.max - s.min).max(1e-6))
                        .clamp(0.0, 1.0);
                    crate::ui::set_slider_fraction(world, f, frac);
                    continue;
                }
                if let Some(next) = nav_pick(pos, d, &candidates) {
                    focus = Some(next);
                }
            }
            (NavInput::Next, _, _) => {
                let mut order = candidates.clone();
                order.sort_by(|a, b| (a.1.y, a.1.x).partial_cmp(&(b.1.y, b.1.x)).unwrap());
                let i = focus
                    .and_then(|f| order.iter().position(|(e, _)| *e == f))
                    .map(|i| (i + 1) % order.len())
                    .unwrap_or(0);
                focus = Some(order[i].0);
            }
            (NavInput::Activate, Some(f), _) => {
                if world.get::<UiButton>(f).is_some() {
                    crate::ui::click_button(world, f);
                } else if world.get::<UiTextInput>(f).is_some() {
                    world.resource_mut::<UiFocus>().0 = Some(f);
                }
            }
            (_, None, _) | (_, _, None) => {
                // First input focuses the top-left widget.
                let first = candidates
                    .iter()
                    .min_by(|a, b| (a.1.y, a.1.x).partial_cmp(&(b.1.y, b.1.x)).unwrap())
                    .map(|c| c.0);
                focus = first;
            }
            _ => {}
        }
    }
    let previous = world.resource::<UiNavFocus>().0;
    if previous != focus {
        if let Some(p) = previous.and_then(|p| world.get_entity_mut(p).ok()) {
            if let Some(mut s) = p.into_mut::<UiWidgetState>() {
                s.hovered = false;
            }
        }
        if let Some(mut s) = focus.and_then(|f| world.get_mut::<UiWidgetState>(f)) {
            s.hovered = true;
        }
        world.resource_mut::<UiNavFocus>().0 = focus;
    }
}

// ============================================================ rich text

/// A styled piece of rich text.
#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    pub text: String,
    pub color: Option<Color>,
    pub size: Option<f32>,
}

/// Parse `[color=#rrggbb]…[/color]` and `[size=N]…[/size]` (nestable).
/// Unknown or malformed tags stay as text.
pub fn parse_rich(text: &str) -> Vec<Span> {
    let mut out: Vec<Span> = Vec::new();
    let mut colors: Vec<Color> = Vec::new();
    let mut sizes: Vec<f32> = Vec::new();
    let mut buf = String::new();
    let flush = |buf: &mut String, out: &mut Vec<Span>, colors: &[Color], sizes: &[f32]| {
        if !buf.is_empty() {
            out.push(Span {
                text: std::mem::take(buf),
                color: colors.last().copied(),
                size: sizes.last().copied(),
            });
        }
    };
    let mut rest = text;
    while let Some(i) = rest.find('[') {
        buf.push_str(&rest[..i]);
        let tail = &rest[i..];
        let Some(end) = tail.find(']') else {
            buf.push_str(tail);
            rest = "";
            break;
        };
        let tag = &tail[1..end];
        let handled = if let Some(c) = tag.strip_prefix("color=") {
            Srgba::hex(c.trim().trim_start_matches('#')).ok().map(|c| {
                flush(&mut buf, &mut out, &colors, &sizes);
                colors.push(c.into());
            })
        } else if let Some(sz) = tag.strip_prefix("size=") {
            sz.trim().parse::<f32>().ok().map(|s| {
                flush(&mut buf, &mut out, &colors, &sizes);
                sizes.push(s);
            })
        } else if tag == "/color" && !colors.is_empty() {
            flush(&mut buf, &mut out, &colors, &sizes);
            colors.pop();
            Some(())
        } else if tag == "/size" && !sizes.is_empty() {
            flush(&mut buf, &mut out, &colors, &sizes);
            sizes.pop();
            Some(())
        } else {
            None
        };
        if handled.is_none() {
            buf.push_str(&tail[..=end]);
        }
        rest = &tail[end + 1..];
    }
    buf.push_str(rest);
    flush(&mut buf, &mut out, &colors, &sizes);
    out
}

/// Spans spawned for rich text (replaced when the text changes).
#[derive(Component)]
pub struct RichSpan;

fn resolve_rich_text(
    mut commands: Commands,
    texts: Query<(Entity, &UiText, Option<&Children>), Changed<UiText>>,
    spans: Query<(), With<RichSpan>>,
    manifest: Res<crate::AssetManifest>,
    server: Res<AssetServer>,
) {
    for (e, t, children) in &texts {
        for c in children.into_iter().flatten() {
            if spans.contains(*c) {
                commands.entity(*c).despawn();
            }
        }
        if !t.rich {
            continue;
        }
        let font = match t.font.and_then(|id| manifest.path(id)) {
            Some(path) => FontSource::Handle(server.load(path.to_string())),
            None => FontSource::default(),
        };
        // The root's own text is empty (see `resolve_text`); each span is a
        // child with its own colour and size.
        for p in parse_rich(&t.text) {
            commands.spawn((
                RichSpan,
                TextSpan::new(p.text),
                TextFont {
                    font: font.clone(),
                    font_size: FontSize::Px(p.size.unwrap_or(t.size)),
                    ..default()
                },
                TextColor(p.color.unwrap_or(t.color)),
                ChildOf(e),
            ));
        }
    }
}

pub(crate) fn plugin(app: &mut App) {
    app.register_type::<UiBinding>()
        .init_resource::<UiNavFocus>()
        .add_systems(Update, apply_bindings.after(crate::GameplaySet))
        .add_systems(Update, ui_navigation.in_set(crate::GameplaySet))
        .add_systems(
            PostUpdate,
            resolve_rich_text.before(bevy::ui::UiSystems::Prepare),
        );
}
