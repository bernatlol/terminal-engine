//! `open` and the text files it gives, and the permission hook of the host that they and `os` ask.

use std::any::Any;
use std::fs::OpenOptions;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

use super::super::Vm;
use super::super::args::takes;
use super::super::error::{ExcKind, PyError, VmResult, error, type_error, value_error};
use super::super::native::{ClassSpec, Construct, PropertySpec};
use super::super::value::{Args, Native, Value};

type R = VmResult<Value>;

/// What a script wants to do with a path, which the host may refuse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// Read a file, or ask what is there.
    Read,
    /// Write, create or rename a file or a folder.
    Write,
    /// List a folder.
    List,
    /// Remove a file or a folder.
    Delete,
}

/// Says whether scripts may do this with this path, as they gave it.
pub type PermissionHook = Box<dyn FnMut(&Path, Access) -> bool>;

/// What a host answers to a script that is about to touch a path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Permission {
    Allowed,
    /// The script gets a `PermissionError`.
    Denied,
    /// What would change the file system is thrown away, and the script goes on as if it had
    /// been done: for code that runs again and must not do things twice. Reading is allowed.
    Discard,
}

/// A [`PermissionHook`] with the three answers.
pub type FileHook = Box<dyn FnMut(&Path, Access) -> Permission>;

/// Says whether scripts may see the variable of the environment with this name.
pub type EnvironmentHook = Box<dyn FnMut(&str) -> bool>;

/// The number that CPython gives the error of the system.
fn errno(e: &std::io::Error) -> (i64, String) {
    use std::io::ErrorKind as Kind;
    #[cfg(unix)]
    if let Some(number) = e.raw_os_error() {
        let text = e.to_string();
        let text = text.split(" (os error").next().unwrap_or_default();
        return (i64::from(number), text.to_string());
    }
    match e.kind() {
        Kind::NotFound => (2, "No such file or directory".into()),
        Kind::PermissionDenied => (13, "Permission denied".into()),
        Kind::AlreadyExists => (17, "File exists".into()),
        Kind::NotADirectory => (20, "Not a directory".into()),
        Kind::IsADirectory => (21, "Is a directory".into()),
        Kind::DirectoryNotEmpty => (41, "Directory not empty".into()),
        _ => (e.raw_os_error().map_or(5, i64::from), e.to_string()),
    }
}

impl Vm {
    /// Asks `hook` before `open`, `os` and `os.path` touch a path: what it refuses raises
    /// `PermissionError`, or does not exist for `os.path.exists` and its like. It does not hold
    /// back `import`, whose folders [`Vm::set_import_roots`] sets.
    pub fn set_permission_hook(&mut self, mut hook: PermissionHook) {
        self.set_file_hook(Box::new(move |path, access| match hook(path, access) {
            true => Permission::Allowed,
            false => Permission::Denied,
        }));
    }

    /// As [`Vm::set_permission_hook`], with the answer that throws writes away. Only one of the
    /// two hooks is kept: the last one that was set.
    ///
    /// After a refusal the hook of [`Vm::set_interrupt_hook`] is asked at once: a host whose user
    /// stopped the program when asked about the path stops it there.
    pub fn set_file_hook(&mut self, hook: FileHook) {
        self.permissions = Some(hook);
    }

    /// Asks `hook` which variables of the environment `os.environ` holds, and with it `os.getenv`
    /// and `os.path.expanduser`. It is asked when a script imports `os`; without it a script sees
    /// them all.
    pub fn set_environment_hook(&mut self, hook: EnvironmentHook) {
        self.environment_hook = Some(hook);
    }

    /// The `OSError`, or the subclass that goes with the number, of an operation on paths.
    pub(crate) fn os_error(
        &mut self,
        number: i64,
        text: &str,
        path: &str,
        other: Option<&str>,
    ) -> Box<PyError> {
        let text = self.string(text);
        let path = self.string(path);
        let mut args = vec![Value::Int(number), text, path];
        if let Some(other) = other {
            args.push(Value::None);
            args.push(self.string(other));
        }
        let class = self.exc_types[ExcKind::OSError as usize];
        let args = Args {
            positional: args,
            keywords: Vec::new(),
        };
        match self.construct_exception(class, ExcKind::OSError, args) {
            Ok(value) => self.raised(value),
            Err(e) => e,
        }
    }

