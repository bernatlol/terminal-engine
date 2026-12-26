//! `os` and `os.path`. Everything that touches the file system asks the permission hook of the
//! host first.

use std::fs;
use std::path::Path;
use std::time::UNIX_EPOCH;

use super::super::Vm;
use super::super::args::{expected, takes};
use super::super::class::Attrs;
use super::super::error::{ExcKind, VmResult, error, type_error, value_error};
use super::super::object::{Module, Object};
use super::super::value::{Args, Native, Value};
use super::Attributes;
use super::files::Access;
use super::paths::Flavor;

type R = VmResult<Value>;

const PATH: Flavor = Flavor::NATIVE;

/// The arguments of a function that takes paths and flags, with their names.
fn arguments(
    vm: &mut Vm,
    args: &mut Args,
    name: &str,
    parameters: &[&str],
    required: usize,
) -> VmResult<Vec<String>> {
    args.by_name(name, parameters, required)?;
    let mut paths = Vec::new();
    for &value in &args.positional[..required] {
        paths.push(vm.path_arg(value)?);
    }
    Ok(paths)
}

fn one_path(vm: &mut Vm, args: &mut Args, name: &str, parameter: &str) -> VmResult<String> {
    let mut paths = arguments(vm, args, name, &[parameter], 1)?;
    Ok(paths.remove(0))
}

fn strings(vm: &mut Vm, items: &[&str]) -> Value {
    let items = items.iter().map(|&s| vm.string(s)).collect();
    vm.tuple(items)
}

fn current_folder(vm: &mut Vm) -> VmResult<String> {
    match std::env::current_dir() {
        Ok(folder) => Ok(folder.display().to_string()),
        Err(e) => Err(vm.io_error(&e, ".")),
    }
}

fn absolute(vm: &mut Vm, path: &str) -> VmResult<String> {
    if PATH.is_absolute(path) {
        return Ok(PATH.normalize(path));
    }
    let folder = current_folder(vm)?;
    Ok(PATH.normalize(&PATH.join(&[&folder, path])))
}

// ----- os -----

/// What is said of a file that only the pak of a packed game has, which cannot be taken away.
const PACKED: &str = "It is part of the packed game";

fn listdir(vm: &mut Vm, mut args: Args) -> R {
    args.by_name("listdir", &["path"], 0)?;
    let path = match args.positional.first() {
        None | Some(Value::None) => ".".to_string(),
        Some(&value) => vm.path_arg(value)?,
    };
    vm.check_permission(&path, Access::List)?;
    let names = match te_pak::list(&path) {
        Ok(names) => names
            .into_iter()
            .map(|name| name.to_string_lossy().into_owned())
            .collect::<Vec<_>>(),
        Err(e) => return Err(vm.io_error(&e, &path)),
    };
    vm.check_memory(names.len() * 64)?;
    let names = names.into_iter().map(|n| vm.string(n)).collect();
    Ok(vm.list(names))
}

fn getcwd(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("getcwd")?;
    takes("posix.getcwd", args.positional.len(), 0, 0)?;
    let folder = current_folder(vm)?;
    Ok(vm.string(folder))
}

fn make_folder(vm: &mut Vm, path: &str, exist_ok: bool) -> VmResult<()> {
    // A folder of a packed game is there already.
    let made = match te_pak::only_packed(path) {
        true => Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists)),
        false => te_pak::prepare_parent(path).and_then(|()| fs::create_dir(path)),
    };
    match made {
        Ok(()) => Ok(()),
        Err(e) if exist_ok && e.kind() == std::io::ErrorKind::AlreadyExists => {
            if te_pak::is_dir(path) {
                Ok(())
            } else {
                Err(vm.io_error(&e, path))
            }
        }
        Err(e) => Err(vm.io_error(&e, path)),
    }
}

fn mkdir(vm: &mut Vm, mut args: Args) -> R {
    let path = arguments(vm, &mut args, "mkdir", &["path", "mode"], 1)?.remove(0);
    if !vm.check_permission(&path, Access::Write)? {
        make_folder(vm, &path, false)?;
    }
    Ok(Value::None)
}

