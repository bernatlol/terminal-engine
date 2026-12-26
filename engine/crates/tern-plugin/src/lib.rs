//! Native plugins: loading a shared library and calling its functions through the C interface of
//! `include/tern_plugin.h` (`docs/decisions/027-native-plugins.md`).
//!
//! Whether a file may be loaded is not decided here: [`load`] runs code of the file, so it is only
//! for one that the user has allowed. What comes back from a plugin is checked as far as it can
//! be (kinds, lengths, depth, UTF-8, names), so that a mistake in one is an error and not a crash.
//! That is no protection from a plugin: it is native code, and can do anything.

mod abi;
mod library;
mod value;

use std::ffi::{c_char, c_void};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use abi::{Call, PluginFn, RawData, RawFunction, RawPlugin, RawValue};
pub use value::{MAX_DEPTH, MAX_ITEMS, MAX_SIZE, Value};

/// The version of the interface, `TERN_PLUGIN_ABI` of the header.
pub const ABI: u32 = 1;

/// Most functions of one plugin.
const MAX_FUNCTIONS: u32 = 1024;
/// Most letters of the name of a function.
const MAX_NAME: usize = 64;
/// Most bytes that are kept of the message of an error.
const MAX_MESSAGE: usize = 4096;

/// Why a plugin cannot be loaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadError(String);

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LoadError {}

/// The exception that a failed call asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    Runtime,
    Value,
    Type,
}

/// A call that failed: what the plugin said, or what was wrong with what it gave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallError {
    pub kind: ErrorKind,
    pub message: String,
}

/// A loaded plugin. It stays loaded until the program ends.
#[derive(Debug)]
pub struct Plugin {
    functions: Vec<(String, PluginFn)>,
}

impl Plugin {
    /// The names of its functions, in the order it gives them.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.functions.iter().map(|(name, _)| name.as_str())
    }

    /// Calls the function at `index` of [`Plugin::names`].
    pub fn call(&self, index: usize, args: &[Value]) -> Result<Value, CallError> {
        let runtime = |message: String| CallError {
            kind: ErrorKind::Runtime,
            message,
        };
        let (_, function) = self
            .functions
            .get(index)
            .ok_or_else(|| runtime("the plugin has no such function".to_string()))?;
        let mut arguments = value::Arguments::default();
        let args: Vec<RawValue> = args.iter().map(|arg| arguments.raw(arg)).collect();
        let mut call = Call::default();
        let mut result = RawValue {
            kind: abi::NONE,
            data: RawData { integer: 0 },
        };
        // SAFETY: the function was given by the plugin as one of this signature. The call, the
        // arguments and what they point at live until it returns.
        let status = unsafe {
            abi::call_function(
                *function,
                call.as_raw(),
                args.as_ptr(),
                args.len(),
                &mut result,
            )
        };
        // SAFETY: what the result points at is valid now, as the interface says: `call`, which
        // holds what was allocated, and `arguments` are still alive.
        let read = unsafe { value::read(&result) };
        drop(arguments);
        drop(call);
        if status == 0 {
            return read.map_err(|why| runtime(format!("the plugin gave a wrong result: {why}")));
        }
        let kind = match status {
            2 => ErrorKind::Value,
            3 => ErrorKind::Type,
            _ => ErrorKind::Runtime,
        };
        let message = match read {
            Ok(Value::Str(mut message)) => {
                let mut end = message.len().min(MAX_MESSAGE);
                while !message.is_char_boundary(end) {
                    end -= 1;
                }
                message.truncate(end);
                message
            }
            _ => "the plugin's function failed".to_string(),
        };
        Err(CallError { kind, message })
    }
}

/// A file that has been loaded in this run, or could not be.
struct Loaded {
    path: PathBuf,
    digest: String,
    plugin: Result<&'static Plugin, LoadError>,
}

static LOADED: Mutex<Vec<Loaded>> = Mutex::new(Vec::new());

