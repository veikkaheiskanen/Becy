# Materials and rendering

Becy renders with Bevy's PBR pipeline. An object can carry an inline material or point at a shared `.mat.ron` asset. The scene also stores its own environment (ambient light, sky, fog, exposure, bloom), and custom looks come from WESL shaders or the node-based shader graph.

Applies to Becy 1.0.0.

## Inline and shared materials

Every primitive created from the Create menu gets a `SimpleMaterial`: base colour, metallic, roughness, emissive colour and an unlit flag. This is the quick, per-object material.

A shared **Material** asset has more controls and can be reused by many objects. Use it when several objects should change together.

### Create a material

1. Select a folder in the **Asset Browser**.
2. Choose **New ▸ Material**. You can also right-click in the folder and choose **New Material**.
3. Becy writes a `.mat.ron` file and selects it in the **Asset Inspector**.
4. Edit the fields. Every change is undoable, applies to the loaded preview immediately, and is saved to the file. Editing an asset does not mark the scene dirty.

A minimal material file can omit every field it keeps at its default:

```ron
// assets/materials/RedMetal.mat.ron
(
    base_color: Srgba((red: 0.75, green: 0.18, blue: 0.12, alpha: 1.0)),
    metallic: 0.9,
    roughness: 0.25,
)
```

### Material fields

| Group | Fields |
|---|---|
| Surface | Base colour and texture, metallic, roughness, reflectance, alpha mode (Opaque, Mask, Blend, Add), double-sided, unlit, fog |
| Maps | Metallic-roughness map, normal map, flip normal-map Y, occlusion map |
| Emission | Emissive colour, strength, texture |
| Clearcoat | Clearcoat, clearcoat roughness (car paint, lacquer) |
| Transmission | Specular transmission, diffuse transmission, thickness, index of refraction (glass, water, leaves) |
| Parallax | Depth map, depth scale, layer count |
| Anisotropy | Strength and rotation (brushed metal, hair) |
| UV | Scale, offset, rotation in degrees |
| Physics | See [physics](physics.md) for the separate `.physmat.ron` asset |

Textures are referenced by asset UUID, so moving or renaming a texture file does not break the material. Use the asset picker on each texture field.

### Assign a material

- Drag the material from the Asset Browser onto an object in the Scene view or Hierarchy.
- Or add **Material Ref** to the object and choose the material in its picker.

A `MaterialRef` takes precedence over the object's inline `SimpleMaterial`. Remove the reference to fall back to the inline values; Becy does not overwrite the shared asset.

### Extract an inline material

Open the `SimpleMaterial` component's **☰** menu and choose **Extract to Material Asset**. Becy creates a material file from the current values and assigns it to the object. This is one undo step.

## Environment

Select nothing in the Hierarchy. The Inspector then shows the scene settings. Open the **Environment** section.

