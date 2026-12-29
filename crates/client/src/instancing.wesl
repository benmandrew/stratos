// Instanced units and lines: see instancing.rs.
//
// Each instance carries its previous and current position, heading,
// pitch and roll, and for turrets a pivot and turret yaw. The vertex
// stage interpolates them by globals.fraction:
//   world = T(position) · Ry(yaw) · Rz(pitch) · Rx(roll) · T(pivot)
//           · Ry(turret yaw) · vertex.
//
// Models are lit as models/team.wesl lights the team material. Icons are
// flat, faced to the camera at a constant size on screen, in the team
// colour times their vertex colour (white fill, black outline and marks).

import bevy_pbr::render::{
    mesh_view_bindings::view,
    mesh_types::MESH_FLAGS_SHADOW_RECEIVER_BIT,
    pbr_types,
    pbr_functions::{
        main_pass_post_lighting_processing, calculate_tbn_mikktspace,
        calculate_view,
    },
};
import client::lighting::lighting::{EnvParams, baked_at, openness_of, light_surface};

struct Globals {
    // Linear RGB team colours.
    team: array<vec4<f32>, 8>,
    // Interpolation fraction between the previous and current state.
    fraction: f32,
    // Physical pixels per logical pixel.
    px_scale: f32,
    pad: vec2<f32>,
}

struct BatchParams {
    // Models: 0 for live units, 1 for wrecks.
    scorch: f32,
    // Icons: height on screen in logical pixels.
    px: f32,
    // 0 for a mesh without a rig, 1 for wheels and tracks, 2 for legs.
    rig: u32,
    // The gait's dips in a cycle.
    dips: f32,
    // The gait's stride, duty, lift and bob.
    gait: vec4<f32>,
    // See models/rig.rs.
    joints: array<Joint, 24>,
}

// A leg's hip, knee and foot, with its phase in a.w and its side in b.w;
// a wheel's axle, with its radius in a.w; a track's texture scale in a.w.
struct Joint {
    a: vec4<f32>,
    b: vec4<f32>,
    c: vec4<f32>,
}

@group(2) @binding(100) var<uniform> globals: Globals;
@group(2) @binding(101) var albedo_texture: texture_2d_array<f32>;
@group(2) @binding(102) var albedo_sampler: sampler;
@group(2) @binding(103) var normal_texture: texture_2d_array<f32>;
@group(2) @binding(104) var normal_sampler: sampler;
@group(2) @binding(105) var<uniform> params: BatchParams;
@group(2) @binding(106) var<uniform> env: EnvParams;
@group(2) @binding(107) var bake_texture: texture_2d<f32>;
@group(2) @binding(108) var bake_sampler: sampler;
@group(2) @binding(109) var noise_texture: texture_2d<f32>;
@group(2) @binding(110) var noise_sampler: sampler;
@group(2) @binding(111) var sky_texture: texture_cube<f32>;
@group(2) @binding(112) var sky_sampler: sampler;

const TAU: f32 = 6.283185307179586;
const FRAC_PI_2: f32 = 1.5707963267948966;

// The angle t of the way from a to b, turning the shorter way.
fn lerp_angle(a: f32, b: f32, t: f32) -> f32 {
    let d = b - a;
    return a + (d - TAU * round(d / TAU)) * t;
}

// Rotation about +Y by a radians, as Quat::from_rotation_y.
fn rotate_y(v: vec3<f32>, a: f32) -> vec3<f32> {
    let c = cos(a);
    let s = sin(a);
    return vec3(c * v.x + s * v.z, v.y, c * v.z - s * v.x);
}

// Rotation by pitch about +Z, after roll about +X: an aircraft's
// attitude in its own frame, nose along +x.
fn tilt(v: vec3<f32>, roll: f32, pitch: f32) -> vec3<f32> {
    let cr = cos(roll);
    let sr = sin(roll);
    let r = vec3(v.x, cr * v.y - sr * v.z, sr * v.y + cr * v.z);
    let cp = cos(pitch);
    let sp = sin(pitch);
    return vec3(cp * r.x - sp * r.y, sp * r.x + cp * r.y, r.z);
}

fn team_colour(team: u32) -> vec3<f32> {
    return globals.team[min(team, 7u)].rgb;
}

fn is_orthographic() -> bool {
    return view.clip_from_view[3].w == 1.0;
}