fn makedirs(vm: &mut Vm, mut args: Args) -> R {
    let exist_ok = args.keyword("exist_ok");
    let path = arguments(vm, &mut args, "makedirs", &["name", "mode"], 1)?.remove(0);
    let exist_ok = vm.flag(exist_ok)?;
    let mut discard = vm.check_permission(&path, Access::Write)?;
    // The parents that are missing, the outermost first.
    let mut missing = Vec::new();
    let mut at = path.clone();
    loop {
        let (mut head, tail) = PATH.split(&at);
        if tail.is_empty() {
            head = PATH.split(&head).0;
        }
        if head.is_empty() || head == at || te_pak::exists(&head) {
            break;
        }
        missing.push(head.clone());
        at = head;
    }
    // The host is asked about each one before any is made.
    for folder in &missing {
        discard |= vm.check_permission(folder, Access::Write)?;
    }
    if discard {
        return Ok(Value::None);
    }
    for folder in missing.iter().rev() {
        make_folder(vm, folder, true)?;
    }
    make_folder(vm, &path, exist_ok)?;
    Ok(Value::None)
}

fn remove_file(vm: &mut Vm, mut args: Args, name: &str) -> R {
    let path = one_path(vm, &mut args, name, "path")?;
    if vm.check_permission(&path, Access::Delete)? {
        return Ok(Value::None);
    }
    if te_pak::only_packed(&path) {
        return Err(vm.os_error(13, PACKED, &path, None));
    }
    if te_pak::is_dir(&path) && !Path::new(&path).is_symlink() {
        let (number, text) = if cfg!(windows) {
            (13, "Access is denied")
        } else {
            (21, "Is a directory")
        };
        return Err(vm.os_error(number, text, &path, None));
    }
    if let Err(e) = fs::remove_file(&path) {
        return Err(vm.io_error(&e, &path));
    }
    Ok(Value::None)
}

fn remove(vm: &mut Vm, args: Args) -> R {
    remove_file(vm, args, "remove")
}

fn unlink(vm: &mut Vm, args: Args) -> R {
    remove_file(vm, args, "unlink")
}

fn rmdir(vm: &mut Vm, mut args: Args) -> R {
    let path = one_path(vm, &mut args, "rmdir", "path")?;
    if vm.check_permission(&path, Access::Delete)? {
        return Ok(Value::None);
    }
    if te_pak::only_packed(&path) {
        return Err(vm.os_error(13, PACKED, &path, None));
    }
    let mut removed = fs::remove_dir(&path);
    // On Windows, where the disk cannot delete as POSIX does, a file removed while open keeps its
    // name until it is closed. CPython closes a file as soon as the script drops it; here it takes
    // a collection.
    if cfg!(windows)
        && matches!(&removed, Err(e) if e.kind() == std::io::ErrorKind::DirectoryNotEmpty)
    {
        vm.collect_garbage();
        removed = fs::remove_dir(&path);
    }
    if let Err(e) = removed {
        return Err(vm.io_error(&e, &path));
    }
    Ok(Value::None)
}

fn rename_path(vm: &mut Vm, mut args: Args, name: &str, replace: bool) -> R {
    let paths = arguments(vm, &mut args, name, &["src", "dst"], 2)?;
    let (from, to) = (&paths[0], &paths[1]);
    let discard = vm.check_permission(from, Access::Delete)?;
    if vm.check_permission(to, Access::Write)? || discard {
        return Ok(Value::None);
    }
    // A rename onto a link replaces the link itself, and not what it leads to: that removes it.
    let link = std::fs::symlink_metadata(to).is_ok_and(|about| about.file_type().is_symlink());
    if link && vm.check_permission(to, Access::Delete)? {
        return Ok(Value::None);
    }
    // `rename` does not replace a file on Windows, and `replace` does everywhere.
    if te_pak::only_packed(from) {
        return Err(vm.os_error(13, PACKED, from, Some(to)));
    }
    if !replace && cfg!(windows) && te_pak::exists(to) {
        return Err(vm.os_error(
            17,
            "Cannot create a file when that file already exists",
            from,
            Some(to),
        ));
    }
    if let Err(e) = te_pak::prepare_parent(to).and_then(|()| fs::rename(from, to)) {
        return Err(vm.io_error_of_two(&e, from, to));
    }
    Ok(Value::None)
}

fn rename(vm: &mut Vm, args: Args) -> R {
    rename_path(vm, args, "rename", false)
}

fn replace(vm: &mut Vm, args: Args) -> R {
    rename_path(vm, args, "replace", true)
}

