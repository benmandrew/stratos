// Light and air shared by every lit shader: see lighting/mod.rs.
//
// The functions take the bake and the cloud noise as arguments, since
// each material binds them in a group of its own.

import bevy_pbr::render::mesh_view_bindings::{
    view, globals, lights, directional_shadow_textures, directional_shadow_textures_comparison_sampler,
};
import bevy_pbr::render::pbr_types::PbrInput;
import bevy_pbr::render::pbr_lighting::{
    EnvBRDFApprox, F_AB, LAYER_BASE, LightingInput, directional_light, perceptualRoughnessToRoughness,
};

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
    // x: the sky's luminance where its cube map is 1, in cd/m2; y: that of
    // an even light from everywhere; z: whether models cast shadows.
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

// How much of the sun gets past the models: 1 in the open. As Bevy's
// fetch_directional_shadow with the Hardware2x2 filter. Bevy's carries
// its other filters and soft shadows into every shader, which costs more
// than drawing the shadow maps.
fn map_shadow(p: vec3<f32>, normal: vec3<f32>) -> f32 {
    let light = &lights.directional_lights[0];
    let depth = -(view.view_from_world * vec4(p, 1.0)).z;
    let split = (*light).cascades[0].far_bound;
    if depth >= (*light).cascades[1].far_bound {
        return 1.0;
    }
    if depth >= split {
        return cascade_shadow(1u, p, normal);
    }
    let near = cascade_shadow(0u, p, normal);
    let start = split * (1.0 - (*light).cascades_overlap_proportion);
    if depth < start {
        return near;
    }
    return mix(near, cascade_shadow(1u, p, normal), (depth - start) / (split - start));
}

fn cascade_shadow(k: u32, p: vec3<f32>, normal: vec3<f32>) -> f32 {
    let light = &lights.directional_lights[0];
    let cascade = &(*light).cascades[k];
    let at = p + normal * (*light).shadow_normal_bias * (*cascade).texel_size
        + (*light).direction_to_light * (*light).shadow_depth_bias;
    // The sun's projection is orthographic, so w is 1.
    let ndc = ((*cascade).clip_from_world * vec4(at, 1.0)).xyz;
    if any(abs(ndc.xy) > vec2(1.0)) || ndc.z < 0.0 || ndc.z > 1.0 {
        return 1.0;
    }
    return textureSampleCompareLevel(
        directional_shadow_textures, directional_shadow_textures_comparison_sampler,
        ndc.xy * vec2(0.5, -0.5) + 0.5, i32((*light).depth_texture_base_index + k), ndc.z,
    );
}

// The cube map's last mip: see lighting/sky.rs.
const SKY_MIPS: f32 = 5.0;

// The light a surface sends to the eye, through the air: from the sun,
// from the sky and the ground's bounce, and its own glow. `occlusion` is
// 1 in the open and 0 in a closed corner of its own model.
fn light_surface(
    in: PbrInput, env: EnvParams, bake: texture_2d<f32>, bake_samp: sampler,
    noise: texture_2d<f32>, noise_samp: sampler, sky: texture_cube<f32>, sky_samp: sampler,
    occlusion: f32,
) -> vec4<f32> {
    let p = in.world_position.xyz;
    let b = baked_at(env, bake, bake_samp, p);
    let own = mix(1.0, occlusion, env.light.w);

    let m = in.material;
    let n_dot_v = max(dot(in.N, in.V), 1e-4);
    var surface: LightingInput;
    surface.layers[LAYER_BASE].N = in.N;
    surface.layers[LAYER_BASE].R = reflect(-in.V, in.N);
    surface.layers[LAYER_BASE].NdotV = n_dot_v;
    surface.layers[LAYER_BASE].perceptual_roughness = m.perceptual_roughness;
    surface.layers[LAYER_BASE].roughness = perceptualRoughnessToRoughness(m.perceptual_roughness);
    surface.P = p;
    surface.V = in.V;
    surface.diffuse_color = m.base_color.rgb * (1.0 - m.metallic);
    surface.metallic = m.metallic;
    surface.F0_dielectric = 0.16 * m.reflectance * m.reflectance;
    surface.F0_metallic = m.base_color.rgb;
    surface.F_ab = F_AB(m.perceptual_roughness, n_dot_v);

    // The sun is the only light, so Bevy's loops over lights are left out.
    var colour = m.emissive.rgb * mix(1.0, view.exposure, m.emissive.a);
    if dot(in.N, lights.directional_lights[0].direction_to_light) > 0.0 {
        var sun = sunlight(env, b, noise, noise_samp, p);
        if env.sky.z > 0.0 && sun > 0.0 {
            sun *= map_shadow(p, in.world_normal);
        }
        // Creases also lose a little sun, or they vanish on lit faces.
        sun *= mix(1.0, own, 0.35);
        colour += directional_light(0u, &surface, true) * sun * view.exposure;
    }

    // The sky opens up with height over the ground.
    let high = saturate((p.y - env.grid.z - b.ground) / 60.0);
    let open = mix(1.0, mix(b.openness, 1.0, high), env.light.y);
    colour += sky_light(&surface, env, sky, sky_samp) * own * open * view.exposure;
    return air(vec4(colour, m.base_color.a), env, b, noise, noise_samp, p);
}

// The sky's light, and what the ground throws back: diffuse light from
// the way the surface faces, and a reflection as sharp as it is smooth.
// Then the even light of env.sky.y.
fn sky_light(
    s: ptr<function, LightingInput>, env: EnvParams, sky: texture_cube<f32>, samp: sampler,
) -> vec3<f32> {
    let base = (*s).layers[LAYER_BASE];
    let f0 = mix((*s).F0_dielectric, (*s).F0_metallic, (*s).metallic);
    let brdf = EnvBRDFApprox(f0, (*s).F_ab);
    let matte = (*s).diffuse_color * (1.0 - brdf);
    // As Bevy's ambient_light.
    let dull = EnvBRDFApprox((*s).diffuse_color, F_AB(1.0, base.NdotV));
    var light = (dull + brdf * saturate(dot(f0, vec3(16.5)))) * env.sky.y;
    if env.sky.x > 0.0 {
        // Cube maps are left-handed.
        let flip = vec3(1.0, 1.0, -1.0);
        let diffuse = textureSampleLevel(sky, samp, base.N * flip, SKY_MIPS).rgb;
        let sharp = textureSampleLevel(sky, samp, base.R * flip, base.perceptual_roughness * SKY_MIPS).rgb;
        light += (diffuse * matte + sharp * brdf) * env.sky.x;
    }
    return light;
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