// A StandardMaterial's defaults, as pbr_input_from_standard_material
// fills them for an opaque material with fog enabled.
fn material_input(frag_coord: vec4<f32>, world_position: vec4<f32>) -> pbr_types::PbrInput {
    var pbr = pbr_types::pbr_input_new();
    pbr.flags = MESH_FLAGS_SHADOW_RECEIVER_BIT;
    pbr.is_orthographic = is_orthographic();
    pbr.V = calculate_view(world_position, pbr.is_orthographic);
    pbr.frag_coord = frag_coord;
    pbr.world_position = world_position;
    pbr.material.flags = pbr_types::STANDARD_MATERIAL_FLAGS_FOG_ENABLED_BIT
        | pbr_types::STANDARD_MATERIAL_FLAGS_ALPHA_MODE_OPAQUE;
    return pbr;
}

struct ModelVertex {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) uv_b: vec2<f32>,
    @location(4) tangent: vec4<f32>,
    @location(5) color: vec4<f32>,
    // The vertex's joint, and its part: see models/rig.rs.
    @location(6) rig: vec2<f32>,
    // Previous position and yaw, current position and yaw, turret pivot
    // and previous turret yaw.
    @location(8) prev: vec4<f32>,
    @location(9) cur: vec4<f32>,
    // In a batch with a rig, the left side's motion before and after the
    // tick and the right side's, with the rest in turret_cur (the phase
    // before) and scale (the phase after).
    @location(10) pivot: vec4<f32>,
    @location(11) turret_cur: f32,
    @location(12) team: u32,
    @location(13) scale: f32,
    // Previous roll and pitch, then current, over a quarter turn.
    @location(14) attitude: vec4<f32>,
}

struct ModelOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) world_position: vec4<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) world_tangent: vec4<f32>,
    @location(3) uv: vec2<f32>,
    @location(4) uv_b: vec2<f32>,
    @location(5) color: vec4<f32>,
    @location(6) @interpolate(flat) team: vec3<f32>,
}

// A vertex moved by its joint, in the body's frame.
struct Posed {
    position: vec3<f32>,
    normal: vec3<f32>,
    tangent: vec3<f32>,
    uv: vec2<f32>,
}

const PART_THIGH: u32 = 1u;
const PART_SHIN: u32 = 2u;
const PART_FOOT: u32 = 3u;
const PART_WHEEL: u32 = 4u;
const PART_TRACK: u32 = 5u;

// v turned by the shortest turn from the direction of `a` to that of `b`,
// both of length 1 and not opposite.
fn turn_between(a: vec3<f32>, b: vec3<f32>, v: vec3<f32>) -> vec3<f32> {
    let axis = cross(a, b);
    let c = dot(a, b);
    return v * c + cross(axis, v) + axis * (dot(axis, v) / (1.0 + c));
}

// How far the body stands above its rest height: see Gait::bob_at.
fn bob_at(phase: f32, amp: f32) -> f32 {
    return -params.gait.w * amp * cos(params.dips * TAU * phase);
}

// The vertex as its joint moves it. As Rig::pose.
fn pose(v: ModelVertex, f: f32) -> Posed {
    var out = Posed(v.position, v.normal, v.tangent.xyz, v.uv);
    let part = u32(v.rig.y + 0.5);
    if params.rig == 0u || part == 0u {
        return out;
    }
    let joint = params.joints[u32(v.rig.x + 0.5)];
    let left = mix(v.pivot.x, v.pivot.y, f);
    let right = mix(v.pivot.z, v.pivot.w, f);
    let s = select(left, right, joint.b.w > 0.5);
    if part == PART_TRACK {
        out.uv.y += fract(s * joint.a.w);
        return out;
    }
    if part == PART_WHEEL {
        let a = -s / joint.a.w;
        let ca = cos(a);
        let sa = sin(a);
        let d = v.position - joint.a.xyz;
        out.position = joint.a.xyz + vec3(ca * d.x - sa * d.y, sa * d.x + ca * d.y, d.z);
        out.normal = vec3(ca * v.normal.x - sa * v.normal.y, sa * v.normal.x + ca * v.normal.y, v.normal.z);
        let t = v.tangent.xyz;
        out.tangent = vec3(ca * t.x - sa * t.y, sa * t.x + ca * t.y, t.z);
        return out;
    }

    // A leg. Where the foot is: planted and drawn back under the body, or
    // swinging forward.
    let phase = mix(v.turret_cur, v.scale, f);
    let amp = max(abs(left), abs(right));
    let duty = params.gait.y;
    let cycle = fract(phase + joint.a.w);
    var offset = vec3(0.0);
    if cycle < duty {
        offset.x = s * params.gait.x * (0.5 - cycle / duty);
    } else {
        let w = (cycle - duty) / (1.0 - duty);
        offset.x = s * params.gait.x * (w * w * (3.0 - 2.0 * w) - 0.5);
        offset.y = sin(w * 0.5 * TAU) * params.gait.z * amp;
    }
    // The body's bob is in the instance's height, a straight line through
    // the tick; take the same off the foot.
    offset.y -= mix(
        bob_at(v.turret_cur, max(abs(v.pivot.x), abs(v.pivot.z))),
        bob_at(v.scale, max(abs(v.pivot.y), abs(v.pivot.w))),
        f,
    );
    if part == PART_FOOT {
        out.position += offset;
        return out;
    }

    // The knee, from both bones' lengths and the way the leg bends.
    let hip = joint.a.xyz;
    let thigh = joint.b.xyz - hip;
    let shin = joint.c.xyz - joint.b.xyz;
    let l1 = length(thigh);
    let l2 = length(shin);
    let to = joint.c.xyz + offset - hip;
    let len = clamp(length(to), abs(l1 - l2) * 1.001 + 1e-4, (l1 + l2) * 0.999);
    let dir = normalize(to);
    let along = (l1 * l1 - l2 * l2 + len * len) / (2.0 * len);
    let up = sqrt(max(l1 * l1 - along * along, 0.0));
    let pole = normalize(thigh - dir * dot(thigh, dir));
    let knee = dir * along + pole * up;
    var origin = hip;
    var a = thigh / l1;
    var b = knee / l1;
    var base = hip;
    if part == PART_SHIN {
        origin = joint.b.xyz;
        a = shin / l2;
        b = normalize(dir * len - knee);
        base = hip + knee;
    }
    out.position = base + turn_between(a, b, v.position - origin);
    out.normal = turn_between(a, b, v.normal);
    out.tangent = turn_between(a, b, v.tangent.xyz);
    return out;
}

