//! Shader graphs: materials made from nodes instead of code.
//!
//! A `.shadergraph.ron` asset holds nodes (inputs such as UV, time, world
//! position, constants and textures; maths; noise; fresnel) wired into an
//! **Output** node (base colour, alpha, emissive). [`compile`] turns the graph
//! into a WESL fragment shader; each graph's shader is stored under a stable
//! id and selected per material through the pipeline key, so any number of
//! graphs coexist. Add [`ShaderGraphRef`] to an object to use one; saving the
//! graph (in the editor's graph view or on disk) recompiles it live.
//!
//! Shading is unlit (colour + emissive), like Unity's Unlit Graph.

use crate::{AssetManifest, AssetUuid};
use bevy::mesh::MeshVertexBufferLayoutRef;
use bevy::pbr::{MaterialPipeline, MaterialPipelineKey};
use bevy::prelude::*;
use bevy::render::render_resource::{
    AsBindGroup, RenderPipelineDescriptor, SpecializedMeshPipelineError,
};
use bevy::shader::ShaderRef;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

pub const SHADER_GRAPH_EXTENSION: &str = "shadergraph.ron";
/// Texture nodes a graph can use.
pub const MAX_TEXTURES: usize = 4;

/// What a node does.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum NodeKind {
    /// Inputs: Base Color (rgb or rgba), Alpha, Emissive.
    Output,
    Color([f32; 4]),
    Float(f32),
    Vector([f32; 3]),
    Time,
    Uv,
    WorldPosition,
    WorldNormal,
    ViewDirection,
    /// Brightness of edges (1 at grazing angles); input: power.
    Fresnel,
    /// Sample a texture at the input UV (default: the mesh UV).
    Texture(Option<AssetUuid>),
    /// Smooth value noise of the input (2D) times `scale`.
    Noise(f32),
    Add,
    Subtract,
    Multiply,
    Divide,
    /// a + (b - a) * t
    Lerp,
    Sin,
    Cos,
    Abs,
    Fract,
    OneMinus,
    Saturate,
    Power,
    Step,
    Smoothstep,
    Dot,
    Length,
    SplitX,
    SplitY,
    SplitZ,
    SplitW,
    /// x, y, z, w → vec4
    Combine,
}

