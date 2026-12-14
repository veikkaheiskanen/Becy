//! Game UI on top of `bevy_ui`, authored in the editor and saved in scenes.
//!
//! Layout and looks are Bevy's own data, saved as-is: [`Node`] (flexbox /
//! grid, size, position, margins, padding, alignment), `UiTransform`,
//! [`BackgroundColor`], [`BorderColor`], [`BorderRadius`], [`Outline`],
//! [`ZIndex`], `BoxShadow`. Things that need asset handles or behaviour are
//! small authoring components resolved at runtime:
//!
//! | Authoring          | Becomes / does                                              |
//! |--------------------|-------------------------------------------------------------|
//! | [`UiCanvas`]       | root of a UI; reference resolution → `UiScale`              |
//! | [`UiText`]         | `Text`, `TextFont`, `TextColor`, `TextLayout`               |
//! | [`UiImage`]        | `ImageNode` (texture by asset id)                           |
//! | [`UiButton`]       | hover/pressed colours; [`UiEvent::Clicked`] with an action  |
//! | [`UiSlider`]       | track + fill + handle; drag → [`UiEvent::ValueChanged`]     |
//! | [`UiProgressBar`]  | background + fill from `value`                              |
//! | [`UiTextInput`]    | click to focus, type, Enter → [`UiEvent::Submitted`]        |
//! | [`UiScrollView`]   | clipped, wheel-scrollable content                           |
//!
//! Widgets react to Bevy picking events (`PointerClick`, `PointerDrag`,
//! `PointerScroll`…). Their visual parts (fills, handles) are child entities
//! marked [`UiPart`], rebuilt from the authoring data and never saved. Every
//! derived `bevy_ui` / `bevy_text` component is excluded from scene files.

use crate::inspect::{ComponentCategory, InspectorRange};
use crate::{AssetFilter, AssetManifest, AssetUuid};
use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::picking::events::{
    PointerClick, PointerDrag, PointerOut, PointerOver, PointerPress, PointerRelease, PointerScroll,
};
use bevy::prelude::*;
use bevy::text::{FontSize, FontSource, Justify, LineBreak, TextLayout};
use bevy::ui::{ComputedNode, IsDefaultUiCamera, ScrollPosition, UiScale};

// ============================================================ components

#[derive(Reflect, Clone, Copy, Debug, PartialEq, Default)]
#[reflect(Default, Clone)]
pub enum UiScaleMode {
    /// Pixels stay pixels (times `scale`).
    ConstantPixelSize,
    /// Scale with the screen relative to the reference resolution.
    /// 0 = match width, 1 = match height, 0.5 = in between.
    #[default]
    ScaleWithScreen,
}

/// The root of a UI (HUD, menu…): a full-screen node. Its children are laid
/// out on the game view (and on the scene view while editing).
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Clone, @ComponentCategory("UI"))]
#[require(Node)]
pub struct UiCanvas {
    /// The screen size the UI was designed for (logical pixels).
    pub reference_resolution: Vec2,
    pub scale_mode: UiScaleMode,
    /// 0 = match width, 1 = match height.
    #[reflect(@InspectorRange::new(0.0, 1.0))]
    pub match_width_or_height: f32,
    /// Extra multiplier on top of the scale mode.
    #[reflect(@InspectorRange::new(0.1, 10.0))]
    pub scale: f32,
}

impl Default for UiCanvas {
    fn default() -> Self {
        Self {
            reference_resolution: Vec2::new(1280.0, 720.0),
            scale_mode: UiScaleMode::ScaleWithScreen,
            match_width_or_height: 0.5,
            scale: 1.0,
        }
    }
}

