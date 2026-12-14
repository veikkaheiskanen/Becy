//! Extensible import pipeline: an [`AssetImporter`] turns a file's bytes
//! into editor metadata, dependencies and an optional thumbnail. Imports run
//! on Bevy's async compute pool (see `pipeline.rs`), so importers must be
//! `Send + Sync` and must not touch the World.
//!
//! Note the split with Bevy's own `AssetLoader`s: Bevy loads assets *for
//! rendering/playing* (in the editor and in shipped games); importers extract
//! *editor knowledge* (dimensions, triangle counts, dependencies, previews).
//! Register custom importers with `ImporterRegistry::register`.

use super::db::{AssetKind, Classifier};
use becy_runtime::AssetUuid;
use bevy::prelude::*;
use bevy::reflect::TypeRegistryArc;
use std::any::TypeId;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

pub const THUMBNAIL_SIZE: u32 = 128;

pub struct ImportContext<'a> {
    pub rel_path: &'a str,
    pub abs_path: &'a Path,
    pub bytes: &'a [u8],
    pub settings: &'a BTreeMap<String, String>,
    /// For importers that need reflection (scenes/prefabs).
    pub registry: &'a TypeRegistryArc,
    pub asset_server: Option<&'a AssetServer>,
}

#[derive(Clone, Debug, Default)]
pub struct Thumbnail {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Clone, Debug, Default)]
pub struct ImportOutput {
    pub metadata: BTreeMap<String, String>,
    /// Paths relative to the asset's folder (as written in the file).
    pub dependency_paths: Vec<String>,
    /// Dependencies already known by id (e.g. scene asset references).
    pub dependency_uuids: Vec<AssetUuid>,
    pub thumbnail: Option<Thumbnail>,
}

impl ImportOutput {
    fn meta(&mut self, k: &str, v: impl ToString) -> &mut Self {
        self.metadata.insert(k.to_string(), v.to_string());
        self
    }
}

pub trait AssetImporter: Send + Sync + 'static {
    fn name(&self) -> &'static str;
    /// Bump to force re-import of assets imported by an older version.
    fn version(&self) -> u32 {
        1
    }
    /// Lower-case extensions without the dot; compound ones like `scn.ron` allowed.
    fn extensions(&self) -> &'static [&'static str];
    fn kind(&self, rel_path: &str) -> AssetKind;
    fn import(&self, ctx: &ImportContext) -> Result<ImportOutput, String>;
}

#[derive(Resource, Clone)]
pub struct ImporterRegistry {
    importers: Vec<Arc<dyn AssetImporter>>,
}

impl Default for ImporterRegistry {
    fn default() -> Self {
        let mut r = Self {
            importers: Vec::new(),
        };
        r.register(TextureImporter);
        r.register(ModelImporter);
        r.register(AudioImporter);
        r.register(SceneImporter);
        r.register(ShaderImporter);
        r.register(FontImporter);
        r.register(ScriptImporter);
        r.register(DataImporter);
        r.register(MaterialImporter);
        r.register(AnimationImporter);
        r
    }
}

impl ImporterRegistry {
    pub fn register(&mut self, importer: impl AssetImporter) {
        self.importers.push(Arc::new(importer));
    }
    /// Longest matching extension wins (`scn.ron` beats `ron`).
    pub fn for_path(&self, rel_path: &str) -> Arc<dyn AssetImporter> {
        let lower = rel_path.to_lowercase();
        let name = lower.rsplit('/').next().unwrap_or(&lower);
        self.importers
            .iter()
            .flat_map(|i| i.extensions().iter().map(move |e| (i, e)))
            .filter(|(_, e)| name.ends_with(&format!(".{e}")))
            .max_by_key(|(_, e)| e.len())
            .map(|(i, _)| i.clone())
            .unwrap_or_else(|| Arc::new(GenericImporter))
    }
    pub fn by_name(&self, name: &str) -> Option<Arc<dyn AssetImporter>> {
        self.importers.iter().find(|i| i.name() == name).cloned()
    }
    pub fn names(&self) -> Vec<&'static str> {
        self.importers.iter().map(|i| i.name()).collect()
    }
}

