// The terrain material: grass, dirt, rock and snow blended by height and
// slope over a StandardMaterial. See terrain.rs and terrain/texture.rs.
//
// Textures are projected from world position, so the mesh needs only
// positions and normals. Grass, dirt and snow are projected from above.
// Rock, which covers steep faces, is projected along all three axes and
// blended by the normal, so it does not smear down cliffs.
//
// Each layer is sampled at two scales. The fine scale fades out first,
// then the coarse, leaving the layer's base colour, so far views neither
// shimmer nor show the tiling. Kilometre-scale macro noise breaks up the
// colour and moves the layer boundaries at every distance. Layers and
// scales that do not show are not sampled.

import bevy_pbr::render::{
    mesh_view_bindings::view,
    forward_io::{VertexOutput, FragmentOutput},
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing},
};
import client::lighting::lighting::{EnvParams, baked_at, shade_surface, add_sky, air};

struct TerrainParams {
    // x: lowest height, y: height span, z: fine tile, w: coarse tile (m).
    heights: vec4<f32>,
    // x, y: fine detail fades out between these distances (m);
    // z, w: coarse detail likewise.
    fade: vec4<f32>,
    // x, y: macro tiles (m); z: snow line as a fraction of the span;
    // w: snow amount, lower on maps with little relief.
    shape: vec4<f32>,
    // As fractions of the span: x, y: dirt above the tree line starts and
    // is full; z, w: rock on high ground likewise.
    zones: vec4<f32>,
    // Linear base colours.
    grass: vec4<f32>,
    dirt: vec4<f32>,
    rock: vec4<f32>,
    snow: vec4<f32>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(100) var<uniform> params: TerrainParams;
@group(constants::MATERIAL_BIND_GROUP) @binding(101) var detail_texture: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(102) var detail_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(103) var normal_texture: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(104) var normal_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(105) var<uniform> env: EnvParams;
@group(constants::MATERIAL_BIND_GROUP) @binding(106) var bake_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(107) var bake_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(108) var noise_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(109) var noise_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(110) var sky_texture: texture_cube<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(111) var sky_sampler: sampler;

const GRASS: i32 = 0;
const DIRT: i32 = 1;
const ROCK: i32 = 2;
const SNOW: i32 = 3;
const MACRO: i32 = 4;

// A layer's sample: colour multiplier, height, and a normal perturbation
// in world space. With no detail it is white, middling and flat.
struct Detail {
    colour: vec3<f32>,
    height: f32,
    bump: vec3<f32>,
}

fn plain() -> Detail {
    return Detail(vec3(1.0), 0.5, vec3(0.0));
}

// Screen-space derivatives of the world position. Samples take explicit
// gradients so that layers with no weight can be skipped in branches.
struct Grad {
    x: vec3<f32>,
    y: vec3<f32>,
}

fn sample_detail(uv: vec2<f32>, gx: vec2<f32>, gy: vec2<f32>, layer: i32) -> vec4<f32> {
    let t = textureSampleGrad(detail_texture, detail_sampler, uv, layer, gx, gy);
    return vec4(t.rgb * 2.0, t.a);
}

fn sample_normal(uv: vec2<f32>, gx: vec2<f32>, gy: vec2<f32>, layer: i32) -> vec2<f32> {
    return textureSampleGrad(normal_texture, normal_sampler, uv, layer, gx, gy).xy * 2.0 - 1.0;
}

// Turns a point by the angle whose cosine and sine are `cs`.
fn turn(v: vec2<f32>, cs: vec2<f32>) -> vec2<f32> {
    return vec2(v.x * cs.x - v.y * cs.y, v.x * cs.y + v.y * cs.x);
}

// The coarse scale is turned, so neither scale's grid lines up with the
// other or with the map.
const COARSE_TURN: vec2<f32> = vec2(0.8, 0.6);

// Projected from above, at the fine and coarse scales, each weighted by
// its fade. A scale that has faded out is not sampled.
fn top(p: vec3<f32>, g: Grad, layer: i32, fine: f32, coarse: f32) -> Detail {
    var d = plain();
    var b = vec2(0.0);
    if fine > 0.0 {
        let s = 1.0 / params.heights.z;
        let uv = p.xz * s;
        let t = sample_detail(uv, g.x.xz * s, g.y.xz * s, layer);
        let n = sample_normal(uv, g.x.xz * s, g.y.xz * s, layer);
        d.colour = mix(vec3(1.0), t.rgb, fine);
        d.height += (t.a - 0.5) * fine * 0.6;
        // The normal's slope along (U, V); U is world x and V world z.
        // Tangent +Y runs against V.
        b = vec2(n.x, -n.y) * fine;
    }
    if coarse > 0.0 {
        let s = 1.0 / params.heights.w;
        let uv = turn(p.xz, COARSE_TURN) * s;
        let gx = turn(g.x.xz, COARSE_TURN) * s;
        let gy = turn(g.y.xz, COARSE_TURN) * s;
        let t = sample_detail(uv, gx, gy, layer);
        let n = sample_normal(uv, gx, gy, layer);
        d.colour *= mix(vec3(1.0), t.rgb, coarse);
        d.height += (t.a - 0.5) * coarse * 0.4;
        b += turn(vec2(n.x, -n.y), vec2(COARSE_TURN.x, -COARSE_TURN.y)) * coarse * 0.6;
    }
    d.bump = vec3(b.x, 0.0, b.y);
    return d;
}

// Rock, projected along x, y and z and blended by the normal. On the side
// projections V runs down the world, so strata lie level.
fn triplanar(p: vec3<f32>, g: Grad, n: vec3<f32>, tile: f32, strength: f32) -> Detail {
    var w = pow(abs(n), vec3(4.0));
    w = w / (w.x + w.y + w.z);
    let s = 1.0 / tile;
    let ux = vec2(p.z, -p.y) * s;
    let uy = p.xz * s;
    let uz = vec2(p.x, -p.y) * s;
    let gxx = vec2(g.x.z, -g.x.y) * s;
    let gxy = vec2(g.y.z, -g.y.y) * s;
    let gzx = vec2(g.x.x, -g.x.y) * s;
    let gzy = vec2(g.y.x, -g.y.y) * s;
    let dx = sample_detail(ux, gxx, gxy, ROCK);
    let dy = sample_detail(uy, g.x.xz * s, g.y.xz * s, ROCK);
    let dz = sample_detail(uz, gzx, gzy, ROCK);
    let nx = sample_normal(ux, gxx, gxy, ROCK);
    let ny = sample_normal(uy, g.x.xz * s, g.y.xz * s, ROCK);
    let nz = sample_normal(uz, gzx, gzy, ROCK);
    var d: Detail;
    let t = dx * w.x + dy * w.y + dz * w.z;
    d.colour = mix(vec3(1.0), t.rgb, strength);
    d.height = 0.5 + (t.a - 0.5) * strength;
    // Flip U on the faces where the projection is mirrored, so bumps
    // stay bumps.
    let bx = vec3(0.0, nx.y, -nx.x * sign(n.x));
    let by = vec3(ny.x, 0.0, -ny.y);
    let bz = vec3(nz.x * sign(n.z), nz.y, 0.0);
    d.bump = (bx * w.x + by * w.y + bz * w.z) * strength;
    return d;
}

// How much of a layer with weight `w` shows over what is below. Where w
// is middling, the layer's high texels show first, so edges follow the
// texture; w of 0 and 1 give 0 and 1 whatever the texture. `soft`
// widens the edge when detail has faded.
fn over(w: f32, h: f32, soft: f32) -> f32 {
    let f = w + (h - 0.5) * 2.0 * w * (1.0 - w);
    let e = mix(0.06, 0.3, soft);
    return smoothstep(0.5 - e, 0.5 + e, f);
}

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
    var pbr_input = pbr_input_from_standard_material(in, is_front);
    let p = in.world_position.xyz;
    let g = Grad(dpdx(p), dpdy(p));
    let n = normalize(in.world_normal);
    let dist = distance(view.world_position, p);
    let fine = 1.0 - smoothstep(params.fade.x, params.fade.y, dist);
    let coarse = 1.0 - smoothstep(params.fade.z, params.fade.w, dist);
    let soft = 1.0 - fine;

