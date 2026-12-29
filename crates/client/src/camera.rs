//! RTS camera: panning with keys and screen edges, and continuous zoom from
//! close to the ground up to the whole map, towards the cursor.

use bevy::camera::{CameraUpdateSystems, PerspectiveProjection, Projection, RenderTarget};
use bevy::input::mouse::{AccumulatedMouseScroll, MouseScrollUnit};
use bevy::prelude::*;
use bevy::render::render_resource::{TextureFormat, TextureUsages};
use bevy::ui::IsDefaultUiCamera;
use bevy::window::PrimaryWindow;
use sim::Heightmap;

use crate::{Focus, Game, Options, StartZoom, VIEW_SIZE, to_ground};

/// Closest and farthest camera distances from the focus point, in metres.
pub const MIN_DIST: f32 = 60.0;
pub const MAX_DIST: f32 = 15_000.0;
/// Past this distance units are drawn as icons.
pub const STRATEGIC_DIST: f32 = 2_500.0;
/// Camera pitch below the horizon at the closest and farthest zoom.
const PITCH_CLOSE: f32 = 0.6;
const PITCH_FAR: f32 = 1.4;
/// Pan speed as a fraction of the camera distance, per second.
const PAN_RATE: f32 = 1.0;
/// Cursor distance from the window edge that pans, in logical pixels.
const EDGE_PX: f32 = 6.0;
/// Zoom factor per line of mouse wheel.
const ZOOM_STEP: f32 = 1.15;
/// The highest terrain the ray cast looks for, in metres.
const TERRAIN_CEILING_M: f32 = 1_024.0;
pub const FOV: f32 = std::f32::consts::FRAC_PI_4;

/// The near plane's share of the distance to the focus. The shaders read
/// the distance back from it (`focus_distance` in `lighting.wesl`).
pub const NEAR_SHARE: f32 = 0.01;

/// The camera orbits a focus point on the ground, at a distance that sets
/// both height and pitch.
#[derive(Resource, Clone, Copy, Debug)]
pub struct RtsCamera {
    /// Ground point at the centre of the view, in simulation coordinates.
    pub focus: sim::Vec2,
    pub dist: f32,
}

impl RtsCamera {
    pub fn is_strategic(&self) -> bool {
        self.dist > STRATEGIC_DIST
    }

    fn pitch(&self) -> f32 {
        let t = (self.dist / MIN_DIST).ln() / (MAX_DIST / MIN_DIST).ln();
        PITCH_CLOSE + (PITCH_FAR - PITCH_CLOSE) * t.clamp(0.0, 1.0)
    }

    /// How far from the eye, along its view, the ground lies at the bottom
    /// and at the top of a view `fov` high, with some room for hills on
    /// either side. The ground may fall `drop` metres below the focus.
    pub fn depth_range(&self, fov: f32, drop: f32) -> (f32, f32) {
        let pitch = self.pitch();
        let height = pitch.sin() * self.dist;
        let half = fov * 0.5;
        // Along the view, not along the ray to the ground.
        let depth = |height: f32, angle: f32| height * half.cos() / angle.max(0.12).sin();
        (
            depth(height, pitch + half) * 0.75,
            depth(height + drop, pitch - half) * 1.2,
        )
    }

    /// The camera transform, looking north at the focus point, kept above
    /// the terrain.
    pub fn transform(&self, map: &Heightmap) -> Transform {
        let target = Vec3::new(self.focus.x, map.sample(self.focus), -self.focus.y);
        let pitch = self.pitch();
        let mut eye = target + Vec3::new(0.0, pitch.sin(), pitch.cos()) * self.dist;
        eye.y = eye.y.max(map.sample(to_ground(eye)) + 10.0);
        Transform::from_translation(eye).looking_at(target, Vec3::Y)
    }
}

pub struct CameraPlugin;

impl Plugin for CameraPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, spawn_camera)
            .add_systems(Update, control_camera)
            .add_systems(PostUpdate, fit_near.before(CameraUpdateSystems));
    }
}

/// Keeps the near plane at its share of the distance to the focus.
fn fit_near(rts: Res<RtsCamera>, mut camera: Single<&mut Projection, With<Camera3d>>) {
    if !rts.is_changed() {
        return;
    }
    if let Projection::Perspective(p) = &mut **camera {
        p.near = rts.dist * NEAR_SHARE;
        p.near_clip_plane = Vec4::new(0.0, 0.0, -1.0, -p.near);
    }
}

/// The image the camera renders into when `dev shot` or `dev bench` runs offscreen.
#[derive(Resource)]
pub struct OffscreenTarget(pub Handle<Image>);

/// World size of one logical pixel at unit distance from the camera.
pub fn metres_per_px(camera: &Camera) -> f32 {
    let height = camera
        .logical_viewport_size()
        .map_or(VIEW_SIZE.y as f32, |s| s.y);
    2.0 * (FOV * 0.5).tan() / height.max(1.0)
}