| Field | Effect |
|---|---|
| Ambient colour, Ambient brightness | Indirect light that reaches every surface |
| Background | Clear colour when `Sky` is `Color` |
| Sky | `Color` or `Atmosphere` (a physically based sky driven by the scene's directional light) |
| Sky lighting | Light the scene from the atmosphere (reflections and ambient light) |
| Fog | Off, or Linear / Exponential / Exponential Squared, with colour and optional sun glow |
| Tonemapping | None, Reinhard, ACES, AgX, TonyMcMapface or Blender Filmic |
| Exposure (EV100) | Higher is darker; the default matches Blender |
| Bloom | Glow around bright pixels; needs emissive surfaces or bright lights |

The scene view uses the environment when **Preview in Scene view** is on. Game cameras always use it. An atmosphere sky is bright: raise the exposure to about 13 for daylight.

**Reset** returns the environment to its defaults. Environment edits are undoable and are saved in the primary scene file.

## Lights

Use **Create ▸ Light** to add a **Point Light**, **Directional Light**, **Spot Light** or **Area Light**.

| Kind | Useful fields |
|---|---|
| Point | Colour, intensity in lumens, range in metres, shadows, source radius for softer shadows |
| Directional | Colour, illuminance, shadows. Rotate the object to set the sun direction |
| Spot | Colour, intensity, range, outer cone angle, inner cone angle, shadows, source radius |
| Area | Colour, intensity, range, width and height. Emits from the object's front face |

Select a light to see a temperature slider in the Inspector, with **Candle** (1900 K), **Tungsten** (3200 K) and **Day** (6500 K) presets. The colour changes only when you move the slider or press a preset.

Selected lights draw their reach in the Scene view: a range sphere for point lights, inner and outer cones for spot lights, the emitting rectangle for area lights, and parallel rays for the sun.

**Limitation:** area lights do not cast shadows. Bevy does not shadow rectangle lights.

## Cameras

**Create ▸ Camera** adds a game camera. The camera with the highest **Priority** is used in Play mode; the Play options can choose another.

| Field | Meaning |
|---|---|
| Field of view | Vertical field of view in degrees for a perspective camera |
| Priority | Higher wins when several cameras exist |
| Orthographic | Parallel projection |
| Ortho height | Visible height in world units for an orthographic camera |
| Near, Far | Clipping distances |

When a game camera is selected in Edit mode, the **Camera preview** shows its view as a picture-in-picture. Toggle it in the view menu (👁). The preview follows the game resolution's aspect ratio. Any game camera can be pinned.

The editor supports standard views (Perspective, Top, Bottom, Front, Back, Right, Left), orthographic axis views, view bookmarks and both align commands. These are editor views; they do not change the game camera.

## Custom shaders with WESL

Becy uses Bevy's WESL shader language. A custom shader is a Rust `Material` plus a `.wesl` file.

1. Open **Problems** and choose **New Rust Script…**.
2. Choose **Shader Material**, enter a name and create it.
3. Becy writes `src/scripts/<name>.rs` and `assets/shaders/<name>.wesl`.
4. The Rust component holds the shader parameters. Add it to an object from **Add Component ▸ Rendering**.
5. Edit and save the `.wesl` file. The shader reloads live, also during Play.

The component replaces the object's normal material while it is present. Removing it restores the normal material. The generated component includes one parameter to start with; add fields and pass them to the shader as uniforms.

## Shader graphs

A shader graph is an unlit material built from nodes. Use it for stylised surfaces, gradients, fresnel glows, scrolling textures and procedural effects without writing a shader.

1. In the **Asset Browser**, right-click and choose **New Shader Graph**. Becy creates a `.shadergraph.ron` asset and opens the node editor.
2. Right-click the canvas to add a node. Drag from a node's output dot to another node's input dot to connect. Right-click an input to disconnect it.
3. Every edit saves and recompiles at once. Errors appear at the top of the editor.
4. Select objects in the scene and choose **Use on selection**. This adds a **Shader Graph Ref** component pointing at the graph.

Node groups:

- **Inputs:** Color, Float, Vector, Time, UV, World Position, World Normal, View Direction, Fresnel, Texture (up to four per graph), Noise.
- **Math:** Add, Subtract, Multiply, Divide, Lerp, Sin, Cos, Abs, Fract, One Minus, Saturate, Power, Step, Smoothstep, Dot, Length.
- **Channels:** Split X/Y/Z/W and Combine.
- **Output:** Base Color, Alpha, Emissive.

The starter graph is a colour multiplied by a fresnel term into the emissive input. Undo and Redo work inside the graph editor.

**Limitations:** shader graphs are unlit. They do not replace standard lighting, shadows or PBR maps. For a lit custom material, use a WESL shader material instead.

## Project rendering settings

**Project Settings ▸ Rendering** sets the game window resolution, window mode, vsync, resizability and MSAA. These values apply when the game starts (or in the separate Play window). They are saved in `assets/project.ron`.

## Related

- [Assets and importing](assets-and-importing.md)
- [Scene editor](scene-editor.md)
- [Rust scripting](rust-scripting.md)
- [Physics](physics.md)
- [Debugging and profiling](debugging-and-profiling.md)