    pub(crate) fn io_error(&mut self, e: &std::io::Error, path: &str) -> Box<PyError> {
        let (number, text) = errno(e);
        self.os_error(number, &text, path, None)
    }

    /// The error of an operation on two paths, which names both.
    pub(crate) fn io_error_of_two(
        &mut self,
        e: &std::io::Error,
        path: &str,
        other: &str,
    ) -> Box<PyError> {
        let (number, text) = errno(e);
        self.os_error(number, &text, path, Some(other))
    }

    /// Writes out what scripts wrote to files that are still open. CPython writes a file when its
    /// last reference goes, which the collector here only finds later: so this is done before
    /// anything looks at the files, and when the script ends.
    pub(crate) fn flush_written_files(&mut self) {
        for object in std::mem::take(&mut self.written_files) {
            if let Some(file) = self.payload_mut::<TextFile>(Value::Obj(object)) {
                file.listed = false;
                // What cannot be written stays, and `close()` says why.
                let _ = file.flush();
            }
        }
    }

    /// What the host answers about doing this with the path.
    fn permission(&mut self, path: &str, access: Access) -> VmResult<Permission> {
        // Everything that looks at a path asks here first.
        self.flush_written_files();
        let answer = match &mut self.permissions {
            Some(hook) => hook(Path::new(path), access),
            None => Permission::Allowed,
        };
        if answer == Permission::Denied {
            self.check_interrupt()?;
        }
        Ok(answer)
    }

    /// Whether the host lets scripts do this with the path.
    pub(crate) fn permitted(&mut self, path: &str, access: Access) -> VmResult<bool> {
        Ok(self.permission(path, access)? != Permission::Denied)
    }

    /// The `PermissionError` of what the host refuses. True when the host wants it thrown away,
    /// which only what writes has to look at.
    pub(crate) fn check_permission(&mut self, path: &str, access: Access) -> VmResult<bool> {
        match self.permission(path, access)? {
            Permission::Allowed => Ok(false),
            Permission::Discard => Ok(true),
            Permission::Denied => Err(self.os_error(13, "Permission denied", path, None)),
        }
    }

    /// The text of a path argument.
    pub(crate) fn path_arg(&mut self, value: Value) -> VmResult<String> {
        match self.text(value) {
            Some(text) if text.contains('\0') => Err(value_error("embedded null byte")),
            Some(text) => {
                // What is done with a path takes as long as it is.
                self.work_bytes(text.len())?;
                Ok(text.to_string())
            }
            None => Err(type_error(format!(
                "expected str, bytes or os.PathLike object, not {}",
                self.type_name(value)
            ))),
        }
    }
}

/// What the `newline` argument of `open` says ends a line.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Newline {
    /// `None`: any of `\n`, `\r` and `\r\n`, read as `\n`; `\n` is written as the system does.
    Universal,
    /// `''`: any of them, left as it is.
    Any,
    Lf,
    Cr,
    CrLf,
}

impl Newline {
    /// What a `\n` of the script is written as, when it is not itself.
    fn written(self) -> Option<&'static str> {
        match self {
            Newline::Universal if cfg!(windows) => Some("\r\n"),
            Newline::Cr => Some("\r"),
            Newline::CrLf => Some("\r\n"),
            _ => None,
        }
    }

    /// Where the line that starts the buffer ends, its end of line included; `None` when more of
    /// the file is needed to say. `from` is how much was already seen to have none.
    fn line_end(self, input: &[u8], from: usize) -> Option<usize> {
        let found = input[from..].iter().position(|&b| match self {
            Newline::Lf => b == b'\n',
            Newline::Cr | Newline::CrLf => b == b'\r',
            Newline::Universal | Newline::Any => b == b'\n' || b == b'\r',
        });
        let at = from + found?;
        let next = input.get(at + 1);
        match self {
            Newline::Lf | Newline::Cr => Some(at + 1),
            Newline::CrLf => match next {
                Some(b'\n') => Some(at + 2),
                Some(_) => self.line_end(input, at + 1),
                None => None,
            },
            Newline::Universal | Newline::Any if input[at] == b'\n' => Some(at + 1),
            // A `\r` at the end of the buffer may be the first half of `\r\n`.
            Newline::Universal | Newline::Any => next.map(|&b| at + 1 + usize::from(b == b'\n')),
        }
    }
}

