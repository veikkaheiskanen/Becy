# Assets and Importing

Becy keeps project assets in the `assets/` folder. An asset database scans that folder, assigns each file a stable id, imports metadata and previews, and keeps model and texture references working when files move. The **Assets** panel is the editor for that database.

Applies to Becy 1.0.0.

## Asset identity

A scene stores an asset id, not a file path, for each managed asset it references. The id lives in a sidecar file next to the asset:

```
assets/models/car.glb
assets/models/car.glb.becy
```

The sidecar is small RON:

```ron
(
    uuid: "14974d49-8e9c-4040-a568-51db0891a3d0",
    importer: "gltf",
    settings: {},
)
```

The extension is `.becy`, not `.meta`. Bevy's asset server uses `.meta` for its own loader settings, so Becy uses a different name. Do not edit or delete a sidecar by hand. If you move or copy an asset, move its sidecar with it.

`assets/asset_manifest.ron` maps ids to the current relative paths. The editor writes it after a rename, move or delete. The player reads it at startup. The file is sorted, so it is friendly to version control.

The database also writes Bevy loader settings when needed:

- `<texture>.meta` for texture import settings;
- `<model>.meta` for glTF import settings.

These files are read by Bevy in the editor and in the shipped game. Packages keep them.

## The Assets panel

The Assets panel has three scopes and several ways to find a file:

| Part | Use |
|---|---|
| **Favorites** | Assets you marked with the star. |
| **Recent** | Assets you used recently. |
| **Folder tree** | Browse the `assets/` tree. |
| **Breadcrumb** | Go back to a parent folder. |
| **Search** | Search names across all folders. The database also searches import metadata, so "triangles" or a component name can match. |
| **Type filter** | Show one asset kind. |
| **Sort** | Name, kind, size or modified, ascending or descending. |
| **Grid / List** | Grid has a thumbnail size slider. List shows more detail. |
| **File path + Import** | Copy a file into the current folder from a path. |
| **Rescan** | Scan the assets folder again. The file watcher normally does this automatically. |

Favorites, recent assets and scenes, view mode, sort and thumbnail size are saved in `Library/editor_prefs.ron`.

## Import files

Becy imports files in two ways:

1. Drag files from Finder, Explorer or a file manager onto the Assets panel. They copy into the current folder.
2. Type or paste a path in the toolbar's **File path…** field and click **Import**.

The recursive file watcher notices changes in `assets/` and scans after 250 ms of quiet. Events during a scan queue one follow-up scan. If the watcher cannot start, the panel shows a warning and **Rescan** still works. A changed asset that Bevy has loaded is reloaded.

Built-in importers:

| Importer | Extensions | Metadata and previews |
|---|---|---|
| texture | png, jpg, jpeg, hdr, tga, bmp, webp | Size, format, colour type and a thumbnail. |
| gltf | gltf, glb | Scenes, nodes, meshes, primitives, triangles, vertices, materials, textures, skins and animations. External buffers and images become dependencies. |
| audio | wav, ogg, mp3, flac | WAV duration, channels, sample rate and bits; container checks. WAV files get a waveform thumbnail. |
| scene | scn.ron, scn | Entities, roots, component counts, object names and every asset id the scene references. Files under a `prefabs` folder become prefabs. |
| shader | wgsl, glsl, vert, frag | Line count, entry points and `#import`s. |
| font | ttf, otf | Font format check. |
| rust | rs | Components, resources, events, messages, states and plugins, with line numbers. |
| data | ron, json, toml, txt, md, csv | RON syntax check; line count. |
| material | mat.ron | Base colour, metallic, roughness, alpha, texture count and a swatch. |
| animation | anim.ron | Duration, tracks, keys and events. |
| generic | anything else | File is listed; no metadata. |

Imports run on Bevy's async compute pool, four at a time. A file is reimported when its content hash, importer, importer version or settings change.

## Asset inspector

Select an asset to show its inspector. It has:

- a preview (3D model, prefab, scene, material sphere, texture or audio);
- the asset's UUID, importer and version, size, modified time and content hash;
- import status and an error message when the import failed;
- **Metadata** from the importer;
- **Dependencies** and **Used by** lists, with links to the other assets;
- import settings for textures and models;
- actions for the asset kind.

A broken import shows a red badge in the browser and an error in the Console. A missing dependency shows a warning badge and a **Missing** entry in the asset inspector.

## Import settings

### Textures

Open a texture and use **Import settings**:

| Setting | Values | Use |
|---|---|---|
| Color space | **sRGB (color)**, **Linear (data)** | sRGB for colour textures; Linear for normal, roughness, metallic, occlusion and mask maps. |
| Filter | **Linear**, **Nearest (pixel art)** | Nearest keeps pixel edges crisp. |
| Wrap | **Clamp**, **Repeat**, **Mirror** | How the texture repeats outside 0..1. |

Changing a setting writes the `.becy` sidecar, writes or removes the Bevy `.meta`, and reloads the texture. Materials update at once.

### Models

Open a `.glb` or `.gltf` and use **Import settings**:

- **Import cameras**
- **Import lights**
- **Import animations**
- **Nearest texture filtering (pixel art)**

Changing a setting writes the sidecar and the glTF `.meta`, then reloads the model.

Other importers have no settings UI in 1.0. Audio import settings are not available because Bevy's audio loader takes none.

## Use assets in a scene

| Action | Result |
|---|---|
| Drag a prefab or scene into the viewport | Instantiate it at the surface under the cursor, or on the ground plane. |
| Drag a model into the viewport | Create a `ModelInstance` object at the drop point. |
| Drag a texture onto an object | Assign it as the object's base-colour texture. |
| Drag a material onto an object | Assign the material. |
| Drag an audio asset into the viewport | Create an audio source at the drop point. |
| Drag an asset onto an Inspector asset field | Assign it to that field. |
| Double-click a scene | Open it. |
| Double-click a prefab or model | Place it in the scene. |
| Double-click a script, shader or data file | Open it in your code editor or the OS default app. |
| Right-click a scene | **Open scene**, **Open Additively**, **Place in scene**. |
| Right-click a prefab | **Edit Prefab**, **Create Variant**, **Place in scene**. |
| Right-click a texture | **Assign to selected object**. |

Placement is one undo step. Placing is blocked during Play; stop the game first.

## Rename, move, duplicate and delete

The asset database keeps ids stable when you use the editor:

- **Rename** (inline, F2, or the context menu) moves the sidecar with the file.
- Dragging an asset onto a folder moves it and its sidecar.
- Dragging a folder onto another folder moves the folder.
- **Duplicate** copies the file and creates a new id for the copy.
- **Delete** moves the file and its sidecar to `Library/Trash/<timestamp>/`, so it can be recovered from the file system.

If you rename or move a file outside Becy, the sidecar may stay behind. The database matches the file by content hash and keeps its id. If you copy a file together with its sidecar, the original keeps the id and the copy gets a new one. If you copy a file without the sidecar, it becomes a new asset.

Deleting an asset does not fix references in scenes. The Console warns when other assets reference it. Reassign or remove the reference, or restore the file from `Library/Trash`.

## Create assets

The Assets toolbar's **New** menu creates:

- Folder
- Scene
- Material
- Animation Clip

Right-click a folder to create those plus **Shader Graph** and **Physics Material**. New files use a unique name; an existing name gets a number suffix.

## Asset dependency graph

The scene importer finds asset references through reflection. The material importer finds its texture list. The asset inspector shows the result:

- **Dependencies** lists assets this asset needs, such as a model's textures.
- **Missing** lists paths that do not resolve to an asset.
- **Used by** lists assets that reference this one.

Dependencies are relative to the asset's folder. Moving an asset that other assets reference updates the manifest, but references that were written as file paths inside an external model may still need the model file and its images kept together.

## Known limitations

- Files outside `assets/` are not managed by the database. Becy does not import from an arbitrary folder unless you copy the file into `assets/`.
- Audio import settings do not exist: Bevy's audio loader does not accept them.
- The importer settings UI exists for textures and glTF models only. Other importers expose metadata but no settings.
- The undo stack covers scene edits, not file operations such as rename, move or delete. Keep backups or use version control.
- `Library/Trash` is a folder on disk, not an in-editor undo. There is no **Restore from Trash** button in 1.0.
- A copied sidecar for a new file is resolved as a new id; do not reuse a sidecar as a way to share an identity between two files.
- The database watches `assets/`; external build tools that rewrite many files at once can cause a burst of scans.

## Related

- [Project workflow](project-workflow.md)
- [Prefabs](prefabs.md)
- [Materials and rendering](materials-and-rendering.md)
- [Audio](audio.md)
- [Editor overview](editor-overview.md)
- [Troubleshooting](troubleshooting.md)
- [README](../README.md)
