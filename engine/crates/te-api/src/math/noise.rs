//! `noise` and `fbm`: Ken Perlin's improved noise. Only sums and products, so every system gives the
//! same numbers.

use crate::error::{ApiError, ApiResult};

/// Perlin's reference permutation.
#[rustfmt::skip]
const PERMUTATION: [u8; 256] = [
    151,160,137,91,90,15,131,13,201,95,96,53,194,233,7,225,140,36,103,30,69,142,8,99,37,240,21,10,23,
    190,6,148,247,120,234,75,0,26,197,62,94,252,219,203,117,35,11,32,57,177,33,88,237,149,56,87,174,
    20,125,136,171,168,68,175,74,165,71,134,139,48,27,166,77,146,158,231,83,111,229,122,60,211,133,
    230,220,105,92,41,55,46,245,40,244,102,143,54,65,25,63,161,1,216,80,73,209,76,132,187,208,89,18,
    169,200,196,135,130,116,188,159,86,164,100,109,198,173,186,3,64,52,217,226,250,124,123,5,202,38,
    147,118,126,255,82,85,212,207,206,59,227,47,16,58,17,182,189,28,42,223,183,170,213,119,248,152,2,
    44,154,163,70,221,153,101,155,167,43,172,9,129,22,39,253,19,98,108,110,79,113,224,232,178,185,
    112,104,218,246,97,228,251,34,242,193,238,210,144,12,191,179,162,241,81,51,145,235,249,14,239,
    107,49,192,214,31,181,199,106,157,184,84,204,176,115,121,50,45,127,4,150,254,138,236,205,93,222,
    114,67,29,24,72,243,141,128,195,78,66,215,61,156,180,
];

fn permuted(i: usize) -> usize {
    usize::from(PERMUTATION[i & 255])
}

fn fade(t: f64) -> f64 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

fn mix(a: f64, b: f64, t: f64) -> f64 {
    a + t * (b - a)
}

/// The dot product of the offset with the gradient that the hash picks.
fn gradient(hash: usize, x: f64, y: f64, z: f64) -> f64 {
    let h = hash & 15;
    let u = if h < 8 { x } else { y };
    let v = if h < 4 {
        y
    } else if h == 12 || h == 14 {
        x
    } else {
        z
    };
    (if h & 1 == 0 { u } else { -u }) + (if h & 2 == 0 { v } else { -v })
}

/// `te.noise(x, y=0, z=0)`: from -1 to 1, smooth, 0 at whole coordinates, repeating every 256. A
/// coordinate that is not a finite number gives 0.
pub fn noise(x: f64, y: f64, z: f64) -> f64 {
    if !(x.is_finite() && y.is_finite() && z.is_finite()) {
        return 0.0;
    }
    let split = |v: f64| {
        let floor = v.floor();
        // The cell, in the 256 that repeat.
        (floor.rem_euclid(256.0) as usize, v - floor)
    };
    let ((xi, x), (yi, y), (zi, z)) = (split(x), split(y), split(z));
    let (u, v, w) = (fade(x), fade(y), fade(z));
    let a = permuted(xi) + yi;
    let (aa, ab) = (permuted(a) + zi, permuted(a + 1) + zi);
    let b = permuted(xi + 1) + yi;
    let (ba, bb) = (permuted(b) + zi, permuted(b + 1) + zi);
    let near = mix(
        mix(
            gradient(permuted(aa), x, y, z),
            gradient(permuted(ba), x - 1.0, y, z),
            u,
        ),
        mix(
            gradient(permuted(ab), x, y - 1.0, z),
            gradient(permuted(bb), x - 1.0, y - 1.0, z),
            u,
        ),
        v,
    );
    let far = mix(
        mix(
            gradient(permuted(aa + 1), x, y, z - 1.0),
            gradient(permuted(ba + 1), x - 1.0, y, z - 1.0),
            u,
        ),
        mix(
            gradient(permuted(ab + 1), x, y - 1.0, z - 1.0),
            gradient(permuted(bb + 1), x - 1.0, y - 1.0, z - 1.0),
            u,
        ),
        v,
    );
    mix(near, far, w).clamp(-1.0, 1.0)
}

/// `te.fbm(x, y=0, z=0, octaves=4, lacunarity=2.0, gain=0.5)`: several layers of noise, each with
/// `lacunarity` times the detail and `gain` times the strength of the one before, scaled to -1..1.
pub fn fbm(x: f64, y: f64, z: f64, octaves: i64, lacunarity: f64, gain: f64) -> ApiResult<f64> {
    if !(1..=32).contains(&octaves) {
        return Err(ApiError::value(format!(
            "te.fbm: octaves go from 1 to 32, not {octaves}"
        )));
    }
    if !(lacunarity.is_finite() && gain.is_finite() && gain >= 0.0) {
        return Err(ApiError::value(
            "te.fbm: lacunarity and gain are finite, and gain is not negative",
        ));
    }
    let (mut sum, mut total, mut frequency, mut amplitude) = (0.0, 0.0, 1.0, 1.0);
    for _ in 0..octaves {
        sum += amplitude * noise(x * frequency, y * frequency, z * frequency);
        total += amplitude;
        frequency *= lacunarity;
        amplitude *= gain;
    }
    let value = sum / total;
    Ok(if value.is_finite() { value } else { 0.0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noise_is_bounded_repeatable_and_not_flat() {
        let mut seen = (0.0f64, 0.0f64);
        for i in 0..2000 {
            let t = f64::from(i) * 0.137;
            let v = noise(t, t * 0.7, -t * 0.3);
            assert!((-1.0..=1.0).contains(&v));
            seen = (seen.0.min(v), seen.1.max(v));
            let f = fbm(t, 0.0, 0.0, 4, 2.0, 0.5).unwrap();
            assert!((-1.0..=1.0).contains(&f));
        }
        assert!(seen.0 < -0.4 && seen.1 > 0.4, "{seen:?}");
        assert_eq!(noise(3.0, -5.0, 7.0), 0.0);
        assert_eq!(noise(0.5, 0.25, 0.0), noise(256.5, -255.75, 512.0));
        // A value fixed here, so that no change or system moves it unnoticed.
        assert_eq!(noise(0.5, 0.5, 0.5), -0.25);
        let mut table = PERMUTATION;
        table.sort_unstable();
        assert!((0..=255).eq(table), "not a permutation");
        assert_eq!(noise(f64::INFINITY, 0.0, 0.0), 0.0);
        assert!(noise(1.0e300, 0.5, 0.0).is_finite());
        assert!(fbm(0.0, 0.0, 0.0, 0, 2.0, 0.5).is_err());
        assert_eq!(fbm(1.0e308, 0.0, 0.0, 32, 2.0, 0.5), Ok(0.0));
    }
}
