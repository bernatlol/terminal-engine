//! `te.fs`, `te.save` and `te.load`.
//!
//! `te.fs` obeys the permissions of the project. `save` and `load` are always allowed: they keep
//! JSON files in the game's own folder under the user's data folder.

use std::fmt;
use std::path::{Path, PathBuf};

use serde::de::{Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};

use crate::engine::Shared;
use crate::error::{ApiError, ApiResult};
use crate::math::funcs::float_repr;
use crate::permissions::{self, Access};
use crate::project::Project;

use crate::names::{Group, Name};

/// The names of `docs/API.md` that this module answers for.
pub const NAMES: &[Name] = &[
    ("te.fs.read_text", Group::Base),
    ("te.fs.write_text", Group::Base),
    ("te.fs.exists", Group::Base),
    ("te.fs.list", Group::Base),
    ("te.save", Group::Base),
    ("te.load", Group::Base),
];

/// Largest text file that `te.fs.read_text` and `te.load` read.
const READ_LIMIT: u64 = 256 * 1024 * 1024;
/// Deepest nesting of lists and dicts that `te.save` writes and `te.load` reads.
pub const MAX_DEPTH: usize = 100;

/// The data folder of a run.
pub(crate) struct State {
    /// Where `save` writes, if the user has a data folder.
    saves: Option<PathBuf>,
}

/// A stable hash (FNV-1a) of a text.
fn hash(text: &str) -> u32 {
    text.bytes().fold(0x811c_9dc5, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
    })
}

impl State {
    pub(crate) fn new(project: &Project, data_dir: Option<&Path>) -> Self {
        // Named for people, and told apart by the folder.
        let name: String = project
            .name()
            .chars()
            .take(40)
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let folder = format!("{name}-{:08x}", hash(&project.root.display().to_string()));
        State {
            saves: data_dir.map(|dir| dir.join("saves").join(folder)),
        }
    }
}

fn missing(function: &str, path: &str) -> ApiError {
    ApiError::file_not_found(format!("{function}: no such file: {path}"))
}

fn os(function: &str, path: &str, error: impl fmt::Display) -> ApiError {
    ApiError::os(format!("{function}: {path}: {error}"))
}

/// The text of a file that is there, is a file and is not too long.
fn read_file(function: &str, shown: &str, file: &Path) -> ApiResult<String> {
    // Asked before opening: opening a pipe waits for someone to write to it.
    let metadata = std::fs::metadata(file).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => missing(function, shown),
        _ => os(function, shown, e),
    })?;
    if !metadata.is_file() {
        return Err(os(function, shown, "not a file"));
    }
    if metadata.len() > READ_LIMIT {
        return Err(os(function, shown, "larger than 256 MB"));
    }
    let bytes = std::fs::read(file).map_err(|e| os(function, shown, e))?;
    String::from_utf8(bytes)
        .map_err(|_| ApiError::value(format!("{function}: {shown} is not UTF-8 text")))
}

/// `te.fs.read_text(path)`.
pub fn read_text(shared: &Shared, path: &str) -> ApiResult<String> {
    let function = "te.fs.read_text";
    let file = permissions::check(shared, function, path, Access::Read)?;
    read_file(function, path, &file)
}

/// `te.fs.write_text(path, text)`. The folder must exist, as for `open`.
pub fn write_text(shared: &Shared, path: &str, text: &str) -> ApiResult<()> {
    let function = "te.fs.write_text";
    let file = permissions::check(shared, function, path, Access::Write)?;
    if shared.with(|e| e.ledger.discards_writes()) {
        return Ok(());
    }
    if file.exists() && !file.is_file() {
        return Err(os(function, path, "not a file"));
    }
    std::fs::write(&file, text).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => missing(function, path),
        _ => os(function, path, e),
    })
}

/// `te.fs.exists(path)`.
pub fn exists(shared: &Shared, path: &str) -> ApiResult<bool> {
    let file = permissions::check(shared, "te.fs.exists", path, Access::Read)?;
    Ok(file.exists())
}

/// `te.fs.list(path)`: the names in a folder, sorted.
pub fn list(shared: &Shared, path: &str) -> ApiResult<Vec<String>> {
    let function = "te.fs.list";
    let folder = permissions::check(shared, function, path, Access::Read)?;
    let entries = std::fs::read_dir(&folder).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => missing(function, path),
        _ => os(function, path, e),
    })?;
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| os(function, path, e))?;
        // A name that is not text cannot be given to a script.
        if let Ok(name) = entry.file_name().into_string() {
            names.push(name);
        }
    }
    names.sort();
    Ok(names)
}

/// A value that can be saved: what JSON holds.
#[derive(Debug, Clone, PartialEq)]
pub enum Data {
    /// `None`.
    None,
    /// A boolean.
    Bool(bool),
    /// A whole number.
    Int(i64),
    /// A number.
    Float(f64),
    /// A string.
    Str(String),
    /// A list (or a tuple, which is read back as a list).
    List(Vec<Data>),
    /// A dict with string keys, in its order.
    Dict(Vec<(String, Data)>),
}

fn write_string(out: &mut String, text: &str) {
    // `serde_json` cannot fail to write a string.
    out.push_str(&serde_json::to_string(text).unwrap_or_default());
}

