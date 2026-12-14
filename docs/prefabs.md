# Prefabs

A prefab is a reusable object hierarchy saved as a scene file. You place instances of it in scenes and change each instance without duplicating the definition. Becy prefabs use reflection, so any reflected component can be overridden field by field.

Applies to Becy 1.0.0.

## Create a prefab

1. Build the object and its children in a scene.
2. Select the object that should be the prefab root.
3. Right-click it in the Hierarchy and choose **Create Prefab**.

Becy writes the subtree to `assets/prefabs/<Name>.scn.ron` and turns the selected object into an instance of that file. The menu action is one undo step for the object links; the file stays on disk if you undo.

A prefab file must have exactly one root object. Children are allowed. If you create a prefab from an object that is itself a prefab instance, the new prefab is a variant of the original.

## Place instances

Use one of these:

- Drag the prefab from Assets into the viewport. It is placed at the surface under the cursor, or on the ground plane.
- Double-click the prefab in Assets.
- Right-click the prefab and choose **Place in scene**.
- Use **Create ▸ Prefab** and pick the asset.

Each placement is one undo step. Placement is blocked during Play.

## Instance and override

An instance root carries a `PrefabInstance` component. Every object that comes from the prefab carries a `PrefabLink`, which points to the instance root and to the object's source id inside the prefab file. Objects you add under an instance have no link; they are marked as added.

When you change a field on an instance object, Becy stores an override instead of changing the prefab. The override addresses the source object, the component type path and a reflection path, and stores the new value as RON. This works for any reflected type.

The Inspector shows prefab state:

| Mark | Meaning |
|---|---|
| Blue label and margin bar | The field is overridden on this instance. |
| `+` on a component | The component was added to this instance only. |
| Struck-through component | The component was removed from this instance; **Restore** brings it back. |
| `+ added object` | The object exists only on this instance. |
| **Overrides (n)** | The list of field, component, object and reparent overrides. |

The prefab bar above the components has:

- the prefab asset link (click it to select the asset);
- **Overrides (n)**;
- **Apply All**;
- **Revert All**;
- **Edit Prefab**;
- **Unpack**.

Right-click a field for **Apply** or **Revert**. Use a component's ☰ menu for the same actions on the whole component.

## Apply and revert

| Action | Effect | Undo |
|---|---|---|
| **Apply** one field or component | Writes the value into the prefab file and updates every instance that does not override it. | No; it is a file change. |
| **Apply All** | Writes all of the instance's overrides into the prefab. | No; it is a file change. |
| **Revert** one field or component | Removes the override; the instance takes the prefab's value. | Yes. |
| **Revert All** | Removes all overrides and restores removed components and objects. The instance keeps its own position. | Yes. |
| **Unpack** | Turns the instance into ordinary scene objects. Nested instances become outermost instances. | Yes. |

Apply does not overwrite another instance's override. If the prefab says `maximum = 100` and instance B overrides `current = 150`, then changing the prefab to `maximum = 300` gives instance A `(current 100, maximum 300)` and instance B `(current 150, maximum 300)`.

## Edit in isolation

**Edit Prefab** opens the prefab file as the current document. A banner says **Editing prefab: <name>** and has **Back to <scene>**.

- The prefab must have exactly one root object. The banner warns when it does not.
- Save applies the file change to every instance.
- **Back to <scene>** saves through the normal unsaved-changes guard and returns to the scene.
- The prefab edit is a normal scene edit: hierarchy, Inspector, undo, assets and play controls work.

## Variants

A variant is a prefab whose root is an instance of another prefab. It inherits the base and can add or override values.

Create one in two ways:

1. Right-click the base prefab in Assets and choose **Create Variant**. Becy writes `<Base> Variant.scn.ron` next to it.
2. Right-click an instance in the Hierarchy and choose **Create Variant from Instance**. The instance keeps its link to the original, and the new prefab records its overrides.

Variants can be nested and can contain other prefabs. A cycle such as A containing B and B containing A is reported as an error and is not expanded.

## Nested prefabs

A prefab file can contain instances of other prefabs. Becy expands them when it loads the content and records the nested link chain.

- Editing a nested prefab instance updates the inner prefab, not the outer one.
- Apply on an object that comes from a nested prefab stores the value as an override on the nested instance inside the outer prefab.
- Unpack works one level at a time.
- Cycle detection stops recursive expansion.

## File layout

By convention, prefabs live in `assets/prefabs/`:

```
assets/
  prefabs/
    Enemy.scn.ron
    Enemy.scn.ron.becy
  scenes/
    Main.scn.ron
```

- A `.scn.ron` file under a folder named `prefabs` is classified as a Prefab asset. The same file elsewhere is a Scene asset; placing it still instantiates its objects.
- The `.becy` sidecar holds the asset id. Keep it with the file.
- `assets/asset_manifest.ron` maps the prefab id to its path. Instances reference the id, so a rename or move through Becy keeps the link.
- The scene file also contains the expanded instance entities. That means a scene still opens if the prefab file is missing, and the player can run it. Editing and syncing still need the prefab file.

The data model, from `becy_runtime::prefab`:

| Field | Meaning |
|---|---|
| `PrefabInstance { prefab, overrides, removed_components, removed_objects, reparented }` | On an instance root. `prefab` is the asset id. |
| `PropertyOverride { source, component, path, value }` | One field or component override. `path` is empty for a whole component. |
| `PrefabLink { instance, source, nested }` | On each object that mirrors a prefab object. |
| `PrefabDiff` | The computed overrides, removed items and reparents for the Inspector. |

Overrides use reflection paths such as `.current` or `.translation.x`. Structs and tuples recurse to fields. Enums and opaque values are overridden as a whole value. A list is overridden per element when its length is unchanged; a length change is a whole-list override. Reparenting inside an instance is an override.

## Propagation

When a prefab file changes on disk, Becy syncs every instance:

1. It recomputes each instance's overrides against the prefab version the editor saw last.
2. It rebuilds the instance in place from the new file plus the overrides.
3. Entity ids and `EditorId`s stay the same, so selection, undo and object references survive.

This happens for edits in prefab mode, edits in a text editor and changes pulled from version control. Instances are also synced when a scene opens and when a scene is saved. The player syncs instances when it loads a scene.

## Known limitations

- Applying to a prefab writes the file. File writes are not part of the scene undo stack.
- Prefab mode needs exactly one root object. Multiple roots show a warning.
- A prefab's expanded entities are copied into every scene that instances it. Large prefabs and many instances make scene files larger.
- If a prefab file is missing, the scene still opens with the last expanded copy, but editing and syncing the instance reports an error. Keep prefab files in version control with scenes.
- Override values are stored as RON. A type that cannot be serialized cannot be overridden reliably.
- Changing a prefab's object structure can leave overrides that no longer resolve. Review the Console after large prefab edits; the editor cannot guess intent.
- Prefab thumbnails are baked at one view. Use the preview for a closer look.

## Related

- [Scene editor](scene-editor.md)
- [Entities and components](entities-and-components.md)
- [Assets and importing](assets-and-importing.md)
- [Project workflow](project-workflow.md)
- [Rust scripting](rust-scripting.md)
- [README](../README.md)