impl UiCanvas {
    /// UI scale for a target of `size` logical pixels.
    pub fn scale_for(&self, size: Vec2) -> f32 {
        let s = match self.scale_mode {
            UiScaleMode::ConstantPixelSize => 1.0,
            UiScaleMode::ScaleWithScreen => {
                let r = self.reference_resolution.max(Vec2::ONE);
                // Logarithmic blend (as in Unity's Canvas Scaler): halving one axis
                // and doubling the other gives 1.0 at match = 0.5.
                let lw = (size.x / r.x).max(1e-3).log2();
                let lh = (size.y / r.y).max(1e-3).log2();
                2f32.powf(lw + (lh - lw) * self.match_width_or_height.clamp(0.0, 1.0))
            }
        };
        (s * self.scale).max(0.01)
    }
}

#[derive(Reflect, Clone, Copy, Debug, PartialEq, Default)]
#[reflect(Default, Clone)]
pub enum TextAlign {
    #[default]
    Left,
    Center,
    Right,
}

/// Text in the UI.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Clone, @ComponentCategory("UI"))]
#[require(Node)]
pub struct UiText {
    pub text: String,
    #[reflect(@InspectorRange::new(1.0, 400.0))]
    pub size: f32,
    pub color: Color,
    /// Font asset (empty = Bevy's built-in font).
    #[reflect(@AssetFilter("Font"))]
    pub font: Option<AssetUuid>,
    pub align: TextAlign,
    /// Wrap long lines at the node's width.
    pub wrap: bool,
    /// Markup: `[color=#ff8800]…[/color]`, `[size=32]…[/size]`.
    #[reflect(default)]
    pub rich: bool,
}

impl Default for UiText {
    fn default() -> Self {
        Self {
            text: "Text".into(),
            size: 24.0,
            color: Color::WHITE,
            font: None,
            align: TextAlign::Left,
            wrap: true,
            rich: false,
        }
    }
}

impl UiText {
    pub fn new(text: impl Into<String>, size: f32) -> Self {
        Self {
            text: text.into(),
            size,
            ..default()
        }
    }
}

/// An image (texture asset) filling the node.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Clone, @ComponentCategory("UI"))]
#[require(Node)]
pub struct UiImage {
    #[reflect(@AssetFilter("Texture"))]
    pub image: Option<AssetUuid>,
    pub tint: Color,
    /// Stretch to the node (else keep the image's own size).
    pub stretch: bool,
    pub flip_x: bool,
    pub flip_y: bool,
    /// Nine-slice: border width in image pixels (0 = off). Corners keep their
    /// size, edges and centre stretch (panels, buttons that resize cleanly).
    #[reflect(default, @InspectorRange::new(0.0, 256.0))]
    pub slice_border: f32,
}

impl Default for UiImage {
    fn default() -> Self {
        Self {
            image: None,
            tint: Color::WHITE,
            stretch: true,
            flip_x: false,
            flip_y: false,
            slice_border: 0.0,
        }
    }
}

/// A clickable button. Clicking sends [`UiEvent::Clicked`] with `action`.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Clone, @ComponentCategory("UI"))]
#[require(Node)]
pub struct UiButton {
    /// What the click means to the game ("start", "pause", "buy_sword"…).
    pub action: String,
    pub normal: Color,
    pub hovered: Color,
    pub pressed: Color,
    pub disabled: bool,
}

impl Default for UiButton {
    fn default() -> Self {
        Self {
            action: "click".into(),
            normal: Color::srgb(0.22, 0.25, 0.32),
            hovered: Color::srgb(0.3, 0.35, 0.45),
            pressed: Color::srgb(0.16, 0.18, 0.24),
            disabled: false,
        }
    }
}

/// A horizontal slider. Dragging sends [`UiEvent::ValueChanged`].
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Clone, @ComponentCategory("UI"))]
#[require(Node)]
pub struct UiSlider {
    pub value: f32,
    pub min: f32,
    pub max: f32,
    /// Snap to multiples of this (0 = continuous).
    pub step: f32,
    pub track: Color,
    pub fill: Color,
    pub handle: Color,
}

impl Default for UiSlider {
    fn default() -> Self {
        Self {
            value: 0.5,
            min: 0.0,
            max: 1.0,
            step: 0.0,
            track: Color::srgb(0.15, 0.16, 0.2),
            fill: Color::srgb(0.35, 0.6, 0.95),
            handle: Color::WHITE,
        }
    }
}

