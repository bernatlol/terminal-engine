//! `math`, with the algorithms and the messages of CPython (`Modules/mathmodule.c`).

use std::f64::consts::PI;

use crate::ast::BinOp;

use super::super::Vm;
use super::super::args::{expected, takes};
use super::super::error::{ExcKind, VmResult, error, overflow, type_error, value_error};
use super::super::repr::float_repr;
use super::super::value::{Args, Native, Value};
use super::Attributes;

type R = VmResult<Value>;

unsafe extern "C" {
    safe fn erf(x: f64) -> f64;
    safe fn erfc(x: f64) -> f64;
}

fn range_error() -> Box<super::super::PyError> {
    error(ExcKind::OverflowError, "math range error")
}

fn domain_error() -> Box<super::super::PyError> {
    value_error("math domain error")
}

/// The only argument of a function, as a number.
fn one(vm: &mut Vm, args: &Args, name: &str) -> VmResult<f64> {
    args.no_keywords(&format!("math.{name}"))?;
    takes(&format!("math.{name}"), args.positional.len(), 1, 1)?;
    vm.real_arg(args.positional[0])
}

fn two(vm: &mut Vm, args: &Args, name: &str) -> VmResult<(f64, f64)> {
    args.no_keywords(&format!("math.{name}"))?;
    expected(name, args.positional.len(), 2, 2)?;
    Ok((
        vm.real_arg(args.positional[0])?,
        vm.real_arg(args.positional[1])?,
    ))
}

/// The checks of CPython's `math_1`: a NaN from a number is a domain error, an infinity from a
/// finite number a range error.
fn checked(x: f64, result: f64) -> R {
    if result.is_nan() && !x.is_nan() {
        return Err(domain_error());
    }
    if result.is_infinite() && x.is_finite() {
        return Err(range_error());
    }
    Ok(Value::Float(result))
}

/// A function that says what it expected of an argument outside its domain.
fn expects(what: &str, x: f64) -> Box<super::super::PyError> {
    value_error(format!("expected {what}, got {}", float_repr(x)))
}

macro_rules! simple {
    ($($function:ident($name:literal) = $body:expr),* $(,)?) => {$(
        fn $function(vm: &mut Vm, args: Args) -> R {
            let x = one(vm, &args, $name)?;
            let body: fn(f64) -> f64 = $body;
            checked(x, body(x))
        }
    )*};
}

simple! {
    atan("atan") = f64::atan,
    asinh("asinh") = f64::asinh,
    cbrt("cbrt") = f64::cbrt,
    cosh("cosh") = f64::cosh,
    sinh("sinh") = f64::sinh,
    tanh("tanh") = f64::tanh,
    exp("exp") = f64::exp,
    exp2("exp2") = f64::exp2,
    expm1("expm1") = f64::exp_m1,
    fabs("fabs") = f64::abs,
}

fn sqrt(vm: &mut Vm, args: Args) -> R {
    let x = one(vm, &args, "sqrt")?;
    if x < 0.0 {
        return Err(expects("a nonnegative input", x));
    }
    Ok(Value::Float(x.sqrt()))
}

fn trigonometry(x: f64, function: fn(f64) -> f64) -> R {
    if x.is_infinite() {
        return Err(expects("a finite input", x));
    }
    Ok(Value::Float(function(x)))
}

fn sin(vm: &mut Vm, args: Args) -> R {
    let x = one(vm, &args, "sin")?;
    trigonometry(x, f64::sin)
}

fn cos(vm: &mut Vm, args: Args) -> R {
    let x = one(vm, &args, "cos")?;
    trigonometry(x, f64::cos)
}

fn tan(vm: &mut Vm, args: Args) -> R {
    let x = one(vm, &args, "tan")?;
    trigonometry(x, f64::tan)
}

fn inverse(x: f64, function: fn(f64) -> f64) -> R {
    if !(-1.0..=1.0).contains(&x) && !x.is_nan() {
        return Err(expects("a number in range from -1 up to 1", x));
    }
    Ok(Value::Float(function(x)))
}

fn asin(vm: &mut Vm, args: Args) -> R {
    let x = one(vm, &args, "asin")?;
    inverse(x, f64::asin)
}

fn acos(vm: &mut Vm, args: Args) -> R {
    let x = one(vm, &args, "acos")?;
    inverse(x, f64::acos)
}

fn acosh(vm: &mut Vm, args: Args) -> R {
    let x = one(vm, &args, "acosh")?;
    if x < 1.0 {
        return Err(expects("argument value not less than 1", x));
    }
    Ok(Value::Float(x.acosh()))
}