impl Classifier for ImporterRegistry {
    fn classify(&self, path: &str) -> (AssetKind, String, u32) {
        let i = self.for_path(path);
        (i.kind(path), i.name().to_string(), i.version())
    }
}

// =====================================================================
// Built-in importers
// =====================================================================

pub struct TextureImporter;

impl AssetImporter for TextureImporter {
    fn name(&self) -> &'static str {
        "texture"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["png", "jpg", "jpeg", "hdr", "tga", "bmp", "webp"]
    }
    fn kind(&self, _: &str) -> AssetKind {
        AssetKind::Texture
    }
    fn import(&self, ctx: &ImportContext) -> Result<ImportOutput, String> {
        let format =
            image::guess_format(ctx.bytes).map_err(|e| format!("unrecognised image: {e}"))?;
        let img = image::load_from_memory_with_format(ctx.bytes, format)
            .map_err(|e| format!("decode failed: {e}"))?;
        let mut out = ImportOutput::default();
        out.meta("width", img.width())
            .meta("height", img.height())
            .meta("format", format!("{format:?}"))
            .meta("color", format!("{:?}", img.color()));
        let thumb = img.thumbnail(THUMBNAIL_SIZE, THUMBNAIL_SIZE).to_rgba8();
        out.thumbnail = Some(Thumbnail {
            width: thumb.width(),
            height: thumb.height(),
            rgba: thumb.into_raw(),
        });
        Ok(out)
    }
}

pub struct ModelImporter;