impl UiSlider {
    pub fn fraction(&self) -> f32 {
        let span = self.max - self.min;
        if span.abs() < 1e-6 {
            0.0
        } else {
            ((self.value - self.min) / span).clamp(0.0, 1.0)
        }
    }
    /// The value for a 0..1 position along the track (clamped, stepped).
    pub fn value_at(&self, fraction: f32) -> f32 {
        let mut v = self.min + (self.max - self.min) * fraction.clamp(0.0, 1.0);
        if self.step > 0.0 {
            v = self.min + ((v - self.min) / self.step).round() * self.step;
        }
        v.clamp(self.min.min(self.max), self.max.max(self.min))
    }
}

/// A progress / health bar showing `value` (0..1).
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Clone, @ComponentCategory("UI"))]
#[require(Node)]
pub struct UiProgressBar {
    #[reflect(@InspectorRange::new(0.0, 1.0))]
    pub value: f32,
    pub fill: Color,
    pub background: Color,
}

impl Default for UiProgressBar {
    fn default() -> Self {
        Self {
            value: 0.75,
            fill: Color::srgb(0.3, 0.8, 0.4),
            background: Color::srgb(0.12, 0.12, 0.14),
        }
    }
}

/// A single-line text field. Click to focus, type, Enter submits.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Clone, @ComponentCategory("UI"))]
#[require(Node)]
pub struct UiTextInput {
    pub text: String,
    pub placeholder: String,
    /// 0 = unlimited.
    pub max_length: usize,
    #[reflect(@InspectorRange::new(1.0, 200.0))]
    pub size: f32,
    pub text_color: Color,
    pub placeholder_color: Color,
}

impl Default for UiTextInput {
    fn default() -> Self {
        Self {
            text: String::new(),
            placeholder: "Type here".into(),
            max_length: 0,
            size: 20.0,
            text_color: Color::WHITE,
            placeholder_color: Color::srgb(0.55, 0.57, 0.62),
        }
    }
}

/// Clips its content and scrolls it with the mouse wheel.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Clone, @ComponentCategory("UI"))]
#[require(Node)]
pub struct UiScrollView {
    /// Pixels per wheel line.
    pub speed: f32,
}

impl Default for UiScrollView {
    fn default() -> Self {
        Self { speed: 30.0 }
    }
}

/// What happened in the UI. Read with `MessageReader<UiEvent>`.
#[derive(Message, Clone, Debug, PartialEq)]
pub struct UiEvent {
    pub entity: Entity,
    pub kind: UiEventKind,
}

#[derive(Clone, Debug, PartialEq)]
pub enum UiEventKind {
    Clicked(String),
    ValueChanged(f32),
    TextChanged(String),
    Submitted(String),
}

/// A generated child (slider fill, handle…). Not saved; rebuilt on load.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiPart {
    Fill,
    Handle,
}

/// Live pointer state of a widget (not saved).
#[derive(Component, Default, Clone, Copy, Debug)]
pub struct UiWidgetState {
    pub hovered: bool,
    pub pressed: bool,
}

/// The text field receiving keyboard input.
#[derive(Resource, Default, Debug)]
pub struct UiFocus(pub Option<Entity>);

/// Cameras that may show the game UI besides game cameras (the editor's
/// scene camera while editing). The highest-order active one wins.
#[derive(Component, Default)]
pub struct UiCameraCandidate;

// ============================================================ resolvers