impl NodeKind {
    pub fn label(&self) -> &'static str {
        match self {
            NodeKind::Output => "Output",
            NodeKind::Color(_) => "Color",
            NodeKind::Float(_) => "Float",
            NodeKind::Vector(_) => "Vector",
            NodeKind::Time => "Time",
            NodeKind::Uv => "UV",
            NodeKind::WorldPosition => "World Position",
            NodeKind::WorldNormal => "World Normal",
            NodeKind::ViewDirection => "View Direction",
            NodeKind::Fresnel => "Fresnel",
            NodeKind::Texture(_) => "Texture",
            NodeKind::Noise(_) => "Noise",
            NodeKind::Add => "Add",
            NodeKind::Subtract => "Subtract",
            NodeKind::Multiply => "Multiply",
            NodeKind::Divide => "Divide",
            NodeKind::Lerp => "Lerp",
            NodeKind::Sin => "Sin",
            NodeKind::Cos => "Cos",
            NodeKind::Abs => "Abs",
            NodeKind::Fract => "Fract",
            NodeKind::OneMinus => "One Minus",
            NodeKind::Saturate => "Saturate",
            NodeKind::Power => "Power",
            NodeKind::Step => "Step",
            NodeKind::Smoothstep => "Smoothstep",
            NodeKind::Dot => "Dot",
            NodeKind::Length => "Length",
            NodeKind::SplitX => "Split X",
            NodeKind::SplitY => "Split Y",
            NodeKind::SplitZ => "Split Z",
            NodeKind::SplitW => "Split W",
            NodeKind::Combine => "Combine",
        }
    }
    /// Input names (in order).
    pub fn inputs(&self) -> &'static [&'static str] {
        match self {
            NodeKind::Output => &["Base Color", "Alpha", "Emissive"],
            NodeKind::Fresnel => &["Power"],
            NodeKind::Texture(_) => &["UV"],
            NodeKind::Noise(_) => &["UV"],
            NodeKind::Add
            | NodeKind::Subtract
            | NodeKind::Multiply
            | NodeKind::Divide
            | NodeKind::Power
            | NodeKind::Step
            | NodeKind::Dot => &["A", "B"],
            NodeKind::Lerp => &["A", "B", "T"],
            NodeKind::Smoothstep => &["Edge 0", "Edge 1", "X"],
            NodeKind::Sin
            | NodeKind::Cos
            | NodeKind::Abs
            | NodeKind::Fract
            | NodeKind::OneMinus
            | NodeKind::Saturate
            | NodeKind::Length
            | NodeKind::SplitX
            | NodeKind::SplitY
            | NodeKind::SplitZ
            | NodeKind::SplitW => &["In"],
            NodeKind::Combine => &["X", "Y", "Z", "W"],
            _ => &[],
        }
    }
    pub fn has_output(&self) -> bool {
        !matches!(self, NodeKind::Output)
    }
    /// Every node kind, for the "add node" menu.
    pub fn palette() -> Vec<NodeKind> {
        vec![
            NodeKind::Color([1.0, 1.0, 1.0, 1.0]),
            NodeKind::Float(1.0),
            NodeKind::Vector([0.0, 0.0, 0.0]),
            NodeKind::Time,
            NodeKind::Uv,
            NodeKind::WorldPosition,
            NodeKind::WorldNormal,
            NodeKind::ViewDirection,
            NodeKind::Fresnel,
            NodeKind::Texture(None),
            NodeKind::Noise(8.0),
            NodeKind::Add,
            NodeKind::Subtract,
            NodeKind::Multiply,
            NodeKind::Divide,
            NodeKind::Lerp,
            NodeKind::Sin,
            NodeKind::Cos,
            NodeKind::Abs,
            NodeKind::Fract,
            NodeKind::OneMinus,
            NodeKind::Saturate,
            NodeKind::Power,
            NodeKind::Step,
            NodeKind::Smoothstep,
            NodeKind::Dot,
            NodeKind::Length,
            NodeKind::SplitX,
            NodeKind::SplitY,
            NodeKind::SplitZ,
            NodeKind::SplitW,
            NodeKind::Combine,
        ]
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GraphNode {
    pub id: u32,
    pub kind: NodeKind,
    /// Position in the graph view.
    pub pos: [f32; 2],
}

/// Output of `from` into input `input` of `to`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphLink {
    pub from: u32,
    pub to: u32,
    pub input: u8,
}

/// A shader graph asset (`.shadergraph.ron`).
#[derive(Asset, TypePath, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ShaderGraph {
    pub nodes: Vec<GraphNode>,
    pub links: Vec<GraphLink>,
}

impl Default for ShaderGraph {
    /// A starter graph: a colour scaled by fresnel glow.
    fn default() -> Self {
        Self {
            nodes: vec![
                GraphNode {
                    id: 0,
                    kind: NodeKind::Output,
                    pos: [420.0, 80.0],
                },
                GraphNode {
                    id: 1,
                    kind: NodeKind::Color([0.2, 0.6, 1.0, 1.0]),
                    pos: [40.0, 40.0],
                },
                GraphNode {
                    id: 2,
                    kind: NodeKind::Fresnel,
                    pos: [40.0, 160.0],
                },
                GraphNode {
                    id: 3,
                    kind: NodeKind::Multiply,
                    pos: [240.0, 160.0],
                },
            ],
            links: vec![
                GraphLink {
                    from: 1,
                    to: 0,
                    input: 0,
                },
                GraphLink {
                    from: 1,
                    to: 3,
                    input: 0,
                },
                GraphLink {
                    from: 2,
                    to: 3,
                    input: 1,
                },
                GraphLink {
                    from: 3,
                    to: 0,
                    input: 2,
                },
            ],
        }
    }
}