/// An open text file.
struct TextFile {
    /// `None` once closed.
    file: Option<std::fs::File>,
    name: String,
    mode: String,
    readable: bool,
    writable: bool,
    append: bool,
    newline: Newline,
    /// Read from the file and not yet given out.
    input: Vec<u8>,
    /// Written by the script and not yet in the file.
    output: Vec<u8>,
    /// The host throws away what is written.
    discard: bool,
    /// It was opened while writes were thrown away, which is over: writing it is an error.
    sealed: bool,
    /// It is among the files that the machine has to write out.
    listed: bool,
}

impl TextFile {
    fn flush(&mut self) -> std::io::Result<()> {
        if self.discard {
            self.output.clear();
        }
        if self.output.is_empty() {
            return Ok(());
        }
        let Some(file) = &mut self.file else {
            return Ok(());
        };
        // What was read ahead is given back before writing where the script is.
        if !self.input.is_empty() && !self.append {
            file.seek(SeekFrom::Current(-(self.input.len() as i64)))?;
            self.input.clear();
        }
        file.write_all(&self.output)?;
        self.output.clear();
        Ok(())
    }

    fn close(&mut self) -> std::io::Result<()> {
        let flushed = self.flush();
        self.file = None;
        self.input = Vec::new();
        flushed
    }
}

/// A file that nothing closed is written when the collector frees it.
impl Drop for TextFile {
    fn drop(&mut self) {
        let _ = self.flush();
    }
}

pub(crate) fn seal(vm: &mut Vm, value: Value) {
    if let Some(file) = vm.payload_mut::<TextFile>(value)
        && file.discard
        && file.file.is_some()
    {
        file.sealed = true;
        file.output.clear();
    }
}

pub(crate) fn sealed(vm: &mut Vm, value: Value) -> bool {
    vm.payload_mut::<TextFile>(value)
        .is_some_and(|file| file.sealed)
}

fn file_of<'a>(vm: &'a mut Vm, args: &Args) -> VmResult<&'a mut TextFile> {
    let value = args.get(0);
    let kind = vm.type_name(value);
    vm.payload_mut::<TextFile>(value)
        .ok_or_else(|| type_error(format!("expected a file, not '{kind}'")))
}

fn open_file<'a>(vm: &'a mut Vm, args: &Args) -> VmResult<&'a mut TextFile> {
    let file = file_of(vm, args)?;
    if file.file.is_none() {
        return Err(value_error("I/O operation on closed file."));
    }
    Ok(file)
}

fn method(args: &Args, name: &str, min: usize, max: usize) -> VmResult<()> {
    args.no_keywords(name)?;
    takes(name, args.positional.len() - 1, min, max)
}

/// Writes what is buffered, so that reading sees it.
fn sync(vm: &mut Vm, args: &Args) -> VmResult<()> {
    let file = open_file(vm, args)?;
    match file.flush() {
        Ok(()) => Ok(()),
        Err(e) => {
            let name = file.name.clone();
            Err(vm.io_error(&e, &name))
        }
    }
}

/// Reads more of the file into the buffer; false at the end.
fn fill(vm: &mut Vm, args: &Args) -> VmResult<bool> {
    let file = open_file(vm, args)?;
    let Some(handle) = &mut file.file else {
        return Ok(false);
    };
    let mut block = [0u8; 8192];
    match handle.read(&mut block) {
        Ok(count) => {
            file.input.extend_from_slice(&block[..count]);
            let buffered = file.input.len();
            vm.check_memory(buffered)?;
            vm.tick()?;
            Ok(count != 0)
        }
        Err(e) => {
            let name = file.name.clone();
            Err(vm.io_error(&e, &name))
        }
    }
}

fn readable(vm: &mut Vm, args: &Args) -> VmResult<()> {
    if !open_file(vm, args)?.readable {
        return Err(error(ExcKind::OSError, "not readable"));
    }
    sync(vm, args)
}

