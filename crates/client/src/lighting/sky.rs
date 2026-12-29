//! The light of the sky and of the ground below it, as a cube map with a
//! mip per roughness: rough reflections and diffuse light read the
//! blurred ones.
//!
//! The shaders read it themselves (`sky_light` in `lighting.wesl`).
//! Bevy's `EnvironmentMapLight` gives the same light, but searches for
//! light probes at every pixel.

use bevy::asset::RenderAssetUsages;
use bevy::image::ImageSampler;
use bevy::prelude::*;
use bevy::render::render_resource::{
    Extent3d, TextureDimension, TextureFormat, TextureViewDescriptor, TextureViewDimension,
};

use super::bake::half;

/// Linear colours: straight up, at the horizon, and the ground's bounce.
const ZENITH: Vec3 = Vec3::new(0.34, 0.55, 1.0);
const HORIZON: Vec3 = Vec3::new(0.95, 1.0, 1.05);
const GROUND: Vec3 = Vec3::new(0.30, 0.27, 0.19);
/// Luminance of colour 1, in cd/m².
pub const INTENSITY: f32 = 640.0;

/// The light from a direction, blurred over about `blur` in the cosine
/// to straight up.
fn radiance(dir: Vec3, blur: f32) -> Vec3 {
    let y = dir.y;
    let edge = 0.04 + blur;
    let sky = ((y + edge) / (2.0 * edge)).clamp(0.0, 1.0);
    let sky = sky * sky * (3.0 - 2.0 * sky);
    let up = y.max(0.0).powf(0.55 + 0.45 * blur);
    // Blurring draws the two ends of the gradient together.
    let zenith = ZENITH.lerp(HORIZON, 0.35 * blur);
    GROUND.lerp(HORIZON.lerp(zenith, up), sky)
}

/// The direction of a texel, in the layout of a cube texture, with z as
/// the shader reads it.
fn direction(face: usize, u: f32, v: f32) -> Vec3 {
    let d = match face {
        0 => Vec3::new(1.0, -v, -u),
        1 => Vec3::new(-1.0, -v, u),
        2 => Vec3::new(u, 1.0, v),
        3 => Vec3::new(u, -1.0, -v),
        4 => Vec3::new(u, -v, 1.0),
        _ => Vec3::new(-u, -v, -1.0),
    };
    d.normalize()
}

/// A cube map of `size` with `mips` levels, blurred by `blur` of the
/// level's place among them, 0 to 1.
fn cube(size: u32, mips: u32, blur: impl Fn(f32) -> f32) -> Image {
    let mut data = Vec::new();
    for face in 0..6 {
        for mip in 0..mips {
            let n = size >> mip;
            let blur = blur(mip as f32 / (mips - 1).max(1) as f32);
            for k in 0..n * n {
                let at = |p: u32| (p as f32 + 0.5) / n as f32 * 2.0 - 1.0;
                let c = radiance(direction(face, at(k % n), at(k / n)), blur);
                for v in [c.x, c.y, c.z, 1.0] {
                    data.extend_from_slice(&half(v).to_le_bytes());
                }
            }
        }
    }
    let mut image = Image::new_uninit(
        Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: 6,
        },
        TextureDimension::D2,
        TextureFormat::Rgba16Float,
        RenderAssetUsages::RENDER_WORLD,
    );
    image.texture_descriptor.mip_level_count = mips;
    image.texture_view_descriptor = Some(TextureViewDescriptor {
        dimension: Some(TextureViewDimension::Cube),
        ..default()
    });
    image.data = Some(data);
    image
}

/// Side of the cube map, and its mips. The shader's `SKY_MIPS` is the
/// last of them.
const SIZE: u32 = 32;
pub const MIPS: u32 = 6;

/// The sky.
pub fn sky() -> Image {
    let mut image = cube(SIZE, MIPS, |t| t);
    image.sampler = ImageSampler::linear();
    image
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sky_is_blue_above_and_the_ground_warm_below() {
        for blur in [0.0, 0.5, 1.0] {
            let up = radiance(Vec3::Y, blur);
            let down = radiance(-Vec3::Y, blur);
            assert!(up.z > up.x, "blue sky: {up}");
            assert!(down.x > down.z, "warm ground: {down}");
            assert!(up.element_sum() > down.element_sum());
        }
    }

    #[test]
    fn cubes_hold_every_mip() {
        let c = cube(32, 6, |t| t);
        let texels: u32 = (0..6).map(|m| (32u32 >> m).pow(2)).sum();
        assert_eq!(c.data.expect("texels").len() as u32, texels * 6 * 8);
        assert!(direction(2, 0.0, 0.0).abs_diff_eq(Vec3::Y, 1e-6));
    }
}
