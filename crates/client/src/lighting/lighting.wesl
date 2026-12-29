// Light and air shared by every lit shader: see lighting/mod.rs.
//
// The functions take the bake and the cloud noise as arguments, since
// each material binds them in a group of its own.

import bevy_pbr::render::mesh_view_bindings::{view, globals};
import bevy_pbr::render::pbr_types::PbrInput;
import bevy_pbr::render::pbr_lighting::{EnvBRDFApprox, F_AB};

struct EnvParams {
    // xy: world metres to bake UV; z: height the bake's heights are
    // relative to.
    grid: vec4<f32>,
    // How much each shows, 0 to 1. x: terrain shadow; y: sky openness;
    // z: cloud shadow; w: occlusion baked into models.
    light: vec4<f32>,
    // Linear colour, and the most it may cover.
    haze: vec4<f32>,
    valley: vec4<f32>,
    // x: half a bake texel in UV along u, y: along v; z: how dark contact
    // patches are; w: whether particles fade near the ground.
    misc: vec4<f32>,
    // x: the sky's luminance where its cube map is 1, in cd/m2.
    sky: vec4<f32>,
}

// The bake at a point. Heights are above grid.z.
struct Baked {
    // Points below this height are in the terrain's shadow.
    shadow: f32,
    // The share of the sky the ground sees.
    openness: f32,
    // The top of the valley fog.
    fog_top: f32,
    ground: f32,
}

fn baked_at(env: EnvParams, bake: texture_2d<f32>, samp: sampler, p: vec3<f32>) -> Baked {
    let uv = vec2(p.x, -p.z) * env.grid.xy + env.misc.xy;
    let t = textureSampleLevel(bake, samp, uv, 0.0);
    return Baked(t.x, t.y, t.z, t.w);
}

// How far the camera is from what it looks at. camera.rs sets the near
// plane at NEAR_SHARE, a hundredth, of it.
fn focus_distance() -> f32 {
    return view.clip_from_view[3].z * 100.0;
}

// The clouds' shadow, 0 to 1. The offsets cross a whole number of tiles
// in the hour after which globals.time wraps, so they never jump.
fn cloud_cover(noise: texture_2d<f32>, samp: sampler, p: vec3<f32>) -> f32 {
    let hour = globals.time / 3600.0;
    let broad = textureSampleLevel(noise, samp, p.xz / 5200.0 + vec2(8.0, 3.0) * hour, 0.0).r;
    let fine = textureSampleLevel(noise, samp, p.zx / 1900.0 + vec2(5.0, 21.0) * hour, 0.0).r;
    return smoothstep(0.47, 0.68, broad * 0.72 + fine * 0.28);
}

// How much of the sun reaches a point past the terrain and the clouds.
fn sunlight(env: EnvParams, b: Baked, noise: texture_2d<f32>, samp: sampler, p: vec3<f32>) -> f32 {
    let above = p.y - env.grid.z - b.shadow;
    let lit = smoothstep(-5.0, 7.0, above);
    var cloud = 0.0;
    if env.light.z > 0.0 {
        cloud = cloud_cover(noise, samp, p) * mix(1.0, 0.7, smoothstep(2500.0, 9000.0, focus_distance()));
    }
    return mix(1.0, lit, env.light.x) * (1.0 - env.light.z * cloud);
}

// Sets a surface's sun and sky light. `occlusion` is 1 in the open and 0
// in a closed corner of its own model.
fn shade_surface(
    in: PbrInput, env: EnvParams, b: Baked, noise: texture_2d<f32>, samp: sampler, occlusion: f32,
) -> PbrInput {
    var pbr = in;
    let p = pbr.world_position.xyz;
    let own = mix(1.0, occlusion, env.light.w);
    // The sky opens up with height over the ground.
    let high = saturate((p.y - env.grid.z - b.ground) / 60.0);
    let open = mix(1.0, mix(b.openness, 1.0, high), env.light.y);
    // Creases also lose a little sun, or they vanish on lit faces.
    pbr.directional_shadow_factor = sunlight(env, b, noise, samp, p) * mix(1.0, own, 0.35);
    pbr.diffuse_occlusion *= own * open;
    pbr.specular_occlusion *= own * open;
    return pbr;
}

// The cube map's last mip: see lighting/sky.rs.
const SKY_MIPS: f32 = 5.0;

// Adds the light of the sky, and what the ground throws back, to a lit
// surface: diffuse light from the way it faces, and a reflection as sharp
// as it is smooth.
fn add_sky(
    lit: vec4<f32>, pbr: PbrInput, env: EnvParams, sky: texture_cube<f32>, samp: sampler,
) -> vec4<f32> {
    if env.sky.x == 0.0 {
        return lit;
    }
    let m = pbr.material;
    let base = m.base_color.rgb;
    let f0 = mix(0.16 * m.reflectance * m.reflectance, base, m.metallic);
    let n_dot_v = max(dot(pbr.N, pbr.V), 1e-4);
    let r = reflect(-pbr.V, pbr.N);
    // Cube maps are left-handed.
    let flip = vec3(1.0, 1.0, -1.0);
    let diffuse = textureSampleLevel(sky, samp, pbr.N * flip, SKY_MIPS).rgb;
    let sharp = textureSampleLevel(sky, samp, r * flip, m.perceptual_roughness * SKY_MIPS).rgb;
    let brdf = EnvBRDFApprox(f0, F_AB(m.perceptual_roughness, n_dot_v));
    let light = diffuse * base * (1.0 - m.metallic) * (1.0 - brdf) * pbr.diffuse_occlusion
        + sharp * brdf * pbr.specular_occlusion;
    return vec4(lit.rgb + light * env.sky.x * view.exposure, lit.a);
}

// Fog in the valleys, then haze with distance.
fn air(
    colour: vec4<f32>, env: EnvParams, b: Baked, noise: texture_2d<f32>, samp: sampler, p: vec3<f32>,
) -> vec4<f32> {
    let eye = view.world_position;
    let d = distance(eye, p);
    let focus = focus_distance();
    var c = colour.rgb;
    let deep = b.fog_top - (p.y - env.grid.z);
    if env.valley.a > 0.0 && deep > 0.0 {
        let slant = max(abs(eye.y - p.y) / max(d, 1.0), 0.25);
        let wisps = textureSampleLevel(noise, samp, p.xz / 2600.0 + vec2(4.0, 2.0) * globals.time / 3600.0, 0.0).r;
        let depth = deep / 26.0 * (0.35 + 1.3 * wisps) / slant;
        // Seen from far up, fog must not hide the map.
        let thick = env.valley.a * mix(1.0, 0.45, smoothstep(2500.0, 9000.0, focus));
        c = mix(c, env.valley.rgb, thick * (1.0 - exp(-depth)));
    }
    // Haze starts beyond what the camera looks at, so the middle of the
    // screen stays clear at every zoom.
    let beyond = max(d - focus, 0.0);
    c = mix(c, env.haze.rgb, env.haze.a * (1.0 - exp(-beyond / (0.45 * focus + 200.0))));
    return vec4(c, colour.a);
}

// What a model's occlusion leaves open, from its second UV's x: the
// texture layer, plus SPAN times the occlusion.
fn openness_of(layer: f32) -> f32 {
    return 1.0 - saturate((layer - floor(layer + 0.5)) / 0.4);
}