fn resolve_text(
    mut commands: Commands,
    texts: Query<(Entity, &UiText), Changed<UiText>>,
    manifest: Res<AssetManifest>,
    server: Res<AssetServer>,
    mut removed: RemovedComponents<UiText>,
) {
    for (e, t) in &texts {
        let font = match t.font.and_then(|id| manifest.path(id)) {
            Some(path) => FontSource::Handle(server.load(path.to_string())),
            None => FontSource::default(),
        };
        let justify = match t.align {
            TextAlign::Left => Justify::Left,
            TextAlign::Center => Justify::Center,
            TextAlign::Right => Justify::Right,
        };
        let linebreak = if t.wrap {
            LineBreak::WordBoundary
        } else {
            LineBreak::NoWrap
        };
        commands.entity(e).insert((
            // Rich text lives in child spans (ui_extras); the root stays empty.
            Text::new(if t.rich {
                String::new()
            } else {
                t.text.clone()
            }),
            TextFont {
                font,
                font_size: FontSize::Px(t.size),
                ..default()
            },
            TextColor(t.color),
            TextLayout::new(justify, linebreak),
        ));
    }
    for e in removed.read() {
        if let Ok(mut ec) = commands.get_entity(e) {
            ec.try_remove::<(Text, TextFont, TextColor, TextLayout)>();
        }
    }
}

fn resolve_images(
    mut commands: Commands,
    images: Query<(Entity, &UiImage), Changed<UiImage>>,
    manifest: Res<AssetManifest>,
    server: Res<AssetServer>,
    mut removed: RemovedComponents<UiImage>,
) {
    for (e, img) in &images {
        let handle = img
            .image
            .and_then(|id| manifest.path(id))
            .map(|p| server.load(p.to_string()))
            .unwrap_or_default();
        commands.entity(e).insert(ImageNode {
            image: handle,
            color: img.tint,
            flip_x: img.flip_x,
            flip_y: img.flip_y,
            image_mode: if img.slice_border > 0.0 {
                bevy::ui::widget::NodeImageMode::Sliced(bevy::sprite::TextureSlicer {
                    border: bevy::sprite::BorderRect::all(img.slice_border),
                    ..default()
                })
            } else if img.stretch {
                bevy::ui::widget::NodeImageMode::Stretch
            } else {
                bevy::ui::widget::NodeImageMode::Auto
            },
            ..default()
        });
    }
    for e in removed.read() {
        if let Ok(mut ec) = commands.get_entity(e) {
            ec.try_remove::<ImageNode>();
        }
    }
}

fn part(kind: UiPart, node: Node, color: Color) -> impl Bundle {
    (
        kind,
        node,
        BackgroundColor(color),
        bevy::picking::Pickable::IGNORE,
        Name::new(match kind {
            UiPart::Fill => "fill",
            UiPart::Handle => "handle",
        }),
    )
}

/// Create the generated parts of new sliders / progress bars.
fn build_parts(
    mut commands: Commands,
    sliders: Query<Entity, Added<UiSlider>>,
    bars: Query<Entity, Added<UiProgressBar>>,
    buttons: Query<Entity, Or<(Added<UiButton>, Added<UiSlider>, Added<UiTextInput>)>>,
) {
    for e in &sliders {
        commands.entity(e).with_children(|c| {
            c.spawn(part(
                UiPart::Fill,
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Px(0.0),
                    top: Val::Px(0.0),
                    bottom: Val::Px(0.0),
                    ..default()
                },
                Color::NONE,
            ));
            c.spawn(part(
                UiPart::Handle,
                Node {
                    position_type: PositionType::Absolute,
                    top: Val::Percent(50.0),
                    width: Val::Px(16.0),
                    height: Val::Px(16.0),
                    margin: UiRect {
                        left: Val::Px(-8.0),
                        top: Val::Px(-8.0),
                        ..default()
                    },
                    border_radius: BorderRadius::MAX,
                    ..default()
                },
                Color::NONE,
            ));
        });
    }
    for e in &bars {
        commands.entity(e).with_children(|c| {
            c.spawn(part(
                UiPart::Fill,
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Px(0.0),
                    top: Val::Px(0.0),
                    bottom: Val::Px(0.0),
                    ..default()
                },
                Color::NONE,
            ));
        });
    }
    for e in &buttons {
        commands.entity(e).insert(UiWidgetState::default());
    }
}