/// The text of bytes read from a file, its newlines as `open` was told.
fn decode(bytes: Vec<u8>, newline: Newline) -> VmResult<String> {
    let text = String::from_utf8(bytes).map_err(|e| {
        let at = e.utf8_error().valid_up_to();
        value_error(format!(
            "'utf-8' codec can't decode byte {:#04x} in position {at}: invalid start byte",
            e.as_bytes()[at]
        ))
    })?;
    Ok(if newline == Newline::Universal && text.contains('\r') {
        text.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        text
    })
}

/// The first `limit` characters of a text; the rest goes back into the buffer of the file.
fn limited(vm: &mut Vm, args: &Args, mut text: String, limit: Option<usize>) -> VmResult<String> {
    if let Some(limit) = limit
        && let Some((at, _)) = text.char_indices().nth(limit)
    {
        let rest = text.split_off(at);
        let file = open_file(vm, args)?;
        let mut input = rest.into_bytes();
        input.append(&mut file.input);
        file.input = input;
    }
    Ok(text)
}

fn size_argument(vm: &mut Vm, args: &Args) -> VmResult<Option<usize>> {
    match args.positional.get(1) {
        None | Some(Value::None) => Ok(None),
        Some(&value) => Ok(usize::try_from(vm.index_arg(value)?).ok()),
    }
}

fn read(vm: &mut Vm, args: Args) -> R {
    method(&args, "TextIOWrapper.read", 0, 1)?;
    readable(vm, &args)?;
    let limit = size_argument(vm, &args)?;
    // With a limit, four bytes for each character are enough.
    while limit.is_none_or(|limit| open_file(vm, &args).is_ok_and(|f| f.input.len() / 4 <= limit))
        && fill(vm, &args)?
    {}
    let file = open_file(vm, &args)?;
    let newline = file.newline;
    let mut bytes = std::mem::take(&mut file.input);
    // So does a `\r` that may be the first half of `\r\n`, unless the file ends there.
    let held = limit.is_some() && newline == Newline::Universal && bytes.ends_with(b"\r");
    if held && fill(vm, &args)? {
        let file = open_file(vm, &args)?;
        bytes.append(&mut file.input);
    }
    let file = open_file(vm, &args)?;
    // A character cut in two by the blocks waits for the next read.
    if limit.is_some()
        && let Err(e) = std::str::from_utf8(&bytes)
        && e.error_len().is_none()
    {
        file.input = bytes.split_off(e.valid_up_to());
    }
    let text = decode(bytes, newline)?;
    let text = limited(vm, &args, text, limit)?;
    Ok(vm.string(text))
}

/// The next line with its newline; empty at the end of the file.
fn next_line(vm: &mut Vm, args: &Args) -> VmResult<String> {
    readable(vm, args)?;
    let newline = open_file(vm, args)?.newline;
    let mut searched = 0;
    let end = loop {
        let input = &open_file(vm, args)?.input;
        if let Some(end) = newline.line_end(input, searched) {
            break end;
        }
        // The last byte may be a `\r` that the next one completes.
        searched = input.len().saturating_sub(1);
        if !fill(vm, args)? {
            break open_file(vm, args)?.input.len();
        }
    };
    let file = open_file(vm, args)?;
    let line: Vec<u8> = file.input.drain(..end).collect();
    decode(line, newline)
}

fn readline(vm: &mut Vm, args: Args) -> R {
    method(&args, "TextIOWrapper.readline", 0, 1)?;
    let limit = size_argument(vm, &args)?;
    let line = next_line(vm, &args)?;
    let line = limited(vm, &args, line, limit)?;
    Ok(vm.string(line))
}

fn readlines(vm: &mut Vm, args: Args) -> R {
    method(&args, "TextIOWrapper.readlines", 0, 1)?;
    let mut lines = Vec::new();
    let mut size = 0;
    loop {
        let line = next_line(vm, &args)?;
        if line.is_empty() {
            break;
        }
        size += line.len() + 32;
        vm.check_memory(size)?;
        vm.work(1 + line.len() / 64)?;
        lines.push(vm.string(line));
    }
    Ok(vm.list(lines))
}

