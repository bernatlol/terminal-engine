//! The functions on numbers, and writing numbers as Python does.

use crate::error::{ApiError, ApiResult};

/// `repr(f)` of a Python float: the shortest digits that read back, with an exponent when the number
/// is below 1e-4 or at least 1e16.
pub fn float_repr(f: f64) -> String {
    if f.is_nan() {
        return "nan".to_string();
    }
    if f.is_infinite() {
        return if f > 0.0 { "inf" } else { "-inf" }.to_string();
    }
    // Rust writes the same shortest digits, as `d.ddde±x`.
    let scientific = format!("{f:e}");
    let Some((mantissa, exponent)) = scientific.split_once('e') else {
        return scientific;
    };
    let exponent: i32 = exponent.parse().unwrap_or(0);
    if !(-4..16).contains(&exponent) {
        let sign = if exponent < 0 { '-' } else { '+' };
        return format!("{mantissa}e{sign}{:02}", exponent.abs());
    }
    let text = format!("{f}");
    if text.contains('.') {
        text
    } else {
        format!("{text}.0")
    }
}

/// `te.lerp(a, b, t)`: `a` at 0, `b` at 1, and beyond outside that range.
pub fn lerp(a: f64, b: f64, t: f64) -> f64 {
    // Exact at both ends.
    if t == 1.0 { b } else { a + (b - a) * t }
}

/// `te.clamp(x, low, high)`.
pub fn clamp(x: f64, low: f64, high: f64) -> ApiResult<f64> {
    if low > high || low.is_nan() || high.is_nan() {
        return Err(empty_range(low, high));
    }
    Ok(x.clamp(low, high))
}

/// `te.clamp` of three ints, which gives an int.
pub fn clamp_int(x: i64, low: i64, high: i64) -> ApiResult<i64> {
    if low > high {
        return Err(empty_range(low as f64, high as f64));
    }
    Ok(x.clamp(low, high))
}

fn empty_range(low: f64, high: f64) -> ApiError {
    ApiError::value(format!(
        "te.clamp: low ({}) must not be above high ({})",
        float_repr(low),
        float_repr(high)
    ))
}

/// `te.remap(x, a, b, c, d)`: where `x` is between `a` and `b`, taken to the same place between `c`
/// and `d`.
pub fn remap(x: f64, a: f64, b: f64, c: f64, d: f64) -> ApiResult<f64> {
    if a == b {
        return Err(ApiError::value("te.remap: the input range is empty"));
    }
    Ok(lerp(c, d, (x - a) / (b - a)))
}

/// `te.smoothstep(edge0, edge1, x)`: 0 before `edge0`, 1 after `edge1`, and a smooth S between them.
pub fn smoothstep(edge0: f64, edge1: f64, x: f64) -> f64 {
    if edge0 == edge1 {
        return if x < edge0 { 0.0 } else { 1.0 };
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// `te.rad(d)`: degrees to radians.
pub fn rad(degrees: f64) -> f64 {
    degrees * (std::f64::consts::PI / 180.0)
}

/// `te.deg(r)`: radians to degrees.
pub fn deg(radians: f64) -> f64 {
    radians * (180.0 / std::f64::consts::PI)
}

/// `te.sign(x)`: -1, 0 or 1. A value that is not a number gives 0.
pub fn sign(x: f64) -> i64 {
    i64::from(x > 0.0) - i64::from(x < 0.0)
}

/// `te.approach(value, target, step)`: `value` moved towards `target` by at most `step`.
pub fn approach(value: f64, target: f64, step: f64) -> ApiResult<f64> {
    if step < 0.0 {
        return Err(ApiError::value(
            "te.approach: the step must not be negative",
        ));
    }
    if (target - value).abs() <= step {
        Ok(target)
    } else if target > value {
        Ok(value + step)
    } else {
        Ok(value - step)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floats_are_written_as_python_writes_them() {
        let cases = [
            (0.0, "0.0"),
            (-0.0, "-0.0"),
            (1.0, "1.0"),
            (-2.5, "-2.5"),
            (0.1, "0.1"),
            (1.0 / 3.0, "0.3333333333333333"),
            (0.0001, "0.0001"),
            (0.00001, "1e-05"),
            (1.5e-7, "1.5e-07"),
            (1e15, "1000000000000000.0"),
            (1e16, "1e+16"),
            (1.25e100, "1.25e+100"),
            (f64::MAX, "1.7976931348623157e+308"),
            (f64::INFINITY, "inf"),
            (f64::NEG_INFINITY, "-inf"),
            (f64::NAN, "nan"),
        ];
        for (value, text) in cases {
            assert_eq!(float_repr(value), text);
        }
    }

    #[test]
    fn number_functions() {
        assert_eq!(lerp(2.0, 6.0, 0.25), 3.0);
        assert_eq!(lerp(0.1, 0.3, 1.0), 0.3);
        assert_eq!(clamp(5.0, 0.0, 3.0), Ok(3.0));
        assert!(clamp(1.0, 2.0, 1.0).is_err());
        assert_eq!(remap(5.0, 0.0, 10.0, 100.0, 200.0), Ok(150.0));
        assert!(remap(1.0, 1.0, 1.0, 0.0, 1.0).is_err());
        assert_eq!(smoothstep(0.0, 2.0, 1.0), 0.5);
        assert_eq!(smoothstep(1.0, 1.0, 2.0), 1.0);
        assert_eq!(deg(rad(90.0)), 90.0);
        assert_eq!((sign(-3.0), sign(0.0), sign(f64::NAN)), (-1, 0, 0));
        assert_eq!(approach(0.0, 10.0, 3.0), Ok(3.0));
        assert_eq!(approach(9.0, 10.0, 3.0), Ok(10.0));
        assert_eq!(approach(0.0, -10.0, 3.0), Ok(-3.0));
        assert!(approach(0.0, 1.0, -1.0).is_err());
    }
}