/// Keep generated parts and colours in sync with the authoring data.
#[allow(clippy::type_complexity)]
fn update_widgets(
    mut sliders: Query<
        (&UiSlider, &Children, &mut BackgroundColor),
        (Changed<UiSlider>, Without<UiPart>),
    >,
    mut bars: Query<
        (&UiProgressBar, &Children, &mut BackgroundColor),
        (Changed<UiProgressBar>, Without<UiPart>, Without<UiSlider>),
    >,
    mut buttons: Query<
        (&UiButton, &UiWidgetState, &mut BackgroundColor),
        (
            Or<(Changed<UiButton>, Changed<UiWidgetState>)>,
            Without<UiPart>,
            Without<UiSlider>,
            Without<UiProgressBar>,
        ),
    >,
    mut parts: Query<
        (&UiPart, &mut Node, &mut BackgroundColor),
        (Without<UiSlider>, Without<UiProgressBar>, Without<UiButton>),
    >,
) {
    for (s, children, mut bg) in &mut sliders {
        bg.0 = s.track;
        let f = s.fraction() * 100.0;
        for c in children.iter() {
            if let Ok((kind, mut node, mut color)) = parts.get_mut(c) {
                match kind {
                    UiPart::Fill => {
                        node.width = Val::Percent(f);
                        color.0 = s.fill;
                    }
                    UiPart::Handle => {
                        node.left = Val::Percent(f);
                        color.0 = s.handle;
                    }
                }
            }
        }
    }
    for (b, children, mut bg) in &mut bars {
        bg.0 = b.background;
        for c in children.iter() {
            if let Ok((UiPart::Fill, mut node, mut color)) = parts.get_mut(c) {
                node.width = Val::Percent(b.value.clamp(0.0, 1.0) * 100.0);
                color.0 = b.fill;
            }
        }
    }
    for (b, state, mut bg) in &mut buttons {
        bg.0 = if b.disabled {
            b.normal.with_alpha(b.normal.alpha() * 0.5)
        } else if state.pressed {
            b.pressed
        } else if state.hovered {
            b.hovered
        } else {
            b.normal
        };
    }
}

/// Text fields show their text (or placeholder) and a caret when focused.
fn update_text_inputs(
    mut commands: Commands,
    inputs: Query<(Entity, Ref<UiTextInput>)>,
    focus: Res<UiFocus>,
    time: Res<Time<Real>>,
) {
    for (e, input) in &inputs {
        let focused = focus.0 == Some(e);
        if !(input.is_changed() || focus.is_changed() || focused) {
            continue;
        }
        let caret = focused && (time.elapsed_secs() * 2.0) as u32 % 2 == 0;
        let (text, color) = if input.text.is_empty() && !focused {
            (input.placeholder.clone(), input.placeholder_color)
        } else {
            (
                format!("{}{}", input.text, if caret { "|" } else { "" }),
                input.text_color,
            )
        };
        commands.entity(e).insert((
            Text::new(text),
            TextFont {
                font_size: FontSize::Px(input.size),
                ..default()
            },
            TextColor(color),
            TextLayout::new(Justify::Left, LineBreak::NoWrap),
        ));
    }
}

fn setup_scroll_views(mut views: Query<&mut Node, Added<UiScrollView>>) {
    for mut node in &mut views {
        node.overflow = Overflow::scroll_y();
    }
}