fn atanh(vm: &mut Vm, args: Args) -> R {
    let x = one(vm, &args, "atanh")?;
    if x <= -1.0 || x >= 1.0 {
        return Err(expects("a number between -1 and 1", x));
    }
    Ok(Value::Float(x.atanh()))
}

fn log1p(vm: &mut Vm, args: Args) -> R {
    let x = one(vm, &args, "log1p")?;
    if x <= -1.0 {
        return Err(expects("argument value > -1", x));
    }
    Ok(Value::Float(x.ln_1p()))
}

/// A logarithm of a value; CPython only says which number it got when it was a float.
fn logarithm(vm: &mut Vm, value: Value, function: fn(f64) -> f64) -> VmResult<f64> {
    let value = vm.unwrap_int(value);
    let x = vm.real_arg(value)?;
    if x <= 0.0 {
        return Err(match value {
            Value::Float(_) => expects("a positive input", x),
            _ => value_error("expected a positive input"),
        });
    }
    Ok(function(x))
}

fn log(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("math.log")?;
    expected("log", args.positional.len(), 1, 2)?;
    let x = logarithm(vm, args.positional[0], f64::ln)?;
    match args.positional.get(1) {
        None => Ok(Value::Float(x)),
        Some(&base) => {
            let base = logarithm(vm, base, f64::ln)?;
            if base == 0.0 {
                return Err(error(ExcKind::ZeroDivisionError, "division by zero"));
            }
            Ok(Value::Float(x / base))
        }
    }
}

fn log2(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("math.log2")?;
    takes("math.log2", args.positional.len(), 1, 1)?;
    logarithm(vm, args.positional[0], f64::log2).map(Value::Float)
}

fn log10(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("math.log10")?;
    takes("math.log10", args.positional.len(), 1, 1)?;
    logarithm(vm, args.positional[0], f64::log10).map(Value::Float)
}

fn atan2(vm: &mut Vm, args: Args) -> R {
    let (y, x) = two(vm, &args, "atan2")?;
    Ok(Value::Float(y.atan2(x)))
}

fn copysign(vm: &mut Vm, args: Args) -> R {
    let (x, y) = two(vm, &args, "copysign")?;
    Ok(Value::Float(x.copysign(y)))
}

fn pow(vm: &mut Vm, args: Args) -> R {
    let (x, y) = two(vm, &args, "pow")?;
    let r;
    if !x.is_finite() || !y.is_finite() {
        r = if x.is_nan() {
            if y == 0.0 { 1.0 } else { x }
        } else if y.is_nan() {
            if x == 1.0 { 1.0 } else { y }
        } else if x.is_infinite() {
            let odd = y.is_finite() && y.abs() % 2.0 == 1.0;
            if y > 0.0 {
                if odd { x } else { x.abs() }
            } else if y == 0.0 {
                1.0
            } else if odd {
                0f64.copysign(x)
            } else {
                0.0
            }
        } else if x.abs() == 1.0 {
            1.0
        } else if y > 0.0 && x.abs() > 1.0 {
            y
        } else if y < 0.0 && x.abs() < 1.0 {
            -y
        } else {
            0.0
        };
    } else {
        r = x.powf(y);
        if r.is_nan() || (r.is_infinite() && x == 0.0) {
            return Err(domain_error());
        }
        if r.is_infinite() {
            return Err(range_error());
        }
    }
    Ok(Value::Float(r))
}

fn fmod(vm: &mut Vm, args: Args) -> R {
    let (x, y) = two(vm, &args, "fmod")?;
    if y.is_infinite() && x.is_finite() {
        return Ok(Value::Float(x));
    }
    let r = x % y;
    if r.is_nan() && !x.is_nan() && !y.is_nan() {
        return Err(domain_error());
    }
    Ok(Value::Float(r))
}

fn remainder(vm: &mut Vm, args: Args) -> R {
    let (x, y) = two(vm, &args, "remainder")?;
    let r = if x.is_finite() && y.is_finite() {
        if y == 0.0 {
            f64::NAN
        } else {
            let (absx, absy) = (x.abs(), y.abs());
            let m = absx % absy;
            let c = absy - m;
            let r = if m < c {
                m
            } else if m > c {
                -c
            } else {
                // Halfway: the even multiple wins.
                m - 2.0 * ((0.5 * (absx - m)) % absy)
            };
            1f64.copysign(x) * r
        }
    } else if x.is_nan() {
        x
    } else if y.is_nan() {
        y
    } else if x.is_infinite() {
        f64::NAN
    } else {
        x
    };
    if r.is_nan() && !x.is_nan() && !y.is_nan() {
        return Err(domain_error());
    }
    Ok(Value::Float(r))
}

