//! Input actions: game code asks for *actions* ("Jump", "Move") instead of
//! keys, and the project maps actions to keyboard, mouse, gamepad and touch
//! bindings (Project Settings ▸ Input).
//!
//! ```ignore
//! fn jump(actions: Res<ActionState>, mut q: Query<&mut CharacterBody>) {
//!     if actions.just_pressed("Jump") { /* … */ }
//!     let move_dir: Vec2 = actions.axis2("Move");
//! }
//! ```
//!
//! [`InputMap`] is plain data (part of [`crate::project::ProjectSettings`]).
//! [`ActionState`] is updated every frame in `PreUpdate` from Bevy's input
//! resources and gamepad entities.

use bevy::input::gamepad::{Gamepad, GamepadAxis, GamepadButton};
use bevy::input::mouse::AccumulatedMouseMotion;
use bevy::input::touch::Touches;
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Reflect, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[reflect(Default, Clone)]
pub enum ActionKind {
    /// On/off (Jump, Fire). Analog bindings count as pressed past 0.5.
    #[default]
    Button,
    /// A 2D direction (Move, Look), length ≤ 1 except mouse motion (pixels).
    Axis2D,
}

#[derive(Reflect, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[reflect(Default, Clone)]
pub enum Stick {
    #[default]
    Left,
    Right,
}

/// One way to trigger an action.
#[derive(Reflect, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[reflect(Default, Clone)]
pub enum Binding {
    Key(KeyCode),
    Mouse(MouseButton),
    GamepadButton(GamepadButton),
    /// One direction of a gamepad axis (e.g. a trigger, or stick left).
    GamepadAxis {
        axis: GamepadAxis,
        positive: bool,
    },
    /// Four keys as a 2D direction (WASD, arrows).
    Keys2D {
        up: KeyCode,
        down: KeyCode,
        left: KeyCode,
        right: KeyCode,
    },
    /// A gamepad stick as a 2D direction.
    Stick(Stick),
    /// Mouse movement this frame (pixels) as a 2D value.
    MouseMotion,
    /// Any finger on the screen (button); drag direction (axis).
    Touch,
    /// An on-screen analog stick: a finger that starts on the left (or
    /// right) half of the screen; its offset from where it touched down,
    /// over `radius` pixels, is the direction (length ≤ 1).
    VirtualStick {
        right_half: bool,
        radius: f32,
    },
}

impl Default for Binding {
    fn default() -> Self {
        Binding::Key(KeyCode::Space)
    }
}

impl Binding {
    pub fn label(&self) -> String {
        match self {
            Binding::Key(k) => format!("{k:?}").trim_start_matches("Key").to_string(),
            Binding::Mouse(b) => format!("Mouse {b:?}"),
            Binding::GamepadButton(b) => format!("Pad {b:?}"),
            Binding::GamepadAxis { axis, positive } => {
                format!("Pad {axis:?} {}", if *positive { "+" } else { "−" })
            }
            Binding::Keys2D {
                up,
                down,
                left,
                right,
            } => {
                let k = |k: &KeyCode| {
                    format!("{k:?}")
                        .trim_start_matches("Key")
                        .trim_start_matches("Arrow")
                        .to_string()
                };
                format!("{}/{}/{}/{}", k(up), k(left), k(down), k(right))
            }
            Binding::Stick(s) => format!("Pad {s:?} stick"),
            Binding::MouseMotion => "Mouse motion".into(),
            Binding::Touch => "Touch".into(),
            Binding::VirtualStick { right_half, .. } => format!(
                "Touch stick ({})",
                if *right_half { "right" } else { "left" }
            ),
        }
    }
    pub fn is_axis2(&self) -> bool {
        matches!(
            self,
            Binding::Keys2D { .. }
                | Binding::Stick(_)
                | Binding::MouseMotion
                | Binding::Touch
                | Binding::VirtualStick { .. }
        )
    }
}

#[derive(Reflect, Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[reflect(Default, Clone)]
pub struct InputAction {
    pub name: String,
    pub kind: ActionKind,
    pub bindings: Vec<Binding>,
    /// Analog values below this count as zero.
    #[serde(default)]
    pub dead_zone: f32,
}

/// The project's actions and their bindings.
#[derive(Resource, Reflect, Serialize, Deserialize, Clone, Debug, PartialEq)]
#[reflect(Resource, Default, Clone)]
pub struct InputMap {
    pub actions: Vec<InputAction>,
}

