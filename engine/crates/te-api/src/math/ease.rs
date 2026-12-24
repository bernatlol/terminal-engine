//! The easing curves of `te.ease(name, t)` and `te.tween`.

use std::f64::consts::PI;

use libm::{cos, pow, sin};

use crate::error::{ApiError, ApiResult};

/// The curve families; each has `_in`, `_out` and `_in_out`.
pub const FAMILIES: [&str; 7] = ["quad", "cubic", "sine", "expo", "back", "elastic", "bounce"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Family {
    Quad,
    Cubic,
    Sine,
    Expo,
    Back,
    Elastic,
    Bounce,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Direction {
    In,
    Out,
    InOut,
}

/// An easing curve from (0, 0) to (1, 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ease(Option<(Family, Direction)>);

fn bounce_out(t: f64) -> f64 {
    const N: f64 = 7.5625;
    const D: f64 = 2.75;
    if t < 1.0 / D {
        N * t * t
    } else if t < 2.0 / D {
        let t = t - 1.5 / D;
        N * t * t + 0.75
    } else if t < 2.5 / D {
        let t = t - 2.25 / D;
        N * t * t + 0.9375
    } else {
        let t = t - 2.625 / D;
        N * t * t + 0.984375
    }
}

impl Family {
    /// The `_in` curve.
    fn ease_in(self, t: f64) -> f64 {
        match self {
            Family::Quad => t * t,
            Family::Cubic => t * t * t,
            Family::Sine => 1.0 - cos(t * PI / 2.0),
            Family::Expo => pow(2.0, 10.0 * t - 10.0),
            Family::Back => {
                const C: f64 = 1.70158;
                (C + 1.0) * t * t * t - C * t * t
            }
            Family::Elastic => {
                -pow(2.0, 10.0 * t - 10.0) * sin((t * 10.0 - 10.75) * (2.0 * PI / 3.0))
            }
            Family::Bounce => 1.0 - bounce_out(1.0 - t),
        }
    }
}

impl Ease {
    /// `linear`, or a family with `_in`, `_out` or `_in_out`: `quad_out`.
    pub fn from_name(name: &str) -> ApiResult<Ease> {
        if name == "linear" {
            return Ok(Ease(None));
        }
        let split = [
            ("_in_out", Direction::InOut),
            ("_in", Direction::In),
            ("_out", Direction::Out),
        ]
        .into_iter()
        .find_map(|(suffix, d)| name.strip_suffix(suffix).map(|family| (family, d)));
        let family = |name: &str| {
            Some(match name {
                "quad" => Family::Quad,
                "cubic" => Family::Cubic,
                "sine" => Family::Sine,
                "expo" => Family::Expo,
                "back" => Family::Back,
                "elastic" => Family::Elastic,
                "bounce" => Family::Bounce,
                _ => return None,
            })
        };
        split
            .and_then(|(name, d)| Some(Ease(Some((family(name)?, d)))))
            .ok_or_else(|| {
                ApiError::value(format!(
                    "unknown ease {name:?}: \"linear\", or one of {} with _in, _out or _in_out",
                    FAMILIES.join(", ")
                ))
            })
    }

    /// The curve at `t`, which is kept between 0 and 1. The ends are exact.
    pub fn at(self, t: f64) -> f64 {
        if t.is_nan() || t <= 0.0 {
            return 0.0;
        }
        if t >= 1.0 {
            return 1.0;
        }
        match self.0 {
            None => t,
            Some((family, Direction::In)) => family.ease_in(t),
            Some((family, Direction::Out)) => 1.0 - family.ease_in(1.0 - t),
            Some((family, Direction::InOut)) => {
                if t < 0.5 {
                    family.ease_in(2.0 * t) / 2.0
                } else {
                    1.0 - family.ease_in(2.0 - 2.0 * t) / 2.0
                }
            }
        }
    }
}

/// `te.ease(name, t)`.
pub fn ease(name: &str, t: f64) -> ApiResult<f64> {
    Ok(Ease::from_name(name)?.at(t))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_curve_goes_from_0_to_1() {
        for family in FAMILIES {
            for suffix in ["_in", "_out", "_in_out"] {
                let name = format!("{family}{suffix}");
                let curve = Ease::from_name(&name).unwrap();
                assert_eq!((curve.at(0.0), curve.at(1.0)), (0.0, 1.0), "{name}");
                assert_eq!((curve.at(-1.0), curve.at(2.0)), (0.0, 1.0), "{name}");
                for i in 1..100 {
                    let v = curve.at(f64::from(i) / 100.0);
                    assert!((-0.5..=1.5).contains(&v), "{name} {i} {v}");
                }
            }
        }
        assert_eq!(ease("linear", 0.25), Ok(0.25));
        assert_eq!(ease("quad_in", 0.5), Ok(0.25));
        assert_eq!(ease("quad_out", 0.5), Ok(0.75));
        assert_eq!(ease("cubic_in_out", 0.5), Ok(0.5));
        for wrong in ["quad", "quad_on", "Quad_in", "", "linear_in"] {
            assert!(ease(wrong, 0.5).is_err(), "{wrong}");
        }
    }
}
