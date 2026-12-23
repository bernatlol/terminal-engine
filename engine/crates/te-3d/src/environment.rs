//! The sky, the fog and the ambient light around the scene.

use std::sync::Arc;

use glam::Vec3;
use te_gfx::Rgba;

use crate::texture::Texture;

/// What shows where there is nothing.
#[derive(Debug, Clone, Default)]
pub enum Sky {
    /// Keeps what the framebuffer already has.
    #[default]
    None,
    /// One color.
    Color(Rgba),
    /// From the horizon up to the top and down to the bottom.
    Gradient {
        /// Straight up.
        top: Rgba,
        /// Level with the eyes.
        horizon: Rgba,
        /// Straight down.
        bottom: Rgba,
    },
    /// Six pictures around the scene, in the order +X, -X, +Y, -Y, +Z, -Z. Each one is what is seen
    /// when looking that way with the camera level; for +Y and -Y, after tilting it up or down from
    /// the -Z direction.
    Cubemap(Box<[Arc<Texture>; 6]>),
}

impl Sky {
    /// The color seen along `direction` (of any length), or `None` for [`Sky::None`].
    #[inline]
    pub fn color(&self, direction: Vec3) -> Option<Rgba> {
        match self {
            Sky::None => None,
            Sky::Color(color) => Some(*color),
            Sky::Gradient {
                top,
                horizon,
                bottom,
            } => {
                let height = direction.y / direction.length().max(1e-12);
                let end = if height >= 0.0 { top } else { bottom };
                Some(mix(*horizon, *end, height.abs().min(1.0).sqrt()))
            }
            Sky::Cubemap(faces) => Some(cube_sample(faces, direction)),
        }
    }
}

fn cube_sample(faces: &[Arc<Texture>; 6], d: Vec3) -> Rgba {
    let size = d.abs();
    // The face, its distance, and the right and up of the picture on it.
    let (face, major, right, up) = if size.x >= size.y && size.x >= size.z {
        if d.x > 0.0 {
            (0, size.x, d.z, d.y)
        } else {
            (1, size.x, -d.z, d.y)
        }
    } else if size.y >= size.z {
        if d.y > 0.0 {
            (2, size.y, d.x, d.z)
        } else {
            (3, size.y, d.x, -d.z)
        }
    } else if d.z > 0.0 {
        (4, size.z, -d.x, d.y)
    } else {
        (5, size.z, d.x, d.y)
    };
    let scale = 0.5 / major.max(1e-12);
    // Stay inside the face: repeating would bring in the opposite border.
    let inside = |v: f32| (v * scale + 0.5).clamp(0.0, 0.999_99);
    faces[face].sample(inside(right), inside(up), 0)
}

/// `a` turning into `b` as `t` goes from 0 to 1.
#[inline]
fn mix(a: Rgba, b: Rgba, t: f32) -> Rgba {
    let channel = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * t + 0.5) as u8;
    Rgba::rgb(channel(a.r, b.r), channel(a.g, b.g), channel(a.b, b.b))
}

/// Things fading into a color with distance.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fog {
    /// The color of the fog.
    pub color: Rgba,
    /// Distance from the camera where it begins.
    pub start: f32,
    /// Distance where only the color of the fog is left. Not used when `density` is above 0.
    pub end: f32,
    /// Above 0, the fog thickens exponentially at this rate instead of linearly up to `end`.
    pub density: f32,
}

impl Fog {
    /// Fog that thickens evenly from `start` to `end`.
    pub fn linear(color: Rgba, start: f32, end: f32) -> Self {
        Self {
            color,
            start,
            end,
            density: 0.0,
        }
    }

    /// Fog that thickens exponentially from the camera on.
    pub fn exponential(color: Rgba, density: f32) -> Self {
        Self {
            color,
            start: 0.0,
            end: 0.0,
            density,
        }
    }

    /// How much of the fog color there is at `distance`, from 0 to 1.
    #[inline]
    pub fn amount(&self, distance: f32) -> f32 {
        let past = distance - self.start;
        if past <= 0.0 {
            0.0
        } else if self.density > 0.0 {
            1.0 - libm::expf(-self.density * past)
        } else {
            (past / (self.end - self.start).max(1e-6)).min(1.0)
        }
    }
}

/// Everything around the objects of a scene.
#[derive(Debug, Clone)]
pub struct Environment {
    /// What shows where there is nothing.
    pub sky: Sky,
    /// Distance fog, if any.
    pub fog: Option<Fog>,
    /// Ambient light. It counts when the scene has lights.
    pub ambient: Rgba,
}

impl Default for Environment {
    fn default() -> Self {
        Self {
            sky: Sky::None,
            fog: None,
            ambient: Rgba::rgb(56, 56, 64),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linear_and_exponential_fog_grow_with_distance() {
        let fog = Fog::linear(Rgba::WHITE, 2.0, 6.0);
        assert_eq!(fog.amount(1.0), 0.0);
        assert_eq!(fog.amount(4.0), 0.5);
        assert_eq!(fog.amount(60.0), 1.0);
        let fog = Fog::exponential(Rgba::WHITE, 0.5);
        assert_eq!(fog.amount(0.0), 0.0);
        assert!(fog.amount(1.0) < fog.amount(4.0) && fog.amount(100.0) <= 1.0);
    }

    #[test]
    fn a_gradient_sky_changes_with_height() {
        let sky = Sky::Gradient {
            top: Rgba::rgb(0, 0, 200),
            horizon: Rgba::rgb(200, 200, 200),
            bottom: Rgba::rgb(20, 20, 20),
        };
        assert_eq!(sky.color(Vec3::Y * 3.0), Some(Rgba::rgb(0, 0, 200)));
        assert_eq!(sky.color(Vec3::NEG_Z), Some(Rgba::rgb(200, 200, 200)));
        assert_eq!(sky.color(Vec3::NEG_Y), Some(Rgba::rgb(20, 20, 20)));
        assert_eq!(Sky::None.color(Vec3::Y), None);
    }

    #[test]
    fn each_direction_reads_its_face_of_the_cubemap() {
        let faces = [10, 20, 30, 40, 50, 60]
            .map(|v| Arc::new(Texture::checker(1, 1, Rgba::rgb(v, 0, 0), Rgba::BLACK)));
        let sky = Sky::Cubemap(Box::new(faces));
        for (direction, value) in [
            (Vec3::X, 10),
            (Vec3::NEG_X, 20),
            (Vec3::Y, 30),
            (Vec3::NEG_Y, 40),
            (Vec3::Z, 50),
            (Vec3::NEG_Z, 60),
        ] {
            assert_eq!(
                sky.color(direction),
                Some(Rgba::rgb(value, 0, 0)),
                "{direction}"
            );
        }
    }
}
