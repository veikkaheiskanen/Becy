# Entities and Components

Becy uses Bevy's ECS directly. A scene object is an entity with Bevy components. The Inspector edits those components through reflection, so any component your game registers can appear in the editor without custom UI.

Applies to Becy 1.0.0.

## The object model

| Concept | In Becy |
|---|---|
| GameObject | An ECS entity marked with `SceneObject`. |
| Stable identity | `EditorId`, a pair of `u64` values saved with the entity. |
| Parent / child | Bevy's `ChildOf` and `Children` relationships. |
| Name | Bevy's `Name` component. |
| Transform | Bevy's `Transform` component. |
| Visibility | Bevy's `Visibility` component. |
| Component | Any reflected Bevy component on the entity. |

`EditorId` is the id the editor uses for selection, undo, prefab links and object references. It survives save and load. Entity ids themselves are runtime values and can change when a scene is restored. Use `EditorId` when you need a stable reference in editor data.

Entities that a game spawns at runtime are not scene objects. They appear under **Runtime objects** while the session runs and are removed on Stop.

## The Inspector

Select an object to show its components in the Inspector. With several objects selected, the Inspector shows the active object and a **+N more selected** note. Changing a field applies that field to every selected object. Fields you do not change keep their own values.

The Inspector header has:

- a visibility checkbox;
- an editable name;
- the short object id (hover for the full id);
- the tags, if the object has a `Tags` component;
- a **LIVE** warning during Play or Simulate.

The component list has a filter and an **Engine** checkbox. Hidden editor plumbing, such as `EditorId`, `ChildOf`, `Children` and prefab internals, never appears. Derived engine components appear only when **Engine** is ticked.

Each component is a card with:

| Control | Use |
|---|---|
| Reset | Set the component back to its default. |
| Copy | Copy the component value. |
| Paste | Paste a copied value of the same type. |
| ☰ | Select all objects with the component, open its source, or remove it. |

A field changed from its default gets an accent dot, a reset button and the default value in its tooltip. Numbers show units when the component declares one or the field name or doc comment implies one. Booleans are switches. Colours have an editable hex value. Tags are chips. Lists and maps can be edited in place; a list of keyframes gets a preview.

With nothing selected, the Inspector shows the scene's metadata, environment, physics settings and audio mixer instead.

## Add and remove components

To add a component:

1. Select one or more objects.
2. Click **Add Component** at the bottom of the Inspector.
3. Type a name, category or doc text.
4. Click a component.

The component is added to every selected object as one undo step. Components that are already on the active object are not offered again.

You can also drag a component from the **Components** panel:

- onto a Hierarchy row adds it to that object;
- onto the Inspector adds it to the selected objects;
- onto an object in the viewport adds it to that object;
- onto empty viewport space creates a new object carrying the component.

Remove a component from its ☰ menu. Removing is undoable. Some components have object-aware defaults: a collider, for example, can be fitted to the selected mesh when you add it.

## Field metadata

These reflection attributes come from `becy_runtime::inspect`. They are plain data: a shipped game ignores them.

| Attribute | Effect |
|---|---|
| `@DisplayName("HP")` | Label shown instead of the field name. |
| `@Tooltip("…")` | Hover text. A `///` doc comment is used automatically when no tooltip is set. |
| `@InspectorRange::new(0.0, 100.0)` | Numeric range; values are clamped while editing. |
| `@InspectorRange::new(0.0, 100.0).step(1.0)` | Range with a drag step. |
| `@Slider` | Draw a slider instead of a drag field. Needs a range. |
| `@Hidden` | Hide the field in the Inspector. It is still saved and reflected. |
| `@ReadOnly` | Show the field but do not edit it. |
| `@Unit("m/s")` | Unit shown after the number. |
| `@LayerMask` | Show a `u32` as named collision-layer checkboxes. |
| `@Category("Regeneration")` | Group fields under a sub-heading inside the component. |
| `@ComponentCategory("Gameplay")` | Where the component appears in the component library. |
| `@AssetFilter("Texture")` | An asset field accepts assets of that kind. |

Component doc comments also become the library's one-line summary and full description. A field without a unit gets none; Becy does not guess.

Example:

```rust
use bevy::prelude::*;
use becy_runtime::inspect::{Category, ComponentCategory, DisplayName, InspectorRange, ReadOnly, Slider};

/// Hit points. The doc comment is the Inspector tooltip.
#[derive(Component, Reflect, Default)]
#[reflect(Component, Default, @ComponentCategory("Gameplay"))]
pub struct Health {
    #[reflect(@DisplayName("HP"), @InspectorRange::new(0.0, 500.0).step(1.0), @Slider)]
    pub current: f32,

    #[reflect(@InspectorRange::new(1.0, 500.0))]
    pub maximum: f32,

    #[reflect(@ReadOnly)]
    pub last_damage_source: Option<Entity>,

    #[reflect(@Category("Regeneration"))]
    pub regen_per_second: f32,
}
```

Register the type with the app so the Inspector can see it:

```rust
app.register_type::<Health>();
```

The project's `game` crate already registers its components. Editor extensions can register their own through the plugin API.

## Custom inspectors

A custom inspector replaces the default field UI for one type. Register it on the editor app:

```rust
use bevy_egui::egui;
use becy_editor::api::EditorAppExt;
use becy_editor::ui::reflect_ui::edit_default;

app.register_inspector::<Health>(|ui, health, cx, id| {
    let mut changed = ui
        .add(egui::Slider::new(&mut health.current, 0.0..=health.maximum).text("HP"))
        .changed();
    // Draw the normal fields below the custom control.
    changed |= edit_default(ui, health, cx, id);
    changed
});
```

The closure receives the concrete type even when the stored value is a dynamic reflection value. It returns `true` only when the user changed something.

Custom inspectors must not clamp or normalize data just because they draw it. That would edit the scene without a user action and can erase a prefab override. Return `true` only for a real edit.

## Component library

The **Components** tab lists every addable component. It is built from the type registry, not a hand-written list.

- Components are grouped by category. **Gameplay** comes first; engine categories are collapsed.
- Search matches the name, the category and the documentation.
- The detail pane shows the full doc comment and the type path.
- Actions: **Add to selected**, **Create object**, **Select all with it** and **Open source** (when the source index knows the type).
- Drag a component onto an object, the Inspector or the viewport.

Components are excluded from the library when they are editor plumbing, when they are resources (Bevy 0.20 registers resources as components), when they have no reflected default, or when they are not constructible by the Inspector. Resources belong in the **Resources** tab.

## Create objects from components

The Create menu has these built-in groups:

- **Empty**
- **3D Object:** Cube, Sphere, Plane, Cylinder, Capsule, Torus, Terrain
- **Light:** Point, Directional, Spot, Area
- **Camera**
- **Gameplay:** Spawn Point, Interactable, Pickup, Chest, Trigger Volume
- **Path:** Path, Closed Path
- **Physics, UI, Audio, Particles and Navigation** entries from their editor modules

The project can add entries through the plugin API. Prefabs and models from the asset database also appear in the Create menu, and **From Component** creates an object carrying any reflected component.

Every create action is one undo step and selects the new object.

## Prefabs

A prefab instance shows a prefab bar above its components. Overridden fields are blue and carry a margin bar. Added components show a `+`. Removed components are listed as struck through with **Restore**. The bar has the override list, **Apply All**, **Revert All**, **Edit Prefab** and **Unpack**.

The raw `PrefabInstance` and `PrefabLink` components are hidden from the component list. Use the prefab bar instead. See [prefabs.md](prefabs.md).

## Known limitations

- A component appears in the Inspector only when it is registered with the type registry and can be reflected. Components without a default value cannot be added by the Inspector.
- Engine-derived components are hidden unless **Engine** is ticked. They are not offered in Add Component.
- Resources are edited in the **Resources** tab, not the component library.
- A custom inspector runs while the panel draws. Keep it fast and do not mutate the world directly; use the returned change flag.
- Changing a component's Rust fields or type usually needs a rebuild and editor restart before the Inspector shows the new shape.
- The Inspector edits reflected fields. Data hidden behind private fields or custom serialization may show as a whole-value field or not at all.
- Component search is a name/category/doc filter, not a full-text search of the codebase. Use Search Everything's `#` mode for code text.

## Related

- [Scene editor](scene-editor.md)
- [Prefabs](prefabs.md)
- [Rust scripting](rust-scripting.md)
- [Assets and importing](assets-and-importing.md)
- [Editor overview](editor-overview.md)
- [README](../README.md)
