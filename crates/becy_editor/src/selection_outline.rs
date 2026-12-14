//! Selection outlines in the scene view.
//!
//! Every mesh of a selected object (its own and its children's, so models
//! and prefabs outline as a whole) gets an *outline proxy*: a child entity
//! drawing the same mesh with [`OutlineMaterial`], an inverted hull pushed
//! out a few pixels in screen space (`shaders/outline.wesl`). The active
//! object is outlined in the accent colour, other selected objects in a
//! dimmer tint, and the object under the cursor gets a thin neutral
//! pre-highlight so you can see what a click will pick.
//!
//! Proxies are editor-only: no `SceneObject` / `EditorId` (never saved,
//! never listed, ignored by picking), no shadows, and they exist only while
//! the editor camera is drawing.

use crate::state::*;
use crate::viewport::EditorCamera;
use becy_runtime::prelude::*;
use bevy::light::{NotShadowCaster, NotShadowReceiver};
use bevy::mesh::MeshVertexBufferLayoutRef;
use bevy::pbr::{MaterialPipeline, MaterialPipelineKey};
use bevy::prelude::*;
use bevy::render::render_resource::{
    AsBindGroup, Face, RenderPipelineDescriptor, ShaderType, SpecializedMeshPipelineError,
};
use std::collections::HashMap;

const OUTLINE_SHADER: &str = "embedded://becy_editor/shaders/outline.wesl";

#[derive(ShaderType, Clone, Copy, Debug, Default, PartialEq)]
pub struct OutlineParams {
    pub color: Vec4,
    /// x: width in physical pixels.
    pub params: Vec4,
}

#[derive(Asset, TypePath, AsBindGroup, Clone, Debug)]
pub struct OutlineMaterial {
    #[uniform(0)]
    pub params: OutlineParams,
}

impl Material for OutlineMaterial {
    fn vertex_shader() -> bevy::shader::ShaderRef {
        OUTLINE_SHADER.into()
    }
    fn fragment_shader() -> bevy::shader::ShaderRef {
        OUTLINE_SHADER.into()
    }
    /// Not in the depth prepass: there it would be drawn un-extruded by the
    /// standard prepass shader and hide the rim.
    fn enable_prepass() -> bool {
        false
    }
    fn enable_shadows() -> bool {
        false
    }
    /// Draw only back faces: the pushed-out hull shows as a rim around the
    /// object's silhouette.
    fn specialize(
        _: &MaterialPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _: &MeshVertexBufferLayoutRef,
        _: MaterialPipelineKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        descriptor.primitive.cull_mode = Some(Face::Front);
        Ok(())
    }
}

/// How an object is outlined.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OutlineKind {
    /// The active (primary) selection.
    Active,
    /// Other selected objects.
    Selected,
    /// Under the cursor (what a click would pick).
    Hover,
}

/// Marks a proxy and the mesh entity it outlines.
#[derive(Component, Clone, Copy, Debug)]
pub struct OutlineProxy {
    pub target: Entity,
    pub kind: OutlineKind,
}

/// The shared outline materials.
#[derive(Resource)]
pub struct OutlineMaterials {
    pub active: Handle<OutlineMaterial>,
    pub selected: Handle<OutlineMaterial>,
    pub hover: Handle<OutlineMaterial>,
}

/// The scene object under the cursor (set by the viewport each frame).
#[derive(Resource, Default, Clone, Copy, Debug, PartialEq)]
pub struct HoveredObject(pub Option<Entity>);

/// Outline style (colours and widths) — tuned for both themes.
pub fn params(kind: OutlineKind, scale: f32) -> OutlineParams {
    let (c, w) = match kind {
        OutlineKind::Active => (Vec4::new(1.0, 0.62, 0.22, 1.0), 2.5),
        OutlineKind::Selected => (Vec4::new(0.85, 0.52, 0.22, 1.0), 2.0),
        OutlineKind::Hover => (Vec4::new(0.85, 0.88, 0.95, 1.0), 1.25),
    };
    OutlineParams {
        color: c,
        params: Vec4::new(w * scale, 0.0, 0.0, 0.0),
    }
}

pub struct SelectionOutlinePlugin;

impl Plugin for SelectionOutlinePlugin {
    fn build(&self, app: &mut App) {
        bevy::asset::embedded_asset!(app, "shaders/outline.wesl");
        app.add_plugins(MaterialPlugin::<OutlineMaterial>::default())
            .init_resource::<HoveredObject>()
            .add_systems(Startup, setup_materials)
            .add_systems(
                PostUpdate,
                sync_outlines.before(bevy::transform::TransformSystems::Propagate),
            );
    }
}

