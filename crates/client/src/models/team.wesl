// The team material: a StandardMaterial whose base colour, team colour
// and normal come from the generated atlas. See models/material.rs.
//
// Mesh inputs (from models/mesh.rs):
// - uv: texture coordinates in tiles, box-projected, wrapping.
// - uv_b: x is the atlas layer plus the baked occlusion, 0 to 0.4 (see
//   lighting/occlusion.rs), y the glow in team colour.
// - color: the paint's shade, which StandardMaterial has already
//   multiplied into the base colour.
// - world_tangent: along U, for the normal map.

import bevy_pbr::render::{
    forward_io::{VertexOutput, FragmentOutput},
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing, calculate_tbn_mikktspace},
};
import client::lighting::lighting::{EnvParams, baked_at, openness_of, shade_surface, add_sky, air};

struct TeamParams {
    // Linear RGB team colour.
    team: vec4<f32>,
    // x: scorch, 0 for a live unit and 1 for a wreck.
    misc: vec4<f32>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(100) var<uniform> params: TeamParams;
@group(constants::MATERIAL_BIND_GROUP) @binding(101) var albedo_texture: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(102) var albedo_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(103) var normal_texture: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(104) var normal_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(105) var<uniform> env: EnvParams;
@group(constants::MATERIAL_BIND_GROUP) @binding(106) var bake_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(107) var bake_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(108) var noise_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(109) var noise_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(110) var sky_texture: texture_cube<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(111) var sky_sampler: sampler;

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
    var pbr_input = pbr_input_from_standard_material(in, is_front);
    let layer = i32(in.uv_b.x + 0.5);
    let tex = textureSample(albedo_texture, albedo_sampler, in.uv, layer);
    let shade = pbr_input.material.base_color.rgb;
    let scorch = params.misc.x;

    // Team colour where the mask says, keeping the texture's detail.
    let detail = tex.rgb;
    var colour = mix(shade * detail, params.team.rgb * detail, tex.a * (1.0 - scorch));
    // Wrecks: burnt dark, with lighter streaks where the plates were.
    colour = mix(colour, vec3(0.025, 0.022, 0.02) * (0.6 + 0.8 * detail), scorch * 0.92);
    pbr_input.material.base_color = vec4(colour, 1.0);
    pbr_input.material.emissive = vec4(params.team.rgb * in.uv_b.y * (1.0 - scorch), 1.0);

    let nt = textureSample(normal_texture, normal_sampler, in.uv, layer).xyz * 2.0 - 1.0;
    let tbn = calculate_tbn_mikktspace(in.world_normal, in.world_tangent);
    var n = normalize(tbn * nt);
    if !is_front {
        n = -n;
    }
    pbr_input.N = n;

    let p = in.world_position.xyz;
    let baked = baked_at(env, bake_texture, bake_sampler, p);
    pbr_input = shade_surface(pbr_input, env, baked, noise_texture, noise_sampler, openness_of(in.uv_b.x));

    var out: FragmentOutput;
    out.color = apply_pbr_lighting(pbr_input);
    out.color = add_sky(out.color, pbr_input, env, sky_texture, sky_sampler);
    out.color = air(out.color, env, baked, noise_texture, noise_sampler, p);
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}
