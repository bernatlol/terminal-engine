//! `sys`, and the streams that are `sys.stdin`, `sys.stdout` and `sys.stderr`.

use std::any::Any;

use super::super::Vm;
use super::super::args::{expected, takes};
use super::super::error::{ExcKind, VmResult, error, type_error};
use super::super::native::{ClassSpec, Construct, PropertySpec};
use super::super::value::{Args, Native, Value};
use super::Attributes;

type R = VmResult<Value>;

/// Which of the streams of the program an object is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stream {
    In,
    Out,
    Err,
}

fn stream_of(vm: &Vm, args: &Args) -> VmResult<Stream> {
    vm.payload::<Stream>(args.get(0))
        .copied()
        .ok_or_else(|| type_error("not a standard stream"))
}

fn method(args: &Args, name: &str, min: usize, max: usize) -> VmResult<()> {
    args.no_keywords(name)?;
    takes(name, args.positional.len() - 1, min, max)
}

fn unsupported(what: &str) -> Box<super::super::PyError> {
    error(ExcKind::OSError, format!("not {what}"))
}

fn write(vm: &mut Vm, args: Args) -> R {
    method(&args, "TextIOWrapper.write", 1, 1)?;
    let Some(text) = vm.text(args.positional[1]) else {
        return Err(type_error(format!(
            "write() argument must be str, not {}",
            vm.argument_type(args.positional[1])
        )));
    };
    match stream_of(vm, &args)? {
        Stream::Out => vm.write_out(&text)?,
        Stream::Err => vm.write_err(&text)?,
        Stream::In => return Err(unsupported("writable")),
    }
    Ok(Value::Int(text.chars().count() as i64))
}

fn writelines(vm: &mut Vm, args: Args) -> R {
    method(&args, "TextIOWrapper.writelines", 1, 1)?;
    let stream = stream_of(vm, &args)?;
    let items = vm.sequence_items(args.positional[1])?;
    for item in items {
        vm.work(1)?;
        let Some(text) = vm.text(item) else {
            return Err(type_error(format!(
                "write() argument must be str, not {}",
                vm.argument_type(item)
            )));
        };
        match stream {
            Stream::Out => vm.write_out(&text)?,
            Stream::Err => vm.write_err(&text)?,
            Stream::In => return Err(unsupported("writable")),
        }
    }
    Ok(Value::None)
}

fn flush(vm: &mut Vm, args: Args) -> R {
    method(&args, "TextIOWrapper.flush", 0, 0)?;
    match stream_of(vm, &args)? {
        Stream::Out => vm.flush()?,
        Stream::Err => vm.flush_err()?,
        Stream::In => {}
    }
    Ok(Value::None)
}

/// A line of the input with its newline, empty at the end.
fn input_line(vm: &mut Vm, args: &Args) -> VmResult<String> {
    if stream_of(vm, args)? != Stream::In {
        return Err(unsupported("readable"));
    }
    vm.read_input()
}

fn readline(vm: &mut Vm, args: Args) -> R {
    method(&args, "TextIOWrapper.readline", 0, 1)?;
    let line = input_line(vm, &args)?;
    Ok(vm.string(line))
}

fn read_all(vm: &mut Vm, args: &Args) -> VmResult<Vec<String>> {
    let mut lines = Vec::new();
    let mut size = 0;
    loop {
        let line = input_line(vm, args)?;
        if line.is_empty() {
            return Ok(lines);
        }
        size += line.len();
        vm.check_memory(size)?;
        lines.push(line);
        vm.work(1)?;
    }
}

fn read(vm: &mut Vm, args: Args) -> R {
    method(&args, "TextIOWrapper.read", 0, 1)?;
    let text = read_all(vm, &args)?.concat();
    Ok(vm.string(text))
}

fn readlines(vm: &mut Vm, args: Args) -> R {
    method(&args, "TextIOWrapper.readlines", 0, 1)?;
    let lines = read_all(vm, &args)?;
    let lines = lines.into_iter().map(|l| vm.string(l)).collect();
    Ok(vm.list(lines))
}

fn iter(_vm: &mut Vm, args: Args) -> R {
    method(&args, "TextIOWrapper.__iter__", 0, 0)?;
    Ok(args.positional[0])
}

fn next(vm: &mut Vm, args: Args) -> R {
    method(&args, "TextIOWrapper.__next__", 0, 0)?;
    let line = input_line(vm, &args)?;
    if line.is_empty() {
        return Err(error(ExcKind::StopIteration, ""));
    }
    Ok(vm.string(line))
}

fn isatty(vm: &mut Vm, args: Args) -> R {
    method(&args, "TextIOWrapper.isatty", 0, 0)?;
    use std::io::IsTerminal;
    Ok(Value::Bool(match stream_of(vm, &args)? {
        Stream::In => std::io::stdin().is_terminal(),
        Stream::Out => std::io::stdout().is_terminal(),
        Stream::Err => std::io::stderr().is_terminal(),
    }))
}

fn name_of(stream: Stream) -> (&'static str, &'static str) {
    match stream {
        Stream::In => ("<stdin>", "r"),
        Stream::Out => ("<stdout>", "w"),
        Stream::Err => ("<stderr>", "w"),
    }
}