impl ShaderGraph {
    pub fn from_ron(text: &str) -> Result<Self, String> {
        ron::from_str(text).map_err(|e| e.to_string())
    }
    pub fn to_ron(&self) -> Result<String, String> {
        ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default())
            .map_err(|e| e.to_string())
    }
    pub fn node(&self, id: u32) -> Option<&GraphNode> {
        self.nodes.iter().find(|n| n.id == id)
    }
    pub fn next_id(&self) -> u32 {
        self.nodes.iter().map(|n| n.id + 1).max().unwrap_or(0)
    }
    /// Connect (replacing whatever fed that input). Refuses cycles.
    pub fn connect(&mut self, from: u32, to: u32, input: u8) -> Result<(), String> {
        if from == to || self.reaches(to, from) {
            return Err("that would make a loop".into());
        }
        self.links.retain(|l| !(l.to == to && l.input == input));
        self.links.push(GraphLink { from, to, input });
        Ok(())
    }
    /// Does data flow from `a` to `b`?
    fn reaches(&self, a: u32, b: u32) -> bool {
        let mut stack = vec![a];
        let mut seen = HashSet::new();
        while let Some(n) = stack.pop() {
            if n == b {
                return true;
            }
            if seen.insert(n) {
                stack.extend(self.links.iter().filter(|l| l.from == n).map(|l| l.to));
            }
        }
        false
    }
    pub fn remove_node(&mut self, id: u32) {
        self.nodes
            .retain(|n| n.id != id || n.kind == NodeKind::Output);
        self.links.retain(|l| {
            self.nodes.iter().any(|n| n.id == l.from) && self.nodes.iter().any(|n| n.id == l.to)
        });
    }
}

// ------------------------------------------------------------ compiler

/// A compiled graph: WESL source, texture slots in order, and whether it's transparent.
#[derive(Clone, Debug, PartialEq)]
pub struct CompiledGraph {
    pub source: String,
    pub textures: Vec<Option<AssetUuid>>,
    pub transparent: bool,
}

fn vec_ty(dim: u8) -> &'static str {
    match dim {
        1 => "f32",
        2 => "vec2<f32>",
        3 => "vec3<f32>",
        _ => "vec4<f32>",
    }
}

/// Convert an expression of dimension `from` to `to` (scalars broadcast,
/// vectors pad with 0 / alpha 1, or truncate).
fn convert(expr: &str, from: u8, to: u8) -> String {
    if from == to {
        return expr.to_string();
    }
    if from == 1 {
        return format!("{}({expr})", vec_ty(to));
    }
    let comps = ["x", "y", "z", "w"];
    match to {
        1 => format!("({expr}).x"),
        _ if to < from => format!("({expr}).{}", comps[..to as usize].concat()),
        _ => {
            let mut parts = vec![format!("({expr})")];
            for i in from..to {
                parts.push(if i == 3 { "1.0".into() } else { "0.0".into() });
            }
            format!("{}({})", vec_ty(to), parts.join(", "))
        }
    }
}

fn float(v: f32) -> String {
    let s = format!("{v:?}");
    if s.contains('.') || s.contains('e') {
        s
    } else {
        format!("{s}.0")
    }
}