impl Default for InputMap {
    /// Move, Look, Jump, Fire, Interact, Pause, on keyboard + mouse and gamepad.
    fn default() -> Self {
        let a = |name: &str, kind, bindings: Vec<Binding>| InputAction {
            name: name.into(),
            kind,
            bindings,
            dead_zone: 0.15,
        };
        Self {
            actions: vec![
                a(
                    "Move",
                    ActionKind::Axis2D,
                    vec![
                        Binding::Keys2D {
                            up: KeyCode::KeyW,
                            down: KeyCode::KeyS,
                            left: KeyCode::KeyA,
                            right: KeyCode::KeyD,
                        },
                        Binding::Keys2D {
                            up: KeyCode::ArrowUp,
                            down: KeyCode::ArrowDown,
                            left: KeyCode::ArrowLeft,
                            right: KeyCode::ArrowRight,
                        },
                        Binding::Stick(Stick::Left),
                    ],
                ),
                a(
                    "Look",
                    ActionKind::Axis2D,
                    vec![Binding::MouseMotion, Binding::Stick(Stick::Right)],
                ),
                a(
                    "Jump",
                    ActionKind::Button,
                    vec![
                        Binding::Key(KeyCode::Space),
                        Binding::GamepadButton(GamepadButton::South),
                    ],
                ),
                a(
                    "Fire",
                    ActionKind::Button,
                    vec![
                        Binding::Mouse(MouseButton::Left),
                        Binding::GamepadButton(GamepadButton::RightTrigger2),
                        Binding::Touch,
                    ],
                ),
                a(
                    "Interact",
                    ActionKind::Button,
                    vec![
                        Binding::Key(KeyCode::KeyE),
                        Binding::GamepadButton(GamepadButton::West),
                    ],
                ),
                a(
                    "Pause",
                    ActionKind::Button,
                    vec![
                        Binding::Key(KeyCode::Escape),
                        Binding::GamepadButton(GamepadButton::Start),
                    ],
                ),
            ],
        }
    }
}

impl InputMap {
    pub fn action(&self, name: &str) -> Option<&InputAction> {
        self.actions.iter().find(|a| a.name == name)
    }
    pub fn action_mut(&mut self, name: &str) -> Option<&mut InputAction> {
        self.actions.iter_mut().find(|a| a.name == name)
    }
}

/// Per-action state this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ActionValue {
    pub pressed: bool,
    pub just_pressed: bool,
    pub just_released: bool,
    /// Strongest analog value (buttons: 0 or 1).
    pub value: f32,
    pub axis: Vec2,
}

/// Current state of every action. Read it from game systems.
#[derive(Resource, Default, Debug)]
pub struct ActionState {
    values: HashMap<String, ActionValue>,
}

impl ActionState {
    pub fn get(&self, action: &str) -> ActionValue {
        self.values.get(action).copied().unwrap_or_default()
    }
    pub fn pressed(&self, action: &str) -> bool {
        self.get(action).pressed
    }
    pub fn just_pressed(&self, action: &str) -> bool {
        self.get(action).just_pressed
    }
    pub fn just_released(&self, action: &str) -> bool {
        self.get(action).just_released
    }
    pub fn value(&self, action: &str) -> f32 {
        self.get(action).value
    }
    /// A 2D action's direction (x right, y up/forward).
    pub fn axis2(&self, action: &str) -> Vec2 {
        self.get(action).axis
    }
    /// Force a state (tests, replays, on-screen buttons).
    pub fn set(&mut self, action: &str, value: ActionValue) {
        self.values.insert(action.to_string(), value);
    }
}

/// Whether the game receives input (default yes). The editor turns it off
/// while simulating, so keys used for editor tools don't drive the game;
/// actions then read as released.
#[derive(Resource, Clone, Copy, Debug, PartialEq, Eq)]
pub struct GameInput(pub bool);

impl Default for GameInput {
    fn default() -> Self {
        GameInput(true)
    }
}

/// Everything the action evaluation reads.
pub struct InputSources<'a> {
    pub keys: Option<&'a ButtonInput<KeyCode>>,
    pub mouse: Option<&'a ButtonInput<MouseButton>>,
    pub motion: Vec2,
    pub gamepads: Vec<&'a Gamepad>,
    pub touches: Option<&'a Touches>,
    /// Screen width (logical pixels), to tell the left half from the right.
    pub screen_width: f32,
}