fn spawn_camera(
    mut commands: Commands,
    game: Res<Game>,
    options: Res<Options>,
    mut images: ResMut<Assets<Image>>,
) {
    let map = game.sim.heightmap();
    let extent = map.extent();
    let rts = match options.zoom {
        StartZoom::Strategic => RtsCamera {
            focus: extent * 0.5 - sim::Vec2::new(0.0, extent.y * 0.06),
            dist: 12_500.0,
        },
        StartZoom::Close => RtsCamera {
            focus: match options.focus {
                Focus::Base => game.start(0) - sim::Vec2::new(0.0, 60.0),
                Focus::Hotspot => game.survey.hotspot.unwrap_or(extent * 0.5),
                Focus::Rail => crate::rail::focus(&game.sim).unwrap_or(extent * 0.5),
            },
            dist: options.distance,
        },
    };
    let mut camera = commands.spawn((
        Camera3d::default(),
        Projection::Perspective(PerspectiveProjection {
            fov: FOV,
            far: 60_000.0,
            ..default()
        }),
        rts.transform(map),
        // The scene has no point or spot lights, so light clustering
        // would only cost time; one cluster is the least it allows.
        bevy::light::cluster::ClusterConfig::Single,
    ));
    if options.offscreen() {
        let mut image = Image::new_target_texture(
            VIEW_SIZE.x,
            VIEW_SIZE.y,
            TextureFormat::Rgba8UnormSrgb,
            None,
        );
        image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
        let handle = images.add(image);
        camera.insert((
            RenderTarget::Image(handle.clone().into()),
            IsDefaultUiCamera,
        ));
        commands.insert_resource(OffscreenTarget(handle));
    }
    commands.insert_resource(rts);
}

fn control_camera(
    mut rts: ResMut<RtsCamera>,
    mut camera: Single<(&Camera, &mut Transform)>,
    window: Single<&Window, With<PrimaryWindow>>,
    keys: Res<ButtonInput<KeyCode>>,
    scroll: Res<AccumulatedMouseScroll>,
    time: Res<Time<Real>>,
    frame: Res<crate::frame::Frame>,
) {
    let Some(map) = frame.heightmap.as_deref() else {
        return;
    };
    let dt = time.delta_secs();
    let cursor = window.cursor_position();

    // Panning: keys, and the cursor at a window edge.
    let mut pan = Vec2::ZERO;
    let held = |a, b| keys.pressed(a) || keys.pressed(b);
    if held(KeyCode::KeyW, KeyCode::ArrowUp) {
        pan.y += 1.0;
    }
    if held(KeyCode::KeyS, KeyCode::ArrowDown) {
        pan.y -= 1.0;
    }
    if held(KeyCode::KeyD, KeyCode::ArrowRight) {
        pan.x += 1.0;
    }
    if held(KeyCode::KeyA, KeyCode::ArrowLeft) {
        pan.x -= 1.0;
    }
    if let Some(c) = cursor {
        let size = window.size();
        if c.x < EDGE_PX {
            pan.x -= 1.0;
        } else if c.x > size.x - EDGE_PX {
            pan.x += 1.0;
        }
        // Window y grows downwards.
        if c.y < EDGE_PX {
            pan.y += 1.0;
        } else if c.y > size.y - EDGE_PX {
            pan.y -= 1.0;
        }
    }
    if pan != Vec2::ZERO {
        let step = pan.normalize() * rts.dist * PAN_RATE * dt;
        rts.focus = map.clamp(rts.focus + sim::Vec2::new(step.x, step.y));
    }

    // Zooming keeps the ground point under the cursor fixed.
    let lines = match scroll.unit {
        MouseScrollUnit::Line => scroll.delta.y,
        MouseScrollUnit::Pixel => scroll.delta.y / 40.0,
    };
    if lines != 0.0 {
        let (cam, transform) = &mut *camera;
        let before = cursor.and_then(|c| ground_at(cam, transform, c, map));
        rts.dist = (rts.dist * ZOOM_STEP.powf(-lines)).clamp(MIN_DIST, MAX_DIST);
        if let (Some(c), Some(before)) = (cursor, before) {
            let moved = rts.transform(map);
            if let Some(after) = ground_at(cam, &moved, c, map) {
                rts.focus = map.clamp(rts.focus + (before - after));
            }
        }
    }
    *camera.1 = rts.transform(map);
}

/// The ground point under a viewport position, for a camera transform.
pub fn ground_at(
    camera: &Camera,
    transform: &Transform,
    viewport: Vec2,
    map: &Heightmap,
) -> Option<sim::Vec2> {
    let ray = camera
        .viewport_to_world(&GlobalTransform::from(*transform), viewport)
        .ok()?;
    raycast_terrain(ray.origin, *ray.direction, map).map(to_ground)
}

/// Marches a ray through the height range of the terrain, then refines the
/// first crossing by bisection. Returns `None` if the ray points upwards.
pub fn raycast_terrain(origin: Vec3, dir: Vec3, map: &Heightmap) -> Option<Vec3> {
    if dir.y >= -1e-4 {
        return None;
    }
    let below = |t: f32| {
        let p = origin + dir * t;
        p.y <= map.sample(to_ground(p))
    };
    let t_start = ((TERRAIN_CEILING_M.min(origin.y) - origin.y) / dir.y).max(0.0);
    let t_end = -origin.y / dir.y;
    let step = 4.0;
    let mut t = t_start;
    while t < t_end {
        let next = (t + step).min(t_end);
        if below(next) {
            let (mut lo, mut hi) = (t, next);
            for _ in 0..12 {
                let mid = 0.5 * (lo + hi);
                if below(mid) {
                    hi = mid;
                } else {
                    lo = mid;
                }
            }
            return Some(origin + dir * hi);
        }
        t = next;
    }
    Some(origin + dir * t_end)
}