fn repr(vm: &mut Vm, args: Args) -> R {
    let (name, mode) = name_of(stream_of(vm, &args)?);
    Ok(vm.string(format!(
        "<_io.TextIOWrapper name='{name}' mode='{mode}' encoding='utf-8'>"
    )))
}

fn name(vm: &mut Vm, args: Args) -> R {
    let (name, _) = name_of(stream_of(vm, &args)?);
    Ok(vm.string(name))
}

fn mode(vm: &mut Vm, args: Args) -> R {
    let (_, mode) = name_of(stream_of(vm, &args)?);
    Ok(vm.string(mode))
}

fn encoding(vm: &mut Vm, _args: Args) -> R {
    Ok(vm.string("utf-8"))
}

fn closed(_vm: &mut Vm, _args: Args) -> R {
    Ok(Value::Bool(false))
}

static STREAM: ClassSpec = ClassSpec {
    construct: Construct::Never,
    methods: &[
        Native {
            name: "write",
            func: write,
        },
        Native {
            name: "writelines",
            func: writelines,
        },
        Native {
            name: "flush",
            func: flush,
        },
        Native {
            name: "read",
            func: read,
        },
        Native {
            name: "readline",
            func: readline,
        },
        Native {
            name: "readlines",
            func: readlines,
        },
        Native {
            name: "isatty",
            func: isatty,
        },
        Native {
            name: "__iter__",
            func: iter,
        },
        Native {
            name: "__next__",
            func: next,
        },
        Native {
            name: "__repr__",
            func: repr,
        },
    ],
    properties: &[
        PropertySpec {
            get: Native {
                name: "name",
                func: name,
            },
            set: None,
        },
        PropertySpec {
            get: Native {
                name: "mode",
                func: mode,
            },
            set: None,
        },
        PropertySpec {
            get: Native {
                name: "encoding",
                func: encoding,
            },
            set: None,
        },
        PropertySpec {
            get: Native {
                name: "closed",
                func: closed,
            },
            set: None,
        },
    ],
    ..ClassSpec::new("TextIOWrapper")
};

// ----- Functions -----

fn exit(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("sys.exit")?;
    expected("exit", args.positional.len(), 0, 1)?;
    let class = vm.exc_types[ExcKind::SystemExit as usize];
    // `sys.exit(None)` is `sys.exit()`.
    let mut positional = args.positional;
    positional.retain(|value| !matches!(value, Value::None));
    let value = vm.construct_exception(
        class,
        ExcKind::SystemExit,
        Args {
            positional,
            keywords: Vec::new(),
        },
    )?;
    Err(vm.raised(value))
}

fn getrecursionlimit(_vm: &mut Vm, args: Args) -> R {
    args.no_keywords("sys.getrecursionlimit")?;
    takes("sys.getrecursionlimit", args.positional.len(), 0, 0)?;
    Ok(Value::Int(super::super::RECURSION_LIMIT as i64))
}

static FUNCTIONS: &[Native] = &[
    Native {
        name: "exit",
        func: exit,
    },
    Native {
        name: "getrecursionlimit",
        func: getrecursionlimit,
    },
];

const PLATFORM: &str = if cfg!(windows) {
    "win32"
} else if cfg!(target_os = "macos") {
    "darwin"
} else {
    "linux"
};

pub(super) fn setup(vm: &mut Vm) -> Attributes {
    let mut attributes = super::natives(FUNCTIONS);
    let class = vm.make_native_class(&STREAM, "_io", None);
    let mut streams = [Value::None; 3];
    for (place, stream) in streams
        .iter_mut()
        .zip([Stream::In, Stream::Out, Stream::Err])
    {
        let object = vm.new_instance(class, None);
        let payload: Box<dyn Any> = Box::new(stream);
        vm.set_payload(object, payload);
        *place = object;
    }
    vm.standard_streams = streams;
    let argv = vm.argv.clone().unwrap_or_else(|| vec![String::new()]);
    let argv = argv.into_iter().map(|a| vm.string(a)).collect();
    let argv = vm.list(argv);
    let version = vm.string(concat!("3.14.0 (Tern ", env!("CARGO_PKG_VERSION"), ")"));
    let release = vm.string("final");
    let fields = ["major", "minor", "micro", "releaselevel", "serial"];
    let class = vm.make_named_tuple("sys.version_info", &fields, Vec::new(), "sys");
    let version_info = vm.named_tuple(
        class,
        vec![
            Value::Int(3),
            Value::Int(14),
            Value::Int(0),
            release,
            Value::Int(0),
        ],
    );
    let platform = vm.string(PLATFORM);
    attributes.extend([
        ("argv", argv),
        ("modules", vm.sys_modules),
        ("platform", platform),
        ("version", version),
        ("version_info", version_info),
        ("maxsize", Value::Int(i64::MAX)),
        ("stdin", streams[0]),
        ("stdout", streams[1]),
        ("stderr", streams[2]),
        ("__stdin__", streams[0]),
        ("__stdout__", streams[1]),
        ("__stderr__", streams[2]),
    ]);
    attributes
}
