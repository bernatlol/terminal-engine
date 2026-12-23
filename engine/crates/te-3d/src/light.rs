//! Lights and the light that reaches a point of a surface.
//!
//! A scene without any light is drawn at full brightness, so that nothing is black by surprise.

use glam::Vec3;
use te_gfx::Rgba;

/// A source of light.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Light {
    /// Light that comes from everywhere.
    Ambient {
        /// Color of the light.
        color: Rgba,
        /// Strength (1 = as is).
        energy: f32,
    },
    /// Parallel rays, like the sun.
    Directional {
        /// The way the light travels.
        direction: Vec3,
        /// Color of the light.
        color: Rgba,
        /// Strength (1 = as is).
        energy: f32,
    },
    /// A lamp that shines in every direction.
    Point {
        /// Where it is.
        position: Vec3,
        /// Color of the light.
        color: Rgba,
        /// Strength (1 = as is).
        energy: f32,
        /// Distance at which it no longer reaches.
        range: f32,
    },
    /// A lamp that shines in a cone.
    Spot {
        /// Where it is.
        position: Vec3,
        /// Where the cone points.
        direction: Vec3,
        /// Color of the light.
        color: Rgba,
        /// Strength (1 = as is).
        energy: f32,
        /// Distance at which it no longer reaches.
        range: f32,
        /// Angle from the axis of the cone to its edge, in radians.
        angle: f32,
    },
}

/// A color as factors from 0 to 1.
pub(crate) fn factors(color: Rgba) -> Vec3 {
    Vec3::new(f32::from(color.r), f32::from(color.g), f32::from(color.b)) / 255.0
}

#[derive(Debug, Clone, Copy)]
struct Lamp {
    position: Vec3,
    color: Vec3,
    range: f32,
    /// Axis of the cone, and the cosines of its edge and of where it starts to fade.
    cone: Option<(Vec3, f32, f32)>,
}

/// The lights of a scene, prepared to be asked many times.
#[derive(Debug, Clone, Default)]
pub(crate) struct Lighting {
    /// `true` if the scene has lights. Otherwise everything is at full brightness.
    pub(crate) lit: bool,
    ambient: Vec3,
    /// Direction towards the light, and its color.
    suns: Vec<(Vec3, Vec3)>,
    lamps: Vec<Lamp>,
}

impl Lighting {
    pub(crate) fn new(lights: &[Light], ambient: Rgba) -> Self {
        let mut out = Self {
            lit: !lights.is_empty(),
            ambient: factors(ambient),
            suns: Vec::new(),
            lamps: Vec::new(),
        };
        for light in lights {
            match *light {
                Light::Ambient { color, energy } => out.ambient += factors(color) * energy,
                Light::Directional {
                    direction,
                    color,
                    energy,
                } => {
                    let towards = (-direction).normalize_or_zero();
                    out.suns.push((towards, factors(color) * energy));
                }
                Light::Point {
                    position,
                    color,
                    energy,
                    range,
                } => out.lamps.push(Lamp {
                    position,
                    color: factors(color) * energy,
                    range,
                    cone: None,
                }),
                Light::Spot {
                    position,
                    direction,
                    color,
                    energy,
                    range,
                    angle,
                } => {
                    let angle = angle.clamp(0.0, std::f32::consts::PI);
                    out.lamps.push(Lamp {
                        position,
                        color: factors(color) * energy,
                        range,
                        cone: Some((
                            direction.normalize_or_zero(),
                            libm::cosf(angle),
                            libm::cosf(angle * 0.8),
                        )),
                    });
                }
            }
        }
        out
    }

    /// The light on a surface at `point` facing `normal` (one unit long), as factors of its color.
    #[inline]
    pub(crate) fn at(&self, point: Vec3, normal: Vec3) -> Vec3 {
        if !self.lit {
            return Vec3::ONE;
        }
        let mut light = self.ambient;
        for &(towards, color) in &self.suns {
            light += color * normal.dot(towards).max(0.0);
        }
        for lamp in &self.lamps {
            let to = lamp.position - point;
            let squared = to.length_squared();
            let range = lamp.range * lamp.range;
            if squared >= range {
                continue;
            }
            let fade = 1.0 - squared / range;
            let towards = to * (1.0 / squared.max(1e-12).sqrt());
            let mut strength = fade * fade * normal.dot(towards).max(0.0);
            if let Some((axis, edge, inner)) = lamp.cone {
                let cosine = -towards.dot(axis);
                let t = ((cosine - edge) / (inner - edge).max(1e-4)).clamp(0.0, 1.0);
                strength *= t * t * (3.0 - 2.0 * t);
            }
            light += lamp.color * strength;
        }
        light
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_lights_means_full_brightness() {
        let lighting = Lighting::new(&[], Rgba::BLACK);
        assert_eq!(lighting.at(Vec3::ZERO, Vec3::Y), Vec3::ONE);
    }

    #[test]
    fn a_sun_lights_what_faces_it() {
        let sun = Light::Directional {
            direction: Vec3::NEG_Y,
            color: Rgba::WHITE,
            energy: 0.5,
        };
        let lighting = Lighting::new(&[sun], Rgba::BLACK);
        assert_eq!(lighting.at(Vec3::ZERO, Vec3::Y), Vec3::splat(0.5));
        assert_eq!(lighting.at(Vec3::ZERO, Vec3::NEG_Y), Vec3::ZERO);
    }

    #[test]
    fn lamps_fade_out_at_their_range_and_spots_keep_to_their_cone() {
        let point = Light::Point {
            position: Vec3::new(0.0, 2.0, 0.0),
            color: Rgba::WHITE,
            energy: 1.0,
            range: 4.0,
        };
        let lighting = Lighting::new(&[point], Rgba::BLACK);
        let under = lighting.at(Vec3::ZERO, Vec3::Y).x;
        assert!(under > 0.5 && under < 1.0, "{under}");
        assert_eq!(lighting.at(Vec3::new(9.0, 0.0, 0.0), Vec3::Y), Vec3::ZERO);

        let spot = Light::Spot {
            position: Vec3::new(0.0, 2.0, 0.0),
            direction: Vec3::NEG_Y,
            color: Rgba::WHITE,
            energy: 1.0,
            range: 8.0,
            angle: 0.4,
        };
        let lighting = Lighting::new(&[spot], Rgba::BLACK);
        assert!(lighting.at(Vec3::ZERO, Vec3::Y).x > 0.5);
        assert_eq!(lighting.at(Vec3::new(2.0, 0.0, 0.0), Vec3::Y), Vec3::ZERO);
    }
}
