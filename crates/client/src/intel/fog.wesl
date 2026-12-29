// The fog of war over the terrain. See intel.rs.
//
// The mask texture has one texel per 40 m visibility cell: red is 1 in
// vision, green is 1 on radar. Sampled bilinearly, the corners of cells
// show as 40 m steps. intel.rs blurs the mask with a 5 x 5 binomial
// kernel; here it is filtered again with a cubic B-spline, which rounds
// what is left of the steps into curves, and the smoothed value is then
// sharpened into an edge about one cell wide.

import bevy_pbr::render::{
    forward_io::{VertexOutput, FragmentOutput},
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::main_pass_post_lighting_processing,
};
import client::lighting::lighting::{EnvParams, baked_at, air};

struct FogParams {
    // Premultiplied linear colours in vision, on radar only, and with
    // neither.
    vision: vec4<f32>,
    radar: vec4<f32>,
    dark: vec4<f32>,
    // xy: scale from mesh UV to mask UV; zw: mask columns and rows.
    grid: vec4<f32>,
    // x, y: the smoothed mask turns from fog to clear between these.
    edge: vec4<f32>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(100) var<uniform> params: FogParams;
@group(constants::MATERIAL_BIND_GROUP) @binding(101) var mask_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(102) var mask_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(105) var<uniform> env: EnvParams;
@group(constants::MATERIAL_BIND_GROUP) @binding(106) var bake_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(107) var bake_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(108) var noise_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(109) var noise_sampler: sampler;

fn tap(uv: vec2<f32>) -> vec2<f32> {
    return textureSampleLevel(mask_texture, mask_sampler, uv, 0.0).rg;
}

// The mask under a cubic B-spline over 4 × 4 texels, from 4 bilinear
// taps, each placed between two texels so that its weights match the
// spline's (GPU Gems 2, chapter 20).
fn smooth_mask(uv: vec2<f32>) -> vec2<f32> {
    let size = params.grid.zw;
    let t = uv * size - 0.5;
    let i = floor(t);
    let f = t - i;
    let f2 = f * f;
    let f3 = f2 * f;
    let w0 = (1.0 - 3.0 * f + 3.0 * f2 - f3) / 6.0;
    let w1 = (4.0 - 6.0 * f2 + 3.0 * f3) / 6.0;
    let w2 = (1.0 + 3.0 * f + 3.0 * f2 - 3.0 * f3) / 6.0;
    let w3 = f3 / 6.0;
    let g0 = w0 + w1;
    let g1 = w2 + w3;
    let p0 = (i - 0.5 + w1 / g0) / size;
    let p1 = (i + 1.5 + w3 / g1) / size;
    let row0 = g0.x * tap(vec2(p0.x, p0.y)) + g1.x * tap(vec2(p1.x, p0.y));
    let row1 = g0.x * tap(vec2(p0.x, p1.y)) + g1.x * tap(vec2(p1.x, p1.y));
    return g0.y * row0 + g1.y * row1;
}

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
    let pbr_input = pbr_input_from_standard_material(in, is_front);
    let m = smooth_mask(in.uv * params.grid.xy);
    let e = smoothstep(vec2(params.edge.x), vec2(params.edge.y), m);
    let c = mix(mix(params.dark, params.radar, e.y), params.vision, e.x);
    // The material blends straight alpha.
    // The air lies in front of the fog too.
    let p = in.world_position.xyz;
    let baked = baked_at(env, bake_texture, bake_sampler, p);
    let colour = air(vec4(c.rgb / max(c.a, 1e-4), c.a), env, baked, noise_texture, noise_sampler, p);
    var out: FragmentOutput;
    out.color = main_pass_post_lighting_processing(pbr_input, colour);
    return out;
}
