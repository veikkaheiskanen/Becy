# UI editor

Becy authors runtime UI as scene objects. A canvas, panel, button or health bar is an entity with Bevy UI nodes and Becy authoring components. You edit it directly in the Scene view or in **2D UI** view, and it is saved with the scene.

Applies to Becy 1.0.0.

## How UI is stored

UI objects are ordinary scene objects. They can be parented, duplicated, saved in prefabs and overridden like any other object.

Becy saves only authored UI data: `Node`, `UiTransform`, colours, borders, radii, outlines, z-order and shadows. Bevy's computed layout, text, images, picking state and generated slider parts are derived at runtime and are never saved.

## Create UI

Use **Create ▸ UI**:

| Entry | Result |
|---|---|
| Canvas | Full-screen root; controls reference resolution and scaling |
| Panel | Coloured box with rounded corners |
| Text | Text label |
| Button | Button with a label child; clicks send an action |
| Image | Texture |
| Slider | Horizontal slider with fill and handle |
| Progress Bar | 0..1 bar (health, loading) |
| Text Input | Single-line text field |
| Row | Lays children out left to right |
| Column | Lays children out top to bottom |
| Scroll View | Clips content and scrolls with the wheel |
| HUD (example) | Canvas with health bar, ammo, crosshair and pause button |

A new element goes under the selected UI element, else under the first canvas. Becy creates a canvas if the scene has none. On a canvas, elements are anchored at the top-left; inside a Row or Column they join the layout flow.

## Layout and anchors

UI uses Bevy's flexbox `Node` layout. Use Row, Column and Panel children for flow, or position elements absolutely.

The **Node** inspector has anchor presets: a 4 × 4 grid of start, centre, end and stretch positions, horizontally and vertically. A preset keeps the element's pixel offset and size; centring uses 50% plus a negative half-size margin. **Back to layout flow** returns the element to its parent's flow.

Anchor presets are a quick way to pin a HUD element to a screen corner. Use explicit margins and sizes for precise placement.

## Editing in the viewport

- Click a visible UI element to select it. UI picking runs before 3D picking.
- Canvases and invisible layout boxes do not block the scene. A widget part selects its widget.
- The selection shows an outline, a size label in UI units, and a grip.
- Drag an absolute element to move it. Drag the corner grip to resize.
- Drag an element among its siblings in a Row or Column to reorder it; an insertion marker shows the target. The move is undoable.
- Selected elements show rotate and scale handles. Hold Shift while rotating for 15° steps.
- Each drag is one undo step.

### 2D UI view

Turn on **2D UI** in the view menu. This shows only the UI, at the game's aspect ratio, on a plain background. Use it for precise layout without the 3D scene behind the canvas.

## Canvas scaling

`Canvas` sets the scale used by its UI.

| Field | Meaning |
|---|---|
| Reference Resolution | The screen size the UI was designed for |
| Scale Mode | Constant Pixel Size or Scale With Screen |
| Match Width Or Height | 0 matches width, 1 matches height, 0.5 is the logarithmic blend |
| Scale | Extra multiplier |

Each canvas scales on its own. The first canvas keeps text crisp; other canvases scale relative to it. This follows Unity's Canvas Scaler behaviour.

## Widgets

### Text

`Text` has text, size, colour, font, alignment, wrap and a **Rich** flag. Rich text supports `[color=#ff8800]…[/color]` and `[size=32]…[/size]`, including nesting. Unknown tags stay as text.

### Button

`Button` has an action string, normal / hovered / pressed colours and a disabled flag. A click sends `UiEvent::Clicked(action)`. Game code matches on the action string rather than on a callback.

### Slider

`Slider` has value, min, max and step. Pressing jumps the value to the cursor; dragging changes it. Values are clamped and stepped. Each change sends `UiEvent::ValueChanged`.

### Progress bar

`Progress Bar` has a 0..1 value, fill colour and background colour. It updates its fill part at runtime.

### Text input

`Text Input` has text, placeholder, maximum length, size and colours. Click to focus and type. Enter sends `UiEvent::Submitted`; changes send `UiEvent::TextChanged`. The caret blinks while focused.

### Scroll view

`Scroll View` clips its content and scrolls with the mouse wheel or trackpad. Its generated content parts are not saved.

## Data binding

Add a **UI Binding** component to a widget to show a field from any object.

| Field | Meaning |
|---|---|
| Source | Object to read; empty means the widget's own object |
| Component | Component type, short name or full Rust path |
| Field | Field path inside the component, for example `current` |
| Max Field | For progress bars, the field holding the maximum |
| Format | Text format, `{}` is replaced by the value |
| Decimals | Decimal places for numbers shown as text |
| Two Way | Sliders and text fields write changes back to the source |

Bindings run in the editor too, so a bound health bar shows the selected object's real values. Binding errors appear on the widget.

## Keyboard and gamepad navigation

Buttons, sliders and text fields take part in directional navigation. Arrow keys or the D-pad move focus to the nearest widget in that direction; Tab cycles. Enter, Space or gamepad South activates; Left and Right adjust a focused slider. The focused widget uses its hover look. Disable this behaviour by restricting `GameInput` if a game needs pointer-only UI.

## Reading UI events from scripts

```rust
use becy_runtime::ui::{UiEvent, UiEventKind};
use bevy::prelude::*;

fn on_ui(mut events: MessageReader<UiEvent>) {
    for event in events.read() {
        match &event.kind {
            UiEventKind::Clicked(action) if action == "pause" => {
                // pause the game
            }
            UiEventKind::ValueChanged(value) => {
                let _ = value;
            }
            _ => {}
        }
    }
}
```

In Play, the game camera owns the UI and clicks send these messages to game code. Bindings also update in Edit mode, so values preview while you author.

## Limitations

- UI authoring uses Bevy UI nodes, not an HTML/CSS subset. Layout is flexbox; there is no web-style absolute CSS.
- Text input is single-line. It supports a maximum length but not multi-line editing.
- Rich text supports only colour and size tags.
- Scroll views scroll with the pointer wheel; a draggable scrollbar widget is not provided.
- The UI editor is a layer over the Scene view plus the **2D UI** view. There is no separate windowed UI designer.
- Font assets are optional; without one, text uses Bevy's built-in font.

## Related

- [Scene editor](scene-editor.md)
- [Assets and importing](assets-and-importing.md)
- [Rust scripting](rust-scripting.md)
- [Audio](audio.md)
- [Debugging and profiling](debugging-and-profiling.md)