fn setup_materials(
    mut commands: Commands,
    mut mats: ResMut<Assets<OutlineMaterial>>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
) {
    let scale = windows.single().map(|w| w.scale_factor()).unwrap_or(1.0);
    commands.insert_resource(OutlineMaterials {
        active: mats.add(OutlineMaterial {
            params: params(OutlineKind::Active, scale),
        }),
        selected: mats.add(OutlineMaterial {
            params: params(OutlineKind::Selected, scale),
        }),
        hover: mats.add(OutlineMaterial {
            params: params(OutlineKind::Hover, scale),
        }),
    });
}

/// The mesh entities that make up `root` (itself and its non-object
/// descendants, e.g. a model's meshes; child scene objects outline on their own).
fn meshes_of(world: &World, root: Entity, out: &mut Vec<Entity>) {
    if world.get::<Mesh3d>(root).is_some() && world.get::<OutlineProxy>(root).is_none() {
        out.push(root);
    }
    if let Some(children) = world.get::<Children>(root) {
        for c in children.iter() {
            if world.get::<SceneObject>(c).is_none() && world.get::<OutlineProxy>(c).is_none() {
                meshes_of(world, c, out);
            }
        }
    }
}

/// What should be outlined now: mesh entity → kind (selection wins over hover).
pub fn wanted_outlines(world: &World) -> HashMap<Entity, OutlineKind> {
    let mut want = HashMap::new();
    let editing = world.get_resource::<Selection>().is_some();
    if !editing {
        return want;
    }
    if let Some(h) = world.get_resource::<HoveredObject>().and_then(|h| h.0) {
        let mut v = Vec::new();
        meshes_of(world, h, &mut v);
        for m in v {
            want.insert(m, OutlineKind::Hover);
        }
    }
    let primary = primary_entity(world);
    for e in crate::state::selected_entities(world) {
        let kind = if Some(e) == primary {
            OutlineKind::Active
        } else {
            OutlineKind::Selected
        };
        let mut v = Vec::new();
        meshes_of(world, e, &mut v);
        for m in v {
            // Active beats Selected beats Hover.
            let entry = want.entry(m).or_insert(kind);
            if *entry == OutlineKind::Hover || kind == OutlineKind::Active {
                *entry = kind;
            }
        }
    }
    want
}

/// Keep one proxy per outlined mesh: spawn, restyle, follow mesh changes,
/// despawn when no longer wanted (or when the editor camera isn't drawing).
pub fn sync_outlines(world: &mut World) {
    let Some(mats) = world
        .get_resource::<OutlineMaterials>()
        .map(|m| (m.active.clone(), m.selected.clone(), m.hover.clone()))
    else {
        return;
    };
    let drawing = world
        .query_filtered::<&Camera, With<EditorCamera>>()
        .iter(world)
        .next()
        .is_some_and(|c| c.is_active);
    let want = if drawing {
        wanted_outlines(world)
    } else {
        HashMap::new()
    };
    let existing: Vec<(Entity, OutlineProxy)> = world
        .query::<(Entity, &OutlineProxy)>()
        .iter(world)
        .map(|(e, p)| (e, *p))
        .collect();
    let mut have: HashMap<Entity, (Entity, OutlineKind)> = HashMap::new();
    for (proxy, p) in existing {
        let keep = world.get_entity(p.target).is_ok()
            && want.contains_key(&p.target)
            && !have.contains_key(&p.target);
        if keep {
            have.insert(p.target, (proxy, p.kind));
        } else if let Ok(e) = world.get_entity_mut(proxy) {
            e.despawn();
        }
    }
    let mat_for = |k: OutlineKind| match k {
        OutlineKind::Active => mats.0.clone(),
        OutlineKind::Selected => mats.1.clone(),
        OutlineKind::Hover => mats.2.clone(),
    };
    for (target, kind) in want {
        let Some(mesh) = world.get::<Mesh3d>(target).map(|m| m.0.clone()) else {
            continue;
        };
        match have.get(&target) {
            Some((proxy, old)) => {
                let proxy = *proxy;
                if *old != kind {
                    world
                        .entity_mut(proxy)
                        .insert((MeshMaterial3d(mat_for(kind)), OutlineProxy { target, kind }));
                }
                if world.get::<Mesh3d>(proxy).is_some_and(|m| m.0 != mesh) {
                    world.entity_mut(proxy).insert(Mesh3d(mesh));
                }
            }
            None => {
                world.spawn((
                    Name::new("Selection Outline"),
                    OutlineProxy { target, kind },
                    Mesh3d(mesh),
                    MeshMaterial3d(mat_for(kind)),
                    Transform::IDENTITY,
                    Visibility::Inherited,
                    NotShadowCaster,
                    NotShadowReceiver,
                    crate::runtime_session::EditorOwned,
                    ChildOf(target),
                ));
            }
        }
    }
}

/// Is `e` an outline proxy (picking ignores them).
pub fn is_proxy(world: &World, e: Entity) -> bool {
    world.get::<OutlineProxy>(e).is_some()
}