fn write_text(vm: &mut Vm, args: &Args, value: Value) -> VmResult<usize> {
    let Some(text) = vm.text(value) else {
        return Err(type_error(format!(
            "write() argument must be str, not {}",
            vm.argument_type(value)
        )));
    };
    vm.work_bytes(text.len())?;
    let file = open_file(vm, args)?;
    if !file.writable {
        return Err(error(ExcKind::OSError, "not writable"));
    }
    if file.sealed {
        return Err(error(
            ExcKind::OSError,
            "this file was opened while the program was reloading, and nothing can be written \
             to it: start the program again (F5)",
        ));
    }
    let buffered = file.output.len().saturating_add(text.len());
    vm.check_memory(buffered)?;
    let file = open_file(vm, args)?;
    match file.newline.written() {
        Some(newline) => file
            .output
            .extend_from_slice(text.replace('\n', newline).as_bytes()),
        None => file.output.extend_from_slice(text.as_bytes()),
    }
    if !std::mem::replace(&mut file.listed, true)
        && let Value::Obj(object) = args.get(0)
    {
        vm.written_files.push(object);
    }
    let file = open_file(vm, args)?;
    if file.output.len() >= 64 * 1024 {
        sync(vm, args)?;
    }
    Ok(text.chars().count())
}

fn write(vm: &mut Vm, args: Args) -> R {
    method(&args, "TextIOWrapper.write", 1, 1)?;
    let written = write_text(vm, &args, args.positional[1])?;
    Ok(Value::Int(written as i64))
}

fn writelines(vm: &mut Vm, args: Args) -> R {
    method(&args, "TextIOWrapper.writelines", 1, 1)?;
    let roots = vm.roots.len();
    let iterator = vm.iterator(args.positional[1])?;
    vm.roots.push(iterator);
    while let Some(line) = vm.next_in_loop(iterator)? {
        write_text(vm, &args, line)?;
    }
    vm.roots.truncate(roots);
    Ok(Value::None)
}

fn flush(vm: &mut Vm, args: Args) -> R {
    method(&args, "TextIOWrapper.flush", 0, 0)?;
    sync(vm, &args)?;
    Ok(Value::None)
}

fn close_file(vm: &mut Vm, args: &Args) -> VmResult<()> {
    let file = file_of(vm, args)?;
    if let Err(e) = file.close() {
        let name = file.name.clone();
        return Err(vm.io_error(&e, &name));
    }
    Ok(())
}

fn close(vm: &mut Vm, args: Args) -> R {
    method(&args, "TextIOWrapper.close", 0, 0)?;
    close_file(vm, &args)?;
    Ok(Value::None)
}

fn enter(vm: &mut Vm, args: Args) -> R {
    open_file(vm, &args)?;
    Ok(args.positional[0])
}

fn exit(vm: &mut Vm, args: Args) -> R {
    close_file(vm, &args)?;
    Ok(Value::None)
}

fn iter(vm: &mut Vm, args: Args) -> R {
    method(&args, "TextIOWrapper.__iter__", 0, 0)?;
    open_file(vm, &args)?;
    Ok(args.positional[0])
}

fn next(vm: &mut Vm, args: Args) -> R {
    method(&args, "TextIOWrapper.__next__", 0, 0)?;
    let line = next_line(vm, &args)?;
    if line.is_empty() {
        return Err(error(ExcKind::StopIteration, ""));
    }
    Ok(vm.string(line))
}

fn seek(vm: &mut Vm, args: Args) -> R {
    method(&args, "TextIOWrapper.seek", 1, 2)?;
    let offset = vm.index_arg(args.positional[1])?;
    let whence = match args.positional.get(2) {
        Some(&value) => vm.index_arg(value)?,
        None => 0,
    };
    sync(vm, &args)?;
    let from = match whence {
        0 => SeekFrom::Start(
            u64::try_from(offset)
                .map_err(|_| value_error(format!("negative seek position {offset}")))?,
        ),
        1 if offset == 0 => SeekFrom::Current(0),
        2 if offset == 0 => SeekFrom::End(0),
        1 | 2 => return Err(error(ExcKind::OSError, "can't do nonzero relative seeks")),
        _ => {
            return Err(value_error(format!(
                "invalid whence ({whence}, should be 0, 1 or 2)"
            )));
        }
    };
    let file = open_file(vm, &args)?;
    file.input.clear();
    let Some(handle) = &mut file.file else {
        return Ok(Value::Int(0));
    };
    match handle.seek(from) {
        Ok(position) => Ok(Value::Int(position as i64)),
        Err(e) => {
            let name = file.name.clone();
            Err(vm.io_error(&e, &name))
        }
    }
}