@vertex
fn model_vertex(vertex: ModelVertex) -> ModelOutput {
    let f = globals.fraction;
    var v = vertex;
    let posed = pose(vertex, f);
    v.position = posed.position;
    v.normal = posed.normal;
    v.uv = posed.uv;
    v.tangent = vec4(posed.tangent, vertex.tangent.w);
    if params.rig != 0u {
        // These held the motion.
        v.pivot = vec4(0.0);
        v.turret_cur = 0.0;
        v.scale = 1.0;
    }
    // A turret's recoil in centimetres: see Instance::recoiled.
    let recoil = max(v.scale - 1.0, 0.0);
    let recoil_prev = floor(recoil / 256.0);
    v.position.x -= mix(recoil_prev, recoil - recoil_prev * 256.0, f) * 0.01;
    let p = mix(v.prev.xyz, v.cur.xyz, f);
    let yaw = lerp_angle(v.prev.w, v.cur.w, f);
    let turret = lerp_angle(v.pivot.w, v.turret_cur, f);
    let att = mix(v.attitude.xy, v.attitude.zw, f) * FRAC_PI_2;
    let body = tilt(v.pivot.xyz + rotate_y(v.position, turret), att.x, att.y);
    let world = p + rotate_y(body, yaw);
    let normal = rotate_y(tilt(rotate_y(v.normal, turret), att.x, att.y), yaw);
    let tangent = rotate_y(tilt(rotate_y(v.tangent.xyz, turret), att.x, att.y), yaw);

    var out: ModelOutput;
    out.world_position = vec4(world, 1.0);
    out.position = view.clip_from_world * out.world_position;
    out.world_normal = normalize(normal);
    out.world_tangent = vec4(normalize(tangent), v.tangent.w);
    out.uv = v.uv;
    out.uv_b = v.uv_b;
    out.color = v.color;
    out.team = team_colour(v.team);
    return out;
}

@fragment
fn model_fragment(in: ModelOutput, @builtin(front_facing) is_front: bool) -> @location(0) vec4<f32> {
    var pbr = material_input(in.position, in.world_position);
    pbr.world_normal = in.world_normal;
    pbr.material.perceptual_roughness = 0.55;
    pbr.material.metallic = 0.25;
    pbr.material.reflectance = vec3(0.4);

    // As models/team.wesl.
    let layer = i32(in.uv_b.x + 0.5);
    let tex = textureSample(albedo_texture, albedo_sampler, in.uv, layer);
    let shade = in.color.rgb;
    let scorch = params.scorch;
    let detail = tex.rgb;
    var colour = mix(shade * detail, in.team * detail, tex.a * (1.0 - scorch));
    colour = mix(colour, vec3(0.025, 0.022, 0.02) * (0.6 + 0.8 * detail), scorch * 0.92);
    pbr.material.base_color = vec4(colour, 1.0);
    pbr.material.emissive = vec4(in.team * in.uv_b.y * (1.0 - scorch), 1.0);

    let nt = textureSample(normal_texture, normal_sampler, in.uv, layer).xyz * 2.0 - 1.0;
    let tbn = calculate_tbn_mikktspace(in.world_normal, in.world_tangent);
    var n = normalize(tbn * nt);
    if !is_front {
        n = -n;
    }
    pbr.N = n;

    let colour_out = light_surface(
        pbr, env, bake_texture, bake_sampler, noise_texture, noise_sampler, sky_texture, sky_sampler,
        openness_of(in.uv_b.x),
    );
    return main_pass_post_lighting_processing(pbr, colour_out);
}