fn degrees(vm: &mut Vm, args: Args) -> R {
    let x = one(vm, &args, "degrees")?;
    Ok(Value::Float(x * (180.0 / PI)))
}

fn radians(vm: &mut Vm, args: Args) -> R {
    let x = one(vm, &args, "radians")?;
    Ok(Value::Float(x * (PI / 180.0)))
}

// ----- Gamma -----

// The constants are written with all the digits of CPython's source.
#[allow(clippy::excessive_precision)]
const LANCZOS_G: f64 = 6.024680040776729583740234375;
#[allow(clippy::excessive_precision)]
const LANCZOS_NUMERATOR: [f64; 13] = [
    23531376880.410759688572007674451636754734846804940,
    42919803642.649098768957899047001988850926355848959,
    35711959237.355668049440185451547166705960488635843,
    17921034426.037209699919755754458931112671403265390,
    6039542586.3520280050642916443072979210699388420708,
    1439720407.3117216736632230727949123939715485786772,
    248874557.86205415651146038641322942321175649131719,
    31426415.585400194380614231628318205362874684987640,
    2876370.6289353724412254090516208496135991145378768,
    186056.26539522349504029498971604569928220784236328,
    8071.6720023658162106380029022722506138218516325024,
    210.82427775157934587250973392071336271166969580291,
    2.5066282746310002701649081771338373386264310793408,
];
const LANCZOS_DENOMINATOR: [f64; 13] = [
    0.0,
    39916800.0,
    120543840.0,
    150917976.0,
    105258076.0,
    45995730.0,
    13339535.0,
    2637558.0,
    357423.0,
    32670.0,
    1925.0,
    66.0,
    1.0,
];

fn lanczos_sum(x: f64) -> f64 {
    let (mut numerator, mut denominator) = (0.0, 0.0);
    if x < 5.0 {
        for i in (0..13).rev() {
            numerator = numerator * x + LANCZOS_NUMERATOR[i];
            denominator = denominator * x + LANCZOS_DENOMINATOR[i];
        }
    } else {
        for i in 0..13 {
            numerator = numerator / x + LANCZOS_NUMERATOR[i];
            denominator = denominator / x + LANCZOS_DENOMINATOR[i];
        }
    }
    numerator / denominator
}

/// `sin(pi * x)`, exact at the integers and halves.
fn sinpi(x: f64) -> f64 {
    let y = x.abs() % 2.0;
    let r = match (2.0 * y).round() as i32 {
        0 => (PI * y).sin(),
        1 => (PI * (y - 0.5)).cos(),
        2 => (PI * (1.0 - y)).sin(),
        3 => -(PI * (y - 1.5)).cos(),
        _ => (PI * (y - 2.0)).sin(),
    };
    1f64.copysign(x) * r
}

fn gamma(vm: &mut Vm, args: Args) -> R {
    let x = one(vm, &args, "gamma")?;
    let pole = || expects("a noninteger or positive integer", x);
    if !x.is_finite() {
        if x.is_nan() || x > 0.0 {
            return Ok(Value::Float(x));
        }
        return Err(pole());
    }
    if x == 0.0 || (x == x.floor() && x < 0.0) {
        return Err(pole());
    }
    if x == x.floor() && x <= 23.0 {
        let mut factorial = 1.0;
        for i in 2..x as u32 {
            factorial *= f64::from(i);
        }
        return Ok(Value::Float(factorial));
    }
    let absx = x.abs();
    let done = |r: f64| {
        if r.is_infinite() {
            Err(range_error())
        } else {
            Ok(Value::Float(r))
        }
    };
    if absx < 1e-20 {
        return done(1.0 / x);
    }
    if absx > 200.0 {
        return if x < 0.0 {
            done(0.0 / sinpi(x))
        } else {
            Err(range_error())
        };
    }
    let half = LANCZOS_G - 0.5;
    let y = absx + half;
    let mut z = if absx > half {
        (y - absx) - half
    } else {
        (y - half) - absx
    };
    z = z * LANCZOS_G / y;
    let mut r;
    if x < 0.0 {
        r = -PI / sinpi(absx) / absx * y.exp() / lanczos_sum(absx);
        r -= z * r;
        if absx < 140.0 {
            r /= y.powf(absx - 0.5);
        } else {
            let root = y.powf(absx / 2.0 - 0.25);
            r /= root;
            r /= root;
        }
    } else {
        r = lanczos_sum(absx) / y.exp();
        r += z * r;
        if absx < 140.0 {
            r *= y.powf(absx - 0.5);
        } else {
            let root = y.powf(absx / 2.0 - 0.25);
            r *= root;
            r *= root;
        }
    }
    done(r)
}