/// The game UI renders on the highest-order active game camera (or editor
/// scene camera while editing) and scales by the first canvas.
#[allow(clippy::type_complexity)]
fn ui_camera_and_scale(
    mut commands: Commands,
    cameras: Query<(
        Entity,
        &Camera,
        Has<IsDefaultUiCamera>,
        Has<crate::GameCamera>,
        Has<UiCameraCandidate>,
    )>,
    canvases: Query<&UiCanvas>,
    mut scale: ResMut<UiScale>,
    mut view: ResMut<UiViewSize>,
    game_views: Query<(), With<crate::game_view::GameView>>,
) {
    // A game that builds its own cameras picks its own UI camera: no other
    // camera (e.g. the editor's, which shows the UI while editing) may stay
    // a default UI camera next to it.
    if !game_views.is_empty() {
        for (e, _, is_default, ..) in &cameras {
            if is_default && !game_views.contains(e) {
                commands.entity(e).remove::<IsDefaultUiCamera>();
            }
        }
        return;
    }
    let chosen = cameras
        .iter()
        .filter(|(_, c, _, game, cand)| c.is_active && (*game || *cand))
        .max_by_key(|(e, c, ..)| (c.order, *e))
        .map(|(e, c, ..)| (e, c.logical_viewport_size()));
    for (e, _, is_default, ..) in &cameras {
        let want = chosen.is_some_and(|(c, _)| c == e);
        if want && !is_default {
            commands.entity(e).insert(IsDefaultUiCamera);
        } else if !want && is_default {
            commands.entity(e).remove::<IsDefaultUiCamera>();
        }
    }
    if let Some(size) = chosen.and_then(|(_, size)| size) {
        if view.0 != size {
            view.0 = size;
        }
    }
    let s = match (canvases.iter().next(), chosen.and_then(|(_, size)| size)) {
        (Some(canvas), Some(size)) => canvas.scale_for(size),
        _ => 1.0,
    };
    if (scale.0 - s).abs() > 1e-4 {
        scale.0 = s;
    }
}

/// Logical size of the view the UI is laid out in.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq)]
pub struct UiViewSize(pub Vec2);

/// The scale factor of a canvas relative to the global `UiScale` (which
/// follows the first canvas), so each canvas scales by its own settings.
pub fn relative_canvas_scale(canvas: &UiCanvas, view: Vec2, ui_scale: f32) -> f32 {
    canvas.scale_for(view) / ui_scale.max(1e-3)
}

/// Per-canvas scale: a canvas whose own scale differs from the global one is
/// laid out at `1/r` of the view and scaled by `r` (centred), so it fills
/// the view at its own scale.
fn canvas_scales(
    view: Res<UiViewSize>,
    scale: Res<UiScale>,
    mut canvases: Query<(&UiCanvas, &mut Node, &mut bevy::ui::UiTransform)>,
) {
    if view.0 == Vec2::ZERO {
        return;
    }
    let units = view.0 / scale.0.max(1e-3); // view size in UI units
    for (canvas, mut node, mut tf) in &mut canvases {
        let r = relative_canvas_scale(canvas, view.0, scale.0);
        let (w, h, t, s) = if (r - 1.0).abs() < 1e-3 {
            (
                Val::Percent(100.0),
                Val::Percent(100.0),
                Val2::ZERO,
                Vec2::ONE,
            )
        } else {
            let offset = units * (1.0 - 1.0 / r) * 0.5;
            (
                Val::Percent(100.0 / r),
                Val::Percent(100.0 / r),
                Val2::px(offset.x, offset.y),
                Vec2::splat(r),
            )
        };
        if node.width != w || node.height != h {
            node.width = w;
            node.height = h;
        }
        if tf.scale != s || tf.translation != t {
            tf.scale = s;
            tf.translation = t;
        }
    }
}

/// Canvases fill their camera's view.
fn canvas_nodes(mut canvases: Query<&mut Node, Added<UiCanvas>>) {
    for mut node in &mut canvases {
        node.width = Val::Percent(100.0);
        node.height = Val::Percent(100.0);
        node.position_type = PositionType::Absolute;
    }
}

// ============================================================ interaction

/// Click a button (also used by tests and automation): sends `Clicked`.
pub fn click_button(world: &mut World, e: Entity) {
    if let Some(b) = world.get::<UiButton>(e).filter(|b| !b.disabled).cloned() {
        world.write_message(UiEvent {
            entity: e,
            kind: UiEventKind::Clicked(b.action),
        });
    }
}