    // Two macro scales whose ratio is far from whole, turned against each
    // other, so their pattern never visibly repeats.
    let m = (textureSample(detail_texture, detail_sampler, p.xz / params.shape.x, MACRO).rgb
        + textureSample(detail_texture, detail_sampler, turn(p.xz, vec2(0.28, 0.96)) / params.shape.y, MACRO).rgb)
        * 0.5;

    let t = (p.y - params.heights.x) / params.heights.y;
    let up = n.y;

    // Dirt: in patches across the lowlands, on moderate slopes, and above
    // the tree line, below the snow.
    let patches = smoothstep(0.56, 0.68, m.x);
    let slope_dirt = 1.0 - smoothstep(0.93, 0.985, up);
    let alpine = smoothstep(params.zones.x, params.zones.y, t + (m.z - 0.5) * 0.06);
    let w_dirt = max(max(patches * 0.75, slope_dirt), alpine * 0.9);
    // Rock: on faces too steep to drive up (slope 0.5, up < 0.894), and
    // poking through high ground.
    let w_rock = max(1.0 - smoothstep(0.86, 0.92, up), smoothstep(params.zones.z, params.zones.w, t) * 0.55);
    // Snow: on the high ground, on all but the steepest faces.
    let line = params.shape.z + (m.z - 0.5) * 0.05;
    let w_snow = smoothstep(line, line + 0.03, t) * smoothstep(0.7, 0.85, up) * params.shape.w;