fn getenv(vm: &mut Vm, mut args: Args) -> R {
    args.by_name("getenv", &["key", "default"], 1)?;
    let key = args.positional[0];
    if vm.text(key).is_none() {
        return Err(type_error(format!(
            "str expected, not {}",
            vm.type_name(key)
        )));
    }
    let default = args.positional.get(1).copied().unwrap_or(Value::None);
    // `os.environ.get`, as in CPython: what the script sets and removes there counts.
    let get = environment_method(vm, "get")?;
    vm.roots.push(get);
    vm.call_value(get, &[key, default])
}

/// A method of `os.environ`.
fn environment_method(vm: &mut Vm, name: &str) -> VmResult<Value> {
    let environ = vm.get_attribute(vm.os_module, "environ")?;
    vm.roots.push(environ);
    vm.get_attribute(environ, name)
}

macro_rules! table {
    ($table:ident: $($name:literal => $func:path),* $(,)?) => {
        static $table: &[Native] = &[$(Native { name: $name, func: $func }),*];
    };
}

table! { OS:
    "listdir" => listdir, "getcwd" => getcwd, "mkdir" => mkdir, "makedirs" => makedirs,
    "remove" => remove, "unlink" => unlink, "rmdir" => rmdir, "rename" => rename,
    "replace" => replace, "getenv" => getenv,
}

// ----- os.path -----

fn join(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("join")?;
    if args.positional.is_empty() {
        return Err(type_error(
            "join() missing 1 required positional argument: 'a'",
        ));
    }
    let mut parts = Vec::with_capacity(args.positional.len());
    let mut size = 0;
    for &value in &args.positional {
        let part = vm.path_arg(value)?;
        size += part.len() + 1;
        vm.check_memory(size)?;
        parts.push(part);
    }
    let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
    Ok(vm.string(PATH.join(&parts)))
}

fn split(vm: &mut Vm, mut args: Args) -> R {
    let path = one_path(vm, &mut args, "split", "p")?;
    let (head, tail) = PATH.split(&path);
    Ok(strings(vm, &[&head, tail]))
}

fn basename(vm: &mut Vm, mut args: Args) -> R {
    let path = one_path(vm, &mut args, "basename", "p")?;
    let tail = PATH.split(&path).1;
    Ok(vm.string(tail))
}

fn dirname(vm: &mut Vm, mut args: Args) -> R {
    let path = one_path(vm, &mut args, "dirname", "p")?;
    let head = PATH.split(&path).0;
    Ok(vm.string(head))
}

fn splitext(vm: &mut Vm, mut args: Args) -> R {
    let path = one_path(vm, &mut args, "splitext", "p")?;
    let (root, extension) = PATH.split_extension(&path);
    Ok(strings(vm, &[root, extension]))
}

fn splitdrive(vm: &mut Vm, mut args: Args) -> R {
    let path = one_path(vm, &mut args, "splitdrive", "p")?;
    let (drive, rest) = PATH.split_drive(&path);
    Ok(strings(vm, &[drive, rest]))
}

fn isabs(vm: &mut Vm, mut args: Args) -> R {
    let path = one_path(vm, &mut args, "isabs", "s")?;
    Ok(Value::Bool(PATH.is_absolute(&path)))
}

fn normpath(vm: &mut Vm, mut args: Args) -> R {
    let path = one_path(vm, &mut args, "normpath", "path")?;
    Ok(vm.string(PATH.normalize(&path)))
}

fn normcase(vm: &mut Vm, mut args: Args) -> R {
    let path = one_path(vm, &mut args, "normcase", "s")?;
    Ok(vm.string(PATH.normal_case(&path)))
}

fn abspath(vm: &mut Vm, mut args: Args) -> R {
    let path = one_path(vm, &mut args, "abspath", "path")?;
    let path = absolute(vm, &path)?;
    Ok(vm.string(path))
}