impl AssetImporter for ModelImporter {
    fn name(&self) -> &'static str {
        "gltf"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["gltf", "glb"]
    }
    fn kind(&self, _: &str) -> AssetKind {
        AssetKind::Model
    }
    fn import(&self, ctx: &ImportContext) -> Result<ImportOutput, String> {
        let gltf = gltf::Gltf::from_slice(ctx.bytes).map_err(|e| format!("invalid glTF: {e}"))?;
        let doc = &gltf.document;
        let mut out = ImportOutput::default();
        let (mut prims, mut tris, mut verts) = (0usize, 0usize, 0usize);
        for mesh in doc.meshes() {
            for p in mesh.primitives() {
                prims += 1;
                let vcount = p
                    .get(&gltf::Semantic::Positions)
                    .map(|a| a.count())
                    .unwrap_or(0);
                verts += vcount;
                tris += p.indices().map(|a| a.count()).unwrap_or(vcount) / 3;
            }
        }
        let anims: Vec<String> = doc
            .animations()
            .enumerate()
            .map(|(i, a)| a.name().map(str::to_string).unwrap_or(format!("#{i}")))
            .collect();
        let scenes: Vec<String> = doc
            .scenes()
            .enumerate()
            .map(|(i, s)| s.name().map(str::to_string).unwrap_or(format!("Scene {i}")))
            .collect();
        out.meta("scenes", scenes.join(", "))
            .meta("nodes", doc.nodes().count())
            .meta("meshes", doc.meshes().count())
            .meta("primitives", prims)
            .meta("triangles", tris)
            .meta("vertices", verts)
            .meta("materials", doc.materials().count())
            .meta("textures", doc.textures().count())
            .meta("skins", doc.skins().count());
        if !anims.is_empty() {
            out.meta("animations", anims.join(", "));
        }
        for b in doc.buffers() {
            if let gltf::buffer::Source::Uri(uri) = b.source() {
                if !uri.starts_with("data:") {
                    out.dependency_paths.push(percent_decode(uri));
                }
            }
        }
        for img in doc.images() {
            if let gltf::image::Source::Uri { uri, .. } = img.source() {
                if !uri.starts_with("data:") {
                    out.dependency_paths.push(percent_decode(uri));
                }
            }
        }
        Ok(out)
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub struct AudioImporter;

impl AssetImporter for AudioImporter {
    fn name(&self) -> &'static str {
        "audio"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["wav", "ogg", "mp3", "flac"]
    }
    fn kind(&self, _: &str) -> AssetKind {
        AssetKind::Audio
    }
    fn import(&self, ctx: &ImportContext) -> Result<ImportOutput, String> {
        let mut out = ImportOutput::default();
        let ext = ctx.rel_path.rsplit('.').next().unwrap_or("").to_lowercase();
        match ext.as_str() {
            "wav" => {
                let r = hound::WavReader::new(std::io::Cursor::new(ctx.bytes))
                    .map_err(|e| format!("invalid WAV: {e}"))?;
                let spec = r.spec();
                let secs = r.duration() as f64 / spec.sample_rate as f64;
                out.meta("duration", format!("{secs:.2} s"))
                    .meta("channels", spec.channels)
                    .meta("sample_rate", format!("{} Hz", spec.sample_rate))
                    .meta("bits", spec.bits_per_sample);
                // Waveform thumbnail for the asset grid.
                if let Some(cols) = crate::audio_edit::waveform_of(r, 48) {
                    let (w, h) = (48u32, 32u32);
                    let mut rgba = vec![0u8; (w * h * 4) as usize];
                    for (x, (lo, hi)) in cols.iter().enumerate() {
                        let y0 = ((0.5 - hi * 0.48) * h as f32).clamp(0.0, h as f32 - 1.0) as u32;
                        let y1 = ((0.5 - lo * 0.48) * h as f32).clamp(0.0, h as f32 - 1.0) as u32;
                        for y in y0.min(h / 2)..=y1.max(h / 2) {
                            let i = ((y * w + x as u32) * 4) as usize;
                            rgba[i..i + 4].copy_from_slice(&[110, 190, 140, 255]);
                        }
                    }
                    out.thumbnail = Some(Thumbnail {
                        width: w,
                        height: h,
                        rgba,
                    });
                }
            }
            "ogg" => {
                if !ctx.bytes.starts_with(b"OggS") {
                    return Err("not an Ogg file (missing OggS header)".into());
                }
                out.meta("container", "Ogg");
            }
            "flac" => {
                if !ctx.bytes.starts_with(b"fLaC") {
                    return Err("not a FLAC file".into());
                }
                out.meta("container", "FLAC");
            }
            _ => {
                out.meta("container", ext.to_uppercase());
            }
        }
        Ok(out)
    }
}

pub struct SceneImporter;

/// Collect every [`AssetUuid`] referenced anywhere inside a reflected value.
pub fn collect_asset_refs(value: &dyn PartialReflect, out: &mut Vec<AssetUuid>) {
    use bevy::reflect::ReflectRef;
    if value.get_represented_type_info().map(|t| t.type_id()) == Some(TypeId::of::<AssetUuid>()) {
        if let Some(u) = value.try_downcast_ref::<AssetUuid>() {
            if !u.is_nil() {
                out.push(*u);
            }
            return;
        }
        if let ReflectRef::TupleStruct(t) = value.reflect_ref() {
            let a = t
                .field(0)
                .and_then(|v| v.try_downcast_ref::<u64>())
                .copied();
            let b = t
                .field(1)
                .and_then(|v| v.try_downcast_ref::<u64>())
                .copied();
            if let (Some(a), Some(b)) = (a, b) {
                if a != 0 || b != 0 {
                    out.push(AssetUuid(a, b));
                }
            }
        }
        return;
    }
    match value.reflect_ref() {
        ReflectRef::Struct(s) => (0..s.field_len())
            .filter_map(|i| s.field_at(i))
            .for_each(|f| collect_asset_refs(f, out)),
        ReflectRef::TupleStruct(s) => (0..s.field_len())
            .filter_map(|i| s.field(i))
            .for_each(|f| collect_asset_refs(f, out)),
        ReflectRef::Tuple(s) => (0..s.field_len())
            .filter_map(|i| s.field(i))
            .for_each(|f| collect_asset_refs(f, out)),
        ReflectRef::List(l) => l.iter().for_each(|f| collect_asset_refs(f, out)),
        ReflectRef::Array(l) => l.iter().for_each(|f| collect_asset_refs(f, out)),
        ReflectRef::Enum(e) => (0..e.field_len())
            .filter_map(|i| e.field_at(i))
            .for_each(|f| collect_asset_refs(f, out)),
        ReflectRef::Map(m) => m.iter().for_each(|(_, v)| collect_asset_refs(v, out)),
        _ => {}
    }
}