    // Only layers that show are sampled.
    let grass = top(p, g, GRASS, fine, coarse);
    var dirt = plain();
    if w_dirt > 0.0 {
        dirt = top(p, g, DIRT, fine, coarse);
    }
    var rock = plain();
    if w_rock > 0.0 && coarse > 0.0 {
        // The rock tile is about a third of the coarse one, so cliffs keep
        // their strata at a readable size; it fades with the coarse scale.
        rock = triplanar(p, g, n, params.heights.w * 0.35, coarse);
    }
    var snow = plain();
    if w_snow > 0.0 {
        snow = top(p, g, SNOW, fine, coarse);
    }

    let a_dirt = over(w_dirt, dirt.height, soft);
    let a_rock = over(w_rock, rock.height, soft);
    let a_snow = over(w_snow, snow.height, soft);

    var colour = params.grass.rgb * grass.colour;
    // Lowland grass a little darker and lusher, high grass drier.
    colour *= mix(vec3(0.85, 0.95, 0.85), vec3(1.1, 1.05, 0.9), smoothstep(0.1, 0.6, t));
    var bump = grass.bump;
    var roughness = 0.95;
    colour = mix(colour, params.dirt.rgb * dirt.colour, a_dirt);
    bump = mix(bump, dirt.bump, a_dirt);
    colour = mix(colour, params.rock.rgb * rock.colour, a_rock);
    bump = mix(bump, rock.bump, a_rock);
    colour = mix(colour, params.snow.rgb * snow.colour, a_snow);
    bump = mix(bump, snow.bump * 0.5, a_snow);
    roughness = mix(roughness, 0.7, a_snow);
    // Broad light and dark swathes, weaker on snow.
    colour *= mix(0.82 + 0.36 * m.y, 1.0, a_snow * 0.7);

    pbr_input.material.base_color = vec4(colour, 1.0);
    pbr_input.material.perceptual_roughness = roughness;
    var normal = normalize(n + bump * 0.6);
    if !is_front {
        normal = -normal;
    }
    pbr_input.N = normal;

    let baked = baked_at(env, bake_texture, bake_sampler, p);
    pbr_input = shade_surface(pbr_input, env, baked, noise_texture, noise_sampler, 1.0);

    var out: FragmentOutput;
    out.color = apply_pbr_lighting(pbr_input);
    out.color = add_sky(out.color, pbr_input, env, sky_texture, sky_sampler);
    out.color = air(out.color, env, baked, noise_texture, noise_sampler, p);
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}
