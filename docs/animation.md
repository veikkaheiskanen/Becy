# Animation

Becy animates reflected fields. A clip can move an object, rotate a child, change a light, fade a material colour or drive any other registered component, including your own gameplay components. Clips are assets; a scene object plays them through an `Animator`.

Applies to Becy 1.0.0.

## Clips

A clip is a `.anim.ron` asset. It holds:

| Field | Meaning |
|---|---|
| Duration | Clip length in seconds |
| Tracks | One property each, with keyframes |
| Events | Named moments such as `footstep` or `hit` |

A track names:

- `target`: an object path below the animated root, by name. `""` is the root; `"Arm/Hand"` is the child `Arm`'s child `Hand`.
- `component`: the full Rust type path, for example `bevy_transform::components::transform::Transform`.
- `field`: a reflection path inside the component, for example `translation` or `color.alpha`.
- `keys`: time and value pairs.

A key value can be an `f32`, `Vec2`, `Vec3`, `Vec4`, `Quat` or `Color`. Each key has an interpolation mode: Linear, Step, Smooth, Ease In, Ease Out, or a Bézier curve with two tangent handles.

The file shape is:

```ron
(
    duration: 2.0,
    tracks: [
        (
            target: "",
            component: "bevy_transform::components::transform::Transform",
            field: "translation",
            keys: [
                (time: 0.0, value: Vec3((0.0, 1.0, 0.0))),
                (time: 2.0, value: Vec3((0.0, 2.0, 0.0)), interpolation: Smooth),
            ],
        ),
    ],
    events: [(time: 1.0, name: "footstep")],
)
```

The Animation panel is the normal way to edit a clip. The file is plain RON, but tracks must use the exact component type path and a value kind that matches the field.

### Create and open a clip

1. Select a folder in the **Asset Browser**.
2. Choose **New ▸ Animation Clip**, or right-click and choose **New Animation Clip**.
3. Double-click the clip, or choose **Edit in Animation panel**.
4. The **Animation** tab opens with the timeline.

The Animation importer records duration and the number of tracks, keys and events for the Asset Inspector.

## Timeline

The **Animation** tab's **Timeline** mode has:

- A clip picker, **New clip**, **Add Animator** and the clip length.
- Transport controls: start, play, loop and the current time.
- **Preview**.
- **Key transform** to key the selected object's position, rotation and scale at the playhead.
- **+ Track** to add any animatable field of the root or a named descendant.
- A ruler for scrubbing.
- An events row: double-click to add an event, drag to move it.
- Key rows with diamonds. Drag a key with 1/30 s snapping, or hold Shift for free movement. Double-click a row to key the current value.
- A key button and a delete button on each row.
- A curve view for the selected track: one line per channel. Rotations show as Euler degrees; colours show as linear RGBA.
- A key inspector for time, interpolation and typed value, and an event inspector for name and time.

Missing target objects are shown in orange.

### Zoom and pan

The timeline zooms with ⌘/Ctrl + wheel, pans with Shift + wheel, and has a **Fit** command. Tracks with many keys stay readable.

### Preview and Record

Preview poses the objects at the playhead. Becy keeps every original component value and restores it exactly when the preview ends. Preview also ends before Play, Simulate or Step, and before Save, so a preview pose is never saved or snapshotted.

Turn on **⏺ Record** while previewing to write your edits as keys at the playhead. A gesture becomes one undo step. Without Record, edits are reverted when the preview ends.

## Animator

Add an **Animator** component to a root object. It contains:

- `states`: named states with a motion, speed and loop flag.
- `transitions`: from, to, cross-fade duration, optional exit time and conditions.
- `parameters`: floats, bools and triggers.
- `default_state`: the state to start in.
- `layers`: optional state machines on top of the base one.
- `controller`: an optional shared `.controller.ron` asset.
- `root_motion`: optional root-bone path for horizontal motion.

A state's motion can be:

- **Clip**: a reference to a `.anim.ron` clip, or a glTF animation by model and index.
- **Blend1D**: blend clips by a float parameter.
- **Blend2D**: inverse-distance weights over two float parameters.

A transition can use **Any State** (`*`) as its source. Conditions are `Greater`, `Less`, `Is True`, `Is False` and `Triggered`. Triggers are consumed by the transition that uses them.

### State machine editor

Open **Open state machine** from the Animator component's **☰** menu. The **Animation** tab switches to **State machine** mode.

- Drag states to move them. Drag empty space to pan.
- The default state has an orange border; the live state is green, with a cross-fade bar and time.
- Arrows show transitions, offset so two-way pairs stay readable.
- Right-click to add a state or blend state, set the default, add a transition to or from Any State, or delete.
- The side panel edits the selected state or transition, parameters, and live parameter controls during Play.

### Shared controllers

Create a `.controller.ron` asset from an Animator. Animators that reference it share the states, transitions, parameters and default state. Edits write back to the asset, so every user stays in sync. Each animator keeps its own runtime state.

### Layers and masks

Each layer has its own state machine, weight (or a float parameter that drives the weight), a mask of object paths and an **Override** or **Additive** blend mode. A mask includes the named objects and their descendants. Empty masks cover the whole hierarchy. Overlapping masks work.

### Root motion

Set `root_motion` to the root bone's path. Its horizontal movement moves the object during play; the bone stays in place horizontally. Loop wrapping is handled.

### glTF clips

A glTF model's animations are listed by index in the clip picker. Authored clips on a model are retargeted to the model's bone ids, so one clip can drive the skeleton.

## Animating gameplay components

Clips reach any reflected field, so gameplay code needs no special animation API. Register the component (normal Bevy reflection) and use its full type path in the track. For example, a `Health` component field can be keyed with:

```text
component: "game::Health"
field: "current"
```

Colours are animated in linear RGBA. A type mismatch or a bad reflection path skips that track and adds a problem to the Animation panel.

## Scripting the animator

```rust
use becy_runtime::animation::AnimatorState;
use bevy::prelude::*;

fn drive_animator(mut query: Query<&mut AnimatorState>) {
    for mut state in &mut query {
        state.set_float("speed", 4.0);
        state.set_bool("grounded", true);
        state.trigger("jump");
    }
}
```

The live state is the scripting API. Triggers are one-shot; transitions consume them.

## Limitations

- Preview edits are reverted when preview ends unless **Record** is on. This is deliberate, and it protects saved scenes.
- The Animator is the controller. Nested state machines are not supported; use layers instead.
- Authored tracks need a registered component and a matching value kind. Unsupported paths are reported, not guessed.
- Root motion moves the object horizontally; vertical root motion is not applied.
- Animation events are named markers. Game code reads the `AnimationEventFired` message or observes `AnimationMarker`.
- The timeline is a dope sheet with a curve view, not a full curve editor with Bézier tangent handles on the graph itself. Bézier easing is selected on keys and shown in the curve view.

## Related

- [Scene editor](scene-editor.md)
- [Rust scripting](rust-scripting.md)
- [Prefabs](prefabs.md)
- [Physics](physics.md)
- [Debugging and profiling](debugging-and-profiling.md)