/// Compile a graph to a WESL fragment shader.
pub fn compile(graph: &ShaderGraph) -> Result<CompiledGraph, String> {
    let output = graph
        .nodes
        .iter()
        .find(|n| n.kind == NodeKind::Output)
        .ok_or("the graph has no Output node")?;
    let mut lines: Vec<String> = Vec::new();
    let mut done: HashMap<u32, u8> = HashMap::new();
    let mut textures: Vec<Option<AssetUuid>> = Vec::new();
    let mut tex_slot: HashMap<u32, usize> = HashMap::new();
    let mut visiting: HashSet<u32> = HashSet::new();

    fn input_of(graph: &ShaderGraph, node: u32, input: u8) -> Option<u32> {
        graph
            .links
            .iter()
            .find(|l| l.to == node && l.input == input)
            .map(|l| l.from)
    }

    /// Value of an unconnected input.
    fn default_input(kind: &NodeKind, i: usize) -> (&'static str, u8) {
        match (kind, i) {
            (NodeKind::Fresnel, _) => ("2.0", 1),
            (NodeKind::Texture(_) | NodeKind::Noise(_), _) => ("in_uv", 2),
            (NodeKind::Multiply | NodeKind::Divide | NodeKind::Power, 1) => ("1.0", 1),
            (NodeKind::Lerp | NodeKind::Smoothstep, 1) => ("1.0", 1),
            (NodeKind::Lerp | NodeKind::Smoothstep, 2) => ("0.5", 1),
            (NodeKind::SplitX | NodeKind::SplitY | NodeKind::SplitZ | NodeKind::SplitW, _) => {
                ("vec4<f32>(0.0)", 4)
            }
            (NodeKind::Combine, 3) => ("1.0", 1),
            _ => ("0.0", 1),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit(
        graph: &ShaderGraph,
        id: u32,
        lines: &mut Vec<String>,
        done: &mut HashMap<u32, u8>,
        textures: &mut Vec<Option<AssetUuid>>,
        tex_slot: &mut HashMap<u32, usize>,
        visiting: &mut HashSet<u32>,
    ) -> Result<u8, String> {
        if let Some(d) = done.get(&id) {
            return Ok(*d);
        }
        if !visiting.insert(id) {
            return Err("the graph has a loop".into());
        }
        let node = graph.node(id).ok_or_else(|| format!("missing node {id}"))?;
        // Inputs (expression, dimension); defaults when unconnected.
        let mut args: Vec<(String, u8)> = Vec::new();
        for i in 0..node.kind.inputs().len() {
            args.push(match input_of(graph, id, i as u8) {
                Some(src) => {
                    let d = emit(graph, src, lines, done, textures, tex_slot, visiting)?;
                    (format!("n{src}"), d)
                }
                None => {
                    let (s, d) = default_input(&node.kind, i);
                    (s.to_string(), d)
                }
            });
        }
        let arg = |i: usize| -> Result<(String, u8), String> { Ok(args[i].clone()) };
        let name = format!("n{id}");
        let (expr, dim): (String, u8) = match &node.kind {
            NodeKind::Output => return Err("the Output node can't be an input".into()),
            NodeKind::Color(c) => (
                format!(
                    "vec4<f32>({}, {}, {}, {})",
                    float(c[0]),
                    float(c[1]),
                    float(c[2]),
                    float(c[3])
                ),
                4,
            ),
            NodeKind::Float(v) => (float(*v), 1),
            NodeKind::Vector(v) => (
                format!(
                    "vec3<f32>({}, {}, {})",
                    float(v[0]),
                    float(v[1]),
                    float(v[2])
                ),
                3,
            ),
            NodeKind::Time => ("globals.time".into(), 1),
            NodeKind::Uv => ("in_uv".into(), 2),
            NodeKind::WorldPosition => ("in.world_position.xyz".into(), 3),
            NodeKind::WorldNormal => ("in_normal".into(), 3),
            NodeKind::ViewDirection => (
                "normalize(view.world_position - in.world_position.xyz)".into(),
                3,
            ),
            NodeKind::Fresnel => {
                let (p, d) = arg(0)?;
                (
                    format!(
                        "pow(1.0 - abs(dot(in_normal, normalize(view.world_position - in.world_position.xyz))), {})",
                        convert(&p, d, 1)
                    ),
                    1,
                )
            }
            NodeKind::Texture(t) => {
                let slot = match tex_slot.get(&id) {
                    Some(s) => *s,
                    None => {
                        if textures.len() >= MAX_TEXTURES {
                            return Err(format!("at most {MAX_TEXTURES} texture nodes"));
                        }
                        textures.push(*t);
                        tex_slot.insert(id, textures.len() - 1);
                        textures.len() - 1
                    }
                };
                let (uv, d) = arg(0)?;
                (
                    format!(
                        "textureSample(tex{slot}, samp{slot}, {})",
                        convert(&uv, d, 2)
                    ),
                    4,
                )
            }
            NodeKind::Noise(scale) => {
                let (uv, d) = arg(0)?;
                (
                    format!("value_noise({} * {})", convert(&uv, d, 2), float(*scale)),
                    1,
                )
            }
            NodeKind::Add
            | NodeKind::Subtract
            | NodeKind::Multiply
            | NodeKind::Divide
            | NodeKind::Power
            | NodeKind::Step => {
                let (a, da) = arg(0)?;
                let (b, db) = arg(1)?;
                let d = da.max(db);
                let (a, b) = (convert(&a, da, d), convert(&b, db, d));
                let e = match node.kind {
                    NodeKind::Add => format!("{a} + {b}"),
                    NodeKind::Subtract => format!("{a} - {b}"),
                    NodeKind::Multiply => format!("{a} * {b}"),
                    NodeKind::Divide => format!("{a} / {b}"),
                    NodeKind::Power => format!("pow(max({a}, {}(0.0)), {b})", vec_ty(d)),
                    _ => format!("step({a}, {b})"),
                };
                (e, d)
            }
            NodeKind::Dot => {
                let (a, da) = arg(0)?;
                let (b, db) = arg(1)?;
                let d = da.max(db).max(2);
                (
                    format!("dot({}, {})", convert(&a, da, d), convert(&b, db, d)),
                    1,
                )
            }
            NodeKind::Lerp | NodeKind::Smoothstep => {
                let (a, da) = arg(0)?;
                let (b, db) = arg(1)?;
                let (t, dt) = arg(2)?;
                let d = da.max(db).max(dt);
                let f = if node.kind == NodeKind::Lerp {
                    "mix"
                } else {
                    "smoothstep"
                };
                (
                    format!(
                        "{f}({}, {}, {})",
                        convert(&a, da, d),
                        convert(&b, db, d),
                        convert(&t, dt, d)
                    ),
                    d,
                )
            }
            NodeKind::Sin
            | NodeKind::Cos
            | NodeKind::Abs
            | NodeKind::Fract
            | NodeKind::OneMinus
            | NodeKind::Saturate => {
                let (x, d) = arg(0)?;
                let e = match node.kind {
                    NodeKind::Sin => format!("sin({x})"),
                    NodeKind::Cos => format!("cos({x})"),
                    NodeKind::Abs => format!("abs({x})"),
                    NodeKind::Fract => format!("fract({x})"),
                    NodeKind::OneMinus => format!("{}(1.0) - {x}", vec_ty(d)),
                    _ => format!("clamp({x}, {}(0.0), {}(1.0))", vec_ty(d), vec_ty(d)),
                };
                (e, d)
            }
            NodeKind::Length => {
                let (x, d) = arg(0)?;
                let _ = d;
                (format!("length({x})"), 1)
            }
            NodeKind::SplitX | NodeKind::SplitY | NodeKind::SplitZ | NodeKind::SplitW => {
                let (x, d) = arg(0)?;
                let c = match node.kind {
                    NodeKind::SplitX => "x",
                    NodeKind::SplitY => "y",
                    NodeKind::SplitZ => "z",
                    _ => "w",
                };
                (format!("({}).{c}", convert(&x, d, 4)), 1)
            }
            NodeKind::Combine => {
                let mut parts = Vec::new();
                for i in 0..4 {
                    let (x, d) = arg(i)?;
                    parts.push(convert(&x, d, 1));
                }
                (format!("vec4<f32>({})", parts.join(", ")), 4)
            }
        };
        lines.push(format!("    let {name}: {} = {expr};", vec_ty(dim)));
        visiting.remove(&id);
        done.insert(id, dim);
        Ok(dim)
    }

    let mut out = |input: u8, default: (&str, u8), want: u8| -> Result<String, String> {
        match input_of(graph, output.id, input) {
            Some(src) => {
                let d = emit(
                    graph,
                    src,
                    &mut lines,
                    &mut done,
                    &mut textures,
                    &mut tex_slot,
                    &mut visiting,
                )?;
                Ok(convert(&format!("n{src}"), d, want))
            }
            None => Ok(convert(default.0, default.1, want)),
        }
    };
    let base = out(0, ("vec4<f32>(1.0)", 4), 4)?;
    let alpha_linked = input_of(graph, output.id, 1).is_some();
    let alpha = out(1, ("1.0", 1), 1)?;
    let emissive = out(2, ("vec3<f32>(0.0)", 3), 3)?;
    let mut src = String::from(
        "// Generated by Becy from a shader graph. Don't edit: edit the graph.\n\
         import bevy_pbr::render::forward_io::VertexOutput;\n\
         import bevy_pbr::render::mesh_view_bindings::{globals, view};\n\n",
    );
    for i in 0..MAX_TEXTURES {
        src.push_str(&format!("@group(constants::MATERIAL_BIND_GROUP) @binding({}) var tex{i}: texture_2d<f32>;\n@group(constants::MATERIAL_BIND_GROUP) @binding({}) var samp{i}: sampler;\n", i * 2, i * 2 + 1));
    }
    src.push_str(
        "\nfn hash2(p: vec2<f32>) -> f32 {\n    return fract(sin(dot(p, vec2<f32>(127.1, 311.7))) * 43758.5453);\n}\n\n\
         fn value_noise(p: vec2<f32>) -> f32 {\n    let i = floor(p);\n    let f = fract(p);\n    let u = f * f * (3.0 - 2.0 * f);\n    \
         return mix(mix(hash2(i), hash2(i + vec2<f32>(1.0, 0.0)), u.x), mix(hash2(i + vec2<f32>(0.0, 1.0)), hash2(i + vec2<f32>(1.0, 1.0)), u.x), u.y);\n}\n\n\
         @fragment\nfn fragment(in: VertexOutput) -> @location(0) vec4<f32> {\n    var in_uv = vec2<f32>(0.0);\n    @if(VERTEX_UVS_A) {\n        in_uv = in.uv;\n    }\n    \
         var in_normal = vec3<f32>(0.0, 1.0, 0.0);\n    @if(VERTEX_NORMALS) {\n        in_normal = normalize(in.world_normal);\n    }\n",
    );
    for l in &lines {
        src.push_str(l);
        src.push('\n');
    }
    src.push_str(&format!("    let base: vec4<f32> = {base};\n    let alpha: f32 = {alpha};\n    let emissive: vec3<f32> = {emissive};\n    return vec4<f32>(base.rgb + emissive, base.a * alpha);\n}}\n"));
    // Transparent when alpha is driven, or the base colour isn't opaque.
    let base_opaque = match input_of(graph, output.id, 0).and_then(|s| graph.node(s)) {
        Some(GraphNode {
            kind: NodeKind::Color(c),
            ..
        }) => c[3] >= 1.0,
        Some(_) => false,
        None => true,
    };
    Ok(CompiledGraph {
        source: src,
        textures,
        transparent: alpha_linked || !base_opaque,
    })
}

// ------------------------------------------------------------ runtime

/// Renders the object with a shader graph.
#[derive(Component, Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(Component, Default, Clone, @crate::inspect::ComponentCategory("Rendering"))]
pub struct ShaderGraphRef {
    #[reflect(@crate::AssetFilter(".shadergraph.ron"))]
    pub graph: Option<AssetUuid>,
}

/// The material of a compiled graph: up to four textures.
#[derive(Asset, TypePath, AsBindGroup, Clone, Debug)]
#[bind_group_data(GraphKey)]
pub struct GraphMaterial {
    #[texture(0)]
    #[sampler(1)]
    pub tex0: Option<Handle<Image>>,
    #[texture(2)]
    #[sampler(3)]
    pub tex1: Option<Handle<Image>>,
    #[texture(4)]
    #[sampler(5)]
    pub tex2: Option<Handle<Image>>,
    #[texture(6)]
    #[sampler(7)]
    pub tex3: Option<Handle<Image>>,
    /// Stable id of this graph's compiled shader.
    pub shader: u128,
    pub transparent: bool,
}

#[repr(C)]
#[derive(Eq, PartialEq, Hash, Copy, Clone)]
pub struct GraphKey {
    shader: u128,
}

impl From<&GraphMaterial> for GraphKey {
    fn from(m: &GraphMaterial) -> Self {
        Self { shader: m.shader }
    }
}

impl Material for GraphMaterial {
    fn fragment_shader() -> ShaderRef {
        ShaderRef::Default
    }
    fn specialize(
        _pipeline: &MaterialPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _layout: &MeshVertexBufferLayoutRef,
        key: MaterialPipelineKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        if let Some(fragment) = descriptor.fragment.as_mut() {
            fragment.shader = Handle::Uuid(
                uuid::Uuid::from_u128(key.bind_group_data.shader),
                std::marker::PhantomData,
            );
        }
        Ok(())
    }
    fn alpha_mode(&self) -> AlphaMode {
        if self.transparent {
            AlphaMode::Blend
        } else {
            AlphaMode::Opaque
        }
    }
}

/// The shader id of a graph asset (stable across runs).
pub fn shader_id(graph: AssetUuid) -> u128 {
    graph.uuid().as_u128() ^ 0x5348_4144_4552_4752_4150_4800_0000_0001
}

#[derive(Default, TypePath)]
struct ShaderGraphLoader;

impl bevy::asset::AssetLoader for ShaderGraphLoader {
    type Asset = ShaderGraph;
    type Settings = ();
    type Error = std::io::Error;
    async fn load(
        &self,
        reader: &mut dyn bevy::asset::io::Reader,
        _: &(),
        _: &mut bevy::asset::LoadContext<'_>,
    ) -> Result<ShaderGraph, std::io::Error> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        let text = std::str::from_utf8(&bytes)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        ShaderGraph::from_ron(text)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
    }
    fn extensions(&self) -> &[&str] {
        &[SHADER_GRAPH_EXTENSION]
    }
}

#[derive(Component)]
struct GraphSource(Handle<ShaderGraph>);

/// Last compile result per graph (errors are shown in the editor).
#[derive(Resource, Default, Debug)]
pub struct GraphStatus(pub HashMap<AssetUuid, Result<(), String>>);

/// Compile loaded graphs into shaders and give objects their material.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn apply_shader_graphs(
    mut commands: Commands,
    refs: Query<(
        Entity,
        Ref<ShaderGraphRef>,
        Option<&GraphSource>,
        Option<&MeshMaterial3d<GraphMaterial>>,
    )>,
    mut removed: RemovedComponents<ShaderGraphRef>,
    manifest: Res<AssetManifest>,
    server: Res<AssetServer>,
    graphs: Res<Assets<ShaderGraph>>,
    mut events: MessageReader<AssetEvent<ShaderGraph>>,
    mut shaders: ResMut<Assets<bevy::shader::Shader>>,
    mut materials: ResMut<Assets<GraphMaterial>>,
    mut status: ResMut<GraphStatus>,
    mut compiled: Local<HashMap<AssetUuid, (CompiledGraph, u128)>>,
) {
    let changed: HashSet<AssetId<ShaderGraph>> = events
        .read()
        .filter_map(|e| match e {
            AssetEvent::LoadedWithDependencies { id }
            | AssetEvent::Modified { id }
            | AssetEvent::Added { id } => Some(*id),
            _ => None,
        })
        .collect();
    for e in removed.read() {
        if let Ok(mut ec) = commands.get_entity(e) {
            ec.try_remove::<(
                MeshMaterial3d<GraphMaterial>,
                GraphSource,
                crate::material::CustomMaterial,
            )>();
        }
    }
    for (e, r, source, mat) in &refs {
        let Some(graph_id) = r.graph else {
            if source.is_some() {
                commands.entity(e).remove::<(
                    MeshMaterial3d<GraphMaterial>,
                    GraphSource,
                    crate::material::CustomMaterial,
                )>();
            }
            continue;
        };
        let Some(path) = manifest.path(graph_id) else {
            continue;
        };
        let handle = match source {
            Some(s) if !r.is_changed() => s.0.clone(),
            _ => {
                let h: Handle<ShaderGraph> = server.load(path.to_string());
                commands.entity(e).insert(GraphSource(h.clone()));
                h
            }
        };
        let fresh = changed.contains(&handle.id()) || r.is_changed() || mat.is_none();
        if !fresh {
            continue;
        }
        let Some(graph) = graphs.get(&handle) else {
            continue;
        };
        // Compile once per graph change.
        let entry = match compile(graph) {
            Ok(c) => {
                let id = shader_id(graph_id);
                if compiled.get(&graph_id).is_none_or(|(old, _)| *old != c) {
                    let _ = shaders.insert(
                        uuid::Uuid::from_u128(id),
                        bevy::shader::Shader::from_wesl(
                            c.source.clone(),
                            format!("shadergraph://{path}"),
                        ),
                    );
                    compiled.insert(graph_id, (c.clone(), id));
                }
                status.0.insert(graph_id, Ok(()));
                (c, id)
            }
            Err(err) => {
                if status.0.get(&graph_id) != Some(&Err(err.clone())) {
                    warn!("Shader graph {path}: {err}");
                }
                status.0.insert(graph_id, Err(err));
                continue;
            }
        };
        let (c, id) = entry;
        let tex = |i: usize| {
            c.textures
                .get(i)
                .copied()
                .flatten()
                .and_then(|t| manifest.path(t))
                .map(|p| server.load::<Image>(p.to_string()))
        };
        let material = GraphMaterial {
            tex0: tex(0),
            tex1: tex(1),
            tex2: tex(2),
            tex3: tex(3),
            shader: id,
            transparent: c.transparent,
        };
        match mat {
            Some(h) => {
                let _ = materials.insert(h.id(), material);
            }
            None => {
                commands
                    .entity(e)
                    .remove::<MeshMaterial3d<StandardMaterial>>()
                    .insert((
                        MeshMaterial3d(materials.add(material)),
                        crate::material::CustomMaterial,
                    ));
            }
        }
    }
}

pub(crate) fn plugin(app: &mut App) {
    app.register_type::<ShaderGraphRef>()
        .init_asset::<ShaderGraph>()
        .register_asset_loader(ShaderGraphLoader)
        .init_resource::<GraphStatus>();
    if app.is_plugin_added::<bevy::pbr::PbrPlugin>() {
        app.add_plugins(MaterialPlugin::<GraphMaterial>::default())
            .add_systems(PostUpdate, apply_shader_graphs);
    }
}