struct IconVertex {
    @location(0) position: vec3<f32>,
    @location(5) color: vec4<f32>,
    @location(8) prev: vec4<f32>,
    @location(9) cur: vec4<f32>,
    @location(12) team: u32,
    @location(13) scale: f32,
}

struct IconOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) world_position: vec4<f32>,
    @location(1) @interpolate(flat) colour: vec3<f32>,
}

@vertex
fn icon_vertex(v: IconVertex) -> IconOutput {
    let p = mix(v.prev.xyz, v.cur.xyz, globals.fraction);
    let eye = view.world_position;
    // World size of one physical pixel at p.
    let ortho = is_orthographic();
    let depth = select(distance(eye, p), 1.0, ortho);
    let per_px = 2.0 * depth / (view.clip_from_view[1][1] * view.viewport.w);
    let size = params.px * v.scale * globals.px_scale * per_px;
    // Lift the icon towards the eye so hills do not clip it.
    let to_eye = select(normalize(eye - p), view.world_from_view[2].xyz, ortho);
    let centre = p + to_eye * size * 3.0;
    let world = centre + (view.world_from_view * vec4(v.position * size, 0.0)).xyz;

    var out: IconOutput;
    out.world_position = vec4(world, 1.0);
    out.position = view.clip_from_world * out.world_position;
    out.colour = team_colour(v.team) * v.color.rgb;
    return out;
}

@fragment
fn icon_fragment(in: IconOutput) -> @location(0) vec4<f32> {
    var pbr = material_input(in.position, in.world_position);
    pbr.material.base_color = vec4(in.colour, 1.0);
    return main_pass_post_lighting_processing(pbr, pbr.material.base_color);
}

// Contact patches: a grid from -1 to 1 in x and z, laid over the baked
// ground round the foot of a model and darkest under it.

struct ContactVertex {
    @location(0) position: vec3<f32>,
    @location(8) prev: vec4<f32>,
    @location(9) cur: vec4<f32>,
    // The foot's half extents and the margin it fades over.
    @location(10) foot: vec4<f32>,
    // How far to pull the patch out of the ground.
    @location(13) pull: f32,
}

struct ContactOutput {
    @builtin(position) position: vec4<f32>,
    // Metres from the foot's centre.
    @location(0) local: vec2<f32>,
    @location(1) @interpolate(flat) foot: vec3<f32>,
    @location(2) @interpolate(flat) strength: f32,
}

@vertex
fn contact_vertex(v: ContactVertex) -> ContactOutput {
    let p = mix(v.prev.xyz, v.cur.xyz, globals.fraction);
    let yaw = lerp_angle(v.prev.w, v.cur.w, globals.fraction);
    let local = v.position.xz * (v.foot.xy + v.foot.z);
    var world = p + rotate_y(vec3(local.x, 0.0, local.y), yaw);
    // The bake has a texel per vertex of the terrain's mesh, so this is
    // the ground as drawn.
    let under = env.grid.z + baked_at(env, bake_texture, bake_sampler, p).ground;
    world.y = env.grid.z + baked_at(env, bake_texture, bake_sampler, world).ground;
    // Pull it towards the eye, in place on the screen, out of the ground.
    let to_eye = view.world_position - world;
    let d = length(to_eye);
    world += to_eye / d * min(v.pull * (0.6 + 0.004 * d), 0.5 * d);

    var out: ContactOutput;
    out.position = view.clip_from_world * vec4(world, 1.0);
    out.local = local;
    out.foot = v.foot.xyz;
    out.strength = env.misc.z * (1.0 - smoothstep(3.0, 12.0, p.y - under));
    if out.strength == 0.0 {
        // Too high up to darken the ground: draw nothing.
        out.position = vec4(0.0, 0.0, 0.0, 1.0);
    }
    return out;
}