fn lgamma(vm: &mut Vm, args: Args) -> R {
    let x = one(vm, &args, "lgamma")?;
    if !x.is_finite() {
        return Ok(Value::Float(if x.is_nan() { x } else { f64::INFINITY }));
    }
    if x == x.floor() && x <= 2.0 {
        if x <= 0.0 {
            return Err(expects("a noninteger or positive integer", x));
        }
        return Ok(Value::Float(0.0));
    }
    let absx = x.abs();
    if absx < 1e-20 {
        return Ok(Value::Float(-absx.ln()));
    }
    let mut r = lanczos_sum(absx).ln() - LANCZOS_G;
    r += (absx - 0.5) * ((absx + LANCZOS_G - 0.5).ln() - 1.0);
    if x < 0.0 {
        r = 1.144_729_885_849_400_2 - sinpi(absx).abs().ln() - absx.ln() - r;
    }
    if r.is_infinite() {
        return Err(range_error());
    }
    Ok(Value::Float(r))
}

fn error_function(vm: &mut Vm, args: Args) -> R {
    Ok(Value::Float(erf(one(vm, &args, "erf")?)))
}

fn complementary_error_function(vm: &mut Vm, args: Args) -> R {
    Ok(Value::Float(erfc(one(vm, &args, "erfc")?)))
}

// ----- Parts of floats -----

fn isfinite(vm: &mut Vm, args: Args) -> R {
    Ok(Value::Bool(one(vm, &args, "isfinite")?.is_finite()))
}

fn isinf(vm: &mut Vm, args: Args) -> R {
    Ok(Value::Bool(one(vm, &args, "isinf")?.is_infinite()))
}

fn isnan(vm: &mut Vm, args: Args) -> R {
    Ok(Value::Bool(one(vm, &args, "isnan")?.is_nan()))
}

fn isclose(vm: &mut Vm, mut args: Args) -> R {
    let relative = args.keyword("rel_tol");
    let absolute = args.keyword("abs_tol");
    args.by_name("isclose", &["a", "b"], 2)?;
    let a = vm.real_arg(args.positional[0])?;
    let b = vm.real_arg(args.positional[1])?;
    let relative = relative.map_or(Ok(1e-9), |v| vm.real_arg(v))?;
    let absolute = absolute.map_or(Ok(0.0), |v| vm.real_arg(v))?;
    if relative < 0.0 || absolute < 0.0 {
        return Err(value_error("tolerances must be non-negative"));
    }
    if a == b {
        return Ok(Value::Bool(true));
    }
    if a.is_infinite() || b.is_infinite() {
        return Ok(Value::Bool(false));
    }
    let difference = (b - a).abs();
    Ok(Value::Bool(
        difference <= (relative * b).abs()
            || difference <= (relative * a).abs()
            || difference <= absolute,
    ))
}

/// The mantissa in `[0.5, 1)` and the exponent of a number.
fn split(x: f64) -> (f64, i32) {
    if x == 0.0 || !x.is_finite() {
        return (x, 0);
    }
    let bits = x.to_bits();
    let exponent = ((bits >> 52) & 0x7ff) as i32;
    if exponent == 0 {
        // A subnormal: made normal first.
        let (mantissa, e) = split(x * f64::from_bits(0x43f0_0000_0000_0000));
        return (mantissa, e - 64);
    }
    let mantissa = f64::from_bits((bits & !(0x7ff << 52)) | (1022 << 52));
    (mantissa, exponent - 1022)
}

/// `x * 2**n`, rounded once.
fn scale(mut x: f64, mut n: i32) -> f64 {
    let large = f64::from_bits(0x7fe0_0000_0000_0000);
    let small = f64::from_bits(0x0010_0000_0000_0000) * f64::from_bits(0x4340_0000_0000_0000);
    if n > 1023 {
        x *= large;
        n -= 1023;
        if n > 1023 {
            x *= large;
            n = (n - 1023).min(1023);
        }
    } else if n < -1022 {
        x *= small;
        n += 969;
        if n < -1022 {
            x *= small;
            n = (n + 969).max(-1022);
        }
    }
    x * f64::from_bits(((1023 + n) as u64) << 52)
}

fn frexp(vm: &mut Vm, args: Args) -> R {
    let (mantissa, exponent) = split(one(vm, &args, "frexp")?);
    Ok(vm.tuple(vec![
        Value::Float(mantissa),
        Value::Int(i64::from(exponent)),
    ]))
}