impl AssetImporter for SceneImporter {
    fn name(&self) -> &'static str {
        "scene"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["scn.ron", "scn"]
    }
    fn kind(&self, rel_path: &str) -> AssetKind {
        if rel_path.split('/').any(|c| c == "prefabs") {
            AssetKind::Prefab
        } else {
            AssetKind::Scene
        }
    }
    fn import(&self, ctx: &ImportContext) -> Result<ImportOutput, String> {
        let text = std::str::from_utf8(ctx.bytes).map_err(|_| "scene is not UTF-8")?;
        let server = ctx.asset_server.ok_or("no asset server")?;
        let registry = ctx.registry.read();
        let scene = becy_runtime::scene_io::parse_scene(text, &registry, server)?;
        let mut out = ImportOutput::default();
        let mut components: BTreeMap<String, usize> = BTreeMap::new();
        let mut roots = 0;
        let child_of = TypeId::of::<ChildOf>();
        for e in &scene.entities {
            let mut has_parent = false;
            for c in &e.components {
                let info = c.get_represented_type_info();
                if info.map(|t| t.type_id()) == Some(child_of) {
                    has_parent = true;
                }
                let name = info
                    .map(|t| t.type_path_table().short_path().to_string())
                    .unwrap_or_else(|| c.reflect_short_type_path().to_string());
                *components.entry(name).or_default() += 1;
                collect_asset_refs(c.as_ref(), &mut out.dependency_uuids);
            }
            roots += usize::from(!has_parent);
        }
        out.dependency_uuids.sort();
        out.dependency_uuids.dedup();
        let names: Vec<String> = scene
            .entities
            .iter()
            .flat_map(|e| e.components.iter())
            .filter_map(|c| c.try_downcast_ref::<Name>().map(|n| n.to_string()))
            .take(8)
            .collect();
        out.meta("entities", scene.entities.len())
            .meta("roots", roots);
        let common = [
            "SceneObject",
            "EditorId",
            "Name",
            "Transform",
            "Visibility",
            "ChildOf",
        ];
        let interesting: Vec<String> = components
            .iter()
            .filter(|(k, _)| !common.contains(&k.as_str()))
            .map(|(k, v)| format!("{k}×{v}"))
            .collect();
        if !interesting.is_empty() {
            out.meta("components", interesting.join(", "));
        }
        if !names.is_empty() {
            out.meta("objects", names.join(", "));
        }
        Ok(out)
    }
}

pub struct ShaderImporter;

impl AssetImporter for ShaderImporter {
    fn name(&self) -> &'static str {
        "shader"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["wgsl", "glsl", "vert", "frag"]
    }
    fn kind(&self, _: &str) -> AssetKind {
        AssetKind::Shader
    }
    fn import(&self, ctx: &ImportContext) -> Result<ImportOutput, String> {
        let text = std::str::from_utf8(ctx.bytes).map_err(|_| "shader is not UTF-8")?;
        let mut out = ImportOutput::default();
        let mut entries = Vec::new();
        let mut imports = Vec::new();
        let mut pending_stage: Option<&str> = None;
        for line in text.lines() {
            let l = line.trim();
            if let Some(rest) = l.strip_prefix("#import") {
                imports.push(rest.trim().to_string());
            }
            for stage in ["@vertex", "@fragment", "@compute"] {
                if l.contains(stage) {
                    pending_stage = Some(stage);
                }
            }
            if let (Some(stage), Some(idx)) = (pending_stage, l.find("fn ")) {
                let name: String = l[idx + 3..]
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect();
                entries.push(format!("{} {name}", &stage[1..]));
                pending_stage = None;
            }
        }
        out.meta("lines", text.lines().count());
        if !entries.is_empty() {
            out.meta("entry_points", entries.join(", "));
        }
        if !imports.is_empty() {
            out.meta("imports", imports.join(", "));
        }
        Ok(out)
    }
}