/// Evaluate one action: (pressed, analog value, 2D axis).
pub fn evaluate(action: &InputAction, src: &InputSources) -> (bool, f32, Vec2) {
    let dz = action.dead_zone.clamp(0.0, 0.99);
    let key = |k: KeyCode| src.keys.is_some_and(|i| i.pressed(k));
    let mut value: f32 = 0.0;
    let mut axis = Vec2::ZERO;
    for b in &action.bindings {
        match *b {
            Binding::Key(k) => {
                if key(k) {
                    value = 1.0;
                }
            }
            Binding::Mouse(m) => {
                if src.mouse.is_some_and(|i| i.pressed(m)) {
                    value = 1.0;
                }
            }
            Binding::GamepadButton(g) => {
                for pad in &src.gamepads {
                    // Digital state wins; analog buttons (triggers) add their pressure.
                    let v = if pad.pressed(g) {
                        1.0
                    } else {
                        pad.get(g).unwrap_or(0.0)
                    };
                    value = value.max(v);
                }
            }
            Binding::GamepadAxis { axis: a, positive } => {
                for pad in &src.gamepads {
                    let v = pad.get(a).unwrap_or(0.0) * if positive { 1.0 } else { -1.0 };
                    if v > dz {
                        value = value.max(v);
                    }
                }
            }
            Binding::Keys2D {
                up,
                down,
                left,
                right,
            } => {
                let v = Vec2::new(
                    (key(right) as i32 - key(left) as i32) as f32,
                    (key(up) as i32 - key(down) as i32) as f32,
                );
                axis += v;
            }
            Binding::Stick(s) => {
                for pad in &src.gamepads {
                    let v = match s {
                        Stick::Left => pad.left_stick(),
                        Stick::Right => pad.right_stick(),
                    };
                    if v.length() > dz {
                        axis += v;
                    }
                }
            }
            Binding::VirtualStick { right_half, radius } => {
                if let Some(t) = src.touches {
                    let half = src.screen_width.max(1.0) * 0.5;
                    if let Some(touch) = t
                        .iter()
                        .find(|f| (f.start_position().x >= half) == right_half)
                    {
                        let d = touch.position() - touch.start_position();
                        let v = Vec2::new(d.x, -d.y) / radius.max(1.0);
                        axis += v.clamp_length_max(1.0);
                    }
                }
            }
            Binding::MouseMotion => {
                // Screen y grows downwards; "up" is positive.
                axis += Vec2::new(src.motion.x, -src.motion.y);
            }
            Binding::Touch => {
                if let Some(t) = src.touches {
                    if t.iter().next().is_some() {
                        value = 1.0;
                    }
                    for touch in t.iter() {
                        let d = touch.delta();
                        axis += Vec2::new(d.x, -d.y);
                    }
                }
            }
        }
    }
    // Digital directions are normalized; mouse motion keeps its magnitude.
    let raw_motion = action
        .bindings
        .iter()
        .any(|b| matches!(b, Binding::MouseMotion | Binding::Touch));
    if !raw_motion {
        axis = axis.clamp_length_max(1.0);
    }
    if action.kind == ActionKind::Axis2D {
        value = value.max(axis.length().min(1.0));
    }
    (
        value > 0.5 || (action.kind == ActionKind::Axis2D && axis.length() > dz),
        value,
        axis,
    )
}

/// Update [`ActionState`] from the current inputs.
#[allow(clippy::too_many_arguments)]
pub fn update_actions(
    map: Res<InputMap>,
    mut state: ResMut<ActionState>,
    keys: Option<Res<ButtonInput<KeyCode>>>,
    mouse: Option<Res<ButtonInput<MouseButton>>>,
    motion: Option<Res<AccumulatedMouseMotion>>,
    gamepads: Query<&Gamepad>,
    touches: Option<Res<Touches>>,
    enabled: Option<Res<GameInput>>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
) {
    if enabled.is_some_and(|g| !g.0) {
        // No input for the game: everything is released (with just_released edges).
        let mut next: HashMap<String, ActionValue> = HashMap::default();
        for action in &map.actions {
            let was = state
                .values
                .get(&action.name)
                .map(|v| v.pressed)
                .unwrap_or(false);
            next.insert(
                action.name.clone(),
                ActionValue {
                    just_released: was,
                    ..Default::default()
                },
            );
        }
        state.values = next;
        return;
    }
    let src = InputSources {
        keys: keys.as_deref(),
        mouse: mouse.as_deref(),
        motion: motion.map(|m| m.delta).unwrap_or_default(),
        gamepads: gamepads.iter().collect(),
        touches: touches.as_deref(),
        screen_width: windows.iter().next().map(|w| w.width()).unwrap_or(1280.0),
    };
    let mut next: HashMap<String, ActionValue> = HashMap::default();
    for action in &map.actions {
        let (pressed, value, axis) = evaluate(action, &src);
        let was = state
            .values
            .get(&action.name)
            .map(|v| v.pressed)
            .unwrap_or(false);
        next.insert(
            action.name.clone(),
            ActionValue {
                pressed,
                just_pressed: pressed && !was,
                just_released: !pressed && was,
                value,
                axis,
            },
        );
    }
    state.values = next;
}

pub(crate) fn plugin(app: &mut App) {
    app.register_type::<ActionKind>()
        .register_type::<Stick>()
        .register_type::<Binding>()
        .register_type::<InputAction>()
        .register_type::<InputMap>()
        .init_resource::<InputMap>()
        .init_resource::<ActionState>()
        .init_resource::<GameInput>()
        .add_systems(PreUpdate, update_actions.after(bevy::input::InputSystems));
}
