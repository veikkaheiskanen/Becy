// Becy particles: one material for both paths.
//
// * CPU particles (mode 0): the mesh already holds camera-facing quads in
//   world space, with colour and UVs; this shader only projects them.
// * CPU billboards (mode 2): quads at the particles' centres, turned to face
//   the camera that draws them (so every view, picture-in-picture included,
//   sees them facing it).
// * GPU particles (mode 1): the mesh holds one quad per particle slot (the
//   slot index in the vertex colour's red channel). Every particle is a pure
//   function of its index and the time: born at index / rate, reborn every
//   count / rate seconds with a new random seed. Nothing is simulated on the
//   CPU, so 100 000 particles cost one draw call.
//
// Soft particles: when the camera has a depth prepass, particles fade out
// where they meet opaque geometry (`soft` = fade distance in metres).

import bevy_pbr::render::forward_io::{Vertex, VertexOutput, decompress_vertex};
import bevy_pbr::render::mesh_functions;
import bevy_pbr::render::mesh_view_bindings::{globals, view};
import bevy_pbr::render::view_transformations::{position_world_to_clip, depth_ndc_to_view_z};

struct Params {
    // x: mode (0 CPU, 1 GPU), y: soft distance, z: start time, w: slot count
    mode_soft: vec4<f32>,
    // lifetime min/max, speed min/max
    life_speed: vec4<f32>,
    // size min/max, size multiplier at birth / at death
    size: vec4<f32>,
    // gravity (emitter space, m/s²), emission rate
    gravity_rate: vec4<f32>,
    // shape: kind (0 point, 1 sphere, 2 cone, 3 box, 4 circle), radius, cone angle (rad), unused
    shape: vec4<f32>,
    // box size (shape 3)
    shape_box: vec4<f32>,
    color_birth: vec4<f32>,
    color_death: vec4<f32>,
    // flipbook columns, rows, cycles per life, enabled
    flip: vec4<f32>,
    // constant velocity (emitter space)
    wind: vec4<f32>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(0) var<uniform> p: Params;
@group(constants::MATERIAL_BIND_GROUP) @binding(1) var tex: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(2) var tex_sampler: sampler;

fn hash(x: u32) -> u32 {
    var h = x;
    h ^= h >> 16u;
    h *= 0x7feb352du;
    h ^= h >> 15u;
    h *= 0x846ca68bu;
    h ^= h >> 16u;
    return h;
}

// Uniform random number in [0, 1) for a seed and a channel.
fn rand(seed: u32, channel: u32) -> f32 {
    return f32(hash(seed ^ (channel * 0x9e3779b9u)) & 0xffffffu) / 16777216.0;
}

fn random_unit(seed: u32) -> vec3<f32> {
    let z = rand(seed, 10u) * 2.0 - 1.0;
    let a = rand(seed, 11u) * 6.2831853;
    let r = sqrt(max(0.0, 1.0 - z * z));
    return vec3<f32>(r * cos(a), z, r * sin(a));
}

@vertex
fn vertex(vin: Vertex) -> VertexOutput {
    var out: VertexOutput;
    let v = decompress_vertex(vin, vin.instance_index);
    let world_from_local = mesh_functions::get_world_from_local(vin.instance_index);
    @if(VERTEX_UVS_A) {
        out.uv = v.uv;
    }
    if p.mode_soft.x > 1.5 {
        // CPU billboards: centre in the position, view-plane corner offset in
        // the normal; face this view's camera.
        var offset = vec2<f32>(0.0);
        @if(VERTEX_NORMALS) {
            offset = v.normal.xy;
        }
        let center = (world_from_local * vec4<f32>(v.position, 1.0)).xyz;
        let world = center + view.world_from_view[0].xyz * offset.x + view.world_from_view[1].xyz * offset.y;
        out.world_position = vec4<f32>(world, 1.0);
        out.position = position_world_to_clip(world);
        @if(VERTEX_COLORS) {
            out.color = v.color;
        }
        return out;
    }
    if p.mode_soft.x < 0.5 {
        // CPU path.
        out.world_position = mesh_functions::mesh_position_local_to_world(world_from_local, vec4<f32>(v.position, 1.0));
        out.position = position_world_to_clip(out.world_position.xyz);
        @if(VERTEX_COLORS) {
            out.color = v.color;
        }
        return out;
    }
    // GPU path.
    var index = 0.0;
    @if(VERTEX_COLORS) {
        index = v.color.r;
    }
    let rate = max(p.gravity_rate.w, 0.0001);
    let count = max(p.mode_soft.w, 1.0);
    let t = globals.time - p.mode_soft.z;
    let born = index / rate;
    let period = count / rate;
    let since = t - born;
    let cycle = floor(max(since, 0.0) / period);
    let age = since - cycle * period;
    let seed = hash(u32(index) * 7919u + u32(cycle) * 104729u + 1u);
    let life = mix(p.life_speed.x, p.life_speed.y, rand(seed, 1u));
    if since < 0.0 || age > life {
        out.position = vec4<f32>(0.0, 0.0, 2.0, 1.0); // not alive: clipped
        return out;
    }
    let f = clamp(age / max(life, 0.0001), 0.0, 1.0);
    // Start position and direction by shape.
    var start = vec3<f32>(0.0);
    var dir = random_unit(seed);
    let kind = u32(p.shape.x + 0.5);
    if kind == 1u {
        start = dir * p.shape.y * pow(rand(seed, 2u), 0.3333);
    } else if kind == 2u {
        let ang = rand(seed, 3u) * 6.2831853;
        let tilt = p.shape.z * sqrt(rand(seed, 4u));
        dir = vec3<f32>(sin(tilt) * cos(ang), cos(tilt), sin(tilt) * sin(ang));
        let rr = p.shape.y * sqrt(rand(seed, 5u));
        start = vec3<f32>(rr * cos(ang), 0.0, rr * sin(ang));
    } else if kind == 3u {
        start = (vec3<f32>(rand(seed, 6u), rand(seed, 7u), rand(seed, 8u)) - 0.5) * p.shape_box.xyz;
        dir = vec3<f32>(0.0, 1.0, 0.0);
    } else if kind == 4u {
        let ang = rand(seed, 9u) * 6.2831853;
        dir = vec3<f32>(cos(ang), 0.0, sin(ang));
        start = dir * p.shape.y;
    }
    let speed = mix(p.life_speed.z, p.life_speed.w, rand(seed, 12u));
    let local = start + (dir * speed + p.wind.xyz) * age + 0.5 * p.gravity_rate.xyz * age * age;
    let center = (world_from_local * vec4<f32>(local, 1.0)).xyz;
    let size = mix(p.size.x, p.size.y, rand(seed, 13u)) * mix(p.size.z, p.size.w, f);
    // Face the camera.
    let right = view.world_from_view[0].xyz;
    let up = view.world_from_view[1].xyz;
    var corner = vec2<f32>(0.0);
    @if(VERTEX_UVS_A) {
        corner = v.uv * 2.0 - 1.0;
    }
    let world = center + (right * corner.x - up * corner.y) * size * 0.5;
    out.world_position = vec4<f32>(world, 1.0);
    out.position = position_world_to_clip(world);
    @if(VERTEX_COLORS) {
        out.color = mix(p.color_birth, p.color_death, f);
    }
    @if(VERTEX_UVS_A) {
        if p.flip.w > 0.5 {
            let cols = max(p.flip.x, 1.0);
            let rows = max(p.flip.y, 1.0);
            let frames = cols * rows;
            let frame = floor(min(f, 0.9999) * p.flip.z * frames) % frames;
            let cell = vec2<f32>(frame % cols, floor(frame / cols));
            out.uv = (cell + v.uv) / vec2<f32>(cols, rows);
        }
    }
    return out;
}

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    var uv = vec2<f32>(0.5);
    @if(VERTEX_UVS_A) {
        uv = in.uv;
    }
    var color = textureSample(tex, tex_sampler, uv);
    @if(VERTEX_COLORS) {
        color *= in.color;
    }
    @if(DEPTH_PREPASS) {
        if p.mode_soft.y > 0.0 {
            let scene = depth_ndc_to_view_z(bevy_pbr::prepass::utils::prepass_depth(in.position, 0u));
            let here = depth_ndc_to_view_z(in.position.z);
            color.a *= clamp((here - scene) / p.mode_soft.y, 0.0, 1.0);
        }
    }
    return color;
}
