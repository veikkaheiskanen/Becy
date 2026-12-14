// Becy selection outline: an inverted hull. The mesh is drawn again with
// front faces culled, each vertex pushed out along its normal in screen
// space by a constant number of pixels, in a flat colour. Only the rim
// around the silhouette stays visible: a crisp outline at any distance.

import bevy_pbr::render::forward_io::{Vertex, VertexOutput, decompress_vertex};
import bevy_pbr::render::mesh_functions;
import bevy_pbr::render::mesh_view_bindings::view;
import bevy_pbr::render::view_transformations::position_world_to_clip;

struct Outline {
    color: vec4<f32>,
    // x: width in physical pixels
    params: vec4<f32>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(0) var<uniform> o: Outline;

@vertex
fn vertex(vin: Vertex) -> VertexOutput {
    var out: VertexOutput;
    let v = decompress_vertex(vin, vin.instance_index);
    let world_from_local = mesh_functions::get_world_from_local(vin.instance_index);
    let world = mesh_functions::mesh_position_local_to_world(world_from_local, vec4<f32>(v.position, 1.0));
    var clip = position_world_to_clip(world.xyz);
    @if(VERTEX_NORMALS) {
        let n = mesh_functions::mesh_normal_local_to_world(v.normal, vin.instance_index);
        let clip_n = (view.clip_from_world * vec4<f32>(n, 0.0)).xy;
        let len = length(clip_n);
        if len > 0.00001 {
            // Pixels → NDC (2 / viewport size), times w to undo the divide.
            clip = vec4<f32>(clip.xy + (clip_n / len) * o.params.x * 2.0 / view.viewport.zw * clip.w, clip.z, clip.w);
        }
    }
    out.position = clip;
    out.world_position = world;
    return out;
}

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    return o.color;
}
