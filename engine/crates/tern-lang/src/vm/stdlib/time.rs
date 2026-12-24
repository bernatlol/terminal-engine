//! `time`: the clocks and `sleep`.

use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::super::Vm;
use super::super::args::takes;
use super::super::error::{ExcKind, VmResult, error, type_error, value_error};
use super::super::value::{Args, Native, Value};
use super::Attributes;

type R = VmResult<Value>;

/// How long a sleep goes without asking whether the script has to stop.
const SLICE: Duration = Duration::from_millis(10);

fn no_arguments(args: &Args, name: &str) -> VmResult<()> {
    args.no_keywords(name)?;
    takes(name, args.positional.len(), 0, 0)
}

fn since_epoch() -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
}

/// The time on a clock that only goes forward, counted from the first time it was read.
fn elapsed() -> Duration {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed()
}

fn nanoseconds(time: Duration) -> Value {
    Value::Int(i64::try_from(time.as_nanos()).unwrap_or(i64::MAX))
}

fn time(_vm: &mut Vm, args: Args) -> R {
    no_arguments(&args, "time.time")?;
    Ok(Value::Float(since_epoch().as_secs_f64()))
}

fn time_ns(_vm: &mut Vm, args: Args) -> R {
    no_arguments(&args, "time.time_ns")?;
    Ok(nanoseconds(since_epoch()))
}

fn monotonic(_vm: &mut Vm, args: Args) -> R {
    no_arguments(&args, "time.monotonic")?;
    Ok(Value::Float(elapsed().as_secs_f64()))
}

fn monotonic_ns(_vm: &mut Vm, args: Args) -> R {
    no_arguments(&args, "time.monotonic_ns")?;
    Ok(nanoseconds(elapsed()))
}

fn perf_counter(_vm: &mut Vm, args: Args) -> R {
    no_arguments(&args, "time.perf_counter")?;
    Ok(Value::Float(elapsed().as_secs_f64()))
}

fn perf_counter_ns(_vm: &mut Vm, args: Args) -> R {
    no_arguments(&args, "time.perf_counter_ns")?;
    Ok(nanoseconds(elapsed()))
}

/// Sleeps in short slices, so that the script can be interrupted while it sleeps.
fn sleep(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("time.sleep")?;
    takes("time.sleep", args.positional.len(), 1, 1)?;
    let value = vm.unwrap_int(args.positional[0]);
    let seconds = match value {
        Value::Float(f) => f,
        Value::Int(i) => i as f64,
        Value::Bool(b) => f64::from(u8::from(b)),
        other => {
            return Err(type_error(format!(
                "'{}' object cannot be interpreted as an integer or float",
                vm.type_name(other)
            )));
        }
    };
    if seconds.is_nan() {
        return Err(value_error("Invalid value NaN (not a number)"));
    }
    if seconds < 0.0 {
        return Err(value_error("sleep length must be non-negative"));
    }
    if seconds > 9e9 {
        return Err(error(
            ExcKind::OverflowError,
            "timestamp out of range for platform time_t",
        ));
    }
    let end = Instant::now() + Duration::from_secs_f64(seconds);
    loop {
        vm.check_interrupt()?;
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        std::thread::sleep(left.min(SLICE));
    }
    Ok(Value::None)
}

macro_rules! table {
    ($($name:literal => $func:path),* $(,)?) => {
        static FUNCTIONS: &[Native] = &[$(Native { name: $name, func: $func }),*];
    };
}

table! {
    "time" => time, "time_ns" => time_ns, "monotonic" => monotonic,
    "monotonic_ns" => monotonic_ns, "perf_counter" => perf_counter,
    "perf_counter_ns" => perf_counter_ns, "sleep" => sleep,
}

pub(super) fn setup(_vm: &mut Vm) -> Attributes {
    super::natives(FUNCTIONS)
}