fn tell(vm: &mut Vm, args: Args) -> R {
    method(&args, "TextIOWrapper.tell", 0, 0)?;
    sync(vm, &args)?;
    let file = open_file(vm, &args)?;
    let ahead = file.input.len() as u64;
    let position = file
        .file
        .as_mut()
        .and_then(|f| f.stream_position().ok())
        .unwrap_or(0);
    Ok(Value::Int(position.saturating_sub(ahead) as i64))
}

fn repr(vm: &mut Vm, args: Args) -> R {
    let file = file_of(vm, &args)?;
    let (name, mode) = (file.name.clone(), file.mode.clone());
    let name = super::super::repr::str_repr(&name);
    Ok(vm.string(format!(
        "<_io.TextIOWrapper name={name} mode='{mode}' encoding='UTF-8'>"
    )))
}

fn name_property(vm: &mut Vm, args: Args) -> R {
    let name = file_of(vm, &args)?.name.clone();
    Ok(vm.string(name))
}

fn mode_property(vm: &mut Vm, args: Args) -> R {
    let mode = file_of(vm, &args)?.mode.clone();
    Ok(vm.string(mode))
}

fn closed_property(vm: &mut Vm, args: Args) -> R {
    Ok(Value::Bool(file_of(vm, &args)?.file.is_none()))
}

fn encoding_property(vm: &mut Vm, _args: Args) -> R {
    Ok(vm.string("UTF-8"))
}

static TEXT_FILE: ClassSpec = ClassSpec {
    construct: Construct::Never,
    methods: &[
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
            name: "close",
            func: close,
        },
        Native {
            name: "seek",
            func: seek,
        },
        Native {
            name: "tell",
            func: tell,
        },
        Native {
            name: "__enter__",
            func: enter,
        },
        Native {
            name: "__exit__",
            func: exit,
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
                func: name_property,
            },
            set: None,
        },
        PropertySpec {
            get: Native {
                name: "mode",
                func: mode_property,
            },
            set: None,
        },
        PropertySpec {
            get: Native {
                name: "closed",
                func: closed_property,
            },
            set: None,
        },
        PropertySpec {
            get: Native {
                name: "encoding",
                func: encoding_property,
            },
            set: None,
        },
    ],
    ..ClassSpec::new("TextIOWrapper")
};

/// The file behind one whose writes are thrown away, which is never changed: the one of the
/// path when the mode reads what there is, else an empty one. It fails when opening it for
/// writing would.
fn open_discarded(path: &str, mode: &str) -> std::io::Result<std::fs::File> {
    use std::io::{Error, ErrorKind};
    let path = Path::new(path);
    let empty = if cfg!(windows) { "NUL" } else { "/dev/null" };
    if mode.contains('r') {
        return std::fs::File::open(path);
    }
    if mode.contains('x') && path.exists() {
        return Err(Error::from(ErrorKind::AlreadyExists));
    }
    let folder = path.parent().filter(|p| !p.as_os_str().is_empty());
    if folder.is_some_and(|folder| !folder.is_dir()) {
        return Err(Error::from(ErrorKind::NotFound));
    }
    match mode.contains('a') && mode.contains('+') && path.exists() {
        true => std::fs::File::open(path),
        false => OpenOptions::new().read(true).write(true).open(empty),
    }
}