@fragment
fn contact_fragment(in: ContactOutput) -> @location(0) vec4<f32> {
    // Rounded, as few feet fill the corners of their bounds.
    let round = 0.6 * min(in.foot.x, in.foot.y);
    let past = max(abs(in.local) - in.foot.xy + round, vec2(0.0));
    let out_by = max(length(past) - round, 0.0) / in.foot.z;
    let k = saturate(1.0 - out_by);
    return vec4(0.0, 0.0, 0.0, in.strength * k * k * (3.0 - 2.0 * k));
}

// Lines, as Bevy's gizmo lines draw them: each instance is a segment
// from anchor + a to anchor + b, the anchor interpolated by
// globals.fraction, widened on screen to its width in physical pixels.
// The mesh is a quad from 0 to 1 along x (start to end) and from -0.5 to
// 0.5 along y (across).

const LINE_SCREEN: u32 = 1u;
const LINE_ON_TOP: u32 = 2u;
const EPSILON: f32 = 4.88e-04;

struct LineVertex {
    @location(0) position: vec3<f32>,
    // Previous anchor and width, current anchor, flags, offsets and their
    // sRGB colours.
    @location(8) prev: vec4<f32>,
    @location(9) cur: vec3<f32>,
    @location(10) flags: u32,
    @location(11) a: vec3<f32>,
    @location(12) colour_a: vec4<f32>,
    @location(13) b: vec3<f32>,
    @location(14) colour_b: vec4<f32>,
}

struct LineOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) colour: vec4<f32>,
}

fn srgb_to_linear(c: vec4<f32>) -> vec4<f32> {
    let lo = c.rgb / 12.92;
    let hi = pow((c.rgb + 0.055) / 1.055, vec3(2.4));
    return vec4(select(hi, lo, c.rgb <= vec3(0.04045)), c.a);
}

// An offset from the anchor: in world axes, or with SCREEN along the
// camera's right and world up.
fn line_offset(o: vec3<f32>, screen: bool) -> vec3<f32> {
    if screen {
        return view.world_from_view[0].xyz * o.x + vec3(0.0, o.y, 0.0);
    }
    return o;
}

// Moves a towards b onto the near plane if a is behind it and b is not,
// as Bevy's gizmo lines do.
fn clip_near_plane(a: vec4<f32>, b: vec4<f32>) -> vec4<f32> {
    if a.z > a.w && b.z <= b.w {
        let distance_a = a.z - a.w;
        let distance_b = b.z - b.w;
        let t = distance_a / (distance_a - distance_b) + EPSILON;
        return mix(a, b, t);
    }
    return a;
}

@vertex
fn line_vertex(v: LineVertex) -> LineOutput {
    let anchor = mix(v.prev.xyz, v.cur, globals.fraction);
    let screen = (v.flags & LINE_SCREEN) != 0u;
    var clip_a = view.clip_from_world * vec4(anchor + line_offset(v.a, screen), 1.0);
    var clip_b = view.clip_from_world * vec4(anchor + line_offset(v.b, screen), 1.0);
    clip_a = clip_near_plane(clip_a, clip_b);
    clip_b = clip_near_plane(clip_b, clip_a);
    let t = v.position.x;
    let clip = mix(clip_a, clip_b, t);

    let resolution = view.viewport.zw;
    let screen_a = resolution * (0.5 * clip_a.xy / clip_a.w + 0.5);
    let screen_b = resolution * (0.5 * clip_b.xy / clip_b.w + 0.5);
    let d = screen_b - screen_a;
    let len = length(d);
    let along = select(vec2(1.0, 0.0), d / len, len > 1e-6);
    let across = vec2(-along.y, along.x);

    var colour = mix(srgb_to_linear(v.colour_a), srgb_to_linear(v.colour_b), t);
    // Tone mapping dims bright colours; lines are markers, so make up
    // for it.
    colour = vec4(colour.rgb * 1.6, colour.a);
    var width = v.prev.w;
    // Thinner than a pixel: a pixel wide and fainter.
    if width > 0.0 && width < 1.0 {
        colour.a *= width;
        width = 1.0;
    }
    let p = mix(screen_a, screen_b, t) + across * (width * v.position.y);
    var depth = clip.z;
    if (v.flags & LINE_ON_TOP) != 0u {
        // Just behind the near plane.
        depth = clip.w - EPSILON * clip.z;
    }

    var out: LineOutput;
    out.position = vec4(clip.w * ((2.0 * p) / resolution - 1.0), depth, clip.w);
    out.colour = colour;
    return out;
}

@fragment
fn line_fragment(in: LineOutput) -> @location(0) vec4<f32> {
    return in.colour;
}