fn write_json(out: &mut String, data: &Data, depth: usize) -> ApiResult<()> {
    let too_deep = || ApiError::value("te.save: the value is nested too deeply");
    match data {
        Data::None => out.push_str("null"),
        Data::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Data::Int(i) => out.push_str(&i.to_string()),
        Data::Float(f) if f.is_finite() => out.push_str(&float_repr(*f)),
        Data::Float(f) => {
            return Err(ApiError::value(format!(
                "te.save: {} cannot be saved",
                float_repr(*f)
            )));
        }
        Data::Str(s) => write_string(out, s),
        Data::List(items) => {
            if depth >= MAX_DEPTH {
                return Err(too_deep());
            }
            out.push('[');
            for (at, item) in items.iter().enumerate() {
                if at > 0 {
                    out.push_str(", ");
                }
                write_json(out, item, depth + 1)?;
            }
            out.push(']');
        }
        Data::Dict(entries) => {
            if depth >= MAX_DEPTH {
                return Err(too_deep());
            }
            out.push('{');
            for (at, (key, value)) in entries.iter().enumerate() {
                if at > 0 {
                    out.push_str(", ");
                }
                write_string(out, key);
                out.push_str(": ");
                write_json(out, value, depth + 1)?;
            }
            out.push('}');
        }
    }
    Ok(())
}

impl<'de> Deserialize<'de> for Data {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Read;
        impl<'de> Visitor<'de> for Read {
            type Value = Data;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON value")
            }
            fn visit_unit<E>(self) -> Result<Data, E> {
                Ok(Data::None)
            }
            fn visit_bool<E>(self, v: bool) -> Result<Data, E> {
                Ok(Data::Bool(v))
            }
            fn visit_i64<E>(self, v: i64) -> Result<Data, E> {
                Ok(Data::Int(v))
            }
            fn visit_u64<E>(self, v: u64) -> Result<Data, E> {
                Ok(i64::try_from(v).map_or(Data::Float(v as f64), Data::Int))
            }
            fn visit_f64<E>(self, v: f64) -> Result<Data, E> {
                Ok(Data::Float(v))
            }
            fn visit_str<E>(self, v: &str) -> Result<Data, E> {
                Ok(Data::Str(v.to_string()))
            }
            fn visit_string<E>(self, v: String) -> Result<Data, E> {
                Ok(Data::Str(v))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Data, A::Error> {
                let mut items = Vec::new();
                while let Some(item) = seq.next_element()? {
                    items.push(item);
                }
                Ok(Data::List(items))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Data, A::Error> {
                let mut entries = Vec::new();
                while let Some(entry) = map.next_entry()? {
                    entries.push(entry);
                }
                Ok(Data::Dict(entries))
            }
        }
        deserializer.deserialize_any(Read)
    }
}

/// The file of a save key, after checking the key.
fn save_file(shared: &Shared, function: &str, key: &str) -> ApiResult<PathBuf> {
    let valid = (1..=64).contains(&key.len())
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    // Names that Windows gives to devices, whatever their extension.
    let device = ["con", "prn", "aux", "nul"]
        .iter()
        .any(|name| key.eq_ignore_ascii_case(name))
        || (key.len() == 4
            && ["com", "lpt"]
                .iter()
                .any(|p| key.get(..3).is_some_and(|s| s.eq_ignore_ascii_case(p)))
            && key.ends_with(|c: char| c.is_ascii_digit()));
    if !valid || device {
        return Err(ApiError::value(format!(
            "{function}: a save name has 1 to 64 letters, digits, '_' or '-', not {key:?}"
        )));
    }
    shared
        .with(|e| e.fs.saves.clone())
        .map(|folder| folder.join(format!("{key}.json")))
        .ok_or_else(|| ApiError::os(format!("{function}: there is no user folder to save in")))
}

/// `te.save(key, data)`. The file is replaced whole, so a crash leaves the old one or the new one.
pub fn save(shared: &Shared, key: &str, data: &Data) -> ApiResult<()> {
    let file = save_file(shared, "te.save", key)?;
    let mut text = String::new();
    write_json(&mut text, data, 0)?;
    text.push('\n');
    if shared.with(|e| e.ledger.discards_writes()) {
        return Ok(());
    }
    let fail = |e: std::io::Error| os("te.save", key, e);
    let temporary = file.with_extension(format!("json.{}", std::process::id()));
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder).map_err(fail)?;
    }
    std::fs::write(&temporary, text).map_err(fail)?;
    std::fs::rename(&temporary, &file).map_err(|e| {
        let _ = std::fs::remove_file(&temporary);
        fail(e)
    })
}

/// `te.load(key)`: `None` if nothing was saved under the key, so that the binding gives the default.
pub fn load(shared: &Shared, key: &str) -> ApiResult<Option<Data>> {
    let file = save_file(shared, "te.load", key)?;
    if !file.exists() {
        return Ok(None);
    }
    let text = read_file("te.load", key, &file)?;
    serde_json::from_str(&text)
        .map(Some)
        .map_err(|e| ApiError::value(format!("te.load: {key}.json is damaged: {e}")))
}