/// Set a slider's value as a user would (clamped and stepped); sends `ValueChanged`.
pub fn set_slider_fraction(world: &mut World, e: Entity, fraction: f32) {
    let Some(mut s) = world.get_mut::<UiSlider>(e) else {
        return;
    };
    let v = s.value_at(fraction);
    if (v - s.value).abs() > f32::EPSILON {
        s.value = v;
        world.write_message(UiEvent {
            entity: e,
            kind: UiEventKind::ValueChanged(v),
        });
    }
}

fn on_click(
    mut ev: On<PointerClick>,
    buttons: Query<&UiButton>,
    inputs: Query<(), With<UiTextInput>>,
    mut focus: ResMut<UiFocus>,
    mut out: MessageWriter<UiEvent>,
) {
    let e = ev.event_target();
    if let Ok(b) = buttons.get(e) {
        if !b.disabled {
            out.write(UiEvent {
                entity: e,
                kind: UiEventKind::Clicked(b.action.clone()),
            });
        }
        ev.propagate(false);
    } else if inputs.contains(e) {
        focus.0 = Some(e);
        ev.propagate(false);
    }
}

fn on_over(ev: On<PointerOver>, mut states: Query<&mut UiWidgetState>) {
    if let Ok(mut s) = states.get_mut(ev.event_target()) {
        s.hovered = true;
    }
}

fn on_out(ev: On<PointerOut>, mut states: Query<&mut UiWidgetState>) {
    if let Ok(mut s) = states.get_mut(ev.event_target()) {
        s.hovered = false;
        s.pressed = false;
    }
}

fn on_press(
    mut ev: On<PointerPress>,
    mut states: Query<&mut UiWidgetState>,
    mut sliders: Query<&mut UiSlider>,
    mut out: MessageWriter<UiEvent>,
) {
    let e = ev.event_target();
    if let Ok(mut s) = states.get_mut(e) {
        s.pressed = true;
    }
    // Jump the slider to the pressed position (hit position is node-local, -0.5..0.5).
    if let Ok(mut slider) = sliders.get_mut(e) {
        if let Some(p) = ev.hit.position {
            let v = slider.value_at(p.x + 0.5);
            if v != slider.value {
                slider.value = v;
                out.write(UiEvent {
                    entity: e,
                    kind: UiEventKind::ValueChanged(v),
                });
            }
        }
        ev.propagate(false);
    }
}

fn on_release(ev: On<PointerRelease>, mut states: Query<&mut UiWidgetState>) {
    if let Ok(mut s) = states.get_mut(ev.event_target()) {
        s.pressed = false;
    }
}

fn on_drag(
    mut ev: On<PointerDrag>,
    mut sliders: Query<(&mut UiSlider, &ComputedNode)>,
    mut out: MessageWriter<UiEvent>,
) {
    let e = ev.event_target();
    if let Ok((mut slider, node)) = sliders.get_mut(e) {
        let width = node.size.x * node.inverse_scale_factor;
        if width > 0.0 {
            let v = slider.value_at(slider.fraction() + ev.delta.x / width);
            if v != slider.value {
                slider.value = v;
                out.write(UiEvent {
                    entity: e,
                    kind: UiEventKind::ValueChanged(v),
                });
            }
        }
        ev.propagate(false);
    }
}

fn on_scroll(
    mut ev: On<PointerScroll>,
    mut views: Query<(&UiScrollView, &mut ScrollPosition, &ComputedNode)>,
) {
    let e = ev.event_target();
    if let Ok((view, mut pos, node)) = views.get_mut(e) {
        let max = ((node.content_size.y - node.size.y) * node.inverse_scale_factor).max(0.0);
        pos.0.y = (pos.0.y - ev.y * view.speed).clamp(0.0, max);
        ev.propagate(false);
    }
}