fn ldexp(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("math.ldexp")?;
    expected("ldexp", args.positional.len(), 2, 2)?;
    let x = vm.real_arg(args.positional[0])?;
    let exponent = match vm.unwrap_int(args.positional[1]) {
        Value::Int(i) => i,
        Value::Bool(b) => i64::from(b),
        _ => return Err(type_error("Expected an int as second argument to ldexp.")),
    };
    if x == 0.0 || !x.is_finite() {
        return Ok(Value::Float(x));
    }
    let r = scale(x, exponent.clamp(-4000, 4000) as i32);
    if r.is_infinite() {
        return Err(range_error());
    }
    Ok(Value::Float(r))
}

fn modf(vm: &mut Vm, args: Args) -> R {
    let x = one(vm, &args, "modf")?;
    let (fraction, whole) = if x.is_infinite() {
        (0f64.copysign(x), x)
    } else if x.is_nan() {
        (x, x)
    } else {
        ((x - x.trunc()).copysign(x), x.trunc())
    };
    Ok(vm.tuple(vec![Value::Float(fraction), Value::Float(whole)]))
}

fn next_up_or_down(x: f64, towards: f64, steps: u64) -> f64 {
    if x.is_nan() {
        return x;
    }
    if towards.is_nan() {
        return towards;
    }
    // Floats in order are their bits in order, with the negative ones mirrored.
    let order = |f: f64| {
        let bits = f.to_bits() as i64;
        if bits < 0 {
            i64::MIN.wrapping_sub(bits)
        } else {
            bits
        }
    };
    let (from, to) = (i128::from(order(x)), i128::from(order(towards)));
    if from == to {
        return towards;
    }
    let distance = (to - from).unsigned_abs();
    if u128::from(steps) >= distance {
        return towards;
    }
    let at = if to > from {
        from + i128::from(steps)
    } else {
        from - i128::from(steps)
    } as i64;
    let bits = if at < 0 {
        i64::MIN.wrapping_sub(at)
    } else {
        at
    };
    let result = f64::from_bits(bits as u64);
    // Coming up to zero from below gives the negative one.
    if result == 0.0 {
        0f64.copysign(x)
    } else {
        result
    }
}

fn nextafter(vm: &mut Vm, mut args: Args) -> R {
    let steps = args.keyword("steps").filter(|v| !matches!(v, Value::None));
    args.no_more_keywords("nextafter")?;
    let (x, y) = two(vm, &args, "nextafter")?;
    let steps = match steps {
        Some(value) => {
            let value = vm.unwrap_int(value);
            let steps = vm.index_arg(value)?;
            u64::try_from(steps).map_err(|_| value_error("steps must be a non-negative integer"))?
        }
        None => 1,
    };
    if steps == 0 {
        return Ok(Value::Float(x));
    }
    Ok(Value::Float(next_up_or_down(x, y, steps)))
}

fn ulp(vm: &mut Vm, args: Args) -> R {
    let x = one(vm, &args, "ulp")?;
    if x.is_nan() {
        return Ok(Value::Float(x));
    }
    let x = x.abs();
    if x.is_infinite() {
        return Ok(Value::Float(x));
    }
    let above = x.next_up();
    Ok(Value::Float(if above.is_infinite() {
        x - x.next_down()
    } else {
        above - x
    }))
}

// ----- Rounding to integers -----

fn to_int(f: f64) -> R {
    if f.is_nan() {
        return Err(value_error("cannot convert float NaN to integer"));
    }
    if f.is_infinite() {
        return Err(error(
            ExcKind::OverflowError,
            "cannot convert float infinity to integer",
        ));
    }
    let limit = 2f64.powi(63);
    if !(-limit..limit).contains(&f) {
        return Err(overflow());
    }
    Ok(Value::Int(f as i64))
}

fn round_to_int(vm: &mut Vm, args: &Args, name: &str, round: fn(f64) -> f64) -> R {
    args.no_keywords(&format!("math.{name}"))?;
    takes(&format!("math.{name}"), args.positional.len(), 1, 1)?;
    // An object says what these give for it, whatever that is.
    if let Some(result) = vm.ask_number(args.positional[0], &format!("__{name}__"))? {
        return Ok(result);
    }
    match vm.unwrap_int(args.positional[0]) {
        Value::Int(i) => Ok(Value::Int(i)),
        Value::Bool(b) => Ok(Value::Int(i64::from(b))),
        Value::Float(f) => to_int(round(f)),
        other => {
            if name == "trunc" {
                return Err(type_error(format!(
                    "type {} doesn't define __trunc__ method",
                    vm.type_name(other)
                )));
            }
            let number = vm.real_arg(other)?;
            to_int(round(number))
        }
    }
}

fn floor(vm: &mut Vm, args: Args) -> R {
    round_to_int(vm, &args, "floor", f64::floor)
}

