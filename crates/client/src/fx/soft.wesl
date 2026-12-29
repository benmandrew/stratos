// Particles: an unlit texture times the vertex colour, faded near the
// ground. The second UV's x is the height over which a quad fades; 0
// keeps it whole.

import bevy_pbr::render::{
    pbr_fragment::pbr_input_from_standard_material,
    pbr_types,
    pbr_functions::main_pass_post_lighting_processing,
    forward_io::{VertexOutput, FragmentOutput},
};
import client::lighting::lighting::{EnvParams, baked_at, air};

@group(constants::MATERIAL_BIND_GROUP) @binding(105) var<uniform> env: EnvParams;
@group(constants::MATERIAL_BIND_GROUP) @binding(106) var bake_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(107) var bake_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(108) var noise_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(109) var noise_sampler: sampler;

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
    let pbr_input = pbr_input_from_standard_material(in, is_front);
    var colour = pbr_input.material.base_color;
    let p = in.world_position.xyz;
    let baked = baked_at(env, bake_texture, bake_sampler, p);
    let soft = in.uv_b.x * env.misc.w;
    if soft > 0.0 {
        colour.a *= smoothstep(0.0, soft, p.y - env.grid.z - baked.ground);
    }
    // Air lies in front of smoke; light shines through it.
    let mode = pbr_input.material.flags & pbr_types::STANDARD_MATERIAL_FLAGS_ALPHA_MODE_RESERVED_BITS;
    if mode == pbr_types::STANDARD_MATERIAL_FLAGS_ALPHA_MODE_BLEND {
        colour = air(colour, env, baked, noise_texture, noise_sampler, p);
    }
    var out: FragmentOutput;
    out.color = main_pass_post_lighting_processing(pbr_input, colour);
    return out;
}