/// Loads the plugin in the file at `path`, an absolute path, whose contents the caller knows by
/// `digest`. A file is loaded once in a run: the system would give the library it already has for
/// a path, whatever the file now holds, so one that changed since is refused.
///
/// # Safety
///
/// Loading runs native code of the file, in this process, with no limit: the caller must have the
/// leave of the user for this file as it is.
pub unsafe fn load(path: &Path, digest: &str) -> Result<&'static Plugin, LoadError> {
    if !path.is_absolute() {
        return Err(LoadError("the path of a plugin is absolute".to_string()));
    }
    let mut loaded = LOADED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(known) = loaded.iter().find(|known| known.path == path) {
        return if known.digest == digest {
            known.plugin.clone()
        } else {
            Err(LoadError(
                "the file has changed since the program loaded it: start the program again"
                    .to_string(),
            ))
        };
    }
    // SAFETY: the caller's.
    let plugin = unsafe { open(path) };
    loaded.push(Loaded {
        path: path.to_path_buf(),
        digest: digest.to_string(),
        plugin: plugin.clone(),
    });
    plugin
}

/// # Safety
///
/// As [`load`].
unsafe fn open(path: &Path) -> Result<&'static Plugin, LoadError> {
    // SAFETY: the caller's.
    let init = unsafe { library::init_of(path) }.map_err(LoadError)?;
    // SAFETY: the symbol of this name is that function, by the interface.
    let described: *const c_void = unsafe { abi::call_init(init, ABI) };
    if described.is_null() {
        return Err(LoadError(
            "the plugin refused to start (tern_plugin_init gave NULL)".to_string(),
        ));
    }
    // SAFETY: a description starts with its version, whatever the version is.
    let abi = unsafe { described.cast::<u32>().read_unaligned() };
    if abi != ABI {
        return Err(LoadError(format!(
            "it was built for version {abi} of the plugin interface, and this tern has version \
             {ABI}: build it again with the tern_plugin.h of this tern"
        )));
    }
    // SAFETY: a description of this version is the whole structure.
    let described = unsafe { described.cast::<RawPlugin>().read_unaligned() };
    // SAFETY: the table is as long as the plugin says, by the interface.
    let functions = unsafe { table(&described) }?;
    Ok(Box::leak(Box::new(Plugin { functions })))
}

/// # Safety
///
/// `plugin.functions` is null or points at `plugin.count` entries, whose names end in a 0 byte.
unsafe fn table(plugin: &RawPlugin) -> Result<Vec<(String, PluginFn)>, LoadError> {
    let wrong = |why: &str| LoadError(format!("its table of functions is wrong: {why}"));
    if plugin.count > MAX_FUNCTIONS {
        return Err(wrong("more than 1024 functions"));
    }
    if plugin.count > 0 && plugin.functions.is_null() {
        return Err(wrong("there is no table"));
    }
    let mut functions: Vec<(String, PluginFn)> = Vec::new();
    for at in 0..plugin.count as usize {
        // SAFETY: the caller's: the entry is in the table.
        let RawFunction { name, function } = unsafe { plugin.functions.add(at).read_unaligned() };
        // SAFETY: the caller's: a name ends in a 0 byte.
        let name = unsafe { function_name(name) }.ok_or_else(|| {
            wrong(
                "a name of a function is not up to 64 letters, digits and _, starting with \
                   neither a digit nor __",
            )
        })?;
        let function = function.ok_or_else(|| wrong("a function is NULL"))?;
        if functions.iter().any(|(known, _)| *known == name) {
            return Err(wrong("two functions have one name"));
        }
        functions.push((name, function));
    }
    Ok(functions)
}

/// # Safety
///
/// `name` is null or points at bytes that end in a 0.
unsafe fn function_name(name: *const c_char) -> Option<String> {
    if name.is_null() {
        return None;
    }
    let mut text = String::new();
    for at in 0..=MAX_NAME {
        // SAFETY: no byte after the 0 is read.
        let byte = unsafe { *name.add(at) } as u8;
        if byte == 0 {
            let fine = text.starts_with(|c: char| !c.is_ascii_digit()) && !text.starts_with("__");
            return fine.then_some(text);
        }
        if !(byte.is_ascii_alphanumeric() || byte == b'_') {
            return None;
        }
        text.push(byte as char);
    }
    None
}