fn ceil(vm: &mut Vm, args: Args) -> R {
    round_to_int(vm, &args, "ceil", f64::ceil)
}

fn trunc(vm: &mut Vm, args: Args) -> R {
    round_to_int(vm, &args, "trunc", f64::trunc)
}

// ----- Integers -----

fn integer(vm: &mut Vm, value: Value) -> VmResult<i64> {
    let value = vm.unwrap_int(value);
    let value = vm.integral_arg(value)?;
    vm.index_arg(value)
}

fn factorial(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("math.factorial")?;
    takes("math.factorial", args.positional.len(), 1, 1)?;
    let n = integer(vm, args.positional[0])?;
    if n < 0 {
        return Err(value_error("factorial() not defined for negative values"));
    }
    (2..=n)
        .try_fold(1i64, |acc, i| acc.checked_mul(i))
        .map(Value::Int)
        .ok_or_else(overflow)
}

fn isqrt(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("math.isqrt")?;
    takes("math.isqrt", args.positional.len(), 1, 1)?;
    let n = integer(vm, args.positional[0])?;
    if n < 0 {
        return Err(value_error("isqrt() argument must be nonnegative"));
    }
    Ok(Value::Int(n.unsigned_abs().isqrt() as i64))
}

fn comb(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("math.comb")?;
    expected("comb", args.positional.len(), 2, 2)?;
    let n = integer(vm, args.positional[0])?;
    let k = integer(vm, args.positional[1])?;
    if n < 0 {
        return Err(value_error("n must be a non-negative integer"));
    }
    if k < 0 {
        return Err(value_error("k must be a non-negative integer"));
    }
    if k > n {
        return Ok(Value::Int(0));
    }
    let k = k.min(n - k);
    let mut result = 1i128;
    for i in 1..=k {
        // Exact at each step: it is the number of ways to choose `i` of `n - k + i`.
        result = result * i128::from(n - k + i) / i128::from(i);
        if result > i128::from(i64::MAX) {
            return Err(overflow());
        }
        vm.work(1)?;
    }
    Ok(Value::Int(result as i64))
}

fn perm(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("math.perm")?;
    expected("perm", args.positional.len(), 1, 2)?;
    let n = integer(vm, args.positional[0])?;
    let k = match args.positional.get(1) {
        None | Some(Value::None) => {
            if n < 0 {
                return Err(value_error("factorial() not defined for negative values"));
            }
            n
        }
        Some(&k) => integer(vm, k)?,
    };
    if n < 0 {
        return Err(value_error("n must be a non-negative integer"));
    }
    if k < 0 {
        return Err(value_error("k must be a non-negative integer"));
    }
    if k > n {
        return Ok(Value::Int(0));
    }
    let mut result = 1i64;
    for i in 0..k {
        result = result.checked_mul(n - i).ok_or_else(overflow)?;
        vm.work(1)?;
    }
    Ok(Value::Int(result))
}