pub struct FontImporter;

impl AssetImporter for FontImporter {
    fn name(&self) -> &'static str {
        "font"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["ttf", "otf"]
    }
    fn kind(&self, _: &str) -> AssetKind {
        AssetKind::Font
    }
    fn import(&self, ctx: &ImportContext) -> Result<ImportOutput, String> {
        let magic = ctx.bytes.get(..4).ok_or("file too small")?;
        let kind = match magic {
            [0, 1, 0, 0] | b"true" => "TrueType",
            b"OTTO" => "OpenType (CFF)",
            b"ttcf" => "TrueType collection",
            _ => return Err("not a TrueType/OpenType font".into()),
        };
        let mut out = ImportOutput::default();
        out.meta("format", kind);
        Ok(out)
    }
}

pub struct ScriptImporter;

/// Very small Rust scanner: finds `#[derive(... Component ...)] struct X` and
/// friends, with line numbers (used for code ↔ entity navigation later).
pub fn scan_rust(text: &str) -> BTreeMap<String, Vec<(String, usize)>> {
    let mut found: BTreeMap<String, Vec<(String, usize)>> = BTreeMap::new();
    let mut derives = String::new();
    for (i, line) in text.lines().enumerate() {
        let l = line.trim();
        if l.starts_with("#[derive(") {
            derives.push_str(l);
            continue;
        }
        let decl = l.strip_prefix("pub ").unwrap_or(l);
        let decl = decl.strip_prefix("pub(crate) ").unwrap_or(decl);
        let item = decl
            .strip_prefix("struct ")
            .or_else(|| decl.strip_prefix("enum "));
        if let Some(rest) = item {
            let name: String = rest
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            for (marker, cat) in [
                ("Component", "components"),
                ("Resource", "resources"),
                ("Event", "events"),
                ("Message", "messages"),
                ("States", "states"),
            ] {
                if derives
                    .split(|c: char| !c.is_alphanumeric())
                    .any(|w| w == marker)
                {
                    found
                        .entry(cat.into())
                        .or_default()
                        .push((name.clone(), i + 1));
                }
            }
        }
        if decl.starts_with("impl Plugin for ") {
            let name: String = decl["impl Plugin for ".len()..]
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            found
                .entry("plugins".into())
                .or_default()
                .push((name, i + 1));
        }
        if !l.starts_with("#[") && !l.is_empty() {
            derives.clear();
        }
    }
    found
}

impl AssetImporter for ScriptImporter {
    fn name(&self) -> &'static str {
        "rust"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["rs"]
    }
    fn kind(&self, _: &str) -> AssetKind {
        AssetKind::Script
    }
    fn import(&self, ctx: &ImportContext) -> Result<ImportOutput, String> {
        let text = std::str::from_utf8(ctx.bytes).map_err(|_| "source is not UTF-8")?;
        let mut out = ImportOutput::default();
        out.meta("lines", text.lines().count());
        for (cat, items) in scan_rust(text) {
            out.meta(
                &cat,
                items
                    .iter()
                    .map(|(n, line)| format!("{n}:{line}"))
                    .collect::<Vec<_>>()
                    .join(", "),
            );
        }
        Ok(out)
    }
}

pub struct MaterialImporter;