fn realpath(vm: &mut Vm, mut args: Args) -> R {
    let path = arguments(vm, &mut args, "realpath", &["filename", "strict"], 1)?.remove(0);
    let real = match fs::canonicalize(&path) {
        Ok(real) if vm.permitted(&path, Access::Read)? => {
            let real = real.display().to_string();
            // Windows gives the long form of the path.
            real.strip_prefix(r"\\?\")
                .map_or(real.clone(), str::to_string)
        }
        _ => absolute(vm, &path)?,
    };
    Ok(vm.string(real))
}

fn relpath(vm: &mut Vm, mut args: Args) -> R {
    args.by_name("relpath", &["path", "start"], 1)?;
    let path = vm.path_arg(args.positional[0])?;
    let start = match args.positional.get(1) {
        None => ".".to_string(),
        Some(&value) => vm.path_arg(value)?,
    };
    if path.is_empty() {
        return Err(value_error("no path specified"));
    }
    let path = absolute(vm, &path)?;
    let start = absolute(vm, &start)?;
    match PATH.relative(&path, &start) {
        Ok(relative) => Ok(vm.string(relative)),
        Err(message) => Err(value_error(message)),
    }
}

fn expanduser(vm: &mut Vm, mut args: Args) -> R {
    let path = one_path(vm, &mut args, "expanduser", "path")?;
    let variable = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let variable = vm.string(variable);
    let rest = path.strip_prefix('~').filter(|rest| {
        rest.is_empty() || rest.starts_with('/') || cfg!(windows) && rest.starts_with('\\')
    });
    let expanded = match rest {
        Some(rest) => {
            vm.roots.push(variable);
            let get = environment_method(vm, "get")?;
            vm.roots.push(get);
            let home = vm.call_value(get, &[variable])?;
            vm.text(home).map(|home| format!("{}{rest}", &*home))
        }
        None => None,
    };
    let expanded = expanded.unwrap_or(path);
    Ok(vm.string(expanded))
}

/// What is at a path, if the host lets the script know.
fn found(vm: &mut Vm, args: &mut Args, name: &str) -> VmResult<Option<te_pak::Metadata>> {
    args.by_name(name, &["path"], 1)?;
    let value = args.positional[0];
    // A number would be a file descriptor, which Tern has not.
    if matches!(value, Value::Int(_) | Value::Bool(_)) || has_null(vm, value) {
        return Ok(None);
    }
    let path = vm.path_arg(value)?;
    if !vm.permitted(&path, Access::Read)? {
        return Ok(None);
    }
    Ok(te_pak::metadata(path).ok())
}

fn exists(vm: &mut Vm, mut args: Args) -> R {
    Ok(Value::Bool(found(vm, &mut args, "exists")?.is_some()))
}

fn isfile(vm: &mut Vm, mut args: Args) -> R {
    Ok(Value::Bool(
        found(vm, &mut args, "isfile")?.is_some_and(|m| m.is_file),
    ))
}

fn isdir(vm: &mut Vm, mut args: Args) -> R {
    Ok(Value::Bool(
        found(vm, &mut args, "isdir")?.is_some_and(|m| m.is_dir),
    ))
}

/// Whether a path has a null byte: nothing is there, so `os.path.exists` and its like say so.
fn has_null(vm: &Vm, value: Value) -> bool {
    vm.text(value).is_some_and(|path| path.contains('\0'))
}

fn islink(vm: &mut Vm, mut args: Args) -> R {
    args.by_name("islink", &["path"], 1)?;
    if has_null(vm, args.positional[0]) {
        return Ok(Value::Bool(false));
    }
    let path = one_path(vm, &mut args, "islink", "path")?;
    let link = vm.permitted(&path, Access::Read)?
        && fs::symlink_metadata(path).is_ok_and(|m| m.is_symlink());
    Ok(Value::Bool(link))
}

fn metadata(vm: &mut Vm, args: &mut Args, name: &str) -> VmResult<(String, te_pak::Metadata)> {
    let path = one_path(vm, args, name, "filename")?;
    vm.check_permission(&path, Access::Read)?;
    match te_pak::metadata(&path) {
        Ok(metadata) => Ok((path, metadata)),
        Err(e) => Err(vm.io_error(&e, &path)),
    }
}

fn getsize(vm: &mut Vm, mut args: Args) -> R {
    let (_, metadata) = metadata(vm, &mut args, "getsize")?;
    Ok(Value::Int(i64::try_from(metadata.len).unwrap_or(i64::MAX)))
}

fn getmtime(vm: &mut Vm, mut args: Args) -> R {
    let (path, metadata) = metadata(vm, &mut args, "getmtime")?;
    let Some(modified) = metadata.modified else {
        let unknown = std::io::Error::from(std::io::ErrorKind::Unsupported);
        return Err(vm.io_error(&unknown, &path));
    };
    let seconds = match modified.duration_since(UNIX_EPOCH) {
        Ok(after) => after.as_secs_f64(),
        Err(before) => -before.duration().as_secs_f64(),
    };
    Ok(Value::Float(seconds))
}

fn commonprefix(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("commonprefix")?;
    expected("commonprefix", args.positional.len(), 1, 1)?;
    let items = vm.sequence_items(args.positional[0])?;
    let mut prefix: Option<String> = None;
    for item in items {
        let text = vm.path_arg(item)?;
        prefix = Some(match prefix {
            None => text,
            Some(prefix) => prefix
                .chars()
                .zip(text.chars())
                .take_while(|(a, b)| a == b)
                .map(|(a, _)| a)
                .collect(),
        });
    }
    Ok(vm.string(prefix.unwrap_or_default()))
}

table! { PATH_FUNCTIONS:
    "join" => join, "split" => split, "basename" => basename, "dirname" => dirname,
    "splitext" => splitext, "splitdrive" => splitdrive, "isabs" => isabs,
    "normpath" => normpath, "normcase" => normcase, "abspath" => abspath,
    "realpath" => realpath, "relpath" => relpath, "expanduser" => expanduser,
    "exists" => exists, "lexists" => exists, "isfile" => isfile, "isdir" => isdir,
    "islink" => islink, "getsize" => getsize, "getmtime" => getmtime,
    "commonprefix" => commonprefix,
}

// ----- Setting up -----

/// The names of the system, which `os` and `os.path` both have.
fn constants(vm: &mut Vm) -> Attributes {
    let (separator, other, line, list, device) = if cfg!(windows) {
        ("\\", Some("/"), "\r\n", ";", "nul")
    } else {
        ("/", None, "\n", ":", "/dev/null")
    };
    let mut attributes = vec![
        ("sep", vm.string(separator)),
        ("linesep", vm.string(line)),
        ("pathsep", vm.string(list)),
        ("devnull", vm.string(device)),
        ("curdir", vm.string(".")),
        ("pardir", vm.string("..")),
        ("extsep", vm.string(".")),
    ];
    let other = match other {
        Some(other) => vm.string(other),
        None => Value::None,
    };
    attributes.push(("altsep", other));
    attributes
}

pub(super) fn setup(vm: &mut Vm) -> Attributes {
    let mut attributes = super::natives(OS);
    attributes.extend(constants(vm));
    let name = vm.string(if cfg!(windows) { "nt" } else { "posix" });
    attributes.push(("name", name));
    let environment = vm.new_dict();
    vm.roots.push(environment);
    for (key, value) in std::env::vars_os() {
        // What is not text is left out.
        let (Ok(mut key), Ok(value)) = (key.into_string(), value.into_string()) else {
            continue;
        };
        if cfg!(windows) {
            key = key.to_uppercase();
        }
        if let Some(shows) = &mut vm.environment_hook
            && !shows(&key)
        {
            continue;
        }
        let key = vm.string(key);
        let value = vm.string(value);
        // A string key cannot fail to hash.
        let _ = vm.dict_set(environment, key, value);
    }
    vm.roots.pop();
    attributes.push(("environ", environment));
    attributes
}

/// Makes `os.path`, which CPython calls `posixpath` or `ntpath`.
pub(super) fn finish(vm: &mut Vm, os: Value) -> VmResult<()> {
    let name = if cfg!(windows) { "ntpath" } else { "posixpath" };
    let mut attributes = super::natives(PATH_FUNCTIONS);
    attributes.extend(constants(vm));
    let mut attrs = Attrs::default();
    let value = vm.intern(name);
    attrs.set(vm.symbols.intern("__name__"), value);
    for (attribute, value) in attributes {
        attrs.set(vm.symbols.intern(attribute), value);
    }
    let module = vm.heap.value(Object::Module(Box::new(Module {
        name: name.into(),
        attrs,
        computed: &[],
        script: None,
    })));
    vm.register_loaded("os.path", module);
    vm.os_module = os;
    let Value::Obj(_) = os else {
        return Err(error(ExcKind::ImportError, "os is not a module"));
    };
    vm.set_module_attribute(os, "path", Some(module))
}