fn greatest(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

fn gcd(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("math.gcd")?;
    let mut result = 0u64;
    for &value in &args.positional {
        result = greatest(result, integer(vm, value)?.unsigned_abs());
    }
    i64::try_from(result)
        .map(Value::Int)
        .map_err(|_| overflow())
}

fn lcm(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("math.lcm")?;
    let mut result = 1u64;
    for &value in &args.positional {
        let n = integer(vm, value)?.unsigned_abs();
        result = if n == 0 || result == 0 {
            0
        } else {
            (result / greatest(result, n))
                .checked_mul(n)
                .ok_or_else(overflow)?
        };
    }
    i64::try_from(result)
        .map(Value::Int)
        .map_err(|_| overflow())
}

// ----- Sums and products -----

fn prod(vm: &mut Vm, mut args: Args) -> R {
    let start = args.keyword("start");
    args.no_more_keywords("prod")?;
    takes("math.prod", args.positional.len(), 1, 1)?;
    let roots = vm.roots.len();
    let iterator = vm.iterator(args.positional[0])?;
    vm.roots.push(iterator);
    let slot = vm.roots.len();
    let mut total = start.unwrap_or(Value::Int(1));
    vm.roots.push(total);
    while let Some(item) = vm.next_in_loop(iterator)? {
        total = vm.binary_op(BinOp::Mul, total, item, false)?;
        vm.roots[slot] = total;
    }
    vm.roots.truncate(roots);
    Ok(total)
}

/// The sum of two floats and what rounding lost.
fn fast_sum(a: f64, b: f64) -> (f64, f64) {
    let x = a + b;
    (x, (a - x) + b)
}

fn exact_sum(a: f64, b: f64) -> (f64, f64) {
    let x = a + b;
    let z = x - a;
    (x, (a - (x - z)) + (b - z))
}

fn exact_product(a: f64, b: f64) -> (f64, f64) {
    let z = a * b;
    (z, a.mul_add(b, -z))
}

/// The items of an iterable as numbers.
fn numbers(vm: &mut Vm, iterable: Value) -> VmResult<Vec<f64>> {
    let items = vm.sequence_items(iterable)?;
    // Converting one can run code that drops the others.
    let roots = vm.root_all(&items);
    let numbers = items.into_iter().map(|v| vm.real_arg(v)).collect();
    vm.roots.truncate(roots);
    numbers
}

fn fsum(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("math.fsum")?;
    takes("math.fsum", args.positional.len(), 1, 1)?;
    let values = numbers(vm, args.positional[0])?;
    let mut partials: Vec<f64> = Vec::new();
    let (mut special_sum, mut inf_sum) = (0.0, 0.0);
    for value in values {
        let mut x = value;
        let mut kept = 0;
        for j in 0..partials.len() {
            let mut y = partials[j];
            if x.abs() < y.abs() {
                std::mem::swap(&mut x, &mut y);
            }
            let hi = x + y;
            let lo = y - (hi - x);
            if lo != 0.0 {
                partials[kept] = lo;
                kept += 1;
            }
            x = hi;
        }
        partials.truncate(kept);
        if x != 0.0 {
            if !x.is_finite() {
                // A finite input whose sum is not: the sum overflowed.
                if value.is_finite() {
                    return Err(error(
                        ExcKind::OverflowError,
                        "intermediate overflow in fsum",
                    ));
                }
                if value.is_infinite() {
                    inf_sum += value;
                }
                special_sum += value;
                partials.clear();
            } else {
                partials.push(x);
            }
        }
        vm.work(1)?;
    }
    if special_sum != 0.0 {
        if f64::is_nan(inf_sum) {
            return Err(value_error("-inf + inf in fsum"));
        }
        return Ok(Value::Float(special_sum));
    }
    let mut n = partials.len();
    let mut hi = 0.0;
    if n > 0 {
        n -= 1;
        hi = partials[n];
        let mut lo = 0.0;
        while n > 0 {
            let x = hi;
            n -= 1;
            let y = partials[n];
            hi = x + y;
            lo = y - (hi - x);
            if lo != 0.0 {
                break;
            }
        }
        // Round half to even across the partials.
        if n > 0 && ((lo < 0.0 && partials[n - 1] < 0.0) || (lo > 0.0 && partials[n - 1] > 0.0)) {
            let y = lo * 2.0;
            let x = hi + y;
            if y == x - hi {
                hi = x;
            }
        }
    }
    Ok(Value::Float(hi))
}

/// The length of a vector, to the last bit, as CPython's `vector_norm` finds it.
fn norm(values: &mut [f64]) -> f64 {
    let mut max = 0.0f64;
    let mut found_nan = false;
    for v in values.iter_mut() {
        *v = v.abs();
        found_nan |= v.is_nan();
        if *v > max {
            max = *v;
        }
    }
    norm_of(values, max, found_nan)
}

fn norm_of(values: &mut [f64], max: f64, found_nan: bool) -> f64 {
    if max.is_infinite() {
        return max;
    }
    if found_nan {
        return f64::NAN;
    }
    if max == 0.0 || values.len() <= 1 {
        return max;
    }
    let (_, exponent) = split(max);
    if exponent < -1023 {
        for v in values.iter_mut() {
            *v /= f64::MIN_POSITIVE;
        }
        return f64::MIN_POSITIVE * norm_of(values, max / f64::MIN_POSITIVE, found_nan);
    }
    let factor = scale(1.0, -exponent);
    let (mut sum, mut frac1, mut frac2) = (1.0, 0.0, 0.0);
    for &v in values.iter() {
        let x = v * factor;
        let product = exact_product(x, x);
        let added = fast_sum(sum, product.0);
        sum = added.0;
        frac1 += product.1;
        frac2 += added.1;
    }
    let mut h = (sum - 1.0 + (frac1 + frac2)).sqrt();
    let product = exact_product(-h, h);
    let added = fast_sum(sum, product.0);
    sum = added.0;
    frac1 += product.1;
    frac2 += added.1;
    let x = sum - 1.0 + (frac1 + frac2);
    h += x / (2.0 * h);
    h / factor
}

fn hypot(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("math.hypot")?;
    let mut values = Vec::with_capacity(args.positional.len());
    for &value in &args.positional {
        values.push(vm.real_arg(value)?);
    }
    Ok(Value::Float(norm(&mut values)))
}

fn dist(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("math.dist")?;
    expected("dist", args.positional.len(), 2, 2)?;
    let p = numbers(vm, args.positional[0])?;
    let q = numbers(vm, args.positional[1])?;
    if p.len() != q.len() {
        return Err(value_error(
            "both points must have the same number of dimensions",
        ));
    }
    let mut differences: Vec<f64> = p.iter().zip(&q).map(|(a, b)| a - b).collect();
    Ok(Value::Float(norm(&mut differences)))
}

fn sumprod(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("math.sumprod")?;
    expected("sumprod", args.positional.len(), 2, 2)?;
    let roots = vm.roots.len();
    let p = vm.sequence_items(args.positional[0])?;
    vm.roots.extend_from_slice(&p);
    let q = vm.sequence_items(args.positional[1])?;
    vm.roots.extend_from_slice(&q);
    if p.len() != q.len() {
        return Err(value_error("Inputs are not the same length"));
    }
    let number = |v: Value| match v {
        Value::Float(f) => Some(f),
        Value::Int(i) => Some(i as f64),
        _ => None,
    };
    let floats = p.iter().chain(&q).any(|v| matches!(v, Value::Float(_)))
        && p.iter()
            .zip(&q)
            .all(|(&a, &b)| number(a).is_some() && number(b).is_some());
    if floats {
        // Three words of precision, as CPython keeps.
        let (mut hi, mut lo, mut tiny) = (0.0, 0.0, 0.0);
        for (&a, &b) in p.iter().zip(&q) {
            let (a, b) = (number(a).unwrap_or(0.0), number(b).unwrap_or(0.0));
            let product = exact_product(a, b);
            let top = exact_sum(hi, product.0);
            let middle = exact_sum(lo, product.1);
            let low = exact_sum(middle.0, top.1);
            hi = top.0;
            lo = low.0;
            tiny += middle.1 + low.1;
        }
        let last = exact_sum(lo, hi);
        let exact = tiny + last.1 + last.0;
        if exact.is_finite() {
            vm.roots.truncate(roots);
            return Ok(Value::Float(exact));
        }
    }
    let slot = vm.roots.len();
    let mut total = Value::Int(0);
    vm.roots.push(total);
    for (&a, &b) in p.iter().zip(&q) {
        vm.work(1)?;
        let product = vm.binary_op(BinOp::Mul, a, b, false)?;
        vm.roots.push(product);
        total = vm.binary_op(BinOp::Add, total, product, false)?;
        vm.roots.pop();
        vm.roots[slot] = total;
    }
    vm.roots.truncate(roots);
    Ok(total)
}

macro_rules! table {
    ($($name:literal => $func:path),* $(,)?) => {
        static FUNCTIONS: &[Native] = &[$(Native { name: $name, func: $func }),*];
    };
}

table! {
    "acos" => acos, "acosh" => acosh, "asin" => asin, "asinh" => asinh, "atan" => atan,
    "atan2" => atan2, "atanh" => atanh, "cbrt" => cbrt, "ceil" => ceil, "comb" => comb,
    "copysign" => copysign, "cos" => cos, "cosh" => cosh, "degrees" => degrees, "dist" => dist,
    "erf" => error_function, "erfc" => complementary_error_function, "exp" => exp,
    "exp2" => exp2, "expm1" => expm1, "fabs" => fabs, "factorial" => factorial, "floor" => floor,
    "fmod" => fmod, "frexp" => frexp, "fsum" => fsum, "gamma" => gamma, "gcd" => gcd,
    "hypot" => hypot, "isclose" => isclose, "isfinite" => isfinite, "isinf" => isinf,
    "isnan" => isnan, "isqrt" => isqrt, "lcm" => lcm, "ldexp" => ldexp, "lgamma" => lgamma,
    "log" => log, "log10" => log10, "log1p" => log1p, "log2" => log2, "modf" => modf,
    "nextafter" => nextafter, "perm" => perm, "pow" => pow, "prod" => prod,
    "radians" => radians, "remainder" => remainder, "sin" => sin, "sinh" => sinh,
    "sqrt" => sqrt, "sumprod" => sumprod, "tan" => tan, "tanh" => tanh, "trunc" => trunc,
    "ulp" => ulp,
}

pub(super) fn setup(_vm: &mut Vm) -> Attributes {
    let mut attributes = super::natives(FUNCTIONS);
    attributes.extend([
        ("pi", Value::Float(PI)),
        ("e", Value::Float(std::f64::consts::E)),
        ("tau", Value::Float(std::f64::consts::TAU)),
        ("inf", Value::Float(f64::INFINITY)),
        ("nan", Value::Float(f64::NAN)),
    ]);
    attributes
}