impl AssetImporter for MaterialImporter {
    fn name(&self) -> &'static str {
        "material"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["mat.ron"]
    }
    fn kind(&self, _: &str) -> AssetKind {
        AssetKind::Material
    }
    fn import(&self, ctx: &ImportContext) -> Result<ImportOutput, String> {
        let text = std::str::from_utf8(ctx.bytes).map_err(|_| "material is not UTF-8")?;
        let m = becy_runtime::MaterialDesc::from_ron(text)?;
        let mut out = ImportOutput::default();
        let c = m.base_color.to_srgba();
        out.meta(
            "base_color",
            format!(
                "#{:02x}{:02x}{:02x}",
                (c.red * 255.0) as u8,
                (c.green * 255.0) as u8,
                (c.blue * 255.0) as u8
            ),
        )
        .meta("metallic", format!("{:.2}", m.metallic))
        .meta("roughness", format!("{:.2}", m.roughness))
        .meta("alpha", format!("{:?}", m.alpha))
        .meta("textures", m.textures().len());
        out.dependency_uuids = m.textures();
        // A swatch so materials have a thumbnail in the asset grid.
        let px = |v: f32| (v.clamp(0.0, 1.0) * 255.0) as u8;
        let mut rgba = Vec::with_capacity(32 * 32 * 4);
        for y in 0..32u32 {
            for x in 0..32u32 {
                // Simple lit-sphere look: brighten towards the top-left.
                let (dx, dy) = (x as f32 - 15.5, y as f32 - 15.5);
                let inside = dx * dx + dy * dy <= 15.5 * 15.5;
                let shade = 0.55
                    + 0.45
                        * (1.0 - ((dx + 8.0).powi(2) + (dy + 8.0).powi(2)).sqrt() / 32.0)
                            .clamp(0.0, 1.0);
                if inside {
                    rgba.extend_from_slice(&[
                        px(c.red * shade),
                        px(c.green * shade),
                        px(c.blue * shade),
                        255,
                    ]);
                } else {
                    rgba.extend_from_slice(&[0, 0, 0, 0]);
                }
            }
        }
        out.thumbnail = Some(Thumbnail {
            width: 32,
            height: 32,
            rgba,
        });
        Ok(out)
    }
}

pub struct AnimationImporter;

impl AssetImporter for AnimationImporter {
    fn name(&self) -> &'static str {
        "animation"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["anim.ron"]
    }
    fn kind(&self, _: &str) -> AssetKind {
        AssetKind::Animation
    }
    fn import(&self, ctx: &ImportContext) -> Result<ImportOutput, String> {
        let text = std::str::from_utf8(ctx.bytes).map_err(|_| "animation clip is not UTF-8")?;
        let clip = becy_runtime::animation::ClipDesc::from_ron(text)?;
        let mut out = ImportOutput::default();
        let keys: usize = clip.tracks.iter().map(|t| t.keys.len()).sum();
        out.meta("duration", format!("{:.2} s", clip.duration))
            .meta("tracks", clip.tracks.len())
            .meta("keys", keys)
            .meta("events", clip.events.len());
        Ok(out)
    }
}

pub struct DataImporter;

impl AssetImporter for DataImporter {
    fn name(&self) -> &'static str {
        "data"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["ron", "json", "toml", "txt", "md", "csv"]
    }
    fn kind(&self, _: &str) -> AssetKind {
        AssetKind::Data
    }
    fn import(&self, ctx: &ImportContext) -> Result<ImportOutput, String> {
        let text = std::str::from_utf8(ctx.bytes).map_err(|_| "not UTF-8 text")?;
        if ctx.rel_path.to_lowercase().ends_with(".ron") {
            ron::from_str::<ron::Value>(text).map_err(|e| format!("invalid RON: {e}"))?;
        }
        let mut out = ImportOutput::default();
        out.meta("lines", text.lines().count());
        Ok(out)
    }
}

/// Fallback for unknown file types.
pub struct GenericImporter;

impl AssetImporter for GenericImporter {
    fn name(&self) -> &'static str {
        "generic"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &[]
    }
    fn kind(&self, _: &str) -> AssetKind {
        AssetKind::Other
    }
    fn import(&self, _ctx: &ImportContext) -> Result<ImportOutput, String> {
        Ok(ImportOutput::default())
    }
}