/// The built-in `open`, for text files in UTF-8.
pub(in crate::vm) fn open(vm: &mut Vm, mut args: Args) -> R {
    args.by_name(
        "open",
        &[
            "file",
            "mode",
            "buffering",
            "encoding",
            "errors",
            "newline",
            "closefd",
            "opener",
        ],
        1,
    )?;
    let path = vm.path_arg(args.positional[0])?;
    let mode = match args.positional.get(1) {
        None | Some(Value::None) => "r".to_string(),
        Some(&value) => match vm.text(value) {
            Some(text) => text.to_string(),
            None => {
                return Err(type_error(format!(
                    "open() argument 'mode' must be str, not {}",
                    vm.argument_type(value)
                )));
            }
        },
    };
    let invalid = || value_error(format!("invalid mode: '{mode}'"));
    let mut seen = String::new();
    for c in mode.chars() {
        if !"rwxa+tb".contains(c) || seen.contains(c) {
            return Err(invalid());
        }
        seen.push(c);
    }
    if mode.contains('b') && mode.contains('t') {
        return Err(value_error("can't have text and binary mode at once"));
    }
    match mode.chars().filter(|c| "rwxa".contains(*c)).count() {
        1 => {}
        0 => {
            return Err(value_error(
                "Must have exactly one of create/read/write/append mode and at most one plus",
            ));
        }
        _ => {
            return Err(value_error(
                "must have exactly one of create/read/write/append mode",
            ));
        }
    }
    if mode.contains('b') {
        return Err(error(
            ExcKind::NotImplementedError,
            "binary files are not supported: Tern has no bytes",
        ));
    }
    if let Some(&encoding) = args.positional.get(3)
        && !matches!(encoding, Value::None)
    {
        let text = vm.text(encoding);
        let name = text.as_deref().unwrap_or_default().to_ascii_lowercase();
        if !matches!(name.as_str(), "utf-8" | "utf8" | "utf_8" | "ascii") {
            return Err(error(
                ExcKind::NotImplementedError,
                "only UTF-8 text files are supported",
            ));
        }
    }
    let newline = match args.positional.get(5) {
        None | Some(Value::None) => Newline::Universal,
        Some(&value) => match vm.text(value).as_deref() {
            Some("") => Newline::Any,
            Some("\n") => Newline::Lf,
            Some("\r") => Newline::Cr,
            Some("\r\n") => Newline::CrLf,
            Some(other) => {
                let message = format!("illegal newline value: {other}");
                return Err(value_error(message));
            }
            None => {
                return Err(type_error(format!(
                    "open() argument 'newline' must be str or None, not {}",
                    vm.argument_type(value)
                )));
            }
        },
    };
    let plus = mode.contains('+');
    let readable = mode.contains('r') || plus;
    let writable = !mode.contains('r') || plus;
    let append = mode.contains('a');
    if readable {
        vm.check_permission(&path, Access::Read)?;
    }
    let discard = writable && vm.check_permission(&path, Access::Write)?;
    if te_pak::is_dir(&path) {
        let (number, text) = if cfg!(windows) {
            (13, "Permission denied")
        } else {
            (21, "Is a directory")
        };
        return Err(vm.os_error(number, text, &path, None));
    }
    let mut options = OpenOptions::new();
    options.read(readable);
    match () {
        () if mode.contains('r') => options.write(plus),
        () if mode.contains('w') => options.write(true).create(true).truncate(true),
        () if mode.contains('x') => options.write(true).create_new(true),
        () => options.append(true).create(true),
    };
    // A file of a packed game is opened as a copy, and copied beside the game to be changed.
    let opened = match discard {
        false if !writable => te_pak::real(&path).and_then(|real| options.open(real)),
        false if mode.contains('x') && te_pak::only_packed(&path) => {
            Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists))
        }
        false => {
            let prepared = match mode.contains('w') {
                true => te_pak::prepare_parent(&path),
                false => te_pak::prepare_write(&path),
            };
            prepared.and_then(|()| options.open(&path))
        }
        true => open_discarded(&path, &mode),
    };
    let file = match opened {
        Ok(file) => file,
        Err(e) => return Err(vm.io_error(&e, &path)),
    };
    let class = vm.file_class(&TEXT_FILE);
    let object = vm.new_instance(class, None);
    let payload: Box<dyn Any> = Box::new(TextFile {
        file: Some(file),
        name: path,
        mode,
        readable,
        writable,
        append,
        newline,
        input: Vec::new(),
        output: Vec::new(),
        discard,
        sealed: false,
        listed: false,
    });
    vm.set_payload(object, payload);
    // The buffers that the file may fill count towards the next collection.
    vm.grow_payload(object, 16 * 1024);
    Ok(object)
}