/// Keyboard input into the focused text field.
pub fn type_into(world: &mut World, e: Entity, key: &Key) {
    let Some(mut input) = world.get_mut::<UiTextInput>(e) else {
        return;
    };
    let event = match key {
        Key::Character(s) => {
            let mut text = input.text.clone();
            text.push_str(s);
            if input.max_length > 0 {
                text = text.chars().take(input.max_length).collect();
            }
            (text != input.text).then(|| {
                input.text = text.clone();
                UiEventKind::TextChanged(text)
            })
        }
        Key::Space => {
            input.text.push(' ');
            Some(UiEventKind::TextChanged(input.text.clone()))
        }
        Key::Backspace => input
            .text
            .pop()
            .map(|_| UiEventKind::TextChanged(input.text.clone())),
        Key::Enter => Some(UiEventKind::Submitted(input.text.clone())),
        _ => None,
    };
    if let Some(kind) = event {
        world.write_message(UiEvent { entity: e, kind });
    }
    if *key == Key::Escape || *key == Key::Enter {
        world.resource_mut::<UiFocus>().0 = None;
    }
}

fn keyboard_to_focus(
    world: &mut World,
    mut cursor: Local<Option<bevy::ecs::message::MessageCursor<KeyboardInput>>>,
) {
    let Some(e) = world.resource::<UiFocus>().0 else {
        // Still consume, so old keys don't arrive when a field gets focus.
        let messages = world.resource::<Messages<KeyboardInput>>();
        cursor
            .get_or_insert_with(|| messages.get_cursor())
            .read(messages)
            .for_each(drop);
        return;
    };
    if world.get_entity(e).is_err() {
        world.resource_mut::<UiFocus>().0 = None;
        return;
    }
    let messages = world.resource::<Messages<KeyboardInput>>();
    let keys: Vec<Key> = cursor
        .get_or_insert_with(|| messages.get_cursor())
        .read(messages)
        .filter(|k| k.state.is_pressed())
        .map(|k| k.logical_key.clone())
        .collect();
    for k in keys {
        type_into(world, e, &k);
    }
}

pub(crate) fn plugin(app: &mut App) {
    app.register_type::<UiScaleMode>()
        .register_type::<UiCanvas>()
        .register_type::<TextAlign>()
        .register_type::<UiText>()
        .register_type::<UiImage>()
        .register_type::<UiButton>()
        .register_type::<UiSlider>()
        .register_type::<UiProgressBar>()
        .register_type::<UiTextInput>()
        .register_type::<UiScrollView>()
        .add_message::<UiEvent>()
        .init_resource::<UiFocus>()
        .add_observer(on_click)
        .add_observer(on_over)
        .add_observer(on_out)
        .add_observer(on_press)
        .add_observer(on_release)
        .add_observer(on_drag)
        .add_observer(on_scroll)
        .add_systems(
            Update,
            keyboard_to_focus
                .run_if(resource_exists::<Messages<KeyboardInput>>)
                .run_if(crate::gameplay_should_run),
        )
        .add_systems(
            PostUpdate,
            (
                canvas_nodes,
                setup_scroll_views,
                resolve_text,
                resolve_images,
                build_parts,
                update_widgets,
                update_text_inputs,
                ui_camera_and_scale,
                canvas_scales,
            )
                .chain()
                .before(bevy::ui::UiSystems::Prepare),
        );
    app.init_resource::<UiViewSize>();
    if !app.world().contains_resource::<UiScale>() {
        app.init_resource::<UiScale>();
    }
}

/// `bevy_ui` / `bevy_text` components that are authored data (saved);
/// every other reflected type of those crates is derived and not saved.
pub(crate) const SAVED_UI_TYPES: [&str; 9] = [
    "bevy_ui::ui_node::Node",
    "bevy_ui::ui_node::BackgroundColor",
    "bevy_ui::ui_node::BorderColor",
    "bevy_ui::ui_node::BorderRadius",
    "bevy_ui::ui_node::Outline",
    "bevy_ui::ui_node::ZIndex",
    "bevy_ui::ui_node::GlobalZIndex",
    "bevy_ui::ui_node::BoxShadow",
    "bevy_ui::ui_transform::UiTransform",
];
