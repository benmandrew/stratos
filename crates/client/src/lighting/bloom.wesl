// The steps of the bloom: see bloom.rs.

@group(0) @binding(0) var picture: texture_2d<f32>;
@group(0) @binding(1) var samp: sampler;
@group(0) @binding(2) var level: texture_2d<f32>;
@group(0) @binding(3) var out: texture_storage_2d<rgba16float, write>;

// How much of each level comes from the blurrier ones below it.
const SPREAD: f32 = 0.53;

fn tap(uv: vec2<f32>) -> vec3<f32> {
    return textureSampleLevel(picture, samp, uv, 0.0).rgb;
}

// A tap that counts for less the brighter it is, so that a lone bright
// pixel does not flicker as it moves.
fn calm(uv: vec2<f32>) -> vec4<f32> {
    let c = clamp(tap(uv), vec3(0.0), vec3(1000.0));
    return vec4(c, 1.0) / (1.0 + dot(c, vec3(0.2126, 0.7152, 0.0722)));
}

// Each texel is the mean of the 4 x 4 pixels under it, from 4 taps.
@compute @workgroup_size(8, 8)
fn first(@builtin(global_invocation_id) id: vec3<u32>) {
    let texel = 1.0 / vec2<f32>(textureDimensions(out));
    let uv = (vec2<f32>(id.xy) + 0.5) * texel;
    let d = texel * 0.25;
    let sum = calm(uv + d) + calm(uv - d) + calm(uv + vec2(d.x, -d.y)) + calm(uv + vec2(-d.x, d.y));
    textureStore(out, id.xy, vec4(sum.rgb / sum.w, 1.0));
}

@compute @workgroup_size(8, 8)
fn down(@builtin(global_invocation_id) id: vec3<u32>) {
    let texel = 1.0 / vec2<f32>(textureDimensions(out));
    let uv = (vec2<f32>(id.xy) + 0.5) * texel;
    let d = texel * 0.5;
    let corners = tap(uv + d) + tap(uv - d) + tap(uv + vec2(d.x, -d.y)) + tap(uv + vec2(-d.x, d.y));
    textureStore(out, id.xy, vec4(tap(uv) * 0.5 + corners * 0.125, 1.0));
}

// A 3 x 3 tent over the texels of `picture`.
fn tent(uv: vec2<f32>) -> vec3<f32> {
    let d = 1.0 / vec2<f32>(textureDimensions(picture));
    let e = vec2(d.x, -d.y);
    let x = vec2(d.x, 0.0);
    let y = vec2(0.0, d.y);
    return tap(uv) * 0.25
        + (tap(uv + x) + tap(uv - x) + tap(uv + y) + tap(uv - y)) * 0.125
        + (tap(uv + d) + tap(uv - d) + tap(uv + e) + tap(uv - e)) * 0.0625;
}

@compute @workgroup_size(8, 8)
fn up(@builtin(global_invocation_id) id: vec3<u32>) {
    let uv = (vec2<f32>(id.xy) + 0.5) / vec2<f32>(textureDimensions(out));
    let own = textureLoad(level, id.xy, 0).rgb;
    textureStore(out, id.xy, vec4(mix(own, tent(uv), SPREAD), 1.0));
}

@fragment
fn blend(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
    return vec4(tent(uv), 1.0);
}
